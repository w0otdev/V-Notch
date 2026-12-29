//! Dedicated STA UIA / `WinEventHook` worker thread and caption dedup filter.

use std::sync::atomic::{AtomicIsize, AtomicU32, AtomicU64, Ordering};

const MAX_WATCHED_PIDS: usize = 4;
const DEDUP_SLOTS: usize = 32;

/// Compact 32-slot `(hwnd, title_hash)` cache and 4-PID watch filter (`<= 50 us` per `WinEvent`).
#[derive(Debug)]
pub struct WinEventCaptionFilter {
    watched_pids: [AtomicU32; MAX_WATCHED_PIDS],
    recent_hwnds: [AtomicIsize; DEDUP_SLOTS],
    recent_hashes: [AtomicU64; DEDUP_SLOTS],
    cursor: AtomicU32,
}

impl Default for WinEventCaptionFilter {
    fn default() -> Self {
        Self::new()
    }
}

impl WinEventCaptionFilter {
    /// Creates an empty `WinEvent` caption filter.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            watched_pids: [const { AtomicU32::new(0) }; MAX_WATCHED_PIDS],
            recent_hwnds: [const { AtomicIsize::new(0) }; DEDUP_SLOTS],
            recent_hashes: [const { AtomicU64::new(0) }; DEDUP_SLOTS],
            cursor: AtomicU32::new(0),
        }
    }

    /// Updates up to 4 watched browser/Spotify PIDs (`0` clears unused slots), returning `true` if changed.
    pub fn set_watched_pids(&self, pids: &[u32]) -> bool {
        let mut next = [0u32; MAX_WATCHED_PIDS];
        let mut len = 0usize;
        for &pid in pids {
            if pid != 0 && !next[..len].contains(&pid) {
                next[len] = pid;
                len += 1;
                if len == MAX_WATCHED_PIDS {
                    break;
                }
            }
        }
        next[..len].sort_unstable();
        if self.watched_pids_snapshot() == next {
            return false;
        }
        for (slot, val) in self.watched_pids.iter().zip(next) {
            slot.store(val, Ordering::Release);
        }
        true
    }

    /// Returns a snapshot of the 4 configured PIDs (`0` means empty slot).
    #[must_use]
    pub fn watched_pids_snapshot(&self) -> [u32; MAX_WATCHED_PIDS] {
        [
            self.watched_pids[0].load(Ordering::Acquire),
            self.watched_pids[1].load(Ordering::Acquire),
            self.watched_pids[2].load(Ordering::Acquire),
            self.watched_pids[3].load(Ordering::Acquire),
        ]
    }

    /// Returns `true` when `pid` is non-zero and matches the 4-PID watch set (or none configured).
    #[must_use]
    pub fn accepts_pid(&self, pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        let mut any_configured = false;
        for slot in &self.watched_pids {
            let val = slot.load(Ordering::Acquire);
            if val != 0 {
                any_configured = true;
                if val == pid {
                    return true;
                }
            }
        }
        !any_configured
    }

    /// Returns `true` if `(pid, title)` has NOT been seen in the 32-slot ring buffer recently.
    pub fn should_emit_caption(&self, pid: u32, title: &str) -> bool {
        let hwnd = isize::try_from(pid).unwrap_or(0);
        self.should_emit_caption_for_hwnd(hwnd, pid, title)
    }

    /// Returns `true` if `(hwnd, title_hash)` has NOT been seen recently for a watched `pid`.
    pub fn should_emit_caption_for_hwnd(&self, hwnd: isize, pid: u32, title: &str) -> bool {
        let trimmed = title.trim();
        if trimmed.is_empty() || !self.accepts_pid(pid) {
            return false;
        }
        let sig = fnv1a_64(trimmed);
        for (h_slot, t_slot) in self.recent_hwnds.iter().zip(&self.recent_hashes) {
            if h_slot.load(Ordering::Acquire) == hwnd && t_slot.load(Ordering::Acquire) == sig {
                return false;
            }
        }
        let idx = (self.cursor.fetch_add(1, Ordering::Relaxed) as usize) % DEDUP_SLOTS;
        self.recent_hwnds[idx].store(hwnd, Ordering::Release);
        self.recent_hashes[idx].store(sig, Ordering::Release);
        true
    }
}

