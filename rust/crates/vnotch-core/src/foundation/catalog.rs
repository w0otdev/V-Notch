//! Bounded JSON catalog candidate selector (`kind 0..=7`) and `YouTube` HTML key extractor.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::VnCoreError;
use crate::foundation::catalog_match::{
    FormatSpotifyArtistsInput, NetEaseScoreInput, media_metadata_format_spotify_artists,
    normalize_for_loose_match, score_netease_candidate, spotify_calculate_duration_score_delta,
    spotify_extract_track_id, spotify_match_normalized_score,
};

/// Maximum JSON/HTML payload accepted by catalog selectors (`2 MiB`).
pub const MAX_CATALOG_JSON_BYTES: usize = 2 * 1024 * 1024;

/// Catalog response schema kind matching `vn_catalog_select_utf8`.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CatalogKind {
    /// Generic Spotify/Musixmatch recursive response.
    SpotifyGeneric = 0,
    /// Spotify Pathfinder track ID + cover art.
    SpotifyPathfinderId = 1,
    /// iTunes search result list.
    ItunesArtists = 2,
    /// `NetEase` song search response.
    NetEaseId = 3,
    /// Kugou lyrics candidate list.
    KugouKey = 4,
    /// QQ Music song list.
    QqSongMid = 5,
    /// Deezer track detail / search response.
    DeezerArtists = 6,
    /// Spotify Pathfinder formatted display artists + cover art.
    SpotifyPathfinderDisplay = 7,
}

impl TryFrom<i32> for CatalogKind {
    type Error = VnCoreError;

    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::SpotifyGeneric),
            1 => Ok(Self::SpotifyPathfinderId),
            2 => Ok(Self::ItunesArtists),
            3 => Ok(Self::NetEaseId),
            4 => Ok(Self::KugouKey),
            5 => Ok(Self::QqSongMid),
            6 => Ok(Self::DeezerArtists),
            7 => Ok(Self::SpotifyPathfinderDisplay),
            _ => Err(VnCoreError::InvalidArg("unknown CatalogKind")),
        }
    }
}

/// Query parameters for [`catalog_select`].
#[derive(Debug, Clone, Copy, Default)]
pub struct CatalogQuery<'a> {
    /// Expected track title.
    pub title: &'a str,
    /// Expected artist name.
    pub artist: &'a str,
    /// Expected album name (optional).
    pub album: &'a str,
    /// Target track duration in milliseconds.
    pub target_ms: i64,
    /// Optional auxiliary JSON context payload (used by Deezer `kind = 6`).
    pub context_bytes: &'a [u8],
    /// Context entry ID to match inside `context_bytes`.
    pub context_id: i64,
}

/// Selected catalog match result.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogSelection {
    /// Primary selected text (track ID, songmid, or formatted artists).
    pub text: String,
    /// Secondary key (cover art URL or Kugou access key).
    pub key: String,
    /// Numeric track ID (`NetEase` `kind = 3`).
    pub id: i64,
    /// Root API `"code"` field (`0` if absent).
    pub api_code: i32,
    /// Winning candidate score (`i32::MIN` or `0` if none matched).
    pub score: i32,
}

/// Coarse JSON request DTO for ABI 2.2 `vn_foundation_catalog_select_utf8`.
#[derive(Debug, Clone, Deserialize)]
pub struct CatalogSelectJsonRequest<'a> {
    /// Schema kind `0..=7`.
    pub kind: i32,
    /// Raw catalog JSON payload as UTF-8 string.
    #[serde(borrow)]
    pub json: Cow<'a, str>,
    /// Expected track title.
    #[serde(default, borrow)]
    pub title: Cow<'a, str>,
    /// Expected artist name.
    #[serde(default, borrow)]
    pub artist: Cow<'a, str>,
    /// Expected album name.
    #[serde(default, borrow)]
    pub album: Cow<'a, str>,
    /// Target track duration in milliseconds.
    #[serde(default)]
    pub target_ms: i64,
    /// Optional context JSON string.
    #[serde(default, borrow)]
    pub context_json: Cow<'a, str>,
    /// Context entry ID.
    #[serde(default)]
    pub context_id: i64,
}

