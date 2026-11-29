//! Literal, numeric, unit, URL, email, HTML entity, and shortcode scanners.
//!
//! Preserves exact legacy parity quirks documented in ADR M11 §1.2:
//! 1. Unit check matches `"人民元"` (`U+4EBA U+6C11 U+5143`), not `"人民币"`.
//! 2. `is_fact_trim_punct` trims trailing `;` on all spans including HTML entities (`"&amp;" -> "&amp"`).
//! 3. Shortcodes require ASCII alpha or `'_'` immediately after the opening `':'` (`":+1:"` is excluded).

use std::ops::Range;

use super::unicode::{
    is_currency_symbol, is_nd_digit, is_regex_word_char, is_unicode_letter, is_unicode_number,
    is_unicode_whitespace,
};

/// Matched literal/numeric/entity span in UTF-8 byte offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FactSpan {
    /// UTF-8 byte offset from start of source text.
    pub offset: usize,
    /// Full matched UTF-8 byte length.
    pub length: usize,
    /// Trimmed UTF-8 byte length after stripping trailing [`is_fact_trim_punct`].
    pub trimmed_length: usize,
    /// Whether the span represents a numeric quantity.
    pub is_numeric: bool,
    /// Whether the span is the Vietnamese idiomatic `"1 tí"` / `"1 chút"` particle.
    pub is_idiomatic_one: bool,
    /// Whether the span is an HTML/XML entity (`&...;`).
    pub is_entity: bool,
}

/// Integrity inspection summary returned by [`inspect_integrity`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IntegrityInspection {
    /// Both ordered numeric values and sorted protected facts match.
    pub literals_preserved: bool,
    /// Sorted protected non-numeric facts match.
    pub protected_preserved: bool,
}

const fn is_fact_trim_punct(ch: char) -> bool {
    matches!(ch, '.' | ',' | ';' | ':' | ')' | ']' | '}' | '!' | '?')
}

const fn is_url_body_char(ch: char) -> bool {
    if is_unicode_whitespace(ch) {
        return false;
    }
    if matches!(ch, '<' | '>' | '[' | ']' | '(' | ')' | '*' | '`') {
        return false;
    }
    !matches!(ch as u32, 0x3000..=0x303F | 0xFF01..=0xFF65)
}

const fn is_sign_char(ch: char) -> bool {
    matches!(ch, '+' | '-' | '\u{2212}')
}

fn char_at(s: &str, pos: usize) -> Option<char> {
    s.get(pos..)?.chars().next()
}

fn prev_char(s: &str, pos: usize) -> Option<char> {
    s.get(..pos)?.chars().next_back()
}

fn advance_while<F: Fn(char) -> bool>(s: &str, start: usize, pred: F) -> usize {
    let mut cur = start;
    for (rel, ch) in s[start..].char_indices() {
        if !pred(ch) {
            return start + rel;
        }
        cur = start + rel + ch.len_utf8();
    }
    cur
}

fn try_match_entity(text: &str, pos: usize) -> Option<usize> {
    let rest = text.get(pos..)?;
    if !rest.starts_with('&') || rest.chars().nth(3).is_none() {
        return None;
    }
    let mut cur = pos + 1;
    let next = char_at(text, cur)?;
    if next == '#' {
        cur += 1;
        let kind = char_at(text, cur)?;
        if kind == 'x' || kind == 'X' {
            cur += 1;
            let end = advance_while(text, cur, |c| c.is_ascii_hexdigit());
            if end > cur && char_at(text, end) == Some(';') {
                return Some((end + 1) - pos);
            }
        } else {
            let end = advance_while(text, cur, is_nd_digit);
            if end > cur && char_at(text, end) == Some(';') {
                return Some((end + 1) - pos);
            }
        }
    } else if next.is_ascii_alphabetic() {
        cur += 1;
        let end = advance_while(text, cur, |c| c.is_ascii_alphanumeric());
        if end > cur && char_at(text, end) == Some(';') {
            return Some((end + 1) - pos);
        }
    }
    None
}

