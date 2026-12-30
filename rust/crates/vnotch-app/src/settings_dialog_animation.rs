use super::super::{Result, Surface};
use super::DialogPaint;
use super::DialogSession;
use super::DialogSurface;
use super::Interaction;
use super::keyboard::KeyboardState;
use super::pointer::PointerState;
use super::{DIALOG_TIMERS, Dialog, Editor, bounds, placement};
use crate::settings_view::SettingsView;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::KillTimer;

#[derive(Clone, Copy)]
pub(super) struct MotionState {
    active: bool,
    scrolling: bool,
}

impl Surface<SettingsView> {
    fn notch_rect(&self, origin: POINT, view: &super::super::MainView) -> crate::canvas::Rect {
        let hit = super::super::HIT_AREA.get();
        let scale = self.scale;
        let (width, height, _) = crate::motion::Frame::initial_bounds(view.island, &view.settings);
        let center = f64::midpoint(f64::from(hit.left), f64::from(hit.right));
        [
            (center - f64::from(origin.x)) / scale - SettingsView::WIDTH / 2.0,
            (f64::from(hit.top) - f64::from(origin.y)) / scale,
            width,
            height,
        ]
    }

    pub(super) fn start_entrance(
        &mut self,
        work: RECT,
        view: &super::super::MainView,
    ) -> Result<()> {
        let position = placement(work, self.size, None);
        self.renderer.reduced_motion = super::super::reduce_motion(view);
        let notch = self.notch_rect(position, view);
        self.renderer.open_from(notch)
    }

    fn present_entrance(
        &mut self,
        hwnd: HWND,
        editor: &Editor,
        (elapsed, content_changed): (f64, bool),
    ) -> Result<()> {
        let sidebar_only = !content_changed && self.renderer.sidebar_only();
        self.renderer.advance_entrance(editor, elapsed)?;
        if sidebar_only {
            self.upload_navigation(hwnd)
        } else {
            self.present_full(hwnd, false)
        }
    }
}

impl SettingsView {
    fn advance_prompts(&mut self, elapsed: f64) -> bool {
        let prompt_moving =
            self.restart.moving() || self.discord.moving() || self.announcement.moving();
        if prompt_moving {
            self.restart.advance(elapsed);
            self.discord.advance(elapsed);
            self.announcement.advance(elapsed);
        }
        prompt_moving
    }

    fn content_scroll_only(&self, editor: &Editor) -> bool {
        !self.turning_page()
            && !self.controls_moving()
            && !self.closing_dropdown_moving()
            && editor.input.dropdown.is_none()
            && !self.dropdown_moving()
            && !self.notice.moving()
            && !self.navigation.moving()
            && !self.shadow_moving()
    }
}

impl Editor {
    fn advance_controls(&mut self, elapsed: f64) -> bool {
        let mut scaling = self.eye_elapsed < 0.300;
        if scaling {
            self.eye_elapsed = (self.eye_elapsed + elapsed).min(0.300);
        }
        if self.rows_moving() {
            self.advance_rows(elapsed);
            scaling = true;
        }
        for icon in &mut self.update_icons {
            if icon.moving() {
                icon.advance(elapsed);
                scaling = true;
            }
        }
        scaling
    }
}

#[derive(Default)]
pub(super) struct DialogMotion {
    pub(super) nav_frame_ms: f64,
    pub(super) closing: bool,
    close_origin: POINT,
}

impl DialogMotion {
    fn close_finished(&self, surface: &Surface<SettingsView>) -> bool {
        self.closing && surface.renderer.close_finished()
    }

    fn start_close(
        &mut self,
        (hwnd, surface): (HWND, &mut Surface<SettingsView>),
        (editor, view): (&Editor, &super::super::MainView),
        (now, had_dropdown): (f64, bool),
    ) -> Result<()> {
        let nav_moving = surface.renderer.navigation.moving();
        surface.renderer.navigation.advance(0.0, true);
        if had_dropdown {
            surface.renderer.draw(editor)?;
        } else if nav_moving && !surface.renderer.entering() {
            surface.renderer.draw_navigation(editor)?;
        }
        let rect = bounds(hwnd)?;
        self.close_origin = POINT {
            x: rect.left,
            y: rect.top,
        };
        let notch = surface.notch_rect(self.close_origin, view);
        let (_, _, notch_radius) =
            crate::motion::Frame::initial_bounds(view.island, &view.settings);
        self.nav_frame_ms = now;
        surface.renderer.close_to(notch, notch_radius);
        surface.present_close(hwnd, self.close_origin)
    }

