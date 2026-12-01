//! Causal FONC-Ortho, occlusion gate and rest-floor correction.

use base64::Engine;
use serde::Deserialize;

pub const IDX_JAW: usize = 5;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn area_mean_and_redon_latch_survive_saturated_gap() {
        let mut pixels = vec![255; 160000];
        pixels[0] = 191;
        let (bright, _) = compute_b50_and_glare_400(&pixels);
        assert_eq!(bright[0], 254.);
        assert_eq!(bright[2499], 255.);
        let mut gate = NearFieldOcclusionGate::default();
        let blocked = gate.step(&bright, 0.5);
        assert!(blocked.is_occluded && !blocked.redon_trigger);
        let mut worn = [20.; 2500];
        for y in 0..16 {
            worn[y * 50..y * 50 + 16].fill(100.);
        }
        assert!(gate.step(&worn, 0.01).is_occluded);
        assert!(gate.step(&worn, 0.01).is_occluded);
        assert!(gate.step(&worn, 0.01).redon_trigger);
        assert!(!gate.step(&worn, 0.01).redon_trigger);
        assert_eq!(gate.apply_envelope(&[1.; 50], 0.035), [1.; 50]);
        assert!((gate.apply_envelope(&[1.; 50], 0.09)[0] - (-1f32).exp()).abs() < 1e-6);
    }
}
pub const IDX_TO: usize = 32;
pub const TONGUE_IDXS: [usize; 6] = [32, 33, 34, 35, 36, 43];
pub const TONGUE_DIR_IDXS: [usize; 5] = [33, 34, 35, 36, 43];

#[derive(Debug, Clone, Deserialize)]
pub struct FoncManifest {
    pub enabled: bool,
    pub schema: String,
    pub embedding_dim: usize,
    #[serde(default = "default_beta")]
    pub beta: f32,
    #[serde(default = "default_c_min")]
    pub c_min: f32,
    pub r0_anchor_f32_b64: Option<String>,
    pub r0_anchor: Option<Vec<f32>>,
    pub cosine_head: Option<CosineHeadManifest>,
}
fn default_beta() -> f32 {
    0.80
}
fn default_c_min() -> f32 {
    0.35
}

#[derive(Debug, Clone, Deserialize)]
pub struct CosineHeadManifest {
    pub out_channels: usize,
    pub in_features: usize,
    pub w_unit_f32_b64: String,
    pub scale_f32_b64: String,
    pub bias_f32_b64: String,
}

pub fn decode_f32_le_b64(b64: &str, expected_len: usize) -> Result<Vec<f32>, String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|e| format!("Invalid base64 float32 payload: {e}"))?;
    if bytes.len() != expected_len * 4 {
        return Err(format!(
            "Expected {} bytes ({} f32s), got {}",
            expected_len * 4,
            expected_len,
            bytes.len()
        ));
    }
    let floats: Vec<_> = bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    if !floats.iter().all(|v| v.is_finite()) {
        return Err("Non-finite FONC parameter".into());
    }
    Ok(floats)
}

/// Exact <0.008 ms 400x400 -> 50x50 8x8 area-averaged block map + lower-right IR glare count.
pub fn compute_b50_and_glare_400(gray400: &[u8]) -> ([f32; 2500], usize) {
    debug_assert_eq!(gray400.len(), 400 * 400);
    let mut b50 = [0.0f32; 2500];
    const INV_64: f32 = 1.0 / 64.0;
    for by in 0..50 {
        let y0 = by * 8;
        for bx in 0..50 {
            let x0 = bx * 8;
            let mut sum = 0u16;
            for dy in 0..8 {
                let start = (y0 + dy) * 400 + x0;
                sum += gray400[start..start + 8]
                    .iter()
                    .copied()
                    .map(u16::from)
                    .sum::<u16>();
            }
            b50[by * 50 + bx] = (sum as f32) * INV_64;
        }
    }
    let mut br_glare = 0usize;
    let mut y = 230usize;
    while y < 400 {
        let row = &gray400[y * 400..y * 400 + 400];
        let mut x = 230usize;
        while x < 400 {
            if row[x] >= 215 {
                br_glare += 1;
            }
            x += 4;
        }
        y += 4;
    }
    (b50, br_glare)
}

#[derive(Debug, Clone, Copy)]
pub struct GateDecision {
    pub frame_valid_conf: f32,
    pub is_occluded: bool,
    pub redon_trigger: bool,
    pub occluded_s: f32,
}

