//! Pure safe system monitor smoothing, rate calculation, and memory normalization (`vn_sysmon_*`).

use crate::VnCoreError;

const MIN_CPU_SAMPLE_MS: f64 = 50.0;
const MIN_NET_SAMPLE_SECONDS: f64 = 0.1;
const CPU_SMOOTHING: f64 = 0.85;

/// Persistent CPU and network sampling state (`vn_sysmon_*`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SystemMonitorState {
    /// Previous idle 100ns counter.
    pub last_idle: u64,
    /// Previous kernel 100ns counter.
    pub last_kernel: u64,
    /// Previous user 100ns counter.
    pub last_user: u64,
    /// QPC ticks at last CPU sample.
    pub last_cpu_qpc: i64,
    /// Exponentially smoothed CPU utilization percent `[0.0, 100.0]`.
    pub smoothed_cpu: f64,
    /// Whether at least one non-zero CPU delta has been observed.
    pub has_cpu_measurement: bool,
    /// Previous sum of received octets across active physical interfaces.
    pub last_recv_bytes: u64,
    /// Previous sum of sent octets across active physical interfaces.
    pub last_sent_bytes: u64,
    /// QPC ticks at last network sample.
    pub last_net_qpc: i64,
    /// Most recent download rate in bytes/second.
    pub down_bytes_per_sec: f64,
    /// Most recent upload rate in bytes/second.
    pub up_bytes_per_sec: f64,
}

/// Aggregated counters across non-loopback, non-tunnel `IfOperStatusUp` interfaces.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NetworkInterfaceTotals {
    /// Total received octets.
    pub received: u64,
    /// Total transmitted octets.
    pub sent: u64,
    /// True if at least one qualifying interface is up.
    pub any_up: bool,
}

/// Normalized physical and installed RAM counters (`vn_sysmon_read_memory`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SystemMemoryInfo {
    /// Total OS-visible physical memory in bytes.
    pub total_physical: u64,
    /// Available physical memory in bytes.
    pub available_physical: u64,
    /// Physically installed RAM in bytes (`0` when not queried/unavailable).
    pub installed_physical: u64,
    /// OS memory load percentage `[0, 100]`.
    pub memory_load_percent: u32,
}

/// Advances CPU sampling state using `GetSystemTimes` counters and returns `[0.0, 100.0]`.
#[allow(
    clippy::cast_precision_loss,
    reason = "QPC deltas and CPU ticks fit cleanly within f64 signaling precision for rate ratios"
)]
#[must_use]
pub fn step_cpu_sample(
    state: &mut SystemMonitorState,
    now_qpc: i64,
    qpc_freq: i64,
    times: Option<(u64, u64, u64)>,
) -> f64 {
    let freq = qpc_freq.max(1) as f64;
    if state.last_cpu_qpc > 0 {
        let elapsed_ms = (now_qpc.saturating_sub(state.last_cpu_qpc) as f64) * 1000.0 / freq;
        if elapsed_ms < MIN_CPU_SAMPLE_MS {
            return state.smoothed_cpu.clamp(0.0, 100.0);
        }
    }

    let Some((idle, kernel, user)) = times else {
        return state.smoothed_cpu.clamp(0.0, 100.0);
    };

    if state.last_idle > 0 {
        let delta_idle = idle.saturating_sub(state.last_idle);
        let delta_kernel = kernel.saturating_sub(state.last_kernel);
        let delta_user = user.saturating_sub(state.last_user);
        let delta_total = delta_kernel.saturating_add(delta_user);
        if delta_total > 0 {
            let busy = delta_total.saturating_sub(delta_idle) as f64;
            let raw = (busy / (delta_total as f64) * 100.0).clamp(0.0, 100.0);
            state.smoothed_cpu = if state.has_cpu_measurement {
                state.smoothed_cpu * CPU_SMOOTHING + raw * (1.0 - CPU_SMOOTHING)
            } else {
                raw
            };
            state.has_cpu_measurement = true;
        }
    }

    state.last_idle = idle;
    state.last_kernel = kernel;
    state.last_user = user;
    state.last_cpu_qpc = now_qpc;
    state.smoothed_cpu.clamp(0.0, 100.0)
}

