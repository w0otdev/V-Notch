//! Non-legacy C ABI 2.2 exports for `MagnifierSource` and `BackdropComposite`.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" FFI export validates pointer nullness, lengths, and alignment inside ffi_guard"
)]

use vnotch_core::glass::{CaptureRect, ReceivedFrameMetrics, is_complete_frame};

use super::pods::{
    VnBackdropCompositeReq, VnMagcapCaptureReq, VnMagcapCompleteFrameReq, VnMagcapInstallFrameReq,
    VnMagcapRect,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::exports::m07::{ensure_all_disjoint, ensure_disjoint_slices};
use crate::sys::m12::backdrop_composite;
use crate::sys::m12::magcap::{MagnifierSource, SOURCES};

pub(crate) const MAX_MAGCAP_DIM: i32 = 16_384;

pub(crate) fn valid_mut_ptr<T>(ptr: *mut T) -> bool {
    !ptr.is_null() && ptr.is_aligned()
}

pub(crate) fn rect_from_xywh(x: i32, y: i32, w: i32, h: i32) -> Option<CaptureRect> {
    if w <= 0 || h <= 0 || w > MAX_MAGCAP_DIM || h > MAX_MAGCAP_DIM {
        return None;
    }
    Some(CaptureRect {
        left: x,
        top: y,
        right: x.checked_add(w)?,
        bottom: y.checked_add(h)?,
    })
}

fn read_req<T: Copy>(ptr: *const T) -> Result<T, VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: checked non-null and naturally aligned for `T`.
    Ok(unsafe { ptr.read() })
}

fn checked_capture_bytes(width: i32, height: i32) -> Option<usize> {
    usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
        .and_then(|px| px.checked_mul(4))
}

pub(crate) fn magcap_capture_into_inner(
    handle: i64,
    (x, y, width, height): (i32, i32, i32, i32),
    (destination, dst_cap): (*mut u8, Option<i32>),
    out_ok: *mut u8,
) -> Result<(), VnStatus> {
    if out_ok.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `out_ok` is non-null and writable; zero upfront per baseline contract.
    unsafe { *out_ok = 0 };
    let src = SOURCES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
    let (Some(req), false) = (rect_from_xywh(x, y, width, height), destination.is_null()) else {
        return Ok(());
    };
    let Some(byte_len) = checked_capture_bytes(width, height) else {
        return Ok(());
    };
    if dst_cap.is_some_and(|c| c < 0) {
        return Err(VnStatus::InvalidArg);
    }
    if dst_cap.is_some_and(|c| usize::try_from(c).is_ok_and(|u| u < byte_len)) {
        return Err(VnStatus::BufferTooSmall);
    }
    ensure_disjoint_slices(destination.addr(), byte_len, out_ok.addr(), 1)?;
    // SAFETY: caller provides `byte_len` writable bytes at `destination`.
    let dst_slice = unsafe { core::slice::from_raw_parts_mut(destination, byte_len) };
    let ok = src.capture_into(req, dst_slice);
    // SAFETY: `out_ok` is non-null and writable.
    unsafe { *out_ok = u8::from(ok) };
    Ok(())
}

pub(crate) fn magcap_has_usable_frame_inner(
    handle: i64,
    (x, y, width, height): (i32, i32, i32, i32),
    out_usable: *mut u8,
) -> Result<(), VnStatus> {
    if out_usable.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `out_usable` is non-null and writable.
    unsafe { *out_usable = 0 };
    let src = SOURCES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
    let Some(req) = rect_from_xywh(x, y, width, height) else {
        return Ok(());
    };
    let usable = src.has_usable_frame_for(req);
    // SAFETY: `out_usable` is non-null and writable.
    unsafe { *out_usable = u8::from(usable) };
    Ok(())
}

