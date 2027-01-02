#[test]
fn wheel_delta_decodes_the_signed_high_word_only() {
    assert_eq!(wheel_delta(0xff88_0004), -120);
    assert_eq!(wheel_delta(0x0078_0008), 120);
    assert_eq!(wheel_delta(0xffff), 0);
}

#[test]
fn enable_monitor_dpi_succeeds_when_already_locked() -> io::Result<()> {
    enable_monitor_dpi()?;
    enable_monitor_dpi()?;
    Ok(())
}

pub(crate) fn wheel_delta(wparam: usize) -> i16 {
    let [_, _, low, high, ..] = wparam.to_le_bytes();
    i16::from_le_bytes([low, high])
}

pub(crate) fn coalesce_wheel_delta(hwnd: HWND, msg: &MSG) -> i32 {
    let mut total = i32::from(wheel_delta(msg.wParam));
    if hwnd.is_null() {
        return total;
    }
    let modifiers = msg.wParam & 0xffff;
    let mut next = MSG::default();
    for _ in 0..32 {
        // SAFETY: Inspect the next wheel event for this UI-owned HWND before removing it.
        if unsafe { PeekMessageW(&raw mut next, hwnd, msg.message, msg.message, PM_NOREMOVE) } == 0
            || next.message != msg.message
            || next.lParam != msg.lParam
            || (next.wParam & 0xffff) != modifiers
        {
            break;
        }
        // SAFETY: Removes the exact matching wheel message inspected directly above.
        if unsafe { PeekMessageW(&raw mut next, hwnd, msg.message, msg.message, PM_REMOVE) } == 0 {
            break;
        }
        total = total.saturating_add(i32::from(wheel_delta(next.wParam)));
    }
    total
}

#[path = "bootstrap_win32.rs"]
mod bootstrap_win32;
#[path = "crash_reporter.rs"]
mod crash_reporter;
pub use bootstrap_win32::{
    already_running, run_cleanup_worker, run_integrity_alert, run_setup, run_uninstall,
};
pub use crash_reporter::install_crash_reporter;
#[path = "bluetooth_win32.rs"]
mod bluetooth_win32;
#[path = "dib_pixels.rs"]
mod dib_pixels;
#[path = "startup_win32.rs"]
mod startup_win32;
use startup_win32::DeferredStartup;
pub use startup_win32::run;
#[path = "surface_win32.rs"]
mod surface_win32;
use surface_win32::{Surface, TextScale};
#[path = "desktop_layer.rs"]
mod desktop_layer;
#[path = "dialogs_win32.rs"]
mod dialogs_win32;
#[path = "display_win32.rs"]
mod display_win32;
#[path = "focus_win32.rs"]
mod focus_win32;
use focus_win32::FocusItem;
#[path = "backend_refresh.rs"]
mod backend_refresh;
#[path = "cleanup_worker.rs"]
mod cleanup_worker;
#[path = "glass_win32.rs"]
mod glass_win32;
#[path = "mixer_win32.rs"]
mod mixer_win32;
#[path = "window_workers.rs"]
mod window_workers;
use window_workers::{UsageRefresh, Workers};
#[path = "frame_clock.rs"]
mod frame_clock;
#[path = "frame_pipeline.rs"]
mod frame_pipeline;
#[path = "gestures.rs"]
mod gestures;
#[path = "inspector.rs"]
mod inspector;
#[path = "network_win32.rs"]
mod network_win32;
#[path = "notch_handoff.rs"]
mod notch_handoff;
#[path = "notes_win32.rs"]
mod notes_win32;
#[path = "notification_logo.rs"]
mod notification_logo;
#[path = "notification_win32.rs"]
mod notification_win32;
#[path = "placement.rs"]
mod placement;
#[path = "power_win32.rs"]
mod power_win32;
#[path = "scheduler.rs"]
mod scheduler;
#[path = "session_unlock.rs"]
mod session_unlock;
#[path = "session_win32.rs"]
mod session_win32;
#[path = "settings_win32.rs"]
mod settings_win32;
#[path = "spotlight.rs"]
mod spotlight;
use notch_handoff::NotchOwner;
pub(crate) use spotlight::{Glide, Scalar, draw_solid_trash};
#[path = "system_tray_win32.rs"]
mod system_tray_win32;
#[path = "timer_win32.rs"]
mod timer_win32;
#[path = "tooltip_win32.rs"]
mod tooltip_win32;
use tooltip_win32::Tooltip;
#[path = "clipboard_win32.rs"]
mod clipboard_win32;
#[path = "keyboard_win32.rs"]
mod keyboard_win32;
#[path = "translation_window.rs"]
mod translation_window;
#[path = "tray_win32.rs"]
mod tray_win32;
pub(crate) use clipboard_win32::{read_history_clip, read_snapshot};
#[path = "update_win32.rs"]
mod update_win32;
#[path = "visibility.rs"]
mod visibility;
#[path = "volume_win32.rs"]
mod volume_win32;
use vnotch_core::settings::NotchSettings;
pub(crate) use volume_win32::VolumeCapture;
use volume_win32::volume_key_action;
#[cfg(test)]
use volume_win32::{VolumeKeyAction, ends_volume_drag};

use std::cell::Cell;
use std::io;
use std::ptr::{self, null_mut};
use std::time::{Duration, Instant};

use vnotch_core::platform::round_to_i32_ties_even;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SYSTEMTIME, WPARAM};
use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWL_EXSTYLE,
    GetCursorPos, GetSystemMetrics, GetWindowLongPtrW, HTTRANSPARENT, IDC_ARROW, IDC_HAND,
    IDC_IBEAM, IDC_SIZEWE, IDC_WAIT, LoadCursorW, MSG, PM_NOREMOVE, PM_REMOVE, PeekMessageW,
    PostMessageW, PostQuitMessage, RegisterClassW, SM_CXSCREEN, SPI_SETWORKAREA, SW_HIDE,
    SWP_NOMOVE, SetCursor, SetForegroundWindow, SetWindowLongPtrW, ShowWindow, TranslateMessage,
    WINDOWPOS, WM_APP, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DESTROYCLIPBOARD,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_IME_CHAR, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION,
    WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDBLCLK,
    WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_MOVE, WM_NCHITTEST, WM_RBUTTONDBLCLK,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SETTINGCHANGE, WM_TIMER, WM_WINDOWPOSCHANGING,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_sys::core::w;

