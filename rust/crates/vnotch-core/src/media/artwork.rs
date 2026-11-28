//! Letterbox / border detection and centered square crop computation for media artwork.

/// Input pixel buffer descriptor for [`detect_content_bounds`].
#[derive(Debug, Clone, Copy)]
pub struct ArtworkBoundsInput<'a> {
    /// Raw pixel bytes (4 bytes per pixel, e.g. BGRA8 or RGBA8).
    pub pixels: &'a [u8],
    /// Image width in pixels.
    pub width: i32,
    /// Image height in pixels.
    pub height: i32,
    /// Byte stride per row (`>= width * 4`).
    pub stride: i32,
    /// Minimum difference/luminance threshold (`<= 0` defaults to `24`).
    pub threshold: i32,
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
    /// True when significant letterbox/pillarbox borders were trimmed.
    pub has_letterbox: bool,
}

/// Centered square crop metrics computed from a content rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SquareCropMetrics {
    /// Left X coordinate of the square crop.
    pub x: i32,
    /// Top Y coordinate of the square crop.
    pub y: i32,
    /// Side length of the square crop.
    pub size: i32,
}

const DEFAULT_THRESHOLD: u8 = 24;
const BYTES_PER_PIXEL: usize = 4;

/// Detects non-letterboxed content bounds from a 32bpp pixel buffer.
///
/// Falls back to full frame bounds `(0, 0, width, height)` when inputs are invalid,
/// uniform, or trimming would remove too little or collapse the image.
#[must_use]
pub fn detect_content_bounds(input: ArtworkBoundsInput<'_>) -> ArtworkBounds {
    let fallback = full_bounds(input.width.max(0), input.height.max(0));
    let Some(dims) = ValidDims::parse(input) else {
        return fallback;
    };
    let top = scan_top(input.pixels, dims);
    let bottom = scan_bottom(input.pixels, dims, top);
    let left = scan_left(input.pixels, dims, top..bottom);
    let right = scan_right(input.pixels, dims, top..bottom, left);
    validate_trimmed_bounds(dims, (left, top, right, bottom), fallback)
}

fn validate_trimmed_bounds(
    dims: ValidDims,
    box_edges: (usize, usize, usize, usize),
    fallback: ArtworkBounds,
) -> ArtworkBounds {
    let (left, top, right, bottom) = box_edges;
    if bottom <= top || right <= left {
        return fallback;
    }
    let content_w = right - left;
    let content_h = bottom - top;
    if content_w < dims.width / 4 || content_h < dims.height / 4 {
        return fallback;
    }
    let significant =
        top >= 2 || left >= 2 || (dims.height - bottom) >= 2 || (dims.width - right) >= 2;
    if !significant {
        return fallback;
    }
    ArtworkBounds {
        x: i32::try_from(left).unwrap_or(0),
        y: i32::try_from(top).unwrap_or(0),
        width: i32::try_from(content_w).unwrap_or(fallback.width),
        height: i32::try_from(content_h).unwrap_or(fallback.height),
        has_letterbox: true,
    }
}

/// Computes a centered square crop inside the given content rectangle.
#[must_use]
pub const fn compute_square_crop_metrics(
    content_x: i32,
    content_y: i32,
    content_width: i32,
    content_height: i32,
) -> SquareCropMetrics {
    if content_width <= 0 || content_height <= 0 {
        return SquareCropMetrics {
            x: 0,
            y: 0,
            size: 0,
        };
    }
    let size = if content_width < content_height {
        content_width
    } else {
        content_height
    };
    let x = content_x.saturating_add((content_width - size) / 2);
    let y = content_y.saturating_add((content_height - size) / 2);
    SquareCropMetrics { x, y, size }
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
    width: usize,
    height: usize,
    stride: usize,
    threshold: u8,
    bg_rgb: [u8; 3],
}

impl ValidDims {
    fn parse(input: ArtworkBoundsInput<'_>) -> Option<Self> {
        if input.width <= 0 || input.height <= 0 || input.stride <= 0 {
            return None;
        }
        let width = usize::try_from(input.width).ok()?;
        let height = usize::try_from(input.height).ok()?;
        let stride = usize::try_from(input.stride).ok()?;
        let min_stride = width.checked_mul(BYTES_PER_PIXEL)?;
        if stride < min_stride {
            return None;
        }
        let required = height
            .checked_sub(1)?
            .checked_mul(stride)?
            .checked_add(min_stride)?;
        if input.pixels.len() < required {
            return None;
        }
        let threshold = if input.threshold <= 0 {
            DEFAULT_THRESHOLD
        } else {
            u8::try_from(input.threshold.min(255)).unwrap_or(255)
        };
        let bg_rgb = [input.pixels[0], input.pixels[1], input.pixels[2]];
        Some(Self {
            width,
            height,
            stride,
            threshold,
            bg_rgb,
        })
    }
}

