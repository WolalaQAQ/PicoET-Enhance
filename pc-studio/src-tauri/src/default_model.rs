use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::{fs, io, path::Path};

#[derive(Deserialize)]
struct Manifest {
    model_id: String,
    base_url: String,
    #[serde(default)]
    fallback_urls: Vec<String>,
    files: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    bytes: u64,
    sha256: String,
}

static DL_LOCK: Mutex<()> = Mutex::new(());
static DL_ACTIVE: AtomicBool = AtomicBool::new(false);
static DL_DONE_BYTES: AtomicU64 = AtomicU64::new(0);
static DL_TOTAL_BYTES: AtomicU64 = AtomicU64::new(0);
static DL_SOURCE: Mutex<String> = Mutex::new(String::new());

struct DownloadProgressGuard;

impl DownloadProgressGuard {
    fn start(total_bytes: u64) -> Self {
        DL_DONE_BYTES.store(0, Ordering::Relaxed);
        DL_TOTAL_BYTES.store(total_bytes, Ordering::Relaxed);
        if let Ok(mut s) = DL_SOURCE.lock() {
            s.clear();
        }
        DL_ACTIVE.store(true, Ordering::Release);
        Self
    }

    fn set_source(base_url: &str) {
        let host = extract_host(base_url);
        if let Ok(mut s) = DL_SOURCE.lock() {
            *s = host.to_string();
        }
    }

    fn reset_bytes() {
        DL_DONE_BYTES.store(0, Ordering::Relaxed);
    }

    fn add_bytes(n: u64) {
        DL_DONE_BYTES.fetch_add(n, Ordering::Relaxed);
    }
}

impl Drop for DownloadProgressGuard {
    fn drop(&mut self) {
        DL_ACTIVE.store(false, Ordering::Release);
    }
}

pub fn download_progress_json() -> Value {
    let active = DL_ACTIVE.load(Ordering::Acquire);
    let downloaded_bytes = DL_DONE_BYTES.load(Ordering::Relaxed);
    let total_bytes = DL_TOTAL_BYTES.load(Ordering::Relaxed);
    let source = DL_SOURCE.lock().map(|s| s.clone()).unwrap_or_default();
    json!({
        "active": active,
        "downloaded_bytes": downloaded_bytes,
        "total_bytes": total_bytes,
        "source": source,
    })
}

fn extract_host(url: &str) -> &str {
    let rest = url
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(url);
    rest.split('/').next().unwrap_or(rest)
}

fn default_url_path(base_url: &str) -> Option<&str> {
    let (_, after_scheme) = base_url.split_once("://")?;
    let idx = after_scheme.find('/')?;
    Some(after_scheme[idx..].trim_end_matches('/'))
}

fn expand_mirror_candidates(mirror: &str, default_base: &str) -> Vec<String> {
    let trimmed = mirror.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut out = vec![trimmed.to_string()];
    // If a user enters a bare host like "https://hf-mirror.com", also try appending
    // the repository/tag path from default_base in case it's a Hugging Face mirror root.
    if let Some((_, after_scheme)) = trimmed.split_once("://") {
        if !after_scheme.contains('/') {
            if let Some(path) = default_url_path(default_base) {
                out.push(format!("{trimmed}{path}"));
            }
        }
    }
    out
}

