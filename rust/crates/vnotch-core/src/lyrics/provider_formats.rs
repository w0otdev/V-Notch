//! Wire-format parsers for multi-source synced and word-timed lyrics providers.

use std::borrow::Cow;

use serde_json::Value;

use super::matching::is_credit_header_line;
use super::parser::{
    LyricFormatKind, ParsedLyricWord, ParsedLyrics, backfill_zero_duration_words,
    decode_html_entities, parse_lyrics,
};
use super::provider::{LyricsSyncTier, classify_sync_tier};

const TICKS_PER_MS: f64 = 10_000.0;
const TICKS_PER_SEC: f64 = 10_000_000.0;
const MAX_TICKS_F64: f64 = 864_000_000_000.0;

/// Parsed outcome from a lyrics provider HTTP payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderPayloadResult {
    /// Successfully parsed lyrics and detected synchronization tier.
    Parsed(LyricsSyncTier, ParsedLyrics),
    /// Secondary HTTPS URL (such as a `.ttml` storage object) that must be fetched.
    RedirectUrl(String),
    /// Payload contained no usable lyrics.
    Empty,
}

/// Parses TTML, LRC, `RichSync`, `KPoe`/`LyricsPlus`, `BetterLyrics`/`Portato`, `PaxSenix`, Spotify, or `Qobuzify` JSON payloads.
#[must_use]
pub fn parse_structured_lyrics_payload(bytes: &[u8]) -> ProviderPayloadResult {
    let trimmed = trim_bom_and_ws(bytes);
    if trimmed.is_empty() {
        return ProviderPayloadResult::Empty;
    }
    if trimmed.starts_with(b"<") {
        return wrap_parsed(parse_lyrics(trimmed, false, LyricFormatKind::Ttml).ok());
    }
    if looks_like_raw_lrc(trimmed) {
        return parse_lrc_filtered(trimmed);
    }
    let Ok(val) = serde_json::from_slice::<Value>(trimmed) else {
        return parse_lrc_filtered(trimmed);
    };
    parse_json_lyrics_value(&val, 0)
}

fn trim_bom_and_ws(bytes: &[u8]) -> &[u8] {
    let no_bom = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let start = no_bom
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(no_bom.len());
    &no_bom[start..]
}

fn looks_like_raw_lrc(trimmed: &[u8]) -> bool {
    trimmed.len() >= 6 && trimmed[0] == b'[' && (trimmed[1].is_ascii_digit() || trimmed[1] == b't')
}

pub(crate) fn parse_lrc_filtered(bytes: &[u8]) -> ProviderPayloadResult {
    let Ok(mut parsed) = parse_lyrics(bytes, false, LyricFormatKind::Lrc) else {
        return ProviderPayloadResult::Empty;
    };
    filter_credit_headers(&mut parsed);
    wrap_parsed(Some(parsed))
}

pub(crate) fn filter_credit_headers(parsed: &mut ParsedLyrics) {
    let buf = &parsed.text;
    parsed.lines.retain(|line| {
        let s = line.utf8_offset as usize;
        let e = s.saturating_add(line.utf8_len as usize);
        let txt = buf.get(s..e).unwrap_or("");
        !is_credit_header_line(txt, line.start_ticks)
    });
}

pub(crate) fn wrap_parsed(maybe: Option<ParsedLyrics>) -> ProviderPayloadResult {
    let Some(mut parsed) = maybe else {
        return ProviderPayloadResult::Empty;
    };
    backfill_zero_duration_words(&mut parsed, true);
    classify_sync_tier(&parsed, false).map_or(ProviderPayloadResult::Empty, |tier| {
        ProviderPayloadResult::Parsed(tier, parsed)
    })
}

fn parse_json_lyrics_value(val: &Value, depth: u8) -> ProviderPayloadResult {
    if depth > 3 {
        return ProviderPayloadResult::Empty;
    }
    match val {
        Value::String(s) => parse_inline_text_field(s),
        Value::Array(arr) => parse_json_lines_array(arr),
        Value::Object(map) => {
            let result = parse_json_object_envelope(map, depth);
            let syllable_timing = map
                .get("Type")
                .or_else(|| map.get("type"))
                .and_then(Value::as_str)
                .is_some_and(|kind| kind.eq_ignore_ascii_case("syllable"));
            match result {
                ProviderPayloadResult::Parsed(LyricsSyncTier::Word, parsed) if syllable_timing => {
                    ProviderPayloadResult::Parsed(LyricsSyncTier::Syllable, parsed)
                }
                other => other,
            }
        }
        _ => ProviderPayloadResult::Empty,
    }
}

fn parse_inline_text_field(raw: &str) -> ProviderPayloadResult {
    let t = raw.trim();
    if t.is_empty() {
        return ProviderPayloadResult::Empty;
    }
    if t.starts_with('<') {
        return wrap_parsed(parse_lyrics(t.as_bytes(), false, LyricFormatKind::Ttml).ok());
    }
    if t.starts_with("[{")
        && let Some(rich) = parse_musixmatch_richsync_str(t)
    {
        return wrap_parsed(Some(rich));
    }
    parse_lrc_filtered(t.as_bytes())
}

