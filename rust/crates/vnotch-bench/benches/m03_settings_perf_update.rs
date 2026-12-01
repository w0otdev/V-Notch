//! Criterion microbenchmarks for M03 Settings, Perf, and Updater (`vnotch-core`).
#![forbid(unsafe_code)]
#![allow(
    missing_docs,
    reason = "criterion_group! macro generates an undocumented pub fn benches()"
)]

use std::hint::black_box;
use std::io::Cursor;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use serde_json::Value;
use vnotch_core::error::VnCoreError;
use vnotch_core::perf::{
    PERF_PRESET_BALANCED, PERF_SELECTION_CUSTOM, PerfHealthLevel, PerfMonitorCore, PerfSampleInput,
    PerfSnapshot, PerfTimestamp, RuntimeLogInput, SelectionMatchFlags, apply_preset,
    decide_selection, match_preset,
};
use vnotch_core::seam::SecretProtector;
use vnotch_core::settings::base64::decode_base64;
use vnotch_core::settings::{
    DefaultUnicodeNormalizer, NotchSettings, SearchRowSpan, evaluate_batch, migrate_json_str,
    normalize_row, normalize_settings,
};
use vnotch_core::updater::{
    ManifestVerifyContext, ManifestVerifyInput, compute_sha256_hex, parse_atom_releases,
    parse_github_releases_json, verify_signed_manifest,
};

struct BenchProtector;

impl SecretProtector for BenchProtector {
    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
        Ok(plaintext.iter().map(|b| b ^ 0xA5).collect())
    }

    fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
        Ok(ciphertext.iter().map(|b| b ^ 0xA5).collect())
    }
}

fn bench_settings_value_equals_and_normalize(c: &mut Criterion) {
    let mut group = c.benchmark_group("settings_value_equals_and_normalize");
    let mut a = NotchSettings::default();
    a.extension_data
        .insert("FutureKey".to_owned(), Value::String("abc".to_owned()));
    let mut b = a.clone_clean();
    b.debug_window_x = Some(f64::NAN);
    let mut c_eq = a.clone_clean();
    c_eq.liquid_glass.blur_amount = 24.000_01;

    group.bench_function("value_equals_equal", |bencher| {
        bencher.iter(|| black_box(black_box(&a).value_equals(black_box(&c_eq))));
    });
    group.bench_function("value_equals_nan_diverge", |bencher| {
        bencher.iter(|| black_box(black_box(&a).value_equals(black_box(&b))));
    });
    group.bench_function("normalize_settings", |bencher| {
        bencher.iter(|| {
            let mut copy = a.clone_clean();
            copy.width = 9999;
            "  Ho Chi Minh  ".clone_into(&mut copy.manual_city);
            black_box(normalize_settings(black_box(&mut copy)));
        });
    });
    group.finish();
}

fn bench_settings_migrate_v0_to_v15(c: &mut Criterion) {
    let raw = include_str!(
        "../../../../Tests/golden/m03-settings-perf-update/legacy-settings-v0-to-v14.json"
    );
    let Ok(doc) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    let Some(cases) = doc["cases"].as_array() else {
        return;
    };
    let inputs: Vec<(&str, String)> = cases
        .iter()
        .filter_map(|case| {
            let name = case["name"].as_str()?;
            let s = serde_json::to_string(&case["input"]).ok()?;
            Some((name, s))
        })
        .collect();
    let mut group = c.benchmark_group("settings_migrate_v0_to_v15");
    for (name, json) in &inputs {
        group.bench_function(*name, |bencher| {
            bencher.iter(|| {
                let res = migrate_json_str(black_box(json), &BenchProtector);
                let _ = black_box(res);
            });
        });
    }
    group.finish();
}

fn build_search_arena(rows: &[Value], count: usize) -> (String, Vec<SearchRowSpan>) {
    let norm = DefaultUnicodeNormalizer;
    let mut arena = String::with_capacity(count * 96);
    let mut spans = Vec::with_capacity(count);
    for idx in 0..count {
        let r = &rows[idx % rows.len()];
        let (row_arena, mut span) = normalize_row(
            r["title"].as_str().unwrap_or_default(),
            r["content"].as_str().unwrap_or_default(),
            r["section"].as_str().unwrap_or_default(),
            Some(&norm),
        );
        let base = arena.len();
        arena.push_str(&row_arena);
        span.title_offset += base;
        span.content_offset += base;
        span.combined_offset += base;
        spans.push(span);
    }
    (arena, spans)
}

fn bench_search_case(
    group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>,
    label: &str,
    corpus: (&str, &[SearchRowSpan]),
    query: &str,
) {
    let (arena, spans) = corpus;
    let norm = DefaultUnicodeNormalizer;
    group.bench_function(label, |b| {
        b.iter(|| black_box(evaluate_batch(black_box(arena), spans, query, Some(&norm))));
    });
}

fn bench_settings_search_evaluate_batch(c: &mut Criterion) {
    let raw = include_str!("../../../../Tests/golden/m03-settings-perf-update/search-queries.json");
    let Ok(doc) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    let Some(rows) = doc["batchOrderCase"]["rows"].as_array() else {
        return;
    };
    let (arena_250, spans_250) = build_search_arena(rows, 250);
    let (arena_512, spans_512) = build_search_arena(rows, 512);
    let mut group = c.benchmark_group("settings_search_evaluate_batch");
    bench_search_case(
        &mut group,
        "250_rows_exact",
        (&arena_250, &spans_250),
        "blur",
    );
    bench_search_case(
        &mut group,
        "250_rows_fuzzy_miss",
        (&arena_250, &spans_250),
        "bluetoothz",
    );
    bench_search_case(
        &mut group,
        "512_rows_fuzzy_miss",
        (&arena_512, &spans_512),
        "bluetoothz",
    );
    group.finish();
}

