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
fn is_row_dark(pixels: &[u8], row_offset: usize, start_x: i32, end_x: i32) -> bool {
    let total = end_x - start_x;
    if total <= 0 {
        return false;
    }
    let sx_u = usize::try_from(start_x).unwrap_or(0);
    let ex_u = usize::try_from(end_x).unwrap_or(0);
    let Some(row) =
        pixels.get(row_offset + sx_u * BYTES_PER_PIXEL..row_offset + ex_u * BYTES_PER_PIXEL)
    else {
        return false;
    };
    let mut dark = 0i32;
    for px in row.as_chunks::<BYTES_PER_PIXEL>().0 {
        if px[0].max(px[1]).max(px[2]) < BLACK_THRESHOLD {
            dark += 1;
        }
    }
    (f64::from(dark) / f64::from(total)) > 0.85
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Sample pixel counts in artwork columns are small (< 1e6)"
)]
fn is_col_dark(pixels: &[u8], col_x: i32, stride: usize, y_span: (i32, i32)) -> bool {
    let (start_y, end_y) = y_span;
    let total = end_y - start_y;
    if total <= 0 {
        return false;
    }
    let col_off = usize::try_from(col_x).unwrap_or(0) * BYTES_PER_PIXEL;
    let row_start = usize::try_from(start_y).unwrap_or(0) * stride;
    let row_end = usize::try_from(end_y).unwrap_or(0) * stride;
    if col_off + 3 > stride {
        return false;
    }
    let Some(span) = pixels.get(row_start..row_end) else {
        return false;
    };
    let mut dark = 0i32;
    for row in span.chunks_exact(stride) {
        let px = &row[col_off..col_off + 3];
        if px[0].max(px[1]).max(px[2]) < BLACK_THRESHOLD {
            dark += 1;
        }
    }
    (f64::from(dark) / f64::from(total)) > 0.85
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
}