fn try_match_url(text: &str, pos: usize) -> Option<usize> {
    let rest = text.get(pos..)?;
    let prefix_len = if rest.starts_with("https://") {
        8
    } else if rest.starts_with("http://") {
        7
    } else if rest.starts_with("www.") {
        4
    } else {
        return None;
    };
    let end = advance_while(text, pos + prefix_len, is_url_body_char);
    (end > pos + prefix_len).then_some(end - pos)
}

fn try_match_email(text: &str, pos: usize) -> Option<usize> {
    let first = char_at(text, pos)?;
    if !(is_regex_word_char(first) || matches!(first, '.' | '+' | '-')) {
        return None;
    }
    let at_pos = advance_while(text, pos, |c| {
        is_regex_word_char(c) || matches!(c, '.' | '+' | '-')
    });
    if at_pos == pos || char_at(text, at_pos) != Some('@') {
        return None;
    }
    let dom_start = at_pos + 1;
    let max_k = advance_while(text, dom_start, |c| {
        is_regex_word_char(c) || matches!(c, '.' | '-')
    });
    if text[dom_start..max_k].chars().count() < 4 {
        return None;
    }
    for (rel, ch) in text[dom_start..max_k].char_indices().rev() {
        if ch == '.' && rel > 0 {
            let tld_start = dom_start + rel + 1;
            if tld_start < max_k {
                let tld_end = advance_while(text, tld_start, is_unicode_letter);
                if text[tld_start..tld_end].chars().count() >= 2 {
                    return Some(tld_end - pos);
                }
            }
        }
    }
    None
}

fn try_match_domain(text: &str, pos: usize) -> Option<usize> {
    let first = char_at(text, pos)?;
    if !(is_unicode_letter(first) || is_unicode_number(first) || first == '-') {
        return None;
    }
    let mut after_dots = [0usize; 64];
    let mut group_count = 0usize;
    let mut cur = pos;
    while cur < text.len() {
        let lbl_end = advance_while(text, cur, |c| {
            is_unicode_letter(c) || is_unicode_number(c) || c == '-'
        });
        if lbl_end == cur || char_at(text, lbl_end) != Some('.') {
            break;
        }
        cur = lbl_end + 1;
        if group_count < 64 {
            after_dots[group_count] = cur;
            group_count += 1;
        } else {
            after_dots[63] = cur;
        }
    }
    for &tld_start in after_dots[..group_count].iter().rev() {
        let tld_end = advance_while(text, tld_start, |c| c.is_ascii_alphabetic());
        if tld_end - tld_start >= 2 {
            let end = if char_at(text, tld_end) == Some('/') {
                advance_while(text, tld_end + 1, is_url_body_char)
            } else {
                tld_end
            };
            return Some(end - pos);
        }
    }
    None
}

fn try_match_ticket_code(text: &str, pos: usize) -> Option<usize> {
    let first = char_at(text, pos)?;
    if !first.is_ascii_uppercase() {
        return None;
    }
    let sep_pos = advance_while(text, pos, |c| c.is_ascii_uppercase());
    if sep_pos - pos < 2 || !matches!(char_at(text, sep_pos), Some('-' | '_')) {
        return None;
    }
    let dig_start = sep_pos + 1;
    let dig_end = advance_while(text, dig_start, is_nd_digit);
    if dig_end == dig_start {
        return None;
    }
    let end = advance_while(text, dig_end, |c| {
        c.is_ascii_uppercase() || c.is_ascii_digit() || matches!(c, '_' | '-')
    });
    Some(end - pos)
}

fn is_number_sep(ch: char) -> bool {
    matches!(ch, '.' | ',' | ':' | '/' | '\u{066B}' | '\u{066C}' | '-')
}

const THREE_CHAR_CODES: [&str; 7] = ["人民元", "USD", "VND", "EUR", "CNY", "JPY", "GBP"];
const MEASUREMENT_UNITS: [&str; 16] = [
    "kg", "mg", "km", "cm", "mm", "ml", "mL", "ms", "kW", "MW", "°C", "°F", "g", "m", "L", "W",
];