/// Selects the highest-scoring track/artist/cover match from a catalog JSON response.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on empty/oversized payloads or invalid UTF-8,
/// and `VnCoreError::Failure` on malformed JSON.
pub fn catalog_select(
    bytes: &[u8],
    kind: CatalogKind,
    query: &CatalogQuery<'_>,
) -> Result<CatalogSelection, VnCoreError> {
    if bytes.is_empty() || bytes.len() > MAX_CATALOG_JSON_BYTES {
        return Err(VnCoreError::InvalidArg(
            "catalog JSON empty or exceeds 2 MiB",
        ));
    }
    if query.context_bytes.len() > MAX_CATALOG_JSON_BYTES {
        return Err(VnCoreError::InvalidArg("context JSON exceeds 2 MiB"));
    }
    let clean = strip_utf8_bom(bytes);
    if std::str::from_utf8(clean).is_err() {
        return Err(VnCoreError::InvalidArg("catalog JSON is not valid UTF-8"));
    }

    match kind {
        CatalogKind::SpotifyGeneric
        | CatalogKind::SpotifyPathfinderId
        | CatalogKind::SpotifyPathfinderDisplay => select_relaxed_value(clean, kind, query),
        CatalogKind::ItunesArtists => select_itunes(clean, query),
        CatalogKind::DeezerArtists => select_deezer(clean, query),
        CatalogKind::NetEaseId => select_netease(clean, query),
        CatalogKind::KugouKey => select_kugou(clean, query),
        CatalogKind::QqSongMid => select_qq(clean, query),
    }
}

#[inline]
fn strip_utf8_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)
}

fn parse_value(bytes: &[u8]) -> Result<Value, VnCoreError> {
    serde_json::from_slice::<Value>(bytes)
        .map_err(|e| VnCoreError::Failure(format!("invalid catalog JSON: {e}")))
}

fn parse_typed<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, VnCoreError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| VnCoreError::InvalidArg("catalog JSON is not valid UTF-8"))?;
    serde_json::from_str::<T>(text)
        .map_err(|e| VnCoreError::Failure(format!("invalid catalog JSON: {e}")))
}

fn get_relaxed<'a>(val: &'a Value, name: &str) -> Option<&'a Value> {
    let obj = val.as_object()?;
    if let Some(exact) = obj.get(name) {
        return Some(exact);
    }
    for (k, v) in obj {
        if k.eq_ignore_ascii_case(name) {
            return Some(v);
        }
    }
    None
}

fn first_str_relaxed<'a>(val: &'a Value, names: &[&str]) -> &'a str {
    for &name in names {
        if let Some(s) = get_relaxed(val, name).and_then(Value::as_str) {
            return s;
        }
    }
    ""
}

fn select_relaxed_value(
    bytes: &[u8],
    kind: CatalogKind,
    query: &CatalogQuery<'_>,
) -> Result<CatalogSelection, VnCoreError> {
    let root = parse_value(bytes)?;
    let api_code = get_relaxed(&root, "code")
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .unwrap_or(0);
    let expected_title = normalize_for_loose_match(query.title);
    let expected_artist = normalize_for_loose_match(query.artist);
    let mut acc = RelaxedAccumulator {
        best_text: String::new(),
        best_key: String::new(),
        best_score: i32::MIN,
        expected_title: &expected_title,
        expected_artist: &expected_artist,
        target_ms: query.target_ms,
    };

    match kind {
        CatalogKind::SpotifyGeneric => visit_generic(&root, 0, &mut acc),
        CatalogKind::SpotifyPathfinderId => select_pathfinder_id(&root, &mut acc),
        CatalogKind::SpotifyPathfinderDisplay => {
            select_pathfinder_display(&root, query.album, &mut acc);
        }
        _ => {}
    }

    Ok(CatalogSelection {
        text: acc.best_text,
        key: acc.best_key,
        id: 0,
        api_code,
        score: acc.best_score,
    })
}

fn select_pathfinder_id(root: &Value, acc: &mut RelaxedAccumulator<'_>) {
    if let Some(url) = get_relaxed(root, "thumbnail_url").and_then(Value::as_str) {
        url.clone_into(&mut acc.best_key);
    } else if let Some(items) = pathfinder_items(root) {
        for item in items {
            if let Some(track) = get_relaxed(item, "item").and_then(|v| get_relaxed(v, "data")) {
                consider_spotify(track, true, acc);
            }
        }
    }
}

fn select_pathfinder_display(root: &Value, album: &str, acc: &mut RelaxedAccumulator<'_>) {
    let expected_album = normalize_for_loose_match(album);
    if !acc.expected_title.is_empty()
        && !acc.expected_artist.is_empty()
        && let Some(items) = pathfinder_items(root)
    {
        for item in items {
            if let Some(track) = get_relaxed(item, "item").and_then(|v| get_relaxed(v, "data")) {
                consider_pathfinder_display(track, &expected_album, acc);
            }
        }
    }
}

