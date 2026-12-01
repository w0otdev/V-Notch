//! Miscellaneous Win32 OS wrappers for M04 (`Win32Interop` & legacy parity).

use std::ffi::c_void;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};

use parking_lot::{Condvar, Mutex, RwLock};
use vnotch_core::VnCoreError;
use windows_sys::Win32::Foundation::{
    ERROR_OUT_OF_STRUCTURES, FILETIME, GetLastError, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT,
    SetLastError, TRUE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{DwmFlush, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
    CreateRoundRectRgn, DEVMODEW, DIB_RGB_COLORS, DeleteDC, DeleteObject, ENUM_CURRENT_SETTINGS,
    EnumDisplaySettingsW, GdiFlush, GetDC, GetMonitorInfoW, HALFTONE, HBITMAP, HDC, HGDIOBJ,
    HMONITOR, MONITORINFO, MonitorFromPoint, RGBQUAD, ReleaseDC, SRCCOPY, SelectObject,
    SetStretchBltMode, SetWindowRgn,
};
use windows_sys::Win32::Media::{TIMERR_NOERROR, timeBeginPeriod, timeEndPeriod};
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateFileW, CreateHardLinkW, FILE_ATTRIBUTE_TEMPORARY, FILE_FLAG_DELETE_ON_CLOSE,
    FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};
use windows_sys::Win32::System::DataExchange::{
    AddClipboardFormatListener, GetClipboardOwner, GetClipboardSequenceNumber,
    RemoveClipboardFormatListener,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows_sys::Win32::System::Shutdown::LockWorkStation;
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CancelWaitableTimer,
    CreateWaitableTimerExW, CreateWaitableTimerW, GetCurrentProcess, GetCurrentThread,
    GetCurrentThreadId, GetProcessTimes, GetSystemTimes, GetThreadTimes, SetWaitableTimer,
    TIMER_ALL_ACCESS, WaitForMultipleObjects,
};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MONITOR_DPI_TYPE};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, RegisterHotKey, SendInput, UnregisterHotKey, keybd_event,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CallNextHookEx, DestroyIcon, EnumChildWindows, EnumWindows, FindWindowW,
    GUITHREADINFO, GWL_EXSTYLE, GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow,
    GetGUIThreadInfo, GetSystemMetrics, GetWindow, GetWindowLongW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, HHOOK, HICON, IsChild,
    IsIconic, IsWindowVisible, KBDLLHOOKSTRUCT, SendMessageTimeoutW, SetForegroundWindow,
    SetWindowDisplayAffinity, SetWindowLongW, SetWindowPos, SetWindowsHookExW, ShowWindow,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WINEVENT_OUTOFCONTEXT, WindowFromPoint,
};

use crate::VnKeyboardHookEventV2;

/// Result of creating a 32bpp top-down GDI DIB surface.
#[derive(Debug, Clone, Copy, Default)]
pub struct DibSurfaceHandles {
    /// Memory device context owning the selected bitmap.
    pub memory_dc: isize,
    /// DIB section bitmap handle.
    pub bitmap: isize,
    /// Previously selected GDI object inside `memory_dc`.
    pub previous_object: isize,
    /// Pointer to pixel buffer memory owned by GDI until `bitmap` is deleted.
    pub bits: isize,
}

/// Captures `GetLastError()` as a signed 32-bit Win32 error code.
#[must_use]
pub fn last_win32_error() -> i32 {
    // SAFETY: `GetLastError` reads thread-local last error with no pointer dereferences.
    unsafe { GetLastError().cast_signed() }
}

