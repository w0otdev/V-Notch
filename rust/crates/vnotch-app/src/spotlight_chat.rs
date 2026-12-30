use super::super::clipboard_win32;
use super::Conversation;
use super::FrameUpdate;
use super::pointer::UI_TRANSCRIPT_DRAG;
use super::view::Model;
use super::{ai, chat_view, solid_icons};
use crate::Result;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

#[derive(Default)]
pub(super) struct AiMemory {
    pub(super) released: bool,
    pub(super) timer: bool,
    pub(super) scroll: Option<usize>,
}

impl AiMemory {
    pub(super) fn clear(&mut self) {
        self.scroll = None;
        self.released = false;
    }

    pub(super) fn schedule(&mut self, hwnd: HWND, open: bool, ai: &ai::Chat) {
        if open || ai.messages.is_empty() || self.released {
            return;
        }
        // SAFETY: Timer 2 is a private one-shot timer scoped to this owned HWND.
        if unsafe { SetTimer(hwnd, AI_MEMORY_TIMER, AI_MEMORY_MS, None) } != 0 {
            self.timer = true;
        }
    }

    pub(super) fn cancel(&mut self, hwnd: HWND) {
        if self.timer {
            // SAFETY: Timer 2 belongs to this owned HWND on the UI thread.
            unsafe { KillTimer(hwnd, AI_MEMORY_TIMER) };
            self.timer = false;
        }
    }

    pub(super) fn release_hidden(
        &mut self,
        hwnd: HWND,
        open: bool,
        (ai, model): (&mut ai::Chat, &mut Model),
    ) {
        self.cancel(hwnd);
        if open || ai.running() || self.released || ai.messages.is_empty() {
            return;
        }
        self.released = true;
        model.panel.clear();
        model.panel.shrink_to_fit();
        ai.release_transcript_cache();
    }
}

pub(super) const AI_MEMORY_TIMER: usize = 2;
const AI_MEMORY_MS: u32 = 30_000;

impl Model {
    fn reset_mode_state(&mut self, prev_icon: solid_icons::MorphIcon, now: f64) {
        self.hover = None;
        self.chat_press = None;
        self.chat_copied = None;
        self.context_menu = None;
        self.collapse = None;
        self.result_hover.clear();
        self.chat_motion.clear();
        self.mode_from = Some(prev_icon);
        self.mode_morph_at = (!self.reduced).then_some(now);
        self.mode_switch_at = (!self.reduced).then_some(now);
        self.ai_glow.set((self.ai, self.reduced), now);
        self.index = usize::MAX;
        self.scroll = 0;
        self.reveal_at = None;
        self.sync_esc_badge(now);
    }

    pub(super) fn select_transcript(&mut self, selection: chat_view::TranscriptSel) {
        self.transcript_sel = Some(selection);
        if let Some(msg) = self
            .panel
            .get(selection.caret.entry)
            .and_then(|e| e.msg_index)
            && let Some(first) = self
                .panel
                .iter()
                .position(|e| e.msg_index == Some(msg) && e.selectable())
        {
            self.index = first;
        }
        self.reveal_chat_row(selection.caret.entry);
    }
}

pub(super) struct ChatActions<'a> {
    ai: &'a mut ai::Chat,
    ai_memory: &'a mut AiMemory,
    model: &'a mut Model,
    pointer: &'a mut super::PointerState,
    settings: &'a super::NotchSettings,
    host: &'a super::Host,
    epoch: std::time::Instant,
}

