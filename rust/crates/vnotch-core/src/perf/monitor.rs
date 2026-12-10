//! Diagnostic ring buffers, rate-limited log capture, and debounced anomaly detection.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, Ordering};

use serde::{Deserialize, Serialize};

use super::sampling::{PerfSampleInput, PerfSnapshot};
use crate::error::VnCoreError;

/// Maximum entries retained in the diagnostic anomaly ring buffer.
pub const DIAG_LOG_CAPACITY: usize = 200;
/// Maximum entries retained in the service log ring buffer.
pub const SERVICE_LOG_CAPACITY: usize = 500;
/// Maximum service log entries captured per 1000 ms window.
pub const MAX_ENTRIES_PER_SECOND: u32 = 32;

/// Diagnostic health level matching `VNotch.Models.PerformanceHealthLevel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(i32)]
pub enum PerfHealthLevel {
    /// No active performance bottlenecks detected.
    #[default]
    Nominal = 0,
    /// Moderate frame drop, GC, CPU, or memory pressure detected.
    Warning = 1,
    /// Severe UI lag, CPU saturation, or critical low RAM detected.
    Critical = 2,
}

/// Monotonic + UTC wall-clock timestamp pair passed to [`PerfMonitorCore`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PerfTimestamp {
    /// Monotonic elapsed milliseconds.
    pub mono_ms: u64,
    /// UTC timestamp in 100-ns .NET ticks.
    pub utc_ticks: i64,
}

/// One diagnostic or runtime service log entry serialized across Tier 2 `postcard` snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticLogEntry {
    /// UTC timestamp in 100-ns .NET ticks.
    pub timestamp_utc_ticks: i64,
    /// Entry severity (`0` = Nominal, `1` = Warning, `2` = Critical).
    pub severity: PerfHealthLevel,
    /// Short uppercase category tag.
    pub category: String,
    /// Human-readable diagnostic message.
    pub message: String,
}

/// Lock-free 32-entries-per-second rate limiter matching `DiagnosticLogCapturePolicy`.
#[derive(Debug)]
pub struct DiagnosticLogCapturePolicy {
    window_and_count: AtomicI64,
}

impl Default for DiagnosticLogCapturePolicy {
    fn default() -> Self {
        Self::new()
    }
}

impl DiagnosticLogCapturePolicy {
    /// Creates an initialized rate limiter (`state = -1`).
    #[must_use]
    pub const fn new() -> Self {
        Self {
            window_and_count: AtomicI64::new(-1),
        }
    }

    /// Attempts to reserve a log slot for `tick_count_ms`, returning `true` if allowed.
    pub fn try_capture(&self, tick_count_ms: i64) -> bool {
        let window = (tick_count_ms / 1000) << 32;
        for _ in 0..4 {
            let prev = self.window_and_count.load(Ordering::Acquire);
            let count = if (prev & !0xFFFF_FFFF_i64) == window {
                u32::try_from(prev & 0xFFFF_FFFF).unwrap_or(0)
            } else {
                0
            };
            if count >= MAX_ENTRIES_PER_SECOND {
                return false;
            }
            let next = window | i64::from(count + 1);
            if self
                .window_and_count
                .compare_exchange(prev, next, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                return true;
            }
        }
        false
    }
}

/// Pure input metrics passed into [`AnomalyDetector::evaluate`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AnomalyMetrics {
    /// Current render FPS.
    pub fps: f64,
    /// Display refresh rate in Hz.
    pub hz: i32,
    /// Frame render time in ms.
    pub frame_time_ms: f64,
    /// Dispatcher ping latency in ms.
    pub dispatcher_latency_ms: f64,
    /// Process CPU percentage `[0.0, 100.0]`.
    pub proc_cpu: f64,
    /// Global CPU percentage `[0.0, 100.0]`.
    pub global_cpu: f64,
    /// Process thread count.
    pub thread_count: i32,
    /// Process working set bytes.
    pub proc_working_set: u64,
    /// Process private commit bytes.
    pub proc_private_bytes: u64,
    /// Managed CLR heap bytes.
    pub managed_heap_bytes: i64,
    /// Cumulative GC Gen2 collection count.
    pub gen2: i32,
    /// Global physical RAM usage percentage `[0.0, 100.0]`.
    pub global_ram_percent: f64,
    /// Global available physical RAM in bytes.
    pub global_ram_avail: u64,
}

