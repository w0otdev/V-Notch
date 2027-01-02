//! Navigation tab drag-reordering math and deduplicated CSV token parsing.

use crate::error::VnCoreError;
use crate::platform::geometry::round_to_i32_ties_even;

/// Default comma-separated navigation tab order.
pub const DEFAULT_NAV_TABS: &str = "Media,Secondary,Timer,AudioMixer,Camera,AiUsage,Notes";

/// Canonical supported navigation tab keys in default order.
pub const SUPPORTED_NAV_TAB_KEYS: [&str; 7] = [
    "Media",
    "Secondary",
    "Timer",
    "AudioMixer",
    "Camera",
    "AiUsage",
    "Notes",
];

const HYSTERESIS_BAND_FACTOR: f64 = 0.55;
const HYSTERESIS_ROUND_OFFSET: f64 = 0.45;

/// Byte or code-unit slice describing a trimmed unique navigation tab token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NavTabTokenSlice {
    /// Start offset in the input buffer.
    pub offset: usize,
    /// Length of the token in bytes (UTF-8) or code units (UTF-16).
    pub length: usize,
}

/// Returns whether a UTF-16 code unit matches .NET/Win32 Unicode whitespace.
#[must_use]
pub const fn is_unicode_whitespace_u16(ch: u16) -> bool {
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

/// Returns whether a Unicode scalar matches .NET/Win32 Unicode whitespace.
#[must_use]
pub fn is_unicode_whitespace_char(ch: char) -> bool {
    u16::try_from(u32::from(ch)).is_ok_and(is_unicode_whitespace_u16)
}

/// Calculates the target navigation slot index with 55% hysteresis around `current_target`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `total_slots <= 0`, `pitch <= 0.0`, or inputs are non-finite.
pub fn calculate_target_slot_hysteresis(
    current_target: i32,
    visual_pos: f64,
    pitch: f64,
    total_slots: i32,
) -> Result<i32, VnCoreError> {
    if total_slots <= 0 || !pitch.is_finite() || pitch <= 0.0 || !visual_pos.is_finite() {
        return Err(VnCoreError::InvalidArg(
            "hysteresis requires positive total_slots and finite positive pitch",
        ));
    }
    let current_center = f64::from(current_target) * pitch;
    let diff = visual_pos - current_center;
    let proposed = if diff > pitch * HYSTERESIS_BAND_FACTOR {
        round_to_i32_ties_even(((visual_pos + pitch * HYSTERESIS_ROUND_OFFSET) / pitch).floor())
    } else if diff < -pitch * HYSTERESIS_BAND_FACTOR {
        round_to_i32_ties_even(((visual_pos - pitch * HYSTERESIS_ROUND_OFFSET) / pitch).ceil())
    } else {
        current_target
    };
    Ok(proposed.clamp(0, total_slots - 1))
}

/// Computes horizontal displacement offset for neighbor slot `index` during a drag from `initial_slot` to `target_slot`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `pitch` is non-finite.
pub fn calculate_neighbor_offset(
    index: i32,
    initial_slot: i32,
    target_slot: i32,
    pitch: f64,
) -> Result<f64, VnCoreError> {
    if !pitch.is_finite() {
        return Err(VnCoreError::InvalidArg(
            "neighbor offset pitch must be finite",
        ));
    }
    if target_slot < initial_slot && index >= target_slot && index < initial_slot {
        return Ok(pitch);
    }
    if target_slot > initial_slot && index > initial_slot && index <= target_slot {
        return Ok(-pitch);
    }
    Ok(0.0)
}

fn eq_ignore_case_str(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }
    let mut ia = a.chars().flat_map(char::to_lowercase);
    let mut ib = b.chars().flat_map(char::to_lowercase);
    loop {
        match (ia.next(), ib.next()) {
            (Some(ca), Some(cb)) if ca == cb => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

const fn to_ascii_lower_u16(c: u16) -> u16 {
    if c >= b'A' as u16 && c <= b'Z' as u16 {
        c + 32
    } else {
        c
    }
}

fn eq_ignore_case_u16(a: &[u16], b: &[u16]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let both_ascii = a.iter().all(|&c| c < 0x80) && b.iter().all(|&c| c < 0x80);
    if both_ascii {
        return a
            .iter()
            .zip(b)
            .all(|(&ca, &cb)| to_ascii_lower_u16(ca) == to_ascii_lower_u16(cb));
    }
    let mut ia = char::decode_utf16(a.iter().copied())
        .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
        .flat_map(char::to_lowercase);
    let mut ib = char::decode_utf16(b.iter().copied())
        .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
        .flat_map(char::to_lowercase);
    loop {
        match (ia.next(), ib.next()) {
            (Some(ca), Some(cb)) if ca == cb => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

const fn is_ascii_ws_byte(b: u8) -> bool {
    b == b' ' || (b >= 0x09 && b <= 0x0D)
}

fn trim_ws_span_utf8(raw: &str, mut start: usize, mut end: usize) -> Option<(usize, usize)> {
    let bytes = raw.as_bytes();
    while start < end && bytes[start] < 0x80 && is_ascii_ws_byte(bytes[start]) {
        start += 1;
    }
    if start < end && bytes[start] >= 0x80 {
        let trimmed = raw[start..end].trim_start_matches(is_unicode_whitespace_char);
        start = end - trimmed.len();
    }
    while end > start && bytes[end - 1] < 0x80 && is_ascii_ws_byte(bytes[end - 1]) {
        end -= 1;
    }
    if end > start && bytes[end - 1] >= 0x80 {
        let trimmed = raw[start..end].trim_end_matches(is_unicode_whitespace_char);
        end = start + trimmed.len();
    }
    (start < end).then_some((start, end - start))
}

fn is_dup_token_utf8(
    raw: &str,
    all_ascii: bool,
    seen: &[NavTabTokenSlice],
    tok: NavTabTokenSlice,
) -> bool {
    let bytes = raw.as_bytes();
    if all_ascii {
        let tok_b = &bytes[tok.offset..tok.offset + tok.length];
        seen.iter()
            .any(|s| bytes[s.offset..s.offset + s.length].eq_ignore_ascii_case(tok_b))
    } else {
        let tok_s = &raw[tok.offset..tok.offset + tok.length];
        seen.iter()
            .any(|s| eq_ignore_case_str(&raw[s.offset..s.offset + s.length], tok_s))
    }
}

/// Parses trimmed, case-insensitively deduplicated CSV token spans from UTF-8 text into `out_slices`.
///
/// # Errors
/// Returns [`VnCoreError::BufferTooSmall`] if unique tokens exceed `out_slices.len()`.
pub fn parse_unique_tokens_utf8_into(
    raw: &str,
    out_slices: &mut [NavTabTokenSlice],
) -> Result<usize, VnCoreError> {
    if raw.is_empty() {
        return Ok(0);
    }
    let bytes = raw.as_bytes();
    let all_ascii = raw.is_ascii();
    let mut written = 0usize;
    let mut pos = 0usize;
    while pos < bytes.len() {
        let comma = memchr::memchr(b',', &bytes[pos..]).map_or(bytes.len(), |rel| pos + rel);
        if let Some((offset, length)) = trim_ws_span_utf8(raw, pos, comma) {
            let tok = NavTabTokenSlice { offset, length };
            if !is_dup_token_utf8(raw, all_ascii, &out_slices[..written], tok) {
                if written >= out_slices.len() {
                    let req = u32::try_from(parse_unique_tokens(raw).len()).unwrap_or(u32::MAX);
                    return Err(VnCoreError::BufferTooSmall { required: req });
                }
                out_slices[written] = tok;
                written += 1;
            }
        }
        pos = comma + 1;
    }
    Ok(written)
}

/// Parses trimmed, case-insensitively deduplicated CSV token spans from UTF-16 code units into `out_slices`.
///
/// # Errors
/// Returns [`VnCoreError::BufferTooSmall`] if unique tokens exceed `out_slices.len()`.
pub fn parse_unique_tokens_utf16_into(
    raw: &[u16],
    out_slices: &mut [NavTabTokenSlice],
) -> Result<usize, VnCoreError> {
    if raw.is_empty() {
        return Ok(0);
    }
    let mut written = 0usize;
    let mut pos = 0usize;
    while pos < raw.len() {
        let comma = raw[pos..]
            .iter()
            .position(|&c| c == u16::from(b','))
            .map_or(raw.len(), |rel| pos + rel);
        let slice = trim_u16_range(raw, pos, comma);
        pos = comma + 1;
        if let Some((start, len)) = slice
            && !out_slices[..written].iter().any(|s| {
                eq_ignore_case_u16(
                    &raw[s.offset..s.offset + s.length],
                    &raw[start..start + len],
                )
            })
        {
            if written >= out_slices.len() {
                let req = u32::try_from(written + 1).unwrap_or(u32::MAX);
                return Err(VnCoreError::BufferTooSmall { required: req });
            }
            out_slices[written] = NavTabTokenSlice {
                offset: start,
                length: len,
            };
            written += 1;
        }
    }
    Ok(written)
}

fn trim_u16_range(raw: &[u16], mut start: usize, mut end: usize) -> Option<(usize, usize)> {
    while start < end && is_unicode_whitespace_u16(raw[start]) {
        start += 1;
    }
    while end > start && is_unicode_whitespace_u16(raw[end - 1]) {
        end -= 1;
    }
    (end > start).then_some((start, end - start))
}

/// Parses trimmed, case-insensitively deduplicated CSV tokens from UTF-8 input.
#[must_use]
pub fn parse_unique_tokens(raw: &str) -> Vec<&str> {
    let mut result = Vec::new();
    for part in raw.split(',') {
        let trimmed = part.trim_matches(is_unicode_whitespace_char);
        if !trimmed.is_empty() && !result.iter().any(|&ex| eq_ignore_case_str(ex, trimmed)) {
            result.push(trimmed);
        }
    }
    result
}

/// Resolves the complete ordered list of navigation tab keys, appending any missing `known_keys`.
#[must_use]
pub fn resolve_full_nav_tab_order(
    raw_order: Option<&str>,
    known_keys: Option<&[&str]>,
) -> Vec<String> {
    let source = raw_order.unwrap_or(DEFAULT_NAV_TABS);
    let mut tokens: Vec<String> = parse_unique_tokens(source)
        .into_iter()
        .map(str::to_owned)
        .collect();
    for &key in known_keys.unwrap_or(&SUPPORTED_NAV_TAB_KEYS) {
        if !tokens
            .iter()
            .any(|existing| eq_ignore_case_str(existing, key))
        {
            tokens.push(key.to_owned());
        }
    }
    tokens
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn parse_unique_tokens_handles_large_csv() {
        let huge: String = (0..64)
            .map(|i| format!("Tab{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let parsed = parse_unique_tokens(&huge);
        assert_eq!(parsed.len(), 64);
        assert_eq!(parsed[0], "Tab0");
        assert_eq!(parsed[63], "Tab63");
    }

    #[test]
    fn parse_unique_tokens_utf16_reports_buffer_too_small() {
        let raw: Vec<u16> = "Media,Timer".encode_utf16().collect();
        let mut out = [NavTabTokenSlice::default(); 1];
        let err = parse_unique_tokens_utf16_into(&raw, &mut out);
        assert!(matches!(err, Err(VnCoreError::BufferTooSmall { .. })));
    }

    #[test]
    fn parse_unique_tokens_utf8_reports_exact_required_count_when_too_small() {
        let huge: String = (0..70)
            .map(|i| format!("Tab{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let mut out = [NavTabTokenSlice::default(); 64];
        let err = parse_unique_tokens_utf8_into(&huge, &mut out);
        assert!(matches!(
            err,
            Err(VnCoreError::BufferTooSmall { required: 70 })
        ));
    }

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]

        #[test]
        fn hysteresis_output_always_within_slot_bounds(
            cur in 0i32..12,
            pos in -1000.0f64..1000.0,
            pitch in 1.0f64..200.0,
            total in 1i32..16,
        ) {
            let slot = calculate_target_slot_hysteresis(cur, pos, pitch, total).unwrap();
            prop_assert!((0..total).contains(&slot));
        }

        #[test]
        fn unique_tokens_never_contains_empty_or_case_duplicates(
            s in "[A-Za-z0-9 ,\\t]{0,128}"
        ) {
            let toks = parse_unique_tokens(&s);
            for i in 0..toks.len() {
                prop_assert!(!toks[i].is_empty());
                for j in (i + 1)..toks.len() {
                    prop_assert!(!toks[i].eq_ignore_ascii_case(toks[j]));
                }
            }
        }
    }
}
