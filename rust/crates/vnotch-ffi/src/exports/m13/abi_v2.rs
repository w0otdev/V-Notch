//! ABI 2.2 coarse and pixel-kernel FFI exports for M13 webcam (`<= 4` params, `ffi_guard`).

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" FFI export validates pointer nullness, lengths, and alignment inside ffi_guard"
)]

use std::slice;

use vnotch_core::VnCoreError;
use vnotch_core::webcam::{
    MAX_PIXELS, PlaneCopyParams, PlaneDesc, WebcamPixelFormat, validate_surface_write_args,
};

use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::events::acquire_shell_event_session;
use crate::exports::m04::{read_req, to_status, write_out};
use crate::simd::webcam::{
    convert_gray8_to_bgra8_fast, convert_nv12_to_bgra8_fast, convert_rgb_in_place_fast,
    convert_rgb24_to_bgra8_fast, convert_yuy2_to_bgra8_fast, copy_validated_plane_fast,
};
use crate::sys::webcam::{
    CaptureStartConfig, WebcamEventSink, capture_acquire, capture_create, capture_destroy,
    enumerate_devices_json, gpu_create, gpu_destroy, gpu_present, gpu_submit,
};

use super::pods::{
    VnWebcamAcquireRequest, VnWebcamFramePod, VnWebcamGpuCreateRequest, VnWebcamPlaneCopyRequest,
    VnWebcamStartRequest, VnWebcamStatePod,
};

const E_INVALIDARG_HR: i32 = -2_147_024_809;
const E_NOINTERFACE_HR: i32 = -2_147_467_262;

fn map_hresult_to_status(hr: i32) -> VnStatus {
    if hr == 0 || hr == 1 {
        return VnStatus::Ok;
    }
    if hr == E_INVALIDARG_HR {
        return VnStatus::InvalidArg;
    }
    if hr == E_NOINTERFACE_HR {
        return VnStatus::Fail;
    }
    // `DXGI_ERROR_UNSUPPORTED` (0x887A0004) triggers CPU fallback cleanly with `VN_OK`.
    if hr == 0x887A_0004_u32.cast_signed() {
        return VnStatus::Ok;
    }
    VnStatus::Fail
}

/// Enumerates video color cameras as UTF-8 JSON `[{"id":"...","name":"..."}]`.
///
/// Caller must free non-empty `out_json` via `vn_free_bytes`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_enumerate_devices(out_json: *mut VnOwnedBytes) -> i32 {
    ffi_guard(|| {
        write_out(out_json, VnOwnedBytes::empty())?;
        let json = enumerate_devices_json().map_err(to_status)?;
        let owned = VnOwnedBytes::from_string(json).map_err(to_status)?;
        write_out(out_json, owned)
    })
}

/// Creates a webcam capture engine instance and returns its generational handle.
///
/// When `session > 0`, forwards `WebcamFrameReady`/`WebcamFailed` to that M04 `ShellEvents` queue.
/// When `session == 0`, binds a local queue drained by [`vn_webcam_capture_poll_events`].
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_capture_create(session: i64, out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        write_out(out_handle, 0)?;
        let sink = match session.cmp(&0) {
            std::cmp::Ordering::Equal => WebcamEventSink::new_local(),
            std::cmp::Ordering::Greater => {
                let queue = acquire_shell_event_session(session).ok_or(VnStatus::InvalidArg)?;
                WebcamEventSink::Shell(queue)
            }
            std::cmp::Ordering::Less => return Err(VnStatus::InvalidArg),
        };
        let handle = capture_create(sink).map_err(to_status)?;
        write_out(out_handle, handle)
    })
}

/// Polls up to `max_events` queued webcam events as UTF-8 JSON for `session == 0` capture handles.
///
/// Caller must free non-empty `out_json_utf8` via `vn_free_bytes`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_capture_poll_events(
    handle: i64,
    max_events: u32,
    out_json_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        write_out(out_json_utf8, VnOwnedBytes::empty())?;
        let engine = capture_acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let cap = usize::try_from(max_events).unwrap_or(64).min(256);
        let events = engine.drain_local_events(cap);
        if events.is_empty() {
            return Ok(());
        }
        let json = serde_json::to_vec(&events).map_err(|_| VnStatus::Fail)?;
        let owned = VnOwnedBytes::from_vec(json).map_err(to_status)?;
        write_out(out_json_utf8, owned)
    })
}

