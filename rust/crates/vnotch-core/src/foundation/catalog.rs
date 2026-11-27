//! Bounded JSON catalog candidate selector (`kind 0..=7`) and `YouTube` HTML key extractor.

use std::borrow::Cow;
use std::fmt;

use serde::de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::VnCoreError;
use crate::foundation::catalog_match::{
    FormatSpotifyArtistsInput, NetEaseScoreInput, media_metadata_format_spotify_artists,
    normalize_for_loose_match, normalize_for_loose_match_into, normalize_loose_ascii_bytes,
    score_netease_candidate, spotify_calculate_duration_score_delta, spotify_extract_track_id,
    spotify_match_normalized_bytes, spotify_match_normalized_score,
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

/// Parses a coarse JSON [`CatalogSelectJsonRequest`] DTO and serializes [`CatalogSelection`] JSON.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on empty/oversized/invalid UTF-8 inputs or unknown `kind`,
/// and `VnCoreError::Failure` on malformed JSON.
pub fn catalog_select_json_bytes(req_json: &[u8]) -> Result<Vec<u8>, VnCoreError> {
    if req_json.is_empty() || req_json.len() > MAX_CATALOG_JSON_BYTES {
        return Err(VnCoreError::InvalidArg(
            "request JSON empty or exceeds 2 MiB",
        ));
    }
    let req_str = std::str::from_utf8(req_json)
        .map_err(|_| VnCoreError::InvalidArg("request JSON is not valid UTF-8"))?;
    let req: CatalogSelectJsonRequest<'_> = serde_json::from_str(req_str)
        .map_err(|e| VnCoreError::Failure(format!("invalid catalog request JSON: {e}")))?;
    let kind = CatalogKind::try_from(req.kind)?;
    let sel = catalog_select(
        req.json.as_bytes(),
        kind,
        &CatalogQuery {
            title: &req.title,
            artist: &req.artist,
            album: &req.album,
            target_ms: req.target_ms,
            context_bytes: req.context_json.as_bytes(),
            context_id: req.context_id,
        },
    )?;
    serde_json::to_vec(&sel)
        .map_err(|e| VnCoreError::Failure(format!("failed to serialize catalog result: {e}")))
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
    let clean_str = std::str::from_utf8(clean)
        .map_err(|_| VnCoreError::InvalidArg("catalog JSON is not valid UTF-8"))?;

    match kind {
        CatalogKind::SpotifyGeneric => select_spotify_generic_stream(clean_str, query),
        CatalogKind::SpotifyPathfinderId | CatalogKind::SpotifyPathfinderDisplay => {
            select_relaxed_value(clean, kind, query)
        }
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

fn select_spotify_generic_stream(
    text: &str,
    query: &CatalogQuery<'_>,
) -> Result<CatalogSelection, VnCoreError> {
    let expected_title = normalize_for_loose_match(query.title);
    let expected_artist = normalize_for_loose_match(query.artist);
    let mut state = SpotifyStreamState {
        acc: RelaxedAccumulator {
            best_text: String::new(),
            best_key: String::new(),
            best_score: i32::MIN,
            expected_title: &expected_title,
            expected_artist: &expected_artist,
            target_ms: query.target_ms,
        },
        api_code: 0,
        scratch_norm: String::with_capacity(128),
        scratch_bytes: Vec::with_capacity(128),
    };
    let mut de = serde_json::Deserializer::from_str(text);
    SpotifyGenericSeed {
        depth: 0,
        state: &mut state,
    }
    .deserialize(&mut de)
    .map_err(|e| VnCoreError::Failure(format!("invalid catalog JSON: {e}")))?;
    de.end()
        .map_err(|e| VnCoreError::Failure(format!("invalid catalog JSON: {e}")))?;
    Ok(CatalogSelection {
        text: state.acc.best_text,
        key: state.acc.best_key,
        id: 0,
        api_code: state.api_code,
        score: state.acc.best_score,
    })
}

struct SpotifyStreamState<'a> {
    acc: RelaxedAccumulator<'a>,
    api_code: i32,
    scratch_norm: String,
    scratch_bytes: Vec<u8>,
}

#[derive(Default)]
struct TrackFieldAcc<'de> {
    id_rank: usize,
    track_id_src: Option<Cow<'de, str>>,
    track_id_span: (usize, usize),
    title_rank: usize,
    title: Option<Cow<'de, str>>,
    artist_rank: usize,
    artist: Option<Cow<'de, str>>,
    dur_rank: usize,
    duration_ticks: i64,
}

#[inline]
const fn key_rank(prio: usize, exact: bool) -> usize {
    (prio << 1) | (!exact as usize)
}

impl<'de> TrackFieldAcc<'de> {
    fn new() -> Self {
        Self {
            id_rank: usize::MAX,
            title_rank: usize::MAX,
            artist_rank: usize::MAX,
            dur_rank: usize::MAX,
            ..Self::default()
        }
    }

    #[inline]
    fn record_id(&mut self, rank: usize, s: Cow<'de, str>) {
        if rank >= self.id_rank {
            return;
        }
        let Some(id_slice) = spotify_extract_track_id(&s) else {
            return;
        };
        if (rank >> 1) >= 5 && id_slice.len() != s.len() {
            return;
        }
        let start = id_slice.as_ptr() as usize - s.as_ptr() as usize;
        let len = id_slice.len();
        self.id_rank = rank;
        self.track_id_span = (start, start + len);
        self.track_id_src = Some(s);
    }

    #[inline]
    fn record_title(&mut self, rank: usize, s: Cow<'de, str>) {
        if rank < self.title_rank {
            self.title_rank = rank;
            self.title = Some(s);
        }
    }

    #[inline]
    fn record_artist(&mut self, rank: usize, s: Cow<'de, str>) {
        if !s.is_empty() && rank < self.artist_rank {
            self.artist_rank = rank;
            self.artist = Some(s);
        }
    }

    #[inline]
    fn record_duration(&mut self, rank: usize, key: &str, num: f64) {
        if rank < self.dur_rank && num.is_finite() && num > 0.0 {
            self.dur_rank = rank;
            self.duration_ticks = scale_duration_num(key, num);
        }
    }

    #[inline]
    fn score_into(
        self,
        acc: &mut RelaxedAccumulator<'_>,
        scratch: &mut String,
        scratch_bytes: &mut Vec<u8>,
    ) {
        let Some(candidate_src) = self.track_id_src else {
            return;
        };
        let title_str = self.title.as_deref().unwrap_or("");
        let title_score = match_loose_fast(
            title_str,
            acc.expected_title,
            (100, 72),
            (scratch, scratch_bytes),
        );
        if title_score < 72 {
            return;
        }
        let art_str = self.artist.as_deref().unwrap_or("");
        let mut s = match_loose_fast(
            art_str,
            acc.expected_artist,
            (35, 22),
            (scratch, scratch_bytes),
        );
        if self.duration_ticks > 0 && acc.target_ms > 0 && acc.target_ms <= i64::MAX / 10_000 {
            s +=
                spotify_calculate_duration_score_delta(self.duration_ticks, acc.target_ms * 10_000);
        }
        let total = title_score + s;
        if total > acc.best_score {
            acc.best_score = total;
            let (start, end) = self.track_id_span;
            candidate_src[start..end].clone_into(&mut acc.best_text);
        }
    }
}

#[inline]
fn match_loose_fast(
    cand: &str,
    expected: &str,
    scores: (i32, i32),
    scratch: (&mut String, &mut Vec<u8>),
) -> i32 {
    let (exact, contains) = scores;
    let (scratch_str, scratch_bytes) = scratch;
    if cand.is_ascii() && expected.is_ascii() {
        normalize_loose_ascii_bytes(cand.as_bytes(), scratch_bytes);
        spotify_match_normalized_bytes(scratch_bytes, expected.as_bytes(), exact, contains)
    } else {
        normalize_for_loose_match_into(cand, scratch_str);
        spotify_match_normalized_score(scratch_str, expected, exact, contains)
    }
}

fn find_relaxed_rank(key: &str, candidates: &[&str]) -> Option<(usize, usize)> {
    for (idx, &cand) in candidates.iter().enumerate() {
        if key == cand {
            return Some((idx, key_rank(idx, true)));
        }
    }
    for (idx, &cand) in candidates.iter().enumerate() {
        if key.eq_ignore_ascii_case(cand) {
            return Some((idx, key_rank(idx, false)));
        }
    }
    None
}

#[derive(Clone, Copy)]
enum SpotifyKeyMatch {
    Id(usize),
    Title(usize),
    ArtistDirect(usize),
    ArtistSingle(usize),
    Artists(usize),
    Duration(usize, &'static str),
    Code,
    Other,
}

#[inline]
fn classify_spotify_key(key: &str, depth: usize) -> SpotifyKeyMatch {
    match key {
        "uri" => SpotifyKeyMatch::Id(key_rank(2, true)),
        "name" => SpotifyKeyMatch::Title(key_rank(3, true)),
        "artists" => SpotifyKeyMatch::Artists(key_rank(5, true)),
        "durationMs" => SpotifyKeyMatch::Duration(key_rank(0, true), "durationMs"),
        "duration_ms" => SpotifyKeyMatch::Duration(key_rank(1, true), "duration_ms"),
        "id" => SpotifyKeyMatch::Id(key_rank(10, true)),
        "url" => SpotifyKeyMatch::Id(key_rank(3, true)),
        "title" => SpotifyKeyMatch::Title(key_rank(2, true)),
        "artist" => SpotifyKeyMatch::ArtistSingle(key_rank(4, true)),
        "trackUri" => SpotifyKeyMatch::Id(key_rank(0, true)),
        "trackId" => SpotifyKeyMatch::Id(key_rank(6, true)),
        "trackName" => SpotifyKeyMatch::Title(key_rank(0, true)),
        "artistName" => SpotifyKeyMatch::ArtistDirect(key_rank(0, true)),
        "duration" => SpotifyKeyMatch::Duration(key_rank(4, true), "duration"),
        _ => match key.len() {
            2..=8 => classify_spotify_key_short_relaxed(key, depth),
            9..=16 => classify_spotify_key_long_relaxed(key),
            _ => SpotifyKeyMatch::Other,
        },
    }
}

fn classify_spotify_key_short_relaxed(key: &str, depth: usize) -> SpotifyKeyMatch {
    match key.len() {
        2 if key.eq_ignore_ascii_case("id") => SpotifyKeyMatch::Id(key_rank(10, key == "id")),
        3 if key.eq_ignore_ascii_case("uri") => SpotifyKeyMatch::Id(key_rank(2, key == "uri")),
        3 if key.eq_ignore_ascii_case("url") => SpotifyKeyMatch::Id(key_rank(3, key == "url")),
        4 if depth == 0 && key.eq_ignore_ascii_case("code") => SpotifyKeyMatch::Code,
        4 if key.eq_ignore_ascii_case("name") => SpotifyKeyMatch::Title(key_rank(3, key == "name")),
        5 if key.eq_ignore_ascii_case("title") => {
            SpotifyKeyMatch::Title(key_rank(2, key == "title"))
        }
        6 if key.eq_ignore_ascii_case("author") => {
            SpotifyKeyMatch::ArtistDirect(key_rank(2, key == "author"))
        }
        6 if key.eq_ignore_ascii_case("artist") => {
            SpotifyKeyMatch::ArtistSingle(key_rank(4, key == "artist"))
        }
        7 if key.eq_ignore_ascii_case("trackId") => {
            SpotifyKeyMatch::Id(key_rank(6, key == "trackId"))
        }
        7 if key.eq_ignore_ascii_case("artists") => {
            SpotifyKeyMatch::Artists(key_rank(5, key == "artists"))
        }
        8 if key.eq_ignore_ascii_case("trackUri") => {
            SpotifyKeyMatch::Id(key_rank(0, key == "trackUri"))
        }
        8 if key.eq_ignore_ascii_case("track_id") => {
            SpotifyKeyMatch::Id(key_rank(7, key == "track_id"))
        }
        8 if key.eq_ignore_ascii_case("subtitle") => {
            SpotifyKeyMatch::ArtistDirect(key_rank(3, key == "subtitle"))
        }
        8 if key.eq_ignore_ascii_case("duration") => {
            SpotifyKeyMatch::Duration(key_rank(4, key == "duration"), "duration")
        }
        _ => SpotifyKeyMatch::Other,
    }
}

fn classify_spotify_key_long_relaxed(key: &str) -> SpotifyKeyMatch {
    match key.len() {
        9 if key.eq_ignore_ascii_case("track_uri") => {
            SpotifyKeyMatch::Id(key_rank(1, key == "track_uri"))
        }
        9 if key.eq_ignore_ascii_case("trackName") => {
            SpotifyKeyMatch::Title(key_rank(0, key == "trackName"))
        }
        9 if key.eq_ignore_ascii_case("spotifyId") => {
            SpotifyKeyMatch::Id(key_rank(8, key == "spotifyId"))
        }
        10 if key.eq_ignore_ascii_case("track_name") => {
            SpotifyKeyMatch::Title(key_rank(1, key == "track_name"))
        }
        10 if key.eq_ignore_ascii_case("spotify_id") => {
            SpotifyKeyMatch::Id(key_rank(9, key == "spotify_id"))
        }
        10 if key.eq_ignore_ascii_case("artistName") => {
            SpotifyKeyMatch::ArtistDirect(key_rank(0, key == "artistName"))
        }
        10 if key.eq_ignore_ascii_case("durationMs") => {
            SpotifyKeyMatch::Duration(key_rank(0, key == "durationMs"), "durationMs")
        }
        _ => classify_spotify_key_11_to_16(key),
    }
}

fn classify_spotify_key_11_to_16(key: &str) -> SpotifyKeyMatch {
    match key.len() {
        11 if key.eq_ignore_ascii_case("externalUrl") => {
            SpotifyKeyMatch::Id(key_rank(4, key == "externalUrl"))
        }
        11 if key.eq_ignore_ascii_case("artist_name") => {
            SpotifyKeyMatch::ArtistDirect(key_rank(1, key == "artist_name"))
        }
        11 if key.eq_ignore_ascii_case("duration_ms") => {
            SpotifyKeyMatch::Duration(key_rank(1, key == "duration_ms"), "duration_ms")
        }
        12 if key.eq_ignore_ascii_case("track_length") => {
            SpotifyKeyMatch::Duration(key_rank(7, key == "track_length"), "track_length")
        }
        14 if key.eq_ignore_ascii_case("durationMillis") => {
            SpotifyKeyMatch::Duration(key_rank(2, key == "durationMillis"), "durationMillis")
        }
        15 if key.eq_ignore_ascii_case("durationSeconds") => {
            SpotifyKeyMatch::Duration(key_rank(5, key == "durationSeconds"), "durationSeconds")
        }
        15 if key.eq_ignore_ascii_case("duration_millis") => {
            SpotifyKeyMatch::Duration(key_rank(3, key == "duration_millis"), "duration_millis")
        }
        16 if key.eq_ignore_ascii_case("track_spotify_id") => {
            SpotifyKeyMatch::Id(key_rank(5, key == "track_spotify_id"))
        }
        16 if key.eq_ignore_ascii_case("duration_seconds") => {
            SpotifyKeyMatch::Duration(key_rank(6, key == "duration_seconds"), "duration_seconds")
        }
        _ => SpotifyKeyMatch::Other,
    }
}

struct SpotifyGenericSeed<'a, 's> {
    depth: usize,
    state: &'a mut SpotifyStreamState<'s>,
}

impl<'de> DeserializeSeed<'de> for SpotifyGenericSeed<'_, '_> {
    type Value = ();

    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        if self.depth > 24 {
            return deserializer.deserialize_ignored_any(IgnoredAny).map(|_| ());
        }
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for SpotifyGenericSeed<'_, '_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_none<E>(self) -> Result<(), E> {
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq
            .next_element_seed(SpotifyGenericSeed {
                depth: self.depth + 1,
                state: self.state,
            })?
            .is_some()
        {}
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let mut fields = TrackFieldAcc::new();
        while let Some(key) = map.next_key_seed(BorrowedKeySeed)? {
            dispatch_spotify_field(&key, self.depth, &mut map, (&mut fields, self.state))?;
        }
        if fields.track_id_src.is_some() {
            fields.score_into(
                &mut self.state.acc,
                &mut self.state.scratch_norm,
                &mut self.state.scratch_bytes,
            );
        }
        Ok(())
    }
}

struct BorrowedKeySeed;

impl<'de> DeserializeSeed<'de> for BorrowedKeySeed {
    type Value = Cow<'de, str>;

    #[inline]
    fn deserialize<D: de::Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        de.deserialize_str(self)
    }
}

impl<'de> Visitor<'de> for BorrowedKeySeed {
    type Value = Cow<'de, str>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON string key")
    }

    #[inline]
    fn visit_borrowed_str<E>(self, v: &'de str) -> Result<Self::Value, E> {
        Ok(Cow::Borrowed(v))
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(Cow::Owned(v.to_owned()))
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(Cow::Owned(v))
    }
}

