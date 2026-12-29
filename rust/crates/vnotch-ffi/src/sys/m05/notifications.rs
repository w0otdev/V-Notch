//! WinRT `UserNotificationListener` host, foreground app activation, and icon resolution/cropping.

use std::collections::VecDeque;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use tokio::task::AbortHandle;
use vnotch_core::notify::{
    BannerMetrics, BannerMetricsInput, NotificationEvalInput, NotificationEvalResult,
    NotificationEvalScratch, SeenNotificationRing, compute_banner_metrics, extract_initials,
};
use windows::ApplicationModel::AppInfo;
use windows::Foundation::{Size, TypedEventHandler};
use windows::Storage::Streams::DataReader;
use windows::UI::Notifications::Management::{
    UserNotificationListener, UserNotificationListenerAccessStatus,
};
use windows::UI::Notifications::{
    KnownNotificationBindings, NotificationKinds, UserNotification,
    UserNotificationChangedEventArgs, UserNotificationChangedKind,
};
use windows::core::{HSTRING, Ref};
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
const WINRT_PUSH_FALLBACK_INTERVAL: Duration = Duration::from_secs(30);
const WINRT_EPOCH_TO_UNIX_100NS: i64 = 116_444_736_000_000_000;

/// Enriched toast event payload delivered over `M05Event::AppNotificationReceived`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppNotificationEventPayload {
    /// OS notification identifier.
    pub notification_id: u32,
    /// Notification creation timestamp in Unix milliseconds.
    pub creation_unix_ms: i64,
    /// Application User Model ID or executable path.
    pub app_id: String,
    /// Normalized application display name.
    pub normalized_app: String,
    /// Toast title with normalized line breaks.
    pub normalized_title: String,
    /// Toast body with normalized line breaks.
    pub normalized_body: String,
}

