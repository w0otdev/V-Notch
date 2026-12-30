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
        notes.activate(Hit::Field(Field::Reminder), 4.);
        notes.insert("10m", 5.);
        notes.activate(Hit::Remind, 6.);
        let due = notes.book.notes[0].reminder.unwrap();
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
    fn invalid_or_zero_times_never_schedule_and_past_hours_roll_forward() {
        let now = 1_735_732_800;
        assert_eq!(parse_reminder("in 10m", now), Some(now + 600));
        assert_eq!(parse_reminder("1h", now), Some(now + 3600));
        for text in [
            "",
            "-1m",
            "0m",
            "25:61",
            "1:99",
            "99999999999999999h",
            "foo",
        ] {
            assert!(parse_reminder(text, now).is_none());
        }
        let time = crate::settings_editor::local_system_time(now * 1000).unwrap();
        let same = format!("at {:02}:{:02}", time.wHour, time.wMinute);
        assert!(parse_reminder(&same, now).unwrap() > now);
    }

    #[test]
    fn reminder_validation_cancellation_and_delete_guards_preserve_the_note() {
        let mut notes = opened();
        notes.activate(Hit::New, 1.);
        notes.insert("Đ", 2.);
        notes.activate(Hit::Field(Field::Reminder), 3.);
        notes.insert("1h", 4.);
        notes.activate(Hit::Remind, 5.);
        let due = notes.next_reminder();
        assert!(due.is_some());
        notes.activate(Hit::Field(Field::Reminder), 6.);
        notes.insert("25:00", 7.);
        notes.activate(Hit::Remind, 8.);
        assert_eq!(notes.error, Some("notes.invalidTime"));
        assert_eq!(notes.next_reminder(), due);
        notes.activate(Hit::ClearReminder, 9.);
        assert_eq!(notes.next_reminder(), None);
        notes.activate(Hit::Delete, 10.);
        notes.activate(Hit::Field(Field::Search), 11.);
        notes.activate(Hit::Confirm, 12.);
        assert_eq!(notes.body(), "Đ");
        notes.leave(13.);
        assert!(notes.persistence.dirty_at.is_some_and(|due| due <= 13.));
        assert!(notes.focus.is_none() && notes.selected.is_none());
    }

    #[test]
    fn reminder_edit_can_be_abandoned_without_clearing_the_saved_time() {
        let mut notes = opened();
        notes.activate(Hit::New, 0.);
        notes.insert("Đề mục", 1.);
        notes.activate(Hit::Remind, 2.);
        assert_eq!(notes.focus, Some(Field::Reminder));
        assert!(notes.error.is_none());
        notes.insert("1h", 3.);
        notes.activate(Hit::Remind, 4.);
        let saved = notes.next_reminder();
        assert!(saved.is_some());
        notes.activate(Hit::Field(Field::Reminder), 5.);
        notes.insert("20m", 6.);
        notes.escape(7.);
        assert!(notes.reminder.is_empty());
        assert_eq!(notes.next_reminder(), saved);
        notes.activate(Hit::ClearReminder, 8.);
        assert!(notes.next_reminder().is_none());
        assert_eq!(notes.body(), "Đề mục");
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
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;
use zeroize::{Zeroize, Zeroizing};

const MAX_NOTES: usize = 256;
const MAX_BODY: usize = 16 * 1024;
const MAX_GROUPS: usize = 32;
const MAX_NAME: usize = 96;
const SAVE_DELAY: f64 = 350.0;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub group: Option<usize>,
    pub text: String,
    pub modified: i64,
    pub reminder: Option<i64>,
}

