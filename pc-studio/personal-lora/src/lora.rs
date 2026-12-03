use burn::tensor::{Device, Tensor, TensorData};
use rand::Rng;

/// Helper to create a 1D tensor on `device` from an f32 slice.
pub fn tensor_1d(data: &[f32], device: &Device) -> Tensor<1> {
    Tensor::from_data(TensorData::new(data.to_vec(), [data.len()]), device)
}

/// Helper to create a 2D tensor on `device` from an f32 slice.
pub fn tensor_2d(data: &[f32], shape: [usize; 2], device: &Device) -> Tensor<2> {
    debug_assert_eq!(data.len(), shape[0] * shape[1]);
    Tensor::from_data(TensorData::new(data.to_vec(), shape), device)
}

/// Helper to create a 4D tensor on `device` from an f32 slice.
pub fn tensor_4d(data: &[f32], shape: [usize; 4], device: &Device) -> Tensor<4> {
    debug_assert_eq!(data.len(), shape[0] * shape[1] * shape[2] * shape[3]);
    Tensor::from_data(TensorData::new(data.to_vec(), shape), device)
}

/// Extract f32 Vec from any Burn tensor.
pub fn to_vec_f32<const D: usize>(t: &Tensor<D>) -> Vec<f32> {
    t.to_data().try_to_vec::<f32>().expect("tensor f32 data")
}

/// Standard inverted elementwise dropout for 2D tensors.
pub fn dropout_2d<R: Rng>(x: Tensor<2>, prob: f32, training: bool, rng: &mut R) -> Tensor<2> {
    if !training || prob <= 0.0 {
        return x;
    }
    let [n, d] = x.dims();
    let keep = 1.0 - prob;
    let inv_keep = 1.0 / keep;
    let mut mask = Vec::with_capacity(n * d);
    for _ in 0..(n * d) {
        mask.push(if rng.random::<f32>() < keep { inv_keep } else { 0.0 });
    }
    let dev = x.device();
    let mut m = Tensor::<2>::from_data(TensorData::new(mask, [n, d]), &dev.inner());
    if x.is_autodiff() {
        m = m.autodiff();
    }
    x * m
}

/// Channel-wise Dropout2d (`nn.Dropout2d`) for NCHW `[B, C, H, W]` tensors.
pub fn dropout_channel_4d<R: Rng>(
    x: Tensor<4>,
    prob: f32,
    training: bool,
    rng: &mut R,
) -> Tensor<4> {
    if !training || prob <= 0.0 {
        return x;
    }
    let [b, c, _, _] = x.dims();
    let keep = 1.0 - prob;
    let inv_keep = 1.0 / keep;
    let mut mask = Vec::with_capacity(b * c);
    for _ in 0..(b * c) {
        mask.push(if rng.random::<f32>() < keep { inv_keep } else { 0.0 });
    }
    let dev = x.device();
    let mut m = Tensor::<4>::from_data(TensorData::new(mask, [b, c, 1, 1]), &dev.inner());
    if x.is_autodiff() {
        m = m.autodiff();
    }
    x * m
}

/// Kaiming uniform initialization matching `torch.nn.init.kaiming_uniform_(w, a=math.sqrt(5))`:
/// U(-1/sqrt(fan_in), +1/sqrt(fan_in)).
fn kaiming_uniform_a_sqrt5<R: Rng>(out_dim: usize, in_dim: usize, rng: &mut R) -> Vec<f32> {
    let bound = 1.0 / (in_dim as f32).sqrt();
    let mut vals = Vec::with_capacity(out_dim * in_dim);
    for _ in 0..(out_dim * in_dim) {
        vals.push((rng.random::<f32>() * 2.0 - 1.0) * bound);
    }
    vals
}

