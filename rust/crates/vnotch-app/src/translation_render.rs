use super::PopupInput;
use super::PopupRender;
use super::{ANIM_TIMER, CARET_TIMER, PopupSession};
use crate::Result;
use crate::translation_models::view::{Hit, Panel, Pose};
use std::io;
use std::time::Instant;
use vnotch_core::platform::round_to_i32_ties_even;
use windows_sys::Win32::Foundation::{HWND, SIZE};
use windows_sys::Win32::UI::WindowsAndMessaging::{KillTimer, SW_HIDE, SetTimer, ShowWindow};

const CARET_BLINK_MS: u32 = 530;

#[derive(Default)]
pub(super) struct PopupTimers {
    armed_timer_ms: Option<u32>,
    pub(super) caret_timer: bool,
}

impl PopupTimers {
    pub(super) fn hide(&mut self, hwnd: HWND) {
        // SAFETY: Both animation and caret timers are private to this owned popup HWND.
        unsafe {
            KillTimer(hwnd, ANIM_TIMER);
            KillTimer(hwnd, CARET_TIMER);
            ShowWindow(hwnd, SW_HIDE);
        }
        self.armed_timer_ms = None;
        self.caret_timer = false;
    }

    fn schedule(&mut self, hwnd: HWND, desired: Option<u32>) -> Result<()> {
        if desired != self.armed_timer_ms {
            // SAFETY: The message pump dispatches WM_TIMER only for this window and timer ID.
            unsafe {
                if let Some(ms) = desired {
                    if SetTimer(hwnd, ANIM_TIMER, ms, None) == 0 {
                        return Err(io::Error::last_os_error().into());
                    }
                } else {
                    KillTimer(hwnd, ANIM_TIMER);
                }
            }
            self.armed_timer_ms = desired;
        }
        Ok(())
    }

    pub(super) fn reset_caret(&mut self, hwnd: HWND, panel: &mut Panel) -> Result<()> {
        panel.interaction.caret_visible = true;
        // SAFETY: CARET_TIMER is private to this owned popup HWND.
        if unsafe { SetTimer(hwnd, CARET_TIMER, CARET_BLINK_MS, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.caret_timer = true;
        Ok(())
    }

    pub(super) fn stop_caret(&mut self, hwnd: HWND, panel: &mut Panel) {
        panel.interaction.caret_visible = false;
        if self.caret_timer {
            // SAFETY: CARET_TIMER is private to this owned popup HWND.
            unsafe { KillTimer(hwnd, CARET_TIMER) };
            self.caret_timer = false;
        }
    }
}

impl PopupSession<'_> {
    pub(super) fn tick(&mut self) -> Result<()> {
        if self.output.motion.exit.is_some()
            || !self.output.motion.pose(self.popup.reduced).is_resting()
        {
            return self.renderer().paint(false);
        }
        self.output.motion.expand_morph = None;
        let now = Instant::now();
        let mut changed = false;
        if let Some(rx) = &self.popup.replacing {
            match rx.try_recv() {
                Ok(true) => return self.dismiss(),
                Ok(false) | Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    self.popup.replacing = None;
                    changed = true;
                    self.output
                        .panel
                        .status(&self.output.locale, "translation.replaceUnavailable");
                }
                Err(crossbeam_channel::TryRecvError::Empty) => {}
            }
        }
        changed |= self.output.updates(now);
        changed |= self.output.update_timeout();
        if self.popup.reduced && !changed {
            return Ok(());
        }
        self.output.motion.update_times(
            &mut self.output.panel,
            (
                self.output.request_state.loading_started,
                self.popup.reduced,
            ),
            now,
        );
        self.renderer().paint(true)
    }
}

impl PopupInput<'_> {
    pub(super) fn caret_active(&self) -> bool {
        self.view.is_some()
            && self.motion.exit.is_none()
            && self.panel.focus == Some(Hit::Output)
            && matches!(self.panel.selection, Some((a, b)) if a == b)
    }

    pub(super) fn sync_caret_timer(&mut self) -> Result<()> {
        if self.caret_active() {
            if !self.timers.caret_timer {
                self.timers.reset_caret(self.hwnd, self.panel)?;
            }
        } else {
            self.timers.stop_caret(self.hwnd, self.panel);
        }
        Ok(())
    }
}