#[inline]
fn dispatch_spotify_field<'de, A: MapAccess<'de>>(
    key: &str,
    depth: usize,
    map: &mut A,
    ctx: (&mut TrackFieldAcc<'de>, &mut SpotifyStreamState<'_>),
) -> Result<(), A::Error> {
    let (fields, state) = ctx;
    let child_depth = depth + 1;
    match classify_spotify_key(key, depth) {
        SpotifyKeyMatch::Code => {
            if let Some(code) = map.next_value_seed(OptI32OrChildSeed {
                depth: child_depth,
                state,
            })? {
                state.api_code = code;
            }
        }
        SpotifyKeyMatch::Id(rank) => {
            if let Some(s) = map.next_value_seed(OptStrOrChildSeed {
                depth: child_depth,
                state,
            })? {
                fields.record_id(rank, s);
            }
        }
        SpotifyKeyMatch::Title(rank) => {
            if let Some(s) = map.next_value_seed(OptStrOrChildSeed {
                depth: child_depth,
                state,
            })? {
                fields.record_title(rank, s);
            }
        }
        other => dispatch_spotify_complex(other, child_depth, map, (fields, state))?,
    }
    Ok(())
}

#[inline]
fn dispatch_spotify_complex<'de, A: MapAccess<'de>>(
    matched: SpotifyKeyMatch,
    child_depth: usize,
    map: &mut A,
    ctx: (&mut TrackFieldAcc<'de>, &mut SpotifyStreamState<'_>),
) -> Result<(), A::Error> {
    let (fields, state) = ctx;
    match matched {
        SpotifyKeyMatch::ArtistDirect(rank) => {
            if let Some(s) = map.next_value_seed(OptStrOrChildSeed {
                depth: child_depth,
                state,
            })? {
                fields.record_artist(rank, s);
            }
        }
        SpotifyKeyMatch::ArtistSingle(rank) => {
            if let Some(s) = map.next_value_seed(SingleArtistOrChildSeed {
                depth: child_depth,
                state,
            })? {
                fields.record_artist(rank, s);
            }
        }
        SpotifyKeyMatch::Artists(rank) => {
            let s = map.next_value_seed(ArtistsCollectionSeed {
                depth: child_depth,
                state,
            })?;
            if let Some(val) = s {
                fields.record_artist(rank, val);
            }
        }
        other => dispatch_spotify_tail(other, child_depth, map, (fields, state))?,
    }
    Ok(())
}

