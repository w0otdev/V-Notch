//! Register as a child of window.rs so the preview's Surface remains private.
use super::{Surface, frame_clock::FrameClock};
use crate::{
    Result,
    clock::Clip,
    dialogs::{Confirmation, DialogView, Icon},
    update::{Presenter, ProgressView, Status},
};
use image::RgbaImage;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::{cell::Cell, io, ptr::null_mut, time::Instant};
use vnotch_core::audio::InteractionCue;
use vnotch_core::i18n::LocaleService;
use vnotch_core::settings::NotchSettings;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{
            EnableWindow, GetCapture, GetKeyState, IsWindowEnabled, ReleaseCapture, SetCapture,
            SetFocus, VK_SHIFT,
        },
        Shell::ShellExecuteW,
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWL_STYLE,
            GWLP_USERDATA, GetCursorPos, GetMessagePos, GetWindowLongPtrW, GetWindowRect, HTBOTTOM,
            HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT,
            HTTOPRIGHT, IDC_ARROW, IDC_HAND, IDC_IBEAM, IDOK, IsWindow, IsWindowVisible, KillTimer,
            LoadCursorW, MB_ICONERROR, MB_ICONWARNING, MB_OKCANCEL, MESSAGEBOX_STYLE, MINMAXINFO,
            MSG, MessageBoxW, PM_REMOVE, PeekMessageW, PostMessageW, PostQuitMessage,
            RegisterClassW, SW_SHOW, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
            SendMessageW, SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
            SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage, WM_APP, WM_CAPTURECHANGED,
            WM_CHAR, WM_CLOSE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_EXITSIZEMOVE, WM_GETMINMAXINFO,
            WM_IME_CHAR, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP,
            WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCALCSIZE, WM_NCHITTEST,
            WM_NCLBUTTONDOWN, WM_SETCURSOR, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW, WS_EX_APPWINDOW,
            WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_THICKFRAME,
        },
    },
};
use windows_sys::core::w;
#[path = "setup_win32.rs"]
mod setup_win32;
pub use setup_win32::run_setup;

const CLOSE: u32 = WM_APP + 141;
const REPOSITION: u32 = WM_APP + 142;
const RELEASE: u32 = WM_APP + 144;
const RESIZED: u32 = WM_APP + 145;
const BLUR: u32 = WM_APP + 146;
const MOTION: u32 = WM_APP + 147;
const LEAVE: u32 = 0x02A3;
const TICK: usize = 1;
pub type Palette = [[u8; 3]; 3];

thread_local! {
    static AUX_CURSOR: Cell<u8> = const { Cell::new(0) };
}

fn aux_cursor_resource(code: u8) -> *const u16 {
    match code {
        1 => IDC_HAND,
        2 => IDC_IBEAM,
        _ => IDC_ARROW,
    }
}