struct RelaxedAccumulator<'a> {
    best_text: String,
    best_key: String,
    best_score: i32,
    expected_title: &'a str,
    expected_artist: &'a str,
    target_ms: i64,
}

fn pathfinder_items(root: &Value) -> Option<&[Value]> {
    get_relaxed(root, "data")
        .and_then(|v| get_relaxed(v, "searchV2"))
        .and_then(|v| get_relaxed(v, "tracksV2"))
        .and_then(|v| get_relaxed(v, "items"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
}

fn visit_generic(value: &Value, depth: usize, acc: &mut RelaxedAccumulator<'_>) {
    if depth > 24 {
        return;
    }
    if value.is_object() {
        consider_spotify(value, false, acc);
        if let Some(obj) = value.as_object() {
            for child in obj.values() {
                visit_generic(child, depth + 1, acc);
            }
        }
    } else if let Some(arr) = value.as_array() {
        for child in arr {
            visit_generic(child, depth + 1, acc);
        }
    }
}

fn consider_spotify(track: &Value, pathfinder: bool, acc: &mut RelaxedAccumulator<'_>) {
    let Some(candidate_id) = extract_spotify_id_from_obj(track) else {
        return;
    };
    let candidate_title = if pathfinder {
        first_str_relaxed(track, &["name"])
    } else {
        first_str_relaxed(track, &["trackName", "track_name", "title", "name"])
    };
    let title_norm = normalize_for_loose_match(candidate_title);
    let title_score = spotify_match_normalized_score(&title_norm, acc.expected_title, 100, 72);
    if title_score < 72 {
        return;
    }

    let Some(extra_score) = score_spotify_extra(track, pathfinder, acc) else {
        return;
    };
    let value = title_score + extra_score;
    if value > acc.best_score {
        acc.best_score = value;
        acc.best_text = candidate_id;
        if pathfinder {
            acc.best_key = extract_cover_art(track);
        }
    }
}

fn score_spotify_extra(
    track: &Value,
    pathfinder: bool,
    acc: &RelaxedAccumulator<'_>,
) -> Option<i32> {
    if pathfinder {
        let typ = first_str_relaxed(track, &["__typename"]);
        if !typ.is_empty() && !typ.eq_ignore_ascii_case("Track") {
            return None;
        }
        let s = score_pathfinder_artists(track, acc.expected_artist);
        if !acc.expected_artist.is_empty() && s == 0 {
            return None;
        }
        return Some(s);
    }
    let art = extract_generic_artists(track);
    let mut s = spotify_match_normalized_score(
        &normalize_for_loose_match(&art),
        acc.expected_artist,
        35,
        22,
    );
    let ticks = extract_duration_ticks(track);
    if ticks > 0 && acc.target_ms > 0 && acc.target_ms <= i64::MAX / 10_000 {
        s += spotify_calculate_duration_score_delta(ticks, acc.target_ms * 10_000);
    }
    Some(s)
}

fn consider_pathfinder_display(
    track: &Value,
    expected_album: &str,
    acc: &mut RelaxedAccumulator<'_>,
) {
    let typ = first_str_relaxed(track, &["__typename"]);
    if !typ.is_empty() && !typ.eq_ignore_ascii_case("Track") {
        return;
    }
    if normalize_for_loose_match(first_str_relaxed(track, &["name"])) != acc.expected_title {
        return;
    }

    let Some((display, count)) = collect_pathfinder_artists(track, acc.expected_artist) else {
        return;
    };
    let mut value = if count > 1 { 135 } else { 115 };
    if !expected_album.is_empty()
        && let Some(album_obj) = get_relaxed(track, "albumOfTrack")
        && album_obj.is_object()
    {
        let album_name = normalize_for_loose_match(first_str_relaxed(album_obj, &["name"]));
        if album_name == expected_album {
            value += 50;
        } else if !album_name.is_empty() {
            value -= 20;
        }
    }
    if value > acc.best_score {
        acc.best_score = value;
        acc.best_text = display;
        acc.best_key = extract_cover_art(track);
    }
}

fn collect_pathfinder_artists(track: &Value, expected_artist: &str) -> Option<(String, usize)> {
    let mut display = String::new();
    let mut count = 0usize;
    let mut primary = false;
    let items = get_relaxed(track, "artists")
        .and_then(|v| get_relaxed(v, "items"))
        .and_then(Value::as_array)?;
    for item in items {
        let name = get_relaxed(item, "profile")
            .and_then(|v| get_relaxed(v, "name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let normalized = normalize_for_loose_match(name);
        if !normalized.is_empty() {
            if count == 0 {
                primary = normalized == expected_artist;
            }
            count += 1;
        }
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            if !display.is_empty() {
                display.push_str(", ");
            }
            display.push_str(trimmed);
        }
    }
    primary.then_some((display, count))
}

fn score_pathfinder_artists(track: &Value, expected_artist: &str) -> i32 {
    let mut artist_score = 0;
    let mut combined = String::new();
    if let Some(items) = get_relaxed(track, "artists")
        .and_then(|v| get_relaxed(v, "items"))
        .and_then(Value::as_array)
    {
        for item in items {
            let raw = get_relaxed(item, "profile")
                .and_then(|v| get_relaxed(v, "name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let name = normalize_for_loose_match(raw);
            if !name.is_empty() {
                artist_score = artist_score.max(spotify_match_normalized_score(
                    &name,
                    expected_artist,
                    35,
                    22,
                ));
                if !combined.is_empty() {
                    combined.push(' ');
                }
                combined.push_str(&name);
            }
        }
    }
    artist_score.max(spotify_match_normalized_score(
        &combined,
        expected_artist,
        35,
        22,
    ))
}

fn extract_cover_art(track: &Value) -> String {
    let mut best_url = String::new();
    let mut best_width = -1i64;
    if let Some(sources) = get_relaxed(track, "albumOfTrack")
        .and_then(|v| get_relaxed(v, "coverArt"))
        .and_then(|v| get_relaxed(v, "sources"))
        .and_then(Value::as_array)
    {
        for src in sources {
            if let Some(url) = get_relaxed(src, "url").and_then(Value::as_str)
                && !url.is_empty()
            {
                let w = get_relaxed(src, "width")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                if w > best_width {
                    best_width = w;
                    url.clone_into(&mut best_url);
                }
            }
        }
    }
    best_url
}

fn extract_spotify_id_from_obj(track: &Value) -> Option<String> {
    for name in ["trackUri", "track_uri", "uri", "url", "externalUrl"] {
        if let Some(text) = get_relaxed(track, name).and_then(Value::as_str)
            && let Some(id) = spotify_extract_track_id(text)
        {
            return Some(id.to_owned());
        }
    }
    for name in [
        "track_spotify_id",
        "trackId",
        "track_id",
        "spotifyId",
        "spotify_id",
        "id",
    ] {
        if let Some(text) = get_relaxed(track, name).and_then(Value::as_str)
            && let Some(id) = spotify_extract_track_id(text)
            && id.len() == text.len()
        {
            return Some(id.to_owned());
        }
    }
    None
}

fn extract_generic_artists(item: &Value) -> String {
    let direct = first_str_relaxed(item, &["artistName", "artist_name", "author", "subtitle"]);
    if !direct.is_empty() {
        return direct.to_owned();
    }
    if let Some(art) = get_relaxed(item, "artist") {
        let s = single_artist_str(art);
        if !s.is_empty() {
            return s.to_owned();
        }
    }
    if let Some(list) = get_relaxed(item, "artists") {
        if list.is_object() {
            return find_name_recursive(list, 0).unwrap_or_default();
        }
        if let Some(arr) = list.as_array() {
            for val in arr {
                let s = single_artist_str(val);
                if !s.trim().is_empty() {
                    return s.to_owned();
                }
            }
        }
    }
    String::new()
}

fn single_artist_str(val: &Value) -> &str {
    if let Some(s) = val.as_str() {
        return s;
    }
    first_str_relaxed(val, &["name", "artistName", "artist_name"])
}

fn find_name_recursive(item: &Value, depth: usize) -> Option<String> {
    if depth > 12 {
        return None;
    }
    let name = first_str_relaxed(item, &["name"]);
    if !name.is_empty() {
        return Some(name.to_owned());
    }
    if let Some(obj) = item.as_object() {
        for child in obj.values() {
            if let Some(found) = find_name_recursive(child, depth + 1) {
                return Some(found);
            }
        }
    } else if let Some(arr) = item.as_array() {
        for child in arr {
            if let Some(found) = find_name_recursive(child, depth + 1) {
                return Some(found);
            }
        }
    }
    None
}

fn extract_duration_ticks(item: &Value) -> i64 {
    const KEYS: [&str; 8] = [
        "durationMs",
        "duration_ms",
        "durationMillis",
        "duration_millis",
        "duration",
        "durationSeconds",
        "duration_seconds",
        "track_length",
    ];
    for key in KEYS {
        let Some(val) = get_relaxed(item, key) else {
            continue;
        };
        let num = match val {
            Value::Number(n) => n.as_f64().unwrap_or(0.0),
            Value::String(s) if s.is_ascii() => s.parse::<f64>().unwrap_or(0.0),
            _ => 0.0,
        };
        if num.is_finite() && num > 0.0 {
            return scale_duration_num(key, num);
        }
    }
    0
}

fn scale_duration_num(key: &str, num: f64) -> i64 {
    let is_ms =
        key.contains("Ms") || key.contains("ms") || key.contains("millis") || num > 10_000.0;
    let scaled = num * if is_ms { 10_000.0 } else { 10_000_000.0 };
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "Explicit upper bound check against i64::MAX matching C++"
    )]
    if scaled < (i64::MAX as f64) {
        scaled as i64
    } else {
        0
    }
}

fn album_bonus(candidate: &str, expected: &str) -> i32 {
    if candidate.trim().is_empty() || expected.trim().is_empty() {
        return 0;
    }
    let a = normalize_for_loose_match(candidate);
    let b = normalize_for_loose_match(expected);
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    if a == b || (a.starts_with(&b) && a.as_bytes().get(b.len()) == Some(&b' ')) {
        40
    } else {
        -20
    }
}

#[derive(Deserialize)]
struct ItunesRoot<'a> {
    #[serde(default)]
    code: i64,
    #[serde(default, borrow)]
    results: Vec<ItunesItem<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ItunesItem<'a> {
    #[serde(default, borrow)]
    track_name: Cow<'a, str>,
    #[serde(default, borrow)]
    artist_name: Cow<'a, str>,
    #[serde(default, borrow)]
    collection_name: Cow<'a, str>,
    #[serde(default)]
    track_time_millis: i64,
    #[serde(default, borrow)]
    artwork_url100: Cow<'a, str>,
}

fn select_itunes(bytes: &[u8], query: &CatalogQuery<'_>) -> Result<CatalogSelection, VnCoreError> {
    let root: ItunesRoot<'_> = parse_typed(bytes)?;
    let mut best_text = String::new();
    let mut best_key = String::new();
    let mut best_score = 0i32;

    for item in root.results {
        let mut art = item.artwork_url100.into_owned();
        if let Some(pos) = art.rfind("100x100bb") {
            art.replace_range(pos..pos + 9, "600x600bb");
        }
        if let Some((formatted, mut score)) =
            media_metadata_format_spotify_artists(&FormatSpotifyArtistsInput {
                raw_artist: &item.artist_name,
                primary_artist: query.artist,
                cand_title: &item.track_name,
                exp_title: query.title,
                cand_dur_ms: item.track_time_millis,
                exp_dur_ms: query.target_ms,
            })
        {
            score += album_bonus(&item.collection_name, query.album);
            if score > best_score {
                best_score = score;
                best_text = formatted;
                best_key = art;
            }
        }
    }

    Ok(CatalogSelection {
        text: best_text,
        key: best_key,
        id: 0,
        api_code: i32::try_from(root.code).unwrap_or(0),
        score: best_score,
    })
}

#[derive(Deserialize)]
struct DeezerContextRoot<'a> {
    #[serde(default, borrow)]
    data: Vec<DeezerItem<'a>>,
}

#[derive(Deserialize)]
struct DeezerItem<'a> {
    #[serde(default)]
    id: i64,
    #[serde(default)]
    code: i64,
    #[serde(default, borrow)]
    title: Cow<'a, str>,
    #[serde(default)]
    duration: i64,
    #[serde(default, borrow)]
    album: DeezerAlbum<'a>,
    #[serde(default, borrow)]
    contributors: Vec<ArtistEntry<'a>>,
}