/// Emitted anomaly log alert returned from [`AnomalyDetector::evaluate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnomalyAlert {
    /// Alert severity.
    pub severity: PerfHealthLevel,
    /// Category (`BOTTLENECK-GC`, `BOTTLENECK-FPS`, etc.).
    pub category: &'static str,
    /// Formatted diagnostic message.
    pub message: String,
    /// Localization key (`debug.health.*`).
    pub summary_key: &'static str,
}

/// Debounced anomaly detector covering the 6 bottleneck rules from `PerformanceDiagnosticService`.
#[derive(Debug, Clone)]
pub struct AnomalyDetector {
    start_ms: u64,
    last_gen2: i32,
    last_private_bytes: u64,
    last_mem_sample_ms: Option<u64>,
    last_fps_drop_ms: Option<u64>,
    last_dispatcher_ms: Option<u64>,
    last_gc_gen2_ms: Option<u64>,
    last_mem_surge_ms: Option<u64>,
    last_proc_cpu_ms: Option<u64>,
    last_global_cpu_ms: Option<u64>,
    last_low_ram_ms: Option<u64>,
    last_health_alert_ms: Option<u64>,
    last_memory_surge_mb_per_sec: f64,
    current_health_level: PerfHealthLevel,
    current_summary_key: &'static str,
}

impl AnomalyDetector {
    /// Initializes detector state at `start_ms` and baseline `initial_gen2`.
    #[must_use]
    pub const fn new(start_ms: u64, initial_gen2: i32) -> Self {
        Self {
            start_ms,
            last_gen2: initial_gen2,
            last_private_bytes: 0,
            last_mem_sample_ms: None,
            last_fps_drop_ms: None,
            last_dispatcher_ms: None,
            last_gc_gen2_ms: None,
            last_mem_surge_ms: None,
            last_proc_cpu_ms: None,
            last_global_cpu_ms: None,
            last_low_ram_ms: None,
            last_health_alert_ms: None,
            last_memory_surge_mb_per_sec: 0.0,
            current_health_level: PerfHealthLevel::Nominal,
            current_summary_key: "debug.performanceNominal",
        }
    }

    /// Current health classification.
    #[must_use]
    pub const fn health_level(&self) -> PerfHealthLevel {
        self.current_health_level
    }