fn match_unit_suffix(text: &str, ws: usize) -> Option<usize> {
    let rest = text.get(ws..)?;
    let first = rest.chars().next()?;
    if first == '%' || is_currency_symbol(first) || first == '\u{5143}' {
        return Some(ws + first.len_utf8());
    }
    // Preserves ADR §1.2 quirk #1: compares against "人民元" (U+4EBA U+6C11 U+5143).
    for code in THREE_CHAR_CODES {
        if rest.starts_with(code) {
            return Some(ws + code.len());
        }
    }
    for unit in MEASUREMENT_UNITS {
        if rest.starts_with(unit) {
            let end = ws + unit.len();
            if char_at(text, end).is_none_or(|c| !is_regex_word_char(c)) {
                return Some(end);
            }
        }
    }
    None
}

fn try_parse_number_core(text: &str, start_idx: usize) -> Option<usize> {
    let mut cur = start_idx;
    if let Some(ch) = char_at(text, cur)
        && is_sign_char(ch)
    {
        cur += ch.len_utf8();
    }
    let d_end = advance_while(text, cur, is_nd_digit);
    if d_end == cur {
        return None;
    }
    cur = d_end;
    while let Some(sep) = char_at(text, cur) {
        let after_sep = cur + sep.len_utf8();
        if is_number_sep(sep) && char_at(text, after_sep).is_some_and(is_nd_digit) {
            cur = advance_while(text, after_sep, is_nd_digit);
        } else {
            break;
        }
    }
    let ws = advance_while(text, cur, is_unicode_whitespace);
    if let Some(unit_end) = match_unit_suffix(text, ws) {
        return Some(unit_end);
    }
    Some(cur)
}

fn try_match_number(text: &str, pos: usize) -> Option<usize> {
    let first = char_at(text, pos)?;
    if !(is_sign_char(first) || is_currency_symbol(first) || is_nd_digit(first)) {
        return None;
    }
    let mut p = pos;
    if let Some(ch) = char_at(text, p)
        && is_sign_char(ch)
    {
        p += ch.len_utf8();
    }
    if let Some(sc) = char_at(text, p)
        && is_currency_symbol(sc)
    {
        let after_ws = advance_while(text, p + sc.len_utf8(), is_unicode_whitespace);
        if let Some(end) = try_parse_number_core(text, after_ws) {
            return Some(end - pos);
        }
    }
    try_parse_number_core(text, pos).map(|end| end - pos)
}

const HINT_AT: u8 = 1 << 0;
const HINT_DOT: u8 = 1 << 1;
const HINT_SCHEME: u8 = 1 << 2;

struct FactTextHints(u8);

impl FactTextHints {
    #[inline]
    const fn has(&self, flag: u8) -> bool {
        (self.0 & flag) != 0
    }

    fn scan(text: &str) -> Self {
        let bytes = text.as_bytes();
        let mut flags = 0u8;
        if memchr::memchr(b'@', bytes).is_some() {
            flags |= HINT_AT;
        }
        if memchr::memchr(b'.', bytes).is_some() {
            flags |= HINT_DOT;
        }
        if let Some(colon) = memchr::memchr(b':', bytes)
            && bytes[colon..].windows(3).any(|w| w == b"://")
        {
            flags |= HINT_SCHEME;
        }
        Self(flags)
    }
}

fn try_match_fact_at(text: &str, pos: usize, hints: &FactTextHints) -> Option<(usize, bool)> {
    let b = text.as_bytes()[pos];
    if b == b'&' {
        return try_match_entity(text, pos).map(|l| (l, true));
    }
    if b < 0x80 {
        return try_match_ascii_starter(text, pos, b, hints);
    }
    if hints.has(HINT_AT)
        && let Some(len) = try_match_email(text, pos)
    {
        return Some((len, false));
    }
    if hints.has(HINT_DOT)
        && let Some(len) = try_match_domain(text, pos)
    {
        return Some((len, false));
    }
    try_match_number(text, pos).map(|len| (len, false))
}

