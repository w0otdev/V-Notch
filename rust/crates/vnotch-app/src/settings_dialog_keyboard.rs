use super::super::Result;
use super::DialogKeys;
use super::Interaction;
use super::pointer::ClickStreak;
use super::{Dialog, Effect};
use crate::changelog::Hit as HistoryHit;
use crate::settings_editor::{Action, Choice, ChoiceKey, Editor, List, QueryMove};
use crate::settings_view::SettingsView;
use vnotch_core::i18n::LocaleService;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, VK_DOWN, VK_END, VK_ESCAPE, VK_F4, VK_HOME, VK_LEFT, VK_NEXT,
    VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, TranslateMessage, WM_KEYDOWN,
};

#[derive(Default)]
pub(super) struct KeyboardState {
    choice_prefix: String,
    pub(super) choice_typed_at: Option<std::time::Instant>,
    pub(super) high_surrogate: Option<u16>,
    pub(super) composing: bool,
    pub(super) history_focus: bool,
    pub(super) priority_focus: Option<(List, usize)>,
}

impl KeyboardState {
    fn match_choice_char(&mut self, editor: &mut Editor, locale: &LocaleService, ch: char) -> bool {
        let last = self.choice_typed_at.replace(std::time::Instant::now());
        let prefix = &mut self.choice_prefix;
        if last.is_none_or(|t| t.elapsed().as_secs_f64() >= 1.0) {
            prefix.clear();
        }
        prefix.push(ch);
        if editor.find_choice(locale, prefix, false) {
            return true;
        }
        prefix.pop();
        prefix.chars().eq([ch]) && editor.find_choice(locale, prefix, true)
    }
}

impl SettingsView {
    fn priority_focus_for(&self, rect: Option<crate::canvas::Rect>) -> Option<(List, usize)> {
        rect.and_then(|r| match self.focus_hit(r) {
            Some(Action::Priority(list @ (List::Controls | List::Tabs), slot)) => {
                Some((list, slot))
            }
            _ => None,
        })
    }

    fn focused_choice(&self, editor: &Editor) -> Option<Choice> {
        if let Some(popup) = editor.input.dropdown {
            return Some(popup.kind);
        }
        if editor.input.search || editor.input.entry.is_some() {
            return None;
        }
        let [x, y, w, h] = editor.input.keyboard_focus?;
        match self.hit((x + w / 2.0, y + h / 2.0))? {
            (_, Action::Dropdown(kind)) => Some(kind),
            _ => None,
        }
    }
}

pub(super) struct FocusControls<'a> {
    editor: &'a mut Editor,
    view: &'a mut SettingsView,
    keyboard: &'a mut KeyboardState,
    probe: bool,
}

