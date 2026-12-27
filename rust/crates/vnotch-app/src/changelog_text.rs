//! Render the same markdown IR as `MarkdownWpfRenderer`. All dimensions are DIPs.
use crate::Result;
use crate::canvas::{Canvas, Color, Rect, WHITE};
use crate::text::Font;
use std::io::{Cursor, Write as _};
use std::sync::{Arc, OnceLock};
use vnotch_core::foundation::arena::{FrameArena, SliceSpan, StrSpan};
use vnotch_core::foundation::markdown::{MarkdownIrOp as Op, MarkdownOptions, markdown_build_ir};

const RUN_CODE: u8 = 1 << 0;
const RUN_ITALIC: u8 = 1 << 1;
const RUN_STRIKE: u8 = 1 << 2;

static EMPTY_DOC_STRINGS: OnceLock<Arc<str>> = OnceLock::new();

fn empty_doc_strings() -> Arc<str> {
    Arc::clone(EMPTY_DOC_STRINGS.get_or_init(|| Arc::from("")))
}

#[derive(Clone, Copy)]
struct Run {
    block: u32,
    rect: Rect,
    text: StrSpan,
    url: StrSpan,
    size: f32,
    color: Color,
    flags: u8,
}

impl Run {
    const fn is_code(self) -> bool {
        (self.flags & RUN_CODE) != 0
    }

    const fn is_italic(self) -> bool {
        (self.flags & RUN_ITALIC) != 0
    }

    const fn is_strike(self) -> bool {
        (self.flags & RUN_STRIKE) != 0
    }

    const fn has_url(self) -> bool {
        !self.url.is_empty()
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct NoteOverlay<'a> {
    pub reveal: Option<&'a super::reveal::Reveal>,
    pub active_link: Option<(usize, bool)>,
    pub focus: Option<usize>,
}

pub struct Document {
    pub blocks: usize,
    strings: Arc<str>,
    runs: Vec<Run>,
    links: Vec<SliceSpan<Run>>,
    underline_links: bool,
    quotes: Vec<(u32, Rect)>,
    pub height: f64,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            blocks: 0,
            strings: empty_doc_strings(),
            runs: Vec::new(),
            links: Vec::new(),
            underline_links: false,
            quotes: Vec::new(),
            height: 0.0,
        }
    }
}

#[derive(Default)]
struct Emphasis {
    italic: bool,
    strike: bool,
    strong: bool,
}

#[derive(Default)]
struct Layout {
    doc: Document,
    strings: String,
    scratch: FrameArena,
    clusters: Vec<(usize, f64)>,
    terms: bool,
    width: f64,
    scale: f64,
    list: Vec<Option<u64>>,
    quotes: Vec<(u32, f64, f64)>,
    heading: u8,
    emphasis: Emphasis,
    link: StrSpan,
    link_start: u32,
    code: bool,
    x: f64,
    line_height: f64,
    indent: f64,
}

struct Inline {
    size: f32,
    color: Color,
    code: bool,
    width: f64,
    start: usize,
}

fn append_doc_str(buf: &mut String, value: &str) -> StrSpan {
    let offset = u32::try_from(buf.len()).unwrap_or(u32::MAX);
    let len = u32::try_from(value.len()).unwrap_or(u32::MAX);
    buf.push_str(value);
    StrSpan::new(offset, len)
}

fn format_marker(buf: &mut [u8; 24], number: u64) -> &str {
    let mut cur = Cursor::new(&mut buf[..]);
    if write!(cur, "{number}. ").is_ok() {
        let len = usize::try_from(cur.position()).unwrap_or(0);
        if let Ok(text) = std::str::from_utf8(&buf[..len]) {
            return text;
        }
    }
    "•  "
}

impl Layout {
    fn block_u32(&self) -> u32 {
        u32::try_from(self.doc.blocks).unwrap_or(u32::MAX)
    }

    fn begin_heading(&mut self, level: u8) {
        self.heading = level;
        self.doc.height += match (self.terms, level) {
            (true, 1) => 4.0,
            (true, 2) => 24.0,
            (true, 3) => 16.0,
            _ => 12.0,
        };
    }