#[derive(Default, Deserialize)]
struct DeezerAlbum<'a> {
    #[serde(default, borrow)]
    title: Cow<'a, str>,
    #[serde(default, borrow)]
    cover_xl: Cow<'a, str>,
    #[serde(default, borrow)]
    cover_big: Cow<'a, str>,
    #[serde(default, borrow)]
    cover_medium: Cow<'a, str>,
    #[serde(default, borrow)]
    cover: Cow<'a, str>,
}

fn select_deezer(bytes: &[u8], query: &CatalogQuery<'_>) -> Result<CatalogSelection, VnCoreError> {
    let root: DeezerItem<'_> = parse_typed(bytes)?;
    let api_code = i32::try_from(root.code).unwrap_or(0);

    let search_item = if query.context_bytes.is_empty() {
        None
    } else {
        let ctx_clean = strip_utf8_bom(query.context_bytes);
        let ctx: DeezerContextRoot<'_> = parse_typed(ctx_clean)?;
        let Some(matched) = ctx.data.into_iter().find(|it| it.id == query.context_id) else {
            return Ok(CatalogSelection {
                api_code,
                score: 0,
                ..CatalogSelection::default()
            });
        };
        Some(matched)
    };

    let source = search_item.as_ref().unwrap_or(&root);
    let (best_text, best_key, best_score) = score_deezer_source(&root, source, query);
    Ok(CatalogSelection {
        text: best_text,
        key: best_key,
        id: 0,
        api_code,
        score: best_score,
    })
}

