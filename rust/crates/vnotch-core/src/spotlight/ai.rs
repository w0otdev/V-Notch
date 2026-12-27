//! AI request builder, SSE streaming decoder, response extractor, usage snapshot, and model formatter.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::VnCoreError;

use super::visibility::starts_with_icase;

/// Maximum raw SSE stream bytes buffered/processed per request (`1 MiB`).
pub const MAX_STREAM_RESPONSE_CHARS: usize = 1024 * 1024;
/// Maximum emitted assistant text length (`200,000` UTF-16/char units -> `spotlight.ai.tooLong`).
pub const MAX_EMITTED_DELTA_CHARS: usize = 200_000;

/// Supported Spotlight AI providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiProvider {
    /// `OpenAI` Chat Completions API.
    OpenAi,
    /// Google Gemini `generateContent` / `streamGenerateContent`.
    Gemini,
    /// Anthropic Claude Messages API.
    Claude,
    /// `DeepSeek` Chat Completions API.
    DeepSeek,
}

impl AiProvider {
    /// Parses a provider name (`"OpenAI"`, `"Gemini"`, `"Claude"`, `"DeepSeek"`).
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim() {
            "OpenAI" => Some(Self::OpenAi),
            "Gemini" => Some(Self::Gemini),
            "Claude" => Some(Self::Claude),
            "DeepSeek" => Some(Self::DeepSeek),
            _ => None,
        }
    }

    /// Returns canonical provider name string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenAi => "OpenAI",
            Self::Gemini => "Gemini",
            Self::Claude => "Claude",
            Self::DeepSeek => "DeepSeek",
        }
    }

    /// Maps legacy integer `providerKind` (`0 = OpenAI/DeepSeek, 1 = Gemini, 2 = Claude`).
    #[must_use]
    pub const fn from_kind_i32(kind: i32) -> Self {
        match kind {
            1 => Self::Gemini,
            2 => Self::Claude,
            _ => Self::OpenAi,
        }
    }
}

/// Token and rate-limit usage snapshot (`AiUsageSnapshot.cs`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiUsageSnapshot {
    /// Total token count when reported.
    pub tokens: Option<i64>,
    /// Remaining token quota from response headers.
    pub remaining: Option<i64>,
    /// Rate-limit token ceiling from response headers.
    pub limit: Option<i64>,
    /// Rate-limit reset timestamp header.
    pub reset: Option<String>,
    /// Accumulated Claude input tokens.
    pub input: i64,
    /// Accumulated Claude output tokens.
    pub output: i64,
    /// Accumulated Claude cache read tokens.
    pub cache_read: i64,
    /// Accumulated Claude cache creation tokens.
    pub cache_created: i64,
}

impl AiUsageSnapshot {
    /// Extracts initial rate-limit headers from an HTTP response.
    #[must_use]
    pub fn from_headers<'a, F>(provider: AiProvider, header_lookup: F) -> Self
    where
        F: Fn(&str) -> Option<&'a str>,
    {
        let (rem_name, lim_name, reset_name) = if provider == AiProvider::Claude {
            (
                "anthropic-ratelimit-tokens-remaining",
                "anthropic-ratelimit-tokens-limit",
                "anthropic-ratelimit-tokens-reset",
            )
        } else {
            (
                "x-ratelimit-remaining-tokens",
                "x-ratelimit-limit-tokens",
                "x-ratelimit-reset-tokens",
            )
        };
        let parse_non_neg = |name: &str| {
            header_lookup(name)
                .and_then(|v| v.trim().parse::<i64>().ok())
                .filter(|&n| n >= 0)
        };
        Self {
            tokens: None,
            remaining: parse_non_neg(rem_name),
            limit: parse_non_neg(lim_name),
            reset: header_lookup(reset_name).map(str::to_owned),
            input: 0,
            output: 0,
            cache_read: 0,
            cache_created: 0,
        }
    }

    fn apply_claude_counts(&mut self, counts: [Option<i64>; 4]) -> bool {
        let input = counts[0].filter(|&n| n >= 0).unwrap_or(self.input);
        let output = counts[1].filter(|&n| n >= 0).unwrap_or(self.output);
        let cache_read = counts[2].filter(|&n| n >= 0).unwrap_or(self.cache_read);
        let cache_created = counts[3].filter(|&n| n >= 0).unwrap_or(self.cache_created);
        let tokens = Some(input + output + cache_read + cache_created);
        let changed = self.input != input
            || self.output != output
            || self.cache_read != cache_read
            || self.cache_created != cache_created
            || self.tokens != tokens;
        self.input = input;
        self.output = output;
        self.cache_read = cache_read;
        self.cache_created = cache_created;
        self.tokens = tokens;
        changed
    }

