//! Dedicated Win32 OS hook and registry-watch worker threads for M04.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded};
use vnotch_core::VnCoreError;
use vnotch_core::platform::{
    FullscreenHidePolicy, SpotlightKeyEvent, SpotlightKeyboardAction, SpotlightKeyboardConfig,
    SpotlightKeyboardState, decode_message_position, is_raw_mouse_left_button_down,
    should_hide_for_fullscreen_type, should_process_foreground_event,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, HWND, LPARAM, LRESULT, POINT,
    RECT, TRUE, WAIT_OBJECT_0, WPARAM,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, KEY_READ, REG_NOTIFY_CHANGE_LAST_SET,
    REG_NOTIFY_CHANGE_NAME, RegCloseKey, RegNotifyChangeKeyValue, RegOpenKeyExW,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentThreadId, SetEvent, WaitForMultipleObjects,
};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK,
    RegisterRawInputDevices,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    EVENT_OBJECT_REORDER, EVENT_OBJECT_SHOW, EVENT_SYSTEM_FOREGROUND, GW_HWNDPREV, GWL_EXSTYLE,
    GetDesktopWindow, GetMessagePos, GetMessageTime, GetMessageW, GetWindow, GetWindowLongW,
    GetWindowRect, HHOOK, HWND_MESSAGE, IsWindowVisible, KBDLLHOOKSTRUCT, MSG, OBJID_CLIENT,
    OBJID_WINDOW, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
    TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_INPUT, WM_QUIT, WS_EX_TOPMOST,
};

use crate::events::{EventQueue, ShellEvent};
use crate::handles::HandleRegistry;
use crate::sys::m04::desktop_probe::{fullscreen_classify_for_hwnd, fullscreen_get_window_monitor};

const WORKER_WAIT_TIMEOUT: Duration = Duration::from_millis(2000);
const REORDER_THROTTLE_MS: u64 = 16;

#[link(name = "user32")]
unsafe extern "system" {
    fn GetThreadDesktop(thread_id: u32) -> isize;
    fn SetThreadDesktop(desktop: isize) -> i32;
}

type WorkerJoinSlot = Mutex<Option<JoinHandle<()>>>;

struct SignalOnDrop(Sender<()>);

impl Drop for SignalOnDrop {
    fn drop(&mut self) {
        let _ = self.0.try_send(());
    }
}

fn join_with_timeout(done_rx: &Receiver<()>, join: &Mutex<Option<JoinHandle<()>>>) {
    let Some(handle) = join
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
    else {
        return;
    };
    match done_rx.recv_timeout(WORKER_WAIT_TIMEOUT) {
        Ok(()) | Err(RecvTimeoutError::Disconnected) => {
            let _ = handle.join();
        }
        Err(RecvTimeoutError::Timeout) => {}
    }
}

struct OwnedWinHandle(isize);

impl OwnedWinHandle {
    fn create_event(manual_reset: bool) -> Result<Self, VnCoreError> {
        // SAFETY: Anonymous Win32 event handle owned exclusively by this wrapper.
        let raw = unsafe {
            CreateEventW(
                std::ptr::null(),
                i32::from(manual_reset),
                0,
                std::ptr::null(),
            )
        };
        if raw.is_null() {
            return Err(VnCoreError::Failure("CreateEventW failed".to_owned()));
        }
        Ok(Self(raw as isize))
    }

    fn duplicate_from_caller(caller_handle: isize) -> Result<Option<Self>, VnCoreError> {
        if caller_handle == 0 {
            return Ok(None);
        }
        let mut dup: HANDLE = std::ptr::null_mut();
        // SAFETY: `GetCurrentProcess()` returns a pseudo-handle; `dup` receives a newly duplicated
        // handle or `DuplicateHandle` returns 0 on invalid caller handles.
        let ok = unsafe {
            let proc_h = GetCurrentProcess();
            DuplicateHandle(
                proc_h,
                caller_handle as HANDLE,
                proc_h,
                &raw mut dup,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        if ok == 0 || dup.is_null() {
            return Err(VnCoreError::InvalidArg(
                "invalid registry watch signal handle",
            ));
        }
        Ok(Some(Self(dup as isize)))
    }

    fn raw(&self) -> HANDLE {
        self.0 as HANDLE
    }

    fn signal(&self) {
        if self.0 != 0 {
            // SAFETY: `self.0` is an owned Win32 event handle kept alive until `Drop`.
            unsafe {
                let _ = SetEvent(self.0 as HANDLE);
            }
        }
    }
}

impl Drop for OwnedWinHandle {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: `self.0` was obtained from `CreateEventW` or `DuplicateHandle` and is closed once.
            unsafe {
                let _ = CloseHandle(self.0 as HANDLE);
            }
            self.0 = 0;
        }
    }
}

struct OwnedRegKey(isize);

impl Drop for OwnedRegKey {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: `self.0` is an open HKEY acquired via `RegOpenKeyExW` and is closed once.
            unsafe {
                let _ = RegCloseKey(self.0 as HKEY);
            }
            self.0 = 0;
        }
    }
}

/// Active OS hook worker handle stored in [`INPUT_HOOKS`].
pub struct InputHookHandle {
    stop: Arc<AtomicBool>,
    thread_id: u32,
    excluded_hwnd: Arc<AtomicIsize>,
    spotlight_flags: Arc<AtomicU32>,
    done_rx: Receiver<()>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for InputHookHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if self.thread_id != 0 {
            // SAFETY: `self.thread_id` belongs to our active Win32 message-pump worker thread.
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
            }
        }
        join_with_timeout(&self.done_rx, &self.join);
    }
}

static INPUT_HOOKS: HandleRegistry<InputHookHandle> = HandleRegistry::new();

struct KeyboardHookCtx {
    queue: Arc<EventQueue<ShellEvent>>,
    spotlight_flags: Arc<AtomicU32>,
    escape_session: i32,
    state: RefCell<SpotlightKeyboardState>,
    hhook: HHOOK,
}

struct RawMouseHookCtx {
    queue: Arc<EventQueue<ShellEvent>>,
    excluded_hwnd: Arc<AtomicIsize>,
}

struct ForegroundHookCtx {
    queue: Arc<EventQueue<ShellEvent>>,
    notch_hwnd: isize,
    policy: FullscreenHidePolicy,
    last_reorder_ms: AtomicU64,
}

