//! Streaming Markdown boundary scanner, span closer, plain-text preview, and `postcard` IR builder.

use std::borrow::Cow;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use serde::{Deserialize, Serialize};

use crate::VnCoreError;

const U16_SPACE: u16 = b' ' as u16;
const U16_TAB: u16 = b'\t' as u16;
const U16_NL: u16 = b'\n' as u16;
const U16_CR: u16 = b'\r' as u16;
const U16_TICK: u16 = b'`' as u16;
const U16_TILDE: u16 = b'~' as u16;
const U16_STAR: u16 = b'*' as u16;
const U16_UNDER: u16 = b'_' as u16;
const U16_HASH: u16 = b'#' as u16;
const U16_GT: u16 = b'>' as u16;
const U16_BSLASH: u16 = b'\\' as u16;
const U16_RBRACK: u16 = b']' as u16;
const U16_LPAREN: u16 = b'(' as u16;
const U16_RPAREN: u16 = b')' as u16;

/// Byte or UTF-16 word slice emitted by word-span scanning.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MarkdownWordSlice {
    /// Start offset in code units (UTF-16) or bytes (UTF-8).
    pub start: i32,
    /// Length in code units (UTF-16) or bytes (UTF-8).
    pub len: i32,
}

/// Summary of unclosed Markdown spans at the end of a streaming prefix.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MarkdownBoundarySummary {
    /// Non-zero when a fenced code block is currently open.
    pub has_unclosed_fence: u8,
    /// Fence delimiter byte (backtick or tilde).
    pub fence_char: u8,
    /// Number of fence delimiter characters (`>= 3`).
    pub fence_count: u8,
    /// Non-zero when inline code backticks are currently open.
    pub has_unclosed_inline_code: u8,
    /// Number of opening inline-code backticks.
    pub inline_code_ticks: u8,
    /// Non-zero when bold (`**` or `__`) is open.
    pub has_unclosed_bold: u8,
    /// Bold delimiter byte (`*` or `_`).
    pub bold_char: u8,
    /// Non-zero when italic (`*` or `_`) is open.
    pub has_unclosed_italic: u8,
    /// Italic delimiter byte (`*` or `_`).
    pub italic_char: u8,
    /// Non-zero when bold was opened before italic.
    pub bold_outer: u8,
}

/// Options controlling Markdown IR emission and streaming span balancing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "4 independent option bitflags matching ABI MarkdownOptions bitmask"
)]
pub struct MarkdownOptions {
    /// Rejects non-`https://` link targets when `true`.
    pub https_only_links: bool,
    /// Emits `SoftBreak` as `" "` text instead of a `SoftBreak` opcode.
    pub soft_break_as_space: bool,
    /// Automatically balances unclosed streaming spans before parsing.
    pub stream_close_spans: bool,
    /// Wraps standalone image nodes in `StartLink`/`EndLink` pointing to the image URL.
    pub link_images: bool,
}

impl MarkdownOptions {
    /// Decodes ABI bitflags (`bit0 = https_only_links, bit1 = soft_break_as_space, bit2 = stream_close_spans, bit3 = link_images`).
    #[must_use]
    pub const fn from_flags(flags: u32) -> Self {
        Self {
            https_only_links: (flags & 1) != 0,
            soft_break_as_space: (flags & 2) != 0,
            stream_close_spans: (flags & 4) != 0,
            link_images: (flags & 8) != 0,
        }
    }
}

/// Flat streaming-friendly Markdown IR opcode serialized via `postcard`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MarkdownIrOp {
    /// Begin paragraph block.
    StartParagraph,
    /// End paragraph block.
    EndParagraph,
    /// Begin heading block (`1..=6`).
    StartHeading {
        /// Heading level `1..=6`.
        level: u8,
    },
    /// End heading block.
    EndHeading,
    /// Begin blockquote container.
    StartBlockQuote,
    /// End blockquote container.
    EndBlockQuote,
    /// Begin fenced/indented code block.
    StartCodeBlock {
        /// Optional language info string.
        info: String,
    },
    /// End code block.
    EndCodeBlock,
    /// Begin ordered or unordered list.
    StartList {
        /// True when list is numbered.
        ordered: bool,
        /// Starting item number for ordered lists.
        start: u64,
    },
    /// End list container.
    EndList,
    /// Begin list item.
    StartItem,
    /// End list item.
    EndItem,
    /// Begin table (`0=None, 1=Left, 2=Center, 3=Right`).
    StartTable {
        /// Per-column alignments.
        alignments: Vec<u8>,
    },
    /// End table.
    EndTable,
    /// Begin table header row.
    StartTableHead,
    /// End table header row.
    EndTableHead,
    /// Begin table body row.
    StartTableRow,
    /// End table body row.
    EndTableRow,
    /// Begin table cell.
    StartTableCell,
    /// End table cell.
    EndTableCell,
    /// Begin italic emphasis.
    StartEmphasis,
    /// End italic emphasis.
    EndEmphasis,
    /// Begin bold/strong emphasis.
    StartStrong,
    /// End bold/strong emphasis.
    EndStrong,
    /// Begin strikethrough span.
    StartStrikethrough,
    /// End strikethrough span.
    EndStrikethrough,
    /// Begin hyperlink span.
    StartLink {
        /// Link destination URL (empty if stripped by `https_only_links`).
        url: String,
        /// Optional link title.
        title: String,
    },
    /// End hyperlink span.
    EndLink,
    /// Coalesced UTF-8 literal text run.
    Text(String),
    /// Inline code span text.
    CodeInline(String),
    /// Soft line break.
    SoftBreak,
    /// Hard line break.
    HardBreak,
    /// Horizontal thematic rule.
    Rule,
    /// GFM task list checkbox state.
    TaskCheck(bool),
}

/// Output of one incremental Markdown streaming reveal step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownStreamStep {
    /// Number of bytes revealed from `tail_md`.
    pub revealed_bytes: u32,
    /// Number of bytes belonging to completed top-level blocks that can be committed.
    pub commit_bytes: u32,
    /// `postcard`-encoded `Vec<MarkdownIrOp>` for the revealed tail.
    pub postcard_ir: Vec<u8>,
}

#[inline]
pub(crate) const fn is_utf16_whitespace(ch: u16) -> bool {
    if ch <= 0x0020 {
        return ch == 0x0020 || (ch >= 0x0009 && ch <= 0x000D);
    }
    ch == 0x0085
        || ch == 0x00A0
        || ch == 0x1680
        || (ch >= 0x2000 && ch <= 0x200A)
        || ch == 0x2028
        || ch == 0x2029
        || ch == 0x202F
        || ch == 0x205F
        || ch == 0x3000
}

#[inline]
const fn is_word_char_u16(ch: u16) -> bool {
    if ch <= 0x007F {
        return (ch >= b'a' as u16 && ch <= b'z' as u16)
            || (ch >= b'A' as u16 && ch <= b'Z' as u16)
            || (ch >= b'0' as u16 && ch <= b'9' as u16);
    }
    if is_utf16_whitespace(ch) {
        return false;
    }
    !((ch >= 0x2000 && ch <= 0x206F)
        || (ch >= 0x3000 && ch <= 0x303F)
        || (ch >= 0xFF00 && ch <= 0xFF0F))
}

#[inline]
const fn to_lower_ascii_u16(ch: u16) -> u16 {
    if ch >= b'A' as u16 && ch <= b'Z' as u16 {
        ch + 32
    } else {
        ch
    }
}

