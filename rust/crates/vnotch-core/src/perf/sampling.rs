//! Pure EMA resource sampling math and POD telemetry structures (`PerfMonitor`).

use super::monitor::PerfHealthLevel;

/// Caller-supplied WPF/CLR telemetry passed into each `sample_snapshot` tick.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PerfSampleInput {
    /// Current WPF render FPS.
    pub fps: f64,
    /// Current frame render duration in ms.
    pub frame_time_ms: f64,
    /// Measured UI dispatcher ping latency in ms.
    pub dispatcher_latency_ms: f64,
    /// Network download rate in bytes/sec.
    pub net_down_bytes_per_sec: f64,
    /// Network upload rate in bytes/sec.
    pub net_up_bytes_per_sec: f64,
    /// Current CLR managed heap bytes (`GC.GetTotalMemory(false)`).
    pub managed_heap_bytes: i64,
    /// Monotonic CLR allocated bytes (`GC.GetTotalAllocatedBytes()`).
    pub total_allocated_bytes: i64,
    /// Display refresh rate in Hz.
    pub hz: i32,
    /// GC Gen0 collection count.
    pub gc_gen0: i32,
    /// GC Gen1 collection count.
    pub gc_gen1: i32,
    /// GC Gen2 collection count.
    pub gc_gen2: i32,
}

/// Complete performance diagnostic snapshot returned by `PerfMonitor`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PerfSnapshot {
    /// Current render FPS.
    pub fps: f64,
    /// Display refresh rate in Hz.
    pub refresh_rate_hz: i32,
    /// Frame render time in ms.
    pub frame_time_ms: f64,
    /// Dispatcher ping latency in ms.
    pub dispatcher_latency_ms: f64,
    /// Dedicated GPU VRAM in bytes.
    pub dedicated_vram_bytes: u64,
    /// Process CPU utilization percent `[0.0, 100.0]`.
    pub process_cpu_percent: f64,
    /// Process OS thread count.
    pub process_thread_count: i32,
    /// Process OS handle count.
    pub process_handle_count: i32,
    /// Process working set bytes.
    pub process_working_set_bytes: u64,
    /// Process private commit bytes.
    pub process_private_bytes: u64,
    /// CLR managed heap bytes.
    pub managed_heap_bytes: i64,
    /// Smoothed managed allocation rate in bytes/sec.
    pub alloc_bytes_per_sec: f64,
    /// GC Gen0 count.
    pub gc_gen0_count: i32,
    /// GC Gen1 count.
    pub gc_gen1_count: i32,
    /// GC Gen2 count.
    pub gc_gen2_count: i32,
    /// Process GPU utilization percent `[0.0, 100.0]`.
    pub process_gpu_percent: f64,
    /// Global system CPU utilization percent `[0.0, 100.0]`.
    pub global_cpu_percent: f64,
    /// Global RAM used bytes.
    pub global_ram_used_bytes: u64,
    /// Global RAM total bytes.
    pub global_ram_total_bytes: u64,
    /// Global RAM available bytes.
    pub global_ram_avail_bytes: u64,
    /// Global RAM load percent `[0.0, 100.0]`.
    pub global_ram_percent: f64,
    /// Global system GPU utilization percent `[0.0, 100.0]`.
    pub global_gpu_percent: f64,
    /// Network download rate in bytes/sec.
    pub net_down_bytes_per_sec: f64,
    /// Network upload rate in bytes/sec.
    pub net_up_bytes_per_sec: f64,
    /// Private commit memory surge rate in MiB/sec (`BOTTLENECK-RAM`).
    pub memory_surge_mb_per_sec: f64,
    /// Overall health classification.
    pub health_level: PerfHealthLevel,
}

