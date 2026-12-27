//! Pathfinder response traversal, artist matching, and cover selection.

use serde_json::Value;

use super::catalog_model::{CatalogKind, CatalogQuery, CatalogSelection, RelaxedAccumulator};
use crate::VnCoreError;
use crate::foundation::catalog_match::{
    normalize_for_loose_match, spotify_extract_track_id, spotify_match_normalized_score,
};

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

pub(super) fn select_relaxed_value(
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
        title_finder: memchr::memmem::Finder::new(expected_title.as_bytes()),
        artist_finder: memchr::memmem::Finder::new(expected_artist.as_bytes()),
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
