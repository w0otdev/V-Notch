#[cfg(test)]
mod tests {
    use super::*;

    fn opened() -> Notes {
        let mut notes = Notes::default();
        notes.persistence.ready = true;
        notes
    }

    #[test]
    fn empty_store_has_only_the_all_filter_until_the_user_creates_a_group() {
        let mut notes = opened();
        assert!(notes.book.groups.is_empty());
        assert!(notes.visible.is_empty());
        assert!(notes.next_reminder().is_none());
        notes.activate(Hit::Group(Some(0)), 0.);
        assert_eq!(notes.group, None);
        notes.activate(Hit::New, 1.);
        notes.activate(Hit::Field(Field::Search), 2.);
        notes.insert("filter", 3.);
        notes.activate(Hit::Field(Field::Body), 4.);
        notes.insert("Đ", 5.);
        assert_eq!(notes.body(), "Đ");
        assert_eq!(notes.book.notes[0].group, None);
        assert!(notes.search.is_empty());
        assert_eq!(notes.visible, [0]);
        notes.activate(Hit::AddGroup, 6.);
        notes.insert("G", 7.);
        notes.activate(Hit::Confirm, 8.);
        assert_eq!(notes.group, Some(0));
        assert!(notes.visible.is_empty());
        notes.activate(Hit::New, 9.);
        notes.insert("M", 10.);
        assert_eq!(notes.book.notes[0].group, Some(0));
        assert_eq!(notes.visible, [0]);
        notes.activate(Hit::Group(None), 11.);
        assert_eq!(notes.visible, [0, 1]);
        assert!(notes.book.validate().is_ok());
    }

    #[test]
    fn search_group_and_edit_keep_the_selected_note_and_its_reminder() {
        let mut notes = opened();
        notes.activate(Hit::AddGroup, 0.);
        notes.insert("G", 0.5);
        notes.activate(Hit::Confirm, 1.);
        notes.activate(Hit::New, 2.);
        notes.insert("Họp\r\nĐầu việc", 3.);
        let due = 123;
        notes.book.notes[0].reminder = Some(due);
        notes.activate(Hit::Group(None), 7.);
        notes.activate(Hit::New, 8.);
        notes.insert("B", 9.);
        notes.activate(Hit::Field(Field::Search), 10.);
        notes.insert("ĐẦU", 11.);
        assert_eq!(notes.visible, [1]);
        assert_eq!(notes.selected, None);
        notes.activate(Hit::Row(1), 12.);
        assert_eq!(notes.body(), "Họp\nĐầu việc");
        assert_eq!(notes.selected_note().unwrap().reminder, Some(due));
        notes.activate(Hit::Delete, 13.);
        notes.escape(14.);
        assert_eq!(notes.book.notes.len(), 2);
        notes.activate(Hit::Delete, 15.);
        notes.activate(Hit::Confirm, 16.);
        assert_eq!(notes.book.notes.len(), 1);
        assert_eq!(notes.next_reminder(), None);
    }

    #[test]
    fn empty_drafts_duplicates_and_oversized_pastes_do_not_destroy_data() {
        let mut notes = opened();
        notes.activate(Hit::New, 1.);
        notes.activate(Hit::New, 2.);
        assert!(notes.book.notes.is_empty());
        notes.insert("\u{20000}", 3.);
        notes.select_all(4.);
        notes.insert(&"x".repeat(MAX_BODY + 1), 5.);
        assert_eq!(notes.body(), "\u{20000}");
        notes.activate(Hit::AddGroup, 6.);
        notes.insert("Personal", 7.);
        notes.activate(Hit::Confirm, 8.);
        notes.activate(Hit::AddGroup, 9.);
        notes.insert("  personal  ", 10.);
        notes.activate(Hit::Confirm, 11.);
        assert_eq!(notes.book.groups.len(), 1);
    }

    #[test]
    fn title_and_body_are_independent_and_open_at_the_end() {
        let mut notes = opened();
        notes.activate(Hit::New, 0.);
        notes.activate(Hit::Field(Field::Title), 1.);
        notes.insert("Đi chợ", 2.);
        assert_eq!(notes.body(), "");
        notes.activate(Hit::Field(Field::Body), 3.);
        notes.insert("Cà chua", 4.);
        notes.activate(Hit::Field(Field::Search), 5.);
        notes.insert("CHỢ", 6.);
        assert_eq!(notes.visible, [0]);
        notes.activate(Hit::Row(0), 7.);
        assert_eq!(notes.field.caret, notes.body().len());
        notes.insert(" 🍅", 8.);
        assert_eq!(notes.body(), "Cà chua 🍅");
        assert_eq!(notes.text(Field::Title), "Đi chợ");
        notes.activate(Hit::Field(Field::Title), 9.);
        notes.select_all(10.);
        notes.insert("  ", 11.);
        assert_eq!(notes.book.notes[0].display_title("Untitled"), "Untitled");
        assert_eq!(
            notes.book.notes[0].display_title("Không có tiêu đề"),
            "Không có tiêu đề"
        );
    }

    #[test]
    fn editing_an_untitled_note_keeps_the_displayed_name_until_replaced() {
        let mut notes = opened();
        notes.untitled_label = "Không có tiêu đề".into();
        notes.activate(Hit::Field(Field::Body), 0.);
        notes.insert("Nội dung", 1.);
        notes.activate(Hit::Field(Field::Title), 2.);
        assert_eq!(notes.selected_text(), "Không có tiêu đề");
        notes.blur(3.);
        assert!(notes.book.notes[0].title.is_empty());
        notes.activate(Hit::Field(Field::Title), 4.);
        notes.insert("Đi chợ", 5.);
        notes.activate(Hit::Field(Field::Body), 6.);
        notes.activate(Hit::Field(Field::Title), 7.);
        notes.place("Đi".len(), false, 8.);
        notes.insert(" ra", 9.);
        assert_eq!(notes.text(Field::Title), "Đi ra chợ");
        notes.escape(10.);
        assert_eq!(notes.text(Field::Title), "Đi chợ");
        assert_eq!(notes.body(), "Nội dung");
    }