#[derive(Debug, Clone)]
pub struct NearFieldOcclusionGate {
    prev_b50: Option<[f32; 2500]>,
    motion: f32,
    occluded: bool,
    occluded_s: f32,
    pending_redon_after_unworn: bool,
    valid_streak: usize,
}

impl Default for NearFieldOcclusionGate {
    fn default() -> Self {
        Self {
            prev_b50: None,
            motion: 0.0,
            occluded: false,
            occluded_s: 0.0,
            pending_redon_after_unworn: false,
            valid_streak: 0,
        }
    }
}

impl NearFieldOcclusionGate {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn step(&mut self, b50: &[f32; 2500], raw_dt_s: f32) -> GateDecision {
        let long_gap = raw_dt_s >= 0.50;
        if long_gap {
            self.pending_redon_after_unworn = true;
            self.prev_b50 = None;
        }

        let mut sum_all = 0.0f64;
        let mut sum_sq = 0.0f64;
        let mut sat_all = 0usize;
        for &v in b50.iter() {
            let vf = v as f64;
            sum_all += vf;
            sum_sq += vf * vf;
            if v >= 180.0 {
                sat_all += 1;
            }
        }
        let mean_v = (sum_all * 0.0004) as f32;
        let std_v = ((sum_sq * 0.0004 - (mean_v as f64) * (mean_v as f64)).max(0.0)).sqrt() as f32;
        let sat180 = (sat_all as f32) * 0.0004;

        let mut tl_sum = 0.0f32;
        for r in 0..16 {
            for c in 0..16 {
                tl_sum += b50[r * 50 + c];
            }
        }
        let tl_mean = tl_sum * (1.0 / 256.0);

        let mut ctr_sum = 0.0f32;
        for r in 12..38 {
            for c in 12..38 {
                ctr_sum += b50[r * 50 + c];
            }
        }
        let ctr_mean = ctr_sum * (1.0 / 676.0);

        let mut br_sum = 0.0f32;
        let mut br_sat = 0usize;
        for r in 28..50 {
            for c in 28..50 {
                let v = b50[r * 50 + c];
                br_sum += v;
                if v >= 180.0 {
                    br_sat += 1;
                }
            }
        }
        let br_mean = br_sum * (1.0 / 484.0);
        let br_sat180 = (br_sat as f32) * (1.0 / 484.0);

        // Outer 6-block border excluding top-left nose [:18, :18] = 876 cells
        let mut nnb_sum = 0.0f32;
        let mut nnb_sat = 0usize;
        for r in 0..50 {
            for c in 0..50 {
                let in_outer = r < 6 || r >= 44 || c < 6 || c >= 44;
                let in_nose = r < 18 && c < 18;
                if in_outer && !in_nose {
                    let v = b50[r * 50 + c];
                    nnb_sum += v;
                    if v >= 180.0 {
                        nnb_sat += 1;
                    }
                }
            }
        }
        let nnb_mean = nnb_sum * (1.0 / 876.0);
        let nnb_sat180 = (nnb_sat as f32) * (1.0 / 876.0);

        let (raw_mot, mot) = if let Some(ref prev) = self.prev_b50 {
            let mut l1 = 0.0f32;
            for i in 0..2500 {
                l1 += (b50[i] - prev[i]).abs();
            }
            let dt_scale = if raw_dt_s > 0.0 {
                (raw_dt_s * 90.0).clamp(0.5, 6.0)
            } else {
                1.0
            };
            let rm = (l1 * 0.0004) / dt_scale;
            (rm, rm / std_v.max(15.0))
        } else {
            (0.0, 0.0)
        };
        self.prev_b50 = Some(*b50);
        self.motion = mot;

        let hard_bad = tl_mean < 38.0
            || mean_v < 13.0
            || std_v < 12.0
            || mean_v > 95.0
            || ctr_mean > 85.0
            || nnb_mean > 42.0
            || br_mean > 35.0
            || sat180 > 0.26
            || nnb_sat180 > 0.10
            || br_sat180 > 0.08
            || nnb_mean > 0.65 * tl_mean
            || br_mean > 0.55 * tl_mean
            || raw_mot > 12.0
            || mot > 0.30;

        let dt_pos = raw_dt_s.max(0.0);
        if hard_bad {
            self.occluded = true;
            self.occluded_s += dt_pos;
            self.valid_streak = 0;
            if self.occluded_s >= 0.15 {
                self.pending_redon_after_unworn = true;
            }
            return GateDecision {
                frame_valid_conf: 0.0,
                is_occluded: true,
                redon_trigger: false,
                occluded_s: self.occluded_s,
            };
        }