#[inline]
fn dispatch_spotify_tail<'de, A: MapAccess<'de>>(
    matched: SpotifyKeyMatch,
    child_depth: usize,
    map: &mut A,
    ctx: (&mut TrackFieldAcc<'de>, &mut SpotifyStreamState<'_>),
) -> Result<(), A::Error> {
    let (fields, state) = ctx;
    match matched {
        SpotifyKeyMatch::Duration(rank, canon) => {
            if let Some(num) = map.next_value_seed(OptDurationNumOrChildSeed {
                depth: child_depth,
                state,
            })? {
                fields.record_duration(rank, canon, num);
            }
        }
        _ => {
            map.next_value_seed(SpotifyGenericSeed {
                depth: child_depth,
                state,
            })?;
        }
    }
    Ok(())
}

struct OptStrOrChildSeed<'a, 's> {
    depth: usize,
    state: &'a mut SpotifyStreamState<'s>,
}

impl<'de> DeserializeSeed<'de> for OptStrOrChildSeed<'_, '_> {
    type Value = Option<Cow<'de, str>>;
    #[inline]
    fn deserialize<D: de::Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        de.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for OptStrOrChildSeed<'_, '_> {
    type Value = Option<Cow<'de, str>>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("string or nested JSON")
    }
    #[inline]
    fn visit_borrowed_str<E>(self, v: &'de str) -> Result<Self::Value, E> {
        Ok(Some(Cow::Borrowed(v)))
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(Some(Cow::Owned(v.to_owned())))
    }
    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(Some(Cow::Owned(v)))
    }
    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        SpotifyGenericSeed {
            depth: self.depth,
            state: self.state,
        }
        .visit_seq(seq)?;
        Ok(None)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        SpotifyGenericSeed {
            depth: self.depth,
            state: self.state,
        }
        .visit_map(map)?;
        Ok(None)
    }
}

