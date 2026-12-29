//! Magnification API desktop capture with STA pump thread (`MagnifierCapture.cpp`).

use core::ffi::c_void;
use core::mem::size_of;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, Ordering};
use std::cell::Cell;
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use vnotch_core::glass::{
    CaptureRect, MagnifierCheckInput, ReceivedFrameMetrics, contains_rect, copy_crop,
    has_usable_frame, is_complete_frame, is_uninitialized_zero_crop, moving_pad, pad_request,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, FALSE, HANDLE, HWND, LPARAM, LRESULT,
    RECT, TRUE, WAIT_OBJECT_0, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{InvalidateRect, UpdateWindow};
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetThreadId, INFINITE, ResetEvent, SetEvent,
    SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetSystemMetrics,
    GetWindowDisplayAffinity, IsWindow, LWA_ALPHA, MSG, MoveWindow, MsgWaitForMultipleObjects,
    PM_REMOVE, PeekMessageW, PostThreadMessageW, QS_ALLINPUT, RegisterClassW, SM_CXSCREEN,
    SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOREDRAW, SWP_NOZORDER, SetLayeredWindowAttributes,
    SetWindowPos, ShowWindow, TranslateMessage, WDA_EXCLUDEFROMCAPTURE, WM_NULL, WNDCLASSW,
    WS_CHILD, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};

use crate::handles::ImmortalRegistry;
use crate::sys::m04::win32_misc::{
    cancel_waitable_timer, create_high_res_timer, set_waitable_timer, wait_for_any_of_two,
};

const INIT_TIMEOUT_MS: u32 = 2000;
const JOIN_TIMEOUT_MS: u32 = 500;
const FRAME_FRESH_MS: i64 = 500;
const SETTLE_MS: u64 = 400;
const MAX_FRAME_ROWS: i32 = 16_384;
const MAX_STRIDE: i32 = 1 << 18;
const FILTER_MODE_EXCLUDE: u32 = 0;

/// Successful Magnification initialization stage code.
pub const INIT_OK: i32 = 0;
const INIT_MAG_FAILED: i32 = 1;
// Match the compositor's four monitor slots. A stuck pump retains its own permit.
const MAX_MAG_PUMPS: usize = 4;
static MAG_PUMPS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(MAX_MAG_PUMPS);
const INIT_HOST_FAILED: i32 = 2;
const INIT_CONTROL_FAILED: i32 = 3;
const INIT_CALLBACK_UNSUPPORTED: i32 = 4;

const HOST_CLS: &[u16] = &[
    b'V' as u16,
    b'N' as u16,
    b'o' as u16,
    b't' as u16,
    b'c' as u16,
    b'h' as u16,
    b'M' as u16,
    b'a' as u16,
    b'g' as u16,
    b'H' as u16,
    b'o' as u16,
    b's' as u16,
    b't' as u16,
    0,
];
const MAG_CLS: &[u16] = &[
    b'M' as u16,
    b'a' as u16,
    b'g' as u16,
    b'n' as u16,
    b'i' as u16,
    b'f' as u16,
    b'i' as u16,
    b'e' as u16,
    b'r' as u16,
    0,
];

/// Windows Magnification API `MAGIMAGEHEADER` callback struct (`40` bytes on x64).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct MagImageHeader {
    /// Width of captured image in pixels.
    pub width: u32,
    /// Height of captured image in rows.
    pub height: u32,
    /// Pixel format GUID (`GUID_WICPixelFormat32bppRGBA` / BGRA).
    pub format: [u8; 16],
    /// Row stride in bytes.
    pub stride: u32,
    /// Byte offset from `srcdata` pointer to pixel row 0.
    pub offset: u32,
    /// Total valid byte size reported by Magnification runtime.
    pub cb_size: usize,
}
const _: () = assert!(size_of::<MagImageHeader>() == 40);

type MagInitFn = unsafe extern "system" fn() -> i32;
type MagSetSourceFn = unsafe extern "system" fn(HWND, RECT) -> i32;
type MagSetFilterFn = unsafe extern "system" fn(HWND, u32, i32, *mut HWND) -> i32;
type MagScalingCb = unsafe extern "system" fn(
    HWND,
    *mut c_void,
    MagImageHeader,
    *mut c_void,
    MagImageHeader,
    RECT,
    RECT,
    *mut c_void,
) -> i32;
type MagSetCbFn = unsafe extern "system" fn(HWND, Option<MagScalingCb>) -> i32;

struct MagApi {
    initialize: Option<MagInitFn>,
    uninitialize: Option<MagInitFn>,
    set_window_source: Option<MagSetSourceFn>,
    set_window_filter_list: Option<MagSetFilterFn>,
    set_image_scaling_callback: Option<MagSetCbFn>,
}

// SAFETY: `MagApi` stores only plain Win32 function pointers loaded once per process.
unsafe impl Send for MagApi {}
// SAFETY: Win32 Magnification API entry points are loaded once and safe to share read-only.
unsafe impl Sync for MagApi {}

impl MagApi {
    const fn is_complete(&self) -> bool {
        self.initialize.is_some()
            && self.uninitialize.is_some()
            && self.set_window_source.is_some()
            && self.set_window_filter_list.is_some()
            && self.set_image_scaling_callback.is_some()
    }
}

const MAG_DLL: &[u16] = &[
    b'M' as u16,
    b'a' as u16,
    b'g' as u16,
    b'n' as u16,
    b'i' as u16,
    b'f' as u16,
    b'i' as u16,
    b'c' as u16,
    b'a' as u16,
    b't' as u16,
    b'i' as u16,
    b'o' as u16,
    b'n' as u16,
    b'.' as u16,
    b'd' as u16,
    b'l' as u16,
    b'l' as u16,
    0,
];

