use crate::augment::augment_personal_ir_batch;
use crate::lora::{tensor_1d, tensor_2d, to_vec_f32};
use crate::model::{COSINE_NORM_EPS, ConvNeXtLoRAModel};
use crate::onnx_io::{
    BaseModelSnapshot, PersonalLoraMeta, SidecarUpdate, build_updated_sidecar_bytes,
    decode_f32_b64, load_compatible_base_snapshot, patch_onnx_initializers_bytes,
    sha256_hex, write_model_pair_atomic,
};
use crate::supervision::{
    FinetuneMode, LoadedDataset, TONGUE_DIR_IDXS, build_step_supervision_matrix,
    split_chronological_holdout,
};
use anyhow::{Context, Result, bail};
use burn::tensor::activation::sigmoid;
use burn::tensor::{Device, Gradients, Tensor};
use rand::seq::SliceRandom;
use rand::rngs::StdRng;
use rand::SeedableRng;
use serde::Serialize;
use std::f64::consts::PI;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

pub const CANCELLED_ERR_MSG: &str = "Personal fine-tuning cancelled";

#[derive(Debug, Clone, Copy)]
pub struct CancelledError;

impl std::fmt::Display for CancelledError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(CANCELLED_ERR_MSG)
    }
}

impl std::error::Error for CancelledError {}

pub fn is_cancelled_error(err: &anyhow::Error) -> bool {
    err.downcast_ref::<CancelledError>().is_some()
        || err.to_string().contains(CANCELLED_ERR_MSG)
}

#[derive(Debug, Clone, Serialize)]
pub struct FinetuneProgress {
    pub phase: String,
    pub epoch: usize,
    pub total_epochs: usize,
    pub backend: String,
    pub n_frames: usize,
    pub ep0_score: Option<f32>,
    pub best_score: Option<f32>,
    pub best_epoch: usize,
    pub elapsed_s: f64,
}

#[derive(Default, Clone)]
pub struct FinetuneHooks {
    pub cancel: Option<Arc<AtomicBool>>,
    pub on_progress: Option<Arc<dyn Fn(FinetuneProgress) + Send + Sync>>,
    /// Hint whether a hardware GPU adapter is available for `wgpu` (prevents panic-abort on no-GPU hosts).
    pub allow_wgpu: Option<bool>,
    /// Original base model path to record in `personal_lora.base_model_path`.
    pub base_model_path_record: Option<String>,
    /// UTC ISO-8601 timestamp to record in `personal_lora.created_at_utc`.
    pub created_at_utc: Option<String>,
}