/// Zero-initialized low-rank adapter around Linear (`[out_features, in_features]`),
/// losslessly mergeable back to base weights.
#[derive(Clone)]
pub struct LoRALinear {
    pub onnx_weight_name: String,
    pub onnx_weight_transposed: bool,
    pub in_features: usize,
    pub out_features: usize,
    pub rank: usize,
    pub scale: f32,
    pub dropout: f32,
    /// Frozen base weight stored transposed `[in_features, out_features]` on inner (non-AD) device.
    pub base_w_t: Tensor<2>,
    pub base_bias: Option<Tensor<1>>,
    /// Trainable LoRA A `[rank, in_features]` (autodiff + require_grad).
    pub lora_a: Tensor<2>,
    /// Trainable LoRA B `[out_features, rank]` (autodiff + require_grad).
    pub lora_b: Tensor<2>,
}

impl LoRALinear {
    /// Construct from row-major `[out_features, in_features]` weight and optional `[out_features]` bias.
    pub fn new<R: Rng>(
        onnx_weight_name: String,
        onnx_weight_transposed: bool,
        weight_out_in: &[f32],
        bias: Option<&[f32]>,
        out_features: usize,
        in_features: usize,
        rank: usize,
        alpha: f32,
        dropout: f32,
        inner_device: &Device,
        rng: &mut R,
    ) -> Self {
        let base_w = tensor_2d(weight_out_in, [out_features, in_features], inner_device);
        let base_w_t = base_w.transpose();
        let base_bias = bias.map(|b| tensor_1d(b, inner_device));

        let a_init = kaiming_uniform_a_sqrt5(rank, in_features, rng);
        let b_init = vec![0.0f32; out_features * rank];
        let lora_a = tensor_2d(&a_init, [rank, in_features], inner_device)
            .autodiff()
            .require_grad();
        let lora_b = tensor_2d(&b_init, [out_features, rank], inner_device)
            .autodiff()
            .require_grad();

        Self {
            onnx_weight_name,
            onnx_weight_transposed,
            in_features,
            out_features,
            rank,
            scale: alpha / (rank as f32),
            dropout,
            base_w_t,
            base_bias,
            lora_a,
            lora_b,
        }
    }

    /// Frozen base-only forward on inner device (no autodiff, no LoRA).
    pub fn forward_base_2d(&self, x: Tensor<2>) -> Tensor<2> {
        let mut out = x.matmul(self.base_w_t.clone());
        if let Some(ref b) = self.base_bias {
            out = out + b.clone().unsqueeze::<2>();
        }
        out
    }

    pub fn forward_base_3d(&self, x: Tensor<3>) -> Tensor<3> {
        let [bs, n, d] = x.dims();
        let out = self.forward_base_2d(x.reshape([bs * n, d]));
        out.reshape([bs, n, self.out_features])
    }

    /// Fine-tuned forward with LoRA adapter on autodiff device (2D: `[B, in] -> [B, out]`).
    pub fn forward_2d<R: Rng>(&self, x: Tensor<2>, training: bool, rng: &mut R) -> Tensor<2> {
        let mut out = x.clone().matmul(self.base_w_t.clone().autodiff());
        if let Some(ref b) = self.base_bias {
            out = out + b.clone().autodiff().unsqueeze::<2>();
        }
        let xd = dropout_2d(x, self.dropout, training, rng);
        let h = xd.matmul(self.lora_a.clone().transpose());
        let delta = h.matmul(self.lora_b.clone().transpose()) * self.scale;
        out + delta
    }

    /// Fine-tuned forward with LoRA adapter on autodiff device (3D: `[B, N, in] -> [B, N, out]`).
    pub fn forward_3d<R: Rng>(&self, x: Tensor<3>, training: bool, rng: &mut R) -> Tensor<3> {
        let [bs, n, d] = x.dims();
        let out = self.forward_2d(x.reshape([bs * n, d]), training, rng);
        out.reshape([bs, n, self.out_features])
    }

    /// Eval forward on inner device (with current LoRA weights, zero autodiff overhead).
    pub fn forward_eval_2d(&self, x: Tensor<2>) -> Tensor<2> {
        let mut out = x.clone().matmul(self.base_w_t.clone());
        if let Some(ref b) = self.base_bias {
            out = out + b.clone().unsqueeze::<2>();
        }
        let h = x.matmul(self.lora_a.clone().inner().transpose());
        let delta = h.matmul(self.lora_b.clone().inner().transpose()) * self.scale;
        out + delta
    }

