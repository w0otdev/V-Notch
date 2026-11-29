//! Runtime CPUID-dispatched Liquid Glass kernels (`AVX2` on `x86_64`, safe scalar fallback otherwise).

use vnotch_core::VnCoreError;
#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
use vnotch_core::glass::ExactByteAverage;
#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
use vnotch_core::glass::blur::{MAX_DIMENSION, MAX_RADIUS};
use vnotch_core::glass::{
    RefractGatherConfig, VerticalBlurRegion, box_blur_vertical, frame_hash_128, refract_gather,
};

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

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
struct VertBlurBounds {
    height: usize,
    stride: usize,
    col_start: usize,
    col_end: usize,
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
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
        col_start: usize::try_from(region.x0).unwrap_or(0) * 4,
        col_end: usize::try_from(region.x1).unwrap_or(0) * 4,
    })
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
    let mut col_sums = vec![0i32; col_len];
    for dy in -region.radius..=region.radius {
        let sy = usize::try_from(dy.clamp(0, region.h - 1)).unwrap_or(0);
        let row = &src[sy * b.stride + b.col_start..sy * b.stride + b.col_end];
        // SAFETY: Runtime CPUID verified AVX2; `col_sums.len() == row.len()`.
        unsafe { super::glass_avx2::accum_vert_init_row_avx2(&mut col_sums, row) };
    }
    for y in 0..b.height {
        let in_y = (b.height - 1).min(y + rad + 1);
        let out_y = y.saturating_sub(rad);
        let in_row = &src[in_y * b.stride + b.col_start..in_y * b.stride + b.col_end];
        let out_row = &src[out_y * b.stride + b.col_start..out_y * b.stride + b.col_end];
        let dst_row = &mut dst[y * b.stride + b.col_start..y * b.stride + b.col_end];
        // SAFETY: Runtime CPUID verified AVX2; all slice lengths equal `col_len`.
        unsafe {
            super::glass_avx2::divide_and_slide_vert_row_avx2(
                dst_row,
                &mut col_sums,
                (in_row, out_row),
                divisor,
            );
        }
    }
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
    if cfg.adjust_color && is_x86_feature_detected!("avx2") {
        return refract_gather_avx2(src, dst, refract_map, cfg);
    }
    refract_gather(src, dst, refract_map, cfg)
}

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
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
fn run_refract_gather_avx2_chunks(
    src: &[u8],
    cell_chunks: &[[[i32; 6]; 8]],
    px_chunks: &mut [[[u8; 4]; 8]],
    stride_cfg: (usize, RefractGatherConfig),
) -> Result<(), VnCoreError> {
    use vnotch_core::glass::refraction::sample_pixel_bgr_checked;

    let (stride, cfg) = stride_cfg;
    let safe_sat = if cfg.sat_factor.is_finite() {
        cfg.sat_factor
    } else {
        1.0
    };
    let safe_bright = if cfg.bright_add.is_finite() {
        cfg.bright_add
    } else {
        0.0
    };
    for (c8, p8) in cell_chunks.iter().zip(px_chunks.iter_mut()) {
        let (mut bs, mut gs, mut rs) = ([0i32; 8], [0i32; 8], [0i32; 8]);
        for i in 0..8 {
            [bs[i], gs[i], rs[i]] = sample_pixel_bgr_checked(src, &c8[i], stride)?;
        }
        // SAFETY: Runtime CPUID verified AVX2; sampled values are in `0..=255` and floats finite.
        unsafe {
            super::glass_avx2::pack_adjusted_bgra_8_avx2((bs, gs, rs), safe_sat, safe_bright, p8);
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
}
