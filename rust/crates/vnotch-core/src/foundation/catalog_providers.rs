//! Typed response decoding and candidate selection for music providers.

use std::borrow::Cow;

use serde::Deserialize;
use serde_json::Value;

use super::catalog_model::{CatalogQuery, CatalogSelection};
use crate::VnCoreError;
use crate::foundation::catalog_match::{
    FormatSpotifyArtistsInput, NetEaseScoreInput, media_metadata_format_spotify_artists,
    normalize_for_loose_match, score_netease_candidate,
};

#[inline]
pub(super) fn strip_utf8_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)
}

fn parse_typed<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, VnCoreError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| VnCoreError::InvalidArg("catalog JSON is not valid UTF-8"))?;
    serde_json::from_str::<T>(text)
        .map_err(|e| VnCoreError::Failure(format!("invalid catalog JSON: {e}")))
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

pub(super) fn select_itunes(
    bytes: &[u8],
    query: &CatalogQuery<'_>,
) -> Result<CatalogSelection, VnCoreError> {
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

pub(super) fn select_deezer(
    bytes: &[u8],
    query: &CatalogQuery<'_>,
) -> Result<CatalogSelection, VnCoreError> {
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

pub(super) fn select_netease(
    bytes: &[u8],
    query: &CatalogQuery<'_>,
) -> Result<CatalogSelection, VnCoreError> {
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

pub(super) fn select_kugou(
    bytes: &[u8],
    query: &CatalogQuery<'_>,
) -> Result<CatalogSelection, VnCoreError> {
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

pub(super) fn select_qq(
    bytes: &[u8],
    query: &CatalogQuery<'_>,
) -> Result<CatalogSelection, VnCoreError> {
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