thread_local! {
    static KEYBOARD_CTX: RefCell<Option<KeyboardHookCtx>> = const { RefCell::new(None) };
    static RAW_MOUSE_CTX: RefCell<Option<RawMouseHookCtx>> = const { RefCell::new(None) };
    static FOREGROUND_CTX: RefCell<Option<ForegroundHookCtx>> = const { RefCell::new(None) };
}

fn evaluate_keyboard_ctx(evt: SpotlightKeyEvent) -> Option<isize> {
    KEYBOARD_CTX.with(|cell| {
        let Ok(guard) = cell.try_borrow() else {
            return None;
        };
        let ctx = guard.as_ref()?;
        let flags = ctx.spotlight_flags.load(Ordering::Acquire);
        let config = SpotlightKeyboardConfig {
            enabled: (flags & 1) != 0,
            fallback: (flags & 2) != 0,
            open: (flags & 4) != 0,
            escape_session: ctx.escape_session,
        };
        let Ok(mut state) = ctx.state.try_borrow_mut() else {
            return None;
        };
        let act = state.process(config, evt);
        match act {
            SpotlightKeyboardAction::Toggle | SpotlightKeyboardAction::Escape => {
                let _ = ctx
                    .queue
                    .push(ShellEvent::SpotlightKeyAction { action: act as i32 });
                Some(1isize)
            }
            SpotlightKeyboardAction::Suppress => Some(1isize),
            SpotlightKeyboardAction::None => None,
        }
    })
}

unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ll_keyboard_proc_inner(code, wparam, lparam)
    }))
    // SAFETY: Forwarding to `CallNextHookEx` completes the hook chain if Rust unwinds.
    .unwrap_or_else(|_| unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) })
}

fn ll_keyboard_proc_inner(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && lparam != 0 {
        // SAFETY: When `code >= 0`, Win32 passes a valid `KBDLLHOOKSTRUCT` pointer in `lparam`.
        let kb = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        let evt = SpotlightKeyEvent {
            vk_code: kb.vkCode,
            flags: kb.flags,
            time: kb.time,
            message: u32::try_from(wparam & 0xFFFF_FFFF)
                .unwrap_or(0)
                .cast_signed(),
        };
        if let Some(consumed) = evaluate_keyboard_ctx(evt) {
            return consumed;
        }
    }
    let hhook = KEYBOARD_CTX.with(|c| {
        c.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().map(|x| x.hhook))
            .unwrap_or(std::ptr::null_mut())
    });
    // SAFETY: Forwarding to `CallNextHookEx` completes the Windows low-level hook chain contract.
    unsafe { CallNextHookEx(hhook, code, wparam, lparam) }
}

fn point_inside_hwnd(hwnd: isize, pt: POINT) -> bool {
    if hwnd == 0 {
        return false;
    }
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: `rc` is a valid stack `RECT` and `GetWindowRect` handles stale HWNDs safely.
    let ok = unsafe { GetWindowRect(hwnd as HWND, &raw mut rc) };
    ok != 0 && pt.x >= rc.left && pt.x <= rc.right && pt.y >= rc.top && pt.y <= rc.bottom
}

fn dispatch_raw_left_click(pt: POINT, msg_time: u32) {
    RAW_MOUSE_CTX.with(|cell| {
        if let Some(ctx) = cell.borrow().as_ref()
            && !point_inside_hwnd(ctx.excluded_hwnd.load(Ordering::Acquire), pt)
        {
            let _ = ctx.queue.push(ShellEvent::RawLeftClick {
                x: pt.x,
                y: pt.y,
                msg_time,
            });
        }
    });
}

fn handle_raw_input_packet(lparam: LPARAM) {
    let mut raw_buf = [0u8; 64];
    let mut size = u32::try_from(raw_buf.len()).unwrap_or(64);
    let header_size = u32::try_from(std::mem::size_of::<RAWINPUTHEADER>()).unwrap_or(24);
    // SAFETY: Stack buffer `raw_buf` is large enough for any standard mouse `RAWINPUT` packet.
    let copied = unsafe {
        GetRawInputData(
            lparam as HRAWINPUT,
            RID_INPUT,
            raw_buf.as_mut_ptr().cast(),
            &raw mut size,
            header_size,
        )
    };
    let packet_len = if copied == u32::MAX {
        0usize
    } else {
        usize::try_from(copied).unwrap_or(0).min(raw_buf.len())
    };
    let ptr_sz = i32::try_from(std::mem::size_of::<usize>()).unwrap_or(8);
    if !is_raw_mouse_left_button_down(&raw_buf[..packet_len], ptr_sz) {
        return;
    }
    // SAFETY: Both queries refer to the WM_INPUT just dequeued by this thread,
    // even if the pointer has moved while the message was waiting.
    let (packed, msg_time) = unsafe { (GetMessagePos(), GetMessageTime().cast_unsigned()) };
    let (x, y) = decode_message_position(packed);
    dispatch_raw_left_click(POINT { x, y }, msg_time);
}

unsafe extern "system" fn raw_mouse_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if msg == WM_INPUT && lparam != 0 {
            handle_raw_input_packet(lparam);
        }
    }));
    // SAFETY: Standard default message handler fallback for our message-only window.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn foreground_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        foreground_event_proc_inner(event, hwnd as isize);
    }));
}

fn foreground_event_proc_inner(event: u32, hwnd_val: isize) {
    FOREGROUND_CTX.with(|cell| {
        let Ok(guard) = cell.try_borrow() else {
            return;
        };
        let Some(ctx) = guard.as_ref() else {
            return;
        };
        if !should_process_foreground_event(event, hwnd_val as i64, ctx.notch_hwnd as i64) {
            return;
        }
        let notch_monitor = fullscreen_get_window_monitor(ctx.notch_hwnd);
        let ftype = fullscreen_classify_for_hwnd(hwnd_val, ctx.notch_hwnd, notch_monitor);
        let hide = should_hide_for_fullscreen_type(ftype, ctx.policy);
        let _ = ctx.queue.push(ShellEvent::ForegroundChanged {
            hwnd: hwnd_val as i64,
            fullscreen_type: ftype as i32,
            should_hide: hide,
        });
    });
}

