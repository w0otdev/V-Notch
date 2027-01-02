use crate::Result;
use crate::canvas::{
    Canvas, Color, HISTORY_SURFACE, Rect, Target, WHITE, fitted_private_label, layout_count,
    private_line, tint,
};
use crate::clock::Clip;
use crate::motion::{Curve, MainView, ValueTween, mix};
use crate::notes::{Field, Hit, Notes};
use crate::text::{Font, Weight};
use crate::tray_view::{
    DELETE, GLASS_READING_SHADE, SURFACE, chip_palette, clip_subrect, dialog_button_rects,
    inactive_palette, paint_confirm_box, paint_dialog_button, paint_search_field,
    paint_toolbar_hover, resolve_accent,
};
use std::ops::Range;
use vnotch_core::i18n::LocaleService;

pub const SIZE: (f64, f64) = (600., 328.);
pub const SYMBOL: &str = "\u{100968}";
pub const SYMBOL_SIZE: f32 = 12.5;
const PLUS: &str = "\u{10017c}";
const SEARCH: &str = "\u{1002ab}";
const CLOSE: &str = "\u{10017e}";
const CHECK: &str = "\u{100185}";
const RETRY: &str = "\u{1002af}";
const LEFT: f64 = 16.;
const SPLIT: f64 = 266.;
const RIGHT: f64 = 282.;
const LIST: Rect = [LEFT, 104., 234., 208.];
const GROUPS: Rect = [LEFT, 72., 204., 24.];
const GROUP_GAP: f64 = 6.;
const GROUP_ADD_X: f64 = LEFT + GROUPS[2] + GROUP_GAP;
const EDITOR: Rect = [RIGHT, 36., 302., 276.];
const HEADER: f64 = 40.;
const TEXT: Rect = [296., 89., 274., 209.];
const ROW: f64 = 52.;
const LINE: f64 = 19.;
const TITLE_SIZE: f32 = 17.;
const BODY_SIZE: f32 = 13.;
const INPUT_SIZE: f32 = 12.5;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Layout;
    use image::RgbaImage;

    #[test]
    fn notes_symbol_has_a_solid_body_and_rounded_corners() -> Result<()> {
        let mut font = Font::new(384)?;
        let glyph = font.label(SYMBOL, SYMBOL_SIZE)?;
        let filled = glyph.alpha.iter().filter(|&&alpha| alpha >= 128).count();
        assert!(filled * 3 > glyph.alpha.len() * 2);
        let mut rows = glyph.alpha.chunks_exact(glyph.width);
        for edge in [rows.next().unwrap(), rows.next_back().unwrap()] {
            assert_eq!((edge[0], edge[glyph.width - 1]), (0, 0));
        }
        Ok(())
    }

    #[test]
    fn wrapped_line_end_and_vertical_movement_keep_the_visual_row() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut notes = Notes::default();
        notes.persistence.ready = true;
        notes.activate(Hit::New, 0.);
        notes.insert(&"Word ".repeat(60), 1.);
        let mut page = View::new(120)?;
        page.sync(&mut notes, &locale, 10.)?;
        assert!(page.rows.len() > 2);
        notes.place(0, false, 20.);
        page.move_to_line_edge(&mut notes, (true, false), 21.);
        assert_eq!(notes.field.caret, page.rows[0].end);
        assert_eq!(page.caret_row(&notes), 0);
        page.vertical(&mut notes, (1, true), 22.)?;
        assert_eq!(page.caret_row(&notes), 1);
        assert_eq!(notes.selected_text(), &notes.body()[page.rows[1].clone()]);
        page.vertical(&mut notes, (-1, false), 23.)?;
        assert_eq!(page.caret_row(&notes), 0);
        notes.place(page.rows[1].start, false, 24.);
        page.move_to_line_edge(&mut notes, (false, false), 25.);
        assert_eq!(page.caret_row(&notes), 1);
        Ok(())
    }

    #[test]
    fn glass_editor_preserves_the_backdrop_under_the_reading_surface() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        "liquidglass".clone_into(&mut view.settings.notch_style);
        view.notes.persistence.ready = true;
        view.notes.activate(Hit::New, 0.);
        let mut page = View::new(96)?;
        page.sync(&mut view.notes, &locale, 500.)?;
        let mut samples = Vec::new();
        for gray in [0, 255] {
            let mut image = RgbaImage::from_pixel(600, 328, image::Rgba([gray, gray, gray, 255]));
            let target = Target {
                image: &mut image,
                scale: 1.,
                origin: (0., 0.),
                opacity: 1.,
                clip: Clip {
                    left: 0,
                    top: 0,
                    right: 600,
                    bottom: 328,
                },
            };
            page.draw(target, (&view, &locale), 500.)?;
            samples.push(image.get_pixel(440, 200).0);
            if gray == 255 {
                for (x, y) in [(180, 50), (550, 58), (550, 98)] {
                    assert!(image.get_pixel(x, y)[0] <= 90, "bright field at {x},{y}");
                }
            }
        }
        assert!(samples[1][0].saturating_sub(samples[0][0]) > 180);
        Ok(())
    }

    #[test]
    fn editor_keeps_one_empty_line_and_scrolls_above_status_messages() -> Result<()> {
        let mut notes = Notes::default();
        notes.persistence.ready = true;
        notes.set_reduced(true);
        let mut page = View::new(120)?;
        let locale = LocaleService::new(&[]);
        notes.activate(Hit::New, 1.);
        page.sync(&mut notes, &locale, 2.)?;
        assert_eq!(page.rows, vec![0..0]);
        notes.insert(&"Đoạn văn\n".repeat(15), 3.);
        page.sync(&mut notes, &locale, 4.)?;
        let scroll = notes.editor.body_scroll.value(4.);
        notes.error = Some("notes.limit");
        page.sync(&mut notes, &locale, 5.)?;
        assert!(notes.editor.body_scroll.value(5.) > scroll);
        notes.activate(Hit::Delete, 6.);
        let before = notes.editor.body_scroll.value(6.);
        page.wheel(&mut notes, ((350., 140.), 120), 7.);
        assert_eq!(notes.editor.body_scroll.value(7.), before);
        Ok(())
    }

    #[test]
    fn moving_inside_a_long_title_keeps_the_visible_text_in_place() -> Result<()> {
        let mut notes = Notes::default();
        notes.persistence.ready = true;
        let mut page = View::new(96)?;
        let locale = LocaleService::new(&[]);
        notes.activate(Hit::Field(Field::Title), 0.);
        notes.insert(&"Ghi chú ".repeat(12), 1.);
        page.sync(&mut notes, &locale, 2.)?;
        let offset = notes.field.scroll_x;
        assert!(offset > 0.);
        notes.place(notes.field.caret - 1, false, 3.);
        page.sync(&mut notes, &locale, 4.)?;
        assert_eq!(notes.field.scroll_x, offset);
        notes.place(0, false, 5.);
        page.sync(&mut notes, &locale, 6.)?;
        assert_eq!(notes.field.scroll_x, 0.);
        Ok(())
    }

    #[test]
    fn body_paragraphs_wrap_at_the_same_size() -> Result<()> {
        let mut notes = Notes::default();
        notes.persistence.ready = true;
        notes.activate(Hit::New, 0.);
        let paragraph = "Chương trình ".repeat(16);
        notes.insert(&format!("{paragraph}\n{paragraph}"), 1.);
        let mut page = View::new(120)?;
        page.sync(&mut notes, &LocaleService::new(&[]), 2.)?;
        let title_rows = page
            .rows
            .iter()
            .take_while(|row| row.start < paragraph.len())
            .count();
        assert_eq!(title_rows, page.rows.len() - title_rows);
        assert_eq!(page.rows[title_rows].start, paragraph.len() + 1);
        assert_eq!(page.rows.last().unwrap().end, notes.body().len());
        Ok(())
    }

    #[test]
    fn group_pill_resizes_and_reverses_from_its_current_position() -> Result<()> {
        let mut page = View::new(96)?;
        let mut notes = Notes::default();
        notes.persistence.ready = true;
        notes.book.groups.push("Personal notes".into());
        let locale = LocaleService::new(&[]);
        page.sync(&mut notes, &locale, 0.)?;
        let indicator = |notes: &Notes, now| {
            [
                notes.group_indicator.y.value(now),
                notes.group_indicator.height.value(now),
            ]
        };
        let first = indicator(&notes, 0.);
        notes.activate(Hit::Group(Some(0)), 100.);
        page.sync(&mut notes, &locale, 100.)?;
        let mid = indicator(&notes, 140.);
        let end = indicator(&notes, 400.);
        assert!(first[0] < mid[0] && mid[0] < end[0]);
        assert!(first[1] < mid[1] && mid[1] < end[1]);
        notes.activate(Hit::Group(None), 140.);
        page.sync(&mut notes, &locale, 140.)?;
        assert_eq!(indicator(&notes, 140.), mid);
        notes.set_reduced(true);
        assert_eq!(indicator(&notes, 141.), first);
        Ok(())
    }

    #[test]
    fn row_selection_glides_from_its_current_position() -> Result<()> {
        let mut notes = Notes::default();
        notes.persistence.ready = true;
        let mut page = View::new(96)?;
        let locale = LocaleService::new(&[]);
        for text in ["A", "B"] {
            notes.activate(Hit::New, 0.);
            notes.insert(text, 1.);
        }
        page.sync(&mut notes, &locale, 10.)?;
        notes.activate(Hit::Row(1), 200.);
        page.sync(&mut notes, &locale, 200.)?;
        let mid = notes.row_indicator.y.value(245.);
        assert!(mid > 0. && mid < ROW);
        notes.activate(Hit::Row(0), 245.);
        page.sync(&mut notes, &locale, 245.)?;
        assert_eq!(notes.row_indicator.y.value(245.), mid);
        notes.set_reduced(true);
        assert_eq!(notes.row_indicator.y.value(246.), 0.);
        notes.set_reduced(false);
        notes.hover(Some(Hit::Row(1)), 300.);
        page.sync(&mut notes, &locale, 300.)?;
        notes.hover(Some(Hit::Row(0)), 500.);
        page.sync(&mut notes, &locale, 500.)?;
        let hover = notes.row_hover.y.value(545.);
        assert!(hover > 0. && hover < ROW);
        notes.hover(None, 550.);
        page.sync(&mut notes, &locale, 550.)?;
        notes.set_reduced(true);
        assert!(!notes.animating(551.));
        Ok(())
    }

    #[test]
    fn group_morph_keeps_the_chips_and_actions_clear_of_the_input() {
        for add_x in [LEFT + 36. + GROUP_GAP, 110., GROUP_ADD_X] {
            for step in 0..=100 {
                let progress = f64::from(step) / 100.;
                let field = group_field(add_x, progress);
                let chip = group_chip(LEFT, add_x - LEFT - GROUP_GAP, 1. - progress);
                let cancel = group_action(194., progress);
                let confirm = group_action(GROUP_ADD_X, progress);
                assert!(chip[0] + chip[2] <= field[0] + 1e-9);
                assert!(field[0] + field[2] <= cancel[0] + 1e-9);
                assert!(cancel[0] + cancel[2] <= confirm[0] + 1e-9);
                for rect in [chip, field, cancel, confirm] {
                    assert!((rect[1] + rect[3] / 2. - 84.).abs() < 1e-9);
                }
            }
        }
    }

    #[test]
    fn group_editor_expands_from_add_and_reverses_on_escape() {
        let mut notes = Notes::default();
        notes.persistence.ready = true;
        notes.activate(Hit::AddGroup, 100.);
        let field =
            |notes: &Notes, now| group_field(110., notes.pose(Hit::Field(Field::Group), now).1);
        assert_eq!(field(&notes, 100.), [110., 72., 24., 24.]);
        let mid = field(&notes, 150.);
        assert!(mid[0] > LEFT && mid[0] < 110.);
        assert!(mid[2] > 24. && mid[2] < 172.);
        notes.escape(150.);
        assert_eq!(field(&notes, 150.), mid);
        assert_eq!(field(&notes, 400.), [110., 72., 24., 24.]);
        notes.set_reduced(true);
        notes.activate(Hit::AddGroup, 500.);
        assert_eq!(field(&notes, 500.), [LEFT, 72., 172., 24.]);
    }

    #[test]
    fn opening_keeps_note_rows_and_text_at_their_final_height() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        let notes = &mut view.notes;
        notes.persistence.ready = true;
        notes.set_reduced(false);
        notes.activate(Hit::New, 0.);
        notes.insert("Title\nBody", 1.);
        notes.activate(Hit::Row(0), 200.);
        let mut page = View::new(96)?;
        let mut image = RgbaImage::new(600, 328);
        let _overlay = crate::canvas::GlassOverlay::begin();
        for now in [210., 600.] {
            page.sync(&mut view.notes, &locale, now)?;
            let target = Target {
                image: &mut image,
                scale: 1.,
                origin: (0., 0.),
                opacity: 1.,
                clip: Clip {
                    left: 0,
                    top: 0,
                    right: 600,
                    bottom: 328,
                },
            };
            page.draw(target, (&view, &locale), now)?;
            assert!(image.get_pixel(285, 180)[3] > 0);
            assert_eq!(page.hit((LEFT + 1., LIST[1] + 1.)), Some(Hit::Row(0)));
            let mut body = page.lines.iter().filter(|(field, _)| *field == Field::Body);
            for y in [TEXT[1] + LINE * 0.5, TEXT[1] + LINE * 1.5] {
                assert!((body.next().unwrap().1.y - y).abs() < f64::EPSILON);
            }
        }
        Ok(())
    }

    #[test]
    fn editor_preserves_line_breaks_unicode_selection_and_private_labels() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        let notes = &mut view.notes;
        notes.persistence.ready = true;
        notes.set_reduced(true);
        notes.activate(Hit::New, 1.);
        notes.insert("Tiêu đề\n\nXin chào\n", 2.);
        let mut page = View::new(96)?;
        page.sync(notes, &locale, 3.)?;
        assert_eq!(page.rows.len(), 4);
        assert_eq!(page.rows.last().unwrap().start, notes.body().len());
        let mut image = RgbaImage::new(600, 328);
        let target = Target {
            image: &mut image,
            scale: 1.,
            origin: (0., 0.),
            opacity: 1.,
            clip: Clip {
                left: 0,
                top: 0,
                right: 600,
                bottom: 328,
            },
        };
        page.draw(target, (&view, &locale), 4.)?;
        assert_eq!(page.hit((310., 94.)), Some(Hit::Field(Field::Body)));
        assert_eq!(page.hit((238., 50.)), Some(Hit::New));
        assert!(!page.font.has_cached_label("Tiêu đề", BODY_SIZE));
        assert!(!page.font.has_cached_label("Tiêu đề", 13.));
        assert!(!page.font.has_cached_label("Xin chào", BODY_SIZE));
        assert!(!page.font.has_cached_label("Xin chào", 11.5));
        assert_eq!(page.hit((558., 294.)), Some(Hit::Field(Field::Body)));
        assert_eq!(page.hit((570., 50.)), Some(Hit::Delete));
        assert_eq!(page.hit((348., 50.)), Some(Hit::Field(Field::Title)));
        assert!(image.get_pixel(562, 58)[0] > crate::canvas::HISTORY_SURFACE[0]);
        view.notes.activate(Hit::Delete, 5.);
        let target = Target {
            image: &mut image,
            scale: 1.,
            origin: (0., 0.),
            opacity: 1.,
            clip: Clip {
                left: 0,
                top: 0,
                right: 600,
                bottom: 328,
            },
        };
        page.draw(target, (&view, &locale), 6.)?;
        assert_eq!(page.hit((570., 50.)), None);
        assert_eq!(page.hit((310., 94.)), None);
        assert_eq!(page.buttons.len(), 2);
        assert_eq!(page.hit((213., 211.)), Some(Hit::Cancel));
        assert_eq!(page.hit((387., 211.)), Some(Hit::Confirm));
        Ok(())
    }
}

