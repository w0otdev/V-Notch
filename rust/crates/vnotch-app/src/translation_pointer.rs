use super::InputAction;
use super::PopupDispatch;
use super::PopupInput;
use super::input::PopupTrack;
use super::win32::{apply_cursor, cursor_for_hit};
use crate::Result;
use crate::translation_models::view::{Hit, Panel, View};
use vnotch_core::platform;
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_rust::sys::m04::win32_misc as win;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetCapture, SetCapture, VK_SHIFT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MSG, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PointerRepaint {
    None,
    MovedOnly,
    Dirty,
}

fn accumulate_menu_wheel(remainder: &mut i32, delta: i32) -> i32 {
    let total = remainder.saturating_add(delta);
    let rows = total / 120;
    *remainder = total % 120;
    rows
}

impl PopupTrack {
    fn drag_scroll(&self, panel: &mut Panel, view: Option<&View>, y: f64) {
        let (Some(grab), Some(hit)) = (self.scroll_grab, panel.pressed) else {
            return;
        };
        let Some((track, thumb, limit)) = view.and_then(|v| v.layout.scrollbar(hit)) else {
            return;
        };
        let travel = track[3] - thumb[3];
        if travel <= f64::EPSILON || limit <= 0.0 {
            return;
        }
        let offset = ((y - grab - track[1]) / travel).clamp(0.0, 1.0) * limit;
        match hit {
            Hit::MenuScroll => {
                let max_first = usize::try_from(round_to_i32_ties_even(limit.round())).unwrap_or(0);
                let next = usize::try_from(round_to_i32_ties_even(offset.round())).unwrap_or(0);
                panel.menu_scroll = next.min(max_first);
            }
            Hit::OriginalScroll => panel.original_scroll = offset.clamp(0.0, limit),
            Hit::OutputScroll => panel.scroll_result(offset.clamp(0.0, limit)),
            _ => {}
        }
    }

    fn wheel_content(
        &mut self,
        (panel, view): (&mut Panel, Option<&View>),
        raw: i32,
        y: f64,
    ) -> bool {
        self.wheel_remainder = 0;
        let Some(view) = view else {
            return false;
        };
        let delta = -f64::from(raw) / 120.0 * 56.;
        if panel.original
            && view.layout.original_overflow > 0.0
            && y < view.layout.output_y().unwrap_or(188.)
        {
            let prev = panel.original_scroll;
            panel.original_scroll = (prev + delta).clamp(0., view.layout.original_overflow);
            (panel.original_scroll - prev).abs() > f64::EPSILON
        } else {
            let prev = panel.scroll;
            panel.scroll_result((prev + delta).clamp(0., view.layout.overflow));
            (panel.scroll - prev).abs() > f64::EPSILON
        }
    }

    fn track_and_cursor(&mut self, hwnd: HWND, hit: Option<Hit>) -> Result<()> {
        if self.tracking_leave == 0 {
            super::super::WindowInput::track_window_leave(hwnd)?;
            self.tracking_leave = 1;
        }
        apply_cursor(if self.scroll_grab.is_some() {
            1
        } else {
            cursor_for_hit(hit)
        });
        Ok(())
    }

    pub(super) fn mouse_leave(&mut self, panel: &mut Panel) -> (InputAction, PointerRepaint) {
        self.tracking_leave = 0;
        apply_cursor(0);
        let repaint = if panel.hover.take().is_some() {
            PointerRepaint::Dirty
        } else {
            PointerRepaint::None
        };
        (InputAction::Handled, repaint)
    }
}

