//! Zero-regex, zero-GC `NumberFlow` tokenizer, trend analyzer, and wheel target solver.

use std::cmp::Ordering;
use std::fmt::Write;

/// Token category for a single character in a [`NumberFlowPart`].
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberFlowKind {
    /// Static non-numeric character (`s:...`).
    Static = 0,
    /// Integer place-value digit (`n:group:i:place`).
    Integer = 1,
    /// Fractional place-value digit (`n:group:f:index`).
    Fraction = 2,
    /// Grouping or decimal separator inside a number (`n:group:s:index`).
    Separator = 3,
}

/// Compact 16-byte-friendly descriptor replacing per-character heap strings in `NumberFlowValue.cs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NumberFlowPart {
    /// Part classification (`Static`, `Integer`, `Fraction`, `Separator`).
    pub kind: NumberFlowKind,
    /// Wheel radix (`6` for tens-of-seconds/minutes in clock format, otherwise `10`).
    pub radix: u8,
    /// Decimal digit value `0..=9`, or `-1` for non-digits.
    pub digit: i8,
    /// Direction trend (`-1`, `0`, `+1`).
    pub trend: i8,
    /// Numeric or static group index.
    pub group: u16,
    /// Place-value or sub-index within group.
    pub slot: u16,
    /// UTF-16 code-unit offset in the source string.
    pub char_index: i32,
    /// Unicode scalar value.
    pub codepoint: char,
}

impl NumberFlowPart {
    /// Formats the legacy string key (`"s:0:0"`, `"n:0:i:2"`, `"n:0:f:0"`, `"n:0:s:0"`).
    #[must_use]
    pub fn legacy_key(&self) -> String {
        let mut s = String::with_capacity(12);
        match self.kind {
            NumberFlowKind::Static => {
                let _ = write!(s, "s:{}:{}", self.group, self.slot);
            }
            NumberFlowKind::Integer => {
                let _ = write!(s, "n:{}:i:{}", self.group, self.slot);
            }
            NumberFlowKind::Fraction => {
                let _ = write!(s, "n:{}:f:{}", self.group, self.slot);
            }
            NumberFlowKind::Separator => {
                let _ = write!(s, "n:{}:s:{}", self.group, self.slot);
            }
        }
        s
    }
}

/// Unicode `\p{Nd}` contiguous 10-codepoint base blocks (matches `CharUnicodeInfo.GetDecimalDigitValue`).
const ND_BASES: &[u32] = &[
    0x0030, 0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6,
    0x0D66, 0x0DE6, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80,
    0x1A90, 0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0,
    0xFF10,
];

#[inline]
fn decimal_digit_value(ch: char) -> i8 {
    if ch.is_ascii_digit() {
        return i8::try_from((ch as u32) - ('0' as u32)).unwrap_or(-1);
    }
    let cp = ch as u32;
    if cp < 0x0660 {
        return -1;
    }
    for &base in ND_BASES {
        if cp >= base && cp < base + 10 {
            return i8::try_from(cp - base).unwrap_or(-1);
        }
    }
    -1
}

#[inline]
const fn is_number_separator(ch: char) -> bool {
    matches!(ch, '.' | ',' | '\u{066b}' | '\u{066c}')
}

#[derive(Debug, Clone, Copy)]
struct NumberSpan {
    byte_start: usize,
    byte_end: usize,
    utf16_start: usize,
}

fn find_number_spans(text: &str, out: &mut Vec<NumberSpan>) {
    out.clear();
    let mut iter = text.char_indices().peekable();
    let mut utf16_pos = 0usize;

    while let Some(&(byte_idx, ch)) = iter.peek() {
        if decimal_digit_value(ch) < 0 {
            utf16_pos += ch.len_utf16();
            iter.next();
            continue;
        }
        let span_u16 = utf16_pos;
        let span_end = consume_number_span(text, &mut iter, &mut utf16_pos);
        out.push(NumberSpan {
            byte_start: byte_idx,
            byte_end: span_end,
            utf16_start: span_u16,
        });
    }
}