    pub fn forward_eval_3d(&self, x: Tensor<3>) -> Tensor<3> {
        let [bs, n, d] = x.dims();
        let out = self.forward_eval_2d(x.reshape([bs * n, d]));
        out.reshape([bs, n, self.out_features])
    }

    /// Compute losslessly merged weight `[out_features, in_features]` (or `[in_features, out_features]` if `onnx_weight_transposed`).
    pub fn merged_weight_for_onnx(&self) -> Vec<f32> {
        let merged = self.merged_weight_out_in();
        if self.onnx_weight_transposed {
            to_vec_f32(&merged.transpose())
        } else {
            to_vec_f32(&merged)
        }
    }

    /// Compute losslessly merged weight always in `[out_features, in_features]` layout on inner device.
    pub fn merged_weight_out_in(&self) -> Tensor<2> {
        let base_w = self.base_w_t.clone().transpose();
        let delta_w = self
            .lora_b
            .clone()
            .inner()
            .matmul(self.lora_a.clone().inner())
            * self.scale;
        base_w + delta_w
    }
}

/// Zero-initialized low-rank adapter around 1x1 Conv2d (`[C_out, C_in, 1, 1]`),
/// losslessly mergeable back to base Conv2d weights.
#[derive(Clone)]
pub struct LoRAConv1x1 {
    pub onnx_weight_name: String,
    pub in_channels: usize,
    pub out_channels: usize,
    pub rank: usize,
    pub scale: f32,
    pub dropout: f32,
    /// Frozen base weight stored transposed `[C_in, C_out]` on inner device.
    pub base_w_t: Tensor<2>,
    pub base_bias: Option<Tensor<1>>,
    /// Trainable LoRA A `[rank, C_in]` (autodiff + require_grad).
    pub lora_a: Tensor<2>,
    /// Trainable LoRA B `[C_out, rank]` (autodiff + require_grad).
    pub lora_b: Tensor<2>,
}

impl LoRAConv1x1 {
    /// Construct from `[C_out, C_in, 1, 1]` (or `[C_out, C_in]`) row-major weight and optional `[C_out]` bias.
    pub fn new<R: Rng>(
        onnx_weight_name: String,
        weight_out_in: &[f32],
        bias: Option<&[f32]>,
        out_channels: usize,
        in_channels: usize,
        rank: usize,
        alpha: f32,
        dropout: f32,
        inner_device: &Device,
        rng: &mut R,
    ) -> Self {
        let base_w = tensor_2d(weight_out_in, [out_channels, in_channels], inner_device);
        let base_w_t = base_w.transpose();
        let base_bias = bias.map(|b| tensor_1d(b, inner_device));

        let a_init = kaiming_uniform_a_sqrt5(rank, in_channels, rng);
        let b_init = vec![0.0f32; out_channels * rank];
        let lora_a = tensor_2d(&a_init, [rank, in_channels], inner_device)
            .autodiff()
            .require_grad();
        let lora_b = tensor_2d(&b_init, [out_channels, rank], inner_device)
            .autodiff()
            .require_grad();

        Self {
            onnx_weight_name,
            in_channels,
            out_channels,
            rank,
            scale: alpha / (rank as f32),
            dropout,
            base_w_t,
            base_bias,
            lora_a,
            lora_b,
        }
    }

    /// Base-only 1x1 conv on NCHW `[B, C_in, H, W] -> [B, C_out, H, W]` on inner device.
    pub fn forward_base_nchw(&self, x: Tensor<4>) -> Tensor<4> {
        let [bs, c_in, h, w] = x.dims();
        let x2d = x.reshape([bs, c_in, h * w]).swap_dims(1, 2).reshape([bs * h * w, c_in]);
        let mut y2d = x2d.matmul(self.base_w_t.clone());
        if let Some(ref b) = self.base_bias {
            y2d = y2d + b.clone().unsqueeze::<2>();
        }
        y2d.reshape([bs, h * w, self.out_channels])
            .swap_dims(1, 2)
            .reshape([bs, self.out_channels, h, w])
    }

