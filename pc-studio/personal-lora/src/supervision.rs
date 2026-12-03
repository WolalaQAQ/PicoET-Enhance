use anyhow::{Context, Result, bail};
use image::imageops::FilterType;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Cursor};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub const CHANNELS_50: [&str; 50] = [
    "CheekPuff",
    "CheekSquintL",
    "CheekSquintR",
    "JawForward",
    "JawLeft",
    "JawOpen",
    "JawRight",
    "MouthClose",
    "MouthDimpleL",
    "MouthDimpleR",
    "MouthFrownL",
    "MouthFrownR",
    "MouthFunnel",
    "MouthLeft",
    "MouthLowerDownL",
    "MouthLowerDownR",
    "MouthPressL",
    "MouthPressR",
    "MouthPucker",
    "MouthRight",
    "MouthRollLower",
    "MouthRollUpper",
    "MouthShrugLower",
    "MouthShrugUpper",
    "MouthSmileL",
    "MouthSmileR",
    "MouthStretchL",
    "MouthStretchR",
    "MouthUpperUpL",
    "MouthUpperUpR",
    "NoseSneerL",
    "NoseSneerR",
    "TongueOut",
    "TongueLeft",
    "TongueRight",
    "TongueUp",
    "TongueDown",
    "CheekPuffLeft",
    "CheekPuffRight",
    "CheekSuckLeft",
    "CheekSuckRight",
    "MouthTightenerLeft",
    "MouthTightenerRight",
    "TongueRoll",
    "MouthUpperLeft",
    "MouthUpperRight",
    "MouthLowerLeft",
    "MouthLowerRight",
    "LipFunnelUpper",
    "LipFunnelLower",
];

pub const TONGUE_CHS: [&str; 6] = [
    "TongueOut",
    "TongueLeft",
    "TongueRight",
    "TongueUp",
    "TongueDown",
    "TongueRoll",
];

// Indices into CHANNELS_50: TongueOut=32, TongueLeft=33, TongueRight=34, TongueUp=35, TongueDown=36, TongueRoll=43
pub const TONGUE_IDXS: [usize; 6] = [32, 33, 34, 35, 36, 43];

// Directional tongue indices (TONGUE_IDXS[1:])
pub const TONGUE_DIR_IDXS: [usize; 5] = [33, 34, 35, 36, 43];

pub const CURATED_24_CHS: [&str; 24] = [
    // tongue
    "TongueOut",
    "TongueLeft",
    "TongueRight",
    "TongueUp",
    "TongueDown",
    "TongueRoll",
    // cheek_corner
    "CheekPuffLeft",
    "CheekPuffRight",
    "CheekSuckLeft",
    "CheekSuckRight",
    "MouthTightenerLeft",
    "MouthTightenerRight",
    // lips_split
    "MouthUpperLeft",
    "MouthUpperRight",
    "MouthLowerLeft",
    "MouthLowerRight",
    "LipFunnelUpper",
    "LipFunnelLower",
    // mouth_expr
    "MouthSmileL",
    "MouthSmileR",
    "MouthFrownL",
    "MouthFrownR",
    "MouthUpperUpL",
    "MouthUpperUpR",
];

const BILATERAL_COMPANIONS: [(&str, &str); 18] = [
    ("CheekPuffLeft", "CheekPuffRight"),
    ("CheekPuffRight", "CheekPuffLeft"),
    ("CheekSuckLeft", "CheekSuckRight"),
    ("CheekSuckRight", "CheekSuckLeft"),
    ("MouthTightenerLeft", "MouthTightenerRight"),
    ("MouthTightenerRight", "MouthTightenerLeft"),
    ("LipFunnelUpper", "LipFunnelLower"),
    ("LipFunnelLower", "LipFunnelUpper"),
    ("MouthUpperLeft", "MouthLowerLeft"),
    ("MouthLowerLeft", "MouthUpperLeft"),
    ("MouthUpperRight", "MouthLowerRight"),
    ("MouthLowerRight", "MouthUpperRight"),
    ("MouthSmileL", "MouthSmileR"),
    ("MouthSmileR", "MouthSmileL"),
    ("MouthFrownL", "MouthFrownR"),
    ("MouthFrownR", "MouthFrownL"),
    ("MouthUpperUpL", "MouthUpperUpR"),
    ("MouthUpperUpR", "MouthUpperUpL"),
];

const TONGUE_STEP_SET: [&str; 16] = [
    "TongueOut",
    "TongueLeft",
    "TongueRight",
    "TongueUp",
    "TongueDown",
    "TongueRoll",
    "tongue_short",
    "tongue_medium",
    "tongue_long",
    "tongue_left_up",
    "tongue_left_down",
    "tongue_right_up",
    "tongue_right_down",
    "jaw_tongue_small",
    "jaw_tongue_large",
    "negative_tip_curl_not_roll",
];

fn channel_index(name: &str) -> Option<usize> {
    CHANNELS_50.iter().position(|&c| c == name)
}

