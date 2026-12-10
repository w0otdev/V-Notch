//! Captured pre-refactor catalog behavior, including complete selections and errors.

use std::fs;
use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{Value, json};
use vnotch_core::VnCoreError;
use vnotch_core::foundation::catalog::{
    CatalogKind, CatalogQuery, MAX_CATALOG_JSON_BYTES, catalog_select,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogCase {
    name: String,
    kind: i32,
    title: String,
    artist: String,
    album: String,
    milliseconds: i64,
    context_json: String,
    context_id: i64,
    json: String,
    expected: Value,
}

#[test]
fn catalog_matches_captured_selections_and_errors() -> Result<(), Box<dyn std::error::Error>> {
    assert_captured_cases("catalog-characterization.json", 188)
}

#[test]
fn pathfinder_matches_captured_selections_and_errors() -> Result<(), Box<dyn std::error::Error>> {
    assert_captured_cases("pathfinder-characterization.json", 40)
}

fn assert_captured_cases(file: &str, count: usize) -> Result<(), Box<dyn std::error::Error>> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../Tests/golden/m01-foundation")
        .join(file);
    let cases: Vec<CatalogCase> = serde_json::from_slice(&fs::read(path)?)?;
    assert_eq!(cases.len(), count);
    for case in cases {
        let query = CatalogQuery {
            title: &case.title,
            artist: &case.artist,
            album: &case.album,
            target_ms: case.milliseconds,
            context_bytes: case.context_json.as_bytes(),
            context_id: case.context_id,
        };
        let result = catalog_select(
            case.json.as_bytes(),
            CatalogKind::try_from(case.kind)?,
            &query,
        );
        let actual = match result {
            Ok(selection) => json!({"ok": selection}),
            Err(error) => json!({"error": error.to_string()}),
        };
        assert_eq!(actual, case.expected, "{}", case.name);
    }
    Ok(())
}

#[test]
fn catalog_enforces_payload_limits_before_decoding() {
    let oversized = vec![b' '; MAX_CATALOG_JSON_BYTES + 1];
    for kind in 0..8 {
        let kind = CatalogKind::try_from(kind).unwrap();
        for bytes in [&[][..], oversized.as_slice()] {
            assert!(matches!(
                catalog_select(bytes, kind, &CatalogQuery::default()),
                Err(VnCoreError::InvalidArg(
                    "catalog JSON empty or exceeds 2 MiB"
                ))
            ));
        }
        assert!(matches!(
            catalog_select(&[0xff], kind, &CatalogQuery::default()),
            Err(VnCoreError::InvalidArg("catalog JSON is not valid UTF-8"))
        ));
        let query = CatalogQuery {
            context_bytes: &oversized,
            ..CatalogQuery::default()
        };
        assert!(matches!(
            catalog_select(&[0xff], kind, &query),
            Err(VnCoreError::InvalidArg("context JSON exceeds 2 MiB"))
        ));
    }
}

#[test]
fn catalog_accepts_the_exact_payload_limit_for_every_schema() {
    let mut payload = vec![b' '; MAX_CATALOG_JSON_BYTES];
    payload[..2].copy_from_slice(b"{}");
    for kind in 0..8 {
        let kind = CatalogKind::try_from(kind).unwrap();
        let query = CatalogQuery::default();
        assert_eq!(
            catalog_select(&payload, kind, &query).unwrap(),
            catalog_select(b"{}", kind, &query).unwrap()
        );
    }
}

#[test]
fn catalog_kind_numbers_and_serialized_names_remain_stable() {
    let names = [
        "SpotifyGeneric",
        "SpotifyPathfinderId",
        "ItunesArtists",
        "NetEaseId",
        "KugouKey",
        "QqSongMid",
        "DeezerArtists",
        "SpotifyPathfinderDisplay",
    ];
    for (number, name) in (0..8).zip(names) {
        let kind = CatalogKind::try_from(number).unwrap();
        assert_eq!(kind as i32, number);
        assert_eq!(serde_json::to_value(kind).unwrap(), json!(name));
    }
    for number in [i32::MIN, -1, 8, i32::MAX] {
        assert!(matches!(
            CatalogKind::try_from(number),
            Err(VnCoreError::InvalidArg("unknown CatalogKind"))
        ));
    }
}
