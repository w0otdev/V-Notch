//! Thin Win32 host. The UI thread owns the HWND, memory DC and top-down DIB.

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
    // Bound a burst so input and frame deadlines get a turn. Moving from a
    // list to the header changes who handles the wheel, even on the same HWND.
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

#[path = "bluetooth_win32.rs"]
mod bluetooth_win32;
#[path = "desktop_layer.rs"]
mod desktop_layer;
#[path = "dialogs_win32.rs"]
mod dialogs_win32;
#[path = "display_win32.rs"]
mod display_win32;
#[path = "frame_clock.rs"]
mod frame_clock;
#[path = "gestures.rs"]
mod gestures;
#[path = "inspector.rs"]
mod inspector;
#[path = "network_win32.rs"]
mod network_win32;
#[path = "notification_win32.rs"]
mod notification_win32;
#[path = "placement.rs"]
mod placement;
#[path = "power_win32.rs"]
mod power_win32;
#[path = "session_unlock.rs"]
mod session_unlock;
#[path = "settings_win32.rs"]
mod settings_win32;
#[path = "spotlight.rs"]
mod spotlight;
#[path = "system_tray_win32.rs"]
mod system_tray_win32;
#[path = "translation_window.rs"]
mod translation_window;
#[path = "tray_win32.rs"]
mod tray_win32;
pub(crate) use tray_win32::{read_history_clip, read_snapshot};
#[path = "update_win32.rs"]
mod update_win32;
#[path = "visibility.rs"]
mod visibility;
use vnotch_core::settings::NotchSettings;

use std::cell::Cell;
use std::io;
use std::ptr::{self, null_mut};
use std::time::{Duration, Instant};

use vnotch_core::platform::round_to_i32_ties_even;
use windows_sys::Win32::Foundation::{
    HWND, LPARAM, LRESULT, POINT, RECT, SIZE, SYSTEMTIME, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP, HDC, SelectObject,
};
use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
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
    SW_SHOWNOACTIVATE, SWP_NOMOVE, SetCursor, SetForegroundWindow, SetWindowLongPtrW, ShowWindow,
    TranslateMessage, ULW_ALPHA, UpdateLayeredWindow, WINDOWPOS, WM_APP, WM_CAPTURECHANGED,
    WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DESTROYCLIPBOARD, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_IME_CHAR, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KILLFOCUS,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDBLCLK, WM_MBUTTONDOWN, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_MOVE, WM_NCHITTEST, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SETCURSOR, WM_SETTINGCHANGE, WM_TIMER, WM_WINDOWPOSCHANGING, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows_sys::core::w;

#[cfg(any(test, feature = "frame-compare"))]
use super::compare::PresentTrace;
use super::greeting::Startup;
use super::media::Player;
use super::mixer_worker::Worker;
use super::motion::{Frame, MainView};
use super::render::Renderer;
use super::timer::Control;
use super::{Layout, Result};
use crate::control_center::Release;
use crate::widgets;
use vnotch_core::platform::NotchView;
use vnotch_rust::events::WM_VNOTCH_WAKE;
use vnotch_rust::sys::m05::weather::{WeatherEngineHost, WeatherHostSettings};
use vnotch_rust::sys::m10::TransportAction;

const WM_MOUSELEAVE: u32 = 0x02A3;
const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
const OUTSIDE_CLICK: u32 = WM_APP + 6;
const GLASS_FRAME: u32 = WM_APP + 14;
const QUOTA_PREVIEW: u32 = WM_APP + 15;
const RESUME: u32 = WM_APP + 17;
const SESSION_CHANGE: u32 = WM_APP + 18;
const DEFERRED_STARTUP: u32 = WM_APP + 24;
const OFFICIAL_RELEASES_URL: &str = "https://github.com/w0otdev/V-Notch/releases";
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
enum FocusItem {
    NavTab(NotchView),
    Update,
    Control(usize),
    PageAction(NotchView, usize),
    Completion(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageButton {
    Camera,
    Usage(usize, crate::usage_view::Action),
    Settings,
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

fn should_run_system_monitor(view: &MainView, hidden: bool) -> bool {
    !hidden
        && view.target() == NotchView::Media
        && view.visible_widget() == "sysmon"
        && !view.playback.lyrics.active()
}

fn sync_system_worker<T, F>(
    slot: &mut Option<T>,
    view: &MainView,
    hidden: bool,
    start: F,
) -> Result<()>
where
    F: FnOnce() -> Result<T>,
{
    if !should_run_system_monitor(view, hidden) {
        *slot = None;
    } else if slot.is_none() {
        *slot = Some(start()?);
    }
    Ok(())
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

fn collapse_due(now: f64, grace_until: f64, delay_ms: i32) -> f64 {
    (now + f64::from(delay_ms)).max(grace_until + 50.0)
}

#[derive(Clone, Copy, Debug)]
struct SpotlightHandoff {
    started: f64,
    blur: bool,
}

impl SpotlightHandoff {
    fn sample(self, now: f64) -> Option<(f64, f64)> {
        let dt = now - self.started;
        if !(0.0..500.0).contains(&dt) {
            return None;
        }
        let alpha_t = 1.0 - (1.0 - crate::motion::progress(dt, 225.0)).powi(3);
        let opacity = crate::motion::mix(0.3, 1.0, alpha_t);
        let blur_t = 1.0 - (1.0 - crate::motion::progress(dt, 500.0)).powi(3);
        let blur = if self.blur {
            crate::motion::mix(14.0, 0.0, blur_t)
        } else {
            0.0
        };
        Some((opacity, blur))
    }

    fn active(self, now: f64) -> bool {
        let dt = now - self.started;
        (0.0..500.0).contains(&dt)
    }
}

thread_local! {
    static QUOTA_MESSAGE: Cell<Option<u32>> = const { Cell::new(None) };
    static ANCHOR: Cell<Option<POINT>> = const { Cell::new(None) };
    static HIT_AREA: Cell<RECT> = Cell::new(RECT::default());
    static IME_COMPOSING: Cell<bool> = const { Cell::new(false) };
    static CURSOR_KIND: Cell<CursorKind> = const { Cell::new(CursorKind::Arrow) };
    static HANDOFF_BLOCKED: Cell<bool> = const { Cell::new(false) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_the_main_window_keeps_the_owner_alive_for_hotkey_cleanup() -> Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            IsWindow, PM_REMOVE, PeekMessageW, WM_QUIT,
        };

        let hwnd = power_win32::create(
            null_mut(),
            POINT::default(),
            w!("VNotchCloseTest"),
            w!("V-Notch"),
        )?;
        let mut msg = MSG::default();
        // SAFETY: This test owns the hidden HWND and its thread's message queue.
        unsafe {
            procedure(hwnd, WM_CLOSE, 0, 0);
            assert_ne!(IsWindow(hwnd), 0);
            assert_ne!(
                PeekMessageW(&raw mut msg, null_mut(), WM_QUIT, WM_QUIT, PM_REMOVE),
                0
            );
            assert_eq!(msg.message, WM_QUIT);
            assert_ne!(DestroyWindow(hwnd), 0);
        }
        Ok(())
    }

    #[test]
    fn layered_presents_retry_a_resize_and_use_the_current_frame_bounds() -> Result<()> {
        let surface = Surface::allocate_surface((), SIZE { cx: 64, cy: 48 }, 96)?;
        let position = POINT { x: 40, y: 60 };
        assert!(surface.show_at(null_mut(), position, 255).is_err());
        assert!(surface.resized.get());

        let hwnd = power_win32::create(null_mut(), position, w!("VNotchPresentTest"), w!(""))?;
        let result = (|| -> Result<()> {
            for alpha in [255, 128, 0, 255] {
                surface.show_at(hwnd, position, alpha)?;
                assert!(!surface.resized.get());
                let bounds = settings_win32::bounds(hwnd)?;
                assert_eq!((bounds.left, bounds.top), (position.x, position.y));
                assert_eq!(bounds.right - bounds.left, surface.size.cx);
                assert_eq!(bounds.bottom - bounds.top, surface.size.cy);

                // The translation popup reuses a larger bitmap as it animates.
                let frame = SIZE { cx: 32, cy: 24 };
                surface.show_frame_at(hwnd, (position, frame), 255)?;
                let bounds = settings_win32::bounds(hwnd)?;
                assert_eq!(bounds.right - bounds.left, frame.cx);
                assert_eq!(bounds.bottom - bounds.top, frame.cy);
            }
            Ok(())
        })();
        // SAFETY: This thread created and owns the hidden layered window.
        unsafe { DestroyWindow(hwnd) };
        result
    }

    #[test]
    fn invisible_mode_survives_layered_upload_and_can_be_cleared() -> Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
        };
        let hwnd = power_win32::create(
            null_mut(),
            POINT::default(),
            w!("VNotchTrayAffinityTest"),
            w!("V-Notch"),
        )?;
        let mut buffer = None;
        let image = image::RgbaImage::new(16, 16);
        let mut pose = power_win32::entrance();
        pose.scale_x = 1.0;
        pose.scale_y = 1.0;
        power_win32::upload(&mut buffer, &image, pose, 1.0)?;
        let surface = buffer.unwrap();
        // SAFETY: This hidden window is local to the test thread.
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            for enabled in [false, true, true, false, true, false] {
                apply_visibility(hwnd, enabled);
                surface.show_at(hwnd, POINT::default(), 255)?;
                let mut actual = 0;
                assert_ne!(GetWindowDisplayAffinity(hwnd, &raw mut actual), 0);
                assert_eq!(
                    actual,
                    if enabled {
                        WDA_EXCLUDEFROMCAPTURE
                    } else {
                        WDA_NONE
                    }
                );
                assert_eq!(GetWindowLongPtrW(hwnd, GWL_EXSTYLE), style);
            }
            DestroyWindow(hwnd);
        }
        Ok(())
    }

    #[test]
    fn hit_testing_uses_signed_screen_positions_on_the_requested_monitor() {
        let original = HIT_AREA.replace(RECT {
            left: -1520,
            right: -1260,
            top: -90,
            bottom: -50,
        });
        let pack = |x: i16, y: i16| {
            let [a, b] = x.to_le_bytes();
            let [c, d] = y.to_le_bytes();
            i32::from_le_bytes([a, b, c, d]) as LPARAM
        };
        assert!(!outside_at(pack(-1520, -90)));
        assert!(!outside_at(pack(-1261, -51)));
        assert!(outside_at(pack(-1260, -51)));
        assert!(outside_at(pack(-1400, -50)));
        assert!(outside_at(pack(1400, 50)));
        HIT_AREA.set(original);
    }

    #[test]
    fn idle_reposition_cannot_separate_the_window_from_its_hit_area() {
        let anchor = POINT { x: 790, y: 0 };
        let mut pos = WINDOWPOS {
            x: 790,
            y: 30,
            cx: 980,
            cy: 520,
            ..Default::default()
        };
        align_popup(&mut pos, anchor);
        assert_eq!((pos.x, pos.y, pos.cx, pos.cy), (790, 0, 980, 520));
        pos.flags = SWP_NOMOVE;
        pos.y = 50;
        align_popup(&mut pos, anchor);
        assert_eq!(pos.y, 50);
    }

    #[test]
    fn startup_language_prefers_saved_and_falls_back_to_os_culture() {
        assert_eq!(resolve_startup_language(Some("vi"), "en-US"), "vi");
        assert_eq!(resolve_startup_language(Some(" JA "), "en-US"), "ja");
        assert_eq!(resolve_startup_language(Some("zh-CN"), "en-US"), "zh");
        assert_eq!(resolve_startup_language(Some("  "), "vi-VN"), "vi");
        assert_eq!(resolve_startup_language(None, "ja_JP"), "ja");
        assert_eq!(resolve_startup_language(None, "fr-CA"), "fr");
        assert_eq!(resolve_startup_language(None, "xx-YY"), "en");
        assert_eq!(resolve_startup_language(None, ""), "en");
    }

