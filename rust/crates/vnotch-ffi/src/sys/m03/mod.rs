//! M03 OS integration modules (`SettingsStore`, `PerfMonitor`, `Updater`, DPAPI, DXGI, PDH, NLS, Authenticode).

pub mod announcements;
pub(crate) mod hook_slot;
pub mod perf;
pub mod settings_transfer;
pub mod updater;
pub mod win32;

pub use announcements::{
    FetchAnnouncementsRequest, FetchAnnouncementsResponse, MarkAnnouncementsSeenRequest,
    fetch_unseen_announcements, mark_announcements_seen,
};

pub use perf::{
    PdhGpuSampler, PerfMonitorHost, VnSystemMetricsSnapshot, VnSystemMetricsState,
    find_best_gpu_adapter, legacy_pdh_reset, legacy_pdh_sample, recommend_hardware_tier,
    sample_global_memory, sample_system_metrics, sample_thread_and_handle_counts,
    sysmon_read_memory, sysmon_sample_cpu, sysmon_sample_network,
};
pub use updater::{
    CachedCheckSnapshot, DownloadRawRequest, DownloadVerifyRequest, UpdateCheckRequest,
    UpdaterEvent, UpdaterHost, UpdaterHostConfig, build_changelog_page_url,
};
#[cfg(any(test, feature = "test-hooks"))]
pub use updater::{HttpTestHook, HttpsProbeRequest, HttpsProbeResponse, SignatureTestHook};
pub use win32::{
    Win32AuthenticodeVerifier, Win32Clock, Win32CrossProcessLock, Win32FileReplacer,
    Win32SecretProtector, Win32UnicodeNormalizer, to_wide_null, win_verify_trust_file,
};
