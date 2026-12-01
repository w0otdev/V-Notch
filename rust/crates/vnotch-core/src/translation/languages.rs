//! Natural language detection, script fast-paths, and passthrough analysis.

use std::sync::LazyLock;

use unicode_normalization::UnicodeNormalization;
use whatlang::{Detector, Lang};

use super::phrase_glossary::find_glossary_entry;
use super::unicode::{is_unicode_letter, is_unicode_whitespace, to_lower_invariant_char};

/// Confidence threshold required for passthrough language detection.
///
/// Empirically calibrated for `whatlang 0.18` against `language-detection-cases.json`:
/// `whatlang` assigns `<= 0.614` to ambiguous/diacriticless inputs and `>= 0.713` to
/// clear English/European sentences, achieving 26/26 parity on `passthroughCases`.
pub const PASSTHROUGH_CONFIDENCE_THRESHOLD: f64 = 0.70;

/// Minimum letter count required before invoking statistical detection.
pub const MIN_DETECTION_LETTERS: i32 = 12;

/// Minimum letter count for an uncertain standalone sentence to reject passthrough.
const MIN_UNCERTAIN_SENTENCE_LETTERS: i32 = 40;

/// Minimum letter count & statistical confidence for a shorter divergent sentence (e.g. mixed-language trailing lines)
/// to reject passthrough without triggering on short uncertain English headings (`"Overview of item details."`: 21 letters, 0.094).
const MIN_DIVERGENT_SENTENCE_LETTERS: i32 = 24;
const MIN_DIVERGENT_SENTENCE_CONFIDENCE: f64 = 0.15;

/// All 100 supported M11 translation language codes (matching `TranslationLanguages.Codes`).
pub const SUPPORTED_LANGUAGE_CODES: [&str; 100] = [
    "af", "am", "ar", "ast", "az", "ba", "be", "bg", "bn", "br", "bs", "ca", "ceb", "cs", "cy",
    "da", "de", "el", "en", "es", "et", "fa", "ff", "fi", "fr", "fy", "ga", "gd", "gl", "gu", "ha",
    "he", "hi", "hr", "ht", "hu", "hy", "id", "ig", "ilo", "is", "it", "ja", "jv", "ka", "kk",
    "km", "kn", "ko", "lb", "lg", "ln", "lo", "lt", "lv", "mg", "mk", "ml", "mn", "mr", "ms", "my",
    "ne", "nl", "no", "ns", "oc", "or", "pa", "pl", "ps", "pt", "ro", "ru", "sd", "si", "sk", "sl",
    "so", "sq", "sr", "ss", "su", "sv", "sw", "ta", "th", "tl", "tn", "tr", "uk", "ur", "uz", "vi",
    "wo", "xh", "yi", "yo", "zh", "zu",
];

/// Full result of language analysis matching `TranslationLanguageAnalysis`.
#[derive(Debug, Clone, PartialEq)]
pub struct LanguageAnalysis {
    /// Original input text (unmodified).
    pub text: String,
    /// Best-effort detected language code (`None` when indeterminate).
    pub detected_language: Option<&'static str>,
    /// Statistical confidence in `[0.0, 1.0]` when statistical detection matched the hint.
    pub confidence: Option<f64>,
    /// Confident uniform language code suitable for skipping translation.
    pub passthrough_language: Option<&'static str>,
}

static SUPPORTED_DETECTOR: LazyLock<Detector> = LazyLock::new(|| {
    Detector::with_allowlist(vec![
        Lang::Eng,
        Lang::Rus,
        Lang::Cmn,
        Lang::Spa,
        Lang::Por,
        Lang::Ita,
        Lang::Ben,
        Lang::Fra,
        Lang::Deu,
        Lang::Ukr,
        Lang::Kat,
        Lang::Ara,
        Lang::Hin,
        Lang::Jpn,
        Lang::Heb,
        Lang::Yid,
        Lang::Pol,
        Lang::Amh,
        Lang::Jav,
        Lang::Kor,
        Lang::Nob,
        Lang::Dan,
        Lang::Swe,
        Lang::Fin,
        Lang::Tur,
        Lang::Nld,
        Lang::Hun,
        Lang::Ces,
        Lang::Ell,
        Lang::Bul,
        Lang::Bel,
        Lang::Mar,
        Lang::Kan,
        Lang::Ron,
        Lang::Slv,
        Lang::Hrv,
        Lang::Srp,
        Lang::Mkd,
        Lang::Lit,
        Lang::Lav,
        Lang::Est,
        Lang::Tam,
        Lang::Vie,
        Lang::Urd,
        Lang::Tha,
        Lang::Guj,
        Lang::Uzb,
        Lang::Pan,
        Lang::Aze,
        Lang::Ind,
        Lang::Pes,
        Lang::Mal,
        Lang::Ori,
        Lang::Mya,
        Lang::Nep,
        Lang::Sin,
        Lang::Khm,
        Lang::Zul,
        Lang::Afr,
        Lang::Slk,
        Lang::Cat,
        Lang::Tgl,
        Lang::Hye,
        Lang::Cym,
    ])
});