        if self.occluded {
            self.valid_streak += 1;
            if self.valid_streak < 2 {
                self.occluded_s += dt_pos;
                return GateDecision {
                    frame_valid_conf: 0.0,
                    is_occluded: true,
                    redon_trigger: false,
                    occluded_s: self.occluded_s,
                };
            }
            self.occluded = false;
            self.occluded_s = 0.0;
        }
        let redon_trigger = std::mem::take(&mut self.pending_redon_after_unworn);

        let mut conf = 1.0f32;
        if br_mean > 24.0 {
            conf = conf.min(((35.0 - br_mean) / 11.0).max(0.25));
        }
        if nnb_mean > 33.0 {
            conf = conf.min(((42.0 - nnb_mean) / 9.0).max(0.25));
        }
        if tl_mean < 48.0 {
            conf = conf.min(((tl_mean - 38.0) / 10.0).max(0.25));
        }
        if raw_mot > 9.0 {
            conf = conf.min(((12.0 - raw_mot) / 3.0).max(0.25));
        }
        if mot > 0.24 {
            conf = conf.min(((0.30 - mot) / 0.06).max(0.25));
        }

        GateDecision {
            frame_valid_conf: conf,
            is_occluded: false,
            redon_trigger,
            occluded_s: 0.0,
        }
    }

    pub fn apply_envelope(&self, last_valid: &[f32; 50], occluded_s: f32) -> [f32; 50] {
        if occluded_s <= 0.035 {
            return *last_valid;
        }
        let decay = (-(occluded_s - 0.035) / 0.055).exp();
        if decay < 0.005 {
            return [0.0f32; 50];
        }
        let mut out = [0.0f32; 50];
        for i in 0..50 {
            out[i] = last_valid[i] * decay;
        }
        out
    }
}

#[derive(Debug, Clone)]
pub struct FastCosineHead {
    pub dim: usize,
    pub w_unit: Vec<f32>, // row-major [50, D]
    pub scale: [f32; 50],
    pub bias: [f32; 50],
}

impl FastCosineHead {
    pub fn forward_probs(&self, h: &[f32]) -> [f32; 50] {
        debug_assert_eq!(h.len(), self.dim);
        let mut nrm_sq = 0.0f32;
        for &v in h {
            nrm_sq += v * v;
        }
        let inv_nrm = 1.0 / nrm_sq.sqrt().max(1e-5);
        let mut out = [0.0f32; 50];
        for c in 0..50 {
            let row = &self.w_unit[c * self.dim..(c + 1) * self.dim];
            let mut dot = 0.0f32;
            for j in 0..self.dim {
                dot += h[j] * row[j];
            }
            let z = ((dot * inv_nrm) * self.scale[c] + self.bias[c]).clamp(-40.0, 40.0);
            out[c] = 1.0 / (1.0 + (-z).exp());
        }
        out
    }
}

#[derive(Debug, Clone)]
struct ReservoirSlot {
    h: Vec<f32>,
    p_sf: [f32; 50],
    e: f32,
    t_s: f32,
}

#[derive(Debug, Clone)]
pub struct OnlineFoncState {
    pub dim: usize,
    pub beta: f32,
    pub c_min: f32,
    pub r0_norm: f32,
    pub r0_unit: Vec<f32>,
    pub head: Option<FastCosineHead>,
    pub gate: NearFieldOcclusionGate,
    slots: Vec<ReservoirSlot>,
    prev_b50: Option<[f32; 2500]>,
    glare_base: f32,
    last_add_t: f32,
    e_min: f32,
    drift_s: f32,
    fast_boost_remaining: usize,
    fast_ramp_active: bool,
    mean_h: Option<Vec<f32>>,
    mean_h_norm: f32,
    pub cached_fonc_delta: Vec<f32>, // [D] passed as [1, D] to ORT "fonc_delta"
    cached_rest_floor_med: [f32; 50],
    pub last_valid_out: [f32; 50],
    prev_source_ns: Option<u64>,
    elapsed_s: f32,
}

