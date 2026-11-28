//! Tokio `codex app-server` + Win32 Job Object host, Claude bridge JSONC/files, and quota alert/preview IPC.

use std::path::PathBuf;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::task::AbortHandle;
use vnotch_core::VnCoreError;
use vnotch_core::ai_usage::{
    AiAccountUsage, AiQuotaAlert, AiQuotaNotificationsTracker, AiUsagePollPolicy, AiUsageState,
    CLAUDE_STATUSLINE_PS1, ClaudeBridgeSetup, ClaudeBridgeSetupStatus, CodexRpcLineAction,
    build_claude_bridge_command_utf8, inspect_claude_settings_json, inspect_codex_rpc_line,
    parse_codex_account_identity, parse_codex_usage, patch_claude_settings_install,
    patch_claude_settings_remove, strip_jsonc_comments_and_trailing_commas,
};
use windows_sys::Win32::Foundation::{HANDLE, HWND, LPARAM, WPARAM};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, IsWindow, RegisterWindowMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
};

use super::{
    ActorCancel, OwnedWinHandle, atomic_write_checked, has_reparse_point, shared_runtime,
    to_wide_null,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CODEX_OVERALL_TIMEOUT: Duration = Duration::from_secs(10);
const CODEX_STEP_TIMEOUT: Duration = Duration::from_secs(5);
const PREVIEW_WINDOW_MSG: &str = "VNotch.AiQuotaPreview";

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
}

/// Registers the WPF/Win32 target window handle for AI quota preview notifications.
pub fn register_ai_preview_hwnd(hwnd: isize) {
    REGISTERED_PREVIEW_HWND.store(hwnd, Ordering::Release);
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
    let wparam: WPARAM = usize::try_from(provider.max(0)).unwrap_or(0);
    let lparam: LPARAM = isize::try_from(threshold_percent).unwrap_or(0);
    // SAFETY: `SendMessageTimeoutW` uses `SMTO_ABORTIFHUNG` with `250 ms` timeout so hung windows cannot deadlock callers.
    unsafe {
        SendMessageTimeoutW(
            target,
            msg_id,
            wparam,
            lparam,
            SMTO_ABORTIFHUNG,
            250,
            &raw mut result,
        ) != 0
    }
}

/// Host behind `AiUsageMonitorHandle`.
pub struct AiUsageMonitorHost {
    settings: Mutex<AiUsageMonitorSettings>,
    codex_policy: Mutex<AiUsagePollPolicy>,
    claude_policy: Mutex<AiUsagePollPolicy>,
    tracker: Mutex<AiQuotaNotificationsTracker>,
    snapshot: Mutex<AiUsageCombinedSnapshot>,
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
        self.cancel.cancel();
        if let Some(abort) = self.worker_abort.lock().take() {
            abort.abort();
        }
    }
}

impl AiUsageMonitorHost {
    /// Creates an idle AI usage monitor host.
    #[must_use]
    pub fn new() -> Self {
        Self {
            settings: Mutex::new(AiUsageMonitorSettings::default()),
            codex_policy: Mutex::new(AiUsagePollPolicy::default()),
            claude_policy: Mutex::new(AiUsagePollPolicy::default()),
            tracker: Mutex::new(AiQuotaNotificationsTracker::default()),
            snapshot: Mutex::new(AiUsageCombinedSnapshot::default()),
            cancel: Arc::new(ActorCancel::new()),
            worker_abort: Mutex::new(None),
        }
    }

    /// Updates monitor settings and resets failure backoff counters.
    pub fn apply_settings(&self, next: AiUsageMonitorSettings) {
        *self.settings.lock() = next;
        self.codex_policy.lock().reset();
        self.claude_policy.lock().reset();
    }

