//! Win32 desktop host cache, window obscuration probing, fullscreen detection, and monitor DPI/device queries.

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, Ordering};

use vnotch_core::platform::{
    FullscreenHidePolicy, FullscreenType, ScreenRect, WindowStyleFlags, classify_fullscreen_rect,
    is_blocked_window_class_u16, should_hide_for_fullscreen_type,
};
use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    DISPLAY_DEVICEW, EnumDisplayDevicesW, GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GW_HWNDNEXT, GW_HWNDPREV, GWL_EXSTYLE, GWL_STYLE, GetClassNameW,
    GetWindow, GetWindowLongW, GetWindowPlacement, GetWindowRect, GetWindowThreadProcessId,
    IsIconic, IsWindow, IsWindowVisible, SW_SHOWMAXIMIZED, WINDOWPLACEMENT, WS_CAPTION,
    WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_THICKFRAME,
};
use windows_sys::core::BOOL;

const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 0x0000_0001;

const FULLSCREEN_MIN_WIDTH: i32 = 480;
const FULLSCREEN_MIN_HEIGHT: i32 = 320;
const FULLSCREEN_MAX_WALK: usize = 24;
const HWND_TOPMOST_RAW: isize = -1;
const HWND_NOTOPMOST_RAW: isize = -2;

static DESKTOP_HOST_CACHE: AtomicIsize = AtomicIsize::new(0);

struct DesktopProbeCtx {
    notch_hwnd: HWND,
    my_pid: u32,
    notch_rect: RECT,
    obscured: bool,
}

const fn empty_rect() -> RECT {
    RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    }
}

const fn rects_intersect(a: RECT, b: RECT) -> bool {
    a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
}

fn is_window_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: i32 = 0;
    // SAFETY: `cloaked` is a valid 4-byte stack buffer matching `sizeof(i32)` for `DWMWA_CLOAKED`.
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED.cast_unsigned(),
            (&raw mut cloaked).cast::<c_void>(),
            u32::try_from(size_of::<i32>()).unwrap_or(4),
        )
    };
    hr == 0 && cloaked != 0
}

fn try_get_window_bounds(hwnd: HWND) -> Option<RECT> {
    let mut rect = empty_rect();
    // SAFETY: `rect` is a valid `RECT` out-parameter matching `sizeof(RECT)`.
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS.cast_unsigned(),
            (&raw mut rect).cast::<c_void>(),
            u32::try_from(size_of::<RECT>()).unwrap_or(16),
        )
    };
    if hr == 0 {
        return Some(rect);
    }
    // SAFETY: `rect` is a valid `RECT` out-parameter.
    (unsafe { GetWindowRect(hwnd, &raw mut rect) } != 0).then_some(rect)
}

fn has_ascii_prefix_icase_u16(class_name: &[u16], prefix: &[u8]) -> bool {
    class_name.len() >= prefix.len()
        && prefix
            .iter()
            .zip(class_name)
            .all(|(&expected, &code_unit)| {
                u8::try_from(code_unit).is_ok_and(|byte| byte.eq_ignore_ascii_case(&expected))
            })
}

fn is_third_party_shell_class_u16(class_name: &[u16]) -> bool {
    has_ascii_prefix_icase_u16(class_name, b"MyFinder")
        || has_ascii_prefix_icase_u16(class_name, b"MyDock")
}

/// Returns whether `hwnd`'s Win32 class name is in the blocked shell/IME set.
#[must_use]
pub fn fullscreen_is_blocked_class(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let mut buf = [0u16; 160];
    // SAFETY: `buf` is a 160-element `u16` stack buffer; `GetClassNameW` writes <= 160 code units.
    let len = unsafe { GetClassNameW(hwnd as HWND, buf.as_mut_ptr(), 160) };
    if len <= 0 {
        return false;
    }
    let count = usize::try_from(len).unwrap_or(0).min(buf.len());
    let slice = &buf[..count];
    is_blocked_window_class_u16(slice) || is_third_party_shell_class_u16(slice)
}