fn score_deezer_source(
    root: &DeezerItem<'_>,
    source: &DeezerItem<'_>,
    query: &CatalogQuery<'_>,
) -> (String, String, i32) {
    let mut cand_artist = String::new();
    append_artists(&root.contributors, &mut cand_artist, " & ");
    let seconds = source.duration;
    let ms = if (0..=i64::MAX / 1000).contains(&seconds) {
        seconds * 1000
    } else {
        0
    };
    let cover = [
        &source.album.cover_xl,
        &source.album.cover_big,
        &source.album.cover_medium,
        &source.album.cover,
    ]
    .into_iter()
    .find(|s| !s.is_empty())
    .map_or_else(String::new, |s| s.as_ref().to_owned());

    let Some((formatted, base)) =
        media_metadata_format_spotify_artists(&FormatSpotifyArtistsInput {
            raw_artist: &cand_artist,
            primary_artist: query.artist,
            cand_title: &source.title,
            exp_title: query.title,
            cand_dur_ms: ms,
            exp_dur_ms: query.target_ms,
        })
    else {
        return (String::new(), String::new(), 0);
    };
    let score = base + album_bonus(&source.album.title, query.album);
    if score > 0 {
        (formatted, cover, score)
    } else {
        (String::new(), String::new(), 0)
    }
}