/// Destroys a webcam capture engine handle and detaches active capture resources.
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_capture_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if capture_destroy(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Starts asynchronous capture for the specified `VnWebcamStartRequest`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_capture_start(
    handle: i64,
    req: *const VnWebcamStartRequest,
    out_generation: *mut u64,
) -> i32 {
    ffi_guard(|| {
        write_out(out_generation, 0)?;
        let engine = capture_acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let req_val = read_req(req)?;
        let device_id = read_optional_utf8(req_val.device_id_utf8, req_val.device_id_len)?;
        let generation = engine
            .start(CaptureStartConfig {
                device_id,
                max_preview_width: req_val.max_preview_width,
                max_preview_height: req_val.max_preview_height,
                target_fps: req_val.target_fps,
            })
            .map_err(to_status)?;
        write_out(out_generation, generation)
    })
}

/// Stops capture immediately (`stop_mode = 0`) or gracefully (`stop_mode = 1`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_capture_stop(
    handle: i64,
    stop_mode: u32,
    out_generation: *mut u64,
) -> i32 {
    ffi_guard(|| {
        write_out(out_generation, 0)?;
        if stop_mode > 1 {
            return Err(VnStatus::InvalidArg);
        }
        let engine = capture_acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let generation = engine.stop(stop_mode);
        write_out(out_generation, generation)
    })
}

/// Advances and returns the capture session's monotonic generation token.
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_capture_next_generation(
    handle: i64,
    out_generation: *mut u64,
) -> i32 {
    ffi_guard(|| {
        write_out(out_generation, 0)?;
        let engine = capture_acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let generation = engine.next_generation();
        write_out(out_generation, generation)
    })
}

/// Reads the current capture lifecycle state into `out_state`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_capture_get_state(
    handle: i64,
    out_state: *mut VnWebcamStatePod,
) -> i32 {
    ffi_guard(|| {
        write_out(out_state, VnWebcamStatePod::default())?;
        let engine = capture_acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let snap = engine.state_snapshot();
        write_out(
            out_state,
            VnWebcamStatePod {
                generation: snap.generation,
                is_active: u8::from(snap.is_active()),
                is_starting: u8::from(snap.is_starting()),
                is_stopping: u8::from(snap.is_stopping()),
                has_reader: u8::from(snap.has_reader),
                gpu_enabled: u8::from(snap.gpu_enabled),
                reserved: [0; 3],
            },
        )
    })
}

/// Polls GPU readiness or acquires the front CPU frame (`presenter_handle` or `cpu_dst`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_acquire_frame(
    capture_handle: i64,
    req: *const VnWebcamAcquireRequest,
    out_frame: *mut VnWebcamFramePod,
) -> i32 {
    ffi_guard(|| {
        write_out(out_frame, VnWebcamFramePod::default())?;
        let engine = capture_acquire(capture_handle).ok_or(VnStatus::InvalidArg)?;
        let req_val = read_req(req)?;
        let cpu_slice = if req_val.presenter_handle == 0 && !req_val.cpu_dst.is_null() {
            let cap = usize::try_from(req_val.cpu_dst_cap).map_err(|_| VnStatus::InvalidArg)?;
            // SAFETY: Caller supplied non-null `cpu_dst` with capacity `cpu_dst_cap`.
            Some(unsafe { slice::from_raw_parts_mut(req_val.cpu_dst, cap) })
        } else {
            None
        };
        let frame = engine
            .acquire_frame(req_val.presenter_handle, cpu_slice)
            .map_err(to_status)?;
        write_out(
            out_frame,
            VnWebcamFramePod {
                generation: frame.generation,
                surface9_ptr: frame.surface9_ptr,
                width: frame.width,
                height: frame.height,
                stride: frame.stride,
                kind: frame.kind as u32,
                last_hresult: frame.last_hresult,
                reserved: 0,
            },
        )
    })
}

/// ABI 2.2 standalone GPU `SurfaceCopy` creation returning `VnStatus` + diagnostic `HRESULT`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_gpu_create_v2(
    req: *const VnWebcamGpuCreateRequest,
    out_handle: *mut i64,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_out(out_handle, 0)?;
        write_out(out_hresult, E_INVALIDARG_HR)?;
        let req_val = read_req(req)?;
        // SAFETY: `req_val.device9_ptr` is validated inside `gpu_create`.
        let (handle, hr) =
            unsafe { gpu_create(req_val.device9_ptr, req_val.width, req_val.height) };
        write_out(out_hresult, hr)?;
        if hr < 0 {
            return Err(map_hresult_to_status(hr));
        }
        write_out(out_handle, handle)
    })
}

