use super::DialogPaint;
use super::HistoryPanel;
use super::PageActions;
use super::{Effect, HISTORY, open_link};
use crate::changelog::Hit as HistoryHit;
use crate::settings_editor::Action;
use std::io;
use windows_sys::Win32::UI::WindowsAndMessaging::{KillTimer, MSG, SetTimer, WM_LBUTTONUP};

impl HistoryPanel<'_> {
    pub(super) fn announce_history(&self) {
        if !self.probe
            && let Some(message) = self.surface.renderer.history_announcement()
        {
            super::super::dialogs_win32::announce(self.hwnd, &message);
        }
    }

    pub(super) fn poll_history(&mut self) -> Effect {
        let online = !self.probe && !self.editor.data.enable_local_only_mode;
        let changed = self.surface.renderer.poll_history(online);
        if changed {
            self.announce_history();
        }
        if !self.surface.renderer.history_loading() {
            // SAFETY: This window owns the timer and the matching request.
            unsafe { KillTimer(self.hwnd, HISTORY) };
        }
        if changed { Effect::Paint } else { Effect::None }
    }

    pub(super) fn history_release(
        &mut self,
        hit: HistoryHit,
        msg: &MSG,
        point: (f64, f64),
    ) -> Effect {
        if msg.message != WM_LBUTTONUP
            || self.surface.renderer.history_hit(point).as_ref() != Some(&hit)
        {
            return Effect::None;
        }
        self.activate_history(hit)
    }

    pub(super) fn activate_history(&mut self, hit: HistoryHit) -> Effect {
        self.keyboard.history_focus = hit == HistoryHit::Back;
        self.editor.input.keyboard_focus = None;
        self.editor.input.search = false;
        self.editor.reset_query_cursor();
        if let Some(url) = self.surface.renderer.activate_history(hit, self.editor)
            && !self.probe
        {
            open_link(self.hwnd, &url);
        }
        self.announce_history();
        Effect::Paint
    }

    pub(super) fn history_nav_key(
        &mut self,
        key: u16,
        modifiers: crate::text_field::Modifiers,
    ) -> Effect {
        if !modifiers.shift && !modifiers.control && self.surface.renderer.history_key(key) {
            self.announce_history();
            Effect::Paint
        } else {
            Effect::None
        }
    }
}

impl PageActions<'_> {
    pub(super) fn open_history(&mut self) -> Effect {
        self.input.text().stop_search_timer();
        let changed = self.input.editor.edit(Action::Changelog, 0.0);
        match self
            .input
            .ui
            .surface
            .renderer
            .show_history(self.input.editor, !self.input.probe)
        {
            Ok(()) => {
                self.input.ui.keyboard.history_focus = false;
                self.input.ui.keyboard.priority_focus = None;
                self.input.history().announce_history();
            }
            Err(error) => self.profile().failure(&error),
        }
        if changed {
            Effect::Preview
        } else {
            Effect::Paint
        }
    }
}

impl DialogPaint<'_> {
    pub(super) fn schedule_history(&mut self) {
        if self.input.ui.surface.renderer.history_loading()
            // SAFETY: The owning thread installs a window timer with a numeric ID and no callback.
            && unsafe { SetTimer(self.input.hwnd, HISTORY, 100, None) } == 0
        {
            let error = io::Error::last_os_error();
            self.input
                .ui
                .surface
                .renderer
                .back_from_history(self.input.editor);
            self.profile().failure(&error);
        }
    }
}
