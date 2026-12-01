//! Criterion microbenchmarks for M11 Translation (`vnotch-core::translation` and `vnotch_rust`).
#![allow(
    missing_docs,
    reason = "criterion_group! macro generates an undocumented pub fn benches()"
)]
#![allow(
    clippy::undocumented_unsafe_blocks,
    reason = "Benchmark harness calls FFI exports with stack-allocated aligned POD buffers"
)]

use std::hint::black_box;
use std::io::{Cursor, Write};
use std::ptr::null;

use criterion::measurement::WallTime;
use criterion::{BenchmarkGroup, Criterion, criterion_group, criterion_main};
use serde_json::json;
use vnotch_core::translation::{
    FactSpan, IntegrityScratch, JsonBoundaryState, MAX_RUNTIME_NUPKG_BYTES, NupkgAssetSpec,
    ShiftKeyEvent, ShiftTapState, WeekdaySpan, convert_amount, detect_for_passthrough,
    detect_language, english_statement_subject, extract_facts, extract_nupkg_assets,
    extract_weekdays, find_chunk_end, format_text, has_conflicting_currency,
    inspect_integrity_with_scratch, preserves_weekdays, qwen_try_read_output, sha256_hex,
    split_passthrough_sentences, structured_signature, try_parse_selected_price,
};
use vnotch_rust::abi::VnOwnedBytes;
use vnotch_rust::sys::m11::engine::{TRANSLATION_ENGINES, TranslateRequestDto};
use vnotch_rust::{
    VnTranslationSubmitResult, vn_free_bytes, vn_translation_engine_create,
    vn_translation_engine_destroy, vn_translation_translate,
};
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

fn repeat_to_bytes(seed: &str, min_bytes: usize) -> String {
    let mut out = String::with_capacity(min_bytes + seed.len());
    while out.len() < min_bytes {
        out.push_str(seed);
        out.push(' ');
    }
    out
}

fn bench_fact_scanner_extract_and_inspect(group: &mut BenchmarkGroup<'_, WallTime>) {
    let seed = "Order PROJ-42_A at https://example.com/item?id=100 for 100 元 and 200 人民币, contact support@vnotch.dev &amp; check SKU_99.";
    let small_128 = repeat_to_bytes(seed, 128);
    let mid_2k = repeat_to_bytes(seed, 2048);
    let large_16k = repeat_to_bytes(seed, 16 * 1024);

    for (label, sample) in [
        ("128b", &small_128),
        ("2kib", &mid_2k),
        ("16kib", &large_16k),
    ] {
        let mut spans: Vec<FactSpan> = Vec::with_capacity(128);
        let mut scratch = IntegrityScratch::default();
        group.bench_function(format!("extract_facts_{label}"), |b| {
            b.iter(|| {
                extract_facts(black_box(sample), &mut spans);
                black_box(spans.len());
            });
        });
        group.bench_function(format!("inspect_integrity_warm_{label}"), |b| {
            b.iter(|| {
                let res = inspect_integrity_with_scratch(
                    black_box(sample),
                    black_box(sample),
                    &mut scratch,
                );
                black_box(res);
            });
        });
    }
}

fn bench_date_and_meaning_integrity(group: &mut BenchmarkGroup<'_, WallTime>) {
    let seed = "Monday and Friday meetings move to Thứ Hai and Thứ Sáu. Понедельник и пятница.";
    let sample_512 = repeat_to_bytes(seed, 512);
    let sample_2k = repeat_to_bytes(seed, 2048);
    let mut spans: Vec<WeekdaySpan> = Vec::with_capacity(32);

    for (label, sample) in [("512b", &sample_512), ("2kib", &sample_2k)] {
        group.bench_function(format!("weekday_extract_preserve_{label}"), |b| {
            b.iter(|| {
                extract_weekdays(black_box(sample), "en", true, &mut spans);
                let ok = preserves_weekdays(black_box(sample), "en", black_box(sample), "en");
                black_box((spans.len(), ok));
            });
        });
    }
    group.bench_function("meaning_statement_subject", |b| {
        b.iter(|| {
            black_box(english_statement_subject(
                black_box("He sells vintage guitars."),
                "en",
                "vi",
            ));
        });
    });
}