/// ABI 2.2 standalone GPU frame submission returning `VnStatus` + diagnostic `HRESULT`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_gpu_submit_v2(
    handle: i64,
    surface_unknown: isize,
    owner_unknown: isize,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_out(out_hresult, E_INVALIDARG_HR)?;
        // SAFETY: Pointer validation & COM QI handled in `gpu_submit`.
        let hr = unsafe { gpu_submit(handle, surface_unknown, owner_unknown) };
        write_out(out_hresult, hr)?;
        let status = map_hresult_to_status(hr);
        if status == VnStatus::Ok {
            Ok(())
        } else {
            Err(status)
        }
    })
}

/// ABI 2.2 standalone GPU frame present returning `VnStatus` + diagnostic `HRESULT`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_gpu_present_v2(
    handle: i64,
    destination_surface9: isize,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_out(out_hresult, E_INVALIDARG_HR)?;
        // SAFETY: Pointer validation handled in `gpu_present`.
        let hr = unsafe { gpu_present(handle, destination_surface9) };
        write_out(out_hresult, hr)?;
        let status = map_hresult_to_status(hr);
        if status == VnStatus::Ok {
            Ok(())
        } else {
            Err(status)
        }
    })
}

/// ABI 2.2 standalone GPU `SurfaceCopy` destruction returning `VnStatus`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_gpu_destroy_v2(handle: i64) -> i32 {
    ffi_guard(|| {
        if gpu_destroy(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

fn validate_plane_copy_request(
    r: &VnWebcamPlaneCopyRequest,
) -> Result<(PlaneCopyParams, usize, usize), VnStatus> {
    if r.src.is_null() || r.dst.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    let format = WebcamPixelFormat::try_from(r.format).map_err(to_status)?;
    validate_surface_write_args(r.desc.width, r.desc.height, r.dst_pitch).map_err(to_status)?;
    if r.src_cap < r.desc.buffer_capacity {
        return Err(VnStatus::InvalidArg);
    }
    let src_len = usize::try_from(r.src_cap).map_err(|_| VnStatus::InvalidArg)?;
    let h = usize::try_from(r.desc.height).map_err(|_| VnStatus::InvalidArg)?;
    let dst_pitch = usize::try_from(r.dst_pitch).map_err(|_| VnStatus::InvalidArg)?;
    let dst_len = dst_pitch.checked_mul(h).ok_or(VnStatus::InvalidArg)?;
    let max_slice = usize::try_from(isize::MAX).unwrap_or(usize::MAX);
    if src_len > max_slice || dst_len > max_slice {
        return Err(VnStatus::InvalidArg);
    }
    let params = PlaneCopyParams {
        desc: PlaneDesc {
            width: r.desc.width,
            height: r.desc.height,
            start_index: r.desc.start_index,
            stride: r.desc.stride,
            buffer_capacity: r.desc.buffer_capacity,
        },
        format,
        alpha_mode: r.alpha_mode,
        dst_pitch: r.dst_pitch,
    };
    Ok((params, src_len, dst_len))
}

/// Validates source plane geometry (`VnWebcamPlaneCopyRequest`) and copies/converts into strided `BGRA8`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_validate_and_copy_plane(
    req: *const VnWebcamPlaneCopyRequest,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        let (params, src_len, dst_len) = validate_plane_copy_request(&r)?;
        // SAFETY: `src` and `dst` are non-null and validated for surface bounds and capacities above.
        let (src, dst) = unsafe {
            (
                slice::from_raw_parts(r.src, src_len),
                slice::from_raw_parts_mut(r.dst, dst_len),
            )
        };
        copy_validated_plane_fast(src, &params, dst).map_err(to_status)
    })
}

/// Converts RGBA/BGRA pixels in place (`is_rgba != 0`, `alpha_mode: 0=Premul, 1=Straight, 2=Ignore`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_convert_rgb_in_place(
    pixels: *mut u8,
    length: i32,
    is_rgba: u8,
    alpha_mode: i32,
) -> i32 {
    ffi_guard(|| {
        if pixels.is_null() || length < 0 {
            return Err(VnStatus::InvalidArg);
        }
        let len = usize::try_from(length).map_err(|_| VnStatus::InvalidArg)?;
        // SAFETY: Caller supplies non-null writable `pixels` buffer of at least `len` bytes.
        let slice = unsafe { slice::from_raw_parts_mut(pixels, len) };
        convert_rgb_in_place_fast(slice, is_rgba != 0, alpha_mode).map_err(to_status)
    })
}

