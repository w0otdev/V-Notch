//! Runtime CPUID-dispatched Liquid Glass kernels (`AVX2` on `x86_64`, safe scalar fallback otherwise).

#[cfg(not(miri))]
use core::marker::PhantomData;

#[cfg(not(miri))]
use rayon::prelude::*;
use vnotch_core::VnCoreError;
#[cfg(not(miri))]
use vnotch_core::glass::ExactByteAverage;
#[cfg(not(miri))]
use vnotch_core::glass::blur::{MAX_DIMENSION, MAX_RADIUS};
use vnotch_core::glass::{
    ChangedRowsSpan, HorizontalBlurRegion, RefractGatherConfig, UploadDeltaRequest,
    VerticalBlurRegion, box_blur_horizontal, box_blur_vertical, copy_changed_rows,
    frame_fingerprint_fnv1a, frame_hash_128, generate_micro_grain_pbgra32, refract_gather,
};

#[cfg(not(miri))]
const HORIZ_PAR_THRESHOLD_ROWS: usize = 64;
#[cfg(not(miri))]
const HORIZ_PAR_THRESHOLD_PIXELS: usize = 65_536;
#[cfg(not(miri))]
const HORIZ_PAR_STRIPE_ROWS: usize = 16;

#[cfg(not(miri))]
const VERT_PAR_THRESHOLD_COLS: i32 = 256;
#[cfg(not(miri))]
const VERT_PAR_THRESHOLD_PIXELS: i64 = 65_536;
#[cfg(not(miri))]
const VERT_PAR_BAND_COLS: i32 = 64;
#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
const VERT_STACK_SUMS: usize = 1024;
#[cfg(not(miri))]
const GATHER_PAR_THRESHOLD_PIXELS: usize = 40_000;
#[cfg(not(miri))]
const GATHER_PAR_CHUNK_PIXELS: usize = 4_096;

/// Computes the 128-bit frame hash, dispatching to AVX2 when supported.
#[must_use]
pub fn frame_hash_128_fast(data: &[u8]) -> (u64, u64) {
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
    if data.len() >= 64 && is_x86_feature_detected!("avx2") {
        // SAFETY: Runtime CPUID verified AVX2 support.
        return unsafe { super::glass_avx2::frame_hash_128_avx2(data) };
    }
    frame_hash_128(data)
}

/// Fills `out_pixels` with deterministic zero-mean triangular micro-grain (`PBGRA32`), using AVX2 when supported.
pub fn generate_micro_grain_pbgra32_fast(out_pixels: &mut [u32], seed: u64) {
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
    if out_pixels.len() >= 4 && is_x86_feature_detected!("avx2") {
        // SAFETY: Runtime CPUID verified AVX2 support.
        unsafe { super::glass_avx2::generate_micro_grain_pbgra32_avx2(out_pixels, seed) };
        return;
    }
    generate_micro_grain_pbgra32(out_pixels, seed);
}

/// Finds and copies the minimal dirty row span `[top, bottom)` between `source` and `destination`,
/// dispatching 64-byte AVX2 scans when supported.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on negative sizes, strides `< row_bytes`, or short slices.
pub fn copy_changed_rows_fast(
    source: &[u8],
    destination: &mut [u8],
    req: UploadDeltaRequest,
) -> Result<ChangedRowsSpan, VnCoreError> {
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
    if is_x86_feature_detected!("avx2") {
        return copy_changed_rows_avx2(source, destination, req);
    }
    copy_changed_rows(source, destination, req)
}

const FNV_PRIME: u64 = 1_099_511_628_211;
const FNV_OFFSET_BASIS: u64 = 14_695_981_039_346_656_037;

/// Computes the 64-bit strided `FNV-1a` frame fingerprint with specialized bounds-check-free
/// 4-lane `u64` loops for `step` in `1..=2`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if positive dimensions exceed `pixels.len()`.
pub fn frame_fingerprint_fnv1a_fast(
    pixels: &[u8],
    width: i32,
    height: i32,
) -> Result<u64, VnCoreError> {
    if pixels.is_empty() || width <= 0 || height <= 0 {
        return Ok(0);
    }
    let cols_px = usize::try_from(width).map_err(|_| VnCoreError::InvalidArg("width overflow"))?;
    let rows_px =
        usize::try_from(height).map_err(|_| VnCoreError::InvalidArg("height overflow"))?;
    let row_bytes = cols_px
        .checked_mul(4)
        .ok_or(VnCoreError::InvalidArg("row byte overflow"))?;
    let total_bytes = rows_px
        .checked_mul(row_bytes)
        .ok_or(VnCoreError::InvalidArg("pixel buffer overflow"))?;
    if pixels.len() < total_bytes {
        return Err(VnCoreError::InvalidArg(
            "pixel buffer smaller than w * h * 4",
        ));
    }
    let step = 1usize.max((row_bytes >> 3) / 96);
    let row_step = 1usize.max(rows_px / 96);
    match step {
        1 => Ok(fingerprint_step1_fast(
            &pixels[..total_bytes],
            (cols_px, rows_px),
            (row_bytes, row_step),
        )),
        2 => Ok(fingerprint_step2_fast(
            &pixels[..total_bytes],
            (cols_px, rows_px),
            (row_bytes, row_step),
        )),
        _ => frame_fingerprint_fnv1a(pixels, width, height),
    }
}

#[inline]
const fn fold_fnv_lanes(lanes: [u64; 4]) -> u64 {
    ((lanes[0].wrapping_mul(FNV_PRIME) ^ lanes[1]).wrapping_mul(FNV_PRIME) ^ lanes[2])
        .wrapping_mul(FNV_PRIME)
        ^ lanes[3]
}

#[inline]
fn step_fnv_quad(q: &[[u8; 8]; 4], lanes: &mut [u64; 4]) {
    lanes[0] = (lanes[0] ^ u64::from_le_bytes(q[0])).wrapping_mul(FNV_PRIME);
    lanes[1] = (lanes[1] ^ u64::from_le_bytes(q[1])).wrapping_mul(FNV_PRIME);
    lanes[2] = (lanes[2] ^ u64::from_le_bytes(q[2])).wrapping_mul(FNV_PRIME);
    lanes[3] = (lanes[3] ^ u64::from_le_bytes(q[3])).wrapping_mul(FNV_PRIME);
}

#[inline]
fn step_fnv_oct_stride2(oct: &[[u8; 8]; 8], lanes: &mut [u64; 4]) {
    lanes[0] = (lanes[0] ^ u64::from_le_bytes(oct[0])).wrapping_mul(FNV_PRIME);
    lanes[1] = (lanes[1] ^ u64::from_le_bytes(oct[2])).wrapping_mul(FNV_PRIME);
    lanes[2] = (lanes[2] ^ u64::from_le_bytes(oct[4])).wrapping_mul(FNV_PRIME);
    lanes[3] = (lanes[3] ^ u64::from_le_bytes(oct[6])).wrapping_mul(FNV_PRIME);
}

#[inline]
fn apply_odd_col(rem: &[u8], cols_px: usize, lanes: &mut [u64; 4]) {
    if (cols_px & 1) != 0
        && let [b0, b1, b2, b3] = *rem
    {
        let tail = u32::from_le_bytes([b0, b1, b2, b3]);
        lanes[3] = (lanes[3] ^ u64::from(tail)).wrapping_mul(FNV_PRIME);
    }
}

fn fingerprint_step1_fast(
    pixels: &[u8],
    (cols_px, rows_px): (usize, usize),
    (row_bytes, row_step): (usize, usize),
) -> u64 {
    let mut lanes = [FNV_OFFSET_BASIS; 4];
    if row_step == 1 && cols_px.is_multiple_of(8) {
        let (quads, _) = pixels.as_chunks::<8>().0.as_chunks::<4>();
        let (blocks, rem) = quads.as_chunks::<4>();
        for [q0, q1, q2, q3] in blocks {
            step_fnv_quad(q0, &mut lanes);
            step_fnv_quad(q1, &mut lanes);
            step_fnv_quad(q2, &mut lanes);
            step_fnv_quad(q3, &mut lanes);
        }
        for q in rem {
            step_fnv_quad(q, &mut lanes);
        }
        return fold_fnv_lanes(lanes);
    }
    for row_idx in (0..rows_px).step_by(row_step) {
        let (words, rem) = pixels[row_idx * row_bytes..(row_idx + 1) * row_bytes].as_chunks::<8>();
        let (quads, tail) = words.as_chunks::<4>();
        for q in quads {
            step_fnv_quad(q, &mut lanes);
        }
        for w in tail {
            lanes[0] = (lanes[0] ^ u64::from_le_bytes(*w)).wrapping_mul(FNV_PRIME);
        }
        apply_odd_col(rem, cols_px, &mut lanes);
    }
    fold_fnv_lanes(lanes)
}