#[derive(Default)]
struct Line {
    y: f64,
    stops: Vec<(usize, f64)>,
}

impl Line {
    fn position(&self, x: f64) -> usize {
        self.stops
            .iter()
            .min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs()))
            .map_or(0, |p| p.0)
    }

    fn x(&self, byte: usize) -> f64 {
        self.stops
            .iter()
            .min_by_key(|stop| stop.0.abs_diff(byte))
            .map_or(0., |stop| stop.1)
    }
}

fn stops(font: &mut Font, text: &str, size: f32, start: usize) -> Result<Vec<(usize, f64)>> {
    let mut positions = vec![(start, 0.)];
    if !text.is_empty() {
        let (mut byte, mut units) = (0, 0);
        let mut chars = text.chars();
        for (end, width) in font.clusters(text, size)? {
            while units < end {
                let Some(ch) = chars.next() else { break };
                byte += ch.len_utf8();
                units += ch.len_utf16();
            }
            positions.push((start + byte, width));
        }
    }
    Ok(positions)
}

pub struct View {
    font: Font,
    pub buttons: Vec<(Rect, Hit)>,
    rows: Vec<Range<usize>>,
    revision: Option<u64>,
    visible_lines: f64,
    lines: Vec<(Field, Line)>,
    group_width: f64,
    group_sizes: Vec<f64>,
}