struct NotificationInner {
    enabled: AtomicBool,
    seeded: AtomicBool,
    access_requested: AtomicBool,
    ring: Mutex<SeenNotificationRing>,
    scratch: Mutex<NotificationEvalScratch>,
    recent: Mutex<VecDeque<NotificationEvalResult>>,
    events: Arc<EventQueue<M05Event>>,
    wake: Arc<Notify>,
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
            self.push_accepted_event(input, &res);
        }
        res
    }

    fn push_accepted_event(&self, input: NotificationEvalInput<'_>, res: &NotificationEvalResult) {
        let mut recent = self.recent.lock();
        if recent.len() >= MAX_RECENT_NOTIFICATIONS {
            let _ = recent.pop_front();
        }
        recent.push_back(res.clone());
        drop(recent);
        let _ = self.events.push(M05Event::AppNotificationReceived(
            AppNotificationEventPayload {
                notification_id: input.notification_id,
                creation_unix_ms: input.creation_unix_ms,
                app_id: input.app_id.to_owned(),
                normalized_app: res.normalized_app.clone(),
                normalized_title: res.normalized_title.clone(),
                normalized_body: res.normalized_body.clone(),
            },
        ));
    }

    fn seed_winrt_toasts(&self, toasts: impl IntoIterator<Item = UserNotification>, now_ms: i64) {
        let mut ring = self.ring.lock();
        for notif in toasts {
            let id = notif.Id().unwrap_or(0);
            let created_ms = extract_winrt_creation_ms(&notif, now_ms);
            ring.seed_existing_id(id, created_ms);
        }
    }

    async fn ensure_winrt_listener(&self) -> Option<UserNotificationListener> {
        let listener = UserNotificationListener::Current().ok()?;
        if !self.access_requested.load(Ordering::Acquire) {
            let op = listener.RequestAccessAsync().ok()?;
            if await_notification(op.clone(), || {
                let _ = op.Cancel();
            })
            .await?
            .is_err()
            {
                return None;
            }
            self.access_requested.store(true, Ordering::Release);
        }
        (listener.GetAccessStatus() == Ok(UserNotificationListenerAccessStatus::Allowed))
            .then_some(listener)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Hold the poll permit through notification publication"
    )]
    async fn poll_winrt_notifications(&self) {
        static POLL: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        let Ok(_permit) = POLL.try_acquire() else {
            return;
        };
        if crate::sys::webcam::devices::WinRtMtaGuard::ensure_thread().is_err() {
            return;
        }
        if !self.enabled.load(Ordering::Acquire) {
            return;
        }
        let Some(listener) = self.ensure_winrt_listener().await else {
            return;
        };
        let Ok(op) = listener.GetNotificationsAsync(NotificationKinds::Toast) else {
            return;
        };
        let Some(Ok(list)) = await_notification(op.clone(), || {
            let _ = op.Cancel();
        })
        .await
        else {
            return;
        };
        if !self.enabled.load(Ordering::Acquire) {
            return;
        }
        let now_ms = unix_now_ms();
        if !self.seeded.swap(true, Ordering::AcqRel) {
            self.seed_winrt_toasts(list, now_ms);
            return;
        }
        for notif in list {
            self.process_winrt_toast(&notif, now_ms);
        }
    }

    fn process_winrt_toast(&self, notif: &UserNotification, now_ms: i64) {
        let Ok(id) = notif.Id() else {
            return;
        };
        if self.ring.lock().contains_id(id) {
            return;
        }
        if let Some(d) = extract_winrt_notif(notif, id, now_ms) {
            let _ = self.evaluate_and_format(NotificationEvalInput {
                notification_id: d.id,
                creation_unix_ms: d.creation_ms,
                now_unix_ms: now_ms,
                app_id: &d.app_id,
                app_name: &d.app_name,
                title: &d.title,
                body: &d.body,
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
                seeded: AtomicBool::new(false),
                access_requested: AtomicBool::new(false),
                ring: Mutex::new(SeenNotificationRing::new()),
                scratch: Mutex::new(NotificationEvalScratch::default()),
                recent: Mutex::new(VecDeque::new()),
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

    /// Enables or disables WinRT `UserNotificationListener` ingestion.
    pub fn set_enabled(&self, enabled: bool) {
        let prev = self.inner.enabled.swap(enabled, Ordering::AcqRel);
        if enabled {
            self.try_schedule_restart();
            if !prev {
                self.inner.wake.notify_one();
            }
        } else {
            // Dropping the actor also removes its WinRT NotificationChanged handler.
            if let Some(worker) = self.worker_abort.lock().take() {
                worker.abort();
            }
            self.reset_state();
        }
    }

    /// Returns whether ingestion is enabled.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.inner.enabled.load(Ordering::Acquire)
    }

    /// Resets the deduplication ring, startup seed flag, and recent buffer.
    pub fn reset_state(&self) {
        self.inner.seeded.store(false, Ordering::Release);
        self.inner.ring.lock().reset();
        let mut recent = self.inner.recent.lock();
        recent.clear();
        recent.shrink_to_fit();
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
        if tokio::runtime::Handle::try_current().is_ok() {
            self.inner.wake.notify_one();
        } else if let Ok(rt) = shared_runtime() {
            rt.block_on(self.inner.poll_winrt_notifications());
        }
    }

    /// Schedules a cancel-safe background `1100 ms` `UserNotificationListener` poll loop.
    pub fn try_schedule_restart(&self) {
        let mut guard = self.worker_abort.lock();
        if !self.is_enabled() || guard.is_some() || self.cancel.is_cancelled() {
            return;
        }
        let Ok(rt) = shared_runtime() else {
            return;
        };
        let cancel = Arc::clone(&self.cancel);
        let inner = Arc::clone(&self.inner);
        let handle = rt.spawn(async move {
            run_winrt_notify_actor(inner, cancel).await;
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

struct NotifyListenerGuard {
    listener: UserNotificationListener,
    token: i64,
}

impl Drop for NotifyListenerGuard {
    fn drop(&mut self) {
        let _ = self.listener.RemoveNotificationChanged(self.token);
    }
}

fn try_attach_notification_changed(wake: &Arc<Notify>) -> Option<NotifyListenerGuard> {
    let listener = UserNotificationListener::Current().ok()?;
    let wake_cb = Arc::clone(wake);
    let token = listener
        .NotificationChanged(&TypedEventHandler::<
            UserNotificationListener,
            UserNotificationChangedEventArgs,
        >::new(
            move |_, args: Ref<'_, UserNotificationChangedEventArgs>| {
                if args.as_ref().and_then(|a| a.ChangeKind().ok())
                    == Some(UserNotificationChangedKind::Added)
                {
                    wake_cb.notify_one();
                }
                Ok(())
            },
        ))
        .ok()?;
    Some(NotifyListenerGuard { listener, token })
}

async fn run_winrt_notify_actor(inner: Arc<NotificationInner>, cancel: Arc<ActorCancel>) {
    let notifier = cancel.notifier();
    let wake = Arc::clone(&inner.wake);
    poll_winrt_if_enabled(&inner).await;
    let push_guard = try_attach_notification_changed(&wake);
    let poll_period = if push_guard.is_some() {
        WINRT_PUSH_FALLBACK_INTERVAL
    } else {
        WINRT_POLL_INTERVAL
    };
    let mut interval = tokio::time::interval(poll_period);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            () = notifier.notified() => break,
            () = wake.notified() => poll_winrt_if_enabled(&inner).await,
            _ = interval.tick() => poll_winrt_if_enabled(&inner).await,
        }
    }
}

async fn poll_winrt_if_enabled(inner: &Arc<NotificationInner>) {
    if !inner.enabled.load(Ordering::Acquire) {
        return;
    }
    inner.poll_winrt_notifications().await;
}

async fn await_notification<F: std::future::IntoFuture>(
    operation: F,
    cancel: impl FnOnce(),
) -> Option<F::Output> {
    struct CancelOnDrop<C: FnOnce()>(Option<C>);
    impl<C: FnOnce()> Drop for CancelOnDrop<C> {
        fn drop(&mut self) {
            if let Some(cancel) = self.0.take() {
                cancel();
            }
        }
    }
    let mut guard = CancelOnDrop(Some(cancel));
    let result = tokio::time::timeout(Duration::from_secs(10), operation)
        .await
        .ok()?;
    guard.0 = None;
    Some(result)
}

struct WinRtToastData {
    id: u32,
    creation_ms: i64,
    app_id: String,
    app_name: String,
    title: String,
    body: String,
}

fn unix_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0))
}