    fn finish_line(&mut self, op: &Op) {
        if self.x > 0.0 {
            self.doc.height += self.line_height
                + if matches!(op, Op::HardBreak) {
                    0.0
                } else if self.terms && self.heading > 0 {
                    match self.heading {
                        1 => 10.0,
                        2 => 8.0,
                        3 => 6.0,
                        _ => 4.0,
                    }
                } else if self.terms && self.list.is_empty() && self.quotes.is_empty() {
                    12.0
                } else {
                    8.0
                };
        }
        self.heading = 0;
        self.emphasis.strong = false;
        self.code = false;
        self.x = 0.0;
    }

    fn rule(&mut self) {
        let width = self.width;
        self.doc.height += 8.0;
        self.doc.runs.push(Run {
            block: self.block_u32(),
            rect: [0.0, self.doc.height, width, 1.0],
            text: StrSpan::EMPTY,
            url: StrSpan::EMPTY,
            color: [42; 3],
            size: 0.0,
            flags: 0,
        });
        self.doc.height += 9.0;
    }

    fn take_marker(&mut self) -> Option<u64> {
        self.indent += 14.0;
        self.x = self.indent - 14.0;
        match self.list.last_mut() {
            Some(Some(number)) => {
                let current = *number;
                *number = number.saturating_add(1);
                Some(current)
            }
            _ => None,
        }
    }

    fn block(&mut self, op: &Op) {
        match op {
            Op::StartHeading { level } => self.begin_heading(*level),
            Op::StartBlockQuote => {
                let block = self.block_u32().saturating_add(1);
                self.quotes.push((block, self.indent, self.doc.height));
                self.doc.height += 4.0;
                self.indent += 15.0;
            }
            Op::EndBlockQuote => {
                if let Some((block, left, start)) = self.quotes.pop() {
                    let rect = [left, start, 3.0, self.doc.height - start];
                    self.doc.quotes.push((block.min(self.block_u32()), rect));
                }
                self.indent -= 15.0;
            }
            Op::StartList { ordered, start } => self.list.push(ordered.then_some(*start)),
            Op::EndList => {
                self.list.pop();
            }
            Op::EndItem => {
                self.indent -= 14.0;
                if self.x > 0.0 {
                    self.doc.height += self.line_height + 8.0;
                }
                self.x = 0.0;
            }
            Op::EndTableCell => self.x += 14.0,
            Op::Rule => self.rule(),
            _ => {}
        }
    }

    fn start_link(&mut self, url: &str) {
        self.link_start = u32::try_from(self.doc.runs.len()).unwrap_or(u32::MAX);
        self.link = if !url.is_empty() && vnotch_core::security::launcher::validate_url(url).0 {
            append_doc_str(&mut self.strings, url)
        } else {
            StrSpan::EMPTY
        };
    }

    fn end_link(&mut self) {
        let had_link = !self.link.is_empty();
        self.link = StrSpan::EMPTY;
        let end = u32::try_from(self.doc.runs.len()).unwrap_or(u32::MAX);
        if had_link && end > self.link_start {
            self.doc
                .links
                .push(SliceSpan::new(self.link_start, end - self.link_start));
        }
    }

    fn format_span(&mut self, op: Op) {
        match op {
            Op::StartStrong | Op::StartTableHead => self.emphasis.strong = true,
            Op::StartEmphasis | Op::EndEmphasis => {
                self.emphasis.italic = matches!(op, Op::StartEmphasis);
            }
            Op::StartStrikethrough | Op::EndStrikethrough => {
                self.emphasis.strike = matches!(op, Op::StartStrikethrough);
            }
            Op::EndStrong => self.emphasis.strong = false,
            Op::StartLink { url, .. } => self.start_link(&url),
            Op::EndLink => self.end_link(),
            Op::StartCodeBlock { .. } => self.code = true,
            Op::EndCodeBlock
            | Op::EndHeading
            | Op::EndTableHead
            | Op::EndTableRow
            | Op::EndParagraph
            | Op::HardBreak => self.finish_line(&op),
            _ => self.block(&op),
        }
    }