/// Returns the nearest `HMONITOR` handle for `hwnd` (or `0` when `hwnd == 0`).
#[must_use]
pub fn fullscreen_get_window_monitor(hwnd: isize) -> isize {
    if hwnd == 0 {
        return 0;
    }
    // SAFETY: `hwnd` is non-zero; `MonitorFromWindow` validates window handles internally.
    unsafe { MonitorFromWindow(hwnd as HWND, MONITOR_DEFAULTTONEAREST) as isize }
}

fn is_candidate_fullscreen_window(hwnd: HWND, notch_hwnd: HWND) -> Option<RECT> {
    if hwnd.is_null() || hwnd == notch_hwnd {
        return None;
    }
    // SAFETY: User32 visibility/iconic queries tolerate arbitrary HWND values safely.
    let visible = unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 };
    if !visible {
        return None;
    }
    let mut raw_rect = empty_rect();
    // SAFETY: `raw_rect` is a valid out-parameter.
    if unsafe { GetWindowRect(hwnd, &raw mut raw_rect) } == 0 {
        return None;
    }
    if (raw_rect.right - raw_rect.left) < FULLSCREEN_MIN_WIDTH
        || (raw_rect.bottom - raw_rect.top) < FULLSCREEN_MIN_HEIGHT
    {
        return None;
    }
    if is_window_cloaked(hwnd) {
        return None;
    }
    let bounds = try_get_window_bounds(hwnd)?;
    if (bounds.right - bounds.left) < FULLSCREEN_MIN_WIDTH
        || (bounds.bottom - bounds.top) < FULLSCREEN_MIN_HEIGHT
        || fullscreen_is_blocked_class(hwnd as isize)
    {
        return None;
    }
    Some(bounds)
}

fn try_get_target_monitor_info(hwnd: HWND, notch_monitor: HMONITOR) -> Option<MONITORINFO> {
    // SAFETY: `MonitorFromWindow` safely resolves nearest monitor for any HWND.
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if monitor.is_null() || (!notch_monitor.is_null() && monitor != notch_monitor) {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or(40),
        rcMonitor: empty_rect(),
        rcWork: empty_rect(),
        dwFlags: 0,
    };
    // SAFETY: `info.cbSize` is initialized and `GetMonitorInfoW` writes to stack `MONITORINFO`.
    (unsafe { GetMonitorInfoW(monitor, &raw mut info) } != 0).then_some(info)
}

/// Classifies `hwnd` as `None`, `Exclusive`, or `Windowed` fullscreen relative to `notch_monitor`.
#[must_use]
pub fn fullscreen_detect_type(
    hwnd: isize,
    notch_hwnd: isize,
    notch_monitor: isize,
) -> FullscreenType {
    let hwnd_raw = hwnd as HWND;
    let Some(bounds) = is_candidate_fullscreen_window(hwnd_raw, notch_hwnd as HWND) else {
        return FullscreenType::None;
    };
    let Some(mon) = try_get_target_monitor_info(hwnd_raw, notch_monitor as HMONITOR) else {
        return FullscreenType::None;
    };
    let mut placement = WINDOWPLACEMENT {
        length: u32::try_from(size_of::<WINDOWPLACEMENT>()).unwrap_or(44),
        flags: 0,
        showCmd: 0,
        ptMinPosition: POINT { x: 0, y: 0 },
        ptMaxPosition: POINT { x: 0, y: 0 },
        rcNormalPosition: empty_rect(),
    };
    // SAFETY: `placement.length` is set to `sizeof(WINDOWPLACEMENT)`.
    let is_maximized = unsafe { GetWindowPlacement(hwnd_raw, &raw mut placement) } != 0
        && placement.showCmd == SW_SHOWMAXIMIZED.cast_unsigned();
    // SAFETY: `GetWindowLongW` safely reads window style bits for `hwnd_raw`.
    let style = unsafe { GetWindowLongW(hwnd_raw, GWL_STYLE) }.cast_unsigned();
    let style_flags = WindowStyleFlags {
        has_caption: (style & WS_CAPTION) == WS_CAPTION,
        has_resize_frame: (style & WS_THICKFRAME) != 0,
        is_maximized,
    };
    classify_fullscreen_rect(
        to_screen_rect(bounds),
        to_screen_rect(mon.rcMonitor),
        to_screen_rect(mon.rcWork),
        style_flags,
    )
}

