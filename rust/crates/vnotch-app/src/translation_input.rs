use super::InputAction;
use super::PopupDispatch;
use super::pointer::PointerRepaint;
use super::{CAPTURE_LOST, DISMISS, DISPLAY_CHANGED, Effect, FOCUS_LOST, Translation};
use crate::Result;
use crate::translation_models::view::{Hit, Panel};
use std::time::Instant;
use vnotch_core::settings::NotchSettings;
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_RETURN, VK_SPACE, VK_UP};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MSG, WM_CAPTURECHANGED, WM_CLOSE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_KEYDOWN, WM_KILLFOCUS,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
};

#[derive(Default)]
pub(super) struct PopupTrack {
    pub(super) drag: Option<(POINT, POINT)>,
    pub(super) scroll_grab: Option<f64>,
    pub(super) caret_column: Option<f64>,
    pub(super) menu_prefix: String,
    pub(super) menu_prefix_at: Option<Instant>,
    pub(super) wheel_remainder: i32,
    pub(super) tracking_leave: u8,
}

impl Panel {
    pub(super) fn sync_menu_scroll(&mut self, index: usize, total: usize, count: usize) {
        let max_first = total.saturating_sub(count);
        if index < self.menu_scroll {
            self.menu_scroll = index;
        } else if index >= self.menu_scroll + count {
            self.menu_scroll = index + 1 - count;
        }
        self.menu_scroll = self.menu_scroll.min(max_first);
    }

    pub(super) fn stop_result_reveal(&mut self) {
        self.reveals.clear();
        self.reveal_time = 1.0;
    }

    pub(super) fn scroll_result(&mut self, offset: f64) {
        if (self.scroll - offset).abs() > f64::EPSILON {
            self.scroll = offset;
            self.stop_result_reveal();
        }
    }

    pub(super) fn activation_target(&self, key: u16, (ctrl, shift): (bool, bool)) -> Option<Hit> {
        match key {
            VK_RETURN if !ctrl && !shift => Some(match self.focus {
                Some(Hit::Output) | None if self.is_compact() => Hit::Open,
                Some(Hit::Output) | None => Hit::Summary,
                Some(hit) => hit,
            }),
            VK_SPACE if !ctrl && !shift => self.focus.filter(|&hit| hit != Hit::Output),
            VK_DOWN | VK_UP => self
                .focus
                .filter(|hit| matches!(hit, Hit::Source | Hit::Target)),
            _ => None,
        }
    }

    pub(super) fn scroll_menu_rows(
        &mut self,
        (side, index): (Hit, usize),
        rows: i32,
        (total, count): (usize, usize),
    ) -> bool {
        let max_first = total.saturating_sub(count);
        let prev_scroll = self.menu_scroll;
        let next_scroll = prev_scroll
            .saturating_add_signed((-rows) as isize)
            .min(max_first);
        self.menu_scroll = next_scroll;
        let next_index = index.clamp(next_scroll, (next_scroll + count).saturating_sub(1));
        self.menu = Some((side, next_index));
        self.last_menu = self.menu;
        next_scroll != prev_scroll || next_index != index
    }

    pub(super) fn can_summarize(&self) -> bool {
        !self.activity.busy && self.answer.as_ref().is_none_or(|a| a.conversion.is_none())
    }

    pub(super) fn swapped_language_pair(&self, data: &NotchSettings) -> Option<(String, String)> {
        let source = data.translation_source_language.as_str();
        let target = &data.translation_target_language;
        let next_target = if source == "auto" {
            self.answer
                .as_ref()
                .map(|answer| answer.source.as_str())
                .filter(|&code| code != "auto" && code != target.as_str())
                .map(str::to_owned)
        } else if source != target.as_str() {
            Some(source.to_owned())
        } else {
            None
        };
        next_target.map(|next| (target.clone(), next))
    }
}

impl PopupTrack {
    pub(super) fn reset(&mut self) {
        self.scroll_grab = None;
        self.caret_column = None;
        self.clear_prefix();
        self.wheel_remainder = 0;
        self.tracking_leave = 0;
    }
}

impl super::PopupSession<'_> {
    pub(super) fn apply_input(&mut self, action: InputAction) -> Result<Effect> {
        let result = match action {
            InputAction::Handled => Effect::Handled,
            InputAction::Activate(hit) => self.activate(hit)?,
            InputAction::Dismiss => {
                self.dismiss()?;
                Effect::Handled
            }
        };
        Ok(result)
    }
}
impl Translation {
    pub(super) fn input_event(&mut self, msg: &MSG) -> Result<Option<Effect>> {
        let Some((action, repaint)) = self.input().dispatch_input(msg)? else {
            return Ok(None);
        };
        let result = self.session().apply_input(action)?;
        match repaint {
            PointerRepaint::None => {}
            PointerRepaint::MovedOnly => self.renderer().paint(false)?,
            PointerRepaint::Dirty => self.renderer().paint(true)?,
        }
        Ok(Some(result))
    }
}

impl PopupDispatch<'_> {
    pub(super) fn dispatch_input(
        &mut self,
        msg: &MSG,
    ) -> Result<Option<(InputAction, PointerRepaint)>> {
        let out = match msg.message {
            WM_KEYDOWN => (self.key(u16::try_from(msg.wParam)?)?, PointerRepaint::Dirty),
            WM_MOUSEMOVE | WM_MOUSEWHEEL | WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP => {
                self.pointer(msg)?
            }
            super::super::WM_MOUSELEAVE => self.popup.track.mouse_leave(&mut self.output.panel),
            WM_KILLFOCUS | FOCUS_LOST => {
                self.output.panel.focus = None;
                self.popup
                    .timers
                    .stop_caret(self.popup.hwnd, &mut self.output.panel);
                (InputAction::Handled, PointerRepaint::Dirty)
            }
            WM_CLOSE | DISMISS => (InputAction::Dismiss, PointerRepaint::Dirty),
            WM_CAPTURECHANGED | CAPTURE_LOST => {
                self.renderer().controls().lost_capture()?;
                (InputAction::Handled, PointerRepaint::Dirty)
            }
            WM_DPICHANGED | WM_DISPLAYCHANGE | DISPLAY_CHANGED => {
                self.popup.frame.update_monitor(&mut self.popup.view)?;
                (InputAction::Handled, PointerRepaint::Dirty)
            }
            _ => return Ok(None),
        };
        Ok(Some(out))
    }
}
