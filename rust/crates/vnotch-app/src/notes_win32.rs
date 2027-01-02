use super::keyboard_win32;
use super::{
    BLUR, FocusItem, MSG, NotchView, WM_CHAR, WM_KEYDOWN, clipboard_win32,
    focus_win32::PageKeyboard,
};
use crate::Result;
use crate::notes::{Field, Hit};
use crate::text_field::{Modifiers, TextMove};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_A, VK_BACK, VK_C, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F, VK_F2, VK_HOME,
    VK_LEFT, VK_N, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP, VK_V,
    VK_X, VK_Y, VK_Z,
};
use zeroize::Zeroizing;

impl PageKeyboard<'_> {
    pub(super) fn press_note(&mut self, hit: Hit, point: (f64, f64), now: f64) {
        self.view.notes.hold_button(hit, point, now);
        if let Hit::Field(field) = hit {
            let entering = self.view.notes.focus != Some(field);
            self.view.notes.activate(hit, now);
            if self.view.notes.focus != Some(field)
                || (entering
                    && field == Field::Title
                    && !self.view.notes.selected_text().is_empty())
            {
                return;
            }
            self.move_note_selection(point, keyboard_win32::modifiers().shift, now);
            if self.page_input.double_click {
                self.view.notes.select_word(now);
            } else {
                self.view.notes.field.dragging = true;
            }
        }
    }

    pub(super) fn move_note_selection(&mut self, point: (f64, f64), extend: bool, now: f64) {
        if let Some(field) = self.view.notes.focus
            && let Some(page) = self.renderer.notes_page()
        {
            let (at, end) = page.cursor(field, point);
            self.view.notes.place(at, extend, now);
            self.view.notes.editor.at_wrap_end = field == Field::Body && end;
        }
    }

    pub(super) fn activate_note_slot(&mut self, slot: usize, now: f64) -> bool {
        let Some(&(_, hit)) = self
            .renderer
            .notes_page()
            .and_then(|page| page.buttons.get(slot))
        else {
            return false;
        };
        self.page_input.keyboard_focus = None;
        self.view.notes.press(hit, now);
        self.view.notes.activate(hit, now);
        true
    }

    fn note_clipboard(&mut self, key: u16, now: f64) {
        let notes = &mut self.view.notes;
        if key == VK_V {
            match clipboard_win32::paste(self.hwnd) {
                Ok(text) => notes.insert(&Zeroizing::new(text), now),
                Err(_) => notes.error = Some("clipboard.readError"),
            }
        } else if !notes.selected_text().is_empty() {
            let mut payload = crate::tray_store::Payload::default();
            payload.text.push_str(notes.selected_text());
            payload.private = true;
            if clipboard_win32::copy(self.hwnd, &payload).is_err() {
                notes.error = Some("clipboard.error");
            } else if key == VK_X {
                notes.erase(false, Modifiers::default(), now);
            }
        }
    }

    pub(super) fn focused_note_action(&self) -> Option<Hit> {
        let FocusItem::PageAction(NotchView::Notes, slot) = self.page_input.keyboard_focus? else {
            return None;
        };
        self.renderer
            .notes_page()?
            .buttons
            .get(slot)
            .map(|(_, hit)| *hit)
    }

    fn tab_note_dialog(&mut self, reverse: bool) -> bool {
        let deleting = self.view.notes.confirming;
        let next = match (self.focused_note_action(), reverse) {
            (Some(Hit::Cancel), false) | (Some(Hit::Confirm), true) if !deleting => {
                self.page_input.keyboard_focus = None;
                return true;
            }
            (Some(Hit::Confirm), _) => Hit::Cancel,
            (Some(Hit::Cancel), _) => Hit::Confirm,
            _ if deleting == reverse => Hit::Confirm,
            _ => Hit::Cancel,
        };
        let slot = self
            .renderer
            .notes_page()
            .and_then(|page| page.buttons.iter().position(|(_, hit)| *hit == next));
        self.page_input.keyboard_focus = slot.map(|i| FocusItem::PageAction(NotchView::Notes, i));
        true
    }

    pub(super) fn tab_from_note(&mut self, reverse: bool, now: f64) -> bool {
        if self.view.notes.confirming || self.view.notes.focus == Some(Field::Group) {
            return self.tab_note_dialog(reverse);
        }
        let field = self.view.notes.focus;
        if matches!(
            (field, reverse),
            (Some(Field::Title), false) | (Some(Field::Body), true)
        ) {
            let next = if reverse { Field::Title } else { Field::Body };
            self.page_input.keyboard_focus = None;
            self.view.notes.activate(Hit::Field(next), now);
            return true;
        }
        let slot = self.renderer.notes_page().and_then(|page| {
            page.buttons.iter().position(|(_, hit)| {
                field.map_or(*hit == Hit::Cancel, |field| *hit == Hit::Field(field))
            })
        });
        self.view.notes.blur(now);
        self.page_input.keyboard_focus = slot.map(|i| FocusItem::PageAction(NotchView::Notes, i));
        self.step_keyboard_focus(reverse, now)
    }

    pub(super) fn notes_key(&mut self, msg: &MSG, now: f64) -> Result<Option<bool>> {
        if msg.message == BLUR && self.view.notes.editing() {
            self.view.notes.blur(now);
            return Ok(Some(true));
        }
        if self.view.running()
            || self.view.completing()
            || !matches!(msg.message, WM_CHAR | WM_KEYDOWN)
        {
            return Ok(None);
        }
        if msg.message == WM_CHAR {
            if self.view.notes.focus.is_none() {
                return Ok(None);
            }
            if let Some(ch) =
                keyboard_win32::decode_character(&mut self.view.notes.pending_char, msg.wParam)
                && !ch.is_control()
            {
                self.page_input.keyboard_focus = None;
                self.view.notes.insert(ch.encode_utf8(&mut [0; 4]), now);
            }
            return Ok(Some(true));
        }
        let Ok(key) = u16::try_from(msg.wParam) else {
            return Ok(None);
        };
        self.note_keydown(key, msg.lParam & (1 << 30) != 0, now)
    }

    fn note_shortcut(&mut self, key: u16, now: f64) {
        let hit = if key == VK_N {
            Hit::New
        } else {
            Hit::Field(Field::Search)
        };
        self.view.notes.press(hit, now);
        self.view.notes.activate(hit, now);
        self.page_input.keyboard_focus = None;
        if key == VK_F {
            self.view.notes.select_all(now);
        }
    }

    fn note_keydown(&mut self, key: u16, repeated: bool, now: f64) -> Result<Option<bool>> {
        let mods = keyboard_win32::modifiers();
        if key == VK_F2
            && self.view.notes.selected.is_some()
            && !self.view.notes.confirming
            && self.view.notes.focus != Some(Field::Group)
        {
            self.page_input.keyboard_focus = None;
            self.view.notes.activate(Hit::Field(Field::Title), now);
            return Ok(Some(true));
        }
        if mods.control && matches!(key, VK_N | VK_F) && !self.view.notes.confirming {
            self.note_shortcut(key, now);
            return Ok(Some(true));
        }
        if !self.view.notes.editing() {
            return Ok(None);
        }
        if key == VK_TAB {
            return Ok(Some(self.tab_from_note(mods.shift, now)));
        }
        let focused = self.focused_note_action();
        let activate = matches!(key, VK_RETURN | VK_SPACE);
        if matches!(key, VK_CONTROL | VK_SHIFT)
            || self.view.notes.confirming && !activate && key != VK_ESCAPE
            || repeated && activate && focused.is_some()
        {
            return Ok(Some(false));
        }
        self.page_input.keyboard_focus = None;
        if key == VK_ESCAPE {
            self.view.notes.escape(now);
        } else if activate && let Some(hit @ (Hit::Confirm | Hit::Cancel)) = focused {
            self.view.notes.press(hit, now);
            self.view.notes.activate(hit, now);
        } else if self.view.notes.confirming {
            if key == VK_RETURN && !repeated {
                self.view.notes.activate(Hit::Confirm, now);
            }
        } else {
            return self.note_edit_key(key, mods, now);
        }
        Ok(Some(true))
    }

    fn note_edit_key(&mut self, key: u16, mods: Modifiers, now: f64) -> Result<Option<bool>> {
        if mods.control && key == VK_A {
            self.view.notes.select_all(now);
        } else if mods.control
            && matches!(key, VK_Z | VK_Y)
            && matches!(self.view.notes.focus, Some(Field::Body | Field::Title))
        {
            self.view.notes.history_step(key == VK_Y || mods.shift, now);
        } else if key == VK_RETURN {
            self.note_enter(now);
        } else if matches!(key, VK_DELETE | VK_BACK) {
            self.view.notes.erase(key == VK_BACK, mods, now);
        } else if mods.control && matches!(key, VK_V | VK_C | VK_X) {
            self.note_clipboard(key, now);
        } else if !self.note_direction(key, mods, now)? {
            return Ok(None);
        }
        Ok(Some(true))
    }

    fn note_enter(&mut self, now: f64) {
        let notes = &mut self.view.notes;
        match notes.focus {
            Some(Field::Reminder) => notes.activate(Hit::Remind, now),
            Some(Field::Body) => notes.insert("\n", now),
            Some(Field::Group) => notes.activate(Hit::Confirm, now),
            Some(Field::Title) => notes.activate(Hit::Field(Field::Body), now),
            Some(Field::Search) => {
                if let Some(&index) = notes.visible.first() {
                    notes.activate(Hit::Row(index), now);
                }
            }
            None => {}
        }
    }

    fn note_direction(
        &mut self,
        key: u16,
        mods: crate::text_field::Modifiers,
        now: f64,
    ) -> Result<bool> {
        let notes = &mut self.view.notes;
        if notes.focus == Some(Field::Body)
            && let Some(page) = self.renderer.notes_page_mut()
        {
            if !mods.control && matches!(key, VK_HOME | VK_END) {
                page.move_to_line_edge(notes, (key == VK_END, mods.shift), now);
                return Ok(true);
            }
            if matches!(key, VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT) {
                let delta = match key {
                    VK_UP => -1,
                    VK_DOWN => 1,
                    VK_PRIOR => -10,
                    _ => 10,
                };
                page.vertical(notes, (delta, mods.shift), now)?;
                return Ok(true);
            }
        }
        let direction = match key {
            VK_LEFT => TextMove::Left,
            VK_RIGHT => TextMove::Right,
            VK_HOME => TextMove::Home,
            VK_END => TextMove::End,
            _ => return Ok(false),
        };
        notes.move_cursor(direction, mods, now);
        Ok(true)
    }
}
