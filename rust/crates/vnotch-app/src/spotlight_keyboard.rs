use super::super::clipboard_win32;
use super::Conversation;
use super::KeyboardFocus;
use super::SearchSession;
use super::SpotlightKeys;
use super::WindowSession;
use super::search::Action;
use super::view::Model;
use super::{ai, chat_view};
use crate::Result;
use vnotch_rust::events::ShellEvent;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_1, VK_9, VK_A, VK_APPS, VK_BACK, VK_C, VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE,
    VK_F10, VK_HOME, VK_INSERT, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT,
    VK_SPACE, VK_TAB, VK_UP,
};

impl Model {
    fn search_nav_step(key: u16, (ctrl, shift): (bool, bool)) -> Option<i32> {
        if key == VK_TAB && shift && !ctrl {
            return Some(-1);
        }
        match key {
            VK_UP => Some(-1),
            VK_DOWN => Some(1),
            VK_NEXT => Some(4),
            VK_PRIOR => Some(-4),
            _ => None,
        }
    }

    fn enter_action((ctrl, shift): (bool, bool)) -> Action {
        if ctrl && shift {
            Action::Elevate
        } else if ctrl {
            Action::Reveal
        } else {
            Action::Open
        }
    }

    fn select_quick_slot(&mut self, key: u16, now: f64) -> bool {
        let i = usize::from(key - VK_1);
        if i < self.search.rows.len() && self.search.ready() {
            self.search.select(i, true, now);
            return true;
        }
        false
    }

    fn move_chat_focus(&mut self, key: u16, shift: bool) -> usize {
        let stops = self.chat_tab_stops();
        let count = stops.len();
        let old = stops
            .iter()
            .position(|i| *i == self.index)
            .unwrap_or(count - 1);
        let index = stops[(old + if key == VK_UP || shift { count - 1 } else { 1 }) % count];
        self.index = index;
        self.transcript_sel = None;
        self.reveal_chat_row(index);
        index
    }
}

impl KeyboardFocus<'_> {
    pub(super) fn ai_transcript_key(
        &mut self,
        key: u16,
        (ctrl, shift): (bool, bool),
    ) -> Result<()> {
        if matches!(
            key,
            VK_A | VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END | VK_PRIOR | VK_NEXT
        ) && let Some(surface) = &mut self.frame.surface
            && let Some(selection) = chat_view::transcript_step(
                self.model,
                &mut surface.renderer.font,
                (key, ctrl, shift),
            )?
        {
            self.model.select_transcript(selection);
            self.model.sync_chat_edges(super::elapsed_ms(self.epoch));
        }
        Ok(())
    }

    pub(super) fn ai_focus(&mut self, key: u16, shift: bool) {
        let index = self.model.move_chat_focus(key, shift);
        let now = super::elapsed_ms(self.epoch);
        if index == usize::MAX {
            self.model.blink_at = now;
        }
        self.model.sync_chat_motion(now);
        self.model.sync_chat_edges(now);
    }

    pub(super) fn menu(&mut self) {
        self.model.show_menu(super::elapsed_ms(self.epoch));
    }

    pub(super) fn close_providers(&mut self) {
        if let Some(menu) = self.model.provider_menu.take() {
            if menu.liquid && !self.model.reduced {
                let alpha = menu.motion.opacity;
                self.model.closing_provider = Some((menu, super::elapsed_ms(self.epoch), alpha));
            }
            self.host.release_capture();
            self.model.hover = None;
            let dur = if self.model.reduced { 0. } else { 180. };
            self.model
                .chat_motion
                .chevron
                .set(0., super::elapsed_ms(self.epoch), dur);
            self.model.index = self
                .ai
                .buttons
                .iter()
                .position(|action| *action == ai::Button::Providers)
                .unwrap_or(usize::MAX);
        }
    }

    pub(super) fn can_open_menu(&self) -> bool {
        let (selection_start, selection_end) = self.host.selection();
        let search = &self.model.search;
        selection_start == selection_end
            && selection_end >= search.query.encode_utf16().count()
            && search.current().is_some()
    }

    pub(super) fn is_menu_trigger(&self, key: u16, (ctrl, shift): (bool, bool)) -> bool {
        key == VK_APPS
            || (key == VK_F10 && shift && !ctrl)
            || (key == VK_RIGHT && !ctrl && !shift && self.can_open_menu())
    }
}