#[cfg(any(test, feature = "frame-compare"))]
use super::compare::PresentTrace;
use super::greeting::Startup;
use super::motion::{Frame, MainView};
use super::render::Renderer;
use super::timer::Control;
use super::{Layout, Result};
#[path = "chrome_win32.rs"]
mod chrome_win32;
#[path = "event_win32.rs"]
mod event_win32;
#[path = "message_loop.rs"]
mod message_loop;
#[path = "pointer_win32.rs"]
mod pointer_win32;
#[path = "window_router.rs"]
mod window_router;
use vnotch_core::platform::NotchView;
use vnotch_rust::events::WM_VNOTCH_WAKE;
use vnotch_rust::sys::m10::TransportAction;

const WM_MOUSELEAVE: u32 = 0x02A3;
const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
const OUTSIDE_CLICK: u32 = WM_APP + 6;
const GLASS_FRAME: u32 = WM_APP + 14;
pub(crate) const CANVAS_FRAME: u32 = WM_APP + 27;
const QUOTA_PREVIEW: u32 = WM_APP + 15;
const RESUME: u32 = WM_APP + 17;
const SESSION_CHANGE: u32 = WM_APP + 18;
const DEFERRED_STARTUP: u32 = WM_APP + 24;
const TEXT_SCALE_CHANGED: u32 = WM_APP + 26;
const POWER_CHANGED: u32 = WM_APP + 7;
const CLIPBOARD_CHANGED: u32 = WM_APP + 8;
const CLIPBOARD_RELEASE: u32 = WM_APP + 5;
const RESTORE_ANCHOR: u32 = WM_APP + 4;
const REPOSITION: u32 = WM_APP + 1;
const TIMER: usize = 1;
const RELEASE: u32 = WM_APP + 2;
const BLUR: u32 = WM_APP + 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CursorKind {
    Arrow,
    Hand,
    SizeWe,
    Wait,
    IBeam,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageButton {
    Camera,
    Notes(crate::notes::Hit),
    Usage(usize, crate::usage_view::Action),
    Settings,
}

impl PageButton {
    fn at(
        view: &MainView,
        renderer: &Renderer,
        frame: &Frame,
        point: (f64, f64),
    ) -> Option<PageButton> {
        if view.running() {
            return None;
        }
        if crate::control_center::Controls::status_hit(&view.settings, frame, point, 4) {
            return Some(Self::Settings);
        }
        match frame.page {
            NotchView::Camera if camera_hit(point) => Some(Self::Camera),
            NotchView::Notes => renderer.notes_page()?.hit(point).map(Self::Notes),
            NotchView::AiUsage => renderer
                .usage_hit_index(point)
                .map(|(slot, action)| Self::Usage(slot, action)),
            _ => None,
        }
    }
}

fn camera_hit((x, y): (f64, f64)) -> bool {
    (16.0..504.0).contains(&x) && (36.0..312.0).contains(&y)
}

fn calendar_wheel_hit((x, y): (f64, f64), island: bool) -> bool {
    let top = if island { 8.0 } else { 0.0 };
    (78.0..223.0).contains(&x) && (33.0 + top..143.0 + top).contains(&y)
}

#[derive(Clone, Copy)]
enum WheelScrollOwner {
    None,
    Mixer,
    TraySearch,
    TrayContent,
}

fn allow_wheel_page_flip(
    view: &MainView,
    point: (f64, f64),
    owner: WheelScrollOwner,
    (delta, now): (i16, f64),
) -> bool {
    let top = if view.island { 8.0 } else { 0.0 };
    let y = point.1 - top;
    match owner {
        WheelScrollOwner::None => true,
        WheelScrollOwner::Mixer => {
            !view.mixer.dragging()
                && (y < 44.0
                    || (view.mixer.menu.is_none() && !view.mixer.can_scroll_list(delta, now)))
        }
        WheelScrollOwner::TraySearch => matches!(
            view.tray.overlay,
            crate::tray::Overlay::None | crate::tray::Overlay::Menu(..)
        ),
        WheelScrollOwner::TrayContent => false,
    }
}

fn route_wheel_input(
    view: &mut MainView,
    (point, delta): ((f64, f64), i16),
    (now, reduced): (f64, bool),
    allow_page_flip: bool,
) -> (Option<bool>, bool) {
    if view.running() || view.navigation.pressed() || view.controls.pressed() {
        return (Some(false), false);
    }
    if view.target() == NotchView::Media
        && !view.playback.lyrics.active()
        && view.visible_widget() == "calendar"
        && calendar_wheel_hit(point, view.island)
    {
        let changed = view.calendar.scroll_at(i32::from(delta), now, reduced);
        return (Some(changed), false);
    }
    if allow_page_flip {
        let changed = view.wheel(delta, now);
        return (Some(changed), changed);
    }
    (None, false)
}

fn resolve_usage_keyboard_button(renderer: &Renderer, index: usize) -> Option<PageButton> {
    let &(_, action) = renderer.usage_buttons().get(index)?;
    let slot = renderer.usage_button_slot(index)?;
    Some(PageButton::Usage(slot, action))
}

const TIMER_BUTTONS: [(Control, crate::canvas::Rect, f64); 5] = [
    (Control::Reset, [33.0, 245.0, 40.0, 40.0], 20.0),
    (Control::Play, [81.0, 242.0, 46.0, 46.0], 23.0),
    (Control::Edit, [139.0, 242.0, 384.0, 46.0], 13.0),
    (Control::Step(1), [533.0, 242.0, 34.0, 23.0], 10.0),
    (Control::Step(-1), [533.0, 265.0, 34.0, 23.0], 10.0),
];

fn timer_button_count(running: bool) -> usize {
    if running { 3 } else { TIMER_BUTTONS.len() }
}

struct WindowInput {
    composing: Cell<bool>,
    cursor: Cell<CursorKind>,
    handoff_blocked: Cell<bool>,
}

impl WindowInput {
    fn dispatch(hwnd: HWND, clipboard: &mut tray_win32::Session, msg: &MSG) {
        if msg.message == CLIPBOARD_RELEASE {
            clipboard.release_clipboard(hwnd);
            return;
        }
        // SAFETY: The message was read from this thread's queue.
        unsafe {
            TranslateMessage(msg);
            DispatchMessageW(msg);
        }
    }

    fn focus_editor(hwnd: HWND, active: bool) -> Result<()> {
        // SAFETY: Timer and clipboard accept keyboard input. Restore the
        // no-activate flag when focus moves away, even on an invalid entry.
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let flag = isize::try_from(WS_EX_NOACTIVATE)?;
            if active {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style & !flag);
                SetForegroundWindow(hwnd);
                SetFocus(hwnd);
            } else {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | flag);
                if windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus() == hwnd {
                    SetFocus(null_mut());
                }
            }
        }
        Ok(())
    }

    fn track_window_leave(hwnd: HWND) -> Result<()> {
        let mut track = TRACKMOUSEEVENT {
            cbSize: u32::try_from(size_of::<TRACKMOUSEEVENT>())?,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        // SAFETY: The initialized tracking request and its window are live for this call.
        if unsafe { TrackMouseEvent(&raw mut track) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }

    fn sync_cursor(next: CursorKind, over: bool) {
        if WINDOW_INPUT.with(|input| input.cursor.replace(next)) != next && over {
            // SAFETY: `cursor_resource` returns a standard Win32 IDC_* constant for `LoadCursorW`.
            unsafe {
                SetCursor(LoadCursorW(null_mut(), cursor_resource(next)));
            }
        }
    }

    const fn new() -> Self {
        Self {
            composing: Cell::new(false),
            cursor: Cell::new(CursorKind::Arrow),
            handoff_blocked: Cell::new(false),
        }
    }

    fn reset(&self) {
        self.composing.set(false);
        self.cursor.set(CursorKind::Arrow);
        self.handoff_blocked.set(false);
    }
}

thread_local! {
    static QUOTA_MESSAGE: Cell<Option<u32>> = const { Cell::new(None) };
    static ANCHOR: Cell<Option<POINT>> = const { Cell::new(None) };
    static HIT_AREA: Cell<RECT> = Cell::new(RECT::default());
    static WINDOW_INPUT: WindowInput = const { WindowInput::new() };
}

#[cfg(test)]
#[path = "window_tests.rs"]
mod tests;

fn release_pointer(hwnd: HWND, clicked: bool) -> bool {
    // SAFETY: Only release capture owned by this window, ignoring old capture notifications.
    unsafe {
        if GetCapture() == hwnd {
            if !clicked {
                return false;
            }
            ReleaseCapture();
        }
    }
    true
}

fn media_local_point(frame: &Frame, view: &MainView, (x, y): (f64, f64)) -> (f64, f64) {
    let (sx, sy) = crate::motion::liquid_axes(1.0 + frame.media_scale_delta);
    let (pivot_x, pivot_y) = frame.media_pivot(frame.width, view.island);
    let dx = (frame.width - crate::render::media_content_width(frame, view)) * 0.5 + frame.media_x;
    let dy =
        frame.content_y + frame.media_y + if view.island { 3.5 } else { 0.0 } + frame.playback_y
            - 4.0;
    (
        (x - pivot_x) / sx + pivot_x - dx,
        (y - pivot_y) / sy + pivot_y - dy,
    )
}

fn align_popup(position: &mut WINDOWPOS, anchor: POINT) {
    if position.flags & SWP_NOMOVE == 0 {
        position.x = anchor.x;
        position.y = anchor.y;
    }
}

fn unpack(value: usize) -> POINT {
    let [a, b, c, d, ..] = value.to_le_bytes();
    POINT {
        x: i32::from(i16::from_le_bytes([a, b])),
        y: i32::from(i16::from_le_bytes([c, d])),
    }
}

fn moved_from_anchor(param: LPARAM, anchor: POINT) -> bool {
    let point = unpack(param.cast_unsigned());
    point.x != anchor.x || point.y != anchor.y
}

fn outside_at(param: LPARAM) -> bool {
    let point = unpack(param.cast_unsigned());
    visibility::outside(HIT_AREA.get(), point.x, point.y)
}

fn outside_shell() -> bool {
    let mut cursor = POINT::default();
    let area = HIT_AREA.get();
    // SAFETY: GetCursorPos synchronously writes to the local POINT.
    (unsafe { GetCursorPos(&raw mut cursor) != 0 }) && visibility::outside(area, cursor.x, cursor.y)
}

#[path = "cursor.rs"]
mod cursor;
#[cfg(test)]
use cursor::{
    CURSOR_FLAG_DRAG, CURSOR_FLAG_IBEAM, CURSOR_FLAG_QUOTA, expanded_cursor_hand, resolve_cursor,
};
#[path = "hover_timer.rs"]
mod hover_timer;
use hover_timer::HoverTimer;
#[path = "thumbnail_input.rs"]
mod thumbnail_input;
use thumbnail_input::{
    CompactThumbHover, THUMB_BLOCKED, THUMB_BUTTON_HELD, THUMB_GESTURE, THUMB_SUPPRESSED,
    ThumbnailAction,
};
#[cfg(test)]
use thumbnail_input::{compact_thumbnail_click_blocked, should_activate_track_text};

fn screen_cursor_to_notch(
    cursor: POINT,
    center: POINT,
    (width, scale, island): (f64, f64, bool),
) -> (f64, f64) {
    let top = if island { 8.0 } else { 0.0 };
    let left_px = f64::from(center.x) - width * 0.5 * scale;
    (
        (f64::from(cursor.x) - left_px) / scale,
        f64::from(cursor.y - center.y) / scale - top,
    )
}

fn deferred_event(msg: u32, w: WPARAM) -> Option<u32> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        PBT_APMPOWERSTATUSCHANGE, WM_POWERBROADCAST,
    };
    match msg {
        WM_POWERBROADCAST if w == PBT_APMPOWERSTATUSCHANGE as usize => Some(POWER_CHANGED),
        WM_POWERBROADCAST if matches!(w, PBT_APMRESUMESUSPEND | PBT_APMRESUMEAUTOMATIC) => {
            Some(RESUME)
        }
        WM_SETTINGCHANGE if w == SPI_SETWORKAREA as usize => Some(REPOSITION),
        WM_SETTINGCHANGE
        | windows_sys::Win32::UI::WindowsAndMessaging::WM_SYSCOLORCHANGE
        | windows_sys::Win32::UI::WindowsAndMessaging::WM_THEMECHANGED => Some(WM_SETTINGCHANGE),
        WM_DESTROYCLIPBOARD => Some(CLIPBOARD_RELEASE),
        windows_sys::Win32::UI::WindowsAndMessaging::WM_CLIPBOARDUPDATE => Some(CLIPBOARD_CHANGED),
        WM_CAPTURECHANGED => Some(RELEASE),
        WM_KILLFOCUS => Some(BLUR),
        _ => None,
    }
}

