//! Exact BGRA8 sliding-window horizontal and vertical box blur kernels.

#[cfg_attr(
    miri,
    allow(
        unused_imports,
        reason = "rayon parallel stripes run sequentially under Miri"
    )
)]
use rayon::prelude::*;

use crate::error::VnCoreError;

/// Maximum supported blur radius (`2^20`).
pub const MAX_RADIUS: i32 = 1 << 20;
/// Maximum supported image dimension (`2^24`).
pub const MAX_DIMENSION: i32 = 1 << 24;
const HORIZ_PAR_THRESHOLD_ROWS: usize = 64;
const HORIZ_PAR_THRESHOLD_PIXELS: usize = 65_536;
const HORIZ_PAR_STRIPE_ROWS: usize = 16;

/// Horizontal blur region parameters (`[y0, y1)` rows across width `w` BGRA8 frame).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HorizontalBlurRegion {
    /// Image width in pixels (`1..=MAX_DIMENSION`).
    pub w: i32,
    /// Blur radius in pixels (`0..=MAX_RADIUS`).
    pub radius: i32,
    /// Inclusive start row index (`0 <= y0 <= y1`).
    pub y0: i32,
    /// Exclusive end row index.
    pub y1: i32,
}

/// Vertical blur region parameters (`[x0, x1)` columns across `w x h` BGRA8 frame).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerticalBlurRegion {
    /// Image width in pixels (`1..=MAX_DIMENSION`).
    pub w: i32,
    /// Image height in pixels (`1..=MAX_DIMENSION`).
    pub h: i32,
    /// Blur radius in pixels (`0..=MAX_RADIUS`).
    pub radius: i32,
    /// Inclusive start pixel column (`0 <= x0 <= x1 <= w`).
    pub x0: i32,
    /// Exclusive end pixel column.
    pub x1: i32,
}

/// Exact reciprocal-multiplication byte divider (`sum / divisor`) for `0 <= sum <= 255 * divisor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExactByteAverage {
    divisor: u32,
    reciprocal: u64,
}

impl ExactByteAverage {
    /// Returns `(divisor, reciprocal)` for SIMD reciprocal multiplication kernels.
    #[must_use]
    pub const fn raw_parts(&self) -> (u32, u64) {
        (self.divisor, self.reciprocal)
    }

    /// Creates an exact byte divider for window width `d >= 1`.
    #[must_use]
    pub const fn new(d: i32) -> Self {
        let clamped = if d < 1 { 1 } else { d.cast_unsigned() };
        let divisor_u64 = clamped as u64;
        let reciprocal = (1u64 << 32).div_ceil(divisor_u64);
        Self {
            divisor: clamped,
            reciprocal,
        }
    }

    /// Divides `sum` by the configured window width and returns the truncated byte quotient.
    #[must_use]
    #[allow(
        clippy::cast_possible_truncation,
        reason = "quotient q <= 255 for valid BGRA window sums"
    )]
    pub const fn divide(&self, sum: i32) -> u8 {
        let u = if sum <= 0 { 0 } else { sum.cast_unsigned() };
        let mut q = ((u as u64).wrapping_mul(self.reciprocal) >> 32) as u32;
        if q.wrapping_mul(self.divisor) > u {
            q -= 1;
        }
        q as u8
    }
}

struct ValidHorizBounds {
    width: usize,
    row_bytes: usize,
    y_start: usize,
    y_end: usize,
    rad: usize,
    divisor: ExactByteAverage,
}

fn validate_horiz_args(
    src_len: usize,
    dst_len: usize,
    region: HorizontalBlurRegion,
) -> Result<ValidHorizBounds, VnCoreError> {
    if region.w <= 0
        || region.w > MAX_DIMENSION
        || !(0..=MAX_RADIUS).contains(&region.radius)
        || region.y0 < 0
        || region.y1 < region.y0
    {
        return Err(VnCoreError::InvalidArg(
            "invalid horizontal blur dimensions",
        ));
    }
    let width = usize::try_from(region.w).map_err(|_| VnCoreError::InvalidArg("width overflow"))?;
    let row_bytes = width
        .checked_mul(4)
        .ok_or(VnCoreError::InvalidArg("row byte overflow"))?;
    let y_start = usize::try_from(region.y0).unwrap_or(0);
    let y_end = usize::try_from(region.y1).unwrap_or(0);
    let min_bytes = y_end
        .checked_mul(row_bytes)
        .ok_or(VnCoreError::InvalidArg("buffer byte overflow"))?;
    if src_len < min_bytes || dst_len < min_bytes {
        return Err(VnCoreError::InvalidArg(
            "blur buffer smaller than y1 * w * 4",
        ));
    }
    Ok(ValidHorizBounds {
        width,
        row_bytes,
        y_start,
        y_end,
        rad: usize::try_from(region.radius).unwrap_or(0),
        divisor: ExactByteAverage::new(2 * region.radius + 1),
    })
}