const WHATLANG_MAP: [(Lang, &str); 64] = [
    (Lang::Eng, "en"),
    (Lang::Rus, "ru"),
    (Lang::Cmn, "zh"),
    (Lang::Spa, "es"),
    (Lang::Por, "pt"),
    (Lang::Ita, "it"),
    (Lang::Ben, "bn"),
    (Lang::Fra, "fr"),
    (Lang::Deu, "de"),
    (Lang::Ukr, "uk"),
    (Lang::Kat, "ka"),
    (Lang::Ara, "ar"),
    (Lang::Hin, "hi"),
    (Lang::Jpn, "ja"),
    (Lang::Heb, "he"),
    (Lang::Yid, "yi"),
    (Lang::Pol, "pl"),
    (Lang::Amh, "am"),
    (Lang::Jav, "jv"),
    (Lang::Kor, "ko"),
    (Lang::Nob, "no"),
    (Lang::Dan, "da"),
    (Lang::Swe, "sv"),
    (Lang::Fin, "fi"),
    (Lang::Tur, "tr"),
    (Lang::Nld, "nl"),
    (Lang::Hun, "hu"),
    (Lang::Ces, "cs"),
    (Lang::Ell, "el"),
    (Lang::Bul, "bg"),
    (Lang::Bel, "be"),
    (Lang::Mar, "mr"),
    (Lang::Kan, "kn"),
    (Lang::Ron, "ro"),
    (Lang::Slv, "sl"),
    (Lang::Hrv, "hr"),
    (Lang::Srp, "sr"),
    (Lang::Mkd, "mk"),
    (Lang::Lit, "lt"),
    (Lang::Lav, "lv"),
    (Lang::Est, "et"),
    (Lang::Tam, "ta"),
    (Lang::Vie, "vi"),
    (Lang::Urd, "ur"),
    (Lang::Tha, "th"),
    (Lang::Guj, "gu"),
    (Lang::Uzb, "uz"),
    (Lang::Pan, "pa"),
    (Lang::Aze, "az"),
    (Lang::Ind, "id"),
    (Lang::Pes, "fa"),
    (Lang::Mal, "ml"),
    (Lang::Ori, "or"),
    (Lang::Mya, "my"),
    (Lang::Nep, "ne"),
    (Lang::Sin, "si"),
    (Lang::Khm, "km"),
    (Lang::Zul, "zu"),
    (Lang::Afr, "af"),
    (Lang::Slk, "sk"),
    (Lang::Cat, "ca"),
    (Lang::Tgl, "tl"),
    (Lang::Hye, "hy"),
    (Lang::Cym, "cy"),
];

/// Maps a `whatlang::Lang` variant to its supported M11 ISO code.
#[must_use]
pub fn map_whatlang(lang: Lang) -> Option<&'static str> {
    WHATLANG_MAP
        .iter()
        .find_map(|&(l, code)| (l == lang).then_some(code))
}

/// Returns `true` if `code` is one of the 100 supported M11 language codes.
#[must_use]
pub fn is_supported_language(code: &str) -> bool {
    SUPPORTED_LANGUAGE_CODES.binary_search(&code).is_ok()
}

/// Normalizes a language code, falling back to `"auto"` (source) or `"vi"` (target).
#[must_use]
pub fn normalize_language(code: Option<&str>, is_source: bool) -> &str {
    if let Some(c) = code
        && is_supported_language(c)
    {
        return c;
    }
    if is_source { "auto" } else { "vi" }
}