fn should_inspect_reorder_event(event: u32, hwnd: HWND, id_object: i32) -> bool {
    if hwnd.is_null() {
        return false;
    }
    if event == EVENT_OBJECT_SHOW {
        return id_object == OBJID_WINDOW;
    }
    if event != EVENT_OBJECT_REORDER {
        return false;
    }
    if id_object == OBJID_WINDOW {
        return true;
    }
    // Top-level `SetWindowPos` Z-order changes emit `EVENT_OBJECT_REORDER` on the desktop
    // container with `OBJID_CLIENT`.
    // SAFETY: `GetDesktopWindow` has no preconditions and returns the desktop HWND.
    id_object == OBJID_CLIENT && hwnd == unsafe { GetDesktopWindow() }
}

fn try_acquire_reorder_slot(last_ms: &AtomicU64, now_ms: u64) -> bool {
    let prev = last_ms.load(Ordering::Relaxed);
    if prev != u64::MAX && now_ms.saturating_sub(prev) < REORDER_THROTTLE_MS {
        return false;
    }
    last_ms
        .compare_exchange(prev, now_ms, Ordering::AcqRel, Ordering::Relaxed)
        .is_ok()
}

fn topmost_obscurer_hwnd(target: HWND) -> Option<isize> {
    // SAFETY: User32 visibility, style, and sibling queries tolerate arbitrary HWNDs safely.
    let prev = unsafe {
        if IsWindowVisible(target) == 0 {
            return None;
        }
        let ex_style = GetWindowLongW(target, GWL_EXSTYLE).cast_unsigned();
        if (ex_style & WS_EX_TOPMOST) == 0 {
            return None;
        }
        GetWindow(target, GW_HWNDPREV)
    };
    (!prev.is_null()).then_some(prev as isize)
}

unsafe extern "system" fn reorder_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        reorder_event_proc_inner(event, hwnd, id_object);
    }));
}

fn reorder_event_proc_inner(event: u32, hwnd: HWND, id_object: i32) {
    if !should_inspect_reorder_event(event, hwnd, id_object) {
        return;
    }
    FOREGROUND_CTX.with(|cell| {
        let Ok(guard) = cell.try_borrow() else {
            return;
        };
        let Some(ctx) = guard.as_ref() else {
            return;
        };
        let target_hwnd = ctx.notch_hwnd;
        let hwnd_val = hwnd as isize;
        if target_hwnd == 0 || hwnd_val == target_hwnd {
            return;
        }
        let Some(obscurer) = topmost_obscurer_hwnd(target_hwnd as HWND) else {
            return;
        };
        // SAFETY: `GetTickCount64` has no preconditions and returns monotonic milliseconds.
        let now_ms = unsafe { GetTickCount64() };
        if try_acquire_reorder_slot(&ctx.last_reorder_ms, now_ms) {
            let _ = ctx.queue.push(ShellEvent::TopmostObscured {
                hwnd: obscurer as i64,
            });
        }
    });
}

fn run_message_pump(stop: &AtomicBool) {
    let mut msg = MSG::default();
    while !stop.load(Ordering::Acquire) {
        // SAFETY: `msg` is valid stack storage on the dedicated hook worker thread.
        let status = unsafe { GetMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0) };
        if status <= 0 {
            break;
        }
        // SAFETY: `msg` was populated by `GetMessageW`.
        unsafe {
            TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }
    }
}

struct KeyboardWorkerLaunch {
    queue: Arc<EventQueue<ShellEvent>>,
    spotlight_flags: Arc<AtomicU32>,
    escape_session: i32,
}

struct StartupWait<'a> {
    stop: &'a AtomicBool,
    stop_event: Option<&'a OwnedWinHandle>,
    done_rx: &'a Receiver<()>,
}

impl<'a> StartupWait<'a> {
    fn new(stop: &'a AtomicBool, done_rx: &'a Receiver<()>) -> Self {
        Self {
            stop,
            stop_event: None,
            done_rx,
        }
    }

    fn with_stop_event(
        stop: &'a AtomicBool,
        stop_event: &'a OwnedWinHandle,
        done_rx: &'a Receiver<()>,
    ) -> Self {
        Self {
            stop,
            stop_event: Some(stop_event),
            done_rx,
        }
    }
}

fn wait_worker_startup<T>(
    rx: &Receiver<Result<T, VnCoreError>>,
    wait: &StartupWait<'_>,
    join: JoinHandle<()>,
) -> Result<(T, WorkerJoinSlot), VnCoreError> {
    match rx.recv_timeout(WORKER_WAIT_TIMEOUT) {
        Ok(Ok(val)) => Ok((val, Mutex::new(Some(join)))),
        Ok(Err(err)) => {
            wait.stop.store(true, Ordering::Release);
            if let Some(ev) = wait.stop_event {
                ev.signal();
            }
            let mutex = Mutex::new(Some(join));
            join_with_timeout(wait.done_rx, &mutex);
            Err(err)
        }
        Err(_) => {
            wait.stop.store(true, Ordering::Release);
            if let Some(ev) = wait.stop_event {
                ev.signal();
            }
            let mutex = Mutex::new(Some(join));
            join_with_timeout(wait.done_rx, &mutex);
            Err(VnCoreError::Failure(
                "hook thread timed out during startup".to_owned(),
            ))
        }
    }
}

fn ensure_thread_message_queue() {
    let mut msg = MSG::default();
    // SAFETY: `PeekMessageW(..., PM_NOREMOVE)` forces Win32 thread message queue creation before
    // returning `GetCurrentThreadId()` so `PostThreadMessageW(WM_QUIT)` cannot race startup.
    unsafe {
        let _ = PeekMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
    }
}

fn keyboard_worker_body(
    launch: KeyboardWorkerLaunch,
    stop: &AtomicBool,
    tx: &Sender<Result<u32, VnCoreError>>,
) {
    // SAFETY: Installs a global `WH_KEYBOARD_LL` hook owned by this message-pump thread.
    let hhook = unsafe {
        SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(ll_keyboard_proc),
            std::ptr::null_mut(),
            0,
        )
    };
    if hhook.is_null() {
        let _ = tx.send(Err(VnCoreError::Failure(
            "SetWindowsHookExW failed".to_owned(),
        )));
        return;
    }
    KEYBOARD_CTX.with(|cell| {
        *cell.borrow_mut() = Some(KeyboardHookCtx {
            queue: launch.queue,
            spotlight_flags: launch.spotlight_flags,
            escape_session: launch.escape_session,
            state: RefCell::new(SpotlightKeyboardState::default()),
            hhook,
        });
    });
    ensure_thread_message_queue();
    // SAFETY: `GetCurrentThreadId` returns the calling OS thread ID.
    let _ = tx.send(Ok(unsafe { GetCurrentThreadId() }));
    run_message_pump(stop);
    KEYBOARD_CTX.with(|cell| *cell.borrow_mut() = None);
    // SAFETY: `hhook` was installed on this exact thread and is unhooked before exit.
    unsafe {
        let _ = UnhookWindowsHookEx(hhook);
    }
}

