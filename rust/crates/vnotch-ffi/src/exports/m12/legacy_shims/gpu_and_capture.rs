//! Frozen ABI 2.1 compatibility shims for `vn_magcap_*`, `vn_backdrop_*`, and `vn_glass_gpu_*`.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" FFI export validates pointer nullness, lengths, and alignment inside ffi_guard"
)]

use core::ffi::c_void;
use core::mem::{ManuallyDrop, size_of};
use core::ptr::NonNull;

use vnotch_core::glass::{CaptureRect, ReceivedFrameMetrics, is_complete_frame};
use windows::Win32::Foundation::{
    E_HANDLE, E_INVALIDARG, E_POINTER, HANDLE, HWND, LUID, WAIT_FAILED,
};
use windows::Win32::Graphics::Direct3D9::{IDirect3D9Ex, IDirect3DDevice9Ex, IDirect3DSurface9};
use windows::Win32::System::Threading::WaitForMultipleObjects;
use windows::core::Interface;

use super::super::pods::VnGpuFrame;
use crate::abi::{VnStatus, ffi_guard};
use crate::sys::m12::backdrop_composite;
use crate::sys::m12::gpu_glass::{
    GpuFrame, GpuGlass, PIPELINES, find_d3d9_adapter, find_preferred_d3d9_adapter,
};
use crate::sys::m12::magcap::{MagnifierSource, SOURCES};

const MAX_DIM: i32 = 16_384;

fn rect_from_xywh(x: i32, y: i32, w: i32, h: i32) -> Option<CaptureRect> {
    if w <= 0 || h <= 0 || w > MAX_DIM || h > MAX_DIM {
        return None;
    }
    Some(CaptureRect {
        left: x,
        top: y,
        right: x.checked_add(w)?,
        bottom: y.checked_add(h)?,
    })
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

fn borrow_com<I: Interface>(raw: isize) -> Option<ManuallyDrop<I>> {
    if raw == 0 {
        return None;
    }
    // SAFETY: caller owns an active COM reference for the synchronous FFI call;
    // wrapping `I::from_raw` in `ManuallyDrop` borrows without altering refcount.
    Some(ManuallyDrop::new(unsafe {
        I::from_raw(raw as *mut c_void)
    }))
}

fn write_utf16_z(text: &str, buf: *mut u16, cap: usize) -> usize {
    if buf.is_null() || cap == 0 {
        return 0;
    }
    let mut written = 0usize;
    for unit in text.encode_utf16() {
        if written + 1 >= cap {
            break;
        }
        // SAFETY: `buf` has room for `cap` `u16` elements validated by callers.
        unsafe {
            *buf.add(written) = unit;
        }
        written += 1;
    }
    // SAFETY: `written < cap`, so writing trailing null terminator stays in bounds.
    unsafe {
        *buf.add(written) = 0;
    }
    written
}

/// Creates an opaque `MagnifierSource` handle (`vn_magcap_create`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_magcap_create(out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        if out_handle.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let Ok(handle) = SOURCES.insert(MagnifierSource::new()) else {
            return Err(VnStatus::Fail);
        };
        // SAFETY: `out_handle` is non-null and writable.
        unsafe {
            *out_handle = handle;
        }
        Ok(())
    })
}

/// Starts the magnifier capture STA pump thread (`vn_magcap_initialize`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_magcap_initialize(
    handle: i64,
    exclude_hwnd: i64,
    out_ready: *mut u8,
    out_stage: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_ready.is_null() || out_stage.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let Some(src) = SOURCES.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let Ok(hwnd) = isize::try_from(exclude_hwnd) else {
            return Err(VnStatus::InvalidArg);
        };
        let (ready, stage) = src.start(hwnd);
        // SAFETY: both output pointers are non-null and writable.
        unsafe {
            *out_ready = u8::from(ready);
            *out_stage = stage;
        }
        Ok(())
    })
}

/// Stops the magnifier STA pump thread (`vn_magcap_stop`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_magcap_stop(handle: i64, out_exited: *mut u8) -> i32 {
    ffi_guard(|| {
        if out_exited.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let Some(src) = SOURCES.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let exited = src.stop();
        // SAFETY: `out_exited` is non-null and writable.
        unsafe {
            *out_exited = u8::from(exited);
        }
        Ok(())
    })
}