    /// Current health localization key.
    #[must_use]
    pub const fn summary_key(&self) -> &'static str {
        self.current_summary_key
    }

    /// Last detected memory surge rate in MiB/sec (`0.0` when nominal).
    #[must_use]
    pub const fn memory_surge_mb_per_sec(&self) -> f64 {
        self.last_memory_surge_mb_per_sec
    }

    /// Evaluates all 6 anomaly checks at `now_ms`, returning triggered alerts.
    pub fn evaluate(&mut self, m: &AnomalyMetrics, now_ms: u64) -> Vec<AnomalyAlert> {
        let mut alerts = Vec::new();
        self.check_gc_gen2(m, now_ms, &mut alerts);
        self.check_system_memory(m, now_ms, &mut alerts);
        self.check_memory_surge(m, now_ms, &mut alerts);
        self.check_cpu_bottlenecks(m, now_ms, &mut alerts);
        self.check_dispatcher_lag(m, now_ms, &mut alerts);
        self.check_frame_drops(m, now_ms, &mut alerts);

        if alerts.is_empty() {
            if self
                .last_health_alert_ms
                .is_none_or(|prev| now_ms.saturating_sub(prev) > 5000)
            {
                self.current_health_level = PerfHealthLevel::Nominal;
                self.current_summary_key = "debug.performanceNominal";
                self.last_memory_surge_mb_per_sec = 0.0;
            }
        } else {
            self.last_health_alert_ms = Some(now_ms);
        }
        alerts
    }

    fn process_age_sec(&self, now_ms: u64) -> f64 {
        #[allow(
            clippy::cast_precision_loss,
            reason = "Elapsed ms converted to seconds"
        )]
        let sec = now_ms.saturating_sub(self.start_ms) as f64 / 1000.0;
        sec
    }

    fn cooldown_elapsed(last: Option<u64>, now_ms: u64, cooldown_ms: u64) -> bool {
        last.is_none_or(|prev| now_ms.saturating_sub(prev) > cooldown_ms)
    }

    fn check_gc_gen2(&mut self, m: &AnomalyMetrics, now_ms: u64, alerts: &mut Vec<AnomalyAlert>) {
        if m.gen2 > self.last_gen2 && Self::cooldown_elapsed(self.last_gc_gen2_ms, now_ms, 3000) {
            self.last_gc_gen2_ms = Some(now_ms);
            #[allow(clippy::cast_precision_loss, reason = "Heap bytes converted to MiB")]
            let heap_mb = m.managed_heap_bytes as f64 / 1024.0 / 1024.0;
            if heap_mb >= 60.0 {
                self.current_health_level = PerfHealthLevel::Warning;
                self.current_summary_key = "debug.health.gc";
                alerts.push(AnomalyAlert {
                    severity: PerfHealthLevel::Warning,
                    category: "BOTTLENECK-GC",
                    message: format!(
                        "Full GC Gen 2 collection triggered ({heap_mb:.1} MB managed heap). The collection counter does not identify its trigger; inspect an allocation trace for the cause."
                    ),
                    summary_key: "debug.health.gc",
                });
            }
        }
        self.last_gen2 = m.gen2;
    }

    fn check_system_memory(
        &mut self,
        m: &AnomalyMetrics,
        now_ms: u64,
        alerts: &mut Vec<AnomalyAlert>,
    ) {
        #[allow(clippy::cast_precision_loss, reason = "RAM bytes converted to GiB")]
        let avail_gb = m.global_ram_avail as f64 / 1024.0 / 1024.0 / 1024.0;
        if m.global_ram_percent > 94.0
            && avail_gb < 1.2
            && Self::cooldown_elapsed(self.last_low_ram_ms, now_ms, 5000)
        {
            self.last_low_ram_ms = Some(now_ms);
            self.current_health_level = PerfHealthLevel::Critical;
            self.current_summary_key = "debug.health.lowRam";
            alerts.push(AnomalyAlert {
                severity: PerfHealthLevel::Critical,
                category: "BOTTLENECK-SYS",
                message: format!(
                    "Critical low system memory ({avail_gb:.2} GB available, {:.0}% utilized). Cause: Global OS physical memory exhaustion across running apps.",
                    m.global_ram_percent
                ),
                summary_key: "debug.health.lowRam",
            });
        }
    }

    fn check_memory_surge(
        &mut self,
        m: &AnomalyMetrics,
        now_ms: u64,
        alerts: &mut Vec<AnomalyAlert>,
    ) {
        let Some(prev_ms) = self.last_mem_sample_ms else {
            self.last_private_bytes = m.proc_private_bytes;
            self.last_mem_sample_ms = Some(now_ms);
            return;
        };
        #[allow(
            clippy::cast_precision_loss,
            reason = "Elapsed ms converted to seconds"
        )]
        let delta_sec = now_ms.saturating_sub(prev_ms) as f64 / 1000.0;
        if delta_sec < 1.5 {
            return;
        }
        if let Some(alert) = self.evaluate_surge_threshold(m, delta_sec, now_ms) {
            alerts.push(alert);
        }
        self.last_private_bytes = m.proc_private_bytes;
        self.last_mem_sample_ms = Some(now_ms);
    }

    fn evaluate_surge_threshold(
        &mut self,
        m: &AnomalyMetrics,
        delta_sec: f64,
        now_ms: u64,
    ) -> Option<AnomalyAlert> {
        #[allow(clippy::cast_precision_loss, reason = "Memory bytes converted to MiB")]
        let delta_mb = (m.proc_private_bytes.cast_signed() - self.last_private_bytes.cast_signed())
            as f64
            / 1024.0
            / 1024.0;
        #[allow(clippy::cast_precision_loss, reason = "Memory bytes converted to MiB")]
        let current_priv_mb = m.proc_private_bytes as f64 / 1024.0 / 1024.0;
        #[allow(clippy::cast_precision_loss, reason = "Memory bytes converted to MiB")]
        let current_ws_mb = m.proc_working_set as f64 / 1024.0 / 1024.0;
        let mb_per_sec = delta_mb / delta_sec;
        if self.process_age_sec(now_ms) >= 10.0
            && mb_per_sec > 25.0
            && delta_mb > 30.0
            && current_priv_mb > 180.0
            && Self::cooldown_elapsed(self.last_mem_surge_ms, now_ms, 4000)
        {
            self.last_mem_surge_ms = Some(now_ms);
            self.last_memory_surge_mb_per_sec = mb_per_sec;
            self.current_health_level = PerfHealthLevel::Warning;
            self.current_summary_key = "debug.health.memory";
            return Some(AnomalyAlert {
                severity: PerfHealthLevel::Warning,
                category: "BOTTLENECK-RAM",
                message: format!(
                    "Rapid memory allocation surge (+{delta_mb:.1} MB private commit within {delta_sec:.1}s, +{mb_per_sec:.1} MB/s, total private {current_priv_mb:.1} MB, working set {current_ws_mb:.1} MB). Private commit includes managed, native and graphics allocations; an allocation trace is needed to identify the source."
                ),
                summary_key: "debug.health.memory",
            });
        }
        None
    }

    fn check_cpu_bottlenecks(
        &mut self,
        m: &AnomalyMetrics,
        now_ms: u64,
        alerts: &mut Vec<AnomalyAlert>,
    ) {
        if m.proc_cpu > 25.0 && Self::cooldown_elapsed(self.last_proc_cpu_ms, now_ms, 4000) {
            self.last_proc_cpu_ms = Some(now_ms);
            let level = if m.proc_cpu > 50.0 {
                PerfHealthLevel::Critical
            } else {
                PerfHealthLevel::Warning
            };
            self.current_health_level = level;
            self.current_summary_key = "debug.health.cpu";
            alerts.push(AnomalyAlert {
                severity: level,
                category: "BOTTLENECK-CPU",
                message: format!(
                    "High CPU usage by V-Notch ({:.1}% across {} threads). Cause: Active liquid glass refraction, shader convolution, or rapid polling loops.",
                    m.proc_cpu, m.thread_count
                ),
                summary_key: "debug.health.cpu",
            });
        }
        if m.global_cpu > 92.0 && Self::cooldown_elapsed(self.last_global_cpu_ms, now_ms, 4000) {
            self.last_global_cpu_ms = Some(now_ms);
            self.current_health_level = PerfHealthLevel::Warning;
            self.current_summary_key = "debug.health.systemCpu";
            alerts.push(AnomalyAlert {
                severity: PerfHealthLevel::Warning,
                category: "BOTTLENECK-SYS",
                message: format!(
                    "System-wide CPU high load ({:.0}%). Cause: External Windows background applications/processes saturating CPU cores.",
                    m.global_cpu
                ),
                summary_key: "debug.health.systemCpu",
            });
        }
    }

    fn check_dispatcher_lag(
        &mut self,
        m: &AnomalyMetrics,
        now_ms: u64,
        alerts: &mut Vec<AnomalyAlert>,
    ) {
        if self.process_age_sec(now_ms) >= 10.0
            && m.dispatcher_latency_ms > 75.0
            && Self::cooldown_elapsed(self.last_dispatcher_ms, now_ms, 3000)
        {
            self.last_dispatcher_ms = Some(now_ms);
            let level = if m.dispatcher_latency_ms > 150.0 {
                PerfHealthLevel::Critical
            } else {
                PerfHealthLevel::Warning
            };
            self.current_health_level = level;
            self.current_summary_key = "debug.health.ui";
            alerts.push(AnomalyAlert {
                severity: level,
                category: "BOTTLENECK-UI",
                message: format!(
                    "UI Dispatcher queue lag ({:.0}ms latency). Cause: Main UI thread was blocked by synchronous layout, window resize, or heavy event callbacks.",
                    m.dispatcher_latency_ms
                ),
                summary_key: "debug.health.ui",
            });
        }
    }

    fn check_frame_drops(
        &mut self,
        m: &AnomalyMetrics,
        now_ms: u64,
        alerts: &mut Vec<AnomalyAlert>,
    ) {
        let target_budget_ms = if m.hz > 0 {
            1000.0 / f64::from(m.hz)
        } else {
            16.6
        };
        if m.hz >= 50
            && m.fps > 0.0
            && m.fps < f64::from(m.hz) * 0.45
            && m.frame_time_ms > target_budget_ms * 2.5
            && m.frame_time_ms <= 100.0
            && Self::cooldown_elapsed(self.last_fps_drop_ms, now_ms, 4000)
        {
            self.last_fps_drop_ms = Some(now_ms);
            self.current_health_level = PerfHealthLevel::Warning;
            self.current_summary_key = "debug.health.fps";
            alerts.push(AnomalyAlert {
                severity: PerfHealthLevel::Warning,
                category: "BOTTLENECK-FPS",
                message: format!(
                    "Frame drop ({:.0} FPS, {:.1}ms frame time). Cause: Render composition pipeline exceeded target {target_budget_ms:.1}ms frame budget (DWM composition or GPU refraction overhead).",
                    m.fps, m.frame_time_ms
                ),
                summary_key: "debug.health.fps",
            });
        }
    }
}

