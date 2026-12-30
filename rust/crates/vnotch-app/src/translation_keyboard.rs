use super::InputAction;
use super::PopupDispatch;
use super::PopupInput;
use super::input::PopupTrack;
use crate::Result;
use crate::translation_models::view::{Hit, Panel, View};
use std::time::{Duration, Instant};
use vnotch_rust::sys::m04::win32_misc as win;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_A, VK_C, VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_INSERT, VK_LEFT, VK_NEXT,
    VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};

impl Panel {
    fn scroll_key(&mut self, view: Option<&View>, key: u16) {
        if let Some(view) = view {
            let delta = match key {
                VK_DOWN => 24.,
                VK_UP => -24.,
                VK_PRIOR => -200.,
                VK_NEXT => 200.,
                VK_HOME => -1e6,
                VK_END => 1e6,
                _ => 0.,
            };
            self.scroll_result((self.scroll + delta).clamp(0., view.layout.overflow));
        }
    }
}

impl PopupTrack {
    fn select_all_output(&mut self, panel: &mut Panel) {
        panel.stop_result_reveal();
        panel.focus = Some(Hit::Output);
        panel.selection = Some((0, panel.output.len()));
        self.caret_column = None;
    }

    fn next_output_caret(
        &mut self,
        (view, panel): (&mut View, &Panel),
        key: u16,
        ((anchor, caret), (ctrl, shift)): ((usize, usize), (bool, bool)),
    ) -> Result<Option<usize>> {
        let text = &panel.output;
        let collapse = !shift && anchor != caret;
        let next = match key {
            VK_HOME if ctrl => 0,
            VK_END if ctrl => text.len(),
            VK_HOME => view.layout.row_bounds(caret).start,
            VK_END => view.layout.row_bounds(caret).end,
            VK_LEFT if collapse => anchor.min(caret),
            VK_RIGHT if collapse => anchor.max(caret),
            VK_LEFT if ctrl => crate::text::word_left(text, caret),
            VK_RIGHT if ctrl => crate::text::word_right(text, caret),
            VK_LEFT => text.floor_char_boundary(caret.saturating_sub(1)),
            VK_RIGHT => text.ceil_char_boundary((caret + 1).min(text.len())),
            VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT => view.vertical_caret(
                panel,
                (
                    caret,
                    matches!(key, VK_DOWN | VK_NEXT),
                    matches!(key, VK_PRIOR | VK_NEXT),
                ),
                &mut self.caret_column,
            )?,
            _ => return Ok(None),
        };
        Ok(Some(next))
    }

    fn move_caret(
        &mut self,
        (view, panel): (&mut View, &mut Panel),
        key: u16,
        (ctrl, shift): (bool, bool),
    ) -> Result<bool> {
        let text = &panel.output;
        let (anchor, caret) = panel.selection.unwrap_or((0, 0));
        let caret = text.floor_char_boundary(caret.min(text.len()));
        let anchor = text.floor_char_boundary(anchor.min(text.len()));
        let Some(next) =
            self.next_output_caret((view, panel), key, ((anchor, caret), (ctrl, shift)))?
        else {
            return Ok(false);
        };
        if !matches!(key, VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT) {
            self.caret_column = None;
        }
        panel.scroll = view.layout.scroll_to_caret(panel, next);
        panel.selection = Some((if shift { anchor } else { next }, next));
        panel.stop_result_reveal();
        Ok(true)
    }

    fn menu_index(&mut self, items: &[(String, String)], key: u16, index: usize) -> usize {
        let last = items.len().saturating_sub(1);
        if matches!(key, VK_DOWN | VK_UP | VK_HOME | VK_END) {
            self.menu_prefix.clear();
        }
        match key {
            VK_DOWN => (index + 1).min(last),
            VK_UP => index.saturating_sub(1),
            VK_HOME => 0,
            VK_END => last,
            _ => match u8::try_from(key).ok().filter(u8::is_ascii_alphanumeric) {
                Some(byte) => self
                    .prefix_match(items, char::from(byte).to_ascii_lowercase(), Instant::now())
                    .unwrap_or(index),
                None => index,
            },
        }
    }

