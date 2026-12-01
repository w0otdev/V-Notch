//! High-throughput UTF-8 secret scrubber matching V-Notch's 14 redaction rules.

use std::borrow::Cow;
use std::sync::OnceLock;

use aho_corasick::packed::{Config as PackedConfig, MatchKind as PackedMatchKind, Searcher};
use aho_corasick::{AhoCorasick, MatchKind};
use memchr::memchr3;

use super::keyword_trie::{SESSION_EXACT_TRIE, SESSION_SUFFIX_TRIE};

const REDACTED: &str = "[REDACTED]";
const KEY_LOOKBACK_LIMIT: usize = 128;
const AUTH_LOOKBACK_LIMIT: usize = 32;
const PEM_HEADER_WINDOW: usize = 64;
const SPARSE_FAST_THRESHOLD: usize = 4096;
const MAX_PACKED_FALSE_ANCHORS: u8 = 4;
const TRIGGER_ANCHORS: &[&str] = &["=", ":", ".", "-", "_", "I", "B", "b"];
const AC_PATTERNS: &[&str] = &[
    "Bea", "bea", "BEa", "bEa", "BeA", "beA", "BEA", "bEA", "Bas", "bas", "BAs", "bAs", "BaS",
    "baS", "BAS", "bAS", "---", "sk-", "sk_", "rk_", "ghp", "gho", "ghu", "ghs", "ghr", "git",
    "AKI", "ASI", "AIz", "oxb", "oxp", "oxa", "oxr", "oxs",
];

static PACKED_PREFILTER: OnceLock<Option<Searcher>> = OnceLock::new();
static AC_PREFILTER: OnceLock<Option<AhoCorasick>> = OnceLock::new();

fn packed_prefilter() -> Option<&'static Searcher> {
    PACKED_PREFILTER
        .get_or_init(|| {
            PackedConfig::new()
                .match_kind(PackedMatchKind::LeftmostFirst)
                .builder()
                .extend(TRIGGER_ANCHORS)
                .build()
        })
        .as_ref()
}

fn ac_prefilter() -> Option<&'static AhoCorasick> {
    AC_PREFILTER
        .get_or_init(|| {
            AhoCorasick::builder()
                .match_kind(MatchKind::LeftmostFirst)
                .build(AC_PATTERNS)
                .ok()
        })
        .as_ref()
}

const ASCII_WS: [bool; 256] = {
    let mut t = [false; 256];
    t[b' ' as usize] = true;
    t[b'\t' as usize] = true;
    t[b'\n' as usize] = true;
    t[b'\x0B' as usize] = true;
    t[b'\x0C' as usize] = true;
    t[b'\r' as usize] = true;
    t
};

const ASCII_HSPACE: [bool; 256] = {
    let mut t = [false; 256];
    t[b' ' as usize] = true;
    t[b'\t' as usize] = true;
    t[b'\x0B' as usize] = true;
    t[b'\x0C' as usize] = true;
    t
};

const ASCII_FIELD_BYTE: [bool; 256] = {
    let mut t = [false; 256];
    let mut i = 0u8;
    loop {
        if i.is_ascii_alphanumeric() || matches!(i, b'_' | b'-' | b'.') {
            t[i as usize] = true;
        }
        if i == 255 {
            break;
        }
        i += 1;
    }
    t
};

const ASCII_TOKEN_BOUNDARY: [bool; 256] = {
    let mut t = ASCII_WS;
    t[b'&' as usize] = true;
    t[b',' as usize] = true;
    t[b';' as usize] = true;
    t[b'"' as usize] = true;
    t[b'\'' as usize] = true;
    t[b'}' as usize] = true;
    t[b']' as usize] = true;
    t[b')' as usize] = true;
    t[b'>' as usize] = true;
    t
};