fn bench_perf_preset_and_anomaly_step(c: &mut Criterion) {
    let state = apply_preset(
        PERF_PRESET_BALANCED,
        vnotch_core::perf::PerfPresetState::default(),
    )
    .unwrap_or_default();
    let flags = SelectionMatchFlags {
        has_backup: true,
        matches_backup_full: false,
        matches_last_preset_full: true,
    };
    let mut group = c.benchmark_group("perf_preset_and_anomaly_step");
    group.bench_function("match_and_decide_preset", |b| {
        b.iter(|| {
            let m = match_preset(black_box(state));
            let d = decide_selection(black_box(state), flags, PERF_SELECTION_CUSTOM);
            black_box((m, d))
        });
    });
    bench_perf_record_sample_group(&mut group);
    group.finish();
}

fn bench_perf_record_sample_group(
    group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>,
) {
    let mut core = PerfMonitorCore::new(0, 1000, 0);
    let _ = core.set_verbose_capture(true);
    let input = PerfSampleInput {
        fps: 60.0,
        frame_time_ms: 8.5,
        dispatcher_latency_ms: 4.0,
        hz: 144,
        ..PerfSampleInput::default()
    };
    group.bench_function("record_sample_and_ring_push", |b| {
        let mut tick = 100u64;
        b.iter(|| {
            tick = tick.wrapping_add(100);
            let mut snap = PerfSnapshot::default();
            let ts = PerfTimestamp {
                mono_ms: tick,
                utc_ticks: i64::try_from(tick).unwrap_or(0),
            };
            core.record_sample(&input, &mut snap, ts);
            let log = RuntimeLogInput {
                severity: PerfHealthLevel::Nominal,
                category: "TICK",
                message: "sample",
            };
            let _ = core.push_runtime_log(log, ts);
            black_box(snap)
        });
    });
}

fn scale_atom_feed(raw_xml: &str, copies: usize) -> String {
    let Some(start) = raw_xml.find("<entry>") else {
        return raw_xml.to_owned();
    };
    let Some(end) = raw_xml.rfind("</entry>") else {
        return raw_xml.to_owned();
    };
    let entry_block = &raw_xml[start..end + "</entry>".len()];
    let mut out = String::with_capacity(raw_xml.len() * copies);
    out.push_str(&raw_xml[..start]);
    for _ in 0..copies {
        out.push_str(entry_block);
    }
    out.push_str(&raw_xml[end + "</entry>".len()..]);
    out
}

fn bench_updater_atom_parse_and_html_to_md(c: &mut Criterion) {
    let atom_xml =
        include_str!("../../../../Tests/golden/m03-settings-perf-update/release-feed-atom.xml");
    let atom_10x = scale_atom_feed(atom_xml, 10);
    let api_json =
        include_bytes!("../../../../Tests/golden/m03-settings-perf-update/release-feed-api.json");
    let mut group = c.benchmark_group("updater_atom_parse_and_html_to_md");
    group.bench_function("atom_1x", |b| {
        b.iter(|| {
            let res = parse_atom_releases(black_box(atom_xml.as_bytes()));
            let _ = black_box(res);
        });
    });
    group.bench_function("atom_10x", |b| {
        b.iter(|| {
            let res = parse_atom_releases(black_box(atom_10x.as_bytes()));
            let _ = black_box(res);
        });
    });
    group.bench_function("github_api_json", |b| {
        b.iter(|| {
            let res = parse_github_releases_json(black_box(api_json));
            let _ = black_box(res);
        });
    });
    group.finish();
}

fn bench_updater_signed_manifest_verify_and_sha256(c: &mut Criterion) {
    let mut group = c.benchmark_group("updater_signed_manifest_verify_and_sha256");
    bench_p256_manifest(&mut group);
    let buf_50_mib = vec![0x5Au8; 50 * 1024 * 1024];
    group.throughput(Throughput::Bytes(50 * 1024 * 1024));
    group.bench_function("sha256_50mib_stream", |b| {
        b.iter(|| {
            let mut cursor = Cursor::new(black_box(&buf_50_mib));
            let res = compute_sha256_hex(&mut cursor);
            let _ = black_box(res);
        });
    });
    group.finish();
}

fn bench_p256_manifest(
    group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>,
) {
    let raw = include_str!(
        "../../../../Tests/golden/m03-settings-perf-update/signed-manifest-vector.json"
    );
    let Ok(doc) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    let payload = doc["manifestJson"].as_str().unwrap_or_default().as_bytes();
    let sig =
        decode_base64(doc["signatureBase64"].as_str().unwrap_or_default()).unwrap_or_default();
    let input = ManifestVerifyInput {
        payload,
        signature: &sig,
        public_key_pem: doc["publicKeyPem"].as_str().unwrap_or_default(),
    };
    let ctx = ManifestVerifyContext {
        expected_version: doc["expectedVersion"].as_str().unwrap_or_default(),
        expected_installer: doc["expectedInstaller"].as_str().unwrap_or_default(),
        current_version: doc["currentVersion"].as_str().unwrap_or_default(),
    };
    group.bench_function("p256_manifest_verify", |b| {
        b.iter(|| {
            let res = verify_signed_manifest(black_box(input), black_box(ctx));
            let _ = black_box(res);
        });
    });
}

criterion_group!(
    benches,
    bench_settings_value_equals_and_normalize,
    bench_settings_migrate_v0_to_v15,
    bench_settings_search_evaluate_batch,
    bench_perf_preset_and_anomaly_step,
    bench_updater_atom_parse_and_html_to_md,
    bench_updater_signed_manifest_verify_and_sha256
);
criterion_main!(benches);
