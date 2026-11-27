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

struct DelimAcCursors<'a> {
    ac: Option<&'static AhoCorasick>,
    bytes: &'a [u8],
    next_delim: Option<usize>,
    next_ac: Option<usize>,
    ac_scanned_to: usize,
}

const DELIM_OR_AC_FIRST: [u8; 256] = {
    let mut t = [0u8; 256];
    t[b'=' as usize] = 1;
    t[b':' as usize] = 1;
    t[b'.' as usize] = 1;
    t[b'B' as usize] = 2;
    t[b'b' as usize] = 2;
    t[b'-' as usize] = 2;
    t[b's' as usize] = 2;
    t[b'r' as usize] = 2;
    t[b'g' as usize] = 2;
    t[b'A' as usize] = 2;
    t[b'o' as usize] = 2;
    t
};

#[inline]
fn find_delim_near(bytes: &[u8], index: usize) -> (Option<usize>, bool) {
    let near_end = (index + 32).min(bytes.len());
    let mut saw_ac_first = false;
    for (off, &b) in bytes[index..near_end].iter().enumerate() {
        let kind = DELIM_OR_AC_FIRST[b as usize];
        if kind == 1 {
            return (Some(index + off), saw_ac_first);
        }
        if kind == 2 {
            saw_ac_first = true;
        }
    }
    (
        memchr3(b'=', b':', b'.', &bytes[near_end..]).map(|o| near_end + o),
        true,
    )
}

#[inline]
fn has_ac_pair_prefix(slice: &[u8]) -> bool {
    if slice.len() < 3 {
        return false;
    }
    for i in 0..slice.len() - 2 {
        let b0 = slice[i];
        if DELIM_OR_AC_FIRST[b0 as usize] == 2
            && matches!(
                (b0, slice[i + 1]),
                (b'B' | b'b', b'E' | b'e' | b'A' | b'a')
                    | (b'-', b'-')
                    | (b's' | b'r', b'k')
                    | (b'g', b'h' | b'i')
                    | (b'A', b'K' | b'S' | b'I')
                    | (b'o', b'x')
            )
        {
            return true;
        }
    }
    false
}

impl<'a> DelimAcCursors<'a> {
    fn new(bytes: &'a [u8], from: usize) -> Self {
        let ac = ac_prefilter();
        if bytes.len() < SPARSE_FAST_THRESHOLD {
            return Self {
                ac,
                bytes,
                next_delim: memchr3(b'=', b':', b'.', &bytes[from..]).map(|o| from + o),
                next_ac: ac
                    .and_then(|e| e.find(&bytes[from..]))
                    .map(|m| from + m.start()),
                ac_scanned_to: bytes.len(),
            };
        }
        let (next_delim, saw_ac) = find_delim_near(bytes, from);
        let ac_scanned_to = match next_delim {
            Some(pos) if !saw_ac => pos,
            _ => from,
        };
        Self {
            ac,
            bytes,
            next_delim,
            next_ac: None,
            ac_scanned_to,
        }
    }

    #[inline]
    fn next_trigger_small(&mut self, index: usize) -> Option<usize> {
        if matches!(self.next_delim, Some(pos) if pos < index) {
            self.next_delim = memchr3(b'=', b':', b'.', &self.bytes[index..]).map(|o| index + o);
        }
        if matches!(self.next_ac, Some(pos) if pos < index) {
            self.next_ac = self
                .ac
                .and_then(|e| e.find(&self.bytes[index..]))
                .map(|m| index + m.start());
        }
        earliest_pos(self.next_delim, self.next_ac)
    }