const ASCII_TOKEN_FAST_STOP: [bool; 256] = {
    let mut t = ASCII_TOKEN_BOUNDARY;
    let mut i = 0x80usize;
    while i < 256 {
        t[i] = true;
        i += 1;
    }
    t
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum SecretKind {
    Token,
    Password,
    JsonValue,
}

#[derive(Clone, Copy)]
struct SecretSpan {
    value_start: usize,
    kind: SecretKind,
    value_end: Option<usize>,
}

#[inline]
const fn earliest_pos(a: Option<usize>, b: Option<usize>) -> Option<usize> {
    match (a, b) {
        (Some(x), Some(y)) => Some(if x < y { x } else { y }),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

struct ScrubCursor {
    cursor: usize,
    index: usize,
    changed: bool,
}

/// Streams redacted segments of `input` to `emit`, returning `true` if any secret was redacted.
///
/// When no secret is present, `emit` is never called and `false` is returned with zero allocation.
#[inline]
pub fn scrub_chunks<F: FnMut(&str)>(input: &str, mut emit: F) -> bool {
    if input.is_empty() {
        return false;
    }
    let mut state = ScrubCursor {
        cursor: 0,
        index: 0,
        changed: false,
    };
    if input.len() >= SPARSE_FAST_THRESHOLD
        && let Some(searcher) = packed_prefilter()
    {
        if let Some(resume_at) = run_packed_phase(input, searcher, &mut state, &mut emit) {
            state.index = resume_at;
            return finish_delim_ac(input, state, &mut emit);
        }
    } else {
        return finish_delim_ac(input, state, &mut emit);
    }

    if state.changed && state.cursor < input.len() {
        emit(&input[state.cursor..]);
    }
    state.changed
}

#[inline]
fn run_packed_phase(
    input: &str,
    searcher: &Searcher,
    state: &mut ScrubCursor,
    emit: &mut impl FnMut(&str),
) -> Option<usize> {
    let bytes = input.as_bytes();
    let mut false_anchors = 0u8;
    while state.index < bytes.len() {
        let m = searcher.find(&bytes[state.index..])?;
        let trigger = state.index + m.start();
        if let Some(next_cursor) = try_match_and_emit_packed(input, trigger, state.cursor, emit) {
            state.changed = true;
            state.cursor = next_cursor;
            state.index = next_cursor;
            continue;
        }
        if matches!(bytes[trigger], b'-' | b'_' | b'I' | b'B' | b'b') {
            false_anchors += 1;
            if false_anchors >= MAX_PACKED_FALSE_ANCHORS {
                let mut resume = trigger.saturating_sub(6).max(state.cursor);
                while !input.is_char_boundary(resume) {
                    resume -= 1;
                }
                return Some(resume);
            }
        }
        state.index = trigger + 1;
    }
    None
}

#[inline]
fn finish_delim_ac(input: &str, mut state: ScrubCursor, emit: &mut impl FnMut(&str)) -> bool {
    let bytes = input.as_bytes();
    let ac = ac_prefilter();
    let next_delim = if state.index < bytes.len() {
        memchr3(b'=', b':', b'.', &bytes[state.index..]).map(|o| state.index + o)
    } else {
        None
    };
    let next_ac = if state.index < bytes.len() {
        ac.and_then(|e| e.find(&bytes[state.index..]))
            .map(|m| state.index + m.start())
    } else {
        None
    };
    if let Some(first_ac) = next_ac {
        finish_delim_with_ac(input, &mut state, (next_delim, first_ac, ac), emit);
    } else {
        finish_delim_only(input, &mut state, next_delim, emit);
    }
    if state.changed && state.cursor < input.len() {
        emit(&input[state.cursor..]);
    }
    state.changed
}

#[inline]
fn finish_delim_only(
    input: &str,
    state: &mut ScrubCursor,
    mut next_delim: Option<usize>,
    emit: &mut impl FnMut(&str),
) {
    let bytes = input.as_bytes();
    while let Some(trigger) = next_delim {
        if let Some(next_cursor) = try_match_and_emit_delim_only(input, trigger, state.cursor, emit)
        {
            state.changed = true;
            state.cursor = next_cursor;
            state.index = next_cursor;
        } else {
            state.index = trigger + 1;
        }
        if state.index >= bytes.len() {
            break;
        }
        next_delim = memchr3(b'=', b':', b'.', &bytes[state.index..]).map(|o| state.index + o);
    }
}

#[inline]
fn finish_delim_with_ac(
    input: &str,
    state: &mut ScrubCursor,
    ac_state: (Option<usize>, usize, Option<&AhoCorasick>),
    emit: &mut impl FnMut(&str),
) {
    let bytes = input.as_bytes();
    let (mut next_delim, first_ac, ac) = ac_state;
    let mut next_ac = Some(first_ac);
    while let Some(trigger) = earliest_pos(next_delim, next_ac) {
        if let Some(next_cursor) = try_match_and_emit_delim_ac(input, trigger, state.cursor, emit) {
            state.changed = true;
            state.cursor = next_cursor;
            state.index = next_cursor;
        } else {
            state.index = trigger + 1;
        }
        if state.index >= bytes.len() {
            break;
        }
        if matches!(next_delim, Some(pos) if pos < state.index) {
            next_delim = memchr3(b'=', b':', b'.', &bytes[state.index..]).map(|o| state.index + o);
        }
        if matches!(next_ac, Some(pos) if pos < state.index) {
            next_ac = ac
                .and_then(|e| e.find(&bytes[state.index..]))
                .map(|m| state.index + m.start());
        }
    }
}

#[inline]
fn try_match_and_emit_delim_only(
    input: &str,
    trigger: usize,
    cursor: usize,
    emit: &mut impl FnMut(&str),
) -> Option<usize> {
    let bytes = input.as_bytes();
    match bytes[trigger] {
        b'=' => try_scrub_eq_field(input, trigger, cursor, emit),
        b':' => try_read_field(input, trigger, cursor)
            .or_else(|| try_read_standalone_token(input, trigger, cursor))
            .map(|span| emit_redacted(input, cursor, span, emit)),
        b'.' => try_read_jwt(bytes, trigger, cursor)
            .map(|span| emit_redacted(input, cursor, span, emit)),
        _ => None,
    }
}

/// Appends the scrubbed version of `input` into `out` when secrets are found, returning `true` if modified.
///
/// When `false` is returned, `out` is untouched.
pub fn scrub_into(input: &str, out: &mut String) -> bool {
    let mut reserved = false;
    scrub_chunks(input, |chunk| {
        if !reserved {
            reserved = true;
            out.reserve(input.len());
        }
        out.push_str(chunk);
    })
}

/// Redacts sensitive credentials, tokens, keys, and PEM private keys from `input`.
///
/// Returns `Cow::Borrowed(input)` with zero allocation when no secret is present.
#[must_use]
pub fn scrub(input: &str) -> Cow<'_, str> {
    let mut output = String::new();
    if scrub_into(input, &mut output) {
        Cow::Owned(output)
    } else {
        Cow::Borrowed(input)
    }
}

#[inline]
fn try_match_and_emit_packed(
    input: &str,
    trigger: usize,
    cursor: usize,
    emit: &mut impl FnMut(&str),
) -> Option<usize> {
    let bytes = input.as_bytes();
    match bytes[trigger] {
        b'=' => try_scrub_eq_field(input, trigger, cursor, emit),
        b':' => try_read_field(input, trigger, cursor)
            .or_else(|| try_read_standalone_token(input, trigger, cursor))
            .map(|span| emit_redacted(input, cursor, span, emit)),
        b'.' => try_read_jwt(bytes, trigger, cursor)
            .map(|span| emit_redacted(input, cursor, span, emit)),
        b'B' | b'b' => try_read_authentication(input, trigger)
            .map(|span| emit_redacted(input, cursor, span, emit)),
        b'-' => try_read_pem_private_key(input, trigger)
            .or_else(|| try_read_dash_token(input, trigger, cursor))
            .map(|span| emit_redacted(input, cursor, span, emit)),
        b'_' => try_read_underscore_token(input, trigger, cursor)
            .map(|span| emit_redacted(input, cursor, span, emit)),
        b'I' => try_read_a_prefix_at_i(input, trigger, cursor)
            .map(|span| emit_redacted(input, cursor, span, emit)),
        _ => None,
    }
}

#[inline]
fn try_match_and_emit_delim_ac(
    input: &str,
    trigger: usize,
    cursor: usize,
    emit: &mut impl FnMut(&str),
) -> Option<usize> {
    let bytes = input.as_bytes();
    match bytes[trigger] {
        b'=' => try_scrub_eq_field(input, trigger, cursor, emit),
        b':' => try_read_field(input, trigger, cursor)
            .or_else(|| try_read_standalone_token(input, trigger, cursor))
            .map(|span| emit_redacted(input, cursor, span, emit)),
        b'.' => try_read_jwt(bytes, trigger, cursor)
            .map(|span| emit_redacted(input, cursor, span, emit)),
        b'B' | b'b' => try_read_authentication(input, trigger)
            .map(|span| emit_redacted(input, cursor, span, emit)),
        b'o' if trigger > cursor && bytes[trigger - 1] == b'x' => {
            try_read_standalone_token(input, trigger - 1, cursor)
                .map(|span| emit_redacted(input, cursor, span, emit))
        }
        _ => try_read_standalone_token(input, trigger, cursor)
            .map(|span| emit_redacted(input, cursor, span, emit)),
    }
}

fn try_read_dash_token(input: &str, trigger: usize, cursor: usize) -> Option<SecretSpan> {
    let bytes = input.as_bytes();
    if trigger >= cursor + 2 && &bytes[trigger - 2..trigger] == b"sk" {
        return try_read_standalone_token(input, trigger - 2, cursor);
    }
    if trigger >= cursor + 4 && &bytes[trigger - 4..trigger - 1] == b"xox" {
        return try_read_standalone_token(input, trigger - 4, cursor);
    }
    None
}

fn try_read_underscore_token(input: &str, trigger: usize, cursor: usize) -> Option<SecretSpan> {
    let bytes = input.as_bytes();
    if trigger >= cursor + 6
        && &bytes[trigger - 6..=trigger] == b"github_"
        && let Some(span) = try_read_standalone_token(input, trigger - 6, cursor)
    {
        return Some(span);
    }
    if trigger >= cursor + 3
        && bytes[trigger - 3] == b'g'
        && let Some(span) = try_read_standalone_token(input, trigger - 3, cursor)
    {
        return Some(span);
    }
    if trigger >= cursor + 2 && matches!(bytes[trigger - 2], b's' | b'r') {
        return try_read_standalone_token(input, trigger - 2, cursor);
    }
    None
}

fn try_read_a_prefix_at_i(input: &str, trigger: usize, cursor: usize) -> Option<SecretSpan> {
    let bytes = input.as_bytes();
    if trigger >= cursor + 2
        && bytes[trigger - 2] == b'A'
        && let Some(span) = match_a_prefix(input, bytes, trigger - 2)
    {
        return Some(span);
    }
    if trigger > cursor && bytes[trigger - 1] == b'A' {
        return match_a_prefix(input, bytes, trigger - 1);
    }
    None
}

#[inline]
const fn is_unicode_whitespace(ch: char) -> bool {
    if ch.is_ascii() {
        return matches!(ch, ' ' | '\t'..='\r');
    }
    matches!(
        ch as u32,
        0x0085 | 0x00A0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000
    )
}

#[inline]
const fn is_horizontal_space(ch: char) -> bool {
    is_unicode_whitespace(ch) && ch != '\r' && ch != '\n'
}

#[inline]
fn is_letter_or_digit(ch: char) -> bool {
    if ch.is_ascii() {
        return ch.is_ascii_alphanumeric();
    }
    ch.is_alphanumeric()
}

#[inline]
fn is_field_char(ch: char) -> bool {
    is_letter_or_digit(ch) || matches!(ch, '_' | '-' | '.')
}

#[inline]
const fn is_token_boundary(ch: char) -> bool {
    is_unicode_whitespace(ch) || matches!(ch, '&' | ',' | ';' | '"' | '\'' | '}' | ']' | ')' | '>')
}

#[inline]
fn prev_char(s: &str, pos: usize) -> Option<(usize, char)> {
    if pos == 0 {
        return None;
    }
    let bytes = s.as_bytes();
    let prev_b = bytes[pos - 1];
    if prev_b < 0x80 {
        return Some((pos - 1, prev_b as char));
    }
    let mut start = pos - 1;
    while start > 0 && (bytes[start] & 0xC0) == 0x80 {
        start -= 1;
    }
    s[start..pos].chars().next().map(|ch| (start, ch))
}

#[inline]
fn next_char(s: &str, pos: usize) -> Option<(char, usize)> {
    let bytes = s.as_bytes();
    if pos >= bytes.len() {
        return None;
    }
    let b = bytes[pos];
    if b < 0x80 {
        return Some((b as char, pos + 1));
    }
    s[pos..].chars().next().map(|ch| (ch, pos + ch.len_utf8()))
}

#[inline]
fn skip_horizontal_space(s: &str, mut pos: usize) -> usize {
    let bytes = s.as_bytes();
    while pos < bytes.len() {
        let b = bytes[pos];
        if b < 0x80 {
            if !ASCII_HSPACE[b as usize] {
                break;
            }
            pos += 1;
        } else if let Some((ch, next)) = next_char(s, pos)
            && is_horizontal_space(ch)
        {
            pos = next;
        } else {
            break;
        }
    }
    pos
}

#[inline]
fn skip_unicode_whitespace(s: &str, mut pos: usize) -> usize {
    let bytes = s.as_bytes();
    while pos < bytes.len() {
        let b = bytes[pos];
        if b < 0x80 {
            if !ASCII_WS[b as usize] {
                break;
            }
            pos += 1;
        } else if let Some((ch, next)) = next_char(s, pos)
            && is_unicode_whitespace(ch)
        {
            pos = next;
        } else {
            break;
        }
    }
    pos
}

#[inline]
fn is_word_start(input: &str, index: usize) -> bool {
    match prev_char(input, index) {
        None => true,
        Some((_, prev)) => !(is_letter_or_digit(prev) || prev == '_'),
    }
}

#[inline]
fn is_escaped_quote(bytes: &[u8], index: usize) -> bool {
    let mut backslashes = 0usize;
    let mut pos = index;
    while pos > 0 && bytes[pos - 1] == b'\\' {
        pos -= 1;
        backslashes += 1;
    }
    (backslashes & 1) != 0
}

fn try_decode_field_name(key: &str, tail: &mut [u8; 128]) -> Option<(usize, bool)> {
    let mut ring = [0u8; 128];
    let mut out_len = 0usize;
    let mut chars = key.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            let mapped = decode_json_escape(&mut chars)?;
            ring[out_len & 127] = mapped;
            out_len += 1;
        } else {
            let mapped = u8::try_from(ch as u32)
                .ok()
                .filter(u8::is_ascii)
                .unwrap_or(0xFF);
            ring[out_len & 127] = mapped;
            out_len += 1;
            if ch.len_utf16() == 2 {
                ring[out_len & 127] = 0xFF;
                out_len += 1;
            }
        }
    }
    let count = out_len.min(128);
    for (i, slot) in tail.iter_mut().take(count).enumerate() {
        *slot = ring[(out_len - count + i) & 127];
    }
    Some((count, out_len <= KEY_LOOKBACK_LIMIT))
}

