//! Minimal M12 `D3D9Presenter` seam trait and registry hook for M13 webcam presentation.
//!
//! Avoids duplicating M12's full `D3D9Presenter` while allowing M13's `vn_webcam_acquire_frame`
//! to upload CPU BGRA8 frames and `StretchRect` GPU frames onto `D3D9Presenter` once M12 merges.

use std::ffi::c_void;
use std::sync::{Arc, OnceLock};

use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Graphics::Direct3D9::{
    D3DLOCKED_RECT, D3DTEXF_NONE, IDirect3DDevice9Ex, IDirect3DSurface9,
};
use windows::core::Interface;

/// Narrow presenter seam implemented by M12's `D3D9Presenter` or test doubles.
pub trait WebcamPresenterSeam: Send + Sync {
    /// Returns the borrowed persistent `IDirect3DSurface9*` render target (`render_target9`).
    fn surface9_ptr(&self) -> isize;

    /// Returns the borrowed lockable `IDirect3DSurface9*` upload surface (`webcam_upload9`), or `0`.
    fn upload_surface9_ptr(&self) -> isize;

    /// Returns the borrowed `IDirect3DDevice9Ex*`, or `0`.
    fn device9_ptr(&self) -> isize;

    /// Returns the `(width, height)` capacity of the presenter surface.
    fn max_dimensions(&self) -> (i32, i32);

    /// Uploads tightly-packed `BGRA8` CPU pixels into `webcam_upload9` and blits to `render_target9`.
    ///
    /// # Errors
    /// Returns the failing Win32/D3D9 `HRESULT` on lock, dimension mismatch, or `StretchRect` error.
    fn upload_cpu_bgra8(&self, width: i32, height: i32, pixels: &[u8]) -> Result<(), i32>;

    /// Blits `webcam_upload9` into `render_target9` after GPU `SurfaceCopy::present` succeeds.
    ///
    /// # Errors
    /// Returns the failing Win32/D3D9 `HRESULT` on `StretchRect` failure.
    fn present_upload_to_render_target(&self) -> Result<(), i32>;

    /// Invokes `f(device9_ptr, max_dimensions)` while holding the presenter lock across `from_raw_device9`.
    fn with_locked_device9(&self, f: &mut dyn FnMut(isize, (i32, i32)));

    /// Executes `copy_fn(upload_surface9_ptr)` and, on `hr == 0`, blits `webcam_upload9` to
    /// `render_target9` while holding one presenter lock, returning `(hr, width, height, surface9_ptr)`.
    fn present_gpu_upload(
        &self,
        copy_fn: &mut dyn FnMut(isize) -> (i32, i32, i32),
    ) -> (i32, i32, i32, isize);
}

/// Borrowed D3D9 COM interface bundle used by [`upload_cpu_bgra8_to_d3d9`].
#[derive(Debug, Clone, Copy)]
pub struct D3D9UploadTarget {
    /// Borrowed `IDirect3DDevice9Ex*`.
    pub device9_ptr: isize,
    /// Borrowed lockable `IDirect3DSurface9*` upload surface (`webcam_upload9`).
    pub upload_ptr: isize,
    /// Borrowed persistent `IDirect3DSurface9*` render target (`render_target9`).
    pub render_target_ptr: isize,
}

/// Callback type registered by M12 `sys::m12::d3d9_presenter` to resolve `presenter_handle`.
pub type PresenterResolverFn = fn(i64) -> Option<Arc<dyn WebcamPresenterSeam>>;

static PRESENTER_RESOLVER: OnceLock<PresenterResolverFn> = OnceLock::new();

/// Registers the process-wide `presenter_handle` lookup bridge (idempotent first-wins).
pub fn register_presenter_resolver(resolver: PresenterResolverFn) {
    let _ = PRESENTER_RESOLVER.set(resolver);
}

/// Resolves a `presenter_handle` via an explicit test hook or M12 [`PRESENTERS`].
#[must_use]
pub fn resolve_presenter(handle: i64) -> Option<Arc<dyn WebcamPresenterSeam>> {
    if handle <= 0 {
        return None;
    }
    if let Some(resolver) = PRESENTER_RESOLVER.get() {
        return resolver(handle);
    }
    crate::sys::m12::d3d9_presenter::resolve_webcam_presenter(handle)
}