fn combo_positives(step: &str) -> Option<&'static [(&'static str, f32)]> {
    match step {
        "CheekPuff" => Some(&[("CheekPuff", 0.88), ("CheekPuffLeft", 0.88), ("CheekPuffRight", 0.88)]),
        "MouthFunnel" => Some(&[("MouthFunnel", 0.88), ("LipFunnelUpper", 0.88), ("LipFunnelLower", 0.88)]),
        "funnel_both" => Some(&[("MouthFunnel", 0.88), ("LipFunnelUpper", 0.88), ("LipFunnelLower", 0.88)]),
        "suck_both" => Some(&[("CheekSuckLeft", 0.88), ("CheekSuckRight", 0.88)]),
        "MouthLeft" => Some(&[("MouthLeft", 0.88), ("MouthUpperLeft", 0.88), ("MouthLowerLeft", 0.88)]),
        "MouthRight" => Some(&[("MouthRight", 0.88), ("MouthUpperRight", 0.88), ("MouthLowerRight", 0.88)]),
        "smile_puff" => Some(&[("MouthSmileL", 0.82), ("MouthSmileR", 0.82)]),
        "tongue_short" => Some(&[("TongueOut", 0.30)]),
        "tongue_medium" => Some(&[("TongueOut", 0.60)]),
        "tongue_long" => Some(&[("TongueOut", 0.90)]),
        "tongue_left_up" => Some(&[("TongueLeft", 0.82), ("TongueUp", 0.82)]),
        "tongue_left_down" => Some(&[("TongueLeft", 0.82), ("TongueDown", 0.82)]),
        "tongue_right_up" => Some(&[("TongueRight", 0.82), ("TongueUp", 0.82)]),
        "tongue_right_down" => Some(&[("TongueRight", 0.82), ("TongueDown", 0.82)]),
        "jaw_tongue_small" => Some(&[("JawOpen", 0.45), ("TongueOut", 0.65)]),
        "jaw_tongue_large" => Some(&[("JawOpen", 0.85), ("TongueOut", 0.70)]),
        _ => None,
    }
}

fn mutex_opposites(step: &str) -> &'static [&'static str] {
    match step {
        "JawLeft" => &["JawRight"],
        "JawRight" => &["JawLeft"],
        "JawOpen" => &["MouthClose"],
        "MouthClose" => &[
            "JawOpen", "TongueOut", "TongueLeft", "TongueRight", "TongueUp", "TongueDown", "TongueRoll",
        ],
        "MouthLeft" => &["MouthRight", "MouthUpperRight", "MouthLowerRight"],
        "MouthRight" => &["MouthLeft", "MouthUpperLeft", "MouthLowerLeft"],
        "MouthUpperLeft" => &["MouthUpperRight", "MouthRight", "MouthLowerRight"],
        "MouthUpperRight" => &["MouthUpperLeft", "MouthLeft", "MouthLowerLeft"],
        "MouthLowerLeft" => &["MouthLowerRight", "MouthRight", "MouthUpperRight"],
        "MouthLowerRight" => &["MouthLowerLeft", "MouthLeft", "MouthUpperLeft"],
        "MouthSmileL" | "MouthSmileR" => &["MouthFrownL", "MouthFrownR", "MouthPucker"],
        "MouthFrownL" | "MouthFrownR" => &["MouthSmileL", "MouthSmileR"],
        "MouthPucker" => &["MouthSmileL", "MouthSmileR", "MouthStretchL", "MouthStretchR"],
        "MouthStretchL" | "MouthStretchR" => &["MouthPucker", "MouthFunnel"],
        "CheekPuff" | "CheekPuffLeft" | "CheekPuffRight" => &["CheekSuckLeft", "CheekSuckRight"],
        "CheekSuckLeft" | "CheekSuckRight" | "suck_both" => &[
            "CheekPuff", "CheekPuffLeft", "CheekPuffRight", "MouthTightenerLeft", "MouthTightenerRight",
        ],
        "MouthTightenerLeft" | "MouthTightenerRight" => &["CheekSuckLeft", "CheekSuckRight"],
        "MouthRollUpper" => &["LipFunnelUpper", "MouthFunnel"],
        "MouthRollLower" => &["LipFunnelLower", "MouthFunnel"],
        "LipFunnelUpper" => &["MouthRollUpper", "MouthPressL", "MouthPressR"],
        "LipFunnelLower" => &["MouthRollLower", "MouthPressL", "MouthPressR"],
        "MouthFunnel" | "funnel_both" => &["MouthRollUpper", "MouthRollLower", "MouthPressL", "MouthPressR"],
        "MouthPressL" | "MouthPressR" => &["JawOpen", "MouthFunnel", "LipFunnelUpper", "LipFunnelLower"],
        "TongueOut" | "tongue_short" | "tongue_medium" | "tongue_long" => {
            &["TongueLeft", "TongueRight", "TongueUp", "TongueDown", "TongueRoll"]
        }
        "TongueLeft" => &["TongueRight", "TongueUp", "TongueDown", "TongueRoll"],
        "TongueRight" => &["TongueLeft", "TongueUp", "TongueDown", "TongueRoll"],
        "TongueUp" => &["TongueLeft", "TongueRight", "TongueDown", "TongueRoll"],
        "TongueDown" => &["TongueLeft", "TongueRight", "TongueUp", "TongueRoll"],
        "TongueRoll" => &["TongueLeft", "TongueRight", "TongueDown"],
        "tongue_left_up" => &["TongueRight", "TongueDown", "TongueRoll"],
        "tongue_left_down" => &["TongueRight", "TongueUp", "TongueRoll"],
        "tongue_right_up" => &["TongueLeft", "TongueDown", "TongueRoll"],
        "tongue_right_down" => &["TongueLeft", "TongueUp", "TongueRoll"],
        "negative_tip_curl_not_roll" => &["TongueRoll"],
        _ => &[],
    }
}

