//! Plane, stride, crop, and GPU dimension validation plus strided plane conversion.

use crate::error::VnCoreError;
use crate::webcam::pixels::{
    convert_gray8_to_bgra8, convert_nv12_row, convert_nv12_to_bgra8, convert_rgb_in_place,
    convert_rgb24_to_bgra8, convert_yuy2_to_bgra8,
};
use crate::webcam::{MAX_GPU_DIMENSION, MAX_PIXELS, WebcamPixelFormat};

/// Descriptor for a locked `BitmapBuffer` plane (`StartIndex` and signed `Stride`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaneDesc {
    /// Image width in pixels (`> 0`).
    pub width: i32,
    /// Image height in pixels (`> 0`).
    pub height: i32,
    /// Byte offset of row `0` within the locked buffer (`>= 0`).
    pub start_index: i32,
    /// Signed row stride in bytes (negative for bottom-up bitmaps).
    pub stride: i32,
    /// Reported byte capacity of the locked plane buffer.
    pub buffer_capacity: u32,
}

/// Parameters for validating and copying/converting a plane into strided `BGRA8`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaneCopyParams {
    /// Source plane layout.
    pub desc: PlaneDesc,
    /// Source pixel format.
    pub format: WebcamPixelFormat,
    /// WinRT `BitmapAlphaMode` (`0 = Premultiplied, 1 = Straight, 2 = Ignore`).
    pub alpha_mode: i32,
    /// Destination row stride in bytes (`>= width * 4`).
    pub dst_pitch: i32,
}

/// Validated byte geometry derived from [`PlaneDesc`] without integer overflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValidatedPlane {
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
    /// Validated source row width in bytes.
    pub row_bytes: usize,
    /// Destination row width in bytes (`width * 4`).
    pub dst_row_bytes: usize,
    /// Destination pitch in bytes.
    pub dst_pitch: usize,
    /// Signed start byte index as `i64`.
    pub start_index: i64,
    /// Signed source stride as `i64`.
    pub stride: i64,
}

/// Validates GPU texture dimensions (`1..=8192` in both axes).
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `width` or `height` is outside `1..=MAX_GPU_DIMENSION`.
pub fn validate_gpu_dimensions(width: i32, height: i32) -> Result<(u32, u32), VnCoreError> {
    if width <= 0 || height <= 0 || width > MAX_GPU_DIMENSION || height > MAX_GPU_DIMENSION {
        return Err(VnCoreError::InvalidArg(
            "gpu surface dimensions must be in 1..=8192",
        ));
    }
    let w = u32::try_from(width).map_err(|_| VnCoreError::InvalidArg("invalid gpu width"))?;
    let h = u32::try_from(height).map_err(|_| VnCoreError::InvalidArg("invalid gpu height"))?;
    Ok((w, h))
}

/// Validates top-level `vn_webcam_write_surface` dimensions and destination pitch.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on non-positive dimensions, width > `MAX_PIXELS`,
/// or `pitch < width * 4`.
pub fn validate_surface_write_args(width: i32, height: i32, pitch: i32) -> Result<(), VnCoreError> {
    if width <= 0 || height <= 0 || width > MAX_PIXELS {
        return Err(VnCoreError::InvalidArg(
            "surface dimensions must be positive and fit i32 pixels",
        ));
    }
    let min_pitch = i64::from(width) * 4;
    if i64::from(pitch) < min_pitch {
        return Err(VnCoreError::InvalidArg(
            "destination pitch smaller than row bytes",
        ));
    }
    Ok(())
}

/// Validates a packed single-plane `PlaneDesc` against source and destination buffer bounds.
///
/// Matches `WebcamSurface.cpp:30-35` exactly, including negative bottom-up strides.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` when any dimension, stride, offset, or capacity bound fails.
pub fn validate_packed_plane(
    params: &PlaneCopyParams,
    bytes_per_pixel: i64,
    src_len: usize,
    dst_len: usize,
) -> Result<ValidatedPlane, VnCoreError> {
    let desc = &params.desc;
    validate_surface_write_args(desc.width, desc.height, params.dst_pitch)?;
    if bytes_per_pixel <= 0 {
        return Err(VnCoreError::InvalidArg("invalid bytes per pixel"));
    }
    let row_bytes_i64 = i64::from(desc.width) * bytes_per_pixel;
    check_packed_source_bounds(desc, row_bytes_i64, src_len)?;
    build_validated_plane(desc, row_bytes_i64, params.dst_pitch, dst_len)
}

