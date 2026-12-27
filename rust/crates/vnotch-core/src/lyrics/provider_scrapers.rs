//! Provider-specific catalog, `InnerTube`, Musixmatch macro, Megalobiz, `SimpMusic`, and Genius parsers.

use serde_json::Value;

use crate::foundation::catalog_match::{
    has_edition_mismatch, is_generic_platform_name, lyrics_normalize_for_matching,
};

use super::parser::{ParsedLyrics, decode_html_entities};
use super::provider::LyricsSyncTier;
use super::provider_formats::{
    ProviderPayloadResult, parse_lrc_filtered, parse_musixmatch_richsync_str,
    parse_structured_lyrics_payload, push_custom_line, read_num,
};

const TICKS_PER_SEC: i64 = 10_000_000;

/// Target metadata used to score provider search candidates.
#[derive(Debug, Clone, Copy)]
pub struct LyricsLookupMeta<'a> {
    /// Track title.
    pub title: &'a str,
    /// Artist name.
    pub artist: &'a str,
    /// Track duration in seconds (`0` if unknown).
    pub duration_secs: i64,
}

/// Extracted Musixmatch `macro.subtitles.get` response action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MusixmatchMacroResult {
    /// Parsed richsync (word) or subtitle (line) lyrics.
    Lyrics(LyricsSyncTier, ParsedLyrics),
    /// Track has richsync (`track_id`), requiring a secondary `track.richsync.get` call, with optional line fallback.
    NeedsRichsyncFetch {
        /// Musixmatch numeric `track_id`.
        track_id: i64,
        /// Optional line-synced subtitle fallback already present in macro payload.
        line_fallback: Option<ParsedLyrics>,
    },
    /// No usable lyrics in macro payload.
    Empty,
}

/// Selects the best matching track ID string from a JSON search response (`PaxSenix` or `iTunes`).
#[must_use]
pub fn select_catalog_track_id(bytes: &[u8], meta: LyricsLookupMeta<'_>) -> Option<String> {
    let root: Value = serde_json::from_slice(bytes).ok()?;
    let items = extract_candidate_array(&root)?;
    let norm_t = lyrics_normalize_for_matching(meta.title);
    let norm_a = normalize_target_artist(meta.artist);
    let mut best: Option<(i32, String)> = None;
    for item in items {
        let Some(id) = extract_id_str(item) else {
            continue;
        };
        let score = score_json_candidate(item, (&norm_t, &norm_a), meta);
        if score > 0 && best.as_ref().is_none_or(|(b, _)| score > *b) {
            best = Some((score, id));
        }
    }
    best.map(|(_, id)| id)
}

fn extract_candidate_array(root: &Value) -> Option<&[Value]> {
    if let Some(arr) = root.as_array() {
        return Some(arr.as_slice());
    }
    for key in ["results", "data", "tracks", "items", "songs"] {
        if let Some(v) = root.get(key) {
            if let Some(arr) = v.as_array() {
                return Some(arr.as_slice());
            }
            if let Some(inner) = v
                .get("items")
                .or_else(|| v.get("results"))
                .and_then(Value::as_array)
            {
                return Some(inner.as_slice());
            }
        }
    }
    None
}