const VERT_STACK_SUMS: usize = 1024;

fn init_row_sums(src_px: &[[u8; 4]], width: usize, rad: usize) -> [i32; 4] {
    let left_weight = i32::try_from(rad + 1).unwrap_or(MAX_RADIUS + 1);
    let p0 = src_px[0];
    let mut sums = [
        i32::from(p0[0]) * left_weight,
        i32::from(p0[1]) * left_weight,
        i32::from(p0[2]) * left_weight,
        i32::from(p0[3]) * left_weight,
    ];
    let interior_end = rad.min(width - 1);
    for px in &src_px[1..=interior_end] {
        for ch in 0..4 {
            sums[ch] += i32::from(px[ch]);
        }
    }
    if rad >= width {
        let right_weight = i32::try_from(rad - (width - 1)).unwrap_or(MAX_RADIUS);
        let pn = src_px[width - 1];
        for ch in 0..4 {
            sums[ch] += i32::from(pn[ch]) * right_weight;
        }
    }
    sums
}

#[inline]
fn write_px(dst: &mut [u8; 4], divisor: ExactByteAverage, sums: [i32; 4]) {
    dst[0] = divisor.divide(sums[0]);
    dst[1] = divisor.divide(sums[1]);
    dst[2] = divisor.divide(sums[2]);
    dst[3] = divisor.divide(sums[3]);
}

#[inline]
fn slide_sum_4(out_px: [u8; 4], in_px: [u8; 4], sums: &mut [i32; 4]) {
    for ch in 0..4 {
        sums[ch] += i32::from(in_px[ch]) - i32::from(out_px[ch]);
    }
}

fn blur_single_row(src_row: &[u8], dst_row: &mut [u8], bounds: &ValidHorizBounds) {
    let width = bounds.width;
    let rad = bounds.rad;
    let divisor = bounds.divisor;
    let (src_px, _) = src_row.as_chunks::<4>();
    let (dst_px, _) = dst_row.as_chunks_mut::<4>();
    let mut sums = init_row_sums(src_px, width, rad);

    let left_end = width.min(rad);
    let right_start = left_end.max(width.saturating_sub(rad + 1));
    let first = src_px[0];
    for (x, dst) in dst_px[..left_end].iter_mut().enumerate() {
        write_px(dst, divisor, sums);
        let in_x = (width - 1).min(x + 1 + rad);
        slide_sum_4(first, src_px[in_x], &mut sums);
    }
    if left_end < right_start {
        for ((dst, &out_px), &in_px) in dst_px[left_end..right_start]
            .iter_mut()
            .zip(&src_px[left_end - rad..right_start - rad])
            .zip(&src_px[(left_end + rad + 1)..=(right_start + rad)])
        {
            write_px(dst, divisor, sums);
            slide_sum_4(out_px, in_px, &mut sums);
        }
    }
    let last = src_px[width - 1];
    for (offset, dst) in dst_px[right_start..width].iter_mut().enumerate() {
        write_px(dst, divisor, sums);
        let out_x = (right_start + offset).saturating_sub(rad);
        slide_sum_4(src_px[out_x], last, &mut sums);
    }
}

/// Applies horizontal sliding-window box blur on BGRA8 rows `[y0, y1)`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` when dimensions, radius, or slice bounds are invalid.
pub fn box_blur_horizontal(
    src: &[u8],
    dst: &mut [u8],
    region: HorizontalBlurRegion,
) -> Result<(), VnCoreError> {
    let bounds = validate_horiz_args(src.len(), dst.len(), region)?;
    for y in bounds.y_start..bounds.y_end {
        let base = y * bounds.row_bytes;
        blur_single_row(
            &src[base..base + bounds.row_bytes],
            &mut dst[base..base + bounds.row_bytes],
            &bounds,
        );
    }
    Ok(())
}