struct OptI32OrChildSeed<'a, 's> {
    depth: usize,
    state: &'a mut SpotifyStreamState<'s>,
}

impl<'de> DeserializeSeed<'de> for OptI32OrChildSeed<'_, '_> {
    type Value = Option<i32>;
    fn deserialize<D: de::Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        de.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for OptI32OrChildSeed<'_, '_> {
    type Value = Option<i32>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("i32 or nested JSON")
    }
    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(i32::try_from(v).ok())
    }
    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        Ok(i32::try_from(v).ok())
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        SpotifyGenericSeed {
            depth: self.depth,
            state: self.state,
        }
        .visit_seq(seq)?;
        Ok(None)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        SpotifyGenericSeed {
            depth: self.depth,
            state: self.state,
        }
        .visit_map(map)?;
        Ok(None)
    }
}

struct OptDurationNumOrChildSeed<'a, 's> {
    depth: usize,
    state: &'a mut SpotifyStreamState<'s>,
}

impl<'de> DeserializeSeed<'de> for OptDurationNumOrChildSeed<'_, '_> {
    type Value = Option<f64>;
    fn deserialize<D: de::Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        de.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for OptDurationNumOrChildSeed<'_, '_> {
    type Value = Option<f64>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("duration number/string or nested JSON")
    }
    #[allow(
        clippy::cast_precision_loss,
        reason = "Matches serde_json::Value::as_f64 conversion in extract_duration_ticks"
    )]
    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(Some(v as f64))
    }
    #[allow(
        clippy::cast_precision_loss,
        reason = "Matches serde_json::Value::as_f64 conversion in extract_duration_ticks"
    )]
    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        Ok(Some(v as f64))
    }
    fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
        Ok(Some(v))
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(if v.is_ascii() {
            v.parse::<f64>().ok()
        } else {
            None
        })
    }
    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        SpotifyGenericSeed {
            depth: self.depth,
            state: self.state,
        }
        .visit_seq(seq)?;
        Ok(None)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        SpotifyGenericSeed {
            depth: self.depth,
            state: self.state,
        }
        .visit_map(map)?;
        Ok(None)
    }
}