/// Inputs for [`compute_process_cpu`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProcessCpuSample {
    /// Current total kernel+user process time in 100ns units.
    pub proc_total_time: u64,
    /// Previous total process time in 100ns units.
    pub last_proc_time: u64,
    /// Current stopwatch tick count.
    pub now_ticks: i64,
    /// Previous stopwatch tick count.
    pub last_proc_ticks: i64,
    /// Stopwatch frequency in ticks/sec.
    pub stopwatch_freq: i64,
    /// Active logical CPU core count.
    pub processor_count: i32,
    /// Previous EMA-smoothed CPU percentage.
    pub smoothed_proc_cpu: f64,
}

/// Inputs for [`compute_global_cpu`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlobalCpuSample {
    /// Current system idle time in 100ns units.
    pub idle: u64,
    /// Previous system idle time in 100ns units.
    pub last_sys_idle: u64,
    /// Current system kernel time in 100ns units.
    pub kernel: u64,
    /// Previous system kernel time in 100ns units.
    pub last_sys_kernel: u64,
    /// Current system user time in 100ns units.
    pub user: u64,
    /// Previous system user time in 100ns units.
    pub last_sys_user: u64,
    /// Whether a prior baseline sample exists.
    pub has_global_cpu_measurement: bool,
    /// Previous EMA-smoothed global CPU percentage.
    pub smoothed_global_cpu: f64,
}

/// Inputs for [`compute_smoothed_alloc_rate`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AllocRateSample {
    /// Current monotonic CLR allocated bytes.
    pub current_total_alloc: i64,
    /// Previous monotonic CLR allocated bytes.
    pub last_allocated_bytes: i64,
    /// Current stopwatch tick count.
    pub now_ticks: i64,
    /// Previous allocation sample stopwatch tick count.
    pub last_alloc_sample_ticks: i64,
    /// Stopwatch frequency in ticks/sec.
    pub stopwatch_freq: i64,
    /// Previous EMA-smoothed allocation rate in bytes/sec.
    pub smoothed_alloc_bytes_per_sec: f64,
}

/// Computes EMA-smoothed process CPU percentage `[0.0, 100.0]`.
#[must_use]
pub fn compute_process_cpu(s: &ProcessCpuSample) -> f64 {
    if s.last_proc_ticks <= 0 || s.stopwatch_freq <= 0 || s.processor_count <= 0 {
        return s.smoothed_proc_cpu;
    }
    let delta_proc = s.proc_total_time.saturating_sub(s.last_proc_time);
    #[allow(
        clippy::cast_precision_loss,
        reason = "Stopwatch tick deltas fit well within f64 mantissa"
    )]
    let delta_wall_sec = (s.now_ticks - s.last_proc_ticks) as f64 / s.stopwatch_freq as f64;
    if delta_wall_sec <= 0.005 {
        return s.smoothed_proc_cpu;
    }
    #[allow(
        clippy::cast_precision_loss,
        reason = "100ns process time delta converted to seconds"
    )]
    let proc_sec = delta_proc as f64 / 10_000_000.0;
    let raw_proc_cpu =
        ((proc_sec / (delta_wall_sec * f64::from(s.processor_count))) * 100.0).clamp(0.0, 100.0);
    if s.last_proc_time == 0 {
        raw_proc_cpu
    } else {
        s.smoothed_proc_cpu * 0.88 + raw_proc_cpu * 0.12
    }
}

/// Computes EMA-smoothed system-wide CPU percentage and updated measurement flag.
#[must_use]
pub fn compute_global_cpu(s: &GlobalCpuSample) -> (f64, bool) {
    if s.last_sys_idle == 0 {
        return (s.smoothed_global_cpu, s.has_global_cpu_measurement);
    }
    let delta_idle = s.idle.saturating_sub(s.last_sys_idle);
    let delta_total = s
        .kernel
        .saturating_sub(s.last_sys_kernel)
        .saturating_add(s.user.saturating_sub(s.last_sys_user));
    if delta_total == 0 {
        return (s.smoothed_global_cpu, s.has_global_cpu_measurement);
    }
    #[allow(
        clippy::cast_precision_loss,
        reason = "CPU tick deltas fit comfortably in f64"
    )]
    let busy = delta_total.saturating_sub(delta_idle) as f64;
    #[allow(
        clippy::cast_precision_loss,
        reason = "CPU tick deltas fit comfortably in f64"
    )]
    let raw_global_cpu = ((busy / delta_total as f64) * 100.0).clamp(0.0, 100.0);
    let next = if s.has_global_cpu_measurement {
        s.smoothed_global_cpu * 0.88 + raw_global_cpu * 0.12
    } else {
        raw_global_cpu
    };
    (next, true)
}