/// Applies horizontal sliding-window box blur, using `rayon` 16-row stripes when `y1 - y0 >= 64`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` when dimensions, radius, or slice bounds are invalid.
pub fn box_blur_horizontal_parallel(
    src: &[u8],
    dst: &mut [u8],
    region: HorizontalBlurRegion,
) -> Result<(), VnCoreError> {
    let bounds = validate_horiz_args(src.len(), dst.len(), region)?;
    let rows = bounds.y_end - bounds.y_start;
    if rows == 0 {
        return Ok(());
    }
    #[cfg(not(miri))]
    if rows >= HORIZ_PAR_THRESHOLD_ROWS
        && rows.saturating_mul(bounds.width) >= HORIZ_PAR_THRESHOLD_PIXELS
    {
        let start_byte = bounds.y_start * bounds.row_bytes;
        let end_byte = bounds.y_end * bounds.row_bytes;
        let stripe_bytes = HORIZ_PAR_STRIPE_ROWS * bounds.row_bytes;
        dst[start_byte..end_byte]
            .par_chunks_mut(stripe_bytes)
            .enumerate()
            .for_each(|(stripe_idx, dst_stripe)| {
                let src_offset = start_byte + stripe_idx * stripe_bytes;
                let src_stripe = &src[src_offset..src_offset + dst_stripe.len()];
                for (src_row, dst_row) in src_stripe
                    .chunks_exact(bounds.row_bytes)
                    .zip(dst_stripe.chunks_exact_mut(bounds.row_bytes))
                {
                    blur_single_row(src_row, dst_row, &bounds);
                }
            });
        return Ok(());
    }
    let _ = (
        HORIZ_PAR_THRESHOLD_ROWS,
        HORIZ_PAR_THRESHOLD_PIXELS,
        HORIZ_PAR_STRIPE_ROWS,
    );
    box_blur_horizontal(src, dst, region)
}

struct ValidVertBounds {
    height: usize,
    stride: usize,
    radius: i32,
    col_start: usize,
    col_end: usize,
    divisor: ExactByteAverage,
}

fn validate_vert_args(
    src_len: usize,
    dst_len: usize,
    region: VerticalBlurRegion,
) -> Result<ValidVertBounds, VnCoreError> {
    if region.w <= 0
        || region.w > MAX_DIMENSION
        || region.h <= 0
        || region.h > MAX_DIMENSION
        || !(0..=MAX_RADIUS).contains(&region.radius)
        || region.x0 < 0
        || region.x1 < region.x0
        || region.x1 > region.w
    {
        return Err(VnCoreError::InvalidArg("invalid vertical blur dimensions"));
    }
    let width = usize::try_from(region.w).map_err(|_| VnCoreError::InvalidArg("width overflow"))?;
    let height =
        usize::try_from(region.h).map_err(|_| VnCoreError::InvalidArg("height overflow"))?;
    let stride = width
        .checked_mul(4)
        .ok_or(VnCoreError::InvalidArg("stride overflow"))?;
    let total_bytes = height
        .checked_mul(stride)
        .ok_or(VnCoreError::InvalidArg("frame byte overflow"))?;
    if src_len < total_bytes || dst_len < total_bytes {
        return Err(VnCoreError::InvalidArg(
            "blur buffer smaller than h * w * 4",
        ));
    }
    Ok(ValidVertBounds {
        height,
        stride,
        radius: region.radius,
        col_start: usize::try_from(region.x0).unwrap_or(0) * 4,
        col_end: usize::try_from(region.x1).unwrap_or(0) * 4,
        divisor: ExactByteAverage::new(2 * region.radius + 1),
    })
}

/// Applies vertical sliding-window box blur on BGRA8 pixel columns `[x0, x1)`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` when dimensions, radius, or slice bounds are invalid.
pub fn box_blur_vertical(
    src: &[u8],
    dst: &mut [u8],
    region: VerticalBlurRegion,
) -> Result<(), VnCoreError> {
    let b = validate_vert_args(src.len(), dst.len(), region)?;
    let mut stack_buf = [0i32; VERT_STACK_SUMS];
    let mut strip_start = b.col_start;
    while strip_start < b.col_end {
        let strip_end = (strip_start + VERT_STACK_SUMS).min(b.col_end);
        let strip_b = ValidVertBounds {
            col_start: strip_start,
            col_end: strip_end,
            ..b
        };
        let col_sums = &mut stack_buf[..strip_end - strip_start];
        init_vert_col_sums(src, &strip_b, col_sums);
        run_vert_rows(src, dst, &strip_b, col_sums);
        strip_start = strip_end;
    }
    Ok(())
}