#[inline]
const fn is_url_terminator_u16(ch: u16) -> bool {
    is_utf16_whitespace(ch)
        || ch == b'<' as u16
        || ch == b'>' as u16
        || ch == b'"' as u16
        || ch == b'\'' as u16
        || ch == U16_TICK
        || ch == U16_RPAREN
        || ch == U16_RBRACK
}

trait MdUnit: Copy + PartialEq {
    fn from_ascii(b: u8) -> Self;
    fn to_u16(self) -> u16;
    fn is_nl(self) -> bool;
    fn is_ws(self) -> bool;
    fn is_inline_trigger(self) -> bool;
    fn is_block_lead(self) -> bool;
    fn is_word_char(self) -> bool;
    fn is_url_terminator(self) -> bool;
    fn find_nl(slice: &[Self]) -> Option<usize>;
    fn find_tick_or_nl(slice: &[Self]) -> Option<usize>;
}

impl MdUnit for u8 {
    #[inline]
    fn from_ascii(b: u8) -> Self {
        b
    }

    #[inline]
    fn to_u16(self) -> u16 {
        u16::from(self)
    }

    #[inline]
    fn is_nl(self) -> bool {
        self == b'\n'
    }

    #[inline]
    fn is_ws(self) -> bool {
        (ASCII_FLAGS[self as usize] & FLAG_WS) != 0
    }

    #[inline]
    fn is_inline_trigger(self) -> bool {
        (ASCII_FLAGS[self as usize] & FLAG_TRIGGER) != 0
    }

    #[inline]
    fn is_block_lead(self) -> bool {
        (ASCII_FLAGS[self as usize] & FLAG_BLOCK_LEAD) != 0
    }

    #[inline]
    fn is_word_char(self) -> bool {
        (ASCII_FLAGS[self as usize] & FLAG_WORD) != 0
    }

    #[inline]
    fn is_url_terminator(self) -> bool {
        (ASCII_FLAGS[self as usize] & FLAG_URL_TERM) != 0
    }

    #[inline]
    fn find_nl(slice: &[Self]) -> Option<usize> {
        memchr::memchr(b'\n', slice)
    }

    #[inline]
    fn find_tick_or_nl(slice: &[Self]) -> Option<usize> {
        memchr::memchr2(b'`', b'\n', slice)
    }
}

impl MdUnit for u16 {
    #[inline]
    fn from_ascii(b: u8) -> Self {
        Self::from(b)
    }

    #[inline]
    fn to_u16(self) -> u16 {
        self
    }

    #[inline]
    fn is_nl(self) -> bool {
        self == U16_NL
    }

    #[inline]
    fn is_ws(self) -> bool {
        is_utf16_whitespace(self)
    }

    #[inline]
    fn is_inline_trigger(self) -> bool {
        self < 128 && (ASCII_FLAGS[self as usize] & FLAG_TRIGGER) != 0
    }

    #[inline]
    fn is_block_lead(self) -> bool {
        self < 128 && (ASCII_FLAGS[self as usize] & FLAG_BLOCK_LEAD) != 0
    }

    #[inline]
    fn is_word_char(self) -> bool {
        is_word_char_u16(self)
    }

    #[inline]
    fn is_url_terminator(self) -> bool {
        is_url_terminator_u16(self)
    }

    #[inline]
    fn find_nl(slice: &[Self]) -> Option<usize> {
        slice.iter().position(|&c| c == U16_NL)
    }

    #[inline]
    fn find_tick_or_nl(slice: &[Self]) -> Option<usize> {
        slice.iter().position(|&c| c == U16_TICK || c == U16_NL)
    }
}

fn starts_with_http_scheme<T: MdUnit>(text: &[T], pos: usize) -> Option<usize> {
    if pos + 7 <= text.len()
        && to_lower_ascii_u16(text[pos].to_u16()) == u16::from(b'h')
        && to_lower_ascii_u16(text[pos + 1].to_u16()) == u16::from(b't')
        && to_lower_ascii_u16(text[pos + 2].to_u16()) == u16::from(b't')
        && to_lower_ascii_u16(text[pos + 3].to_u16()) == u16::from(b'p')
    {
        if pos + 8 <= text.len()
            && to_lower_ascii_u16(text[pos + 4].to_u16()) == u16::from(b's')
            && text[pos + 5].to_u16() == u16::from(b':')
            && text[pos + 6].to_u16() == u16::from(b'/')
            && text[pos + 7].to_u16() == u16::from(b'/')
        {
            return Some(8);
        }
        if text[pos + 4].to_u16() == u16::from(b':')
            && text[pos + 5].to_u16() == u16::from(b'/')
            && text[pos + 6].to_u16() == u16::from(b'/')
        {
            return Some(7);
        }
    }
    None
}

fn skip_ws_slice<T: MdUnit>(text: &[T], mut offset: usize) -> usize {
    while offset < text.len() && text[offset].is_ws() {
        offset += 1;
    }
    offset
}

fn skip_ws_u16(text: &[u16], offset: usize) -> usize {
    skip_ws_slice(text, offset)
}

fn word_end_u16(text: &[u16], mut start: usize) -> usize {
    while start < text.len() && !is_utf16_whitespace(text[start]) {
        start += 1;
    }
    skip_ws_u16(text, start)
}

/// Scans UTF-8 byte word spans (`start`, `len` including trailing whitespace).
#[must_use]
pub fn markdown_scan_word_spans_utf8(
    text: &str,
    mut out_spans: Option<&mut [MarkdownWordSlice]>,
) -> usize {
    let mut count = 0usize;
    let mut i = skip_ws_utf8(text, 0);
    while i < text.len() {
        let start = i;
        while i < text.len() {
            let Some(ch) = text[i..].chars().next() else {
                break;
            };
            if ch.is_whitespace() {
                break;
            }
            i += ch.len_utf8();
        }
        i = skip_ws_utf8(text, i);
        if let Some(ref mut slice) = out_spans
            && count < slice.len()
        {
            slice[count] = MarkdownWordSlice {
                start: i32::try_from(start).unwrap_or(i32::MAX),
                len: i32::try_from(i - start).unwrap_or(i32::MAX),
            };
        }
        count += 1;
    }
    count
}

/// Scans UTF-16 word spans (`start`, `len` including trailing whitespace) matching `vn_markdown_scan_word_spans`.
#[must_use]
pub fn markdown_scan_word_spans_utf16(
    text: &[u16],
    mut out_spans: Option<&mut [MarkdownWordSlice]>,
) -> usize {
    let mut count = 0usize;
    let mut i = skip_ws_u16(text, 0);

    while i < text.len() {
        let start = i;
        i = word_end_u16(text, start);
        if let Some(ref mut slice) = out_spans
            && count < slice.len()
        {
            slice[count] = MarkdownWordSlice {
                start: i32::try_from(start).unwrap_or(i32::MAX),
                len: i32::try_from(i - start).unwrap_or(i32::MAX),
            };
        }
        count += 1;
    }
    count
}

/// Advances `words` words in UTF-16 `text` and returns the revealed code-unit length.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `words == 0`.
pub fn markdown_reveal_prefix_utf16(text: &[u16], words: usize) -> Result<usize, VnCoreError> {
    if words == 0 {
        return Err(VnCoreError::InvalidArg("words must be positive"));
    }
    let mut remaining = words;
    let mut offset = skip_ws_u16(text, 0);
    while offset < text.len() && remaining > 0 {
        offset = word_end_u16(text, offset);
        remaining -= 1;
    }
    Ok(offset)
}

