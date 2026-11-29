//! Weekday extraction, preservation checks, and placeholder protection for 10 languages.

use std::collections::HashMap;

use crate::error::TranslationError;

use super::unicode::{is_unicode_letter, to_lower_invariant_char};

/// Extracted weekday occurrence in UTF-8 byte coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeekdaySpan {
    /// UTF-8 byte offset of the weekday mention.
    pub index: usize,
    /// UTF-8 byte length of the weekday mention.
    pub length: usize,
    /// Day of week (`0 = Sunday .. 6 = Saturday`).
    pub day: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WeekdayLang {
    En,
    Vi,
    Zh,
    Ja,
    Ko,
    Fr,
    Es,
    De,
    Ru,
    Th,
}

impl WeekdayLang {
    fn parse(lang: &str) -> Option<Self> {
        match lang {
            "en" => Some(Self::En),
            "vi" => Some(Self::Vi),
            "zh" => Some(Self::Zh),
            "ja" => Some(Self::Ja),
            "ko" => Some(Self::Ko),
            "fr" => Some(Self::Fr),
            "es" => Some(Self::Es),
            "de" => Some(Self::De),
            "ru" => Some(Self::Ru),
            "th" => Some(Self::Th),
            _ => None,
        }
    }
}

/// Returns `true` if `lang` has weekday integrity rules.
#[must_use]
pub fn is_supported_weekday_language(lang: &str) -> bool {
    WeekdayLang::parse(lang).is_some()
}

fn check_word_boundary(text: &str, start: usize, len: usize) -> bool {
    if let Some(prev) = text[..start].chars().next_back()
        && is_unicode_letter(prev)
    {
        return false;
    }
    if let Some(next) = text[start + len..].chars().next()
        && is_unicode_letter(next)
    {
        return false;
    }
    true
}

fn match_literal_icase(slice: &str, pattern: &str) -> Option<usize> {
    let sb = slice.as_bytes();
    let pb = pattern.as_bytes();
    if pattern.is_ascii() && sb.len() >= pb.len() && sb[..pb.len()].is_ascii() {
        return sb[..pb.len()].eq_ignore_ascii_case(pb).then_some(pb.len());
    }
    let mut t_iter = slice.char_indices();
    let mut p_iter = pattern.chars();
    for p_ch in &mut p_iter {
        let (_, t_ch) = t_iter.next()?;
        if to_lower_invariant_char(t_ch) != p_ch {
            return None;
        }
    }
    let matched_len = t_iter.next().map_or(slice.len(), |(idx, _)| idx);
    Some(matched_len)
}

#[derive(Clone, Copy)]
struct LiteralMatchSpec<'a> {
    day: i32,
    pattern: &'a str,
    require_boundary: bool,
}