    fn emit_inline(
        &mut self,
        font: &mut Font,
        (text, inline_code, marker): (&str, bool, bool),
    ) -> Result<()> {
        let style = self.inline(text, inline_code)?;
        self.wrap(font, text, (style, marker))
    }

    fn apply(&mut self, op: Op, font: &mut Font) -> Result<()> {
        if matches!(
            op,
            Op::StartHeading { .. }
                | Op::StartParagraph
                | Op::StartList { .. }
                | Op::StartCodeBlock { .. }
                | Op::Rule
        ) {
            self.doc.blocks += 1;
        }
        let mut marker_buf = [0u8; 24];
        match op {
            Op::StartItem => {
                let text = self
                    .take_marker()
                    .map_or("•  ", |n| format_marker(&mut marker_buf, n));
                self.emit_inline(font, (text, false, true))
            }
            Op::TaskCheck(yes) => {
                self.emit_inline(font, (if yes { "☑ " } else { "☐ " }, false, false))
            }
            Op::Text(text) => self.emit_inline(font, (&text, false, false)),
            Op::CodeInline(text) => self.emit_inline(font, (&text, true, false)),
            Op::SoftBreak => self.emit_inline(font, (" ", false, false)),
            other => {
                self.format_span(other);
                Ok(())
            }
        }
    }

    fn inline(&mut self, text: &str, inline_code: bool) -> Result<Inline> {
        let size = match self.heading {
            0 => 13.0,
            1 if self.terms => 18.0,
            2 if self.terms => 15.0,
            3 if self.terms => 13.5,
            _ if self.terms => 13.0,
            1 => 20.0,
            2 => 18.0,
            3 => 16.0,
            _ => 14.5,
        };
        let natural = f64::from(size) * 2444.0 / 2048.0;
        self.line_height = if self.heading > 0 {
            natural
        } else if self.terms {
            22.0
        } else {
            20.0
        };
        Ok(Inline {
            size,
            color: self.color(text),
            code: inline_code || self.code,
            width: self.width - 4.0 * f64::from(u32::try_from(self.quotes.len())?),
            start: self.doc.runs.len(),
        })
    }

    fn color(&self, text: &str) -> Color {
        if self.terms && !self.link.is_empty() {
            WHITE
        } else if !self.link.is_empty() || text == "•  " {
            [0, 102, 255]
        } else if self.heading > 0 || self.emphasis.strong {
            WHITE
        } else if !self.quotes.is_empty() {
            [140, 149, 158]
        } else if self.terms {
            [173; 3]
        } else if self.code || !self.list.is_empty() {
            [224; 3]
        } else {
            [204; 3]
        }
    }

    fn wrap(&mut self, font: &mut Font, text: &str, (style, marker): (Inline, bool)) -> Result<()> {
        // Measure one inline at a time. Rasterize only the visible lines in draw_notes.
        let mut clusters = std::mem::take(&mut self.clusters);
        let result = font
            .clusters_into(text, style.size, &mut clusters)
            .and_then(|()| self.wrap_with_clusters(font, (text, style, marker), &clusters));
        self.clusters = clusters;
        result
    }

    fn wrap_with_clusters(
        &mut self,
        font: &mut Font,
        (text, style, marker): (&str, Inline, bool),
        clusters: &[(usize, f64)],
    ) -> Result<()> {
        let mut units = 0;
        let mut widths = clusters.iter().copied().peekable();
        let mut advance_end = 0.0;
        for token in text.split_inclusive(char::is_whitespace) {
            let glyphs = token.trim_end();
            let start = advance_end;
            units += glyphs.encode_utf16().count();
            while widths.peek().is_some_and(|&(end, _)| end <= units) {
                if let Some((_, width)) = widths.next() {
                    advance_end = width;
                }
            }
            let advance = advance_end - start;
            let space = if token.len() > glyphs.len() {
                units += token[glyphs.len()..].encode_utf16().count();
                let before = advance_end;
                while let Some((_, width)) = widths.next_if(|&(end, _)| end <= units) {
                    advance_end = width;
                }
                advance_end - before
            } else {
                0.0
            };
            if self.x == 0.0 && !marker {
                self.x = self.indent;
            }
            self.word(font, &style, (glyphs, advance))?;
            self.advance(token, space, marker);
        }
        Ok(())
    }