/// Helper executing `LockRect` copy + `StretchRect` using borrowed D3D9 COM interfaces.
///
/// # Errors
/// Returns raw Win32/D3D9 `HRESULT` if pointers are invalid, dimensions fail, or `LockRect`/`StretchRect` fails.
///
/// # Safety
/// `target` COM pointers must be valid borrowed D3D9 interfaces alive for the call duration.
pub unsafe fn upload_cpu_bgra8_to_d3d9(
    target: D3D9UploadTarget,
    width: i32,
    height: i32,
    pixels: &[u8],
) -> Result<(), i32> {
    let (w, h, row_bytes) = validate_upload_dims(width, height, pixels.len())?;
    let raw_dev = target.device9_ptr as *mut c_void;
    let raw_upload = target.upload_ptr as *mut c_void;
    let raw_target = target.render_target_ptr as *mut c_void;
    // SAFETY: Caller guarantees borrowed COM interfaces remain valid for the duration of the call.
    let (Some(device), Some(upload), Some(dst)) = (unsafe {
        (
            IDirect3DDevice9Ex::from_raw_borrowed(&raw_dev),
            IDirect3DSurface9::from_raw_borrowed(&raw_upload),
            IDirect3DSurface9::from_raw_borrowed(&raw_target),
        )
    }) else {
        return Err(E_INVALIDARG.0);
    };
    // SAFETY: `upload` is a valid lockable `IDirect3DSurface9` (`X8R8G8B8`).
    unsafe { lock_and_copy_rows(upload, h, row_bytes, pixels)? };
    // SAFETY: `upload` and `dst` are valid D3D9 surfaces owned by `device`.
    unsafe {
        device.StretchRect(
            upload,
            core::ptr::null(),
            dst,
            core::ptr::null(),
            D3DTEXF_NONE,
        )
    }
    .map_err(|e| e.code().0)
    .inspect(|()| {
        let _ = w;
    })
}

fn validate_upload_dims(
    width: i32,
    height: i32,
    pixel_len: usize,
) -> Result<(usize, usize, usize), i32> {
    let w = usize::try_from(width).map_err(|_| E_INVALIDARG.0)?;
    let h = usize::try_from(height).map_err(|_| E_INVALIDARG.0)?;
    if w == 0 || h == 0 {
        return Err(E_INVALIDARG.0);
    }
    let row_bytes = w.saturating_mul(4);
    if pixel_len < row_bytes.saturating_mul(h) {
        return Err(E_INVALIDARG.0);
    }
    Ok((w, h, row_bytes))
}

unsafe fn lock_and_copy_rows(
    upload: &IDirect3DSurface9,
    height: usize,
    row_bytes: usize,
    pixels: &[u8],
) -> Result<(), i32> {
    let mut locked = D3DLOCKED_RECT::default();
    // SAFETY: `upload` is a valid lockable `IDirect3DSurface9`.
    unsafe { upload.LockRect(&raw mut locked, core::ptr::null(), 0) }.map_err(|e| e.code().0)?;
    let pitch = usize::try_from(locked.Pitch).unwrap_or(0);
    let copy_res = if locked.pBits.is_null() || pitch < row_bytes {
        Err(E_INVALIDARG.0)
    } else {
        let dst_base = locked.pBits.cast::<u8>();
        for row in 0..height {
            // SAFETY: `LockRect` guarantees `height` rows of `pitch >= row_bytes` bytes at `pBits`.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    pixels.as_ptr().add(row * row_bytes),
                    dst_base.add(row * pitch),
                    row_bytes,
                );
            }
        }
        Ok(())
    };
    // SAFETY: Paired with `LockRect` above on the same surface.
    let unlock_res = unsafe { upload.UnlockRect() }.map_err(|e| e.code().0);
    copy_res?;
    unlock_res
}

/// Blits `upload_ptr` into `render_target_ptr` via `IDirect3DDevice9Ex::StretchRect`.
///
/// # Errors
/// Returns raw Win32/D3D9 `HRESULT` if pointers are invalid or `StretchRect` fails.
///
/// # Safety
/// Pointers must be valid borrowed D3D9 COM interfaces alive for the call duration.
pub unsafe fn stretch_upload_to_render_target(target: D3D9UploadTarget) -> Result<(), i32> {
    let raw_dev = target.device9_ptr as *mut c_void;
    let raw_upload = target.upload_ptr as *mut c_void;
    let raw_target = target.render_target_ptr as *mut c_void;
    // SAFETY: Caller guarantees borrowed COM interfaces remain valid for the duration of the call.
    let (Some(device), Some(upload), Some(dst)) = (unsafe {
        (
            IDirect3DDevice9Ex::from_raw_borrowed(&raw_dev),
            IDirect3DSurface9::from_raw_borrowed(&raw_upload),
            IDirect3DSurface9::from_raw_borrowed(&raw_target),
        )
    }) else {
        return Err(E_INVALIDARG.0);
    };
    // SAFETY: `upload` and `dst` belong to `device`.
    unsafe {
        device.StretchRect(
            upload,
            core::ptr::null(),
            dst,
            core::ptr::null(),
            D3DTEXF_NONE,
        )
    }
    .map_err(|e| e.code().0)
}
