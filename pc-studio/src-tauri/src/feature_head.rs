use crate::fonc_online::{FastCosineHead, TONGUE_IDXS};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seven_steps_match_scipy_reference_and_round_trip() {
        assert_eq!(label(6, 3), None);
        assert_eq!(label(4, 0), None);
        assert_eq!(label(0, 0), Some(false));
        let dir = tempfile::tempdir().unwrap();
        let load = || {
            FeatureHead::load(dir.path().to_owned(), "fixture".into(), "modelhash".into()).unwrap()
        };
        let mut guide = load();
        let native = FastCosineHead {
            dim: DIM,
            w_unit: vec![0.; 50 * DIM],
            scale: [1.; 50],
            bias: [0.; 50],
        };
        for step in 0..7 {
            guide.command("step", step, &native).unwrap();
            let mut feature = vec![0.; DIM];
            feature[step] = 1.;
            for f in 0..15 {
                guide.collect(&feature, Some(((step * 15 + f) as u64) * 100_000_000));
            }
        }
        guide.command("finish", 0, &native).unwrap();
        let mut restored = load();
        // eval_user_fewshot_calib.fit_head, one-hot action features, zero-logit prior.
        let expected = [
            (2.1205802, -0.3251774),
            (3.084189, -1.438436),
            (3.084189, -1.438436),
            (3.0110042, -1.3544129),
            (3.084189, -1.438436),
            (3.084189, -1.438436),
        ];
        let profile = restored.profile.as_ref().unwrap();
        for (j, (weight, bias)) in expected.into_iter().enumerate() {
            assert!((profile.rows[j][j + 1] - weight).abs() < 1e-5);
            assert!((profile.rows[j][DIM] - bias).abs() < 1e-5);
        }
        assert_eq!(profile.rows[3][6], 0.);
        assert!(FeatureHead::load(dir.path().into(), "wrong".into(), "modelhash".into()).is_err());
        restored.command("reset", 0, &native).unwrap();
        assert!(!load().active());
    }
}

const DIM: usize = 512;
const FRAMES: usize = 15;
const LAMBDA: f64 = 0.01;

// Directional gestures do not label protrusion. A rolled tongue can also be up.
fn label(step: usize, channel: usize) -> Option<bool> {
    if step == channel + 1 {
        Some(true)
    } else if (channel == 0 && step != 0) || (channel == 3 && step == 6) {
        None
    } else {
        Some(false)
    }
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

// Damped Newton with a conjugate-gradient Hessian solve. The bias is the last
// feature (always 1) and receives the same prior penalty as the other weights.
fn fit(rows: &[Vec<f64>], channel: usize, prior: Vec<f64>) -> Result<Vec<f32>, String> {
    let observed: Vec<_> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, x)| label(i / FRAMES, channel).map(|positive| (x, positive)))
        .collect();
    let positives = observed.iter().filter(|(_, p)| *p).count();
    let negatives = observed.len() - positives;
    let mut coef = prior.clone();
    for _ in 0..50 {
        let mut grad: Vec<_> = coef
            .iter()
            .zip(&prior)
            .map(|(w, b)| LAMBDA * (w - b))
            .collect();
        let mut curvature = Vec::new();
        for &(x, positive) in &observed {
            let p = 1.0 / (1.0 + (-dot(x, &coef)).exp());
            let (y, weight) = if positive {
                (0.90, 0.5 / positives as f64)
            } else {
                (0.01, 0.5 / negatives as f64)
            };
            let residual = weight * (p - y);
            curvature.push(weight * p * (1.0 - p));
            for (g, v) in grad.iter_mut().zip(x) {
                *g += residual * v;
            }
        }
        if grad.iter().all(|v| v.abs() < 1e-8) {
            return Ok(coef.into_iter().map(|w| w as f32).collect());
        }
        let mut residual = grad.clone();
        let mut direction = residual.clone();
        let mut rr = dot(&residual, &residual);
        let mut delta = vec![0.; DIM + 1];
        for _ in 0..32 {
            let mut product: Vec<_> = direction.iter().map(|v| LAMBDA * v).collect();
            for ((x, _), c) in observed.iter().zip(&curvature) {
                let factor = c * dot(x, &direction);
                for (p, v) in product.iter_mut().zip(*x) {
                    *p += factor * v;
                }
            }
            let alpha = rr / dot(&direction, &product);
            for i in 0..delta.len() {
                delta[i] += alpha * direction[i];
                residual[i] -= alpha * product[i];
            }
            let next = dot(&residual, &residual);
            if next < 1e-18 {
                break;
            }
            for (d, r) in direction.iter_mut().zip(&residual) {
                *d = r + next / rr * *d;
            }
            rr = next;
        }
        // Limit change of logit to keep the step local when starting at a saturated prior.
        let max_change = observed
            .iter()
            .map(|(x, _)| dot(x, &delta).abs())
            .fold(1., f64::max);
        let damping = (3. / max_change).min(1.);
        for (w, d) in coef.iter_mut().zip(delta) {
            *w -= damping * d;
        }
    }
    Err("Personal head did not converge".into())
}