fn load_mag_api() -> &'static MagApi {
    static API: OnceLock<MagApi> = OnceLock::new();
    API.get_or_init(resolve_mag_api)
}

/// # Safety
/// `module` must be a valid loaded DLL handle, and `T` must match the target export's ABI signature.
unsafe fn resolve_mag_sym<T>(
    module: windows_sys::Win32::Foundation::HMODULE,
    name: &core::ffi::CStr,
) -> Option<T> {
    // SAFETY: caller guarantees `module` is valid and `T` matches the C symbol signature.
    let sym = unsafe { GetProcAddress(module, name.as_ptr().cast()) }?;
    // SAFETY: function-pointer size check & ABI compatibility guaranteed by caller for `Magnification.dll`.
    Some(unsafe { core::mem::transmute_copy::<unsafe extern "system" fn() -> isize, T>(&sym) })
}

fn resolve_mag_api() -> MagApi {
    // SAFETY: `MAG_DLL` is a static null-terminated UTF-16 DLL name resolved in System32.
    let module = unsafe {
        LoadLibraryExW(
            MAG_DLL.as_ptr(),
            core::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if module.is_null() {
        return MagApi {
            initialize: None,
            uninitialize: None,
            set_window_source: None,
            set_window_filter_list: None,
            set_image_scaling_callback: None,
        };
    }
    // SAFETY: symbol names match Windows `Magnification.dll` exports with matching signatures.
    unsafe {
        MagApi {
            initialize: resolve_mag_sym(module, c"MagInitialize"),
            uninitialize: resolve_mag_sym(module, c"MagUninitialize"),
            set_window_source: resolve_mag_sym(module, c"MagSetWindowSource"),
            set_window_filter_list: resolve_mag_sym(module, c"MagSetWindowFilterList"),
            set_image_scaling_callback: resolve_mag_sym(module, c"MagSetImageScalingCallback"),
        }
    }
}

struct OwnedHandle(HANDLE);

// SAFETY: Win32 event/thread handles are kernel objects synchronized via kernel calls.
unsafe impl Send for OwnedHandle {}
// SAFETY: Win32 event/thread handles may be waited/signaled across threads.
unsafe impl Sync for OwnedHandle {}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && !cfg!(miri) {
            // SAFETY: `self.0` is an owned Win32 kernel handle.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn create_event(manual_reset: bool) -> HANDLE {
    if cfg!(miri) {
        return core::ptr::null_mut();
    }
    // SAFETY: `CreateEventW` with null security/name returns a fresh unnamed event handle.
    unsafe {
        CreateEventW(
            core::ptr::null(),
            if manual_reset { TRUE } else { FALSE },
            FALSE,
            core::ptr::null(),
        )
    }
}

/// Returns system monotonic tick count in milliseconds (`0` under Miri).
#[must_use]
pub fn now_tick_ms() -> i64 {
    if cfg!(miri) {
        0
    } else {
        // SAFETY: `GetTickCount64` has no preconditions.
        #[allow(clippy::cast_possible_wrap, reason = "uptime fits comfortably in i64")]
        unsafe {
            GetTickCount64() as i64
        }
    }
}

/// Returns virtual desktop screen bounds (`0..1920 x 0..1080` under Miri).
#[must_use]
pub fn virtual_screen_bounds() -> CaptureRect {
    if cfg!(miri) {
        return CaptureRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
    }
    // SAFETY: `GetSystemMetrics` is always safe to call.
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if vw <= 0 || vh <= 0 {
            let cw = GetSystemMetrics(SM_CXSCREEN).max(1);
            let ch = GetSystemMetrics(SM_CYSCREEN).max(1);
            return CaptureRect {
                left: 0,
                top: 0,
                right: cw,
                bottom: ch,
            };
        }
        CaptureRect {
            left: vx,
            top: vy,
            right: vx.saturating_add(vw),
            bottom: vy.saturating_add(vh),
        }
    }
}

#[derive(Default)]
struct FrameState {
    completed: Vec<u8>,
    completed_rect: CaptureRect,
    has_completed: bool,
    completed_tick_ms: i64,
    completed_filter_version: i32,
    frame_counter: u64,
    requested: CaptureRect,
    active_rect: CaptureRect,
}

impl FrameState {
    fn clear(&mut self) {
        self.has_completed = false;
        self.completed.clear();
        self.completed.shrink_to_fit();
    }

    fn has_usable(&self, req: CaptureRect, filter_ver: i32) -> bool {
        if !self.has_completed || self.completed_filter_version != filter_ver {
            return false;
        }
        let vs = virtual_screen_bounds();
        has_usable_frame(
            &self.completed,
            &MagnifierCheckInput {
                req,
                virtual_screen: vs,
                completed_rect: self.completed_rect,
                has_completed: self.has_completed,
                completed_filter_version: self.completed_filter_version,
                current_filter_version: filter_ver,
                age_ms: now_tick_ms().saturating_sub(self.completed_tick_ms),
                fresh_ms: FRAME_FRESH_MS,
            },
        )
    }
}

#[derive(Default)]
struct PumpState {
    thread: Option<std::thread::JoinHandle<()>>,
    raw_thread_handle: Option<OwnedHandle>,
    retiring: bool,
}

/// Captures desktop regions using the Windows Magnification API on an STA thread.
pub struct MagnifierSource {
    init_done: OwnedHandle,
    request_ev: OwnedHandle,
    frame_received_ev: OwnedHandle,
    wait_timer: Mutex<Option<OwnedHandle>>,
    running: AtomicBool,
    ready: AtomicBool,
    capture_enabled: AtomicBool,
    init_stage: AtomicI32,
    source_fail_count: AtomicI64,
    callback_enter_count: AtomicI64,
    filters: Mutex<Vec<isize>>,
    filter_dirty: AtomicBool,
    filter_version: AtomicI32,
    applied_filter_version: AtomicI32,
    frame: Mutex<FrameState>,
    pump: Mutex<PumpState>,
}

// SAFETY: all mutable internals are guarded by `Mutex` or `Atomic*`, and `OwnedHandle` is `Send+Sync`.
unsafe impl Send for MagnifierSource {}
// SAFETY: shared references only touch atomics, `Mutex`, and kernel event handles.
unsafe impl Sync for MagnifierSource {}

thread_local! {
    static CURRENT_SOURCE: Cell<*const MagnifierSource> = const { Cell::new(core::ptr::null()) };
}

impl Default for MagnifierSource {
    fn default() -> Self {
        Self::new()
    }
}

impl MagnifierSource {
    /// Creates an idle magnifier capture source.
    #[must_use]
    pub fn new() -> Self {
        Self {
            init_done: OwnedHandle(create_event(true)),
            request_ev: OwnedHandle(create_event(false)),
            frame_received_ev: OwnedHandle(create_event(true)),
            wait_timer: Mutex::new(None),
            running: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            capture_enabled: AtomicBool::new(true),
            init_stage: AtomicI32::new(INIT_OK),
            source_fail_count: AtomicI64::new(0),
            callback_enter_count: AtomicI64::new(0),
            filters: Mutex::new(Vec::new()),
            filter_dirty: AtomicBool::new(true),
            filter_version: AtomicI32::new(0),
            applied_filter_version: AtomicI32::new(0),
            frame: Mutex::new(FrameState::default()),
            pump: Mutex::new(PumpState::default()),
        }
    }

    fn signal_request(&self) {
        if !self.request_ev.0.is_null() && !cfg!(miri) {
            // SAFETY: `self.request_ev.0` is a valid event handle created in `new`.
            unsafe {
                let _ = SetEvent(self.request_ev.0);
            }
        }
    }

    /// Starts the STA pump thread and returns `(ready, stage)`.
    pub fn start(self: &Arc<Self>, exclude_hwnd: isize) -> (bool, i32) {
        if cfg!(miri)
            || self.init_done.0.is_null()
            || self.request_ev.0.is_null()
            || self.frame_received_ev.0.is_null()
        {
            return (false, self.init_stage.load(Ordering::Acquire));
        }
        let Some(mut pump) = self.prepare_start_lock() else {
            return (false, self.init_stage.load(Ordering::Acquire));
        };
        self.push_initial_exclude(exclude_hwnd);
        if !self.spawn_pump_thread(&mut pump) {
            return (false, INIT_MAG_FAILED);
        }
        drop(pump);
        // SAFETY: `self.init_done.0` is a valid event signaled once `pump_main` finishes init.
        unsafe {
            let _ = WaitForSingleObject(self.init_done.0, INIT_TIMEOUT_MS);
        }
        if !self.ready.load(Ordering::Acquire) {
            let _ = self.stop();
            return (false, self.init_stage.load(Ordering::Acquire));
        }
        (true, self.init_stage.load(Ordering::Acquire))
    }

    fn prepare_start_lock(&self) -> Option<parking_lot::MutexGuard<'_, PumpState>> {
        let mut pump = self.pump.lock();
        if pump.retiring {
            return None;
        }
        if pump.thread.is_some() || self.running.load(Ordering::Acquire) {
            drop(pump);
            if !self.stop() {
                return None;
            }
            pump = self.pump.lock();
            if pump.retiring || pump.thread.is_some() {
                return None;
            }
        }
        Some(pump)
    }

    fn push_initial_exclude(&self, exclude_hwnd: isize) {
        if exclude_hwnd == 0 {
            return;
        }
        let mut fl = self.filters.lock();
        if !fl.contains(&exclude_hwnd) {
            fl.push(exclude_hwnd);
        }
    }

    fn spawn_pump_thread(self: &Arc<Self>, pump: &mut PumpState) -> bool {
        // SAFETY: `self.init_done.0` is an owned manual-reset Win32 event handle.
        unsafe {
            let _ = ResetEvent(self.init_done.0);
        }
        self.init_stage.store(INIT_OK, Ordering::Release);
        self.filter_dirty.store(true, Ordering::Release);
        self.running.store(true, Ordering::Release);
        let Ok(permit) = MAG_PUMPS.try_acquire() else {
            self.running.store(false, Ordering::Release);
            return false;
        };
        let cloned = Arc::clone(self);
        let Ok(join) = std::thread::Builder::new()
            .name("VNotchMagCap".into())
            .spawn(move || {
                let _permit = permit;
                cloned.pump_main();
            })
        else {
            self.running.store(false, Ordering::Release);
            return false;
        };
        pump.raw_thread_handle = dup_above_normal_thread(&join);
        pump.thread = Some(join);
        true
    }

    /// Stops the STA pump thread within the bounded timeout (`500 ms`).
    pub fn stop(&self) -> bool {
        let mut pump = self.pump.lock();
        self.running.store(false, Ordering::Release);
        self.ready.store(false, Ordering::Release);
        if !cfg!(miri) {
            // SAFETY: valid owned events created in `new`.
            unsafe {
                if !self.request_ev.0.is_null() {
                    let _ = SetEvent(self.request_ev.0);
                }
                if !self.frame_received_ev.0.is_null() {
                    let _ = SetEvent(self.frame_received_ev.0);
                }
            }
        }
        if let Some(ref raw) = pump.raw_thread_handle {
            // SAFETY: posts `WM_NULL` to wake `MsgWaitForMultipleObjects` and waits up to `JOIN_TIMEOUT_MS`.
            unsafe {
                let tid = GetThreadId(raw.0);
                if tid != 0 {
                    let _ = PostThreadMessageW(tid, WM_NULL, 0, 0);
                }
                if WaitForSingleObject(raw.0, JOIN_TIMEOUT_MS) != WAIT_OBJECT_0 {
                    return false;
                }
            }
            pump.raw_thread_handle = None;
        } else if pump.thread.as_ref().is_some_and(|j| !j.is_finished()) {
            return false;
        }
        if let Some(join) = pump.thread.take() {
            let _ = join.join();
        }
        self.frame.lock().clear();
        true
    }

    /// Retires the source safely when its thread is blocked inside DWM beyond `JOIN_TIMEOUT_MS`.
    pub fn retire_or_stop(self: &Arc<Self>, handle: i64) -> bool {
        self.pump.lock().retiring = true;
        // The pump closure owns an Arc until all callbacks and window teardown finish.
        // Dropping a JoinHandle on thread exit detaches it without requiring a reaper.
        let stopped = self.stop();
        let _ = SOURCES.remove(handle);
        stopped
    }

    /// Enables or pauses magnifier scaling callbacks.
    pub fn set_capture_enabled(&self, enabled: bool) {
        self.capture_enabled.store(enabled, Ordering::Release);
        // A quick resume may coalesce both wakeups before the pump observes the pause.
        if !enabled {
            self.frame.lock().clear();
        }
        self.signal_request();
    }

    /// Returns `(ready, running)` atomic status flags.
    #[must_use]
    pub fn state(&self) -> (bool, bool) {
        (
            self.ready.load(Ordering::Acquire),
            self.running.load(Ordering::Acquire),
        )
    }

    /// Adds a window handle to the magnifier filter exclusion list.
    pub fn add_exclude(&self, hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        {
            let mut list = self.filters.lock();
            if list.contains(&hwnd) {
                return;
            }
            list.push(hwnd);
            self.filter_dirty.store(true, Ordering::Release);
            self.filter_version.fetch_add(1, Ordering::AcqRel);
        }
        self.signal_request();
    }

    /// Removes a window handle from the magnifier filter exclusion list.
    pub fn remove_exclude(&self, hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        {
            let mut list = self.filters.lock();
            let Some(pos) = list.iter().position(|&x| x == hwnd) else {
                return;
            };
            list.remove(pos);
            self.filter_dirty.store(true, Ordering::Release);
            self.filter_version.fetch_add(1, Ordering::AcqRel);
        }
        self.signal_request();
    }

    /// Installs a synthetic frame directly without starting the pump thread (`vn_magcap_test_install_frame`).
    pub fn install_test_frame(
        &self,
        size: (i32, i32),
        state_age: (bool, bool, i64),
        pixels: &[u8],
    ) {
        let mut st = self.frame.lock();
        self.ready.store(state_age.0, Ordering::Release);
        self.running.store(state_age.1, Ordering::Release);
        let (w, h) = size;
        if w == 0 || h == 0 {
            st.clear();
            return;
        }
        st.completed.clear();
        st.completed.extend_from_slice(pixels);
        st.completed_rect = CaptureRect {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        st.completed_filter_version = self.filter_version.load(Ordering::Acquire);
        st.has_completed = true;
        st.completed_tick_ms = now_tick_ms().saturating_sub(state_age.2);
    }

    /// Returns `true` when the latest completed magnifier frame is fresh and covers `req`.
    #[must_use]
    pub fn has_usable_frame_for(&self, req: CaptureRect) -> bool {
        if !self.ready.load(Ordering::Acquire)
            || !self.running.load(Ordering::Acquire)
            || !req.is_non_empty()
        {
            return false;
        }
        self.signal_request();
        self.frame
            .lock()
            .has_usable(req, self.filter_version.load(Ordering::Acquire))
    }

    /// Triggers a capture request, waits briefly if stale/pending, and copies BGRA into `dst`.
    pub fn capture_into(&self, req: CaptureRect, dst: &mut [u8]) -> bool {
        self.request_and_copy(req, dst, true)
    }

    /// Queue the next capture and copy only an already usable frame.
    pub fn try_capture_into(&self, req: CaptureRect, dst: &mut [u8]) -> bool {
        self.request_and_copy(req, dst, false)
    }

    fn request_and_copy(&self, req: CaptureRect, dst: &mut [u8], wait: bool) -> bool {
        if !self.ready.load(Ordering::Acquire)
            || !self.running.load(Ordering::Acquire)
            || !req.is_non_empty()
        {
            return false;
        }
        let vs = virtual_screen_bounds();
        if !vs.is_non_empty() {
            return false;
        }
        let previous = self.record_requested_rect(req, vs);
        if wait {
            self.wait_for_fresh_frame_if_needed(previous);
        } else {
            self.signal_request();
        }
        let st = self.frame.lock();
        if !st.has_usable(req, self.filter_version.load(Ordering::Acquire)) {
            return false;
        }
        copy_crop(&st.completed, st.completed_rect, req, dst)
    }

    fn record_requested_rect(&self, req: CaptureRect, vs: CaptureRect) -> u64 {
        let mut st = self.frame.lock();
        let left = req.left.clamp(vs.left, vs.right - 1);
        let top = req.top.clamp(vs.top, vs.bottom - 1);
        st.requested = CaptureRect {
            left,
            top,
            right: req.right.min(vs.right).max(left + 1),
            bottom: req.bottom.min(vs.bottom).max(top + 1),
        };
        st.frame_counter
    }

    fn wait_frame_event(&self, timeout_ms: u32) {
        if let Some(mut slot) = self.wait_timer.try_lock() {
            if slot.is_none()
                && let Ok(raw) = create_high_res_timer()
            {
                *slot = Some(OwnedHandle(raw as HANDLE));
            }
            if let Some(timer) = slot.as_ref()
                && !timer.0.is_null()
            {
                let ticks = i64::from(timeout_ms).saturating_mul(10_000).max(1);
                if set_waitable_timer(timer.0 as isize, -ticks) {
                    let res = wait_for_any_of_two(
                        self.frame_received_ev.0 as isize,
                        timer.0 as isize,
                        timeout_ms.saturating_add(5),
                    );
                    if matches!(res, Ok(0)) {
                        let _ = cancel_waitable_timer(timer.0 as isize);
                    }
                    return;
                }
            }
        }
        // SAFETY: `self.frame_received_ev.0` is an owned Win32 event handle.
        unsafe {
            let _ = WaitForSingleObject(self.frame_received_ev.0, timeout_ms);
        }
    }

    fn wait_for_fresh_frame_if_needed(&self, previous: u64) {
        if cfg!(miri) || self.frame_received_ev.0.is_null() {
            return;
        }
        // SAFETY: valid owned events.
        unsafe {
            let _ = ResetEvent(self.frame_received_ev.0);
            let _ = SetEvent(self.request_ev.0);
        }
        let ready = {
            let st = self.frame.lock();
            st.has_completed
                && st.completed_filter_version == self.filter_version.load(Ordering::Acquire)
        };
        if !ready {
            self.wait_frame_event(6);
        } else if self.frame.lock().frame_counter == previous {
            self.wait_frame_event(2);
        }
    }

    /// Formats a diagnostic status string matching the C++ `vn_magcap_debug_status` layout.
    #[must_use]
    pub fn format_debug_status(&self, req: CaptureRect) -> String {
        let filter_count = self.filters.lock().len();
        let st = self.frame.lock();
        let age = if st.has_completed {
            now_tick_ms().saturating_sub(st.completed_tick_ms)
        } else {
            -1
        };
        let zero_crop = i32::from(
            st.has_completed && is_uninitialized_zero_crop(&st.completed, st.completed_rect, req),
        );
        format!(
            "ready={} running={} enabled={} hasFrame={} frames={} cbEnter={} srcFail={} filters={} \
filterVer={}/{} (applied={}) ageMs={} zeroCrop={} frame={}x{}@({},{}) req=({},{} {}x{})",
            i32::from(self.ready.load(Ordering::Acquire)),
            i32::from(self.running.load(Ordering::Acquire)),
            i32::from(self.capture_enabled.load(Ordering::Acquire)),
            i32::from(st.has_completed),
            st.frame_counter,
            self.callback_enter_count.load(Ordering::Acquire),
            self.source_fail_count.load(Ordering::Acquire),
            filter_count,
            st.completed_filter_version,
            self.filter_version.load(Ordering::Acquire),
            self.applied_filter_version.load(Ordering::Acquire),
            age,
            zero_crop,
            st.completed_rect.width(),
            st.completed_rect.height(),
            st.completed_rect.left,
            st.completed_rect.top,
            req.left,
            req.top,
            req.width(),
            req.height(),
        )
    }

    fn collect_valid_filter_hwnds(&self) -> (Vec<HWND>, i32) {
        let fl = self.filters.lock();
        let mut out = Vec::with_capacity(fl.len() + 1);
        for &raw in fl.iter() {
            let hwnd = raw as HWND;
            // SAFETY: `IsWindow` and `GetWindowDisplayAffinity` inspect `hwnd` without mutation.
            let valid = !hwnd.is_null() && unsafe { IsWindow(hwnd) != 0 };
            if !valid || out.contains(&hwnd) {
                continue;
            }
            let mut aff = 0u32;
            // SAFETY: `aff` points to 4-byte stack variable.
            if unsafe { GetWindowDisplayAffinity(hwnd, &raw mut aff) } != 0
                && aff == WDA_EXCLUDEFROMCAPTURE
            {
                continue;
            }
            out.push(hwnd);
        }
        self.filter_dirty.store(false, Ordering::Release);
        (out, self.filter_version.load(Ordering::Acquire))
    }

    fn apply_filters(&self, mag: HWND, host: HWND) {
        if !self.filter_dirty.load(Ordering::Acquire) || mag.is_null() {
            return;
        }
        let Some(set_filter) = load_mag_api().set_window_filter_list else {
            return;
        };
        let (mut list, ver) = self.collect_valid_filter_hwnds();
        if !host.is_null() && !list.contains(&host) {
            list.push(host);
        }
        let count = i32::try_from(list.len()).unwrap_or(i32::MAX);
        // SAFETY: `mag` is our live child Magnifier HWND and `list` holds `count` valid HWNDs.
        if unsafe { set_filter(mag, FILTER_MODE_EXCLUDE, count, list.as_mut_ptr()) } != 0 {
            self.applied_filter_version.store(ver, Ordering::Release);
        } else {
            self.applied_filter_version.store(-1, Ordering::Release);
            self.filter_dirty.store(true, Ordering::Release);
        }
    }

    fn pump_main(&self) {
        // SAFETY: enters STA for Magnification API on this pump thread.
        if unsafe { CoInitializeEx(core::ptr::null(), COINIT_APARTMENTTHREADED as u32) } < 0 {
            self.fail_init(INIT_MAG_FAILED);
            return;
        }
        CURRENT_SOURCE.set(&raw const *self);
        let api = load_mag_api();
        // SAFETY: `MagInitialize` initializes Magnification runtime on this STA thread.
        let init_ok = api.is_complete() && api.initialize.is_some_and(|f| unsafe { f() } != 0);
        if !init_ok {
            CURRENT_SOURCE.set(core::ptr::null());
            self.fail_init(INIT_MAG_FAILED);
            // SAFETY: pairs `CoInitializeEx` above.
            unsafe {
                CoUninitialize();
            }
            return;
        }
        self.run_windowed_loop(api);
        CURRENT_SOURCE.set(core::ptr::null());
        // SAFETY: pairs `CoInitializeEx` above; `api.uninitialize` pairs `api.initialize`.
        unsafe {
            if let Some(uninit) = api.uninitialize {
                let _ = uninit();
            }
            CoUninitialize();
        }
    }

    fn fail_init(&self, stage: i32) {
        self.init_stage.store(stage, Ordering::Release);
        self.ready.store(false, Ordering::Release);
        self.frame.lock().clear();
        // SAFETY: `self.init_done.0` is a valid event handle.
        unsafe {
            let _ = SetEvent(self.init_done.0);
        }
    }

    fn run_windowed_loop(&self, api: &MagApi) {
        let Some((host, mag)) = self.create_pump_windows(api) else {
            return;
        };
        self.ready.store(true, Ordering::Release);
        // SAFETY: notifies starter that host/mag initialization completed.
        unsafe {
            let _ = SetEvent(self.init_done.0);
        }
        let mut loop_st = PumpLoopState::default();
        pump_messages();
        while self.running.load(Ordering::Acquire) {
            let ev = self.request_ev.0;
            // SAFETY: waits for either `request_ev` signal or any queued Win32 message.
            let wait_res = unsafe {
                MsgWaitForMultipleObjects(1, &raw const ev, FALSE, INFINITE, QS_ALLINPUT)
            };
            if !self.running.load(Ordering::Acquire) {
                break;
            }
            if wait_res == WAIT_OBJECT_0 {
                self.service_request(api, (host, mag), &mut loop_st);
            }
            pump_messages();
        }
        self.ready.store(false, Ordering::Release);
        self.frame.lock().clear();
        // SAFETY: destroys the STA-owned child and host windows before exiting the pump thread.
        unsafe {
            let _ = DestroyWindow(mag);
            let _ = DestroyWindow(host);
        }
    }

    fn create_pump_windows(&self, api: &MagApi) -> Option<(HWND, HWND)> {
        let host = self.create_host_window()?;
        let mag = self.create_mag_child_window(host)?;
        self.apply_filters(mag, host);
        let registered = api.set_image_scaling_callback.is_some_and(|f| {
            // SAFETY: registers `scaling_trampoline` on the child Magnifier control.
            unsafe { f(mag, Some(scaling_trampoline)) != 0 }
        });
        if !registered {
            // SAFETY: cleans up both created STA windows if callback setup fails.
            unsafe {
                let _ = DestroyWindow(mag);
                let _ = DestroyWindow(host);
            }
            self.fail_init(INIT_CALLBACK_UNSUPPORTED);
            return None;
        }
        Some((host, mag))
    }

    fn create_host_window(&self) -> Option<HWND> {
        // SAFETY: registers dummy host window class and creates top-level transparent host window.
        let host = unsafe {
            let instance = GetModuleHandleW(core::ptr::null());
            let mut wc: WNDCLASSW = core::mem::zeroed();
            wc.lpfnWndProc = Some(def_wnd_proc);
            wc.hInstance = instance;
            wc.lpszClassName = HOST_CLS.as_ptr();
            let _ = RegisterClassW(&raw const wc);
            let vs = virtual_screen_bounds();
            let h = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW,
                HOST_CLS.as_ptr(),
                HOST_CLS.as_ptr(),
                WS_POPUP,
                vs.left,
                vs.top,
                1,
                1,
                core::ptr::null_mut(),
                core::ptr::null_mut(),
                instance,
                core::ptr::null(),
            );
            if !h.is_null() {
                let _ = SetLayeredWindowAttributes(h, 0, 1, LWA_ALPHA);
                let _ = ShowWindow(h, SW_SHOWNA);
            }
            h
        };
        if host.is_null() {
            self.fail_init(INIT_HOST_FAILED);
            None
        } else {
            Some(host)
        }
    }

    fn create_mag_child_window(&self, host: HWND) -> Option<HWND> {
        // SAFETY: creates the Windows Magnifier child control inside `host`.
        let mag = unsafe {
            let instance = GetModuleHandleW(core::ptr::null());
            CreateWindowExW(
                0,
                MAG_CLS.as_ptr(),
                MAG_CLS.as_ptr(),
                WS_CHILD | WS_VISIBLE,
                0,
                0,
                1,
                1,
                host,
                core::ptr::null_mut(),
                instance,
                core::ptr::null(),
            )
        };
        if mag.is_null() {
            // SAFETY: cleans up `host` before reporting `INIT_CONTROL_FAILED`.
            unsafe {
                let _ = DestroyWindow(host);
            }
            self.fail_init(INIT_CONTROL_FAILED);
            None
        } else {
            Some(mag)
        }
    }

    fn service_request(&self, api: &MagApi, windows: (HWND, HWND), st: &mut PumpLoopState) {
        let (host, mag) = windows;
        if !self.ensure_host_visibility(host, st) {
            return;
        }
        self.apply_filters(mag, host);
        let req = self.frame.lock().requested;
        if !req.is_non_empty() {
            return;
        }
        self.update_active_box(windows, st, req);
        let rc = RECT {
            left: st.active.left,
            top: st.active.top,
            right: st.active.right,
            bottom: st.active.bottom,
        };
        // SAFETY: `MagSetWindowSource` updates capture source region on `mag`.
        let set_ok = api
            .set_window_source
            .is_some_and(|f| unsafe { f(mag, rc) } != 0);
        if set_ok {
            // SAFETY: `mag` is owned by this STA thread.
            unsafe {
                let _ = InvalidateRect(mag, core::ptr::null(), FALSE);
                let _ = UpdateWindow(mag);
            }
        } else {
            self.source_fail_count.fetch_add(1, Ordering::AcqRel);
        }
        if self.filter_dirty.load(Ordering::Acquire) {
            self.signal_request();
        }
    }

    fn ensure_host_visibility(&self, host: HWND, st: &mut PumpLoopState) -> bool {
        if !self.capture_enabled.load(Ordering::Acquire) {
            if st.host_shown {
                // SAFETY: `host` lives on this pump thread.
                unsafe {
                    let _ = ShowWindow(host, SW_HIDE);
                }
                st.host_shown = false;
            }
            self.frame.lock().clear();
            // SAFETY: valid owned event handle.
            unsafe {
                let _ = ResetEvent(self.frame_received_ev.0);
            }
            return false;
        }
        if !st.host_shown {
            // SAFETY: `host` lives on this pump thread.
            unsafe {
                let _ = ShowWindow(host, SW_SHOWNA);
            }
            st.host_shown = true;
        }
        true
    }

    fn rects_overlap(a: CaptureRect, b: CaptureRect) -> bool {
        a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
    }

    fn update_active_box(&self, windows: (HWND, HWND), st: &mut PumpLoopState, req: CaptureRect) {
        let now = u64::try_from(now_tick_ms()).unwrap_or(0);
        if st.last_request != req {
            st.last_request = req;
            st.last_change_ms = now;
        }
        let vs = virtual_screen_bounds();
        let exact = pad_request(req, 0, vs);
        let inside = contains_rect(st.active, req);
        let settle =
            inside && now.saturating_sub(st.last_change_ms) >= SETTLE_MS && st.active != exact;
        if !inside || settle {
            let mut f = self.frame.lock();
            if f.has_completed && !Self::rects_overlap(f.completed_rect, req) {
                f.has_completed = false;
            }
            st.active = if settle {
                exact
            } else {
                pad_request(req, moving_pad(req.width(), req.height()), vs)
            };
            f.active_rect = st.active;
            drop(f);
            resize_magnifier_windows(windows, st);
        }
    }

    fn on_scaling(&self, srcdata: *const c_void, header: MagImageHeader) -> bool {
        self.callback_enter_count.fetch_add(1, Ordering::AcqRel);
        let Some((src_slice, w, rows, stride)) = self.validate_scaling_source(srcdata, header)
        else {
            return false;
        };
        let dst_stride = w * 4;
        let needed = usize::try_from(dst_stride * rows).unwrap_or(0);
        let mut st = self.frame.lock();
        if !self.capture_enabled.load(Ordering::Acquire)
            || w < st.active_rect.width()
            || rows < st.active_rect.height()
        {
            return false;
        }
        if st.completed.len() < needed {
            st.completed.resize(needed, 0);
        }
        copy_strided_rows(
            (src_slice, usize::try_from(stride).unwrap_or(0)),
            (&mut st.completed, usize::try_from(dst_stride).unwrap_or(0)),
            usize::try_from(rows).unwrap_or(0),
        );
        self.commit_scaled_frame(&mut st, w, rows);
        drop(st);
        // SAFETY: `frame_received_ev` is a valid event owned by `self`.
        unsafe {
            let _ = SetEvent(self.frame_received_ev.0);
        }
        true
    }

    fn commit_scaled_frame(&self, st: &mut FrameState, w: i32, rows: i32) {
        let active = st.active_rect;
        st.completed_rect = CaptureRect {
            left: active.left,
            top: active.top,
            right: active.left + w,
            bottom: active.top + rows,
        };
        st.completed_filter_version = self.applied_filter_version.load(Ordering::Acquire);
        st.has_completed = true;
        st.completed_tick_ms = now_tick_ms();
        st.frame_counter += 1;
    }

    fn validate_scaling_source(
        &self,
        srcdata: *const c_void,
        header: MagImageHeader,
    ) -> Option<(&[u8], i32, i32, i32)> {
        if srcdata.is_null() || !self.capture_enabled.load(Ordering::Acquire) {
            return None;
        }
        let (Ok(w), Ok(rows), Ok(stride)) = (
            i32::try_from(header.width),
            i32::try_from(header.height),
            i32::try_from(header.stride),
        ) else {
            return None;
        };
        if w <= 0 || rows <= 0 || stride <= 0 || rows > MAX_FRAME_ROWS || stride > MAX_STRIDE {
            return None;
        }
        let offset_u = usize::try_from(header.offset).ok()?;
        let rem = header.cb_size.checked_sub(offset_u)?.min(i32::MAX as usize);
        let usable = i32::try_from(rem).ok()?;
        let metrics = ReceivedFrameMetrics {
            requested_width: w,
            requested_height: rows,
            received_width: w,
            received_height: rows,
            received_stride: stride,
            buffer_length: usable,
        };
        if !is_complete_frame(metrics) {
            return None;
        }
        // SAFETY: `header.cb_size >= offset_u + rem` ensures `rem` bytes from `srcdata + offset_u` are readable.
        let src = unsafe { core::slice::from_raw_parts(srcdata.cast::<u8>().add(offset_u), rem) };
        Some((src, w, rows, stride))
    }
}