fn cursor_resource(kind: CursorKind) -> *const u16 {
    match kind {
        CursorKind::Arrow => IDC_ARROW,
        CursorKind::Hand => IDC_HAND,
        CursorKind::SizeWe => IDC_SIZEWE,
        CursorKind::Wait => IDC_WAIT,
        CursorKind::IBeam => IDC_IBEAM,
    }
}

unsafe fn defer_session_or_ime(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    use windows_sys::Win32::UI::WindowsAndMessaging::HTCLIENT;
    // SAFETY: Caller passes the HWND and message params from this window's WndProc.
    unsafe {
        if msg == WM_SETCURSOR && u32::try_from(l & 0xffff) == Ok(HTCLIENT) {
            SetCursor(LoadCursorW(
                null_mut(),
                cursor_resource(WINDOW_INPUT.with(|input| input.cursor.get())),
            ));
            return Some(1);
        }
        if msg == session_win32::WM_WTSSESSION_CHANGE {
            if matches!(
                w,
                session_win32::WTS_SESSION_LOCK | session_win32::WTS_SESSION_UNLOCK
            ) {
                PostMessageW(hwnd, SESSION_CHANGE, w, 0);
            }
            return Some(0);
        }
        match msg {
            WM_IME_STARTCOMPOSITION => WINDOW_INPUT.with(|input| input.composing.set(true)),
            WM_IME_ENDCOMPOSITION => WINDOW_INPUT.with(|input| input.composing.set(false)),
            WM_IME_CHAR => {
                PostMessageW(hwnd, WM_CHAR, w, l);
                return Some(0);
            }
            _ => {}
        }
        None
    }
}