fn normalize_action(a: &str) -> &str {
    match a {
        "rest" => "neutral",
        "jaw" => "JawOpen",
        "smile" => "MouthSmileL",
        "teeth" => "negative_teeth",
        "speech" => "negative_speech",
        "pucker" => "MouthPucker",
        other => other,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinetuneMode {
    Tongue6,
    Curated24,
    All50,
}

impl FinetuneMode {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "tongue6" => Ok(Self::Tongue6),
            "curated24" => Ok(Self::Curated24),
            "all50" => Ok(Self::All50),
            other => bail!("Unsupported mode: '{}' (expected tongue6|curated24|all50)", other),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Tongue6 => "tongue6",
            Self::Curated24 => "curated24",
            Self::All50 => "all50",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SupervisionMatrix {
    pub n_frames: usize,
    pub targets: Vec<[f32; 50]>,
    pub weights: Vec<[f32; 50]>,
    pub is_pos: Vec<[bool; 50]>,
    pub active_ch_mask: [bool; 50],
}

pub fn build_step_supervision_matrix(
    actions: &[String],
    mode: FinetuneMode,
    y_pos: f32,
    y_neg: f32,
    w_hard: f32,
    w_bilateral_neg: f32,
) -> SupervisionMatrix {
    let n = actions.len();
    let mut targets = vec![[0.0f32; 50]; n];
    let mut weights = vec![[0.0f32; 50]; n];
    let mut is_pos = vec![[false; 50]; n];

    let active_chs: HashSet<&'static str> = match mode {
        FinetuneMode::Tongue6 => TONGUE_CHS.iter().copied().collect(),
        FinetuneMode::Curated24 => CURATED_24_CHS.iter().copied().collect(),
        FinetuneMode::All50 => CHANNELS_50.iter().copied().collect(),
    };
    let curated_set: HashSet<&'static str> = CURATED_24_CHS.iter().copied().collect();
    let tongue_step_set: HashSet<&'static str> = TONGUE_STEP_SET.iter().copied().collect();
    let jaw_coupled: HashSet<&'static str> = [
        "JawOpen",
        "MouthLowerDownL",
        "MouthLowerDownR",
        "MouthStretchL",
        "MouthStretchR",
        "MouthFunnel",
        "LipFunnelLower",
    ]
    .into_iter()
    .collect();
    let unrelated_during_tongue: [&str; 15] = [
        "CheekPuff",
        "CheekPuffLeft",
        "CheekPuffRight",
        "CheekSuckLeft",
        "CheekSuckRight",
        "MouthClose",
        "MouthPressL",
        "MouthPressR",
        "MouthRollUpper",
        "MouthRollLower",
        "MouthPucker",
        "MouthFrownL",
        "MouthFrownR",
        "NoseSneerL",
        "NoseSneerR",
    ];

    for (i, raw_act) in actions.iter().enumerate() {
        if !is_known_supervision_action(raw_act) {
            continue;
        }
        let step = normalize_action(raw_act.trim());

        // 1. Neutral / rest -> ALL active channels are negative!
        if step == "neutral" {
            for &ch in &active_chs {
                let ci = channel_index(ch).unwrap();
                targets[i][ci] = y_neg;
                weights[i][ci] = 1.0;
            }
            continue;
        }

        // 2. Positive labels
        let mut pos_map: HashMap<&str, f32> = HashMap::new();
        if let Some(combo) = combo_positives(step) {
            for &(ch, val) in combo {
                if active_chs.contains(ch) {
                    pos_map.insert(ch, val);
                }
            }
        } else if active_chs.contains(step) {
            pos_map.insert(step, y_pos);
        }

        for (&ch, &val) in &pos_map {
            let ci = channel_index(ch).unwrap();
            targets[i][ci] = val;
            weights[i][ci] = 1.0;
            is_pos[i][ci] = true;
        }

        // 3. Hard negatives from anatomical mutual exclusion table
        for &opp in mutex_opposites(step) {
            if active_chs.contains(opp) && !pos_map.contains_key(opp) {
                let ci = channel_index(opp).unwrap();
                targets[i][ci] = y_neg;
                weights[i][ci] = w_hard;
            }
        }

        // 4. Tongue-specific hard negatives on mouth-only hard-neg steps
        if matches!(
            step,
            "JawOpen"
                | "negative_wide_open"
                | "negative_teeth"
                | "negative_speech"
                | "MouthPucker"
                | "negative_pucker_release"
        ) {
            for &ch in &TONGUE_CHS {
                if active_chs.contains(ch) && !pos_map.contains_key(ch) {
                    let ci = channel_index(ch).unwrap();
                    targets[i][ci] = y_neg;
                    weights[i][ci] = w_hard;
                }
            }
            if step == "JawOpen" {
                for &ch in &active_chs {
                    if !jaw_coupled.contains(ch)
                        && !TONGUE_CHS.contains(&ch)
                        && !pos_map.contains_key(ch)
                    {
                        let ci = channel_index(ch).unwrap();
                        if weights[i][ci] == 0.0 {
                            targets[i][ci] = y_neg;
                            weights[i][ci] = 1.0;
                        }
                    }
                }
            }
        }

        // 5. Any non-tongue pose keeps all 6 tongue channels inside mouth (negative)
        if !tongue_step_set.contains(step) {
            for &ch in &TONGUE_CHS {
                if active_chs.contains(ch) && !pos_map.contains_key(ch) {
                    let ci = channel_index(ch).unwrap();
                    if weights[i][ci] == 0.0 {
                        targets[i][ci] = y_neg;
                        weights[i][ci] = 1.0;
                    }
                }
            }
        }

        // 6. Bilateral companion negative (only if w_bilateral_neg > 0)
        if w_bilateral_neg > 0.0 && curated_set.contains(step) {
            for &(a_ch, b_ch) in &BILATERAL_COMPANIONS {
                if a_ch == step && active_chs.contains(b_ch) && !pos_map.contains_key(b_ch) {
                    let ci = channel_index(b_ch).unwrap();
                    if weights[i][ci] == 0.0 {
                        targets[i][ci] = y_neg;
                        weights[i][ci] = w_bilateral_neg;
                    }
                }
            }
        }

        // 7. For all50 mode: mild negatives (w=0.6) on pure tongue poses for unrelated channels
        if mode == FinetuneMode::All50
            && matches!(
                step,
                "TongueLeft" | "TongueRight" | "TongueUp" | "TongueDown" | "TongueRoll" | "tongue_long"
            )
        {
            for &ch in &unrelated_during_tongue {
                if active_chs.contains(ch) && !pos_map.contains_key(ch) {
                    let ci = channel_index(ch).unwrap();
                    if weights[i][ci] == 0.0 {
                        targets[i][ci] = y_neg;
                        weights[i][ci] = 0.6;
                    }
                }
            }
        }
    }

    let mut active_ch_mask = [false; 50];
    for row in &is_pos {
        for ci in 0..50 {
            if row[ci] {
                active_ch_mask[ci] = true;
            }
        }
    }

    SupervisionMatrix {
        n_frames: n,
        targets,
        weights,
        is_pos,
        active_ch_mask,
    }
}

/// Python-compatible round-half-to-even (banker's rounding) for exact holdout split parity.
fn round_ties_even(v: f64) -> usize {
    v.round_ties_even().max(0.0) as usize
}

/// Chronological tail holdout per action step, matching `split_chronological_holdout`.
pub fn split_chronological_holdout(actions: &[String], val_frac: f64) -> (Vec<usize>, Vec<usize>) {
    let mut step_order: Vec<String> = Vec::new();
    let mut by_step: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, act) in actions.iter().enumerate() {
        if !by_step.contains_key(act) {
            step_order.push(act.clone());
        }
        by_step.entry(act.clone()).or_default().push(idx);
    }

    let mut train_idx = Vec::new();
    let mut val_idx = Vec::new();
    for step in step_order {
        let idxs = &by_step[&step];
        let n = idxs.len();
        let n_val = if val_frac > 0.0 && n >= 5 {
            round_ties_even(n as f64 * val_frac).max(1)
        } else {
            0
        };
        if n_val > 0 && n_val < n {
            train_idx.extend_from_slice(&idxs[..n - n_val]);
            val_idx.extend_from_slice(&idxs[n - n_val..]);
        } else {
            train_idx.extend_from_slice(idxs);
        }
    }
    train_idx.sort_unstable();
    val_idx.sort_unstable();
    (train_idx, val_idx)
}