impl PopupInput<'_> {
    pub(super) fn move_popup(&mut self, msg: &MSG) -> Result<PointerRepaint> {
        if matches!(msg.message, WM_MOUSEMOVE | WM_LBUTTONUP)
            && let Some((origin, start)) = self.track.drag
        {
            let (x, y) =
                platform::compute_translation_drag_position(platform::DragPositionRequest {
                    origin_x: origin.x.into(),
                    origin_y: origin.y.into(),
                    start_x: start.x.into(),
                    start_y: start.y.into(),
                    screen_x: msg.pt.x.into(),
                    screen_y: msg.pt.y.into(),
                })?;
            let moved = self.frame.position.x != x || self.frame.position.y != y;
            self.frame.position = POINT { x, y };
            if msg.message == WM_LBUTTONUP {
                let old_dpi = self.frame.dpi;
                self.frame.update_monitor(&mut *self.view)?;
                if self.frame.dpi != old_dpi {
                    return Ok(PointerRepaint::Dirty);
                }
            }
            return Ok(if moved {
                PointerRepaint::MovedOnly
            } else {
                PointerRepaint::None
            });
        }
        Ok(PointerRepaint::None)
    }

    pub(super) fn start_scroll_drag(&mut self, hit: Hit, y: f64) {
        if let Some((_, thumb, _)) = self.view.as_ref().and_then(|v| v.layout.scrollbar(hit)) {
            let grab = if y >= thumb[1] && y <= thumb[1] + thumb[3] {
                y - thumb[1]
            } else {
                thumb[3] * 0.5
            };
            self.track.scroll_grab = Some(grab);
            self.track.drag_scroll(self.panel, self.view.as_ref(), y);
        }
    }

    pub(super) fn press_output(&mut self, message: u32, (x, y): (f64, f64)) -> Result<()> {
        let caret = self.view.as_ref().and_then(|v| v.layout.caret(x, y));
        let shift = win::get_async_key_state(i32::from(VK_SHIFT)) < 0;
        self.panel.selection = caret.map(|pos| {
            if message == WM_LBUTTONDBLCLK {
                let word = crate::text::word_range(&self.panel.output, pos);
                (word.start, word.end)
            } else if shift {
                (self.panel.selection.map_or(0, |(start, _)| start), pos)
            } else {
                (pos, pos)
            }
        });
        self.panel.stop_result_reveal();
        if self.caret_active() {
            self.timers.reset_caret(self.hwnd, self.panel)?;
        }
        Ok(())
    }

    pub(super) fn press(&mut self, msg: &MSG, hit: Option<Hit>, (x, y): (f64, f64)) -> Result<()> {
        if self.view.is_none() {
            return Ok(());
        }
        if self.panel.menu.is_some() && !matches!(hit, Some(Hit::Choice(_) | Hit::MenuScroll)) {
            self.panel.menu = None;
            self.track.wheel_remainder = 0;
            return Ok(());
        }
        self.panel.pressed = hit;
        self.track.caret_column = None;
        if let Some(bar) = hit.filter(|bar| bar.is_scrollbar()) {
            self.start_scroll_drag(bar, y);
        } else {
            self.panel.focus = hit;
        }
        if hit == Some(Hit::Drag) {
            self.frame.placement = None;
            self.track.drag = Some((self.frame.position, msg.pt));
        }
        if hit == Some(Hit::Output) {
            self.press_output(msg.message, (x, y))?;
        }
        // SAFETY: Capture is balanced by release, loss of capture or destruction.
        unsafe {
            SetCapture(self.hwnd);
        }
        Ok(())
    }

    pub(super) fn pointer_move_changed(
        &mut self,
        (y, caret): (f64, Option<usize>),
        hover_changed: bool,
    ) -> bool {
        if self.track.scroll_grab.is_some() {
            let prev = (
                self.panel.scroll,
                self.panel.original_scroll,
                self.panel.menu_scroll,
            );
            self.track.drag_scroll(self.panel, self.view.as_ref(), y);
            return hover_changed
                || (self.panel.scroll - prev.0).abs() > f64::EPSILON
                || (self.panel.original_scroll - prev.1).abs() > f64::EPSILON
                || self.panel.menu_scroll != prev.2;
        }
        let prev_sel = self.panel.selection;
        if let (Some((_, end)), Some(pos)) = (&mut self.panel.selection, caret) {
            *end = pos;
        }
        hover_changed || self.panel.selection != prev_sel
    }

    pub(super) fn lost_capture(&mut self) -> Result<()> {
        // SAFETY: A delayed notification can belong to the previous drag.
        if unsafe { GetCapture() } == self.hwnd
            || (self.panel.pressed.is_none()
                && self.track.drag.is_none()
                && self.track.scroll_grab.is_none())
        {
            return Ok(());
        }
        self.panel.pressed = None;
        self.track.drag = None;
        self.track.scroll_grab = None;
        apply_cursor(0);
        self.frame.update_monitor(&mut *self.view)?;
        Ok(())
    }
}