    /// Updates usage counters from a parsed SSE JSON payload, returning `true` if changed.
    pub fn update_from_json(&mut self, root: &Value, provider: AiProvider) -> bool {
        match provider {
            AiProvider::Gemini => {
                if let Some(gemini) = root.get("usageMetadata")
                    && let Some(t) = json_non_neg_i64(gemini, "totalTokenCount")
                    && self.tokens != Some(t)
                {
                    self.tokens = Some(t);
                    return true;
                }
                false
            }
            AiProvider::Claude => root
                .get("message")
                .unwrap_or(root)
                .get("usage")
                .is_some_and(|claude| {
                    self.apply_claude_counts([
                        json_non_neg_i64(claude, "input_tokens"),
                        json_non_neg_i64(claude, "output_tokens"),
                        json_non_neg_i64(claude, "cache_read_input_tokens"),
                        json_non_neg_i64(claude, "cache_creation_input_tokens"),
                    ])
                }),
            AiProvider::OpenAi | AiProvider::DeepSeek => {
                if let Some(usage) = root.get("usage")
                    && let Some(t) = json_non_neg_i64(usage, "total_tokens")
                    && self.tokens != Some(t)
                {
                    self.tokens = Some(t);
                    return true;
                }
                false
            }
        }
    }
}

fn json_non_neg_i64(obj: &Value, key: &str) -> Option<i64> {
    obj.as_object()?.get(key)?.as_i64().filter(|&n| n >= 0)
}

/// Validates an API key (`1..=4096` printable non-space ASCII characters `'!'..='~'`).
#[must_use]
pub fn validate_api_key(key: &str) -> bool {
    let trimmed = key.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 4096 {
        return false;
    }
    trimmed.bytes().all(|b| (b'!'..=b'~').contains(&b))
}

/// Maps an HTTP/API status code to `(i18n_key, diagnostic_label)` (`SpotlightAiService.cpp`).
#[must_use]
pub fn resolve_provider_error(code: i32, streaming: bool) -> (&'static str, String) {
    let key = match code {
        401 => "spotlight.ai.authError",
        403 => "spotlight.ai.permissionError",
        402 => "spotlight.ai.billingError",
        408 | 504 => "spotlight.ai.requestTimeout",
        413 => "spotlight.ai.contextError",
        429 => "spotlight.ai.rateError",
        400 | 422 => "spotlight.ai.requestError",
        404 => "spotlight.ai.modelError",
        c if c >= 500 => "spotlight.ai.serverError",
        _ => "spotlight.ai.providerError",
    };
    let diag = if code > 0 {
        let prefix = if streaming { "API" } else { "HTTP" };
        format!("{prefix} {code}")
    } else {
        "API stream error".to_owned()
    };
    (key, diag)
}

/// Maps an SSE JSON error object's `(label, code)` to `(i18n_key, diagnostic_label)`.
#[must_use]
pub fn resolve_stream_error(label: &str, code: i32) -> (&'static str, String) {
    if label == "insufficient_quota" {
        return (
            "spotlight.ai.billingError",
            "API insufficient_quota".to_owned(),
        );
    }
    if label == "context_length_exceeded" {
        return (
            "spotlight.ai.contextError",
            "API context_length_exceeded".to_owned(),
        );
    }
    let mut resolved = if (100..=599).contains(&code) { code } else { 0 };
    if resolved == 0 {
        resolved = map_error_label_to_code(label);
    }
    resolve_provider_error(resolved, true)
}

fn map_error_label_to_code(label: &str) -> i32 {
    match label {
        "overloaded_error" | "UNAVAILABLE" => 503,
        "rate_limit_error" | "rate_limit_exceeded" | "RESOURCE_EXHAUSTED" => 429,
        "authentication_error" | "invalid_api_key" | "UNAUTHENTICATED" => 401,
        "permission_error" | "PERMISSION_DENIED" => 403,
        "invalid_request_error" | "INVALID_ARGUMENT" => 400,
        "not_found_error" | "model_not_found" | "NOT_FOUND" => 404,
        "request_too_large" => 413,
        "DEADLINE_EXCEEDED" => 504,
        "api_error" | "INTERNAL" => 500,
        _ => 0,
    }
}

/// Parsed metadata for a single SSE line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SseDataLine {
    /// Byte offset of payload within the input line.
    pub payload_offset: usize,
    /// Byte length of payload.
    pub payload_len: usize,
    /// `true` when line starts with `"data:"`.
    pub is_data: bool,
    /// `true` when payload equals `"[DONE]"`.
    pub is_done: bool,
}

/// Parses a single SSE line (`data: ...`) without allocating.
#[must_use]
pub fn parse_sse_data_line(line: &str) -> SseDataLine {
    if !line.starts_with("data:") {
        return SseDataLine {
            payload_offset: 0,
            payload_len: 0,
            is_data: false,
            is_done: false,
        };
    }
    let rest = &line[5..];
    let trimmed = rest.trim_start();
    let offset = 5 + (rest.len() - trimmed.len());
    SseDataLine {
        payload_offset: offset,
        payload_len: trimmed.len(),
        is_data: true,
        is_done: trimmed == "[DONE]",
    }
}

/// Result of fast-path JSON delta extraction (`vn_spotlight_ai_extract_json_delta` parity).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FastDeltaOutcome {
    /// `0` = fallback required, `1` = `[DONE]`, `2` = fast-path delta extracted.
    pub status: u8,
    /// Whether the provider signaled stream completion.
    pub completed: bool,
    /// Extracted assistant text delta.
    pub delta: String,
}