    /// Schedules a cancel-safe background poll timer loop.
    pub fn try_schedule_restart(&self) {
        let mut guard = self.worker_abort.lock();
        if guard.is_some() || self.cancel.is_cancelled() {
            return;
        }
        let Ok(rt) = shared_runtime() else {
            return;
        };
        let cancel = Arc::clone(&self.cancel);
        let handle = rt.spawn(async move {
            let notifier = cancel.notifier();
            tokio::select! {
                () = notifier.notified() => {}
                () = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
        });
        *guard = Some(handle.abort_handle());
    }

    /// Returns the latest combined AI usage snapshot.
    #[must_use]
    pub fn snapshot(&self) -> AiUsageCombinedSnapshot {
        self.snapshot.lock().clone()
    }

    /// Refreshes enabled AI usage providers (`Codex` and/or `Claude`).
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if runtime initialization fails.
    pub fn refresh(&self) -> Result<AiUsageCombinedSnapshot, VnCoreError> {
        let cfg = self.settings.lock().clone();
        let now_sec = unix_now_sec();
        let codex = if cfg.enable_codex {
            let usage = fetch_codex_usage(cfg.codex_exe_override.as_deref(), now_sec, &self.cancel);
            let _ = self.codex_policy.lock().after_minutes(usage.state);
            Some(usage)
        } else {
            None
        };
        let claude = if cfg.enable_claude {
            let usage = read_claude_bridge_sample(now_sec);
            let _ = self.claude_policy.lock().after_minutes(usage.state);
            Some(usage)
        } else {
            None
        };

        let mut alerts = Vec::new();
        {
            let mut tracker = self.tracker.lock();
            if let Some(ref c) = codex {
                tracker.evaluate_usage(c, now_sec, &mut alerts);
            }
            if let Some(ref cl) = claude {
                tracker.evaluate_usage(cl, now_sec, &mut alerts);
            }
        }
        let combined = AiUsageCombinedSnapshot {
            codex,
            claude,
            alerts,
        };
        *self.snapshot.lock() = combined.clone();
        Ok(combined)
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

fn unix_now_sec() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

fn claude_settings_path() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .map(|home| PathBuf::from(home).join(".claude").join("settings.json"))
}

fn claude_bridge_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|local| PathBuf::from(local).join("V-Notch").join("ai-usage"))
}

fn claude_bridge_script_path() -> Option<PathBuf> {
    claude_bridge_dir().map(|d| d.join("claude-statusline.ps1"))
}

fn claude_bridge_sample_path() -> Option<PathBuf> {
    claude_bridge_dir().map(|d| d.join("claude.json"))
}

fn read_claude_settings_json() -> (bool, Option<String>) {
    let Some(path) = claude_settings_path() else {
        return (false, None);
    };
    if !path.is_file() || has_reparse_point(&path) {
        return (false, None);
    }
    match std::fs::read_to_string(&path) {
        Ok(raw) => (true, Some(strip_jsonc_comments_and_trailing_commas(&raw))),
        Err(_) => (false, None),
    }
}

/// Inspects `~/.claude/settings.json` and current process environment for Claude bridge readiness.
#[must_use]
pub fn inspect_claude_bridge() -> ClaudeBridgeSetupStatus {
    let (exists, clean_json) = read_claude_settings_json();
    let script_path =
        claude_bridge_script_path().map_or_default(|p| p.to_string_lossy().into_owned());
    let expected_cmd = build_claude_bridge_command_utf8(&script_path);
    let mut status = inspect_claude_settings_json(clean_json.as_deref(), &expected_cmd);
    status.has_settings_file = exists;
    status
}

/// Deploys `claude-statusline.ps1` and idempotently patches `~/.claude/settings.json`.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] on NTFS reparse violation or filesystem I/O error.
pub fn install_claude_bridge() -> Result<ClaudeBridgeSetup, VnCoreError> {
    let script_path = claude_bridge_script_path()
        .ok_or_else(|| VnCoreError::Failure("LOCALAPPDATA unavailable".to_owned()))?;
    atomic_write_checked(&script_path, CLAUDE_STATUSLINE_PS1.as_bytes())?;

    let settings_path = claude_settings_path()
        .ok_or_else(|| VnCoreError::Failure("USERPROFILE unavailable".to_owned()))?;
    let (_, existing) = read_claude_settings_json();
    let expected_cmd = build_claude_bridge_command_utf8(&script_path.to_string_lossy());
    let (outcome, maybe_patched) =
        patch_claude_settings_install(existing.as_deref(), &expected_cmd)?;
    if let Some(patched) = maybe_patched {
        atomic_write_checked(&settings_path, patched.as_bytes())?;
    }
    Ok(outcome)
}

/// Removes the V-Notch `statusLine` entry from `~/.claude/settings.json` if owned by V-Notch.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] on NTFS reparse violation or filesystem error.
pub fn uninstall_claude_bridge() -> Result<(), VnCoreError> {
    let settings_path = claude_settings_path()
        .ok_or_else(|| VnCoreError::Failure("USERPROFILE unavailable".to_owned()))?;
    let (exists, existing) = read_claude_settings_json();
    if !exists {
        return Ok(());
    }
    let script_path =
        claude_bridge_script_path().map_or_default(|p| p.to_string_lossy().into_owned());
    let expected_cmd = build_claude_bridge_command_utf8(&script_path);
    if let Some(patched) =
        patch_claude_settings_remove(existing.as_deref().unwrap_or(""), &expected_cmd)?
    {
        atomic_write_checked(&settings_path, patched.as_bytes())?;
    }
    Ok(())
}