fn fnv1a_64(title: &str) -> u64 {
    let mut hash = 0xCBF2_9CE4_8422_2325_u64;
    for &b in title.as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01B3);
    }
    if hash == 0 { 1 } else { hash }
}

/// Snapshot of a visible browser or player window captured during Win32 enumeration.
#[derive(Debug, Clone, Default)]
pub struct VisibleWindowInfo {
    /// Win32 HWND value.
    pub hwnd: isize,
    /// Owning process ID.
    pub pid: u32,
    /// Executable stem (lowercased, without `.exe`).
    pub process_name: String,
    /// Window title UTF-8 string.
    pub title: String,
}

/// Action sent to the dedicated STA UIA/WinEvent worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum BrowserTabAction {
    /// Bring the active media browser window/tab to foreground (`0`).
    Activate = 0,
    /// Trigger browser back navigation (`Alt+Left` / UIA Back) (`1`).
    NavigateBack = 1,
}

impl BrowserTabAction {
    /// Parses a raw ABI `u32` action into [`BrowserTabAction`].
    #[must_use]
    pub const fn from_raw(raw: u32) -> Option<Self> {
        match raw {
            0 => Some(Self::Activate),
            1 => Some(Self::NavigateBack),
            _ => None,
        }
    }
}

/// Queued browser UIA action executed strictly on the STA pump thread.
#[cfg(all(windows, not(miri)))]
#[derive(Debug)]
pub(crate) struct BrowserActionCmd {
    pub(crate) action: BrowserTabAction,
    pub(crate) hwnd: isize,
    pub(crate) reply: std::sync::mpsc::SyncSender<bool>,
    deadline: std::time::Instant,
    ticket: std::sync::Arc<()>,
}

/// Thread-safe handle to the background STA COM/WinEvent worker (zero-cost until `start`).
#[derive(Debug)]
pub struct StaUiaWorker {
    filter: std::sync::Arc<WinEventCaptionFilter>,
    #[cfg(all(windows, not(miri)))]
    stopping: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(all(windows, not(miri)))]
    thread_id: AtomicU32,
    last_media_hwnd: AtomicIsize,
    #[cfg(all(windows, not(miri)))]
    join: parking_lot::Mutex<Option<std::thread::JoinHandle<()>>>,
    #[cfg(all(windows, not(miri)))]
    exit_signal: std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    #[cfg(all(windows, not(miri)))]
    pending_actions:
        std::sync::Arc<parking_lot::Mutex<std::collections::VecDeque<BrowserActionCmd>>>,
}

impl Default for StaUiaWorker {
    fn default() -> Self {
        Self::new()
    }
}

