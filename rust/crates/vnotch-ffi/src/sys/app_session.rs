//! Immortal process-lifetime `AppSession` owning Tokio runtime, event queue, and install jobs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use vnotch_core::VnCoreError;
use vnotch_core::i18n::LocaleService;
use vnotch_core::seam::FileReparseInspector;
use vnotch_core::security::paths::validate_delete_path;
use vnotch_core::setup::APP_NAME;
use vnotch_core::setup::install::{
    InstallRequest, SetupInstallHost, SetupInstallOptions, SetupInstallOutcome, SetupProgress,
    execute_install, initialize_settings_file,
};

use crate::events::{EventQueue, WM_VNOTCH_WAKE};
use crate::handles::ImmortalRegistry;

use super::fs::Win32ReparseInspector;
use super::setup_fs::{
    copy_file_with_retry, is_network_drive, query_known_setup_folders,
    restore_backup_clear_readonly,
};
use super::setup_reg::{configure_startup, register_uninstall};
use super::setup_shell::{create_shortcuts, stop_running_vnotch_instances};

const EVENT_QUEUE_CAPACITY: usize = 256;
const PREWARM_DELAY_MS: u64 = 1200;

/// Optional JSON configuration passed to `vn_session_create`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SessionInitConfig {
    /// Initial UI language code.
    pub language: Option<String>,
    /// Application version string used for ARP registration during install.
    pub app_version: Option<String>,
}

/// Typed event pushed onto `AppSession`'s bounded queue and drained by `vn_events_drain`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AppSessionEvent {
    /// Setup installation progress tick.
    InstallProgress {
        /// Active job handle returned by `vn_setup_execute_install`.
        job_id: u64,
        /// Coarse stage code (`0..=7`).
        stage_code: u8,
        /// Localization key for status text.
        status_key: &'static str,
        /// Optional relative file path detail.
        detail: Option<String>,
        /// Completed file count.
        current_step: u32,
        /// Total file count.
        total_steps: u32,
        /// Whether progress indicator should render indeterminate.
        is_indeterminate: bool,
    },
    /// Setup installation completion/failure result.
    InstallFinished {
        /// Completed job identifier.
        job_id: u64,
        /// Whether installation succeeded.
        succeeded: bool,
        /// Outcome details on success.
        outcome: Option<SetupInstallOutcome>,
        /// Localized/diagnostic error string on failure.
        error: Option<String>,
    },
    /// Deferred background prewarm completion marker.
    PrewarmCompleted {
        /// Active language loaded by prewarmer.
        language: Option<String>,
    },
}

/// Root runtime session managed by [`ImmortalRegistry`] to avoid `DLL_PROCESS_DETACH` loader-lock hangs.
pub struct AppSession {
    queue: Arc<EventQueue<AppSessionEvent>>,
    shutdown_tx: watch::Sender<bool>,
    stop_flag: Arc<AtomicBool>,
    install_jobs: Arc<Mutex<HashMap<u64, Arc<AtomicBool>>>>,
    next_job_id: AtomicU64,
    locale_service: Arc<LocaleService>,
    app_version: String,
}

impl Drop for AppSession {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        let _ = self.shutdown_tx.send(true);
    }
}

static APP_SESSIONS: ImmortalRegistry<AppSession> = ImmortalRegistry::new();