fn bench_structured_markdown_signature(group: &mut BenchmarkGroup<'_, WallTime>) {
    let md_seed = "## Release Notes\n\n| Feature | Status |\n| --- | --- |\n| Rust FFI | :+1: [docs](https://example.com) |\n\n```rust\nlet x = 42;\n```\n\nShip **today** 🎉 with `zero_gc`. ";
    let sample_512 = repeat_to_bytes(md_seed, 512);
    let sample_4k = repeat_to_bytes(md_seed, 4096);

    for (label, sample) in [("512b", &sample_512), ("4kib", &sample_4k)] {
        group.bench_function(format!("format_and_markdown_sig_{label}"), |b| {
            b.iter(|| {
                let formatted = format_text(black_box(sample));
                let sig = structured_signature(&formatted);
                black_box(sig);
            });
        });
    }
}

fn bench_language_detect_and_passthrough(group: &mut BenchmarkGroup<'_, WallTime>) {
    let short_32 = "Please send the report today.";
    let medium_200 = "Please send the updated invoice before Friday afternoon so our accounting team can verify the payment details and complete the quarterly reconciliation on schedule.";
    let multi_2k = repeat_to_bytes(
        "Please send the updated invoice before Friday afternoon so our accounting team can verify everything cleanly.",
        2048,
    );

    group.bench_function("detect_32b", |b| {
        b.iter(|| black_box(detect_language(black_box(short_32))));
    });
    group.bench_function("detect_200b_latin", |b| {
        b.iter(|| black_box(detect_language(black_box(medium_200))));
    });
    group.bench_function("passthrough_2kib_multi_sentence", |b| {
        b.iter(|| {
            let slices = split_passthrough_sentences(black_box(&multi_2k));
            let lang = detect_for_passthrough(black_box(&multi_2k));
            black_box((slices.len(), lang));
        });
    });
}

fn bench_qwen_and_lite_chunks(group: &mut BenchmarkGroup<'_, WallTime>) {
    let sp_tokens_owned: Vec<String> = (0..512)
        .map(|i| {
            if i % 6 == 0 {
                format!("▁word{i}.")
            } else {
                format!("▁tok{i}")
            }
        })
        .collect();
    let sp_refs: Vec<&str> = sp_tokens_owned.iter().map(String::as_str).collect();
    group.bench_function("lite_chunk_split_512", |b| {
        b.iter(|| black_box(find_chunk_end(black_box(&sp_refs), 0, 128)));
    });

    let body_2k = repeat_to_bytes("Natural translated sentence segment.", 1950);
    let qwen_json = format!("{{\"translation\":\"{body_2k}\"}}");
    let chunks: Vec<&str> = qwen_json
        .as_bytes()
        .chunks(16)
        .filter_map(|c| std::str::from_utf8(c).ok())
        .collect();
    group.bench_function("qwen_json_boundary_and_parse_2kib", |b| {
        b.iter(|| {
            let mut st = JsonBoundaryState::default();
            for chunk in &chunks {
                if st.append(black_box(chunk)) {
                    break;
                }
            }
            black_box(qwen_try_read_output(black_box(&qwen_json)));
        });
    });
}

fn bench_currency_and_shift_shortcut(group: &mut BenchmarkGroup<'_, WallTime>) {
    group.bench_function("currency_price_parse_and_convert", |b| {
        b.iter(|| {
            for sample in ["$1,234.56", "¥500 JPY", "1.234,50 €"] {
                let conflict = has_conflicting_currency(black_box(sample), "en", "USD");
                let parsed = try_parse_selected_price(black_box(sample), "en", "USD", "");
                let converted = parsed
                    .as_ref()
                    .and_then(|p| convert_amount(&p.amount, "25000.0", "VND"));
                black_box((conflict, converted));
            }
        });
    });

    group.bench_function("double_shift_tap_state_machine", |b| {
        let mut state = ShiftTapState::default();
        let mut t = 100_u32;
        b.iter(|| {
            t = t.wrapping_add(50);
            let a = state.process(ShiftKeyEvent {
                key: 0xA0,
                down: true,
                time: t,
                window: 1,
                blocked: false,
            });
            t = t.wrapping_add(40);
            let b_res = state.process(ShiftKeyEvent {
                key: 0xA0,
                down: false,
                time: t,
                window: 1,
                blocked: false,
            });
            black_box((a, b_res));
        });
    });
}

