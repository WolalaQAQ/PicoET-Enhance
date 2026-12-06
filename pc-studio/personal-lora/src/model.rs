use crate::augment::prepare_u45_batch;
use crate::lora::{
    LoRAConv1x1, LoRALinear, dropout_2d, tensor_1d, tensor_2d, tensor_4d, to_vec_f32,
};
use crate::onnx_io::OnnxWeights;
use anyhow::{Result, bail};
use burn::tensor::activation::{gelu, sigmoid, softmax};
use burn::tensor::module::{avg_pool2d, conv2d};
use burn::tensor::ops::{AvgPoolOptions, ConvOptions};
use burn::tensor::{Device, Tensor, TensorData};
use rand::Rng;
use std::collections::HashMap;
use std::f32::consts::PI;

pub const LN2D_EPS: f32 = 1e-6;
pub const HEAD_LN_EPS: f32 = 1e-5;
pub const COSINE_NORM_EPS: f32 = 1e-5;
pub const COSINE_MAX_SCALE: f32 = 9.5;
pub const COSINE_MIN_LOG_SCALE: f32 = -2.0;

#[inline]
fn sample_normal_vec<R: Rng>(n: usize, rng: &mut R) -> Vec<f32> {
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let u1 = rng.random::<f32>().clamp(1e-7, 1.0 - 1e-7);
        let u2 = rng.random::<f32>();
        out.push((-2.0 * u1.ln()).sqrt() * (2.0 * PI * u2).cos());
    }
    out
}

/// Transpose a row-major `[rows, cols]` flat slice into `[cols, rows]`.
fn transpose_2d_slice(data: &[f32], rows: usize, cols: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; rows * cols];
    for r in 0..rows {
        for c in 0..cols {
            out[c * rows + r] = data[r * cols + c];
        }
    }
    out
}

/// Exact `timm` LayerNorm2d over channel dim `1` for `[B, C, H, W]` with biased variance.
fn layer_norm_2d(x: Tensor<4>, weight: Tensor<1>, bias: Tensor<1>, eps: f32) -> Tensor<4> {
    let [_, c, _, _] = x.dims();
    let mean = x.clone().mean_dim(1);
    let xc = x - mean;
    let var = (xc.clone() * xc.clone()).mean_dim(1);
    let norm = xc / (var + eps).sqrt();
    norm * weight.reshape([1, c, 1, 1]) + bias.reshape([1, c, 1, 1])
}

/// Exact LayerNorm over last dim for 2D `[B, C]`.
fn layer_norm_2d_vec(x: Tensor<2>, weight: Tensor<1>, bias: Tensor<1>, eps: f32) -> Tensor<2> {
    let mean = x.clone().mean_dim(1);
    let xc = x - mean;
    let var = (xc.clone() * xc.clone()).mean_dim(1);
    let norm = xc / (var + eps).sqrt();
    norm * weight.unsqueeze::<2>() + bias.unsqueeze::<2>()
}

/// Exact LayerNorm over last dim for 3D `[B, N, C]`.
fn layer_norm_3d(x: Tensor<3>, weight: Tensor<1>, bias: Tensor<1>, eps: f32) -> Tensor<3> {
    let [_, _, c] = x.dims();
    let mean = x.clone().mean_dim(2);
    let xc = x - mean;
    let var = (xc.clone() * xc.clone()).mean_dim(2);
    let norm = xc / (var + eps).sqrt();
    norm * weight.reshape([1, 1, c]) + bias.reshape([1, 1, c])
}

/// Precompute the exact `16 x 8` half_pixel bilinear upsampling matrix matching
/// PyTorch `F.interpolate(..., size=(16, 16), mode="bilinear", align_corners=False)`.
fn build_bilinear_8_to_16_matrix(device: &Device) -> Tensor<2> {
    let mut mat = vec![0.0f32; 16 * 8];
    for dst in 0..16 {
        let src = (((dst as f32) + 0.5) * 0.5 - 0.5).clamp(0.0, 7.0);
        let i0 = src.floor() as usize;
        let i1 = (i0 + 1).min(7);
        let w1 = src - (i0 as f32);
        let w0 = 1.0 - w1;
        mat[dst * 8 + i0] += w0;
        mat[dst * 8 + i1] += w1;
    }
    tensor_2d(&mat, [16, 8], device)
}

/// Differentiable separable 8x8 -> 16x16 bilinear upsampling (align_corners=False).
fn upsample_8_to_16(x: Tensor<4>, u_t: Tensor<2>) -> Tensor<4> {
    let [bs, c, h, w] = x.dims();
    debug_assert_eq!(h, 8);
    debug_assert_eq!(w, 8);
    let x_h = x
        .reshape([bs * c * 8, 8])
        .matmul(u_t.clone())
        .reshape([bs * c, 8, 16]);
    x_h.swap_dims(1, 2)
        .reshape([bs * c * 16, 8])
        .matmul(u_t)
        .reshape([bs * c, 16, 16])
        .swap_dims(1, 2)
        .reshape([bs, c, 16, 16])
}

/// Build the spatial coordinate buffers `c6 [1, 256, 6]` and `c2 [1, 256, 2]` for `G = 16`.
fn build_spatial_coords(device: &Device) -> (Tensor<3>, Tensor<3>) {
    let g = 16usize;
    let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
    let mut c6 = Vec::with_capacity(g * g * 6);
    let mut c2 = Vec::with_capacity(g * g * 2);
    for iy in 0..g {
        let yy = -1.0 + 2.0 * (iy as f32) / ((g - 1) as f32);
        for ix in 0..g {
            let xx = -1.0 + 2.0 * (ix as f32) / ((g - 1) as f32);
            let u = (xx - yy) * inv_sqrt2;
            let v = (xx + yy) * inv_sqrt2;
            c6.extend_from_slice(&[xx, yy, u, v, xx * xx, yy * yy]);
            c2.extend_from_slice(&[xx, yy]);
        }
    }
    let t6 = Tensor::from_data(TensorData::new(c6, [1, g * g, 6]), device);
    let t2 = Tensor::from_data(TensorData::new(c2, [1, g * g, 2]), device);
    (t6, t2)
}

#[derive(Clone)]
struct FrozenLayerNorm {
    weight: Tensor<1>,
    bias: Tensor<1>,
    eps: f32,
}

impl FrozenLayerNorm {
    fn from_onnx(w: &OnnxWeights, prefix: &str, eps: f32, device: &Device) -> Result<Self> {
        let wt = w.get_f32(&format!("{prefix}.weight"))?;
        let bt = w.get_f32(&format!("{prefix}.bias"))?;
        Ok(Self {
            weight: tensor_1d(wt.as_f32()?, device),
            bias: tensor_1d(bt.as_f32()?, device),
            eps,
        })
    }

    fn forward_nchw(&self, x: Tensor<4>) -> Tensor<4> {
        if x.is_autodiff() {
            layer_norm_2d(x, self.weight.clone().autodiff(), self.bias.clone().autodiff(), self.eps)
        } else {
            layer_norm_2d(x, self.weight.clone(), self.bias.clone(), self.eps)
        }
    }

    fn forward_2d(&self, x: Tensor<2>) -> Tensor<2> {
        if x.is_autodiff() {
            layer_norm_2d_vec(x, self.weight.clone().autodiff(), self.bias.clone().autodiff(), self.eps)
        } else {
            layer_norm_2d_vec(x, self.weight.clone(), self.bias.clone(), self.eps)
        }
    }

    fn forward_3d(&self, x: Tensor<3>) -> Tensor<3> {
        if x.is_autodiff() {
            layer_norm_3d(x, self.weight.clone().autodiff(), self.bias.clone().autodiff(), self.eps)
        } else {
            layer_norm_3d(x, self.weight.clone(), self.bias.clone(), self.eps)
        }
    }
}

#[derive(Clone)]
struct FrozenConv2d {
    weight: Tensor<4>,
    bias: Option<Tensor<1>>,
    stride: [usize; 2],
    padding: [usize; 2],
    groups: usize,
}