const CODE_ENGLISH_NAMES: [(&str, &str); 100] = [
    ("af", "Afrikaans"),
    ("am", "Amharic"),
    ("ar", "Arabic"),
    ("ast", "Asturian"),
    ("az", "Azerbaijani"),
    ("ba", "Bashkir"),
    ("be", "Belarusian"),
    ("bg", "Bulgarian"),
    ("bn", "Bangla"),
    ("br", "Breton"),
    ("bs", "Bosnian"),
    ("ca", "Catalan"),
    ("ceb", "Cebuano"),
    ("cs", "Czech"),
    ("cy", "Welsh"),
    ("da", "Danish"),
    ("de", "German"),
    ("el", "Greek"),
    ("en", "English"),
    ("es", "Spanish"),
    ("et", "Estonian"),
    ("fa", "Persian"),
    ("ff", "Fulah"),
    ("fi", "Finnish"),
    ("fr", "French"),
    ("fy", "Western Frisian"),
    ("ga", "Irish"),
    ("gd", "Scottish Gaelic"),
    ("gl", "Galician"),
    ("gu", "Gujarati"),
    ("ha", "Hausa"),
    ("he", "Hebrew"),
    ("hi", "Hindi"),
    ("hr", "Croatian"),
    ("ht", "Haitian Creole"),
    ("hu", "Hungarian"),
    ("hy", "Armenian"),
    ("id", "Indonesian"),
    ("ig", "Igbo"),
    ("ilo", "Ilocano"),
    ("is", "Icelandic"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("jv", "Javanese"),
    ("ka", "Georgian"),
    ("kk", "Kazakh"),
    ("km", "Khmer"),
    ("kn", "Kannada"),
    ("ko", "Korean"),
    ("lb", "Luxembourgish"),
    ("lg", "Ganda"),
    ("ln", "Lingala"),
    ("lo", "Lao"),
    ("lt", "Lithuanian"),
    ("lv", "Latvian"),
    ("mg", "Malagasy"),
    ("mk", "Macedonian"),
    ("ml", "Malayalam"),
    ("mn", "Mongolian"),
    ("mr", "Marathi"),
    ("ms", "Malay"),
    ("my", "Burmese"),
    ("ne", "Nepali"),
    ("nl", "Dutch"),
    ("no", "Norwegian"),
    ("ns", "Northern Sotho"),
    ("oc", "Occitan"),
    ("or", "Odia"),
    ("pa", "Punjabi"),
    ("pl", "Polish"),
    ("ps", "Pashto"),
    ("pt", "Portuguese"),
    ("ro", "Romanian"),
    ("ru", "Russian"),
    ("sd", "Sindhi"),
    ("si", "Sinhala"),
    ("sk", "Slovak"),
    ("sl", "Slovenian"),
    ("so", "Somali"),
    ("sq", "Albanian"),
    ("sr", "Serbian"),
    ("ss", "Swati"),
    ("su", "Sundanese"),
    ("sv", "Swedish"),
    ("sw", "Swahili"),
    ("ta", "Tamil"),
    ("th", "Thai"),
    ("tl", "Filipino"),
    ("tn", "Tswana"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("ur", "Urdu"),
    ("uz", "Uzbek"),
    ("vi", "Vietnamese"),
    ("wo", "Wolof"),
    ("xh", "Xhosa"),
    ("yi", "Yiddish"),
    ("yo", "Yoruba"),
    ("zh", "Chinese"),
    ("zu", "Zulu"),
];

/// Returns the English display name for a supported M11 language code.
#[must_use]
pub fn english_name(code: &str) -> &'static str {
    CODE_ENGLISH_NAMES
        .binary_search_by_key(&code, |&(k, _)| k)
        .map_or("Unknown", |idx| CODE_ENGLISH_NAMES[idx].1)
}

/// Returns `true` if `text` contains at least `minimum` Unicode letters.
#[must_use]
pub fn has_at_least_letters(text: &str, minimum: i32) -> bool {
    if minimum <= 0 {
        return true;
    }
    let mut count = 0_i32;
    for ch in text.chars() {
        if is_unicode_letter(ch) {
            count += 1;
            if count >= minimum {
                return true;
            }
        }
    }
    false
}

fn is_unambiguous_vietnamese_char(ch: char) -> bool {
    let low = to_lower_invariant_char(ch);
    "ơưấầẩẫậắằẳẵặếềểễệốồổỗộớờởỡợứừửữự".contains(low)
}

fn is_pure_latin_script(text: &str) -> bool {
    for ch in text.chars() {
        let code = ch as u32;
        if is_unicode_letter(ch) && code > 0x024F && !(0x1E00..=0x1EFF).contains(&code) {
            return false;
        }
    }
    true
}

const fn is_dominant_script(script_count: i32, total_letters: i32) -> bool {
    script_count > 0
        && ((total_letters < 12 && script_count == total_letters)
            || script_count * 2 >= total_letters)
}

#[derive(Default)]
struct ScriptCounts {
    total_letters: i32,
    kana: i32,
    han: i32,
    ko: i32,
    th: i32,
    lo: i32,
    el: i32,
    hy: i32,
    ka: i32,
    vi: i32,
}

impl ScriptCounts {
    fn tally(&mut self, ch: char) {
        self.total_letters += 1;
        let code = ch as u32;
        match code {
            0x3040..=0x30FF => self.kana += 1,
            0x4E00..=0x9FFF | 0x3400..=0x4DBF => self.han += 1,
            0xAC00..=0xD7AF => self.ko += 1,
            0x0E00..=0x0E7F => self.th += 1,
            0x0E80..=0x0EFF => self.lo += 1,
            0x0370..=0x03FF => self.el += 1,
            0x0530..=0x058F => self.hy += 1,
            0x10A0..=0x10FF => self.ka += 1,
            _ if is_unambiguous_vietnamese_char(ch) => self.vi += 1,
            _ => {}
        }
    }
}

/// Detects an unambiguous writing script (`"ja"`, `"ko"`, `"th"`, `"lo"`, `"el"`, `"hy"`, `"ka"`, `"vi"`).
#[must_use]
pub fn detect_unambiguous_script(text: &str) -> Option<&'static str> {
    let mut counts = ScriptCounts::default();
    for ch in text.chars() {
        if is_unicode_letter(ch) {
            counts.tally(ch);
        }
    }
    if counts.total_letters == 0 {
        return None;
    }
    let ja = if counts.kana > 0 {
        counts.kana + counts.han
    } else {
        0
    };
    let candidates = [
        (ja, "ja"),
        (counts.ko, "ko"),
        (counts.th, "th"),
        (counts.lo, "lo"),
        (counts.el, "el"),
        (counts.hy, "hy"),
        (counts.ka, "ka"),
    ];
    for (count, code) in candidates {
        if is_dominant_script(count, counts.total_letters) {
            return Some(code);
        }
    }
    if counts.vi > 0 && counts.total_letters < 24 && is_pure_latin_script(text) {
        return Some("vi");
    }
    None
}

