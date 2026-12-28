//! Backdrop optical sampling (dominant color, directional light vector, contrast, outside RGB).

use crate::error::VnCoreError;

const MAX_STACK_LUM: usize = 256;
const MAX_SAMPLE_DIM: i32 = 4096;
const SAMPLE_GRID: usize = 8;
const NORM_8: [f64; SAMPLE_GRID] = [
    0.0 * 2.0 / 7.0 - 1.0,
    1.0 * 2.0 / 7.0 - 1.0,
    2.0 * 2.0 / 7.0 - 1.0,
    3.0 * 2.0 / 7.0 - 1.0,
    4.0 * 2.0 / 7.0 - 1.0,
    5.0 * 2.0 / 7.0 - 1.0,
    6.0 * 2.0 / 7.0 - 1.0,
    7.0 * 2.0 / 7.0 - 1.0,
];

/// Extracted backdrop optical metrics (`VnGlassBackdropOpticsOut`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackdropOptics {
    /// Mean red channel (`0..=255`).
    pub red: u8,
    /// Mean green channel (`0..=255`).
    pub green: u8,
    /// Mean blue channel (`0..=255`).
    pub blue: u8,
    /// Weighted highlight X light direction in `[-1.0, 1.0]`.
    pub light_x: f64,
    /// Weighted highlight Y light direction in `[-1.0, 1.0]`.
    pub light_y: f64,
    /// Luminance contrast in `[0.0, 1.0]`.
    pub contrast: f64,
    /// Packed `0x00RRGGBB` pixel sampled just outside the glass region.
    pub outside_rgb: i32,
}

impl Default for BackdropOptics {
    fn default() -> Self {
        Self {
            red: 128,
            green: 128,
            blue: 128,
            light_x: 0.0,
            light_y: 0.0,
            contrast: 0.0,
            outside_rgb: 0,
        }
    }
}

/// Source bitmap dimensions and sampling subrectangle for [`sample_backdrop_optics`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackdropSampleRect {
    /// Source DIB width in pixels (`> 0`).
    pub src_w: i32,
    /// Source DIB height in pixels (`> 0`).
    pub src_h: i32,
    /// Sample region X origin in source coordinates.
    pub sample_x: i32,
    /// Sample region Y origin in source coordinates.
    pub sample_y: i32,
    /// Sample region width (`> 0`).
    pub sample_w: i32,
    /// Sample region height (`> 0`).
    pub sample_h: i32,
}

/// Analyzes a `columns x rows` grid of `0x00RRGGBB` samples into [`BackdropOptics`].
#[must_use]
pub fn analyze_backdrop_samples(rgb_samples: &[i32], columns: i32, rows: i32) -> BackdropOptics {
    if rgb_samples.is_empty()
        || columns <= 0
        || rows <= 0
        || columns > MAX_SAMPLE_DIM
        || rows > MAX_SAMPLE_DIM
    {
        return BackdropOptics::default();
    }
    let count64 = i64::from(columns) * i64::from(rows);
    if count64 <= 0 || count64 > 4096 {
        return BackdropOptics::default();
    }
    let count = usize::try_from(count64).unwrap_or(0);
    if rgb_samples.len() < count {
        return BackdropOptics::default();
    }

    let mut stack_lum = [0.0f64; MAX_STACK_LUM];
    let mut heap_lum = Vec::new();
    let luminance: &mut [f64] = if count <= MAX_STACK_LUM {
        &mut stack_lum[..count]
    } else {
        heap_lum.resize(count, 0.0);
        &mut heap_lum
    };

    compute_optics_from_samples(&rgb_samples[..count], columns, rows, luminance)
}

fn accumulate_rgb_luminance(samples: &[i32], luminance: &mut [f64]) -> ([f64; 4], f64, f64) {
    let (mut sum_r, mut sum_g, mut sum_b, mut sum_l) = (0u32, 0u32, 0u32, 0.0f64);
    let (mut min_l, mut max_l) = (255.0f64, 0.0f64);
    for (&rgb, lum_slot) in samples.iter().zip(luminance.iter_mut()) {
        let r_u = ((rgb >> 16) & 0xFF).cast_unsigned();
        let g_u = ((rgb >> 8) & 0xFF).cast_unsigned();
        let b_u = (rgb & 0xFF).cast_unsigned();
        sum_r += r_u;
        sum_g += g_u;
        sum_b += b_u;
        let l = 0.299 * f64::from(r_u) + 0.587 * f64::from(g_u) + 0.114 * f64::from(b_u);
        *lum_slot = l;
        sum_l += l;
        min_l = min_l.min(l);
        max_l = max_l.max(l);
    }
    (
        [f64::from(sum_r), f64::from(sum_g), f64::from(sum_b), sum_l],
        min_l,
        max_l,
    )
}