const fn to_screen_rect(r: RECT) -> ScreenRect {
    ScreenRect {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

fn find_fullscreen_behind(
    start_hwnd: HWND,
    notch_monitor: HMONITOR,
    notch_hwnd: HWND,
) -> FullscreenType {
    let mut my_pid = 0u32;
    // SAFETY: `my_pid` is a valid stack `u32` out-parameter.
    unsafe {
        GetWindowThreadProcessId(notch_hwnd, &raw mut my_pid);
    }
    // SAFETY: `GetWindow(GW_HWNDNEXT)` safely walks sibling Z-order.
    let mut next = unsafe { GetWindow(start_hwnd, GW_HWNDNEXT) };
    for _ in 0..FULLSCREEN_MAX_WALK {
        if next.is_null() {
            break;
        }
        // SAFETY: `IsWindowVisible`/`IsIconic`/`GetWindowThreadProcessId` tolerate sibling HWNDs.
        let candidate = unsafe { IsWindowVisible(next) != 0 && IsIconic(next) == 0 };
        if candidate {
            let mut next_pid = 0u32;
            // SAFETY: `next_pid` is a valid stack `u32`.
            unsafe {
                GetWindowThreadProcessId(next, &raw mut next_pid);
            }
            if next_pid != my_pid {
                let kind = fullscreen_detect_type(
                    next as isize,
                    notch_hwnd as isize,
                    notch_monitor as isize,
                );
                if !matches!(kind, FullscreenType::None) {
                    return kind;
                }
            }
        }
        // SAFETY: `GetWindow(GW_HWNDNEXT)` advances to the next sibling HWND.
        next = unsafe { GetWindow(next, GW_HWNDNEXT) };
    }
    FullscreenType::None
}

/// Classifies effective fullscreen status for `hwnd` (walking behind self-owned HWNDs).
#[must_use]
pub fn fullscreen_classify_for_hwnd(
    hwnd: isize,
    notch_hwnd: isize,
    notch_monitor: isize,
) -> FullscreenType {
    let hwnd_raw = hwnd as HWND;
    let notch_raw = notch_hwnd as HWND;
    let monitor_raw = notch_monitor as HMONITOR;
    if hwnd_raw == notch_raw {
        return find_fullscreen_behind(notch_raw, monitor_raw, notch_raw);
    }
    if !hwnd_raw.is_null() {
        let mut fg_pid = 0u32;
        let mut my_pid = 0u32;
        // SAFETY: Both PID pointers point to valid stack `u32` locals.
        unsafe {
            GetWindowThreadProcessId(hwnd_raw, &raw mut fg_pid);
            GetWindowThreadProcessId(notch_raw, &raw mut my_pid);
        }
        if fg_pid == my_pid {
            return find_fullscreen_behind(hwnd_raw, monitor_raw, notch_raw);
        }
    }
    fullscreen_detect_type(hwnd, notch_hwnd, notch_monitor)
}

/// Evaluates whether the notch should hide when `hwnd` (or a window behind self) is fullscreen.
#[must_use]
pub fn fullscreen_should_hide(
    hwnd: isize,
    notch_hwnd: isize,
    policy: FullscreenHidePolicy,
) -> bool {
    let notch_monitor = fullscreen_get_window_monitor(notch_hwnd);
    let kind = fullscreen_classify_for_hwnd(hwnd, notch_hwnd, notch_monitor);
    should_hide_for_fullscreen_type(kind, policy)
}

// Excludes tool and click-through shell overlays such as `MyFinderApp`
// (`WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`) and `MyFinderAppDesktopBg`
// (`WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT`).
const fn is_excluded_obscuring_ex_style(ex_style: u32) -> bool {
    ((ex_style & WS_EX_TOOLWINDOW) != 0 && (ex_style & WS_EX_APPWINDOW) == 0)
        || (ex_style & WS_EX_TRANSPARENT) != 0
}

fn is_candidate_obscuring_window(hwnd: HWND, ctx: &DesktopProbeCtx) -> bool {
    if hwnd == ctx.notch_hwnd {
        return false;
    }
    let mut pid = 0u32;
    // SAFETY: `pid` is a valid stack `u32`.
    unsafe {
        GetWindowThreadProcessId(hwnd, &raw mut pid);
    }
    if pid == ctx.my_pid {
        return false;
    }
    // Cheap user32 checks before cross-process DWM IPC (`DWMWA_CLOAKED`, `DWMWA_EXTENDED_FRAME_BOUNDS`).
    // SAFETY: User32 visibility and style queries are valid on enumerated top-level HWNDs.
    let visible = unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 };
    if !visible {
        return false;
    }
    // SAFETY: `GetWindowLongW(GWL_EXSTYLE)` is a cheap user32 read.
    let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) }.cast_unsigned();
    if is_excluded_obscuring_ex_style(ex_style) {
        return false;
    }
    let mut raw_rect = empty_rect();
    // SAFETY: `raw_rect` is a valid stack `RECT`.
    unsafe {
        GetWindowRect(hwnd, &raw mut raw_rect) != 0 && rects_intersect(raw_rect, ctx.notch_rect)
    }
}