pub fn file_hash(path: &Path) -> Result<String, String> {
    let mut hash = Sha256::new();
    io::copy(
        &mut fs::File::open(path).map_err(|e| e.to_string())?,
        &mut hash,
    )
    .map_err(|e| e.to_string())?;
    Ok(format!("{:x}", hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_size_is_not_a_checksum() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fixture.json");
        fs::write(&path, b"abc").unwrap();
        let asset = Asset {
            name: "fixture.json".into(),
            bytes: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        };
        verify(&path, &asset).unwrap();
        fs::write(&path, b"abd").unwrap();
        assert!(verify(&path, &asset).is_err());
    }

    #[test]
    fn expand_mirror_tries_exact_and_hf_repo_path_for_bare_host() {
        let default_base =
            "https://huggingface.co/Wolala/picoet-mouth-models/resolve/mouth50-lite-v2";
        assert_eq!(
            expand_mirror_candidates("https://hf-mirror.com", default_base),
            vec![
                "https://hf-mirror.com".to_string(),
                "https://hf-mirror.com/Wolala/picoet-mouth-models/resolve/mouth50-lite-v2"
                    .to_string(),
            ]
        );
        assert_eq!(
            expand_mirror_candidates("https://my.cdn.example/custom/dir/", default_base),
            vec!["https://my.cdn.example/custom/dir".to_string()]
        );
    }

    #[test]
    fn download_falls_back_to_next_base_when_primary_fails() {
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let body = b"abc";
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req = [0u8; 512];
                let _ = stream.read(&mut req);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body);
            }
        });

        let dead = TcpListener::bind("127.0.0.1:0").unwrap();
        let dead_addr = dead.local_addr().unwrap();
        drop(dead);

        let files = vec![Asset {
            name: "fixture.json".into(),
            bytes: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        }];
        let tmp = tempfile::tempdir().unwrap();
        let bases = vec![format!("http://{dead_addr}"), format!("http://{addr}")];
        let stage = download_into_stage(tmp.path(), &files, &bases).unwrap();
        verify(&stage.path().join("fixture.json"), &files[0]).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn download_failure_is_prefixed_for_clear_error_routing() {
        use std::net::TcpListener;
        let dead = TcpListener::bind("127.0.0.1:0").unwrap();
        let dead_addr = dead.local_addr().unwrap();
        drop(dead);
        let files = vec![Asset {
            name: "fixture.json".into(),
            bytes: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        }];
        let tmp = tempfile::tempdir().unwrap();
        let err = download_into_stage(tmp.path(), &files, &[format!("http://{dead_addr}")])
            .unwrap_err();
        assert!(
            err.starts_with("Model download failed ("),
            "got: {err}"
        );
    }

    #[test]
    fn release_mirror_installs_complete_verified_directory() {
        let Ok(mirror) = std::env::var("PICOET_TEST_RELEASE_MIRROR") else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let installed = download(tmp.path(), &mirror).unwrap();
        let path = Path::new(&installed);
        let sidecar =
            serde_json::from_slice(&fs::read(path.with_extension("json")).unwrap()).unwrap();
        assert!(is_release_pair(path, &sidecar).unwrap());
        assert!(path.with_file_name("LICENSE-DINOV3.md").is_file());
        assert_eq!(download(tmp.path(), &mirror).unwrap(), installed);
    }
}

fn verify(path: &Path, asset: &Asset) -> Result<(), String> {
    if fs::metadata(path).map_err(|e| e.to_string())?.len() != asset.bytes
        || file_hash(path)? != asset.sha256
    {
        return Err(format!("Checksum mismatch: {}", asset.name));
    }
    Ok(())
}

fn manifest() -> Manifest {
    serde_json::from_str(include_str!("../default-model.json"))
        .expect("invalid bundled model catalog")
}

pub fn default_model_id() -> String {
    manifest().model_id
}

pub fn is_release_pair(path: &Path, sidecar: &serde_json::Value) -> Result<bool, String> {
    let manifest = manifest();
    let is_release_id = sidecar["model_id"].as_str() == Some(&manifest.model_id);
    if is_release_id {
        if sidecar.get("personal_lora").is_some() || sidecar["candidate_only"] != false {
            return Err("Conflicting release model_id metadata".to_string());
        }
    } else {
        if let Some(pl) = sidecar.get("personal_lora") {
            if !pl.is_object() {
                return Err("Invalid personal_lora metadata in model manifest".to_string());
            }
        }
        return Ok(false);
    }
    for asset in manifest.files {
        match asset.name.rsplit('.').next() {
            Some("onnx") => verify(path, &asset)?,
            Some("json") => verify(&path.with_extension("json"), &asset)?,
            _ => (),
        }
    }
    Ok(true)
}

fn candidate_bases(manifest: &Manifest, mirror: &str) -> Vec<String> {
    let custom = expand_mirror_candidates(mirror, &manifest.base_url);
    if !custom.is_empty() {
        return custom;
    }
    let mut bases = vec![manifest.base_url.trim_end_matches('/').to_string()];
    for url in &manifest.fallback_urls {
        let u = url.trim().trim_end_matches('/');
        if !u.is_empty() && !bases.iter().any(|b| b == u) {
            bases.push(u.to_string());
        }
    }
    bases
}

fn format_download_error(hosts: &str, err: String) -> String {
    if err.starts_with("Checksum mismatch:")
        || err.starts_with("Model download failed")
        || err.starts_with("Model save failed:")
    {
        err
    } else if hosts.is_empty() {
        format!("Model download failed: {err}")
    } else {
        format!("Model download failed ({hosts}): {err}")
    }
}

fn format_save_error(err: impl std::fmt::Display) -> String {
    format!("Model save failed: {err}")
}