fn decode_json_escape(chars: &mut std::str::Chars<'_>) -> Option<u8> {
    let esc = chars.next()?;
    if esc == 'u' {
        let code = parse_hex4(chars)?;
        return Some(u8::try_from(code).ok().filter(u8::is_ascii).unwrap_or(0xFF));
    }
    match esc {
        '"' => Some(b'"'),
        '\\' => Some(b'\\'),
        '/' => Some(b'/'),
        'b' => Some(b'\x08'),
        'f' => Some(b'\x0C'),
        'n' => Some(b'\n'),
        'r' => Some(b'\r'),
        't' => Some(b'\t'),
        _ => None,
    }
}

fn parse_hex4(chars: &mut std::str::Chars<'_>) -> Option<u16> {
    let mut val = 0u16;
    for _ in 0..4 {
        let digit = u16::try_from(chars.next()?.to_digit(16)?).ok()?;
        val = (val << 4) | digit;
    }
    Some(val)
}

#[inline]
fn eq_ascii_word4(slice: &[u8], lower: [u8; 4]) -> bool {
    (u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]) | 0x2020_2020)
        == u32::from_le_bytes(lower)
}

#[inline]
fn has_field_name_suffix(key: &[u8], suffix: &[u8], complete_name: bool) -> bool {
    if key.len() < suffix.len() || !key[key.len() - suffix.len()..].eq_ignore_ascii_case(suffix) {
        return false;
    }
    if key.len() == suffix.len() {
        return complete_name;
    }
    let prefix_len = key.len() - suffix.len();
    let sep = key[prefix_len - 1];
    if matches!(sep, b'_' | b'-' | b'.' | b'/' | b':') {
        return true;
    }
    key[prefix_len].is_ascii_uppercase()
}

