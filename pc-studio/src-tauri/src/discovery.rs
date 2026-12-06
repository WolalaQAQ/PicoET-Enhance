use crate::stock::{read_capture_context, CaptureContext};
use crate::wire::{connect_cancellable, poll_readable};
use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const DISCOVER_MSG: &[u8] = b"PICO_MOUTH_DISCOVER_V1\n";
pub const CAMERA_DISCOVER_MSG: &[u8] = b"PICO_CAMERA_DISCOVER_V1\n";
pub const DEFAULT_PORT: u16 = 45681;
pub const MULTICAST_ADDR: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);

fn deserialize_u64_or_string<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct U64OrStringVisitor;

    impl<'de> serde::de::Visitor<'de> for U64OrStringVisitor {
        type Value = u64;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a u64 integer or decimal string")
        }

        fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(v)
        }

        fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            u64::try_from(v).map_err(|_| E::custom("negative integer not allowed"))
        }

        fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            v.trim()
                .parse::<u64>()
                .map_err(|_| E::custom("invalid decimal u64 string"))
        }
    }

    deserializer.deserialize_any(U64OrStringVisitor)
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct CatalogStream {
    pub id: String,
    pub port: u16,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(flatten, default)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
struct CameraCatalog {
    service: String,
    version: u32,
    #[serde(deserialize_with = "deserialize_u64_or_string")]
    session_id: u64,
    #[serde(deserialize_with = "deserialize_u64_or_string")]
    service_generation: u64,
    streams: Vec<CatalogStream>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiscoveredDevice {
    pub host: String,
    pub port: u16,
    pub name: String,
    pub session_id: String,
    pub service_generation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub streams: Option<Vec<CatalogStream>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiscoveryResult {
    pub devices: Vec<DiscoveredDevice>,
}

fn parse_catalog(data: &[u8]) -> Option<CameraCatalog> {
    let value: CameraCatalog = serde_json::from_slice(data).ok()?;
    if value.service != "pico-camera" || value.version != 1 {
        return None;
    }
    CaptureContext {
        capture_session_id: value.session_id,
        service_generation: value.service_generation,
    }
    .pack()
    .ok()?;
    let ids: Vec<&str> = value.streams.iter().map(|s| s.id.as_str()).collect();
    if ids != ["mouth", "eye_left", "eye_right"] {
        return None;
    }
    if value
        .streams
        .iter()
        .any(|s| s.port == 0 || s.path != "/stream.mjpg")
    {
        return None;
    }
    Some(value)
}

fn local_ipv4_interfaces() -> Vec<(Ipv4Addr, Option<Ipv4Addr>)> {
    let mut found: Vec<(Ipv4Addr, Option<Ipv4Addr>)> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|iface| match iface.addr {
            if_addrs::IfAddr::V4(v4) if !v4.ip.is_loopback() && !v4.ip.is_unspecified() => {
                let bcast = v4.broadcast.or_else(|| {
                    let ip_u = u32::from(v4.ip);
                    let mask_u = u32::from(v4.netmask);
                    if mask_u != 0 && mask_u != u32::MAX {
                        Some(Ipv4Addr::from(ip_u | !mask_u))
                    } else {
                        None
                    }
                });
                let directed = bcast.filter(|b| !b.is_unspecified() && *b != Ipv4Addr::BROADCAST);
                Some((v4.ip, directed))
            }
            _ => None,
        })
        .collect();
    found.sort_by_key(|(ip, b)| (*ip, *b));
    found.dedup_by_key(|(ip, _)| *ip);
    found.push((Ipv4Addr::UNSPECIFIED, None));
    found
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ChunkedStatus {
    Complete(Vec<u8>),
    Incomplete,
    Invalid,
}

pub(crate) fn decode_chunked_body(raw: &[u8], max_bytes: usize) -> ChunkedStatus {
    let mut out = Vec::new();
    let mut pos = 0usize;

    loop {
        let Some(rel_crlf) = raw[pos..].windows(2).position(|w| w == b"\r\n") else {
            return ChunkedStatus::Incomplete;
        };
        let line_bytes = &raw[pos..pos + rel_crlf];
        let Ok(line) = std::str::from_utf8(line_bytes) else {
            return ChunkedStatus::Invalid;
        };
        let size_hex = line.split(';').next().unwrap_or("").trim();
        if size_hex.is_empty() || !size_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return ChunkedStatus::Invalid;
        }
        let Ok(chunk_len) = usize::from_str_radix(size_hex, 16) else {
            return ChunkedStatus::Invalid;
        };
        pos += rel_crlf + 2;

        if chunk_len == 0 {
            if raw[pos..].starts_with(b"\r\n") {
                return ChunkedStatus::Complete(out);
            }
            if raw[pos..].windows(4).any(|w| w == b"\r\n\r\n") {
                return ChunkedStatus::Complete(out);
            }
            return ChunkedStatus::Incomplete;
        }

        if out.len().saturating_add(chunk_len) > max_bytes {
            return ChunkedStatus::Invalid;
        }
        let Some(needed) = pos
            .checked_add(chunk_len)
            .and_then(|end| end.checked_add(2))
        else {
            return ChunkedStatus::Invalid;
        };
        if raw.len() < needed {
            return ChunkedStatus::Incomplete;
        }
        if &raw[pos + chunk_len..pos + chunk_len + 2] != b"\r\n" {
            return ChunkedStatus::Invalid;
        }
        out.extend_from_slice(&raw[pos..pos + chunk_len]);
        pos = needed;
    }
}

fn fetch_http_cameras_catalog(
    host: &str,
    port: u16,
    deadline: Instant,
    stop_flag: Option<&AtomicBool>,
) -> Option<CameraCatalog> {
    const MAX_HTTP_BYTES: usize = 16384;
    const MAX_BODY_BYTES: usize = 8192;

    if stop_flag.is_some_and(|s| s.load(Ordering::Acquire)) {
        return None;
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return None;
    }
    let mut stream = connect_cancellable(host, port, remaining, stop_flag).ok()?;
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() || stop_flag.is_some_and(|s| s.load(Ordering::Acquire)) {
        return None;
    }
    let _ = stream.set_write_timeout(Some(remaining));
    let req = format!("GET /cameras HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).ok()?;

    let mut raw = Vec::new();
    let mut buf = [0u8; 2048];
    let mut header_end: Option<usize> = None;
    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;

    while raw.len() < MAX_HTTP_BYTES {
        if stop_flag.is_some_and(|s| s.load(Ordering::Acquire)) {
            return None;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        if !poll_readable(&stream, remaining, stop_flag).ok()? {
            break;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        #[cfg(windows)]
        let _ = stream.set_read_timeout(Some(remaining.max(Duration::from_millis(50))));
        #[cfg(not(windows))]
        let _ = stream.set_read_timeout(Some(
            remaining
                .min(Duration::from_millis(200))
                .max(Duration::from_millis(10)),
        ));
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let take = n.min(MAX_HTTP_BYTES - raw.len());
                raw.extend_from_slice(&buf[..take]);
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                if Instant::now() < deadline && !stop_flag.is_some_and(|s| s.load(Ordering::Acquire))
                {
                    continue;
                }
                break;
            }
            Err(_) => break,
        }

        if header_end.is_none() {
            if let Some(sep) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                let header_str = std::str::from_utf8(&raw[..sep]).ok()?;
                let mut lines = header_str.lines();
                let status_line = lines.next()?;
                let status_code: u16 = status_line.split_whitespace().nth(1)?.parse().ok()?;
                if status_code != 200 {
                    return None;
                }
                for line in lines {
                    let Some((name, value)) = line.split_once(':') else {
                        continue;
                    };
                    let name = name.trim();
                    let value = value.trim();
                    if name.eq_ignore_ascii_case("transfer-encoding") {
                        if value
                            .split(',')
                            .any(|tok| tok.trim().eq_ignore_ascii_case("chunked"))
                        {
                            is_chunked = true;
                        }
                    } else if name.eq_ignore_ascii_case("content-length") {
                        let parsed = value.parse::<usize>().ok()?;
                        if parsed > MAX_BODY_BYTES {
                            return None;
                        }
                        content_length = Some(parsed);
                    }
                }
                if is_chunked {
                    content_length = None;
                }
                header_end = Some(sep);
            }
        }

        if let Some(sep) = header_end {
            let body = &raw[sep + 4..];
            if is_chunked {
                match decode_chunked_body(body, MAX_BODY_BYTES) {
                    ChunkedStatus::Complete(decoded) => return parse_catalog(&decoded),
                    ChunkedStatus::Invalid => return None,
                    ChunkedStatus::Incomplete => {}
                }
            } else if let Some(cl) = content_length {
                if body.len() >= cl {
                    return parse_catalog(&body[..cl]);
                }
            } else if body.len() > MAX_BODY_BYTES {
                return None;
            }
        }
    }

    let sep = header_end?;
    let body = &raw[sep + 4..];
    if is_chunked {
        match decode_chunked_body(body, MAX_BODY_BYTES) {
            ChunkedStatus::Complete(decoded) => parse_catalog(&decoded),
            ChunkedStatus::Incomplete | ChunkedStatus::Invalid => None,
        }
    } else if let Some(cl) = content_length {
        if body.len() < cl {
            return None;
        }
        parse_catalog(&body[..cl])
    } else {
        if body.len() > MAX_BODY_BYTES {
            return None;
        }
        parse_catalog(body)
    }
}

pub fn discover_sources(
    timeout: Duration,
    explicit_targets: Option<Vec<(String, u16)>>,
) -> DiscoveryResult {
    discover_sources_cancellable(timeout, explicit_targets, None)
}

pub fn discover_sources_cancellable(
    timeout: Duration,
    explicit_targets: Option<Vec<(String, u16)>>,
    stop_flag: Option<&AtomicBool>,
) -> DiscoveryResult {
    discover_sources_inner(timeout, explicit_targets, &[DEFAULT_PORT], stop_flag)
}

fn discover_sources_inner(
    timeout: Duration,
    explicit_targets: Option<Vec<(String, u16)>>,
    broadcast_ports: &[u16],
    stop_flag: Option<&AtomicBool>,
) -> DiscoveryResult {
    if stop_flag.is_some_and(|s| s.load(Ordering::Acquire)) {
        return DiscoveryResult { devices: Vec::new() };
    }
    let interfaces: Vec<(Ipv4Addr, Option<Ipv4Addr>)> = if explicit_targets.is_some() {
        vec![(Ipv4Addr::UNSPECIFIED, None)]
    } else {
        local_ipv4_interfaces()
    };

    let explicit_target_addrs: Option<Vec<SocketAddr>> = explicit_targets.map(|list| {
        list.into_iter()
            .filter_map(|(h, p)| {
                use std::net::ToSocketAddrs;
                (h.as_str(), p).to_socket_addrs().ok()?.find(|a| a.is_ipv4())
            })
            .collect()
    });

    let mut sockets: Vec<UdpSocket> = Vec::new();
    for (iface, directed_bcast) in interfaces {
        let Ok(sock) = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)) else {
            continue;
        };
        let _ = sock.set_broadcast(true);
        let _ = sock.set_multicast_ttl_v4(1);
        let bind_addr = SocketAddrV4::new(iface, 0);
        if sock.bind(&bind_addr.into()).is_err() {
            continue;
        }
        if !iface.is_unspecified() {
            let _ = sock.set_multicast_if_v4(&iface);
        }
        let udp: UdpSocket = sock.into();
        let _ = udp.set_nonblocking(true);
        let mut iface_targets: Vec<SocketAddr> = match &explicit_target_addrs {
            Some(list) => list.clone(),
            None => {
                let mut ports: Vec<u16> = broadcast_ports.iter().copied().filter(|&p| p > 0).collect();
                if ports.is_empty() {
                    ports.push(DEFAULT_PORT);
                }
                ports.sort_unstable();
                ports.dedup();
                let mut t = Vec::with_capacity(ports.len() * 3);
                for port in ports {
                    if let Some(bcast) = directed_bcast {
                        t.push(SocketAddr::V4(SocketAddrV4::new(bcast, port)));
                    }
                    t.push(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::BROADCAST, port)));
                    t.push(SocketAddr::V4(SocketAddrV4::new(MULTICAST_ADDR, port)));
                }
                t
            }
        };
        iface_targets.dedup();
        let mut sent = 0usize;
        for target in &iface_targets {
            if udp.send_to(DISCOVER_MSG, target).is_ok() {
                let _ = udp.send_to(CAMERA_DISCOVER_MSG, target);
                sent += 1;
            }
        }
        if sent > 0 {
            sockets.push(udp);
        }
    }

    let mut candidates: BTreeMap<(String, u16), CaptureContext> = BTreeMap::new();
    let mut catalogs: HashMap<(String, u16), CameraCatalog> = HashMap::new();

    const MAX_DISCOVERY_PACKETS: usize = 4096;
    const MAX_PACKETS_PER_PASS: usize = 64;
    const MAX_DISCOVERY_CANDIDATES: usize = 128;
    const MAX_VERIFY_WORKERS: usize = 8;

    let start = Instant::now();
    let (collect_deadline, verify_deadline) = if stop_flag.is_some() {
        let total = start + timeout;
        let collect_budget = (timeout / 2).max(Duration::from_millis(200)).min(timeout);
        (start + collect_budget, total)
    } else {
        (start + timeout, start + timeout + Duration::from_secs(1))
    };

    let mut buf = [0u8; 8192];
    let mut total_packets = 0usize;
    let mut last_rx_at: Option<Instant> = None;
    while !sockets.is_empty()
        && Instant::now() < collect_deadline
        && total_packets < MAX_DISCOVERY_PACKETS
        && !stop_flag.is_some_and(|s| s.load(Ordering::Acquire))
    {
        let mut got_any = false;
        for sock in &sockets {
            if Instant::now() >= collect_deadline
                || total_packets >= MAX_DISCOVERY_PACKETS
                || stop_flag.is_some_and(|s| s.load(Ordering::Acquire))
            {
                break;
            }
            for _ in 0..MAX_PACKETS_PER_PASS {
                if Instant::now() >= collect_deadline
                    || total_packets >= MAX_DISCOVERY_PACKETS
                    || stop_flag.is_some_and(|s| s.load(Ordering::Acquire))
                {
                    break;
                }
                match sock.recv_from(&mut buf) {
                    Ok((n, endpoint)) => {
                        total_packets += 1;
                        got_any = true;
                        last_rx_at = Some(Instant::now());
                        let data = &buf[..n];
                        let key = (endpoint.ip().to_string(), endpoint.port());
                        if data.starts_with(b"{") {
                            if catalogs.len() < MAX_DISCOVERY_CANDIDATES
                                || catalogs.contains_key(&key)
                            {
                                if let Some(cat) = parse_catalog(data) {
                                    catalogs.insert(key, cat);
                                }
                            }
                        } else if (candidates.len() < MAX_DISCOVERY_CANDIDATES
                            || candidates.contains_key(&key))
                            && !data.is_empty()
                        {
                            if let Ok(ctx) = CaptureContext::unpack(data) {
                                candidates.insert(key, ctx);
                            }
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(_) => break,
                }
            }
        }
        if stop_flag.is_some()
            && (!catalogs.is_empty() || !candidates.is_empty())
            && last_rx_at.is_some_and(|t| t.elapsed() >= Duration::from_millis(120))
        {
            break;
        }
        if !got_any {
            let remain = collect_deadline.saturating_duration_since(Instant::now());
            std::thread::sleep(remain.min(Duration::from_millis(15)));
        }
    }

    if stop_flag.is_some_and(|s| s.load(Ordering::Acquire)) {
        return DiscoveryResult { devices: Vec::new() };
    }

    // Merge catalogs and bare context candidates per (host, mouth_port) so each candidate
    // runs HTTP -> CONTEXT end-to-end independently in a small bounded worker pool.
    struct VerifyTask {
        host: String,
        mouth_port: u16,
        catalog: Option<(u16, CameraCatalog)>,
        bare_context: Option<CaptureContext>,
    }

    let mut merged: BTreeMap<(String, u16), VerifyTask> = BTreeMap::new();
    for ((host, udp_port), cat) in catalogs {
        let mouth_port = cat.streams[0].port;
        let key = (host.clone(), mouth_port);
        let entry = merged.entry(key).or_insert_with(|| VerifyTask {
            host,
            mouth_port,
            catalog: None,
            bare_context: None,
        });
        entry.catalog = Some((udp_port, cat));
    }
    for ((host, port), ctx) in candidates {
        let key = (host.clone(), port);
        if merged.len() < MAX_DISCOVERY_CANDIDATES || merged.contains_key(&key) {
            let entry = merged.entry(key).or_insert_with(|| VerifyTask {
                host,
                mouth_port: port,
                catalog: None,
                bare_context: None,
            });
            entry.bare_context = Some(ctx);
        }
    }

    let verify_one = |task: VerifyTask| -> Option<DiscoveredDevice> {
        if stop_flag.is_some_and(|s| s.load(Ordering::Acquire)) {
            return None;
        }
        let mut verified_cat: Option<CameraCatalog> = None;
        let mut expected_ctx: Option<CaptureContext> = None;
        if let Some((cat_port, advertised)) = task.catalog {
            if let Some(fetched) =
                fetch_http_cameras_catalog(&task.host, cat_port, verify_deadline, stop_flag)
            {
                if fetched == advertised {
                    expected_ctx = Some(CaptureContext {
                        capture_session_id: advertised.session_id,
                        service_generation: advertised.service_generation,
                    });
                    verified_cat = Some(advertised);
                }
            }
        }
        if expected_ctx.is_none() {
            expected_ctx = task.bare_context;
        }
        let advertised_ctx = expected_ctx?;
        if stop_flag.is_some_and(|s| s.load(Ordering::Acquire)) {
            return None;
        }
        let rem = verify_deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return None;
        }
        let mut sock = connect_cancellable(&task.host, task.mouth_port, rem, stop_flag).ok()?;
        let rem = verify_deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return None;
        }
        let verified = read_capture_context(&mut sock, rem, stop_flag).ok()?;
        if verified != advertised_ctx {
            return None;
        }
        let mut device = DiscoveredDevice {
            host: task.host.clone(),
            port: task.mouth_port,
            name: "PICO Mouth".to_string(),
            session_id: verified.capture_session_id.to_string(),
            service_generation: verified.service_generation.to_string(),
            streams: None,
        };
        if let Some(cat) = verified_cat {
            device.name = "PICO Cameras".to_string();
            device.streams = Some(
                cat.streams
                    .into_iter()
                    .map(|mut s| {
                        s.url = Some(format!("http://{}:{}{}", task.host, s.port, s.path));
                        s
                    })
                    .collect(),
            );
        }
        Some(device)
    };

    let tasks: VecDeque<VerifyTask> = merged.into_values().take(MAX_DISCOVERY_CANDIDATES).collect();
    let worker_count = tasks.len().min(MAX_VERIFY_WORKERS);
    let queue = Mutex::new(tasks);
    let results: Mutex<Vec<DiscoveredDevice>> = Mutex::new(Vec::new());

    if worker_count > 0 {
        std::thread::scope(|scope| {
            let mut spawned = 0usize;
            for _ in 0..worker_count {
                let res = std::thread::Builder::new()
                    .name("discovery-verify".to_string())
                    .spawn_scoped(scope, || loop {
                        if stop_flag.is_some_and(|s| s.load(Ordering::Acquire))
                            || Instant::now() >= verify_deadline
                        {
                            break;
                        }
                        let next = queue.lock().unwrap().pop_front();
                        let Some(task) = next else { break };
                        if let Some(dev) = verify_one(task) {
                            results.lock().unwrap().push(dev);
                        }
                    });
                if res.is_ok() {
                    spawned += 1;
                }
            }
            if spawned == 0 {
                while let Some(task) = queue.lock().unwrap().pop_front() {
                    if stop_flag.is_some_and(|s| s.load(Ordering::Acquire))
                        || Instant::now() >= verify_deadline
                    {
                        break;
                    }
                    if let Some(dev) = verify_one(task) {
                        results.lock().unwrap().push(dev);
                    }
                }
            }
        });
    }

    let mut devices = results.into_inner().unwrap();
    devices.sort_by(|a, b| (&a.host, a.port).cmp(&(&b.host, b.port)));

    DiscoveryResult { devices }
}

