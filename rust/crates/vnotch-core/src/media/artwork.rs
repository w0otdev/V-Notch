//! Letterbox / border detection and centered square crop computation for media artwork.

use crate::VnCoreError;

const BLACK_THRESHOLD: u8 = 25;
const BYTES_PER_PIXEL: usize = 4;

/// Input pixel buffer descriptor for [`detect_content_bounds`] matching `MediaArtworkService.cpp`.
#[derive(Debug, Clone, Copy)]
pub struct ArtworkBoundsInput<'a> {
    /// Raw pixel bytes (32bpp BGRA/RGBA).
    pub pixels: &'a [u8],
    /// Byte stride per sampled row (`>= sw * 4`).
    pub stride: i32,
    /// Sampled pixel buffer width.
    pub sw: i32,
    /// Sampled pixel buffer height.
    pub sh: i32,
    /// Target artwork width in pixels.
    pub width: i32,
    /// Target artwork height in pixels.
    pub height: i32,
    /// Horizontal sample-to-target scale factor (`sw / width`).
    pub scale_x: f64,
    /// Vertical sample-to-target scale factor (`sh / height`).
    pub scale_y: f64,
}

impl<'a> ArtworkBoundsInput<'a> {
    /// Convenience constructor for unscaled `1:1` pixel buffers (`sw == width`, `sh == height`).
    #[must_use]
    pub const fn unscaled(pixels: &'a [u8], width: i32, height: i32, stride: i32) -> Self {
        Self {
            pixels,
            stride,
            sw: width,
            sh: height,
            width,
            height,
            scale_x: 1.0,
            scale_y: 1.0,
        }
    }
}

/// Detected content rectangle inside an artwork frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArtworkBounds {
    /// Left X coordinate in pixels.
    pub x: i32,
    /// Top Y coordinate in pixels.
    pub y: i32,
    /// Content width in pixels.
    pub width: i32,
    /// Content height in pixels.
    pub height: i32,
    /// True when letterbox/pillarbox dark bars were trimmed.
    pub has_letterbox: bool,
}

/// Centered square crop metrics computed from a target frame (`MediaArtworkService.cpp`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SquareCropMetrics {
    /// Source aspect ratio (`width as f64 / height as f64`).
    pub aspect: f64,
    /// Side length of the square crop.
    pub size: i32,
    /// Left X offset of the square crop.
    pub x: i32,
    /// Top Y offset of the square crop.
    pub y: i32,
}

/// Validates inputs and detects dark letterbox/pillarbox bars using `MediaArtworkService.cpp` rules.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if dimensions, stride, buffer size, or scale factors are invalid.
pub fn detect_content_bounds_checked(
    input: ArtworkBoundsInput<'_>,
) -> Result<ArtworkBounds, VnCoreError> {
    let dims = ValidDims::parse(input)?;
    let top_bar = scan_top_bar(input.pixels, dims);
    let bottom_bar = scan_bottom_bar(input.pixels, dims);
    let left_bar = scan_left_bar(input.pixels, dims);
    let right_bar = scan_right_bar(input.pixels, dims);

    let (max_w, max_h) = (f64::from(dims.width), f64::from(dims.height));
    let content_x = cast_scaled(top_or_edge(left_bar, dims.scale_x, max_w));
    let content_y = cast_scaled(top_or_edge(top_bar, dims.scale_y, max_h));
    let right_cut = cast_scaled(top_or_edge(right_bar, dims.scale_x, max_w));
    let bottom_cut = cast_scaled(top_or_edge(bottom_bar, dims.scale_y, max_h));
    let content_w = dims.width - content_x - right_cut;
    let content_h = dims.height - content_y - bottom_cut;

    if content_w < dims.width / 2 || content_h < dims.height / 2 {
        return Ok(full_bounds(dims.width, dims.height));
    }
    let trimmed =
        content_x > 0 || content_y > 0 || content_w < dims.width || content_h < dims.height;
    Ok(ArtworkBounds {
        x: content_x,
        y: content_y,
        width: content_w,
        height: content_h,
        has_letterbox: trimmed,
    })
}

