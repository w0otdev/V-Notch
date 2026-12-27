//! Criterion microbenchmarks for M08 Clipboard (`vnotch-core::clipboard`), anchored to `01-test-baseline.md`.
#![allow(
    missing_docs,
    reason = "criterion_group! macro generates an undocumented pub fn benches()"
)]

use std::fs;
use std::hint::black_box;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use criterion::measurement::WallTime;
use criterion::{BenchmarkGroup, Criterion, criterion_group, criterion_main};
use image::{RgbImage, codecs::jpeg::JpegEncoder};
use vnotch_core::clipboard::classifier::classify_groups;
use vnotch_core::clipboard::index::{
    ClipboardIndex, SearchEvalInput, SearchTextCache, evaluate_entry_search, parse_category_filter,
    tokenize_query,
};
use vnotch_core::clipboard::model::{
    ClipboardContent, ClipboardEntry, ClipboardKind, EntryId, UtcTicks,
};
use vnotch_core::clipboard::preview::{
    BgraImageDims, PREVIEW_EDGE, PreviewDecodeOptions, decode_card_thumbnail_frame,
    decode_preview_bgra, encode_bgra32_to_png,
};
use vnotch_core::clipboard::record_log::{RecordLog, RecordReadStatus};
use vnotch_core::clipboard::sensitive::analyze;
use vnotch_core::error::VnCoreError;
use vnotch_core::seam::SecretProtector;

struct BenchProtector;

impl SecretProtector for BenchProtector {
    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
        Ok(plaintext.iter().map(|b| b ^ 0x5A).collect())
    }

    fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
        Ok(ciphertext.iter().map(|b| b ^ 0x5A).collect())
    }
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("vnotch_m08_bench_{tag}_{nanos}"));
        let _ = fs::create_dir_all(&dir);
        Self(dir)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_json_payload(target_bytes: usize) -> Vec<u8> {
    let mut content = ClipboardContent {
        entry: ClipboardEntry {
            id: EntryId::from_u64_pair(0x1122_3344_5566_7788, 0x99AA_BBCC_DDEE_FF00),
            kind: ClipboardKind::Text,
            title: "Bench Title".to_owned(),
            preview: "Bench Preview".to_owned(),
            source_app: "BenchApp".to_owned(),
            copied_utc: UtcTicks(639_000_000_000_000_000),
            ..ClipboardEntry::default()
        },
        text: String::new(),
        ..ClipboardContent::default()
    };
    let overhead = serde_json::to_vec(&content).map_or(256, |v| v.len());
    let fill = target_bytes.saturating_sub(overhead);
    content.text = "A".repeat(fill);
    serde_json::to_vec(&content).unwrap_or_default()
}

fn bench_record_write_case(
    group: &mut BenchmarkGroup<'_, WallTime>,
    name: &str,
    path: &std::path::Path,
    payload: &[u8],
) {
    let protector: Arc<dyn SecretProtector> = Arc::new(BenchProtector);
    let mut writer = RecordLog::new(path.parent().unwrap_or(path).to_path_buf(), protector, None);
    group.bench_function(name, |b| {
        b.iter(|| writer.append(black_box(path), black_box(payload)).ok());
    });
}

fn bench_record_read_case(
    group: &mut BenchmarkGroup<'_, WallTime>,
    name: &str,
    path: &std::path::Path,
    payload: &[u8],
) {
    let protector: Arc<dyn SecretProtector> = Arc::new(BenchProtector);
    let mut reader = RecordLog::new(path.parent().unwrap_or(path).to_path_buf(), protector, None);
    let _ = reader.append(path, payload);
    group.bench_function(name, |b| {
        b.iter(|| {
            if let Ok(RecordReadStatus::Authenticated(plain)) = reader.read(black_box(path), false)
            {
                let parsed: Result<ClipboardContent, _> = serde_json::from_slice(&plain);
                let _ = black_box(parsed);
            }
        });
    });
}