/// Destroys a magnifier capture source handle (`vn_magcap_destroy`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_magcap_destroy(handle: i64, out_released: *mut u8) -> i32 {
    ffi_guard(|| {
        if out_released.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let Some(src) = SOURCES.acquire(handle) else {
            // SAFETY: unknown/already-freed handles report released = 1 per ABI 2.1 contract.
            unsafe {
                *out_released = 1;
            }
            return Ok(());
        };
        let released = src.retire_or_stop(handle);
        // SAFETY: `out_released` is non-null and writable.
        unsafe {
            *out_released = u8::from(released);
        }
        Ok(())
    })
}

/// Enables or pauses magnifier frame delivery (`vn_magcap_set_capture_enabled`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_magcap_set_capture_enabled(handle: i64, enabled: u8) -> i32 {
    ffi_guard(|| {
        let Some(src) = SOURCES.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        src.set_capture_enabled(enabled != 0);
        Ok(())
    })
}

/// Reads `(ready, running)` state flags (`vn_magcap_get_state`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_magcap_get_state(
    handle: i64,
    out_ready: *mut u8,
    out_running: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_ready.is_null() || out_running.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let Some(src) = SOURCES.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let (ready, running) = src.state();
        // SAFETY: both output pointers are non-null and writable.
        unsafe {
            *out_ready = u8::from(ready);
            *out_running = u8::from(running);
        }
        Ok(())
    })
}

/// Adds a window handle to the magnifier exclusion list (`vn_magcap_add_exclude`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_magcap_add_exclude(handle: i64, hwnd: i64) -> i32 {
    ffi_guard(|| {
        let Some(src) = SOURCES.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let Ok(hwnd_isize) = isize::try_from(hwnd) else {
            return Err(VnStatus::InvalidArg);
        };
        src.add_exclude(hwnd_isize);
        Ok(())
    })
}

/// Removes a window handle from the magnifier exclusion list (`vn_magcap_remove_exclude`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_magcap_remove_exclude(handle: i64, hwnd: i64) -> i32 {
    ffi_guard(|| {
        let Some(src) = SOURCES.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let Ok(hwnd_isize) = isize::try_from(hwnd) else {
            return Err(VnStatus::InvalidArg);
        };
        src.remove_exclude(hwnd_isize);
        Ok(())
    })
}

/// Copies a captured BGRA region from magnifier into caller memory (`vn_magcap_capture_into`).
#[allow(
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 export matching M12_GlassGpuBaselineTests.cs"
)]
#[unsafe(no_mangle)]
pub extern "system" fn vn_magcap_capture_into(
    handle: i64,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    destination: isize,
    out_ok: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_ok.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let Some(src) = SOURCES.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let dst_raw = core::ptr::with_exposed_provenance_mut::<u8>(destination.cast_unsigned());
        let Some(dst_ptr) = NonNull::new(dst_raw) else {
            return Err(VnStatus::InvalidArg);
        };
        let Some(req) = rect_from_xywh(x, y, width, height) else {
            return Err(VnStatus::InvalidArg);
        };
        let Some(byte_len) = usize::try_from(width)
            .ok()
            .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
            .and_then(|px| px.checked_mul(4))
        else {
            return Err(VnStatus::InvalidArg);
        };
        // SAFETY: `dst_ptr` points to caller-allocated `width * height * 4` writable BGRA bytes.
        let dst_slice = unsafe { core::slice::from_raw_parts_mut(dst_ptr.as_ptr(), byte_len) };
        let ok = src.capture_into(req, dst_slice);
        // SAFETY: `out_ok` is non-null and writable.
        unsafe {
            *out_ok = u8::from(ok);
        }
        Ok(())
    })
}

/// Checks if the magnifier already holds a fresh usable frame for `rect` (`vn_magcap_has_usable_frame`).
#[allow(
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 export matching M12_GlassGpuBaselineTests.cs"
)]
#[unsafe(no_mangle)]
pub extern "system" fn vn_magcap_has_usable_frame(
    handle: i64,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    out_usable: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_usable.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let Some(src) = SOURCES.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let Some(req) = rect_from_xywh(x, y, width, height) else {
            return Err(VnStatus::InvalidArg);
        };
        let usable = src.has_usable_frame_for(req);
        // SAFETY: `out_usable` is non-null and writable.
        unsafe {
            *out_usable = u8::from(usable);
        }
        Ok(())
    })
}