/// Advances `words` whitespace-delimited words in UTF-8 `text` and returns the byte prefix length.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `words == 0`.
pub fn markdown_reveal_prefix_utf8(text: &str, words: usize) -> Result<usize, VnCoreError> {
    if words == 0 {
        return Err(VnCoreError::InvalidArg("words must be positive"));
    }
    let mut remaining = words;
    let mut offset = skip_ws_utf8(text, 0);
    while offset < text.len() && remaining > 0 {
        while offset < text.len() {
            let Some(ch) = text[offset..].chars().next() else {
                break;
            };
            if ch.is_whitespace() {
                break;
            }
            offset += ch.len_utf8();
        }
        offset = skip_ws_utf8(text, offset);
        remaining -= 1;
    }
    Ok(offset)
}

fn skip_ws_utf8(text: &str, mut offset: usize) -> usize {
    while offset < text.len() {
        let Some(ch) = text[offset..].chars().next() else {
            break;
        };
        if !ch.is_whitespace() {
            break;
        }
        offset += ch.len_utf8();
    }
    offset
}

#[derive(Default)]
struct BoundaryTracker {
    in_fence: bool,
    fence_char: u16,
    fence_len: usize,
    open_code_ticks: usize,
    open_bold_char: u16,
    open_italic_char: u16,
    bold_outer: u8,
}

impl BoundaryTracker {
    fn reset_inline(&mut self) {
        self.open_bold_char = 0;
        self.open_italic_char = 0;
        self.bold_outer = 0;
    }

    fn into_summary(self) -> MarkdownBoundarySummary {
        if self.in_fence {
            return MarkdownBoundarySummary {
                has_unclosed_fence: 1,
                fence_char: u8::try_from(self.fence_char).unwrap_or(b'`'),
                fence_count: u8::try_from(self.fence_len.min(255)).unwrap_or(255),
                ..MarkdownBoundarySummary::default()
            };
        }
        if self.open_code_ticks > 0 {
            return MarkdownBoundarySummary {
                has_unclosed_inline_code: 1,
                inline_code_ticks: u8::try_from(self.open_code_ticks.min(255)).unwrap_or(255),
                ..MarkdownBoundarySummary::default()
            };
        }
        self.into_emphasis_summary()
    }

    fn into_emphasis_summary(self) -> MarkdownBoundarySummary {
        let has_bold = u8::from(self.open_bold_char != 0);
        let has_italic = u8::from(self.open_italic_char != 0);
        let opt_ch = |has: u8, ch: u16| {
            if has != 0 {
                u8::try_from(ch).unwrap_or(b'*')
            } else {
                0
            }
        };
        MarkdownBoundarySummary {
            has_unclosed_bold: has_bold,
            bold_char: opt_ch(has_bold, self.open_bold_char),
            has_unclosed_italic: has_italic,
            italic_char: opt_ch(has_italic, self.open_italic_char),
            bold_outer: if has_bold != 0 && has_italic != 0 {
                self.bold_outer
            } else {
                0
            },
            ..MarkdownBoundarySummary::default()
        }
    }
}

/// Scans UTF-8 Markdown lines for unclosed fences, inline code, and bold/italic emphasis spans.
#[must_use]
pub fn markdown_scan_span_boundaries_utf8(text: &str) -> MarkdownBoundarySummary {
    scan_span_boundaries_slice(text.as_bytes())
}

/// Scans UTF-16 Markdown lines for unclosed fences, inline code, and bold/italic emphasis spans.
#[must_use]
pub fn markdown_scan_span_boundaries_utf16(text: &[u16]) -> MarkdownBoundarySummary {
    scan_span_boundaries_slice(text)
}

fn scan_span_boundaries_slice<T: MdUnit>(text: &[T]) -> MarkdownBoundarySummary {
    let mut tracker = BoundaryTracker::default();
    let mut pos = 0usize;

    while pos < text.len() {
        pos = scan_line_at(text, pos, &mut tracker);
    }

    tracker.into_summary()
}

#[inline]
fn find_line_bounds<T: MdUnit>(text: &[T], start: usize) -> (usize, usize) {
    let end = T::find_nl(&text[start..]).map_or(text.len(), |rel| start + rel);
    let next_pos = if end < text.len() { end + 1 } else { end };
    let content_end = if end > start && text[end - 1].to_u16() == U16_CR {
        end - 1
    } else {
        end
    };
    (content_end, next_pos)
}

#[inline]
fn scan_line_at<T: MdUnit>(text: &[T], line_start: usize, tracker: &mut BoundaryTracker) -> usize {
    let mut p = line_start;
    while p < text.len() && text[p].to_u16() == U16_SPACE {
        p += 1;
    }
    let indent_spaces = p - line_start;
    if tracker.in_fence {
        let (content_end, next_pos) = find_line_bounds(text, p);
        try_close_fence(
            &text[line_start..content_end],
            indent_spaces,
            indent_spaces,
            tracker,
        );
        return next_pos;
    }
    let mut ws_end = p;
    while ws_end < text.len() && !text[ws_end].is_nl() && text[ws_end].is_ws() {
        ws_end += 1;
    }
    if ws_end == text.len() || text[ws_end].is_nl() {
        tracker.open_code_ticks = 0;
        tracker.reset_inline();
        return if ws_end < text.len() {
            ws_end + 1
        } else {
            ws_end
        };
    }
    if tracker.open_code_ticks == 0 {
        return scan_open_line_at(text, line_start, (indent_spaces, p, ws_end), tracker);
    }
    scan_inlines_until_nl(text, line_start, tracker)
}

#[inline]
fn scan_open_line_at<T: MdUnit>(
    text: &[T],
    line_start: usize,
    offsets: (usize, usize, usize),
    tracker: &mut BoundaryTracker,
) -> usize {
    let (indent_spaces, p, ws_end) = offsets;
    let lead = text[ws_end].to_u16();
    if p == ws_end && indent_spaces <= 3 && (lead == U16_TICK || lead == U16_TILDE) {
        let (content_end, next_pos) = find_line_bounds(text, ws_end);
        if try_open_fence(
            &text[line_start..content_end],
            indent_spaces,
            indent_spaces,
            tracker,
        ) {
            return next_pos;
        }
    }
    if lead == U16_GT || text[ws_end].is_block_lead() {
        let (content_end, next_pos) = find_line_bounds(text, ws_end);
        let scan_start =
            skip_block_prefix(&text[line_start..content_end], ws_end - line_start, tracker);
        if scan_start != usize::MAX {
            scan_inlines_slice(&text[line_start..content_end], scan_start, tracker);
        }
        return next_pos;
    }
    scan_inlines_until_nl(text, ws_end, tracker)
}

fn try_close_fence<T: MdUnit>(line: &[T], indent: usize, p: usize, tracker: &mut BoundaryTracker) {
    if indent <= 3 && p < line.len() && line[p].to_u16() == tracker.fence_char {
        let mut close_len = 0usize;
        while p + close_len < line.len() && line[p + close_len].to_u16() == tracker.fence_char {
            close_len += 1;
        }
        let tail = skip_spaces_tabs(line, p + close_len);
        if close_len >= tracker.fence_len && tail == line.len() {
            tracker.in_fence = false;
            tracker.fence_char = 0;
            tracker.fence_len = 0;
        }
    }
}

fn try_open_fence<T: MdUnit>(
    line: &[T],
    indent: usize,
    p: usize,
    tracker: &mut BoundaryTracker,
) -> bool {
    if indent > 3 || p + 3 > line.len() {
        return false;
    }
    let f_ch = line[p].to_u16();
    if f_ch != U16_TICK && f_ch != U16_TILDE {
        return false;
    }
    let mut f_len = 0usize;
    while p + f_len < line.len() && line[p + f_len].to_u16() == f_ch {
        f_len += 1;
    }
    if f_len < 3 || (f_ch == U16_TICK && line[p + f_len..].iter().any(|c| c.to_u16() == U16_TICK)) {
        return false;
    }
    tracker.in_fence = true;
    tracker.fence_char = f_ch;
    tracker.fence_len = f_len.min(255);
    tracker.reset_inline();
    true
}

