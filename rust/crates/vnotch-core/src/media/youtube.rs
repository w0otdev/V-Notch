//! `YouTube` metadata parsing, ISO-8601 durations, subtitle normalization, and quota cooldowns.

use core::fmt::Write;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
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

/// Unified parsed payload returned by [`parse_youtube_payload`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct YoutubeParsedPayload {
    /// Parsed video metadata entries.
    pub videos: Vec<YoutubeVideoItem>,
    /// Parsed caption tracks.
    pub subtitle_tracks: Vec<YoutubeSubtitleTrack>,
    /// Extracted `InnerTube` API key or continuation token when present.
    pub token_or_key: String,
    /// Extracted scalar boolean result (for error/quota/flag kinds).
    pub flag: bool,
}

/// `YouTube` API payload parse kind matching `vn_youtube_parse_utf8`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum YoutubeParseKind {
    /// `YouTube` Data API v3 `videos?part=snippet,contentDetails,liveStreamingDetails`.
    DataApiVideos = 0,
    /// `YouTube` Data API v3 `search?part=snippet`.
    DataApiSearch = 1,
    /// `YouTube` Data API v3 `oembed` JSON.
    Oembed = 2,
    /// `InnerTube` `/youtubei/v1/player` JSON.
    InnerTubePlayer = 3,
    /// Watch page HTML containing `ytInitialPlayerResponse` / `ytInitialData`.
    WatchHtml = 4,
    /// Search page HTML containing `ytInitialData`.
    SearchHtml = 5,
    /// `InnerTube` `/youtubei/v1/search` JSON.
    InnerTubeSearch = 6,
    /// `InnerTube` `/youtubei/v1/next` JSON.
    InnerTubeNext = 7,
    /// Google Suggest / `YouTube` autocomplete JSONP or JSON array.
    Autocomplete = 8,
    /// Quota exceeded / API error JSON classification.
    ApiError = 9,
    /// `YouTube` Music / browse JSON.
    BrowseJson = 10,
    /// Caption tracklist JSON fragment.
    CaptionTracks = 11,
    /// ISO-8601 duration string (`PT...`).
    IsoDuration = 12,
}

impl YoutubeParseKind {
    /// Converts a raw ABI `i32` parse kind into [`YoutubeParseKind`].
    #[must_use]
    pub const fn from_raw(raw: i32) -> Option<Self> {
        match raw {
            0 => Some(Self::DataApiVideos),
            1 => Some(Self::DataApiSearch),
            2 => Some(Self::Oembed),
            3 => Some(Self::InnerTubePlayer),
            4 => Some(Self::WatchHtml),
            5 => Some(Self::SearchHtml),
            6 => Some(Self::InnerTubeSearch),
            7 => Some(Self::InnerTubeNext),
            8 => Some(Self::Autocomplete),
            9 => Some(Self::ApiError),
            10 => Some(Self::BrowseJson),
            11 => Some(Self::CaptionTracks),
            12 => Some(Self::IsoDuration),
            _ => None,
        }
    }
}

/// Extracts a valid 11-character `YouTube` video ID using mode (`0` = watch/youtu.be, `1` = +embed, `2` = +shorts/live/v/bare).
#[must_use]
pub fn extract_youtube_video_id_with_mode(input: &str, mode: i32) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if mode >= 2 && is_valid_video_id(trimmed) {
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
    if tracks.is_empty() {
        return None;
    }
    let pref = preferred_lang.trim().to_ascii_lowercase();
    let pref_base = pref.split('-').next().unwrap_or("");
    tracks.iter().max_by_key(|track| {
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
    })
}

/// Parses a `YouTube` response payload according to [`YoutubeParseKind`].
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] on empty payloads or [`VnCoreError::Failure`] on malformed JSON.
pub fn parse_youtube_payload(
    kind: YoutubeParseKind,
    payload: &str,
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
        YoutubeParseKind::DataApiVideos => parse_data_api_videos(trimmed),
        YoutubeParseKind::DataApiSearch => parse_data_api_search(trimmed),
        YoutubeParseKind::Oembed => parse_oembed(trimmed),
        YoutubeParseKind::InnerTubePlayer => parse_innertube_player(trimmed),
        YoutubeParseKind::CaptionTracks => parse_caption_tracks_json(trimmed),
        YoutubeParseKind::ApiError => parse_api_error(trimmed),
        YoutubeParseKind::WatchHtml
        | YoutubeParseKind::SearchHtml
        | YoutubeParseKind::InnerTubeSearch
        | YoutubeParseKind::InnerTubeNext
        | YoutubeParseKind::BrowseJson
        | YoutubeParseKind::Autocomplete => parse_flexible_youtube_json_or_html(kind, trimmed),
    }
}

