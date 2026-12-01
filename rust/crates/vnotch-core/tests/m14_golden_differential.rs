//! Differential integration tests validating `vnotch-core::setup` against all 4 M14 golden datasets.
#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use vnotch_core::VnCoreError;
use vnotch_core::seam::{FileEntryMeta, FileReparseInspector};
use vnotch_core::setup::cleanup::{
    plan_install_cleanup, remove_runtime_logs, remove_temp_installer_artifacts,
};
use vnotch_core::setup::cli::{is_setup_or_uninstall, is_silent_arg, parse_cli_summary};
use vnotch_core::setup::manifest::{
    parse_manifest_str, validate_manifest_entry_utf8, validate_manifest_entry_utf16,
};
use vnotch_core::setup::paths::{
    has_valid_full_path_segments, has_valid_full_path_segments_utf16, has_valid_input_syntax,
    has_valid_input_syntax_utf16, requires_admin_for_install_path, validate_directory,
};
use vnotch_core::setup::{APP_EXE_NAME, APP_NAME};

type TestResult = Result<(), Box<dyn std::error::Error>>;

struct StdMetaInspector;
impl FileReparseInspector for StdMetaInspector {
    fn inspect_entry(&self, path: &Path) -> Result<Option<FileEntryMeta>, VnCoreError> {
        match fs::symlink_metadata(path) {
            Ok(meta) => Ok(Some(FileEntryMeta {
                attributes: if meta.is_dir() { 0x10 } else { 0x80 },
                reparse_tag: 0,
            })),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(VnCoreError::Failure(err.to_string())),
        }
    }
}