/// Writes UTF-16 diagnostic status string for `MagnifierSource` (`vn_magcap_debug_status`).
#[allow(
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 export matching M12_GlassGpuBaselineTests.cs"
)]
#[unsafe(no_mangle)]
pub extern "system" fn vn_magcap_debug_status(
    handle: i64,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    buffer: *mut u16,
    capacity: i32,
    out_length: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let Ok(cap_u) = usize::try_from(capacity) else {
            return Err(VnStatus::InvalidArg);
        };
        if out_length.is_null() || cap_u == 0 || buffer.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let Some(src) = SOURCES.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let req = CaptureRect {
            left: x,
            top: y,
            right: x.saturating_add(width.max(0)),
            bottom: y.saturating_add(height.max(0)),
        };
        let written = write_utf16_z(&src.format_debug_status(req), buffer, cap_u);
        // SAFETY: `out_length` is non-null and writable.
        unsafe {
            *out_length = i32::try_from(written).unwrap_or(i32::MAX);
        }
        Ok(())
    })
}

/// Validates received magnifier frame dimensions/stride/buffer bounds (`vn_magcap_is_complete_frame`).
#[allow(
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 export matching M12_GlassGpuBaselineTests.cs"
)]
#[unsafe(no_mangle)]
pub extern "system" fn vn_magcap_is_complete_frame(
    requested_width: i32,
    requested_height: i32,
    received_width: i32,
    received_height: i32,
    received_stride: i32,
    buffer_length: i32,
    out_complete: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_complete.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let ok = is_complete_frame(ReceivedFrameMetrics {
            requested_width,
            requested_height,
            received_width,
            received_height,
            received_stride,
            buffer_length,
        });
        // SAFETY: `out_complete` is non-null and writable.
        unsafe {
            *out_complete = u8::from(ok);
        }
        Ok(())
    })
}

/// Installs a synthetic frame on `MagnifierSource` for unit testing (`vn_magcap_test_install_frame`).
#[allow(
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 export matching M12_GlassGpuBaselineTests.cs"
)]
#[unsafe(no_mangle)]
pub extern "system" fn vn_magcap_test_install_frame(
    handle: i64,
    ready: u8,
    running: u8,
    width: i32,
    height: i32,
    pixels: *const u8,
    pixel_bytes: i32,
    frame_age_ms: i64,
) -> i32 {
    ffi_guard(|| {
        let Some(src) = SOURCES.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        if !(0..=MAX_DIM).contains(&width) || !(0..=MAX_DIM).contains(&height) {
            return Err(VnStatus::InvalidArg);
        }
        let required = i64::from(width) * i64::from(height) * 4;
        let slice = if width > 0 && height > 0 {
            let Ok(bytes_u) = usize::try_from(pixel_bytes) else {
                return Err(VnStatus::InvalidArg);
            };
            if pixels.is_null() || i64::from(pixel_bytes) < required {
                return Err(VnStatus::InvalidArg);
            }
            // SAFETY: caller passes valid `pixels` covering at least `bytes_u` readable bytes.
            unsafe { core::slice::from_raw_parts(pixels, bytes_u) }
        } else {
            &[]
        };
        src.install_test_frame(
            (width, height),
            (ready != 0, running != 0, frame_age_ms),
            slice,
        );
        Ok(())
    })
}

/// Reads 28 `BackdropComposite` freshness debug slots (`vn_backdrop_freshness_debug`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_backdrop_freshness_debug(hwnd: isize, values: *mut i32) -> i32 {
    if values.is_null() {
        return E_POINTER.0;
    }
    // SAFETY: caller provides a writable 28-element `i32` buffer when `values != null`.
    let out = unsafe { &mut *values.cast::<[i32; 28]>() };
    backdrop_composite::freshness_debug(hwnd, out);
    0
}

