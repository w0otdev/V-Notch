//! Differential integration tests validating `vnotch-core` M03 modules against all 6 golden datasets.
#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use serde_json::{Map, Value};
use vnotch_core::error::VnCoreError;
use vnotch_core::seam::SecretProtector;
use vnotch_core::settings::base64::decode_base64;
use vnotch_core::settings::{
    CURRENT_SETTINGS_VERSION, DefaultUnicodeNormalizer, NormalizedRow, evaluate_batch,
    is_generated_backup_name, migrate_json_str, normalize, normalize_row, score_row,
};
use vnotch_core::updater::{
    ChangelogMergeRequest, ChangelogMergeState, ManifestVerifyContext, ManifestVerifyInput,
    ReleaseAsset, SELF_CONTAINED_SETUP_NAME, compare_versions, parse_atom_feed,
    parse_atom_releases, parse_github_releases_json, select_release_assets, verify_signed_manifest,
};

struct XorProtector;

impl SecretProtector for XorProtector {
    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
        Ok(plaintext.iter().map(|b| b ^ 0xA5).collect())
    }

    fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
        Ok(ciphertext.iter().map(|b| b ^ 0xA5).collect())
    }
}

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn jstr<'a>(val: &'a Value, key: &str) -> Result<&'a str, String> {
    val[key]
        .as_str()
        .ok_or_else(|| format!("missing string key '{key}'"))
}

fn jarr<'a>(val: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    val[key]
        .as_array()
        .ok_or_else(|| format!("missing array key '{key}'"))
}

#[test]
fn golden_backup_filename_patterns() -> TestResult {
    let raw = include_str!(
        "../../../../Tests/golden/m03-settings-perf-update/backup-filename-patterns.json"
    );
    let doc: Value = serde_json::from_str(raw)?;
    for name in jarr(&doc, "valid")? {
        let s = name.as_str().ok_or("non-string valid pattern")?;
        assert!(is_generated_backup_name(s), "expected valid: {s}");
    }
    for name in jarr(&doc, "invalid")? {
        let s = name.as_str().ok_or("non-string invalid pattern")?;
        assert!(!is_generated_backup_name(s), "expected invalid: {s}");
    }
    Ok(())
}

#[test]
fn golden_legacy_settings_v0_to_v14() -> TestResult {
    let raw = include_str!(
        "../../../../Tests/golden/m03-settings-perf-update/legacy-settings-v0-to-v14.json"
    );
    let doc: Value = serde_json::from_str(raw)?;
    assert_eq!(
        doc["schemaCurrentVersion"].as_i64(),
        Some(i64::from(CURRENT_SETTINGS_VERSION))
    );
    for case in jarr(&doc, "cases")? {
        assert_legacy_case(case)?;
    }
    Ok(())
}

fn assert_legacy_case(case: &Value) -> TestResult {
    let name = jstr(case, "name")?;
    let input_str = serde_json::to_string(&case["input"])?;
    let outcome = migrate_json_str(&input_str, &XorProtector)?;
    let exp = case["expected"].as_object().ok_or("missing expected obj")?;
    let exp_ver = exp["SettingsVersion"]
        .as_i64()
        .and_then(|v| i32::try_from(v).ok())
        .ok_or("missing SettingsVersion")?;
    assert_eq!(outcome.settings.settings_version, exp_ver, "{name}");
    assert_eq!(Some(outcome.migrated), exp["Migrated"].as_bool(), "{name}");
    let serialized = serde_json::to_value(&outcome.settings)?;
    let actual_obj = serialized.as_object().ok_or("serialized not object")?;
    assert_expected_fields(name, exp, actual_obj, &outcome.settings.extension_data);
    Ok(())
}

fn assert_expected_fields(
    name: &str,
    exp: &Map<String, Value>,
    actual: &Map<String, Value>,
    extension_data: &BTreeMap<String, Value>,
) {
    for (k, v) in exp {
        match k.as_str() {
            "Migrated" | "SettingsVersion" => {}
            "HasPaxSenixExtensionRemoved" if v.as_bool() == Some(true) => {
                assert!(!extension_data.contains_key("PaxSenixApiKey"), "{name}");
            }
            "PreservesUnknownExtensionData" if v.as_bool() == Some(true) => {
                assert!(extension_data.contains_key("FutureFlag"), "{name}");
            }
            key => assert_eq!(actual.get(key), Some(v), "case {name} mismatch on {key}"),
        }
    }
}

#[test]
fn golden_search_queries() -> TestResult {
    let raw = include_str!("../../../../Tests/golden/m03-settings-perf-update/search-queries.json");
    let doc: Value = serde_json::from_str(raw)?;
    let norm = DefaultUnicodeNormalizer;
    for case in jarr(&doc, "normalizationCases")? {
        let input = jstr(case, "input")?;
        let expected = jstr(case, "expected")?;
        assert_eq!(normalize(input, Some(&norm)), expected, "input={input}");
    }
    for case in jarr(&doc, "matchCases")? {
        assert_search_match_case(case, norm)?;
    }
    assert_search_batch_order(&doc["batchOrderCase"], norm)
}

fn assert_search_match_case(case: &Value, norm: DefaultUnicodeNormalizer) -> TestResult {
    let (arena, span) = normalize_row(
        jstr(case, "title")?,
        jstr(case, "content")?,
        jstr(case, "section")?,
        Some(&norm),
    );
    let row = NormalizedRow {
        title: &arena[span.title_offset..][..span.title_len],
        content: &arena[span.content_offset..][..span.content_len],
        combined: &arena[span.combined_offset..][..span.combined_len],
    };
    let nq = normalize(jstr(case, "query")?, Some(&norm));
    let allow_fuzzy = case["allowFuzzy"].as_bool().ok_or("missing allowFuzzy")?;
    let matched = score_row(row, &nq, allow_fuzzy) > 0;
    assert_eq!(
        Some(matched),
        case["expectedMatch"].as_bool(),
        "case={}",
        case["name"]
    );
    Ok(())
}