fn unicode_key_input(scan: u16, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: 0,
                wScan: scan,
                dwFlags: if key_up {
                    KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
                } else {
                    KEYEVENTF_UNICODE
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Sends a sequence of UTF-16 code units as `KEYEVENTF_UNICODE` key down/up pairs via `SendInput`.
///
/// # Errors
/// Returns `Err((VnCoreError, sent, expected))` on invalid length (`0` or `> 65536`) or partial/failed injection.
pub fn send_unicode_text_u16(units: &[u16]) -> Result<(i32, i32), (VnCoreError, i32, i32)> {
    if units.is_empty() || units.len() > 65_536 {
        return Err((VnCoreError::InvalidArg("invalid unicode text length"), 0, 0));
    }
    let mut inputs = Vec::with_capacity(units.len().saturating_mul(2));
    for &unit in units {
        inputs.push(unicode_key_input(unit, false));
        inputs.push(unicode_key_input(unit, true));
    }
    let expected_u32 = u32::try_from(inputs.len())
        .map_err(|_| (VnCoreError::InvalidArg("input sequence too long"), 0, 0))?;
    let expected = expected_u32.cast_signed();
    let cb_size = i32::try_from(std::mem::size_of::<INPUT>()).unwrap_or(40);
    // SAFETY: `inputs` is a contiguous initialized array of `INPUT` structs.
    let sent = unsafe { SendInput(expected_u32, inputs.as_ptr(), cb_size) }.cast_signed();
    if sent != expected {
        return Err((
            VnCoreError::Failure("SendInput failed or partially injected".to_owned()),
            sent,
            expected,
        ));
    }
    Ok((sent, expected))
}

/// Creates a temporary file configured with `FILE_FLAG_DELETE_ON_CLOSE`.
///
/// # Errors
/// Returns `Err((VnCoreError::Failure, win32_err))` if `CreateFileW` returns `INVALID_HANDLE_VALUE`.
pub fn create_delete_on_close_file(path_nul: &[u16]) -> Result<isize, (VnCoreError, i32)> {
    // SAFETY: `path_nul` is NUL-terminated UTF-16.
    let h = unsafe {
        CreateFileW(
            path_nul.as_ptr(),
            FILE_GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            CREATE_NEW,
            FILE_ATTRIBUTE_TEMPORARY | FILE_FLAG_DELETE_ON_CLOSE,
            std::ptr::null_mut(),
        )
    };
    if h == (-1isize as HANDLE) || h.is_null() {
        return Err((
            VnCoreError::Failure("CreateFileW failed".to_owned()),
            last_win32_error(),
        ));
    }
    Ok(h as isize)
}

/// Creates an NTFS hard link from `dest_nul` to `existing_nul`.
///
/// # Errors
/// Returns `Err((VnCoreError::Failure, win32_err))` if `CreateHardLinkW` fails.
pub fn create_hard_link(dest_nul: &[u16], existing_nul: &[u16]) -> Result<(), (VnCoreError, i32)> {
    // SAFETY: Both path slices are NUL-terminated UTF-16 strings.
    let ok = unsafe { CreateHardLinkW(dest_nul.as_ptr(), existing_nul.as_ptr(), std::ptr::null()) };
    if ok == 0 {
        return Err((
            VnCoreError::Failure("CreateHardLinkW failed".to_owned()),
            last_win32_error(),
        ));
    }
    Ok(())
}

fn dib_bitmap_info(width: i32, height: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: u32::try_from(std::mem::size_of::<BITMAPINFOHEADER>()).unwrap_or(40),
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [RGBQUAD::default(); 1],
    }
}

/// Creates a 32bpp top-down GDI DIB section selected into a compatible memory DC.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] or [`VnCoreError::Failure`].
pub fn create_dib_surface(
    screen_dc: isize,
    width: i32,
    height: i32,
) -> Result<DibSurfaceHandles, VnCoreError> {
    if width <= 0 || height <= 0 {
        return Err(VnCoreError::InvalidArg("width and height must be positive"));
    }
    // SAFETY: Creates a compatible memory DC for `screen_dc` (`0` = primary screen).
    let mem_dc = unsafe { CreateCompatibleDC(screen_dc as HDC) };
    if mem_dc.is_null() {
        return Err(VnCoreError::Failure("CreateCompatibleDC failed".to_owned()));
    }
    let bmi = dib_bitmap_info(width, height);
    let mut bits: *mut c_void = std::ptr::null_mut();
    // SAFETY: Creates a 32bpp top-down DIB section and receives its backing memory pointer.
    let bmp: HBITMAP = unsafe {
        CreateDIBSection(
            mem_dc,
            &raw const bmi,
            DIB_RGB_COLORS,
            &raw mut bits,
            std::ptr::null_mut(),
            0,
        )
    };
    if bmp.is_null() || bits.is_null() {
        // SAFETY: Clean up `mem_dc` before returning failure.
        unsafe {
            let _ = DeleteDC(mem_dc);
        }
        return Err(VnCoreError::Failure("CreateDIBSection failed".to_owned()));
    }
    // SAFETY: Select the newly created DIB into `mem_dc` and configure HALFTONE stretch mode.
    let prev: HGDIOBJ = unsafe { SelectObject(mem_dc, bmp.cast()) };
    // SAFETY: `mem_dc` is a valid compatible memory DC.
    unsafe {
        let _ = SetStretchBltMode(mem_dc, HALFTONE);
    }
    Ok(DibSurfaceHandles {
        memory_dc: mem_dc as isize,
        bitmap: bmp as isize,
        previous_object: prev as isize,
        bits: bits as isize,
    })
}

/// Destroys a GDI DIB surface previously created by [`create_dib_surface`].
pub fn destroy_dib_surface(surface: &mut DibSurfaceHandles) {
    if surface.memory_dc != 0 && surface.previous_object != 0 {
        // SAFETY: Restore the original GDI object before deleting our DIB and DC.
        unsafe {
            let _ = SelectObject(surface.memory_dc as HDC, surface.previous_object as HGDIOBJ);
        }
    }
    if surface.bitmap != 0 {
        // SAFETY: `bitmap` was returned by `CreateDIBSection` and is deleted once.
        unsafe {
            let _ = DeleteObject(surface.bitmap as HGDIOBJ);
        }
    }
    if surface.memory_dc != 0 {
        // SAFETY: `memory_dc` was returned by `CreateCompatibleDC` and is deleted once.
        unsafe {
            let _ = DeleteDC(surface.memory_dc as HDC);
        }
    }
    *surface = DibSurfaceHandles::default();
}

/// Creates an auto-reset high-resolution waitable timer (falling back to standard if unsupported).
///
/// # Errors
/// Returns [`VnCoreError::Failure`] when timer creation fails.
pub fn create_high_res_timer() -> Result<isize, VnCoreError> {
    // SAFETY: `CreateWaitableTimerExW` creates an anonymous auto-reset high-res waitable timer.
    let mut handle = unsafe {
        CreateWaitableTimerExW(
            std::ptr::null(),
            std::ptr::null(),
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            TIMER_ALL_ACCESS,
        )
    };
    if handle.is_null() {
        // SAFETY: Fallback to standard auto-reset waitable timer on downlevel systems.
        handle = unsafe { CreateWaitableTimerW(std::ptr::null(), 0, std::ptr::null()) };
    }
    if handle.is_null() {
        return Err(VnCoreError::Failure(
            "CreateWaitableTimer failed".to_owned(),
        ));
    }
    Ok(handle as isize)
}

/// Arms `timer` with relative or absolute `due_100ns` intervals.
#[must_use]
pub fn set_waitable_timer(timer: isize, due_100ns: i64) -> bool {
    if timer == 0 {
        return false;
    }
    // SAFETY: `due_100ns` is passed by pointer as `i64` (binary layout identical to `LARGE_INTEGER`).
    unsafe {
        SetWaitableTimer(
            timer as HANDLE,
            &raw const due_100ns,
            0,
            None,
            std::ptr::null(),
            0,
        ) != 0
    }
}

/// Cancels an armed waitable `timer`.
#[must_use]
pub fn cancel_waitable_timer(timer: isize) -> bool {
    if timer == 0 {
        return false;
    }
    // SAFETY: `timer` is a caller-owned waitable timer handle.
    unsafe { CancelWaitableTimer(timer as HANDLE) != 0 }
}

/// Waits for either `first` (`0`) or `second` (`1`) handle, returning `258` on `WAIT_TIMEOUT`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] on null handle or [`VnCoreError::Failure`] on `WAIT_FAILED`.
pub fn wait_for_any_of_two(
    first: isize,
    second: isize,
    timeout_ms: u32,
) -> Result<i32, VnCoreError> {
    if first == 0 || second == 0 {
        return Err(VnCoreError::InvalidArg("wait handles must be non-null"));
    }
    let handles = [first as HANDLE, second as HANDLE];
    // SAFETY: Both handles in `handles` are non-null Win32 wait handles.
    let res = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, timeout_ms) };
    if res == WAIT_FAILED {
        return Err(VnCoreError::Failure(
            "WaitForMultipleObjects failed".to_owned(),
        ));
    }
    if res == WAIT_TIMEOUT {
        return Ok(258);
    }
    if res == WAIT_OBJECT_0 {
        Ok(0)
    } else if res == WAIT_OBJECT_0 + 1 {
        Ok(1)
    } else {
        Ok(res.cast_signed())
    }
}

/// Returns the current foreground window HWND (`0` if none).
#[must_use]
pub fn get_foreground_window() -> i64 {
    // SAFETY: `GetForegroundWindow` takes no arguments and is thread-safe.
    unsafe { GetForegroundWindow() as i64 }
}

/// Queries the bounding rectangle of `hwnd`.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] when `GetWindowRect` fails.
pub fn get_window_rect(hwnd: i64) -> Result<RECT, VnCoreError> {
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: `rc` is stack-allocated and `GetWindowRect` validates `hwnd`.
    if unsafe { GetWindowRect(hwnd as HWND, &raw mut rc) } == 0 {
        return Err(VnCoreError::Failure("GetWindowRect failed".to_owned()));
    }
    Ok(rc)
}

