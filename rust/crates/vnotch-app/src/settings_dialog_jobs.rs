use super::super::{NotchSettings, Result};
use super::ProfileActions;
use super::{
    ANNOUNCEMENTS, CLEANUP, Dialog, Effect, FEEDBACK, HIDE_PROFILE_STATUS, HIDE_STATUS,
    PRESET_LOAD, TRANSFER,
};
use crate::settings::{Cleaned, Cleanup, Transfer, Transferred};
use crate::settings_editor::Section;
use std::io;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{KillTimer, MB_ICONERROR, SetTimer};

#[derive(Default)]
pub(super) struct DialogJobs {
    pub(super) announcements: Option<crate::settings::Announcements>,
    pub(super) presets_loaded: bool,
    pub(super) preset_query: Option<(crate::settings::Saved, Box<NotchSettings>)>,
    pub(super) transfer: Option<Transferred>,
    cleanup: Option<(Cleanup, Cleaned)>,
    pub(super) clearing_history: bool,
}

impl DialogJobs {
    pub(super) fn start_announcements(&mut self, hwnd: HWND) -> Result<()> {
        let receiver = crate::settings::load_announcements()?;
        // SAFETY: This dialog owns the polling timer until completion or destruction.
        if unsafe { SetTimer(hwnd, ANNOUNCEMENTS, 100, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.announcements = Some(receiver);
        Ok(())
    }

    pub(super) fn stop_announcements(&mut self, hwnd: HWND) {
        if self.announcements.take().is_some() {
            // SAFETY: Only the thread owning this dialog manipulates its timers.
            unsafe { KillTimer(hwnd, ANNOUNCEMENTS) };
        }
    }

    pub(super) fn poll_transfer(
        &mut self,
    ) -> Option<
        std::result::Result<crate::settings::TransferOutcome, crossbeam_channel::TryRecvError>,
    > {
        let result = self.transfer.as_ref()?.try_recv();
        if matches!(result, Err(crossbeam_channel::TryRecvError::Empty)) {
            return None;
        }
        self.transfer = None;
        Some(result)
    }
}

impl Dialog {
    pub(in super::super) fn history_cleared(&mut self, success: bool) -> Result<()> {
        if self.ui.motion.closing || !std::mem::take(&mut self.work.jobs.clearing_history) {
            return Ok(());
        }
        if success {
            self.editor.notices.history_cleared = Some(std::time::Instant::now());
            self.profile().schedule_feedback();
            self.paint(false)?;
        } else {
            self.profile()
                .cleanup_error(&"Spotlight could not clear its history");
        }
        Ok(())
    }
}

impl ProfileActions<'_> {
    pub(super) fn load_presets(&mut self, store: &crate::settings::Preferences) -> Result<()> {
        if self.probe || self.jobs.presets_loaded || self.jobs.preset_query.is_some() {
            return Ok(());
        }
        let reply = store.preset(&self.editor.data, None)?;
        // SAFETY: This dialog owns PRESET_LOAD until the worker responds or the window closes.
        if unsafe { SetTimer(self.hwnd, PRESET_LOAD, 30, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.jobs.preset_query = Some((reply, Box::new(self.editor.data.clone_clean())));
        Ok(())
    }

    pub(super) fn poll_presets(&mut self) -> Effect {
        use crossbeam_channel::TryRecvError;
        let Some((reply, requested)) = &self.jobs.preset_query else {
            return Effect::None;
        };
        let profile = match reply.try_recv() {
            Err(TryRecvError::Empty) => return Effect::None,
            Ok(Ok(profile)) => profile,
            Ok(Err(error)) => {
                crate::media::report(format_args!("Loading performance presets: {error}"));
                None
            }
            Err(error) => {
                crate::media::report(format_args!("Performance preset worker: {error}"));
                None
            }
        };
        let draft_changed = !requested.value_equals(&self.editor.data);
        self.jobs.preset_query = None;
        // SAFETY: Only this dialog owns the PRESET_LOAD timer.
        unsafe { KillTimer(self.hwnd, PRESET_LOAD) };
        if !self.jobs.presets_loaded
            && let Some(mut profile) = profile
        {
            if draft_changed {
                profile.state.active_selection = self.editor.active_preset;
            }
            self.jobs.presets_loaded = true;
            self.editor.load_profile(*profile);
            return Effect::Paint;
        }
        Effect::None
    }

    pub(super) fn poll_announcements(&mut self) -> Effect {
        use crossbeam_channel::TryRecvError;
        if self.probe || self.editor.data.enable_local_only_mode {
            self.jobs.stop_announcements(self.hwnd);
            return Effect::None;
        }
        let Some(receiver) = &self.jobs.announcements else {
            return Effect::None;
        };
        match receiver.try_recv() {
            Err(TryRecvError::Empty) => return Effect::None,
            Err(TryRecvError::Disconnected) => {
                crate::media::report(format_args!("Discussion worker disconnected"));
            }
            Ok(Err(error)) => {
                crate::media::report(format_args!("Reading discussion notices: {error}"));
            }
            Ok(Ok(items)) => self.editor.set_announcements(items),
        }
        self.jobs.stop_announcements(self.hwnd);
        if self.editor.current_announcement().is_some() {
            Effect::Paint
        } else {
            Effect::None
        }
    }

    pub(super) fn start_transfer(
        &mut self,
        store: &crate::settings::Preferences,
        kind: Transfer,
    ) -> Result<()> {
        let Some(path) = self.files().pick_file(kind, None)? else {
            return Ok(());
        };
        // SAFETY: The owner polls the settings worker only while the operation is pending.
        if unsafe { SetTimer(self.hwnd, TRANSFER, 30, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        match self.editor.transfer(store, kind, path) {
            Ok(rx) => self.jobs.transfer = Some(rx),
            Err(error) => {
                // SAFETY: No request made it to the worker.
                unsafe { KillTimer(self.hwnd, TRANSFER) };
                return Err(error);
            }
        }
        Ok(())
    }

    pub(super) fn cleanup_error(&self, error: &dyn std::fmt::Display) {
        crate::media::report(format_args!("Settings maintenance: {error}"));
        let message = self
            .surface
            .renderer
            .locale
            .get("error.unexpected")
            .replace("{0}", "");
        self.message(&message, "settings.title", MB_ICONERROR);
    }

    pub(super) fn start_cleanup(
        &mut self,
        store: &crate::settings::Preferences,
        kind: Cleanup,
    ) -> Result<()> {
        if self.jobs.cleanup.is_some() {
            return Ok(());
        }
        if kind == Cleanup::Cache {
if !self.confirm_cleanup(){return Ok(());}
        }
        // SAFETY: The timer belongs to this HWND until the worker responds or the dialog closes.
        if unsafe { SetTimer(self.hwnd, CLEANUP, 30, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        match store.cleanup(kind) {
            Ok(reply) => self.jobs.cleanup = Some((kind, reply)),
            Err(error) => {
                // SAFETY: No reply will arrive for this timer.
                unsafe { KillTimer(self.hwnd, CLEANUP) };
                return Err(error);
            }
        }
        Ok(())
    }

    fn confirm_cleanup(&self)->bool {
                let renderer = &self.surface.renderer;
                let loc = &renderer.locale;
                let prompt = crate::dialogs::Confirmation::new(
                    loc,
                    &loc.get("settings.clearCache.confirm"),
                    crate::dialogs::Options {
                        title: loc.get("settings.clearCache.title"),
                        icon: crate::dialogs::Icon::Trash,
                        detail: loc.get("settings.clearCache.detail"),
                        ..Default::default()
                    },
                    renderer.reduced_motion,
                )
                .with_fps(super::super::frame_clock::dialog_fps(
                    &self.editor.data,
                    None,
                ));
                let colors = crate::settings_view::dialog_palette(&self.editor.data.accent_color);
                super::super::dialogs_win32::confirm(self.hwnd,prompt,colors)
    
    }

    pub(super) fn poll_cleanup(&mut self) -> Effect {
        let Some((kind, reply)) = &self.jobs.cleanup else {
            return Effect::None;
        };
        match reply.try_recv() {
            Err(crossbeam_channel::TryRecvError::Empty) => return Effect::None,
            Err(error) => self.cleanup_error(&error),
            Ok(Err(error)) => self.cleanup_error(&error),
            Ok(Ok(count)) => match kind {
                Cleanup::Cache => self.editor.notices.cache_removed = Some(count),
                Cleanup::Log => self.editor.notices.log_cleared = Some(std::time::Instant::now()),
            },
        }
        self.jobs.cleanup = None;
        // SAFETY: This dialog owns both the timer and the completed request.
        unsafe { KillTimer(self.hwnd, CLEANUP) };
        self.schedule_feedback();
        Effect::Paint
    }

    pub(super) fn schedule_feedback(&mut self) {
        let mut delay = u32::MAX;
        for start in [
            &mut self.editor.notices.history_cleared,
            &mut self.editor.notices.log_cleared,
        ] {
            let Some(time) = start else { continue };
            match time.elapsed().as_millis() {
                1900.. => *start = None,
                ms @ 280..1580 => delay = delay.min(1580 - u32::try_from(ms).unwrap_or(0)),
                _ => delay = delay.min(16),
            }
        }
        // SAFETY: The timer sleeps during the 1300 ms hold and is removed after both fades.
        unsafe {
            if delay == u32::MAX {
                KillTimer(self.hwnd, FEEDBACK);
            } else if SetTimer(self.hwnd, FEEDBACK, delay, None) == 0 {
                self.editor.notices.history_cleared = None;
                self.editor.notices.log_cleared = None;
                crate::media::report(format_args!(
                    "Privacy feedback timer: {}",
                    io::Error::last_os_error()
                ));
            }
        }
    }

    pub(super) fn schedule_status_hide(&self) {
        // SAFETY: Restart the same one-shot status timer for consecutive transfers.
        if unsafe { SetTimer(self.hwnd, HIDE_STATUS, 3000, None) } == 0 {
            crate::media::report(format_args!(
                "Backup status timer: {}",
                io::Error::last_os_error()
            ));
        }
    }

    pub(super) fn finish_import(&mut self, imported: NotchSettings, restart: bool) {
        if let Err(error) = self
            .surface
            .renderer
            .select_page(self.editor, Section::System)
        {
            crate::media::report(format_args!("Import page turn: {error}"));
        }
        self.editor.imported(imported, restart);
        self.usage_state.usage_checked = false;
    }

    pub(super) fn poll_transfer(&mut self) -> Effect {
        let Some(result) = self.jobs.poll_transfer() else {
            return Effect::None;
        };
        // SAFETY: This HWND owns the polling timer.
        unsafe { KillTimer(self.hwnd, TRANSFER) };
        let effect = match result {
            Ok(Ok(Some((imported, restart)))) => {
                self.finish_import(*imported, restart);
                Effect::Saved {
                    close: false,
                    restart: false,
                }
            }
            Ok(Ok(None)) => {
                self.editor.notices.transfer_status = Some("settings.export.success");
                Effect::Paint
            }
            Ok(Err(err)) => {
                self.failure(&err);
                return Effect::Paint;
            }
            Err(err) => {
                self.failure(&err);
                return Effect::Paint;
            }
        };
        self.schedule_status_hide();
        effect
    }

    pub(super) fn schedule_profile_status_hide(&self) {
        // SAFETY: Restart the same one-shot timer for consecutive preset clicks.
        if unsafe { SetTimer(self.hwnd, HIDE_PROFILE_STATUS, 3500, None) } == 0 {
            crate::media::report(format_args!(
                "Preset status timer: {}",
                io::Error::last_os_error()
            ));
        }
    }
}
