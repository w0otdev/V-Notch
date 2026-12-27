//! Multi-format synced and word-timed lyrics parser (TTML, XML, YRC, KRC, LRC, timed JSON).

use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::{NamespaceResolver, ResolveResult};
use quick_xml::{NsReader, XmlVersion};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::krc::decode_krc_to_utf8;
use super::matching::is_credit_header_line;
use crate::VnCoreError;

/// Maximum input payload accepted by [`parse_lyrics`] (`4 MiB`).
pub const MAX_LYRICS_INPUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_XML_DEPTH: usize = 64;
const MAX_WORDS_PER_LINE: usize = 256;
const MAX_LINE_UTF16_UNITS: usize = 4096;
const MAX_TICKS: i64 = 864_000_000_000;
const TICKS_PER_MS: i64 = 10_000;
const TICKS_PER_SEC: f64 = 10_000_000.0;
const MIN_WORD_FALLBACK_TICKS: i64 = 400 * TICKS_PER_MS;
const DEFAULT_WORD_FALLBACK_TICKS: i64 = 500 * TICKS_PER_MS;
const MAX_WORD_FALLBACK_TICKS: i64 = 5_000 * TICKS_PER_MS;
const MAX_LRC_TIMESTAMPS_PER_LINE: usize = 64;

const NS_TTML: &[u8] = b"http://www.w3.org/ns/ttml";
const NS_TTML_META: &[u8] = b"http://www.w3.org/ns/ttml#metadata";
const NS_XML: &[u8] = b"http://www.w3.org/XML/1998/namespace";

/// Lyrics input format discriminant matching `LyricParser.cpp` (`0..=7`) + raw KRC (`8`).
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricFormatKind {
    /// AMLL TTML XML (`kind = 0`).
    Ttml = 0,
    /// `YouTube` `TimedText` XML (`kind = 1`).
    YouTubeXml = 1,
    /// `lrc mux` timed JSON with `start`/`end` (`kind = 2`).
    TimedJsonStartEnd = 2,
    /// Timed JSON with `time`/`duration` (`kind = 3`).
    TimedJsonDuration = 3,
    /// `NetEase` YRC word-timed format (`kind = 4`).
    NetEaseYrc = 4,
    /// Kugou KRC decoded text format (`kind = 5`).
    KugouKrc = 5,
    /// Standard or enhanced `<mm:ss.ff>` LRC (`kind = 6`).
    Lrc = 6,
    /// `NetEase` JSON envelope (`{"nolyric", "yrc", "lrc"}`) (`kind = 7`).
    NetEaseJson = 7,
    /// Raw `"krc1"` XOR+zlib Kugou KRC payload (`kind = 8`, ABI 2.2).
    KugouKrcRaw = 8,
}

impl TryFrom<i32> for LyricFormatKind {
    type Error = VnCoreError;

    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Ttml),
            1 => Ok(Self::YouTubeXml),
            2 => Ok(Self::TimedJsonStartEnd),
            3 => Ok(Self::TimedJsonDuration),
            4 => Ok(Self::NetEaseYrc),
            5 => Ok(Self::KugouKrc),
            6 => Ok(Self::Lrc),
            7 => Ok(Self::NetEaseJson),
            8 => Ok(Self::KugouKrcRaw),
            _ => Err(VnCoreError::InvalidArg("unknown LyricFormatKind")),
        }
    }
}

/// A single word-timing span inside a parsed lyric line (UTF-8 byte offsets relative to line start).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedLyricWord {
    /// Word start time in 100-ns ticks.
    pub start_ticks: i64,
    /// Word end time in 100-ns ticks.
    pub end_ticks: i64,
    /// UTF-8 byte offset within the parent line text.
    pub utf8_offset: u32,
    /// UTF-8 byte length within the parent line text.
    pub utf8_len: u32,
}

/// A single parsed lyric line pointing into [`ParsedLyrics::text`] and [`ParsedLyrics::words`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedLyricLine {
    /// Line start time in 100-ns ticks.
    pub start_ticks: i64,
    /// UTF-8 byte offset into [`ParsedLyrics::text`].
    pub utf8_offset: u32,
    /// UTF-8 byte length into [`ParsedLyrics::text`].
    pub utf8_len: u32,
    /// First word index into [`ParsedLyrics::words`].
    pub word_offset: u32,
    /// Number of word spans for this line.
    pub word_count: u32,
}

/// Owned, sorted lyrics parse output ready for `postcard` serialization or FFI projection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedLyrics {
    /// Parsed lines sorted ascending by `start_ticks`.
    pub lines: Vec<ParsedLyricLine>,
    /// Flat word-timing spans referenced by [`ParsedLyricLine`].
    pub words: Vec<ParsedLyricWord>,
    /// Concatenated UTF-8 text buffer referenced by [`ParsedLyricLine`].
    pub text: String,
}

#[inline]
fn utf16_unit_len(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        s.encode_utf16().count()
    }
}

impl ParsedLyrics {
    /// Returns the UTF-8 slice for `line`.
    #[must_use]
    pub fn line_text(&self, line: &ParsedLyricLine) -> &str {
        let start = line.utf8_offset as usize;
        let end = start.saturating_add(line.utf8_len as usize);
        self.text.get(start..end).unwrap_or("")
    }

    /// Returns the word slice for `line`.
    #[must_use]
    pub fn line_words(&self, line: &ParsedLyricLine) -> &[ParsedLyricWord] {
        let start = line.word_offset as usize;
        let end = start.saturating_add(line.word_count as usize);
        self.words.get(start..end).unwrap_or(&[])
    }

    fn push_line(&mut self, time_ticks: i64, label: &str, words: &[ParsedLyricWord]) {
        if label.trim().is_empty() || utf16_unit_len(label) > MAX_LINE_UTF16_UNITS {
            return;
        }
        let valid = validate_words(time_ticks, label, words);
        let text_offset = u32::try_from(self.text.len()).unwrap_or(u32::MAX);
        let text_len = u32::try_from(label.len()).unwrap_or(u32::MAX);
        let word_offset = u32::try_from(self.words.len()).unwrap_or(u32::MAX);
        let word_count = if valid {
            u32::try_from(words.len()).unwrap_or(0)
        } else {
            0
        };
        self.lines.push(ParsedLyricLine {
            start_ticks: time_ticks,
            utf8_offset: text_offset,
            utf8_len: text_len,
            word_offset,
            word_count,
        });
        self.text.push_str(label);
        if valid {
            self.words.extend_from_slice(words);
        }
    }
}

fn validate_words(mut prev_time: i64, label: &str, words: &[ParsedLyricWord]) -> bool {
    if words.is_empty() || words.len() > MAX_WORDS_PER_LINE {
        return false;
    }
    let mut min_offset = 0u32;
    for word in words {
        let start_ok = word.start_ticks >= prev_time && word.end_ticks >= word.start_ticks;
        let off = word.utf8_offset as usize;
        let len = word.utf8_len as usize;
        let bounds_ok = word.utf8_offset >= min_offset
            && word.utf8_len > 0
            && off <= label.len()
            && len <= label.len() - off
            && label.is_char_boundary(off)
            && label.is_char_boundary(off + len);
        if !start_ok || !bounds_ok {
            return false;
        }
        prev_time = word.start_ticks;
        min_offset = word.utf8_offset.saturating_add(word.utf8_len);
    }
    true
}

/// Parses lyrics bytes in UTF-8 (with BOM auto-detection) or explicit UTF-16LE into [`ParsedLyrics`].
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on oversized/invalid encoding input or `VnCoreError::Failure`
/// on malformed XML or JSON.
pub fn parse_lyrics(
    bytes: &[u8],
    utf16_le: bool,
    kind: LyricFormatKind,
) -> Result<ParsedLyrics, VnCoreError> {
    if bytes.is_empty() || bytes.len() > MAX_LYRICS_INPUT_BYTES {
        return Err(VnCoreError::InvalidArg(
            "lyrics input empty or exceeds 4 MiB",
        ));
    }
    if utf16_le && !bytes.len().is_multiple_of(2) {
        return Err(VnCoreError::InvalidArg(
            "odd byte length for UTF-16LE input",
        ));
    }
    let mut out = ParsedLyrics::default();
    parse_lyrics_dispatch(bytes, utf16_le, kind, &mut out)?;
    out.lines.sort_by_key(|line| line.start_ticks);
    let has_multiple_lines = out.lines.len() > 1;
    backfill_zero_duration_words(&mut out, has_multiple_lines);
    Ok(out)
}

pub(crate) fn backfill_zero_duration_words(out: &mut ParsedLyrics, fallback_last_line: bool) {
    for line_idx in 0..out.lines.len() {
        let line = out.lines[line_idx];
        if line.word_count == 0 {
            continue;
        }
        let w_start = line.word_offset as usize;
        let w_end = w_start
            .saturating_add(line.word_count as usize)
            .min(out.words.len());
        let next_lines = &out.lines[line_idx + 1..];
        for i in w_start..w_end {
            let start = out.words[i].start_ticks;
            if out.words[i].end_ticks <= start {
                let inferred = infer_word_end_ticks(
                    &out.words[i + 1..w_end],
                    start,
                    next_lines,
                    fallback_last_line,
                );
                out.words[i].end_ticks = inferred.min(MAX_TICKS).max(start);
            }
        }
    }
}