fn set_aux_cursor(code: u8) {
    if AUX_CURSOR.replace(code) != code {
        // SAFETY: Standard system cursor resource on the UI thread.
        unsafe {
            SetCursor(LoadCursorW(null_mut(), aux_cursor_resource(code)));
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn resize_hit(hwnd: HWND, l: LPARAM) -> LRESULT {
    let mut rect = RECT::default();
    // SAFETY: hwnd belongs to the current window procedure and rect is writable.
    let dpi = unsafe {
        GetWindowRect(hwnd, &raw mut rect);
        GetDpiForWindow(hwnd)
    };
    let POINT { x, y } = super::unpack(l.cast_unsigned());
    let edge = 6 * i32::try_from(dpi).unwrap_or(96) / 96;
    let hit = match (
        x < rect.left + edge,
        x >= rect.right - edge,
        y < rect.top + edge,
        y >= rect.bottom - edge,
    ) {
        (true, _, true, _) => HTTOPLEFT,
        (_, true, true, _) => HTTOPRIGHT,
        (true, _, _, true) => HTBOTTOMLEFT,
        (_, true, _, true) => HTBOTTOMRIGHT,
        (true, _, _, _) => HTLEFT,
        (_, true, _, _) => HTRIGHT,
        (_, _, true, _) => HTTOP,
        (_, _, _, true) => HTBOTTOM,
        _ => HTCLIENT,
    };
    isize::try_from(hit).unwrap_or_default()
}

fn sizing(info: &mut MINMAXINFO, dpi: u32) {
    let dpi = i32::try_from(dpi).unwrap_or(96);
    info.ptMinTrackSize = POINT {
        x: 520 * dpi / 96,
        y: 420 * dpi / 96,
    };
    info.ptMaxTrackSize = POINT {
        x: 1100 * dpi / 96,
        y: 850 * dpi / 96,
    };
}

fn reposition(hwnd: HWND, r: RECT) {
    // SAFETY: The coordinates are copied during this synchronous call.
    unsafe {
        SetWindowPos(
            hwnd,
            null_mut(),
            r.left,
            r.top,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

fn ime_procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    // SAFETY: GWLP_USERDATA stores only a 0/1 IME composition flag for this
    // auxiliary HWND, and PostMessageW queues only integer character units.
    unsafe {
        match msg {
            WM_IME_STARTCOMPOSITION => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 1);
                None
            }
            WM_IME_ENDCOMPOSITION => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                None
            }
            WM_KILLFOCUS => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                PostMessageW(hwnd, BLUR, 0, 0);
                None
            }
            WM_IME_CHAR => {
                PostMessageW(hwnd, WM_CHAR, w, l);
                Some(0)
            }
            _ => None,
        }
    }
}

fn framed_procedure(hwnd: HWND, msg: u32, l: LPARAM) -> Option<LRESULT> {
    // SAFETY: MINMAXINFO in lParam is borrowed only during this synchronous callback.
    unsafe {
        if GetWindowLongPtrW(hwnd, GWL_STYLE).cast_unsigned() & WS_THICKFRAME as usize == 0 {
            return None;
        }
        match msg {
            WM_NCCALCSIZE => Some(0),
            WM_GETMINMAXINFO if l != 0 => {
                sizing(&mut *(l as *mut MINMAXINFO), GetDpiForWindow(hwnd));
                Some(0)
            }
            WM_NCHITTEST => Some(resize_hit(hwnd, l)),
            _ => None,
        }
    }
}

const fn deferred_message(msg: u32) -> Option<u32> {
    match msg {
        WM_CAPTURECHANGED => Some(RELEASE),
        WM_EXITSIZEMOVE => Some(RESIZED),
        WM_CLOSE => Some(CLOSE),
        WM_DPICHANGED | WM_DISPLAYCHANGE => Some(REPOSITION),
        _ => None,
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if let Some(result) = ime_procedure(hwnd, msg, w, l).or_else(|| framed_procedure(hwnd, msg, l))
    {
        return result;
    }
    // SAFETY: messages are deferred to the owning loop. The DPI RECT is
    // borrowed only during this callback, never queued as a pointer.
    unsafe {
        if let Some(deferred) = deferred_message(msg) {
            if msg == WM_DPICHANGED && l != 0 {
                reposition(hwnd, *(l as *const RECT));
            }
            PostMessageW(hwnd, deferred, 0, 0);
            return 0;
        }
        match msg {
            WM_SETCURSOR if u32::try_from(l & 0xffff) == Ok(HTCLIENT) => {
                SetCursor(LoadCursorW(
                    null_mut(),
                    aux_cursor_resource(AUX_CURSOR.get()),
                ));
                1
            }
            WM_SETTINGCHANGE => {
                PostMessageW(hwnd, MOTION, 0, 0);
                DefWindowProcW(hwnd, msg, w, l)
            }
            _ => DefWindowProcW(hwnd, msg, w, l),
        }
    }
}

const POPUP_RESTORE: u8 = 1;
const POPUP_TICKING: u8 = 2;
const POPUP_TRACKING_LEAVE: u8 = 4;
const POPUP_CENTER_SCREEN: u8 = 8;

struct Popup {
    hwnd: HWND,
    owner: HWND,
    previous: HWND,
    dpi: u32,
    timer_ms: u32,
    surface: Option<Surface<()>>,
    flags: u8,
    announcement: String,
}

fn progress_timer_ms(fps: u32) -> u32 {
    (1000 / fps.clamp(1, 550)).max(1)
}

fn current_progress_timer_ms() -> u32 {
    let settings = confirmation_sounds().unwrap_or_default();
    progress_timer_ms(super::frame_clock::dialog_fps(&settings, None))
}

fn resolve_progress_owner(owner: HWND, settings_hwnd: HWND) -> (HWND, bool) {
    if settings_hwnd.is_null() {
        (owner, false)
    } else {
        (settings_hwnd, true)
    }
}

fn progress_popup_config(owner: HWND, kind: PopupKind) -> (HWND, u8, u32) {
    if kind != PopupKind::Progress {
        return (owner, 0, 16);
    }
    let (owner, on_owner) = resolve_progress_owner(owner, super::settings_win32::active_hwnd());
    let flags = if on_owner { 0 } else { POPUP_CENTER_SCREEN };
    (owner, flags, current_progress_timer_ms())
}

const fn effective_reduced((app_reduced, system_reduced): (bool, bool)) -> bool {
    app_reduced || system_reduced
}

fn placement(work: RECT, owner: RECT, size: SIZE) -> POINT {
    POINT {
        x: (owner.left + (owner.right - owner.left - size.cx) / 2)
            .clamp(work.left, (work.right - size.cx).max(work.left)),
        y: (owner.top + (owner.bottom - owner.top - size.cy) / 2)
            .clamp(work.top, (work.bottom - size.cy).max(work.top)),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PopupKind {
    Confirmation,
    Progress,
    Setup,
}
fn popup_class() -> Result<WNDCLASSW> {
    // SAFETY: The class uses a static name, the process instance and a shared cursor.
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let class = WNDCLASSW {
            hInstance: instance,
            lpfnWndProc: Some(procedure),
            lpszClassName: w!("VNotchAuxiliaryNative"),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..Default::default()
        };
        if RegisterClassW(&raw const class) == 0
            && io::Error::last_os_error().raw_os_error() != Some(1410)
        {
            return Err(io::Error::last_os_error().into());
        }
        Ok(class)
    }
}
fn owner_area(owner: HWND) -> (HWND, RECT) {
    // SAFETY: Win32 writes the window or cursor bounds into stack-owned storage.
    unsafe {
        let owner = if IsWindowVisible(owner) != 0 {
            owner
        } else {
            null_mut()
        };
        let mut area = RECT::default();
        if owner.is_null() || GetWindowRect(owner, &raw mut area) == 0 {
            let mut cursor = POINT::default();
            GetCursorPos(&raw mut cursor);
            area.left = cursor.x;
            area.top = cursor.y;
        }
        (owner, area)
    }
}
impl PopupKind {
    fn create(self, owner: HWND, title: &str, area: RECT) -> Result<HWND> {
        let class = popup_class()?;
        let (style, frame) = match self {
            Self::Setup => (WS_EX_LAYERED | WS_EX_APPWINDOW, WS_POPUP | WS_THICKFRAME),
            Self::Confirmation if owner.is_null() => (WS_EX_LAYERED | WS_EX_TOPMOST, WS_POPUP),
            _ => (WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, WS_POPUP),
        };
        // SAFETY: The class and UTF-16 title outlive CreateWindowExW.
        unsafe {
            let hwnd = CreateWindowExW(
                style,
                class.lpszClassName,
                wide(title).as_ptr(),
                frame,
                area.left,
                area.top,
                1,
                1,
                owner,
                null_mut(),
                class.hInstance,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            Ok(hwnd)
        }
    }
}

fn window_is_invisible(hwnd: HWND) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
    };
    if hwnd.is_null() {
        return false;
    }
    let mut affinity = 0u32;
    // SAFETY: `hwnd` is a live window on this thread and `affinity` is a valid stack u32.
    let ok = unsafe { GetWindowDisplayAffinity(hwnd, &raw mut affinity) != 0 };
    ok && affinity == WDA_EXCLUDEFROMCAPTURE
}

fn inherit_owner_visibility(owner: HWND, hwnd: HWND) {
    if window_is_invisible(owner) {
        super::apply_visibility(hwnd, true);
    }
}

impl Popup {
    fn new(owner: HWND, title: &str, kind: PopupKind) -> Result<Self> {
        let (owner, mut flags, timer_ms) = progress_popup_config(owner, kind);
        let (owner, area) = owner_area(owner);
        let hwnd = kind.create(owner, title, area)?;
        if kind != PopupKind::Setup {
            inherit_owner_visibility(owner, hwnd);
        }
        let modal = kind == PopupKind::Confirmation;
        // SAFETY: The new HWND and its owner are on this thread and remain live until Drop.
        unsafe {
            let previous = windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus();
            if modal && !owner.is_null() && IsWindowEnabled(owner) != 0 {
                EnableWindow(owner, 0);
                flags |= POPUP_RESTORE;
            }
            Ok(Self {
                hwnd,
                owner,
                previous,
                dpi: GetDpiForWindow(hwnd).max(1),
                timer_ms,
                surface: None,
                flags,
                announcement: String::new(),
            })
        }
    }

    fn flag(&self, bit: u8) -> bool {
        self.flags & bit != 0
    }

    fn set_flag(&mut self, bit: u8, active: bool) {
        if active {
            self.flags |= bit;
        } else {
            self.flags &= !bit;
        }
    }
    fn captured(&self) -> bool {
        // SAFETY: Capture is queried on the popup's own input thread.
        unsafe { GetCapture() == self.hwnd }
    }

    fn release(&self) {
        if self.captured() {
            // SAFETY: This HWND still owns capture on the UI thread.
            unsafe { ReleaseCapture() };
        }
    }

    fn announce(&mut self, text: &str) {
        if self.announcement != text {
            text.clone_into(&mut self.announcement);
            announce(self.hwnd, text);
        }
    }

    fn position(&mut self, size: SIZE, first: bool) -> Result<POINT> {
        let mut info = MONITORINFO {
            cbSize: u32::try_from(size_of::<MONITORINFO>())?,
            ..Default::default()
        };
        // SAFETY: monitor info and rectangles are stack-owned and have the Win32 ABI.
        unsafe {
            let anchor = if first && !self.owner.is_null() {
                self.owner
            } else {
                self.hwnd
            };
            let monitor = MonitorFromWindow(anchor, MONITOR_DEFAULTTONEAREST);
            if GetMonitorInfoW(monitor, &raw mut info) == 0 {
                return Err(io::Error::last_os_error().into());
            }
            let mut r = info.rcWork;
            if (!first || !self.owner.is_null() && !self.flag(POPUP_CENTER_SCREEN))
                && GetWindowRect(anchor, &raw mut r) == 0
            {
                return Err(io::Error::last_os_error().into());
            }
            Ok(placement(info.rcWork, r, size))
        }
    }
    fn present(&mut self, image: &RgbaImage, animate: bool) -> Result<()> {
        let size = SIZE {
            cx: image.width().try_into()?,
            cy: image.height().try_into()?,
        };
        let first = self.surface.is_none();
        let position = self.position(size, first)?;
        if self
            .surface
            .as_ref()
            .is_none_or(|s| s.size.cx != size.cx || s.size.cy != size.cy)
        {
            self.surface = Some(Surface::allocate_surface((), size, self.dpi)?);
        }
        let surface = self.surface.as_mut().ok_or("no auxiliary surface")?;
        let clip = Clip {
            left: 0,
            top: 0,
            right: image.width(),
            bottom: image.height(),
        };
        surface.upload_pixels(image, clip)?;
        surface.show_at(self.hwnd, position, 255)?;
        if first {
            // SAFETY: Only focus a live window after the first successful upload.
            unsafe {
                ShowWindow(self.hwnd, SW_SHOW);
                SetForegroundWindow(self.hwnd);
                SetFocus(self.hwnd);
            }
        }
        self.timer(animate)
    }
    fn timer(&mut self, animate: bool) -> Result<()> {
        // SAFETY: only this popup owns TICK, removed on settle or HWND destruction.
        unsafe {
            if self.flag(POPUP_TICKING) != animate {
                if animate {
                    if SetTimer(self.hwnd, TICK, self.timer_ms, None) == 0 {
                        return Err(io::Error::last_os_error().into());
                    }
                } else {
                    KillTimer(self.hwnd, TICK);
                }
                self.set_flag(POPUP_TICKING, animate);
            }
        }
        Ok(())
    }

    fn refresh_timer_period(&mut self) -> Result<()> {
        let next = current_progress_timer_ms();
        if self.timer_ms == next {
            return Ok(());
        }
        self.timer_ms = next;
        if self.flag(POPUP_TICKING) {
            // SAFETY: Replaces the TICK timer period owned by this popup HWND on the UI thread.
            if unsafe { SetTimer(self.hwnd, TICK, self.timer_ms, None) } == 0 {
                return Err(io::Error::last_os_error().into());
            }
        }
        Ok(())
    }
    fn point(&self, l: LPARAM) -> (f64, f64) {
        let bytes = l.to_le_bytes();
        let scale = f64::from(self.dpi) / 96.0;
        (
            f64::from(i16::from_le_bytes([bytes[0], bytes[1]])) / scale,
            f64::from(i16::from_le_bytes([bytes[2], bytes[3]])) / scale,
        )
    }
    fn drag(&self) {
        // SAFETY: the window and cursor are on this thread. WM_NCLBUTTONDOWN takes signed screen coordinates.
        unsafe {
            ReleaseCapture();
            SendMessageW(
                self.hwnd,
                WM_NCLBUTTONDOWN,
                HTCAPTION as usize,
                (GetMessagePos() as usize).cast_signed(),
            );
        }
    }
    fn track_leave(&mut self) -> Result<()> {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
        };
        if self.flag(POPUP_TRACKING_LEAVE) {
            return Ok(());
        }
        let mut track = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>().try_into()?,
            dwFlags: TME_LEAVE,
            hwndTrack: self.hwnd,
            dwHoverTime: 0,
        };
        // SAFETY: Win32 reads this stack descriptor synchronously.
        if unsafe { TrackMouseEvent(&raw mut track) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.set_flag(POPUP_TRACKING_LEAVE, true);
        Ok(())
    }

    fn clear_leave(&mut self) {
        self.set_flag(POPUP_TRACKING_LEAVE, false);
    }
    fn dpi(&mut self) -> u32 {
        // SAFETY: the owning loop checks window lifetime before delivery.
        self.dpi = unsafe { GetDpiForWindow(self.hwnd) }.max(1);
        self.dpi
    }
    fn composing(&self) -> bool {
        // SAFETY: GWLP_USERDATA stores only the 0/1 IME composition flag for this HWND.
        unsafe { GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) != 0 }
    }
    fn set_composing(&self, active: bool) {
        // SAFETY: GWLP_USERDATA stores only the 0/1 IME composition flag for this HWND.
        unsafe { SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, isize::from(active)) };
    }
    fn next(&self, clock: &mut FrameClock) -> Result<Option<MSG>> {
        let mut msg = MSG::default();
        // SAFETY: preserve thread quit and dispatch unrelated HWND traffic while modal.
        unsafe {
            while IsWindow(self.hwnd) != 0 {
                if !clock.next(self.hwnd, &mut msg)? {
                    PostQuitMessage(i32::try_from(msg.wParam.cast_signed()).unwrap_or(1));
                    return Ok(None);
                }
                TranslateMessage(&raw const msg);
                if msg.hwnd == self.hwnd {
                    if msg.message == WM_MOUSEMOVE {
                        let mut newer = MSG::default();
                        while PeekMessageW(
                            &raw mut newer,
                            self.hwnd,
                            WM_MOUSEMOVE,
                            WM_MOUSEMOVE,
                            PM_REMOVE,
                        ) != 0
                        {
                            msg = newer;
                        }
                    }
                    return Ok(Some(msg));
                }
                DispatchMessageW(&raw const msg);
            }
        }
        Ok(None)
    }
}