/// Reads and parses `%LOCALAPPDATA%\V-Notch\ai-usage\claude.json`.
#[must_use]
pub fn read_claude_bridge_sample(now_unix_sec: i64) -> AiAccountUsage {
    let Some(path) = claude_bridge_sample_path() else {
        return unavailable_usage("Claude", AiUsageState::Waiting, now_unix_sec);
    };
    if !path.is_file() || has_reparse_point(&path) {
        return unavailable_usage("Claude", AiUsageState::Waiting, now_unix_sec);
    }
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return unavailable_usage("Claude", AiUsageState::Waiting, now_unix_sec);
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return unavailable_usage("Claude", AiUsageState::Waiting, now_unix_sec);
    };
    vnotch_core::ai_usage::parse_claude_usage(&val, now_unix_sec)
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

fn fetch_codex_usage(
    exe_override: Option<&str>,
    now_unix_sec: i64,
    cancel: &Arc<ActorCancel>,
) -> AiAccountUsage {
    let exe = exe_override.unwrap_or("codex");
    let Ok(rt) = shared_runtime() else {
        return unavailable_usage("Codex", AiUsageState::Unavailable, now_unix_sec);
    };
    let cancel_clone = Arc::clone(cancel);
    let exe_owned = exe.to_owned();
    rt.block_on(async move {
        let notifier = cancel_clone.notifier();
        tokio::select! {
            () = notifier.notified() => {
                unavailable_usage("Codex", AiUsageState::Unavailable, now_unix_sec)
            }
            res = tokio::time::timeout(CODEX_OVERALL_TIMEOUT, query_codex_rpc(&exe_owned, now_unix_sec)) => {
                res.unwrap_or_else(|_| unavailable_usage("Codex", AiUsageState::Unavailable, now_unix_sec))
            }
        }
    })
}

fn spawn_codex_child(
    exe: &str,
) -> Option<(Child, Option<KillOnCloseJob>, ChildStdin, ChildStdout)> {
    let mut cmd = Command::new(exe);
    cmd.arg("app-server")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn().ok()?;
    let job = KillOnCloseJob::create();
    if let Some(ref j) = job {
        j.assign(child.raw_handle().map(|h| h as HANDLE));
    }
    let stdin = child.stdin.take()?;
    let stdout = child.stdout.take()?;
    Some((child, job, stdin, stdout))
}

async fn exchange_codex_rpc(
    stdin: &mut ChildStdin,
    lines: &mut tokio::io::Lines<BufReader<ChildStdout>>,
    now_unix_sec: i64,
) -> Option<AiAccountUsage> {
    const INIT: &[u8] = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"clientInfo\":{\"name\":\"V-Notch\",\"version\":\"2.4.2\"}}}\n";
    const INITED: &[u8] = b"{\"jsonrpc\":\"2.0\",\"method\":\"initialized\",\"params\":{}}\n";
    const ACCT: &[u8] =
        b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"account/read\",\"params\":{}}\n";
    const LIMITS: &[u8] =
        b"{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"account/rateLimits/read\",\"params\":{}}\n";

    stdin.write_all(INIT).await.ok()?;
    let _ = wait_rpc_id(stdin, lines, 1).await?;
    stdin.write_all(INITED).await.ok()?;
    stdin.write_all(ACCT).await.ok()?;
    let acct_val = wait_rpc_id(stdin, lines, 2).await?;
    let (acct_state, plan, label) = parse_codex_account_identity(&acct_val);
    if acct_state != AiUsageState::Ready {
        return Some(unavailable_usage("Codex", acct_state, now_unix_sec));
    }
    stdin.write_all(LIMITS).await.ok()?;
    let limits_val = wait_rpc_id(stdin, lines, 3).await?;
    Some(parse_codex_usage(
        &limits_val,
        now_unix_sec,
        plan.as_deref(),
        label.as_deref(),
    ))
}

async fn query_codex_rpc(exe: &str, now_unix_sec: i64) -> AiAccountUsage {
    let Some((mut child, job, mut stdin, stdout)) = spawn_codex_child(exe) else {
        return unavailable_usage("Codex", AiUsageState::NotInstalled, now_unix_sec);
    };
    let mut lines = BufReader::new(stdout).lines();
    let res = exchange_codex_rpc(&mut stdin, &mut lines, now_unix_sec).await;
    let _ = child.kill().await;
    drop(job);
    res.unwrap_or_else(|| unavailable_usage("Codex", AiUsageState::Unavailable, now_unix_sec))
}

async fn wait_rpc_id(
    stdin: &mut ChildStdin,
    lines: &mut tokio::io::Lines<BufReader<ChildStdout>>,
    expected_id: i32,
) -> Option<serde_json::Value> {
    for _ in 0..64 {
        let Ok(Ok(Some(line))) = tokio::time::timeout(CODEX_STEP_TIMEOUT, lines.next_line()).await
        else {
            return None;
        };
        match inspect_codex_rpc_line(&line, expected_id).ok()? {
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