    fn advance(&mut self, token: &str, space: f64, marker: bool) {
        self.x += space;
        if marker {
            self.x = self.indent;
        }
        if token.ends_with('\n') {
            self.x = 0.0;
            self.doc.height += self.line_height;
        }
    }

    fn word(
        &mut self,
        font: &mut Font,
        style: &Inline,
        (glyphs, advance): (&str, f64),
    ) -> Result<()> {
        let available = (style.width - self.indent).max(1.0) * self.scale;
        if advance * self.scale <= available {
            if !glyphs.is_empty() {
                if self.x > self.indent && self.x + advance > style.width {
                    self.x = self.indent;
                    self.doc.height += self.line_height;
                }
                self.append(style, glyphs, advance);
                self.x += advance;
            }
            return Ok(());
        }
        let mut scratch = std::mem::take(&mut self.scratch);
        scratch.reset();
        let result = self.wrap_overflow_word(font, (style, glyphs, available), &mut scratch);
        self.scratch = scratch;
        result
    }

    fn wrap_overflow_word(
        &mut self,
        font: &mut Font,
        (style, glyphs, available): (&Inline, &str, f64),
        scratch: &mut FrameArena,
    ) -> Result<()> {
        let wrapped = font.wrap_lines_into(glyphs, (available, style.size), scratch)?;
        let spans = scratch.str_spans(wrapped);
        for &part_span in spans {
            let part = scratch.str(part_span);
            if part.is_empty() {
                continue;
            }
            let part_advance = font.label(part, style.size)?.advance / self.scale;
            if self.x > self.indent && self.x + part_advance > style.width {
                self.x = self.indent;
                self.doc.height += self.line_height;
            }
            self.append(style, part, part_advance);
            self.x += part_advance;
        }
        Ok(())
    }

    fn try_coalesce_last(&mut self, style: &Inline, part: &str, advance: f64) -> bool {
        if self.doc.runs.len() <= style.start {
            return false;
        }
        let Some(last) = self.doc.runs.last_mut() else {
            return false;
        };
        let end = (last.text.offset as usize) + (last.text.len as usize);
        if (last.rect[1] - self.doc.height).abs() > f64::EPSILON
            || (last.text.len as usize) + part.len() >= 255
            || end != self.strings.len()
        {
            return false;
        }
        if self.x > last.rect[0] + last.rect[2] + 0.01 {
            self.strings.push(' ');
        }
        self.strings.push_str(part);
        let new_len = self.strings.len() - last.text.offset as usize;
        last.text.len = u32::try_from(new_len).unwrap_or(u32::MAX);
        last.rect[2] = self.x + advance - last.rect[0];
        true
    }

    fn append(&mut self, style: &Inline, part: &str, advance: f64) {
        // Keep a single glyph run per inline per line so DirectWrite
        // can position each glyph from the same fractional origin.
        if self.try_coalesce_last(style, part, advance) {
            return;
        }
        let height = if self.terms {
            f64::from(style.size) * 2444.0 / 2048.0
        } else {
            self.line_height
        };
        let text = append_doc_str(&mut self.strings, part);
        let flags = (u8::from(style.code) * RUN_CODE)
            | (u8::from(self.emphasis.italic) * RUN_ITALIC)
            | (u8::from(self.emphasis.strike) * RUN_STRIKE);
        self.doc.runs.push(Run {
            block: self.block_u32(),
            rect: [self.x, self.doc.height, advance, height],
            text,
            url: self.link,
            size: style.size,
            color: style.color,
            flags,
        });
    }
}