fn infer_word_end_ticks(
    later_words: &[ParsedLyricWord],
    start: i64,
    next_lines: &[ParsedLyricLine],
    fallback_last_line: bool,
) -> i64 {
    if let Some(next_word_start) = later_words
        .iter()
        .map(|w| w.start_ticks)
        .find(|&t| t > start)
    {
        return next_word_start;
    }
    if let Some(next_line_start) = next_lines
        .iter()
        .map(|l| l.start_ticks)
        .find(|&t| t > start)
    {
        return next_line_start.clamp(
            start.saturating_add(MIN_WORD_FALLBACK_TICKS),
            start.saturating_add(MAX_WORD_FALLBACK_TICKS),
        );
    }
    if fallback_last_line {
        start.saturating_add(DEFAULT_WORD_FALLBACK_TICKS)
    } else {
        start
    }
}

fn parse_lyrics_dispatch(
    bytes: &[u8],
    utf16_le: bool,
    kind: LyricFormatKind,
    out: &mut ParsedLyrics,
) -> Result<(), VnCoreError> {
    match kind {
        LyricFormatKind::Ttml | LyricFormatKind::YouTubeXml => {
            let xml = decode_input_text(bytes, utf16_le)?;
            let mode = if kind == LyricFormatKind::Ttml {
                XmlMode::Amll
            } else {
                XmlMode::Youtube
            };
            parse_xml(&xml, mode, out)?;
        }
        LyricFormatKind::TimedJsonStartEnd | LyricFormatKind::TimedJsonDuration => {
            let root: Value = serde_json::from_slice(bytes)
                .map_err(|e| VnCoreError::Failure(format!("invalid timed JSON: {e}")))?;
            parse_timed_json(&root, kind == LyricFormatKind::TimedJsonDuration, out);
        }
        LyricFormatKind::NetEaseYrc | LyricFormatKind::KugouKrc | LyricFormatKind::Lrc => {
            let text = decode_text_strict(bytes, utf16_le)?;
            let line_kind = match kind {
                LyricFormatKind::NetEaseYrc => LineKind::Yrc,
                LyricFormatKind::KugouKrc => LineKind::Krc,
                _ => LineKind::Lrc,
            };
            parse_line_format(&text, line_kind, false, out);
        }
        LyricFormatKind::NetEaseJson => {
            let root: Value = serde_json::from_slice(bytes)
                .map_err(|e| VnCoreError::Failure(format!("invalid NetEase JSON: {e}")))?;
            parse_netease_json(&root, out);
        }
        LyricFormatKind::KugouKrcRaw => {
            let krc_text = decode_krc_to_utf8(bytes, MAX_LYRICS_INPUT_BYTES)?;
            parse_line_format(&krc_text, LineKind::Krc, false, out);
        }
    }
    Ok(())
}

/// Parses an `lrc mux` JSON response, returning `(provider_name, ParsedLyrics)` if usable.
#[must_use]
pub fn parse_lrc_mux_response(json_bytes: &[u8]) -> Option<(String, ParsedLyrics)> {
    let root: Value = serde_json::from_slice(json_bytes).ok()?;
    if !root.get("lines")?.is_array() {
        return None;
    }
    let level = root
        .get("meta")
        .and_then(|m| m.get("level"))
        .and_then(Value::as_str)?;
    if !level.eq_ignore_ascii_case("line") && !level.eq_ignore_ascii_case("word") {
        return None;
    }
    let source_name = root
        .get("meta")
        .and_then(|m| m.get("source"))
        .and_then(|s| s.get("name"))
        .and_then(Value::as_str)
        .map_or("", str::trim);
    let provider = if source_name.is_empty() {
        "lrc mux".to_owned()
    } else {
        format!("{source_name} via lrc mux")
    };

    let mut out = ParsedLyrics::default();
    parse_timed_json(&root, false, &mut out);
    out.lines.sort_by_key(|line| line.start_ticks);
    let has_multiple_lines = out.lines.len() > 1;
    backfill_zero_duration_words(&mut out, has_multiple_lines);
    if out.lines.is_empty() {
        None
    } else {
        Some((provider, out))
    }
}

/// Parses an enhanced LRC line payload (after `[mm:ss.ff]`) into plain text + word spans.
#[must_use]
pub fn parse_enhanced(time_ticks: i64, source: &str) -> (String, Vec<ParsedLyricWord>) {
    let mut output = String::with_capacity(source.len());
    let mut words = Vec::new();
    let (mut segment_start, mut word_start, mut pos) = (0usize, time_ticks, 0usize);
    let (mut total_tags, mut overflow) = (0usize, false);
    while pos < source.len() {
        if source.as_bytes()[pos] == b'<'
            && let Some((tag_end, next_ticks)) = parse_enhanced_word_tag(&source[pos..])
        {
            let start = if total_tags == 0 {
                time_ticks
            } else {
                word_start
            };
            let span = ((start, next_ticks), total_tags == 0);
            overflow |=
                push_enhanced_segment(&source[segment_start..pos], span, &mut output, &mut words);
            total_tags += 1;
            word_start = next_ticks;
            segment_start = pos + tag_end;
            pos = segment_start;
            continue;
        }
        pos += source[pos..].chars().next().map_or(1, char::len_utf8);
    }
    finish_enhanced_line(
        (&source[segment_start..], total_tags),
        (time_ticks, word_start, overflow),
        &mut output,
        &mut words,
    );
    (output, words)
}

fn finish_enhanced_line(
    tail_and_tags: (&str, usize),
    ticks_and_overflow: (i64, i64, bool),
    output: &mut String,
    words: &mut Vec<ParsedLyricWord>,
) {
    let (tail, total_tags) = tail_and_tags;
    let (time_ticks, word_start, mut overflow) = ticks_and_overflow;
    if !tail.is_empty() {
        if total_tags == 0 {
            output.push_str(tail);
        } else {
            let tail_span = ((word_start, word_start), false);
            overflow |= push_enhanced_segment(tail, tail_span, output, words);
        }
    }
    let effective = words
        .first()
        .map_or(time_ticks, |w| time_ticks.min(w.start_ticks));
    if overflow || !validate_words(effective, output, words) {
        words.clear();
    }
}

fn push_enhanced_segment(
    slice: &str,
    timing_and_leading: ((i64, i64), bool),
    output: &mut String,
    words: &mut Vec<ParsedLyricWord>,
) -> bool {
    let (span_ticks, is_leading) = timing_and_leading;
    let offset = output.len();
    output.push_str(slice);
    if slice.is_empty() || (is_leading && slice.trim().is_empty()) {
        return false;
    }
    if words.len() >= MAX_WORDS_PER_LINE {
        return true;
    }
    let start = words
        .last()
        .map_or(span_ticks.0, |prev| span_ticks.0.max(prev.start_ticks));
    let end = span_ticks.1.max(start);
    words.push(ParsedLyricWord {
        start_ticks: start,
        end_ticks: end,
        utf8_offset: u32::try_from(offset).unwrap_or(u32::MAX),
        utf8_len: u32::try_from(slice.len()).unwrap_or(u32::MAX),
    });
    false
}

/// Attempts to parse a single `[mm:ss.ff] text` LRC line, returning `(ticks, text_start, text_len)` byte offsets.
#[must_use]
pub fn try_parse_lrc_line(raw_line: &str) -> Option<(i64, usize, usize)> {
    let (timestamps, start, len) = parse_lrc_line_timestamps(raw_line)?;
    Some((*timestamps.first()?, start, len))
}

fn parse_lrc_line_timestamps(raw_line: &str) -> Option<(Vec<i64>, usize, usize)> {
    let trimmed_start = raw_line.len() - raw_line.trim_start().len();
    let trimmed_end = raw_line.trim_end().len();
    if trimmed_end <= trimmed_start {
        return None;
    }
    let line = &raw_line[trimmed_start..trimmed_end];
    let (timestamps, cursor) = collect_leading_lrc_timestamps(line);
    if timestamps.is_empty() {
        return None;
    }
    let rest = &line[cursor..];
    let text_rel_start = cursor + (rest.len() - rest.trim_start().len());
    let text_rel_end = cursor + rest.trim_end().len();
    if text_rel_end <= text_rel_start {
        return None;
    }
    Some((
        timestamps,
        trimmed_start + text_rel_start,
        text_rel_end - text_rel_start,
    ))
}

fn collect_leading_lrc_timestamps(line: &str) -> (Vec<i64>, usize) {
    let mut timestamps = Vec::new();
    let mut cursor = 0usize;
    while timestamps.len() < MAX_LRC_TIMESTAMPS_PER_LINE {
        let rest = &line[cursor..];
        let ws = rest.len() - rest.trim_start().len();
        let Some(after_open) = rest[ws..].strip_prefix('[') else {
            break;
        };
        let Some(close_rel) = after_open.find(']') else {
            break;
        };
        let Some(ticks) = parse_lrc_timestamp(&after_open[..close_rel]) else {
            break;
        };
        timestamps.push(ticks);
        cursor += ws + close_rel + 2;
    }
    (timestamps, cursor)
}

