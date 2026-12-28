//! Called from the trusted setup startup branch, after package verification.
use super::super::{
    frame_clock::{FrameClock, dialog_fps},
    tray_win32,
};
use vnotch_core::settings::NotchSettings;
use windows_sys::Win32::UI::WindowsAndMessaging::MSG;

use super::{
    BLUR, CLOSE, LEAVE, MOTION, Popup, RELEASE, REPOSITION, RESIZED, lost_capture, message,
    open_link, set_aux_cursor, wide,
};
use crate::{
    Result,
    menu_motion::smooth_wheel_step,
    setup::{Action, Control, SetupView, ThumbState, Wizard},
};
use std::{
    io,
    path::{Path, PathBuf},
    ptr::null_mut,
    time::Instant,
};
use vnotch_core::audio::InteractionCue;
use vnotch_rust::sys::app_session::AppSession;
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::ScreenToClient,
    UI::{
        Controls::Dialogs::{
            CommDlgExtendedError, GetSaveFileNameW, OFN_EXPLORER, OFN_HIDEREADONLY,
            OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OPENFILENAMEW,
        },
        Input::KeyboardAndMouse::{GetKeyState, SetCapture, VK_CONTROL, VK_SHIFT},
        WindowsAndMessaging::{
            DispatchMessageW, GetClientRect, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK,
            SetWindowTextW, WM_APP, WM_CHAR, WM_CLOSE, WM_IME_ENDCOMPOSITION,
            WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP,
            WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_TIMER,
        },
    },
};

const WAKE: u32 = WM_APP + 143;

fn handle_path_char(
    wizard: &mut Wizard,
    surrogate: &mut Option<u16>,
    composing: bool,
    wparam: usize,
) -> Option<Action> {
    if composing && matches!(wparam, 8 | 13 | 27 | 127) {
        return None;
    }
    if wparam == 127 {
        wizard.delete_word_back();
        *surrogate = None;
        return Some(Action::None);
    }
    let ch = tray_win32::decode_character(surrogate, wparam)?;
    wizard.edit_path(&ch.to_string());
    Some(Action::None)
}

fn folder(selection: &Path) -> Option<PathBuf> {
    let parent = selection.parent()?;
    if parent
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("V-Notch"))
    {
        Some(parent.to_owned())
    } else {
        Some(parent.join("V-Notch"))
    }
}

fn browse(owner: HWND, title: &str) -> Result<Option<String>> {
    let title = wide(title);
    let filter = wide("Folder\0*.none\0");
    let mut file = wide("V-Notch");
    file.resize(32768, 0);
    let mut params = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>().try_into()?,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        nFilterIndex: 1,
        lpstrTitle: title.as_ptr(),
        lpstrFile: file.as_mut_ptr(),
        nMaxFile: file.len().try_into()?,
        Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_HIDEREADONLY | OFN_OVERWRITEPROMPT,
        ..Default::default()
    };
    // SAFETY: the file buffer, filter and title outlive the modal call. Like
    // DirectoryPage we only use the selected parent, never write the file.
    if unsafe { GetSaveFileNameW(&raw mut params) } == 0 {
        // SAFETY: queried on the same thread immediately after the failed call.
        let error = unsafe { CommDlgExtendedError() };
        if error == 0 {
            return Ok(None);
        }
        return Err(format!("GetSaveFileNameW failed ({error})").into());
    }
    let end = file
        .iter()
        .position(|&unit| unit == 0)
        .ok_or("Unterminated selection")?;
    let path = String::from_utf16(&file[..end])?;
    Ok(folder(Path::new(&path)).map(|p| p.to_string_lossy().into_owned()))
}

struct Session(i64);
impl Drop for Session {
    fn drop(&mut self) {
        let _ = AppSession::destroy(self.0);
    }
}