/// Detects non-letterboxed content bounds, falling back to full bounds on invalid inputs.
#[must_use]
pub fn detect_content_bounds(input: ArtworkBoundsInput<'_>) -> ArtworkBounds {
    detect_content_bounds_checked(input)
        .unwrap_or_else(|_| full_bounds(input.width.max(0), input.height.max(0)))
}

/// Detects Spotify Desktop's `300x300` SMTC logo card and returns clean inner cover bounds.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if dimensions, stride, buffer size, or scale factors are invalid.
pub fn detect_spotify_smtc_cover_bounds(
    input: ArtworkBoundsInput<'_>,
) -> Result<Option<ArtworkBounds>, VnCoreError> {
    let dims = ValidDims::parse(input)?;
    let aspect = f64::from(dims.width) / f64::from(dims.height);
    if dims.width < 64 || dims.height < 64 || !(0.95..=1.05).contains(&aspect) {
        return Ok(None);
    }
    if !has_spotify_smtc_card_signature(input.pixels, dims) {
        return Ok(None);
    }
    Ok(Some(compute_spotify_cover_bounds(dims)))
}

/// Computes centered square crop metrics (`zoom = 1.0` for `aspect in [0.9, 1.1]`, else `0.97`).
#[must_use]
pub fn compute_square_crop_metrics(width: i32, height: i32) -> SquareCropMetrics {
    if width <= 0 || height <= 0 {
        return SquareCropMetrics {
            aspect: 0.0,
            size: 0,
            x: 0,
            y: 0,
        };
    }
    let aspect = f64::from(width) / f64::from(height);
    let zoom = if (0.9..=1.1).contains(&aspect) {
        1.0
    } else {
        0.97
    };
    let min_dim = f64::from(width.min(height));
    #[allow(
        clippy::cast_possible_truncation,
        reason = "min_dim is positive and zoom <= 1.0 so product fits in i32"
    )]
    let size = (min_dim * zoom) as i32;
    let x = (width - size) / 2;
    let y = (height - size) / 2;
    SquareCropMetrics { aspect, size, x, y }
}

fn top_or_edge(bar: i32, scale: f64, max_dim: f64) -> f64 {
    (f64::from(bar) / scale).clamp(0.0, max_dim)
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Clamped non-negative double within [0, i32::MAX]"
)]
const fn cast_scaled(v: f64) -> i32 {
    v as i32
}

const fn full_bounds(width: i32, height: i32) -> ArtworkBounds {
    ArtworkBounds {
        x: 0,
        y: 0,
        width,
        height,
        has_letterbox: false,
    }
}

#[derive(Clone, Copy)]
struct ValidDims {
    stride: usize,
    sw: i32,
    sh: i32,
    width: i32,
    height: i32,
    scale_x: f64,
    scale_y: f64,
}

impl ValidDims {
    fn parse(input: ArtworkBoundsInput<'_>) -> Result<Self, VnCoreError> {
        let valid_scalars = input.sw >= 4
            && input.sh >= 4
            && input.width > 0
            && input.height > 0
            && input.stride > 0
            && i64::from(input.stride) >= i64::from(input.sw) * 4
            && i64::try_from(input.pixels.len())
                .is_ok_and(|n| n >= i64::from(input.sh) * i64::from(input.stride))
            && input.scale_x.is_finite()
            && input.scale_x > 0.0
            && input.scale_y.is_finite()
            && input.scale_y > 0.0;
        if !valid_scalars {
            return Err(VnCoreError::InvalidArg("invalid artwork bounds input"));
        }
        let stride =
            usize::try_from(input.stride).map_err(|_| VnCoreError::InvalidArg("stride"))?;
        Ok(Self {
            stride,
            sw: input.sw,
            sh: input.sh,
            width: input.width,
            height: input.height,
            scale_x: input.scale_x,
            scale_y: input.scale_y,
        })
    }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Sample pixel counts in artwork rows are small (< 1e6)"
)]
fn row_dark_ratio(
    pixels: &[u8],
    row_offset: usize,
    x_span: (i32, i32),
    max_rgb_inclusive: u8,
) -> f64 {
    let total = x_span.1 - x_span.0;
    if total <= 0 {
        return 0.0;
    }
    let sx_u = usize::try_from(x_span.0).unwrap_or(0);
    let ex_u = usize::try_from(x_span.1).unwrap_or(0);
    let Some(row) =
        pixels.get(row_offset + sx_u * BYTES_PER_PIXEL..row_offset + ex_u * BYTES_PER_PIXEL)
    else {
        return 0.0;
    };
    let dark = row
        .as_chunks::<BYTES_PER_PIXEL>()
        .0
        .iter()
        .filter(|px| px[0].max(px[1]).max(px[2]) <= max_rgb_inclusive)
        .count();
    let dark_i32 = i32::try_from(dark).unwrap_or(i32::MAX);
    f64::from(dark_i32) / f64::from(total)
}

