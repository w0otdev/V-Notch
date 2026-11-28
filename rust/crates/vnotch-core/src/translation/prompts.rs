//! Prompt templates, Qwen JSON output parsing, streaming brace boundary, and token budgets.

use serde_json::{Map, Value};

use crate::error::TranslationError;

use super::languages::{detect_language, english_name};
use super::meaning_integrity::build_meaning_instruction;
use super::policy::PromptKind;
use super::unicode::trim_unicode;

const HUNYUAN_LANGUAGES: [&str; 37] = [
    "zh", "en", "fr", "pt", "es", "ja", "tr", "ru", "ar", "ko", "th", "it", "de", "vi", "ms", "id",
    "tl", "hi", "pl", "cs", "nl", "km", "my", "fa", "gu", "ur", "te", "mr", "he", "bn", "ta", "uk",
    "bo", "kk", "mn", "ug", "yue",
];

/// Returns `true` if `code` is in Hunyuan-MT's 37 supported languages.
#[must_use]
pub fn is_hunyuan_language(code: &str) -> bool {
    HUNYUAN_LANGUAGES.contains(&code)
}

/// Returns `true` if `(source, target)` is supported by Hunyuan-MT prompts.
#[must_use]
pub fn is_hunyuan_supported(source: &str, target: &str) -> bool {
    is_hunyuan_language(target) && (source == "auto" || is_hunyuan_language(source))
}

/// Escapes model chat-template control tokens in untrusted input text.
#[must_use]
pub fn sanitize_control_tokens(text: &str) -> String {
    if !text.contains('<') {
        return text.to_owned();
    }
    text.replace("<|", "< |")
        .replace("<start_of_turn>", "< start_of_turn >")
        .replace("<end_of_turn>", "< end_of_turn >")
        .replace("<bos>", "< bos >")
}

/// Returns domain terminology/tone hints matching `QwenTranslationEngine.Glossary`.
#[must_use]
pub fn glossary_hint(source: &str, target: &str, enable_humanizer: bool) -> &'static str {
    match (source, target) {
        ("zh", "vi") => {
            "Terminology: 发货 means gửi hàng or xuất hàng; 送达 means giao đến. 发货 never means xuất phát."
        }
        ("ja", "vi") => {
            "Terminology: 発送 means gửi hàng or xuất hàng; 配達 means giao hàng. Keep those meanings distinct."
        }
        ("en", "vi") => {
            if enable_humanizer {
                "Idioms and tone: live with an arrangement means chấp nhận; call it a day means nghỉ ở đây for today. Do not invent a meeting, work, or other setting when none is stated. Use natural, authentic Vietnamese without stiff robotic translationese."
            } else {
                "Idioms: live with an arrangement means chấp nhận; call it a day means nghỉ ở đây for today. Do not invent a meeting, work, or other setting when none is stated."
            }
        }
        ("vi", "en") if enable_humanizer => {
            "Tone and idioms: In casual, conversational, or social media Vietnamese, colloquial address terms like 'sếp ơi', 'bác ơi', 'anh em' mean 'boss', 'bro', 'man', or 'folks' rather than formal 'sir'. Translate emotional and casual slang into natural, idiomatic conversational English."
        }
        (_, "en") if enable_humanizer => {
            "Tone and idioms: For casual, colloquial, or social media text, use natural conversational English rather than stiff or overly formal wording. Translate informal address terms naturally ('boss', 'bro', 'man') instead of formal 'sir'."
        }
        _ => "",
    }
}

/// Parameters for [`build_specialist_prompt`].
#[derive(Debug, Clone, Copy)]
pub struct PromptBuildParams<'a> {
    /// Prompt template family (`General`, `TranslateGemma`, `Hunyuan`).
    pub prompt_kind: PromptKind,
    /// Source text to translate.
    pub text: &'a str,
    /// Configured source code or `"auto"`.
    pub source: &'a str,
    /// Target language code.
    pub target: &'a str,
    /// Whether natural humanizer tone instructions are enabled.
    pub enable_humanizer: bool,
    /// Optional pre-detected source language hint.
    pub source_hint: Option<&'a str>,
}

fn format_translategemma_prompt(
    text: &str,
    resolved_source: &str,
    target: &str,
    meaning: &str,
) -> String {
    let target_name = english_name(target);
    let trimmed = text.trim();
    if resolved_source == "auto" {
        return format!(
            "<bos><start_of_turn>user\nYou are a professional multilingual translator. Identify the language of the following text, even if it is a single word, and translate it into {target_name} ({target}). Produce only the {target_name} translation, without language labels, explanations or commentary. {meaning}Please translate the following text into {target_name}:\n\n\n{trimmed}<end_of_turn>\n<start_of_turn>model\n"
        );
    }
    let source_name = english_name(resolved_source);
    format!(
        "<bos><start_of_turn>user\nYou are a professional {source_name} ({resolved_source}) to {target_name} ({target}) translator. Your goal is to accurately convey the meaning and nuances of the original {source_name} text while adhering to {target_name} grammar, vocabulary, and cultural sensitivities.\nProduce only the {target_name} translation, without any additional explanations or commentary. {meaning}Please translate the following {source_name} text into {target_name}:\n\n\n{trimmed}<end_of_turn>\n<start_of_turn>model\n"
    )
}

fn resolve_prompt_source<'a>(params: &'a PromptBuildParams<'a>, clean_text: &str) -> &'a str {
    if params.source == "auto"
        && let Some(detected) = params.source_hint.or_else(|| detect_language(clean_text))
        && detected != params.target
    {
        return detected;
    }
    params.source
}