impl FrozenConv2d {
    fn from_onnx(
        w: &OnnxWeights,
        prefix: &str,
        stride: usize,
        padding: usize,
        groups: usize,
        device: &Device,
    ) -> Result<Self> {
        let wt = w.get_f32(&format!("{prefix}.weight"))?;
        let bt = w.get_f32(&format!("{prefix}.bias"))?;
        if wt.dims.len() != 4 {
            bail!("Expected 4D conv weight for {}, got {:?}", prefix, wt.dims);
        }
        let shape = [
            wt.dims[0] as usize,
            wt.dims[1] as usize,
            wt.dims[2] as usize,
            wt.dims[3] as usize,
        ];
        Ok(Self {
            weight: tensor_4d(wt.as_f32()?, shape, device),
            bias: Some(tensor_1d(bt.as_f32()?, device)),
            stride: [stride, stride],
            padding: [padding, padding],
            groups,
        })
    }

    fn forward(&self, x: Tensor<4>) -> Tensor<4> {
        if x.is_autodiff() {
            conv2d(
                x,
                self.weight.clone().autodiff(),
                self.bias.as_ref().map(|b| b.clone().autodiff()),
                ConvOptions::new(self.stride, self.padding, [1, 1], self.groups),
            )
        } else {
            conv2d(
                x,
                self.weight.clone(),
                self.bias.clone(),
                ConvOptions::new(self.stride, self.padding, [1, 1], self.groups),
            )
        }
    }
}

#[derive(Clone)]
struct FrozenLinear {
    /// Stored transposed `[in_features, out_features]` for direct `x @ w_t`.
    w_t: Tensor<2>,
    bias: Tensor<1>,
    out_features: usize,
}

impl FrozenLinear {
    fn from_onnx_transposed(
        w: &OnnxWeights,
        weight_name: &str,
        bias_name: &str,
        device: &Device,
    ) -> Result<Self> {
        let wt = w.get_f32(weight_name)?;
        let bt = w.get_f32(bias_name)?;
        if wt.dims.len() != 2 {
            bail!("Expected 2D weight for {}, got {:?}", weight_name, wt.dims);
        }
        let in_f = wt.dims[0] as usize;
        let out_f = wt.dims[1] as usize;
        Ok(Self {
            w_t: tensor_2d(wt.as_f32()?, [in_f, out_f], device),
            bias: tensor_1d(bt.as_f32()?, device),
            out_features: out_f,
        })
    }

    fn forward_3d(&self, x: Tensor<3>) -> Tensor<3> {
        let [bs, n, d] = x.dims();
        let ad = x.is_autodiff();
        let wt = if ad { self.w_t.clone().autodiff() } else { self.w_t.clone() };
        let b = if ad { self.bias.clone().autodiff() } else { self.bias.clone() };
        let y = x.reshape([bs * n, d]).matmul(wt) + b.unsqueeze::<2>();
        y.reshape([bs, n, self.out_features])
    }
}

fn require_dim(t: &crate::onnx_io::OnnxTensor, idx: usize) -> Result<usize> {
    let d = *t.dims.get(idx).ok_or_else(|| {
        anyhow::anyhow!(
            "ONNX tensor '{}' missing dimension {} (dims={:?})",
            t.name,
            idx,
            t.dims
        )
    })?;
    if d <= 0 {
        bail!(
            "ONNX tensor '{}' has non-positive dimension {} at axis {}",
            t.name,
            d,
            idx
        );
    }
    Ok(d as usize)
}

fn require_len<'a>(t: &'a crate::onnx_io::OnnxTensor, expected: usize) -> Result<&'a [f32]> {
    let vals = t.as_f32()?;
    if vals.len() != expected {
        bail!(
            "ONNX tensor '{}' has {} floats, expected {}",
            t.name,
            vals.len(),
            expected
        );
    }
    Ok(vals)
}

#[derive(Clone)]
struct FrozenConv1x1 {
    w_t: Tensor<2>,
    bias: Tensor<1>,
    out_channels: usize,
}

impl FrozenConv1x1 {
    fn from_onnx(w: &OnnxWeights, prefix: &str, device: &Device) -> Result<Self> {
        let wt = w.get_f32(&format!("{prefix}.weight"))?;
        let bt = w.get_f32(&format!("{prefix}.bias"))?;
        let out_c = require_dim(wt, 0)?;
        let in_c = require_dim(wt, 1)?;
        let w_vals = require_len(wt, out_c * in_c)?;
        let b_vals = require_len(bt, out_c)?;
        let w_out_in = tensor_2d(w_vals, [out_c, in_c], device);
        Ok(Self {
            w_t: w_out_in.transpose(),
            bias: tensor_1d(b_vals, device),
            out_channels: out_c,
        })
    }

    fn forward_nchw(&self, x: Tensor<4>) -> Tensor<4> {
        let [bs, c_in, h, w] = x.dims();
        let x2d = x.reshape([bs, c_in, h * w]).swap_dims(1, 2).reshape([bs * h * w, c_in]);
        let y2d = x2d.matmul(self.w_t.clone()) + self.bias.clone().unsqueeze::<2>();
        y2d.reshape([bs, h * w, self.out_channels])
            .swap_dims(1, 2)
            .reshape([bs, self.out_channels, h, w])
    }
}

#[derive(Clone)]
struct FrozenConvNeXtBlock {
    conv_dw: FrozenConv2d,
    norm: FrozenLayerNorm,
    fc1: FrozenConv1x1,
    fc2: FrozenConv1x1,
    gamma: Tensor<4>, // [1, C, 1, 1]
}

impl FrozenConvNeXtBlock {
    fn from_onnx(
        w: &OnnxWeights,
        stage: usize,
        block: usize,
        gamma_name: &str,
        channels: usize,
        device: &Device,
    ) -> Result<Self> {
        let p = format!("backbone.stages.{stage}.blocks.{block}");
        let conv_dw = FrozenConv2d::from_onnx(w, &format!("{p}.conv_dw"), 1, 3, channels, device)?;
        let norm = FrozenLayerNorm::from_onnx(w, &format!("{p}.norm"), LN2D_EPS, device)?;
        let fc1 = FrozenConv1x1::from_onnx(w, &format!("{p}.mlp.fc1"), device)?;
        let fc2 = FrozenConv1x1::from_onnx(w, &format!("{p}.mlp.fc2"), device)?;
        let gt = w.get_f32(gamma_name)?;
        let gamma = tensor_4d(require_len(gt, channels)?, [1, channels, 1, 1], device);
        Ok(Self {
            conv_dw,
            norm,
            fc1,
            fc2,
            gamma,
        })
    }

    fn forward(&self, x: Tensor<4>) -> Tensor<4> {
        let r = x.clone();
        let h = self.conv_dw.forward(x);
        let h = self.norm.forward_nchw(h);
        let h = self.fc1.forward_nchw(h);
        let h = gelu(h);
        let h = self.fc2.forward_nchw(h);
        h * self.gamma.clone() + r
    }
}

#[derive(Clone)]
pub struct LoRAConvNeXtBlock {
    conv_dw: FrozenConv2d,
    norm: FrozenLayerNorm,
    pub fc1: LoRAConv1x1,
    pub fc2: LoRAConv1x1,
    gamma: Tensor<4>,
}

