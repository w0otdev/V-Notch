use super::keyboard_win32;
use super::{
    Control, HWND, MainView, NotchView, PageInput, Preview, Renderer, Result, SetCapture,
    clipboard_win32,
};

pub(super) enum KeyResult {
    Handled,
    Tab(bool),
}

pub(super) struct TimerInput<'a> {
    hwnd: HWND,
    page: &'a mut PageInput,
    view: &'a mut MainView,
    renderer: &'a mut Renderer,
    reduced_motion: bool,
}

impl Preview {
    pub(super) fn timer_input(&mut self) -> TimerInput<'_> {
        TimerInput {
            hwnd: self.hwnd,
            page: &mut self.page_input,
            view: &mut self.view,
            renderer: &mut self.surface.renderer,
            reduced_motion: self.reduced_motion,
        }
    }
}

impl TimerInput<'_> {
    fn place_timer_cursor(&mut self, x: f64, now: f64, extend: bool) -> Result<()> {
        let timer = &mut self.view.timer;
        let offset = timer.pose(now).shake_x;
        let position = self.renderer.timer_input_position(timer, x - offset)?;
        timer.place_input(position, now, extend);
        Ok(())
    }

    pub(super) fn extend_selection(&mut self, x: f64, now: f64) -> Result<()> {
        self.place_timer_cursor(x, now, true)
    }

    pub(super) fn press_editor(&mut self, point: (f64, f64), now: f64) -> Result<bool> {
        if self.view.target() == NotchView::Timer
            && self.view.timer.input().is_some()
            && Control::at(point.0, point.1) == Control::Edit
        {
            self.place_timer_cursor(point.0, now, keyboard_win32::modifiers().shift)?;
            if self.page.double_click {
                self.view.timer.select_input_word(now);
                return Ok(true);
            }
            self.view.timer.held = Control::Edit;
            self.view.timer.field.dragging = true;
            // SAFETY: The editor owns this drag until mouse-up or loss of capture.
            unsafe { SetCapture(self.hwnd) };
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn release(
        &mut self,
        point: Option<(f64, f64)>,
        (now, ticks): (f64, i64),
    ) -> Result<bool> {
        if self.view.timer.held == Control::None {
            return Ok(false);
        }
        if self.view.timer.field.dragging
            && let Some((x, _)) = point
        {
            self.extend_selection(x, now)?;
        }
        let hit = point
            .filter(|_| self.view.target() == NotchView::Timer && !self.view.running())
            .map(|(x, y)| Control::at(x, y));
        self.view
            .timer
            .pointer_up(hit, (now, ticks), self.reduced_motion)?;
        Ok(true)
    }

    pub(super) fn character(&mut self, wparam: usize, time: (f64, i64)) {
        let Some(ch) =
            keyboard_win32::decode_character(&mut self.page.timer_high_surrogate, wparam)
        else {
            return;
        };
        let timer = &mut self.view.timer;
        match ch {
            '\u{3}' | '\u{18}' if !timer.selected_text().is_empty() => {
                match clipboard_win32::copy_text(self.hwnd, timer.selected_text()) {
                    Ok(()) if ch == '\u{18}' => timer.delete_input(false, time.0),
                    Ok(()) => {}
                    Err(error) => {
                        crate::media::report(format_args!("Copy timer selection: {error}"));
                    }
                }
            }
            '\u{16}' => match clipboard_win32::paste(self.hwnd) {
                Ok(value) => timer.insert_input(&value, time.0),
                Err(error) => crate::media::report(format_args!("Paste timer duration: {error}")),
            },
            _ => timer.character_at(ch, time, self.reduced_motion),
        }
    }

    pub(super) fn key(&mut self, vk: u16, (now, ticks): (f64, i64)) -> Option<KeyResult> {
        use crate::text_field::TextMove;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            VK_DELETE, VK_END, VK_HOME, VK_LEFT, VK_RIGHT, VK_TAB,
        };
        let mods = keyboard_win32::modifiers();
        let direction = match vk {
            VK_LEFT => TextMove::Left,
            VK_RIGHT => TextMove::Right,
            VK_HOME => TextMove::Home,
            VK_END => TextMove::End,
            VK_DELETE => {
                self.view.timer.delete_input(mods.control, now);
                return Some(KeyResult::Handled);
            }
            VK_TAB => {
                self.view.timer.blur((now, ticks), self.reduced_motion);
                return Some(KeyResult::Tab(mods.shift));
            }
            _ => return None,
        };
        self.view.timer.move_input(direction, mods, now);
        Some(KeyResult::Handled)
    }
}