fn parse_json_object_envelope(
    map: &serde_json::Map<String, Value>,
    depth: u8,
) -> ProviderPayloadResult {
    if map.get("error").and_then(Value::as_bool) == Some(true)
        || map.get("ok").and_then(Value::as_bool) == Some(false)
        || map.get("available").and_then(Value::as_bool) == Some(false)
    {
        return ProviderPayloadResult::Empty;
    }
    for key in ["ttml", "richSyncLyrics", "richsync", "richsync_body"] {
        if let Some(s) = map.get(key).and_then(Value::as_str) {
            let hit = parse_inline_text_field(s);
            if hit != ProviderPayloadResult::Empty {
                return hit;
            }
        }
    }
    for arr_key in ["lyrics", "lines", "content", "Content", "timedLyricsData"] {
        if let Some(v) = map.get(arr_key) {
            let hit = parse_json_lyrics_value(v, depth + 1);
            if hit != ProviderPayloadResult::Empty {
                return hit;
            }
        }
    }
    parse_json_object_fallbacks(map, depth)
}

fn parse_json_object_fallbacks(
    map: &serde_json::Map<String, Value>,
    depth: u8,
) -> ProviderPayloadResult {
    for lrc_key in ["syncedLyrics", "syncedLyric", "lrc", "subtitle_body"] {
        if let Some(s) = map.get(lrc_key).and_then(Value::as_str) {
            let hit = parse_inline_text_field(s);
            if hit != ProviderPayloadResult::Empty {
                return hit;
            }
        }
    }
    if let Some(data) = map.get("data") {
        let hit = parse_json_lyrics_value(data, depth + 1);
        if hit != ProviderPayloadResult::Empty {
            return hit;
        }
    }
    extract_ttml_redirect(map).map_or(
        ProviderPayloadResult::Empty,
        ProviderPayloadResult::RedirectUrl,
    )
}