fn is_hard_break(ch: char) -> bool {
    matches!(ch, '\r' | '\n' | '\u{3002}' | '\u{FF01}' | '\u{FF1F}')
}

fn is_ascii_sent_end(ch: char) -> bool {
    matches!(ch, '.' | '!' | '?')
}

/// Splits `text` into sentence `(byte_offset, byte_len)` slices for passthrough verification.
#[must_use]
pub fn split_passthrough_sentences(text: &str) -> Vec<(usize, usize)> {
    let mut slices = Vec::with_capacity(8);
    let mut seg_start = 0;
    let mut prev_char: Option<char> = None;
    let mut iter = text.char_indices().peekable();

    while let Some((idx, ch)) = iter.next() {
        if is_hard_break(ch) {
            slices.push((seg_start, idx - seg_start));
            while let Some(&(_, next_ch)) = iter.peek() {
                if is_hard_break(next_ch) {
                    iter.next();
                } else {
                    break;
                }
            }
            seg_start = iter.peek().map_or(text.len(), |&(next_idx, _)| next_idx);
            prev_char = None;
        } else if prev_char.is_some_and(is_ascii_sent_end) && is_unicode_whitespace(ch) {
            slices.push((seg_start, idx - seg_start));
            while let Some(&(_, next_ch)) = iter.peek() {
                if is_unicode_whitespace(next_ch) {
                    iter.next();
                } else {
                    break;
                }
            }
            seg_start = iter.peek().map_or(text.len(), |&(next_idx, _)| next_idx);
            prev_char = None;
        } else {
            prev_char = Some(ch);
        }
    }
    slices.push((seg_start, text.len() - seg_start));
    slices
}

fn detect_statistical(normalized: &str) -> Option<(&'static str, f64)> {
    let info = SUPPORTED_DETECTOR.detect(normalized)?;
    let code = map_whatlang(info.lang())?;
    Some((code, info.confidence()))
}

