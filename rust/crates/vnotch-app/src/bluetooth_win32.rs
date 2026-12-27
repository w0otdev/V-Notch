//! Control Center wireless list and Bluetooth radio page.
use super::{Frame, HIT_AREA, NotchView, Preview, Result, Surface, power_win32 as panel};
use crate::bluetooth::{Action, Menu};
use crate::bluetooth_view::View;
use crate::bluetooth_worker::Worker;
use crate::media::report;
use crate::menu_motion::{StatusMenuHandoff, StatusMenuMorph, in_menu_surface, smooth_wheel_step};
use crate::power_view::{LEFT, TOP};
use vnotch_core::audio::InteractionCue;
use vnotch_core::foundation::math::{MenuSurfaceMotionState, step_menu_surface};
use vnotch_core::platform::round_to_i32_ties_even as round;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_NEXT, VK_PRIOR, VK_RETURN, VK_SPACE,
    VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, IsWindow, MSG, SW_SHOWNORMAL, WM_CLOSE, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
};
use windows_sys::core::w;

const BT_DIRTY: u8 = 1 << 0;
const BT_SETTLED: u8 = 1 << 1;
const BT_TOGGLING: u8 = 1 << 2;
const BT_TRACK_LEAVE: u8 = 1 << 3;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_uses_recent_readings_and_never_inherits_radio_state() {
        let session = Session {
            strip: Some(Menu::sample("Wireless7")),
            ..Session::default()
        };
        let menu = session.wireless_menu(false);
        assert_eq!(menu.devices.len(), 7);
        assert!(!menu.available);
        assert_eq!(menu.offset, 0.0);
        assert!(menu.wireless);
    }

    fn test_popup(dpi: u32, menu: Menu, pose: MenuSurfaceMotionState, flags: u8) -> Result<Popup> {
        Ok(Popup {
            hwnd: std::ptr::null_mut(),
            view: View::new(dpi)?,
            menu,
            surface: None,
            pose,
            handoff: None,
            outgoing: None,
            morph: StatusMenuMorph::default(),
            closing: None,
            last_bounds: None,
            last: 0.0,
            scroll_target: 0.0,
            flags,
            pressed: None,
            grip: None,
        })
    }

    #[test]
    fn device_hover_is_passive_and_keyboard_scroll_reaches_both_ends() -> Result<()> {
        let mut popup = test_popup(
            96,
            Menu::sample("Devices7"),
            panel::initial_motion(true),
            BT_SETTLED,
        )?;
        popup.menu.focus = Some(Action::Device(1));
        assert_eq!(popup.key_with_shift(VK_RETURN, false), None);
        popup.key_with_shift(VK_END, false);
        assert_eq!(
            popup.scroll_target,
            popup.menu.extent() - popup.menu.viewport()
        );
        popup.key_with_shift(VK_HOME, false);
        assert_eq!(popup.scroll_target, 0.0);
        Ok(())
    }

    #[test]
    fn switching_pages_without_a_worker_clears_wireless_rows_and_reports_the_failure() -> Result<()>
    {
        let mut popup = test_popup(
            120,
            Menu::sample("Wireless7"),
            panel::entrance(),
            BT_SETTLED,
        )?;
        popup.menu.scroll(8.0);
        popup.scroll_target = popup.menu.offset;
        popup.change(Action::Open, None, false);
        assert!(!popup.menu.loading);
        assert_eq!(popup.menu.error, Some("battery.wireless.unavailable"));
        assert!(!popup.menu.wireless && !popup.menu.available);
        assert!(popup.menu.devices.is_empty());
        assert_eq!(popup.menu.offset, 0.0);
        assert_eq!(popup.scroll_target, 0.0);
        Ok(())
    }

    #[test]
    fn device_change_refresh_target_skips_in_flight_radio_toggle() -> Result<()> {
        let mut session = Session {
            strip: Some(Menu::sample("Wireless7")),
            ..Session::default()
        };
        assert_eq!(session.refresh_target(), Some(true));
        session.popup = Some(test_popup(
            96,
            Menu::sample("Devices7"),
            panel::entrance(),
            BT_SETTLED | BT_TOGGLING,
        )?);
        assert_eq!(session.refresh_target(), None);
        session.popup.as_mut().unwrap().set_flag(BT_TOGGLING, false);
        assert_eq!(session.refresh_target(), Some(false));
        Ok(())
    }

    #[test]
    fn failed_radio_send_restores_availability_and_shift_tab_focuses_settings() -> Result<()> {
        let mut popup = test_popup(
            96,
            Menu::sample("Devices3"),
            panel::initial_motion(true),
            BT_SETTLED,
        )?;
        assert_eq!(popup.pose.opacity, 1.0);
        popup.toggle_radio(None, false);
        assert!(popup.menu.available);
        assert!(popup.menu.radio);
        assert_eq!(popup.menu.error, Some("bluetooth.menu.changeFailed"));
        assert!(!popup.flag(BT_TOGGLING));
        popup.key_with_shift(VK_TAB, true);
        assert_eq!(popup.menu.focus, Some(Action::Settings));
        popup.key_with_shift(VK_TAB, true);
        assert_eq!(popup.menu.focus, Some(Action::Radio));
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Session {
    popup: Option<Popup>,
    worker: Option<Worker>,
    strip: Option<Menu>,
}

impl Session {
    // MainWindow.WirelessBattery starts reading when the status bar appears.
    // Keep the last readings for the first paint and release the idle worker on collapse.
    pub(super) fn sync(&mut self, hwnd: HWND, visible: bool) -> Result<()> {
        if visible == self.strip.is_some() {
            return Ok(());
        }
        if visible && self.worker.is_none() {
            self.worker = Some(Worker::start(hwnd as isize)?);
        }
        self.strip = visible.then(|| Menu {
            wireless: true,
            ..Menu::default()
        });
        if !visible && self.popup.is_none() {
            self.worker = None;
        } else if let Some(worker) = &mut self.worker {
            worker.select(visible.then_some(true));
        }
        Ok(())
    }

    pub(super) fn trim_idle(&mut self) {
        if self.popup.is_none() && self.strip.is_none() {
            self.worker = None;
        }
    }

    fn wireless_menu(&self, probe: bool) -> Menu {
        if probe {
            return Menu::sample("Wireless7");
        }
        Menu {
            wireless: true,
            devices: self
                .strip
                .as_ref()
                .map_or_else(Vec::new, |strip| strip.devices.clone()),
            ..Menu::default()
        }
    }
    pub(super) fn owns(&self, hwnd: HWND) -> bool {
        self.popup.as_ref().is_some_and(|p| p.hwnd == hwnd)
    }
    pub(super) fn moving(&self) -> bool {
        self.popup.as_ref().is_some_and(|p| {
            p.closing.is_some() || !p.flag(BT_SETTLED) || p.morph.moving() || p.scroll_moving()
        })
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
        popup.end_drag();
        panel::OutgoingWindow::take(&mut popup.hwnd)
    }
    fn refresh_target(&self) -> Option<bool> {
        if let Some(popup) = self.popup.as_ref().filter(|p| p.closing.is_none()) {
            (!popup.flag(BT_TOGGLING)).then_some(popup.menu.wireless)
        } else {
            self.strip.is_some().then_some(true)
        }
    }

    pub(super) fn device_changed(&mut self) {
        if let (Some(page), Some(worker)) = (self.refresh_target(), &mut self.worker) {
            worker.select(Some(page));
        }
    }

    pub(super) fn refresh(&mut self) -> bool {
        let Some(worker) = &self.worker else {
            return false;
        };
        let Some(popup) = self.popup.as_mut().filter(|p| p.closing.is_none()) else {
            let mut discarded = Menu::default();
            worker.receive(self.strip.as_mut().unwrap_or(&mut discarded));
            return false;
        };
        let old_count = popup.menu.devices.len();
        let (matched, changed) = worker.receive_status(&mut popup.menu);
        if matched {
            popup.set_flag(BT_TOGGLING, false);
        }
        if !changed {
            return false;
        }
        if let Some(strip) = &mut self.strip {
            strip.devices.clone_from(&popup.menu.devices);
        }
        if old_count != popup.menu.devices.len() {
            popup.end_drag();
            popup.scroll_target = popup.menu.offset;
        }
        if popup.pressed != popup.menu.focus {
            popup.pressed = None;
            popup.view.set_pressed(None, popup.menu.wireless);
        }
        popup.set_flag(BT_DIRTY, true);
        true
    }
}

struct Popup {
    hwnd: HWND,
    view: View,
    menu: Menu,
    surface: Option<Surface<()>>,
    pose: MenuSurfaceMotionState,
    handoff: Option<StatusMenuHandoff>,
    outgoing: Option<panel::OutgoingWindow>,
    morph: StatusMenuMorph,
    closing: Option<panel::CloseFade>,
    last_bounds: Option<RECT>,
    last: f64,
    scroll_target: f64,
    flags: u8,
    pressed: Option<Action>,
    grip: Option<f64>,
}

impl Drop for Popup {
    fn drop(&mut self) {
        if !self.hwnd.is_null() {
            // SAFETY: Both windows belong to the current UI thread.
            unsafe {
                if IsWindow(self.hwnd) != 0 {
                    DestroyWindow(self.hwnd);
                }
            }
        }
    }
}

impl Popup {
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
            closing: None,
            last_bounds: None,
            last,
            scroll_target: 0.0,
            flags: BT_DIRTY | if settled { BT_SETTLED } else { 0 },
            pressed: None,
            grip: None,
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

    fn scroll_moving(&self) -> bool {
        (self.scroll_target - self.menu.offset).abs() > 0.25
    }

    fn step_scroll(&mut self, dt: f64, reduced: bool) -> bool {
        let (next, done) = smooth_wheel_step(self.menu.offset, self.scroll_target, dt, reduced);
        if (next - self.menu.offset).abs() > 1e-6 {
            self.menu.offset = next;
            self.set_flag(BT_DIRTY, true);
        }
        done
    }

    fn capture_handoff(&self, scale: f64) -> Option<StatusMenuHandoff> {
        let bounds = self.closing.is_none().then_some(self.last_bounds?)?;
        Some(panel::capture_handoff(
            self.morph.presented(&self.view.image),
            (bounds, scale),
            self.pose,
            self.morph.velocity(),
        ))
    }

    fn apply_wheel(
        &mut self,
        delta: i32,
        point: Option<(f64, f64)>,
        (now, reduced): (f64, bool),
    ) -> (bool, bool) {
        let in_view = self
            .view
            .scrollbar(&self.menu)
            .zip(point)
            .is_some_and(|(bar, (_, y))| bar.in_viewport(y));
        if delta == 0 || self.grip.is_some() || !in_view {
            return (false, false);
        }
        let step = -f64::from(delta) / 120.0 * self.menu.row();
        let max = (self.menu.extent() - self.menu.viewport()).max(0.0);
        self.scroll_target = (self.scroll_target + step).clamp(0.0, max);
        let mut visual = self.view.set_highlight_latch(false) | self.pressed.take().is_some();
        if matches!(self.menu.focus, Some(Action::Device(_))) {
            self.menu.focus = None;
            visual = true;
        }
        self.view.set_pressed(None, self.menu.wireless);
        let moving = self.scroll_moving();
        if reduced {
            if moving {
                self.menu.offset = self.scroll_target;
            }
            let dirty = moving || visual;
            self.set_flag(BT_DIRTY, self.flag(BT_DIRTY) || dirty);
            return (dirty, false);
        }
        if moving && self.flag(BT_SETTLED) {
            self.last = now;
            self.set_flag(BT_SETTLED, false);
        }
        self.set_flag(BT_DIRTY, self.flag(BT_DIRTY) || visual);
        (visual, !visual && moving)
    }

    fn key(&mut self, key: u16) -> Option<Action> {
        self.key_with_shift(key, panel::shift_down())
    }

    fn focus_step(&mut self, reverse: bool) {
        let menu = &mut self.menu;
        let first = if menu.wireless {
            Action::Open
        } else if menu.available {
            Action::Radio
        } else {
            Action::Settings
        };
        menu.focus = Some(match menu.focus {
            Some(Action::Settings) => first,
            Some(Action::Open | Action::Radio) => Action::Settings,
            _ if reverse => Action::Settings,
            _ => first,
        });
    }

    fn key_with_shift(&mut self, key: u16, shift: bool) -> Option<Action> {
        match key {
            VK_UP | VK_DOWN | VK_TAB => {
                self.focus_step(key == VK_UP || (key == VK_TAB && shift));
            }
            VK_RETURN | VK_SPACE => {
                let available = self.menu.available;
                return self.menu.focus.filter(|action| match action {
                    Action::Radio => available,
                    Action::Device(_) => false,
                    _ => true,
                });
            }
            VK_HOME | VK_END => {
                self.menu.offset = if key == VK_HOME {
                    0.0
                } else {
                    self.menu.extent() - self.menu.viewport()
                };
                self.scroll_target = self.menu.offset;
            }
            VK_NEXT | VK_PRIOR => {
                let delta = self.menu.viewport();
                self.menu
                    .scroll(if key == VK_NEXT { delta } else { -delta });
                self.scroll_target = self.menu.offset;
            }
            _ => {}
        }
        None
    }
    fn update_cursor(&self, point: (f64, f64), hit: Option<Action>) {
        let over_scroll = self
            .view
            .scrollbar(&self.menu)
            .is_some_and(|b| b.contains(point));
        let kind = if hit.is_some_and(|action| !matches!(action, Action::Device(_))) || over_scroll
        {
            panel::CursorKind::Hand
        } else {
            panel::CursorKind::Arrow
        };
        panel::set_cursor(self.hwnd, kind);
    }

    fn scroll_pointer_input(&mut self, message: u32, point: (f64, f64)) -> bool {
        let bar = self
            .view
            .scrollbar(&self.menu)
            .filter(|_| self.grip.is_some() || point.1 < TOP + self.view.height);
        let Some(offset) = panel::scroll_pointer(
            self.hwnd,
            &mut self.grip,
            (bar, self.menu.offset),
            (message, point),
        ) else {
            return false;
        };
        self.menu.scroll(offset - self.menu.offset);
        self.scroll_target = self.menu.offset;
        self.menu.focus = None;
        let _ = self.view.set_highlight_latch(false);
        self.pressed = None;
        self.view.set_pressed(None, self.menu.wireless);
        self.set_flag(BT_DIRTY, true);
        panel::set_cursor(self.hwnd, panel::CursorKind::Hand);
        true
    }

    fn update_pointer_latch(&mut self, message: u32, point: (f64, f64), hit: Option<Action>) {
        if message == WM_MOUSEMOVE {
            let inside = in_menu_surface(point, (self.menu.width(), self.view.height));
            if self.view.set_highlight_latch(inside && hit.is_none()) {
                self.set_flag(BT_DIRTY, true);
            }
        } else if message == WM_LBUTTONDOWN {
            let _ = self.view.set_highlight_latch(false);
        }
    }

    fn pointer(&mut self, msg: &MSG, scale: f64) -> Option<Action> {
        let [xl, xh, yl, yh, ..] = msg.lParam.to_le_bytes();
        let point = (
            f64::from(i16::from_le_bytes([xl, xh])) / scale / self.pose.scale_x,
            f64::from(i16::from_le_bytes([yl, yh])) / scale / self.pose.scale_y,
        );
        if self.scroll_pointer_input(msg.message, point) {
            return None;
        }
        let hit = self.view.hit(&self.menu, point);
        self.update_cursor(point, hit);
        self.update_pointer_latch(msg.message, point, hit);
        self.menu.focus = hit;
        match msg.message {
            WM_LBUTTONDOWN => {
                self.pressed = hit.filter(|a| !matches!(a, Action::Device(_)));
                self.view.set_pressed(self.pressed, self.menu.wireless);
            }
            WM_LBUTTONUP => {
                self.view.set_pressed(None, self.menu.wireless);
                return self.pressed.take().filter(|a| Some(*a) == hit);
            }
            WM_MOUSEMOVE if self.pressed.is_some() => {
                self.view
                    .set_pressed(self.pressed.filter(|a| Some(*a) == hit), self.menu.wireless);
            }
            _ => {}
        }
        None
    }
    fn end_drag(&mut self) {
        panel::end_drag(self.hwnd, &mut self.grip);
    }

    fn toggle_radio(&mut self, worker: Option<&mut Worker>, probe: bool) {
        let m = &mut self.menu;
        if m.wireless || !m.available {
            return;
        }
        m.radio = !m.radio;
        m.error = None;
        if probe {
            return;
        }
        m.available = false;
        if worker.is_some_and(|w| w.toggle(m.radio)) {
            m.loading = true;
            self.set_flag(BT_TOGGLING, true);
        } else {
            m.radio = !m.radio;
            m.available = true;
            m.error = Some("bluetooth.menu.changeFailed");
            report(format_args!("Bluetooth radio worker stopped"));
        }
    }

    fn change(&mut self, action: Action, worker: Option<&mut Worker>, probe: bool) {
        if action == Action::Open {
            self.end_drag();
            self.set_flag(BT_TOGGLING, false);
            self.scroll_target = 0.0;
        }
        match action {
            Action::Open if self.menu.wireless => {
                self.menu = Menu {
                    loading: true,
                    ..Menu::default()
                };
                if probe {
                    self.menu = Menu::sample("Devices7");
                } else if !worker.is_some_and(|worker| worker.select(Some(false))) {
                    self.menu.loading = false;
                    self.menu.error = Some("battery.wireless.unavailable");
                }
            }
            Action::Radio => self.toggle_radio(worker, probe),
            _ => {}
        }
    }
}

fn bluetooth_pos(
    frame: &Frame,
    offset: f64,
    (anchor, pose): (f64, MenuSurfaceMotionState),
    scale: f64,
) -> POINT {
    let area = HIT_AREA.get();
    let usage = f64::from(frame.page == NotchView::AiUsage);
    POINT {
        x: area.right
            - round(
                (offset + usage - frame.controls.dx[0] + (anchor + LEFT) * pose.scale_x - pose.x)
                    * scale,
            ),
        y: area.top + round((41.0 + frame.status_y + usage + pose.y - TOP * pose.scale_y) * scale),
    }
}

impl Preview {
    pub(super) fn close_bluetooth(&mut self) {
        if let Some(mut popup) = self.bluetooth.popup.take() {
            popup.end_drag();
            if self.bluetooth.strip.is_none() {
                self.bluetooth.worker = None;
            } else if popup.closing.is_none()
                && !popup.menu.wireless
                && let Some(worker) = &mut self.bluetooth.worker
            {
                worker.select(Some(true));
            }
            self.clicks.popup = None;
        }
    }

    pub(super) fn dismiss_bluetooth(&mut self, now: f64) {
        if self.bluetooth.open() {
            self.status_menu_closed(now);
        }
        if self.probe
            || self.reduced_motion
            || self
                .bluetooth
                .popup
                .as_ref()
                .is_none_or(|p| p.last_bounds.is_none())
        {
            self.close_bluetooth();
            return;
        }
        if let Some(popup) = &mut self.bluetooth.popup
            && popup.closing.is_none()
        {
            popup.end_drag();
            popup.closing = Some(panel::CloseFade::start(popup.pose, now));
            if !popup.menu.wireless
                && self.bluetooth.strip.is_some()
                && let Some(worker) = &mut self.bluetooth.worker
            {
                worker.select(Some(true));
            }
        }
        self.clicks.popup = None;
    }

    pub(super) fn toggle_bluetooth(&mut self, now: f64) -> Result<()> {
        if !self.view.settings.show_bluetooth_indicator {
            return Ok(());
        }
        if self.bluetooth.open() {
            self.dismiss_bluetooth(now);
            return Ok(());
        }
        let (handoff, outgoing) = self.begin_status_switch(0);
        if !self.probe && self.bluetooth.worker.is_none() {
            let mut worker = Worker::start(self.hwnd as isize)?;
            worker.select(Some(true));
            self.bluetooth.worker = Some(worker);
        }
        let view = View::new(self.surface.renderer.dpi)?;
        let menu = self.bluetooth.wireless_menu(self.probe);
        let hwnd = panel::create(
            self.hwnd,
            self.monitor_center,
            w!("VNotchNativeBluetooth"),
            w!("V-Notch Bluetooth"),
        )?;
        super::apply_visibility(hwnd, self.view.settings.invisible_mode);
        let (pose, pending) = panel::opening_handoff(handoff, self.reduced_motion);
        self.bluetooth.popup = Some(Popup::new(
            hwnd,
            view,
            menu,
            (pose, pending, outgoing, now, self.reduced_motion),
        ));
        Ok(())
    }

    fn paint_bluetooth_closing(&mut self, now: f64) -> Result<bool> {
        let Some(popup) = &mut self.bluetooth.popup else {
            return Ok(false);
        };
        let Some(fade) = popup.closing else {
            return Ok(false);
        };
        if fade.step(&mut popup.pose, now) {
            self.close_bluetooth();
            return Ok(true);
        }
        if let Some(bounds) = popup.last_bounds {
            panel::paint_closing(
                popup.hwnd,
                &mut popup.surface,
                popup.morph.presented(&popup.view.image),
                (bounds, popup.pose, self.surface.scale),
            )?;
        } else {
            self.close_bluetooth();
        }
        Ok(true)
    }

    pub(super) fn paint_bluetooth(&mut self, frame: &Frame, now: f64) -> Result<()> {
        if self.paint_bluetooth_closing(now)? || self.bluetooth.popup.is_none() {
            return Ok(());
        }
        let offsets = crate::settings_editor::control_offsets(&self.view.settings);
        let Some(offset) = frame.battery.offset(&offsets, 0) else {
            self.close_bluetooth();
            return Ok(());
        };
        if self.view.target() == NotchView::Compact
            || self.view.running()
            || self.visibility.hidden()
            || self.view.controls.dragging()
        {
            if self.visibility.hidden() || self.view.controls.dragging() {
                self.close_bluetooth();
            } else {
                self.dismiss_bluetooth(now);
            }
            return Ok(());
        }
        self.present_bluetooth(frame, offset, now)
    }

    fn step_bluetooth_view(&mut self, now: f64) -> Result<Option<(f64, f64, bool)>> {
        let reduced = self.reduced_motion;
        let Some(popup) = &mut self.bluetooth.popup else {
            return Ok(None);
        };
        let active = !popup.flag(BT_SETTLED) || popup.morph.moving();
        let dt = if active {
            (now - popup.last) / 1000.0
        } else {
            0.0
        };
        popup.last = now;
        let scroll_done = popup.step_scroll(dt, reduced);
        let dirty = popup.flag(BT_DIRTY) || popup.view.moving();
        popup.set_flag(BT_DIRTY, dirty);
        popup.view.advance(dt, reduced);
        popup.view.set_morphing(popup.morph.moving());
        if popup.flag(BT_DIRTY) {
            let accent = &self.view.settings.accent_color;
            popup
                .view
                .draw(&popup.menu, &self.surface.renderer.locale, accent)?;
        }
        let anchor = if popup.menu.wireless { 71.0 } else { 123.0 };
        Ok(Some((dt, anchor, scroll_done)))
    }

    fn present_bluetooth(&mut self, frame: &Frame, offset: f64, now: f64) -> Result<()> {
        let reduced = self.reduced_motion;
        let work = panel::work_area(self.monitor_center)?;
        let Some((dt, anchor, scroll_done)) = self.step_bluetooth_view(now)? else {
            return Ok(());
        };
        let seeded = self.seed_bluetooth_handoff(frame, (offset, anchor, now), work);
        let Some(popup) = &mut self.bluetooth.popup else {
            return Ok(());
        };
        let changed =
            popup.flag(BT_DIRTY) || !popup.flag(BT_SETTLED) || seeded || popup.morph.moving();
        let step_dt = if seeded { 0.0 } else { dt };
        let settled = step_menu_surface(&mut popup.pose, step_dt / 1.75, reduced)
            && popup.morph.advance(step_dt, reduced)
            && !popup.view.moving()
            && scroll_done;
        popup.set_flag(BT_SETTLED, settled);
        self.show_bluetooth_surface(frame, offset, (anchor, work, changed))
    }

    fn seed_bluetooth_handoff(
        &mut self,
        frame: &Frame,
        (offset, anchor, now): (f64, f64, f64),
        work: RECT,
    ) -> bool {
        let scale = self.surface.scale;
        let reduced = self.reduced_motion;
        let Some(popup) = &mut self.bluetooth.popup else {
            return false;
        };
        let Some(handoff) = popup.handoff.take() else {
            return false;
        };
        let mut target = bluetooth_pos(frame, offset, (anchor, panel::initial_motion(true)), scale);
        let rect = panel::fit_panel(
            &mut target,
            work,
            (scale, scale),
            (popup.menu.width(), popup.view.height),
        );
        let ctx = panel::switch_context(rect, (scale, now), self);
        let Some(popup) = &mut self.bluetooth.popup else {
            return false;
        };
        popup.morph.start(&handoff, ctx);
        popup.pose = if reduced {
            panel::initial_motion(true)
        } else {
            handoff.pose
        };
        popup.last = now;
        popup.set_flag(BT_SETTLED, reduced);
        true
    }

    fn upload_bluetooth_surface(
        popup: &mut Popup,
        (pos, target): (POINT, (f64, f64)),
        (pose, scale): (MenuSurfaceMotionState, f64),
        changed: bool,
    ) -> Result<()> {
        let composed = popup.morph.compose(&popup.view.image, target, scale);
        let source = composed.unwrap_or(&popup.view.image);
        let first = changed && panel::upload(&mut popup.surface, source, pose, scale)?;
        popup.set_flag(BT_DIRTY, false);
        let surface = popup.surface.as_ref().ok_or("Missing Bluetooth surface")?;
        surface.show_at(popup.hwnd, pos, crate::render::byte(255.0 * pose.opacity))?;
        if first {
            panel::show(popup.hwnd);
            popup.outgoing = None;
        }
        Ok(())
    }

    fn show_bluetooth_surface(
        &mut self,
        frame: &Frame,
        offset: f64,
        (anchor, work, changed): (f64, RECT, bool),
    ) -> Result<()> {
        let scale = self.surface.scale;
        let Some(popup) = &mut self.bluetooth.popup else {
            return Ok(());
        };
        let target = (popup.menu.width(), popup.view.height);
        popup.morph.retarget_size(target);
        let mut pose = popup.pose;
        let (dx, dy) = popup.morph.offset();
        pose.x += dx;
        pose.y += dy;
        let size = popup.morph.current_size(target);
        let mut pos = bluetooth_pos(frame, offset, (anchor, pose), scale);
        let bounds = panel::fit_panel(
            &mut pos,
            work,
            (pose.scale_x * scale, pose.scale_y * scale),
            size,
        );
        if !changed
            && self
                .clicks
                .popup
                .is_some_and(|b| b.left == bounds.left && b.top == bounds.top)
        {
            return Ok(());
        }
        popup.last_bounds = Some(bounds);
        self.clicks.popup = Some(bounds);
        Self::upload_bluetooth_surface(popup, (pos, target), (pose, scale), changed)
    }

    fn bluetooth_settings(&mut self, now: f64) {
        self.dismiss_bluetooth(now);
        if self.probe {
            return;
        }
        // SAFETY: The system handles the static null-terminated settings URI.
        let code = unsafe {
            windows_sys::Win32::UI::Shell::ShellExecuteW(
                self.hwnd,
                w!("open"),
                w!("ms-settings:bluetooth"),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if code as isize <= 32 {
            report(format_args!(
                "Bluetooth settings launch failed: {}",
                code as isize
            ));
        }
    }

    fn bluetooth_wheel(&mut self, msg: &MSG, now: f64) -> bool {
        let reduced = self.reduced_motion || self.probe;
        let scale = self.surface.scale;
        let (redraw, schedule) = {
            let Some(popup) = &mut self.bluetooth.popup else {
                return false;
            };
            let delta = super::coalesce_wheel_delta(popup.hwnd, msg);
            let point = panel::wheel_point(popup.last_bounds, msg.pt, scale, popup.pose);
            popup.apply_wheel(delta, point, (now, reduced))
        };
        if schedule {
            self.schedule(now);
        }
        redraw
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Route the same menu actions from mouse and keyboard on the UI thread"
    )]
    pub(super) fn bluetooth_event(&mut self, msg: &MSG, now: f64) -> Result<bool> {
        let Some(popup) = &mut self.bluetooth.popup else {
            return Ok(false);
        };
        if popup.closing.is_some() {
            if !panel::is_status_input(msg.message) {
                self.dispatch(msg);
            }
            return Ok(false);
        }
        if panel::repeat_activation(msg) {
            return Ok(false);
        }
        let key = u16::try_from(msg.wParam).ok();
        if msg.message == WM_KEYDOWN && key == Some(VK_ESCAPE) {
            self.escape_status_menu(0, now);
            return Ok(true);
        }
        if msg.message == WM_CLOSE {
            self.dismiss_bluetooth(now);
            return Ok(true);
        }
        let previous = popup.menu.focus;
        let action = match msg.message {
            super::RELEASE => {
                // SAFETY: A stale release must not end a new drag on this popup.
                if unsafe { GetCapture() } != popup.hwnd {
                    popup.grip = None;
                }
                return Ok(false);
            }
            WM_KEYDOWN => {
                let _ = popup.view.set_highlight_latch(false);
                popup.view.set_keyboard(true);
                popup.key(key.unwrap_or_default())
            }
            WM_MOUSEWHEEL => return Ok(self.bluetooth_wheel(msg, now)),
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE => {
                popup.view.set_keyboard(false);
                if msg.message == WM_MOUSEMOVE && !popup.flag(BT_TRACK_LEAVE) {
                    Self::track_window_leave(popup.hwnd)?;
                    popup.set_flag(BT_TRACK_LEAVE, true);
                }
                popup.pointer(msg, self.surface.scale)
            }
            super::WM_MOUSELEAVE => {
                popup.set_flag(BT_TRACK_LEAVE, false);
                panel::set_cursor(popup.hwnd, panel::CursorKind::Arrow);
                popup.view.set_keyboard(false);
                let _ = popup.view.set_highlight_latch(false);
                popup.menu.focus = None;
                popup.pressed = None;
                popup.view.set_pressed(None, popup.menu.wireless);
                None
            }
            _ => {
                self.dispatch(msg);
                return Ok(false);
            }
        };
        if action == Some(Action::Settings) {
            if !self.probe {
                crate::sounds::play(&self.view.settings, InteractionCue::Menu);
            }
            self.bluetooth_settings(now);
            return Ok(true);
        }
        if let Some(action) = action {
            if action == Action::Open && popup.menu.wireless && !self.reduced_motion && !self.probe
            {
                popup.handoff = popup.capture_handoff(self.surface.scale);
            }
            popup.change(action, self.bluetooth.worker.as_mut(), self.probe);
            if !self.probe {
                let cue = match action {
                    Action::Radio if popup.menu.radio => InteractionCue::ToggleOn,
                    Action::Radio => InteractionCue::ToggleOff,
                    _ => InteractionCue::Menu,
                };
                crate::sounds::play(&self.view.settings, cue);
            }
        }
        let dirty =
            popup.flag(BT_DIRTY) || msg.message != WM_MOUSEMOVE || previous != popup.menu.focus;
        popup.set_flag(BT_DIRTY, dirty);
        Ok(dirty)
    }
}