    #[test]
    fn deferred_power_broadcast_handles_status_change_and_sleep_resume() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            PBT_APMPOWERSTATUSCHANGE, WM_POWERBROADCAST,
        };
        assert_eq!(
            deferred_event(WM_POWERBROADCAST, PBT_APMPOWERSTATUSCHANGE as usize),
            Some(POWER_CHANGED)
        );
        assert_eq!(
            deferred_event(WM_POWERBROADCAST, PBT_APMRESUMESUSPEND),
            Some(RESUME)
        );
        assert_eq!(
            deferred_event(WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC),
            Some(RESUME)
        );
        assert_eq!(deferred_event(WM_POWERBROADCAST, 0x0004), None);
    }

    #[test]
    fn ime_gating_forwards_keydown_and_control_chars_while_composing_and_clears_on_blur() {
        let mut composing = false;
        assert!(!step_ime_state(&mut composing, WM_KEYDOWN, 0));
        assert!(!step_ime_state(&mut composing, WM_CHAR, 13));
        assert!(step_ime_state(&mut composing, WM_IME_STARTCOMPOSITION, 0));
        assert!(composing);
        assert!(step_ime_state(&mut composing, WM_KEYDOWN, 0));
        for key in [8, 13, 27, 127] {
            assert!(step_ime_state(&mut composing, WM_CHAR, key));
        }
        let committed = usize::from('日'.encode_utf16(&mut [0; 2])[0]);
        assert!(!step_ime_state(&mut composing, WM_CHAR, committed));
        assert!(!step_ime_state(&mut composing, BLUR, 0));
        assert!(!composing);
        assert!(!step_ime_state(&mut composing, WM_KEYDOWN, 0));
        assert!(!step_ime_state(&mut composing, WM_CHAR, 27));
        assert!(step_ime_state(&mut composing, WM_IME_STARTCOMPOSITION, 0));
        assert!(step_ime_state(&mut composing, WM_IME_ENDCOMPOSITION, 0));
        assert!(!composing);
    }

    #[test]
    fn synchronous_ime_messages_track_composition_and_queue_committed_utf16() -> Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PM_REMOVE, PeekMessageW};
        let hwnd = power_win32::create(
            null_mut(),
            POINT::default(),
            w!("VNotchImeProcTest"),
            w!("V-Notch"),
        )?;
        let saved = IME_COMPOSING.replace(false);
        let unit = usize::from('東'.encode_utf16(&mut [0; 2])[0]);
        let mut msg = MSG::default();
        // SAFETY: This hidden test window belongs to the current thread and is destroyed below.
        unsafe {
            procedure(hwnd, WM_IME_STARTCOMPOSITION, 0, 0);
            assert!(IME_COMPOSING.get());
            assert_eq!(procedure(hwnd, WM_IME_CHAR, unit, 1), 0);
            assert_ne!(
                PeekMessageW(&raw mut msg, hwnd, WM_CHAR, WM_CHAR, PM_REMOVE),
                0
            );
            assert_eq!(msg.wParam, unit);
            procedure(hwnd, WM_IME_ENDCOMPOSITION, 0, 0);
            assert!(!IME_COMPOSING.get());
            procedure(hwnd, WM_IME_STARTCOMPOSITION, 0, 0);
            procedure(hwnd, WM_KILLFOCUS, 0, 0);
            assert!(!IME_COMPOSING.get());
            while PeekMessageW(&raw mut msg, hwnd, BLUR, BLUR, PM_REMOVE) != 0 {}
            assert_ne!(DestroyWindow(hwnd), 0);
        }
        IME_COMPOSING.set(saved);
        Ok(())
    }

    #[test]
    fn dpi_change_preserves_drag_flag_while_display_change_cancels_drag() -> Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PM_REMOVE, PeekMessageW};
        let hwnd = power_win32::create(
            null_mut(),
            POINT::default(),
            w!("VNotchRepositionFlagTest"),
            w!("V-Notch"),
        )?;
        let mut msg = MSG::default();
        // SAFETY: This hidden test window belongs to the current thread and is destroyed below.
        unsafe {
            assert_eq!(procedure(hwnd, WM_DPICHANGED, 0, 0), 0);
            assert_ne!(
                PeekMessageW(&raw mut msg, hwnd, REPOSITION, REPOSITION, PM_REMOVE),
                0
            );
            assert_eq!(msg.wParam, 1);
            assert_eq!(procedure(hwnd, WM_DISPLAYCHANGE, 0, 0), 0);
            assert_ne!(
                PeekMessageW(&raw mut msg, hwnd, REPOSITION, REPOSITION, PM_REMOVE),
                0
            );
            assert_eq!(msg.wParam, 0);
            assert_ne!(DestroyWindow(hwnd), 0);
        }
        Ok(())
    }

    #[test]
    fn session_change_messages_defer_only_lock_and_unlock_reasons() -> Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PM_REMOVE, PeekMessageW};
        let hwnd = power_win32::create(
            null_mut(),
            POINT::default(),
            w!("VNotchSessionProcTest"),
            w!("V-Notch"),
        )?;
        let mut msg = MSG::default();
        // SAFETY: This hidden test window belongs to the current thread and is destroyed below.
        unsafe {
            assert_eq!(
                procedure(hwnd, session_unlock::WM_WTSSESSION_CHANGE, 5, 0),
                0
            );
            assert_eq!(
                PeekMessageW(
                    &raw mut msg,
                    hwnd,
                    SESSION_CHANGE,
                    SESSION_CHANGE,
                    PM_REMOVE
                ),
                0
            );
            for reason in [
                session_unlock::WTS_SESSION_LOCK,
                session_unlock::WTS_SESSION_UNLOCK,
            ] {
                assert_eq!(
                    procedure(hwnd, session_unlock::WM_WTSSESSION_CHANGE, reason, 0),
                    0
                );
                assert_ne!(
                    PeekMessageW(
                        &raw mut msg,
                        hwnd,
                        SESSION_CHANGE,
                        SESSION_CHANGE,
                        PM_REMOVE
                    ),
                    0
                );
                assert_eq!(msg.wParam, reason);
            }
            assert_ne!(DestroyWindow(hwnd), 0);
        }
        Ok(())
    }

    const STUB_STANDALONE: u8 = 1 << 0;
    const STUB_VALID: u8 = 1 << 1;
    const STUB_CONFIRM: u8 = 1 << 2;
    const STUB_ADMIN_BLOCKED: u8 = 1 << 3;
    const STUB_STEPS_OK: u8 = 1 << 4;
    const STUB_SCHEDULE_OK: u8 = 1 << 5;
    const STUB_DEFAULTS: u8 = STUB_VALID | STUB_CONFIRM | STUB_STEPS_OK | STUB_SCHEDULE_OK;

    struct UninstallStub {
        flags: u8,
        notices: Vec<UninstallNotice>,
        confirm_calls: usize,
    }

    impl UninstallStub {
        fn with_flags(flags: u8) -> Self {
            Self {
                flags,
                notices: Vec::new(),
                confirm_calls: 0,
            }
        }
    }

    impl UninstallHost for UninstallStub {
        fn launch_standalone(&mut self, _: &str, _: bool) -> bool {
            self.flags & STUB_STANDALONE != 0
        }
        fn valid_install(&mut self, _: &str) -> bool {
            self.flags & STUB_VALID != 0
        }
        fn confirm(&mut self) -> bool {
            self.confirm_calls += 1;
            self.flags & STUB_CONFIRM != 0
        }
        fn requires_admin_blocked(&mut self, _: &str) -> bool {
            self.flags & STUB_ADMIN_BLOCKED != 0
        }
        fn notify(&mut self, notice: UninstallNotice) {
            self.notices.push(notice);
        }
        fn run_cleanup_steps(&mut self, _: &str) -> bool {
            self.flags & STUB_STEPS_OK != 0
        }
        fn schedule_dir_cleanup(&mut self, _: &str) -> bool {
            self.flags & STUB_SCHEDULE_OK != 0
        }
    }

    #[test]
    fn uninstall_flow_handles_standalone_invalid_and_declined_paths() {
        let mut s = UninstallStub::with_flags(STUB_DEFAULTS | STUB_STANDALONE);
        assert_eq!(
            execute_uninstall_flow(false, Some(r"C:\V-Notch"), &mut s),
            0
        );
        let mut s = UninstallStub::with_flags(STUB_DEFAULTS);
        assert_eq!(execute_uninstall_flow(false, None, &mut s), 1);
        assert_eq!(s.notices, [UninstallNotice::InvalidDir]);
        let mut s = UninstallStub::with_flags(STUB_DEFAULTS & !STUB_VALID);
        assert_eq!(execute_uninstall_flow(true, Some(r"C:\V-Notch"), &mut s), 1);
        assert!(s.notices.is_empty());
        let mut s = UninstallStub::with_flags(STUB_DEFAULTS & !STUB_CONFIRM);
        assert_eq!(
            execute_uninstall_flow(false, Some(r"C:\V-Notch"), &mut s),
            1
        );
        assert_eq!(s.confirm_calls, 1);
    }

    #[test]
    fn uninstall_flow_handles_admin_silent_and_schedule_failure() {
        let mut s = UninstallStub::with_flags(STUB_DEFAULTS | STUB_ADMIN_BLOCKED);
        assert_eq!(
            execute_uninstall_flow(false, Some(r"C:\Program Files\V-Notch"), &mut s),
            1
        );
        assert_eq!(s.notices, [UninstallNotice::AdminRequired]);
        let mut s = UninstallStub::with_flags(STUB_DEFAULTS & !STUB_SCHEDULE_OK);
        assert_eq!(execute_uninstall_flow(true, Some(r"C:\V-Notch"), &mut s), 2);
        assert_eq!(s.confirm_calls, 0);
        let mut s = UninstallStub::with_flags(STUB_DEFAULTS & !STUB_STEPS_OK);
        assert_eq!(execute_uninstall_flow(true, Some(r"C:\V-Notch"), &mut s), 2);
        let mut s = UninstallStub::with_flags(STUB_DEFAULTS);
        assert_eq!(execute_uninstall_flow(true, Some(r"C:\V-Notch"), &mut s), 0);
    }

    #[test]
    fn double_clicks_reach_normal_press_handlers_and_track_the_second_left_click() {
        let mut panels = Panels::default();
        assert_eq!(panels.pointer_message(WM_LBUTTONDOWN), WM_LBUTTONDOWN);
        assert!(!panels.double_click);
        assert_eq!(panels.pointer_message(WM_LBUTTONDBLCLK), WM_LBUTTONDOWN);
        assert_eq!(panels.pointer_message(WM_LBUTTONUP), WM_LBUTTONUP);
        assert!(panels.double_click);
        assert_eq!(panels.pointer_message(WM_LBUTTONDOWN), WM_LBUTTONDOWN);
        assert!(!panels.double_click);
        assert_eq!(panels.pointer_message(WM_RBUTTONDBLCLK), WM_RBUTTONDOWN);
        assert_eq!(panels.pointer_message(WM_MBUTTONDBLCLK), WM_MBUTTONDOWN);
    }

    #[test]
    fn page_button_release_requires_the_same_control_and_action() {
        use crate::usage_view::Action;
        let mut panels = Panels::default();
        panels.pressed_button = Some(PageButton::Camera);
        assert_eq!(panels.release_button(None), None);
        assert_eq!(panels.release_button(Some(PageButton::Camera)), None);
        panels.pressed_button = Some(PageButton::Usage(0, Action::Settings));
        assert_eq!(
            panels.release_button(Some(PageButton::Usage(0, Action::Refresh))),
            None
        );
        panels.pressed_button = Some(PageButton::Usage(1, Action::Refresh));
        assert_eq!(
            panels.release_button(Some(PageButton::Usage(0, Action::Refresh))),
            None
        );
        panels.pressed_button = Some(PageButton::Camera);
        assert_eq!(
            panels.release_button(Some(PageButton::Camera)),
            Some(PageButton::Camera)
        );
    }

    #[test]
    fn timer_focus_rectangles_resolve_to_the_same_controls_as_pointer_hits() {
        for &(control, [x, y, width, height], _) in &TIMER_BUTTONS {
            assert_eq!(Control::at(x + width / 2.0, y + height / 2.0), control);
        }
        assert_eq!(timer_button_count(true), 3);
        assert_eq!(timer_button_count(false), TIMER_BUTTONS.len());
    }

    #[test]
    fn startup_releases_input_and_hold_when_motion_is_disabled() -> Result<()> {
        let settings = NotchSettings {
            enable_hello_greeting: true,
            ..Default::default()
        };
        let mut startup = Some(Startup::new(&settings)?);
        let mut hold_until = 0.0;
        finish_startup(&mut startup, &mut hold_until, 1200.0, false);
        assert!(startup.as_ref().is_some_and(|start| start.blocked(1200.0)));
        finish_startup(&mut startup, &mut hold_until, 1300.0, true);
        assert!(startup.is_none());
        assert_eq!(hold_until, 4300.0);
        finish_startup(&mut startup, &mut hold_until, 1500.0, true);
        assert_eq!(hold_until, 4300.0);
        Ok(())
    }

    #[test]
    fn volume_drag_ends_when_the_left_button_is_released_outside_the_window() {
        let mut msg = MSG {
            message: WM_MOUSEMOVE,
            wParam: 1,
            ..Default::default()
        };
        assert!(!ends_volume_drag(&msg));
        msg.wParam = 8;
        assert!(ends_volume_drag(&msg));
        for event in [WM_LBUTTONUP, RELEASE] {
            msg.message = event;
            assert!(ends_volume_drag(&msg));
        }
        msg.message = WM_MOUSEWHEEL;
        assert!(!ends_volume_drag(&msg));
    }

    #[test]
    fn hover_grace_preserves_the_longer_configured_delay() {
        assert_eq!(collapse_due(500.0, 800.0, 100), 850.0);
        assert_eq!(collapse_due(500.0, 800.0, 600), 1100.0);
        assert_eq!(collapse_due(900.0, 800.0, 100), 1000.0);
    }

    #[test]
    fn accessibility_escape_and_nav_cycling_respect_expanded_state() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        assert_eq!(view.target(), NotchView::Compact);
        view.toggle(0.0);
        assert_eq!(view.target(), NotchView::Media);
        let forward = view.navigation.next_tab(view.target(), false);
        assert_ne!(forward, NotchView::Media);
        assert_eq!(view.navigation.next_tab(forward, true), NotchView::Media);
        view.navigate_tab(forward, 100.0);
        assert_eq!(view.target(), forward);
        view.navigate(NotchView::Compact, 200.0);
        assert_eq!(view.target(), NotchView::Compact);
        Ok(())
    }

    fn save_session_unlock_proof(dir: &std::path::Path) -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
            track: "Midnight City".into(),
            artist: "M83".into(),
            is_playing: true,
            ..Default::default()
        });
        view.toggle(0.0);
        let frame = view.frame(1000.0);
        let mut renderer = Renderer::new(120, false)?;
        renderer.draw(&frame, &SYSTEMTIME::default(), &view)?;
        let mut fb = session_unlock::Feedback::default();
        assert!(fb.on_unlock(0.0, false));
        let clip = fb
            .paint(&mut renderer.surface, &frame, (1.25, false, 780.0))
            .ok_or("session unlock clip missing")?;
        assert!(clip.right > clip.left && clip.bottom > clip.top);
        renderer
            .surface
            .save(dir.join("session_unlock_verified.png"))?;
        Ok(())
    }

    fn save_marquee_proof(dir: &std::path::Path) -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
            track: "Symphony No. 9 in D Minor, Op. 125 — Live Philharmonic Studio Recording".into(),
            artist: "Berliner Philharmoniker & Herbert von Karajan — Extended Remaster".into(),
            is_playing: true,
            duration_ticks: 240 * 10_000_000,
            position_ticks: 68 * 10_000_000,
            ..Default::default()
        });
        view.toggle(0.0);
        let _ = view.frame(1000.0);
        let frame = view.frame(2800.0);
        let row = frame.transport.text[0].incoming;
        assert!(row.x < -1.0 && row.fade.0 > 0.0 && row.fade.1 > 0.0);
        let mut renderer = Renderer::new(120, false)?;
        renderer.draw(&frame, &SYSTEMTIME::default(), &view)?;
        renderer.surface.save(dir.join("marquee_verified.png"))?;
        Ok(())
    }

    fn save_clipboard_drop_reorder_proof(dir: &std::path::Path) -> Result<()> {
        use crate::tray::CategoryPress;
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        view.navigate(NotchView::Secondary, 1000.0);
        view.tray.data = crate::compare::sample_cards();
        view.tray.width = 624.0;
        let mut renderer = Renderer::new(120, false)?;
        let frame = view.frame(1800.0);
        renderer.draw(&frame, &SYSTEMTIME::default(), &view)?;
        let slots = renderer.tray.as_ref().unwrap().category_slots.clone();
        let (first, target) = (&slots[0], &slots[2]);
        view.tray.play_drop_feedback(1800.0);
        view.tray.begin_category_press(CategoryPress {
            id: first.id.clone(),
            start: (20.0 + first.x + first.width * 0.5, 54.0),
            grip_x: first.width * 0.5,
            width: first.width,
            height: 28.0,
        });
        assert!(view.tray.try_begin_category_reorder(
            (40.0 + first.x + first.width, 54.0),
            (4.0, 4.0),
            1820.0
        ));
        let dest = (20.0 + target.x + target.width * 0.5, 54.0);
        assert!(view.tray.update_category_reorder(dest, &slots, 1840.0));
        view.tray.step(1950.0, 624.0);
        let frame = view.frame(1950.0);
        renderer.draw(&frame, &SYSTEMTIME::default(), &view)?;
        renderer
            .surface
            .save(dir.join("clipboard_drop_reorder_verified.png"))?;
        Ok(())
    }

    #[test]
    #[ignore = "Generates 120 DPI visual proof PNGs when VNOTCH_VISUAL_PROOF_DIR is set"]
    fn render_phase_c_visual_proofs() -> Result<()> {
        let dir = std::path::PathBuf::from(
            std::env::var_os("VNOTCH_VISUAL_PROOF_DIR")
                .ok_or("Set VNOTCH_VISUAL_PROOF_DIR to export proof PNGs")?,
        );
        std::fs::create_dir_all(&dir)?;
        save_session_unlock_proof(&dir)?;
        save_marquee_proof(&dir)?;
        save_clipboard_drop_reorder_proof(&dir)?;
        Ok(())
    }

    #[test]
    fn integrity_messages_and_cleanup_policies_match_wpf_contracts() {
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        locale.set_language("en");
        let hash = format_integrity_message(&locale, true);
        let source = format_integrity_message(&locale, false);
        assert!(hash.contains(env!("CARGO_PKG_VERSION")));
        assert!(source.contains("https://untrusted.example.invalid/V-Notch.exe"));
        let policies = build_cleanup_policies(
            std::path::Path::new(r"C:\Users\u\AppData\Roaming"),
            std::path::Path::new(r"C:\Users\u\AppData\Local"),
            std::path::Path::new(r"C:\Temp"),
        );
        assert!(policies.iter().any(|p| p.match_kind == 1 && p.directories));
        assert!(policies.iter().any(|p| p.match_kind == 2 && !p.directories));
        assert!(
            policies
                .iter()
                .any(|p| p.exact_names.iter().any(|n| n == "spotlight-chats.enc.tmp"))
        );
        let first_id = crate::translation_models::catalog()
            .next()
            .map_or("", |model| model.id);
        assert!(!first_id.is_empty());
        assert!(policies.iter().any(|p| {
            p.root
                .ends_with(&format!(r"NativePreview\Models\{first_id}"))
                && p.exact_names
                    .iter()
                    .any(|n| n == "verified.txt.install.part")
                && p.exact_names.iter().any(|n| n.ends_with(".install.part"))
        }));
    }

    #[test]
    fn silent_install_exit_code_matches_only_target_job_completion() {
        use vnotch_rust::sys::app_session::AppSessionEvent;
        let events = [
            AppSessionEvent::PrewarmCompleted { language: None },
            AppSessionEvent::InstallFinished {
                job_id: 1,
                succeeded: false,
                outcome: None,
                error: Some("other".into()),
            },
            AppSessionEvent::InstallFinished {
                job_id: 2,
                succeeded: true,
                outcome: None,
                error: None,
            },
        ];
        assert_eq!(silent_install_exit_code(&events, 3), None);
        assert_eq!(silent_install_exit_code(&events, 1), Some(1));
        assert_eq!(silent_install_exit_code(&events, 2), Some(0));
    }

    #[test]
    fn hover_due_stays_armed_while_transition_is_running() {
        let mut due = Some((false, 500.0));
        assert_eq!(take_ready_hover_due(&mut due, true), None);
        assert_eq!(due, Some((false, 500.0)));
        assert_eq!(take_ready_hover_due(&mut due, false), Some((false, 500.0)));
        assert_eq!(due, None);
    }

    #[test]
    fn accessibility_volume_keys_respect_rtl_and_bounds() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            VK_DOWN, VK_END, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_SPACE, VK_UP,
        };
        assert_eq!(
            volume_key_action(VK_LEFT, false),
            Some(VolumeKeyAction::Step(-120))
        );
        assert_eq!(
            volume_key_action(VK_RIGHT, false),
            Some(VolumeKeyAction::Step(120))
        );
        assert_eq!(
            volume_key_action(VK_LEFT, true),
            Some(VolumeKeyAction::Step(120))
        );
        assert_eq!(
            volume_key_action(VK_RIGHT, true),
            Some(VolumeKeyAction::Step(-120))
        );
        assert_eq!(
            volume_key_action(VK_DOWN, true),
            Some(VolumeKeyAction::Step(-120))
        );
        assert_eq!(
            volume_key_action(VK_UP, true),
            Some(VolumeKeyAction::Step(120))
        );
        assert_eq!(
            volume_key_action(VK_NEXT, false),
            Some(VolumeKeyAction::Step(-240))
        );
        assert_eq!(
            volume_key_action(VK_PRIOR, false),
            Some(VolumeKeyAction::Step(240))
        );
        assert_eq!(
            volume_key_action(VK_HOME, false),
            Some(VolumeKeyAction::Absolute(0))
        );
        assert_eq!(
            volume_key_action(VK_END, true),
            Some(VolumeKeyAction::Absolute(100))
        );
        assert_eq!(volume_key_action(VK_SPACE, false), None);
    }

    #[test]
    fn crash_report_path_and_formatting_scrub_secrets_into_logs_dir() {
        let dir = std::env::temp_dir().join(format!("vnotch-crash-hook-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = crash_log_path(&dir, 1_700_000_000);
        assert!(path.ends_with(std::path::Path::new("V-Notch\\logs\\crash-1700000000.log")));
        let report = format_crash_entry(
            "worker-1",
            "failed with sk-proj-SecretToken1234567890",
            "window.rs:10:5",
            12.5,
        );
        let scrubbed =
            vnotch_core::log::crash_reporter::write_crash_report(Some(&path), &report, true);
        assert!(path.is_file());
        assert!(!scrubbed.contains("sk-proj-SecretToken1234567890"));
        assert!(scrubbed.contains("12.5s"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_frame_advances_under_nonzero_interval_and_schedules_when_hidden() {
        let busy = plan_settings_tick(true, MainTickState::Busy);
        assert!(busy.advance_settings && !busy.skip_main_tick);
        let idle = plan_settings_tick(true, MainTickState::Idle);
        assert!(idle.advance_settings && idle.skip_main_tick);
        let off = plan_settings_tick(false, MainTickState::Idle);
        assert!(!off.advance_settings && !off.skip_main_tick);
        let anim = Duration::from_millis(16);
        assert_eq!(choose_base_interval(true, anim, Duration::ZERO), anim);
        assert_eq!(
            choose_base_interval(true, anim, Duration::from_millis(100)),
            anim
        );
        assert_eq!(
            choose_base_interval(false, anim, Duration::from_millis(50)),
            Duration::from_millis(50)
        );
    }

    #[test]
    fn media_title_click_activation_requires_active_expanded_media() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        let open = view.frame(800.0);
        let check = |msg, pb: &crate::media::Playback, pt| {
            should_activate_track_text(msg, &open, pb, (false, pt))
        };
        assert!(!check(WM_LBUTTONDOWN, &view.playback, (180.0, 42.0)));
        view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
            track: "Midnight City".into(),
            ..Default::default()
        });
        assert!(check(WM_LBUTTONDOWN, &view.playback, (180.0, 42.0)));
        assert!(!check(WM_RBUTTONUP, &view.playback, (180.0, 42.0)));
        assert!(!check(WM_LBUTTONDOWN, &view.playback, (180.0, 82.0)));
        Ok(())
    }

    #[test]
    fn spotlight_handoff_fades_blurs_and_expires_after_500ms() {
        let handoff = SpotlightHandoff {
            started: 100.0,
            blur: true,
        };
        assert!(handoff.active(100.0));
        let (a0, b0) = handoff.sample(100.0).unwrap();
        assert!((a0 - 0.3).abs() < 1e-6 && (b0 - 14.0).abs() < 1e-6);
        let (a1, b1) = handoff.sample(325.0).unwrap();
        assert!((a1 - 1.0).abs() < 1e-6 && b1 > 0.0 && b1 < 14.0);
        assert!(handoff.sample(600.0).is_none());
        assert!(!handoff.active(600.0));
        let no_blur = SpotlightHandoff {
            started: 0.0,
            blur: false,
        };
        assert_eq!(no_blur.sample(50.0).unwrap().1, 0.0);
    }

    #[test]
    fn cursor_resolution_handles_drag_wait_ibeam_hand_and_arrow() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        let mut frame = view.frame(800.0);
        let check = |pt, flags| resolve_cursor(&frame, &view, (Some(pt), flags));
        assert_eq!(check((25.0, 14.0), 0), CursorKind::Hand);
        assert_eq!(check((453.0, 14.0), 0), CursorKind::Hand);
        assert_eq!(check((240.0, 14.0), 0), CursorKind::Arrow);
        assert_eq!(check((25.0, 14.0), CURSOR_FLAG_DRAG), CursorKind::SizeWe);
        assert_eq!(check((25.0, 14.0), CURSOR_FLAG_QUOTA), CursorKind::Arrow);
        assert_eq!(check((25.0, 14.0), CURSOR_FLAG_IBEAM), CursorKind::IBeam);
        let mut badge = crate::control_center::UpdateBadge::new(&view.settings);
        badge.installing = true;
        frame.update = Some(badge.sample(&mut frame, 800.0));
        let u = frame.update.unwrap();
        view.update = Some(badge);
        assert_eq!(
            resolve_cursor(&frame, &view, (Some((u.x, u.y)), 0)),
            CursorKind::Wait
        );
        Ok(())
    }

    #[test]
    fn cursor_tracks_visible_controls_instead_of_timer_and_mixer_backgrounds() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.navigate(NotchView::Timer, 0.0);
        let frame = view.frame(1000.0);
        assert!(!expanded_cursor_hand(&frame, &view, (300.0, 95.0)));
        assert!(expanded_cursor_hand(&frame, &view, (104.0, 265.0)));
        view.navigate(NotchView::AudioMixer, 1100.0);
        view.mixer.update(crate::compare::sample_mixer(), 1100.0);
        let frame = view.frame(2000.0);
        assert!(expanded_cursor_hand(&frame, &view, (300.0, 85.0)));
        assert!(!expanded_cursor_hand(&frame, &view, (450.0, 85.0)));
        Ok(())
    }

    #[test]
    fn media_cursor_and_keyboard_slots_match_wpf_for_empty_live_and_seekable_playback() -> Result<()>
    {
        use vnotch_core::media::progress::TICKS_PER_SECOND;
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        let frame = view.frame(800.0);
        let cursor = |view: &MainView, pt| resolve_cursor(&frame, view, (Some(pt), 0));
        // Empty playback: seek bar uses Arrow; transport buttons remain interactive Hand controls.
        assert_eq!(cursor(&view, (200.0, 85.0)), CursorKind::Arrow);
        assert_eq!(cursor(&view, (138.0, 122.0)), CursorKind::Hand);
        assert_eq!(cursor(&view, (211.5, 122.0)), CursorKind::Hand);
        assert_eq!(cursor(&view, (285.0, 122.0)), CursorKind::Hand);
        assert_eq!(cursor(&view, (180.0, 42.0)), CursorKind::Arrow);
        assert_eq!(media_action_for_slot(0), Some(TransportAction::Previous));
        assert_eq!(
            media_action_for_slot(1),
            Some(TransportAction::TogglePlayPause)
        );
        assert_eq!(media_action_for_slot(2), Some(TransportAction::Next));
        assert_eq!(media_action_for_slot(3), None);
        // Live stream with duration + seek enabled still rejects seek cursor.
        view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
            track: "Live Broadcast".into(),
            is_playing: true,
            is_indeterminate: true,
            is_seek_enabled: true,
            duration_ticks: 7200 * TICKS_PER_SECOND,
            ..Default::default()
        });
        assert_eq!(cursor(&view, (200.0, 85.0)), CursorKind::Arrow);
        assert_eq!(cursor(&view, (211.5, 122.0)), CursorKind::Hand);
        assert_eq!(cursor(&view, (180.0, 42.0)), CursorKind::Hand);
        // Seekable VOD enables Hand cursor on the progress bar.
        view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
            track: "VOD".into(),
            is_playing: true,
            is_indeterminate: false,
            is_seek_enabled: true,
            duration_ticks: 180 * TICKS_PER_SECOND,
            ..Default::default()
        });
        assert_eq!(cursor(&view, (200.0, 85.0)), CursorKind::Hand);
        // Non-seekable finite track returns to Arrow cursor on the progress bar.
        view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
            track: "Locked VOD".into(),
            is_playing: true,
            is_indeterminate: false,
            is_seek_enabled: false,
            duration_ticks: 180 * TICKS_PER_SECOND,
            ..Default::default()
        });
        assert_eq!(cursor(&view, (200.0, 85.0)), CursorKind::Arrow);
        Ok(())
    }

    #[test]
    fn escape_cancels_active_nav_or_control_drag_first() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        let frame = view.frame(800.0);
        assert!(view.navigation.press((25.0, 14.0), 800.0));
        view.navigation.move_to(40.0, 820.0)?;
        assert!(view.navigation.dragging());
        assert!(view.navigation.cancel_drag(830.0));
        assert!(!view.navigation.dragging());
        assert!(view.controls.press(&view.settings, &frame, (453.0, 14.0)));
        view.controls.move_to(430.0, 840.0);
        assert!(view.controls.dragging());
        assert!(view.controls.cancel_drag(850.0));
        assert!(!view.controls.dragging());
        Ok(())
    }

    fn compact_hover_view(island: bool, track: &str) -> Result<MainView> {
        let mut view = MainView::new(Layout {
            island,
            widget: true,
        })?;
        view.settings.enable_dynamic_island_mode = island;
        view.settings.enable_hover_expand = false;
        view.settings.hover_expand_delay = 250;
        let song = vnotch_rust::sys::m10::MediaSnapshot {
            track: track.into(),
            is_playing: true,
            ..Default::default()
        };
        view.playback.update(song.clone());
        view.music.update(&song, 0.0);
        view.frame(1000.0);
        Ok(view)
    }

    fn step_thumb_timer(
        hover: &mut CompactThumbHover,
        view: &mut MainView,
        cursor: Option<(f64, f64)>,
        (now, flags): (f64, u8),
    ) -> bool {
        let leave_due = view.music.hover_deadline().filter(|&due| now >= due);
        if leave_due.is_some() {
            view.music.defer_thumbnail_hover_leave(now);
        }
        let frame = view.frame(now);
        hover.on_timer(view, (&frame, cursor), (now, leave_due, flags))
    }

    #[test]
    fn compact_thumb_hover_respects_delay_and_hover_expand_setting() -> Result<()> {
        let mut view = compact_hover_view(false, "Delayed Compact Title")?;
        let mut hover = CompactThumbHover::default();
        let f = view.frame(1000.0);
        assert!(!hover.on_pointer(&mut view, (&f, Some((36.0, 15.0))), (1000.0, 0)));
        assert!(!hover.on_pointer(&mut view, (&f, Some((18.0, 29.0))), (1000.0, 0)));
        assert_eq!(hover.enter_deadline(), None);
        assert!(!hover.on_pointer(&mut view, (&f, Some((18.0, 14.0))), (1000.0, 0)));
        assert_eq!(hover.enter_deadline(), Some(1250.0));
        assert!(!step_thumb_timer(
            &mut hover,
            &mut view,
            Some((18.0, 14.0)),
            (1200.0, 0)
        ));
        assert!(!view.music.thumbnail_hovered());
        hover.on_pointer(&mut view, (&f, Some((90.0, 14.0))), (1220.0, 0));
        assert_eq!(hover.enter_deadline(), None);
        assert!(!step_thumb_timer(
            &mut hover,
            &mut view,
            Some((18.0, 14.0)),
            (1250.0, 0)
        ));
        assert!(!view.music.thumbnail_hovered());
        hover.on_pointer(&mut view, (&f, Some((18.0, 14.0))), (1300.0, 0));
        assert_eq!(hover.enter_deadline(), Some(1550.0));
        assert!(step_thumb_timer(
            &mut hover,
            &mut view,
            Some((18.0, 14.0)),
            (1550.0, 0)
        ));
        assert!(view.music.thumbnail_hovered() && view.frame(2100.0).compact_hover.active());
        view.settings.enable_hover_expand = true;
        let active = view.frame(2150.0);
        assert!(hover.on_pointer(&mut view, (&active, Some((18.0, 14.0))), (2150.0, 0)));
        assert!(!view.music.thumbnail_hovered() && hover.enter_deadline().is_none());
        Ok(())
    }

    #[test]
    fn compact_thumb_hover_keeps_title_row_and_debounces_22dip_exit_and_hwnd_leave() -> Result<()> {
        let converted = screen_cursor_to_notch(
            POINT { x: 860, y: 25 },
            POINT { x: 960, y: 0 },
            (200.0, 1.25, true),
        );
        assert!((converted.0 - 20.0).abs() < 1e-6 && (converted.1 - 12.0).abs() < 1e-6);
        let mut view = compact_hover_view(false, "Title Row Hover Retention")?;
        let mut hover = CompactThumbHover::default();
        view.music.set_thumbnail_hovered(true, 1000.0);
        let exp = view.frame(2000.0);
        hover.on_pointer(&mut view, (&exp, Some((140.0, 52.0))), (2000.0, 0));
        assert!(view.music.thumbnail_hovered() && view.music.hover_deadline().is_none());
        assert!(hover.on_pointer(&mut view, (&exp, Some((140.0, 95.0))), (2100.0, 0)));
        assert_eq!(view.music.hover_deadline(), Some(2240.0));
        assert!(hover.on_pointer(&mut view, (&exp, Some((140.0, 80.0))), (2200.0, 0)));
        assert_eq!(view.music.hover_deadline(), None);
        assert!(hover.on_pointer(&mut view, (&exp, None), (2300.0, 0)));
        assert!(!step_thumb_timer(
            &mut hover,
            &mut view,
            Some((140.0, 74.0)),
            (2440.0, 0)
        ));
        assert!(view.music.thumbnail_hovered() && view.music.hover_deadline() == Some(2580.0));
        assert!(step_thumb_timer(
            &mut hover,
            &mut view,
            Some((140.0, 120.0)),
            (2580.0, 0)
        ));
        assert!(!view.music.thumbnail_hovered() && !view.frame(3000.0).compact_hover.active());
        let mut isl = compact_hover_view(true, "Island Full Shell")?;
        isl.music.set_thumbnail_hovered(true, 1000.0);
        let ifrm = isl.frame(2000.0);
        hover.on_pointer(
            &mut isl,
            (&ifrm, Some((ifrm.width - 10.0, 12.0))),
            (2000.0, 0),
        );
        assert!(isl.music.thumbnail_hovered() && isl.music.hover_deadline().is_none());
        Ok(())
    }

    #[test]
    fn compact_thumb_hover_cancels_on_volume_hud_copy_and_page_switch() -> Result<()> {
        let mut view = compact_hover_view(false, "Cancellation Paths")?;
        let mut hover = CompactThumbHover::default();
        let f = view.frame(1000.0);
        hover.on_pointer(&mut view, (&f, Some((18.0, 14.0))), (1000.0, 0));
        assert_eq!(hover.enter_deadline(), Some(1250.0));
        view.volume.drag((64.0, 128.0), false, 1100.0);
        assert!(step_thumb_timer(
            &mut hover,
            &mut view,
            Some((18.0, 14.0)),
            (1250.0, 0)
        ));
        assert!(hover.enter_deadline().is_none() && !view.music.thumbnail_hovered());
        view.volume.dismiss();
        view.music.set_thumbnail_hovered(true, 1400.0);
        assert!(view.frame(2000.0).compact_hover.active());
        view.volume.drag((80.0, 128.0), false, 2050.0);
        let f_vol = view.frame(2050.0);
        assert!(f_vol.compact_hover.width_delta.abs() < 1e-6 && !view.music.thumbnail_hovered());
        assert!(!view.frame(2260.0).compact_hover.active());
        view.volume.dismiss();
        let f2 = view.frame(2500.0);
        hover.on_pointer(&mut view, (&f2, Some((18.0, 14.0))), (2500.0, 0));
        assert!(view.clipboard_peek(2600.0));
        assert!(step_thumb_timer(
            &mut hover,
            &mut view,
            Some((18.0, 14.0)),
            (2750.0, 0)
        ));
        assert!(hover.enter_deadline().is_none() && !view.music.thumbnail_hovered());
        let f3 = view.frame(5000.0);
        hover.on_pointer(&mut view, (&f3, Some((18.0, 14.0))), (5000.0, 0));
        assert_eq!(hover.enter_deadline(), Some(5250.0));
        view.toggle(5100.0);
        assert!(step_thumb_timer(
            &mut hover,
            &mut view,
            Some((18.0, 14.0)),
            (5100.0, 0)
        ));
        assert!(hover.enter_deadline().is_none() && !view.music.thumbnail_hovered());
        Ok(())
    }

    #[test]
    fn compact_thumb_hover_handles_press_hold_gestures_and_track_change_marquee() -> Result<()> {
        let mut view = compact_hover_view(
            false,
            "An Overflowing Compact Track Title For Integrated Marquee Check",
        )?;
        let mut hover = CompactThumbHover::default();
        let f = view.frame(1000.0);
        hover.on_pointer(
            &mut view,
            (&f, Some((18.0, 14.0))),
            (1000.0, THUMB_BUTTON_HELD),
        );
        assert_eq!(hover.enter_deadline(), None);
        view.music.set_thumbnail_hovered(true, 1000.0);
        let exp = view.frame(2000.0);
        hover.on_pointer(&mut view, (&exp, None), (2000.0, THUMB_GESTURE));
        assert!(view.music.thumbnail_hovered() && view.music.hover_deadline().is_none());
        let mut ui = crate::render::Renderer::new(96, false)?;
        ui.configure(&view.settings);
        ui.draw(&view.frame(3200.0), &SYSTEMTIME::default(), &view)?;
        let before = ui.surface.clone();
        assert!(
            view.music
                .hover_pose_with_marquee(3200.0, false, (320.0, 180.0))
                .marquee_x
                < -1.0
        );
        let mut next = view.playback.snapshot.clone();
        next.track = "Fresh Long Replacement Track Title That Restarts Compact Marquee".into();
        view.playback.update(next.clone());
        view.music.update(&next, 3200.0);
        assert!(
            view.music
                .hover_pose_with_marquee(3250.0, false, (320.0, 180.0))
                .marquee_x
                .abs()
                < 1e-6
        );
        ui.draw(&view.frame(3250.0), &SYSTEMTIME::default(), &view)?;
        let reset = ui.surface.clone();
        assert_ne!(reset, before);
        ui.draw(&view.frame(4900.0), &SYSTEMTIME::default(), &view)?;
        assert_ne!(ui.surface, reset);
        let after = view.frame(4950.0);
        hover.on_pointer(&mut view, (&after, None), (4950.0, 0));
        assert!(step_thumb_timer(&mut hover, &mut view, None, (5090.0, 0)));
        assert!(!view.music.thumbnail_hovered());
        Ok(())
    }

    #[test]
    fn compact_render_hit_and_unlock_lock_align_for_notch_and_island() -> Result<()> {
        let cover = image::RgbaImage::from_pixel(32, 32, image::Rgba([240, 40, 40, 255]));
        let pb = crate::canvas::pixel_bound;
        for island in [false, true] {
            let mut view = compact_hover_view(island, "Aligned Compact Artwork")?;
            view.playback
                .artwork
                .load_with_backdrop(cover.clone(), 0.0)?;
            view.music.set_thumbnail_hovered(true, 1000.0);
            let hovered = view.frame(2500.0);
            let mut ui = crate::render::Renderer::new(96, island)?;
            ui.configure(&view.settings);
            ui.draw(&hovered, &SYSTEMTIME::default(), &view)?;
            let geom = crate::compact_music::compact_geometry(&hovered, island).unwrap();
            let slot = session_unlock::slot_for_frame(&hovered, island).unwrap();
            let (left, top) = (
                (f64::from(crate::render::WIDTH) - hovered.width) * 0.5,
                if island { 8.0 } else { 0.0 },
            );
            let [x, y, w, h] = geom.cover_rect;
            for (a, b) in slot.rect.into_iter().zip([left + x, top + y, w, h]) {
                assert!((a - b).abs() < 1e-6);
            }
            assert!((slot.radius - geom.cover_radius).abs() < 1e-6);
            assert!(crate::media::thumbnail_hit(
                &hovered,
                island,
                (x + 24.0, y + 14.0)
            ));
            assert!(!crate::media::thumbnail_hit(
                &hovered,
                island,
                (x + w + 1.0, y + 14.0)
            ));
            assert!(
                ui.surface
                    .get_pixel(pb(left + x + 24.0), pb(top + y + 14.0))[0]
                    > 180
            );
        }
        Ok(())
    }

    #[test]
    fn calendar_wheel_consumes_tiny_throttled_and_clamped_scrolls_without_flipping_page()
    -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.settings.expanded_widget = "calendar".into();
        view.toggle(0.0);
        let _ = view.frame(1000.0);
        let inside = (150.0, 80.0);
        let step = |view: &mut MainView, delta, now| {
            route_wheel_input(view, (inside, delta), (now, false), true)
        };
        assert_eq!(step(&mut view, -30, 1000.0), (Some(false), false));
        assert_eq!(view.target(), NotchView::Media);
        assert_eq!(step(&mut view, -90, 1010.0), (Some(true), false));
        assert_eq!(step(&mut view, -120, 1030.0), (Some(false), false));
        assert_eq!(view.target(), NotchView::Media);
        assert_eq!(step(&mut view, -120, 1200.0), (Some(true), false));
        assert_eq!(step(&mut view, -240, 1300.0), (Some(true), false));
        assert_eq!(step(&mut view, -120, 1400.0), (Some(false), false));
        assert_eq!(view.target(), NotchView::Media);
        Ok(())
    }

    #[test]
    fn calendar_wheel_respects_island_offset_and_falls_through_outside_or_under_lyrics()
    -> Result<()> {
        let mut view = MainView::new(Layout {
            island: true,
            widget: true,
        })?;
        view.settings.expanded_widget = "calendar".into();
        view.toggle(0.0);
        let _ = view.frame(1000.0);
        assert!(!calendar_wheel_hit((150.0, 36.0), true));
        assert!(calendar_wheel_hit((150.0, 36.0), false));
        assert!(calendar_wheel_hit((150.0, 146.0), true));
        let in_island = route_wheel_input(&mut view, ((150.0, 146.0), -30), (1000.0, false), true);
        assert_eq!(in_island, (Some(false), false));
        assert_eq!(view.target(), NotchView::Media);
        let outside = route_wheel_input(&mut view, ((-40.0, 80.0), -120), (1100.0, false), true);
        assert_eq!(outside, (Some(true), true));
        assert_ne!(view.target(), NotchView::Media);
        view.navigate(NotchView::Media, 1600.0);
        let _ = view.frame(2300.0);
        view.playback.lyrics.set_active_for_test(true);
        let under_lyrics =
            route_wheel_input(&mut view, ((150.0, 80.0), -120), (2400.0, false), true);
        assert_eq!(under_lyrics, (Some(true), true));
        assert_ne!(view.target(), NotchView::Media);
        Ok(())
    }

    #[test]
    fn header_wheel_navigates_above_device_and_tray_menus() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: true,
            widget: true,
        })?;
        view.mixer.update(crate::compare::sample_mixer(), -1000.0);
        view.mixer.press((522.0, 85.0), 0.0);
        assert!(view.mixer.menu.is_some());
        let id = crate::compare::sample_cards().page.cards[0].entry.id;
        view.tray.overlay = crate::tray::Overlay::Menu(id, 40.0, 120.0);
        for owner in [WheelScrollOwner::Mixer, WheelScrollOwner::TraySearch] {
            assert!(allow_wheel_page_flip(
                &view,
                (0.0, 28.0),
                owner,
                (-120, 500.0)
            ));
        }
        for owner in [WheelScrollOwner::Mixer, WheelScrollOwner::TrayContent] {
            assert!(!allow_wheel_page_flip(
                &view,
                (0.0, 120.0),
                owner,
                (-120, 500.0)
            ));
        }
        Ok(())
    }

    #[test]
    fn wheel_page_flip_works_on_mixer_header_and_tray_search_bar_but_scrolls_content() -> Result<()>
    {
        let mut notch = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        let mut island = MainView::new(Layout {
            island: true,
            widget: true,
        })?;
        let flip = |view: &MainView, y, owner, delta| {
            allow_wheel_page_flip(view, (0.0, y), owner, (delta, 1000.0))
        };
        let tray = WheelScrollOwner::TrayContent;
        assert!(flip(&notch, 60.0, WheelScrollOwner::Mixer, -120));
        assert!(!flip(&notch, 110.0, tray, -120));
        notch.tray.data.page.cards.resize(1, Default::default());
        assert!(!flip(&notch, 110.0, tray, 120));
        assert!(!flip(&notch, 20.0, tray, -120));
        assert!(flip(&notch, 20.0, WheelScrollOwner::TraySearch, -120));
        let mut snapshot = crate::compare::sample_mixer();
        for pid in 3..=12 {
            let mut app = snapshot.sessions[0].clone();
            app.process_id = pid;
            snapshot.sessions.push(app);
        }
        notch.mixer.update(snapshot, 0.0);
        for view in [&mut notch, &mut island] {
            view.tray.data.page.cards.resize(6, Default::default());
        }
        for (view, y, owner, expected) in [
            (&notch, 20.0, WheelScrollOwner::Mixer, true),
            (&notch, 60.0, WheelScrollOwner::Mixer, false),
            (&notch, 20.0, WheelScrollOwner::TraySearch, true),
            (&notch, 56.0, tray, false),
            (&notch, 110.0, tray, false),
            (&island, 28.0, WheelScrollOwner::TraySearch, true),
            (&island, 74.0, tray, false),
            (&island, 82.0, tray, false),
        ] {
            assert_eq!(flip(view, y, owner, -120), expected);
        }
        assert!(flip(&notch, 60.0, WheelScrollOwner::Mixer, 120));
        assert!(!flip(&island, 110.0, tray, 120));
        notch.mixer.set_reduced(true);
        assert!(notch.mixer.scroll_by(5000.0, 1000.0));
        assert!(flip(&notch, 60.0, WheelScrollOwner::Mixer, -120));
        assert!(!flip(&notch, 60.0, WheelScrollOwner::Mixer, 120));
        notch.tray.set_motion_mode(true);
        notch.tray.scroll_clamped((56.0, 150.0), 1500.0, 1000.0);
        assert!(!flip(&notch, 56.0, tray, 120));
        notch.tray.scroll_clamped((110.0, 5000.0), 0.0, 1000.0);
        assert!(!flip(&notch, 110.0, tray, -120));
        assert!(!flip(&notch, 110.0, tray, 120));
        Ok(())
    }

    fn sync_test_worker(
        slot: &mut Option<usize>,
        view: &MainView,
        hidden: bool,
        starts: &mut usize,
    ) -> Result<()> {
        sync_system_worker(slot, view, hidden, || {
            *starts += 1;
            Ok(*starts)
        })
    }

    #[test]
    fn sync_system_worker_stops_when_hidden_or_lyrics_active_and_restarts() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        let (mut worker, mut starts) = (None, 0);
        view.settings.expanded_widget = "sysmon".into();
        sync_test_worker(&mut worker, &view, false, &mut starts)?;
        assert_eq!((worker, starts), (None, 0));
        view.toggle(0.0);
        sync_test_worker(&mut worker, &view, false, &mut starts)?;
        sync_test_worker(&mut worker, &view, false, &mut starts)?;
        assert_eq!((worker, starts), (Some(1), 1));
        sync_test_worker(&mut worker, &view, true, &mut starts)?;
        assert_eq!(worker, None);
        sync_test_worker(&mut worker, &view, false, &mut starts)?;
        assert_eq!((worker, starts), (Some(2), 2));
        view.playback.lyrics.set_active_for_test(true);
        sync_test_worker(&mut worker, &view, false, &mut starts)?;
        assert_eq!(worker, None);
        view.playback.lyrics.set_active_for_test(false);
        sync_test_worker(&mut worker, &view, false, &mut starts)?;
        assert_eq!((worker, starts), (Some(3), 3));
        view.navigate(NotchView::AiUsage, 100.0);
        sync_test_worker(&mut worker, &view, false, &mut starts)?;
        assert_eq!(worker, None);
        Ok(())
    }

    fn usage_test_view() -> Result<MainView> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.settings.enable_ai_usage_monitoring = true;
        view.settings.allow_online_ai = true;
        view.settings.enable_local_only_mode = false;
        view.navigate(NotchView::AiUsage, 0.0);
        Ok(view)
    }

    #[test]
    fn usage_keyboard_activation_and_busy_feedback_follow_provider_across_reorder() -> Result<()> {
        use crate::usage_view::{Action, motion_reduced};
        let center = |[x, y, w, h]: crate::canvas::Rect| (x + w * 0.5, y + h * 0.5);
        let mut view = usage_test_view()?;
        let mut renderer = Renderer::new(96, false)?;
        renderer.configure(&view.settings);
        renderer.draw(&view.frame(1000.0), &SYSTEMTIME::default(), &view)?;
        assert_eq!(
            resolve_usage_keyboard_button(&renderer, 0),
            Some(PageButton::Usage(0, Action::Refresh))
        );
        assert_eq!(
            resolve_usage_keyboard_button(&renderer, 2),
            Some(PageButton::Usage(2, Action::Refresh))
        );
        let reduced = motion_reduced(false, &view.settings);
        view.usage_motion.press(0, 1000.0, reduced);
        view.usage_motion.set_busy(true, (1000.0, reduced));
        view.settings.ai_usage_claude_first = true;
        renderer.configure(&view.settings);
        renderer.draw(&view.frame(1100.0), &SYSTEMTIME::default(), &view)?;
        assert_eq!(
            resolve_usage_keyboard_button(&renderer, 0),
            Some(PageButton::Usage(2, Action::Refresh))
        );
        assert_eq!(
            resolve_usage_keyboard_button(&renderer, 2),
            Some(PageButton::Usage(0, Action::Refresh))
        );
        let claude_pt = center(renderer.usage_buttons()[0].0);
        let codex_pt = center(renderer.usage_buttons()[2].0);
        assert_eq!(
            renderer.usage_hit_index(claude_pt),
            Some((2, Action::Refresh))
        );
        assert_eq!(renderer.usage_hit_index(codex_pt), None);
        view.usage_motion.set_busy(false, (1200.0, reduced));
        renderer.draw(&view.frame(1200.0), &SYSTEMTIME::default(), &view)?;
        assert_eq!(
            renderer.usage_hit_index(codex_pt),
            Some((0, Action::Refresh))
        );
        Ok(())
    }

    #[test]
    fn usage_motion_intensity_zero_matches_reduced_motion_and_snaps_active_state() -> Result<()> {
        use crate::usage_view::motion_reduced;
        let mut view = usage_test_view()?;
        let active_reduced = motion_reduced(false, &view.settings);
        assert!(!active_reduced);
        view.usage_motion.press(0, 1000.0, active_reduced);
        view.usage_motion.set_busy(true, (1000.0, active_reduced));
        assert!(view.usage_motion.animating(1100.0));
        view.settings.ai_usage_motion_intensity = 0;
        let reduced = motion_reduced(false, &view.settings);
        assert!(reduced);
        view.usage_motion.trigger_compact_reveal(1150.0, reduced);
        view.usage_motion.hover(Some(2), 1150.0, reduced);
        view.usage_motion.press(2, 1150.0, reduced);
        view.usage_motion.set_busy(true, (1150.0, reduced));
        let snapped = view.usage_motion.pose(1160.0);
        assert!(!view.usage_motion.animating(1160.0));
        assert!(snapped.compact_reveal.is_none());
        assert!(snapped.refresh_angle.abs() < 1e-6);
        assert!((snapped.hover[2] - 1.0).abs() < 1e-6);
        assert!((snapped.scale[2] - 1.0).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn tooltip_delay_fade_clamp_and_antialiased_alpha_match_spec() -> Result<()> {
        let mut tip = Tooltip::default();
        tip.hover(
            Some((1, "Brightness unavailable".into(), POINT { x: 400, y: 120 })),
            100.0,
        );
        assert_eq!(tip.deadline(), Some(500.0));
        assert!(!tip.due_now(499.0) && tip.due_now(500.0));
        let work = RECT {
            left: 0,
            top: 0,
            right: 500,
            bottom: 300,
        };
        let clamped = clamp_tooltip_origin(
            POINT { x: 495, y: 290 },
            SIZE { cx: 120, cy: 26 },
            1.0,
            work,
        );
        assert_eq!(clamped.x, 374);
        assert_eq!(clamped.y, 254);
        let (image, _) = tip.render_pill(96, 1.0)?;
        assert_eq!(image.get_pixel(0, 0)[3], 0);
        let mut has_aa_corner = false;
        let mut has_text_alpha = false;
        for px in image.pixels() {
            assert!(px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3]);
            has_aa_corner |= px[3] > 0 && px[3] < 235;
            has_text_alpha |= px[3] > 235;
        }
        assert!(has_aa_corner && has_text_alpha);
        assert!(tip.font.is_some());
        // Switching directly to another hovered target keeps the cached DirectWrite font warm.
        tip.hover(
            Some((2, "Other tooltip".into(), POINT { x: 410, y: 120 })),
            200.0,
        );
        assert!(tip.font.is_some());
        // Ending hover via hide_now() releases the cached font immediately.
        tip.hide_now();
        assert!(tip.font.is_none());
        Ok(())
    }

    #[test]
    fn surface_dirty_row_hygiene_skips_zero_tail_and_resizes_tiers_cleanly() -> Result<()> {
        let surface = Surface::allocate_surface((), SIZE { cx: 16, cy: 12 }, 96)?;
        assert_eq!(surface.written_bottom.get(), 0);
        assert!(surface.resized.get());
        let mut image = image::RgbaImage::new(16, 12);
        for x in 0..8 {
            image.put_pixel(x, 2, image::Rgba([10, 20, 30, 255]));
        }
        let full = crate::clock::Clip {
            left: 0,
            top: 0,
            right: 16,
            bottom: 12,
        };
        surface.upload_pixels(&image, full)?;
        // Untouched all-zero rows 3..12 were never dirtied in the fresh zeroed DIB.
        assert_eq!(surface.written_bottom.get(), 3);
        // SAFETY: The surface owns a 16-pixel-wide, top-down 32-bpp bitmap.
        let pixel = || unsafe { surface.pixels.add(2 * 16 * 4).cast::<[u8; 4]>().read() };
        assert_eq!(pixel(), [30, 20, 10, 255]);
        // Clearing row 2 overwrites previously written rows 0..3 cleanly.
        for x in 0..8 {
            image.put_pixel(x, 2, image::Rgba([0, 0, 0, 0]));
        }
        surface.upload_pixels(&image, full)?;
        assert_eq!(pixel(), [0; 4]);
        // Two-tier height calculation preserves compact vs expanded bounds across DPIs.
        for dpi in [96_u32, 120, 144] {
            let scale = f64::from(dpi) / 96.0;
            let full_cy = round_to_i32_ties_even(f64::from(crate::render::HEIGHT) * scale);
            let compact_cy = compact_dib_height(scale, full_cy);
            assert!(compact_cy > 0 && compact_cy < full_cy);
            let compact_frame = Frame {
                height: 36.0,
                ..Default::default()
            };
            assert!(frame_dib_bottom(&compact_frame, true, scale, full_cy) <= compact_cy);
            let expanded_frame = Frame {
                height: 220.0,
                ..Default::default()
            };
            assert!(frame_dib_bottom(&expanded_frame, false, scale, full_cy) > compact_cy);
        }
        // Verify settled compact shrinks DIB back from full_cy even when dirty clip includes
        // a tall previous-frame outline (e.g. final frame after startup greeting or collapse).
        let hwnd = power_win32::create(
            null_mut(),
            POINT::default(),
            w!("VNotchDibTierTest"),
            w!(""),
        )?;
        let res = (|| -> Result<()> {
            let mut main_surface = Surface::new(hwnd, false)?;
            let view = MainView::new(Layout {
                island: false,
                widget: true,
            })?;
            let full_cy = i32::try_from(main_surface.renderer.surface.height())?;
            let compact_cy = compact_dib_height(main_surface.scale, full_cy);
            assert_eq!(main_surface.size.cy, compact_cy);
            // Tall greeting promotes to full_cy.
            let greeting_frame = Frame {
                height: 147.0,
                ..Default::default()
            };
            main_surface.sync_dib_tier((&greeting_frame, &view), true)?;
            assert_eq!(main_surface.size.cy, full_cy);
            // Settled compact frame shrinks back to compact_cy immediately.
            let compact_frame = Frame {
                height: 32.0,
                ..Default::default()
            };
            main_surface.sync_dib_tier((&compact_frame, &view), false)?;
            assert_eq!(main_surface.size.cy, compact_cy);
            assert!(main_surface.resized.get());
            Ok(())
        })();
        // SAFETY: Test owns this hidden popup HWND on the current thread.
        unsafe { DestroyWindow(hwnd) };
        res
    }

    #[test]
    fn active_poll_still_ticks_media_player_on_media_view() {
        assert!(tick_media_on_frame(NotchView::Media, TICK_ACTIVE_POLL));
        assert!(tick_media_on_frame(NotchView::Media, TICK_REPAINT_DUE));
        assert!(tick_media_on_frame(NotchView::Media, TICK_NEEDS_TIMER));
        assert!(!tick_media_on_frame(NotchView::Media, 0));
        assert!(!tick_media_on_frame(NotchView::Compact, TICK_ACTIVE_POLL));
    }

    #[test]
    fn compact_thumbnail_click_blocks_for_paused_active_media_under_gesture_controls() -> Result<()>
    {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.settings.enable_gesture_controls = true;
        assert!(!compact_thumbnail_click_blocked(&view));
        view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
            track: "Paused Track".into(),
            is_playing: false,
            ..Default::default()
        });
        assert!(compact_thumbnail_click_blocked(&view));
        view.settings.enable_gesture_controls = false;
        assert!(!compact_thumbnail_click_blocked(&view));
        Ok(())
    }

    fn test_pointer_msg(host: &Preview, message: u32, (x, y): (f64, f64)) -> MSG {
        let sx = usize::try_from(
            round_to_i32_ties_even(x * host.surface.scale).cast_unsigned() & 0xffff,
        )
        .unwrap();
        let sy = usize::try_from(
            round_to_i32_ties_even(y * host.surface.scale).cast_unsigned() & 0xffff,
        )
        .unwrap();
        MSG {
            hwnd: host.hwnd,
            message,
            lParam: ((sy << 16) | sx).cast_signed(),
            ..Default::default()
        }
    }

    #[test]
    fn coalesce_wheel_delta_sums_matching_modifiers_and_stops_on_mismatch() -> Result<()> {
        let hwnd = power_win32::create(
            null_mut(),
            POINT::default(),
            w!("VNotchWheelCoalesceTest"),
            w!(""),
        )?;
        let pack = |d: i16, m: u16| (usize::from(d.cast_unsigned()) << 16) | usize::from(m);
        let first = MSG {
            hwnd,
            message: WM_MOUSEWHEEL,
            wParam: pack(120, 0),
            ..Default::default()
        };
        // SAFETY: Posts synthetic wheel messages to this test thread's own hidden HWND.
        unsafe {
            assert_ne!(PostMessageW(hwnd, WM_MOUSEWHEEL, pack(120, 0), 0), 0);
            assert_ne!(PostMessageW(hwnd, WM_MOUSEWHEEL, pack(-60, 0), 0), 0);
            assert_ne!(PostMessageW(hwnd, WM_MOUSEWHEEL, pack(-120, 0), 1), 0);
            assert_ne!(PostMessageW(hwnd, WM_MOUSEWHEEL, pack(120, 0x0008), 1), 0);
        }
        assert_eq!(coalesce_wheel_delta(hwnd, &first), 180);
        let mut next = MSG::default();
        // SAFETY: The wheel event at the new pointer position belongs to this test HWND.
        unsafe {
            assert_ne!(
                PeekMessageW(&raw mut next, hwnd, WM_MOUSEWHEEL, WM_MOUSEWHEEL, PM_REMOVE),
                0
            );
        }
        assert_eq!(next.lParam, 1);
        assert_eq!(coalesce_wheel_delta(hwnd, &next), -120);
        // SAFETY: Reads back the mismatched-modifier message left in the queue and destroys HWND.
        unsafe {
            assert_ne!(
                PeekMessageW(&raw mut next, hwnd, WM_MOUSEWHEEL, WM_MOUSEWHEEL, PM_REMOVE),
                0
            );
            assert_eq!(
                (next.wParam & 0xffff, wheel_delta(next.wParam)),
                (0x0008, 120)
            );
            DestroyWindow(hwnd);
        }
        Ok(())
    }

    #[test]
    fn swizzle_rgba_to_bgra_matches_scalar_across_lengths() {
        for len in [0, 1, 3, 4, 7, 8, 15, 16, 33] {
            let src: Vec<[u8; 4]> = (0..len)
                .map(|i| {
                    let b = u8::try_from(i % 251).unwrap();
                    [
                        b,
                        b.wrapping_add(17),
                        b.wrapping_add(53),
                        b.wrapping_add(97),
                    ]
                })
                .collect();
            let mut actual = vec![[0; 4]; len];
            let mut expected = vec![[0; 4]; len];
            swizzle_rgba_to_bgra_row(&src, &mut actual);
            swizzle_rgba_to_bgra_scalar(&src, &mut expected);
            assert_eq!(actual, expected, "mismatch for length {len}");
        }
    }

    fn assert_swizzle_mirrored(src: &[[u8; 4]], w: usize, h: usize) {
        let mut mir = vec![[0_u8; 4]; w * h];
        let partial = crate::clock::Clip {
            left: 3,
            top: 1,
            right: 19,
            bottom: 6,
        };
        let (ml, mr) = (
            u32::try_from(w).unwrap() - partial.right,
            u32::try_from(w).unwrap() - partial.left,
        );
        let _ = swizzle_dirty_rows((src, &mut mir), (w, 0, true), (partial, ml, mr));
        for row in partial.top..partial.bottom {
            let off = row as usize * w;
            let mut row_exp = vec![[0_u8; 4]; (partial.right - partial.left) as usize];
            swizzle_rgba_to_bgra_scalar(
                &src[off + partial.left as usize..off + partial.right as usize],
                &mut row_exp,
            );
            row_exp.reverse();
            assert_eq!(mir[off + ml as usize..off + mr as usize], row_exp);
        }
    }

    #[test]
    fn swizzle_dirty_rows_contiguous_partial_and_mirrored_match_scalar() {
        let (w, h) = (24_usize, 10_usize);
        let mut src = vec![[0_u8; 4]; w * h];
        for row in 0..7 {
            for col in 0..w {
                let v = u8::try_from((row * 29 + col * 7) % 251 + 1).unwrap();
                src[row * w + col] = [v, v.wrapping_add(11), v.wrapping_add(37), 255];
            }
        }
        let mut dst = vec![[0_u8; 4]; w * h];
        let full = crate::clock::Clip {
            left: 0,
            top: 0,
            right: u32::try_from(w).unwrap(),
            bottom: u32::try_from(h).unwrap(),
        };
        let written = swizzle_dirty_rows((&src, &mut dst), (w, 0, false), (full, 0, full.right));
        assert_eq!(written, 7);
        let hot = crate::clock::Clip { bottom: 7, ..full };
        let written2 =
            swizzle_dirty_rows((&src, &mut dst), (w, written, false), (hot, 0, full.right));
        assert_eq!(written2, 7);
        let mut expected = vec![[0_u8; 4]; w * h];
        swizzle_rgba_to_bgra_scalar(&src, &mut expected);
        assert_eq!(dst, expected);
        assert_swizzle_mirrored(&src, w, h);
    }

    #[test]
    fn island_media_point_matches_rendered_seek_bar_centerline() -> Result<()> {
        for island in [false, true] {
            let mut view = MainView::new(Layout {
                island,
                widget: true,
            })?;
            view.navigate(NotchView::Media, 0.0);
            let frame = view.frame(900.0);
            let top = if island { 8.0 } else { 0.0 };
            let island_extra = if island { 3.5 } else { 0.0 };
            let left = (f64::from(crate::render::WIDTH)
                - crate::render::media_content_width(&frame, &view))
                / 2.0
                + frame.media_x;
            let notch_left = (f64::from(crate::render::WIDTH) - frame.width) / 2.0;
            let start = left - notch_left + crate::media::TRACK_LEFT;
            let text_y = frame.content_y + island_extra + frame.playback_y + 24.735;
            let cases = [
                ((start + 78.0, text_y + 57.0), TransportAction::Seek),
                ((start + 16.0, text_y + 93.53), TransportAction::Previous),
                (
                    (start + 89.5, text_y + 93.53),
                    TransportAction::TogglePlayPause,
                ),
                ((start + 163.0, text_y + 93.53), TransportAction::Next),
            ];
            for (notch_pt, expected) in cases {
                let win_y = top + notch_pt.1;
                let local = media_local_point(&frame, &view, (notch_pt.0, win_y - top));
                assert_eq!(crate::media::hit(local), Some(expected));
            }
        }
        Ok(())
    }

    #[test]
    fn tooltip_hide_after_idle_gap_fades_out_smoothly() {
        let mut tip = Tooltip::default();
        tip.hover(
            Some((1, "Copy value".into(), POINT { x: 200, y: 100 })),
            0.0,
        );
        tip.tick(400.0, (96, 1.0, false));
        assert!(tip.shown);
        tip.tick(620.0, (96, 1.0, false));
        assert_eq!(tip.last_alpha, 255);
        assert!(!tip.animating(620.0));
        tip.hide();
        assert!(tip.animating(5620.0));
        tip.tick(5620.0, (96, 1.0, false));
        assert!(tip.shown && tip.last_alpha == 255);
        tip.tick(5695.0, (96, 1.0, false));
        assert!(tip.shown && tip.last_alpha > 0 && tip.last_alpha < 255);
        tip.tick(5775.0, (96, 1.0, false));
        assert!(!tip.shown && tip.last_alpha == 0);
    }

    #[test]
    fn second_tap_does_not_hijack_interactive_media_controls() -> Result<()> {
        let root = std::env::temp_dir().join(format!("VNotch-SecondTap-{}", std::process::id()));
        let (preferences, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
        let mut view = MainView::new(Layout {
            island: true,
            widget: true,
        })?;
        view.settings.enable_gesture_controls = true;
        view.settings.allow_notch_dragging = false;
        view.playback.snapshot.is_playing = true;
        view.playback.snapshot.track = "Track".into();
        let hwnd = power_win32::create(
            null_mut(),
            POINT::default(),
            w!("VNotchSecondTapControlTest"),
            w!(""),
        )?;
        let mut host = create_preview(hwnd, view, preferences, true)?;
        let header = (0.0, 15.0);
        host.pointer_input(&test_pointer_msg(&host, WM_LBUTTONDOWN, header), 20.0, 0)?;
        host.pointer_input(&test_pointer_msg(&host, WM_LBUTTONUP, header), 40.0, 0)?;
        assert_eq!(host.view.target(), NotchView::Media);
        let frame = host.view.frame(200.0);
        let left = (f64::from(crate::render::WIDTH)
            - crate::render::media_content_width(&frame, &host.view))
            / 2.0
            + frame.media_x;
        let play_y = 8.0 + frame.content_y + 3.5 + frame.playback_y + 24.735 + 93.53;
        let play_win = (left + 211.5, play_y);
        host.pointer_input(&test_pointer_msg(&host, WM_LBUTTONDOWN, play_win), 200.0, 0)?;
        assert!(!host.gestures.tracking());
        host.pointer_input(&test_pointer_msg(&host, WM_LBUTTONDOWN, header), 210.0, 0)?;
        assert!(host.gestures.tracking());
        drop(host);
        // SAFETY: This hidden test window belongs to the calling thread.
        unsafe { DestroyWindow(hwnd) };
        let _ = std::fs::remove_dir_all(root);
        Ok(())
    }

    fn assert_media_transport_clicks(island: bool) -> Result<()> {
        let root =
            std::env::temp_dir().join(format!("VNotch-MediaClick-{island}-{}", std::process::id()));
        let (preferences, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
        let mut view = MainView::new(Layout {
            island,
            widget: true,
        })?;
        view.playback.snapshot.track = "Song".into();
        view.playback.snapshot.duration_ticks = 300 * 10_000_000;
        view.playback.snapshot.is_seek_enabled = true;
        view.navigate(NotchView::Media, 0.0);
        let frame = view.frame(900.0);
        let hwnd = power_win32::create(
            null_mut(),
            POINT::default(),
            w!("VNotchMediaClickTest"),
            w!(""),
        )?;
        let mut host = create_preview(hwnd, view, preferences, true)?;
        assert!(!host.reduced_motion);
        assert!(!host.refresh_motion());
        assert!(!host.reduced_motion);
        let (top, extra) = if island { (8.0, 3.5) } else { (0.0, 0.0) };
        let left = (f64::from(crate::render::WIDTH)
            - crate::render::media_content_width(&frame, &host.view))
            / 2.0
            + frame.media_x;
        let y = top + frame.content_y + extra + frame.playback_y + 24.735 + 93.53;
        for (dx, expected, at) in [
            (16.0, TransportAction::Previous, 1000.0),
            (89.5, TransportAction::TogglePlayPause, 1400.0),
            (163.0, TransportAction::Next, 1800.0),
        ] {
            let pt = (left + crate::media::TRACK_LEFT + dx, y);
            host.pointer_input(&test_pointer_msg(&host, WM_LBUTTONDOWN, pt), at, 0)?;
            assert_eq!(host.view.playback.held, Some(expected));
            host.pointer_input(&test_pointer_msg(&host, WM_LBUTTONUP, pt), at + 20.0, 0)?;
            assert_eq!(host.view.playback.held, None);
            assert!(host.view.playback.moving(at + 30.0));
        }
        drop(host);
        // SAFETY: This hidden test window belongs to the calling thread.
        unsafe { DestroyWindow(hwnd) };
        let _ = std::fs::remove_dir_all(root);
        Ok(())
    }

    #[test]
    fn clicking_rendered_media_transport_buttons_fires_commands() -> Result<()> {
        assert_media_transport_clicks(false)?;
        assert_media_transport_clicks(true)
    }

    #[test]
    fn deferred_startup_stages_advance_sequentially_and_ignore_stale_messages() {
        let mut state = DeferredStartup::Stage(0);
        assert_eq!(state.expected_stage(1), None);
        for expected in 0..DEFERRED_STARTUP_STAGES {
            assert_eq!(state.expected_stage(usize::from(expected)), Some(expected));
            assert_eq!(
                state.expected_stage(usize::from(expected) + 1),
                None,
                "stale or future stage must not execute out of order"
            );
            state = DeferredStartup::next_after(expected);
        }
        assert_eq!(state, DeferredStartup::Ready);
        assert_eq!(state.expected_stage(0), None);
    }

    #[test]
    fn expired_post_startup_trim_never_clamps_greeting_clock_to_1ms() -> Result<()> {
        let root = std::env::temp_dir().join(format!("VNotch-TrimSpin-{}", std::process::id()));
        let (preferences, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.settings.auto_animation_fps = true;
        let hwnd = power_win32::create(null_mut(), POINT::default(), w!("VNotchTrimSpin"), w!(""))?;
        let res = (|| -> Result<()> {
            let mut host = create_preview(hwnd, view, preferences, true)?;
            host.clock.refresh = 144;
            host.startup = Some(Startup::new(&host.view.settings)?);
            host.post_startup_trim_at = Some(Instant::now() - Duration::from_millis(50));
            host.frame_start = Instant::now();
            host.schedule(100.0);
            assert_eq!(
                host.clock.scheduled_period(),
                host.clock.animation_period(&host.view.settings)
            );
            assert!(host.clock.scheduled_period() > Duration::from_millis(5));
            assert!(host.tick(100.0, 0)?);
            assert!(
                host.post_startup_trim_at
                    .is_some_and(|due| due > host.frame_start)
            );
            host.startup = None;
            host.post_startup_trim_at = Some(Instant::now() - Duration::from_millis(50));
            let _ = host.tick(7000.0, 0)?;
            assert!(host.post_startup_trim_at.is_none());
            Ok(())
        })();
        // SAFETY: This hidden test window belongs to the calling thread.
        unsafe { DestroyWindow(hwnd) };
        let _ = std::fs::remove_dir_all(root);
        res
    }
}

fn media_local_point(frame: &Frame, view: &MainView, (x, y): (f64, f64)) -> (f64, f64) {
    let dx = (frame.width - crate::render::media_content_width(frame, view)) * 0.5 + frame.media_x;
    let dy = frame.content_y + if view.island { 3.5 } else { 0.0 } + frame.playback_y - 4.0;
    (x - dx, y - dy)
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
    // WM_NCHITTEST queries a specific screen point, even when the cursor has moved.
    let point = unpack(param.cast_unsigned());
    visibility::outside(HIT_AREA.get(), point.x, point.y)
}

fn outside_shell() -> bool {
    let mut cursor = POINT::default();
    let area = HIT_AREA.get();
    // SAFETY: GetCursorPos synchronously writes to the local POINT.
    (unsafe { GetCursorPos(&raw mut cursor) != 0 }) && visibility::outside(area, cursor.x, cursor.y)
}

const THUMB_BLOCKED: u8 = 1;
const THUMB_SUPPRESSED: u8 = 2;
const THUMB_GESTURE: u8 = 4;
const THUMB_BUTTON_HELD: u8 = 8;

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

fn thumb_hover_blocked(view: &MainView, frame: &Frame, now: f64, flags: u8) -> bool {
    frame.page != NotchView::Compact
        || view.running()
        || view.completing()
        || view.settings.enable_hover_expand
        || view.volume.active(now)
        || view.notification.is_some()
        || view.device.is_some()
        || frame.music.is_none()
        || frame.peek.is_some_and(|peek| peek.holding)
        || flags & THUMB_BLOCKED != 0
}

#[derive(Default)]
struct CompactThumbHover {
    enter_due: Option<f64>,
}

impl CompactThumbHover {
    fn enter_deadline(&self) -> Option<f64> {
        self.enter_due
    }

    fn cancel_enter(&mut self) {
        self.enter_due = None;
    }

    fn cancel(&mut self, view: &mut MainView, now: f64) -> bool {
        let had_enter = self.enter_due.take().is_some();
        let had_hover = view.music.thumbnail_hovered() || view.music.hover_deadline().is_some();
        view.music.cancel_thumbnail_hover(now);
        had_enter || had_hover
    }

    fn on_pointer(
        &mut self,
        view: &mut MainView,
        (frame, point): (&Frame, Option<(f64, f64)>),
        (now, flags): (f64, u8),
    ) -> bool {
        if thumb_hover_blocked(view, frame, now, flags) {
            let had_enter = self.enter_due.take().is_some();
            let cancelled = !view.volume.active(now) && self.cancel(view, now);
            return had_enter || cancelled;
        }
        let Some(geom) = crate::compact_music::compact_geometry(frame, view.island) else {
            return self.cancel(view, now);
        };
        if view.music.thumbnail_hovered() {
            self.enter_due = None;
            if flags & THUMB_GESTURE != 0 {
                return false;
            }
            if flags & THUMB_SUPPRESSED != 0 {
                return self.cancel(view, now);
            }
            let keep =
                point.is_some_and(|pt| geom.contains_exit_zone(frame, (view.island, true), pt));
            return view.music.set_thumbnail_hovered(keep, now);
        }
        if flags & (THUMB_SUPPRESSED | THUMB_GESTURE | THUMB_BUTTON_HELD) != 0
            || !point.is_some_and(|pt| crate::media::thumbnail_hit(frame, view.island, pt))
        {
            self.enter_due = None;
            return false;
        }
        let delay = f64::from(view.settings.hover_expand_delay).max(0.0);
        if delay <= 0.0 {
            self.enter_due = None;
            return view.music.set_thumbnail_hovered(true, now);
        }
        self.enter_due.get_or_insert(now + delay);
        false
    }

    fn poll_leave(
        &mut self,
        view: &mut MainView,
        (frame, cursor): (&Frame, Option<(f64, f64)>),
        (now, due, flags): (f64, f64, u8),
    ) -> bool {
        if view.volume.active(now) {
            self.enter_due = None;
            return false;
        }
        if thumb_hover_blocked(view, frame, now, flags) || flags & THUMB_SUPPRESSED != 0 {
            self.enter_due = None;
            view.music.cancel_thumbnail_hover(now);
            return true;
        }
        if flags & THUMB_GESTURE != 0 {
            return false;
        }
        let keep = crate::compact_music::compact_geometry(frame, view.island).is_some_and(|geom| {
            cursor.is_some_and(|pt| geom.contains_exit_zone(frame, (view.island, true), pt))
        });
        if keep {
            return false;
        }
        view.music.finish_thumbnail_hover_leave(due);
        true
    }

    fn on_timer(
        &mut self,
        view: &mut MainView,
        (frame, cursor): (&Frame, Option<(f64, f64)>),
        (now, leave_due, flags): (f64, Option<f64>, u8),
    ) -> bool {
        if let Some(due) = leave_due {
            return self.poll_leave(view, (frame, cursor), (now, due, flags));
        }
        if thumb_hover_blocked(view, frame, now, flags) {
            let had_enter = self.enter_due.take().is_some();
            let cancelled = !view.volume.active(now) && self.cancel(view, now);
            return had_enter || cancelled;
        }
        let Some(due) = self.enter_due else {
            return false;
        };
        if now < due {
            return false;
        }
        self.enter_due = None;
        if flags & (THUMB_SUPPRESSED | THUMB_GESTURE | THUMB_BUTTON_HELD) != 0 {
            return false;
        }
        let inside =
            crate::compact_music::compact_geometry(frame, view.island).is_some_and(|geom| {
                cursor.is_some_and(|pt| geom.contains_exit_zone(frame, (view.island, false), pt))
            });
        inside && view.music.set_thumbnail_hovered(true, now)
    }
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
        WM_SETTINGCHANGE => Some(WM_SETTINGCHANGE),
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
            SetCursor(LoadCursorW(null_mut(), cursor_resource(CURSOR_KIND.get())));
            return Some(1);
        }
        if msg == session_unlock::WM_WTSSESSION_CHANGE {
            if matches!(
                w,
                session_unlock::WTS_SESSION_LOCK | session_unlock::WTS_SESSION_UNLOCK
            ) {
                PostMessageW(hwnd, SESSION_CHANGE, w, 0);
            }
            return Some(0);
        }
        match msg {
            WM_IME_STARTCOMPOSITION => IME_COMPOSING.set(true),
            WM_IME_ENDCOMPOSITION => IME_COMPOSING.set(false),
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
                IME_COMPOSING.set(false);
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
    IME_COMPOSING.set(false);
    CURSOR_KIND.set(CursorKind::Arrow);
    HANDOFF_BLOCKED.set(false);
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
                // Exit the pump first. Hotkeys and clipboard listeners still need
                // a valid owner while the preview and its child windows drop.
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
            WM_NCHITTEST if HANDOFF_BLOCKED.get() || outside_at(l) => {
                return HTTRANSPARENT as isize;
            }
            WM_WINDOWPOSCHANGING => {
                // SAFETY: For this message Windows lends a mutable WINDOWPOS
                // until we return. Keep the popup aligned even without repainting.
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
        // ERROR_ACCESS_DENIED (5) means process DPI awareness was already locked
        // by `<dpiAwareness>PerMonitorV2</dpiAwareness>` in RT_MANIFEST or an earlier call.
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

struct Surface<R = Renderer> {
    renderer: R,
    dc: HDC,
    bitmap: HBITMAP,
    previous: HBITMAP,
    pixels: *mut u8,
    size: SIZE,
    written_bottom: Cell<u32>,
    resized: Cell<bool>,
    mirror_x: bool,
    scale: f64,
}

#[inline]
fn row_is_zero(row: &[[u8; 4]]) -> bool {
    row.iter().all(|px| *px == [0; 4])
}

fn compact_dib_height(scale: f64, full_cy: i32) -> i32 {
    round_to_i32_ties_even((128.0 * scale).ceil()).clamp(1, full_cy)
}

fn frame_dib_bottom(frame: &Frame, island: bool, scale: f64, full_cy: i32) -> i32 {
    let top = if island { 8.0 } else { 0.0 };
    // Covers island inset, frame height, bounce stretch, and max glass/plain shadow spread.
    let dip_bottom = top + frame.height + 48.0;
    round_to_i32_ties_even((dip_bottom * scale).ceil()).clamp(1, full_cy)
}

fn swizzle_rgba_to_bgra_scalar(src: &[[u8; 4]], dst: &mut [[u8; 4]]) {
    for (s, d) in src.iter().zip(dst.iter_mut()) {
        *d = [s[2], s[1], s[0], s[3]];
    }
}

#[cfg(all(any(target_arch = "x86", target_arch = "x86_64"), not(miri)))]
#[allow(
    clippy::cast_ptr_alignment,
    reason = "_mm_loadu_si128 and _mm_storeu_si128 accept unaligned pointers"
)]
#[target_feature(enable = "ssse3")]
unsafe fn swizzle_rgba_to_bgra_ssse3(src: &[[u8; 4]], dst: &mut [[u8; 4]]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::{
        __m128i, _mm_loadu_si128, _mm_setr_epi8, _mm_shuffle_epi8, _mm_storeu_si128,
    };
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::{
        __m128i, _mm_loadu_si128, _mm_setr_epi8, _mm_shuffle_epi8, _mm_storeu_si128,
    };
    let mask = _mm_setr_epi8(2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15);
    let chunks = src.len() / 4;
    for i in 0..chunks {
        let offset = i * 4;
        // SAFETY: `offset + 4 <= src.len() == dst.len()`, unaligned 16-byte load/store is valid.
        unsafe {
            let v = _mm_loadu_si128(src.as_ptr().add(offset).cast::<__m128i>());
            _mm_storeu_si128(
                dst.as_mut_ptr().add(offset).cast::<__m128i>(),
                _mm_shuffle_epi8(v, mask),
            );
        }
    }
    swizzle_rgba_to_bgra_scalar(&src[chunks * 4..], &mut dst[chunks * 4..]);
}

#[cfg(all(any(target_arch = "x86", target_arch = "x86_64"), not(miri)))]
#[allow(
    clippy::cast_ptr_alignment,
    reason = "_mm256_loadu_si256 and _mm256_storeu_si256 accept unaligned pointers"
)]
#[target_feature(enable = "avx2")]
unsafe fn swizzle_rgba_to_bgra_avx2(src: &[[u8; 4]], dst: &mut [[u8; 4]]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::{
        __m256i, _mm256_loadu_si256, _mm256_setr_epi8, _mm256_shuffle_epi8, _mm256_storeu_si256,
    };
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::{
        __m256i, _mm256_loadu_si256, _mm256_setr_epi8, _mm256_shuffle_epi8, _mm256_storeu_si256,
    };
    let mask = _mm256_setr_epi8(
        2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15, 2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11,
        14, 13, 12, 15,
    );
    let chunks = src.len() / 8;
    for i in 0..chunks {
        let offset = i * 8;
        // SAFETY: `offset + 8 <= src.len() == dst.len()`, unaligned 32-byte load/store is valid.
        unsafe {
            let v = _mm256_loadu_si256(src.as_ptr().add(offset).cast::<__m256i>());
            _mm256_storeu_si256(
                dst.as_mut_ptr().add(offset).cast::<__m256i>(),
                _mm256_shuffle_epi8(v, mask),
            );
        }
    }
    swizzle_rgba_to_bgra_scalar(&src[chunks * 8..], &mut dst[chunks * 8..]);
}

