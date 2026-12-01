//! ABI 2.2 `PerfMonitorHandle` and naturally aligned preset C exports.

use std::ptr;

use vnotch_core::perf::{
    PerfHealthLevel, RuntimeLogInput, SelectionMatchFlags, SystemMonitorState, apply_preset,
    decide_selection, match_preset,
};

use super::pods::{
    VnPerfLogPushRequest, VnPerfSampleInputPod, VnPerfSampleInputsPod, VnPerfSnapshotPod,
    VnPerformancePresetState, VnPresetSelectionOut, VnPresetSelectionRequest, VnSystemMemoryV2,
    VnSystemMonitorStateV2, from_core_preset_state, from_core_snapshot, read_utf8_slice,
    to_core_deterministic_sample, to_core_preset_state, to_core_sample_input, write_owned_bytes,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m03::{
    PerfMonitorHost, find_best_gpu_adapter, recommend_hardware_tier, sysmon_read_memory,
    sysmon_sample_cpu, sysmon_sample_network,
};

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

/// Evaluates anomalies over caller-supplied deterministic OS/render inputs (`vn_perf_monitor_sample_snapshot_with_inputs`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req` and `out_snap` pointers inside ffi_guard"
)]
pub extern "system" fn vn_perf_monitor_sample_snapshot_with_inputs(
    perf: i64,
    req: *const VnPerfSampleInputsPod,
    out_snap: *mut VnPerfSnapshotPod,
) -> i32 {
    ffi_guard(|| {
        if req.is_null() || out_snap.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let host = PERF_MONITORS.acquire(perf).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `req` is verified non-null `VnPerfSampleInputsPod`.
        let pod_in = unsafe { ptr::read(req) };
        let (core_in, base_snap, ts) = to_core_deterministic_sample(&pod_in);
        let snap = host.sample_snapshot_with_inputs(&core_in, base_snap, ts);
        let pod_out = from_core_snapshot(&snap);
        // SAFETY: `out_snap` is verified non-null writable `VnPerfSnapshotPod`.
        unsafe {
            ptr::write(out_snap, pod_out);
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

/// Unconditionally appends a log entry to diagnostic (`0`) or service (`1`) logs (`vn_perf_monitor_push_direct_log`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req` and embedded UTF-8 slice pointers inside ffi_guard"
)]
pub extern "system" fn vn_perf_monitor_push_direct_log(
    perf: i64,
    log_kind: u32,
    req: *const VnPerfLogPushRequest,
) -> i32 {
    ffi_guard(|| {
        if log_kind > 1 || req.is_null() {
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
        host.push_direct_log(
            log_kind == 1,
            RuntimeLogInput {
                severity,
                category: cat,
                message: msg,
            },
        );
        Ok(())
    })
}

/// Reads cached `(process_gpu, global_gpu)` percentages lock-free without running `SampleSnapshot` (`vn_perf_monitor_get_gpu_usage`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `out_process_percent` and `out_global_percent` inside ffi_guard"
)]
pub extern "system" fn vn_perf_monitor_get_gpu_usage(
    perf: i64,
    out_process_percent: *mut f64,
    out_global_percent: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if out_process_percent.is_null() || out_global_percent.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let host = PERF_MONITORS.acquire(perf).ok_or(VnStatus::InvalidArg)?;
        let (proc_gpu, global_gpu) = host.gpu_usage();
        // SAFETY: Output pointers verified non-null.
        unsafe {
            ptr::write(out_process_percent, proc_gpu);
            ptr::write(out_global_percent, global_gpu);
        }
        Ok(())
    })
}