impl ChatActions<'_> {
    pub(super) fn clear_transcript_interaction(&mut self) {
        self.model.transcript_sel = None;
        if self.pointer.flags & UI_TRANSCRIPT_DRAG != 0 {
            self.pointer.flags &= !UI_TRANSCRIPT_DRAG;
            self.host.release_capture();
        }
    }

    pub(super) fn restore_draft(&self) {
        if self.model.ai && !self.ai.draft.is_empty() && self.host.read().0.is_empty() {
            self.host.set(&self.ai.draft, false);
        }
    }

    fn stop_reply(&mut self, request: u64) -> Result<()> {
        if self.ai.active_request() == Some(request) {
            self.ai.cancel()?;
        }
        Ok(())
    }

    pub(super) fn open_or_reset_chat(&mut self, id: Option<&str>) -> Result<()> {
        self.clear_transcript_interaction();
        self.ai_memory.clear();
        if let Some(chat_id) = id {
            self.ai.request_load(chat_id, 0)?;
        } else {
            self.ai.new_chat(self.settings)?;
            self.host.set("", false);
        }
        Ok(())
    }

    fn copy_chat_conversation(&mut self) -> Result<()> {
        if let Some(text) = self.ai.request_conversation()? {
            self.copy_chat_text(&text)?;
        }
        Ok(())
    }

    fn copy_chat_text(&mut self, text: &str) -> Result<()> {
        clipboard_win32::copy_text(self.host.hwnd, text)?;
        self.ai.set_status("spotlight.ai.copied");
        Ok(())
    }

    fn copy_chat_message(&mut self, global: usize) -> Result<()> {
        if let Some(text) = self.ai.message_content(global) {
            clipboard_win32::copy_text(self.host.hwnd, text)?;
            self.model.chat_copied = Some((global, super::elapsed_ms(self.epoch) + 1800.));
        }
        Ok(())
    }

    pub(super) fn delete_chat(&mut self, id: &str) -> Result<()> {
        self.ai_memory.scroll = None;
        let selected = self.ai.id == id;
        self.ai.request_delete(id)?;
        if selected {
            self.host.set("", false);
            self.model.search.query.clear();
        }
        Ok(())
    }

    fn activate_chat(&mut self, button: ai::Button) -> Result<()> {
        use ai::Button;
        if matches!(
            button,
            Button::CloseHistory | Button::History(_) | Button::Delete(_)
        ) {
            self.clear_transcript_interaction();
        }
        match button {
            Button::CloseHistory => self.ai.close_history(),
            Button::RefreshBalance => self.ai.refresh_balance(self.settings)?,
            Button::Providers => {
                self.model.provider_menu =
                    Some(ai::ProviderMenu::new(self.settings, self.model.brand));
            }
            Button::Stop(request) => self.stop_reply(request)?,
            Button::New => self.open_or_reset_chat(None)?,
            Button::Copy => self.copy_chat_conversation()?,
            Button::CopyMessage(global) => self.copy_chat_message(global)?,
            Button::History(start) => self.ai.request_history(start)?,
            Button::Load(id) => self.open_or_reset_chat(Some(&id))?,
            Button::Older(before) => self.ai.older(before)?,
            Button::Latest => {
                self.ai.invalidate_history_requests();
                self.ai.latest();
            }
            Button::Delete(id) => self.delete_chat(&id)?,
            Button::Prompt(value) => self.host.set(&value, false),
            Button::Back | Button::None => {}
        }
        Ok(())
    }
}

