use rand::{Rng, SeedableRng};
use rand::rngs::StdRng;
use rayon::prelude::*;
use std::f32::consts::PI;

pub const IMG_H: usize = 400;
pub const IMG_W: usize = 400;
pub const NET_W: usize = 256;

/// ImageNet mean/std used by ConvNeXt-Femto `repeat3` input preprocessing.
pub const IMAGENET_MEAN: [f32; 3] = [0.485, 0.456, 0.406];
pub const IMAGENET_STD: [f32; 3] = [0.229, 0.224, 0.225];

/// Exact PyTorch `F.grid_sample(img[H,W], grid[out_h,out_w,2], mode="bilinear", padding_mode="zeros", align_corners=False)`.
pub fn grid_sample_bilinear_zeros(
    src: &[f32],
    src_h: usize,
    src_w: usize,
    grid_xy: &[(f32, f32)],
    dst: &mut [f32],
) {
    debug_assert_eq!(src.len(), src_h * src_w);
    debug_assert_eq!(grid_xy.len(), dst.len());

    let hf = src_h as f32;
    let wf = src_w as f32;
    let hi = src_h as isize;
    let wi = src_w as isize;

    for (out, &(gx, gy)) in dst.iter_mut().zip(grid_xy.iter()) {
        let ix = ((gx + 1.0) * wf - 1.0) * 0.5;
        let iy = ((gy + 1.0) * hf - 1.0) * 0.5;

        let x0 = ix.floor() as isize;
        let y0 = iy.floor() as isize;
        let x1 = x0 + 1;
        let y1 = y0 + 1;

        let wx1 = ix - (x0 as f32);
        let wy1 = iy - (y0 as f32);
        let wx0 = 1.0 - wx1;
        let wy0 = 1.0 - wy1;

        let mut acc = 0.0f32;
        if y0 >= 0 && y0 < hi {
            let row = (y0 as usize) * src_w;
            if x0 >= 0 && x0 < wi {
                acc += src[row + x0 as usize] * (wx0 * wy0);
            }
            if x1 >= 0 && x1 < wi {
                acc += src[row + x1 as usize] * (wx1 * wy0);
            }
        }
        if y1 >= 0 && y1 < hi {
            let row = (y1 as usize) * src_w;
            if x0 >= 0 && x0 < wi {
                acc += src[row + x0 as usize] * (wx0 * wy1);
            }
            if x1 >= 0 && x1 < wi {
                acc += src[row + x1 as usize] * (wx1 * wy1);
            }
        }
        *out = acc;
    }
}

/// Build the static `make_upright_45_grid(out_size=256, scale=1.14)` matching PyTorch `F.affine_grid(..., align_corners=False)`.
pub fn make_upright_45_grid(out_size: usize, scale: f32) -> Vec<(f32, f32)> {
    let ang = -45.0_f64.to_radians();
    let ca = ang.cos() as f32;
    let sa = ang.sin() as f32;
    let t00 = scale * ca;
    let t01 = -scale * sa;
    let t10 = scale * sa;
    let t11 = scale * ca;

    let mut grid = Vec::with_capacity(out_size * out_size);
    let nf = out_size as f32;
    for y in 0..out_size {
        let ny = (2.0 * (y as f32) + 1.0) / nf - 1.0;
        for x in 0..out_size {
            let nx = (2.0 * (x as f32) + 1.0) / nf - 1.0;
            let gx = t00 * nx + t01 * ny;
            let gy = t10 * nx + t11 * ny;
            grid.push((gx, gy));
        }
    }
    grid
}

/// Convert a batch of 400x400 float32 [0,1] frames into `[B, 3, 256, 256]` ImageNet-normalized input
/// using the exact u45_grid bilinear sampler + clamp(0,1) + repeat3 + (x - mean) / std (parallelized).
pub fn prepare_u45_batch(frames_400_f32: &[Vec<f32>], u45_grid: &[(f32, f32)]) -> Vec<f32> {
    let b = frames_400_f32.len();
    let plane = NET_W * NET_W;
    let mut out = vec![0.0f32; b * 3 * plane];
    let inv_s0 = 1.0 / IMAGENET_STD[0];
    let inv_s1 = 1.0 / IMAGENET_STD[1];
    let inv_s2 = 1.0 / IMAGENET_STD[2];
    let m0 = IMAGENET_MEAN[0];
    let m1 = IMAGENET_MEAN[1];
    let m2 = IMAGENET_MEAN[2];

    out.par_chunks_mut(3 * plane)
        .zip(frames_400_f32.par_iter())
        .for_each(|(out_slot, frame)| {
            let mut warped = vec![0.0f32; plane];
            grid_sample_bilinear_zeros(frame, IMG_H, IMG_W, u45_grid, &mut warped);
            for i in 0..plane {
                let v = warped[i].clamp(0.0, 1.0);
                out_slot[i] = (v - m0) * inv_s0;
                out_slot[plane + i] = (v - m1) * inv_s1;
                out_slot[2 * plane + i] = (v - m2) * inv_s2;
            }
        });
    out
}