    #[test]
    fn undo_and_caret_follow_the_edited_field_and_note() {
        let mut notes = opened();
        notes.activate(Hit::Field(Field::Title), 0.);
        notes.insert("Công việc", 1.);
        notes.activate(Hit::Field(Field::Body), 2.);
        notes.insert("A🌱B", 3.);
        notes.place(1, false, 4.);
        notes.insert("đ", 5.);
        notes.activate(Hit::Field(Field::Title), 6.);
        notes.insert(" mới", 7.);
        notes.history_step(false, 8.);
        assert_eq!(notes.text(Field::Title), "Công việc");
        notes.activate(Hit::Field(Field::Body), 9.);
        assert_eq!(notes.field.caret, "Ađ".len());
        notes.history_step(false, 10.);
        assert_eq!(notes.body(), "A🌱B");
        assert_eq!(notes.field.caret, 1);
        notes.history_step(true, 11.);
        assert_eq!(notes.body(), "Ađ🌱B");
        notes.activate(Hit::New, 12.);
        notes.insert("Khác", 13.);
        notes.activate(Hit::Row(1), 14.);
        assert_eq!(notes.field.caret, "Ađ".len());
        notes.history_step(false, 15.);
        assert_eq!(notes.body(), "Ađ🌱B");
        notes.activate(Hit::Delete, 16.);
        notes.activate(Hit::Confirm, 17.);
        assert_eq!(notes.body(), "Khác");
    }

    #[test]
    fn editing_a_search_result_and_deleting_it_keeps_the_next_row_in_view() {
        let mut notes = opened();
        for text in ["A", "B", "C", "D", "E", "F", "G"] {
            notes.activate(Hit::New, 1.);
            notes.insert(text, 2.);
        }
        notes.activate(Hit::Field(Field::Search), 3.);
        notes.insert("B", 4.);
        notes.activate(Hit::Row(5), 5.);
        notes.insert("!", 6.);
        assert_eq!(notes.body(), "B!");
        assert!(notes.list_scroll.value(6.) >= 2.);
        notes.activate(Hit::Delete, 7.);
        assert_eq!(notes.dialog_preview.as_str(), "B!");
        notes.activate(Hit::Confirm, 8.);
        assert_eq!(notes.body(), "A");
        assert_eq!(notes.dialog_preview.as_str(), "B!");
        notes.poll(200.);
        assert!(notes.dialog_preview.is_empty());
        assert_eq!(notes.list_scroll.value(8.), 2.);
        notes.activate(Hit::Delete, 300.);
        notes.activate(Hit::Confirm, 301.);
        assert_eq!(notes.body(), "C");
        assert_eq!(notes.list_scroll.value(301.), 1.);
    }

    #[test]
    fn delete_dialog_animates_in_both_directions_and_respects_reduced_motion() {
        let mut notes = opened();
        notes.activate(Hit::New, 0.);
        notes.insert("A", 1.);
        notes.activate(Hit::Delete, 50.);
        assert!(notes.dialog_scale(50.).unwrap() < notes.dialog_scale(150.).unwrap());
        assert_eq!(notes.dialog_scale(400.), Some(1.));
        notes.escape(400.);
        assert_eq!(notes.focus, Some(Field::Body));
        assert!(notes.dialog_scale(520.).unwrap() < 1.);
        assert!(notes.animating(520.));
        assert!(notes.dialog_scale(650.).is_none());
        notes.set_reduced(true);
        notes.activate(Hit::Delete, 700.);
        assert_eq!(notes.dialog_scale(700.), Some(1.));
        notes.escape(701.);
        assert!(notes.dialog_scale(701.).is_none());
        assert!(!notes.animating(701.));
    }

    #[test]
    fn cancelling_delete_during_opening_keeps_the_current_scale_and_caret() {
        let mut notes = opened();
        notes.activate(Hit::Field(Field::Title), 0.);
        notes.insert("Hẹn", 1.);
        notes.activate(Hit::Field(Field::Body), 2.);
        notes.insert("Nội dung", 3.);
        notes.place(1, false, 4.);
        notes.activate(Hit::Delete, 10.);
        assert_eq!(notes.dialog_preview.as_str(), "Hẹn");
        let scale = notes.dialog_scale(50.).unwrap();
        notes.activate(Hit::Cancel, 50.);
        assert!((notes.dialog_scale(50.).unwrap() - scale).abs() < f64::EPSILON);
        assert_eq!(notes.focus, Some(Field::Body));
        assert_eq!(notes.field.caret, 1);
    }

    #[test]
    fn rejected_new_note_does_not_replace_the_old_selection() {
        let mut notes = opened();
        for _ in 0..MAX_NOTES {
            notes.activate(Hit::New, 0.);
            notes.insert("old", 1.);
        }
        notes.select_all(2.);
        notes.activate(Hit::New, 3.);
        notes.insert("new", 4.);
        assert_eq!(notes.body(), "old");
        assert_eq!(notes.error, Some("notes.limit"));
    }

    #[test]
    fn cancelling_or_undoing_the_first_edit_returns_to_a_draft() {
        let mut notes = opened();
        notes.activate(Hit::Field(Field::Title), 0.);
        notes.insert("title", 1.);
        notes.escape(2.);
        assert!(notes.book.notes.is_empty());
        notes.activate(Hit::Field(Field::Body), 3.);
        notes.insert("body", 4.);
        notes.history_step(false, 5.);
        assert!(notes.book.notes.is_empty());
        notes.history_step(true, 6.);
        assert_eq!(notes.body(), "body");
        notes.leave(7.);
        notes.activate(Hit::Row(0), 8.);
        notes.select_all(9.);
        notes.erase(true, Modifiers::default(), 10.);
        assert_eq!(notes.book.notes.len(), 1);
    }

    #[test]
    fn invalid_reminder_is_discarded_on_blur_and_old_schedule_can_be_cancelled() {
        let mut notes = opened();
        notes.activate(Hit::New, 0.);
        notes.insert("body", 1.);
        notes.book.notes[0].reminder = Some(123);
        notes.activate(Hit::Field(Field::Reminder), 2.);
        notes.insert("25:00", 3.);
        notes.activate(Hit::Remind, 4.);
        assert_eq!(notes.error, Some("notes.invalidTime"));
        notes.blur(5.);
        assert_eq!(notes.text(Field::Reminder), "");
        assert_eq!(notes.next_reminder(), Some(123));
        notes.activate(Hit::ClearReminder, 6.);
        assert_eq!(notes.next_reminder(), None);
    }

    #[test]
    fn group_name_cannot_shadow_a_translated_filter() {
        let mut notes = opened();
        notes.all_label = "All".into();
        notes.activate(Hit::AddGroup, 0.);
        notes.insert("Alle", 1.);
        notes.activate(Hit::Confirm, 2.);
        assert!(notes.book.groups.is_empty());
    }