fn build_synthetic_nupkg_10mib() -> Option<(Vec<u8>, String)> {
    let payload: Vec<u8> = (0..10 * 1024 * 1024_usize)
        .map(|i| u8::try_from((i.wrapping_mul(31) ^ (i >> 8)) & 0xFF).unwrap_or(0))
        .collect();
    let expected_sha = sha256_hex(&payload);
    let mut zip_buf = Vec::with_capacity(11 * 1024 * 1024);
    {
        let cursor = Cursor::new(&mut zip_buf);
        let mut writer = zip::ZipWriter::new(cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        writer
            .start_file("runtimes/win-x64/native/llama.dll", opts)
            .ok()?;
        writer.write_all(&payload).ok()?;
        writer.finish().ok()?;
    }
    Some((zip_buf, expected_sha))
}

fn bench_zip_nupkg_extract(group: &mut BenchmarkGroup<'_, WallTime>) {
    let Some((zip_bytes, sha)) = build_synthetic_nupkg_10mib() else {
        return;
    };
    let prefixes = ["runtimes/win-x64/native/"];
    let assets = [NupkgAssetSpec {
        name: "llama.dll",
        sha256_hex: &sha,
    }];
    group.sample_size(10);
    group.bench_function("zip_nupkg_extract_synthetic_10mib", |b| {
        b.iter(|| {
            let cursor = Cursor::new(zip_bytes.as_slice());
            let res = extract_nupkg_assets(cursor, &prefixes, &assets, MAX_RUNTIME_NUPKG_BYTES);
            black_box(res.is_ok());
        });
    });
}

fn bench_ffi_cache_hit_roundtrip(group: &mut BenchmarkGroup<'_, WallTime>) {
    let mut engine = 0_i64;
    if vn_translation_engine_create(0, null(), 0, &raw mut engine) != 0 || engine <= 0 {
        return;
    }
    if let Some(eng) = TRANSLATION_ENGINES.acquire(engine) {
        eng.insert_cache_for_test(
            &TranslateRequestDto {
                text: "Good morning".to_owned(),
                source_lang: "en".to_owned(),
                target_lang: "vi".to_owned(),
                model_id: None,
                source_hint: None,
                bypass_cache: false,
            },
            "Chào buổi sáng",
        );
    }
    let req_json =
        json!({ "text": "Good morning", "sourceLang": "en", "targetLang": "vi" }).to_string();
    let req_len = u32::try_from(req_json.len()).unwrap_or(0);
    group.bench_function("ffi_translation_cache_hit_roundtrip", |b| {
        b.iter(|| {
            let mut res = VnTranslationSubmitResult {
                job_id: 99,
                cached_json: VnOwnedBytes::empty(),
            };
            let rc = vn_translation_translate(engine, req_json.as_ptr(), req_len, &raw mut res);
            black_box((rc, res.job_id));
            if !res.cached_json.ptr.is_null() {
                let _ = vn_free_bytes(res.cached_json.ptr, res.cached_json.len);
            }
        });
    });
    let _ = vn_translation_engine_destroy(engine);
}

fn m11_translation_benches(c: &mut Criterion) {
    let mut core_group = c.benchmark_group("m11_translation_core");
    bench_fact_scanner_extract_and_inspect(&mut core_group);
    bench_date_and_meaning_integrity(&mut core_group);
    bench_structured_markdown_signature(&mut core_group);
    bench_language_detect_and_passthrough(&mut core_group);
    bench_qwen_and_lite_chunks(&mut core_group);
    bench_currency_and_shift_shortcut(&mut core_group);
    bench_zip_nupkg_extract(&mut core_group);
    core_group.finish();

    let mut ffi_group = c.benchmark_group("m11_translation_ffi");
    bench_ffi_cache_hit_roundtrip(&mut ffi_group);
    ffi_group.finish();
}

criterion_group!(benches, m11_translation_benches);
criterion_main!(benches);