impl OnlineFoncState {
    pub fn occluded_output(&mut self, seconds: f32) -> [f32; 50] {
        self.drift_s = 0.;
        self.gate.apply_envelope(&self.last_valid_out, seconds)
    }
    pub fn from_manifest(meta: &FoncManifest) -> Result<Self, String> {
        let d = meta.embedding_dim;
        if !meta.enabled
            || meta.schema != "pico-mouth50-fonc-v1"
            || d == 0
            || d > 4096
            || meta
                .cosine_head
                .as_ref()
                .map(|h| (h.out_channels, h.in_features))
                != Some((50, d))
        {
            return Err("Invalid FONC manifest contract".into());
        }
        let r0 = if let Some(ref b64) = meta.r0_anchor_f32_b64 {
            decode_f32_le_b64(b64, d)?
        } else if let Some(ref v) = meta.r0_anchor {
            if v.len() != d {
                return Err(format!("r0_anchor len {} != {d}", v.len()));
            }
            v.clone()
        } else {
            return Err("Missing r0_anchor in fonc manifest".to_string());
        };
        let r0_norm = r0.iter().map(|v| v * v).sum::<f32>().sqrt();
        if !r0_norm.is_finite() || r0_norm < 1e-6 {
            return Err("Degenerate r0_anchor norm".to_string());
        }
        let r0_unit: Vec<f32> = r0.iter().map(|&v| v / r0_norm).collect();

        let head = if let Some(ref hm) = meta.cosine_head {
            let w_unit = decode_f32_le_b64(&hm.w_unit_f32_b64, 50 * d)?;
            let sc_v = decode_f32_le_b64(&hm.scale_f32_b64, 50)?;
            let bi_v = decode_f32_le_b64(&hm.bias_f32_b64, 50)?;
            let mut scale = [0.0f32; 50];
            let mut bias = [0.0f32; 50];
            scale.copy_from_slice(&sc_v);
            bias.copy_from_slice(&bi_v);
            Some(FastCosineHead {
                dim: d,
                w_unit,
                scale,
                bias,
            })
        } else {
            None
        };

        Ok(Self {
            dim: d,
            beta: meta.beta,
            c_min: meta.c_min,
            r0_norm,
            r0_unit,
            head,
            gate: NearFieldOcclusionGate::default(),
            slots: Vec::with_capacity(8),
            prev_b50: None,
            glare_base: 0.0,
            last_add_t: -1e9,
            e_min: 1e9,
            drift_s: 0.0,
            fast_boost_remaining: 0,
            fast_ramp_active: false,
            mean_h: None,
            mean_h_norm: 0.0,
            cached_fonc_delta: vec![0.0f32; d],
            cached_rest_floor_med: [0.0f32; 50],
            last_valid_out: [0.0f32; 50],
            prev_source_ns: None,
            elapsed_s: 0.0,
        })
    }

    pub fn reset_all(&mut self) {
        self.gate.reset();
        self.reset_reservoir(false);
        self.last_valid_out = [0.0f32; 50];
        self.prev_source_ns = None;
        self.elapsed_s = 0.0;
    }

    pub fn reset_reservoir(&mut self, fast_boost: bool) {
        self.slots.clear();
        self.prev_b50 = None;
        self.glare_base = 0.0;
        self.last_add_t = -1e9;
        self.e_min = 1e9;
        self.drift_s = 0.0;
        self.fast_boost_remaining = if fast_boost { 4 } else { 0 };
        self.fast_ramp_active = fast_boost;
        self.mean_h = None;
        self.mean_h_norm = 0.0;
        self.cached_fonc_delta.fill(0.0);
        self.cached_rest_floor_med = [0.0f32; 50];
    }

    pub fn alpha_ramp(&self) -> f32 {
        if self.mean_h.is_none() {
            return 0.0;
        }
        let rf = if self.fast_ramp_active { 2.0 } else { 4.0 };
        ((self.slots.len() as f32) / rf).min(1.0)
    }

    pub fn step_timing(&mut self, source_ns: Option<u64>) -> (f32, f32) {
        let raw_dt = match (source_ns, self.prev_source_ns) {
            (Some(ns), Some(prev)) => ((ns as i128 - prev as i128) as f64 * 1e-9) as f32,
            _ => 1.0 / 60.0,
        };
        if source_ns.is_some() {
            self.prev_source_ns = source_ns;
        }
        let step_dt = raw_dt.clamp(0.0, 0.10);
        self.elapsed_s += raw_dt.max(0.0);
        (raw_dt, step_dt)
    }