fn skip_block_prefix<T: MdUnit>(line: &[T], ws_end: usize, tracker: &mut BoundaryTracker) -> usize {
    let mut cur = ws_end;
    while cur < line.len() && line[cur].to_u16() == U16_GT {
        cur = skip_spaces_tabs(line, cur + 1);
    }
    if cur >= line.len() || !line[cur].is_block_lead() {
        return cur;
    }
    let lead = line[cur].to_u16();
    if is_thematic_rule(&line[cur..], lead) {
        tracker.reset_inline();
        return usize::MAX;
    }
    if lead == U16_HASH {
        return skip_heading_prefix(line, cur, tracker);
    }
    if (lead == U16_STAR || lead == u16::from(b'-') || lead == u16::from(b'+'))
        && cur + 1 < line.len()
        && (line[cur + 1].to_u16() == U16_SPACE || line[cur + 1].to_u16() == U16_TAB)
    {
        tracker.reset_inline();
        return skip_spaces_tabs(line, cur + 2);
    }
    if let Some(next_cur) = try_skip_ordered_list_prefix(line, cur) {
        tracker.reset_inline();
        return next_cur;
    }
    cur
}

fn try_skip_ordered_list_prefix<T: MdUnit>(line: &[T], cur: usize) -> Option<usize> {
    let lead = line[cur].to_u16();
    if lead < u16::from(b'0') || lead > u16::from(b'9') {
        return None;
    }
    let mut d = cur;
    while d < line.len()
        && line[d].to_u16() >= u16::from(b'0')
        && line[d].to_u16() <= u16::from(b'9')
    {
        d += 1;
    }
    if d + 1 < line.len()
        && (line[d].to_u16() == u16::from(b'.') || line[d].to_u16() == U16_RPAREN)
        && (line[d + 1].to_u16() == U16_SPACE || line[d + 1].to_u16() == U16_TAB)
    {
        Some(skip_spaces_tabs(line, d + 2))
    } else {
        None
    }
}

fn is_thematic_rule<T: MdUnit>(rest: &[T], lead: u16) -> bool {
    if (lead != u16::from(b'-') && lead != U16_STAR && lead != U16_UNDER) || rest.len() < 3 {
        return false;
    }
    let mut count = 0usize;
    for &raw in rest {
        let ch = raw.to_u16();
        if ch == lead {
            count += 1;
        } else if ch != U16_SPACE && ch != U16_TAB {
            return false;
        }
    }
    count >= 3
}

fn skip_heading_prefix<T: MdUnit>(
    line: &[T],
    mut cur: usize,
    tracker: &mut BoundaryTracker,
) -> usize {
    let mut hashes = 0usize;
    while cur + hashes < line.len() && hashes < 6 && line[cur + hashes].to_u16() == U16_HASH {
        hashes += 1;
    }
    if cur + hashes == line.len()
        || line[cur + hashes].to_u16() == U16_SPACE
        || line[cur + hashes].to_u16() == U16_TAB
    {
        tracker.reset_inline();
        cur = skip_spaces_tabs(line, cur + hashes);
    }
    cur
}

fn skip_spaces_tabs<T: MdUnit>(line: &[T], mut cur: usize) -> usize {
    while cur < line.len() && (line[cur].to_u16() == U16_SPACE || line[cur].to_u16() == U16_TAB) {
        cur += 1;
    }
    cur
}

const FLAG_TRIGGER: u8 = 1;
const FLAG_BLOCK_LEAD: u8 = 2;
const FLAG_WS: u8 = 4;
const FLAG_URL_TERM: u8 = 8;
const FLAG_WORD: u8 = 16;

const ASCII_FLAGS: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut b = 0u8;
    while b < 128 {
        let mut f = 0u8;
        if matches!(b, b'\n' | b'\\' | b'`' | b']' | b'h' | b'H' | b'*' | b'_') {
            f |= FLAG_TRIGGER;
        }
        if matches!(b, b'-' | b'*' | b'_' | b'#' | b'+' | b'0'..=b'9') {
            f |= FLAG_BLOCK_LEAD;
        }
        if b == b' ' || (b >= b'\t' && b <= b'\r') {
            f |= FLAG_WS | FLAG_URL_TERM;
        }
        if matches!(b, b'<' | b'>' | b'"' | b'\'' | b'`' | b')' | b']') {
            f |= FLAG_URL_TERM;
        }
        if matches!(b, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9') {
            f |= FLAG_WORD;
        }
        t[b as usize] = f;
        b += 1;
    }
    t
};

fn scan_inlines_until_nl<T: MdUnit>(
    text: &[T],
    scan_start: usize,
    tracker: &mut BoundaryTracker,
) -> usize {
    let mut i = scan_start;
    while i < text.len() {
        if tracker.open_code_ticks > 0 {
            let Some(rel) = T::find_tick_or_nl(&text[i..]) else {
                return text.len();
            };
            i += rel;
            if text[i].is_nl() {
                return i + 1;
            }
            let run = count_run(text, i, U16_TICK);
            if run == tracker.open_code_ticks {
                tracker.open_code_ticks = 0;
            }
            i += run;
            continue;
        }
        while i < text.len() && !text[i].is_inline_trigger() {
            i += 1;
        }
        if i >= text.len() {
            return i;
        }
        if text[i].is_nl() {
            return i + 1;
        }
        i = advance_plain_inline(text, scan_start, i, tracker);
    }
    i
}

#[inline]
fn scan_inlines_slice<T: MdUnit>(line: &[T], scan_start: usize, tracker: &mut BoundaryTracker) {
    let _ = scan_inlines_until_nl(line, scan_start, tracker);
}

#[inline]
fn advance_plain_inline<T: MdUnit>(
    line: &[T],
    scan_start: usize,
    i: usize,
    tracker: &mut BoundaryTracker,
) -> usize {
    let ch = line[i].to_u16();
    if ch == U16_BSLASH {
        return if i + 1 < line.len() && !line[i + 1].is_nl() {
            i + 2
        } else {
            i + 1
        };
    }
    if ch == U16_TICK {
        let run = count_run(line, i, ch);
        tracker.open_code_ticks = run.min(255);
        return i + run;
    }
    if ch == U16_RBRACK && i + 1 < line.len() && line[i + 1].to_u16() == U16_LPAREN {
        return skip_link_destination(line, i + 2);
    }
    if (ch == u16::from(b'h') || ch == u16::from(b'H'))
        && i + 7 <= line.len()
        && (line[i + 1].to_u16() | 0x20) == u16::from(b't')
        && (i == scan_start || !line[i - 1].is_word_char())
        && let Some(scheme_len) = starts_with_http_scheme(line, i)
    {
        return skip_http_url(line, i + scheme_len);
    }
    if ch == U16_STAR || ch == U16_UNDER {
        let run = count_run(line, i, ch);
        apply_emphasis_run(line, scan_start, (i, run, ch), tracker);
        return i + run;
    }
    i + 1
}

#[inline]
fn count_run<T: MdUnit>(line: &[T], start: usize, ch: u16) -> usize {
    let mut run = 1usize;
    while start + run < line.len() && line[start + run].to_u16() == ch {
        run += 1;
    }
    run
}