    fn animate_close(
        &mut self,
        hwnd: HWND,
        surface: &mut Surface<SettingsView>,
        now: f64,
    ) -> Result<()> {
        if !self.close_finished(surface) && now > self.nav_frame_ms {
            let elapsed = (now - self.nav_frame_ms) / 1000.0;
            self.nav_frame_ms = now;
            surface.renderer.advance_close(elapsed);
            surface.present_close(hwnd, self.close_origin)?;
        }
        Ok(())
    }
}

impl Dialog {
    pub(in super::super) fn close_finished(&self) -> bool {
        self.ui.motion.close_finished(&self.ui.surface)
    }

    pub(in super::super) fn navigating(&self) -> bool {
        self.ui.navigating(&self.editor)
    }

    pub(in super::super) fn begin_close(
        &mut self,
        view: &super::super::MainView,
        now: f64,
    ) -> Result<()> {
        self.session().begin_close(view, now)
    }

    pub(in super::super) fn animate_navigation(&mut self, now: f64) -> Result<()> {
        self.painter().animate_navigation(now)
    }
}

impl Interaction<'_> {
    pub(super) fn navigating(&self) -> bool {
        self.ui.navigating(self.editor)
    }

    pub(super) fn motion_state(&self) -> MotionState {
        MotionState {
            active: self.navigating(),
            scrolling: self.editor.scrolling() || self.ui.surface.renderer.history_scrolling(),
        }
    }

    pub(super) fn prime_nav_clock(&mut self, before: MotionState, now: f64) {
        let scrolling = self.editor.scrolling() || self.ui.surface.renderer.history_scrolling();
        let started_scroll = !before.scrolling && scrolling;
        if !before.active || (started_scroll && now - self.ui.motion.nav_frame_ms > 50.0) {
            self.ui.motion.nav_frame_ms = now;
        }
    }
}

impl DialogPaint<'_> {
    pub(super) fn present_animations(&mut self, elapsed: f64) -> Result<()> {
        if self.input.ui.surface.renderer.notice.moving() {
            self.present_notice(elapsed)?;
        }
        if self.input.ui.surface.renderer.shadow_moving()
            && self
                .input
                .ui
                .surface
                .renderer
                .advance_shadow(elapsed, self.input.editor.data.enable_shadow)
        {
            self.input.ui.surface.present_shadow(self.input.hwnd)?;
        }
        if self.input.ui.surface.renderer.navigation.moving() {
            let reduced = self.input.ui.surface.renderer.reduced_motion;
            self.input
                .ui
                .surface
                .renderer
                .navigation
                .advance(elapsed, reduced);
            self.input
                .ui
                .surface
                .present_navigation(self.input.hwnd, self.input.editor)?;
        }
        if self.input.ui.surface.renderer.dropdown_moving() {
            self.input
                .ui
                .surface
                .present_dropdown(self.input.hwnd, self.input.editor, elapsed)?;
        }
        Ok(())
    }

    pub(super) fn animate_active(&mut self, elapsed: f64) -> Result<()> {
        let scrolled = self
            .input
            .editor
            .advance_scroll(elapsed, self.input.ui.surface.renderer.max_scroll);
        let prompt_moving = self.input.ui.surface.renderer.advance_prompts(elapsed);
        let scaling = self.input.editor.advance_controls(elapsed);
        if self.input.ui.surface.renderer.entering() {
            let content_changed = scrolled || prompt_moving || scaling;
            if content_changed {
                self.input.ui.surface.renderer.draw(self.input.editor)?;
            }
            return self.input.ui.surface.present_entrance(
                self.input.hwnd,
                self.input.editor,
                (elapsed, content_changed),
            );
        }
        if scrolled
            || self.input.ui.surface.renderer.turning_page()
            || prompt_moving
            || scaling
            || self.input.ui.surface.renderer.controls_moving()
            || self.input.ui.surface.renderer.closing_dropdown_moving()
        {
return self.present_active_page(elapsed,(scrolled,prompt_moving,scaling));
        }
        self.present_animations(elapsed)
    }

    fn present_active_page(&mut self,elapsed:f64,(scrolled,prompt_moving,scaling):(bool,bool,bool))->Result<()> {
                let scroll_only = scrolled
                    && !prompt_moving
                    && !scaling
                    && self
                        .input
                        .ui
                        .surface
                        .renderer
                        .content_scroll_only(self.input.editor);
                self.input
                    .ui
                    .surface
                    .renderer
                    .advance_page(self.input.editor, elapsed)?;
                if let Some((list, slot)) = self.input.ui.keyboard.priority_focus {
                    self.input.editor.input.keyboard_focus =
                        self.input.ui.surface.renderer.priority_row(list, slot);
                }
                if scroll_only {
                    return self.input.ui.surface.present_content(self.input.hwnd);
                }
                self.input.ui.surface.present_full(self.input.hwnd, false)
    
    }

    pub(super) fn animate_navigation(&mut self, now: f64) -> Result<()> {
        if self.input.ui.motion.closing {
            return self.input.ui.motion.animate_close(
                self.input.hwnd,
                &mut self.input.ui.surface,
                now,
            );
        }
        if self.input.navigating() && now > self.input.ui.motion.nav_frame_ms {
            let elapsed = (now - self.input.ui.motion.nav_frame_ms) / 1000.0;
            self.input.ui.motion.nav_frame_ms = now;
            self.animate_active(elapsed)?;
        }
        Ok(())
    }
}