/// Computes EMA-smoothed allocation rate (bytes/sec) when elapsed time `>= 0.2s`.
#[must_use]
pub fn compute_smoothed_alloc_rate(s: &AllocRateSample) -> (f64, bool) {
    if s.stopwatch_freq <= 0 {
        return (s.smoothed_alloc_bytes_per_sec, false);
    }
    #[allow(
        clippy::cast_precision_loss,
        reason = "Stopwatch tick delta converted to seconds"
    )]
    let alloc_delta_sec =
        (s.now_ticks - s.last_alloc_sample_ticks) as f64 / s.stopwatch_freq as f64;
    if alloc_delta_sec < 0.2 {
        return (s.smoothed_alloc_bytes_per_sec, false);
    }
    let alloc_delta_bytes = s.current_total_alloc.saturating_sub(s.last_allocated_bytes);
    #[allow(
        clippy::cast_precision_loss,
        reason = "Allocation byte delta converted to rate"
    )]
    let rate = if alloc_delta_bytes > 0 {
        alloc_delta_bytes as f64 / alloc_delta_sec
    } else {
        0.0
    };
    (s.smoothed_alloc_bytes_per_sec * 0.7 + rate * 0.3, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_math_matches_baseline_cases() {
        let p1 = compute_process_cpu(&ProcessCpuSample {
            proc_total_time: 10_000_000,
            last_proc_time: 0,
            now_ticks: 10_000,
            last_proc_ticks: 0,
            stopwatch_freq: 10_000,
            processor_count: 4,
            smoothed_proc_cpu: 12.5,
        });
        assert!((p1 - 12.5).abs() < f64::EPSILON);

        let p2 = compute_process_cpu(&ProcessCpuSample {
            proc_total_time: 10_000_000,
            last_proc_time: 0,
            now_ticks: 20_000,
            last_proc_ticks: 10_000,
            stopwatch_freq: 10_000,
            processor_count: 2,
            smoothed_proc_cpu: 0.0,
        });
        assert!((p2 - 50.0).abs() < 1e-4);

        let (global_cpu, has_meas) = compute_global_cpu(&GlobalCpuSample {
            idle: 200,
            last_sys_idle: 100,
            kernel: 200,
            last_sys_kernel: 100,
            user: 300,
            last_sys_user: 100,
            has_global_cpu_measurement: true,
            smoothed_global_cpu: 50.0,
        });
        assert!(has_meas);
        assert!((global_cpu - 52.0).abs() < 1e-3);
    }

    #[test]
    fn alloc_rate_math_matches_baseline_cases() {
        let (rate, updated) = compute_smoothed_alloc_rate(&AllocRateSample {
            current_total_alloc: 2000,
            last_allocated_bytes: 1000,
            now_ticks: 1100,
            last_alloc_sample_ticks: 1000,
            stopwatch_freq: 1000,
            smoothed_alloc_bytes_per_sec: 123.0,
        });
        assert!(!updated);
        assert!((rate - 123.0).abs() < f64::EPSILON);

        let (rate2, updated2) = compute_smoothed_alloc_rate(&AllocRateSample {
            current_total_alloc: 3000,
            last_allocated_bytes: 1000,
            now_ticks: 2000,
            last_alloc_sample_ticks: 1000,
            stopwatch_freq: 1000,
            smoothed_alloc_bytes_per_sec: 1000.0,
        });
        assert!(updated2);
        assert!((rate2 - 1300.0).abs() < 1e-4);
    }
}