fn try_match_ascii_starter(
    text: &str,
    pos: usize,
    b: u8,
    hints: &FactTextHints,
) -> Option<(usize, bool)> {
    let can_num = b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'$');
    let can_word = b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-');
    if !can_num && !can_word {
        return None;
    }
    if ((hints.has(HINT_SCHEME) && b == b'h') || (hints.has(HINT_DOT) && b == b'w'))
        && let Some(len) = try_match_url(text, pos)
    {
        return Some((len, false));
    }
    if hints.has(HINT_AT)
        && let Some(len) = try_match_email(text, pos)
    {
        return Some((len, false));
    }
    if hints.has(HINT_DOT)
        && b != b'+'
        && let Some(len) = try_match_domain(text, pos)
    {
        return Some((len, false));
    }
    if b.is_ascii_uppercase()
        && let Some(len) = try_match_ticket_code(text, pos)
    {
        return Some((len, false));
    }
    can_num
        .then(|| try_match_number(text, pos).map(|len| (len, false)))
        .flatten()
}

fn has_numeric_host_suffix(val: &str) -> bool {
    let bytes = val.as_bytes();
    bytes
        .windows(3)
        .any(|w| w[0] == b'.' && w[1].is_ascii_alphabetic() && w[2].is_ascii_alphabetic())
}

fn is_numeric_fact_match(text: &str, match_idx: usize, match_val: &str) -> bool {
    let Some(first) = match_val.chars().next() else {
        return false;
    };
    if !is_nd_digit(first) && !is_sign_char(first) && !is_currency_symbol(first) {
        return false;
    }
    if match_val.contains('@') || match_val.contains("://") {
        return false;
    }
    if match_val.contains('.') && has_numeric_host_suffix(match_val) {
        return false;
    }
    prev_char(text, match_idx).is_none_or(|prev| !(prev.is_ascii_alphanumeric() || prev == '_'))
}

fn match_vi_ti_or_chut(rest: &str) -> Option<usize> {
    if let Some(after_t) = rest.strip_prefix(['t', 'T']) {
        let second = after_t.chars().next()?;
        return matches!(second, 'í' | 'Í' | 'ý' | 'Ý').then_some(1 + second.len_utf8());
    }
    if rest.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("ch")) {
        let after_ch = &rest[2..];
        let u_char = after_ch.chars().next()?;
        if matches!(u_char, 'ú' | 'Ú') && after_ch[u_char.len_utf8()..].starts_with(['t', 'T']) {
            return Some(2 + u_char.len_utf8() + 1);
        }
    }
    None
}

fn is_idiomatic_one_match(text: &str, match_idx: usize, match_val: &str) -> bool {
    if match_val != "1" {
        return false;
    }
    if let Some(prev) = prev_char(text, match_idx)
        && (is_unicode_letter(prev)
            || is_unicode_number(prev)
            || is_currency_symbol(prev)
            || matches!(prev, '_' | '.' | ',' | '/')
            || is_sign_char(prev))
    {
        return false;
    }
    let after_one = match_idx + 1;
    let cur = advance_while(text, after_one, |c| c == ' ' || c == '\t');
    if cur == after_one {
        return false;
    }
    let Some(word_bytes) = match_vi_ti_or_chut(&text[cur..]) else {
        return false;
    };
    char_at(text, cur + word_bytes).is_none_or(|c| !is_regex_word_char(c))
}

/// Scans `text` for facts and appends them into `out_spans` (cleared first).
pub fn extract_facts(text: &str, out_spans: &mut Vec<FactSpan>) {
    out_spans.clear();
    let hints = FactTextHints::scan(text);
    let bytes = text.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() {
        let Some((len, is_entity)) = try_match_fact_at(text, pos, &hints) else {
            if bytes[pos] < 0x80 {
                pos += 1;
            } else if let Some(ch) = char_at(text, pos) {
                pos += ch.len_utf8();
            } else {
                break;
            }
            continue;
        };
        let match_val = &text[pos..pos + len];
        let trimmed = match_val.trim_end_matches(is_fact_trim_punct);
        out_spans.push(FactSpan {
            offset: pos,
            length: len,
            trimmed_length: trimmed.len(),
            is_numeric: is_numeric_fact_match(text, pos, match_val),
            is_idiomatic_one: is_idiomatic_one_match(text, pos, match_val),
            is_entity,
        });
        pos += len;
    }
}

