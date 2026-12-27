//! Streaming traversal of generic Spotify catalog JSON.

use std::borrow::Cow;
use std::fmt;

use serde::de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};

use super::catalog_model::{CatalogQuery, CatalogSelection, RelaxedAccumulator};
use super::catalog_spotify_fields::{
    SpotifyKeyMatch, TrackFieldAcc, classify_is_other, classify_spotify_key, find_relaxed_rank,
    key_rank,
};
use crate::VnCoreError;
use crate::foundation::catalog_match::normalize_for_loose_match;

pub(super) fn select_spotify_generic_stream(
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
            title_finder: memchr::memmem::Finder::new(expected_title.as_bytes()),
            artist_finder: memchr::memmem::Finder::new(expected_artist.as_bytes()),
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