impl PopupRender<'_> {
    pub(super) fn clamp_scrolls(&mut self) {
        let Some((overflow, original_overflow)) = self
            .popup
            .view
            .as_ref()
            .map(|v| (v.layout.overflow, v.layout.original_overflow))
        else {
            return;
        };
        self.output.panel.scroll = self.output.panel.scroll.clamp(0.0, overflow);
        self.output.panel.original_scroll = self
            .output
            .panel
            .original_scroll
            .clamp(0.0, original_overflow);
        if let Some((side, idx)) = self.output.panel.menu {
            let total = self.languages().menu_items(side).len();
            let count = self.popup.frame.visible_menu_rows(total);
            self.output.panel.menu_scroll = self
                .output
                .panel
                .menu_scroll
                .min(total.saturating_sub(count));
            self.output.panel.menu = Some((side, idx.min(total.saturating_sub(1))));
        }
    }

    pub(super) fn redraw(&mut self, pose: Pose, (dirty, initial): (bool, bool)) -> Result<()> {
        if self.output.motion.exit.is_some() || (!dirty && !initial) {
            return Ok(());
        }
        self.sync_height_morph(Instant::now(), initial)?;
        let limits = self.popup.frame.layout_limits()?;
        let Some(view) = &mut self.popup.view else {
            return Ok(());
        };
        self.output.panel.scroll_animation =
            (!self.popup.reduced && !initial && pose.opacity >= 1.).then(std::time::Instant::now);
        view.draw(
            &self.output.panel,
            (&self.output.data, &self.output.locale),
            limits,
        )?;
        self.clamp_scrolls();
        Ok(())
    }

    pub(super) fn needs_animation(&self, pose: Pose, fading: bool) -> bool {
        self.output.motion.exit.is_some()
            || !pose.is_resting()
            || !self.popup.reduced
                && ((!self.output.panel.reveals.is_empty() && self.output.panel.reveal_time < 0.31)
                    || self.popup.frame.placement.is_some()
                    || fading
                    || self.output.panel.height_from.is_some()
                    || self.output.panel.expand_time < 0.26
                    || self.output.panel.interaction.running()
                    || self.output.panel.activity.busy)
    }

    pub(super) fn tick_caret(&mut self) -> Result<()> {
        if !self.controls().caret_active() {
            self.popup
                .timers
                .stop_caret(self.popup.hwnd, &mut self.output.panel);
            return Ok(());
        }
        self.output.panel.interaction.caret_visible = !self.output.panel.interaction.caret_visible;
        self.paint(true)
    }

    pub(super) fn schedule(&mut self, pose: Pose, fading: bool) -> Result<()> {
        let animate = self.needs_animation(pose, fading);
        let desired = if animate {
            let fps = super::super::frame_clock::dialog_fps(&self.output.data, None).max(1);
            Some((1000 / fps).max(1))
        } else if self.output.request_state.active.is_some() || self.popup.replacing.is_some() {
            Some(40)
        } else {
            None
        };
        self.popup.timers.schedule(self.popup.hwnd, desired)?;
        self.controls().sync_caret_timer()
    }

    pub(super) fn paint(&mut self, dirty: bool) -> Result<()> {
        self.output
            .motion
            .update_interaction(&mut self.output.panel, self.popup.reduced);
        let pose = self.output.motion.pose(self.popup.reduced);
        let initial = self.popup.frame.surface.is_none();
        if self.output.motion.exit.is_some() && pose.opacity <= 0. {
            self.hide();
            return Ok(());
        }
        self.redraw(pose, (dirty, initial))?;
        self.present_popup(pose, (dirty, initial))
    }

    fn present_popup(&mut self, pose: Pose, (dirty, initial): (bool, bool)) -> Result<()> {
        let Some(view) = &self.popup.view else {
            return Ok(());
        };
        let scale = f64::from(self.popup.frame.dpi) / 96.;
        let width = view.image.width();
        let height = view.image.height();
        let size = SIZE {
            cx: i32::try_from(width)?,
            cy: i32::try_from(height)?,
        };
        let fading = view.layout.fading;
        let target_height = round_to_i32_ties_even((view.layout.target_height * scale).round());
        let reallocated = self
            .popup
            .frame
            .ensure_surface(size, target_height, scale)?;
        self.popup.frame.place(
            (width, height),
            target_height,
            (
                initial,
                self.popup.track.drag.is_none() && self.output.motion.exit.is_none(),
                self.popup.reduced,
            ),
        );
        self.upload_popup(pose, (dirty, initial, reallocated))?;
        self.schedule(pose, fading)
    }

    fn upload_popup(
        &mut self,
        pose: Pose,
        (dirty, initial, reallocated): (bool, bool, bool),
    ) -> Result<()> {
        let needs_upload = dirty
            || initial
            || reallocated
            || !pose.is_resting()
            || self.output.motion.exit.is_some();
        if needs_upload {
            self.popup
                .frame
                .upload(self.popup.hwnd, self.popup.view.as_mut(), pose)?;
        } else {
            self.popup.frame.reposition_window(self.popup.hwnd)?;
        }
        Ok(())
    }
}
