//! `YouTube` metadata parsing, ISO-8601 durations, subtitle normalization, and quota cooldowns.

use core::fmt::{self, Write};
use serde::de::{self, DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::HashMap;

use crate::error::VnCoreError;

/// Parsed `YouTube` caption / subtitle track metadata.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct YoutubeSubtitleTrack {
    /// Caption fetch URL (`baseUrl`).
    pub base_url: String,
    /// `BCP-47` language code (`en`, `en-US`, `ja`, etc.).
    pub language_code: String,
    /// Track display name (`simpleText` or joined `runs[].text`).
    pub name: String,
    /// Track kind (`asr`, empty, etc.).
    pub kind: String,
    /// Video subtitle string id (`a.en`, `.en`, etc.).
    pub vss_id: String,
    /// Whether this track is auto-generated.
    pub is_auto_generated: bool,
    /// Whether server-side translation (`tlang=`) is supported.
    pub is_translatable: bool,
}

/// Parsed `YouTube` video metadata item.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct YoutubeVideoItem {
    /// 11-character `YouTube` video ID.
    pub video_id: String,
    /// Video title.
    pub title: String,
    /// Channel / uploader name.
    pub channel_title: String,
    /// Best available thumbnail URL.
    pub thumbnail_url: String,
    /// Duration in whole seconds (`0` when unknown/live).
    pub duration_seconds: i64,
    /// Whether the video is a live broadcast.
    pub is_live: bool,
}

/// Generic row output matching `VnYoutubeJsonRow` / `YouTubeMetadataParsing.cpp`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct YoutubeJsonRow {
    /// Five UTF-8 string fields matching `VnYoutubeJsonRow.offset/length[0..5]`.
    pub fields: [String; 5],
    /// Timestamp or duration in `.NET` ticks.
    pub ticks: i64,
    /// Row flags (`1` for auto-generated caption track, etc.).
    pub flags: i32,
}

/// Unified parsed payload returned by [`parse_youtube_payload`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct YoutubeParsedPayload {
    /// Parsed video metadata entries.
    pub videos: Vec<YoutubeVideoItem>,
    /// Parsed caption tracks.
    pub subtitle_tracks: Vec<YoutubeSubtitleTrack>,
    /// Exact row outputs matching `YouTubeMetadataParsing.cpp` for `0..=12`.
    pub rows: Vec<YoutubeJsonRow>,
    /// Whether the source collection array was present (`has_collection`).
    pub has_collection: bool,
    /// Extracted `InnerTube` API key or continuation token when present.
    pub token_or_key: String,
    /// Extracted scalar boolean result (for error/quota/flag kinds).
    pub flag: bool,
}

/// `YouTube` API payload parse kind matching `YouTubeMetadataParsing.cpp` (`0..=12`) + extended kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum YoutubeParseKind {
    /// `YouTube` Data API v3 `search` (`kind = 0`).
    DataApiSearch = 0,
    /// Piped search/streams JSON (`kind = 1`).
    Piped = 1,
    /// Invidious search JSON array (`kind = 2`).
    Invidious = 2,
    /// `YouTube` oEmbed JSON (`kind = 3`).
    Oembed = 3,
    /// `YouTube` Data API v3 `videos?part=snippet,contentDetails` (`kind = 4`).
    DataApiVideos = 4,
    /// `InnerTube` caption tracks JSON (`kind = 5`).
    CaptionTracks = 5,
    /// `TimedText` `JSON3` caption cues (`kind = 6`).
    Json3Cues = 6,
    /// `NetEase` search `data[]` selector (`kind = 7`).
    CatalogSearchData = 7,
    /// `NetEase` lyric JSON fields (`kind = 8`).
    CatalogNetEaseLyric = 8,
    /// `QQ Music` lyric JSON field (`kind = 9`).
    CatalogQqLyric = 9,
    /// Kugou download JSON field (`kind = 10`).
    CatalogKugouDownload = 10,
    /// `lrc mux` metadata envelope (`kind = 11`).
    CatalogLrcMuxMeta = 11,
    /// `InnerTube` original audio language + title (`kind = 12`).
    InnertubeAudioLangTitle = 12,
    /// `InnerTube` `/youtubei/v1/player` JSON (`kind = 100`).
    InnerTubePlayer = 100,
    /// Watch page HTML (`kind = 101`).
    WatchHtml = 101,
    /// Search page HTML (`kind = 102`).
    SearchHtml = 102,
    /// `InnerTube` `/youtubei/v1/search` JSON (`kind = 103`).
    InnerTubeSearch = 103,
    /// `InnerTube` `/youtubei/v1/next` JSON (`kind = 104`).
    InnerTubeNext = 104,
    /// Google Suggest / `YouTube` autocomplete (`kind = 105`).
    Autocomplete = 105,
    /// Quota exceeded / API error JSON (`kind = 106`).
    ApiError = 106,
    /// `YouTube` Music / browse JSON (`kind = 107`).
    BrowseJson = 107,
    /// ISO-8601 duration string (`kind = 108`).
    IsoDuration = 108,
}

impl YoutubeParseKind {
    /// Converts a raw ABI `i32` parse kind into [`YoutubeParseKind`] (`0..=12` for legacy ABI 2.1).
    #[must_use]
    pub const fn from_raw(raw: i32) -> Option<Self> {
        match raw {
            0 => Some(Self::DataApiSearch),
            1 => Some(Self::Piped),
            2 => Some(Self::Invidious),
            3 => Some(Self::Oembed),
            4 => Some(Self::DataApiVideos),
            5 => Some(Self::CaptionTracks),
            6 => Some(Self::Json3Cues),
            7 => Some(Self::CatalogSearchData),
            8 => Some(Self::CatalogNetEaseLyric),
            9 => Some(Self::CatalogQqLyric),
            10 => Some(Self::CatalogKugouDownload),
            11 => Some(Self::CatalogLrcMuxMeta),
            12 => Some(Self::InnertubeAudioLangTitle),
            100 => Some(Self::InnerTubePlayer),
            101 => Some(Self::WatchHtml),
            102 => Some(Self::SearchHtml),
            103 => Some(Self::InnerTubeSearch),
            104 => Some(Self::InnerTubeNext),
            105 => Some(Self::Autocomplete),
            106 => Some(Self::ApiError),
            107 => Some(Self::BrowseJson),
            108 => Some(Self::IsoDuration),
            _ => None,
        }
    }
}

/// Extracts a valid 11-character `YouTube` video ID using mode (`0` = watch/youtu.be, `1` = +embed, `2` = +shorts/live/v/bare).
/// Mode `3` accepts the same URLs as mode `2` in unstructured metadata, excluding bare IDs.
#[must_use]
pub fn extract_youtube_video_id_with_mode(input: &str, mode: i32) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() || (mode == 3 && !has_youtube_host(trimmed)) {
        return None;
    }
    if mode >= 2 && mode != 3 && is_valid_video_id(trimmed) {
        return Some(trimmed.to_string());
    }
    if let Some(id) = extract_query_param_v(trimmed) {
        return Some(id);
    }
    for prefix in youtube_url_prefixes(mode) {
        if let Some(idx) = trimmed.find(prefix) {
            let rest = &trimmed[idx + prefix.len()..];
            let candidate = rest.split(['?', '&', '#', '/']).next().unwrap_or("");
            if is_valid_video_id(candidate) {
                return Some(candidate.to_string());
            }
        }
    }
    None
}