impl Run {
    fn draw_italic(
        self,
        surface: &mut Canvas<'_>,
        (left, top): (f64, f64),
        strings: &str,
    ) -> Result<()> {
        let scale = surface.target.scale;
        let [x, y, w, h] = self.rect;
        let label = surface.font.label(self.text.slice(strings), self.size)?;
        let origin = surface.target.origin;
        let clip = surface.target.clip;
        let baseline = top + y + h / 2.0;
        let first = crate::dialogs::pixels(top + y + origin.1, scale).max(clip.top);
        let last = crate::dialogs::pixels(top + y + h + origin.1, scale).min(clip.bottom);
        for row in first..last {
            surface.target.clip.top = row;
            surface.target.clip.bottom = row + 1;
            let skew = (baseline + origin.1 - f64::from(row) / scale) * 0.2;
            surface
                .target
                .draw_label(label, (left + x + w / 2.0 + skew, baseline), self.color)?;
        }
        surface.target.clip = clip;
        Ok(())
    }

    fn draw(self, surface: &mut Canvas<'_>, (left, top): (f64, f64), strings: &str) -> Result<()> {
        let [x, y, w, h] = self.rect;
        if self.size == 0.0 {
            surface.fill([x + left, y + top, w, h], 0.0, self.color);
        } else {
            if self.is_code() {
                surface.fill([left + x, top + y + 2.0, w, h - 4.0], 0.0, [33; 3]);
            }
            if self.is_italic() {
                self.draw_italic(surface, (left, top), strings)?;
            } else {
                surface.menu_text(
                    self.text.slice(strings),
                    (left + x, top + y + h / 2.0, w + 2.0),
                    (self.size, self.color),
                )?;
            }
            if self.is_strike() {
                surface.fill([left + x, top + y + h * 0.5, w, 1.0], 0.0, self.color);
            }
        }
        Ok(())
    }
}

fn link_range(span: SliceSpan<Run>) -> std::ops::Range<usize> {
    let start = span.offset as usize;
    start..start.saturating_add(span.len())
}

impl Document {
    fn run_url(&self, run: Run) -> Option<&str> {
        run.has_url().then(|| run.url.slice(&self.strings))
    }

    pub(super) fn empty_notes(text: &str, font: &mut Font, width: f64, scale: f64) -> Result<Self> {
        let mut doc = Self::layout(text, font, (width, scale), false)?;
        for run in &mut doc.runs {
            run.flags |= RUN_ITALIC;
            run.color = [136; 3];
            run.rect[3] = 13.0 * 2444.0 / 2048.0;
        }
        Ok(doc)
    }

    pub fn layout(
        text: &str,
        font: &mut Font,
        (width, scale): (f64, f64),
        terms: bool,
    ) -> Result<Self> {
        let raw = markdown_build_ir(
            text,
            MarkdownOptions {
                https_only_links: true,
                soft_break_as_space: true,
                stream_close_spans: false,
                link_images: !terms,
            },
        )?;
        let ops: Vec<Op> = postcard::from_bytes(&raw)?;
        let mut layout = Layout {
            width,
            scale,
            terms,
            line_height: 20.0,
            strings: String::with_capacity(text.len()),
            ..Layout::default()
        };
        for op in ops {
            layout.apply(op, font)?;
        }
        if layout.x > 0.0 {
            layout.doc.height += layout.line_height;
        }
        layout.doc.underline_links = terms;
        layout.doc.strings = Arc::from(layout.strings);
        Ok(layout.doc)
    }

    pub fn link_count(&self) -> usize {
        self.links.len()
    }

    pub fn link_info(&self, index: usize) -> Option<(&str, Rect)> {
        let span = *self.links.get(index)?;
        let first = *self.runs.get(span.offset as usize)?;
        Some((self.run_url(first)?, first.rect))
    }

    pub fn draw_terms(
        &self,
        surface: &mut Canvas<'_>,
        (left, top): (f64, f64),
        focus: Option<usize>,
    ) -> Result<()> {
        self.draw_notes(
            surface,
            (left, top),
            NoteOverlay {
                focus,
                ..NoteOverlay::default()
            },
        )
    }

    fn link_range_at(&self, index: usize) -> Option<std::ops::Range<usize>> {
        self.links.get(index).copied().map(link_range)
    }