/// Scratch buffers reused across [`inspect_integrity`] calls to avoid per-call allocations.
#[derive(Debug, Default)]
pub struct IntegrityScratch {
    spans: Vec<FactSpan>,
    src_obs: Vec<Range<usize>>,
    src_prot: Vec<Range<usize>>,
    dst_obs: Vec<Range<usize>>,
    dst_prot: Vec<Range<usize>>,
}

fn collect_fact_ranges(
    text: &str,
    spans: &mut Vec<FactSpan>,
    observable: &mut Vec<Range<usize>>,
    protected: &mut Vec<Range<usize>>,
) {
    observable.clear();
    protected.clear();
    extract_facts(text, spans);
    for s in spans.iter() {
        let range = s.offset..(s.offset + s.trimmed_length);
        if s.is_numeric && !s.is_idiomatic_one {
            observable.push(range.clone());
        }
        if !s.is_numeric {
            protected.push(range);
        }
    }
    protected.sort_unstable_by(|a, b| text[a.clone()].cmp(&text[b.clone()]));
}

/// Compares fact preservation between `source` and `translated` using reusable scratch buffers.
#[must_use]
pub fn inspect_integrity_with_scratch(
    source: &str,
    translated: &str,
    scratch: &mut IntegrityScratch,
) -> IntegrityInspection {
    collect_fact_ranges(
        source,
        &mut scratch.spans,
        &mut scratch.src_obs,
        &mut scratch.src_prot,
    );
    collect_fact_ranges(
        translated,
        &mut scratch.spans,
        &mut scratch.dst_obs,
        &mut scratch.dst_prot,
    );
    let prot_eq = scratch.src_prot.len() == scratch.dst_prot.len()
        && scratch
            .src_prot
            .iter()
            .zip(&scratch.dst_prot)
            .all(|(a, b)| source[a.clone()] == translated[b.clone()]);
    let obs_eq = scratch.src_obs.len() == scratch.dst_obs.len()
        && scratch
            .src_obs
            .iter()
            .zip(&scratch.dst_obs)
            .all(|(a, b)| source[a.clone()] == translated[b.clone()]);
    IntegrityInspection {
        literals_preserved: obs_eq && prot_eq,
        protected_preserved: prot_eq,
    }
}

/// Compares fact preservation between `source` and `translated`.
#[must_use]
pub fn inspect_integrity(source: &str, translated: &str) -> IntegrityInspection {
    let mut scratch = IntegrityScratch::default();
    inspect_integrity_with_scratch(source, translated, &mut scratch)
}

fn try_match_shortcode_at(text: &str, pos: usize) -> Option<usize> {
    let rest = text.get(pos..)?;
    let bytes = rest.as_bytes();
    if bytes.len() < 3 || bytes[0] != b':' {
        return None;
    }
    if !(bytes[1].is_ascii_alphabetic() || bytes[1] == b'_') {
        return None;
    }
    let mut j = 2;
    while j < bytes.len()
        && (bytes[j].is_ascii_alphanumeric() || matches!(bytes[j], b'_' | b'+' | b'-'))
    {
        j += 1;
    }
    if j < bytes.len() && bytes[j] == b':' {
        Some(j + 1)
    } else {
        None
    }
}

/// Finds `:shortcode:` spans as `(byte_offset, byte_len)` pairs.
pub fn find_shortcodes(text: &str, out_slices: &mut Vec<(usize, usize)>) {
    out_slices.clear();
    let mut pos = 0;
    while pos + 2 < text.len() {
        if let Some(len) = try_match_shortcode_at(text, pos) {
            out_slices.push((pos, len));
            pos += len;
        } else if let Some(ch) = char_at(text, pos) {
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
}

/// Returns `true` if `text` contains at least one Unicode letter outside `:shortcode:` spans.
#[must_use]
pub fn has_letter_outside_shortcodes(text: &str) -> bool {
    let mut pos = 0;
    while pos < text.len() {
        if let Some(len) = try_match_shortcode_at(text, pos) {
            pos += len;
            continue;
        }
        let Some(ch) = char_at(text, pos) else {
            break;
        };
        if is_unicode_letter(ch) {
            return true;
        }
        pos += ch.len_utf8();
    }
    false
}