/// Installs a dedicated OS-thread low-level keyboard hook forwarding Spotlight events to `queue`.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] when thread spawning or `SetWindowsHookExW` fails.
pub fn install_keyboard_hook(
    queue: Arc<EventQueue<ShellEvent>>,
    config: SpotlightKeyboardConfig,
) -> Result<i64, VnCoreError> {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_worker = Arc::clone(&stop);
    let initial_flags = u32::from(config.enabled)
        | (u32::from(config.fallback) << 1)
        | (u32::from(config.open) << 2);
    let spotlight_flags = Arc::new(AtomicU32::new(initial_flags));
    let launch = KeyboardWorkerLaunch {
        queue,
        spotlight_flags: Arc::clone(&spotlight_flags),
        escape_session: config.escape_session,
    };
    let (tx, rx) = bounded::<Result<u32, VnCoreError>>(1);
    let (done_tx, done_rx) = bounded::<()>(1);
    let raw_join = thread::Builder::new()
        .name("vnotch-kbd-hook".to_owned())
        .stack_size(256 * 1024)
        .spawn(move || {
            let _done = SignalOnDrop(done_tx);
            keyboard_worker_body(launch, &stop_worker, &tx);
        })
        .map_err(|_| VnCoreError::Failure("failed to spawn keyboard hook thread".to_owned()))?;
    let (thread_id, join) = wait_worker_startup(&rx, &StartupWait::new(&stop, &done_rx), raw_join)?;
    INPUT_HOOKS.insert(InputHookHandle {
        stop,
        thread_id,
        excluded_hwnd: Arc::new(AtomicIsize::new(0)),
        spotlight_flags,
        done_rx,
        join,
    })
}

fn ensure_raw_mouse_class(
    class_name: &[u16],
    wnd_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClassInfoExW, RegisterClassExW, WNDCLASSEXW,
    };
    let cb_size = u32::try_from(std::mem::size_of::<WNDCLASSEXW>()).unwrap_or(80);
    let wc = WNDCLASSEXW {
        cbSize: cb_size,
        lpfnWndProc: Some(wnd_proc),
        lpszClassName: class_name.as_ptr(),
        ..Default::default()
    };
    let mut existing = WNDCLASSEXW {
        cbSize: cb_size,
        ..Default::default()
    };
    // SAFETY: `class_name` is NUL-terminated UTF-16.
    unsafe {
        if GetClassInfoExW(std::ptr::null_mut(), class_name.as_ptr(), &raw mut existing) == 0 {
            let _ = RegisterClassExW(&raw const wc);
        }
    }
}

fn create_message_only_sink(
    wnd_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
) -> Result<HWND, VnCoreError> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GWLP_WNDPROC, SetWindowLongPtrW};
    let class_name: Vec<u16> = b"VNotchRawMouseSink\0"
        .iter()
        .copied()
        .map(u16::from)
        .collect();
    ensure_raw_mouse_class(&class_name, wnd_proc);
    // SAFETY: Create a `HWND_MESSAGE` window owned by this thread.
    let hwnd = unsafe {
        let h = CreateWindowExW(
            0,
            class_name.as_ptr(),
            std::ptr::null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        );
        if !h.is_null() {
            let _ = SetWindowLongPtrW(h, GWLP_WNDPROC, wnd_proc as *const () as isize);
        }
        h
    };
    if hwnd.is_null() {
        return Err(VnCoreError::Failure(
            "CreateWindowExW(HWND_MESSAGE) failed".to_owned(),
        ));
    }
    Ok(hwnd)
}

fn raw_mouse_worker_body(
    queue: Arc<EventQueue<ShellEvent>>,
    excluded_hwnd: Arc<AtomicIsize>,
    stop: &AtomicBool,
    tx: &Sender<Result<u32, VnCoreError>>,
) {
    let Ok(hwnd) = create_message_only_sink(raw_mouse_wnd_proc) else {
        let _ = tx.send(Err(VnCoreError::Failure(
            "raw mouse sink failed".to_owned(),
        )));
        return;
    };
    let rid = RAWINPUTDEVICE {
        usUsagePage: 0x01,
        usUsage: 0x02,
        dwFlags: RIDEV_INPUTSINK,
        hwndTarget: hwnd,
    };
    let rid_sz = u32::try_from(std::mem::size_of::<RAWINPUTDEVICE>()).unwrap_or(16);
    // SAFETY: `rid` points to a valid `RAWINPUTDEVICE` for `hwnd` owned by this thread.
    if unsafe { RegisterRawInputDevices(&raw const rid, 1, rid_sz) } == 0 {
        // SAFETY: `hwnd` was created on this thread and must be destroyed before early exit.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        let _ = tx.send(Err(VnCoreError::Failure(
            "RegisterRawInputDevices failed".to_owned(),
        )));
        return;
    }
    RAW_MOUSE_CTX.with(|cell| {
        *cell.borrow_mut() = Some(RawMouseHookCtx {
            queue,
            excluded_hwnd,
        });
    });
    ensure_thread_message_queue();
    // SAFETY: `GetCurrentThreadId` returns the calling OS thread ID.
    let _ = tx.send(Ok(unsafe { GetCurrentThreadId() }));
    run_message_pump(stop);
    RAW_MOUSE_CTX.with(|cell| *cell.borrow_mut() = None);
    // SAFETY: `hwnd` was created on this exact thread and is destroyed prior to thread exit.
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