impl StaUiaWorker {
    /// Creates an inactive [`StaUiaWorker`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            filter: std::sync::Arc::new(WinEventCaptionFilter::new()),
            #[cfg(all(windows, not(miri)))]
            stopping: std::sync::Arc::default(),
            #[cfg(all(windows, not(miri)))]
            thread_id: AtomicU32::new(0),
            last_media_hwnd: AtomicIsize::new(0),
            #[cfg(all(windows, not(miri)))]
            join: parking_lot::Mutex::new(None),
            #[cfg(all(windows, not(miri)))]
            exit_signal: std::sync::Arc::new((
                std::sync::Mutex::new(false),
                std::sync::Condvar::new(),
            )),
            #[cfg(all(windows, not(miri)))]
            pending_actions: std::sync::Arc::new(parking_lot::Mutex::new(
                std::collections::VecDeque::new(),
            )),
        }
    }

    /// Updates watched browser/Spotify PIDs and triggers per-PID `SetWinEventHook` rebinding when changed.
    pub fn set_watched_pids(&self, pids: &[u32]) {
        if !self.filter.set_watched_pids(pids) {
            return;
        }
        #[cfg(all(windows, not(miri)))]
        {
            let tid = self.thread_id.load(Ordering::Acquire);
            if tid != 0 {
                win32_sta::post_rehook(tid);
            }
        }
    }

    /// Records the most recently matched browser media HWND.
    pub fn set_last_media_hwnd(&self, hwnd: isize) {
        self.last_media_hwnd.store(hwnd, Ordering::Release);
    }

    /// Returns the most recently matched browser media HWND.
    #[must_use]
    pub fn last_media_hwnd(&self) -> isize {
        self.last_media_hwnd.load(Ordering::Acquire)
    }

    /// Starts the dedicated STA WinEvent/UIA message-pump thread if not already running.
    #[expect(
        clippy::too_many_lines,
        reason = "Keep pump startup under one join lock"
    )]
    pub fn start(&self, on_caption: std::sync::Arc<dyn Fn(u32, String) + Send + Sync>) {
        #[cfg(all(windows, not(miri)))]
        {
            static PUMPS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
            let mut guard = self.join.lock();
            if guard.as_ref().is_some_and(|thread| !thread.is_finished()) {
                return;
            }
            let Ok(permit) = PUMPS.try_acquire() else {
                return;
            };
            let stopping = std::sync::Arc::clone(&self.stopping);
            stopping.store(false, Ordering::Release);
            if let Ok(mut done) = self.exit_signal.0.lock() {
                *done = false;
            }
            let filter = std::sync::Arc::clone(&self.filter);
            let exit_sig = std::sync::Arc::clone(&self.exit_signal);
            let actions = std::sync::Arc::clone(&self.pending_actions);
            let (tid_tx, tid_rx) = std::sync::mpsc::sync_channel(1);
            let handle = std::thread::Builder::new()
                .name("vnotch-sta-uia".to_owned())
                .stack_size(256 * 1024)
                .spawn(move || {
                    let _permit = permit;
                    win32_sta::run_sta_pump(win32_sta::StaPumpArgs {
                        stopping: &stopping,
                        filter: &filter,
                        callback: on_caption,
                        actions,
                        tid_tx,
                        exit_signal: &exit_sig,
                    });
                });
            if let Ok(jh) = handle {
                let tid = tid_rx
                    .recv_timeout(std::time::Duration::from_millis(500))
                    .unwrap_or(0);
                if tid == 0 {
                    self.stopping.store(true, Ordering::Release);
                }
                self.thread_id.store(tid, Ordering::Release);
                *guard = Some(jh);
            }
        }
        #[cfg(not(all(windows, not(miri))))]
        let _ = on_caption;
    }

    /// Keep the retiring generation until the pump exits, even if posting fails.
    pub fn stop(&self) {
        #[cfg(all(windows, not(miri)))]
        {
            let mut guard = self.join.lock();
            if guard.is_none() {
                return;
            }
            self.stopping.store(true, Ordering::Release);
            let tid = self.thread_id.swap(0, Ordering::AcqRel);
            self.pending_actions.lock().clear();
            if tid != 0 {
                win32_sta::post_quit(tid);
            }
            let finished = guard
                .as_ref()
                .is_some_and(std::thread::JoinHandle::is_finished)
                || wait_exit_signal(&self.exit_signal, std::time::Duration::from_millis(500));
            if finished && let Some(jh) = guard.take() {
                let _ = jh.join();
            }
        }
    }

    /// Enumerates visible root media-candidate windows on demand.
    #[must_use]
    pub fn scan_visible_windows(&self) -> Vec<VisibleWindowInfo> {
        #[cfg(all(windows, not(miri)))]
        {
            win32_sta::enumerate_visible_windows()
        }
        #[cfg(not(all(windows, not(miri))))]
        {
            Vec::new()
        }
    }

    /// Dispatches a browser tab activate or navigate-back action onto the STA UIA worker thread.
    #[must_use]
    #[expect(
        clippy::too_many_lines,
        reason = "Pair the action request with its response wait"
    )]
    pub fn perform_browser_action(&self, action: BrowserTabAction) -> bool {
        #[cfg(all(windows, not(miri)))]
        {
            let tid = self.thread_id.load(Ordering::Acquire);
            let hwnd = self.last_media_hwnd.load(Ordering::Acquire);
            if tid == 0 || hwnd == 0 {
                return false;
            }
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let ticket = std::sync::Arc::new(());
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
            {
                let mut queue = self.pending_actions.lock();
                if queue.len() >= 16
                    || self.thread_id.load(Ordering::Acquire) != tid
                    || self.stopping.load(Ordering::Acquire)
                {
                    return false;
                }
                queue.push_back(BrowserActionCmd {
                    action,
                    hwnd,
                    reply: tx,
                    deadline,
                    ticket: ticket.clone(),
                });
                if !win32_sta::post_browser_action(tid) {
                    queue.pop_back();
                    return false;
                }
            }
            rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .unwrap_or_else(|_| {
                    self.pending_actions
                        .lock()
                        .retain(|cmd| !std::sync::Arc::ptr_eq(&ticket, &cmd.ticket));
                    false
                })
        }
        #[cfg(not(all(windows, not(miri))))]
        {
            let _ = action;
            false
        }
    }
}