fn extract_youtube_host_from_authority(authority: &str) -> Option<String> {
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let host = if let Some((h, port)) = authority.split_once(':') {
        if port.is_empty()
            || !port.bytes().all(|b| b.is_ascii_digit())
            || !matches!(port.parse::<u16>(), Ok(1..=u16::MAX))
        {
            return None;
        }
        h
    } else {
        authority
    };
    let lower = host.to_ascii_lowercase();
    if lower.is_empty() || lower.starts_with('.') || lower.ends_with('.') || lower.contains("..") {
        return None;
    }
    Some(lower)
}

fn youtube_url_host(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.contains(['\\', '\0']) || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    let address = if let Some((scheme, rest)) = trimmed.split_once("://") {
        if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")) {
            return None;
        }
        rest
    } else {
        trimmed
    };
    let authority = address.split(['/', '?', '#']).next().unwrap_or("");
    extract_youtube_host_from_authority(authority)
}

/// Matches the exact music host, including scheme-less browser addresses.
#[must_use]
pub fn is_youtube_music_url(input: &str) -> bool {
    youtube_url_host(input).as_deref() == Some("music.youtube.com")
}

fn has_youtube_host(input: &str) -> bool {
    let Some(lower) = youtube_url_host(input) else {
        return false;
    };
    ["youtube.com", "youtube-nocookie.com", "youtu.be"]
        .into_iter()
        .any(|domain| {
            lower == domain
                || lower
                    .strip_suffix(domain)
                    .is_some_and(|prefix| prefix.ends_with('.'))
        })
}

const fn youtube_url_prefixes(mode: i32) -> &'static [&'static str] {
    match mode {
        m if m <= 0 => &["youtu.be/"],
        1 => &[
            "youtu.be/",
            "youtube.com/embed/",
            "youtube-nocookie.com/embed/",
        ],
        _ => &[
            "youtu.be/",
            "youtube.com/shorts/",
            "youtube.com/embed/",
            "youtube.com/live/",
            "youtube.com/v/",
            "youtube-nocookie.com/embed/",
        ],
    }
}

/// Extracts a valid 11-character `YouTube` video ID from a URL or bare ID string.
#[must_use]
pub fn extract_youtube_video_id(input: &str) -> Option<String> {
    extract_youtube_video_id_with_mode(input, 2)
}

fn extract_query_param_v(url: &str) -> Option<String> {
    let query = url.split_once('?')?.1;
    let query = query.split('#').next().unwrap_or(query);
    for pair in query.split('&') {
        if let Some(val) = pair.strip_prefix("v=")
            && is_valid_video_id(val)
        {
            return Some(val.to_string());
        }
    }
    None
}

/// Returns `true` when `s` is exactly 11 ASCII `[A-Za-z0-9_-]` characters.
#[must_use]
pub fn is_valid_video_id(s: &str) -> bool {
    s.len() == 11
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Parses an ISO-8601 duration (`PT4M13S`, `P1DT2H3M4.5S`) into seconds.
#[must_use]
pub fn parse_iso8601_duration_seconds(input: &str) -> Option<i64> {
    let trimmed = input.trim();
    let rest = trimmed.strip_prefix('P')?;
    let (date_part, time_part) = rest.split_once('T').unwrap_or((rest, ""));
    let mut total_secs: i64 = 0;
    let mut found_any = false;
    if !date_part.is_empty() {
        for (val, unit) in scan_iso_parts(date_part) {
            if unit == 'D' {
                total_secs = total_secs.saturating_add(val.saturating_mul(86_400));
                found_any = true;
            }
        }
    }
    for (val, unit) in scan_iso_parts(time_part) {
        let mult = match unit {
            'H' => 3_600,
            'M' => 60,
            'S' => 1,
            _ => continue,
        };
        total_secs = total_secs.saturating_add(val.saturating_mul(mult));
        found_any = true;
    }
    if found_any { Some(total_secs) } else { None }
}

fn scan_iso_parts(part: &str) -> Vec<(i64, char)> {
    let mut out = Vec::new();
    let mut num_buf = String::new();
    for ch in part.chars() {
        if ch.is_ascii_digit() || ch == '.' || ch == ',' {
            num_buf.push(if ch == ',' { '.' } else { ch });
        } else if ch.is_ascii_alphabetic() {
            let int_part = num_buf.split('.').next().unwrap_or("");
            if let Ok(val) = int_part.parse::<i64>() {
                out.push((val, ch.to_ascii_uppercase()));
            }
            num_buf.clear();
        }
    }
    out
}

/// Determines whether a `YouTube` caption track is auto-generated (ASR).
#[must_use]
pub fn determine_is_auto_generated(kind: &str, name: &str, vss_id: &str) -> bool {
    if kind.eq_ignore_ascii_case("asr") {
        return true;
    }
    if vss_id.starts_with("a.") {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    lower.contains("auto-generated") || lower.contains("auto generated") || lower.contains("(auto)")
}

/// Orders available subtitle tracks by language preference, manual before auto-generated.
#[must_use]
pub fn select_best_subtitle_track<'a>(
    tracks: &'a [YoutubeSubtitleTrack],
    preferred_lang: &str,
) -> Option<&'a YoutubeSubtitleTrack> {
    let pref = preferred_lang.trim().to_ascii_lowercase();
    let pref_base = pref.split('-').next().unwrap_or("");
    tracks
        .iter()
        .max_by_key(|track| score_subtitle_track(track, &pref, pref_base))
}

/// Returns all subtitle tracks sorted descending by preference score (`select_best_subtitle_track` order).
#[must_use]
pub fn order_subtitle_tracks<'a>(
    tracks: &'a [YoutubeSubtitleTrack],
    preferred_lang: &str,
) -> Vec<&'a YoutubeSubtitleTrack> {
    let pref = preferred_lang.trim().to_ascii_lowercase();
    let pref_base = pref.split('-').next().unwrap_or("");
    let mut ranked: Vec<(i32, usize, &'a YoutubeSubtitleTrack)> = tracks
        .iter()
        .enumerate()
        .map(|(i, t)| (score_subtitle_track(t, &pref, pref_base), i, t))
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    ranked.into_iter().map(|(_, _, t)| t).collect()
}