    pub(super) fn tab_focus(&mut self, view: Option<&View>, panel: &mut Panel, reverse: bool) {
        let Some(view) = view else {
            return;
        };
        let order = view.layout.focusable();
        if order.is_empty() {
            panel.focus = None;
            return;
        }
        let index = order.iter().position(|item| Some(*item) == panel.focus);
        let next = if reverse {
            (index.unwrap_or(0) + order.len() - 1) % order.len()
        } else {
            index.map_or(0, |i| (i + 1) % order.len())
        };
        panel.focus = Some(order[next]);
        self.caret_column = None;
        if order[next] == Hit::Output {
            panel.selection.get_or_insert((0, 0));
        }
    }

    pub(super) fn clear_prefix(&mut self) {
        self.menu_prefix.clear();
        self.menu_prefix_at = None;
    }

    fn prefix_match(
        &mut self,
        items: &[(String, String)],
        ch: char,
        now: Instant,
    ) -> Option<usize> {
        let reset = Duration::from_millis(PREFIX_RESET_MS);
        if self
            .menu_prefix_at
            .is_some_and(|at| now.saturating_duration_since(at) > reset)
        {
            self.menu_prefix.clear();
        }
        self.menu_prefix.push(ch);
        self.menu_prefix_at = Some(now);
        let find = |needle: &str| {
            items.iter().position(|(code, name)| {
                code.to_ascii_lowercase().starts_with(needle)
                    || name.to_ascii_lowercase().starts_with(needle)
            })
        };
        if let Some(found) = find(&self.menu_prefix) {
            return Some(found);
        }
        if self.menu_prefix.len() > 1 {
            self.menu_prefix.clear();
            self.menu_prefix.push(ch);
            return find(&self.menu_prefix);
        }
        None
    }
}

const PREFIX_RESET_MS: u64 = 700;

impl PopupInput<'_> {
    pub(super) fn output_key(&mut self, key: u16, modifiers: (bool, bool)) -> Result<()> {
        let Some(view) = &mut *self.view else {
            return Ok(());
        };
        if self.track.move_caret((view, self.panel), key, modifiers)? && self.caret_active() {
            self.timers.reset_caret(self.hwnd, self.panel)?;
        }
        Ok(())
    }
}

impl PopupDispatch<'_> {
    pub(super) fn menu_key(&mut self, key: u16, hit: Hit, index: usize) -> InputAction {
        let items = self.renderer().languages().menu_items(hit);
        if items.is_empty() {
            return InputAction::Handled;
        }
        if matches!(key, VK_RETURN | VK_SPACE) {
            return InputAction::Activate(Hit::Choice(index));
        }
        let next = self.popup.track.menu_index(&items, key, index);
        self.output.panel.menu = Some((hit, next));
        self.output.panel.last_menu = self.output.panel.menu;
        self.output.panel.sync_menu_scroll(
            next,
            items.len(),
            self.popup.frame.visible_menu_rows(items.len()),
        );
        InputAction::Handled
    }

    pub(super) fn activate_key(&mut self, hit: Hit) -> InputAction {
        if matches!(hit, Hit::Source | Hit::Target) {
            self.output.play_cue(hit);
            self.renderer().languages().open_menu_mode(hit, true);
            return InputAction::Handled;
        }
        InputAction::Activate(hit)
    }

    pub(super) fn key(&mut self, key: u16) -> Result<InputAction> {
        let ctrl = win::get_async_key_state(i32::from(VK_CONTROL)) < 0;
        let shift = win::get_async_key_state(i32::from(VK_SHIFT)) < 0;
        if key == VK_ESCAPE {
            if self.output.panel.menu.take().is_none() {
                return Ok(InputAction::Dismiss);
            }
        } else if let Some((hit, index)) = self.output.panel.menu {
            return Ok(self.menu_key(key, hit, index));
        } else if ctrl && matches!(key, VK_C | VK_INSERT) {
            self.output.copy(self.popup.hwnd, true);
        } else if ctrl && key == VK_A {
            self.popup.track.select_all_output(&mut self.output.panel);
        } else if key == VK_TAB {
            self.popup
                .track
                .tab_focus(self.popup.view.as_ref(), &mut self.output.panel, shift);
        } else if let Some(hit) = self.output.panel.activation_target(key, (ctrl, shift)) {
            return Ok(self.activate_key(hit));
        } else if key == VK_SPACE && !ctrl && !shift {
            return Ok(InputAction::Handled);
        } else if self.output.panel.focus == Some(Hit::Output) {
            self.renderer().controls().output_key(key, (ctrl, shift))?;
        } else {
            self.output.panel.scroll_key(self.popup.view.as_ref(), key);
        }
        Ok(InputAction::Handled)
    }
}
