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

/// Fast branchless exact divider for valid BGRA8 sliding-window sums (`0 <= sum <= 255 * d`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FastByteDiv {
    /// For `1 <= d <= 256` (`radius <= 127`): `(sum * recip24) >> 24` is overflow-free in `u32`
    /// and exact for all `0 <= sum <= 255 * d`.
    Shift24(u32),
    /// For `257 <= d <= 2 * MAX_RADIUS + 1`: `((sum as u64) * recip52) >> 52` is overflow-free
    /// in `u64` and exact for all `0 <= sum <= 255 * d`.
    Shift52(u64),
}

impl FastByteDiv {
    #[inline]
    const fn new(d: u32) -> Self {
        let clamped = if d == 0 { 1 } else { d };
        if clamped <= 256 {
            Self::Shift24((1u32 << 24).div_ceil(clamped))
        } else {
            Self::Shift52((1u64 << 52).div_ceil(clamped as u64))
        }
    }

    #[inline]
    #[allow(
        clippy::cast_possible_truncation,
        reason = "quotient <= 255 for all valid BGRA window sums"
    )]
    const fn div24(sum: u32, recip24: u32) -> u8 {
        (sum.wrapping_mul(recip24) >> 24) as u8
    }

    #[inline]
    #[allow(
        clippy::cast_possible_truncation,
        reason = "quotient <= 255 for all valid BGRA window sums"
    )]
    const fn div52(sum: u32, recip52: u64) -> u8 {
        ((sum as u64).wrapping_mul(recip52) >> 52) as u8
    }
}

struct ValidHorizBounds {
    width: usize,
    row_bytes: usize,
    y_start: usize,
    y_end: usize,
    rad: usize,
    fast_div: FastByteDiv,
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
    let d = (2 * region.radius + 1).cast_unsigned();
    Ok(ValidHorizBounds {
        width,
        row_bytes,
        y_start,
        y_end,
        rad: usize::try_from(region.radius).unwrap_or(0),
        fast_div: FastByteDiv::new(d),
    })
}

const VERT_STACK_SUMS: usize = 1024;

fn init_row_sums(src_px: &[[u8; 4]], width: usize, rad: usize) -> [u32; 4] {
    let left_weight = u32::try_from(rad + 1).unwrap_or(MAX_RADIUS.cast_unsigned() + 1);
    let p0 = src_px[0];
    let mut sums = [
        u32::from(p0[0]) * left_weight,
        u32::from(p0[1]) * left_weight,
        u32::from(p0[2]) * left_weight,
        u32::from(p0[3]) * left_weight,
    ];
    let interior_end = rad.min(width - 1);
    for px in &src_px[1..=interior_end] {
        sums[0] += u32::from(px[0]);
        sums[1] += u32::from(px[1]);
        sums[2] += u32::from(px[2]);
        sums[3] += u32::from(px[3]);
    }
    if rad >= width {
        let right_weight = u32::try_from(rad - (width - 1)).unwrap_or(MAX_RADIUS.cast_unsigned());
        let pn = src_px[width - 1];
        sums[0] += u32::from(pn[0]) * right_weight;
        sums[1] += u32::from(pn[1]) * right_weight;
        sums[2] += u32::from(pn[2]) * right_weight;
        sums[3] += u32::from(pn[3]) * right_weight;
    }
    sums
}

#[inline]
fn slide_sum_4(out_px: [u8; 4], in_px: [u8; 4], sums: &mut [u32; 4]) {
    sums[0] = sums[0]
        .wrapping_add(u32::from(in_px[0]))
        .wrapping_sub(u32::from(out_px[0]));
    sums[1] = sums[1]
        .wrapping_add(u32::from(in_px[1]))
        .wrapping_sub(u32::from(out_px[1]));
    sums[2] = sums[2]
        .wrapping_add(u32::from(in_px[2]))
        .wrapping_sub(u32::from(out_px[2]));
    sums[3] = sums[3]
        .wrapping_add(u32::from(in_px[3]))
        .wrapping_sub(u32::from(out_px[3]));
}

#[inline]
fn write_px_24(dst: &mut [u8; 4], recip24: u32, sums: [u32; 4]) {
    dst[0] = FastByteDiv::div24(sums[0], recip24);
    dst[1] = FastByteDiv::div24(sums[1], recip24);
    dst[2] = FastByteDiv::div24(sums[2], recip24);
    dst[3] = FastByteDiv::div24(sums[3], recip24);
}

