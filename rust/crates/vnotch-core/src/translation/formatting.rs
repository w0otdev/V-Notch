//! Paragraph block formatting and selection input sanitization/token-fitting.

use crate::error::TranslationError;

use super::structured::is_only_icons;
use super::unicode::{equals_ascii_icase, is_unicode_whitespace, trim_unicode};

/// Maximum UTF-16 / character budget for a single selection input.
pub const MAX_INPUT_CHARACTERS: usize = 2000;

const fn is_line_break(ch: char) -> bool {
    matches!(
        ch,
        '\r' | '\n' | '\u{000C}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
    )
}

fn try_get_opening_fence(trimmed: &str) -> Option<(char, usize)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let len = trimmed.bytes().take_while(|&b| b == first as u8).count();
    if len < 3 {
        return None;
    }
    if first == '`' && trimmed[len..].contains('`') {
        return None;
    }
    Some((first, len))
}

fn is_closing_fence(trimmed: &str, fence_char: char, min_len: usize) -> bool {
    if trimmed.len() < min_len {
        return false;
    }
    let len = trimmed
        .bytes()
        .take_while(|&b| b == fence_char as u8)
        .count();
    if len < min_len {
        return false;
    }
    trimmed[len..]
        .chars()
        .all(|c| is_unicode_whitespace(c) || c.is_whitespace())
}

fn is_list_item(trimmed: &str) -> bool {
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2
        && matches!(bytes[0], b'-' | b'*' | b'+')
        && matches!(bytes[1], b' ' | b'\t')
    {
        return true;
    }
    let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    digits > 0
        && digits + 1 < bytes.len()
        && matches!(bytes[digits], b'.' | b')')
        && matches!(bytes[digits + 1], b' ' | b'\t')
}

fn classify_block_line(trimmed: &str) -> u8 {
    if trimmed.starts_with('|') {
        1
    } else if is_list_item(trimmed) {
        2
    } else if trimmed.starts_with('>') {
        3
    } else {
        0
    }
}

fn push_block(out: &mut String, current_block: &mut Vec<&str>) {
    if current_block.is_empty() {
        return;
    }
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    for (idx, line) in current_block.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(line);
    }
    current_block.clear();
}

struct LineSplitter<'a> {
    rest: &'a str,
    more: bool,
}

impl<'a> Iterator for LineSplitter<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        if !self.more {
            return None;
        }
        if let Some((idx, ch)) = find_next_line_break(self.rest) {
            let line = &self.rest[..idx];
            let mut skip = idx + ch.len_utf8();
            if ch == '\r' && self.rest.as_bytes().get(skip) == Some(&b'\n') {
                skip += 1;
            }
            self.rest = &self.rest[skip..];
            self.more = true;
            Some(line)
        } else {
            let line = self.rest;
            self.rest = "";
            self.more = false;
            Some(line)
        }
    }
}

fn find_next_line_break(s: &str) -> Option<(usize, char)> {
    let bytes = s.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if matches!(b, b'\r' | b'\n' | 0x0C) {
            return Some((idx, char::from(b)));
        }
        if b >= 0x80 {
            return s[idx..]
                .char_indices()
                .find(|&(_, c)| is_line_break(c))
                .map(|(rel, c)| (idx + rel, c));
        }
    }
    None
}

struct FormatState<'a> {
    out: String,
    current_block: Vec<&'a str>,
    active_fence: Option<(char, usize)>,
    last_kind: u8,
}

impl<'a> FormatState<'a> {
    fn step(&mut self, raw_line: &'a str) {
        let trimmed = trim_unicode(raw_line);
        if let Some((fence_char, fence_len)) = self.active_fence {
            self.current_block.push(raw_line);
            if is_closing_fence(trimmed, fence_char, fence_len) {
                push_block(&mut self.out, &mut self.current_block);
                self.active_fence = None;
            }
            return;
        }
        if let Some(fence) = try_get_opening_fence(trimmed) {
            push_block(&mut self.out, &mut self.current_block);
            self.last_kind = 0;
            self.active_fence = Some(fence);
            self.current_block.push(raw_line);
            return;
        }
        if trimmed.is_empty() {
            push_block(&mut self.out, &mut self.current_block);
            self.last_kind = 0;
            return;
        }
        self.step_block_or_plain(raw_line, trimmed);
    }

    fn step_block_or_plain(&mut self, raw_line: &'a str, trimmed: &str) {
        let kind = classify_block_line(trimmed);
        if kind != 0 {
            if self.last_kind != 0 && self.last_kind != kind {
                push_block(&mut self.out, &mut self.current_block);
            }
            self.last_kind = kind;
            self.current_block.push(raw_line);
        } else {
            push_block(&mut self.out, &mut self.current_block);
            self.last_kind = 0;
            if !self.out.is_empty() {
                self.out.push_str("\n\n");
            }
            self.out.push_str(raw_line);
        }
    }
}

/// Normalizes line breaks and groups fenced code blocks, tables, lists, and blockquotes.
#[must_use]
pub fn format_text(text: &str) -> String {
    let mut state = FormatState {
        out: String::with_capacity(text.len() + 16),
        current_block: Vec::with_capacity(8),
        active_fence: None,
        last_kind: 0,
    };
    let lines = LineSplitter {
        rest: text,
        more: true,
    };
    for raw_line in lines {
        state.step(raw_line);
    }
    push_block(&mut state.out, &mut state.current_block);
    state.out
}