/// Expands `pixel_count` `Gray8` pixels into `BGRA8`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_convert_gray8_to_bgra8(
    src: *const u8,
    pixel_count: i32,
    dst: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if src.is_null() || dst.is_null() || !(0..=MAX_PIXELS).contains(&pixel_count) {
            return Err(VnStatus::InvalidArg);
        }
        let count = usize::try_from(pixel_count).map_err(|_| VnStatus::InvalidArg)?;
        // SAFETY: `count <= MAX_PIXELS` guarantees `count * 4 <= i32::MAX` and valid non-null slices.
        let (src_slice, dst_slice) = unsafe {
            (
                slice::from_raw_parts(src, count),
                slice::from_raw_parts_mut(dst, count * 4),
            )
        };
        convert_gray8_to_bgra8_fast(src_slice, count, dst_slice).map_err(to_status)
    })
}

/// Converts a contiguous `NV12` frame (even `width`/`height`) into `BGRA8`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_convert_nv12_to_bgra8(
    src: *const u8,
    width: i32,
    height: i32,
    dst: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if src.is_null() || dst.is_null() || width <= 0 || height <= 0 {
            return Err(VnStatus::InvalidArg);
        }
        if (width & 1) != 0 || (height & 1) != 0 {
            return Err(VnStatus::InvalidArg);
        }
        let total = i64::from(width) * i64::from(height);
        if total > i64::from(MAX_PIXELS) {
            return Err(VnStatus::InvalidArg);
        }
        let pixels = usize::try_from(total).map_err(|_| VnStatus::InvalidArg)?;
        // SAFETY: `pixels <= MAX_PIXELS` guarantees `pixels + pixels / 2` and `pixels * 4` fit in `usize`.
        let (src_slice, dst_slice) = unsafe {
            (
                slice::from_raw_parts(src, pixels + pixels / 2),
                slice::from_raw_parts_mut(dst, pixels * 4),
            )
        };
        convert_nv12_to_bgra8_fast(src_slice, width, height, dst_slice).map_err(to_status)
    })
}

/// Converts `pixel_count` packed `YUY2` pixels into `BGRA8`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_convert_yuy2_to_bgra8(
    src: *const u8,
    pixel_count: i32,
    dst: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if src.is_null() || dst.is_null() || !(0..=MAX_PIXELS).contains(&pixel_count) {
            return Err(VnStatus::InvalidArg);
        }
        let count = usize::try_from(pixel_count).map_err(|_| VnStatus::InvalidArg)?;
        // SAFETY: `count <= MAX_PIXELS` ensures `count * 2` and `count * 4` do not overflow.
        let (src_slice, dst_slice) = unsafe {
            (
                slice::from_raw_parts(src, count * 2),
                slice::from_raw_parts_mut(dst, count * 4),
            )
        };
        convert_yuy2_to_bgra8_fast(src_slice, count, dst_slice).map_err(to_status)
    })
}

/// Converts `pixel_count` packed 24-bit `RGB24` (`is_bgr == 0`) or `BGR24` (`is_bgr != 0`) into `BGRA8`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_convert_rgb24_to_bgra8(
    src: *const u8,
    pixel_count: i32,
    is_bgr: u8,
    dst: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if src.is_null() || dst.is_null() || !(0..=MAX_PIXELS).contains(&pixel_count) {
            return Err(VnStatus::InvalidArg);
        }
        let count = usize::try_from(pixel_count).map_err(|_| VnStatus::InvalidArg)?;
        // SAFETY: `count <= MAX_PIXELS` guarantees `count * 3` and `count * 4` fit in `usize`.
        let (src_slice, dst_slice) = unsafe {
            (
                slice::from_raw_parts(src, count * 3),
                slice::from_raw_parts_mut(dst, count * 4),
            )
        };
        convert_rgb24_to_bgra8_fast(src_slice, count, is_bgr != 0, dst_slice).map_err(to_status)
    })
}

fn read_optional_utf8(ptr: *const u8, len: u32) -> Result<Option<String>, VnStatus> {
    if len == 0 {
        return Ok(None);
    }
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    let len_u = usize::try_from(len).map_err(|_| VnStatus::InvalidArg)?;
    // SAFETY: Non-null UTF-8 pointer with validated byte length `len_u`.
    let bytes = unsafe { slice::from_raw_parts(ptr, len_u) };
    let text = core::str::from_utf8(bytes)
        .map_err(|_| VnCoreError::InvalidArg("device id is not valid UTF-8"))
        .map_err(to_status)?;
    Ok(Some(text.to_owned()))
}