fn extract_id_str(item: &Value) -> Option<String> {
    for key in ["id", "trackId", "track_id", "songId"] {
        if let Some(s) = item.get(key).and_then(Value::as_str).map(str::trim)
            && !s.is_empty()
        {
            return Some(s.to_owned());
        }
        if let Some(n) = item.get(key).and_then(Value::as_i64)
            && n > 0
        {
            return Some(n.to_string());
        }
    }
    item.get("attributes")
        .and_then(|a| a.get("playParams"))
        .and_then(|p| p.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Validates provider metadata against the original request, including title-only search fallbacks.
#[must_use]
pub fn lyrics_candidate_matches(item: &Value, meta: LyricsLookupMeta<'_>) -> bool {
    let norm_t = lyrics_normalize_for_matching(meta.title);
    let norm_a = normalize_target_artist(meta.artist);
    score_json_candidate(item, (&norm_t, &norm_a), meta) > 0
}

/// Rejects a direct response if embedded track metadata contradicts `meta`; allows metadata-less lyrics payloads.
#[must_use]
pub fn lyrics_payload_matches(bytes: &[u8], meta: LyricsLookupMeta<'_>) -> bool {
    let Ok(root) = serde_json::from_slice::<Value>(bytes) else {
        return true;
    };
    payload_metadata_matches(&root, meta, 0) != Some(false)
}

fn payload_metadata_matches(item: &Value, meta: LyricsLookupMeta<'_>, depth: u8) -> Option<bool> {
    if depth > 4 {
        return None;
    }
    if let Some(items) = item.as_array() {
        return array_metadata_matches(items, meta, depth);
    }
    if !item.is_object() {
        return None;
    }
    let attrs = item.get("attributes").unwrap_or(item);
    let mut matched = None;
    if !candidate_title(attrs).is_empty() || !extract_candidate_artist(attrs).is_empty() {
        if !lyrics_candidate_matches(item, meta) {
            return Some(false);
        }
        matched = Some(true);
    }
    for key in [
        "data", "track", "song", "meta", "metadata", "info", "result",
    ] {
        if let Some(child) = item.get(key)
            && let Some(identity_matches) = payload_metadata_matches(child, meta, depth + 1)
        {
            if !identity_matches {
                return Some(false);
            }
            matched = Some(true);
        }
    }
    matched
}

fn array_metadata_matches(items: &[Value], meta: LyricsLookupMeta<'_>, depth: u8) -> Option<bool> {
    let mut matched = None;
    for child in items {
        match payload_metadata_matches(child, meta, depth + 1) {
            Some(false) => return Some(false),
            Some(true) => matched = Some(true),
            None => {}
        }
    }
    matched
}

fn normalize_target_artist(artist: &str) -> String {
    let artist = artist.trim();
    if is_generic_platform_name(artist) {
        String::new()
    } else {
        lyrics_normalize_for_matching(artist)
    }
}

fn score_json_candidate(
    item: &Value,
    (norm_t, norm_a): (&str, &str),
    meta: LyricsLookupMeta<'_>,
) -> i32 {
    let attrs = item.get("attributes").unwrap_or(item);
    let title = candidate_title(attrs);
    if has_edition_mismatch(meta.title, &title) || has_edition_mismatch(&title, meta.title) {
        return 0;
    }
    let artist = extract_candidate_artist(attrs);
    let cand_t = lyrics_normalize_for_matching(&title);
    let mut cand_a = normalize_target_artist(&artist);
    if !norm_a.is_empty() && multi_artist_matches(attrs, &artist, meta.artist, norm_a) {
        norm_a.clone_into(&mut cand_a);
    }
    let mut score = score_title_artist(&cand_t, &cand_a, norm_t, norm_a);
    if score <= 0 {
        return 0;
    }
    if let Some(cand_secs) = extract_duration_secs(attrs)
        && meta.duration_secs > 0
        && cand_secs > 0
    {
        let diff = (cand_secs - meta.duration_secs).abs();
        if diff > 20 {
            return 0;
        }
        score += i32::try_from((20 - diff) * 2).unwrap_or(0);
    }
    score
}

fn score_title_artist(cand_t: &str, cand_a: &str, norm_t: &str, norm_a: &str) -> i32 {
    if norm_t.is_empty() || norm_a.is_empty() || cand_t != norm_t || cand_a != norm_a {
        return 0;
    }
    160
}

fn multi_artist_matches(
    attrs: &Value,
    cand_artist: &str,
    target_artist: &str,
    norm_a: &str,
) -> bool {
    let target_parts: Vec<String> = if target_artist.contains([',', ';']) {
        split_artist_parts(target_artist)
    } else {
        vec![norm_a.to_owned()]
    };
    if let Some(artists) = attrs.get("artists").and_then(Value::as_array)
        && artists.iter().any(|a| {
            let name = a
                .as_str()
                .map_or_else(|| str_any(a, &["name"]), str::to_owned);
            let norm = normalize_target_artist(&name);
            !norm.is_empty() && target_parts.iter().any(|tp| tp == &norm)
        })
    {
        return true;
    }
    if !cand_artist.contains([',', ';']) && !target_artist.contains([',', ';']) {
        return false;
    }
    split_artist_parts(cand_artist)
        .iter()
        .any(|cp| target_parts.iter().any(|tp| tp == cp))
}

fn split_artist_parts(raw: &str) -> Vec<String> {
    raw.split([',', ';'])
        .map(normalize_target_artist)
        .filter(|part| !part.is_empty())
        .collect()
}

fn candidate_title(item: &Value) -> String {
    str_any(
        item,
        &[
            "title",
            "trackName",
            "track_name",
            "songName",
            "songTitle",
            "song",
            "name",
        ],
    )
}

fn str_any(v: &Value, keys: &[&str]) -> String {
    for &k in keys {
        if let Some(s) = v.get(k).and_then(Value::as_str)
            && !s.trim().is_empty()
        {
            return s.trim().to_owned();
        }
    }
    String::new()
}

fn extract_candidate_artist(v: &Value) -> String {
    let direct = str_any(
        v,
        &["artistName", "artist", "artist_name", "author", "singer"],
    );
    if !direct.is_empty() {
        return direct;
    }
    if let Some(arr) = v.get("artists").and_then(Value::as_array) {
        return arr
            .iter()
            .map(|a| {
                a.as_str()
                    .map_or_else(|| str_any(a, &["name"]), str::to_owned)
            })
            .collect::<Vec<_>>()
            .join(" ");
    }
    String::new()
}

fn extract_duration_secs(v: &Value) -> Option<i64> {
    if let Some(ms) = read_num(
        v,
        &[
            "durationInMillis",
            "trackTimeMillis",
            "duration_ms",
            "durationMs",
        ],
    ) {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "duration seconds fits in i64"
        )]
        return Some((ms / 1000.0).round() as i64);
    }
    let d = read_num(v, &["duration", "durationSeconds", "length"])?;
    #[allow(clippy::cast_possible_truncation, reason = "duration fits in i64")]
    Some(if d > 3600.0 {
        (d / 1000.0).round() as i64
    } else {
        d.round() as i64
    })
}