/// Normalizes a YouTube/TimedText cue string, optionally stripping `<...>` XML tags and decoding HTML entities.
#[must_use]
pub fn normalize_cue_text(raw_text: &str, strip_xml_tags: bool) -> String {
    if raw_text.is_empty() {
        return String::new();
    }
    if strip_xml_tags {
        let stripped = strip_angle_tags(raw_text);
        let decoded = decode_html_entities(&stripped);
        let trimmed = decoded.trim();
        return if trimmed.is_empty() || trimmed == "\n" {
            String::new()
        } else {
            trimmed.to_owned()
        };
    }
    let trimmed = raw_text.trim();
    if trimmed.is_empty() || trimmed == "\n" {
        String::new()
    } else {
        trimmed.to_owned()
    }
}

/// Decodes basic HTML/numeric entities (`&amp;`, `&quot;`, `&apos;`, `&#39;`, `&lt;`, `&gt;`, `&nbsp;`, `&#N;`, `&#xH;`).
#[must_use]
pub fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut idx = 0usize;
    let bytes = input.as_bytes();
    while idx < bytes.len() {
        if bytes[idx] == b'&'
            && let Some((semi_rel, ch)) = try_decode_entity_at(&input[idx..])
        {
            out.push(ch);
            idx += semi_rel + 1;
            continue;
        }
        let ch = input[idx..].chars().next().unwrap_or('\0');
        out.push(ch);
        idx += ch.len_utf8();
    }
    out
}

fn try_decode_entity_at(slice: &str) -> Option<(usize, char)> {
    let mut semi_idx = None;
    for (i, ch) in slice[1..].char_indices().take_while(|(i, _)| *i < 11) {
        if ch == ';' {
            semi_idx = Some(1 + i);
            break;
        }
        if ch == '&' || ch.is_whitespace() {
            break;
        }
    }
    let semi = semi_idx?;
    if semi <= 1 {
        return None;
    }
    let entity = &slice[1..semi];
    let decoded = if entity.eq_ignore_ascii_case("amp") {
        '&'
    } else if entity.eq_ignore_ascii_case("quot") {
        '"'
    } else if entity.eq_ignore_ascii_case("apos") || entity == "#39" || entity == "#039" {
        '\''
    } else if entity.eq_ignore_ascii_case("lt") {
        '<'
    } else if entity.eq_ignore_ascii_case("gt") {
        '>'
    } else if entity.eq_ignore_ascii_case("nbsp") {
        '\u{00A0}'
    } else {
        decode_numeric_entity(entity.strip_prefix('#')?)?
    };
    Some((semi, decoded))
}

fn decode_numeric_entity(rest: &str) -> Option<char> {
    let cp = if let Some(hex) = rest.strip_prefix(['x', 'X']) {
        if hex.is_empty() {
            return None;
        }
        u32::from_str_radix(hex, 16).ok()?
    } else {
        rest.parse::<u32>().ok()?
    };
    if cp == 0 || cp > 0xFFFF {
        return None;
    }
    char::from_u32(cp)
}

fn strip_angle_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    while pos < input.len() {
        if input.as_bytes()[pos] == b'<'
            && let Some(rel_close) = input[pos + 1..].find('>')
        {
            pos = pos + 1 + rel_close + 1;
            continue;
        }
        let ch = input[pos..].chars().next().unwrap_or('\0');
        out.push(ch);
        pos += ch.len_utf8();
    }
    out
}

fn decode_input_text(
    bytes: &[u8],
    utf16_le: bool,
) -> Result<std::borrow::Cow<'_, str>, VnCoreError> {
    if utf16_le {
        return decode_utf16_bytes(bytes, false).map(std::borrow::Cow::Owned);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16_bytes(rest, false).map(std::borrow::Cow::Owned);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16_bytes(rest, true).map(std::borrow::Cow::Owned);
    }
    let stripped = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    std::str::from_utf8(stripped)
        .map(std::borrow::Cow::Borrowed)
        .map_err(|_| VnCoreError::InvalidArg("invalid UTF-8 input"))
}

fn decode_text_strict(
    bytes: &[u8],
    utf16_le: bool,
) -> Result<std::borrow::Cow<'_, str>, VnCoreError> {
    if utf16_le {
        return decode_utf16_bytes(bytes, false).map(std::borrow::Cow::Owned);
    }
    std::str::from_utf8(bytes)
        .map(std::borrow::Cow::Borrowed)
        .map_err(|_| VnCoreError::InvalidArg("invalid UTF-8 input"))
}

fn decode_utf16_bytes(bytes: &[u8], big_endian: bool) -> Result<String, VnCoreError> {
    if !bytes.len().is_multiple_of(2) {
        return Err(VnCoreError::InvalidArg("odd byte length for UTF-16 input"));
    }
    let units = bytes.as_chunks::<2>().0.iter().map(|pair| {
        if big_endian {
            u16::from_be_bytes(*pair)
        } else {
            u16::from_le_bytes(*pair)
        }
    });
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .map_err(|_| VnCoreError::InvalidArg("invalid UTF-16 surrogate pair"))
}

fn parse_lrc_timestamp(ts: &str) -> Option<i64> {
    let colon_idx = ts.find(':')?;
    let dot_idx = ts.find('.').unwrap_or(ts.len());
    if colon_idx < 1 || dot_idx < colon_idx {
        return None;
    }
    let minutes = parse_positive_int(&ts[..colon_idx])?;
    let seconds = parse_positive_int(&ts[colon_idx + 1..dot_idx])?;
    let mut frac_str = if dot_idx < ts.len() {
        &ts[dot_idx + 1..]
    } else {
        "0"
    };
    if frac_str.len() > 3 {
        frac_str = &frac_str[..3];
    }
    let frac = parse_positive_int(frac_str)?;
    let ms = match frac_str.len() {
        1 => frac * 100,
        2 => frac * 10,
        _ => frac,
    };
    let total_ms = i64::from(minutes) * 60_000 + i64::from(seconds) * 1_000 + i64::from(ms);
    Some(total_ms * TICKS_PER_MS)
}

fn parse_positive_int(s: &str) -> Option<i32> {
    let trimmed = s.trim();
    let digits = trimmed.strip_prefix('+').unwrap_or(trimmed);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let val = digits.parse::<i64>().ok()?;
    i32::try_from(val).ok()
}

fn parse_enhanced_word_tag(slice: &str) -> Option<(usize, i64)> {
    let bytes = slice.as_bytes();
    if bytes.first().copied() != Some(b'<') {
        return None;
    }
    let mut pos = 1usize;
    let mut minutes = 0i64;
    while pos < bytes.len() && bytes[pos].is_ascii_digit() && pos <= 3 {
        minutes = minutes * 10 + i64::from(bytes[pos] - b'0');
        pos += 1;
    }
    if pos == 1
        || pos + 3 >= bytes.len()
        || bytes[pos] != b':'
        || !matches!(bytes[pos + 1], b'0'..=b'5')
        || !bytes[pos + 2].is_ascii_digit()
    {
        return None;
    }
    let seconds = i64::from(bytes[pos + 1] - b'0') * 10 + i64::from(bytes[pos + 2] - b'0');
    pos += 3;
    let (next_pos, fraction) = parse_enhanced_fraction(bytes, pos)?;
    if bytes.get(next_pos).copied() != Some(b'>') {
        return None;
    }
    let ticks = (minutes * 60_000 + seconds * 1_000 + fraction) * TICKS_PER_MS;
    Some((next_pos + 1, ticks))
}

fn parse_enhanced_fraction(bytes: &[u8], mut pos: usize) -> Option<(usize, i64)> {
    if bytes.get(pos).copied() != Some(b'.') {
        return Some((pos, 0));
    }
    pos += 1;
    let frac_start = pos;
    let mut fraction = 0i64;
    let mut scale = 100i64;
    while pos < bytes.len() && bytes[pos].is_ascii_digit() && pos - frac_start < 3 {
        fraction += i64::from(bytes[pos] - b'0') * scale;
        scale /= 10;
        pos += 1;
    }
    if pos == frac_start {
        None
    } else {
        Some((pos, fraction))
    }
}

#[derive(Clone, Copy)]
enum LineKind {
    Yrc,
    Krc,
    Lrc,
}

fn parse_line_format(source: &str, kind: LineKind, filter_credit: bool, out: &mut ParsedLyrics) {
    for line in source.split(['\r', '\n']) {
        if line.is_empty() {
            continue;
        }
        match kind {
            LineKind::Lrc => {
                push_lrc_line(line, filter_credit, out);
            }
            LineKind::Yrc => {
                if let Some((time, text, words)) = try_parse_timed_word_line(line, '(', ')', false)
                {
                    out.push_line(time, &text, &words);
                }
            }
            LineKind::Krc => {
                if let Some((time, text, words)) = try_parse_timed_word_line(line, '<', '>', true) {
                    out.push_line(time, &text, &words);
                }
            }
        }
    }
}