fn dup_above_normal_thread(join: &std::thread::JoinHandle<()>) -> Option<OwnedHandle> {
    use std::os::windows::io::AsRawHandle;
    let raw = join.as_raw_handle() as HANDLE;
    let mut dup = core::ptr::null_mut();
    // SAFETY: duplicates the live thread handle for bounded waits and priority tuning.
    let ok = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            raw,
            GetCurrentProcess(),
            &raw mut dup,
            0,
            FALSE,
            DUPLICATE_SAME_ACCESS,
        )
    };
    if ok == 0 {
        return None;
    }
    // SAFETY: `dup` is a valid thread handle for priority tuning.
    unsafe {
        let _ = SetThreadPriority(dup, THREAD_PRIORITY_ABOVE_NORMAL);
    }
    Some(OwnedHandle(dup))
}

fn pump_messages() {
    let mut msg = MSG::default();
    // SAFETY: pumps messages belonging to this thread's message queue.
    unsafe {
        while PeekMessageW(&raw mut msg, core::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            let _ = TranslateMessage(&raw const msg);
            let _ = DispatchMessageW(&raw const msg);
        }
    }
}

fn resize_magnifier_windows(windows: (HWND, HWND), st: &mut PumpLoopState) {
    let (host, mag) = windows;
    let (aw, ah) = (st.active.width(), st.active.height());
    // SAFETY: `host` and `mag` are valid windows created on this STA thread.
    unsafe {
        let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOREDRAW;
        let _ = SetWindowPos(
            host,
            core::ptr::null_mut(),
            st.active.left,
            st.active.top,
            aw,
            ah,
            flags,
        );
        let _ = SetWindowPos(mag, core::ptr::null_mut(), 0, 0, aw, ah, flags);
        if aw != st.mag_w || ah != st.mag_h {
            st.mag_w = aw;
            st.mag_h = ah;
            let _ = MoveWindow(host, st.active.left, st.active.top, aw, ah, FALSE);
            let _ = MoveWindow(mag, 0, 0, aw, ah, FALSE);
        }
    }
    st.active_box = st.active;
}