impl LoRAConvNeXtBlock {
    fn from_onnx<R: Rng>(
        w: &OnnxWeights,
        stage: usize,
        block: usize,
        gamma_name: &str,
        channels: usize,
        rank: usize,
        alpha: f32,
        dropout: f32,
        device: &Device,
        rng: &mut R,
    ) -> Result<Self> {
        let p = format!("backbone.stages.{stage}.blocks.{block}");
        let conv_dw = FrozenConv2d::from_onnx(w, &format!("{p}.conv_dw"), 1, 3, channels, device)?;
        let norm = FrozenLayerNorm::from_onnx(w, &format!("{p}.norm"), LN2D_EPS, device)?;

        let fc1_w_name = format!("{p}.mlp.fc1.weight");
        let fc1_wt = w.get_f32(&fc1_w_name)?;
        let fc1_bt = w.get_f32(&format!("{p}.mlp.fc1.bias"))?;
        let fc1_out = require_dim(fc1_wt, 0)?;
        let fc1_in = require_dim(fc1_wt, 1)?;
        let fc1 = LoRAConv1x1::new(
            fc1_w_name,
            require_len(fc1_wt, fc1_out * fc1_in)?,
            Some(require_len(fc1_bt, fc1_out)?),
            fc1_out,
            fc1_in,
            rank,
            alpha,
            dropout,
            device,
            rng,
        );

        let fc2_w_name = format!("{p}.mlp.fc2.weight");
        let fc2_wt = w.get_f32(&fc2_w_name)?;
        let fc2_bt = w.get_f32(&format!("{p}.mlp.fc2.bias"))?;
        let fc2_out = require_dim(fc2_wt, 0)?;
        let fc2_in = require_dim(fc2_wt, 1)?;
        let fc2 = LoRAConv1x1::new(
            fc2_w_name,
            require_len(fc2_wt, fc2_out * fc2_in)?,
            Some(require_len(fc2_bt, fc2_out)?),
            fc2_out,
            fc2_in,
            rank,
            alpha,
            dropout,
            device,
            rng,
        );

        let gt = w.get_f32(gamma_name)?;
        let gamma = tensor_4d(require_len(gt, channels)?, [1, channels, 1, 1], device);
        Ok(Self {
            conv_dw,
            norm,
            fc1,
            fc2,
            gamma,
        })
    }

    fn forward_base(&self, x: Tensor<4>) -> Tensor<4> {
        let r = x.clone();
        let h = self.conv_dw.forward(x);
        let h = self.norm.forward_nchw(h);
        let h = self.fc1.forward_base_nchw(h);
        let h = gelu(h);
        let h = self.fc2.forward_base_nchw(h);
        h * self.gamma.clone() + r
    }

    fn forward_eval(&self, x: Tensor<4>) -> Tensor<4> {
        let r = x.clone();
        let h = self.conv_dw.forward(x);
        let h = self.norm.forward_nchw(h);
        let h = self.fc1.forward_eval_nchw(h);
        let h = gelu(h);
        let h = self.fc2.forward_eval_nchw(h);
        h * self.gamma.clone() + r
    }

    fn forward_train<R: Rng>(&self, x: Tensor<4>, rng: &mut R) -> Tensor<4> {
        let r = x.clone();
        let h = self.conv_dw.forward(x);
        let h = self.norm.forward_nchw(h);
        let h = self.fc1.forward_nchw(h, true, rng);
        let h = gelu(h);
        let h = self.fc2.forward_nchw(h, true, rng);
        h * self.gamma.clone().autodiff() + r
    }
}

/// Completely frozen prefix on inner (non-AD) device:
/// u45_grid, stem, stage0, stage1, t1_proj, stage2.downsample, stage2.blocks[0..2].
pub struct FrozenPrefix {
    pub u45_grid: Vec<(f32, f32)>,
    stem_conv: FrozenConv2d,
    stem_norm: FrozenLayerNorm,
    stage0_blocks: Vec<FrozenConvNeXtBlock>,
    stage1_down_norm: FrozenLayerNorm,
    stage1_down_conv: FrozenConv2d,
    stage1_blocks: Vec<FrozenConvNeXtBlock>,
    t1_ln0: FrozenLayerNorm,
    t1_fc: FrozenLinear,
    t1_ln2: FrozenLayerNorm,
    stage2_down_norm: FrozenLayerNorm,
    stage2_down_conv: FrozenConv2d,
    stage2_frozen_blocks: Vec<FrozenConvNeXtBlock>,
}

impl FrozenPrefix {
    pub fn from_onnx(w: &OnnxWeights, device: &Device) -> Result<Self> {
        let grid_t = w.get_f32("onnx::GridSample_558")?;
        let gvals = grid_t.as_f32()?;
        if gvals.len() != 256 * 256 * 2 {
            bail!("Unexpected u45_grid len {}", gvals.len());
        }
        let mut u45_grid = Vec::with_capacity(256 * 256);
        for pair in gvals.chunks_exact(2) {
            u45_grid.push((pair[0], pair[1]));
        }

        let stem_conv = FrozenConv2d::from_onnx(w, "backbone.stem.0", 4, 0, 1, device)?;
        let stem_norm = FrozenLayerNorm::from_onnx(w, "backbone.stem.1", LN2D_EPS, device)?;

        let stage0_blocks = vec![
            FrozenConvNeXtBlock::from_onnx(w, 0, 0, "onnx::Mul_562", 48, device)?,
            FrozenConvNeXtBlock::from_onnx(w, 0, 1, "onnx::Mul_563", 48, device)?,
        ];

        let stage1_down_norm =
            FrozenLayerNorm::from_onnx(w, "backbone.stages.1.downsample.0", LN2D_EPS, device)?;
        let stage1_down_conv =
            FrozenConv2d::from_onnx(w, "backbone.stages.1.downsample.1", 2, 0, 1, device)?;
        let stage1_blocks = vec![
            FrozenConvNeXtBlock::from_onnx(w, 1, 0, "onnx::Mul_564", 96, device)?,
            FrozenConvNeXtBlock::from_onnx(w, 1, 1, "onnx::Mul_565", 96, device)?,
        ];

        let t1_ln0 = FrozenLayerNorm::from_onnx(w, "t1_proj.0", HEAD_LN_EPS, device)?;
        let t1_fc =
            FrozenLinear::from_onnx_transposed(w, "onnx::MatMul_574", "t1_proj.1.bias", device)?;
        let t1_ln2 = FrozenLayerNorm::from_onnx(w, "t1_proj.2", HEAD_LN_EPS, device)?;

        let stage2_down_norm =
            FrozenLayerNorm::from_onnx(w, "backbone.stages.2.downsample.0", LN2D_EPS, device)?;
        let stage2_down_conv =
            FrozenConv2d::from_onnx(w, "backbone.stages.2.downsample.1", 2, 0, 1, device)?;
        let stage2_frozen_blocks = vec![
            FrozenConvNeXtBlock::from_onnx(w, 2, 0, "onnx::Mul_566", 192, device)?,
            FrozenConvNeXtBlock::from_onnx(w, 2, 1, "onnx::Mul_567", 192, device)?,
        ];

        Ok(Self {
            u45_grid,
            stem_conv,
            stem_norm,
            stage0_blocks,
            stage1_down_norm,
            stage1_down_conv,
            stage1_blocks,
            t1_ln0,
            t1_fc,
            t1_ln2,
            stage2_down_norm,
            stage2_down_conv,
            stage2_frozen_blocks,
        })
    }

    pub fn forward(&self, x: Tensor<4>) -> (Tensor<4>, Tensor<3>) {
        let [bs, _, _, _] = x.dims();
        let s = self.stem_norm.forward_nchw(self.stem_conv.forward(x));
        let mut f0 = s;
        for blk in &self.stage0_blocks {
            f0 = blk.forward(f0);
        }
        let mut f1 = self
            .stage1_down_conv
            .forward(self.stage1_down_norm.forward_nchw(f0));
        for blk in &self.stage1_blocks {
            f1 = blk.forward(f1);
        }

        let f1_pool = avg_pool2d(f1.clone(), AvgPoolOptions::new([2, 2]));
        let t1_in = f1_pool.permute([0, 2, 3, 1]).reshape([bs, 256, 96]);
        let t1 = self
            .t1_ln2
            .forward_3d(self.t1_fc.forward_3d(self.t1_ln0.forward_3d(t1_in)));

        let mut f2_mid = self
            .stage2_down_conv
            .forward(self.stage2_down_norm.forward_nchw(f1));
        for blk in &self.stage2_frozen_blocks {
            f2_mid = blk.forward(f2_mid);
        }
        (f2_mid, t1)
    }