    pub(super) fn draw_notes(
        &self,
        surface: &mut Canvas<'_>,
        (left, top): (f64, f64),
        overlay: NoteOverlay<'_>,
    ) -> Result<()> {
        let (scale, origin, opacity) = (
            surface.target.scale,
            surface.target.origin,
            surface.target.opacity,
        );
        let start = f64::from(surface.target.clip.top) / scale - origin.1 - top;
        let end = f64::from(surface.target.clip.bottom) / scale - origin.1 - top;
        let first = self.runs.partition_point(|run| run.rect[1] + 24.0 < start);
        self.draw_quotes(surface, ((left, top), (start, end)), overlay.reveal);
        let focused_runs = overlay.focus.and_then(|i| self.link_range_at(i));
        let active_runs = overlay
            .active_link
            .and_then(|(i, pressed)| self.link_range_at(i).map(|r| (r, pressed)));
        for (index, &run) in self.runs.iter().enumerate().skip(first) {
            if run.rect[1] > end + 20.0 {
                break;
            }
            if !apply_reveal(
                surface,
                overlay.reveal,
                (origin.1, opacity),
                run.block as usize,
            ) {
                continue;
            }
            run.draw(surface, (left, top), &self.strings)?;
            let focused = focused_runs.as_ref().is_some_and(|r| r.contains(&index));
            let hovered = active_runs
                .as_ref()
                .and_then(|(r, pressed)| r.contains(&index).then_some(*pressed));
            self.draw_link_underline(surface, (left, top), (run, focused, hovered));
        }
        (surface.target.origin, surface.target.opacity) = (origin, opacity);
        Ok(())
    }

    fn draw_quotes(
        &self,
        surface: &mut Canvas<'_>,
        ((left, top), (start, end)): ((f64, f64), (f64, f64)),
        reveal: Option<&super::reveal::Reveal>,
    ) {
        let origin_y = surface.target.origin.1;
        let opacity = surface.target.opacity;
        for &(block, [x, y, w, h]) in &self.quotes {
            if y + h >= start
                && y <= end
                && apply_reveal(surface, reveal, (origin_y, opacity), block as usize)
            {
                surface.fill([left + x, top + y, w, h], 0.0, [38; 3]);
            }
        }
        surface.target.origin.1 = origin_y;
        surface.target.opacity = opacity;
    }

    fn draw_link_underline(
        &self,
        surface: &mut Canvas<'_>,
        (left, top): (f64, f64),
        (run, focused, hovered): (Run, bool, Option<bool>),
    ) {
        if !run.has_url() || (!focused && hovered.is_none() && !self.underline_links) {
            return;
        }
        let [x, y, w, h] = run.rect;
        let thickness = if focused || hovered == Some(true) {
            2.0
        } else {
            1.0
        };
        let color = if focused { [112, 184, 255] } else { run.color };
        surface.fill([left + x, top + y + h - 1.0, w, thickness], 0.0, color);
    }

    pub fn link(&self, point: (f64, f64)) -> Option<&str> {
        self.revealed_link(point, None)
    }

    pub(super) fn revealed_link_index(
        &self,
        point: (f64, f64),
        reveal: Option<&super::reveal::Reveal>,
    ) -> Option<(usize, &str)> {
        for (link_idx, &span) in self.links.iter().enumerate() {
            let Some(slice) = self.runs.get(link_range(span)) else {
                continue;
            };
            for &run in slice {
                let url = self.run_url(run)?;
                let (opacity, dy) =
                    reveal.map_or((1.0, 0.0), |r| r.pose(run.block as usize, false));
                if opacity > 0.0 && crate::dialogs::inside(run.rect, (point.0, point.1 - dy)) {
                    return Some((link_idx, url));
                }
            }
        }
        None
    }

    pub(super) fn revealed_link(
        &self,
        point: (f64, f64),
        reveal: Option<&super::reveal::Reveal>,
    ) -> Option<&str> {
        self.revealed_link_index(point, reveal).map(|(_, url)| url)
    }
}