impl AppSession {
    /// Creates and registers a new `AppSession` handle with Tokio runtime and deferred prewarm.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if Tokio runtime initialization fails or
    /// [`VnCoreError::LimitExceeded`] if the handle registry is full.
    pub fn create(
        notify_hwnd: isize,
        wake_msg: u32,
        init_json: Option<&str>,
    ) -> Result<i64, VnCoreError> {
        let cfg = parse_session_init(init_json)?;
        let resolved_wake = if wake_msg == 0 {
            WM_VNOTCH_WAKE
        } else {
            wake_msg
        };
        let queue = Arc::new(EventQueue::new(
            EVENT_QUEUE_CAPACITY,
            notify_hwnd,
            resolved_wake,
        ));
        let runtime = crate::sys::runtime::shared_tokio_runtime()?;
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let locale_service = Arc::new(LocaleService::new(&[]));
        if let Some(lang) = cfg.language.as_deref() {
            locale_service.set_language(lang);
        }
        spawn_prewarm_task(
            runtime.handle(),
            Arc::clone(&queue),
            shutdown_rx,
            cfg.language,
        );

        APP_SESSIONS.insert(Self {
            queue,
            shutdown_tx,
            stop_flag: Arc::new(AtomicBool::new(false)),
            install_jobs: Arc::new(Mutex::new(HashMap::new())),
            next_job_id: AtomicU64::new(1),
            locale_service,
            app_version: cfg
                .app_version
                .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned()),
        })
    }

    /// Acquires a short-lived `Arc` lease for an active session handle.
    #[must_use]
    pub fn acquire(handle: i64) -> Option<Arc<Self>> {
        APP_SESSIONS.acquire(handle)
    }

    /// Signals shutdown, cancels active install jobs, and tears down the session deterministically.
    #[must_use]
    pub fn destroy(handle: i64) -> bool {
        if let Some(session) = APP_SESSIONS.acquire(handle) {
            session.stop_flag.store(true, Ordering::Release);
            let _ = session.shutdown_tx.send(true);
            for flag in session.install_jobs.lock().values() {
                flag.store(true, Ordering::Release);
            }
        }
        let removed = APP_SESSIONS.remove(handle);
        if removed {
            crate::sys::m05::release_m05_session(handle);
        }
        removed
    }

    /// Drains queued [`AppSessionEvent`] items into `out` (bounded by `max_items`).
    pub fn drain_events(&self, out: &mut Vec<AppSessionEvent>, max_items: usize) -> usize {
        self.queue.drain_into(out, max_items)
    }

    /// Returns a reference to the session's shared `LocaleService`.
    #[must_use]
    pub fn locale_service(&self) -> &LocaleService {
        &self.locale_service
    }

    /// Spawns an asynchronous installation job on the session's blocking pool and returns `job_id`.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Cancelled`] if shutdown has started or [`VnCoreError::Failure`] if runtime stopped.
    pub fn start_install_job(&self, options: SetupInstallOptions) -> Result<u64, VnCoreError> {
        if self.stop_flag.load(Ordering::Acquire) {
            return Err(VnCoreError::Cancelled);
        }
        let rt = crate::sys::runtime::shared_tokio_runtime()?;
        let job_id = self.next_job_id.fetch_add(1, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.install_jobs.lock().insert(job_id, Arc::clone(&cancel));

        let jobs = Arc::clone(&self.install_jobs);
        let queue = Arc::clone(&self.queue);
        let stop_flag = Arc::clone(&self.stop_flag);
        let app_version = self.app_version.clone();

        drop(rt.spawn_blocking(move || {
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_install_job_blocking(&InstallJobRun {
                    job_id,
                    options: &options,
                    cancel: &cancel,
                    stop_flag: &stop_flag,
                    app_version: &app_version,
                    queue: &queue,
                });
            }))
            .is_err();
            if panicked {
                push_install_outcome(
                    job_id,
                    Err(VnCoreError::Failure(
                        "Installation task terminated unexpectedly.".to_owned(),
                    )),
                    &queue,
                );
            }
            let _ = jobs.lock().remove(&job_id);
        }));
        Ok(job_id)
    }

    /// Requests cooperative cancellation of `job_id` (`true` if the job was live).
    #[must_use]
    pub fn cancel_install_job(&self, job_id: u64) -> bool {
        if let Some(flag) = self.install_jobs.lock().get(&job_id) {
            flag.store(true, Ordering::Release);
            true
        } else {
            false
        }
    }
}

fn parse_session_init(init_json: Option<&str>) -> Result<SessionInitConfig, VnCoreError> {
    match init_json {
        Some(raw) if !raw.trim().is_empty() => serde_json::from_str::<SessionInitConfig>(raw)
            .map_err(|_| VnCoreError::InvalidArg("invalid session init json")),
        _ => Ok(SessionInitConfig::default()),
    }
}

fn spawn_prewarm_task(
    handle: &tokio::runtime::Handle,
    queue: Arc<EventQueue<AppSessionEvent>>,
    mut shutdown_rx: watch::Receiver<bool>,
    language: Option<String>,
) {
    drop(handle.spawn(async move {
        tokio::select! {
            () = tokio::time::sleep(Duration::from_millis(PREWARM_DELAY_MS)) => {
                let _ = queue.push(AppSessionEvent::PrewarmCompleted { language });
            }
            _ = shutdown_rx.changed() => {}
        }
    }));
}

struct InstallJobRun<'a> {
    job_id: u64,
    options: &'a SetupInstallOptions,
    cancel: &'a AtomicBool,
    stop_flag: &'a AtomicBool,
    app_version: &'a str,
    queue: &'a EventQueue<AppSessionEvent>,
}

static RECOVERY_NONCE: AtomicU64 = AtomicU64::new(1);

