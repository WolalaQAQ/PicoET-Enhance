use crate::face_schema::channel_index;
use crate::fonc_online::FastCosineHead;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

pub const PROFILE_VERSION: u32 = 2;
pub const FRAMES: usize = 15;

// Legacy v1 7-step hyperparameters (kept for legacy `command()` SciPy parity).
const LEGACY_LAMBDA: f64 = 0.01;
const LEGACY_Y_POS: f64 = 0.90;
const LEGACY_Y_NEG: f64 = 0.01;

// Finalized v2 24-channel hyperparameters (eval_user_fewshot_curated24.py::RECOMMENDED_V2_CONFIG).
pub const V2_LAMBDA: f64 = 0.03;
pub const V2_Y_POS: f64 = 0.90;
pub const V2_Y_NEG: f64 = 0.002;
pub const V2_W_HARD: f64 = 2.0;

pub const ANCHOR_STEPS: [&str; 2] = ["neutral", "JawOpen"];

pub const GROUP_TONGUE: [&str; 6] = [
    "TongueOut",
    "TongueLeft",
    "TongueRight",
    "TongueUp",
    "TongueDown",
    "TongueRoll",
];

pub const GROUP_CHEEK_CORNER: [&str; 6] = [
    "CheekPuffLeft",
    "CheekPuffRight",
    "CheekSuckLeft",
    "CheekSuckRight",
    "MouthTightenerLeft",
    "MouthTightenerRight",
];

pub const GROUP_LIPS_SPLIT: [&str; 6] = [
    "MouthUpperLeft",
    "MouthUpperRight",
    "MouthLowerLeft",
    "MouthLowerRight",
    "LipFunnelUpper",
    "LipFunnelLower",
];

pub const GROUP_MOUTH_EXPR: [&str; 6] = [
    "MouthSmileL",
    "MouthSmileR",
    "MouthFrownL",
    "MouthFrownR",
    "MouthUpperUpL",
    "MouthUpperUpR",
];

pub const CURATED_GROUPS: [(&str, &[&str]); 4] = [
    ("tongue", &GROUP_TONGUE),
    ("cheek_corner", &GROUP_CHEEK_CORNER),
    ("lips_split", &GROUP_LIPS_SPLIT),
    ("mouth_expr", &GROUP_MOUTH_EXPR),
];

pub const CURATED_24: [&str; 24] = [
    "TongueOut",
    "TongueLeft",
    "TongueRight",
    "TongueUp",
    "TongueDown",
    "TongueRoll",
    "CheekPuffLeft",
    "CheekPuffRight",
    "CheekSuckLeft",
    "CheekSuckRight",
    "MouthTightenerLeft",
    "MouthTightenerRight",
    "MouthUpperLeft",
    "MouthUpperRight",
    "MouthLowerLeft",
    "MouthLowerRight",
    "LipFunnelUpper",
    "LipFunnelLower",
    "MouthSmileL",
    "MouthSmileR",
    "MouthFrownL",
    "MouthFrownR",
    "MouthUpperUpL",
    "MouthUpperUpR",
];

pub const CURATED_STEPS: [&str; 26] = [
    "neutral",
    "JawOpen",
    "TongueOut",
    "TongueLeft",
    "TongueRight",
    "TongueUp",
    "TongueDown",
    "TongueRoll",
    "CheekPuffLeft",
    "CheekPuffRight",
    "CheekSuckLeft",
    "CheekSuckRight",
    "MouthTightenerLeft",
    "MouthTightenerRight",
    "MouthUpperLeft",
    "MouthUpperRight",
    "MouthLowerLeft",
    "MouthLowerRight",
    "LipFunnelUpper",
    "LipFunnelLower",
    "MouthSmileL",
    "MouthSmileR",
    "MouthFrownL",
    "MouthFrownR",
    "MouthUpperUpL",
    "MouthUpperUpR",
];

pub const LEGACY_TONGUE_STEPS: [&str; 7] = [
    "neutral",
    "TongueOut",
    "TongueLeft",
    "TongueRight",
    "TongueUp",
    "TongueDown",
    "TongueRoll",
];

pub const PLAN_IDS: [&str; 5] = [
    "tongue",
    "cheek_corner",
    "lips_split",
    "mouth_expr",
    "curated_all",
];

pub fn is_curated_step(step_id: &str) -> bool {
    CURATED_STEPS.contains(&step_id)
}

pub fn group_for_channel(channel: &str) -> Option<&'static str> {
    CURATED_GROUPS
        .iter()
        .find_map(|&(gid, chs)| if chs.contains(&channel) { Some(gid) } else { None })
}

pub fn group_channels(group_id: &str) -> Option<&'static [&'static str]> {
    CURATED_GROUPS
        .iter()
        .find_map(|&(gid, chs)| if gid == group_id { Some(chs) } else { None })
}

pub fn plan_steps(plan_id: &str) -> Option<Vec<&'static str>> {
    match plan_id {
        "curated_all" => Some(CURATED_STEPS.to_vec()),
        other => group_channels(other).map(|chs| {
            let mut steps = Vec::with_capacity(2 + chs.len());
            steps.extend_from_slice(&ANCHOR_STEPS);
            steps.extend_from_slice(chs);
            steps
        }),
    }
}