impl FocusControls<'_> {
    pub(super) fn slider_key(
        &mut self,
        key: u16,
        slider: crate::settings_editor::Slider,
    ) -> Option<Effect> {
        let rtl = self.view.rtl;
        let (min, max, step) = slider.range();
        let current = slider.read(&self.editor.data);
        let large = ((max - min) / 10 / step).max(1) * step;
        let next = match key {
            VK_HOME => min,
            VK_END => max,
            VK_PRIOR => current + large,
            VK_NEXT => current - large,
            VK_LEFT if rtl => current + step,
            VK_RIGHT if rtl => current - step,
            VK_LEFT | VK_DOWN => current - step,
            VK_RIGHT | VK_UP => current + step,
            _ => return None,
        };
        let clamped = next.clamp(min, max);
        let fraction = f64::from(clamped - min) / f64::from(max - min);
        self.editor.edit(Action::Slider(slider), fraction);
        if !self.probe && (clamped != current || slider == crate::settings_editor::Slider::Volume) {
            crate::sounds::play(
                &self.editor.data,
                vnotch_core::audio::InteractionCue::Slider,
            );
        }
        Some(Effect::Preview)
    }

    fn priority_key(&mut self, key: u16, list: List, source: usize) -> Result<Option<Effect>> {
        let target = match key {
            VK_UP => source.saturating_sub(1),
            VK_DOWN => source + 1,
            _ => return Ok(None),
        };
        if !self.editor.edit(
            Action::Move {
                list,
                source,
                target,
            },
            0.0,
        ) {
            return Ok(None);
        }
        self.keyboard.priority_focus = Some((list, target));
        self.view.draw(self.editor)?;
        self.editor.input.keyboard_focus = self.view.priority_row(list, target);
        Ok(Some(Effect::Preview))
    }

    fn lyrics_group_key(&mut self, key: u16) -> Result<Option<Effect>> {
        let last = crate::settings_editor::order(&self.editor.data, List::Lyrics)
            .len()
            .saturating_sub(1);
        let target = match key {
            VK_HOME => 0,
            VK_UP => self.editor.provider.saturating_sub(1),
            VK_DOWN => (self.editor.provider + 1).min(last),
            VK_END => last,
            _ => return Ok(None),
        };
        let focused = self.view.focus_matching(
            self.editor,
            |a| matches!(a, Action::Priority(List::Lyrics, i) if i == target),
        )?;
        if focused.is_some() {
            self.editor.input.keyboard_focus = focused;
            self.editor
                .edit(Action::Priority(List::Lyrics, target), 0.0);
        }
        Ok(Some(Effect::Paint))
    }

    fn next_group_target(
        &mut self,
        rect: crate::canvas::Rect,
        forward: bool,
    ) -> Result<Option<crate::canvas::Rect>> {
        use crate::settings_editor::SWATCHES;
        let renderer = &mut *self.view;
        match renderer.focus_hit(rect) {
            Some(Action::Swatch(row, index)) => {
                let step = if forward { 1 } else { SWATCHES.len() - 1 };
                let next = (index + step) % SWATCHES.len();
                renderer.focus_matching(
                    self.editor,
                    |a| matches!(a, Action::Swatch(r, i) if r == row && i == next),
                )
            }
            Some(Action::Select(kind, index)) if self.editor.input.dropdown.is_none() => {
                let next = if forward { index.saturating_add(1) } else { index.saturating_sub(1) };
                renderer.focus_matching(self.editor, |a| matches!(a, Action::Select(k,i) if k==kind && i==next))
            }
            Some(Action::Choose(field, value)) => renderer.focus_matching(
                self.editor,
                |a| matches!(a, Action::Choose(f, v) if std::ptr::fn_addr_eq(f, field) && value != v),
            ),
            _ => Ok(None),
        }
    }

    pub(super) fn group_key(&mut self, key: u16) -> Result<Option<Effect>> {
        let Some(rect) = self.editor.input.keyboard_focus else {
            return Ok(None);
        };
        if self.view.lyrics_focused(self.editor) {
            return self.lyrics_group_key(key);
        }
        let forward = match key {
            VK_RIGHT => !self.view.rtl,
            VK_LEFT => self.view.rtl,
            VK_UP => false,
            VK_DOWN => true,
            _ => return Ok(None),
        };
        let Some(target) = self.next_group_target(rect, forward)? else {
            return Ok(None);
        };
        let Some(action @ (Action::Swatch(..) | Action::Choose(..) | Action::Select(..))) =
            self.view.focus_hit(target)
        else {
            return Ok(None);
        };
        self.editor.input.keyboard_focus = Some(target);
        Ok(Some(if self.editor.edit(action, 0.0) {
            Effect::Preview
        } else {
            Effect::Paint
        }))
    }
}