fn is_row_dark(pixels: &[u8], row_offset: usize, start_x: i32, end_x: i32) -> bool {
    row_dark_ratio(pixels, row_offset, (start_x, end_x), BLACK_THRESHOLD - 1) > 0.85
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Sample pixel counts in artwork columns are small (< 1e6)"
)]
fn col_dark_ratio(
    pixels: &[u8],
    (col_x, stride): (i32, usize),
    y_span: (i32, i32),
    max_rgb_inclusive: u8,
) -> f64 {
    let (start_y, end_y) = y_span;
    let total = end_y - start_y;
    if total <= 0 {
        return 0.0;
    }
    let col_off = usize::try_from(col_x).unwrap_or(0) * BYTES_PER_PIXEL;
    let row_start = usize::try_from(start_y).unwrap_or(0) * stride;
    let row_end = usize::try_from(end_y).unwrap_or(0) * stride;
    if col_off + 3 > stride {
        return 0.0;
    }
    let Some(span) = pixels.get(row_start..row_end) else {
        return 0.0;
    };
    let dark = span
        .chunks_exact(stride)
        .filter(|row| {
            let px = &row[col_off..col_off + 3];
            px[0].max(px[1]).max(px[2]) <= max_rgb_inclusive
        })
        .count();
    let dark_i32 = i32::try_from(dark).unwrap_or(i32::MAX);
    f64::from(dark_i32) / f64::from(total)
}

fn is_col_dark(pixels: &[u8], col_x: i32, stride: usize, y_span: (i32, i32)) -> bool {
    col_dark_ratio(pixels, (col_x, stride), y_span, BLACK_THRESHOLD - 1) > 0.85
}

const fn pct_dim(dim: i32, num: i32) -> i32 {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Percentage <= 100 of positive i32 dim fits in i32"
    )]
    {
        ((dim as i64 * num as i64 + 50) / 100) as i32
    }
}

fn rgb_at(pixels: &[u8], dims: ValidDims, x: i32, y: i32) -> Option<[u8; 3]> {
    let xu = usize::try_from(x).ok()?;
    let yu = usize::try_from(y).ok()?;
    let off = yu
        .checked_mul(dims.stride)?
        .checked_add(xu * BYTES_PER_PIXEL)?;
    let px = pixels.get(off..off + 3)?;
    Some([px[0], px[1], px[2]])
}