    #[inline]
    fn next_trigger(&mut self, index: usize) -> Option<usize> {
        if self.bytes.len() < SPARSE_FAST_THRESHOLD {
            return self.next_trigger_small(index);
        }
        if matches!(self.next_delim, Some(pos) if pos < index) {
            let (delim, saw_ac) = find_delim_near(self.bytes, index);
            self.next_delim = delim;
            if !saw_ac && let Some(pos) = delim {
                self.ac_scanned_to = self.ac_scanned_to.max(pos);
            }
        }
        if matches!(self.next_ac, Some(pos) if pos < index) {
            self.next_ac = None;
        }
        let search_limit = self.next_delim.unwrap_or(self.bytes.len());
        if self.next_ac.is_none() && self.ac_scanned_to < search_limit {
            let start = self.ac_scanned_to.max(index);
            if start < search_limit {
                let slice = &self.bytes[start..search_limit];
                if slice.len() > 64 || has_ac_pair_prefix(slice) {
                    self.next_ac = self
                        .ac
                        .and_then(|e| e.find(slice))
                        .map(|m| start + m.start());
                }
            }
            if self.next_ac.is_none() {
                self.ac_scanned_to = search_limit;
            }
        }
        earliest_pos(self.next_delim, self.next_ac)
    }
}

#[inline]
const fn earliest_pos(a: Option<usize>, b: Option<usize>) -> Option<usize> {
    match (a, b) {
        (Some(x), Some(y)) => Some(if x < y { x } else { y }),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

#[inline]
const fn is_trigger_byte(b: u8) -> bool {
    matches!(b, b'=' | b':' | b'.' | b'-' | b'_' | b'I' | b'B' | b'b')
}

#[inline]
fn find_packed_trigger(searcher: Option<&Searcher>, bytes: &[u8], from: usize) -> Option<usize> {
    if let Some(engine) = searcher {
        return engine.find(&bytes[from..]).map(|m| from + m.start());
    }
    bytes[from..]
        .iter()
        .position(|&b| is_trigger_byte(b))
        .map(|pos| from + pos)
}

enum ScanMode<'a> {
    Packed {
        searcher: Option<&'static Searcher>,
        false_anchors: u8,
    },
    DelimAc(DelimAcCursors<'a>),
}

impl<'a> ScanMode<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        if bytes.len() >= SPARSE_FAST_THRESHOLD && packed_prefilter().is_some() {
            Self::Packed {
                searcher: packed_prefilter(),
                false_anchors: 0,
            }
        } else {
            Self::DelimAc(DelimAcCursors::new(bytes, 0))
        }
    }

    #[inline]
    fn next_trigger(&mut self, bytes: &'a [u8], index: usize) -> Option<usize> {
        match self {
            Self::Packed { searcher, .. } => find_packed_trigger(*searcher, bytes, index),
            Self::DelimAc(cursors) => cursors.next_trigger(index),
        }
    }

    fn note_miss(&mut self, bytes: &'a [u8], trigger: usize) {
        if let Self::Packed { false_anchors, .. } = self
            && matches!(bytes[trigger], b'-' | b'_' | b'I' | b'B' | b'b')
        {
            *false_anchors += 1;
            if *false_anchors >= MAX_PACKED_FALSE_ANCHORS {
                *self = Self::DelimAc(DelimAcCursors::new(bytes, trigger + 1));
            }
        }
    }
}