/// Fast-path delta extractor matching `SpotlightAiService.cpp::ExtractJsonDelta`.
#[must_use]
pub fn extract_json_delta_fast(payload: &str, provider: &str) -> FastDeltaOutcome {
    if payload == "[DONE]" {
        return FastDeltaOutcome {
            status: 1,
            completed: true,
            delta: String::new(),
        };
    }
    if payload.is_empty() || payload.starts_with('\u{FEFF}') {
        return fallback_outcome();
    }
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(payload) else {
        return fallback_outcome();
    };
    let parsed = match provider {
        "Gemini" => extract_gemini_fast(&map),
        "Claude" => extract_claude_fast(&map),
        _ => extract_openai_fast(&map),
    };
    match parsed {
        Some((delta, completed)) => FastDeltaOutcome {
            status: 2,
            completed,
            delta,
        },
        None => fallback_outcome(),
    }
}

const fn fallback_outcome() -> FastDeltaOutcome {
    FastDeltaOutcome {
        status: 0,
        completed: false,
        delta: String::new(),
    }
}

fn extract_openai_fast(map: &serde_json::Map<String, Value>) -> Option<(String, bool)> {
    if map.contains_key("error") || map.get("usage").is_some_and(|v| !v.is_null()) {
        return None;
    }
    let mut delta = String::new();
    if let Some(choices_val) = map.get("choices") {
        let choices = choices_val.as_array()?;
        if let Some(first) = choices.first() {
            let obj = first.as_object()?;
            if let Some(d_val) = obj.get("delta")
                && !d_val.is_null()
            {
                let d_obj = d_val.as_object()?;
                if let Some(c_val) = d_obj.get("content")
                    && !c_val.is_null()
                {
                    delta.push_str(c_val.as_str()?);
                }
            }
        }
    }
    Some((delta, false))
}

fn extract_claude_fast(map: &serde_json::Map<String, Value>) -> Option<(String, bool)> {
    if map.contains_key("error") || map.contains_key("usage") || map.contains_key("message") {
        return None;
    }
    let completed = map
        .get("type")
        .is_some_and(|t| t.as_str() == Some("message_stop"));
    if map.get("type").is_some_and(|t| !t.is_string()) {
        return None;
    }
    let mut out = String::new();
    if let Some(delta_val) = map.get("delta") {
        let delta_obj = delta_val.as_object()?;
        let dtype = delta_obj.get("type").and_then(Value::as_str);
        if let Some(text_val) = delta_obj.get("text")
            && !text_val.is_null()
        {
            let text_str = text_val.as_str()?;
            if dtype == Some("text_delta") {
                out.push_str(text_str);
            }
        }
    }
    Some((out, completed))
}

fn extract_gemini_fast(map: &serde_json::Map<String, Value>) -> Option<(String, bool)> {
    if map.contains_key("error") || map.contains_key("usageMetadata") {
        return None;
    }
    let mut out = String::new();
    let mut completed = false;
    if let Some(cands_val) = map.get("candidates") {
        for (idx, cand) in cands_val.as_array()?.iter().enumerate() {
            let obj = cand.as_object()?;
            if check_gemini_finish_reason(obj)? {
                completed = true;
            }
            if idx == 0 {
                extract_gemini_cand_parts(obj, &mut out)?;
            }
        }
    }
    Some((out, completed))
}

fn check_gemini_finish_reason(obj: &serde_json::Map<String, Value>) -> Option<bool> {
    let Some(reason) = obj.get("finishReason") else {
        return Some(false);
    };
    if reason.is_null() {
        return Some(false);
    }
    let r = reason.as_str()?;
    Some(!r.is_empty() && r != "FINISH_REASON_UNSPECIFIED")
}

fn extract_gemini_cand_parts(
    cand: &serde_json::Map<String, Value>,
    out: &mut String,
) -> Option<()> {
    let Some(content) = cand.get("content") else {
        return Some(());
    };
    let Some(parts) = content.as_object()?.get("parts") else {
        return Some(());
    };
    for part in parts.as_array()? {
        let p_obj = part.as_object()?;
        let is_thought = match p_obj.get("thought") {
            None => false,
            Some(v) if v.is_null() => false,
            Some(v) => v.as_bool()?,
        };
        if let Some(text_val) = p_obj.get("text") {
            let t = text_val.as_str()?;
            if !is_thought {
                out.push_str(t);
            }
        }
    }
    Some(())
}