fn l1_rgb_diff(a: [u8; 3], b: [u8; 3]) -> i32 {
    (i32::from(a[0]) - i32::from(b[0])).abs()
        + (i32::from(a[1]) - i32::from(b[1])).abs()
        + (i32::from(a[2]) - i32::from(b[2])).abs()
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Sample rect pixel counts are small (< 1e6)"
)]
fn region_luma_and_smoothness(
    pixels: &[u8],
    dims: ValidDims,
    x_span: (i32, i32),
    y_span: (i32, i32),
) -> (f64, f64) {
    let (sx, ex) = (x_span.0.max(0), x_span.1.min(dims.sw));
    let (sy, ey) = (y_span.0.max(0), y_span.1.min(dims.sh));
    let (mut luma_sum, mut count, mut adj_sum, mut adj_cnt) = (0i64, 0i64, 0i64, 0i64);
    for y in sy..ey {
        for x in sx..ex {
            let Some(px) = rgb_at(pixels, dims, x, y) else {
                continue;
            };
            luma_sum += i64::from(px[0]) + i64::from(px[1]) + i64::from(px[2]);
            count += 1;
            if x + 1 < ex
                && let Some(r) = rgb_at(pixels, dims, x + 1, y)
            {
                adj_sum += i64::from(l1_rgb_diff(px, r));
                adj_cnt += 1;
            }
            if y + 1 < ey
                && let Some(d) = rgb_at(pixels, dims, x, y + 1)
            {
                adj_sum += i64::from(l1_rgb_diff(px, d));
                adj_cnt += 1;
            }
        }
    }
    let luma = if count > 0 {
        (luma_sum as f64) / (3.0 * count as f64)
    } else {
        0.0
    };
    let adj = if adj_cnt > 0 {
        (adj_sum as f64) / (3.0 * adj_cnt as f64)
    } else {
        0.0
    };
    (luma, adj)
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Sample rect pixel counts are small (< 1e6)"
)]
fn bottom_logo_fractions(pixels: &[u8], dims: ValidDims, corner_mean_luma: f64) -> (f64, f64) {
    let (sx, ex) = (pct_dim(dims.sw, 18), pct_dim(dims.sw, 82));
    let (sy, ey) = (pct_dim(dims.sh, 78), pct_dim(dims.sh, 97));
    let bright_thresh = (corner_mean_luma + 35.0).max(95.0);
    let backdrop_ceil = corner_mean_luma + 45.0;
    let (mut total, mut logo, mut backdrop) = (0i32, 0i32, 0i32);
    for y in sy..ey {
        for x in sx..ex {
            let Some(px) = rgb_at(pixels, dims, x, y) else {
                continue;
            };
            total += 1;
            let max_c = px[0].max(px[1]).max(px[2]);
            let min_c = px[0].min(px[1]).min(px[2]);
            let luma = f64::from(i32::from(px[0]) + i32::from(px[1]) + i32::from(px[2])) / 3.0;
            if f64::from(max_c) >= bright_thresh && (max_c - min_c) <= 42 {
                logo += 1;
            }
            if luma <= backdrop_ceil {
                backdrop += 1;
            }
        }
    }
    if total <= 0 {
        return (0.0, 0.0);
    }
    (
        f64::from(logo) / f64::from(total),
        f64::from(backdrop) / f64::from(total),
    )
}

fn has_spotify_smtc_card_signature(pixels: &[u8], dims: ValidDims) -> bool {
    let y_upper = (pct_dim(dims.sh, 6), pct_dim(dims.sh, 74));
    let y_bot = (pct_dim(dims.sh, 78), pct_dim(dims.sh, 97));
    let (_, l_diff) = region_luma_and_smoothness(pixels, dims, (0, pct_dim(dims.sw, 13)), y_upper);
    let (_, r_diff) =
        region_luma_and_smoothness(pixels, dims, (pct_dim(dims.sw, 87), dims.sw), y_upper);
    let (_, t_diff) = region_luma_and_smoothness(
        pixels,
        dims,
        (pct_dim(dims.sw, 16), pct_dim(dims.sw, 84)),
        (0, pct_dim(dims.sh, 7)),
    );
    let (left_bot_luma, left_bot_diff) =
        region_luma_and_smoothness(pixels, dims, (0, pct_dim(dims.sw, 14)), y_bot);
    let (right_bot_luma, right_bot_diff) =
        region_luma_and_smoothness(pixels, dims, (pct_dim(dims.sw, 86), dims.sw), y_bot);
    if l_diff
        .max(r_diff)
        .max(t_diff)
        .max(left_bot_diff)
        .max(right_bot_diff)
        > 18.0
    {
        return false;
    }
    let corner_luma = f64::midpoint(left_bot_luma, right_bot_luma);
    if corner_luma > 185.0 {
        return false;
    }
    let (logo_frac, backdrop_frac) = bottom_logo_fractions(pixels, dims, corner_luma);
    (0.02..=0.55).contains(&logo_frac)
        && backdrop_frac >= 0.30
        && has_spotify_cover_edges(pixels, dims)
}