pub(crate) fn magcap_test_install_frame_inner(
    handle: i64,
    (width, height): (i32, i32),
    (ready, running, frame_age_ms): (bool, bool, i64),
    (pixels, pixel_bytes): (*const u8, i32),
) -> Result<(), VnStatus> {
    let src = SOURCES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
    if frame_age_ms < 0
        || !(0..=MAX_MAGCAP_DIM).contains(&width)
        || !(0..=MAX_MAGCAP_DIM).contains(&height)
    {
        return Err(VnStatus::InvalidArg);
    }
    let slice = if width > 0 && height > 0 {
        let required = usize::try_from(width)
            .ok()
            .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
            .and_then(|px| px.checked_mul(4))
            .ok_or(VnStatus::InvalidArg)?;
        let bytes_u = usize::try_from(pixel_bytes).map_err(|_| VnStatus::InvalidArg)?;
        if pixels.is_null() || bytes_u < required {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: caller passes `pixels` covering at least `required` readable bytes.
        unsafe { core::slice::from_raw_parts(pixels, required) }
    } else if width == 0 && height == 0 && pixel_bytes == 0 {
        &[]
    } else {
        return Err(VnStatus::InvalidArg);
    };
    src.install_test_frame((width, height), (ready, running, frame_age_ms), slice);
    Ok(())
}

fn validate_backdrop_composite_ptrs(
    (width, height): (i32, i32),
    (destination, publication): (*mut u32, *mut u64),
    out_ok: *mut u8,
) -> Result<usize, VnStatus> {
    if out_ok.is_null()
        || !valid_mut_ptr(destination)
        || (!publication.is_null() && !publication.is_aligned())
    {
        return Err(VnStatus::InvalidArg);
    }
    let Some(px_count) = usize::try_from(width)
        .ok()
        .filter(|_| (1..=MAX_MAGCAP_DIM).contains(&width) && (1..=MAX_MAGCAP_DIM).contains(&height))
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
    else {
        return Err(VnStatus::InvalidArg);
    };
    let dst_bytes = px_count
        .checked_mul(core::mem::size_of::<u32>())
        .ok_or(VnStatus::InvalidArg)?;
    let pub_bytes = if publication.is_null() {
        0
    } else {
        core::mem::size_of::<u64>()
    };
    ensure_all_disjoint(&[
        (destination.addr(), dst_bytes),
        (publication.addr(), pub_bytes),
        (out_ok.addr(), 1),
    ])?;
    Ok(px_count)
}

pub(crate) fn backdrop_composite_frame_inner(
    (x, y, width, height): (i32, i32, i32, i32),
    (destination, publication): (*mut u32, *mut u64),
    wait_ms: i32,
    out_ok: *mut u8,
) -> Result<(), VnStatus> {
    if out_ok.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `out_ok` is non-null and writable; zero upfront per baseline contract.
    unsafe { *out_ok = 0 };
    let px_count =
        validate_backdrop_composite_ptrs((width, height), (destination, publication), out_ok)?;
    // SAFETY: `destination` holds `px_count` aligned writable `u32` elements.
    let dest_slice = unsafe { core::slice::from_raw_parts_mut(destination, px_count) };
    // SAFETY: `publication` is null or aligned/writable for a single `u64`.
    let pub_opt = unsafe { publication.as_mut() };
    let ok =
        backdrop_composite::composite_frame((x, y, width, height), dest_slice, pub_opt, wait_ms)
            .ok_or(VnStatus::Fail)?;
    // SAFETY: `out_ok` is non-null and writable.
    unsafe { *out_ok = u8::from(ok) };
    Ok(())
}

/// Creates an opaque `MagnifierSource` handle (`vn_magcap_create_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_magcap_create_v2(out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        if !valid_mut_ptr(out_handle) {
            return Err(VnStatus::InvalidArg);
        }
        let handle = SOURCES
            .insert(MagnifierSource::new())
            .map_err(|_| VnStatus::Fail)?;
        // SAFETY: `out_handle` verified non-null, aligned, and writable.
        unsafe { *out_handle = handle };
        Ok(())
    })
}

/// Starts the magnifier capture STA pump thread (`vn_magcap_initialize_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_magcap_initialize_v2(
    handle: i64,
    exclude_hwnd: i64,
    out_ready: *mut u8,
    out_stage: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_ready.is_null() || !valid_mut_ptr(out_stage) {
            return Err(VnStatus::InvalidArg);
        }
        let src = SOURCES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let hwnd = isize::try_from(exclude_hwnd).map_err(|_| VnStatus::InvalidArg)?;
        let (ready, stage) = src.start(hwnd);
        // SAFETY: both output pointers are verified non-null and writable.
        unsafe {
            *out_ready = u8::from(ready);
            *out_stage = stage;
        }
        Ok(())
    })
}

/// Stops the magnifier STA pump thread (`vn_magcap_stop_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_magcap_stop_v2(handle: i64, out_exited: *mut u8) -> i32 {
    ffi_guard(|| {
        if out_exited.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let src = SOURCES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let exited = src.stop();
        // SAFETY: `out_exited` verified non-null and writable.
        unsafe { *out_exited = u8::from(exited) };
        Ok(())
    })
}

/// Destroys a magnifier capture source handle (`vn_magcap_destroy_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_magcap_destroy_v2(handle: i64, out_released: *mut u8) -> i32 {
    ffi_guard(|| {
        if out_released.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let released = match SOURCES.acquire(handle) {
            Some(src) => src.retire_or_stop(handle),
            None => true,
        };
        // SAFETY: `out_released` verified non-null and writable.
        unsafe { *out_released = u8::from(released) };
        Ok(())
    })
}

/// Enables or pauses magnifier frame delivery (`vn_magcap_set_capture_enabled_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_magcap_set_capture_enabled_v2(handle: i64, enabled: u8) -> i32 {
    ffi_guard(|| {
        let src = SOURCES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        src.set_capture_enabled(enabled != 0);
        Ok(())
    })
}