fn swizzle_rgba_to_bgra_row(src: &[[u8; 4]], dst: &mut [[u8; 4]]) {
    let count = src.len().min(dst.len());
    let (src, dst) = (&src[..count], &mut dst[..count]);
    #[cfg(all(any(target_arch = "x86", target_arch = "x86_64"), not(miri)))]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: Runtime detection verified AVX2 and `src.len() == dst.len()`.
            unsafe { swizzle_rgba_to_bgra_avx2(src, dst) };
            return;
        }
        if is_x86_feature_detected!("ssse3") {
            // SAFETY: Runtime detection verified SSSE3 and `src.len() == dst.len()`.
            unsafe { swizzle_rgba_to_bgra_ssse3(src, dst) };
            return;
        }
    }
    swizzle_rgba_to_bgra_scalar(src, dst);
}

fn swizzle_padded_surface(image: &image::RgbaImage, dst_px: &mut [[u8; 4]], cap_w: usize) {
    let (src_px, _) = image.as_raw().as_chunks::<4>();
    let (w, h) = (image.width() as usize, image.height() as usize);
    for row in 0..h {
        let dst_row = &mut dst_px[row * cap_w..(row + 1) * cap_w];
        swizzle_rgba_to_bgra_row(&src_px[row * w..(row + 1) * w], &mut dst_row[..w]);
        dst_row[w..].fill([0; 4]);
    }
    dst_px[h * cap_w..].fill([0; 4]);
}

fn top_down_dib_info(width: i32, height: i32) -> Result<BITMAPINFO> {
    Ok(BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: u32::try_from(size_of::<BITMAPINFOHEADER>())?,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    })
}

fn swizzle_full_width_rows(
    (source, dest): (&[[u8; 4]], &mut [[u8; 4]]),
    (width, prev_written): (usize, u32),
    clip: super::clock::Clip,
) -> u32 {
    if clip.top >= clip.bottom {
        return prev_written;
    }
    let hot_end = clip.bottom.min(prev_written);
    let mut next_written = prev_written;
    if clip.top < hot_end {
        let start = clip.top as usize * width;
        let end = hot_end as usize * width;
        swizzle_rgba_to_bgra_row(&source[start..end], &mut dest[start..end]);
    }
    for row in hot_end.max(clip.top)..clip.bottom {
        let start = row as usize * width;
        let end = start + width;
        if row_is_zero(&source[start..end]) {
            continue;
        }
        swizzle_rgba_to_bgra_row(&source[start..end], &mut dest[start..end]);
        next_written = next_written.max(row + 1);
    }
    next_written
}

fn swizzle_dirty_rows(
    (source, dest): (&[[u8; 4]], &mut [[u8; 4]]),
    (width, prev_written, mirror_x): (usize, u32, bool),
    (clip, left, right): (super::clock::Clip, u32, u32),
) -> u32 {
    if !mirror_x && clip.left == 0 && clip.right as usize == width {
        return swizzle_full_width_rows((source, dest), (width, prev_written), clip);
    }
    let mut next_written = prev_written;
    for row in clip.top..clip.bottom {
        let offset = row as usize * width;
        let range = offset + clip.left as usize..offset + clip.right as usize;
        // CreateDIBSection starts 100% zero-initialized by Win32; skip writing
        // untouched all-zero bottom rows so cold DIB pages stay unfaulted.
        if row >= prev_written && row_is_zero(&source[range.clone()]) {
            continue;
        }
        let dst_row = &mut dest[offset + left as usize..offset + right as usize];
        swizzle_rgba_to_bgra_row(&source[range], dst_row);
        if mirror_x {
            dst_row.reverse();
        }
        next_written = next_written.max(row + 1);
    }
    next_written
}

impl Surface {
    fn new(hwnd: HWND, island: bool) -> Result<Self> {
        // SAFETY: The calling message loop owns this live window.
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if dpi == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let renderer = Renderer::new(dpi, island)?;
        let scale = f64::from(dpi) / 96.0;
        let full_cy = i32::try_from(renderer.surface.height())?;
        let size = SIZE {
            cx: i32::try_from(renderer.surface.width())?,
            cy: compact_dib_height(scale, full_cy),
        };
        Self::allocate_surface(renderer, size, dpi)
    }
}

impl<R> Surface<R> {
    fn allocate_surface(renderer: R, size: SIZE, dpi: u32) -> Result<Self> {
        let info = top_down_dib_info(size.cx, size.cy)?;
        let mut surface = Self {
            renderer,
            dc: null_mut(),
            bitmap: null_mut(),
            previous: null_mut(),
            pixels: null_mut(),
            size,
            written_bottom: Cell::new(0),
            resized: Cell::new(true),
            mirror_x: false,
            scale: f64::from(dpi) / 96.0,
        };
        surface.allocate(&info)?;
        Ok(surface)
    }