fn accumulate_highlight_direction(
    luminance: &[f64],
    columns: i32,
    rows: i32,
    mean_l: f64,
) -> (f64, f64, f64) {
    let (mut wx, mut wy, mut total_w) = (0.0, 0.0, 0.0);
    let cols_usize = usize::try_from(columns).unwrap_or(1);
    for y in 0..rows {
        let ny = if rows == 1 {
            0.0
        } else {
            f64::from(y) * 2.0 / f64::from(rows - 1) - 1.0
        };
        let row_base = usize::try_from(y).unwrap_or(0) * cols_usize;
        for x in 0..columns {
            let highlight =
                (luminance[row_base + usize::try_from(x).unwrap_or(0)] - mean_l).max(0.0);
            let weight = highlight * highlight;
            if weight <= 1e-6 {
                continue;
            }
            let nx = if columns == 1 {
                0.0
            } else {
                f64::from(x) * 2.0 / f64::from(columns - 1) - 1.0
            };
            wx += nx * weight;
            wy += ny * weight;
            total_w += weight;
        }
    }
    (wx, wy, total_w)
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "channel average is finite and in [0.0, 255.0]"
)]
fn round_ties_even_byte(value: f64) -> u8 {
    if !value.is_finite() || value <= 0.0 {
        return 0;
    }
    if value >= 255.0 {
        return 255;
    }
    let trunc = value as i32;
    let frac = value - f64::from(trunc);
    let rounded = if frac > 0.5 || (frac.to_bits() == 0.5_f64.to_bits() && (trunc & 1) != 0) {
        trunc + 1
    } else {
        trunc
    };
    rounded.clamp(0, 255) as u8
}

#[inline]
fn finalize_optics(
    sums: [f64; 4],
    count_f: f64,
    (min_l, max_l): (f64, f64),
    (wx, wy, total_w): (f64, f64, f64),
) -> BackdropOptics {
    let contrast = ((max_l - min_l) / 255.0).clamp(0.0, 1.0);
    let dir_strength = (contrast * 2.2).clamp(0.0, 1.0);
    let (light_x, light_y) = if total_w > 1e-6 {
        (wx / total_w * dir_strength, wy / total_w * dir_strength)
    } else {
        (0.0, 0.0)
    };

    BackdropOptics {
        red: round_ties_even_byte(sums[0] / count_f),
        green: round_ties_even_byte(sums[1] / count_f),
        blue: round_ties_even_byte(sums[2] / count_f),
        light_x: light_x.clamp(-1.0, 1.0),
        light_y: light_y.clamp(-1.0, 1.0),
        contrast,
        outside_rgb: 0,
    }
}

#[inline]
fn accumulate_highlight_direction_8x8(
    luminance: &[f64; SAMPLE_GRID * SAMPLE_GRID],
    mean_l: f64,
) -> (f64, f64, f64) {
    let (mut wx, mut wy, mut total_w) = (0.0, 0.0, 0.0);
    for (y, &ny) in NORM_8.iter().enumerate() {
        let row = &luminance[y * SAMPLE_GRID..(y + 1) * SAMPLE_GRID];
        for (&lum, &nx) in row.iter().zip(&NORM_8) {
            let highlight = (lum - mean_l).max(0.0);
            let weight = highlight * highlight;
            if weight <= 1e-6 {
                continue;
            }
            wx += nx * weight;
            wy += ny * weight;
            total_w += weight;
        }
    }
    (wx, wy, total_w)
}

#[allow(
    clippy::cast_precision_loss,
    reason = "count <= 4096 fits exactly in f64"
)]
fn compute_optics_from_samples(
    samples: &[i32],
    columns: i32,
    rows: i32,
    luminance: &mut [f64],
) -> BackdropOptics {
    let count_f = samples.len() as f64;
    let (sums, min_l, max_l) = accumulate_rgb_luminance(samples, luminance);
    let mean_l = sums[3] / count_f;
    let dir = if columns == 8 && rows == 8 {
        if let Ok(lum_arr) = <&[f64; 64]>::try_from(&luminance[..64]) {
            accumulate_highlight_direction_8x8(lum_arr, mean_l)
        } else {
            accumulate_highlight_direction(luminance, columns, rows, mean_l)
        }
    } else {
        accumulate_highlight_direction(luminance, columns, rows, mean_l)
    };
    finalize_optics(sums, count_f, (min_l, max_l), dir)
}

#[inline]
fn read_packed_rgb(dib_bits: &[u8], offset: usize) -> i32 {
    let p = &dib_bits[offset..offset + 4];
    (i32::from(p[2]) << 16) | (i32::from(p[1]) << 8) | i32::from(p[0])
}

