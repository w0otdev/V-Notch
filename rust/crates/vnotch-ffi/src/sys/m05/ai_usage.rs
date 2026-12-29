//! Tokio `codex app-server --listen stdio://` + Win32 Job Object host, Claude bridge JSONC/files, and quota preview IPC.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::sync::Notify;
use tokio::task::AbortHandle;
use vnotch_core::VnCoreError;
use vnotch_core::ai_usage::{
    AiAccountUsage, AiQuotaAlert, AiQuotaNotificationsTracker, AiUsagePollPolicy, AiUsageState,
    CLAUDE_STATUSLINE_PS1, ClaudeBridgeSetup, ClaudeBridgeSetupStatus, CodexRpcLineAction,
    build_claude_bridge_command_utf8, inspect_claude_settings_json, inspect_codex_rpc_line,
    parse_claude_sample_json, parse_codex_account_identity, parse_codex_usage,
    patch_claude_settings_install, patch_claude_settings_remove,
    strip_jsonc_comments_and_trailing_commas,
};
use windows_sys::Win32::Foundation::{HANDLE, HWND, LPARAM, WPARAM};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, IsWindow, RegisterWindowMessageW, SMTO_ABORTIFHUNG, SMTO_BLOCK,
    SendMessageTimeoutW,
};

use super::{
    ActorCancel, M05Event, OwnedWinHandle, acquire_m05_session_queue, atomic_write_checked,
    csprng_u64, has_reparse_point, open_file_non_reparse_checked, shared_runtime, to_wide_null,
};
use crate::events::EventQueue;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CODEX_OVERALL_TIMEOUT: Duration = Duration::from_secs(25);
const CODEX_STEP_TIMEOUT: Duration = Duration::from_secs(10);
const CODEX_STDERR_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);
const AI_POLL_INTERVAL: Duration = Duration::from_secs(30);
const MAX_CLAUDE_SAMPLE_BYTES: usize = 8 * 1024;
const MAX_CLAUDE_SETTINGS_BYTES: usize = 1024 * 1024;
const MAX_CODEX_TOTAL_BYTES: usize = 1024 * 1024;
const MAX_CODEX_LINE_BYTES: usize = 256 * 1024;
const PREVIEW_WINDOW_MSG: &str = "VNotch.QuotaPreview.v1";

static REGISTERED_PREVIEW_HWND: AtomicIsize = AtomicIsize::new(0);

struct KillOnCloseJob(OwnedWinHandle);

impl KillOnCloseJob {
    fn create() -> Option<Self> {
        // SAFETY: Creates an unnamed Win32 Job Object closed cleanly on drop.
        let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if handle.is_null() {
            return None;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION =
            // SAFETY: `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` is a plain POD C struct safely zero-initialized.
            unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let len = u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()).unwrap_or(0);
        // SAFETY: `info` has exact `len` and `JobObjectExtendedLimitInformation` expects `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`.
        let ok = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                ptr::from_ref(&info).cast(),
                len,
            )
        };
        if ok == 0 {
            let _ = OwnedWinHandle(handle);
            return None;
        }
        Some(Self(OwnedWinHandle(handle)))
    }

    fn assign(&self, raw_process_handle: Option<HANDLE>) {
        if let Some(proc_handle) = raw_process_handle
            && !proc_handle.is_null()
        {
            // SAFETY: Both `self.0.0` (Job Object) and `proc_handle` (spawned child) are live Win32 handles.
            unsafe {
                let _ = AssignProcessToJobObject(self.0.0, proc_handle);
            }
        }
    }
}

/// Settings applied to [`AiUsageMonitorHost`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiUsageMonitorSettings {
    /// Enable `OpenAI` Codex polling.
    pub enable_codex: bool,
    /// Enable Anthropic Claude Code bridge polling.
    pub enable_claude: bool,
    /// Optional explicit path to `codex.exe`.
    pub codex_exe_override: Option<String>,
}

/// Combined AI usage snapshot serialized to C# UI (`vn_ai_usage_snapshot`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiUsageCombinedSnapshot {
    /// Latest Codex account usage (when enabled).
    pub codex: Option<AiAccountUsage>,
    /// Latest Claude account usage (when enabled).
    pub claude: Option<AiAccountUsage>,
    /// Quota alerts triggered during the last refresh.
    pub alerts: Vec<AiQuotaAlert>,
    /// Latest Claude bridge setup status captured during polling (defaults when uninspected).
    #[serde(default)]
    pub claude_bridge: ClaudeBridgeSetupStatus,
}

/// Registers the WPF/Win32 target window handle for AI quota preview notifications and returns the message ID.
#[must_use]
pub fn register_ai_preview_hwnd_v2(hwnd: isize) -> Option<u32> {
    if hwnd == 0 {
        return None;
    }
    let msg_name = to_wide_null(PREVIEW_WINDOW_MSG);
    // SAFETY: `msg_name` is a NUL-terminated UTF-16 string.
    let msg_id = unsafe { RegisterWindowMessageW(msg_name.as_ptr()) };
    if msg_id == 0 {
        return None;
    }
    REGISTERED_PREVIEW_HWND.store(hwnd, Ordering::Release);
    Some(msg_id)
}

/// Unregisters the AI quota preview window handle if it matches `hwnd` (or unconditionally if `0`).
pub fn unregister_ai_preview_hwnd(hwnd: isize) {
    if hwnd == 0 {
        REGISTERED_PREVIEW_HWND.store(0, Ordering::Release);
    } else {
        let _ =
            REGISTERED_PREVIEW_HWND.compare_exchange(hwnd, 0, Ordering::AcqRel, Ordering::Acquire);
    }
}