    /// Fine-tuned 1x1 conv with channel-wise Dropout2d + LoRA on NCHW `[B, C_in, H, W]` (autodiff).
    pub fn forward_nchw<R: Rng>(&self, x: Tensor<4>, training: bool, rng: &mut R) -> Tensor<4> {
        let [bs, c_in, h, w] = x.dims();
        let x_drop = dropout_channel_4d(x.clone(), self.dropout, training, rng);

        let x2d = x.reshape([bs, c_in, h * w]).swap_dims(1, 2).reshape([bs * h * w, c_in]);
        let xd2d = x_drop
            .reshape([bs, c_in, h * w])
            .swap_dims(1, 2)
            .reshape([bs * h * w, c_in]);

        let mut out = x2d.matmul(self.base_w_t.clone().autodiff());
        if let Some(ref b) = self.base_bias {
            out = out + b.clone().autodiff().unsqueeze::<2>();
        }
        let mid = xd2d.matmul(self.lora_a.clone().transpose());
        let delta = mid.matmul(self.lora_b.clone().transpose()) * self.scale;
        (out + delta)
            .reshape([bs, h * w, self.out_channels])
            .swap_dims(1, 2)
            .reshape([bs, self.out_channels, h, w])
    }

    /// Eval 1x1 conv on inner device (no autodiff).
    pub fn forward_eval_nchw(&self, x: Tensor<4>) -> Tensor<4> {
        let [bs, c_in, h, w] = x.dims();
        let x2d = x.reshape([bs, c_in, h * w]).swap_dims(1, 2).reshape([bs * h * w, c_in]);
        let mut out = x2d.clone().matmul(self.base_w_t.clone());
        if let Some(ref b) = self.base_bias {
            out = out + b.clone().unsqueeze::<2>();
        }
        let mid = x2d.matmul(self.lora_a.clone().inner().transpose());
        let delta = mid.matmul(self.lora_b.clone().inner().transpose()) * self.scale;
        (out + delta)
            .reshape([bs, h * w, self.out_channels])
            .swap_dims(1, 2)
            .reshape([bs, self.out_channels, h, w])
    }

