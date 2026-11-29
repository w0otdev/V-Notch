//! Spotify Canvas protobuf protocol, TOTP generation, metadata extractors, and Musixmatch helpers.

use core::fmt::Write;
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;

use crate::error::VnCoreError;
use crate::foundation::catalog_match::{
    normalize_for_loose_match, spotify_extract_track_id, spotify_match_normalized_score,
};

type HmacSha1 = Hmac<Sha1>;

/// Default TOTP time step in seconds (`30`).
pub const DEFAULT_TOTP_PERIOD_SECS: u64 = 30;
/// Default TOTP code digit count (`6`).
pub const DEFAULT_TOTP_DIGITS: u32 = 6;

/// Parsed Spotify Canvas entry from `EntityCanvazResponse`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SpotifyCanvasEntry {
    /// Canvas identifier.
    pub id: String,
    /// HTTPS `.mp4` video URL.
    pub canvas_url: String,
    /// Associated Spotify track URI (`spotify:track:...`).
    pub track_uri: String,
    /// Canonical `spotify:canvas:...` URI when present.
    pub canvas_uri: String,
}

/// Decodes an obfuscated Spotify TOTP secret (`cipher[i] ^ ((i % 33) + 9)` -> decimal ASCII -> bytes).
#[must_use]
pub fn decode_totp_cipher_secret(cipher: &[u8]) -> Vec<u8> {
    let mut digits = String::with_capacity(cipher.len() * 2);
    for (idx, &byte) in cipher.iter().enumerate() {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "(idx % 33) + 9 is in [9, 41], guaranteed to fit in u8"
        )]
        let mask = ((idx % 33) + 9) as u8;
        let transformed = byte ^ mask;
        let _ = write!(&mut digits, "{transformed}");
    }
    digits.into_bytes()
}

/// Generates an RFC 6238 HMAC-SHA1 TOTP code for Spotify Web Player token exchange.
///
/// # Errors
/// Returns [`VnCoreError::InvalidInput`] if `secret` is empty, `period_secs == 0`, or `digits` is
/// outside `1..=9`.
pub fn generate_totp(
    secret: &[u8],
    server_time_ms: i64,
    period_secs: u64,
    digits: u32,
) -> Result<String, VnCoreError> {
    if secret.is_empty() {
        return Err(VnCoreError::InvalidArg("empty TOTP secret"));
    }
    if period_secs == 0 {
        return Err(VnCoreError::InvalidArg("TOTP period must be > 0"));
    }
    if !(1..=9).contains(&digits) {
        return Err(VnCoreError::InvalidArg("TOTP digits must be in 1..=9"));
    }
    let secs = u64::try_from(server_time_ms.max(0) / 1_000).unwrap_or(0);
    let counter = secs / period_secs;
    let mut mac = HmacSha1::new_from_slice(secret)
        .map_err(|_| VnCoreError::InvalidArg("invalid HMAC-SHA1 key"))?;
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = usize::from(digest[19] & 0x0f);
    let bin_code = u32::from(digest[offset] & 0x7f) << 24
        | u32::from(digest[offset + 1]) << 16
        | u32::from(digest[offset + 2]) << 8
        | u32::from(digest[offset + 3]);
    let modulo = 10u32.pow(digits);
    let code = bin_code % modulo;
    let width = usize::try_from(digits).unwrap_or(6);
    Ok(format!("{code:0width$}"))
}

/// Validates and normalizes a Spotify track ID or URI into canonical `spotify:track:<id>`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidInput`] if `track_id_or_uri` does not contain a valid 22-char ID.
pub fn normalize_track_uri(track_id_or_uri: &str) -> Result<String, VnCoreError> {
    let trimmed = track_id_or_uri.trim();
    if let Some(id) = spotify_extract_track_id(trimmed) {
        return Ok(format!("spotify:track:{id}"));
    }
    if is_valid_base62_id(trimmed) {
        return Ok(format!("spotify:track:{trimmed}"));
    }
    Err(VnCoreError::InvalidArg("invalid Spotify track URI or ID"))
}