#[derive(Default, Deserialize)]
struct ArtistEntry<'a> {
    #[serde(default, borrow)]
    name: Cow<'a, str>,
    #[serde(default, borrow)]
    alias: Vec<Cow<'a, str>>,
}

fn append_artists(values: &[ArtistEntry<'_>], out: &mut String, sep: &str) {
    for item in values {
        if !item.name.trim().is_empty() {
            if !out.is_empty() {
                out.push_str(sep);
            }
            out.push_str(if sep == "|" {
                item.name.as_ref()
            } else {
                item.name.trim()
            });
        }
        if sep == "|" {
            for alias in &item.alias {
                if !alias.trim().is_empty() {
                    if !out.is_empty() {
                        out.push_str(sep);
                    }
                    out.push_str(alias.as_ref());
                }
            }
        }
    }
}

#[derive(Deserialize)]
struct NetEaseRoot<'a> {
    #[serde(default)]
    code: i64,
    #[serde(default, borrow)]
    result: NetEaseResult<'a>,
}

#[derive(Default, Deserialize)]
struct NetEaseResult<'a> {
    #[serde(default, borrow)]
    songs: Vec<NetEaseSong<'a>>,
}

#[derive(Deserialize)]
struct NetEaseSong<'a> {
    #[serde(default)]
    id: i64,
    #[serde(default, borrow)]
    name: Cow<'a, str>,
    dt: Option<i64>,
    #[serde(default)]
    duration: i64,
    #[serde(default, borrow)]
    ar: Vec<ArtistEntry<'a>>,
    #[serde(default, borrow)]
    artists: Vec<ArtistEntry<'a>>,
}