#[derive(Debug, Deserialize)]
struct PromptCandidateRef {
    #[serde(default)]
    prompt_id: Option<String>,
    #[serde(default)]
    id: Option<String>,
}

pub fn is_known_supervision_action(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let step = normalize_action(trimmed);
    step == "neutral"
        || channel_index(step).is_some()
        || combo_positives(step).is_some()
        || !mutex_opposites(step).is_empty()
        || TONGUE_STEP_SET.contains(&step)
        || matches!(
            step,
            "negative_wide_open"
                | "negative_teeth"
                | "negative_speech"
                | "negative_pucker_release"
                | "tongue_sweep"
                | "tongue_long"
                | "tongue_tip"
        )
}

impl PromptCandidateRef {
    fn step_id(&self) -> Option<&str> {
        self.prompt_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| self.id.as_deref().map(str::trim).filter(|s| !s.is_empty()))
    }
}

#[derive(Debug, Deserialize)]
struct SampleRow {
    image: String,
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    prompt_id: Option<String>,
    #[serde(default)]
    prompt_candidate: Option<PromptCandidateRef>,
    #[serde(default)]
    phase: Option<String>,
    #[serde(default)]
    prompt_phase: Option<String>,
    #[serde(default)]
    review_excluded: Option<bool>,
    #[serde(default)]
    evaluation_only: Option<bool>,
    #[serde(default)]
    mouth_sensor_ns: Option<i64>,
    #[serde(default)]
    source_seq: Option<u64>,
}

impl SampleRow {
    fn candidate_step(&self) -> Option<&str> {
        self.prompt_candidate.as_ref().and_then(|c| c.step_id())
    }

    fn effective_step(&self, strict_candidate_only: bool) -> Option<&str> {
        let raw = if strict_candidate_only {
            self.candidate_step()
        } else {
            self.candidate_step()
                .or_else(|| self.action.as_deref().map(str::trim).filter(|s| !s.is_empty()))
        }?;
        if is_known_supervision_action(raw) {
            Some(raw)
        } else {
            None
        }
    }

    fn is_usable_phase(&self, strict_candidate_only: bool) -> bool {
        if strict_candidate_only {
            return self.candidate_step().is_some();
        }
        let p = self
            .prompt_phase
            .as_deref()
            .or(self.phase.as_deref())
            .unwrap_or("");
        p.is_empty() || p == "hold" || p == "neutral_or_released"
    }
}

/// Parsed session-level manifest metadata enforcing sealed-archive and guided-capture rules.
#[derive(Debug, Clone)]
pub struct SessionManifestInfo {
    pub is_guided: bool,
    pub preset_id: Option<String>,
    pub created_at: Option<String>,
}