#[inline]
fn is_api_key_prefix(prefix: &[u8]) -> bool {
    let plen = prefix.len();
    if plen >= 3
        && (prefix[plen - 3] | 0x20) == b'a'
        && (prefix[plen - 2] | 0x20) == b'p'
        && (prefix[plen - 1] | 0x20) == b'i'
    {
        return true;
    }
    if plen >= 6 {
        let t = &prefix[plen - 6..];
        if (eq_ascii_word4(t, *b"secr") && (t[4] | 0x20) == b'e' && (t[5] | 0x20) == b't')
            || (eq_ascii_word4(t, *b"acce") && (t[4] | 0x20) == b's' && (t[5] | 0x20) == b's')
        {
            return true;
        }
    }
    plen >= 7 && {
        let t = &prefix[plen - 7..];
        eq_ascii_word4(t, *b"priv")
            && (t[4] | 0x20) == b'a'
            && (t[5] | 0x20) == b't'
            && (t[6] | 0x20) == b'e'
    }
}

#[inline]
fn is_api_key_field(key: &[u8]) -> bool {
    let len = key.len();
    if len < 6
        || (key[len - 3] | 0x20) != b'k'
        || (key[len - 2] | 0x20) != b'e'
        || (key[len - 1] | 0x20) != b'y'
    {
        return false;
    }
    let mut prefix_len = len - 3;
    if matches!(key[prefix_len - 1], b'_' | b'-') {
        prefix_len -= 1;
    }
    is_api_key_prefix(&key[..prefix_len])
}

#[inline]
fn is_session_field(key: &[u8], complete_name: bool) -> bool {
    if complete_name && SESSION_EXACT_TRIE.contains(key) {
        return true;
    }
    SESSION_SUFFIX_TRIE.matches_suffix(key, |len| {
        has_field_name_suffix(key, &key[key.len() - len..], complete_name)
    })
}

struct FieldKeyBounds {
    start: usize,
    end: usize,
    quote: Option<u8>,
    complete_name: bool,
}

#[inline]
fn read_field_key_bounds(input: &str, delimiter: usize, cursor: usize) -> Option<FieldKeyBounds> {
    let bytes = input.as_bytes();
    let end = trim_back_whitespace(input, delimiter, cursor);
    let quote = (end > cursor
        && matches!(bytes[end - 1], b'"' | b'\'')
        && !is_escaped_quote(bytes, end - 1))
    .then(|| bytes[end - 1]);
    let key_end = end - usize::from(quote.is_some());

    if let Some(q) = quote {
        let mut key_start = key_end;
        while key_start > cursor {
            key_start -= 1;
            if bytes[key_start] == q && !is_escaped_quote(bytes, key_start) {
                return Some(FieldKeyBounds {
                    start: key_start + 1,
                    end: key_end,
                    quote: Some(q),
                    complete_name: true,
                });
            }
        }
        return None;
    }

    let (key_start, has_more) = scan_back_field_chars(input, key_end, cursor, KEY_LOOKBACK_LIMIT);
    Some(FieldKeyBounds {
        start: key_start,
        end: key_end,
        quote: None,
        complete_name: !has_more,
    })
}

#[inline]
fn trim_back_whitespace(input: &str, mut end: usize, min_pos: usize) -> usize {
    let bytes = input.as_bytes();
    while end > min_pos && ASCII_WS[bytes[end - 1] as usize] {
        end -= 1;
    }
    if end > min_pos && bytes[end - 1] >= 0x80 {
        return trim_back_whitespace_unicode(input, end, min_pos);
    }
    end
}

#[cold]
fn trim_back_whitespace_unicode(input: &str, mut end: usize, min_pos: usize) -> usize {
    let bytes = input.as_bytes();
    while end > min_pos {
        let prev_b = bytes[end - 1];
        if prev_b < 0x80 {
            if !ASCII_WS[prev_b as usize] {
                break;
            }
            end -= 1;
        } else if let Some((prev_pos, ch)) = prev_char(input, end)
            && prev_pos >= min_pos
            && is_unicode_whitespace(ch)
        {
            end = prev_pos;
        } else {
            break;
        }
    }
    end
}

#[inline]
fn scan_back_field_chars(input: &str, end: usize, min_pos: usize, limit: usize) -> (usize, bool) {
    let bytes = input.as_bytes();
    let ascii_min = min_pos.max(end.saturating_sub(limit));
    let mut start = end;
    while start >= ascii_min + 4 {
        if !ASCII_FIELD_BYTE[bytes[start - 1] as usize] {
            break;
        }
        if !ASCII_FIELD_BYTE[bytes[start - 2] as usize] {
            start -= 1;
            break;
        }
        if !ASCII_FIELD_BYTE[bytes[start - 3] as usize] {
            start -= 2;
            break;
        }
        if !ASCII_FIELD_BYTE[bytes[start - 4] as usize] {
            start -= 3;
            break;
        }
        start -= 4;
    }
    while start > ascii_min && ASCII_FIELD_BYTE[bytes[start - 1] as usize] {
        start -= 1;
    }
    if start > min_pos && bytes[start - 1] >= 0x80 {
        return scan_back_field_chars_unicode(input, start, end, (min_pos, limit));
    }
    let has_more = start == ascii_min
        && ascii_min > min_pos
        && prev_char(input, start).is_some_and(|(_, ch)| is_field_char(ch));
    (start, has_more)
}