/// Dispatches an AI quota alert preview message via `RegisterWindowMessageW` + `SendMessageTimeoutW`.
pub fn send_ai_quota_preview(provider: i32, threshold_percent: i32) -> bool {
    let msg_name = to_wide_null(PREVIEW_WINDOW_MSG);
    // SAFETY: `msg_name` is a NUL-terminated UTF-16 string.
    let msg_id = unsafe { RegisterWindowMessageW(msg_name.as_ptr()) };
    if msg_id == 0 {
        return false;
    }
    let stored = REGISTERED_PREVIEW_HWND.load(Ordering::Acquire);
    let target: HWND = if stored != 0 {
        let h = stored as HWND;
        // SAFETY: `IsWindow` validates non-zero HWND before posting.
        if unsafe { IsWindow(h) } != 0 {
            h
        } else {
            HWND_BROADCAST
        }
    } else {
        HWND_BROADCAST
    };
    let mut result = 0usize;
    let wparam: WPARAM = usize::try_from(threshold_percent.max(0)).unwrap_or(0);
    let lparam: LPARAM = isize::try_from(provider.max(0)).unwrap_or(0);
    // SAFETY: `SendMessageTimeoutW` uses `SMTO_ABORTIFHUNG | SMTO_BLOCK` with `1000 ms` timeout.
    unsafe {
        SendMessageTimeoutW(
            target,
            msg_id,
            wparam,
            lparam,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            1_000,
            &raw mut result,
        ) != 0
    }
}

#[derive(Default)]
struct CodexCadenceState {
    policy: AiUsagePollPolicy,
    next_poll_sec: i64,
    cached: Option<AiAccountUsage>,
}

struct CodexPollCtx<'a> {
    exe_override: Option<&'a str>,
    force_codex: bool,
    now_sec: i64,
}

struct AiUsageInner {
    refresh_gate: tokio::sync::Mutex<()>,
    settings: Mutex<AiUsageMonitorSettings>,
    codex_state: Mutex<CodexCadenceState>,
    claude_policy: Mutex<AiUsagePollPolicy>,
    tracker: Mutex<AiQuotaNotificationsTracker>,
    snapshot: Mutex<AiUsageCombinedSnapshot>,
    events: Arc<EventQueue<M05Event>>,
    wake: Arc<Notify>,
}

impl AiUsageInner {
    async fn refresh_async(
        &self,
        force_codex: bool,
        cancel: &Arc<ActorCancel>,
    ) -> AiUsageCombinedSnapshot {
        // Register before checking the flag so shutdown cannot fall between them.
        let notify = cancel.notifier();
        let stopped = notify.notified();
        tokio::pin!(stopped);
        let _ = stopped.as_mut().enable();
        if cancel.is_cancelled() {
            return AiUsageCombinedSnapshot::default();
        }
        tokio::select! {
            biased;
            () = stopped => AiUsageCombinedSnapshot::default(),
            result = self.poll_providers(force_codex, cancel) => result,
        }
    }

    async fn poll_providers(
        &self,
        force_codex: bool,
        cancel: &Arc<ActorCancel>,
    ) -> AiUsageCombinedSnapshot {
        let _refresh = self.refresh_gate.lock().await;
        if cancel.is_cancelled() {
            return AiUsageCombinedSnapshot::default();
        }
        let cfg = self.settings.lock().clone();
        let now_sec = unix_now_sec();
        let codex = if cfg.enable_codex {
            let ctx = CodexPollCtx {
                exe_override: cfg.codex_exe_override.as_deref(),
                force_codex,
                now_sec,
            };
            Some(self.poll_codex_async(&ctx, cancel).await)
        } else {
            None
        };
        let claude = if cfg.enable_claude {
            let (usage, bridge) = poll_claude_async(now_sec).await;
            let _ = self.claude_policy.lock().after_minutes(usage.state);
            (Some(usage), bridge)
        } else {
            (None, ClaudeBridgeSetupStatus::default())
        };
        self.publish(codex, claude, cancel)
    }

    fn publish(
        &self,
        codex: Option<AiAccountUsage>,
        claude_pair: (Option<AiAccountUsage>, ClaudeBridgeSetupStatus),
        cancel: &ActorCancel,
    ) -> AiUsageCombinedSnapshot {
        let (claude, claude_bridge) = claude_pair;
        let mut snapshot = self.snapshot.lock();
        if cancel.is_cancelled() {
            return AiUsageCombinedSnapshot::default();
        }
        let alerts = self.collect_alerts(codex.as_ref(), claude.as_ref(), unix_now_sec());
        let combined = AiUsageCombinedSnapshot {
            codex,
            claude,
            alerts,
            claude_bridge,
        };
        *snapshot = combined.clone();
        let _ = self.events.push(M05Event::AiUsageUpdated(combined.clone()));
        combined
    }

    fn collect_alerts(
        &self,
        codex: Option<&AiAccountUsage>,
        claude: Option<&AiAccountUsage>,
        now_sec: i64,
    ) -> Vec<vnotch_core::ai_usage::AiQuotaAlert> {
        let mut alerts = Vec::new();
        let mut tracker = self.tracker.lock();
        if let Some(c) = codex {
            tracker.evaluate_usage(c, now_sec, &mut alerts);
        }
        if let Some(cl) = claude {
            tracker.evaluate_usage(cl, now_sec, &mut alerts);
        }
        alerts
    }

    async fn poll_codex_async(
        &self,
        ctx: &CodexPollCtx<'_>,
        cancel: &Arc<ActorCancel>,
    ) -> AiAccountUsage {
        if !ctx.force_codex {
            let guard = self.codex_state.lock();
            if let Some(ref cached) = guard.cached
                && ctx.now_sec < guard.next_poll_sec
            {
                return cached.clone();
            }
        }
        let exe_owned = ctx.exe_override.map(str::to_owned);
        let usage = fetch_codex_usage_async(exe_owned, ctx.now_sec, cancel).await;
        let mut guard = self.codex_state.lock();
        let mins = i64::from(guard.policy.after_minutes(usage.state));
        guard.next_poll_sec = ctx.now_sec.saturating_add(mins.saturating_mul(60));
        guard.cached = Some(usage.clone());
        usage
    }
}

/// Host behind `AiUsageMonitorHandle`.
pub struct AiUsageMonitorHost {
    inner: Arc<AiUsageInner>,
    cancel: Arc<ActorCancel>,
    worker_abort: Mutex<Option<AbortHandle>>,
}

impl Default for AiUsageMonitorHost {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for AiUsageMonitorHost {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl AiUsageMonitorHost {
    /// Permanently stops background and manual refreshes, including those held by other owners.
    pub fn shutdown(&self) {
        self.cancel.cancel();
        if let Some(abort) = self.worker_abort.lock().take() {
            abort.abort();
        }
        *self.inner.snapshot.lock() = AiUsageCombinedSnapshot::default();
    }

