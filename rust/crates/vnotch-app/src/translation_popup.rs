use super::PopupRender;
use super::PopupSession;
use super::PopupWindow;
use super::Translation;
use super::win32::{apply_cursor, inside_surface};
use crate::Result;
use crate::translation_models::backend::Input;
use crate::translation_models::view::{Hit, Mode, Panel};
use std::time::Instant;
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_rust::sys::m04::win32_misc as win;
use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SW_SHOWNOACTIVATE, SetForegroundWindow, ShowWindow,
};

impl Translation {
    pub fn outside_click(&mut self, x: i32, y: i32) -> Result<()> {
        self.session().outside_click(x, y)
    }

    pub(in super::super) fn dismiss(&mut self) -> Result<()> {
        self.session().dismiss()
    }
}

impl PopupSession<'_> {
    pub(super) fn outside_click(&mut self, x: i32, y: i32) -> Result<()> {
        if self.popup.track.drag.is_none()
            && self.popup.track.scroll_grab.is_none()
            && self.popup.frame.surface.is_some()
            && self.popup.frame.frame_size.cx > 0
            && self.popup.frame.frame_size.cy > 0
            && !inside_surface(
                RECT {
                    left: self.popup.frame.position.x,
                    top: self.popup.frame.position.y,
                    right: self.popup.frame.position.x + self.popup.frame.frame_size.cx,
                    bottom: self.popup.frame.position.y + self.popup.frame.frame_size.cy,
                },
                self.popup.frame.dpi,
                round_to_i32_ties_even(
                    (self.output.motion.pose(self.popup.reduced).offset
                        * f64::from(self.popup.frame.dpi)
                        / 96.)
                        .round(),
                ),
                POINT { x, y },
            )
        {
            self.dismiss()?;
        }
        Ok(())
    }

    pub(super) fn present_popup(&mut self, id: i64) {
        // SAFETY: The UI thread owns this window and changes its visibility synchronously.
        unsafe {
            ShowWindow(self.popup.hwnd, SW_SHOWNOACTIVATE);
            if id == 0 {
                SetForegroundWindow(self.popup.hwnd);
                SetFocus(self.popup.hwnd);
                self.output.panel.focus = Some(Hit::Summary);
            }
        }
    }

    pub(super) fn reset_popup_state(&mut self) {
        self.popup.release_capture();
        self.popup
            .timers
            .stop_caret(self.popup.hwnd, &mut self.output.panel);
        self.output.request_state.backend.cancel();
        self.popup.frame.release();
        self.popup.frame.placement = None;
        self.popup.replacing = None;
        self.popup.track.drag = None;
        self.popup.track.reset();
        self.output.motion.last_targets = None;
        self.output.motion.expand_morph = None;
        self.output.request_state.summary = None;
        self.output.request_state.active = None;
        self.output.motion.exit = None;
    }

    pub(super) fn start_show_content(&mut self, mode: Mode) -> Result<()> {
        if mode == Mode::Compact {
            self.output
                .panel
                .status(&self.output.locale, "translation.summaryPrompt");
        } else if self.output.panel.input.text.is_empty() {
            self.output
                .panel
                .status(&self.output.locale, "translation.noSelection");
        } else {
            self.output
                .request(self.popup.hwnd, &mut self.popup.track, false)?;
        }
        Ok(())
    }

    pub(super) fn show(
        &mut self,
        input: Input,
        anchor: [f64; 4],
        (id, editable, manual): (i64, bool, bool),
    ) -> Result<()> {
        self.reset_popup_state();
        self.selection.id = id;
        self.selection.manual = manual;
        self.selection.foreground = isize::try_from(win::get_foreground_window())?;
        self.popup.frame.anchor = anchor;
        let mode = if manual || self.output.data.auto_live_translation {
            Mode::Expanded
        } else {
            Mode::Compact
        };
        self.output.panel = Panel {
            mode,
            input,
            editable,
            number_only: true,
            expand_time: 1.,
            reveal_time: 1.,
            ..Panel::default()
        };
        self.popup.view = Some(self.popup.frame.create_view(anchor)?);
        self.start_show_content(mode)?;
        let now = Instant::now();
        self.output.motion.opened = now;
        self.output.request_state.loading_started = Some(now);
        self.output.motion.interaction = now;
        self.renderer().paint(true)?;
        self.present_popup(id);
        Ok(())
    }

    pub(super) fn clear_dismiss_state(&mut self) {
        self.popup.release_capture();
        self.popup
            .timers
            .stop_caret(self.popup.hwnd, &mut self.output.panel);
        self.output.request_state.backend.cancel();
        self.selection.id = 0;
        self.output.request_state.active = None;
        self.popup.replacing = None;
        self.popup.track.drag = None;
        self.popup.track.scroll_grab = None;
        self.popup.track.clear_prefix();
        self.output.panel.menu = None;
        self.output.panel.last_menu = None;
        self.output.panel.hover = None;
        self.output.panel.focus = None;
        self.output.panel.pressed = None;
        self.output.panel.interaction.clear_overlays();
        apply_cursor(0);
    }

    pub(super) fn dismiss(&mut self) -> Result<()> {
        if self.popup.view.is_none() || self.output.motion.exit.is_some() {
            return Ok(());
        }
        let start = self.output.motion.pose(self.popup.reduced);
        self.output.motion.expand_morph = None;
        self.clear_dismiss_state();
        if !self.popup.reduced {
            let limits = self.popup.frame.layout_limits()?;
            if let Some(view) = &mut self.popup.view {
                self.output.panel.scroll_animation = None;
                view.draw(
                    &self.output.panel,
                    (&self.output.data, &self.output.locale),
                    limits,
                )?;
            }
        }
        self.output.motion.exit = Some((Instant::now(), start));
        self.renderer().paint(false)
    }
}

impl PopupWindow {
    pub(super) fn release_capture(&self) {
        // SAFETY: Never release capture held by another control.
        unsafe {
            if GetCapture() == self.hwnd {
                ReleaseCapture();
            }
        }
    }
}

impl PopupRender<'_> {
    pub(super) fn hide(&mut self) {
        self.popup.release_capture();
        self.popup.timers.hide(self.popup.hwnd);
        self.popup.track.drag = None;
        self.popup.frame.release();
        if let Some(view) = &mut self.popup.view {
            view.clear_private_cache();
        }
        self.popup.view = None;
        self.output.panel = Panel::default();
        self.output.request_state.summary = None;
        self.output.motion.exit = None;
        self.popup.track.reset();
        self.output.motion.last_targets = None;
        self.output.motion.expand_morph = None;
        apply_cursor(0);
        self.output.request_state.backend.release_idle();
        vnotch_rust::sys::memory::trim_working_set_debounced();
    }
}