impl Conversation<'_> {
    pub(super) fn chat_actions(&mut self) -> ChatActions<'_> {
        ChatActions {
            ai: &mut self.chat.ai,
            ai_memory: &mut self.chat.ai_memory,
            model: self.model,
            pointer: self.pointer,
            settings: self.settings,
            host: &self.shell.host,
            epoch: self.epoch,
        }
    }

    pub(super) fn reset_ai_chat(&mut self) {
        self.launch.restore = None;
        self.chat.ai_memory.clear();
        self.chat_actions().clear_transcript_interaction();
        self.model.chat_press = None;
        self.model.chat_copied = None;
        self.model.prompt_reveal_at = None;
        self.model.chat_motion.clear();
        self.model.panel.clear();
        if self.model.ai {
            self.shell.host.set("", false);
            self.model.search.query.clear();
            self.model.index = usize::MAX;
            self.model.scroll = 0;
        }
    }

    pub(super) fn save_ai_before_hide(&mut self, now: f64) -> Result<()> {
        self.chat.ai.invalidate_history_requests();
        self.chat.ai.cancel_balance();
        if !self.shell.host.composing() {
            (self.model.search.query, self.model.selection) = self.shell.host.read();
        }
        if !self.chat.ai.messages.is_empty() {
            self.chat.ai_memory.scroll = Some(self.model.scroll);
        }
        self.chat.ai.draft.clone_from(&self.model.search.query);
        self.model.index = usize::MAX;
        self.chat
            .ai
            .advance_reply(now, self.settings.spotlight_ai_words_per_second, true)?;
        self.chat.ai.save()
    }

    pub(super) fn toggle_ai(&mut self) -> Result<()> {
        let prev_icon = if self.model.ai {
            solid_icons::MorphIcon::from_brand(self.model.brand)
        } else {
            solid_icons::MorphIcon::Magnifier
        };
        if self.model.ai {
            self.chat.ai.cancel_balance();
            self.chat.ai.invalidate_history_requests();
            self.model.agent = None;
            self.chat.ai.draft.clone_from(&self.model.search.query);
            self.chat.ai.cancel()?;
            self.chat_actions().restore_draft();
        } else if self.model.search.query.is_empty() {
            self.shell.host.set(&self.chat.ai.draft, false);
        }
        self.model.ai = !self.model.ai;
        let now = super::elapsed_ms(self.epoch);
        self.chat_actions().clear_transcript_interaction();
        self.pointer.wheel_remainder = 0;
        self.model.reset_mode_state(prev_icon, now);
        self.search_session().query()
    }

    pub(super) fn ai_action(&mut self, i: usize) -> Result<()> {
        let Some(button) = self.chat.ai.buttons.get(i).cloned() else {
            return Ok(());
        };
        let scroll = self.model.action_scroll(&button);
        self.model.chat_copied = None;
        self.model.hover = None;
        self.chat.ai.draft.clone_from(&self.model.search.query);
        if button == ai::Button::Back {
            return self.toggle_ai();
        }
        let is_providers = button == ai::Button::Providers;
        let is_copy = button == ai::Button::Copy;
        let is_prompt = matches!(button, ai::Button::Prompt(_));
        self.chat_actions().activate_chat(button)?;
        let now = super::elapsed_ms(self.epoch);
        if is_providers {
            let dur = if self.model.reduced { 0. } else { 180. };
            self.model.chat_motion.chevron.set(1., now, dur);
        } else if is_copy {
            self.model.chat_motion.toolbar_copied = Some(now + 1800.);
        }
        self.chat_actions().restore_draft();
        self.model.index = usize::MAX;
        self.model.scroll = scroll;
        self.search_session().query()?;
        if is_prompt && !self.model.reduced {
            self.model.prompt_reveal_at = Some(now);
        }
        Ok(())
    }

    pub(super) fn drain_chat_replies(&mut self) -> Result<()> {
        let pending = self.chat.ai.running();
        self.chat.ai.drain();
        let viewing_history = self.chat.ai.viewing_history();
        let restored = self.chat.ai.accept_restore();
        let selected_chat = viewing_history && !self.chat.ai.viewing_history();
        if let Some(text) = self.chat.ai.take_conversation()
            && self.shell.visibility.open
            && !self.shell.visibility.closing
            && self.model.ai
        {
            self.chat_actions().copy_chat_text(&text)?;
        }
        if restored {
            self.chat_actions().clear_transcript_interaction();
        }
        if (restored || pending && !self.chat.ai.running() && !self.chat.ai.draft.is_empty())
            && self.shell.visibility.open
            && !self.shell.visibility.closing
            && self.model.ai
            && (selected_chat || self.shell.host.read().0.is_empty())
        {
            self.shell.host.set(&self.chat.ai.draft, false);
            self.search_session().query()?;
        }
        Ok(())
    }
}

impl FrameUpdate<'_> {
    pub(super) fn sync_ai_panel(&mut self, now: f64) -> Result<()> {
        let had_stop = self.scene.model.stop_rect();
        let Some(surface) = &mut self.scene.frame.surface else {
            return Ok(());
        };
        let view = &mut surface.renderer;
        if let Some(menu) = &mut self.scene.model.provider_menu {
            menu.advance(now, self.scene.model.reduced);
        }
        self.scene
            .model
            .update_agent(self.chat.ai.active_request(), now);
        self.chat.ai.sync_motion_events(&mut self.scene.model, now);
        self.chat.ai.panel(
            &mut self.scene.model,
            &view.loc,
            (&mut view.font, view.scale),
        )?;
        if let Some(saved) = self.chat.ai_memory.scroll.take()
            && !self.chat.ai.messages.is_empty()
        {
            self.scene.model.scroll = saved.min(self.scene.model.max_chat_scroll());
            self.chat.ai_memory.released = false;
        }
        self.scene.model.sync_chat_motion(now);
        let clock = (now, self.scene.model.reduced);
        self.scene.model.chat_motion.sync_flows(
            &self.scene.model.panel,
            clock,
            (&mut view.font, view.scale),
        );
        self.finish_chat_motion(now, had_stop);
        Ok(())
    }

    fn finish_chat_motion(&mut self, now: f64, had_stop: Option<[f64; 4]>) {
        self.scene.model.sync_chat_edges(now);
        self.scene.model.sync_esc_badge(now);
        if self.chat.ai.take_error_shake() {
            self.scene
                .frame
                .trigger_shake(now, self.scene.model.reduced);
        }
        if let Some(rect) = had_stop
            && !self.scene.model.reduced
            && self.scene.model.stop_rect().is_none()
        {
            self.scene.model.chat_motion.stop_exit = Some((now, rect));
        }
    }
}