impl Interaction<'_> {
    pub(super) fn focus_controls(&mut self) -> FocusControls<'_> {
        FocusControls {
            editor: self.editor,
            view: &mut self.ui.surface.renderer,
            keyboard: &mut self.ui.keyboard,
            probe: self.probe,
        }
    }

    pub(super) fn choice_effect(&mut self, kind: Choice, changed: bool) -> Effect {
        if !changed {
            return Effect::Paint;
        }
        if kind == Choice::Language && !self.probe {
            self.ui
                .surface
                .renderer
                .begin_locale_transition(self.editor.data.language.clone());
        }
        Effect::Preview
    }

    pub(super) fn choice_character(&mut self, kind: Choice, unit: usize) -> Effect {
        let Some(ch) = super::super::keyboard_win32::decode_character(
            &mut self.ui.keyboard.high_surrogate,
            unit,
        ) else {
            return Effect::None;
        };
        if ch.is_control() || self.ui.pointer.popup_drag.is_some() {
            return Effect::None;
        }
        let closed = self.editor.input.dropdown.is_none();
        if closed {
            self.editor.edit(Action::Dropdown(kind), 0.0);
        }
        let found =
            self.ui
                .keyboard
                .match_choice_char(self.editor, &self.ui.surface.renderer.locale, ch);
        if closed {
            let changed = found
                && self
                    .editor
                    .navigate_choice(&self.ui.surface.renderer.locale, ChoiceKey::Accept);
            self.editor.input.dropdown = None;
            return self.choice_effect(kind, changed);
        }
        if found {
            Effect::Dropdown
        } else {
            Effect::None
        }
    }

    pub(super) fn choice_key(&mut self, key: u16) -> Effect {
        self.choice_key_with(key, super::super::keyboard_win32::modifiers())
    }

    pub(super) fn choice_key_with(
        &mut self,
        key: u16,
        modifiers: crate::text_field::Modifiers,
    ) -> Effect {
        let Some(popup) = self.editor.input.dropdown else {
            return Effect::None;
        };
        if self.ui.pointer.popup_drag.is_some() {
            let _ = self.pointer_input().cancel_active_drag();
        }
        let plain = !modifiers.control && !modifiers.shift;
        let command = match key {
            VK_UP if plain => ChoiceKey::Up,
            VK_DOWN if plain => ChoiceKey::Down,
            VK_HOME if plain => ChoiceKey::Home,
            VK_END if plain => ChoiceKey::End,
            VK_NEXT if plain => ChoiceKey::PageDown,
            VK_PRIOR if plain => ChoiceKey::PageUp,
            VK_RETURN | VK_SPACE | VK_F4 => ChoiceKey::Accept,
            VK_ESCAPE => {
                self.editor.input.dropdown = None;
                self.ui.keyboard.choice_typed_at = None;
                self.ui.keyboard.choice_prefix.clear();
                return Effect::Paint;
            }
            _ => return Effect::None,
        };
        self.ui.keyboard.choice_typed_at = None;
        let changed = self
            .editor
            .navigate_choice(&self.ui.surface.renderer.locale, command);
        if self.editor.input.dropdown.is_some() {
            return Effect::Dropdown;
        }
        self.choice_effect(popup.kind, changed)
    }

    pub(super) fn focus_new_target(
        &mut self,
        store: &crate::settings::Preferences,
        next: Option<crate::canvas::Rect>,
    ) {
        self.editor.input.search = false;
        self.editor.reset_query_cursor();
        self.editor.input.entry = None;
        if let Some(rect) = next
            && let Some(action) = self.ui.surface.renderer.focus_hit(rect)
        {
            if let Some(key) = self
                .ui
                .surface
                .renderer
                .setting_badge_for_action(rect, action)
            {
                self.dismiss_setting_badge(store, key);
            }
            if matches!(
                action,
                Action::Search
                    | Action::Focus(_)
                    | Action::Number(_)
                    | Action::Input(_)
                    | Action::Priority(List::Lyrics, _)
            ) {
                self.editor.edit(action, 0.0);
            }
        }
        self.text().sync_caret_timer(true);
    }

    pub(super) fn dismiss_setting_badge(
        &mut self,
        store: &crate::settings::Preferences,
        key: &'static str,
    ) -> bool {
        if !self.editor.notices.unseen_settings.contains(key) {
            return false;
        }
        if !self.probe
            && let Err(error) = store.dismiss_setting(key)
        {
            crate::media::report(format_args!("Dismissing setting badge: {error}"));
            return false;
        }
        self.editor.notices.unseen_settings.remove(key)
    }

    pub(super) fn dropdown_arrow_key(&mut self, kind: Choice, key: u16) -> Effect {
        let direction = match key {
            VK_LEFT if self.ui.surface.renderer.rtl => VK_DOWN,
            VK_RIGHT if self.ui.surface.renderer.rtl => VK_UP,
            VK_LEFT => VK_UP,
            VK_RIGHT => VK_DOWN,
            _ => key,
        };
        self.editor.edit(Action::Dropdown(kind), 0.0);
        self.choice_key_with(direction, crate::text_field::Modifiers::default());
        self.choice_key_with(VK_RETURN, crate::text_field::Modifiers::default())
    }

    pub(super) fn handle_focus_loss(&mut self) -> Effect {
        self.ui.timers.window_focused = false;
        self.ui.surface.renderer.set_shadow_hold(false);
        self.ui.keyboard.choice_typed_at = None;
        self.ui.keyboard.choice_prefix.clear();
        self.ui.pointer.click_streak = ClickStreak::default();
        let caret_changed = self.ui.surface.renderer.caret_visible
            && (self.editor.input.entry.is_some() || self.editor.input.search);
        self.text().sync_caret_timer(false);
        let had_popup = self.editor.input.dropdown.take().is_some();
        let was_recording = self.editor.input.recording.take().is_some();
        let had_press = self.ui.pointer.pressed.take().is_some()
            | self.ui.pointer.pressed_history.take().is_some();
        let control_press = self.ui.surface.renderer.cancel_control_press();
        let history_press = self.ui.surface.renderer.history_pointer(None, None);
        let drag = self.pointer_input().cancel_active_drag();
        if had_press {
            // SAFETY: Release mouse capture owned by this dialog when window loses focus.
            unsafe {
                if GetCapture() == self.hwnd {
                    ReleaseCapture();
                }
            }
        }
        if let Some(effect) = drag {
            return effect;
        }
        if caret_changed || had_popup || control_press || history_press || was_recording {
            Effect::Paint
        } else {
            Effect::None
        }
    }

    pub(super) fn handle_escape(&mut self) -> Result<Effect> {
        if let Some(effect) = self.pointer_input().cancel_active_drag() {
            return Ok(effect);
        }
        if self.editor.input.dropdown.take().is_some() {
            self.ui.keyboard.choice_typed_at = None;
            self.ui.keyboard.choice_prefix.clear();
            return Ok(Effect::Paint);
        }
        if self.ui.surface.renderer.history_open() {
            if !self.editor.input.search {
                return Ok(self.history().activate_history(HistoryHit::Back));
            }
            if !self.editor.search_input().is_empty() {
                return self.text().clear_search();
            }
            self.editor.input.search = false;
            self.editor.reset_query_cursor();
            self.editor.input.keyboard_focus = None;
            self.text().sync_caret_timer(false);
            return Ok(Effect::Paint);
        }
        if !self.editor.search_input().is_empty() && self.editor.input.entry.is_none() {
            return self.text().clear_search();
        }
        if self.editor.cancel_entry_edit() {
            self.editor.input.keyboard_focus = None;
            self.ui.keyboard.priority_focus = None;
            self.text().sync_caret_timer(false);
            return Ok(Effect::Paint);
        }
        Ok(Effect::Close)
    }
}

