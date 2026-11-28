//! `SmartCrop` gradient saliency and text-region fallback heuristics.

use crate::error::VnCoreError;
use crate::imaging::{CoreRect, SubjectBounds};

use super::policy::build_crop_rect;

const GRID_SIZE: i32 = 8;

/// Computes an 8x8 saliency-guided square crop rectangle in source image coordinates.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if image/sample dimensions, stride, or slice length are invalid.
#[allow(clippy::cast_precision_loss, reason = "Grid coordinates <= 8 fit f32")]
pub fn compute_saliency_crop_rect(
    pixels: &[u8],
    sample_dims: [i32; 3],
    img_dims: [i32; 2],
    target_size: i32,
) -> Result<CoreRect, VnCoreError> {
    let [w, h, stride] = sample_dims;
    let [img_width, img_height] = img_dims;
    if img_width <= 0 || img_height <= 0 || !is_valid_pixel_args(pixels.len(), [w, h, stride], 8) {
        return Err(VnCoreError::InvalidArg("invalid saliency crop inputs"));
    }
    let crop_size = target_size.min(img_width.min(img_height));
    let cell_w = w / GRID_SIZE;
    let cell_h = h / GRID_SIZE;

    let mut saliency_map = [[0.0f32; 8]; 8];
    for gy in 0..GRID_SIZE {
        for gx in 0..GRID_SIZE {
            let sx = gx * cell_w;
            let sy = gy * cell_h;
            let ex = (sx + cell_w).min(w - 1);
            let ey = (sy + cell_h).min(h - 1);
            #[allow(clippy::cast_sign_loss, reason = "gx, gy in 0..8")]
            {
                saliency_map[gy as usize][gx as usize] =
                    compute_cell_saliency(pixels, [w, h, stride], [sx, sy, ex, ey], [gx, gy]);
            }
        }
    }

    let (best_col, best_row) = best_2x2_block(&saliency_map);
    let cx = (best_col as f32 + 1.0) / GRID_SIZE as f32 * img_width as f32;
    let cy = (best_row as f32 + 1.0) / GRID_SIZE as f32 * img_height as f32;
    Ok(build_crop_rect(
        [cx, cy],
        [img_width, img_height],
        crop_size,
    ))
}

/// Computes normalized gradient+saturation saliency subject bounds for cold artwork blur.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if sample dimensions, stride, or slice length are invalid.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "Sample dimensions fit f32"
)]
pub fn compute_saliency_subject_bounds(
    pixels: &[u8],
    w: i32,
    h: i32,
    stride: i32,
) -> Result<Option<SubjectBounds>, VnCoreError> {
    if !is_valid_pixel_args(pixels.len(), [w, h, stride], 8) {
        return Err(VnCoreError::InvalidArg("invalid saliency bounds inputs"));
    }
    let acc = accumulate_saliency_moments(pixels, w, h, stride);
    let total_samples = ((w - 1) * (h - 1)).max(1);
    if acc.sum_w <= 1e-3 || acc.active_pixels < (total_samples / 64).max(4) {
        return Ok(None);
    }

    let mean_x = (acc.sum_x / acc.sum_w) as f32;
    let mean_y = (acc.sum_y / acc.sum_w) as f32;
    let var_x = ((acc.sum_xx / acc.sum_w) as f32 - mean_x * mean_x).max(0.0);
    let var_y = ((acc.sum_yy / acc.sum_w) as f32 - mean_y * mean_y).max(0.0);
    let avg_sal = (acc.sum_w / f64::from(total_samples)) as f32;

    Ok(Some(SubjectBounds {
        center_x: mean_x.clamp(0.15, 0.85),
        center_y: mean_y.clamp(0.15, 0.85),
        width: (var_x.sqrt() * 2.4).clamp(0.22, 0.75),
        height: (var_y.sqrt() * 2.6).clamp(0.22, 0.75),
        confidence: (avg_sal * 2.5).clamp(0.25, 0.95),
        class_id: 0,
    }))
}

