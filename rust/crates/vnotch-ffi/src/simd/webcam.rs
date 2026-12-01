//! Runtime CPUID-dispatched webcam pixel converters (`AVX2` on `x86_64`, safe fallback otherwise).

use vnotch_core::VnCoreError;
use vnotch_core::webcam::{
    MAX_PIXELS, convert_gray8_to_bgra8, convert_nv12_to_bgra8, convert_rgb_in_place,
    convert_rgb24_to_bgra8, convert_yuy2_to_bgra8,
};
#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
use vnotch_core::webcam::{
    PlaneCopyParams, WebcamPixelFormat, validate_nv12_bounds, validate_packed_plane,
    write_yuv_bt601,
};
#[cfg(not(all(target_arch = "x86_64", feature = "ffi-exports", not(miri))))]
use vnotch_core::webcam::{PlaneCopyParams, copy_validated_plane};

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
    let mut y_pairs = y_plane.chunks_exact(w * 2);
    let mut d_pairs = dst[..pixels * 4].chunks_exact_mut(w * 8);
    for (pair_idx, (y2, d2)) in y_pairs.by_ref().zip(d_pairs.by_ref()).enumerate() {
        let (y_top, y_bot) = y2.split_at(w);
        let (d_top, d_bot) = d2.split_at_mut(w * 4);
        let chroma_row = &uv_plane[pair_idx * w..(pair_idx + 1) * w];
        // SAFETY: Runtime CPUID verified AVX2 support and row slices have length `>= w` / `>= w * 4`.
        let done = unsafe {
            super::webcam_avx2::nv12_two_rows_avx2((y_top, y_bot), chroma_row, w, (d_top, d_bot))
        };
        nv12_pair_tail((done, w), (y_top, y_bot), chroma_row, &mut (d_top, d_bot));
    }
    Ok(())
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
fn nv12_pair_tail(
    span: (usize, usize),
    y_pair: (&[u8], &[u8]),
    chroma_row: &[u8],
    dst_pair: &mut (&mut [u8], &mut [u8]),
) {
    let (mut x, width) = span;
    while x < width {
        let (u, v) = (chroma_row[x], chroma_row[x + 1]);
        dst_pair.0[x * 4..x * 4 + 4].copy_from_slice(&write_yuv_bt601(y_pair.0[x], u, v));
        dst_pair.0[(x + 1) * 4..(x + 1) * 4 + 4].copy_from_slice(&write_yuv_bt601(
            y_pair.0[x + 1],
            u,
            v,
        ));
        dst_pair.1[x * 4..x * 4 + 4].copy_from_slice(&write_yuv_bt601(y_pair.1[x], u, v));
        dst_pair.1[(x + 1) * 4..(x + 1) * 4 + 4].copy_from_slice(&write_yuv_bt601(
            y_pair.1[x + 1],
            u,
            v,
        ));
        x += 2;
    }
}

/// Dispatches `convert_rgb24_to_bgra8` to AVX2 when available, falling back to safe scalar tail.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on count overflow or undersized slices.
pub fn convert_rgb24_to_bgra8_fast(
    src: &[u8],
    pixel_count: usize,
    is_bgr: bool,
    dst: &mut [u8],
) -> Result<(), VnCoreError> {
    let max_pixels = usize::try_from(MAX_PIXELS).unwrap_or(0);
    if pixel_count > max_pixels {
        return Err(VnCoreError::InvalidArg(
            "rgb24 pixel count exceeds MAX_PIXELS",
        ));
    }
    let req_src = pixel_count
        .checked_mul(3)
        .ok_or(VnCoreError::InvalidArg("rgb24 source overflow"))?;
    let req_dst = pixel_count
        .checked_mul(4)
        .ok_or(VnCoreError::InvalidArg("rgb24 dst overflow"))?;
    if src.len() < req_src || dst.len() < req_dst {
        return Err(VnCoreError::InvalidArg("rgb24 buffer too small"));
    }
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: Runtime CPUID verified AVX2 support and slice lengths were validated above.
        let done =
            unsafe { super::webcam_avx2::rgb24_to_bgra8_avx2(src, pixel_count, is_bgr, dst) };
        return convert_rgb24_to_bgra8(
            &src[done * 3..],
            pixel_count - done,
            is_bgr,
            &mut dst[done * 4..],
        );
    }
    convert_rgb24_to_bgra8(src, pixel_count, is_bgr, dst)
}