fn text_rect(notes: &Notes) -> Rect {
    let mut rect = TEXT;
    if notes.error.is_some()
        || notes.persistence.failed
        || notes.selected_note().is_some_and(|n| n.reminder.is_some())
    {
        rect[3] -= 28.;
        if notes.persistence.conflict {
            rect[3] -= LINE * 2.;
        }
        if notes.focus == Some(Field::Reminder) && notes.error.is_some() {
            rect[3] -= LINE;
        }
    }
    rect
}

fn delete_button_rect() -> Rect {
    let [x, y, width, _] = EDITOR;
    [x + width - 36., y + HEADER * 0.5 - 14., 28., 28.]
}

fn title_width(notes: &Notes) -> f64 {
    if notes.selected.is_some() && !notes.persistence.failed {
        EDITOR[2] - 36.
    } else {
        EDITOR[2]
    }
}

fn text_size(field: Field) -> f32 {
    match field {
        Field::Title => TITLE_SIZE,
        Field::Body => BODY_SIZE,
        _ => INPUT_SIZE,
    }
}

fn scroll(tween: &mut ValueTween, goal: f64, now: f64, reduced: bool) {
    let mut next = ValueTween::snap(tween.value(now), Curve::AppleOut);
    next.set(goal, now, if reduced { 0. } else { 230. });
    *tween = next;
}

impl View {
    pub fn new(dpi: u32) -> Result<Self> {
        Ok(Self {
            font: Font::display(dpi, Weight::Bold)?,
            buttons: Vec::new(),
            rows: Vec::new(),
            revision: None,
            visible_lines: TEXT[3] / LINE,
            lines: Vec::new(),
            group_width: 0.,
            group_sizes: Vec::new(),
        })
    }

    pub fn hit(&self, (x, y): (f64, f64)) -> Option<Hit> {
        self.buttons
            .iter()
            .rev()
            .find_map(|&([left, top, w, h], hit)| {
                ((left..left + w).contains(&x) && (top..top + h).contains(&y)).then_some(hit)
            })
    }

    pub fn cursor(&self, field: Field, (x, y): (f64, f64)) -> (usize, bool) {
        self.lines
            .iter()
            .filter(|(kind, _)| *kind == field)
            .min_by(|a, b| (a.1.y - y).abs().total_cmp(&(b.1.y - y).abs()))
            .map_or((0, false), |(_, line)| {
                let pos = line.position(x);
                let end =
                    line.stops.len() > 1 && line.stops.last().is_some_and(|stop| stop.0 == pos);
                (pos, end)
            })
    }

    fn caret_row(&self, notes: &Notes) -> usize {
        let caret = notes.field.caret_pos(notes.body());
        let row = self
            .rows
            .partition_point(|span| span.start <= caret)
            .saturating_sub(1);
        if notes.editor.at_wrap_end && row > 0 && self.rows[row - 1].end == caret {
            row - 1
        } else {
            row
        }
    }

    pub fn vertical(
        &mut self,
        notes: &mut Notes,
        (delta, extend): (isize, bool),
        now: f64,
    ) -> Result<()> {
        if self.revision != Some(notes.editor.layout_revision) {
            return Ok(());
        }
        let caret = notes.field.caret_pos(notes.body());
        let row = self.caret_row(notes);
        let Some(current) = self.rows.get(row) else {
            return Ok(());
        };
        let last = self.rows.len() - 1;
        let target = &self.rows[row.saturating_add_signed(delta).min(last)];
        let point = |range: &Range<usize>, font: &mut Font| -> Result<Line> {
            Ok(Line {
                y: 0.,
                stops: stops(font, &notes.body()[range.clone()], BODY_SIZE, range.start)?,
            })
        };
        let x = point(current, &mut self.font)?.x(caret);
        let pos = point(target, &mut self.font)?.position(x);
        notes.place(pos, extend, now);
        notes.editor.at_wrap_end = pos == target.end && !target.is_empty();
        Ok(())
    }