fn bench_record_log(group: &mut BenchmarkGroup<'_, WallTime>) {
    let guard = TempDirGuard::new("record_log");
    let payload_1kb = build_json_payload(1158);
    let payload_64kb = build_json_payload(65_670);
    bench_record_write_case(
        group,
        "record_log_write_1kb",
        &guard.0.join("w1k.json"),
        &payload_1kb,
    );
    bench_record_write_case(
        group,
        "record_log_write_64kb",
        &guard.0.join("w64k.json"),
        &payload_64kb,
    );
    bench_record_read_case(
        group,
        "record_log_read_1kb",
        &guard.0.join("r1k.json"),
        &payload_1kb,
    );
    bench_record_read_case(
        group,
        "record_log_read_64kb",
        &guard.0.join("r64k.json"),
        &payload_64kb,
    );
}

fn bench_sensitive_analyze(group: &mut BenchmarkGroup<'_, WallTime>) {
    let benign_1k = "Quarterly planning summary and architecture notes. ".repeat(21);
    let mixed_64k = {
        let mut s = "Safe markdown documentation line for baseline scanning.\n".repeat(1150);
        s.push_str(
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c\n",
        );
        s.push_str("api_key=sk_live_0123456789abcdefghijklmnop\n");
        s
    };
    let combining_nfc = "ma\u{0323}t kha\u{0302}\u{0309}u: SuperSecret987654321".to_owned();

    group.bench_function("sensitive_analyze_1kb_benign", |b| {
        b.iter(|| black_box(analyze(black_box(&benign_1k), "Notepad", "notepad.exe")));
    });
    group.bench_function("sensitive_analyze_64kb_mixed_jwt", |b| {
        b.iter(|| black_box(analyze(black_box(&mixed_64k), "Code", "Code.exe")));
    });
    group.bench_function("sensitive_analyze_combining_nfc", |b| {
        b.iter(|| black_box(analyze(black_box(&combining_nfc), "Browser", "msedge.exe")));
    });
    group.bench_function("classifier_groups_1kb_benign", |b| {
        b.iter(|| black_box(classify_groups(black_box(&benign_1k))));
    });
    let work_1k = format!("{benign_1k} Urgent project deadline invoice receipt checkout");
    group.bench_function("classifier_groups_1kb_matched", |b| {
        b.iter(|| black_box(classify_groups(black_box(&work_1k))));
    });
}

fn build_bench_index() -> (ClipboardIndex, Vec<EntryId>) {
    let mut index = ClipboardIndex::new();
    let mut ids = Vec::with_capacity(1000);
    for i in 0..1000u64 {
        let id = EntryId::from_u64_pair(i + 1, 0xCAFE);
        ids.push(id);
        index.put(ClipboardEntry {
            id,
            kind: ClipboardKind::Text,
            title: format!("Snippet {i}"),
            preview: format!("Preview body {i}"),
            fingerprint: format!("fp-{i:04}"),
            source_app: "Editor".to_owned(),
            copied_utc: UtcTicks(639_000_000_000_000_000 + i.cast_signed() * 10_000),
            ..ClipboardEntry::default()
        });
    }
    (index, ids)
}

fn bench_search_sweep(
    group: &mut BenchmarkGroup<'_, WallTime>,
    name: &str,
    entries: &[ClipboardEntry],
    mut cache: Option<&mut SearchTextCache>,
) {
    let tokens = tokenize_query("needle");
    let cat_filter = parse_category_filter("All");
    let cold_body = "ordinary cold entry payload without target".to_owned();
    group.bench_function(name, |b| {
        b.iter(|| {
            let mut hits = 0usize;
            for e in entries {
                let text = match cache.as_deref_mut() {
                    Some(c) => c.try_get(e.id),
                    None => Some(cold_body.as_str()),
                };
                let res = evaluate_entry_search(&SearchEvalInput {
                    entry: e,
                    full_text: text,
                    labels: &[],
                    tokens: &tokens,
                    category: "All",
                    category_filter: cat_filter,
                    personal: false,
                });
                hits +=
                    usize::from(res == vnotch_core::clipboard::index::SearchMatchOutcome::Match);
            }
            black_box(hits)
        });
    });
}