const MAX_JSONL_LINES: usize = 200_000;
const MAX_IMAGE_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// Strictly validate `manifest.json` if present in `session_dir`.
/// Rejects unreadable/corrupt manifests and any sealed evaluation (`evaluation_only`, `sealed_c`, role `C`) archive.
pub fn validate_session_manifest(session_dir: &Path) -> Result<Option<SessionManifestInfo>> {
    validate_session_manifest_inner(session_dir, false)
}

/// Strict Studio recording manifest check: requires a valid, non-empty, non-sealed `manifest.json`.
pub fn validate_studio_session_manifest(session_dir: &Path) -> Result<SessionManifestInfo> {
    validate_session_manifest_inner(session_dir, true)?
        .ok_or_else(|| anyhow::anyhow!("Recording is missing required manifest.json metadata."))
}

fn validate_session_manifest_inner(
    session_dir: &Path,
    require_complete_studio: bool,
) -> Result<Option<SessionManifestInfo>> {
    let manifest_path = session_dir.join("manifest.json");
    if !manifest_path.exists() {
        if require_complete_studio {
            bail!("Recording is missing required manifest.json metadata.");
        }
        return Ok(None);
    }
    let raw = fs::read_to_string(&manifest_path)
        .with_context(|| format!("failed to read session manifest {}", manifest_path.display()))?;
    let v: serde_json::Value = serde_json::from_str(&raw)
        .with_context(|| format!("invalid JSON in session manifest {}", manifest_path.display()))?;
    let obj = v
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("session manifest root is not a JSON object"))?;
    let eval_only = obj.get("evaluation_only").and_then(|x| x.as_bool()).unwrap_or(false);
    let sealed_c = obj.get("sealed_c").and_then(|x| x.as_bool()).unwrap_or(false);
    let role_c = obj
        .get("observability_role")
        .and_then(|x| x.as_str())
        .is_some_and(|r| r.eq_ignore_ascii_case("C"));
    if eval_only || sealed_c || role_c {
        bail!("Sealed evaluation archives cannot be used for personal fine-tuning.");
    }
    if require_complete_studio {
        if obj.is_empty() {
            bail!("Recording manifest.json is empty or incomplete.");
        }
        if obj.get("session_id").and_then(|x| x.as_str()).map(str::trim).is_none_or(|s| s.is_empty())
            && obj.get("created_utc").and_then(|x| x.as_str()).is_none()
            && obj.get("capture_plan").is_none()
        {
            bail!("Recording manifest.json is missing required session metadata.");
        }
        if let Some(state) = obj.get("state").and_then(|x| x.as_str()) {
            if matches!(state, "recording" | "collecting" | "starting" | "stopping") {
                bail!("Recording has not finished yet.");
            }
        }
    }
    let preset_id = obj
        .get("capture_plan")
        .and_then(|cp| cp.get("id").or_else(|| cp.get("preset_id")))
        .and_then(|x| x.as_str())
        .or_else(|| obj.get("preset_id").and_then(|x| x.as_str()))
        .filter(|s| !s.is_empty())
        .map(String::from);
    let is_guided = obj.get("capture_plan").is_some_and(|cp| !cp.is_null())
        || preset_id.is_some()
        || obj.get("guide_enabled").and_then(|x| x.as_bool()).unwrap_or(false);
    let created_at = obj
        .get("created_utc")
        .or_else(|| obj.get("started_at"))
        .or_else(|| obj.get("created_at"))
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(String::from);
    Ok(Some(SessionManifestInfo {
        is_guided,
        preset_id,
        created_at,
    }))
}

/// Parse all non-excluded, non-evaluation-only rows from a `samples.jsonl` file.
/// Guided PC Studio recordings (indicated by manifest `capture_plan` or any row with `prompt_id`/`prompt_phase`/`prompt_candidate`)
/// ALWAYS require confirmed steady-state `prompt_candidate` frames and NEVER fall back to raw `prompt_id` when zero candidates exist.
fn parse_usable_rows(
    samples_jsonl: &Path,
    cancel: Option<&AtomicBool>,
) -> Result<(Vec<SampleRow>, bool)> {
    let session_root = samples_jsonl.parent().unwrap_or_else(|| Path::new("."));
    let manifest_info = validate_session_manifest(session_root)?;
    let manifest_guided = manifest_info.as_ref().is_some_and(|m| m.is_guided);

    let file = fs::File::open(samples_jsonl)
        .with_context(|| format!("failed to read {}", samples_jsonl.display()))?;
    let reader = BufReader::new(file);
    let mut rows = Vec::new();
    let mut is_guided_schema = manifest_guided;

    for (line_no, line_res) in reader.lines().enumerate() {
        if line_no >= MAX_JSONL_LINES {
            bail!("Recording ledger exceeds maximum supported line count ({MAX_JSONL_LINES}).");
        }
        if line_no % 256 == 0 && cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            bail!("Personal fine-tuning cancelled");
        }
        let line = line_res
            .with_context(|| format!("failed to read line {} of {}", line_no + 1, samples_jsonl.display()))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let row: SampleRow = serde_json::from_str(trimmed).with_context(|| {
            format!(
                "invalid JSON on line {} of {}",
                line_no + 1,
                samples_jsonl.display()
            )
        })?;
        if row.evaluation_only.unwrap_or(false) {
            bail!("Sealed evaluation archives cannot be used for personal fine-tuning.");
        }
        if row.prompt_candidate.is_some()
            || row.prompt_id.as_deref().is_some_and(|s| !s.is_empty())
            || row.prompt_phase.as_deref().is_some_and(|s| !s.is_empty())
        {
            is_guided_schema = true;
        }
        if row.review_excluded.unwrap_or(false) {
            continue;
        }
        rows.push(row);
    }

    Ok((rows, is_guided_schema))
}