/// Convenience helper for un-augmented u8 frames -> `[B, 3, 256, 256]` normalized batch.
pub fn prepare_u45_batch_u8(frames_400_u8: &[&[u8]], u45_grid: &[(f32, f32)]) -> Vec<f32> {
    let f32_frames: Vec<Vec<f32>> = frames_400_u8
        .par_iter()
        .map(|raw| raw.iter().map(|&p| (p as f32) / 255.0).collect())
        .collect();
    prepare_u45_batch(&f32_frames, u45_grid)
}

/// 3x3 average pooling with stride=1, padding=1 (count_include_pad=True, matching F.avg_pool2d).
fn avg_pool_3x3(src: &[f32], h: usize, w: usize) -> Vec<f32> {
    let mut dst = vec![0.0f32; h * w];
    for y in 0..h {
        let y0 = y.saturating_sub(1);
        let y1 = (y + 1).min(h - 1);
        for x in 0..w {
            let x0 = x.saturating_sub(1);
            let x1 = (x + 1).min(w - 1);
            let mut sum = 0.0f32;
            for yy in y0..=y1 {
                let row = yy * w;
                for xx in x0..=x1 {
                    sum += src[row + xx];
                }
            }
            dst[y * w + x] = sum / 9.0;
        }
    }
    dst
}

#[inline]
fn sample_standard_normal<R: Rng>(rng: &mut R) -> f32 {
    let u1 = rng.random::<f32>().clamp(1e-7, 1.0 - 1e-7);
    let u2 = rng.random::<f32>();
    (-2.0 * u1.ln()).sqrt() * (2.0 * PI * u2).cos()
}