fn push_lrc_line(line: &str, filter_credit: bool, out: &mut ParsedLyrics) {
    let Some((timestamps, start, len)) = parse_lrc_line_timestamps(line) else {
        return;
    };
    let label = &line[start..start + len];
    if utf16_unit_len(label) > MAX_LINE_UTF16_UNITS {
        return;
    }
    let multi = timestamps.len() > 1;
    for time in timestamps {
        let (text, words) = parse_enhanced(time, label);
        let effective_time = words
            .first()
            .filter(|w| !multi || time.saturating_sub(w.start_ticks) <= MAX_WORD_FALLBACK_TICKS)
            .map_or(time, |w| time.min(w.start_ticks));
        if filter_credit && is_credit_header_line(&text, effective_time) {
            continue;
        }
        out.push_line(effective_time, &text, &words);
    }
}

fn try_parse_timed_word_line(
    raw_line: &str,
    open_tag: char,
    close_tag: char,
    word_times_relative: bool,
) -> Option<(i64, String, Vec<ParsedLyricWord>)> {
    let line = raw_line.trim();
    if line.len() < 6 || !line.starts_with('[') {
        return None;
    }
    let close_bracket = line[1..].find(']').map(|p| p + 1)?;
    let comma_pos = line[1..close_bracket].find(',').map(|p| p + 1)?;
    let line_start_ms = parse_positive_int(&line[1..comma_pos])?;
    let (text, words) = parse_timed_word_body(
        &line[close_bracket + 1..],
        line_start_ms,
        (open_tag, close_tag),
        word_times_relative,
    )?;
    finalize_timed_word_line(i64::from(line_start_ms) * TICKS_PER_MS, &text, &words)
}

fn append_timed_word_segment(
    text: &mut String,
    text_utf16_len: &mut usize,
    words: &mut Vec<ParsedLyricWord>,
    ctx: (i32, i32, i32, bool, &str),
) -> bool {
    let (line_start_ms, w_time_ms, w_dur_ms, word_times_relative, word_sv) = ctx;
    let word_offset = text.len();
    let add_len = utf16_unit_len(word_sv);
    if *text_utf16_len + add_len > MAX_LINE_UTF16_UNITS {
        return false;
    }
    *text_utf16_len += add_len;
    text.push_str(word_sv);
    if !word_sv.is_empty() && words.len() < MAX_WORDS_PER_LINE {
        let (word_start_ticks, word_end_ticks) =
            compute_word_ticks(line_start_ms, w_time_ms, w_dur_ms, word_times_relative);
        words.push(ParsedLyricWord {
            start_ticks: word_start_ticks,
            end_ticks: word_end_ticks,
            utf8_offset: u32::try_from(word_offset).unwrap_or(u32::MAX),
            utf8_len: u32::try_from(word_sv.len()).unwrap_or(u32::MAX),
        });
    }
    true
}

fn parse_timed_word_body(
    mut rest: &str,
    line_start_ms: i32,
    tags: (char, char),
    word_times_relative: bool,
) -> Option<(String, Vec<ParsedLyricWord>)> {
    let (open_tag, close_tag) = tags;
    let (mut text, mut text_utf16_len, mut words) = (String::new(), 0usize, Vec::new());
    while !rest.is_empty() {
        if rest.starts_with(open_tag)
            && let Some((consumed, w_time_ms, w_dur_ms, word_sv)) =
                parse_timed_word_segment(rest, open_tag, close_tag)
        {
            let ctx = (
                line_start_ms,
                w_time_ms,
                w_dur_ms,
                word_times_relative,
                word_sv,
            );
            if !append_timed_word_segment(&mut text, &mut text_utf16_len, &mut words, ctx) {
                return None;
            }
            rest = &rest[consumed..];
            continue;
        }
        let ch = rest.chars().next()?;
        let ch_len = ch.len_utf16();
        if text_utf16_len + ch_len > MAX_LINE_UTF16_UNITS {
            return None;
        }
        text_utf16_len += ch_len;
        text.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    Some((text, words))
}

fn parse_timed_word_segment(
    slice: &str,
    open_tag: char,
    close_tag: char,
) -> Option<(usize, i32, i32, &str)> {
    let open_len = open_tag.len_utf8();
    let after_open = &slice[open_len..];
    let close_rel = after_open.find(close_tag)?;
    let inside = &after_open[..close_rel];
    let mut parts = inside.split(',');
    let w_time_ms = parse_positive_int(parts.next()?)?;
    let w_dur_ms = parse_positive_int(parts.next()?)?;
    let content_start = open_len + close_rel + close_tag.len_utf8();
    let next_open_rel = slice[content_start..]
        .find(open_tag)
        .unwrap_or(slice.len() - content_start);
    let word_sv = &slice[content_start..content_start + next_open_rel];
    Some((content_start + next_open_rel, w_time_ms, w_dur_ms, word_sv))
}

fn compute_word_ticks(
    line_start_ms: i32,
    w_time_ms: i32,
    w_dur_ms: i32,
    word_times_relative: bool,
) -> (i64, i64) {
    let clamped_dur = w_dur_ms.max(0);
    if word_times_relative {
        let word_start_ms = i64::from(line_start_ms) + i64::from(w_time_ms);
        let word_end_ms = word_start_ms + i64::from(clamped_dur);
        (word_start_ms * TICKS_PER_MS, word_end_ms * TICKS_PER_MS)
    } else {
        let word_start_ticks = i64::from(w_time_ms) * TICKS_PER_MS;
        let end_ms = i64::from(w_time_ms).saturating_add(i64::from(clamped_dur));
        let raw_end_ticks = end_ms.saturating_mul(TICKS_PER_MS);
        (word_start_ticks, raw_end_ticks.max(word_start_ticks))
    }
}

fn finalize_timed_word_line(
    line_ticks: i64,
    text: &str,
    words: &[ParsedLyricWord],
) -> Option<(i64, String, Vec<ParsedLyricWord>)> {
    let (trimmed, mut valid_words) = trim_text_and_words(text, words, true);
    if trimmed.is_empty() {
        return None;
    }
    let mut prev_start: Option<i64> = None;
    for w in &mut valid_words {
        w.start_ticks = prev_start.map_or(w.start_ticks, |prev| w.start_ticks.max(prev));
        w.end_ticks = w.end_ticks.max(w.start_ticks);
        prev_start = Some(w.start_ticks);
    }
    let effective_ticks = valid_words
        .first()
        .map_or(line_ticks, |first| line_ticks.min(first.start_ticks));
    if is_credit_header_line(trimmed, effective_ticks) {
        return None;
    }
    Some((effective_ticks, trimmed.to_owned(), valid_words))
}

fn parse_netease_json(root: &Value, out: &mut ParsedLyrics) {
    if root.get("nolyric").and_then(Value::as_bool) == Some(true) {
        return;
    }
    if let Some(yrc) = root
        .get("yrc")
        .and_then(|v| v.get("lyric"))
        .and_then(Value::as_str)
    {
        parse_line_format(yrc, LineKind::Yrc, false, out);
    }
    if out.lines.is_empty()
        && let Some(lrc) = root
            .get("lrc")
            .and_then(|v| v.get("lyric"))
            .and_then(Value::as_str)
    {
        parse_line_format(lrc, LineKind::Lrc, true, out);
    }
}

fn parse_timed_json(root: &Value, duration_mode: bool, out: &mut ParsedLyrics) {
    let lines = if root.is_array() {
        root.as_array()
    } else {
        root.get("lines").and_then(Value::as_array)
    };
    let Some(lines_arr) = lines else {
        return;
    };
    let map = root.get("wordMap");

    for item in lines_arr {
        let Some(text) = item.get("text").and_then(Value::as_str) else {
            continue;
        };
        if text.encode_utf16().count() > MAX_LINE_UTF16_UNITS {
            continue;
        }
        let time_key = if duration_mode { "time" } else { "start" };
        let Some(time) = item.get(time_key).and_then(json_value_to_ticks) else {
            continue;
        };
        let words_key = if duration_mode { "syllabus" } else { "words" };
        let parts_val = resolve_word_parts(item, map, words_key);
        let words = parts_val
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |arr| extract_json_words(arr, text, duration_mode));
        out.push_line(time, text, &words);
    }
}

fn resolve_word_parts<'a>(
    item: &'a Value,
    map: Option<&'a Value>,
    words_key: &str,
) -> Option<&'a Value> {
    if let Some(direct) = item.get(words_key)
        && !direct.is_null()
    {
        return Some(direct);
    }
    let id = item.get("id")?;
    let map_val = map?;
    match map_val {
        Value::Object(obj) => {
            if let Some(s) = id.as_str() {
                obj.get(s)
            } else if let Some(n) = id.as_i64() {
                obj.get(&n.to_string())
            } else {
                None
            }
        }
        Value::Array(arr) => {
            let idx = usize::try_from(id.as_i64()?).ok()?;
            arr.get(idx)
        }
        _ => None,
    }
}

fn extract_json_words(arr: &[Value], line_text: &str, duration_mode: bool) -> Vec<ParsedLyricWord> {
    let mut words = Vec::with_capacity(arr.len().min(MAX_WORDS_PER_LINE));
    let mut offset = 0usize;
    for part in arr {
        if words.len() == MAX_WORDS_PER_LINE {
            return Vec::new();
        }
        let Some((word, next_offset)) =
            parse_single_json_word(part, line_text, offset, duration_mode)
        else {
            return Vec::new();
        };
        words.push(word);
        offset = next_offset;
    }
    words
}