fn skip_link_destination<T: MdUnit>(line: &[T], mut dest: usize) -> usize {
    while dest < line.len() && !line[dest].is_ws() && line[dest].to_u16() != U16_RPAREN {
        dest += 1;
    }
    if dest < line.len() && line[dest].to_u16() == U16_RPAREN {
        dest += 1;
    }
    dest
}

fn skip_http_url<T: MdUnit>(line: &[T], mut end: usize) -> usize {
    while end < line.len() && !line[end].is_url_terminator() {
        end += 1;
    }
    end
}

fn apply_emphasis_run<T: MdUnit>(
    line: &[T],
    scan_start: usize,
    run_info: (usize, usize, u16),
    tracker: &mut BoundaryTracker,
) {
    let (pos, run, ch) = run_info;
    let prev_ch = if pos > scan_start {
        line[pos - 1]
    } else {
        T::from_ascii(b' ')
    };
    let next_ch = if pos + run < line.len() {
        line[pos + run]
    } else {
        T::from_ascii(b' ')
    };
    let can_open = !next_ch.is_ws() && (ch == U16_STAR || !prev_ch.is_word_char());
    let can_close = !prev_ch.is_ws() && (ch == U16_STAR || !next_ch.is_word_char());

    let mut rem = if can_close {
        close_emphasis_run(run, ch, tracker)
    } else {
        run
    };
    if can_open && rem > 0 && rem <= 3 {
        if rem >= 2 && tracker.open_bold_char == 0 {
            tracker.open_bold_char = ch;
            if tracker.open_italic_char == 0 {
                tracker.bold_outer = 1;
            }
            rem -= 2;
        }
        if rem >= 1 && tracker.open_italic_char == 0 {
            tracker.open_italic_char = ch;
            if tracker.open_bold_char == 0 {
                tracker.bold_outer = 0;
            }
        }
    }
}

fn close_emphasis_run(mut rem: usize, ch: u16, tracker: &mut BoundaryTracker) -> usize {
    if rem >= 2 && tracker.open_bold_char == ch {
        tracker.open_bold_char = 0;
        rem -= 2;
        if tracker.open_italic_char != 0 {
            tracker.bold_outer = 0;
        }
    }
    if rem >= 1 && tracker.open_italic_char == ch {
        tracker.open_italic_char = 0;
        rem -= 1;
    }
    rem
}

/// Computes the closer insert offset and closer UTF-16 sequence matching `vn_ai_markdown_close_stream_spans`.
///
/// # Errors
/// Returns `VnCoreError::BufferTooSmall` if `out_closer.len() < required`.
pub fn markdown_close_stream_spans_utf16(
    md: &[u16],
    summary: &MarkdownBoundarySummary,
    out_closer: &mut [u16],
) -> Result<(usize, usize), VnCoreError> {
    close_stream_spans_slice(md, summary, out_closer)
}

fn close_stream_spans_slice<T: MdUnit>(
    md: &[T],
    summary: &MarkdownBoundarySummary,
    out_closer: &mut [T],
) -> Result<(usize, usize), VnCoreError> {
    if md.is_empty() {
        return Ok((0, 0));
    }
    let mut tmp = [0u8; 264];
    if summary.has_unclosed_fence != 0 {
        let len = write_fence_closer(summary, &mut tmp);
        return copy_closer(&tmp[..len], md.len(), out_closer);
    }
    if summary.has_unclosed_inline_code != 0 {
        let len = write_inline_code_closer(md, summary, &mut tmp);
        return copy_closer(&tmp[..len], md.len(), out_closer);
    }
    if summary.has_unclosed_bold == 0 && summary.has_unclosed_italic == 0 {
        return Ok((md.len(), 0));
    }
    let mut trim_end = md.len();
    while trim_end > 0 && md[trim_end - 1].is_ws() {
        trim_end -= 1;
    }
    if trim_end == 0 {
        return Ok((md.len(), 0));
    }
    let len = write_emphasis_closer(summary, &mut tmp);
    copy_closer(&tmp[..len], trim_end, out_closer)
}

fn write_fence_closer(summary: &MarkdownBoundarySummary, tmp: &mut [u8; 264]) -> usize {
    let fence_ch = if summary.fence_char != 0 {
        summary.fence_char
    } else {
        b'`'
    };
    let count = usize::from(summary.fence_count).max(3);
    tmp[0] = b'\n';
    tmp[1..=count].fill(fence_ch);
    1 + count
}

fn write_inline_code_closer<T: MdUnit>(
    md: &[T],
    summary: &MarkdownBoundarySummary,
    tmp: &mut [u8; 264],
) -> usize {
    let ticks = usize::from(summary.inline_code_ticks).max(1);
    let mut len = 0usize;
    if md[md.len() - 1].to_u16() == U16_TICK {
        tmp[len] = b' ';
        len += 1;
    }
    tmp[len..len + ticks].fill(b'`');
    len + ticks
}

fn write_emphasis_closer(summary: &MarkdownBoundarySummary, tmp: &mut [u8; 264]) -> usize {
    let bold_ch = if summary.bold_char != 0 {
        summary.bold_char
    } else {
        b'*'
    };
    let italic_ch = if summary.italic_char != 0 {
        summary.italic_char
    } else {
        b'*'
    };
    let mut len = 0usize;
    let push_italic = |buf: &mut [u8; 264], l: &mut usize| {
        if summary.has_unclosed_italic != 0 {
            buf[*l] = italic_ch;
            *l += 1;
        }
    };
    let push_bold = |buf: &mut [u8; 264], l: &mut usize| {
        if summary.has_unclosed_bold != 0 {
            buf[*l] = bold_ch;
            buf[*l + 1] = bold_ch;
            *l += 2;
        }
    };
    if summary.bold_outer != 0 {
        push_italic(tmp, &mut len);
        push_bold(tmp, &mut len);
    } else {
        push_bold(tmp, &mut len);
        push_italic(tmp, &mut len);
    }
    len
}

fn copy_closer<T: MdUnit>(
    src: &[u8],
    insert_pos: usize,
    out_closer: &mut [T],
) -> Result<(usize, usize), VnCoreError> {
    if out_closer.len() < src.len() {
        return Err(VnCoreError::BufferTooSmall {
            required: u32::try_from(src.len()).unwrap_or(u32::MAX),
        });
    }
    for (dst, &b) in out_closer[..src.len()].iter_mut().zip(src) {
        *dst = T::from_ascii(b);
    }
    Ok((insert_pos, src.len()))
}

/// Balances unclosed fences, inline code, and emphasis delimiters in a streaming UTF-8 Markdown prefix.
#[must_use]
pub fn markdown_close_stream_spans_utf8(markdown: &str) -> String {
    markdown_close_stream_spans_cow(markdown).into_owned()
}

fn markdown_close_stream_spans_cow(markdown: &str) -> Cow<'_, str> {
    if markdown.is_empty() {
        return Cow::Borrowed("");
    }
    if markdown.is_ascii() {
        let bytes = markdown.as_bytes();
        let summary = scan_span_boundaries_slice(bytes);
        let mut closer = [0u8; 264];
        let Ok((insert_pos, len)) = close_stream_spans_slice(bytes, &summary, &mut closer) else {
            return Cow::Borrowed(markdown);
        };
        return if len == 0 {
            Cow::Borrowed(markdown)
        } else {
            let closer_str = std::str::from_utf8(&closer[..len]).unwrap_or("");
            insert_closer_str(markdown, insert_pos, closer_str)
        };
    }
    let utf16: Vec<u16> = markdown.encode_utf16().collect();
    let summary = scan_span_boundaries_slice(&utf16);
    let mut closer = [0u16; 264];
    let Ok((insert_pos_u16, len)) = close_stream_spans_slice(&utf16, &summary, &mut closer) else {
        return Cow::Borrowed(markdown);
    };
    if len == 0 {
        return Cow::Borrowed(markdown);
    }
    let closer_str = String::from_utf16_lossy(&closer[..len]);
    insert_closer_str(
        markdown,
        utf16_offset_to_utf8_byte(markdown, insert_pos_u16),
        &closer_str,
    )
}

