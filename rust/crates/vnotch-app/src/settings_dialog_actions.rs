use super::super::{NotchSettings, Result};
use super::PageActions;
use super::keyboard::KeyboardState;
use super::usage::UsageJob;
use super::{Effect, open_link};
use crate::settings_editor::{Action, Choice, Section};
use crate::translation_models;
use crate::translation_models::Operation;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::{HTCAPTION, SendMessageW, WM_NCLBUTTONDOWN};

pub(super) struct BackgroundPress {
    pub(super) drag: bool,
    pub(super) repaint: bool,
}

pub(super) fn settings_confirmation(
    action: Action,
    data: &NotchSettings,
    locale: &vnotch_core::i18n::LocaleService,
    reduced: bool,
) -> Option<crate::dialogs::Confirmation> {
    use crate::dialogs::{Confirmation, Options};
    let mut options = Options::default();
    let message = match action {
        Action::Reset => {
            options.title = locale.get("settings.reset.title");
            options.danger = true;
            "settings.reset.confirm"
        }
        Action::UltimateGpu if !data.liquid_glass.use_ultimate_gpu => {
            options.title = locale.get("settings.glass.ultimateGpu.title");
            "settings.glass.ultimateGpu.confirm"
        }
        Action::Canvas if !(data.enable_spotify_canvas && data.allow_online_canvas) => {
            options.title = locale.get("settings.enableSpotifyCanvas");
            options.badge = locale.get("settings.badge.experimental");
            options.detail = "https://www.spotify.com/us/legal/user-guidelines/".into();
            "settings.enableSpotifyCanvas.hint"
        }
        _ => return None,
    };
    Some(
        Confirmation::new(locale, &locale.get(message), options, reduced)
            .with_fps(super::super::frame_clock::dialog_fps(data, None)),
    )
}

pub(super) fn background_press(
    entry: &mut Option<crate::settings_editor::Entry>,
    y: f64,
) -> BackgroundPress {
    let repaint = entry.take().is_some();
    BackgroundPress {
        drag: (18.0..=692.4).contains(&y),
        repaint,
    }
}

impl KeyboardState {
    fn play_action_cue(&mut self, action: Action, data: &NotchSettings) {
        use vnotch_core::audio::InteractionCue as Cue;
        let cue = match action {
            Action::Page(_) | Action::Tab(_) => Some(Cue::Navigate),
            Action::Save(_) | Action::RestartNow => Some(Cue::Confirm),
            Action::ClearHistory | Action::Reset | Action::Cleanup(_) => Some(Cue::Delete),
            Action::Dropdown(_) => {
                self.choice_typed_at = None;
                Some(Cue::Menu)
            }
            Action::Choose(..) | Action::Select(..) | Action::Swatch(..) | Action::Preset(_) => {
                Some(Cue::Select)
            }
            Action::Toggle(_)
            | Action::Focus(_)
            | Action::ScrollThumb(_)
            | Action::Slider(_)
            | Action::Search
            | Action::Number(_)
            | Action::Input(_)
            | Action::PromptBackground => None,
            _ => Some(Cue::Click),
        };
        if let Some(cue) = cue {
            crate::sounds::play(data, cue);
        }
    }
}

pub(super) fn enables_smart_crop(action: Action, data: &mut NotchSettings) -> bool {
    let Action::Toggle(field) = action else {
        return false;
    };
    if data.enable_smart_crop {
        return false;
    }
    let selected = &raw const *field(data);
    std::ptr::eq(selected, &raw const data.enable_smart_crop)
}