fn init_vert_col_sums(src: &[u8], b: &ValidVertBounds, col_sums: &mut [i32]) {
    let rad = usize::try_from(b.radius).unwrap_or(0);
    let top_weight = i32::try_from(rad + 1).unwrap_or(MAX_RADIUS + 1);
    let row0 = &src[b.col_start..b.col_end];
    for (sum, &px) in col_sums.iter_mut().zip(row0) {
        *sum = i32::from(px) * top_weight;
    }
    for sy in 1..=rad.min(b.height - 1) {
        let row = &src[sy * b.stride + b.col_start..sy * b.stride + b.col_end];
        for (sum, &px) in col_sums.iter_mut().zip(row) {
            *sum += i32::from(px);
        }
    }
    if rad >= b.height {
        let bottom_weight = i32::try_from(rad - (b.height - 1)).unwrap_or(MAX_RADIUS);
        let last =
            &src[(b.height - 1) * b.stride + b.col_start..(b.height - 1) * b.stride + b.col_end];
        for (sum, &px) in col_sums.iter_mut().zip(last) {
            *sum += i32::from(px) * bottom_weight;
        }
    }
}

fn run_vert_rows(src: &[u8], dst: &mut [u8], b: &ValidVertBounds, col_sums: &mut [i32]) {
    let rad = usize::try_from(b.radius).unwrap_or(0);
    for y in 0..b.height {
        let dst_row = &mut dst[y * b.stride + b.col_start..y * b.stride + b.col_end];
        let in_y = (b.height - 1).min(y + rad + 1);
        let out_y = y.saturating_sub(rad);
        let in_row = &src[in_y * b.stride + b.col_start..in_y * b.stride + b.col_end];
        let out_row = &src[out_y * b.stride + b.col_start..out_y * b.stride + b.col_end];
        for (((d, sum), &inp), &outp) in dst_row
            .iter_mut()
            .zip(col_sums.iter_mut())
            .zip(in_row)
            .zip(out_row)
        {
            *d = b.divisor.divide(*sum);
            *sum += i32::from(inp) - i32::from(outp);
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::glass::miri_safe_proptest_config;

    #[test]
    fn exact_byte_average_matches_integer_division_across_boundary_windows() {
        for window in [1, 3, 17, 4097] {
            let avg = ExactByteAverage::new(window);
            let mut sum = 0;
            while sum <= 255 * window {
                let expected = u8::try_from(sum / window).unwrap();
                assert_eq!(avg.divide(sum), expected, "window={window} sum={sum}");
                sum += 17;
            }
        }
    }

    #[test]
    fn blur_validates_bounds_and_empty_stripes() {
        let px = [10u8; 16];
        let mut out = [0u8; 16];
        let h_empty = HorizontalBlurRegion {
            w: 2,
            radius: 1,
            y0: 1,
            y1: 1,
        };
        let v_empty = VerticalBlurRegion {
            w: 2,
            h: 2,
            radius: 1,
            x0: 1,
            x1: 1,
        };
        assert!(box_blur_horizontal(&px, &mut out, h_empty).is_ok());
        assert!(box_blur_vertical(&px, &mut out, v_empty).is_ok());
        let bad_h = [
            (0, 1, 0, 2),
            (2, -1, 0, 2),
            (2, MAX_RADIUS + 1, 0, 2),
            (2, 1, 2, 1),
        ];
        for (w, radius, y0, y1) in bad_h {
            let region = HorizontalBlurRegion { w, radius, y0, y1 };
            assert!(box_blur_horizontal(&px, &mut out, region).is_err());
        }
        let bad_v = VerticalBlurRegion {
            w: 2,
            h: 2,
            radius: 1,
            x0: 0,
            x1: 3,
        };
        assert!(box_blur_vertical(&px, &mut out, bad_v).is_err());
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn uniform_image_blur_is_identity(
            b in any::<u8>(),
            g in any::<u8>(),
            r in any::<u8>(),
            a in any::<u8>(),
            w in 1i32..=12,
            h in 1i32..=8,
            radius in 0i32..=6,
        ) {
            let n = usize::try_from(w * h).unwrap();
            let mut src = Vec::with_capacity(n * 4);
            for _ in 0..n {
                src.extend_from_slice(&[b, g, r, a]);
            }
            let mut mid = vec![0u8; n * 4];
            let mut dst = vec![0u8; n * 4];
            box_blur_horizontal(&src, &mut mid, HorizontalBlurRegion { w, radius, y0: 0, y1: h }).unwrap();
            box_blur_vertical(&mid, &mut dst, VerticalBlurRegion { w, h, radius, x0: 0, x1: w }).unwrap();
            prop_assert_eq!(dst, src);
        }
    }
}
