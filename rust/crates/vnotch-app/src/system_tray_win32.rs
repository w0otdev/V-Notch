use super::{Preview, Surface, power_win32, unpack};
use crate::Result;
use crate::system_tray::{Action, HEIGHT, MIN_WIDTH, Menu, View};
use std::{cell::Cell, io, ptr};
use vnotch_core::audio::InteractionCue;
use vnotch_core::platform::{NotchView, round_to_i32_ties_even as round};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetFocus, SetCapture, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_RETURN, VK_SPACE,
    VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_SETVERSION,
    NOTIFYICON_VERSION_4, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect,
    Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, DefWindowProcW, DestroyIcon, DestroyWindow, GWLP_USERDATA,
    GetCursorPos, GetWindowLongPtrW, HTCLIENT, HWND_TOPMOST, IDC_ARROW, IDC_HAND, IsWindow,
    LR_DEFAULTCOLOR, LoadCursorW, MSG, PostMessageW, RegisterWindowMessageW, SetCursor, WM_APP,
    WM_CANCELMODE, WM_CAPTURECHANGED, WM_CLOSE, WM_CONTEXTMENU, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_RBUTTONUP, WM_SETCURSOR,
};
use windows_sys::core::w;

const ICON_CALLBACK: u32 = WM_APP + 11;
const OPEN: u32 = WM_APP + 12;
const RESTORE: u32 = WM_APP + 13;
const TOGGLE_NOTCH: u32 = WM_APP + 21;
const NIN_SELECT: u32 = 0x0400;
const NIN_KEYSELECT: u32 = 0x0401;
const CLOSE_MS: f64 = 140.0;
const ICON_ID: u32 = 1;
thread_local! {
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_coordinates_keep_negative_monitor_origins() {
        let p = unpack(0xffec_ffff);
        assert_eq!((p.x, p.y), (-1, -20));
        let p = unpack(0x01b0_fb00);
        assert_eq!((p.x, p.y), (-1280, 432));
    }

    #[test]
    fn approaching_the_right_edge_never_flips_a_menu_width() {
        let work = RECT {
            left: -1920,
            right: 0,
            top: -200,
            bottom: 820,
        };
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let boundary = work.right - round(236.0 * scale);
            let origin = |x| position(POINT { x, y: 50 }, work, 236.0, scale).x;
            for x in boundary - 2..=boundary + 2 {
                assert!((0..=1).contains(&(origin(x + 1) - origin(x))));
            }
        }
    }

    #[test]
    fn each_screen_edge_keeps_the_surface_inside_the_work_area() {
        let area = RECT {
            left: -2560,
            top: -520,
            right: 0,
            bottom: 860,
        };
        for dpi in [96, 120, 144, 168, 192] {
            let scale = f64::from(dpi) / 96.0;
            for x in [-2560, -1280, 0] {
                for y in [-520, 80, 900] {
                    let pos = position(POINT { x, y }, area, 236.0, scale);
                    assert!(pos.x >= area.left && pos.y >= area.top);
                    assert!(pos.x + round(236.0 * scale) <= area.right);
                    assert!(pos.y + round(HEIGHT * scale) <= area.bottom);
                }
            }
        }
    }

    #[test]
    fn small_work_areas_fit_all_rows_at_high_dpi() {
        let work = RECT {
            left: -800,
            right: 0,
            top: 20,
            bottom: 580,
        };
        let scale = f64::from(fit_dpi(192, work)) / 96.0;
        let pos = position(POINT { x: -10, y: 590 }, work, MIN_WIDTH, scale);
        assert!(pos.y >= work.top);
        assert!(pos.y + round(HEIGHT * scale) <= work.bottom);
        assert!(pos.x + round(MIN_WIDTH * scale) <= work.right);
    }

    #[test]
    fn embedded_icon_is_a_single_complete_win32_image() -> Result<()> {
        assert_eq!(&LOGO[..6], &[0, 0, 1, 0, 1, 0]);
        let icon = icon_bits()?;
        assert_eq!(icon.len(), 4264);
        assert_eq!(icon[0], 40);
        Ok(())
    }

    #[test]
    fn tray_callback_routes_left_click_double_click_and_keyselect_to_toggle() {
        let pack_v4 = |code: u32, id: u32| -> LPARAM {
            isize::try_from((id << 16) | (code & 0xffff)).unwrap()
        };
        for code in [NIN_SELECT, NIN_KEYSELECT, WM_LBUTTONUP, WM_LBUTTONDBLCLK] {
            assert_eq!(
                tray_callback_event(0, pack_v4(code, ICON_ID)),
                Some((TOGGLE_NOTCH, 0))
            );
        }
        assert_eq!(
            tray_callback_event(42, pack_v4(WM_CONTEXTMENU, ICON_ID)),
            Some((OPEN, 42))
        );
        assert_eq!(
            tray_callback_event(42, pack_v4(WM_RBUTTONUP, ICON_ID)),
            Some((OPEN, 42))
        );
        assert_eq!(
            tray_callback_event(1, isize::try_from(WM_LBUTTONUP).unwrap()),
            Some((TOGGLE_NOTCH, 0))
        );
        assert_eq!(
            tray_callback_event(1, isize::try_from(WM_RBUTTONUP).unwrap()),
            Some((OPEN, usize::MAX))
        );
    }

    #[test]
    fn tray_close_pose_is_pure_140ms_opacity_fade_without_scaling() {
        let (a0, z0, d0) = close_pose(0.0);
        assert!((a0 - 1.0).abs() < 1e-9 && (z0 - 1.0).abs() < 1e-9 && !d0);
        let (mid_alpha, mid_scale, mid_done) = close_pose(70.0);
        assert!(!mid_done && mid_alpha > 0.0 && mid_alpha < 1.0);
        assert!((mid_scale - 1.0).abs() < 1e-9);
        let (end_alpha, end_scale, end_done) = close_pose(140.0);
        assert!(end_done && end_alpha.abs() < 1e-9);
        assert!((end_scale - 1.0).abs() < 1e-9);
    }

    #[test]
    fn startup_greeting_blocks_tray_open_and_toggle_until_finished() -> Result<()> {
        let settings = vnotch_core::settings::NotchSettings::default();
        let startup = super::super::StartupState {
            animation: Some(crate::greeting::Startup::new(&settings)?),
            ..Default::default()
        };
        assert!(startup.blocked(0.0));
        assert!(!startup.blocked(10_000.0));
        assert!(!super::super::StartupState::default().blocked(0.0));
        Ok(())
    }
}