    pub fn move_to_line_edge(&self, notes: &mut Notes, (end, extend): (bool, bool), now: f64) {
        if let Some(range) = self.rows.get(self.caret_row(notes)) {
            notes.place(if end { range.end } else { range.start }, extend, now);
            notes.editor.at_wrap_end = end && !range.is_empty();
        }
    }

    pub fn sync(&mut self, notes: &mut Notes, locale: &LocaleService, now: f64) -> Result<()> {
        let mut all = locale.get("notes.all");
        while notes
            .book
            .groups
            .iter()
            .any(|group| group.to_lowercase() == all.to_lowercase())
        {
            all.insert(0, '*');
        }
        notes.untitled_label = locale.get("notes.untitled");
        let row = |id| {
            notes
                .visible
                .iter()
                .position(|&i| i == id)
                .map(|i| (layout_count(i) * ROW, ROW - 4.))
        };
        let selected = notes.selected.and_then(row);
        let hovered = notes.hovered_row().and_then(row);
        notes.row_indicator.track(selected, now, notes.reduced);
        notes.row_hover.track(hovered, now, notes.reduced);
        if notes.editor.follow_caret && notes.focus == Some(Field::Title) {
            let line = Line {
                y: 0.,
                stops: stops(&mut self.font, notes.text(Field::Title), TITLE_SIZE, 0)?,
            };
            let caret = line.x(notes.field.caret);
            let width = TEXT[2] - (EDITOR[2] - title_width(notes)) - 2.;
            let end = line.stops.last().map_or(0., |stop| stop.1);
            notes.field.scroll_x = notes
                .field
                .scroll_x
                .min((end - width).max(0.))
                .clamp((caret - width).max(0.), caret);
        }
        if self.revision != Some(notes.editor.layout_revision) {
            self.wrap_body(notes.body())?;
            self.revision = Some(notes.editor.layout_revision);
        }
        let height = text_rect(notes)[3] / LINE;
        let resized = (self.visible_lines - height).abs() > f64::EPSILON;
        self.visible_lines = height;
        let offset = notes.editor.body_scroll.value(f64::MAX);
        let mut next = offset;
        if (notes.editor.follow_caret || resized) && notes.focus == Some(Field::Body) {
            let row = layout_count(self.caret_row(notes));
            next = offset.clamp(row + 1. - height, row);
        }
        next = next.clamp(0., self.body_limit());
        if (offset - next).abs() > f64::EPSILON {
            scroll(&mut notes.editor.body_scroll, next, now, notes.reduced);
        }
        notes.editor.follow_caret = false;
        self.sync_groups(notes, all, now)
    }

    fn wrap_body(&mut self, text: &str) -> Result<()> {
        self.rows.clear();
        let mut start = 0;
        if text.is_empty() {
            self.rows.push(start..start);
            return Ok(());
        }
        for line in self.font.editor_lines(text, BODY_SIZE, TEXT[2])? {
            self.rows
                .push(start..start + line.trim_end_matches('\n').len());
            start += line.len();
        }
        if text.ends_with('\n') && self.rows.last().is_some_and(|span| span.start < start) {
            self.rows.push(start..start);
        }
        Ok(())
    }

    fn sync_groups(&mut self, notes: &mut Notes, all: String, now: f64) -> Result<()> {
        if self.group_sizes.len() != notes.book.groups.len() + 1 || notes.all_label != all {
            notes.all_label = all;
            self.group_sizes = std::iter::once(&notes.all_label)
                .chain(&notes.book.groups)
                .map(|name| group_size(&mut self.font, name))
                .collect::<Result<_>>()?;
            self.group_width = self.group_sizes.iter().map(|w| w + GROUP_GAP).sum();
            if notes.group.is_some() {
                scroll(
                    &mut notes.group_scroll,
                    (self.group_width - GROUP_GAP - GROUPS[2]).max(0.),
                    now,
                    notes.reduced,
                );
            }
        }
        let index = notes.group.map_or(0, |i| i + 1);
        if let Some(&width) = self.group_sizes.get(index) {
            let x = self.group_sizes[..index]
                .iter()
                .map(|w| w + GROUP_GAP)
                .sum();
            if notes.reduced || notes.group_indicator.height.target() == 0. {
                notes.group_indicator.snap_to(Some((x, width)));
            } else {
                notes.group_indicator.track(Some((x, width)), now, false);
            }
        }
        Ok(())
    }

    fn body_limit(&self) -> f64 {
        (layout_count(self.rows.len()) - self.visible_lines).max(0.)
    }

    pub fn wheel(&self, notes: &mut Notes, (point, delta): ((f64, f64), i16), now: f64) {
        if notes.dialog_scale(now).is_some() {
            return;
        }
        let (offset, max, step) = if point.0 > SPLIT {
            (&mut notes.editor.body_scroll, self.body_limit(), 3.)
        } else if point.1 < LIST[1] {
            (
                &mut notes.group_scroll,
                (self.group_width - GROUPS[2] - GROUP_GAP).max(0.),
                90.,
            )
        } else {
            (
                &mut notes.list_scroll,
                (layout_count(notes.visible.len()) - LIST[3] / ROW).max(0.),
                1.,
            )
        };
        let next = (offset.value(f64::MAX) - f64::from(delta) / 120. * step).clamp(0., max);
        scroll(offset, next, now, notes.reduced);
    }

    pub fn draw(
        &mut self,
        target: Target<'_>,
        (view, locale): (&MainView, &LocaleService),
        now: f64,
    ) -> Result<()> {
        self.buttons.clear();
        self.lines.clear();
        let (accent, strong) = resolve_accent(&view.settings.accent_color);
        let caret_row = self.caret_row(&view.notes);
        let mut panel = Panel {
            canvas: Canvas {
                target,
                font: &mut self.font,
            },
            notes: &view.notes,
            locale,
            accent,
            strong,
            now,
            buttons: &mut self.buttons,
            lines: &mut self.lines,
            group_sizes: &self.group_sizes,
            group_width: self.group_width,
            glass: view
                .settings
                .notch_style
                .eq_ignore_ascii_case("liquidglass"),
        };
        panel.draw(&self.rows, caret_row)
    }
}

fn group_field(add_x: f64, progress: f64) -> Rect {
    [
        mix(add_x, LEFT, progress),
        GROUPS[1],
        mix(GROUPS[3], 172., progress),
        GROUPS[3],
    ]
}

fn group_chip(x: f64, width: f64, scale: f64) -> Rect {
    let height = GROUPS[3] * scale;
    [
        LEFT + (x - LEFT) * scale,
        GROUPS[1] + (GROUPS[3] - height) / 2.,
        width * scale,
        height,
    ]
}