/// Bounded FIFO ring buffer for diagnostic and service logs.
#[derive(Debug, Clone)]
pub struct PerfLogRing {
    capacity: usize,
    entries: VecDeque<DiagnosticLogEntry>,
}

impl PerfLogRing {
    /// Creates an empty ring buffer with fixed capacity `capacity`.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            entries: VecDeque::with_capacity(cap),
        }
    }

    /// Appends `entry`, evicting the oldest entry if at capacity.
    pub fn push(&mut self, entry: DiagnosticLogEntry) {
        if self.entries.len() >= self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back(entry);
    }

    /// Clears all entries and inserts a single clearance marker entry.
    pub fn clear_with_marker(&mut self, marker: DiagnosticLogEntry) {
        self.entries.clear();
        self.entries.push_back(marker);
    }

    /// Returns a cloned snapshot slice of current log entries.
    #[must_use]
    pub fn snapshot(&self) -> Vec<DiagnosticLogEntry> {
        self.entries.iter().cloned().collect()
    }

    /// Returns the number of entries currently stored.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when the ring buffer is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Stateful pure-core coordinator for `PerfMonitor` diagnostics, logs, and anomaly state.
#[derive(Debug)]
pub struct PerfMonitorCore {
    detector: AnomalyDetector,
    diagnostic_logs: PerfLogRing,
    service_logs: PerfLogRing,
    capture_policy: DiagnosticLogCapturePolicy,
    verbose_readers: usize,
    gpu_consumers: usize,
}