/// Encodes an `EntityCanvazRequest` protobuf message for `track_id_or_uri`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `track_id_or_uri` is invalid.
pub fn build_canvas_request(track_id_or_uri: &str) -> Result<Vec<u8>, VnCoreError> {
    let uri = if track_id_or_uri.trim().starts_with("spotify:") {
        let candidate = track_id_or_uri.trim();
        if !is_valid_track_uri(candidate) {
            return Err(VnCoreError::InvalidArg("invalid Spotify track URI"));
        }
        candidate.to_string()
    } else {
        normalize_track_uri(track_id_or_uri)?
    };
    let uri_bytes = uri.as_bytes();
    let mut entity = Vec::with_capacity(2 + uri_bytes.len());
    entity.push(0x0a);
    encode_varint(uri_bytes.len(), &mut entity);
    entity.extend_from_slice(uri_bytes);

    let mut request = Vec::with_capacity(2 + entity.len());
    request.push(0x0a);
    encode_varint(entity.len(), &mut request);
    request.extend_from_slice(&entity);
    Ok(request)
}

/// Decodes a binary `EntityCanvazResponse` protobuf payload into [`SpotifyCanvasEntry`] items.
///
/// # Errors
/// Returns [`VnCoreError::InvalidInput`] if the wire format is truncated or malformed.
pub fn parse_canvas_response(bytes: &[u8]) -> Result<Vec<SpotifyCanvasEntry>, VnCoreError> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    let mut cursor = 0usize;
    while cursor < bytes.len() {
        let (field_num, wire_type) = read_tag(bytes, &mut cursor)?;
        match wire_type {
            0 => {
                let _ = read_varint(bytes, &mut cursor)?;
            }
            1 => advance_fixed(bytes, &mut cursor, 8)?,
            2 => {
                let slice = read_len_delimited(bytes, &mut cursor)?;
                if field_num == 1
                    && let Some(entry) = parse_canvas_message(slice)?
                {
                    entries.push(entry);
                }
            }
            5 => advance_fixed(bytes, &mut cursor, 4)?,
            _ => {
                return Err(VnCoreError::InvalidArg(
                    "unsupported protobuf wire type in CanvasResponse",
                ));
            }
        }
    }
    Ok(entries)
}

fn parse_canvas_message(bytes: &[u8]) -> Result<Option<SpotifyCanvasEntry>, VnCoreError> {
    let mut entry = SpotifyCanvasEntry::default();
    let mut cursor = 0usize;
    while cursor < bytes.len() {
        let (field_num, wire_type) = read_tag(bytes, &mut cursor)?;
        match wire_type {
            0 => {
                let _ = read_varint(bytes, &mut cursor)?;
            }
            1 => advance_fixed(bytes, &mut cursor, 8)?,
            2 => {
                let slice = read_len_delimited(bytes, &mut cursor)?;
                let text = core::str::from_utf8(slice)
                    .map_err(|_| VnCoreError::InvalidArg("non-UTF8 string in CanvasResponse"))?;
                match field_num {
                    1 => entry.id = text.to_string(),
                    2 => entry.canvas_url = text.to_string(),
                    5 => entry.track_uri = text.to_string(),
                    11 => entry.canvas_uri = text.to_string(),
                    _ => {}
                }
            }
            5 => advance_fixed(bytes, &mut cursor, 4)?,
            _ => {
                return Err(VnCoreError::InvalidArg(
                    "unsupported protobuf wire type in Canvas",
                ));
            }
        }
    }
    if entry.canvas_url.is_empty() {
        Ok(None)
    } else {
        Ok(Some(entry))
    }
}

fn encode_varint(mut val: usize, out: &mut Vec<u8>) {
    loop {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Masked with 0x7f, guaranteed to fit in 7 bits"
        )]
        let low = (val & 0x7f) as u8;
        val >>= 7;
        if val == 0 {
            out.push(low);
            break;
        }
        out.push(low | 0x80);
    }
}