fn allocate_unique_recovery_dir(temp_root: &Path, job_id: u64) -> Result<PathBuf, VnCoreError> {
    validate_delete_path(temp_root, &[], &Win32ReparseInspector)?;
    let base = temp_root.join(APP_NAME);
    validate_delete_path(&base, &[], &Win32ReparseInspector)?;
    std::fs::create_dir_all(&base).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    validate_delete_path(&base, &[], &Win32ReparseInspector)?;
    let pid = std::process::id();
    let epoch_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    for _ in 0..64 {
        let seq = RECOVERY_NONCE.fetch_add(1, Ordering::Relaxed);
        let candidate = base.join(format!("job-{job_id}-{pid}-{epoch_ms}-{seq}.recovery"));
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(VnCoreError::Failure(e.to_string())),
        }
    }
    Err(VnCoreError::Failure(
        "Failed to allocate unique recovery directory".to_owned(),
    ))
}

fn forward_install_progress<'a>(
    run: &'a InstallJobRun<'_>,
    combined_cancel: &'a AtomicBool,
) -> impl FnMut(SetupProgress) + 'a {
    move |progress: SetupProgress| {
        if run.cancel.load(Ordering::Acquire) || run.stop_flag.load(Ordering::Acquire) {
            combined_cancel.store(true, Ordering::Release);
        }
        let _ = run.queue.push_latest(AppSessionEvent::InstallProgress {
            job_id: run.job_id,
            stage_code: progress.stage as u8,
            status_key: progress.status_key,
            detail: progress.detail,
            current_step: progress.current_step,
            total_steps: progress.total_steps,
            is_indeterminate: progress.is_indeterminate,
        });
    }
}

fn run_install_job_blocking(run: &InstallJobRun<'_>) {
    let folders = query_known_setup_folders();
    let recovery_dir = match allocate_unique_recovery_dir(Path::new(&folders.temp_dir), run.job_id)
    {
        Ok(dir) => dir,
        Err(err) => {
            push_install_outcome(run.job_id, Err(err), run.queue);
            return;
        }
    };
    let _lease = match super::app_file_cleanup::CleanupLease::acquire(&recovery_dir) {
        Ok(lease) => lease,
        Err(err) => {
            push_install_outcome(run.job_id, Err(err), run.queue);
            return;
        }
    };
    let combined_cancel = AtomicBool::new(
        run.cancel.load(Ordering::Acquire) || run.stop_flag.load(Ordering::Acquire),
    );
    let mut host = Win32InstallHost {
        roaming_app_data: folders.roaming_app_data,
        local_app_data: folders.local_app_data,
        app_version: run.app_version.to_owned(),
    };
    let req = InstallRequest {
        options: run.options,
        recovery_dir: &recovery_dir,
        cancel: Some(&combined_cancel),
    };
    let mut on_progress = forward_install_progress(run, &combined_cancel);
    let res = execute_install(&req, &mut host, &mut on_progress);
    push_install_outcome(run.job_id, res, run.queue);
}

fn push_install_outcome(
    job_id: u64,
    res: Result<SetupInstallOutcome, VnCoreError>,
    queue: &EventQueue<AppSessionEvent>,
) {
    let event = match res {
        Ok(outcome) => AppSessionEvent::InstallFinished {
            job_id,
            succeeded: true,
            outcome: Some(outcome),
            error: None,
        },
        Err(err) => AppSessionEvent::InstallFinished {
            job_id,
            succeeded: false,
            outcome: None,
            error: Some(err.to_string()),
        },
    };
    // Evict superseded progress events if bounded capacity is full so InstallFinished is never lost.
    let _ = queue.push_latest(event);
}

/// Runs the detached `--cleanup-worker` executable flow for statically linked uninstalls.
///
/// # Errors
/// Returns [`VnCoreError`] if environment/path validation or directory cleanup fails.
pub fn run_detached_cleanup_worker() -> Result<(), VnCoreError> {
    super::setup_cleanup_worker::run_exe_worker()
}

fn sync_settings_language(path: &Path, language: &str) -> Result<(), VnCoreError> {
    if !path.exists() {
        return initialize_settings_file(path, language);
    }
    let raw = std::fs::read_to_string(path).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    let mut doc: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    if let Some(map) = doc.as_object_mut() {
        map.insert(
            "Language".to_owned(),
            serde_json::Value::String(language.to_owned()),
        );
    }
    let json =
        serde_json::to_string_pretty(&doc).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json.as_bytes()).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    std::fs::rename(&tmp, path).map_err(|e| VnCoreError::Failure(e.to_string()))
}

