//! Differential tests verifying bit-for-bit parity against all 4 M02 golden datasets.

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use serde::Deserialize;
use vnotch_core::i18n::{
    LocaleService, is_rtl_culture, merge_locale_json, resolve_default_culture,
    resolve_flow_direction,
};
use vnotch_core::security::paths::{
    is_blocked_reparse_tag, local_path_is_unc, local_path_is_unc_cpp_compat, paths_overlap,
};
use vnotch_core::security::scrubber::scrub;
use vnotch_core::security::version::{
    AssemblyVersionInput, compare_versions, resolve_app_version, try_parse_release_version,
};

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
        .join("Tests")
        .join("golden")
        .join("m02-security-i18n-log")
}

#[derive(Deserialize)]
struct ScrubberDataset {
    cases: Vec<ScrubberCase>,
    unchanged: Vec<String>,
}

#[derive(Deserialize)]
struct ScrubberCase {
    name: String,
    input: String,
    expected: String,
    secrets: Vec<String>,
}

#[derive(Deserialize)]
struct PathUncDataset {
    #[serde(rename = "uncCases")]
    unc: Vec<UncCase>,
    #[serde(rename = "overlapCases")]
    overlap: Vec<OverlapCase>,
    #[serde(rename = "reparseTagCases")]
    reparse_tag: Vec<ReparseTagCase>,
}

#[derive(Deserialize)]
struct UncCase {
    input: Option<String>,
    #[serde(rename = "isUnc")]
    is_unc: bool,
}

#[derive(Deserialize)]
struct OverlapCase {
    first: String,
    second: String,
    overlaps: bool,
}

#[derive(Deserialize)]
struct ReparseTagCase {
    #[serde(rename = "tagHex")]
    tag_hex: String,
    #[serde(rename = "isBlocked")]
    is_blocked: bool,
}

#[derive(Deserialize)]
struct VersionDataset {
    #[serde(rename = "resolveCases")]
    resolve: Vec<ResolveCase>,
    #[serde(rename = "compareCases")]
    compare: Vec<CompareCase>,
    #[serde(rename = "parseCases")]
    parse: Vec<ParseCase>,
}

#[derive(Deserialize)]
struct ResolveCase {
    #[serde(rename = "hasVersion")]
    has_version: bool,
    major: i32,
    minor: i32,
    build: i32,
    revision: i32,
    informational: Option<String>,
    expected: String,
}

#[derive(Deserialize)]
struct CompareCase {
    left: String,
    right: String,
    expected: i32,
}

#[derive(Deserialize)]
struct ParseCase {
    input: String,
    valid: bool,
    version: Option<String>,
    prerelease: Vec<String>,
}

#[derive(Deserialize)]
struct LocaleDataset {
    cultures: Vec<CultureCase>,
    #[serde(rename = "fallbackCases")]
    fallback_cases: Vec<FallbackCase>,
    #[serde(rename = "mergeCases")]
    merge_cases: Vec<MergeCase>,
}

#[derive(Deserialize)]
struct CultureCase {
    language: String,
    #[serde(rename = "expectedCulture")]
    expected_culture: String,
    #[serde(rename = "isRtl")]
    is_rtl: bool,
}

#[derive(Deserialize)]
struct FallbackCase {
    #[serde(rename = "requestedLanguage")]
    requested_language: String,
    #[serde(rename = "expectedLanguage")]
    expected_language: String,
    key: String,
    #[serde(rename = "expectedValue")]
    expected_value: String,
}

#[derive(Deserialize)]
struct MergeCase {
    name: String,
    initial: HashMap<String, String>,
    json: String,
    expected: HashMap<String, String>,
}

#[test]
fn golden_scrubber_cases_match_bit_for_bit() -> Result<(), Box<dyn std::error::Error>> {
    let raw = fs::read_to_string(golden_dir().join("scrubber-cases.json"))?;
    let dataset: ScrubberDataset = serde_json::from_str(&raw)?;

    for case in dataset.cases {
        let actual = scrub(&case.input);
        assert_eq!(actual.as_ref(), case.expected, "case={}", case.name);
        assert_eq!(
            scrub(actual.as_ref()).as_ref(),
            actual.as_ref(),
            "idempotence case={}",
            case.name
        );
        for secret in case.secrets {
            assert!(
                !actual.contains(&secret),
                "case={} leaked secret={secret}",
                case.name
            );
        }
    }

    for benign in dataset.unchanged {
        let actual = scrub(&benign);
        assert!(
            matches!(actual, Cow::Borrowed(_)),
            "expected zero-alloc Cow::Borrowed for benign input {benign:?}"
        );
        assert_eq!(actual.as_ref(), benign);
    }
    Ok(())
}