fn insert_closer_str<'a>(markdown: &'a str, byte_pos: usize, closer: &str) -> Cow<'a, str> {
    let mut out = String::with_capacity(markdown.len() + closer.len());
    out.push_str(&markdown[..byte_pos]);
    out.push_str(closer);
    out.push_str(&markdown[byte_pos..]);
    Cow::Owned(out)
}

fn utf16_offset_to_utf8_byte(s: &str, target_u16: usize) -> usize {
    let mut u16_count = 0usize;
    for (byte_idx, ch) in s.char_indices() {
        if u16_count >= target_u16 {
            return byte_idx;
        }
        u16_count += ch.len_utf16();
    }
    s.len()
}

struct IrStreamEncoder {
    out: Vec<u8>,
    op_count: usize,
    text_hdr_pos: Option<usize>,
    link_depth: u32,
    image_link_stack: Vec<bool>,
}

impl IrStreamEncoder {
    fn with_capacity(bytes_cap: usize) -> Self {
        let mut out = Vec::with_capacity(bytes_cap + 64);
        out.resize(5, 0);
        Self {
            out,
            op_count: 0,
            text_hdr_pos: None,
            link_depth: 0,
            image_link_stack: Vec::new(),
        }
    }

    #[inline]
    fn push_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if self.text_hdr_pos.is_none() {
            self.out.push(28);
            self.text_hdr_pos = Some(self.out.len());
            self.out.push(0);
        }
        self.out.extend_from_slice(text.as_bytes());
    }

    #[inline]
    fn push_borrowed_text(&mut self, text: &str) {
        self.push_text(text);
    }

    #[inline]
    fn flush_text(&mut self) {
        let Some(len_pos) = self.text_hdr_pos.take() else {
            return;
        };
        let text_len = self.out.len() - (len_pos + 1);
        if text_len < 0x80 {
            self.out[len_pos] = u8::try_from(text_len).unwrap_or(0);
        } else {
            let mut hdr = [0u8; 10];
            let hlen = encode_varint_u64(u64::try_from(text_len).unwrap_or(u64::MAX), &mut hdr);
            let extra = hlen - 1;
            let old_len = self.out.len();
            self.out.resize(old_len + extra, 0);
            self.out.copy_within(len_pos + 1..old_len, len_pos + hlen);
            self.out[len_pos..len_pos + hlen].copy_from_slice(&hdr[..hlen]);
        }
        self.op_count += 1;
    }

    #[inline]
    fn emit_unit(&mut self, tag: u8) {
        self.flush_text();
        self.out.push(tag);
        self.op_count += 1;
    }

    #[inline]
    fn emit_str_op(&mut self, tag: u8, s: &str) {
        self.flush_text();
        self.out.push(tag);
        push_postcard_str(&mut self.out, s);
        self.op_count += 1;
    }

    fn finish(mut self) -> Vec<u8> {
        self.flush_text();
        let mut hdr = [0u8; 10];
        let hlen = encode_varint_u64(u64::try_from(self.op_count).unwrap_or(u64::MAX), &mut hdr);
        if hlen <= 5 {
            let shift = 5 - hlen;
            self.out.copy_within(5.., hlen);
            self.out[..hlen].copy_from_slice(&hdr[..hlen]);
            self.out.truncate(self.out.len() - shift);
            self.out
        } else {
            let mut full = Vec::with_capacity(hlen + self.out.len() - 5);
            full.extend_from_slice(&hdr[..hlen]);
            full.extend_from_slice(&self.out[5..]);
            full
        }
    }
}

#[inline]
fn push_varint_u64(out: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        out.push(u8::try_from((n & 0x7F) | 0x80).unwrap_or(0));
        n >>= 7;
    }
    out.push(u8::try_from(n).unwrap_or(0));
}

#[inline]
fn push_postcard_str(out: &mut Vec<u8>, s: &str) {
    push_varint_u64(out, u64::try_from(s.len()).unwrap_or(u64::MAX));
    out.extend_from_slice(s.as_bytes());
}

fn encode_varint_u64(mut n: u64, dst: &mut [u8; 10]) -> usize {
    let mut len = 0usize;
    while n >= 0x80 {
        dst[len] = u8::try_from((n & 0x7F) | 0x80).unwrap_or(0);
        n >>= 7;
        len += 1;
    }
    dst[len] = u8::try_from(n).unwrap_or(0);
    len + 1
}

fn scan_pulldown_options(bytes: &[u8]) -> Options {
    let mut opts = Options::empty();
    if memchr::memchr(b'|', bytes).is_some() {
        opts |= Options::ENABLE_TABLES;
    }
    if memchr::memchr(b'~', bytes).is_some() {
        opts |= Options::ENABLE_STRIKETHROUGH;
    }
    if memchr::memchr(b'[', bytes).is_some() {
        opts |= Options::ENABLE_TASKLISTS;
    }
    opts
}

/// Parses `markdown` with `pulldown-cmark` and serializes flat IR opcodes via `postcard`.
///
/// # Errors
/// Returns `VnCoreError::Failure` if `postcard` serialization fails.
pub fn markdown_build_ir(markdown: &str, opts: MarkdownOptions) -> Result<Vec<u8>, VnCoreError> {
    let balanced = if opts.stream_close_spans {
        markdown_close_stream_spans_cow(markdown)
    } else {
        Cow::Borrowed(markdown)
    };
    let parser = Parser::new_ext(&balanced, scan_pulldown_options(balanced.as_bytes()));
    let mut enc = IrStreamEncoder::with_capacity(balanced.len());
    for event in parser {
        emit_event_op(event, opts, &mut enc);
    }
    Ok(enc.finish())
}

#[inline]
fn emit_event_op(event: Event<'_>, opts: MarkdownOptions, enc: &mut IrStreamEncoder) {
    match event {
        Event::Start(tag) => emit_start_tag(tag, opts, enc),
        Event::End(tag) => emit_end_tag(tag, enc),
        Event::Text(pulldown_cmark::CowStr::Borrowed(s))
        | Event::Html(pulldown_cmark::CowStr::Borrowed(s))
        | Event::InlineHtml(pulldown_cmark::CowStr::Borrowed(s))
        | Event::FootnoteReference(pulldown_cmark::CowStr::Borrowed(s)) => {
            enc.push_borrowed_text(s);
        }
        Event::Text(s) | Event::Html(s) | Event::InlineHtml(s) | Event::FootnoteReference(s) => {
            enc.push_text(&s);
        }
        Event::Code(code) | Event::InlineMath(code) | Event::DisplayMath(code) => {
            enc.emit_str_op(29, &code);
        }
        Event::SoftBreak => {
            if opts.soft_break_as_space {
                enc.push_borrowed_text(" ");
            } else {
                enc.emit_unit(30);
            }
        }
        Event::HardBreak => enc.emit_unit(31),
        Event::Rule => enc.emit_unit(32),
        Event::TaskListMarker(checked) => {
            enc.flush_text();
            enc.out.push(33);
            enc.out.push(u8::from(checked));
            enc.op_count += 1;
        }
    }
}

