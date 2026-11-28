//! Dedicated STA UIA / `WinEventHook` worker thread and caption dedup filter.

use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};

const MAX_WATCHED_PIDS: usize = 4;
const DEDUP_SLOTS: usize = 32;

/// Compact 32-slot recent-caption hash cache and 4-PID watch filter (`<= 50 us` per `WinEvent`).
#[derive(Debug)]
pub struct WinEventCaptionFilter {
    watched_pids: [AtomicU32; MAX_WATCHED_PIDS],
    recent_hashes: [AtomicU32; DEDUP_SLOTS],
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
            recent_hashes: [const { AtomicU32::new(0) }; DEDUP_SLOTS],
            cursor: AtomicU32::new(0),
        }
    }

    /// Updates up to 4 watched browser/Spotify PIDs (`0` clears unused slots).
    pub fn set_watched_pids(&self, pids: &[u32]) {
        for (idx, slot) in self.watched_pids.iter().enumerate() {
            slot.store(pids.get(idx).copied().unwrap_or(0), Ordering::Release);
        }
    }

    /// Returns `true` when `pid` is either zero/unfiltered (none configured) or in the 4-PID watch set.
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
        let trimmed = title.trim();
        if trimmed.is_empty() || !self.accepts_pid(pid) {
            return false;
        }
        let sig = fnv1a_32(pid, trimmed);
        for slot in &self.recent_hashes {
            if slot.load(Ordering::Acquire) == sig {
                return false;
            }
        }
        let idx = (self.cursor.fetch_add(1, Ordering::Relaxed) as usize) % DEDUP_SLOTS;
        self.recent_hashes[idx].store(sig, Ordering::Release);
        true
    }
}