fn parse_single_json_word(
    part: &Value,
    line_text: &str,
    offset: usize,
    duration_mode: bool,
) -> Option<(ParsedLyricWord, usize)> {
    let label = part.get("text").and_then(Value::as_str)?;
    if label.is_empty() {
        return None;
    }
    let start_key = if duration_mode { "time" } else { "start" };
    let end_key = if duration_mode { "duration" } else { "end" };
    let start = part.get(start_key).and_then(json_value_to_ticks)?;
    let mut end = part.get(end_key).and_then(json_value_to_ticks)?;
    if duration_mode {
        end = start.saturating_add(end);
    }
    let rel = line_text.get(offset..)?.find(label)?;
    let found = offset + rel;
    if end > MAX_TICKS {
        return None;
    }
    let word = ParsedLyricWord {
        start_ticks: start,
        end_ticks: end,
        utf8_offset: u32::try_from(found).unwrap_or(u32::MAX),
        utf8_len: u32::try_from(label.len()).unwrap_or(u32::MAX),
    };
    Some((word, found + label.len()))
}

fn json_value_to_ticks(val: &Value) -> Option<i64> {
    if val.is_string() {
        return None;
    }
    let ms = val.as_f64()?;
    if !ms.is_finite() || !(0.0..=86_400_000.0).contains(&ms) {
        return None;
    }
    #[allow(
        clippy::cast_possible_truncation,
        reason = "ms is finite and bounded in [0, 86_400_000]"
    )]
    Some((ms * 10_000.0) as i64)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum XmlMode {
    Youtube,
    Amll,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum XmlTagKind {
    Start,
    Empty,
}

#[allow(
    clippy::struct_excessive_bools,
    reason = "Compact per-element XML/TTML attribute state flags"
)]
#[derive(Clone, Copy, Default)]
struct XmlFrame {
    content: bool,
    preserve: bool,
    span: bool,
    has_begin: bool,
    has_end: bool,
    begin_valid: bool,
    end_valid: bool,
    begin: i64,
    end: i64,
    offset: usize,
    words_idx: usize,
}

#[allow(
    clippy::struct_excessive_bools,
    reason = "Compact XML streaming state flags mirror TTML parser state machine"
)]
struct XmlParseState {
    frames: [XmlFrame; MAX_XML_DEPTH + 1],
    text: String,
    text_utf16_len: usize,
    words: Vec<ParsedLyricWord>,
    mode: XmlMode,
    root_valid: bool,
    in_body: bool,
    in_cue: bool,
    words_valid: bool,
    pending_space: bool,
    body_depth: usize,
    cue_depth: usize,
    line_begin: i64,
    line_end: i64,
    nesting: usize,
}

impl XmlParseState {
    fn new(mode: XmlMode) -> Self {
        Self {
            frames: [XmlFrame::default(); MAX_XML_DEPTH + 1],
            text: String::with_capacity(128),
            text_utf16_len: 0,
            words: Vec::with_capacity(16),
            mode,
            root_valid: mode == XmlMode::Youtube,
            in_body: false,
            in_cue: false,
            words_valid: true,
            pending_space: false,
            body_depth: 0,
            cue_depth: 0,
            line_begin: 0,
            line_end: 0,
            nesting: 0,
        }
    }

    fn close_depth(&mut self, depth: usize, output: &mut ParsedLyrics) {
        let frame = self.frames[depth];
        if self.mode == XmlMode::Amll {
            self.maybe_push_span_word(frame);
        }
        if self.in_cue && depth == self.cue_depth {
            self.flush_cue_line(output);
            self.in_cue = false;
        }
        if self.in_body && depth == self.body_depth {
            self.in_body = false;
        }
    }

    fn maybe_push_span_word(&mut self, frame: XmlFrame) {
        let ready = self.in_cue
            && frame.span
            && frame.content
            && self.words.len() == frame.words_idx
            && self.text.len() > frame.offset
            && !self.text[frame.offset..].trim().is_empty()
            && (frame.has_begin || frame.has_end);
        if !ready {
            return;
        }
        if !frame.begin_valid || (frame.has_end && !frame.end_valid) {
            self.words_valid = false;
            return;
        }
        let start = self
            .words
            .last()
            .map_or(frame.begin, |prev| frame.begin.max(prev.start_ticks));
        let raw_end = if frame.has_end { frame.end } else { start };
        let end = raw_end.max(start);
        self.line_begin = self.line_begin.min(start);
        self.line_end = self.line_end.max(end);
        if self.words.len() <= MAX_WORDS_PER_LINE {
            self.words.push(ParsedLyricWord {
                start_ticks: start,
                end_ticks: end,
                utf8_offset: u32::try_from(frame.offset).unwrap_or(u32::MAX),
                utf8_len: u32::try_from(self.text.len() - frame.offset).unwrap_or(u32::MAX),
            });
        }
    }

    fn flush_cue_line(&mut self, output: &mut ParsedLyrics) {
        if self.mode == XmlMode::Amll {
            let (trimmed, words) = trim_text_and_words(&self.text, &self.words, self.words_valid);
            output.push_line(self.line_begin, trimmed, &words);
            return;
        }
        let normalized = normalize_cue_text(&self.text, true);
        if !normalized.is_empty() {
            output.push_line(self.line_begin, &normalized, &[]);
        }
    }

    fn push_cue_text(&mut self, value: &str, depth: usize) {
        if !self.in_cue || depth == 0 {
            return;
        }
        if self.mode == XmlMode::Amll {
            self.push_amll_cue_text(value, depth);
            return;
        }
        let add_len = utf16_unit_len(value);
        if self.text_utf16_len + add_len > MAX_LINE_UTF16_UNITS {
            self.words_valid = false;
            return;
        }
        self.text_utf16_len += add_len;
        self.text.push_str(value);
    }

    fn push_amll_cue_text(&mut self, value: &str, depth: usize) {
        if !self.frames[depth - 1].content {
            return;
        }
        if value.contains(['\r', '\n']) {
            self.push_amll_multiline_text(value, depth);
            return;
        }
        self.append_amll_fragment(value, depth);
    }