unsafe extern "system" fn enum_obscuring_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        enum_obscuring_windows_proc_inner(hwnd, lparam)
    }))
    .unwrap_or(0)
}

fn enum_obscuring_windows_proc_inner(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if lparam == 0 {
        return 0;
    }
    // SAFETY: `lparam` points to stack-pinned `DesktopProbeCtx` for the duration of `EnumWindows`.
    let ctx = unsafe { &mut *(lparam as *mut DesktopProbeCtx) };
    if !is_candidate_obscuring_window(hwnd, ctx)
        || is_window_cloaked(hwnd)
        || fullscreen_is_blocked_class(hwnd as isize)
    {
        return 1;
    }
    if let Some(win_rect) = try_get_window_bounds(hwnd)
        && rects_intersect(win_rect, ctx.notch_rect)
    {
        ctx.obscured = true;
        return 0;
    }
    1
}

/// Probes whether any external non-shell top-level window intersects `self_hwnd`'s bounds.
#[must_use]
pub fn desktop_edge_probe_notch_obscured(self_hwnd: isize) -> bool {
    if self_hwnd == 0 {
        return false;
    }
    let notch_hwnd = self_hwnd as HWND;
    let mut notch_rect = empty_rect();
    // SAFETY: `notch_rect` is a valid stack `RECT`.
    if unsafe { GetWindowRect(notch_hwnd, &raw mut notch_rect) } == 0
        || notch_rect.right <= notch_rect.left
        || notch_rect.bottom <= notch_rect.top
    {
        return false;
    }
    desktop_edge_probe_notch_rect_obscured(self_hwnd, notch_rect)
}

/// Probes the visible notch rectangle rather than the transparent host window padding.
#[must_use]
pub fn desktop_edge_probe_notch_rect_obscured(self_hwnd: isize, notch_rect: RECT) -> bool {
    let notch_hwnd = self_hwnd as HWND;
    // SAFETY: IsWindow accepts arbitrary HWND values without dereferencing them.
    if unsafe { IsWindow(notch_hwnd) } == 0
        || notch_rect.right <= notch_rect.left
        || notch_rect.bottom <= notch_rect.top
    {
        return false;
    }
    let mut my_pid = 0u32;
    // SAFETY: `my_pid` is a valid stack `u32`.
    unsafe {
        GetWindowThreadProcessId(notch_hwnd, &raw mut my_pid);
    }
    let mut ctx = DesktopProbeCtx {
        notch_hwnd,
        my_pid,
        notch_rect,
        obscured: false,
    };
    // SAFETY: `ctx` outlives synchronous `EnumWindows` callback execution on the calling thread.
    unsafe {
        EnumWindows(Some(enum_obscuring_windows_proc), (&raw mut ctx) as LPARAM);
    }
    ctx.obscured
}