fn dispatch(
    w: &mut Wizard,
    owner: HWND,
    session: &AppSession,
    action: Action,
) -> Result<Option<i32>> {
    let title = w.loc.get("setup.windowTitle");
    match action {
        Action::None => {}
        Action::Message(body) => {
            let icon = if body == w.loc.get("setup.install.inProgress")
                || body == w.loc.get("setup.directory.adminRequired")
            {
                MB_ICONINFORMATION
            } else {
                MB_ICONWARNING
            };
            message(owner, &title, &body, MB_OK | icon);
        }
        Action::Browse => match browse(owner, &w.loc.get("setup.directory.headline")) {
            Ok(Some(path)) => w.set_directory(path),
            Ok(None) => {}
            Err(error) => {
                message(owner, &title, &error.to_string(), MB_OK | MB_ICONWARNING);
            }
        },
        Action::Install(options) => w.install(session, options),
        Action::Exit { code, launch } => {
            if launch {
                w.launch_installed()?;
            }
            return Ok(Some(code));
        }
    }
    Ok(None)
}

struct SetupWindow<'a> {
    wizard: Wizard,
    popup: Popup,
    view: SetupView,
    session: &'a AppSession,
    settings: &'a NotchSettings,
    pressed_link: Option<String>,
    drag: Option<f64>,
    scroll_target: Option<f64>,
    surrogate: Option<u16>,
    language: String,
    clock: FrameClock,
    last: Instant,
}
pub fn run_setup(mut wizard: Wizard, settings: &NotchSettings) -> Result<i32> {
    let popup = Popup::new(
        null_mut(),
        &wizard.loc.get("setup.windowTitle"),
        super::PopupKind::Setup,
    )?;
    let view = SetupView::new(popup.dpi, 800.0, 620.0)?;
    let id = Session(AppSession::create(popup.hwnd as isize, WAKE, None)?);
    let session = AppSession::acquire(id.0).ok_or("Setup session expired")?;
    let mut clock = FrameClock::new()?;
    clock.display_changed(None);
    wizard.set_fps(dialog_fps(settings, Some(clock.refresh)));
    let mut window = SetupWindow {
        language: wizard.loc.current_language(),
        wizard,
        popup,
        view,
        session: &session,
        settings,
        pressed_link: None,
        drag: None,
        scroll_target: None,
        surrogate: None,
        clock,
        last: Instant::now(),
    };
    window.run()
}