fn parse_data_api_videos(payload: &str) -> Result<YoutubeParsedPayload, VnCoreError> {
    let root: serde_json::Value = serde_json::from_str(payload)
        .map_err(|e| VnCoreError::Failure(format!("invalid YouTube videos JSON: {e}")))?;
    let mut out = YoutubeParsedPayload::default();
    if let Some(items) = root.get("items").and_then(serde_json::Value::as_array) {
        out.videos = items.iter().map(parse_data_api_video_item).collect();
    }
    Ok(out)
}

fn parse_data_api_video_item(item: &serde_json::Value) -> YoutubeVideoItem {
    let snippet = item.get("snippet");
    let dur_iso = item
        .get("contentDetails")
        .and_then(|c| c.get("duration"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let live_details = item.get("liveStreamingDetails");
    let active_stream = live_details
        .and_then(|l| l.get("actualStartTime"))
        .is_some()
        && live_details.and_then(|l| l.get("actualEndTime")).is_none();
    YoutubeVideoItem {
        video_id: str_field(Some(item), "id"),
        title: str_field(snippet, "title"),
        channel_title: str_field(snippet, "channelTitle"),
        thumbnail_url: pick_best_thumbnail(snippet.and_then(|s| s.get("thumbnails"))),
        duration_seconds: parse_iso8601_duration_seconds(dur_iso).unwrap_or(0),
        is_live: str_field(snippet, "liveBroadcastContent") == "live" || active_stream,
    }
}

fn parse_data_api_search(payload: &str) -> Result<YoutubeParsedPayload, VnCoreError> {
    let root: serde_json::Value = serde_json::from_str(payload)
        .map_err(|e| VnCoreError::Failure(format!("invalid YouTube search JSON: {e}")))?;
    let mut out = YoutubeParsedPayload::default();
    if let Some(items) = root.get("items").and_then(serde_json::Value::as_array) {
        for item in items {
            let id = item
                .get("id")
                .and_then(|i| i.get("videoId").or(Some(i)))
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string();
            if id.is_empty() {
                continue;
            }
            let snippet = item.get("snippet");
            let title = str_field(snippet, "title");
            let channel_title = str_field(snippet, "channelTitle");
            let thumbnail_url = pick_best_thumbnail(snippet.and_then(|s| s.get("thumbnails")));
            let is_live = str_field(snippet, "liveBroadcastContent") == "live";
            out.videos.push(YoutubeVideoItem {
                video_id: id,
                title,
                channel_title,
                thumbnail_url,
                duration_seconds: 0,
                is_live,
            });
        }
    }
    Ok(out)
}

fn parse_oembed(payload: &str) -> Result<YoutubeParsedPayload, VnCoreError> {
    let root: serde_json::Value = serde_json::from_str(payload)
        .map_err(|e| VnCoreError::Failure(format!("invalid oembed JSON: {e}")))?;
    let title = root
        .get("title")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let author = root
        .get("author_name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let thumbnail_url = root
        .get("thumbnail_url")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    Ok(YoutubeParsedPayload {
        videos: vec![YoutubeVideoItem {
            video_id: String::new(),
            title,
            channel_title: author,
            thumbnail_url,
            duration_seconds: 0,
            is_live: false,
        }],
        ..Default::default()
    })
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
    let arr = root.as_array().or_else(|| {
        root.get("captionTracks")
            .and_then(serde_json::Value::as_array)
    });
    let mut out = YoutubeParsedPayload::default();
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

/// SHA-256 hex digest helper used to key `YouTube` Data API quota cooldown entries.
#[must_use]
pub fn hash_api_key(api_key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(api_key.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Tracks per-API-key `YouTube` Data API quota cooldown timestamps in Unix seconds.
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

    /// Marks `api_key` as quota-exhausted until the next `YouTube` quota reset window (`08:00 UTC`).
    pub fn record_quota_exceeded(&mut self, api_key: &str, now_unix_sec: i64) {
        if api_key.trim().is_empty() {
            return;
        }
        let reset_at = next_quota_reset_unix_sec(now_unix_sec);
        self.cooldowns_unix_sec
            .insert(hash_api_key(api_key), reset_at);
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

/// Computes the next `08:00 UTC` (Pacific midnight standard) timestamp in Unix seconds.
#[must_use]
pub const fn next_quota_reset_unix_sec(now_unix_sec: i64) -> i64 {
    const DAY_SECS: i64 = 86_400;
    const EIGHT_HOURS: i64 = 8 * 3_600;
    let shifted = now_unix_sec.saturating_sub(EIGHT_HOURS);
    let next_day_start = shifted.div_euclid(DAY_SECS).saturating_add(1) * DAY_SECS;
    next_day_start.saturating_add(EIGHT_HOURS)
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
}