    pub fn forward_with_debug(
        &self,
        x: Tensor<4>,
    ) -> (Tensor<4>, Tensor<4>, Tensor<4>, Tensor<4>, Tensor<3>) {
        let [bs, _, _, _] = x.dims();
        let stem_out = self.stem_norm.forward_nchw(self.stem_conv.forward(x));
        let mut f0 = stem_out.clone();
        for blk in &self.stage0_blocks {
            f0 = blk.forward(f0);
        }
        let mut f1 = self
            .stage1_down_conv
            .forward(self.stage1_down_norm.forward_nchw(f0.clone()));
        for blk in &self.stage1_blocks {
            f1 = blk.forward(f1);
        }
        let f1_pool = avg_pool2d(f1.clone(), AvgPoolOptions::new([2, 2]));
        let t1_in = f1_pool.permute([0, 2, 3, 1]).reshape([bs, 256, 96]);
        let t1 = self
            .t1_ln2
            .forward_3d(self.t1_fc.forward_3d(self.t1_ln0.forward_3d(t1_in)));

        let mut f2_mid = self
            .stage2_down_conv
            .forward(self.stage2_down_norm.forward_nchw(f1.clone()));
        for blk in &self.stage2_frozen_blocks {
            f2_mid = blk.forward(f2_mid);
        }
        (stem_out, f0, f1, f2_mid, t1)
    }
}

/// Snapshot of all trainable parameters (37 tensors: 34 LoRA 2D + 3 Cosine head) on CPU.
#[derive(Clone)]
pub struct TrainableSnapshot {
    pub lora_2d: Vec<Vec<f32>>,
    pub cos_weight: Vec<f32>,
    pub cos_log_scale: Vec<f32>,
    pub cos_bias: Vec<f32>,
}

/// Prior tensors on inner device for L2 parameter anchoring `||theta - theta_0||^2`.
pub struct PriorTensors {
    pub lora_2d: Vec<Tensor<2>>,
    pub cos_weight: Tensor<2>,
    pub cos_log_scale: Tensor<1>,
    pub cos_bias: Tensor<1>,
}

/// Full ConvNeXt-Femto + SpatialAttentionHead + CosineClassifier model with LoRA (`lora_s23_head`).
pub struct ConvNeXtLoRAModel {
    /// Non-autodiff inner device (e.g. `Device::wgpu(...)` or `Device::ndarray()`).
    pub inner_device: Device,
    pub prefix: FrozenPrefix,

    // Trainable stage2 last 4 blocks (blocks 2..5)
    pub stage2_lora_blocks: Vec<LoRAConvNeXtBlock>,

    // Stage 3 downsample (frozen) + 2 LoRA blocks (blocks 0..1)
    stage3_down_norm: FrozenLayerNorm,
    stage3_down_conv: FrozenConv2d,
    pub stage3_lora_blocks: Vec<LoRAConvNeXtBlock>,

    // Bilinear 8x8 -> 16x16 transpose matrix [8, 16]
    up8_16_t: Tensor<2>,

    // Token projections
    t2_ln: FrozenLayerNorm,
    t3_ln0: FrozenLayerNorm,
    pub t3_fc: LoRALinear,
    t3_ln2: FrozenLayerNorm,
    cls_ln0: FrozenLayerNorm,
    pub cls_fc: LoRALinear,
    cls_ln2: FrozenLayerNorm,
    stage_weights: [f32; 3],

    // SpatialAttentionHead
    c6: Tensor<3>, // [1, 256, 6]
    c2: Tensor<3>, // [1, 256, 2]
    pub attn_proj: LoRALinear,
    pub q_proj: LoRALinear,
    quad_proj: FrozenLinear,
    grid4_proj: FrozenLinear,
    mlp_ln0: FrozenLayerNorm,
    pub mlp_fc1: LoRALinear,

    // CosineClassifier (autodiff + require_grad, with frozen inner base copies for Self-KD & row-lock)
    pub cos_weight: Tensor<2>,
    pub cos_log_scale: Tensor<1>,
    pub cos_bias: Tensor<1>,
    pub base_cos_weight: Tensor<2>,
    pub base_cos_log_scale: Tensor<1>,
    pub base_cos_bias: Tensor<1>,
}

fn load_lora_linear_from_onnx<R: Rng>(
    w: &OnnxWeights,
    weight_name: &str,
    bias_name: &str,
    transposed_in_onnx: bool,
    rank: usize,
    alpha: f32,
    dropout: f32,
    device: &Device,
    rng: &mut R,
) -> Result<LoRALinear> {
    let wt = w.get_f32(weight_name)?;
    let bt = w.get_f32(bias_name)?;
    if wt.dims.len() != 2 {
        bail!("Expected 2D weight for {}, got {:?}", weight_name, wt.dims);
    }
    let (out_f, in_f, w_out_in) = if transposed_in_onnx {
        let in_f = wt.dims[0] as usize;
        let out_f = wt.dims[1] as usize;
        let t = transpose_2d_slice(wt.as_f32()?, in_f, out_f);
        (out_f, in_f, t)
    } else {
        let out_f = wt.dims[0] as usize;
        let in_f = wt.dims[1] as usize;
        (out_f, in_f, wt.as_f32()?.to_vec())
    };
    Ok(LoRALinear::new(
        weight_name.to_string(),
        transposed_in_onnx,
        &w_out_in,
        Some(bt.as_f32()?),
        out_f,
        in_f,
        rank,
        alpha,
        dropout,
        device,
        rng,
    ))
}

impl ConvNeXtLoRAModel {
    pub fn from_onnx<R: Rng>(
        w: &OnnxWeights,
        rank: usize,
        alpha: f32,
        lora_dropout: f32,
        device: Device,
        rng: &mut R,
    ) -> Result<Self> {
        let inner_device = device.inner();
        let prefix = FrozenPrefix::from_onnx(w, &inner_device)?;

        let stage2_lora_blocks = vec![
            LoRAConvNeXtBlock::from_onnx(w, 2, 2, "onnx::Mul_568", 192, rank, alpha, lora_dropout, &inner_device, rng)?,
            LoRAConvNeXtBlock::from_onnx(w, 2, 3, "onnx::Mul_569", 192, rank, alpha, lora_dropout, &inner_device, rng)?,
            LoRAConvNeXtBlock::from_onnx(w, 2, 4, "onnx::Mul_570", 192, rank, alpha, lora_dropout, &inner_device, rng)?,
            LoRAConvNeXtBlock::from_onnx(w, 2, 5, "onnx::Mul_571", 192, rank, alpha, lora_dropout, &inner_device, rng)?,
        ];

        let stage3_down_norm =
            FrozenLayerNorm::from_onnx(w, "backbone.stages.3.downsample.0", LN2D_EPS, &inner_device)?;
        let stage3_down_conv =
            FrozenConv2d::from_onnx(w, "backbone.stages.3.downsample.1", 2, 0, 1, &inner_device)?;
        let stage3_lora_blocks = vec![
            LoRAConvNeXtBlock::from_onnx(w, 3, 0, "onnx::Mul_572", 384, rank, alpha, lora_dropout, &inner_device, rng)?,
            LoRAConvNeXtBlock::from_onnx(w, 3, 1, "onnx::Mul_573", 384, rank, alpha, lora_dropout, &inner_device, rng)?,
        ];

        let up8_16_t = build_bilinear_8_to_16_matrix(&inner_device).transpose();

        let t2_ln = FrozenLayerNorm::from_onnx(w, "t2_proj", HEAD_LN_EPS, &inner_device)?;
        let t3_ln0 = FrozenLayerNorm::from_onnx(w, "t3_proj.0", HEAD_LN_EPS, &inner_device)?;
        let t3_fc = load_lora_linear_from_onnx(
            w,
            "onnx::MatMul_576",
            "t3_proj.1.bias",
            true,
            rank,
            alpha,
            lora_dropout,
            &inner_device,
            rng,
        )?;
        let t3_ln2 = FrozenLayerNorm::from_onnx(w, "t3_proj.2", HEAD_LN_EPS, &inner_device)?;

        let cls_ln0 = FrozenLayerNorm::from_onnx(w, "cls_proj.0", HEAD_LN_EPS, &inner_device)?;
        let cls_fc = load_lora_linear_from_onnx(
            w,
            "cls_proj.1.weight",
            "cls_proj.1.bias",
            false,
            rank,
            alpha,
            lora_dropout,
            &inner_device,
            rng,
        )?;
        let cls_ln2 = FrozenLayerNorm::from_onnx(w, "cls_proj.2", HEAD_LN_EPS, &inner_device)?;

        let sw0 = *require_len(w.get_f32("onnx::Mul_580")?, 1)?.first().unwrap();
        let sw1 = *require_len(w.get_f32("onnx::Mul_581")?, 1)?.first().unwrap();
        let sw2 = *require_len(w.get_f32("onnx::Mul_582")?, 1)?.first().unwrap();

        let (c6, c2) = build_spatial_coords(&inner_device);
        let attn_proj = load_lora_linear_from_onnx(
            w,
            "onnx::MatMul_583",
            "sattn_head.attn_proj.bias",
            true,
            rank,
            alpha,
            lora_dropout,
            &inner_device,
            rng,
        )?;
        let q_proj = load_lora_linear_from_onnx(
            w,
            "onnx::MatMul_590",
            "sattn_head.q_proj.bias",
            true,
            rank,
            alpha,
            lora_dropout,
            &inner_device,
            rng,
        )?;
        let quad_proj = FrozenLinear::from_onnx_transposed(
            w,
            "onnx::MatMul_584",
            "sattn_head.quad_proj.bias",
            &inner_device,
        )?;
        let grid4_proj = FrozenLinear::from_onnx_transposed(
            w,
            "onnx::MatMul_591",
            "sattn_head.grid4_proj.bias",
            &inner_device,
        )?;
        let mlp_ln0 = FrozenLayerNorm::from_onnx(w, "sattn_head.mlp.0", HEAD_LN_EPS, &inner_device)?;
        let mlp_fc1 = load_lora_linear_from_onnx(
            w,
            "sattn_head.mlp.1.weight",
            "sattn_head.mlp.1.bias",
            false,
            rank,
            alpha,
            lora_dropout,
            &inner_device,
            rng,
        )?;

        let cw_t = w.get_f32("sattn_head.mlp.4.weight")?;
        let cls_t = w.get_f32("sattn_head.mlp.4.log_scale")?;
        let cb_t = w.get_f32("onnx::Add_603")?;

        let base_cos_weight = tensor_2d(require_len(cw_t, 50 * 384)?, [50, 384], &inner_device);
        let base_cos_log_scale = tensor_1d(require_len(cls_t, 50)?, &inner_device);
        let base_cos_bias = tensor_1d(require_len(cb_t, 50)?, &inner_device);

        let cos_weight = base_cos_weight.clone().autodiff().require_grad();
        let cos_log_scale = base_cos_log_scale.clone().autodiff().require_grad();
        let cos_bias = base_cos_bias.clone().autodiff().require_grad();

        Ok(Self {
            inner_device,
            prefix,
            stage2_lora_blocks,
            stage3_down_norm,
            stage3_down_conv,
            stage3_lora_blocks,
            up8_16_t,
            t2_ln,
            t3_ln0,
            t3_fc,
            t3_ln2,
            cls_ln0,
            cls_fc,
            cls_ln2,
            stage_weights: [sw0, sw1, sw2],
            c6,
            c2,
            attn_proj,
            q_proj,
            quad_proj,
            grid4_proj,
            mlp_ln0,
            mlp_fc1,
            cos_weight,
            cos_log_scale,
            cos_bias,
            base_cos_weight,
            base_cos_log_scale,
            base_cos_bias,
        })
    }