#[inline]
fn write_px_52(dst: &mut [u8; 4], recip52: u64, sums: [u32; 4]) {
    dst[0] = FastByteDiv::div52(sums[0], recip52);
    dst[1] = FastByteDiv::div52(sums[1], recip52);
    dst[2] = FastByteDiv::div52(sums[2], recip52);
    dst[3] = FastByteDiv::div52(sums[3], recip52);
}

fn blur_single_row_with<F: Fn(&mut [u8; 4], [u32; 4])>(
    src_row: &[u8],
    dst_row: &mut [u8],
    (width, rad): (usize, usize),
    write_px: F,
) {
    let (src_px, _) = src_row.as_chunks::<4>();
    let (dst_px, _) = dst_row.as_chunks_mut::<4>();
    let mut sums = init_row_sums(src_px, width, rad);

    let left_end = width.min(rad);
    let right_start = left_end.max(width.saturating_sub(rad + 1));
    let first = src_px[0];
    for (x, dst) in dst_px[..left_end].iter_mut().enumerate() {
        write_px(dst, sums);
        let in_x = (width - 1).min(x + 1 + rad);
        slide_sum_4(first, src_px[in_x], &mut sums);
    }
    if left_end < right_start {
        for ((dst, &out_px), &in_px) in dst_px[left_end..right_start]
            .iter_mut()
            .zip(&src_px[left_end - rad..right_start - rad])
            .zip(&src_px[(left_end + rad + 1)..=(right_start + rad)])
        {
            write_px(dst, sums);
            slide_sum_4(out_px, in_px, &mut sums);
        }
    }
    let last = src_px[width - 1];
    for (offset, dst) in dst_px[right_start..width].iter_mut().enumerate() {
        write_px(dst, sums);
        let out_x = (right_start + offset).saturating_sub(rad);
        slide_sum_4(src_px[out_x], last, &mut sums);
    }
}

fn blur_single_row(src_row: &[u8], dst_row: &mut [u8], bounds: &ValidHorizBounds) {
    match bounds.fast_div {
        FastByteDiv::Shift24(recip24) => {
            blur_single_row_with(src_row, dst_row, (bounds.width, bounds.rad), |dst, sums| {
                write_px_24(dst, recip24, sums);
            });
        }
        FastByteDiv::Shift52(recip52) => {
            blur_single_row_with(src_row, dst_row, (bounds.width, bounds.rad), |dst, sums| {
                write_px_52(dst, recip52, sums);
            });
        }
    }
}

#[inline]
fn blur_four_rows_left_24(
    sp: [&[[u8; 4]]; 4],
    dp: &mut [&mut [[u8; 4]]; 4],
    sums: &mut [[u32; 4]; 4],
    (left_end, width, rad, recip24): (usize, usize, usize, u32),
) {
    for row in 0..4 {
        let first = sp[row][0];
        for (x, dst) in dp[row][..left_end].iter_mut().enumerate() {
            write_px_24(dst, recip24, sums[row]);
            let in_x = (width - 1).min(x + 1 + rad);
            slide_sum_4(first, sp[row][in_x], &mut sums[row]);
        }
    }
}

#[inline]
fn blur_four_rows_mid_24(
    sp: [&[[u8; 4]]; 4],
    dp: &mut [&mut [[u8; 4]]; 4],
    sums: &mut [[u32; 4]; 4],
    (left_end, right_start, rad, recip24): (usize, usize, usize, u32),
) {
    let mid_len = right_start - left_end;
    let out_off = left_end - rad;
    let in_off = left_end + rad + 1;
    let [dp0, dp1, dp2, dp3] = dp;
    let md0 = &mut dp0[left_end..right_start];
    let md1 = &mut dp1[left_end..right_start];
    let md2 = &mut dp2[left_end..right_start];
    let md3 = &mut dp3[left_end..right_start];
    let mo = [
        &sp[0][out_off..out_off + mid_len],
        &sp[1][out_off..out_off + mid_len],
        &sp[2][out_off..out_off + mid_len],
        &sp[3][out_off..out_off + mid_len],
    ];
    let mi = [
        &sp[0][in_off..in_off + mid_len],
        &sp[1][in_off..in_off + mid_len],
        &sp[2][in_off..in_off + mid_len],
        &sp[3][in_off..in_off + mid_len],
    ];
    for i in 0..mid_len {
        write_px_24(&mut md0[i], recip24, sums[0]);
        write_px_24(&mut md1[i], recip24, sums[1]);
        write_px_24(&mut md2[i], recip24, sums[2]);
        write_px_24(&mut md3[i], recip24, sums[3]);
        slide_sum_4(mo[0][i], mi[0][i], &mut sums[0]);
        slide_sum_4(mo[1][i], mi[1][i], &mut sums[1]);
        slide_sum_4(mo[2][i], mi[2][i], &mut sums[2]);
        slide_sum_4(mo[3][i], mi[3][i], &mut sums[3]);
    }
}