impl Drop for Popup {
    fn drop(&mut self) {
        set_aux_cursor(0);
        // SAFETY: restore only an owner disabled by this instance, including on paint errors.
        unsafe {
            if self.flag(POPUP_RESTORE) && IsWindow(self.owner) != 0 {
                EnableWindow(self.owner, 1);
            }
            if IsWindow(self.hwnd) != 0 {
                DestroyWindow(self.hwnd);
            }
            if self.flag(POPUP_RESTORE) && IsWindow(self.owner) != 0 {
                SetForegroundWindow(self.owner);
                if IsWindow(self.previous) != 0 {
                    SetFocus(self.previous);
                }
            }
        }
    }
}

pub(super) fn announce(hwnd: HWND, text: &str) {
    use windows::core::{BSTR, IUnknown, Interface};
    use windows_sys::Win32::UI::Accessibility::{
        NotificationKind_Other, NotificationProcessing_MostRecent, UiaClientsAreListening,
        UiaHostProviderFromHwnd, UiaRaiseNotificationEvent,
    };
    // SAFETY: UIA returns one owned COM reference for the live HWND. The
    // IUnknown guard releases it after UIA has copied both borrowed strings.
    unsafe {
        if text.is_empty() || UiaClientsAreListening() == 0 {
            return;
        }
        let mut raw = null_mut();
        let result = UiaHostProviderFromHwnd(hwnd, &raw mut raw);
        if result < 0 || raw.is_null() {
            crate::media::report(format_args!("UIA host provider: {result:#x}"));
            return;
        }
        let provider = IUnknown::from_raw(raw);
        let message = BSTR::from(text);
        let activity = BSTR::from("V-Notch");
        let result = UiaRaiseNotificationEvent(
            provider.as_raw(),
            NotificationKind_Other,
            NotificationProcessing_MostRecent,
            message.as_ptr(),
            activity.as_ptr(),
        );
        if result < 0 {
            crate::media::report(format_args!("UIA notification: {result:#x}"));
        }
    }
}