impl Drop for StaUiaWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(all(windows, not(miri)))]
fn wait_exit_signal(
    pair: &(std::sync::Mutex<bool>, std::sync::Condvar),
    timeout: std::time::Duration,
) -> bool {
    let Ok(guard) = pair.0.lock() else {
        return false;
    };
    let res = pair.1.wait_timeout_while(guard, timeout, |done| !*done);
    res.is_ok_and(|(g, _)| *g)
}

#[cfg(all(windows, not(miri)))]
pub(crate) mod win32_sta {
    use super::{
        BrowserActionCmd, BrowserTabAction, MAX_WATCHED_PIDS, VisibleWindowInfo,
        WinEventCaptionFilter,
    };
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::ffi::c_void;
    use std::sync::{Arc, Condvar, Mutex};
    use vnotch_core::media::platform::matches_platform_title;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentThreadId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_LEFT, VK_MENU,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, EVENT_OBJECT_NAMECHANGE, EnumWindows, GA_ROOT, GetAncestor,
        GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, PostThreadMessageW, QS_ALLINPUT,
        SW_RESTORE, SetForegroundWindow, ShowWindow, TranslateMessage, WINEVENT_OUTOFCONTEXT,
        WINEVENT_SKIPOWNPROCESS, WM_APP, WM_QUIT,
    };
    use windows_sys::core::BOOL;

    const WM_APP_REHOOK: u32 = WM_APP + 1;
    const WM_APP_BROWSER_ACTION: u32 = WM_APP + 2;

    pub(crate) struct StaPumpArgs<'a> {
        pub(crate) filter: &'a Arc<WinEventCaptionFilter>,
        pub(crate) callback: Arc<dyn Fn(u32, String) + Send + Sync>,
        pub(crate) actions: Arc<parking_lot::Mutex<VecDeque<BrowserActionCmd>>>,
        pub(crate) tid_tx: std::sync::mpsc::SyncSender<u32>,
        pub(crate) stopping: &'a std::sync::atomic::AtomicBool,
        pub(crate) exit_signal: &'a (Mutex<bool>, Condvar),
    }

    struct HookTls {
        filter: Arc<WinEventCaptionFilter>,
        callback: Arc<dyn Fn(u32, String) + Send + Sync>,
    }

    thread_local! {
        static STA_HOOK_CTX: RefCell<Option<HookTls>> = const { RefCell::new(None) };
    }

    unsafe extern "system" fn win_event_proc(
        _hook: HWINEVENTHOOK,
        event: u32,
        hwnd: HWND,
        id_object: i32,
        id_child: i32,
        _event_thread: u32,
        _event_ms: u32,
    ) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if event != EVENT_OBJECT_NAMECHANGE || id_object != 0 || id_child != 0 || hwnd.is_null()
            {
                return;
            }
            // SAFETY: `GetAncestor(hwnd, GA_ROOT)` probes top-level root ownership safely.
            if unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd {
                return;
            }
            let mut pid = 0u32;
            // SAFETY: `hwnd` is non-null root window; `&raw mut pid` is stack aligned.
            unsafe { GetWindowThreadProcessId(hwnd, &raw mut pid) };
            handle_root_title_event(hwnd, pid);
        }));
    }

    fn handle_root_title_event(hwnd: HWND, pid: u32) {
        STA_HOOK_CTX.with(|cell| {
            let borrow = cell.borrow();
            let Some(ctx) = borrow.as_ref() else {
                return;
            };
            if !ctx.filter.accepts_pid(pid) {
                return;
            }
            let title = read_window_text(hwnd);
            if matches_platform_title(&title)
                && ctx
                    .filter
                    .should_emit_caption_for_hwnd(hwnd as isize, pid, &title)
            {
                (ctx.callback)(pid, title);
            }
        });
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep STA initialization and teardown together"
    )]
    pub(crate) fn run_sta_pump(args: StaPumpArgs<'_>) {
        // SAFETY: STA thread initializes COM once, pumps Win32 messages with per-PID hooks,
        // executes queued UIA browser actions on-thread, and symmetrically unhooks + uninitializes COM.
        unsafe {
            if CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) < 0 {
                let _ = args.tid_tx.send(0);
                return;
            }
            let tid = GetCurrentThreadId();
            let mut msg = MSG::default();
            PeekMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0, 0);
            STA_HOOK_CTX.with(|cell| {
                *cell.borrow_mut() = Some(HookTls {
                    filter: Arc::clone(args.filter),
                    callback: args.callback,
                });
            });
            let mut hooks = [std::ptr::null_mut(); MAX_WATCHED_PIDS];
            rehook_watched_pids(args.filter, &mut hooks);
            if args.tid_tx.send(tid).is_ok() {
                pump_sta_messages(
                    &mut msg,
                    args.filter,
                    &args.actions,
                    &mut hooks,
                    args.stopping,
                );
            }
            drain_pending_actions(&args.actions, false);
            unhook_all(&mut hooks);
            STA_HOOK_CTX.with(|cell| {
                *cell.borrow_mut() = None;
            });
            CoUninitialize();
        }
        if let Ok(mut done) = args.exit_signal.0.lock() {
            *done = true;
            args.exit_signal.1.notify_all();
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Keep mutable hook and message borrows distinct from shared state"
    )]
    unsafe fn pump_sta_messages(
        msg: &mut MSG,
        filter: &Arc<WinEventCaptionFilter>,
        actions: &parking_lot::Mutex<VecDeque<BrowserActionCmd>>,
        hooks: &mut [HWINEVENTHOOK; MAX_WATCHED_PIDS],
        stopping: &std::sync::atomic::AtomicBool,
    ) {
        // SAFETY: Runs exclusively on the STA pump thread initialized in `run_sta_pump`.
        unsafe {
            while !stopping.load(std::sync::atomic::Ordering::Acquire) {
                if PeekMessageW(msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) == 0 {
                    MsgWaitForMultipleObjects(0, std::ptr::null(), 0, 200, QS_ALLINPUT);
                    continue;
                }
                if msg.message == WM_QUIT {
                    break;
                }
                if msg.message == WM_APP_REHOOK {
                    rehook_watched_pids(filter, hooks);
                    continue;
                }
                if msg.message == WM_APP_BROWSER_ACTION {
                    drain_pending_actions(actions, true);
                    continue;
                }
                TranslateMessage(msg);
                DispatchMessageW(msg);
            }
        }
    }

    pub(super) fn drain_pending_actions(
        actions: &parking_lot::Mutex<VecDeque<BrowserActionCmd>>,
        execute: bool,
    ) {
        loop {
            let Some(cmd) = actions.lock().pop_front() else {
                break;
            };
            let ok = execute
                && std::time::Instant::now() < cmd.deadline
                && crate::sys::m10::uia_com::perform_uia_browser_action(cmd.hwnd, cmd.action);
            let _ = cmd.reply.send(ok);
        }
    }

    unsafe fn unhook_all(hooks: &mut [HWINEVENTHOOK; MAX_WATCHED_PIDS]) {
        for slot in hooks.iter_mut() {
            if !slot.is_null() {
                // SAFETY: Valid hook created on this STA thread.
                unsafe { UnhookWinEvent(*slot) };
                *slot = std::ptr::null_mut();
            }
        }
    }

    unsafe fn rehook_watched_pids(
        filter: &WinEventCaptionFilter,
        hooks: &mut [HWINEVENTHOOK; MAX_WATCHED_PIDS],
    ) {
        // SAFETY: Unhooking prior hooks and binding strictly to non-zero target PIDs on this STA thread.
        unsafe {
            unhook_all(hooks);
            for (slot, pid) in hooks.iter_mut().zip(filter.watched_pids_snapshot()) {
                if pid != 0 {
                    *slot = SetWinEventHook(
                        EVENT_OBJECT_NAMECHANGE,
                        EVENT_OBJECT_NAMECHANGE,
                        std::ptr::null_mut(),
                        Some(win_event_proc),
                        pid,
                        0,
                        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                    );
                }
            }
        }
    }

    pub fn post_rehook(tid: u32) {
        // SAFETY: `tid` belongs to the active STA worker pump.
        unsafe {
            let _ = PostThreadMessageW(tid, WM_APP_REHOOK, WPARAM::default(), LPARAM::default());
        }
    }

    pub fn post_browser_action(tid: u32) -> bool {
        // SAFETY: Posts a message without pointer payload to the current pump.
        unsafe { PostThreadMessageW(tid, WM_APP_BROWSER_ACTION, 0, 0) != 0 }
    }

    pub fn post_quit(tid: u32) {
        // SAFETY: `tid` is the STA worker thread ID obtained from `GetCurrentThreadId`.
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM::default(), LPARAM::default());
        }
    }

    pub fn enumerate_visible_windows() -> Vec<VisibleWindowInfo> {
        enumerate_windows(None)
    }

    struct WindowScan<'a> {
        source_pids: Option<&'a [u32]>,
        windows: Vec<VisibleWindowInfo>,
    }

    pub(in crate::sys::m10) fn enumerate_windows(
        source_pids: Option<&[u32]>,
    ) -> Vec<VisibleWindowInfo> {
        let mut scan = WindowScan {
            source_pids,
            windows: Vec::new(),
        };
        let ptr = (&raw mut scan).cast::<c_void>() as LPARAM;
        // SAFETY: EnumWindows borrows the stack scan context synchronously.
        unsafe {
            EnumWindows(Some(enum_windows_cb), ptr);
        }
        scan.windows
    }

    unsafe extern "system" fn enum_windows_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // SAFETY: `IsWindowVisible` & `GetAncestor(GA_ROOT)` filter strictly visible root windows.
            unsafe {
                if IsWindowVisible(hwnd) == 0 || GetAncestor(hwnd, GA_ROOT) != hwnd {
                    return;
                }
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, &raw mut pid);
                // SAFETY: enumerate_windows supplies a live, exclusively borrowed WindowScan.
                let scan = &mut *(lparam as *mut WindowScan<'_>);
                if scan.source_pids.is_some_and(|pids| !pids.contains(&pid)) {
                    return;
                }
                let title = read_window_text(hwnd);
                if title.is_empty()
                    || (scan.source_pids.is_none() && !matches_platform_title(&title))
                {
                    return;
                }
                scan.windows.push(VisibleWindowInfo {
                    hwnd: hwnd as isize,
                    pid,
                    process_name: read_process_stem_pub(pid),
                    title,
                });
            }
        }));
        1
    }

    pub fn activate_hwnd_only(hwnd_val: isize) -> bool {
        if hwnd_val == 0 {
            return false;
        }
        let hwnd = hwnd_val as HWND;
        // SAFETY: Win32 handles stale HWNDs safely in `ShowWindow` / `SetForegroundWindow`.
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd) != 0
        }
    }

    pub fn activate_hwnd_fallback(hwnd_val: isize, action: BrowserTabAction) -> bool {
        let fg_ok = activate_hwnd_only(hwnd_val);
        if action == BrowserTabAction::NavigateBack && fg_ok {
            // SAFETY: Stack array of keyboard inputs for Alt+Left fallback.
            unsafe { send_alt_left() };
        }
        fg_ok
    }

    unsafe fn send_alt_left() {
        let mut inputs = [
            key_input(VK_MENU, 0),
            key_input(VK_LEFT, 0),
            key_input(VK_LEFT, KEYEVENTF_KEYUP),
            key_input(VK_MENU, KEYEVENTF_KEYUP),
        ];
        // SAFETY: `inputs` is a valid stack array of 4 `INPUT` structs.
        unsafe {
            SendInput(
                u32::try_from(inputs.len()).unwrap_or(4),
                inputs.as_mut_ptr(),
                i32::try_from(std::mem::size_of::<INPUT>()).unwrap_or(40),
            );
        }
    }

    fn key_input(vk: u16, flags: u32) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    fn read_window_text(hwnd: HWND) -> String {
        // SAFETY: `GetWindowTextLengthW` / `GetWindowTextW` operate on valid `hwnd` and bounded buffer.
        unsafe {
            let len = GetWindowTextLengthW(hwnd);
            if len <= 0 || len > 4096 {
                return String::new();
            }
            if len < 256 {
                let mut stack_buf = [0u16; 256];
                let copied = GetWindowTextW(hwnd, stack_buf.as_mut_ptr(), 256);
                return if copied > 0 {
                    String::from_utf16_lossy(&stack_buf[..usize::try_from(copied).unwrap_or(0)])
                } else {
                    String::new()
                };
            }
            let cap = usize::try_from(len).unwrap_or(0) + 1;
            let mut buf = vec![0u16; cap];
            let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), len + 1);
            if copied <= 0 {
                return String::new();
            }
            String::from_utf16_lossy(&buf[..usize::try_from(copied).unwrap_or(0)])
        }
    }

    pub fn read_process_stem_pub(pid: u32) -> String {
        if pid == 0 {
            return String::new();
        }
        // SAFETY: `OpenProcess` with `PROCESS_QUERY_LIMITED_INFORMATION` is read-only; handle is closed immediately.
        unsafe {
            let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if proc.is_null() {
                return String::new();
            }
            let mut buf = [0u16; 260];
            let mut size = u32::try_from(buf.len()).unwrap_or(260);
            let ok = QueryFullProcessImageNameW(proc, 0, buf.as_mut_ptr(), &raw mut size);
            windows_sys::Win32::Foundation::CloseHandle(proc);
            if ok == 0 || size == 0 {
                return String::new();
            }
            let path = String::from_utf16_lossy(&buf[..usize::try_from(size).unwrap_or(0)]);
            let file_name = path.rsplit(['\\', '/']).next().unwrap_or("");
            file_name
                .strip_suffix(".exe")
                .or_else(|| file_name.strip_suffix(".EXE"))
                .unwrap_or(file_name)
                .to_ascii_lowercase()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(windows, not(miri)))]
    #[cfg(all(windows, not(miri)))]
    #[test]
    fn failed_post_removes_the_queued_action() {
        let worker = StaUiaWorker::new();
        worker.thread_id.store(u32::MAX, Ordering::Release);
        worker.set_last_media_hwnd(1);
        assert!(!worker.perform_browser_action(BrowserTabAction::Activate));
        assert!(worker.pending_actions.lock().is_empty());
    }

    #[test]
    fn expired_actions_are_removed_without_executing() {
        let worker = StaUiaWorker::new();
        let (reply, rx) = std::sync::mpsc::sync_channel(1);
        worker.pending_actions.lock().push_back(BrowserActionCmd {
            action: BrowserTabAction::Activate,
            hwnd: 1,
            reply,
            deadline: std::time::Instant::now(),
            ticket: std::sync::Arc::new(()),
        });
        win32_sta::drain_pending_actions(&worker.pending_actions, true);
        assert_eq!(rx.try_recv(), Ok(false));
        assert!(worker.pending_actions.lock().is_empty());
    }

    #[test]
    fn caption_filter_dedups_and_enforces_four_pid_cap() {
        let filter = WinEventCaptionFilter::new();
        assert!(filter.set_watched_pids(&[10, 20, 30, 40, 50]));
        assert!(!filter.set_watched_pids(&[40, 20, 10, 30, 10]));
        assert!(filter.set_watched_pids(&[10, 20, 30, 99]));
        assert!(filter.set_watched_pids(&[10, 20, 30, 40, 50]));
        assert!(filter.accepts_pid(10));
        assert!(filter.accepts_pid(40));
        assert!(!filter.accepts_pid(50));
        assert!(filter.should_emit_caption(10, "Song - YouTube - Chrome"));
        assert!(!filter.should_emit_caption(10, "Song - YouTube - Chrome"));
        assert!(filter.should_emit_caption(20, "Song - YouTube - Chrome"));
        assert!(filter.should_emit_caption_for_hwnd(1001, 10, "Clip - YouTube"));
        assert!(!filter.should_emit_caption_for_hwnd(1001, 10, "Clip - YouTube"));
        assert!(filter.should_emit_caption_for_hwnd(1002, 10, "Clip - YouTube"));
    }
}