    fn push_amll_multiline_text(&mut self, value: &str, depth: usize) {
        if value.trim().is_empty() {
            if !self.text.is_empty() && !self.text.ends_with(char::is_whitespace) {
                self.pending_space = true;
            }
            return;
        }
        if value.starts_with(char::is_whitespace)
            && !self.text.is_empty()
            && !self.text.ends_with(char::is_whitespace)
        {
            self.pending_space = true;
        }
        let collapsed: Vec<&str> = value
            .split(['\r', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        self.append_amll_fragment(&collapsed.join(" "), depth);
        if value.ends_with(char::is_whitespace)
            && !self.text.is_empty()
            && !self.text.ends_with(char::is_whitespace)
        {
            self.pending_space = true;
        }
    }

    fn append_amll_fragment(&mut self, fragment: &str, depth: usize) {
        if fragment.is_empty() {
            return;
        }
        if self.pending_space {
            self.pending_space = false;
            if !fragment.starts_with(char::is_whitespace)
                && !self.text.is_empty()
                && !self.text.ends_with(char::is_whitespace)
            {
                if self.text_utf16_len + 1 > MAX_LINE_UTF16_UNITS {
                    self.words_valid = false;
                    return;
                }
                let old_len = self.text.len();
                self.text.push(' ');
                self.text_utf16_len += 1;
                for frame in &mut self.frames[self.cue_depth + 1..depth] {
                    if frame.offset == old_len {
                        frame.offset += 1;
                    }
                }
            }
        }
        let add_len = utf16_unit_len(fragment);
        if self.text_utf16_len + add_len > MAX_LINE_UTF16_UNITS {
            self.words_valid = false;
            return;
        }
        self.text_utf16_len += add_len;
        self.text.push_str(fragment);
    }
}

fn trim_text_and_words<'a>(
    text: &'a str,
    words: &[ParsedLyricWord],
    words_valid: bool,
) -> (&'a str, Vec<ParsedLyricWord>) {
    let lead = text.len() - text.trim_start().len();
    let trimmed = text.trim();
    if !words_valid || trimmed.is_empty() || words.is_empty() {
        return (trimmed, Vec::new());
    }
    if lead == 0 && trimmed.len() == text.len() {
        return (trimmed, words.to_vec());
    }
    let max_len = trimmed.len();
    let mut adjusted = Vec::with_capacity(words.len());
    for &w in words {
        let start = (w.utf8_offset as usize).saturating_sub(lead);
        let end = ((w.utf8_offset as usize).saturating_add(w.utf8_len as usize))
            .saturating_sub(lead)
            .min(max_len);
        if end > start && trimmed.is_char_boundary(start) && trimmed.is_char_boundary(end) {
            adjusted.push(ParsedLyricWord {
                start_ticks: w.start_ticks,
                end_ticks: w.end_ticks,
                utf8_offset: u32::try_from(start).unwrap_or(u32::MAX),
                utf8_len: u32::try_from(end - start).unwrap_or(u32::MAX),
            });
        }
    }
    (trimmed, adjusted)
}

fn parse_xml(xml: &str, mode: XmlMode, output: &mut ParsedLyrics) -> Result<(), VnCoreError> {
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut state = XmlParseState::new(mode);
    let mut buf = Vec::with_capacity(4096);

    loop {
        buf.clear();
        let ev = reader
            .read_event_into(&mut buf)
            .map_err(|e| VnCoreError::Failure(format!("XML parse error: {e}")))?;
        if !dispatch_xml_event(&reader, ev, &mut state, output)? {
            break;
        }
    }
    Ok(())
}

fn dispatch_xml_event(
    reader: &NsReader<&[u8]>,
    ev: Event<'_>,
    state: &mut XmlParseState,
    output: &mut ParsedLyrics,
) -> Result<bool, VnCoreError> {
    match ev {
        Event::Eof => {
            if state.nesting != 0 {
                return Err(VnCoreError::Failure("unclosed XML element".to_owned()));
            }
            return Ok(false);
        }
        Event::DocType(_) => {
            return Err(VnCoreError::Failure("DTD processing prohibited".to_owned()));
        }
        Event::Start(e) => open_xml_tag((reader, &e), XmlTagKind::Start, state, output)?,
        Event::Empty(e) => open_xml_tag((reader, &e), XmlTagKind::Empty, state, output)?,
        Event::End(_) => {
            if state.nesting == 0 {
                return Err(VnCoreError::Failure(
                    "unexpected XML end element".to_owned(),
                ));
            }
            state.nesting -= 1;
            let depth = state.nesting;
            state.close_depth(depth, output);
        }
        Event::Text(e) => dispatch_text_event(e.decode(), state)?,
        Event::CData(e) => dispatch_text_event(e.decode(), state)?,
        Event::GeneralRef(e) => {
            dispatch_entity_ref(e.decode(), state)?;
        }
        _ => {}
    }
    Ok(true)
}

fn dispatch_entity_ref(
    decoded: Result<std::borrow::Cow<'_, str>, quick_xml::encoding::EncodingError>,
    state: &mut XmlParseState,
) -> Result<(), VnCoreError> {
    let entity = decoded.map_err(|err| VnCoreError::Failure(format!("XML entity error: {err}")))?;
    if let Some(ch) = resolve_xml_entity(&entity) {
        let mut tmp = [0u8; 4];
        state.push_cue_text(ch.encode_utf8(&mut tmp), state.nesting);
    }
    Ok(())
}

fn dispatch_text_event(
    decoded: Result<std::borrow::Cow<'_, str>, quick_xml::encoding::EncodingError>,
    state: &mut XmlParseState,
) -> Result<(), VnCoreError> {
    let text = decoded.map_err(|err| VnCoreError::Failure(format!("XML text error: {err}")))?;
    state.push_cue_text(&text, state.nesting);
    Ok(())
}

fn open_xml_tag(
    reader_and_start: (&NsReader<&[u8]>, &BytesStart<'_>),
    tag_kind: XmlTagKind,
    state: &mut XmlParseState,
    output: &mut ParsedLyrics,
) -> Result<(), VnCoreError> {
    let (reader, e) = reader_and_start;
    let depth = state.nesting;
    if depth >= state.frames.len() {
        return Err(VnCoreError::Failure("XML nesting exceeds 64".to_owned()));
    }
    if tag_kind == XmlTagKind::Start {
        state.nesting += 1;
    }
    let (ns_res, _) = reader.resolver().resolve_element(e.name());
    let ctx = XmlElementCtx {
        resolver: reader.resolver(),
        ns_res: &ns_res,
        e,
        depth,
        tag_kind,
    };
    handle_xml_element(ctx, state, output)
}

fn resolve_xml_entity(entity: &str) -> Option<char> {
    if let Some(predef) = resolve_predefined_entity(entity) {
        return predef.chars().next();
    }
    entity.strip_prefix('#').and_then(decode_numeric_entity)
}

#[derive(Clone, Copy)]
struct XmlElementCtx<'a> {
    resolver: &'a NamespaceResolver,
    ns_res: &'a ResolveResult<'a>,
    e: &'a BytesStart<'a>,
    depth: usize,
    tag_kind: XmlTagKind,
}

#[derive(Clone, Copy)]
enum XmlElementRole {
    Body,
    Cue,
    Plain,
}

fn handle_xml_element(
    ctx: XmlElementCtx<'_>,
    state: &mut XmlParseState,
    output: &mut ParsedLyrics,
) -> Result<(), VnCoreError> {
    let amll = state.mode == XmlMode::Amll;
    let is_unbound = matches!(ctx.ns_res, ResolveResult::Unbound);
    let is_ttml =
        is_unbound || matches!(ctx.ns_res, ResolveResult::Bound(ns) if ns.as_ref() == NS_TTML);
    let name = ctx.e.local_name();
    let tag = name.as_ref();
    if ctx.depth == 0 {
        state.root_valid = !amll || (is_ttml && tag == b"tt");
    }
    let span = amll && is_ttml && tag == b"span";
    let role = if amll && state.root_valid && ctx.depth == 1 && is_ttml && tag == b"body" {
        XmlElementRole::Body
    } else if !state.in_cue
        && ((amll && state.in_body && is_ttml && tag == b"p")
            || (!amll && is_unbound && matches!(tag, b"p" | b"text")))
    {
        XmlElementRole::Cue
    } else {
        XmlElementRole::Plain
    };
    let mut frame = XmlFrame {
        content: state.in_cue && ctx.depth > 0 && state.frames[ctx.depth - 1].content && span,
        preserve: ctx.depth > 0 && state.frames[ctx.depth - 1].preserve,
        span,
        offset: state.text.len(),
        words_idx: state.words.len(),
        ..XmlFrame::default()
    };
    let summary = parse_xml_attributes(ctx.resolver, ctx.e, state.mode, &mut frame)?;
    apply_xml_element_state(state, &mut frame, ctx.depth, (role, summary));
    state.frames[ctx.depth] = frame;
    if ctx.tag_kind == XmlTagKind::Empty {
        state.close_depth(ctx.depth, output);
    }
    Ok(())
}

fn apply_xml_element_state(
    state: &mut XmlParseState,
    frame: &mut XmlFrame,
    depth: usize,
    role_and_summary: (XmlElementRole, XmlAttrSummary),
) {
    let (role, summary) = role_and_summary;
    if !frame.has_end && summary.has_dur {
        frame.has_end = true;
        if frame.begin_valid && summary.dur_valid {
            let computed = frame.begin.saturating_add(summary.dur);
            if computed <= MAX_TICKS {
                (frame.end_valid, frame.end) = (true, computed);
            }
        }
    }
    if summary.suppressed {
        frame.content = false;
    }
    match role {
        XmlElementRole::Body => {
            state.in_body = true;
            state.body_depth = depth;
        }
        XmlElementRole::Cue => open_xml_cue_frame(state, frame, depth, summary),
        XmlElementRole::Plain => {}
    }
}

fn open_xml_cue_frame(
    state: &mut XmlParseState,
    frame: &mut XmlFrame,
    depth: usize,
    summary: XmlAttrSummary,
) {
    let valid = if state.mode == XmlMode::Amll {
        frame.begin_valid && frame.end_valid && frame.end > frame.begin
    } else if summary.has_ms || summary.has_seconds {
        clamp_youtube_xml_timestamp(summary.ms, summary.sec, !summary.has_ms)
            .inspect(|&ticks| frame.begin = ticks)
            .is_some()
    } else {
        false
    };
    if valid {
        state.in_cue = true;
        state.cue_depth = depth;
        state.line_begin = frame.begin;
        state.line_end = frame.end;
        state.text.clear();
        state.text_utf16_len = 0;
        state.words.clear();
        state.words_valid = true;
        state.pending_space = false;
        frame.content = true;
    }
}

#[allow(
    clippy::struct_excessive_bools,
    reason = "Compact summary of per-element XML attribute flags"
)]
#[derive(Clone, Copy, Default)]
struct XmlAttrSummary {
    suppressed: bool,
    has_dur: bool,
    dur_valid: bool,
    has_ms: bool,
    has_seconds: bool,
    dur: i64,
    ms: i64,
    sec: f64,
}

fn parse_xml_attributes(
    resolver: &NamespaceResolver,
    e: &BytesStart<'_>,
    mode: XmlMode,
    frame: &mut XmlFrame,
) -> Result<XmlAttrSummary, VnCoreError> {
    let mut summary = XmlAttrSummary::default();
    for attr_res in e.attributes() {
        let attr =
            attr_res.map_err(|err| VnCoreError::Failure(format!("XML attr error: {err}")))?;
        let (ns_res, local_name) = resolver.resolve_attribute(attr.key);
        let value = attr
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|err| VnCoreError::Failure(format!("XML attr value error: {err}")))?;
        apply_xml_attr(
            (ns_res, local_name.as_ref()),
            &value,
            mode,
            (frame, &mut summary),
        );
    }
    Ok(summary)
}