    pub fn prepare_frames_f32(&self, frames_400_f32: &[Vec<f32>]) -> Tensor<4> {
        let bs = frames_400_f32.len();
        let data = prepare_u45_batch(frames_400_f32, &self.prefix.u45_grid);
        tensor_4d(&data, [bs, 3, 256, 256], &self.inner_device)
    }

    pub fn run_prefix(&self, prepared: Tensor<4>) -> (Tensor<4>, Tensor<3>) {
        self.prefix.forward(prepared)
    }

    fn cosine_forward(
        h: Tensor<2>,
        weight: Tensor<2>,
        log_scale: Tensor<1>,
        bias: Tensor<1>,
    ) -> Tensor<2> {
        let x_norm = (h.clone() * h.clone())
            .sum_dim(1)
            .sqrt()
            .clamp_min(COSINE_NORM_EPS);
        let x_n = h / x_norm;
        let w_norm = (weight.clone() * weight.clone())
            .sum_dim(1)
            .sqrt()
            .clamp_min(COSINE_NORM_EPS);
        let w_n = weight / w_norm;
        let max_log = COSINE_MAX_SCALE.ln();
        let scale = log_scale.clamp(COSINE_MIN_LOG_SCALE, max_log).exp();
        let cos = x_n.matmul(w_n.transpose());
        cos * scale.unsqueeze::<2>() + bias.unsqueeze::<2>()
    }

    /// Frozen base model tail forward (no LoRA, eval mode, no autodiff): `(h_base, logits_base)`.
    pub fn forward_base_tail(&self, f2_mid: Tensor<4>, t1: Tensor<3>) -> (Tensor<2>, Tensor<2>) {
        let (h, logits, _) = self.forward_inner_tail(f2_mid, t1, false);
        (h, logits)
    }

    /// Fine-tuned model tail eval forward (with LoRA, eval mode, no autodiff): `(h_ft, logits_ft)`.
    pub fn forward_eval_tail(&self, f2_mid: Tensor<4>, t1: Tensor<3>) -> (Tensor<2>, Tensor<2>) {
        let (h, logits, _) = self.forward_inner_tail(f2_mid, t1, true);
        (h, logits)
    }

    fn forward_inner_tail(
        &self,
        f2_mid: Tensor<4>,
        t1: Tensor<3>,
        use_lora: bool,
    ) -> (Tensor<2>, Tensor<2>, TailDebug) {
        let [bs, _, _, _] = f2_mid.dims();
        let mut f2 = f2_mid;
        for blk in &self.stage2_lora_blocks {
            f2 = if use_lora {
                blk.forward_eval(f2)
            } else {
                blk.forward_base(f2)
            };
        }
        let mut f3 = self
            .stage3_down_conv
            .forward(self.stage3_down_norm.forward_nchw(f2.clone()));
        for blk in &self.stage3_lora_blocks {
            f3 = if use_lora {
                blk.forward_eval(f3)
            } else {
                blk.forward_base(f3)
            };
        }

        let t2 = self
            .t2_ln
            .forward_3d(f2.clone().permute([0, 2, 3, 1]).reshape([bs, 256, 192]));

        let f3_up = upsample_8_to_16(f3.clone(), self.up8_16_t.clone());
        let t3_in = self
            .t3_ln0
            .forward_3d(f3_up.permute([0, 2, 3, 1]).reshape([bs, 256, 384]));
        let t3_lin = if use_lora {
            self.t3_fc.forward_eval_3d(t3_in)
        } else {
            self.t3_fc.forward_base_3d(t3_in)
        };
        let t3 = self.t3_ln2.forward_3d(t3_lin);

        let patch_toks = t1 * self.stage_weights[0]
            + t2.clone() * self.stage_weights[1]
            + t3.clone() * self.stage_weights[2];

        let cls_pool = avg_pool2d(f3.clone(), AvgPoolOptions::new([8, 8])).reshape([bs, 384]);
        let cls_in = self.cls_ln0.forward_2d(cls_pool);
        let cls_lin = if use_lora {
            self.cls_fc.forward_eval_2d(cls_in)
        } else {
            self.cls_fc.forward_base_2d(cls_in)
        };
        let cls_tok = self.cls_ln2.forward_2d(cls_lin);

        // SpatialAttentionHead (eval)
        let patch_mean = patch_toks.clone().mean_dim(1).reshape([bs, 192]);
        let local_toks = patch_toks.clone() - patch_mean.clone().reshape([bs, 1, 192]);
        let c6_b = self.c6.clone().repeat_dim(0, bs);
        let c2_b = self.c2.clone().repeat_dim(0, bs);
        let attn_in = Tensor::cat(vec![local_toks.clone(), c6_b], 2);
        let attn_logits = if use_lora {
            self.attn_proj.forward_eval_3d(attn_in)
        } else {
            self.attn_proj.forward_base_3d(attn_in)
        };
        let weights = softmax(attn_logits, 1);
        let w_t = weights.swap_dims(1, 2);
        let attended = w_t.clone().matmul(local_toks.clone());
        let centroids = w_t.matmul(c2_b).reshape([bs, 24]);

        let q_feat = if use_lora {
            self.q_proj.forward_eval_3d(attended).reshape([bs, 192])
        } else {
            self.q_proj.forward_base_3d(attended).reshape([bs, 192])
        };

        let quad_grid = self
            .quad_proj
            .forward_3d(local_toks.clone())
            .reshape([bs, 16, 16, 96])
            .permute([0, 3, 1, 2]);
        let quads = avg_pool2d(quad_grid, AvgPoolOptions::new([8, 8])).reshape([bs, 384]);

        let g4_grid = self
            .grid4_proj
            .forward_3d(local_toks)
            .reshape([bs, 16, 16, 32])
            .permute([0, 3, 1, 2]);
        let grid4 = avg_pool2d(g4_grid, AvgPoolOptions::new([4, 4])).reshape([bs, 512]);

        let feat_cat = Tensor::cat(
            vec![cls_tok.clone(), patch_mean, q_feat, quads, grid4, centroids],
            1,
        );
        let mlp_in = self.mlp_ln0.forward_2d(feat_cat.clone());
        let mlp_h = if use_lora {
            self.mlp_fc1.forward_eval_2d(mlp_in)
        } else {
            self.mlp_fc1.forward_base_2d(mlp_in)
        };
        let pre_cosine = gelu(mlp_h);

        let logits = if use_lora {
            Self::cosine_forward(
                pre_cosine.clone(),
                self.cos_weight.clone().inner(),
                self.cos_log_scale.clone().inner(),
                self.cos_bias.clone().inner(),
            )
        } else {
            Self::cosine_forward(
                pre_cosine.clone(),
                self.base_cos_weight.clone(),
                self.base_cos_log_scale.clone(),
                self.base_cos_bias.clone(),
            )
        };

        let dbg = TailDebug {
            stage2_out: f2,
            stage3_out: f3,
            t2,
            t3,
            patch_toks,
            cls_tok,
            feat_cat,
        };
        (pre_cosine, logits, dbg)
    }