pub fn discover_cameras(
    timeout: Duration,
    explicit_targets: Option<Vec<(String, u16)>>,
) -> DiscoveryResult {
    discover_cameras_cancellable(timeout, explicit_targets, None)
}

pub fn discover_cameras_cancellable(
    timeout: Duration,
    explicit_targets: Option<Vec<(String, u16)>>,
    stop_flag: Option<&AtomicBool>,
) -> DiscoveryResult {
    let all = discover_sources_cancellable(timeout, explicit_targets, stop_flag);
    DiscoveryResult {
        devices: all
            .devices
            .into_iter()
            .filter(|d| d.streams.is_some())
            .collect(),
    }
}

pub fn discover_cameras_on_ports_cancellable(
    timeout: Duration,
    broadcast_ports: &[u16],
    stop_flag: Option<&AtomicBool>,
) -> DiscoveryResult {
    let all = discover_sources_inner(timeout, None, broadcast_ports, stop_flag);
    DiscoveryResult {
        devices: all
            .devices
            .into_iter()
            .filter(|d| d.streams.is_some())
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_catalog_validates_schema() {
        let valid = br#"{
            "service":"pico-camera","version":1,
            "session_id":10,"service_generation":20,
            "streams":[
                {"id":"mouth","port":45681,"path":"/stream.mjpg"},
                {"id":"eye_left","port":45682,"path":"/stream.mjpg"},
                {"id":"eye_right","port":45683,"path":"/stream.mjpg"}
            ]
        }"#;
        assert!(parse_catalog(valid).is_some());

        let bad_order = br#"{
            "service":"pico-camera","version":1,
            "session_id":10,"service_generation":20,
            "streams":[
                {"id":"eye_left","port":45682,"path":"/stream.mjpg"},
                {"id":"mouth","port":45681,"path":"/stream.mjpg"},
                {"id":"eye_right","port":45683,"path":"/stream.mjpg"}
            ]
        }"#;
        assert!(parse_catalog(bad_order).is_none());
    }

    #[test]
    fn parse_catalog_accepts_core_cpp_string_ids_and_preserves_extra_stream_fields() {
        let core_cpp_payload = br#"{"service":"pico-camera","version":1,"session_id":"18446744073709551000","service_generation":"789","timestamp_semantics":"camera5_parent_sensor_ns","independent_eye_exposures":false,"protocols":["ptj1","http-mjpeg"],"max_clients_per_stream":8,"streams":[{"id":"mouth","source_lane":2,"port":45681,"path":"/stream.mjpg","width":400,"height":400,"pixel_format":"gray8","encoding":"jpeg","quality":95},{"id":"eye_left","source_lane":0,"port":45682,"path":"/stream.mjpg","width":400,"height":400,"pixel_format":"gray8","encoding":"jpeg","quality":95},{"id":"eye_right","source_lane":1,"port":45683,"path":"/stream.mjpg","width":400,"height":400,"pixel_format":"gray8","encoding":"jpeg","quality":95}]}"#;
        let parsed = parse_catalog(core_cpp_payload).expect("core.cpp catalog must parse");
        assert_eq!(parsed.session_id, 18446744073709551000);
        assert_eq!(parsed.service_generation, 789);
        assert_eq!(parsed.streams.len(), 3);
        assert_eq!(parsed.streams[0].extra["source_lane"], 2);
        assert_eq!(parsed.streams[0].extra["width"], 400);
        assert_eq!(parsed.streams[0].extra["height"], 400);
        assert_eq!(parsed.streams[0].extra["pixel_format"], "gray8");
        assert_eq!(parsed.streams[1].extra["source_lane"], 0);
        assert_eq!(parsed.streams[2].extra["source_lane"], 1);

        // Verify extra fields survive serialization when url is attached.
        let mut with_url = parsed.streams[0].clone();
        with_url.url = Some("http://198.51.100.2:45681/stream.mjpg".to_string());
        let serialized = serde_json::to_value(&with_url).unwrap();
        assert_eq!(serialized["id"], "mouth");
        assert_eq!(serialized["port"], 45681);
        assert_eq!(serialized["source_lane"], 2);
        assert_eq!(serialized["pixel_format"], "gray8");
        assert_eq!(serialized["url"], "http://198.51.100.2:45681/stream.mjpg");

        // Zero or non-numeric string session_id must still be rejected.
        let zero_str = br#"{"service":"pico-camera","version":1,"session_id":"0","service_generation":"789","streams":[{"id":"mouth","port":45681,"path":"/stream.mjpg"},{"id":"eye_left","port":45682,"path":"/stream.mjpg"},{"id":"eye_right","port":45683,"path":"/stream.mjpg"}]}"#;
        assert!(parse_catalog(zero_str).is_none());

        let bad_str = br#"{"service":"pico-camera","version":1,"session_id":"not-a-num","service_generation":"789","streams":[{"id":"mouth","port":45681,"path":"/stream.mjpg"},{"id":"eye_left","port":45682,"path":"/stream.mjpg"},{"id":"eye_right","port":45683,"path":"/stream.mjpg"}]}"#;
        assert!(parse_catalog(bad_str).is_none());
    }

    #[test]
    fn fetch_http_catalog_honors_content_length_without_waiting_for_close() {
        use std::net::TcpListener;
        use std::thread;

        let body = r#"{"service":"pico-camera","version":1,"session_id":10,"service_generation":20,"streams":[{"id":"mouth","port":45681,"path":"/stream.mjpg"},{"id":"eye_left","port":45682,"path":"/stream.mjpg"},{"id":"eye_right","port":45683,"path":"/stream.mjpg"}]}"#;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let srv = thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut req_buf = [0u8; 512];
            let _ = conn.read(&mut req_buf);
            let _ = conn.write_all(resp.as_bytes());
            // Intentionally keep socket open to verify client stops as soon as Content-Length is met.
            thread::sleep(Duration::from_millis(800));
        });

        let t0 = Instant::now();
        let cat = fetch_http_cameras_catalog("127.0.0.1", port, t0 + Duration::from_secs(2), None)
            .expect("catalog should parse");
        assert!(
            t0.elapsed() < Duration::from_millis(500),
            "should not stall waiting for EOF when Content-Length is satisfied"
        );
        assert_eq!(cat.session_id, 10);
        assert_eq!(cat.service_generation, 20);
        let _ = srv.join();
    }

    #[test]
    fn fetch_http_catalog_decodes_chunked_transfer_encoding() {
        use std::net::TcpListener;
        use std::thread;

        let body = br#"{"service":"pico-camera","version":1,"session_id":"100","service_generation":"200","streams":[{"id":"mouth","port":45681,"path":"/stream.mjpg"},{"id":"eye_left","port":45682,"path":"/stream.mjpg"},{"id":"eye_right","port":45683,"path":"/stream.mjpg"}]}"#;
        let split = body.len() / 2;
        let mut resp = Vec::new();
        resp.extend_from_slice(
            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n",
        );
        resp.extend_from_slice(format!("{:x};ext=1\r\n", split).as_bytes());
        resp.extend_from_slice(&body[..split]);
        resp.extend_from_slice(b"\r\n");
        resp.extend_from_slice(format!("{:x}\r\n", body.len() - split).as_bytes());
        resp.extend_from_slice(&body[split..]);
        resp.extend_from_slice(b"\r\n0\r\n\r\n");

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut req_buf = [0u8; 512];
            let _ = conn.read(&mut req_buf);
            for part in resp.chunks(17) {
                let _ = conn.write_all(part);
            }
            thread::sleep(Duration::from_millis(800));
        });

        let t0 = Instant::now();
        let cat = fetch_http_cameras_catalog("127.0.0.1", port, t0 + Duration::from_secs(2), None)
            .expect("chunked catalog should parse");
        assert!(
            t0.elapsed() < Duration::from_millis(500),
            "should return immediately after terminal zero chunk"
        );
        assert_eq!(cat.session_id, 100);
        assert_eq!(cat.service_generation, 200);
        let _ = srv.join();
    }

    #[test]
    fn decode_chunked_body_rejects_overflow_and_malformed_chunks() {
        assert_eq!(
            decode_chunked_body(b"ffffffffffffffff\r\n", 64 * 1024),
            ChunkedStatus::Invalid
        );
        assert_eq!(
            decode_chunked_body(b"ffffffffffffffff\r\n", usize::MAX),
            ChunkedStatus::Invalid
        );
        assert_eq!(
            decode_chunked_body(b"+1\r\na\r\n0\r\n\r\n", 64 * 1024),
            ChunkedStatus::Invalid
        );
        assert_eq!(
            decode_chunked_body(b"1\r\naXX0\r\n\r\n", 64 * 1024),
            ChunkedStatus::Invalid
        );
        assert_eq!(
            decode_chunked_body(b"5;ext=1\r\nhello\r\n0\r\nX-Trailer: 1\r\n\r\n", 64 * 1024),
            ChunkedStatus::Complete(b"hello".to_vec())
        );
    }

    #[test]
    fn discover_sources_bounds_continuous_udp_flood() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        use std::thread;

        let responder = UdpSocket::bind("127.0.0.1:0").unwrap();
        let responder_port = responder.local_addr().unwrap().port();
        responder
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let flooder = thread::spawn(move || {
            let mut buf = [0u8; 256];
            if let Ok((_, peer)) = responder.recv_from(&mut buf) {
                while !stop_bg.load(Ordering::Relaxed) {
                    let _ = responder.send_to(b"noise-packet", peer);
                }
            }
        });

        let t0 = Instant::now();
        let res = discover_sources(
            Duration::from_millis(150),
            Some(vec![("127.0.0.1".to_string(), responder_port)]),
        );
        let elapsed = t0.elapsed();
        stop.store(true, Ordering::Relaxed);
        let _ = flooder.join();

        assert!(res.devices.is_empty());
        assert!(
            elapsed < Duration::from_secs(2),
            "discover_sources stalled for {elapsed:?} under continuous UDP traffic"
        );
    }

    #[test]
    fn discover_cameras_on_ports_probes_custom_non_default_port() {
        use std::thread;

        let listener = UdpSocket::bind("0.0.0.0:0").unwrap();
        let custom_port = listener.local_addr().unwrap().port();
        assert_ne!(custom_port, DEFAULT_PORT);
        listener
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen_bg = std::sync::Arc::clone(&seen);
        let waiter = thread::spawn(move || {
            let mut buf = [0u8; 128];
            if let Ok((n, _)) = listener.recv_from(&mut buf) {
                if &buf[..n] == DISCOVER_MSG || &buf[..n] == CAMERA_DISCOVER_MSG {
                    seen_bg.store(true, Ordering::SeqCst);
                }
            }
        });

        let _ = discover_cameras_on_ports_cancellable(
            Duration::from_millis(200),
            &[DEFAULT_PORT, custom_port],
            None,
        );
        let _ = waiter.join();
        assert!(
            seen.load(Ordering::SeqCst),
            "discover_cameras_on_ports_cancellable must broadcast to non-default port {custom_port}"
        );
    }
}
