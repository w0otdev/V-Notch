//! Legacy ABI 2.1 performance preset, sampling math, DXGI/PDH, and log-rate shims.

use std::ptr;

use vnotch_core::perf::{
    PerfPresetState, SelectionMatchFlags, apply_preset, compute_global_cpu, compute_process_cpu,
    compute_smoothed_alloc_rate, decide_selection, match_preset,
};

use super::write_utf16_out;
use crate::abi::{VnStatus, ffi_guard};
use crate::sys::m03::{
    VnSystemMetricsSnapshot, VnSystemMetricsState, find_best_gpu_adapter, legacy_pdh_reset,
    legacy_pdh_sample, sample_global_memory, sample_system_metrics,
    sample_thread_and_handle_counts,
};

/// Frozen 25-byte packed preset state matching ABI 2.1 `VNotch.Services.VnPerformancePresetState`.
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnPerformancePresetStateLegacy {
    /// Auto-match animation FPS to monitor Hz (`0`/`1`).
    pub auto_animation_fps: u8,
    /// Target animation FPS.
    pub animation_fps: i32,
    /// Enable blur effects (`0`/`1`).
    pub enable_blur_effects: u8,
    /// Enable portrait subject blur (`0`/`1`).
    pub enable_subject_blur: u8,
    /// Enable Smart Crop (`0`/`1`).
    pub enable_smart_crop: u8,
    /// Show media art background (`0`/`1`).
    pub show_media_art_background: u8,
    /// Enable drop shadow (`0`/`1`).
    pub enable_shadow: u8,
    /// Whether notch style is liquid-glass (`0`/`1`).
    pub is_liquid_glass: u8,
    /// Use GPU refraction (`0`/`1`).
    pub use_gpu_refraction: u8,
    /// Use ultimate GPU pacing (`0`/`1`).
    pub use_ultimate_gpu: u8,
    /// Liquid Glass target FPS.
    pub glass_target_fps: i32,
    /// GPU preference (`0..=2`).
    pub gpu_preference: i32,
    /// Process priority (`0` = Normal, `1` = High).
    pub process_priority: i32,
}

const _: () = assert!(size_of::<VnPerformancePresetStateLegacy>() == 25);

const fn legacy_to_core(s: VnPerformancePresetStateLegacy) -> PerfPresetState {
    PerfPresetState {
        auto_animation_fps: s.auto_animation_fps != 0,
        animation_fps: s.animation_fps,
        enable_blur_effects: s.enable_blur_effects != 0,
        enable_subject_blur: s.enable_subject_blur != 0,
        enable_smart_crop: s.enable_smart_crop != 0,
        show_media_art_background: s.show_media_art_background != 0,
        enable_shadow: s.enable_shadow != 0,
        is_liquid_glass: s.is_liquid_glass != 0,
        use_gpu_refraction: s.use_gpu_refraction != 0,
        use_ultimate_gpu: s.use_ultimate_gpu != 0,
        glass_target_fps: s.glass_target_fps,
        gpu_preference: s.gpu_preference,
        process_priority: s.process_priority,
    }
}

const fn core_to_legacy(s: PerfPresetState) -> VnPerformancePresetStateLegacy {
    VnPerformancePresetStateLegacy {
        auto_animation_fps: s.auto_animation_fps as u8,
        animation_fps: s.animation_fps,
        enable_blur_effects: s.enable_blur_effects as u8,
        enable_subject_blur: s.enable_subject_blur as u8,
        enable_smart_crop: s.enable_smart_crop as u8,
        show_media_art_background: s.show_media_art_background as u8,
        enable_shadow: s.enable_shadow as u8,
        is_liquid_glass: s.is_liquid_glass as u8,
        use_gpu_refraction: s.use_gpu_refraction as u8,
        use_ultimate_gpu: s.use_ultimate_gpu as u8,
        glass_target_fps: s.glass_target_fps,
        gpu_preference: s.gpu_preference,
        process_priority: s.process_priority,
    }
}

