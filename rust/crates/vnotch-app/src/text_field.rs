use crate::text::{word_left, word_right};

#[derive(Default, Clone, Copy)]
pub struct Modifiers {
    pub control: bool,
    pub shift: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextMove {
    Left,
    Right,
    Home,
    End,
}

#[derive(Clone, Debug, Default)]
pub struct TextField {
    pub caret: usize,
    pub anchor: Option<usize>,
    pub scroll_x: f64,
    pub blink_start: f64,
    pub preedit: String,
    pub dragging: bool,
}

impl TextField {
    pub(crate) fn blur(&mut self) {
        self.anchor = None;
        self.dragging = false;
        self.preedit.clear();
    }

    pub(crate) fn edit_char(&mut self, text: &mut String, (ch, limit): (char, usize), now: f64) {
        if ch == '\u{8}' {
            self.backspace(text, false, now);
        } else if !ch.is_control() {
            let mut buf = [0u8; 4];
            self.insert(text, ch.encode_utf8(&mut buf), (limit, now));
        }
    }

    pub fn caret_pos(&self, text: &str) -> usize {
        if self.caret <= text.len() && text.is_char_boundary(self.caret) {
            self.caret
        } else {
            text.len()
        }
    }

    pub fn selection(&self, text: &str) -> std::ops::Range<usize> {
        let caret = self.caret_pos(text);
        let anchor = self
            .anchor
            .filter(|&at| at <= text.len() && text.is_char_boundary(at))
            .unwrap_or(caret);
        anchor.min(caret)..anchor.max(caret)
    }

    pub fn selected_text<'a>(&self, text: &'a str) -> &'a str {
        &text[self.selection(text)]
    }

    pub fn reset(&mut self, now: f64) {
        self.caret = 0;
        self.anchor = None;
        self.scroll_x = 0.0;
        self.blink_start = now;
        self.preedit.clear();
        self.dragging = false;
    }

    pub fn select_all(&mut self, text: &str, now: f64) {
        self.anchor = Some(0);
        self.caret = text.len();
        self.blink_start = now;
    }

    pub fn select_word(&mut self, text: &str, now: f64) {
        let range = crate::text::word_range(text, self.caret_pos(text));
        self.anchor = Some(range.start);
        self.caret = range.end;
        self.blink_start = now;
    }

    pub fn place(&mut self, text: &str, (byte_pos, now): (usize, f64), extend: bool) {
        let clamped = text.floor_char_boundary(byte_pos.min(text.len()));
        if extend && self.anchor.is_none() {
            self.anchor = Some(self.caret_pos(text));
        } else if !extend {
            self.anchor = None;
        }
        self.caret = clamped;
        self.blink_start = now;
    }

    pub fn move_cursor(&mut self, text: &str, (dir, mods): (TextMove, Modifiers), now: f64) {
        let caret = self.caret_pos(text);
        let sel = self.selection(text);
        let collapse = !mods.shift && !sel.is_empty();
        let next = match dir {
            TextMove::Home => 0,
            TextMove::End => text.len(),
            TextMove::Left if collapse => sel.start,
            TextMove::Right if collapse => sel.end,
            TextMove::Left if mods.control => word_left(text, caret),
            TextMove::Right if mods.control => word_right(text, caret),
            TextMove::Left => text.floor_char_boundary(caret.saturating_sub(1)),
            TextMove::Right => text.ceil_char_boundary((caret + 1).min(text.len())),
        };
        self.place(text, (next, now), mods.shift);
    }

    pub fn insert(&mut self, text: &mut String, input: &str, (limit, now): (usize, f64)) -> bool {
        let range = self.selection(text);
        let kept = text.chars().count() - text[range.clone()].chars().count();
        let avail = limit.saturating_sub(kept);
        let clean: String = input
            .chars()
            .filter(|ch| !ch.is_control())
            .take(avail)
            .collect();
        if clean.is_empty() && range.is_empty() {
            return false;
        }
        let next_caret = range.start + clean.len();
        text.replace_range(range, &clean);
        self.caret = next_caret;
        self.anchor = None;
        self.blink_start = now;
        true
    }

    pub fn backspace(&mut self, text: &mut String, word: bool, now: f64) -> bool {
        let mut range = self.selection(text);
        if range.is_empty() {
            if range.start == 0 {
                return false;
            }
            range.start = if word {
                word_left(text, range.start)
            } else {
                text.floor_char_boundary(range.start.saturating_sub(1))
            };
        }
        text.replace_range(range.clone(), "");
        self.caret = range.start;
        self.anchor = None;
        self.blink_start = now;
        true
    }

    pub fn delete(&mut self, text: &mut String, word: bool, now: f64) -> bool {
        let mut range = self.selection(text);
        if range.is_empty() {
            if range.end >= text.len() {
                return false;
            }
            range.end = if word {
                word_right(text, range.end)
            } else {
                text.ceil_char_boundary((range.end + 1).min(text.len()))
            };
        }
        text.replace_range(range.clone(), "");
        self.caret = range.start;
        self.anchor = None;
        self.blink_start = now;
        true
    }

    pub fn cut(&mut self, text: &mut String, now: f64) -> Option<String> {
        let range = self.selection(text);
        if range.is_empty() {
            return None;
        }
        let taken = text[range.clone()].to_owned();
        text.replace_range(range.clone(), "");
        self.caret = range.start;
        self.anchor = None;
        self.blink_start = now;
        Some(taken)
    }

    const CARET_PERIOD: f64 = 520.0;

    pub(crate) fn caret_delay(&self, now: f64) -> f64 {
        Self::CARET_PERIOD
            - (now - self.blink_start)
                .max(0.)
                .rem_euclid(Self::CARET_PERIOD)
    }

    pub fn caret_alpha(&self, now: f64, reduced: bool) -> f64 {
        if reduced {
            return 1.0;
        }
        let elapsed = (now - self.blink_start).max(0.0);
        let phase = (elapsed / Self::CARET_PERIOD).rem_euclid(2.0);
        if phase < 1.0 { 1.0 } else { 0.0 }
    }
}