fn consume_number_span(
    text: &str,
    iter: &mut std::iter::Peekable<std::str::CharIndices<'_>>,
    utf16_pos: &mut usize,
) -> usize {
    let mut span_end = 0usize;
    if let Some(&(idx, ch)) = iter.peek() {
        span_end = idx + ch.len_utf8();
        *utf16_pos += ch.len_utf16();
        iter.next();
    }
    loop {
        while let Some(&(_, dch)) = iter.peek() {
            if decimal_digit_value(dch) >= 0 {
                span_end += dch.len_utf8();
                *utf16_pos += dch.len_utf16();
                iter.next();
            } else {
                break;
            }
        }
        if let Some(&(_, sep_ch)) = iter.peek()
            && is_number_separator(sep_ch)
            && text[span_end + sep_ch.len_utf8()..]
                .chars()
                .next()
                .is_some_and(|next_ch| decimal_digit_value(next_ch) >= 0)
        {
            span_end += sep_ch.len_utf8();
            *utf16_pos += sep_ch.len_utf16();
            iter.next();
            continue;
        }
        break;
    }
    span_end
}

fn parse_clock_value(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    let mut first = 0i64;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        if i >= 3 {
            return None;
        }
        first = first * 10 + i64::from(bytes[i] - b'0');
        i += 1;
    }
    if i == 0 || i >= bytes.len() || (bytes[i] != b':' && bytes[i] != b'\n') {
        return None;
    }
    i += 1;
    let second = parse_two_ascii_digits(bytes.get(i..i + 2)?)?;
    i += 2;
    let total = first * 60 + second;
    if i == bytes.len() {
        return Some(total);
    }
    if bytes[i] != b':' || i + 3 != bytes.len() {
        return None;
    }
    let third = parse_two_ascii_digits(bytes.get(i + 1..i + 3)?)?;
    Some(total * 60 + third)
}

#[inline]
fn parse_two_ascii_digits(pair: &[u8]) -> Option<i64> {
    if pair.len() == 2 && pair[0].is_ascii_digit() && pair[1].is_ascii_digit() {
        Some(i64::from(pair[0] - b'0') * 10 + i64::from(pair[1] - b'0'))
    } else {
        None
    }
}

fn decimal_byte_index(value: &str, decimal_sep: char) -> Option<usize> {
    value.rfind(decimal_sep).or_else(|| value.rfind('\u{066b}'))
}

fn compare_numeric_strings(value: &str, previous: &str, decimal_sep: char) -> i8 {
    if let (Some(a), Some(b)) = (
        canonical_digits(value, decimal_sep),
        canonical_digits(previous, decimal_sep),
    ) {
        return cmp_canonical_decimals(&a, &b);
    }
    let left: String = value
        .chars()
        .filter(|&c| decimal_digit_value(c) >= 0)
        .skip_while(|&c| c == '0')
        .collect();
    let right: String = previous
        .chars()
        .filter(|&c| decimal_digit_value(c) >= 0)
        .skip_while(|&c| c == '0')
        .collect();
    match left.len().cmp(&right.len()).then_with(|| left.cmp(&right)) {
        Ordering::Less => -1,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    }
}

fn canonical_digits(s: &str, decimal_sep: char) -> Option<(String, String)> {
    let (int_part, frac_part) = match decimal_byte_index(s, decimal_sep) {
        Some(pos) => {
            let sep_len = s[pos..].chars().next()?.len_utf8();
            (&s[..pos], &s[pos + sep_len..])
        }
        None => (s, ""),
    };
    let int_digits = collect_canonical_int(int_part)?;
    let mut frac_digits = String::with_capacity(frac_part.len());
    for ch in frac_part.chars() {
        let d = decimal_digit_value(ch);
        let c = char::from(b'0' + u8::try_from(d).ok()?);
        frac_digits.push(c);
    }
    while frac_digits.ends_with('0') {
        frac_digits.pop();
    }
    Some((int_digits, frac_digits))
}

fn collect_canonical_int(int_part: &str) -> Option<String> {
    let mut int_digits = String::with_capacity(int_part.len());
    for ch in int_part.chars() {
        let d = decimal_digit_value(ch);
        if d >= 0 {
            let c = char::from(b'0' + u8::try_from(d).ok()?);
            if !(int_digits.is_empty() && c == '0') {
                int_digits.push(c);
            }
        } else if !is_number_separator(ch) {
            return None;
        }
    }
    Some(int_digits)
}

fn cmp_canonical_decimals(a: &(String, String), b: &(String, String)) -> i8 {
    match a
        .0
        .len()
        .cmp(&b.0.len())
        .then_with(|| a.0.cmp(&b.0))
        .then_with(|| a.1.cmp(&b.1))
    {
        Ordering::Less => -1,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    }
}