fn defer_system_message(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: The window procedure passes its own HWND and message parameters.
    unsafe {
        if QUOTA_MESSAGE.get() == Some(msg) {
            if matches!(w, 20 | 50) && matches!(l, 0 | 1) {
                return PostMessageW(hwnd, QUOTA_PREVIEW, w, l) as isize;
            }
            return 0;
        }
        if system_tray_win32::defer(hwnd, msg, w, l) {
            return 0;
        }
        if let Some(result) = defer_session_or_ime(hwnd, msg, w, l) {
            return result;
        }
        if let Some(event) = deferred_event(msg, w) {
            if event == BLUR {
                WINDOW_INPUT.with(|input| input.composing.set(false));
            }
            PostMessageW(hwnd, event, 0, 0);
            if matches!(event, POWER_CHANGED | RESUME) {
                return 1;
            }
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

fn on_destroy(hwnd: HWND) {
    WINDOW_INPUT.with(WindowInput::reset);
    if QUOTA_MESSAGE.take().is_some() {
        vnotch_rust::sys::m05::ai_usage::unregister_ai_preview_hwnd(hwnd as isize);
    }
    // SAFETY: WM_DESTROY runs on the window's owning UI thread.
    unsafe { PostQuitMessage(0) };
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Windows invokes this on the HWND's UI thread. No Rust allocations
    // or references are shared with the message queue.
    unsafe {
        match msg {
            WM_CLOSE => {
                PostQuitMessage(0);
                return 0;
            }
            WM_DESTROY => {
                on_destroy(hwnd);
                return 0;
            }
            windows_sys::Win32::UI::WindowsAndMessaging::WM_TIMECHANGE | WM_MOVE
                if msg != WM_MOVE || ANCHOR.get().is_some_and(|p| moved_from_anchor(l, p)) =>
            {
                PostMessageW(hwnd, RESTORE_ANCHOR, 0, 0);
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                PostMessageW(hwnd, REPOSITION, usize::from(msg == WM_DPICHANGED), 0);
                return 0;
            }
            WM_NCHITTEST
                if WINDOW_INPUT.with(|input| input.handoff_blocked.get()) || outside_at(l) =>
            {
                return HTTRANSPARENT as isize;
            }
            WM_WINDOWPOSCHANGING => {
                if let Some(anchor) = ANCHOR.get()
                    && let Some(pos) = (l as *mut WINDOWPOS).as_mut()
                {
                    align_popup(pos, anchor);
                }
            }
            _ => return defer_system_message(hwnd, msg, w, l),
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

fn enable_monitor_dpi() -> io::Result<()> {
    // SAFETY: Called on the UI thread before creating the first top-level window.
    if unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) } == 0 {
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::PermissionDenied {
            return Err(err);
        }
    }
    Ok(())
}

fn create_window() -> io::Result<HWND> {
    enable_monitor_dpi()?;
    // SAFETY: Class strings are static and both the module and shared cursor
    // remain valid until this single-window process exits.
    let hwnd = unsafe {
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(procedure),
            hInstance: GetModuleHandleW(ptr::null()),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: w!("VNotchNativePreview"),
            ..Default::default()
        };
        if RegisterClassW(&raw const class) == 0 {
            return Err(io::Error::last_os_error());
        }
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.lpszClassName,
            w!("V-Notch"),
            WS_POPUP,
            GetSystemMetrics(SM_CXSCREEN) / 2,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            class.hInstance,
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(hwnd)
}

impl Surface {
    fn status_hit(&self, view: &mut MainView, msg: &MSG, (now, id): (f64, usize)) -> bool {
        let point = self.page_point(view, msg.lParam, now);
        let frame = view.frame(now);
        crate::control_center::Controls::status_hit(&view.settings, &frame, point, id)
    }

    fn page_point(&self, view: &mut MainView, param: LPARAM, now: f64) -> (f64, f64) {
        let width = view.frame(now).width;
        self.notch_point(param, width, view.island)
    }

    fn media_point(&self, view: &mut MainView, param: LPARAM, now: f64) -> (f64, f64) {
        let frame = view.frame(now);
        let pt = self.notch_point(param, frame.width, view.island);
        media_local_point(&frame, view, pt)
    }

    fn tray_hit(&self, point: (f64, f64)) -> crate::tray::Hit {
        self.renderer
            .tray
            .as_ref()
            .map_or(crate::tray::Hit::Background, |page| page.hit(point))
    }

    fn category_slots(&self) -> Vec<crate::tray::CategorySlotGeom> {
        self.renderer
            .tray
            .as_ref()
            .map_or_else(Vec::new, |page| page.category_slots.clone())
    }

    fn page_hover(
        &mut self,
        view: &mut MainView,
        (param, frame): (LPARAM, &Frame),
        (point, (now, reduced)): (Option<(f64, f64)>, (f64, bool)),
    ) -> bool {
        let target = view.target();
        let media_pt = (target == NotchView::Media && point.is_some())
            .then(|| self.media_point(view, param, now));
        let mut changed = view.playback.hover(media_pt, now, reduced);
        let widget_over = target == NotchView::Media
            && !view.playback.lyrics.active()
            && point.is_some_and(|pt| frame.right_column(pt));
        if let Some(widgets) = self.renderer.widgets_mut() {
            let mode = view.visible_widget();
            let over_w = widget_over && crate::widgets::widget_hover_allowed(mode);
            changed |= widgets.hover.set(over_w, mode, (now, reduced));
        }
        if target == NotchView::Notes {
            let hit = point.and_then(|pt| self.renderer.notes_page()?.hit(pt));
            changed |= view.notes.hover(hit, now);
        }
        let timer_pt = point.filter(|_| target == NotchView::Timer);
        changed |= view.timer.hover(timer_pt, now, reduced);
        let cam_over = target == NotchView::Camera && point.is_some_and(camera_hit);
        changed |= view.camera.set_hover(cam_over, (now, reduced));
        let usage_slot = point
            .filter(|_| target == NotchView::AiUsage)
            .and_then(|pt| self.renderer.usage_hit_index(pt).map(|(i, _)| i));
        let usage_reduced = crate::usage_view::motion_reduced(reduced, &view.settings);
        changed |= view.usage_motion.hover(usage_slot, now, usage_reduced);
        changed
    }

    fn live_notch_cursor(&self, center: POINT, width: f64, island: bool) -> Option<(f64, f64)> {
        if self.scale <= 0.0 || ANCHOR.get().is_none() {
            return None;
        }
        let mut cursor = POINT::default();
        // SAFETY: GetCursorPos synchronously writes to the local POINT.
        if unsafe { GetCursorPos(&raw mut cursor) == 0 } {
            return None;
        }
        Some(screen_cursor_to_notch(
            cursor,
            center,
            (width, self.scale, island),
        ))
    }

    fn draw_with_overlays(
        &mut self,
        (frame, view): (&Frame, &MainView),
        (time, unlock): (&SYSTEMTIME, &mut session_unlock::Feedback),
        (startup, now): (bool, f64),
    ) -> Result<()> {
        if !unlock.needs_surface_pass(now) {
            return self.draw((frame, view), time, startup);
        }
        let restored = unlock.restore_backup(&mut self.renderer.surface);
        self.renderer.draw(frame, time, view)?;
        let painted = unlock.paint(
            &mut self.renderer.surface,
            frame,
            (self.scale, view.island, now),
        );
        let mut dirty = self.renderer.dirty;
        if let Some(clip) = restored {
            dirty = session_unlock::union_clip(dirty, clip);
        }
        if let Some(clip) = painted {
            dirty = session_unlock::union_clip(dirty, clip);
        }
        self.upload_main((frame, view), dirty, startup)
    }

    fn notch_point(&self, param: LPARAM, width: f64, island: bool) -> (f64, f64) {
        let point = unpack(param.cast_unsigned());
        let x = f64::from(point.x) / self.scale;
        let y = f64::from(point.y) / self.scale;
        let left = (f64::from(super::render::WIDTH) - width) / 2.0;
        (x - left, y - if island { 8.0 } else { 0.0 })
    }

    fn draw(
        &mut self,
        (frame, view): (&Frame, &MainView),
        time: &SYSTEMTIME,
        startup: bool,
    ) -> Result<()> {
        self.renderer.draw(frame, time, view)?;
        let dirty = self.renderer.dirty;
        self.upload_main((frame, view), dirty, startup)
    }

    fn present(&mut self, hwnd: HWND, center: POINT, opacity: f64, frame: &Frame) -> Result<()> {
        let position = POINT {
            x: center.x - self.size.cx / 2,
            y: center.y,
        };
        ANCHOR.set(Some(position));
        let alpha = super::render::byte(opacity * 255.0);
        if let Some(glass) = self.renderer.composition(frame, self.mirror_x) {
            return self.present_glass((hwnd, position, alpha), &glass, |r| Some((&r.surface, glass.rows)));
        }
        self.show_at(hwnd, position, alpha)
    }

    fn set_hit_area(&self, center: POINT, frame: &Frame, island: bool) {
        let half = round_to_i32_ties_even((frame.width * self.scale / 2.0).ceil());
        let island_t = frame.island_morph.unwrap_or_else(|| f64::from(island));
        let top = 8.0 * self.scale * island_t;
        HIT_AREA.set(RECT {
            left: center.x - half,
            right: center.x + half,
            top: center.y + round_to_i32_ties_even(top.floor()),
            bottom: center.y + round_to_i32_ties_even((top + frame.height * self.scale).ceil()),
        });
    }
}

#[derive(Default)]
struct PageInput {
    keyboard_focus: Option<FocusItem>,
    pressed_button: Option<PageButton>,
    double_click: bool,
    timer_high_surrogate: Option<u16>,
}

impl PageInput {
    fn cancel_press(&mut self, hwnd: HWND) {
        if self.pressed_button.take().is_some() {
            // SAFETY: Only release capture from the page that was just replaced.
            unsafe {
                if GetCapture() == hwnd {
                    ReleaseCapture();
                }
            }
        }
    }

    fn should_release(&self, message: u32) -> bool {
        self.pressed_button.is_some() && matches!(message, WM_LBUTTONUP | RELEASE)
    }

    fn sync(&mut self, view: &MainView) {
        if self.keyboard_focus.is_some_and(|item| !item.active(view)) {
            self.keyboard_focus = None;
        }
        if view.timer.input().is_none() {
            self.timer_high_surrogate = None;
        }
    }

    fn pointer_message(&mut self, message: u32) -> u32 {
        match message {
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                self.double_click = message == WM_LBUTTONDBLCLK;
                WM_LBUTTONDOWN
            }
            WM_RBUTTONDBLCLK => WM_RBUTTONDOWN,
            WM_MBUTTONDBLCLK => WM_MBUTTONDOWN,
            _ => message,
        }
    }

    fn release_button(&mut self, hit: Option<PageButton>) -> Option<PageButton> {
        self.pressed_button
            .take()
            .filter(|&pressed| hit == Some(pressed))
    }
}

#[derive(Default)]
struct Panels {
    tray_icon: Option<system_tray_win32::Icon>,
    system_menu: Option<system_tray_win32::Popup>,
    restart_requested: bool,
    settings_window: Option<settings_win32::Dialog>,
    inspector: Option<inspector::Inspector>,
    spotlight: Option<spotlight::Spotlight>,
    notch: NotchOwner,
    translation: Option<translation_window::Translation>,
    power_menu: Option<power_win32::Popup>,
    tooltip: Tooltip,
    last_now: f64,
}

impl Panels {
    fn advance_settings_dialog(&mut self, view: &mut MainView, now: f64) -> Result<bool> {
        let mut closed = false;
        if let Some(dialog) = &mut self.settings_window {
            if dialog.navigating() {
                dialog.animate_navigation(now)?;
            }
            if dialog.close_finished() {
                self.settings_window = None;
                crate::settings_view::trim_ephemeral_caches();
                vnotch_rust::sys::memory::trim_working_set_debounced();
                view.play_return_bounce(now);
                closed = true;
            }
        }
        Ok(closed)
    }

    fn overlay_animating(&self, view: &MainView, now: f64) -> bool {
        self.notch.returning(now)
            || self.tooltip.animating(now)
            || view
                .update
                .as_ref()
                .is_some_and(|badge| badge.hover_animating(now) || badge.transition_animating(now))
    }

    fn settings_navigating(&self) -> bool {
        self.settings_window
            .as_ref()
            .is_some_and(settings_win32::Dialog::navigating)
    }

    fn configure_translation(
        &mut self,
        hwnd: HWND,
        settings: &NotchSettings,
        (probe, reduced): (bool, bool),
    ) {
        if probe {
            return;
        }
        let result = if let Some(host) = &mut self.translation {
            host.apply_settings(settings, reduced)
        } else if settings.enable_live_translation {
            translation_window::Translation::new(hwnd, settings, reduced)
                .map(|host| self.translation = Some(host))
        } else {
            Ok(())
        };
        if let Err(error) = result {
            self.translation = None;
            crate::media::report(format_args!("Translation settings: {error}"));
        }
    }

    fn configure_spotlight(
        &mut self,
        hwnd: HWND,
        settings: &NotchSettings,
        (probe, reduced): (bool, bool),
    ) {
        if probe {
            return;
        }
        let result = if let Some(host) = &mut self.spotlight {
            host.apply_settings(settings, reduced)
        } else if settings.enable_spotlight {
            crate::settings::profile_path()
                .and_then(|path| spotlight::Spotlight::new(hwnd, path, settings, reduced))
                .map(|host| self.spotlight = Some(host))
        } else {
            Ok(())
        };
        if let Err(error) = result {
            crate::media::report(format_args!("Spotlight settings: {error}"));
        }
    }
}

#[derive(Default)]
struct CompactTrim {
    trimmed: bool,
    due: Option<Instant>,
}

impl CompactTrim {
    fn schedule_after_startup(&mut self) {
        self.due = Some(Instant::now() + Duration::from_secs(4));
        self.trimmed = true;
    }

    fn cancel(&mut self) {
        self.due = None;
    }

    fn deadline(&self, view: &MainView, starting: bool) -> Option<Instant> {
        self.due
            .filter(|_| !starting && !view.running() && view.target() == NotchView::Compact)
    }

    fn poll(&mut self, view: &MainView, starting: bool) -> bool {
        let Some(due) = self.due else {
            return false;
        };
        if Instant::now() < due {
            return false;
        }
        if self.deadline(view, starting).is_none() {
            self.due = Some(Instant::now() + Duration::from_secs(1));
            return false;
        }
        self.due = None;
        self.trimmed = true;
        true
    }

    fn on_frame(&mut self, view: &MainView, (starting, ready, probe): (bool, bool, bool)) -> bool {
        if !ready || self.due.is_some() {
            return false;
        }
        if view.target() != NotchView::Compact || view.running() || starting {
            self.trimmed = false;
            return false;
        }
        if !probe && !self.trimmed {
            self.trimmed = true;
            return true;
        }
        false
    }
}

#[derive(Default)]
struct StartupState {
    animation: Option<Startup>,
    hold_until: f64,
}

impl StartupState {
    fn active(&self) -> bool {
        self.animation.is_some()
    }

    fn blocked(&self, now: f64) -> bool {
        self.animation
            .as_ref()
            .is_some_and(|startup| startup.blocked(now))
    }

    fn blocks_input(&self, msg: &MSG, now: f64) -> bool {
        self.blocked(now)
            && matches!(
                msg.message,
                0x0100..=0x0109
                    | 0x0200..=0x020e
                    | WM_MOUSELEAVE
                    | RELEASE
                    | windows_sys::Win32::UI::WindowsAndMessaging::WM_HOTKEY
            )
    }

    fn finish(&mut self, now: f64, reduced: bool) {
        let Some(animation) = &mut self.animation else {
            return;
        };
        let skip = reduced && animation.reduce();
        animation.advance(now);
        if skip || animation.finished(now) {
            self.animation = None;
            self.hold_until = now + 3000.0;
        }
    }
}

struct Preview {
    reduced_motion: bool,
    startup: StartupState,
    panels: Panels,
    page_input: PageInput,
    preferences: super::settings::Preferences,
    invisible_shortcut: crate::tray_hotkey::Registration,
    shortcuts: crate::tray_hotkey::Shortcuts,
    updates: update_win32::Session,
    workers: Workers,
    status: StatusSessions,
    visibility: visibility::Visibility,
    desktop_layer: desktop_layer::Layer,
    clicks: visibility::Clicks,
    hover: HoverTimer,
    thumb_hover: CompactThumbHover,
    probe: bool,
    deferred_startup: DeferredStartup,
    trim: CompactTrim,
    #[cfg(any(test, feature = "frame-compare"))]
    trace: Option<PresentTrace>,
    hwnd: HWND,
    view: MainView,
    surface: Surface,
    text_scale: Option<TextScale>,
    notifications: notification_win32::Session,
    quotas: notification_win32::Quotas,
    placement: placement::State,
    gestures: gestures::Gestures,
    saved_gpu: i32,
    startup_preferences: vnotch_core::settings::RestartCheckEndpoint<'static>,
    clock: frame_clock::FrameClock,
    clipboard: tray_win32::Session,
}

fn create_preview(
    hwnd: HWND,
    view: MainView,
    preferences: super::settings::Preferences,
    probe: bool,
) -> Result<Preview> {
    let mut placement = placement::State::default();
    let text_scale = TextScale::watch(hwnd);
    let dpi = TextScale::dpi(hwnd, placement.select(&view.settings), text_scale.as_ref())?;
    Ok(Preview {
        reduced_motion: reduce_motion(&view),
        startup: StartupState::default(),
        panels: Panels::default(),
        page_input: PageInput::default(),
        preferences,
        invisible_shortcut: crate::tray_hotkey::Registration::default(),
        shortcuts: crate::tray_hotkey::Shortcuts::default(),
        updates: update_win32::Session::default(),
        workers: Workers::default(),
        status: StatusSessions::default(),
        visibility: visibility::Visibility::default(),
        desktop_layer: desktop_layer::Layer::default(),
        clicks: visibility::Clicks::default(),
        hover: HoverTimer::default(),
        thumb_hover: CompactThumbHover::default(),
        probe,
        deferred_startup: DeferredStartup::Shell,
        trim: CompactTrim::default(),
        #[cfg(any(test, feature = "frame-compare"))]
        trace: PresentTrace::from_environment(probe),
        hwnd,
        surface: Surface::new(dpi, view.island)?,
        text_scale,
        notifications: notification_win32::Session::default(),
        quotas: notification_win32::Quotas::default(),
        placement,
        gestures: gestures::Gestures::new()?,
        saved_gpu: crate::settings_editor::effective_gpu(&view.settings),
        startup_preferences: crate::settings_editor::restart_endpoint(&view.settings),
        clock: frame_clock::FrameClock::new()?,
        clipboard: tray_win32::Session::default(),
        view,
    })
}

fn step_ime_state(composing: &mut bool, message: u32, wparam: WPARAM) -> bool {
    match message {
        WM_IME_STARTCOMPOSITION => {
            *composing = true;
            true
        }
        WM_IME_ENDCOMPOSITION => {
            *composing = false;
            true
        }
        BLUR | WM_KILLFOCUS => {
            *composing = false;
            false
        }
        WM_KEYDOWN => *composing,
        WM_CHAR => *composing && matches!(wparam, 8 | 13 | 27 | 127),
        _ => false,
    }
}

impl Preview {
    fn surface_dpi(&self) -> Result<u32> {
        TextScale::dpi(
            self.hwnd,
            self.placement.display.as_ref(),
            self.text_scale.as_ref(),
        )
    }

    fn select_display(&mut self, data: &NotchSettings, rebuild: bool) -> Result<()> {
        let display = self.placement.select(data);
        let dpi = TextScale::dpi(self.hwnd, display, self.text_scale.as_ref())?;
        if rebuild || dpi != self.surface.renderer.dpi {
            self.replace_surface(dpi)?;
        }
        self.sync_display();
        Ok(())
    }

    fn sync_display(&mut self) {
        if let Some(screen) = &self.placement.display {
            let width = screen.tray_width(self.surface.scale);
            let categories = self
                .surface
                .renderer
                .tray
                .as_ref()
                .map_or(f64::INFINITY, |page| page.category_width);
            self.view.tray.resize(width, categories);
            let name: Vec<u16> = screen.name.encode_utf16().chain([0]).collect();
            self.clock.display_changed(Some(&name));
        } else {
            self.clock.display_changed(None);
        }
    }
}

fn apply_visibility(hwnd: HWND, enabled: bool) {
    use vnotch_rust::sys::m04::win32_misc::{
        get_window_long, set_window_display_affinity, set_window_long,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{WDA_EXCLUDEFROMCAPTURE, WDA_NONE};
    let affinity = if enabled {
        WDA_EXCLUDEFROMCAPTURE
    } else {
        WDA_NONE
    };
    let handle = hwnd as i64;
    let mut result = set_window_display_affinity(handle, affinity);
    if matches!(result, Err((_, 8))) {
        let style = get_window_long(handle, GWL_EXSTYLE);
        let layered = WS_EX_LAYERED.cast_signed();
        if style & layered != 0 && set_window_long(handle, GWL_EXSTYLE, style & !layered) != 0 {
            result = set_window_display_affinity(handle, affinity);
            if set_window_long(handle, GWL_EXSTYLE, style) == 0 {
                crate::media::report(format_args!(
                    "Restore preview style: {}",
                    io::Error::last_os_error()
                ));
            }
        }
    }
    if let Err((error, code)) = result {
        super::media::report(format_args!("Preview visibility: {error} ({code})"));
    }
}

fn reduce_motion(view: &MainView) -> bool {
    view.settings.reduce_motion
        || system_reduces_motion()
        || view.battery.reading().is_some_and(|b| b.is_battery_saver)
}

fn system_reduces_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    if cfg!(test) || std::env::var_os("VNOTCH_MAINVIEW_PROBE").is_some() {
        return false;
    }
    let mut enabled = 1_i32;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL to the supplied address.
    let success = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0)
    };
    success != 0 && enabled == 0
}

fn apply_priority(value: &str) {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, HIGH_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, SetPriorityClass,
    };
    let priority = if vnotch_core::platform::is_high_process_priority(value) {
        HIGH_PRIORITY_CLASS
    } else {
        NORMAL_PRIORITY_CLASS
    };
    // SAFETY: Only adjust the native preview process. The pseudo handle is borrowed.
    if unsafe { SetPriorityClass(GetCurrentProcess(), priority) } == 0 {
        super::media::report(format_args!(
            "Preview priority: {}",
            io::Error::last_os_error()
        ));
    }
}