    #[test]
    fn legacy_notes_keep_their_full_body() {
        let note: Note =
            serde_json::from_str(r#"{"group":null,"text":"Đi chợ","modified":1,"reminder":null}"#)
                .unwrap();
        assert_eq!(note.text, "Đi chợ");
        assert_eq!(note.display_title("Untitled"), "Untitled");
    }

    #[test]
    fn delete_guards_preserve_the_note() {
        let mut notes = opened();
        notes.activate(Hit::New, 1.);
        notes.insert("Đ", 2.);
        notes.activate(Hit::Delete, 10.);
        notes.activate(Hit::Field(Field::Search), 11.);
        notes.activate(Hit::Confirm, 12.);
        assert_eq!(notes.body(), "Đ");
        notes.leave(13.);
        assert!(notes.persistence.dirty_at.is_some_and(|due| due <= 13.));
        assert!(notes.focus.is_none() && notes.selected.is_none());
    }

    #[test]
    fn new_edits_keep_their_deadline_while_an_older_snapshot_is_saving() {
        let mut notes = opened();
        notes.persistence.busy = true;
        notes.activate(Hit::New, 1.);
        notes.insert("A", 2.);
        notes.insert("B", 50.);
        assert_eq!(notes.persistence.dirty_at, Some(50. + SAVE_DELAY));
        assert!(!notes.poll(60.));
        assert_eq!(notes.body(), "AB");
        assert_eq!(notes.persistence.dirty_at, Some(50. + SAVE_DELAY));
    }

    #[test]
    fn simultaneous_reminders_are_delivered_once_in_order() {
        let mut notes = opened();
        for due in [20, 10, 10] {
            notes.book.notes.push(Note {
                group: None,
                title: String::new(),
                text: String::new(),
                modified: 0,
                reminder: Some(due),
            });
        }
        assert_eq!(notes.consume_due(9, 0.), None);
        assert_eq!(notes.consume_due(10, 1.), Some(1));
        assert_eq!(notes.consume_due(10, 2.), Some(2));
        assert_eq!(notes.consume_due(10, 3.), None);
        assert_eq!(notes.next_reminder(), Some(20));
    }

    #[test]
    fn hiding_group_search_does_not_retain_a_previous_selection_glow() {
        let mut notes = opened();
        notes.activate(Hit::New, 0.);
        notes.insert("A", 1.);
        notes.activate(Hit::Field(Field::Search), 500.);
        notes.insert("B", 550.);
        assert!(notes.selected.is_none());
        assert_eq!(notes.pose(Hit::Row(0), 900.).1, 0.);
        notes.activate(Hit::ClearSearch, 920.);
        assert_eq!(notes.visible, [0]);
        notes.activate(Hit::Row(0), 1000.);
        assert!(notes.animating(1010.));
        assert!(!notes.animating(1500.));
    }

    #[test]
    fn reduced_motion_and_disabled_storage_are_respected() {
        let mut notes = Notes::default();
        notes.activate(Hit::New, 0.);
        assert!(!notes.editing());
        notes.persistence.ready = true;
        notes.set_reduced(true);
        notes.activate(Hit::New, 1.);
        notes.hover(Some(Hit::New), 2.);
        assert!(!notes.animating(3.));
    }
}

use crate::motion::{Curve, PressBounce, ValueTween};
use crate::notes_store::{Reply, Store};
use crate::text_field::{Modifiers, TextField, TextMove};
use crate::window::{Glide, Scalar};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;
use zeroize::{Zeroize, Zeroizing};

const MAX_NOTES: usize = 256;
const MAX_TITLE: usize = 256;
const MAX_BODY: usize = 16 * 1024;
const MAX_GROUPS: usize = 32;
const MAX_NAME: usize = 96;
const SAVE_DELAY: f64 = 350.0;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub group: Option<usize>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    pub text: String,
    pub modified: i64,
    pub reminder: Option<i64>,
}

impl Note {
    pub fn display_title<'a>(&'a self, fallback: &'a str) -> &'a str {
        let title = self.title.trim();
        if title.is_empty() { fallback } else { title }
    }

    pub fn excerpt(&self) -> &str {
        let line = self
            .text
            .lines()
            .map(str::trim)
            .find(|s| !s.is_empty())
            .unwrap_or_default();
        &line[..line.floor_char_boundary(line.len().min(MAX_TITLE))]
    }
}