/// Queries current screen cursor coordinates.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] on locked/headless desktops where `GetCursorPos` returns 0.
pub fn get_cursor_pos() -> Result<POINT, VnCoreError> {
    let mut pt = POINT { x: 0, y: 0 };
    // SAFETY: `pt` is stack-allocated `POINT`.
    if unsafe { GetCursorPos(&raw mut pt) } == 0 {
        return Err(VnCoreError::Failure("GetCursorPos failed".to_owned()));
    }
    Ok(pt)
}

/// Returns `GetSystemMetrics(index)`.
#[must_use]
pub fn get_system_metrics(index: i32) -> i32 {
    // SAFETY: `GetSystemMetrics` takes an integer metric constant with no pointer arguments.
    unsafe { GetSystemMetrics(index) }
}

/// Queries the display refresh frequency in Hz for `device_name_nul` (or primary if `None`).
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if `EnumDisplaySettingsW` fails.
pub fn get_display_frequency(device_name_nul: Option<&[u16]>) -> Result<u32, VnCoreError> {
    let mut dm = DEVMODEW {
        dmSize: u16::try_from(std::mem::size_of::<DEVMODEW>()).unwrap_or(220),
        ..Default::default()
    };
    let dev_ptr = device_name_nul.map_or(std::ptr::null(), <[u16]>::as_ptr);
    // SAFETY: `dev_ptr` is null or NUL-terminated UTF-16; `dm.dmSize` is initialized.
    if unsafe { EnumDisplaySettingsW(dev_ptr, ENUM_CURRENT_SETTINGS, &raw mut dm) } == 0 {
        return Err(VnCoreError::Failure(
            "EnumDisplaySettingsW failed".to_owned(),
        ));
    }
    Ok(dm.dmDisplayFrequency)
}

unsafe extern "system" fn collect_hwnd_proc(hwnd: HWND, lparam: LPARAM) -> i32 {
    // SAFETY: `lparam` points to `&mut Vec<i64>` passed synchronously from `enum_*_windows`.
    let vec = unsafe { &mut *(lparam as *mut Vec<i64>) };
    vec.push(hwnd as i64);
    1
}

/// Collects all top-level window HWNDs via `EnumWindows`.
#[must_use]
pub fn enum_top_level_windows() -> Vec<i64> {
    let mut list = Vec::<i64>::with_capacity(64);
    // SAFETY: Synchronous callback writes HWNDs into `list` while `&mut list` outlives the call.
    unsafe {
        let _ = EnumWindows(Some(collect_hwnd_proc), (&raw mut list) as LPARAM);
    }
    list
}

/// Collects all child window HWNDs under `parent` via `EnumChildWindows`.
#[must_use]
pub fn enum_child_windows(parent: i64) -> Vec<i64> {
    let mut list = Vec::<i64>::with_capacity(16);
    // SAFETY: Synchronous callback writes HWNDs into `list` while `&mut list` outlives the call.
    unsafe {
        let _ = EnumChildWindows(
            parent as HWND,
            Some(collect_hwnd_proc),
            (&raw mut list) as LPARAM,
        );
    }
    list
}

/// Reads window title text (`GetWindowTextW`) into `out_buf`, returning code units written.
#[must_use]
pub fn get_window_text_u16(hwnd: i64, out_buf: &mut [u16]) -> i32 {
    if out_buf.is_empty() {
        return 0;
    }
    let cap = i32::try_from(out_buf.len()).unwrap_or(i32::MAX);
    // SAFETY: `out_buf` has at least `cap` writable UTF-16 code units.
    unsafe { GetWindowTextW(hwnd as HWND, out_buf.as_mut_ptr(), cap) }
}

/// Reads window class name (`GetClassNameW`) into `out_buf`, returning code units written.
#[must_use]
pub fn get_class_name_u16(hwnd: i64, out_buf: &mut [u16]) -> i32 {
    if out_buf.is_empty() {
        return 0;
    }
    let cap = i32::try_from(out_buf.len()).unwrap_or(i32::MAX);
    // SAFETY: `out_buf` has at least `cap` writable UTF-16 code units.
    unsafe { GetClassNameW(hwnd as HWND, out_buf.as_mut_ptr(), cap) }
}

/// Returns the current process pseudo-handle.
#[must_use]
pub fn get_current_process() -> i64 {
    // SAFETY: `GetCurrentProcess` returns a constant pseudo-handle.
    unsafe { GetCurrentProcess() as i64 }
}

/// Returns the calling thread ID.
#[must_use]
pub fn get_current_thread_id() -> u32 {
    // SAFETY: `GetCurrentThreadId` returns the OS thread ID with no side effects.
    unsafe { GetCurrentThreadId() }
}

/// Queries system-wide `(idle, kernel, user)` times.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] when `GetSystemTimes` fails.
pub fn get_system_times() -> Result<(FILETIME, FILETIME, FILETIME), VnCoreError> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: Output pointers refer to initialized stack `FILETIME` structs.
    if unsafe { GetSystemTimes(&raw mut idle, &raw mut kernel, &raw mut user) } == 0 {
        return Err(VnCoreError::Failure("GetSystemTimes failed".to_owned()));
    }
    Ok((idle, kernel, user))
}

/// Queries current thread `(kernel, user)` execution times.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] when `GetThreadTimes` fails.
pub fn get_current_thread_times() -> Result<(FILETIME, FILETIME), VnCoreError> {
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: Output pointers refer to stack `FILETIME` structs for the pseudo-handle `GetCurrentThread`.
    if unsafe {
        GetThreadTimes(
            GetCurrentThread(),
            &raw mut creation,
            &raw mut exit,
            &raw mut kernel,
            &raw mut user,
        )
    } == 0
    {
        return Err(VnCoreError::Failure("GetThreadTimes failed".to_owned()));
    }
    Ok((kernel, user))
}

/// Queries `(kernel, user)` times for `process_handle`.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] when `GetProcessTimes` fails.
pub fn get_process_times(process_handle: i64) -> Result<(FILETIME, FILETIME), VnCoreError> {
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: Output pointers target initialized stack `FILETIME` structs.
    if unsafe {
        GetProcessTimes(
            process_handle as HANDLE,
            &raw mut creation,
            &raw mut exit,
            &raw mut kernel,
            &raw mut user,
        )
    } == 0
    {
        return Err(VnCoreError::Failure("GetProcessTimes failed".to_owned()));
    }
    Ok((kernel, user))
}