/// Installs a dedicated OS-thread raw mouse `WM_INPUT` listener pushing [`ShellEvent::RawLeftClick`].
///
/// # Errors
/// Returns [`VnCoreError::Failure`] when thread spawn, sink window creation, or `RegisterRawInputDevices` fails.
pub fn install_raw_mouse_hook(
    queue: Arc<EventQueue<ShellEvent>>,
    excluded_hwnd_initial: isize,
) -> Result<i64, VnCoreError> {
    let desktop = current_thread_desktop()?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_worker = Arc::clone(&stop);
    let excluded_hwnd = Arc::new(AtomicIsize::new(excluded_hwnd_initial));
    let excluded_worker = Arc::clone(&excluded_hwnd);
    let (tx, rx) = bounded::<Result<u32, VnCoreError>>(1);
    let (done_tx, done_rx) = bounded::<()>(1);
    let raw_join = thread::Builder::new()
        .name("vnotch-rawmouse".to_owned())
        .stack_size(256 * 1024)
        .spawn(move || {
            let _done = SignalOnDrop(done_tx);
            raw_mouse_worker_on_desktop((queue, excluded_worker, desktop), &stop_worker, &tx);
        })
        .map_err(|_| VnCoreError::Failure("failed to spawn raw mouse hook thread".to_owned()))?;
    let (thread_id, join) = wait_worker_startup(&rx, &StartupWait::new(&stop, &done_rx), raw_join)?;
    INPUT_HOOKS.insert(InputHookHandle {
        stop,
        thread_id,
        excluded_hwnd,
        spotlight_flags: Arc::new(AtomicU32::new(0)),
        done_rx,
        join,
    })
}