/// Exact port of `augment_personal_ir` from `personal_finetune_lite.py` (parallelized across batch frames
/// with deterministic per-frame sub-seeds).
pub fn augment_personal_ir_batch<R: Rng>(
    batch_u8: &[&[u8]],
    use_local_shading: bool,
    rng: &mut R,
) -> Vec<Vec<f32>> {
    let mut lin_x = [0.0f32; IMG_W];
    for x in 0..IMG_W {
        lin_x[x] = -1.0 + 2.0 * (x as f32) / ((IMG_W - 1) as f32);
    }
    let mut lin_y = [0.0f32; IMG_H];
    for y in 0..IMG_H {
        lin_y[y] = -1.0 + 2.0 * (y as f32) / ((IMG_H - 1) as f32);
    }

    // Batch-level coin flips match PyTorch implementation
    let r_opt: f32 = rng.random();
    let do_grad = rng.random::<f32>() < 0.65;
    let do_vig = rng.random::<f32>() < 0.45;
    let do_shade = use_local_shading && (rng.random::<f32>() < 0.45);
    let do_noise = rng.random::<f32>() < 0.55;

    // Deterministic per-frame seeds drawn sequentially on main thread
    let frame_seeds: Vec<u64> = (0..batch_u8.len()).map(|_| rng.random::<u64>()).collect();
    let hf = IMG_H as f32;
    let wf = IMG_W as f32;

    batch_u8
        .par_iter()
        .zip(frame_seeds.par_iter())
        .map(|(raw, &seed)| {
            let mut frng = StdRng::seed_from_u64(seed);
            let mut src_f32 = vec![0.0f32; IMG_H * IMG_W];
            for (dst, &p) in src_f32.iter_mut().zip(raw.iter()) {
                *dst = (p as f32) / 255.0;
            }

            // 1. Affine shift/scale/rot/shear
            let dx = (frng.random::<f32>() * 2.0 - 1.0) * 18.0;
            let dy = (frng.random::<f32>() * 2.0 - 1.0) * 18.0;
            let scale = 0.86 + 0.28 * frng.random::<f32>();
            let ang = (frng.random::<f32>() * 2.0 - 1.0) * (5.0 * PI / 180.0);
            let shx = (frng.random::<f32>() * 2.0 - 1.0) * 0.03;
            let shy = (frng.random::<f32>() * 2.0 - 1.0) * 0.03;
            let (sa, ca) = ang.sin_cos();

            let t00 = scale * (ca + shy * sa);
            let t01 = scale * (shx * ca - sa);
            let t02 = dx / 200.0;
            let t10 = scale * (sa + shy * ca);
            let t11 = scale * (shx * sa + ca);
            let t12 = dy / 200.0;

            let mut grid = vec![(0.0f32, 0.0f32); IMG_H * IMG_W];
            for y in 0..IMG_H {
                let ny = (2.0 * (y as f32) + 1.0) / hf - 1.0;
                let row = y * IMG_W;
                let bx = t01 * ny + t02;
                let by = t11 * ny + t12;
                for x in 0..IMG_W {
                    let nx = (2.0 * (x as f32) + 1.0) / wf - 1.0;
                    grid[row + x] = (t00 * nx + bx, t10 * nx + by);
                }
            }

            let mut aug = vec![0.0f32; IMG_H * IMG_W];
            grid_sample_bilinear_zeros(&src_f32, IMG_H, IMG_W, &grid, &mut aug);

            // 2. Optical blur / sharpen
            if r_opt < 0.20 {
                aug = avg_pool_3x3(&aug, IMG_H, IMG_W);
            } else if r_opt < 0.35 {
                let blurred = avg_pool_3x3(&aug, IMG_H, IMG_W);
                for (v, &b_v) in aug.iter_mut().zip(blurred.iter()) {
                    *v = (*v + 0.30 * (*v - b_v)).clamp(0.0, 1.0);
                }
            }

            // 3. Directional IR gradient
            let gx = if do_grad { (frng.random::<f32>() * 2.0 - 1.0) * 0.22 } else { 0.0 };
            let gy = if do_grad { (frng.random::<f32>() * 2.0 - 1.0) * 0.22 } else { 0.0 };

            // 4. Vignette
            let vx = if do_vig { (frng.random::<f32>() * 2.0 - 1.0) * 0.25 } else { 0.0 };
            let vy = if do_vig { (frng.random::<f32>() * 2.0 - 1.0) * 0.25 } else { 0.0 };
            let vs = if do_vig { frng.random::<f32>() * 0.35 } else { 0.0 };

            // 5. Qpro-style soft local mouth shading
            let cx = if do_shade { (frng.random::<f32>() * 2.0 - 1.0) * 0.45 } else { 0.0 };
            let cy = if do_shade { (frng.random::<f32>() * 2.0 - 1.0) * 0.45 } else { 0.0 };
            let inv_sx = if do_shade { 1.0 / (0.25 + 0.35 * frng.random::<f32>()) } else { 0.0 };
            let inv_sy = if do_shade { 1.0 / (0.20 + 0.30 * frng.random::<f32>()) } else { 0.0 };
            let depth = if do_shade { 0.12 + 0.25 * frng.random::<f32>() } else { 0.0 };

            // 6. Photometric brightness / gamma / contrast / bias
            let bright = 0.58 + 0.88 * frng.random::<f32>();
            let gamma = 0.74 + 0.52 * frng.random::<f32>();
            let contrast = 0.76 + 0.50 * frng.random::<f32>();
            let bias = (frng.random::<f32>() * 2.0 - 1.0) * 0.045;

            // 7. Gaussian noise sigma
            let sigma = if do_noise { 0.006 + 0.012 * frng.random::<f32>() } else { 0.0 };

            for y in 0..IMG_H {
                let py = lin_y[y];
                let row = y * IMG_W;
                let dy_v = py - vy;
                let dy_s = (py - cy) * inv_sy;
                let dy_v2 = dy_v * dy_v;
                let dy_s2 = dy_s * dy_s;
                let gy_term = 1.0 + gy * py;

                for x in 0..IMG_W {
                    let px = lin_x[x];
                    let mut v = aug[row + x];
                    if do_grad {
                        v *= (gy_term + gx * px).clamp(0.68, 1.32);
                    }
                    if do_vig {
                        let dx_v = px - vx;
                        let r2 = (dx_v * dx_v + dy_v2) * 0.5;
                        v *= (1.0 - vs * r2).clamp(0.55, 1.05);
                    }
                    if do_shade {
                        let dx_s = (px - cx) * inv_sx;
                        let blob = (-0.5 * (dx_s * dx_s + dy_s2)).exp();
                        v *= (1.0 - depth * blob).clamp(0.55, 1.05);
                    }
                    v = (v.clamp(1e-4, 1.0).powf(gamma) - 0.15) * contrast + 0.15;
                    v = (v * bright + bias).clamp(0.0, 1.0);
                    if do_noise {
                        v = (v + sample_standard_normal(&mut frng) * sigma).clamp(0.0, 1.0);
                    }
                    aug[row + x] = v;
                }
            }
            aug
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_u45_grid_symmetry_and_range() {
        let grid = make_upright_45_grid(NET_W, 1.14);
        assert_eq!(grid.len(), NET_W * NET_W);
        let mean_x: f32 = grid.iter().map(|&(x, _)| x).sum::<f32>() / (grid.len() as f32);
        let mean_y: f32 = grid.iter().map(|&(_, y)| y).sum::<f32>() / (grid.len() as f32);
        assert!(mean_x.abs() < 1e-5);
        assert!(mean_y.abs() < 1e-5);
    }

    #[test]
    fn test_augment_produces_valid_range() {
        let img = vec![128u8; IMG_H * IMG_W];
        let mut rng = StdRng::seed_from_u64(42);
        let out = augment_personal_ir_batch(&[&img[..], &img[..]], true, &mut rng);
        assert_eq!(out.len(), 2);
        for f in &out {
            assert_eq!(f.len(), IMG_H * IMG_W);
            assert!(f.iter().all(|&v| v.is_finite() && (0.0..=1.0).contains(&v)));
        }
    }
}