/// Returns all subtitle tracks ordered by the user's `subtitle_priority` CSV
/// (`native`, `english`, `auto`) and UI `preferred_lang` BCP-47 code.
///
/// Falls back to [`order_subtitle_tracks`] when `subtitle_priority` contains no
/// recognized tokens.
#[must_use]
pub fn order_subtitle_tracks_with_priority<'a>(
    tracks: &'a [YoutubeSubtitleTrack],
    preferred_lang: &str,
    subtitle_priority: &str,
) -> Vec<&'a YoutubeSubtitleTrack> {
    let Some(weights) = parse_subtitle_priority_weights(subtitle_priority) else {
        return order_subtitle_tracks(tracks, preferred_lang);
    };
    let pref = preferred_lang.trim().to_ascii_lowercase();
    let pref_base = pref.split('-').next().unwrap_or("");
    let mut ranked: Vec<(i32, usize, &'a YoutubeSubtitleTrack)> = tracks
        .iter()
        .enumerate()
        .map(|(i, t)| (score_with_priority(t, &pref, pref_base, weights), i, t))
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    ranked.into_iter().map(|(_, _, t)| t).collect()
}

/// Priority weights for `(native, english, auto)` slots.
#[derive(Clone, Copy)]
struct SubtitlePriorityWeights {
    native: i32,
    english: i32,
    auto: i32,
}

fn parse_subtitle_priority_weights(raw: &str) -> Option<SubtitlePriorityWeights> {
    let mut order = [0u8; 3];
    let mut len = 0usize;
    for token in raw.split(',').map(|s| s.trim().to_ascii_lowercase()) {
        let kind = match token.as_str() {
            "native" => 1u8,
            "english" => 2u8,
            "auto" => 3u8,
            _ => continue,
        };
        if !order[..len].contains(&kind) {
            order[len] = kind;
            len += 1;
        }
    }
    if len == 0 {
        return None;
    }
    for kind in [1u8, 2u8, 3u8] {
        if !order[..len].contains(&kind) {
            order[len] = kind;
            len += 1;
        }
    }
    let weight_of = |kind: u8| {
        let pos = order.iter().position(|&k| k == kind).unwrap_or(2);
        3000 - i32::try_from(pos).unwrap_or(2) * 1000
    };
    Some(SubtitlePriorityWeights {
        native: weight_of(1),
        english: weight_of(2),
        auto: weight_of(3),
    })
}

fn language_match_bonus(code: &str, base: &str, pref: &str, pref_base: &str) -> i32 {
    if !pref.is_empty() && code == pref {
        30
    } else if !pref_base.is_empty() && base == pref_base {
        20
    } else if code == "en" {
        15
    } else if base == "en" {
        10
    } else {
        0
    }
}

fn score_with_priority(
    track: &YoutubeSubtitleTrack,
    pref: &str,
    pref_base: &str,
    weights: SubtitlePriorityWeights,
) -> i32 {
    let code = track.language_code.to_ascii_lowercase();
    let base = code.split('-').next().unwrap_or("");
    if track.is_auto_generated {
        return weights.auto + language_match_bonus(&code, base, pref, pref_base);
    }
    let native_score = if !pref.is_empty() && code == pref {
        Some(weights.native + 30)
    } else if !pref_base.is_empty() && base == pref_base {
        Some(weights.native + 20)
    } else {
        None
    };
    let english_score = if code == "en" {
        Some(weights.english + 30)
    } else if base == "en" {
        Some(weights.english + 20)
    } else {
        None
    };
    match (native_score, english_score) {
        (Some(n), Some(e)) => n.max(e),
        (Some(s), None) | (None, Some(s)) => s,
        (None, None) => 500,
    }
}

fn score_subtitle_track(track: &YoutubeSubtitleTrack, pref: &str, pref_base: &str) -> i32 {
    let code = track.language_code.to_ascii_lowercase();
    let base = code.split('-').next().unwrap_or("");
    let lang_score: i32 = if !pref.is_empty() && code == pref {
        400
    } else if !pref_base.is_empty() && base == pref_base {
        300
    } else if code == "en" || base == "en" {
        200
    } else {
        100
    };
    let manual_bonus = if track.is_auto_generated { 0 } else { 50 };
    lang_score + manual_bonus
}