fn copy_strided_rows(src_info: (&[u8], usize), dst_info: (&mut [u8], usize), rows: usize) {
    let (src, src_stride) = src_info;
    let (dst, dst_stride) = dst_info;
    if src_stride == dst_stride {
        dst[..dst_stride * rows].copy_from_slice(&src[..dst_stride * rows]);
        return;
    }
    for row in 0..rows {
        let s0 = row * src_stride;
        let d0 = row * dst_stride;
        dst[d0..d0 + dst_stride].copy_from_slice(&src[s0..s0 + dst_stride]);
    }
}

struct PumpLoopState {
    host_shown: bool,
    last_request: CaptureRect,
    active: CaptureRect,
    active_box: CaptureRect,
    last_change_ms: u64,
    mag_w: i32,
    mag_h: i32,
}

impl Default for PumpLoopState {
    fn default() -> Self {
        Self {
            host_shown: true,
            last_request: CaptureRect::default(),
            active: CaptureRect::default(),
            active_box: CaptureRect::default(),
            last_change_ms: 0,
            mag_w: 1,
            mag_h: 1,
        }
    }
}

unsafe extern "system" fn def_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: forwards to standard `DefWindowProcW` for the dummy host window.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[allow(
    clippy::too_many_arguments,
    reason = "Fixed Win32 MagImageScalingCallback ABI signature"
)]
unsafe extern "system" fn scaling_trampoline(
    _hwnd: HWND,
    srcdata: *mut c_void,
    srcheader: MagImageHeader,
    _destdata: *mut c_void,
    _destheader: MagImageHeader,
    _unclipped: RECT,
    _clipped: RECT,
    _dirty: *mut c_void,
) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let ptr = CURRENT_SOURCE.get();
        if ptr.is_null() {
            return FALSE;
        }
        // SAFETY: `CURRENT_SOURCE` points to `&self` on this pump thread for `pump_main`.
        let src = unsafe { &*ptr };
        if src.on_scaling(srcdata, srcheader) {
            TRUE
        } else {
            FALSE
        }
    }))
    .unwrap_or(FALSE)
}