/// Queries the highest-scoring DXGI hardware GPU adapter as UTF-8 `VnOwnedBytes` (`vn_gpu_monitor_find_best_adapter_utf8`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `out_name_utf8` and `out_dedicated_vram` inside ffi_guard"
)]
pub extern "system" fn vn_gpu_monitor_find_best_adapter_utf8(
    out_name_utf8: *mut VnOwnedBytes,
    out_dedicated_vram: *mut u64,
) -> i32 {
    ffi_guard(|| {
        if out_name_utf8.is_null() || out_dedicated_vram.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let (name, vram) = find_best_gpu_adapter().map_err(|_| VnStatus::Fail)?;
        // SAFETY: Output pointers verified non-null.
        unsafe {
            ptr::write(out_dedicated_vram, vram);
            write_owned_bytes(out_name_utf8, name.into_bytes())?;
        }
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

fn sysmon_from_pod(p: VnSystemMonitorStateV2) -> SystemMonitorState {
    SystemMonitorState {
        last_idle: p.last_idle,
        last_kernel: p.last_kernel,
        last_user: p.last_user,
        last_cpu_qpc: p.last_cpu_qpc,
        smoothed_cpu: p.smoothed_cpu,
        has_cpu_measurement: p.has_cpu_measurement != 0,
        last_recv_bytes: p.last_recv_bytes,
        last_sent_bytes: p.last_sent_bytes,
        last_net_qpc: p.last_net_qpc,
        down_bytes_per_sec: p.down_bytes_per_sec,
        up_bytes_per_sec: p.up_bytes_per_sec,
    }
}

fn sysmon_to_pod(s: SystemMonitorState) -> VnSystemMonitorStateV2 {
    VnSystemMonitorStateV2 {
        last_idle: s.last_idle,
        last_kernel: s.last_kernel,
        last_user: s.last_user,
        last_cpu_qpc: s.last_cpu_qpc,
        smoothed_cpu: s.smoothed_cpu,
        last_recv_bytes: s.last_recv_bytes,
        last_sent_bytes: s.last_sent_bytes,
        last_net_qpc: s.last_net_qpc,
        down_bytes_per_sec: s.down_bytes_per_sec,
        up_bytes_per_sec: s.up_bytes_per_sec,
        has_cpu_measurement: u8::from(s.has_cpu_measurement),
        reserved: [0; 7],
    }
}

/// Resets system monitor sampling state (`vn_sysmon_reset_v2`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates pointer nullness and alignment inside ffi_guard"
)]
pub extern "system" fn vn_sysmon_reset_v2(state: *mut VnSystemMonitorStateV2) -> i32 {
    ffi_guard(|| {
        if state.is_null() || !state.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `state` verified non-null and 8-byte aligned.
        unsafe { ptr::write(state, VnSystemMonitorStateV2::default()) };
        Ok(())
    })
}

/// Samples OS CPU usage into `state` and writes smoothed percentage (`vn_sysmon_sample_cpu_v2`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates pointer nullness and alignment inside ffi_guard"
)]
pub extern "system" fn vn_sysmon_sample_cpu_v2(
    state: *mut VnSystemMonitorStateV2,
    out_cpu_percent: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if state.is_null()
            || !state.is_aligned()
            || out_cpu_percent.is_null()
            || !out_cpu_percent.is_aligned()
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Both pointers verified non-null and aligned.
        let mut core = sysmon_from_pod(unsafe { ptr::read(state) });
        let pct = sysmon_sample_cpu(&mut core);
        // SAFETY: Both pointers verified non-null and aligned.
        unsafe {
            ptr::write(state, sysmon_to_pod(core));
            ptr::write(out_cpu_percent, pct);
        }
        Ok(())
    })
}

/// Samples OS network throughput into `state` and writes down/up rates (`vn_sysmon_sample_network_v2`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates pointer nullness, alignment, and disjointness inside ffi_guard"
)]
pub extern "system" fn vn_sysmon_sample_network_v2(
    state: *mut VnSystemMonitorStateV2,
    out_down_bytes_per_sec: *mut f64,
    out_up_bytes_per_sec: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if state.is_null()
            || !state.is_aligned()
            || out_down_bytes_per_sec.is_null()
            || !out_down_bytes_per_sec.is_aligned()
            || out_up_bytes_per_sec.is_null()
            || !out_up_bytes_per_sec.is_aligned()
            || ptr::eq(out_down_bytes_per_sec, out_up_bytes_per_sec)
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: All three pointers verified non-null and aligned.
        let mut core = sysmon_from_pod(unsafe { ptr::read(state) });
        let res = sysmon_sample_network(&mut core);
        // SAFETY: All three pointers verified non-null and aligned.
        unsafe {
            ptr::write(state, sysmon_to_pod(core));
            ptr::write(out_down_bytes_per_sec, core.down_bytes_per_sec);
            ptr::write(out_up_bytes_per_sec, core.up_bytes_per_sec);
        }
        res.map(|_| ()).map_err(|e| VnStatus::from(&e))
    })
}

/// Reads OS physical and optional installed RAM counters (`vn_sysmon_read_memory_v2`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates pointer nullness and alignment inside ffi_guard"
)]
pub extern "system" fn vn_sysmon_read_memory_v2(
    include_installed: u8,
    out_memory: *mut VnSystemMemoryV2,
) -> i32 {
    ffi_guard(|| {
        if out_memory.is_null() || !out_memory.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_memory` verified non-null and aligned.
        unsafe { ptr::write(out_memory, VnSystemMemoryV2::default()) };
        let mem = sysmon_read_memory(include_installed != 0).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_memory` verified non-null and aligned.
        unsafe {
            ptr::write(
                out_memory,
                VnSystemMemoryV2 {
                    total_physical: mem.total_physical,
                    available_physical: mem.available_physical,
                    installed_physical: mem.installed_physical,
                    memory_load_percent: mem.memory_load_percent,
                    pad0: 0,
                },
            );
        }
        Ok(())
    })
}