fn group_action(x: f64, progress: f64) -> Rect {
    let edge = GROUP_ADD_X + GROUPS[3];
    let size = GROUPS[3] * progress;
    [
        mix(edge, x, progress),
        GROUPS[1] + (GROUPS[3] - size) / 2.,
        size,
        size,
    ]
}

fn group_size(font: &mut Font, label: &str) -> Result<f64> {
    Ok((font.private_label(label, 11.5)?.advance / font.scale() + 22.).clamp(36., 114.))
}

struct Panel<'a, 'b> {
    canvas: Canvas<'a>,
    notes: &'b Notes,
    locale: &'b LocaleService,
    buttons: &'b mut Vec<(Rect, Hit)>,
    lines: &'b mut Vec<(Field, Line)>,
    group_sizes: &'b [f64],
    group_width: f64,
    accent: Color,
    strong: Color,
    now: f64,
    glass: bool,
}

fn clip(target: &mut Target<'_>, rect: Rect) -> Clip {
    let old = target.clip;
    target.clip = clip_subrect(target, rect);
    old
}

fn timestamp(seconds: i64, include_date: bool) -> String {
    let Some(local) = crate::settings_editor::local_system_time(seconds.saturating_mul(1000))
    else {
        return String::new();
    };
    let today =
        crate::settings_editor::local_system_time(crate::notes::unix_now().saturating_mul(1000));
    let time = format!("{:02}:{:02}", local.wHour, local.wMinute);
    if today.is_some_and(|date| {
        (date.wYear, date.wMonth, date.wDay) == (local.wYear, local.wMonth, local.wDay)
    }) {
        time
    } else if include_date {
        format!("{:02}/{:02}  {time}", local.wDay, local.wMonth)
    } else {
        format!("{:02}/{:02}", local.wDay, local.wMonth)
    }
}

impl Panel<'_, '_> {
    fn draw(&mut self, rows: &[Range<usize>], caret_row: usize) -> Result<()> {
        let (_, _, muted, _) = inactive_palette(0., self.accent, self.glass);
        let divider = tint(SURFACE, muted, 0.08);
        self.canvas
            .control_fill([SPLIT, 36., 1., 276.], 0., (divider, self.glass));
        let notes = self.notes;
        if !notes.persistence.ready {
            let key = if notes.persistence.failed {
                "notes.openError"
            } else {
                "notes.loading"
            };
            self.canvas.left(
                &self.locale.get(key),
                (LEFT, 146., SIZE.0 - 96.),
                (13., muted),
            )?;
            if notes.persistence.failed {
                self.button([534., 132., 28., 28.], Hit::Retry, RETRY)?;
            }
            return Ok(());
        }
        self.input(Field::Search, [LEFT, 36., 198., 28.], "notes.search")?;
        self.button([222., 36., 28., 28.], Hit::New, PLUS)?;
        self.groups()?;
        self.list()?;
        self.editor(rows, caret_row)?;
        self.confirm_delete()
    }

    fn title_input(&mut self) -> Result<()> {
        let notes = self.notes;
        let hit = Hit::Field(Field::Title);
        let (hover, focus, _) = notes.pose(hit, self.now);
        let [x, y, w, _] = EDITOR;
        let width = title_width(notes);
        let center = y + HEADER / 2.;
        self.buttons.push(([x, y, width, HEADER], hit));
        let bounds = (TEXT[0], center, TEXT[2] - (w - width));
        let old = clip(
            &mut self.canvas.target,
            [bounds.0 - 1., y, bounds.2 + 1., HEADER],
        );
        let text = notes.text(Field::Title);
        if text.is_empty() || (text.trim().is_empty() && notes.focus != Some(Field::Title)) {
            let (_, secondary, muted, _) = inactive_palette(hover, self.accent, self.glass);
            if notes.selected.is_some() {
                self.canvas
                    .left(&notes.untitled_label, bounds, (TITLE_SIZE, secondary))?;
            } else {
                self.canvas
                    .left(&self.locale.get("notes.title"), bounds, (TITLE_SIZE, muted))?;
            }
        }
        self.line((Field::Title, text, 0), bounds, true)?;
        self.canvas.target.clip = old;

        let divider = [TEXT[0], y + HEADER, TEXT[2], 1.];
        let base = tint(crate::canvas::HISTORY_SURFACE, WHITE, 0.08);
        self.canvas.control_fill(divider, 0., (base, self.glass));
        let extent = focus.max(hover * 0.25);
        if extent > 0. {
            self.canvas.fill(
                [divider[0], divider[1], divider[2] * extent, divider[3]],
                0.,
                tint(base, self.accent, 0.42 * focus + 0.1 * hover),
            );
        }
        if width < w {
            let rect = delete_button_rect();
            let (hover, _, scale) = notes.pose(Hit::Delete, self.now);
            let transform = notes.button_transform(Hit::Delete, self.now);
            let ink = self.button_ink(transform.rect(rect), Hit::Delete, hover);
            crate::window::draw_solid_trash(
                &mut self.canvas,
                transform.point((rect[0] + rect[2] / 2., center)),
                (f64::from(TITLE_SIZE) * scale, ink),
            );
            self.buttons.push((rect, Hit::Delete));
        }
        Ok(())
    }

    fn button_ink(&mut self, area: Rect, hit: Hit, hover: f64) -> Color {
        let (fill, dark, _, _) = chip_palette(true, hover, self.accent);
        let (_, secondary, _, _) = inactive_palette(hover, self.accent, self.glass);
        if self.glass && !matches!(hit, Hit::New | Hit::Confirm | Hit::Retry) {
            self.canvas
                .glass_box(area, area[3] * 0.5, (GLASS_READING_SHADE, 0.));
        }
        match hit {
            Hit::New | Hit::Confirm | Hit::Retry => {
                self.canvas
                    .control_fill(area, area[3] * 0.5, (fill, self.glass));
                dark
            }
            Hit::AddGroup => {
                self.canvas.control_fill(
                    area,
                    area[3] * 0.5,
                    (tint(SURFACE, WHITE, 0.1 * hover), self.glass),
                );
                self.strong
            }
            _ => {
                paint_toolbar_hover(&mut self.canvas, area, hover);
                if hit == Hit::Delete {
                    tint(secondary, DELETE, hover)
                } else {
                    secondary
                }
            }
        }
    }

    fn button(&mut self, rect: Rect, hit: Hit, label: &str) -> Result<()> {
        let (hover, _, scale) = self.notes.pose(hit, self.now);
        let [x, y, w, h] = rect;
        let transform = self.notes.button_transform(hit, self.now);
        let center = transform.point((x + w * 0.5, y + h * 0.5));
        let ink = self.button_ink(transform.rect(rect), hit, hover);
        let size = match hit {
            Hit::New => 13.5,
            _ => 11.5,
        };
        let old = clip(&mut self.canvas.target, rect);
        let label = self.canvas.font.label(label, size)?;
        let zoom = scale.min((w - 8.) * self.canvas.target.scale / label.advance.max(1.));
        self.canvas
            .target
            .draw_label_scaled(label, center, (zoom, ink))?;
        self.canvas.target.clip = old;
        self.buttons.push((rect, hit));
        Ok(())
    }