impl Drop for Note {
    fn drop(&mut self) {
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
    Group,
    Body,
    Reminder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hit {
    Field(Field),
    New,
    AddGroup,
    Group(Option<usize>),
    Row(usize),
    Remind,
    ClearReminder,
    Delete,
    Confirm,
    Cancel,
    ClearSearch,
    Retry,
}

struct Feedback {
    hover: ValueTween,
    focus: ValueTween,
    bounce: PressBounce,
}

impl Default for Feedback {
    fn default() -> Self {
        Self {
            hover: ValueTween::snap(0., Curve::AppleOut),
            focus: ValueTween::snap(0., Curve::AppleOut),
            bounce: PressBounce::default(),
        }
    }
}

#[derive(Default)]
pub struct Persistence {
    pub ready: bool,
    pub failed: bool,
    store: Option<Store>,
    dirty_at: Option<f64>,
    busy: bool,
}

#[derive(Default)]
pub struct Editor {
    pub draft: bool,
    pub follow_caret: bool,
    pub at_wrap_end: bool,
    pub layout_revision: u64,
    pub body_scroll: ValueTween,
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
    pub focus: Option<Field>,
    pub field: TextField,
    pub pending_char: Option<u16>,
    pub confirming: bool,
    pub search: Zeroizing<String>,
    pub group_name: Zeroizing<String>,
    pub reminder: Zeroizing<String>,
    pub reduced: bool,
    pub list_scroll: ValueTween,
    pub group_scroll: ValueTween,
    pub reveal: ValueTween,
    pub list_reveal: ValueTween,
    pub group_reveal: ValueTween,
    pub footer_reveal: ValueTween,
    pub confirm_reveal: ValueTween,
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
                self.group_reveal = self.entrance(now);
                self.footer_reveal = self.entrance(now);
                self.select(None, now);
                self.filter(now);
            }
            Reply::Saved => {
                self.persistence.failed = false;
            }
            Reply::Failed => {
                self.persistence.failed = true;
                if self.confirming {
                    self.blur(now);
                }
            }
        }
    }

    pub fn poll(&mut self, now: f64) -> bool {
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
            self.persistence.busy = self
                .persistence
                .store
                .as_ref()
                .is_some_and(|store| store.save(&self.book));
            if !self.persistence.busy {
                self.persistence.failed = true;
                if self.confirming {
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
            self.list_scroll = ValueTween::snap(
                crate::canvas::layout_count(index.min(self.visible.len().saturating_sub(4))),
                Curve::AppleOut,
            );
        }
    }

    pub fn set_reduced(&mut self, reduced: bool) {
        self.reduced = reduced;
        if reduced {
            self.feedback.clear();
            self.reveal = ValueTween::snap(1.0, Curve::AppleOut);
            self.list_reveal = self.reveal;
            self.group_reveal = self.reveal;
            self.footer_reveal = self.reveal;
            self.confirm_reveal = ValueTween::snap(f64::from(self.confirming), Curve::AppleOut);
            for scroll in [
                &mut self.list_scroll,
                &mut self.editor.body_scroll,
                &mut self.group_scroll,
            ] {
                *scroll = ValueTween::snap(scroll.value(f64::MAX), Curve::AppleOut);
            }
        }
    }

    pub fn animating(&self, now: f64) -> bool {
        self.list_scroll.animating(now)
            || self.group_scroll.animating(now)
            || self.editor.body_scroll.animating(now)
            || self.reveal.animating(now)
            || self.list_reveal.animating(now)
            || self.group_reveal.animating(now)
            || self.footer_reveal.animating(now)
            || self.confirm_reveal.animating(now)
            || self.feedback.values().any(|f| {
                f.bounce.animating(now) || f.hover.animating(now) || f.focus.animating(now)
            })
    }

    fn entrance(&self, now: f64) -> ValueTween {
        let mut value = ValueTween::snap(0.0, Curve::AppleOut);
        value.set(1.0, now, if self.reduced { 0.0 } else { 260.0 });
        value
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
        let focus = if item.focus.animating(now) {
            item.focus.value(now)
        } else {
            f64::from(active)
        };
        (item.hover.value(now), focus, item.bounce.scale(now, 1.0))
    }

    pub fn hover(&mut self, hit: Option<Hit>, now: f64) -> bool {
        if let Some(key) = hit {
            self.feedback.entry(key).or_default();
        }
        let mut changed = false;
        for (key, state) in &mut self.feedback {
            changed |= state.hover.set(
                f64::from(Some(*key) == hit),
                now,
                if self.reduced { 0. } else { 150. },
            );
        }
        changed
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
        self.confirm_reveal = ValueTween::default();
        self.search.zeroize();
        self.reminder.zeroize();
        self.group = None;
        self.group_scroll = ValueTween::default();
        self.select(None, now);
        self.filter(now);
        self.feedback.clear();
    }

    pub fn blur(&mut self, now: f64) {
        if self.focus == Some(Field::Group) {
            self.group_reveal = self.entrance(now);
        }
        if self.confirming {
            self.confirm_reveal
                .set(0., now, if self.reduced { 0. } else { 180. });
        }
        if let Some(field) = self.focus.take() {
            self.feedback
                .entry(Hit::Field(field))
                .or_default()
                .focus
                .set(0., now, if self.reduced { 0. } else { 180. });
        }
        self.field.reset(now);
        self.editor.at_wrap_end = false;
        self.pending_char = None;
        self.confirming = false;
        self.group_name.zeroize();
        self.error = None;
    }

    pub fn editing(&self) -> bool {
        self.focus.is_some() || self.confirming
    }

    pub fn escape(&mut self, now: f64) {
        if self.focus == Some(Field::Reminder) {
            self.reminder.zeroize();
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
        self.list_reveal = self.entrance(now);
    }

    fn select(&mut self, index: Option<usize>, now: f64) {
        if let Some(old) = self.selected
            && let Some(row) = self.feedback.get_mut(&Hit::Row(old))
        {
            row.focus.set(0., now, if self.reduced { 0. } else { 200. });
        }
        self.selected = index;
        self.editor.draft = false;
        self.reminder.zeroize();
        self.confirming = false;
        self.editor.body_scroll = ValueTween::default();
        self.editor.layout_revision = self.editor.layout_revision.wrapping_add(1);
        self.reveal = self.entrance(now);
        self.footer_reveal = self.reveal;
        if let Some(id) = index {
            self.highlight(Hit::Row(id), now);
        }
    }

    fn focus(&mut self, field: Field, now: f64) {
        if self.focus != Some(field) {
            self.blur(now);
            self.focus = Some(field);
            self.field.caret = self.text(field).len();
            self.highlight(Hit::Field(field), now);
        }
    }

    pub fn activate(&mut self, hit: Hit, now: f64) {
        if hit == Hit::Retry && self.persistence.failed {
            if self.persistence.ready {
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
            Hit::Field(Field::Body) if self.selected.is_none() && !self.editor.draft => {}
            Hit::Field(Field::Reminder) if self.selected.is_none() => {}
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
                self.group_reveal = self.entrance(now);
            }
            Hit::AddGroup | Hit::New => self.error = Some("notes.limit"),
            Hit::Group(group) if group.is_none_or(|i| i < self.book.groups.len()) => {
                self.blur(now);
                self.feedback
                    .entry(Hit::Group(self.group))
                    .or_default()
                    .focus = ValueTween::snap(1., Curve::AppleOut);
                self.group = group;
                self.highlight(hit, now);
                self.filter(now);
            }
            Hit::Row(index) if self.visible.contains(&index) => {
                self.blur(now);
                self.select(Some(index), now);
                self.focus(Field::Body, now);
                self.field.caret = 0;
            }
            _ => {}
        }
    }

    fn note_action(&mut self, hit: Hit, now: f64) {
        match hit {
            Hit::Remind => self.schedule(now),
            Hit::ClearReminder => {
                if let Some(index) = self.selected {
                    self.book.notes[index].reminder = None;
                    self.reminder.zeroize();
                    self.blur(now);
                    self.footer_reveal = self.entrance(now);
                    self.changed(now);
                }
            }
            Hit::Delete if self.selected.is_some() && !self.persistence.failed => {
                self.blur(now);
                self.confirming = true;
                self.confirm_reveal = self.entrance(now);
            }
            Hit::Confirm if self.confirming => {
                if let Some(index) = self.selected {
                    self.blur(now);
                    self.book.notes.remove(index);
                    self.feedback.retain(|hit, _| !matches!(hit, Hit::Row(_)));
                    self.select(None, now);
                    self.filter(now);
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
            || std::iter::once(&self.all_label)
                .chain(&self.book.groups)
                .any(|used| used.to_lowercase() == name.to_lowercase())
        {
            self.footer_reveal = self.entrance(now);
            self.error = Some("notes.invalidGroup");
            return;
        }
        self.book.groups.push(name.to_owned());
        self.search.zeroize();
        self.activate(Hit::Group(Some(self.book.groups.len() - 1)), now);
        self.changed(now);
    }

    fn schedule(&mut self, now: f64) {
        let Some(index) = self.selected else { return };
        if self.reminder.trim().is_empty() {
            self.focus(Field::Reminder, now);
            return;
        }
        let Some(time) = parse_reminder(&self.reminder, unix_now()) else {
            self.focus(Field::Reminder, now);
            self.footer_reveal = self.entrance(now);
            self.error = Some("notes.invalidTime");
            return;
        };
        self.book.notes[index].reminder = Some(time);
        self.reminder.zeroize();
        self.blur(now);
        self.changed(now);
        self.footer_reveal = self.entrance(now);
    }

    pub fn place(&mut self, byte: usize, extend: bool, now: f64) {
        if let Some(field) = self.focus {
            let text = match field {
                Field::Body => self
                    .selected
                    .map_or("", |idx| self.book.notes[idx].text.as_str()),
                Field::Search => self.search.as_str(),
                Field::Group => self.group_name.as_str(),
                Field::Reminder => self.reminder.as_str(),
            };
            self.field.place(text, (byte, now), extend);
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
            self.field = cursor;
        }
    }

    pub fn selected_text(&self) -> &str {
        self.focus
            .map_or("", |field| self.field.selected_text(self.text(field)))
    }

    fn commit_draft(&mut self, now: f64) {
        self.search.zeroize();
        self.feedback.retain(|hit, _| !matches!(hit, Hit::Row(_)));
        self.book.notes.insert(
            0,
            Note {
                group: self.group,
                text: String::new(),
                modified: unix_now(),
                reminder: None,
            },
        );
        self.select(Some(0), now);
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
        if field == Field::Body && self.editor.draft {
            self.commit_draft(now);
        }
        let caret = range.start + clean.len();
        if let Some(text) = self.buffer(field) {
            text.replace_range(range, &clean);
            self.place(caret, false, now);
            self.edited(field, now);
        }
    }

    pub fn erase(&mut self, back: bool, mods: Modifiers, now: f64) {
        let Some(field) = self.focus else { return };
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
            self.edited(field, now);
        }
    }

    fn buffer(&mut self, field: Field) -> Option<&mut String> {
        match field {
            Field::Body => Some(&mut self.book.notes.get_mut(self.selected?)?.text),
            Field::Group => Some(&mut self.group_name),
            Field::Search => Some(&mut self.search),
            Field::Reminder => Some(&mut self.reminder),
        }
    }

    fn edited(&mut self, field: Field, now: f64) {
        self.error = None;
        self.editor.at_wrap_end = false;
        self.editor.follow_caret = true;
        match field {
            Field::Body => {
                if let Some(index) = self.selected {
                    self.book.notes[index].modified = unix_now();
                }
                if !self.search.is_empty() {
                    self.search.zeroize();
                    self.filter(now);
                }
                self.editor.layout_revision = self.editor.layout_revision.wrapping_add(1);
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
