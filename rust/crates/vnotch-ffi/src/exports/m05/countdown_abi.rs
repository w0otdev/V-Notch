//! ABI 2.2 coarse-grained `CountdownHandle` and Calendar strip v2 exports.

use vnotch_core::foundation::controls::{
    calendar_center_index_from_strip_x, calendar_clamp_index, calendar_highlight_x_for_index,
    calendar_strip_x_for_index,
};
use vnotch_core::power::{
    CountdownEngine, calendar_geometry, calendar_scroll_step, compute_adjust_ticks,
    compute_progress, format_remaining_ticks, parse_custom_duration_ticks,
};

use super::pods::{
    VnCalendarGeometryPod, VnCalendarScrollRequest, VnCalendarScrollResultPod,
    VnCountdownSnapshotPod, map_core_err, read_aligned_pod, read_utf8_slice, write_aligned_pod,
    write_owned_string, write_u8_flag,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m05::{
    COUNTDOWN_OP_ADJUST_DURATION, COUNTDOWN_OP_PAUSE, COUNTDOWN_OP_RESET, COUNTDOWN_OP_RESUME,
    COUNTDOWN_OP_SET_CUSTOM_TICKS, COUNTDOWN_OP_SNAPSHOT, COUNTDOWN_OP_START, COUNTDOWN_OP_TICK,
    CountdownHost,
};

static COUNTDOWN_HOSTS: HandleRegistry<CountdownHost> = HandleRegistry::new();

/// Creates a `CountdownHandle` (`vn_countdown_create`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness and natural alignment before writing inside ffi_guard"
)]
pub extern "system" fn vn_countdown_create(session: i64, out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        if out_handle.is_null() || !out_handle.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let handle = COUNTDOWN_HOSTS
            .insert(CountdownHost::for_session(session))
            .map_err(|e| map_core_err(&e))?;
        // SAFETY: `out_handle` was checked non-null and aligned above.
        unsafe { write_aligned_pod(out_handle, handle) }
    })
}

/// Destroys a `CountdownHandle` (`vn_countdown_destroy`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_countdown_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if COUNTDOWN_HOSTS.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Executes a countdown state-machine command (`0=tick, 1=start, 2=pause, 3=resume, 4=reset, 5=adjust_dir, 6=set_custom_ticks, 7=snapshot`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates `out_snapshot` nullness and natural alignment inside ffi_guard"
)]
pub extern "system" fn vn_countdown_command(
    handle: i64,
    op: u32,
    arg: i64,
    out_snapshot: *mut VnCountdownSnapshotPod,
) -> i32 {
    ffi_guard(|| {
        if out_snapshot.is_null() || !out_snapshot.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let host = COUNTDOWN_HOSTS
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        let mapped_op = match op {
            0 => COUNTDOWN_OP_TICK,
            1 => COUNTDOWN_OP_START,
            2 => COUNTDOWN_OP_PAUSE,
            3 => COUNTDOWN_OP_RESUME,
            4 => COUNTDOWN_OP_RESET,
            5 => COUNTDOWN_OP_ADJUST_DURATION,
            6 => COUNTDOWN_OP_SET_CUSTOM_TICKS,
            7 => COUNTDOWN_OP_SNAPSHOT,
            _ => return Err(VnStatus::InvalidArg),
        };
        let snap = host.command(mapped_op, arg);
        // SAFETY: `write_aligned_pod` checks non-null and natural alignment.
        unsafe { write_aligned_pod(out_snapshot, VnCountdownSnapshotPod::from(snap)) }
    })
}

/// Parses a human countdown duration string into 100ns ticks (`vn_countdown_parse_duration`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates UTF-8 input and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_countdown_parse_duration(
    text_utf8: *const u8,
    len: u32,
    out_ticks: *mut i64,
    out_ok: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_ticks.is_null() || !out_ticks.is_aligned() || out_ok.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf8_slice` handles `len == 0` and validates UTF-8.
        let text = unsafe { read_utf8_slice(text_utf8, len) }?;
        let parsed = parse_custom_duration_ticks(text);
        // SAFETY: `write_aligned_pod` verifies non-null and 8-byte alignment on `out_ticks`.
        unsafe { write_aligned_pod(out_ticks, parsed.unwrap_or(0)) }?;
        // SAFETY: `write_u8_flag` verifies non-null `out_ok`.
        unsafe { write_u8_flag(out_ok, parsed.is_some()) }
    })
}

/// Writes canonical calendar strip geometry (`vn_calendar_get_geometry_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates `out_geom` nullness and natural alignment inside ffi_guard"
)]
pub extern "system" fn vn_calendar_get_geometry_v2(out_geom: *mut VnCalendarGeometryPod) -> i32 {
    ffi_guard(|| {
        let pod = VnCalendarGeometryPod::from(calendar_geometry());
        // SAFETY: `write_aligned_pod` validates non-null and natural alignment.
        unsafe { write_aligned_pod(out_geom, pod) }
    })
}