#[inline]
fn blur_four_rows_right_24(
    sp: [&[[u8; 4]]; 4],
    dp: &mut [&mut [[u8; 4]]; 4],
    sums: &mut [[u32; 4]; 4],
    (right_start, width, rad, recip24): (usize, usize, usize, u32),
) {
    for row in 0..4 {
        let last = sp[row][width - 1];
        for (offset, dst) in dp[row][right_start..width].iter_mut().enumerate() {
            write_px_24(dst, recip24, sums[row]);
            let out_x = (right_start + offset).saturating_sub(rad);
            slide_sum_4(sp[row][out_x], last, &mut sums[row]);
        }
    }
}

#[inline]
fn split_four_px_rows(buf: &[u8], row_bytes: usize) -> [&[[u8; 4]]; 4] {
    let (r0, rest) = buf.split_at(row_bytes);
    let (r1, rest) = rest.split_at(row_bytes);
    let (r2, r3) = rest.split_at(row_bytes);
    [
        r0.as_chunks::<4>().0,
        r1.as_chunks::<4>().0,
        r2.as_chunks::<4>().0,
        r3.as_chunks::<4>().0,
    ]
}

#[inline]
fn split_four_px_rows_mut(buf: &mut [u8], row_bytes: usize) -> [&mut [[u8; 4]]; 4] {
    let (r0, rest) = buf.split_at_mut(row_bytes);
    let (r1, rest) = rest.split_at_mut(row_bytes);
    let (r2, r3) = rest.split_at_mut(row_bytes);
    [
        r0.as_chunks_mut::<4>().0,
        r1.as_chunks_mut::<4>().0,
        r2.as_chunks_mut::<4>().0,
        r3.as_chunks_mut::<4>().0,
    ]
}

fn blur_four_rows_24(src_4: &[u8], dst_4: &mut [u8], bounds: &ValidHorizBounds, recip24: u32) {
    let (width, row_bytes, rad) = (bounds.width, bounds.row_bytes, bounds.rad);
    let sp = split_four_px_rows(src_4, row_bytes);
    let mut dp = split_four_px_rows_mut(dst_4, row_bytes);
    let mut sums = [
        init_row_sums(sp[0], width, rad),
        init_row_sums(sp[1], width, rad),
        init_row_sums(sp[2], width, rad),
        init_row_sums(sp[3], width, rad),
    ];
    let left_end = width.min(rad);
    let right_start = left_end.max(width.saturating_sub(rad + 1));

    blur_four_rows_left_24(sp, &mut dp, &mut sums, (left_end, width, rad, recip24));
    if left_end < right_start {
        blur_four_rows_mid_24(
            sp,
            &mut dp,
            &mut sums,
            (left_end, right_start, rad, recip24),
        );
    }
    blur_four_rows_right_24(sp, &mut dp, &mut sums, (right_start, width, rad, recip24));
}