fn current_thread_desktop() -> Result<isize, VnCoreError> {
    // SAFETY: Queries a borrowed handle for the live calling thread; it must not be closed.
    let desktop = unsafe { GetThreadDesktop(GetCurrentThreadId()) };
    if desktop == 0 {
        return Err(VnCoreError::Failure(format!(
            "GetThreadDesktop failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(desktop)
}

fn raw_mouse_worker_on_desktop(
    (queue, excluded, desktop): (Arc<EventQueue<ShellEvent>>, Arc<AtomicIsize>, isize),
    stop: &AtomicBool,
    tx: &Sender<Result<u32, VnCoreError>>,
) {
    // SAFETY: This fresh worker owns no windows/hooks. The caller waits for startup,
    // keeping its borrowed desktop alive until this thread has attached to it.
    if unsafe { SetThreadDesktop(desktop) } == 0 {
        let _ = tx.send(Err(VnCoreError::Failure(format!(
            "SetThreadDesktop for raw mouse failed: {}",
            std::io::Error::last_os_error()
        ))));
        return;
    }
    raw_mouse_worker_body(queue, excluded, stop, tx);
}

struct ForegroundWorkerLaunch {
    queue: Arc<EventQueue<ShellEvent>>,
    notch_hwnd: isize,
    policy: FullscreenHidePolicy,
}

fn install_foreground_win_event_hook() -> HWINEVENTHOOK {
    // SAFETY: Installs an out-of-context foreground WinEvent hook on this message-pump thread.
    unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            std::ptr::null_mut(),
            Some(foreground_event_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        )
    }
}

fn install_reorder_win_event_hook() -> HWINEVENTHOOK {
    // SAFETY: Installs an out-of-context show/reorder WinEvent hook on this message-pump thread.
    unsafe {
        SetWinEventHook(
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_REORDER,
            std::ptr::null_mut(),
            Some(reorder_event_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    }
}

fn foreground_worker_body(
    launch: ForegroundWorkerLaunch,
    stop: &AtomicBool,
    tx: &Sender<Result<u32, VnCoreError>>,
) {
    let fg_hook = install_foreground_win_event_hook();
    if fg_hook.is_null() {
        let _ = tx.send(Err(VnCoreError::Failure(
            "SetWinEventHook failed".to_owned(),
        )));
        return;
    }
    let reorder_hook = install_reorder_win_event_hook();
    FOREGROUND_CTX.with(|cell| {
        *cell.borrow_mut() = Some(ForegroundHookCtx {
            queue: launch.queue,
            notch_hwnd: launch.notch_hwnd,
            policy: launch.policy,
            last_reorder_ms: AtomicU64::new(u64::MAX),
        });
    });
    ensure_thread_message_queue();
    // SAFETY: `GetCurrentThreadId` returns the calling OS thread ID.
    let _ = tx.send(Ok(unsafe { GetCurrentThreadId() }));
    run_message_pump(stop);
    FOREGROUND_CTX.with(|cell| *cell.borrow_mut() = None);
    // SAFETY: Both hooks were created on this thread and are unhooked before exit.
    unsafe {
        if !reorder_hook.is_null() {
            let _ = UnhookWinEvent(reorder_hook);
        }
        let _ = UnhookWinEvent(fg_hook);
    }
}

/// Installs a dedicated OS-thread `EVENT_SYSTEM_FOREGROUND` hook pushing [`ShellEvent::ForegroundChanged`].
///
/// # Errors
/// Returns [`VnCoreError::Failure`] when thread spawning or `SetWinEventHook` fails.
pub fn install_foreground_hook(
    queue: Arc<EventQueue<ShellEvent>>,
    notch_hwnd: isize,
    policy: FullscreenHidePolicy,
) -> Result<i64, VnCoreError> {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_worker = Arc::clone(&stop);
    let launch = ForegroundWorkerLaunch {
        queue,
        notch_hwnd,
        policy,
    };
    let (tx, rx) = bounded::<Result<u32, VnCoreError>>(1);
    let (done_tx, done_rx) = bounded::<()>(1);
    let raw_join = thread::Builder::new()
        .name("vnotch-fghook".to_owned())
        .stack_size(256 * 1024)
        .spawn(move || {
            let _done = SignalOnDrop(done_tx);
            foreground_worker_body(launch, &stop_worker, &tx);
        })
        .map_err(|_| VnCoreError::Failure("failed to spawn foreground hook thread".to_owned()))?;
    let (thread_id, join) = wait_worker_startup(&rx, &StartupWait::new(&stop, &done_rx), raw_join)?;
    INPUT_HOOKS.insert(InputHookHandle {
        stop,
        thread_id,
        excluded_hwnd: Arc::new(AtomicIsize::new(0)),
        spotlight_flags: Arc::new(AtomicU32::new(0)),
        done_rx,
        join,
    })
}

/// Updates Spotlight keyboard hook flags (`bit0=enabled, bit1=fallback, bit2=open`).
///
/// # Errors
/// Returns [`VnCoreError::InvalidArgument`] if `handle` does not refer to a live input hook.
pub fn set_keyboard_spotlight_config(handle: i64, flags: u32) -> Result<(), VnCoreError> {
    let lease = INPUT_HOOKS
        .acquire(handle)
        .ok_or(VnCoreError::InvalidArg("unknown input hook handle"))?;
    lease.spotlight_flags.store(flags, Ordering::Release);
    Ok(())
}

/// Updates the excluded WPF window HWND for an active raw-mouse hook handle.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `handle` does not refer to a live input hook.
pub fn set_raw_mouse_excluded_hwnd(handle: i64, excluded_hwnd: isize) -> Result<(), VnCoreError> {
    let lease = INPUT_HOOKS
        .acquire(handle)
        .ok_or(VnCoreError::InvalidArg("unknown input hook handle"))?;
    lease.excluded_hwnd.store(excluded_hwnd, Ordering::Release);
    Ok(())
}

/// Destroys a hook handle (`0` returns `false`; active handle unhooks and joins its worker thread).
#[must_use]
pub fn destroy_input_hook(handle: i64) -> bool {
    INPUT_HOOKS.remove(handle)
}

/// Active Win32 registry key watch handle stored in [`REGISTRY_WATCHES`].
pub struct RegistryWatchHandle {
    stop: Arc<AtomicBool>,
    stop_event: Arc<OwnedWinHandle>,
    changed: Arc<AtomicBool>,
    done_rx: Receiver<()>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for RegistryWatchHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.stop_event.signal();
        join_with_timeout(&self.done_rx, &self.join);
    }
}

static REGISTRY_WATCHES: HandleRegistry<RegistryWatchHandle> = HandleRegistry::new();

struct RegistryWorkerParams {
    hkey: OwnedRegKey,
    notify_event: OwnedWinHandle,
    stop_event: Arc<OwnedWinHandle>,
    caller_signal: Option<OwnedWinHandle>,
    stop: Arc<AtomicBool>,
    changed: Arc<AtomicBool>,
    queue: Option<Arc<EventQueue<ShellEvent>>>,
    watch_tag: u64,
}

/// Request parameters for starting a registry change watcher thread.
pub struct RegistryWatchParams {
    /// Root registry HKEY (`0` defaults to `HKEY_CURRENT_USER`).
    pub root_hkey: isize,
    /// Optional Win32 event handle duplicated and signalled on change.
    pub caller_signal_handle: isize,
    /// Optional M04 shell event queue receiving [`ShellEvent::RegistryChanged`].
    pub queue: Option<Arc<EventQueue<ShellEvent>>>,
    /// Caller tag emitted alongside [`ShellEvent::RegistryChanged`].
    pub watch_tag: u64,
}

fn emit_registry_change(params: &RegistryWorkerParams) {
    params.changed.store(true, Ordering::Release);
    if let Some(ref sig) = params.caller_signal {
        sig.signal();
    }
    if let Some(ref q) = params.queue {
        let _ = q.push(ShellEvent::RegistryChanged {
            watch_tag: params.watch_tag,
        });
    }
}

fn registry_watch_worker(
    params: &RegistryWorkerParams,
    ready_tx: &Sender<Result<(), VnCoreError>>,
) {
    let filter = REG_NOTIFY_CHANGE_LAST_SET | REG_NOTIFY_CHANGE_NAME;
    let handles = [params.notify_event.raw(), params.stop_event.raw()];
    let mut signaled_ready = false;
    while !params.stop.load(Ordering::Acquire) {
        // SAFETY: `hkey` and `notify_event` remain valid for the duration of the async watch.
        let status = unsafe {
            RegNotifyChangeKeyValue(
                params.hkey.0 as HKEY,
                TRUE,
                filter,
                params.notify_event.raw(),
                TRUE,
            )
        };
        if status != 0 {
            if !signaled_ready {
                let _ = ready_tx.send(Err(VnCoreError::Failure(format!(
                    "RegNotifyChangeKeyValue failed: {status}"
                ))));
            }
            break;
        }
        if !signaled_ready {
            signaled_ready = true;
            let _ = ready_tx.send(Ok(()));
        }
        // SAFETY: Both event handles in `handles` are valid non-null Win32 events owned here.
        let waited = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, u32::MAX) };
        if params.stop.load(Ordering::Acquire) || waited != WAIT_OBJECT_0 {
            break;
        }
        emit_registry_change(params);
    }
}

fn open_watch_key(root_hkey: isize, subkey_wide_nul: &[u16]) -> Result<OwnedRegKey, VnCoreError> {
    if subkey_wide_nul.is_empty() || *subkey_wide_nul.last().unwrap_or(&0) != 0 {
        return Err(VnCoreError::InvalidArg("subkey must be NUL-terminated"));
    }
    let root = if root_hkey == 0 {
        HKEY_CURRENT_USER
    } else {
        root_hkey as HKEY
    };
    let mut opened: HKEY = std::ptr::null_mut();
    // SAFETY: `subkey_wide_nul` is NUL-terminated UTF-16 and `opened` receives the opened `HKEY`.
    let status = unsafe {
        RegOpenKeyExW(
            root,
            subkey_wide_nul.as_ptr(),
            0,
            KEY_NOTIFY | KEY_READ,
            &raw mut opened,
        )
    };
    if status != 0 || opened.is_null() {
        return Err(VnCoreError::Failure("RegOpenKeyExW failed".to_owned()));
    }
    Ok(OwnedRegKey(opened as isize))
}

/// Starts a registry change watcher thread returning an opaque handle.
///
/// Initial `consume_registry_watch` returns `true` once, matching legacy `RegistryChangeMonitor`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] or [`VnCoreError::Failure`] when inputs or Win32 calls fail.
pub fn create_registry_watch(
    subkey_wide_nul: &[u16],
    params: RegistryWatchParams,
) -> Result<i64, VnCoreError> {
    let worker_params = RegistryWorkerParams {
        hkey: open_watch_key(params.root_hkey, subkey_wide_nul)?,
        notify_event: OwnedWinHandle::create_event(false)?,
        stop_event: Arc::new(OwnedWinHandle::create_event(true)?),
        caller_signal: OwnedWinHandle::duplicate_from_caller(params.caller_signal_handle)?,
        stop: Arc::new(AtomicBool::new(false)),
        changed: Arc::new(AtomicBool::new(true)),
        queue: params.queue,
        watch_tag: params.watch_tag,
    };
    let stop = Arc::clone(&worker_params.stop);
    let stop_event = Arc::clone(&worker_params.stop_event);
    let changed = Arc::clone(&worker_params.changed);
    let (ready_tx, ready_rx) = bounded::<Result<(), VnCoreError>>(1);
    let (done_tx, done_rx) = bounded::<()>(1);
    let raw_join = thread::Builder::new()
        .name("vnotch-regwatch".to_owned())
        .stack_size(256 * 1024)
        .spawn(move || {
            let _done = SignalOnDrop(done_tx);
            registry_watch_worker(&worker_params, &ready_tx);
        })
        .map_err(|_| VnCoreError::Failure("failed to spawn registry watch thread".to_owned()))?;
    let ((), join) = wait_worker_startup(
        &ready_rx,
        &StartupWait::with_stop_event(&stop, &stop_event, &done_rx),
        raw_join,
    )?;
    REGISTRY_WATCHES.insert(RegistryWatchHandle {
        stop,
        stop_event,
        changed,
        done_rx,
        join,
    })
}

/// Atomically reads and clears the pending change flag on a registry watch handle.
#[must_use]
pub fn consume_registry_watch(handle: i64) -> Option<bool> {
    let lease = REGISTRY_WATCHES.acquire(handle)?;
    Some(lease.changed.swap(false, Ordering::AcqRel))
}

/// Closes a registry watch handle (`false` if handle was unknown).
#[must_use]
pub fn destroy_registry_watch(handle: i64) -> bool {
    REGISTRY_WATCHES.remove(handle)
}

#[cfg(all(test, not(miri)))]
mod tests {
    use std::time::{Duration, Instant};

    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_ALL_ACCESS, REG_DWORD, REG_OPTION_NON_VOLATILE, RegCloseKey,
        RegCreateKeyExW, RegDeleteTreeW, RegLoadAppKeyW, RegOverridePredefKey, RegSetValueExW,
    };

    use super::{
        GetThreadDesktop, RegistryWatchParams, SetThreadDesktop, consume_registry_watch,
        create_registry_watch, destroy_registry_watch,
    };
    use crate::events::{EventQueue, ShellEvent};

    #[link(name = "user32")]
    unsafe extern "system" {
        fn CloseDesktop(desktop: isize) -> i32;
        fn CreateDesktopW(
            name: *const u16,
            device: *const u16,
            mode: *const std::ffi::c_void,
            flags: u32,
            access: u32,
            security: *const std::ffi::c_void,
        ) -> isize;
        fn GetUserObjectInformationW(
            handle: isize,
            index: i32,
            info: *mut std::ffi::c_void,
            length: u32,
            needed: *mut u32,
        ) -> i32;
    }

    fn desktop_name(desktop: isize) -> Result<String, std::string::FromUtf16Error> {
        let mut name = [0u16; 256];
        let mut needed = 0;
        // SAFETY: The desktop is live and the output holds the advertised 512 bytes.
        let success = unsafe {
            GetUserObjectInformationW(desktop, 2, name.as_mut_ptr().cast(), 512, &raw mut needed)
        };
        assert_ne!(success, 0);
        let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        String::from_utf16(&name[..end])
    }

    fn create_test_desktop() -> isize {
        let name: Vec<u16> = format!("VNotchRawMouseTest-{}", std::process::id())
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: Creates a private test desktop without SwitchDesktop access; all pointers are valid or null.
        let desktop = unsafe {
            CreateDesktopW(
                name.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                0x01ff & !0x0100,
                std::ptr::null(),
            )
        };
        assert_ne!(desktop, 0);
        desktop
    }

    #[test]
    fn raw_mouse_worker_uses_the_callers_desktop() {
        let desktop = create_test_desktop();
        let result = std::thread::spawn(move || {
            // SAFETY: This new thread has no windows/hooks and desktop remains open until it exits.
            assert_ne!(unsafe { SetThreadDesktop(desktop) }, 0);
            let queue = std::sync::Arc::new(EventQueue::new(16, 0, 0));
            let hook = super::install_raw_mouse_hook(queue, 0).unwrap();
            let worker = super::INPUT_HOOKS.acquire(hook).unwrap();
            // SAFETY: Both threads are alive and their desktop handles are borrowed only for this query.
            let names = unsafe {
                (
                    desktop_name(GetThreadDesktop(super::GetCurrentThreadId())).unwrap(),
                    desktop_name(GetThreadDesktop(worker.thread_id)).unwrap(),
                )
            };
            drop(worker);
            assert!(super::destroy_input_hook(hook));
            names
        })
        .join();
        // SAFETY: The test thread and its hook worker have both terminated; this is our owned desktop handle.
        assert_ne!(unsafe { CloseDesktop(desktop) }, 0);
        let (caller, worker) = result.unwrap();
        assert_eq!(worker, caller);
    }

    struct EphemeralHkcuKey {
        subkey_wide: Vec<u16>,
        hkey: HKEY,
    }

    struct TestRegistryOverride(HKEY);

    impl TestRegistryOverride {
        fn open() -> Option<Self> {
            use std::os::windows::ffi::OsStrExt;
            let path = std::env::var_os("VNOTCH_TEST_HKCU_HIVE")?;
            let path: Vec<u16> = path.encode_wide().chain(std::iter::once(0)).collect();
            let mut hkey = std::ptr::null_mut();
            // SAFETY: The test runner supplies a private hive; the UTF-16 path is terminated and the output is valid.
            let status =
                unsafe { RegLoadAppKeyW(path.as_ptr(), &raw mut hkey, KEY_ALL_ACCESS, 1, 0) };
            assert_eq!(status, 0, "load isolated test hive");
            let guard = Self(hkey);
            // SAFETY: hkey remains open for the guard's lifetime and the override affects this test process only.
            assert_eq!(unsafe { RegOverridePredefKey(HKEY_CURRENT_USER, hkey) }, 0);
            Some(guard)
        }
    }

    impl Drop for TestRegistryOverride {
        fn drop(&mut self) {
            // SAFETY: Restores this process's predefined key before closing its private hive handle.
            let (restored, closed) = unsafe {
                (
                    RegOverridePredefKey(HKEY_CURRENT_USER, std::ptr::null_mut()),
                    RegCloseKey(self.0),
                )
            };
            assert_eq!(restored, 0, "restore process registry root");
            assert_eq!(closed, 0, "close private test hive");
        }
    }

    impl EphemeralHkcuKey {
        fn create(name: &str) -> Self {
            let subkey_wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            let mut hkey: HKEY = std::ptr::null_mut();
            // SAFETY: `subkey_wide` is NUL-terminated UTF-16 and `hkey` receives the created handle.
            let status = unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    subkey_wide.as_ptr(),
                    0,
                    std::ptr::null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_ALL_ACCESS,
                    std::ptr::null(),
                    &raw mut hkey,
                    std::ptr::null_mut(),
                )
            };
            assert_eq!(status, 0);
            Self { subkey_wide, hkey }
        }

        fn write_dword(&self, value: u32) {
            let name: Vec<u16> = "Tick".encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = value.to_le_bytes();
            // SAFETY: `self.hkey` is open with `KEY_ALL_ACCESS`, `name` is NUL-terminated, and `bytes` is 4 bytes.
            let status = unsafe {
                RegSetValueExW(self.hkey, name.as_ptr(), 0, REG_DWORD, bytes.as_ptr(), 4)
            };
            assert_eq!(status, 0);
        }
    }

    impl Drop for EphemeralHkcuKey {
        fn drop(&mut self) {
            // SAFETY: `self.hkey` is open and `self.subkey_wide` is NUL-terminated.
            unsafe {
                let _ = RegCloseKey(self.hkey);
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, self.subkey_wide.as_ptr());
            }
        }
    }

    fn verify_single_regwatch_iteration(key: &EphemeralHkcuKey, iter: u32) {
        let queue = std::sync::Arc::new(EventQueue::new(16, 0, 0));
        let created = create_registry_watch(
            &key.subkey_wide,
            RegistryWatchParams {
                root_hkey: 0,
                caller_signal_handle: 0,
                queue: Some(std::sync::Arc::clone(&queue)),
                watch_tag: u64::from(iter),
            },
        );
        assert!(created.is_ok(), "create_registry_watch failed: {created:?}");
        let Ok(handle) = created else { return };

        assert_eq!(consume_registry_watch(handle), Some(true));
        assert_eq!(consume_registry_watch(handle), Some(false));
        key.write_dword(iter);

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut events = Vec::new();
        let (mut seen_consume, mut seen_event) = (false, false);
        while Instant::now() < deadline {
            seen_consume |= consume_registry_watch(handle) == Some(true);
            let _ = queue.drain_into(&mut events, 8);
            seen_event |= events.iter().any(|ev| {
                matches!(ev, ShellEvent::RegistryChanged { watch_tag } if *watch_tag == u64::from(iter))
            });
            if seen_consume && seen_event {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(destroy_registry_watch(handle));
        assert!(seen_consume && seen_event, "missed write {iter}");
    }

    #[test]
    #[ignore = "Run alone with VNOTCH_TEST_HKCU_HIVE because the override is process-wide"]
    fn preview_startup_is_independent_and_reversible() {
        use crate::sys::m04::process_startup::{
            PreviewStartup, startup_is_enabled, startup_set_enabled_u16,
        };
        let registry = TestRegistryOverride::open();
        assert!(registry.is_some(), "requires private HKCU");
        let installed = r"C:\Program Files\V-Notch\V-Notch.exe"
            .encode_utf16()
            .collect::<Vec<_>>();
        startup_set_enabled_u16(true, &installed).unwrap();
        assert!(startup_is_enabled());
        let original = PreviewStartup::read().unwrap();
        assert!(!original.enabled());
        original.set_enabled(true).unwrap();
        let applied = PreviewStartup::read().unwrap();
        assert!(applied.enabled());
        applied.set_enabled(false).unwrap();
        assert!(!PreviewStartup::read().unwrap().enabled());
        applied.set_enabled(true).unwrap();
        assert!(PreviewStartup::read().unwrap().enabled());
        original.set_enabled(false).unwrap();
        assert!(!PreviewStartup::read().unwrap().enabled());
        assert!(startup_is_enabled());
        startup_set_enabled_u16(false, &[]).unwrap();
    }

    #[test]
    fn rapid_create_write_consume_never_misses_immediate_write() {
        let _registry = TestRegistryOverride::open();
        let subkey = format!(
            "Software\\VNotch.Tests\\RegWatchArmRace-{}",
            std::process::id()
        );
        let key = EphemeralHkcuKey::create(&subkey);
        for iter in 0..10u32 {
            verify_single_regwatch_iteration(&key, iter);
        }
    }

    #[test]
    fn reorder_throttle_enforces_16ms_window() {
        use std::sync::atomic::AtomicU64;

        let last = AtomicU64::new(u64::MAX);
        assert!(super::try_acquire_reorder_slot(&last, 0));
        assert!(!super::try_acquire_reorder_slot(&last, 15));
        assert!(super::try_acquire_reorder_slot(&last, 16));
        assert!(!super::try_acquire_reorder_slot(&last, 20));
        assert!(super::try_acquire_reorder_slot(&last, 32));
    }

    #[test]
    fn reorder_event_filter_enforces_window_and_desktop_client_only() {
        let fake_hwnd = 1_isize as super::HWND;
        let show = super::EVENT_OBJECT_SHOW;
        let reorder = super::EVENT_OBJECT_REORDER;
        let win = super::OBJID_WINDOW;
        let client = super::OBJID_CLIENT;

        assert!(!super::should_inspect_reorder_event(
            reorder,
            std::ptr::null_mut(),
            win
        ));
        assert!(super::should_inspect_reorder_event(show, fake_hwnd, win));
        assert!(!super::should_inspect_reorder_event(
            show, fake_hwnd, client
        ));
        assert!(super::should_inspect_reorder_event(reorder, fake_hwnd, win));
        assert!(!super::should_inspect_reorder_event(
            reorder, fake_hwnd, client
        ));
        assert!(!super::should_inspect_reorder_event(0x8003, fake_hwnd, win));
        // SAFETY: `GetDesktopWindow` has no preconditions and returns the desktop HWND.
        let desktop = unsafe { super::GetDesktopWindow() };
        assert!(super::should_inspect_reorder_event(
            reorder, desktop, client
        ));
    }
}