/// Streams redacted segments of `input` to `emit`, returning `true` if any secret was redacted.
///
/// When no secret is present, `emit` is never called and `false` is returned with zero allocation.
#[inline]
pub fn scrub_chunks<F: FnMut(&str)>(input: &str, mut emit: F) -> bool {
    if input.is_empty() {
        return false;
    }

    let bytes = input.as_bytes();
    let mut mode = ScanMode::new(bytes);
    let mut changed = false;
    let mut cursor = 0usize;
    let mut index = 0usize;

    while index < bytes.len() {
        let Some(trigger) = mode.next_trigger(bytes, index) else {
            break;
        };
        if let Some(span) = try_match_at(input, trigger, cursor, &mode) {
            changed = true;
            cursor = emit_redacted(input, cursor, span, &mut emit);
            index = cursor;
        } else {
            mode.note_miss(bytes, trigger);
            index = trigger + 1;
        }
    }
    if changed && cursor < input.len() {
        emit(&input[cursor..]);
    }
    changed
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
fn try_match_at(
    input: &str,
    trigger: usize,
    cursor: usize,
    mode: &ScanMode<'_>,
) -> Option<SecretSpan> {
    let bytes = input.as_bytes();
    match bytes[trigger] {
        b'=' => try_read_field(input, trigger, cursor),
        b':' => try_read_field(input, trigger, cursor)
            .or_else(|| try_read_standalone_token(input, trigger, cursor)),
        b'.' => try_read_jwt(bytes, trigger, cursor),
        b'B' | b'b' => try_read_authentication(input, trigger),
        b'o' if matches!(mode, ScanMode::DelimAc(_))
            && trigger > cursor
            && bytes[trigger - 1] == b'x' =>
        {
            try_read_standalone_token(input, trigger - 1, cursor)
        }
        b'-' if matches!(mode, ScanMode::Packed { .. }) => try_read_pem_private_key(input, trigger)
            .or_else(|| try_read_dash_token(input, trigger, cursor)),
        b'_' if matches!(mode, ScanMode::Packed { .. }) => {
            try_read_underscore_token(input, trigger, cursor)
        }
        b'I' if matches!(mode, ScanMode::Packed { .. }) => {
            try_read_a_prefix_at_i(input, trigger, cursor)
        }
        _ => try_read_standalone_token(input, trigger, cursor),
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
fn is_password_field(key: &[u8], complete_name: bool) -> bool {
    const SUFFIXES: &[&[u8]] = &[b"password", b"passwd", b"passphrase"];
    let Some(&last) = key.last() else {
        return false;
    };
    if !matches!(last, b'd' | b'D' | b'e' | b'E') {
        return false;
    }
    for suffix in SUFFIXES {
        if key.len() >= suffix.len() && key[key.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
        {
            return true;
        }
    }
    has_field_name_suffix(key, b"pwd", complete_name)
}

#[inline]
fn is_api_key_field(key: &[u8]) -> bool {
    let len = key.len();
    if len < 6 || !key[len - 3..].eq_ignore_ascii_case(b"key") {
        return false;
    }
    let mut prefix = &key[..len - 3];
    if matches!(prefix.last(), Some(b'_' | b'-')) {
        prefix = &prefix[..prefix.len() - 1];
    }
    (prefix.len() >= 3 && prefix[prefix.len() - 3..].eq_ignore_ascii_case(b"api"))
        || (prefix.len() >= 6 && prefix[prefix.len() - 6..].eq_ignore_ascii_case(b"secret"))
        || (prefix.len() >= 6 && prefix[prefix.len() - 6..].eq_ignore_ascii_case(b"access"))
        || (prefix.len() >= 7 && prefix[prefix.len() - 7..].eq_ignore_ascii_case(b"private"))
}

#[inline]
fn is_session_field(key: &[u8], complete_name: bool) -> bool {
    let Some(&last) = key.last() else {
        return false;
    };
    if !matches!(
        last,
        b'n' | b'N' | b't' | b'T' | b'd' | b'D' | b'c' | b'C' | b's' | b'S'
    ) {
        return false;
    }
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
    let mut start = end;
    let mut utf16_len = 0usize;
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
fn classify_sensitive_field(
    bytes: &[u8],
    key_bytes: &[u8],
    bounds: &FieldKeyBounds,
) -> Option<bool> {
    let password = is_password_field(key_bytes, bounds.complete_name);
    let query = bounds.start > 0 && matches!(bytes[bounds.start - 1], b'?' | b'&');
    if password
        || is_api_key_field(key_bytes)
        || is_session_field(key_bytes, bounds.complete_name)
        || (query && bounds.complete_name && key_bytes.eq_ignore_ascii_case(b"key"))
    {
        Some(password)
    } else {
        None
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
    let password = classify_sensitive_field(input.as_bytes(), &decoded[..dec_len], &bounds)?;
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
    let password = classify_sensitive_field(bytes, key_bytes, &bounds)?;
    Some(build_field_span(input, delimiter, &bounds, password))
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
