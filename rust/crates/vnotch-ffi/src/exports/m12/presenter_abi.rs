//! C ABI 2.2 exports for unified `D3D9Presenter` + `GpuGlass` + clean `BackdropComposite` shutdown.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" FFI export validates pointer nullness, lengths, and alignment inside ffi_guard"
)]

use core::ffi::c_void;
use parking_lot::Mutex;
use vnotch_core::glass::score_d3d9_adapter;
use windows::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, WAIT_FAILED,
};
use windows::Win32::System::Threading::{GetCurrentProcess, WaitForMultipleObjects};

use super::pods::{
    VnGlassPresenterCreateRequest, VnGlassPresenterOpenResult, VnGlassPresenterRecreateRequest,
    VnGpuDiagnostics, VnGpuFrame, VnPixelUploadSlice,
};
use crate::abi::{VnStatus, ffi_guard};
use crate::sys::m12::backdrop_composite;
use crate::sys::m12::d3d9_presenter::{D3D9Presenter, PRESENTERS};
use crate::sys::m12::gpu_glass::GpuFrame;

fn valid_ptr<T>(ptr: *const T) -> bool {
    !ptr.is_null() && ptr.is_aligned()
}

fn valid_mut_ptr<T>(ptr: *mut T) -> bool {
    !ptr.is_null() && ptr.is_aligned()
}

struct OwnedWaitHandle(HANDLE);

impl Drop for OwnedWaitHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() && !cfg!(miri) {
            // SAFETY: owns duplicated kernel event handle created by `dup_wait_handle`.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn dup_wait_handle(raw_wake: isize) -> Option<OwnedWaitHandle> {
    if raw_wake == 0 || cfg!(miri) {
        return None;
    }
    let mut dup = HANDLE::default();
    // SAFETY: duplicates presenter event handle while caller still holds presenter lock.
    let ok = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            HANDLE(raw_wake as *mut c_void),
            GetCurrentProcess(),
            &raw mut dup,
            0,
            false,
            DUPLICATE_SAME_ACCESS,
        )
    };
    ok.is_ok().then_some(OwnedWaitHandle(dup))
}

fn copy_adapter_name(name: &str, dst: *mut u8, cap: u32) -> u32 {
    if dst.is_null() || cap == 0 {
        return 0;
    }
    let bytes = name.as_bytes();
    let mut n = bytes.len().min(usize::try_from(cap).unwrap_or(0));
    while n > 0 && !name.is_char_boundary(n) {
        n -= 1;
    }
    // SAFETY: `dst` points to `cap >= n` writable bytes validated above.
    unsafe {
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, n);
    }
    u32::try_from(n).unwrap_or(0)
}

fn gpu_frame_from_pod(pod: &VnGpuFrame) -> GpuFrame {
    GpuFrame {
        x: pod.x,
        y: pod.y,
        width: pod.width,
        height: pod.height,
        blur: pod.blur,
        refract: pod.refract,
        lens: pod.lens,
    }
}

fn create_presenter_open_result(
    r: VnGlassPresenterCreateRequest,
) -> Result<VnGlassPresenterOpenResult, VnStatus> {
    if cfg!(miri) {
        return Err(VnStatus::Fail);
    }
    let Ok(presenter) = D3D9Presenter::create(r.hwnd, r.surface_width, r.surface_height, r.flags)
    else {
        return Err(VnStatus::Fail);
    };
    let surface9_ptr = presenter.surface9_ptr();
    let out_name_len = copy_adapter_name(presenter.adapter_name(), r.adapter_name_utf8, r.name_cap);
    let Ok(handle) = PRESENTERS.insert(Mutex::new(presenter)) else {
        return Err(VnStatus::Fail);
    };
    Ok(VnGlassPresenterOpenResult {
        handle,
        surface9_ptr,
        out_name_len,
        reserved: 0,
    })
}