fn resolve_session_image_path(canon_session_root: &Path, rel_path: &str) -> Result<PathBuf> {
    let p = PathBuf::from(rel_path);
    if p.is_absolute() {
        bail!(
            "Unsafe absolute image path '{}' is not allowed outside session directory",
            rel_path
        );
    }
    for comp in p.components() {
        if matches!(comp, Component::ParentDir | Component::Prefix(_) | Component::RootDir) {
            bail!(
                "Unsafe relative image path '{}' escapes session directory",
                rel_path
            );
        }
    }
    let joined = canon_session_root.join(&p);
    let canon_target = fs::canonicalize(&joined).with_context(|| {
        format!("failed to resolve session image {}", joined.display())
    })?;
    let allowed_root = {
        let img_dir = canon_session_root.join("images");
        if img_dir.is_dir() {
            fs::canonicalize(&img_dir).unwrap_or_else(|_| canon_session_root.to_path_buf())
        } else {
            canon_session_root.to_path_buf()
        }
    };
    if !canon_target.starts_with(&allowed_root) || !canon_target.starts_with(canon_session_root) {
        bail!(
            "Unsafe image path '{}' resolves outside session images directory",
            rel_path
        );
    }
    Ok(canon_target)
}

/// Fast metadata summary of a PC Studio recording's `samples.jsonl` (without decoding images).
#[derive(Debug, Clone, serde::Serialize)]
pub struct CaptureInspection {
    pub total_usable_frames: usize,
    pub unique_steps: usize,
    pub has_neutral: bool,
    pub has_tongue_poses: bool,
    pub curated_pose_count: usize,
    pub all50_pose_count: usize,
    pub suggested_mode: String,
}

/// Inspect a PC Studio `samples.jsonl` without loading images so the UI can show readiness & suggested mode.
pub fn inspect_capture_jsonl(samples_jsonl: &Path) -> Result<CaptureInspection> {
    inspect_capture_jsonl_cancellable(samples_jsonl, None)
}

pub fn inspect_capture_jsonl_cancellable(
    samples_jsonl: &Path,
    cancel: Option<&AtomicBool>,
) -> Result<CaptureInspection> {
    let (rows, use_candidates_only) = parse_usable_rows(samples_jsonl, cancel)?;
    let mut step_counts: HashMap<String, usize> = HashMap::new();
    let mut total_usable_frames = 0usize;

    for row in &rows {
        if !row.is_usable_phase(use_candidates_only) {
            continue;
        }
        let Some(step) = row.effective_step(use_candidates_only) else {
            continue;
        };
        let norm = normalize_action(step).to_string();
        *step_counts.entry(norm).or_insert(0) += 1;
        total_usable_frames += 1;
    }

    let has_neutral = step_counts.contains_key("neutral");
    let tongue_set: HashSet<&str> = TONGUE_CHS.iter().copied().collect();
    let curated_set: HashSet<&str> = CURATED_24_CHS.iter().copied().collect();
    let all50_set: HashSet<&str> = CHANNELS_50.iter().copied().collect();

    let has_tongue_poses = step_counts
        .keys()
        .any(|k| tongue_set.contains(k.as_str()) || k.starts_with("tongue_"));
    let curated_pose_count = step_counts
        .keys()
        .filter(|k| curated_set.contains(k.as_str()))
        .count();
    let all50_pose_count = step_counts
        .keys()
        .filter(|k| all50_set.contains(k.as_str()))
        .count();

    let suggested_mode = if all50_pose_count >= 32 {
        "all50".to_string()
    } else if curated_pose_count >= 12 {
        "curated24".to_string()
    } else {
        "tongue6".to_string()
    };

    Ok(CaptureInspection {
        total_usable_frames,
        unique_steps: step_counts.len(),
        has_neutral,
        has_tongue_poses,
        curated_pose_count,
        all50_pose_count,
        suggested_mode,
    })
}

/// Loaded dataset of 400x400 grayscale u8 images and step action names.
#[derive(Debug, Clone)]
pub struct LoadedDataset {
    pub images_u8: Vec<Vec<u8>>, // each is 400*400 = 160_000 bytes
    pub actions: Vec<String>,
}

impl LoadedDataset {
    pub fn rest_indices(&self) -> Vec<usize> {
        self.actions
            .iter()
            .enumerate()
            .filter_map(|(i, a)| {
                if a == "rest" || a == "neutral" {
                    Some(i)
                } else {
                    None
                }
            })
            .collect()
    }
}

const MAX_IMAGE_DIM: u32 = 2048;
const MAX_UNIQUE_STEPS: usize = 256;
const MAX_TOTAL_FRAMES: usize = 4096;