impl DialogKeys<'_> {
    pub(super) fn flush_pending_search(
        &mut self,
        store: &crate::settings::Preferences,
    ) -> Result<()> {
        if self.input.editor.input.pending_query.is_some() {
            self.input.text().stop_search_timer();
            self.input
                .ui
                .surface
                .renderer
                .flush_search(self.input.editor)?;
            if self.input.editor.searching() {
                self.profile().load_presets(store)?;
            }
            self.painter().paint(false)?;
        }
        Ok(())
    }

    pub(super) fn tab_focus_with(
        &mut self,
        store: &crate::settings::Preferences,
        reverse: bool,
    ) -> Result<Effect> {
        self.input.ui.keyboard.choice_typed_at = None;
        self.input.ui.keyboard.choice_prefix.clear();
        if self.input.ui.pointer.popup_drag.is_some() {
            let _ = self.input.pointer_input().cancel_active_drag();
        }
        self.flush_pending_search(store)?;
        self.input.ui.keyboard.high_surrogate = None;
        let committed = self.input.editor.finish_input();
        let next = self
            .input
            .ui
            .surface
            .renderer
            .next_focus(self.input.editor, reverse)?;
        self.input.editor.input.keyboard_focus = next;
        self.input.ui.keyboard.history_focus = false;
        self.input.ui.keyboard.priority_focus =
            self.input.ui.surface.renderer.priority_focus_for(next);
        self.input.focus_new_target(store, next);
        if next.is_none()
            && self
                .input
                .ui
                .surface
                .renderer
                .history_focused_hit()
                .is_some()
        {
            self.input.history().announce_history();
        }
        Ok(if committed {
            Effect::Preview
        } else {
            Effect::Paint
        })
    }

    pub(super) fn focus_key(
        &mut self,
        key: u16,
        store: &crate::settings::Preferences,
    ) -> Result<Option<Effect>> {
        self.focus_key_with(key, store, super::super::keyboard_win32::modifiers())
    }

    pub(super) fn focus_key_with(
        &mut self,
        key: u16,
        store: &crate::settings::Preferences,
        modifiers: crate::text_field::Modifiers,
    ) -> Result<Option<Effect>> {
        if key == VK_TAB {
            return self.tab_focus_with(store, modifiers.shift).map(Some);
        }
        if matches!(key, VK_SPACE | VK_RETURN)
            && let Some(hit) = self.input.ui.surface.renderer.history_focused_hit()
        {
            return Ok(Some(self.input.history().activate_history(hit)));
        }
        if self.input.editor.input.search || self.input.editor.input.entry.is_some() {
            return self
                .input
                .text()
                .text_key_with(key, (modifiers.control, modifiers.shift));
        }
        if (modifiers.control || modifiers.shift)
            && matches!(
                key,
                VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END | VK_PRIOR | VK_NEXT
            )
        {
            return Ok(None);
        }
        if matches!(key, VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END)
            && let Some(effect) = self.input.focus_controls().group_key(key)?
        {
            return Ok(Some(effect));
        }
        if let Some((list, source)) = self.input.ui.keyboard.priority_focus
            && matches!(key, VK_UP | VK_DOWN)
        {
            return self.input.focus_controls().priority_key(key, list, source);
        }
        self.focus_control_key(key, store)
    }

    pub(super) fn focus_control_key(
        &mut self,
        key: u16,
        store: &crate::settings::Preferences,
    ) -> Result<Option<Effect>> {
        let Some(rect) = self.input.editor.input.keyboard_focus else {
            return Ok(None);
        };
        match self.input.ui.surface.renderer.focus_hit(rect) {
            Some(Action::Dropdown(kind))
                if matches!(key, VK_UP | VK_DOWN | VK_HOME | VK_END | VK_LEFT | VK_RIGHT) =>
            {
                Ok(Some(self.input.dropdown_arrow_key(kind, key)))
            }
            Some(Action::Dropdown(_)) if matches!(key, VK_F4 | VK_SPACE | VK_RETURN) => {
                self.input
                    .ui
                    .surface
                    .renderer
                    .set_dropdown_from_keyboard(true);
                self.page()
                    .activate((rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0), store)
                    .map(Some)
            }
            Some(Action::Slider(slider)) => Ok(self.input.focus_controls().slider_key(key, slider)),
            Some(Action::Priority(list @ (List::Controls | List::Tabs), source))
                if matches!(key, VK_UP | VK_DOWN) =>
            {
                self.input.focus_controls().priority_key(key, list, source)
            }
            Some(Action::Search | Action::Focus(_) | Action::Number(_) | Action::Input(_))
            | None => Ok(None),
            Some(_) if matches!(key, VK_SPACE | VK_RETURN) => self
                .page()
                .activate((rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0), store)
                .map(Some),
            Some(_) => Ok(None),
        }
    }

    fn record_key(&mut self, msg: &MSG, store: &crate::settings::Preferences) -> Result<Effect> {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MOD_ALT, MOD_SHIFT};
        let key = u16::try_from(msg.wParam)?;
        if msg.lParam & (1 << 30) != 0 || crate::tray_hotkey::is_modifier(key) {
            return Ok(Effect::None);
        }
        let mut modifiers = super::super::keyboard_win32::hotkey_modifiers();
        if msg.lParam & (1 << 29) != 0 {
            modifiers |= MOD_ALT;
        }
        if key == VK_TAB && matches!(modifiers, 0 | MOD_SHIFT) {
            return self.tab_focus_with(store, modifiers != 0);
        }
        Ok(Effect::RecordHotkey(modifiers, u32::from(key)))
    }

    pub(super) fn key_event(
        &mut self,
        msg: &MSG,
        store: &crate::settings::Preferences,
    ) -> Result<Effect> {
        use windows_sys::Win32::UI::WindowsAndMessaging::WM_SYSKEYDOWN;
        if self.input.editor.input.recording.is_some() {
            return self.record_key(msg, store);
        }
        match msg.message {
            WM_SYSKEYDOWN
                if msg.lParam & (1 << 29) != 0
                    && matches!(u16::try_from(msg.wParam)?, VK_UP | VK_DOWN)
                    && !self.input.ui.keyboard.composing
                    && self
                        .input
                        .ui
                        .surface
                        .renderer
                        .focused_choice(self.input.editor)
                        .is_some() =>
            {
                if self.input.editor.input.dropdown.is_some() {
                    return Ok(self.input.choice_key(VK_F4));
                }
                return Ok(self.focus_key(VK_F4, store)?.unwrap_or(Effect::None));
            }
            WM_SYSKEYDOWN
                if msg.lParam & (1 << 29) != 0
                    && matches!(u16::try_from(msg.wParam)?, VK_UP | VK_DOWN)
                    && self
                        .input
                        .ui
                        .surface
                        .renderer
                        .lyrics_focused(self.input.editor) =>
            {
                Ok(self.move_provider(msg))
            }
            _ => self.handle_keydown(msg, store),
        }
    }

    fn handle_keydown(
        &mut self,
        msg: &MSG,
        store: &crate::settings::Preferences,
    ) -> Result<Effect> {
        match msg.message {
            WM_KEYDOWN if self.input.ui.keyboard.composing => {
                // SAFETY: Translate and dispatch so IMM32/TSF processes composition keys.
                unsafe {
                    TranslateMessage(msg);
                    DispatchMessageW(msg);
                }
                Ok(Effect::None)
            }
            WM_KEYDOWN
                if (self.input.editor.input.dropdown.is_none()
                    || msg.wParam == usize::from(VK_TAB))
                    && let Some(effect) = self.focus_key(u16::try_from(msg.wParam)?, store)? =>
            {
                Ok(effect)
            }
            WM_KEYDOWN
                if self.input.ui.surface.renderer.history_open()
                    && !self.input.editor.input.search
                    && self.input.editor.input.keyboard_focus.is_none()
                    && matches!(
                        u16::try_from(msg.wParam)?,
                        VK_UP | VK_DOWN | VK_HOME | VK_END
                    ) =>
            {
                Ok(self.input.history().history_nav_key(
                    u16::try_from(msg.wParam)?,
                    super::super::keyboard_win32::modifiers(),
                ))
            }
            WM_KEYDOWN if self.input.editor.input.dropdown.is_some() => self.dropdown_key(msg),
            _ => Ok(Dialog::forward_message(msg)),
        }
    }

    fn dropdown_key(&mut self, msg: &MSG) -> Result<Effect> {
        let effect = self.input.choice_key(u16::try_from(msg.wParam)?);
        if matches!(effect, Effect::None) {
            // SAFETY: Preserve the active keyboard layout and dead keys for TextSearch.
            unsafe { TranslateMessage(msg) };
        }
        Ok(effect)
    }

    fn move_provider(&mut self, msg: &MSG) -> Effect {
        let source = self.input.editor.provider;
        let target = if msg.wParam == usize::from(VK_UP) {
            source.saturating_sub(1)
        } else {
            source + 1
        };
        if self.input.editor.edit(
            Action::Move {
                list: List::Lyrics,
                source,
                target,
            },
            0.0,
        ) {
            self.input.editor.input.keyboard_focus =
                self.input.ui.surface.renderer.lyrics_row(target);
            return Effect::Preview;
        }
        Effect::None
    }

    pub(super) fn character_event(&mut self, msg: &MSG) -> Result<Effect> {
        if self.input.editor.input.recording.is_some() {
            return Ok(Effect::None);
        }
        match msg.wParam {
            _ if self.input.ui.keyboard.composing && (msg.wParam < 32 || msg.wParam == 127) => {
                Ok(Effect::None)
            }
            27 => self.input.handle_escape(),
            _ if !self.input.ui.keyboard.composing
                && msg.wParam >= 32
                && let Some(kind) = self
                    .input
                    .ui
                    .surface
                    .renderer
                    .focused_choice(self.input.editor) =>
            {
                Ok(self.input.choice_character(kind, msg.wParam))
            }
            _ => self.text_character(msg),
        }
    }

    fn text_character(&mut self, msg: &MSG) -> Result<Effect> {
        match msg.wParam {
            _ if (self.input.editor.input.search || self.input.editor.input.entry.is_some())
                && matches!(msg.wParam, 3 | 24) =>
            {
                self.input.text().apply_cut_or_copy(msg.wParam == 24)
            }
            _ if (self.input.editor.input.search || self.input.editor.input.entry.is_some())
                && matches!(msg.wParam, 25 | 26) =>
            {
                self.input.text().apply_undo_redo(msg.wParam == 25)
            }
            _ if self.input.editor.input.entry.is_some() && msg.wParam == 127 => {
                Ok(self.input.text().delete_entry(QueryMove::Left, true))
            }
            _ if self.input.editor.input.search && msg.wParam == 127 => {
                if self.input.editor.selected_query().is_empty() {
                    self.input.editor.move_query(QueryMove::Left, (true, true));
                }
                self.input.text().edit_search("\u{8}")
            }
            22 if !self.input.probe
                && (self.input.editor.input.search || self.input.editor.input.entry.is_some()) =>
            {
                self.input.text().apply_paste()
            }
            _ => self.history_character(msg),
        }
    }

    fn history_character(&mut self, msg: &MSG) -> Result<Effect> {
        match msg.wParam {
            _ if self.input.ui.keyboard.history_focus
                && !self.input.ui.keyboard.composing
                && matches!(msg.wParam, 13 | 32)
                && !self.input.ui.surface.renderer.history_open() =>
            {
                return Ok(self.page().open_history());
            }
            _ if self.input.ui.surface.renderer.history_open()
                && !self.input.editor.input.search =>
            {
                if !self.input.ui.keyboard.composing
                    && matches!(msg.wParam, 13 | 32)
                    && let Some(hit) = self.input.ui.surface.renderer.history_focused_hit()
                {
                    return Ok(self.input.history().activate_history(hit));
                }
                return Ok(Effect::None);
            }
            _ => {
                if let Some(ch) = super::super::keyboard_win32::decode_character(
                    &mut self.input.ui.keyboard.high_surrogate,
                    msg.wParam,
                ) {
                    self.input.text().sync_caret_timer(true);
                    if self.input.editor.input.search {
                        return self.input.text().edit_search(ch.encode_utf8(&mut [0; 4]));
                    }
                    if self.input.editor.character(ch) {
                        return Ok(Effect::Preview);
                    }
                }
            }
        }
        Ok(Effect::Paint)
    }
}
