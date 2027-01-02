use super::LanguageMenu;
use super::TranslationOutput;
use super::{Effect, PopupSession};
use crate::Result;
use crate::translation_models::view::{Hit, choices};
use std::time::Instant;
use vnotch_core::audio::InteractionCue;

impl PopupSession<'_> {
    fn toggle_original(&mut self) {
        self.output.motion.expand = Instant::now();
        self.output.panel.expand_time = if self.popup.reduced { 1. } else { 0. };
        self.output.panel.original = !self.output.panel.original;
        if !self.output.panel.original {
            self.output.panel.original_scroll = 0.0;
            if self.output.panel.pressed == Some(Hit::OriginalScroll) {
                self.popup.track.scroll_grab = None;
            }
        }
    }

    pub(super) fn activate(&mut self, hit: Hit) -> Result<Effect> {
        if !matches!(hit, Hit::Drag | Hit::Output) && !hit.is_scrollbar() {
            self.output.play_cue(hit);
        }
        match hit {
            Hit::Open => self.expand_from_chip()?,
            Hit::Close => self.dismiss()?,
            Hit::Manage => {
                self.dismiss()?;
                return Ok(Effect::ManageModels);
            }
            Hit::Copy => self.output.copy(self.popup.hwnd, false),
            Hit::Replace => self.selection.replace(
                &mut self.popup.replacing,
                &mut self.output.panel,
                &self.output.locale,
            )?,
            Hit::Summary if self.output.panel.can_summarize() => {
                self.output
                    .request(self.popup.hwnd, &mut self.popup.track, true)?;
            }
            Hit::Summary
            | Hit::Drag
            | Hit::Output
            | Hit::MenuScroll
            | Hit::OutputScroll
            | Hit::OriginalScroll => {}
            Hit::Cancel => self.output.cancel_request(),
            Hit::Original => self.toggle_original(),
            Hit::Number => self.output.panel.number_only = !self.output.panel.number_only,
            Hit::Swap => return self.renderer().languages().swap_languages(),
            Hit::Source | Hit::Target => self.renderer().languages().open_menu(hit),
            Hit::Choice(index) => return self.renderer().languages().choose(index),
        }
        Ok(Effect::Handled)
    }
}

impl LanguageMenu<'_> {
    pub(super) fn menu_items(&self, hit: Hit) -> Vec<(String, String)> {
        choices(
            hit,
            self.output.panel.input.currencies.is_some(),
            &self.output.locale,
        )
    }

    pub(super) fn open_menu(&mut self, hit: Hit) {
        self.open_menu_mode(hit, false);
    }

    pub(super) fn open_menu_mode(&mut self, hit: Hit, keyboard: bool) {
        let current = match (&self.output.panel.input.currencies, hit) {
            (Some((from, _)), Hit::Source) => from,
            (Some((_, to)), _) => to,
            (_, Hit::Source) => &self.output.data.translation_source_language,
            _ => &self.output.data.translation_target_language,
        };
        let items = self.menu_items(hit);
        let index = items
            .iter()
            .position(|(code, _)| code == current)
            .unwrap_or(0);
        let count = self.frame.visible_menu_rows(items.len());
        self.output.panel.menu_scroll = index
            .saturating_sub(count / 2)
            .min(items.len().saturating_sub(count));
        self.track.clear_prefix();
        let glass = self
            .output
            .data
            .notch_style
            .eq_ignore_ascii_case("liquidglass");
        self.output.panel.interaction.set_menu_glass(glass);
        self.output.panel.menu = Some((hit, index));
        self.output.panel.last_menu = self.output.panel.menu;
        self.output
            .panel
            .interaction
            .open_menu(hit, index, self.reduced || keyboard);
    }

    pub(super) fn choose_currency(&mut self, side: Hit, code: String) -> Result<()> {
        let Some((from, to)) = &mut self.output.panel.input.currencies else {
            return Ok(());
        };
        if side == Hit::Source {
            *from = code;
        } else {
            *to = code;
        }
        if side == Hit::Target && to.is_empty() {
            self.output.request_state.cancel();
            self.output.panel.answer = None;
            self.output
                .panel
                .status(&self.output.locale, "translation.currencyChoose");
            return Ok(());
        }
        self.output.request(self.hwnd, self.track, false)
    }

    pub(super) fn choose(&mut self, index: usize) -> Result<Effect> {
        let Some((side, _)) = self.output.panel.menu.take() else {
            return Ok(Effect::Handled);
        };
        let Some((code, _)) = self.menu_items(side).into_iter().nth(index) else {
            return Ok(Effect::Handled);
        };
        self.output.panel.focus = Some(side);
        if self.output.panel.input.currencies.is_some() {
            self.choose_currency(side, code)?;
            return Ok(Effect::Handled);
        }
        if side == Hit::Source {
            self.output.data.translation_source_language = code;
        } else {
            self.output.data.translation_target_language = code;
        }
        self.output.request(self.hwnd, self.track, false)?;
        Ok(Effect::SaveLanguages(
            self.output.data.translation_source_language.clone(),
            self.output.data.translation_target_language.clone(),
        ))
    }

    pub(super) fn swap_languages(&mut self) -> Result<Effect> {
        self.output
            .motion
            .update_interaction(&mut self.output.panel, self.reduced);
        self.output.panel.interaction.trigger_swap(self.reduced);
        if self.output.panel.input.currencies.is_some() {
            let swapped = if let Some((from, to)) = &mut self.output.panel.input.currencies
                && !from.is_empty()
                && !to.is_empty()
                && from != to
            {
                std::mem::swap(from, to);
                true
            } else {
                false
            };
            if swapped {
                self.output.request(self.hwnd, self.track, false)?;
            }
            return Ok(Effect::Handled);
        }
        if let Some((next_source, next_target)) =
            self.output.panel.swapped_language_pair(&self.output.data)
        {
            self.output
                .data
                .translation_source_language
                .clone_from(&next_source);
            self.output
                .data
                .translation_target_language
                .clone_from(&next_target);
            self.output.request(self.hwnd, self.track, false)?;
            return Ok(Effect::SaveLanguages(next_source, next_target));
        }
        Ok(Effect::Handled)
    }
}

impl TranslationOutput {
    pub(super) fn play_cue(&self, hit: Hit) {
        let cue = match hit {
            Hit::Copy | Hit::Replace => InteractionCue::Confirm,
            Hit::Swap | Hit::Original => InteractionCue::Navigate,
            Hit::Choice(_) => InteractionCue::Select,
            Hit::Source | Hit::Target => InteractionCue::Menu,
            _ => InteractionCue::Click,
        };
        crate::sounds::play(&self.data, cue);
    }
}