#[inline]
fn apply_step2_tail(tail: &[[u8; 8]], rem: &[u8], cols_px: usize, lanes: &mut [u64; 4]) {
    if tail.len() == 7 {
        for (lane, idx) in lanes.iter_mut().zip([0usize, 2, 4, 6]) {
            *lane = (*lane ^ u64::from_le_bytes(tail[idx])).wrapping_mul(FNV_PRIME);
        }
    } else {
        for w in tail.iter().step_by(2) {
            lanes[0] = (lanes[0] ^ u64::from_le_bytes(*w)).wrapping_mul(FNV_PRIME);
        }
    }
    apply_odd_col(rem, cols_px, lanes);
}

fn fingerprint_step2_fast(
    pixels: &[u8],
    (cols_px, rows_px): (usize, usize),
    (row_bytes, row_step): (usize, usize),
) -> u64 {
    let mut lanes = [FNV_OFFSET_BASIS; 4];
    if row_step == 1 && cols_px.is_multiple_of(16) {
        let (octs, _) = pixels.as_chunks::<8>().0.as_chunks::<8>();
        let (blocks, rem) = octs.as_chunks::<4>();
        for [o0, o1, o2, o3] in blocks {
            step_fnv_oct_stride2(o0, &mut lanes);
            step_fnv_oct_stride2(o1, &mut lanes);
            step_fnv_oct_stride2(o2, &mut lanes);
            step_fnv_oct_stride2(o3, &mut lanes);
        }
        for o in rem {
            step_fnv_oct_stride2(o, &mut lanes);
        }
        return fold_fnv_lanes(lanes);
    }
    for row_idx in (0..rows_px).step_by(row_step) {
        let (words, rem) = pixels[row_idx * row_bytes..(row_idx + 1) * row_bytes].as_chunks::<8>();
        let (octs, tail) = words.as_chunks::<8>();
        for o in octs {
            step_fnv_oct_stride2(o, &mut lanes);
        }
        apply_step2_tail(tail, rem, cols_px, &mut lanes);
    }
    fold_fnv_lanes(lanes)
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
#[derive(Clone, Copy)]
struct DeltaLayout {
    src_stride: usize,
    dst_stride: usize,
    row_bytes: usize,
    height: usize,
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
fn validate_delta_layout(
    src_len: usize,
    dst_len: usize,
    req: UploadDeltaRequest,
) -> Result<DeltaLayout, VnCoreError> {
    if req.row_bytes < 0
        || req.height < 0
        || req.source_stride < req.row_bytes
        || req.destination_stride < req.row_bytes
    {
        return Err(VnCoreError::InvalidArg(
            "invalid upload delta strides or dimensions",
        ));
    }
    let row_bytes = usize::try_from(req.row_bytes).unwrap_or(0);
    let height = usize::try_from(req.height).unwrap_or(0);
    let src_stride = usize::try_from(req.source_stride).unwrap_or(0);
    let dst_stride = usize::try_from(req.destination_stride).unwrap_or(0);
    if row_bytes > 0 && height > 0 {
        let min_src = (height - 1)
            .checked_mul(src_stride)
            .and_then(|o| o.checked_add(row_bytes))
            .ok_or(VnCoreError::InvalidArg("source stride overflow"))?;
        let min_dst = (height - 1)
            .checked_mul(dst_stride)
            .and_then(|o| o.checked_add(row_bytes))
            .ok_or(VnCoreError::InvalidArg("destination stride overflow"))?;
        if src_len < min_src || dst_len < min_dst {
            return Err(VnCoreError::InvalidArg(
                "upload delta slice smaller than height * stride",
            ));
        }
    }
    Ok(DeltaLayout {
        src_stride,
        dst_stride,
        row_bytes,
        height,
    })
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
fn copy_changed_rows_contiguous_avx2(
    source: &[u8],
    destination: &mut [u8],
    row_bytes: usize,
    height: usize,
) -> ChangedRowsSpan {
    let total = height * row_bytes;
    // SAFETY: Caller verified AVX2 and `total <= source.len().min(destination.len())`.
    let Some(first_diff) = (unsafe {
        super::glass_avx2::find_first_diff_avx2(&source[..total], &destination[..total])
    }) else {
        return ChangedRowsSpan::default();
    };
    let top = first_diff / row_bytes;
    let back_start = (top + 1) * row_bytes;
    // SAFETY: Caller verified AVX2 and `back_start <= total`.
    let bottom = unsafe {
        super::glass_avx2::rfind_first_diff_avx2(
            &source[back_start..total],
            &destination[back_start..total],
        )
    }
    .map_or(top + 1, |rel| (back_start + rel) / row_bytes + 1);
    let (start, end) = (top * row_bytes, bottom * row_bytes);
    destination[start..end].copy_from_slice(&source[start..end]);
    ChangedRowsSpan {
        top: i32::try_from(top).unwrap_or(i32::MAX),
        bottom: i32::try_from(bottom).unwrap_or(i32::MAX),
    }
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
fn copy_changed_rows_strided_avx2(
    source: &[u8],
    destination: &mut [u8],
    layout: DeltaLayout,
) -> ChangedRowsSpan {
    let rows_differ = |y: usize| -> bool {
        let (s_off, d_off) = (y * layout.src_stride, y * layout.dst_stride);
        // SAFETY: Caller verified AVX2 and validated row bounds for `0..layout.height`.
        unsafe {
            super::glass_avx2::find_first_diff_avx2(
                &source[s_off..s_off + layout.row_bytes],
                &destination[d_off..d_off + layout.row_bytes],
            )
        }
        .is_some()
    };
    let Some(top) = (0..layout.height).find(|&y| rows_differ(y)) else {
        return ChangedRowsSpan::default();
    };
    let bottom = (top + 1..layout.height)
        .rev()
        .find(|&y| rows_differ(y))
        .map_or(top + 1, |y| y + 1);
    for y in top..bottom {
        let (s_off, d_off) = (y * layout.src_stride, y * layout.dst_stride);
        destination[d_off..d_off + layout.row_bytes]
            .copy_from_slice(&source[s_off..s_off + layout.row_bytes]);
    }
    ChangedRowsSpan {
        top: i32::try_from(top).unwrap_or(i32::MAX),
        bottom: i32::try_from(bottom).unwrap_or(i32::MAX),
    }
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
fn copy_changed_rows_avx2(
    source: &[u8],
    destination: &mut [u8],
    req: UploadDeltaRequest,
) -> Result<ChangedRowsSpan, VnCoreError> {
    let layout = validate_delta_layout(source.len(), destination.len(), req)?;
    if layout.row_bytes == 0 || layout.height == 0 {
        return Ok(ChangedRowsSpan::default());
    }
    if layout.src_stride == layout.row_bytes && layout.dst_stride == layout.row_bytes {
        return Ok(copy_changed_rows_contiguous_avx2(
            source,
            destination,
            layout.row_bytes,
            layout.height,
        ));
    }
    Ok(copy_changed_rows_strided_avx2(source, destination, layout))
}

/// Swaps B and R channels in-place across 4-byte BGRA/RGBA pixels, using AVX2 when supported.
pub fn swizzle_bgra_rgba_in_place_fast(bytes: &mut [u8]) {
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
    if bytes.len() >= 32 && is_x86_feature_detected!("avx2") {
        // SAFETY: Runtime CPUID verified AVX2 support.
        unsafe { super::glass_avx2::swizzle_bgra_rgba_in_place_avx2(bytes) };
        return;
    }
    for px in bytes.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
}

/// Copies `src` to `dst` while swapping B and R channels across 4-byte pixels, using AVX2 when supported.
pub fn swizzle_bgra_to_rgba_fast(src: &[u8], dst: &mut [u8]) {
    let len = src.len().min(dst.len());
    let (src, dst) = (&src[..len], &mut dst[..len]);
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
    if len >= 32 && is_x86_feature_detected!("avx2") {
        // SAFETY: Runtime CPUID verified AVX2 support and `src.len() == dst.len()`.
        unsafe { super::glass_avx2::swizzle_bgra_to_rgba_avx2(src, dst) };
        return;
    }
    for (s, d) in src
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dst.as_chunks_mut::<4>().0)
    {
        *d = [s[2], s[1], s[0], s[3]];
    }
}

/// Applies horizontal sliding-window box blur, dispatching 4-row AVX2 stripes when supported.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` when dimensions, radius, or slice bounds are invalid.
pub fn box_blur_horizontal_fast(
    src: &[u8],
    dst: &mut [u8],
    region: HorizontalBlurRegion,
) -> Result<(), VnCoreError> {
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
    if (1..=127).contains(&region.radius)
        && region.y1 - region.y0 >= 4
        && is_x86_feature_detected!("avx2")
    {
        return box_blur_horizontal_avx2(src, dst, region);
    }
    box_blur_horizontal(src, dst, region)
}

/// Applies horizontal sliding-window box blur in parallel on the glass thread pool with AVX2.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` when dimensions, radius, or slice bounds are invalid.
pub fn box_blur_horizontal_parallel_fast(
    src: &[u8],
    dst: &mut [u8],
    region: HorizontalBlurRegion,
) -> Result<(), VnCoreError> {
    #[cfg(not(miri))]
    {
        let (width, row_bytes, y0, y1) = validate_horiz_blur_bounds(src.len(), dst.len(), region)?;
        let rows = y1 - y0;
        if rows == 0 {
            return Ok(());
        }
        let (start_b, end_b) = (y0 * row_bytes, y1 * row_bytes);
        if region.radius == 0 {
            dst[start_b..end_b].copy_from_slice(&src[start_b..end_b]);
            return Ok(());
        }
        if rows >= HORIZ_PAR_THRESHOLD_ROWS
            && rows.saturating_mul(width) >= HORIZ_PAR_THRESHOLD_PIXELS
        {
            run_horiz_parallel_stripes(
                &src[start_b..end_b],
                &mut dst[start_b..end_b],
                (region.w, region.radius),
                HORIZ_PAR_STRIPE_ROWS * row_bytes,
            );
            return Ok(());
        }
    }
    box_blur_horizontal_fast(src, dst, region)
}

#[cfg(not(miri))]
fn run_horiz_parallel_stripes(
    src_active: &[u8],
    dst_active: &mut [u8],
    (w, radius): (i32, i32),
    stripe_bytes: usize,
) {
    let use_avx2 = (1..=127).contains(&radius) && use_avx2_for_len(32);
    crate::sys::runtime::with_glass_pool(|| {
        dst_active
            .par_chunks_mut(stripe_bytes)
            .enumerate()
            .for_each(|(idx, dst_stripe)| {
                let off = idx * stripe_bytes;
                let src_stripe = &src_active[off..off + dst_stripe.len()];
                blur_horiz_stripe_dispatch(src_stripe, dst_stripe, (w, radius), use_avx2);
            });
    });
}

#[cfg(not(miri))]
fn validate_horiz_blur_bounds(
    src_len: usize,
    dst_len: usize,
    region: HorizontalBlurRegion,
) -> Result<(usize, usize, usize, usize), VnCoreError> {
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
    let y0 = usize::try_from(region.y0).unwrap_or(0);
    let y1 = usize::try_from(region.y1).unwrap_or(0);
    let min_bytes = y1
        .checked_mul(row_bytes)
        .ok_or(VnCoreError::InvalidArg("buffer byte overflow"))?;
    if src_len < min_bytes || dst_len < min_bytes {
        return Err(VnCoreError::InvalidArg(
            "blur buffer smaller than y1 * w * 4",
        ));
    }
    Ok((width, row_bytes, y0, y1))
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
fn blur_horiz_stripe_avx2(src_stripe: &[u8], dst_stripe: &mut [u8], (w, radius): (i32, i32)) {
    let width = usize::try_from(w).unwrap_or(1);
    let rad = usize::try_from(radius).unwrap_or(0);
    let recip24 = (1u32 << 24).div_ceil((2 * radius + 1).cast_unsigned());
    let four_bytes = width * 16;
    let mut s_it = src_stripe.chunks_exact(four_bytes);
    let mut d_it = dst_stripe.chunks_exact_mut(four_bytes);
    for (s4, d4) in s_it.by_ref().zip(d_it.by_ref()) {
        // SAFETY: Caller verified AVX2, `1 <= rad <= 127`, and exact 4-row slices.
        unsafe { super::glass_avx2::blur_four_horiz_rows_avx2(s4, d4, (width, rad), recip24) };
    }
    let (rem_s, rem_d) = (s_it.remainder(), d_it.into_remainder());
    if !rem_s.is_empty() {
        let rem_rows = i32::try_from(rem_s.len() / (width * 4)).unwrap_or(0);
        let reg = HorizontalBlurRegion {
            w,
            radius,
            y0: 0,
            y1: rem_rows,
        };
        let _ = box_blur_horizontal(rem_s, rem_d, reg);
    }
}

#[cfg(not(miri))]
fn blur_horiz_stripe_dispatch(
    src_stripe: &[u8],
    dst_stripe: &mut [u8],
    (w, radius): (i32, i32),
    use_avx2: bool,
) {
    let width = usize::try_from(w).unwrap_or(1);
    let rows = i32::try_from(dst_stripe.len() / (width * 4)).unwrap_or(0);
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports"))]
    if use_avx2 && rows >= 4 {
        blur_horiz_stripe_avx2(src_stripe, dst_stripe, (w, radius));
        return;
    }
    let _ = use_avx2;
    let reg = HorizontalBlurRegion {
        w,
        radius,
        y0: 0,
        y1: rows,
    };
    let _ = box_blur_horizontal(src_stripe, dst_stripe, reg);
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
fn box_blur_horizontal_avx2(
    src: &[u8],
    dst: &mut [u8],
    region: HorizontalBlurRegion,
) -> Result<(), VnCoreError> {
    let (_, row_bytes, y0, y1) = validate_horiz_blur_bounds(src.len(), dst.len(), region)?;
    if y0 < y1 {
        let (s, e) = (y0 * row_bytes, y1 * row_bytes);
        blur_horiz_stripe_dispatch(&src[s..e], &mut dst[s..e], (region.w, region.radius), true);
    }
    Ok(())
}

/// Applies vertical sliding-window box blur, dispatching to AVX2 when supported.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` when dimensions, radius, or slice bounds are invalid.
pub fn box_blur_vertical_fast(
    src: &[u8],
    dst: &mut [u8],
    region: VerticalBlurRegion,
) -> Result<(), VnCoreError> {
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
    if is_x86_feature_detected!("avx2") {
        return box_blur_vertical_avx2_or_scalar(src, dst, region);
    }
    box_blur_vertical(src, dst, region)
}

/// Applies vertical sliding-window box blur, parallelizing 64-column bands via `rayon` with AVX2 when supported.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` when dimensions, radius, or slice bounds are invalid.
pub fn box_blur_vertical_parallel_fast(
    src: &[u8],
    dst: &mut [u8],
    region: VerticalBlurRegion,
) -> Result<(), VnCoreError> {
    #[cfg(not(miri))]
    {
        let b = validate_vert_blur_bounds(src.len(), dst.len(), region)?;
        if let Some(cols) = region.x1.checked_sub(region.x0)
            && cols >= VERT_PAR_THRESHOLD_COLS
            && region.h >= 32
            && i64::from(cols) * i64::from(region.h) >= VERT_PAR_THRESHOLD_PIXELS
        {
            let band_count =
                usize::try_from((cols + VERT_PAR_BAND_COLS - 1) / VERT_PAR_BAND_COLS).unwrap_or(0);
            let dst_sync = SyncMutSlice(dst.as_mut_ptr(), PhantomData);
            crate::sys::runtime::with_glass_pool(|| {
                (0..band_count).into_par_iter().for_each(|band_idx| {
                    let bx0 = region.x0 + i32::try_from(band_idx).unwrap_or(0) * VERT_PAR_BAND_COLS;
                    let bx1 = (bx0 + VERT_PAR_BAND_COLS).min(region.x1);
                    let col_start = usize::try_from(bx0).unwrap_or(0) * 4;
                    let col_end = usize::try_from(bx1).unwrap_or(0) * 4;
                    box_blur_vertical_band(src, &dst_sync, &b, (col_start, col_end, region.radius));
                });
            });
            return Ok(());
        }
    }
    box_blur_vertical_fast(src, dst, region)
}

#[cfg(not(miri))]
struct SyncMutSlice<'a>(*mut u8, PhantomData<&'a mut [u8]>);

// SAFETY: `box_blur_vertical_parallel_fast` exclusively borrows `dst` for `'a` and assigns each
// rayon task strictly disjoint `[col_start..col_end)` byte ranges per row inside `0..height * stride`.
#[cfg(not(miri))]
unsafe impl Sync for SyncMutSlice<'_> {}

#[cfg(not(miri))]
fn use_avx2_for_len(len: usize) -> bool {
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports"))]
    {
        len >= 16 && is_x86_feature_detected!("avx2")
    }
    #[cfg(not(all(target_arch = "x86_64", feature = "ffi-exports")))]
    {
        let _ = len;
        false
    }
}

#[cfg(not(miri))]
fn box_blur_vertical_band(
    src: &[u8],
    dst_sync: &SyncMutSlice<'_>,
    b: &VertBlurBounds,
    (col_start, col_end, radius): (usize, usize, i32),
) {
    let col_len = col_end - col_start;
    if col_len == 0 {
        return;
    }
    let rad = usize::try_from(radius).unwrap_or(0);
    let divisor = ExactByteAverage::new(2 * radius + 1);
    let use_avx2 = use_avx2_for_len(col_len);
    let mut col_sums_buf = [0i32; (VERT_PAR_BAND_COLS as usize) * 4];
    let col_sums = &mut col_sums_buf[..col_len];
    init_vert_sums(src, b, (col_start, col_end, radius, use_avx2), col_sums);
    let top_end = b.height.min(rad);
    let bot_start = top_end.max(b.height.saturating_sub(rad + 1));
    let row0 = &src[col_start..col_end];
    for y in 0..top_end {
        let in_row = &src[(b.height - 1).min(y + rad + 1) * b.stride + col_start
            ..(b.height - 1).min(y + rad + 1) * b.stride + col_end];
        let offset = y * b.stride + col_start;
        // SAFETY: `offset..offset + col_len` belongs exclusively to this `[col_start..col_end)` band.
        let dst_row = unsafe { core::slice::from_raw_parts_mut(dst_sync.0.add(offset), col_len) };
        divide_and_slide_vert_row(dst_row, col_sums, (in_row, row0), (divisor, use_avx2));
    }
    for y in top_end..bot_start {
        let in_row = &src[(y + rad + 1) * b.stride + col_start..(y + rad + 1) * b.stride + col_end];
        let out_row = &src[(y - rad) * b.stride + col_start..(y - rad) * b.stride + col_end];
        let offset = y * b.stride + col_start;
        // SAFETY: `offset..offset + col_len` belongs exclusively to this `[col_start..col_end)` band.
        let dst_row = unsafe { core::slice::from_raw_parts_mut(dst_sync.0.add(offset), col_len) };
        divide_and_slide_vert_row(dst_row, col_sums, (in_row, out_row), (divisor, use_avx2));
    }
    let last_row = &src[(b.height - 1) * b.stride + col_start..(b.height - 1) * b.stride + col_end];
    for y in bot_start..b.height {
        let out_row = &src[y.saturating_sub(rad) * b.stride + col_start
            ..y.saturating_sub(rad) * b.stride + col_end];
        let offset = y * b.stride + col_start;
        // SAFETY: `offset..offset + col_len` belongs exclusively to this `[col_start..col_end)` band.
        let dst_row = unsafe { core::slice::from_raw_parts_mut(dst_sync.0.add(offset), col_len) };
        divide_and_slide_vert_row(dst_row, col_sums, (last_row, out_row), (divisor, use_avx2));
    }
}

#[cfg(not(miri))]
fn init_vert_sums(
    src: &[u8],
    b: &VertBlurBounds,
    (col_start, col_end, radius, use_avx2): (usize, usize, i32, bool),
    col_sums: &mut [i32],
) {
    let rad = usize::try_from(radius).unwrap_or(0);
    let top_weight = i32::try_from(rad + 1).unwrap_or(MAX_RADIUS + 1);
    let row0 = &src[col_start..col_end];
    init_edge_row_dispatch(col_sums, row0, top_weight, use_avx2);
    for sy in 1..=rad.min(b.height - 1) {
        let row = &src[sy * b.stride + col_start..sy * b.stride + col_end];
        accum_vert_init_row_dispatch(col_sums, row, use_avx2);
    }
    if rad >= b.height {
        let bottom_weight = i32::try_from(rad - (b.height - 1)).unwrap_or(MAX_RADIUS);
        let last = &src[(b.height - 1) * b.stride + col_start..(b.height - 1) * b.stride + col_end];
        add_edge_row_dispatch(col_sums, last, bottom_weight, use_avx2);
    }
}

#[cfg(not(miri))]
fn init_edge_row_dispatch(col_sums: &mut [i32], row: &[u8], weight: i32, use_avx2: bool) {
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports"))]
    if use_avx2 {
        // SAFETY: Caller verified `use_avx2_for_len` (AVX2 CPUID + len >= 16); slice lengths match.
        unsafe { super::glass_avx2::init_vert_edge_row_avx2(col_sums, row, weight) };
        return;
    }
    let _ = use_avx2;
    for (sum, &px) in col_sums.iter_mut().zip(row) {
        *sum = i32::from(px) * weight;
    }
}

#[cfg(not(miri))]
fn add_edge_row_dispatch(col_sums: &mut [i32], row: &[u8], weight: i32, use_avx2: bool) {
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports"))]
    if use_avx2 {
        // SAFETY: Caller verified `use_avx2_for_len` (AVX2 CPUID + len >= 16); slice lengths match.
        unsafe { super::glass_avx2::add_vert_edge_row_avx2(col_sums, row, weight) };
        return;
    }
    let _ = use_avx2;
    for (sum, &px) in col_sums.iter_mut().zip(row) {
        *sum += i32::from(px) * weight;
    }
}

#[cfg(not(miri))]
fn accum_vert_init_row_dispatch(col_sums: &mut [i32], row: &[u8], use_avx2: bool) {
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports"))]
    if use_avx2 {
        // SAFETY: Caller verified `use_avx2_for_len` (AVX2 CPUID + len >= 16); `col_sums.len() == row.len()`.
        unsafe { super::glass_avx2::accum_vert_init_row_avx2(col_sums, row) };
        return;
    }
    let _ = use_avx2;
    for (sum, &px) in col_sums.iter_mut().zip(row.iter()) {
        *sum += i32::from(px);
    }
}

#[cfg(not(miri))]
fn divide_and_slide_vert_row(
    dst_row: &mut [u8],
    col_sums: &mut [i32],
    (in_row, out_row): (&[u8], &[u8]),
    (divisor, use_avx2): (ExactByteAverage, bool),
) {
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports"))]
    if use_avx2 {
        // SAFETY: Caller verified `use_avx2_for_len` (AVX2 CPUID + len >= 16); all slice lengths match.
        unsafe {
            super::glass_avx2::divide_and_slide_vert_row_avx2(
                dst_row,
                col_sums,
                (in_row, out_row),
                divisor,
            );
        }
        return;
    }
    let _ = use_avx2;
    for (((d, sum), &inp), &outp) in dst_row
        .iter_mut()
        .zip(col_sums.iter_mut())
        .zip(in_row)
        .zip(out_row)
    {
        *d = divisor.divide(*sum);
        *sum += i32::from(inp) - i32::from(outp);
    }
}

#[cfg(not(miri))]
struct VertBlurBounds {
    height: usize,
    stride: usize,
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
    col_start: usize,
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
    col_end: usize,
}

#[cfg(not(miri))]
fn validate_vert_blur_bounds(
    src_len: usize,
    dst_len: usize,
    region: VerticalBlurRegion,
) -> Result<VertBlurBounds, VnCoreError> {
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
    Ok(VertBlurBounds {
        height,
        stride,
        #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
        col_start: usize::try_from(region.x0).unwrap_or(0) * 4,
        #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
        col_end: usize::try_from(region.x1).unwrap_or(0) * 4,
    })
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
fn run_vert_avx2_rows(
    (src, dst): (&[u8], &mut [u8]),
    b: &VertBlurBounds,
    col_sums: &mut [i32],
    (rad, divisor): (usize, ExactByteAverage),
) {
    let top_end = b.height.min(rad);
    let bot_start = top_end.max(b.height.saturating_sub(rad + 1));
    let row0 = &src[b.col_start..b.col_end];
    for y in 0..top_end {
        let in_y = (b.height - 1).min(y + rad + 1);
        let in_row = &src[in_y * b.stride + b.col_start..in_y * b.stride + b.col_end];
        let dst_row = &mut dst[y * b.stride + b.col_start..y * b.stride + b.col_end];
        divide_and_slide_vert_row(dst_row, col_sums, (in_row, row0), (divisor, true));
    }
    for y in top_end..bot_start {
        let in_row =
            &src[(y + rad + 1) * b.stride + b.col_start..(y + rad + 1) * b.stride + b.col_end];
        let out_row = &src[(y - rad) * b.stride + b.col_start..(y - rad) * b.stride + b.col_end];
        let dst_row = &mut dst[y * b.stride + b.col_start..y * b.stride + b.col_end];
        divide_and_slide_vert_row(dst_row, col_sums, (in_row, out_row), (divisor, true));
    }
    let last_row =
        &src[(b.height - 1) * b.stride + b.col_start..(b.height - 1) * b.stride + b.col_end];
    for y in bot_start..b.height {
        let out_y = y.saturating_sub(rad);
        let out_row = &src[out_y * b.stride + b.col_start..out_y * b.stride + b.col_end];
        let dst_row = &mut dst[y * b.stride + b.col_start..y * b.stride + b.col_end];
        divide_and_slide_vert_row(dst_row, col_sums, (last_row, out_row), (divisor, true));
    }
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
fn box_blur_vertical_avx2_or_scalar(
    src: &[u8],
    dst: &mut [u8],
    region: VerticalBlurRegion,
) -> Result<(), VnCoreError> {
    let b = validate_vert_blur_bounds(src.len(), dst.len(), region)?;
    let col_len = b.col_end - b.col_start;
    if col_len < 16 {
        return box_blur_vertical(src, dst, region);
    }
    let rad = usize::try_from(region.radius).unwrap_or(0);
    let divisor = ExactByteAverage::new(2 * region.radius + 1);
    let mut stack_buf = [0i32; VERT_STACK_SUMS];
    let mut heap_buf = Vec::new();
    let col_sums = if col_len <= VERT_STACK_SUMS {
        &mut stack_buf[..col_len]
    } else {
        heap_buf.resize(col_len, 0);
        &mut heap_buf[..]
    };
    init_vert_sums(
        src,
        &b,
        (b.col_start, b.col_end, region.radius, true),
        col_sums,
    );
    run_vert_avx2_rows((src, dst), &b, col_sums, (rad, divisor));
    Ok(())
}

/// Gathers refracted BGRA8 pixels, using fast AVX2 color-adjust batching when supported.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on invalid ranges, strides, or out-of-bounds map entries.
pub fn refract_gather_fast(
    src: &[u8],
    dst: &mut [u8],
    refract_map: &[i32],
    cfg: RefractGatherConfig,
) -> Result<(), VnCoreError> {
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
    if is_x86_feature_detected!("avx2") {
        return refract_gather_avx2(src, dst, refract_map, cfg);
    }
    refract_gather(src, dst, refract_map, cfg)
}

/// Gathers refracted BGRA8 pixels in parallel via `rayon` chunks + AVX2 color adjustment.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on invalid ranges, strides, or out-of-bounds map entries.
pub fn refract_gather_parallel_fast(
    src: &[u8],
    dst: &mut [u8],
    refract_map: &[i32],
    cfg: RefractGatherConfig,
) -> Result<(), VnCoreError> {
    #[cfg(not(miri))]
    {
        let (start, end) =
            validate_refract_gather_bounds(src.len(), dst.len(), refract_map.len(), cfg)?;
        if end - start >= GATHER_PAR_THRESHOLD_PIXELS {
            let dst_slice = &mut dst[start * 4..end * 4];
            let map_slice = &refract_map[start * 6..end * 6];
            return crate::sys::runtime::with_glass_pool(|| {
                dst_slice
                    .par_chunks_mut(GATHER_PAR_CHUNK_PIXELS * 4)
                    .enumerate()
                    .try_for_each(|(chunk_idx, dst_chunk)| {
                        let px_offset = chunk_idx * GATHER_PAR_CHUNK_PIXELS;
                        let px_count = dst_chunk.len() / 4;
                        let map_chunk = &map_slice[px_offset * 6..(px_offset + px_count) * 6];
                        let chunk_cfg = RefractGatherConfig {
                            start_pixel: 0,
                            end_pixel: i32::try_from(px_count).unwrap_or(i32::MAX),
                            ..cfg
                        };
                        refract_gather_fast(src, dst_chunk, map_chunk, chunk_cfg)
                    })
            });
        }
    }
    refract_gather_fast(src, dst, refract_map, cfg)
}

#[cfg(not(miri))]
fn validate_refract_gather_bounds(
    src_len: usize,
    dst_len: usize,
    map_len: usize,
    cfg: RefractGatherConfig,
) -> Result<(usize, usize), VnCoreError> {
    if cfg.src_stride <= 0 || cfg.start_pixel < 0 || cfg.end_pixel < cfg.start_pixel {
        return Err(VnCoreError::InvalidArg(
            "invalid refract gather range or stride",
        ));
    }
    let start = usize::try_from(cfg.start_pixel).unwrap_or(0);
    let end = usize::try_from(cfg.end_pixel).unwrap_or(0);
    if start < end {
        let min_dst = end
            .checked_mul(4)
            .ok_or(VnCoreError::InvalidArg("dst byte overflow"))?;
        let min_map = end
            .checked_mul(6)
            .ok_or(VnCoreError::InvalidArg("map int overflow"))?;
        if dst_len < min_dst || map_len < min_map || src_len < 4 {
            return Err(VnCoreError::InvalidArg("refract gather buffer too small"));
        }
    }
    Ok((start, end))
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
fn refract_gather_avx2(
    src: &[u8],
    dst: &mut [u8],
    refract_map: &[i32],
    cfg: RefractGatherConfig,
) -> Result<(), VnCoreError> {
    let (start, end) =
        validate_refract_gather_bounds(src.len(), dst.len(), refract_map.len(), cfg)?;
    if start == end {
        return Ok(());
    }
    let cells = refract_map[start * 6..end * 6].as_chunks::<6>().0;
    let pixels = dst[start * 4..end * 4].as_chunks_mut::<4>().0;
    let (cell_chunks, cell_rem) = cells.as_chunks::<8>();
    let stride = usize::try_from(cfg.src_stride).unwrap_or(0);
    run_refract_gather_avx2_chunks(
        src,
        cell_chunks,
        pixels.as_chunks_mut::<8>().0,
        (stride, cfg),
    )?;
    if !cell_rem.is_empty() {
        let tail_start = cfg.end_pixel - i32::try_from(cell_rem.len()).unwrap_or(0);
        refract_gather(
            src,
            dst,
            refract_map,
            RefractGatherConfig {
                start_pixel: tail_start,
                ..cfg
            },
        )?;
    }
    Ok(())
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
#[inline]
fn passthrough_base_8(c8: &[[i32; 6]; 8], src_len: usize) -> Option<usize> {
    let base = c8[0][0];
    if base < 0 || c8[0][1] != 0 || c8[0][4] != base || c8[0][5] != 0 {
        return None;
    }
    let mut expected = base;
    for cell in &c8[1..] {
        expected = expected.checked_add(4)?;
        if cell[0] != expected || cell[1] != 0 || cell[4] != expected || cell[5] != 0 {
            return None;
        }
    }
    let off = usize::try_from(base).ok()?;
    (off.checked_add(32)? <= src_len).then_some(off)
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
#[inline]
const fn aux_is_fast(aux: i32) -> bool {
    aux == 0 || (aux & 3) == 3
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
#[inline]
fn simd_u64_max_base(src_len: usize, stride: usize) -> Option<usize> {
    stride
        .checked_add(8)
        .and_then(|need| src_len.checked_sub(need))
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
#[inline]
fn can_simd_chroma_8(c8: &[[i32; 6]; 8], limit: usize) -> bool {
    use vnotch_core::glass::refraction::FILTERED_FOOTPRINT;
    c8.iter().all(|c| {
        if c[4] == FILTERED_FOOTPRINT || (c[0] | c[2] | c[4]) < 0 {
            return false;
        }
        if !aux_is_fast(c[1]) || !aux_is_fast(c[3]) || !aux_is_fast(c[5]) {
            return false;
        }
        let max_idx = c[0].max(c[2]).max(c[4]).cast_unsigned() as usize;
        let mono_consistent = !(c[0] == c[4] && c[1] == c[5]) || (c[2] == c[0] && c[3] == c[1]);
        max_idx <= limit && mono_consistent
    })
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
#[inline]
fn can_simd_footprint_8(c8: &[[i32; 6]; 8], limit: usize) -> bool {
    use vnotch_core::glass::refraction::FILTERED_FOOTPRINT;
    c8.iter().all(|c| {
        if c[4] != FILTERED_FOOTPRINT || (c[0] | c[2] | c[5]) < 0 || c[5] > 1_000_000 {
            return false;
        }
        if !aux_is_fast(c[1]) || !aux_is_fast(c[3]) {
            return false;
        }
        (c[0].max(c[2]).cast_unsigned() as usize) <= limit
    })
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "sampled BGR channels stay in 0..=255"
)]
fn run_refract_gather_raw_avx2_chunks(
    src: &[u8],
    cell_chunks: &[[[i32; 6]; 8]],
    px_chunks: &mut [[[u8; 4]; 8]],
    stride: usize,
) -> Result<(), VnCoreError> {
    use super::glass_avx2::{
        copy_opaque_bgra_8_avx2, pack_raw_bgra_8_vecs_avx2, sample_chroma_or_mono_8_avx2,
        sample_footprint_8_avx2,
    };
    use vnotch_core::glass::refraction::sample_pixel_bgr_checked;

    let simd_lim = simd_u64_max_base(src.len(), stride);
    for (c8, p8) in cell_chunks.iter().zip(px_chunks.iter_mut()) {
        if let Some(off) = passthrough_base_8(c8, src.len()) {
            // SAFETY: Runtime CPUID verified AVX2 and `off + 32 <= src.len()`.
            unsafe { copy_opaque_bgra_8_avx2(&src[off..off + 32], p8) };
        } else if simd_lim.is_some_and(|lim| can_simd_chroma_8(c8, lim)) {
            // SAFETY: Runtime CPUID verified AVX2 and `can_simd_chroma_8` verified bounds/aux invariants.
            unsafe { pack_raw_bgra_8_vecs_avx2(sample_chroma_or_mono_8_avx2(src, stride, c8), p8) };
        } else if simd_lim.is_some_and(|lim| can_simd_footprint_8(c8, lim)) {
            // SAFETY: Runtime CPUID verified AVX2 and `can_simd_footprint_8` verified bounds/aux invariants.
            unsafe { pack_raw_bgra_8_vecs_avx2(sample_footprint_8_avx2(src, stride, c8), p8) };
        } else {
            for (cell, out_px) in c8.iter().zip(p8.iter_mut()) {
                let [b, g, r] = sample_pixel_bgr_checked(src, cell, stride)?;
                *out_px = [b as u8, g as u8, r as u8, 255];
            }
        }
    }
    Ok(())
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
#[inline]
const fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
fn run_refract_gather_fallback_adjusted_avx2(
    src: &[u8],
    (c8, p8): (&[[i32; 6]; 8], &mut [[u8; 4]; 8]),
    stride: usize,
    (sat, bright): (f32, f32),
) -> Result<(), VnCoreError> {
    let (mut bs, mut gs, mut rs) = ([0i32; 8], [0i32; 8], [0i32; 8]);
    for i in 0..8 {
        [bs[i], gs[i], rs[i]] =
            vnotch_core::glass::refraction::sample_pixel_bgr_checked(src, &c8[i], stride)?;
    }
    // SAFETY: Runtime CPUID verified AVX2; sampled values are in `0..=255` and floats finite.
    unsafe { super::glass_avx2::pack_adjusted_bgra_8_avx2((bs, gs, rs), sat, bright, p8) };
    Ok(())
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
fn run_refract_gather_avx2_chunks(
    src: &[u8],
    cell_chunks: &[[[i32; 6]; 8]],
    px_chunks: &mut [[[u8; 4]; 8]],
    stride_cfg: (usize, RefractGatherConfig),
) -> Result<(), VnCoreError> {
    use super::glass_avx2::{
        adjust_passthrough_bgra_8_avx2, pack_adjusted_bgra_8_vecs_avx2,
        sample_chroma_or_mono_8_avx2, sample_footprint_8_avx2,
    };

    let (stride, cfg) = stride_cfg;
    if !cfg.adjust_color {
        return run_refract_gather_raw_avx2_chunks(src, cell_chunks, px_chunks, stride);
    }
    let color = (
        finite_or(cfg.sat_factor, 1.0),
        finite_or(cfg.bright_add, 0.0),
    );
    let simd_lim = simd_u64_max_base(src.len(), stride);
    for (c8, p8) in cell_chunks.iter().zip(px_chunks.iter_mut()) {
        if let Some(off) = passthrough_base_8(c8, src.len()) {
            // SAFETY: Runtime CPUID verified AVX2, `off + 32 <= src.len()`, and floats finite.
            unsafe { adjust_passthrough_bgra_8_avx2(&src[off..off + 32], color.0, color.1, p8) };
        } else if simd_lim.is_some_and(|lim| can_simd_chroma_8(c8, lim)) {
            // SAFETY: Runtime CPUID verified AVX2, bounds/aux invariants, and finite floats.
            unsafe {
                let bgr = sample_chroma_or_mono_8_avx2(src, stride, c8);
                pack_adjusted_bgra_8_vecs_avx2(bgr, color, p8);
            }
        } else if simd_lim.is_some_and(|lim| can_simd_footprint_8(c8, lim)) {
            // SAFETY: Runtime CPUID verified AVX2, bounds/aux invariants, and finite floats.
            unsafe {
                let bgr = sample_footprint_8_avx2(src, stride, c8);
                pack_adjusted_bgra_8_vecs_avx2(bgr, color, p8);
            }
        } else {
            run_refract_gather_fallback_adjusted_avx2(src, (c8, p8), stride, color)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vnotch_core::glass::{
        GlassMapParams, RefractionLutParams, build_refraction_lut, build_refraction_rows,
    };

    #[test]
    fn frame_hash_128_simd_matches_scalar() {
        for len in [0usize, 1, 7, 8, 63, 64, 65, 127, 256, 4097] {
            let data: Vec<u8> = (0..len)
                .map(|i| u8::try_from((i.wrapping_mul(131) ^ 0x5A) & 0xFF).unwrap_or(0))
                .collect();
            assert_eq!(frame_hash_128_fast(&data), frame_hash_128(&data));
        }
    }

    #[test]
    fn box_blur_vertical_simd_matches_scalar() {
        let (w, h) = (73i32, 37i32);
        let bytes = usize::try_from(w * h * 4).unwrap_or(0);
        let src: Vec<u8> = (0..bytes)
            .map(|i| u8::try_from((i.wrapping_mul(37)) & 0xFF).unwrap_or(0))
            .collect();
        let mut dst_fast = vec![0u8; bytes];
        let mut dst_scalar = vec![0u8; bytes];
        let v_reg = VerticalBlurRegion {
            w,
            h,
            radius: 12,
            x0: 3,
            x1: 71,
        };
        box_blur_vertical_fast(&src, &mut dst_fast, v_reg).unwrap();
        box_blur_vertical(&src, &mut dst_scalar, v_reg).unwrap();
        assert_eq!(dst_fast, dst_scalar);
    }

    fn test_map_params() -> GlassMapParams {
        GlassMapParams {
            out_w: 64,
            out_h: 32,
            src_w: 96,
            src_h: 64,
            margin: 16,
            notch_w: 48,
            notch_h: 24,
            notch_off_x: 8,
            notch_off_y: 4,
            capture_shift_x: 0,
            capture_shift_y: 0,
            out_scale: 1.0,
            top_corner_radius: 6.0,
            bottom_corner_radius: 8.0,
            edge_bend: 1.5,
            chromatic_aberration: 0.6,
            distortion: 0.25,
            f_power: 4.0,
            refraction_a: 0.65,
            refraction_b: 0.92,
            refraction_c: 0.14,
            refraction_d: 0.25,
            refraction: 1.0,
            z_radius: 0.35,
            bevel_mode: 1,
        }
    }

    fn build_test_refraction_map() -> Vec<i32> {
        let params = test_map_params();
        let mut lut = vec![0.0; 128];
        let lut_params = RefractionLutParams {
            f_power: params.f_power,
            refraction_a: params.refraction_a,
            refraction_b: params.refraction_b,
            refraction_c: params.refraction_c,
            refraction_d: params.refraction_d,
        };
        build_refraction_lut(lut_params, &mut lut).unwrap();
        let mut map = vec![0i32; 64 * 32 * 6];
        build_refraction_rows(&params, &lut, (0, 32), &mut map).unwrap();
        map
    }

    #[test]
    fn refract_gather_simd_matches_scalar() {
        let map = build_test_refraction_map();
        let rsrc: Vec<u8> = (0usize..(96 * 64 * 4))
            .map(|i| u8::try_from((i.wrapping_mul(19) ^ 0x33) & 0xFF).unwrap_or(0))
            .collect();
        let mut r_fast = vec![0u8; 64 * 32 * 4];
        let mut r_scalar = vec![0u8; 64 * 32 * 4];
        let cfg = RefractGatherConfig {
            src_stride: 96 * 4,
            start_pixel: 3,
            end_pixel: 64 * 32 - 2,
            adjust_color: true,
            sat_factor: 1.15,
            bright_add: 4.0,
        };
        refract_gather_fast(&rsrc, &mut r_fast, &map, cfg).unwrap();
        refract_gather(&rsrc, &mut r_scalar, &map, cfg).unwrap();
        assert_eq!(r_fast, r_scalar);
    }

    #[test]
    fn box_blur_vertical_parallel_matches_scalar() {
        let (w, h) = (139i32, 32i32);
        let bytes = usize::try_from(w * h * 4).unwrap_or(0);
        let src: Vec<u8> = (0..bytes)
            .map(|i| u8::try_from((i.wrapping_mul(53) ^ 0xA5) & 0xFF).unwrap_or(0))
            .collect();
        let (mut dst_par, mut dst_scalar) = (vec![0u8; bytes], vec![0u8; bytes]);
        let reg = VerticalBlurRegion {
            w,
            h,
            radius: 5,
            x0: 0,
            x1: w,
        };
        box_blur_vertical_parallel_fast(&src, &mut dst_par, reg).unwrap();
        box_blur_vertical(&src, &mut dst_scalar, reg).unwrap();
        assert_eq!(dst_par, dst_scalar);
    }

    #[test]
    fn box_blur_vertical_radius_exceeding_height_matches_scalar() {
        let (w, h) = (80i32, 16i32);
        let bytes = usize::try_from(w * h * 4).unwrap_or(0);
        let src: Vec<u8> = (0..bytes)
            .map(|i| u8::try_from((i.wrapping_mul(41) ^ 0x1D) & 0xFF).unwrap_or(0))
            .collect();
        let (mut dst_fast, mut dst_par, mut dst_scalar) =
            (vec![0u8; bytes], vec![0u8; bytes], vec![0u8; bytes]);
        let reg = VerticalBlurRegion {
            w,
            h,
            radius: 24,
            x0: 0,
            x1: w,
        };
        box_blur_vertical_fast(&src, &mut dst_fast, reg).unwrap();
        box_blur_vertical_parallel_fast(&src, &mut dst_par, reg).unwrap();
        box_blur_vertical(&src, &mut dst_scalar, reg).unwrap();
        assert_eq!(dst_fast, dst_scalar);
        assert_eq!(dst_par, dst_scalar);
    }

    fn build_large_refract_map() -> Vec<i32> {
        let mut lut = vec![0.0; 128];
        let p = test_map_params();
        build_refraction_lut(
            RefractionLutParams {
                f_power: p.f_power,
                refraction_a: p.refraction_a,
                refraction_b: p.refraction_b,
                refraction_c: p.refraction_c,
                refraction_d: p.refraction_d,
            },
            &mut lut,
        )
        .unwrap();
        let params = GlassMapParams {
            out_w: 256,
            out_h: 168,
            src_w: 288,
            src_h: 200,
            ..p
        };
        let mut map = vec![0i32; 256 * 168 * 6];
        vnotch_core::glass::build_refraction_rows_parallel(&params, &lut, &mut map).unwrap();
        map
    }

    #[test]
    fn refract_gather_parallel_matches_scalar() {
        let map = build_large_refract_map();
        let rsrc: Vec<u8> = (0usize..(288 * 200 * 4))
            .map(|i| u8::try_from((i.wrapping_mul(17) ^ 0x55) & 0xFF).unwrap_or(0))
            .collect();
        let (mut r_par, mut r_scalar) = (vec![0u8; 256 * 168 * 4], vec![0u8; 256 * 168 * 4]);
        let cfg = RefractGatherConfig {
            src_stride: 288 * 4,
            start_pixel: 0,
            end_pixel: 256 * 168,
            adjust_color: true,
            sat_factor: 1.2,
            bright_add: -3.0,
        };
        refract_gather_parallel_fast(&rsrc, &mut r_par, &map, cfg).unwrap();
        refract_gather(&rsrc, &mut r_scalar, &map, cfg).unwrap();
        assert_eq!(r_par, r_scalar);

        let raw_cfg = RefractGatherConfig {
            adjust_color: false,
            ..cfg
        };
        refract_gather_parallel_fast(&rsrc, &mut r_par, &map, raw_cfg).unwrap();
        refract_gather(&rsrc, &mut r_scalar, &map, raw_cfg).unwrap();
        assert_eq!(r_par, r_scalar);
    }

    fn build_all_modes_refract_map() -> Vec<i32> {
        let mut lut = vec![0.0; 512];
        let params = GlassMapParams {
            out_w: 192,
            out_h: 96,
            src_w: 240,
            src_h: 144,
            margin: 24,
            notch_w: 152,
            notch_h: 72,
            notch_off_x: 20,
            notch_off_y: 12,
            edge_bend: 2.2,
            chromatic_aberration: 0.75,
            distortion: 0.35,
            ..test_map_params()
        };
        build_refraction_lut(
            RefractionLutParams {
                f_power: params.f_power,
                refraction_a: params.refraction_a,
                refraction_b: params.refraction_b,
                refraction_c: params.refraction_c,
                refraction_d: params.refraction_d,
            },
            &mut lut,
        )
        .unwrap();
        let mut map = vec![0i32; 192 * 96 * 6];
        build_refraction_rows(&params, &lut, (0, 96), &mut map).unwrap();
        map
    }

    #[test]
    fn refract_gather_avx2_matches_scalar_across_all_cell_modes() {
        let map = build_all_modes_refract_map();
        assert!(
            map.as_chunks::<6>()
                .0
                .iter()
                .any(|c| c[4] == vnotch_core::glass::refraction::FILTERED_FOOTPRINT),
            "test map must exercise filtered footprint chunks"
        );
        let src: Vec<u8> = (0usize..(240 * 144 * 4))
            .map(|i| u8::try_from((i.wrapping_mul(131) ^ (i >> 3) ^ 0x6B) & 0xFF).unwrap_or(0))
            .collect();
        for adjust_color in [true, false] {
            let (mut fast, mut scalar) = (vec![0u8; 192 * 96 * 4], vec![0u8; 192 * 96 * 4]);
            let cfg = RefractGatherConfig {
                src_stride: 240 * 4,
                start_pixel: 0,
                end_pixel: 192 * 96,
                adjust_color,
                sat_factor: 1.18,
                bright_add: 5.5,
            };
            refract_gather_fast(&src, &mut fast, &map, cfg).unwrap();
            refract_gather(&src, &mut scalar, &map, cfg).unwrap();
            assert_eq!(fast, scalar, "adjust_color={adjust_color}");
        }
    }

    #[test]
    fn box_blur_horizontal_simd_and_parallel_match_scalar() {
        for (w, h, radius) in [(73i32, 37i32, 12), (24, 15, 30), (160, 72, 15), (17, 5, 0)] {
            let bytes = usize::try_from(w * h * 4).unwrap_or(0);
            let src: Vec<u8> = (0..bytes)
                .map(|i| u8::try_from((i.wrapping_mul(59) ^ 0x4C) & 0xFF).unwrap_or(0))
                .collect();
            let (mut dst_fast, mut dst_par, mut dst_scalar) =
                (vec![0u8; bytes], vec![0u8; bytes], vec![0u8; bytes]);
            let reg = HorizontalBlurRegion {
                w,
                radius,
                y0: 0,
                y1: h,
            };
            box_blur_horizontal_fast(&src, &mut dst_fast, reg).unwrap();
            box_blur_horizontal_parallel_fast(&src, &mut dst_par, reg).unwrap();
            box_blur_horizontal(&src, &mut dst_scalar, reg).unwrap();
            assert_eq!(dst_fast, dst_scalar, "fast w={w} h={h} r={radius}");
            assert_eq!(dst_par, dst_scalar, "par w={w} h={h} r={radius}");
        }
    }

    #[test]
    fn swizzle_bgra_rgba_simd_matches_scalar() {
        for pixels in [0usize, 1, 7, 8, 9, 31, 64, 131] {
            let src: Vec<u8> = (0..pixels * 4)
                .map(|i| u8::try_from((i.wrapping_mul(31) ^ 0xA7) & 0xFF).unwrap_or(0))
                .collect();
            let mut expected = src.clone();
            for px in expected.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
            }
            let mut inplace = src.clone();
            swizzle_bgra_rgba_in_place_fast(&mut inplace);
            assert_eq!(inplace, expected, "inplace pixels={pixels}");

            let mut out = vec![0u8; src.len()];
            swizzle_bgra_to_rgba_fast(&src, &mut out);
            assert_eq!(out, expected, "out pixels={pixels}");
        }
    }

    #[test]
    fn micro_grain_simd_matches_scalar() {
        for seed in [0u64, 1, 1337, 0xDEAD_BEEF_CAFE_BABE, u64::MAX] {
            for len in [0usize, 1, 2, 3, 4, 5, 7, 8, 15, 16, 17, 257, 4099] {
                let mut fast = vec![0u32; len];
                let mut scalar = vec![0u32; len];
                generate_micro_grain_pbgra32_fast(&mut fast, seed);
                generate_micro_grain_pbgra32(&mut scalar, seed);
                assert_eq!(fast, scalar, "seed={seed:#x} len={len}");
            }
        }
    }

    fn assert_delta_parity(src: &[u8], initial_dst: &[u8], req: UploadDeltaRequest) {
        let mut fast_dst = initial_dst.to_vec();
        let mut scalar_dst = initial_dst.to_vec();
        let fast_res = copy_changed_rows_fast(src, &mut fast_dst, req);
        let scalar_res = copy_changed_rows(src, &mut scalar_dst, req);
        assert_eq!(fast_res, scalar_res, "req={req:?}");
        assert_eq!(fast_dst, scalar_dst, "dst mismatch for req={req:?}");
    }

    #[test]
    fn copy_changed_rows_contiguous_simd_matches_scalar() {
        for (row_bytes, height) in [
            (0usize, 8usize),
            (16, 0),
            (1, 5),
            (31, 4),
            (32, 3),
            (63, 4),
            (64, 5),
            (65, 6),
            (129, 9),
            (2048, 16),
        ] {
            let total = row_bytes * height;
            let src: Vec<u8> = (0..total)
                .map(|i| u8::try_from((i.wrapping_mul(97) ^ 0x5C) & 0xFF).unwrap_or(0))
                .collect();
            let req = UploadDeltaRequest {
                source_stride: i32::try_from(row_bytes).unwrap(),
                destination_stride: i32::try_from(row_bytes).unwrap(),
                row_bytes: i32::try_from(row_bytes).unwrap(),
                height: i32::try_from(height).unwrap(),
            };
            assert_delta_parity(&src, &src, req);
            if total > 0 {
                for pos in [0, total / 3, total / 2, total - 1] {
                    let mut dst = src.clone();
                    dst[pos] ^= 0xFF;
                    assert_delta_parity(&src, &dst, req);
                }
            }
        }
    }

    #[test]
    fn copy_changed_rows_strided_simd_matches_scalar() {
        for (row_bytes, src_pad, dst_pad, height) in [
            (17usize, 3usize, 7usize, 6usize),
            (64, 16, 8, 5),
            (131, 5, 13, 8),
        ] {
            let (s_stride, d_stride) = (row_bytes + src_pad, row_bytes + dst_pad);
            let mut src = vec![0xA5u8; s_stride * height];
            let mut dst = vec![0x5Au8; d_stride * height];
            for y in 0..height {
                for x in 0..row_bytes {
                    let v = u8::try_from((y * 31 + x * 7) & 0xFF).unwrap_or(0);
                    src[y * s_stride + x] = v;
                    dst[y * d_stride + x] = v;
                }
            }
            let req = UploadDeltaRequest {
                source_stride: i32::try_from(s_stride).unwrap(),
                destination_stride: i32::try_from(d_stride).unwrap(),
                row_bytes: i32::try_from(row_bytes).unwrap(),
                height: i32::try_from(height).unwrap(),
            };
            assert_delta_parity(&src, &dst, req);
            dst[d_stride + row_bytes / 2] ^= 0x01;
            dst[(height - 2) * d_stride] ^= 0x80;
            assert_delta_parity(&src, &dst, req);
        }
    }

    #[test]
    fn copy_changed_rows_invalid_args_match_scalar() {
        let bad_stride = UploadDeltaRequest {
            source_stride: 8,
            destination_stride: 16,
            row_bytes: 16,
            height: 2,
        };
        assert_delta_parity(&[0u8; 32], &[0u8; 32], bad_stride);
        assert_delta_parity(
            &[0u8; 16],
            &[0u8; 32],
            UploadDeltaRequest {
                source_stride: 16,
                ..bad_stride
            },
        );
        assert_delta_parity(
            &[0u8; 32],
            &[0u8; 32],
            UploadDeltaRequest {
                height: -1,
                ..bad_stride
            },
        );
    }

    #[test]
    fn frame_fingerprint_fnv1a_simd_matches_scalar() {
        const CASES: &[(i32, i32, usize)] = &[
            (0, 8, 16),
            (8, 0, 16),
            (-4, 8, 16),
            (1, 1, 0),
            (7, 9, 12),
            (8, 4, 0),
            (33, 17, 4),
            (383, 193, 0),
            (384, 5, 0),
            (385, 5, 0),
            (390, 5, 0),
            (397, 5, 0),
            (399, 5, 8),
            (512, 128, 0),
            (513, 193, 0),
            (576, 8, 0),
        ];
        for &(w, h, extra) in CASES {
            let bytes =
                usize::try_from(w.max(0)).unwrap_or(0) * usize::try_from(h.max(0)).unwrap_or(0) * 4
                    + extra;
            let data: Vec<u8> = (0..bytes)
                .map(|i| u8::try_from((i.wrapping_mul(73) ^ (i >> 5) ^ 0x3D) & 0xFF).unwrap_or(0))
                .collect();
            assert_eq!(
                frame_fingerprint_fnv1a_fast(&data, w, h),
                frame_fingerprint_fnv1a(&data, w, h),
                "w={w} h={h} extra={extra}"
            );
        }
    }

    #[test]
    fn frame_fingerprint_fnv1a_edge_cases_match_scalar() {
        assert_eq!(
            frame_fingerprint_fnv1a_fast(&[], 16, 16),
            frame_fingerprint_fnv1a(&[], 16, 16)
        );
        assert_eq!(
            frame_fingerprint_fnv1a_fast(&[0u8; 12], 4, 4),
            frame_fingerprint_fnv1a(&[0u8; 12], 4, 4)
        );
    }
}