struct SingleArtistOrChildSeed<'a, 's> {
    depth: usize,
    state: &'a mut SpotifyStreamState<'s>,
}

impl<'de> DeserializeSeed<'de> for SingleArtistOrChildSeed<'_, '_> {
    type Value = Option<Cow<'de, str>>;
    fn deserialize<D: de::Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        if self.depth > 24 {
            return de.deserialize_ignored_any(IgnoredAny).map(|_| None);
        }
        de.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for SingleArtistOrChildSeed<'_, '_> {
    type Value = Option<Cow<'de, str>>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("artist string or object")
    }
    fn visit_borrowed_str<E>(self, v: &'de str) -> Result<Self::Value, E> {
        Ok((!v.is_empty()).then_some(Cow::Borrowed(v)))
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok((!v.is_empty()).then(|| Cow::Owned(v.to_owned())))
    }
    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok((!v.is_empty()).then_some(Cow::Owned(v)))
    }
    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        SpotifyGenericSeed {
            depth: self.depth,
            state: self.state,
        }
        .visit_seq(seq)?;
        Ok(None)
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        const KEYS: [&str; 3] = ["name", "artistName", "artist_name"];
        let mut fields = TrackFieldAcc::new();
        let mut best: Option<(usize, Cow<'de, str>)> = None;
        while let Some(key) = map.next_key_seed(BorrowedKeySeed)? {
            if let Some((prio, rank)) = find_relaxed_rank(&key, &KEYS) {
                let s = map.next_value_seed(OptStrOrChildSeed {
                    depth: self.depth + 1,
                    state: self.state,
                })?;
                if let Some(val) = s {
                    if prio == 0 {
                        fields.record_title(key_rank(3, key == "name"), val.clone());
                    } else {
                        fields.record_artist(
                            key_rank(usize::from(prio == 2), (rank & 1) == 0),
                            val.clone(),
                        );
                    }
                    if best.as_ref().is_none_or(|(br, _)| rank < *br) {
                        best = Some((rank, val));
                    }
                }
            } else {
                dispatch_spotify_field(&key, self.depth, &mut map, (&mut fields, self.state))?;
            }
        }
        if fields.track_id_src.is_some() {
            fields.score_into(
                &mut self.state.acc,
                &mut self.state.scratch_norm,
                &mut self.state.scratch_bytes,
            );
        }
        Ok(best.map(|(_, s)| s).filter(|s| !s.is_empty()))
    }
}

