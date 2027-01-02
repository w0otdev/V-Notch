use crate::Result;
use crate::canvas::{
    Canvas, Color, HISTORY_SURFACE, Rect, Target, WHITE, draw_history_card, layout_count,
    private_line, tint,
};
use crate::clock::Clip;
use crate::motion::{Curve, MainView, ValueTween};
use crate::notes::{Field, Hit, Notes};
use crate::text::{Font, Weight};
use crate::tray_view::{
    DELETE, SURFACE, chip_palette, clip_subrect, dialog_button_rects, paint_confirm_box,
    paint_dialog_button, paint_search_field, paint_toolbar_hover, resolve_accent, scaled_rect,
};
use std::ops::Range;
use vnotch_core::i18n::LocaleService;

pub const SIZE: (f64, f64) = (600., 328.);
pub const SYMBOL: &str = "\u{100968}";
const PLUS: &str = "\u{10017c}";
const SEARCH: &str = "\u{1002ab}";
const TRASH: &str = "\u{100212}";
const CLOSE: &str = "\u{10017e}";
const CHECK: &str = "\u{100185}";
const RETRY: &str = "\u{1002af}";
const LEFT: f64 = 16.;
const SPLIT: f64 = 266.;
const RIGHT: f64 = 282.;
const LIST: Rect = [LEFT, 104., 234., 208.];
const GROUPS: Rect = [LEFT, 72., 204., 24.];
const EDITOR: Rect = [RIGHT, 76., 302., 236.];
const TITLE: Rect = [RIGHT, EDITOR[1], EDITOR[2], GROUPS[3]];
const TEXT: Rect = [296., 89. + TITLE[3], 274., 209. - TITLE[3]];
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
        let glyph = font.label(SYMBOL, 14.)?;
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
    fn glass_editor_keeps_the_same_reading_surface_over_white_and_black() -> Result<()> {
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
            assert_eq!(&image.get_pixel(440, 200).0[..3], &HISTORY_SURFACE);
        }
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
    fn title_and_body_wrap_at_their_own_sizes_without_changing_the_text() -> Result<()> {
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
        assert!(title_rows > page.rows.len() - title_rows);
        assert_eq!(page.rows[title_rows].start, paragraph.len() + 1);
        assert_eq!(page.rows.last().unwrap().end, notes.body().len());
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
        assert_eq!(page.hit((310., 94.)), Some(Hit::Field(Field::Title)));
        assert_eq!(page.hit((238., 50.)), Some(Hit::New));
        assert!(!page.font.has_cached_label("Tiêu đề", TITLE_SIZE));
        assert!(!page.font.has_cached_label("Tiêu đề", 13.));
        assert!(!page.font.has_cached_label("Xin chào", BODY_SIZE));
        assert!(!page.font.has_cached_label("Xin chào", 11.5));
        assert_eq!(page.hit((558., 294.)), Some(Hit::Field(Field::Body)));
        assert_eq!(page.hit((570., 50.)), Some(Hit::Delete));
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
    title_end: usize,
    visible_lines: f64,
    lines: Vec<(Field, Line)>,
    group_width: f64,
    group_sizes: Vec<f64>,
}

fn text_rect(notes: &Notes) -> Rect {
    let mut rect = TEXT;
    if notes.error.is_some() || notes.persistence.failed {
        rect[3] -= 28.;
        if notes.persistence.conflict {
            rect[3] -= LINE * 2.;
        }
    }
    rect
}