/// Validates that a `YouTube` caption `baseUrl` uses HTTPS on `youtube.com` or `*.youtube.com`
/// with no userinfo and default port (`Services/YouTubeSubtitleService.cs:299-311`).
#[must_use]
pub fn is_allowed_caption_base_url(base_url: &str) -> bool {
    let trimmed = base_url.trim();
    let Some(rest) = trimmed
        .get(..8)
        .filter(|s| s.eq_ignore_ascii_case("https://"))
        .map(|_| &trimmed[8..])
    else {
        return false;
    };
    if rest.contains('\\') || rest.chars().any(char::is_control) {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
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
    let lower = host.to_ascii_lowercase();
    (lower == "youtube.com" || lower.ends_with(".youtube.com"))
        && !lower.starts_with('.')
        && !lower.contains("..")
}

/// Checks loose normalized title matching (`YouTubeLookupResult.cpp`).
#[must_use]
pub fn youtube_title_matches(title: &str, expected: &str) -> bool {
    if title.is_empty() || expected.is_empty() {
        return false;
    }
    let t1 = crate::foundation::catalog_match::normalize_for_loose_match(title);
    let t2 = crate::foundation::catalog_match::normalize_for_loose_match(expected);
    !t1.is_empty() && !t2.is_empty() && (t1.contains(&t2) || t2.contains(&t1))
}

/// Parses a `YouTube` response payload without an expected title/id filter.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] on empty payloads or [`VnCoreError::Failure`] on malformed JSON.
pub fn parse_youtube_payload(
    kind: YoutubeParseKind,
    payload: &str,
) -> Result<YoutubeParsedPayload, VnCoreError> {
    parse_youtube_payload_with_expected(kind, payload, "")
}

/// Parses a `YouTube` response payload using `expected` matching C++ `YouTubeMetadataParsing.cpp`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] on empty payloads or [`VnCoreError::Failure`] on malformed JSON.
pub fn parse_youtube_payload_with_expected(
    kind: YoutubeParseKind,
    payload: &str,
    expected: &str,
) -> Result<YoutubeParsedPayload, VnCoreError> {
    let trimmed = payload.trim();
    if trimmed.is_empty() {
        return Err(VnCoreError::InvalidArg("empty YouTube payload"));
    }
    match kind {
        YoutubeParseKind::IsoDuration => Ok(YoutubeParsedPayload {
            videos: vec![YoutubeVideoItem {
                duration_seconds: parse_iso8601_duration_seconds(trimmed).unwrap_or(0),
                ..Default::default()
            }],
            ..Default::default()
        }),
        YoutubeParseKind::DataApiSearch
        | YoutubeParseKind::Piped
        | YoutubeParseKind::Invidious
        | YoutubeParseKind::Oembed
        | YoutubeParseKind::DataApiVideos => parse_metadata_kind(kind, trimmed, expected),
        YoutubeParseKind::CaptionTracks => parse_caption_tracks_json(trimmed),
        YoutubeParseKind::Json3Cues => parse_json3_cues(trimmed),
        YoutubeParseKind::CatalogSearchData
        | YoutubeParseKind::CatalogNetEaseLyric
        | YoutubeParseKind::CatalogQqLyric
        | YoutubeParseKind::CatalogKugouDownload
        | YoutubeParseKind::CatalogLrcMuxMeta => parse_catalog_helper_kind(kind, trimmed),
        YoutubeParseKind::InnertubeAudioLangTitle => parse_innertube_audio_lang(trimmed),
        YoutubeParseKind::InnerTubePlayer => parse_innertube_player(trimmed),
        YoutubeParseKind::ApiError => parse_api_error(trimmed),
        YoutubeParseKind::WatchHtml
        | YoutubeParseKind::SearchHtml
        | YoutubeParseKind::InnerTubeSearch
        | YoutubeParseKind::InnerTubeNext
        | YoutubeParseKind::BrowseJson
        | YoutubeParseKind::Autocomplete => parse_flexible_youtube_json_or_html(kind, trimmed),
    }
}

const TICKS_PER_SECOND: i64 = 10_000_000;

fn parse_oembed_payload(root: &serde_json::Value, expected: &str) -> YoutubeParsedPayload {
    let mut out = YoutubeParsedPayload::default();
    if !root.is_object() {
        return out;
    }
    let title = str_field(Some(root), "title");
    let author = str_field(Some(root), "author_name");
    let thumb = str_field(Some(root), "thumbnail_url");
    out.rows.push(YoutubeJsonRow {
        fields: [
            expected.to_owned(),
            title.clone(),
            author.clone(),
            String::new(),
            String::new(),
        ],
        ..Default::default()
    });
    out.videos.push(YoutubeVideoItem {
        video_id: expected.to_owned(),
        title,
        channel_title: author,
        thumbnail_url: thumb,
        duration_seconds: 0,
        is_live: false,
    });
    out
}

fn parse_metadata_kind(
    kind: YoutubeParseKind,
    payload: &str,
    expected: &str,
) -> Result<YoutubeParsedPayload, VnCoreError> {
    let root: serde_json::Value = serde_json::from_str(payload)
        .map_err(|e| VnCoreError::Failure(format!("invalid YouTube metadata JSON: {e}")))?;
    if kind == YoutubeParseKind::Oembed {
        return Ok(parse_oembed_payload(&root, expected));
    }
    let mut out = YoutubeParsedPayload::default();
    let items_val = if kind == YoutubeParseKind::Invidious {
        Some(&root)
    } else {
        root.get("items")
    };
    out.has_collection = items_val.is_some_and(serde_json::Value::is_array);
    if let Some(items) = items_val.and_then(serde_json::Value::as_array) {
        for item in items {
            if let Some((row, video)) = parse_metadata_row(kind, item, expected) {
                out.rows.push(row);
                out.videos.push(video);
                if (kind as i32) >= 3 {
                    break;
                }
            }
        }
    }
    Ok(out)
}

fn fields_data_api_search(item: &serde_json::Value) -> (String, String, String, String, i64) {
    let snippet = item.get("snippet");
    let id = item
        .get("id")
        .and_then(|i| i.get("videoId").or(Some(i)))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    (
        id,
        str_field(snippet, "title"),
        str_field(snippet, "channelTitle"),
        String::new(),
        0,
    )
}

fn fields_piped(item: &serde_json::Value) -> Option<(String, String, String, String, i64)> {
    let id = extract_youtube_video_id_with_mode(&str_field(Some(item), "url"), 2)?;
    let secs = item
        .get("duration")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);
    Some((
        id,
        str_field(Some(item), "title"),
        str_field(Some(item), "uploaderName"),
        str_field(Some(item), "thumbnail"),
        secs,
    ))
}

fn fields_data_api_videos(
    item: &serde_json::Value,
    expected: &str,
) -> (String, String, String, String, i64) {
    let snippet = item.get("snippet");
    let dur_iso = item
        .get("contentDetails")
        .and_then(|c| c.get("duration"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let secs = parse_iso8601_duration_seconds(dur_iso).unwrap_or(0);
    (
        expected.to_owned(),
        str_field(snippet, "title"),
        str_field(snippet, "channelTitle"),
        pick_best_thumbnail(snippet.and_then(|s| s.get("thumbnails"))),
        secs,
    )
}

fn extract_metadata_fields(
    kind: YoutubeParseKind,
    item: &serde_json::Value,
    expected: &str,
) -> Option<(String, String, String, String, i64)> {
    match kind {
        YoutubeParseKind::DataApiSearch => Some(fields_data_api_search(item)),
        YoutubeParseKind::Piped => fields_piped(item),
        YoutubeParseKind::Invidious => Some((
            str_field(Some(item), "videoId"),
            str_field(Some(item), "title"),
            str_field(Some(item), "author"),
            String::new(),
            item.get("lengthSeconds")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0),
        )),
        YoutubeParseKind::DataApiVideos => Some(fields_data_api_videos(item, expected)),
        _ => None,
    }
}

fn parse_metadata_row(
    kind: YoutubeParseKind,
    item: &serde_json::Value,
    expected: &str,
) -> Option<(YoutubeJsonRow, YoutubeVideoItem)> {
    let (id, title, author, thumb, secs) = extract_metadata_fields(kind, item, expected)?;
    let ticks = secs.checked_mul(TICKS_PER_SECOND)?;
    if id.is_empty() || ((kind as i32) < 3 && !youtube_title_matches(&title, expected)) {
        return None;
    }
    let row = YoutubeJsonRow {
        fields: [
            id.clone(),
            title.clone(),
            author.clone(),
            thumb.clone(),
            String::new(),
        ],
        ticks,
        flags: 0,
    };
    let video = YoutubeVideoItem {
        video_id: id,
        title,
        channel_title: author,
        thumbnail_url: thumb,
        duration_seconds: secs,
        is_live: false,
    };
    Some((row, video))
}

struct LenientOptI64(Option<i64>);

impl<'de> Deserialize<'de> for LenientOptI64 {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = LenientOptI64;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any json value")
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                Ok(LenientOptI64(Some(v)))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(LenientOptI64(i64::try_from(v).ok()))
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(LenientOptI64(None))
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(LenientOptI64(None))
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(LenientOptI64(None))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(LenientOptI64(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(LenientOptI64(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(LenientOptI64(None))
            }
        }
        d.deserialize_any(V)
    }
}

struct SegTextSeed<'a>(&'a mut String);

impl<'de> DeserializeSeed<'de> for SegTextSeed<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_any(SegTextVisitor(self.0))
    }
}

struct SegTextVisitor<'a>(&'a mut String);

impl<'de> Visitor<'de> for SegTextVisitor<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("json3 seg object")
    }
    fn visit_bool<E: de::Error>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E: de::Error>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
    fn visit_unit<E: de::Error>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(())
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<Cow<'_, str>>()? {
            if key == "utf8" {
                map.next_value_seed(AppendStrSeed(self.0))?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

struct AppendStrSeed<'a>(&'a mut String);

impl<'de> DeserializeSeed<'de> for AppendStrSeed<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_any(AppendStrVisitor(self.0))
    }
}