#[cold]
fn scan_back_field_chars_unicode(
    input: &str,
    mut start: usize,
    end: usize,
    bounds: (usize, usize),
) -> (usize, bool) {
    let (min_pos, limit) = bounds;
    let bytes = input.as_bytes();
    let mut utf16_len = end - start;
    while start > min_pos && utf16_len < limit {
        let prev_b = bytes[start - 1];
        if ASCII_FIELD_BYTE[prev_b as usize] {
            start -= 1;
            utf16_len += 1;
        } else if prev_b >= 0x80
            && let Some((prev_pos, ch)) = prev_char(input, start)
            && prev_pos >= min_pos
            && is_field_char(ch)
        {
            utf16_len += ch.len_utf16();
            start = prev_pos;
        } else {
            break;
        }
    }
    let has_more = utf16_len >= limit
        && start > min_pos
        && prev_char(input, start).is_some_and(|(_, ch)| is_field_char(ch));
    (start, has_more)
}

#[inline]
fn classify_d_suffix(key_bytes: &[u8], complete_name: bool) -> Option<bool> {
    let len = key_bytes.len();
    match key_bytes[len - 2] | 0x20 {
        b'r' => (len >= 8
            && eq_ascii_word4(&key_bytes[len - 8..], *b"pass")
            && eq_ascii_word4(&key_bytes[len - 4..], *b"word"))
        .then_some(true),
        b'w' => ((len >= 6
            && eq_ascii_word4(&key_bytes[len - 6..], *b"pass")
            && (key_bytes[len - 2] | 0x20) == b'w')
            || has_field_name_suffix(key_bytes, b"pwd", complete_name))
        .then_some(true),
        b'i' => is_session_field(key_bytes, complete_name).then_some(false),
        _ => None,
    }
}

#[inline]
fn classify_sensitive_bytes(
    bytes: &[u8],
    key_bytes: &[u8],
    key_start: usize,
    complete_name: bool,
) -> Option<bool> {
    let len = key_bytes.len();
    if len < 3 {
        return None;
    }
    match key_bytes[len - 1] | 0x20 {
        b'y' => (is_api_key_field(key_bytes)
            || (complete_name
                && len == 3
                && key_start > 0
                && matches!(bytes[key_start - 1], b'?' | b'&')
                && (key_bytes[0] | 0x20) == b'k'
                && (key_bytes[1] | 0x20) == b'e'))
            .then_some(false),
        b'd' => classify_d_suffix(key_bytes, complete_name),
        b'e' => {
            (len >= 10 && key_bytes[len - 10..].eq_ignore_ascii_case(b"passphrase")).then_some(true)
        }
        b'n' => (len >= 5
            && matches!(key_bytes[len - 2] | 0x20, b'e' | b'o')
            && is_session_field(key_bytes, complete_name))
        .then_some(false),
        b't' => (len >= 6
            && (key_bytes[len - 2] | 0x20) == b'e'
            && is_session_field(key_bytes, complete_name))
        .then_some(false),
        b'c' => {
            (complete_name && len == 5 && key_bytes.eq_ignore_ascii_case(b"sp_dc")).then_some(false)
        }
        b's' => {
            (complete_name && len == 19 && key_bytes.eq_ignore_ascii_case(b".AspNetCore.Cookies"))
                .then_some(false)
        }
        _ => None,
    }
}

#[cold]
fn try_read_escaped_json_field(
    input: &str,
    delimiter: usize,
    mut bounds: FieldKeyBounds,
) -> Option<SecretSpan> {
    let mut decoded = [0u8; 128];
    let raw_key = &input[bounds.start..bounds.end];
    let (dec_len, complete) = try_decode_field_name(raw_key, &mut decoded)?;
    bounds.complete_name = complete;
    let password = classify_sensitive_bytes(
        input.as_bytes(),
        &decoded[..dec_len],
        bounds.start,
        bounds.complete_name,
    )?;
    Some(build_field_span(input, delimiter, &bounds, password))
}

#[inline]
fn build_field_span(
    input: &str,
    delimiter: usize,
    bounds: &FieldKeyBounds,
    password: bool,
) -> SecretSpan {
    let bytes = input.as_bytes();
    let value_start = skip_horizontal_space(input, delimiter + 1);
    let is_json = bounds.quote == Some(b'"')
        && bytes[delimiter] == b':'
        && bounds.start > 0
        && bytes[bounds.start - 1] == b'"';
    let kind = if is_json {
        SecretKind::JsonValue
    } else if password {
        SecretKind::Password
    } else {
        SecretKind::Token
    };
    SecretSpan {
        value_start,
        kind,
        value_end: None,
    }
}

#[cold]
fn clamp_utf16_tail(input: &str, bounds: &mut FieldKeyBounds) -> usize {
    let bytes = input.as_bytes();
    let mut pos = bounds.end;
    let mut units = 0usize;
    while pos > bounds.start && units < KEY_LOOKBACK_LIMIT {
        if bytes[pos - 1] < 0x80 {
            pos -= 1;
            units += 1;
        } else if let Some((prev_pos, ch)) = prev_char(input, pos)
            && prev_pos >= bounds.start
            && units + ch.len_utf16() <= KEY_LOOKBACK_LIMIT
        {
            units += ch.len_utf16();
            pos = prev_pos;
        } else {
            break;
        }
    }
    if pos > bounds.start {
        bounds.complete_name = false;
    }
    pos
}

#[inline]
fn try_read_field(input: &str, delimiter: usize, cursor: usize) -> Option<SecretSpan> {
    let bytes = input.as_bytes();
    let delim = bytes[delimiter];
    if delim != b':' && delim != b'=' {
        return None;
    }
    let mut bounds = read_field_key_bounds(input, delimiter, cursor)?;
    let raw_bytes = &bytes[bounds.start..bounds.end];
    if bounds.quote == Some(b'"') && raw_bytes.contains(&b'\\') {
        return try_read_escaped_json_field(input, delimiter, bounds);
    }
    let key_bytes = if raw_bytes.len() <= KEY_LOOKBACK_LIMIT {
        raw_bytes
    } else {
        let clamped_start = clamp_utf16_tail(input, &mut bounds);
        &bytes[clamped_start..bounds.end]
    };
    let password = classify_sensitive_bytes(bytes, key_bytes, bounds.start, bounds.complete_name)?;
    Some(build_field_span(input, delimiter, &bounds, password))
}