fn emit_start_tag(tag: Tag<'_>, opts: MarkdownOptions, enc: &mut IrStreamEncoder) {
    if let Some(code) = start_tag_unit_code(&tag) {
        enc.emit_unit(code);
        return;
    }
    match tag {
        Tag::Heading { level, .. } => {
            enc.flush_text();
            enc.out.push(2);
            enc.out.push(heading_level_num(level));
            enc.op_count += 1;
        }
        Tag::CodeBlock(kind) => emit_code_block_tag(&kind, enc),
        Tag::List(start) => emit_list_tag(start, enc),
        Tag::Table(aligns) => emit_table_tag(&aligns, enc),
        Tag::Link {
            dest_url, title, ..
        } => {
            enc.link_depth = enc.link_depth.saturating_add(1);
            emit_link_tag(&dest_url, &title, opts, enc);
        }
        Tag::Image {
            dest_url, title, ..
        } => emit_image_tag(&dest_url, &title, opts, enc),
        // Non-unit/non-emitted tags (Paragraph/Html/Footnote/Metadata/DefinitionList/Super/Sub)
        // are already handled by `start_tag_unit_code` or intentionally skipped.
        _ => {}
    }
}

fn emit_code_block_tag(kind: &CodeBlockKind<'_>, enc: &mut IrStreamEncoder) {
    let info = match kind {
        CodeBlockKind::Indented => "",
        CodeBlockKind::Fenced(s) => s,
    };
    enc.emit_str_op(6, info);
}

fn emit_list_tag(start: Option<u64>, enc: &mut IrStreamEncoder) {
    enc.flush_text();
    enc.out.push(8);
    enc.out.push(u8::from(start.is_some()));
    push_varint_u64(&mut enc.out, start.unwrap_or(0));
    enc.op_count += 1;
}

fn emit_image_tag(dest_url: &str, title: &str, opts: MarkdownOptions, enc: &mut IrStreamEncoder) {
    let wrap = opts.link_images && enc.link_depth == 0;
    enc.image_link_stack.push(wrap);
    if wrap {
        emit_link_tag(dest_url, title, opts, enc);
    }
}

fn emit_end_tag(tag: TagEnd, enc: &mut IrStreamEncoder) {
    match tag {
        TagEnd::Link => {
            enc.link_depth = enc.link_depth.saturating_sub(1);
            enc.emit_unit(27);
        }
        TagEnd::Image => {
            if enc.image_link_stack.pop() == Some(true) {
                enc.emit_unit(27);
            }
        }
        _ => {
            if let Some(code) = end_tag_code(tag) {
                enc.emit_unit(code);
            }
        }
    }
}

const fn start_tag_unit_code(tag: &Tag<'_>) -> Option<u8> {
    match tag {
        Tag::Paragraph => Some(0),
        Tag::BlockQuote(_) => Some(4),
        Tag::Item => Some(10),
        Tag::TableHead => Some(14),
        Tag::TableRow => Some(16),
        Tag::TableCell => Some(18),
        Tag::Emphasis => Some(20),
        Tag::Strong => Some(22),
        Tag::Strikethrough => Some(24),
        _ => None,
    }
}

fn emit_table_tag(aligns: &[Alignment], enc: &mut IrStreamEncoder) {
    enc.flush_text();
    enc.out.push(12);
    push_varint_u64(
        &mut enc.out,
        u64::try_from(aligns.len()).unwrap_or(u64::MAX),
    );
    for &a in aligns {
        enc.out.push(alignment_code(a));
    }
    enc.op_count += 1;
}

fn emit_link_tag(dest_url: &str, title: &str, opts: MarkdownOptions, enc: &mut IrStreamEncoder) {
    let url = if opts.https_only_links && !is_https_url(dest_url) {
        ""
    } else {
        dest_url
    };
    enc.flush_text();
    enc.out.push(26);
    push_postcard_str(&mut enc.out, url);
    push_postcard_str(&mut enc.out, title);
    enc.op_count += 1;
}

const fn end_tag_code(tag: TagEnd) -> Option<u8> {
    match tag {
        TagEnd::Paragraph => Some(1),
        TagEnd::Heading(_) => Some(3),
        TagEnd::BlockQuote(_) => Some(5),
        TagEnd::CodeBlock => Some(7),
        TagEnd::List(_) => Some(9),
        TagEnd::Item => Some(11),
        TagEnd::Table => Some(13),
        TagEnd::TableHead => Some(15),
        TagEnd::TableRow => Some(17),
        TagEnd::TableCell => Some(19),
        TagEnd::Emphasis => Some(21),
        TagEnd::Strong => Some(23),
        TagEnd::Strikethrough => Some(25),
        TagEnd::Link => Some(27),
        TagEnd::Image
        | TagEnd::HtmlBlock
        | TagEnd::FootnoteDefinition
        | TagEnd::MetadataBlock(_)
        | TagEnd::DefinitionList
        | TagEnd::DefinitionListTitle
        | TagEnd::DefinitionListDefinition
        | TagEnd::Superscript
        | TagEnd::Subscript => None,
    }
}