fn check_packed_source_bounds(
    desc: &PlaneDesc,
    row_bytes_i64: i64,
    src_len: usize,
) -> Result<(), VnCoreError> {
    let start = i64::from(desc.start_index);
    let stride = i64::from(desc.stride);
    let last = start + i64::from(desc.height - 1) * stride;
    let cap = i64::from(desc.buffer_capacity);
    if start < 0
        || last < 0
        || stride.abs() < row_bytes_i64
        || start.max(last) + row_bytes_i64 > cap
        || cap > i64::try_from(src_len).unwrap_or(i64::MAX)
    {
        return Err(VnCoreError::InvalidArg(
            "source plane bounds exceed buffer capacity",
        ));
    }
    Ok(())
}

fn build_validated_plane(
    desc: &PlaneDesc,
    row_bytes_i64: i64,
    dst_pitch: i32,
    dst_len: usize,
) -> Result<ValidatedPlane, VnCoreError> {
    let width =
        usize::try_from(desc.width).map_err(|_| VnCoreError::InvalidArg("invalid width"))?;
    let height =
        usize::try_from(desc.height).map_err(|_| VnCoreError::InvalidArg("invalid height"))?;
    let dst_pitch_u =
        usize::try_from(dst_pitch).map_err(|_| VnCoreError::InvalidArg("invalid dst pitch"))?;
    let required_dst = dst_pitch_u
        .checked_mul(height)
        .ok_or(VnCoreError::InvalidArg("destination byte overflow"))?;
    if dst_len < required_dst {
        return Err(VnCoreError::InvalidArg(
            "destination buffer smaller than pitch * height",
        ));
    }
    let row_bytes =
        usize::try_from(row_bytes_i64).map_err(|_| VnCoreError::InvalidArg("invalid row bytes"))?;
    Ok(ValidatedPlane {
        width,
        height,
        row_bytes,
        dst_row_bytes: width * 4,
        dst_pitch: dst_pitch_u,
        start_index: i64::from(desc.start_index),
        stride: i64::from(desc.stride),
    })
}

/// Validates plane geometry and copies/converts `src` into strided `BGRA8` `dst`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on invalid bounds, odd NV12 dimensions, or undersized slices.
pub fn copy_validated_plane(
    src: &[u8],
    params: &PlaneCopyParams,
    dst: &mut [u8],
) -> Result<(), VnCoreError> {
    if params.format == WebcamPixelFormat::Nv12 {
        return copy_nv12_plane(src, params, dst);
    }
    let bpp = match params.format {
        WebcamPixelFormat::Gray8 => 1,
        WebcamPixelFormat::Yuy2 => 2,
        WebcamPixelFormat::Rgb24 | WebcamPixelFormat::Bgr24 => 3,
        WebcamPixelFormat::Bgra8 | WebcamPixelFormat::Rgba8 => 4,
        WebcamPixelFormat::Nv12 => unreachable!(),
    };
    let plane = validate_packed_plane(params, bpp, src.len(), dst.len())?;
    copy_packed_rows(src, &plane, params, dst)
}

fn copy_packed_rows(
    src: &[u8],
    plane: &ValidatedPlane,
    params: &PlaneCopyParams,
    dst: &mut [u8],
) -> Result<(), VnCoreError> {
    let dst_total_i32 = plane
        .dst_row_bytes
        .checked_mul(plane.height)
        .and_then(|bytes| i32::try_from(bytes).ok());
    let is_contiguous = plane.stride == i64::try_from(plane.row_bytes).unwrap_or(i64::MAX)
        && plane.dst_pitch == plane.dst_row_bytes
        && dst_total_i32.is_some();
    if is_contiguous {
        let start = usize::try_from(plane.start_index)
            .map_err(|_| VnCoreError::InvalidArg("invalid start index"))?;
        let src_total = plane.row_bytes * plane.height;
        let dst_total = plane.dst_row_bytes * plane.height;
        return convert_row_slice(
            &src[start..start + src_total],
            plane.width * plane.height,
            params,
            &mut dst[..dst_total],
        );
    }
    for row in 0..plane.height {
        let src_off = plane.start_index + i64::try_from(row).unwrap_or(0) * plane.stride;
        let src_idx =
            usize::try_from(src_off).map_err(|_| VnCoreError::InvalidArg("negative row offset"))?;
        let dst_idx = row * plane.dst_pitch;
        convert_row_slice(
            &src[src_idx..src_idx + plane.row_bytes],
            plane.width,
            params,
            &mut dst[dst_idx..dst_idx + plane.dst_row_bytes],
        )?;
    }
    Ok(())
}