/// Dispatches `copy_validated_plane` to AVX2 pixel kernels when supported.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on invalid geometry or undersized slices.
pub fn copy_validated_plane_fast(
    src: &[u8],
    params: &PlaneCopyParams,
    dst: &mut [u8],
) -> Result<(), VnCoreError> {
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
    if is_x86_feature_detected!("avx2") {
        if params.format == WebcamPixelFormat::Nv12 {
            return copy_nv12_plane_avx2(src, params, dst);
        }
        return copy_packed_plane_avx2(src, params, dst);
    }
    #[cfg(not(all(target_arch = "x86_64", feature = "ffi-exports", not(miri))))]
    {
        copy_validated_plane(src, params, dst)
    }
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
    vnotch_core::webcam::copy_validated_plane(src, params, dst)
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
fn copy_nv12_plane_avx2(
    src: &[u8],
    params: &PlaneCopyParams,
    dst: &mut [u8],
) -> Result<(), VnCoreError> {
    let (w, h, start_u, stride_u, dst_pitch) = validate_nv12_bounds(src, params, dst.len())?;
    if stride_u == w
        && dst_pitch == w * 4
        && i64::from(params.desc.width) * i64::from(params.desc.height) <= i64::from(MAX_PIXELS)
    {
        return convert_nv12_avx2_or_tail(
            &src[start_u..],
            params.desc.width,
            params.desc.height,
            dst,
        );
    }
    let uv_base = start_u + h * stride_u;
    for pair_idx in 0..(h / 2) {
        let row0 = pair_idx * 2;
        let y_top = &src[start_u + row0 * stride_u..start_u + row0 * stride_u + w];
        let y_bot = &src[start_u + (row0 + 1) * stride_u..start_u + (row0 + 1) * stride_u + w];
        let chroma = &src[uv_base + pair_idx * stride_u..uv_base + pair_idx * stride_u + w];
        let (d0_part, rest) = dst[row0 * dst_pitch..].split_at_mut(dst_pitch);
        let d_top = &mut d0_part[..w * 4];
        let d_bot = &mut rest[..w * 4];
        // SAFETY: Runtime CPUID verified AVX2 support and slices hold `>= w` / `>= w * 4` bytes.
        let done = unsafe {
            super::webcam_avx2::nv12_two_rows_avx2((y_top, y_bot), chroma, w, (d_top, d_bot))
        };
        nv12_pair_tail((done, w), (y_top, y_bot), chroma, &mut (d_top, d_bot));
    }
    Ok(())
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
fn copy_packed_plane_avx2(
    src: &[u8],
    params: &PlaneCopyParams,
    dst: &mut [u8],
) -> Result<(), VnCoreError> {
    let bpp = match params.format {
        WebcamPixelFormat::Gray8 => 1,
        WebcamPixelFormat::Yuy2 => 2,
        WebcamPixelFormat::Rgb24 | WebcamPixelFormat::Bgr24 => 3,
        WebcamPixelFormat::Bgra8 | WebcamPixelFormat::Rgba8 => 4,
        WebcamPixelFormat::Nv12 => unreachable!(),
    };
    let plane = validate_packed_plane(params, bpp, src.len(), dst.len())?;
    let total_px = plane.width * plane.height;
    let is_contiguous = plane.stride == i64::try_from(plane.row_bytes).unwrap_or(i64::MAX)
        && plane.dst_pitch == plane.dst_row_bytes
        && i32::try_from(plane.dst_row_bytes * plane.height).is_ok();
    if is_contiguous {
        let start = usize::try_from(plane.start_index)
            .map_err(|_| VnCoreError::InvalidArg("invalid start index"))?;
        return convert_packed_slice_fast(
            &src[start..start + plane.row_bytes * plane.height],
            total_px,
            params,
            &mut dst[..plane.dst_row_bytes * plane.height],
        );
    }
    for row in 0..plane.height {
        let src_off = plane.start_index + i64::try_from(row).unwrap_or(0) * plane.stride;
        let src_idx =
            usize::try_from(src_off).map_err(|_| VnCoreError::InvalidArg("negative row offset"))?;
        let dst_idx = row * plane.dst_pitch;
        convert_packed_slice_fast(
            &src[src_idx..src_idx + plane.row_bytes],
            plane.width,
            params,
            &mut dst[dst_idx..dst_idx + plane.dst_row_bytes],
        )?;
    }
    Ok(())
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
fn convert_packed_slice_fast(
    src: &[u8],
    pixel_count: usize,
    params: &PlaneCopyParams,
    dst: &mut [u8],
) -> Result<(), VnCoreError> {
    match params.format {
        WebcamPixelFormat::Bgra8 | WebcamPixelFormat::Rgba8 => {
            dst.copy_from_slice(src);
            let is_rgba = params.format == WebcamPixelFormat::Rgba8;
            if is_rgba || params.alpha_mode != 0 {
                convert_rgb_in_place_fast(dst, is_rgba, params.alpha_mode)?;
            }
            Ok(())
        }
        WebcamPixelFormat::Gray8 => convert_gray8_to_bgra8_fast(src, pixel_count, dst),
        WebcamPixelFormat::Yuy2 => convert_yuy2_to_bgra8_fast(src, pixel_count, dst),
        WebcamPixelFormat::Rgb24 => convert_rgb24_to_bgra8_fast(src, pixel_count, false, dst),
        WebcamPixelFormat::Bgr24 => convert_rgb24_to_bgra8_fast(src, pixel_count, true, dst),
        WebcamPixelFormat::Nv12 => Err(VnCoreError::InvalidArg("nv12 requires planar path")),
    }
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

    #[test]
    fn rgb24_and_plane_copy_fast_match_scalar() {
        for count in 0..=35usize {
            for is_bgr in [false, true] {
                let src: Vec<u8> = (0..count * 3)
                    .map(|i| u8::try_from((i * 29 + 7) & 0xFF).unwrap_or(0))
                    .collect();
                let mut fast = vec![0u8; count * 4];
                let mut scalar = vec![0u8; count * 4];
                convert_rgb24_to_bgra8_fast(&src, count, is_bgr, &mut fast).unwrap();
                convert_rgb24_to_bgra8(&src, count, is_bgr, &mut scalar).unwrap();
                assert_eq!(fast, scalar, "rgb24 count={count} bgr={is_bgr}");
            }
        }
        let nv12_src: Vec<u8> = (0usize..(18 * 4 * 3 / 2))
            .map(|i| u8::try_from((i.wrapping_mul(17) + 11) & 0xFF).unwrap_or(0))
            .collect();
        let params = PlaneCopyParams {
            desc: vnotch_core::webcam::PlaneDesc {
                width: 18,
                height: 4,
                start_index: 0,
                stride: 18,
                buffer_capacity: u32::try_from(nv12_src.len()).unwrap_or(0),
            },
            format: vnotch_core::webcam::WebcamPixelFormat::Nv12,
            alpha_mode: 0,
            dst_pitch: 18 * 4 + 16,
        };
        let mut p_fast = vec![0u8; (18 * 4 + 16) * 4];
        let mut p_scalar = vec![0u8; (18 * 4 + 16) * 4];
        copy_validated_plane_fast(&nv12_src, &params, &mut p_fast).unwrap();
        vnotch_core::webcam::copy_validated_plane(&nv12_src, &params, &mut p_scalar).unwrap();
        assert_eq!(p_fast, p_scalar);
    }
}