    /// Creates an idle AI usage monitor host without a shared session.
    #[must_use]
    pub fn new() -> Self {
        Self::for_session(0)
    }

    /// Creates an idle AI usage monitor host bound to `session`'s event queue.
    #[must_use]
    pub fn for_session(session: i64) -> Self {
        Self {
            inner: Arc::new(AiUsageInner {
                refresh_gate: tokio::sync::Mutex::new(()),
                settings: Mutex::new(AiUsageMonitorSettings::default()),
                codex_state: Mutex::new(CodexCadenceState::default()),
                claude_policy: Mutex::new(AiUsagePollPolicy::default()),
                tracker: Mutex::new(AiQuotaNotificationsTracker::default()),
                snapshot: Mutex::new(AiUsageCombinedSnapshot::default()),
                events: acquire_m05_session_queue(session),
                wake: Arc::new(Notify::new()),
            }),
            cancel: Arc::new(ActorCancel::new()),
            worker_abort: Mutex::new(None),
        }
    }

    /// Returns the shared session event queue.
    #[must_use]
    pub fn events(&self) -> &Arc<EventQueue<M05Event>> {
        &self.inner.events
    }

    /// Updates monitor settings, resets backoff/cadence counters, and starts or stops the background actor.
    pub fn apply_settings(&self, next: AiUsageMonitorSettings) {
        if self.cancel.is_cancelled() {
            return;
        }
        let active = next.enable_codex || next.enable_claude;
        *self.inner.settings.lock() = next;
        let mut codex = self.inner.codex_state.lock();
        codex.policy.reset();
        codex.next_poll_sec = 0;
        codex.cached = None;
        drop(codex);
        self.inner.claude_policy.lock().reset();
        if active {
            self.try_schedule_restart();
            self.inner.wake.notify_one();
        } else {
            if let Some(abort) = self.worker_abort.lock().take() {
                abort.abort();
            }
            *self.inner.snapshot.lock() = AiUsageCombinedSnapshot::default();
        }
    }

    /// Schedules a cancel-safe `30 s` background poll loop emitting [`M05Event::AiUsageUpdated`].
    pub fn try_schedule_restart(&self) {
        let mut guard = self.worker_abort.lock();
        if guard.is_some() || self.cancel.is_cancelled() {
            return;
        }
        let Ok(rt) = shared_runtime() else {
            return;
        };
        let cancel = Arc::clone(&self.cancel);
        let inner = Arc::clone(&self.inner);
        let handle = rt.spawn(async move {
            run_ai_usage_actor(inner, cancel).await;
        });
        *guard = Some(handle.abort_handle());
    }

    /// Returns the latest combined AI usage snapshot.
    #[must_use]
    pub fn snapshot(&self) -> AiUsageCombinedSnapshot {
        self.inner.snapshot.lock().clone()
    }

    /// Refreshes enabled AI usage providers (`Codex` and/or `Claude`), honoring `force_codex`.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if runtime initialization fails.
    pub fn refresh(&self, force_codex: bool) -> Result<AiUsageCombinedSnapshot, VnCoreError> {
        let rt = shared_runtime()?;
        Ok(rt.block_on(self.inner.refresh_async(force_codex, &self.cancel)))
    }

    /// Performs a Claude bridge operation (`0 = inspect`, `1 = install`, `2 = uninstall`, `3 = read_sample`).
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] on filesystem/reparse error or [`VnCoreError::InvalidArg`] for unknown op.
    pub fn claude_bridge_op(&self, op: u32) -> Result<serde_json::Value, VnCoreError> {
        match op {
            0 => serde_json::to_value(inspect_claude_bridge())
                .map_err(|e| VnCoreError::Failure(e.to_string())),
            1 => serde_json::to_value(install_claude_bridge()?)
                .map_err(|e| VnCoreError::Failure(e.to_string())),
            2 => {
                uninstall_claude_bridge()?;
                Ok(serde_json::json!({ "uninstalled": true }))
            }
            3 => serde_json::to_value(read_claude_bridge_sample(unix_now_sec()))
                .map_err(|e| VnCoreError::Failure(e.to_string())),
            _ => Err(VnCoreError::InvalidArg("unknown claude_bridge_op")),
        }
    }
}

async fn run_ai_usage_actor(inner: Arc<AiUsageInner>, cancel: Arc<ActorCancel>) {
    let notifier = cancel.notifier();
    let wake = Arc::clone(&inner.wake);
    // apply_settings already wakes the actor for the initial refresh.
    let first = tokio::time::Instant::now() + AI_POLL_INTERVAL;
    let mut interval = tokio::time::interval_at(first, AI_POLL_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let stopped = notifier.notified();
        tokio::pin!(stopped);
        let _ = stopped.as_mut().enable();
        if cancel.is_cancelled() {
            break;
        }
        tokio::select! {
            biased;
            () = stopped => break,
            () = wake.notified() => poll_ai_usage_if_enabled(&inner, &cancel).await,
            _ = interval.tick() => poll_ai_usage_if_enabled(&inner, &cancel).await,
        }
    }
}

async fn poll_ai_usage_if_enabled(inner: &Arc<AiUsageInner>, cancel: &Arc<ActorCancel>) {
    let any_enabled = {
        let cfg = inner.settings.lock();
        cfg.enable_codex || cfg.enable_claude
    };
    if !any_enabled {
        return;
    }
    let _ = inner.refresh_async(false, cancel).await;
}

fn unix_now_sec() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

fn claude_settings_path() -> Option<PathBuf> {
    if let Some(cfg_dir) = std::env::var_os("CLAUDE_CONFIG_DIR") {
        let s = cfg_dir.to_string_lossy();
        if !s.trim().is_empty() {
            return Some(PathBuf::from(cfg_dir).join("settings.json"));
        }
    }
    std::env::var_os("USERPROFILE")
        .map(|home| PathBuf::from(home).join(".claude").join("settings.json"))
}

fn claude_bridge_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|local| PathBuf::from(local).join("V-Notch").join("ai-usage"))
}

fn claude_bridge_sample_path() -> Option<PathBuf> {
    claude_bridge_dir().map(|d| d.join("claude.json"))
}

