//! Bounded JSON catalog candidate selector (`kind 0..=7`) and `YouTube` HTML key extractor.

#[path = "catalog_model.rs"]
mod catalog_model;
#[path = "catalog_providers.rs"]
mod catalog_providers;

use std::borrow::Cow;
use std::fmt;

use serde::de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::Value;

use crate::VnCoreError;
use crate::foundation::catalog_match::{
    normalize_for_loose_match, normalize_for_loose_match_into, normalize_loose_ascii_bytes,
    spotify_calculate_duration_score_delta, spotify_extract_track_id,
    spotify_match_normalized_bytes, spotify_match_normalized_score,
};

use catalog_model::RelaxedAccumulator;
pub use catalog_model::{CatalogKind, CatalogQuery, CatalogSelection};
use catalog_providers::{
    select_deezer, select_itunes, select_kugou, select_netease, select_qq, strip_utf8_bom,
};

/// Maximum JSON/HTML payload accepted by catalog selectors (`2 MiB`).
pub const MAX_CATALOG_JSON_BYTES: usize = 2 * 1024 * 1024;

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

fn parse_value(bytes: &[u8]) -> Result<Value, VnCoreError> {
    serde_json::from_slice::<Value>(bytes)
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
        2..=4 => classify_spotify_key_2_to_4(key, depth),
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

fn classify_spotify_key_2_to_4(key: &str, depth: usize) -> SpotifyKeyMatch {
    match key.len() {
        2 if key.eq_ignore_ascii_case("id") => SpotifyKeyMatch::Id(key_rank(10, key == "id")),
        3 if key.eq_ignore_ascii_case("uri") => SpotifyKeyMatch::Id(key_rank(2, key == "uri")),
        3 if key.eq_ignore_ascii_case("url") => SpotifyKeyMatch::Id(key_rank(3, key == "url")),
        4 if depth == 0 && key.eq_ignore_ascii_case("code") => SpotifyKeyMatch::Code,
        4 if key.eq_ignore_ascii_case("name") => SpotifyKeyMatch::Title(key_rank(3, key == "name")),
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