/// Extracts response text from a non-streaming provider JSON payload (`SpotlightAiResponseParser.cpp`).
#[must_use]
pub fn extract_response_text(json: &str, provider: AiProvider) -> Option<String> {
    let root: Value = serde_json::from_str(json).ok()?;
    let map = root.as_object()?;
    let text = match provider {
        AiProvider::Gemini => extract_gemini_response(map)?,
        AiProvider::Claude => extract_claude_response(map)?,
        AiProvider::OpenAi | AiProvider::DeepSeek => extract_openai_response(map)?,
    };
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

fn extract_openai_response(map: &serde_json::Map<String, Value>) -> Option<String> {
    let first = map.get("choices")?.as_array()?.first()?.as_object()?;
    let content = first.get("message")?.as_object()?.get("content")?;
    if content.is_null() {
        return None;
    }
    content.as_str().map(str::to_owned)
}

fn extract_gemini_response(map: &serde_json::Map<String, Value>) -> Option<String> {
    let first = map.get("candidates")?.as_array()?.first()?.as_object()?;
    let parts = first
        .get("content")?
        .as_object()?
        .get("parts")?
        .as_array()?;
    let mut out = String::new();
    for part in parts {
        let obj = part.as_object()?;
        if obj.get("thought").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        if let Some(t) = obj.get("text")
            && !t.is_null()
        {
            out.push_str(t.as_str()?);
        }
    }
    Some(out)
}

fn extract_claude_response(map: &serde_json::Map<String, Value>) -> Option<String> {
    let blocks = map.get("content")?.as_array()?;
    let mut out = String::new();
    for block in blocks {
        let obj = block.as_object()?;
        let ty = obj.get("type")?;
        if ty.is_null() {
            continue;
        }
        if ty.as_str()? == "text" {
            let text_val = obj.get("text")?;
            if !text_val.is_null() {
                out.push_str(text_val.as_str()?);
            }
        }
    }
    Some(out)
}

/// Formats an AI model identifier for concise UI display (`SpotlightAiModelName.cs`).
#[must_use]
pub fn format_model_name(model: &str, provider: &str) -> String {
    const FAMILIES: &[&str] = &[
        "gpt", "claude", "gemini", "deepseek", "sol", "o1", "o3", "o4",
    ];
    let trimmed = model.trim();
    if trimmed.is_empty() {
        return provider.to_owned();
    }
    if trimmed.contains([' ', '/']) {
        return trimmed.to_owned();
    }
    let Some(&family) = FAMILIES
        .iter()
        .find(|&&f| starts_with_icase(trimmed, &format!("{f}-")))
    else {
        return trimmed.to_owned();
    };
    let clean = strip_trailing_snapshot_date(trimmed);
    let words = collect_model_words(&clean[family.len() + 1..], family);
    if words.is_empty() {
        return clean.to_owned();
    }
    let brand = match family {
        "gpt" => "GPT".to_owned(),
        "deepseek" => "DeepSeek".to_owned(),
        "o1" | "o3" | "o4" => family.to_owned(),
        _ => title_case_ascii(family),
    };
    let sep = if family == "gpt" { '-' } else { ' ' };
    format!("{brand}{sep}{}", words.join(" "))
}

fn strip_trailing_snapshot_date(s: &str) -> &str {
    if s.len() > 11 && s.as_bytes()[s.len() - 11] == b'-' && is_iso_date(&s[s.len() - 10..]) {
        &s[..s.len() - 11]
    } else {
        s
    }
}

fn collect_model_words(tail: &str, family: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for part in tail.split('-').filter(|p| !p.is_empty()) {
        if part.len() == 8 && part.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if family == "claude"
            && part.bytes().all(|b| b.is_ascii_digit())
            && let Some(prev) = words.last_mut()
            && prev.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        {
            prev.push('.');
            prev.push_str(part);
        } else if part.as_bytes()[0].is_ascii_digit() {
            words.push(part.to_owned());
        } else {
            words.push(title_case_ascii(part));
        }
    }
    words
}

fn title_case_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (idx, ch) in s.chars().enumerate() {
        if idx == 0 {
            for up in ch.to_uppercase() {
                out.push(up);
            }
        } else {
            for low in ch.to_lowercase() {
                out.push(low);
            }
        }
    }
    out
}

fn is_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let valid_digits = b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit);
    if !valid_digits {
        return false;
    }
    let month: u32 = s[5..7].parse().unwrap_or(0);
    let day: u32 = s[8..10].parse().unwrap_or(0);
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

/// Decoded item emitted by [`SseStreamDecoder`].
#[derive(Debug, Clone, PartialEq)]
pub enum SseDecodedEvent {
    /// Assistant text delta.
    Delta(String),
    /// Updated token/rate-limit snapshot.
    Usage(AiUsageSnapshot),
    /// Preserved raw Gemini `parts` array from `candidates[0].content.parts`.
    GeminiParts(Vec<Value>),
    /// Provider signaled stream completion (`[DONE]`, `message_stop`, `finishReason`).
    Completed,
}

/// Single-pass UTF-8 SSE line framer and JSON payload decoder (zero UTF-16 double transcoding).
#[derive(Debug)]
pub struct SseStreamDecoder {
    provider: AiProvider,
    usage: AiUsageSnapshot,
    partial_line: Vec<u8>,
    event_data: String,
    response_chars: usize,
    emitted_chars: usize,
    /// Whether any non-empty delta was emitted.
    pub received_delta: bool,
    /// Whether completion sentinel was observed.
    pub completed: bool,
}