fn convert_row_slice(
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
                convert_rgb_in_place(dst, is_rgba, params.alpha_mode)?;
            }
            Ok(())
        }
        WebcamPixelFormat::Gray8 => convert_gray8_to_bgra8(src, pixel_count, dst),
        WebcamPixelFormat::Yuy2 => convert_yuy2_to_bgra8(src, pixel_count, dst),
        WebcamPixelFormat::Rgb24 => convert_rgb24_to_bgra8(src, pixel_count, false, dst),
        WebcamPixelFormat::Bgr24 => convert_rgb24_to_bgra8(src, pixel_count, true, dst),
        WebcamPixelFormat::Nv12 => Err(VnCoreError::InvalidArg("nv12 requires planar path")),
    }
}

/// Validates `NV12` planar geometry and returns `(width, height, start_index, stride, dst_pitch)`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on odd/invalid dimensions, stride, or undersized slices.
pub fn validate_nv12_bounds(
    src: &[u8],
    params: &PlaneCopyParams,
    dst_len: usize,
) -> Result<(usize, usize, usize, usize, usize), VnCoreError> {
    let desc = &params.desc;
    if (desc.width & 1) != 0 || (desc.height & 1) != 0 {
        return Err(VnCoreError::InvalidArg(
            "nv12 plane requires even dimensions",
        ));
    }
    validate_surface_write_args(desc.width, desc.height, params.dst_pitch)?;
    let start = i64::from(desc.start_index);
    let stride = i64::from(desc.stride);
    let cap = i64::from(desc.buffer_capacity);
    if start < 0 || stride < i64::from(desc.width) {
        return Err(VnCoreError::InvalidArg("invalid nv12 start or stride"));
    }
    let total_planes_h = i64::from(desc.height) + i64::from(desc.height / 2);
    let required_end = start + (total_planes_h - 1) * stride + i64::from(desc.width);
    if required_end > cap || cap > i64::try_from(src.len()).unwrap_or(i64::MAX) {
        return Err(VnCoreError::InvalidArg("nv12 buffer too small"));
    }
    let width =
        usize::try_from(desc.width).map_err(|_| VnCoreError::InvalidArg("invalid width"))?;
    let height =
        usize::try_from(desc.height).map_err(|_| VnCoreError::InvalidArg("invalid height"))?;
    let dst_pitch =
        usize::try_from(params.dst_pitch).map_err(|_| VnCoreError::InvalidArg("invalid pitch"))?;
    if dst_len < dst_pitch * height {
        return Err(VnCoreError::InvalidArg("nv12 destination too small"));
    }
    let start_u = usize::try_from(start).map_err(|_| VnCoreError::InvalidArg("invalid start"))?;
    let stride_u =
        usize::try_from(stride).map_err(|_| VnCoreError::InvalidArg("invalid stride"))?;
    Ok((width, height, start_u, stride_u, dst_pitch))
}

