use super::super::Result;
use super::TextInput;
use super::{Effect, SEARCH, wide};
use crate::settings_editor::{Action, QueryMove};
use std::ptr;
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_DELETE, VK_END, VK_HOME, VK_LEFT, VK_RIGHT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, KillTimer, MF_GRAYED, MF_SEPARATOR, MF_STRING,
    SetTimer, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
};

const TPM_LAYOUTRTL_FLAG: u32 = 0x8000;

pub(super) fn text_menu_label(
    locale: &vnotch_core::i18n::LocaleService,
    key: &str,
    fallback: &str,
) -> String {
    let value = locale.get(key);
    if value.is_empty() || value == key {
        fallback.to_owned()
    } else {
        value
    }
}

pub(super) fn text_menu_items(
    locale: &vnotch_core::i18n::LocaleService,
    (can_undo, can_redo): (bool, bool),
    (masked, has_sel, has_text): (bool, bool, bool),
) -> [(usize, String, bool); 8] {
    [
        (1, text_menu_label(locale, "common.undo", "Undo"), can_undo),
        (2, text_menu_label(locale, "common.redo", "Redo"), can_redo),
        (0, String::new(), false),
        (
            3,
            text_menu_label(locale, "common.cut", "Cut"),
            !masked && has_sel,
        ),
        (
            4,
            text_menu_label(locale, "spotlight.copy", "Copy"),
            !masked && has_sel,
        ),
        (5, text_menu_label(locale, "spotlight.paste", "Paste"), true),
        (0, String::new(), false),
        (
            6,
            text_menu_label(locale, "spotlight.selectAll", "Select All"),
            has_text,
        ),
    ]
}

