//! Cross-language wire encoder helper for UnifiedPicoModule interop checks.
//! Reads JSON-line requests from stdin and prints JSON-line responses containing
//! base64-encoded MFR1 / TJR1 / TJR2 datagrams produced by the production Rust encoder.

use base64::Engine as _;
use picoet_pc_studio_lib::face_schema::{ALL_VALID, CHANNELS, SCHEMA};
use picoet_pc_studio_lib::wire::{face_result_packet, result_packet, FrameHeader};
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};

fn make_header(req: &Value) -> FrameHeader {
    let seq = req["seq"].as_u64().unwrap_or(0);
    let source_session = req["source_session"]
        .as_u64()
        .or_else(|| req["session"].as_u64())
        .unwrap_or(100);
    let mouth_sensor_ns = req["mouth_sensor_ns"]
        .as_u64()
        .unwrap_or(1_000_000_000u64.saturating_add(seq.saturating_mul(11_111_111)));
    FrameHeader {
        payload_bytes: 0,
        flags: 0,
        session_id: source_session,
        source_seq: seq,
        sensor_ns: mouth_sensor_ns,
        vendor_ns: mouth_sensor_ns,
        copy_mono_ns: 0,
        encode_begin_ns: 0,
        encode_end_ns: 0,
        emit_mono_ns: 0,
        eye0_sensor_ns: 0,
        eye1_sensor_ns: 0,
        mouth_sensor_ns,
        raw_identity: seq,
        width: 400,
        height: 400,
        raw_crc32: 0,
        quality: 95,
    }
}

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let b64 = base64::engine::general_purpose::STANDARD;

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(e) => {
                eprintln!("stdin read error: {e}");
                std::process::exit(1);
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let _ = writeln!(out, "{}", json!({ "error": format!("invalid json: {e}") }));
                let _ = out.flush();
                continue;
            }
        };
        let kind = req["kind"].as_str().unwrap_or("");
        let resp = match kind {
            "schema" => json!({
                "schema": SCHEMA,
                "all_valid": ALL_VALID,
                "channels": CHANNELS.as_slice(),
            }),
            "mfr1" => {
                let header = make_header(&req);
                let output_session = req["output_session"]
                    .as_u64()
                    .or_else(|| req["session"].as_u64())
                    .unwrap_or(100);
                let mask = req["mask"].as_u64().unwrap_or(0);
                let age = req["age"].as_f64().unwrap_or(0.0) as f32;
                let state = req["state"].as_u64().unwrap_or(0) as u32;
                let mut values = [f32::NAN; 50];
                if let Some(arr) = req["values"].as_array() {
                    for (i, item) in arr.iter().take(50).enumerate() {
                        values[i] = item.as_f64().map(|v| v as f32).unwrap_or(f32::NAN);
                    }
                }
                match face_result_packet(&header, output_session, &values, mask, age, state) {
                    Ok(pkt) => json!({ "packet": b64.encode(pkt) }),
                    Err(e) => json!({ "error": e }),
                }
            }
            "tjr" => {
                let header = make_header(&req);
                let output_session = req["output_session"]
                    .as_u64()
                    .or_else(|| req["session"].as_u64())
                    .unwrap_or(100);
                let state = req["state"].as_u64().unwrap_or(1) as u32;
                let left = req["left"].as_f64().unwrap_or(0.0) as f32;
                let right = req["right"].as_f64().unwrap_or(0.0) as f32;
                let tongue_out = req["out"].as_f64().unwrap_or(0.0) as f32;
                let age = req["age"].as_f64().unwrap_or(0.0) as f32;
                let extended = req["extended"].as_bool().unwrap_or(false);
                let up = req["up"].as_f64().unwrap_or(0.0) as f32;
                let down = req["down"].as_f64().unwrap_or(0.0) as f32;
                let roll = req["roll"].as_f64().unwrap_or(0.0) as f32;
                let pkt = result_packet(
                    &header,
                    output_session,
                    state,
                    left,
                    right,
                    tongue_out,
                    age,
                    extended,
                    up,
                    down,
                    roll,
                );
                json!({ "packet": b64.encode(pkt) })
            }
            other => json!({ "error": format!("unknown kind: {other}") }),
        };
        if writeln!(out, "{resp}").is_err() || out.flush().is_err() {
            break;
        }
    }
}