const LOGO: &[u8] = include_bytes!("../../../../Assets/icons/logo.ico");

fn icon_bits() -> Result<&'static [u8]> {
    let entry = LOGO.get(14..22).ok_or("Missing icon directory entry")?;
    let count = usize::try_from(u32::from_le_bytes(entry[..4].try_into()?))?;
    let offset = usize::try_from(u32::from_le_bytes(entry[4..].try_into()?))?;
    Ok(LOGO
        .get(offset..offset.saturating_add(count))
        .ok_or("Truncated tray icon")?)
}

pub(super) struct Icon {
    owner: HWND,
}

impl Icon {
    fn center(&self) -> Option<POINT> {
        let id = NOTIFYICONIDENTIFIER {
            cbSize: u32::try_from(size_of::<NOTIFYICONIDENTIFIER>()).ok()?,
            hWnd: self.owner,
            uID: ICON_ID,
            ..Default::default()
        };
        let mut rect = RECT::default();
        // SAFETY: Explorer reads the live icon identifier and writes a stack-owned RECT.
        let status = unsafe { Shell_NotifyIconGetRect(&raw const id, &raw mut rect) };
        (status >= 0 && rect.right > rect.left && rect.bottom > rect.top).then(|| POINT {
            x: rect.left.midpoint(rect.right),
            y: rect.top.midpoint(rect.bottom),
        })
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: u32::try_from(size_of::<NOTIFYICONDATAW>()).unwrap_or_default(),
            hWnd: self.owner,
            uID: ICON_ID,
            ..Default::default()
        }
    }

    fn install(owner: HWND) -> Result<Self> {
        // SAFETY: The broadcast name is static.
        let message = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        if message == 0 {
            return Err(io::Error::last_os_error().into());
        }
        TASKBAR_CREATED.set(message);
        Self::add(owner)
    }

    fn add(owner: HWND) -> Result<Self> {
        // SAFETY: shell copies the icon before returning. The data, resource
        // bytes and window are valid throughout the synchronous calls.
        unsafe {
            let resource = icon_bits()?;
            let handle = CreateIconFromResourceEx(
                resource.as_ptr(),
                u32::try_from(resource.len())?,
                1,
                0x0003_0000,
                0,
                0,
                LR_DEFAULTCOLOR,
            );
            if handle.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            let icon = Self { owner };
            let mut data = icon.data();
            data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
            data.uCallbackMessage = ICON_CALLBACK;
            data.hIcon = handle;
            for (dest, ch) in data.szTip.iter_mut().zip("V-Notch".encode_utf16()) {
                *dest = ch;
            }
            let added = Shell_NotifyIconW(NIM_ADD, &raw const data);
            DestroyIcon(handle);
            if added == 0 {
                return Err("Explorer declined the V-Notch notification icon".into());
            }
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            Shell_NotifyIconW(NIM_SETVERSION, &raw const data);
            Ok(icon)
        }
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        let data = self.data();
        // SAFETY: remove only the id owned by this preview.
        unsafe { Shell_NotifyIconW(NIM_DELETE, &raw const data) };
    }
}

