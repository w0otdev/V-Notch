//! Bounded JSON catalog candidate selector (`kind 0..=7`) and `YouTube` HTML key extractor.

#[path = "catalog_providers.rs"]
mod catalog_providers;
#[path = "catalog_spotify.rs"]
mod catalog_spotify;
#[path = "catalog_spotify_fields.rs"]
mod catalog_spotify_fields;

#[path = "catalog_model.rs"]
mod catalog_model;
#[path = "catalog_pathfinder.rs"]
mod catalog_pathfinder;
use crate::VnCoreError;

pub use catalog_model::{CatalogKind, CatalogQuery, CatalogSelection};
use catalog_pathfinder::select_relaxed_value;
use catalog_providers::{
    select_deezer, select_itunes, select_kugou, select_netease, select_qq, strip_utf8_bom,
};
use catalog_spotify::select_spotify_generic_stream;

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