/// Removes NUL (`\0`) and object-replacement (`\u{FFFC}`) characters from `text`.
#[must_use]
pub fn sanitize_input(text: &str) -> String {
    if !text.contains(['\0', '\u{FFFC}']) {
        return text.to_owned();
    }
    text.chars()
        .filter(|&c| c != '\0' && c != '\u{FFFC}')
        .collect()
}

/// Returns `true` if `text` matches one of the 6 QWERTY keyboard-mash sequences.
#[must_use]
pub fn is_keyboard_mash(text: &str) -> bool {
    const MASHES: [&str; 6] = [
        "qwertyuiop",
        "asdfghjkl",
        "zxcvbnm",
        "poiuytrewq",
        "lkjhgfdsa",
        "mnbvcxz",
    ];
    let trimmed = trim_unicode(text);
    if trimmed.len() < 7 || trimmed.len() > 10 || !trimmed.is_ascii() {
        return false;
    }
    MASHES.iter().any(|m| equals_ascii_icase(trimmed, m))
}

/// Truncates `text` to at most `utf16_limit` UTF-16 code units without splitting surrogate/combining sequences.
#[must_use]
pub fn prefix_within_utf16_limit(text: &str, utf16_limit: usize) -> &str {
    let total_u16: usize = text.chars().map(char::len_utf16).sum();
    if total_u16 <= utf16_limit {
        return text;
    }
    let mut end_byte = 0;
    let mut used_u16 = 0;
    let mut iter = text.char_indices().peekable();
    while let Some((byte_idx, ch)) = iter.next() {
        let mut cluster_u16 = ch.len_utf16();
        let mut cluster_end = byte_idx + ch.len_utf8();
        while let Some(&(next_byte, next_ch)) = iter.peek() {
            if crate::settings::unicode_tables::is_combining_mark(next_ch)
                || next_ch == '\u{200D}'
                || next_ch == '\u{FE0F}'
            {
                cluster_u16 += next_ch.len_utf16();
                cluster_end = next_byte + next_ch.len_utf8();
                iter.next();
            } else {
                break;
            }
        }
        if used_u16 + cluster_u16 > utf16_limit {
            break;
        }
        used_u16 += cluster_u16;
        end_byte = cluster_end;
    }
    &text[..end_byte]
}

fn is_symbol_char(ch: char) -> bool {
    matches!(
        ch,
        '$' | '+'
            | '<'
            | '='
            | '>'
            | '^'
            | '`'
            | '|'
            | '~'
            | '\u{00A2}'..='\u{00A6}'
            | '\u{00A9}'
            | '\u{00AC}'
            | '\u{00AE}'
            | '\u{00B0}'..='\u{00B1}'
            | '\u{00D7}'
            | '\u{00F7}'
            | '\u{20A0}'..='\u{20CF}'
            | '\u{2190}'..='\u{2BFF}'
            | '\u{1F000}'..='\u{1FAFF}'
    )
}

/// Validates and prepares raw selection text for translation (`TranslationInput.Prepare`).
///
/// # Errors
/// Returns [`TranslationError::ModelInvalid`] for empty or invalid/keyboard-mash selections.
pub fn prepare_input(text: &str) -> Result<String, TranslationError> {
    let sanitized = sanitize_input(text);
    let prefix = prefix_within_utf16_limit(&sanitized, MAX_INPUT_CHARACTERS);
    if trim_unicode(prefix).is_empty() {
        return Err(TranslationError::ModelInvalid(
            "translation.noSelection".to_owned(),
        ));
    }
    let has_content = prefix
        .chars()
        .any(|c| c.is_alphanumeric() || is_symbol_char(c))
        || is_only_icons(prefix);
    if !has_content || is_keyboard_mash(trim_unicode(prefix)) {
        return Err(TranslationError::ModelInvalid(
            "translation.invalidSelection".to_owned(),
        ));
    }
    Ok(prefix.to_owned())
}

/// Binary-searches `text` at character boundaries to fit within `token_limit` (`FitTokensWithCount`).
///
/// # Errors
/// Returns an error from `prepare_input` or `count_tokens` if the fitted prefix is invalid.
pub fn fit_tokens_with_count<F>(
    text: &str,
    token_limit: usize,
    mut count_tokens: F,
) -> Result<(String, usize), TranslationError>
where
    F: FnMut(&str) -> Result<usize, TranslationError>,
{
    let tokens = count_tokens(text)?;
    if tokens <= token_limit {
        return Ok((text.to_owned(), tokens));
    }
    let boundaries: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    if boundaries.is_empty() {
        return Err(TranslationError::ModelInvalid(
            "translation.noSelection".to_owned(),
        ));
    }
    let mut low = 0usize;
    let mut high = boundaries.len();
    let mut low_tokens = 0usize;
    while low + 1 < high {
        let mid = usize::midpoint(low, high);
        let mid_tokens = count_tokens(&text[..boundaries[mid]])?;
        if mid_tokens <= token_limit {
            low = mid;
            low_tokens = mid_tokens;
        } else {
            high = mid;
        }
    }
    let prefix = &text[..boundaries[low]];
    let prepared = prepare_input(prefix)?;
    let final_tokens = if prepared == prefix {
        low_tokens
    } else {
        count_tokens(&prepared)?
    };
    Ok((prepared, final_tokens))
}
