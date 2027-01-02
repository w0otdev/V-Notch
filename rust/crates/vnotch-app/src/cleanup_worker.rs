use super::inspector;
use std::time::Duration;

fn guid_cleanup_policy(
    root: &std::path::Path,
    retention_days: i64,
) -> vnotch_core::setup::cleanup::CleanupPolicySpec {
    const DAY_TICKS: i64 = 864_000_000_000;
    const CAP_256_MB: i64 = 256 * 1024 * 1024;
    vnotch_core::setup::cleanup::CleanupPolicySpec {
        root: root.to_string_lossy().into_owned(),
        directories: true,
        match_kind: 1,
        exact_names: Vec::new(),
        retention_ticks: retention_days * DAY_TICKS,
        max_bytes: CAP_256_MB,
        min_age_ticks: DAY_TICKS,
    }
}

fn exact_cleanup_policy(
    root: &std::path::Path,
    exact_names: Vec<String>,
) -> vnotch_core::setup::cleanup::CleanupPolicySpec {
    const DAY_TICKS: i64 = 864_000_000_000;
    vnotch_core::setup::cleanup::CleanupPolicySpec {
        root: root.to_string_lossy().into_owned(),
        directories: false,
        match_kind: 3,
        exact_names,
        retention_ticks: DAY_TICKS,
        max_bytes: i64::MAX,
        min_age_ticks: DAY_TICKS,
    }
}

fn append_model_part_policies(
    policies: &mut Vec<vnotch_core::setup::cleanup::CleanupPolicySpec>,
    models_root: &std::path::Path,
) {
    for profile in crate::translation_models::catalog() {
        let mut names: Vec<String> = profile
            .assets
            .iter()
            .map(|asset| format!("{}.install.part", asset.name))
            .collect();
        names.push("verified.txt.install.part".to_owned());
        policies.push(exact_cleanup_policy(&models_root.join(profile.id), names));
    }
}

fn append_app_root_cleanup_policies(
    policies: &mut Vec<vnotch_core::setup::cleanup::CleanupPolicySpec>,
    root: &std::path::Path,
) {
    policies.push(exact_cleanup_policy(
        root,
        vec!["spotlight-chats.enc.tmp".to_owned()],
    ));
    append_model_part_policies(policies, &root.join("translation-models"));
    append_model_part_policies(policies, &root.join("NativePreview").join("Models"));
}

pub(super) fn build_cleanup_policies(
    roaming: &std::path::Path,
    local: &std::path::Path,
    temp: &std::path::Path,
) -> Vec<vnotch_core::setup::cleanup::CleanupPolicySpec> {
    use vnotch_core::security::paths::{DIRECTORY_NAME, LEGACY_DIRECTORY_NAME};
    use vnotch_core::setup::cleanup::CleanupPolicySpec;
    const DAY_TICKS: i64 = 864_000_000_000;
    let local_app = local.join(DIRECTORY_NAME);
    let mut policies = vec![
        guid_cleanup_policy(&temp.join(DIRECTORY_NAME), 7),
        guid_cleanup_policy(&local_app.join("SpotifyWebView2"), 3),
        guid_cleanup_policy(&local_app.join("Clipboard").join("staging"), 3),
        guid_cleanup_policy(
            &local_app.join("Clipboard").join("exports").join("public"),
            3,
        ),
        CleanupPolicySpec {
            root: roaming.join(DIRECTORY_NAME).to_string_lossy().into_owned(),
            directories: false,
            match_kind: 2,
            exact_names: Vec::new(),
            retention_ticks: DAY_TICKS,
            max_bytes: i64::MAX,
            min_age_ticks: DAY_TICKS,
        },
    ];
    append_app_root_cleanup_policies(&mut policies, &local_app);
    append_app_root_cleanup_policies(&mut policies, &local.join(LEGACY_DIRECTORY_NAME));
    policies
}

fn now_windows_filetime() -> i64 {
    const EPOCH_OFFSET_SECS: u64 = 11_644_473_600;
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = i64::try_from(elapsed.as_secs().saturating_add(EPOCH_OFFSET_SECS)).unwrap_or(0);
    let sub = i64::from(elapsed.subsec_nanos() / 100);
    secs.saturating_mul(10_000_000).saturating_add(sub)
}

pub(super) struct CleanupWorker {
    cancel: tokio::sync::watch::Sender<bool>,
    task: tokio::task::AbortHandle,
}

impl CleanupWorker {
    pub(super) fn start() -> Option<Self> {
        let rt = vnotch_rust::sys::runtime::shared_tokio_runtime()
            .inspect_err(|error| {
                crate::media::report(format_args!("File cleanup runtime: {error}"));
            })
            .ok()?;
        let (cancel, mut stop) = tokio::sync::watch::channel(false);
        let task = rt
            .spawn(async move {
                let mut delay = Duration::from_secs(30);
                let interval = Duration::from_hours(6);
                loop {
                    tokio::select! {
                        () = tokio::time::sleep(delay) => {}
                        changed = stop.changed() => {
                            if changed.is_err() || *stop.borrow() {
                                return;
                            }
                        }
                    }
                    if *stop.borrow() {
                        return;
                    }
                    let _ = tokio::task::spawn_blocking(run_cleanup_once).await;
                    delay = interval;
                }
            })
            .abort_handle();
        Some(Self { cancel, task })
    }
}

impl Drop for CleanupWorker {
    fn drop(&mut self) {
        let _ = self.cancel.send(true);
        self.task.abort();
    }
}

fn run_cleanup_once() {
    let folders = vnotch_rust::sys::setup_fs::query_known_setup_folders();
    let policies = build_cleanup_policies(
        std::path::Path::new(&folders.roaming_app_data),
        std::path::Path::new(&folders.local_app_data),
        std::path::Path::new(&folders.temp_dir),
    );
    let req = vnotch_core::setup::cleanup::CleanupSweepRequest {
        policies,
        now_file_time: now_windows_filetime(),
        entry_limit: 10_000,
        time_limit_ms: 5_000,
    };
    let (files, bytes) = vnotch_rust::sys::app_file_cleanup::execute_cleanup_sweep(&req);
    if files > 0 {
        inspector::log_service(
            vnotch_core::perf::PerfHealthLevel::Nominal,
            "FILE-CLEANUP",
            &format!("Removed {files} temporary files ({bytes} bytes)."),
        );
    }
}