/// Queries extended process memory counters (`PROCESS_MEMORY_COUNTERS_EX`).
///
/// # Errors
/// Returns [`VnCoreError::Failure`] when `GetProcessMemoryInfo` fails.
pub fn get_process_memory_info(
    process_handle: i64,
) -> Result<PROCESS_MEMORY_COUNTERS_EX, VnCoreError> {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: u32::try_from(std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>()).unwrap_or(80),
        ..Default::default()
    };
    let cb = counters.cb;
    // SAFETY: `counters` is stack-allocated with `cb` set to `size_of::<PROCESS_MEMORY_COUNTERS_EX>()`.
    if unsafe { GetProcessMemoryInfo(process_handle as HANDLE, (&raw mut counters).cast(), cb) }
        == 0
    {
        return Err(VnCoreError::Failure(
            "GetProcessMemoryInfo failed".to_owned(),
        ));
    }
    Ok(counters)
}

/// Returns `GetDC(NULL)`.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] when `GetDC` fails.
pub fn get_screen_dc() -> Result<isize, VnCoreError> {
    // SAFETY: Requests screen device context; caller manages release if required.
    let dc = unsafe { GetDC(std::ptr::null_mut()) };
    if dc.is_null() {
        return Err(VnCoreError::Failure("GetDC(NULL) failed".to_owned()));
    }
    Ok(dc as isize)
}

/// Finds a top-level window by NUL-terminated class name (`0` if not found).
#[must_use]
pub fn find_window_by_class(class_nul: &[u16]) -> i64 {
    // SAFETY: `class_nul` is NUL-terminated UTF-16.
    unsafe { FindWindowW(class_nul.as_ptr(), std::ptr::null()) as i64 }
}

/// Arguments for [`send_message_timeout`].
#[derive(Debug, Clone, Copy)]
pub struct SendMessageTimeoutArgs {
    /// Target window HWND.
    pub hwnd: i64,
    /// Win32 message identifier.
    pub message: u32,
    /// Message `WPARAM`.
    pub wparam: usize,
    /// Message `LPARAM`.
    pub lparam: isize,
    /// `SMTO_*` flags.
    pub flags: u32,
    /// Timeout in milliseconds.
    pub timeout_ms: u32,
}

/// Sends a message with timeout via `SendMessageTimeoutW`.
///
/// # Errors
/// Returns `Err((VnCoreError::Failure, win32_err))` when `SendMessageTimeoutW` fails.
pub fn send_message_timeout(args: SendMessageTimeoutArgs) -> Result<isize, (VnCoreError, i32)> {
    let mut result: usize = 0;
    // SAFETY: `SendMessageTimeoutW` validates `hwnd` and stores reply in stack `result`.
    let ok = unsafe {
        SendMessageTimeoutW(
            args.hwnd as HWND,
            args.message,
            WPARAM::from(args.wparam),
            LPARAM::from(args.lparam),
            args.flags,
            args.timeout_ms,
            &raw mut result,
        )
    };
    if ok == 0 {
        return Err((
            VnCoreError::Failure("SendMessageTimeoutW failed".to_owned()),
            last_win32_error(),
        ));
    }
    Ok(result.cast_signed())
}

/// Reads 32-bit window style word (`GetWindowLongW`).
#[must_use]
pub fn get_window_long(hwnd: i64, index: i32) -> i32 {
    // SAFETY: `GetWindowLongW` safely returns 0 on invalid `hwnd`.
    unsafe { GetWindowLongW(hwnd as HWND, index) }
}

/// Sets 32-bit window style word (`SetWindowLongW`), returning the previous value.
#[must_use]
pub fn set_window_long(hwnd: i64, index: i32, value: i32) -> i32 {
    // SAFETY: `SetWindowLongW` returns 0 cleanly when `hwnd` is invalid.
    unsafe { SetWindowLongW(hwnd as HWND, index, value) }
}

/// Arguments for [`set_window_pos`].
#[derive(Debug, Clone, Copy)]
pub struct WindowPosArgs {
    /// Target window HWND.
    pub hwnd: i64,
    /// Preceding Z-order HWND (`HWND_TOPMOST`, `HWND_BOTTOM`, etc.).
    pub insert_after: i64,
    /// Left pixel coordinate.
    pub x: i32,
    /// Top pixel coordinate.
    pub y: i32,
    /// New width in pixels.
    pub cx: i32,
    /// New height in pixels.
    pub cy: i32,
    /// `SWP_*` positioning flags.
    pub flags: u32,
}

/// Calls `SetWindowPos`.
#[must_use]
pub fn set_window_pos(args: WindowPosArgs) -> bool {
    // SAFETY: `SetWindowPos` validates handles and returns 0 cleanly on invalid HWNDs.
    unsafe {
        SetWindowPos(
            args.hwnd as HWND,
            args.insert_after as HWND,
            args.x,
            args.y,
            args.cx,
            args.cy,
            args.flags,
        ) != 0
    }
}

/// Calls `GetWindowThreadProcessId` returning `(thread_id, process_id)`.
#[must_use]
pub fn get_window_thread_process_id(hwnd: i64) -> (u32, u32) {
    let mut pid = 0u32;
    // SAFETY: `pid` is a valid stack `u32`.
    let tid = unsafe { GetWindowThreadProcessId(hwnd as HWND, &raw mut pid) };
    (tid, pid)
}

/// Calls `SetWindowDisplayAffinity` returning `Ok(())` or `(Failure, last_error)`.
///
/// # Errors
/// Returns `Err((VnCoreError::Failure, win32_err))` on failure (including invalid HWND).
pub fn set_window_display_affinity(hwnd: i64, affinity: u32) -> Result<(), (VnCoreError, i32)> {
    // SAFETY: `SetWindowDisplayAffinity` validates `hwnd` and updates last error on failure.
    if unsafe { SetWindowDisplayAffinity(hwnd as HWND, affinity) } == 0 {
        return Err((
            VnCoreError::Failure("SetWindowDisplayAffinity failed".to_owned()),
            last_win32_error(),
        ));
    }
    Ok(())
}

/// Returns `IsWindowVisible(hwnd)`.
#[must_use]
pub fn is_window_visible(hwnd: i64) -> bool {
    // SAFETY: `IsWindowVisible` safely handles invalid HWNDs.
    unsafe { IsWindowVisible(hwnd as HWND) != 0 }
}

/// Deletes a GDI object (`DeleteObject`).
#[must_use]
pub fn delete_gdi_object(handle: isize) -> bool {
    // SAFETY: Caller passes an owned `HGDIOBJ` handle.
    unsafe { DeleteObject(handle as HGDIOBJ) != 0 }
}

/// Destroys a Win32 `HICON` (`DestroyIcon`).
#[must_use]
pub fn destroy_icon(handle: isize) -> bool {
    // SAFETY: Caller passes an owned `HICON` handle.
    unsafe { DestroyIcon(handle as HICON) != 0 }
}

/// Returns `MonitorFromPoint(POINT{x, y}, flags)`.
#[must_use]
pub fn monitor_from_point(x: i32, y: i32, flags: u32) -> i64 {
    // SAFETY: `MonitorFromPoint` takes POD `POINT` by value.
    unsafe { MonitorFromPoint(POINT { x, y }, flags) as i64 }
}