/// Detects high-edge-density text regions across an 8x8 grid and returns a centered crop rect.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if dimensions, stride, or slice length are invalid.
#[allow(clippy::cast_precision_loss, reason = "Grid coordinates fit f32")]
pub fn try_detect_text_crop_rect(
    pixels: &[u8],
    sample_dims: [i32; 3],
    img_dims: [i32; 2],
    crop_size: i32,
) -> Result<Option<CoreRect>, VnCoreError> {
    let [w, h, stride] = sample_dims;
    let [img_width, img_height] = img_dims;
    if img_width <= 0 || img_height <= 0 || !is_valid_pixel_args(pixels.len(), [w, h, stride], 8) {
        return Err(VnCoreError::InvalidArg("invalid text crop inputs"));
    }
    let (cell_w, cell_h) = (img_width / GRID_SIZE, img_height / GRID_SIZE);
    let (a_cell_w, a_cell_h) = (w / GRID_SIZE, h / GRID_SIZE);

    let mut region_count = 0i32;
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (f32::MAX, -f32::MAX, f32::MAX, -f32::MAX);
    for gy in 0..GRID_SIZE {
        for gx in 0..GRID_SIZE {
            let bounds = [
                gx * a_cell_w,
                gy * a_cell_h,
                (gx * a_cell_w + a_cell_w).min(w - 1),
                (gy * a_cell_h + a_cell_h).min(h - 1),
            ];
            if calculate_cell_edge_ratio(pixels, [w, h, stride], bounds) > 0.30 {
                region_count += 1;
                min_x = min_x.min((gx * cell_w) as f32);
                max_x = max_x.max(((gx + 1) * cell_w) as f32);
                min_y = min_y.min((gy * cell_h) as f32);
                max_y = max_y.max(((gy + 1) * cell_h) as f32);
            }
        }
    }

    if region_count < 2 {
        return Ok(None);
    }
    Ok(Some(build_crop_rect(
        [f32::midpoint(min_x, max_x), f32::midpoint(min_y, max_y)],
        [img_width, img_height],
        crop_size,
    )))
}

pub(crate) fn is_valid_pixel_args(buf_len: usize, dims: [i32; 3], min_dim: i32) -> bool {
    let [w, h, stride] = dims;
    if w < min_dim || h < min_dim || w > i32::MAX / 4 || i64::from(stride) < i64::from(w) * 4 {
        return false;
    }
    let total = i64::from(stride) * i64::from(h);
    total <= i64::from(i32::MAX) && total <= i64::try_from(buf_len).unwrap_or(i64::MAX)
}

fn best_2x2_block(map: &[[f32; 8]; 8]) -> (usize, usize) {
    let mut best_score = -1.0f32;
    let mut best_col = 4usize;
    let mut best_row = 4usize;
    for gy in 0..7 {
        for gx in 0..7 {
            let block = map[gy][gx] + map[gy][gx + 1] + map[gy + 1][gx] + map[gy + 1][gx + 1];
            if block > best_score {
                best_score = block;
                best_col = gx;
                best_row = gy;
            }
        }
    }
    (best_col, best_row)
}

#[derive(Default)]
struct SaliencyMoments {
    sum_w: f64,
    sum_x: f64,
    sum_y: f64,
    sum_xx: f64,
    sum_yy: f64,
    active_pixels: i32,
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "Validated pixel bounds"
)]
fn accumulate_saliency_moments(
    pixels: &[u8],
    width: i32,
    height: i32,
    stride: i32,
) -> SaliencyMoments {
    let mut acc = SaliencyMoments::default();
    let inv_w = 1.0 / width as f32;
    let inv_h = 1.0 / height as f32;
    let stride_u = stride as usize;

    for row_idx in 0..(height - 1) as usize {
        let ny = (row_idx as f32 + 0.5) * inv_h;
        let dy = ny - 0.46;
        let dy2 = dy * dy;
        let row_off = row_idx * stride_u;
        let next_row_off = (row_idx + 1) * stride_u;

        for col_idx in 0..(width - 1) as usize {
            let px_off = row_off + col_idx * 4;
            let nx = (col_idx as f32 + 0.5) * inv_w;
            let weight =
                pixel_saliency_weight(pixels, px_off, next_row_off + col_idx * 4, [nx - 0.5, dy2]);
            if weight > 0.02 {
                let (dw, dnx, dny) = (f64::from(weight), f64::from(nx), f64::from(ny));
                acc.sum_w += dw;
                acc.sum_x += dw * dnx;
                acc.sum_y += dw * dny;
                acc.sum_xx += dw * dnx * dnx;
                acc.sum_yy += dw * dny * dny;
                acc.active_pixels += 1;
            }
        }
    }
    acc
}

#[inline]
fn pixel_saliency_weight(
    pixels: &[u8],
    px_off: usize,
    below_off: usize,
    delta_center: [f32; 2],
) -> f32 {
    let lum = bgr_luma_f32(&pixels[px_off..px_off + 3]);
    let lum_r = bgr_luma_f32(&pixels[px_off + 4..px_off + 7]);
    let lum_b = bgr_luma_f32(&pixels[below_off..below_off + 3]);
    let grad = ((lum - lum_r).abs() + (lum - lum_b).abs()) * (1.0 / 255.0);
    if grad < 0.02 {
        return 0.0;
    }
    let (blue, green, red) = (pixels[px_off], pixels[px_off + 1], pixels[px_off + 2]);
    let max_c = red.max(green.max(blue));
    let min_c = red.min(green.min(blue));
    let sat = if max_c > 0 {
        f32::from(max_c - min_c) / f32::from(max_c)
    } else {
        0.0
    };
    let lum_weight = if lum < 18.0 || lum > 242.0 { 0.25 } else { 1.0 };
    let center_weight =
        (1.0 - (delta_center[0] * delta_center[0] + delta_center[1]) * 1.8).max(0.15);
    grad * (1.25 + sat * 0.85) * lum_weight * center_weight
}