struct AppendStrVisitor<'a>(&'a mut String);

impl<'de> Visitor<'de> for AppendStrVisitor<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("optional string")
    }
    fn visit_str<E: de::Error>(self, s: &str) -> Result<(), E> {
        self.0.push_str(s);
        Ok(())
    }
    fn visit_bool<E: de::Error>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_unit<E: de::Error>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(())
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(())
    }
}

struct SegsSeqSeed<'a>(&'a mut String);

impl<'de> DeserializeSeed<'de> for SegsSeqSeed<'_> {
    type Value = bool;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<bool, D::Error> {
        d.deserialize_any(SegsSeqVisitor(self.0))
    }
}

struct SegsSeqVisitor<'a>(&'a mut String);

impl<'de> Visitor<'de> for SegsSeqVisitor<'_> {
    type Value = bool;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("json3 segs array")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<bool, A::Error> {
        while seq.next_element_seed(SegTextSeed(self.0))?.is_some() {}
        Ok(true)
    }
    fn visit_bool<E: de::Error>(self, _: bool) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_str<E: de::Error>(self, _: &str) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_unit<E: de::Error>(self) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<bool, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(false)
    }
}

struct Json3EventSeed<'a> {
    raw: &'a mut String,
    rows: &'a mut Vec<YoutubeJsonRow>,
}

impl<'de> DeserializeSeed<'de> for Json3EventSeed<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_any(Json3EventVisitor {
            raw: self.raw,
            rows: self.rows,
        })
    }
}

struct Json3EventVisitor<'a> {
    raw: &'a mut String,
    rows: &'a mut Vec<YoutubeJsonRow>,
}

impl<'de> Visitor<'de> for Json3EventVisitor<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("json3 event object")
    }
    fn visit_bool<E: de::Error>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E: de::Error>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
    fn visit_unit<E: de::Error>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(())
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        self.raw.clear();
        let mut has_segs = false;
        let mut start_ms = None;
        while let Some(key) = map.next_key::<Cow<'_, str>>()? {
            if key == "segs" {
                has_segs = map.next_value_seed(SegsSeqSeed(self.raw))?;
            } else if key == "tStartMs" {
                start_ms = map.next_value::<LenientOptI64>()?.0;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        if has_segs && let Some(ms) = start_ms {
            push_json3_row(self.raw, ms, self.rows);
        }
        Ok(())
    }
}

fn push_json3_row(raw: &str, ms: i64, rows: &mut Vec<YoutubeJsonRow>) {
    let norm = crate::lyrics::normalize_cue_text(raw, false);
    if !norm.is_empty()
        && let Some(ticks) = crate::lyrics::clamp_youtube_xml_timestamp(ms, 0.0, false)
    {
        rows.push(YoutubeJsonRow {
            fields: [
                norm,
                String::new(),
                String::new(),
                String::new(),
                String::new(),
            ],
            ticks,
            flags: 0,
        });
    }
}

struct Json3EventsSeed<'a> {
    raw: &'a mut String,
    out: &'a mut YoutubeParsedPayload,
}

impl<'de> DeserializeSeed<'de> for Json3EventsSeed<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_any(Json3EventsVisitor {
            raw: self.raw,
            out: self.out,
        })
    }
}

struct Json3EventsVisitor<'a> {
    raw: &'a mut String,
    out: &'a mut YoutubeParsedPayload,
}

impl<'de> Visitor<'de> for Json3EventsVisitor<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("json3 events array")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        self.out.has_collection = true;
        while seq
            .next_element_seed(Json3EventSeed {
                raw: self.raw,
                rows: &mut self.out.rows,
            })?
            .is_some()
        {}
        Ok(())
    }
    fn visit_bool<E: de::Error>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E: de::Error>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
    fn visit_unit<E: de::Error>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(())
    }
}

struct Json3RootVisitor<'a> {
    raw: &'a mut String,
    out: &'a mut YoutubeParsedPayload,
}

impl<'de> Visitor<'de> for Json3RootVisitor<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("json3 root object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<Cow<'_, str>>()? {
            if key == "events" {
                map.next_value_seed(Json3EventsSeed {
                    raw: self.raw,
                    out: self.out,
                })?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
    fn visit_bool<E: de::Error>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E: de::Error>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
    fn visit_unit<E: de::Error>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(())
    }
}

fn parse_json3_cues(payload: &str) -> Result<YoutubeParsedPayload, VnCoreError> {
    let mut out = YoutubeParsedPayload::default();
    let mut raw = String::with_capacity(128);
    let mut de = serde_json::Deserializer::from_str(payload);
    (&mut de)
        .deserialize_any(Json3RootVisitor {
            raw: &mut raw,
            out: &mut out,
        })
        .map_err(|e| VnCoreError::Failure(format!("invalid JSON3 cues payload: {e}")))?;
    de.end()
        .map_err(|e| VnCoreError::Failure(format!("invalid JSON3 cues payload: {e}")))?;
    out.rows.sort_by_key(|r| r.ticks);
    Ok(out)
}

fn parse_catalog_search_rows(root: &serde_json::Value, out: &mut YoutubeParsedPayload) {
    if let Some(arr) = root.get("data").and_then(serde_json::Value::as_array) {
        for item in arr {
            let id = item
                .get("id")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0);
            if id > 0 {
                out.rows.push(YoutubeJsonRow {
                    fields: [
                        str_field(Some(item), "title"),
                        str_field(item.get("album"), "title"),
                        String::new(),
                        String::new(),
                        String::new(),
                    ],
                    ticks: id,
                    flags: 0,
                });
            }
        }
    }
}

fn catalog_pair(kind: YoutubeParseKind, root: &serde_json::Value) -> Option<(String, String)> {
    match kind {
        YoutubeParseKind::CatalogNetEaseLyric
            if !root
                .get("nolyric")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false) =>
        {
            Some((
                str_field(root.get("yrc"), "lyric"),
                str_field(root.get("lrc"), "lyric"),
            ))
        }
        YoutubeParseKind::CatalogQqLyric => Some((str_field(Some(root), "lyric"), String::new())),
        YoutubeParseKind::CatalogKugouDownload => {
            Some((str_field(Some(root), "content"), String::new()))
        }
        YoutubeParseKind::CatalogLrcMuxMeta
            if root.get("lines").is_some_and(serde_json::Value::is_array) =>
        {
            let meta = root.get("meta");
            Some((
                str_field(meta, "level"),
                str_field(meta.and_then(|m| m.get("source")), "name"),
            ))
        }
        _ => None,
    }
}

fn parse_catalog_helper_kind(
    kind: YoutubeParseKind,
    payload: &str,
) -> Result<YoutubeParsedPayload, VnCoreError> {
    let root: serde_json::Value = serde_json::from_str(payload)
        .map_err(|e| VnCoreError::Failure(format!("invalid catalog helper JSON: {e}")))?;
    let mut out = YoutubeParsedPayload::default();
    if kind == YoutubeParseKind::CatalogSearchData {
        parse_catalog_search_rows(&root, &mut out);
    } else if let Some((f0, f1)) = catalog_pair(kind, &root) {
        out.rows.push(YoutubeJsonRow {
            fields: [f0, f1, String::new(), String::new(), String::new()],
            ..Default::default()
        });
    }
    Ok(out)
}