fn temp_sandbox(tag: &str) -> Result<PathBuf, std::io::Error> {
    let dir = std::env::temp_dir().join(format!("vnotch-m14-gold-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn jstr<'a>(val: &'a Value, key: &str) -> Result<&'a str, String> {
    val[key].as_str().ok_or_else(|| format!("missing '{key}'"))
}

fn jarr<'a>(val: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    val[key]
        .as_array()
        .ok_or_else(|| format!("missing '{key}'"))
}

fn jbool(val: &Value, key: &str) -> Result<bool, String> {
    val[key].as_bool().ok_or_else(|| format!("missing '{key}'"))
}

#[test]
fn golden_cli_cases_match_100_percent() -> TestResult {
    let raw = include_str!("../../../../Tests/golden/m14-app-setup-uninstall/cli-cases.json");
    let doc: Value = serde_json::from_str(raw)?;
    for item in jarr(&doc, "isSetupOrUninstallCases")? {
        let args: Vec<&str> = jarr(item, "args")?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let proc_path = item["processPath"].as_str();
        let expected = jbool(item, "expected")?;
        assert_eq!(is_setup_or_uninstall(&args, proc_path), expected, "{item}");
        assert_eq!(
            parse_cli_summary(&args, proc_path).is_setup_or_uninstall(),
            expected
        );
    }
    for item in jarr(&doc, "silentFlagCases")? {
        assert_eq!(
            is_silent_arg(jstr(item, "arg")?),
            jbool(item, "expected")?,
            "{item}"
        );
    }
    Ok(())
}

#[test]
fn golden_manifest_entries_match_100_percent() -> TestResult {
    let raw = include_str!("../../../../Tests/golden/m14-app-setup-uninstall/manifest-cases.json");
    let doc: Value = serde_json::from_str(raw)?;
    for item in jarr(&doc, "nativeEntryCases")? {
        let rel_path = jstr(item, "relPath")?;
        let sha256 = jstr(item, "sha256")?;
        let expected = jbool(item, "expected")?;
        assert_eq!(validate_manifest_entry_utf8(rel_path, sha256), expected);
        let u16_path: Vec<u16> = rel_path.encode_utf16().collect();
        let u16_sha: Vec<u16> = sha256.encode_utf16().collect();
        assert_eq!(validate_manifest_entry_utf16(&u16_path, &u16_sha), expected);
    }
    Ok(())
}

#[test]
fn golden_manifest_documents_match_100_percent() -> TestResult {
    let raw = include_str!("../../../../Tests/golden/m14-app-setup-uninstall/manifest-cases.json");
    let doc: Value = serde_json::from_str(raw)?;
    for item in jarr(&doc, "manifestDocumentCases")? {
        let name = jstr(item, "name")?;
        let parsed = parse_manifest_str(jstr(item, "json")?);
        if jstr(item, "outcome")? == "valid" {
            let entries = parsed?;
            let expected_count = usize::try_from(item["expectedCount"].as_u64().unwrap_or(0))?;
            assert_eq!(entries.len(), expected_count, "case {name}");
            if name == "valid_v2" {
                assert_eq!(entries[0].path, "V-Notch.exe");
                assert_eq!(entries[1].path, "sub/app.dll");
            }
        } else {
            assert!(parsed.is_err(), "expected error for case {name}");
        }
    }
    Ok(())
}

#[test]
fn golden_install_path_syntax_and_segments_match_100_percent() -> TestResult {
    let raw = include_str!("../../../../Tests/golden/m14-app-setup-uninstall/install-paths.json");
    let doc: Value = serde_json::from_str(raw)?;
    for item in jarr(&doc, "inputSyntaxCases")? {
        let input = jstr(item, "input")?;
        let expected = jbool(item, "expected")?;
        assert_eq!(has_valid_input_syntax(input), expected, "{item}");
        let u16_in: Vec<u16> = input.encode_utf16().collect();
        assert_eq!(has_valid_input_syntax_utf16(&u16_in), expected, "{item}");
    }
    for item in jarr(&doc, "fullPathSegmentCases")? {
        let (full, root, expected) = (
            jstr(item, "fullPath")?,
            jstr(item, "root")?,
            jbool(item, "expected")?,
        );
        assert_eq!(has_valid_full_path_segments(full, root), expected, "{item}");
        let u16_full: Vec<u16> = full.encode_utf16().collect();
        let u16_root: Vec<u16> = root.encode_utf16().collect();
        assert_eq!(
            has_valid_full_path_segments_utf16(&u16_full, &u16_root),
            expected
        );
    }
    Ok(())
}

#[test]
fn golden_directory_validation_and_admin_cases_match_100_percent() -> TestResult {
    let raw = include_str!("../../../../Tests/golden/m14-app-setup-uninstall/install-paths.json");
    let doc: Value = serde_json::from_str(raw)?;
    let temp_root = temp_sandbox("paths")?;
    let temp_str = temp_root.to_string_lossy().into_owned();
    for item in jarr(&doc, "directoryValidationCases")? {
        let raw_path = jstr(item, "path")?.replace("{TEMP_ROOT}", &temp_str);
        let res = validate_directory(&raw_path, &StdMetaInspector, &|_| false);
        if jbool(item, "expectedValid")? {
            let suffix = jstr(item, "normalizedSuffix")?;
            assert_eq!(res?, temp_root.join(suffix).to_string_lossy());
        } else {
            assert!(res.is_err(), "expected failure for '{raw_path}'");
        }
    }
    verify_requires_admin_cases(jarr(&doc, "requiresAdminCases")?, &temp_root)?;
    let _ = fs::remove_dir_all(&temp_root);
    Ok(())
}

fn verify_requires_admin_cases(cases: &[Value], temp_root: &Path) -> TestResult {
    let protected = [
        r"C:\Windows",
        r"C:\Program Files",
        r"C:\Program Files (x86)",
        r"C:\ProgramData",
    ];
    for item in cases {
        let target = resolve_admin_target(item, temp_root)?;
        assert_eq!(
            requires_admin_for_install_path(&target, &protected),
            jbool(item, "expected")?,
            "{item}"
        );
    }
    Ok(())
}

fn resolve_admin_target(item: &Value, temp_root: &Path) -> Result<String, String> {
    let (kind, value) = (jstr(item, "kind")?, jstr(item, "value")?);
    match kind {
        "driveRoot" => Ok(value.to_owned()),
        "tempSubdir" => Ok(temp_root.join(value).to_string_lossy().into_owned()),
        "specialFolder" => {
            let sub = item["subPath"].as_str().unwrap_or("");
            let base = match value {
                "Windows" => r"C:\Windows",
                "ProgramFiles" => r"C:\Program Files",
                "ProgramFilesX86" => r"C:\Program Files (x86)",
                "CommonApplicationData" => r"C:\ProgramData",
                "LocalApplicationData" => r"C:\Users\Test\AppData\Local",
                other => return Err(format!("unknown folder {other}")),
            };
            Ok(if sub.is_empty() {
                base.to_owned()
            } else {
                format!("{base}\\{sub}")
            })
        }
        other => Err(format!("unknown kind {other}")),
    }
}

#[test]
fn golden_runtime_logs_and_plans_match_100_percent() -> TestResult {
    let raw = include_str!("../../../../Tests/golden/m14-app-setup-uninstall/cleanup-cases.json");
    let doc: Value = serde_json::from_str(raw)?;
    let sandbox = temp_sandbox("logs")?;
    let log_dir = sandbox.join("logs");
    fs::create_dir_all(&log_dir)?;
    for item in jarr(&doc, "runtimeLogCases")? {
        let p = log_dir.join(jstr(item, "relativePath")?);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&p, b"log")?;
    }
    remove_runtime_logs(&log_dir, &StdMetaInspector, &|_| false)?;
    for item in jarr(&doc, "runtimeLogCases")? {
        let exists = log_dir.join(jstr(item, "relativePath")?).exists();
        assert_eq!(!jbool(item, "shouldBeDeleted")?, exists, "{item}");
    }
    for item in jarr(&doc, "startInfoCommandCases")? {
        let dir = sandbox.join("plans").join(jstr(item, "folderName")?);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join(APP_EXE_NAME), b"exe")?;
        let plan = plan_install_cleanup(&dir, None, &StdMetaInspector, &|_| false)?;
        assert_eq!(plan.install_dir, dir);
    }
    let _ = fs::remove_dir_all(&sandbox);
    Ok(())
}