/// Renders a `TranslateGemma` or Hunyuan specialist prompt (`TranslationModelPrompts.Build`).
///
/// # Errors
/// Returns [`TranslationError::UnsupportedLanguage`] when Hunyuan does not support `(source, target)`.
pub fn build_specialist_prompt(params: &PromptBuildParams<'_>) -> Result<String, TranslationError> {
    let text = sanitize_control_tokens(params.text);
    let source = resolve_prompt_source(params, &text);
    let mut meaning =
        build_meaning_instruction(&text, source, params.enable_humanizer, params.source_hint);
    let glossary = glossary_hint(source, params.target, params.enable_humanizer);
    if !glossary.is_empty() {
        meaning.push_str(glossary);
        meaning.push(' ');
    }
    if params.prompt_kind == PromptKind::Hunyuan {
        if !is_hunyuan_supported(source, params.target) {
            return Err(TranslationError::UnsupportedLanguage(format!(
                "{source}->{}",
                params.target
            )));
        }
        let target_name = english_name(params.target);
        return Ok(format!(
            "<|startoftext|>Translate the following segment into {target_name}, without additional explanation. {meaning}\n\n{text}<|extra_0|>"
        ));
    }
    Ok(format_translategemma_prompt(
        &text,
        source,
        params.target,
        &meaning,
    ))
}

/// Extracts and trims the `"translation"` string from a strict single-field Qwen JSON object.
#[must_use]
pub fn qwen_try_read_output(json: &str) -> Option<String> {
    let obj: Map<String, Value> = serde_json::from_str(json).ok()?;
    if obj.len() != 1 {
        return None;
    }
    let val = obj.get("translation")?.as_str()?;
    Some(trim_unicode(val).to_owned())
}

/// Streaming JSON object boundary detector matching `VnJsonBoundaryState`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct JsonBoundaryState {
    /// Non-zero when inside a JSON string literal.
    pub quoted: bool,
    /// Non-zero immediately after a backslash inside a string literal.
    pub escaped: bool,
    /// Non-zero once the outer `{` has been observed.
    pub started: bool,
    /// Current brace nesting depth.
    pub depth: i32,
}

impl JsonBoundaryState {
    /// Feeds `chunk` into the state machine, returning `true` if the root object just closed.
    pub fn append(&mut self, chunk: &str) -> bool {
        for ch in chunk.chars() {
            if self.quoted {
                if self.escaped {
                    self.escaped = false;
                } else if ch == '\\' {
                    self.escaped = true;
                } else if ch == '"' {
                    self.quoted = false;
                }
                continue;
            }
            match ch {
                '"' => self.quoted = true,
                '{' => {
                    self.started = true;
                    self.depth += 1;
                }
                '}' if self.started => {
                    self.depth -= 1;
                    if self.depth == 0 {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }
}

/// Context-shaping parameters used to detect whether a `llama_context` can be reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextShape {
    /// Generation threads.
    pub threads: i32,
    /// Prompt-evaluation batch threads.
    pub batch_threads: i32,
    /// KV cache context length.
    pub context_size: i32,
    /// Batch size.
    pub batch_size: i32,
}

/// Returns `true` if changing from `before` to `after` requires recreating the inference context.
#[must_use]
pub const fn requires_new_context(before: ContextShape, after: ContextShape) -> bool {
    before.threads != after.threads
        || before.batch_threads != after.batch_threads
        || before.context_size != after.context_size
        || before.batch_size != after.batch_size
}

/// Parameters for [`compute_output_budget`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputBudgetInput {
    /// Configured `llama_context` capacity in tokens.
    pub context_size: i32,
    /// Prompt + instruction tokens already consumed.
    pub used_tokens: i32,
    /// Safety margin tokens reserved at the end of context.
    pub reserve_tokens: i32,
    /// Source input token count.
    pub input_tokens: i32,
    /// Maximum output tokens configured by user options.
    pub max_output_tokens: i32,
}

/// Computes the decode token budget matching `QwenTranslationEngine::ComputeOutputBudget`.
#[must_use]
pub fn compute_output_budget(input: OutputBudgetInput) -> Option<i32> {
    if input.context_size <= 0
        || input.used_tokens < 0
        || input.reserve_tokens < 0
        || input.input_tokens < 0
        || input.max_output_tokens <= 0
    {
        return None;
    }
    let remaining = i64::from(input.context_size)
        - i64::from(input.used_tokens)
        - i64::from(input.reserve_tokens);
    if remaining < 16 {
        return None;
    }
    let desired = i64::from(input.input_tokens) * 4 + 96;
    let min_budget = i64::from(input.max_output_tokens).min(128);
    let clamped = desired.clamp(min_budget, i64::from(input.max_output_tokens));
    i32::try_from(clamped.min(remaining)).ok()
}

/// Computes the trimmed byte end index removing full or partial stop sequences at the tail.
#[must_use]
pub fn compute_trim_stop_sequence_end(output: &str) -> usize {
    const STOPS: [&str; 3] = ["<end_of_turn>", "<|endoftext|>", "<|extra_1|>"];
    let mut end = output.len();
    for stop in STOPS {
        if let Some(pos) = output.find(stop) {
            end = end.min(pos);
        }
        let max_prefix = (stop.len() - 1).min(output.len());
        for len in (1..=max_prefix).rev() {
            let start = output.len() - len;
            if output.is_char_boundary(start)
                && stop.is_char_boundary(len)
                && output[start..] == stop[..len]
            {
                end = end.min(start);
                break;
            }
        }
    }
    end
}