// Album titles on a dark background can resemble the footer. Require an inset
// square with aligned colour transitions along at least two of its sides.
fn has_spotify_cover_edges(pixels: &[u8], dims: ValidDims) -> bool {
    let edges = [(true, 17), (true, 83), (false, 10), (false, 76)];
    let mut found = 0;
    for (vertical, edge) in edges {
        let mut hits = 0;
        for along in (24..=68).step_by(4) {
            let sample = |cross| {
                let (x, y) = if vertical {
                    (cross, along)
                } else {
                    (along, cross)
                };
                rgb_at(pixels, dims, pct_dim(dims.sw, x), pct_dim(dims.sh, y))
            };
            if let (Some(a), Some(b)) = (sample(edge - 3), sample(edge + 3))
                && l1_rgb_diff(a, b) >= 24
            {
                hits += 1;
            }
        }
        if hits >= 6 {
            found += 1;
        }
    }
    found >= 2
}

fn compute_spotify_cover_bounds(dims: ValidDims) -> ArtworkBounds {
    let x = pct_dim(dims.width, 17).clamp(0, dims.width - 1);
    let y = pct_dim(dims.height, 10).clamp(0, dims.height - 1);
    let size = pct_dim(dims.width.min(dims.height), 66)
        .max(1)
        .min(dims.width - x)
        .min(dims.height - y);
    ArtworkBounds {
        x,
        y,
        width: size,
        height: size,
        has_letterbox: true,
    }
}

fn scan_top_bar(pixels: &[u8], dims: ValidDims) -> i32 {
    let mut top = 0;
    let (sx, ex) = (dims.sw / 4, (dims.sw * 3) / 4);
    for y in 0..(dims.sh / 3) {
        let off = usize::try_from(y).unwrap_or(0) * dims.stride;
        if is_row_dark(pixels, off, sx, ex) {
            top = y + 1;
        } else {
            break;
        }
    }
    top
}

fn scan_bottom_bar(pixels: &[u8], dims: ValidDims) -> i32 {
    let mut bottom = 0;
    let (sx, ex) = (dims.sw / 4, (dims.sw * 3) / 4);
    let min_y = (dims.sh * 2) / 3;
    let mut y = dims.sh - 1;
    while y >= min_y {
        let off = usize::try_from(y).unwrap_or(0) * dims.stride;
        if is_row_dark(pixels, off, sx, ex) {
            bottom += 1;
        } else {
            break;
        }
        y -= 1;
    }
    bottom
}

fn scan_left_bar(pixels: &[u8], dims: ValidDims) -> i32 {
    let mut left = 0;
    let y_span = (dims.sh / 4, (dims.sh * 3) / 4);
    for x in 0..(dims.sw / 3) {
        if is_col_dark(pixels, x, dims.stride, y_span) {
            left = x + 1;
        } else {
            break;
        }
    }
    left
}

