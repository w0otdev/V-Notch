use super::super::{NotchSettings, NotchView, Preview, Result};
use super::DialogSession;
use super::usage::UsageJob;
use super::{Dialog, Effect};
use crate::settings::QuickSetting;
use crate::settings_editor::{Action, Section};
use crate::translation_models::Operation;
use vnotch_core::settings::normalize::{
    banner_layout_changed, effective_clipboard_settings, effective_online_ai,
    effective_spotlight_settings, inspector_settings_changed, usage_settings_changed,
};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{MSG, SW_SHOW, SetForegroundWindow, ShowWindow};

impl super::super::Panels {
    fn discard_closing_settings(&mut self) {
        if self
            .settings_window
            .as_ref()
            .is_some_and(|dialog| dialog.ui.motion.closing)
        {
            self.settings_window = None;
        }
    }

    fn sync_spotlight_conflict(&mut self, probe: bool) -> bool {
        let conflict = !probe
            && self
                .spotlight
                .as_ref()
                .is_some_and(|host| !host.hotkey_registered());
        let Some(dialog) = &mut self.settings_window else {
            return false;
        };
        let changed = dialog.editor.notices.hotkeys.spotlight_conflict != conflict;
        dialog.editor.notices.hotkeys.spotlight_conflict = conflict;
        changed
    }

    pub(in super::super) fn settings_write_pending(&self) -> bool {
        self.settings_window
            .as_ref()
            .is_some_and(|dialog| dialog.editor.saving() || dialog.work.jobs.transfer.is_some())
    }

    fn clear_settings_history(
        &mut self,
        hwnd: HWND,
        settings: &NotchSettings,
        (probe, reduced): (bool, bool),
    ) -> bool {
        let Some(dialog) = &mut self.settings_window else {
            return false;
        };
        if probe || dialog.work.jobs.clearing_history {
            return false;
        }
        let result = (|| -> Result<()> {
            if self.spotlight.is_none() {
                self.spotlight = Some(super::super::spotlight::Spotlight::new(
                    hwnd,
                    crate::settings::profile_path()?,
                    settings,
                    reduced,
                )?);
            }
            self.spotlight
                .as_mut()
                .ok_or("Spotlight is unavailable")?
                .clear_history()
        })();
        match result {
            Ok(()) => dialog.work.jobs.clearing_history = true,
            Err(error) => dialog.profile().cleanup_error(&error),
        }
        false
    }

