//! WinRT `UserNotificationListener` host, foreground app activation, and icon resolution/cropping.

use std::collections::VecDeque;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::task::AbortHandle;
use vnotch_core::VnCoreError;
use vnotch_core::notify::{
    BannerMetrics, BannerMetricsInput, BgraImageView, IconCropResult, NotificationEvalInput,
    NotificationEvalResult, NotificationEvalScratch, SeenNotificationRing, compute_banner_metrics,
    compute_icon_crop_bounds, extract_initials,
};
use windows::UI::Notifications::Management::{
    UserNotificationListener, UserNotificationListenerAccessStatus,
};
use windows::UI::Notifications::NotificationKinds;
use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, EnumWindows, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible, SW_RESTORE, SetForegroundWindow, ShowWindow,
};

use super::{
    ActorCancel, M05Event, OwnedWinHandle, acquire_m05_session_queue, from_wide_z, shared_runtime,
};
use crate::events::EventQueue;

const MAX_RECENT_NOTIFICATIONS: usize = 64;
const WINRT_POLL_INTERVAL: Duration = Duration::from_millis(1_100);

struct NotificationInner {
    enabled: AtomicBool,
    ring: Mutex<SeenNotificationRing>,
    scratch: Mutex<NotificationEvalScratch>,
    recent: Mutex<VecDeque<NotificationEvalResult>>,
    events: Arc<EventQueue<M05Event>>,
}

impl NotificationInner {
    fn evaluate_and_format(&self, input: NotificationEvalInput<'_>) -> NotificationEvalResult {
        let mut ring = self.ring.lock();
        let mut scratch = self.scratch.lock();
        let Some(hash) = ring.evaluate_and_format_into(input, &mut scratch) else {
            return NotificationEvalResult::default();
        };
        let res = NotificationEvalResult {
            accepted: true,
            content_hash: hash,
            normalized_app: scratch.app.clone(),
            normalized_title: scratch.title.clone(),
            normalized_body: scratch.body.clone(),
        };
        if self.enabled.load(Ordering::Acquire) {
            let mut recent = self.recent.lock();
            if recent.len() >= MAX_RECENT_NOTIFICATIONS {
                let _ = recent.pop_front();
            }
            recent.push_back(res.clone());
            let _ = self
                .events
                .push(M05Event::AppNotificationReceived(res.clone()));
        }
        res
    }

    fn poll_winrt_notifications(&self) {
        if !self.enabled.load(Ordering::Acquire) {
            return;
        }
        let Ok(listener) = UserNotificationListener::Current() else {
            return;
        };
        if listener.GetAccessStatus() != Ok(UserNotificationListenerAccessStatus::Allowed) {
            return;
        }
        let Ok(async_op) = listener.GetNotificationsAsync(NotificationKinds::Toast) else {
            return;
        };
        let Ok(list) = async_op.join() else {
            return;
        };
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0));
        for notif in list {
            let (id, app_id, app_name) = extract_winrt_notif_meta(&notif);
            let _ = self.evaluate_and_format(NotificationEvalInput {
                notification_id: id,
                creation_unix_ms: now_ms,
                now_unix_ms: now_ms,
                app_id: &app_id,
                app_name: &app_name,
                title: "",
                body: "",
            });
        }
    }
}

/// Host behind `NotificationMonitorHandle`.
pub struct NotificationMonitorHost {
    inner: Arc<NotificationInner>,
    cancel: Arc<ActorCancel>,
    worker_abort: Mutex<Option<AbortHandle>>,
}

impl Default for NotificationMonitorHost {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for NotificationMonitorHost {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(abort) = self.worker_abort.lock().take() {
            abort.abort();
        }
    }
}

impl NotificationMonitorHost {
    /// Creates an inactive notification monitor host without a shared session.
    #[must_use]
    pub fn new() -> Self {
        Self::for_session(0)
    }