impl DialogSession<'_> {
    pub(super) fn stop_for_close(&mut self) {
        self.input
            .ui
            .keyboard
            .cancel_ime_composition(self.input.hwnd);
        // SAFETY: The UI thread checks the capture owner before changing mouse capture.
        unsafe {
            if GetCapture() == self.input.hwnd {
                ReleaseCapture();
            }
            for id in DIALOG_TIMERS {
                KillTimer(self.input.hwnd, id);
            }
        }
        self.input.ui.pointer = PointerState::default();
        self.input.ui.keyboard = KeyboardState::default();
        self.input.editor.input.dropdown = None;
        self.input.editor.input.drag = None;
        self.input.editor.input.scroll_drag = None;
        self.input.editor.stop_scroll();
        self.input.ui.timers.star_active = false;
        self.input.ui.timers.star_tick = None;
        self.input.ui.timers.caret_active = false;
        self.work.usage_state.watching_usage = false;
    }

    pub(super) fn begin_close(&mut self, view: &super::super::MainView, now: f64) -> Result<()> {
        if self.input.ui.motion.closing {
            return Ok(());
        }
        self.input.ui.motion.closing = true;
        let had_dropdown = self.input.editor.input.dropdown.is_some();
        self.stop_for_close();
        self.input.ui.motion.start_close(
            (self.input.hwnd, &mut self.input.ui.surface),
            (self.input.editor, view),
            (now, had_dropdown),
        )
    }
}

impl DialogSurface {
    pub(super) fn navigating(&self, editor: &Editor) -> bool {
        if self.motion.closing {
            return !self.surface.renderer.close_finished();
        }
        editor.rows_moving()
            || editor.eye_elapsed < 0.300
            || editor.scrolling()
            || self.surface.renderer.entering()
            || self.surface.renderer.turning_page()
            || self.surface.renderer.controls_moving()
            || self.surface.renderer.navigation.moving()
            || self.surface.renderer.dropdown_moving()
            || self.surface.renderer.closing_dropdown_moving()
            || self.surface.renderer.shadow_moving()
            || self.surface.renderer.notice.moving()
            || self.surface.renderer.restart.moving()
            || self.surface.renderer.discord.moving()
            || self.surface.renderer.announcement.moving()
            || editor
                .update_icons
                .iter()
                .any(crate::settings_editor::UpdateIcon::moving)
    }
}