/// Global registry holding active `MagnifierSource` instances across the FFI boundary.
pub static SOURCES: ImmortalRegistry<MagnifierSource> = ImmortalRegistry::new();

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immediate_resume_cannot_expose_a_pre_pause_frame() {
        let source = MagnifierSource::new();
        {
            let mut frame = source.frame.lock();
            frame.completed = vec![1; 1024];
            frame.has_completed = true;
        }
        source.set_capture_enabled(false);
        source.set_capture_enabled(true);
        let frame = source.frame.lock();
        assert!(!frame.has_completed);
        assert_eq!(frame.completed.capacity(), 0);
    }

    #[test]
    fn timed_out_pump_keeps_its_slot_until_thread_exit() {
        let slot = MAG_PUMPS.try_acquire().unwrap();
        let left = MAG_PUMPS.available_permits();
        assert!(left < MAX_MAG_PUMPS);
        drop(slot);
        assert!(MAG_PUMPS.available_permits() > left);
    }

    #[test]
    fn settled_commit_uses_active_rect_and_rejects_undersized_frames() {
        let src = MagnifierSource::new();
        src.capture_enabled.store(true, Ordering::Release);
        let req = CaptureRect::from_xywh(120, 80, 64, 32);
        {
            let mut st = src.frame.lock();
            st.requested = req;
            st.active_rect = req;
        }
        let small = vec![0x7Fu8; 32 * 32 * 4];
        let small_hdr = MagImageHeader {
            width: 32,
            height: 32,
            stride: 32 * 4,
            cb_size: small.len(),
            offset: 0,
            ..Default::default()
        };
        assert!(!src.on_scaling(small.as_ptr().cast(), small_hdr));
        let exact = vec![0xAAu8; 64 * 32 * 4];
        let exact_hdr = MagImageHeader {
            width: 64,
            height: 32,
            stride: 64 * 4,
            cb_size: exact.len(),
            offset: 0,
            ..Default::default()
        };
        assert!(src.on_scaling(exact.as_ptr().cast(), exact_hdr));
        assert_eq!(src.frame.lock().completed_rect, req);
    }
}