impl PageActions<'_> {
    fn needs_smart_crop_download(&mut self, action: Action) -> bool {
        !self.input.probe
            && enables_smart_crop(action, &mut self.input.editor.data)
            && !vnotch_rust::sys::m11::runtime_dl::has_onnx_runtime()
    }

    fn prepare_smart_crop(&self) -> bool {
        use super::super::dialogs_win32;
        use windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONERROR;

        let renderer = &self.input.ui.surface.renderer;
        let loc = &renderer.locale;
        let editor = &self.input.editor;
        let allowed =
            !editor.data.enable_local_only_mode && !editor.baseline().enable_local_only_mode;
        let key = if allowed {
            match dialogs_win32::smart_crop_download(
                self.input.hwnd,
                (loc, renderer.reduced_motion),
                allowed,
            ) {
                Ok(enabled) => return enabled,
                Err(error) => {
                    crate::media::report(format_args!("Smart Crop runtime: {error}"));
                    "settings.enableSmartCrop.failed"
                }
            }
        } else {
            "settings.enableSmartCrop.blocked"
        };
        dialogs_win32::message(
            self.input.hwnd,
            &loc.get("settings.enableSmartCrop"),
            &loc.get(key),
            MB_ICONERROR,
        );
        false
    }

    pub(super) fn activate(
        &mut self,
        point: (f64, f64),
        store: &crate::settings::Preferences,
    ) -> Result<Effect> {
        let hit = self.input.ui.surface.renderer.hit(point);
        if self.input.editor.input.dropdown.take().is_some()
            && !matches!(hit, Some((_, Action::Select(..))))
        {
            return Ok(Effect::Paint);
        }
        let Some((rect, action)) = hit else {
            return Ok(self.background_action(point));
        };
        self.input
            .ui
            .keyboard
            .play_action_cue(action, &self.input.editor.data);
        if let Action::Page(section) = action
            && self.select_section(section, store)?
        {
            return Ok(Effect::Paint);
        }
        self.dispatch_action(action, (point, rect), store)
    }

    fn select_section(
        &mut self,
        section: Section,
        store: &crate::settings::Preferences,
    ) -> Result<bool> {
        self.input
            .ui
            .keyboard
            .cancel_ime_composition(self.input.hwnd);
        self.input.ui.keyboard.priority_focus = None;
        self.input.text().stop_search_timer();
        if self.input.ui.surface.renderer.history_open()
            && section == self.input.editor.section
            && !self.input.editor.searching()
        {
            self.input
                .ui
                .surface
                .renderer
                .back_from_history(self.input.editor);
            return Ok(true);
        }
        self.input
            .ui
            .surface
            .renderer
            .select_page(self.input.editor, section)?;
        self.ensure_section_data(section, Some(store))?;
        Ok(false)
    }

    pub(super) fn background_action(&mut self, point: (f64, f64)) -> Effect {
        if let Some(page) = self
            .input
            .ui
            .surface
            .renderer
            .main_scrollbar_page(self.input.editor, point)
        {
            self.input.editor.stop_scroll();
            self.input.editor.scroll = (self.input.editor.scroll + page)
                .clamp(0.0, self.input.ui.surface.renderer.max_scroll);
            return Effect::Paint;
        }
        let press = background_press(&mut self.input.editor.input.entry, point.1);
        let focused = std::mem::take(&mut self.input.editor.input.search);
        self.input.editor.reset_query_cursor();
        if press.repaint {
            self.input.editor.reset_entry_cursor();
        }
        if press.repaint || focused {
            self.input.text().sync_caret_timer(false);
        }
        if press.drag {
            // SAFETY: Delegate this gesture to the window manager for the move loop.
            unsafe {
                ReleaseCapture();
                SendMessageW(self.input.hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, 0);
            }
        }
        if press.repaint || focused {
            Effect::Paint
        } else {
            Effect::None
        }
    }

    pub(super) fn dispatch_action(
        &mut self,
        action: Action,
        (point, rect): ((f64, f64), crate::canvas::Rect),
        store: &crate::settings::Preferences,
    ) -> Result<Effect> {
        match action {
            Action::ClearSearch => return self.input.text().clear_search(),
            Action::Changelog => return Ok(self.open_history()),
            Action::ClearHistory => return Ok(Effect::ClearHistory),
            Action::RefreshUsage => return Ok(Effect::Usage(UsageJob::Refresh)),
            Action::ConnectClaude => return Ok(Effect::Usage(UsageJob::Connect)),
            Action::DisconnectClaude => return Ok(Effect::Usage(UsageJob::Disconnect)),
            Action::BrowseCodex => {
                return self.profile().browse_codex();
            }
            Action::Close => return Ok(Effect::Close),
            Action::Dropdown(Choice::Battery) => {
                self.work.devices.refresh_batteries(self.input.hwnd)?;
            }

            Action::UltimateGpu | Action::Canvas | Action::Reset => {
                if !self.confirm_edit(action) {
                    return Ok(Effect::None);
                }
            }
            Action::PromptBackground => return Ok(Effect::None),
            Action::Announcement(_) | Action::Discord(_) => {
                return Ok(self.notice_action(action, store));
            }

            _ => {}
        }
        if let Some(effect) = self.model_action(action) {
            return Ok(effect);
        }
        if self.profile_action(action, store) {
            return Ok(Effect::None);
        }
        self.edit_control(action, (point, rect), store)
    }

    fn profile_action(&mut self, action: Action, store: &crate::settings::Preferences) -> bool {
        match action {
            Action::Cleanup(kind) => {
                if let Err(error) = self.profile().start_cleanup(store, kind) {
                    self.profile().cleanup_error(&error);
                }
            }
            Action::Transfer(kind) => {
                if let Err(error) = self.profile().start_transfer(store, kind) {
                    self.profile().failure(&error);
                }
            }
            Action::Save(_)
            | Action::RestartNow
            | Action::Dismiss
            | Action::Cpp26Details
            | Action::Preset(_) => {
                self.profile().save_action(store, action);
            }
            Action::Link(url) => {
                if !self.input.probe {
                    open_link(self.input.hwnd, url);
                }
            }
            Action::ModelSource => {
                self.open_model_source();
            }
            _ => return false,
        }
        true
    }

    fn open_model_source(&self) {
        if !self.input.probe
            && let Some(profile) = translation_models::selected(&self.input.editor.data)
        {
            open_link(
                self.input.hwnd,
                &format!("https://huggingface.co/{}", profile.repo_id),
            );
        }
    }

    fn model_action(&mut self, action: Action) -> Option<Effect> {
        match action {
            Action::TranslationPreview => Some(Effect::TranslationPreview),
            Action::ImportCustom => {
                if let Err(error) = self.model_panel().import_custom() {
                    crate::media::report(format_args!("Custom model import: {error}"));
                    self.input.editor.model.status = Some("translation.installUnexpected");
                }
                Some(Effect::Paint)
            }
            Action::Model(Operation::Remove) => Some(Effect::RemoveModel),
            Action::Model(op) => {
                if let Err(error) = self.model_panel().handle_model(op, None) {
                    crate::media::report(format_args!("Translation model: {error}"));
                    self.input.editor.model.status = Some("translation.installUnexpected");
                }
                Some(Effect::Paint)
            }
            Action::CheckUpdates => {
                Some(Effect::Update(super::super::update_win32::Request::Manual))
            }
            Action::DownloadUpdate => Some(Effect::Update(
                super::super::update_win32::Request::Download,
            )),
            _ => None,
        }
    }

    pub(super) fn confirm_edit(&self, action: Action) -> bool {
        let renderer = &self.input.ui.surface.renderer;
        let data = &self.input.editor.data;
        let Some(prompt) =
            settings_confirmation(action, data, &renderer.locale, renderer.reduced_motion)
        else {
            return true;
        };
        let palette = crate::settings_view::dialog_palette(&data.accent_color);
        super::super::dialogs_win32::confirm(self.input.hwnd, prompt, palette)
    }

    pub(super) fn notice_action(
        &mut self,
        action: Action,
        store: &crate::settings::Preferences,
    ) -> Effect {
        match action {
            Action::Announcement(details) => {
                if self.input.probe {
                    return Effect::None;
                }
                if let Some(item) = self.input.editor.current_announcement() {
                    if let Err(error) = store.dismiss_announcement(&item.id) {
                        self.profile().failure(&error);
                        return Effect::None;
                    }
                    if details {
                        open_link(self.input.hwnd, &item.url);
                    }
                    self.input.editor.notices.announcement_index += 1;
                }
                Effect::Paint
            }
            Action::Discord(join) => {
                if !self.input.probe {
                    if let Err(error) = store.dismiss_discord() {
                        self.profile().failure(&error);
                        return Effect::None;
                    }
                    if join {
                        open_link(self.input.hwnd, crate::settings_view::DISCORD_URL);
                    }
                }
                self.input.editor.notices.discord_visible = false;
                Effect::Paint
            }
            _ => Effect::None,
        }
    }

    pub(super) fn edit_control(
        &mut self,
        action: Action,
        (point, mut rect): ((f64, f64), crate::canvas::Rect),
        store: &crate::settings::Preferences,
    ) -> Result<Effect> {
        match action {
            Action::ScrollThumb(ratio) => {
                self.input.editor.start_scroll(point.1, ratio);
                // SAFETY: The event runs on the UI thread that owns this live capture window.
                unsafe { SetCapture(self.input.hwnd) };
                return Ok(Effect::None);
            }
            Action::Select(kind, _) => {
                let changed = self.input.editor.edit(action, 0.0);
                return Ok(self.input.choice_effect(kind, changed));
            }
            Action::Slider(slider) => {
                let (min, max, _) = slider.range();
                let value = slider.read(&self.input.editor.data);
                let fraction = f64::from(value - min) / f64::from(max - min);
                rect = crate::settings_view::SettingsView::slider_travel(rect, fraction, point.0);
                self.input.editor.input.drag = Some((rect, slider));
                self.input
                    .ui
                    .surface
                    .renderer
                    .set_slider_drag(Some((slider, rect, point.0)));
                // SAFETY: The event runs on the UI thread that owns this live capture window.
                unsafe { SetCapture(self.input.hwnd) };
            }
            _ => {}
        }
        if self.needs_smart_crop_download(action) && !self.prepare_smart_crop() {
            return Ok(Effect::Paint);
        }
        let changed = self.apply_edit(action, (point, rect), store)?;
        if changed {
            self.play_toggle(action);
        }
        Ok(if changed {
            Effect::Preview
        } else {
            Effect::Paint
        })
    }

    fn play_toggle(&mut self, action: Action) {
        use vnotch_core::audio::InteractionCue as Cue;
        if let Action::Toggle(field) = action {
            let enabled = *field(&mut self.input.editor.data);
            crate::sounds::play(
                &self.input.editor.data,
                if enabled {
                    Cue::ToggleOn
                } else {
                    Cue::ToggleOff
                },
            );
        }
    }

    fn apply_edit(
        &mut self,
        action: Action,
        (point, rect): ((f64, f64), crate::canvas::Rect),
        store: &crate::settings::Preferences,
    ) -> Result<bool> {
        let anchor_before = (self.input.editor.section == Section::AiUsage
            && !self.input.editor.searching()
            && matches!(
                action,
                Action::Toggle(_) | Action::Choose(..) | Action::ResetUsage | Action::Slider(_)
            ))
        .then_some((action, rect[1]));
        let changed = self
            .input
            .editor
            .edit(action, (point.0 - rect[0]) / rect[2]);
        if changed
            && matches!(action, Action::Canvas)
            && !self.input.probe
            && let Err(error) = self.profile().start_save(store, action)
        {
            self.profile().failure(&error);
        }
        if changed && let Some((act, before_y)) = anchor_before {
            self.reanchor_usage_scroll(act, before_y)?;
        }
        if matches!(action, Action::AutoCodex | Action::Reset) {
            self.work.usage_state.usage_checked = false;
        }
        Ok(changed)
    }
}