/// Queries `GetMonitorInfoW` for `monitor`.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] when `monitor` is invalid.
pub fn get_monitor_info(monitor: i64) -> Result<MONITORINFO, VnCoreError> {
    let mut mi = MONITORINFO {
        cbSize: u32::try_from(std::mem::size_of::<MONITORINFO>()).unwrap_or(40),
        ..Default::default()
    };
    // SAFETY: `mi` has `cbSize` initialized to `size_of::<MONITORINFO>()`.
    if unsafe { GetMonitorInfoW(monitor as HMONITOR, &raw mut mi) } == 0 {
        return Err(VnCoreError::Failure("GetMonitorInfoW failed".to_owned()));
    }
    Ok(mi)
}

/// Query extended window style for quick test assertions.
#[must_use]
pub fn get_window_ex_style(hwnd: i64) -> i32 {
    get_window_long(hwnd, GWL_EXSTYLE)
}

// ---------------------------------------------------------------------------
// 4-slot keyboard & 8-slot WinEvent C callback trampolines with drain wait
// ---------------------------------------------------------------------------

const KBD_SLOT_COUNT: usize = 4;
const WIN_EVENT_SLOT_COUNT: usize = 8;

type KeyboardHookCallback = unsafe extern "system" fn(i64, *const VnKeyboardHookEventV2) -> i32;
type WinEventHookCallback = unsafe extern "system" fn(i64, u32, i64);

#[derive(Clone, Copy)]
struct HookSlotBinding {
    hook: isize,
    cb: usize,
    ctx: i64,
}

struct HookSlot {
    binding: RwLock<HookSlotBinding>,
    in_flight: AtomicI32,
    active_thread: AtomicU32,
    drain_lock: Mutex<()>,
    drain_cv: Condvar,
}

impl HookSlot {
    const fn new() -> Self {
        Self {
            binding: RwLock::new(HookSlotBinding {
                hook: 0,
                cb: 0,
                ctx: 0,
            }),
            in_flight: AtomicI32::new(0),
            active_thread: AtomicU32::new(0),
            drain_lock: Mutex::new(()),
            drain_cv: Condvar::new(),
        }
    }

    fn enter_callback(&self) -> (isize, Option<(usize, i64, u32)>) {
        let guard = self.binding.read();
        let next_hook = guard.hook;
        if guard.cb == 0 {
            return (next_hook, None);
        }
        self.in_flight.fetch_add(1, Ordering::AcqRel);
        // SAFETY: `GetCurrentThreadId` takes no args and returns current OS thread ID.
        let tid = unsafe { GetCurrentThreadId() };
        let prev = self.active_thread.swap(tid, Ordering::AcqRel);
        (next_hook, Some((guard.cb, guard.ctx, prev)))
    }

    fn exit_callback(&self, prev_tid: u32) {
        self.active_thread.store(prev_tid, Ordering::Release);
        if self.in_flight.fetch_sub(1, Ordering::AcqRel) == 1 {
            let _guard = self.drain_lock.lock();
            self.drain_cv.notify_all();
        }
    }

    fn wait_drain(&self) {
        // SAFETY: `GetCurrentThreadId` takes no args and returns current OS thread ID.
        let self_tid = unsafe { GetCurrentThreadId() };
        let mut guard = self.drain_lock.lock();
        while self.in_flight.load(Ordering::Acquire) != 0
            && self.active_thread.load(Ordering::Acquire) != self_tid
        {
            self.drain_cv.wait(&mut guard);
        }
    }

    fn try_claim(&self, callback: usize, context: i64) -> bool {
        if self.binding.read().hook != 0 || self.in_flight.load(Ordering::Acquire) != 0 {
            return false;
        }
        let mut guard = self.binding.write();
        guard.cb = callback;
        guard.ctx = context;
        true
    }

    fn clear_binding(&self) {
        let mut guard = self.binding.write();
        guard.cb = 0;
        guard.ctx = 0;
        guard.hook = 0;
    }

    fn set_hook(&self, hook: isize) {
        self.binding.write().hook = hook;
    }
}

static KBD_INSTALL_LOCK: Mutex<()> = Mutex::new(());
static EVENT_INSTALL_LOCK: Mutex<()> = Mutex::new(());

static KBD_SLOTS: [HookSlot; KBD_SLOT_COUNT] = [
    HookSlot::new(),
    HookSlot::new(),
    HookSlot::new(),
    HookSlot::new(),
];

static WIN_EVENT_SLOTS: [HookSlot; WIN_EVENT_SLOT_COUNT] = [
    HookSlot::new(),
    HookSlot::new(),
    HookSlot::new(),
    HookSlot::new(),
    HookSlot::new(),
    HookSlot::new(),
    HookSlot::new(),
    HookSlot::new(),
];

unsafe fn dispatch_kbd_slot(slot_idx: usize, code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let slot = &KBD_SLOTS[slot_idx];
    let (next_hook, entered) = if code >= 0 && lparam != 0 {
        slot.enter_callback()
    } else {
        (slot.binding.read().hook, None)
    };
    let mut handled = 0_i32;
    if let Some((cb_raw, ctx, prev_tid)) = entered {
        // SAFETY: `lparam` is non-null `KBDLLHOOKSTRUCT*` for `WH_KEYBOARD_LL` with `code >= 0`.
        let key = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        let event = VnKeyboardHookEventV2 {
            vk_code: key.vkCode,
            scan_code: key.scanCode,
            flags: key.flags,
            time: key.time,
            extra_info: key.dwExtraInfo.cast_signed() as i64,
            message: i32::try_from(wparam).unwrap_or(0),
            reserved: 0,
        };
        // SAFETY: `cb_raw` is a validated caller function pointer installed in this slot.
        let cb: KeyboardHookCallback = unsafe { std::mem::transmute(cb_raw) };
        // SAFETY: Invokes `KeyboardHookCallback(context, &event)`.
        handled = unsafe { cb(ctx, &raw const event) };
        slot.exit_callback(prev_tid);
    }
    if handled != 0 {
        return 1;
    }
    // SAFETY: Standard Windows hook chain continuation.
    unsafe { CallNextHookEx(next_hook as HHOOK, code, wparam, lparam) }
}

unsafe extern "system" fn kbd_trampoline_0(c: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Delegates to slot 0 handler.
    unsafe { dispatch_kbd_slot(0, c, w, l) }
}
unsafe extern "system" fn kbd_trampoline_1(c: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Delegates to slot 1 handler.
    unsafe { dispatch_kbd_slot(1, c, w, l) }
}
unsafe extern "system" fn kbd_trampoline_2(c: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Delegates to slot 2 handler.
    unsafe { dispatch_kbd_slot(2, c, w, l) }
}
unsafe extern "system" fn kbd_trampoline_3(c: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Delegates to slot 3 handler.
    unsafe { dispatch_kbd_slot(3, c, w, l) }
}