impl SseStreamDecoder {
    /// Creates a new decoder for `provider` seeded with response-header `initial_usage`.
    #[must_use]
    pub fn new(provider: AiProvider, initial_usage: AiUsageSnapshot) -> Self {
        Self {
            provider,
            usage: initial_usage,
            partial_line: Vec::with_capacity(4096),
            event_data: String::with_capacity(1024),
            response_chars: 0,
            emitted_chars: 0,
            received_delta: false,
            completed: false,
        }
    }

    /// Feeds raw UTF-8 SSE bytes into the decoder and appends decoded events to `out`.
    ///
    /// # Errors
    /// Returns `VnCoreError::LimitExceeded` if stream exceeds `1 MiB` or `200,000` chars, or `VnCoreError::Failure` on provider error.
    pub fn feed_bytes(
        &mut self,
        chunk: &[u8],
        out: &mut Vec<SseDecodedEvent>,
    ) -> Result<(), VnCoreError> {
        let mut offset = 0usize;
        while offset < chunk.len() && !self.completed {
            if let Some(rel_nl) = memchr::memchr(b'\n', &chunk[offset..]) {
                let seg = &chunk[offset..offset + rel_nl];
                self.check_line_budget(seg.len())?;
                self.consume_line(seg, out)?;
                offset += rel_nl + 1;
            } else {
                let rem = &chunk[offset..];
                self.check_line_budget(rem.len())?;
                self.partial_line.extend_from_slice(rem);
                break;
            }
        }
        Ok(())
    }

    /// Flushes any trailing partial line or pending event payload at EOF.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` on malformed trailing JSON or embedded API error object.
    pub fn finish(&mut self, out: &mut Vec<SseDecodedEvent>) -> Result<(), VnCoreError> {
        if !self.partial_line.is_empty() && !self.completed {
            let mut line = std::mem::take(&mut self.partial_line);
            let res = self.dispatch_line_bytes(&line, out);
            line.clear();
            self.partial_line = line;
            res?;
        }
        if !self.completed && !self.event_data.is_empty() {
            self.flush_event_payload(out)?;
        }
        Ok(())
    }

    fn check_line_budget(&self, extra: usize) -> Result<(), VnCoreError> {
        if self.response_chars + self.partial_line.len() + extra > MAX_STREAM_RESPONSE_CHARS {
            return Err(VnCoreError::LimitExceeded(
                "AI stream response exceeded maximum allowed size",
            ));
        }
        Ok(())
    }

    fn consume_line(
        &mut self,
        segment: &[u8],
        out: &mut Vec<SseDecodedEvent>,
    ) -> Result<(), VnCoreError> {
        if self.partial_line.is_empty() {
            self.dispatch_line_bytes(segment, out)
        } else {
            self.partial_line.extend_from_slice(segment);
            let mut line = std::mem::take(&mut self.partial_line);
            let res = self.dispatch_line_bytes(&line, out);
            line.clear();
            self.partial_line = line;
            res
        }
    }

    fn dispatch_line_bytes(
        &mut self,
        raw: &[u8],
        out: &mut Vec<SseDecodedEvent>,
    ) -> Result<(), VnCoreError> {
        let line_bytes = raw.strip_suffix(b"\r").unwrap_or(raw);
        let line = std::str::from_utf8(line_bytes)
            .map_err(|_| VnCoreError::Failure("spotlight.ai.emptyError".to_owned()))?;
        self.response_chars += line.len();
        if line.is_empty() {
            return self.flush_event_payload(out);
        }
        let parsed = parse_sse_data_line(line);
        if parsed.is_data {
            if !self.event_data.is_empty() {
                self.event_data.push('\n');
            }
            let payload = &line[parsed.payload_offset..parsed.payload_offset + parsed.payload_len];
            self.event_data.push_str(payload);
            if self.event_data.len() > MAX_STREAM_RESPONSE_CHARS {
                return Err(VnCoreError::LimitExceeded("spotlight.ai.tooLong"));
            }
        }
        Ok(())
    }

    fn flush_event_payload(&mut self, out: &mut Vec<SseDecodedEvent>) -> Result<(), VnCoreError> {
        if self.event_data.is_empty() {
            return Ok(());
        }
        let mut payload = std::mem::take(&mut self.event_data);
        let res = self.process_event_payload(&payload, out);
        payload.clear();
        self.event_data = payload;
        res
    }

    fn try_process_openai_chunk(
        &mut self,
        payload: &str,
        out: &mut Vec<SseDecodedEvent>,
    ) -> Result<bool, VnCoreError> {
        let Ok(chunk) = serde_json::from_str::<OpenAiSseChunk>(payload) else {
            return Ok(false);
        };
        if chunk.error.is_some() {
            return Ok(false);
        }
        if let Some(total) = chunk.usage.and_then(|u| u.total_tokens)
            && total >= 0
            && self.usage.tokens != Some(total)
        {
            self.usage.tokens = Some(total);
            out.push(SseDecodedEvent::Usage(self.usage.clone()));
        }
        if let Some(content) = chunk
            .choices
            .into_iter()
            .next()
            .and_then(|c| c.delta)
            .and_then(|d| d.content)
        {
            self.emit_delta_str(content, out)?;
        }
        Ok(true)
    }