    /// Creates an inactive notification monitor host bound to `session`'s event queue.
    #[must_use]
    pub fn for_session(session: i64) -> Self {
        Self {
            inner: Arc::new(NotificationInner {
                enabled: AtomicBool::new(false),
                ring: Mutex::new(SeenNotificationRing::new()),
                scratch: Mutex::new(NotificationEvalScratch::default()),
                recent: Mutex::new(VecDeque::with_capacity(MAX_RECENT_NOTIFICATIONS)),
                events: acquire_m05_session_queue(session),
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

    /// Enables or disables WinRT `UserNotificationListener` ingestion.
    pub fn set_enabled(&self, enabled: bool) {
        self.inner.enabled.store(enabled, Ordering::Release);
        if !enabled {
            self.inner.ring.lock().reset();
            self.inner.recent.lock().clear();
        }
    }

    /// Returns whether ingestion is enabled.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.inner.enabled.load(Ordering::Acquire)
    }

    /// Resets the deduplication ring and recent buffer.
    pub fn reset_state(&self) {
        self.inner.ring.lock().reset();
        self.inner.recent.lock().clear();
    }

    /// Seeds an already-seen OS toast notification ID.
    pub fn seed_existing_id(&self, notification_id: u32, creation_unix_ms: i64) {
        self.inner
            .ring
            .lock()
            .seed_existing_id(notification_id, creation_unix_ms);
    }

    /// Evaluates one notification payload through [`SeenNotificationRing`].
    pub fn evaluate_and_format(&self, input: NotificationEvalInput<'_>) -> NotificationEvalResult {
        self.inner.evaluate_and_format(input)
    }

    /// Polls WinRT `UserNotificationListener` if access is allowed and seeds/ingests toasts.
    pub fn poll_winrt_notifications(&self) {
        self.inner.poll_winrt_notifications();
    }

    /// Schedules a cancel-safe background `1100 ms` `UserNotificationListener` poll loop.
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
            let notifier = cancel.notifier();
            let mut interval = tokio::time::interval(WINRT_POLL_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    () = notifier.notified() => break,
                    _ = interval.tick() => {
                        if inner.enabled.load(Ordering::Acquire) {
                            let inner_clone = Arc::clone(&inner);
                            let _ = tokio::task::spawn_blocking(move || {
                                inner_clone.poll_winrt_notifications();
                            })
                            .await;
                        }
                    }
                }
            }
        });
        *guard = Some(handle.abort_handle());
    }

    /// Attempts to foreground a visible window matching `app_id` or `app_name`.
    #[must_use]
    pub fn try_activate_app(&self, app_id: &str, app_name: &str) -> bool {
        try_activate_app_window(app_id, app_name)
    }

    /// Computes banner dimensions/timing using [`compute_banner_metrics`].
    #[must_use]
    pub fn compute_banner_metrics(input: BannerMetricsInput) -> BannerMetrics {
        compute_banner_metrics(input)
    }
}

fn extract_winrt_notif_meta(
    notif: &windows::UI::Notifications::UserNotification,
) -> (u32, String, String) {
    let id = notif.Id().unwrap_or(0);
    let Ok(app_info) = notif.AppInfo() else {
        return (id, String::new(), String::new());
    };
    let app_id = app_info
        .AppUserModelId()
        .map_or_else(|_| String::new(), |s| s.to_string_lossy());
    let app_name = app_info
        .DisplayInfo()
        .ok()
        .and_then(|d| d.DisplayName().ok())
        .map_or_else(String::new, |s| s.to_string_lossy());
    (id, app_id, app_name)
}

struct ActivateCtx<'a> {
    app_id: &'a str,
    app_name: &'a str,
    matched_hwnd: HWND,
}

/// Searches visible top-level non-cloaked Win32 windows matching `app_id` or `app_name` and activates it.
#[must_use]
pub fn try_activate_app_window(app_id: &str, app_name: &str) -> bool {
    if app_id.trim().is_empty() && app_name.trim().is_empty() {
        return false;
    }
    let mut ctx = ActivateCtx {
        app_id,
        app_name,
        matched_hwnd: ptr::null_mut(),
    };
    // SAFETY: `enum_activate_proc` uses `lparam` synchronously during `EnumWindows`.
    unsafe {
        let _ = EnumWindows(Some(enum_activate_proc), ptr::from_mut(&mut ctx) as LPARAM);
    }
    if ctx.matched_hwnd.is_null() {
        return false;
    }
    foreground_window(ctx.matched_hwnd)
}