fn add_literal_matches(text: &str, spec: LiteralMatchSpec<'_>, out: &mut Vec<WeekdaySpan>) {
    let p_first = spec.pattern.chars().next();
    let p_ascii = p_first.filter(char::is_ascii).map(|c| c as u8);
    let bytes = text.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() {
        let b = bytes[pos];
        if b < 0x80 && p_ascii.is_some_and(|pf| b.to_ascii_lowercase() != pf) {
            pos += 1;
            continue;
        }
        let rest = &text[pos..];
        if let Some(matched_len) = match_literal_icase(rest, spec.pattern)
            && (!spec.require_boundary || check_word_boundary(text, pos, matched_len))
        {
            out.push(WeekdaySpan {
                index: pos,
                length: matched_len,
                day: spec.day,
            });
            pos += matched_len;
        } else if b < 0x80 {
            pos += 1;
        } else if let Some(ch) = rest.chars().next() {
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
}

fn match_any_table_day_at(
    text: &str,
    pos: usize,
    days: [&str; 7],
    require_boundary: bool,
) -> Option<(i32, usize)> {
    let rest = &text[pos..];
    for (d, pattern) in days.into_iter().enumerate() {
        if let Some(matched_len) = match_literal_icase(rest, pattern)
            && (!require_boundary || check_word_boundary(text, pos, matched_len))
        {
            return Some((i32::try_from(d).unwrap_or(0), matched_len));
        }
    }
    None
}

fn extract_table_days_single_pass(
    text: &str,
    days: [&str; 7],
    require_boundary: bool,
    out: &mut Vec<WeekdaySpan>,
) {
    let mut ascii_mask = 0u128;
    let mut all_ascii_starters = true;
    for pat in days {
        if let Some(ch) = pat.chars().next()
            && ch.is_ascii()
        {
            ascii_mask |= 1u128 << (ch as u8);
        } else {
            all_ascii_starters = false;
        }
    }
    let bytes = text.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() {
        let b = bytes[pos];
        if b < 0x80 && all_ascii_starters && (ascii_mask & (1u128 << b.to_ascii_lowercase())) == 0 {
            pos += 1;
            continue;
        }
        if let Some((day, matched_len)) = match_any_table_day_at(text, pos, days, require_boundary)
        {
            out.push(WeekdaySpan {
                index: pos,
                length: matched_len,
                day,
            });
            pos += matched_len;
        } else if b < 0x80 {
            pos += 1;
        } else if let Some(ch) = text[pos..].chars().next() {
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
}

fn match_zh_day_at(rest: &str, day_idx: usize) -> Option<usize> {
    const DAY_CHARS: [char; 7] = ['\0', '一', '二', '三', '四', '五', '六'];
    let prefix_len = if rest.starts_with('周') {
        '周'.len_utf8()
    } else if rest.starts_with("星期") {
        "星期".len()
    } else if rest.starts_with("礼拜") {
        "礼拜".len()
    } else {
        return None;
    };
    let suffix = rest[prefix_len..].chars().next()?;
    let matched = if day_idx == 0 {
        suffix == '日' || suffix == '天'
    } else {
        suffix == DAY_CHARS[day_idx]
    };
    matched.then_some(prefix_len + suffix.len_utf8())
}

fn extract_zh(text: &str, out: &mut Vec<WeekdaySpan>) {
    for d in 0..7_usize {
        let day = i32::try_from(d).unwrap_or(0);
        let mut pos = 0;
        while pos < text.len() {
            let rest = &text[pos..];
            if let Some(total) = match_zh_day_at(rest, d) {
                out.push(WeekdaySpan {
                    index: pos,
                    length: total,
                    day,
                });
                pos += total;
            } else if let Some(ch) = rest.chars().next() {
                pos += ch.len_utf8();
            } else {
                break;
            }
        }
    }
}

fn extract_ja(text: &str, out: &mut Vec<WeekdaySpan>) {
    const FIRST: [char; 7] = ['日', '月', '火', '水', '木', '金', '土'];
    for (d, first) in FIRST.into_iter().enumerate() {
        let day = i32::try_from(d).unwrap_or(0);
        let mut pos = 0;
        while pos < text.len() {
            let rest = &text[pos..];
            let mut chars = rest.chars();
            if chars.next() == Some(first) && chars.next() == Some('曜') {
                let base_len = first.len_utf8() + '曜'.len_utf8();
                let len = if chars.next() == Some('日') {
                    base_len + '日'.len_utf8()
                } else {
                    base_len
                };
                out.push(WeekdaySpan {
                    index: pos,
                    length: len,
                    day,
                });
                pos += len;
            } else if let Some(ch) = rest.chars().next() {
                pos += ch.len_utf8();
            } else {
                break;
            }
        }
    }
}

struct RuMatchContext<'a> {
    text: &'a str,
    start: usize,
    stem_len: usize,
    day: i32,
}

fn ru_suffix_len(ctx: &RuMatchContext<'_>) -> usize {
    let rest_after_stem = &ctx.text[ctx.start + ctx.stem_len..];
    let mut chars = rest_after_stem.chars().map(to_lower_invariant_char);
    let c0 = chars.next();
    let c1 = chars.next();
    match ctx.day {
        0 => match c0 {
            Some('е' | 'я' | 'ю') => ctx.stem_len + 'е'.len_utf8(),
            _ => 0,
        },
        1 | 2 | 4 => {
            if c0 == Some('о') && c1 == Some('м') {
                let len = ctx.stem_len + "ом".len();
                if check_word_boundary(ctx.text, ctx.start, len) {
                    return len;
                }
            }
            if matches!(c0, Some('а' | 'у')) {
                let len = ctx.stem_len + 'а'.len_utf8();
                if check_word_boundary(ctx.text, ctx.start, len) {
                    return len;
                }
            }
            if check_word_boundary(ctx.text, ctx.start, ctx.stem_len) {
                return ctx.stem_len;
            }
            0
        }
        _ => match c0 {
            Some('а' | 'у' | 'ы') => ctx.stem_len + 'а'.len_utf8(),
            _ => 0,
        },
    }
}

fn extract_ru_stem(text: &str, stem: &str, day: i32, out: &mut Vec<WeekdaySpan>) {
    let mut pos = 0;
    while pos < text.len() {
        let rest = &text[pos..];
        if let Some(stem_len) = match_literal_icase(rest, stem) {
            let matched_len = ru_suffix_len(&RuMatchContext {
                text,
                start: pos,
                stem_len,
                day,
            });
            if matched_len > 0 && check_word_boundary(text, pos, matched_len) {
                out.push(WeekdaySpan {
                    index: pos,
                    length: matched_len,
                    day,
                });
                pos += matched_len;
                continue;
            }
        }
        if let Some(ch) = rest.chars().next() {
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
}

fn extract_ru(text: &str, out: &mut Vec<WeekdaySpan>) {
    const STEMS: [&str; 7] = [
        "воскресень",
        "понедельник",
        "вторник",
        "сред",
        "четверг",
        "пятниц",
        "суббот",
    ];
    for (d, stem) in STEMS.into_iter().enumerate() {
        extract_ru_stem(text, stem, i32::try_from(d).unwrap_or(0), out);
    }
}

fn extract_table_days(
    text: &str,
    days: [&str; 7],
    require_boundary: bool,
    out: &mut Vec<WeekdaySpan>,
) {
    for (d, pattern) in days.into_iter().enumerate() {
        let day = i32::try_from(d).unwrap_or(0);
        add_literal_matches(
            text,
            LiteralMatchSpec {
                day,
                pattern,
                require_boundary,
            },
            out,
        );
    }
}

const EN_WEEKDAYS: [&str; 7] = [
    "sunday",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
];
const VI_WEEKDAYS: [&str; 7] = [
    "chủ nhật",
    "thứ hai",
    "thứ ba",
    "thứ tư",
    "thứ năm",
    "thứ sáu",
    "thứ bảy",
];
const KO_WEEKDAYS: [&str; 7] = [
    "일요일",
    "월요일",
    "화요일",
    "수요일",
    "목요일",
    "금요일",
    "토요일",
];
const FR_WEEKDAYS: [&str; 7] = [
    "dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi",
];
const ES_WEEKDAYS: [&str; 7] = [
    "domingo",
    "lunes",
    "martes",
    "miércoles",
    "jueves",
    "viernes",
    "sábado",
];
const DE_WEEKDAYS: [&str; 7] = [
    "sonntag",
    "montag",
    "dienstag",
    "mittwoch",
    "donnerstag",
    "freitag",
    "samstag",
];
const TH_WEEKDAYS: [&str; 7] = [
    "วันอาทิตย์",
    "วันจันทร์",
    "วันอังคาร",
    "วันพุธ",
    "วันพฤหัสบดี",
    "วันศุกร์",
    "วันเสาร์",
];

fn table_for_lang(kind: WeekdayLang) -> Option<([&'static str; 7], bool)> {
    match kind {
        WeekdayLang::En => Some((EN_WEEKDAYS, true)),
        WeekdayLang::Vi => Some((VI_WEEKDAYS, true)),
        WeekdayLang::Ko => Some((KO_WEEKDAYS, false)),
        WeekdayLang::Fr => Some((FR_WEEKDAYS, true)),
        WeekdayLang::Es => Some((ES_WEEKDAYS, true)),
        WeekdayLang::De => Some((DE_WEEKDAYS, true)),
        WeekdayLang::Th => Some((TH_WEEKDAYS, false)),
        WeekdayLang::Zh | WeekdayLang::Ja | WeekdayLang::Ru => None,
    }
}

/// Extracts weekday spans for `lang` into `out` (cleared first).
pub fn extract_weekdays(text: &str, lang: &str, sort_by_index: bool, out: &mut Vec<WeekdaySpan>) {
    out.clear();
    let Some(kind) = WeekdayLang::parse(lang) else {
        return;
    };
    if text.is_empty() {
        return;
    }
    if let Some((days, require_boundary)) = table_for_lang(kind) {
        if sort_by_index {
            extract_table_days_single_pass(text, days, require_boundary, out);
            return;
        }
        extract_table_days(text, days, require_boundary, out);
    } else {
        match kind {
            WeekdayLang::Zh => extract_zh(text, out),
            WeekdayLang::Ja => extract_ja(text, out),
            WeekdayLang::Ru => extract_ru(text, out),
            _ => {}
        }
    }
    if sort_by_index {
        out.sort_by_key(|s| s.index);
    }
}

/// Checks whether `translated` preserves the exact ordered weekday sequence of `original`.
#[must_use]
pub fn preserves_weekdays(original: &str, source: &str, translated: &str, target: &str) -> bool {
    if !is_supported_weekday_language(source) || !is_supported_weekday_language(target) {
        return true;
    }
    let mut a = Vec::new();
    let mut b = Vec::new();
    extract_weekdays(original, source, true, &mut a);
    extract_weekdays(translated, target, true, &mut b);
    a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| x.day == y.day)
}

/// English day names matching `.NET` `(DayOfWeek)day`.
#[must_use]
pub fn describe_weekdays(original: &str, source: &str) -> Vec<&'static str> {
    const NAMES: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    let mut spans = Vec::new();
    extract_weekdays(original, source, true, &mut spans);
    spans
        .into_iter()
        .filter_map(|s| NAMES.get(usize::try_from(s.day).ok()?).copied())
        .collect()
}

fn target_day_name(target: &str, day: usize) -> Option<&'static str> {
    const EN: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    const VI: [&str; 7] = [
        "Chủ Nhật",
        "Thứ Hai",
        "Thứ Ba",
        "Thứ Tư",
        "Thứ Năm",
        "Thứ Sáu",
        "Thứ Bảy",
    ];
    match target {
        "en" => EN.get(day).copied(),
        "vi" => VI.get(day).copied(),
        _ => None,
    }
}

/// Protected weekday placeholders matching `TranslationDateIntegrity.ProtectedWeekdays`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtectedWeekdays {
    /// Text with weekday mentions replaced by `__VNT_WEEKDAY*__` placeholders.
    pub text: String,
    /// Mapping from placeholder token to target-language weekday name.
    pub values: HashMap<String, String>,
    /// Original un-replaced source text.
    pub original: String,
    /// Resolved source language code.
    pub source: String,
    /// Target language code.
    pub target: String,
}

impl ProtectedWeekdays {
    /// Restores weekday placeholders and validates preservation if any token was dropped.
    ///
    /// # Errors
    /// Returns [`TranslationError::ModelInvalid`] if a placeholder was dropped and weekdays differ.
    pub fn restore(&self, translation: &str) -> Result<String, TranslationError> {
        let mut out = translation.to_owned();
        let mut missing = false;
        for (token, value) in &self.values {
            if !out.contains(token.as_str()) {
                missing = true;
            }
            out = out.replace(token.as_str(), value);
        }
        if missing && !preserves_weekdays(&self.original, &self.source, &out, &self.target) {
            return Err(TranslationError::ModelInvalid(
                "translation weekday mismatch".to_owned(),
            ));
        }
        Ok(out)
    }
}

struct DayReplaceCtx<'a> {
    day: i32,
    day_name: &'a str,
    prefix: &'a str,
}

fn replace_day_spans(
    current: &str,
    cur_spans: &[WeekdaySpan],
    ctx: &DayReplaceCtx<'_>,
    values: &mut HashMap<String, String>,
) -> Option<String> {
    let mut rebuilt = String::with_capacity(current.len() + 32);
    let mut cursor = 0;
    for s in cur_spans {
        if s.day != ctx.day || s.index < cursor {
            continue;
        }
        rebuilt.push_str(&current[cursor..s.index]);
        let token = format!("{}{}__", ctx.prefix, values.len());
        values.insert(token.clone(), ctx.day_name.to_owned());
        rebuilt.push_str(&token);
        cursor = s.index + s.length;
    }
    (cursor > 0).then(|| {
        rebuilt.push_str(&current[cursor..]);
        rebuilt
    })
}

fn unique_placeholder_prefix(text: &str, base: &str) -> String {
    let mut prefix = String::from(base);
    while text.contains(prefix.as_str()) {
        prefix.push('X');
    }
    prefix
}

/// Protects named weekdays in `text` for `"en"` and `"vi"` target languages.
#[must_use]
pub fn protect_weekdays(text: &str, source: &str, target: &str) -> ProtectedWeekdays {
    let mut values = HashMap::new();
    let mut spans = Vec::new();
    if target == "en" || target == "vi" {
        extract_weekdays(text, source, false, &mut spans);
    }
    let mut current = text.to_owned();
    if !spans.is_empty() {
        let prefix = unique_placeholder_prefix(text, "__VNT_WEEKDAY");
        let mut cur_spans = Vec::new();
        for day_idx in 0..7_usize {
            let day = i32::try_from(day_idx).unwrap_or(0);
            let Some(day_name) = target_day_name(target, day_idx) else {
                continue;
            };
            if !spans.iter().any(|s| s.day == day) {
                continue;
            }
            extract_weekdays(&current, source, true, &mut cur_spans);
            let ctx = DayReplaceCtx {
                day,
                day_name,
                prefix: &prefix,
            };
            if let Some(updated) = replace_day_spans(&current, &cur_spans, &ctx, &mut values) {
                current = updated;
            }
        }
    }
    ProtectedWeekdays {
        text: current,
        values,
        original: text.to_owned(),
        source: source.to_owned(),
        target: target.to_owned(),
    }
}