/// Parses a `SimpMusic` `/v1/{videoId}` or `/v1/search` JSON response.
#[must_use]
pub fn parse_simpmusic_payload(bytes: &[u8], meta: LyricsLookupMeta<'_>) -> ProviderPayloadResult {
    let Ok(root) = serde_json::from_slice::<Value>(bytes) else {
        return ProviderPayloadResult::Empty;
    };
    let Some(arr) = root
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| root.as_array())
    else {
        return if payload_metadata_matches(&root, meta, 0) == Some(true) {
            parse_structured_lyrics_payload(bytes)
        } else {
            ProviderPayloadResult::Empty
        };
    };
    let norm_t = lyrics_normalize_for_matching(meta.title);
    let norm_a = normalize_target_artist(meta.artist);
    let mut best_line: Option<(i32, ParsedLyrics)> = None;
    let mut best_word: Option<(LyricsSyncTier, i32, ParsedLyrics)> = None;
    for item in arr {
        let sc = score_json_candidate(item, (&norm_t, &norm_a), meta);
        if sc <= 0 {
            continue;
        }
        consider_simpmusic_item(item, sc, &mut best_word, &mut best_line);
    }
    if let Some((tier, _, w)) = best_word {
        return ProviderPayloadResult::Parsed(tier, w);
    }
    best_line.map_or(ProviderPayloadResult::Empty, |(_, l)| {
        ProviderPayloadResult::Parsed(LyricsSyncTier::Line, l)
    })
}

fn consider_simpmusic_item(
    item: &Value,
    score: i32,
    best_word: &mut Option<(LyricsSyncTier, i32, ParsedLyrics)>,
    best_line: &mut Option<(i32, ParsedLyrics)>,
) {
    if let ProviderPayloadResult::Parsed(tier, parsed) =
        parse_structured_lyrics_payload(serde_json::to_vec(item).unwrap_or_default().as_slice())
    {
        match tier {
            LyricsSyncTier::Word | LyricsSyncTier::Syllable
                if best_word.as_ref().is_none_or(|(best_tier, best_score, _)| {
                    (tier, score) > (*best_tier, *best_score)
                }) =>
            {
                *best_word = Some((tier, score, parsed));
            }
            LyricsSyncTier::Line if best_line.as_ref().is_none_or(|(b, _)| score > *b) => {
                *best_line = Some((score, parsed));
            }
            _ => {}
        }
    }
}

/// Parses a Musixmatch `macro.subtitles.get` JSON payload into word richsync, pending `track_id`, or line LRC.
#[must_use]
pub fn parse_musixmatch_macro_payload(
    bytes: &[u8],
    meta: LyricsLookupMeta<'_>,
) -> MusixmatchMacroResult {
    let Ok(root) = serde_json::from_slice::<Value>(bytes) else {
        return MusixmatchMacroResult::Empty;
    };
    let Some(calls) = root
        .get("message")
        .and_then(|m| m.get("body"))
        .and_then(|b| b.get("macro_calls"))
    else {
        return MusixmatchMacroResult::Empty;
    };
    if !calls
        .pointer("/matcher.track.get/message/body/track")
        .is_some_and(|track| lyrics_candidate_matches(track, meta))
    {
        return MusixmatchMacroResult::Empty;
    }
    if let Some(rich_str) = find_nested_str(calls.get("track.richsync.get"), "richsync_body")
        && let Some(parsed) = parse_musixmatch_richsync_str(rich_str)
    {
        return MusixmatchMacroResult::Lyrics(LyricsSyncTier::Word, parsed);
    }
    let line_fb = parse_musixmatch_line(calls);
    if let Some(tid) = extract_richsync_track_id(calls.get("matcher.track.get")) {
        return MusixmatchMacroResult::NeedsRichsyncFetch {
            track_id: tid,
            line_fallback: line_fb,
        };
    }
    line_fb.map_or(MusixmatchMacroResult::Empty, |p| {
        MusixmatchMacroResult::Lyrics(LyricsSyncTier::Line, p)
    })
}

fn parse_musixmatch_line(calls: &Value) -> Option<ParsedLyrics> {
    find_nested_str(calls.get("track.subtitles.get"), "subtitle_body").and_then(|s| {
        match parse_lrc_filtered(s.as_bytes()) {
            ProviderPayloadResult::Parsed(_, p) => Some(p),
            _ => None,
        }
    })
}

fn extract_richsync_track_id(matcher: Option<&Value>) -> Option<i64> {
    let track = matcher?.get("message")?.get("body")?.get("track")?;
    let has_rich = track
        .get("has_richsync")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let tid = track.get("track_id").and_then(Value::as_i64).unwrap_or(0);
    (has_rich == 1 && tid > 0).then_some(tid)
}

/// Parses a direct `track.richsync.get` JSON response.
#[must_use]
pub fn parse_musixmatch_richsync_envelope(bytes: &[u8]) -> Option<ParsedLyrics> {
    let root: Value = serde_json::from_slice(bytes).ok()?;
    let body = find_nested_str(Some(&root), "richsync_body")?;
    parse_musixmatch_richsync_str(body)
}

fn find_nested_str<'a>(val: Option<&'a Value>, target_key: &str) -> Option<&'a str> {
    match val? {
        Value::Object(map) => {
            if let Some(s) = map.get(target_key).and_then(Value::as_str)
                && !s.trim().is_empty()
            {
                return Some(s);
            }
            map.values()
                .find_map(|v| find_nested_str(Some(v), target_key))
        }
        Value::Array(arr) => arr
            .iter()
            .find_map(|v| find_nested_str(Some(v), target_key)),
        _ => None,
    }
}

/// Extracts the best matching `videoId` from a `YouTube Music` `InnerTube` `/youtubei/v1/search` response.
#[must_use]
pub fn extract_ytm_search_video_id(bytes: &[u8], meta: LyricsLookupMeta<'_>) -> Option<String> {
    let root: Value = serde_json::from_slice(bytes).ok()?;
    let norm_t = lyrics_normalize_for_matching(meta.title);
    let norm_a = normalize_target_artist(meta.artist);
    let mut best = None;
    select_ytm_search_candidate(&root, &norm_t, &norm_a, &mut best);
    best.map(|(_, id)| id)
}