/// Returns DPI scale factor (`dpi_x / 96.0`, fallback `1.0`) for the monitor nearest `(center_x, center_y)`.
#[must_use]
pub fn monitor_get_scale(center_x: i32, center_y: i32) -> f64 {
    let pt = POINT {
        x: center_x,
        y: center_y,
    };
    // SAFETY: `MonitorFromPoint` has no pointer preconditions.
    let monitor = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    if monitor.is_null() {
        return 1.0;
    }
    let (mut dpi_x, mut dpi_y) = (0u32, 0u32);
    // SAFETY: `dpi_x`/`dpi_y` are valid `u32` stack out-parameters.
    let hr =
        unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi_x, &raw mut dpi_y) };
    if hr == 0 && dpi_x > 0 {
        f64::from(dpi_x) / 96.0
    } else {
        1.0
    }
}

/// Resolves the Win32 monitor interface device ID for a UTF-16 `device_name`, falling back to `device_name`.
#[must_use]
pub fn monitor_get_device_id_u16(device_name: &[u16]) -> Vec<u16> {
    if device_name.is_empty() || device_name.contains(&0) {
        return device_name.to_vec();
    }
    let mut wide = Vec::with_capacity(device_name.len() + 1);
    wide.extend_from_slice(device_name);
    wide.push(0);
    let mut dd = DISPLAY_DEVICEW {
        cb: u32::try_from(size_of::<DISPLAY_DEVICEW>()).unwrap_or(840),
        DeviceName: [0; 32],
        DeviceString: [0; 128],
        StateFlags: 0,
        DeviceID: [0; 128],
        DeviceKey: [0; 128],
    };
    // SAFETY: `wide` is NUL-terminated and `dd.cb` is initialized to `sizeof(DISPLAY_DEVICEW)`.
    let ok = unsafe {
        EnumDisplayDevicesW(wide.as_ptr(), 0, &raw mut dd, EDD_GET_DEVICE_INTERFACE_NAME)
    };
    if ok != 0 && dd.DeviceID[0] != 0 {
        let len = dd
            .DeviceID
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(dd.DeviceID.len());
        return dd.DeviceID[..len].to_vec();
    }
    device_name.to_vec()
}

/// Resolves the Win32 monitor interface device ID as UTF-8, falling back to `device_name`.
#[must_use]
pub fn monitor_get_device_id_utf8(device_name: &str) -> String {
    if device_name.is_empty() {
        return String::new();
    }
    let u16_in: Vec<u16> = device_name.encode_utf16().collect();
    let u16_out = monitor_get_device_id_u16(&u16_in);
    String::from_utf16_lossy(&u16_out)
}

unsafe extern "system" fn find_desktop_host_proc(top_level: HWND, param: LPARAM) -> BOOL {
    const SHELL_VIEW: [u16; 17] = [
        b'S' as u16,
        b'H' as u16,
        b'E' as u16,
        b'L' as u16,
        b'L' as u16,
        b'D' as u16,
        b'L' as u16,
        b'L' as u16,
        b'_' as u16,
        b'D' as u16,
        b'e' as u16,
        b'f' as u16,
        b'V' as u16,
        b'i' as u16,
        b'e' as u16,
        b'w' as u16,
        0,
    ];
    // SAFETY: `SHELL_VIEW` is static NUL-terminated UTF-16; `param` points to `*mut HWND`.
    let child = unsafe { FindWindowExW(top_level, null_mut(), SHELL_VIEW.as_ptr(), null()) };
    if child.is_null() {
        return 1;
    }
    // SAFETY: `param` points to valid `HWND` storage on caller's stack during `EnumWindows`.
    unsafe {
        *(param as *mut HWND) = top_level;
    }
    0
}