fn blur_horiz_slice(src_slice: &[u8], dst_slice: &mut [u8], bounds: &ValidHorizBounds) {
    if bounds.rad == 0 {
        dst_slice.copy_from_slice(src_slice);
        return;
    }
    if let FastByteDiv::Shift24(recip24) = bounds.fast_div {
        let four_row_bytes = bounds.row_bytes * 4;
        let mut src_iter = src_slice.chunks_exact(four_row_bytes);
        let mut dst_iter = dst_slice.chunks_exact_mut(four_row_bytes);
        for (src_4, dst_4) in src_iter.by_ref().zip(dst_iter.by_ref()) {
            blur_four_rows_24(src_4, dst_4, bounds, recip24);
        }
        for (src_row, dst_row) in src_iter
            .remainder()
            .chunks_exact(bounds.row_bytes)
            .zip(dst_iter.into_remainder().chunks_exact_mut(bounds.row_bytes))
        {
            blur_single_row(src_row, dst_row, bounds);
        }
        return;
    }
    for (src_row, dst_row) in src_slice
        .chunks_exact(bounds.row_bytes)
        .zip(dst_slice.chunks_exact_mut(bounds.row_bytes))
    {
        blur_single_row(src_row, dst_row, bounds);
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
    let start_byte = bounds.y_start * bounds.row_bytes;
    let end_byte = bounds.y_end * bounds.row_bytes;
    if start_byte < end_byte {
        blur_horiz_slice(
            &src[start_byte..end_byte],
            &mut dst[start_byte..end_byte],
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
    if bounds.rad == 0 {
        let start_byte = bounds.y_start * bounds.row_bytes;
        let end_byte = bounds.y_end * bounds.row_bytes;
        dst[start_byte..end_byte].copy_from_slice(&src[start_byte..end_byte]);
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
                blur_horiz_slice(src_stripe, dst_stripe, &bounds);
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
    rad: usize,
    col_start: usize,
    col_end: usize,
    fast_div: FastByteDiv,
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
    let d = (2 * region.radius + 1).cast_unsigned();
    Ok(ValidVertBounds {
        height,
        stride,
        rad: usize::try_from(region.radius).unwrap_or(0),
        col_start: usize::try_from(region.x0).unwrap_or(0) * 4,
        col_end: usize::try_from(region.x1).unwrap_or(0) * 4,
        fast_div: FastByteDiv::new(d),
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
    if b.col_start >= b.col_end {
        return Ok(());
    }
    if b.rad == 0 {
        if b.col_start == 0 && b.col_end == b.stride {
            let total = b.height * b.stride;
            dst[..total].copy_from_slice(&src[..total]);
        } else {
            for y in 0..b.height {
                let off = y * b.stride;
                dst[off + b.col_start..off + b.col_end]
                    .copy_from_slice(&src[off + b.col_start..off + b.col_end]);
            }
        }
        return Ok(());
    }
    let mut stack_buf = [0u32; VERT_STACK_SUMS];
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

fn init_vert_col_sums(src: &[u8], b: &ValidVertBounds, col_sums: &mut [u32]) {
    let rad = b.rad;
    let top_weight = u32::try_from(rad + 1).unwrap_or(MAX_RADIUS.cast_unsigned() + 1);
    let row0 = &src[b.col_start..b.col_end];
    for (sum, &px) in col_sums.iter_mut().zip(row0) {
        *sum = u32::from(px) * top_weight;
    }
    for sy in 1..=rad.min(b.height - 1) {
        let row = &src[sy * b.stride + b.col_start..sy * b.stride + b.col_end];
        for (sum, &px) in col_sums.iter_mut().zip(row) {
            *sum += u32::from(px);
        }
    }
    if rad >= b.height {
        let bottom_weight =
            u32::try_from(rad - (b.height - 1)).unwrap_or(MAX_RADIUS.cast_unsigned());
        let last =
            &src[(b.height - 1) * b.stride + b.col_start..(b.height - 1) * b.stride + b.col_end];
        for (sum, &px) in col_sums.iter_mut().zip(last) {
            *sum += u32::from(px) * bottom_weight;
        }
    }
}

#[inline]
fn vert_step_row_24(
    dst_row: &mut [u8],
    col_sums: &mut [u32],
    (in_row, out_row): (&[u8], &[u8]),
    recip24: u32,
) {
    let (dst_chunks, dst_rem) = dst_row.as_chunks_mut::<16>();
    let (sum_chunks, sum_rem) = col_sums.as_chunks_mut::<16>();
    let (in_chunks, in_rem) = in_row.as_chunks::<16>();
    let (out_chunks, out_rem) = out_row.as_chunks::<16>();

    for (((d, sum), inp), outp) in dst_chunks
        .iter_mut()
        .zip(sum_chunks.iter_mut())
        .zip(in_chunks)
        .zip(out_chunks)
    {
        for k in 0..16 {
            let s = sum[k];
            d[k] = FastByteDiv::div24(s, recip24);
            sum[k] = s
                .wrapping_add(u32::from(inp[k]))
                .wrapping_sub(u32::from(outp[k]));
        }
    }
    for (((d, sum), &inp), &outp) in dst_rem
        .iter_mut()
        .zip(sum_rem.iter_mut())
        .zip(in_rem)
        .zip(out_rem)
    {
        let s = *sum;
        *d = FastByteDiv::div24(s, recip24);
        *sum = s.wrapping_add(u32::from(inp)).wrapping_sub(u32::from(outp));
    }
}

#[inline]
fn vert_step_row_52(
    dst_row: &mut [u8],
    col_sums: &mut [u32],
    (in_row, out_row): (&[u8], &[u8]),
    recip52: u64,
) {
    for (((d, sum), &inp), &outp) in dst_row
        .iter_mut()
        .zip(col_sums.iter_mut())
        .zip(in_row)
        .zip(out_row)
    {
        let s = *sum;
        *d = FastByteDiv::div52(s, recip52);
        *sum = s.wrapping_add(u32::from(inp)).wrapping_sub(u32::from(outp));
    }
}

fn run_vert_rows_with<F: Fn(&mut [u8], &mut [u32], (&[u8], &[u8]))>(
    (src, dst): (&[u8], &mut [u8]),
    b: &ValidVertBounds,
    col_sums: &mut [u32],
    step_row: F,
) {
    let rad = b.rad;
    let top_end = b.height.min(rad);
    let bot_start = top_end.max(b.height.saturating_sub(rad + 1));

    let row0 = &src[b.col_start..b.col_end];
    for y in 0..top_end {
        let dst_row = &mut dst[y * b.stride + b.col_start..y * b.stride + b.col_end];
        let in_y = (b.height - 1).min(y + rad + 1);
        let in_row = &src[in_y * b.stride + b.col_start..in_y * b.stride + b.col_end];
        step_row(dst_row, col_sums, (in_row, row0));
    }

    for y in top_end..bot_start {
        let dst_row = &mut dst[y * b.stride + b.col_start..y * b.stride + b.col_end];
        let in_y = y + rad + 1;
        let out_y = y - rad;
        let in_row = &src[in_y * b.stride + b.col_start..in_y * b.stride + b.col_end];
        let out_row = &src[out_y * b.stride + b.col_start..out_y * b.stride + b.col_end];
        step_row(dst_row, col_sums, (in_row, out_row));
    }

    let last_row =
        &src[(b.height - 1) * b.stride + b.col_start..(b.height - 1) * b.stride + b.col_end];
    for y in bot_start..b.height {
        let dst_row = &mut dst[y * b.stride + b.col_start..y * b.stride + b.col_end];
        let out_y = y.saturating_sub(rad);
        let out_row = &src[out_y * b.stride + b.col_start..out_y * b.stride + b.col_end];
        step_row(dst_row, col_sums, (last_row, out_row));
    }
}

fn run_vert_rows(src: &[u8], dst: &mut [u8], b: &ValidVertBounds, col_sums: &mut [u32]) {
    match b.fast_div {
        FastByteDiv::Shift24(recip24) => {
            run_vert_rows_with((src, dst), b, col_sums, |d, s, io| {
                vert_step_row_24(d, s, io, recip24);
            });
        }
        FastByteDiv::Shift52(recip52) => {
            run_vert_rows_with((src, dst), b, col_sums, |d, s, io| {
                vert_step_row_52(d, s, io, recip52);
            });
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
    fn fast_byte_div_is_bit_exact_across_all_shift24_and_boundary_shift52_windows() {
        for d in 1u32..=256 {
            match FastByteDiv::new(d) {
                FastByteDiv::Shift24(recip24) => {
                    for sum in 0..=(255 * d) {
                        let expected = u8::try_from(sum / d).unwrap();
                        assert_eq!(
                            FastByteDiv::div24(sum, recip24),
                            expected,
                            "d={d} sum={sum}"
                        );
                    }
                }
                FastByteDiv::Shift52(_) => assert!(d > 256, "expected Shift24 for d={d}"),
            }
        }
        let max_d = (2 * MAX_RADIUS + 1).cast_unsigned();
        for d in [257u32, 258, 511, 1025, 4097, 65_537, max_d] {
            match FastByteDiv::new(d) {
                FastByteDiv::Shift52(recip52) => {
                    for q in [0u32, 1, 2, 127, 128, 254, 255] {
                        let base = q * d;
                        assert_eq!(FastByteDiv::div52(base, recip52), u8::try_from(q).unwrap());
                        if q < 255 {
                            assert_eq!(
                                FastByteDiv::div52(base + d - 1, recip52),
                                u8::try_from(q).unwrap()
                            );
                        }
                    }
                }
                FastByteDiv::Shift24(_) => assert!(d <= 256, "expected Shift52 for d={d}"),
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