fn read_varint(bytes: &[u8], cursor: &mut usize) -> Result<u64, VnCoreError> {
    let mut result = 0u64;
    let mut shift = 0u32;
    while *cursor < bytes.len() {
        let b = bytes[*cursor];
        *cursor += 1;
        result |= u64::from(b & 0x7f)
            .checked_shl(shift)
            .ok_or(VnCoreError::InvalidArg("protobuf varint overflow"))?;
        if (b & 0x80) == 0 {
            return Ok(result);
        }
        shift += 7;
        if shift >= 64 {
            return Err(VnCoreError::InvalidArg("protobuf varint too long"));
        }
    }
    Err(VnCoreError::InvalidArg("truncated protobuf varint"))
}

fn read_tag(bytes: &[u8], cursor: &mut usize) -> Result<(u32, u8), VnCoreError> {
    let tag = read_varint(bytes, cursor)?;
    let field_num = u32::try_from(tag >> 3)
        .map_err(|_| VnCoreError::InvalidArg("protobuf field tag overflow"))?;
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Masked with 0x07, guaranteed 0..=7"
    )]
    let wire_type = (tag & 0x07) as u8;
    Ok((field_num, wire_type))
}

fn read_len_delimited<'a>(bytes: &'a [u8], cursor: &mut usize) -> Result<&'a [u8], VnCoreError> {
    let len_u64 = read_varint(bytes, cursor)?;
    let len = usize::try_from(len_u64)
        .map_err(|_| VnCoreError::InvalidArg("protobuf length overflow"))?;
    let end = cursor
        .checked_add(len)
        .ok_or(VnCoreError::InvalidArg("protobuf length overflow"))?;
    bytes
        .get(*cursor..end)
        .inspect(|_| *cursor = end)
        .ok_or(VnCoreError::InvalidArg("truncated protobuf field"))
}

fn advance_fixed(bytes: &[u8], cursor: &mut usize, count: usize) -> Result<(), VnCoreError> {
    let end = cursor
        .checked_add(count)
        .ok_or(VnCoreError::InvalidArg("protobuf cursor overflow"))?;
    if end > bytes.len() {
        return Err(VnCoreError::InvalidArg("truncated protobuf fixed field"));
    }
    *cursor = end;
    Ok(())
}

/// Validates a Spotify `spotify:track:<22-char base62>` URI.
#[must_use]
pub fn is_valid_track_uri(uri: &str) -> bool {
    uri.strip_prefix("spotify:track:")
        .is_some_and(is_valid_base62_id)
}

fn is_valid_base62_id(id: &str) -> bool {
    id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Validates a Spotify Canvas media URL (HTTPS + trusted Spotify CDN + `.mp4`).
#[must_use]
pub fn is_valid_canvas_url(url: &str) -> bool {
    let trimmed = url.trim();
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return false;
    };
    let host = rest
        .split(['/', '?'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let trusted_host =
        host.ends_with(".scdn.co") || host.ends_with(".spotifycdn.com") || host == "canvaz.scdn.co";
    let path_without_query = trimmed.split('?').next().unwrap_or("");
    trusted_host && path_without_query.to_ascii_lowercase().ends_with(".mp4")
}

/// Spotify Canvas privacy consent policy gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum SpotifyCanvasConsent {
    /// Feature disabled or user declined third-party Spotify network calls.
    Denied = 0,
    /// User explicitly enabled Spotify Canvas fetches.
    Granted = 1,
}

impl SpotifyCanvasConsent {
    /// Returns `true` only when Canvas is enabled AND consent is granted.
    #[must_use]
    pub const fn can_fetch(self, feature_enabled: bool) -> bool {
        feature_enabled && matches!(self, Self::Granted)
    }
}

/// Parsed Spotify track search / metadata candidate.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SpotifyTrackCandidate {
    /// 22-char Spotify track ID.
    pub track_id: String,
    /// Track title.
    pub title: String,
    /// Formatted artist string.
    pub artist: String,
    /// Album artwork URL (`640px` preferred).
    pub artwork_url: String,
    /// Duration in milliseconds.
    pub duration_ms: i64,
}

/// Parses Spotify Web Pathfinder `searchV2` JSON into [`SpotifyTrackCandidate`] items.
#[must_use]
pub fn parse_spotify_pathfinder_search(json: &str) -> Vec<SpotifyTrackCandidate> {
    let Ok(root) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    let Some(items) = root
        .get("data")
        .and_then(|d| d.get("searchV2"))
        .and_then(|s| s.get("tracksV2"))
        .and_then(|t| t.get("items"))
        .and_then(serde_json::Value::as_array)
    else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(parse_pathfinder_track_item)
        .collect()
}