fn download_into_stage(
    models: &Path,
    files: &[Asset],
    bases: &[String],
) -> Result<tempfile::TempDir, String> {
    let total_bytes: u64 = files.iter().map(|a| a.bytes).sum();
    let _progress = DownloadProgressGuard::start(total_bytes);
    // Small files (LICENSE-DINOV3.md / .json, listed first) use a short 12s timeout so a
    // blocked primary host (e.g. TLS stall) fails over quickly to hf-mirror.com; the large
    // .onnx file uses a 300s transfer budget once the host is confirmed reachable.
    let probe_client = reqwest::blocking::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(8))
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|e| format_download_error("", e.to_string()))?;
    let download_client = reqwest::blocking::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(8))
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|e| format_download_error("", e.to_string()))?;
    let mut attempted_hosts: Vec<String> = Vec::new();
    let mut last_err = String::from("Model download failed: No download URL configured");
    let mut buf = vec![0u8; 64 * 1024];
    for base in bases {
        let host = extract_host(base).to_string();
        if !host.is_empty() && !attempted_hosts.iter().any(|h| h == &host) {
            attempted_hosts.push(host);
        }
        DownloadProgressGuard::set_source(base);
        DownloadProgressGuard::reset_bytes();
        let stage = tempfile::tempdir_in(models).map_err(format_save_error)?;
        let mut ok = true;
        for asset in files {
            let path = stage.path().join(&asset.name);
            let client = if asset.bytes <= 256 * 1024 {
                &probe_client
            } else {
                &download_client
            };
            let mut response = match client
                .get(format!("{base}/{}", asset.name))
                .send()
                .and_then(|r| r.error_for_status())
            {
                Ok(r) => r,
                Err(e) => {
                    last_err = e.to_string();
                    ok = false;
                    break;
                }
            };
            let mut out = fs::File::create(&path).map_err(format_save_error)?;
            loop {
                match response.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        out.write_all(&buf[..n]).map_err(format_save_error)?;
                        DownloadProgressGuard::add_bytes(n as u64);
                    }
                    Err(e) => {
                        last_err = e.to_string();
                        ok = false;
                        break;
                    }
                }
            }
            if !ok {
                break;
            }
            out.flush().map_err(format_save_error)?;
            if let Err(err) = verify(&path, asset) {
                last_err = err;
                ok = false;
                break;
            }
        }
        if ok {
            return Ok(stage);
        }
    }
    let hosts_summary = attempted_hosts.join(", ");
    Err(format_download_error(&hosts_summary, last_err))
}

pub fn download(root: &Path, mirror: &str) -> Result<String, String> {
    let _single_flight = DL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let manifest = manifest();
    let bases = candidate_bases(&manifest, mirror);
    let models = root.join("models");
    let dest = models.join("mouth50-lite-v2");
    let dest_valid = dest.is_dir()
        && manifest
            .files
            .iter()
            .all(|asset| verify(&dest.join(&asset.name), asset).is_ok());
    if !dest_valid {
        fs::create_dir_all(&models).map_err(format_save_error)?;
        let stage = download_into_stage(&models, &manifest.files, &bases)?;
        let stage_path = stage.keep();
        let mut last_err = None;
        for attempt in 0..6u32 {
            if dest.exists() {
                let rm_res = if dest.is_dir() {
                    fs::remove_dir_all(&dest)
                } else {
                    fs::remove_file(&dest)
                };
                if let Err(err) = rm_res {
                    let transient = matches!(err.raw_os_error(), Some(5 | 32));
                    if transient && attempt < 5 {
                        std::thread::sleep(std::time::Duration::from_millis(50 * (1u64 << attempt)));
                        continue;
                    }
                    last_err = Some(err);
                    break;
                }
            }
            match fs::rename(&stage_path, &dest) {
                Ok(()) => {
                    last_err = None;
                    break;
                }
                Err(err) => {
                    let transient = matches!(err.raw_os_error(), Some(5 | 32));
                    if transient && attempt < 5 {
                        std::thread::sleep(std::time::Duration::from_millis(50 * (1u64 << attempt)));
                        continue;
                    }
                    last_err = Some(err);
                    break;
                }
            }
        }
        if let Some(e) = last_err {
            let _ = fs::remove_dir_all(&stage_path);
            let raced_valid = dest.is_dir()
                && manifest
                    .files
                    .iter()
                    .all(|asset| verify(&dest.join(&asset.name), asset).is_ok());
            if !raced_valid {
                return Err(format_save_error(e));
            }
        }
    }
    for asset in &manifest.files {
        verify(&dest.join(&asset.name), asset)?;
    }
    let onnx_name = manifest
        .files
        .iter()
        .find(|a| a.name.ends_with(".onnx"))
        .map(|a| a.name.as_str())
        .ok_or("Default model manifest missing .onnx entry")?;
    Ok(dest.join(onnx_name).to_string_lossy().into_owned())
}