#[test]
fn golden_temp_artifacts_match_100_percent() -> TestResult {
    let raw = include_str!("../../../../Tests/golden/m14-app-setup-uninstall/cleanup-cases.json");
    let doc: Value = serde_json::from_str(raw)?;
    let temp_dir = temp_sandbox("temp")?;
    let vnotch_sub = temp_dir.join(APP_NAME);
    fs::create_dir_all(&vnotch_sub)?;
    for item in jarr(&doc["tempArtifactCases"], "rootFiles")? {
        fs::write(temp_dir.join(jstr(item, "name")?), b"stub")?;
    }
    for item in jarr(&doc["tempArtifactCases"], "vnotchSubdirs")? {
        let sub = vnotch_sub.join(jstr(item, "name")?);
        fs::create_dir_all(&sub)?;
        fs::write(sub.join("payload.bin"), b"data")?;
    }
    for item in jarr(&doc["tempArtifactCases"], "vnotchRootFiles")? {
        fs::write(vnotch_sub.join(jstr(item, "name")?), b"keep")?;
    }
    remove_temp_installer_artifacts(&temp_dir, &StdMetaInspector)?;
    for item in jarr(&doc["tempArtifactCases"], "rootFiles")? {
        assert_eq!(
            !jbool(item, "shouldBeDeleted")?,
            temp_dir.join(jstr(item, "name")?).exists()
        );
    }
    for item in jarr(&doc["tempArtifactCases"], "vnotchSubdirs")? {
        assert_eq!(
            !jbool(item, "shouldBeDeleted")?,
            vnotch_sub.join(jstr(item, "name")?).exists()
        );
    }
    for item in jarr(&doc["tempArtifactCases"], "vnotchRootFiles")? {
        assert!(vnotch_sub.join(jstr(item, "name")?).exists());
    }
    let _ = fs::remove_dir_all(&temp_dir);
    Ok(())
}