const fn heading_level_num(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

const fn alignment_code(align: Alignment) -> u8 {
    match align {
        Alignment::None => 0,
        Alignment::Left => 1,
        Alignment::Center => 2,
        Alignment::Right => 3,
    }
}

fn is_https_url(url: &str) -> bool {
    url.get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
}

/// Performs one streaming Markdown reveal step: word reveal + span close + stable block boundary + `postcard` IR.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `reveal_words == 0`, or `VnCoreError::Failure` if IR serialization fails.
pub fn markdown_stream_step_utf8(
    tail_md: &str,
    reveal_words: usize,
    opts: MarkdownOptions,
) -> Result<MarkdownStreamStep, VnCoreError> {
    let revealed = markdown_reveal_prefix_utf8(tail_md, reveal_words)?;
    let revealed_slice = &tail_md[..revealed];
    let balanced = if opts.stream_close_spans {
        markdown_close_stream_spans_cow(revealed_slice)
    } else {
        Cow::Borrowed(revealed_slice)
    };

    let parser =
        Parser::new_ext(&balanced, scan_pulldown_options(balanced.as_bytes())).into_offset_iter();
    let mut enc = IrStreamEncoder::with_capacity(balanced.len());
    let mut boundary = (0usize, 0usize, 0usize, 0usize);
    for (event, range) in parser {
        track_block_boundary(&event, range.end, &mut boundary);
        emit_event_op(event, opts, &mut enc);
    }

    let commit_bytes = if boundary.3 > 1 { boundary.1 } else { 0 }.min(revealed);
    Ok(MarkdownStreamStep {
        revealed_bytes: u32::try_from(revealed).unwrap_or(u32::MAX),
        commit_bytes: u32::try_from(commit_bytes).unwrap_or(u32::MAX),
        postcard_ir: enc.finish(),
    })
}

fn track_block_boundary(event: &Event<'_>, end: usize, state: &mut (usize, usize, usize, usize)) {
    let (depth, prev_end, last_end, top_blocks) = state;
    match event {
        Event::Start(_) => *depth += 1,
        Event::End(_) => {
            *depth = depth.saturating_sub(1);
            if *depth == 0 {
                *prev_end = *last_end;
                *last_end = end;
                *top_blocks += 1;
            }
        }
        Event::Rule if *depth == 0 => {
            *prev_end = *last_end;
            *last_end = end;
            *top_blocks += 1;
        }
        _ => {}
    }
}

/// Converts Markdown into a collapsed single-line plain-text preview matching `AiMarkdown.ToPlainTextPreview`.
#[must_use]
pub fn markdown_plain_preview(markdown: &str) -> String {
    if markdown.trim().is_empty() {
        return String::new();
    }
    let balanced = markdown_close_stream_spans_cow(markdown);
    let parser = Parser::new_ext(&balanced, scan_pulldown_options(balanced.as_bytes()));
    let mut out = String::with_capacity(balanced.len());
    let mut pending_space = false;
    for event in parser {
        match event {
            Event::Text(t) | Event::Code(t) => {
                for ch in t.chars() {
                    if ch.is_whitespace() {
                        if !out.is_empty() {
                            pending_space = true;
                        }
                    } else {
                        if pending_space {
                            out.push(' ');
                            pending_space = false;
                        }
                        out.push(ch);
                    }
                }
            }
            Event::SoftBreak | Event::HardBreak | Event::End(_) if !out.is_empty() => {
                pending_space = true;
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn word_spans_and_close_spans_match_edge_cases() {
        let u16_text: Vec<u16> = "  hello   world\t! ".encode_utf16().collect();
        let mut spans = [MarkdownWordSlice::default(); 4];
        let count = markdown_scan_word_spans_utf16(&u16_text, Some(&mut spans));
        assert_eq!(count, 3);
        assert_eq!(
            spans[..3],
            [
                MarkdownWordSlice { start: 2, len: 8 },
                MarkdownWordSlice { start: 10, len: 6 },
                MarkdownWordSlice { start: 16, len: 2 },
            ]
        );

        let mut u8_spans = [MarkdownWordSlice::default(); 4];
        let u8_count = markdown_scan_word_spans_utf8("  hello   world\t! ", Some(&mut u8_spans));
        assert_eq!(u8_count, 3);
        assert_eq!(u8_spans[..3], spans[..3]);
        assert_eq!(
            markdown_scan_span_boundaries_utf8("**open"),
            markdown_scan_span_boundaries_utf16(&"**open".encode_utf16().collect::<Vec<u16>>())
        );

        assert_eq!(
            markdown_close_stream_spans_utf8("Use ``foo`"),
            "Use ``foo` ``"
        );
        assert_eq!(
            markdown_close_stream_spans_utf8("**bold text "),
            "**bold text** "
        );
        assert_eq!(
            markdown_close_stream_spans_utf8("**open\n\nnext"),
            "**open\n\nnext"
        );
    }

    #[test]
    fn build_ir_coalesces_text_and_stream_step_advances() {
        let ir = markdown_build_ir(
            "Hello **world**",
            MarkdownOptions {
                https_only_links: true,
                soft_break_as_space: true,
                stream_close_spans: true,
                link_images: false,
            },
        )
        .unwrap();
        let ops: Vec<MarkdownIrOp> = postcard::from_bytes(&ir).unwrap();
        assert!(ops.contains(&MarkdownIrOp::StartStrong));
        assert!(ops.contains(&MarkdownIrOp::Text("world".to_owned())));

        let step = markdown_stream_step_utf8(
            "First para.\n\nSecond **word",
            3,
            MarkdownOptions {
                stream_close_spans: true,
                ..MarkdownOptions::default()
            },
        )
        .unwrap();
        assert!(step.revealed_bytes > 0);
        assert!(step.commit_bytes > 0);
        assert_ne!(step.postcard_ir, Vec::<u8>::new());
    }

    #[test]
    fn direct_wire_encoder_matches_postcard_roundtrip_across_all_constructs() {
        let md = concat!(
            "# Heading\n\n",
            "> Quote *em* ~~strike~~ `code`\n\n",
            "1. [x] First [ok](https://example.com \"t\")\n",
            "2. [ ] Second [bad](http://insecure.example)\n\n",
            "- bullet  \nhard\nsoft\n\n",
            "| A | B | C | D |\n| --- | :--- | :---: | ---: |\n| 1 | 2 | 3 | 4 |\n\n",
            "```rust\nlet x = 1;\n```\n\n---\n",
        );
        for opts in [
            MarkdownOptions::default(),
            MarkdownOptions {
                https_only_links: true,
                soft_break_as_space: true,
                stream_close_spans: true,
                link_images: true,
            },
        ] {
            let bytes = markdown_build_ir(md, opts).unwrap();
            let decoded: Vec<MarkdownIrOp> = postcard::from_bytes(&bytes).unwrap();
            let reencoded = postcard::to_allocvec(&decoded).unwrap();
            assert_eq!(bytes, reencoded);
        }
    }

    fn collect_link_urls(md: &str, flags: u32) -> (Vec<String>, usize, usize) {
        let ir = markdown_build_ir(md, MarkdownOptions::from_flags(flags)).unwrap();
        let ops: Vec<MarkdownIrOp> = postcard::from_bytes(&ir).unwrap();
        let urls = ops
            .iter()
            .filter_map(|op| match op {
                MarkdownIrOp::StartLink { url, .. } => Some(url.clone()),
                _ => None,
            })
            .collect();
        let starts = ops
            .iter()
            .filter(|op| matches!(op, MarkdownIrOp::StartLink { .. }))
            .count();
        let ends = ops
            .iter()
            .filter(|op| matches!(op, MarkdownIrOp::EndLink))
            .count();
        (urls, starts, ends)
    }

    #[test]
    fn link_images_wraps_standalone_images_and_respects_outer_links() {
        let md = "![Screenshot](https://example.com/shot.png) [![Preview](https://example.com/thumb.png)](https://example.com/gallery) ![Insecure](http://example.com/x.png)";
        let (default_links, _, _) = collect_link_urls(md, 0);
        assert_eq!(default_links, vec!["https://example.com/gallery"]);

        let (linked_urls, start_count, end_count) = collect_link_urls(md, 8 | 1);
        assert_eq!(
            linked_urls,
            vec![
                "https://example.com/shot.png",
                "https://example.com/gallery",
                "",
            ]
        );
        assert_eq!(start_count, end_count);
    }

    #[test]
    fn markdown_build_ir_does_not_turn_image_or_html_into_paragraph() {
        let ir_img = markdown_build_ir(
            "Before ![alt](https://example.com/a.png) after",
            MarkdownOptions::default(),
        )
        .unwrap();
        let ops_img: Vec<MarkdownIrOp> = postcard::from_bytes(&ir_img).unwrap();
        let para_starts = ops_img
            .iter()
            .filter(|op| matches!(op, MarkdownIrOp::StartParagraph))
            .count();
        assert_eq!(
            para_starts, 1,
            "image must not emit StartParagraph: {ops_img:?}"
        );
        assert!(
            ops_img
                .iter()
                .any(|op| matches!(op, MarkdownIrOp::Text(t) if t.contains("alt")))
        );

        let ir_html = markdown_build_ir("<div>hi</div>", MarkdownOptions::default()).unwrap();
        let ops_html: Vec<MarkdownIrOp> = postcard::from_bytes(&ir_html).unwrap();
        assert!(
            !ops_html.iter().any(|op| matches!(
                op,
                MarkdownIrOp::StartParagraph | MarkdownIrOp::EndParagraph
            )),
            "html block must not emit StartParagraph/EndParagraph: {ops_html:?}"
        );
    }

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]

        #[test]
        fn markdown_parsers_never_panic_on_arbitrary_utf8(md in any::<String>()) {
            let _ = markdown_close_stream_spans_utf8(&md);
            let _ = markdown_plain_preview(&md);
            let ir = markdown_build_ir(&md, MarkdownOptions {
                https_only_links: true,
                soft_break_as_space: true,
                stream_close_spans: true,
                link_images: true,
            }).unwrap();
            let decoded: Vec<MarkdownIrOp> = postcard::from_bytes(&ir).unwrap();
            prop_assert!(decoded.len() <= md.len() * 4 + 16);
        }
    }
}
