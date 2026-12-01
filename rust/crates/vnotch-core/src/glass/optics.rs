//! Backdrop optical sampling (dominant color, directional light vector, contrast, outside RGB).

use crate::error::VnCoreError;

const MAX_STACK_LUM: usize = 256;
const MAX_SAMPLE_DIM: i32 = 4096;
const SAMPLE_GRID: usize = 8;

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
    let mut sums = [0.0f64; 4];
    let (mut min_l, mut max_l) = (255.0f64, 0.0f64);
    for (i, &rgb) in samples.iter().enumerate() {
        let r = f64::from((rgb >> 16) & 0xFF);
        let g = f64::from((rgb >> 8) & 0xFF);
        let b = f64::from(rgb & 0xFF);
        let l = 0.299 * r + 0.587 * g + 0.114 * b;
        luminance[i] = l;
        sums[0] += r;
        sums[1] += g;
        sums[2] += b;
        sums[3] += l;
        min_l = min_l.min(l);
        max_l = max_l.max(l);
    }
    (sums, min_l, max_l)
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

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "clamped channel averages fit in u8; count <= 4096 fits exactly in f64"
)]
fn compute_optics_from_samples(
    samples: &[i32],
    columns: i32,
    rows: i32,
    luminance: &mut [f64],
) -> BackdropOptics {
    let count_f = samples.len() as f64;
    let (sums, min_l, max_l) = accumulate_rgb_luminance(samples, luminance);
    let (wx, wy, total_w) =
        accumulate_highlight_direction(luminance, columns, rows, sums[3] / count_f);
    let contrast = ((max_l - min_l) / 255.0).clamp(0.0, 1.0);
    let dir_strength = (contrast * 2.2).clamp(0.0, 1.0);
    let light_x = if total_w > 1e-6 {
        wx / total_w * dir_strength
    } else {
        0.0
    };
    let light_y = if total_w > 1e-6 {
        wy / total_w * dir_strength
    } else {
        0.0
    };

    BackdropOptics {
        red: ((sums[0] / count_f).round_ties_even() as i32).clamp(0, 255) as u8,
        green: ((sums[1] / count_f).round_ties_even() as i32).clamp(0, 255) as u8,
        blue: ((sums[2] / count_f).round_ties_even() as i32).clamp(0, 255) as u8,
        light_x: light_x.clamp(-1.0, 1.0),
        light_y: light_y.clamp(-1.0, 1.0),
        contrast,
        outside_rgb: 0,
    }
}

#[inline]
fn read_packed_rgb(dib_bits: &[u8], offset: usize) -> i32 {
    let p = &dib_bits[offset..offset + 4];
    (i32::from(p[2]) << 16) | (i32::from(p[1]) << 8) | i32::from(p[0])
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
    let mut samples = [0i32; SAMPLE_GRID * SAMPLE_GRID];
    let div_i64 = i64::try_from(SAMPLE_GRID - 1).unwrap_or(7);

    for gy in 0..SAMPLE_GRID {
        let raw_y = i64::from(rect.sample_y)
            + (i64::from(rect.sample_h) - 1) * i64::try_from(gy).unwrap_or(0) / div_i64;
        let row_off = usize::try_from(raw_y.clamp(0, max_y)).unwrap_or(0) * stride;
        for gx in 0..SAMPLE_GRID {
            let raw_x = i64::from(rect.sample_x)
                + (i64::from(rect.sample_w) - 1) * i64::try_from(gx).unwrap_or(0) / div_i64;
            let col = usize::try_from(raw_x.clamp(0, max_x)).unwrap_or(0);
            samples[gy * SAMPLE_GRID + gx] = read_packed_rgb(dib_bits, row_off + col * 4);
        }
    }

    let mut out = analyze_backdrop_samples(&samples, 8, 8);
    let outside_x = (i64::from(rect.sample_x) + i64::from(rect.sample_w) / 2).clamp(0, max_x);
    let below_y = i64::from(rect.sample_y) + i64::from(rect.sample_h) + 16;
    let outside_y = if below_y >= 0 && below_y < i64::from(rect.src_h) {
        below_y
    } else {
        (i64::from(rect.sample_y) - 16).clamp(0, max_y)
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