fn apply_reveal(
    surface: &mut Canvas<'_>,
    reveal: Option<&super::reveal::Reveal>,
    (origin_y, opacity): (f64, f64),
    block: usize,
) -> bool {
    let Some(reveal) = reveal else {
        return true;
    };
    let (fade, slide) = reveal.pose(block, false);
    if fade <= 0.0 {
        return false;
    }
    surface.target.opacity = opacity * fade;
    surface.target.origin.1 = origin_y + slide;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapped_terms_links_are_single_tab_stops_with_the_terms_foreground() -> Result<()> {
        let mut font = Font::animated(96, crate::text::Weight::Bold)?;
        let doc = Document::layout(
            "[A long link across many lines](https://example.org) and [next](https://example.com)",
            &mut font,
            (80.0, 1.0),
            true,
        )?;
        assert_eq!(doc.links.len(), 2);
        assert!(doc.links[0].len() > 1);
        assert_eq!(
            doc.link_info(1).map(|(url, _)| url),
            Some("https://example.com")
        );
        assert!(
            doc.runs
                .iter()
                .filter(|run| run.has_url())
                .all(|r| r.color == WHITE)
        );
        // All runs of the wrapped link share one deduplicated URL span inside the contiguous Arc<str>.
        let first_span = doc.runs[link_range(doc.links[0])][0].url;
        assert!(
            doc.runs[link_range(doc.links[0])]
                .iter()
                .all(|r| r.url == first_span)
        );
        Ok(())
    }

    #[test]
    fn links_move_with_their_revealing_block_and_ignore_hidden_runs() -> Result<()> {
        let mut font = Font::animated(96, crate::text::Weight::Bold)?;
        let doc = Document::layout(
            "[More](https://example.org)",
            &mut font,
            (240.0, 1.0),
            false,
        )?;
        let run = *doc.runs.iter().find(|run| run.has_url()).ok_or("link")?;
        let mut reveal = super::super::reveal::Reveal::default();
        reveal.start(doc.blocks + 1, 0)?;
        let origin = (run.rect[0] + 1.0, run.rect[1] + 1.0);
        assert_eq!(doc.revealed_link(origin, Some(&reveal)), None);
        reveal.tick(0.10);
        let dy = reveal.pose(run.block as usize, false).1;
        assert_eq!(
            doc.revealed_link((origin.0, origin.1 + dy), Some(&reveal)),
            doc.run_url(run)
        );
        Ok(())
    }

    #[test]
    fn inline_styles_and_link_hit_testing_survive_wrapping() -> Result<()> {
        let mut font = Font::animated(96, crate::text::Weight::Bold)?;
        let doc = Document::layout(
            "> *emphasis* and `code`\n\n[release notes](https://example.com) [blocked](file:///bad)",
            &mut font,
            (125.0, 1.0),
            false,
        )?;
        assert_eq!(doc.quotes.len(), 1);
        assert!(doc.runs.iter().any(|r| r.is_italic()));
        assert!(doc.runs.iter().any(|r| r.is_code()));
        let link = *doc
            .runs
            .iter()
            .find(|r| r.has_url())
            .ok_or("missing https link")?;
        assert_eq!(
            doc.link((link.rect[0] + 1.0, link.rect[1] + 1.0)),
            Some("https://example.com")
        );
        assert!(
            !doc.runs
                .iter()
                .any(|r| doc.run_url(*r).is_some_and(|u| u.starts_with("file:")))
        );
        Ok(())
    }

    #[test]
    fn wrap_keeps_cluster_sync_across_crlf_and_repeated_whitespace() -> Result<()> {
        let mut font = Font::animated(96, crate::text::Weight::Bold)?;
        let doc = Document::layout(
            "```\nAlpha   Beta\r\nGamma   Delta\r\nTiếng Việt  📁\n```",
            &mut font,
            (260.0, 1.0),
            false,
        )?;
        assert!(
            doc.runs
                .iter()
                .any(|r| r.text.slice(&doc.strings).contains("Alpha"))
        );
        assert!(
            doc.runs
                .iter()
                .any(|r| r.text.slice(&doc.strings).contains("Delta"))
        );
        assert!(
            doc.runs
                .iter()
                .any(|r| r.text.slice(&doc.strings).contains("📁"))
        );
        assert!(doc.runs.iter().all(|r| r.rect[2] > 0.0));
        Ok(())
    }

    #[test]
    fn blockquote_bars_reveal_with_their_block_instead_of_drawing_hidden() -> Result<()> {
        let mut font = Font::animated(96, crate::text::Weight::Bold)?;
        let doc = Document::layout("> Quoted line", &mut font, (240.0, 1.0), false)?;
        let mut reveal = super::super::reveal::Reveal::default();
        reveal.start(doc.blocks + 1, 0)?;
        let mut render = |r: &super::super::reveal::Reveal| -> Result<image::RgbaImage> {
            let mut img = image::RgbaImage::from_pixel(260, 80, image::Rgba([9, 9, 10, 255]));
            let mut s = crate::dialogs::canvas(&mut img, &mut font, 1.0);
            let overlay = NoteOverlay {
                reveal: Some(r),
                ..NoteOverlay::default()
            };
            doc.draw_notes(&mut s, (10.0, 10.0), overlay)?;
            Ok(img)
        };
        assert!(render(&reveal)?.pixels().all(|p| p.0 == [9, 9, 10, 255]));
        reveal.tick(1.0);
        assert!(render(&reveal)?.pixels().any(|p| p.0[..3] == [38, 38, 38]));
        Ok(())
    }

    #[test]
    fn active_link_underline_targets_only_matching_link_index_for_duplicate_urls() -> Result<()> {
        let mut font = Font::animated(96, crate::text::Weight::Bold)?;
        let text = "[First](https://example.org)\n\n[Second](https://example.org)";
        let doc = Document::layout(text, &mut font, (240.0, 1.0), false)?;
        let (_, r0) = doc.link_info(0).ok_or("first link")?;
        let (_, r1) = doc.link_info(1).ok_or("second link")?;
        assert_eq!(
            doc.revealed_link_index((r1[0] + 1.0, r1[1] + 1.0), None),
            Some((1, "https://example.org"))
        );
        let mut render = |active_link| -> Result<image::RgbaImage> {
            let mut img = image::RgbaImage::from_pixel(260, 100, image::Rgba([9, 9, 10, 255]));
            let mut s = crate::dialogs::canvas(&mut img, &mut font, 1.0);
            let overlay = NoteOverlay {
                active_link,
                ..NoteOverlay::default()
            };
            doc.draw_notes(&mut s, (10.0, 10.0), overlay)?;
            Ok(img)
        };
        let base = render(None)?;
        let hover = render(Some((1, false)))?;
        let x = crate::dialogs::pixels(10.0 + r0[0] + 4.0, 1.0);
        let y0 = crate::dialogs::pixels(10.0 + r0[1] + r0[3] - 1.0, 1.0);
        let y1 = crate::dialogs::pixels(10.0 + r1[1] + r1[3] - 1.0, 1.0);
        assert_eq!(hover.get_pixel(x, y0), base.get_pixel(x, y0));
        assert_ne!(hover.get_pixel(x, y1), base.get_pixel(x, y1));
        Ok(())
    }

    #[test]
    fn flat_document_run_is_copy_and_uses_single_contiguous_string_buffer() -> Result<()> {
        fn assert_copy<T: Copy>() {}
        assert_copy::<Run>();
        assert!(std::mem::size_of::<Run>() <= 64);

        let mut font = Font::animated(96, crate::text::Weight::Bold)?;
        let doc = Document::layout(
            "## Release\n\n1. First item with [link](https://example.org)\n2. Second item",
            &mut font,
            (260.0, 1.0),
            false,
        )?;
        assert!(!doc.strings.is_empty());
        assert!(doc.runs.len() >= 4);
        assert!(doc.runs.iter().all(|r| {
            let end = (r.text.offset as usize).saturating_add(r.text.len as usize);
            end <= doc.strings.len()
        }));
        Ok(())
    }
}