    fn allocate(&mut self, info: &BITMAPINFO) -> io::Result<()> {
        let mut data = null_mut();
        // SAFETY: This memory DC and bitmap have one owner. Drop handles partial
        // initialization and always restores the old object before deletion.
        unsafe {
            self.dc = CreateCompatibleDC(null_mut());
            if self.dc.is_null() {
                return Err(io::Error::last_os_error());
            }
            self.bitmap =
                CreateDIBSection(self.dc, info, DIB_RGB_COLORS, &raw mut data, null_mut(), 0);
            if self.bitmap.is_null() || data.is_null() {
                return Err(io::Error::last_os_error());
            }
            self.pixels = data.cast();
            self.previous = SelectObject(self.dc, self.bitmap);
            if self.previous.is_null() {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    fn upload(
        &mut self,
        get: impl FnOnce(&R) -> (&image::RgbaImage, super::clock::Clip),
    ) -> Result<()> {
        let (image, clip) = get(&self.renderer);
        self.upload_pixels(image, clip)
    }

    fn upload_pixels(&self, image: &image::RgbaImage, clip: super::clock::Clip) -> Result<()> {
        if i32::try_from(image.width())? != self.size.cx
            || i32::try_from(image.height())? != self.size.cy
        {
            return Err("Layered surface size mismatch".into());
        }
        self.upload_rows(image, clip)
    }

    fn upload_rows(&self, image: &image::RgbaImage, clip: super::clock::Clip) -> Result<()> {
        let dib_h = u32::try_from(self.size.cy)?;
        let clamped = super::clock::Clip {
            top: clip.top.min(dib_h),
            bottom: clip.bottom.min(dib_h),
            ..clip
        };
        let (left, right) = if self.mirror_x {
            (image.width() - clamped.right, image.width() - clamped.left)
        } else {
            (clamped.left, clamped.right)
        };
        let width = image.width() as usize;
        let dib_bytes = width
            .checked_mul(usize::try_from(self.size.cy)?)
            .and_then(|n| n.checked_mul(4))
            .ok_or("Layered surface byte overflow")?;
        // SAFETY: allocate created a top-down, 32-bpp DIB of `self.size` pixels.
        // Only the UI thread writes to it, before presenting it.
        let dib = unsafe { std::slice::from_raw_parts_mut(self.pixels, dib_bytes) };
        let (source, _) = image.as_raw().as_chunks::<4>();
        let (dest, _) = dib.as_chunks_mut::<4>();
        let next_written = swizzle_dirty_rows(
            (source, dest),
            (width, self.written_bottom.get(), self.mirror_x),
            (clamped, left, right),
        );
        self.written_bottom.set(next_written);
        Ok(())
    }

    fn upload_subrect(&self, image: &image::RgbaImage) -> Result<()> {
        let img_w = i32::try_from(image.width())?;
        let img_h = i32::try_from(image.height())?;
        if img_w > self.size.cx || img_h > self.size.cy {
            return Err("Layered surface size mismatch".into());
        }
        if img_w == self.size.cx && img_h == self.size.cy {
            let clip = super::clock::Clip {
                left: 0,
                top: 0,
                right: image.width(),
                bottom: image.height(),
            };
            return self.upload_pixels(image, clip);
        }
        let cap_w = usize::try_from(self.size.cx)?;
        let bytes = cap_w
            .checked_mul(usize::try_from(self.size.cy)?)
            .and_then(|n| n.checked_mul(4))
            .ok_or("Layered surface byte overflow")?;
        // SAFETY: allocate created a top-down 32-bpp DIB of `self.size` pixels;
        // only the UI thread writes to it before presenting.
        let dib = unsafe { std::slice::from_raw_parts_mut(self.pixels, bytes) };
        swizzle_padded_surface(image, dib.as_chunks_mut::<4>().0, cap_w);
        self.written_bottom.set(u32::try_from(self.size.cy)?);
        Ok(())
    }

    fn show_at(&self, hwnd: HWND, position: POINT, opacity: u8) -> Result<()> {
        self.show_frame_at(hwnd, (position, self.size), opacity)
    }

    fn show_frame_at(
        &self,
        hwnd: HWND,
        (position, size): (POINT, SIZE),
        opacity: u8,
    ) -> Result<()> {
        let blend = BLENDFUNCTION {
            SourceConstantAlpha: opacity,
            AlphaFormat: AC_SRC_ALPHA.to_le_bytes()[0],
            ..Default::default()
        };
        let origin = POINT::default();
        // Indirect presents can leave a surface per frame in DWM on affected drivers (#104).
        // Keep partial uploads in the DIB and present the complete visible frame.
        // SAFETY: The frame fits the selected DIB and all pointers outlive the synchronous call.
        if unsafe {
            UpdateLayeredWindow(
                hwnd,
                null_mut(),
                &raw const position,
                &raw const size,
                self.dc,
                &raw const origin,
                0,
                &raw const blend,
                ULW_ALPHA,
            )
        } == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        self.resized.set(false);
        Ok(())
    }
}

impl Surface {
    fn ensure_dib_height(&mut self, target_cy: i32) -> Result<()> {
        if self.size.cy == target_cy {
            return Ok(());
        }
        let info = top_down_dib_info(self.size.cx, target_cy)?;
        let mut data = null_mut();
        // SAFETY: `self.dc` belongs to this UI thread. We allocate and select the new
        // top-down DIB before deleting the old bitmap so failures leave the old DIB intact.
        unsafe {
            let bitmap = CreateDIBSection(
                self.dc,
                &raw const info,
                DIB_RGB_COLORS,
                &raw mut data,
                null_mut(),
                0,
            );
            if bitmap.is_null() || data.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            if SelectObject(self.dc, bitmap).is_null() {
                DeleteObject(bitmap);
                return Err(io::Error::last_os_error().into());
            }
            DeleteObject(self.bitmap);
            self.bitmap = bitmap;
            self.pixels = data.cast();
        }
        self.size.cy = target_cy;
        self.written_bottom.set(0);
        self.resized.set(true);
        Ok(())
    }

    fn sync_dib_tier(&mut self, (frame, view): (&Frame, &MainView), startup: bool) -> Result<()> {
        let full_h = self.renderer.surface.height();
        let full_cy = i32::try_from(full_h)?;
        let compact_cy = compact_dib_height(self.scale, full_cy);
        let needed_cy = frame_dib_bottom(frame, view.island, self.scale, full_cy);
        let needs_full = frame.page != NotchView::Compact || needed_cy > compact_cy;
        if needs_full {
            self.ensure_dib_height(full_cy)
        } else if !startup
            && view.target() == NotchView::Compact
            && !view.running()
            && frame.notification.is_none()
        {
            self.ensure_dib_height(compact_cy)
        } else {
            Ok(())
        }
    }

    fn upload_main(
        &mut self,
        (frame, view): (&Frame, &MainView),
        clip: super::clock::Clip,
        startup: bool,
    ) -> Result<()> {
        self.sync_dib_tier((frame, view), startup)?;
        let image = &self.renderer.surface;
        if i32::try_from(image.width())? != self.size.cx
            || i32::try_from(image.height())? < self.size.cy
        {
            return Err("Layered surface size mismatch".into());
        }
        let dib_h = u32::try_from(self.size.cy)?;
        let effective_clip = if self.resized.get() {
            super::clock::Clip {
                left: 0,
                top: 0,
                right: image.width(),
                bottom: dib_h,
            }
        } else {
            clip
        };
        self.upload_rows(image, effective_clip)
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

    fn present(&self, hwnd: HWND, center: POINT, opacity: f64) -> Result<()> {
        let position = POINT {
            x: center.x - self.size.cx / 2,
            y: center.y,
        };
        ANCHOR.set(Some(position));
        self.show_at(hwnd, position, super::render::byte(opacity * 255.0))?;
        Ok(())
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

impl<R> Drop for Surface<R> {
    fn drop(&mut self) {
        // SAFETY: Every non-null handle comes from allocate on this thread.
        unsafe {
            if !self.previous.is_null() {
                SelectObject(self.dc, self.previous);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            if !self.dc.is_null() {
                DeleteDC(self.dc);
            }
        }
    }
}

fn format_integrity_message(
    locale: &vnotch_core::i18n::LocaleService,
    hash_mismatch: bool,
) -> String {
    if hash_mismatch {
        locale
            .get("integrity.hashMismatch")
            .replace("{0}", env!("CARGO_PKG_VERSION"))
    } else {
        locale
            .get("integrity.untrustedSource")
            .replace("{0}", "https://untrusted.example.invalid/V-Notch.exe")
    }
}

fn confirm_integrity_alert(
    data: &NotchSettings,
    locale: &vnotch_core::i18n::LocaleService,
    message: &str,
    reduced: bool,
) -> bool {
    let options = crate::dialogs::Options {
        title: locale.get("integrity.warningTitle"),
        confirm: locale.get("integrity.openOfficialRepo"),
        cancel: locale.get("integrity.ignore"),
        danger: true,
        ..Default::default()
    };
    let dialog = crate::dialogs::Confirmation::new(locale, message, options, reduced)
        .with_fps(frame_clock::dialog_fps(data, None));
    let palette = crate::settings_view::dialog_palette(&data.accent_color);
    dialogs_win32::confirm(null_mut(), dialog, palette)
}

fn confirm_download_source(data: &NotchSettings, url: &str, reduced: bool) -> bool {
    let locale = vnotch_core::i18n::LocaleService::new(&[]);
    locale.set_language(&data.language);
    let message = locale.get("integrity.untrustedSource").replace("{0}", url);
    confirm_integrity_alert(data, &locale, &message, reduced)
}

fn silent_install_exit_code(
    events: &[vnotch_rust::sys::app_session::AppSessionEvent],
    target_job: u64,
) -> Option<i32> {
    use vnotch_rust::sys::app_session::AppSessionEvent;
    events.iter().find_map(|event| match event {
        AppSessionEvent::InstallFinished {
            job_id, succeeded, ..
        } if *job_id == target_job => Some(i32::from(!*succeeded)),
        _ => None,
    })
}

fn run_setup_silent(source: String, language: String) -> Result<i32> {
    use vnotch_core::setup::install::SetupInstallOptions;
    use vnotch_rust::sys::app_session::AppSession;

    let directory = vnotch_rust::sys::setup_reg::select_default_install_dir();
    let start_with_windows = crate::setup_backend::utility(&serde_json::json!({
        "operation": "initialStartup",
        "path": directory,
    }))
    .ok()
    .and_then(|v| v.as_bool())
    .unwrap_or(true);
    let handle = AppSession::create(0, 0, None)?;
    let result = (|| -> Result<i32> {
        let session = AppSession::acquire(handle).ok_or("Setup session unavailable")?;
        let job_id = session.start_install_job(SetupInstallOptions {
            source_directory: source,
            install_directory: directory,
            language,
            start_with_windows,
        })?;
        let mut events = Vec::new();
        loop {
            events.clear();
            let _ = session.drain_events(&mut events, 64);
            if let Some(code) = silent_install_exit_code(&events, job_id) {
                return Ok(code);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    })();
    let _ = AppSession::destroy(handle);
    result
}

fn resolve_setup_source(cli_source: Option<String>, exe: &std::path::Path) -> Result<String> {
    match cli_source {
        Some(source) => Ok(source),
        None => exe
            .parent()
            .and_then(std::path::Path::to_str)
            .map(str::to_owned)
            .ok_or_else(|| "Missing setup directory".into()),
    }
}

pub fn run_setup(
    cli: vnotch_core::setup::cli::CliParsedArgs,
    exe: &std::path::Path,
) -> Result<i32> {
    use vnotch_core::security::integrity::check_download_origin;
    use vnotch_core::setup::cli::CliMode;

    enable_monitor_dpi()?;
    let mut data = crate::settings::setup_preferences().unwrap_or_else(|error| {
        crate::media::report(format_args!("Setup preferences: {error}"));
        NotchSettings::default()
    });
    data.language = startup_locale().current_language();
    let installer = cli
        .installer_path
        .as_deref()
        .map_or(exe, std::path::Path::new);
    let reduced = system_reduces_motion();
    if !cli.is_silent
        && let (false, Some(url)) = check_download_origin(installer)
        && !url.trim().is_empty()
        && confirm_download_source(&data, &url, reduced)
    {
        settings_win32::open_link(null_mut(), OFFICIAL_RELEASES_URL);
        return Ok(0);
    }
    let source = resolve_setup_source(cli.setup_source, exe)?;
    if cli.is_silent {
        return run_setup_silent(source, data.language);
    }
    let wizard = crate::setup::Wizard::open(
        source,
        data.language.clone(),
        (cli.mode == CliMode::AutoUpdate, reduced),
    )?;
    dialogs_win32::run_setup(wizard, &data)
}

fn resolve_startup_language(saved: Option<&str>, os_culture: &str) -> String {
    if let Some(lang) = saved
        .map(str::trim)
        .and_then(|value| value.split(['-', '_']).next())
        .filter(|lang| !lang.is_empty())
    {
        return lang.to_ascii_lowercase();
    }
    let primary = os_culture.split(['-', '_']).next().unwrap_or("en");
    let culture = vnotch_core::i18n::resolve_default_culture(primary);
    culture
        .split('-')
        .next()
        .unwrap_or("en")
        .to_ascii_lowercase()
}

fn startup_locale() -> vnotch_core::i18n::LocaleService {
    let saved = crate::settings::profile_path()
        .ok()
        .filter(|dir| dir.join("settings.json").is_file())
        .and_then(|_| {
            crate::settings::setup_preferences()
                .inspect_err(|error| {
                    crate::media::report(format_args!("Startup preferences: {error}"));
                })
                .ok()
        })
        .map(|prefs| prefs.language);
    let os_culture = vnotch_rust::sys::uninstall_ui::get_user_default_ui_language_code();
    let locale = vnotch_core::i18n::LocaleService::new(&[]);
    locale.set_language(&resolve_startup_language(saved.as_deref(), &os_culture));
    locale
}

pub fn already_running() {
    let _ = enable_monitor_dpi();
    let locale = startup_locale();
    dialogs_win32::message(
        null_mut(),
        "V-Notch",
        &locale.get("error.alreadyRunning"),
        windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONINFORMATION,
    );
}

pub fn run_integrity_alert(hash_mismatch: bool) -> Result<()> {
    enable_monitor_dpi()?;
    let data = crate::settings::setup_preferences().unwrap_or_default();
    let locale = startup_locale();
    let message = format_integrity_message(&locale, hash_mismatch);
    if confirm_integrity_alert(&data, &locale, &message, system_reduces_motion()) {
        settings_win32::open_link(null_mut(), OFFICIAL_RELEASES_URL);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UninstallNotice {
    InvalidDir,
    AdminRequired,
}

trait UninstallHost {
    fn launch_standalone(&mut self, dir: &str, silent: bool) -> bool;
    fn valid_install(&mut self, dir: &str) -> bool;
    fn confirm(&mut self) -> bool;
    fn requires_admin_blocked(&mut self, dir: &str) -> bool;
    fn notify(&mut self, notice: UninstallNotice);
    fn run_cleanup_steps(&mut self, dir: &str) -> bool;
    fn schedule_dir_cleanup(&mut self, dir: &str) -> bool;
}

fn execute_uninstall_flow(
    silent: bool,
    install_dir: Option<&str>,
    host: &mut dyn UninstallHost,
) -> i32 {
    let Some(dir) = install_dir else {
        if !silent {
            host.notify(UninstallNotice::InvalidDir);
        }
        return 1;
    };
    if host.launch_standalone(dir, silent) {
        return 0;
    }
    if !host.valid_install(dir) {
        if !silent {
            host.notify(UninstallNotice::InvalidDir);
        }
        return 1;
    }
    if !silent && !host.confirm() {
        return 1;
    }
    if host.requires_admin_blocked(dir) {
        if !silent {
            host.notify(UninstallNotice::AdminRequired);
        }
        return 1;
    }
    if host.run_cleanup_steps(dir) && host.schedule_dir_cleanup(dir) {
        0
    } else {
        2
    }
}

struct Win32UninstallHost {
    locale: vnotch_core::i18n::LocaleService,
}

impl Win32UninstallHost {
    fn execute_steps_native(dir: &str) -> bool {
        use vnotch_rust::abi::{VnOwnedBytes, vn_free_bytes};
        use vnotch_rust::exports::m14::vn_setup_execute_uninstall_steps;
        let Ok(len) = u32::try_from(dir.len()) else {
            return false;
        };
        let mut has_warnings = 0_u8;
        let mut errors = VnOwnedBytes::empty();
        let status = vn_setup_execute_uninstall_steps(
            dir.as_ptr(),
            len,
            &raw mut has_warnings,
            &raw mut errors,
        );
        if !errors.ptr.is_null() {
            let byte_len = usize::try_from(errors.len).unwrap_or(0);
            // SAFETY: `vn_setup_execute_uninstall_steps` returns a uniquely owned UTF-8
            // JSON buffer of `errors.len` bytes released below via `vn_free_bytes`.
            let slice = unsafe { std::slice::from_raw_parts(errors.ptr, byte_len) };
            if has_warnings != 0
                && let Ok(warnings) = serde_json::from_slice::<Vec<String>>(slice)
            {
                for warning in warnings {
                    crate::media::report(format_args!("Uninstall warning: {warning}"));
                }
            }
            let _ = vn_free_bytes(errors.ptr, errors.len);
        }
        status == 0
    }
}

impl UninstallHost for Win32UninstallHost {
    fn launch_standalone(&mut self, dir: &str, silent: bool) -> bool {
        let mode = if silent {
            "uninstallSilent"
        } else {
            "uninstall"
        };
        matches!(
            crate::setup_backend::utility(&serde_json::json!({
                "operation": "launchInstalled",
                "directory": dir,
                "mode": mode,
            })),
            Ok(serde_json::Value::Bool(true))
        )
    }

    fn valid_install(&mut self, dir: &str) -> bool {
        matches!(
            crate::setup_backend::utility(&serde_json::json!({
                "operation": "validInstall",
                "path": dir,
            })),
            Ok(serde_json::Value::Bool(true))
        )
    }

    fn confirm(&mut self) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONQUESTION, MB_YESNO};
        dialogs_win32::message(
            null_mut(),
            &self.locale.get("setup.uninstall.title"),
            &self.locale.get("setup.uninstall.confirm"),
            MB_YESNO | MB_ICONQUESTION,
        ) == IDYES
    }

    fn requires_admin_blocked(&mut self, dir: &str) -> bool {
        use vnotch_core::setup::paths::requires_admin_for_install_path;
        use vnotch_rust::sys::setup_fs::{is_running_as_administrator, query_known_setup_folders};
        let folders = query_known_setup_folders();
        let protected = [
            folders.windows.as_str(),
            folders.program_files.as_str(),
            folders.program_files_x86.as_str(),
            folders.program_data.as_str(),
        ];
        requires_admin_for_install_path(dir, &protected) && !is_running_as_administrator()
    }

    fn notify(&mut self, notice: UninstallNotice) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_ICONINFORMATION};
        let (msg_key, title_key, icon) = match notice {
            UninstallNotice::InvalidDir => (
                "setup.uninstall.invalidDir",
                "setup.uninstall.title",
                MB_ICONERROR,
            ),
            UninstallNotice::AdminRequired => (
                "setup.uninstall.adminRequired",
                "setup.windowTitle",
                MB_ICONINFORMATION,
            ),
        };
        dialogs_win32::message(
            null_mut(),
            &self.locale.get(title_key),
            &self.locale.get(msg_key),
            icon,
        );
    }

    fn run_cleanup_steps(&mut self, dir: &str) -> bool {
        Self::execute_steps_native(dir)
    }

    fn schedule_dir_cleanup(&mut self, dir: &str) -> bool {
        matches!(
            crate::setup_backend::utility(&serde_json::json!({
                "operation": "cleanupSchedule",
                "directory": dir,
                "owner": std::process::id(),
            })),
            Ok(serde_json::Value::Bool(true))
        )
    }
}

pub fn run_uninstall(silent: bool, exe: &std::path::Path) -> i32 {
    use vnotch_core::setup::paths::validate_directory;
    use vnotch_rust::sys::fs::Win32ReparseInspector;
    use vnotch_rust::sys::setup_fs::is_network_drive;

    let _ = enable_monitor_dpi();
    let validated = exe
        .parent()
        .and_then(std::path::Path::to_str)
        .and_then(|dir| validate_directory(dir, &Win32ReparseInspector, &is_network_drive).ok());
    let mut host = Win32UninstallHost {
        locale: startup_locale(),
    };
    execute_uninstall_flow(silent, validated.as_deref(), &mut host)
}

pub fn run_cleanup_worker() -> i32 {
    match vnotch_rust::sys::app_session::run_detached_cleanup_worker() {
        Ok(()) => 0,
        Err(error) => {
            crate::media::report(format_args!("Detached cleanup worker: {error}"));
            2
        }
    }
}

static STARTUP_INSTANT: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
static CRASH_HOOK_INSTALLED: std::sync::OnceLock<()> = std::sync::OnceLock::new();

fn crash_log_path(roaming: &std::path::Path, unix_secs: u64) -> std::path::PathBuf {
    roaming
        .join(vnotch_core::security::paths::DIRECTORY_NAME)
        .join("logs")
        .join(format!("crash-{unix_secs}.log"))
}

fn format_crash_entry(thread: &str, payload: &str, location: &str, uptime_secs: f64) -> String {
    let uptime = vnotch_core::log::crash_reporter::format_duration_seconds(uptime_secs);
    format!(
        "V-Notch v{} crash report\nThread: {thread}\nLocation: {location}\nUptime: {uptime}\nError: {payload}\n",
        env!("CARGO_PKG_VERSION"),
    )
}

fn panic_payload_text(info: &std::panic::PanicHookInfo<'_>) -> String {
    if let Some(msg) = info.payload().downcast_ref::<&str>() {
        (*msg).to_owned()
    } else if let Some(msg) = info.payload().downcast_ref::<String>() {
        msg.clone()
    } else {
        "non-string panic payload".to_owned()
    }
}

fn write_panic_crash_report(info: &std::panic::PanicHookInfo<'_>) {
    use std::time::{SystemTime, UNIX_EPOCH};
    use vnotch_core::log::crash_reporter::write_crash_report;
    let thread = std::thread::current()
        .name()
        .unwrap_or("unnamed")
        .to_owned();
    let location = info
        .location()
        .map_or_else(|| "unknown".to_owned(), ToString::to_string);
    let payload = panic_payload_text(info);
    let uptime = STARTUP_INSTANT
        .get()
        .map_or(0.0, |t| t.elapsed().as_secs_f64());
    let unix_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let roaming = vnotch_rust::sys::setup_fs::query_known_setup_folders().roaming_app_data;
    let path = (!roaming.trim().is_empty())
        .then(|| crash_log_path(std::path::Path::new(&roaming), unix_secs));
    let report = format_crash_entry(&thread, &payload, &location, uptime);
    let scrubbed = write_crash_report(path.as_deref(), &report, true);
    inspector::log_service(
        vnotch_core::perf::PerfHealthLevel::Critical,
        "CRASH",
        scrubbed.lines().next().unwrap_or("Unhandled panic"),
    );
}

pub fn install_crash_reporter() {
    let _ = STARTUP_INSTANT.get_or_init(Instant::now);
    if CRASH_HOOK_INSTALLED.set(()).is_err() {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        write_panic_crash_report(info);
        previous(info);
    }));
}

fn migrate_legacy_local_data_if_present() {
    use vnotch_core::security::paths::{LEGACY_DIRECTORY_NAME, migrate_legacy_local_data};
    use vnotch_rust::sys::fs::Win32ReparseInspector;
    let local = vnotch_rust::sys::setup_fs::query_known_setup_folders().local_app_data;
    if local.trim().is_empty() {
        return;
    }
    let base = std::path::Path::new(&local);
    if !base.join(LEGACY_DIRECTORY_NAME).exists() {
        return;
    }
    if let Err(error) = migrate_legacy_local_data(base, &Win32ReparseInspector) {
        crate::media::report(format_args!("Legacy data migration: {error}"));
    }
}

fn guid_cleanup_policy(
    root: &std::path::Path,
    retention_days: i64,
) -> vnotch_core::setup::cleanup::CleanupPolicySpec {
    const DAY_TICKS: i64 = 864_000_000_000;
    const CAP_256_MB: i64 = 256 * 1024 * 1024;
    vnotch_core::setup::cleanup::CleanupPolicySpec {
        root: root.to_string_lossy().into_owned(),
        directories: true,
        match_kind: 1,
        exact_names: Vec::new(),
        retention_ticks: retention_days * DAY_TICKS,
        max_bytes: CAP_256_MB,
        min_age_ticks: DAY_TICKS,
    }
}

fn exact_cleanup_policy(
    root: &std::path::Path,
    exact_names: Vec<String>,
) -> vnotch_core::setup::cleanup::CleanupPolicySpec {
    const DAY_TICKS: i64 = 864_000_000_000;
    vnotch_core::setup::cleanup::CleanupPolicySpec {
        root: root.to_string_lossy().into_owned(),
        directories: false,
        match_kind: 3,
        exact_names,
        retention_ticks: DAY_TICKS,
        max_bytes: i64::MAX,
        min_age_ticks: DAY_TICKS,
    }
}

fn append_model_part_policies(
    policies: &mut Vec<vnotch_core::setup::cleanup::CleanupPolicySpec>,
    models_root: &std::path::Path,
) {
    for profile in crate::translation_models::catalog() {
        let mut names: Vec<String> = profile
            .assets
            .iter()
            .map(|asset| format!("{}.install.part", asset.name))
            .collect();
        names.push("verified.txt.install.part".to_owned());
        policies.push(exact_cleanup_policy(&models_root.join(profile.id), names));
    }
}

fn append_app_root_cleanup_policies(
    policies: &mut Vec<vnotch_core::setup::cleanup::CleanupPolicySpec>,
    root: &std::path::Path,
) {
    policies.push(exact_cleanup_policy(
        root,
        vec!["spotlight-chats.enc.tmp".to_owned()],
    ));
    append_model_part_policies(policies, &root.join("translation-models"));
    append_model_part_policies(policies, &root.join("NativePreview").join("Models"));
}

fn build_cleanup_policies(
    roaming: &std::path::Path,
    local: &std::path::Path,
    temp: &std::path::Path,
) -> Vec<vnotch_core::setup::cleanup::CleanupPolicySpec> {
    use vnotch_core::security::paths::{DIRECTORY_NAME, LEGACY_DIRECTORY_NAME};
    use vnotch_core::setup::cleanup::CleanupPolicySpec;
    const DAY_TICKS: i64 = 864_000_000_000;
    let local_app = local.join(DIRECTORY_NAME);
    let mut policies = vec![
        guid_cleanup_policy(&temp.join(DIRECTORY_NAME), 7),
        guid_cleanup_policy(&local_app.join("SpotifyWebView2"), 3),
        guid_cleanup_policy(&local_app.join("Clipboard").join("staging"), 3),
        guid_cleanup_policy(
            &local_app.join("Clipboard").join("exports").join("public"),
            3,
        ),
        CleanupPolicySpec {
            root: roaming.join(DIRECTORY_NAME).to_string_lossy().into_owned(),
            directories: false,
            match_kind: 2,
            exact_names: Vec::new(),
            retention_ticks: DAY_TICKS,
            max_bytes: i64::MAX,
            min_age_ticks: DAY_TICKS,
        },
    ];
    append_app_root_cleanup_policies(&mut policies, &local_app);
    append_app_root_cleanup_policies(&mut policies, &local.join(LEGACY_DIRECTORY_NAME));
    policies
}

fn now_windows_filetime() -> i64 {
    const EPOCH_OFFSET_SECS: u64 = 11_644_473_600;
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = i64::try_from(elapsed.as_secs().saturating_add(EPOCH_OFFSET_SECS)).unwrap_or(0);
    let sub = i64::from(elapsed.subsec_nanos() / 100);
    secs.saturating_mul(10_000_000).saturating_add(sub)
}

struct CleanupWorker {
    cancel: tokio::sync::watch::Sender<bool>,
    task: tokio::task::AbortHandle,
}

impl CleanupWorker {
    fn start() -> Option<Self> {
        let rt = vnotch_rust::sys::runtime::shared_tokio_runtime()
            .inspect_err(|error| {
                crate::media::report(format_args!("File cleanup runtime: {error}"));
            })
            .ok()?;
        let (cancel, mut stop) = tokio::sync::watch::channel(false);
        let task = rt
            .spawn(async move {
                let mut delay = Duration::from_secs(30);
                let interval = Duration::from_hours(6);
                loop {
                    tokio::select! {
                        () = tokio::time::sleep(delay) => {}
                        changed = stop.changed() => {
                            if changed.is_err() || *stop.borrow() {
                                return;
                            }
                        }
                    }
                    if *stop.borrow() {
                        return;
                    }
                    let _ = tokio::task::spawn_blocking(run_cleanup_once).await;
                    delay = interval;
                }
            })
            .abort_handle();
        Some(Self { cancel, task })
    }
}

impl Drop for CleanupWorker {
    fn drop(&mut self) {
        let _ = self.cancel.send(true);
        self.task.abort();
    }
}

fn run_cleanup_once() {
    let folders = vnotch_rust::sys::setup_fs::query_known_setup_folders();
    let policies = build_cleanup_policies(
        std::path::Path::new(&folders.roaming_app_data),
        std::path::Path::new(&folders.local_app_data),
        std::path::Path::new(&folders.temp_dir),
    );
    let req = vnotch_core::setup::cleanup::CleanupSweepRequest {
        policies,
        now_file_time: now_windows_filetime(),
        entry_limit: 10_000,
        time_limit_ms: 5_000,
    };
    let (files, bytes) = vnotch_rust::sys::app_file_cleanup::execute_cleanup_sweep(&req);
    if files > 0 {
        inspector::log_service(
            vnotch_core::perf::PerfHealthLevel::Nominal,
            "FILE-CLEANUP",
            &format!("Removed {files} temporary files ({bytes} bytes)."),
        );
    }
}

pub fn run(layout: Layout) -> Result<()> {
    if std::env::var_os("VNOTCH_MAINVIEW_PROBE").is_none() {
        migrate_legacy_local_data_if_present();
    }
    let (preferences, settings) = super::settings::Preferences::open()?;
    let mut settings = settings;
    settings.enable_dynamic_island_mode |= layout.island;
    if !layout.widget {
        "none".clone_into(&mut settings.expanded_widget);
    }
    let mut view = MainView::new(Layout {
        island: layout.island || settings.enable_dynamic_island_mode,
        widget: layout.widget && !settings.expanded_widget.eq_ignore_ascii_case("none"),
    })?;
    view.load_settings(&settings);
    let hwnd = create_window()?;
    let result = message_loop(hwnd, view, preferences);
    crate::sounds::stop();
    // SAFETY: The pump has returned and all HWND-bound registrations have dropped.
    // An external destroy may already have removed the owner.
    unsafe {
        if windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(hwnd) != 0
            && DestroyWindow(hwnd) == 0
        {
            return Err(io::Error::last_os_error().into());
        }
    }
    if result? {
        // All backend workers, preference writes and hotkeys are released on
        // return from message_loop, before the replacement reads the profile.
        std::process::Command::new(std::env::current_exe()?)
            .args(std::env::args_os().skip(1).filter(|arg| arg != "--restart"))
            .arg("--restart")
            .spawn()?;
    }
    Ok(())
}

// The volume worker, page changes and SMTC can all dismiss the HUD before button-up.
pub(crate) struct VolumeCapture(HWND);

impl VolumeCapture {
    pub(crate) fn begin(hwnd: HWND) -> Option<Self> {
        // SAFETY: The pointer event came from this thread's own live HWND.
        unsafe {
            SetCapture(hwnd);
            if GetCapture() == hwnd {
                Some(Self(hwnd))
            } else {
                None
            }
        }
    }
}

impl Drop for VolumeCapture {
    fn drop(&mut self) {
        // SAFETY: Capture is thread-local and could already have moved to another HWND.
        unsafe {
            if GetCapture() == self.0 {
                ReleaseCapture();
            }
        }
    }
}

const TOOLTIP_DELAY_MS: f64 = 400.0;
const TOOLTIP_FADE_IN_MS: f64 = 120.0;
const TOOLTIP_FADE_OUT_MS: f64 = 150.0;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum TooltipFade {
    #[default]
    Idle,
    PendingOut,
    FadingOut,
}

#[derive(Default)]
struct Tooltip {
    hwnd: Option<HWND>,
    surface: Option<(Surface<()>, POINT)>,
    font: Option<(u32, crate::text::Font)>,
    target_id: u32,
    text: String,
    anchor: POINT,
    due: Option<f64>,
    alpha: crate::motion::ValueTween,
    last_now: f64,
    last_alpha: u8,
    shown: bool,
    fade: TooltipFade,
    reduced: bool,
    invisible: bool,
}

impl Drop for Tooltip {
    fn drop(&mut self) {
        if let Some(hwnd) = self.hwnd.take() {
            // SAFETY: Tooltip owns this UI-thread popup HWND.
            unsafe { DestroyWindow(hwnd) };
        }
    }
}

fn clamp_tooltip_origin(anchor: POINT, size: SIZE, scale: f64, work: RECT) -> POINT {
    let margin = round_to_i32_ties_even(6.0 * scale);
    let gap = round_to_i32_ties_even(10.0 * scale);
    let min_x = work.left + margin;
    let max_x = (work.right - margin - size.cx).max(min_x);
    let x = (anchor.x - size.cx / 2).clamp(min_x, max_x);
    let below = anchor.y + gap;
    let min_y = work.top + margin;
    let max_y = (work.bottom - margin - size.cy).max(min_y);
    let y = if below + size.cy > work.bottom - margin {
        (anchor.y - gap - size.cy).clamp(min_y, max_y)
    } else {
        below.clamp(min_y, max_y)
    };
    POINT { x, y }
}

fn paint_pill_fg(
    text: &str,
    font: &mut crate::text::Font,
    (image, clip): (&mut image::RgbaImage, crate::clock::Clip),
    (w_dip, h_dip, scale): (f64, f64, f64),
) -> Result<()> {
    let target = crate::canvas::Target {
        image,
        clip,
        origin: (0.0, 0.0),
        scale,
        opacity: 1.0,
    };
    let mut canvas = crate::canvas::Canvas { target, font };
    crate::menu_motion::draw_curved_rim(
        &mut canvas,
        [0.5, 0.5, w_dip - 1.0, h_dip - 1.0],
        (7.0, 1.0),
        (crate::canvas::WHITE, 0.18),
    );
    canvas.label(text, (w_dip * 0.5, h_dip * 0.5), (11.5, [255; 3]))
}

fn composite_pill_aa(fg: &mut image::RgbaImage, (w_dip, h_dip): (f64, f64), scale: f64) {
    let edges = [0.5, 0.5, w_dip - 0.5, h_dip - 0.5];
    let radius = 7.0_f64.min((w_dip - 1.0) * 0.5).min((h_dip - 1.0) * 0.5);
    for (x, y, px) in fg.enumerate_pixels_mut() {
        let pt = ((f64::from(x) + 0.5) / scale, (f64::from(y) + 0.5) / scale);
        let bg_cov = (0.5 - crate::canvas::rounded_sdf(pt, edges, radius) * scale).clamp(0.0, 1.0);
        let bg_a = 0.92 * bg_cov;
        let fg_a = f64::from(px[0].max(px[1]).max(px[2])) / 255.0;
        let out_a = (fg_a + bg_a * (1.0 - fg_a)).clamp(0.0, 1.0);
        let bg_w = bg_a * (1.0 - fg_a);
        px[0] = super::render::byte(fg_a * 255.0 + bg_w * 24.0);
        px[1] = super::render::byte(fg_a * 255.0 + bg_w * 24.0);
        px[2] = super::render::byte(fg_a * 255.0 + bg_w * 26.0);
        px[3] = super::render::byte(out_a * 255.0);
    }
}

impl Tooltip {
    fn reset_visible(&mut self) {
        self.due = None;
        self.target_id = 0;
        self.fade = TooltipFade::Idle;
        self.last_alpha = 0;
        self.alpha = crate::motion::ValueTween::snap(0.0, crate::motion::Curve::CubicOut);
        self.surface = None;
        if self.shown {
            self.shown = false;
            if let Some(hwnd) = self.hwnd {
                // SAFETY: Tooltip owns this UI-thread popup HWND.
                unsafe { ShowWindow(hwnd, SW_HIDE) };
            }
        }
    }

    fn hide_now(&mut self) {
        self.reset_visible();
        self.font = None;
    }

    fn hide(&mut self) {
        self.due = None;
        self.target_id = 0;
        if !self.shown || self.reduced || self.surface.is_none() {
            self.hide_now();
            return;
        }
        if self.fade == TooltipFade::Idle {
            self.fade = TooltipFade::PendingOut;
        }
    }

    fn hover(&mut self, target: Option<(u32, String, POINT)>, now: f64) {
        self.last_now = now;
        let Some((id, text, anchor)) = target else {
            self.hide();
            return;
        };
        if id == self.target_id && text == self.text && self.fade == TooltipFade::Idle {
            self.anchor = anchor;
            return;
        }
        self.reset_visible();
        self.target_id = id;
        self.text = text;
        self.anchor = anchor;
        self.due = Some(now + TOOLTIP_DELAY_MS);
    }

    fn deadline(&self) -> Option<f64> {
        (!self.shown).then_some(self.due).flatten()
    }

    fn due_now(&self, now: f64) -> bool {
        !self.shown && self.due.is_some_and(|at| now >= at)
    }

    fn animating(&self, now: f64) -> bool {
        self.shown
            && (self.alpha.animating(now)
                || self.fade != TooltipFade::Idle
                || self.last_alpha < 255)
    }

    pub(super) fn apply_invisible(&mut self, enabled: bool) {
        if self.invisible == enabled {
            return;
        }
        self.invisible = enabled;
        if let Some(hwnd) = self.hwnd {
            apply_visibility(hwnd, enabled);
        }
    }

    fn ensure_hwnd(&mut self) -> Option<HWND> {
        if let Some(hwnd) = self.hwnd {
            return Some(hwnd);
        }
        // SAFETY: Predefined STATIC class popup on this UI thread, transparent to input.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TRANSPARENT,
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                GetModuleHandleW(ptr::null()),
                ptr::null(),
            )
        };
        if hwnd.is_null() {
            return None;
        }
        if self.invisible {
            apply_visibility(hwnd, true);
        }
        self.hwnd = Some(hwnd);
        Some(hwnd)
    }

    fn open_pill(&mut self, now: f64, (dpi, scale, reduced): (u32, f64, bool)) {
        self.due = None;
        let Some(hwnd) = self.ensure_hwnd() else {
            return;
        };
        let Ok((surface, pos)) = self.build_surface(dpi, scale) else {
            return;
        };
        self.fade = TooltipFade::Idle;
        let start = if reduced {
            self.alpha = crate::motion::ValueTween::snap(1.0, crate::motion::Curve::CubicOut);
            1.0
        } else {
            self.alpha = crate::motion::ValueTween::snap(0.0, crate::motion::Curve::CubicOut);
            self.alpha.set(1.0, now, TOOLTIP_FADE_IN_MS);
            0.0
        };
        let byte_alpha = super::render::byte(start * 255.0);
        if surface.show_at(hwnd, pos, byte_alpha).is_ok() {
            // SAFETY: UI-thread tooltip popup revealed without activating.
            unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
            self.surface = Some((surface, pos));
            self.last_alpha = byte_alpha;
            self.shown = true;
        }
    }

    fn apply_alpha(&mut self, byte_alpha: u8) {
        if byte_alpha != self.last_alpha
            && let (Some(hwnd), Some((surface, pos))) = (self.hwnd, &self.surface)
            && surface.show_at(hwnd, *pos, byte_alpha).is_ok()
        {
            self.last_alpha = byte_alpha;
        }
    }

    fn tick(&mut self, now: f64, (dpi, scale, reduced): (u32, f64, bool)) {
        self.last_now = now;
        self.reduced = reduced;
        if self.due_now(now) && !self.text.is_empty() {
            self.open_pill(now, (dpi, scale, reduced));
            return;
        }
        if !self.shown {
            return;
        }
        if reduced && self.fade != TooltipFade::Idle {
            self.hide_now();
            return;
        }
        if self.fade == TooltipFade::PendingOut {
            self.fade = TooltipFade::FadingOut;
            self.alpha.set(0.0, now, TOOLTIP_FADE_OUT_MS);
        }
        let alpha = if reduced { 1.0 } else { self.alpha.value(now) };
        let byte_alpha = super::render::byte(alpha * 255.0);
        if self.fade == TooltipFade::FadingOut && byte_alpha == 0 {
            self.hide_now();
            return;
        }
        self.apply_alpha(byte_alpha);
    }

    fn font_mut(&mut self, dpi: u32) -> Result<&mut crate::text::Font> {
        if !matches!(self.font, Some((cached, _)) if cached == dpi) {
            self.font = Some((dpi, crate::text::Font::new(dpi)?));
        }
        self.font
            .as_mut()
            .map(|(_, font)| font)
            .ok_or_else(|| "Tooltip font unavailable".into())
    }

    fn render_pill(
        &mut self,
        dpi: u32,
        scale: f64,
    ) -> Result<(image::RgbaImage, crate::clock::Clip)> {
        let text = self.text.clone();
        let font = self.font_mut(dpi)?;
        let advance = font.label(&text, 11.5)?.advance / scale;
        let (w_dip, h_dip) = ((advance + 18.0).ceil().clamp(40.0, 260.0), 26.0);
        let w = u32::try_from(round_to_i32_ties_even(w_dip * scale).max(8))?;
        let h = u32::try_from(round_to_i32_ties_even(h_dip * scale).max(8))?;
        let mut image = image::RgbaImage::new(w, h);
        let clip = crate::clock::Clip {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        paint_pill_fg(&text, font, (&mut image, clip), (w_dip, h_dip, scale))?;
        composite_pill_aa(&mut image, (w_dip, h_dip), scale);
        Ok((image, clip))
    }

    fn clamped_origin(&self, size: SIZE, scale: f64) -> POINT {
        if let Ok(work) = power_win32::work_area(self.anchor) {
            clamp_tooltip_origin(self.anchor, size, scale, work)
        } else {
            POINT {
                x: self.anchor.x - size.cx / 2,
                y: self.anchor.y + round_to_i32_ties_even(10.0 * scale),
            }
        }
    }

    fn build_surface(&mut self, dpi: u32, scale: f64) -> Result<(Surface<()>, POINT)> {
        let (image, clip) = self.render_pill(dpi, scale)?;
        let size = SIZE {
            cx: i32::try_from(image.width())?,
            cy: i32::try_from(image.height())?,
        };
        let surface = Surface::allocate_surface((), size, dpi)?;
        surface.upload_pixels(&image, clip)?;
        Ok((surface, self.clamped_origin(size, scale)))
    }
}

#[derive(Default)]
struct Panels {
    tray_icon: Option<system_tray_win32::Icon>,
    system_menu: Option<system_tray_win32::Popup>,
    restart_requested: bool,
    keyboard_focus: Option<FocusItem>,
    pressed_button: Option<PageButton>,
    double_click: bool,
    timer_high_surrogate: Option<u16>,
    settings_window: Option<settings_win32::Dialog>,
    inspector: Option<inspector::Inspector>,
    spotlight: Option<spotlight::Spotlight>,
    spotlight_owns_notch: bool,
    spotlight_handoff: Option<SpotlightHandoff>,
    translation: Option<translation_window::Translation>,
    power_menu: Option<power_win32::Popup>,
    tooltip: Tooltip,
    last_now: f64,
    last_usage_minute: Option<i64>,
}

impl Panels {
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
struct Workers {
    usage_refresh: Option<std::thread::JoinHandle<()>>,
    device_watcher: Option<crate::bluetooth_worker::Watcher>,
    battery: Option<crate::battery::Worker>,
    player: Option<Player>,
    spectrum: crate::visualizer::Spectrum,
    system: Option<crate::system_monitor::Worker>,
    weather: Option<(String, WeatherEngineHost)>,
    clock_due: Option<Instant>,
    mixer: Option<Worker>,
    session_unlock: session_unlock::Feedback,
    session_watch: Option<session_unlock::Registration>,
    cleanup: Option<CleanupWorker>,
    glass: Option<crate::glass::worker::Worker>,
    glass_pointer: crate::glass::interaction::Interaction,
    glass_dirty: bool,
}

const DEFERRED_STARTUP_STAGES: u8 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeferredStartup {
    Stage(u8),
    Ready,
}

impl DeferredStartup {
    fn expected_stage(self, wparam: WPARAM) -> Option<u8> {
        match self {
            Self::Stage(stage) if wparam == usize::from(stage) => Some(stage),
            _ => None,
        }
    }

    const fn next_after(stage: u8) -> Self {
        let next = stage.saturating_add(1);
        if next < DEFERRED_STARTUP_STAGES {
            Self::Stage(next)
        } else {
            Self::Ready
        }
    }
}

struct Preview {
    reduced_motion: bool,
    startup: Option<Startup>,
    hold_until: f64,
    panels: Panels,
    preferences: super::settings::Preferences,
    invisible_shortcut: crate::tray_hotkey::Registration,
    updates: update_win32::Session,
    workers: Workers,
    bluetooth: bluetooth_win32::Session,
    display: display_win32::Session,
    network: network_win32::Session,
    visibility: visibility::Visibility,
    desktop_layer: desktop_layer::Layer,
    clicks: visibility::Clicks,
    hover_due: Option<(bool, f64)>,
    thumb_hover: CompactThumbHover,
    hover_grace_until: f64,
    probe: bool,
    deferred_startup: DeferredStartup,
    compact_trimmed: bool,
    post_startup_trim_at: Option<Instant>,
    #[cfg(any(test, feature = "frame-compare"))]
    trace: Option<PresentTrace>,
    hwnd: HWND,
    view: MainView,
    surface: Surface,
    notifications: notification_win32::Session,
    quotas: notification_win32::Quotas,
    monitor_center: POINT,
    display_bounds: Option<crate::devices::Display>,
    notch_drag: Option<placement::Drag>,
    gestures: gestures::Gestures,
    saved_gpu: i32,
    startup_preferences: vnotch_core::settings::RestartCheckEndpoint<'static>,
    clock: frame_clock::FrameClock,
    frame_start: Instant,
    clipboard: tray_win32::Session,
}

#[expect(
    clippy::too_many_lines,
    reason = "Preview struct literal initializes all runtime fields"
)]
fn create_preview(
    hwnd: HWND,
    view: MainView,
    preferences: super::settings::Preferences,
    probe: bool,
) -> Result<Preview> {
    Ok(Preview {
        reduced_motion: reduce_motion(&view),
        startup: None,
        hold_until: 0.0,
        panels: Panels::default(),
        preferences,
        invisible_shortcut: crate::tray_hotkey::Registration::default(),
        updates: update_win32::Session::default(),
        workers: Workers::default(),
        bluetooth: bluetooth_win32::Session::default(),
        display: display_win32::Session::default(),
        network: network_win32::Session::default(),
        visibility: visibility::Visibility::default(),
        desktop_layer: desktop_layer::Layer::default(),
        clicks: visibility::Clicks::default(),
        hover_due: None,
        thumb_hover: CompactThumbHover::default(),
        hover_grace_until: 0.0,
        probe,
        deferred_startup: DeferredStartup::Stage(0),
        compact_trimmed: false,
        post_startup_trim_at: None,
        #[cfg(any(test, feature = "frame-compare"))]
        trace: PresentTrace::from_environment(probe),
        hwnd,
        surface: Surface::new(hwnd, view.island)?,
        notifications: notification_win32::Session::default(),
        quotas: notification_win32::Quotas::default(),
        monitor_center: POINT::default(),
        display_bounds: None,
        notch_drag: None,
        gestures: gestures::Gestures::new()?,
        saved_gpu: crate::settings_editor::effective_gpu(&view.settings),
        startup_preferences: crate::settings_editor::restart_endpoint(&view.settings),
        clock: frame_clock::FrameClock::new()?,
        frame_start: Instant::now(),
        clipboard: tray_win32::Session::default(),
        view,
    })
}

fn stop_session_and_logs(preview: &mut Preview) {
    preview.workers.cleanup = None;
    preview.workers.session_watch = None;
    if !preview.probe {
        inspector::log_service(
            vnotch_core::perf::PerfHealthLevel::Nominal,
            "SYSTEM",
            "Application exit",
        );
        inspector::shutdown_runtime_log();
    }
}

fn shutdown_preview(preview: &mut Preview) {
    preview.deferred_startup = DeferredStartup::Ready;
    preview.post_startup_trim_at = None;
    IME_COMPOSING.set(false);
    CURSOR_KIND.set(CursorKind::Arrow);
    HANDOFF_BLOCKED.set(false);
    preview.panels.tooltip.hide_now();
    stop_session_and_logs(preview);
    preview.visibility.stop(preview.hwnd);
    preview.revoke_ole_drop();
    preview.desktop_layer.stop_watchdog(preview.hwnd);
    preview.cancel_gesture();
    preview.cancel_notch_drag();
    preview.close_system_menu();
    preview.close_status_menus();
    preview.view.camera.reset();
    preview.workers.spectrum.stop();
    preview.pause_glass();
    preview.workers.glass = None;
    if let Some(host) = preview.view.usage.take() {
        host.events().set_target_hwnd(0);
        host.shutdown();
    }
    if let Some(worker) = preview.workers.usage_refresh.take()
        && worker.join().is_err()
    {
        crate::media::report(format_args!("Usage refresh worker stopped unexpectedly"));
    }
    if let Some((_, host)) = preview.workers.weather.take() {
        host.events().set_target_hwnd(0);
    }
    if let Some(host) = preview.panels.spotlight.take()
        && let Err(error) = host.shutdown()
    {
        crate::media::report(format_args!("Spotlight shutdown: {error}"));
    }
}

fn message_loop(
    hwnd: HWND,
    view: MainView,
    preferences: super::settings::Preferences,
) -> Result<bool> {
    IME_COMPOSING.set(false);
    let probe = std::env::var_os("VNOTCH_MAINVIEW_PROBE").is_some();
    let mut preview = create_preview(hwnd, view, preferences, probe)?;
    preview.refresh_motion();
    let result = preview
        .initialize()
        .and_then(|()| pump_messages(&mut preview));
    shutdown_preview(&mut preview);
    result?;
    #[cfg(any(test, feature = "frame-compare"))]
    if let Some(trace) = preview.trace {
        trace.save()?;
    }
    Ok(preview.panels.restart_requested)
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
    fn select_display(&mut self, data: &NotchSettings) {
        let displays = crate::devices::displays();
        self.display_bounds = crate::devices::resolve(&displays, data).cloned();
        if let Some(screen) = &self.display_bounds {
            self.monitor_center = screen.anchor();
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
            self.monitor_center = POINT {
                // SAFETY: The primary display metric is available without an HWND.
                x: unsafe { GetSystemMetrics(SM_CXSCREEN) } / 2,
                y: 0,
            };
            self.clock.display_changed(None);
        }
    }

    fn start_session_and_logs(&mut self, settings: &NotchSettings) {
        if self.workers.session_watch.is_some() {
            return;
        }
        self.workers.session_watch = session_unlock::Registration::register(self.hwnd);
        if self.workers.session_watch.is_none() {
            crate::media::report(format_args!("Session notification registration failed"));
        }
        let roaming = vnotch_rust::sys::setup_fs::query_known_setup_folders().roaming_app_data;
        if !roaming.trim().is_empty() {
            let log_path = std::path::Path::new(&roaming)
                .join(vnotch_core::security::paths::DIRECTORY_NAME)
                .join("logs")
                .join("vnotch-debug.log");
            inspector::start_runtime_log(&log_path, settings.enable_diagnostic_logging);
        }
        inspector::log_service(
            vnotch_core::perf::PerfHealthLevel::Nominal,
            "SYSTEM",
            "Application startup",
        );
    }

    fn finish_desktop_startup(&mut self) {
        self.workers.cleanup = CleanupWorker::start();
        if let Err(error) = self.preferences.record_version(&mut self.view.settings) {
            crate::media::report(format_args!("Recording preview version: {error}"));
        }
        // Schedule one gentle settled trim ~4s after deferred services boot so transient
        // startup allocations are reclaimed without faulting active animations.
        self.post_startup_trim_at = Some(Instant::now() + Duration::from_secs(4));
        self.compact_trimmed = true;
    }

    fn run_deferred_stage_0(&mut self, settings: &NotchSettings) -> Result<()> {
        crate::shell_icon_cache::apply_window_icon(self.hwnd.cast());
        self.view.timer.load_preferences()?;
        self.sync_icon(settings.invisible_mode);
        self.invisible_shortcut
            .configure_invisible((!self.probe).then_some(self.hwnd as i64));
        if !self.probe {
            self.start_session_and_logs(settings);
        }
        Ok(())
    }

    fn run_deferred_stage_1(&mut self, settings: &NotchSettings) {
        self.start_player();
        if self.live_media() && self.workers.device_watcher.is_none() {
            self.workers.device_watcher =
                Some(crate::bluetooth_worker::Watcher::start(self.hwnd as isize));
        }
        self.configure_privacy(settings.enable_privacy_indicators, self.panels.last_now);
        self.configure_notifications(settings.show_system_notifications);
    }

    fn run_deferred_stage_2(&mut self, settings: &NotchSettings) {
        self.clipboard.configure(self.hwnd, settings, self.probe);
        self.register_ole_drop();
        self.configure_weather(settings);
        self.view.sync_usage(self.probe, self.hwnd as isize);
        if !self.probe && QUOTA_MESSAGE.get().is_none() {
            QUOTA_MESSAGE.set(
                vnotch_rust::sys::m05::ai_usage::register_ai_preview_hwnd_v2(self.hwnd as isize),
            );
            if QUOTA_MESSAGE.get().is_none() {
                crate::media::report(format_args!("AI quota preview registration failed"));
            }
        }
    }

    fn run_deferred_stage_3(&mut self, settings: &NotchSettings) -> Result<()> {
        self.desktop_layer.start_watchdog(self.hwnd);
        self.clicks.start(self.hwnd as isize);
        self.configure_translation(settings);
        self.configure_spotlight(settings);
        self.configure_updates(self.panels.last_now, true)?;
        self.sync_inspector();
        self.finish_desktop_startup();
        Ok(())
    }

    fn run_deferred_stage(&mut self, stage: u8, settings: &NotchSettings) -> Result<()> {
        match stage {
            0 => self.run_deferred_stage_0(settings)?,
            1 => self.run_deferred_stage_1(settings),
            2 => self.run_deferred_stage_2(settings),
            3 if !self.probe => self.run_deferred_stage_3(settings)?,
            _ => {}
        }
        Ok(())
    }

    fn run_remaining_deferred_stages(
        &mut self,
        from_stage: u8,
        settings: &NotchSettings,
    ) -> Result<()> {
        for stage in from_stage..DEFERRED_STARTUP_STAGES {
            self.run_deferred_stage(stage, settings)?;
        }
        self.deferred_startup = DeferredStartup::Ready;
        Ok(())
    }

    fn schedule_deferred_stage(&mut self, stage: u8) -> Result<()> {
        if stage >= DEFERRED_STARTUP_STAGES {
            self.deferred_startup = DeferredStartup::Ready;
            return Ok(());
        }
        self.deferred_startup = DeferredStartup::Stage(stage);
        // SAFETY: This UI thread owns `self.hwnd` and processes staged `DEFERRED_STARTUP`.
        if unsafe { PostMessageW(self.hwnd, DEFERRED_STARTUP, usize::from(stage), 0) } == 0 {
            let settings = self.view.settings.clone_clean();
            self.run_remaining_deferred_stages(stage, &settings)?;
        }
        Ok(())
    }

    fn initialize_deferred_services(&mut self, settings: &NotchSettings) -> Result<()> {
        self.run_remaining_deferred_stages(0, settings)
    }

    fn prepare_first_frame(&mut self, settings: &NotchSettings) {
        self.select_display(settings);
        if self.view.settings.invisible_mode {
            apply_visibility(self.hwnd, true);
            self.panels.tooltip.apply_invisible(true);
            self.updates.apply_invisible(true);
        }
        if vnotch_core::platform::is_high_process_priority(&self.view.settings.process_priority) {
            apply_priority(&self.view.settings.process_priority);
        }
        self.surface.renderer.configure(&self.view.settings);
        self.view.mixer.configure(&self.view.settings);
        if !self.probe {
            self.view.enable_live_shimmer(true);
            if !reduce_motion(&self.view) {
                match Startup::new(settings) {
                    Ok(startup) => self.startup = Some(startup),
                    Err(error) => crate::media::report(format_args!("Startup animation: {error}")),
                }
            }
        }
    }

    fn initialize(&mut self) -> Result<()> {
        let settings = self.view.settings.clone_clean();
        self.prepare_first_frame(&settings);
        if self.probe {
            self.deferred_startup = DeferredStartup::Ready;
            self.initialize_deferred_services(&settings)?;
        }
        // Paint and present the compact notch frame first so cold start completes under 100ms,
        // then run non-critical stores, hooks, secondary popups and workers in posted micro-stages.
        self.paint(0.0)?;
        // SAFETY: This thread owns the initialized window and its message queue.
        unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
        self.check_visibility(0)?;
        self.activate_zorder_watchdog();
        if !self.probe {
            self.schedule_deferred_stage(0)?;
            if self.deferred_startup == DeferredStartup::Ready {
                self.schedule(self.panels.last_now);
            }
        }
        Ok(())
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
        // Windows can reject a changed affinity with ERROR_NOT_ENOUGH_MEMORY
        // on an existing layered surface. Restore the full style before the
        // next UpdateLayeredWindow, even if the retry failed.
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

fn finish_startup(startup: &mut Option<Startup>, hold_until: &mut f64, now: f64, reduced: bool) {
    if startup
        .as_ref()
        .is_some_and(|animation| reduced || animation.finished(now))
    {
        *startup = None;
        *hold_until = now + 3000.0;
    }
}

fn reduce_motion(view: &MainView) -> bool {
    system_reduces_motion() || view.battery.reading().is_some_and(|b| b.is_battery_saver)
}

fn system_reduces_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    // Keep unit tests and deterministic probes independent of headless Windows Server SPI defaults.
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

fn on_page_changed(
    preview: &mut Preview,
    previous_page: NotchView,
    elapsed: Duration,
    now: f64,
) -> Result<()> {
    IME_COMPOSING.set(false);
    preview.panels.tooltip.hide();
    if preview.panels.pressed_button.take().is_some() {
        // SAFETY: Only release capture from the page that was just replaced.
        unsafe {
            if GetCapture() == preview.hwnd {
                ReleaseCapture();
            }
        }
    }
    preview.hover_due = None;
    preview.thumb_hover.cancel(&mut preview.view, now);
    if previous_page == NotchView::Compact {
        preview.hover_grace_until = now + 800.0;
        preview.play_cue(vnotch_core::audio::InteractionCue::ToggleOn);
    } else if preview.view.target() == NotchView::Compact {
        preview.play_cue(vnotch_core::audio::InteractionCue::ToggleOff);
    }
    if preview.view.target() != NotchView::Compact {
        preview.promote_for_interaction(i64::try_from(elapsed.as_millis())?);
    }
    if preview.view.target() == NotchView::AiUsage
        || (preview.view.target() == NotchView::Media && preview.view.visible_widget() == "aiusage")
    {
        preview.trigger_usage_compact_reveal(now);
    }
    Ok(())
}

fn after_route(
    preview: &mut Preview,
    (editing, previous_page): (bool, NotchView),
    elapsed: Duration,
) -> Result<()> {
    let now = elapsed.as_secs_f64() * 1000.0;
    preview.sync_tray(now)?;
    if preview.view.target() != previous_page {
        on_page_changed(preview, previous_page, elapsed, now)?;
    }
    if let Some(item) = preview.panels.keyboard_focus {
        let active = match item {
            FocusItem::Completion(_) => {
                preview.view.completing() && !preview.view.completion_actions.exiting()
            }
            FocusItem::PageAction(page, _) => preview.view.target() == page,
            _ => preview.view.target() != NotchView::Compact,
        };
        if !active {
            preview.panels.keyboard_focus = None;
        }
    }
    if preview.view.timer.input().is_none() {
        preview.panels.timer_high_surrogate = None;
    }
    let active = preview.editing();
    if editing != active {
        if !active {
            IME_COMPOSING.set(false);
        }
        preview.focus_editor(active)?;
    }
    preview.paint(now)
}

fn is_layered_window(hwnd: HWND) -> bool {
    if hwnd.is_null() {
        return false;
    }
    // SAFETY: `GetWindowLongPtrW(GWL_EXSTYLE)` safely queries extended style bits of `hwnd`.
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    (ex_style & isize::try_from(WS_EX_LAYERED).unwrap_or(0)) != 0
}

fn coalesce_mouse_move(preview: &Preview, msg: &mut MSG) {
    if msg.message != WM_MOUSEMOVE || (msg.hwnd != preview.hwnd && !is_layered_window(msg.hwnd)) {
        return;
    }
    let mut latest = MSG::default();
    // SAFETY: Drains stale queued WM_MOUSEMOVE events for this layered UI-thread HWND.
    while unsafe {
        PeekMessageW(
            &raw mut latest,
            msg.hwnd,
            WM_MOUSEMOVE,
            WM_MOUSEMOVE,
            PM_REMOVE,
        )
    } != 0
    {
        *msg = latest;
    }
}

fn pump_messages(preview: &mut Preview) -> Result<()> {
    let start = Instant::now();
    let mut msg = MSG::default();
    while preview.clock.next(preview.hwnd, &mut msg)? {
        // A nested message loop can destroy the owner before WM_QUIT is read.
        // SAFETY: The UI thread owns this HWND for its entire lifetime.
        if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(preview.hwnd) } == 0 {
            break;
        }
        preview.frame_start = Instant::now();
        let inspector_was_visible = preview.inspector_visible();
        coalesce_mouse_move(preview, &mut msg);
        if msg.hwnd == preview.hwnd {
            msg.message = preview.panels.pointer_message(msg.message);
        }
        let editing = preview.editing();
        let previous_page = preview.view.target();
        let elapsed = start.elapsed();
        let mut changed = preview.route(&msg, elapsed)?;
        if previous_page == NotchView::Compact && preview.view.target() != NotchView::Compact {
            preview.clicks.opened_at = matches!(
                msg.message,
                WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK
            )
            .then_some(msg.time);
        }
        // Menus and OLE drags can dispatch OUTSIDE_CLICK in a nested loop.
        // Drain any stranded clicks so the next click can post a fresh wake.
        if preview.clicks.pending() {
            changed |= preview.outside_click(elapsed.as_secs_f64() * 1000.0);
        }
        if changed {
            after_route(preview, (editing, previous_page), elapsed)?;
        }
        if inspector_was_visible {
            preview.inspector_turn(preview.frame_start.elapsed());
        }
    }
    Ok(())
}

impl Preview {
    fn active_status_anchor(&self) -> Option<POINT> {
        self.bluetooth
            .anchor()
            .or_else(|| {
                self.panels
                    .power_menu
                    .as_ref()
                    .and_then(power_win32::Popup::anchor)
            })
            .or_else(|| self.network.anchor())
            .or_else(|| self.display.anchor())
    }

    fn dismiss_status_menus(&mut self, now: f64) {
        self.dismiss_bluetooth(now);
        self.dismiss_display(now);
        self.dismiss_power(now);
        self.dismiss_network(now);
    }

    fn close_status_menus(&mut self) {
        self.close_bluetooth();
        self.close_display();
        self.close_power();
        self.close_network();
    }
    fn status_moving(&self) -> bool {
        self.panels
            .system_menu
            .as_ref()
            .is_some_and(system_tray_win32::Popup::moving)
            || self.bluetooth.moving()
            || self.network.moving()
            || self.display.moving()
            || self
                .panels
                .power_menu
                .as_ref()
                .is_some_and(power_win32::Popup::moving)
    }
    fn status_event(&mut self, msg: &MSG, elapsed: Duration) -> Result<Option<bool>> {
        let now = elapsed.as_secs_f64() * 1000.0;
        if let Some(result) = self.system_event(msg, elapsed)? {
            return Ok(Some(result));
        }
        if self.bluetooth.owns(msg.hwnd) {
            return self.bluetooth_event(msg, now).map(Some);
        }
        if self.display.owns(msg.hwnd) {
            return self.display_event(msg, now).map(Some);
        }
        if self.network.owns(msg.hwnd) {
            return self.network_event(msg, now).map(Some);
        }
        if self
            .panels
            .power_menu
            .as_ref()
            .is_some_and(|popup| popup.hwnd == msg.hwnd)
        {
            return self.power_event(msg, now).map(Some);
        }
        Ok(None)
    }
    pub(super) fn play_cue(&self, cue: vnotch_core::audio::InteractionCue) {
        if !self.probe {
            crate::sounds::play(&self.view.settings, cue);
        }
    }

    fn route_settings(&mut self, msg: &MSG, elapsed: Duration) -> Result<bool> {
        let now = elapsed.as_secs_f64() * 1000.0;
        let before_island = self.view.island;
        let redraw = self.settings_event(msg, now)?;
        if redraw {
            if self.usage_reduced() {
                let _ = self.sync_usage_busy(now);
            }
            if !self.probe
                && self.view.island != before_island
                && self.view.target() == NotchView::Compact
                && !self.view.running()
            {
                self.view.begin_island_morph(before_island, now);
            }
            if !self.probe {
                inspector::set_runtime_log_enabled(self.view.settings.enable_diagnostic_logging);
            }
            self.check_visibility(i64::try_from(elapsed.as_millis())?)?;
        } else if self.settings_navigating() {
            self.schedule(now);
        }
        Ok(redraw)
    }

    fn configure_spotlight(&mut self, settings: &NotchSettings) {
        if self.probe {
            return;
        }
        let reduced = self.reduced_motion;
        let result = if let Some(host) = &mut self.panels.spotlight {
            host.apply_settings(settings, reduced)
        } else if settings.enable_spotlight {
            crate::settings::profile_path()
                .and_then(|path| spotlight::Spotlight::new(self.hwnd, path, settings, reduced))
                .map(|host| self.panels.spotlight = Some(host))
        } else {
            Ok(())
        };
        if let Err(error) = result {
            crate::media::report(format_args!("Spotlight settings: {error}"));
        }
    }

    fn notify_history_cleared(&mut self) -> Result<()> {
        while let Some(success) = self
            .panels
            .spotlight
            .as_mut()
            .and_then(spotlight::Spotlight::next_history_clear)
        {
            if let Some(dialog) = &mut self.panels.settings_window {
                dialog.history_cleared(success)?;
            }
        }
        Ok(())
    }

    fn confirm_spotlight(&mut self, session: u64, title: String, message: &str) -> Result<()> {
        let options = crate::dialogs::Options {
            title,
            danger: true,
            ..Default::default()
        };
        let dialog = crate::dialogs::Confirmation::new(
            &self.surface.renderer.locale,
            message,
            options,
            self.reduced_motion,
        )
        .with_fps(frame_clock::dialog_fps(
            &self.view.settings,
            Some(self.clock.refresh),
        ));
        let colors = crate::settings_view::dialog_palette(&self.view.settings.accent_color);
        let confirmed = dialogs_win32::confirm(self.hwnd, dialog, colors);
        self.reset_inspector_turn_after_modal();
        if let Some(host) = &mut self.panels.spotlight {
            host.confirm(session, confirmed)?;
        }
        Ok(())
    }

    fn handle_spotlight_opened(&mut self) -> Result<()> {
        let same_monitor = self
            .panels
            .spotlight
            .as_ref()
            .is_none_or(spotlight::Spotlight::morphs_from_notch);
        self.cancel_gesture();
        self.hover_due = None;
        let thumb_reset = self
            .thumb_hover
            .cancel(&mut self.view, self.panels.last_now);
        let shell_reset = self.view.reset_shell_effects();
        self.panels.tooltip.hide_now();
        self.panels.spotlight_handoff = None;
        self.close_status_menus();
        if same_monitor {
            if thumb_reset || shell_reset {
                let frame = self.view.frame(self.panels.last_now);
                let time = self.widget_time(&frame);
                self.surface.draw((&frame, &self.view), &time, false)?;
            }
            if !self.reduced_motion
                && let Some(host) = &mut self.panels.spotlight
            {
                host.set_open_snapshot(Some(self.surface.renderer.surface.clone()));
            }
            self.panels.spotlight_owns_notch = true;
            if let Some(position) = ANCHOR.get() {
                self.surface.show_at(self.hwnd, position, 0)?;
            }
        }
        Ok(())
    }

    fn apply_spotlight_event(&mut self, event: spotlight::Event, now: f64) -> Result<bool> {
        use spotlight::Event;
        match event {
            Event::Opened => {
                self.handle_spotlight_opened()?;
                Ok(false)
            }
            Event::Closed => {
                self.panels.spotlight_owns_notch = false;
                self.panels.spotlight_handoff = None;
                Ok(true)
            }
            Event::ReturnHandoff => {
                self.panels.spotlight_owns_notch = false;
                self.panels.spotlight_handoff =
                    (!self.reduced_motion).then_some(SpotlightHandoff {
                        started: now,
                        blur: self.view.settings.enable_blur_effects,
                    });
                Ok(true)
            }
            Event::Confirm {
                session,
                title,
                message,
            } => {
                self.confirm_spotlight(session, title, &message)?;
                Ok(false)
            }
        }
    }

    fn spotlight_events(&mut self, now: f64) -> Result<bool> {
        self.notify_history_cleared()?;
        let mut redraw = false;
        while let Some(event) = self
            .panels
            .spotlight
            .as_mut()
            .and_then(spotlight::Spotlight::next_event)
        {
            redraw |= self.apply_spotlight_event(event, now)?;
        }
        Ok(redraw)
    }

    fn configure_translation(&mut self, settings: &NotchSettings) {
        if self.probe {
            return;
        }
        let reduced = self.reduced_motion;
        let result = if let Some(host) = &mut self.panels.translation {
            host.apply_settings(settings, reduced)
        } else if settings.enable_live_translation {
            translation_window::Translation::new(self.hwnd, settings, reduced)
                .map(|host| self.panels.translation = Some(host))
        } else {
            Ok(())
        };
        if let Err(error) = result {
            self.panels.translation = None;
            crate::media::report(format_args!("Translation settings: {error}"));
        }
    }

    fn route_window(&mut self, msg: &MSG, elapsed: Duration) -> Result<bool> {
        if self
            .panels
            .settings_window
            .as_ref()
            .is_some_and(|dialog| dialog.hwnd == msg.hwnd)
        {
            self.route_settings(msg, elapsed)
        } else if msg.hwnd == self.hwnd && msg.message == OUTSIDE_CLICK {
            Ok(self.outside_click(elapsed.as_secs_f64() * 1000.0))
        } else if msg.hwnd == self.hwnd
            && matches!(
                msg.message,
                CLIPBOARD_CHANGED | windows_sys::Win32::UI::WindowsAndMessaging::WM_CLIPBOARDUPDATE
            )
        {
            let now = elapsed.as_secs_f64() * 1000.0;
            let peeked = self.clipboard.updated(self.hwnd)
                && !self.visibility.hidden()
                && !self.panels.spotlight_owns_notch
                && self.view.clipboard_peek(now);
            if peeked {
                self.thumb_hover.cancel_enter();
            }
            Ok(peeked)
        } else if msg.hwnd == self.hwnd {
            self.event(msg, elapsed)
        } else {
            self.dispatch(msg);
            Ok(false)
        }
    }

    fn any_status_open(&self) -> bool {
        self.bluetooth.open() || self.power_open() || self.network.open() || self.display.open()
    }

    fn outside_click(&mut self, now: f64) -> bool {
        let locked = self.inspector_locked();
        let area = HIT_AREA.get();
        let popup = self.clicks.popup;
        let submenu = self.clicks.submenu;
        let mut outside_popup = false;
        let dismissed = self
            .clicks
            .route_clicks((&mut self.view, area), (now, locked), |x, y| {
                outside_popup |= outside_rect(area, x, y)
                    && popup.is_none_or(|r| outside_rect(r, x, y))
                    && submenu.is_none_or(|r| outside_rect(r, x, y));
                if let Some(host) = &mut self.panels.translation
                    && let Err(error) = host.outside_click(x, y)
                {
                    crate::media::report(format_args!("Dismiss translation: {error}"));
                }
            });
        if dismissed {
            self.cancel_gesture();
            self.hover_due = None;
            self.thumb_hover.cancel(&mut self.view, now);
        }
        let had_popup = self.system_menu_open() || self.any_status_open();
        if dismissed || outside_popup {
            if self.system_menu_open() {
                self.dismiss_system_menu(now);
            }
            self.dismiss_status_menus(now);
        }
        dismissed || (outside_popup && (had_popup || self.status_moving()))
    }

    fn route(&mut self, msg: &MSG, elapsed: Duration) -> Result<bool> {
        let now = elapsed.as_secs_f64() * 1000.0;
        match self.inspector_event(msg, now) {
            Ok(Some(redraw)) => return Ok(redraw),
            Ok(None) => {}
            Err(error) => {
                crate::media::report(format_args!("Inspector event: {error}"));
                return Ok(false);
            }
        }
        if let Some(redraw) = self.update_event(msg, now)? {
            return Ok(redraw);
        }
        if msg.message == windows_sys::Win32::UI::WindowsAndMessaging::WM_HOTKEY
            && self
                .startup
                .as_ref()
                .is_some_and(|startup| startup.blocked(now))
        {
            return Ok(false);
        }
        if let Some(host) = &mut self.panels.spotlight
            && host.handle_message(msg)?
        {
            return self.spotlight_events(now);
        }
        if let Some(host) = &mut self.panels.translation
            && let Some(effect) = host.event(msg)?
        {
            self.translation_event(effect, now)?;
            return Ok(false);
        }
        if let Some(result) = self.status_event(msg, elapsed)? {
            return Ok(result);
        }
        self.route_window(msg, elapsed)
    }

    fn focus_editor(&self, active: bool) -> Result<()> {
        // SAFETY: Timer and clipboard accept keyboard input. Restore the
        // no-activate flag when focus moves away, even on an invalid entry.
        unsafe {
            let style = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let flag = isize::try_from(WS_EX_NOACTIVATE)?;
            if active {
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, style & !flag);
                SetForegroundWindow(self.hwnd);
                SetFocus(self.hwnd);
            } else {
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, style | flag);
                if windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus() == self.hwnd {
                    SetFocus(null_mut());
                }
            }
        }
        Ok(())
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

    fn start_player(&mut self) {
        if self.workers.player.is_some() {
            return;
        }
        if self.probe && !self.trace_active() {
            match std::env::var("VNOTCH_PROBE_MEDIA").as_deref() {
                Ok("idle") => return,
                Ok("playing") => {
                    self.view
                        .playback
                        .update(vnotch_rust::sys::m10::MediaSnapshot {
                            track: "Sample".into(),
                            is_playing: true,
                            ..Default::default()
                        });
                    self.view.music.update(&self.view.playback.snapshot, 0.0);
                    return;
                }
                _ => {}
            }
        }
        // Compact artwork and idle visibility both need SMTC updates before the first click.
        let settings = self.live_media().then_some(&self.view.settings);
        match Player::start(self.hwnd as isize, settings, &mut self.view.playback) {
            Ok(player) => self.workers.player = Some(player),
            Err(error) => crate::media::report(format_args!("Media startup: {error}")),
        }
    }

    fn live_media(&self) -> bool {
        !self.probe || self.trace_active()
    }

    fn configure_privacy(&mut self, enabled: bool, now: f64) {
        let target = (enabled && !self.probe).then_some(self.hwnd as isize);
        self.view.privacy.configure(target, now);
    }

    fn sync_weather_loading(&mut self) -> bool {
        let loading = self
            .workers
            .weather
            .as_ref()
            .is_some_and(|(_, host)| host.is_fetching());
        self.surface
            .renderer
            .widgets_mut()
            .is_some_and(|w| w.set_weather_loading(loading))
    }

    fn configure_weather(&mut self, data: &NotchSettings) {
        let enabled = widgets::weather_enabled(data, self.probe);
        let city = data.manual_city.trim();
        if enabled
            && self
                .workers
                .weather
                .as_ref()
                .is_some_and(|(name, _)| name.eq_ignore_ascii_case(city))
        {
            self.sync_weather_loading();
            return;
        }
        // A separate queue per committed city prevents a late reply from the old
        // worker from replacing the new forecast after a location change.
        if let Some((_, host)) = self.workers.weather.take() {
            host.events().set_target_hwnd(0);
        }
        self.view.forecast = None;
        if !enabled {
            self.sync_weather_loading();
            return;
        }
        let host = WeatherEngineHost::new();
        host.events().set_target_hwnd(self.hwnd as isize);
        host.apply_settings(WeatherHostSettings {
            enable_weather: data.enable_weather,
            local_only: data.enable_local_only_mode,
            allow_online: data.allow_online_weather,
            city: data.manual_city.clone(),
            ..Default::default()
        });
        self.workers.weather = Some((city.to_owned(), host));
        self.sync_weather_loading();
    }

    fn refresh_weather(&mut self) -> bool {
        let Some((_, host)) = &self.workers.weather else {
            return self.sync_weather_loading();
        };
        let mut events = Vec::new();
        if host.events().drain_into(&mut events, usize::MAX) == 0 {
            return false;
        }
        let next = host.snapshot();
        let loading_changed = self.sync_weather_loading();
        if self.view.forecast == next {
            return loading_changed && self.view.target() == NotchView::Media;
        }
        self.view.forecast = next;
        matches!(self.view.target(), NotchView::Compact | NotchView::Media)
    }

    fn sync_battery(&mut self) -> Result<()> {
        let settings = &self.view.settings;
        let source = &settings.battery_device_id;
        if self
            .workers
            .battery
            .as_ref()
            .is_some_and(|worker| &worker.source != source)
        {
            self.workers.battery = None;
            self.view.battery = crate::battery::Indicator::default();
            if self.view.device.as_ref().is_some_and(|notice| {
                matches!(notice.content, crate::device_notice::Content::Charging(_))
            }) {
                self.view.device = None;
            }
        }
        // As in BatteryModule, the hidden control and the charging glance
        // share a source, but the indicator setting only hides the control.
        if self.workers.battery.is_none() && (!self.probe || self.trace_active()) {
            self.workers.battery = Some(crate::battery::Worker::start(source, self.hwnd as isize)?);
        }
        Ok(())
    }

    fn sync_monitor(&mut self) -> Result<()> {
        self.sync_battery()?;
        if !self.view.settings.show_bluetooth_indicator {
            self.close_bluetooth();
        }
        let wireless = self.view.settings.show_bluetooth_indicator
            && (!self.probe || self.trace_active())
            && !self.visibility.hidden()
            && !matches!(
                self.view.target(),
                NotchView::Compact | NotchView::Secondary
            );
        self.bluetooth.sync(self.hwnd, wireless)?;
        self.sync_network()?;
        sync_system_worker(
            &mut self.workers.system,
            &self.view,
            self.visibility.hidden(),
            crate::system_monitor::Worker::start,
        )?;
        Ok(())
    }

    fn widget_time(&mut self, frame: &Frame) -> SYSTEMTIME {
        let mut time = SYSTEMTIME::default();
        let data = &self.view.settings;
        let clock = frame.idle_alpha > 0.0
            && matches!(data.idle_widget.as_str(), "time" | "both")
            && (!data.idle_hover_only || self.view.hovered)
            && data.idle_opacity > 0.0;
        if clock || frame.timer_alpha > 0.0 || (frame.widget && frame.widget_alpha > 0.0) {
            // SAFETY: GetLocalTime fills this stack-local structure synchronously.
            unsafe { GetLocalTime(&raw mut time) };
        }
        let text_clock = self.view.target() == NotchView::Timer
            && data.clock_page_style != "analog"
            || self.view.target() == NotchView::Media
                && matches!(
                    data.expanded_widget.as_str(),
                    "calendar" | "digitalclock" | "wordclock"
                );
        self.workers.clock_due = ((clock || text_clock) && !self.view.running())
            .then(|| self.frame_start + widgets::delay(&time, clock && data.idle_show_seconds));

        time
    }

    fn glass_request(
        &mut self,
        frame: &Frame,
        center: POINT,
        now: f64,
    ) -> Result<crate::glass::worker::Request> {
        let data = &self.view.settings;
        let mut config = data.liquid_glass.clone();
        let reduced = reduce_motion(&self.view);
        if !config.use_gpu_refraction {
            self.workers.glass_pointer.hide();
        }
        let expansion = if reduced {
            config.distortion = 0.0;
            0.0
        } else {
            crate::glass::expansion(frame, &self.view)
        };
        Ok(crate::glass::worker::Request {
            plan: crate::glass::Plan::new(frame, &config, self.glass_placement(center))?,
            config,
            interval_ms: self.clock.glass_interval_ms(data),
            expansion,
            input: self.workers.glass_pointer.sample(now, reduced),
            invisible_mode: data.invisible_mode,
        })
    }

    fn glass_placement(&self, center: POINT) -> crate::glass::Placement {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        };
        // SAFETY: these system metric queries take constant IDs and return physical pixels.
        let desktop = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        crate::glass::Placement {
            scale: self.surface.scale,
            center: (center.x, center.y),
            desktop,
            island: self.view.island,
        }
    }

    fn pause_glass(&mut self) {
        self.workers.glass_pointer.hide();
        self.workers.glass_dirty = false;
        if let Some(worker) = &self.workers.glass {
            worker.update(None);
        }
        self.surface.renderer.set_glass(None);
    }

    fn update_glass(&mut self, frame: &Frame, center: POINT, now: f64) -> Result<()> {
        let request = self.glass_request(frame, center, now)?;
        if self.workers.glass.is_none() {
            self.workers.glass = Some(crate::glass::worker::Worker::start(
                self.hwnd as isize,
                GLASS_FRAME,
            )?);
        }
        if let Some(worker) = &self.workers.glass {
            if worker.update(Some(request.clone())) {
                self.surface.renderer.set_glass(None);
            } else if !frame.morphing || !self.view.switching_page() {
                // Plate::paint scales the finished frame during tab slides.
                // Reapplying the material on every resize stalls the input thread.
                self.surface.renderer.align_glass(&request);
            }
        }
        Ok(())
    }

    fn sync_glass(&mut self, frame: &Frame, center: POINT, now: f64) {
        if self.probe
            || !self.visibility.visible_on_screen()
            || !self
                .view
                .settings
                .notch_style
                .eq_ignore_ascii_case("liquidglass")
        {
            self.pause_glass();
        } else if let Err(error) = self.update_glass(frame, center, now) {
            crate::media::report(format_args!("Glass configuration: {error}"));
            self.pause_glass();
        }
    }

    fn handle_session_change(&mut self, reason: WPARAM, now: f64, ms: i64) -> bool {
        match reason {
            session_unlock::WTS_SESSION_LOCK => self.handle_session_lock(now),
            session_unlock::WTS_SESSION_UNLOCK => self.handle_session_unlock(now, ms),
            _ => false,
        }
    }

    fn handle_session_lock(&mut self, now: f64) -> bool {
        self.workers.session_unlock.on_lock();
        self.clear_banner();
        self.view.camera.reset();
        self.cancel_gesture();
        self.cancel_notch_drag();
        self.close_system_menu();
        self.close_status_menus();
        self.hover_due = None;
        self.thumb_hover.cancel(&mut self.view, now);
        self.panels.keyboard_focus = None;
        self.panels.tooltip.hide_now();
        if let Some(host) = &mut self.panels.translation
            && let Err(error) = host.dismiss()
        {
            crate::media::report(format_args!("Dismiss translation on lock: {error}"));
        }
        self.view.tray.dismiss();
        self.surface.renderer.tray = None;
        vnotch_rust::sys::memory::trim_working_set_debounced();
        if !self.inspector_locked() && self.view.target() != NotchView::Compact {
            self.view.timer.cancel();
            self.view.navigate(NotchView::Compact, now);
        }
        inspector::log_service(
            vnotch_core::perf::PerfHealthLevel::Nominal,
            "SESSION",
            "Windows session locked",
        );
        true
    }

    fn handle_session_unlock(&mut self, now: f64, ms: i64) -> bool {
        if !self
            .workers
            .session_unlock
            .on_unlock(now, self.reduced_motion)
        {
            return false;
        }
        self.wake_from_idle(ms);
        self.schedule(now);
        inspector::log_service(
            vnotch_core::perf::PerfHealthLevel::Nominal,
            "SESSION",
            "Windows session unlocked",
        );
        true
    }

    fn draw_with_overlays(&mut self, frame: &Frame, now: f64) -> Result<()> {
        let _ = self.sync_weather_loading();
        let time = self.widget_time(frame);
        if !self.workers.session_unlock.needs_surface_pass(now) {
            return self
                .surface
                .draw((frame, &self.view), &time, self.startup.is_some());
        }
        let restored = self
            .workers
            .session_unlock
            .restore_backup(&mut self.surface.renderer.surface);
        self.surface.renderer.draw(frame, &time, &self.view)?;
        let painted = self.workers.session_unlock.paint(
            &mut self.surface.renderer.surface,
            frame,
            (self.surface.scale, self.view.island, now),
        );
        let mut dirty = self.surface.renderer.dirty;
        if let Some(clip) = restored {
            dirty = session_unlock::union_clip(dirty, clip);
        }
        if let Some(clip) = painted {
            dirty = session_unlock::union_clip(dirty, clip);
        }
        self.surface
            .upload_main((frame, &self.view), dirty, self.startup.is_some())
    }

    fn finish_visibility_hide(&mut self, now: f64) {
        if self.visibility.finish_hide(now) {
            self.pause_glass();
            // SAFETY: UI-thread popup; deferred hide completes after 250ms slide-out.
            unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
    }

    fn present_opacity(&self, now: f64, (desktop_alpha, vis_alpha): (f64, f64)) -> f64 {
        let alpha = if self.startup.is_some() {
            Startup::alpha(now)
        } else {
            1.0
        };
        let base = if self.view.camera.image().is_some() {
            1.0
        } else {
            self.view.settings.opacity.clamp(0.5, 1.0)
        };
        base * alpha * desktop_alpha * vis_alpha
    }

    fn apply_vertical_slide(&mut self, frame: &Frame, center: &mut POINT, now: f64) -> (f64, f64) {
        let (desktop_alpha, slide) = self.desktop_layer.pose(now);
        let (vis_alpha, vis_slide) = self.visibility.pose(now);
        let vis_dist = frame.height + if self.view.island { 24.0 } else { 16.0 };
        center.y -= round_to_i32_ties_even((frame.height + 10.) * self.surface.scale * slide);
        center.y -= round_to_i32_ties_even(vis_dist * self.surface.scale * vis_slide);
        (desktop_alpha, vis_alpha)
    }

    fn present(
        &mut self,
        frame: &Frame,
        (center, alphas): (POINT, (f64, f64)),
        now: f64,
    ) -> Result<()> {
        let started = Instant::now();
        self.workers.glass_dirty = false;
        if let Some(startup) = &self.startup
            && startup.blocked(now)
        {
            self.surface.renderer.draw_greeting(frame, startup, now);
            let dirty = self.surface.renderer.dirty;
            self.surface.upload_main((frame, &self.view), dirty, true)?;
        } else {
            self.draw_with_overlays(frame, now)?;
        }
        let opacity = self.present_opacity(now, alphas);
        self.surface.present(self.hwnd, center, opacity)?;
        let frame_elapsed = started.elapsed();
        self.finish_visibility_hide(now);
        if self.desktop_layer.presented(self.hwnd, now) {
            self.ensure_topmost(true, desktop_layer::millis_i64(now));
        }
        self.inspector_frame(frame_elapsed);
        if self.probe {
            // SAFETY: Only the public view number is shared. Reserve zero for startup.
            unsafe {
                SetWindowLongPtrW(
                    self.hwnd,
                    windows_sys::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                    self.view.target() as isize + 1,
                )
            };
        }
        Ok(())
    }

    fn paint_popups(&mut self, frame: &Frame, now: f64) -> Result<()> {
        let _ = self.advance_settings_dialog(now)?;
        self.paint_system_menu(now)?;
        self.paint_power(frame, now)?;
        self.paint_bluetooth(frame, now)?;
        self.paint_display(frame, now)?;
        self.paint_network(frame, now)
    }

    fn frame_center(&mut self, frame: &Frame) -> POINT {
        if let Some(pose) = frame.notification {
            notification_win32::position(self.monitor_center, pose.offset, self.surface.scale)
        } else {
            self.clear_banner();
            self.monitor_center
        }
    }

    fn sync_lyrics(&mut self) {
        if let Some(player) = &self.workers.player
            && self.live_media()
        {
            self.view.playback.set_now(self.panels.last_now);
            let expanded = self.view.target() == NotchView::Media && !self.visibility.hidden();
            player.sync_lyrics(
                &mut self.view.playback,
                crate::lyrics::Presentation {
                    expanded,
                    reduced: self.reduced_motion,
                },
            );
        }
    }

    fn sync_update_exit(&mut self, now: f64) {
        if self
            .updates
            .badge_transition
            .finished_exit(now, self.reduced_motion)
        {
            self.view.update = None;
            return;
        }
        let Some(badge) = &mut self.view.update else {
            return;
        };
        if self
            .view
            .settings
            .expanded_widget
            .eq_ignore_ascii_case("none")
        {
            badge.begin_exit(now);
        } else {
            badge.cancel_exit();
        }
        if badge.exit_finished(now) {
            self.view.update = None;
        }
    }

    fn apply_frame_overlays(&mut self, frame: &mut Frame, now: f64) {
        if let Some(pose) = &mut frame.update
            && self.updates.badge_transition.is_exiting()
        {
            let (dy, alpha) = self
                .updates
                .badge_transition
                .sample(now, self.reduced_motion);
            pose.y += dy;
            pose.alpha *= alpha;
        }
        if let Some(handoff) = self.panels.spotlight_handoff {
            frame.handoff = handoff.sample(now);
            if frame.handoff.is_none() {
                self.panels.spotlight_handoff = None;
            }
        }
        if let Some(item) = self.panels.keyboard_focus {
            frame.focus_ring = self.focus_ring_for(item, frame, now);
        }
    }

    fn prepare_frame(&mut self, now: f64) -> Result<Frame> {
        finish_startup(
            &mut self.startup,
            &mut self.hold_until,
            now,
            self.reduced_motion,
        );
        self.sync_update_exit(now);
        let mut frame = self.view.frame(now);
        let greeting = self.startup.as_ref().is_some_and(|startup| {
            startup.apply(&mut frame, (&self.view.settings, self.view.island), now)
        });
        if !greeting && self.present_quotas(now)? {
            frame = self.view.frame(now);
        }
        self.apply_frame_overlays(&mut frame, now);
        Ok(frame)
    }

    fn advance_spectrum(&mut self, frame: &Frame, now: f64) -> bool {
        let visible = frame.music.is_some() && !self.visibility.hidden();
        let playing = self.view.playback.snapshot.is_playing;
        let live = self.live_media();
        self.view
            .music
            .bars
            .set_buffering(self.view.playback.is_seek_dragging());
        let levels = if live && visible && playing {
            self.workers.spectrum.sample_for_state(
                Some(self.view.settings.visualizer_audio_device_id.as_str()),
                false,
                now,
            )
        } else {
            vnotch_rust::sys::m07::seqlock::AudioLevelsSnapshot::default()
        };
        if visible {
            self.view.music.bars.advance(now, playing, levels);
        }
        if !live {
            self.workers.spectrum.stop();
        } else if !(visible && playing) {
            let idle_settled = !visible || self.view.music.bars.settled;
            let _ = self
                .workers
                .spectrum
                .sample_for_state(None, idle_settled, now);
        }
        levels.has_fresh_audio != 0
    }

    fn sync_page_workers(&mut self) -> Result<()> {
        if self.view.target() != NotchView::AudioMixer {
            self.workers.mixer = None;
        } else if self.workers.mixer.is_none() {
            self.workers.mixer = Some(Worker::start()?);
        }
        sync_system_worker(
            &mut self.workers.system,
            &self.view,
            self.visibility.hidden(),
            crate::system_monitor::Worker::start,
        )?;
        Ok(())
    }

    pub(super) fn debug_trim_memory(&mut self) {
        if let Some(tray) = &mut self.surface.renderer.tray {
            tray.trim_cache();
        }
        if self.view.notification.is_none() {
            self.surface.renderer.notice = None;
            self.surface.renderer.quota = None;
            notification_win32::trim_logo_cache();
        }
        if self.view.device.is_none() {
            self.surface.renderer.device_panel = None;
            self.surface.renderer.charge_panel = None;
        }
        self.view.playback.artwork.trim_idle();
        if self.panels.inspector.is_none() {
            inspector::trim_service_logs();
        }
        if !self.panels.tooltip.shown && self.panels.tooltip.due.is_none() {
            self.panels.tooltip.hide_now();
        }
        if self
            .workers
            .usage_refresh
            .as_ref()
            .is_some_and(std::thread::JoinHandle::is_finished)
            && let Some(worker) = self.workers.usage_refresh.take()
        {
            let _ = worker.join();
        }
        self.clipboard.trim_idle();
        self.display.trim_idle();
        self.bluetooth.trim_idle();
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

    fn poll_post_startup_trim(&mut self) {
        let Some(due) = self.post_startup_trim_at else {
            return;
        };
        if Instant::now() < due {
            return;
        }
        if self.startup.is_some() || self.view.target() != NotchView::Compact || self.view.running()
        {
            // Defer until Compact settles so no animation frame ever faults.
            self.post_startup_trim_at = Some(Instant::now() + Duration::from_secs(1));
            return;
        }
        self.post_startup_trim_at = None;
        self.compact_trimmed = true;
        if !self.probe {
            self.debug_trim_memory();
        }
    }

    fn maybe_trim_compact(&mut self) {
        if self.deferred_startup != DeferredStartup::Ready || self.post_startup_trim_at.is_some() {
            return;
        }
        if self.view.target() != NotchView::Compact || self.view.running() || self.startup.is_some()
        {
            self.compact_trimmed = false;
            return;
        }
        if !self.probe && !self.compact_trimmed {
            self.compact_trimmed = true;
            self.debug_trim_memory();
        }
    }

    fn finish_paint(&mut self, frame: &Frame, now: f64) -> Result<()> {
        if let Some(host) = &mut self.panels.spotlight {
            let island_t = frame
                .island_morph
                .unwrap_or_else(|| f64::from(self.view.island));
            host.set_notch((!self.visibility.hidden()).then(|| spotlight::Notch {
                bounds: HIT_AREA.get(),
                top: frame.radius * island_t,
                bottom: frame.radius,
            }));
        }
        if !self.probe {
            let invisible = self.view.settings.invisible_mode;
            self.panels.tooltip.apply_invisible(invisible);
            self.updates.apply_invisible(invisible);
            self.panels.tooltip.tick(
                now,
                (
                    self.surface.renderer.dpi,
                    self.surface.scale,
                    self.reduced_motion,
                ),
            );
        }
        self.paint_popups(frame, now)?;
        self.sync_page_workers()?;
        self.maybe_trim_compact();
        if self.view.navigation.dragging() || self.view.controls.dragging() {
            CURSOR_KIND.set(CursorKind::SizeWe);
        }
        self.schedule(now);
        Ok(())
    }

    fn paint(&mut self, now: f64) -> Result<()> {
        // Pick up the latest capture even if a nested message loop handled its wake.
        self.receive_glass();
        self.panels.last_now = now;
        self.sync_monitor()?;
        self.tick_media_player(now);
        self.sync_lyrics();
        let mut frame = self.prepare_frame(now)?;
        self.fit_anchor(&frame)?;
        let offset = self.gestures.apply(&mut frame, now);
        let fresh_audio = self.advance_spectrum(&frame, now);
        let mut center = self.frame_center(&frame);
        center.x += round_to_i32_ties_even(offset * self.surface.scale);
        let resting = center;
        let alphas = self.apply_vertical_slide(&frame, &mut center, now);
        self.sync_glass(&frame, center, now);
        HANDOFF_BLOCKED.set(self.panels.spotlight_handoff.is_some_and(|h| h.active(now)));
        if self.visibility.visible_on_screen() && !self.panels.spotlight_owns_notch {
            self.present(&frame, (center, alphas), now)?;
            #[cfg(any(test, feature = "frame-compare"))]
            if let Some(trace) = &mut self.trace {
                trace.record(&self.view, fresh_audio);
            }
            #[cfg(not(any(test, feature = "frame-compare")))]
            let _ = fresh_audio;
        }
        self.surface.set_hit_area(resting, &frame, self.view.island);
        self.finish_paint(&frame, now)
    }

    fn settings_navigating(&self) -> bool {
        self.panels
            .settings_window
            .as_ref()
            .is_some_and(settings_win32::Dialog::navigating)
    }

    fn update_delay(&self) -> Option<Duration> {
        self.view.update.as_ref().and_then(|badge| {
            let shown = !self.visibility.hidden()
                && !self.panels.spotlight_owns_notch
                && self.startup.is_none()
                && !matches!(
                    self.view.target(),
                    NotchView::Compact | NotchView::Secondary
                )
                && !self
                    .view
                    .settings
                    .expanded_widget
                    .eq_ignore_ascii_case("none");
            (shown && !badge.reduced && !badge.installing).then_some(Duration::from_millis(33))
        })
    }

    fn pending_delays(&self, now: f64) -> [Option<Duration>; 14] {
        let until = |end: f64| Duration::from_secs_f64(((end - now) / 1000.0).max(0.000_001));
        [
            self.view.volume.deadline().filter(|&e| e > now).map(until),
            self.update_delay(),
            self.network.feedback_delay(now),
            self.view.device.as_ref().and_then(|n| n.delay(now)),
            self.view
                .notification
                .as_ref()
                .and_then(crate::notification::Banner::deadline)
                .map(until),
            self.view.music.peek_deadline().map(until),
            self.view.music.hover_deadline().map(until),
            self.view.music.exit_deadline().map(until),
            self.thumb_hover.enter_deadline().map(until),
            self.gestures.tap_delay(now),
            self.workers.session_unlock.deadline(now).map(until),
            self.panels.tooltip.deadline().map(until),
            self.view
                .timer
                .caret_deadline(now, self.reduced_motion)
                .map(until),
            self.workers.spectrum.idle_deadline().map(until),
        ]
    }

    fn schedule(&mut self, now: f64) {
        let mut interval = choose_base_interval(
            self.settings_navigating() || self.status_moving(),
            self.clock.animation_period(&self.view.settings),
            self.next_interval(now),
        );
        let mut periodic = true;
        for until in self.pending_delays(now).into_iter().flatten() {
            if interval.is_zero() || until < interval {
                interval = until;
                periodic = false;
            }
        }
        let clock_due = (!self.visibility.hidden())
            .then_some(self.workers.clock_due)
            .flatten();
        let trim_due = (self.startup.is_none()
            && !self.view.running()
            && self.view.target() == NotchView::Compact)
            .then_some(self.post_startup_trim_at)
            .flatten();
        for due in [clock_due, trim_due].into_iter().flatten() {
            let until = due
                .saturating_duration_since(self.frame_start)
                .max(Duration::from_millis(1));
            if interval.is_zero() || until < interval {
                interval = until;
                periodic = false;
            }
        }
        self.clock
            .schedule_deadline(self.frame_start, interval, periodic);
    }

    fn animation_active(&self, now: f64) -> bool {
        self.desktop_layer.animating()
            || self.visibility.animating(now)
            || self.workers.session_unlock.animating(now)
            || self.view.widget_motion.animating()
            || self.hover_due.is_some()
            || self.view.volume.moving(now)
            || self.gestures.animating(now)
            || self.workers.glass_pointer.animating()
            || self.status_moving()
            || self.view.navigation.animating(now)
            || self.view.controls.animating(now)
            || self.view.playback.moving(now)
            || self.view.target() != NotchView::Compact && self.view.battery.animating(now)
            || self.view.needs_high_fps_timer()
            || self.micro_animations_active(now)
            || self.clipboard.active
                && (self.view.tray.scrolling()
                    || self.view.tray.search_ready()
                    || self.view.tray.animating_mask_transitions())
            || self.workers.mixer.is_some() && self.view.mixer.animating(now)
    }

    fn micro_animations_active(&self, now: f64) -> bool {
        self.view.timer.animating(now)
            || self.view.camera.animating(now)
            || self.view.system.animating(now)
            || self.view.calendar.animating(now)
            || self.view.usage_motion.animating(now)
            || self.surface.renderer.widgets_animating(now)
            || self.view.micro_extra_animating(now)
            || self
                .updates
                .badge_transition
                .animating(now, self.reduced_motion)
            || self
                .panels
                .spotlight_handoff
                .is_some_and(|handoff| handoff.active(now))
            || self.panels.tooltip.animating(now)
            || self
                .view
                .update
                .as_ref()
                .is_some_and(|badge| badge.hover_animating(now) || badge.transition_animating(now))
    }

    fn timer_polling(&self) -> bool {
        self.view.needs_timer()
            || self.view.timer.state().is_running
            || self.view.timer.noise.playing_kind >= 0
    }

    fn next_interval(&self, now: f64) -> Duration {
        if let Some(startup) = &self.startup {
            if let Some(pause) = startup.pause(now) {
                return Duration::from_secs_f64((pause / 1000.0).max(0.000_001));
            }
            return self.clock.animation_period(&self.view.settings);
        }
        if self.visibility.hidden()
            && !self.visibility.animating(now)
            && self.panels.system_menu.is_none()
        {
            return if self.view.running() || self.view.timer.state().is_running {
                Duration::from_millis(100)
            } else {
                Duration::ZERO
            };
        }
        if self.animation_active(now) {
            self.clock.animation_period(&self.view.settings)
        } else if self.view.camera.polling() {
            Duration::from_millis(16)
        } else if self.clipboard.active && self.view.tray.animating_masks() {
            Duration::from_millis(22)
        } else if self.workers.mixer.is_some() || self.tray_waiting() {
            Duration::from_millis(50)
        } else if self.timer_polling() {
            Duration::from_millis(100)
        } else if self.workers.system.is_some() {
            Duration::from_millis(250)
        } else if self.usage_visible()
            || self.clipboard.active && self.clipboard.history_settings.auto_delete_sensitive
        {
            Duration::from_secs(1)
        } else {
            Duration::ZERO
        }
    }

    fn point(&mut self, param: LPARAM, now: f64) -> (f64, f64) {
        let width = self.view.frame(now).width;
        self.notch_point(param, width)
    }

    fn notch_point(&self, param: LPARAM, width: f64) -> (f64, f64) {
        let point = unpack(param.cast_unsigned());
        let x = f64::from(point.x) / self.surface.scale;
        let y = f64::from(point.y) / self.surface.scale;
        let left = (f64::from(super::render::WIDTH) - width) / 2.0;
        (x - left, y - if self.view.island { 8.0 } else { 0.0 })
    }

    fn media_point(&mut self, param: LPARAM, now: f64) -> (f64, f64) {
        let frame = self.view.frame(now);
        let pt = self.notch_point(param, frame.width);
        media_local_point(&frame, &self.view, pt)
    }

    fn press_media(&mut self, msg: &MSG, point: (f64, f64), now: f64) -> bool {
        if self.view.target() == NotchView::Media && !self.view.running() {
            if self.view.frame(now).right_column(point) && self.begin_widget(msg) {
                return true;
            }
            let local = self.media_point(msg.lParam, now);
            if self.view.playback.press_at(local, now, self.reduced_motion) {
                if self.view.playback.held.is_some() {
                    // SAFETY: Capture on the HWND originating this pointer gesture.
                    unsafe { SetCapture(self.hwnd) };
                }
                return true;
            }
        }
        false
    }

    fn press_mixer(&mut self, point: (f64, f64), now: f64) -> bool {
        if self.view.running() {
            return false;
        }
        let Some(worker) = &self.workers.mixer else {
            return false;
        };
        if self.view.mixer.menu.is_none() && !(point.1 >= 40.0 && (19.0..701.0).contains(&point.0))
        {
            return false;
        }
        if let Some(write) = self.view.mixer.press(point, now) {
            worker.send(write);
        }
        if self.view.mixer.dragging() {
            // SAFETY: Capture belongs to this window's input thread.
            unsafe { SetCapture(self.hwnd) };
        }
        true
    }

    fn press_priority(&mut self, point: (f64, f64), (now, ticks): (f64, i64)) -> Result<bool> {
        if self.view.completing() {
            self.view
                .press_with_lock(point, (now, ticks), (false, false))?;
            if self.view.completion_actions.pressed.is_some() {
                // SAFETY: Mouse capture delivers the release even if the pointer leaves the pill.
                unsafe { SetCapture(self.hwnd) };
            }
            return Ok(true);
        }
        if self.view.target() == NotchView::Timer
            && self.view.timer.input().is_some()
            && Control::at(point.0, point.1) == Control::Edit
        {
            self.place_timer_cursor(point.0, now, tray_win32::modifiers().shift)?;
            if self.panels.double_click {
                self.view.timer.select_input_word(now);
                return Ok(true);
            }
            self.view.timer.held = Control::Edit;
            self.view.timer.field.dragging = true;
            // SAFETY: The editor owns this drag until mouse-up or loss of capture.
            unsafe { SetCapture(self.hwnd) };
            return Ok(true);
        }
        Ok(false)
    }

    fn hits_second_tap_control(&mut self, msg: &MSG, point: (f64, f64), now: f64) -> bool {
        let frame = self.view.frame(now);
        let local = self.media_point(msg.lParam, now);
        let media_hit = crate::media::hit(local)
            .is_some_and(|action| action != TransportAction::Seek || self.view.playback.can_seek());
        let widget_hit = frame.right_column(point)
            && !self
                .view
                .settings
                .expanded_widget
                .eq_ignore_ascii_case("none");
        let chrome_hit = self
            .view
            .navigation
            .hit((point.0, point.1 - frame.nav_y))
            .is_some()
            || crate::control_center::Controls::hit_control(&self.view.settings, &frame, point)
                .is_some()
            || self.page_button_at(&frame, point).is_some();
        media_hit || widget_hit || chrome_hit
    }

    fn press(&mut self, msg: &MSG, now: f64, ticks: i64) -> Result<()> {
        let point = self.point(msg.lParam, now);
        let second_tap_eligible = self.can_capture_second_tap(now);
        let second_tap = second_tap_eligible && !self.hits_second_tap_control(msg, point, now);
        if self.press_priority(point, (now, ticks))?
            || (second_tap && self.begin_gesture(msg, now))
            || (self.clipboard.active && !self.view.running() && self.tray_press(point, now))
            || self.press_media(msg, point, now)
            || self.press_mixer(point, now)
            || (!second_tap_eligible && self.begin_gesture(msg, now))
        {
            return Ok(());
        }
        let before = self.view.target();
        if self.inspector_drag()
            || self.view.press_with_lock(
                point,
                (now, ticks),
                (self.inspector_locked(), self.panels.double_click),
            )?
        {
            self.begin_drag(msg.pt);
            self.thumb_hover.cancel(&mut self.view, now);
            return Ok(());
        }
        if before != self.view.target() && self.view.target() != NotchView::Compact {
            self.promote_for_interaction(desktop_layer::millis_i64(now));
        }
        if self.view.timer.held != Control::None {
            self.play_cue(vnotch_core::audio::InteractionCue::Click);
            // SAFETY: Capture belongs to the thread that received the press.
            unsafe { SetCapture(self.hwnd) };
        }
        Ok(())
    }

    fn place_timer_cursor(&mut self, x: f64, now: f64, extend: bool) -> Result<()> {
        let offset = self.view.timer.pose(now).shake_x;
        let position = self
            .surface
            .renderer
            .timer_input_position(&self.view.timer, x - offset)?;
        self.view.timer.place_input(position, now, extend);
        Ok(())
    }

    fn release_media(&mut self, msg: &MSG, now: f64) {
        if msg.message == WM_LBUTTONUP {
            let point = self.media_point(msg.lParam, now);
            if let Some(cmd) = self
                .view
                .playback
                .release_at(point, now, self.reduced_motion)
                && let Some(player) = &self.workers.player
                && !self.probe
            {
                crate::sounds::play(
                    &self.view.settings,
                    vnotch_core::audio::InteractionCue::Transport,
                );
                player.send(cmd, &self.view.playback.snapshot.session_key);
            }
        } else {
            self.view.playback.cancel_press(now);
        }
    }

    fn release(&mut self, msg: &MSG, now: f64, ticks: i64) -> Result<bool> {
        // SAFETY: Ignore stale capture-change notifications from a previous click.
        unsafe {
            if GetCapture() == self.hwnd {
                if msg.message == RELEASE {
                    return Ok(false);
                }
                ReleaseCapture();
            }
        }
        if self.clipboard.active && !self.view.running() {
            return Ok(self.tray_release(msg, now));
        }
        if self.view.mixer.dragging() {
            self.view.mixer.release(now);
            if msg.message == WM_LBUTTONUP {
                crate::sounds::play(
                    &self.view.settings,
                    vnotch_core::audio::InteractionCue::Slider,
                );
            }
            return Ok(true);
        }
        if self.view.playback.held.is_some() {
            self.release_media(msg, now);
            return Ok(true);
        }
        let point = (msg.message == WM_LBUTTONUP).then(|| self.point(msg.lParam, now));
        if self.view.completion_actions.pressed.is_some() {
            self.view.release_completion(point, (now, ticks))?;
            return Ok(true);
        }
        self.release_timer(point, (now, ticks))
    }

    fn release_timer(
        &mut self,
        point: Option<(f64, f64)>,
        (now, ticks): (f64, i64),
    ) -> Result<bool> {
        if self.view.timer.held == Control::None {
            return Ok(false);
        }
        if self.view.timer.field.dragging
            && let Some((x, _)) = point
        {
            self.place_timer_cursor(x, now, true)?;
        }
        let hit = point
            .filter(|_| self.view.target() == NotchView::Timer && !self.view.running())
            .map(|(x, y)| Control::at(x, y));
        self.view
            .timer
            .pointer_up(hit, (now, ticks), self.reduced_motion)?;
        Ok(true)
    }

    fn track_leave(&self) -> Result<()> {
        Self::track_window_leave(self.hwnd)
    }

    fn track_window_leave(hwnd: HWND) -> Result<()> {
        let mut track = TRACKMOUSEEVENT {
            cbSize: u32::try_from(size_of::<TRACKMOUSEEVENT>())?,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        // SAFETY: The system copies this request synchronously for our HWND.
        if unsafe { TrackMouseEvent(&raw mut track) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }

    fn widget_hover(&mut self, msg: &MSG, now: f64) -> Result<bool> {
        let was_hovered = self.view.hovered;
        if msg.message == WM_MOUSEMOVE && !was_hovered {
            self.track_leave()?;
            self.view.hovered = true;
        } else if msg.message == WM_MOUSELEAVE {
            self.view.hovered = false;
        }
        let allow_stretch = self.view.hovered && !self.suppress_hover() && self.startup.is_none();
        let stretch = self.view.set_compact_hover(allow_stretch, now);
        Ok(stretch
            || (was_hovered != self.view.hovered
                && self.view.settings.idle_hover_only
                && self.view.target() == NotchView::Compact))
    }

    fn suppress_hover(&self) -> bool {
        self.inspector_locked()
            || self.gestures.dragging_widget()
            || self.settings_navigating()
            || self.system_menu_open()
            || self.notch_drag.is_some()
            || self.gestures.tracking()
            || self.gestures.pending_tap()
            || self.bluetooth.open()
            || self.network.open()
            || self.display.open()
            || self.power_open()
            || self.editing()
            || self.panels.pressed_button.is_some()
            || self.view.timer.held != Control::None
            || self.view.playback.held.is_some()
            || self.view.mixer.dragging()
            || self.view.navigation.pressed()
            || self.view.controls.pressed()
    }

    fn hover_event(&mut self, msg: &MSG, now: f64) -> Result<bool> {
        let reveal = self.widget_hover(msg, now)?;
        if self.suppress_hover()
            || self.view.completing()
            || self.view.notification.is_some()
            || self.view.volume.active(now)
            || self.view.target() == NotchView::Secondary
            || self.panels.spotlight_owns_notch
        {
            self.hover_due = None;
            if !self.gestures.tracking() && !self.view.volume.active(now) {
                self.thumb_hover.cancel(&mut self.view, now);
            }
            return Ok(reveal);
        }
        let compact = self.view.target() == NotchView::Compact;
        match msg.message {
            WM_MOUSEMOVE | WM_MOUSELEAVE => self.update_hover_due(msg.message, compact, now),
            WM_TIMER
                if self.hover_due.is_some_and(|(_, deadline)| now >= deadline)
                    && self.fire_hover_timer(compact, now) =>
            {
                return Ok(true);
            }
            _ => {}
        }
        Ok(reveal)
    }

    fn update_hover_due(&mut self, message: u32, compact: bool, now: f64) {
        let data = &self.view.settings;
        if message == WM_MOUSEMOVE {
            if !data.enable_hover_expand && data.disable_mouse_leave_auto_close {
                return;
            }
            if compact && !self.view.running() && data.enable_hover_expand {
                self.hover_due
                    .get_or_insert((true, now + f64::from(data.hover_expand_delay)));
            } else {
                self.hover_due = None;
            }
            self.schedule(now);
        } else if message == WM_MOUSELEAVE {
            self.hover_due = (!compact && !data.disable_mouse_leave_auto_close).then(|| {
                (
                    false,
                    collapse_due(now, self.hover_grace_until, data.hover_collapse_delay),
                )
            });
            self.schedule(now);
        }
    }

    fn fire_hover_timer(&mut self, compact: bool, now: f64) -> bool {
        let Some((open, _)) = take_ready_hover_due(&mut self.hover_due, self.view.running()) else {
            return false;
        };
        let data = &self.view.settings;
        let enabled = if open {
            data.enable_hover_expand
        } else {
            !data.disable_mouse_leave_auto_close
        };
        if enabled && open == compact && open != outside_shell() {
            self.thumb_hover.cancel(&mut self.view, now);
            self.view.toggle(now);
            return true;
        }
        false
    }

    fn mixer_pointer(&mut self, msg: &MSG, now: f64) -> Result<bool> {
        match msg.message {
            WM_MOUSELEAVE => return Ok(self.view.mixer.point(None, now)),
            WM_MOUSEWHEEL => {
                let delta = coalesce_wheel_delta(self.hwnd, msg);
                return Ok(self
                    .view
                    .mixer
                    .scroll_by(-f64::from(delta) / 120.0 * 48.0, now));
            }
            WM_MOUSEMOVE => {
                let point = self.point(msg.lParam, now);
                if self.view.mixer.pointer.is_none() {
                    self.track_leave()?;
                }
                let changed = self.view.mixer.point(Some(point), now);
                if let Some(write) = self.view.mixer.drag(point.0)
                    && let Some(worker) = &self.workers.mixer
                {
                    worker.send(write);
                } else {
                    return Ok(changed);
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn pointer(&mut self, msg: &MSG, now: f64, ticks: i64) -> Result<bool> {
        match msg.message {
            WM_LBUTTONDOWN => self.press(msg, now, ticks)?,
            WM_MOUSEMOVE if self.view.timer.field.dragging => {
                let (x, _) = self.point(msg.lParam, now);
                self.place_timer_cursor(x, now, true)?;
            }
            WM_MOUSEMOVE if self.view.playback.held == Some(TransportAction::Seek) => {
                let (x, _) = self.media_point(msg.lParam, now);
                self.view.playback.drag_at(x, now);
            }
            WM_MOUSEMOVE
                if matches!(self.view.timer.held, Control::Volume(_) | Control::Step(_)) =>
            {
                let (x, y) = self.point(msg.lParam, now);
                self.view.timer.drag_at((x, y), now, self.reduced_motion)?;
            }
            WM_LBUTTONUP | RELEASE => return self.release(msg, now, ticks),
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn usage_reduced(&self) -> bool {
        crate::usage_view::motion_reduced(self.reduced_motion, &self.view.settings)
    }

    fn trigger_usage_compact_reveal(&mut self, now: f64) {
        let reduced = self.usage_reduced();
        self.view.usage_motion.trigger_compact_reveal(now, reduced);
    }

    fn usage_visible(&self) -> bool {
        self.view.usage.is_some()
            && (self.view.target() == NotchView::AiUsage
                || self.view.target() == NotchView::Media
                    && self.view.settings.expanded_widget == "aiusage")
    }

    fn sync_usage_busy(&mut self, now: f64) -> bool {
        let active = if let Some(worker) = &self.workers.usage_refresh {
            if worker.is_finished() {
                if let Some(done) = self.workers.usage_refresh.take()
                    && done.join().is_err()
                {
                    crate::media::report(format_args!("Usage refresh thread failed"));
                }
                false
            } else {
                true
            }
        } else {
            false
        };
        let reduced = self.usage_reduced();
        self.view.usage_motion.set_busy(active, (now, reduced))
    }

    fn usage_minute_tick(&mut self, now: f64) -> bool {
        if !self.usage_visible() {
            self.panels.last_usage_minute = None;
            return false;
        }
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Monotonic elapsed minutes over process lifetime fit in i64"
        )]
        let minute = (now / 60_000.0).floor() as i64;
        self.panels.last_usage_minute.replace(minute) != Some(minute)
    }

    fn poll_widgets(&mut self, now: f64) -> bool {
        let mut changed = self.sync_usage_busy(now);
        if let Some(reading) = self
            .workers
            .system
            .as_ref()
            .and_then(crate::system_monitor::Worker::receive)
        {
            self.view
                .system
                .apply_sample(reading, now, self.reduced_motion);
            changed = true;
        }
        changed | self.usage_minute_tick(now)
    }

    fn feedback_due(&self, now: f64) -> bool {
        self.view
            .device
            .as_ref()
            .is_some_and(|notice| notice.due(now))
            || self
                .view
                .notification
                .as_ref()
                .and_then(crate::notification::Banner::deadline)
                .is_some_and(|end| now >= end)
            || self
                .view
                .music
                .peek_deadline()
                .is_some_and(|end| now >= end)
            || self
                .view
                .music
                .exit_deadline()
                .is_some_and(|end| now >= end)
            || self
                .view
                .music
                .hover_deadline()
                .is_some_and(|end| now >= end)
            || self
                .thumb_hover
                .enter_deadline()
                .is_some_and(|end| now >= end)
            || self.network.repaint_due(now)
            || self.view.volume.deadline().is_some_and(|end| now >= end)
            || self.panels.tooltip.due_now(now)
            || self.panels.tooltip.animating(now)
            || self.workers.session_unlock.needs_tick(now)
    }

    fn advance_settings_dialog(&mut self, now: f64) -> Result<bool> {
        let mut closed = false;
        if let Some(dialog) = &mut self.panels.settings_window {
            if dialog.navigating() {
                dialog.animate_navigation(now)?;
            }
            if dialog.close_finished() {
                self.panels.settings_window = None;
                crate::settings_view::trim_ephemeral_caches();
                vnotch_rust::sys::memory::trim_working_set_debounced();
                self.view.play_return_bounce(now);
                closed = true;
            }
        }
        Ok(closed)
    }

    fn main_tick_state(&self, now: f64) -> MainTickState {
        let idle = !self.status_moving()
            && !self.workers.glass_dirty
            && self.next_interval(now).is_zero()
            && self
                .workers
                .clock_due
                .is_none_or(|due| self.frame_start < due)
            && !self.feedback_due(now);
        if idle {
            MainTickState::Idle
        } else {
            MainTickState::Busy
        }
    }

    fn settings_frame(&mut self, now: f64) -> Result<bool> {
        let plan = plan_settings_tick(self.settings_navigating(), self.main_tick_state(now));
        if !plan.advance_settings {
            return Ok(false);
        }
        let closed = self.advance_settings_dialog(now)?;
        if closed {
            self.check_visibility(desktop_layer::millis_i64(now))?;
        }
        if plan.skip_main_tick && !closed {
            self.schedule(now);
            return Ok(true);
        }
        Ok(false)
    }

    fn tick_mixer(&mut self, now: f64) -> Option<bool> {
        if let Some(worker) = &self.workers.mixer
            && self.view.target() == NotchView::AudioMixer
        {
            let dragging = self.view.mixer.dragging();
            let changed = worker
                .receive()
                .is_some_and(|snapshot| self.view.mixer.update(snapshot, now));
            if dragging && !self.view.mixer.dragging() {
                // SAFETY: The polled endpoint disappeared while this window owned its slider.
                unsafe {
                    if GetCapture() == self.hwnd {
                        ReleaseCapture();
                    }
                }
            }
            // Paint the last sample before returning to the idle poll interval.
            let active = self.view.running()
                || self.status_moving()
                || self.feedback_due(now)
                || self.clock.animating();
            return Some(changed || active || self.view.mixer.animating(now));
        }
        None
    }

    fn repaint_due(&self) -> bool {
        self.desktop_layer.animating()
            || self.visibility.needs_present()
            || self.status_moving()
            || self.workers.glass_dirty
            || self.clock.animating()
            || self
                .workers
                .clock_due
                .is_some_and(|due| self.frame_start >= due)
    }

    fn handle_timer_completion(&mut self, now: f64) {
        self.hover_due = None;
        self.thumb_hover.cancel(&mut self.view, now);
        self.cancel_gesture();
        self.view.playback.cancel_press(now);
        self.view.navigation.cancel_drag(now);
        self.view.controls.cancel_drag(now);
        self.dismiss_status_menus(now);
        self.panels.tooltip.hide();
        if self.panels.keyboard_focus.is_some() {
            self.panels.keyboard_focus = Some(FocusItem::Completion(0));
        }
        // SAFETY: Release any interrupted input on the main HWND only.
        unsafe {
            if GetCapture() == self.hwnd {
                ReleaseCapture();
            }
        }
        play_completion_sound();
    }

    fn poll_active_tick(&mut self, now: f64) -> bool {
        self.poll_compact_thumb_hover(now)
            || (self.view.camera.polling() && self.view.camera.poll(now))
            || (self.clipboard.active && self.tick_tray(now))
            || self.poll_widgets(now)
            || self.feedback_due(now)
    }

    fn tick_media_player(&mut self, now: f64) {
        if self.view.target() == NotchView::Media
            && let Some(player) = &self.workers.player
        {
            self.view.playback.set_now(now);
            player.tick(&mut self.view.playback);
        }
    }

    fn tick(&mut self, now: f64, ticks: i64) -> Result<bool> {
        self.poll_post_startup_trim();
        if self.startup.is_some() {
            return Ok(true);
        }
        self.workers.spectrum.poll_idle_stop(now);
        if self.view.advance(now, ticks)? {
            self.handle_timer_completion(now);
            return Ok(true);
        }
        if let Some(redraw) = self.tick_mixer(now) {
            let redraw = redraw | self.poll_active_tick(now);
            if !redraw {
                self.schedule(now);
            }
            return Ok(redraw);
        }
        let active = self.poll_active_tick(now);
        let flags = (u8::from(active) * TICK_ACTIVE_POLL)
            | (u8::from(self.view.needs_timer()) * TICK_NEEDS_TIMER)
            | (u8::from(self.repaint_due() || self.view.timer.input().is_some())
                * TICK_REPAINT_DUE);
        if flags == 0 {
            self.schedule(now);
            return Ok(false);
        }
        if tick_media_on_frame(self.view.target(), flags) {
            self.tick_media_player(now);
        }
        Ok(true)
    }

    fn usage_action(&mut self, action: crate::usage_view::Action, now: f64) -> Result<()> {
        if action == crate::usage_view::Action::Settings {
            return self.open_settings(crate::settings_editor::Section::AiUsage, now);
        }
        let Some(host) = self.view.usage.clone() else {
            return Ok(());
        };
        if self
            .workers
            .usage_refresh
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
        {
            return Ok(());
        }
        let worker = std::thread::Builder::new()
            .name("usage-refresh".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                if let Err(error) = host.refresh(true) {
                    crate::media::report(format_args!("Refreshing AI limits: {error}"));
                }
            })?;
        self.workers.usage_refresh = Some(worker);
        let reduced = self.usage_reduced();
        self.view.usage_motion.set_busy(true, (now, reduced));
        Ok(())
    }

    fn page_button_at(&self, frame: &Frame, point: (f64, f64)) -> Option<PageButton> {
        if self.view.running() {
            return None;
        }
        if crate::control_center::Controls::status_hit(&self.view.settings, frame, point, 4) {
            return Some(PageButton::Settings);
        }
        match frame.page {
            NotchView::Camera if camera_hit(point) => Some(PageButton::Camera),
            NotchView::AiUsage => self
                .surface
                .renderer
                .usage_hit_index(point)
                .map(|(slot, action)| PageButton::Usage(slot, action)),
            _ => None,
        }
    }

    fn release_page_button(&mut self, msg: &MSG, now: f64) -> Result<bool> {
        // SAFETY: An older capture-change message can arrive during a new press.
        unsafe {
            if GetCapture() == self.hwnd {
                if msg.message == RELEASE {
                    return Ok(false);
                }
                ReleaseCapture();
            }
        }
        let hit = if msg.message == WM_LBUTTONUP {
            let frame = self.view.frame(now);
            self.page_button_at(&frame, self.notch_point(msg.lParam, frame.width))
        } else {
            None
        };
        if let Some(button) = self.panels.release_button(hit) {
            self.activate_page_button(button, now)?;
        }
        Ok(true)
    }

    fn activate_page_button(&mut self, button: PageButton, now: f64) -> Result<()> {
        match button {
            PageButton::Settings => {
                self.dismiss_status_menus(now);
                self.trigger_control_click(4, now);
                self.open_settings(crate::settings_editor::Section::Appearance, now)?;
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
                let reduced = self.usage_reduced();
                self.view.usage_motion.press(slot, now, reduced);
                self.usage_action(action, now)?;
            }
        }
        Ok(())
    }

    fn press_tab(&mut self, msg: &MSG, now: f64) -> bool {
        let point = self.point(msg.lParam, now);
        let frame = self.view.frame(now);
        let nav = self
            .view
            .navigation
            .press((point.0, point.1 - frame.nav_y), now);
        if !nav
            && (self.view.running()
                || !self.view.controls.press(&self.view.settings, &frame, point))
        {
            self.panels.pressed_button = self.page_button_at(&frame, point);
            if self.panels.pressed_button.is_none() {
                return false;
            }
        }
        self.hover_due = None;
        // SAFETY: This UI thread owns the pressed window and the gesture.
        unsafe { SetCapture(self.hwnd) };
        true
    }

    fn tab_event(&mut self, msg: &MSG, now: f64) -> Result<Option<bool>> {
        if self.panels.pressed_button.is_some() && matches!(msg.message, WM_LBUTTONUP | RELEASE) {
            return self.release_page_button(msg, now).map(Some);
        }
        if msg.message == WM_LBUTTONDOWN && self.view.can_click_nav() && self.press_tab(msg, now) {
            return Ok(Some(true));
        }
        if self.view.controls.pressed() {
            return self.controls_event(msg, now);
        }
        if !self.view.navigation.pressed() {
            return self.tray_event(msg, now);
        }
        match msg.message {
            WM_MOUSEMOVE => {
                let (x, _) = self.point(msg.lParam, now);
                self.view.navigation.move_to(x, now)?;
            }
            WM_LBUTTONUP | RELEASE => {
                return Ok(Some(self.tab_release(now, msg.message == WM_LBUTTONUP)));
            }
            _ => return Ok(None),
        }
        Ok(Some(true))
    }

    fn controls_event(&mut self, msg: &MSG, now: f64) -> Result<Option<bool>> {
        if msg.message == WM_MOUSEMOVE {
            let point = self.point(msg.lParam, now);
            let was_dragging = self.view.controls.dragging();
            self.view.controls.track_menu_motion(point);
            self.view.controls.move_to(point.0, now);
            if !was_dragging && self.view.controls.dragging() {
                self.dismiss_status_menus(now);
            }
            return Ok(Some(true));
        }
        if !matches!(msg.message, WM_LBUTTONUP | RELEASE) {
            return Ok(None);
        }
        let clicked = msg.message == WM_LBUTTONUP;
        // SAFETY: A stale capture-change notification cannot revoke a new Win32 capture.
        unsafe {
            if GetCapture() == self.hwnd {
                if !clicked {
                    return Ok(Some(false));
                }
                ReleaseCapture();
            }
        }
        let pointer = clicked.then(|| {
            let point = self.point(msg.lParam, now);
            self.view.controls.track_menu_motion(point);
            point.0
        });
        let release = self
            .view
            .controls
            .release(&self.view.settings, now, pointer);
        self.apply_controls_release(release, msg, now)?;
        Ok(Some(true))
    }

    fn trigger_control_click(&mut self, id: usize, now: f64) {
        if self.system_menu_open() {
            self.dismiss_system_menu(now);
        }
        if matches!(id, 2 | 4) {
            self.view
                .controls
                .trigger_press(id, now, self.reduced_motion);
        }
        self.play_cue(vnotch_core::audio::InteractionCue::Menu);
    }

    fn apply_controls_release(&mut self, release: Release, msg: &MSG, now: f64) -> Result<()> {
        match release {
            Release::Bluetooth if self.status_hit(msg, now, 0) => {
                self.trigger_control_click(0, now);
                self.toggle_bluetooth(now)?;
            }
            Release::Battery if self.status_hit(msg, now, 1) => {
                self.trigger_control_click(1, now);
                self.toggle_power(now)?;
            }
            // Network and display act on preview mouse-down, before a potential reorder.
            Release::Network | Release::Display => {}
            Release::Settings if self.status_hit(msg, now, 4) => {
                self.activate_page_button(PageButton::Settings, now)?;
            }
            Release::Moved(order) => {
                self.dismiss_status_menus(now);
                self.persist_order(crate::settings::ChromeOrder::Controls(order));
                self.surface.renderer.configure(&self.view.settings);
                self.view.mixer.configure(&self.view.settings);
            }
            _ => self.dismiss_status_menus(now),
        }
        Ok(())
    }

    fn persist_order(&mut self, order: crate::settings::ChromeOrder) {
        order.apply(&mut self.view.settings);
        self.relayout_update();
        if let Some(dialog) = &mut self.panels.settings_window {
            dialog.editor.external_order(&order);
        }
        self.preferences.save_order(order);
    }

    fn tab_release(&mut self, now: f64, clicked: bool) -> bool {
        use super::navigation::Release;
        // SAFETY: Only release capture owned by this window, ignoring old capture notifications.
        unsafe {
            if GetCapture() == self.hwnd {
                if !clicked {
                    return false;
                }
                ReleaseCapture();
            }
        }
        match self.view.navigation.release(now, clicked) {
            Release::Reordered(order) => {
                self.persist_order(crate::settings::ChromeOrder::Tabs(order));
            }
            Release::Click(page) => {
                if page != self.view.target() {
                    crate::sounds::play(
                        &self.view.settings,
                        vnotch_core::audio::InteractionCue::Navigate,
                    );
                    self.view.timer.cancel();
                    self.view.navigate_tab(page, now);
                }
                self.promote_for_interaction(desktop_layer::millis_i64(now));
            }
            Release::Cancel => {}
        }
        true
    }

    fn receive_glass(&mut self) -> bool {
        if let Some((plate, started)) = self
            .workers
            .glass
            .as_ref()
            .and_then(crate::glass::worker::Worker::receive)
            && !self.visibility.hidden()
            && self
                .view
                .settings
                .notch_style
                .eq_ignore_ascii_case("liquidglass")
        {
            self.surface.renderer.set_glass(Some(plate));
            self.workers.glass_dirty = true;
            if let Some(inspector) = &mut self.panels.inspector {
                inspector.glass_frame(started);
            }
            return true;
        }
        false
    }

    fn deferred_startup_event(&mut self, msg: &MSG) -> Result<Option<bool>> {
        if let Some(stage) = self.deferred_startup.expected_stage(msg.wParam) {
                let settings = self.view.settings.clone_clean();
                self.run_deferred_stage(stage, &settings)?;
                match DeferredStartup::next_after(stage) {
                    DeferredStartup::Stage(next) => {
                        self.schedule_deferred_stage(next)?;
                        return Ok(Some(self.deferred_startup == DeferredStartup::Ready));
                    }
                    DeferredStartup::Ready => {
                        self.deferred_startup = DeferredStartup::Ready;
                        return Ok(Some(true));
                    }
                }
            }
        Ok(Some(false))
    }

    fn desktop_event(&mut self, msg: &MSG) -> Result<Option<bool>> {
        if msg.message == DEFERRED_STARTUP {
            return self.deferred_startup_event(msg);
        }
        if msg.message == WM_SETTINGCHANGE {
            self.refresh_motion();
            if msg.wParam == SPI_SETWORKAREA as usize {
                self.reposition(true)?;
            }
            return Ok(Some(true));
        }
        if msg.message == GLASS_FRAME {
            if self.clock.animating() {
                // Leave the plate in the worker until paint so newer frames
                // replace it without posting a wake for each capture.
                self.workers.glass_dirty = true;
                return Ok(Some(false));
            }
            return Ok(Some(self.receive_glass()));
        }
        if msg.message == QUOTA_PREVIEW && !self.probe {
            self.quotas
                .preview(msg.wParam, msg.lParam, crate::usage_view::now_seconds()?);
            return Ok(Some(true));
        }
        Ok(None)
    }

    fn handle_ime(&mut self, msg: &MSG) -> bool {
        let mut composing = IME_COMPOSING.get();
        let gated = step_ime_state(&mut composing, msg.message, msg.wParam);
        IME_COMPOSING.set(composing);
        if gated {
            self.dispatch(msg);
        }
        gated
    }

    fn startup_blocks_input(&self, msg: &MSG, now: f64) -> bool {
        self.startup
            .as_ref()
            .is_some_and(|startup| startup.blocked(now))
            && matches!(
                msg.message,
                0x0100..=0x0109
                    | 0x0200..=0x020e
                    | WM_MOUSELEAVE
                    | RELEASE
                    | windows_sys::Win32::UI::WindowsAndMessaging::WM_HOTKEY
            )
    }

    fn shell_timer(&mut self, wparam: WPARAM, ms: i64) -> Result<Option<bool>> {
        match wparam {
            visibility::POLL => Ok(Some(self.check_visibility(ms)?)),
            desktop_layer::SHELL_LAYER_TIMER => {
                self.check_shell_layer(ms);
                Ok(Some(false))
            }
            desktop_layer::ZORDER_BURST_TIMER => {
                self.tick_zorder_burst(ms);
                Ok(Some(false))
            }
            _ => Ok(None),
        }
    }

    fn text_input_active(&self) -> bool {
        self.view.timer.input().is_some()
            || (self.clipboard.active
                && (self.view.tray.search
                    || !matches!(self.view.tray.overlay, crate::tray::Overlay::None)))
    }

    fn close_open_menus(&mut self, now: f64) -> bool {
        if self.system_menu_open() {
            self.dismiss_system_menu(now);
            return true;
        }
        let control = if self.bluetooth.open() {
            0
        } else if self.power_open() {
            1
        } else if self.network.open() {
            2
        } else if self.display.open() {
            3
        } else {
            return false;
        };
        self.escape_status_menu(control, now);
        true
    }

    fn try_dismiss_with_escape(&mut self, now: f64) -> bool {
        if self.view.navigation.cancel_drag(now) || self.view.controls.cancel_drag(now) {
            // SAFETY: Release capture owned by this window when Escape cancels a chrome drag.
            unsafe {
                if GetCapture() == self.hwnd {
                    ReleaseCapture();
                }
            }
            return true;
        }
        if self.view.timer.input().is_some() {
            self.view
                .timer
                .character_at('\u{1b}', (now, 0), self.reduced_motion);
            return true;
        }
        self.panels.keyboard_focus = None;
        self.panels.tooltip.hide();
        self.hover_due = None;
        self.thumb_hover.cancel(&mut self.view, now);
        if self.clipboard.active && self.try_tray_escape(now) {
            return true;
        }
        if self.close_open_menus(now) {
            return true;
        }
        if !self.inspector_locked() && self.view.target() != NotchView::Compact {
            self.view.timer.cancel();
            self.view.navigate(NotchView::Compact, now);
            return true;
        }
        false
    }

    fn apply_volume_key(&mut self, action: VolumeKeyAction, now: f64, ticks: i64) -> Option<bool> {
        if self.view.target() != NotchView::Compact
            || !self.view.volume.active(now)
            || self.view.running()
        {
            return None;
        }
        let app = &self.view.playback.snapshot.source_app_id;
        if self.probe || app.is_empty() {
            return Some(false);
        }
        self.view.volume.reduced = self.reduced_motion;
        let before = self.view.volume.active_ticks();
        let job = match action {
            VolumeKeyAction::Step(delta) => {
                let Some(job) = self.view.volume.wheel(delta, ticks, now) else {
                    return Some(false);
                };
                job
            }
            VolumeKeyAction::Absolute(pct) => {
                self.view
                    .volume
                    .drag((14.0 + f64::from(pct), 128.0), false, now)
            }
        };
        if self.view.volume.active_ticks() != before {
            self.play_cue(vnotch_core::audio::InteractionCue::Slider);
        }
        self.view.music.cancel_peek();
        self.view.volume.submit(self.hwnd as isize, app, job);
        self.thumb_hover.cancel_enter();
        Some(true)
    }

    fn focus_items(&self, frame: &Frame) -> Vec<FocusItem> {
        if self.view.completion_ready(frame.now) {
            return vec![FocusItem::Completion(0), FocusItem::Completion(1)];
        }
        if frame.page == NotchView::Compact {
            return Vec::new();
        }
        let mut items: Vec<FocusItem> = self
            .view
            .navigation
            .visible_pages()
            .into_iter()
            .map(FocusItem::NavTab)
            .collect();
        if frame.update.is_some() && self.updates.badge_enabled(self.view.update.as_ref()) {
            items.push(FocusItem::Update);
        }
        for id in 0..5 {
            if crate::control_center::Controls::slot_center(&self.view.settings, frame, id)
                .is_some()
            {
                items.push(FocusItem::Control(id));
            }
        }
        let count = match frame.page {
            NotchView::Media => 3,
            NotchView::Camera => 1,
            NotchView::Timer => timer_button_count(self.view.timer.state().is_running),
            NotchView::AiUsage => self.surface.renderer.usage_buttons().len(),
            _ => 0,
        };
        items.extend((0..count).map(|index| FocusItem::PageAction(frame.page, index)));
        items
    }

    fn focus_ring_for(
        &self,
        item: FocusItem,
        frame: &Frame,
        now: f64,
    ) -> Option<crate::motion::FocusRing> {
        let left = (f64::from(super::render::WIDTH) - frame.width) * 0.5;
        let rect = match item {
            FocusItem::NavTab(page) => {
                let (cx, cy) = self.view.navigation.tab_center(page, now)?;
                ([left + cx - 13.0, cy + frame.nav_y - 13.0, 26.0, 26.0], 8.0)
            }
            FocusItem::Update => {
                if !self.updates.badge_enabled(self.view.update.as_ref()) {
                    return None;
                }
                let pose = frame.update?;
                ([left + pose.x - 13.0, pose.y - 13.0, 26.0, 26.0], 8.0)
            }
            FocusItem::Control(id) => {
                let (cx, cy) =
                    crate::control_center::Controls::slot_center(&self.view.settings, frame, id)?;
                let hw = crate::control_center::width(id) * 0.5;
                ([left + cx - hw, cy - 13.0, hw * 2.0, 26.0], 8.0)
            }
            FocusItem::PageAction(page, slot) => {
                if page != frame.page || self.view.running() || self.text_input_active() {
                    return None;
                }
                return self.page_action_ring(slot, frame);
            }
            FocusItem::Completion(slot) => return self.completion_ring(slot, frame, now),
        };
        Some(crate::motion::FocusRing {
            rect: rect.0,
            radius: rect.1,
        })
    }

    fn completion_ring(
        &self,
        slot: u8,
        frame: &Frame,
        now: f64,
    ) -> Option<crate::motion::FocusRing> {
        if !self.view.completion_ready(now) {
            return None;
        }
        let left = (f64::from(super::render::WIDTH) - frame.width) * 0.5;
        let offset = if slot == 0 { 48.0 } else { 22.0 };
        Some(crate::motion::FocusRing {
            rect: [
                left + frame.width - offset - 12.0,
                frame.height / 2.0 - 12.0,
                24.0,
                24.0,
            ],
            radius: 12.0,
        })
    }

    fn page_action_ring(&self, slot: usize, frame: &Frame) -> Option<crate::motion::FocusRing> {
        let center = f64::from(super::render::WIDTH) * 0.5;
        let (rect, radius) = match frame.page {
            NotchView::Media => {
                let start = (f64::from(super::render::WIDTH) - frame.expanded_width()) * 0.5
                    + crate::media::TRACK_LEFT;
                let dx = [16.0, 89.5, 163.0].get(slot).copied()?;
                let y = frame.content_y + if self.view.island { 3.5 } else { 0.0 } + 118.265;
                ([start + dx - 14.0, y - 14.0, 28.0, 28.0], 9.0)
            }
            NotchView::Camera if slot == 0 => (
                [center - 244.0, 36.0, 488.0, (frame.height - 52.0).max(20.0)],
                14.0,
            ),
            NotchView::Timer if slot < timer_button_count(self.view.timer.state().is_running) => {
                let (_, mut rect, radius) = TIMER_BUTTONS[slot];
                rect[0] += center - 300.0;
                (rect, radius)
            }
            NotchView::AiUsage => {
                let (mut rect, _) = *self.surface.renderer.usage_buttons().get(slot)?;
                rect[0] += center - 240.0;
                (rect, 7.0)
            }
            _ => return None,
        };
        Some(crate::motion::FocusRing { rect, radius })
    }

    fn step_keyboard_focus(&mut self, reverse: bool, now: f64) -> bool {
        let frame = self.view.frame(now);
        let items = self.focus_items(&frame);
        if items.is_empty() {
            return false;
        }
        let next = match self
            .panels
            .keyboard_focus
            .and_then(|cur| items.iter().position(|&item| item == cur))
        {
            Some(idx) if reverse => items[(idx + items.len() - 1) % items.len()],
            Some(idx) => items[(idx + 1) % items.len()],
            None if reverse => items[items.len() - 1],
            None => items[0],
        };
        self.panels.keyboard_focus = Some(next);
        true
    }

    fn activate_control_focus(&mut self, id: usize, now: f64) -> Result<bool> {
        self.trigger_control_click(id, now);
        match id {
            0 => self.toggle_bluetooth(now)?,
            1 => self.toggle_power(now)?,
            2 => self.toggle_network(now)?,
            3 => self.toggle_display(now)?,
            4 => self.open_settings(crate::settings_editor::Section::Appearance, now)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn activate_media_action(&mut self, slot: usize, now: f64) -> bool {
        let Some(action) = media_action_for_slot(slot) else {
            return false;
        };
        if !self.probe
            && let Some(player) = &self.workers.player
            && let Some(cmd) = self
                .view
                .playback
                .activate_button(action, now, self.reduced_motion)
        {
            self.play_cue(vnotch_core::audio::InteractionCue::Transport);
            player.send(cmd, &self.view.playback.snapshot.session_key);
            return true;
        }
        false
    }

    fn activate_page_action(&mut self, slot: usize, (now, ticks): (f64, i64)) -> Result<bool> {
        match self.view.target() {
            NotchView::Media => return Ok(self.activate_media_action(slot, now)),
            NotchView::Camera if slot == 0 => self.activate_page_button(PageButton::Camera, now)?,
            NotchView::Timer if slot < timer_button_count(self.view.timer.state().is_running) => {
                let control = TIMER_BUTTONS[slot].0;
                self.view
                    .timer
                    .press_at(control, (now, ticks), self.reduced_motion)?;
                self.view.timer.release_at(now);
                self.play_cue(vnotch_core::audio::InteractionCue::Click);
            }
            NotchView::AiUsage => {
                let Some(button) = resolve_usage_keyboard_button(&self.surface.renderer, slot)
                else {
                    return Ok(false);
                };
                self.activate_page_button(button, now)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn activate_keyboard_focus(&mut self, item: FocusItem, time: (f64, i64)) -> Result<bool> {
        let now = time.0;
        let frame = self.view.frame(now);
        if !self.focus_items(&frame).contains(&item) {
            return Ok(self.step_keyboard_focus(false, now));
        }
        match item {
            FocusItem::NavTab(page) => {
                if page != self.view.target() {
                    self.play_cue(vnotch_core::audio::InteractionCue::Navigate);
                    self.view.timer.cancel();
                    self.view.navigate_tab(page, now);
                    self.promote_for_interaction(desktop_layer::millis_i64(now));
                }
                Ok(true)
            }
            FocusItem::Update => {
                self.activate_update_badge(now)?;
                Ok(true)
            }
            FocusItem::Control(id) => self.activate_control_focus(id, now),
            FocusItem::PageAction(_, slot) => self.activate_page_action(slot, time),
            FocusItem::Completion(slot) => {
                self.view.activate_completion(slot, time)?;
                Ok(true)
            }
        }
    }

    fn handle_focus_key(
        &mut self,
        focus: FocusItem,
        msg: &MSG,
        time: (f64, i64),
    ) -> Result<Option<bool>> {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB,
        };
        let now = time.0;
        match u16::try_from(msg.wParam).ok() {
            Some(VK_ESCAPE) => Ok(Some(self.try_dismiss_with_escape(now))),
            Some(VK_TAB) => Ok(Some(
                self.step_keyboard_focus(tray_win32::modifiers().shift, now),
            )),
            Some(VK_LEFT | VK_RIGHT) => {
                let reverse = msg.wParam == usize::from(VK_LEFT);
                if let FocusItem::NavTab(page) = focus {
                    let next = self.view.navigation.next_tab(page, reverse);
                    self.panels.keyboard_focus = Some(FocusItem::NavTab(next));
                    return Ok(Some(true));
                }
                Ok(Some(self.step_keyboard_focus(reverse, now)))
            }
            Some(VK_RETURN | VK_SPACE) if msg.lParam & (1 << 30) != 0 => Ok(Some(false)),
            Some(VK_RETURN | VK_SPACE) => self.activate_keyboard_focus(focus, time).map(Some),
            _ => Ok(None),
        }
    }

    fn extended_keyboard_navigation(
        &mut self,
        msg: &MSG,
        time: (f64, i64),
    ) -> Result<Option<bool>> {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
        // SAFETY: Ignore a deferred blur after focus has returned to the same window.
        if msg.message == BLUR && unsafe { GetFocus() } == self.hwnd {
            return Ok(Some(false));
        }
        if msg.message == BLUR || msg.message == WM_LBUTTONDOWN {
            self.panels.keyboard_focus = None;
            return Ok(None);
        }
        let Some(focus) = self.panels.keyboard_focus else {
            return Ok(None);
        };
        if msg.message != WM_KEYDOWN || self.view.running() || self.text_input_active() {
            return Ok(None);
        }
        self.handle_focus_key(focus, msg, time)
    }

    fn timer_key(&mut self, vk: u16, now: f64, ticks: i64) -> Option<bool> {
        use crate::tray::TextMove;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            VK_DELETE, VK_END, VK_HOME, VK_LEFT, VK_RIGHT, VK_TAB,
        };
        let mods = tray_win32::modifiers();
        let direction = match vk {
            VK_LEFT => TextMove::Left,
            VK_RIGHT => TextMove::Right,
            VK_HOME => TextMove::Home,
            VK_END => TextMove::End,
            VK_DELETE => {
                self.view.timer.delete_input(mods.control, now);
                return Some(true);
            }
            VK_TAB => {
                self.view.timer.blur((now, ticks), self.reduced_motion);
                self.panels.keyboard_focus = Some(FocusItem::PageAction(NotchView::Timer, 2));
                return Some(self.step_keyboard_focus(mods.shift, now));
            }
            _ => return None,
        };
        self.view.timer.move_input(direction, mods, now);
        Some(true)
    }

    fn accessibility_key(&mut self, msg: &MSG, now: f64, ticks: i64) -> Option<bool> {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_SPACE, VK_TAB};
        if msg.message != WM_KEYDOWN || self.view.running() {
            return None;
        }
        let vk = u16::try_from(msg.wParam).ok()?;
        if vk == VK_ESCAPE {
            return self.try_dismiss_with_escape(now).then_some(true);
        }
        if self.view.timer.input().is_some() {
            return self.timer_key(vk, now, ticks);
        }
        if self.text_input_active() {
            return None;
        }
        if vk == VK_TAB
            && (self.view.target() != NotchView::Compact || self.view.completion_ready(now))
        {
            return Some(self.step_keyboard_focus(tray_win32::modifiers().shift, now));
        }
        if vk == VK_SPACE && self.view.target() == NotchView::Media {
            return Some(msg.lParam & (1 << 30) == 0 && self.activate_media_action(1, now));
        }
        let rtl =
            vnotch_core::i18n::is_rtl_culture(&self.surface.renderer.locale.current_culture());
        self.apply_volume_key(volume_key_action(vk, rtl)?, now, ticks)
    }

    fn system_or_banner(&mut self, msg: &MSG, now: f64, ms: i64) -> Result<Option<bool>> {
        if msg.message == WM_TIMER && self.handle_drop_timer(msg.wParam, now) {
            return Ok(Some(true));
        }
        if msg.message == WM_TIMER
            && let Some(redraw) = self.shell_timer(msg.wParam, ms)?
        {
            return Ok(Some(redraw));
        }
        if msg.message == windows_sys::Win32::UI::WindowsAndMessaging::WM_HOTKEY {
            let changed = if self.invisible_shortcut.matches(msg.wParam, msg.lParam) {
                if self.system_menu_open() {
                    self.dismiss_system_menu(now);
                }
                self.toggle_invisible(now)?
            } else {
                self.clipboard_shortcut(msg, now, ms)?
            };
            return Ok(Some(changed));
        }
        if let Some(redraw) = self.banner_input(msg, now, ms)? {
            return Ok(Some(redraw));
        }
        if msg.message == WM_VNOTCH_WAKE {
            return self.refresh_backends(now, ms).map(Some);
        }
        Ok(None)
    }

    fn event(&mut self, msg: &MSG, elapsed: Duration) -> Result<bool> {
        if let Some(changed) = self.desktop_event(msg)? {
            return Ok(changed);
        }
        let now = elapsed.as_secs_f64() * 1000.0;
        self.panels.last_now = now;
        let ms = i64::try_from(elapsed.as_millis())?;
        if msg.message == SESSION_CHANGE {
            return Ok(self.handle_session_change(msg.wParam, now, ms));
        }
        if self.startup_blocks_input(msg, now) || self.handle_ime(msg) {
            return Ok(false);
        }
        let ticks = i64::try_from(elapsed.as_nanos() / 100)?;
        let had_focus = self.panels.keyboard_focus.is_some();
        if let Some(changed) = self.extended_keyboard_navigation(msg, (now, ticks))? {
            return Ok(changed);
        }
        if let Some(redraw) = self.system_or_banner(msg, now, ms)? {
            return Ok(redraw);
        }
        if let Some(changed) = self.accessibility_key(msg, now, ticks) {
            return Ok(changed);
        }
        let changed = self.pointer_input(msg, now, ticks)?;
        Ok(changed || (had_focus && self.panels.keyboard_focus.is_none()))
    }

    fn glass_input(&mut self, msg: &MSG, now: f64) {
        let data = &self.view.settings;
        if self.probe
            || self.visibility.hidden()
            || !data.liquid_glass.use_gpu_refraction
            || !data.notch_style.eq_ignore_ascii_case("liquidglass")
        {
            return;
        }
        let running = self.workers.glass_pointer.animating();
        match msg.message {
            WM_MOUSEMOVE | WM_LBUTTONDOWN => {
                let frame = self.view.frame(now);
                let (x, y) = self.notch_point(msg.lParam, frame.width);
                let point = (x / frame.width.max(1.0), y / frame.height.max(1.0));
                if msg.message == WM_LBUTTONDOWN {
                    self.workers.glass_pointer.press(point, now);
                } else {
                    self.workers
                        .glass_pointer
                        .move_to(point, msg.wParam & 1 != 0, now);
                }
            }
            WM_LBUTTONUP | RELEASE => self.workers.glass_pointer.release(!outside_shell(), now),
            WM_MOUSELEAVE => self.workers.glass_pointer.release(false, now),
            _ => return,
        }
        if !running {
            self.schedule(now);
        }
    }

    fn wheel_input(&mut self, msg: &MSG, now: f64) -> Option<bool> {
        // Use the same screen point as tray_wheel and wheel coalescing.
        let cursor = unpack(msg.lParam.cast_unsigned());
        let point = (
            f64::from(cursor.x - self.monitor_center.x) / self.surface.scale,
            f64::from(cursor.y - self.monitor_center.y) / self.surface.scale,
        );
        let owner = if self.clipboard.active {
            let local = self.wheel_point(msg.lParam, now);
            match self.tray_hit(local) {
                crate::tray::Hit::Search | crate::tray::Hit::Clear => WheelScrollOwner::TraySearch,
                _ => WheelScrollOwner::TrayContent,
            }
        } else if self.workers.mixer.is_some() {
            WheelScrollOwner::Mixer
        } else {
            WheelScrollOwner::None
        };
        let delta = wheel_delta(msg.wParam);
        let allow_page_flip = allow_wheel_page_flip(&self.view, point, owner, (delta, now));
        let (result, flipped) = route_wheel_input(
            &mut self.view,
            (point, delta),
            (now, self.reduced_motion),
            allow_page_flip,
        );
        if self.view.switching_page() {
            // Consume the rest of this burst while the slide owns the wheel.
            // Otherwise a slow frame can replay old ticks on the destination page.
            coalesce_wheel_delta(self.hwnd, msg);
        }
        if flipped {
            crate::sounds::play(
                &self.view.settings,
                vnotch_core::audio::InteractionCue::Navigate,
            );
        }
        result
    }

    fn show_hidden_settings(&self, msg: &MSG) -> bool {
        msg.message == WM_LBUTTONDOWN
            && self.view.target() == NotchView::Compact
            && !self.view.settings.show_settings_button
            && msg.wParam & 8 != 0
    }

    fn captured_pointer(&mut self, msg: &MSG, now: f64, ticks: i64) -> Result<Option<bool>> {
        if self.gestures.dragging_widget()
            && let Some(changed) = self.widget_event(msg, now)?
        {
            return Ok(Some(changed));
        }
        if let Some(changed) = self.volume_input(msg, now, ticks) {
            return Ok(Some(changed));
        }
        if let Some(redraw) = self.update_input(msg, now)? {
            return Ok(Some(redraw));
        }
        let before = self.view.target();
        if let Some(changed) = self.drag_event(msg, now)? {
            if before != self.view.target() && self.view.target() != NotchView::Compact {
                self.promote_for_interaction(desktop_layer::millis_i64(now));
            }
            return Ok(Some(changed));
        }
        if let Some(changed) = self.gesture_event(msg, now) {
            if !self.gestures.tracking() {
                self.sync_thumb_hover_after_gesture(msg, now);
            }
            return Ok(Some(changed));
        }
        Ok(None)
    }

    fn handoff_blocks_pointer(&self, message: u32, now: f64) -> bool {
        self.panels.spotlight_handoff.is_some_and(|h| h.active(now))
            && matches!(
                message,
                WM_LBUTTONDOWN
                    | WM_LBUTTONUP
                    | WM_RBUTTONDOWN
                    | WM_RBUTTONUP
                    | WM_MOUSEMOVE
                    | WM_MOUSEWHEEL
            )
    }

    fn pre_pointer_cleanup(&mut self, message: u32, now: f64) {
        if matches!(
            message,
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MOUSEWHEEL
        ) {
            self.panels.tooltip.hide();
        }
        if matches!(
            message,
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | RELEASE
        ) {
            self.thumb_hover.cancel_enter();
        }
        if matches!(message, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN)
            && self.system_menu_open()
        {
            self.dismiss_system_menu(now);
        }
    }

    fn pointer_input(&mut self, msg: &MSG, now: f64, ticks: i64) -> Result<bool> {
        if self.handoff_blocks_pointer(msg.message, now) {
            return Ok(false);
        }
        self.pre_pointer_cleanup(msg.message, now);
        self.glass_input(msg, now);
        if let Some(changed) = self.captured_pointer(msg, now, ticks)? {
            return Ok(changed);
        }
        if matches!(msg.message, WM_LBUTTONDOWN | WM_RBUTTONUP) && self.thumbnail_input(msg, now) {
            return Ok(true);
        }
        if self.show_hidden_settings(msg) {
            self.play_cue(vnotch_core::audio::InteractionCue::Menu);
            self.open_settings(crate::settings_editor::Section::Appearance, now)?;
            return Ok(true);
        }
        if msg.message == WM_MOUSEWHEEL
            && let Some(changed) = self.wheel_input(msg, now)
        {
            return Ok(changed);
        }
        let mut hover = self.interactive_hover(msg, now);
        if self.status_pointer(msg, now)? {
            return Ok(true);
        }
        hover |= self.hover_event(msg, now)?;
        if let Some(redraw) = self.tab_event(msg, now)? {
            return Ok(redraw || hover);
        }
        Ok(self.input(msg, now, ticks)? || hover)
    }

    fn volume_input(&mut self, msg: &MSG, now: f64, ticks: i64) -> Option<bool> {
        if self.view.volume.dragging() && ends_volume_drag(msg) {
            // SAFETY: A delayed capture-change message may refer to a preceding gesture.
            if msg.message == RELEASE && unsafe { GetCapture() } == self.hwnd {
                return Some(false);
            }
            self.view.volume.release(now);
            return Some(true);
        }
        if self.view.target() != NotchView::Compact || self.view.completing() {
            return None;
        }
        if msg.message == WM_MOUSEWHEEL {
            return Some(self.volume_wheel(wheel_delta(msg.wParam), ticks, now));
        }
        if msg.message != WM_LBUTTONDOWN
            && !(msg.message == WM_MOUSEMOVE && self.view.volume.dragging())
        {
            return None;
        }
        if self.view.volume.active(now) && !self.probe && self.drag_volume(msg, now) {
            return Some(true);
        }
        if msg.message == WM_LBUTTONDOWN {
            self.view.volume.suppress(ticks);
        }
        None
    }

    fn volume_wheel(&mut self, delta: i16, ticks: i64, now: f64) -> bool {
        self.view.wheel(delta, now);
        let app = &self.view.playback.snapshot.source_app_id;
        if self.probe
            || self.view.settings.enable_hover_expand
            || self.gestures.tracking()
            || !self.view.music.active()
            || !self
                .view
                .accepts_device(vnotch_core::platform::CompactPillSlot::Volume, now)
            || app.is_empty()
        {
            return false;
        }
        self.view.volume.reduced = self.reduced_motion;
        let before = self.view.volume.active_ticks();
        let Some(job) = self.view.volume.wheel(delta, ticks, now) else {
            return false;
        };
        if self.view.volume.active_ticks() != before {
            self.play_cue(vnotch_core::audio::InteractionCue::Slider);
        }
        self.view.music.cancel_peek();
        self.view.volume.submit(self.hwnd as isize, app, job);
        self.thumb_hover.cancel_enter();
        true
    }

    fn drag_volume(&mut self, msg: &MSG, now: f64) -> bool {
        let frame = self.view.frame(now);
        let (x, y) = self.notch_point(msg.lParam, frame.width);
        let inside =
            (14.0..=frame.width - 14.0).contains(&x) && (y - frame.height * 0.5).abs() <= 20.0;
        if !self.view.volume.dragging()
            && (msg.message != WM_LBUTTONDOWN || !inside || !self.view.volume.begin_drag(self.hwnd))
        {
            return false;
        }
        let rtl =
            vnotch_core::i18n::is_rtl_culture(&self.surface.renderer.locale.current_culture());
        let before = self.view.volume.active_ticks();
        let job = self.view.volume.drag((x, frame.width), rtl, now);
        if self.view.volume.active_ticks() != before {
            self.play_cue(vnotch_core::audio::InteractionCue::Slider);
        }
        self.view.volume.submit(
            self.hwnd as isize,
            &self.view.playback.snapshot.source_app_id,
            job,
        );
        true
    }

    fn thumb_hover_flags(&self, wparam: usize) -> u8 {
        let mut flags = 0_u8;
        if self.startup.is_some() || self.panels.spotlight_owns_notch {
            flags |= THUMB_BLOCKED;
        }
        if self.gestures.tracking() {
            flags |= THUMB_GESTURE;
        } else if self.suppress_hover() {
            flags |= THUMB_SUPPRESSED;
        }
        if wparam & 0x0013 != 0 {
            flags |= THUMB_BUTTON_HELD;
        }
        flags
    }

    fn live_notch_cursor(&self, width: f64) -> Option<(f64, f64)> {
        if self.surface.scale <= 0.0 || ANCHOR.get().is_none() {
            return None;
        }
        let mut cursor = POINT::default();
        // SAFETY: GetCursorPos synchronously writes to the local POINT.
        if unsafe { GetCursorPos(&raw mut cursor) == 0 } {
            return None;
        }
        Some(screen_cursor_to_notch(
            cursor,
            self.monitor_center,
            (width, self.surface.scale, self.view.island),
        ))
    }

    fn poll_compact_thumb_hover(&mut self, now: f64) -> bool {
        if self.thumb_hover.enter_deadline().is_none()
            && !self.view.music.thumbnail_hovered()
            && self.view.music.hover_deadline().is_none()
        {
            return false;
        }
        let leave_due = self.view.music.hover_deadline().filter(|&due| now >= due);
        if leave_due.is_some() {
            self.view.music.defer_thumbnail_hover_leave(now);
        }
        let frame = self.view.frame(now);
        let cursor = self.live_notch_cursor(frame.width);
        let flags = self.thumb_hover_flags(0);
        let changed =
            self.thumb_hover
                .on_timer(&mut self.view, (&frame, cursor), (now, leave_due, flags));
        if self.thumb_hover.enter_deadline().is_some() || self.view.music.hover_deadline().is_some()
        {
            self.schedule(now);
        }
        changed
    }

    fn sync_thumb_hover_after_gesture(&mut self, msg: &MSG, now: f64) {
        if self.view.target() != NotchView::Compact {
            self.thumb_hover.cancel(&mut self.view, now);
            return;
        }
        if !self.view.music.thumbnail_hovered()
            || !matches!(
                msg.message,
                WM_LBUTTONUP | RELEASE | windows_sys::Win32::UI::WindowsAndMessaging::WM_CANCELMODE
            )
        {
            return;
        }
        let frame = self.view.frame(now);
        let point = (msg.message == WM_LBUTTONUP)
            .then(|| self.notch_point(msg.lParam, frame.width))
            .or_else(|| self.live_notch_cursor(frame.width));
        let flags = self.thumb_hover_flags(0);
        self.thumb_hover
            .on_pointer(&mut self.view, (&frame, point), (now, flags));
        if self.view.music.hover_deadline().is_some() {
            self.schedule(now);
        }
    }

    fn interactive_hover(&mut self, msg: &MSG, now: f64) -> bool {
        if !matches!(msg.message, WM_MOUSEMOVE | WM_MOUSELEAVE) {
            return false;
        }
        if self.view.running() && msg.message != WM_MOUSELEAVE {
            self.thumb_hover.cancel_enter();
            return false;
        }
        let over = msg.message == WM_MOUSEMOVE;
        let frame = self.view.frame(now);
        let point = over.then(|| self.notch_point(msg.lParam, frame.width));
        self.sync_cursor(&frame, point);
        let reduced = self.reduced_motion;
        let nav_pt = point
            .filter(|_| frame.page != NotchView::Compact)
            .map(|(x, y)| (x, y - frame.nav_y));
        let mut changed = self.view.navigation.hover(nav_pt, now, reduced);
        let flags = self.thumb_hover_flags(if over { msg.wParam } else { 0 });
        changed |= self
            .thumb_hover
            .on_pointer(&mut self.view, (&frame, point), (now, flags));
        if self.thumb_hover.enter_deadline().is_some() || self.view.music.hover_deadline().is_some()
        {
            self.schedule(now);
        }
        if self.view.completion_ready(now) {
            let slot = point.and_then(|pt| self.view.completion_hit(pt, now));
            self.view.completion_actions.hover(slot, now, reduced);
            return true;
        }
        changed |= self
            .view
            .controls
            .hover((&self.view.settings, &frame), point, (now, reduced));
        changed |= self.page_hover(msg, &frame, (point, now));
        changed
    }

    fn sync_cursor(&self, frame: &Frame, point: Option<(f64, f64)>) {
        let mut flags = 0_u8;
        if self.view.navigation.dragging() || self.view.controls.dragging() {
            flags |= CURSOR_FLAG_DRAG;
        }
        if self.surface.renderer.quota.is_some() {
            flags |= CURSOR_FLAG_QUOTA;
        }
        if let Some(pt) = point {
            flags |= self.page_cursor_flag(frame.page, pt);
        }
        let next = resolve_cursor(frame, &self.view, (point, flags));
        if CURSOR_KIND.replace(next) != next && point.is_some() {
            // SAFETY: `cursor_resource` returns a standard Win32 IDC_* constant for `LoadCursorW`.
            unsafe {
                SetCursor(LoadCursorW(null_mut(), cursor_resource(next)));
            }
        }
    }

    fn page_cursor_flag(&self, page: NotchView, pt: (f64, f64)) -> u8 {
        match page {
            NotchView::Timer
                if self.view.timer.input().is_some()
                    && (self.view.timer.field.dragging
                        || Control::at(pt.0, pt.1) == Control::Edit) =>
            {
                CURSOR_FLAG_IBEAM
            }
            NotchView::AiUsage if self.surface.renderer.usage_hit_index(pt).is_some() => {
                CURSOR_FLAG_HAND
            }
            NotchView::Secondary => {
                use crate::tray::Hit;
                match self.tray_hit(pt) {
                    Hit::Search | Hit::LabelField | Hit::ResetField => CURSOR_FLAG_IBEAM,
                    Hit::Background | Hit::Backdrop => 0,
                    _ => CURSOR_FLAG_HAND,
                }
            }
            _ => 0,
        }
    }

    fn page_hover(
        &mut self,
        msg: &MSG,
        frame: &Frame,
        (point, now): (Option<(f64, f64)>, f64),
    ) -> bool {
        let reduced = self.reduced_motion;
        let target = self.view.target();
        let media_pt = (target == NotchView::Media && point.is_some())
            .then(|| self.media_point(msg.lParam, now));
        let mut changed = self.view.playback.hover(media_pt, now, reduced);
        let widget_over = target == NotchView::Media
            && !self.view.playback.lyrics.active()
            && point.is_some_and(|pt| frame.right_column(pt));
        if let Some(widgets) = self.surface.renderer.widgets_mut() {
            let mode = self.view.visible_widget();
            let over_w = widget_over && crate::widgets::widget_hover_allowed(mode);
            changed |= widgets.hover.set(over_w, mode, (now, reduced));
        }
        let timer_pt = point.filter(|_| target == NotchView::Timer);
        changed |= self.view.timer.hover(timer_pt, now, reduced);
        let cam_over = target == NotchView::Camera && point.is_some_and(camera_hit);
        changed |= self.view.camera.set_hover(cam_over, (now, reduced));
        let usage_slot = point
            .filter(|_| target == NotchView::AiUsage)
            .and_then(|pt| self.surface.renderer.usage_hit_index(pt).map(|(i, _)| i));
        let usage_reduced = self.usage_reduced();
        changed |= self.view.usage_motion.hover(usage_slot, now, usage_reduced);
        changed
    }

    fn activate_media_source(&self) {
        if !self.probe
            && self.view.playback.active()
            && let Some(player) = &self.workers.player
        {
            player.activate(&self.view.playback.snapshot.session_key);
        }
    }

    fn toggle_media_pin(&mut self, now: f64) {
        if self.system_menu_open() {
            self.dismiss_system_menu(now);
        }
        let data = &self.view.settings;
        let snapshot = &self.view.playback.snapshot;
        if !self.probe
            && !snapshot.session_key.is_empty()
            && let Some(player) = &self.workers.player
        {
            let pinned = player.toggle_pin(
                &snapshot.session_key,
                data.keep_media_pinned_on_track_change,
            );
            self.view
                .playback
                .set_pin(pinned, (!self.reduced_motion).then_some(now));
        }
    }

    fn apply_thumbnail_click(&mut self, message: u32, compact: bool, now: f64) -> bool {
        if message == WM_RBUTTONUP {
            self.dismiss_status_menus(now);
            self.toggle_media_pin(now);
        } else if compact {
            if compact_thumbnail_click_blocked(&self.view) {
                return false;
            }
            self.dismiss_status_menus(now);
            self.thumb_hover.cancel(&mut self.view, now);
            self.view.toggle(now);
            self.promote_for_interaction(desktop_layer::millis_i64(now));
        } else {
            self.dismiss_status_menus(now);
            self.activate_media_source();
        }
        true
    }

    fn thumbnail_input(&mut self, msg: &MSG, now: f64) -> bool {
        if self.view.running()
            || self.view.completing()
            || (msg.message == WM_LBUTTONDOWN && self.can_capture_second_tap(now))
        {
            return false;
        }
        let frame = self.view.frame(now);
        let point = self.notch_point(msg.lParam, frame.width);
        if should_activate_track_text(
            msg.message,
            &frame,
            &self.view.playback,
            (self.view.island, point),
        ) {
            self.dismiss_status_menus(now);
            self.activate_media_source();
            return true;
        }
        if !crate::media::thumbnail_hit(&frame, self.view.island, point) {
            return false;
        }
        self.apply_thumbnail_click(msg.message, frame.page == NotchView::Compact, now)
    }

    fn status_hit(&mut self, msg: &MSG, now: f64, id: usize) -> bool {
        let point = self.point(msg.lParam, now);
        let frame = self.view.frame(now);
        crate::control_center::Controls::status_hit(&self.view.settings, &frame, point, id)
    }

    fn status_pointer(&mut self, msg: &MSG, now: f64) -> Result<bool> {
        if !matches!(msg.message, WM_LBUTTONDOWN | WM_RBUTTONDOWN) || self.view.running() {
            return Ok(false);
        }
        let point = self.point(msg.lParam, now);
        let frame = self.view.frame(now);
        let id = crate::control_center::Controls::hit_control(&self.view.settings, &frame, point);
        match id {
            Some(id @ (2 | 3)) => {
                if msg.message == WM_LBUTTONDOWN {
                    self.press_tab(msg, now);
                }
                self.activate_control_focus(id, now)
            }
            Some(4) if msg.message == WM_RBUTTONDOWN => {
                self.activate_page_button(PageButton::Settings, now)?;
                Ok(true)
            }
            _ => {
                if id.is_none() || id == Some(4) {
                    self.dismiss_status_menus(now);
                }
                Ok(false)
            }
        }
    }

    fn cancel_notch_drag(&mut self) {
        if self.notch_drag.take().is_some() {
            // SAFETY: Only release capture owned by this thread's notch HWND.
            unsafe {
                if GetCapture() == self.hwnd {
                    ReleaseCapture();
                }
            }
        }
    }

    fn reposition(&mut self, cancel_drag: bool) -> Result<()> {
        if cancel_drag {
            self.cancel_notch_drag();
        }
        self.cancel_gesture();
        self.panels.tooltip.hide_now();
        // A new monitor can use a different DXGI adapter, even at the same DPI.
        self.workers.glass = None;
        self.workers.glass_pointer.hide();
        self.close_system_menu();
        self.close_status_menus();
        self.clear_banner();
        self.workers.session_unlock.discard_backup();
        self.surface = Surface::new(self.hwnd, self.view.island)?;
        self.surface.renderer.configure(&self.view.settings);
        self.view.mixer.configure(&self.view.settings);
        self.select_display(&self.view.settings.clone_clean());
        Ok(())
    }

    fn handle_resume(&mut self) -> Result<()> {
        if let Some(worker) = &self.workers.battery {
            worker.refresh();
        }
        self.refresh_motion();
        self.desktop_layer.explorer_changed(self.hwnd);
        self.reposition(true)
    }

    fn input(&mut self, msg: &MSG, now: f64, ticks: i64) -> Result<bool> {
        match msg.message {
            WM_MOUSELEAVE | WM_MOUSEMOVE | WM_MOUSEWHEEL
                if self.workers.mixer.is_some() && !self.view.running() =>
            {
                return self.mixer_pointer(msg, now);
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE | RELEASE => {
                return self.pointer(msg, now, ticks);
            }
            WM_TIMER if msg.wParam == TIMER && self.settings_frame(now)? => return Ok(false),
            WM_TIMER if msg.wParam == TIMER => return self.tick(now, ticks),
            WM_CHAR if self.view.timer.input().is_some() => {
                self.timer_char(msg.wParam, (now, ticks));
            }
            BLUR if self.view.timer.input().is_some() => {
                self.view.timer.blur((now, ticks), self.reduced_motion);
            }
            windows_sys::Win32::UI::WindowsAndMessaging::WM_TIMECHANGE | RESTORE_ANCHOR => {
                return Ok(true);
            }
            POWER_CHANGED => {
                if let Some(worker) = &self.workers.battery {
                    worker.refresh();
                }
                return Ok(false);
            }
            RESUME => self.handle_resume()?,
            REPOSITION => self.reposition(msg.wParam == 0)?,
            _ => {
                self.dispatch(msg);
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn timer_char(&mut self, wparam: usize, time: (f64, i64)) {
        let Some(ch) = tray_win32::decode_character(&mut self.panels.timer_high_surrogate, wparam)
        else {
            return;
        };
        let timer = &mut self.view.timer;
        match ch {
            '\u{3}' | '\u{18}' if !timer.selected_text().is_empty() => {
                match tray_win32::copy_text(self.hwnd, timer.selected_text()) {
                    Ok(()) if ch == '\u{18}' => timer.delete_input(false, time.0),
                    Ok(()) => {}
                    Err(error) => {
                        crate::media::report(format_args!("Copy timer selection: {error}"));
                    }
                }
            }
            '\u{16}' => match tray_win32::paste(self.hwnd) {
                Ok(value) => timer.insert_input(&value, time.0),
                Err(error) => crate::media::report(format_args!("Paste timer duration: {error}")),
            },
            _ => timer.character_at(ch, time, self.reduced_motion),
        }
    }

    fn refresh_battery(&mut self, now: f64) -> bool {
        let mut battery = false;
        if let Some(value) = self
            .workers
            .battery
            .as_ref()
            .and_then(crate::battery::Worker::receive)
        {
            battery = self.view.target() != NotchView::Compact
                && self.view.settings.show_battery_indicator;
            let charge = self.view.battery.update(value, now);
            battery |= self.refresh_motion();
            if let Some(charge) = charge
                && self.view.settings.show_system_notifications
                && !self.visibility.hidden()
                && !self.panels.spotlight_owns_notch
                && !self
                    .startup
                    .as_ref()
                    .is_some_and(|startup| startup.blocked(now))
            {
                battery |= self
                    .surface
                    .renderer
                    .show_charge(&mut self.view, charge, now)
                    .unwrap_or_else(|error| {
                        crate::media::report(format_args!("Charging notification: {error}"));
                        false
                    });
            }
        }
        battery
    }

    pub(super) fn refresh_motion(&mut self) -> bool {
        let reduced = reduce_motion(&self.view) || self.inspector_reduced_motion();
        let changed = self.reduced_motion != reduced;
        self.reduced_motion = reduced;
        self.view.set_reduced(reduced);
        self.gestures.set_reduced(reduced);
        changed
    }

    fn refresh_usage_motion(&mut self, now: f64) -> bool {
        let usage = self.receive_usage();
        let busy = self.sync_usage_busy(now);
        let reduced = self.usage_reduced();
        if usage
            && let Some(host) = &self.view.usage
            && let Err(error) = self.view.usage_motion.sync_quotas(
                &host.snapshot(),
                &self.view.settings,
                (now, reduced),
            )
        {
            crate::media::report(format_args!("AI usage bar tween: {error}"));
        }
        usage || busy
    }

    fn refresh_volume(&mut self, now: f64) -> bool {
        let volume = self.view.volume.receive(
            self.hwnd as isize,
            &self.view.playback.snapshot.source_app_id,
            now,
        );
        if volume && self.view.volume.active(now) {
            self.thumb_hover.cancel_enter();
        }
        volume
    }

    fn refresh_backends(&mut self, now: f64, ms: i64) -> Result<bool> {
        // All queues share the same wake message. Drain every queue, even when
        // an earlier backend has already requested a repaint.
        let clipboard = self.refresh_clipboard(now);
        let battery = self.refresh_battery(now);
        let weather = self.refresh_weather();
        let usage = self.refresh_usage_motion(now);
        let network = self.refresh_network(now);
        let bluetooth = self.bluetooth.refresh();
        let display = self.refresh_display(now);
        let notification = self.refresh_notifications(now, ms)?;
        let device = self.refresh_device_notice(now);
        // Keep the indicator current for the next reveal without waking a hidden notch.
        let privacy =
            self.view.privacy.receive(self.view.camera.polling(), now) && !self.visibility.hidden();
        let media = self.refresh_player(now);
        let volume = self.refresh_volume(now);
        let foreground = self.refresh_foreground(ms)?;
        let visibility = media && self.check_visibility(ms)?;
        Ok(media
            || volume
            || clipboard
            || bluetooth
            || device
            || display
            || network
            || weather
            || usage
            || battery
            || notification
            || privacy
            || foreground
            || visibility)
    }

    fn refresh_device_notice(&mut self, now: f64) -> bool {
        let Some(connection) = self
            .workers
            .device_watcher
            .as_ref()
            .and_then(crate::bluetooth_worker::Watcher::latest)
        else {
            return false;
        };
        self.bluetooth.device_changed();
        if let Some(worker) = &self.workers.battery
            && !worker.source.is_empty()
        {
            worker.refresh();
        }
        if !self.view.settings.show_system_notifications
            || self.visibility.hidden()
            || self.panels.spotlight_owns_notch
            || self
                .startup
                .as_ref()
                .is_some_and(|startup| startup.blocked(now))
        {
            return false;
        }
        self.surface
            .renderer
            .show_device(&mut self.view, connection, now)
            .unwrap_or_else(|error| {
                crate::media::report(format_args!("Bluetooth notification: {error}"));
                false
            })
    }

    fn refresh_player(&mut self, now: f64) -> bool {
        let trace_active = self.trace_active();
        let Some(player) = &mut self.workers.player else {
            return false;
        };
        let playback = &mut self.view.playback;
        let had_art = playback.artwork.current.is_some();
        let before = (playback.key(), playback.artwork.revision);
        player.refresh(playback, &mut self.view.volume, (now, self.reduced_motion));
        if before == (playback.key(), playback.artwork.revision) {
            return false;
        }
        if !had_art && playback.artwork.current.is_some() {
            self.view
                .music
                .trigger_thumbnail_reveal(now, self.reduced_motion);
        }
        self.view.music.update(&playback.snapshot, now);
        if self.view.target() == NotchView::Media {
            player.tick(&mut self.view.playback);
        } else if !self.probe || trace_active {
            player.sync_lyrics(
                &mut self.view.playback,
                crate::lyrics::Presentation {
                    expanded: false,
                    reduced: self.reduced_motion,
                },
            );
        }
        matches!(self.view.target(), NotchView::Media | NotchView::Compact)
    }

    fn dispatch(&mut self, msg: &MSG) {
        if msg.message == CLIPBOARD_RELEASE {
            self.release_clipboard();
            return;
        }
        // SAFETY: The message was read from this thread's queue.
        unsafe {
            TranslateMessage(msg);
            DispatchMessageW(msg);
        }
    }
}

const TICK_ACTIVE_POLL: u8 = 1;
const TICK_NEEDS_TIMER: u8 = 2;
const TICK_REPAINT_DUE: u8 = 4;

fn tick_media_on_frame(target: NotchView, active_flags: u8) -> bool {
    target == NotchView::Media && active_flags != 0
}

fn compact_thumbnail_click_blocked(view: &MainView) -> bool {
    view.settings.enable_gesture_controls && view.playback.active()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MainTickState {
    Idle,
    Busy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SettingsTickPlan {
    advance_settings: bool,
    skip_main_tick: bool,
}

fn take_ready_hover_due(due: &mut Option<(bool, f64)>, running: bool) -> Option<(bool, f64)> {
    (!running).then(|| due.take()).flatten()
}

fn plan_settings_tick(settings_navigating: bool, main: MainTickState) -> SettingsTickPlan {
    SettingsTickPlan {
        advance_settings: settings_navigating,
        skip_main_tick: settings_navigating && main == MainTickState::Idle,
    }
}

fn choose_base_interval(
    popup_animating: bool,
    animation_period: Duration,
    main_interval: Duration,
) -> Duration {
    if popup_animating {
        animation_period
    } else {
        main_interval
    }
}

fn should_activate_track_text(
    message: u32,
    frame: &Frame,
    playback: &crate::media::Playback,
    (island, point): (bool, (f64, f64)),
) -> bool {
    message == WM_LBUTTONDOWN
        && playback.active()
        && crate::media::track_text_hit(frame, island, point)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VolumeKeyAction {
    Step(i16),
    Absolute(u8),
}

fn ends_volume_drag(msg: &MSG) -> bool {
    matches!(msg.message, WM_LBUTTONUP | RELEASE)
        || (msg.message == WM_MOUSEMOVE && msg.wParam & 1 == 0)
}

fn volume_key_action(vk: u16, rtl: bool) -> Option<VolumeKeyAction> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        VK_DOWN, VK_END, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_UP,
    };
    let dir = if rtl { -1 } else { 1 };
    match vk {
        VK_LEFT => Some(VolumeKeyAction::Step(-120 * dir)),
        VK_RIGHT => Some(VolumeKeyAction::Step(120 * dir)),
        VK_DOWN => Some(VolumeKeyAction::Step(-120)),
        VK_UP => Some(VolumeKeyAction::Step(120)),
        VK_NEXT => Some(VolumeKeyAction::Step(-240)),
        VK_PRIOR => Some(VolumeKeyAction::Step(240)),
        VK_HOME => Some(VolumeKeyAction::Absolute(0)),
        VK_END => Some(VolumeKeyAction::Absolute(100)),
        _ => None,
    }
}

const CURSOR_FLAG_DRAG: u8 = 1 << 0;
const CURSOR_FLAG_QUOTA: u8 = 1 << 1;
const CURSOR_FLAG_IBEAM: u8 = 1 << 2;
const CURSOR_FLAG_HAND: u8 = 1 << 3;

fn outside_rect(rect: RECT, x: i32, y: i32) -> bool {
    x < rect.left || x >= rect.right || y < rect.top || y >= rect.bottom
}

fn expanded_cursor_hand(frame: &Frame, view: &MainView, pt: (f64, f64)) -> bool {
    view.navigation.hit((pt.0, pt.1 - frame.nav_y)).is_some()
        || crate::control_center::Controls::hit_control(&view.settings, frame, pt).is_some()
        || (frame.page == NotchView::Media && media_interactive_hit(frame, view, pt))
        || (frame.page == NotchView::Camera && camera_hit(pt))
        || (frame.page == NotchView::AudioMixer && view.mixer.interactive(pt, frame.now))
        || (frame.page == NotchView::Timer
            && match Control::at(pt.0, pt.1) {
                Control::None => false,
                Control::Step(_) => !view.timer.state().is_running,
                _ => true,
            })
}

fn resolve_cursor(
    frame: &Frame,
    view: &MainView,
    (point, flags): (Option<(f64, f64)>, u8),
) -> CursorKind {
    if flags & CURSOR_FLAG_DRAG != 0 {
        return CursorKind::SizeWe;
    }
    let Some(pt) = point.filter(|_| flags & CURSOR_FLAG_QUOTA == 0) else {
        return CursorKind::Arrow;
    };
    if flags & CURSOR_FLAG_IBEAM != 0 {
        return CursorKind::IBeam;
    }
    if frame.update.is_some_and(|pose| pose.hit(pt)) {
        return if view.update.as_ref().is_some_and(|b| b.installing) {
            CursorKind::Wait
        } else {
            CursorKind::Hand
        };
    }
    if view.completing() {
        return if view.completion_hit(pt, frame.now).is_some() {
            CursorKind::Hand
        } else {
            CursorKind::Arrow
        };
    }
    if frame.page == NotchView::Compact
        || flags & CURSOR_FLAG_HAND != 0
        || expanded_cursor_hand(frame, view, pt)
    {
        CursorKind::Hand
    } else {
        CursorKind::Arrow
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

fn media_interactive_hit(frame: &Frame, view: &MainView, pt: (f64, f64)) -> bool {
    let media_hit = crate::media::hit(media_local_point(frame, view, pt));
    frame.right_column(pt)
        || crate::media::thumbnail_hit(frame, view.island, pt)
        || (view.playback.active() && crate::media::track_text_hit(frame, view.island, pt))
        || media_hit
            .is_some_and(|action| action != TransportAction::Seek || view.playback.can_seek())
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