/// Creates a unified D3D9Ex presenter and optional D3D11 glass pipeline.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_presenter_create(
    req: *const VnGlassPresenterCreateRequest,
    out_res: *mut VnGlassPresenterOpenResult,
) -> i32 {
    ffi_guard(|| {
        if !valid_ptr(req) || !valid_mut_ptr(out_res) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: both pointers are non-null and naturally aligned.
        let r = unsafe { *req };
        if r.hwnd == 0
            || !(1..=8192).contains(&r.surface_width)
            || !(1..=8192).contains(&r.surface_height)
            || (r.adapter_name_utf8.is_null() && r.name_cap > 0)
        {
            return Err(VnStatus::InvalidArg);
        }
        let open_res = create_presenter_open_result(r)?;
        // SAFETY: `out_res` is non-null and writable.
        unsafe {
            *out_res = open_res;
        }
        Ok(())
    })
}

/// Recreates device, D3D9 surface, and D3D11 glass pipeline on device loss/display change.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_presenter_recreate(
    handle: i64,
    req: *const VnGlassPresenterRecreateRequest,
    out_res: *mut VnGlassPresenterOpenResult,
) -> i32 {
    ffi_guard(|| {
        if !valid_ptr(req) || !valid_mut_ptr(out_res) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `req` is non-null and aligned.
        let r = unsafe { *req };
        if r.hwnd == 0 || (r.adapter_name_utf8.is_null() && r.name_cap > 0) {
            return Err(VnStatus::InvalidArg);
        }
        let Some(lease) = PRESENTERS.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let mut p = lease.lock();
        if p.recreate(r.hwnd).is_err() {
            return Err(VnStatus::Fail);
        }
        let res = VnGlassPresenterOpenResult {
            handle,
            surface9_ptr: p.surface9_ptr(),
            out_name_len: copy_adapter_name(p.adapter_name(), r.adapter_name_utf8, r.name_cap),
            reserved: 0,
        };
        // SAFETY: `out_res` is non-null and writable.
        unsafe {
            *out_res = res;
        }
        Ok(())
    })
}

/// Queries D3D9Ex device health (`*out_healthy = 1` when `S_OK`, `0` otherwise).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_presenter_check_device(
    handle: i64,
    hwnd: isize,
    out_healthy: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_healthy.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let Some(lease) = PRESENTERS.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let healthy = lease.lock().check_device(hwnd);
        // SAFETY: `out_healthy` is non-null and writable.
        unsafe {
            *out_healthy = u8::from(healthy);
        }
        Ok(())
    })
}

/// Destroys a presenter handle and releases D3D9Ex/D3D11 COM ownership.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_presenter_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if PRESENTERS.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Resets presenter capture and pyramid targets without destroying the D3D9 device.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_presenter_reset(handle: i64) -> i32 {
    ffi_guard(|| {
        let Some(lease) = PRESENTERS.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        lease.lock().reset();
        Ok(())
    })
}

/// Configures capture pacing interval in milliseconds.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_presenter_set_interval(handle: i64, interval_ms: f64) -> i32 {
    ffi_guard(|| {
        if !interval_ms.is_finite() || interval_ms <= 0.0 {
            return Err(VnStatus::InvalidArg);
        }
        let Some(lease) = PRESENTERS.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        lease.lock().set_interval(interval_ms);
        Ok(())
    })
}

/// Returns borrowed `IDirect3DDevice9Ex*` for M13 `vn_webcam_gpu_create` interop.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_presenter_get_d3d9_device(
    handle: i64,
    out_device9_ptr: *mut isize,
) -> i32 {
    ffi_guard(|| {
        if !valid_mut_ptr(out_device9_ptr) {
            return Err(VnStatus::InvalidArg);
        }
        let Some(lease) = PRESENTERS.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let ptr = lease.lock().device9_ptr();
        // SAFETY: `out_device9_ptr` is non-null, aligned, and writable.
        unsafe {
            *out_device9_ptr = ptr;
        }
        Ok(())
    })
}