    fn preview_translation(
        &mut self,
        hwnd: HWND,
        settings: &NotchSettings,
        (probe, reduced): (bool, bool),
    ) -> bool {
        let Some(dialog) = &mut self.settings_window else {
            return false;
        };
        if probe {
            return false;
        }
        let result = (|| -> Result<()> {
            if self.translation.is_none() {
                self.translation = Some(super::super::translation_window::Translation::new(
                    hwnd, settings, reduced,
                )?);
            }
            if let Some(host) = &mut self.translation {
                host.open_clipboard()?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            dialog.profile().failure(&error);
        }
        false
    }

    fn remove_translation_model(&mut self, probe: bool) -> Result<bool> {
        let Some(dialog) = &mut self.settings_window else {
            return Ok(false);
        };
        let unload = self
            .translation
            .as_mut()
            .filter(|_| !probe)
            .map(super::super::translation_window::Translation::unload_model);
        if let Err(error) = dialog.model_panel().handle_model(Operation::Remove, unload) {
            crate::media::report(format_args!("Translation model: {error}"));
            dialog.editor.model.status = Some("translation.installUnexpected");
        }
        dialog.paint(false)?;
        Ok(false)
    }

    fn sync_translation_model(&mut self, (probe, reduced): (bool, bool)) -> Result<bool> {
        let Some(dialog) = &mut self.settings_window else {
            return Ok(false);
        };
        let data = &dialog.editor.data;
        if let Some(host) = &mut self.translation
            && !probe
        {
            let result = (|| -> Result<()> {
                host.model_changed()?;
                if dialog.editor.model.installed && data.enable_live_translation {
                    host.apply_settings(data, reduced)?;
                    host.prepare_model(!data.enable_local_only_mode)?;
                }
                Ok(())
            })();
            if let Err(error) = result {
                dialog.profile().failure(&error);
            }
        }
        dialog.paint(false)?;
        Ok(false)
    }
}

impl Preview {
    fn apply_invisible(&mut self, enabled: bool, now: f64) -> Result<()> {
        self.dismiss_system_menu(now);
        self.panels.sync_icon(self.hwnd, (enabled, self.probe));
        super::super::apply_visibility(self.hwnd, enabled);
        self.panels.tooltip.apply_invisible(enabled);
        self.updates.apply_invisible(enabled);
        if let Some(dialog) = &self.panels.settings_window {
            super::super::apply_visibility(dialog.hwnd, enabled);
        }
        if let Some(inspector) = &self.panels.inspector {
            super::super::apply_visibility(inspector.hwnd, enabled);
        }
        if let Some(host) = &self.panels.translation {
            host.apply_invisible(enabled);
        }
        if let Some(host) = &mut self.panels.spotlight {
            host.apply_invisible(enabled)?;
        }
        Ok(())
    }

    pub(in super::super) fn toggle_invisible(&mut self, now: f64) -> Result<bool> {
        if self.panels.settings_write_pending() {
            return Ok(false);
        }
        let enabled = !self.view.settings.invisible_mode;
        self.preferences.save_invisible(enabled)?;
        self.status_menus().dismiss_status_menus(now);
        self.view.settings.invisible_mode = enabled;
        self.apply_invisible(enabled, now)?;
        if let Some(dialog) = &mut self.panels.settings_window {
            dialog.editor.external_invisible(enabled);
            dialog.paint(false)?;
        }
        Ok(true)
    }

    pub(in super::super) fn toggle_quick_setting(&mut self, setting: QuickSetting) -> Result<()> {
        if self.panels.settings_write_pending() {
            return Ok(());
        }
        let enabled = !setting.enabled(&self.view.settings);
        self.preferences.save_quick_setting(setting, enabled)?;
        setting.apply(&mut self.view.settings, enabled);
        if setting == QuickSetting::ReduceMotion {
            self.refresh_motion();
        }
        if setting == QuickSetting::InteractionSounds {
            if let Some(spotlight) = &mut self.panels.spotlight {
                spotlight.sync_interaction_sounds(&self.view.settings);
            }
            if let Some(translation) = &mut self.panels.translation {
                translation.sync_interaction_sounds(&self.view.settings);
            }
        }
        if let Some(dialog) = &mut self.panels.settings_window {
            dialog.editor.external_quick_setting(setting, enabled);
            dialog.ui.surface.renderer.reduced_motion = self.reduced_motion;
            dialog.paint(false)?;
        }
        self.play_cue(if enabled {
            vnotch_core::audio::InteractionCue::ToggleOn
        } else {
            vnotch_core::audio::InteractionCue::ToggleOff
        });
        Ok(())
    }

    pub(in super::super) fn translation_event(
        &mut self,
        effect: super::super::translation_window::Effect,
        now: f64,
    ) -> Result<()> {
        use super::super::translation_window::Effect as TranslationEffect;
        match effect {
            TranslationEffect::Handled => Ok(()),
            TranslationEffect::ManageModels => self.open_settings(Section::Translation, now),
            TranslationEffect::SaveLanguages(source, target) => {
                let languages = crate::settings::TranslationLanguages { source, target };
                languages.apply(&mut self.view.settings);
                if let Some(dialog) = &mut self.panels.settings_window {
                    dialog.editor.external_languages(&languages);
                    dialog.paint(false)?;
                }
                self.preferences.save_languages(languages)
            }
        }
    }

    fn init_dialog_state(&self, dialog: &mut Dialog, section: Section, now: f64) -> Result<()> {
        self.updates.populate(&mut dialog.editor);
        dialog.editor.startup = self.startup_preferences;
        dialog.editor.notices.discord_visible = !self.probe && !self.preferences.discord_seen();
        if !self.probe {
            dialog.editor.notices.unseen_settings = self.preferences.unseen_settings();
        }
        dialog.editor.notices.hotkeys.invisible_registered =
            !self.probe && self.invisible_shortcut.matches(0x5650, (0x49 << 16) | 7);
        dialog.editor.notices.hotkeys.spotlight_conflict = !self.probe
            && self
                .panels
                .spotlight
                .as_ref()
                .is_some_and(|host| !host.hotkey_registered());
        dialog
            .page()
            .ensure_section_data(section, Some(&self.preferences))?;
        if (dialog.editor.notices.discord_visible
            || dialog.editor.notices.hotkeys.invisible_registered
            || dialog.editor.notices.hotkeys.spotlight_conflict
            || section == Section::Updates)
            && !dialog.ui.surface.renderer.entering()
        {
            dialog.paint(false)?;
        }
        dialog.ui.motion.nav_frame_ms = now + self.clock.frame_elapsed().as_secs_f64() * 1000.0;
        Ok(())
    }

    fn show_settings(&mut self, now: f64) -> Result<()> {
        let elapsed = std::time::Duration::try_from_secs_f64(now / 1000.0)?;
        self.check_visibility(i64::try_from(elapsed.as_millis())?)?;
        if let Some(dialog) = &self.panels.settings_window {
            // SAFETY: The owner and its dialog use the same message queue.
            unsafe {
                ShowWindow(dialog.hwnd, SW_SHOW);
                SetForegroundWindow(dialog.hwnd);
                SetFocus(dialog.hwnd);
            }
        }
        Ok(())
    }

    pub(in super::super) fn open_settings(&mut self, section: Section, now: f64) -> Result<()> {
        self.gesture_input().cancel_gesture();
        self.view.timer.cancel();
        self.view.navigate(NotchView::Compact, now);
        self.hover.cancel();
        self.panels.discard_closing_settings();
        if let Some(dialog) = &mut self.panels.settings_window {
            dialog.editor.notices.hotkeys.invisible_registered =
                !self.probe && self.invisible_shortcut.matches(0x5650, (0x49 << 16) | 7);
            if !self.probe && section == Section::AiUsage {
                dialog.interaction().seed_usage(&self.view);
            }
            dialog
                .session()
                .resume_settings(&self.preferences, section, now)?;
        } else {
            let mut dialog = Dialog::new(
                self.hwnd,
                &self.view,
                (section, Some(self.shortcuts.errors)),
                self.probe,
            )?;
            self.init_dialog_state(&mut dialog, section, now)?;
            self.panels.settings_window = Some(dialog);
            if !self.probe {
                self.update_host()
                    .request_update(super::super::update_win32::Request::Automatic, now)?;
            }
        }
        self.show_settings(now)?;
        Ok(())
    }

    pub(in super::super) fn settings_event(&mut self, msg: &MSG, now: f64) -> Result<bool> {
        let inspector_reduced = self.panels.inspector_reduced_motion();
        let Some(dialog) = &mut self.panels.settings_window else {
            return Ok(false);
        };
        if dialog.ui.motion.closing {
            let _ = dialog
                .messages()
                .event(msg, &self.preferences, &self.view)?;
            if !self.probe {
                self.panels.tooltip.hide();
            }
            return Ok(false);
        }

        let effect = dialog.messages().process_input(
            (msg, now),
            (&self.preferences, &self.view),
            (
                (!self.probe).then_some(&mut self.panels.tooltip),
                inspector_reduced,
            ),
        )?;
        let baseline = dialog.editor.baseline();
        self.settings_effect(&effect, &baseline, now)
    }

    fn record_hotkey(
        &mut self,
        keys: (u32, u32),
        baseline: &NotchSettings,
        now: f64,
    ) -> Result<bool> {
        let Some(dialog) = &mut self.panels.settings_window else {
            return Ok(false);
        };
        let hwnd = (!self.probe).then_some(self.hwnd as i64);
        if dialog.editor.record_hotkey(&mut self.shortcuts, hwnd, keys) {
            self.settings_edit(&Effect::Preview, baseline, now)
        } else {
            self.paint_settings_effect(&Effect::Paint)
        }
    }

    fn settings_effect(
        &mut self,
        effect: &Effect,
        baseline: &NotchSettings,
        now: f64,
    ) -> Result<bool> {
        match effect {
            Effect::None => {
                if !self.probe && self.panels.tooltip.deadline().is_some() {
                    super::super::scheduler::schedule(self, now);
                }
                Ok(false)
            }
            Effect::CanvasSaved => self.canvas_saved(),
            Effect::RecordHotkey(modifiers, key) => {
                self.record_hotkey((*modifiers, *key), baseline, now)
            }
            Effect::Update(request) => self.update_host().request_update(*request, now),
            Effect::Usage(action) => self.settings_usage(*action, baseline),
            Effect::ClearHistory => Ok(self.panels.clear_settings_history(
                self.hwnd,
                &self.view.settings,
                (self.probe, self.reduced_motion),
            )),
            Effect::TranslationPreview => Ok(self.panels.preview_translation(
                self.hwnd,
                &self.view.settings,
                (self.probe, self.reduced_motion),
            )),
            Effect::RemoveModel => self.panels.remove_translation_model(self.probe),
            Effect::ModelChanged => self
                .panels
                .sync_translation_model((self.probe, self.reduced_motion)),
            Effect::Dropdown | Effect::Paint => self.paint_settings_effect(effect),
            Effect::CustomSelectionReset
            | Effect::Saved { .. }
            | Effect::Close
            | Effect::Preview => self.settings_edit(effect, baseline, now),
        }
    }

    fn paint_settings_effect(&mut self, effect: &Effect) -> Result<bool> {
        let Some(dialog) = &mut self.panels.settings_window else {
            return Ok(false);
        };
        if matches!(effect, Effect::Dropdown) {
            dialog
                .ui
                .surface
                .present_dropdown(dialog.hwnd, &dialog.editor, 0.0)?;
        } else {
            dialog.paint(false)?;
        }
        Ok(false)
    }

    fn canvas_saved(&mut self) -> Result<bool> {
        let Some(dialog) = &mut self.panels.settings_window else {
            return Ok(false);
        };
        if !self.probe {
            self.view
                .playback
                .lyrics
                .configure(&dialog.editor.canvas_baseline(), true);
            self.view
                .playback
                .lyrics
                .configure(&dialog.editor.data, false);
        }
        dialog.paint(false)?;
        Ok(true)
    }

    fn settings_edit(
        &mut self,
        effect: &Effect,
        baseline: &NotchSettings,
        now: f64,
    ) -> Result<bool> {
        let Some(dialog) = &mut self.panels.settings_window else {
            return Ok(false);
        };
        let editing_city = dialog.editor.input.entry == Some(crate::settings_editor::Entry::City);
        let closing = matches!(effect, Effect::Close);
        let data = match effect {
            Effect::Saved { close, restart } => {
                return self.finish_saved((*close, *restart), baseline, (editing_city, now));
            }
            Effect::Close => {
                if !self.probe {
                    self.panels.tooltip.hide();
                }
                dialog.editor.cancel()
            }
            Effect::CustomSelectionReset | Effect::Preview => {
                if matches!(effect, Effect::CustomSelectionReset)
                    && !self.probe
                    && let Err(error) = self.preferences.save(&dialog.editor.baseline())
                {
                    dialog.profile().failure(&error);
                }
                dialog.paint(false)?;
                dialog.editor.data.clone_clean()
            }
            _ => return Ok(false),
        };
        self.apply_dialog_change(
            (&data, baseline),
            (closing, editing_city),
            (closing.then_some(false), now),
        )
    }

    fn finish_saved(
        &mut self,
        (close, restart): (bool, bool),
        baseline: &NotchSettings,
        (editing_city, now): (bool, f64),
    ) -> Result<bool> {
        let Some(dialog) = &mut self.panels.settings_window else {
            return Ok(false);
        };
        let mut close_after = None;
        let data = dialog.editor.data.clone_clean();
        let restart = dialog.profile().save_restart_state(
            (self.hwnd, self.probe),
            (&data, restart),
            (&mut self.saved_gpu, &mut self.panels.restart_requested),
        );
        if close {
            if !self.probe {
                self.panels.tooltip.hide();
            }
            close_after = Some(restart);
        } else {
            dialog.paint(false)?;
        }
        self.apply_dialog_change((&data, baseline), (true, editing_city), (close_after, now))
    }

    fn settings_usage(&mut self, action: UsageJob, baseline: &NotchSettings) -> Result<bool> {
        let Some(dialog) = &mut self.panels.settings_window else {
            return Ok(false);
        };
        if self.probe || dialog.work.usage_state.usage_job.is_some() {
            return Ok(false);
        }
        let online_ai = effective_online_ai(&self.view.settings, baseline, false);
        if self.view.usage.is_none() || self.view.usage_online() != online_ai {
            self.view
                .sync_usage_with_online((!self.probe).then_some(self.hwnd as isize), online_ai);
        }
        if let Err(error) = dialog.work.usage_state.start_usage(
            (dialog.hwnd, dialog.probe),
            &mut dialog.editor,
            (action, self.view.usage.clone()),
        ) {
            crate::media::report(format_args!("AI usage worker: {error}"));
            dialog.editor.accounts.usage_feedback = Some("aiUsage.error");
        }
        dialog.paint(false)?;
        Ok(false)
    }

    fn apply_dialog_change(
        &mut self,
        (data, baseline): (&NotchSettings, &NotchSettings),
        (committed, editing_city): (bool, bool),
        (close_after, now): (Option<bool>, f64),
    ) -> Result<bool> {
        let hotkey_changed = self.sync_clipboard_settings(data, baseline, committed);
        self.sync_weather(data, baseline, (committed, editing_city));
        self.banner_session()
            .configure_notifications(data.show_system_notifications);
        self.configure_privacy(data.enable_privacy_indicators, now);
        self.workers
            .media
            .configure(&mut self.view.playback, data, (committed, self.probe));
        if banner_layout_changed(&self.view.settings, data) {
            self.banner_session().clear_banner();
        }
        self.apply_settings(data, now)?;
        self.close_settings_after_change(close_after, now)?;
        self.update_host().configure_updates(now, committed)?;
        let spotlight_data = effective_spotlight_settings(data, baseline, committed);
        self.panels.configure_spotlight(
            self.hwnd,
            &spotlight_data,
            (self.probe, self.reduced_motion),
        );
        let spotlight_changed = self.panels.sync_spotlight_conflict(self.probe);
        self.panels
            .configure_translation(self.hwnd, data, (self.probe, self.reduced_motion));
        self.sync_live_usage(baseline, committed, close_after)?;
        if close_after.is_none()
            && (hotkey_changed || spotlight_changed)
            && let Some(dialog) = &mut self.panels.settings_window
        {
            dialog.paint(false)?;
        }
        Ok(true)
    }

    fn close_settings_after_change(&mut self, close_after: Option<bool>, now: f64) -> Result<()> {
        if let Some(restart) = close_after {
            let reduced = self.reduced_motion;
            if reduced || self.probe || restart {
                self.panels.settings_window = None;
            } else if let Some(mut dialog) = self.panels.settings_window.take() {
                dialog.ui.surface.renderer.reduced_motion = reduced;
                let result = dialog.begin_close(&self.view, now);
                self.panels.settings_window = Some(dialog);
                result?;
            }
        }
        Ok(())
    }

    fn sync_weather(
        &mut self,
        data: &NotchSettings,
        baseline: &NotchSettings,
        (committed, editing_city): (bool, bool),
    ) {
        let weather_online =
            committed || (!baseline.enable_local_only_mode && baseline.allow_online_weather);
        if committed
            || !crate::widgets::weather_enabled(data, self.probe)
            || (weather_online && !editing_city)
        {
            self.workers.weather.configure(
                (self.hwnd, self.probe),
                (&mut self.view, &mut self.surface),
                data,
            );
        }
    }

    fn sync_clipboard_settings(
        &mut self,
        data: &NotchSettings,
        baseline: &NotchSettings,
        committed: bool,
    ) -> bool {
        let effective = effective_clipboard_settings(data, baseline, committed);
        self.clipboard.configure(self.hwnd, &effective, self.probe);
        self.shortcuts
            .configure((!self.probe).then_some(self.hwnd as i64), data);
        let Some(dialog) = &mut self.panels.settings_window else {
            return false;
        };
        let changed = dialog.editor.notices.hotkeys.errors != self.shortcuts.errors;
        dialog.editor.notices.hotkeys.errors = self.shortcuts.errors;
        changed
    }

    fn sync_live_usage(
        &mut self,
        baseline: &NotchSettings,
        committed: bool,
        close_after: Option<bool>,
    ) -> Result<()> {
        let online_ai = effective_online_ai(&self.view.settings, baseline, committed);
        if self.view.usage.is_some() && self.view.usage_online() == online_ai {
            return Ok(());
        }
        self.view
            .sync_usage_with_online((!self.probe).then_some(self.hwnd as isize), online_ai);
        if !self.probe
            && close_after.is_none()
            && self.view.usage.is_some()
            && let Some(dialog) = &mut self.panels.settings_window
        {
            dialog.interaction().seed_usage(&self.view);
            dialog.paint(false)?;
        }
        Ok(())
    }

    fn reset_usage_monitor(&mut self) {
        if let Some(dialog) = &mut self.panels.settings_window {
            dialog.editor.update_usage(None);
        }
        if let Some(host) = self.view.usage.take() {
            host.events().set_target_hwnd(0);
            host.shutdown();
        }
        self.quotas = super::super::notification_win32::Quotas::default();
        if self.surface.renderer.notices.has_quota() {
            self.banner_session().clear_banner();
        }
    }

    fn apply_settings(&mut self, data: &NotchSettings, now: f64) -> Result<()> {
        self.status_menus().close_status_menus();
        if self.view.settings.monitor_device_id != data.monitor_device_id
            || self.view.settings.monitor_index != data.monitor_index
            || self.view.settings.custom_notch_position != data.custom_notch_position
        {
            self.select_display(data, false)?;
        }
        let old = &self.view.settings;
        let inspector_changed = inspector_settings_changed(old, data);
        let usage_changed = usage_settings_changed(old, data);
        let motion_changed = old.reduce_motion != data.reduce_motion;
        if !self.probe && old.process_priority != data.process_priority {
            super::super::apply_priority(&data.process_priority);
        }
        if old.invisible_mode != data.invisible_mode {
            self.apply_invisible(data.invisible_mode, now)?;
        }
        self.view.load_settings(data);
        if motion_changed {
            self.refresh_motion();
        }
        if inspector_changed {
            self.sync_inspector();
        }
        if usage_changed {
            self.reset_usage_monitor();
        }
        if self.view.target() != NotchView::Compact
            && !self.view.navigation.contains(self.view.target())
        {
            self.view.navigate(NotchView::Compact, now);
        }
        self.surface.renderer.configure(data);
        Ok(())
    }
}

impl DialogSession<'_> {
    pub(super) fn resume_settings(
        &mut self,
        store: &crate::settings::Preferences,
        section: Section,
        now: f64,
    ) -> Result<()> {
        self.input
            .ui
            .keyboard
            .cancel_ime_composition(self.input.hwnd);
        self.input.ui.keyboard.priority_focus = None;
        self.input.text().stop_search_timer();
        self.input.ui.keyboard.history_focus = false;
        if !self.input.navigating() {
            self.input.ui.motion.nav_frame_ms = now;
        }
        self.input
            .ui
            .surface
            .renderer
            .select_page(self.input.editor, section)?;
        self.input.editor.edit(Action::Page(section), 0.0);
        self.page().ensure_section_data(section, Some(store))?;
        self.painter().paint(false)?;
        Ok(())
    }
}