fn bench_index_and_search(group: &mut BenchmarkGroup<'_, WallTime>) {
    let (index, ids) = build_bench_index();
    let lookup_id = ids[777];
    group.bench_function("index_lookup_1000", |b| {
        b.iter(|| {
            black_box(index.get(black_box(lookup_id)));
            black_box(index.find_duplicate(black_box("fp-0777"), false));
        });
    });
    let mut cache = SearchTextCache::default();
    let entries_500: Vec<ClipboardEntry> = index.snapshot(false).into_iter().take(500).collect();
    for (idx, e) in entries_500.iter().enumerate() {
        let body = if idx == 450 {
            "full text target needle inside body"
        } else {
            "ordinary non matching entry payload text"
        };
        cache.set(e.id, body);
    }
    bench_search_sweep(group, "search_500_warm", &entries_500, Some(&mut cache));
    bench_search_sweep(group, "search_500_cold", &entries_500, None);
}

struct ImageFixture {
    bgra: Vec<u8>,
    dims: BgraImageDims,
    max_out: usize,
    png_bytes: Vec<u8>,
    jpg_bytes: Vec<u8>,
}

fn build_image_fixture() -> ImageFixture {
    let (w, h) = (1920u32, 1080u32);
    let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
    let mut rgb = RgbImage::new(w, h);
    for (idx, px) in rgb.pixels_mut().enumerate() {
        let v = u8::try_from(idx % 251).unwrap_or(0);
        *px = image::Rgb([v, v.wrapping_mul(3), 255u8.wrapping_sub(v)]);
        let off = idx * 4;
        bgra[off..off + 4].copy_from_slice(&[px[2], px[1], px[0], 255]);
    }
    let dims = BgraImageDims {
        width: w,
        height: h,
        stride: (w as usize) * 4,
    };
    let max_out = usize::try_from(vnotch_core::clipboard::model::DEFAULT_MAX_DROP_IMAGE_BYTES)
        .unwrap_or(20 * 1024 * 1024);
    let png_bytes = encode_bgra32_to_png(&bgra, dims, max_out).unwrap_or_default();
    let mut jpg_bytes = Vec::new();
    let _ = JpegEncoder::new_with_quality(&mut jpg_bytes, 85).encode_image(&rgb);
    ImageFixture {
        bgra,
        dims,
        max_out,
        png_bytes,
        jpg_bytes,
    }
}

fn bench_image_preview_and_reencode(group: &mut BenchmarkGroup<'_, WallTime>) {
    let fx = build_image_fixture();
    let mut out_bgra = vec![0u8; (PREVIEW_EDGE as usize) * (PREVIEW_EDGE as usize) * 4];
    let opts = PreviewDecodeOptions {
        target_width: PREVIEW_EDGE.cast_signed(),
        target_height: PREVIEW_EDGE.cast_signed(),
        is_personal: false,
    };
    group.bench_function("preview_decode_scale_1080p_png", |b| {
        b.iter(|| {
            black_box(decode_preview_bgra(black_box(&fx.png_bytes), opts, &mut out_bgra).ok())
        });
    });
    group.bench_function("preview_decode_scale_1080p_jpeg", |b| {
        b.iter(|| {
            black_box(decode_preview_bgra(black_box(&fx.jpg_bytes), opts, &mut out_bgra).ok())
        });
    });
    group.bench_function("drop_png_reencode_1080p", |b| {
        b.iter(|| black_box(encode_bgra32_to_png(black_box(&fx.bgra), fx.dims, fx.max_out).ok()));
    });
    let card_opts = PreviewDecodeOptions {
        target_width: 96,
        target_height: 96,
        is_personal: false,
    };
    group.bench_function("card_thumb_crop_prefilter_1080p_png_96px", |b| {
        b.iter(|| black_box(decode_card_thumbnail_frame(black_box(&fx.png_bytes), card_opts).ok()));
    });
}

fn m08_benches(c: &mut Criterion) {
    let mut g_log = c.benchmark_group("m08_record_log");
    bench_record_log(&mut g_log);
    g_log.finish();

    let mut g_sens = c.benchmark_group("m08_sensitive_analyze");
    bench_sensitive_analyze(&mut g_sens);
    g_sens.finish();

    let mut g_idx = c.benchmark_group("m08_index_search");
    bench_index_and_search(&mut g_idx);
    g_idx.finish();

    let mut g_img = c.benchmark_group("m08_image_preview");
    bench_image_preview_and_reencode(&mut g_img);
    g_img.finish();
}

criterion_group!(benches, m08_benches);
criterion_main!(benches);