fn scan_right_bar(pixels: &[u8], dims: ValidDims) -> i32 {
    let mut right = 0;
    let y_span = (dims.sh / 4, (dims.sh * 3) / 4);
    let min_x = (dims.sw * 2) / 3;
    let mut x = dims.sw - 1;
    while x >= min_x {
        if is_col_dark(pixels, x, dims.stride, y_span) {
            right += 1;
        } else {
            break;
        }
        x -= 1;
    }
    right
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_dark_letterbox_bars_and_square_crop_zoom() {
        let (w, h) = (160i32, 90i32);
        let stride = w * 4;
        let mut buf = vec![0u8; usize::try_from(h * stride).unwrap_or(0)];
        for y in 15..75 {
            for x in 0..w {
                let off = usize::try_from(y * stride + x * 4).unwrap_or(0);
                buf[off..off + 4].copy_from_slice(&[200, 180, 160, 255]);
            }
        }
        let bounds = detect_content_bounds(ArtworkBoundsInput::unscaled(&buf, w, h, stride));
        assert!(bounds.has_letterbox);
        assert_eq!(
            (bounds.x, bounds.y, bounds.width, bounds.height),
            (0, 15, 160, 60)
        );

        let crop16x9 = compute_square_crop_metrics(1920, 1080);
        assert_eq!(crop16x9.size, 1047); // floor(1080 * 0.97)
        let crop_sq = compute_square_crop_metrics(500, 500);
        assert_eq!(crop_sq.size, 500);
    }

    #[test]
    fn invalid_or_empty_buffer_returns_invalid_arg() {
        let res = detect_content_bounds_checked(ArtworkBoundsInput::unscaled(&[], 100, 100, 400));
        assert!(res.is_err());
    }

    fn make_spotify_smtc_sample(backdrop_rgba: [u8; 4], cover_rgba: [u8; 4]) -> Vec<u8> {
        let (sw, stride) = (64usize, 64 * 4usize);
        let mut buf = vec![0u8; sw * stride];
        for px in buf.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&backdrop_rgba);
        }
        for y in 6..49 {
            for x in 10..54 {
                let off = y * stride + x * 4;
                buf[off..off + 4].copy_from_slice(&cover_rgba);
            }
        }
        for y in 52..59 {
            for x in 17..47 {
                let off = y * stride + x * 4;
                buf[off..off + 4].copy_from_slice(&[245, 245, 245, 255]);
            }
        }
        buf
    }

    #[test]
    fn detects_spotify_smtc_card_with_blurred_halo_and_dark_backdrop() {
        let halo_card = make_spotify_smtc_sample([96, 88, 92, 255], [20, 20, 210, 255]);
        let input = ArtworkBoundsInput {
            pixels: &halo_card,
            stride: 64 * 4,
            sw: 64,
            sh: 64,
            width: 300,
            height: 300,
            scale_x: 64.0 / 300.0,
            scale_y: 64.0 / 300.0,
        };
        let bounds = detect_spotify_smtc_cover_bounds(input).ok().flatten();
        assert_eq!(
            bounds,
            Some(ArtworkBounds {
                x: 51,
                y: 30,
                width: 198,
                height: 198,
                has_letterbox: true,
            })
        );

        let dark_card = make_spotify_smtc_sample([8, 8, 8, 255], [18, 18, 18, 255]);
        let dark_in = ArtworkBoundsInput {
            pixels: &dark_card,
            ..input
        };
        assert_eq!(
            detect_spotify_smtc_cover_bounds(dark_in).ok().flatten(),
            bounds
        );
    }

    #[test]
    fn spotify_footer_alone_does_not_justify_zooming_an_album() {
        let card = make_spotify_smtc_sample([20, 20, 20, 255], [20, 20, 20, 255]);
        let input = ArtworkBoundsInput::unscaled(&card, 64, 64, 256);
        assert_eq!(detect_spotify_smtc_cover_bounds(input).ok(), Some(None));
    }

    #[test]
    fn skips_spotify_cover_crop_for_clean_squares_and_widescreen() {
        let mut clean = vec![0u8; 64 * 64 * 4];
        for px in clean.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&[40, 120, 200, 255]);
        }
        let clean_in = ArtworkBoundsInput {
            pixels: &clean,
            stride: 64 * 4,
            sw: 64,
            sh: 64,
            width: 300,
            height: 300,
            scale_x: 64.0 / 300.0,
            scale_y: 64.0 / 300.0,
        };
        assert_eq!(detect_spotify_smtc_cover_bounds(clean_in).ok(), Some(None));

        let all_black = vec![0u8; 64 * 64 * 4];
        let black_in = ArtworkBoundsInput {
            pixels: &all_black,
            ..clean_in
        };
        assert_eq!(detect_spotify_smtc_cover_bounds(black_in).ok(), Some(None));

        let wide_in = ArtworkBoundsInput {
            width: 1280,
            height: 720,
            scale_x: 64.0 / 1280.0,
            scale_y: 64.0 / 720.0,
            ..clean_in
        };
        assert_eq!(detect_spotify_smtc_cover_bounds(wide_in).ok(), Some(None));
    }
}
