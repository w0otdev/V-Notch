use super::super::{Result, Surface};
use super::DialogEvents;
use super::Interaction;
use super::TextInput;
use super::{
    ANNOUNCEMENTS, BATTERIES, CARET, CLEANUP, DEVICES, Dialog, Effect, FEEDBACK, HARDWARE,
    HIDE_PROFILE_STATUS, HIDE_STATUS, HISTORY, MODEL, PRESET_LOAD, SAVING, SEARCH, STAR, TRANSFER,
    USAGE, USAGE_JOB,
};
use crate::settings_editor::{Editor, Section};
use crate::settings_view::SettingsView;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{KillTimer, MSG, SetTimer};

pub(super) struct TimersState {
    pub(super) star_active: bool,
    pub(super) star_tick: Option<std::time::Instant>,
    pub(super) caret_active: bool,
    pub(super) window_focused: bool,
}

impl TimersState {
    fn sync_star_timer(&mut self, hwnd: HWND, editor: &Editor, renderer: &mut SettingsView) {
        let active = editor.section == Section::Donating
            && !editor.searching()
            && !renderer.history_open()
            && !renderer.reduced_motion;
        if active == self.star_active {
            return;
        }
        self.star_active = active;
        renderer.set_star_pulse(active);
        if active {
            self.star_tick = Some(std::time::Instant::now());
            // SAFETY: The 24 FPS star pulse timer belongs to this HWND and stops on tab leave/close.
            if unsafe { SetTimer(hwnd, STAR, 42, None) } == 0 {
                self.star_active = false;
                self.star_tick = None;
                renderer.set_star_pulse(false);
            }
        } else {
            self.star_tick = None;
            // SAFETY: Only this HWND owns the STAR timer.
            unsafe { KillTimer(hwnd, STAR) };
        }
    }

    pub(super) fn sync_caret_timer(
        &mut self,
        hwnd: HWND,
        (editor, surface): (&Editor, &mut Surface<SettingsView>),
        reset: bool,
    ) {
        let focused = self.window_focused && (editor.input.search || editor.input.entry.is_some());
        if !focused {
            if self.caret_active {
                self.caret_active = false;
                // SAFETY: Only this HWND owns the CARET timer.
                unsafe { KillTimer(hwnd, CARET) };
            }
            surface.renderer.caret_visible = self.window_focused;
            return;
        }
        surface.sync_ime_position(hwnd, editor);
        if !self.caret_active || reset {
            surface.renderer.caret_visible = true;
            // SAFETY: The 530 ms caret blink timer belongs to this HWND and stops on blur/close.
            self.caret_active = unsafe { SetTimer(hwnd, CARET, 530, None) } != 0;
        }
    }
}

impl Default for TimersState {
    fn default() -> Self {
        Self {
            star_active: false,
            star_tick: None,
            caret_active: false,
            window_focused: true,
        }
    }
}

impl TextInput<'_> {
    pub(super) fn sync_caret_timer(&mut self, reset: bool) {
        self.timers
            .sync_caret_timer(self.hwnd, (self.editor, self.surface), reset);
    }
}

impl Interaction<'_> {
    pub(super) fn sync_timers(&mut self) {
        self.ui
            .timers
            .sync_star_timer(self.hwnd, self.editor, &mut self.ui.surface.renderer);
        self.text().sync_caret_timer(false);
    }
}

impl DialogEvents<'_> {
    pub(super) fn timer_event(
        &mut self,
        msg: &MSG,
        store: &crate::settings::Preferences,
        view: &super::super::MainView,
    ) -> Result<Effect> {
        match msg.wParam {
            SEARCH => {
return self.search_timer(store);
            }
            MODEL => return Ok(self.model_panel().poll_model()),
            HARDWARE => {
                return Ok(self
                    .work
                    .models
                    .poll_hardware(self.input.hwnd, self.input.editor));
            }
            PRESET_LOAD => return Ok(self.profile().poll_presets()),
            HIDE_PROFILE_STATUS => {
                // SAFETY: The owning thread cancels its window timer by the same numeric ID.
                unsafe { KillTimer(self.input.hwnd, HIDE_PROFILE_STATUS) };
                if self.input.editor.notices.profile_status.take().is_none() {
                    return Ok(Effect::None);
                }
            }
            HISTORY => return Ok(self.input.history().poll_history()),
            CLEANUP => return Ok(self.profile().poll_cleanup()),
            FEEDBACK => {
                self.profile().schedule_feedback();
                return Ok(Effect::Paint);
            }
            TRANSFER => return Ok(self.profile().poll_transfer()),
            HIDE_STATUS => {
                // SAFETY: The owning thread cancels its window timer by the same numeric ID.
                unsafe { KillTimer(self.input.hwnd, HIDE_STATUS) };
                self.input.editor.notices.transfer_status = None;
            }
            BATTERIES => return Ok(self.device_panel().poll_batteries()),
            DEVICES => return self.device_panel().poll_devices(),
            USAGE_JOB => {
                return Ok(self
                    .work
                    .usage_state
                    .poll_usage(self.input.hwnd, self.input.editor));
            }
            ANNOUNCEMENTS => return Ok(self.profile().poll_announcements()),
            STAR => {
return Ok(self.star_timer());
            }
            CARET => {
                if !self.input.editor.input.search && self.input.editor.input.entry.is_none() {
                    self.input.text().sync_caret_timer(false);
                    return Ok(Effect::None);
                }
                self.input.ui.surface.renderer.caret_visible =
                    !self.input.ui.surface.renderer.caret_visible;
                return Ok(Effect::Paint);
            }
            USAGE => {
                self.refresh_usage(view)?;
                return Ok(Effect::None);
            }
            SAVING => return Ok(self.profile().poll()),
            _ => return Ok(Dialog::forward_message(msg)),
        }
        Ok(Effect::Paint)
    }

    fn star_timer(&mut self)->Effect {
                    if !self.input.ui.timers.star_active
                        || self.input.ui.surface.renderer.reduced_motion
                    {
                        self.input.ui.timers.sync_star_timer(
                            self.input.hwnd,
                            self.input.editor,
                            &mut self.input.ui.surface.renderer,
                        );
                        return Effect::None;
                    }
                    let now = std::time::Instant::now();
                    let dt = self
                        .input
                        .ui
                        .timers
                        .star_tick
                        .replace(now)
                        .map_or(1.0 / 24.0, |last| last.elapsed().as_secs_f64().min(0.1));
                    self.input.ui.surface.renderer.advance_star(dt);
                    Effect::Paint
    
    }

    fn search_timer(&mut self,store:&crate::settings::Preferences)->Result<Effect> {
                    if self.input.editor.input.pending_query.is_some()
                        && self.input.ui.surface.renderer.waiting_for_search()
                    {
                        return Ok(Effect::None);
                    }
                    self.input.text().stop_search_timer();
                    if self.input.editor.input.pending_query.is_none() {
                        return Ok(Effect::None);
                    }
                    self.input
                        .ui
                        .surface
                        .renderer
                        .flush_search(self.input.editor)?;
                    if self.input.editor.searching() {
                        self.profile().load_presets(store)?;
                    }
                    Ok(Effect::Paint)
    
    }
}