/// Runtime log entry passed to [`PerfMonitorCore::push_runtime_log`].
#[derive(Debug, Clone, Copy)]
pub struct RuntimeLogInput<'a> {
    /// Severity level (`0..=2`).
    pub severity: PerfHealthLevel,
    /// Short log category tag.
    pub category: &'a str,
    /// Log message text.
    pub message: &'a str,
}

impl PerfMonitorCore {
    /// Creates a new `PerfMonitorCore` initialized with startup marker entries.
    #[must_use]
    pub fn new(start_ms: u64, utc_ticks: i64, initial_gen2: i32) -> Self {
        let mut diagnostic_logs = PerfLogRing::new(DIAG_LOG_CAPACITY);
        diagnostic_logs.push(DiagnosticLogEntry {
            timestamp_utc_ticks: utc_ticks,
            severity: PerfHealthLevel::Nominal,
            category: "INIT".to_owned(),
            message: "Diagnostic engine active. Performance baseline established.".to_owned(),
        });
        let mut service_logs = PerfLogRing::new(SERVICE_LOG_CAPACITY);
        service_logs.push(DiagnosticLogEntry {
            timestamp_utc_ticks: utc_ticks,
            severity: PerfHealthLevel::Nominal,
            category: "INIT".to_owned(),
            message: "Service logging engine active.".to_owned(),
        });
        Self {
            detector: AnomalyDetector::new(start_ms, initial_gen2),
            diagnostic_logs,
            service_logs,
            capture_policy: DiagnosticLogCapturePolicy::new(),
            verbose_readers: 0,
            gpu_consumers: 0,
        }
    }

