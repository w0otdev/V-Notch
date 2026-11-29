//! Runtime CPUID-dispatched webcam pixel converters (`AVX2` on `x86_64`, safe fallback otherwise).

use vnotch_core::VnCoreError;
#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
use vnotch_core::webcam::write_yuv_bt601;
use vnotch_core::webcam::{
    MAX_PIXELS, convert_gray8_to_bgra8, convert_nv12_to_bgra8, convert_rgb_in_place,
    convert_yuy2_to_bgra8,
};

/// Dispatches `convert_rgb_in_place` to AVX2 when available, falling back to safe scalar tail.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `pixels.len() > i32::MAX as usize`.
pub fn convert_rgb_in_place_fast(
    pixels: &mut [u8],
    is_rgba: bool,
    alpha_mode: i32,
) -> Result<(), VnCoreError> {
    if i32::try_from(pixels.len()).is_err() {
        return Err(VnCoreError::InvalidArg("pixel buffer exceeds i32::MAX"));
    }
    if !is_rgba && alpha_mode != 1 && alpha_mode != 2 {
        return Ok(());
    }
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: Runtime CPUID verified AVX2 support.
        let done = unsafe { super::webcam_avx2::rgb_in_place_avx2(pixels, is_rgba, alpha_mode) };
        return convert_rgb_in_place(&mut pixels[done..], is_rgba, alpha_mode);
    }
    convert_rgb_in_place(pixels, is_rgba, alpha_mode)
}

/// Dispatches `convert_gray8_to_bgra8` to AVX2 when available, falling back to safe scalar tail.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on count overflow or undersized slices.
pub fn convert_gray8_to_bgra8_fast(
    src: &[u8],
    pixel_count: usize,
    dst: &mut [u8],
) -> Result<(), VnCoreError> {
    let max_pixels = usize::try_from(MAX_PIXELS).unwrap_or(0);
    if pixel_count > max_pixels || src.len() < pixel_count {
        return Err(VnCoreError::InvalidArg("invalid gray8 count or source"));
    }
    let dst_bytes = pixel_count
        .checked_mul(4)
        .ok_or(VnCoreError::InvalidArg("gray8 destination overflow"))?;
    if dst.len() < dst_bytes {
        return Err(VnCoreError::InvalidArg("gray8 destination too small"));
    }
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: Runtime CPUID verified AVX2 support and bounds were validated above.
        let done = unsafe { super::webcam_avx2::gray8_to_bgra8_avx2(src, pixel_count, dst) };
        return convert_gray8_to_bgra8(&src[done..], pixel_count - done, &mut dst[done * 4..]);
    }
    convert_gray8_to_bgra8(src, pixel_count, dst)
}

