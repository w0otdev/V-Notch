//! Pure stateless string normalization and scoring helpers shared by `CatalogParser`
//! and Wave-4 media/lyrics modules.

use unicode_normalization::UnicodeNormalization;

const TICKS_PER_SECOND: i64 = 10_000_000;

/// Unicode `Mn` (`Nonspacing_Mark`) BMP ranges matching `Native/vnotch_unicode_tables.h`.
const UNICODE_MN_RANGES: &[(u16, u16)] = &[
    (0x0300, 0x036F),
    (0x0483, 0x0487),
    (0x0591, 0x05BD),
    (0x05BF, 0x05BF),
    (0x05C1, 0x05C2),
    (0x05C4, 0x05C5),
    (0x05C7, 0x05C7),
    (0x0610, 0x061A),
    (0x064B, 0x065F),
    (0x0670, 0x0670),
    (0x06D6, 0x06DC),
    (0x06DF, 0x06E4),
    (0x06E7, 0x06E8),
    (0x06EA, 0x06ED),
    (0x0711, 0x0711),
    (0x0730, 0x074A),
    (0x07A6, 0x07B0),
    (0x07EB, 0x07F3),
    (0x07FD, 0x07FD),
    (0x0816, 0x0819),
    (0x081B, 0x0823),
    (0x0825, 0x0827),
    (0x0829, 0x082D),
    (0x0859, 0x085B),
    (0x0897, 0x089F),
    (0x08CA, 0x08E1),
    (0x08E3, 0x0902),
    (0x093A, 0x093A),
    (0x093C, 0x093C),
    (0x0941, 0x0948),
    (0x094D, 0x094D),
    (0x0951, 0x0957),
    (0x0962, 0x0963),
    (0x0981, 0x0981),
    (0x09BC, 0x09BC),
    (0x09C1, 0x09C4),
    (0x09CD, 0x09CD),
    (0x09E2, 0x09E3),
    (0x09FE, 0x09FE),
    (0x0A01, 0x0A02),
    (0x0A3C, 0x0A3C),
    (0x0A41, 0x0A42),
    (0x0A47, 0x0A48),
    (0x0A4B, 0x0A4D),
    (0x0A51, 0x0A51),
    (0x0A70, 0x0A71),
    (0x0A75, 0x0A75),
    (0x0A81, 0x0A82),
    (0x0ABC, 0x0ABC),
    (0x0AC1, 0x0AC5),
    (0x0AC7, 0x0AC8),
    (0x0ACD, 0x0ACD),
    (0x0AE2, 0x0AE3),
    (0x0AFA, 0x0AFF),
    (0x0B01, 0x0B01),
    (0x0B3C, 0x0B3C),
    (0x0B3F, 0x0B3F),
    (0x0B41, 0x0B44),
    (0x0B4D, 0x0B4D),
    (0x0B55, 0x0B56),
    (0x0B62, 0x0B63),
    (0x0B82, 0x0B82),
    (0x0BC0, 0x0BC0),
    (0x0BCD, 0x0BCD),
    (0x0C00, 0x0C00),
    (0x0C04, 0x0C04),
    (0x0C3C, 0x0C3C),
    (0x0C3E, 0x0C40),
    (0x0C46, 0x0C48),
    (0x0C4A, 0x0C4D),
    (0x0C55, 0x0C56),
    (0x0C62, 0x0C63),
    (0x0C81, 0x0C81),
    (0x0CBC, 0x0CBC),
    (0x0CBF, 0x0CBF),
    (0x0CC6, 0x0CC6),
    (0x0CCC, 0x0CCD),
    (0x0CE2, 0x0CE3),
    (0x0D00, 0x0D01),
    (0x0D3B, 0x0D3C),
    (0x0D41, 0x0D44),
    (0x0D4D, 0x0D4D),
    (0x0D62, 0x0D63),
    (0x0D81, 0x0D81),
    (0x0DCA, 0x0DCA),
    (0x0DD2, 0x0DD4),
    (0x0DD6, 0x0DD6),
    (0x0E31, 0x0E31),
    (0x0E34, 0x0E3A),
    (0x0E47, 0x0E4E),
    (0x0EB1, 0x0EB1),
    (0x0EB4, 0x0EBC),
    (0x0EC8, 0x0ECE),
    (0x0F18, 0x0F19),
    (0x0F35, 0x0F35),
    (0x0F37, 0x0F37),
    (0x0F39, 0x0F39),
    (0x0F71, 0x0F7E),
    (0x0F80, 0x0F84),
    (0x0F86, 0x0F87),
    (0x0F8D, 0x0F97),
    (0x0F99, 0x0FBC),
    (0x0FC6, 0x0FC6),
    (0x102D, 0x1030),
    (0x1032, 0x1037),
    (0x1039, 0x103A),
    (0x103D, 0x103E),
    (0x1058, 0x1059),
    (0x105E, 0x1060),
    (0x1071, 0x1074),
    (0x1082, 0x1082),
    (0x1085, 0x1086),
    (0x108D, 0x108D),
    (0x109D, 0x109D),
    (0x135D, 0x135F),
    (0x1712, 0x1714),
    (0x1732, 0x1733),
    (0x1752, 0x1753),
    (0x1772, 0x1773),
    (0x17B4, 0x17B5),
    (0x17B7, 0x17BD),
    (0x17C6, 0x17C6),
    (0x17C9, 0x17D3),
    (0x17DD, 0x17DD),
    (0x180B, 0x180D),
    (0x180F, 0x180F),
    (0x1885, 0x1886),
    (0x18A9, 0x18A9),
    (0x1920, 0x1922),
    (0x1927, 0x1928),
    (0x1932, 0x1932),
    (0x1939, 0x193B),
    (0x1A17, 0x1A18),
    (0x1A1B, 0x1A1B),
    (0x1A56, 0x1A56),
    (0x1A58, 0x1A5E),
    (0x1A60, 0x1A60),
    (0x1A62, 0x1A62),
    (0x1A65, 0x1A6C),
    (0x1A73, 0x1A7C),
    (0x1A7F, 0x1A7F),
    (0x1AB0, 0x1ABD),
    (0x1ABF, 0x1ADD),
    (0x1AE0, 0x1AEB),
    (0x1B00, 0x1B03),
    (0x1B34, 0x1B34),
    (0x1B36, 0x1B3A),
    (0x1B3C, 0x1B3C),
    (0x1B42, 0x1B42),
    (0x1B6B, 0x1B73),
    (0x1B80, 0x1B81),
    (0x1BA2, 0x1BA5),
    (0x1BA8, 0x1BA9),
    (0x1BAB, 0x1BAD),
    (0x1BE6, 0x1BE6),
    (0x1BE8, 0x1BE9),
    (0x1BED, 0x1BED),
    (0x1BEF, 0x1BF1),
    (0x1C2C, 0x1C33),
    (0x1C36, 0x1C37),
    (0x1CD0, 0x1CD2),
    (0x1CD4, 0x1CE0),
    (0x1CE2, 0x1CE8),
    (0x1CED, 0x1CED),
    (0x1CF4, 0x1CF4),
    (0x1CF8, 0x1CF9),
    (0x1DC0, 0x1DFF),
    (0x20D0, 0x20DC),
    (0x20E1, 0x20E1),
    (0x20E5, 0x20F0),
    (0x2CEF, 0x2CF1),
    (0x2D7F, 0x2D7F),
    (0x2DE0, 0x2DFF),
    (0x302A, 0x302D),
    (0x3099, 0x309A),
    (0xA66F, 0xA66F),
    (0xA674, 0xA67D),
    (0xA69E, 0xA69F),
    (0xA6F0, 0xA6F1),
    (0xA802, 0xA802),
    (0xA806, 0xA806),
    (0xA80B, 0xA80B),
    (0xA825, 0xA826),
    (0xA82C, 0xA82C),
    (0xA8C4, 0xA8C5),
    (0xA8E0, 0xA8F1),
    (0xA8FF, 0xA8FF),
    (0xA926, 0xA92D),
    (0xA947, 0xA951),
    (0xA980, 0xA982),
    (0xA9B3, 0xA9B3),
    (0xA9B6, 0xA9B9),
    (0xA9BC, 0xA9BD),
    (0xA9E5, 0xA9E5),
    (0xAA29, 0xAA2E),
    (0xAA31, 0xAA32),
    (0xAA35, 0xAA36),
    (0xAA43, 0xAA43),
    (0xAA4C, 0xAA4C),
    (0xAA7C, 0xAA7C),
    (0xAAB0, 0xAAB0),
    (0xAAB2, 0xAAB4),
    (0xAAB7, 0xAAB8),
    (0xAABE, 0xAABF),
    (0xAAC1, 0xAAC1),
    (0xAAEC, 0xAAED),
    (0xAAF6, 0xAAF6),
    (0xABE5, 0xABE5),
    (0xABE8, 0xABE8),
    (0xABED, 0xABED),
    (0xFB1E, 0xFB1E),
    (0xFE00, 0xFE0F),
    (0xFE20, 0xFE2F),
];