    fn input_background(&mut self, rect: Rect, hit: Hit) -> Color {
        let (hover, focus, _) = self.notes.pose(hit, self.now);
        let glow = focus + hover * 0.25 * (1. - focus);
        paint_search_field(&mut self.canvas, rect, (self.accent, glow, self.glass));
        self.buttons.push((rect, hit));
        inactive_palette(hover, self.accent, self.glass).1
    }

    fn input(&mut self, field: Field, rect: Rect, placeholder: &str) -> Result<()> {
        let [x, y, w, h] = rect;
        let hit = Hit::Field(field);
        let secondary = self.input_background(rect, hit);
        let text = self.notes.text(field);
        let clear = (field == Field::Search && !text.is_empty()).then_some(Hit::ClearSearch);
        let mid = y + h / 2.;
        let left = if field == Field::Search {
            self.canvas
                .label(SEARCH, (x + 20.75, mid), (INPUT_SIZE, secondary))?;
            x + 34.
        } else {
            x + 12.
        };
        let right = if let Some(action) = clear {
            self.button([x + w - 32., y, 32., h], action, CLOSE)?;
            x + w - 32.
        } else {
            x + w - 12.
        };
        let old = clip(
            &mut self.canvas.target,
            [left - 1., y, right - left + 1., h],
        );
        let bounds = (left, mid, right - left);
        if text.is_empty() {
            self.input_hint(field, bounds, (placeholder, secondary))?;
        }
        self.line((field, text, 0), bounds, true)?;
        self.canvas.target.clip = old;
        Ok(())
    }

    fn input_hint(
        &mut self,
        field: Field,
        bounds: (f64, f64, f64),
        (placeholder, secondary): (&str, Color),
    ) -> Result<()> {
        if field == Field::Reminder
            && self.notes.focus != Some(field)
            && let Some(due) = self.notes.selected_note().and_then(|note| note.reminder)
        {
            return self
                .canvas
                .left(&timestamp(due, true), bounds, (INPUT_SIZE, self.accent));
        }
        let hint = self.locale.get(placeholder);
        if field == Field::Group && bounds.2 < 172. - GROUPS[3] {
            let width =
                self.canvas.font.label(&hint, INPUT_SIZE)?.advance / self.canvas.target.scale;
            if width > bounds.2 {
                return Ok(());
            }
        }
        self.canvas.left(&hint, bounds, (INPUT_SIZE, secondary))
    }

    fn group_input(&mut self, field: Rect, progress: f64) -> Result<()> {
        let count = self.buttons.len();
        let editing = self.notes.focus == Some(Field::Group);
        let plus_scale = (1. - 3. * progress).max(0.);
        if plus_scale > 0. && self.notes.text(Field::Group).is_empty() {
            self.input_background(field, Hit::Field(Field::Group));
            let label = self.canvas.font.label(PLUS, 11.5)?;
            self.canvas.target.draw_label_scaled(
                label,
                (field[0] + field[2] / 2., 84.),
                (plus_scale, self.strong),
            )?;
        } else if editing {
            self.input(Field::Group, field, "notes.group")?;
        } else {
            paint_search_field(&mut self.canvas, field, (self.accent, progress, self.glass));
        }
        self.button(group_action(194., progress), Hit::Cancel, CLOSE)?;
        self.button(group_action(GROUP_ADD_X, progress), Hit::Confirm, CHECK)?;
        if !editing {
            self.buttons.truncate(count);
        }
        Ok(())
    }

    fn group_label(
        &mut self,
        name: &str,
        (center, w): ((f64, f64), f64),
        (scale, ink): (f64, Color),
    ) -> Result<()> {
        let label = fitted_private_label(&mut self.canvas, name, w - 12., 11.5)?;
        self.canvas
            .target
            .draw_label_scaled(&label, center, (scale, ink))
    }

    fn groups(&mut self) -> Result<()> {
        let notes = self.notes;
        let start = LEFT - notes.group_scroll.value(self.now);
        let add_x = (start + self.group_width).min(GROUP_ADD_X);
        let progress = notes.pose(Hit::Field(Field::Group), self.now).1;
        let field = group_field(add_x, progress);
        let strip = 1. - progress;
        let right = add_x - GROUP_GAP;
        if strip * GROUPS[3] * self.canvas.target.scale >= 1. {
            let old = clip(
                &mut self.canvas.target,
                [LEFT, GROUPS[1], (right - LEFT) * strip, GROUPS[3]],
            );
            self.group_chips(start, right, strip)?;
            self.canvas.target.clip = old;
        }
        if progress > 0. || notes.focus == Some(Field::Group) {
            self.group_input(field, progress)
        } else {
            self.button(field, Hit::AddGroup, PLUS)
        }
    }

    fn group_chips(&mut self, start: f64, limit: f64, strip: f64) -> Result<()> {
        let notes = self.notes;
        let offset = notes.group_indicator.y.value(self.now);
        let width = notes.group_indicator.height.value(self.now);
        let selected = Hit::Group(notes.group);
        let (hover, _, _) = notes.pose(selected, self.now);
        let base = chip_palette(false, hover, self.accent).0;
        let fill = tint(tint(base, self.accent, 0.22), WHITE, hover * 0.05);
        let pill = notes.button_transform(selected, self.now).rect(group_chip(
            start + offset,
            width,
            strip,
        ));
        let mut x = start;
        for (i, &w) in self.group_sizes.iter().enumerate() {
            if x >= limit {
                break;
            }
            if x + w > LEFT {
                let hit = Hit::Group(i.checked_sub(1));
                let (hover, _, _) = notes.pose(hit, self.now);
                let rect = notes
                    .button_transform(hit, self.now)
                    .rect(group_chip(x, w, strip));
                if self.glass {
                    self.canvas
                        .glass_box(rect, rect[3] / 2., (GLASS_READING_SHADE, 0.));
                } else {
                    self.canvas
                        .fill(rect, rect[3] / 2., tint(SURFACE, WHITE, hover * 0.05));
                }
            }
            x += w + GROUP_GAP;
        }
        self.canvas
            .control_fill(pill, pill[3] / 2., (fill, self.glass));
        let mut x = start;
        for (i, (name, &w)) in std::iter::once(&notes.all_label)
            .chain(&notes.book.groups)
            .zip(self.group_sizes)
            .enumerate()
        {
            let right = x + w;
            if right > LEFT && x < limit {
                let group = i.checked_sub(1);
                let hit = Hit::Group(group);
                let (hover, active, scale) = notes.pose(hit, self.now);
                let (_, font, _, _) = inactive_palette(hover, self.accent, self.glass);
                let ink = tint(font, self.strong, active);
                let [left, y, width, height] = group_chip(x, w, strip);
                let center = notes
                    .button_transform(hit, self.now)
                    .point((left + width / 2., 84.));
                self.group_label(name, (center, w), (scale * strip, ink))?;
                if notes.focus != Some(Field::Group) {
                    let from = left.max(LEFT);
                    let end = LEFT + (right.min(limit) - LEFT) * strip;
                    self.buttons.push(([from, y, end - from, height], hit));
                }
            }
            x = right + GROUP_GAP;
        }
        Ok(())
    }

