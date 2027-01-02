use super::clipboard_win32;
use super::keyboard_win32;
use super::{Frame, HIT_AREA, NotchView, Result, StatusMenus, Surface, power_win32 as panel};
use crate::display::{Action, Menu, slider_drag};
use crate::display_view::{View, WIDTH};
use crate::display_worker::{Command, Reply, Worker};
use crate::media::report;
use crate::menu_motion::{StatusMenuHandoff, StatusMenuMorph, in_menu_surface};
use crate::power_view::{LEFT, TOP};
use crate::text_field::{Modifiers, TextMove};
use vnotch_core::audio::InteractionCue;
use vnotch_core::foundation::math::{MenuSurfaceMotionState, step_menu_surface};
use vnotch_core::platform::round_to_i32_ties_even as round;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, VK_A, VK_BACK, VK_C, VK_DELETE, VK_DOWN, VK_END,
    VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
    VK_V, VK_X,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, GetCursorPos, IsWindow, MSG, SW_SHOWNORMAL, WM_CHAR, WM_CLOSE, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
};
use windows_sys::core::w;

const BRIGHTNESS_TOOLTIP: u32 = 50;
const DISP_SETTLED: u8 = 1 << 0;
const DISP_MONITOR_FAILED: u8 = 1 << 1;
const DISP_DIRTY: u8 = 1 << 2;
const DISP_TRACK_LEAVE: u8 = 1 << 3;
const DISP_REDUCED: u8 = 1 << 4;

#[cfg(test)]
mod tests {
    use super::*;

    fn test_popup(menu: Menu) -> Result<Popup> {
        Ok(Popup {
            hwnd: std::ptr::null_mut(),
            menu,
            view: View::new(96)?,
            surface: None,
            pose: panel::entrance(),
            handoff: None,
            outgoing: None,
            morph: StatusMenuMorph::default(),
            glass: Default::default(),
            closing: None,
            last_bounds: None,
            last: 0.0,
            pressed: None,
            flags: DISP_SETTLED,
        })
    }

    #[test]
    fn moving_over_hours_does_not_focus_or_replace_text() -> Result<()> {
        let mut popup = test_popup(Menu::sample("Custom"))?;
        popup.hover(Some(Action::Hour(0)));
        assert_eq!(popup.menu.focus, None);
        popup.type_digit('1');
        assert_eq!(popup.menu.hours[0], "21:00");
        popup.select(Some(Action::Hour(0)));
        popup.hover(Some(Action::Hour(1)));
        assert_eq!(popup.menu.focus, Some(Action::Hour(0)));
        Ok(())
    }

    #[test]
    fn pointer_wheel_targets_the_hovered_control_and_preserves_the_time_draft() -> Result<()> {
        let mut popup = test_popup(Menu::sample("Custom"))?;
        popup.select(Some(Action::Hour(0)));
        popup.type_digit('1');
        assert!(matches!(
            popup.wheel_at(Some(Action::Brightness), true),
            Some(Command::Brightness(64))
        ));
        assert_eq!(popup.menu.focus, Some(Action::Hour(0)));
        assert_eq!(popup.menu.hours[0], "1");
        assert!(popup.wheel_at(None, true).is_none());
        popup.menu.error = Some("display.nightInvalidHours");
        popup.receive(Reply::MonitorWrite(64, false));
        assert_eq!(popup.menu.error, Some("display.nightInvalidHours"));
        popup.pressed = Some(Action::Apply);
        popup.capture_lost();
        assert_eq!(popup.pressed, Some(Action::Apply));
        Ok(())
    }

    #[test]
    fn monitor_failures_only_affect_the_latest_slider_tooltip() -> Result<()> {
        let mut popup = test_popup(Menu::sample("Custom"))?;
        popup.receive(Reply::MonitorWrite(62, false));
        assert!(!popup.flag(DISP_MONITOR_FAILED));
        popup.receive(Reply::MonitorWrite(63, false));
        assert!(popup.flag(DISP_MONITOR_FAILED));
        assert!(popup.menu.error.is_none());
        popup.receive(Reply::MonitorWrite(63, true));
        assert!(!popup.flag(DISP_MONITOR_FAILED));
        Ok(())
    }

    #[test]
    fn slider_arrow_and_page_keys_adjust_without_leaving_focus() -> Result<()> {
        let mut popup = test_popup(Menu::sample("Custom"))?;
        popup.select(Some(Action::Brightness));
        assert!(matches!(
            popup.slider_key(VK_UP, false),
            Some(Command::Brightness(64))
        ));
        assert!(matches!(
            popup.slider_key(VK_DOWN, false),
            Some(Command::Brightness(63))
        ));
        assert!(matches!(
            popup.slider_key(VK_LEFT, true),
            Some(Command::Brightness(64))
        ));
        assert_eq!(popup.menu.focus, Some(Action::Brightness));
        popup.select(Some(Action::Strength));
        assert!(matches!(
            popup.slider_key(VK_NEXT, false),
            Some(Command::Options(_))
        ));
        assert_eq!(popup.menu.options.as_ref().unwrap().strength, 37);
        Ok(())
    }

    #[test]
    fn hour_editing_supports_inline_replacement_and_rejects_invalid_initial_colon() -> Result<()> {
        let mut popup = test_popup(Menu::sample("Custom"))?;
        popup.select(Some(Action::Hour(0)));
        popup.type_digit(':');
        assert_eq!(popup.menu.hours[0], "21:00");
        popup.move_caret(VK_HOME, false);
        popup.move_caret(VK_RIGHT, true);
        popup.type_digit('1');
        assert_eq!(popup.menu.hours[0], "11:00");
        popup.key(VK_DELETE);
        assert_eq!(popup.menu.hours[0], "1:00");
        popup.type_digit('8');
        assert_eq!(popup.menu.hours[0], "18:00");
        Ok(())
    }