fn parse_innertube_audio_lang(payload: &str) -> Result<YoutubeParsedPayload, VnCoreError> {
    let root: serde_json::Value = serde_json::from_str(payload)
        .map_err(|e| VnCoreError::Failure(format!("invalid InnerTube audio JSON: {e}")))?;
    let mut lang = str_field(root.get("videoDetails"), "defaultAudioLanguage");
    if lang.is_empty() {
        lang = str_field(
            root.get("microformat")
                .and_then(|m| m.get("playerMicroformatRenderer")),
            "defaultAudioLanguage",
        );
    }
    if lang.is_empty() {
        lang = find_original_audio_lang(&root).unwrap_or_default();
    }
    if lang.is_empty() {
        lang = fallback_audio_track_lang(&root);
    }
    if let Some((base, _)) = lang.split_once('.') {
        let base_len = base.len();
        lang.truncate(base_len);
    }
    let title = str_field(root.get("videoDetails"), "title");
    let mut out = YoutubeParsedPayload::default();
    out.rows.push(YoutubeJsonRow {
        fields: [lang, title, String::new(), String::new(), String::new()],
        ticks: 0,
        flags: 0,
    });
    Ok(out)
}

fn find_original_audio_lang(root: &serde_json::Value) -> Option<String> {
    for key in ["adaptiveFormats", "formats"] {
        if let Some(arr) = root
            .get("streamingData")
            .and_then(|s| s.get(key))
            .and_then(serde_json::Value::as_array)
        {
            for fmt in arr {
                let audio = fmt.get("audioTrack");
                let disp = str_field(audio, "displayName");
                if disp.to_ascii_lowercase().contains("original") {
                    let id = str_field(audio, "id");
                    if !id.is_empty() {
                        return Some(id);
                    }
                }
            }
        }
    }
    None
}

fn fallback_audio_track_lang(root: &serde_json::Value) -> String {
    let Some(renderer) = root
        .get("captions")
        .and_then(|c| c.get("playerCaptionsTracklistRenderer"))
    else {
        return String::new();
    };
    let Some(tracks) = renderer
        .get("audioTracks")
        .and_then(serde_json::Value::as_array)
    else {
        return String::new();
    };
    let idx = renderer
        .get("defaultAudioTrackIndex")
        .and_then(serde_json::Value::as_i64);
    let selected = match idx {
        Some(i) if i >= 0 => usize::try_from(i).ok().and_then(|u| tracks.get(u)),
        None if tracks.len() == 1 => tracks.first(),
        _ => None,
    };
    let code = str_field(selected, "languageCode");
    if code.is_empty() {
        str_field(selected, "audioTrackId")
    } else {
        code
    }
}

fn parse_innertube_player(payload: &str) -> Result<YoutubeParsedPayload, VnCoreError> {
    let root: serde_json::Value = serde_json::from_str(payload)
        .map_err(|e| VnCoreError::Failure(format!("invalid player JSON: {e}")))?;
    let mut out = YoutubeParsedPayload::default();
    if let Some(vd) = root.get("videoDetails") {
        out.videos.push(parse_innertube_video_details(vd));
    }
    if let Some(tracks) = root
        .get("captions")
        .and_then(|c| c.get("playerCaptionsTracklistRenderer"))
        .and_then(|r| r.get("captionTracks"))
        .and_then(serde_json::Value::as_array)
    {
        out.subtitle_tracks = tracks.iter().map(parse_caption_track_value).collect();
    }
    Ok(out)
}

fn parse_innertube_video_details(vd: &serde_json::Value) -> YoutubeVideoItem {
    let duration_seconds = vd
        .get("lengthSeconds")
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
        })
        .unwrap_or(0);
    let is_live = vd
        .get("isLive")
        .and_then(serde_json::Value::as_bool)
        .or_else(|| vd.get("isLiveContent").and_then(serde_json::Value::as_bool))
        .unwrap_or(false);
    YoutubeVideoItem {
        video_id: str_field(Some(vd), "videoId"),
        title: str_field(Some(vd), "title"),
        channel_title: str_field(Some(vd), "author"),
        thumbnail_url: pick_innertube_thumbnail(vd.get("thumbnail")),
        duration_seconds,
        is_live,
    }
}

fn parse_caption_tracks_json(payload: &str) -> Result<YoutubeParsedPayload, VnCoreError> {
    let root: serde_json::Value = serde_json::from_str(payload)
        .map_err(|e| VnCoreError::Failure(format!("invalid captionTracks JSON: {e}")))?;
    let arr = root
        .get("captions")
        .and_then(|c| c.get("playerCaptionsTracklistRenderer"))
        .and_then(|r| r.get("captionTracks"))
        .and_then(serde_json::Value::as_array)
        .or_else(|| {
            root.get("captionTracks")
                .and_then(serde_json::Value::as_array)
        })
        .or_else(|| root.as_array());
    let mut out = YoutubeParsedPayload {
        has_collection: arr.is_some(),
        ..Default::default()
    };
    if let Some(tracks) = arr {
        for track in tracks {
            out.subtitle_tracks.push(parse_caption_track_value(track));
        }
    }
    Ok(out)
}

fn parse_caption_track_value(track: &serde_json::Value) -> YoutubeSubtitleTrack {
    let base_url = str_field(Some(track), "baseUrl");
    let language_code = str_field(Some(track), "languageCode");
    let kind = str_field(Some(track), "kind");
    let vss_id = str_field(Some(track), "vssId");
    let is_translatable = track
        .get("isTranslatable")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let name = extract_yt_text(track.get("name"));
    let is_auto_generated = determine_is_auto_generated(&kind, &name, &vss_id);
    YoutubeSubtitleTrack {
        base_url,
        language_code,
        name,
        kind,
        vss_id,
        is_auto_generated,
        is_translatable,
    }
}

fn parse_api_error(payload: &str) -> Result<YoutubeParsedPayload, VnCoreError> {
    let root: serde_json::Value = serde_json::from_str(payload)
        .map_err(|e| VnCoreError::Failure(format!("invalid YouTube error JSON: {e}")))?;
    let mut is_quota = false;
    let mut reason = String::new();
    if let Some(errors) = root
        .get("error")
        .and_then(|e| e.get("errors"))
        .and_then(serde_json::Value::as_array)
    {
        for err in errors {
            let r = str_field(Some(err), "reason");
            if matches!(
                r.as_str(),
                "quotaExceeded" | "dailyLimitExceeded" | "rateLimitExceeded"
            ) {
                is_quota = true;
            }
            if reason.is_empty() {
                reason = r;
            }
        }
    }
    Ok(YoutubeParsedPayload {
        token_or_key: reason,
        flag: is_quota,
        ..Default::default()
    })
}