    fn list(&mut self) -> Result<()> {
        let notes = self.notes;
        let old = clip(&mut self.canvas.target, LIST);
        let offset = notes.list_scroll.value(self.now);
        let (_, _, muted, _) = inactive_palette(0., self.accent, self.glass);
        if notes.visible.is_empty() && !notes.search.is_empty() {
            if self.glass {
                self.canvas.glass_box(
                    [LEFT, LIST[1], LIST[2], HEADER],
                    10.,
                    (GLASS_READING_SHADE, 0.),
                );
            }
            self.canvas.left(
                &self.locale.get("notes.noMatches"),
                (LEFT + 12., LIST[1] + 20., LIST[2] - 24.),
                (12., muted),
            )?;
        }
        if self.glass {
            let height = (layout_count(notes.visible.len()) * ROW).min(LIST[3]);
            if height > 0. {
                self.canvas.glass_box(
                    [LEFT, LIST[1], LIST[2], height],
                    10.,
                    (GLASS_READING_SHADE, 0.),
                );
            }
        }
        let base = crate::canvas::HISTORY_SURFACE;
        let selected = notes
            .selected
            .map(|index| notes.button_transform(Hit::Row(index), self.now))
            .unwrap_or_default();
        for (indicator, mut button, fill) in [
            (
                notes.row_hover,
                crate::motion::ButtonTransform::default(),
                base,
            ),
            (notes.row_indicator, selected, tint(base, self.accent, 0.1)),
        ] {
            let progress = indicator.alpha.value(self.now);
            if progress > 0. && !notes.visible.is_empty() {
                let y = LIST[1] + indicator.y.value(self.now) - offset * ROW;
                let rect = [LEFT, y, LIST[2], indicator.height.value(self.now)];
                button.scale *= progress;
                self.canvas
                    .fill(button.rect(rect), button.radius(10.), fill);
            }
        }
        for (i, &index) in notes.visible.iter().enumerate() {
            let y = LIST[1] + (layout_count(i) - offset) * ROW;
            if y >= LIST[1] + LIST[3] {
                break;
            }
            if y + ROW <= LIST[1] {
                continue;
            }
            self.row(index, y)?;
        }
        self.canvas.target.clip = old;
        Ok(())
    }

    fn row(&mut self, index: usize, y: f64) -> Result<()> {
        let hit = Hit::Row(index);
        self.row_text(index, y)?;
        let start = y.max(LIST[1]);
        self.buttons.push((
            [
                LEFT,
                start,
                LIST[2],
                (y + ROW).min(LIST[1] + LIST[3]) - start,
            ],
            hit,
        ));

        Ok(())
    }

    fn row_text(&mut self, index: usize, y: f64) -> Result<()> {
        let (_, secondary, muted, _) = inactive_palette(0., self.accent, self.glass);
        let note = &self.notes.book.notes[index];
        let title = note.display_title(&self.notes.untitled_label);
        let excerpt = note.excerpt();
        let (hover, active, _) = self.notes.pose(Hit::Row(index), self.now);
        let time = timestamp(note.modified, false);
        let width = self.canvas.font.label(&time, 11.)?.advance / self.canvas.target.scale;
        let left = LIST[0] + 14.;
        let right = LIST[0] + LIST[2] - 12.;
        let mid = y + (ROW - 4.) * 0.5;
        let top = if excerpt.is_empty() { mid } else { mid - 8. };
        self.canvas
            .label(&time, (right - width / 2., top), (11., muted))?;
        private_line(
            &mut self.canvas,
            title,
            (left, top, right - left - width - 8.),
            (
                13.,
                tint(crate::canvas::HISTORY_SECONDARY, WHITE, active.max(hover)),
            ),
        )?;
        private_line(
            &mut self.canvas,
            excerpt,
            (left, mid + 9., right - left),
            (11.5, secondary),
        )
    }

    fn editor(&mut self, rows: &[Range<usize>], current: usize) -> Result<()> {
        let notes = self.notes;
        let (_, _, muted, _) = inactive_palette(0., self.accent, self.glass);
        let hit = Hit::Field(Field::Body);
        if self.glass {
            let visible = layout_count(rows.len()) - notes.editor.body_scroll.value(self.now);
            let end = if notes.persistence.failed || notes.error.is_some() {
                EDITOR[1] + EDITOR[3]
            } else {
                TEXT[1] + LINE * visible.max(1.)
            };
            self.canvas.glass_box_rows(EDITOR, 14., 0., |y| {
                let fade = ((y - end) / HEADER).clamp(0., 1.);
                let base = f64::from(HISTORY_SURFACE[2]) / 255.;
                mix(GLASS_READING_SHADE, base, fade * fade * (3. - 2. * fade))
            });
        } else {
            self.canvas.fill(EDITOR, 14., HISTORY_SURFACE);
        }
        self.title_input()?;
        let [x, y, w, h] = EDITOR;
        self.buttons.push(([x, y + HEADER, w, h - HEADER], hit));
        if notes.body().is_empty() && notes.focus != Some(Field::Body) {
            self.canvas.left(
                &self.locale.get("notes.empty"),
                (TEXT[0], TEXT[1] + LINE / 2., TEXT[2]),
                (BODY_SIZE, muted),
            )?;
        }
        self.body_lines(rows, current)?;
        self.status()
    }

    fn body_lines(&mut self, rows: &[Range<usize>], current: usize) -> Result<()> {
        let notes = self.notes;
        let area = text_rect(notes);
        let [x, y, w, h] = area;
        let old = clip(&mut self.canvas.target, [x - 1., y, w + 1., h]);
        for (i, range) in rows.iter().enumerate() {
            let y =
                TEXT[1] + LINE * (layout_count(i) + 0.5 - notes.editor.body_scroll.value(self.now));
            if y + LINE / 2. <= TEXT[1] {
                continue;
            }
            if y - LINE / 2. >= area[1] + area[3] {
                break;
            }
            let Some(text) = notes.body().get(range.clone()) else {
                break;
            };
            self.line(
                (Field::Body, text, range.start),
                (TEXT[0], y, TEXT[2]),
                i == current,
            )?;
        }
        self.canvas.target.clip = old;

        Ok(())
    }