fn parse_pathfinder_track_item(wrapper: &serde_json::Value) -> Option<SpotifyTrackCandidate> {
    let data = wrapper.get("item")?.get("data")?;
    let uri = data.get("uri")?.as_str()?;
    let track_id = spotify_extract_track_id(uri)?.to_string();
    let title = data.get("name")?.as_str()?.to_string();
    let artist = data
        .get("artists")
        .and_then(|a| a.get("items"))
        .and_then(serde_json::Value::as_array)
        .map_or_else(String::new, |arr| {
            arr.iter()
                .filter_map(|it| {
                    it.get("profile")
                        .and_then(|p| p.get("name"))
                        .and_then(serde_json::Value::as_str)
                })
                .collect::<Vec<_>>()
                .join(", ")
        });
    Some(SpotifyTrackCandidate {
        track_id,
        title,
        artist,
        artwork_url: pick_pathfinder_cover_url(data),
        duration_ms: 0,
    })
}

fn pick_pathfinder_cover_url(data: &serde_json::Value) -> String {
    data.get("albumOfTrack")
        .and_then(|a| a.get("coverArt"))
        .and_then(|c| c.get("sources"))
        .and_then(serde_json::Value::as_array)
        .and_then(|sources| {
            sources.iter().max_by_key(|s| {
                s.get("width")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0)
            })
        })
        .and_then(|src| src.get("url"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Parses a Spotify Web API `/v1/search?type=track` JSON response and picks the best track.
#[must_use]
pub fn select_best_search_track(
    json: &str,
    target_title: &str,
    target_artist: &str,
    target_duration_ms: i64,
) -> Option<SpotifyTrackCandidate> {
    let root: serde_json::Value = serde_json::from_str(json).ok()?;
    let items = root.get("tracks")?.get("items")?.as_array()?;
    let mut best: Option<(i32, SpotifyTrackCandidate)> = None;
    for item in items {
        let Some(cand) = parse_spotify_track_item(item) else {
            continue;
        };
        let dur_delta = if target_duration_ms > 0 && cand.duration_ms > 0 {
            target_duration_ms.abs_diff(cand.duration_ms)
        } else {
            0
        };
        let dur_penalty = i32::try_from(dur_delta / 1_000).unwrap_or(50).min(50);
        let title_artist_score = spotify_match_normalized_score(
            &format!("{} {}", cand.title, cand.artist),
            &format!("{target_title} {target_artist}"),
            70,
            45,
        );
        let total = title_artist_score.saturating_sub(dur_penalty);
        if best.as_ref().is_none_or(|(b, _)| total > *b) {
            best = Some((total, cand));
        }
    }
    best.and_then(|(score, cand)| if score >= 40 { Some(cand) } else { None })
}

fn parse_spotify_track_item(item: &serde_json::Value) -> Option<SpotifyTrackCandidate> {
    let track_id = item.get("id")?.as_str()?.to_string();
    let title = item.get("name")?.as_str()?.to_string();
    let artist = item
        .get("artists")
        .and_then(serde_json::Value::as_array)
        .map_or_else(String::new, |arr| {
            arr.iter()
                .filter_map(|a| a.get("name").and_then(serde_json::Value::as_str))
                .collect::<Vec<_>>()
                .join(", ")
        });
    let artwork_url = item
        .get("album")
        .and_then(|a| a.get("images"))
        .and_then(serde_json::Value::as_array)
        .and_then(|imgs| imgs.first())
        .and_then(|img| img.get("url"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let duration_ms = item
        .get("duration_ms")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);
    Some(SpotifyTrackCandidate {
        track_id,
        title,
        artist,
        artwork_url,
        duration_ms,
    })
}

/// Extracts Spotify track metadata from embedded `<script id="__NEXT_DATA__">` HTML/JSON.
#[must_use]
pub fn extract_track_from_next_data(html: &str) -> Option<SpotifyTrackCandidate> {
    let marker = "__NEXT_DATA__";
    let idx = html.find(marker)?;
    let rest = &html[idx + marker.len()..];
    let json_start = rest.find('>')? + 1;
    let body = &rest[json_start..];
    let json_end = body.find("</script>")?;
    let val: serde_json::Value = serde_json::from_str(body[..json_end].trim()).ok()?;
    let entity = val.pointer("/props/pageProps/state/data/entity")?;
    let uri = entity
        .get("uri")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let track_id = spotify_extract_track_id(uri).unwrap_or_default().to_owned();
    let title = entity
        .get("name")
        .or_else(|| entity.get("title"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if title.is_empty() {
        return None;
    }
    let duration_ms = entity
        .get("duration")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);
    Some(SpotifyTrackCandidate {
        track_id,
        title,
        artist: String::new(),
        artwork_url: String::new(),
        duration_ms,
    })
}

/// Musixmatch track candidate parsed from matcher / track search responses.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MusixmatchTrackMatch {
    /// Musixmatch internal track ID.
    pub track_id: i64,
    /// Common track ID.
    pub commontrack_id: i64,
    /// Associated Spotify base62 track ID when returned by Musixmatch.
    pub track_spotify_id: String,
    /// Track title.
    pub track_name: String,
    /// Artist name.
    pub artist_name: String,
    /// Track length in seconds.
    pub track_length_secs: i64,
    /// Whether synced subtitles exist (`has_subtitles == 1`).
    pub has_subtitles: bool,
    /// Whether plain lyrics exist (`has_lyrics == 1`).
    pub has_lyrics: bool,
}

/// Parses a Musixmatch `matcher.track.get`, `macro.subtitles.get`, or `track.search` JSON payload.
#[must_use]
pub fn parse_musixmatch_track_response(json: &str) -> Vec<MusixmatchTrackMatch> {
    let Ok(root) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    let Some(body) = root.get("message").and_then(|m| m.get("body")) else {
        return Vec::new();
    };
    let mut matches = Vec::new();
    collect_mxm_tracks_from_body(body, &mut matches);
    if let Some(macro_body) = body
        .get("macro_calls")
        .and_then(|mc| mc.get("matcher.track.get"))
        .and_then(|m| m.get("message"))
        .and_then(|m| m.get("body"))
    {
        collect_mxm_tracks_from_body(macro_body, &mut matches);
    }
    matches
}

fn collect_mxm_tracks_from_body(body: &serde_json::Value, matches: &mut Vec<MusixmatchTrackMatch>) {
    if let Some(track) = body.get("track")
        && let Some(parsed) = parse_mxm_track_obj(track)
    {
        matches.push(parsed);
    }
    if let Some(list) = body.get("track_list").and_then(serde_json::Value::as_array) {
        for entry in list {
            if let Some(track) = entry.get("track").and_then(parse_mxm_track_obj) {
                matches.push(track);
            }
        }
    }
}

fn mxm_str(v: &serde_json::Value, key: &str) -> String {
    v.get(key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn mxm_i64(v: &serde_json::Value, key: &str) -> i64 {
    v.get(key).and_then(serde_json::Value::as_i64).unwrap_or(0)
}

fn parse_mxm_track_obj(track: &serde_json::Value) -> Option<MusixmatchTrackMatch> {
    let track_id = mxm_i64(track, "track_id");
    let track_spotify_id = mxm_str(track, "track_spotify_id").trim().to_string();
    let track_name = mxm_str(track, "track_name");
    if track_id == 0 && track_spotify_id.is_empty() && track_name.is_empty() {
        return None;
    }
    Some(MusixmatchTrackMatch {
        track_id,
        commontrack_id: mxm_i64(track, "commontrack_id"),
        track_spotify_id,
        track_name,
        artist_name: mxm_str(track, "artist_name"),
        track_length_secs: mxm_i64(track, "track_length"),
        has_subtitles: mxm_i64(track, "has_subtitles") != 0,
        has_lyrics: mxm_i64(track, "has_lyrics") != 0,
    })
}

/// Scores a Musixmatch track candidate against target title, artist, and duration.
#[must_use]
pub fn score_musixmatch_candidate(
    cand: &MusixmatchTrackMatch,
    target_title: &str,
    target_artist: &str,
    target_duration_secs: i64,
) -> i32 {
    let t_title = normalize_for_loose_match(target_title);
    let c_title = normalize_for_loose_match(&cand.track_name);
    let mut score = if !t_title.is_empty() && t_title == c_title {
        60
    } else if !t_title.is_empty() && (c_title.contains(&t_title) || t_title.contains(&c_title)) {
        40
    } else {
        0
    };
    let t_artist = normalize_for_loose_match(target_artist);
    let c_artist = normalize_for_loose_match(&cand.artist_name);
    if !t_artist.is_empty() && (c_artist == t_artist || c_artist.contains(&t_artist)) {
        score += 30;
    }
    if target_duration_ms_close(target_duration_secs, cand.track_length_secs) {
        score += 15;
    }
    if cand.has_subtitles {
        score += 10;
    }
    score
}

const fn target_duration_ms_close(a_secs: i64, b_secs: i64) -> bool {
    a_secs > 0 && b_secs > 0 && a_secs.abs_diff(b_secs) <= 5
}

/// Protocol defaults and endpoint configuration for media metadata & lyrics services.
#[derive(Debug, Clone, Copy)]
pub struct MediaProtocolConfiguration {
    /// HTTP timeout for metadata APIs in milliseconds.
    pub metadata_timeout_ms: u64,
    /// HTTP timeout for lyrics APIs in milliseconds.
    pub lyrics_timeout_ms: u64,
    /// HTTP timeout for Spotify Canvas fetches in milliseconds.
    pub canvas_timeout_ms: u64,
    /// Default desktop Chromium-like user agent for public embeds.
    pub user_agent: &'static str,
}

impl Default for MediaProtocolConfiguration {
    fn default() -> Self {
        Self {
            metadata_timeout_ms: 8_000,
            lyrics_timeout_ms: 6_000,
            canvas_timeout_ms: 8_000,
            user_agent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_rfc6238_totp_test_vector() {
        // RFC 6238 Appendix B SHA1 8-digit vector at T=59s (step 1) -> 94287082
        let secret = b"12345678901234567890";
        let code = generate_totp(secret, 59_000, 30, 8);
        assert_eq!(code.as_deref(), Ok("94287082"));
    }

    #[test]
    fn builds_and_parses_canvas_protobuf_and_validates_urls() {
        let req = build_canvas_request("4cOdK2wGLETKBW3PvgPWqT");
        assert!(req.is_ok());
        let bytes = req.unwrap_or_default();
        assert_eq!(&bytes[..4], &[0x0a, 38, 0x0a, 36]);

        // Synthetic EntityCanvazResponse with 1 canvas
        let url = b"https://canvaz.scdn.co/upload/artist/video.mp4";
        let mut inner = Vec::new();
        inner.extend_from_slice(&[0x0a, 3]);
        inner.extend_from_slice(b"abc");
        inner.push(0x12);
        encode_varint(url.len(), &mut inner);
        inner.extend_from_slice(url);

        let mut resp = Vec::new();
        resp.push(0x0a);
        encode_varint(inner.len(), &mut resp);
        resp.extend_from_slice(&inner);

        let parsed = parse_canvas_response(&resp);
        assert!(parsed.is_ok());
        let entries = parsed.unwrap_or_default();
        assert_eq!(entries.len(), 1);
        assert!(is_valid_canvas_url(&entries[0].canvas_url));
    }

    #[test]
    fn parses_musixmatch_macro_track_spotify_id() {
        let json = r#"{"message":{"body":{"macro_calls":{"matcher.track.get":{"message":{"body":{"track":{"track_name":"Never Gonna Give You Up","artist_name":"Rick Astley","track_length":213,"track_spotify_id":"4cOdK2wGLETKBW3PvgPWqT"}}}}}}}}"#;
        let list = parse_musixmatch_track_response(json);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].track_spotify_id, "4cOdK2wGLETKBW3PvgPWqT");
        assert!(
            score_musixmatch_candidate(&list[0], "Never Gonna Give You Up", "Rick Astley", 213)
                >= 90
        );
    }
}