/// Validates that `path` and all existing ancestors contain zero NTFS reparse points.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if any existing ancestor is a reparse point.
pub fn check_ai_usage_path(path: &Path) -> Result<(), VnCoreError> {
    if has_reparse_point(path) {
        return Err(VnCoreError::Failure(
            "Usage files cannot follow symbolic links or junctions.".to_owned(),
        ));
    }
    Ok(())
}

/// Reads a UTF-8 usage/settings file bounded to `max_bytes`, rejecting reparse points.
///
/// # Errors
/// Returns [`VnCoreError::LimitExceeded`] when exceeding `max_bytes` or [`VnCoreError::Failure`] on I/O or reparse error.
pub fn read_ai_usage_file(path: &Path, max_bytes: usize) -> Result<String, VnCoreError> {
    check_ai_usage_path(path)?;
    let meta = std::fs::symlink_metadata(path).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(VnCoreError::Failure(
            "Usage files cannot follow symbolic links or non-files.".to_owned(),
        ));
    }
    let cap_u64 = u64::try_from(max_bytes).unwrap_or(u64::MAX);
    if meta.len() > cap_u64 {
        return Err(VnCoreError::LimitExceeded("Usage file too large."));
    }
    let file = open_file_non_reparse_checked(path, false)?;
    let mut raw = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    file.take(cap_u64.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|e| VnCoreError::Failure(e.to_string()))?;
    if raw.len() > max_bytes {
        return Err(VnCoreError::LimitExceeded("Usage file too large."));
    }
    let text = String::from_utf8(raw).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}

/// Atomically writes UTF-8 `content` to `path` after verifying zero reparse points.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] on reparse violation or filesystem I/O failure.
pub fn write_ai_usage_file_atomic(path: &Path, content: &str) -> Result<(), VnCoreError> {
    atomic_write_checked(path, content.as_bytes())
}

fn backup_claude_settings(settings_path: &Path, original: &str) -> Result<(), VnCoreError> {
    let nonce = csprng_u64()?;
    let file_name = settings_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("settings.json");
    let backup_name = format!("{file_name}.v-notch-backup-{nonce:016x}");
    let backup_path = settings_path.with_file_name(backup_name);
    atomic_write_checked(&backup_path, original.as_bytes())
}

#[derive(Clone, PartialEq, Eq)]
struct FileStamp {
    modified: SystemTime,
    len: u64,
}

struct CachedClaudeBridge {
    data_dir: PathBuf,
    settings_path: PathBuf,
    settings_stamp: FileStamp,
    script_stamp: Option<FileStamp>,
    status: ClaudeBridgeSetupStatus,
}

static CLAUDE_BRIDGE_CACHE: Mutex<Option<CachedClaudeBridge>> = Mutex::new(None);

fn file_stamp(path: &Path) -> Option<FileStamp> {
    if has_reparse_point(path) {
        return None;
    }
    let meta = std::fs::symlink_metadata(path).ok()?;
    (meta.is_file() && !meta.file_type().is_symlink()).then_some(FileStamp {
        modified: meta.modified().ok()?,
        len: meta.len(),
    })
}

fn eq_ignore_crlf(a: &str, b: &str) -> bool {
    a.bytes()
        .filter(|&c| c != b'\r')
        .eq(b.bytes().filter(|&c| c != b'\r'))
}

fn script_matches_embedded(script_path: &Path) -> bool {
    read_ai_usage_file(script_path, MAX_CLAUDE_SETTINGS_BYTES)
        .is_ok_and(|script| eq_ignore_crlf(&script, CLAUDE_STATUSLINE_PS1))
}

/// Inspects Claude bridge state for explicit `(data_dir, settings_path)`.
#[must_use]
pub fn inspect_claude_bridge_at(data_dir: &Path, settings_path: &Path) -> ClaudeBridgeSetupStatus {
    if check_ai_usage_path(settings_path).is_err() || !settings_path.is_file() {
        return ClaudeBridgeSetupStatus::default();
    }
    let script_path = data_dir.join("claude-statusline.ps1");
    let settings_stamp = file_stamp(settings_path);
    let script_stamp = file_stamp(&script_path);
    if let Some(ref s_stamp) = settings_stamp
        && let Some(ref cached) = *CLAUDE_BRIDGE_CACHE.lock()
        && cached.data_dir == data_dir
        && cached.settings_path == settings_path
        && cached.settings_stamp == *s_stamp
        && cached.script_stamp == script_stamp
    {
        return cached.status;
    }
    let Ok(raw) = read_ai_usage_file(settings_path, MAX_CLAUDE_SETTINGS_BYTES) else {
        return ClaudeBridgeSetupStatus::default();
    };
    let clean = strip_jsonc_comments_and_trailing_commas(&raw);
    let expected_cmd = build_claude_bridge_command_utf8(&script_path.to_string_lossy());
    let mut status = inspect_claude_settings_json(Some(&clean), &expected_cmd);
    if status.matches_bridge_command && !status.needs_repair {
        status.needs_repair = !script_matches_embedded(&script_path);
    }
    if let Some(s_stamp) = settings_stamp {
        *CLAUDE_BRIDGE_CACHE.lock() = Some(CachedClaudeBridge {
            data_dir: data_dir.to_path_buf(),
            settings_path: settings_path.to_path_buf(),
            settings_stamp: s_stamp,
            script_stamp,
            status,
        });
    }
    status
}

/// Installs or repairs the Claude bridge for explicit `(data_dir, settings_path)`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] on malformed JSON, [`VnCoreError::LimitExceeded`] on `> 1 MiB` settings, or [`VnCoreError::Failure`] on I/O/reparse failure.
pub fn install_claude_bridge_at(
    data_dir: &Path,
    settings_path: &Path,
) -> Result<ClaudeBridgeSetup, VnCoreError> {
    check_ai_usage_path(settings_path)?;
    let original = if settings_path.exists() {
        Some(read_ai_usage_file(
            settings_path,
            MAX_CLAUDE_SETTINGS_BYTES,
        )?)
    } else {
        None
    };
    let script_path = data_dir.join("claude-statusline.ps1");
    let expected_cmd = build_claude_bridge_command_utf8(&script_path.to_string_lossy());
    let (outcome, maybe_patched) =
        patch_claude_settings_install(original.as_deref(), &expected_cmd)?;
    atomic_write_checked(&script_path, CLAUDE_STATUSLINE_PS1.as_bytes())?;
    if let Some(patched) = maybe_patched {
        if let Some(ref orig_text) = original {
            backup_claude_settings(settings_path, orig_text)?;
        }
        atomic_write_checked(settings_path, patched.as_bytes())?;
    }
    *CLAUDE_BRIDGE_CACHE.lock() = None;
    Ok(outcome)
}

