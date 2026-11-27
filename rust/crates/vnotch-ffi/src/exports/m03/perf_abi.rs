//! ABI 2.2 `PerfMonitorHandle` and naturally aligned preset C exports.

use std::ptr;

use vnotch_core::perf::{
    PerfHealthLevel, SelectionMatchFlags, apply_preset, decide_selection, match_preset,
};

use super::pods::{
    VnPerfLogPushRequest, VnPerfSampleInputPod, VnPerfSnapshotPod, VnPerformancePresetState,
    VnPresetSelectionOut, VnPresetSelectionRequest, from_core_preset_state, from_core_snapshot,
    read_utf8_slice, to_core_preset_state, to_core_sample_input, write_owned_bytes,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m03::{PerfMonitorHost, recommend_hardware_tier};

static PERF_MONITORS: HandleRegistry<PerfMonitorHost> = HandleRegistry::new();

/// Creates a `PerfMonitorHandle` (`vn_perf_monitor_create`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `out_perf` non-null before writing inside ffi_guard"
)]
pub extern "system" fn vn_perf_monitor_create(_session: i64, out_perf: *mut i64) -> i32 {
    ffi_guard(|| {
        if out_perf.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let host = PerfMonitorHost::new(false);
        let handle = PERF_MONITORS.insert(host).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_perf` is non-null caller-allocated `i64`.
        unsafe {
            ptr::write(out_perf, handle);
        }
        Ok(())
    })
}

/// Destroys a `PerfMonitorHandle` and stops its background PDH sampler thread (`vn_perf_monitor_destroy`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_perf_monitor_destroy(perf: i64) -> i32 {
    ffi_guard(|| {
        if PERF_MONITORS.remove(perf) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Enables or pauses PDH GPU counter sampling on `perf` (`vn_perf_monitor_set_gpu_sampling`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_perf_monitor_set_gpu_sampling(perf: i64, enable: u8) -> i32 {
    ffi_guard(|| {
        let host = PERF_MONITORS.acquire(perf).ok_or(VnStatus::InvalidArg)?;
        host.set_gpu_sampling(enable != 0);
        Ok(())
    })
}

/// Samples OS/GPU telemetry and evaluates anomalies into `out_snapshot` (`vn_perf_monitor_sample_snapshot`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `input` and `out_snapshot` pointers inside ffi_guard"
)]
pub extern "system" fn vn_perf_monitor_sample_snapshot(
    perf: i64,
    input: *const VnPerfSampleInputPod,
    out_snapshot: *mut VnPerfSnapshotPod,
) -> i32 {
    ffi_guard(|| {
        if input.is_null() || out_snapshot.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let host = PERF_MONITORS.acquire(perf).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `input` is verified non-null `VnPerfSampleInputPod`.
        let pod_in = unsafe { ptr::read(input) };
        let core_in = to_core_sample_input(&pod_in);
        let snap = host.tick(&core_in);
        let pod_out = from_core_snapshot(&snap);
        // SAFETY: `out_snapshot` is verified non-null writable `VnPerfSnapshotPod`.
        unsafe {
            ptr::write(out_snapshot, pod_out);
        }
        Ok(())
    })
}

/// Serializes diagnostic (`log_kind == 0`) or service (`log_kind == 1`) logs as `postcard` bytes.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `out_postcard` before delegating to `write_owned_bytes`"
)]
pub extern "system" fn vn_perf_monitor_get_logs(
    perf: i64,
    log_kind: u32,
    out_postcard: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if log_kind > 1 || out_postcard.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let host = PERF_MONITORS.acquire(perf).ok_or(VnStatus::InvalidArg)?;
        let bytes = host
            .encode_logs_postcard(log_kind == 1)
            .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_postcard` verified non-null.
        unsafe { write_owned_bytes(out_postcard, bytes) }
    })
}

/// Clears diagnostic (`0`) or service (`1`) log ring buffer (`vn_perf_monitor_clear_logs`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_perf_monitor_clear_logs(perf: i64, log_kind: u32) -> i32 {
    ffi_guard(|| {
        if log_kind > 1 {
            return Err(VnStatus::InvalidArg);
        }
        let host = PERF_MONITORS.acquire(perf).ok_or(VnStatus::InvalidArg)?;
        host.clear_logs(log_kind == 1);
        Ok(())
    })
}

/// Increments or decrements verbose log capture reference count (`vn_perf_monitor_set_verbose_capture`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_perf_monitor_set_verbose_capture(perf: i64, enable: u8) -> i32 {
    ffi_guard(|| {
        let host = PERF_MONITORS.acquire(perf).ok_or(VnStatus::InvalidArg)?;
        let _ = host.set_verbose(enable != 0);
        Ok(())
    })
}

