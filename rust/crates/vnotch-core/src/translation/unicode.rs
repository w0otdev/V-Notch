//! Pure safe Unicode classification and text-trimming helpers matching `Utf16Text.h`.

use crate::settings::unicode_tables::{is_letter_or_digit, is_non_spacing_mark};

/// Sorted BMP non-ASCII `Nd` (`Decimal_Digit_Number`) 10-digit block bases.
const NON_ASCII_ND_BASES: [u16; 36] = [
    0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6, 0x0D66,
    0x0DE6, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80, 0x1A90,
    0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0, 0xFF10,
];

/// Sorted BMP `Nl | No` ranges matching `kUnicodeNlNoRanges` in `Utf16Text.h`.
const NL_NO_RANGES: [(u16, u16); 33] = [
    (0x00B2, 0x00B3),
    (0x00B9, 0x00B9),
    (0x00BC, 0x00BE),
    (0x09F4, 0x09F9),
    (0x0B72, 0x0B77),
    (0x0BF0, 0x0BF2),
    (0x0C78, 0x0C7E),
    (0x0D58, 0x0D5E),
    (0x0D70, 0x0D78),
    (0x0F2A, 0x0F33),
    (0x1369, 0x137C),
    (0x16EE, 0x16F0),
    (0x17F0, 0x17F9),
    (0x19DA, 0x19DA),
    (0x2070, 0x2070),
    (0x2074, 0x2079),
    (0x2080, 0x2089),
    (0x2150, 0x2182),
    (0x2185, 0x2189),
    (0x2460, 0x249B),
    (0x24EA, 0x24FF),
    (0x2776, 0x2793),
    (0x2CFD, 0x2CFD),
    (0x3007, 0x3007),
    (0x3021, 0x3029),
    (0x3038, 0x303A),
    (0x3192, 0x3195),
    (0x3220, 0x3229),
    (0x3248, 0x324F),
    (0x3251, 0x325F),
    (0x3280, 0x3289),
    (0x32B1, 0x32BF),
    (0xA6E6, 0xA6EF),
];

/// Sorted BMP `Sc` (`Currency_Symbol`) ranges matching `kCurrencySymbolRanges` in `Utf16Text.h`.
const CURRENCY_SYMBOL_RANGES: [(u16, u16); 17] = [
    (0x00A2, 0x00A5),
    (0x058F, 0x058F),
    (0x060B, 0x060B),
    (0x07FE, 0x07FF),
    (0x09F2, 0x09F3),
    (0x09FB, 0x09FB),
    (0x0AF1, 0x0AF1),
    (0x0BF9, 0x0BF9),
    (0x0E3F, 0x0E3F),
    (0x17DB, 0x17DB),
    (0x20A0, 0x20C0),
    (0xA838, 0xA838),
    (0xFDFC, 0xFDFC),
    (0xFE69, 0xFE69),
    (0xFF04, 0xFF04),
    (0xFFE0, 0xFFE1),
    (0xFFE5, 0xFFE6),
];

fn in_u16_ranges(ch: char, ranges: &[(u16, u16)]) -> bool {
    let Ok(code) = u16::try_from(ch as u32) else {
        return false;
    };
    ranges
        .binary_search_by(|&(lo, hi)| {
            if code < lo {
                std::cmp::Ordering::Greater
            } else if code > hi {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// Returns `true` if `ch` is whitespace per `vnotch::is_unicode_whitespace`.
#[must_use]
pub const fn is_unicode_whitespace(ch: char) -> bool {
    if ch <= ' ' {
        return ch == ' ' || (ch >= '\t' && ch <= '\r');
    }
    matches!(
        ch,
        '\u{0085}' | '\u{00A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

/// Trims leading and trailing Unicode whitespace matching `vnotch::trim_view`.
#[must_use]
pub fn trim_unicode(s: &str) -> &str {
    s.trim_matches(is_unicode_whitespace)
}

/// Trims leading Unicode whitespace matching `vnotch::trim_start_view`.
#[must_use]
pub fn trim_start_unicode(s: &str) -> &str {
    s.trim_start_matches(is_unicode_whitespace)
}

/// Returns `true` if `ch` is a decimal digit (`Nd`) in the BMP table.
#[must_use]
pub fn is_nd_digit(ch: char) -> bool {
    if ch.is_ascii() {
        return ch.is_ascii_digit();
    }
    let Ok(code) = u16::try_from(ch as u32) else {
        return false;
    };
    NON_ASCII_ND_BASES
        .binary_search_by(|&base| {
            if code < base {
                std::cmp::Ordering::Greater
            } else if code > base + 9 {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// Returns `true` if `ch` is a Unicode letter matching `Utf16Text::is_unicode_letter`.
#[must_use]
pub fn is_unicode_letter(ch: char) -> bool {
    if ch.is_ascii() {
        return ch.is_ascii_alphabetic();
    }
    is_letter_or_digit(ch) && !is_nd_digit(ch)
}

/// Returns `true` if `ch` is a Unicode number (`Nd | Nl | No`).
#[must_use]
pub fn is_unicode_number(ch: char) -> bool {
    if is_nd_digit(ch) {
        return true;
    }
    if ch.is_ascii() {
        return false;
    }
    let code = ch as u32;
    if (0xA830..=0xA835).contains(&code) {
        return true;
    }
    in_u16_ranges(ch, &NL_NO_RANGES)
}

/// Returns `true` if `ch` is a Unicode currency symbol (`\p{Sc}`).
#[must_use]
pub fn is_currency_symbol(ch: char) -> bool {
    if ch == '$' {
        return true;
    }
    if ch.is_ascii() {
        return false;
    }
    in_u16_ranges(ch, &CURRENCY_SYMBOL_RANGES)
}

/// Returns `true` if `ch` is a connector punctuation character (`\p{Pc}`).
#[must_use]
pub const fn is_connector_punct(ch: char) -> bool {
    matches!(
        ch,
        '_' | '\u{203F}' | '\u{2040}' | '\u{2054}' | '\u{FE33}' | '\u{FE34}' | '\u{FE4D}'
            ..='\u{FE4F}' | '\u{FF3F}'
    )
}

/// Returns `true` if `ch` is a `.NET` regex `\w` word character.
#[must_use]
pub fn is_regex_word_char(ch: char) -> bool {
    if ch.is_ascii() {
        return ch.is_ascii_alphanumeric() || ch == '_';
    }
    is_letter_or_digit(ch) || is_non_spacing_mark(ch) || is_connector_punct(ch)
}

/// Returns `true` if `ch` is a letter, digit, `'_'`, or non-spacing mark.
#[must_use]
pub fn is_meaning_word_char(ch: char) -> bool {
    if ch.is_ascii() {
        return ch.is_ascii_alphanumeric() || ch == '_';
    }
    is_letter_or_digit(ch) || is_non_spacing_mark(ch)
}

/// Simple 1:1 invariant lowercase folding for single characters.
#[must_use]
pub fn to_lower_invariant_char(ch: char) -> char {
    if ch.is_ascii() {
        return ch.to_ascii_lowercase();
    }
    ch.to_lowercase().next().unwrap_or(ch)
}

/// Case-insensitive Unicode equality matching invariant 1:1 character folding.
#[must_use]
pub fn equals_unicode_icase(a: &str, b: &str) -> bool {
    let mut ia = a.chars().map(to_lower_invariant_char);
    let mut ib = b.chars().map(to_lower_invariant_char);
    loop {
        match (ia.next(), ib.next()) {
            (Some(ca), Some(cb)) if ca == cb => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

/// Case-insensitive ASCII equality.
#[must_use]
pub fn equals_ascii_icase(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}