fn pixel_is_content(pixels: &[u8], dims: ValidDims, x: usize, y: usize) -> bool {
    let off = y * dims.stride + x * BYTES_PER_PIXEL;
    let Some(px) = pixels.get(off..off + BYTES_PER_PIXEL) else {
        return false;
    };
    let alpha = px[3];
    if alpha < 16 {
        return false;
    }
    let diff = px[0]
        .abs_diff(dims.bg_rgb[0])
        .max(px[1].abs_diff(dims.bg_rgb[1]))
        .max(px[2].abs_diff(dims.bg_rgb[2]));
    let lum = px[0].max(px[1]).max(px[2]);
    diff >= dims.threshold || lum >= dims.threshold.saturating_mul(2)
}

fn row_has_content(
    pixels: &[u8],
    dims: ValidDims,
    y: usize,
    x_range: core::ops::Range<usize>,
) -> bool {
    let span = x_range.end.saturating_sub(x_range.start);
    if span == 0 {
        return false;
    }
    let mut active = 0usize;
    let min_active = (span / 20).max(1);
    let step = (span / 64).max(1);
    let mut x = x_range.start;
    while x < x_range.end {
        if pixel_is_content(pixels, dims, x, y) {
            active += 1;
            if active >= min_active {
                return true;
            }
        }
        x += step;
    }
    false
}

fn col_has_content(
    pixels: &[u8],
    dims: ValidDims,
    x: usize,
    y_range: core::ops::Range<usize>,
) -> bool {
    let span = y_range.end.saturating_sub(y_range.start);
    if span == 0 {
        return false;
    }
    let mut active = 0usize;
    let min_active = (span / 20).max(1);
    let step = (span / 64).max(1);
    let mut y = y_range.start;
    while y < y_range.end {
        if pixel_is_content(pixels, dims, x, y) {
            active += 1;
            if active >= min_active {
                return true;
            }
        }
        y += step;
    }
    false
}

fn scan_top(pixels: &[u8], dims: ValidDims) -> usize {
    let mut y = 0usize;
    while y < dims.height && !row_has_content(pixels, dims, y, 0..dims.width) {
        y += 1;
    }
    y
}

fn scan_bottom(pixels: &[u8], dims: ValidDims, top: usize) -> usize {
    let mut y = dims.height;
    while y > top && !row_has_content(pixels, dims, y - 1, 0..dims.width) {
        y -= 1;
    }
    y
}

fn scan_left(pixels: &[u8], dims: ValidDims, y_range: core::ops::Range<usize>) -> usize {
    let mut x = 0usize;
    while x < dims.width && !col_has_content(pixels, dims, x, y_range.clone()) {
        x += 1;
    }
    x
}

fn scan_right(
    pixels: &[u8],
    dims: ValidDims,
    y_range: core::ops::Range<usize>,
    left: usize,
) -> usize {
    let mut x = dims.width;
    while x > left && !col_has_content(pixels, dims, x - 1, y_range.clone()) {
        x -= 1;
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_letterbox_and_computes_square_crop() {
        let w = 160i32;
        let h = 90i32;
        let stride = w * 4;
        let mut buf = vec![0u8; usize::try_from(h * stride).unwrap_or(0)];
        for y in 15..75 {
            for x in 20..140 {
                let off = usize::try_from(y * stride + x * 4).unwrap_or(0);
                buf[off] = 200;
                buf[off + 1] = 180;
                buf[off + 2] = 160;
                buf[off + 3] = 255;
            }
        }
        let bounds = detect_content_bounds(ArtworkBoundsInput {
            pixels: &buf,
            width: w,
            height: h,
            stride,
            threshold: 24,
        });
        assert!(bounds.has_letterbox);
        assert_eq!(bounds.y, 15);
        assert_eq!(bounds.height, 60);

        let crop = compute_square_crop_metrics(bounds.x, bounds.y, bounds.width, bounds.height);
        assert_eq!(crop.size, 60);
        assert_eq!(crop.y, 15);
        assert_eq!(crop.x, bounds.x + (bounds.width - 60) / 2);
    }

    #[test]
    fn invalid_or_empty_buffer_falls_back_safely() {
        let bounds = detect_content_bounds(ArtworkBoundsInput {
            pixels: &[],
            width: 100,
            height: 100,
            stride: 400,
            threshold: 24,
        });
        assert!(!bounds.has_letterbox);
        assert_eq!(bounds.width, 100);
        assert_eq!(bounds.height, 100);
    }
}