struct ArtistsCollectionSeed<'a, 's> {
    depth: usize,
    state: &'a mut SpotifyStreamState<'s>,
}

impl<'de> DeserializeSeed<'de> for ArtistsCollectionSeed<'_, '_> {
    type Value = Option<Cow<'de, str>>;
    fn deserialize<D: de::Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        if self.depth > 24 {
            return de.deserialize_ignored_any(IgnoredAny).map(|_| None);
        }
        de.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for ArtistsCollectionSeed<'_, '_> {
    type Value = Option<Cow<'de, str>>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("artists array or object")
    }
    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut found: Option<Cow<'de, str>> = None;
        while let Some(elem) = seq.next_element_seed(SingleArtistOrChildSeed {
            depth: self.depth + 1,
            state: self.state,
        })? {
            if found.is_none()
                && let Some(s) = elem
                && !s.trim().is_empty()
            {
                found = Some(s);
            }
        }
        Ok(found)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        RecursiveNameSeed {
            rel_depth: 0,
            depth: self.depth,
            state: self.state,
        }
        .visit_map(map)
    }
}

struct RecursiveNameSeed<'a, 's> {
    rel_depth: usize,
    depth: usize,
    state: &'a mut SpotifyStreamState<'s>,
}

impl<'de> DeserializeSeed<'de> for RecursiveNameSeed<'_, '_> {
    type Value = Option<Cow<'de, str>>;
    fn deserialize<D: de::Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        if self.rel_depth > 12 || self.depth > 24 {
            return SpotifyGenericSeed {
                depth: self.depth,
                state: self.state,
            }
            .deserialize(de)
            .map(|()| None);
        }
        de.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for RecursiveNameSeed<'_, '_> {
    type Value = Option<Cow<'de, str>>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("nested artist name")
    }
    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut found: Option<Cow<'de, str>> = None;
        while let Some(child) = seq.next_element_seed(RecursiveNameSeed {
            rel_depth: self.rel_depth + 1,
            depth: self.depth + 1,
            state: self.state,
        })? {
            if found.is_none() {
                found = child;
            }
        }
        Ok(found)
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut fields = TrackFieldAcc::new();
        let mut direct_name: Option<(bool, Cow<'de, str>)> = None;
        let mut child_name: Option<Cow<'de, str>> = None;
        while let Some(key) = map.next_key_seed(BorrowedKeySeed)? {
            if key.eq_ignore_ascii_case("name") {
                let exact = key == "name";
                if let Some(s) = map.next_value_seed(OptStrOrChildSeed {
                    depth: self.depth + 1,
                    state: self.state,
                })? && !s.is_empty()
                {
                    fields.record_title(key_rank(3, exact), s.clone());
                    if direct_name.as_ref().is_none_or(|(de, _)| exact && !*de) {
                        direct_name = Some((exact, s));
                    }
                }
            } else if direct_name.is_none() && child_name.is_none() && classify_is_other(&key) {
                child_name = map.next_value_seed(RecursiveNameSeed {
                    rel_depth: self.rel_depth + 1,
                    depth: self.depth + 1,
                    state: self.state,
                })?;
            } else {
                dispatch_spotify_field(&key, self.depth, &mut map, (&mut fields, self.state))?;
            }
        }
        if fields.track_id_src.is_some() {
            fields.score_into(
                &mut self.state.acc,
                &mut self.state.scratch_norm,
                &mut self.state.scratch_bytes,
            );
        }
        Ok(direct_name.map(|(_, s)| s).or(child_name))
    }
}