struct Win32InstallHost {
    roaming_app_data: String,
    local_app_data: String,
    app_version: String,
}

impl SetupInstallHost for Win32InstallHost {
    fn inspector(&self) -> &dyn FileReparseInspector {
        &Win32ReparseInspector
    }

    fn is_network_drive(&self, root: &str) -> bool {
        is_network_drive(root)
    }

    fn stop_running_instances(&mut self) -> Result<(), VnCoreError> {
        stop_running_vnotch_instances(vnotch_core::setup::PROCESS_EXIT_TIMEOUT_MS)
    }

    fn copy_file_with_retry(&mut self, src: &Path, dst: &Path) -> Result<(), VnCoreError> {
        copy_file_with_retry(src, dst, 5)
    }

    fn restore_backup_file(&mut self, saved: &Path, target: &Path) -> Result<(), VnCoreError> {
        restore_backup_clear_readonly(saved, target)
    }

    fn create_shortcuts(
        &mut self,
        installed_exe: &Path,
        install_dir: &Path,
    ) -> Result<(), VnCoreError> {
        create_shortcuts(installed_exe, install_dir)
    }

    fn configure_startup(
        &mut self,
        installed_exe: &Path,
        start_with_windows: bool,
    ) -> Result<(), VnCoreError> {
        configure_startup(installed_exe, start_with_windows)
    }

    fn register_uninstall(
        &mut self,
        installed_exe: &Path,
        install_dir: &Path,
    ) -> Result<(), VnCoreError> {
        register_uninstall(installed_exe, install_dir, &self.app_version)
    }

    fn save_settings(&mut self, language: &str) -> Result<(), VnCoreError> {
        let roaming_path = Path::new(&self.roaming_app_data)
            .join(APP_NAME)
            .join("settings.json");
        sync_settings_language(&roaming_path, language)?;
        if !self.local_app_data.trim().is_empty() {
            let preview_path = Path::new(&self.local_app_data)
                .join(APP_NAME)
                .join("NativePreview")
                .join("settings.json");
            if preview_path.is_file() {
                sync_settings_language(&preview_path, language)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg_attr(miri, ignore)]
    fn allocate_unique_recovery_dir_never_collides_across_same_job_id() {
        let temp_root = std::env::temp_dir().join(format!("vnotch-rec-{}", std::process::id()));
        let first = allocate_unique_recovery_dir(&temp_root, 1).unwrap();
        let second = allocate_unique_recovery_dir(&temp_root, 1).unwrap();
        assert_ne!(first, second);
        assert!(first.is_dir());
        assert!(second.is_dir());
        assert_eq!(first.extension().and_then(|e| e.to_str()), Some("recovery"));
        assert_eq!(
            second.extension().and_then(|e| e.to_str()),
            Some("recovery")
        );
        let _ = std::fs::remove_dir_all(&temp_root);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn sync_settings_language_initializes_and_updates_existing_profile() {
        let root = std::env::temp_dir().join(format!("vnotch-lang-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let path = root.join("settings.json");
        sync_settings_language(&path, "vi").unwrap();
        let initial: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(initial["Language"], "vi");

        std::fs::write(&path, r#"{"Language":"en","Width":260,"CustomFlag":true}"#).unwrap();
        sync_settings_language(&path, "ja").unwrap();
        let updated: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(updated["Language"], "ja");
        assert_eq!(updated["Width"], 260);
        assert_eq!(updated["CustomFlag"], true);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn push_install_outcome_never_drops_terminal_event_when_queue_is_full() {
        let queue = EventQueue::new(4, 0, WM_VNOTCH_WAKE);
        for step in 1..=8_u32 {
            let _ = queue.push_latest(AppSessionEvent::InstallProgress {
                job_id: 7,
                stage_code: 2,
                status_key: "setup.install.installingFile",
                detail: Some(format!("file-{step}")),
                current_step: step,
                total_steps: 8,
                is_indeterminate: false,
            });
        }
        push_install_outcome(
            7,
            Ok(SetupInstallOutcome {
                install_directory: "C:\\V-Notch".into(),
                installed_file_count: 8,
                preserved_recovery_dir: None,
            }),
            &queue,
        );
        let mut drained = Vec::new();
        queue.drain_into(&mut drained, 16);
        assert!(matches!(
            drained.last(),
            Some(AppSessionEvent::InstallFinished {
                job_id: 7,
                succeeded: true,
                ..
            })
        ));
    }
}