impl WindowSession<'_> {
    pub(super) fn escape(&mut self) -> Result<()> {
        if !self.shell.visibility.open || self.launch.dialog {
            return Ok(());
        }
        if self
            .scene
            .model
            .dismiss_context(super::elapsed_ms(self.epoch))
        {
            self.shell.host.release_capture();
        } else if self.scene.model.provider_menu.is_some() {
            self.conversation().keyboard_focus().close_providers();
        } else if self.scene.model.menu_open() {
            self.scene.model.close_menu(super::elapsed_ms(self.epoch));
        } else if !self.scene.model.ai
            && !self.scene.model.search.query.is_empty()
            && !self.shell.visibility.closing
        {
            self.shell.host.set("", false);
            self.search_session().query()?;
        } else if self.shell.visibility.closing {
            return self.park();
        } else {
            return self.hide(false);
        }
        Ok(())
    }

    pub(super) fn keys(&mut self) -> Result<()> {
        let mut events = Vec::new();
        self.shell.host.keys.drain_into(&mut events, 64);
        for event in events {
            match event {
                ShellEvent::SpotlightKeyAction { action: 2 } => self.toggle()?,
                ShellEvent::SpotlightKeyAction { action: 3 } if !self.shell.host.composing() => {
                    self.escape()?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

impl SpotlightKeys<'_> {
    pub(super) fn menu_key(&mut self, key: u16, shift: bool) -> bool {
        let now = super::elapsed_ms(self.input.epoch);
        let count = self.input.model.menu.len();
        let index = self.input.model.index;
        match key {
            VK_UP | VK_TAB if shift || key == VK_UP => {
                self.input
                    .model
                    .select_action((index + count - 1) % count, now);
            }
            VK_DOWN | VK_TAB => self.input.model.select_action((index + 1) % count, now),
            VK_ESCAPE | VK_LEFT => self.input.model.close_menu(now),
            VK_SPACE | VK_RETURN => {
                let action = self.input.model.menu[index];
                self.command = Some(super::InputCommand::Activate(action));
            }
            _ => return false,
        }
        true
    }

    pub(super) fn provider_key(&mut self, key: u16, (shift, repeat): (bool, bool)) -> Result<bool> {
        let now = super::elapsed_ms(self.input.epoch);
        let reduced = self.input.model.reduced;
        let Some(menu) = &mut self.input.model.provider_menu else {
            return Ok(false);
        };
        match key {
            VK_UP | VK_DOWN | VK_TAB => {
                let delta = if key == VK_UP || shift && key == VK_TAB {
                    -1
                } else {
                    1
                };
                menu.step_at(delta, now, reduced);
            }
            VK_RETURN | VK_SPACE if !repeat => {
                if let Some(provider) = menu.focus {
                    self.input.choose_provider(provider)?;
                }
            }
            VK_ESCAPE | VK_LEFT => self.input.keyboard_focus().close_providers(),
            _ => {}
        }
        Ok(true)
    }

    pub(super) fn ai_control_key(
        &mut self,
        key: u16,
        (ctrl, shift, repeat): (bool, bool, bool),
    ) -> Result<bool> {
        let index = self.input.model.index;
        let in_input = index == usize::MAX;
        match key {
            VK_UP | VK_DOWN if !in_input && !ctrl && !shift => {
                self.input.keyboard_focus().ai_focus(key, false);
            }
            VK_SPACE | VK_RETURN if !in_input && !ctrl && !shift => {
                if !repeat {
                    self.input.ai_action(index)?;
                }
            }
            VK_RETURN if !ctrl && !shift => {
                if !repeat
                    && self
                        .input
                        .chat
                        .ai
                        .send(self.input.settings, &self.input.model.search.query)?
                {
                    self.input.chat.ai_memory.clear();
                    self.input.model.scroll = usize::MAX;
                    self.input.shell.host.set("", false);
                    self.input.search_session().query()?;
                }
            }
            VK_A if ctrl && !shift && in_input => {
                self.input.shell.host.select_all();
                self.input.model.selection = self.input.shell.host.selection();
            }
            _ => return Ok(!in_input),
        }
        Ok(true)
    }

    pub(super) fn ai_key(
        &mut self,
        key: u16,
        (ctrl, shift, repeat): (bool, bool, bool),
    ) -> Result<bool> {
        let index = self.input.model.index;
        let in_input = index == usize::MAX;
        if key == VK_TAB {
            if !ctrl {
                self.input.keyboard_focus().ai_focus(key, shift);
            }
            return Ok(true);
        }
        if matches!(key, VK_C | VK_INSERT) && ctrl && !shift {
            if let Some(text) = chat_view::extract_selection(self.input.model) {
                clipboard_win32::copy_text(self.input.shell.host.hwnd, &text)?;
                return Ok(true);
            }
            return Ok(!in_input);
        }
        if self
            .input
            .model
            .panel
            .get(index)
            .is_some_and(chat_view::Entry::selectable)
        {
            self.input
                .keyboard_focus()
                .ai_transcript_key(key, (ctrl, shift))?;
            return Ok(true);
        }
        self.ai_control_key(key, (ctrl, shift, repeat))
    }

    pub(super) fn search_key(
        &mut self,
        key: u16,
        (ctrl, shift, repeat): (bool, bool, bool),
    ) -> Result<bool> {
        let now = super::elapsed_ms(self.input.epoch);
        if let Some(delta) = Model::search_nav_step(key, (ctrl, shift)) {
            self.input.model.search.navigate(delta, now);
            return Ok(true);
        }
        match key {
            VK_TAB if !shift && !ctrl => {
                if !repeat {
                    self.input.toggle_ai()?;
                }
            }
            _ if self
                .input
                .keyboard_focus()
                .is_menu_trigger(key, (ctrl, shift)) =>
            {
                if !repeat && !self.input.model.menu_open() {
                    self.input.keyboard_focus().menu();
                }
            }
            _ => return Ok(self.search_shortcut(key, (ctrl, shift, repeat), now)),
        }
        Ok(true)
    }

    fn search_shortcut(
        &mut self,
        key: u16,
        (ctrl, shift, repeat): (bool, bool, bool),
        now: f64,
    ) -> bool {
        match key {
            VK_RETURN => {
                if !repeat || self.input.model.search.current().is_some() {
                    self.command = Some(super::InputCommand::Activate(Model::enter_action((
                        ctrl, shift,
                    ))));
                }
            }
            VK_C if ctrl && shift => {
                self.command = Some(super::InputCommand::Activate(Action::Copy));
            }
            VK_1..=VK_9 if ctrl && !shift => {
                if self.input.model.select_quick_slot(key, now) {
                    self.command = Some(super::InputCommand::Activate(Action::Open));
                }
            }
            VK_A if ctrl => self
                .input
                .shell
                .host
                .select(0, self.input.model.search.query.encode_utf16().count()),
            _ => return false,
        }
        true
    }

    pub(super) fn context_key(&mut self, key: u16, shift: bool) -> Result<bool> {
        let (now, reduced) = (
            super::elapsed_ms(self.input.epoch),
            self.input.model.reduced,
        );
        let Some(menu) = &mut self.input.model.context_menu else {
            return Ok(false);
        };
        match key {
            VK_UP | VK_DOWN | VK_TAB => {
                let delta = if key == VK_UP || shift && key == VK_TAB {
                    -1
                } else {
                    1
                };
                menu.step(delta, now, reduced);
            }
            VK_RETURN | VK_SPACE => {
                if let Some(idx) = menu.focus {
                    let action = menu.items[idx].action;
                    self.input.search_session().run_context_action(action)?;
                }
            }
            VK_ESCAPE => {
                self.input.model.dismiss_context(now);
            }
            _ => {}
        }
        Ok(true)
    }

    pub(super) fn modal_key(
        &mut self,
        key: u16,
        (shift, repeat): (bool, bool),
    ) -> Result<Option<bool>> {
        if self.input.model.context_menu.is_some() {
            return Ok(Some(self.context_key(key, shift)?));
        }
        if self.input.model.provider_menu.is_some() {
            return Ok(Some(self.provider_key(key, (shift, repeat))?));
        }
        if self.input.model.menu_open() {
            return Ok(Some(self.menu_key(key, shift)));
        }
        Ok(None)
    }

    pub(super) fn key(&mut self, key: u16, repeat: bool) -> Result<bool> {
        // SAFETY: The key states are for the current UI message queue.
        let (ctrl, shift) = unsafe {
            (
                GetKeyState(VK_CONTROL.into()) < 0,
                GetKeyState(VK_SHIFT.into()) < 0,
            )
        };
        if ctrl && key == VK_TAB {
            return Ok(true);
        }
        if let Some(done) = self.modal_key(key, (shift, repeat))? {
            return Ok(done);
        }
        if key == VK_ESCAPE {
            self.command = Some(super::InputCommand::Escape);
            return Ok(true);
        }
        let in_input = !self.input.model.ai || self.input.model.index == usize::MAX;
        if key == VK_BACK && ctrl && !shift && in_input {
            self.input.shell.host.delete_prev_word();
            self.input.search_session().query()?;
            return Ok(true);
        }
        if key == VK_TAB && !ctrl && !shift && self.input.model.index == usize::MAX {
            if !repeat {
                self.input.toggle_ai()?;
            }
            return Ok(true);
        }
        if self.input.model.ai {
            return self.ai_key(key, (ctrl, shift, repeat));
        }
        self.search_key(key, (ctrl, shift, repeat))
    }
}

impl Conversation<'_> {
    pub(super) fn choose_provider(
        &mut self,
        provider: vnotch_core::spotlight::AiProvider,
    ) -> Result<()> {
        self.keyboard_focus().close_providers();
        if self.chat.ai.select_provider(self.settings, provider)? {
            self.chat_actions().clear_transcript_interaction();
            self.chat.ai_memory.clear();
            self.model.scroll = 0;
            self.model.chat_copied = None;
            self.chat_actions().restore_draft();
            self.search_session().query()?;
        }
        self.model.index = usize::MAX;
        Ok(())
    }
}

impl SearchSession<'_> {
    pub(super) fn composition(&mut self) -> Result<()> {
        let active = self.shell.host.composing();
        self.shell
            .host
            .configure(self.settings.enable_spotlight.then_some(!active))?;
        if !active && self.model.search.query != self.shell.host.read().0 {
            self.query()?;
        }
        Ok(())
    }
}