fn select_netease(bytes: &[u8], query: &CatalogQuery<'_>) -> Result<CatalogSelection, VnCoreError> {
    let root: NetEaseRoot<'_> = parse_typed(bytes)?;
    let target_sec =
        i32::try_from((query.target_ms / 1000).clamp(0, i64::from(i32::MAX))).unwrap_or(0);
    let mut best = CatalogSelection {
        api_code: i32::try_from(root.code).unwrap_or(0),
        score: i32::MIN,
        ..CatalogSelection::default()
    };

    for song in root.result.songs {
        if song.id <= 0 {
            continue;
        }
        let mut artists = String::new();
        append_artists(&song.ar, &mut artists, "|");
        append_artists(&song.artists, &mut artists, "|");
        let ms = song.dt.unwrap_or(song.duration);
        let cand_ms = i32::try_from(ms).unwrap_or(0);
        if let Some(score) = score_netease_candidate(&NetEaseScoreInput {
            target_title: query.title,
            target_artist: query.artist,
            target_duration_sec: target_sec,
            cand_title: &song.name,
            cand_artists: &artists,
            cand_duration_ms: cand_ms,
        }) && score > best.score
        {
            best.score = score;
            best.id = song.id;
        }
    }
    Ok(best)
}

#[derive(Deserialize)]
struct KugouRoot<'a> {
    #[serde(default)]
    code: i64,
    #[serde(default, borrow)]
    candidates: Vec<KugouCandidate<'a>>,
}

#[derive(Deserialize)]
struct KugouCandidate<'a> {
    id: Option<Value>,
    #[serde(default, borrow)]
    accesskey: Cow<'a, str>,
    #[serde(default, borrow)]
    song: Cow<'a, str>,
    #[serde(default, borrow)]
    singer: Cow<'a, str>,
    #[serde(default)]
    duration: i64,
}

fn select_kugou(bytes: &[u8], query: &CatalogQuery<'_>) -> Result<CatalogSelection, VnCoreError> {
    let root: KugouRoot<'_> = parse_typed(bytes)?;
    let target_sec =
        i32::try_from((query.target_ms / 1000).clamp(0, i64::from(i32::MAX))).unwrap_or(0);
    let mut best = CatalogSelection {
        api_code: i32::try_from(root.code).unwrap_or(0),
        score: i32::MIN,
        ..CatalogSelection::default()
    };

    for cand in root.candidates {
        if let Some((score, cand_id, key)) = score_kugou_candidate(cand, query, target_sec)
            && score > best.score
        {
            best.score = score;
            best.text = cand_id;
            best.key = key;
        }
    }
    Ok(best)
}

fn score_kugou_candidate(
    cand: KugouCandidate<'_>,
    query: &CatalogQuery<'_>,
    target_sec: i32,
) -> Option<(i32, String, String)> {
    let cand_id = match cand.id {
        Some(Value::String(s)) => s,
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    if cand_id.is_empty() || cand.accesskey.is_empty() {
        return None;
    }
    let artists: String = cand
        .singer
        .chars()
        .map(|c| if c == '、' || c == '/' { '|' } else { c })
        .collect();
    let cand_ms = i32::try_from(cand.duration).unwrap_or(0);
    let score = score_netease_candidate(&NetEaseScoreInput {
        target_title: query.title,
        target_artist: query.artist,
        target_duration_sec: target_sec,
        cand_title: &cand.song,
        cand_artists: &artists,
        cand_duration_ms: cand_ms,
    })?;
    Some((score, cand_id, cand.accesskey.into_owned()))
}

#[derive(Deserialize)]
struct QqRoot<'a> {
    #[serde(default)]
    code: i64,
    #[serde(default, borrow)]
    data: QqData<'a>,
}

#[derive(Default, Deserialize)]
struct QqData<'a> {
    #[serde(default, borrow)]
    song: QqSongContainer<'a>,
}

#[derive(Default, Deserialize)]
struct QqSongContainer<'a> {
    #[serde(default, borrow)]
    list: Vec<QqSong<'a>>,
}

#[derive(Deserialize)]
struct QqSong<'a> {
    #[serde(default, borrow)]
    songmid: Cow<'a, str>,
    #[serde(default, borrow)]
    songname: Cow<'a, str>,
    #[serde(default, borrow)]
    name: Cow<'a, str>,
    #[serde(default, borrow)]
    singer: Vec<ArtistEntry<'a>>,
    #[serde(default)]
    interval: i64,
}

fn select_qq(bytes: &[u8], query: &CatalogQuery<'_>) -> Result<CatalogSelection, VnCoreError> {
    let root: QqRoot<'_> = parse_typed(bytes)?;
    let target_sec =
        i32::try_from((query.target_ms / 1000).clamp(0, i64::from(i32::MAX))).unwrap_or(0);
    let mut best = CatalogSelection {
        api_code: i32::try_from(root.code).unwrap_or(0),
        score: i32::MIN,
        ..CatalogSelection::default()
    };

    for song in root.data.song.list {
        if let Some((score, songmid)) = score_qq_song(song, query, target_sec)
            && score > best.score
        {
            best.score = score;
            best.text = songmid;
        }
    }
    Ok(best)
}