fn emit_static_run(
    slice: &str,
    utf16_start: usize,
    group: u16,
    emit: &mut impl FnMut(NumberFlowPart),
) {
    let mut utf16_off = utf16_start;
    for (slot_idx, ch) in slice.chars().enumerate() {
        emit(NumberFlowPart {
            kind: NumberFlowKind::Static,
            radix: 10,
            digit: -1,
            trend: 0,
            group,
            slot: u16::try_from(slot_idx).unwrap_or(u16::MAX),
            char_index: i32::try_from(utf16_off).unwrap_or(i32::MAX),
            codepoint: ch,
        });
        utf16_off += ch.len_utf16();
    }
}

#[derive(Clone, Copy)]
struct SpanEmitCtx {
    group: u16,
    trend: i8,
    clock: bool,
    decimal_sep: char,
}

fn emit_number_span(
    text: &str,
    span: NumberSpan,
    ctx: SpanEmitCtx,
    emit: &mut impl FnMut(NumberFlowPart),
) {
    let slice = &text[span.byte_start..span.byte_end];
    let decimal_at = decimal_byte_index(slice, ctx.decimal_sep);
    let integer_prefix = decimal_at.map_or(slice, |pos| &slice[..pos]);
    let integer_digits = integer_prefix
        .chars()
        .filter(|&c| decimal_digit_value(c) >= 0)
        .count();

    let (mut int_seen, mut frac_idx, mut sep_idx) = (0usize, 0usize, 0usize);
    let mut utf16_off = span.utf16_start;
    for (byte_rel, ch) in slice.char_indices() {
        let digit = decimal_digit_value(ch);
        let (kind, slot) = classify_span_char(
            digit,
            byte_rel,
            (decimal_at, integer_digits),
            (&mut int_seen, &mut frac_idx, &mut sep_idx),
        );
        let radix = if ctx.clock && ctx.group > 0 && byte_rel == 0 {
            6
        } else {
            10
        };
        emit(NumberFlowPart {
            kind,
            radix,
            digit,
            trend: ctx.trend,
            group: ctx.group,
            slot: u16::try_from(slot).unwrap_or(u16::MAX),
            char_index: i32::try_from(utf16_off).unwrap_or(i32::MAX),
            codepoint: ch,
        });
        utf16_off += ch.len_utf16();
    }
}

fn classify_span_char(
    digit: i8,
    byte_rel: usize,
    layout: (Option<usize>, usize),
    counters: (&mut usize, &mut usize, &mut usize),
) -> (NumberFlowKind, usize) {
    let (decimal_at, integer_digits) = layout;
    let (int_seen, frac_idx, sep_idx) = counters;
    if digit < 0 {
        let s = *sep_idx;
        *sep_idx += 1;
        (NumberFlowKind::Separator, s)
    } else if decimal_at.is_some_and(|pos| byte_rel > pos) {
        let f = *frac_idx;
        *frac_idx += 1;
        (NumberFlowKind::Fraction, f)
    } else {
        *int_seen += 1;
        (NumberFlowKind::Integer, integer_digits - *int_seen)
    }
}

/// Tokenizes `text` against `previous` into stable place-value [`NumberFlowPart`] items.
pub fn number_flow_split(
    text: &str,
    previous: &str,
    decimal_sep: char,
    out: &mut Vec<NumberFlowPart>,
) {
    out.clear();
    number_flow_split_into(text, previous, decimal_sep, |part| out.push(part));
}