/// Renders desktop capture (DXGI/WGC) through Dual-Kawase + lens refraction.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_render_v2(
    handle: i64,
    frame: *const VnGpuFrame,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if !valid_ptr(frame) || !valid_mut_ptr(out_hresult) {
            return Err(VnStatus::InvalidArg);
        }
        let Some(lease) = PRESENTERS.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        // SAFETY: `frame` is non-null and naturally aligned.
        let pod = unsafe { *frame };
        let mut guard = lease.lock();
        let (max_w, max_h) = guard.max_dimensions();
        let f = gpu_frame_from_pod(&pod);
        if !f.is_valid_for(max_w, max_h) {
            return Err(VnStatus::InvalidArg);
        }
        let Some(hr) = guard.render(&f) else {
            return Err(VnStatus::InvalidArg);
        };
        // SAFETY: `out_hresult` is non-null, aligned, and writable.
        unsafe {
            *out_hresult = hr;
        }
        Ok(())
    })
}

/// Renders opaque top-level windows directly on GPU without CPU readback.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_render_windows_v2(
    handle: i64,
    frame: *const VnGpuFrame,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if !valid_ptr(frame) || !valid_mut_ptr(out_hresult) {
            return Err(VnStatus::InvalidArg);
        }
        let Some(lease) = PRESENTERS.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        // SAFETY: `frame` is non-null and aligned.
        let f = gpu_frame_from_pod(unsafe { &*frame });
        let mut guard = lease.lock();
        let (max_w, max_h) = guard.max_dimensions();
        if !f.is_valid_for(max_w, max_h) {
            return Err(VnStatus::InvalidArg);
        }
        let Some(hr) = guard.render_windows(&f) else {
            return Err(VnStatus::InvalidArg);
        };
        // SAFETY: `out_hresult` is non-null, aligned, and writable.
        unsafe {
            *out_hresult = hr;
        }
        Ok(())
    })
}

/// Uploads CPU-composited/Magnifier BGRA pixels and renders Dual-Kawase + refraction on GPU.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_render_pixels_v2(
    handle: i64,
    frame: *const VnGpuFrame,
    upload: *const VnPixelUploadSlice,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if !valid_ptr(frame) || !valid_ptr(upload) || !valid_mut_ptr(out_hresult) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: pointers are non-null and naturally aligned.
        let (f, sl) = unsafe { (gpu_frame_from_pod(&*frame), *upload) };
        if sl.pixels.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let Some(lease) = PRESENTERS.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let mut guard = lease.lock();
        let (max_w, max_h) = guard.max_dimensions();
        let (Ok(len_u), Ok(stride_u)) = (usize::try_from(sl.length), usize::try_from(sl.stride))
        else {
            return Err(VnStatus::InvalidArg);
        };
        if !f.is_valid_for(max_w, max_h) || !valid_pixel_slice(&f, &sl) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `valid_pixel_slice` verified `sl.length >= (h - 1) * stride + w * 4`.
        let px_slice = unsafe { core::slice::from_raw_parts(sl.pixels, len_u) };
        let Some(hr) = guard.render_pixels(&f, px_slice, stride_u) else {
            return Err(VnStatus::InvalidArg);
        };
        // SAFETY: `out_hresult` is non-null and writable.
        unsafe {
            *out_hresult = hr;
        }
        Ok(())
    })
}

fn valid_pixel_slice(f: &GpuFrame, sl: &VnPixelUploadSlice) -> bool {
    let row_bytes = i64::from(f.width) * 4;
    i64::from(sl.stride) >= row_bytes
        && i64::from(sl.length) >= (i64::from(f.height) - 1) * i64::from(sl.stride) + row_bytes
}

/// Waits for either `interrupt_event` or a new WGC window frame on the presenter.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_wait_backdrop_v2(
    handle: i64,
    interrupt_event: isize,
    timeout_ms: u32,
    out_wait_result: *mut u32,
) -> i32 {
    ffi_guard(|| {
        if !valid_mut_ptr(out_wait_result) || interrupt_event == 0 {
            return Err(VnStatus::InvalidArg);
        }
        let Some(lease) = PRESENTERS.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let Some(wake) = lease.lock().window_wake_handle() else {
            return Err(VnStatus::InvalidArg);
        };
        let Some(dup_wake) = dup_wait_handle(wake) else {
            return Err(VnStatus::InvalidArg);
        };
        drop(lease);
        let events = [HANDLE(interrupt_event as *mut c_void), dup_wake.0];
        // SAFETY: waits for caller-owned `interrupt_event` and RAII-duplicated `dup_wake`.
        let res = unsafe { WaitForMultipleObjects(&events, false, timeout_ms) }.0;
        // SAFETY: `out_wait_result` is non-null, aligned, and writable.
        unsafe {
            *out_wait_result = res;
        }
        if res == WAIT_FAILED.0 {
            Err(VnStatus::Fail)
        } else {
            Ok(())
        }
    })
}

