use super::super::{Result, Surface};
use super::DialogPaint;
use super::{Dialog, Editor, bounds, monitor_work, placement};
use crate::settings_view::SettingsView;
use windows_sys::Win32::Foundation::{HWND, POINT};

impl Surface<SettingsView> {
    fn show_current(&self, hwnd: HWND) -> Result<()> {
        let rect = bounds(hwnd)?;
        self.show_at(
            hwnd,
            POINT {
                x: rect.left,
                y: rect.top,
            },
            255,
        )
    }

    pub(super) fn position(&self, hwnd: HWND, initial: bool) -> Result<POINT> {
        let rect = bounds(hwnd)?;
        let current = (!initial).then_some(POINT {
            x: rect.left,
            y: rect.top,
        });
        Ok(placement(monitor_work(rect)?, self.size, current))
    }

    fn upload_settings(&mut self) -> Result<()> {
        self.mirror_x = self.renderer.rtl;
        self.upload(|r| {
            (
                r.presented(),
                crate::clock::Clip {
                    left: 0,
                    top: 0,
                    right: r.image.width(),
                    bottom: r.image.height(),
                },
            )
        })
    }

    pub(super) fn present_full(&mut self, hwnd: HWND, initial: bool) -> Result<()> {
        self.upload_settings()?;
        let position = self.position(hwnd, initial)?;
        self.show_at(hwnd, position, 255)
    }

    pub(super) fn present_close(&mut self, hwnd: HWND, origin: POINT) -> Result<()> {
        self.upload_settings()?;
        let (ox, oy) = self.renderer.exit_window_offset();
        let position = POINT {
            x: origin.x + vnotch_core::platform::round_to_i32_ties_even(ox * self.scale),
            y: origin.y + vnotch_core::platform::round_to_i32_ties_even(oy * self.scale),
        };
        self.show_at(hwnd, position, 255)
    }

    pub(super) fn present_shadow(&mut self, hwnd: HWND) -> Result<()> {
        let w = self.renderer.image.width();
        let h = self.renderer.image.height();
        let margin = vnotch_core::platform::round_to_i32_ties_even((43.0 * self.scale).ceil())
            .unsigned_abs();
        for [left, top, right, bottom] in [
            [0, 0, w, margin],
            [0, h - margin, w, h],
            [0, margin, margin, h - margin],
            [w - margin, margin, w, h - margin],
        ] {
            self.upload(|r| {
                (
                    &r.image,
                    crate::clock::Clip {
                        left,
                        top,
                        right,
                        bottom,
                    },
                )
            })?;
        }
        self.show_current(hwnd)
    }

    pub(super) fn present_dropdown(
        &mut self,
        hwnd: HWND,
        editor: &Editor,
        elapsed: f64,
    ) -> Result<()> {
        if let Some(clip) = self.renderer.update_dropdown(editor, elapsed, false)? {
            if self.renderer.entering() {
                self.renderer.compose_entrance();
                return self.present_full(hwnd, false);
            }
            self.upload(|r| (&r.image, clip))?;
            self.show_current(hwnd)?;
        }
        Ok(())
    }

    pub(super) fn present_navigation(&mut self, hwnd: HWND, editor: &Editor) -> Result<()> {
        self.renderer.draw_navigation(editor)?;
        self.upload_navigation(hwnd)
    }

    pub(super) fn upload_navigation(&mut self, hwnd: HWND) -> Result<()> {
        self.upload(|r| (&r.image, r.nav_clip()))?;
        self.show_current(hwnd)
    }

    fn content_clip(&self) -> crate::clock::Clip {
        let scale = self.scale;
        let (w, h) = self.renderer.image.dimensions();
        let floor = |v: f64| {
            vnotch_core::platform::round_to_i32_ties_even((v * scale).floor())
                .max(0)
                .unsigned_abs()
        };
        let ceil = |v: f64| {
            vnotch_core::platform::round_to_i32_ties_even((v * scale).ceil())
                .max(0)
                .unsigned_abs()
        };
        crate::clock::Clip {
            left: floor(208.0).min(w),
            top: floor(98.0).min(h),
            right: ceil(862.0).min(w),
            bottom: ceil(626.0).min(h),
        }
    }

    pub(super) fn present_content(&mut self, hwnd: HWND) -> Result<()> {
        self.mirror_x = self.renderer.rtl;
        let clip = self.content_clip();
        self.upload(|r| (r.presented(), clip))?;
        self.show_current(hwnd)
    }
}

impl Dialog {
    pub(in super::super) fn preview_placement(
        &mut self,
        position: Option<&crate::devices::Placement>,
    ) -> Result<bool> {
        if self.ui.motion.closing || self.editor.saving() || self.work.jobs.transfer.is_some() {
            return Ok(false);
        }
        self.editor.preview_placement(position);
        self.paint(false)?;
        Ok(true)
    }

    pub(in super::super) fn paint(&mut self, initial: bool) -> Result<()> {
        self.painter().paint(initial)
    }
}

impl DialogPaint<'_> {
    pub(super) fn present_notice(&mut self, elapsed: f64) -> Result<()> {
        let renderer = &mut self.input.ui.surface.renderer;
        let hiding = renderer.notice.leaving();
        renderer.advance_notice(elapsed);
        if (hiding && !renderer.notice.moving()) || self.input.editor.input.dropdown.is_some() {
            return self.paint(false);
        }
        self.input
            .ui
            .surface
            .upload(|r| (&r.image, r.notice_clip()))?;
        self.input.ui.surface.show_current(self.input.hwnd)
    }

    pub(super) fn prepare_paint(&mut self) -> Result<()> {
        if self.input.ui.surface.renderer.reduced_motion {
            self.input.editor.rows = None;
            self.input.editor.eye_elapsed = 0.300;
        }
        if self.input.editor.data.enable_local_only_mode {
            self.work.jobs.stop_announcements(self.input.hwnd);
            self.input.editor.notices.announcements.clear();
        }
        self.input.sync_timers();
        self.schedule_history();
        if self.input.editor.searching() && !self.work.devices.search_loaded {
            self.work.devices.search_loaded = true;
            if self.input.editor.devices.displays.is_empty() {
                self.work.devices.discover(self.input.hwnd)?;
            }
            self.work
                .models
                .detect_hardware(self.input.hwnd, self.input.editor)?;
        }
        self.model_panel().watch_model();
        self.work
            .usage_state
            .watch_usage(self.input.hwnd, self.input.probe, self.input.editor)
    }

    pub(super) fn paint(&mut self, initial: bool) -> Result<()> {
        if self.input.ui.motion.closing {
            return Ok(());
        }
        self.prepare_paint()?;
        let surface = &mut self.input.ui.surface;
        let lyrics_focus = surface.renderer.lyrics_focused(self.input.editor);
        surface.renderer.draw(self.input.editor)?;
        if lyrics_focus {
            self.input.editor.input.keyboard_focus =
                surface.renderer.lyrics_row(self.input.editor.provider);
        } else if let Some((list, slot)) = self.input.ui.keyboard.priority_focus {
            self.input.editor.input.keyboard_focus = surface.renderer.priority_row(list, slot);
        }
        if self.input.editor.scroll > surface.renderer.max_scroll {
            self.input.editor.scroll = surface.renderer.max_scroll;
            surface.renderer.draw(self.input.editor)?;
        }
        if let Err(error) = surface.renderer.prepare_search(self.input.editor) {
            crate::media::report(format_args!("Settings search worker: {error}"));
        }
        self.input.ui.surface.present_full(self.input.hwnd, initial)
    }
}