fn select_ytm_search_candidate(
    value: &Value,
    norm_t: &str,
    norm_a: &str,
    best: &mut Option<(i32, String)>,
) {
    if let Some(renderer) = value.get("musicResponsiveListItemRenderer")
        && let Some(candidate) = score_ytm_search_candidate(renderer, norm_t, norm_a)
        && best
            .as_ref()
            .is_none_or(|(current, _)| candidate.0 > *current)
    {
        *best = Some(candidate);
    }
    match value {
        Value::Object(map) => {
            for child in map.values() {
                select_ytm_search_candidate(child, norm_t, norm_a, best);
            }
        }
        Value::Array(items) => {
            for child in items {
                select_ytm_search_candidate(child, norm_t, norm_a, best);
            }
        }
        _ => {}
    }
}

fn score_ytm_search_candidate(
    renderer: &Value,
    norm_t: &str,
    norm_a: &str,
) -> Option<(i32, String)> {
    let id = renderer
        .pointer("/playlistItemData/videoId")
        .and_then(Value::as_str)?;
    if id.len() != 11 {
        return None;
    }
    let columns = renderer.get("flexColumns")?.as_array()?;
    let title = ytm_column_runs(columns.first()?)
        .iter()
        .filter_map(|run| run.get("text").and_then(Value::as_str))
        .collect::<String>();
    let artist = columns
        .iter()
        .skip(1)
        .flat_map(ytm_column_runs)
        .filter(|run| {
            run.pointer("/navigationEndpoint/browseEndpoint/browseId")
                .and_then(Value::as_str)
                .is_some_and(|id| id.starts_with("UC"))
        })
        .filter_map(|run| run.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join(" ");
    let score = score_title_artist(
        &lyrics_normalize_for_matching(&title),
        &lyrics_normalize_for_matching(&artist),
        norm_t,
        norm_a,
    );
    (score > 0).then(|| (score, id.to_owned()))
}

fn ytm_column_runs(column: &Value) -> &[Value] {
    column
        .pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// Extracts the `MPLYt...` lyrics `browseId` from a `YouTube Music` `InnerTube` `/youtubei/v1/next` response.
#[must_use]
pub fn extract_ytm_lyrics_browse_id(bytes: &[u8]) -> Option<String> {
    let root: Value = serde_json::from_slice(bytes).ok()?;
    find_first_prefixed_str(&root, "browseId", "MPLYt", 6)
}

fn find_first_prefixed_str(val: &Value, key: &str, prefix: &str, min_len: usize) -> Option<String> {
    match val {
        Value::Object(map) => {
            if let Some(s) = map.get(key).and_then(Value::as_str)
                && s.len() >= min_len
                && s.starts_with(prefix)
            {
                return Some(s.to_owned());
            }
            map.values()
                .find_map(|v| find_first_prefixed_str(v, key, prefix, min_len))
        }
        Value::Array(arr) => arr
            .iter()
            .find_map(|v| find_first_prefixed_str(v, key, prefix, min_len)),
        _ => None,
    }
}

/// Parses a `YouTube Music` `InnerTube` `/youtubei/v1/browse` lyrics response (`timedLyricsData` or plain shelf).
#[must_use]
pub fn parse_ytm_browse_lyrics(bytes: &[u8], duration_secs: i64) -> ProviderPayloadResult {
    let Ok(root) = serde_json::from_slice::<Value>(bytes) else {
        return ProviderPayloadResult::Empty;
    };
    if let Some(timed) = find_nested_value(&root, "timedLyricsData") {
        let hit = parse_structured_lyrics_payload(
            serde_json::to_vec(timed).unwrap_or_default().as_slice(),
        );
        if hit != ProviderPayloadResult::Empty {
            return hit;
        }
    }
    find_ytm_plain_description(&root)
        .and_then(|plain| parse_plain_lyrics_lines(&plain, duration_secs))
        .map_or(ProviderPayloadResult::Empty, |p| {
            ProviderPayloadResult::Parsed(LyricsSyncTier::Plain, p)
        })
}

fn find_nested_value<'a>(val: &'a Value, key: &str) -> Option<&'a Value> {
    match val {
        Value::Object(map) => map
            .get(key)
            .or_else(|| map.values().find_map(|v| find_nested_value(v, key))),
        Value::Array(arr) => arr.iter().find_map(|v| find_nested_value(v, key)),
        _ => None,
    }
}

fn find_ytm_plain_description(root: &Value) -> Option<String> {
    let shelf = find_nested_value(root, "musicDescriptionShelfRenderer")?;
    let runs = shelf.get("description")?.get("runs")?.as_array()?;
    let mut out = String::new();
    for r in runs {
        if let Some(t) = r.get("text").and_then(Value::as_str) {
            out.push_str(t);
        }
    }
    (!out.trim().is_empty()).then_some(out)
}

/// Extracts the best matching `/lrc/maker/...` path from a Megalobiz HTML search page.
#[must_use]
pub fn extract_megalobiz_href(html: &str, meta: LyricsLookupMeta<'_>) -> Option<String> {
    let norm_t = lyrics_normalize_for_matching(meta.title);
    let norm_a = normalize_target_artist(meta.artist);
    let mut best: Option<(i32, String)> = None;
    let needle = "href=\"/lrc/maker/";
    let mut from = 0usize;
    while let Some(rel) = html[from..].find(needle) {
        let href_start = from + rel + 6;
        let Some(end_q) = html[href_start..].find('"') else {
            break;
        };
        let href = &html[href_start..href_start + end_q];
        let label = extract_anchor_text(&html[href_start + end_q..]);
        let sc = score_megalobiz_anchor(&label, &norm_t, &norm_a);
        if sc > 0 && best.as_ref().is_none_or(|(b, _)| sc > *b) {
            best = Some((sc, href.to_owned()));
        }
        from = href_start + end_q;
    }
    best.map(|(_, h)| h)
}

