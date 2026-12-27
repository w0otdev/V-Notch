//! Spotify field precedence, normalization, and candidate scoring.

use std::borrow::Cow;

use super::catalog_model::RelaxedAccumulator;
use crate::foundation::catalog_match::{
    normalize_for_loose_match_into, normalize_loose_ascii_bytes,
    spotify_calculate_duration_score_delta, spotify_extract_track_id,
    spotify_match_normalized_bytes, spotify_match_normalized_score,
};

#[derive(Default)]
pub(super) struct TrackFieldAcc<'de> {
    id_rank: usize,
    pub(super) track_id_src: Option<Cow<'de, str>>,
    track_id_span: (usize, usize),
    title_rank: usize,
    title: Option<Cow<'de, str>>,
    artist_rank: usize,
    artist: Option<Cow<'de, str>>,
    dur_rank: usize,
    duration_ticks: i64,
}

#[inline]
pub(super) const fn key_rank(prio: usize, exact: bool) -> usize {
    (prio << 1) | (!exact as usize)
}

impl<'de> TrackFieldAcc<'de> {
    pub(super) fn new() -> Self {
        Self {
            id_rank: usize::MAX,
            title_rank: usize::MAX,
            artist_rank: usize::MAX,
            dur_rank: usize::MAX,
            ..Self::default()
        }
    }

    #[inline]
    pub(super) fn record_id(&mut self, rank: usize, s: Cow<'de, str>) {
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
    pub(super) fn record_title(&mut self, rank: usize, s: Cow<'de, str>) {
        if rank < self.title_rank {
            self.title_rank = rank;
            self.title = Some(s);
        }
    }

    #[inline]
    pub(super) fn record_artist(&mut self, rank: usize, s: Cow<'de, str>) {
        if !s.is_empty() && rank < self.artist_rank {
            self.artist_rank = rank;
            self.artist = Some(s);
        }
    }

    #[inline]
    pub(super) fn record_duration(&mut self, rank: usize, key: &str, num: f64) {
        if rank < self.dur_rank && num.is_finite() && num > 0.0 {
            self.dur_rank = rank;
            self.duration_ticks = scale_duration_num(key, num);
        }
    }

    #[inline]
    pub(super) fn score_into(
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
            (acc.expected_title, &acc.title_finder),
            (100, 72),
            (scratch, scratch_bytes),
        );
        if title_score < 72 {
            return;
        }
        let art_str = self.artist.as_deref().unwrap_or("");
        let mut s = match_loose_fast(
            art_str,
            (acc.expected_artist, &acc.artist_finder),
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
    (expected, finder): (&str, &memchr::memmem::Finder<'_>),
    scores: (i32, i32),
    scratch: (&mut String, &mut Vec<u8>),
) -> i32 {
    let (exact, contains) = scores;
    let (scratch_str, scratch_bytes) = scratch;
    if cand.is_ascii() && expected.is_ascii() {
        normalize_loose_ascii_bytes(cand.as_bytes(), scratch_bytes);
        spotify_match_normalized_bytes(scratch_bytes, (expected.as_bytes(), finder), scores)
    } else {
        normalize_for_loose_match_into(cand, scratch_str);
        spotify_match_normalized_score(scratch_str, expected, exact, contains)
    }
}

pub(super) fn find_relaxed_rank(key: &str, candidates: &[&str]) -> Option<(usize, usize)> {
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
pub(super) enum SpotifyKeyMatch {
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
pub(super) fn classify_spotify_key(key: &str, depth: usize) -> SpotifyKeyMatch {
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

// Keep the relaxed fallback out of the common exact-key parser path.
#[inline(never)]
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

pub(super) fn classify_is_other(key: &str) -> bool {
    matches!(classify_spotify_key(key, 1), SpotifyKeyMatch::Other)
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