fn host_has_shell_view(host: HWND) -> bool {
    const SHELL_VIEW: [u16; 17] = [
        b'S' as u16,
        b'H' as u16,
        b'E' as u16,
        b'L' as u16,
        b'L' as u16,
        b'D' as u16,
        b'L' as u16,
        b'L' as u16,
        b'_' as u16,
        b'D' as u16,
        b'e' as u16,
        b'f' as u16,
        b'V' as u16,
        b'i' as u16,
        b'e' as u16,
        b'w' as u16,
        0,
    ];
    if host.is_null() {
        return false;
    }
    // SAFETY: `IsWindow` and `FindWindowExW` safely probe window validity.
    unsafe {
        IsWindow(host) != 0
            && !FindWindowExW(host, null_mut(), SHELL_VIEW.as_ptr(), null()).is_null()
    }
}

fn get_cached_desktop_host() -> HWND {
    let cached = DESKTOP_HOST_CACHE.load(Ordering::Acquire) as HWND;
    if host_has_shell_view(cached) {
        return cached;
    }
    let mut discovered: HWND = null_mut();
    // SAFETY: `discovered` outlives synchronous `EnumWindows`.
    unsafe {
        EnumWindows(
            Some(find_desktop_host_proc),
            (&raw mut discovered) as LPARAM,
        );
    }
    DESKTOP_HOST_CACHE.store(discovered as isize, Ordering::Release);
    discovered
}