#[inline]
fn try_scrub_eq_field(
    input: &str,
    delimiter: usize,
    cursor: usize,
    emit: &mut impl FnMut(&str),
) -> Option<usize> {
    let bytes = input.as_bytes();
    if delimiter > cursor && ASCII_FIELD_BYTE[bytes[delimiter - 1] as usize] {
        let (key_start, has_more) =
            scan_back_field_chars(input, delimiter, cursor, KEY_LOOKBACK_LIMIT);
        let password =
            classify_sensitive_bytes(bytes, &bytes[key_start..delimiter], key_start, !has_more)?;
        let mut value = delimiter + 1;
        if value < bytes.len() && (ASCII_HSPACE[bytes[value] as usize] || bytes[value] >= 0x80) {
            value = skip_horizontal_space(input, value);
        }
        let value = value.max(cursor);
        if value > cursor {
            emit(&input[cursor..value]);
        }
        if value < bytes.len() && matches!(bytes[value], b'"' | b'\'') {
            let quote = bytes[value];
            let quote_slice = &input[value..=value];
            let end = scan_quoted_end(bytes, value, quote);
            emit(quote_slice);
            emit(REDACTED);
            emit(quote_slice);
            return Some(end);
        }
        let kind = if password {
            SecretKind::Password
        } else {
            SecretKind::Token
        };
        return Some(emit_unquoted_redacted(input, value, kind, emit));
    }
    try_read_field(input, delimiter, cursor).map(|span| emit_redacted(input, cursor, span, emit))
}

fn is_authorization_header(input: &str, index: usize) -> bool {
    let bytes = input.as_bytes();
    let end = trim_back_horizontal_and_quote(input, index);
    if end == 0 || !matches!(bytes[end - 1], b':' | b'=') {
        return false;
    }
    let key_end = trim_back_horizontal_and_quote(input, end - 1);
    let (begin, has_more) = scan_back_field_chars(input, key_end, 0, AUTH_LOOKBACK_LIMIT);
    if has_more {
        return false;
    }
    let key = &bytes[begin..key_end];
    key.eq_ignore_ascii_case(b"Authorization") || key.eq_ignore_ascii_case(b"Proxy-Authorization")
}

fn trim_back_horizontal_and_quote(input: &str, mut end: usize) -> usize {
    let bytes = input.as_bytes();
    while let Some((prev_pos, ch)) = prev_char(input, end) {
        if !is_horizontal_space(ch) {
            break;
        }
        end = prev_pos;
    }
    if end > 0 && matches!(bytes[end - 1], b'"' | b'\'') {
        end -= 1;
    }
    while let Some((prev_pos, ch)) = prev_char(input, end) {
        if !is_horizontal_space(ch) {
            break;
        }
        end = prev_pos;
    }
    end
}

fn basic_has_credential_separator(mut text: &[u8]) -> bool {
    if matches!(text.first(), Some(b'"' | b'\'')) {
        text = &text[1..];
    }
    let mut buffer = 0u32;
    let mut bits = 0i32;
    for &b in text {
        let val = match b {
            b'A'..=b'Z' => u32::from(b - b'A'),
            b'a'..=b'z' => u32::from(b - b'a' + 26),
            b'0'..=b'9' => u32::from(b - b'0' + 52),
            b'+' => 62,
            b'/' => 63,
            _ => return false,
        };
        buffer = (buffer << 6) | val;
        bits += 6;
        if bits < 8 {
            continue;
        }
        bits -= 8;
        if ((buffer >> bits) & 0xFF) as u8 == b':' {
            return true;
        }
    }
    false
}

fn try_read_authentication(input: &str, index: usize) -> Option<SecretSpan> {
    let bytes = input.as_bytes();
    let ch = bytes[index];
    if !matches!(ch, b'B' | b'b') || !is_word_start(input, index) {
        return None;
    }
    let rest = &bytes[index..];
    let prefix_len = if rest.len() >= 6 && rest[..6].eq_ignore_ascii_case(b"Bearer") {
        6
    } else if rest.len() >= 5 && rest[..5].eq_ignore_ascii_case(b"Basic") {
        5
    } else {
        return None;
    };
    let (after_ch, _) = next_char(input, index + prefix_len)?;
    if !is_horizontal_space(after_ch) {
        return None;
    }
    let value_start = skip_horizontal_space(input, index + prefix_len);
    if prefix_len == 5
        && !is_authorization_header(input, index)
        && !basic_has_credential_separator(&bytes[value_start..])
    {
        return None;
    }
    Some(SecretSpan {
        value_start,
        kind: SecretKind::Token,
        value_end: None,
    })
}

#[inline]
const fn has_token_alphabet(text: &[u8], minimum: usize, encrypted: bool) -> bool {
    if text.len() < minimum {
        return false;
    }
    let mut i = 0;
    while i < minimum {
        let c = text[i];
        let ok = c.is_ascii_alphanumeric()
            || if encrypted {
                matches!(c, b'+' | b'/' | b'=')
            } else {
                matches!(c, b'_' | b'-')
            };
        if !ok {
            return false;
        }
        i += 1;
    }
    true
}