/// Tokenizes `text` against `previous` into a caller sink without forcing heap `Vec` output.
pub fn number_flow_split_into(
    text: &str,
    previous: &str,
    decimal_sep: char,
    mut emit: impl FnMut(NumberFlowPart),
) {
    if text.is_empty() {
        return;
    }
    let (mut old_spans, mut cur_spans) = (Vec::new(), Vec::new());
    find_number_spans(previous, &mut old_spans);
    find_number_spans(text, &mut cur_spans);
    let clock_info = detect_clock_trend(text, previous);
    let (mut byte_end, mut utf16_end) = (0usize, 0usize);
    for (group_idx, &span) in cur_spans.iter().enumerate() {
        let group = u16::try_from(group_idx).unwrap_or(u16::MAX);
        if span.byte_start > byte_end {
            emit_static_run(
                &text[byte_end..span.byte_start],
                utf16_end,
                group,
                &mut emit,
            );
        }
        emit_span_with_trend(
            (text, previous),
            (span, old_spans.get(group_idx)),
            (group, clock_info, decimal_sep),
            &mut emit,
        );
        byte_end = span.byte_end;
        utf16_end = span.utf16_start + text[span.byte_start..span.byte_end].encode_utf16().count();
    }
    if byte_end < text.len() {
        let tail_group = u16::try_from(cur_spans.len()).unwrap_or(u16::MAX);
        emit_static_run(&text[byte_end..], utf16_end, tail_group, &mut emit);
    }
}

fn emit_span_with_trend(
    texts: (&str, &str),
    spans: (NumberSpan, Option<&NumberSpan>),
    meta: (u16, Option<i8>, char),
    emit: &mut impl FnMut(NumberFlowPart),
) {
    let (group, clock_info, decimal_sep) = meta;
    let ctx = SpanEmitCtx {
        group,
        trend: compute_span_trend(texts, spans, clock_info, decimal_sep),
        clock: clock_info.is_some(),
        decimal_sep,
    };
    emit_number_span(texts.0, spans.0, ctx, emit);
}

fn detect_clock_trend(text: &str, previous: &str) -> Option<i8> {
    let (cur_v, prev_v) = (parse_clock_value(text)?, parse_clock_value(previous)?);
    Some(match cur_v.cmp(&prev_v) {
        Ordering::Less => -1,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    })
}

fn compute_span_trend(
    texts: (&str, &str),
    spans: (NumberSpan, Option<&NumberSpan>),
    clock_info: Option<i8>,
    decimal_sep: char,
) -> i8 {
    let (text, previous) = texts;
    let (span, old_span) = spans;
    let mut trend = if let Some(clock_trend) = clock_info {
        clock_trend
    } else if let Some(prev) = old_span {
        compare_numeric_strings(
            &text[span.byte_start..span.byte_end],
            &previous[prev.byte_start..prev.byte_end],
            decimal_sep,
        )
    } else {
        0
    };
    if let Some(prev_ch) = text[..span.byte_start].chars().next_back()
        && (prev_ch == '-' || prev_ch == '\u{2212}')
    {
        trend = -trend;
    }
    trend
}

/// Computes the target wheel position for `digit` rolling from `current` in `radix` with `trend`.
#[must_use]
pub fn number_flow_destination(current: f64, digit: i32, trend: i32, radix: i32) -> f64 {
    let r = f64::from(radix);
    let d = f64::from(digit);
    let cycle = (current / r).floor() * r;
    let mut target = cycle + d;
    if trend > 0 && target < current - 0.001 {
        target += r;
    } else if trend < 0 && target > current + 0.001 {
        target -= r;
    } else if trend == 0 {
        target += ((current - target) / r).round_ties_even() * r;
    }
    target
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn number_flow_non_numeric_and_carry_match_baseline() {
        let mut parts = Vec::new();
        number_flow_split("", "", '.', &mut parts);
        assert_eq!(parts, []);

        number_flow_split("abc", "def", '.', &mut parts);
        let keys: Vec<String> = parts.iter().map(NumberFlowPart::legacy_key).collect();
        assert_eq!(keys, ["s:0:0", "s:0:1", "s:0:2"]);

        number_flow_split("100", "99", '.', &mut parts);
        let keys: Vec<String> = parts.iter().map(NumberFlowPart::legacy_key).collect();
        assert_eq!(keys, ["n:0:i:2", "n:0:i:1", "n:0:i:0"]);
        assert!(parts.iter().all(|p| p.trend == 1));
    }

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]

        #[test]
        fn number_flow_destination_lands_on_congruent_digit(
            current in -100.0f64..100.0,
            digit in 0i32..10,
            trend in -1i32..=1,
        ) {
            let target = number_flow_destination(current, digit, trend, 10);
            prop_assert!(target.is_finite());
            #[allow(
                clippy::cast_possible_truncation,
                reason = "current is bounded in [-100, 100] so target.round() fits easily in i64"
            )]
            let rem = (target.round() as i64).rem_euclid(10);
            prop_assert_eq!(rem, i64::from(digit));
        }
    }
}