fn apply_xml_attr(
    ns_and_name: (ResolveResult<'_>, &[u8]),
    value: &str,
    mode: XmlMode,
    targets: (&mut XmlFrame, &mut XmlAttrSummary),
) {
    let (ns_res, name) = ns_and_name;
    let (frame, summary) = targets;
    match (ns_res, name) {
        (ResolveResult::Unbound, b"begin") => {
            frame.has_begin = true;
            if let Some(t) = parse_ttml_clock_time(value) {
                (frame.begin_valid, frame.begin) = (true, t);
            }
        }
        (ResolveResult::Unbound, b"end") => {
            frame.has_end = true;
            if let Some(t) = parse_ttml_clock_time(value) {
                (frame.end_valid, frame.end) = (true, t);
            }
        }
        (ResolveResult::Unbound, b"dur") => {
            summary.has_dur = true;
            if let Some(d) = parse_ttml_clock_time(value) {
                (summary.dur_valid, summary.dur) = (true, d);
            }
        }
        (ResolveResult::Bound(ns), b"space") if ns.as_ref() == NS_XML && value == "preserve" => {
            frame.preserve = true;
        }
        (ns_res, b"role")
            if matches!(&ns_res, ResolveResult::Bound(ns) if ns.as_ref() == NS_TTML_META)
                || matches!(&ns_res, ResolveResult::Unknown(p) if p == b"ttm") =>
        {
            summary.suppressed = matches!(value, "x-translation" | "x-roman" | "x-bg");
        }
        (ResolveResult::Unbound, b"t" | b"start") if mode == XmlMode::Youtube => {
            apply_youtube_attr(name, value, summary);
        }
        _ => {}
    }
}

fn apply_youtube_attr(name: &[u8], value: &str, summary: &mut XmlAttrSummary) {
    let trimmed = value.trim();
    if name == b"t"
        && let Ok(parsed) = trimmed.strip_prefix('+').unwrap_or(trimmed).parse()
    {
        (summary.ms, summary.has_ms) = (parsed, true);
    } else if name == b"start"
        && let Ok(parsed) = trimmed.parse::<f64>()
        && parsed.is_finite()
    {
        (summary.sec, summary.has_seconds) = (parsed, true);
    }
}

fn parse_ttml_clock_time(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let seconds = if let Some(s) = parse_ttml_metric_time(trimmed) {
        s
    } else {
        parse_ttml_colon_time(trimmed.strip_suffix('s').unwrap_or(trimmed))?
    };
    if !seconds.is_finite() || !(0.0..=86_400.0).contains(&seconds) {
        return None;
    }
    #[allow(
        clippy::cast_possible_truncation,
        reason = "seconds is finite and in [0, 86400]"
    )]
    Some((seconds * TICKS_PER_SEC).round() as i64)
}

fn parse_ttml_metric_time(trimmed: &str) -> Option<f64> {
    if let Some(ms) = trimmed.strip_suffix("ms") {
        return parse_clock_segment(ms, true, 86_400_000.0).map(|v| v / 1000.0);
    }
    if let Some(m) = trimmed.strip_suffix('m') {
        return parse_clock_segment(m, true, 1_440.0).map(|v| v * 60.0);
    }
    if let Some(h) = trimmed.strip_suffix('h') {
        return parse_clock_segment(h, true, 24.0).map(|v| v * 3600.0);
    }
    None
}

fn parse_ttml_colon_time(input: &str) -> Option<f64> {
    if input.is_empty() {
        return None;
    }
    let mut parts = [""; 4];
    let mut count = 0usize;
    for part in input.split(':') {
        if count == 4 {
            return None;
        }
        parts[count] = part;
        count += 1;
    }
    match count {
        1 => parse_clock_segment(parts[0], true, 86_400.0),
        2 => {
            let m = parse_clock_segment(parts[0], false, 1_440.0)?;
            let s = parse_clock_segment(parts[1], true, 60.0)?;
            (s < 60.0).then_some(m * 60.0 + s)
        }
        3 => {
            let h = parse_clock_segment(parts[0], false, 24.0)?;
            let m = parse_clock_segment(parts[1], false, 60.0)?;
            let s = parse_clock_segment(parts[2], true, 60.0)?;
            (m < 60.0 && s < 60.0).then_some(h * 3600.0 + m * 60.0 + s)
        }
        4 => {
            let h = parse_clock_segment(parts[0], false, 24.0)?;
            let m = parse_clock_segment(parts[1], false, 60.0)?;
            let s = parse_clock_segment(parts[2], false, 60.0)?;
            let f = parse_clock_segment(parts[3], false, 30.0)?;
            (m < 60.0 && s < 60.0 && f < 30.0).then_some(h * 3600.0 + m * 60.0 + s + f / 30.0)
        }
        _ => None,
    }
}

fn parse_clock_segment(part: &str, allow_fraction: bool, max_val: f64) -> Option<f64> {
    let mut number = 0.0f64;
    let mut scale = 1.0f64;
    let mut dot = false;
    let mut digit = false;
    for b in part.bytes() {
        if b == b'.' && !dot && allow_fraction {
            dot = true;
            continue;
        }
        if !b.is_ascii_digit() {
            return None;
        }
        digit = true;
        let d = f64::from(b - b'0');
        if dot {
            scale *= 10.0;
            number += d / scale;
        } else {
            number = number * 10.0 + d;
        }
        if number > max_val {
            return None;
        }
    }
    if digit { Some(number) } else { None }
}