impl FinetuneHooks {
    fn is_cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    }

    fn emit(&self, p: FinetuneProgress) {
        if let Some(ref cb) = self.on_progress {
            cb(p);
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FinetuneConfig {
    pub mode: String,
    pub lora_rank: usize,
    pub lora_alpha: f32,
    pub lora_dropout: f32,
    pub epochs: usize,
    pub batch_size: usize,
    pub lr_backbone: f32,
    pub lr_head: f32,
    pub lr_cosine: f32,
    pub weight_decay: f32,
    pub w_param_anchor: f32,
    pub w_self_kd: f32,
    pub w_self_kd_logit: f32,
    pub w_emb_anchor: f32,
    pub w_emb_pos_mult: f32,
    pub w_emb_rest_mult: f32,
    pub lock_untouched_head: bool,
    pub w_hard_neg: f32,
    pub w_bilateral_neg: f32,
    pub y_pos: f32,
    pub y_neg: f32,
    pub val_frac: f64,
    pub epoch0_min_gain: f32,
    pub use_local_shading: bool,
    pub use_aug: bool,
    pub seed: u64,
    pub r0_mode: String,
    pub dir_loss_boost: f32,
}

impl Default for FinetuneConfig {
    fn default() -> Self {
        Self {
            mode: "curated24".to_string(),
            lora_rank: 16,
            lora_alpha: 32.0,
            lora_dropout: 0.05,
            epochs: 30,
            batch_size: 24,
            lr_backbone: 4e-4,
            lr_head: 4e-4,
            lr_cosine: 6e-4,
            weight_decay: 1e-4,
            w_param_anchor: 0.05,
            w_self_kd: 1.5,
            w_self_kd_logit: 0.35,
            w_emb_anchor: 3.0,
            w_emb_pos_mult: 0.0,
            w_emb_rest_mult: 1.0,
            lock_untouched_head: true,
            w_hard_neg: 2.5,
            w_bilateral_neg: 0.0,
            y_pos: 0.88,
            y_neg: 0.004,
            val_frac: 0.20,
            epoch0_min_gain: 0.08,
            use_local_shading: true,
            use_aug: true,
            seed: 42,
            r0_mode: "user_rest".to_string(),
            dir_loss_boost: 1.25,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct HoldoutMetrics {
    pub epoch: usize,
    pub score: f32,
    pub mean_sep: f32,
    pub min_sep: f32,
    pub mean_fp20: f32,
    pub mean_neg_p90: f32,
    pub anchor_mae: f32,
    pub emb_cos_drift: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrainSummary {
    pub mode: String,
    pub backend: String,
    pub n_total_frames: usize,
    pub n_train_frames: usize,
    pub n_val_frames: usize,
    pub n_trainable_params: usize,
    pub n_lora_layers: usize,
    pub elapsed_s: f64,
    pub epoch0_metrics: HoldoutMetrics,
    pub best_epoch: usize,
    pub best_metrics: HoldoutMetrics,
    pub kept_epoch0: bool,
    pub out_onnx: String,
    pub out_json: String,
    pub onnx_sha256: String,
    pub r0_norm: f32,
}

/// Branchless exact SmoothL1 matching PyTorch `F.smooth_l1_loss(a, b, beta=beta, reduction='none')`.
fn smooth_l1_2d(diff: Tensor<2>, beta: f32) -> Tensor<2> {
    let abs_d = diff.abs();
    let quad = abs_d.clone().clamp_max(beta);
    let lin = abs_d - quad.clone();
    (quad.clone() * quad) * (0.5 / beta) + lin
}

/// Numerically stable BCE with logits: `max(z, 0) - z * y + log(1 + exp(-|z|))`.
fn bce_with_logits_2d(logits: Tensor<2>, targets: Tensor<2>) -> Tensor<2> {
    let pos = logits.clone().clamp_min(0.0);
    let abs_z = logits.clone().abs();
    pos - logits * targets + ((-abs_z).exp() + 1.0).log()
}

/// Exact channel-balanced supervised loss + Self-KD + asymmetric 384-d cosine embedding anchor.
#[allow(clippy::too_many_arguments)]
fn compute_personal_loss(
    h_ft: Tensor<2>,
    logits: Tensor<2>,
    h_base_inner: Tensor<2>,
    base_logits_inner: Tensor<2>,
    targets_batch: &[[f32; 50]],
    sup_w_batch: &[[f32; 50]],
    is_pos_batch: &[[bool; 50]],
    cfg: &FinetuneConfig,
    inner_device: &Device,
) -> Tensor<1> {
    let bs = targets_batch.len();

    // Precompute exact per-slot effective supervision weights, unlabeled mask, and embedding frame weights on CPU
    let mut targets_flat = Vec::with_capacity(bs * 50);
    let mut eff_w_flat = vec![0.0f32; bs * 50];
    let mut unlab_flat = Vec::with_capacity(bs * 50);
    let mut unlab_sum = 0.0f32;

    for b in 0..bs {
        for ci in 0..50 {
            targets_flat.push(targets_batch[b][ci]);
            if sup_w_batch[b][ci] <= 0.0 {
                unlab_flat.push(1.0f32);
                unlab_sum += 1.0;
            } else {
                unlab_flat.push(0.0f32);
            }
        }
    }

    // Channel-balanced effective weights (100% mathematically equivalent to Python 50-channel loop)
    let mut active_ch_count = 0usize;
    let mut ch_info: [(f32, f32, f32, f32); 50] = [(0.0, 0.0, 0.0, 1.0); 50]; // (wp_sum, wn_sum, parts, boost)
    for ci in 0..50 {
        let mut wp_sum = 0.0f32;
        let mut wn_sum = 0.0f32;
        let mut has_p = false;
        let mut has_n = false;
        for b in 0..bs {
            let w = sup_w_batch[b][ci];
            if w > 0.0 {
                if is_pos_batch[b][ci] {
                    has_p = true;
                    wp_sum += w;
                } else {
                    has_n = true;
                    wn_sum += w;
                }
            }
        }
        if has_p || has_n {
            active_ch_count += 1;
            let parts = (if has_p { 1.0 } else { 0.0 }) + (if has_n { 1.0 } else { 0.0 });
            let boost = if TONGUE_DIR_IDXS.contains(&ci) {
                cfg.dir_loss_boost
            } else {
                1.0
            };
            ch_info[ci] = (wp_sum.max(1e-8), wn_sum.max(1e-8), parts, boost);
        }
    }

    if active_ch_count > 0 {
        let inv_n_ch = 1.0 / (active_ch_count as f32);
        for ci in 0..50 {
            let (wp_sum, wn_sum, parts, boost) = ch_info[ci];
            if parts > 0.0 {
                let ch_scale = boost * inv_n_ch / parts;
                for b in 0..bs {
                    let w = sup_w_batch[b][ci];
                    if w > 0.0 {
                        let denom = if is_pos_batch[b][ci] { wp_sum } else { wn_sum };
                        eff_w_flat[b * 50 + ci] = (w / denom) * ch_scale;
                    }
                }
            }
        }
    }

    let targets_t = tensor_2d(&targets_flat, [bs, 50], inner_device).autodiff();
    let eff_w_t = tensor_2d(&eff_w_flat, [bs, 50], inner_device).autodiff();
    let unlab_t = tensor_2d(&unlab_flat, [bs, 50], inner_device).autodiff();

    let probs = sigmoid(logits.clone());
    let base_probs = sigmoid(base_logits_inner.clone()).autodiff();
    let base_logits_ad = base_logits_inner.autodiff();

    let bce = bce_with_logits_2d(logits.clone(), targets_t.clone());
    let p_diff = probs.clone() - targets_t;
    let reg = smooth_l1_2d(p_diff.clone(), 0.04) * 0.70 + (p_diff.clone() * p_diff) * 0.30;
    let el_sup = bce * 0.40 + reg * 0.60;
    let loss_sup = (el_sup * eff_w_t).sum();

    // Self-KD on unlabeled slots
    let denom_kd = unlab_sum.max(1.0);
    let kd_prob = smooth_l1_2d(probs - base_probs, 0.03);
    let kd_logit = smooth_l1_2d(
        logits.clamp(-7.0, 7.0) - base_logits_ad.clamp(-7.0, 7.0),
        1.5,
    );
    let loss_kd_p = (kd_prob * unlab_t.clone()).sum() / denom_kd;
    let loss_kd_z = (kd_logit * unlab_t).sum() / denom_kd;
    let loss_kd = loss_kd_p * cfg.w_self_kd + loss_kd_z * cfg.w_self_kd_logit;

    let mut total = loss_sup + loss_kd;

    // Asymmetric 384-d cosine embedding manifold anchor
    if cfg.w_emb_anchor > 0.0 {
        let mut frame_w = Vec::with_capacity(bs);
        let mut w_sum = 0.0f32;
        for b in 0..bs {
            let has_any_pos = is_pos_batch[b].iter().any(|&p| p);
            let fw = if has_any_pos {
                cfg.w_emb_pos_mult
            } else {
                cfg.w_emb_rest_mult
            };
            frame_w.push(fw);
            w_sum += fw;
        }
        if w_sum > 0.0 {
            let u_ft_norm = (h_ft.clone() * h_ft.clone())
                .sum_dim(1)
                .sqrt()
                .clamp_min(COSINE_NORM_EPS);
            let u_ft = h_ft / u_ft_norm;

            let u_base_norm = (h_base_inner.clone() * h_base_inner.clone())
                .sum_dim(1)
                .sqrt()
                .clamp_min(COSINE_NORM_EPS);
            let u_base = (h_base_inner / u_base_norm).autodiff();

            let cos_sim = (u_ft * u_base).sum_dim(1); // [B, 1]
            let cos_dist = -cos_sim + 1.0;
            let fw_t = tensor_2d(&frame_w, [bs, 1], inner_device).autodiff();
            let loss_emb = (cos_dist * fw_t).sum() * (cfg.w_emb_anchor / w_sum.max(1e-6));
            total = total + loss_emb;
        }
    }

    total
}

/// Linear-interpolated percentile matching `numpy.percentile(vals, q)`.
fn np_percentile(vals: &[f32], q: f64) -> f32 {
    if vals.is_empty() {
        return 0.0;
    }
    let mut s = vals.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    if s.len() == 1 {
        return s[0];
    }
    let pos = (q / 100.0) * ((s.len() - 1) as f64);
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let frac = (pos - (lo as f64)) as f32;
    s[lo] * (1.0 - frac) + s[hi] * frac
}

fn np_median(vals: &[f32]) -> f32 {
    np_percentile(vals, 50.0)
}

/// Score internal holdout using precomputed frozen validation prefixes (no autodiff).
#[allow(clippy::too_many_arguments)]
fn score_internal_holdout(
    model: &ConvNeXtLoRAModel,
    val_prefixes: &[(Tensor<4>, Tensor<3>)],
    base_probs_val: &[[f32; 50]],
    base_h_val: &[[f32; 384]],
    sup_w_val: &[[f32; 50]],
    is_pos_val: &[[bool; 50]],
    epoch: usize,
    cancel: Option<&AtomicBool>,
) -> Result<HoldoutMetrics> {
    let n_val = base_probs_val.len();
    let mut probs: Vec<[f32; 50]> = Vec::with_capacity(n_val);
    let mut h_all: Vec<[f32; 384]> = Vec::with_capacity(n_val);

    for (f2_mid, t1) in val_prefixes {
        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            bail!("{CANCELLED_ERR_MSG}");
        }
        let (h_t, logits_t) = model.forward_eval_tail(f2_mid.clone(), t1.clone());
        let p_vec = to_vec_f32(&sigmoid(logits_t));
        let h_vec = to_vec_f32(&h_t);
        for chunk in p_vec.chunks_exact(50) {
            let mut row = [0.0f32; 50];
            row.copy_from_slice(chunk);
            probs.push(row);
        }
        for chunk in h_vec.chunks_exact(384) {
            let mut row = [0.0f32; 384];
            row.copy_from_slice(chunk);
            h_all.push(row);
        }
    }

    let mut seps = Vec::new();
    let mut neg_p90s = Vec::new();
    let mut fp20_rates = Vec::new();
    for ci in 0..50 {
        let mut p_pos = Vec::new();
        let mut p_neg = Vec::new();
        for i in 0..n_val {
            if sup_w_val[i][ci] > 0.0 {
                if is_pos_val[i][ci] {
                    p_pos.push(probs[i][ci]);
                } else {
                    p_neg.push(probs[i][ci]);
                }
            }
        }
        if !p_pos.is_empty() && !p_neg.is_empty() {
            seps.push(np_median(&p_pos) - np_median(&p_neg));
            neg_p90s.push(np_percentile(&p_neg, 90.0));
            let fp = p_neg.iter().filter(|&&v| v >= 0.20).count() as f32 / (p_neg.len() as f32);
            fp20_rates.push(fp);
        }
    }

    let mut unlab_mae_sum = 0.0f64;
    let mut unlab_cnt = 0usize;
    for i in 0..n_val {
        for ci in 0..50 {
            if sup_w_val[i][ci] <= 0.0 {
                unlab_mae_sum += (probs[i][ci] - base_probs_val[i][ci]).abs() as f64;
                unlab_cnt += 1;
            }
        }
    }
    let anchor_mae = if unlab_cnt > 0 {
        (unlab_mae_sum / (unlab_cnt as f64)) as f32
    } else {
        0.0
    };

    let mut cos_drift_sum = 0.0f64;
    for i in 0..n_val {
        let n1 = h_all[i]
            .iter()
            .map(|&v| (v as f64) * (v as f64))
            .sum::<f64>()
            .sqrt()
            .max(1e-5);
        let n0 = base_h_val[i]
            .iter()
            .map(|&v| (v as f64) * (v as f64))
            .sum::<f64>()
            .sqrt()
            .max(1e-5);
        let dot: f64 = h_all[i]
            .iter()
            .zip(base_h_val[i].iter())
            .map(|(&a, &b)| (a as f64) * (b as f64))
            .sum();
        cos_drift_sum += 1.0 - dot / (n1 * n0);
    }
    let emb_cos_drift = if n_val > 0 {
        (cos_drift_sum / (n_val as f64)) as f32
    } else {
        0.0
    };

    let mean_sep = if seps.is_empty() {
        0.0
    } else {
        seps.iter().sum::<f32>() / (seps.len() as f32)
    };
    let min_sep = seps.iter().copied().fold(f32::INFINITY, f32::min);
    let min_sep = if min_sep.is_finite() { min_sep } else { 0.0 };
    let mean_fp20 = if fp20_rates.is_empty() {
        0.0
    } else {
        fp20_rates.iter().sum::<f32>() / (fp20_rates.len() as f32)
    };
    let mean_neg_p90 = if neg_p90s.is_empty() {
        0.0
    } else {
        neg_p90s.iter().sum::<f32>() / (neg_p90s.len() as f32)
    };

    let score = mean_sep + 0.40 * min_sep - 1.50 * mean_fp20 - 0.60 * mean_neg_p90
        - 2.00 * anchor_mae
        - 0.50 * emb_cos_drift;

    Ok(HoldoutMetrics {
        epoch,
        score,
        mean_sep,
        min_sep,
        mean_fp20,
        mean_neg_p90,
        anchor_mae,
        emb_cos_drift,
    })
}

/// Custom exact PyTorch-matching AdamW optimizer over the 37 trainable tensors (34 LoRA 2D + 3 Cosine).
struct PersonalAdamW {
    step: usize,
    beta1: f32,
    beta2: f32,
    eps: f32,
    weight_decay: f32,
    m_lora: Vec<Tensor<2>>,
    v_lora: Vec<Tensor<2>>,
    m_cos_w: Tensor<2>,
    v_cos_w: Tensor<2>,
    m_cos_ls: Tensor<1>,
    v_cos_ls: Tensor<1>,
    m_cos_b: Tensor<1>,
    v_cos_b: Tensor<1>,
    row_mask_2d: Tensor<2>,     // [50, 1] active=1.0, untouched=0.0
    row_inv_mask_2d: Tensor<2>, // [50, 1] active=0.0, untouched=1.0
    row_mask_1d: Tensor<1>,     // [50]
    row_inv_mask_1d: Tensor<1>, // [50]
}

impl PersonalAdamW {
    fn new(model: &ConvNeXtLoRAModel, active_ch_mask: &[bool; 50], weight_decay: f32) -> Self {
        let dev = &model.inner_device;
        let mut m_lora = Vec::with_capacity(34);
        let mut v_lora = Vec::with_capacity(34);
        for p in model.lora_params_2d() {
            let dims = p.dims();
            m_lora.push(Tensor::<2>::zeros(dims, dev));
            v_lora.push(Tensor::<2>::zeros(dims, dev));
        }

        let mask_f: Vec<f32> = active_ch_mask
            .iter()
            .map(|&a| if a { 1.0 } else { 0.0 })
            .collect();
        let inv_mask_f: Vec<f32> = active_ch_mask
            .iter()
            .map(|&a| if a { 0.0 } else { 1.0 })
            .collect();

        Self {
            step: 0,
            beta1: 0.9,
            beta2: 0.999,
            eps: 1e-8,
            weight_decay,
            m_lora,
            v_lora,
            m_cos_w: Tensor::<2>::zeros([50, 384], dev),
            v_cos_w: Tensor::<2>::zeros([50, 384], dev),
            m_cos_ls: Tensor::<1>::zeros([50], dev),
            v_cos_ls: Tensor::<1>::zeros([50], dev),
            m_cos_b: Tensor::<1>::zeros([50], dev),
            v_cos_b: Tensor::<1>::zeros([50], dev),
            row_mask_2d: tensor_2d(&mask_f, [50, 1], dev),
            row_inv_mask_2d: tensor_2d(&inv_mask_f, [50, 1], dev),
            row_mask_1d: tensor_1d(&mask_f, dev),
            row_inv_mask_1d: tensor_1d(&inv_mask_f, dev),
        }
    }

    fn adamw_update_2d(
        p: Tensor<2>,
        g: Tensor<2>,
        m: &mut Tensor<2>,
        v: &mut Tensor<2>,
        lr: f32,
        wd: f32,
        beta1: f32,
        beta2: f32,
        eps: f32,
        bc1: f32,
        bc2: f32,
    ) -> Tensor<2> {
        let p_decayed = p * (1.0 - lr * wd);
        *m = m.clone() * beta1 + g.clone() * (1.0 - beta1);
        *v = v.clone() * beta2 + (g.clone() * g) * (1.0 - beta2);
        let step_size = lr / bc1;
        let denom = (v.clone() / bc2).sqrt() + eps;
        p_decayed - (m.clone() / denom) * step_size
    }

    fn adamw_update_1d(
        p: Tensor<1>,
        g: Tensor<1>,
        m: &mut Tensor<1>,
        v: &mut Tensor<1>,
        lr: f32,
        wd: f32,
        beta1: f32,
        beta2: f32,
        eps: f32,
        bc1: f32,
        bc2: f32,
    ) -> Tensor<1> {
        let p_decayed = p * (1.0 - lr * wd);
        *m = m.clone() * beta1 + g.clone() * (1.0 - beta1);
        *v = v.clone() * beta2 + (g.clone() * g) * (1.0 - beta2);
        let step_size = lr / bc1;
        let denom = (v.clone() / bc2).sqrt() + eps;
        p_decayed - (m.clone() / denom) * step_size
    }

    #[allow(clippy::too_many_arguments)]
    fn step_model(
        &mut self,
        model: &mut ConvNeXtLoRAModel,
        grads: &Gradients,
        lr_mult: f32,
        cfg: &FinetuneConfig,
    ) -> bool {
        self.step += 1;
        let bc1 = 1.0 - self.beta1.powi(self.step as i32);
        let bc2 = 1.0 - self.beta2.powi(self.step as i32);

        // 1. Gather all 37 gradients (on inner device)
        let mut lora_grads: Vec<Option<Tensor<2>>> = model
            .lora_params_2d()
            .into_iter()
            .map(|p| p.grad(grads))
            .collect();
        let mut g_cos_w = model.cos_weight.grad(grads);
        let mut g_cos_ls = model.cos_log_scale.grad(grads);
        let mut g_cos_b = model.cos_bias.grad(grads);

        // 2. Strictly mask untouched cosine_head rows BEFORE grad norm clipping
        if cfg.lock_untouched_head {
            if let Some(g) = g_cos_w.take() {
                g_cos_w = Some(g * self.row_mask_2d.clone());
            }
            if let Some(g) = g_cos_ls.take() {
                g_cos_ls = Some(g * self.row_mask_1d.clone());
            }
            if let Some(g) = g_cos_b.take() {
                g_cos_b = Some(g * self.row_mask_1d.clone());
            }
        }

        // 3. Global L2 norm clipping (max_norm = 1.0)
        let mut norm_sq_t = Tensor::<1>::zeros([1], &model.inner_device);
        for g_opt in &lora_grads {
            if let Some(g) = g_opt {
                norm_sq_t = norm_sq_t + (g.clone() * g.clone()).sum();
            }
        }
        if let Some(ref g) = g_cos_w {
            norm_sq_t = norm_sq_t + (g.clone() * g.clone()).sum();
        }
        if let Some(ref g) = g_cos_ls {
            norm_sq_t = norm_sq_t + (g.clone() * g.clone()).sum();
        }
        if let Some(ref g) = g_cos_b {
            norm_sq_t = norm_sq_t + (g.clone() * g.clone()).sum();
        }
        let total_norm = to_vec_f32(&norm_sq_t)[0].sqrt();
        if !total_norm.is_finite() {
            return false;
        }
        let clip_coef = (1.0f32 / (total_norm + 1e-6)).min(1.0);

        // 4. Update all 34 LoRA 2D tensors (0..24 backbone, 24..34 head)
        let lr_bb = cfg.lr_backbone * lr_mult;
        let lr_hd = cfg.lr_head * lr_mult;
        let lr_cos = cfg.lr_cosine * lr_mult;

        for (idx, (slot, g_opt)) in model
            .lora_params_2d_mut()
            .into_iter()
            .zip(lora_grads.drain(..))
            .enumerate()
        {
            if let Some(mut g) = g_opt {
                if clip_coef < 1.0 {
                    g = g * clip_coef;
                }
                let lr = if idx < 24 { lr_bb } else { lr_hd };
                let p_inner = slot.clone().inner();
                let p_new = Self::adamw_update_2d(
                    p_inner,
                    g,
                    &mut self.m_lora[idx],
                    &mut self.v_lora[idx],
                    lr,
                    self.weight_decay,
                    self.beta1,
                    self.beta2,
                    self.eps,
                    bc1,
                    bc2,
                );
                *slot = p_new.autodiff().require_grad();
            }
        }

        // 5. Update CosineClassifier parameters + zero-drift lock on untouched rows
        if let Some(mut g) = g_cos_w {
            if clip_coef < 1.0 {
                g = g * clip_coef;
            }
            let mut p_new = Self::adamw_update_2d(
                model.cos_weight.clone().inner(),
                g,
                &mut self.m_cos_w,
                &mut self.v_cos_w,
                lr_cos,
                self.weight_decay,
                self.beta1,
                self.beta2,
                self.eps,
                bc1,
                bc2,
            );
            if cfg.lock_untouched_head {
                p_new = p_new * self.row_mask_2d.clone()
                    + model.base_cos_weight.clone() * self.row_inv_mask_2d.clone();
            }
            model.cos_weight = p_new.autodiff().require_grad();
        }

        if let Some(mut g) = g_cos_ls {
            if clip_coef < 1.0 {
                g = g * clip_coef;
            }
            let mut p_new = Self::adamw_update_1d(
                model.cos_log_scale.clone().inner(),
                g,
                &mut self.m_cos_ls,
                &mut self.v_cos_ls,
                lr_cos,
                self.weight_decay,
                self.beta1,
                self.beta2,
                self.eps,
                bc1,
                bc2,
            );
            if cfg.lock_untouched_head {
                p_new = p_new * self.row_mask_1d.clone()
                    + model.base_cos_log_scale.clone() * self.row_inv_mask_1d.clone();
            }
            model.cos_log_scale = p_new.autodiff().require_grad();
        }

        if let Some(mut g) = g_cos_b {
            if clip_coef < 1.0 {
                g = g * clip_coef;
            }
            let mut p_new = Self::adamw_update_1d(
                model.cos_bias.clone().inner(),
                g,
                &mut self.m_cos_b,
                &mut self.v_cos_b,
                lr_cos,
                self.weight_decay,
                self.beta1,
                self.beta2,
                self.eps,
                bc1,
                bc2,
            );
            if cfg.lock_untouched_head {
                p_new = p_new * self.row_mask_1d.clone()
                    + model.base_cos_bias.clone() * self.row_inv_mask_1d.clone();
            }
            model.cos_bias = p_new.autodiff().require_grad();
        }
        true
    }
}

fn compute_lr_mult(step: usize, warmup_steps: usize, total_steps: usize) -> f32 {
    if step < warmup_steps {
        ((step + 1) as f64 / (warmup_steps as f64)) as f32
    } else {
        let prog = (((step - warmup_steps) as f64)
            / ((total_steps.saturating_sub(warmup_steps)).max(1) as f64))
        .min(1.0);
        (0.05 + 0.95 * 0.5 * (1.0 + (PI * prog).cos())) as f32
    }
}

/// Select Burn device from `auto|wgpu|cpu|flex`, respecting `allow_wgpu` and wrapping `wgpu`
/// initialization inside `catch_unwind` (requires `panic = "unwind"` in release).
pub fn select_device_with_gpu_hint(backend: &str, allow_wgpu: Option<bool>) -> Result<(Device, &'static str)> {
    let try_wgpu = || -> Result<Device> {
        let res = std::panic::catch_unwind(|| {
            let d = Device::wgpu(Default::default());
            let a = Tensor::<2>::from_data([[1.0f32, 2.0], [3.0, 4.0]], &d);
            let b = Tensor::<2>::from_data([[0.5f32, 0.25], [0.25, 0.5]], &d);
            let out = to_vec_f32(&a.matmul(b));
            assert!(out.len() == 4 && out.iter().all(|v| v.is_finite()));
            d
        });
        res.map_err(|_| {
            anyhow::anyhow!(
                "No compatible GPU compute device could be initialized for GPU fine-tuning. Switch compute backend to Auto or CPU."
            )
        })
    };
    match backend {
        "wgpu" => {
            if allow_wgpu == Some(false) {
                bail!("No hardware GPU adapter was detected for GPU fine-tuning. Switch compute backend to Auto or CPU.");
            }
            Ok((try_wgpu()?, "wgpu"))
        }
        "cpu" | "flex" => Ok((Device::flex(), "cpu-flex")),
        "auto" => {
            if allow_wgpu == Some(false) {
                return Ok((Device::flex(), "cpu-flex"));
            }
            match try_wgpu() {
                Ok(d) => Ok((d, "wgpu")),
                Err(_) => Ok((Device::flex(), "cpu-flex")),
            }
        }
        other => bail!("Unsupported backend '{}'; expected auto|wgpu|cpu", other),
    }
}

/// Select Burn device from `auto|wgpu|cpu|flex`.
pub fn select_device(backend: &str) -> Result<(Device, &'static str)> {
    select_device_with_gpu_hint(backend, None)
}

/// Run personal LoRA fine-tuning on a loaded dataset and export patched ONNX + updated sidecar JSON.
pub fn finetune_and_export(
    base_onnx: &Path,
    base_json: &Path,
    dataset: &LoadedDataset,
    out_onnx: &Path,
    cfg: &FinetuneConfig,
    backend_req: &str,
    note: &str,
) -> Result<TrainSummary> {
    finetune_and_export_with_hooks(
        base_onnx,
        base_json,
        dataset,
        out_onnx,
        cfg,
        backend_req,
        note,
        &FinetuneHooks::default(),
    )
}

fn paths_alias(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

/// Run personal LoRA fine-tuning with cooperative cancellation and structured progress callbacks.
#[allow(clippy::too_many_arguments)]
pub fn finetune_and_export_with_hooks(
    base_onnx: &Path,
    base_json: &Path,
    dataset: &LoadedDataset,
    out_onnx: &Path,
    cfg: &FinetuneConfig,
    backend_req: &str,
    note: &str,
    hooks: &FinetuneHooks,
) -> Result<TrainSummary> {
    if hooks.is_cancelled() {
        return Err(anyhow::Error::new(CancelledError));
    }
    let snapshot = load_compatible_base_snapshot(base_onnx, base_json)?;
    finetune_and_export_from_snapshot(
        &snapshot,
        base_onnx,
        base_json,
        dataset,
        out_onnx,
        cfg,
        backend_req,
        note,
        hooks,
    )
}

/// Run personal LoRA fine-tuning using an already-loaded immutable `BaseModelSnapshot`.
#[allow(clippy::too_many_arguments)]
pub fn finetune_and_export_from_snapshot(
    snapshot: &BaseModelSnapshot,
    base_onnx: &Path,
    base_json: &Path,
    dataset: &LoadedDataset,
    out_onnx: &Path,
    cfg: &FinetuneConfig,
    backend_req: &str,
    note: &str,
    hooks: &FinetuneHooks,
) -> Result<TrainSummary> {
    let t0 = Instant::now();
    if hooks.is_cancelled() {
        return Err(anyhow::Error::new(CancelledError));
    }
    if cfg.batch_size == 0 {
        bail!("Invalid fine-tuning config: batch_size must be >= 1");
    }
    if dataset.images_u8.len() != dataset.actions.len() {
        bail!(
            "Dataset mismatch: {} images vs {} action labels",
            dataset.images_u8.len(),
            dataset.actions.len()
        );
    }
    for (i, img) in dataset.images_u8.iter().enumerate() {
        if img.len() != 400 * 400 {
            bail!(
                "Dataset image #{i} has {} bytes, expected 160000 (400x400 grayscale)",
                img.len()
            );
        }
    }
    if !out_onnx
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("onnx"))
    {
        bail!("Output personal model path must have a .onnx extension.");
    }
    let out_json: PathBuf = out_onnx.with_extension("json");
    if paths_alias(out_onnx, &out_json)
        || paths_alias(out_onnx, base_onnx)
        || paths_alias(out_onnx, base_json)
        || paths_alias(&out_json, base_onnx)
        || paths_alias(&out_json, base_json)
    {
        bail!("Output personal model paths must be distinct and must not alias the base model.");
    }
    if !cfg.val_frac.is_finite() || cfg.val_frac <= 0.0 || cfg.val_frac >= 1.0 {
        bail!("Invalid fine-tuning config: val_frac must be finite and in (0, 1) so Epoch-0 validation guard can run.");
    }
    let mode = FinetuneMode::parse(&cfg.mode)?;
    let rest_idx = dataset.rest_indices();
    if rest_idx.is_empty() {
        bail!("Guided dataset must include 'neutral' or 'rest' frames for personal fine-tuning.");
    }

    let (device, backend_name) = select_device_with_gpu_hint(backend_req, hooks.allow_wgpu)?;

    hooks.emit(FinetuneProgress {
        phase: "loading".to_string(),
        epoch: 0,
        total_epochs: cfg.epochs,
        backend: backend_name.to_string(),
        n_frames: dataset.actions.len(),
        ep0_score: None,
        best_score: None,
        best_epoch: 0,
        elapsed_s: t0.elapsed().as_secs_f64(),
    });

    if hooks.is_cancelled() {
        return Err(anyhow::Error::new(CancelledError));
    }
    let base_onnx_sha256 = snapshot.onnx_sha256().to_string();
    let mut rng = StdRng::seed_from_u64(cfg.seed);

    let mut model = ConvNeXtLoRAModel::from_onnx(
        snapshot.weights(),
        cfg.lora_rank,
        cfg.lora_alpha,
        cfg.lora_dropout,
        device,
        &mut rng,
    )?;
    let prior = model.capture_prior();
    let n_trainable = model.count_trainable_params();

    let sup = build_step_supervision_matrix(
        &dataset.actions,
        mode,
        cfg.y_pos,
        cfg.y_neg,
        cfg.w_hard_neg,
        cfg.w_bilateral_neg,
    );
    if !sup.active_ch_mask.iter().any(|&a| a) {
        bail!(
            "This recording has no matching positive poses for the selected fine-tuning scope ({}). Choose a matching scope or record a guided session first.",
            mode.as_str()
        );
    }

    let (tr_idx, va_idx) = if cfg.val_frac > 0.0 {
        split_chronological_holdout(&dataset.actions, cfg.val_frac)
    } else {
        ((0..dataset.actions.len()).collect(), Vec::new())
    };
    let has_val = !va_idx.is_empty();
    if cfg.val_frac > 0.0 {
        let mut val_has_pos_and_neg = false;
        if has_val {
            for ch in 0..50 {
                if !sup.active_ch_mask[ch] {
                    continue;
                }
                let mut any_pos = false;
                let mut any_neg = false;
                for &vi in &va_idx {
                    if sup.weights[vi][ch] > 0.0 {
                        if sup.is_pos[vi][ch] {
                            any_pos = true;
                        } else {
                            any_neg = true;
                        }
                    }
                }
                if any_pos && any_neg {
                    val_has_pos_and_neg = true;
                    break;
                }
            }
        }
        if !val_has_pos_and_neg {
            bail!("This recording does not have enough usable expression frames for personal fine-tuning (validation holdout requires at least 5 frames per pose including Relax).");
        }
    }

    hooks.emit(FinetuneProgress {
        phase: "preparing".to_string(),
        epoch: 0,
        total_epochs: cfg.epochs,
        backend: backend_name.to_string(),
        n_frames: dataset.actions.len(),
        ep0_score: None,
        best_score: None,
        best_epoch: 0,
        elapsed_s: t0.elapsed().as_secs_f64(),
    });

    // Precompute frozen validation prefixes & base outputs ONCE (val is unaugmented)
    let mut val_prefixes: Vec<(Tensor<4>, Tensor<3>)> = Vec::new();
    let mut base_probs_val: Vec<[f32; 50]> = Vec::new();
    let mut base_h_val: Vec<[f32; 384]> = Vec::new();
    let mut sup_w_val: Vec<[f32; 50]> = Vec::new();
    let mut is_pos_val: Vec<[bool; 50]> = Vec::new();

    if has_val {
        for &vi in &va_idx {
            sup_w_val.push(sup.weights[vi]);
            is_pos_val.push(sup.is_pos[vi]);
        }
        for chunk in va_idx.chunks(cfg.batch_size) {
            if hooks.is_cancelled() {
                return Err(anyhow::Error::new(CancelledError));
            }
            let f32_frames: Vec<Vec<f32>> = chunk
                .iter()
                .map(|&i| dataset.images_u8[i].iter().map(|&p| (p as f32) / 255.0).collect())
                .collect();
            let prep = model.prepare_frames_f32(&f32_frames);
            let (f2_mid, t1) = model.run_prefix(prep);
            let (bh, blogits) = model.forward_base_tail(f2_mid.clone(), t1.clone());
            let bp_vec = to_vec_f32(&sigmoid(blogits));
            let bh_vec = to_vec_f32(&bh);
            for row in bp_vec.chunks_exact(50) {
                let mut arr = [0.0f32; 50];
                arr.copy_from_slice(row);
                base_probs_val.push(arr);
            }
            for row in bh_vec.chunks_exact(384) {
                let mut arr = [0.0f32; 384];
                arr.copy_from_slice(row);
                base_h_val.push(arr);
            }
            val_prefixes.push((f2_mid, t1));
        }
    }

    if hooks.is_cancelled() {
        return Err(anyhow::Error::new(CancelledError));
    }

    let ep0_metrics = if has_val {
        let m = score_internal_holdout(
            &model,
            &val_prefixes,
            &base_probs_val,
            &base_h_val,
            &sup_w_val,
            &is_pos_val,
            0,
            hooks.cancel.as_deref(),
        )?;
        if !m.score.is_finite() {
            bail!("Baseline evaluation produced a non-finite score; aborting personal fine-tuning.");
        }
        m
    } else {
        HoldoutMetrics {
            epoch: 0,
            score: 0.0,
            ..Default::default()
        }
    };

    hooks.emit(FinetuneProgress {
        phase: "epoch0".to_string(),
        epoch: 0,
        total_epochs: cfg.epochs,
        backend: backend_name.to_string(),
        n_frames: dataset.actions.len(),
        ep0_score: if has_val { Some(ep0_metrics.score) } else { None },
        best_score: if has_val { Some(ep0_metrics.score) } else { None },
        best_epoch: 0,
        elapsed_s: t0.elapsed().as_secs_f64(),
    });

    let mut best_score = ep0_metrics.score + cfg.epoch0_min_gain;
    let mut best_epoch = 0usize;
    let mut best_metrics = ep0_metrics.clone();
    let mut best_snap = model.snapshot_trainable();

    let n_tr = tr_idx.len();
    let steps_per_ep = n_tr.div_ceil(cfg.batch_size).max(1);
    let total_steps = cfg.epochs * steps_per_ep;
    let warmup_steps = ((0.10 * (total_steps as f64)) as usize).max(2);

    let mut opt = PersonalAdamW::new(&model, &sup.active_ch_mask, cfg.weight_decay);
    let mut global_step = 0usize;
    let mut perm = tr_idx.clone();

    'epochs: for ep in 1..=cfg.epochs {
        if hooks.is_cancelled() {
            return Err(anyhow::Error::new(CancelledError));
        }
        perm.shuffle(&mut rng);
        for start in (0..n_tr).step_by(cfg.batch_size) {
            if hooks.is_cancelled() {
                return Err(anyhow::Error::new(CancelledError));
            }
            let mut end = (start + cfg.batch_size).min(n_tr);
            let b_idx: &[usize] = if cfg.batch_size >= 2 && end - start < 2 && n_tr >= 2 {
                let s = n_tr.saturating_sub(cfg.batch_size.min(n_tr));
                end = n_tr;
                &perm[s..end]
            } else {
                &perm[start..end]
            };

            let batch_imgs_u8: Vec<&[u8]> = b_idx
                .iter()
                .map(|&i| dataset.images_u8[i].as_slice())
                .collect();
            let batch_f32: Vec<Vec<f32>> = if cfg.use_aug {
                augment_personal_ir_batch(&batch_imgs_u8, cfg.use_local_shading, &mut rng)
            } else {
                batch_imgs_u8
                    .iter()
                    .map(|raw| raw.iter().map(|&p| (p as f32) / 255.0).collect())
                    .collect()
            };

            // Run shared frozen prefix ONCE on inner device (stem + stage0 + stage1 + t1 + stage2[:2])
            let prepared = model.prepare_frames_f32(&batch_f32);
            let (f2_mid, t1) = model.run_prefix(prepared);

            // Base model tail (no-grad, eval mode) for Self-KD & cosine embedding anchor
            let (h_base, base_logits) = model.forward_base_tail(f2_mid.clone(), t1.clone());

            // Fine-tuned tail (autodiff, train mode with dropout & style jitter)
            let (h_ft, logits) = model.forward_train_tail(f2_mid, t1, &mut rng);

            let targets_b: Vec<[f32; 50]> = b_idx.iter().map(|&i| sup.targets[i]).collect();
            let sup_w_b: Vec<[f32; 50]> = b_idx.iter().map(|&i| sup.weights[i]).collect();
            let is_pos_b: Vec<[bool; 50]> = b_idx.iter().map(|&i| sup.is_pos[i]).collect();

            let mut loss = compute_personal_loss(
                h_ft,
                logits,
                h_base,
                base_logits,
                &targets_b,
                &sup_w_b,
                &is_pos_b,
                cfg,
                &model.inner_device,
            );
            if cfg.w_param_anchor > 0.0 {
                loss = loss + model.param_anchor_loss(&prior) * cfg.w_param_anchor;
            }

            let grads = loss.backward();
            let lr_mult = compute_lr_mult(global_step, warmup_steps, total_steps);
            if !opt.step_model(&mut model, &grads, lr_mult, cfg) {
                // Non-finite gradient encountered — halt optimization cleanly and keep last valid best snapshot.
                break 'epochs;
            }
            global_step += 1;
        }

        if hooks.is_cancelled() {
            return Err(anyhow::Error::new(CancelledError));
        }

        if has_val {
            let val_m = score_internal_holdout(
                &model,
                &val_prefixes,
                &base_probs_val,
                &base_h_val,
                &sup_w_val,
                &is_pos_val,
                ep,
                hooks.cancel.as_deref(),
            )?;
            if val_m.score.is_finite() && val_m.score > best_score + 1e-5 {
                best_score = val_m.score;
                best_epoch = ep;
                best_metrics = val_m;
                best_snap = model.snapshot_trainable();
            }
        } else {
            let (w_u, sc, bi) = model.extract_cosine_sidecar();
            let all_ok = w_u.iter().all(|v| v.is_finite())
                && sc.iter().all(|v| v.is_finite())
                && bi.iter().all(|v| v.is_finite())
                && model
                    .lora_params_2d()
                    .iter()
                    .all(|p| to_vec_f32(&(*p).clone().inner()).iter().all(|v| v.is_finite()));
            if all_ok {
                best_epoch = ep;
                best_snap = model.snapshot_trainable();
            }
        }

        hooks.emit(FinetuneProgress {
            phase: "training".to_string(),
            epoch: ep,
            total_epochs: cfg.epochs,
            backend: backend_name.to_string(),
            n_frames: dataset.actions.len(),
            ep0_score: if has_val { Some(ep0_metrics.score) } else { None },
            best_score: if has_val { Some(best_metrics.score) } else { None },
            best_epoch,
            elapsed_s: t0.elapsed().as_secs_f64(),
        });
    }

    if hooks.is_cancelled() {
        return Err(anyhow::Error::new(CancelledError));
    }

    hooks.emit(FinetuneProgress {
        phase: "exporting".to_string(),
        epoch: cfg.epochs,
        total_epochs: cfg.epochs,
        backend: backend_name.to_string(),
        n_frames: dataset.actions.len(),
        ep0_score: if has_val { Some(ep0_metrics.score) } else { None },
        best_score: if has_val { Some(best_metrics.score) } else { None },
        best_epoch,
        elapsed_s: t0.elapsed().as_secs_f64(),
    });

    // Restore best checkpoint
    model.restore_trainable(&best_snap);
    let kept_epoch0 = best_epoch == 0;

    // Recompute r0_anchor from user's neutral/rest frames using restored model
    let mut r0_acc = [0.0f64; 384];
    for chunk in rest_idx.chunks(cfg.batch_size) {
        if hooks.is_cancelled() {
            return Err(anyhow::Error::new(CancelledError));
        }
        let f32_frames: Vec<Vec<f32>> = chunk
            .iter()
            .map(|&i| dataset.images_u8[i].iter().map(|&p| (p as f32) / 255.0).collect())
            .collect();
        let prep = model.prepare_frames_f32(&f32_frames);
        let (f2_mid, t1) = model.run_prefix(prep);
        let (h_rest, _) = model.forward_eval_tail(f2_mid, t1);
        let h_vec = to_vec_f32(&h_rest);
        for row in h_vec.chunks_exact(384) {
            for (acc, &v) in r0_acc.iter_mut().zip(row.iter()) {
                *acc += v as f64;
            }
        }
    }
    let n_rest = rest_idx.len() as f64;
    let r0_user: Vec<f32> = r0_acc.iter().map(|&s| (s / n_rest) as f32).collect();

    let r0_anchor: Vec<f32> = match cfg.r0_mode.as_str() {
        "base" | "blend_50" => {
            let base_meta: serde_json::Value = serde_json::from_str(snapshot.sidecar_raw())
                .context("parse cached base sidecar JSON")?;
            let b64 = base_meta["fonc"]["r0_anchor_f32_b64"]
                .as_str()
                .context("missing base fonc.r0_anchor_f32_b64")?;
            let r0_base = decode_f32_b64(b64)?;
            if cfg.r0_mode == "base" {
                r0_base
            } else {
                r0_user
                    .iter()
                    .zip(r0_base.iter())
                    .map(|(&u, &b)| 0.5 * u + 0.5 * b)
                    .collect()
            }
        }
        _ => r0_user,
    };
    let r0_norm: f32 = r0_anchor
        .iter()
        .map(|&v| (v as f64) * (v as f64))
        .sum::<f64>()
        .sqrt() as f32;
    if !r0_norm.is_finite() || r0_norm < 1e-6 || !r0_anchor.iter().all(|v| v.is_finite()) {
        bail!("Fine-tuning produced a degenerate resting anchor (r0_norm={r0_norm}); aborting export to protect model integrity.");
    }

    // Build patches & sidecar cosine head arrays from the immutable base snapshot.
    // When kept_epoch0, skip unused LoRA merge math and keep ONNX bytes bit-identical to base snapshot.
    let (patched_onnx_bytes, w_unit, scale, bias) = if kept_epoch0 {
        let (w_u, sc, bi) = model.extract_cosine_sidecar();
        (snapshot.onnx_bytes().to_vec(), w_u, sc, bi)
    } else {
        let (patches, w_u, sc, bi) = model.build_onnx_patches_and_sidecar();
        for (name, vals) in &patches {
            if !vals.iter().all(|v| v.is_finite()) {
                bail!("Fine-tuning produced non-finite values in weight '{name}'; aborting export.");
            }
        }
        let bytes = patch_onnx_initializers_bytes(snapshot.onnx_bytes(), &patches)?;
        (bytes, w_u, sc, bi)
    };
    let onnx_sha256 = sha256_hex(&patched_onnx_bytes);

    let r0_source = format!("personal_{}_n{}", cfg.r0_mode, rest_idx.len());
    let personal_meta = PersonalLoraMeta {
        mode: cfg.mode.clone(),
        base_model_path: hooks
            .base_model_path_record
            .clone()
            .unwrap_or_else(|| base_onnx.display().to_string()),
        base_onnx_sha256,
        created_at_utc: hooks.created_at_utc.clone().unwrap_or_default(),
        kept_epoch0,
        best_epoch,
        n_frames: dataset.actions.len(),
        backend: backend_name.to_string(),
    };
    let sidecar_bytes = build_updated_sidecar_bytes(
        snapshot.sidecar_raw(),
        &SidecarUpdate {
            onnx_sha256: &onnx_sha256,
            note,
            r0_anchor: &r0_anchor,
            r0_source: &r0_source,
            w_unit: &w_unit,
            scale: &scale,
            bias: &bias,
            personal_lora: Some(&personal_meta),
        },
    )?;

    // Final cancellation check immediately before atomic pair commit.
    if hooks.is_cancelled() {
        return Err(anyhow::Error::new(CancelledError));
    }
    write_model_pair_atomic(out_onnx, &patched_onnx_bytes, &out_json, &sidecar_bytes)?;

    let elapsed_s = t0.elapsed().as_secs_f64();
    hooks.emit(FinetuneProgress {
        phase: "done".to_string(),
        epoch: cfg.epochs,
        total_epochs: cfg.epochs,
        backend: backend_name.to_string(),
        n_frames: dataset.actions.len(),
        ep0_score: if has_val { Some(ep0_metrics.score) } else { None },
        best_score: if has_val { Some(best_metrics.score) } else { None },
        best_epoch,
        elapsed_s,
    });

    Ok(TrainSummary {
        mode: cfg.mode.clone(),
        backend: backend_name.to_string(),
        n_total_frames: dataset.actions.len(),
        n_train_frames: tr_idx.len(),
        n_val_frames: va_idx.len(),
        n_trainable_params: n_trainable,
        n_lora_layers: 17,
        elapsed_s: (elapsed_s * 1000.0).round() / 1000.0,
        epoch0_metrics: ep0_metrics,
        best_epoch,
        best_metrics,
        kept_epoch0,
        out_onnx: out_onnx.display().to_string(),
        out_json: out_json.display().to_string(),
        onnx_sha256,
        r0_norm,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::onnx_io::read_onnx_weights;
    use crate::supervision::load_grayscale_400;

    fn test_paths() -> Option<(PathBuf, PathBuf, PathBuf)> {
        let base_onnx = PathBuf::from(std::env::var("PICOET_LORA_TEST_ONNX").ok()?);
        let fixtures = PathBuf::from(std::env::var("PICOET_LORA_TEST_FIXTURES").ok()?);
        let base_json = base_onnx.with_extension("json");
        if !base_onnx.is_file() || !base_json.is_file() || !fixtures.is_dir() {
            return None;
        }
        Some((base_onnx, base_json, fixtures))
    }

    fn make_synthetic_dataset(fixtures: &Path) -> Option<LoadedDataset> {
        let p0 = fixtures.join("sample0_rest.png");
        let p1 = fixtures.join("sample1_tongue_down.png");
        if !p0.is_file() || !p1.is_file() {
            return None;
        }
        let img0 = load_grayscale_400(&p0).unwrap();
        let img1 = load_grayscale_400(&p1).unwrap();
        let mut images_u8 = Vec::new();
        let mut actions = Vec::new();
        for _ in 0..6 {
            images_u8.push(img0.clone());
            actions.push("neutral".to_string());
        }
        for _ in 0..6 {
            images_u8.push(img1.clone());
            actions.push("TongueDown".to_string());
        }
        Some(LoadedDataset { images_u8, actions })
    }

    #[test]
    fn test_device_hint_falls_back_to_cpu_flex_without_wgpu() {
        let (_, name) = select_device_with_gpu_hint("auto", Some(false)).unwrap();
        assert_eq!(name, "cpu-flex");
        let (_, cpu_name) = select_device_with_gpu_hint("cpu", Some(false)).unwrap();
        assert_eq!(cpu_name, "cpu-flex");
        let err = select_device_with_gpu_hint("wgpu", Some(false)).unwrap_err();
        assert!(err.to_string().contains("No hardware GPU"));
    }

    #[test]
    fn test_pre_cancelled_hook_aborts_immediately() {
        let flag = Arc::new(AtomicBool::new(true));
        let hooks = FinetuneHooks {
            cancel: Some(flag),
            ..Default::default()
        };
        let ds = LoadedDataset {
            images_u8: vec![vec![0u8; 400 * 400]],
            actions: vec!["neutral".to_string()],
        };
        let err = finetune_and_export_with_hooks(
            Path::new("nonexistent.onnx"),
            Path::new("nonexistent.json"),
            &ds,
            Path::new("out.onnx"),
            &FinetuneConfig::default(),
            "cpu",
            "cancel-test",
            &hooks,
        )
        .unwrap_err();
        assert!(err.to_string().contains(CANCELLED_ERR_MSG));
    }

    #[test]
    fn test_epoch0_guard_keeps_base_bit_identical() {
        let Some((base_onnx, base_json, fixtures)) = test_paths() else {
            return;
        };
        let Some(ds) = make_synthetic_dataset(&fixtures) else {
            return;
        };

        let tmp_dir = std::env::temp_dir().join("picoet_lora_test_ep0");
        let out_onnx = tmp_dir.join("ep0_guard.onnx");
        let cfg = FinetuneConfig {
            mode: "tongue6".to_string(),
            epochs: 2,
            epoch0_min_gain: 99.0,
            use_aug: false,
            ..Default::default()
        };
        let backend = if std::env::var("PICOET_LORA_TEST_WGPU").is_ok() {
            "wgpu"
        } else {
            "cpu"
        };
        let summary = finetune_and_export(
            &base_onnx,
            &base_json,
            &ds,
            &out_onnx,
            &cfg,
            backend,
            "test-ep0-guard",
        )
        .unwrap();

        assert!(summary.kept_epoch0, "expected kept_epoch0=true");
        assert_eq!(summary.best_epoch, 0);
        let base_sha = sha256_hex(&fs::read(&base_onnx).unwrap());
        assert_eq!(summary.onnx_sha256, base_sha, "Epoch-0 ONNX must be bit-identical to base");
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_untouched_cosine_zero_drift_and_e2e_onnx_export() {
        let Some((base_onnx, base_json, fixtures)) = test_paths() else {
            return;
        };
        let Some(ds) = make_synthetic_dataset(&fixtures) else {
            return;
        };

        let tmp_dir = std::env::temp_dir().join("picoet_lora_test_e2e");
        let out_onnx = tmp_dir.join("e2e_personal.onnx");
        let cfg = FinetuneConfig {
            mode: "tongue6".to_string(),
            epochs: 3,
            epoch0_min_gain: -99.0,
            use_aug: false,
            ..Default::default()
        };
        let backend = if std::env::var("PICOET_LORA_TEST_WGPU").is_ok() {
            "wgpu"
        } else {
            "cpu"
        };
        let summary = finetune_and_export(
            &base_onnx,
            &base_json,
            &ds,
            &out_onnx,
            &cfg,
            backend,
            "test-e2e",
        )
        .unwrap();

        assert!(!summary.kept_epoch0);
        assert!(summary.best_epoch >= 1);

        let base_w = read_onnx_weights(&base_onnx).unwrap();
        let new_w = read_onnx_weights(&out_onnx).unwrap();
        assert_eq!(new_w.initializers.len(), base_w.initializers.len());
        assert_eq!(new_w.node_count, base_w.node_count);

        let bw = base_w.get_f32("sattn_head.mlp.4.weight").unwrap().as_f32().unwrap();
        let nw = new_w.get_f32("sattn_head.mlp.4.weight").unwrap().as_f32().unwrap();
        let bls = base_w.get_f32("sattn_head.mlp.4.log_scale").unwrap().as_f32().unwrap();
        let nls = new_w.get_f32("sattn_head.mlp.4.log_scale").unwrap().as_f32().unwrap();
        let bb = base_w.get_f32("onnx::Add_603").unwrap().as_f32().unwrap();
        let nb = new_w.get_f32("onnx::Add_603").unwrap().as_f32().unwrap();
        let clip598 = new_w.get_f32("onnx::Clip_598").unwrap().as_f32().unwrap();

        let mut active_moved = false;
        for ci in 0..50 {
            let row_diff: f32 = (0..384)
                .map(|j| (bw[ci * 384 + j] - nw[ci * 384 + j]).abs())
                .fold(0.0f32, f32::max);
            let ls_diff = (bls[ci] - nls[ci]).abs();
            let b_diff = (bb[ci] - nb[ci]).abs();
            let l2 = nw[ci * 384..(ci + 1) * 384]
                .iter()
                .map(|&v| (v as f64) * (v as f64))
                .sum::<f64>()
                .sqrt() as f32;
            assert!(
                (clip598[ci] - l2).abs() < 1e-5,
                "onnx::Clip_598[{}] mismatch: {} vs {}",
                ci,
                clip598[ci],
                l2
            );
            if ci == 36 {
                if row_diff > 0.0 || ls_diff > 0.0 || b_diff > 0.0 {
                    active_moved = true;
                }
            } else {
                assert_eq!(row_diff, 0.0, "untouched cosine weight row {} drifted!", ci);
                assert_eq!(ls_diff, 0.0, "untouched cosine log_scale row {} drifted!", ci);
                assert_eq!(b_diff, 0.0, "untouched cosine bias row {} drifted!", ci);
            }
        }
        assert!(active_moved, "active TongueDown channel did not update!");

        let meta: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(out_onnx.with_extension("json")).unwrap())
                .unwrap();
        assert_eq!(meta["onnx_sha256"].as_str().unwrap(), summary.onnx_sha256);
        assert_eq!(meta["personal_lora"]["mode"].as_str().unwrap(), "tongue6");
        let r0 = decode_f32_b64(meta["fonc"]["r0_anchor_f32_b64"].as_str().unwrap()).unwrap();
        assert_eq!(r0.len(), 384);
        let wu = decode_f32_b64(meta["fonc"]["cosine_head"]["w_unit_f32_b64"].as_str().unwrap()).unwrap();
        assert_eq!(wu.len(), 50 * 384);

        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
