//! Criterion benchmarks for M14 App Bootstrap, Setup, and Uninstall (`vnotch-core::setup` and `vnotch_rust`).
#![forbid(unsafe_code)]
#![allow(
    missing_docs,
    reason = "criterion_group! macro generates an undocumented pub fn benches()"
)]

use std::fs;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::ptr::null;

use criterion::measurement::WallTime;
use criterion::{BenchmarkGroup, Criterion, criterion_group, criterion_main};
use serde_json::Value;
use vnotch_core::VnCoreError;
use vnotch_core::seam::{FileEntryMeta, FileReparseInspector};
use vnotch_core::setup::APP_EXE_NAME;
use vnotch_core::setup::cleanup::plan_install_cleanup;
use vnotch_core::setup::cli::{is_silent_arg, parse_cli_summary};
use vnotch_core::setup::manifest::{
    InstallManifest, InstalledFile, parse_manifest_str, validate_manifest_entry_utf8,
};
use vnotch_rust::{VnSessionInitPod, vn_session_create, vn_session_destroy};

const VALID_SHA256: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

struct BenchFsInspector;
impl FileReparseInspector for BenchFsInspector {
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

fn build_2k_manifest_json() -> String {
    let files: Vec<InstalledFile> = (0..2_000)
        .map(|i| InstalledFile {
            path: format!("modules/mod-{i:04}.dll"),
            sha256: VALID_SHA256.to_owned(),
        })
        .collect();
    serde_json::to_string(&InstallManifest { version: 2, files }).unwrap_or_default()
}

fn setup_cleanup_sandbox() -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("vnotch-bench-m14-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let install_dir = root.join("install");
    let temp_dir = root.join("temp");
    let mods_dir = install_dir.join("modules");
    let vnotch_temp = temp_dir.join("V-Notch");
    let _ = fs::create_dir_all(&mods_dir);
    let _ = fs::create_dir_all(&vnotch_temp);
    let _ = fs::write(install_dir.join(APP_EXE_NAME), b"exe");
    let _ = fs::write(install_dir.join("vnotch-debug.log"), b"log");
    let _ = fs::write(install_dir.join("vnotch-crash.log.1"), b"crash");
    let _ = fs::write(
        install_dir.join("installed-files.json"),
        build_2k_manifest_json(),
    );
    let _ = fs::create_dir_all(vnotch_temp.join("keep.recovery"));
    let _ = fs::create_dir_all(vnotch_temp.join("stale-staging"));
    (install_dir, temp_dir)
}

type CliCaseList = (Vec<(Vec<String>, Option<String>)>, Vec<String>);

fn load_cli_cases() -> CliCaseList {
    let raw = include_str!("../../../../Tests/golden/m14-app-setup-uninstall/cli-cases.json");
    let doc: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
    let route_cases = doc["isSetupOrUninstallCases"]
        .as_array()
        .map_or_default(|arr| {
            arr.iter()
                .map(|item| {
                    let args = item["args"].as_array().map_or_default(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(str::to_owned))
                            .collect()
                    });
                    (args, item["processPath"].as_str().map(str::to_owned))
                })
                .collect()
        });
    let silent_cases = doc["silentFlagCases"].as_array().map_or_default(|arr| {
        arr.iter()
            .filter_map(|v| v["arg"].as_str().map(str::to_owned))
            .collect()
    });
    (route_cases, silent_cases)
}

fn m14_cli_parsing(c: &mut Criterion) {
    let (route_cases, silent_cases) = load_cli_cases();
    let mut group = c.benchmark_group("m14_cli_parsing");
    group.bench_function("cli_parse_golden", |b| {
        b.iter(|| {
            let mut count = 0usize;
            for (args, proc_path) in &route_cases {
                let s = parse_cli_summary(black_box(args), black_box(proc_path.as_deref()));
                count += usize::from(s.is_setup_or_uninstall());
            }
            for arg in &silent_cases {
                count += usize::from(is_silent_arg(black_box(arg)));
            }
            black_box(count)
        });
    });
    group.finish();
}

fn bench_manifest_entry_cases(group: &mut BenchmarkGroup<'_, WallTime>) {
    let deep_seg = "a".repeat(128);
    let deep_valid = format!(
        "{}/payload.dll",
        std::iter::repeat_n(deep_seg.as_str(), 64)
            .collect::<Vec<_>>()
            .join("/")
    );
    group.bench_function("manifest_validate_entry_short", |b| {
        b.iter(|| {
            black_box(validate_manifest_entry_utf8(
                black_box("V-Notch.exe"),
                black_box(VALID_SHA256),
            ))
        });
    });
    group.bench_function("manifest_validate_entry_64seg", |b| {
        b.iter(|| {
            black_box(validate_manifest_entry_utf8(
                black_box(&deep_valid),
                black_box(VALID_SHA256),
            ))
        });
    });
    group.bench_function("manifest_validate_entry_invalid_traversal", |b| {
        b.iter(|| {
            black_box(validate_manifest_entry_utf8(
                black_box("sub/../outside.dll"),
                black_box(VALID_SHA256),
            ))
        });
    });
}

fn m14_path_and_manifest(c: &mut Criterion) {
    let manifest_2k = build_2k_manifest_json();
    let mut group = c.benchmark_group("m14_path_and_manifest");
    bench_manifest_entry_cases(&mut group);
    group.bench_function("manifest_parse_2k", |b| {
        b.iter(|| black_box(parse_manifest_str(black_box(&manifest_2k))));
    });
    group.finish();
}

fn m14_cleanup_plan(c: &mut Criterion) {
    let (install_dir, temp_dir) = setup_cleanup_sandbox();
    let mut group = c.benchmark_group("m14_cleanup_plan");
    group.bench_function("cleanup_plan_2k", |b| {
        b.iter(|| {
            black_box(plan_install_cleanup(
                black_box(&install_dir),
                black_box(Some(&temp_dir)),
                &BenchFsInspector,
                &|_| false,
            ))
        });
    });
    group.finish();
    if let Some(root) = install_dir.parent() {
        let _ = fs::remove_dir_all(root);
    }
}

fn m14_session_lifecycle(c: &mut Criterion) {
    let mut group = c.benchmark_group("m14_session_lifecycle");
    group.bench_function("app_session_cold_init", |b| {
        let init = VnSessionInitPod {
            notify_hwnd: 0,
            wake_msg: 0,
            reserved: 0,
        };
        b.iter(|| {
            let mut session = 0i64;
            let rc_create = vn_session_create(&raw const init, null(), 0, &raw mut session);
            assert_eq!(rc_create, 0);
            let rc_destroy = vn_session_destroy(session);
            assert_eq!(rc_destroy, 0);
            black_box(session)
        });
    });
    group.finish();
}

criterion_group!(
    benches,
    m14_cli_parsing,
    m14_path_and_manifest,
    m14_cleanup_plan,
    m14_session_lifecycle
);
criterion_main!(benches);