/// Removes the V-Notch `statusLine` entry from explicit `(data_dir, settings_path)` if owned.
///
/// # Errors
/// Returns [`VnCoreError`] on malformed JSON, oversized file, reparse violation, or write failure.
pub fn remove_claude_bridge_at(data_dir: &Path, settings_path: &Path) -> Result<bool, VnCoreError> {
    if !settings_path.exists() {
        return Ok(false);
    }
    let original = read_ai_usage_file(settings_path, MAX_CLAUDE_SETTINGS_BYTES)?;
    let script_path = data_dir.join("claude-statusline.ps1");
    let expected_cmd = build_claude_bridge_command_utf8(&script_path.to_string_lossy());
    let Some(patched) = patch_claude_settings_remove(&original, &expected_cmd)? else {
        return Ok(false);
    };
    backup_claude_settings(settings_path, &original)?;
    atomic_write_checked(settings_path, patched.as_bytes())?;
    *CLAUDE_BRIDGE_CACHE.lock() = None;
    let sample_path = data_dir.join("claude.json");
    check_ai_usage_path(&sample_path)?;
    if sample_path.is_file() {
        let _ = std::fs::remove_file(sample_path);
    }
    Ok(true)
}

/// Inspects `~/.claude/settings.json` and current process environment for Claude bridge readiness.
#[must_use]
pub fn inspect_claude_bridge() -> ClaudeBridgeSetupStatus {
    let (Some(dir), Some(settings)) = (claude_bridge_dir(), claude_settings_path()) else {
        return ClaudeBridgeSetupStatus::default();
    };
    inspect_claude_bridge_at(&dir, &settings)
}

/// Deploys `claude-statusline.ps1` and idempotently patches `~/.claude/settings.json`.
///
/// # Errors
/// Returns [`VnCoreError`] on NTFS reparse violation, JSON error, or filesystem I/O error.
pub fn install_claude_bridge() -> Result<ClaudeBridgeSetup, VnCoreError> {
    let dir = claude_bridge_dir()
        .ok_or_else(|| VnCoreError::Failure("LOCALAPPDATA unavailable".to_owned()))?;
    let settings = claude_settings_path()
        .ok_or_else(|| VnCoreError::Failure("USERPROFILE unavailable".to_owned()))?;
    install_claude_bridge_at(&dir, &settings)
}

/// Removes the V-Notch `statusLine` entry from `~/.claude/settings.json` if owned by V-Notch.
///
/// # Errors
/// Returns [`VnCoreError`] on NTFS reparse violation, JSON error, or filesystem error.
pub fn uninstall_claude_bridge() -> Result<(), VnCoreError> {
    let dir = claude_bridge_dir()
        .ok_or_else(|| VnCoreError::Failure("LOCALAPPDATA unavailable".to_owned()))?;
    let settings = claude_settings_path()
        .ok_or_else(|| VnCoreError::Failure("USERPROFILE unavailable".to_owned()))?;
    let _ = remove_claude_bridge_at(&dir, &settings)?;
    Ok(())
}

async fn poll_claude_async(now_sec: i64) -> (AiAccountUsage, ClaudeBridgeSetupStatus) {
    tokio::task::spawn_blocking(move || {
        let bridge = inspect_claude_bridge();
        let usage = read_claude_bridge_sample_with_status(bridge, now_sec);
        (usage, bridge)
    })
    .await
    .unwrap_or_else(|_| {
        (
            unavailable_usage("Claude", AiUsageState::Waiting, now_sec),
            ClaudeBridgeSetupStatus::default(),
        )
    })
}

fn read_claude_bridge_sample_at(
    path: &Path,
    bridge: ClaudeBridgeSetupStatus,
    now_unix_sec: i64,
) -> AiAccountUsage {
    if bridge.needs_repair {
        return unavailable_usage("Claude", AiUsageState::Waiting, now_unix_sec);
    }
    let Ok(file) = open_file_non_reparse_checked(path, false) else {
        return unavailable_usage("Claude", AiUsageState::Waiting, now_unix_sec);
    };
    let initial_cap = file
        .metadata()
        .ok()
        .and_then(|m| usize::try_from(m.len()).ok())
        .map_or(512, |len| len.min(MAX_CLAUDE_SAMPLE_BYTES));
    let mut bytes = Vec::with_capacity(initial_cap);
    if file
        .take(u64::try_from(MAX_CLAUDE_SAMPLE_BYTES + 1).unwrap_or(8193))
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() > MAX_CLAUDE_SAMPLE_BYTES
    {
        return unavailable_usage("Claude", AiUsageState::Waiting, now_unix_sec);
    }
    parse_claude_sample_json(&bytes, now_unix_sec)
        .unwrap_or_else(|_| unavailable_usage("Claude", AiUsageState::Waiting, now_unix_sec))
}

fn read_claude_bridge_sample_with_status(
    bridge: ClaudeBridgeSetupStatus,
    now_unix_sec: i64,
) -> AiAccountUsage {
    let Some(path) = claude_bridge_sample_path() else {
        return unavailable_usage("Claude", AiUsageState::Waiting, now_unix_sec);
    };
    read_claude_bridge_sample_at(&path, bridge, now_unix_sec)
}

/// Reads and parses `%LOCALAPPDATA%\V-Notch\ai-usage\claude.json` with a strict `8 KiB` cap and `observed_at` freshness check.
#[must_use]
pub fn read_claude_bridge_sample(now_unix_sec: i64) -> AiAccountUsage {
    read_claude_bridge_sample_with_status(inspect_claude_bridge(), now_unix_sec)
}

fn unavailable_usage(provider: &str, state: AiUsageState, now_sec: i64) -> AiAccountUsage {
    AiAccountUsage {
        provider: provider.to_owned(),
        state,
        updated_at_unix_sec: Some(now_sec),
        windows: Vec::new(),
        plan: None,
        account_label: None,
    }
}