#[inline]
fn bgr_luma_f32(px: &[u8]) -> f32 {
    0.299 * f32::from(px[2]) + 0.587 * f32::from(px[1]) + 0.114 * f32::from(px[0])
}

#[inline]
fn bgr_luma_f64(px: &[u8]) -> f64 {
    0.299 * f64::from(px[2]) + 0.587 * f64::from(px[1]) + 0.114 * f64::from(px[0])
}

#[allow(clippy::cast_sign_loss, reason = "Bounds verified < w - 1, h - 1")]
fn calculate_cell_edge_ratio(pixels: &[u8], dims: [i32; 3], bounds: [i32; 4]) -> f64 {
    let [width, height, stride] = dims;
    let [sx, sy, ex, ey] = bounds;
    let mut edge_count = 0.0f64;
    let mut pixel_count = 0i32;
    let stride_u = stride as usize;
    for y in sy..ey {
        if y + 1 >= height {
            continue;
        }
        for x in sx..ex {
            if x + 1 >= width {
                continue;
            }
            let i = y as usize * stride_u + x as usize * 4;
            let below = (y as usize + 1) * stride_u + x as usize * 4;
            let lum = bgr_luma_f64(&pixels[i..i + 3]);
            let lum_r = bgr_luma_f64(&pixels[i + 4..i + 7]);
            let lum_b = bgr_luma_f64(&pixels[below..below + 3]);
            if (lum - lum_r).abs() + (lum - lum_b).abs() > 40.0 {
                edge_count += 1.0;
            }
            pixel_count += 1;
        }
    }
    if pixel_count > 0 {
        edge_count / f64::from(pixel_count)
    } else {
        0.0
    }
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::cast_possible_truncation,
    reason = "Grid indices fit f32"
)]
fn compute_cell_saliency(
    pixels: &[u8],
    dims: [i32; 3],
    bounds: [i32; 4],
    grid_pos: [i32; 2],
) -> f32 {
    let [width, height, stride] = dims;
    let [sx, sy, ex, ey] = bounds;
    let (mut total_contrast, mut total_brightness, mut total_sat, mut pixel_count) =
        (0.0f64, 0.0f64, 0.0f64, 0i32);
    let stride_u = stride as usize;

    for y in sy..ey {
        if y + 1 >= height {
            continue;
        }
        for x in sx..ex {
            if x + 1 >= width {
                continue;
            }
            let i = y as usize * stride_u + x as usize * 4;
            let below = (y as usize + 1) * stride_u + x as usize * 4;
            let lum = bgr_luma_f64(&pixels[i..i + 3]);
            total_contrast += (lum - bgr_luma_f64(&pixels[i + 4..i + 7])).abs()
                + (lum - bgr_luma_f64(&pixels[below..below + 3])).abs();
            total_brightness += lum;
            total_sat += pixel_saturation_f64(&pixels[i..i + 3]);
            pixel_count += 1;
        }
    }
    finalize_cell_saliency(
        [total_contrast, total_brightness, total_sat],
        pixel_count,
        grid_pos,
    )
}

#[inline]
fn pixel_saturation_f64(px: &[u8]) -> f64 {
    let (r, g, b) = (
        f64::from(px[2]) / 255.0,
        f64::from(px[1]) / 255.0,
        f64::from(px[0]) / 255.0,
    );
    let max_c = r.max(g.max(b));
    let min_c = r.min(g.min(b));
    if max_c > 0.0 {
        (max_c - min_c) / max_c
    } else {
        0.0
    }
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "Grid indices fit f32"
)]
fn finalize_cell_saliency(sums: [f64; 3], pixel_count: i32, grid_pos: [i32; 2]) -> f32 {
    if pixel_count == 0 {
        return 0.0;
    }
    let count_f = f64::from(pixel_count);
    let avg_contrast = sums[0] / count_f;
    let avg_brightness = sums[1] / count_f;
    let avg_sat = sums[2] / count_f;
    let brightness_penalty = if (20.0..=240.0).contains(&avg_brightness) {
        1.0
    } else {
        0.3
    };
    let contrast_factor = if avg_contrast < 40.0 {
        avg_contrast / 40.0
    } else {
        1.0 - (avg_contrast - 40.0) / 120.0
    }
    .clamp(0.1, 1.0);
    let cx = (grid_pos[0] as f32 + 0.5) / GRID_SIZE as f32;
    let cy = (grid_pos[1] as f32 + 0.5) / GRID_SIZE as f32;
    let center_dist = ((cx - 0.5) * (cx - 0.5) + (cy - 0.5) * (cy - 0.5)).sqrt();
    let center_bias = (1.0 - center_dist * 1.6).max(0.1);
    ((avg_sat * 60.0 + contrast_factor * 20.0) * brightness_penalty * f64::from(center_bias)) as f32
}