fn fnv1a_32(pid: u32, title: &str) -> u32 {
    let mut hash = 0x811C_9DC5_u32 ^ pid;
    for &b in title.as_bytes() {
        hash ^= u32::from(b);
        hash = hash.wrapping_mul(0x0100_0193);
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

/// Thread-safe handle to the background STA COM/WinEvent worker (zero-cost until `start`).
#[derive(Debug)]
pub struct StaUiaWorker {
    filter: std::sync::Arc<WinEventCaptionFilter>,
    thread_id: AtomicU32,
    last_media_hwnd: AtomicIsize,
    join: parking_lot::Mutex<Option<std::thread::JoinHandle<()>>>,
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
            thread_id: AtomicU32::new(0),
            last_media_hwnd: AtomicIsize::new(0),
            join: parking_lot::Mutex::new(None),
        }
    }

    /// Updates watched browser/Spotify PIDs for the `WinEvent` prefilter.
    pub fn set_watched_pids(&self, pids: &[u32]) {
        self.filter.set_watched_pids(pids);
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
    pub fn start(&self, on_caption: std::sync::Arc<dyn Fn(u32, String) + Send + Sync>) {
        #[cfg(all(windows, not(miri)))]
        {
            let mut guard = self.join.lock();
            if guard.is_some() {
                return;
            }
            let filter = std::sync::Arc::clone(&self.filter);
            let tid_out = ArcTidBridge::new();
            let tid_ref = std::sync::Arc::clone(&tid_out);
            let handle = std::thread::Builder::new()
                .name("vnotch-sta-uia".to_owned())
                .spawn(move || {
                    win32_sta::run_sta_pump(filter, on_caption, &tid_ref);
                });
            if let Ok(jh) = handle {
                let tid = tid_out.wait_tid();
                self.thread_id.store(tid, Ordering::Release);
                *guard = Some(jh);
            }
        }
        #[cfg(not(all(windows, not(miri))))]
        let _ = on_caption;
    }

    /// Signals `WM_QUIT` to the STA thread and joins it cleanly.
    pub fn stop(&self) {
        #[cfg(all(windows, not(miri)))]
        {
            let tid = self.thread_id.swap(0, Ordering::AcqRel);
            if tid != 0 {
                win32_sta::post_quit(tid);
            }
            if let Some(jh) = self.join.lock().take() {
                let _ = jh.join();
            }
        }
    }

    /// Enumerates visible media-candidate windows on demand.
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

    /// Executes a browser tab activate or navigate-back action on the tracked HWND.
    #[must_use]
    pub fn perform_browser_action(&self, action: BrowserTabAction) -> bool {
        #[cfg(all(windows, not(miri)))]
        {
            let hwnd = self.last_media_hwnd.load(Ordering::Acquire);
            win32_sta::perform_browser_action(hwnd, action)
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
struct ArcTidBridge {
    tid: AtomicU32,
    pair: (std::sync::Mutex<bool>, std::sync::Condvar),
}

#[cfg(all(windows, not(miri)))]
impl ArcTidBridge {
    fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            tid: AtomicU32::new(0),
            pair: (std::sync::Mutex::new(false), std::sync::Condvar::new()),
        })
    }

    fn publish(&self, tid: u32) {
        self.tid.store(tid, Ordering::Release);
        let (lock, cv) = &self.pair;
        if let Ok(mut ready) = lock.lock() {
            *ready = true;
            cv.notify_all();
        }
    }

    fn wait_tid(&self) -> u32 {
        let (lock, cv) = &self.pair;
        if let Ok(mut ready) = lock.lock() {
            while !*ready {
                let Ok(next) = cv.wait(ready) else {
                    break;
                };
                ready = next;
            }
        }
        self.tid.load(Ordering::Acquire)
    }
}

#[cfg(all(windows, not(miri)))]
mod win32_sta {
    use super::{ArcTidBridge, BrowserTabAction, VisibleWindowInfo, WinEventCaptionFilter};
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::sync::Arc;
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
        DispatchMessageW, EVENT_OBJECT_NAMECHANGE, EnumWindows, GetMessageW, GetWindowTextLengthW,
        GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, MSG, PostThreadMessageW,
        SW_RESTORE, SetForegroundWindow, ShowWindow, TranslateMessage, WINEVENT_OUTOFCONTEXT,
        WINEVENT_SKIPOWNPROCESS, WM_QUIT,
    };
    use windows_sys::core::BOOL;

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
        _id_child: i32,
        _event_thread: u32,
        _event_ms: u32,
    ) {
        if event != EVENT_OBJECT_NAMECHANGE || id_object != 0 || hwnd.is_null() {
            return;
        }
        let mut pid = 0u32;
        // SAFETY: `hwnd` is non-null from WinEvent callback; `&raw mut pid` is aligned stack memory.
        unsafe {
            GetWindowThreadProcessId(hwnd, &raw mut pid);
        }
        STA_HOOK_CTX.with(|cell| {
            let borrow = cell.borrow();
            let Some(ctx) = borrow.as_ref() else {
                return;
            };
            if !ctx.filter.accepts_pid(pid) {
                return;
            }
            let title = read_window_text(hwnd);
            if matches_platform_title(&title) && ctx.filter.should_emit_caption(pid, &title) {
                (ctx.callback)(pid, title);
            }
        });
    }

    pub fn run_sta_pump(
        filter: Arc<WinEventCaptionFilter>,
        callback: Arc<dyn Fn(u32, String) + Send + Sync>,
        tid_bridge: &ArcTidBridge,
    ) {
        // SAFETY: Dedicated STA thread initializes COM apartment once before UIA/WinEvent hooks
        // and calls `CoUninitialize` symmetrically at thread exit.
        unsafe {
            let _ = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
            let tid = GetCurrentThreadId();
            let mut msg = MSG::default();
            WindowsMsgQueuePrime::ensure_queue(&raw mut msg);
            STA_HOOK_CTX.with(|cell| {
                *cell.borrow_mut() = Some(HookTls { filter, callback });
            });
            let hook = SetWinEventHook(
                EVENT_OBJECT_NAMECHANGE,
                EVENT_OBJECT_NAMECHANGE,
                std::ptr::null_mut(),
                Some(win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            tid_bridge.publish(tid);
            while GetMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&raw const msg);
                DispatchMessageW(&raw const msg);
            }
            if !hook.is_null() {
                UnhookWinEvent(hook);
            }
            STA_HOOK_CTX.with(|cell| {
                *cell.borrow_mut() = None;
            });
            CoUninitialize();
        }
    }

    struct WindowsMsgQueuePrime;
    impl WindowsMsgQueuePrime {
        unsafe fn ensure_queue(msg: *mut MSG) {
            // SAFETY: PeekMessageW with PM_NOREMOVE creates the thread message queue prior to tid publication.
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::PeekMessageW(
                    msg,
                    std::ptr::null_mut(),
                    0,
                    0,
                    0,
                );
            }
        }
    }

    pub fn post_quit(tid: u32) {
        // SAFETY: `tid` is the STA worker thread ID obtained from `GetCurrentThreadId`.
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM::default(), LPARAM::default());
        }
    }

    pub fn enumerate_visible_windows() -> Vec<VisibleWindowInfo> {
        let mut results: Vec<VisibleWindowInfo> = Vec::new();
        let ptr = (&raw mut results).cast::<c_void>() as LPARAM;
        // SAFETY: `enum_windows_cb` reads `lparam` back as `&mut Vec<VisibleWindowInfo>` synchronously
        // during `EnumWindows`.
        unsafe {
            EnumWindows(Some(enum_windows_cb), ptr);
        }
        results
    }

    unsafe extern "system" fn enum_windows_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `IsWindowVisible` checks window visibility; `lparam` points to caller stack Vec.
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let title = read_window_text(hwnd);
            if title.is_empty() || !matches_platform_title(&title) {
                return 1;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &raw mut pid);
            let proc_name = read_process_stem(pid);
            let vec_ptr = lparam as *mut Vec<VisibleWindowInfo>;
            if let Some(list) = vec_ptr.as_mut() {
                list.push(VisibleWindowInfo {
                    hwnd: hwnd as isize,
                    pid,
                    process_name: proc_name,
                    title,
                });
            }
        }
        1
    }

    pub fn perform_browser_action(hwnd_val: isize, action: BrowserTabAction) -> bool {
        if hwnd_val == 0 {
            return false;
        }
        let hwnd = hwnd_val as HWND;
        // SAFETY: `hwnd` was obtained from Win32 window enumeration; Win32 ignores stale HWNDs safely.
        unsafe {
            ShowWindow(hwnd, SW_RESTORE);
            let fg_ok = SetForegroundWindow(hwnd) != 0;
            if action == BrowserTabAction::NavigateBack && fg_ok {
                send_alt_left();
            }
            fg_ok
        }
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
            let cap = usize::try_from(len).unwrap_or(0) + 1;
            let mut buf = vec![0u16; cap];
            let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), len + 1);
            if copied <= 0 {
                return String::new();
            }
            String::from_utf16_lossy(&buf[..usize::try_from(copied).unwrap_or(0)])
        }
    }

    fn read_process_stem(pid: u32) -> String {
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

    #[test]
    fn caption_filter_dedups_and_enforces_four_pid_cap() {
        let filter = WinEventCaptionFilter::new();
        filter.set_watched_pids(&[10, 20, 30, 40, 50]);
        assert!(filter.accepts_pid(10));
        assert!(filter.accepts_pid(40));
        assert!(!filter.accepts_pid(50));
        assert!(filter.should_emit_caption(10, "Song - YouTube - Chrome"));
        assert!(!filter.should_emit_caption(10, "Song - YouTube - Chrome"));
        assert!(filter.should_emit_caption(20, "Song - YouTube - Chrome"));
    }
}
