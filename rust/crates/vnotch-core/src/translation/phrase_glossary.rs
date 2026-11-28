//! Phrase glossary lookup for idiomatic expressions that require disambiguation.

use unicode_normalization::UnicodeNormalization;

use super::unicode::{equals_unicode_icase, is_unicode_whitespace};

const YEU_XA_MEANING: &str = "This expression means being in a romantic relationship while living far apart (a long-distance relationship). Preserve the geographic separation in the target language. It does not mean 'I love you' or 'I miss you'.";

/// Glossary entry matching `TranslationPhraseGlossary.Entry`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlossaryEntry {
    /// Resolved source language code (e.g. `"vi"`).
    pub source: &'static str,
    /// Disambiguation instruction appended to the prompt.
    pub meaning: &'static str,
}

fn is_space(ch: char) -> bool {
    is_unicode_whitespace(ch) || ch.is_whitespace()
}

fn is_punct_or_space(ch: char) -> bool {
    is_space(ch) || is_unicode_punct(ch)
}

fn is_unicode_punct(ch: char) -> bool {
    if ch.is_ascii_punctuation() {
        return true;
    }
    matches!(
        ch,
        '\u{00A1}'..='\u{00BF}'
            | '\u{2010}'..='\u{2027}'
            | '\u{2030}'..='\u{205E}'
            | '\u{3001}'..='\u{303F}'
            | '\u{FF01}'..='\u{FF0F}'
            | '\u{FF1A}'..='\u{FF20}'
            | '\u{FF3B}'..='\u{FF40}'
            | '\u{FF5B}'..='\u{FF65}'
    )
}

/// Looks up a normalized phrase in the translation glossary for `source`.
#[must_use]
pub fn find_glossary_entry(text: &str, source: &str) -> Option<GlossaryEntry> {
    if text.is_empty() {
        return None;
    }
    let norm: String = text.nfc().collect();
    let trimmed = norm.trim_matches(is_punct_or_space);
    if trimmed.is_empty() {
        return None;
    }

    let mut collapsed = String::with_capacity(trimmed.len());
    let mut prev_space = false;
    for ch in trimmed.chars() {
        if is_space(ch) {
            if !prev_space {
                collapsed.push(' ');
                prev_space = true;
            }
        } else {
            collapsed.push(ch);
            prev_space = false;
        }
    }

    if equals_unicode_icase(&collapsed, "yêu xa") && (source == "auto" || source == "vi") {
        return Some(GlossaryEntry {
            source: "vi",
            meaning: YEU_XA_MEANING,
        });
    }
    None
}