/// Waits up to `timeout_ms` (`<= 8`) for GPU fence completion.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_wait_ready_v2(
    handle: i64,
    timeout_ms: u32,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if !valid_mut_ptr(out_hresult) || timeout_ms > 8 {
            return Err(VnStatus::InvalidArg);
        }
        let Some(lease) = PRESENTERS.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let Some(hr) = lease.lock().wait_ready(timeout_ms) else {
            return Err(VnStatus::InvalidArg);
        };
        // SAFETY: `out_hresult` is non-null, aligned, and writable.
        unsafe {
            *out_hresult = hr;
        }
        Ok(())
    })
}

/// Presents a completed GPU frame onto the presenter's persistent `IDirect3DSurface9`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_present_ready_v2(handle: i64, out_hresult: *mut i32) -> i32 {
    ffi_guard(|| {
        if !valid_mut_ptr(out_hresult) {
            return Err(VnStatus::InvalidArg);
        }
        let Some(lease) = PRESENTERS.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let Some(hr) = lease.lock().present_ready() else {
            return Err(VnStatus::InvalidArg);
        };
        // SAFETY: `out_hresult` is non-null, aligned, and writable.
        unsafe {
            *out_hresult = hr;
        }
        Ok(())
    })
}

/// Reads GPU capture diagnostics and atomically takes the `capture_frames_delta` counter.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_diagnostics(
    handle: i64,
    out_diag: *mut VnGpuDiagnostics,
) -> i32 {
    ffi_guard(|| {
        if !valid_mut_ptr(out_diag) {
            return Err(VnStatus::InvalidArg);
        }
        let Some(lease) = PRESENTERS.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let Some(d) = lease.lock().diagnostics() else {
            return Err(VnStatus::InvalidArg);
        };
        // SAFETY: `out_diag` is non-null and writable.
        unsafe {
            *out_diag = VnGpuDiagnostics {
                capture_backend: d.capture_backend,
                capture_hresult: d.capture_hresult,
                borderless_hresult: d.borderless_hresult,
                fence_hresult: d.fence_hresult,
                consumer_stalls: d.consumer_stalls,
                capture_frames_delta: d.capture_frames_delta,
            };
        }
        Ok(())
    })
}

/// Stops and joins the background `BackdropComposite` worker cleanly (`vn_backdrop_shutdown`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_backdrop_shutdown() -> i32 {
    ffi_guard(|| {
        backdrop_composite::shutdown();
        Ok(())
    })
}

/// ABI 2.2 UTF-8 adapter scoring export (`vn_glass_score_d3d9_adapter_utf8`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_score_d3d9_adapter_utf8(
    description: *const u8,
    len: i32,
    vendor_id: u32,
    out_score: *mut i64,
) -> i32 {
    ffi_guard(|| {
        let Ok(len_u) = usize::try_from(len) else {
            return Err(VnStatus::InvalidArg);
        };
        if !valid_mut_ptr(out_score) || (len_u > 0 && description.is_null()) {
            return Err(VnStatus::InvalidArg);
        }
        let text = if len_u == 0 {
            ""
        } else {
            // SAFETY: caller guarantees `description` points to `len_u` readable UTF-8 bytes.
            let bytes = unsafe { core::slice::from_raw_parts(description, len_u) };
            let Ok(s) = core::str::from_utf8(bytes) else {
                return Err(VnStatus::InvalidArg);
            };
            s
        };
        // SAFETY: `out_score` is non-null and writable.
        unsafe {
            *out_score = score_d3d9_adapter(text, vendor_id);
        }
        Ok(())
    })
}