    /// Updates ref-counted GPU sampling active state, returning the new active flag.
    pub fn set_gpu_sampling(&mut self, enable: bool) -> bool {
        if enable {
            self.gpu_consumers = self.gpu_consumers.saturating_add(1);
        } else {
            self.gpu_consumers = self.gpu_consumers.saturating_sub(1);
        }
        self.gpu_consumers > 0
    }

    /// Updates verbose service-log reader count, returning `true` when verbose mode is active.
    pub fn set_verbose_capture(&mut self, enable: bool) -> bool {
        if enable {
            self.verbose_readers = self.verbose_readers.saturating_add(1);
        } else {
            self.verbose_readers = self.verbose_readers.saturating_sub(1);
        }
        self.verbose_readers > 0
    }

    /// Captures a runtime log entry if severity/verbose and 32/s rate limits permit.
    pub fn push_runtime_log(&mut self, entry: RuntimeLogInput<'_>, ts: PerfTimestamp) -> bool {
        if entry.severity == PerfHealthLevel::Nominal && self.verbose_readers == 0 {
            return false;
        }
        let mono_i64 = i64::try_from(ts.mono_ms).unwrap_or(i64::MAX);
        if !self.capture_policy.try_capture(mono_i64) {
            return false;
        }
        self.service_logs.push(DiagnosticLogEntry {
            timestamp_utc_ticks: ts.utc_ticks,
            severity: entry.severity,
            category: entry.category.to_owned(),
            message: entry.message.to_owned(),
        });
        true
    }

    /// Unconditionally appends a log entry to diagnostic (`false`) or service (`true`) ring buffer.
    pub fn push_direct_log(
        &mut self,
        is_service: bool,
        entry: RuntimeLogInput<'_>,
        utc_ticks: i64,
    ) {
        let item = DiagnosticLogEntry {
            timestamp_utc_ticks: utc_ticks,
            severity: entry.severity,
            category: entry.category.to_owned(),
            message: entry.message.to_owned(),
        };
        if is_service {
            self.service_logs.push(item);
        } else {
            self.diagnostic_logs.push(item);
        }
    }