/// Advances network throughput state and returns `(down_bytes_per_sec, up_bytes_per_sec)`.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] when `totals` is `None` (interface table query failed).
#[allow(
    clippy::cast_precision_loss,
    reason = "QPC deltas and byte deltas convert to f64 throughput rates matching C++"
)]
pub fn step_network_sample(
    state: &mut SystemMonitorState,
    now_qpc: i64,
    qpc_freq: i64,
    totals: Option<NetworkInterfaceTotals>,
) -> Result<(f64, f64), VnCoreError> {
    let freq = qpc_freq.max(1) as f64;
    let last = state.last_net_qpc;
    let elapsed = if last > 0 {
        (now_qpc.saturating_sub(last) as f64) / freq
    } else {
        0.0
    };
    if last > 0 && elapsed <= MIN_NET_SAMPLE_SECONDS {
        return Ok((state.down_bytes_per_sec, state.up_bytes_per_sec));
    }

    let Some(t) = totals else {
        state.down_bytes_per_sec = 0.0;
        state.up_bytes_per_sec = 0.0;
        return Err(VnCoreError::Failure(
            "network interface table query failed".to_owned(),
        ));
    };

    if !t.any_up {
        state.down_bytes_per_sec = 0.0;
        state.up_bytes_per_sec = 0.0;
        state.last_recv_bytes = 0;
        state.last_sent_bytes = 0;
        state.last_net_qpc = now_qpc;
        return Ok((0.0, 0.0));
    }

    if last > 0 {
        let delta_recv = t.received.saturating_sub(state.last_recv_bytes);
        let delta_sent = t.sent.saturating_sub(state.last_sent_bytes);
        state.down_bytes_per_sec = (delta_recv as f64) / elapsed;
        state.up_bytes_per_sec = (delta_sent as f64) / elapsed;
    }

    state.last_recv_bytes = t.received;
    state.last_sent_bytes = t.sent;
    state.last_net_qpc = now_qpc;
    Ok((state.down_bytes_per_sec, state.up_bytes_per_sec))
}

/// Normalizes memory status counters (`vn_sysmon_read_memory`).
#[must_use]
pub const fn normalize_memory_info(
    total_physical: u64,
    available_physical: u64,
    memory_load: u32,
    installed_kb: Option<u64>,
) -> SystemMemoryInfo {
    let installed_physical = match installed_kb {
        Some(kb) if kb > 0 => kb.saturating_mul(1024),
        _ => 0,
    };
    SystemMemoryInfo {
        total_physical,
        available_physical,
        installed_physical,
        memory_load_percent: if memory_load > 100 { 100 } else { memory_load },
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn cpu_sampling_preserves_smoothing_and_throttling() {
        let mut st = SystemMonitorState::default();
        let freq = 10_000_000;

        let cpu0 = step_cpu_sample(&mut st, 10_000_000, freq, Some((100, 200, 300)));
        assert!((cpu0 - 0.0).abs() < f64::EPSILON);

        let cpu_throttled = step_cpu_sample(&mut st, 10_200_000, freq, Some((200, 400, 600)));
        assert!((cpu_throttled - 0.0).abs() < f64::EPSILON);

        let cpu1 = step_cpu_sample(&mut st, 11_000_000, freq, Some((300, 700, 800)));
        assert!((cpu1 - 80.0).abs() < 1e-12);
    }

    #[test]
    fn network_and_memory_sampling_normalize_counters() {
        let mut st = SystemMonitorState::default();
        let freq = 10_000_000;
        let n0 = step_network_sample(
            &mut st,
            10_000_000,
            freq,
            Some(NetworkInterfaceTotals {
                received: 1000,
                sent: 500,
                any_up: true,
            }),
        )
        .unwrap();
        assert_eq!(n0, (0.0, 0.0));

        let n1 = step_network_sample(
            &mut st,
            20_000_000,
            freq,
            Some(NetworkInterfaceTotals {
                received: 3500,
                sent: 1500,
                any_up: true,
            }),
        )
        .unwrap();
        assert!((n1.0 - 2500.0).abs() < 1e-9);
        assert!((n1.1 - 1000.0).abs() < 1e-9);

        let mem = normalize_memory_info(16_000, 8_000, 150, Some(32));
        assert_eq!(mem.memory_load_percent, 100);
        assert_eq!(mem.installed_physical, 32_768);
    }

    fn miri_safe_proptest_config() -> ProptestConfig {
        #[cfg(miri)]
        {
            ProptestConfig {
                cases: 8,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }
        #[cfg(not(miri))]
        {
            ProptestConfig::default()
        }
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn cpu_sample_is_always_clamped_to_0_100(
            idle0 in 1u64..10_000_000,
            kernel0 in 1u64..10_000_000,
            user0 in 1u64..10_000_000,
            d_idle in 0u64..1_000_000,
            d_kernel in 0u64..1_000_000,
            d_user in 0u64..1_000_000,
        ) {
            let mut st = SystemMonitorState::default();
            let _ = step_cpu_sample(&mut st, 1_000_000, 1_000_000, Some((idle0, kernel0, user0)));
            let pct = step_cpu_sample(
                &mut st,
                2_000_000,
                1_000_000,
                Some((idle0 + d_idle, kernel0 + d_kernel, user0 + d_user)),
            );
            prop_assert!(pct.is_finite() && (0.0..=100.0).contains(&pct));
        }
    }
}