/// Invalidates the cached Explorer `SHELLDLL_DefView` host HWND.
pub fn invalidate_desktop_host_cache() {
    DESKTOP_HOST_CACHE.store(0, Ordering::Release);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShellBarProbe {
    NoOverlap,
    Unobscured,
    Obscured,
}

fn intersect_rect(first: RECT, second: RECT) -> RECT {
    RECT {
        left: first.left.max(second.left),
        top: first.top.max(second.top),
        right: first.right.min(second.right),
        bottom: first.bottom.min(second.bottom),
    }
}

const fn has_non_empty_rect(r: RECT) -> bool {
    r.right > r.left && r.bottom > r.top
}

fn resolve_notch_probe_rect(window: HWND, notch_rect: RECT) -> Option<(RECT, bool)> {
    // SAFETY: `IsWindow` safely validates arbitrary HWND values.
    if unsafe { IsWindow(window) } == 0 {
        return None;
    }
    if has_non_empty_rect(notch_rect) {
        return Some((notch_rect, true));
    }
    let mut host_rect = empty_rect();
    // SAFETY: `host_rect` is a valid stack out-parameter for validated `window`.
    (unsafe { GetWindowRect(window, &raw mut host_rect) != 0 } && has_non_empty_rect(host_rect))
        .then_some((host_rect, false))
}

fn shell_bar_obscure_probe_rect(notch_rect: RECT, bar_rect: RECT, exact_notch_rect: bool) -> RECT {
    if exact_notch_rect {
        notch_rect
    } else {
        intersect_rect(notch_rect, bar_rect)
    }
}

fn probe_shell_bar_class(
    window: HWND,
    (notch_rect, exact_notch_rect): (RECT, bool),
    class: *const u16,
) -> ShellBarProbe {
    let mut status = ShellBarProbe::NoOverlap;
    // SAFETY: `class` is a static NUL-terminated UTF-16 string.
    let mut taskbar = unsafe { FindWindowExW(null_mut(), null_mut(), class, null()) };
    while !taskbar.is_null() {
        let mut bar_rect = empty_rect();
        // SAFETY: User32 validates enumerated HWNDs; `bar_rect` is a valid out-parameter.
        let visible = unsafe {
            IsWindowVisible(taskbar) != 0
                && IsIconic(taskbar) == 0
                && GetWindowRect(taskbar, &raw mut bar_rect) != 0
        };
        if visible && rects_intersect(notch_rect, bar_rect) && !is_window_cloaked(taskbar) {
            status = ShellBarProbe::Unobscured;
            // Exact visible notch bounds probe the whole notch (including below thin top
            // bars like `MyFinderApp`); padded host HWND rects clip to the shell bar strip.
            let probe_rect = shell_bar_obscure_probe_rect(notch_rect, bar_rect, exact_notch_rect);
            if desktop_edge_probe_notch_rect_obscured(window as isize, probe_rect) {
                return ShellBarProbe::Obscured;
            }
        }
        // SAFETY: `taskbar` is the previous sibling and `class` remains valid.
        taskbar = unsafe { FindWindowExW(null_mut(), taskbar, class, null()) };
    }
    status
}

fn should_keep_above_taskbar(window: HWND, notch_rect: RECT) -> bool {
    let Some(probe_spec) = resolve_notch_probe_rect(window, notch_rect) else {
        return false;
    };

    let mut overlaps_taskbar = false;
    for class in [
        windows_sys::w!("Shell_TrayWnd"),
        windows_sys::w!("Shell_SecondaryTrayWnd"),
        windows_sys::w!("MyFinderApp"),
    ] {
        match probe_shell_bar_class(window, probe_spec, class) {
            ShellBarProbe::Obscured => return false,
            ShellBarProbe::Unobscured => overlaps_taskbar = true,
            ShellBarProbe::NoOverlap => {}
        }
    }
    overlaps_taskbar
}

fn non_topmost_desktop_anchor(anchor: HWND) -> i64 {
    if anchor.is_null()
        // SAFETY: User32 validates the HWND before reading its extended style.
        || unsafe { GetWindowLongW(anchor, GWL_EXSTYLE) }.cast_unsigned() & WS_EX_TOPMOST != 0
    {
        HWND_NOTOPMOST_RAW as i64
    } else {
        anchor as isize as i64
    }
}

/// Places the notch above desktop surfaces using explicit visible notch bounds when non-empty.
#[must_use]
pub fn get_desktop_layer_insert_after_rect(window: i64, notch_rect: RECT) -> i64 {
    let target = isize::try_from(window).unwrap_or(0) as HWND;
    if should_keep_above_taskbar(target, notch_rect) {
        return HWND_TOPMOST_RAW as i64;
    }
    let host = get_cached_desktop_host();
    if host.is_null() {
        return HWND_NOTOPMOST_RAW as i64;
    }
    // SAFETY: `GetWindow(GW_HWNDPREV)` safely inspects Z-order sibling above `host`.
    let anchor = unsafe { GetWindow(host, GW_HWNDPREV) };
    if anchor != target {
        return non_topmost_desktop_anchor(anchor);
    }
    // SAFETY: Already directly above desktop; anchor to the window immediately above `target`.
    let prev = unsafe { GetWindow(target, GW_HWNDPREV) };
    non_topmost_desktop_anchor(prev)
}

/// Places the notch above desktop surfaces, yielding only to overlapping application windows.
#[must_use]
pub fn get_desktop_layer_insert_after(window: i64) -> i64 {
    get_desktop_layer_insert_after_rect(window, empty_rect())
}

/// Checks placement above the desktop or an unobscured taskbar using explicit visible notch bounds.
#[must_use]
pub fn is_window_directly_above_desktop_rect(window: i64, notch_rect: RECT) -> (bool, i64) {
    let target = isize::try_from(window).unwrap_or(0) as HWND;
    // SAFETY: User32 tolerates invalid HWNDs in style and sibling queries.
    let is_topmost =
        unsafe { GetWindowLongW(target, GWL_EXSTYLE) }.cast_unsigned() & WS_EX_TOPMOST != 0;
    if should_keep_above_taskbar(target, notch_rect) {
        // SAFETY: `GetWindow` reads the sibling above the validated notch HWND.
        let is_above = is_topmost && unsafe { GetWindow(target, GW_HWNDPREV) }.is_null();
        return (is_above, HWND_TOPMOST_RAW as i64);
    }
    let host = get_cached_desktop_host();
    if host.is_null() {
        return (false, HWND_NOTOPMOST_RAW as i64);
    }
    // SAFETY: `GetWindow(GW_HWNDPREV)` inspects sibling above `host`.
    let anchor = unsafe { GetWindow(host, GW_HWNDPREV) };
    if anchor == target {
        if !is_topmost {
            return (true, window);
        }
        // SAFETY: `target` is a sibling of the validated desktop host.
        let prev = unsafe { GetWindow(target, GW_HWNDPREV) };
        return (false, non_topmost_desktop_anchor(prev));
    }
    (false, non_topmost_desktop_anchor(anchor))
}

/// Checks placement above the desktop or an unobscured taskbar occupying the notch strip.
#[must_use]
pub fn is_window_directly_above_desktop(window: i64) -> (bool, i64) {
    is_window_directly_above_desktop_rect(window, empty_rect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn mydockfinder_ex_styles_and_classes_never_obscure_notch() {
        let myfinder_ex_style = 0x0820_0088_u32;
        assert!(is_excluded_obscuring_ex_style(myfinder_ex_style));
        assert!(is_excluded_obscuring_ex_style(
            WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT
        ));
        assert!(is_excluded_obscuring_ex_style(WS_EX_TRANSPARENT));
        assert!(!is_excluded_obscuring_ex_style(0));
        assert!(!is_excluded_obscuring_ex_style(
            WS_EX_TOOLWINDOW | WS_EX_APPWINDOW
        ));

        assert!(is_third_party_shell_class_u16(&utf16("MyFinderApp")));
        assert!(is_third_party_shell_class_u16(&utf16(
            "MyFinderAppDesktopBg"
        )));
        assert!(is_third_party_shell_class_u16(&utf16("myfinder_topbar")));
        assert!(is_third_party_shell_class_u16(&utf16(
            "MyDockFinderCaptureHwnd"
        )));
        assert!(!is_third_party_shell_class_u16(&utf16(
            "Chrome_WidgetWin_1"
        )));
        assert!(!is_third_party_shell_class_u16(&utf16("MyFind")));
    }

    #[test]
    fn shell_bar_strip_intersection_clips_to_overlap() {
        let notch = RECT {
            left: 800,
            top: 0,
            right: 1248,
            bottom: 120,
        };
        let bar = RECT {
            left: 0,
            top: 0,
            right: 2048,
            bottom: 24,
        };
        let strip = intersect_rect(notch, bar);
        assert_eq!(
            (strip.left, strip.top, strip.right, strip.bottom),
            (800, 0, 1248, 24)
        );
    }

    const fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    const fn rect_bounds(r: RECT) -> (i32, i32, i32, i32) {
        (r.left, r.top, r.right, r.bottom)
    }

    #[test]
    fn exact_notch_rect_detects_maximized_window_below_top_shell_bar() {
        let bar = rect(0, 0, 2560, 30);
        let maximized_app = rect(0, 30, 2560, 1440);
        let compact_notch = rect(1142, 0, 1418, 48);
        let island_notch = rect(1142, 10, 1418, 58);

        let compact_probe = shell_bar_obscure_probe_rect(compact_notch, bar, true);
        assert_eq!(rect_bounds(compact_probe), (1142, 0, 1418, 48));
        assert!(rects_intersect(maximized_app, compact_probe));

        let island_probe = shell_bar_obscure_probe_rect(island_notch, bar, true);
        assert_eq!(rect_bounds(island_probe), (1142, 10, 1418, 58));
        assert!(rects_intersect(maximized_app, island_probe));

        let legacy_probe = shell_bar_obscure_probe_rect(compact_notch, bar, false);
        assert_eq!(rect_bounds(legacy_probe), (1142, 0, 1418, 30));
        assert!(!rects_intersect(maximized_app, legacy_probe));
    }
}
