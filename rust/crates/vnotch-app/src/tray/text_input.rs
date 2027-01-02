use crate::text_field::TextField;
use crate::tray_store::Command;

#[derive(Default)]
pub(crate) struct TraySearch {
    pub(crate) query: String,
    pub(crate) field: TextField,
}

impl TraySearch {
    const LIMIT: usize = 160;

    pub(crate) fn clear(&mut self, now: f64) {
        self.query.clear();
        self.field.reset(now);
    }

    pub(super) fn set_focus(&mut self, focused: bool, now: f64) {
        if focused {
            self.field.select_all(&self.query, now);
        } else {
            self.field.blur();
        }
    }

    pub(super) fn edit(&mut self, ch: char, now: f64) {
        self.field
            .edit_char(&mut self.query, (ch, Self::LIMIT), now);
    }

    pub(super) fn input(&mut self) -> TextInput<'_> {
        TextInput {
            text: &mut self.query,
            field: &mut self.field,
            limit: Self::LIMIT,
            search: true,
        }
    }
}

pub(crate) struct TextInput<'a> {
    pub(crate) text: &'a mut String,
    pub(crate) field: &'a mut TextField,
    pub(super) limit: usize,
    pub(super) search: bool,
}

impl TextInput<'_> {
    pub(crate) fn insert(self, value: &str, now: f64) -> Option<Command> {
        (self.field.insert(self.text, value, (self.limit, now)) && self.search)
            .then_some(Command::Refresh)
    }

    pub(crate) fn delete(self, word: bool, now: f64) -> Option<Command> {
        (self.field.delete(self.text, word, now) && self.search).then_some(Command::Refresh)
    }

    pub(crate) fn backspace_word(self, now: f64) -> Option<Command> {
        (self.field.backspace(self.text, true, now) && self.search).then_some(Command::Refresh)
    }

    pub(crate) fn cut(self, now: f64, copy: impl FnOnce(&str)) -> Option<Command> {
        let value = self.field.cut(self.text, now)?;
        copy(&value);
        self.search.then_some(Command::Refresh)
    }
}
