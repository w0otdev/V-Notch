//! WinRT `SoftwareBitmap` plane locking and strided conversion (`WebcamSurface`).

use std::ffi::c_void;

use vnotch_core::webcam::{
    PlaneCopyParams, PlaneDesc, WebcamPixelFormat, copy_validated_plane,
    validate_surface_write_args,
};
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapBufferAccessMode, BitmapPixelFormat, SoftwareBitmap,
};
use windows::Win32::Foundation::{E_INVALIDARG, S_OK};
use windows::Win32::System::WinRT::IMemoryBufferByteAccess;
use windows::core::{IUnknown, Interface};

/// Destination buffer parameters for [`write_surface`].
#[derive(Debug, Clone, Copy)]
pub struct SurfaceWriteTarget {
    /// Caller-owned `BGRA8` destination buffer.
    pub dst: *mut u8,
    /// Destination row stride in bytes (`>= width * 4`).
    pub pitch: i32,
    /// Expected width in pixels.
    pub width: i32,
    /// Expected height in pixels.
    pub height: i32,
}

/// Copies and converts a WinRT `ISoftwareBitmap` into a caller-supplied strided `BGRA8` buffer.
///
/// Matches `WebcamSurface.cpp:9-62` behavior identically:
/// - `Bgra8`, `Rgba8`, and `Gray8` lock directly without WinRT conversion.
/// - Non-direct formats (`Nv12`, `Yuy2`, `Rgba16`, etc.) delegate to `SoftwareBitmap::ConvertWithAlpha`.
/// - Returns raw `HRESULT` (`S_OK`, `E_INVALIDARG`, `E_NOINTERFACE`, or WinRT failure code).
///
/// # Safety
/// If `source_unknown != 0`, it must be a valid borrowed `IUnknown*` COM pointer.
/// If `out.dst` is non-null, it must point to at least `out.pitch * out.height` writable bytes.
#[must_use]
pub unsafe fn write_surface(source_unknown: isize, out: SurfaceWriteTarget) -> i32 {
    if source_unknown == 0
        || out.dst.is_null()
        || validate_surface_write_args(out.width, out.height, out.pitch).is_err()
    {
        return E_INVALIDARG.0;
    }
    // SAFETY: Caller guarantees `source_unknown` is a valid borrowed `IUnknown*` and `out.dst`
    // has at least `out.pitch * out.height` writable bytes.
    match unsafe { write_surface_inner(source_unknown, out) } {
        Ok(()) => S_OK.0,
        Err(hr) => hr,
    }
}

unsafe fn write_surface_inner(source_unknown: isize, out: SurfaceWriteTarget) -> Result<(), i32> {
    let raw_src = source_unknown as *mut c_void;
    // SAFETY: `source_unknown` was checked non-zero and borrowed from caller.
    let unk = unsafe { IUnknown::from_raw_borrowed(&raw_src) }.ok_or(E_INVALIDARG.0)?;
    let raw_bmp: SoftwareBitmap = unk.cast().map_err(|e| e.code().0)?;
    if raw_bmp.PixelWidth().map_err(|e| e.code().0)? != out.width
        || raw_bmp.PixelHeight().map_err(|e| e.code().0)? != out.height
    {
        return Err(E_INVALIDARG.0);
    }
    let (bitmap, format) = normalize_direct_bitmap(raw_bmp)?;
    let alpha_mode = bitmap.BitmapAlphaMode().map_err(|e| e.code().0)?.0;
    // SAFETY: `out.dst` has at least `out.pitch * out.height` writable bytes per caller contract.
    unsafe { copy_locked_bitmap_plane(&bitmap, format, alpha_mode, out) }
}

fn normalize_direct_bitmap(
    bitmap: SoftwareBitmap,
) -> Result<(SoftwareBitmap, WebcamPixelFormat), i32> {
    let format = bitmap.BitmapPixelFormat().map_err(|e| e.code().0)?;
    match format {
        BitmapPixelFormat::Bgra8 => Ok((bitmap, WebcamPixelFormat::Bgra8)),
        BitmapPixelFormat::Rgba8 => Ok((bitmap, WebcamPixelFormat::Rgba8)),
        BitmapPixelFormat::Gray8 => Ok((bitmap, WebcamPixelFormat::Gray8)),
        _ => {
            let converted = SoftwareBitmap::ConvertWithAlpha(
                &bitmap,
                BitmapPixelFormat::Bgra8,
                BitmapAlphaMode::Premultiplied,
            )
            .map_err(|e| e.code().0)?;
            Ok((converted, WebcamPixelFormat::Bgra8))
        }
    }
}

unsafe fn copy_locked_bitmap_plane(
    bitmap: &SoftwareBitmap,
    format: WebcamPixelFormat,
    alpha_mode: i32,
    out: SurfaceWriteTarget,
) -> Result<(), i32> {
    let locked = bitmap
        .LockBuffer(BitmapBufferAccessMode::Read)
        .map_err(|e| e.code().0)?;
    let plane = locked.GetPlaneDescription(0).map_err(|e| e.code().0)?;
    let reference = locked.CreateReference().map_err(|e| e.code().0)?;
    let access: IMemoryBufferByteAccess = reference.cast().map_err(|e| e.code().0)?;
    let mut pixels_ptr: *mut u8 = core::ptr::null_mut();
    let mut capacity: u32 = 0;
    // SAFETY: Valid COM interface `IMemoryBufferByteAccess` obtained from live `IMemoryBufferReference`.
    unsafe { access.GetBuffer(&raw mut pixels_ptr, &raw mut capacity) }.map_err(|e| e.code().0)?;
    if pixels_ptr.is_null() || plane.Width < out.width || plane.Height < out.height {
        return Err(E_INVALIDARG.0);
    }
    let params = PlaneCopyParams {
        desc: PlaneDesc {
            width: out.width,
            height: out.height,
            start_index: plane.StartIndex,
            stride: plane.Stride,
            buffer_capacity: capacity,
        },
        format,
        alpha_mode,
        dst_pitch: out.pitch,
    };
    // SAFETY: `pixels_ptr` is pinned by `reference` for `capacity` bytes; `out.dst` validated by caller.
    unsafe { copy_raw_plane(pixels_ptr, capacity, &params, out) }
}

unsafe fn copy_raw_plane(
    pixels_ptr: *const u8,
    capacity: u32,
    params: &PlaneCopyParams,
    out: SurfaceWriteTarget,
) -> Result<(), i32> {
    let dst_len = usize::try_from(out.pitch)
        .ok()
        .and_then(|p| {
            usize::try_from(out.height)
                .ok()
                .and_then(|h| p.checked_mul(h))
        })
        .ok_or(E_INVALIDARG.0)?;
    // SAFETY: `pixels_ptr` has `capacity` readable bytes and `out.dst` has `dst_len` writable bytes.
    let (src_slice, dst_slice) = unsafe {
        (
            core::slice::from_raw_parts(pixels_ptr, capacity as usize),
            core::slice::from_raw_parts_mut(out.dst, dst_len),
        )
    };
    copy_validated_plane(src_slice, params, dst_slice).map_err(|_| E_INVALIDARG.0)
}
