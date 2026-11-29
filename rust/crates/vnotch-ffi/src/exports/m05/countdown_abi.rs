//! ABI 2.2 coarse-grained `CountdownHandle` and Calendar strip v2 exports.

use vnotch_core::power::{calendar_geometry, calendar_scroll_step, parse_custom_duration_ticks};

use super::pods::{
    VnCalendarGeometryPod, VnCalendarScrollRequest, VnCalendarScrollResultPod,
    VnCountdownSnapshotPod, map_core_err, read_aligned_pod, read_utf8_slice, write_aligned_pod,
    write_u8_flag,
};
use crate::abi::{VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m05::{
    COUNTDOWN_OP_ADJUST_DURATION, COUNTDOWN_OP_PAUSE, COUNTDOWN_OP_RESET, COUNTDOWN_OP_RESUME,
    COUNTDOWN_OP_SET_CUSTOM_TICKS, COUNTDOWN_OP_SNAPSHOT, COUNTDOWN_OP_START, COUNTDOWN_OP_TICK,
    CountdownHost,
};

static COUNTDOWN_HOSTS: HandleRegistry<CountdownHost> = HandleRegistry::new();

/// Creates a `CountdownHandle` (`vn_countdown_create`).
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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

/// Enables or pauses the 30s calendar day-rollover tick flag on a `CountdownHandle` (`vn_calendar_set_day_tick_enabled`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_calendar_set_day_tick_enabled(countdown_handle: i64, enabled: u8) -> i32 {
    ffi_guard(|| {
        let host = COUNTDOWN_HOSTS
            .acquire(countdown_handle)
            .ok_or(VnStatus::InvalidArg)?;
        host.set_day_tick_enabled(enabled != 0);
        Ok(())
    })
}

/// Writes canonical calendar strip geometry (`vn_calendar_get_geometry_v2`).
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