/// Resolved Codex CLI executable and optional script argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexLaunchSpec {
    /// Executable path (`codex.exe` or `node.exe`).
    pub exe_path: String,
    /// Optional JS entry script (`codex.js`) when launched via `node.exe`.
    pub script_arg: Option<String>,
}

/// Resolves a configured CLI, PATH executable, desktop/Store install, or npm entry point.
#[must_use]
pub fn find_codex_executable(configured: &str) -> Option<CodexLaunchSpec> {
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        let p = PathBuf::from(trimmed);
        let is_exe = p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
        return (p.is_absolute() && is_exe && p.is_file()).then(|| CodexLaunchSpec {
            exe_path: trimmed.to_owned(),
            script_arg: None,
        });
    }

    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = std::env::split_paths(&path_var)
        .filter(|p| p.is_absolute())
        .collect();

    for dir in &dirs {
        let candidate = dir.join("codex.exe");
        if candidate.is_file() {
            return Some(CodexLaunchSpec {
                exe_path: candidate.to_string_lossy().into_owned(),
                script_arg: None,
            });
        }
    }

    std::env::var_os("LOCALAPPDATA")
        .and_then(|root| find_desktop_codex_exe(Path::new(&root)))
        .or_else(find_store_codex_exe)
        .or_else(|| find_node_codex_spec(&dirs))
}

fn find_desktop_codex_exe(local_app_data: &Path) -> Option<CodexLaunchSpec> {
    if !local_app_data.is_absolute() {
        return None;
    }
    let bin = local_app_data.join("OpenAI").join("Codex").join("bin");
    let direct = bin.join("codex.exe");
    if direct.is_file() {
        return Some(CodexLaunchSpec {
            exe_path: direct.to_string_lossy().into_owned(),
            script_arg: None,
        });
    }

    // Desktop updates use hash-named directories; skip folders without an executable.
    let (_, executable) = std::fs::read_dir(bin)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let candidate = entry.path().join("codex.exe");
            let metadata = candidate.symlink_metadata().ok()?;
            (!metadata.file_type().is_symlink() && metadata.is_file())
                .then(|| (metadata.modified().unwrap_or(UNIX_EPOCH), candidate))
        })
        .max()?;
    Some(CodexLaunchSpec {
        exe_path: executable.to_string_lossy().into_owned(),
        script_arg: None,
    })
}

fn find_store_codex_exe() -> Option<CodexLaunchSpec> {
    let pm = windows::Management::Deployment::PackageManager::new().ok()?;
    let pkgs = pm
        .FindPackagesByUserSecurityIdPackageFamilyName(
            &windows::core::HSTRING::new(),
            &windows::core::HSTRING::from("OpenAI.Codex_2p2nqsd0c76g0"),
        )
        .ok()?;
    for pkg in pkgs {
        if let Ok(path_h) = pkg.InstalledPath() {
            let candidate = PathBuf::from(path_h.to_string_lossy())
                .join("app")
                .join("resources")
                .join("codex.exe");
            if candidate.is_file() {
                return Some(CodexLaunchSpec {
                    exe_path: candidate.to_string_lossy().into_owned(),
                    script_arg: None,
                });
            }
        }
    }
    None
}

fn find_node_codex_spec(dirs: &[PathBuf]) -> Option<CodexLaunchSpec> {
    let node = dirs
        .iter()
        .map(|d| d.join("node.exe"))
        .find(|p| p.is_file())?;
    for dir in dirs {
        let script = dir
            .join("node_modules")
            .join("@openai")
            .join("codex")
            .join("bin")
            .join("codex.js");
        if script.is_file() {
            return Some(CodexLaunchSpec {
                exe_path: node.to_string_lossy().into_owned(),
                script_arg: Some(script.to_string_lossy().into_owned()),
            });
        }
    }
    None
}

async fn fetch_codex_usage_async(
    exe_override: Option<String>,
    now_unix_sec: i64,
    cancel: &Arc<ActorCancel>,
) -> AiAccountUsage {
    let spec_opt = tokio::task::spawn_blocking(move || {
        find_codex_executable(exe_override.as_deref().unwrap_or(""))
    })
    .await
    .ok()
    .flatten();
    let Some(spec) = spec_opt else {
        return unavailable_usage("Codex", AiUsageState::NotInstalled, now_unix_sec);
    };
    let notifier = cancel.notifier();
    let stopped = notifier.notified();
    tokio::pin!(stopped);
    let _ = stopped.as_mut().enable();
    if cancel.is_cancelled() {
        return unavailable_usage("Codex", AiUsageState::Unavailable, now_unix_sec);
    }
    tokio::select! {
        biased;
        () = stopped => {
            unavailable_usage("Codex", AiUsageState::Unavailable, now_unix_sec)
        }
        res = tokio::time::timeout(CODEX_OVERALL_TIMEOUT, query_codex_rpc(&spec, now_unix_sec)) => {
            res.unwrap_or_else(|_| unavailable_usage("Codex", AiUsageState::Unavailable, now_unix_sec))
        }
    }
}

struct CodexPipes {
    child: Child,
    job: Option<KillOnCloseJob>,
    stdin: ChildStdin,
    stdout: ChildStdout,
    stderr: ChildStderr,
}