fn parse_flexible_youtube_json_or_html(
    kind: YoutubeParseKind,
    payload: &str,
) -> Result<YoutubeParsedPayload, VnCoreError> {
    if kind == YoutubeParseKind::Autocomplete {
        return parse_autocomplete(payload);
    }
    if matches!(
        kind,
        YoutubeParseKind::WatchHtml | YoutubeParseKind::SearchHtml
    ) {
        let mut out = YoutubeParsedPayload::default();
        if let Some(key) = extract_innertube_api_key(payload) {
            out.token_or_key = key;
        }
        if let Some(json_slice) = extract_embedded_json_object(payload, "ytInitialPlayerResponse =")
            && let Ok(player) = parse_innertube_player(json_slice)
        {
            out.videos.extend(player.videos);
            out.subtitle_tracks.extend(player.subtitle_tracks);
        }
        if let Some(json_slice) = extract_embedded_json_object(payload, "ytInitialData =") {
            collect_video_renderers_from_json(json_slice, &mut out.videos);
        }
        return Ok(out);
    }
    let mut out = YoutubeParsedPayload::default();
    collect_video_renderers_from_json(payload, &mut out.videos);
    Ok(out)
}

fn parse_autocomplete(payload: &str) -> Result<YoutubeParsedPayload, VnCoreError> {
    let trimmed = payload
        .trim()
        .trim_start_matches("window.google.ac.h(")
        .trim_end_matches(')');
    let val: serde_json::Value = serde_json::from_str(trimmed)
        .map_err(|e| VnCoreError::Failure(format!("invalid autocomplete JSON: {e}")))?;
    let mut out = YoutubeParsedPayload::default();
    if let Some(list) = val.get(1).and_then(serde_json::Value::as_array) {
        for item in list {
            if let Some(text) = item
                .as_str()
                .or_else(|| item.get(0).and_then(serde_json::Value::as_str))
            {
                out.videos.push(YoutubeVideoItem {
                    title: text.to_string(),
                    ..Default::default()
                });
            }
        }
    }
    Ok(out)
}

fn collect_video_renderers_from_json(raw: &str, out: &mut Vec<YoutubeVideoItem>) {
    let Ok(root) = serde_json::from_str::<serde_json::Value>(raw) else {
        return;
    };
    walk_video_renderers(&root, out);
}

fn walk_video_renderers(val: &serde_json::Value, out: &mut Vec<YoutubeVideoItem>) {
    match val {
        serde_json::Value::Object(map) => {
            if let Some(vr) = map.get("videoRenderer")
                && let Some(id) = vr.get("videoId").and_then(serde_json::Value::as_str)
            {
                let title = extract_yt_text(vr.get("title"));
                let channel =
                    extract_yt_text(vr.get("ownerText").or_else(|| vr.get("longBylineText")));
                let dur_text = extract_yt_text(vr.get("lengthText"));
                out.push(YoutubeVideoItem {
                    video_id: id.to_string(),
                    title,
                    channel_title: channel,
                    thumbnail_url: pick_innertube_thumbnail(vr.get("thumbnail")),
                    duration_seconds: parse_clock_duration_seconds(&dur_text).unwrap_or(0),
                    is_live: dur_text.is_empty(),
                });
            }
            for child in map.values() {
                walk_video_renderers(child, out);
            }
        }
        serde_json::Value::Array(arr) => {
            for child in arr {
                walk_video_renderers(child, out);
            }
        }
        _ => {}
    }
}

fn parse_clock_duration_seconds(text: &str) -> Option<i64> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut total = 0i64;
    let mut parts = 0usize;
    for seg in trimmed.split(':') {
        let val = seg.trim().parse::<i64>().ok()?;
        total = total.saturating_mul(60).saturating_add(val);
        parts += 1;
    }
    if parts >= 2 { Some(total) } else { None }
}

fn extract_embedded_json_object<'a>(html: &'a str, marker: &str) -> Option<&'a str> {
    let start_after = html.find(marker)? + marker.len();
    let rest = html[start_after..].trim_start();
    if !rest.starts_with('{') {
        return None;
    }
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escaped = false;
    for (idx, b) in rest.bytes().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&rest[..=idx]);
                }
            }
            _ => {}
        }
    }
    None
}

fn extract_innertube_api_key(html: &str) -> Option<String> {
    let marker = "\"INNERTUBE_API_KEY\":\"";
    let start = html.find(marker)? + marker.len();
    let end = html[start..].find('"')?;
    Some(html[start..start + end].to_string())
}

fn extract_yt_text(val: Option<&serde_json::Value>) -> String {
    let Some(val) = val else {
        return String::new();
    };
    if let Some(simple) = val.get("simpleText").and_then(serde_json::Value::as_str) {
        return simple.to_string();
    }
    if let Some(runs) = val.get("runs").and_then(serde_json::Value::as_array) {
        let mut joined = String::new();
        for run in runs {
            if let Some(t) = run.get("text").and_then(serde_json::Value::as_str) {
                joined.push_str(t);
            }
        }
        return joined;
    }
    String::new()
}