    fn calmness_energy(p_sf: &[f32; 50]) -> (f32, f32) {
        let to = p_sf[IDX_TO];
        let tdir = TONGUE_DIR_IDXS
            .iter()
            .map(|&i| p_sf[i])
            .fold(0.0f32, f32::max);
        let jaw = p_sf[IDX_JAW];
        let mut sorted = *p_sf;
        sorted.sort_by(|a, b| a.total_cmp(b));
        let mx = sorted[49];
        let top5 = (sorted[45] + sorted[46] + sorted[47] + sorted[48] + sorted[49]) * 0.2;
        (
            1.5 * to + 1.0 * tdir + 0.6 * jaw + 0.8 * mx + 0.5 * top5,
            mx,
        )
    }

    pub(crate) fn recompute_reservoir_caches(
        &mut self,
        personal: Option<&crate::feature_head::FeatureHead>,
    ) {
        let k = self.slots.len();
        if k == 0 {
            self.mean_h = None;
            self.mean_h_norm = 0.0;
            self.cached_fonc_delta.fill(0.0);
            self.cached_rest_floor_med = [0.0f32; 50];
            return;
        }
        let inv_k = 1.0 / (k as f32);
        let mut mh = vec![0.0f32; self.dim];
        for s in &self.slots {
            for j in 0..self.dim {
                mh[j] += s.h[j] * inv_k;
            }
        }
        let mh_norm = mh.iter().map(|v| v * v).sum::<f32>().sqrt();
        let proj: f32 = mh.iter().zip(&self.r0_unit).map(|(a, b)| a * b).sum();
        let c_proj = proj.max(self.c_min * self.r0_norm);
        self.mean_h = Some(mh.clone());
        self.mean_h_norm = mh_norm;

        let beta_eff = self.beta * self.alpha_ramp();
        for j in 0..self.dim {
            let delta_perp = mh[j] - c_proj * self.r0_unit[j];
            self.cached_fonc_delta[j] = beta_eff * delta_perp;
        }

        // Compute 8-slot post-FONC median for ProbFloor85
        let mut slot_probs = Vec::with_capacity(k);
        if let Some(ref head) = self.head {
            let mut h_corr = vec![0.0f32; self.dim];
            for s in &self.slots {
                for j in 0..self.dim {
                    h_corr[j] = s.h[j] - self.cached_fonc_delta[j];
                }
                let mut p = head.forward_probs(&h_corr);
                if let Some(personal) = personal {
                    personal.apply(&h_corr, &mut p);
                }
                slot_probs.push(p);
            }
        } else {
            for s in &self.slots {
                slot_probs.push(s.p_sf);
            }
        }
        let mut buf = [0.0f32; 8];
        for c in 0..50 {
            for (i, sp) in slot_probs.iter().enumerate() {
                buf[i] = sp[c];
            }
            let slice = &mut buf[..k];
            slice.sort_by(|a, b| a.total_cmp(b));
            self.cached_rest_floor_med[c] = if k % 2 == 1 {
                slice[k / 2]
            } else {
                0.5 * (slice[k / 2 - 1] + slice[k / 2])
            };
        }
    }

    pub fn postprocess_valid_frame(
        &mut self,
        b50: &[f32; 2500],
        br_glare: usize,
        step_dt_s: f32,
        valid_conf: f32,
        p_ort: &[f32; 50],
        h_pre: &[f32],
        personal: Option<&crate::feature_head::FeatureHead>,
    ) -> [f32; 50] {
        let prior_admission = self.last_add_t;
        if valid_conf < 0.95 {
            self.drift_s = 0.0;
        }
        if valid_conf >= 0.95 {
            let p_sf = if let Some(ref head) = self.head {
                head.forward_probs(h_pre)
            } else {
                *p_ort
            };
            self.update_reservoir(b50, br_glare, step_dt_s, &p_sf, h_pre, personal);
        }

        let mut p_cal = *p_ort;
        let changed = self.last_add_t != prior_admission && self.mean_h.is_some();
        if changed || personal.is_some_and(|head| head.active()) {
            let corrected: Vec<_> = h_pre
                .iter()
                .zip(&self.cached_fonc_delta)
                .map(|(h, d)| h - d)
                .collect();
            if changed {
                p_cal = self.head.as_ref().unwrap().forward_probs(&corrected);
            }
            if let Some(head) = personal {
                head.apply(&corrected, &mut p_cal);
            }
        }
        if self.alpha_ramp() >= 0.50 {
            for i in 0..50 {
                let f = (self.cached_rest_floor_med[i] * 0.85).clamp(0.0, 0.16);
                p_cal[i] = ((p_cal[i] - f) / (1.0 - f).max(1e-3)).clamp(0.0, 1.0);
            }
        }
        if valid_conf < 0.999 {
            for i in 0..50 {
                p_cal[i] = valid_conf * p_cal[i] + (1.0 - valid_conf) * self.last_valid_out[i];
            }
        } else {
            self.last_valid_out = p_cal;
        }
        p_cal
    }

