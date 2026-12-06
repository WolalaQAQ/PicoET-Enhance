use picoet_pc_studio_lib::face_model::{FaceModel, PredictContext};
use picoet_pc_studio_lib::{
    face_filter::{FaceFilter, FilterConfig},
    wire::FrameHeader,
};
use serde::Deserialize;
use std::{env, fs, path::PathBuf};

#[derive(Deserialize)]
struct Frame {
    ns: u64,
    p: Vec<f32>,
    redon: bool,
    filtered: Vec<f32>,
}

#[test]
fn python_reference_sequence() {
    let Ok(root) = env::var("PICOET_FONC_PARITY_DIR") else {
        return;
    };
    let root = PathBuf::from(root);
    let mut model = FaceModel::load(env::var("PICOET_FONC_PARITY_MODEL").unwrap(), "cpu").unwrap();
    let frames: Vec<Frame> =
        serde_json::from_slice(&fs::read(root.join("expected.json")).unwrap()).unwrap();
    let mut filter = FaceFilter::new();
    filter.set_fonc(true);
    let config = FilterConfig {
        filter_min_cutoff: Some(2.2),
        filter_beta: 3.5,
        ..Default::default()
    };
    let mut max_filtered = 0f32;
    let mut max = 0f32;
    let mut total = 0f64;
    assert!(!frames.is_empty());
    for (i, frame) in frames.iter().enumerate() {
        let pixels = fs::read(root.join(format!("{i}.gray"))).unwrap();
        let output = model
            .predict_face(
                &pixels,
                PredictContext {
                    session_id: Some(1),
                    source_ns: Some(frame.ns),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(frame.redon, output.redon_trigger, "frame {i}");
        assert_eq!(frame.p.len(), 50);
        if output.redon_trigger {
            filter.clear();
        }
        let header = FrameHeader {
            mouth_sensor_ns: frame.ns,
            session_id: 1,
            payload_bytes: 0,
            flags: 0,
            source_seq: i as u64,
            sensor_ns: frame.ns,
            vendor_ns: 0,
            copy_mono_ns: 0,
            encode_begin_ns: 0,
            encode_end_ns: 0,
            emit_mono_ns: 0,
            eye0_sensor_ns: 0,
            eye1_sensor_ns: 0,
            raw_identity: 0,
            width: 400,
            height: 400,
            raw_crc32: 0,
            quality: 0,
        };
        let filtered = filter.apply(&output.values, output.valid_mask, &header, &config);
        assert_eq!(frame.filtered.len(), 50);
        for (r, p) in filtered.values.iter().zip(&frame.filtered) {
            max_filtered = max_filtered.max((r - p).abs());
        }
        assert!(max_filtered < 1e-4, "filtered frame {i}: {max_filtered}");
        for (c, (p, r)) in frame.p.iter().zip(output.values).enumerate() {
            let error = (p - r).abs();
            max = max.max(error);
            total += error as f64;
            assert!(error < 1e-4, "frame {i} channel {c}: Python {p}, Rust {r}");
        }
    }
    println!(
        "{} frames, filtered max {max_filtered:e}, raw max {max:e}, raw mean {:e}",
        frames.len(),
        total / (50 * frames.len()) as f64
    );
}