fn confident_language(normalized: &str) -> Option<&'static str> {
    let (code, conf) = detect_statistical(normalized)?;
    (conf >= PASSTHROUGH_CONFIDENCE_THRESHOLD).then_some(code)
}

fn is_sentence_mismatch(sentence: &str, expected_lang: &'static str) -> bool {
    if let Some(lang) = confident_language(sentence) {
        return lang != expected_lang;
    }
    if has_at_least_letters(sentence, MIN_UNCERTAIN_SENTENCE_LETTERS) {
        return true;
    }
    has_at_least_letters(sentence, MIN_DIVERGENT_SENTENCE_LETTERS)
        && detect_statistical(sentence).is_some_and(|(lang, conf)| {
            lang != expected_lang && conf >= MIN_DIVERGENT_SENTENCE_CONFIDENCE
        })
}

fn passthrough_with_known(normalized: &str, language: &'static str) -> Option<&'static str> {
    let slices = split_passthrough_sentences(normalized);
    for &(offset, len) in &slices {
        if len == normalized.len() {
            continue;
        }
        let sentence = &normalized[offset..offset + len];
        if !has_at_least_letters(sentence, MIN_DETECTION_LETTERS) {
            continue;
        }
        if is_sentence_mismatch(sentence, language) {
            return None;
        }
    }
    Some(language)
}

/// Detects the primary language of `text`, matching `TranslationLanguages.Detect`.
#[must_use]
pub fn detect_language(text: &str) -> Option<&'static str> {
    let normalized: String = text.nfc().collect();
    if let Some(entry) = find_glossary_entry(&normalized, "auto") {
        return Some(entry.source);
    }
    if let Some(script) = detect_unambiguous_script(&normalized) {
        return Some(script);
    }
    if !has_at_least_letters(&normalized, MIN_DETECTION_LETTERS) {
        return None;
    }
    detect_statistical(&normalized).map(|(code, _)| code)
}

/// Detects a high-confidence uniform language suitable for passthrough, matching `DetectForPassthrough`.
#[must_use]
pub fn detect_for_passthrough(text: &str) -> Option<&'static str> {
    let normalized: String = text.nfc().collect();
    if !has_at_least_letters(&normalized, MIN_DETECTION_LETTERS) {
        return None;
    }
    let language = confident_language(&normalized)?;
    passthrough_with_known(&normalized, language)
}

/// Performs full language analysis matching `TranslationLanguages.AnalyzeAsync`.
#[must_use]
pub fn analyze_language(text: &str) -> LanguageAnalysis {
    let normalized: String = text.nfc().collect();
    let script_hint = find_glossary_entry(&normalized, "auto")
        .map(|entry| entry.source)
        .or_else(|| detect_unambiguous_script(&normalized));
    if !has_at_least_letters(&normalized, MIN_DETECTION_LETTERS) {
        return LanguageAnalysis {
            text: text.to_owned(),
            detected_language: script_hint,
            confidence: None,
            passthrough_language: None,
        };
    }
    let best = detect_statistical(&normalized);
    let detected = best.map(|(code, _)| code);
    let hint = script_hint.or(detected);
    let confidence = if hint == detected {
        best.map(|(_, c)| c)
    } else {
        None
    };
    let confident = confidence
        .filter(|&c| c >= PASSTHROUGH_CONFIDENCE_THRESHOLD)
        .and(detected);
    let passthrough = confident.and_then(|lang| passthrough_with_known(&normalized, lang));
    LanguageAnalysis {
        text: text.to_owned(),
        detected_language: hint,
        confidence,
        passthrough_language: passthrough,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREENSHOT_TEXT: &str = "Mng cho em hỏi cấu hình như này có thể build AI local về máy được không ạ? Em tính vọc vạch 1 tí vì cũng hơi tò mò về mảng này.";

    #[test]
    fn passthrough_preserves_vietnamese_with_short_device_line_and_rejects_mixed_english() {
        assert_eq!(detect_for_passthrough(SCREENSHOT_TEXT), Some("vi"));
        let with_specs = format!("{SCREENSHOT_TEXT} Máy có 16 GB RAM.");
        assert_eq!(detect_for_passthrough(&with_specs), Some("vi"));

        let mixed = format!("{SCREENSHOT_TEXT}\nPlease send invoice 42 tomorrow afternoon.");
        assert_eq!(detect_for_passthrough(&mixed), None);
        assert_eq!(analyze_language(&mixed).passthrough_language, None);
    }
}