/// Pushes a runtime diagnostic log entry (`vn_perf_monitor_push_runtime_log`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req` and embedded UTF-8 slice pointers inside ffi_guard"
)]
pub extern "system" fn vn_perf_monitor_push_runtime_log(
    perf: i64,
    req: *const VnPerfLogPushRequest,
) -> i32 {
    ffi_guard(|| {
        if req.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let host = PERF_MONITORS.acquire(perf).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `req` is non-null caller pointer.
        let r = unsafe { ptr::read(req) };
        let severity = match r.severity {
            0 => PerfHealthLevel::Nominal,
            1 => PerfHealthLevel::Warning,
            2 => PerfHealthLevel::Critical,
            _ => return Err(VnStatus::InvalidArg),
        };
        // SAFETY: Caller guarantees `(r.cat_utf8, r.cat_len)` is valid UTF-8.
        let cat = unsafe { read_utf8_slice(r.cat_utf8, r.cat_len)? };
        // SAFETY: Caller guarantees `(r.msg_utf8, r.msg_len)` is valid UTF-8.
        let msg = unsafe { read_utf8_slice(r.msg_utf8, r.msg_len)? };
        let _ = host.push_log(severity, cat, msg);
        Ok(())
    })
}

/// Applies performance preset `preset_id` to `current` (`vn_perf_preset_apply_v2`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `current` and `out_next` non-null inside ffi_guard"
)]
pub extern "system" fn vn_perf_preset_apply_v2(
    preset_id: i32,
    current: *const VnPerformancePresetState,
    out_next: *mut VnPerformancePresetState,
) -> i32 {
    ffi_guard(|| {
        if current.is_null() || out_next.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Both `current` and `out_next` were checked non-null.
        let cur = unsafe { ptr::read(current) };
        let next =
            apply_preset(preset_id, to_core_preset_state(&cur)).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_next` is non-null writable `VnPerformancePresetState`.
        unsafe {
            ptr::write(out_next, from_core_preset_state(next));
        }
        Ok(())
    })
}

/// Matches a `VnPerformancePresetState` against the 4 canonical presets (`vn_perf_preset_match_v2`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `state` and `out_preset_id` non-null inside ffi_guard"
)]
pub extern "system" fn vn_perf_preset_match_v2(
    state: *const VnPerformancePresetState,
    out_preset_id: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if state.is_null() || out_preset_id.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `state` verified non-null.
        let s = unsafe { ptr::read(state) };
        let matched = match_preset(to_core_preset_state(&s));
        // SAFETY: `out_preset_id` verified non-null.
        unsafe {
            ptr::write(out_preset_id, matched);
        }
        Ok(())
    })
}

/// Evaluates active preset selection & backup decision (`vn_perf_preset_decide_selection_v2`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req`, `req.current`, and `out_result` non-null inside ffi_guard"
)]
pub extern "system" fn vn_perf_preset_decide_selection_v2(
    req: *const VnPresetSelectionRequest,
    out_result: *mut VnPresetSelectionOut,
) -> i32 {
    ffi_guard(|| {
        if req.is_null() || out_result.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `req` verified non-null.
        let r = unsafe { ptr::read(req) };
        if r.current.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `r.current` verified non-null.
        let cur = unsafe { ptr::read(r.current) };
        let flags = SelectionMatchFlags {
            has_backup: (r.flags & 1) != 0,
            matches_backup_full: (r.flags & 2) != 0,
            matches_last_preset_full: (r.flags & 4) != 0,
        };
        let dec = decide_selection(to_core_preset_state(&cur), flags, r.preferred_selection);
        let out = VnPresetSelectionOut {
            active_item: dec.active_item,
            should_backup: u8::from(dec.should_backup_on_preset_select),
            reserved: [0; 3],
        };
        // SAFETY: `out_result` verified non-null.
        unsafe {
            ptr::write(out_result, out);
        }
        Ok(())
    })
}

/// Probes host RAM, CPU logical cores, DXGI VRAM, and battery status (`vn_perf_preset_recommend_hardware_tier`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `out_preset_id` non-null inside ffi_guard"
)]
pub extern "system" fn vn_perf_preset_recommend_hardware_tier(out_preset_id: *mut i32) -> i32 {
    ffi_guard(|| {
        if out_preset_id.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let tier = recommend_hardware_tier();
        // SAFETY: `out_preset_id` verified non-null.
        unsafe {
            ptr::write(out_preset_id, tier);
        }
        Ok(())
    })
}