    fn status(&mut self) -> Result<()> {
        if self.notes.persistence.failed {
            let key = if self.notes.persistence.conflict {
                "notes.conflict"
            } else {
                "notes.saveError"
            };
            let message = self.locale.get(key);
            let lines = if self.notes.persistence.conflict {
                self.canvas.font.private_lines(&message, 11.5, 240.)?
            } else {
                vec![message.as_str()]
            };
            for (index, line) in lines.into_iter().rev().take(3).enumerate() {
                self.canvas.left(
                    line,
                    (TEXT[0], 294. - LINE * layout_count(index), 240.),
                    (11.5, DELETE),
                )?;
            }
            self.button([546., 282., 24., 24.], Hit::Retry, RETRY)?;
        } else if self
            .notes
            .selected_note()
            .is_some_and(|note| note.reminder.is_some())
            && (self.notes.error.is_none() || self.notes.focus == Some(Field::Reminder))
        {
            let [x, y, width, _] = TEXT;
            let top = y + TEXT[3] - GROUPS[3];
            let side = GROUPS[3];
            let right = x + width - side;
            let confirm = right - side - GROUP_GAP;
            self.input(
                Field::Reminder,
                [x, top, confirm - x - GROUP_GAP, side],
                "notes.time",
            )?;
            self.button([confirm, top, side, side], Hit::Remind, CHECK)?;
            self.button([right, top, side, side], Hit::ClearReminder, CLOSE)?;
            if let Some(key) = self.notes.error {
                self.canvas.left(
                    &self.locale.get(key),
                    (x, top - LINE / 2., width),
                    (11.5, DELETE),
                )?;
            }
        } else if let Some(key) = self.notes.error {
            self.canvas.left(
                &self.locale.get(key),
                (TEXT[0], 294., TEXT[2]),
                (11.5, DELETE),
            )?;
        }
        Ok(())
    }

    fn confirm_delete(&mut self) -> Result<()> {
        let notes = self.notes;
        let Some(scale) = notes.dialog_scale(self.now) else {
            return Ok(());
        };
        self.buttons.clear();
        let opacity = self.canvas.target.opacity;
        let cx = SIZE.0 / 2.;
        let cy = f64::midpoint(SIZE.1, 32.);
        let morph = (self.glass && !notes.reduced).then(|| {
            let (w, h) = crate::tray_view::CONFIRM_SIZE;
            notes.dialog_morph.frame(
                self.now,
                delete_button_rect(),
                [cx - w * 0.5, cy - h * 0.5, w, h],
            )
        });
        let visibility = morph.map_or(1., |frame| frame.opacity);
        self.canvas.target.opacity *= 0.62 * visibility;
        self.canvas
            .fill([0., 32., SIZE.0, SIZE.1 - 32.], 0., [0; 3]);
        self.canvas.target.opacity = opacity * visibility;
        let (cx, cy) = morph.map_or((cx, cy), |frame| frame.center());
        let scale = morph.map_or(scale, |_| 1.);
        let dialog = crate::motion::ButtonTransform::scaled(scale);
        let parent = paint_confirm_box(
            &mut self.canvas,
            (cx, cy),
            (0., dialog),
            (self.glass, morph),
        );
        self.canvas.target.opacity *= morph.map_or(1., |frame| frame.content);
        if self.canvas.target.opacity <= 0.001 {
            self.canvas.target.opacity = opacity;
            return Ok(());
        }
        let [cancel, confirm] = dialog_button_rects(cx, cy + 26.);
        let message = self.locale.get("notes.delete");
        let width = confirm[0] + confirm[2] - cancel[0];
        let lines = self.canvas.font.private_lines(&message, 13., width)?;
        crate::menu_motion::with_scale(
            &mut self.canvas,
            (cx, cy),
            scale,
            |canvas| -> Result<()> {
                let mut y = cy - LINE * (layout_count(lines.len()) + 0.5);
                for line in lines {
                    canvas.label(line, (cx, y), (13., WHITE))?;
                    y += LINE;
                }
                let preview =
                    fitted_private_label(canvas, &notes.dialog_preview, width, BODY_SIZE)?;
                canvas
                    .target
                    .draw_label(&preview, (cx, y), crate::canvas::HISTORY_SECONDARY)?;
                Ok(())
            },
        )?;
        for (rect, hit, key) in [
            (cancel, Hit::Cancel, "clipboard.cancel"),
            (confirm, Hit::Confirm, "clipboard.delete"),
        ] {
            let rect = dialog.child_rect(parent, rect);
            let (hover, _, press) = notes.pose(hit, self.now);
            let pose = crate::tray::ControlPose {
                transform: notes.button_transform(hit, self.now),
                hover,
                press: ((1. - press) / 0.08).clamp(0., 1.),
            };
            paint_dialog_button(
                &mut self.canvas,
                rect,
                (
                    &self.locale.get(key),
                    (hit == Hit::Confirm).then_some(DELETE),
                    self.glass,
                ),
                pose,
            )?;
            if notes.confirming {
                self.buttons.push((rect, hit));
            }
        }
        self.canvas.target.opacity = opacity;
        Ok(())
    }

    fn selection(&mut self, line: &Line, field: Field, span: Range<usize>) -> bool {
        let notes = self.notes;
        let y = line.y;
        let selection = notes.field.selection(notes.text(field));
        if notes.focus == Some(field)
            && !selection.is_empty()
            && selection.end > span.start
            && selection.start <= span.end
        {
            let a = line.x(selection.start);
            let b = line.x(selection.end);
            self.canvas.fill(
                [a, y - 9., (b - a).max(2.), 18.],
                3.,
                tint(SURFACE, self.accent, 0.55),
            );
        }

        !selection.is_empty()
    }

    fn caret(&mut self, line: &Line, right: f64) {
        let field = &self.notes.field;
        if field.caret_alpha(self.now, self.notes.reduced) > 0. {
            let at = (line.x(field.caret) - 0.75).min(right - 1.5);
            self.canvas
                .fill([at, line.y - 8., 1.5, 16.], 0.75, self.accent);
        }
    }

    fn line(
        &mut self,
        (field, text, start): (Field, &str, usize),
        (left, y, width): (f64, f64, f64),
        current: bool,
    ) -> Result<()> {
        let notes = self.notes;
        let focused = notes.focus == Some(field);
        let size = text_size(field);
        let mut line = Line {
            y,
            stops: stops(self.canvas.font, text, size, start)?,
        };
        let caret = notes.field.caret;
        let shift = match field {
            Field::Title if focused => notes.field.scroll_x,
            Field::Search | Field::Group | Field::Reminder if focused => {
                (line.x(caret) - width + 2.).max(0.)
            }
            _ => 0.,
        };
        let x = left - shift;
        for stop in &mut line.stops {
            stop.1 += x;
        }
        let selected = self.selection(&line, field, start..start + text.len());
        if !text.is_empty() {
            let label = self.canvas.font.private_label(text, size)?;
            let center = x + label.advance / (2. * self.canvas.target.scale);
            let color = if field == Field::Body {
                crate::canvas::HISTORY_SECONDARY
            } else {
                WHITE
            };
            self.canvas.target.draw_label(&label, (center, y), color)?;
        }
        if focused && current && !selected {
            self.caret(&line, left + width);
        }
        self.lines.push((field, line));
        Ok(())
    }
}