    #[test]
    fn slider_steps_clamp_without_overflow_and_hour_typing_inserts_colon() -> Result<()> {
        let mut popup = test_popup(Menu::sample("Custom"))?;
        popup.menu.focus = Some(Action::Brightness);
        popup.menu.brightness = Some(u8::MAX);
        assert!(matches!(popup.step(true), Some(Command::Brightness(100))));
        assert!(popup.step(true).is_none());
        popup.menu.brightness = Some(0);
        assert!(popup.step(false).is_none());
        popup.menu.focus = Some(Action::Strength);
        popup.menu.options.as_mut().unwrap().strength = 120;
        assert!(popup.step(false).is_some());
        assert_eq!(popup.menu.options.as_ref().unwrap().strength, 99);
        popup.select(Some(Action::Hour(0)));
        for ch in ['2', '2', '3', '0', '9', 'x'] {
            popup.type_digit(ch);
        }
        assert_eq!(popup.menu.hours[0], "22:30");
        Ok(())
    }

    #[test]
    fn appearance_unavailable_sets_feedback_and_hour_wheel_and_large_slider_steps_work()
    -> Result<()> {
        let mut popup = test_popup(Menu::sample("Loading"))?;
        popup.receive(Reply::Appearance(Some(false), None));
        assert_eq!(popup.menu.error, Some("display.nightUnavailable"));
        let mut custom = test_popup(Menu::sample("Custom"))?;
        custom.select(Some(Action::Hour(0)));
        assert_eq!(custom.key(VK_SPACE), None);
        assert_eq!(custom.key(VK_RETURN), Some(Action::Apply));
        assert!(custom.wheel_at(Some(Action::Hour(0)), true).is_none());
        assert_eq!(custom.menu.hours[0], "21:15");
        assert!(custom.page_or_edge(VK_PRIOR).is_none());
        assert_eq!(custom.menu.hours[0], "22:15");
        custom.select(Some(Action::Brightness));
        assert!(matches!(
            custom.page_or_edge(VK_PRIOR),
            Some(Command::Brightness(68))
        ));
        assert!(matches!(
            custom.page_or_edge(VK_HOME),
            Some(Command::Brightness(0))
        ));
        assert!(matches!(
            custom.page_or_edge(VK_END),
            Some(Command::Brightness(100))
        ));
        Ok(())
    }