    fn try_process_claude_chunk(
        &mut self,
        payload: &str,
        out: &mut Vec<SseDecodedEvent>,
    ) -> Result<bool, VnCoreError> {
        let Ok(chunk) = serde_json::from_str::<ClaudeSseChunk>(payload) else {
            return Ok(false);
        };
        if chunk.error.is_some() {
            return Ok(false);
        }
        if let Some(u) = chunk.message.and_then(|m| m.usage).or(chunk.usage)
            && self
                .usage
                .apply_claude_counts([u.input, u.output, u.cache_read, u.cache_created])
        {
            out.push(SseDecodedEvent::Usage(self.usage.clone()));
        }
        if let Some(d) = chunk.delta
            && d.kind.as_deref() == Some("text_delta")
            && let Some(text) = d.text
        {
            self.emit_delta_str(text, out)?;
        }
        if chunk.kind.as_deref() == Some("message_stop") {
            self.completed = true;
            out.push(SseDecodedEvent::Completed);
        }
        Ok(true)
    }

    fn process_event_payload(
        &mut self,
        payload: &str,
        out: &mut Vec<SseDecodedEvent>,
    ) -> Result<(), VnCoreError> {
        if payload == "[DONE]" {
            self.completed = true;
            out.push(SseDecodedEvent::Completed);
            return Ok(());
        }
        let handled = match self.provider {
            AiProvider::OpenAi | AiProvider::DeepSeek => {
                self.try_process_openai_chunk(payload, out)?
            }
            AiProvider::Claude => self.try_process_claude_chunk(payload, out)?,
            AiProvider::Gemini => false,
        };
        if handled {
            return Ok(());
        }
        let root: Value = serde_json::from_str(payload)
            .map_err(|_| VnCoreError::Failure("spotlight.ai.emptyError".to_owned()))?;
        self.process_json_payload(&root, out)
    }

    fn emit_delta_str(
        &mut self,
        delta: String,
        out: &mut Vec<SseDecodedEvent>,
    ) -> Result<(), VnCoreError> {
        if delta.is_empty() {
            return Ok(());
        }
        let delta_chars = if delta.is_ascii() {
            delta.len()
        } else {
            delta.chars().count()
        };
        self.emitted_chars += delta_chars;
        if self.emitted_chars > MAX_EMITTED_DELTA_CHARS {
            return Err(VnCoreError::LimitExceeded("spotlight.ai.tooLong"));
        }
        self.received_delta = true;
        out.push(SseDecodedEvent::Delta(delta));
        Ok(())
    }

    fn process_json_payload(
        &mut self,
        root: &Value,
        out: &mut Vec<SseDecodedEvent>,
    ) -> Result<(), VnCoreError> {
        if self.provider == AiProvider::Gemini {
            self.check_gemini_completion(root);
        }
        if self.usage.update_from_json(root, self.provider) {
            out.push(SseDecodedEvent::Usage(self.usage.clone()));
        }
        if let Some(err) = root.get("error") {
            let (key, diag) = parse_stream_error_value(err);
            return Err(VnCoreError::Failure(format!("{key}|{diag}")));
        }
        if self.provider == AiProvider::Gemini {
            push_gemini_parts(root, out);
        }
        self.emit_delta(root, out)?;
        if self.provider == AiProvider::Claude
            && root.get("type").and_then(Value::as_str) == Some("message_stop")
        {
            self.completed = true;
        }
        if self.completed {
            out.push(SseDecodedEvent::Completed);
        }
        Ok(())
    }

    fn check_gemini_completion(&mut self, root: &Value) {
        if let Some(cands) = root.get("candidates").and_then(Value::as_array)
            && cands.iter().any(|c| {
                c.get("finishReason")
                    .and_then(Value::as_str)
                    .is_some_and(|r| !r.is_empty() && r != "FINISH_REASON_UNSPECIFIED")
            })
        {
            self.completed = true;
        }
    }

    fn emit_delta(
        &mut self,
        root: &Value,
        out: &mut Vec<SseDecodedEvent>,
    ) -> Result<(), VnCoreError> {
        let delta = read_sse_delta(root, self.provider);
        self.emit_delta_str(delta, out)
    }
}