fn classify_is_other(key: &str) -> bool {
    matches!(classify_spotify_key(key, 1), SpotifyKeyMatch::Other)
}

fn select_pathfinder_id(root: &Value, acc: &mut RelaxedAccumulator<'_>) {
    if let Some(url) = get_relaxed(root, "thumbnail_url").and_then(Value::as_str) {
        url.clone_into(&mut acc.best_key);
    } else if let Some(items) = pathfinder_items(root) {
        for item in items {
            if let Some(track) = get_relaxed(item, "item").and_then(|v| get_relaxed(v, "data")) {
                consider_pathfinder_id(track, acc);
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

fn consider_pathfinder_id(track: &Value, acc: &mut RelaxedAccumulator<'_>) {
    let Some(candidate_id) = extract_spotify_id_from_obj(track) else {
        return;
    };
    let candidate_title = first_str_relaxed(track, &["name"]);
    let title_norm = normalize_for_loose_match(candidate_title);
    let title_score = spotify_match_normalized_score(&title_norm, acc.expected_title, 100, 72);
    if title_score < 72 {
        return;
    }

    let typ = first_str_relaxed(track, &["__typename"]);
    if !typ.is_empty() && !typ.eq_ignore_ascii_case("Track") {
        return;
    }
    let artist_score = score_pathfinder_artists(track, acc.expected_artist);
    if !acc.expected_artist.is_empty() && artist_score == 0 {
        return;
    }
    let value = title_score + artist_score;
    if value > acc.best_score {
        acc.best_score = value;
        acc.best_text = candidate_id;
        acc.best_key = extract_cover_art(track);
    }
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
        #![proptest_config(super::super::miri_safe_proptest_config())]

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