fn str_field(obj: Option<&serde_json::Value>, key: &str) -> String {
    obj.and_then(|o| o.get(key))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn pick_best_thumbnail(thumbs: Option<&serde_json::Value>) -> String {
    let Some(thumbs) = thumbs else {
        return String::new();
    };
    for key in ["maxres", "standard", "high", "medium", "default"] {
        if let Some(url) = thumbs
            .get(key)
            .and_then(|v| v.get("url"))
            .and_then(serde_json::Value::as_str)
        {
            return url.to_string();
        }
    }
    String::new()
}

fn pick_innertube_thumbnail(thumbs: Option<&serde_json::Value>) -> String {
    thumbs
        .and_then(|t| t.get("thumbnails"))
        .and_then(serde_json::Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(|last| last.get("url"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// SHA-256 hex digest helper used to key `YouTube` Data API quota cooldown entries (`YouTubeQuotaCooldown.cpp`).
#[must_use]
pub fn hash_api_key(api_key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(api_key.trim().as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(&mut hex, "{byte:02X}");
    }
    hex
}

const MAX_QUOTA_COOLDOWN_ENTRIES: usize = 32;

/// Tracks per-API-key `YouTube` Data API quota cooldown timestamps in Unix seconds (capped at `32` keys).
#[derive(Debug, Default)]
pub struct YoutubeQuotaCooldown {
    cooldowns_unix_sec: HashMap<String, i64>,
}

impl YoutubeQuotaCooldown {
    /// Creates an empty quota cooldown registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks `api_key` as quota-exhausted until `date + 1d + 8h` (`YouTubeQuotaCooldown.cpp`).
    pub fn record_quota_exceeded(&mut self, api_key: &str, now_unix_sec: i64) {
        if api_key.trim().is_empty() {
            return;
        }
        let key = hash_api_key(api_key);
        let reset_at = next_quota_reset_unix_sec(now_unix_sec);
        if !self.cooldowns_unix_sec.contains_key(&key)
            && self.cooldowns_unix_sec.len() >= MAX_QUOTA_COOLDOWN_ENTRIES
        {
            self.cooldowns_unix_sec
                .retain(|_, until| *until > now_unix_sec);
            if self.cooldowns_unix_sec.len() >= MAX_QUOTA_COOLDOWN_ENTRIES
                && let Some(oldest_k) = self
                    .cooldowns_unix_sec
                    .iter()
                    .min_by_key(|(_, until)| **until)
                    .map(|(k, _)| k.clone())
            {
                self.cooldowns_unix_sec.remove(&oldest_k);
            }
        }
        self.cooldowns_unix_sec.insert(key, reset_at);
    }

    /// Returns `true` when `api_key` is still inside its quota cooldown period at `now_unix_sec`.
    #[must_use]
    pub fn is_in_cooldown(&self, api_key: &str, now_unix_sec: i64) -> bool {
        if api_key.trim().is_empty() {
            return false;
        }
        self.cooldowns_unix_sec
            .get(&hash_api_key(api_key))
            .is_some_and(|&until| now_unix_sec < until)
    }
}

/// Computes `date + 1d + 8h` in Unix seconds matching `YouTubeQuotaCooldown.cpp:66-69`.
#[must_use]
pub const fn next_quota_reset_unix_sec(now_unix_sec: i64) -> i64 {
    const DAY_SECS: i64 = 86_400;
    const EIGHT_HOURS: i64 = 8 * 3_600;
    let date_sec = now_unix_sec - (now_unix_sec % DAY_SECS);
    date_sec
        .saturating_add(DAY_SECS)
        .saturating_add(EIGHT_HOURS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_video_id_from_all_url_shapes() {
        assert_eq!(
            extract_youtube_video_id("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=42").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(
            extract_youtube_video_id("https://youtu.be/dQw4w9WgXcQ?si=abc").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(
            extract_youtube_video_id("https://www.youtube.com/shorts/dQw4w9WgXcQ").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(extract_youtube_video_id("bad-url"), None);
    }

    #[test]
    fn metadata_requires_a_youtube_url_while_explicit_ids_are_preserved() {
        assert_eq!(extract_youtube_video_id_with_mode("Thunderbird", 3), None);
        assert_eq!(
            extract_youtube_video_id("Thunderbird").as_deref(),
            Some("Thunderbird")
        );
        assert_eq!(
            extract_youtube_video_id_with_mode("https://notyoutube.com/watch?v=dQw4w9WgXcQ", 3),
            None
        );
        assert_eq!(
            extract_youtube_video_id_with_mode("https://music.youtube.com/watch?v=dQw4w9WgXcQ", 3)
                .as_deref(),
            Some("dQw4w9WgXcQ")
        );
    }

    #[test]
    fn parses_iso8601_and_quota_reset() {
        assert_eq!(parse_iso8601_duration_seconds("PT4M13S"), Some(253));
        assert_eq!(parse_iso8601_duration_seconds("P1DT1H2M3S"), Some(90_123));

        let mut qc = YoutubeQuotaCooldown::new();
        qc.record_quota_exceeded("AIzaTestKey123", 1_700_000_000);
        assert!(qc.is_in_cooldown("AIzaTestKey123", 1_700_000_010));
        assert!(!qc.is_in_cooldown("AIzaTestKey123", 1_700_200_000));
    }

    #[test]
    fn determines_asr_and_selects_preferred_subtitle_track() {
        assert!(determine_is_auto_generated("asr", "English", ""));
        assert!(determine_is_auto_generated("", "English", "a.en"));
        assert!(!determine_is_auto_generated("", "English", ".en"));

        let tracks = vec![
            YoutubeSubtitleTrack {
                language_code: "en".into(),
                is_auto_generated: true,
                ..Default::default()
            },
            YoutubeSubtitleTrack {
                language_code: "en-US".into(),
                is_auto_generated: false,
                ..Default::default()
            },
        ];
        let best = select_best_subtitle_track(&tracks, "en-US");
        assert_eq!(best.map(|t| t.language_code.as_str()), Some("en-US"));
    }

    #[test]
    fn parses_full_innertube_caption_tracks_path_and_has_collection() {
        let player = r#"{"captions":{"playerCaptionsTracklistRenderer":{"captionTracks":[{"baseUrl":"https://www.youtube.com/api/timedtext?v=abc&lang=en&fmt=srv3","languageCode":"en","vssId":".en","name":{"runs":[{"text":"English"}]}},{"baseUrl":"https://www.youtube.com/api/timedtext?v=abc&lang=ja","languageCode":"ja","vssId":"a.ja","kind":"asr"}]}}}"#;
        let parsed = parse_youtube_payload(YoutubeParseKind::CaptionTracks, player);
        assert!(parsed.is_ok());
        let p = parsed.unwrap_or_default();
        assert!(p.has_collection);
        assert_eq!(p.subtitle_tracks.len(), 2);
        assert_eq!(p.subtitle_tracks[0].language_code, "en");
        assert_eq!(p.subtitle_tracks[0].name, "English");
        assert!(!p.subtitle_tracks[0].is_auto_generated);
        assert!(p.subtitle_tracks[1].is_auto_generated);
    }

    #[test]
    fn youtube_host_parser_handles_case_ports_queries_and_rejects_userinfo() {
        assert_eq!(
            extract_youtube_video_id_with_mode(
                "HTTPS://WWW.YOUTUBE.COM:443/watch?v=dQw4w9WgXcQ",
                3
            )
            .as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(
            extract_youtube_video_id_with_mode("https://youtube.com?v=dQw4w9WgXcQ", 3).as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(
            extract_youtube_video_id_with_mode("https://evil@youtube.com/watch?v=dQw4w9WgXcQ", 3),
            None
        );
        assert_eq!(
            extract_youtube_video_id_with_mode("javascript:youtube.com/watch?v=dQw4w9WgXcQ", 3),
            None
        );
    }

    #[test]
    fn subtitle_priority_respects_order_and_native_ui_language() {
        let mk = |code: &str, auto: bool| YoutubeSubtitleTrack {
            language_code: code.into(),
            is_auto_generated: auto,
            ..Default::default()
        };
        let tracks = vec![
            mk("en", false),
            mk("vi", false),
            mk("vi", true),
            mk("ja", false),
        ];
        let order_of = |prio: &str| {
            order_subtitle_tracks_with_priority(&tracks, "vi", prio)
                .into_iter()
                .map(|t| (t.language_code.as_str(), t.is_auto_generated))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            order_of("native,english,auto"),
            [("vi", false), ("en", false), ("vi", true), ("ja", false)]
        );
        assert_eq!(
            order_of("english,native,auto"),
            [("en", false), ("vi", false), ("vi", true), ("ja", false)]
        );
        assert_eq!(
            order_of("auto,native,english")[..3],
            [("vi", true), ("vi", false), ("en", false)]
        );
        assert_eq!(order_of("")[0], ("vi", false));
    }
}