    fn update_reservoir(
        &mut self,
        b50: &[f32; 2500],
        br_glare: usize,
        step_dt_s: f32,
        p_sf: &[f32; 50],
        h_pre: &[f32],
        personal: Option<&crate::feature_head::FeatureHead>,
    ) {
        let motion = if self.prev_b50.is_some() {
            self.gate.motion
        } else {
            0.0
        };
        self.prev_b50 = Some(*b50);

        let is_glare_spike = (br_glare as f32) > (self.glare_base + 4.0);
        let glare_decay = 0.98f32.powf((step_dt_s * 90.0).clamp(0.5, 6.0));
        self.glare_base = glare_decay * self.glare_base
            + (1.0 - glare_decay) * (br_glare as f32).min(self.glare_base + 2.0);
        if !self.slots.is_empty() {
            self.e_min = (self.e_min + 0.002 * step_dt_s.max(0.0)).min(1.0);
        }

        let (e, mx50) = Self::calmness_energy(p_sf);
        let expr_calm = mx50 < 0.30 && e < 0.45;
        if let Some(ref mh) = self.mean_h {
            if motion < 0.045 && !is_glare_spike && expr_calm {
                let h_nrm = h_pre.iter().map(|v| v * v).sum::<f32>().sqrt();
                let dot: f32 = h_pre.iter().zip(mh).map(|(a, b)| a * b).sum();
                let cos = dot / (h_nrm * self.mean_h_norm + 1e-6);
                if cos < 0.80 {
                    self.drift_s += step_dt_s.max(0.0);
                    if self.drift_s >= 1.20 {
                        self.reset_reservoir(true);
                        self.prev_b50 = Some(*b50);
                    }
                } else {
                    self.drift_s = 0.0;
                }
            } else {
                self.drift_s = 0.0;
            }
        }

        let spacing = if self.fast_boost_remaining > 0 {
            0.05
        } else {
            0.20
        };
        let t6_max = TONGUE_IDXS.iter().map(|&i| p_sf[i]).fold(0.0f32, f32::max);
        let eligible = motion < 0.045
            && !is_glare_spike
            && self.drift_s == 0.0
            && p_sf[IDX_TO] < 0.15
            && t6_max < 0.12
            && p_sf[IDX_JAW] < 0.55
            && mx50 < 0.45
            && (self.elapsed_s - self.last_add_t) >= spacing;

        if !eligible {
            return;
        }

        let replace_idx = if self.slots.len() < 8 {
            Some(None)
        } else {
            let (worst_i, worst_e) =
                self.slots
                    .iter()
                    .enumerate()
                    .fold(
                        (0, -1.0f32),
                        |(bi, be), (i, s)| if s.e > be { (i, s.e) } else { (bi, be) },
                    );
            if e < worst_e - 0.03 {
                Some(Some(worst_i))
            } else if e <= self.e_min + 0.08 {
                let oldest_i = self
                    .slots
                    .iter()
                    .enumerate()
                    .fold((0, f32::INFINITY), |(oi, ot), (i, s)| {
                        if s.t_s < ot {
                            (i, s.t_s)
                        } else {
                            (oi, ot)
                        }
                    })
                    .0;
                Some(Some(oldest_i))
            } else {
                None
            }
        };

        if let Some(target_slot) = replace_idx {
            let slot = ReservoirSlot {
                h: h_pre.to_vec(),
                p_sf: *p_sf,
                e,
                t_s: self.elapsed_s,
            };
            match target_slot {
                None => self.slots.push(slot),
                Some(idx) => self.slots[idx] = slot,
            }
            self.last_add_t = self.elapsed_s;
            self.e_min = self.e_min.min(e);
            if self.fast_boost_remaining > 0 {
                self.fast_boost_remaining -= 1;
                if self.fast_boost_remaining == 0 && self.slots.len() >= 4 {
                    self.fast_ramp_active = false;
                }
            } else if self.slots.len() >= 4 {
                self.fast_ramp_active = false;
            }
            self.recompute_reservoir_caches(personal);
        }
    }
}