    /// Losslessly merged `[C_out, C_in, 1, 1]` flat f32 buffer for ONNX patching.
    pub fn merged_weight_for_onnx(&self) -> Vec<f32> {
        let base_w = self.base_w_t.clone().transpose();
        let delta_w = self
            .lora_b
            .clone()
            .inner()
            .matmul(self.lora_a.clone().inner())
            * self.scale;
        to_vec_f32(&(base_w + delta_w))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    fn assert_lora_linear_merge_parity(device: &Device) {
        let mut rng = StdRng::seed_from_u64(123);
        let in_f = 64;
        let out_f = 48;
        let w: Vec<f32> = (0..out_f * in_f).map(|_| rng.random::<f32>() - 0.5).collect();
        let b: Vec<f32> = (0..out_f).map(|_| rng.random::<f32>() - 0.5).collect();
        let mut lora = LoRALinear::new(
            "test_w".to_string(),
            false,
            &w,
            Some(&b),
            out_f,
            in_f,
            8,
            16.0,
            0.05,
            device,
            &mut rng,
        );
        let b_vals: Vec<f32> = (0..out_f * 8).map(|_| (rng.random::<f32>() - 0.5) * 0.2).collect();
        lora.lora_b = tensor_2d(&b_vals, [out_f, 8], device).autodiff().require_grad();

        let x_vals: Vec<f32> = (0..4 * in_f).map(|_| rng.random::<f32>() - 0.5).collect();
        let x_inner = tensor_2d(&x_vals, [4, in_f], device);
        let x_ad = x_inner.clone().autodiff();

        let y_lora = to_vec_f32(&lora.forward_2d(x_ad, false, &mut rng).inner());
        let y_eval = to_vec_f32(&lora.forward_eval_2d(x_inner.clone()));

        let merged_w = lora.merged_weight_out_in();
        let y_merged = to_vec_f32(
            &(x_inner.matmul(merged_w.transpose())
                + lora.base_bias.clone().unwrap().unsqueeze::<2>()),
        );

        let checked_max_diff = |xs: &[f32], ys: &[f32]| -> f32 {
            let mut m = 0.0f32;
            for (&a, &b) in xs.iter().zip(ys.iter()) {
                if !a.is_finite() || !b.is_finite() {
                    return f32::INFINITY;
                }
                let d = (a - b).abs();
                if d > m {
                    m = d;
                }
            }
            m
        };
        let max_diff_1 = checked_max_diff(&y_lora, &y_merged);
        let max_diff_2 = checked_max_diff(&y_eval, &y_merged);
        assert!(max_diff_1 < 1e-6, "LoRALinear merge parity diff too high: {}", max_diff_1);
        assert!(max_diff_2 < 1e-6, "LoRALinear eval merge parity diff too high: {}", max_diff_2);
    }

    fn assert_lora_conv1x1_merge_parity(device: &Device) {
        let mut rng = StdRng::seed_from_u64(456);
        let c_in = 32;
        let c_out = 64;
        let w: Vec<f32> = (0..c_out * c_in).map(|_| rng.random::<f32>() - 0.5).collect();
        let b: Vec<f32> = (0..c_out).map(|_| rng.random::<f32>() - 0.5).collect();
        let mut lora = LoRAConv1x1::new(
            "test_conv".to_string(),
            &w,
            Some(&b),
            c_out,
            c_in,
            8,
            16.0,
            0.05,
            device,
            &mut rng,
        );
        let b_vals: Vec<f32> = (0..c_out * 8).map(|_| (rng.random::<f32>() - 0.5) * 0.2).collect();
        lora.lora_b = tensor_2d(&b_vals, [c_out, 8], device).autodiff().require_grad();

        let x_vals: Vec<f32> = (0..2 * c_in * 8 * 8)
            .map(|_| rng.random::<f32>() - 0.5)
            .collect();
        let x_inner = tensor_4d(&x_vals, [2, c_in, 8, 8], device);
        let x_ad = x_inner.clone().autodiff();

        let y_lora = to_vec_f32(&lora.forward_nchw(x_ad, false, &mut rng).inner());
        let y_eval = to_vec_f32(&lora.forward_eval_nchw(x_inner.clone()));

        let merged_vec = lora.merged_weight_for_onnx();
        let merged_layer = LoRAConv1x1::new(
            "merged".to_string(),
            &merged_vec,
            Some(&b),
            c_out,
            c_in,
            8,
            16.0,
            0.0,
            device,
            &mut rng,
        );
        let y_merged = to_vec_f32(&merged_layer.forward_base_nchw(x_inner));

        let checked_max_diff = |xs: &[f32], ys: &[f32]| -> f32 {
            let mut m = 0.0f32;
            for (&a, &b) in xs.iter().zip(ys.iter()) {
                if !a.is_finite() || !b.is_finite() {
                    return f32::INFINITY;
                }
                let d = (a - b).abs();
                if d > m {
                    m = d;
                }
            }
            m
        };
        let max_diff_1 = checked_max_diff(&y_lora, &y_merged);
        let max_diff_2 = checked_max_diff(&y_eval, &y_merged);
        assert!(max_diff_1 < 1e-6, "LoRAConv1x1 merge parity diff too high: {}", max_diff_1);
        assert!(max_diff_2 < 1e-6, "LoRAConv1x1 eval merge parity diff too high: {}", max_diff_2);
    }

    #[test]
    fn test_lora_merge_parity_cpu_flex() {
        let dev = Device::flex();
        assert_lora_linear_merge_parity(&dev);
        assert_lora_conv1x1_merge_parity(&dev);
    }

    #[test]
    fn test_lora_merge_parity_wgpu() {
        if std::env::var("PICOET_LORA_TEST_WGPU").is_err() {
            return;
        }
        let dev = Device::wgpu(Default::default());
        assert_lora_linear_merge_parity(&dev);
        assert_lora_conv1x1_merge_parity(&dev);
    }
}
