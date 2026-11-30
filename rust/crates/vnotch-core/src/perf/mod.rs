//! Performance preset state machine, hardware tier policy, resource sampling math, and diagnostics.

pub mod monitor;
pub mod presets;
pub mod sampling;
pub mod sysmon;

pub use monitor::{
    AnomalyDetector, AnomalyMetrics, DIAG_LOG_CAPACITY, DiagnosticLogCapturePolicy,
    DiagnosticLogEntry, PerfHealthLevel, PerfMonitorCore, PerfTimestamp, RuntimeLogInput,
    SERVICE_LOG_CAPACITY,
};
pub use presets::{
    HardwareProfile, PERF_PRESET_BALANCED, PERF_PRESET_COUNT, PERF_PRESET_ECO,
    PERF_PRESET_EVERYDAY, PERF_PRESET_HIGH_END, PERF_SELECTION_BACKUP, PERF_SELECTION_CUSTOM,
    PerfPresetState, PresetSelectionDecision, SelectionMatchFlags, apply_preset,
    classify_hardware_tier, decide_selection, is_valid_preset_id, match_preset,
    resolve_active_selection, score_gpu_adapter, should_capture_user_backup,
};
pub use sampling::{
    AllocRateSample, GlobalCpuSample, PerfSampleInput, PerfSnapshot, ProcessCpuSample,
    compute_global_cpu, compute_process_cpu, compute_smoothed_alloc_rate,
};
pub use sysmon::{
    NetworkInterfaceTotals, SystemMemoryInfo, SystemMonitorState, normalize_memory_info,
    step_cpu_sample, step_network_sample,
};