/// Clamps raw `YouTube` XML/`JSON3` timestamp (in ms or seconds) to safe `.NET` ticks.
#[must_use]
pub fn clamp_youtube_xml_timestamp(
    raw_ms: i64,
    raw_seconds: f64,
    use_seconds: bool,
) -> Option<i64> {
    const MAX_CLAMP_TICKS: i64 = 9_223_372_036_854_770_000;
    const MIN_CLAMP_TICKS: i64 = -9_223_372_036_854_770_000;
    const MAX_CLAMP_F64: f64 = 9_223_372_036_854_770_000.0;
    const MIN_CLAMP_F64: f64 = -9_223_372_036_854_770_000.0;
    if use_seconds {
        if !raw_seconds.is_finite() {
            return None;
        }
        let scaled = raw_seconds * TICKS_PER_SEC;
        if scaled >= MAX_CLAMP_F64 {
            return Some(MAX_CLAMP_TICKS);
        }
        if scaled <= MIN_CLAMP_F64 {
            return Some(MIN_CLAMP_TICKS);
        }
        #[allow(
            clippy::cast_possible_truncation,
            reason = "scaled is finite and clamped within MIN/MAX_CLAMP_F64"
        )]
        return Some(scaled.round() as i64);
    }
    let max_ms = MAX_CLAMP_TICKS / TICKS_PER_MS;
    let min_ms = MIN_CLAMP_TICKS / TICKS_PER_MS;
    Some(raw_ms.clamp(min_ms, max_ms) * TICKS_PER_MS)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn html_entities_preserve_unicode_at_the_scan_limit() {
        for padding in 0..12 {
            for suffix in ["é", "ệ", "🎵", "\u{2003}"] {
                let text = format!("&amp;{}{} lyrics", " ".repeat(padding), suffix);
                assert_eq!(decode_html_entities(&text), text.replacen("&amp;", "&", 1));
                let literal = format!("&{}{} lyrics", "a".repeat(padding), suffix);
                assert_eq!(decode_html_entities(&literal), literal);
            }
        }
        assert_eq!(decode_html_entities("&"), "&");
    }

    #[test]
    fn final_lrc_timestamp_ends_the_last_word_without_creating_an_empty_word() {
        let (text, words) = parse_enhanced(10_000_000, "<00:01.00>Đêm <00:02.00>東京<00:03.00>");
        assert_eq!(text, "Đêm 東京");
        assert_eq!(words.len(), 2);
        assert_eq!(words[1].utf8_offset, 6);
        assert_eq!(words[1].utf8_len, 6);
        assert_eq!(words[1].end_ticks, 30_000_000);
    }

    #[test]
    fn lrc_enhanced_ttml_timed_json_and_errors_behave_deterministically() {
        let parsed_lrc = parse_lyrics(
            b"[00:12.50]Second\n[00:01.00]<00:01.00>Hello <00:01.50>world",
            false,
            LyricFormatKind::Lrc,
        )
        .unwrap();
        assert_eq!(parsed_lrc.lines.len(), 2);
        assert_eq!(parsed_lrc.line_text(&parsed_lrc.lines[0]), "Hello world");
        assert_eq!(parsed_lrc.line_words(&parsed_lrc.lines[0]).len(), 2);
        assert_eq!(parsed_lrc.line_text(&parsed_lrc.lines[1]), "Second");

        let ttml = br#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><body><div><p begin="00:01.500" end="00:04.000"><span begin="00:01.500" end="00:02.500">Hello </span><span begin="00:02.500" end="00:04.000">world</span><span ttm:role="x-translation">Ignored</span></p></div></body></tt>"#;
        let parsed_ttml = parse_lyrics(ttml, false, LyricFormatKind::Ttml).unwrap();
        assert_eq!(parsed_ttml.lines.len(), 1);
        assert_eq!(parsed_ttml.line_text(&parsed_ttml.lines[0]), "Hello world");
        assert_eq!(parsed_ttml.line_words(&parsed_ttml.lines[0]).len(), 2);

        assert!(parse_lyrics(b"<tt><body><p>unclosed", false, LyricFormatKind::Ttml).is_err());

        let (plain, words) = parse_enhanced(20_000_000, "Plain text");
        assert_eq!(plain, "Plain text");
        assert_eq!(words, []);
    }

    #[test]
    fn lrc_whole_seconds_match_zero_fraction_without_accepting_malformed_times() {
        for (whole, fractional) in [
            ("[00:01]lyrics", "[00:01.00]lyrics"),
            ("[02:35]line", "[02:35.000]line"),
        ] {
            assert_eq!(
                parse_lyrics(whole.as_bytes(), false, LyricFormatKind::Lrc).unwrap(),
                parse_lyrics(fractional.as_bytes(), false, LyricFormatKind::Lrc).unwrap()
            );
        }
        assert_eq!(parse_lrc_timestamp("00:01"), Some(10_000_000));
        for malformed in ["00:", "00:01.", "00:one", "00.01:02", ":01"] {
            assert_eq!(parse_lrc_timestamp(malformed), None);
        }
    }

    fn miri_safe_proptest_config() -> ProptestConfig {
        #[cfg(miri)]
        {
            ProptestConfig {
                cases: 8,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }
        #[cfg(not(miri))]
        {
            ProptestConfig::default()
        }
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn lyric_parsers_never_panic_on_arbitrary_input(
            bytes in prop::collection::vec(any::<u8>(), 0..512),
            kind in 0i32..=8i32,
        ) {
            if let Ok(fmt) = LyricFormatKind::try_from(kind) {
                let _ = parse_lyrics(&bytes, false, fmt);
            }
        }

        #[test]
        fn enhanced_lrc_parser_preserves_utf8_word_bounds(raw in ".*") {
            let (text, words) = parse_enhanced(0, &raw);
            for w in words {
                let start = w.utf8_offset as usize;
                let end = start + w.utf8_len as usize;
                prop_assert!(end <= text.len());
                prop_assert!(text.is_char_boundary(start));
                prop_assert!(text.is_char_boundary(end));
            }
        }
    }

    #[test]
    fn compute_word_ticks_saturates_without_i32_wraparound() {
        let (start, end) = compute_word_ticks(0, i32::MAX - 5, 100, false);
        assert_eq!(start, i64::from(i32::MAX - 5) * TICKS_PER_MS);
        assert!(end > start);
    }

    #[test]
    fn timed_word_body_enforces_exact_utf16_unit_limit_including_surrogates() {
        let exact_ascii = format!("[1000,500](1000,500){}", "a".repeat(MAX_LINE_UTF16_UNITS));
        let parsed =
            parse_lyrics(exact_ascii.as_bytes(), false, LyricFormatKind::NetEaseYrc).unwrap();
        assert_eq!(parsed.lines.len(), 1);
        assert_eq!(
            parsed.line_text(&parsed.lines[0]).len(),
            MAX_LINE_UTF16_UNITS
        );

        // Surrogate pair '🎵' takes 2 UTF-16 code units; 4094 + 2 = 4096 fits, +1 overflows.
        let exact_surrogate = format!(
            "[1000,500](1000,500){}🎵",
            "a".repeat(MAX_LINE_UTF16_UNITS - 2)
        );
        let ok = parse_lyrics(
            exact_surrogate.as_bytes(),
            false,
            LyricFormatKind::NetEaseYrc,
        )
        .unwrap();
        assert_eq!(ok.lines.len(), 1);

        let over_surrogate = format!(
            "[1000,500](1000,500){}🎵",
            "a".repeat(MAX_LINE_UTF16_UNITS - 1)
        );
        let rejected = parse_lyrics(
            over_surrogate.as_bytes(),
            false,
            LyricFormatKind::NetEaseYrc,
        )
        .unwrap();
        assert_eq!(rejected.lines, [] as [ParsedLyricLine; 0]);
    }

    #[test]
    fn enhanced_lrc_handles_consecutive_tags_leading_text_rounding_and_backfill() {
        let src = b"[00:01.00]Hello <00:01.50><00:01.60>world\n[00:03.00]<00:02.99>Hi <00:03.50>there <00:03.49>now";
        let parsed = parse_lyrics(src, false, LyricFormatKind::Lrc).unwrap();
        assert_eq!(parsed.lines.len(), 2);

        let w0 = parsed.line_words(&parsed.lines[0]);
        assert_eq!(parsed.line_text(&parsed.lines[0]), "Hello world");
        assert_eq!(w0.len(), 2);
        assert_eq!(
            (w0[0].start_ticks, w0[0].end_ticks),
            (10_000_000, 15_000_000)
        );
        assert_eq!(
            (w0[1].start_ticks, w0[1].end_ticks),
            (16_000_000, 29_900_000)
        );

        assert_eq!(parsed.lines[1].start_ticks, 29_900_000);
        let w1 = parsed.line_words(&parsed.lines[1]);
        assert_eq!(w1.len(), 3);
        assert_eq!(w1[0].start_ticks, 29_900_000);
        assert_eq!(w1[2].start_ticks, 35_000_000);
        assert_eq!(w1[2].end_ticks, 40_000_000);
    }

    #[test]
    fn lrc_expands_multi_timestamp_lines_and_yrc_tolerates_rounding() {
        assert_eq!(
            try_parse_lrc_line("[00:10.00][00:40.00]Chorus"),
            Some((100_000_000, 20, 6))
        );
        let lrc = parse_lyrics(
            b"[00:10.00][00:40.00]Chorus\n[00:20.00]Verse",
            false,
            LyricFormatKind::Lrc,
        )
        .unwrap();
        assert_eq!(lrc.lines.len(), 3);
        assert_eq!(lrc.lines[0].start_ticks, 100_000_000);
        assert_eq!(lrc.lines[1].start_ticks, 200_000_000);
        assert_eq!(lrc.lines[2].start_ticks, 400_000_000);
        assert_eq!(lrc.line_text(&lrc.lines[2]), "Chorus");

        let yrc = parse_lyrics(
            b"[10000,3000](9990,500)Hello (10480,500)world (10470,400)now",
            false,
            LyricFormatKind::NetEaseYrc,
        )
        .unwrap();
        assert_eq!(yrc.lines[0].start_ticks, 99_900_000);
        let words = yrc.line_words(&yrc.lines[0]);
        assert_eq!(words.len(), 3);
        assert_eq!(words[2].start_ticks, 104_800_000);
        assert_eq!(words[2].end_ticks, 108_700_000);
    }

    #[test]
    fn ttml_preserves_pretty_spacing_overshoots_and_xbg_trim() {
        let xml = br#"<tt><body><div>
            <p begin="00:10.000" end="00:14.000">
              <span begin="00:09.999" end="00:12.000">Hello</span>
              <span begin="00:12.000" end="00:14.005">world</span>
            </p>
            <p xml:space="preserve" begin="00:15.000" end="00:18.000">
              <span begin="00:15.000" end="00:16.500">Clean </span><span ttm:role="x-bg">(bg)</span>
            </p>
        </div></body></tt>"#;
        let parsed = parse_lyrics(xml, false, LyricFormatKind::Ttml).unwrap();
        assert_eq!(parsed.lines.len(), 2);
        assert_eq!(parsed.line_text(&parsed.lines[0]), "Hello world");
        assert_eq!(parsed.lines[0].start_ticks, 99_990_000);
        let w0 = parsed.line_words(&parsed.lines[0]);
        assert_eq!((w0[0].utf8_offset, w0[0].utf8_len), (0, 5));
        assert_eq!((w0[1].utf8_offset, w0[1].utf8_len), (6, 5));
        assert_eq!(w0[1].end_ticks, 140_050_000);

        assert_eq!(parsed.line_text(&parsed.lines[1]), "Clean");
        let w1 = parsed.line_words(&parsed.lines[1]);
        assert_eq!(w1.len(), 1);
        assert_eq!((w1[0].utf8_offset, w1[0].utf8_len), (0, 5));
    }

    #[test]
    fn ttml_supports_dur_and_extended_clock_formats() {
        let xml = br#"<tt><body><div>
            <p begin=" 1500ms " dur="2.5s"><span dur="800ms" begin="1500ms">Fast</span></p>
        </div></body></tt>"#;
        let parsed = parse_lyrics(xml, false, LyricFormatKind::Ttml).unwrap();
        assert_eq!(parsed.lines.len(), 1);
        assert_eq!(parsed.lines[0].start_ticks, 15_000_000);
        let w = parsed.line_words(&parsed.lines[0]);
        assert_eq!((w[0].start_ticks, w[0].end_ticks), (15_000_000, 23_000_000));

        assert_eq!(parse_ttml_clock_time(" 1500ms "), Some(15_000_000));
        assert_eq!(parse_ttml_clock_time("1.5m"), Some(900_000_000));
        assert_eq!(parse_ttml_clock_time("0.5h"), Some(18_000_000_000));
        assert_eq!(parse_ttml_clock_time("65:12.500"), Some(39_125_000_000));
        assert_eq!(parse_ttml_clock_time("00:01:02:15"), Some(625_000_000));
    }
}