/// Legacy ABI 2.1 preset application (`vn_perf_preset_apply`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates pointers inside ffi_guard"
)]
pub extern "system" fn vn_perf_preset_apply(
    preset_id: i32,
    current_state: *const VnPerformancePresetStateLegacy,
    out_state: *mut VnPerformancePresetStateLegacy,
) -> i32 {
    ffi_guard(|| {
        if current_state.is_null() || out_state.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `current_state` is non-null packed legacy struct.
        let cur = unsafe { ptr::read_unaligned(current_state) };
        let next =
            apply_preset(preset_id, legacy_to_core(cur)).map_err(|_| VnStatus::InvalidArg)?;
        // SAFETY: `out_state` verified non-null.
        unsafe { ptr::write_unaligned(out_state, core_to_legacy(next)) };
        Ok(())
    })
}

/// Legacy ABI 2.1 preset matcher (`vn_perf_preset_match`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates pointers inside ffi_guard"
)]
pub extern "system" fn vn_perf_preset_match(
    state: *const VnPerformancePresetStateLegacy,
    out_preset_id: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if state.is_null() || out_preset_id.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `state` verified non-null packed struct.
        let cur = unsafe { ptr::read_unaligned(state) };
        let id = match_preset(legacy_to_core(cur));
        // SAFETY: `out_preset_id` verified non-null.
        unsafe { ptr::write(out_preset_id, id) };
        Ok(())
    })
}

/// Legacy ABI 2.1 preset selection resolver (`vn_perf_preset_decide_selection`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 7 arguments"
)]
pub extern "system" fn vn_perf_preset_decide_selection(
    current_state: *const VnPerformancePresetStateLegacy,
    has_backup: u8,
    matches_backup_full: u8,
    matches_last_preset_full: u8,
    preferred_selection: i32,
    out_active_item: *mut i32,
    out_should_backup_on_preset_select: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if current_state.is_null()
            || out_active_item.is_null()
            || out_should_backup_on_preset_select.is_null()
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `current_state` verified non-null packed struct.
        let cur = unsafe { ptr::read_unaligned(current_state) };
        let decision = decide_selection(
            legacy_to_core(cur),
            SelectionMatchFlags {
                has_backup: has_backup != 0,
                matches_backup_full: matches_backup_full != 0,
                matches_last_preset_full: matches_last_preset_full != 0,
            },
            preferred_selection,
        );
        // SAFETY: Output pointers verified non-null.
        unsafe {
            ptr::write(out_active_item, decision.active_item);
            ptr::write(
                out_should_backup_on_preset_select,
                u8::from(decision.should_backup_on_preset_select),
            );
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 process CPU EMA math (`vn_perf_diag_compute_process_cpu`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 8 arguments"
)]
pub extern "system" fn vn_perf_diag_compute_process_cpu(
    proc_total_time: u64,
    last_proc_time: u64,
    now_ticks: i64,
    last_proc_ticks: i64,
    stopwatch_freq: i64,
    processor_count: i32,
    smoothed_proc_cpu: f64,
    out_smoothed_proc_cpu: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if out_smoothed_proc_cpu.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let smoothed = compute_process_cpu(
            &ProcessCpuInputCompat {
                proc_total_time,
                last_proc_time,
                now_ticks,
                last_proc_ticks,
                stopwatch_freq,
                processor_count,
                smoothed_proc_cpu,
            }
            .into(),
        );
        // SAFETY: `out_smoothed_proc_cpu` verified non-null.
        unsafe { ptr::write(out_smoothed_proc_cpu, smoothed) };
        Ok(())
    })
}

struct ProcessCpuInputCompat {
    proc_total_time: u64,
    last_proc_time: u64,
    now_ticks: i64,
    last_proc_ticks: i64,
    stopwatch_freq: i64,
    processor_count: i32,
    smoothed_proc_cpu: f64,
}

impl From<ProcessCpuInputCompat> for vnotch_core::perf::ProcessCpuSample {
    fn from(v: ProcessCpuInputCompat) -> Self {
        Self {
            proc_total_time: v.proc_total_time,
            last_proc_time: v.last_proc_time,
            now_ticks: v.now_ticks,
            last_proc_ticks: v.last_proc_ticks,
            stopwatch_freq: v.stopwatch_freq,
            processor_count: v.processor_count,
            smoothed_proc_cpu: v.smoothed_proc_cpu,
        }
    }
}

