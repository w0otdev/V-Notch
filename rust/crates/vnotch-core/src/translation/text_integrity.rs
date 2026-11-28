//! Literal placeholder protection, restoration, and unresolved-token detection.

use std::collections::HashMap;

use crate::error::TranslationError;
use crate::settings::unicode_tables::is_letter_or_digit;

use super::fact_scanner::{FactSpan, extract_facts, inspect_integrity};
use super::unicode::trim_unicode;

const PLACEHOLDER_PREFIX: &str = "__VNT_";

fn is_placeholder_word_char(ch: char) -> bool {
    is_letter_or_digit(ch) || ch == '_'
}

/// Returns `true` if `translated` introduces a `__VNT_<token>` not present in `source`.
#[must_use]
pub fn has_unresolved_placeholder(source: &str, translated: &str) -> bool {
    let mut pos = 0;
    while pos < translated.len() {
        let Some(rel) = translated[pos..].find(PLACEHOLDER_PREFIX) else {
            break;
        };
        let idx = pos + rel;
        let after_prefix = idx + PLACEHOLDER_PREFIX.len();
        let mut end = after_prefix;
        for (r, ch) in translated[after_prefix..].char_indices() {
            if !is_placeholder_word_char(ch) {
                end = after_prefix + r;
                break;
            }
            end = after_prefix + r + ch.len_utf8();
        }
        if end > after_prefix {
            let token = &translated[idx..end];
            if !source.contains(token) {
                return true;
            }
            pos = end;
        } else {
            pos = after_prefix;
        }
    }
    false
}

/// Trims leading and trailing Unicode whitespace matching `vn_translation_clean_text`.
#[must_use]
pub fn clean_text(text: &str) -> &str {
    trim_unicode(text)
}

/// Protected literal tokens produced by [`protect_literals`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtectedText {
    /// Text with protected spans replaced by `__VNT_LITERAL*__`.
    pub text: String,
    /// Map of placeholder token -> original literal substring.
    pub literals: HashMap<String, String>,
    /// Original un-replaced source text.
    pub original: String,
}

impl ProtectedText {
    /// Restores literal placeholders and verifies fact integrity.
    ///
    /// # Errors
    /// Returns [`TranslationError::ModelInvalid`] if protected facts were altered or lost.
    pub fn restore(
        &self,
        translated: &str,
        allow_unverified_numbers: bool,
    ) -> Result<String, TranslationError> {
        let mut out = translated.to_owned();
        for (placeholder, original) in &self.literals {
            out = out.replace(placeholder.as_str(), original);
        }
        if trim_unicode(&out).is_empty() || has_unresolved_placeholder(&self.original, &out) {
            return Err(TranslationError::ModelInvalid(
                "translation literals changed".to_owned(),
            ));
        }
        let inspection = inspect_integrity(&self.original, &out);
        if !(inspection.literals_preserved
            || (allow_unverified_numbers && inspection.protected_preserved))
        {
            return Err(TranslationError::ModelInvalid(
                "translation literals changed".to_owned(),
            ));
        }
        Ok(out)
    }
}

struct ProtectSpanState<'a> {
    protect_numbers: bool,
    prefix: &'a str,
    literals: HashMap<String, String>,
    out: String,
}

fn append_protected_span(text: &str, span: FactSpan, state: &mut ProtectSpanState<'_>) {
    if span.is_entity || span.is_idiomatic_one || (!state.protect_numbers && span.is_numeric) {
        state
            .out
            .push_str(&text[span.offset..span.offset + span.length]);
        return;
    }
    let orig = &text[span.offset..span.offset + span.trimmed_length];
    let placeholder = format!("{}{}__", state.prefix, state.literals.len());
    state.literals.insert(placeholder.clone(), orig.to_owned());
    state.out.push_str(&placeholder);
    let suffix_start = span.offset + span.trimmed_length;
    let span_end = span.offset + span.length;
    if suffix_start < span_end {
        state.out.push_str(&text[suffix_start..span_end]);
    }
}

fn apply_literal_spans(text: &str, spans: &[FactSpan], state: &mut ProtectSpanState<'_>) {
    let mut cursor = 0;
    for &span in spans {
        if span.offset > cursor {
            state.out.push_str(&text[cursor..span.offset]);
        }
        append_protected_span(text, span, state);
        cursor = span.offset + span.length;
    }
    if cursor < text.len() {
        state.out.push_str(&text[cursor..]);
    }
}

/// Replaces non-entity/non-idiomatic facts with collision-free `__VNT_LITERAL*__` placeholders.
#[must_use]
pub fn protect_literals(text: &str, protect_numbers: bool) -> ProtectedText {
    let mut spans = Vec::new();
    if !text.is_empty() {
        extract_facts(text, &mut spans);
    }
    if spans.is_empty() {
        return ProtectedText {
            text: text.to_owned(),
            literals: HashMap::new(),
            original: text.to_owned(),
        };
    }

    let mut prefix = String::from("__VNT_LITERAL");
    while text.contains(prefix.as_str()) {
        prefix.push('X');
    }

    let mut state = ProtectSpanState {
        protect_numbers,
        prefix: &prefix,
        literals: HashMap::new(),
        out: String::with_capacity(text.len() + spans.len() * 16),
    };
    apply_literal_spans(text, &spans, &mut state);
    ProtectedText {
        text: state.out,
        literals: state.literals,
        original: text.to_owned(),
    }
}