    /// Evaluates anomalies over `snapshot` and `input`, updating health level and diagnostic logs.
    pub fn sample_snapshot_with_inputs(
        &mut self,
        input: &PerfSampleInput,
        snapshot: &mut PerfSnapshot,
        ts: PerfTimestamp,
    ) {
        self.record_sample(input, snapshot, ts);
    }

    /// Evaluates anomalies over `snapshot` and `input`, updating health level and diagnostic logs.
    pub fn record_sample(
        &mut self,
        input: &PerfSampleInput,
        snapshot: &mut PerfSnapshot,
        ts: PerfTimestamp,
    ) {
        let metrics = AnomalyMetrics {
            fps: input.fps,
            hz: input.hz,
            frame_time_ms: input.frame_time_ms,
            dispatcher_latency_ms: input.dispatcher_latency_ms,
            proc_cpu: snapshot.process_cpu_percent,
            global_cpu: snapshot.global_cpu_percent,
            thread_count: snapshot.process_thread_count,
            proc_working_set: snapshot.process_working_set_bytes,
            proc_private_bytes: snapshot.process_private_bytes,
            managed_heap_bytes: input.managed_heap_bytes,
            gen2: input.gc_gen2,
            global_ram_percent: snapshot.global_ram_percent,
            global_ram_avail: snapshot.global_ram_avail_bytes,
        };
        for alert in self.detector.evaluate(&metrics, ts.mono_ms) {
            self.diagnostic_logs.push(DiagnosticLogEntry {
                timestamp_utc_ticks: ts.utc_ticks,
                severity: alert.severity,
                category: alert.category.to_owned(),
                message: alert.message,
            });
        }
        snapshot.memory_surge_mb_per_sec = self.detector.memory_surge_mb_per_sec();
        snapshot.health_level = self.detector.health_level();
    }

    /// Clears diagnostic logs (`kind == 0`) or service logs (`kind == 1`), keeping marker entry.
    pub fn clear_logs(&mut self, is_service: bool, utc_ticks: i64) {
        if is_service {
            self.service_logs.clear_with_marker(DiagnosticLogEntry {
                timestamp_utc_ticks: utc_ticks,
                severity: PerfHealthLevel::Nominal,
                category: "INFO".to_owned(),
                message: "Service logs cleared.".to_owned(),
            });
        } else {
            self.diagnostic_logs.clear_with_marker(DiagnosticLogEntry {
                timestamp_utc_ticks: utc_ticks,
                severity: PerfHealthLevel::Nominal,
                category: "INFO".to_owned(),
                message: "Diagnostics log cleared.".to_owned(),
            });
        }
    }

    /// Category code for the newest recognized diagnostic alert. FPS (0) is the fallback.
    #[must_use]
    pub fn latest_health_alert(&self) -> u8 {
        self.diagnostic_logs
            .entries
            .iter()
            .rev()
            .find_map(|entry| {
                Some(match entry.category.as_str() {
                    "BOTTLENECK-FPS" => 0,
                    "BOTTLENECK-UI" => 1,
                    "BOTTLENECK-GC" => 2,
                    "BOTTLENECK-RAM" => 3,
                    "BOTTLENECK-CPU" => 4,
                    "BOTTLENECK-SYS" => 5,
                    _ => return None,
                })
            })
            .unwrap_or(0)
    }

    /// Returns a cloned snapshot of diagnostic (`false`) or service (`true`) log entries.
    #[must_use]
    pub fn get_logs(&self, is_service: bool) -> Vec<DiagnosticLogEntry> {
        if is_service {
            self.service_logs.snapshot()
        } else {
            self.diagnostic_logs.snapshot()
        }
    }