/// Dispatches `convert_nv12_to_bgra8` row loops to AVX2 when available, falling back to scalar tail.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on invalid/odd dimensions or undersized slices.
pub fn convert_nv12_to_bgra8_fast(
    src: &[u8],
    width: i32,
    height: i32,
    dst: &mut [u8],
) -> Result<(), VnCoreError> {
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
    if is_x86_feature_detected!("avx2") {
        return convert_nv12_avx2_or_tail(src, width, height, dst);
    }
    convert_nv12_to_bgra8(src, width, height, dst)
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
fn validate_nv12_slices(
    src: &[u8],
    width: i32,
    height: i32,
    dst: &[u8],
) -> Result<(usize, usize), VnCoreError> {
    if width <= 0 || height <= 0 || (width & 1) != 0 || (height & 1) != 0 {
        return Err(VnCoreError::InvalidArg("invalid nv12 dimensions"));
    }
    let total = i64::from(width) * i64::from(height);
    if total > i64::from(MAX_PIXELS) {
        return Err(VnCoreError::InvalidArg("nv12 dimensions exceed MAX_PIXELS"));
    }
    let w = usize::try_from(width).map_err(|_| VnCoreError::InvalidArg("invalid width"))?;
    let pixels = usize::try_from(total).map_err(|_| VnCoreError::InvalidArg("invalid pixels"))?;
    if src.len() < pixels + pixels / 2 || dst.len() < pixels * 4 {
        return Err(VnCoreError::InvalidArg("nv12 buffer too small"));
    }
    Ok((w, pixels))
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
fn convert_nv12_avx2_or_tail(
    src: &[u8],
    width: i32,
    height: i32,
    dst: &mut [u8],
) -> Result<(), VnCoreError> {
    let (w, pixels) = validate_nv12_slices(src, width, height, dst)?;
    let (y_plane, uv_plane) = src[..pixels + pixels / 2].split_at(pixels);
    for (row_idx, (luma_row, dst_row)) in y_plane
        .chunks_exact(w)
        .zip(dst[..pixels * 4].chunks_exact_mut(w * 4))
        .enumerate()
    {
        let chroma_row_start = (row_idx >> 1) * w;
        let chroma_row = &uv_plane[chroma_row_start..chroma_row_start + w];
        // SAFETY: Runtime CPUID verified AVX2 support and row slices have length `>= w` / `>= w * 4`.
        let done = unsafe { super::webcam_avx2::nv12_row_avx2(luma_row, chroma_row, w, dst_row) };
        let mut x = done;
        while x < w {
            let (u, v) = (chroma_row[x], chroma_row[x + 1]);
            dst_row[x * 4..x * 4 + 4].copy_from_slice(&write_yuv_bt601(luma_row[x], u, v));
            dst_row[(x + 1) * 4..(x + 1) * 4 + 4].copy_from_slice(&write_yuv_bt601(
                luma_row[x + 1],
                u,
                v,
            ));
            x += 2;
        }
    }
    Ok(())
}

/// Dispatches `convert_yuy2_to_bgra8` to AVX2 when available, falling back to safe scalar tail.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on count overflow or undersized slices.
pub fn convert_yuy2_to_bgra8_fast(
    src: &[u8],
    pixel_count: usize,
    dst: &mut [u8],
) -> Result<(), VnCoreError> {
    let max_pixels = usize::try_from(MAX_PIXELS).unwrap_or(0);
    if pixel_count > max_pixels {
        return Err(VnCoreError::InvalidArg(
            "yuy2 pixel count exceeds MAX_PIXELS",
        ));
    }
    let req_src = pixel_count
        .checked_mul(2)
        .ok_or(VnCoreError::InvalidArg("yuy2 source overflow"))?;
    let req_dst = pixel_count
        .checked_mul(4)
        .ok_or(VnCoreError::InvalidArg("yuy2 dst overflow"))?;
    if src.len() < req_src || dst.len() < req_dst {
        return Err(VnCoreError::InvalidArg("yuy2 buffer too small"));
    }
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: Runtime CPUID verified AVX2 support and slice lengths were validated above.
        let done = unsafe { super::webcam_avx2::yuy2_to_bgra8_avx2(src, pixel_count, dst) };
        return convert_yuy2_to_bgra8(&src[done * 2..], pixel_count - done, &mut dst[done * 4..]);
    }
    convert_yuy2_to_bgra8(src, pixel_count, dst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_fast_dispatch_matches_scalar_across_tail_lengths() {
        for len in 0..=72usize {
            for is_rgba in [false, true] {
                for alpha_mode in [0, 1, 2, 3] {
                    let seed: Vec<u8> = (0..len)
                        .map(|i| u8::try_from((i * 19 + 7) & 0xFF).unwrap_or(0))
                        .collect();
                    let mut fast = seed.clone();
                    let mut scalar = seed;
                    convert_rgb_in_place_fast(&mut fast, is_rgba, alpha_mode).unwrap();
                    convert_rgb_in_place(&mut scalar, is_rgba, alpha_mode).unwrap();
                    assert_eq!(fast, scalar, "len={len} rgba={is_rgba} alpha={alpha_mode}");
                }
            }
        }
    }

    #[test]
    fn yuv_and_gray_fast_dispatch_match_scalar_across_tail_lengths() {
        for count in 0..=35usize {
            let src: Vec<u8> = (0..count)
                .map(|i| u8::try_from((i * 23 + 3) & 0xFF).unwrap_or(0))
                .collect();
            let mut fast = vec![0u8; count * 4];
            let mut scalar = vec![0u8; count * 4];
            convert_gray8_to_bgra8_fast(&src, count, &mut fast).unwrap();
            convert_gray8_to_bgra8(&src, count, &mut scalar).unwrap();
            assert_eq!(fast, scalar, "gray8 count={count}");

            let yuy2_src: Vec<u8> = (0..count * 2)
                .map(|i| u8::try_from((i * 17 + 11) & 0xFF).unwrap_or(0))
                .collect();
            convert_yuy2_to_bgra8_fast(&yuy2_src, count, &mut fast).unwrap();
            convert_yuy2_to_bgra8(&yuy2_src, count, &mut scalar).unwrap();
            assert_eq!(fast, scalar, "yuy2 count={count}");
        }
        for (w, h) in [(2, 2), (8, 2), (10, 4), (18, 4), (34, 2)] {
            let px = usize::try_from(w * h).unwrap_or(0);
            let src: Vec<u8> = (0..px + px / 2)
                .map(|i| u8::try_from((i * 13 + 5) & 0xFF).unwrap_or(0))
                .collect();
            let mut fast = vec![0u8; px * 4];
            let mut scalar = vec![0u8; px * 4];
            convert_nv12_to_bgra8_fast(&src, w, h, &mut fast).unwrap();
            convert_nv12_to_bgra8(&src, w, h, &mut scalar).unwrap();
            assert_eq!(fast, scalar, "nv12 {w}x{h}");
        }
    }
}