impl SetupWindow<'_> {
    fn play_control_sound(&self, control: Control) {
        let cue = match control {
            Control::Next | Control::Back => InteractionCue::Navigate,
            Control::Language(_) => InteractionCue::Select,
            Control::Agree | Control::Startup | Control::Launch => {
                if self.wizard.checked(control) {
                    InteractionCue::ToggleOff
                } else {
                    InteractionCue::ToggleOn
                }
            }
            Control::Close
            | Control::Cancel
            | Control::Browse
            | Control::Path
            | Control::Terms
            | Control::TermsLink(_) => InteractionCue::Click,
        };
        crate::sounds::play(self.settings, cue);
    }

    fn step_scroll(&mut self, dt: f64) -> bool {
        let Some(target) = self.scroll_target else {
            return false;
        };
        let current = SetupView::scroll_value(&self.wizard);
        let (next, settled) = smooth_wheel_step(current, target, dt, self.wizard.reduced());
        self.view.set_scroll_value(&mut self.wizard, next);
        if settled {
            self.scroll_target = None;
        }
        (next - current).abs() > 1e-6 || settled
    }

    fn paint(&mut self) -> Result<()> {
        self.view.draw(&mut self.wizard)?;
        self.popup.present(&self.view.image, false)?;
        if !self.wizard.transitioning() {
            if let Some(link) = self.view.focus_link(&self.wizard) {
                self.popup.announce(link);
            } else {
                self.popup.announce(&self.wizard.announcement());
            }
        }
        let period = if self.wizard.moving()
            || self.scroll_target.is_some()
            || self.view.status_animating(&self.wizard)
        {
            self.clock.animation_period(self.settings)
        } else if self.wizard.installing() {
            // Fallback drain if a Win32 modal loop (drag/resize/MessageBox) swallows WAKE.
            std::time::Duration::from_millis(250)
        } else {
            self.wizard
                .caret_blink_period()
                .unwrap_or(std::time::Duration::ZERO)
        };
        self.clock.schedule(self.last, period);
        Ok(())
    }

    fn dispatch(&mut self, action: Action) -> Result<Option<i32>> {
        let current = self.wizard.loc.current_language();
        if current != self.language {
            let title = wide(&self.wizard.loc.get("setup.windowTitle"));
            // SAFETY: SetWindowTextW copies the translated title during this call.
            if unsafe { SetWindowTextW(self.popup.hwnd, title.as_ptr()) } == 0 {
                return Err(io::Error::last_os_error().into());
            }
            self.language = current;
        }
        dispatch(&mut self.wizard, self.popup.hwnd, self.session, action)
    }

    fn reset_page_state(&mut self) {
        self.pressed_link = None;
        self.wizard.pressed = None;
        self.popup.release();
        self.drag = None;
        self.scroll_target = None;
        self.view.set_thumb_state(ThumbState::Idle);
        self.surrogate = None;
        self.popup.set_composing(false);
        set_aux_cursor(0);
    }

    fn run(&mut self) -> Result<i32> {
        let initial = self.wizard.advance(0.0);
        if let Some(code) = self.dispatch(initial)? {
            return Ok(code);
        }
        self.paint()?;
        while let Some(msg) = self.popup.next(&mut self.clock)? {
            if let Some(code) = self.step_message(&msg)? {
                return Ok(code);
            }
        }
        Ok(1)
    }

    fn advance_before_input(&mut self) -> Result<(Option<i32>, bool)> {
        // Charge idle time to the old page before input or a job starts a new turn.
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f64();
        let previous = self.wizard.page();
        let was_turning = self.wizard.transitioning();
        let tick = self.wizard.advance(dt);
        self.last = now;
        if let Some(code) = self.dispatch(tick)? {
            return Ok((Some(code), false));
        }
        let mut changed =
            previous != self.wizard.page() || (was_turning && !self.wizard.transitioning());
        if changed {
            // Rebuild hit targets before handling input on the final frame.
            self.view.draw(&mut self.wizard)?;
        } else {
            changed |= self.step_scroll(dt);
        }
        Ok((None, changed))
    }

    fn step_message(&mut self, msg: &MSG) -> Result<Option<i32>> {
        let (exit, changed) = self.advance_before_input()?;
        if exit.is_some() {
            return Ok(exit);
        }
        let page = self.wizard.page();
        let turning = self.wizard.transitioning();
        if let Some(action) = self.event(msg)? {
            if let Some(code) = self.dispatch(action)? {
                return Ok(Some(code));
            }
            // Drain events queued while a modal dialog (e.g., MessageBoxW) ran its own loop.
            let _ = self.drain();
        } else if !changed {
            return Ok(None);
        }
        if page != self.wizard.page() || (!turning && self.wizard.transitioning()) {
            self.reset_page_state();
        }
        self.paint()?;
        Ok(None)
    }
    fn resize(&mut self) -> Result<bool> {
        let mut area = RECT::default();
        // SAFETY: The window is live and the destination RECT is writable.
        if unsafe { GetClientRect(self.popup.hwnd, &raw mut area) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let scale = f64::from(self.popup.dpi) / 96.0;
        let size = (
            f64::from(area.right) / scale,
            f64::from(area.bottom) / scale,
        );
        if size == self.view.size() {
            return Ok(false);
        }
        self.view = SetupView::new(self.popup.dpi, size.0, size.1)?;
        Ok(true)
    }
    fn reposition(&mut self) -> Result<()> {
        self.clock.display_changed(None);
        self.wizard
            .set_fps(dialog_fps(self.settings, Some(self.clock.refresh)));
        let (width, height) = self.view.size();
        self.view = SetupView::new(self.popup.dpi(), width, height)?;
        Ok(())
    }

    fn drain(&mut self) -> bool {
        let mut events = Vec::new();
        let mut handled = false;
        while self.session.drain_events(&mut events, 64) > 0 {
            for event in events.drain(..) {
                handled |= self.wizard.event(&event);
            }
        }
        handled
    }

    fn ime_event(&mut self, msg: &MSG) -> bool {
        match msg.message {
            WM_IME_STARTCOMPOSITION => self.popup.set_composing(true),
            WM_IME_ENDCOMPOSITION => self.popup.set_composing(false),
            WM_KEYDOWN if self.popup.composing() => {}
            _ => return false,
        }
        // SAFETY: Forward IME notifications and mid-composition keys to DefWindowProcW.
        unsafe {
            DispatchMessageW(msg);
        }
        true
    }

    fn path_char(&mut self, wparam: usize) -> Option<Action> {
        handle_path_char(
            &mut self.wizard,
            &mut self.surrogate,
            self.popup.composing(),
            wparam,
        )
    }

    fn motion_event(&mut self) -> Action {
        self.wizard
            .set_reduced(super::super::system_reduces_motion());
        if self.wizard.reduced() {
            self.step_scroll(0.0);
        }
        self.wizard.advance(0.0)
    }

    fn dispatch_default(msg: &MSG) {
        // SAFETY: Popup::next returned a message for our window on this thread.
        unsafe {
            DispatchMessageW(msg);
        }
    }

    fn input_event(&mut self, msg: &MSG) -> Result<Option<Action>> {
        if self.wizard.transitioning() && msg.message != WM_CHAR {
            return Ok(None);
        }
        match msg.message {
            WM_LBUTTONUP | WM_LBUTTONDOWN | WM_MOUSEMOVE => self.pointer(msg),
            WM_MOUSEWHEEL => {
                self.wheel(msg)?;
                Ok(Some(Action::None))
            }
            WM_KEYDOWN if matches!(msg.wParam, 13 | 27 | 32) && msg.lParam & (1 << 30) != 0 => {
                Ok(None)
            }
            WM_KEYDOWN => self.key(msg.wParam),
            WM_KEYUP if msg.wParam == 32 => Ok(self
                .wizard
                .space_up()
                .map(|button| self.activate_control(button))),
            WM_CHAR if self.popup.composing() && matches!(msg.wParam, 8 | 13 | 27 | 127) => {
                Ok(None)
            }
            WM_CHAR if self.wizard.focus == Some(Control::Path) => Ok(self.path_char(msg.wParam)),
            _ => {
                Self::dispatch_default(msg);
                Ok(None)
            }
        }
    }

    fn timer_tick_needed(&mut self) -> bool {
        let drained = self.drain();
        drained
            || self.wizard.moving()
            || self.scroll_target.is_some()
            || self.view.status_animating(&self.wizard)
            || self.wizard.caret_blink_period().is_some()
    }

    fn event(&mut self, msg: &MSG) -> Result<Option<Action>> {
        if self.ime_event(msg) {
            return Ok(None);
        }
        match msg.message {
            WM_CLOSE | CLOSE => return Ok(Some(self.wizard.press(Control::Close))),
            MOTION => return Ok(Some(self.motion_event())),
            REPOSITION => self.reposition()?,
            WAKE => {
                if !self.drain() {
                    return Ok(None);
                }
            }
            RESIZED => {
                let drained = self.drain();
                if !self.resize()? && !drained {
                    return Ok(None);
                }
            }
            LEAVE | BLUR | RELEASE => return self.pointer(msg),
            WM_LBUTTONUP | WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_MOUSEWHEEL | WM_KEYDOWN
            | WM_KEYUP | WM_CHAR => return self.input_event(msg),
            WM_TIMER => {
                if !self.timer_tick_needed() {
                    return Ok(None);
                }
            }
            _ => {
                Self::dispatch_default(msg);
                return Ok(None);
            }
        }
        Ok(Some(Action::None))
    }
    fn wheel(&mut self, msg: &MSG) -> Result<()> {
        let mut cursor = msg.pt;
        // SAFETY: The event includes a screen point which is converted in place.
        if unsafe { ScreenToClient(self.popup.hwnd, &raw mut cursor) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let scale = f64::from(self.popup.dpi) / 96.0;
        let point = self
            .view
            .content_point((f64::from(cursor.x) / scale, f64::from(cursor.y) / scale));
        if !self.view.can_scroll(point) {
            return Ok(());
        }
        let delta = crate::window::wheel_delta(msg.wParam);
        let base = self
            .scroll_target
            .unwrap_or_else(|| SetupView::scroll_value(&self.wizard));
        let target = (base - f64::from(delta) * 0.4).clamp(0.0, self.view.max_scroll());
        if self.wizard.reduced() {
            self.view.set_scroll_value(&mut self.wizard, target);
            self.scroll_target = None;
        } else {
            self.scroll_target = Some(target);
        }
        Ok(())
    }

    fn update_cursor(&self, hit: Option<Control>, point: (f64, f64)) {
        let code = if hit == Some(Control::Path) {
            2
        } else {
            u8::from(
                hit.is_some()
                    || self.drag.is_some()
                    || self.view.hover_scroll(point)
                    || self.view.link(&self.wizard, point).is_some(),
            )
        };
        set_aux_cursor(code);
    }

    fn grab_scroll(&mut self, point: (f64, f64)) -> Option<Action> {
        let offset = self.view.grab_scroll(point)?;
        // SAFETY: Capture is released by the button-up handler.
        unsafe { SetCapture(self.popup.hwnd) };
        self.scroll_target = None;
        self.drag = Some(offset);
        self.view.set_thumb_state(ThumbState::Dragged);
        set_aux_cursor(1);
        self.view.drag_scroll(&mut self.wizard, point.1 - offset);
        Some(Action::None)
    }

    fn press(&mut self, hit: Option<Control>, point: (f64, f64)) -> Result<Option<Action>> {
        self.surrogate = None;
        self.popup.set_composing(false);
        self.wizard.cancel_space();
        self.wizard.hover = hit;
        self.pressed_link = None;
        if let Some(action) = self.grab_scroll(point) {
            return Ok(Some(action));
        }
        if hit.is_none() && point.1 < 58.0 {
            self.popup.drag();
            return Ok(None);
        }
        self.wizard.pressed = hit;
        self.wizard.focus = hit;
        if hit == Some(Control::Path) {
            self.wizard.reset_caret_blink();
            // SAFETY: Read the modifier state of this thread's input queue.
            let extend = unsafe { GetKeyState(i32::from(VK_SHIFT)) } < 0;
            self.view.place_path(&mut self.wizard, point.0, extend)?;
        }
        if hit.is_none() {
            self.pressed_link = self.view.link(&self.wizard, point).map(str::to_owned);
        }
        if hit.is_some() || self.pressed_link.is_some() {
            // SAFETY: Capture is released by the button-up handler.
            unsafe { SetCapture(self.popup.hwnd) };
        }
        if let Some(control @ Control::Language(_)) = hit {
            self.scroll_target = None;
            return Ok(Some(self.activate_control(control)));
        }
        Ok(Some(Action::None))
    }

    fn pointer_move(&mut self, hit: Option<Control>, point: (f64, f64)) -> Result<Option<Action>> {
        self.popup.track_leave()?;
        self.update_cursor(hit, point);
        let thumb = if self.drag.is_some() {
            ThumbState::Dragged
        } else if self.view.hover_scroll(point) {
            ThumbState::Hovered
        } else {
            ThumbState::Idle
        };
        let thumb_changed = self.view.set_thumb_state(thumb);
        if let Some(offset) = self.drag {
            self.view.drag_scroll(&mut self.wizard, point.1 - offset);
        } else if self.wizard.pressed == Some(Control::Path) {
            self.view.place_path(&mut self.wizard, point.0, true)?;
        } else if self.wizard.hover == hit && !thumb_changed {
            return Ok(None);
        }
        self.wizard.hover = hit;
        Ok(Some(Action::None))
    }

    fn pointer_clear(&mut self, msg: u32) -> Option<Action> {
        if msg == RELEASE
            && self.drag.is_none()
            && self.pressed_link.is_none()
            && self.wizard.pressed.is_none()
        {
            return None;
        }
        let thumb = self.view.set_thumb_state(ThumbState::Idle);
        match msg {
            LEAVE => {
                self.popup.clear_leave();
                set_aux_cursor(0);
                (self.wizard.hover.take().is_some() || thumb).then_some(Action::None)
            }
            BLUR => {
                self.popup.clear_leave();
                set_aux_cursor(0);
                self.drag = None;
                self.pressed_link = None;
                self.surrogate = None;
                self.popup.release();
                (self.wizard.blur() || thumb).then_some(Action::None)
            }
            _ => {
                self.drag = None;
                self.pressed_link = None;
                (self.wizard.pressed.take().is_some() || thumb).then_some(Action::None)
            }
        }
    }

    fn pointer_release(&mut self, hit: Option<Control>, point: (f64, f64)) -> Action {
        self.drag = None;
        let pressed = self.wizard.pressed.take();
        self.wizard.hover = hit;
        let thumb = if self.view.hover_scroll(point) {
            ThumbState::Hovered
        } else {
            ThumbState::Idle
        };
        self.view.set_thumb_state(thumb);
        self.popup.release();
        if let Some(link) = self.pressed_link.take()
            && self.view.link(&self.wizard, point) == Some(link.as_str())
            && let Err(error) = open_link(self.popup.hwnd, &link)
        {
            crate::media::report(format_args!("Open terms link: {error}"));
        }
        if let Some(control) = pressed
            && hit == Some(control)
            && !matches!(control, Control::Language(_) | Control::Path)
        {
            return self.activate_control(control);
        }
        Action::None
    }

    fn pointer(&mut self, msg: &MSG) -> Result<Option<Action>> {
        if matches!(msg.message, RELEASE | WM_LBUTTONUP) {
            if lost_capture(msg.message, self.popup.captured()) {
                return Ok(self.pointer_clear(RELEASE));
            }
            if msg.message == RELEASE {
                return Ok(None);
            }
        }
        let point = self.view.content_point(self.popup.point(msg.lParam));
        let hit = self.view.hit(point);
        match msg.message {
            LEAVE | BLUR | RELEASE => Ok(self.pointer_clear(msg.message)),
            WM_LBUTTONDOWN => self.press(hit, point),
            WM_LBUTTONUP => Ok(Some(self.pointer_release(hit, point))),
            WM_MOUSEMOVE => self.pointer_move(hit, point),
            _ => Ok(Some(Action::None)),
        }
    }

    fn activate_control(&mut self, control: Control) -> Action {
        if matches!(control, Control::TermsLink(_)) {
            if let Some(link) = self.view.focus_link(&self.wizard)
                && let Err(error) = open_link(self.popup.hwnd, link)
            {
                crate::media::report(format_args!("Open terms link: {error}"));
            }
            return Action::None;
        }
        if control == Control::Terms {
            return Action::None;
        }
        if control == Control::Next && !self.wizard.next_enabled() {
            return Action::None;
        }
        self.play_control_sound(control);
        self.wizard.press(control)
    }

    fn path_clipboard(&mut self, key: usize) -> Result<()> {
        if key == 86 {
            let text = tray_win32::paste(self.popup.hwnd)?;
            self.wizard.edit_path(text.trim_end_matches(['\r', '\n']));
        } else if !self.wizard.selected_path().is_empty() {
            tray_win32::copy_text(self.popup.hwnd, self.wizard.selected_path())?;
            if key == 88 {
                self.wizard.edit_path("\u{7f}");
            }
        }
        Ok(())
    }

    fn key_modifiers() -> (bool, bool) {
        // SAFETY: Both keys are read from this thread's input queue.
        unsafe {
            (
                GetKeyState(i32::from(VK_CONTROL)) < 0,
                GetKeyState(i32::from(VK_SHIFT)) < 0,
            )
        }
    }

    fn enter_key(&mut self, path: bool) -> Action {
        let target = if path {
            Control::Next
        } else {
            self.wizard.focus.unwrap_or(Control::Next)
        };
        self.activate_control(target)
    }

    fn path_key(&mut self, key: usize, (ctrl, shift): (bool, bool)) -> Result<bool> {
        match key {
            65 if ctrl => self.wizard.select_all(),
            67 | 86 | 88 if ctrl => self.path_clipboard(key)?,
            37 | 39 if ctrl => self.wizard.move_word((key == 39, shift)),
            33..=40 => self.wizard.move_caret(key, shift),
            46 if ctrl => self.wizard.delete_word_forward(),
            46 => self.wizard.edit_path("\u{7f}"),
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn scroll_or_language_key(&mut self, key: usize) {
        self.scroll_target = None;
        if !self.view.language_key(&mut self.wizard, key) {
            self.view.scroll_key(&mut self.wizard, key);
        }
    }

    fn key(&mut self, key: usize) -> Result<Option<Action>> {
        let (ctrl, shift) = Self::key_modifiers();
        let path = self.wizard.focus == Some(Control::Path);
        match key {
            9 => {
                self.scroll_target = None;
                self.view.focus_next(&mut self.wizard, shift);
            }
            27 => return Ok(Some(self.activate_control(Control::Close))),
            32 if self.wizard.focus == Some(Control::Terms) => {
                self.scroll_target = None;
                self.view
                    .scroll_key(&mut self.wizard, if shift { 33 } else { 34 });
            }
            32 if !path => self.wizard.space_down(),
            13 => return Ok(Some(self.enter_key(path))),
            _ if path => {
                if !self.path_key(key, (ctrl, shift))? {
                    return Ok(None);
                }
            }
            33..=40 => self.scroll_or_language_key(key),
            _ => return Ok(None),
        }
        self.surrogate = None;
        Ok(Some(Action::None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_normalizes_only_the_last_directory() {
        assert_eq!(
            folder(Path::new(r"D:\Apps\V-Notch.none")),
            Some(PathBuf::from(r"D:\Apps\V-Notch"))
        );
        assert_eq!(
            folder(Path::new(r"D:\v-notch\V-Notch.none")),
            Some(PathBuf::from(r"D:\v-notch"))
        );
        assert_eq!(
            folder(Path::new(r"D:\V-Notch.none")),
            Some(PathBuf::from(r"D:\V-Notch"))
        );
    }

    #[test]
    fn ime_composition_gates_wm_char_control_keys_without_blocking_committed_text() {
        let mut wizard = Wizard::preview("en", r"D:\Thư mục\V-Notch".into(), 4);
        let mut surrogate = Some(0xd83d);
        for key in [8, 13, 27, 127] {
            assert_eq!(
                handle_path_char(&mut wizard, &mut surrogate, true, key),
                None
            );
        }
        assert_eq!(wizard.directory(), r"D:\Thư mục\V-Notch");
        assert_eq!(surrogate, Some(0xd83d));
        // Committed characters (including surrogate pairs) still pass through while composing.
        assert_eq!(
            handle_path_char(&mut wizard, &mut surrogate, true, 0xdcc1),
            Some(Action::None)
        );
        assert_eq!(wizard.directory(), "D:\\Thư mục\\V-Notch📁");
        assert_eq!(surrogate, None);
        assert_eq!(
            handle_path_char(&mut wizard, &mut surrogate, false, 8),
            Some(Action::None)
        );
        assert_eq!(wizard.directory(), r"D:\Thư mục\V-Notch");
        assert_eq!(
            handle_path_char(&mut wizard, &mut surrogate, false, 127),
            Some(Action::None)
        );
        assert_eq!(wizard.directory(), r"D:\Thư mục\");
    }
}