pub fn plan_channels(plan_id: &str) -> Option<Vec<&'static str>> {
    match plan_id {
        "curated_all" => Some(CURATED_24.to_vec()),
        other => group_channels(other).map(|chs| chs.to_vec()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StepLabel {
    Positive,
    Negative,
    HardNegative,
}

#[derive(Debug, Clone, Copy)]
struct FitParams {
    lambda: f64,
    y_pos: f64,
    y_neg: f64,
    w_hard: f64,
    norm_neg: bool,
}

const LEGACY_FIT_PARAMS: FitParams = FitParams {
    lambda: LEGACY_LAMBDA,
    y_pos: LEGACY_Y_POS,
    y_neg: LEGACY_Y_NEG,
    w_hard: 1.0,
    norm_neg: true,
};

const V2_FIT_PARAMS: FitParams = FitParams {
    lambda: V2_LAMBDA,
    y_pos: V2_Y_POS,
    y_neg: V2_Y_NEG,
    w_hard: V2_W_HARD,
    norm_neg: true,
};

// Legacy 7-step label matrix: directional gestures do not label protrusion; a rolled tongue can also be up.
fn legacy_label(step: usize, channel: usize) -> Option<bool> {
    if step == channel + 1 {
        Some(true)
    } else if (channel == 0 && step != 0) || (channel == 3 && step == 6) {
        None
    } else {
        Some(false)
    }
}

/// Principled v2 `intra_clean` label matrix across all 26 curated steps x 24 curated channels.
/// Mirrors `eval_user_fewshot_curated24.py::label_for_step(..., variant="intra_clean")`.
fn v2_label(step_id: &str, channel: &str) -> Option<StepLabel> {
    if step_id == channel {
        return Some(StepLabel::Positive);
    }
    let ch_g = group_for_channel(channel)?;
    if step_id == "neutral" {
        return Some(StepLabel::Negative);
    }
    if step_id == "JawOpen" {
        return Some(if ch_g == "tongue" {
            StepLabel::HardNegative
        } else {
            StepLabel::Negative
        });
    }
    let step_g = group_for_channel(step_id)?;
    if step_g == ch_g {
        return match ch_g {
            "tongue" => {
                if channel == "TongueOut" || (channel == "TongueUp" && step_id == "TongueRoll") {
                    None
                } else {
                    Some(StepLabel::HardNegative)
                }
            }
            "cheek_corner" => {
                let is_puff = |s: &str| matches!(s, "CheekPuffLeft" | "CheekPuffRight");
                let is_tight =
                    |s: &str| matches!(s, "MouthTightenerLeft" | "MouthTightenerRight");
                if (is_puff(channel) && is_tight(step_id))
                    || (is_tight(channel) && is_puff(step_id))
                {
                    None
                } else {
                    Some(StepLabel::HardNegative)
                }
            }
            "lips_split" => {
                let is_funnel = |s: &str| matches!(s, "LipFunnelUpper" | "LipFunnelLower");
                if is_funnel(channel) != is_funnel(step_id) {
                    None
                } else {
                    Some(StepLabel::HardNegative)
                }
            }
            "mouth_expr" => {
                let is_upper = |s: &str| matches!(s, "MouthUpperUpL" | "MouthUpperUpR");
                let is_smile = |s: &str| matches!(s, "MouthSmileL" | "MouthSmileR");
                let is_frown = |s: &str| matches!(s, "MouthFrownL" | "MouthFrownR");
                if (is_upper(channel) && (is_smile(step_id) || is_frown(step_id)))
                    || ((is_smile(channel) || is_frown(channel)) && is_upper(step_id))
                {
                    None
                } else {
                    Some(StepLabel::HardNegative)
                }
            }
            _ => None,
        };
    }

    // Cross-group: any non-tongue pose keeps the tongue inside the mouth.
    if ch_g == "tongue" {
        Some(StepLabel::Negative)
    } else {
        None
    }
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn native_prior_row(native: &FastCosineHead, ch_idx: usize) -> Result<Vec<f64>, String> {
    let dim = native.dim;
    if dim == 0 || native.w_unit.len() != 50 * dim {
        return Err(format!(
            "Invalid native cosine head dimensions (dim={dim}, w_unit={})",
            native.w_unit.len()
        ));
    }
    if ch_idx >= 50 {
        return Err(format!("Channel index out of range: {ch_idx}"));
    }
    let start = ch_idx * dim;
    let scale = native.scale[ch_idx];
    let mut prior = Vec::with_capacity(dim + 1);
    for &w in &native.w_unit[start..start + dim] {
        prior.push((w * scale) as f64);
    }
    prior.push(native.bias[ch_idx] as f64);
    Ok(prior)
}

/// Damped Newton with a conjugate-gradient Hessian solve for a single channel.
/// Works for any feature dimension `dim` (`prior.len() == dim + 1`).
fn fit_observed(
    observed: &[(&[f64], bool, f64)],
    prior: Vec<f64>,
    params: FitParams,
) -> Result<Vec<f32>, String> {
    let n_feat = prior.len();
    let positives = observed.iter().filter(|(_, pos, _)| *pos).count();
    let negatives = observed.len() - positives;
    if positives == 0 || negatives == 0 {
        return Ok(prior.into_iter().map(|w| w as f32).collect());
    }
    let neg_mult_sum: f64 = observed
        .iter()
        .filter(|(_, pos, _)| !*pos)
        .map(|(_, _, m)| *m)
        .sum();
    if neg_mult_sum <= 0.0 {
        return Ok(prior.into_iter().map(|w| w as f32).collect());
    }

    let weights: Vec<f64> = observed
        .iter()
        .map(|(_, pos, m)| {
            if *pos {
                0.5 / (positives as f64)
            } else if params.norm_neg {
                (0.5 / neg_mult_sum) * *m
            } else {
                (0.5 / (negatives as f64)) * *m
            }
        })
        .collect();
    let targets: Vec<f64> = observed
        .iter()
        .map(|(_, pos, _)| if *pos { params.y_pos } else { params.y_neg })
        .collect();

    let lam = params.lambda;
    let mut coef = prior.clone();
    let mut grad = vec![0.0f64; n_feat];
    let mut curvature = vec![0.0f64; observed.len()];
    let mut delta = vec![0.0f64; n_feat];
    let mut product = vec![0.0f64; n_feat];

    for _ in 0..50 {
        for i in 0..n_feat {
            grad[i] = lam * (coef[i] - prior[i]);
        }
        for (idx, (&(x, _, _), (&w, &y))) in observed
            .iter()
            .zip(weights.iter().zip(&targets))
            .enumerate()
        {
            let p = 1.0 / (1.0 + (-dot(x, &coef)).exp());
            let residual = w * (p - y);
            curvature[idx] = w * p * (1.0 - p);
            for (g, &v) in grad.iter_mut().zip(x) {
                *g += residual * v;
            }
        }
        if grad.iter().all(|v| v.abs() < 1e-8) {
            return Ok(coef.into_iter().map(|w| w as f32).collect());
        }

        let mut residual = grad.clone();
        let mut direction = residual.clone();
        let mut rr = dot(&residual, &residual);
        delta.fill(0.0);
        for _ in 0..32 {
            for (p, &d) in product.iter_mut().zip(&direction) {
                *p = lam * d;
            }
            for (&(x, _, _), &c) in observed.iter().zip(&curvature) {
                let factor = c * dot(x, &direction);
                for (p, &v) in product.iter_mut().zip(x) {
                    *p += factor * v;
                }
            }
            let denom = dot(&direction, &product);
            if denom <= 1e-30 {
                break;
            }
            let alpha = rr / denom;
            for i in 0..n_feat {
                delta[i] += alpha * direction[i];
                residual[i] -= alpha * product[i];
            }
            let next = dot(&residual, &residual);
            if next < 1e-18 {
                break;
            }
            let beta = next / rr;
            for (d, &r) in direction.iter_mut().zip(&residual) {
                *d = r + beta * *d;
            }
            rr = next;
        }

        // Limit logit step to stay local when starting near a saturated prior.
        let max_change = observed
            .iter()
            .map(|(x, _, _)| dot(x, &delta).abs())
            .fold(1.0, f64::max);
        let damping = (3.0 / max_change).min(1.0);
        for (w, &d) in coef.iter_mut().zip(&delta) {
            *w -= damping * d;
        }
    }
    Err("Personal head did not converge".into())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ProfileV2 {
    version: u32,
    model_id: String,
    sha256: String,
    dim: usize,
    channels: BTreeMap<String, Vec<f32>>,
    #[serde(default)]
    calibrated_groups: Vec<String>,
    #[serde(default)]
    calibrated_channels: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ProfileV1 {
    model_id: String,
    sha256: String,
    rows: Vec<Vec<f32>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StoredProfile {
    V2(ProfileV2),
    V1(ProfileV1),
}

impl ProfileV2 {
    fn from_channels(
        model_id: String,
        sha256: String,
        dim: usize,
        channels: BTreeMap<String, Vec<f32>>,
    ) -> Self {
        let calibrated_channels: Vec<String> = CURATED_24
            .iter()
            .filter(|&&ch| channels.contains_key(ch))
            .map(|&ch| ch.to_string())
            .chain(
                channels
                    .keys()
                    .filter(|k| !CURATED_24.contains(&k.as_str()))
                    .cloned(),
            )
            .collect();
        let calibrated_groups: Vec<String> = CURATED_GROUPS
            .iter()
            .filter(|(_, chs)| chs.iter().all(|&ch| channels.contains_key(ch)))
            .map(|(gid, _)| (*gid).to_string())
            .collect();
        Self {
            version: PROFILE_VERSION,
            model_id,
            sha256,
            dim,
            channels,
            calibrated_groups,
            calibrated_channels,
        }
    }

    fn build_active_rows(&self) -> Result<Vec<(usize, Vec<f32>)>, String> {
        let mut rows = Vec::with_capacity(self.channels.len());
        for (name, weights) in &self.channels {
            let idx = channel_index(name)
                .ok_or_else(|| format!("Unknown channel in personal head: {name}"))?;
            if weights.len() != self.dim + 1 || !weights.iter().all(|v| v.is_finite()) {
                return Err(format!("Invalid weights for channel {name}"));
            }
            rows.push((idx, weights.clone()));
        }
        rows.sort_by_key(|(idx, _)| *idx);
        Ok(rows)
    }
}

pub struct FeatureHead {
    path: PathBuf,
    id: String,
    hash: String,
    profile: Option<ProfileV2>,
    active_rows: Vec<(usize, Vec<f32>)>,
    active_plan: Option<String>,
    step_samples: BTreeMap<String, Vec<Vec<f64>>>,
    skipped_steps: BTreeSet<String>,
    current_step: Option<String>,
    last_ns: Option<u64>,
    recovery_warning: Option<String>,
}

impl FeatureHead {
    pub fn collecting(&self) -> bool {
        self.current_step.is_some()
    }

    pub fn active(&self) -> bool {
        self.profile.is_some() && !self.active_rows.is_empty()
    }

    pub fn dim(&self) -> Option<usize> {
        self.profile.as_ref().map(|p| p.dim)
    }

    pub fn calibrated_channels(&self) -> Vec<String> {
        self.profile
            .as_ref()
            .map(|p| p.calibrated_channels.clone())
            .unwrap_or_default()
    }

    pub fn calibrated_groups(&self) -> Vec<String> {
        self.profile
            .as_ref()
            .map(|p| p.calibrated_groups.clone())
            .unwrap_or_default()
    }

    fn clear_session(&mut self) {
        self.active_plan = None;
        self.step_samples.clear();
        self.skipped_steps.clear();
        self.current_step = None;
        self.last_ns = None;
    }

    fn total_samples(&self) -> usize {
        self.step_samples.values().map(Vec::len).sum()
    }

    fn persist_profile(&mut self, profile: Option<ProfileV2>) -> Result<(), String> {
        match profile {
            Some(p) if !p.channels.is_empty() => {
                let active_rows = p.build_active_rows()?;
                let json = serde_json::to_string(&p).map_err(|e| e.to_string())?;
                crate::config::write_text_atomic(&self.path, &json).map_err(|e| e.to_string())?;
                self.profile = Some(p);
                self.active_rows = active_rows;
            }
            _ => {
                match fs::remove_file(&self.path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.to_string()),
                }
                self.profile = None;
                self.active_rows.clear();
            }
        }
        Ok(())
    }

    pub fn load(dir: PathBuf, id: String, hash: String) -> Result<Self, String> {
        Self::load_inner(dir, id, hash, None, false)
    }

    pub fn load_lenient(
        dir: PathBuf,
        id: String,
        hash: String,
        expected_dim: usize,
    ) -> Result<Self, String> {
        Self::load_inner(dir, id, hash, Some(expected_dim), true)
    }

    fn load_inner(
        dir: PathBuf,
        id: String,
        hash: String,
        expected_dim: Option<usize>,
        recover_corrupt: bool,
    ) -> Result<Self, String> {
        let path = if id.contains(":personal:") {
            use sha2::{Digest, Sha256};
            let mut h = Sha256::new();
            h.update(id.as_bytes());
            let tag = format!("{:x}", h.finalize());
            dir.join(format!("tongue-head-{hash}-{}.json", &tag[..16]))
        } else {
            dir.join(format!("tongue-head-{hash}.json"))
        };
        let parse_profile = |bytes: &[u8]| -> Result<ProfileV2, String> {
            let stored: StoredProfile =
                serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
            let p = match stored {
                StoredProfile::V2(p) => {
                    if p.version != PROFILE_VERSION
                        || p.model_id != id
                        || p.sha256 != hash
                        || p.dim == 0
                        || p.channels.is_empty()
                        || expected_dim.is_some_and(|d| p.dim != d)
                    {
                        return Err("Invalid personal head or model binding".into());
                    }
                    for (name, row) in &p.channels {
                        if channel_index(name).is_none()
                            || row.len() != p.dim + 1
                            || !row.iter().all(|v| v.is_finite())
                        {
                            return Err("Invalid personal head or model binding".into());
                        }
                    }
                    ProfileV2::from_channels(p.model_id, p.sha256, p.dim, p.channels)
                }
                StoredProfile::V1(p) => {
                    if p.model_id != id || p.sha256 != hash || p.rows.len() != 6 {
                        return Err("Invalid personal head or model binding".into());
                    }
                    let row_len = p.rows[0].len();
                    if row_len < 2
                        || !p
                            .rows
                            .iter()
                            .all(|r| r.len() == row_len && r.iter().all(|v| v.is_finite()))
                    {
                        return Err("Invalid personal head or model binding".into());
                    }
                    let dim = row_len - 1;
                    if expected_dim.is_some_and(|d| dim != d) {
                        return Err("Invalid personal head or model binding".into());
                    }
                    let mut channels = BTreeMap::new();
                    for (&name, row) in GROUP_TONGUE.iter().zip(p.rows) {
                        channels.insert(name.to_string(), row);
                    }
                    ProfileV2::from_channels(p.model_id, p.sha256, dim, channels)
                }
            };
            Ok(p)
        };
        let mut recovery_warning = None;
        let profile = match fs::read(&path) {
            Ok(bytes) => match parse_profile(&bytes) {
                Ok(p) => Some(p),
                Err(parse_err) if recover_corrupt => {
                    let corrupt = path.with_extension("json.corrupt");
                    let msg = match fs::rename(&path, &corrupt) {
                        Ok(()) => format!(
                            "Reset invalid personal calibration ({parse_err}); backed up to {}",
                            corrupt.display()
                        ),
                        Err(rename_err) => format!(
                            "Ignored invalid personal calibration ({parse_err}); failed to quarantine {}: {rename_err}",
                            path.display()
                        ),
                    };
                    eprintln!("[feature_head] {msg}");
                    recovery_warning = Some(msg);
                    None
                }
                Err(err) => return Err(err),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.to_string()),
        };
        let active_rows = match &profile {
            Some(p) => p.build_active_rows()?,
            None => Vec::new(),
        };
        Ok(Self {
            path,
            id,
            hash,
            profile,
            active_rows,
            active_plan: None,
            step_samples: BTreeMap::new(),
            skipped_steps: BTreeSet::new(),
            current_step: None,
            last_ns: None,
            recovery_warning,
        })
    }

    /// Legacy 7-step command interface (0=neutral, 1..=6=TongueOut..TongueRoll).
    /// Preserved for backward compatibility and exact SciPy v1 parity.
    pub fn command(
        &mut self,
        action: &str,
        step: usize,
        native: &FastCosineHead,
    ) -> Result<usize, String> {
        match action {
            "start" | "cancel" => {
                self.clear_session();
            }
            "pause" => {
                self.current_step = None;
                self.last_ns = None;
            }
            "step" if step < LEGACY_TONGUE_STEPS.len() => {
                let sid = LEGACY_TONGUE_STEPS[step].to_string();
                self.step_samples.remove(&sid);
                self.skipped_steps.remove(&sid);
                self.current_step = Some(sid);
                self.last_ns = None;
            }
            "skip" if step == 6 => {
                let sid = LEGACY_TONGUE_STEPS[6].to_string();
                self.step_samples.remove(&sid);
                self.skipped_steps.insert(sid);
                self.current_step = None;
                self.last_ns = None;
            }
            "step_status" if step < LEGACY_TONGUE_STEPS.len() => {
                let sid = LEGACY_TONGUE_STEPS[step];
                return Ok(self.step_samples.get(sid).map_or(0, Vec::len));
            }
            "status" => {}
            "finish"
                if LEGACY_TONGUE_STEPS[..6]
                    .iter()
                    .all(|&s| self.step_samples.get(s).map_or(0, Vec::len) == FRAMES)
                    && matches!(
                        self.step_samples.get(LEGACY_TONGUE_STEPS[6]).map_or(0, Vec::len),
                        0 | FRAMES
                    ) =>
            {
                let dim = native.dim;
                let step_vecs: Vec<&[Vec<f64>]> = LEGACY_TONGUE_STEPS
                    .iter()
                    .map(|&s| self.step_samples.get(s).map_or(&[][..], Vec::as_slice))
                    .collect();
                for rows in &step_vecs {
                    if rows.iter().any(|r| r.len() != dim + 1) {
                        return Err("Collected sample dimension mismatch".into());
                    }
                }
                let mut channels = self
                    .profile
                    .as_ref()
                    .filter(|p| p.dim == dim)
                    .map(|p| p.channels.clone())
                    .unwrap_or_default();

                for (j, &ch_name) in GROUP_TONGUE.iter().enumerate() {
                    let ch_idx = channel_index(ch_name).ok_or("Unknown tongue channel")?;
                    let mut observed = Vec::new();
                    for (s_idx, rows) in step_vecs.iter().enumerate() {
                        if let Some(pos) = legacy_label(s_idx, j) {
                            for row in *rows {
                                observed.push((row.as_slice(), pos, 1.0));
                            }
                        }
                    }
                    let has_pos = observed.iter().any(|(_, pos, _)| *pos);
                    if !has_pos {
                        // Skipped TongueRoll keeps native prior (not stored in sparse profile).
                        channels.remove(ch_name);
                        continue;
                    }
                    let prior = native_prior_row(native, ch_idx)?;
                    let fitted = fit_observed(&observed, prior, LEGACY_FIT_PARAMS)?;
                    channels.insert(ch_name.to_string(), fitted);
                }

                let profile = ProfileV2::from_channels(
                    self.id.clone(),
                    self.hash.clone(),
                    dim,
                    channels,
                );
                self.persist_profile(Some(profile))?;
                self.clear_session();
            }
            "reset" => {
                self.persist_profile(None)?;
                self.clear_session();
            }
            _ => return Err("Incomplete or out-of-order calibration step".into()),
        }
        Ok(self.total_samples())
    }

    /// Start a v2 guided calibration plan (`tongue`, `cheek_corner`, `lips_split`, `mouth_expr`, `curated_all`).
    pub fn start_plan(&mut self, plan_id: &str) -> Result<Value, String> {
        let steps = plan_steps(plan_id)
            .ok_or_else(|| format!("Unknown calibration plan: {plan_id}"))?;
        let channels = plan_channels(plan_id).unwrap_or_default();
        self.clear_session();
        self.active_plan = Some(plan_id.to_string());
        Ok(json!({
            "plan_id": plan_id,
            "steps": steps,
            "channels": channels,
            "required_steps": ["neutral"],
            "skippable_steps": steps.iter().copied().filter(|&s| s != "neutral").collect::<Vec<_>>(),
            "frames_per_step": FRAMES,
        }))
    }

    /// Begin collecting frames for a named curated step (`neutral`, `JawOpen`, or any of the 24 curated channels).
    /// Calling again on the same step clears its previously captured frames (redo).
    pub fn step_id(&mut self, step_id: &str) -> Result<usize, String> {
        if !is_curated_step(step_id) {
            return Err(format!("Unknown calibration step: {step_id}"));
        }
        if let Some(ref plan) = self.active_plan {
            let allowed = plan_steps(plan).unwrap_or_default();
            if !allowed.contains(&step_id) {
                return Err(format!("Step {step_id} is not part of plan {plan}"));
            }
        }
        self.step_samples.remove(step_id);
        self.skipped_steps.remove(step_id);
        self.current_step = Some(step_id.to_string());
        self.last_ns = None;
        Ok(self.total_samples())
    }

    /// Skip any curated step except `neutral`. Skipped channels keep their native prior (or existing profile row).
    pub fn skip_id(&mut self, step_id: &str) -> Result<usize, String> {
        if !is_curated_step(step_id) {
            return Err(format!("Unknown calibration step: {step_id}"));
        }
        if step_id == "neutral" {
            return Err("neutral anchor step cannot be skipped".into());
        }
        if let Some(ref plan) = self.active_plan {
            let allowed = plan_steps(plan).unwrap_or_default();
            if !allowed.contains(&step_id) {
                return Err(format!("Step {step_id} is not part of plan {plan}"));
            }
        }
        self.step_samples.remove(step_id);
        self.skipped_steps.insert(step_id.to_string());
        if self.current_step.as_deref() == Some(step_id) {
            self.current_step = None;
            self.last_ns = None;
        }
        Ok(self.total_samples())
    }

    pub fn pause(&mut self) -> usize {
        if let Some(sid) = self.current_step.take() {
            if self
                .step_samples
                .get(&sid)
                .is_some_and(|v| v.len() < FRAMES)
            {
                self.step_samples.remove(&sid);
            }
        }
        self.last_ns = None;
        self.total_samples()
    }

    pub fn cancel(&mut self) {
        self.clear_session();
    }

    pub fn step_status(&self, step_id: &str) -> Result<usize, String> {
        if !is_curated_step(step_id) {
            return Err(format!("Unknown calibration step: {step_id}"));
        }
        Ok(self.step_samples.get(step_id).map_or(0, Vec::len))
    }

    /// Fit all collected pose channels in the current session and merge them incrementally
    /// into the sparse personal profile, preserving previously calibrated channels from other groups.
    pub fn finish_plan(&mut self, native: &FastCosineHead) -> Result<Value, String> {
        let dim = native.dim;
        if dim == 0 || native.w_unit.len() != 50 * dim {
            return Err(format!(
                "Invalid native cosine head dimensions (dim={dim}, w_unit={})",
                native.w_unit.len()
            ));
        }

        let neutral_count = self.step_samples.get("neutral").map_or(0, Vec::len);
        if neutral_count != FRAMES {
            return Err(format!(
                "neutral anchor step requires {FRAMES} frames, got {neutral_count}"
            ));
        }

        // Reject partially collected non-empty steps and validate feature dimensions.
        for (sid, rows) in &self.step_samples {
            if !rows.is_empty() && rows.len() != FRAMES {
                return Err(format!(
                    "Step {sid} is incomplete ({}/{} frames)",
                    rows.len(),
                    FRAMES
                ));
            }
            if rows.iter().any(|r| r.len() != dim + 1) {
                return Err(format!("Sample dimension mismatch in step {sid}"));
            }
        }

        let target_channels: Vec<&'static str> = match self.active_plan.as_deref() {
            Some(plan_id) => plan_channels(plan_id).unwrap_or_else(|| CURATED_24.to_vec()),
            None => CURATED_24.to_vec(),
        };

        let ready_poses: Vec<&'static str> = target_channels
            .iter()
            .copied()
            .filter(|&ch| self.step_samples.get(ch).map_or(0, Vec::len) == FRAMES)
            .collect();
        if ready_poses.is_empty() {
            return Err("No pose steps collected; collect at least one pose before finishing".into());
        }

        // Preserve previously calibrated channels from other groups (incremental merge).
        let mut channels = self
            .profile
            .as_ref()
            .filter(|p| p.dim == dim)
            .map(|p| p.channels.clone())
            .unwrap_or_default();

        for &ch_name in &ready_poses {
            let ch_idx = channel_index(ch_name)
                .ok_or_else(|| format!("Unknown curated channel: {ch_name}"))?;
            let mut observed = Vec::new();
            for (sid, rows) in &self.step_samples {
                if rows.len() != FRAMES {
                    continue;
                }
                if let Some(lbl) = v2_label(sid, ch_name) {
                    let (is_pos, mult) = match lbl {
                        StepLabel::Positive => (true, 1.0),
                        StepLabel::Negative => (false, 1.0),
                        StepLabel::HardNegative => (false, V2_FIT_PARAMS.w_hard),
                    };
                    for row in rows {
                        observed.push((row.as_slice(), is_pos, mult));
                    }
                }
            }
            let prior = native_prior_row(native, ch_idx)?;
            let fitted = fit_observed(&observed, prior, V2_FIT_PARAMS)?;
            channels.insert(ch_name.to_string(), fitted);
        }

        let profile = ProfileV2::from_channels(self.id.clone(), self.hash.clone(), dim, channels);
        self.persist_profile(Some(profile))?;
        self.clear_session();
        Ok(self.describe())
    }

    /// Remove calibrated rows belonging to a single group while preserving all other groups.
    pub fn reset_group(&mut self, group_id: &str) -> Result<Value, String> {
        let group_chs =
            group_channels(group_id).ok_or_else(|| format!("Unknown calibration group: {group_id}"))?;
        if let Some(existing) = &self.profile {
            let mut channels = existing.channels.clone();
            for &ch in group_chs {
                channels.remove(ch);
            }
            if channels.is_empty() {
                self.persist_profile(None)?;
            } else {
                let updated = ProfileV2::from_channels(
                    self.id.clone(),
                    self.hash.clone(),
                    existing.dim,
                    channels,
                );
                self.persist_profile(Some(updated))?;
            }
        }
        Ok(self.describe())
    }

    /// Clear all calibrated channels and delete the persisted profile.
    pub fn reset_all(&mut self) -> Result<Value, String> {
        self.persist_profile(None)?;
        self.clear_session();
        Ok(self.describe())
    }

    /// Unified v2 command dispatcher for IPC wiring.
    pub fn command_v2(
        &mut self,
        action: &str,
        target: Option<&str>,
        native: &FastCosineHead,
    ) -> Result<Value, String> {
        match action {
            "start_plan" => {
                let plan_id = target.ok_or("start_plan requires a plan_id")?;
                self.start_plan(plan_id)
            }
            "step" => {
                let sid = target.ok_or("step requires a step_id")?;
                let total = self.step_id(sid)?;
                Ok(json!({ "step_id": sid, "total_samples": total }))
            }
            "skip" => {
                let sid = target.ok_or("skip requires a step_id")?;
                let total = self.skip_id(sid)?;
                Ok(json!({ "step_id": sid, "skipped": true, "total_samples": total }))
            }
            "pause" => {
                let total = self.pause();
                Ok(json!({ "paused": true, "total_samples": total }))
            }
            "cancel" => {
                self.cancel();
                Ok(self.describe())
            }
            "step_status" => {
                let sid = target.ok_or("step_status requires a step_id")?;
                let frames = self.step_status(sid)?;
                Ok(json!({
                    "step_id": sid,
                    "frames": frames,
                    "required": FRAMES,
                    "complete": frames >= FRAMES,
                    "skipped": self.skipped_steps.contains(sid),
                    "collecting": self.current_step.as_deref() == Some(sid),
                    "current_step": self.current_step,
                }))
            }
            "finish" | "finish_plan" => self.finish_plan(native),
            "reset_group" => {
                let gid = target.ok_or("reset_group requires a group_id")?;
                self.reset_group(gid)
            }
            "reset" => self.reset_all(),
            "describe" | "status" => Ok(self.describe()),
            other => Err(format!("Unknown v2 calibration action: {other}")),
        }
    }

    /// Structured descriptor for UI display (per-group status, calibrated channels, available plans).
    pub fn describe(&self) -> Value {
        let cal_set: BTreeSet<&str> = self
            .profile
            .as_ref()
            .map(|p| p.channels.keys().map(String::as_str).collect())
            .unwrap_or_default();

        let groups: Vec<Value> = CURATED_GROUPS
            .iter()
            .map(|&(gid, chs)| {
                let done: Vec<&str> = chs.iter().copied().filter(|c| cal_set.contains(c)).collect();
                let status = if done.is_empty() {
                    "none"
                } else if done.len() == chs.len() {
                    "complete"
                } else {
                    "partial"
                };
                json!({
                    "id": gid,
                    "channels": chs,
                    "calibrated_channels": done,
                    "calibrated_count": done.len(),
                    "total_count": chs.len(),
                    "status": status,
                })
            })
            .collect();

        let plans: Vec<Value> = PLAN_IDS
            .iter()
            .map(|&pid| {
                let steps = plan_steps(pid).unwrap_or_default();
                let channels = plan_channels(pid).unwrap_or_default();
                let done = channels.iter().filter(|c| cal_set.contains(**c)).count();
                json!({
                    "id": pid,
                    "steps": steps,
                    "channels": channels,
                    "required_steps": ["neutral"],
                    "skippable_steps": steps.iter().copied().filter(|&s| s != "neutral").collect::<Vec<_>>(),
                    "calibrated_count": done,
                    "total_count": channels.len(),
                })
            })
            .collect();

        let step_counts: BTreeMap<&str, usize> = self
            .step_samples
            .iter()
            .map(|(k, v)| (k.as_str(), v.len()))
            .collect();

        json!({
            "version": PROFILE_VERSION,
            "active": self.active(),
            "collecting": self.collecting(),
            "dim": self.dim(),
            "recovery_warning": self.recovery_warning,
            "frames_per_step": FRAMES,
            "calibrated_channels": self.calibrated_channels(),
            "calibrated_groups": self.calibrated_groups(),
            "groups": groups,
            "plans": plans,
            "session": {
                "active_plan": self.active_plan,
                "current_step": self.current_step,
                "total_samples": self.total_samples(),
                "step_counts": step_counts,
                "skipped_steps": self.skipped_steps,
            }
        })
    }

    pub fn collect(&mut self, corrected: &[f32], source_ns: Option<u64>) {
        if self.current_step.is_none() || corrected.is_empty() {
            return;
        }
        let norm = corrected
            .iter()
            .map(|v| v * v)
            .sum::<f32>()
            .sqrt()
            .max(1e-5);
        if let (Some(step_id), Some(ns)) = (self.current_step.as_deref(), source_ns) {
            if self
                .last_ns
                .is_none_or(|prev| ns < prev || (ns - prev) >= 100_000_000)
            {
                let mut row = Vec::with_capacity(corrected.len() + 1);
                for &v in corrected {
                    row.push((v / norm) as f64);
                }
                row.push(1.0);
                let bucket = self.step_samples.entry(step_id.to_string()).or_default();
                bucket.push(row);
                self.last_ns = Some(ns);
                if bucket.len() >= FRAMES {
                    self.current_step = None;
                }
            }
        }
    }

    /// Apply sparse calibrated channel rows in-place. Uncalibrated channels are untouched.
    pub fn apply(&self, corrected: &[f32], p: &mut [f32; 50]) {
        let Some(profile) = &self.profile else {
            return;
        };
        let dim = profile.dim;
        if self.active_rows.is_empty() || corrected.len() != dim {
            return;
        }
        let norm = corrected
            .iter()
            .map(|v| v * v)
            .sum::<f32>()
            .sqrt()
            .max(1e-5);
        let inv_norm = 1.0 / norm;
        for (c, row) in &self.active_rows {
            let dot_w: f32 = corrected.iter().zip(&row[..dim]).map(|(x, w)| x * w).sum();
            let z = row[dim] + dot_w * inv_norm;
            p[*c] = 1.0 / (1.0 + (-z).exp());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::face_schema::CURATED_MODEL_TARGETS;
    use crate::fonc_online::TONGUE_IDXS;
    use std::time::Instant;

    fn zero_native(dim: usize) -> FastCosineHead {
        FastCosineHead {
            dim,
            w_unit: vec![0.0; 50 * dim],
            scale: [1.0; 50],
            bias: [0.0; 50],
        }
    }

    fn collect_step_const(
        head: &mut FeatureHead,
        step_id: &str,
        feat: &[f32],
        ts_ns: &mut u64,
    ) {
        head.step_id(step_id).unwrap();
        for _ in 0..FRAMES {
            head.collect(feat, Some(*ts_ns));
            *ts_ns += 100_000_000;
        }
        assert_eq!(head.step_status(step_id).unwrap(), FRAMES);
        assert!(!head.collecting());
    }

    #[test]
    fn curated_24_matches_schema_targets_and_plans() {
        let schema_set: BTreeSet<&str> = CURATED_MODEL_TARGETS.iter().copied().collect();
        let curated_set: BTreeSet<&str> = CURATED_24.iter().copied().collect();
        assert_eq!(schema_set, curated_set);
        assert_eq!(CURATED_STEPS.len(), 26);
        assert_eq!(plan_steps("curated_all").unwrap().len(), 26);
        assert_eq!(plan_steps("tongue").unwrap().len(), 8);
        assert_eq!(plan_steps("cheek_corner").unwrap().len(), 8);
        assert_eq!(plan_steps("lips_split").unwrap().len(), 8);
        assert_eq!(plan_steps("mouth_expr").unwrap().len(), 8);
        // Check key anatomical ignores & intra-group hard negatives
        assert_eq!(v2_label("TongueRoll", "TongueUp"), None);
        assert_eq!(v2_label("TongueLeft", "TongueOut"), None);
        assert_eq!(v2_label("JawOpen", "TongueOut"), Some(StepLabel::HardNegative));
        assert_eq!(v2_label("JawOpen", "CheekPuffLeft"), Some(StepLabel::Negative));
        assert_eq!(
            v2_label("CheekPuffLeft", "CheekPuffRight"),
            Some(StepLabel::HardNegative)
        );
        assert_eq!(
            v2_label("CheekPuffLeft", "CheekSuckLeft"),
            Some(StepLabel::HardNegative)
        );
        assert_eq!(v2_label("CheekPuffLeft", "MouthTightenerLeft"), None);
        assert_eq!(
            v2_label("MouthUpperLeft", "MouthLowerLeft"),
            Some(StepLabel::HardNegative)
        );
        assert_eq!(
            v2_label("LipFunnelUpper", "LipFunnelLower"),
            Some(StepLabel::HardNegative)
        );
        assert_eq!(v2_label("MouthUpperLeft", "LipFunnelUpper"), None);
        assert_eq!(
            v2_label("MouthSmileL", "MouthSmileR"),
            Some(StepLabel::HardNegative)
        );
        assert_eq!(
            v2_label("MouthSmileL", "MouthFrownL"),
            Some(StepLabel::HardNegative)
        );
        assert_eq!(v2_label("MouthSmileL", "MouthUpperUpL"), None);
    }

    #[test]
    fn seven_steps_match_scipy_reference_and_round_trip() {
        const DIM: usize = 512;
        assert_eq!(legacy_label(6, 3), None);
        assert_eq!(legacy_label(4, 0), None);
        assert_eq!(legacy_label(0, 0), Some(false));
        let dir = tempfile::tempdir().unwrap();
        let load = || {
            FeatureHead::load(dir.path().to_owned(), "fixture".into(), "modelhash".into()).unwrap()
        };
        let mut guide = load();
        let native = zero_native(DIM);
        for step in 0..7 {
            guide.command("step", step, &native).unwrap();
            let mut feature = vec![0.0; DIM];
            feature[step] = 1.0;
            for f in 0..FRAMES {
                guide.collect(&feature, Some(((step * FRAMES + f) as u64) * 100_000_000));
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
        assert_eq!(profile.version, PROFILE_VERSION);
        assert_eq!(profile.dim, DIM);
        for (j, (weight, bias)) in expected.into_iter().enumerate() {
            let row = &profile.channels[GROUP_TONGUE[j]];
            assert!(
                (row[j + 1] - weight).abs() < 1e-5,
                "weight mismatch ch {}: {} vs {}",
                GROUP_TONGUE[j],
                row[j + 1],
                weight
            );
            assert!(
                (row[DIM] - bias).abs() < 1e-5,
                "bias mismatch ch {}: {} vs {}",
                GROUP_TONGUE[j],
                row[DIM],
                bias
            );
        }
        assert_eq!(profile.channels["TongueUp"][6], 0.0);
        assert!(FeatureHead::load(dir.path().into(), "wrong".into(), "modelhash".into()).is_err());
        restored.command("reset", 0, &native).unwrap();
        assert!(!load().active());
    }

    #[test]
    fn pause_redo_cancel_and_skip_tongue_roll_work() {
        const DIM: usize = 512;
        let dir = tempfile::tempdir().unwrap();
        let mut guide =
            FeatureHead::load(dir.path().to_owned(), "fixture".into(), "modelhash".into()).unwrap();
        let mut native = zero_native(DIM);
        let roll_idx = TONGUE_IDXS[5];
        native.w_unit[roll_idx * DIM + 9] = 0.75;
        native.scale[roll_idx] = 2.0;
        native.bias[roll_idx] = -0.25;

        let mut ts_ns = 1_000_000_000u64;
        for step in 0..6 {
            guide.command("step", step, &native).unwrap();
            let mut feature = vec![0.0; DIM];
            feature[step] = 1.0;
            if step == 2 {
                for _ in 0..5 {
                    guide.collect(&feature, Some(ts_ns));
                    ts_ns += 100_000_000;
                }
                assert_eq!(guide.command("step_status", 2, &native).unwrap(), 5);
                guide.command("pause", 2, &native).unwrap();
                assert!(!guide.collecting());
                guide.command("step", 2, &native).unwrap();
                assert_eq!(guide.command("step_status", 2, &native).unwrap(), 0);
            }
            for _ in 0..FRAMES {
                guide.collect(&feature, Some(ts_ns));
                ts_ns += 100_000_000;
            }
            assert_eq!(guide.command("step_status", step, &native).unwrap(), FRAMES);
        }
        guide.command("skip", 6, &native).unwrap();
        assert_eq!(guide.command("step_status", 6, &native).unwrap(), 0);
        guide.command("finish", 0, &native).unwrap();
        assert!(guide.active());
        let profile = guide.profile.as_ref().unwrap();
        // Skipped TongueRoll is not in sparse profile, so apply() leaves native output untouched.
        assert!(!profile.channels.contains_key("TongueRoll"));
        let mut probe = vec![0.0f32; DIM];
        probe[9] = 1.0;
        let mut out = [0.42f32; 50];
        guide.apply(&probe, &mut out);
        assert_eq!(out[roll_idx], 0.42f32);
        // Core tongue channels are fitted.
        assert!(profile.channels["TongueOut"][1] > 1.0);
        assert!(profile.channels["TongueLeft"][2] > 1.0);

        // Starting and cancelling a later calibration preserves the saved profile.
        guide.command("start", 0, &native).unwrap();
        guide.command("step", 0, &native).unwrap();
        guide.command("cancel", 0, &native).unwrap();
        assert!(guide.active());
        assert!(!guide.collecting());
        assert_eq!(guide.command("status", 0, &native).unwrap(), 0);
    }

    #[test]
    fn dynamic_dim_256_and_512_work_and_fit_fast() {
        for dim in [256usize, 512usize] {
            let dir = tempfile::tempdir().unwrap();
            let mut head =
                FeatureHead::load(dir.path().to_owned(), format!("m{dim}"), format!("h{dim}"))
                    .unwrap();
            let native = zero_native(dim);
            head.start_plan("curated_all").unwrap();
            let mut ts_ns = 1_000_000_000u64;
            for (idx, &sid) in CURATED_STEPS.iter().enumerate() {
                // Dense deterministic feature vector (not one-hot) to benchmark realistic CG load.
                let mut feat = vec![0.0f32; dim];
                for j in 0..dim {
                    let phase = ((idx * 31 + j * 17) % 97) as f32 / 97.0 - 0.5;
                    feat[j] = phase * 0.25;
                }
                feat[idx] += 1.2;
                feat[(idx + 13) % dim] -= 0.5;
                collect_step_const(&mut head, sid, &feat, &mut ts_ns);
            }
            let t0 = Instant::now();
            let desc = head.finish_plan(&native).unwrap();
            let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            eprintln!("[bench] 24-ch dense fit dim={dim}: {elapsed_ms:.2} ms");
            assert_eq!(desc["dim"], dim);
            assert_eq!(desc["calibrated_channels"].as_array().unwrap().len(), 24);
            assert_eq!(desc["calibrated_groups"].as_array().unwrap().len(), 4);
            // Reload from disk and verify dim + active rows preserved.
            let reloaded =
                FeatureHead::load(dir.path().to_owned(), format!("m{dim}"), format!("h{dim}"))
                    .unwrap();
            assert_eq!(reloaded.dim(), Some(dim));
            assert_eq!(reloaded.calibrated_channels().len(), 24);
            #[cfg(not(debug_assertions))]
            assert!(
                elapsed_ms < 50.0,
                "Release 24-ch fit exceeded 50 ms budget at dim={dim}: {elapsed_ms:.2} ms"
            );
            #[cfg(debug_assertions)]
            assert!(
                elapsed_ms < 10000.0,
                "Debug 24-ch fit unexpectedly slow at dim={dim}: {elapsed_ms:.2} ms"
            );
        }
    }

    #[test]
    fn command_v2_dispatcher_covers_full_lifecycle() {
        const DIM: usize = 32;
        let dir = tempfile::tempdir().unwrap();
        let mut head =
            FeatureHead::load(dir.path().to_owned(), "v2ipc".into(), "ipchash".into()).unwrap();
        let native = zero_native(DIM);
        let mut ts_ns = 1_000_000_000u64;

        let plan = head.command_v2("start_plan", Some("lips_split"), &native).unwrap();
        assert_eq!(plan["plan_id"], "lips_split");
        assert_eq!(plan["steps"].as_array().unwrap().len(), 8);

        // Out-of-plan step is rejected while lips_split is active.
        assert!(head.command_v2("step", Some("TongueOut"), &native).is_err());

        // Collect neutral + LipFunnelUpper + LipFunnelLower, skip lateral shifts and JawOpen.
        for &(sid, idx) in &[("neutral", 0usize), ("LipFunnelUpper", 1), ("LipFunnelLower", 2)] {
            head.command_v2("step", Some(sid), &native).unwrap();
            let mut feat = vec![0.0f32; DIM];
            feat[idx] = 1.0;
            for _ in 0..FRAMES {
                head.collect(&feat, Some(ts_ns));
                ts_ns += 100_000_000;
            }
            let st = head.command_v2("step_status", Some(sid), &native).unwrap();
            assert_eq!(st["complete"], json!(true));
        }
        head.command_v2("pause", None, &native).unwrap();
        for &sid in &["JawOpen", "MouthUpperLeft", "MouthUpperRight", "MouthLowerLeft", "MouthLowerRight"] {
            head.command_v2("skip", Some(sid), &native).unwrap();
        }
        let desc = head.command_v2("finish", None, &native).unwrap();
        assert_eq!(desc["active"], json!(true));
        assert_eq!(
            desc["calibrated_channels"],
            json!(["LipFunnelUpper", "LipFunnelLower"])
        );
        assert_eq!(desc["groups"][2]["status"], json!("partial"));

        // Cancel clears an in-progress session without touching persisted profile.
        head.command_v2("start_plan", Some("tongue"), &native).unwrap();
        head.command_v2("cancel", None, &native).unwrap();
        assert_eq!(head.command_v2("describe", None, &native).unwrap()["active"], json!(true));

        // Reset all clears profile.
        let after_reset = head.command_v2("reset", None, &native).unwrap();
        assert_eq!(after_reset["active"], json!(false));
    }

    #[test]
    fn full_24_channel_parity_with_python_reference() {
        // Exact fixture generated by `eval_user_fewshot_curated24.py --dump-fixture --fixture-dim 32`
        const DIM: usize = 32;
        let dir = tempfile::tempdir().unwrap();
        let mut head =
            FeatureHead::load(dir.path().to_owned(), "pyref".into(), "pyhash".into()).unwrap();
        let mut native = zero_native(DIM);
        for (j, &ch) in CURATED_24.iter().enumerate() {
            let c = channel_index(ch).unwrap();
            native.w_unit[c * DIM + (j * 3 + 1) % DIM] = 0.2 * ((j % 5) as f32 - 2.0);
            native.bias[c] = -0.15;
        }

        head.start_plan("curated_all").unwrap();
        let mut ts_ns = 1_000_000_000u64;
        for (idx, &sid) in CURATED_STEPS.iter().enumerate() {
            let mut feat = vec![0.0f32; DIM];
            feat[idx % DIM] = 1.0;
            feat[(idx * 7 + 3) % DIM] += 0.25;
            collect_step_const(&mut head, sid, &feat, &mut ts_ns);
        }
        head.finish_plan(&native).unwrap();
        let profile = head.profile.as_ref().unwrap();

        let expected: [(&str, f32, f32, f32, f32); 24] = [
            ("TongueOut", 2.2690978f32, -1.1543504f32, -0.1607716f32, -0.6451159f32),
            ("TongueLeft", 2.2766588f32, -1.1757869f32, -0.1627330f32, -0.2253866f32),
            ("TongueRight", 2.2482712f32, -1.1754829f32, -0.1076457f32, -0.2254330f32),
            ("TongueUp", 2.3127792f32, -1.1906360f32, -0.1129816f32, -0.2422893f32),
            ("TongueDown", 2.2320516f32, -1.2143784f32, -0.1046984f32, -0.2195473f32),
            ("TongueRoll", 2.2819529f32, -1.1668483f32, -0.1083073f32, -0.2267528f32),
            ("CheekPuffLeft", 2.0370719f32, -0.8686485f32, -0.4261332f32, -0.3905432f32),
            ("CheekPuffRight", 2.0075419f32, -0.9135024f32, -0.4149549f32, -0.3663454f32),
            ("CheekSuckLeft", 2.2493100f32, -1.0430557f32, -0.2789902f32, -0.3927470f32),
            ("CheekSuckRight", 2.1213143f32, -0.9850307f32, -0.2896203f32, -0.2702067f32),
            ("MouthTightenerLeft", 2.0599144f32, -0.9002526f32, -0.4182401f32, -0.3805777f32),
            ("MouthTightenerRight", 2.0599144f32, -0.9002526f32, -0.4182401f32, -0.3805777f32),
            ("MouthUpperLeft", 2.0755150f32, -0.9218172f32, -0.4129001f32, -0.4129001f32),
            ("MouthUpperRight", 2.0755150f32, -0.9218172f32, -0.4129001f32, -0.4129001f32),
            ("MouthLowerLeft", 2.0755150f32, -0.9218172f32, -0.4129001f32, -0.4129001f32),
            ("MouthLowerRight", 2.0462165f32, -0.8813047f32, -0.4229628f32, -0.4229628f32),
            ("LipFunnelUpper", 2.1232557f32, -0.7631670f32, -0.7237819f32, -0.3949895f32),
            ("LipFunnelLower", 1.9100270f32, -0.6922057f32, -0.7502970f32, -0.9159120f32),
            ("MouthSmileL", 2.0680206f32, -0.9114597f32, -0.4154602f32, -0.4154602f32),
            ("MouthSmileR", 2.2399838f32, -0.9381391f32, -0.4088833f32, -0.4088833f32),
            ("MouthFrownL", 2.0783529f32, -0.9176914f32, -0.4139189f32, -0.4139189f32),
            ("MouthFrownR", 2.0412192f32, -0.8743892f32, -0.5776038f32, -0.4246937f32),
            ("MouthUpperUpL", 1.9511843f32, -0.7494922f32, -0.7288566f32, -0.7288566f32),
            ("MouthUpperUpR", 1.9511843f32, -0.7494922f32, -0.7288566f32, -0.7288566f32),
        ];

        for (ch, exp_diag, exp_bias, exp_w0, exp_w1) in expected {
            let step_idx = CURATED_STEPS.iter().position(|&s| s == ch).unwrap();
            let row = &profile.channels[ch];
            assert!(
                (row[step_idx % DIM] - exp_diag).abs() < 1e-5,
                "{ch} diag: got {} expected {exp_diag}",
                row[step_idx % DIM]
            );
            assert!(
                (row[DIM] - exp_bias).abs() < 1e-5,
                "{ch} bias: got {} expected {exp_bias}",
                row[DIM]
            );
            assert!(
                (row[0] - exp_w0).abs() < 1e-5,
                "{ch} w0: got {} expected {exp_w0}",
                row[0]
            );
            assert!(
                (row[1] - exp_w1).abs() < 1e-5,
                "{ch} w1: got {} expected {exp_w1}",
                row[1]
            );
        }
    }

    #[test]
    fn load_lenient_recovers_from_corrupt_or_dim_mismatched_profile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tongue-head-badhash.json");
        // 1. Malformed JSON.
        fs::write(&path, b"{not-valid-json").unwrap();
        let head = FeatureHead::load_lenient(dir.path().to_owned(), "id1".into(), "badhash".into(), 384).unwrap();
        assert!(!head.active());
        assert!(!path.exists());
        assert!(path.with_extension("json.corrupt").is_file());
        assert!(
            head.recovery_warning
                .as_deref()
                .is_some_and(|w| w.contains("backed up to")),
            "expected backup recovery warning, got {:?}",
            head.recovery_warning
        );

        // 2. Valid V1 profile with wrong feature dimension.
        let v1_wrong_dim = json!({
            "model_id": "id1",
            "sha256": "badhash",
            "rows": vec![vec![0.0f32; 129]; 6]
        });
        fs::write(&path, serde_json::to_vec(&v1_wrong_dim).unwrap()).unwrap();
        let head = FeatureHead::load_lenient(dir.path().to_owned(), "id1".into(), "badhash".into(), 384).unwrap();
        assert!(!head.active());
        assert!(!path.exists());

        // 3. Valid V2 profile with wrong feature dimension.
        let v2_wrong_dim = json!({
            "version": 2,
            "model_id": "id1",
            "sha256": "badhash",
            "dim": 128,
            "channels": {
                "TongueOut": vec![0.0f32; 129]
            },
            "calibrated_groups": ["tongue"],
            "calibrated_channels": ["TongueOut"]
        });
        fs::write(&path, serde_json::to_vec(&v2_wrong_dim).unwrap()).unwrap();
        let head = FeatureHead::load_lenient(dir.path().to_owned(), "id1".into(), "badhash".into(), 384).unwrap();
        assert!(!head.active());
        assert!(!path.exists());

        // 4. Failed quarantine (destination blocked by a directory) still falls back and records diagnostic.
        let corrupt = path.with_extension("json.corrupt");
        let _ = fs::remove_file(&corrupt);
        fs::create_dir(&corrupt).unwrap();
        fs::write(&path, serde_json::to_vec(&v2_wrong_dim).unwrap()).unwrap();
        let head = FeatureHead::load_lenient(dir.path().to_owned(), "id1".into(), "badhash".into(), 384).unwrap();
        assert!(!head.active());
        assert!(
            head.recovery_warning
                .as_deref()
                .is_some_and(|w| w.contains("failed to quarantine")),
            "expected quarantine warning, got {:?}",
            head.recovery_warning
        );
    }

    #[test]
    fn incremental_group_calibration_and_reset_group_preserve_other_groups() {
        const DIM: usize = 64;
        let dir = tempfile::tempdir().unwrap();
        let mut head =
            FeatureHead::load(dir.path().to_owned(), "inc".into(), "inchash".into()).unwrap();
        let native = zero_native(DIM);
        let mut ts_ns = 1_000_000_000u64;

        // 1. Calibrate `tongue` group only.
        head.start_plan("tongue").unwrap();
        for (k, &sid) in plan_steps("tongue").unwrap().iter().enumerate() {
            let mut feat = vec![0.0f32; DIM];
            feat[k] = 1.0;
            collect_step_const(&mut head, sid, &feat, &mut ts_ns);
        }
        let d1 = head.finish_plan(&native).unwrap();
        assert_eq!(d1["calibrated_groups"], json!(["tongue"]));
        let tongue_snapshot: BTreeMap<String, Vec<f32>> = head
            .profile
            .as_ref()
            .unwrap()
            .channels
            .clone();
        assert_eq!(tongue_snapshot.len(), 6);

        // 2. Calibrate `cheek_corner` group incrementally.
        head.start_plan("cheek_corner").unwrap();
        for (k, &sid) in plan_steps("cheek_corner").unwrap().iter().enumerate() {
            let mut feat = vec![0.0f32; DIM];
            feat[16 + k] = 1.0;
            collect_step_const(&mut head, sid, &feat, &mut ts_ns);
        }
        let d2 = head.finish_plan(&native).unwrap();
        assert_eq!(d2["calibrated_groups"], json!(["tongue", "cheek_corner"]));
        assert_eq!(d2["calibrated_channels"].as_array().unwrap().len(), 12);

        // Verify tongue rows are bit-for-bit identical after adding cheek_corner.
        let reloaded =
            FeatureHead::load(dir.path().to_owned(), "inc".into(), "inchash".into()).unwrap();
        let prof = reloaded.profile.as_ref().unwrap();
        for (ch, row) in &tongue_snapshot {
            assert_eq!(&prof.channels[ch], row);
        }
        for &ch in &GROUP_CHEEK_CORNER {
            assert!(prof.channels.contains_key(ch));
        }

        // 3. Reset only `tongue` group -> `cheek_corner` stays intact.
        let mut head2 = reloaded;
        let d3 = head2.reset_group("tongue").unwrap();
        assert_eq!(d3["calibrated_groups"], json!(["cheek_corner"]));
        assert_eq!(d3["calibrated_channels"].as_array().unwrap().len(), 6);
        assert!(head2.active());

        // 4. Reset remaining `cheek_corner` -> profile deleted cleanly.
        let d4 = head2.reset_group("cheek_corner").unwrap();
        assert_eq!(d4["active"], json!(false));
        assert!(!head2.active());
    }

    #[test]
    fn skipping_arbitrary_steps_preserves_native_prior_and_apply_is_sparse() {
        const DIM: usize = 64;
        let dir = tempfile::tempdir().unwrap();
        let mut head =
            FeatureHead::load(dir.path().to_owned(), "skip".into(), "skiphash".into()).unwrap();
        let native = zero_native(DIM);
        let mut ts_ns = 1_000_000_000u64;

        head.start_plan("curated_all").unwrap();
        // Neutral cannot be skipped.
        assert!(head.skip_id("neutral").is_err());

        let skipped = ["JawOpen", "TongueRoll", "MouthUpperLeft"];
        for (idx, &sid) in CURATED_STEPS.iter().enumerate() {
            if skipped.contains(&sid) {
                head.skip_id(sid).unwrap();
                continue;
            }
            let mut feat = vec![0.0f32; DIM];
            feat[idx] = 1.0;
            collect_step_const(&mut head, sid, &feat, &mut ts_ns);
        }
        let desc = head.finish_plan(&native).unwrap();
        assert_eq!(desc["calibrated_channels"].as_array().unwrap().len(), 22);
        // tongue and lips_split should be "partial" (5/6), cheek_corner and mouth_expr "complete" (6/6).
        let groups = desc["groups"].as_array().unwrap();
        assert_eq!(groups[0]["status"], "partial");
        assert_eq!(groups[1]["status"], "complete");
        assert_eq!(groups[2]["status"], "partial");
        assert_eq!(groups[3]["status"], "complete");

        // Verify apply() modifies ONLY the 22 calibrated indices and leaves all 28 others untouched.
        let calibrated_idxs: BTreeSet<usize> = head
            .calibrated_channels()
            .iter()
            .map(|c| channel_index(c).unwrap())
            .collect();
        assert!(!calibrated_idxs.contains(&channel_index("TongueRoll").unwrap()));
        assert!(!calibrated_idxs.contains(&channel_index("MouthUpperLeft").unwrap()));

        let mut feat = vec![0.0f32; DIM];
        feat[2] = 1.0; // TongueOut feature
        let sentinel = [0.314159f32; 50];
        let mut out = sentinel;
        head.apply(&feat, &mut out);
        for i in 0..50 {
            if calibrated_idxs.contains(&i) {
                assert_ne!(out[i], sentinel[i], "calibrated channel {i} was not updated");
            } else {
                assert_eq!(
                    out[i], sentinel[i],
                    "uncalibrated channel {i} was unexpectedly modified"
                );
            }
        }
    }

    #[test]
    fn legacy_v1_json_loads_cleanly_and_applies_only_tongue6() {
        const DIM: usize = 512;
        let dir = tempfile::tempdir().unwrap();
        let hash = "v1hash";
        let path = dir.path().join(format!("tongue-head-{hash}.json"));
        let mut rows = Vec::new();
        for j in 0..6 {
            let mut row = vec![0.0f32; DIM + 1];
            row[j] = 2.5;
            row[DIM] = -0.5;
            rows.push(row);
        }
        let v1_json = json!({
            "model_id": "v24a",
            "sha256": hash,
            "rows": rows,
        });
        fs::write(&path, serde_json::to_string(&v1_json).unwrap()).unwrap();

        let head = FeatureHead::load(dir.path().to_owned(), "v24a".into(), hash.into()).unwrap();
        assert!(head.active());
        assert_eq!(head.dim(), Some(DIM));
        assert_eq!(head.calibrated_groups(), vec!["tongue".to_string()]);
        assert_eq!(head.calibrated_channels().len(), 6);

        let mut feat = vec![0.0f32; DIM];
        feat[0] = 1.0; // TongueOut row[0]=2.5, bias=-0.5 -> sigmoid(2.0)
        let mut out = [0.1234f32; 50];
        head.apply(&feat, &mut out);
        let expected_to = 1.0 / (1.0 + (-2.0f32).exp());
        assert!((out[TONGUE_IDXS[0]] - expected_to).abs() < 1e-6);
        for i in 0..50 {
            if !TONGUE_IDXS.contains(&i) {
                assert_eq!(out[i], 0.1234f32);
            }
        }
    }

    #[test]
    fn pause_cleans_incomplete_bucket_and_backward_timestamp_does_not_stall() {
        const DIM: usize = 32;
        let dir = tempfile::tempdir().unwrap();
        let mut head =
            FeatureHead::load(dir.path().to_owned(), "edge".into(), "edgehash".into()).unwrap();
        let native = zero_native(DIM);
        let mut ts_ns = 10_000_000_000u64;

        head.start_plan("tongue").unwrap();
        let mut f_rest = vec![0.0f32; DIM];
        f_rest[0] = 1.0;
        collect_step_const(&mut head, "neutral", &f_rest, &mut ts_ns);
        let mut f_out = vec![0.0f32; DIM];
        f_out[1] = 1.0;
        collect_step_const(&mut head, "TongueOut", &f_out, &mut ts_ns);

        // Start TongueLeft, collect only 3 frames (incomplete), then pause.
        head.step_id("TongueLeft").unwrap();
        let mut f_left = vec![0.0f32; DIM];
        f_left[2] = 1.0;
        for _ in 0..3 {
            head.collect(&f_left, Some(ts_ns));
            ts_ns += 120_000_000;
        }
        assert_eq!(head.step_status("TongueLeft").unwrap(), 3);
        head.pause();
        // Incomplete bucket must be dropped so finish_plan succeeds cleanly.
        assert_eq!(head.step_status("TongueLeft").unwrap(), 0);

        // Backward sensor clock jump (e.g. headset restart) must not stall sampling.
        head.step_id("TongueRight").unwrap();
        let mut f_right = vec![0.0f32; DIM];
        f_right[3] = 1.0;
        head.collect(&f_right, Some(50_000_000_000));
        assert_eq!(head.step_status("TongueRight").unwrap(), 1);
        // Timestamp jumps backward to 1_000_000_000: must still accept sample!
        let mut reset_ts = 1_000_000_000u64;
        for _ in 1..FRAMES {
            head.collect(&f_right, Some(reset_ts));
            reset_ts += 120_000_000;
        }
        assert_eq!(head.step_status("TongueRight").unwrap(), FRAMES);

        let desc = head.finish_plan(&native).unwrap();
        assert_eq!(desc["calibrated_channels"].as_array().unwrap().len(), 2);
    }
}