impl PopupDispatch<'_> {
    pub(super) fn wheel_menu(&mut self, (side, index): (Hit, usize), raw: i32) -> bool {
        let rows = accumulate_menu_wheel(&mut self.popup.track.wheel_remainder, raw);
        if rows == 0 {
            return false;
        }
        let total = self.renderer().languages().menu_items(side).len();
        let count = self.popup.frame.visible_menu_rows(total);
        self.output
            .panel
            .scroll_menu_rows((side, index), rows, (total, count))
    }

    pub(super) fn wheel(&mut self, msg: &MSG, y: f64) -> bool {
        if self.popup.view.is_none() {
            return false;
        }
        let raw = crate::window::coalesce_wheel_delta(self.popup.hwnd, msg);
        if raw == 0 {
            return false;
        }
        if let Some(menu) = self.output.panel.menu {
            return self.wheel_menu(menu, raw);
        }
        self.popup
            .track
            .wheel_content((&mut self.output.panel, self.popup.view.as_ref()), raw, y)
    }

    pub(super) fn release(&mut self, hit: Option<Hit>, y: f64) -> InputAction {
        if self.popup.track.scroll_grab.is_some() {
            self.popup
                .track
                .drag_scroll(&mut self.output.panel, self.popup.view.as_ref(), y);
        }
        self.popup.release_capture();
        if self.popup.track.drag.take().is_some() | self.popup.track.scroll_grab.take().is_some() {
            apply_cursor(cursor_for_hit(hit));
        }
        if let Some(pressed) = self.output.panel.pressed.take()
            && hit == Some(pressed)
        {
            return InputAction::Activate(pressed);
        }
        InputAction::Handled
    }

    pub(super) fn dispatch_pointer(
        &mut self,
        msg: &MSG,
        (hit, (x, y), caret): (Option<Hit>, (f64, f64), Option<usize>),
        (hover_changed, drag_repaint): (bool, PointerRepaint),
    ) -> Result<(InputAction, PointerRepaint)> {
        match msg.message {
            WM_MOUSEWHEEL => {
                let repaint = if self.wheel(msg, y) || hover_changed {
                    PointerRepaint::Dirty
                } else {
                    PointerRepaint::None
                };
                Ok((InputAction::Handled, repaint))
            }
            WM_MOUSEMOVE => {
                let repaint = if self
                    .renderer()
                    .controls()
                    .pointer_move_changed((y, caret), hover_changed)
                {
                    PointerRepaint::Dirty
                } else {
                    drag_repaint
                };
                Ok((InputAction::Handled, repaint))
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                self.renderer().controls().press(msg, hit, (x, y))?;
                Ok((InputAction::Handled, PointerRepaint::Dirty))
            }
            WM_LBUTTONUP => Ok((self.release(hit, y), PointerRepaint::Dirty)),
            _ => Ok((InputAction::Handled, PointerRepaint::None)),
        }
    }

    pub(super) fn pointer(&mut self, msg: &MSG) -> Result<(InputAction, PointerRepaint)> {
        let drag_repaint = self.renderer().controls().move_popup(msg)?;
        let Some(view) = &self.popup.view else {
            return Ok((InputAction::Handled, PointerRepaint::None));
        };
        let scale = f64::from(self.popup.frame.dpi) / 96.;
        let pose = self.output.motion.pose(self.popup.reduced);
        let (x, y) = pose.local_point((
            f64::from(msg.pt.x - self.popup.frame.position.x) / scale,
            f64::from(msg.pt.y - self.popup.frame.position.y) / scale,
        ));
        let hit = view.layout.hit(x, y);
        let caret = (msg.message == WM_MOUSEMOVE && self.output.panel.pressed == Some(Hit::Output))
            .then(|| view.layout.caret(x, y))
            .flatten();
        if msg.message == WM_MOUSEMOVE {
            self.popup.track.track_and_cursor(self.popup.hwnd, hit)?;
        }
        self.output.panel.interaction.pointer = Some((x, y));
        let prev_hover = self.output.panel.hover;
        self.output.panel.hover = self
            .popup
            .track
            .scroll_grab
            .map_or(hit, |_| self.output.panel.pressed);
        self.dispatch_pointer(
            msg,
            (hit, (x, y), caret),
            (
                self.output.panel.hover != prev_hover || self.output.panel.pressed.is_some(),
                drag_repaint,
            ),
        )
    }
}