fn tray_callback_event(w: WPARAM, l: LPARAM) -> Option<(u32, usize)> {
    let [code_lo, code_hi, id_lo, id_hi, ..] = l.to_le_bytes();
    let code = u32::from(u16::from_le_bytes([code_lo, code_hi]));
    let id = u32::from(u16::from_le_bytes([id_lo, id_hi]));
    if id == ICON_ID {
        match code {
            WM_CONTEXTMENU | WM_RBUTTONUP => Some((OPEN, w)),
            NIN_SELECT | NIN_KEYSELECT | WM_LBUTTONUP | WM_LBUTTONDBLCLK => Some((TOGGLE_NOTCH, 0)),
            _ => None,
        }
    } else if id == 0 && w == 1 {
        match code {
            WM_RBUTTONUP => Some((OPEN, usize::MAX)),
            WM_LBUTTONUP | WM_LBUTTONDBLCLK => Some((TOGGLE_NOTCH, 0)),
            _ => None,
        }
    } else {
        None
    }
}

pub(super) fn defer(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> bool {
    let (event, point) = match msg {
        ICON_CALLBACK => {
            let Some(pair) = tray_callback_event(w, l) else {
                return true;
            };
            pair
        }
        WM_CONTEXTMENU => (OPEN, l.cast_unsigned()),
        msg if msg >= 0xc000 && msg == TASKBAR_CREATED.get() => (RESTORE, 0),
        _ => return false,
    };
    // SAFETY: only integers cross the WndProc boundary. Open on the UI message loop.
    unsafe { PostMessageW(hwnd, event, point, isize::from(msg == ICON_CALLBACK)) };
    true
}

fn close_pose(elapsed: f64) -> (f64, f64, bool) {
    let t = crate::motion::progress(elapsed, CLOSE_MS);
    let eased = 1.0 - (1.0 - t).powi(2);
    ((1.0 - eased).clamp(0.0, 1.0), 1.0, t >= 1.0)
}

fn position(point: POINT, work: RECT, width: f64, scale: f64) -> POINT {
    let w = round(width * scale);
    let h = round(HEIGHT * scale);
    let top = if point.y <= work.bottom - h {
        point.y
    } else {
        point.y - h
    };
    POINT {
        x: (point.x - w / 2).min(work.right - w).max(work.left),
        y: top.min(work.bottom - h).max(work.top),
    }
}

fn fit_dpi(dpi: u32, work: RECT) -> u32 {
    let height = f64::from(work.bottom - work.top);
    let width = f64::from(work.right - work.left);
    let limit = (96.0 * (height / HEIGHT).min(width / MIN_WIDTH)).floor();
    dpi.min(round(limit).max(1).cast_unsigned())
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Focus and display messages may arrive while a layered surface
    // is being submitted. Defer teardown until the UI is back in its pump.
    unsafe {
        if msg == WM_SETCURSOR && u32::try_from(l & 0xffff) == Ok(HTCLIENT) {
            let cursor = if GetWindowLongPtrW(hwnd, GWLP_USERDATA) == 1 {
                IDC_HAND
            } else {
                IDC_ARROW
            };
            SetCursor(LoadCursorW(ptr::null_mut(), cursor));
            return 1;
        }
        if msg == WM_CAPTURECHANGED {
            PostMessageW(hwnd, super::RELEASE, 0, 0);
        }
        if msg == WM_KILLFOCUS {
            PostMessageW(hwnd, super::BLUR, 0, 0);
            return 0;
        }
        if matches!(msg, WM_CANCELMODE | WM_DPICHANGED | WM_DISPLAYCHANGE) {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
            return 0;
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

struct MenuWindow(HWND);

impl MenuWindow {
    fn create(point: POINT) -> Result<(Self, u32)> {
        let window = Self(power_win32::create_with_proc(
            ptr::null_mut(),
            point,
            (w!("VNotchSystemTray"), w!("V-Notch")),
            Some(procedure),
        )?);
        // SAFETY: The new window belongs to this thread on the taskbar monitor.
        let dpi = unsafe { GetDpiForWindow(window.0) };
        if dpi == 0 {
            return Err(io::Error::last_os_error().into());
        }
        super::desktop_layer::place_window(window.0, HWND_TOPMOST)?;
        Ok((window, dpi))
    }
}
impl Drop for MenuWindow {
    fn drop(&mut self) {
        // SAFETY: this UI thread created the detached menu and owns its lifetime.
        unsafe {
            if IsWindow(self.0) != 0 {
                DestroyWindow(self.0);
            }
        }
    }
}

pub(super) struct Popup {
    window: MenuWindow,
    glass: super::glass_win32::MenuGlass,
    menu: Menu,
    view: View,
    surface: Option<Surface<()>>,
    origin: POINT,
    trigger: POINT,
    opened: f64,
    closing: Option<f64>,
    moving: bool,
    dirty: bool,
    tracking_leave: bool,
}

impl Popup {
    fn new(
        (main, locale): (&super::MainView, &vnotch_core::i18n::LocaleService),
        hidden: bool,
        point: POINT,
        now: f64,
    ) -> Result<Self> {
        let (window, dpi) = MenuWindow::create(point)?;
        let state = crate::system_tray::State {
            hidden,
            invisible: main.settings.invisible_mode,
        };
        let work = power_win32::work_area(point)?;
        let view = View::new(fit_dpi(dpi, work), locale, &state, work.right - work.left)?;
        let origin = position(point, work, view.width, view.scale);
        super::apply_visibility(window.0, main.settings.invisible_mode);
        Ok(Self {
            window,
            glass: Default::default(),
            menu: Menu::default(),
            view,
            surface: None,
            origin,
            trigger: point,
            opened: now,
            closing: None,
            moving: true,
            dirty: true,
            tracking_leave: false,
        })
    }

    pub(super) fn open(&self) -> bool {
        self.closing.is_none()
    }

    pub(super) fn moving(&self) -> bool {
        self.moving || self.glass.moving() || self.closing.is_some()
    }

    fn begin_close(&mut self, now: f64) -> bool {
        super::release_pointer(self.window.0, true);
        if self.menu.reduced || self.surface.is_none() {
            return false;
        }
        if self.closing.is_none() {
            self.closing = Some(now);
            self.moving = true;
            self.dirty = true;
        }
        true
    }

    pub(super) fn finished_after_paint(
        &mut self,
        now: f64,
        (settings, reduced, pending): (&vnotch_core::settings::NotchSettings, bool, bool),
        live: bool,
        hit_area: &mut Option<RECT>,
    ) -> Result<bool> {
        if self.open() {
            let scale = self.view.scale;
            let cx = f64::from(self.trigger.x) / scale;
            let cy = f64::from(self.trigger.y) / scale;
            self.dirty |= self.glass.sync(
                (self.window.0, scale, now),
                (settings, reduced, live),
                [cx - 14., cy - 14., 28., 28.],
                &mut None,
            )?;
            self.dirty |= self.menu.reduced != reduced;
            self.menu.reduced = reduced;
            self.dirty |= self.menu.sync_settings(settings, pending, now);
        }
        if !self.glass.enabled() && !self.moving() && !self.dirty {
            return Ok(false);
        }
        let closing = self.closing.is_some();
        let Some(bounds) = self.paint(now)? else {
            return Ok(true);
        };
        if !closing {
            *hit_area = Some(bounds);
        }
        Ok(false)
    }

    fn paint(&mut self, now: f64) -> Result<Option<RECT>> {
        if let Some(started) = self.closing {
            return self.paint_closing(started, now);
        }
        if self.glass.enabled() {
            let redraw = self.dirty;
            self.dirty = self.menu.moving(now);
            self.moving = self.dirty;
            let scale = self.view.scale;
            let target = RECT {
                left: self.origin.x + round(10. * scale),
                top: self.origin.y + round(8. * scale),
                right: self.origin.x + round((self.view.width - 10.) * scale),
                bottom: self.origin.y + round((HEIGHT - 12.) * scale),
            };
            if redraw || self.moving {
                let _overlay = crate::canvas::GlassOverlay::begin();
                self.view.opening(&self.menu, (now, f64::MAX))?;
            }
            let first = self.surface.is_none();
            let bounds = self.glass.present(
                (self.window.0, &mut self.surface),
                (self.view.controls(), redraw || self.moving),
                (target, (10., 8.)),
            )?;
            if first {
                power_win32::show(self.window.0);
            }
            return Ok(Some(bounds));
        }
        let elapsed = (now - self.opened).max(1.0);
        self.dirty = self.menu.moving(now);
        self.moving = self.dirty || elapsed < if self.menu.reduced { 80.0 } else { 140.0 };
        let scale = self.view.scale;
        let image = self.view.opening(&self.menu, (now, elapsed))?;
        let pose = power_win32::initial_motion(true);
        let first = power_win32::upload(&mut self.surface, image, pose, scale)?;
        let surface = self
            .surface
            .as_ref()
            .ok_or("Missing taskbar menu surface")?;
        let pos = self.origin;
        surface.show_at(self.window.0, pos, 255)?;
        if first {
            power_win32::show(self.window.0);
        }
        Ok(Some(RECT {
            left: pos.x,
            top: pos.y,
            right: pos.x + surface.size.cx,
            bottom: pos.y + surface.size.cy,
        }))
    }

    fn paint_closing(&mut self, started: f64, now: f64) -> Result<Option<RECT>> {
        if self.glass.enabled() {
            let done = self.glass.close(
                (self.window.0, &mut self.surface),
                self.view.controls(),
                now,
            )?;
            return Ok((!done).then(RECT::default));
        }
        let (opacity, _, done) = close_pose(now - started);
        if done {
            self.moving = false;
            self.dirty = false;
            return Ok(None);
        }
        let surface = self
            .surface
            .as_ref()
            .ok_or("Missing taskbar menu surface")?;
        surface.show_at(
            self.window.0,
            self.origin,
            crate::render::byte(255.0 * opacity),
        )?;
        self.moving = true;
        self.dirty = false;
        Ok(Some(RECT::default()))
    }

    fn hit(&self, param: LPARAM) -> Option<Action> {
        let p = unpack(param.cast_unsigned());
        self.view
            .screen_hit(p.x, p.y)
            .filter(|&action| self.menu.enabled(action))
    }

    fn on_hover_move(&mut self, action: Option<Action>, now: f64) -> Result<Input> {
        if !self.tracking_leave {
            super::WindowInput::track_window_leave(self.window.0)?;
            self.tracking_leave = true;
        }
        let cursor = if action.is_some() {
            power_win32::CursorKind::Hand
        } else {
            power_win32::CursorKind::Arrow
        };
        power_win32::set_cursor(self.window.0, cursor);
        if self.menu.focus == action {
            return Ok(Input::Idle);
        }
        self.menu.hover(action, now);
        Ok(Input::Redraw)
    }

    fn release(&mut self, action: Option<Action>, now: f64) -> Input {
        // SAFETY: Capture belongs to this thread and is checked before releasing it.
        if unsafe { GetCapture() } != self.window.0 {
            self.menu.cancel_press(now);
            return Input::Redraw;
        }
        super::release_pointer(self.window.0, true);
        self.menu
            .release(action, now)
            .map_or(Input::Redraw, Input::Run)
    }

    fn key_input(&mut self, msg: &MSG, now: f64) -> Result<Input> {
        if power_win32::repeat_activation(msg) {
            return Ok(Input::Idle);
        }
        match u16::try_from(msg.wParam)? {
            VK_ESCAPE => return Ok(Input::Close),
            VK_RETURN | VK_SPACE => return Ok(self.menu.focus.map_or(Input::Idle, Input::Run)),
            VK_HOME => self.menu.select(Some(Action::Expand), now),
            VK_END => self.menu.select(Some(Action::Exit), now),
            VK_UP => self.menu.navigate(true, now),
            VK_DOWN => self.menu.navigate(false, now),
            VK_TAB => self.menu.navigate(power_win32::shift_down(), now),
            _ => return Ok(Input::Idle),
        }
        Ok(Input::Redraw)
    }

    fn input(&mut self, msg: &MSG, now: f64) -> Result<Input> {
        let action = self.hit(msg.lParam);
        let cursor = super::unpack(msg.lParam.cast_unsigned());
        let point = (
            f64::from(cursor.x) / self.view.scale,
            f64::from(cursor.y) / self.view.scale,
        );
        match msg.message {
            WM_CLOSE => return Ok(Input::Close),
            super::BLUR => {
                // SAFETY: Check focus on the owning UI thread after queued activation changes.
                return Ok(if unsafe { GetFocus() } == self.window.0 {
                    Input::Idle
                } else {
                    Input::Close
                });
            }
            super::RELEASE => {
                if !super::release_pointer(self.window.0, false) {
                    return Ok(Input::Idle);
                }
                self.menu.cancel_press(now);
            }
            WM_MOUSEMOVE => {
                let input = self.on_hover_move(action, now)?;
                return Ok(if self.menu.drag(point) {
                    Input::Redraw
                } else {
                    input
                });
            }
            super::WM_MOUSELEAVE => {
                self.tracking_leave = false;
                power_win32::set_cursor(self.window.0, power_win32::CursorKind::Arrow);
                self.menu.hover(None, now);
            }
            WM_LBUTTONDOWN => {
                if action.is_some() {
                    // SAFETY: The popup owns this press until release or capture loss.
                    unsafe { SetCapture(self.window.0) };
                }
                self.menu.press(action, now);
                self.menu.drag(point);
            }
            WM_LBUTTONUP => return Ok(self.release(action, now)),
            WM_KEYDOWN => return self.key_input(msg, now),
            _ => return Ok(Input::Dispatch),
        }
        Ok(Input::Redraw)
    }
}

enum Input {
    Close,
    Idle,
    Dispatch,
    Redraw,
    Run(Action),
}

impl super::Panels {
    pub(super) fn sync_icon(&mut self, hwnd: HWND, (invisible, probe): (bool, bool)) {
        if invisible || probe {
            self.tray_icon = None;
        } else if self.tray_icon.is_none() {
            match Icon::install(hwnd) {
                Ok(icon) => self.tray_icon = Some(icon),
                Err(error) => crate::media::report(format_args!("Notification area: {error}")),
            }
        }
    }

    pub(super) fn system_menu_open(&self) -> bool {
        self.system_menu.as_ref().is_some_and(Popup::open)
    }
}

impl Preview {
    pub(super) fn close_system_menu(&mut self) {
        if let Some(menu) = self.panels.system_menu.take() {
            if menu.open() {
                self.clicks.popup = None;
            }
            drop(menu);
            if !self.probe && !self.panels.restart_requested {
                let now_ms = super::desktop_layer::millis_i64(self.panels.last_now);
                self.z_order().restore_after_tray_menu(now_ms);
            }
        }
    }

    pub(super) fn dismiss_system_menu(&mut self, now: f64) {
        if self.probe || self.reduced_motion {
            self.close_system_menu();
            return;
        }
        let started = self
            .panels
            .system_menu
            .as_mut()
            .is_some_and(|menu| menu.begin_close(now));
        if started {
            self.clicks.popup = None;
        } else {
            self.close_system_menu();
        }
    }

    fn open_system_menu(&mut self, msg: &MSG, now: f64) -> Result<()> {
        let point = self.system_menu_point(msg)?;
        if let Some(popup) = &self.panels.system_menu
            && popup.open()
            && popup.trigger.x == point.x
            && popup.trigger.y == point.y
        {
            // SAFETY: This popup is still owned by the current UI thread.
            if popup.surface.is_some() && unsafe { GetFocus() } != popup.window.0 {
                power_win32::show(popup.window.0);
            }
            return Ok(());
        }
        self.status_menus().close_status_menus();
        self.close_system_menu();
        self.hover.cancel();
        self.panels.system_menu = Some(Popup::new(
            (&self.view, &self.surface.renderer.locale),
            self.visibility.manually_hidden(),
            point,
            now,
        )?);
        Ok(())
    }

    fn system_menu_point(&self, msg: &MSG) -> Result<POINT> {
        let mut point = unpack(msg.wParam);
        let keyboard = point.x == -1 && point.y == -1;
        if msg.lParam != 0 {
            if let Some(center) = self.panels.tray_icon.as_ref().and_then(Icon::center) {
                return Ok(center);
            }
        } else {
            let area = super::HIT_AREA.get();
            let compact = self.view.target() == NotchView::Compact;
            if area.right > area.left
                && (keyboard || compact && !super::visibility::outside(area, point.x, point.y))
            {
                return Ok(POINT {
                    x: area.left.midpoint(area.right),
                    y: area.bottom - 1,
                });
            }
        }
        // SAFETY: The fallback fills a local POINT on the current input desktop.
        if keyboard && unsafe { GetCursorPos(&raw mut point) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(point)
    }

    fn toggle_from_tray(&mut self, now: f64, ms: i64) -> Result<()> {
        self.dismiss_system_menu(now);
        self.status_menus().dismiss_status_menus(now);
        self.hover.cancel();
        self.hide_notch(false);
        let _ = self.wake_from_idle(ms);
        if !self.view.running() {
            self.view.toggle(now);
        }
        self.z_order().promote_for_interaction(ms);
        self.check_visibility(ms)?;
        Ok(())
    }

    pub(super) fn system_event(
        &mut self,
        msg: &MSG,
        elapsed: std::time::Duration,
    ) -> Result<Option<bool>> {
        let now = elapsed.as_secs_f64() * 1000.0;
        if msg.hwnd == self.hwnd {
            match msg.message {
                RESTORE => {
                    self.desktop_layer.explorer_changed(self.hwnd);
                    self.panels.tray_icon = None;
                    self.panels
                        .sync_icon(self.hwnd, (self.view.settings.invisible_mode, self.probe));
                    return Ok(Some(false));
                }
                OPEN => {
                    if self.startup.blocked(now) {
                        return Ok(Some(false));
                    }
                    if let Err(error) = self.open_system_menu(msg, now) {
                        crate::media::report(format_args!("Open system menu: {error}"));
                    }
                    self.check_visibility(i64::try_from(elapsed.as_millis())?)?;
                    return Ok(Some(true));
                }
                TOGGLE_NOTCH => {
                    if self.startup.blocked(now) {
                        return Ok(Some(false));
                    }
                    self.toggle_from_tray(now, i64::try_from(elapsed.as_millis())?)?;
                    return Ok(Some(true));
                }
                _ => return Ok(None),
            }
        }
        self.popup_event(msg, elapsed)
    }

    fn run_popup_action(&mut self, action: Action, now: f64) -> Result<Option<bool>> {
        self.play_cue(match action {
            Action::Settings => InteractionCue::Menu,
            _ => InteractionCue::Click,
        });
        if matches!(action, Action::Exit | Action::Restart) {
            self.panels.restart_requested = action == Action::Restart;
            // SAFETY: request a normal shutdown through the owning UI thread.
            if unsafe { PostMessageW(self.hwnd, WM_CLOSE, 0, 0) } == 0 {
                self.panels.restart_requested = false;
                return Err(io::Error::last_os_error().into());
            }
            return Ok(Some(false));
        }
        self.menu_action(action, now)?;
        Ok(None)
    }

    fn popup_event(&mut self, msg: &MSG, elapsed: std::time::Duration) -> Result<Option<bool>> {
        let now = elapsed.as_secs_f64() * 1000.0;
        let Some(menu) = self
            .panels
            .system_menu
            .as_mut()
            .filter(|p| p.window.0 == msg.hwnd)
        else {
            return Ok(None);
        };
        if menu.closing.is_some() {
            if !power_win32::is_status_input(msg.message) {
                super::WindowInput::dispatch(self.hwnd, &mut self.clipboard, msg);
            }
            return Ok(Some(false));
        }
        self.handle_popup_input(msg, (now, i64::try_from(elapsed.as_millis())?))
    }

    fn handle_popup_input(&mut self, msg: &MSG, (now, ms): (f64, i64)) -> Result<Option<bool>> {
        let Some(menu) = self.panels.system_menu.as_mut() else {
            return Ok(None);
        };
        let input = menu.input(msg, now)?;
        match input {
            Input::Dispatch => {
                super::WindowInput::dispatch(self.hwnd, &mut self.clipboard, msg);
                return Ok(Some(false));
            }
            Input::Idle => return Ok(Some(false)),
            Input::Redraw => {
                menu.dirty = true;
                return Ok(Some(true));
            }
            Input::Run(Action::Toggle(setting)) => {
                menu.dirty = true;
                self.toggle_quick_setting(setting)?;
                self.check_visibility(ms)?;
                return Ok(Some(true));
            }
            Input::Run(Action::Exit | Action::Restart) => self.close_system_menu(),
            Input::Close | Input::Run(_) => self.dismiss_system_menu(now),
        }
        if let Input::Run(action) = input
            && let Some(early) = self.run_popup_action(action, now)?
        {
            return Ok(Some(early));
        }
        self.check_visibility(ms)?;
        Ok(Some(true))
    }

    fn menu_action(&mut self, action: Action, now: f64) -> Result<()> {
        match action {
            Action::Expand => {
                self.hide_notch(false);
                let ms = super::desktop_layer::millis_i64(now);
                self.wake_from_idle(ms);
                if self.view.target() == NotchView::Compact {
                    self.view.expand(now);
                }
                self.page_input.keyboard_focus = Some(super::FocusItem::NavTab(self.view.target()));
                self.z_order().promote_for_interaction(ms);
            }
            Action::Visibility => {
                let hide = !self.visibility.manually_hidden();
                if hide && self.view.target() != NotchView::Compact {
                    self.view.timer.cancel();
                    self.view.navigate(NotchView::Compact, now);
                }
                self.hide_notch(hide);
            }
            Action::Reset if self.view.settings.custom_notch_position.is_some() => {
                self.apply_placement(None)?;
            }
            Action::Settings => {
                self.open_settings(crate::settings_editor::Section::Appearance, now)?;
            }
            Action::Invisible => {
                self.toggle_invisible(now)?;
            }
            _ => {}
        }
        Ok(())
    }
}