    /// Fine-tuned model tail TRAIN forward with Autodiff and train-mode dropouts & style jitters.
    pub fn forward_train_tail<R: Rng>(
        &self,
        f2_mid_inner: Tensor<4>,
        t1_inner: Tensor<3>,
        rng: &mut R,
    ) -> (Tensor<2>, Tensor<2>) {
        let [bs, _, _, _] = f2_mid_inner.dims();
        let mut f2 = f2_mid_inner.autodiff();
        let t1 = t1_inner.autodiff();

        for blk in &self.stage2_lora_blocks {
            f2 = blk.forward_train(f2, rng);
        }
        let mut f3 = self
            .stage3_down_conv
            .forward(self.stage3_down_norm.forward_nchw(f2.clone()));
        for blk in &self.stage3_lora_blocks {
            f3 = blk.forward_train(f3, rng);
        }

        let t2 = self
            .t2_ln
            .forward_3d(f2.permute([0, 2, 3, 1]).reshape([bs, 256, 192]));

        let up_t = self.up8_16_t.clone().autodiff();
        let f3_up = upsample_8_to_16(f3.clone(), up_t);
        let t3_in = self
            .t3_ln0
            .forward_3d(f3_up.permute([0, 2, 3, 1]).reshape([bs, 256, 384]));
        let t3 = self
            .t3_ln2
            .forward_3d(self.t3_fc.forward_3d(t3_in, true, rng));

        let patch_toks = t1 * self.stage_weights[0]
            + t2 * self.stage_weights[1]
            + t3 * self.stage_weights[2];

        let cls_pool = avg_pool2d(f3, AvgPoolOptions::new([8, 8])).reshape([bs, 384]);
        let cls_in_pre = self.cls_ln0.forward_2d(cls_pool);
        let cls_tok = self
            .cls_ln2
            .forward_2d(self.cls_fc.forward_2d(cls_in_pre, true, rng));

        // SpatialAttentionHead (train mode regularizers matching materials.py:594-612)
        let patch_mean = patch_toks.clone().mean_dim(1).reshape([bs, 192]);
        let mut local_toks = patch_toks - patch_mean.clone().reshape([bs, 1, 192]);

        let mut cls_in = dropout_2d(cls_tok, 0.35, true, rng);
        let mut mean_in = dropout_2d(patch_mean, 0.35, true, rng);
        let s_jit_data: Vec<f32> = sample_normal_vec(bs * 192, rng)
            .into_iter()
            .map(|v| 1.0 + 0.15 * v)
            .collect();
        let b_jit_data: Vec<f32> = sample_normal_vec(bs * 192, rng)
            .into_iter()
            .map(|v| 0.15 * v)
            .collect();
        let s_jit = tensor_2d(&s_jit_data, [bs, 192], &self.inner_device).autodiff();
        let b_jit = tensor_2d(&b_jit_data, [bs, 192], &self.inner_device).autodiff();
        cls_in = cls_in * s_jit.clone() + b_jit.clone();
        mean_in = mean_in * s_jit + b_jit;

        let l_jit_data: Vec<f32> = sample_normal_vec(bs * 192, rng)
            .into_iter()
            .map(|v| 1.0 + 0.06 * v)
            .collect();
        let l_jit = Tensor::<3>::from_data(
            TensorData::new(l_jit_data, [bs, 1, 192]),
            &self.inner_device,
        )
        .autodiff();
        local_toks = local_toks * l_jit;

        let c6_b = self.c6.clone().repeat_dim(0, bs).autodiff();
        let c2_b = self.c2.clone().repeat_dim(0, bs).autodiff();
        let attn_in = Tensor::cat(vec![local_toks.clone(), c6_b], 2);
        let weights = softmax(self.attn_proj.forward_3d(attn_in, true, rng), 1);
        let w_t = weights.swap_dims(1, 2);
        let attended = w_t.clone().matmul(local_toks.clone());
        let centroids = w_t.matmul(c2_b).reshape([bs, 24]);

        let q_feat = self.q_proj.forward_3d(attended, true, rng).reshape([bs, 192]);

        let quad_grid = self
            .quad_proj
            .forward_3d(local_toks.clone())
            .reshape([bs, 16, 16, 96])
            .permute([0, 3, 1, 2]);
        let quads = avg_pool2d(quad_grid, AvgPoolOptions::new([8, 8])).reshape([bs, 384]);

        let g4_grid = self
            .grid4_proj
            .forward_3d(local_toks)
            .reshape([bs, 16, 16, 32])
            .permute([0, 3, 1, 2]);
        let grid4 = avg_pool2d(g4_grid, AvgPoolOptions::new([4, 4])).reshape([bs, 512]);

        let feat_cat = Tensor::cat(
            vec![cls_in, mean_in, q_feat, quads, grid4, centroids],
            1,
        );
        let mlp_in = self.mlp_ln0.forward_2d(feat_cat);
        let mlp_h = gelu(self.mlp_fc1.forward_2d(mlp_in, true, rng));
        let pre_cosine = dropout_2d(mlp_h, 0.15, true, rng);
        let logits = Self::cosine_forward(
            pre_cosine.clone(),
            self.cos_weight.clone(),
            self.cos_log_scale.clone(),
            self.cos_bias.clone(),
        );
        (pre_cosine, logits)
    }

    pub fn forward_eval_full_debug(&self, prepared: Tensor<4>) -> FullDebugOutputs {
        let (stem_out, stage0_out, stage1_out, f2_mid, t1) =
            self.prefix.forward_with_debug(prepared);
        let (pre_cosine, logits, tail) = self.forward_inner_tail(f2_mid, t1.clone(), true);
        let blendshapes = sigmoid(logits.clone());
        FullDebugOutputs {
            stem_out,
            stage0_out,
            stage1_out,
            stage2_out: tail.stage2_out,
            stage3_out: tail.stage3_out,
            t1,
            t2: tail.t2,
            t3: tail.t3,
            patch_toks: tail.patch_toks,
            cls_tok: tail.cls_tok,
            feat_cat: tail.feat_cat,
            pre_cosine,
            logits,
            blendshapes,
        }
    }