const KBD_TRAMPOLINES: [unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT; KBD_SLOT_COUNT] = [
    kbd_trampoline_0,
    kbd_trampoline_1,
    kbd_trampoline_2,
    kbd_trampoline_3,
];

unsafe fn dispatch_win_event_slot(slot_idx: usize, event: u32, hwnd: HWND) {
    let slot = &WIN_EVENT_SLOTS[slot_idx];
    let (_, entered) = slot.enter_callback();
    if let Some((cb_raw, ctx, prev_tid)) = entered {
        // SAFETY: `cb_raw` is a validated caller callback pointer installed in this slot.
        let cb: WinEventHookCallback = unsafe { std::mem::transmute(cb_raw) };
        // SAFETY: Invokes `WinEventHookCallback(context, event_type, hwnd)`.
        unsafe { cb(ctx, event, hwnd as isize as i64) };
        slot.exit_callback(prev_tid);
    }
}

macro_rules! win_event_trampoline {
    ($name:ident, $idx:expr) => {
        unsafe extern "system" fn $name(
            _: HWINEVENTHOOK,
            e: u32,
            h: HWND,
            _: i32,
            _: i32,
            _: u32,
            _: u32,
        ) {
            // SAFETY: Delegates to fixed WinEvent hook slot `$idx`.
            unsafe { dispatch_win_event_slot($idx, e, h) };
        }
    };
}

win_event_trampoline!(we_trampoline_0, 0);
win_event_trampoline!(we_trampoline_1, 1);
win_event_trampoline!(we_trampoline_2, 2);
win_event_trampoline!(we_trampoline_3, 3);
win_event_trampoline!(we_trampoline_4, 4);
win_event_trampoline!(we_trampoline_5, 5);
win_event_trampoline!(we_trampoline_6, 6);
win_event_trampoline!(we_trampoline_7, 7);

type WinEventTrampoline = unsafe extern "system" fn(HWINEVENTHOOK, u32, HWND, i32, i32, u32, u32);
const WIN_EVENT_TRAMPOLINES: [WinEventTrampoline; WIN_EVENT_SLOT_COUNT] = [
    we_trampoline_0,
    we_trampoline_1,
    we_trampoline_2,
    we_trampoline_3,
    we_trampoline_4,
    we_trampoline_5,
    we_trampoline_6,
    we_trampoline_7,
];

/// Installs a 4-slot `WH_KEYBOARD_LL` callback hook (`cb(context, &VnKeyboardHookEventV2)`).
///
/// # Errors
/// Returns `Err((VnCoreError::*, win32_err))` on null callback, slot exhaustion (`ERROR_OUT_OF_STRUCTURES`), or OS error.
pub fn keyboard_hook_install(callback: usize, context: i64) -> Result<i32, (VnCoreError, i32)> {
    if callback == 0 {
        return Err((VnCoreError::InvalidArg("null keyboard hook callback"), 0));
    }
    let _guard = KBD_INSTALL_LOCK.lock();
    for (idx, slot) in KBD_SLOTS.iter().enumerate() {
        if !slot.try_claim(callback, context) {
            continue;
        }
        // SAFETY: Installs OS low-level keyboard hook using current module handle and slot trampoline.
        let hhook = unsafe {
            let hmod = GetModuleHandleW(std::ptr::null());
            SetWindowsHookExW(WH_KEYBOARD_LL, Some(KBD_TRAMPOLINES[idx]), hmod, 0)
        };
        if hhook.is_null() {
            let err = last_win32_error();
            slot.clear_binding();
            return Err((
                VnCoreError::Failure("SetWindowsHookExW failed".to_owned()),
                err,
            ));
        }
        slot.set_hook(hhook as isize);
        return Ok(i32::try_from(idx).unwrap_or(0));
    }
    Err((
        VnCoreError::LimitExceeded("no free keyboard hook slots"),
        ERROR_OUT_OF_STRUCTURES.cast_signed(),
    ))
}

/// Uninstalls a `WH_KEYBOARD_LL` hook slot and drains active off-thread callbacks.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] when `slot_index` is out of `0..4`, or [`VnCoreError::Failure`] on OS unhook failure.
pub fn keyboard_hook_uninstall(slot_index: i32) -> Result<(), VnCoreError> {
    let Ok(idx) = usize::try_from(slot_index) else {
        return Err(VnCoreError::InvalidArg("invalid keyboard hook slot"));
    };
    let Some(slot) = KBD_SLOTS.get(idx) else {
        return Err(VnCoreError::InvalidArg("invalid keyboard hook slot"));
    };
    let ok = {
        let _guard = KBD_INSTALL_LOCK.lock();
        let hook = {
            let mut binding = slot.binding.write();
            binding.cb = 0;
            binding.ctx = 0;
            binding.hook
        };
        let res = if hook != 0 {
            // SAFETY: `hook` was installed via `SetWindowsHookExW` in this slot.
            unsafe { UnhookWindowsHookEx(hook as HHOOK) != 0 }
        } else {
            true
        };
        if res {
            slot.binding.write().hook = 0;
        }
        res
    };
    slot.wait_drain();
    if ok {
        Ok(())
    } else {
        Err(VnCoreError::Failure(
            "UnhookWindowsHookEx failed".to_owned(),
        ))
    }
}