fn assert_search_batch_order(batch: &Value, norm: DefaultUnicodeNormalizer) -> TestResult {
    let mut arena = String::new();
    let mut spans = Vec::new();
    for r in jarr(batch, "rows")? {
        let (row_arena, mut span) = normalize_row(
            jstr(r, "title")?,
            jstr(r, "content")?,
            jstr(r, "section")?,
            Some(&norm),
        );
        let base = arena.len();
        arena.push_str(&row_arena);
        span.title_offset += base;
        span.content_offset += base;
        span.combined_offset += base;
        spans.push(span);
    }
    let out = evaluate_batch(&arena, &spans, jstr(batch, "query")?, Some(&norm));
    let actual: Vec<usize> = out.matches.iter().map(|m| m.row_index).collect();
    let expected: Vec<usize> = jarr(batch, "expectedRowIndices")?
        .iter()
        .filter_map(|v| v.as_u64().and_then(|n| usize::try_from(n).ok()))
        .collect();
    assert_eq!(actual, expected);
    Ok(())
}

#[test]
fn golden_release_feed_atom() -> TestResult {
    let bytes =
        include_bytes!("../../../../Tests/golden/m03-settings-perf-update/release-feed-atom.xml");
    let entries = parse_atom_feed(bytes)?;
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].tag_name, "v99.5.0-beta.2");
    assert_eq!(entries[1].tag_name, "v99.4.0");
    assert_eq!(entries[2].tag_name, "v99.3.0");

    let releases = parse_atom_releases(bytes)?;
    assert!(compare_versions(&releases[0].version, "99.3.5") > 0 && releases[0].is_prerelease);
    assert!(compare_versions(&releases[1].version, "99.3.5") > 0 && !releases[1].is_prerelease);
    assert!(compare_versions(&releases[2].version, "99.3.5") < 0);
    assert_atom_html_notes(&releases[1].release_notes);

    let mut state = ChangelogMergeState::new();
    let snap = state.merge_page(&ChangelogMergeRequest {
        releases,
        has_more: false,
        page_number: 1,
        current_version: "99.3.0".to_owned(),
        current_installed_text: "Installed".to_owned(),
    });
    assert!(
        snap.entries
            .iter()
            .any(|e| e.label == "v99.4.0" && e.is_latest)
    );
    assert!(
        snap.entries
            .iter()
            .any(|e| e.label == "v99.3.0" && e.is_current)
    );
    Ok(())
}

fn assert_atom_html_notes(notes: &str) {
    assert!(!notes.contains("alert(1)"));
    assert!(notes.contains("[x] Signed manifest check"));
    assert!(notes.contains("[ ] Pending item"));
    assert!(notes.contains(r#"Line 1&Line 2 "quoted" \ slash"#));
}

#[test]
fn golden_release_feed_api() -> TestResult {
    let bytes =
        include_bytes!("../../../../Tests/golden/m03-settings-perf-update/release-feed-api.json");
    let releases = parse_github_releases_json(bytes)?;
    assert_eq!(releases.len(), 3);
    assert_eq!(releases[0].release_tag, "v99.5.0-beta.2");
    assert_eq!(releases[1].release_tag, "v99.4.0");
    assert!(releases[1].release_notes.contains("Improved stability"));

    let raw_arr: Vec<Value> = serde_json::from_slice(bytes)?;
    let v994_assets: Vec<ReleaseAsset> = serde_json::from_value(raw_arr[2]["assets"].clone())?;
    let (installer, checksum) = select_release_assets(&v994_assets);
    assert_eq!(
        installer.as_ref().map(|a| a.name.as_str()),
        Some(SELF_CONTAINED_SETUP_NAME)
    );
    assert_eq!(
        checksum.as_ref().map(|a| a.name.as_str()),
        Some("V-Notch-Setup-SelfContained.exe.sha256")
    );
    Ok(())
}

#[test]
fn golden_signed_manifest_vector() -> TestResult {
    let raw = include_str!(
        "../../../../Tests/golden/m03-settings-perf-update/signed-manifest-vector.json"
    );
    let doc: Value = serde_json::from_str(raw)?;
    let payload = jstr(&doc, "manifestJson")?.as_bytes();
    let sig = decode_base64(jstr(&doc, "signatureBase64")?)?;
    let input = ManifestVerifyInput {
        payload,
        signature: &sig,
        public_key_pem: jstr(&doc, "publicKeyPem")?,
    };
    let expected_version = jstr(&doc, "expectedVersion")?;
    let expected_installer = jstr(&doc, "expectedInstaller")?;
    let manifest = verify_signed_manifest(
        input,
        ManifestVerifyContext {
            expected_version,
            expected_installer,
            current_version: jstr(&doc, "currentVersion")?,
        },
    )?;
    assert_eq!(
        (manifest.version.as_str(), manifest.size),
        ("99.4.0", 1_048_576)
    );
    let err = verify_signed_manifest(
        input,
        ManifestVerifyContext {
            expected_version,
            expected_installer,
            current_version: "99.4.0",
        },
    );
    assert!(matches!(err, Err(VnCoreError::InvalidArg(_))));
    Ok(())
}