fn spawn_codex_child(spec: &CodexLaunchSpec) -> Option<CodexPipes> {
    let mut cmd = Command::new(&spec.exe_path);
    if let Some(ref script) = spec.script_arg {
        cmd.arg(script);
    }
    cmd.args(["app-server", "--listen", "stdio://"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn().ok()?;
    let job = KillOnCloseJob::create();
    if let Some(ref j) = job {
        j.assign(child.raw_handle().map(|h| h as HANDLE));
    }
    let stdin = child.stdin.take()?;
    let stdout = child.stdout.take()?;
    let stderr = child.stderr.take()?;
    Some(CodexPipes {
        child,
        job,
        stdin,
        stdout,
        stderr,
    })
}

async fn exchange_codex_rpc<R: AsyncBufRead + Unpin>(
    stdin: &mut ChildStdin,
    reader: &mut R,
    total_read: &mut usize,
    now_unix_sec: i64,
) -> Option<AiAccountUsage> {
    const INIT: &[u8] = concat!(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"clientInfo\":{\"name\":\"V-Notch\",\"version\":\"",
        env!("CARGO_PKG_VERSION"),
        "\"}}}\n"
    )
    .as_bytes();
    const INITED: &[u8] = b"{\"jsonrpc\":\"2.0\",\"method\":\"initialized\",\"params\":{}}\n";
    const ACCT: &[u8] =
        b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"account/read\",\"params\":{}}\n";
    const LIMITS: &[u8] =
        b"{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"account/rateLimits/read\",\"params\":{}}\n";

    stdin.write_all(INIT).await.ok()?;
    let _ = wait_rpc_id(stdin, reader, 1, total_read).await?;
    stdin.write_all(INITED).await.ok()?;
    stdin.write_all(ACCT).await.ok()?;
    let acct_val = wait_rpc_id(stdin, reader, 2, total_read).await?;
    let (acct_state, plan, label) = parse_codex_account_identity(&acct_val);
    if acct_state != AiUsageState::Ready {
        return Some(unavailable_usage("Codex", acct_state, now_unix_sec));
    }
    stdin.write_all(LIMITS).await.ok()?;
    let limits_val = wait_rpc_id(stdin, reader, 3, total_read).await?;
    Some(parse_codex_usage(
        &limits_val,
        now_unix_sec,
        plan.as_deref(),
        label.as_deref(),
    ))
}

async fn query_codex_rpc(spec: &CodexLaunchSpec, now_unix_sec: i64) -> AiAccountUsage {
    let Some(mut pipes) = spawn_codex_child(spec) else {
        return unavailable_usage("Codex", AiUsageState::NotInstalled, now_unix_sec);
    };
    let stderr_task = tokio::spawn(drain_bounded_stderr(pipes.stderr));
    let mut reader = BufReader::new(pipes.stdout);
    let mut total_read = 0usize;
    let res =
        exchange_codex_rpc(&mut pipes.stdin, &mut reader, &mut total_read, now_unix_sec).await;
    let _ = pipes.child.kill().await;
    let _ = tokio::time::timeout(CODEX_STDERR_DRAIN_TIMEOUT, stderr_task).await;
    drop(pipes.job);
    res.unwrap_or_else(|| unavailable_usage("Codex", AiUsageState::Unavailable, now_unix_sec))
}

async fn drain_bounded_stderr(mut stderr: ChildStderr) {
    let mut buf = [0u8; 2048];
    let mut drained = 0usize;
    while drained < MAX_CODEX_LINE_BYTES {
        match stderr.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => drained = drained.saturating_add(n),
        }
    }
}

async fn read_bounded_rpc_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    total_read: &mut usize,
) -> Option<String> {
    let mut line_buf = Vec::with_capacity(4096);
    loop {
        let chunk = reader.fill_buf().await.ok()?;
        if chunk.is_empty() {
            break;
        }
        let newline_pos = chunk.iter().position(|&b| b == b'\n');
        let take_len = newline_pos.map_or(chunk.len(), |p| p + 1);
        let next_total = total_read.saturating_add(take_len);
        if next_total > MAX_CODEX_TOTAL_BYTES
            || line_buf.len().saturating_add(take_len) > MAX_CODEX_LINE_BYTES
        {
            return None;
        }
        line_buf.extend_from_slice(&chunk[..take_len]);
        *total_read = next_total;
        reader.consume(take_len);
        if newline_pos.is_some() {
            break;
        }
    }
    if line_buf.is_empty() {
        return None;
    }
    String::from_utf8(line_buf).ok()
}

