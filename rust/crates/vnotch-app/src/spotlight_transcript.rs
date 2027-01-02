use super::PointerInput;
use super::SpotlightMouse;
use super::pointer::UI_TRANSCRIPT_DRAG;
use super::{ai, chat_view};
use crate::Result;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetCapture, VK_SHIFT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MSG, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONUP,
};

impl PointerInput<'_> {
    pub(super) fn begin_transcript_drag(&mut self, pos: Option<chat_view::TranscriptPos>) {
        // SAFETY: Read the modifier associated with this queued down event.
        let extend = unsafe { GetKeyState(VK_SHIFT.into()) < 0 };
        let old = self.model.transcript_sel;
        self.model.transcript_sel = pos.map(|p| chat_view::TranscriptSel {
            anchor: old.filter(|_| extend).map_or(p, |s| s.anchor),
            caret: p,
        });
        if pos.is_some() {
            self.pointer.flags |= UI_TRANSCRIPT_DRAG;
            if self.visibility.open {
                // SAFETY: Popup owns capture until release or capture loss.
                unsafe { SetCapture(self.host.hwnd) };
            }
        }
    }

    pub(super) fn transcript_mouse(&mut self, message: u32, (x, y): (f64, f64)) {
        let Some(surface) = &mut self.frame.surface else {
            return;
        };
        let pos = chat_view::hit_transcript(self.model, &mut surface.renderer.font, (x, y));
        if matches!(message, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK)
            && let Some(p) = pos
        {
            self.model.focus_transcript_message(p.entry);
        }
        match message {
            WM_LBUTTONDBLCLK => self.model.select_transcript_word(pos),
            WM_LBUTTONDOWN => self.begin_transcript_drag(pos),
            WM_MOUSEMOVE if self.pointer.flags & UI_TRANSCRIPT_DRAG != 0 => {
                if let Some(p) = pos
                    && let Some(sel) = &mut self.model.transcript_sel
                {
                    sel.caret = p;
                    self.model.focus_transcript_message(p.entry);
                }
            }
            WM_LBUTTONUP if self.pointer.flags & UI_TRANSCRIPT_DRAG != 0 => {
                self.pointer.flags &= !UI_TRANSCRIPT_DRAG;
                self.host.release_capture();
            }
            _ => {}
        }
    }
}

impl SpotlightMouse<'_> {
    pub(super) fn finish_chat_press(&mut self, hit: Option<usize>, now: f64) -> Result<()> {
        let pressed = self.input.model.chat_press.take();
        self.input.shell.host.release_capture();
        if let Some((index, action)) = pressed
            && hit == Some(index)
            && self.input.chat.ai.buttons.get(index) == Some(&action)
        {
            self.input.ai_action(index)?;
            if !self.input.model.reduced
                && action == ai::Button::Providers
                && let Some(menu) = &mut self.input.model.provider_menu
            {
                menu.open_from_pointer(now);
            }
        }
        Ok(())
    }

    pub(super) fn chat_mouse(&mut self, msg: &MSG, x: f64, y: f64) -> Result<()> {
        let now = super::elapsed_ms(self.input.epoch);
        self.input
            .model
            .track_header_hover(&self.input.shell.host, false, now)?;
        if self.input.pointer.flags & UI_TRANSCRIPT_DRAG != 0 {
            self.pointer_input().transcript_mouse(msg.message, (x, y));
            return Ok(());
        }
        let hit = chat_view::hit(self.input.model, x, y);
        if hit.is_some() && self.input.model.hover.is_none() {
            self.input.shell.host.track_leave()?;
        }
        self.input.model.hover = hit;
        match msg.message {
            WM_LBUTTONDBLCLK if hit.is_none() => {
                self.pointer_input().transcript_mouse(msg.message, (x, y));
            }
            WM_LBUTTONDOWN => {
                if hit.is_none() {
                    self.pointer_input().transcript_mouse(msg.message, (x, y));
                } else {
                    self.begin_chat_press(hit);
                }
            }
            WM_LBUTTONUP => self.finish_chat_press(hit, now)?,
            _ => {}
        }
        self.input.model.sync_chat_motion(now);
        self.input.model.chat_motion.drag((x, y));
        Ok(())
    }

    fn begin_chat_press(&mut self, hit: Option<usize>) {
        self.input.model.transcript_sel = None;
        if let Some(index) = hit {
            self.input.model.index = index;
        }
        self.input.model.chat_press =
            hit.and_then(|index| Some((index, self.input.chat.ai.buttons.get(index)?.clone())));
        if self.input.model.chat_press.is_some() {
            // SAFETY: The event runs on the UI thread that owns this live capture window.
            unsafe { SetCapture(self.input.shell.host.hwnd) };
        }
    }

    pub(super) fn provider_mouse(&mut self, message: u32, x: f64, y: f64) -> Result<()> {
        let (now, reduced) = (
            super::elapsed_ms(self.input.epoch),
            self.input.model.reduced,
        );
        let Some(menu) = &mut self.input.model.provider_menu else {
            return Ok(());
        };
        let hit = menu.hit(x, y);
        if message == WM_MOUSEMOVE {
            menu.buttons.drag((x, y));
        }
        match message {
            WM_LBUTTONDOWN if hit.is_some() => {
                menu.set_focus(hit, now, reduced);
                menu.set_pressed(hit, now, reduced);
                menu.buttons.drag((x, y));
                // SAFETY: The event runs on the UI thread that owns this live capture window.
                unsafe { SetCapture(self.input.shell.host.hwnd) };
            }
            WM_LBUTTONDOWN | WM_RBUTTONUP if !menu.contains(x, y) => {
                self.input.keyboard_focus().close_providers();
            }
            WM_MOUSEMOVE if hit.is_some() => menu.set_focus(hit, now, reduced),
            WM_LBUTTONUP => {
                let pressed = menu.pressed;
                menu.set_pressed(None, now, reduced);
                self.input.shell.host.release_capture();
                if let Some(provider) = hit
                    && pressed == Some(provider)
                {
                    self.input.choose_provider(provider)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