/// Reads `(ready, running)` state flags (`vn_magcap_get_state_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_magcap_get_state_v2(
    handle: i64,
    out_ready: *mut u8,
    out_running: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_ready.is_null() || out_running.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let src = SOURCES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let (ready, running) = src.state();
        // SAFETY: both output pointers verified non-null and writable.
        unsafe {
            *out_ready = u8::from(ready);
            *out_running = u8::from(running);
        }
        Ok(())
    })
}

/// Adds a window handle to the magnifier exclusion list (`vn_magcap_add_exclude_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_magcap_add_exclude_v2(handle: i64, hwnd: i64) -> i32 {
    ffi_guard(|| {
        let src = SOURCES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let hwnd_isize = isize::try_from(hwnd).map_err(|_| VnStatus::InvalidArg)?;
        src.add_exclude(hwnd_isize);
        Ok(())
    })
}

/// Removes a window handle from the magnifier exclusion list (`vn_magcap_remove_exclude_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_magcap_remove_exclude_v2(handle: i64, hwnd: i64) -> i32 {
    ffi_guard(|| {
        let src = SOURCES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let hwnd_isize = isize::try_from(hwnd).map_err(|_| VnStatus::InvalidArg)?;
        src.remove_exclude(hwnd_isize);
        Ok(())
    })
}

/// Copies a captured BGRA region from magnifier into caller memory (`vn_magcap_capture_into_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_magcap_capture_into_v2(
    handle: i64,
    req: *const VnMagcapCaptureReq,
    destination: *mut u8,
    out_ok: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        magcap_capture_into_inner(
            handle,
            (r.x, r.y, r.width, r.height),
            (destination, Some(r.dst_cap)),
            out_ok,
        )
    })
}

/// Checks if the magnifier already holds a fresh usable frame for `rect` (`vn_magcap_has_usable_frame_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_magcap_has_usable_frame_v2(
    handle: i64,
    rect: *const VnMagcapRect,
    out_usable: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(rect)?;
        magcap_has_usable_frame_inner(handle, (r.x, r.y, r.width, r.height), out_usable)
    })
}

/// Validates received magnifier frame dimensions/stride/buffer bounds (`vn_magcap_is_complete_frame_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_magcap_is_complete_frame_v2(
    req: *const VnMagcapCompleteFrameReq,
    out_complete: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_complete.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let r = read_req(req)?;
        let ok = is_complete_frame(ReceivedFrameMetrics {
            requested_width: r.requested_width,
            requested_height: r.requested_height,
            received_width: r.received_width,
            received_height: r.received_height,
            received_stride: r.received_stride,
            buffer_length: r.buffer_length,
        });
        // SAFETY: `out_complete` verified non-null and writable.
        unsafe { *out_complete = u8::from(ok) };
        Ok(())
    })
}

/// Returns owned UTF-8 diagnostic status for `MagnifierSource` (`vn_magcap_debug_status_utf8_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_magcap_debug_status_utf8_v2(
    handle: i64,
    rect: *const VnMagcapRect,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if !valid_mut_ptr(out_utf8) {
            return Err(VnStatus::InvalidArg);
        }
        let r = read_req(rect)?;
        let src = SOURCES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let cap_rect = CaptureRect {
            left: r.x,
            top: r.y,
            right: r.x.saturating_add(r.width.max(0)),
            bottom: r.y.saturating_add(r.height.max(0)),
        };
        let owned = VnOwnedBytes::from_vec(src.format_debug_status(cap_rect).into_bytes())
            .map_err(|ref e| VnStatus::from(e))?;
        // SAFETY: `out_utf8` verified non-null, aligned, and writable.
        unsafe { *out_utf8 = owned };
        Ok(())
    })
}

/// Installs a synthetic frame on `MagnifierSource` for unit testing (`vn_magcap_test_install_frame_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_magcap_test_install_frame_v2(
    handle: i64,
    req: *const VnMagcapInstallFrameReq,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        magcap_test_install_frame_inner(
            handle,
            (r.width, r.height),
            (r.ready != 0, r.running != 0, r.frame_age_ms),
            (r.pixels, r.pixel_bytes),
        )
    })
}

/// Composes occluded desktop + window strip into BGRA `u32` buffer (`vn_backdrop_composite_frame_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_backdrop_composite_frame_v2(
    req: *const VnBackdropCompositeReq,
    out_ok: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        backdrop_composite_frame_inner(
            (r.x, r.y, r.width, r.height),
            (r.destination, r.publication),
            r.wait_ms,
            out_ok,
        )
    })
}

/// Stops and joins the background `BackdropComposite` worker cleanly (`vn_backdrop_shutdown_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_backdrop_shutdown_v2() -> i32 {
    super::presenter_abi::backdrop_shutdown()
}