/// Converts a WinRT `Windows.Foundation.DateTime.UniversalTime` (100ns since 1601) to Unix ms.
#[must_use]
pub const fn winrt_datetime_to_unix_ms(universal_time: i64) -> i64 {
    universal_time.saturating_sub(WINRT_EPOCH_TO_UNIX_100NS) / 10_000
}

/// Uses the first toast text element as the title and the remaining elements as the body.
#[must_use]
pub fn join_toast_text_elements(texts: &[&str]) -> (String, String) {
    let Some((&title, lines)) = texts.split_first() else {
        return (String::new(), String::new());
    };
    let mut body = String::new();
    for &line in lines.iter().filter(|line| !line.is_empty()) {
        if !body.is_empty() {
            body.push('\n');
        }
        body.push_str(line);
    }
    (title.to_owned(), body)
}

fn extract_winrt_creation_ms(notif: &UserNotification, fallback_ms: i64) -> i64 {
    notif.CreationTime().ok().map_or(fallback_ms, |dt| {
        winrt_datetime_to_unix_ms(dt.UniversalTime)
    })
}

fn extract_winrt_notif(
    notif: &UserNotification,
    id: u32,
    fallback_ms: i64,
) -> Option<WinRtToastData> {
    let creation_ms = extract_winrt_creation_ms(notif, fallback_ms);
    let (app_id, app_name) = extract_winrt_app_info(notif);
    let (title, body) = extract_winrt_toast_text(notif)?;
    Some(WinRtToastData {
        id,
        creation_ms,
        app_id,
        app_name,
        title,
        body,
    })
}