#[inline]
const fn is_alnum_dash_under(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn has_aws_access_key_body(text: &[u8]) -> bool {
    if text.len() < 20 {
        return false;
    }
    let body_ok = text[4..20]
        .iter()
        .all(|&b| b.is_ascii_uppercase() || b.is_ascii_digit());
    body_ok && (text.len() == 20 || !is_alnum_dash_under(text[20]))
}

fn pem_header_end_offset(text: &str) -> Option<usize> {
    let after_begin = text.strip_prefix("-----BEGIN ")?;
    let header_end = utf16_window_bytes(after_begin, PEM_HEADER_WINDOW);
    let header_window = &after_begin[..header_end];
    let close_dashes = header_window.find("-----")?;
    let label = &header_window[..close_dashes];
    if label.contains(['\r', '\n']) || !label.contains("PRIVATE KEY") {
        return None;
    }
    Some(11 + close_dashes + 5)
}

fn utf16_window_bytes(s: &str, max_units: usize) -> usize {
    let mut bytes = 0usize;
    let mut units = 0usize;
    for ch in s.chars() {
        if units + ch.len_utf16() > max_units {
            break;
        }
        units += ch.len_utf16();
        bytes += ch.len_utf8();
    }
    bytes
}

fn try_read_pem_private_key(input: &str, index: usize) -> Option<SecretSpan> {
    let body_offset = pem_header_end_offset(&input[index..])?;
    let mut end = index + body_offset;
    let bytes = input.as_bytes();
    while end < bytes.len() && !matches!(bytes[end], b'"' | b'\'') {
        if bytes[end] == b'-' && input[end..].starts_with("-----END ") {
            let after_end = &input[end + 9..];
            let end_win = utf16_window_bytes(after_end, PEM_HEADER_WINDOW);
            if let Some(end_close) = after_end[..end_win].find("-----") {
                end = end + 9 + end_close + 5;
                break;
            }
        }
        end += 1;
    }
    Some(SecretSpan {
        value_start: index,
        kind: SecretKind::Token,
        value_end: Some(end),
    })
}

fn base64url_starts_with_json_object(encoded: &[u8]) -> bool {
    let mut buffer = 0u32;
    let mut bits = 0i32;
    for &c in encoded {
        let val = match c {
            b'A'..=b'Z' => u32::from(c - b'A'),
            b'a'..=b'z' => u32::from(c - b'a' + 26),
            b'0'..=b'9' => u32::from(c - b'0' + 52),
            b'-' => 62,
            _ => 63,
        };
        buffer = (buffer << 6) | val;
        bits += 6;
        if bits < 8 {
            continue;
        }
        bits -= 8;
        let decoded = ((buffer >> bits) & 0xFF) as u8;
        if !matches!(decoded, 9 | 10 | 13 | 32) {
            return decoded == b'{';
        }
    }
    false
}

fn try_read_jwt(bytes: &[u8], separator: usize, cursor: usize) -> Option<SecretSpan> {
    let mut header = separator;
    while header > cursor && is_alnum_dash_under(bytes[header - 1]) {
        header -= 1;
    }
    if header == separator || !base64url_starts_with_json_object(&bytes[header..separator]) {
        return None;
    }
    let mut end = separator + 1;
    let mut separators = 1usize;
    while end < bytes.len() && (is_alnum_dash_under(bytes[end]) || bytes[end] == b'.') {
        if bytes[end] == b'.' {
            separators += 1;
        }
        end += 1;
    }
    if separators < 2 {
        return None;
    }
    Some(SecretSpan {
        value_start: header,
        kind: SecretKind::Token,
        value_end: Some(end),
    })
}

fn try_read_standalone_token(input: &str, index: usize, cursor: usize) -> Option<SecretSpan> {
    let bytes = input.as_bytes();
    let text = &bytes[index..];
    let value_start = match bytes[index] {
        b'-' => {
            if let Some(pem) = try_read_pem_private_key(input, index) {
                return Some(pem);
            }
            match_dash_sk_short(input, bytes, index, cursor)?
        }
        b'A' => return match_a_prefix(input, bytes, index),
        b'g' if is_word_start(input, index) && has_github_token(text) => index,
        b'r' if is_word_start(input, index) && has_stripe_token(text) => index,
        b's' if is_word_start(input, index) && has_s_prefix_token(text) => index,
        b'x' if is_word_start(input, index) && has_slack_token(text) => index,
        b':' if index >= cursor + 3
            && &bytes[index - 3..index] == b"enc"
            && has_token_alphabet(&text[1..], 16, true) =>
        {
            index + 1
        }
        b'.' => return try_read_jwt(bytes, index, cursor),
        _ => return None,
    };

    Some(SecretSpan {
        value_start,
        kind: SecretKind::Token,
        value_end: Some(scan_to_token_boundary(input, value_start)),
    })
}

fn match_dash_sk_short(input: &str, bytes: &[u8], index: usize, cursor: usize) -> Option<usize> {
    if index >= cursor + 2
        && &bytes[index - 2..index] == b"sk"
        && is_word_start(input, index - 2)
        && has_token_alphabet(&bytes[index + 1..], 8, false)
    {
        Some(index - 2)
    } else {
        None
    }
}

fn match_a_prefix(input: &str, bytes: &[u8], index: usize) -> Option<SecretSpan> {
    if !is_word_start(input, index) {
        return None;
    }
    let text = &bytes[index..];
    if (text.starts_with(b"AKIA") || text.starts_with(b"ASIA")) && has_aws_access_key_body(text) {
        return Some(SecretSpan {
            value_start: index,
            kind: SecretKind::Token,
            value_end: Some(index + 20),
        });
    }
    if text.starts_with(b"AIza") && has_token_alphabet(&text[4..], 16, false) {
        let value_start = index + 4;
        let end = scan_to_token_boundary(input, value_start);
        return Some(SecretSpan {
            value_start,
            kind: SecretKind::Token,
            value_end: Some(end),
        });
    }
    None
}

#[inline]
fn has_github_token(text: &[u8]) -> bool {
    const CLASSIC: &[&[u8]] = &[b"ghp_", b"gho_", b"ghu_", b"ghs_", b"ghr_"];
    if CLASSIC.iter().any(|p| text.starts_with(p)) {
        return has_token_alphabet(&text[4..], 16, false);
    }
    text.starts_with(b"github_pat_") && has_token_alphabet(&text[11..], 16, false)
}

#[inline]
fn has_stripe_token(text: &[u8]) -> bool {
    const PREFIXES: &[&[u8]] = &[b"sk_live_", b"rk_live_", b"sk_test_", b"rk_test_"];
    PREFIXES.iter().any(|p| text.starts_with(p)) && has_token_alphabet(&text[8..], 10, false)
}

#[inline]
fn has_s_prefix_token(text: &[u8]) -> bool {
    has_stripe_token(text) || (text.starts_with(b"sk-") && has_token_alphabet(&text[3..], 8, false))
}

#[inline]
fn has_slack_token(text: &[u8]) -> bool {
    const PREFIXES: &[&[u8]] = &[b"xoxb-", b"xoxp-", b"xoxa-", b"xoxr-", b"xoxs-"];
    PREFIXES.iter().any(|p| text.starts_with(p)) && has_token_alphabet(&text[5..], 10, false)
}

#[inline]
fn scan_to_token_boundary(input: &str, mut pos: usize) -> usize {
    let bytes = input.as_bytes();
    while pos + 4 <= bytes.len() {
        if ASCII_TOKEN_FAST_STOP[bytes[pos] as usize] {
            break;
        }
        if ASCII_TOKEN_FAST_STOP[bytes[pos + 1] as usize] {
            pos += 1;
            break;
        }
        if ASCII_TOKEN_FAST_STOP[bytes[pos + 2] as usize] {
            pos += 2;
            break;
        }
        if ASCII_TOKEN_FAST_STOP[bytes[pos + 3] as usize] {
            pos += 3;
            break;
        }
        pos += 4;
    }
    while pos < bytes.len() && !ASCII_TOKEN_FAST_STOP[bytes[pos] as usize] {
        pos += 1;
    }
    if pos < bytes.len() && bytes[pos] >= 0x80 {
        return scan_to_token_boundary_unicode(input, pos);
    }
    pos
}

#[cold]
fn scan_to_token_boundary_unicode(input: &str, mut pos: usize) -> usize {
    let bytes = input.as_bytes();
    while pos < bytes.len() {
        let b = bytes[pos];
        if !ASCII_TOKEN_FAST_STOP[b as usize] {
            pos += 1;
            continue;
        }
        if b < 0x80 {
            break;
        }
        if let Some((ch, next)) = next_char(input, pos)
            && !is_token_boundary(ch)
        {
            pos = next;
        } else {
            break;
        }
    }
    pos
}

fn scan_quoted_end(bytes: &[u8], start_idx: usize, quote: u8) -> usize {
    let mut end = start_idx + 1;
    while end < bytes.len() {
        if bytes[end] == b'\\' && end + 1 < bytes.len() {
            end += 2;
        } else {
            let b = bytes[end];
            end += 1;
            if b == quote {
                return end;
            }
        }
    }
    end
}

fn scan_json_value_end(bytes: &[u8], start: usize) -> usize {
    let mut stop = start;
    let mut depth = 0i32;
    while stop < bytes.len() {
        let b = bytes[stop];
        if b == b'"' || b == b'\'' {
            stop = scan_quoted_end(bytes, stop, b);
            continue;
        }
        if depth == 0 && matches!(b, b',' | b'}' | b']' | b'\r' | b'\n') {
            break;
        }
        if b == b'{' || b == b'[' {
            depth += 1;
        } else if b == b'}' || b == b']' {
            depth -= 1;
        }
        stop += 1;
    }
    stop
}

#[inline]
fn emit_redacted(
    input: &str,
    cursor: usize,
    span: SecretSpan,
    emit: &mut impl FnMut(&str),
) -> usize {
    let bytes = input.as_bytes();
    let value = if span.kind == SecretKind::JsonValue {
        skip_unicode_whitespace(input, span.value_start)
    } else {
        span.value_start
    }
    .max(cursor);
    if value > cursor {
        emit(&input[cursor..value]);
    }
    if let Some(end) = span.value_end.filter(|&end| end >= value) {
        emit(REDACTED);
        return end;
    }
    if value < bytes.len() && matches!(bytes[value], b'"' | b'\'') {
        let quote = bytes[value];
        let quote_slice = &input[value..=value];
        let end = scan_quoted_end(bytes, value, quote);
        emit(quote_slice);
        emit(REDACTED);
        emit(quote_slice);
        return end;
    }
    if span.kind == SecretKind::JsonValue {
        let stop = scan_json_value_end(bytes, value);
        emit("\"");
        emit(REDACTED);
        emit("\"");
        return stop;
    }
    emit_unquoted_redacted(input, value, span.kind, emit)
}

#[inline]
fn emit_unquoted_redacted(
    input: &str,
    value: usize,
    kind: SecretKind,
    emit: &mut impl FnMut(&str),
) -> usize {
    let mut stop = value;
    let bytes = input.as_bytes();
    if bytes.get(value) == Some(&b'[') && input[value..].starts_with(REDACTED) {
        stop += REDACTED.len();
    }
    if kind == SecretKind::Password {
        while stop < bytes.len() && !matches!(bytes[stop], b'\r' | b'\n') {
            stop += 1;
        }
    } else {
        stop = scan_to_token_boundary(input, stop);
    }
    emit(REDACTED);
    stop
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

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
            ProptestConfig {
                cases: 128,
                ..ProptestConfig::default()
            }
        }
    }

    #[test]
    fn empty_and_benign_return_borrowed() {
        assert!(matches!(scrub(""), Cow::Borrowed("")));
        let benign = "INFO request=42 completed status=200; version=1.2.3";
        assert!(matches!(scrub(benign), Cow::Borrowed(s) if s == benign));
    }

    #[test]
    fn json_unquoted_and_escaped_keys_scrubbed() {
        assert_eq!(
            scrub(r#"{"password":12345,"ok":true}"#),
            r#"{"password":"[REDACTED]","ok":true}"#
        );
        assert_eq!(
            scrub(r#"{"\u0070ass\u0077ord":"secret","x":1}"#),
            r#"{"\u0070ass\u0077ord":"[REDACTED]","x":1}"#
        );
    }

    #[test]
    fn long_quoted_key_with_space_sets_complete_name_false() {
        let long_unmatched = format!(r#""{} token": "secret""#, "x".repeat(130));
        assert!(matches!(scrub(&long_unmatched), Cow::Borrowed(_)));
        let long_matched = format!(r#""{}_access_token": "secret""#, "x".repeat(130));
        assert_eq!(
            scrub(&long_matched),
            format!(r#""{}_access_token": "[REDACTED]""#, "x".repeat(130))
        );
    }

    #[test]
    fn packed_handoff_rewinds_for_ac_prefixes_across_threshold() {
        let pad = " ".repeat(SPARSE_FAST_THRESHOLD);
        for prefix in [
            "--- xoxb-1234567890",
            "-- xoxb-1234567890",
            "--- github_pat_1234567890123456",
            "-- github_pat_1234567890123456",
            "--\u{2603} xoxb-1234567890",
        ] {
            let small = format!("{prefix} ok");
            let large = format!("{prefix} ok{pad}");
            let expected_small = scrub(&small);
            assert!(expected_small.contains(REDACTED), "missed token in {small}");
            assert_eq!(scrub(&large), format!("{expected_small}{pad}"));
        }
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn scrub_is_idempotent_and_never_panics_on_arbitrary_utf8(s in "\\PC{0,512}") {
            let once = scrub(&s);
            let twice = scrub(&once);
            prop_assert_eq!(twice.as_ref(), once.as_ref());
        }

        #[test]
        fn scrub_preserves_idempotence_around_secret_fragments(
            prefix in "[a-zA-Z0-9_:=. \"'\\\\-]{0,32}",
            secret in "(sk-proj-[a-zA-Z0-9]{10}|password=[^\\r\\n]{1,20}|Bearer [a-zA-Z0-9._-]{8})",
            suffix in "[a-zA-Z0-9_:=. \"'\\r\\n-]{0,32}"
        ) {
            let input = format!("{prefix}{secret}{suffix}");
            let once = scrub(&input);
            let twice = scrub(&once);
            prop_assert_eq!(twice.as_ref(), once.as_ref());
        }
    }
}