fn extract_anchor_text(after_quote: &str) -> String {
    let Some(gt) = after_quote.find('>') else {
        return String::new();
    };
    let rest = &after_quote[gt + 1..];
    let end = rest.find("</a>").unwrap_or_else(|| rest.len().min(256));
    strip_html_to_lines(&rest[..end])
}

fn score_megalobiz_anchor(label: &str, norm_t: &str, norm_a: &str) -> i32 {
    [" - ", " – ", " — "]
        .iter()
        .filter_map(|separator| label.split_once(*separator))
        .map(|(left, right)| {
            let score = |title: &str, artist: &str| {
                score_title_artist(
                    &lyrics_normalize_for_matching(title),
                    &normalize_target_artist(artist),
                    norm_t,
                    norm_a,
                )
            };
            score(right, left).max(score(left, right))
        })
        .max()
        .unwrap_or(0)
}

/// Extracts and parses LRC text from a Megalobiz track HTML page.
#[must_use]
pub fn extract_megalobiz_lrc(html: &str) -> ProviderPayloadResult {
    let marker = "_lyrics\"";
    let Some(pos) = html.find(marker) else {
        return ProviderPayloadResult::Empty;
    };
    let Some(gt_rel) = html[pos..].find('>') else {
        return ProviderPayloadResult::Empty;
    };
    let body_start = pos + gt_rel + 1;
    let Some(span_end) = html[body_start..].find("</span>") else {
        return ProviderPayloadResult::Empty;
    };
    let clean = strip_html_to_lines(&html[body_start..body_start + span_end]);
    parse_lrc_filtered(clean.as_bytes())
}

/// Extracts the best matching `https://genius.com/...` song URL from a Genius search JSON response.
#[must_use]
pub fn extract_genius_song_url(bytes: &[u8], meta: LyricsLookupMeta<'_>) -> Option<String> {
    let root: Value = serde_json::from_slice(bytes).ok()?;
    let norm_t = lyrics_normalize_for_matching(meta.title);
    let norm_a = normalize_target_artist(meta.artist);
    let mut hits = Vec::new();
    collect_genius_results(&root, &mut hits);
    let mut best: Option<(i32, String)> = None;
    for res in hits {
        let Some(url) = res.get("url").and_then(Value::as_str) else {
            continue;
        };
        if !url.starts_with("https://genius.com/") {
            continue;
        }
        let title = str_any(res, &["title", "full_title"]);
        let artist = res.get("primary_artist").map_or_else(
            || str_any(res, &["artist_names"]),
            |a| str_any(a, &["name"]),
        );
        let sc = score_title_artist(
            &lyrics_normalize_for_matching(&title),
            &lyrics_normalize_for_matching(&artist),
            &norm_t,
            &norm_a,
        );
        if sc > 0 && best.as_ref().is_none_or(|(b, _)| sc > *b) {
            best = Some((sc, url.to_owned()));
        }
    }
    best.map(|(_, u)| u)
}

fn collect_genius_results<'a>(val: &'a Value, out: &mut Vec<&'a Value>) {
    match val {
        Value::Object(map) => {
            if map.get("url").is_some()
                && (map.get("title").is_some() || map.get("artist_names").is_some())
            {
                out.push(val);
            }
            for v in map.values() {
                collect_genius_results(v, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_genius_results(v, out);
            }
        }
        _ => {}
    }
}

/// Extracts plain lyrics from a Genius song HTML page (`data-lyrics-container="true"`).
#[must_use]
pub fn extract_genius_lyrics_html(html: &str, duration_secs: i64) -> ProviderPayloadResult {
    let marker = "data-lyrics-container=\"true\"";
    let mut raw = String::new();
    let mut from = 0usize;
    while let Some(rel) = html[from..].find(marker) {
        let tag_pos = from + rel;
        let Some(gt_rel) = html[tag_pos..].find('>') else {
            break;
        };
        let content_start = tag_pos + gt_rel + 1;
        let (block, next_pos) = read_balanced_div(&html[content_start..]);
        if !raw.is_empty() {
            raw.push('\n');
        }
        raw.push_str(&strip_html_to_lines(block));
        from = content_start + next_pos;
    }
    parse_plain_lyrics_lines(&raw, duration_secs).map_or(ProviderPayloadResult::Empty, |p| {
        ProviderPayloadResult::Parsed(LyricsSyncTier::Plain, p)
    })
}

fn read_balanced_div(slice: &str) -> (&str, usize) {
    let mut depth = 1usize;
    let mut idx = 0usize;
    let bytes = slice.as_bytes();
    while idx < bytes.len() {
        if bytes[idx] == b'<' {
            if slice[idx..].starts_with("</div") {
                depth -= 1;
                if depth == 0 {
                    return (&slice[..idx], (idx + 6).min(slice.len()));
                }
            } else if slice[idx..].starts_with("<div") {
                depth += 1;
            }
        }
        idx += 1;
    }
    (slice, slice.len())
}