fn is_valid_public_ttml_host(host: &str) -> bool {
    if host.parse::<std::net::IpAddr>().is_ok() {
        return false;
    }
    let lower = host.to_ascii_lowercase();
    if lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.strip_suffix(".local").is_some()
        || lower.ends_with(".internal")
        || lower.ends_with(".home.arpa")
        || !lower.contains('.')
        || lower.starts_with('.')
        || lower.ends_with('.')
        || lower.contains("..")
    {
        return false;
    }
    lower.split('.').all(|lbl| {
        !lbl.is_empty()
            && !lbl.starts_with('-')
            && !lbl.ends_with('-')
            && lbl.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

fn is_valid_ttml_redirect_url(url: &str) -> bool {
    let trimmed = url.trim();
    let Some(rest) = trimmed
        .get(..8)
        .filter(|s| s.eq_ignore_ascii_case("https://"))
        .map(|_| &trimmed[8..])
    else {
        return false;
    };
    if rest.contains(['\\', '@']) || rest.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.starts_with('[') || authority.contains(['[', ']']) {
        return false;
    }
    let host = if let Some((h, port)) = authority.split_once(':') {
        if port != "443" {
            return false;
        }
        h
    } else {
        authority
    };
    is_valid_public_ttml_host(host)
}

fn extract_ttml_redirect(map: &serde_json::Map<String, Value>) -> Option<String> {
    for key in ["lyricsUrl", "ttmlUrl", "url"] {
        if let Some(u) = map.get(key).and_then(Value::as_str).map(str::trim)
            && is_valid_ttml_redirect_url(u)
        {
            return Some(u.to_owned());
        }
    }
    let isrc = map.get("isrc").and_then(Value::as_str).map(str::trim)?;
    if !isrc.is_empty() && isrc.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Some(format!("https://lyrics-storage.binimum.org/{isrc}.ttml"));
    }
    None
}

fn parse_json_lines_array(arr: &[Value]) -> ProviderPayloadResult {
    if arr.is_empty() {
        return ProviderPayloadResult::Empty;
    }
    if arr.first().and_then(|v| v.get("ts")).is_some()
        && arr
            .first()
            .and_then(|v| v.get("l").or_else(|| v.get("x")))
            .is_some()
    {
        return wrap_parsed(parse_richsync_items(arr));
    }
    let scale = detect_array_time_scale(arr);
    let mut out = ParsedLyrics::default();
    for item in arr {
        append_json_line_item(item, scale, &mut out);
    }
    out.lines.sort_by_key(|l| l.start_ticks);
    backfill_zero_duration_words(&mut out, true);
    wrap_parsed(Some(out))
}

fn detect_array_time_scale(arr: &[Value]) -> f64 {
    let (mut max_val, mut has_fraction, mut timed_count) = (0.0f64, false, 0usize);
    for item in arr {
        if item.get("startTimeMs").is_some()
            || item.get("timestamp").is_some()
            || item.get("cueRange").is_some()
        {
            return TICKS_PER_MS;
        }
        sample_time_scale(item, &mut max_val, &mut has_fraction, &mut timed_count);
        if let Some(words) = extract_words_array(item) {
            for w in words {
                if w.get("startTimeMs").is_none() {
                    sample_time_scale(w, &mut max_val, &mut has_fraction, &mut timed_count);
                }
            }
        }
    }
    let is_sec = max_val > 0.0
        && ((has_fraction && max_val <= 3600.0 && (max_val < 1200.0 || timed_count >= 10))
            || (timed_count >= 3 && max_val < 1200.0));
    if is_sec { TICKS_PER_SEC } else { TICKS_PER_MS }
}

fn sample_time_scale(
    obj: &Value,
    max_val: &mut f64,
    has_fraction: &mut bool,
    timed_count: &mut usize,
) {
    for key in ["startTime", "endTime", "time", "start", "begin", "end"] {
        if let Some(v) = read_num(obj, &[key]) {
            *timed_count += 1;
            *max_val = max_val.max(v);
            if v.fract().abs() > 1e-4 {
                *has_fraction = true;
            }
        }
    }
}

fn append_json_line_item(item: &Value, scale: f64, out: &mut ParsedLyrics) {
    let item = item.get("Lead").unwrap_or(item);
    // Qobuzify uses seconds even when every timestamp is an integer.
    let scale = if item.get("StartTime").is_some() {
        TICKS_PER_SEC
    } else {
        scale
    };
    let Some(mut line_ticks) = extract_item_start_ticks(item, scale) else {
        return;
    };
    let explicit_text = extract_line_label(item);
    let words_arr = extract_words_array(item);
    let (label, mut words) = build_line_and_words(explicit_text, words_arr, scale);
    if label.trim().is_empty() {
        return;
    }
    if let Some(first) = words.first() {
        line_ticks = line_ticks.min(first.start_ticks);
    }
    if let Some(line_end) = extract_item_end_ticks(item, line_ticks, scale) {
        fill_line_word_ends(&mut words, line_end);
    }
    push_custom_line(out, line_ticks, &label, &words);
}

fn extract_item_end_ticks(item: &Value, line_ticks: i64, scale: f64) -> Option<i64> {
    if let Some(ms) = item
        .get("cueRange")
        .and_then(|c| read_num(c, &["endTimeMilliseconds"]))
    {
        return to_ticks(ms, TICKS_PER_MS);
    }
    if let Some(ms) = read_num(item, &["endTimeMs"]) {
        return to_ticks(ms, TICKS_PER_MS);
    }
    let dur_scale = if item.get("startTimeMs").is_some() || item.get("timestamp").is_some() {
        TICKS_PER_MS
    } else {
        scale
    };
    if let Some(e) = read_num(item, &["endTime", "EndTime", "end"]) {
        return to_ticks(e, dur_scale);
    }
    if let Some(d) = read_num(item, &["durationMs"]) {
        return Some(line_ticks.saturating_add(to_ticks(d, TICKS_PER_MS)?));
    }
    if let Some(d) = read_num(item, &["durationSec", "durationSeconds"]) {
        return Some(line_ticks.saturating_add(to_ticks(d, TICKS_PER_SEC)?));
    }
    read_num(item, &["duration"])
        .and_then(|d| to_ticks(d, dur_scale))
        .map(|d| line_ticks.saturating_add(d))
}

fn fill_line_word_ends(words: &mut [ParsedLyricWord], line_end: i64) {
    for i in 0..words.len() {
        let start = words[i].start_ticks;
        if words[i].end_ticks > start {
            continue;
        }
        if let Some(next_start) = words[i + 1..]
            .iter()
            .map(|w| w.start_ticks)
            .find(|&t| t > start)
        {
            words[i].end_ticks = next_start;
        } else if line_end > start {
            words[i].end_ticks = line_end;
        }
    }
}

fn extract_item_start_ticks(item: &Value, scale: f64) -> Option<i64> {
    if let Some(ms) = item
        .get("cueRange")
        .and_then(|c| read_num(c, &["startTimeMilliseconds"]))
    {
        return to_ticks(ms, TICKS_PER_MS);
    }
    if let Some(ms) = read_num(item, &["startTimeMs", "timestamp"]) {
        return to_ticks(ms, TICKS_PER_MS);
    }
    let raw = read_num(item, &["time", "startTime", "StartTime", "start", "begin"])?;
    to_ticks(raw, scale)
}

fn extract_line_label(item: &Value) -> &str {
    for key in ["text", "Text", "lyricLine", "line"] {
        if let Some(s) = item.get(key).and_then(Value::as_str) {
            return s;
        }
    }
    if let Some(s) = item.get("words").and_then(Value::as_str) {
        return s;
    }
    ""
}

fn extract_words_array(item: &Value) -> Option<&[Value]> {
    for key in ["syllabus", "syllables", "Syllables", "parts"] {
        if let Some(arr) = item.get(key).and_then(Value::as_array)
            && !arr.is_empty()
        {
            return Some(arr.as_slice());
        }
    }
    item.get("words")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .map(Vec::as_slice)
}

fn decode_entities_cow(s: &str) -> Cow<'_, str> {
    if s.contains('&') {
        Cow::Owned(decode_html_entities(s))
    } else {
        Cow::Borrowed(s)
    }
}

fn build_line_and_words(
    explicit_text: &str,
    words_arr: Option<&[Value]>,
    scale: f64,
) -> (String, Vec<ParsedLyricWord>) {
    let Some(raw_words) = words_arr else {
        return (
            decode_entities_cow(explicit_text.trim()).into_owned(),
            Vec::new(),
        );
    };
    if explicit_text.trim().is_empty() {
        return synthesize_label_from_words(raw_words, scale);
    }
    let clean_line = decode_entities_cow(explicit_text.trim()).into_owned();
    let aligned = align_words_to_line(&clean_line, raw_words, scale);
    if aligned.is_empty() {
        let (synth_text, synth_words) = synthesize_label_from_words(raw_words, scale);
        if !synth_words.is_empty() {
            return (synth_text, synth_words);
        }
    }
    (clean_line, aligned)
}

fn align_words_to_line(line_text: &str, raw_words: &[Value], scale: f64) -> Vec<ParsedLyricWord> {
    let mut out = Vec::with_capacity(raw_words.len());
    let mut cursor = 0usize;
    let mut prev_ticks: Option<i64> = None;
    for w in raw_words {
        let Some((tok, start_raw, end_raw)) = read_word_token(w, scale) else {
            continue;
        };
        let decoded = decode_entities_cow(tok);
        let tok_trim = decoded.trim();
        if tok_trim.is_empty() {
            continue;
        }
        let Some(rel) = line_text.get(cursor..).and_then(|s| s.find(tok_trim)) else {
            return Vec::new();
        };
        let found = cursor + rel;
        let start = prev_ticks.map_or(start_raw, |prev| start_raw.max(prev));
        let end = end_raw.max(start);
        out.push(make_word(start, end, found, tok_trim.len()));
        prev_ticks = Some(start);
        cursor = found + tok_trim.len();
    }
    out
}

fn synthesize_label_from_words(raw_words: &[Value], scale: f64) -> (String, Vec<ParsedLyricWord>) {
    let mut text = String::new();
    let mut words = Vec::with_capacity(raw_words.len());
    let mut prev_ticks: Option<i64> = None;
    let mut last_was_part = false;
    for w in raw_words {
        let Some((tok, start_raw, end_raw)) = read_word_token(w, scale) else {
            continue;
        };
        let decoded = decode_entities_cow(tok);
        let is_part = w
            .get("part")
            .or_else(|| w.get("IsPartOfWord"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let trimmed = if is_part {
            decoded.trim_end()
        } else {
            decoded.as_ref()
        };
        if trimmed.trim().is_empty() {
            continue;
        }
        if !last_was_part && needs_space_between(&text, trimmed) {
            text.push(' ');
        }
        let off = text.len();
        text.push_str(trimmed);
        let start = prev_ticks.map_or(start_raw, |prev| start_raw.max(prev));
        let end = end_raw.max(start);
        words.push(make_word(start, end, off, trimmed.len()));
        prev_ticks = Some(start);
        last_was_part = is_part;
    }
    trim_synthesized_line(text, words)
}

fn needs_space_between(prev_text: &str, next_tok: &str) -> bool {
    let Some(prev_ch) = prev_text.chars().next_back() else {
        return false;
    };
    let Some(next_ch) = next_tok.chars().next() else {
        return false;
    };
    if prev_ch.is_whitespace() || next_ch.is_whitespace() {
        return false;
    }
    if is_no_space_before_punct(next_ch) || is_no_space_after_open(prev_ch) {
        return false;
    }
    !(is_cjk_char(prev_ch) && is_cjk_char(next_ch))
}

fn is_no_space_before_punct(ch: char) -> bool {
    matches!(
        ch,
        ',' | '.'
            | '!'
            | '?'
            | ';'
            | ':'
            | ')'
            | ']'
            | '}'
            | '\''
            | '’'
            | '”'
            | '»'
            | '%'
            | '。'
            | '、'
            | '，'
            | '！'
            | '？'
            | '；'
            | '：'
            | '）'
            | '】'
            | '」'
            | '』'
            | '》'
            | '…'
    )
}

fn is_no_space_after_open(ch: char) -> bool {
    matches!(
        ch,
        '(' | '[' | '{' | '‘' | '“' | '«' | '（' | '【' | '「' | '『' | '《'
    )
}

fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3040..=0x30FF
            | 0x31F0..=0x31FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFF66..=0xFF9F
    )
}

fn trim_synthesized_line(
    mut raw: String,
    words: Vec<ParsedLyricWord>,
) -> (String, Vec<ParsedLyricWord>) {
    let lead = raw.len() - raw.trim_start().len();
    raw.truncate(raw.trim_end().len());
    if lead > 0 {
        raw.drain(..lead);
    }
    if raw.is_empty() {
        return (raw, Vec::new());
    }
    let max_len = raw.len();
    let mut adj = Vec::with_capacity(words.len());
    for w in words {
        let off = (w.utf8_offset as usize).saturating_sub(lead);
        let end =
            ((w.utf8_offset as usize + w.utf8_len as usize).saturating_sub(lead)).min(max_len);
        if end > off && raw.is_char_boundary(off) && raw.is_char_boundary(end) {
            adj.push(make_word(w.start_ticks, w.end_ticks, off, end - off));
        }
    }
    (raw, adj)
}

fn read_word_token(w: &Value, scale: f64) -> Option<(&str, i64, i64)> {
    let tok = w
        .get("text")
        .or_else(|| w.get("Text"))
        .or_else(|| w.get("word"))
        .or_else(|| w.get("c"))
        .and_then(Value::as_str)?;
    let (start_num, dur_scale) = if let Some(ms) = read_num(w, &["startTimeMs"]) {
        (to_ticks(ms, TICKS_PER_MS)?, TICKS_PER_MS)
    } else {
        let raw = read_num(w, &["time", "startTime", "StartTime", "begin", "start"])?;
        (to_ticks(raw, scale)?, scale)
    };
    let end_num = if let Some(ms) = read_num(w, &["endTimeMs"]) {
        to_ticks(ms, TICKS_PER_MS)?
    } else if let Some(e) = read_num(w, &["endTime", "EndTime", "end"]) {
        to_ticks(e, dur_scale)?
    } else if let Some(d) = read_num(w, &["durationMs"]) {
        start_num.saturating_add(to_ticks(d, TICKS_PER_MS).unwrap_or(0))
    } else if let Some(d) = read_num(w, &["durationSec", "durationSeconds"]) {
        start_num.saturating_add(to_ticks(d, TICKS_PER_SEC).unwrap_or(0))
    } else if let Some(d) = read_num(w, &["duration"]) {
        start_num.saturating_add(to_ticks(d, dur_scale).unwrap_or(0))
    } else {
        start_num
    };
    Some((tok, start_num, end_num.max(start_num)))
}

/// Parses Musixmatch `richsync_body` JSON string (`[{"ts": ..., "te": ..., "l": [{"c": ..., "o": ...}]}]`).
#[must_use]
pub fn parse_musixmatch_richsync_str(json_str: &str) -> Option<ParsedLyrics> {
    let arr: Vec<Value> = serde_json::from_str(json_str.trim()).ok()?;
    parse_richsync_items(&arr)
}

fn parse_richsync_items(arr: &[Value]) -> Option<ParsedLyrics> {
    let mut out = ParsedLyrics::default();
    for item in arr {
        let Some(ts) = read_num(item, &["ts"]) else {
            continue;
        };
        let te = read_num(item, &["te"]).unwrap_or(ts);
        let Some(line_start) = to_ticks(ts, TICKS_PER_SEC) else {
            continue;
        };
        let line_end = to_ticks(te, TICKS_PER_SEC).unwrap_or(line_start);
        let (label, words) = build_richsync_line(item, ts, line_start, line_end);
        push_custom_line(&mut out, line_start, &label, &words);
    }
    out.lines.sort_by_key(|l| l.start_ticks);
    backfill_zero_duration_words(&mut out, true);
    (!out.lines.is_empty()).then_some(out)
}

fn build_richsync_line(
    item: &Value,
    ts_sec: f64,
    line_start: i64,
    line_end: i64,
) -> (String, Vec<ParsedLyricWord>) {
    let Some(tokens) = item.get("l").and_then(Value::as_array) else {
        let txt = item.get("x").and_then(Value::as_str).unwrap_or("").trim();
        return (decode_entities_cow(txt).into_owned(), Vec::new());
    };
    let mut raw = String::new();
    let mut spans: Vec<(i64, Option<i64>, usize, usize)> = Vec::with_capacity(tokens.len());
    let mut prev = line_start;
    for tok in tokens {
        let Some(c_raw) = tok.get("c").and_then(Value::as_str) else {
            continue;
        };
        let c = decode_entities_cow(c_raw);
        let o_sec = read_num(tok, &["o"]).unwrap_or(0.0).max(0.0);
        let start = to_ticks(ts_sec + o_sec, TICKS_PER_SEC)
            .unwrap_or(prev)
            .max(prev);
        let off = raw.len();
        raw.push_str(&c);
        if c.trim().is_empty() {
            if let Some(last) = spans.last_mut()
                && last.1.is_none()
                && start > last.0
            {
                last.1 = Some(start);
            }
        } else {
            spans.push((start, None, off, c.len()));
            prev = start;
        }
    }
    trim_synthesized_line(raw, richsync_spans_to_words(&spans, line_end))
}

fn richsync_spans_to_words(
    spans: &[(i64, Option<i64>, usize, usize)],
    line_end: i64,
) -> Vec<ParsedLyricWord> {
    spans
        .iter()
        .enumerate()
        .map(|(i, &(s, explicit_end, off, len))| {
            let e = explicit_end
                .unwrap_or_else(|| spans.get(i + 1).map_or(line_end.max(s), |n| n.0.max(s)));
            make_word(s, e, off, len)
        })
        .collect()
}

pub(crate) fn push_custom_line(
    out: &mut ParsedLyrics,
    line_ticks: i64,
    label: &str,
    words: &[ParsedLyricWord],
) {
    let trimmed = label.trim();
    if trimmed.is_empty() {
        return;
    }
    let start = words
        .first()
        .map_or(line_ticks, |w| line_ticks.min(w.start_ticks));
    let Ok(off) = u32::try_from(out.text.len()) else {
        return;
    };
    let Ok(len) = u32::try_from(trimmed.len()) else {
        return;
    };
    let Ok(w_off) = u32::try_from(out.words.len()) else {
        return;
    };
    let w_cnt = if words_valid_for_label(start, trimmed, words) {
        u32::try_from(words.len()).unwrap_or(0)
    } else {
        0
    };
    out.lines.push(super::parser::ParsedLyricLine {
        start_ticks: start,
        utf8_offset: off,
        utf8_len: len,
        word_offset: w_off,
        word_count: w_cnt,
    });
    out.text.push_str(trimmed);
    if w_cnt > 0 {
        out.words.extend_from_slice(words);
    }
}

fn words_valid_for_label(mut prev: i64, label: &str, words: &[ParsedLyricWord]) -> bool {
    if words.is_empty() || words.len() > 256 {
        return false;
    }
    let mut min_off = 0u32;
    for w in words {
        let off = w.utf8_offset as usize;
        let end = off.saturating_add(w.utf8_len as usize);
        if w.start_ticks < prev
            || w.end_ticks < w.start_ticks
            || w.utf8_offset < min_off
            || w.utf8_len == 0
            || end > label.len()
            || !label.is_char_boundary(off)
            || !label.is_char_boundary(end)
        {
            return false;
        }
        prev = w.start_ticks;
        min_off = w.utf8_offset.saturating_add(w.utf8_len);
    }
    true
}

fn make_word(start: i64, end: i64, off: usize, len: usize) -> ParsedLyricWord {
    ParsedLyricWord {
        start_ticks: start,
        end_ticks: end.max(start),
        utf8_offset: u32::try_from(off).unwrap_or(u32::MAX),
        utf8_len: u32::try_from(len).unwrap_or(u32::MAX),
    }
}

pub(crate) fn read_num(obj: &Value, keys: &[&str]) -> Option<f64> {
    for &k in keys {
        let Some(v) = obj.get(k) else {
            continue;
        };
        if let Some(n) = v.as_f64()
            && n.is_finite()
        {
            return Some(n);
        }
        if let Some(s) = v.as_str()
            && let Ok(n) = s.trim().parse::<f64>()
            && n.is_finite()
        {
            return Some(n);
        }
    }
    None
}

fn to_ticks(val: f64, scale: f64) -> Option<i64> {
    if !val.is_finite() || val < 0.0 {
        return None;
    }
    let ticks = val * scale;
    if !ticks.is_finite() || ticks > MAX_TICKS_F64 {
        return None;
    }
    #[allow(
        clippy::cast_possible_truncation,
        reason = "ticks is finite and bounded in [0.0, MAX_TICKS_F64]"
    )]
    Some(ticks as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_qobuzify_syllables_with_integer_seconds_and_utf8_offsets() {
        let payload = serde_json::json!({
            "ok": true,
            "lyrics": {
                "available": true, "synced": true, "type": "Syllable",
                "data": {"Type": "Syllable", "Content": [
                    {"Type": "Instrumental", "StartTime": 0, "EndTime": 10},
                    {"Type": "Vocal", "Lead": {
                        "StartTime": 10, "EndTime": 13,
                        "Syllables": [
                            {"Text": "Chào", "StartTime": 10, "EndTime": 11, "IsPartOfWord": false},
                            {"Text": "sun", "StartTime": 11, "EndTime": 12, "IsPartOfWord": true},
                            {"Text": "shine", "StartTime": 12, "EndTime": 13, "IsPartOfWord": false}
                        ]
                    }, "Background": [{"Text": "echo", "StartTime": 12}]}
                ]}
            }
        });
        let result = parse_structured_lyrics_payload(payload.to_string().as_bytes());
        assert!(matches!(
            result,
            ProviderPayloadResult::Parsed(LyricsSyncTier::Syllable, _)
        ));
        let ProviderPayloadResult::Parsed(_, parsed) = result else {
            return;
        };
        assert_eq!(parsed.text, "Chào sunshine");
        assert_eq!(parsed.lines.len(), 1);
        assert_eq!(parsed.lines[0].start_ticks, 100_000_000);
        assert_eq!(parsed.lines[0].word_count, 3);
        assert_eq!(parsed.words[0].utf8_len, 5);
        assert_eq!(parsed.words[1].utf8_offset, 6);
        assert_eq!(parsed.words[2].utf8_offset, 9);
        assert_eq!(parsed.words[2].start_ticks, 120_000_000);
        assert_eq!(parsed.words[2].end_ticks, 130_000_000);
    }

    #[test]
    fn parses_qobuzify_fractional_seconds_and_rejects_invalid_responses() {
        let mut payload = serde_json::json!({
            "ok": true,
            "lyrics": {"available": true, "data": {"Type": "Syllable", "Content": [
                {"Lead": {"StartTime": 1.25, "EndTime": 3.5, "Syllables": [
                    {"Text": "Hello", "StartTime": 1.25, "EndTime": 3.5, "IsPartOfWord": false}
                ]}}
            ]}}
        });
        assert!(matches!(
            parse_structured_lyrics_payload(payload.to_string().as_bytes()),
            ProviderPayloadResult::Parsed(LyricsSyncTier::Syllable, ref parsed)
                if parsed.text == "Hello" && parsed.words[0].start_ticks == 12_500_000
                    && parsed.words[0].end_ticks == 35_000_000
        ));
        payload["lyrics"]["available"] = Value::Bool(false);
        assert_eq!(
            parse_structured_lyrics_payload(payload.to_string().as_bytes()),
            ProviderPayloadResult::Empty
        );
        payload["lyrics"]["available"] = Value::Bool(true);
        payload["ok"] = Value::Bool(false);
        assert_eq!(
            parse_structured_lyrics_payload(payload.to_string().as_bytes()),
            ProviderPayloadResult::Empty
        );
        payload["ok"] = Value::Bool(true);
        payload["lyrics"]["data"]["Content"][0]["Lead"]["StartTime"] = Value::from(-1);
        assert_eq!(
            parse_structured_lyrics_payload(payload.to_string().as_bytes()),
            ProviderPayloadResult::Empty
        );
    }

    #[test]
    fn parses_kpoe_lyricsplus_portato_paxsenix_spotify_and_bini_redirect() {
        let kpoe = br#"{"type":"WORD","lyrics":[{"time":4120,"duration":1880,"text":"Hello world","syllabus":[{"time":4120,"duration":800,"text":"Hello "},{"time":4920,"duration":1080,"text":"world"}]}]}"#;
        assert!(matches!(
            parse_structured_lyrics_payload(kpoe),
            ProviderPayloadResult::Parsed(LyricsSyncTier::Word, ref p) if p.lines.len() == 1 && p.words.len() == 2
        ));

        let portato = br#"{"syncType":"word","lyrics":[{"startTime":12.34,"endTime":15.0,"text":"One two","words":[{"startTime":12.34,"endTime":13.0,"text":"One"},{"startTime":13.1,"endTime":15.0,"text":"two"}]}]}"#;
        assert!(matches!(
            parse_structured_lyrics_payload(portato),
            ProviderPayloadResult::Parsed(LyricsSyncTier::Word, ref p) if p.lines[0].start_ticks == 123_400_000 && p.words.len() == 2
        ));

        let pax = br#"[{"timestamp":2800,"text":"Khairiyat puchho","syllables":[{"begin":2800,"end":3100,"text":"Khai","part":true},{"begin":3100,"end":3500,"text":"riyat"},{"begin":3600,"end":4200,"text":"puchho"}]}]"#;
        assert!(matches!(
            parse_structured_lyrics_payload(pax),
            ProviderPayloadResult::Parsed(LyricsSyncTier::Syllable, ref p) if p.words.len() == 3
        ));

        let spotify = br#"{"syncType":"LINE_SYNCED","lines":[{"startTimeMs":"480","words":"Glowing light"},{"startTimeMs":"6510","words":"Shine on"}]}"#;
        assert!(matches!(
            parse_structured_lyrics_payload(spotify),
            ProviderPayloadResult::Parsed(LyricsSyncTier::Line, ref p) if p.lines.len() == 2
        ));

        let bini = br#"{"success":true,"isrc":"USUM71505585","lyricsUrl":"https://lyrics-storage.binimum.org/USUM71505585.ttml"}"#;
        assert_eq!(
            parse_structured_lyrics_payload(bini),
            ProviderPayloadResult::RedirectUrl(
                "https://lyrics-storage.binimum.org/USUM71505585.ttml".to_owned()
            )
        );
    }

    #[test]
    fn parses_musixmatch_richsync_relative_word_offsets() {
        let rs = r#"[{"ts":3.2,"te":4.0,"x":"First word","l":[{"c":"First","o":0},{"c":" ","o":0.1},{"c":"word","o":0.2}]}]"#;
        let parsed = parse_musixmatch_richsync_str(rs).unwrap();
        assert_eq!(parsed.lines.len(), 1);
        assert_eq!(parsed.words.len(), 2);
        assert_eq!(parsed.text, "First word");
        assert_eq!(parsed.words[0].start_ticks, 32_000_000);
        assert_eq!(parsed.words[1].start_ticks, 34_000_000);
    }

    #[test]
    fn detects_syllable_spans_in_raw_formats_without_promoting_word_or_line_timing() {
        let split = b"[00:01.00]<00:01.00>sun<00:01.50>shine";
        let whole = b"[00:01.00]<00:01.00>sun <00:01.50>shine";
        assert!(matches!(
            parse_structured_lyrics_payload(split),
            ProviderPayloadResult::Parsed(LyricsSyncTier::Syllable, _)
        ));
        assert!(matches!(
            parse_structured_lyrics_payload(whole),
            ProviderPayloadResult::Parsed(LyricsSyncTier::Word, _)
        ));
        let line_only =
            br#"{"type":"Syllable","lyrics":[{"timestamp":1000,"text":"Hello world"}]}"#;
        assert!(matches!(
            parse_structured_lyrics_payload(line_only),
            ProviderPayloadResult::Parsed(LyricsSyncTier::Line, _)
        ));

        for unsafe_redirect in [
            br#"{"lyricsUrl":"https://127.0.0.1/secret.ttml"}"#.as_slice(),
            br#"{"lyricsUrl":"https://localhost/secret.ttml"}"#,
            br#"{"lyricsUrl":"https://user@lyrics-storage.binimum.org/x.ttml"}"#,
            br#"{"lyricsUrl":"https://lyrics-storage.binimum.org:8443/x.ttml"}"#,
            br#"{"lyricsUrl":"https://intranet.local/x.ttml"}"#,
        ] {
            assert_eq!(
                parse_structured_lyrics_payload(unsafe_redirect),
                ProviderPayloadResult::Empty
            );
        }
    }

    fn unwrap_structured_payload(bytes: &[u8]) -> ParsedLyrics {
        match parse_structured_lyrics_payload(bytes) {
            ProviderPayloadResult::Parsed(_, parsed) => Some(parsed),
            _ => None,
        }
        .unwrap()
    }

    #[test]
    fn keeps_fractional_ms_scale_consistent_and_backfills_endless_words() {
        let frac_ms = br#"{"lyrics":[
            {"time":4120.5,"text":"Hi there","words":[
                {"startTimeMs":4120.5,"duration":800,"text":"Hi"},
                {"startTimeMs":4920.5,"text":"there"}
            ]},
            {"time":7000.5,"text":"End","words":[{"startTimeMs":7000.5,"text":"End"}]}
        ]}"#;
        let parsed = unwrap_structured_payload(frac_ms);
        assert_eq!(parsed.lines[0].start_ticks, 41_205_000);
        assert_eq!(parsed.words[0].end_ticks, 49_205_000);
        assert_eq!(parsed.words[1].end_ticks, 70_005_000);
        assert_eq!(parsed.words[2].end_ticks, 75_005_000);

        let mixed = br#"{"lyrics":[{"startTime":1.5,"endTime":3.0,"words":[
            {"startTimeMs":1500,"duration":400,"text":"One"}
        ]}]}"#;
        let p2 = unwrap_structured_payload(mixed);
        assert_eq!(
            (p2.words[0].start_ticks, p2.words[0].end_ticks),
            (15_000_000, 19_000_000)
        );
    }

    #[test]
    fn synthesizes_cjk_early_starts_and_richsync_pauses() {
        let cjk = r#"{"lyrics":[{"startTime":2.0,"words":[
            {"startTime":1.95,"endTime":2.2,"text":"東"},
            {"startTime":2.2,"endTime":2.5,"text":"京"},
            {"startTime":2.5,"endTime":2.8,"text":"の"},
            {"startTime":2.8,"endTime":3.1,"text":"夜"}
        ]}]}"#
            .as_bytes();
        let p_cjk = unwrap_structured_payload(cjk);
        assert_eq!(p_cjk.text, "東京の夜");
        assert_eq!(p_cjk.lines[0].start_ticks, 19_500_000);
        assert_eq!(p_cjk.words[0].start_ticks, 19_500_000);

        let rs = r#"[{"ts":3.2,"te":6.0,"l":[{"c":"First","o":0},{"c":" ","o":0.4},{"c":"word","o":2.0}]}]"#;
        let p_rs = parse_musixmatch_richsync_str(rs).unwrap();
        assert_eq!(
            (p_rs.words[0].start_ticks, p_rs.words[0].end_ticks),
            (32_000_000, 36_000_000)
        );
        assert_eq!(
            (p_rs.words[1].start_ticks, p_rs.words[1].end_ticks),
            (52_000_000, 60_000_000)
        );
    }

    #[test]
    fn synthesizes_punctuation_brackets_entities_and_skipped_part_words() {
        let punct = br#"{"lyrics":[{"startTime":1.0,"words":[
            {"startTime":1.0,"endTime":1.1,"text":"("},
            {"startTime":1.1,"endTime":1.3,"text":"I&#39;m"},
            {"startTime":1.3,"endTime":1.4,"text":","},
            {"startTime":1.4,"endTime":1.6,"text":"sun","part":true},
            {"startTime":1.6,"endTime":1.6,"text":" "},
            {"startTime":1.6,"endTime":1.9,"text":"shine"},
            {"startTime":1.9,"endTime":2.0,"text":")"}
        ]}]}"#;
        let p_punct = unwrap_structured_payload(punct);
        assert_eq!(p_punct.text, "(I'm, sunshine)");
    }

    #[test]
    fn decodes_html_entities_on_aligned_word_synced_lines() {
        let payload =
            br#"{"lyrics":[{"time":1000,"duration":2000,"text":"I&#39;m &amp; you","words":[
            {"time":1000,"duration":600,"text":"I&#39;m"},
            {"time":1600,"duration":400,"text":"&amp;"},
            {"time":2000,"duration":800,"text":"you"}
        ]}]}"#;
        let parsed = unwrap_structured_payload(payload);
        assert_eq!(parsed.text, "I'm & you");
        assert_eq!(parsed.words.len(), 3);
        assert_eq!(
            &parsed.text[parsed.words[0].utf8_offset as usize..]
                [..parsed.words[0].utf8_len as usize],
            "I'm"
        );
        assert_eq!(
            &parsed.text[parsed.words[1].utf8_offset as usize..]
                [..parsed.words[1].utf8_len as usize],
            "&"
        );
    }
}