#[test]
fn golden_path_unc_overlap_and_reparse_cases_match_bit_for_bit()
-> Result<(), Box<dyn std::error::Error>> {
    let raw = fs::read_to_string(golden_dir().join("path-unc-cases.json"))?;
    let dataset: PathUncDataset = serde_json::from_str(&raw)?;
    assert_unc_cases(&dataset.unc);
    for case in dataset.overlap {
        assert_eq!(paths_overlap(&case.first, &case.second), case.overlaps);
    }
    for case in dataset.reparse_tag {
        let tag = u32::from_str_radix(case.tag_hex.trim_start_matches("0x"), 16)?;
        assert_eq!(is_blocked_reparse_tag(tag), case.is_blocked);
    }
    Ok(())
}

fn assert_unc_cases(cases: &[UncCase]) {
    for case in cases {
        let input = case.input.as_deref().unwrap_or("");
        assert_eq!(
            local_path_is_unc(input),
            case.is_unc,
            "coarse UNC {input:?}"
        );
        let expected_cpp = if input
            .trim()
            .to_ascii_lowercase()
            .starts_with("file://localhost/")
        {
            false
        } else {
            case.is_unc
        };
        assert_eq!(
            local_path_is_unc_cpp_compat(input),
            expected_cpp,
            "cpp UNC {input:?}"
        );
    }
}

#[test]
fn golden_version_resolve_compare_and_parse_match_bit_for_bit()
-> Result<(), Box<dyn std::error::Error>> {
    let raw = fs::read_to_string(golden_dir().join("version-cases.json"))?;
    let dataset: VersionDataset = serde_json::from_str(&raw)?;

    for case in dataset.resolve {
        let actual = resolve_app_version(
            &AssemblyVersionInput {
                has_version: case.has_version,
                major: case.major,
                minor: case.minor,
                build: case.build,
                revision: case.revision,
            },
            case.informational.as_deref(),
        );
        assert_eq!(actual, case.expected);
    }

    for case in dataset.compare {
        assert_eq!(
            compare_versions(&case.left, &case.right),
            case.expected,
            "compare {:?} vs {:?}",
            case.left,
            case.right
        );
    }

    for case in dataset.parse {
        let parsed = try_parse_release_version(&case.input);
        assert_eq!(parsed.is_some(), case.valid, "parse {:?}", case.input);
        if let Some(ver) = parsed {
            let formatted = format!("{}.{}.{}.{}", ver.major, ver.minor, ver.build, ver.revision);
            assert_eq!(Some(formatted), case.version);
            assert_eq!(ver.prerelease, case.prerelease);
        }
    }
    Ok(())
}

#[test]
fn golden_locale_cultures_fallback_and_merge_match_bit_for_bit()
-> Result<(), Box<dyn std::error::Error>> {
    let raw = fs::read_to_string(golden_dir().join("locale-fallback-cases.json"))?;
    let dataset: LocaleDataset = serde_json::from_str(&raw)?;

    let service = LocaleService::new(&[]);
    assert!(service.available_languages().len() >= 17);

    for case in dataset.cultures {
        let culture = service.set_language(&case.language);
        assert_eq!(service.current_language(), case.language);
        assert_eq!(culture, case.expected_culture);
        assert_eq!(
            resolve_default_culture(&case.language),
            case.expected_culture
        );
        assert_eq!(is_rtl_culture(&culture), case.is_rtl);
        assert_eq!(
            resolve_flow_direction(is_rtl_culture(&culture)),
            i32::from(case.is_rtl)
        );
    }

    for case in dataset.fallback_cases {
        let _ = service.set_language(&case.requested_language);
        assert_eq!(service.current_language(), case.expected_language);
        assert_eq!(service.get(&case.key), case.expected_value);
    }

    for case in dataset.merge_cases {
        let mut target = case.initial;
        let mut utf8_with_bom = vec![0xEF, 0xBB, 0xBF];
        utf8_with_bom.extend_from_slice(case.json.as_bytes());
        merge_locale_json(&mut target, &utf8_with_bom)?;
        assert_eq!(target, case.expected, "merge case={}", case.name);
    }
    Ok(())
}