fn lost_capture(message: u32, captured: bool) -> bool {
    matches!(message, RELEASE | WM_LBUTTONUP) && !captured
}

pub fn message(owner: HWND, title: &str, text: &str, style: MESSAGEBOX_STYLE) -> i32 {
    // SAFETY: MessageBoxW is synchronous and does not retain either terminated string.
    unsafe { MessageBoxW(owner, wide(text).as_ptr(), wide(title).as_ptr(), style) }
}

fn open_link(owner: HWND, link: &str) -> Result<()> {
    if !vnotch_core::security::launcher::validate_url(link).0 {
        return Err("Invalid detail URL".into());
    }
    // SAFETY: links were scheme-checked and paired with the fixed open verb.
    let result = unsafe {
        ShellExecuteW(
            owner,
            w!("open"),
            wide(link).as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as usize <= 32 {
        return Err("Could not open detail URL".into());
    }
    Ok(())
}

pub fn confirm(owner: HWND, mut dialog: Confirmation, palette: Palette) -> bool {
    match run_confirmation(owner, &mut dialog, palette) {
        Ok(result) => result,
        Err(error) => {
            crate::media::report(format_args!("Native confirmation failed: {error}"));
            let opts = &dialog.options;
            let icon = match opts.icon {
                Icon::Error => MB_ICONERROR,
                Icon::Info => windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONINFORMATION,
                Icon::Question => windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONQUESTION,
                Icon::Warning | Icon::Trash => MB_ICONWARNING,
            };
            let text = if opts.detail.is_empty() {
                dialog.message
            } else {
                format!("{}\n\n{}", dialog.message, opts.detail)
            };
            message(owner, &opts.title, &text, MB_OKCANCEL | icon) == IDOK
        }
    }
}

fn confirm_action(
    d: &Confirmation,
    hwnd: HWND,
    hit: Option<crate::dialogs::Hit>,
    sounds: Option<&NotchSettings>,
) {
    if let Some(button) = hit {
        use crate::dialogs::Hit;
        if let Some(settings) = sounds {
            let cue = match button {
                Hit::Confirm if d.options.danger => InteractionCue::Delete,
                Hit::Confirm => InteractionCue::Confirm,
                Hit::Cancel | Hit::Link => InteractionCue::Click,
            };
            crate::sounds::play(settings, cue);
        }
        if button == Hit::Link
            && let Some(link) = d.link()
            && let Err(error) = open_link(hwnd, link)
        {
            crate::media::report(format_args!("Open confirmation link: {error}"));
        }
    }
}
fn confirm_press(popup: &Popup, d: &mut Confirmation, hit: Option<crate::dialogs::Hit>) -> bool {
    d.cancel_key();
    if hit.is_none() {
        popup.drag();
        return false;
    }
    d.hover = hit;
    d.pressed = hit;
    d.focus = hit;
    // SAFETY: Only capture input for the current modal window.
    unsafe {
        SetCapture(popup.hwnd);
    }
    true
}

fn clear_confirm_pointer(popup: &mut Popup, d: &mut Confirmation, clear_press: bool) -> bool {
    popup.clear_leave();
    set_aux_cursor(0);
    let had_hover = d.hover.take().is_some();
    let had_press = clear_press && d.pressed.take().is_some();
    let had_key = clear_press && d.cancel_key();
    if clear_press {
        popup.release();
    }
    had_hover || had_press || had_key
}

fn confirm_pointer(
    popup: &mut Popup,
    d: &mut Confirmation,
    (hit, sounds): (Option<crate::dialogs::Hit>, Option<&NotchSettings>),
    msg: &MSG,
) -> Result<bool> {
    match msg.message {
        WM_MOUSEMOVE => {
            popup.track_leave()?;
            set_aux_cursor(u8::from(hit.is_some()));
            if d.hover == hit {
                return Ok(d.drag_button(popup.point(msg.lParam)));
            }
            d.hover = hit;
        }
        LEAVE | BLUR => return Ok(clear_confirm_pointer(popup, d, msg.message == BLUR)),
        RELEASE | WM_LBUTTONUP if lost_capture(msg.message, popup.captured()) => {
            return Ok(d.pressed.take().is_some());
        }
        RELEASE => return Ok(false),
        WM_LBUTTONDOWN => {
            let changed = confirm_press(popup, d, hit);
            d.drag_button(popup.point(msg.lParam));
            return Ok(changed);
        }
        WM_LBUTTONUP => {
            popup.release();
            d.hover = hit;
            if let Some(button) = d.pressed.take().filter(|&button| Some(button) == hit) {
                let action = d.activate(button);
                confirm_action(d, popup.hwnd, Some(action), sounds);
            }
        }
        _ => {}
    }
    Ok(true)
}

fn confirm_input(
    popup: &mut Popup,
    d: &mut Confirmation,
    (hit, sounds): (Option<crate::dialogs::Hit>, Option<&NotchSettings>),
    msg: &MSG,
) -> Result<bool> {
    // SAFETY: input messages belong to this HWND on the modal thread.
    unsafe {
        match msg.message {
            CLOSE | WM_CLOSE => d.close(false),
            WM_KEYDOWN if msg.lParam & (1 << 30) == 0 || msg.wParam == 9 => {
                let action = d.key(
                    u16::try_from(msg.wParam)?,
                    GetKeyState(i32::from(VK_SHIFT)) < 0,
                );
                confirm_action(d, popup.hwnd, action, sounds);
            }
            WM_KEYUP if msg.wParam == 32 => {
                let action = d.space_up();
                confirm_action(d, popup.hwnd, action, sounds);
            }
            WM_MOUSEMOVE | LEAVE | BLUR | RELEASE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
                return confirm_pointer(popup, d, (hit, sounds), msg);
            }
            _ => {
                DispatchMessageW(msg);
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn confirmation_sounds() -> Option<NotchSettings> {
    std::env::var_os("VNOTCH_MAINVIEW_PROBE")
        .is_none()
        .then(|| crate::settings::setup_preferences().ok())
        .flatten()
}

fn announce_focus(popup: &mut Popup, d: &Confirmation, previous: Option<crate::dialogs::Hit>) {
    if previous != d.focus
        && let Some(hit) = d.focus
    {
        use crate::dialogs::Hit;
        popup.announce(match hit {
            Hit::Cancel => &d.options.cancel,
            Hit::Confirm => &d.options.confirm,
            Hit::Link => &d.options.detail,
        });
    }
}

fn handle_confirm_message(
    (popup, view): (&mut Popup, &mut DialogView),
    d: &mut Confirmation,
    (palette, sounds, app_reduced): (Palette, Option<&NotchSettings>, bool),
    msg: &MSG,
) -> Result<bool> {
    let hit = view.hit(d, popup.point(msg.lParam));
    match msg.message {
        REPOSITION => *view = DialogView::new(popup.dpi(), d, palette)?,
        MOTION => d.set_reduced(effective_reduced((
            app_reduced,
            super::system_reduces_motion(),
        ))),
        WM_TIMER => {}
        _ if d.closing() => {
            // SAFETY: Preserve ordinary window processing during the exit.
            unsafe { DispatchMessageW(msg) };
            return Ok(false);
        }
        _ if !confirm_input(popup, d, (hit, sounds), msg)? => return Ok(false),
        _ => {}
    }
    Ok(true)
}

fn draw_confirm_frame(
    (popup, view): (&mut Popup, &mut DialogView),
    d: &Confirmation,
    (clock, last): (&mut FrameClock, Instant),
) -> Result<()> {
    view.draw(d)?;
    popup.present(&view.image, false)?;
    clock.schedule(last, d.period());
    Ok(())
}

fn run_confirmation(owner: HWND, d: &mut Confirmation, palette: Palette) -> Result<bool> {
    let app_reduced = d.reduced();
    let mut popup = Popup::new(owner, &d.options.title, PopupKind::Confirmation)?;
    let mut view = DialogView::new(popup.dpi, d, palette)?;
    let sounds = confirmation_sounds();
    let mut clock = FrameClock::new()?;
    let mut last = Instant::now();
    draw_confirm_frame((&mut popup, &mut view), d, (&mut clock, last))?;
    popup.announce(&d.message);
    while let Some(msg) = popup.next(&mut clock)? {
        let now = Instant::now();
        if let Some(result) = d.advance((now - last).as_secs_f64()) {
            return Ok(result);
        }
        last = now;
        let focus = d.focus;
        let context = (palette, sounds.as_ref(), app_reduced);
        if !handle_confirm_message((&mut popup, &mut view), d, context, &msg)? {
            continue;
        }
        announce_focus(&mut popup, d, focus);
        if d.closing() {
            popup.release();
        }
        if let Some(result) = d.advance(0.0) {
            return Ok(result);
        }
        draw_confirm_frame((&mut popup, &mut view), d, (&mut clock, last))?;
    }
    Ok(false)
}

/// Nonmodal companion to Settings. Pass messages here before dispatch and
/// call sync after draining the presenter. Dropping the value closes the HWND.
pub struct ProgressWindow {
    popup: Popup,
    view: ProgressView,
    label: String,
    percent: Option<f64>,
    shown: Option<f64>,
    language: String,
    since: Instant,
    last_tick: Instant,
    reduced: bool,
    invisible: bool,
}

fn step_progress(shown: &mut Option<f64>, target: Option<f64>, dt: f64) -> bool {
    let Some(goal) = target else {
        *shown = None;
        return true;
    };
    let current = shown.get_or_insert(goal);
    let diff = goal - *current;
    if diff.abs() <= 0.15 {
        *current = goal;
        return false;
    }
    let alpha = 1.0 - (-dt.max(0.0) / 0.08).exp();
    *current += diff * alpha;
    if (goal - *current).abs() <= 0.15 {
        *current = goal;
        return false;
    }
    true
}

fn step_progress_reduced(
    shown: &mut Option<f64>,
    target: Option<f64>,
    dt: f64,
    reduced: bool,
) -> bool {
    if reduced {
        *shown = target;
        return false;
    }
    step_progress(shown, target, dt)
}

fn cancel_progress(message: u32, key: usize) -> bool {
    matches!(message, CLOSE | WM_CLOSE) || message == WM_KEYDOWN && key == 27
}

struct SmartCropDownload {
    active: Arc<AtomicBool>,
    percent: Arc<AtomicU8>,
    receiver: crossbeam_channel::Receiver<std::result::Result<(), vnotch_core::VnCoreError>>,
}

impl SmartCropDownload {
    fn start(allowed: bool) -> Result<Self> {
        let active = Arc::new(AtomicBool::new(true));
        let percent = Arc::new(AtomicU8::new(0));
        let running = Arc::clone(&active);
        let progress = Arc::clone(&percent);
        let (sender, receiver) = crossbeam_channel::bounded(1);
        std::thread::Builder::new()
            .name("smart-crop-download".into())
            .spawn(move || {
                let result = vnotch_rust::sys::m11::runtime_dl::download_onnx(
                    allowed,
                    || running.load(Ordering::Acquire),
                    |done, total| {
                        let value = done
                            .saturating_mul(100)
                            .checked_div(total)
                            .unwrap_or_default()
                            .min(99);
                        progress.store(u8::try_from(value).unwrap_or_default(), Ordering::Release);
                    },
                );
                let _ = sender.send(result);
            })?;
        Ok(Self {
            active,
            percent,
            receiver,
        })
    }

    fn progress(&self) -> Result<u8> {
        match self.receiver.try_recv() {
            Ok(result) => {
                result?;
                Ok(100)
            }
            Err(crossbeam_channel::TryRecvError::Empty) => Ok(self.percent.load(Ordering::Acquire)),
            Err(error) => Err(error.into()),
        }
    }
}

impl Drop for SmartCropDownload {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}

fn progress_clock(started: Instant) -> Result<FrameClock> {
    let mut clock = FrameClock::new()?;
    clock.schedule(
        started,
        std::time::Duration::from_millis(u64::from(current_progress_timer_ms())),
    );
    Ok(clock)
}

pub(super) fn smart_crop_download(
    owner: HWND,
    (loc, reduced): (&LocaleService, bool),
    allowed: bool,
) -> Result<bool> {
    let title = loc.get("settings.enableSmartCrop");
    let label = loc.get("settings.enableSmartCrop.downloading");
    let mut popup = Popup::new(owner, &title, PopupKind::Confirmation)?;
    let mut view = ProgressView::with_title(popup.dpi, &title)?;
    let started = Instant::now();
    let mut clock = progress_clock(started)?;
    view.draw_progress(&label, (None, None), (0.0, reduced))?;
    popup.present(&view.image, false)?;
    popup.announce(&label);
    let download = SmartCropDownload::start(allowed)?;
    while let Some(msg) = popup.next(&mut clock)? {
        if cancel_progress(msg.message, msg.wParam) {
            return Ok(false);
        }
        match msg.message {
            WM_LBUTTONDOWN => popup.drag(),
            REPOSITION => view = ProgressView::with_title(popup.dpi(), &title)?,
            WM_TIMER => {}
            _ => continue,
        }
        let value = download.progress()?;
        let amount = (value > 0).then(|| f64::from(value));
        view.draw_progress(
            &label,
            (amount, amount),
            (started.elapsed().as_secs_f64(), reduced),
        )?;
        popup.present(&view.image, false)?;
        if value == 100 {
            return Ok(true);
        }
    }
    Ok(false)
}

impl ProgressWindow {
    pub fn apply_invisible(&mut self, enabled: bool) {
        if self.invisible != enabled {
            self.invisible = enabled;
            super::apply_visibility(self.popup.hwnd, enabled);
        }
    }

    pub fn needs_refresh(&self, loc: &LocaleService, reduced: bool) -> bool {
        self.reduced != reduced || self.language != loc.current_language()
    }
    fn new(
        owner: HWND,
        label: String,
        percent: Option<f64>,
        (loc, reduced): (&LocaleService, bool),
    ) -> Result<Self> {
        let popup = Popup::new(
            owner,
            &loc.get("update.installingTitle"),
            PopupKind::Progress,
        )?;
        let view = ProgressView::new(popup.dpi, loc)?;
        let now = Instant::now();
        let invisible = window_is_invisible(popup.hwnd);
        let mut window = Self {
            popup,
            view,
            label,
            percent,
            shown: percent,
            language: loc.current_language(),
            since: now,
            last_tick: now,
            reduced,
            invisible,
        };
        window.paint()?;
        window.popup.announce(&window.label);
        Ok(window)
    }

    pub fn sync(
        slot: &mut Option<Self>,
        owner: HWND,
        presenter: &Presenter,
        (loc, reduced): (&LocaleService, bool),
    ) -> Result<()> {
        let percent = match presenter.status() {
            Status::Preparing => None,
            Status::Downloading(value) => value,
            _ => {
                *slot = None;
                return Ok(());
            }
        };
        let label = presenter.label(loc);
        let language = loc.current_language();
        if let Some(window) = slot {
            if window.language != language {
                window.localize(language, loc)?;
            } else if window.label == label
                && window.percent == percent
                && window.reduced == reduced
            {
                return Ok(());
            }
            window.reduced = reduced;
            if window.percent.is_some() && percent.is_none() {
                window.since = Instant::now();
            }
            window.label = label;
            window.percent = percent;
            window.popup.announce(&window.label);
            return window.paint();
        }
        *slot = Some(Self::new(owner, label, percent, (loc, reduced))?);
        Ok(())
    }

    fn localize(&mut self, language: String, loc: &LocaleService) -> Result<()> {
        self.view = ProgressView::new(self.popup.dpi, loc)?;
        self.language = language;
        let title = wide(&loc.get("update.installingTitle"));
        // SAFETY: SetWindowTextW copies the title synchronously on this thread.
        if unsafe { SetWindowTextW(self.popup.hwnd, title.as_ptr()) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }

    fn paint(&mut self) -> Result<()> {
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f64();
        self.last_tick = now;
        let animate = step_progress_reduced(&mut self.shown, self.percent, dt, self.reduced);
        let elapsed = self.since.elapsed().as_secs_f64();
        self.view.draw_progress(
            &self.label,
            (self.shown, self.percent),
            (elapsed, self.reduced),
        )?;
        self.popup.present(&self.view.image, animate)
    }

    pub fn event(
        slot: &mut Option<Self>,
        msg: &MSG,
        presenter: &mut Presenter,
        (loc, reduced): (&LocaleService, bool),
    ) -> Result<bool> {
        let Some(window) = slot else { return Ok(false) };
        if msg.hwnd != window.popup.hwnd {
            return Ok(false);
        }
        match msg.message {
            message if cancel_progress(message, msg.wParam) => {
                presenter.cancel();
                *slot = None;
            }
            WM_LBUTTONDOWN => window.popup.drag(),
            MOTION => {
                window.reduced = reduced || super::system_reduces_motion();
                window.paint()?;
            }
            REPOSITION => {
                window.popup.refresh_timer_period()?;
                window.view = ProgressView::new(window.popup.dpi(), loc)?;
                window.paint()?;
            }
            WM_TIMER if msg.wParam == TICK => window.paint()?,
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_coordinates_follow_owner_on_left_monitor() {
        let work = RECT {
            left: -1920,
            top: -120,
            right: 0,
            bottom: 920,
        };
        for dpi in [96, 120, 144] {
            let size = SIZE {
                cx: 560 * dpi / 96,
                cy: 253 * dpi / 96,
            };
            let center = placement(work, work, size);
            assert_eq!(center.x * 2 + size.cx, -1920);
            assert!(center.y >= work.top && center.y + size.cy <= work.bottom);
        }
    }

    #[test]
    fn lost_capture_discards_a_click_but_a_stale_notification_does_not() {
        assert!(!lost_capture(RELEASE, true));
        assert!(lost_capture(RELEASE, false));
        assert!(lost_capture(WM_LBUTTONUP, false));
        assert!(!lost_capture(WM_LBUTTONUP, true));
    }

    #[test]
    fn escape_or_system_close_cancels_the_progress_popup_once() {
        for message in [WM_CLOSE, CLOSE] {
            assert!(cancel_progress(message, 0));
        }
        assert!(cancel_progress(WM_KEYDOWN, 27));
        assert!(!cancel_progress(WM_KEYDOWN, 13));
        assert!(!cancel_progress(WM_TIMER, 27));
    }

    #[test]
    fn progress_interpolation_glides_and_settles_to_idle() {
        let mut shown = Some(10.0);
        assert!(step_progress(&mut shown, Some(60.0), 0.016));
        assert!(shown.unwrap() > 10.0 && shown.unwrap() < 60.0);
        for _ in 0..40 {
            step_progress(&mut shown, Some(60.0), 0.016);
        }
        assert!(!step_progress(&mut shown, Some(60.0), 0.016));
        assert!((shown.unwrap() - 60.0).abs() < 1e-9);
        assert!(step_progress(&mut shown, None, 0.016));
        assert!(shown.is_none());
        assert!(!step_progress_reduced(&mut shown, None, 0.016, true));
        assert!(!step_progress_reduced(&mut shown, Some(42.0), 0.016, true));
        assert_eq!(shown, Some(42.0));
    }

    #[test]
    fn synchronous_ime_messages_track_composition_and_queue_committed_utf16() -> Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PM_REMOVE, PeekMessageW};
        let popup = Popup::new(null_mut(), "V-Notch Setup", PopupKind::Setup)?;
        assert!(!popup.composing());
        // SAFETY: The test owns this hidden auxiliary HWND on the current thread.
        unsafe {
            SendMessageW(popup.hwnd, WM_IME_STARTCOMPOSITION, 0, 0);
            assert!(popup.composing());
            for unit in "東京📁".encode_utf16() {
                SendMessageW(popup.hwnd, WM_IME_CHAR, usize::from(unit), 1);
                let mut msg = MSG::default();
                assert_ne!(
                    PeekMessageW(&raw mut msg, popup.hwnd, WM_CHAR, WM_CHAR, PM_REMOVE),
                    0
                );
                assert_eq!(msg.wParam, usize::from(unit));
                assert_eq!(
                    PeekMessageW(&raw mut msg, popup.hwnd, WM_CHAR, WM_CHAR, PM_REMOVE),
                    0
                );
            }
            SendMessageW(popup.hwnd, WM_IME_ENDCOMPOSITION, 0, 0);
            assert!(!popup.composing());
            SendMessageW(popup.hwnd, WM_IME_STARTCOMPOSITION, 0, 0);
            assert!(popup.composing());
            SendMessageW(popup.hwnd, WM_KILLFOCUS, 0, 0);
            assert!(!popup.composing());
        }
        Ok(())
    }

    #[test]
    fn confirmation_motion_retains_app_reduced_motion() -> Result<()> {
        let loc = LocaleService::new(&[]);
        let palette = [[255; 3], [229; 3], [0; 3]];
        let mut dialog = Confirmation::new(&loc, "Confirm?", Default::default(), true);
        assert!(effective_reduced((true, false)));
        assert!(!effective_reduced((false, false)));
        let mut popup = Popup::new(null_mut(), "Confirm", PopupKind::Confirmation)?;
        let mut view = DialogView::new(popup.dpi, &dialog, palette)?;
        let msg = MSG {
            hwnd: popup.hwnd,
            message: MOTION,
            ..Default::default()
        };
        assert!(handle_confirm_message(
            (&mut popup, &mut view),
            &mut dialog,
            (palette, None, true),
            &msg,
        )?);
        assert!(dialog.reduced());
        Ok(())
    }

    #[test]
    fn progress_timer_period_and_settings_owner_centering() {
        assert_eq!(progress_timer_ms(30), 33);
        assert_eq!(progress_timer_ms(60), 16);
        assert_eq!(progress_timer_ms(120), 8);
        assert_eq!(progress_timer_ms(144), 6);
        assert_eq!(progress_timer_ms(240), 4);
        let main = std::ptr::without_provenance_mut(1);
        let settings = std::ptr::without_provenance_mut(2);
        assert_eq!(resolve_progress_owner(main, null_mut()), (main, false));
        assert_eq!(resolve_progress_owner(main, settings), (settings, true));
    }
}