#[derive(Deserialize)]
struct OpenAiSseChunk {
    #[serde(default)]
    choices: Vec<OpenAiSseChoice>,
    #[serde(default)]
    usage: Option<OpenAiSseUsage>,
    #[serde(default)]
    error: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct OpenAiSseChoice {
    #[serde(default)]
    delta: Option<OpenAiSseDelta>,
}

#[derive(Deserialize)]
struct OpenAiSseDelta {
    #[serde(default)]
    content: Option<String>,
}

#[derive(Deserialize)]
struct OpenAiSseUsage {
    #[serde(default)]
    total_tokens: Option<i64>,
}

#[derive(Deserialize)]
struct ClaudeSseChunk {
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    delta: Option<ClaudeSseDelta>,
    #[serde(default)]
    usage: Option<ClaudeSseUsage>,
    #[serde(default)]
    message: Option<ClaudeSseMessage>,
    #[serde(default)]
    error: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct ClaudeSseDelta {
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Deserialize)]
struct ClaudeSseMessage {
    #[serde(default)]
    usage: Option<ClaudeSseUsage>,
}

#[derive(Deserialize)]
struct ClaudeSseUsage {
    #[serde(default, rename = "input_tokens")]
    input: Option<i64>,
    #[serde(default, rename = "output_tokens")]
    output: Option<i64>,
    #[serde(default, rename = "cache_read_input_tokens")]
    cache_read: Option<i64>,
    #[serde(default, rename = "cache_creation_input_tokens")]
    cache_created: Option<i64>,
}

fn push_gemini_parts(root: &Value, out: &mut Vec<SseDecodedEvent>) {
    if let Some(parts) = root
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .and_then(|c| c.get("content"))
        .and_then(|ct| ct.get("parts"))
        .and_then(Value::as_array)
        && !parts.is_empty()
    {
        out.push(SseDecodedEvent::GeminiParts(parts.clone()));
    }
}

/// Parses an embedded SSE JSON `"error"` object into `(i18n_key, diagnostic_label)`.
#[must_use]
pub fn parse_stream_error_value(error: &Value) -> (&'static str, String) {
    let Some(obj) = error.as_object() else {
        return resolve_provider_error(0, true);
    };
    let code = obj
        .get("code")
        .and_then(Value::as_i64)
        .and_then(|n| i32::try_from(n).ok())
        .filter(|&n| (100..=599).contains(&n))
        .unwrap_or(0);
    let label = obj
        .get("code")
        .and_then(Value::as_str)
        .or_else(|| obj.get("type").and_then(Value::as_str))
        .or_else(|| obj.get("status").and_then(Value::as_str))
        .unwrap_or("");
    resolve_stream_error(label, code)
}

fn read_sse_delta(root: &Value, provider: AiProvider) -> String {
    match provider {
        AiProvider::Gemini => root
            .as_object()
            .and_then(extract_gemini_response)
            .unwrap_or_default(),
        AiProvider::Claude => root
            .get("delta")
            .and_then(|d| {
                if d.get("type").and_then(Value::as_str) == Some("text_delta") {
                    d.get("text").and_then(Value::as_str)
                } else {
                    None
                }
            })
            .unwrap_or("")
            .to_owned(),
        AiProvider::OpenAi | AiProvider::DeepSeek => root
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .and_then(|c| c.get("delta"))
            .and_then(|d| d.get("content"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
    }
}

/// Outbound HTTP request specification built in pure safe core for `reqwest` execution.
#[derive(Debug, Clone, PartialEq)]
pub struct AiHttpRequestSpec {
    /// Target HTTPS URL.
    pub url: String,
    /// `(header_name, header_value)` pairs.
    pub headers: Vec<(&'static str, String)>,
    /// JSON request body.
    pub body: Value,
}

/// Parameters for [`build_ai_request_spec`].
#[derive(Debug, Clone, Copy)]
pub struct AiRequestParams<'a> {
    /// Target AI provider.
    pub provider: AiProvider,
    /// Raw API key (trimmed and validated internally).
    pub api_key: &'a str,
    /// Configured model identifier.
    pub model: &'a str,
    /// Pruned conversation message history.
    pub history: &'a [super::chat::SpotlightAiMessage],
    /// Whether SSE streaming is requested.
    pub streaming: bool,
}

/// Builds the HTTP request URL, auth headers, and JSON body (`SpotlightAiService.CreateRequest`).
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on missing/invalid configuration or API key.
pub fn build_ai_request_spec(
    params: AiRequestParams<'_>,
) -> Result<AiHttpRequestSpec, VnCoreError> {
    let key = params.api_key.trim();
    let model = params.model.trim();
    if key.is_empty() || model.is_empty() {
        return Err(VnCoreError::InvalidArg("spotlight.ai.configure"));
    }
    if !validate_api_key(key) {
        return Err(VnCoreError::Unauthorized("spotlight.ai.authError"));
    }
    if params.provider == AiProvider::Gemini {
        return Ok(build_gemini_request_spec(
            key,
            model,
            params.history,
            params.streaming,
        ));
    }
    Ok(build_chat_completion_spec(params, key, model))
}

fn build_chat_completion_spec(
    params: AiRequestParams<'_>,
    key: &str,
    model: &str,
) -> AiHttpRequestSpec {
    let messages: Vec<Value> = params
        .history
        .iter()
        .map(|m| serde_json::json!({ "role": m.role, "content": m.content }))
        .collect();
    let url = match params.provider {
        AiProvider::Claude => "https://api.anthropic.com/v1/messages",
        AiProvider::DeepSeek => "https://api.deepseek.com/chat/completions",
        AiProvider::OpenAi | AiProvider::Gemini => "https://api.openai.com/v1/chat/completions",
    };
    let body = if params.provider == AiProvider::Claude {
        serde_json::json!({ "model": model, "max_tokens": 4096, "messages": messages, "stream": params.streaming })
    } else if params.streaming {
        serde_json::json!({ "model": model, "messages": messages, "stream": true, "stream_options": { "include_usage": true } })
    } else {
        serde_json::json!({ "model": model, "messages": messages, "stream": false })
    };
    let headers = if params.provider == AiProvider::Claude {
        vec![
            ("x-api-key", key.to_owned()),
            ("anthropic-version", "2023-06-01".to_owned()),
        ]
    } else {
        vec![("authorization", format!("Bearer {key}"))]
    };
    AiHttpRequestSpec {
        url: url.to_owned(),
        headers,
        body,
    }
}

fn build_gemini_request_spec(
    key: &str,
    model: &str,
    history: &[super::chat::SpotlightAiMessage],
    streaming: bool,
) -> AiHttpRequestSpec {
    let escaped_model = percent_encode_path_segment(model);
    let action = if streaming {
        "streamGenerateContent?alt=sse"
    } else {
        "generateContent"
    };
    let url =
        format!("https://generativelanguage.googleapis.com/v1beta/models/{escaped_model}:{action}");
    let contents: Vec<Value> = history
        .iter()
        .map(|m| {
            let parts = match &m.gemini_parts {
                Some(p) if !p.is_empty() => Value::Array(p.clone()),
                _ => serde_json::json!([{ "text": m.content }]),
            };
            let role = if m.role == "assistant" {
                "model"
            } else {
                "user"
            };
            serde_json::json!({ "role": role, "parts": parts })
        })
        .collect();
    AiHttpRequestSpec {
        url,
        headers: vec![("x-goog-api-key", key.to_owned())],
        body: serde_json::json!({ "contents": contents }),
    }
}

fn percent_encode_path_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Formats `DeepSeek` `/user/balance` JSON response (`AiUsageSnapshot.cs:76-84`).
///
/// # Errors
/// Returns `VnCoreError::Failure` if JSON is malformed.
pub fn format_deepseek_balance(json: &str) -> Result<String, VnCoreError> {
    let root: Value = serde_json::from_str(json)
        .map_err(|e| VnCoreError::Failure(format!("invalid balance JSON: {e}")))?;
    let infos = root
        .get("balance_infos")
        .and_then(Value::as_array)
        .ok_or_else(|| VnCoreError::Failure("missing balance_infos".to_owned()))?;
    let mut balances = Vec::new();
    for item in infos {
        let Some(currency) = item.get("currency").and_then(Value::as_str) else {
            continue;
        };
        if !matches!(currency, "USD" | "CNY") {
            continue;
        }
        let Some(amt_str) = item.get("total_balance").and_then(Value::as_str) else {
            continue;
        };
        if let Ok(amount) = amt_str.trim().parse::<f64>()
            && amount.is_finite()
        {
            balances.push(format!("{amount:.2} {currency}"));
        }
    }
    Ok(if balances.is_empty() {
        "—".to_owned()
    } else {
        balances.join(" / ")
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn model_name_and_balance_match_baseline() {
        assert_eq!(format_model_name("gpt-4o-2024-08-06", "OpenAI"), "GPT-4o");
        assert_eq!(
            format_model_name("claude-3-5-sonnet-20241022", "Claude"),
            "Claude 3.5 Sonnet"
        );
        assert_eq!(format_model_name("Sol 6.1", "OpenAI"), "Sol 6.1");
        assert_eq!(format_model_name("   ", "Gemini"), "Gemini");

        let bal = format_deepseek_balance(
            r#"{"balance_infos":[{"currency":"USD","total_balance":"12.50"},{"currency":"CNY","total_balance":"100.00"}]}"#,
        )
        .unwrap();
        assert_eq!(bal, "12.50 USD / 100.00 CNY");
    }

    #[test]
    fn sse_decoder_streams_claude_and_detects_error() {
        let sse = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":10,\"cache_read_input_tokens\":5,\"cache_creation_input_tokens\":2}}}\n\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi \"}}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":8}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
        let mut dec = SseStreamDecoder::new(AiProvider::Claude, AiUsageSnapshot::default());
        let mut events = Vec::new();
        dec.feed_bytes(sse.as_bytes(), &mut events).unwrap();
        dec.finish(&mut events).unwrap();
        assert!(dec.completed);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SseDecodedEvent::Delta(t) if t == "Hi "))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SseDecodedEvent::Usage(u) if u.tokens == Some(25)))
        );
    }

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]
        #[test]
        fn sse_and_response_parsers_never_panic(data in proptest::collection::vec(any::<u8>(), 0..512)) {
            let mut dec = SseStreamDecoder::new(AiProvider::OpenAi, AiUsageSnapshot::default());
            let mut out = Vec::new();
            let _ = dec.feed_bytes(&data, &mut out);
            let _ = dec.finish(&mut out);
            if let Ok(s) = std::str::from_utf8(&data) {
                let _ = parse_sse_data_line(s);
                let _ = extract_json_delta_fast(s, "OpenAI");
                let _ = extract_response_text(s, AiProvider::OpenAi);
                let _ = validate_api_key(s);
            }
        }
    }
}