/// Composes occluded desktop + window strip into BGRA `u32` buffer (`vn_backdrop_composite_frame`).
#[allow(
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 export matching M12_GlassGpuBaselineTests.cs"
)]
#[unsafe(no_mangle)]
pub extern "system" fn vn_backdrop_composite_frame(
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    destination: isize,
    publication: *mut u64,
    wait_ms: i32,
    out_ok: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_ok.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_ok` is non-null and writable.
        unsafe {
            *out_ok = 0;
        }
        let Some(dst_ptr) = NonNull::new(destination as *mut u32) else {
            return Err(VnStatus::InvalidArg);
        };
        let Some(px_count) = usize::try_from(width)
            .ok()
            .filter(|_| (1..=MAX_DIM).contains(&width) && (1..=MAX_DIM).contains(&height))
            .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
        else {
            return Err(VnStatus::InvalidArg);
        };
        // SAFETY: caller provides `width * height` writable `u32` pixels at `destination`.
        let dest_slice = unsafe { core::slice::from_raw_parts_mut(dst_ptr.as_ptr(), px_count) };
        // SAFETY: optional publication counter pointer is writable when non-null.
        let pub_opt = unsafe { publication.as_mut() };
        let Some(ok) = backdrop_composite::composite_frame(
            (x, y, width, height),
            dest_slice,
            pub_opt,
            wait_ms,
        ) else {
            return Err(VnStatus::Fail);
        };
        // SAFETY: `out_ok` is non-null and writable.
        unsafe {
            *out_ok = u8::from(ok);
        }
        Ok(())
    })
}

/// Initializes a `GpuGlass` pipeline on the default adapter (`vn_glass_gpu_create`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_create(
    device9: isize,
    w: i32,
    h: i32,
    handle: *mut i64,
) -> i32 {
    vn_glass_gpu_create_on_adapter(device9, w, h, 0, handle, core::ptr::null_mut(), 0)
}

/// Initializes a `GpuGlass` pipeline targeting an explicit render LUID (`vn_glass_gpu_create_on_adapter`).
#[allow(
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 export matching M12_GlassGpuBaselineTests.cs"
)]
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_create_on_adapter(
    device9: isize,
    w: i32,
    h: i32,
    render_luid: i64,
    handle: *mut i64,
    adapter_name: *mut u16,
    name_capacity: u32,
) -> i32 {
    if !handle.is_null() {
        // SAFETY: `handle` is non-null and writable.
        unsafe { *handle = 0 };
    }
    if device9 == 0
        || handle.is_null()
        || !(1..=8192).contains(&w)
        || !(1..=8192).contains(&h)
        || cfg!(miri)
    {
        return E_INVALIDARG.0;
    }
    let Some(dev9) = borrow_com::<IDirect3DDevice9Ex>(device9) else {
        return E_INVALIDARG.0;
    };
    init_gpu_pipeline_on_adapter(
        &dev9,
        (w, h),
        render_luid,
        (handle, adapter_name, name_capacity),
    )
}

fn init_gpu_pipeline_on_adapter(
    dev9: &IDirect3DDevice9Ex,
    (w, h): (i32, i32),
    render_luid: i64,
    (handle, adapter_name, name_capacity): (*mut i64, *mut u16, u32),
) -> i32 {
    let luid_u64 = render_luid.cast_unsigned();
    let preferred_luid = LUID {
        LowPart: (luid_u64 & 0xFFFF_FFFF) as u32,
        HighPart: (luid_u64 >> 32) as i32,
    };
    match GpuGlass::initialize(dev9, w, h, preferred_luid) {
        Ok(pipeline) => {
            let _ = write_utf16_z(
                pipeline.adapter_name(),
                adapter_name,
                usize::try_from(name_capacity).unwrap_or(0),
            );
            let Ok(h_val) = PIPELINES.insert(parking_lot::Mutex::new(pipeline)) else {
                return windows::Win32::Foundation::E_OUTOFMEMORY.0;
            };
            // SAFETY: caller validated `handle` non-null and writable.
            unsafe { *handle = h_val };
            0
        }
        Err(e) => e.code().0,
    }
}

/// Renders desktop capture (DXGI/WGC) on a legacy `GpuGlass` handle (`vn_glass_gpu_render`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_render(handle: i64, frame: *const VnGpuFrame) -> i32 {
    if frame.is_null() {
        return E_INVALIDARG.0;
    }
    let Some(lease) = PIPELINES.acquire(handle) else {
        return E_INVALIDARG.0;
    };
    // SAFETY: `frame` is non-null and aligned to `VnGpuFrame` (536 bytes).
    let f = gpu_frame_from_pod(unsafe { &*frame });
    let mut guard = lease.lock();
    let (mw, mh) = guard.max_dimensions();
    if !f.is_valid_for(mw, mh) {
        return E_INVALIDARG.0;
    }
    guard.render_desktop(&f)
}

/// Waits for `interrupt` or a new WGC window frame on a legacy `GpuGlass` handle (`vn_glass_gpu_wait_backdrop`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_wait_backdrop(
    handle: i64,
    interrupt: isize,
    timeout_ms: u32,
) -> u32 {
    if interrupt == 0 {
        return WAIT_FAILED.0;
    }
    let Some(lease) = PIPELINES.acquire(handle) else {
        return WAIT_FAILED.0;
    };
    let wake = lease.lock().window_wake_handle();
    drop(lease);
    if wake == 0 {
        return WAIT_FAILED.0;
    }
    let events = [
        HANDLE(interrupt as *mut c_void),
        HANDLE(wake as *mut c_void),
    ];
    // SAFETY: waits for caller-owned `interrupt` event and pipeline-owned `wake` event.
    unsafe { WaitForMultipleObjects(&events, false, timeout_ms) }.0
}

/// Renders opaque top-level windows directly on GPU (`vn_glass_gpu_render_windows`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_render_windows(handle: i64, frame: *const VnGpuFrame) -> i32 {
    if frame.is_null() {
        return E_INVALIDARG.0;
    }
    let Some(lease) = PIPELINES.acquire(handle) else {
        return E_INVALIDARG.0;
    };
    // SAFETY: `frame` is non-null and naturally aligned.
    let f = gpu_frame_from_pod(unsafe { &*frame });
    let mut guard = lease.lock();
    let (mw, mh) = guard.max_dimensions();
    if !f.is_valid_for(mw, mh) {
        return E_INVALIDARG.0;
    }
    guard.render_windows(&f)
}

/// Uploads CPU BGRA pixels and renders Dual-Kawase + refraction (`vn_glass_gpu_render_pixels`).
#[allow(
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 export matching M12_GlassGpuBaselineTests.cs"
)]
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_render_pixels(
    handle: i64,
    frame: *const VnGpuFrame,
    pixels: *const u8,
    length: i32,
    stride: i32,
) -> i32 {
    if frame.is_null() || pixels.is_null() {
        return E_INVALIDARG.0;
    }
    let Some(lease) = PIPELINES.acquire(handle) else {
        return E_INVALIDARG.0;
    };
    // SAFETY: `frame` is non-null and naturally aligned.
    let f = gpu_frame_from_pod(unsafe { &*frame });
    let mut guard = lease.lock();
    let (mw, mh) = guard.max_dimensions();
    let row_bytes = i64::from(f.width) * 4;
    let (Ok(len_u), Ok(stride_u)) = (usize::try_from(length), usize::try_from(stride)) else {
        return E_INVALIDARG.0;
    };
    if !f.is_valid_for(mw, mh)
        || i64::from(stride) < row_bytes
        || i64::from(length) < (i64::from(f.height) - 1) * i64::from(stride) + row_bytes
    {
        return E_INVALIDARG.0;
    }
    // SAFETY: length validated against `(height - 1) * stride + width * 4`.
    let slice = unsafe { core::slice::from_raw_parts(pixels, len_u) };
    guard.render_pixels(&f, slice, stride_u)
}

/// Destroys a legacy `GpuGlass` pipeline handle (`vn_glass_gpu_destroy`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_destroy(handle: i64) {
    let _ = PIPELINES.remove(handle);
}

/// Waits up to `timeout_ms` (`<= 8`) for GPU fence completion (`vn_glass_gpu_wait_ready`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_wait_ready(handle: i64, timeout_ms: u32) -> i32 {
    if timeout_ms > 8 {
        return E_INVALIDARG.0;
    }
    let Some(lease) = PIPELINES.acquire(handle) else {
        return E_INVALIDARG.0;
    };
    lease.lock().wait_ready(timeout_ms)
}

/// Presents the rendered D3D11 frame onto a caller-owned `IDirect3DSurface9*` (`vn_glass_gpu_present_ready`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_present_ready(handle: i64, destination: isize) -> i32 {
    if destination == 0 {
        return E_INVALIDARG.0;
    }
    let Some(lease) = PIPELINES.acquire(handle) else {
        return E_INVALIDARG.0;
    };
    let Some(dst) = borrow_com::<IDirect3DSurface9>(destination) else {
        return E_INVALIDARG.0;
    };
    lease.lock().present_ready(&dst)
}

/// Resets capture/pyramid state on a legacy `GpuGlass` handle (`vn_glass_gpu_reset`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_reset(handle: i64) {
    if let Some(lease) = PIPELINES.acquire(handle) {
        lease.lock().reset();
    }
}

/// Selects the optimal D3D9 adapter index for `hwnd` (`vn_glass_gpu_find_adapter`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_find_adapter(direct9: isize, hwnd: isize) -> u32 {
    if cfg!(miri) {
        return 0;
    }
    let d3d9 = borrow_com::<IDirect3D9Ex>(direct9);
    find_d3d9_adapter(d3d9.as_deref(), HWND(hwnd as *mut c_void))
}

/// Selects the preferred D3D9 adapter index and outputs its LUID (`vn_glass_gpu_find_preferred_adapter`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_find_preferred_adapter(
    direct9: isize,
    hwnd: isize,
    render_luid: *mut i64,
) -> u32 {
    if cfg!(miri) {
        if !render_luid.is_null() {
            // SAFETY: `render_luid` is non-null and writable.
            unsafe {
                *render_luid = 0;
            }
        }
        return 0;
    }
    let d3d9 = borrow_com::<IDirect3D9Ex>(direct9);
    let (idx, luid) = find_preferred_d3d9_adapter(d3d9.as_deref(), HWND(hwnd as *mut c_void));
    if !render_luid.is_null() {
        let packed = u64::from(luid.LowPart) | (u64::from(luid.HighPart.cast_unsigned()) << 32);
        // SAFETY: `render_luid` is non-null and writable.
        unsafe {
            *render_luid = packed.cast_signed();
        }
    }
    idx
}

/// Returns last capture `HRESULT` on `GpuGlass` (`vn_glass_gpu_capture_status`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_capture_status(handle: i64) -> i32 {
    PIPELINES
        .acquire(handle)
        .map_or(E_HANDLE.0, |p| p.lock().capture_status())
}

/// Returns active capture backend (`0` waiting, `1` DXGI, `2` WGC) (`vn_glass_gpu_capture_backend`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_capture_backend(handle: i64) -> i32 {
    PIPELINES
        .acquire(handle)
        .map_or(0, |p| p.lock().capture_backend())
}

/// Returns WGC borderless capability `HRESULT` (`vn_glass_gpu_borderless_status`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_borderless_status(handle: i64) -> i32 {
    PIPELINES
        .acquire(handle)
        .map_or(E_HANDLE.0, |p| p.lock().borderless_status())
}

/// Returns `ID3D11Fence` initialization `HRESULT` (`vn_glass_gpu_fence_status`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_fence_status(handle: i64) -> i32 {
    PIPELINES
        .acquire(handle)
        .map_or(E_HANDLE.0, |p| p.lock().fence_status())
}

/// Configures capture pacing interval on a legacy `GpuGlass` handle (`vn_glass_gpu_set_interval`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_set_interval(handle: i64, interval_ms: f64) -> i32 {
    if !interval_ms.is_finite() || interval_ms <= 0.0 {
        return E_INVALIDARG.0;
    }
    let Some(lease) = PIPELINES.acquire(handle) else {
        return E_INVALIDARG.0;
    };
    lease.lock().set_interval(interval_ms);
    0
}

/// Takes and clears captured-frame counter on `GpuGlass` (`vn_glass_gpu_take_capture_count`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_take_capture_count(handle: i64) -> u64 {
    PIPELINES
        .acquire(handle)
        .map_or(0, |p| p.lock().take_capture_count())
}

/// Reads total consumer stall count on `GpuGlass` (`vn_glass_gpu_consumer_stalls`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gpu_consumer_stalls(handle: i64) -> u64 {
    PIPELINES
        .acquire(handle)
        .map_or(0, |p| p.lock().consumer_stalls())
}

const _: () = assert!(size_of::<VnGpuFrame>() == 536);