async fn wait_rpc_id<R: AsyncBufRead + Unpin>(
    stdin: &mut ChildStdin,
    reader: &mut R,
    expected_id: i32,
    total_read: &mut usize,
) -> Option<serde_json::Value> {
    for _ in 0..128 {
        let Ok(Some(line)) = tokio::time::timeout(
            CODEX_STEP_TIMEOUT,
            read_bounded_rpc_line(reader, total_read),
        )
        .await
        else {
            return None;
        };
        match inspect_codex_rpc_line(line.trim_end(), expected_id).ok()? {
            CodexRpcLineAction::Ignore => {}
            CodexRpcLineAction::ReplyMethodNotFound(id_json) => {
                let reply = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{id_json},\"error\":{{\"code\":-32601,\"message\":\"Method not found\"}}}}\n"
                );
                let _ = stdin.write_all(reply.as_bytes()).await;
            }
            CodexRpcLineAction::ResponseResult(val) => return Some(val),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutdown_cancels_queued_refresh_even_when_a_worker_retains_the_host()
    -> Result<(), VnCoreError> {
        let host = Arc::new(AiUsageMonitorHost::new());
        let worker = Arc::clone(&host);
        shared_runtime()?.block_on(async {
            let _busy = host.inner.refresh_gate.lock().await;
            let refresh = worker.inner.refresh_async(true, &worker.cancel);
            tokio::pin!(refresh);
            tokio::select! {
                biased;
                _ = &mut refresh => panic!("refresh bypassed the active poll"),
                () = tokio::task::yield_now() => {}
            }
            host.shutdown();
            let result = tokio::time::timeout(Duration::from_secs(1), refresh).await;
            assert!(result.is_ok());
        });
        host.shutdown();
        drop(host);
        let snapshot = worker.refresh(true)?;
        assert!(snapshot.codex.is_none() && snapshot.claude.is_none());
        assert_eq!(worker.events().drain_into(&mut Vec::new(), 8), 0);
        Ok(())
    }

    struct DesktopInstall(PathBuf);

    impl DesktopInstall {
        fn new() -> std::io::Result<Self> {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(std::io::Error::other)?
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "vnotch-codex-discovery-{}-{stamp}",
                std::process::id()
            ));
            std::fs::create_dir(&root)?;
            Ok(Self(root))
        }
    }

    impl Drop for DesktopInstall {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn desktop_discovery_handles_versioned_installs_and_incomplete_updates() -> std::io::Result<()>
    {
        let install = DesktopInstall::new()?;
        assert_eq!(find_desktop_codex_exe(&install.0), None);
        assert_eq!(find_desktop_codex_exe(Path::new("relative")), None);

        let bin = install.0.join("OpenAI").join("Codex").join("bin");
        let old = bin.join("ffff-old").join("codex.exe");
        let new = bin.join("0000-new").join("codex.exe");
        std::fs::create_dir_all(bin.join("ffff-old"))?;
        std::fs::create_dir_all(bin.join("0000-new"))?;
        std::fs::create_dir_all(bin.join("incomplete-update"))?;
        std::fs::write(bin.join("incomplete-update").join("codex.cmd"), b"ignored")?;
        std::fs::File::create(&old)?
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000))?;
        std::fs::File::create(&new)?.set_modified(UNIX_EPOCH + Duration::from_hours(500_000))?;
        let spec = |path: &Path| {
            Some(CodexLaunchSpec {
                exe_path: path.to_string_lossy().into_owned(),
                script_arg: None,
            })
        };
        assert_eq!(find_desktop_codex_exe(&install.0), spec(&new));

        std::fs::remove_file(&new)?;
        std::fs::create_dir(&new)?;
        assert_eq!(find_desktop_codex_exe(&install.0), spec(&old));

        let direct = bin.join("codex.exe");
        std::fs::write(&direct, b"test-only")?;
        assert_eq!(find_desktop_codex_exe(&install.0), spec(&direct));
        Ok(())
    }

    #[test]
    fn claude_bridge_inspect_caches_unchanged_files_and_invalidates_on_edit() -> std::io::Result<()>
    {
        let root = DesktopInstall::new()?;
        let data_dir = root.0.join("data");
        let settings_path = root.0.join("settings.json");
        std::fs::create_dir_all(&data_dir)?;

        let _ = install_claude_bridge_at(&data_dir, &settings_path).unwrap();
        assert!(settings_path.is_file());

        let first = inspect_claude_bridge_at(&data_dir, &settings_path);
        assert!(first.matches_bridge_command && !first.needs_repair);

        let second = inspect_claude_bridge_at(&data_dir, &settings_path);
        assert_eq!(second, first);

        let script_path = data_dir.join("claude-statusline.ps1");
        let modified_time = UNIX_EPOCH + Duration::from_hours(500_000);
        std::fs::write(&script_path, b"corrupted")?;
        std::fs::File::options()
            .write(true)
            .open(&script_path)?
            .set_modified(modified_time)?;
        let repaired = inspect_claude_bridge_at(&data_dir, &settings_path);
        assert!(repaired.matches_bridge_command && repaired.needs_repair);
        Ok(())
    }

    #[test]
    fn snapshot_json_defaults_claude_bridge_and_round_trips() -> Result<(), serde_json::Error> {
        let legacy = r#"{"codex":null,"claude":null,"alerts":[]}"#;
        let parsed: AiUsageCombinedSnapshot = serde_json::from_str(legacy)?;
        assert_eq!(parsed.claude_bridge, ClaudeBridgeSetupStatus::default());

        let snapshot = AiUsageCombinedSnapshot {
            claude_bridge: ClaudeBridgeSetupStatus {
                has_settings_file: true,
                has_status_line: true,
                matches_bridge_command: true,
                has_custom_api_endpoint: false,
                needs_repair: true,
            },
            ..Default::default()
        };
        let encoded = serde_json::to_string(&snapshot)?;
        let decoded: AiUsageCombinedSnapshot = serde_json::from_str(&encoded)?;
        assert_eq!(decoded.claude_bridge, snapshot.claude_bridge);
        Ok(())
    }

    #[test]
    fn read_claude_bridge_sample_at_honors_needs_repair_and_size_cap() -> std::io::Result<()> {
        let root = DesktopInstall::new()?;
        let sample = root.0.join("claude.json");
        let now = 1_800_000_000i64;
        let connected = ClaudeBridgeSetupStatus {
            has_settings_file: true,
            has_status_line: true,
            matches_bridge_command: true,
            has_custom_api_endpoint: false,
            needs_repair: false,
        };
        let repair = ClaudeBridgeSetupStatus {
            needs_repair: true,
            ..connected
        };
        assert_eq!(
            read_claude_bridge_sample_at(&sample, connected, now).state,
            AiUsageState::Waiting
        );
        std::fs::write(
            &sample,
            br#"{"observed_at":"2027-01-15T08:00:00Z","rate_limits":{"five_hour":{"used_percentage":25.0,"resets_at":1800010000}}}"#,
        )?;
        let ok = read_claude_bridge_sample_at(&sample, connected, now);
        assert_eq!(ok.state, AiUsageState::Ready);
        assert_eq!(ok.windows.len(), 1);
        assert_eq!(
            read_claude_bridge_sample_at(&sample, repair, now).state,
            AiUsageState::Waiting
        );
        std::fs::write(&sample, vec![b' '; MAX_CLAUDE_SAMPLE_BYTES + 1])?;
        assert_eq!(
            read_claude_bridge_sample_at(&sample, connected, now).state,
            AiUsageState::Waiting
        );
        Ok(())
    }

    #[test]
    fn codex_cache_and_disable_stop_worker_and_block_post_shutdown_apply() -> Result<(), VnCoreError>
    {
        let host = AiUsageMonitorHost::new();
        let cached = AiAccountUsage::with_state("Codex", AiUsageState::Ready);
        host.inner.settings.lock().enable_codex = true;
        {
            let mut state = host.inner.codex_state.lock();
            state.cached = Some(cached);
            state.next_poll_sec = unix_now_sec().saturating_add(600);
        }
        let snap = host.refresh(false)?;
        assert_eq!(
            snap.codex.as_ref().map(|c| c.state),
            Some(AiUsageState::Ready)
        );
        assert!(snap.claude.is_none());

        host.apply_settings(AiUsageMonitorSettings::default());
        assert!(host.worker_abort.lock().is_none());
        assert!(host.snapshot().codex.is_none());
        assert!(host.inner.codex_state.lock().cached.is_none());

        host.shutdown();
        host.apply_settings(AiUsageMonitorSettings {
            enable_codex: true,
            enable_claude: false,
            codex_exe_override: None,
        });
        assert!(host.worker_abort.lock().is_none());
        assert!(!host.inner.settings.lock().enable_codex);
        Ok(())
    }
}