#[inline]
fn is_non_spacing_mark(ch: char) -> bool {
    let Ok(code) = u16::try_from(ch as u32) else {
        return false;
    };
    UNICODE_MN_RANGES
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

/// Normalizes a string for loose catalog matching (NFD, strip marks, `đ->d`, lowercase alphanumerics).
#[must_use]
pub fn normalize_for_loose_match(value: &str) -> String {
    if value.trim().is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(value.len());
    normalize_for_loose_match_into(value, &mut out);
    out
}

pub(crate) fn normalize_for_loose_match_into(value: &str, out: &mut String) {
    out.clear();
    if value.is_ascii() {
        out.reserve(value.len());
        normalize_loose_ascii_into(value, out);
        return;
    }
    if value.trim().is_empty() {
        return;
    }
    out.reserve(value.len());
    let mut last_was_space = false;
    for ch in value.nfd() {
        if is_non_spacing_mark(ch) {
            continue;
        }
        if ch.is_alphanumeric() {
            if ch == 'đ' || ch == 'Đ' {
                out.push('d');
            } else if ch.is_ascii() {
                out.push(ch.to_ascii_lowercase());
            } else {
                for lc in ch.to_lowercase() {
                    out.push(lc);
                }
            }
            last_was_space = false;
        } else if !last_was_space {
            out.push(' ');
            last_was_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
}

#[inline]
fn normalize_loose_ascii_into(value: &str, out: &mut String) {
    let mut last_was_space = false;
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() {
            out.push(char::from(b.to_ascii_lowercase()));
            last_was_space = false;
        } else if !last_was_space {
            out.push(' ');
            last_was_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
}

#[inline]
pub(crate) fn normalize_loose_ascii_bytes(value: &[u8], out: &mut Vec<u8>) {
    out.clear();
    out.reserve(value.len());
    let mut last_was_space = false;
    for &b in value {
        if b.is_ascii_alphanumeric() {
            out.push(b.to_ascii_lowercase());
            last_was_space = false;
        } else if !last_was_space {
            out.push(b' ');
            last_was_space = true;
        }
    }
    if out.last() == Some(&b' ') {
        out.pop();
    }
}

#[inline]
pub(crate) fn spotify_match_normalized_bytes(
    cand: &[u8],
    (exp, finder): (&[u8], &memchr::memmem::Finder<'_>),
    (exact, contains): (i32, i32),
) -> i32 {
    if cand.is_empty() || exp.is_empty() {
        return 0;
    }
    if cand == exp {
        return exact;
    }
    if cand.len() >= exp.len() && finder.find(cand).is_some() {
        contains
    } else {
        0
    }
}

/// Normalizes track or artist text for NetEase/QQ/Kugou lyrics matching (`vn_lyrics_normalize_for_matching`).
#[must_use]
pub fn lyrics_normalize_for_matching(value: &str) -> String {
    if value.trim().is_empty() {
        return String::new();
    }
    let stripped = strip_parentheticals(value);
    let mut filtered = String::with_capacity(stripped.len());
    let mut needs_recomp = false;
    for ch in stripped.nfd() {
        if ch == 'đ' || ch == 'Đ' {
            filtered.push('d');
            continue;
        }
        if !ch.is_ascii() && is_non_spacing_mark(ch) {
            continue;
        }
        filtered.push(ch);
        needs_recomp |= !ch.is_ascii();
    }
    let recomposed: String = if needs_recomp {
        filtered.nfc().collect()
    } else {
        filtered
    };
    collapse_ascii_alnum(&recomposed)
}

fn collapse_ascii_alnum(input: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let mut pending_space = false;
    for ch in input.chars() {
        let c = ch.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if pending_space {
                result.push(' ');
            }
            result.push(c);
            pending_space = false;
        } else {
            pending_space = !result.is_empty();
        }
    }
    result
}

fn strip_parentheticals(value: &str) -> String {
    if !value.bytes().any(|b| b == b'(' || b == b'[') {
        return value.to_owned();
    }
    let mut stripped = String::with_capacity(value.len());
    let mut rest = value;
    while !rest.is_empty() {
        let Some(ch) = rest.chars().next() else {
            break;
        };
        if (ch == '(' || ch == '[')
            && let Some(close_rel) = rest[1..].find([')', ']'])
        {
            rest = &rest[1 + close_rel + 1..];
            continue;
        }
        stripped.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    stripped
}

#[inline]
fn is_spotify_id(s: &str) -> bool {
    s.len() == 22 && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Extracts a 22-character Spotify track ID from a URI, URL, or bare ID (`vn_spotify_extract_track_id`).
#[inline]
#[must_use]
pub fn spotify_extract_track_id(val: &str) -> Option<&str> {
    if val.len() == 22 && is_spotify_id(val) {
        return Some(val);
    }
    if let Some(rem) = val.strip_prefix("spotify:track:") {
        let end = rem.find(['?', '/', '&']).unwrap_or(rem.len());
        let cand = &rem[..end];
        if is_spotify_id(cand) {
            return Some(cand);
        }
    }
    if val.trim().is_empty() {
        return None;
    }
    for prefix in ["spotify:track:", "/track/"] {
        if let Some(id) = extract_after_prefix(val, prefix) {
            return Some(id);
        }
    }
    is_spotify_id(val).then_some(val)
}

fn extract_after_prefix<'a>(val: &'a str, prefix: &str) -> Option<&'a str> {
    let idx = find_ascii_icase(val, prefix)?;
    let rem = &val[idx + prefix.len()..];
    let end = rem.find(['?', '/', '&']).unwrap_or(rem.len());
    let cand = &rem[..end];
    is_spotify_id(cand).then_some(cand)
}

fn find_ascii_icase(haystack: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    let hb = haystack.as_bytes();
    let nb = needle.as_bytes();
    if nb.len() > hb.len() {
        return None;
    }
    for i in 0..=(hb.len() - nb.len()) {
        if hb[i..i + nb.len()].eq_ignore_ascii_case(nb) {
            return Some(i);
        }
    }
    None
}

/// Returns `true` if `phrase` (length >= 3) appears as a space-delimited whole phrase in `text`.
#[must_use]
pub fn contains_whole_phrase(text: &str, phrase: &str) -> bool {
    if phrase.len() < 3 || text.len() < phrase.len() {
        return false;
    }
    let mut start = 0usize;
    while start <= text.len() - phrase.len() {
        let Some(rel) = text[start..].find(phrase) else {
            return false;
        };
        let pos = start + rel;
        let end = pos + phrase.len();
        let left_ok = pos == 0 || text.as_bytes()[pos - 1] == b' ';
        let right_ok = end == text.len() || text.as_bytes()[end] == b' ';
        if left_ok && right_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}

/// Computes normalized candidate score (`exact` / `contains` / `0`) (`vn_spotify_match_normalized_score`).
#[inline]
#[must_use]
pub fn spotify_match_normalized_score(cand: &str, exp: &str, exact: i32, contains: i32) -> i32 {
    if cand.is_empty() || exp.is_empty() {
        return 0;
    }
    if cand == exp {
        return exact;
    }
    if contains_whole_phrase(cand, exp) || contains_whole_phrase(exp, cand) {
        return contains;
    }
    0
}

/// Computes duration proximity score bonus/penalty (`vn_spotify_calculate_duration_score_delta`).
#[must_use]
pub fn spotify_calculate_duration_score_delta(cand_ticks: i64, exp_ticks: i64) -> i32 {
    #[allow(
        clippy::cast_precision_loss,
        reason = "Duration delta in ticks matches C++ double division"
    )]
    let delta_sec = ((cand_ticks - exp_ticks) as f64 / (TICKS_PER_SECOND as f64)).abs();
    if delta_sec <= 4.0 {
        12
    } else if delta_sec <= 12.0 {
        5
    } else if delta_sec > 45.0 {
        -15
    } else {
        0
    }
}

/// Inputs for formatting and scoring iTunes/Deezer artist strings (`vn_media_metadata_format_spotify_artists`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatSpotifyArtistsInput<'a> {
    /// Raw candidate artist string.
    pub raw_artist: &'a str,
    /// Expected primary artist string.
    pub primary_artist: &'a str,
    /// Candidate track title.
    pub cand_title: &'a str,
    /// Expected track title.
    pub exp_title: &'a str,
    /// Candidate duration in milliseconds.
    pub cand_dur_ms: i64,
    /// Expected duration in milliseconds.
    pub exp_dur_ms: i64,
}

/// Validates and formats iTunes/Deezer artist lists, returning `(formatted_artists, score)`.
#[must_use]
pub fn media_metadata_format_spotify_artists(
    input: &FormatSpotifyArtistsInput<'_>,
) -> Option<(String, i32)> {
    if input.raw_artist.is_empty()
        || input.primary_artist.is_empty()
        || input.cand_title.is_empty()
        || input.exp_title.is_empty()
    {
        return None;
    }

    let (title_score, title_feat) = validate_spotify_titles_and_duration(input)?;
    let norm_raw_artist = normalize_for_loose_match(input.raw_artist);
    let norm_primary = normalize_for_loose_match(input.primary_artist);
    if !matches_primary_artist(&norm_raw_artist, &norm_primary) {
        return None;
    }

    let combined_raw = append_missing_feat(input.raw_artist, &norm_raw_artist, &title_feat);
    let primary_has_amp = input.primary_artist.contains(" & ");
    let formatted = format_artist_separators(&combined_raw, primary_has_amp);
    let trimmed = formatted.trim();
    if !verify_formatted_primary(trimmed, &norm_primary, primary_has_amp) {
        return None;
    }
    Some((trimmed.to_owned(), title_score + 35))
}

fn validate_spotify_titles_and_duration(
    input: &FormatSpotifyArtistsInput<'_>,
) -> Option<(i32, String)> {
    let mut duration_bonus = 0;
    if input.cand_dur_ms > 0 && input.exp_dur_ms > 0 {
        let diff_ms = (input.cand_dur_ms - input.exp_dur_ms).abs();
        if diff_ms > 4000 {
            return None;
        }
        duration_bonus = if diff_ms <= 1500 { 25 } else { 10 };
    }
    let (stripped_cand, title_feat) = extract_featuring_from_title(input.cand_title);
    let (stripped_exp, _) = extract_featuring_from_title(input.exp_title);
    let norm_cand_full = normalize_for_loose_match(input.cand_title);
    let norm_cand_stripped = normalize_for_loose_match(&stripped_cand);
    let norm_exp_full = normalize_for_loose_match(input.exp_title);
    let norm_exp_stripped = normalize_for_loose_match(&stripped_exp);
    if norm_cand_stripped.is_empty() || norm_exp_stripped.is_empty() {
        return None;
    }
    if norm_cand_full != norm_exp_full && norm_cand_stripped != norm_exp_stripped {
        return None;
    }
    if has_extra_version_tag(&norm_cand_full, &norm_exp_full) {
        return None;
    }
    let base_score = if norm_cand_full == norm_exp_full {
        105
    } else {
        100
    };
    Some((base_score + duration_bonus, title_feat))
}

fn matches_primary_artist(norm_raw_artist: &str, norm_primary: &str) -> bool {
    !norm_raw_artist.is_empty()
        && !norm_primary.is_empty()
        && (norm_raw_artist == norm_primary
            || norm_raw_artist.starts_with(norm_primary)
            || contains_whole_phrase(norm_raw_artist, norm_primary))
}

fn append_missing_feat(raw_artist: &str, norm_raw_artist: &str, title_feat: &str) -> String {
    let mut combined = raw_artist.to_owned();
    if !title_feat.is_empty() {
        let norm_feat = normalize_for_loose_match(title_feat);
        if !norm_feat.is_empty() && !norm_raw_artist.contains(&norm_feat) {
            combined.push_str(", ");
            combined.push_str(title_feat);
        }
    }
    combined
}

fn verify_formatted_primary(trimmed: &str, norm_primary: &str, primary_has_amp: bool) -> bool {
    if trimmed.is_empty() {
        return false;
    }
    if let Some(first_comma) = trimmed.find(", ") {
        primary_has_amp || normalize_for_loose_match(&trimmed[..first_comma]) == norm_primary
    } else {
        normalize_for_loose_match(trimmed) == norm_primary
    }
}

fn format_artist_separators(combined_raw: &str, primary_has_amp: bool) -> String {
    let mut formatted = String::with_capacity(combined_raw.len() + 4);
    let bytes = combined_raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if !primary_has_amp && bytes[i..].starts_with(b" & ") {
            formatted.push_str(", ");
            i += 3;
            continue;
        }
        if bytes
            .get(i..i + 6)
            .is_some_and(|s| s.eq_ignore_ascii_case(b" feat."))
        {
            formatted.push(',');
            i += 6;
            continue;
        }
        if bytes
            .get(i..i + 4)
            .is_some_and(|s| s.eq_ignore_ascii_case(b" ft."))
        {
            formatted.push(',');
            i += 4;
            continue;
        }
        if let Some(ch) = combined_raw[i..].chars().next() {
            formatted.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    formatted
}

fn extract_featuring_from_title(title: &str) -> (String, String) {
    let mut stripped = title.to_owned();
    let mut feat = String::new();
    if !title.contains(['(', '[']) {
        return (stripped, feat);
    }
    for marker in ["(feat. ", "[feat. ", "(ft. ", "[ft. ", "(with ", "[with "] {
        if let Some(idx) = find_ascii_icase(&stripped, marker) {
            let close_ch = if marker.starts_with('(') { ')' } else { ']' };
            let content_start = idx + marker.len();
            if let Some(rel_close) = stripped[content_start..].find(close_ch) {
                let close_pos = content_start + rel_close;
                let inside = stripped[content_start..close_pos].trim();
                if !inside.is_empty() {
                    inside.clone_into(&mut feat);
                }
                stripped.replace_range(idx..=close_pos, "");
                stripped = stripped.trim().to_owned();
                break;
            }
        }
    }
    (stripped, feat)
}

fn has_extra_version_tag(norm_cand: &str, norm_exp: &str) -> bool {
    const TAGS: [&str; 20] = [
        "mix",
        "remix",
        "live",
        "instrumental",
        "karaoke",
        "acoustic",
        "sped up",
        "slowed",
        "reverb",
        "lofi",
        "lo fi",
        "cover",
        "demo",
        "vip",
        "flip",
        "bootleg",
        "mashup",
        "nightcore",
        "8d",
        "edit",
    ];
    for tag in TAGS {
        let cand_has = contains_whole_phrase(norm_cand, tag) || norm_cand == tag;
        let exp_has = contains_whole_phrase(norm_exp, tag) || norm_exp == tag;
        if cand_has != exp_has {
            return true;
        }
    }
    false
}

/// Inputs for NetEase/Kugou/QQ candidate scoring (`ScoreNetEaseCandidate`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetEaseScoreInput<'a> {
    /// Target track title.
    pub target_title: &'a str,
    /// Target artist string.
    pub target_artist: &'a str,
    /// Target duration in seconds (`<= 0` disables duration gating).
    pub target_duration_sec: i32,
    /// Candidate track title.
    pub cand_title: &'a str,
    /// Pipe-delimited candidate artists.
    pub cand_artists: &'a str,
    /// Candidate duration in milliseconds.
    pub cand_duration_ms: i32,
}

/// Scores a NetEase/Kugou/QQ lyrics candidate (`ScoreNetEaseCandidate`), returning `None` if rejected.
#[must_use]
pub fn score_netease_candidate(input: &NetEaseScoreInput<'_>) -> Option<i32> {
    if has_edition_mismatch(input.target_title, input.cand_title) {
        return None;
    }
    let delta_ms =
        compute_netease_duration_delta(input.target_duration_sec, input.cand_duration_ms)?;
    let exact_title = match_netease_title(input.target_title, input.cand_title)?;
    let (artist_matched, exact_artist) =
        match_netease_artist(input.target_artist, input.cand_artists);
    if !artist_matched {
        return None;
    }

    let mut score = 10_000 - delta_ms;
    if exact_title {
        score += 2000;
    }
    if exact_artist {
        score += 1000;
    }
    Some(score)
}

fn compute_netease_duration_delta(target_duration_sec: i32, cand_duration_ms: i32) -> Option<i32> {
    if target_duration_sec <= 0 {
        return Some(0);
    }
    if cand_duration_ms <= 0 {
        return None;
    }
    let target_ms = target_duration_sec.saturating_mul(1000);
    let delta_ms = (cand_duration_ms - target_ms).abs();
    (delta_ms <= 3500).then_some(delta_ms)
}

fn match_netease_title(target_title: &str, cand_title: &str) -> Option<bool> {
    let t_title_norm = lyrics_normalize_for_matching(target_title);
    let c_title_norm = lyrics_normalize_for_matching(cand_title);
    let (exact, phrase) = if !t_title_norm.is_empty() && !c_title_norm.is_empty() {
        let exact = t_title_norm == c_title_norm;
        let phrase = exact
            || contains_whole_phrase(&c_title_norm, &t_title_norm)
            || contains_whole_phrase(&t_title_norm, &c_title_norm);
        (exact, phrase)
    } else {
        let tt = target_title.trim();
        let ct = cand_title.trim();
        let exact = !tt.is_empty() && tt == ct;
        let phrase = exact
            || (!tt.is_empty()
                && !ct.is_empty()
                && (contains_icase_ascii(ct, tt) || contains_icase_ascii(tt, ct)));
        (exact, phrase)
    };
    phrase.then_some(exact)
}

fn match_netease_artist(target_artist: &str, cand_artists: &str) -> (bool, bool) {
    if target_artist.trim().is_empty() || is_generic_platform_name(target_artist.trim()) {
        return (true, false);
    }
    let t_prim_raw = clean_artist_span(target_artist);
    let t_prim_norm = lyrics_normalize_for_matching(t_prim_raw);
    let mut matched = false;
    let mut exact = false;

    for seg in cand_artists.split('|') {
        let seg_raw = seg.trim();
        if seg_raw.is_empty() {
            continue;
        }
        let seg_norm = lyrics_normalize_for_matching(seg_raw);
        if !t_prim_norm.is_empty() && !seg_norm.is_empty() {
            if seg_norm == t_prim_norm {
                matched = true;
                exact = true;
                break;
            }
            if contains_whole_phrase(&seg_norm, &t_prim_norm)
                || contains_whole_phrase(&t_prim_norm, &seg_norm)
            {
                matched = true;
            }
        } else if contains_icase_ascii(seg_raw, t_prim_raw)
            || contains_icase_ascii(t_prim_raw, seg_raw)
        {
            matched = true;
            exact = seg_raw == t_prim_raw;
        }
    }
    (matched, exact)
}

/// Returns `true` when `artist` is a generic browser/platform placeholder name.
#[must_use]
pub fn is_generic_platform_name(artist: &str) -> bool {
    artist.eq_ignore_ascii_case("YouTube")
        || artist.eq_ignore_ascii_case("Browser")
        || artist.eq_ignore_ascii_case("Google Chrome")
        || artist.eq_ignore_ascii_case("Microsoft Edge")
}

/// Extracts the primary artist slice before featuring/collaboration separators (`vn_lyrics_clean_artist_span`).
#[must_use]
pub fn clean_artist_span(artist: &str) -> &str {
    const SEPARATORS: [&str; 8] = [
        " feat.",
        " ft.",
        " featuring",
        " & ",
        ", ",
        "; ",
        " / ",
        " with ",
    ];
    let mut s = artist;
    for sep in SEPARATORS {
        if let Some(pos) = find_ascii_icase(s, sep)
            && pos > 0
        {
            s = &s[..pos];
        }
    }
    let trimmed = s.trim();
    if trimmed.is_empty() {
        artist.trim()
    } else {
        trimmed
    }
}

pub(crate) fn has_edition_mismatch(target_raw: &str, cand_raw: &str) -> bool {
    const ASCII_KW: [&str; 13] = [
        "live",
        "remix",
        "cover",
        "acoustic",
        "instrumental",
        "karaoke",
        "sped up",
        "slowed",
        "demo",
        "nightcore",
        "reverb",
        "bootleg",
        "edit",
    ];
    const CJK_KW: [&str; 7] = ["伴奏", "翻唱", "现场", "純音樂", "纯音乐", "DJ版", "慢摇"];
    for kw in ASCII_KW {
        if contains_ascii_word_icase(cand_raw, kw) && !contains_ascii_word_icase(target_raw, kw) {
            return true;
        }
    }
    for kw in CJK_KW {
        if contains_icase_ascii(cand_raw, kw) && !contains_icase_ascii(target_raw, kw) {
            return true;
        }
    }
    false
}

fn contains_ascii_word_icase(text: &str, word: &str) -> bool {
    if word.is_empty() || text.len() < word.len() {
        return false;
    }
    let tb = text.as_bytes();
    let wb = word.as_bytes();
    for i in 0..=(tb.len() - wb.len()) {
        if !tb[i..i + wb.len()].eq_ignore_ascii_case(wb) {
            continue;
        }
        let left_ok = i == 0 || !tb[i - 1].is_ascii_alphanumeric();
        let end = i + wb.len();
        let right_ok = end == tb.len() || !tb[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
    }
    false
}

fn contains_icase_ascii(haystack: &str, needle: &str) -> bool {
    find_ascii_icase(haystack, needle).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_and_spotify_helpers_match_expected() {
        assert_eq!(
            normalize_for_loose_match("Đen Vâu - Lối Nhỏ (Live)"),
            "den vau loi nho live"
        );
        assert_eq!(
            spotify_extract_track_id("https://open.spotify.com/track/0VjIjW4GlUZAMYd2vXMi3b?si=1"),
            Some("0VjIjW4GlUZAMYd2vXMi3b")
        );
        assert_eq!(
            spotify_calculate_duration_score_delta(200_000 * 10_000, 202_000 * 10_000),
            12
        );

        let (artists, score) = media_metadata_format_spotify_artists(&FormatSpotifyArtistsInput {
            raw_artist: "Frank Ocean & Buddy Ross",
            primary_artist: "Frank Ocean",
            cand_title: "Nights",
            exp_title: "Nights",
            cand_dur_ms: 307_151,
            exp_dur_ms: 307_151,
        })
        .unwrap();
        assert_eq!(artists, "Frank Ocean, Buddy Ross");
        assert!(score > 100);
    }
}
