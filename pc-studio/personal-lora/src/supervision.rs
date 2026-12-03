use anyhow::{Context, Result, bail};
use image::imageops::FilterType;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fs;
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
        let step = normalize_action(raw_act);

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

impl PromptCandidateRef {
    fn step_id(&self) -> Option<&str> {
        self.prompt_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| self.id.as_deref().filter(|s| !s.is_empty()))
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
    source_seq: Option<i64>,
}

impl SampleRow {
    fn candidate_step(&self) -> Option<&str> {
        self.prompt_candidate.as_ref().and_then(|c| c.step_id())
    }

    fn effective_step(&self, prefer_candidate_only: bool) -> Option<&str> {
        if prefer_candidate_only {
            return self.candidate_step();
        }
        self.candidate_step()
            .or_else(|| self.action.as_deref().filter(|s| !s.is_empty()))
            .or_else(|| self.prompt_id.as_deref().filter(|s| !s.is_empty()))
    }

    fn is_usable_phase(&self, prefer_candidate_only: bool) -> bool {
        if prefer_candidate_only {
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

/// Parse all non-excluded, non-evaluation-only rows from a `samples.jsonl` file.
/// When ANY row carries a `prompt_candidate` marker (true for all guided PC Studio captures),
/// restrict strictly to steady-state `prompt_candidate` frames so reaction ramp-up, release-tail,
/// paused, and skipped-step frames never contaminate training or validation.
fn parse_usable_rows(samples_jsonl: &Path) -> Result<(Vec<SampleRow>, bool)> {
    let content = fs::read_to_string(samples_jsonl)
        .with_context(|| format!("failed to read {}", samples_jsonl.display()))?;
    let mut rows = Vec::new();
    let mut has_any_candidate = false;

    for (line_no, line) in content.lines().enumerate() {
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
        if row.review_excluded.unwrap_or(false) {
            continue;
        }
        if row.candidate_step().is_some() {
            has_any_candidate = true;
        }
        rows.push(row);
    }

    Ok((rows, has_any_candidate))
}

fn resolve_session_image_path(session_root: &Path, rel_or_abs: &str) -> Result<PathBuf> {
    let p = PathBuf::from(rel_or_abs);
    if p.is_absolute() {
        return Ok(p);
    }
    for comp in p.components() {
        if matches!(comp, Component::ParentDir | Component::Prefix(_) | Component::RootDir) {
            bail!(
                "Unsafe relative image path '{}' escapes session directory",
                rel_or_abs
            );
        }
    }
    Ok(session_root.join(p))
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
    let (rows, use_candidates_only) = parse_usable_rows(samples_jsonl)?;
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

pub fn load_grayscale_400(path: &Path) -> Result<Vec<u8>> {
    let img = image::open(path)
        .with_context(|| format!("failed to open image {}", path.display()))?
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
    let (raw_rows, use_candidates_only) = parse_usable_rows(samples_jsonl)?;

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
            step_order.push(step_s.clone());
        }
        by_step.entry(step_s).or_default().push(row);
    }

    let mut images_u8 = Vec::new();
    let mut actions = Vec::new();

    for step in step_order {
        let mut rows = by_step.remove(&step).unwrap();
        rows.sort_by_key(|r| r.mouth_sensor_ns.or(r.source_seq).unwrap_or(0));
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
            let full_path = resolve_session_image_path(root, &r.image)?;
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