    /// 0..24 = backbone LoRA, 24..34 = head LoRA.
    pub fn lora_params_2d(&self) -> Vec<&Tensor<2>> {
        let mut out = Vec::with_capacity(34);
        for blk in &self.stage2_lora_blocks {
            out.push(&blk.fc1.lora_a);
            out.push(&blk.fc1.lora_b);
            out.push(&blk.fc2.lora_a);
            out.push(&blk.fc2.lora_b);
        }
        for blk in &self.stage3_lora_blocks {
            out.push(&blk.fc1.lora_a);
            out.push(&blk.fc1.lora_b);
            out.push(&blk.fc2.lora_a);
            out.push(&blk.fc2.lora_b);
        }
        for lin in [&self.t3_fc, &self.cls_fc, &self.attn_proj, &self.q_proj, &self.mlp_fc1] {
            out.push(&lin.lora_a);
            out.push(&lin.lora_b);
        }
        out
    }

    pub fn lora_params_2d_mut(&mut self) -> Vec<&mut Tensor<2>> {
        let mut out = Vec::with_capacity(34);
        for blk in &mut self.stage2_lora_blocks {
            out.push(&mut blk.fc1.lora_a);
            out.push(&mut blk.fc1.lora_b);
            out.push(&mut blk.fc2.lora_a);
            out.push(&mut blk.fc2.lora_b);
        }
        for blk in &mut self.stage3_lora_blocks {
            out.push(&mut blk.fc1.lora_a);
            out.push(&mut blk.fc1.lora_b);
            out.push(&mut blk.fc2.lora_a);
            out.push(&mut blk.fc2.lora_b);
        }
        out.push(&mut self.t3_fc.lora_a);
        out.push(&mut self.t3_fc.lora_b);
        out.push(&mut self.cls_fc.lora_a);
        out.push(&mut self.cls_fc.lora_b);
        out.push(&mut self.attn_proj.lora_a);
        out.push(&mut self.attn_proj.lora_b);
        out.push(&mut self.q_proj.lora_a);
        out.push(&mut self.q_proj.lora_b);
        out.push(&mut self.mlp_fc1.lora_a);
        out.push(&mut self.mlp_fc1.lora_b);
        out
    }

    pub fn count_trainable_params(&self) -> usize {
        let mut total = 0usize;
        for p in self.lora_params_2d() {
            let [r, c] = p.dims();
            total += r * c;
        }
        total += 50 * 384 + 50 + 50;
        total
    }

    pub fn capture_prior(&self) -> PriorTensors {
        let lora_2d = self
            .lora_params_2d()
            .into_iter()
            .map(|p| p.clone().inner())
            .collect();
        PriorTensors {
            lora_2d,
            cos_weight: self.cos_weight.clone().inner(),
            cos_log_scale: self.cos_log_scale.clone().inner(),
            cos_bias: self.cos_bias.clone().inner(),
        }
    }

    pub fn param_anchor_loss(&self, prior: &PriorTensors) -> Tensor<1> {
        let lora_ps = self.lora_params_2d();
        let n_params = (lora_ps.len() + 3) as f32;
        let mut acc = Tensor::<1>::zeros([1], &self.inner_device).autodiff();
        for (p, p0) in lora_ps.iter().zip(prior.lora_2d.iter()) {
            let diff = (*p).clone() - p0.clone().autodiff();
            acc = acc + (diff.clone() * diff).mean();
        }
        let dw = self.cos_weight.clone() - prior.cos_weight.clone().autodiff();
        acc = acc + (dw.clone() * dw).mean();
        let ds = self.cos_log_scale.clone() - prior.cos_log_scale.clone().autodiff();
        acc = acc + (ds.clone() * ds).mean();
        let db = self.cos_bias.clone() - prior.cos_bias.clone().autodiff();
        acc = acc + (db.clone() * db).mean();
        acc / n_params
    }

    pub fn snapshot_trainable(&self) -> TrainableSnapshot {
        let lora_2d = self
            .lora_params_2d()
            .into_iter()
            .map(|p| to_vec_f32(&p.clone().inner()))
            .collect();
        TrainableSnapshot {
            lora_2d,
            cos_weight: to_vec_f32(&self.cos_weight.clone().inner()),
            cos_log_scale: to_vec_f32(&self.cos_log_scale.clone().inner()),
            cos_bias: to_vec_f32(&self.cos_bias.clone().inner()),
        }
    }

    pub fn restore_trainable(&mut self, snap: &TrainableSnapshot) {
        let dev = self.inner_device.clone();
        for (slot, data) in self.lora_params_2d_mut().into_iter().zip(snap.lora_2d.iter()) {
            let shape = slot.dims();
            *slot = tensor_2d(data, shape, &dev).autodiff().require_grad();
        }
        self.cos_weight = tensor_2d(&snap.cos_weight, [50, 384], &dev)
            .autodiff()
            .require_grad();
        self.cos_log_scale = tensor_1d(&snap.cos_log_scale, &dev)
            .autodiff()
            .require_grad();
        self.cos_bias = tensor_1d(&snap.cos_bias, &dev).autodiff().require_grad();
    }

    /// Build the exact 21-initializer ONNX patch map + sidecar `(w_unit[50*384], scale[50], bias[50])`.
    /// Extract only the cosine head sidecar arrays without merging LoRA patches (used on `kept_epoch0`).
    pub fn extract_cosine_sidecar(&self) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
        let cos_w = to_vec_f32(&self.cos_weight.clone().inner());
        let cos_ls = to_vec_f32(&self.cos_log_scale.clone().inner());
        let cos_b = to_vec_f32(&self.cos_bias.clone().inner());
        let mut w_unit = Vec::with_capacity(50 * 384);
        for row in cos_w.chunks_exact(384) {
            let norm_sq: f64 = row.iter().map(|&v| (v as f64) * (v as f64)).sum();
            let norm = (norm_sq.sqrt() as f32).max(COSINE_NORM_EPS);
            let inv = 1.0 / norm;
            for &v in row {
                w_unit.push(v * inv);
            }
        }
        let max_log = COSINE_MAX_SCALE.ln();
        let scale: Vec<f32> = cos_ls
            .iter()
            .map(|&ls| ls.clamp(COSINE_MIN_LOG_SCALE, max_log).exp())
            .collect();
        (w_unit, scale, cos_b)
    }

    pub fn build_onnx_patches_and_sidecar(
        &self,
    ) -> (HashMap<String, Vec<f32>>, Vec<f32>, Vec<f32>, Vec<f32>) {
        let mut patches = HashMap::with_capacity(21);

        for blk in &self.stage2_lora_blocks {
            patches.insert(blk.fc1.onnx_weight_name.clone(), blk.fc1.merged_weight_for_onnx());
            patches.insert(blk.fc2.onnx_weight_name.clone(), blk.fc2.merged_weight_for_onnx());
        }
        for blk in &self.stage3_lora_blocks {
            patches.insert(blk.fc1.onnx_weight_name.clone(), blk.fc1.merged_weight_for_onnx());
            patches.insert(blk.fc2.onnx_weight_name.clone(), blk.fc2.merged_weight_for_onnx());
        }
        for lin in [&self.t3_fc, &self.cls_fc, &self.attn_proj, &self.q_proj, &self.mlp_fc1] {
            patches.insert(lin.onnx_weight_name.clone(), lin.merged_weight_for_onnx());
        }

        let cos_w = to_vec_f32(&self.cos_weight.clone().inner());
        let cos_ls = to_vec_f32(&self.cos_log_scale.clone().inner());
        let cos_b = to_vec_f32(&self.cos_bias.clone().inner());

        let mut clip_598 = Vec::with_capacity(50);
        let mut w_unit = Vec::with_capacity(50 * 384);
        for row in cos_w.chunks_exact(384) {
            let norm_sq: f64 = row.iter().map(|&v| (v as f64) * (v as f64)).sum();
            let norm = (norm_sq.sqrt() as f32).max(COSINE_NORM_EPS);
            clip_598.push(norm);
            let inv = 1.0 / norm;
            for &v in row {
                w_unit.push(v * inv);
            }
        }
        let max_log = COSINE_MAX_SCALE.ln();
        let scale: Vec<f32> = cos_ls
            .iter()
            .map(|&ls| ls.clamp(COSINE_MIN_LOG_SCALE, max_log).exp())
            .collect();

        patches.insert("sattn_head.mlp.4.weight".to_string(), cos_w);
        patches.insert("onnx::Clip_598".to_string(), clip_598);
        patches.insert("sattn_head.mlp.4.log_scale".to_string(), cos_ls);
        patches.insert("onnx::Add_603".to_string(), cos_b.clone());

        debug_assert_eq!(patches.len(), 21);
        (patches, w_unit, scale, cos_b)
    }
}