fn score_qq_song(
    song: QqSong<'_>,
    query: &CatalogQuery<'_>,
    target_sec: i32,
) -> Option<(i32, String)> {
    if song.songmid.is_empty() {
        return None;
    }
    let title = if song.songname.is_empty() {
        song.name.as_ref()
    } else {
        song.songname.as_ref()
    };
    let mut artists = String::new();
    append_artists(&song.singer, &mut artists, "|");
    let ms = if (0..=i64::from(i32::MAX) / 1000).contains(&song.interval) {
        song.interval * 1000
    } else {
        0
    };
    let cand_ms = i32::try_from(ms).unwrap_or(0);
    let score = score_netease_candidate(&NetEaseScoreInput {
        target_title: query.title,
        target_artist: query.artist,
        target_duration_sec: target_sec,
        cand_title: title,
        cand_artists: &artists,
        cand_duration_ms: cand_ms,
    })?;
    Some((score, song.songmid.into_owned()))
}

/// Extracts `"INNERTUBE_API_KEY": "..."` from `YouTube` HTML bytes (`vn_youtube_extract_api_key_utf8`).
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `bytes.len()` exceeds `2 MiB`.
pub fn youtube_extract_api_key(bytes: &[u8]) -> Result<Option<String>, VnCoreError> {
    const MARKER: &[u8] = b"\"INNERTUBE_API_KEY\"";
    if bytes.len() > MAX_CATALOG_JSON_BYTES {
        return Err(VnCoreError::InvalidArg("HTML payload exceeds 2 MiB"));
    }
    let mut pos = 0usize;
    while pos + MARKER.len() <= bytes.len() {
        let Some(rel) = bytes[pos..].windows(MARKER.len()).position(|w| w == MARKER) else {
            break;
        };
        pos += rel + MARKER.len();
        pos = skip_json_ws(bytes, pos);
        if pos >= bytes.len() || bytes[pos] != b':' {
            continue;
        }
        pos = skip_json_ws(bytes, pos + 1);
        if pos >= bytes.len() || bytes[pos] != b'"' {
            continue;
        }
        pos += 1;
        let begin = pos;
        while pos < bytes.len()
            && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_' || bytes[pos] == b'-')
        {
            pos += 1;
        }
        if pos > begin && pos < bytes.len() && bytes[pos] == b'"' {
            return Ok(std::str::from_utf8(&bytes[begin..pos])
                .ok()
                .map(str::to_owned));
        }
    }
    Ok(None)
}

#[inline]
fn skip_json_ws(bytes: &[u8], mut pos: usize) -> usize {
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\r' | b'\n' | b'\t') {
        pos += 1;
    }
    pos
}

/// Returns `true` if `json` contains `"persistedquerynotfound"` (ASCII case-insensitive).
#[must_use]
pub fn contains_persisted_query_not_found(json: &[u8]) -> bool {
    const NEEDLE: &[u8] = b"persistedquerynotfound";
    if json.len() < NEEDLE.len() {
        return false;
    }
    json.windows(NEEDLE.len())
        .any(|w| w.eq_ignore_ascii_case(NEEDLE))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn youtube_api_key_and_persisted_query_check() {
        let html =
            br#"<script>ytcfg.set({"INNERTUBE_API_KEY": "AIzaSyTest_Key-0123456789"});</script>"#;
        assert_eq!(
            youtube_extract_api_key(html).unwrap().as_deref(),
            Some("AIzaSyTest_Key-0123456789")
        );
        assert!(contains_persisted_query_not_found(
            br#"{"error":"PersistedQueryNotFound"}"#
        ));
        assert!(!contains_persisted_query_not_found(b"{}"));
    }

    proptest! {
        #[test]
        fn catalog_select_never_panics_on_arbitrary_bytes(
            data in proptest::collection::vec(any::<u8>(), 1..256),
            kind_idx in 0i32..8,
        ) {
            let kind = CatalogKind::try_from(kind_idx).unwrap();
            let _ = catalog_select(&data, kind, &CatalogQuery {
                title: "Yellow",
                artist: "Coldplay",
                album: "",
                target_ms: 200_000,
                context_bytes: &[],
                context_id: 0,
            });
        }
    }
}