fn extract_winrt_app_info(notif: &UserNotification) -> (String, String) {
    let Ok(app_info) = notif.AppInfo() else {
        return (String::new(), String::new());
    };
    let app_id = app_info
        .AppUserModelId()
        .map_or_else(|_| String::new(), |s| s.to_string_lossy());
    let app_name = app_info
        .DisplayInfo()
        .ok()
        .and_then(|d| d.DisplayName().ok())
        .map_or_else(String::new, |s| s.to_string_lossy());
    (app_id, app_name)
}

fn extract_winrt_toast_text(notif: &UserNotification) -> Option<(String, String)> {
    let n = notif.Notification().ok()?;
    let visual = n.Visual().ok()?;
    let toast_generic = KnownNotificationBindings::ToastGeneric().ok()?;
    let Ok(binding) = visual.GetBinding(&toast_generic) else {
        return Some((String::new(), String::new()));
    };
    let texts = binding.GetTextElements().ok()?;
    let count = texts.Size().ok()?;
    let mut owned = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
    for idx in 0..count {
        let line = texts
            .GetAt(idx)
            .ok()
            .and_then(|t| t.Text().ok())
            .map_or_else(String::new, |s| s.to_string_lossy());
        owned.push(line);
    }
    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    Some(join_toast_text_elements(&refs))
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

fn contains_ascii_icase(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}

fn matches_app_window(title: &str, exe: &str, app_id: &str, app_name: &str) -> bool {
    if !app_name.is_empty()
        && ((!exe.is_empty() && exe.eq_ignore_ascii_case(app_name))
            || (!title.is_empty() && contains_ascii_icase(title, app_name)))
    {
        return true;
    }
    !app_id.is_empty() && !exe.is_empty() && contains_ascii_icase(app_id, exe)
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

/// Reads packaged/AUMID `64x64` logo stream bytes via WinRT `AppInfo::GetFromAppUserModelId`.
#[must_use]
pub fn read_aumid_logo_bytes(aumid: &str) -> Vec<u8> {
    if aumid.trim().is_empty() {
        return Vec::new();
    }
    try_read_aumid_logo(aumid).unwrap_or_default()
}

fn try_read_aumid_logo(aumid: &str) -> Option<Vec<u8>> {
    let app = AppInfo::GetFromAppUserModelId(&HSTRING::from(aumid)).ok()?;
    let display = app.DisplayInfo().ok()?;
    let stream_ref = display
        .GetLogo(Size {
            Width: 64.0,
            Height: 64.0,
        })
        .ok()?;
    let stream = stream_ref.OpenReadAsync().ok()?.join().ok()?;
    let size_u64 = stream.Size().ok()?;
    if size_u64 == 0 || size_u64 > 2 * 1024 * 1024 {
        return None;
    }
    let len = u32::try_from(size_u64).ok()?;
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    let loaded = reader.LoadAsync(len).ok()?.join().ok()?;
    let mut buf = vec![0u8; usize::try_from(loaded).ok()?];
    reader.ReadBytes(&mut buf).ok()?;
    Some(buf)
}

#[cfg(all(test, not(miri)))]
mod tests {
    use super::*;

    #[test]
    fn cancelling_in_flight_poll_requests_cancel() {
        let cancelled = AtomicBool::new(false);
        {
            let mut op = std::pin::pin!(await_notification(std::future::pending::<()>(), || {
                cancelled.store(true, Ordering::Release);
            },));
            shared_runtime().unwrap().block_on(async {
                tokio::select! {
                    biased;
                    _ = &mut op => panic!("unexpected completion"),
                    () = std::future::ready(()) => {}
                }
            });
        }
        assert!(cancelled.load(Ordering::Acquire));
    }

    #[test]
    fn disabled_monitor_releases_the_worker_and_stays_idle() -> Result<(), vnotch_core::VnCoreError>
    {
        let monitor = NotificationMonitorHost::new();
        let task = shared_runtime()?.spawn(std::future::pending::<()>());
        *monitor.worker_abort.lock() = Some(task.abort_handle());
        monitor.set_enabled(false);
        assert!(monitor.worker_abort.lock().is_none());
        monitor.try_schedule_restart();
        assert!(monitor.worker_abort.lock().is_none());
        Ok(())
    }
}