/// Advances calendar wheel scroll accumulator by one wheel event (`vn_calendar_scroll_step`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates input/output POD nullness and natural alignment inside ffi_guard"
)]
pub extern "system" fn vn_calendar_scroll_step(
    req: *const VnCalendarScrollRequest,
    out_res: *mut VnCalendarScrollResultPod,
) -> i32 {
    ffi_guard(|| {
        if out_res.is_null() || !out_res.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_aligned_pod` validates non-null and natural alignment.
        let r = unsafe { read_aligned_pod(req) }?;
        let step = calendar_scroll_step(r.accumulator, r.delta, r.current_center_idx);
        // SAFETY: `write_aligned_pod` validates non-null and natural alignment.
        unsafe { write_aligned_pod(out_res, VnCalendarScrollResultPod::from(step)) }
    })
}

/// Formats remaining 100ns countdown ticks as `MM:SS` or `HH:MM:SS` (`vn_countdown_format_remaining`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates `out_utf8` nullness and alignment inside ffi_guard"
)]
pub extern "system" fn vn_countdown_format_remaining(
    remaining_ticks: i64,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        let formatted = format_remaining_ticks(remaining_ticks);
        // SAFETY: `write_owned_string` validates non-null and natural alignment.
        unsafe { write_owned_string(out_utf8, formatted) }
    })
}

/// Computes stepped countdown duration ticks and changed flag (`vn_countdown_adjust_ticks_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness and alignment inside ffi_guard"
)]
pub extern "system" fn vn_countdown_adjust_ticks_v2(
    current_duration_ticks: i64,
    direction: i32,
    out_next_ticks: *mut i64,
    out_changed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_next_ticks.is_null() || !out_next_ticks.is_aligned() || out_changed.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let (next, changed) = compute_adjust_ticks(current_duration_ticks, direction);
        // SAFETY: `out_next_ticks` verified non-null and aligned above.
        unsafe { write_aligned_pod(out_next_ticks, next) }?;
        // SAFETY: `out_changed` verified non-null above.
        unsafe { write_u8_flag(out_changed, changed) }
    })
}

/// Computes normalized elapsed progress in `[0.0, 1.0]` (`vn_countdown_progress_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness and alignment inside ffi_guard"
)]
pub extern "system" fn vn_countdown_progress_v2(
    duration_ticks: i64,
    remaining_ticks: i64,
    out_progress: *mut f64,
) -> i32 {
    ffi_guard(|| {
        let progress = compute_progress(duration_ticks, remaining_ticks);
        // SAFETY: `write_aligned_pod` checks non-null and natural alignment.
        unsafe { write_aligned_pod(out_progress, progress) }
    })
}

/// Clamps custom countdown duration ticks to canonical `[5s, 7d]` bounds (`vn_countdown_clamp_ticks_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness and alignment inside ffi_guard"
)]
pub extern "system" fn vn_countdown_clamp_ticks_v2(ticks: i64, out_clamped: *mut i64) -> i32 {
    ffi_guard(|| {
        let mut engine = CountdownEngine::new();
        let snap = engine.set_custom_duration(ticks, 0);
        // SAFETY: `write_aligned_pod` checks non-null and natural alignment.
        unsafe { write_aligned_pod(out_clamped, snap.duration_ticks) }
    })
}

/// Clamps calendar day index to `[0, TOTAL_DAYS - 1]` (`vn_calendar_clamp_index_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness and alignment inside ffi_guard"
)]
pub extern "system" fn vn_calendar_clamp_index_v2(idx: i32, out_clamped: *mut i32) -> i32 {
    ffi_guard(|| {
        // SAFETY: `write_aligned_pod` checks non-null and natural alignment.
        unsafe { write_aligned_pod(out_clamped, calendar_clamp_index(idx)) }
    })
}

/// Computes calendar strip center index from strip X offset (`vn_calendar_center_index_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness and alignment inside ffi_guard"
)]
pub extern "system" fn vn_calendar_center_index_v2(strip_x: f64, out_center_idx: *mut i32) -> i32 {
    ffi_guard(|| {
        // SAFETY: `write_aligned_pod` checks non-null and natural alignment.
        unsafe { write_aligned_pod(out_center_idx, calendar_center_index_from_strip_x(strip_x)) }
    })
}

/// Computes calendar highlight ring X position for `center_idx` (`vn_calendar_highlight_x_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness and alignment inside ffi_guard"
)]
pub extern "system" fn vn_calendar_highlight_x_v2(
    center_idx: i32,
    out_highlight_x: *mut f64,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `write_aligned_pod` checks non-null and natural alignment.
        unsafe { write_aligned_pod(out_highlight_x, calendar_highlight_x_for_index(center_idx)) }
    })
}

/// Computes calendar strip X offset for `center_idx` (`vn_calendar_strip_x_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness and alignment inside ffi_guard"
)]
pub extern "system" fn vn_calendar_strip_x_v2(center_idx: i32, out_strip_x: *mut f64) -> i32 {
    ffi_guard(|| {
        // SAFETY: `write_aligned_pod` checks non-null and natural alignment.
        unsafe { write_aligned_pod(out_strip_x, calendar_strip_x_for_index(center_idx)) }
    })
}