fn copy_nv12_plane(
    src: &[u8],
    params: &PlaneCopyParams,
    dst: &mut [u8],
) -> Result<(), VnCoreError> {
    let (w, h, start_u, stride_u, dst_pitch) = validate_nv12_bounds(src, params, dst.len())?;
    let within_max_pixels =
        i64::from(params.desc.width) * i64::from(params.desc.height) <= i64::from(MAX_PIXELS);
    if stride_u == w && dst_pitch == w * 4 && within_max_pixels {
        return convert_nv12_to_bgra8(&src[start_u..], params.desc.width, params.desc.height, dst);
    }
    let uv_base = start_u + h * stride_u;
    for row in 0..h {
        let luma_off = start_u + row * stride_u;
        let chroma_off = uv_base + (row >> 1) * stride_u;
        let dst_off = row * dst_pitch;
        convert_nv12_row(
            &src[luma_off..luma_off + w],
            &src[chroma_off..chroma_off + w],
            &mut dst[dst_off..dst_off + w * 4],
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn surface_write_args_allow_tall_planes_exceeding_max_pixels() {
        assert!(validate_surface_write_args(16_384, 65_536, 16_384 * 4).is_ok());
        assert!(validate_surface_write_args(MAX_PIXELS, 2, MAX_PIXELS * 4).is_ok());
        assert!(validate_surface_write_args(MAX_PIXELS + 1, 1, i32::MAX).is_err());
    }

    #[test]
    fn gpu_dimension_validation_matches_golden_bounds() {
        assert_eq!(validate_gpu_dimensions(64, 64).unwrap(), (64, 64));
        assert_eq!(validate_gpu_dimensions(8192, 8192).unwrap(), (8192, 8192));
        for (w, h) in [(0, 64), (64, 0), (-1, 64), (64, -1), (8193, 64), (64, 8193)] {
            assert!(validate_gpu_dimensions(w, h).is_err(), "w={w} h={h}");
        }
    }

    #[test]
    fn negative_bottom_up_stride_copies_rows_in_reverse() {
        let src = [10u8, 20, 30, 40];
        let mut dst = [0xA5u8; 2 * 12];
        let params = PlaneCopyParams {
            desc: PlaneDesc {
                width: 2,
                height: 2,
                start_index: 2,
                stride: -2,
                buffer_capacity: 4,
            },
            format: WebcamPixelFormat::Gray8,
            alpha_mode: 2,
            dst_pitch: 12,
        };
        copy_validated_plane(&src, &params, &mut dst).unwrap();
        assert_eq!(&dst[0..8], &[30, 30, 30, 255, 40, 40, 40, 255]);
        assert_eq!(&dst[8..12], &[0xA5; 4]);
        assert_eq!(&dst[12..20], &[10, 10, 10, 255, 20, 20, 20, 255]);
        assert_eq!(&dst[20..24], &[0xA5; 4]);
    }

    #[test]
    fn rejects_overflow_and_undersized_plane_bounds() {
        let src = [0u8; 64];
        let mut dst = [0u8; 64];
        let overflow = PlaneCopyParams {
            desc: PlaneDesc {
                width: 536_870_912,
                height: 1,
                start_index: 0,
                stride: 2_147_483_647,
                buffer_capacity: 64,
            },
            format: WebcamPixelFormat::Bgra8,
            alpha_mode: 0,
            dst_pitch: 2_147_483_647,
        };
        assert!(copy_validated_plane(&src, &overflow, &mut dst).is_err());

        let underflow_stride = PlaneCopyParams {
            desc: PlaneDesc {
                width: 2,
                height: 3,
                start_index: 2,
                stride: -2,
                buffer_capacity: 16,
            },
            format: WebcamPixelFormat::Gray8,
            alpha_mode: 2,
            dst_pitch: 8,
        };
        assert!(copy_validated_plane(&src, &underflow_stride, &mut dst).is_err());
    }

    proptest! {
        #![proptest_config(crate::webcam::miri_safe_proptest_config())]

        #[test]
        fn strided_copy_preserves_padding_bytes_and_rejects_bad_pitch(
            w in 1i32..16,
            h in 1i32..8,
            pad in 0i32..16,
            top_pad in 0usize..8,
        ) {
            let wu = usize::try_from(w).unwrap();
            let hu = usize::try_from(h).unwrap();
            let row_bytes = wu * 4;
            let src_stride = row_bytes + 4;
            let cap = top_pad + hu * src_stride;
            let src = vec![0x42u8; cap];
            let dst_pitch = i32::try_from(row_bytes).unwrap() + pad;
            let dst_pitch_u = usize::try_from(dst_pitch).unwrap();
            let mut dst = vec![0xCDu8; dst_pitch_u * hu];
            let params = PlaneCopyParams {
                desc: PlaneDesc {
                    width: w,
                    height: h,
                    start_index: i32::try_from(top_pad).unwrap(),
                    stride: i32::try_from(src_stride).unwrap(),
                    buffer_capacity: u32::try_from(cap).unwrap(),
                },
                format: WebcamPixelFormat::Bgra8,
                alpha_mode: 0,
                dst_pitch,
            };
            copy_validated_plane(&src, &params, &mut dst).unwrap();
            for row in 0..hu {
                let row_off = row * dst_pitch_u;
                prop_assert!(dst[row_off..row_off + row_bytes].iter().all(|&b| b == 0x42));
                prop_assert!(dst[row_off + row_bytes..row_off + dst_pitch_u].iter().all(|&b| b == 0xCD));
            }
            if w > 1 {
                let mut bad = params;
                bad.dst_pitch = i32::try_from(row_bytes).unwrap() - 1;
                prop_assert!(copy_validated_plane(&src, &bad, &mut dst).is_err());
            }
        }
    }
}