impl TextInput<'_> {
    pub(super) fn edit_search(&mut self, text: &str) -> Result<Effect> {
        if text == "\u{1}" {
            self.editor.place_query(0, false);
            self.editor.move_query(QueryMove::End, (false, true));
            return Ok(Effect::Paint);
        }
        if text != "\u{8}" && text.chars().all(char::is_control) {
            return Ok(Effect::None);
        }
        self.editor.type_search(text);
        self.schedule_search()
    }

    pub(super) fn schedule_search(&mut self) -> Result<Effect> {
        if self.editor.search_input().trim().is_empty()
            // SAFETY: This dialog owns the timer. Reusing its ID restarts the debounce.
            || unsafe { SetTimer(self.hwnd, SEARCH, 35, None) } == 0
        {
            self.stop_search_timer();
            self.surface.renderer.flush_search(self.editor)?;
        }
        Ok(Effect::Paint)
    }

    pub(super) fn stop_search_timer(&self) {
        // SAFETY: Only this HWND uses the SEARCH timer. It may already be stopped.
        unsafe { KillTimer(self.hwnd, SEARCH) };
    }

    pub(super) fn clear_search(&mut self) -> Result<Effect> {
        self.stop_search_timer();
        if self.surface.renderer.navigation.selected == self.editor.section {
            self.surface.renderer.clear_search(self.editor)?;
        } else {
            self.surface
                .renderer
                .select_page(self.editor, self.editor.section)?;
            self.editor.edit(Action::ClearSearch, 0.0);
        }
        self.editor.input.keyboard_focus = self.surface.renderer.active_text_rect(self.editor);
        self.sync_caret_timer(true);
        Ok(Effect::Paint)
    }

    pub(super) fn show_text_context_menu(&mut self, point: (f64, f64)) -> Result<Effect> {
        if self.probe || (!self.editor.input.search && self.editor.input.entry.is_none()) {
            return Ok(Effect::None);
        }
        let masked = self
            .editor
            .input
            .entry
            .is_some_and(|field| self.editor.masked(field));
        let has_sel = !self.editor.copy_selection().is_empty();
        let has_text = if self.editor.input.search {
            !self.editor.search_input().is_empty()
        } else {
            self.editor
                .input
                .entry
                .is_some_and(|f| !self.editor.entry_text(f).is_empty())
        };
        let items = text_menu_items(
            &self.surface.renderer.locale,
            (self.editor.can_undo(), self.editor.can_redo()),
            (masked, has_sel, has_text),
        );
        if self
            .editor
            .data
            .notch_style
            .eq_ignore_ascii_case("liquidglass")
            && crate::glass::GlassAccess::system().for_liquid_glass()
                == crate::glass::GlassAccess::Live
        {
            self.surface.renderer.open_text_menu(point, items);
            return Ok(Effect::Paint);
        }
        let cmd = self.popup_text_menu(point, items);
        self.run_text_menu_command(cmd)
    }

    pub(super) fn popup_text_menu(
        &self,
        point: (f64, f64),
        items: [(usize, String, bool); 8],
    ) -> i32 {
        let px = |v: f64| vnotch_core::platform::round_to_i32_ties_even(v * self.surface.scale);
        let mut screen = POINT {
            x: px(point.0),
            y: px(point.1),
        };
        let rtl_flag = if self.surface.renderer.rtl {
            TPM_LAYOUTRTL_FLAG
        } else {
            0
        };
        // SAFETY: Menu lifecycle and ClientToScreen run synchronously on the owning UI thread.
        unsafe {
            ClientToScreen(self.hwnd, &raw mut screen);
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return 0;
            }
            for (id, label, enabled) in items {
                if id == 0 {
                    AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
                } else {
                    let flags = MF_STRING | if enabled { 0 } else { MF_GRAYED };
                    AppendMenuW(menu, flags, id, wide(&label).as_ptr());
                }
            }
            let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON | rtl_flag;
            let chosen = TrackPopupMenuEx(menu, flags, screen.x, screen.y, self.hwnd, ptr::null());
            DestroyMenu(menu);
            chosen
        }
    }

    pub(super) fn run_text_menu_command(&mut self, cmd: i32) -> Result<Effect> {
        match cmd {
            1 => self.apply_undo_redo(false),
            2 => self.apply_undo_redo(true),
            3 => self.apply_cut_or_copy(true),
            4 => self.apply_cut_or_copy(false),
            5 => self.apply_paste(),
            6 => {
                if self.editor.input.search {
                    self.editor.select_query_all();
                } else {
                    self.editor.select_entry_all();
                }
                self.sync_caret_timer(true);
                Ok(Effect::Paint)
            }
            _ => Ok(Effect::None),
        }
    }

    pub(super) fn apply_undo_redo(&mut self, redo: bool) -> Result<Effect> {
        let (changed, preview) = if redo {
            self.editor.redo_text()
        } else {
            self.editor.undo_text()
        };
        if !changed {
            return Ok(Effect::None);
        }
        if self.editor.input.search {
            return self.schedule_search();
        }
        Ok(if preview {
            Effect::Preview
        } else {
            Effect::Paint
        })
    }

    pub(super) fn apply_cut_or_copy(&mut self, cut: bool) -> Result<Effect> {
        let selected = self.editor.copy_selection();
        if self.probe || selected.is_empty() {
            return Ok(Effect::None);
        }
        if let Err(error) = super::super::clipboard_win32::copy_text(self.hwnd, selected) {
            crate::media::report(format_args!("Settings copy: {error}"));
            return Ok(Effect::None);
        }
        if !cut {
            return Ok(Effect::None);
        }
        if self.editor.input.entry.is_some() {
            return Ok(self.delete_entry(QueryMove::Left, false));
        }
        self.edit_search("\u{8}")
    }

    pub(super) fn apply_paste(&mut self) -> Result<Effect> {
        if self.probe {
            return Ok(Effect::None);
        }
        match super::super::clipboard_win32::paste(self.hwnd) {
            Ok(value) => {
                let text = zeroize::Zeroizing::new(value);
                if self.editor.input.search {
                    return self.edit_search(&text);
                }
                Ok(if self.editor.insert_text(&text) {
                    Effect::Preview
                } else {
                    Effect::Paint
                })
            }
            Err(error) => {
                crate::media::report(format_args!("Settings paste: {error}"));
                Ok(Effect::None)
            }
        }
    }

    pub(super) fn delete_entry(&mut self, direction: QueryMove, word: bool) -> Effect {
        match self.editor.delete_entry(direction, word) {
            None => Effect::None,
            Some(true) => Effect::Preview,
            Some(false) => Effect::Paint,
        }
    }

    pub(super) fn text_key_with(
        &mut self,
        key: u16,
        (word, extend): (bool, bool),
    ) -> Result<Option<Effect>> {
        let direction = match key {
            VK_LEFT => QueryMove::Left,
            VK_RIGHT => QueryMove::Right,
            VK_HOME => QueryMove::Home,
            VK_END => QueryMove::End,
            VK_DELETE if self.editor.input.entry.is_some() => {
                return Ok(Some(self.delete_entry(QueryMove::Right, word)));
            }
            VK_DELETE => {
                return Ok(Some(if self.editor.delete_query(word) {
                    self.schedule_search()?
                } else {
                    Effect::None
                }));
            }
            _ => return Ok(None),
        };
        if self.editor.input.search {
            self.editor.move_query(direction, (word, extend));
        } else {
            self.editor.move_entry(direction, (word, extend));
        }
        self.sync_caret_timer(true);
        Ok(Some(Effect::Paint))
    }
}