fn save_gpu(preference: i32) -> Result<()> {
    let path = std::env::current_exe()?;
    let name = path.to_str().ok_or("Invalid executable path")?;
    vnotch_rust::sys::setup_reg::set_gpu_preference(name, u32::try_from(preference)?)?;
    Ok(())
}

#[derive(Default)]
struct StatusSessions {
    bluetooth: bluetooth_win32::Session,
    display: display_win32::Session,
    network: network_win32::Session,
}

struct StatusMenus<'a> {
    status: &'a mut StatusSessions,
    power: &'a mut Option<power_win32::Popup>,
    tooltip: &'a mut Tooltip,
    hwnd: HWND,
    view: &'a mut MainView,
    surface: &'a Surface,
    desktop_layer: &'a mut desktop_layer::Layer,
    clicks: &'a mut visibility::Clicks,
    hover: &'a mut HoverTimer,
    keyboard_focus: &'a mut Option<FocusItem>,
    clipboard: &'a mut tray_win32::Session,
    center: POINT,
    visibility: &'a visibility::Visibility,
    reduced_motion: bool,
    probe: bool,
    needs_schedule: bool,
}

impl StatusMenus<'_> {
    fn dismiss_status_menus(&mut self, now: f64) {
        for menu in power_win32::StatusMenu::CLOSE_ORDER {
            menu.dismiss(self, now);
        }
    }

    fn close_status_menus(&mut self) {
        for menu in power_win32::StatusMenu::CLOSE_ORDER {
            menu.close(self);
        }
    }
}