struct TailDebug {
    stage2_out: Tensor<4>,
    stage3_out: Tensor<4>,
    t2: Tensor<3>,
    t3: Tensor<3>,
    patch_toks: Tensor<3>,
    cls_tok: Tensor<2>,
    feat_cat: Tensor<2>,
}

pub struct FullDebugOutputs {
    pub stem_out: Tensor<4>,
    pub stage0_out: Tensor<4>,
    pub stage1_out: Tensor<4>,
    pub stage2_out: Tensor<4>,
    pub stage3_out: Tensor<4>,
    pub t1: Tensor<3>,
    pub t2: Tensor<3>,
    pub t3: Tensor<3>,
    pub patch_toks: Tensor<3>,
    pub cls_tok: Tensor<2>,
    pub feat_cat: Tensor<2>,
    pub pre_cosine: Tensor<2>,
    pub logits: Tensor<2>,
    pub blendshapes: Tensor<2>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::onnx_io::read_onnx_weights;
    use crate::supervision::load_grayscale_400;
    use rand::SeedableRng;
    use rand::rngs::StdRng;
    use std::fs;
    use std::path::PathBuf;

    fn read_golden_tensor(meta: &serde_json::Value, bin: &[u8], name: &str) -> Vec<f32> {
        let entry = &meta["tensors"][name];
        let offset = entry["offset_bytes"].as_u64().unwrap() as usize;
        let nbytes = entry["nbytes"].as_u64().unwrap() as usize;
        let slice = &bin[offset..offset + nbytes];
        slice
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect()
    }

    fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
        assert_eq!(a.len(), b.len(), "length mismatch {} vs {}", a.len(), b.len());
        let mut m = 0.0f32;
        for (&x, &y) in a.iter().zip(b.iter()) {
            if !x.is_finite() || !y.is_finite() {
                return f32::INFINITY;
            }
            let d = (x - y).abs();
            if d > m {
                m = d;
            }
        }
        m
    }

    fn run_golden_parity(device: Device, label: &str) {
        let Ok(fixtures_str) = std::env::var("PICOET_LORA_TEST_FIXTURES") else {
            return;
        };
        let Ok(base_onnx_str) = std::env::var("PICOET_LORA_TEST_ONNX") else {
            return;
        };
        let fixtures = PathBuf::from(fixtures_str);
        let base_onnx = PathBuf::from(base_onnx_str);
        if !fixtures.join("golden_forward.json").is_file() || !base_onnx.is_file() {
            return;
        }
        let meta: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(fixtures.join("golden_forward.json")).unwrap())
                .unwrap();
        let bin = fs::read(fixtures.join("golden_tensors.bin")).unwrap();

        let weights = read_onnx_weights(&base_onnx).unwrap();
        let mut rng = StdRng::seed_from_u64(42);
        let model = ConvNeXtLoRAModel::from_onnx(&weights, 16, 32.0, 0.05, device, &mut rng)
            .unwrap();

        let img0 = load_grayscale_400(&fixtures.join("sample0_rest.png")).unwrap();
        let img1 = load_grayscale_400(&fixtures.join("sample1_tongue_down.png")).unwrap();
        let f0: Vec<f32> = img0.iter().map(|&p| (p as f32) / 255.0).collect();
        let f1: Vec<f32> = img1.iter().map(|&p| (p as f32) / 255.0).collect();

        let prepared = model.prepare_frames_f32(&[f0, f1]);
        let prep_diff = max_abs_diff(&to_vec_f32(&prepared), &read_golden_tensor(&meta, &bin, "prepared_input"));
        println!("[{label}] prepared_input max_diff = {prep_diff:.3e}");
        assert!(prep_diff < 1e-4, "[{label}] prepared_input diff {prep_diff}");

        let dbg = model.forward_eval_full_debug(prepared);
        let uses_fast_erf = label == "WGPU" || label == "CPU-NDARRAY";
        let checks: [(&str, Vec<f32>, f32); 13] = [
            ("stem_out", to_vec_f32(&dbg.stem_out), 1e-4),
            ("stage0_out", to_vec_f32(&dbg.stage0_out), 1e-4),
            ("stage1_out", to_vec_f32(&dbg.stage1_out), 1e-3),
            ("stage2_out", to_vec_f32(&dbg.stage2_out), 1e-2),
            ("stage3_out", to_vec_f32(&dbg.stage3_out), 5e-4),
            ("t1", to_vec_f32(&dbg.t1), 1e-4),
            ("t2", to_vec_f32(&dbg.t2), if uses_fast_erf { 2.5e-4 } else { 1e-4 }),
            ("t3", to_vec_f32(&dbg.t3), if uses_fast_erf { 2.5e-4 } else { 1e-4 }),
            ("patch_toks", to_vec_f32(&dbg.patch_toks), 1e-4),
            ("cls_tok", to_vec_f32(&dbg.cls_tok), 1e-4),
            ("pre_cosine", to_vec_f32(&dbg.pre_cosine), if uses_fast_erf { 2.5e-4 } else { 1e-4 }),
            ("logits", to_vec_f32(&dbg.logits), 1e-4),
            ("blendshapes", to_vec_f32(&dbg.blendshapes), 1e-4),
        ];
        let mut failed = Vec::new();
        for (name, got, tol) in checks {
            let expected = read_golden_tensor(&meta, &bin, name);
            let diff = max_abs_diff(&got, &expected);
            println!("[{label}] {name:14} max_diff = {diff:.3e} (tol {tol:.1e})");
            if diff >= tol {
                failed.push(format!("{name}: {diff:.3e} >= {tol:.1e}"));
            }
        }
        assert!(failed.is_empty(), "[{label}] parity failures: {:?}", failed);

        let ort_b = read_golden_tensor(&meta, &bin, "ort_blendshapes");
        let ort_h = read_golden_tensor(&meta, &bin, "ort_pre_cosine");
        let b_diff = max_abs_diff(&to_vec_f32(&dbg.blendshapes), &ort_b);
        let h_diff = max_abs_diff(&to_vec_f32(&dbg.pre_cosine), &ort_h);
        println!("[{label}] vs ORT: pre_cosine={h_diff:.3e}, blendshapes={b_diff:.3e}");
        assert!(b_diff < 1e-4, "[{label}] ORT blendshapes diff {b_diff:.3e}");
        assert!(
            h_diff < if uses_fast_erf { 2.5e-4 } else { 1e-4 },
            "[{label}] ORT pre_cosine diff {h_diff:.3e}"
        );

        // Smoke-test Autodiff backward through stage2/stage3 depthwise convs + LoRA + cosine head!
        let (f2_mid, t1) = model.run_prefix(model.prepare_frames_f32(&[
            img0.iter().map(|&p| (p as f32) / 255.0).collect(),
        ]));
        let (h_tr, logits_tr) = model.forward_train_tail(f2_mid, t1, &mut rng);
        let dummy_loss = (logits_tr.clone() * logits_tr).mean() + (h_tr.clone() * h_tr).mean() * 0.01;
        let grads = dummy_loss.backward();
        assert!(model.cos_weight.grad(&grads).is_some(), "[{label}] missing cos_weight grad");
        assert!(
            model.stage2_lora_blocks[0].fc1.lora_b.grad(&grads).is_some(),
            "[{label}] missing stage2.blocks.2.fc1.lora_b grad"
        );
        assert!(
            model.stage3_lora_blocks[0].fc2.lora_b.grad(&grads).is_some(),
            "[{label}] missing stage3.blocks.0.fc2.lora_b grad"
        );
    }

    #[test]
    fn test_golden_forward_and_backward_flex() {
        run_golden_parity(Device::flex(), "CPU-FLEX");
    }

    #[test]
    fn test_golden_forward_and_backward_wgpu() {
        if std::env::var("PICOET_LORA_TEST_WGPU").is_err() {
            return;
        }
        run_golden_parity(Device::wgpu(Default::default()), "WGPU");
    }
}