fn strip_html_to_lines(fragment: &str) -> String {
    let mut buf = String::with_capacity(fragment.len());
    let mut i = 0usize;
    let bytes = fragment.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'<'
            && let Some(close) = fragment[i..].find('>')
        {
            let tag = fragment[i + 1..i + close].trim().to_ascii_lowercase();
            if tag.starts_with("br") || tag.starts_with("/p") || tag.starts_with("/div") {
                buf.push('\n');
            }
            i += close + 1;
            continue;
        }
        let ch = fragment[i..].chars().next().unwrap_or(' ');
        buf.push(ch);
        i += ch.len_utf8();
    }
    decode_html_entities(&buf)
}

/// Converts untimed plain lyrics text into evenly paced [`ParsedLyrics`] lines across `duration_secs`.
#[must_use]
pub fn parse_plain_lyrics_lines(raw_text: &str, duration_secs: i64) -> Option<ParsedLyrics> {
    let lines: Vec<&str> = raw_text
        .lines()
        .map(str::trim)
        .filter(|l| is_usable_plain_line(l))
        .collect();
    if lines.is_empty() {
        return None;
    }
    let span_ticks = duration_secs.clamp(60, 3600) * TICKS_PER_SEC * 9 / 10;
    let denom = i64::try_from(lines.len().max(1)).unwrap_or(1);
    let mut out = ParsedLyrics::default();
    for (idx, line) in lines.into_iter().enumerate() {
        let i = i64::try_from(idx).unwrap_or(0);
        let ticks = (i * span_ticks) / denom;
        push_custom_line(&mut out, ticks, line, &[]);
    }
    (!out.lines.is_empty()).then_some(out)
}