    #[test]
    fn initial_appearance_reply_snaps_schedule_and_controls_from_loading_frame() -> Result<()> {
        let mut popup = test_popup(Menu::sample("Loading"))?;
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        popup.view.draw(&popup.menu, &locale, "default")?;
        popup.receive(Reply::Appearance(
            Some(false),
            Some(vnotch_core::display::NightLightOptions {
                enabled: Some(true),
                strength: 42,
                sun_available: true,
                schedule_enabled: true,
                sunset_to_sunrise: false,
                start_minutes: 1260,
                end_minutes: 420,
            }),
        ));
        popup.view.draw(&popup.menu, &locale, "default")?;
        assert!(!popup.view.moving());
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Session {
    pub popup: Option<Popup>,
    worker: Option<Worker>,
}

impl Session {
    pub(super) fn close(
        &mut self,
        layer: &mut super::desktop_layer::Layer,
        clicks: &mut super::visibility::Clicks,
        tooltip: &mut super::Tooltip,
    ) {
        if let Some(popup) = self.popup.take() {
            tooltip.hide_target(BRIGHTNESS_TOOLTIP);
            if popup.closing.is_none() {
                layer.defer_topmost(std::time::Instant::now());
                if let Some(worker) = &self.worker {
                    worker.close();
                }
            }
            clicks.popup = None;
        }
    }

    pub(super) fn begin_close(
        &mut self,
        now: f64,
        instant: bool,
        layer: &mut super::desktop_layer::Layer,
    ) -> bool {
        if instant || self.popup.as_ref().is_none_or(|p| p.last_bounds.is_none()) {
            return false;
        }
        if let Some(popup) = &mut self.popup
            && popup.closing.is_none()
        {
            layer.defer_topmost(std::time::Instant::now());
            // SAFETY: Only release capture owned by this popup on its UI thread.
            unsafe {
                if GetCapture() == popup.hwnd {
                    ReleaseCapture();
                }
            }
            popup.pressed = None;
            popup.view.set_pressed(None);
            if let Some(worker) = &self.worker {
                worker.close();
            }
            popup.closing = Some(panel::CloseFade::start(popup.pose, now));
        }
        true
    }

    fn step_view(
        &mut self,
        (now, reduced): (f64, bool),
        locale: &vnotch_core::i18n::LocaleService,
        accent: &str,
    ) -> Result<Option<f64>> {
        let Some(popup) = &mut self.popup else {
            return Ok(None);
        };
        popup.set_flag(DISP_REDUCED, reduced);
        let active = !popup.flag(DISP_SETTLED) || popup.morph.moving() || popup.caret_blinking();
        let dt = if active {
            (now - popup.last) / 1000.0
        } else {
            0.0
        };
        popup.last = now;
        let blink = popup
            .view
            .caret_blink_due(dt, (popup.caret_blinking(), reduced));
        let dirty = popup.flag(DISP_DIRTY) || popup.view.moving() || blink;
        popup.set_flag(DISP_DIRTY, dirty);
        popup.view.advance_with_reduced(dt, reduced);
        popup
            .view
            .set_morphing(popup.glass.enabled() || popup.morph.moving());
        if popup.flag(DISP_DIRTY) {
            let _overlay = popup
                .glass
                .enabled()
                .then(crate::canvas::GlassOverlay::begin);
            popup.view.draw(&popup.menu, locale, accent)?;
        }
        Ok(Some(dt))
    }

    fn drain_updates(&mut self) -> (bool, bool) {
        let Some(worker) = &self.worker else {
            return (false, false);
        };
        let replies = worker.drain();
        let Some(popup) = self.popup.as_mut().filter(|p| p.closing.is_none()) else {
            return (false, false);
        };
        let changed = !replies.is_empty();
        for reply in replies {
            if popup.receive(reply) {
                return (changed, true);
            }
        }
        (changed, false)
    }

    pub(super) fn owns(&self, hwnd: HWND) -> bool {
        self.popup.as_ref().is_some_and(|p| p.hwnd == hwnd)
    }

    pub(super) fn open(&self) -> bool {
        self.popup.as_ref().is_some_and(|p| p.closing.is_none())
    }

    pub(super) fn anchor(&self) -> Option<POINT> {
        self.popup
            .as_ref()
            .filter(|p| p.closing.is_none())
            .and_then(|p| p.last_bounds)
            .map(|r| POINT {
                x: r.left,
                y: r.top,
            })
    }

    pub(super) fn capture_handoff(&self, scale: f64) -> Option<StatusMenuHandoff> {
        self.popup.as_ref()?.capture_handoff(scale)
    }

    pub(super) fn detach_hwnd(&mut self) -> Option<panel::OutgoingWindow> {
        let popup = self.popup.as_mut().filter(|p| p.closing.is_none())?;
        // SAFETY: Only release capture owned by this popup on its UI thread.
        unsafe {
            if GetCapture() == popup.hwnd {
                ReleaseCapture();
            }
        }
        panel::OutgoingWindow::take(&mut popup.hwnd)
    }

    pub(super) fn moving(&self) -> bool {
        self.popup.as_ref().is_some_and(Popup::moving)
    }

    pub(super) fn trim_idle(&mut self) {
        if self.popup.is_none() {
            self.worker = None;
        }
    }

    fn build_menu(&mut self, hwnd: HWND, probe: bool) -> Result<Menu> {
        if probe {
            return Ok(Menu::sample("Manual"));
        }
        if self.worker.is_none() {
            self.worker = Some(Worker::start(hwnd as isize)?);
        }
        if let Some(worker) = &mut self.worker {
            worker.open();
        }
        Ok(Menu {
            loading: true,
            ..Menu::default()
        })
    }
}

pub(super) struct Popup {
    pub hwnd: HWND,
    menu: Menu,
    view: View,
    surface: Option<Surface<()>>,
    pose: MenuSurfaceMotionState,
    handoff: Option<StatusMenuHandoff>,
    outgoing: Option<panel::OutgoingWindow>,
    morph: StatusMenuMorph,
    glass: super::glass_win32::MenuGlass,
    closing: Option<panel::CloseFade>,
    last_bounds: Option<RECT>,
    last: f64,
    pressed: Option<Action>,
    flags: u8,
}

impl Drop for Popup {
    fn drop(&mut self) {
        if !self.hwnd.is_null() {
            // SAFETY: The owning UI thread tears down its popup while its window state is still live.
            unsafe {
                if IsWindow(self.hwnd) != 0 {
                    DestroyWindow(self.hwnd);
                }
            }
        }
    }
}

impl Popup {
    fn show_surface(
        &mut self,
        (frame, offset, scale): (&Frame, f64, f64),
        current: &mut Option<RECT>,
        (work, changed): (RECT, bool),
    ) -> Result<()> {
        let target = (WIDTH, self.view.height);
        self.morph.retarget_size(target);
        let mut pose = self.pose;
        let (dx, dy) = self.morph.offset();
        pose.x += dx;
        pose.y += dy;
        let mut pos = display_pos(frame, offset, pose, scale);
        let bounds = panel::fit_panel(
            &mut pos,
            work,
            (pose.scale_x * scale, pose.scale_y * scale),
            self.morph.current_size(target),
        );
        if self.glass.enabled() {
            let first = self.surface.is_none();
            let redraw = self.flag(DISP_DIRTY);
            let shown = self.glass.present(
                (self.hwnd, &mut self.surface),
                (&self.view.image, redraw),
                (bounds, (LEFT, TOP)),
            )?;
            self.set_flag(DISP_DIRTY, false);
            self.last_bounds = Some(shown);
            *current = Some(shown);
            if first {
                panel::show(self.hwnd);
                self.outgoing = None;
            }
            return Ok(());
        }
        if !changed && current.is_some_and(|b| b.left == bounds.left && b.top == bounds.top) {
            return Ok(());
        }
        self.last_bounds = Some(bounds);
        *current = Some(bounds);
        self.upload_surface((pos, target), (pose, scale), changed)
    }

    fn upload_surface(
        &mut self,
        (pos, target): (POINT, (f64, f64)),
        (pose, scale): (MenuSurfaceMotionState, f64),
        changed: bool,
    ) -> Result<()> {
        let composed = self.morph.compose(&self.view.image, target, scale);
        let source = composed.unwrap_or(&self.view.image);
        let first = changed && panel::upload(&mut self.surface, source, pose, scale)?;
        self.set_flag(DISP_DIRTY, false);
        let surface = self.surface.as_ref().ok_or("Missing Display surface")?;
        surface.show_at(self.hwnd, pos, crate::render::byte(255.0 * pose.opacity))?;
        if first {
            panel::show(self.hwnd);
            self.outgoing = None;
        }
        Ok(())
    }

    fn seed_handoff(
        &mut self,
        (frame, scale): (&Frame, f64),
        (reduced, blur): (bool, bool),
        (offset, (work, now)): (f64, (RECT, f64)),
    ) -> bool {
        let Some(handoff) = self.handoff.take() else {
            return false;
        };
        let mut target = display_pos(frame, offset, panel::initial_motion(true), scale);
        let rect = panel::fit_panel(&mut target, work, (scale, scale), (WIDTH, self.view.height));
        let ctx = panel::switch_context(rect, (scale, now), (blur, reduced));
        self.morph.start(&handoff, ctx);
        self.pose = if reduced {
            panel::initial_motion(true)
        } else {
            handoff.pose
        };
        self.last = now;
        self.set_flag(DISP_SETTLED, reduced);
        true
    }

    fn new(
        hwnd: HWND,
        view: View,
        menu: Menu,
        (pose, handoff, outgoing, last, settled): (
            MenuSurfaceMotionState,
            Option<StatusMenuHandoff>,
            Option<panel::OutgoingWindow>,
            f64,
            bool,
        ),
    ) -> Self {
        Self {
            hwnd,
            view,
            menu,
            surface: None,
            pose,
            handoff,
            outgoing,
            morph: StatusMenuMorph::default(),
            glass: Default::default(),
            closing: None,
            last_bounds: None,
            last,
            pressed: None,
            flags: DISP_DIRTY
                | if settled {
                    DISP_SETTLED | DISP_REDUCED
                } else {
                    0
                },
        }
    }

    fn flag(&self, bit: u8) -> bool {
        self.flags & bit != 0
    }

    fn set_flag(&mut self, bit: u8, on: bool) {
        if on {
            self.flags |= bit;
        } else {
            self.flags &= !bit;
        }
    }

    fn caret_blinking(&self) -> bool {
        matches!(self.menu.focus, Some(Action::Hour(i)) if self.view.hour_field.selection(&self.menu.hours[i]).is_empty())
            && !self.flag(DISP_REDUCED)
    }

    fn capture_handoff(&self, scale: f64) -> Option<StatusMenuHandoff> {
        let bounds = self.closing.is_none().then_some(self.last_bounds?)?;
        Some(panel::capture_handoff(
            self.glass
                .handoff_controls(self.morph.presented(&self.view.image)),
            (bounds, scale),
            self.pose,
            self.morph.velocity(),
        ))
    }

    pub fn moving(&self) -> bool {
        self.closing.is_some()
            || !self.flag(DISP_SETTLED)
            || self.morph.moving()
            || self.glass.moving()
            || self.caret_blinking()
    }

    fn receive_night(&mut self, enabled: Option<bool>) {
        let m = &mut self.menu;
        m.night_pending = false;
        if let Some(value) = enabled
            && let Some(options) = &mut m.options
        {
            options.enabled = Some(value);
            if m.error == Some("display.nightSaveFailed") {
                m.error = None;
            }
            if m.focus.is_some_and(|a| !m.enabled(a)) {
                m.focus = None;
                self.view.hour_field.reset(self.last);
            }
        } else {
            m.error = Some("display.nightSaveFailed");
        }
    }

    fn receive(&mut self, reply: Reply) -> bool {
        self.set_flag(DISP_DIRTY, true);
        let m = &mut self.menu;
        match reply {
            Reply::Appearance(light, options) => {
                let was_loading = m.loading;
                m.light = light;
                if options.is_none() {
                    m.error = Some("display.nightUnavailable");
                }
                m.load_options(options);
                m.loading = false;
                if was_loading {
                    self.view.snap_initial_appearance(m);
                }
            }
            Reply::Brightness(value) => m.brightness = value,
            Reply::MonitorWrite(value, applied) => {
                if m.brightness == Some(value) {
                    self.set_flag(DISP_MONITOR_FAILED, !applied);
                }
            }
            Reply::Theme(light) => {
                m.theme_pending = false;
                m.light = light;
                return light.is_none();
            }
            Reply::Night(enabled) => self.receive_night(enabled),
            Reply::SaveFailed(edit, state) => m.save_failed(&edit, state),
        }
        false
    }

    fn adjust(&mut self, action: Action, value: u8) -> Option<Command> {
        if !self.menu.enabled(action) {
            return None;
        }
        let m = &mut self.menu;
        match action {
            Action::Brightness if m.brightness != Some(value) => {
                m.brightness = Some(value);
                Some(Command::Brightness(value))
            }
            Action::Strength => {
                let options = m.options.as_mut()?;
                if options.strength == value {
                    return None;
                }
                options.strength = value;
                m.patch(action).map(Command::Options)
            }
            _ => None,
        }
    }

    fn step_by(&mut self, action: Action, delta: i16) -> Option<Command> {
        let current = match action {
            Action::Brightness => self.menu.brightness?,
            Action::Strength => self.menu.options.as_ref()?.strength,
            _ => return None,
        };
        let next = (i16::from(current.min(100)) + delta).clamp(0, 100);
        self.adjust(action, u8::try_from(next).ok()?)
    }

    fn step(&mut self, up: bool) -> Option<Command> {
        self.step_by(self.menu.focus?, if up { 1 } else { -1 })
    }

    fn slider_key(&mut self, key: u16, rtl: bool) -> Option<Command> {
        match key {
            VK_UP | VK_DOWN => self.step(key == VK_UP),
            VK_LEFT | VK_RIGHT => self.step((key == VK_RIGHT) != rtl),
            _ => self.page_or_edge(key),
        }
    }

    fn wheel_at(&mut self, target: Option<Action>, up: bool) -> Option<Command> {
        let action = target?;
        if let Action::Hour(i) = action {
            if self.menu.step_hour(i, if up { 15 } else { -15 }) && self.menu.focus == target {
                let text = &self.menu.hours[i];
                self.view
                    .hour_field
                    .place(text, (text.len(), self.last), false);
                self.view.reset_caret();
            }
            return None;
        }
        self.step_by(action, if up { 1 } else { -1 })
    }

    fn page_or_edge(&mut self, key: u16) -> Option<Command> {
        if let Some(Action::Hour(i)) = self.menu.focus {
            let delta = match key {
                VK_PRIOR => 60,
                VK_NEXT => -60,
                _ => return None,
            };
            if self.menu.step_hour(i, delta) {
                let text = &self.menu.hours[i];
                self.view
                    .hour_field
                    .place(text, (text.len(), self.last), false);
                self.view.reset_caret();
            }
            return None;
        }
        let delta = match key {
            VK_PRIOR => 5,
            VK_NEXT => -5,
            VK_HOME => -100,
            VK_END => 100,
            _ => return None,
        };
        self.step_by(self.menu.focus?, delta)
    }

    fn activate(&mut self, action: Action, probe: bool) -> Option<Command> {
        if !self.menu.enabled(action) {
            return None;
        }
        let m = &mut self.menu;
        match action {
            Action::Theme => {
                let light = !m.light?;
                if probe {
                    m.light = Some(light);
                } else {
                    m.theme_pending = true;
                }
                Some(Command::Theme(light))
            }
            Action::Night => {
                if probe {
                    let data = m.options.as_mut()?;
                    data.enabled = Some(!data.enabled?);
                } else {
                    m.night_pending = true;
                }
                Some(Command::Night)
            }
            Action::Schedule | Action::Solar | Action::Custom | Action::Apply => {
                m.patch(action).map(Command::Options)
            }
            _ => None,
        }
    }

    fn select(&mut self, action: Option<Action>) {
        self.menu.focus = action;
        self.view.hour_field.reset(self.last);
        if let Some(Action::Hour(i)) = action {
            self.view
                .hour_field
                .select_all(&self.menu.hours[i], self.last);
        }
        self.view.reset_caret();
    }

    fn hover(&mut self, hit: Option<Action>) {
        self.view.set_pointer_hover(hit);
        if !matches!(self.menu.focus, Some(Action::Hour(_))) {
            self.menu.focus = hit.filter(|a| !matches!(a, Action::Hour(_)));
        }
    }

    fn move_caret(&mut self, key: u16, shift: bool) {
        let Some(Action::Hour(i)) = self.menu.focus else {
            return;
        };
        let direction = match key {
            VK_LEFT => TextMove::Left,
            VK_RIGHT => TextMove::Right,
            VK_HOME => TextMove::Home,
            VK_END => TextMove::End,
            _ => return,
        };
        let mods = Modifiers {
            shift,
            control: false,
        };
        self.view
            .hour_field
            .move_cursor(&self.menu.hours[i], (direction, mods), self.last);
        self.view.reset_caret();
    }

    fn type_digit(&mut self, ch: char) {
        let Some(Action::Hour(i)) = self.menu.focus else {
            return;
        };
        if !self.menu.enabled(Action::Hour(i)) || (!ch.is_ascii_digit() && ch != ':') {
            return;
        }
        let field = &mut self.view.hour_field;
        let text = &mut self.menu.hours[i];
        let range = field.selection(text);
        if ch == ':' && (range.start != 2 || text[range.end..].contains(':')) {
            return;
        }
        let mut input = String::new();
        if range.start == 2 && ch != ':' && text.len() == 2 && !text.contains(':') {
            input.push(':');
        }
        input.push(ch);
        if field.insert(text, &input, (5, self.last)) {
            self.menu.error = None;
            self.view.reset_caret();
        }
    }

    fn hour_shortcut(&mut self, key: u16) {
        let Some(Action::Hour(i)) = self.menu.focus else {
            return;
        };
        let text = &mut self.menu.hours[i];
        let field = &mut self.view.hour_field;
        match key {
            VK_A => field.select_all(text, self.last),
            VK_C | VK_X if !field.selection(text).is_empty() => {
                match clipboard_win32::copy_text(self.hwnd, field.selected_text(text)) {
                    Ok(()) if key == VK_X => {
                        let _ = field.cut(text, self.last);
                        self.menu.error = None;
                    }
                    Ok(()) => {}
                    Err(error) => report(format_args!("Display time copy: {error}")),
                }
            }
            VK_V => match clipboard_win32::paste(self.hwnd) {
                Ok(value) => {
                    let value = value.trim();
                    if !value.is_empty()
                        && value.len() <= 5
                        && value.bytes().all(|b| b.is_ascii_digit() || b == b':')
                    {
                        for ch in value.chars() {
                            self.type_digit(ch);
                        }
                    }
                }
                Err(error) => report(format_args!("Display time paste: {error}")),
            },
            _ => {}
        }
        self.view.reset_caret();
    }

    fn key(&mut self, key: u16) -> Option<Action> {
        match key {
            VK_UP | VK_DOWN | VK_TAB => {
                let reverse = key == VK_UP || (key == VK_TAB && panel::shift_down());
                self.view.navigate(&mut self.menu, reverse);
                self.select(self.menu.focus);
            }
            VK_RETURN | VK_SPACE => {
                return match self.menu.focus {
                    Some(Action::Hour(_)) => (key == VK_RETURN).then_some(Action::Apply),
                    other => other,
                };
            }
            VK_BACK | VK_DELETE => {
                if let Some(Action::Hour(i)) = self.menu.focus
                    && self.menu.enabled(Action::Hour(i))
                {
                    let text = &mut self.menu.hours[i];
                    if key == VK_BACK {
                        self.view.hour_field.backspace(text, false, self.last);
                    } else {
                        self.view.hour_field.delete(text, false, self.last);
                    }
                    self.view.reset_caret();
                    self.menu.error = None;
                }
            }
            _ => {}
        }
        None
    }

    fn drag_slider(&mut self, action: Action, x: f64, release: bool) -> Option<Command> {
        // SAFETY: Only release capture owned by this popup.
        let captured = unsafe { GetCapture() == self.hwnd };
        let eval = captured.then(|| slider_drag(x)).flatten();
        if let Some((_, overflow, dir)) = eval {
            self.view.drag_slider(action, overflow, dir);
        }
        if release || !captured {
            self.pressed = None;
            self.view.release_slider(action);
            self.view.set_pressed(None);
            if captured {
                // SAFETY: GetCapture checked ownership above on this thread.
                unsafe {
                    ReleaseCapture();
                }
            }
        }
        eval.and_then(|(value, _, _)| self.adjust(action, value))
    }

    fn capture_lost(&mut self) {
        if let Some(action @ (Action::Brightness | Action::Strength | Action::Hour(_))) =
            self.pressed
        {
            self.pressed = None;
            self.view.release_slider(action);
            self.view.set_pressed(None);
            self.view.hour_field.dragging = false;
        }
    }

    fn update_cursor(&self, hit: Option<Action>) {
        let cursor = match hit {
            Some(Action::Hour(_)) => panel::CursorKind::IBeam,
            Some(_) => panel::CursorKind::Hand,
            None => panel::CursorKind::Arrow,
        };
        panel::set_cursor(self.hwnd, cursor);
    }

    fn pointer_down(&mut self, hit: Option<Action>, x: f64) -> Result<()> {
        self.view.set_pointer_hover(hit);
        self.select(hit);
        self.pressed = hit;
        self.view.set_pressed(hit);
        if let Some(Action::Hour(index)) = hit {
            let at = self.view.hour_index(&self.menu, index, x)?;
            self.view
                .hour_field
                .place(&self.menu.hours[index], (at, self.last), false);
            self.view.hour_field.dragging = true;
        }
        if matches!(
            hit,
            Some(Action::Brightness | Action::Strength | Action::Hour(_))
        ) {
            // SAFETY: Capture follows the originating window until release.
            unsafe {
                SetCapture(self.hwnd);
            }
        }
        Ok(())
    }

    fn drag_hour(&mut self, index: usize, message: u32, x: f64) -> Result<()> {
        // SAFETY: Only extend the selection while this popup owns capture.
        let captured = unsafe { GetCapture() == self.hwnd };
        if captured && message != WM_LBUTTONDOWN {
            let at = self.view.hour_index(&self.menu, index, x)?;
            self.view
                .hour_field
                .place(&self.menu.hours[index], (at, self.last), true);
            self.view.reset_caret();
        }
        if !captured || message == WM_LBUTTONUP {
            self.pressed = None;
            self.view.hour_field.dragging = false;
            self.view.set_pressed(None);
            if captured {
                // SAFETY: The capture above belongs to this thread's time field.
                unsafe {
                    ReleaseCapture();
                }
            }
        }
        Ok(())
    }

    fn pointer_move(&mut self, point: (f64, f64), hit: Option<Action>) {
        let inside = in_menu_surface(point, (WIDTH, self.view.height));
        if self.view.set_highlight_latch(inside && hit.is_none()) {
            self.set_flag(DISP_DIRTY, true);
        }
        self.hover(hit);
        self.view
            .set_pressed(self.pressed.filter(|a| Some(*a) == hit));
    }

    fn pointer(&mut self, msg: &MSG, scale: f64) -> Result<(Option<Action>, Option<Command>)> {
        let [xl, xh, yl, yh, ..] = msg.lParam.to_le_bytes();
        let x = f64::from(i16::from_le_bytes([xl, xh])) / scale / self.pose.scale_x;
        let y = f64::from(i16::from_le_bytes([yl, yh])) / scale / self.pose.scale_y;
        let hit = self.view.hit(&self.menu, (x, y));
        self.update_cursor(hit);
        if msg.message == WM_LBUTTONDOWN {
            let _ = self.view.set_highlight_latch(false);
            self.pointer_down(hit, x)?;
            self.view.drag_button((x, y));
        }
        if let Some(action @ (Action::Brightness | Action::Strength)) = self.pressed {
            return Ok((
                None,
                self.drag_slider(action, x, msg.message == WM_LBUTTONUP),
            ));
        }
        if let Some(Action::Hour(i)) = self.pressed {
            self.drag_hour(i, msg.message, x)?;
            return Ok((None, None));
        }
        if msg.message == WM_LBUTTONUP {
            let released = self.pressed.take().filter(|a| Some(*a) == hit);
            self.view.set_pressed(None);
            return Ok((released, None));
        }
        if msg.message == WM_MOUSEMOVE {
            self.pointer_move((x, y), hit);
            if self.view.drag_button((x, y)) {
                self.set_flag(DISP_DIRTY, true);
            }
        }
        Ok((None, None))
    }
}

fn display_pos(frame: &Frame, offset: f64, pose: MenuSurfaceMotionState, scale: f64) -> POINT {
    let area = HIT_AREA.get();
    let usage = f64::from(frame.page == NotchView::AiUsage);
    POINT {
        x: area.right
            - round(
                (offset + usage - frame.controls.dx[3] + (113.0 + LEFT) * pose.scale_x - pose.x)
                    * scale,
            ),
        y: area.top + round((41.0 + frame.status_y + usage + pose.y - TOP * pose.scale_y) * scale),
    }
}

impl Session {
    fn present_menu(
        &mut self,
        context @ panel::MenuFrame {
            frame,
            offset,
            now,
            reduced,
            center,
            scale,
            settings,
            locale,
            live,
        }: panel::MenuFrame<'_>,
        bounds: &mut Option<RECT>,
    ) -> Result<()> {
        let work = panel::work_area(center)?;
        if let Some(popup) = &mut self.popup
            && popup.glass.sync(
                (popup.hwnd, scale, now),
                (settings, reduced, live),
                context.button(panel::StatusMenu::Display),
                &mut popup.handoff,
            )?
        {
            popup.morph = StatusMenuMorph::default();
            popup.pose = panel::initial_motion(true);
            popup.set_flag(DISP_DIRTY, true);
        }
        let Some(dt) = self.step_view((now, reduced), locale, &settings.accent_color)? else {
            return Ok(());
        };
        let Some(popup) = &mut self.popup else {
            return Ok(());
        };
        let seeded = popup.seed_handoff(
            (frame, scale),
            (reduced, settings.enable_blur_effects),
            (offset, (work, now)),
        );
        let changed =
            popup.flag(DISP_DIRTY) || !popup.flag(DISP_SETTLED) || seeded || popup.morph.moving();
        let step_dt = if seeded { 0.0 } else { dt };
        let settled = step_menu_surface(&mut popup.pose, step_dt / 1.75, reduced)
            && popup.morph.advance(step_dt, reduced)
            && !popup.view.moving();
        popup.set_flag(DISP_SETTLED, settled);
        popup.show_surface((frame, offset, scale), bounds, (work, changed))
    }
}

impl StatusMenus<'_> {
    pub(super) fn toggle_display(&mut self, now: f64) -> Result<()> {
        if self.status.display.open() {
            panel::StatusMenu::Display.dismiss(self, now);
            return Ok(());
        }
        let (handoff, outgoing) = panel::StatusMenu::Display.begin_switch(self);
        let mut view = View::new(self.surface.renderer.dpi)?;
        view.set_reduced(self.reduced_motion);
        let menu = self.status.display.build_menu(self.hwnd, self.probe)?;
        let hwnd = panel::create(
            self.hwnd,
            self.center,
            w!("VNotchNativeDisplay"),
            w!("V-Notch Display"),
        )?;
        super::apply_visibility(hwnd, self.view.settings.invisible_mode);
        let (pose, pending) = panel::opening_handoff(handoff, self.reduced_motion);
        self.status.display.popup = Some(Popup::new(
            hwnd,
            view,
            menu,
            (pose, pending, outgoing, now, self.reduced_motion),
        ));
        Ok(())
    }

    fn open_display_settings(&mut self, colors: bool, now: f64) {
        panel::StatusMenu::Display.dismiss(self, now);
        if self.probe {
            return;
        }
        let target = if colors {
            w!("ms-settings:colors")
        } else {
            w!("ms-settings:display")
        };
        // SAFETY: Both URIs are fixed, null-terminated Windows Settings targets.
        let result = unsafe {
            windows_sys::Win32::UI::Shell::ShellExecuteW(
                self.hwnd,
                w!("open"),
                target,
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if result as isize <= 32 {
            report(format_args!(
                "Display settings launch failed: {}",
                result as isize
            ));
        }
    }

    pub(super) fn refresh_display(&mut self, now: f64) -> bool {
        let (changed, open_settings) = self.status.display.drain_updates();
        if open_settings {
            self.open_display_settings(true, now);
        }
        changed
    }

    pub(super) fn paint_display(&mut self, frame: &Frame, now: f64) -> Result<()> {
        let Some(popup) = &mut self.status.display.popup else {
            return Ok(());
        };
        if let Some(fade) = popup.closing {
            let done = if popup.glass.enabled() {
                popup
                    .glass
                    .close((popup.hwnd, &mut popup.surface), &popup.view.image, now)?
            } else {
                fade.paint(
                    (&mut popup.pose, popup.last_bounds),
                    (popup.hwnd, &mut popup.surface),
                    ((&popup.morph, &popup.view.image), (now, self.surface.scale)),
                )?
            };
            if done {
                panel::StatusMenu::Display.close(self);
            }
            return Ok(());
        }
        let Some(offset) = panel::StatusMenu::Display.presentation_offset(self, frame, now) else {
            return Ok(());
        };
        let context = self.surface.menu_frame(
            (frame, offset, now),
            self.center,
            (&self.view.settings, self.reduced_motion),
        );
        self.status
            .display
            .present_menu(context, &mut self.clicks.popup)?;
        self.sync_brightness_tooltip(now);
        Ok(())
    }

    pub(super) fn hide_brightness_tooltip(&mut self) {
        self.tooltip.hide_target(BRIGHTNESS_TOOLTIP);
    }

    fn sync_brightness_tooltip(&mut self, now: f64) {
        let mut point = POINT::default();
        let hovered = self.status.display.popup.as_ref().is_some_and(|popup| {
            popup.flag(DISP_MONITOR_FAILED)
                && popup.flag(DISP_TRACK_LEAVE)
                && popup.pressed.is_none()
                // SAFETY: GetCursorPos synchronously writes a local screen point.
                && unsafe { GetCursorPos(&raw mut point) } != 0
                && panel::wheel_point(popup.last_bounds, point, self.surface.scale, popup.pose)
                    .and_then(|pos| popup.view.hit(&popup.menu, pos))
                    == Some(Action::Brightness)
        });
        if hovered && !self.probe {
            let text = self
                .surface
                .renderer
                .locale
                .get("display.brightnessUnavailable");
            self.tooltip
                .hover(Some((BRIGHTNESS_TOOLTIP, text, point)), now);
        } else {
            self.hide_brightness_tooltip();
        }
        if self.tooltip.deadline().is_some() {
            self.needs_schedule = true;
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Unify keyboard, pointer and drag submissions on the owner thread"
    )]
    pub(super) fn display_event(&mut self, msg: &MSG, now: f64) -> Result<bool> {
        let Some(popup) = &mut self.status.display.popup else {
            return Ok(false);
        };
        if popup.closing.is_some() {
            if !panel::is_status_input(msg.message) {
                super::WindowInput::dispatch(self.hwnd, self.clipboard, msg);
            }
            return Ok(false);
        }
        if panel::repeat_activation(msg) {
            return Ok(false);
        }
        let mut command = None;
        let mut request = None;
        let previous = popup.menu.focus;
        match msg.message {
            WM_CLOSE => {
                panel::StatusMenu::Display.dismiss(self, now);
                return Ok(true);
            }
            WM_KEYDOWN => {
                let _ = popup.view.set_highlight_latch(false);
                popup.view.set_keyboard(true);
                let key = u16::try_from(msg.wParam)?;
                match key {
                    VK_ESCAPE => {
                        panel::StatusMenu::Display.escape(self, now);
                        return Ok(true);
                    }
                    VK_A | VK_C | VK_V | VK_X if keyboard_win32::modifiers().control => {
                        popup.hour_shortcut(key);
                    }
                    VK_LEFT | VK_RIGHT | VK_HOME | VK_END
                        if matches!(popup.menu.focus, Some(Action::Hour(_))) =>
                    {
                        popup.move_caret(key, panel::shift_down());
                    }
                    VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_HOME | VK_END | VK_PRIOR
                    | VK_NEXT
                        if matches!(
                            popup.menu.focus,
                            Some(Action::Brightness | Action::Strength)
                        ) =>
                    {
                        let rtl = vnotch_core::i18n::is_rtl_culture(
                            &self.surface.renderer.locale.current_culture(),
                        );
                        command = popup.slider_key(key, rtl);
                    }
                    VK_LEFT | VK_RIGHT
                        if matches!(popup.menu.focus, Some(Action::Solar | Action::Custom)) =>
                    {
                        let action = if key == VK_LEFT {
                            Action::Solar
                        } else {
                            Action::Custom
                        };
                        if popup.menu.enabled(action) {
                            popup.select(Some(action));
                            request = Some(action);
                        }
                    }
                    VK_PRIOR | VK_NEXT | VK_HOME | VK_END => command = popup.page_or_edge(key),
                    VK_BACK | VK_DELETE | VK_RETURN | VK_SPACE | VK_TAB | VK_UP | VK_DOWN => {
                        request = popup.key(key);
                    }
                    _ => {
                        super::WindowInput::dispatch(self.hwnd, self.clipboard, msg);
                        return Ok(false);
                    }
                }
            }
            super::RELEASE => {
                // SAFETY: Deferred capture loss must not revoke a newer gesture.
                if unsafe { GetCapture() } == popup.hwnd {
                    return Ok(false);
                }
                popup.capture_lost();
            }
            WM_CHAR => {
                if let Some(ch) = char::from_u32(u32::try_from(msg.wParam)?) {
                    popup.type_digit(ch);
                }
            }
            WM_MOUSEWHEEL => {
                let delta = super::wheel_delta(msg.wParam);
                let hit =
                    panel::wheel_point(popup.last_bounds, msg.pt, self.surface.scale, popup.pose)
                        .and_then(|point| popup.view.hit(&popup.menu, point));
                if delta == 0 || popup.pressed.is_some() || hit.is_none() {
                    return Ok(false);
                }
                command = popup.wheel_at(hit, delta > 0);
            }
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
                popup.view.set_keyboard(false);
                if msg.message == WM_MOUSEMOVE && !popup.flag(DISP_TRACK_LEAVE) {
                    super::WindowInput::track_window_leave(popup.hwnd)?;
                    popup.set_flag(DISP_TRACK_LEAVE, true);
                }
                let dragging_slider =
                    matches!(popup.pressed, Some(Action::Brightness | Action::Strength));
                (request, command) = popup.pointer(msg, self.surface.scale)?;
                if msg.message == WM_MOUSEMOVE
                    && !dragging_slider
                    && command.is_none()
                    && !popup.flag(DISP_DIRTY)
                    && previous == popup.menu.focus
                    && !matches!(popup.menu.focus, None | Some(Action::Hour(_)))
                {
                    return Ok(false);
                }
            }
            super::WM_MOUSELEAVE => {
                popup.set_flag(DISP_TRACK_LEAVE, false);
                panel::set_cursor(popup.hwnd, panel::CursorKind::Arrow);
                popup.view.set_keyboard(false);
                let _ = popup.view.set_highlight_latch(false);
                popup.view.set_pointer_hover(None);
                if !matches!(
                    popup.pressed,
                    Some(Action::Brightness | Action::Strength | Action::Hour(_))
                ) {
                    popup.pressed = None;
                    popup.view.set_pressed(None);
                    if !matches!(popup.menu.focus, Some(Action::Hour(_))) {
                        popup.select(None);
                    }
                }
            }
            _ => {
                super::WindowInput::dispatch(self.hwnd, self.clipboard, msg);
                return Ok(false);
            }
        }
        if let Some(action) = request {
            if !self.probe {
                let cue = match action {
                    Action::Settings => InteractionCue::Menu,
                    Action::Apply => InteractionCue::Confirm,
                    Action::Solar | Action::Custom => InteractionCue::Select,
                    _ => InteractionCue::Click,
                };
                crate::sounds::play(&self.view.settings, cue);
            }
            if action == Action::Settings || action == Action::Theme && popup.menu.light.is_none() {
                self.open_display_settings(action == Action::Theme, now);
                return Ok(true);
            }
            command = popup.activate(action, self.probe);
        }
        if !self.probe
            && let Some(edit) = command
        {
            let result = match &self.status.display.worker {
                Some(worker) => worker.submit(edit),
                None => Err(edit),
            };
            if let Err(failed) = result {
                report(format_args!("Display worker stopped"));
                match failed {
                    Command::Brightness(value) => {
                        popup.receive(Reply::MonitorWrite(value, false));
                    }
                    Command::Theme(_) => {
                        popup.menu.theme_pending = false;
                        self.open_display_settings(true, now);
                        return Ok(true);
                    }
                    Command::Night => popup.receive_night(None),
                    Command::Options(edit) => popup.menu.save_failed(&edit, None),
                    Command::Read | Command::Closed => {}
                }
            }
        }
        popup.set_flag(DISP_DIRTY, true);
        Ok(true)
    }
}