fn text_size(field: Field, start: usize, title_end: usize) -> f32 {
    match field {
        Field::Body if start <= title_end => TITLE_SIZE,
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
            title_end: 0,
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
                stops: stops(
                    font,
                    &notes.body()[range.clone()],
                    text_size(Field::Body, range.start, self.title_end),
                    range.start,
                )?,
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

    fn wrap_body(&mut self, body: &str) -> Result<()> {
        self.rows.clear();
        let (title, rest) = body
            .split_once('\n')
            .map_or((body, None), |(title, rest)| (title, Some(rest)));
        self.title_end = title.len();
        self.wrap_section(title, 0, TITLE_SIZE)?;
        if let Some(rest) = rest {
            self.wrap_section(rest, title.len() + 1, BODY_SIZE)?;
        }
        Ok(())
    }

    fn wrap_section(&mut self, text: &str, mut start: usize, size: f32) -> Result<()> {
        if text.is_empty() {
            self.rows.push(start..start);
            return Ok(());
        }
        for line in self.font.editor_lines(text, size, TEXT[2])? {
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
            self.group_width = self.group_sizes.iter().map(|w| w + 6.).sum();
            if notes.group.is_some() {
                scroll(
                    &mut notes.group_scroll,
                    (self.group_width - 6. - GROUPS[2]).max(0.),
                    now,
                    notes.reduced,
                );
            }
        }
        Ok(())
    }

    fn body_limit(&self) -> f64 {
        (layout_count(self.rows.len()) - self.visible_lines).max(0.)
    }

    pub fn wheel(&self, notes: &mut Notes, (point, delta): ((f64, f64), i16), now: f64) {
        if notes.confirming || notes.confirm_reveal.animating(now) {
            return;
        }
        let (offset, max, step) = if point.0 > SPLIT {
            (&mut notes.editor.body_scroll, self.body_limit(), 3.)
        } else if point.1 < LIST[1] {
            (
                &mut notes.group_scroll,
                (self.group_width - GROUPS[2] - 6.).max(0.),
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
            title_end: self.title_end,
            glass: view
                .settings
                .notch_style
                .eq_ignore_ascii_case("liquidglass"),
        };
        panel.draw(&self.rows, caret_row)
    }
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
    title_end: usize,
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
        let (_, _, muted, _) = chip_palette(false, 0., self.accent);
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
        let opacity = self.canvas.target.opacity;
        self.canvas.target.opacity *= 0.4 + 0.6 * notes.group_reveal.value(self.now);
        self.groups()?;
        self.canvas.target.opacity = opacity;
        self.list()?;
        self.reminder_input()?;
        self.editor(rows, caret_row)?;
        self.confirm_delete()
    }

    fn reminder_input(&mut self) -> Result<()> {
        let notes = self.notes;
        let opacity = self.canvas.target.opacity;
        let enabled = notes.selected.is_some();
        let count = self.buttons.len();
        if !enabled {
            self.canvas.target.opacity *= 0.55;
        }
        let mut right = RIGHT + EDITOR[2];
        let can_delete = enabled && !notes.persistence.failed;
        if can_delete {
            right -= 36.;
        }
        let label = self.locale.get("notes.remind");
        let width = (self.canvas.font.label(&label, 12.)?.advance / self.canvas.target.scale + 26.)
            .clamp(80., 114.);
        self.input(
            Field::Reminder,
            [RIGHT, 36., right - RIGHT - width - 8., 28.],
            "notes.time",
        )?;
        self.button([right - width, 36., width, 28.], Hit::Remind, &label)?;
        if can_delete {
            self.button([right + 8., 36., 28., 28.], Hit::Delete, TRASH)?;
        }
        if !enabled {
            self.buttons.truncate(count);
        }
        self.canvas.target.opacity = opacity;
        Ok(())
    }

    fn button_ink(&mut self, area: Rect, hit: Hit, hover: f64) -> Color {
        let (fill, dark, _, _) = chip_palette(true, hover, self.accent);
        let (_, secondary, _, _) = chip_palette(false, hover, self.accent);
        match hit {
            Hit::New | Hit::Remind | Hit::Confirm | Hit::Retry => {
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
        let center = (x + w * 0.5, y + h * 0.5);
        let ink = self.button_ink(scaled_rect(rect, scale), hit, hover);
        let size = match hit {
            Hit::Delete | Hit::New => 13.5,
            Hit::Remind => 12.,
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
        chip_palette(false, hover, self.accent).1
    }

    fn input(&mut self, field: Field, rect: Rect, placeholder: &str) -> Result<()> {
        let [x, y, w, h] = rect;
        let hit = Hit::Field(field);
        let secondary = self.input_background(rect, hit);
        let text = self.notes.text(field);
        let due = self.notes.selected_note().and_then(|note| note.reminder);
        let clear = match field {
            Field::Search if !text.is_empty() => Some(Hit::ClearSearch),
            Field::Reminder if text.is_empty() && due.is_some() => Some(Hit::ClearReminder),
            _ => None,
        };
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
        let old = clip(&mut self.canvas.target, [left, y, right - left, h]);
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
            && let Some(when) = self.notes.selected_note().and_then(|note| note.reminder)
        {
            return self
                .canvas
                .left(&timestamp(when, true), bounds, (INPUT_SIZE, self.accent));
        }
        self.canvas.left(
            &self.locale.get(placeholder),
            bounds,
            (INPUT_SIZE, secondary),
        )
    }

    fn group_input(&mut self) -> Result<()> {
        self.input(Field::Group, [LEFT, 72., 172., 24.], "notes.group")?;
        self.button([194., 72., 24., 24.], Hit::Cancel, CLOSE)?;
        self.button([226., 72., 24., 24.], Hit::Confirm, CHECK)
    }

    fn group_label(
        &mut self,
        name: &str,
        (x, w): (f64, f64),
        (scale, ink): (f64, Color),
    ) -> Result<()> {
        let label = self.canvas.font.private_label(name, 11.5)?;
        if label.advance <= (w - 12.) * self.canvas.target.scale {
            self.canvas
                .target
                .draw_label_scaled(&label, (x + w / 2., 84.), (scale, ink))?;
        } else {
            private_line(&mut self.canvas, name, (x + 6., 84., w - 12.), (11.5, ink))?;
        }
        Ok(())
    }

    fn groups(&mut self) -> Result<()> {
        let notes = self.notes;
        if notes.focus == Some(Field::Group) {
            return self.group_input();
        }
        let old = clip(&mut self.canvas.target, GROUPS);
        let mut x = LEFT - notes.group_scroll.value(self.now);
        for (i, (name, &w)) in std::iter::once(&notes.all_label)
            .chain(&notes.book.groups)
            .zip(self.group_sizes)
            .enumerate()
        {
            let right = x + w;
            if right > LEFT && x < LEFT + GROUPS[2] {
                let group = i.checked_sub(1);
                let hit = Hit::Group(group);
                let (hover, active, scale) = notes.pose(hit, self.now);
                let (base, font, _, _) = chip_palette(false, hover, self.accent);
                let fill = tint(SURFACE, tint(base, self.accent, 0.22), active);
                let ink = tint(font, self.strong, active);
                let rect = scaled_rect([x, GROUPS[1], w, GROUPS[3]], scale);
                self.canvas.control_fill(
                    rect,
                    rect[3] / 2.,
                    (tint(fill, WHITE, hover * 0.05), self.glass),
                );
                self.group_label(name, (x, w), (scale, ink))?;
                let from = x.max(LEFT);
                self.buttons
                    .push(([from, 72., right.min(LEFT + GROUPS[2]) - from, 24.], hit));
            }
            x = right + 6.;
        }
        self.canvas.target.clip = old;
        self.button([x.min(226.), 72., 24., 24.], Hit::AddGroup, PLUS)
    }

    fn list(&mut self) -> Result<()> {
        let notes = self.notes;
        let old = clip(&mut self.canvas.target, LIST);
        let alpha = self.canvas.target.opacity;
        let reveal = notes.list_reveal.value(self.now);
        let offset = notes.list_scroll.value(self.now);
        let (_, _, muted, _) = chip_palette(false, 0., self.accent);
        if notes.visible.is_empty() && !notes.search.is_empty() {
            self.canvas.left(
                &self.locale.get("notes.noMatches"),
                (LEFT + 12., LIST[1] + 20., LIST[2] - 24.),
                (12., muted),
            )?;
        }
        for (i, &index) in notes.visible.iter().enumerate() {
            let y = LIST[1] + (layout_count(i) - offset) * ROW + (1. - reveal) * 8.;
            if y >= LIST[1] + LIST[3] {
                break;
            }
            if y + ROW <= LIST[1] {
                continue;
            }
            self.canvas.target.opacity = alpha * (0.4 + 0.6 * reveal);
            self.row(index, y)?;
        }
        self.canvas.target.clip = old;
        self.canvas.target.opacity = alpha;
        Ok(())
    }

    fn row(&mut self, index: usize, y: f64) -> Result<()> {
        let notes = self.notes;
        let alpha = self.canvas.target.opacity;
        let hit = Hit::Row(index);
        let (hover, active, scale) = notes.pose(hit, self.now);
        let rect = scaled_rect([LEFT, y, LIST[2], ROW - 4.], scale);
        if hover > 0. && active < 1. {
            self.canvas.target.opacity = alpha * hover * (1. - active);
            draw_history_card(&mut self.canvas, rect, false, (self.accent, false));
        }
        if active > 0. {
            self.canvas.target.opacity = alpha * active;
            draw_history_card(&mut self.canvas, rect, true, (self.accent, false));
        }
        self.canvas.target.opacity = alpha;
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
        let (_, secondary, muted, _) = chip_palette(false, 0., self.accent);
        let note = &self.notes.book.notes[index];
        let mut lines = note.text.lines().map(str::trim).filter(|s| !s.is_empty());
        let fallback = self.locale.get("notes.untitled");
        let title = if note.title.trim().is_empty() {
            lines.next().unwrap_or(&fallback)
        } else {
            note.display_title(&fallback)
        };
        let excerpt = if note.title.trim().is_empty() {
            lines.next().unwrap_or_default()
        } else {
            note.excerpt()
        };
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
            &title[..title.floor_char_boundary(title.len().min(256))],
            (left, top, right - left - width - 8.),
            (13., WHITE),
        )?;
        private_line(
            &mut self.canvas,
            &excerpt[..excerpt.floor_char_boundary(excerpt.len().min(256))],
            (left, mid + 9., right - left),
            (11.5, secondary),
        )
    }

    fn editor(&mut self, rows: &[Range<usize>], current: usize) -> Result<()> {
        let notes = self.notes;
        let (_, _, muted, _) = chip_palette(false, 0., self.accent);
        let hit = Hit::Field(Field::Body);
        let (hover, focus, _) = notes.pose(hit, self.now);
        let base = HISTORY_SURFACE;
        self.canvas
            .fill(EDITOR, 14., tint(base, WHITE, 0.015 * hover));
        if focus > 0. {
            self.canvas
                .rounded_ring(EDITOR, 14., (1., tint(base, self.accent, 0.42 * focus)));
        }
        let opacity = self.canvas.target.opacity;
        let reveal = notes.reveal.value(self.now);
        if notes.selected.is_none() && !notes.editor.draft {
            self.canvas.target.opacity *= 0.35 + 0.65 * reveal;
            self.empty_editor(muted)?;
        } else {
            if !notes.confirming {
                self.buttons.push((EDITOR, hit));
            }
            self.canvas.target.opacity *= 0.35 + 0.65 * reveal;
            self.body_lines(rows, current)?;
        }
        self.canvas.target.opacity = opacity * (0.35 + 0.65 * notes.footer_reveal.value(self.now));
        self.input(Field::Title, TITLE, "notes.title")?;
        self.status()?;
        self.canvas.target.opacity = opacity;
        Ok(())
    }

    fn empty_editor(&mut self, muted: Color) -> Result<()> {
        let label = self.locale.get("notes.empty");
        let old = clip(&mut self.canvas.target, TEXT);
        let lines = self
            .canvas
            .font
            .private_lines(&label, INPUT_SIZE, TEXT[2])?;
        let top = EDITOR[1] + (EDITOR[3] - LINE * layout_count(lines.len())) / 2.;
        for (i, text) in lines.iter().enumerate() {
            self.canvas.label(
                text,
                (RIGHT + EDITOR[2] / 2., top + (layout_count(i) + 0.5) * LINE),
                (INPUT_SIZE, muted),
            )?;
        }
        self.canvas.target.clip = old;

        Ok(())
    }

    fn body_lines(&mut self, rows: &[Range<usize>], current: usize) -> Result<()> {
        let notes = self.notes;
        let reveal = notes.reveal.value(self.now);
        let area = text_rect(notes);
        let old = clip(&mut self.canvas.target, area);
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
                (TEXT[0] + 10. * (1. - reveal), y, TEXT[2]),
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
        let reveal = notes.confirm_reveal.value(self.now);
        if !notes.confirming && reveal <= 0.001 {
            return Ok(());
        }
        self.buttons.clear();
        let opacity = self.canvas.target.opacity;
        self.canvas.target.opacity *= reveal * 0.62;
        self.canvas
            .fill([0., 32., SIZE.0, SIZE.1 - 32.], 0., [0; 3]);
        self.canvas.target.opacity = opacity * reveal;
        let cx = SIZE.0 / 2.;
        let cy = f64::midpoint(SIZE.1, 32.) + (1. - reveal) * 8.;
        paint_confirm_box(&mut self.canvas, (cx, cy), 1. - reveal);
        let [cancel, confirm] = dialog_button_rects(cx, cy + 26.);
        let message = self.locale.get("notes.delete");
        let width = confirm[0] + confirm[2] - cancel[0];
        let lines = self.canvas.font.private_lines(&message, 13., width)?;
        let mut y = cy - LINE * (layout_count(lines.len()) + 1.) * 0.5;
        for line in lines {
            self.canvas.label(line, (cx, y), (13., WHITE))?;
            y += LINE;
        }
        self.confirm_buttons([cancel, confirm])?;
        self.canvas.target.opacity = opacity;
        Ok(())
    }

    fn confirm_buttons(&mut self, [cancel, confirm]: [Rect; 2]) -> Result<()> {
        let notes = self.notes;
        for (rect, hit, key) in [
            (cancel, Hit::Cancel, "clipboard.cancel"),
            (confirm, Hit::Confirm, "clipboard.delete"),
        ] {
            let (hover, _, scale) = notes.pose(hit, self.now);
            let pose = crate::tray::ControlPose {
                hover,
                press: ((1. - scale) / 0.08).clamp(0., 1.),
            };
            paint_dialog_button(
                &mut self.canvas,
                rect,
                (&self.locale.get(key), hit == Hit::Confirm),
                pose,
            )?;
            if notes.confirming {
                self.buttons.push((rect, hit));
            }
        }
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
            let at = line.x(field.caret).min(right - 1.5);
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
        let size = text_size(field, start, self.title_end);
        let mut line = Line {
            y,
            stops: stops(self.canvas.font, text, size, start)?,
        };
        let caret = notes.field.caret;
        let shift = if focused && field != Field::Body {
            (line.x(caret) - width + 2.).max(0.)
        } else {
            0.
        };
        let x = left - shift;
        for stop in &mut line.stops {
            stop.1 += x;
        }
        let selected = self.selection(&line, field, start..start + text.len());
        if !text.is_empty() {
            let label = self.canvas.font.private_label(text, size)?;
            let center = x + label.advance / (2. * self.canvas.target.scale);
            let color = if field == Field::Body && start > self.title_end {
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