    /// Serializes diagnostic (`false`) or service (`true`) log entries as Tier 2 `postcard` bytes.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if `postcard` encoding fails.
    pub fn encode_logs_postcard(&self, is_service: bool) -> Result<Vec<u8>, VnCoreError> {
        let entries = self.get_logs(is_service);
        postcard::to_allocvec(&entries)
            .map_err(|e| VnCoreError::Failure(format!("postcard encode logs failed: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_caps_at_200_and_clears() {
        let mut core = PerfMonitorCore::new(0, 100, 0);
        for i in 0..250 {
            core.diagnostic_logs.push(DiagnosticLogEntry {
                timestamp_utc_ticks: i,
                severity: PerfHealthLevel::Nominal,
                category: "TEST".to_owned(),
                message: format!("entry-{i}"),
            });
        }
        assert_eq!(core.get_logs(false).len(), 200);
        core.clear_logs(false, 200);
        assert_eq!(core.get_logs(false).len(), 1);
    }

    #[test]
    fn verbose_capture_gating_filters_nominal_logs() {
        let mut core = PerfMonitorCore::new(0, 100, 0);
        core.clear_logs(true, 300);
        let ts1 = PerfTimestamp {
            mono_ms: 100,
            utc_ticks: 301,
        };
        assert!(!core.push_runtime_log(
            RuntimeLogInput {
                severity: PerfHealthLevel::Nominal,
                category: "IGNORED",
                message: "filtered",
            },
            ts1,
        ));
        assert_eq!(core.get_logs(true).len(), 1);

        assert!(core.set_verbose_capture(true));
        let ts2 = PerfTimestamp {
            mono_ms: 101,
            utc_ticks: 302,
        };
        assert!(core.push_runtime_log(
            RuntimeLogInput {
                severity: PerfHealthLevel::Nominal,
                category: "CAPTURED",
                message: "appears",
            },
            ts2,
        ));
        assert_eq!(core.get_logs(true).len(), 2);
        assert!(!core.set_verbose_capture(false));
        assert_ne!(core.encode_logs_postcard(true).unwrap(), [] as [u8; 0]);
    }

    #[test]
    fn capture_policy_limits_32_entries_per_second() {
        let policy = DiagnosticLogCapturePolicy::new();
        for _ in 0..32 {
            assert!(policy.try_capture(1000));
        }
        assert!(!policy.try_capture(1000));
        assert!(policy.try_capture(2000));
    }

    #[test]
    fn direct_log_push_bypasses_verbose_gating() {
        let mut core = PerfMonitorCore::new(0, 100, 0);
        core.push_direct_log(
            false,
            RuntimeLogInput {
                severity: PerfHealthLevel::Nominal,
                category: "DIAG",
                message: "direct-diag",
            },
            200,
        );
        core.push_direct_log(
            true,
            RuntimeLogInput {
                severity: PerfHealthLevel::Nominal,
                category: "SVC",
                message: "direct-svc",
            },
            201,
        );
        assert!(
            core.get_logs(false)
                .iter()
                .any(|e| e.message == "direct-diag")
        );
        assert!(
            core.get_logs(true)
                .iter()
                .any(|e| e.message == "direct-svc")
        );
    }

    #[test]
    fn memory_surge_updates_snapshot_rate() {
        let mut core = PerfMonitorCore::new(0, 100, 0);
        let input = PerfSampleInput::default();
        let mut s1 = PerfSnapshot {
            process_private_bytes: 150 * 1024 * 1024,
            ..PerfSnapshot::default()
        };
        let t1 = PerfTimestamp {
            mono_ms: 10_000,
            utc_ticks: 300,
        };
        core.record_sample(&input, &mut s1, t1);
        assert!((s1.memory_surge_mb_per_sec - 0.0).abs() < f64::EPSILON);

        let mut s2 = PerfSnapshot {
            process_private_bytes: 230 * 1024 * 1024,
            ..PerfSnapshot::default()
        };
        let t2 = PerfTimestamp {
            mono_ms: 12_000,
            utc_ticks: 400,
        };
        core.record_sample(&input, &mut s2, t2);
        assert!(s2.memory_surge_mb_per_sec > 25.0);
        assert_eq!(s2.health_level, PerfHealthLevel::Warning);
    }
}