#[derive(Serialize, Deserialize)]
struct Profile {
    model_id: String,
    sha256: String,
    rows: Vec<Vec<f32>>,
}

pub struct FeatureHead {
    path: PathBuf,
    id: String,
    hash: String,
    profile: Option<Profile>,
    samples: Vec<Vec<f64>>,
    step: Option<usize>,
    last_ns: Option<u64>,
}

impl FeatureHead {
    pub fn collecting(&self) -> bool {
        self.step.is_some()
    }
    pub fn active(&self) -> bool {
        self.profile.is_some()
    }
    pub fn load(dir: PathBuf, id: String, hash: String) -> Result<Self, String> {
        let path = dir.join(format!("tongue-head-{hash}.json"));
        let profile = match fs::read(&path) {
            Ok(bytes) => {
                let p: Profile = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                if p.model_id != id
                    || p.sha256 != hash
                    || p.rows.len() != 6
                    || !p
                        .rows
                        .iter()
                        .all(|r| r.len() == DIM + 1 && r.iter().all(|v| v.is_finite()))
                {
                    return Err("Invalid personal head or model binding".into());
                }
                Some(p)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.to_string()),
        };
        Ok(Self {
            path,
            id,
            hash,
            profile,
            samples: vec![],
            step: None,
            last_ns: None,
        })
    }
    pub fn command(
        &mut self,
        action: &str,
        step: usize,
        native: &FastCosineHead,
    ) -> Result<usize, String> {
        match action {
            "start" => {
                self.samples.clear();
                self.step = None;
                self.last_ns = None;
            }
            "step" if step < 7 && self.samples.len() == step * FRAMES => {
                self.step = Some(step);
            }
            "status" => {}
            "finish" if self.samples.len() == 7 * FRAMES => {
                let mut rows = Vec::new();
                for (j, &c) in TONGUE_IDXS.iter().enumerate() {
                    let mut prior: Vec<_> = native.w_unit[c * DIM..(c + 1) * DIM]
                        .iter()
                        .map(|v| (v * native.scale[c]) as f64)
                        .collect();
                    prior.push(native.bias[c] as f64);
                    rows.push(fit(&self.samples, j, prior)?);
                }
                let profile = Profile {
                    model_id: self.id.clone(),
                    sha256: self.hash.clone(),
                    rows,
                };
                let json = serde_json::to_string(&profile).map_err(|e| e.to_string())?;
                crate::config::write_text_atomic(&self.path, &json).map_err(|e| e.to_string())?;
                self.profile = Some(profile);
                self.samples.clear();
                self.step = None;
            }
            "reset" => {
                match fs::remove_file(&self.path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.to_string()),
                }
                self.profile = None;
                self.samples.clear();
                self.step = None;
            }
            _ => return Err("Incomplete or out-of-order calibration step".into()),
        }
        Ok(self.samples.len())
    }
    pub fn collect(&mut self, corrected: &[f32], source_ns: Option<u64>) {
        if self.step.is_none() {
            return;
        }
        let norm = corrected
            .iter()
            .map(|v| v * v)
            .sum::<f32>()
            .sqrt()
            .max(1e-5);
        if let (Some(step), Some(ns)) = (self.step, source_ns) {
            if self
                .last_ns
                .is_none_or(|prev| ns.saturating_sub(prev) >= 100_000_000)
            {
                let mut row: Vec<_> = corrected.iter().map(|&v| (v / norm) as f64).collect();
                row.push(1.);
                self.samples.push(row);
                self.last_ns = Some(ns);
                if self.samples.len() == (step + 1) * FRAMES {
                    self.step = None;
                }
            }
        }
    }
    pub fn apply(&self, corrected: &[f32], p: &mut [f32; 50]) {
        if let Some(profile) = &self.profile {
            let norm = corrected
                .iter()
                .map(|v| v * v)
                .sum::<f32>()
                .sqrt()
                .max(1e-5);
            for (&c, row) in TONGUE_IDXS.iter().zip(&profile.rows) {
                let z =
                    row[DIM] + corrected.iter().zip(row).map(|(x, w)| x * w).sum::<f32>() / norm;
                p[c] = 1. / (1. + (-z).exp());
            }
        }
    }
}