fn sample_grid_8x8(
    dib_bits: &[u8],
    rect: BackdropSampleRect,
    (max_x, max_y, stride): (i64, i64, usize),
) -> ([f64; SAMPLE_GRID * SAMPLE_GRID], [f64; 4], (f64, f64)) {
    let div_i64 = i64::try_from(SAMPLE_GRID - 1).unwrap_or(7);
    let mut x_byte_offs = [0usize; SAMPLE_GRID];
    let origin_x = i64::from(rect.sample_x);
    let width_span = i64::from(rect.sample_w) - 1;
    for (gx, slot) in x_byte_offs.iter_mut().enumerate() {
        let raw_x = origin_x + width_span * i64::try_from(gx).unwrap_or(0) / div_i64;
        *slot = usize::try_from(raw_x.clamp(0, max_x)).unwrap_or(0) * 4;
    }

    let mut luminance = [0.0f64; SAMPLE_GRID * SAMPLE_GRID];
    let (mut sum_r, mut sum_g, mut sum_b, mut sum_l) = (0u32, 0u32, 0u32, 0.0f64);
    let (mut min_l, mut max_l) = (255.0f64, 0.0f64);
    let origin_y = i64::from(rect.sample_y);
    let height_span = i64::from(rect.sample_h) - 1;

    for gy in 0..SAMPLE_GRID {
        let raw_y = origin_y + height_span * i64::try_from(gy).unwrap_or(0) / div_i64;
        let row_off = usize::try_from(raw_y.clamp(0, max_y)).unwrap_or(0) * stride;
        let lum_row = &mut luminance[gy * SAMPLE_GRID..(gy + 1) * SAMPLE_GRID];
        for (&x_off, lum_slot) in x_byte_offs.iter().zip(lum_row.iter_mut()) {
            let px = &dib_bits[row_off + x_off..row_off + x_off + 3];
            sum_b += u32::from(px[0]);
            sum_g += u32::from(px[1]);
            sum_r += u32::from(px[2]);
            let lum =
                0.299 * f64::from(px[2]) + 0.587 * f64::from(px[1]) + 0.114 * f64::from(px[0]);
            *lum_slot = lum;
            sum_l += lum;
            min_l = min_l.min(lum);
            max_l = max_l.max(lum);
        }
    }
    let sums = [f64::from(sum_r), f64::from(sum_g), f64::from(sum_b), sum_l];
    (luminance, sums, (min_l, max_l))
}

/// Samples an 8x8 optical grid plus an outside reference pixel from BGRA8 `dib_bits`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on non-positive dimensions or short pixel slice.
pub fn sample_backdrop_optics(
    dib_bits: &[u8],
    rect: BackdropSampleRect,
) -> Result<BackdropOptics, VnCoreError> {
    let (max_x, max_y, stride) = validate_sample_rect(dib_bits.len(), rect)?;
    let (luminance, sums, lum_range) = sample_grid_8x8(dib_bits, rect, (max_x, max_y, stride));
    let dir = accumulate_highlight_direction_8x8(&luminance, sums[3] * (1.0 / 64.0));
    let mut out = finalize_optics(sums, 64.0, lum_range, dir);

    let sx0 = i64::from(rect.sample_x);
    let sy0 = i64::from(rect.sample_y);
    let outside_x = (sx0 + i64::from(rect.sample_w) / 2).clamp(0, max_x);
    let below_y = sy0 + i64::from(rect.sample_h) + 16;
    let outside_y = if below_y >= 0 && below_y < i64::from(rect.src_h) {
        below_y
    } else {
        (sy0 - 16).clamp(0, max_y)
    };
    let out_off = usize::try_from(outside_y).unwrap_or(0) * stride
        + usize::try_from(outside_x).unwrap_or(0) * 4;
    out.outside_rgb = read_packed_rgb(dib_bits, out_off);
    Ok(out)
}

fn validate_sample_rect(
    dib_len: usize,
    rect: BackdropSampleRect,
) -> Result<(i64, i64, usize), VnCoreError> {
    if rect.src_w <= 0
        || rect.src_h <= 0
        || rect.sample_w <= 0
        || rect.sample_h <= 0
        || i64::from(rect.src_w) * i64::from(rect.src_h) > i64::from(i32::MAX / 4)
    {
        return Err(VnCoreError::InvalidArg(
            "invalid backdrop sample dimensions",
        ));
    }
    let stride = usize::try_from(i64::from(rect.src_w) * 4)
        .map_err(|_| VnCoreError::InvalidArg("stride overflow"))?;
    let total_bytes = usize::try_from(i64::from(rect.src_h))
        .ok()
        .and_then(|h| h.checked_mul(stride))
        .ok_or(VnCoreError::InvalidArg("dib buffer overflow"))?;
    if dib_len < total_bytes {
        return Err(VnCoreError::InvalidArg(
            "dib_bits smaller than src_w * src_h * 4",
        ));
    }
    Ok((i64::from(rect.src_w - 1), i64::from(rect.src_h - 1), stride))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::glass::miri_safe_proptest_config;

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn analyze_samples_keeps_light_and_contrast_normalized(
            samples in prop::collection::vec(any::<i32>(), 1..=64),
        ) {
            let cols = i32::try_from(samples.len()).unwrap();
            let optics = analyze_backdrop_samples(&samples, cols, 1);
            prop_assert!((-1.0..=1.0).contains(&optics.light_x));
            prop_assert!((-1.0..=1.0).contains(&optics.light_y));
            prop_assert!((0.0..=1.0).contains(&optics.contrast));
        }
    }
}