unsafe extern "system" fn enum_activate_proc(hwnd: HWND, lparam: LPARAM) -> i32 {
    if lparam == 0 {
        return 0;
    }
    // SAFETY: Caller passes valid `&mut ActivateCtx` for the synchronous `EnumWindows` invocation.
    let ctx = unsafe { &mut *(lparam as *mut ActivateCtx<'_>) };
    // SAFETY: Checks window visibility.
    if unsafe { IsWindowVisible(hwnd) } == 0 {
        return 1;
    }
    let mut cloaked = 0u32;
    // SAFETY: Checks DWM cloaked attribute.
    if unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            ptr::from_mut(&mut cloaked).cast(),
            4,
        )
    } >= 0
        && cloaked != 0
    {
        return 1;
    }
    let mut title_buf = [0u16; 256];
    // SAFETY: `title_buf` holds up to 256 UTF-16 code units.
    let title_len = unsafe { GetWindowTextW(hwnd, title_buf.as_mut_ptr(), 256) };
    let title = usize::try_from(title_len)
        .ok()
        .map_or_else(String::new, |n| {
            String::from_utf16_lossy(&title_buf[..n.min(title_buf.len())])
        });
    let mut pid = 0u32;
    // SAFETY: Reads owning process ID.
    let _ = unsafe { GetWindowThreadProcessId(hwnd, &raw mut pid) };
    let exe_name = query_process_exe_basename(pid);
    if matches_app_window(&title, &exe_name, ctx.app_id, ctx.app_name) {
        ctx.matched_hwnd = hwnd;
        return 0;
    }
    1
}

fn query_process_exe_basename(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    // SAFETY: Opens limited query handle closed via `OwnedWinHandle`.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return String::new();
    }
    let handle = OwnedWinHandle(raw);
    let mut buf = [0u16; 512];
    let mut len = 512u32;
    // SAFETY: `buf` provides `len` writable UTF-16 code units.
    if unsafe { QueryFullProcessImageNameW(handle.0, 0, buf.as_mut_ptr(), &raw mut len) } == 0 {
        return String::new();
    }
    let full = from_wide_z(&buf[..len as usize]);
    full.rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .strip_suffix(".exe")
        .or_else(|| full.rsplit(['\\', '/']).next())
        .unwrap_or("")
        .to_owned()
}

fn matches_app_window(title: &str, exe: &str, app_id: &str, app_name: &str) -> bool {
    if !app_name.is_empty()
        && ((!exe.is_empty() && exe.eq_ignore_ascii_case(app_name))
            || (!title.is_empty()
                && title
                    .to_ascii_lowercase()
                    .contains(&app_name.to_ascii_lowercase())))
    {
        return true;
    }
    !app_id.is_empty()
        && !exe.is_empty()
        && app_id
            .to_ascii_lowercase()
            .contains(&exe.to_ascii_lowercase())
}

fn foreground_window(hwnd: HWND) -> bool {
    // SAFETY: Reads owning thread ID of `hwnd` and current thread ID.
    let target_tid = unsafe { GetWindowThreadProcessId(hwnd, ptr::null_mut()) };
    // SAFETY: `GetCurrentThreadId` has no preconditions.
    let current_tid = unsafe { GetCurrentThreadId() };
    let attached = if target_tid != 0 && target_tid != current_tid {
        // SAFETY: Attaches thread input queues temporarily so `SetForegroundWindow` succeeds.
        unsafe { AttachThreadInput(current_tid, target_tid, 1) != 0 }
    } else {
        false
    };
    // SAFETY: Grants foreground activation permission and restores/focuses `hwnd`.
    unsafe {
        let _ = AllowSetForegroundWindow(u32::MAX);
        let _ = ShowWindow(hwnd, SW_RESTORE);
    }
    // SAFETY: Attempts to bring `hwnd` to foreground.
    let ok = unsafe { SetForegroundWindow(hwnd) != 0 };
    if attached {
        // SAFETY: Balanced detach matching prior `AttachThreadInput`.
        unsafe {
            let _ = AttachThreadInput(current_tid, target_tid, 0);
        }
    }
    ok
}

/// Icon source resolution summary returned by `vn_appnotify_resolve_app_icon_source`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppIconSourceResult {
    /// Resolution mode (`0 = initials`, `1 = file_path`).
    pub mode: i32,
    /// Resolved icon path or monogram initials.
    pub value: String,
}

/// Resolves an application's icon path or fallback monogram initials.
#[must_use]
pub fn resolve_app_icon_source(app_id: &str, app_name: &str, title: &str) -> AppIconSourceResult {
    if !app_id.is_empty() && std::path::Path::new(app_id).is_file() {
        return AppIconSourceResult {
            mode: 1,
            value: app_id.to_owned(),
        };
    }
    AppIconSourceResult {
        mode: 0,
        value: extract_initials(title, app_name),
    }
}

/// Computes icon crop bounds for a BGRA8 image buffer via [`compute_icon_crop_bounds`].
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] on invalid dimensions, stride, or slice bounds.
pub fn crop_icon_bounds(
    view: BgraImageView<'_>,
    alpha_threshold: u8,
) -> Result<IconCropResult, VnCoreError> {
    compute_icon_crop_bounds(view, alpha_threshold)
}