impl Preview {
    fn status_menus(&mut self) -> StatusMenus<'_> {
        StatusMenus {
            visibility: &self.visibility,
            status: &mut self.status,
            power: &mut self.panels.power_menu,
            tooltip: &mut self.panels.tooltip,
            hwnd: self.hwnd,
            view: &mut self.view,
            surface: &self.surface,
            desktop_layer: &mut self.desktop_layer,
            clicks: &mut self.clicks,
            hover: &mut self.hover,
            keyboard_focus: &mut self.page_input.keyboard_focus,
            clipboard: &mut self.clipboard,
            center: self.placement.center,
            reduced_motion: self.reduced_motion,
            probe: self.probe,
            needs_schedule: false,
        }
    }

    fn with_status_menu<T>(
        &mut self,
        now: f64,
        action: impl FnOnce(&mut StatusMenus<'_>) -> T,
    ) -> T {
        let mut menus = self.status_menus();
        let result = action(&mut menus);
        if menus.needs_schedule {
            scheduler::schedule(self, now);
        }
        result
    }

    fn active_status_menu(&self) -> Option<power_win32::StatusMenu> {
        power_win32::StatusMenu::active(&self.status, self.panels.power_menu.as_ref())
    }

    fn status_moving(&self) -> bool {
        self.panels
            .system_menu
            .as_ref()
            .is_some_and(system_tray_win32::Popup::moving)
            || self.status.bluetooth.moving()
            || self.status.network.moving()
            || self.status.display.moving()
            || self
                .panels
                .power_menu
                .as_ref()
                .is_some_and(power_win32::Popup::moving)
    }

    pub(super) fn play_cue(&self, cue: vnotch_core::audio::InteractionCue) {
        if !self.probe {
            crate::sounds::play(&self.view.settings, cue);
        }
    }

    #[cfg_attr(
        not(any(test, feature = "frame-compare")),
        allow(
            clippy::unused_self,
            reason = "PresentTrace is only compiled in test or frame-compare builds"
        )
    )]
    const fn trace_active(&self) -> bool {
        #[cfg(any(test, feature = "frame-compare"))]
        {
            self.trace.is_some()
        }
        #[cfg(not(any(test, feature = "frame-compare")))]
        {
            false
        }
    }

    fn live_media(&self) -> bool {
        !self.probe || self.trace_active()
    }

    fn configure_privacy(&mut self, enabled: bool, now: f64) {
        let target = (enabled && !self.probe).then_some(self.hwnd as isize);
        self.view.privacy.configure(target, now);
    }

    fn receive_glass(&mut self) -> bool {
        let Some(started) = self.workers.glass.receive(
            &self.visibility,
            &self.view.settings,
            &mut self.surface.renderer,
        ) else {
            return false;
        };
        if let Some(inspector) = &mut self.panels.inspector {
            inspector.glass_frame(started);
        }
        true
    }

    fn finish_visibility_hide(&mut self, now: f64) {
        if self.visibility.finish_hide(now) {
            self.workers.glass.pause(&mut self.surface.renderer);
            // SAFETY: The UI thread owns this window and changes its visibility synchronously.
            unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
    }

    pub(super) fn debug_trim_memory(&mut self) {
        if let Some(tray) = &mut self.surface.renderer.tray {
            tray.trim_cache();
        }
        if self.view.notification.is_none() {
            self.surface.renderer.notices.clear_banner();
            notification_logo::trim_logo_cache();
        }
        if self.view.device.is_none() {
            self.surface.renderer.notices.clear_device();
        }
        self.view.playback.artwork.trim_idle();
        if self.panels.inspector.is_none() {
            inspector::trim_service_logs();
        }
        self.panels.tooltip.trim_idle();
        self.workers.usage.trim_idle();
        self.clipboard.trim_idle();
        self.status.display.trim_idle();
        self.status.bluetooth.trim_idle();
        crate::shell_icon_cache::trim_idle(12);
        vnotch_rust::sys::memory::trim_working_set_debounced();
    }

    pub(super) fn debug_apply_view_settings(&mut self, now: f64) {
        let data = self.view.settings.clone_clean();
        let before_island = self.view.island;
        self.view.load_settings(&data);
        self.surface.renderer.configure(&data);
        if !self.probe
            && self.view.island != before_island
            && self.view.target() == NotchView::Compact
            && !self.view.running()
        {
            self.view.begin_island_morph(before_island, now);
        }
        let _ = self.refresh_motion();
    }

    fn activate_page_button(&mut self, button: PageButton, now: f64) -> Result<()> {
        match button {
            PageButton::Notes(hit) => {
                if !matches!(hit, crate::notes::Hit::Field(_)) {
                    self.play_cue(vnotch_core::audio::InteractionCue::Click);
                    self.view.notes.activate(hit, now);
                    if self.page_input.double_click && matches!(hit, crate::notes::Hit::Row(_)) {
                        self.view
                            .notes
                            .activate(crate::notes::Hit::Field(crate::notes::Field::Title), now);
                    }
                }
            }
            PageButton::Settings => {
                self.status_menus().dismiss_status_menus(now);
                self.activate_control(4, now)?;
            }
            PageButton::Camera => {
                self.play_cue(vnotch_core::audio::InteractionCue::Click);
                self.view.camera.trigger_press(now, self.reduced_motion);
                self.view
                    .camera
                    .toggle(now, &self.view.settings.camera_device_id);
            }
            PageButton::Usage(slot, action) => {
                self.play_cue(vnotch_core::audio::InteractionCue::Click);
                let reduced =
                    crate::usage_view::motion_reduced(self.reduced_motion, &self.view.settings);
                self.view.usage_motion.press(slot, now, reduced);
                if action == crate::usage_view::Action::Settings {
                    self.open_settings(crate::settings_editor::Section::AiUsage, now)?;
                } else {
                    self.workers
                        .usage
                        .request(&mut self.view, now, self.reduced_motion)?;
                }
            }
        }
        Ok(())
    }

    fn activate_control(&mut self, id: usize, now: f64) -> Result<bool> {
        if self.panels.system_menu_open() {
            self.dismiss_system_menu(now);
        }
        self.play_cue(vnotch_core::audio::InteractionCue::Menu);
        match id {
            0 => self.status_menus().toggle_bluetooth(now)?,
            1 => self.status_menus().toggle_power(now)?,
            2 => self.status_menus().toggle_network(now)?,
            3 => self.status_menus().toggle_display(now)?,
            4 => self.open_settings(crate::settings_editor::Section::Appearance, now)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    #[cfg(test)]
    fn event(&mut self, msg: &MSG, elapsed: Duration) -> Result<bool> {
        event_win32::event(self, msg, elapsed)
    }

    #[cfg(test)]
    fn pointer_input(&mut self, msg: &MSG, now: f64, ticks: i64) -> Result<bool> {
        event_win32::pointer_input(self, msg, now, ticks)
    }

    pub(super) fn refresh_motion(&mut self) -> bool {
        let reduced = reduce_motion(&self.view) || self.panels.inspector_reduced_motion();
        let changed = self.reduced_motion != reduced;
        self.reduced_motion = reduced;
        self.view.set_reduced(reduced);
        self.gestures.set_reduced(reduced);
        if let Some(spotlight) = &mut self.panels.spotlight {
            spotlight.set_reduced_motion(reduced);
        }
        if let Some(translation) = &mut self.panels.translation {
            translation.set_reduced_motion(reduced);
        }
        changed
    }
}

fn media_action_for_slot(slot: usize) -> Option<TransportAction> {
    match slot {
        0 => Some(TransportAction::Previous),
        1 => Some(TransportAction::TogglePlayPause),
        2 => Some(TransportAction::Next),
        _ => None,
    }
}

fn play_completion_sound() {
    // SAFETY: The system alias has static lifetime for async playback.
    unsafe {
        PlaySoundW(
            w!("SystemExclamation"),
            null_mut(),
            SND_ALIAS | SND_ASYNC | SND_NODEFAULT,
        );
    }
}