/// Legacy ABI 2.1 global CPU EMA math (`vn_perf_diag_compute_global_cpu`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 10 arguments"
)]
pub extern "system" fn vn_perf_diag_compute_global_cpu(
    idle: u64,
    last_sys_idle: u64,
    kernel: u64,
    last_sys_kernel: u64,
    user: u64,
    last_sys_user: u64,
    has_global_cpu_measurement: u8,
    smoothed_global_cpu: f64,
    out_smoothed_global_cpu: *mut f64,
    out_has_global_cpu_measurement: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_smoothed_global_cpu.is_null() || out_has_global_cpu_measurement.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let (smoothed, has_meas) = compute_global_cpu(&vnotch_core::perf::GlobalCpuSample {
            idle,
            last_sys_idle,
            kernel,
            last_sys_kernel,
            user,
            last_sys_user,
            has_global_cpu_measurement: has_global_cpu_measurement != 0,
            smoothed_global_cpu,
        });
        // SAFETY: Output pointers verified non-null.
        unsafe {
            ptr::write(out_smoothed_global_cpu, smoothed);
            ptr::write(out_has_global_cpu_measurement, u8::from(has_meas));
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 GC allocation rate EMA math (`vn_perf_diag_compute_smoothed_alloc_rate`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 8 arguments"
)]
pub extern "system" fn vn_perf_diag_compute_smoothed_alloc_rate(
    current_total_alloc: i64,
    last_allocated_bytes: i64,
    now_ticks: i64,
    last_alloc_sample_ticks: i64,
    stopwatch_freq: i64,
    smoothed_alloc_bytes_per_sec: f64,
    out_smoothed_alloc_bytes_per_sec: *mut f64,
    out_updated: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_smoothed_alloc_bytes_per_sec.is_null() || out_updated.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let (rate, updated) = compute_smoothed_alloc_rate(&vnotch_core::perf::AllocRateSample {
            current_total_alloc,
            last_allocated_bytes,
            now_ticks,
            last_alloc_sample_ticks,
            stopwatch_freq,
            smoothed_alloc_bytes_per_sec,
        });
        // SAFETY: Output pointers verified non-null.
        unsafe {
            ptr::write(out_smoothed_alloc_bytes_per_sec, rate);
            ptr::write(out_updated, u8::from(updated));
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 thread & handle count sampler (`vn_perf_diag_sample_thread_and_handle_counts`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 6 arguments"
)]
pub extern "system" fn vn_perf_diag_sample_thread_and_handle_counts(
    now_ticks: i64,
    io_last_thread_ticks: *mut i64,
    io_cached_thread_count: *mut i32,
    stopwatch_freq: i64,
    out_thread_count: *mut i32,
    out_handle_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if io_last_thread_ticks.is_null()
            || io_cached_thread_count.is_null()
            || out_thread_count.is_null()
            || out_handle_count.is_null()
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: All pointers verified non-null.
        let (mut last_ticks, mut cached) = unsafe {
            (
                ptr::read(io_last_thread_ticks),
                ptr::read(io_cached_thread_count),
            )
        };
        let (threads, handles) = sample_thread_and_handle_counts(
            now_ticks,
            &mut last_ticks,
            &mut cached,
            stopwatch_freq,
        )
        .map_err(|_| VnStatus::InvalidArg)?;
        // SAFETY: Output pointers verified non-null.
        unsafe {
            ptr::write(io_last_thread_ticks, last_ticks);
            ptr::write(io_cached_thread_count, cached);
            ptr::write(out_thread_count, threads);
            ptr::write(out_handle_count, handles);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 global memory sampler (`vn_perf_diag_sample_global_memory`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates pointers inside ffi_guard"
)]
pub extern "system" fn vn_perf_diag_sample_global_memory(
    out_ram_used: *mut u64,
    out_ram_total: *mut u64,
    out_ram_avail: *mut u64,
    out_ram_percent: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if out_ram_used.is_null()
            || out_ram_total.is_null()
            || out_ram_avail.is_null()
            || out_ram_percent.is_null()
        {
            return Err(VnStatus::InvalidArg);
        }
        let (used, total, avail, percent) = sample_global_memory().map_err(|_| VnStatus::Fail)?;
        // SAFETY: Output pointers verified non-null.
        unsafe {
            ptr::write(out_ram_used, used);
            ptr::write(out_ram_total, total);
            ptr::write(out_ram_avail, avail);
            ptr::write(out_ram_percent, percent);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 system CPU/memory metrics sampler (`vn_system_metrics_sample`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates pointers inside ffi_guard"
)]
pub extern "system" fn vn_system_metrics_sample(
    state: *mut VnSystemMetricsState,
    output: *mut VnSystemMetricsSnapshot,
) -> i32 {
    ffi_guard(|| {
        if state.is_null() || output.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `state` verified non-null packed struct.
        let mut st = unsafe { ptr::read_unaligned(state) };
        let snap = sample_system_metrics(&mut st);
        // SAFETY: `state` and `output` verified non-null.
        unsafe {
            ptr::write_unaligned(state, st);
            ptr::write_unaligned(output, snap);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 PDH GPU sampler (`vn_gpu_monitor_sample`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates `output` inside ffi_guard"
)]
pub extern "system" fn vn_gpu_monitor_sample(output: *mut VnSystemMetricsSnapshot) -> i32 {
    ffi_guard(|| {
        if output.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let (proc_gpu, global_gpu) = legacy_pdh_sample();
        // SAFETY: `output` verified non-null packed struct.
        let mut snap = unsafe { ptr::read_unaligned(output) };
        snap.process_gpu = proc_gpu;
        snap.global_gpu = global_gpu;
        // SAFETY: `output` verified non-null.
        unsafe { ptr::write_unaligned(output, snap) };
        Ok(())
    })
}

/// Legacy ABI 2.1 PDH GPU query reset (`vn_gpu_monitor_reset`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_gpu_monitor_reset() -> i32 {
    ffi_guard(|| {
        legacy_pdh_reset();
        Ok(())
    })
}

/// Legacy ABI 2.1 DXGI best adapter probe (`vn_gpu_monitor_find_best_adapter`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates pointers inside ffi_guard"
)]
pub extern "system" fn vn_gpu_monitor_find_best_adapter(
    out_name: *mut u16,
    out_name_cap: i32,
    out_name_len: *mut i32,
    out_dedicated_vram: *mut u64,
) -> i32 {
    ffi_guard(|| {
        if out_name_len.is_null()
            || out_dedicated_vram.is_null()
            || out_name_cap < 0
            || (out_name_cap > 0 && out_name.is_null())
        {
            return Err(VnStatus::InvalidArg);
        }
        let (name, vram) = find_best_gpu_adapter().map_err(|_| VnStatus::Fail)?;
        // SAFETY: `out_dedicated_vram` verified non-null.
        unsafe { ptr::write(out_dedicated_vram, vram) };
        // SAFETY: `write_utf16_out` checks `out_name`/`out_name_cap`/`out_name_len`.
        unsafe { write_utf16_out(&name, out_name, out_name_cap, out_name_len) }
    })
}

/// Legacy ABI 2.1 32-per-second log rate limiter (`vn_diagnostic_log_try_capture`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates pointers inside ffi_guard"
)]
pub extern "system" fn vn_diagnostic_log_try_capture(
    state_window_and_count: *mut i64,
    tick_count_ms: i64,
    out_captured: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if state_window_and_count.is_null() || out_captured.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let window = (tick_count_ms / 1000) << 32;
        // SAFETY: `state_window_and_count` verified non-null.
        let prev = unsafe { ptr::read(state_window_and_count) };
        let count = if (prev & !0xFFFF_FFFF_i64) == window {
            u32::try_from(prev & 0xFFFF_FFFF).unwrap_or(0)
        } else {
            0
        };
        let captured = count < 32;
        if captured {
            let next = window | i64::from(count + 1);
            // SAFETY: `state_window_and_count` verified non-null.
            unsafe { ptr::write(state_window_and_count, next) };
        }
        // SAFETY: `out_captured` verified non-null.
        unsafe { ptr::write(out_captured, u8::from(captured)) };
        Ok(())
    })
}