fn is_usable_plain_line(line: &str) -> bool {
    if line.is_empty() {
        return false;
    }
    if line.starts_with('[') && line.ends_with(']') {
        return false;
    }
    if line.contains("Contributors") && line.ends_with("Lyrics") {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAME_TITLE_META: LyricsLookupMeta<'static> = LyricsLookupMeta {
        title: "NHIEULUC - Remix Version",
        artist: "kidsai",
        duration_secs: 188,
    };

    #[test]
    fn lyrics_require_exact_title_and_artist_not_partial_names() {
        for (title, artist) in [("Emdiroi", "Luan Yungg"), ("Nothing 4 Free", "Stick")] {
            let meta = LyricsLookupMeta {
                title,
                artist,
                duration_secs: 0,
            };
            assert!(lyrics_candidate_matches(
                &serde_json::json!({"title": title, "artist": artist}),
                meta
            ));
            for (candidate_title, candidate_artist) in [
                (title.to_owned(), "Other Artist".to_owned()),
                (title.to_owned(), format!("{artist} Tribute")),
                (title.to_owned(), format!("{artist} & Other Artist")),
                (format!("{title} Again"), artist.to_owned()),
                (format!("{title} (Remix)"), artist.to_owned()),
                (format!("{title} - Live"), artist.to_owned()),
                (title.to_owned(), String::new()),
                (String::new(), artist.to_owned()),
            ] {
                assert!(!lyrics_candidate_matches(
                    &serde_json::json!({
                        "title": candidate_title, "artist": candidate_artist
                    }),
                    meta
                ));
            }
            assert_unverified_track_is_rejected(meta);
        }
    }

    fn assert_unverified_track_is_rejected(meta: LyricsLookupMeta<'_>) {
        let LyricsLookupMeta { title, artist, .. } = meta;
        for unknown_artist in ["", "YouTube", "Browser"] {
            assert!(!lyrics_candidate_matches(
                &serde_json::json!({"title": title, "artist": artist}),
                LyricsLookupMeta {
                    artist: unknown_artist,
                    ..meta
                }
            ));
        }
        assert!(!lyrics_candidate_matches(
            &serde_json::json!({"title": title, "artist": artist}),
            LyricsLookupMeta {
                title: &format!("{title} (Remix)"),
                ..meta
            }
        ));
    }

    #[test]
    fn direct_payloads_reject_mismatched_identity_and_require_simpmusic_metadata() {
        let meta = LyricsLookupMeta {
            title: "Nothing 4 Free",
            artist: "Stick",
            duration_secs: 158,
        };
        for payload in [
            serde_json::json!({"title": meta.title, "artist": "Other Artist", "syncedLyrics": "[00:01]wrong"}),
            serde_json::json!({"data": {"title": meta.title, "artist": "Stick Tribute", "syncedLyrics": "[00:01]wrong"}}),
            serde_json::json!({"title": meta.title, "artist": meta.artist,
                "data": {"title": meta.title, "artist": "Other Artist", "syncedLyrics": "[00:01]wrong"}}),
            serde_json::json!({"title": meta.title, "artist": meta.artist,
                "data": [{"title": meta.title, "artist": "Other Artist", "syncedLyrics": "[00:01]wrong"}]}),
        ] {
            let bytes = serde_json::to_vec(&payload).unwrap();
            assert!(!lyrics_payload_matches(&bytes, meta));
            assert_eq!(
                parse_simpmusic_payload(&bytes, meta),
                ProviderPayloadResult::Empty
            );
        }
        assert_eq!(
            parse_simpmusic_payload(br#"{"syncedLyrics":"[00:01]unverified"}"#, meta),
            ProviderPayloadResult::Empty
        );
        for key in [
            "data", "track", "song", "meta", "metadata", "info", "result",
        ] {
            let bytes = serde_json::to_vec(&serde_json::json!({
                (key): {"title": meta.title, "artist": meta.artist}, "syncedLyrics": "[00:01]correct"
            })).unwrap();
            assert!(lyrics_payload_matches(&bytes, meta));
        }
    }

    #[test]
    fn direct_payloads_allow_metadata_less_wire_formats_and_multi_artist_lists() {
        let meta = LyricsLookupMeta {
            title: "Nothing 4 Free",
            artist: "Stick",
            duration_secs: 158,
        };
        for wire in [
            br#"{"success":true,"lyricsUrl":"https://lyrics-storage.binimum.org/US123.ttml"}"#
                .as_slice(),
            br#"{"ttml":"<tt><body><p begin=\"00:01.000\" end=\"00:02.000\">Hi</p></body></tt>"}"#,
            br#"[{"timestamp":2800,"text":"Hi","syllables":[{"begin":2800,"end":3100,"text":"Hi"}]}]"#,
            br#"{"type":"WORD","metadata":{"source":"Apple"},"lyrics":[{"time":1000,"text":"Hi"}]}"#,
            b"[00:01.00]<00:01.00>Hi <00:01.50>there",
            b"<tt><body><p begin=\"00:01.000\" end=\"00:02.000\">Hi</p></body></tt>",
        ] {
            assert!(lyrics_payload_matches(wire, meta));
        }
        assert!(lyrics_payload_matches(
            br#"{"title":"Nothing 4 Free","artist":"Stick, Guest Artist","syncedLyrics":"[00:01]ok"}"#,
            meta
        ));
        let multi_meta = LyricsLookupMeta {
            artist: "Stick, Guest Artist",
            ..meta
        };
        assert!(lyrics_payload_matches(
            br#"{"title":"Nothing 4 Free","artist":"Stick","syncedLyrics":"[00:01]ok"}"#,
            multi_meta
        ));
    }

    #[test]
    fn musixmatch_checks_matched_track_before_returning_subtitles() {
        let meta = LyricsLookupMeta {
            title: "Emdiroi",
            artist: "Luan Yungg",
            duration_secs: 173,
        };
        for artist in ["Other Artist", "", meta.artist] {
            let bytes = serde_json::to_vec(&serde_json::json!({"message": {"body": {"macro_calls": {
                "matcher.track.get": {"message": {"body": {"track": {"track_name": meta.title, "artist_name": artist}}}},
                "track.subtitles.get": {"message": {"body": {"subtitle_list": [
                    {"subtitle": {"subtitle_body": "[00:01]lyrics"}}
                ]}}}
            }}}})).unwrap();
            let parsed = parse_musixmatch_macro_payload(&bytes, meta);
            if artist == meta.artist {
                assert!(matches!(parsed, MusixmatchMacroResult::Lyrics(_, _)));
            } else {
                assert_eq!(parsed, MusixmatchMacroResult::Empty);
            }
        }
    }

    #[test]
    fn catalog_requires_matching_artist_even_when_title_and_duration_match() {
        for artist in ["Other Artist", "", "kidsaix"] {
            let bytes = serde_json::to_vec(&serde_json::json!([
                {"id": "wrong", "title": SAME_TITLE_META.title, "artist": artist, "duration": 188}
            ]))
            .unwrap();
            assert_eq!(select_catalog_track_id(&bytes, SAME_TITLE_META), None);
        }
        let bytes = serde_json::to_vec(&serde_json::json!([
            {"id": "wrong", "title": SAME_TITLE_META.title, "artist": "Other Artist", "duration": 188},
            {"id": "right", "title": SAME_TITLE_META.title, "artists": [{"name": "Guest"}, {"name": "KIDSAI"}], "duration": 190}
        ])).unwrap();
        assert_eq!(
            select_catalog_track_id(&bytes, SAME_TITLE_META).as_deref(),
            Some("right")
        );
        let meta = LyricsLookupMeta {
            title: "Song",
            artist: "Đen Vâu feat. Guest",
            duration_secs: 0,
        };
        assert_eq!(
            select_catalog_track_id(
                br#"[{"id":"right","title":"Song","artist":"Den Vau"}]"#,
                meta
            ),
            None
        );
        assert_eq!(
            select_catalog_track_id(
                br#"[{"id":"right","title":"Song","artist":"Den Vau feat. Guest"}]"#,
                meta
            )
            .as_deref(),
            Some("right")
        );
    }

    #[test]
    fn simpmusic_does_not_bypass_artist_validation_with_video_id() {
        let bytes = serde_json::to_vec(&serde_json::json!({"data": [
            {"videoId": "wrong123456", "title": SAME_TITLE_META.title, "artistName": "Other Artist", "syncedLyrics": "[00:01.00] Wrong lyrics"}
        ]})).unwrap();
        assert_eq!(
            parse_simpmusic_payload(&bytes, SAME_TITLE_META),
            ProviderPayloadResult::Empty
        );
        let bytes = serde_json::to_vec(&serde_json::json!({"data": [
            {"videoId": "wrong123456", "songTitle": SAME_TITLE_META.title, "artistName": "Other Artist", "syncedLyrics": "[00:01.00] Wrong lyrics"},
            {"videoId": "right123456", "songTitle": SAME_TITLE_META.title, "artistName": "kidsai", "syncedLyrics": "[00:01.00] Correct lyrics"}
        ]})).unwrap();
        assert!(matches!(parse_simpmusic_payload(&bytes, SAME_TITLE_META),
            ProviderPayloadResult::Parsed(_, ref lyrics) if lyrics.text.contains("Correct lyrics")));
    }

    #[test]
    fn simpmusic_prefers_syllable_timing_to_word_timing_in_either_result_order() {
        let meta = LyricsLookupMeta {
            title: "Song",
            artist: "Artist",
            duration_secs: 0,
        };
        let word = serde_json::json!({
            "title": "Song", "artistName": "Artist", "type": "WORD",
            "lyrics": [{"timestamp": 1000, "text": "whole word", "syllables": [
                {"begin": 1000, "end": 1500, "text": "whole"},
                {"begin": 1500, "end": 2000, "text": "word"}
            ]}]
        });
        let syllable = serde_json::json!({
            "title": "Song", "artistName": "Artist", "type": "Syllable",
            "lyrics": [{"timestamp": 1000, "text": "sunshine", "syllables": [
                {"begin": 1000, "end": 1500, "text": "sun", "part": true},
                {"begin": 1500, "end": 2000, "text": "shine"}
            ]}]
        });
        for items in [[word.clone(), syllable.clone()], [syllable, word]] {
            let bytes = serde_json::json!({"data": items}).to_string();
            assert!(matches!(parse_simpmusic_payload(bytes.as_bytes(), meta),
                ProviderPayloadResult::Parsed(LyricsSyncTier::Syllable, ref parsed)
                    if parsed.text == "sunshine"));
        }
    }

    fn ytm_search_item(id: &str, title: &str, artist: &str) -> Value {
        serde_json::json!({"musicResponsiveListItemRenderer": {
            "playlistItemData": {"videoId": id},
            "flexColumns": [
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": title}]}}},
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [
                    {"text": artist, "navigationEndpoint": {"browseEndpoint": {"browseId": "UCartist"}}}
                ]}}}
            ]
        }})
    }

    #[test]
    fn youtube_search_checks_metadata_instead_of_taking_first_video_id() {
        let wrong = ytm_search_item("wrong123456", SAME_TITLE_META.title, "Other Artist");
        let right = ytm_search_item("right123456", SAME_TITLE_META.title, "kidsai");
        let bytes =
            serde_json::to_vec(&serde_json::json!({"contents": [wrong.clone(), right]})).unwrap();
        assert_eq!(
            extract_ytm_search_video_id(&bytes, SAME_TITLE_META).as_deref(),
            Some("right123456")
        );
        let bytes = serde_json::to_vec(&serde_json::json!({"contents": [wrong]})).unwrap();
        assert_eq!(extract_ytm_search_video_id(&bytes, SAME_TITLE_META), None);
        assert_eq!(
            extract_ytm_search_video_id(br#"{"videoId":"wrong123456"}"#, SAME_TITLE_META),
            None
        );
    }

    #[test]
    fn scrapers_reject_same_title_by_another_artist() {
        let html = r#"<a href="/lrc/maker/nhieuluc-remix-version-123">Other Artist - NHIEULUC - Remix Version</a>"#;
        assert_eq!(extract_megalobiz_href(html, SAME_TITLE_META), None);
        let html =
            r#"<a href="/lrc/maker/stick-nothing-4-free-123">Stick Tribute - Nothing 4 Free</a>"#;
        let meta = LyricsLookupMeta {
            title: "Nothing 4 Free",
            artist: "Stick",
            duration_secs: 158,
        };
        assert_eq!(extract_megalobiz_href(html, meta), None);
        let bytes = serde_json::to_vec(&serde_json::json!({"result": {
            "url": "https://genius.com/wrong-lyrics", "title": SAME_TITLE_META.title,
            "primary_artist": {"name": "Other Artist"}
        }}))
        .unwrap();
        assert_eq!(extract_genius_song_url(&bytes, SAME_TITLE_META), None);
    }

    #[test]
    fn parses_simpmusic_ytm_megalobiz_musixmatch_and_genius() {
        let meta = LyricsLookupMeta {
            title: "Starboy",
            artist: "The Weeknd",
            duration_secs: 230,
        };
        let simp = br#"{"success":true,"data":[{"songTitle":"Starboy","artistName":"The Weeknd","duration":230,"syncedLyrics":"[00:10.00] I'm tryna put you in the worst mood"}]}"#;
        assert!(matches!(
            parse_simpmusic_payload(simp, meta),
            ProviderPayloadResult::Parsed(LyricsSyncTier::Line, ref p) if p.lines.len() == 1
        ));

        let ytm = br#"{"contents":{"timedLyricsData":[{"lyricLine":"Hello YTM","cueRange":{"startTimeMilliseconds":"12450"}}]}}"#;
        assert!(matches!(
            parse_ytm_browse_lyrics(ytm, 200),
            ProviderPayloadResult::Parsed(LyricsSyncTier::Line, ref p) if p.lines[0].start_ticks == 124_500_000
        ));

        let mega_html = r#"<a href="/lrc/maker/starboy-123">The Weeknd - Starboy</a><span id="lrc_123_lyrics">[00:05.00]Ha-ha-ha<br>[00:08.50]Look what you&#39;ve done</span>"#;
        assert_eq!(
            extract_megalobiz_href(mega_html, meta).as_deref(),
            Some("/lrc/maker/starboy-123")
        );
        assert!(matches!(
            extract_megalobiz_lrc(mega_html),
            ProviderPayloadResult::Parsed(LyricsSyncTier::Line, ref p) if p.lines.len() == 2
        ));

        let genius_html = r#"<div data-lyrics-container="true">[Verse 1]<br/>I&#x27;m tryna put you in the worst mood, ah<br/>P1 cleaner than your church shoes, ah</div>"#;
        assert!(matches!(
            extract_genius_lyrics_html(genius_html, 230),
            ProviderPayloadResult::Parsed(LyricsSyncTier::Plain, ref p) if p.lines.len() == 2
        ));
    }
}