/// Installs an 8-slot `WinEvent` callback hook (`cb(context, event_type, hwnd)`).
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`], [`VnCoreError::LimitExceeded`], or [`VnCoreError::Failure`].
pub fn win_event_hook_install(
    range: (u32, u32),
    callback: usize,
    context: i64,
) -> Result<i32, VnCoreError> {
    if callback == 0 {
        return Err(VnCoreError::InvalidArg("null WinEvent hook callback"));
    }
    let _guard = EVENT_INSTALL_LOCK.lock();
    for (idx, slot) in WIN_EVENT_SLOTS.iter().enumerate() {
        if !slot.try_claim(callback, context) {
            continue;
        }
        // SAFETY: Installs out-of-context WinEvent hook using static slot trampoline.
        let hook = unsafe {
            SetWinEventHook(
                range.0,
                range.1,
                std::ptr::null_mut(),
                Some(WIN_EVENT_TRAMPOLINES[idx]),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        if hook.is_null() {
            slot.clear_binding();
            return Err(VnCoreError::Failure("SetWinEventHook failed".to_owned()));
        }
        slot.set_hook(hook as isize);
        return Ok(i32::try_from(idx).unwrap_or(0));
    }
    Err(VnCoreError::LimitExceeded("no free WinEvent hook slots"))
}

/// Uninstalls a `WinEvent` hook slot and drains active off-thread callbacks.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] when `slot_index` is out of `0..8`, or [`VnCoreError::Failure`] on OS unhook failure.
pub fn win_event_hook_uninstall(slot_index: i32) -> Result<(), VnCoreError> {
    let Ok(idx) = usize::try_from(slot_index) else {
        return Err(VnCoreError::InvalidArg("invalid WinEvent hook slot"));
    };
    let Some(slot) = WIN_EVENT_SLOTS.get(idx) else {
        return Err(VnCoreError::InvalidArg("invalid WinEvent hook slot"));
    };
    let ok = {
        let _guard = EVENT_INSTALL_LOCK.lock();
        let hook = {
            let mut binding = slot.binding.write();
            binding.cb = 0;
            binding.ctx = 0;
            binding.hook
        };
        let res = if hook != 0 {
            // SAFETY: `hook` was installed via `SetWinEventHook` in this slot.
            unsafe { UnhookWinEvent(hook as HWINEVENTHOOK) != 0 }
        } else {
            true
        };
        if res {
            slot.binding.write().hook = 0;
        }
        res
    };
    slot.wait_drain();
    if ok {
        Ok(())
    } else {
        Err(VnCoreError::Failure("UnhookWinEvent failed".to_owned()))
    }
}

/// Calls `DwmSetWindowAttribute` for an integer attribute and returns raw `HRESULT`.
#[must_use]
pub fn dwm_set_window_attribute_int(hwnd: i64, attribute: i32, value: i32) -> i32 {
    // SAFETY: `DwmSetWindowAttribute` reads 4 bytes from stack `val` when `cbAttribute == 4`.
    unsafe {
        DwmSetWindowAttribute(
            hwnd as HWND,
            attribute.cast_unsigned(),
            (&raw const value).cast(),
            u32::try_from(std::mem::size_of::<i32>()).unwrap_or(4),
        )
    }
}

/// Calls `DwmFlush` and returns raw `HRESULT`.
#[must_use]
pub fn dwm_flush() -> i32 {
    // SAFETY: `DwmFlush` takes no pointers and flushes the DWM composition queue.
    unsafe { DwmFlush() }
}

/// Registers a global hotkey (`RegisterHotKey`), returning Win32 last-error on failure.
///
/// # Errors
/// Returns `(VnCoreError::Failure, win32_err)` if `RegisterHotKey` fails.
pub fn register_hotkey(
    hwnd: i64,
    id: i32,
    modifiers: u32,
    vk: u32,
) -> Result<(), (VnCoreError, i32)> {
    // SAFETY: `SetLastError` + `RegisterHotKey` write only thread-local error state.
    unsafe {
        SetLastError(0);
        if RegisterHotKey(hwnd as HWND, id, modifiers, vk) != 0 {
            Ok(())
        } else {
            Err((
                VnCoreError::Failure("RegisterHotKey failed".to_owned()),
                GetLastError().cast_signed(),
            ))
        }
    }
}

/// Unregisters a global hotkey (`UnregisterHotKey`).
#[must_use]
pub fn unregister_hotkey(hwnd: i64, id: i32) -> bool {
    // SAFETY: Valid Win32 HWND/id arguments.
    unsafe { UnregisterHotKey(hwnd as HWND, id) != 0 }
}

/// Registers `hwnd` as a clipboard format listener (`AddClipboardFormatListener`).
///
/// # Errors
/// Returns `(VnCoreError::Failure, win32_err)` on failure.
pub fn add_clipboard_format_listener(hwnd: i64) -> Result<(), (VnCoreError, i32)> {
    // SAFETY: Valid Win32 `AddClipboardFormatListener` call.
    unsafe {
        SetLastError(0);
        if AddClipboardFormatListener(hwnd as HWND) != 0 {
            Ok(())
        } else {
            Err((
                VnCoreError::Failure("AddClipboardFormatListener failed".to_owned()),
                GetLastError().cast_signed(),
            ))
        }
    }
}

/// Unregisters `hwnd` as a clipboard format listener (`RemoveClipboardFormatListener`).
#[must_use]
pub fn remove_clipboard_format_listener(hwnd: i64) -> bool {
    // SAFETY: Valid Win32 `RemoveClipboardFormatListener` call.
    unsafe { RemoveClipboardFormatListener(hwnd as HWND) != 0 }
}

/// Queries the current clipboard owner window (`GetClipboardOwner`).
#[must_use]
pub fn get_clipboard_owner() -> i64 {
    // SAFETY: No pointer arguments.
    unsafe { GetClipboardOwner() as i64 }
}

/// Queries the system clipboard sequence number (`GetClipboardSequenceNumber`).
#[must_use]
pub fn get_clipboard_sequence_number() -> u32 {
    // SAFETY: No pointer arguments.
    unsafe { GetClipboardSequenceNumber() }
}

/// Queries per-monitor effective/raw/angular DPI (`GetDpiForMonitor`).
///
/// # Errors
/// Returns [`VnCoreError::Failure`] when `GetDpiForMonitor` returns a failing `HRESULT`.
pub fn get_dpi_for_monitor(monitor: i64, dpi_type: i32) -> Result<(u32, u32), VnCoreError> {
    let (mut dx, mut dy) = (0_u32, 0_u32);
    // SAFETY: Stack `dx`/`dy` pointers are valid writable `u32`s.
    let hr = unsafe {
        GetDpiForMonitor(
            monitor as HMONITOR,
            dpi_type as MONITOR_DPI_TYPE,
            &raw mut dx,
            &raw mut dy,
        )
    };
    if hr >= 0 {
        Ok((dx, dy))
    } else {
        Err(VnCoreError::Failure("GetDpiForMonitor failed".to_owned()))
    }
}

/// Queries DPI for `hwnd` (`GetDpiForWindow`).
#[must_use]
pub fn get_dpi_for_window(hwnd: i64) -> u32 {
    // SAFETY: Valid `GetDpiForWindow` call.
    unsafe { GetDpiForWindow(hwnd as HWND) }
}

/// Copies a screen rectangle via `BitBlt(..., SRCCOPY)` and flushes GDI (`GdiFlush`).
#[must_use]
pub fn capture_screen_rect(
    dest_dc: i64,
    source_dc: i64,
    size: [i32; 2],
    src_origin: [i32; 2],
) -> bool {
    // SAFETY: Caller supplies valid GDI HDCs from `GetScreenDc`/`CreateDibSurface`.
    let ok = unsafe {
        BitBlt(
            dest_dc as HDC,
            0,
            0,
            size[0],
            size[1],
            source_dc as HDC,
            src_origin[0],
            src_origin[1],
            SRCCOPY,
        ) != 0
    };
    if ok {
        // SAFETY: `GdiFlush` flushes the calling thread's GDI batch.
        unsafe {
            let _ = GdiFlush();
        }
    }
    ok
}

/// Clips `hwnd` to a rounded rectangle region; cleans up `HRGN` on failure.
#[must_use]
pub fn set_rounded_window_region(hwnd: i64, bounds: [i32; 4], ellipse: [i32; 2]) -> bool {
    // SAFETY: `CreateRoundRectRgn` returns an owned `HRGN` transferred to `SetWindowRgn` on success or deleted on failure.
    unsafe {
        let region = CreateRoundRectRgn(
            bounds[0], bounds[1], bounds[2], bounds[3], ellipse[0], ellipse[1],
        );
        if region.is_null() {
            return false;
        }
        if SetWindowRgn(hwnd as HWND, region, TRUE) == 0 {
            let _ = DeleteObject(region.cast());
            return false;
        }
        true
    }
}

/// Calls `ShowWindow(hwnd, command)`.
#[must_use]
pub fn show_window(hwnd: i64, command: i32) -> bool {
    // SAFETY: Standard Win32 `ShowWindow`.
    unsafe { ShowWindow(hwnd as HWND, command) != 0 }
}

/// Calls `SetForegroundWindow(hwnd)`.
#[must_use]
pub fn set_foreground_window(hwnd: i64) -> bool {
    // SAFETY: Standard Win32 `SetForegroundWindow`.
    unsafe { SetForegroundWindow(hwnd as HWND) != 0 }
}

/// Calls `BringWindowToTop(hwnd)`.
#[must_use]
pub fn bring_window_to_top(hwnd: i64) -> bool {
    // SAFETY: Standard Win32 `BringWindowToTop`.
    unsafe { BringWindowToTop(hwnd as HWND) != 0 }
}

/// Calls `AttachThreadInput(attach_id, attach_to, attach)`.
#[must_use]
pub fn attach_thread_input(attach_id: u32, attach_to: u32, attach: bool) -> bool {
    // SAFETY: Standard Win32 `AttachThreadInput`.
    unsafe { AttachThreadInput(attach_id, attach_to, i32::from(attach)) != 0 }
}

/// Calls `GetAncestor(hwnd, flags)`.
#[must_use]
pub fn get_ancestor(hwnd: i64, flags: u32) -> i64 {
    // SAFETY: Standard Win32 `GetAncestor`.
    unsafe { GetAncestor(hwnd as HWND, flags) as i64 }
}

/// Queries focused control handle via `GetGUIThreadInfo`.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] when `thread_id == 0` or `GetGUIThreadInfo` returns `0`.
pub fn get_gui_thread_focus(thread_id: u32) -> Result<i64, VnCoreError> {
    if thread_id == 0 {
        return Err(VnCoreError::Failure("invalid thread_id".to_owned()));
    }
    // SAFETY: `GUITHREADINFO` is a plain C struct initialized with `cbSize`.
    let mut info: GUITHREADINFO = unsafe { std::mem::zeroed() };
    info.cbSize = u32::try_from(std::mem::size_of::<GUITHREADINFO>()).unwrap_or(0);
    // SAFETY: `info` has `cbSize` set properly.
    if unsafe { GetGUIThreadInfo(thread_id, &raw mut info) } == 0 {
        return Err(VnCoreError::Failure("GetGUIThreadInfo failed".to_owned()));
    }
    Ok(info.hwndFocus as i64)
}

/// Calls `IsChild(parent, child)`.
#[must_use]
pub fn is_child(parent: i64, child: i64) -> bool {
    // SAFETY: Standard Win32 `IsChild`.
    unsafe { IsChild(parent as HWND, child as HWND) != 0 }
}

/// Calls `IsIconic(hwnd)`.
#[must_use]
pub fn is_iconic(hwnd: i64) -> bool {
    // SAFETY: Standard Win32 `IsIconic`.
    unsafe { IsIconic(hwnd as HWND) != 0 }
}

/// Calls `LockWorkStation()`, returning Win32 last-error on failure.
///
/// # Errors
/// Returns `(VnCoreError::Failure, win32_err)` if `LockWorkStation` fails.
pub fn lock_workstation() -> Result<(), (VnCoreError, i32)> {
    // SAFETY: No pointer arguments.
    unsafe {
        SetLastError(0);
        if LockWorkStation() != 0 {
            Ok(())
        } else {
            Err((
                VnCoreError::Failure("LockWorkStation failed".to_owned()),
                GetLastError().cast_signed(),
            ))
        }
    }
}

/// Calls `WindowFromPoint(POINT { x, y })`.
#[must_use]
pub fn window_from_point(x: i32, y: i32) -> i64 {
    // SAFETY: Standard Win32 `WindowFromPoint`.
    unsafe { WindowFromPoint(POINT { x, y }) as i64 }
}

/// Calls `GetWindow(hwnd, command)`.
#[must_use]
pub fn get_window(hwnd: i64, command: u32) -> i64 {
    // SAFETY: Standard Win32 `GetWindow`.
    unsafe { GetWindow(hwnd as HWND, command) as i64 }
}

/// Calls `GetWindowTextLengthW(hwnd)`.
#[must_use]
pub fn get_window_text_length(hwnd: i64) -> i32 {
    // SAFETY: Standard Win32 `GetWindowTextLengthW`.
    unsafe { GetWindowTextLengthW(hwnd as HWND) }
}

/// Calls `GetAsyncKeyState(vk)`.
#[must_use]
pub fn get_async_key_state(vk: i32) -> i16 {
    // SAFETY: Standard Win32 `GetAsyncKeyState`.
    unsafe { GetAsyncKeyState(vk) }
}

/// Releases a desktop screen DC obtained via `GetDC(null)`.
#[must_use]
pub fn release_screen_dc(dc: i64) -> bool {
    // SAFETY: `ReleaseDC` releases a `GetDC(null)` device context.
    unsafe { ReleaseDC(std::ptr::null_mut(), dc as HDC) != 0 }
}

/// Sends an extended virtual key press + release via `keybd_event`.
pub fn send_extended_key_tap(vk: u8) {
    // SAFETY: Injects extended virtual key down/up events without pointer arguments.
    unsafe {
        keybd_event(vk, 0, KEYEVENTF_EXTENDEDKEY, 0);
        keybd_event(vk, 0, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP, 0);
    }
}

/// Requests minimum timer resolution (`timeBeginPeriod`).
#[must_use]
pub fn time_begin_period(period_ms: u32) -> (u32, bool) {
    // SAFETY: Standard WinMM `timeBeginPeriod`.
    let res = unsafe { timeBeginPeriod(period_ms) };
    (res, res == TIMERR_NOERROR)
}

/// Ends a timer resolution request (`timeEndPeriod`).
#[must_use]
pub fn time_end_period(period_ms: u32) -> bool {
    // SAFETY: Standard WinMM `timeEndPeriod`.
    unsafe { timeEndPeriod(period_ms) == TIMERR_NOERROR }
}
