use super::super::{NotchSettings, Result};
use super::ProfileActions;
use super::{Effect, SAVING, open_link};
use crate::settings_editor::Action;
use std::io;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{KillTimer, PostMessageW, SetTimer, WM_CLOSE};

impl ProfileActions<'_> {
    pub(super) fn save_restart_state(
        &mut self,
        (owner, probe): (HWND, bool),
        (data, mut restart): (&NotchSettings, bool),
        (saved_gpu, restart_requested): (&mut i32, &mut bool),
    ) -> bool {
        let gpu = crate::settings_editor::effective_gpu(data);
        if *saved_gpu != gpu && !probe {
            match super::super::save_gpu(gpu) {
                Ok(()) => *saved_gpu = gpu,
                Err(error) => {
                    restart = false;
                    self.failure(&error);
                }
            }
        }
        if restart && !probe {
            // SAFETY: The window message carries scalar values only and borrows no stack storage.
            if unsafe { PostMessageW(owner, WM_CLOSE, 0, 0) } == 0 {
                self.failure(&io::Error::last_os_error());
            } else {
                *restart_requested = true;
            }
        }
        restart
    }

    pub(super) fn start_save(
        &mut self,
        store: &crate::settings::Preferences,
        action: Action,
    ) -> Result<()> {
        // SAFETY: The dialog owns the timer until the write completes.
        if unsafe { SetTimer(self.hwnd, SAVING, 30, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        if let Err(error) = self.editor.save(store, action) {
            // SAFETY: No pending reply exists for this timer.
            unsafe { KillTimer(self.hwnd, SAVING) };
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn poll(&mut self) -> Effect {
        let Some((pending, result)) = self.editor.poll_save() else {
            return Effect::None;
        };
        // SAFETY: The timer was set on this window by activate.
        unsafe { KillTimer(self.hwnd, SAVING) };
        match result {
            Ok(Ok(profile)) => return self.complete_save(&pending, profile),
            Ok(Err(error)) => self.failure(&error),
            Err(error) => self.failure(&error),
        }
        Effect::Paint
    }

    pub(super) fn complete_save(
        &mut self,
        pending: &crate::settings_editor::Pending,
        profile: Option<Box<crate::settings::Profile>>,
    ) -> Effect {
        if pending.canvas {
            self.editor.commit_canvas();
            return Effect::CanvasSaved;
        }
        if let Some(profile) = profile {
            self.jobs.presets_loaded = true;
            if !self.editor.load_profile(*profile) {
                return Effect::Paint;
            }
            self.schedule_profile_status_hide();
        }
        self.editor.committed(pending.dismiss);
        if pending.dismiss {
            self.surface.renderer.notice.dismiss();
            return Effect::Paint;
        }
        Effect::Saved {
            close: pending.close,
            restart: pending.restarts(),
        }
    }

    pub(super) fn save_action(&mut self, store: &crate::settings::Preferences, action: Action) {
        if let Err(error) = self.start_save(store, action) {
            self.failure(&error);
        } else if matches!(action, Action::Cpp26Details) && !self.probe {
            open_link(
                self.hwnd,
                "https://github.com/w0otdev/V-Notch/discussions/32",
            );
        }
    }
}
