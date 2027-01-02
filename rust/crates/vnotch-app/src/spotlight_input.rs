use super::PointerInput;
use super::SearchSession;
use super::SpotlightMouse;
use super::view::{ContextAction, ContextItem, ContextMenu};
use super::win32;
use super::win32::CursorKind;
use crate::Result;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SetCapture, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MSG, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONUP,
};

impl PointerInput<'_> {
    pub(super) fn focus_input(&mut self) {
        if self.model.ai {
            self.model.index = usize::MAX;
            self.model.transcript_sel = None;
            self.model.blink_at = super::elapsed_ms(self.epoch);
        }
    }

    pub(super) fn drag_input(&mut self, message: u32, x: f64) -> Result<()> {
        let Some(view) = &mut self.frame.surface else {
            return Ok(());
        };
        let i = view.renderer.hit(&self.model.search.query, x)?;
        if message == WM_LBUTTONDOWN {
            self.focus_input();
            self.pointer.drag = Some(i);
            if self.visibility.open {
                // SAFETY: Both handles are live on this thread.
                unsafe {
                    SetFocus(self.host.edit);
                    SetCapture(self.host.hwnd);
                }
            }
        }
        self.host.select(self.pointer.drag.unwrap_or(i), i);
        self.model.selection = self.host.selection();
        Ok(())
    }

    pub(super) fn open_input_context(&mut self, (x, y): (f64, f64), now: f64) {
        let Some(view) = &self.frame.surface else {
            return;
        };
        let loc = &view.renderer.loc;
        let (text, (s, e)) = self.host.read();
        let items = vec![
            ContextItem {
                action: ContextAction::Copy,
                label: loc.get("spotlight.copy"),
                enabled: s != e,
            },
            ContextItem {
                action: ContextAction::Paste,
                label: loc.get("spotlight.paste"),
                enabled: true,
            },
            ContextItem {
                action: ContextAction::SelectAll,
                label: loc.get("spotlight.selectAll"),
                enabled: !text.is_empty(),
            },
            ContextItem {
                action: ContextAction::ExcludedFolders,
                label: loc.get("spotlight.excludedFolders"),
                enabled: true,
            },
        ];
        let mx = x.clamp(8., 720. - 196.);
        let my = y.clamp(12., 480.);
        self.model.context_menu = Some(
            ContextMenu::open_at((mx, my), items, 188., (now, self.model.reduced))
                .with_glass(self.model.liquid_glass()),
        );
    }

    pub(super) fn input_click(&mut self, msg: &MSG, x: f64, now: f64) -> Result<()> {
        if self.pointer.triple_click(msg, now) {
            self.focus_input();
            self.host.select_all();
            return Ok(());
        }
        self.drag_input(msg.message, x)
    }
}

impl SearchSession<'_> {
    pub(super) fn run_context_action(&mut self, action: ContextAction) -> Result<()> {
        self.model.dismiss_context(super::elapsed_ms(self.epoch));
        match action {
            ContextAction::Copy => self.shell.host.copy_selection(),
            ContextAction::Paste => {
                self.shell.host.paste_clipboard();
                self.query()?;
            }
            ContextAction::SelectAll => self.shell.host.select_all(),
            ContextAction::ExcludedFolders => self.edit_preferences(None)?,
        }
        Ok(())
    }
}

impl SpotlightMouse<'_> {
    pub(super) fn context_mouse(&mut self, message: u32, x: f64, y: f64) -> Result<()> {
        let now = super::elapsed_ms(self.input.epoch);
        let reduced = self.input.model.reduced;
        let Some(menu) = &mut self.input.model.context_menu else {
            return Ok(());
        };
        let hit = menu.hit(x, y);
        if message == WM_MOUSEMOVE {
            menu.buttons.drag((x, y));
        }
        self.input.shell.host.set_cursor(if hit.is_some() {
            CursorKind::Hand
        } else {
            CursorKind::Arrow
        });
        match message {
            WM_LBUTTONDOWN if hit.is_some() => {
                menu.set_focus(hit, now, reduced);
                menu.set_pressed(hit, now, reduced);
                menu.buttons.drag((x, y));
                // SAFETY: The event runs on the UI thread that owns this live capture window.
                unsafe { SetCapture(self.input.shell.host.hwnd) };
            }
            WM_LBUTTONDOWN | WM_RBUTTONUP if !menu.contains(x, y) => {
                self.input.model.dismiss_context(now);
            }
            WM_MOUSEMOVE => menu.set_focus(hit, now, reduced),
            WM_LBUTTONUP => {
                let act = hit
                    .filter(|&i| menu.pressed == Some(i))
                    .map(|i| menu.items[i].action);
                menu.set_pressed(None, now, reduced);
                self.input.shell.host.release_capture();
                if let Some(action) = act {
                    self.input.search_session().run_context_action(action)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn input_mouse(&mut self, msg: &MSG, (x, y): (f64, f64)) -> Result<()> {
        let now = super::elapsed_ms(self.input.epoch);
        let Some(limit) = self.input.frame.surface.as_ref().map(|s| s.renderer.limit) else {
            return Ok(());
        };
        let on_toggle = x >= limit && self.input.pointer.drag.is_none();
        self.input.model.fade_body_hover(now);
        self.input
            .model
            .track_header_hover(&self.input.shell.host, on_toggle, now)?;
        if msg.message == WM_RBUTTONUP && x < limit {
            self.pointer_input().focus_input();
            self.pointer_input().open_input_context((x, y), now);
            return Ok(());
        }
        if msg.message == WM_LBUTTONDBLCLK && !on_toggle {
            self.pointer_input().focus_input();
            self.input.pointer.click_streak = (now, msg.pt.x, msg.pt.y, 2);
            if let Some(view) = &mut self.input.frame.surface {
                let pos = view.renderer.hit(&self.input.model.search.query, x)?;
                let (s, e) = win32::word_bounds_utf16(&self.input.model.search.query, pos);
                self.input.shell.host.select(s, e);
            }
            return Ok(());
        }
        if on_toggle && msg.message == WM_LBUTTONDOWN {
            self.input.toggle_ai()?;
            if !self.input.model.reduced {
                self.input.model.header_button.set(true, true, (now, false));
                self.input
                    .model
                    .header_button
                    .set(true, false, (now, false));
                self.input.model.header_press.snap(1.);
                self.input.model.header_press.set(0., now, 120.);
            }
        } else if !on_toggle && (msg.message == WM_LBUTTONDOWN || self.input.pointer.drag.is_some())
        {
            self.pointer_input().input_click(msg, x, now)?;
        }
        Ok(())
    }
}