pub fn load_grayscale_400(path: &Path) -> Result<Vec<u8>> {
    // Read file once into memory so dimension check and decode operate on the exact same bytes (no TOCTOU).
    let meta = fs::metadata(path)
        .with_context(|| format!("failed to stat image {}", path.display()))?;
    if meta.len() > MAX_IMAGE_FILE_BYTES {
        bail!(
            "Image file {} exceeds max supported size ({} bytes)",
            path.display(),
            MAX_IMAGE_FILE_BYTES
        );
    }
    let raw_bytes = fs::read(path)
        .with_context(|| format!("failed to read image {}", path.display()))?;
    let (w, h) = image::ImageReader::new(Cursor::new(&raw_bytes))
        .with_guessed_format()
        .with_context(|| format!("failed to detect image format {}", path.display()))?
        .into_dimensions()
        .with_context(|| format!("failed to read image dimensions {}", path.display()))?;
    if w == 0 || h == 0 || w > MAX_IMAGE_DIM || h > MAX_IMAGE_DIM {
        bail!(
            "Unsupported image dimensions {}x{} in {} (max {}x{})",
            w,
            h,
            path.display(),
            MAX_IMAGE_DIM,
            MAX_IMAGE_DIM
        );
    }
    let img = image::ImageReader::new(Cursor::new(&raw_bytes))
        .with_guessed_format()
        .with_context(|| format!("failed to detect image format {}", path.display()))?
        .decode()
        .with_context(|| format!("failed to decode image {}", path.display()))?
        .into_luma8();
    if img.width() == 400 && img.height() == 400 {
        Ok(img.into_raw())
    } else {
        let resized = image::imageops::resize(&img, 400, 400, FilterType::Triangle);
        Ok(resized.into_raw())
    }
}

/// Load guided calibration/recording frames from a PC Studio `samples.jsonl` file.
pub fn load_capture_jsonl(samples_jsonl: &Path, max_per_step: usize) -> Result<LoadedDataset> {
    load_capture_jsonl_cancellable(samples_jsonl, max_per_step, None)
}