impl Drop for Note {
    fn drop(&mut self) {
        self.title.zeroize();
        self.text.zeroize();
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Book {
    pub groups: Vec<String>,
    pub notes: Vec<Note>,
}

impl Drop for Book {
    fn drop(&mut self) {
        self.groups.zeroize();
    }
}

impl Book {
    pub fn validate(&self) -> crate::Result<()> {
        if self.groups.len() > MAX_GROUPS || self.notes.len() > MAX_NOTES {
            return Err("notes capacity exceeded".into());
        }
        for (idx, group) in self.groups.iter().enumerate() {
            if group.is_empty()
                || group.trim() != group
                || group.len() > MAX_NAME
                || group.chars().any(char::is_control)
                || self.groups[..idx]
                    .iter()
                    .any(|other| other.to_lowercase() == group.to_lowercase())
            {
                return Err("invalid note group".into());
            }
        }
        for note in &self.notes {
            if note.group.is_some_and(|index| index >= self.groups.len())
                || note.title.len() > MAX_TITLE
                || note.title.chars().any(char::is_control)
                || note.text.len() > MAX_BODY
                || note
                    .text
                    .chars()
                    .any(|ch| ch.is_control() && ch != '\n' && ch != '\t')
                || note.modified < 0
                || note
                    .reminder
                    .is_some_and(|when| when <= 0 || when > 253_402_300_799)
            {
                return Err("invalid note".into());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    Search,
    Reminder,
    Group,
    Body,
    Title,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hit {
    Field(Field),
    New,
    AddGroup,
    Group(Option<usize>),
    Row(usize),
    Delete,
    Confirm,
    Cancel,
    Remind,
    ClearReminder,
    ClearSearch,
    Retry,
}

#[derive(Default)]
struct Feedback {
    hover: Scalar,
    lift: ValueTween,
    focus: Scalar,
    bounce: PressBounce,
}

struct Edit {
    text: Zeroizing<String>,
    caret: usize,
    anchor: Option<usize>,
    at_wrap_end: bool,
}

#[derive(Default)]
struct History {
    undo: Vec<Edit>,
    redo: Vec<Edit>,
}

impl History {
    fn record(&mut self, edit: Edit) {
        if self.undo.len() >= 64 {
            self.undo.remove(0);
        }
        self.undo.push(edit);
        self.redo.clear();
    }
}

#[derive(Default)]
pub struct Persistence {
    pub ready: bool,
    pub failed: bool,
    pub conflict: bool,
    store: Option<Store>,
    dirty_at: Option<f64>,
    busy: bool,
    retry: bool,
}

struct ReadingPosition {
    caret: usize,
    at_wrap_end: bool,
    scroll: f64,
}

#[derive(Default)]
pub struct Editor {
    positions: Vec<Option<ReadingPosition>>,
    title_seed: Option<String>,
    original_title: Option<(Zeroizing<String>, i64)>,
    body_history: History,
    title_history: History,
    newly_created: bool,
    pub draft: bool,
    pub follow_caret: bool,
    pub at_wrap_end: bool,
    pub layout_revision: u64,
    pub body_scroll: ValueTween,
}

impl Editor {
    fn history(&mut self, field: Field) -> Option<&mut History> {
        match field {
            Field::Body => Some(&mut self.body_history),
            Field::Title => Some(&mut self.title_history),
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct Notes {
    pub editor: Editor,
    pub persistence: Persistence,
    pub book: Book,
    pub error: Option<&'static str>,
    pub visible: Vec<usize>,
    pub selected: Option<usize>,
    pub group: Option<usize>,
    pub all_label: String,
    pub untitled_label: String,
    pub focus: Option<Field>,
    pub field: TextField,
    pub pending_char: Option<u16>,
    pub confirming: bool,
    pub dialog_preview: Zeroizing<String>,
    dialog_start: Option<(f64, f64)>,
    pub(crate) dialog_morph: crate::menu_motion::DialogMorph,
    reminder: Zeroizing<String>,
    pub search: Zeroizing<String>,
    pub group_name: Zeroizing<String>,
    pub reduced: bool,
    pub list_scroll: ValueTween,
    pub group_scroll: ValueTween,
    pub group_indicator: Glide,
    pub row_indicator: Glide,
    pub row_hover: Glide,
    pub leaving: bool,
    feedback: HashMap<Hit, Feedback>,
}

pub fn unix_now() -> i64 {
    crate::usage_view::now_seconds().unwrap_or_else(|error| {
        crate::media::report(format_args!("Read notes clock: {error}"));
        0
    })
}

fn next_local_time(hour: &str, minute: &str, now: i64) -> Option<i64> {
    if !(1..=2).contains(&hour.len())
        || minute.len() != 2
        || !hour
            .bytes()
            .chain(minute.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let (hour, minute) = (hour.parse::<u16>().ok()?, minute.parse::<u16>().ok()?);
    if hour >= 24 || minute >= 60 {
        return None;
    }
    let mut candidate = now - now.rem_euclid(60);
    for _ in 0..4 {
        let local = crate::settings_editor::local_system_time(candidate.checked_mul(1000)?)?;
        let delta = (i64::from(hour) - i64::from(local.wHour)) * 60 + i64::from(minute)
            - i64::from(local.wMinute);
        if delta == 0 && candidate > now {
            return Some(candidate);
        }
        let next = candidate.checked_add(delta * 60)?;
        candidate = if next <= now {
            next.checked_add(86400)?
        } else {
            next
        };
    }

    None
}

fn parse_reminder(value: &str, now: i64) -> Option<i64> {
    if now <= 0 {
        return None;
    }
    let value = value.trim().to_ascii_lowercase();
    let time = value.strip_prefix("at ").unwrap_or(&value);
    if let Some((hour, minute)) = time.split_once(':') {
        return next_local_time(hour, minute, now);
    }
    let duration = value.strip_prefix("in ").unwrap_or(&value);
    let (digits, unit) = if let Some(minutes) = duration.strip_suffix('m') {
        (minutes, 60)
    } else {
        (duration.strip_suffix('h')?, 3600)
    };
    let digits = digits.trim();
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let seconds = digits.parse::<i64>().ok()?.checked_mul(unit)?;
    if !(1..=31_536_000).contains(&seconds) {
        return None;
    }
    now.checked_add(seconds)
}

fn reserved_group(name: &str) -> bool {
    static LABELS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    let labels = LABELS.get_or_init(|| {
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        locale
            .available_languages()
            .into_iter()
            .map(|entry| {
                locale.set_language(&entry.code);
                locale.get("notes.all").to_lowercase()
            })
            .collect()
    });
    labels.contains(&name.to_lowercase())
}

impl Notes {
    #[cfg(test)]
    pub(crate) fn open_for_test(profile: &std::path::Path) -> crate::Result<Self> {
        let mut notes = Self::default();
        notes.persistence.store = Some(Store::open(profile)?);
        notes.persistence.busy = true;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !notes.poll(0.) {
            if std::time::Instant::now() >= deadline {
                return Err("notes worker startup timed out".into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(notes)
    }

    pub fn start(&mut self) {
        self.persistence.failed = false;
        match crate::settings::profile_path().and_then(|profile| Store::open(&profile)) {
            Ok(store) => {
                self.persistence.store = Some(store);
                self.persistence.busy = true;
            }
            Err(error) => {
                self.persistence.failed = true;
                crate::media::report(format_args!("Start notes: {error}"));
            }
        }
    }

    fn changed(&mut self, now: f64) {
        self.persistence.dirty_at = Some(now + SAVE_DELAY);
    }

    fn receive(&mut self, reply: Reply, now: f64) {
        match reply {
            Reply::Opened(book) => {
                self.book = book;
                self.persistence.ready = true;
                self.select(None, now);
                self.filter(now);
            }
            Reply::Saved => {
                self.persistence.conflict = false;
                self.persistence.failed = false;
            }
            Reply::Failed | Reply::Conflict => {
                self.persistence.conflict = matches!(reply, Reply::Conflict);
                self.persistence.failed = true;
                if self.confirming || self.focus == Some(Field::Reminder) {
                    self.blur(now);
                }
            }
        }
    }

    pub fn poll(&mut self, now: f64) -> bool {
        if !self.confirming && self.dialog_elapsed(now).is_none() {
            self.dialog_start = None;
            if !self.dialog_preview.is_empty() {
                self.dialog_preview.zeroize();
            }
        }
        let mut changed = false;
        if self.persistence.busy
            && let Some(store) = &self.persistence.store
        {
            let reply = match store.replies.try_recv() {
                Ok(reply) => reply,
                Err(crossbeam_channel::TryRecvError::Empty) => return false,
                Err(crossbeam_channel::TryRecvError::Disconnected) => Reply::Failed,
            };
            self.persistence.busy = false;
            changed = true;
            self.receive(reply, now);
        }
        if self.persistence.ready
            && !self.persistence.busy
            && self
                .persistence
                .dirty_at
                .is_some_and(|deadline| deadline <= now)
        {
            self.persistence.dirty_at = None;
            let retry = std::mem::take(&mut self.persistence.retry);
            self.persistence.busy = self
                .persistence
                .store
                .as_ref()
                .is_some_and(|store| store.save(&self.book, retry));
            if !self.persistence.busy {
                self.persistence.failed = true;
                if self.confirming || self.focus == Some(Field::Reminder) {
                    self.blur(now);
                }
            }
            changed = true;
        }
        changed
    }

    pub fn delay(&self, now: f64, show: bool) -> Option<Duration> {
        let save = if self.persistence.busy {
            Some(50.0)
        } else {
            self.persistence.dirty_at.map(|end| end - now)
        };
        let blink = (self.focus.is_some() && !self.reduced).then(|| self.field.caret_delay(now));
        let due = show.then(|| self.next_reminder()).flatten().map(|time| {
            let seconds = time.saturating_sub(unix_now()).clamp(0, 60);
            f64::from(u32::try_from(seconds).unwrap_or_default()) * 1000.0
        });
        [save, blink, due]
            .into_iter()
            .flatten()
            .map(|ms| Duration::from_secs_f64(ms.max(1.0) / 1000.0))
            .min()
    }

    pub fn next_reminder(&self) -> Option<i64> {
        self.book
            .notes
            .iter()
            .filter_map(|note| note.reminder)
            .min()
    }

    pub fn consume_due(&mut self, timestamp: i64, now: f64) -> Option<usize> {
        let due = self.next_reminder().filter(|&due| due <= timestamp)?;
        let index = self
            .book
            .notes
            .iter()
            .position(|note| note.reminder == Some(due))?;
        self.book.notes[index].reminder = None;
        self.changed(now);
        self.persistence.dirty_at = Some(now);
        Some(index)
    }

    pub fn open_reminder(&mut self, index: usize, now: f64) {
        if index < self.book.notes.len() {
            self.leave(now);
            self.select(Some(index), now);
            self.reveal_selection(crate::canvas::layout_count(index));
        }
    }

    fn reveal_selection(&mut self, offset: f64) {
        let Some(slot) = self
            .visible
            .iter()
            .position(|&id| Some(id) == self.selected)
        else {
            return;
        };
        let first = slot.saturating_sub(3);
        let last = slot.min(self.visible.len().saturating_sub(4));
        self.list_scroll = ValueTween::snap(
            offset.clamp(
                crate::canvas::layout_count(first),
                crate::canvas::layout_count(last),
            ),
            Curve::AppleOut,
        );
    }

    pub fn set_reduced(&mut self, reduced: bool) {
        self.reduced = reduced;
        if reduced {
            self.feedback.clear();
            self.dialog_start = None;
            for glide in [
                &mut self.row_indicator,
                &mut self.row_hover,
                &mut self.group_indicator,
            ] {
                if glide.alpha.target() > 0. {
                    glide.snap_to(Some((glide.y.target(), glide.height.target())));
                } else {
                    glide.clear();
                }
            }
            for scroll in [
                &mut self.list_scroll,
                &mut self.editor.body_scroll,
                &mut self.group_scroll,
            ] {
                *scroll = ValueTween::snap(scroll.value(f64::MAX), Curve::AppleOut);
            }
        }
    }

    fn dialog_elapsed(&self, now: f64) -> Option<f64> {
        let elapsed = (now - self.dialog_start?.0) / 1000.;
        let duration = if self.confirming {
            crate::dialogs::CONFIRM_OPEN
        } else {
            crate::dialogs::CONFIRM_CLOSE
        };
        (elapsed < duration).then_some(elapsed)
    }

    pub fn dialog_scale(&self, now: f64) -> Option<f64> {
        match self.dialog_elapsed(now) {
            Some(t) => Some(
                self.dialog_start?.1 * crate::dialogs::confirmation_pose(t, !self.confirming).scale,
            ),
            None => self.confirming.then_some(1.),
        }
    }

    pub fn animating(&self, now: f64) -> bool {
        self.list_scroll.animating(now)
            || self.group_scroll.animating(now)
            || self.group_indicator.moving(now)
            || self.row_indicator.moving(now)
            || self.row_hover.moving(now)
            || self.dialog_elapsed(now).is_some()
            || self.editor.body_scroll.animating(now)
            || self
                .feedback
                .values()
                .any(|f| f.bounce.animating(now) || f.hover.moving(now) || f.focus.moving(now))
    }

    pub fn pose(&self, hit: Hit, now: f64) -> (f64, f64, f64) {
        let active = match hit {
            Hit::Group(group) => self.group == group,
            Hit::Row(index) => self.selected == Some(index),
            Hit::Field(field) => self.focus == Some(field),
            _ => false,
        };
        let Some(item) = self.feedback.get(&hit) else {
            return (0., f64::from(active), 1.);
        };
        let focus = if item.focus.moving(now) {
            item.focus.value(now)
        } else {
            f64::from(active)
        };
        let rest = if self.reduced || matches!(hit, Hit::Field(_) | Hit::Row(_)) {
            1.0
        } else {
            1.0 + 0.04 * item.lift.value(now)
        };
        (item.hover.value(now), focus, item.bounce.scale(now, rest))
    }

    pub fn hover(&mut self, hit: Option<Hit>, now: f64) -> bool {
        if let Some(key) = hit {
            self.feedback.entry(key).or_default();
        }
        let mut changed = false;
        for (key, state) in &mut self.feedback {
            let target = f64::from(Some(*key) == hit);
            changed |= (state.hover.target() - target).abs() > f64::EPSILON;
            state
                .lift
                .set_button(target, now, if self.reduced { 0.0 } else { 150.0 });
            state
                .hover
                .set(target, now, if self.reduced { 0. } else { 150. });
        }
        changed
    }

    pub fn hovered_row(&self) -> Option<usize> {
        self.feedback.iter().find_map(|(hit, state)| match hit {
            Hit::Row(index) if state.hover.target() > 0. => Some(*index),
            _ => None,
        })
    }

    fn highlight(&mut self, hit: Hit, now: f64) {
        self.feedback.entry(hit).or_default();
        for (key, state) in &mut self.feedback {
            if std::mem::discriminant(key) == std::mem::discriminant(&hit) {
                state.focus.set(
                    f64::from(*key == hit),
                    now,
                    if self.reduced { 0. } else { 200. },
                );
            }
        }
    }

    pub fn hold_button(&mut self, hit: Hit, point: (f64, f64), now: f64) {
        if !matches!(hit, Hit::Field(_)) {
            let bounce = &mut self.feedback.entry(hit).or_default().bounce;
            bounce.hold(now, 0.92, self.reduced);
            bounce.drag(point);
        }
    }

    pub fn drag_button(&mut self, hit: Hit, point: (f64, f64)) -> bool {
        self.feedback
            .get_mut(&hit)
            .is_some_and(|f| f.bounce.drag(point))
    }

    pub fn release_button(&mut self, hit: Hit, now: f64) {
        if let Some(item) = self.feedback.get_mut(&hit) {
            item.bounce.release(now);
        }
    }

    pub fn button_transform(&self, hit: Hit, now: f64) -> crate::motion::ButtonTransform {
        crate::motion::ButtonTransform {
            scale: self.pose(hit, now).2,
            offset: self
                .feedback
                .get(&hit)
                .map_or((0.0, 0.0), |item| item.bounce.offset(now)),
        }
    }

    pub fn press(&mut self, hit: Hit, now: f64) {
        let item = self.feedback.entry(hit).or_default();
        item.bounce.trigger(now, 0.92, self.reduced);
    }

    pub fn begin_exit(&mut self, now: f64) {
        self.blur(now);
        self.leaving = true;
        if self.persistence.dirty_at.is_some() {
            self.persistence.dirty_at = Some(now);
        }
    }

    pub fn leave(&mut self, now: f64) {
        self.begin_exit(now);
        self.leaving = false;
        self.search.zeroize();
        self.group = None;
        self.group_scroll = ValueTween::default();
        self.group_indicator.clear();
        self.row_indicator.clear();
        self.row_hover.clear();
        self.dialog_start = None;
        self.dialog_preview.zeroize();
        self.select(None, now);
        self.filter(now);
        self.feedback.clear();
    }

    pub fn blur(&mut self, now: f64) {
        if let Some(field) = self.focus.take() {
            if field == Field::Body
                && let Some(index) = self.selected
            {
                self.editor
                    .positions
                    .resize_with(self.book.notes.len(), || None);
                self.editor.positions[index] = Some(ReadingPosition {
                    caret: self.field.caret,
                    at_wrap_end: self.editor.at_wrap_end,
                    scroll: self.editor.body_scroll.value(f64::MAX),
                });
            }
            self.editor.title_seed = None;
            self.editor.original_title = None;
            self.feedback
                .entry(Hit::Field(field))
                .or_default()
                .focus
                .set(0., now, if self.reduced { 0. } else { 180. });
        }
        self.field.reset(now);
        self.editor.at_wrap_end = false;
        self.pending_char = None;
        if self.confirming {
            let scale = self.dialog_scale(now).unwrap_or(1.);
            self.confirming = false;
            self.dialog_morph.close(now);
            self.dialog_start = (!self.reduced).then_some((now, scale));
            if self.reduced {
                self.dialog_preview.zeroize();
            }
        }
        self.reminder.zeroize();
        self.group_name.zeroize();
        self.error = None;
    }

    pub fn editing(&self) -> bool {
        self.focus.is_some() || self.confirming
    }

    pub fn escape(&mut self, now: f64) {
        if self.confirming {
            self.focus(Field::Body, now);
            return;
        }
        if self.focus == Some(Field::Title)
            && let Some(index) = self.selected
            && let Some((mut title, modified)) = self.editor.original_title.take()
            && self.book.notes[index].title != *title
        {
            let note = &mut self.book.notes[index];
            std::mem::swap(&mut note.title, &mut title);
            note.modified = modified;
            self.editor.title_history = History::default();
            self.restore_empty_draft(now);
            self.changed(now);
        }
        if self.focus == Some(Field::Search) && !self.search.is_empty() {
            self.search.zeroize();
            self.filter(now);
        }
        self.blur(now);
    }

    pub fn selected_note(&self) -> Option<&Note> {
        self.selected.and_then(|i| self.book.notes.get(i))
    }

    pub fn body(&self) -> &str {
        self.selected_note().map_or("", |note| note.text.as_str())
    }

    pub fn text(&self, field: Field) -> &str {
        match field {
            Field::Body => self.body(),
            Field::Title => self
                .editor
                .title_seed
                .as_deref()
                .unwrap_or_else(|| self.selected_note().map_or("", |note| note.title.as_str())),
            Field::Reminder => &self.reminder,
            Field::Search => &self.search,
            Field::Group => &self.group_name,
        }
    }

    fn filter(&mut self, now: f64) {
        let query = Zeroizing::new(self.search.trim().to_lowercase());
        self.visible = self
            .book
            .notes
            .iter()
            .enumerate()
            .filter(|(_, note)| {
                (self.group.is_none() || self.group == note.group)
                    && (query.is_empty()
                        || Zeroizing::new(note.title.to_lowercase()).contains(query.as_str())
                        || Zeroizing::new(note.text.to_lowercase()).contains(query.as_str()))
            })
            .map(|(index, _)| index)
            .collect();
        if self
            .selected
            .is_some_and(|idx| !self.visible.contains(&idx))
        {
            self.select(None, now);
        }
        self.list_scroll = ValueTween::default();
        self.reveal_selection(0.);
    }

    fn select(&mut self, index: Option<usize>, now: f64) {
        if self.selected != index || self.editor.draft {
            self.editor.newly_created = false;
            self.editor.body_history = History::default();
            self.editor.title_history = History::default();
        }
        if let Some(old) = self.selected
            && let Some(row) = self.feedback.get_mut(&Hit::Row(old))
        {
            row.focus.set(0., now, if self.reduced { 0. } else { 200. });
        }
        self.selected = index;
        self.editor.draft = false;
        self.confirming = false;
        let scroll = index
            .and_then(|i| self.editor.positions.get(i)?.as_ref())
            .map_or(0., |position| position.scroll);
        self.editor.body_scroll = ValueTween::snap(scroll, Curve::AppleOut);
        self.editor.layout_revision = self.editor.layout_revision.wrapping_add(1);
        if let Some(id) = index {
            self.highlight(Hit::Row(id), now);
        }
    }

    fn focus(&mut self, field: Field, now: f64) {
        if self.focus != Some(field) {
            self.blur(now);
            self.focus = Some(field);
            if field == Field::Title
                && let Some(index) = self.selected
            {
                let note = &self.book.notes[index];
                self.editor.original_title =
                    Some((Zeroizing::new(note.title.clone()), note.modified));
                if note.title.trim().is_empty() && !self.untitled_label.is_empty() {
                    self.editor.title_seed = Some(self.untitled_label.clone());
                    self.field.anchor = Some(0);
                }
            }
            self.field.caret = self.text(field).len();
            if field == Field::Body
                && let Some(index) = self.selected
                && let Some(Some(position)) = self.editor.positions.get(index)
            {
                self.field.caret = self
                    .body()
                    .floor_char_boundary(position.caret.min(self.body().len()));
                self.editor.at_wrap_end = position.at_wrap_end;
            }
            self.editor.follow_caret = matches!(field, Field::Body | Field::Title);
            self.highlight(Hit::Field(field), now);
        }
    }

    pub fn activate(&mut self, hit: Hit, now: f64) {
        if hit == Hit::Retry && self.persistence.failed {
            if self.persistence.ready {
                self.persistence.retry = self.persistence.conflict;
                self.changed(now);
                self.persistence.dirty_at = Some(now);
            } else {
                self.start();
            }
            return;
        }
        if !self.persistence.ready {
            return;
        }
        self.error = None;
        match hit {
            Hit::Field(field @ (Field::Body | Field::Title))
                if self.selected.is_none() && !self.editor.draft =>
            {
                self.navigate(Hit::New, now);
                if self.editor.draft {
                    self.focus(field, now);
                }
            }
            Hit::Field(field) => self.focus(field, now),
            Hit::ClearSearch => {
                self.search.zeroize();
                self.filter(now);
                self.focus(Field::Search, now);
                self.field.reset(now);
            }
            Hit::New | Hit::AddGroup | Hit::Group(_) | Hit::Row(_) => self.navigate(hit, now),
            _ => self.note_action(hit, now),
        }
    }

    fn navigate(&mut self, hit: Hit, now: f64) {
        match hit {
            Hit::New if self.book.notes.len() < MAX_NOTES => {
                self.blur(now);
                self.search.zeroize();
                self.filter(now);
                self.select(None, now);
                self.editor.draft = true;
                self.focus(Field::Body, now);
            }
            Hit::AddGroup if self.book.groups.len() < MAX_GROUPS => {
                self.focus(Field::Group, now);
            }
            Hit::AddGroup | Hit::New => {
                self.blur(now);
                self.error = Some("notes.limit");
            }
            Hit::Group(group) if group.is_none_or(|i| i < self.book.groups.len()) => {
                self.blur(now);
                self.feedback
                    .entry(Hit::Group(self.group))
                    .or_default()
                    .focus = Scalar::new(1.);
                self.group = group;
                self.highlight(hit, now);
                self.filter(now);
            }
            Hit::Row(index) if self.visible.contains(&index) => {
                if self.selected != Some(index) {
                    self.blur(now);
                    self.select(Some(index), now);
                }
                self.focus(Field::Body, now);
            }
            _ => {}
        }
    }

    fn note_action(&mut self, hit: Hit, now: f64) {
        match hit {
            Hit::ClearReminder | Hit::Remind => {
                let Some(index) = self.selected else { return };
                if hit == Hit::Remind && self.reminder.trim().is_empty() {
                    self.focus(Field::Reminder, now);
                    return;
                }
                let due = if hit == Hit::ClearReminder {
                    None
                } else if let Some(time) = parse_reminder(&self.reminder, unix_now()) {
                    Some(time)
                } else {
                    self.error = Some("notes.invalidTime");
                    return;
                };
                self.book.notes[index].reminder = due;
                self.blur(now);
                self.changed(now);
            }
            Hit::Delete if !self.persistence.failed => {
                let Some(index) = self.selected else { return };
                self.blur(now);
                let note = &self.book.notes[index];
                let excerpt = note.excerpt();
                let fallback = if excerpt.is_empty() {
                    self.untitled_label.as_str()
                } else {
                    excerpt
                };
                self.dialog_preview = Zeroizing::new(note.display_title(fallback).to_owned());
                self.confirming = true;
                self.dialog_morph.open(now);
                self.dialog_start = (!self.reduced).then_some((now, 1.));
            }
            Hit::Confirm if self.confirming => {
                if let Some(index) = self.selected {
                    self.blur(now);
                    let slot = self.visible.iter().position(|&id| id == index).unwrap_or(0);
                    let offset = self.list_scroll.value(now);
                    self.book.notes.remove(index);
                    if index < self.editor.positions.len() {
                        self.editor.positions.remove(index);
                    }
                    self.feedback.retain(|hit, _| !matches!(hit, Hit::Row(_)));
                    self.select(None, now);
                    self.filter(now);
                    if let Some(&next) = self.visible.get(slot).or_else(|| self.visible.last()) {
                        self.select(Some(next), now);
                        self.reveal_selection(offset);
                    }
                    self.changed(now);
                }
            }
            Hit::Confirm if self.focus == Some(Field::Group) => self.add_group(now),
            Hit::Cancel => self.escape(now),
            _ => {}
        }
    }

    fn add_group(&mut self, now: f64) {
        let name = self.group_name.trim();
        if name.is_empty()
            || self.book.groups.len() >= MAX_GROUPS
            || reserved_group(name)
            || std::iter::once(&self.all_label)
                .chain(&self.book.groups)
                .any(|used| used.to_lowercase() == name.to_lowercase())
        {
            self.error = Some("notes.invalidGroup");
            return;
        }
        self.book.groups.push(name.to_owned());
        self.search.zeroize();
        self.activate(Hit::Group(Some(self.book.groups.len() - 1)), now);
        self.changed(now);
    }

    pub fn place(&mut self, byte: usize, extend: bool, now: f64) {
        if let Some(field) = self.focus {
            let mut cursor = std::mem::take(&mut self.field);
            cursor.place(self.text(field), (byte, now), extend);
            self.field = cursor;
            self.editor.at_wrap_end = false;
            self.editor.follow_caret = true;
        }
    }

    pub fn move_cursor(&mut self, dir: TextMove, mods: Modifiers, now: f64) {
        if let Some(field) = self.focus {
            let mut cursor = std::mem::take(&mut self.field);
            cursor.move_cursor(self.text(field), (dir, mods), now);
            self.field = cursor;
            self.editor.at_wrap_end = false;
            self.editor.follow_caret = true;
        }
    }

    pub fn select_all(&mut self, now: f64) {
        if let Some(field) = self.focus {
            self.editor.at_wrap_end = false;
            self.field.anchor = Some(0);
            self.field.caret = self.text(field).len();
            self.field.blink_start = now;
            self.editor.follow_caret = true;
        }
    }

    pub fn select_word(&mut self, now: f64) {
        if let Some(field) = self.focus {
            let mut cursor = std::mem::take(&mut self.field);
            cursor.select_word(self.text(field), now);
            self.editor.at_wrap_end = false;
            self.editor.follow_caret = true;
            self.field = cursor;
        }
    }

    pub fn selected_text(&self) -> &str {
        self.focus
            .map_or("", |field| self.field.selected_text(self.text(field)))
    }

    fn snapshot(&self, field: Field) -> Option<Edit> {
        let note = self.selected_note()?;
        let text = match field {
            Field::Body => &note.text,
            Field::Title => &note.title,
            _ => return None,
        };
        Some(Edit {
            text: Zeroizing::new(text.clone()),
            caret: self.field.caret_pos(text),
            anchor: self.field.anchor,
            at_wrap_end: self.editor.at_wrap_end,
        })
    }

    pub fn history_step(&mut self, redo: bool, now: f64) {
        let Some(field) = self.focus else { return };
        if redo
            && self.editor.draft
            && self
                .editor
                .history(field)
                .is_some_and(|h| !h.redo.is_empty())
        {
            self.commit_draft(now);
        }
        let Some(current) = self.snapshot(field) else {
            return;
        };
        let Some(history) = self.editor.history(field) else {
            return;
        };
        let (from, to) = if redo {
            (&mut history.redo, &mut history.undo)
        } else {
            (&mut history.undo, &mut history.redo)
        };
        let Some(mut edit) = from.pop() else { return };
        to.push(current);
        self.editor.title_seed = None;
        if let Some(text) = self.buffer(field) {
            std::mem::swap(text, &mut edit.text);
            self.edited(field, None, now);
            self.place(edit.caret, false, now);
            self.field.anchor = edit.anchor;
            self.editor.at_wrap_end = edit.at_wrap_end;
            if !redo {
                self.restore_empty_draft(now);
            }
        }
    }

    fn restore_empty_draft(&mut self, now: f64) {
        if !self.editor.newly_created || self.selected != Some(0) {
            return;
        }
        let note = &self.book.notes[0];
        if !note.title.is_empty() || !note.text.is_empty() || note.reminder.is_some() {
            return;
        }
        self.book.notes.remove(0);
        self.editor.positions.remove(0);
        self.feedback.retain(|hit, _| !matches!(hit, Hit::Row(_)));
        self.selected = None;
        self.editor.newly_created = false;
        self.editor.draft = true;
        self.editor.layout_revision = self.editor.layout_revision.wrapping_add(1);
        self.filter(now);
    }

    fn commit_draft(&mut self, now: f64) {
        self.search.zeroize();
        self.editor.positions.insert(0, None);
        self.feedback.retain(|hit, _| !matches!(hit, Hit::Row(_)));
        self.book.notes.insert(
            0,
            Note {
                group: self.group,
                title: String::new(),
                text: String::new(),
                modified: unix_now(),
                reminder: None,
            },
        );
        let body_history = std::mem::take(&mut self.editor.body_history);
        let title_history = std::mem::take(&mut self.editor.title_history);
        self.select(Some(0), now);
        self.editor.body_history = body_history;
        self.editor.title_history = title_history;
        self.editor.newly_created = true;
        if self.focus == Some(Field::Title) {
            self.editor.original_title =
                Some((Zeroizing::new(String::new()), self.book.notes[0].modified));
        }
        self.filter(now);
    }

    fn normalize_input(field: Field, input: &str) -> Zeroizing<String> {
        let mut clean = Zeroizing::new(String::with_capacity(input.len()));
        let mut chars = input.chars().peekable();
        while let Some(ch) = chars.next() {
            let ch = if ch == '\r' {
                chars.next_if_eq(&'\n');
                '\n'
            } else {
                ch
            };
            if matches!(ch, '\n' | '\t') {
                clean.push(if field == Field::Body { ch } else { ' ' });
            } else if !ch.is_control() {
                clean.push(ch);
            }
        }
        clean
    }

    pub fn insert(&mut self, input: &str, now: f64) {
        let Some(field) = self.focus else { return };
        let capacity = match field {
            Field::Body => MAX_BODY,
            Field::Title => MAX_TITLE,
            Field::Group => MAX_NAME,
            _ => 256,
        };
        if input.len() > capacity * 2 {
            self.error = Some("notes.limit");
            return;
        }
        let clean = Self::normalize_input(field, input);
        if clean.is_empty() {
            return;
        }
        let text = self.text(field);
        let range = self.field.selection(text);
        if text.len() - range.len() + clean.len() > capacity {
            self.error = Some("notes.limit");
            return;
        }
        if matches!(field, Field::Body | Field::Title) && self.editor.draft {
            self.commit_draft(now);
        }
        let caret = range.start + clean.len();
        let previous = self.snapshot(field);
        if let Some(text) = self.buffer(field) {
            text.replace_range(range, &clean);
            self.place(caret, false, now);
            self.edited(field, previous, now);
        }
    }

    pub fn erase(&mut self, back: bool, mods: Modifiers, now: f64) {
        let Some(field) = self.focus else { return };
        let previous = self.snapshot(field);
        let mut cursor = std::mem::take(&mut self.field);
        let changed = self.buffer(field).is_some_and(|text| {
            if back {
                cursor.backspace(text, mods.control, now)
            } else {
                cursor.delete(text, mods.control, now)
            }
        });
        self.field = cursor;
        if changed {
            self.edited(field, previous, now);
        }
    }

    fn buffer(&mut self, field: Field) -> Option<&mut String> {
        match field {
            Field::Body => Some(&mut self.book.notes.get_mut(self.selected?)?.text),
            Field::Group => Some(&mut self.group_name),
            Field::Reminder => Some(&mut self.reminder),
            Field::Search => Some(&mut self.search),
            Field::Title if self.editor.title_seed.is_some() => self.editor.title_seed.as_mut(),
            Field::Title => Some(&mut self.book.notes.get_mut(self.selected?)?.title),
        }
    }

    fn edited(&mut self, field: Field, previous: Option<Edit>, now: f64) {
        self.error = None;
        self.editor.at_wrap_end = false;
        self.editor.follow_caret = true;
        match field {
            Field::Body | Field::Title => {
                if let Some(previous) = previous
                    && let Some(history) = self.editor.history(field)
                {
                    history.record(previous);
                }
                if let Some(index) = self.selected {
                    if let Some(title) = self.editor.title_seed.take() {
                        self.book.notes[index].title = title;
                    }
                    self.book.notes[index].modified = unix_now();
                }
                if !self.search.is_empty() {
                    self.search.zeroize();
                    self.filter(now);
                }
                if field == Field::Body {
                    self.editor.layout_revision = self.editor.layout_revision.wrapping_add(1);
                }
                self.changed(now);
            }
            Field::Search => self.filter(now),
            _ => {}
        }
    }
}

impl Drop for Notes {
    fn drop(&mut self) {
        if self.persistence.ready
            && (self.persistence.dirty_at.is_some() || self.persistence.failed)
            && let Some(store) = &mut self.persistence.store
        {
            store.finish(&self.book);
        }
    }
}