/// Cancellable variant of `load_capture_jsonl` for responsive UI cancellation on large sessions.
pub fn load_capture_jsonl_cancellable(
    samples_jsonl: &Path,
    max_per_step: usize,
    cancel: Option<&AtomicBool>,
) -> Result<LoadedDataset> {
    let root = samples_jsonl.parent().unwrap_or_else(|| Path::new("."));
    let canon_root = fs::canonicalize(root)
        .with_context(|| format!("failed to canonicalize session dir {}", root.display()))?;
    let (raw_rows, use_candidates_only) = parse_usable_rows(samples_jsonl, cancel)?;

    let mut step_order: Vec<String> = Vec::new();
    let mut by_step: HashMap<String, Vec<SampleRow>> = HashMap::new();

    for row in raw_rows {
        if !row.is_usable_phase(use_candidates_only) {
            continue;
        }
        let Some(step) = row.effective_step(use_candidates_only) else {
            continue;
        };
        let step_s = step.to_string();
        if !by_step.contains_key(&step_s) {
            if step_order.len() >= MAX_UNIQUE_STEPS {
                bail!("Recording exceeds maximum supported action groups ({MAX_UNIQUE_STEPS})");
            }
            step_order.push(step_s.clone());
        }
        by_step.entry(step_s).or_default().push(row);
    }

    let mut images_u8 = Vec::new();
    let mut actions = Vec::new();

    for step in step_order {
        let mut rows = by_step.remove(&step).unwrap();
        // Sort only when a single uniform timebase is present across the whole step group;
        // otherwise preserve the recording ledger order instead of mixing nanoseconds with seq numbers.
        if rows.iter().all(|r| r.mouth_sensor_ns.is_some()) {
            rows.sort_by_key(|r| r.mouth_sensor_ns.unwrap_or(0));
        } else if rows.iter().all(|r| r.source_seq.is_some()) {
            rows.sort_by_key(|r| r.source_seq.unwrap_or(0));
        }
        let selected: Vec<&SampleRow> = if max_per_step > 0 && rows.len() > max_per_step {
            let n = rows.len();
            if max_per_step == 1 {
                vec![&rows[0]]
            } else {
                (0..max_per_step)
                    .map(|k| {
                        let pos = (k as f64) * ((n - 1) as f64) / ((max_per_step - 1) as f64);
                        let idx = round_ties_even(pos).min(n - 1);
                        &rows[idx]
                    })
                    .collect()
            }
        } else {
            rows.iter().collect()
        };

        for r in selected {
            if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                bail!("Personal fine-tuning cancelled");
            }
            if images_u8.len() >= MAX_TOTAL_FRAMES {
                bail!("Recording exceeds maximum supported training frames ({MAX_TOTAL_FRAMES})");
            }
            let full_path = resolve_session_image_path(&canon_root, &r.image)?;
            let arr = load_grayscale_400(&full_path)?;
            images_u8.push(arr);
            actions.push(step.clone());
        }
    }

    if images_u8.is_empty() {
        bail!(
            "No usable hold/neutral frames found in {}",
            samples_jsonl.display()
        );
    }

    Ok(LoadedDataset { images_u8, actions })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_inspect_pc_studio_prompt_candidate_filters_reaction_tail_and_skipped() {
        let dir = std::env::temp_dir().join(format!(
            "picoet_lora_inspect_test_{}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let jsonl = dir.join("samples.jsonl");
        let lines = [
            // Confirmed neutral candidate
            r#"{"image":"images/f0.jpg","prompt_id":"neutral","prompt_phase":"hold","prompt_candidate":{"prompt_id":"neutral","step_index":0},"source_seq":1}"#,
            // Prepare frame (excluded)
            r#"{"image":"images/f1.jpg","prompt_id":"TongueDown","prompt_phase":"prepare","source_seq":2}"#,
            // Reaction ramp-up hold frame WITHOUT prompt_candidate (must be excluded when candidates exist!)
            r#"{"image":"images/f2.jpg","prompt_id":"TongueDown","prompt_phase":"hold","source_seq":3}"#,
            // Confirmed steady-state TongueDown candidate
            r#"{"image":"images/f3.jpg","prompt_id":"TongueDown","prompt_phase":"hold","prompt_candidate":{"prompt_id":"TongueDown","step_index":1},"source_seq":4}"#,
            // Skipped step hold frame WITHOUT prompt_candidate (must be excluded!)
            r#"{"image":"images/f4.jpg","prompt_id":"TongueRoll","prompt_phase":"hold","source_seq":5}"#,
            // Explicitly review_excluded candidate (must be excluded!)
            r#"{"image":"images/f5.jpg","prompt_id":"TongueLeft","prompt_phase":"hold","prompt_candidate":{"prompt_id":"TongueLeft"},"review_excluded":true,"source_seq":6}"#,
        ];
        fs::write(&jsonl, lines.join("\n")).unwrap();
        let info = inspect_capture_jsonl(&jsonl).unwrap();
        assert_eq!(info.total_usable_frames, 2);
        assert_eq!(info.unique_steps, 2);
        assert!(info.has_neutral);
        assert!(info.has_tongue_poses);
        assert_eq!(info.suggested_mode, "tongue6");

        // Per-row evaluation_only: true must be rejected
        let eval_jsonl = dir.join("eval_samples.jsonl");
        fs::write(
            &eval_jsonl,
            r#"{"image":"images/f0.jpg","prompt_id":"neutral","prompt_phase":"hold","evaluation_only":true}"#,
        )
        .unwrap();
        assert!(inspect_capture_jsonl(&eval_jsonl).is_err());

        // Relative path traversal must be rejected
        assert!(resolve_session_image_path(&dir, "../escape.jpg").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_guided_zero_candidates_never_falls_back_to_raw_prompt_id_and_rejects_role_c() {
        let dir = std::env::temp_dir().join(format!(
            "picoet_lora_zero_cand_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let jsonl = dir.join("samples.jsonl");
        let lines = [
            r#"{"image":"images/f0.jpg","prompt_id":"neutral","prompt_phase":"hold","source_seq":1}"#,
            r#"{"image":"images/f1.jpg","prompt_id":"TongueDown","prompt_phase":"hold","prompt_candidate":{"prompt_id":"TongueDown"},"review_excluded":true,"source_seq":2}"#,
        ];
        fs::write(&jsonl, lines.join("\n")).unwrap();
        let info = inspect_capture_jsonl(&jsonl).unwrap();
        assert_eq!(info.total_usable_frames, 0, "Zero-candidate guided capture must not fall back to raw prompt_id");

        fs::write(
            dir.join("manifest.json"),
            r#"{"observability_role":"C","capture_plan":{"preset_id":"sealed"}}"#,
        )
        .unwrap();
        let err = inspect_capture_jsonl(&jsonl).unwrap_err().to_string();
        assert!(err.contains("Sealed evaluation archives"), "unexpected err: {err}");

        let canon = fs::canonicalize(&dir).unwrap();
        let abs_sample = if cfg!(windows) { r"C:\Windows\System32\cmd.exe" } else { "/etc/passwd" };
        let abs_err = resolve_session_image_path(&canon, abs_sample)
            .unwrap_err()
            .to_string();
        assert!(abs_err.contains("Unsafe absolute image path"), "unexpected err: {abs_err}");
        // Blank / unknown actions must NOT become negative labels in supervision matrix.
        let sup = build_step_supervision_matrix(&["   ".into(), "unknown_garbage_pose".into()], FinetuneMode::Tongue6, 0.9, 0.02, 2.0, 0.5);
        assert!(sup.weights.iter().all(|row| row.iter().all(|&w| w == 0.0)));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_tongue_indices_match_channels() {
        for (i, &ch) in TONGUE_CHS.iter().enumerate() {
            assert_eq!(CHANNELS_50[TONGUE_IDXS[i]], ch);
        }
    }

    #[test]
    fn test_supervision_matrix_tongue6_and_all50() {
        let actions: Vec<String> = vec![
            "neutral", "TongueOut", "TongueDown", "JawOpen", "CheekPuff",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let sup = build_step_supervision_matrix(&actions, FinetuneMode::Tongue6, 0.88, 0.004, 2.5, 0.0);
        // neutral: all 6 tongue channels negative w=1.0
        for &ti in &TONGUE_IDXS {
            assert_eq!(sup.weights[0][ti], 1.0);
            assert!(!sup.is_pos[0][ti]);
        }
        // TongueDown: TongueDown pos, TongueLeft/Right/Up/Roll hard neg w=2.5, TongueOut unlabeled (0.0)
        assert!(sup.is_pos[2][36]);
        assert_eq!(sup.targets[2][36], 0.88);
        assert_eq!(sup.weights[2][33], 2.5);
        assert_eq!(sup.weights[2][32], 0.0);
        // JawOpen: all 6 tongue channels hard neg w=2.5
        for &ti in &TONGUE_IDXS {
            assert_eq!(sup.weights[3][ti], 2.5);
        }
        // Only TongueOut and TongueDown are active
        assert!(sup.active_ch_mask[32]);
        assert!(sup.active_ch_mask[36]);
        assert!(!sup.active_ch_mask[0]);
    }

    #[test]
    fn test_chronological_holdout() {
        let mut actions = Vec::new();
        for _ in 0..15 {
            actions.push("neutral".to_string());
        }
        for _ in 0..15 {
            actions.push("TongueDown".to_string());
        }
        let (tr, va) = split_chronological_holdout(&actions, 0.20);
        assert_eq!(tr.len(), 24);
        assert_eq!(va.len(), 6);
        assert_eq!(va, vec![12, 13, 14, 27, 28, 29]);
    }
}
