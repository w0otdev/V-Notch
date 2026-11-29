//! Criterion microbenchmarks for M09 Spotlight (`vnotch-core::spotlight`).
#![allow(
    missing_docs,
    reason = "criterion_group! macro generates an undocumented pub fn benches()"
)]

use std::hint::black_box;

use criterion::measurement::WallTime;
use criterion::{BenchmarkGroup, Criterion, Throughput, criterion_group, criterion_main};
use serde_json::Value;
use vnotch_core::spotlight::{
    AiProvider, AiUsageSnapshot, AppSearchIndex, CachedDirectoryEntry, DirChangeProbe,
    DirectoryCache, EVERYTHING_ITEM_BYTES, EVERYTHING_LIST_HEADER_BYTES,
    EVERYTHING_LIST_NUM_ITEMS_OFFSET, LocaleNumberFormat, ScanDirContext, SpotlightAiMessage,
    SpotlightResultKind, SpotlightSearchItem, SseStreamDecoder, WSearchSqlRequest,
    build_wsearch_query_sql, merge_provider_batches, normalize_wsearch_result_path,
    parse_everything_reply_bytes, prune_chat_request_context, sanitize_wsearch_query,
    scan_cached_entries, sha256_upper_hex, try_evaluate_calculator,
};

const CALC_GOLDEN: &str =
    include_str!("../../../../Tests/golden/m09-spotlight/calculator-cases.json");
const WSEARCH_GOLDEN: &str =
    include_str!("../../../../Tests/golden/m09-spotlight/windows-search-cases.json");
const AI_GOLDEN: &str =
    include_str!("../../../../Tests/golden/m09-spotlight/ai-sse-and-response-cases.json");

struct NoopProbe;

impl DirChangeProbe for NoopProbe {
    type State = ();

    fn has_changed(&self, _state: &mut Self::State, _path: &str, _reconcile_ms: u64) -> bool {
        false
    }
}

fn build_app_fixture(count: usize) -> Vec<SpotlightSearchItem> {
    let prefixes = [
        "Visual Studio Code",
        "Microsoft Edge",
        "Windows Terminal",
        "Notepad++",
        "Spotify",
        "Discord",
        "Slack",
        "Obsidian",
        "PowerShell 7",
        "Task Manager",
    ];
    (0..count)
        .map(|i| {
            let base = prefixes[i % prefixes.len()];
            let title = format!("{base} {i}");
            let target = format!("C:\\Program Files\\Vendor{i}\\{base}.exe");
            SpotlightSearchItem::new(
                format!("app:{i}"),
                SpotlightResultKind::Application,
                title,
                target,
            )
            .with_subtitle("Application")
        })
        .collect()
}

fn bench_rank_apps_500_top10(group: &mut BenchmarkGroup<'_, WallTime>) {
    let index = AppSearchIndex::new(build_app_fixture(500));
    group.throughput(Throughput::Elements(500));
    group.bench_function("rank_apps_500_top10", |b| {
        b.iter(|| black_box(index.search(black_box("code 42"), 10)));
    });
}

fn build_provider_batches(total: usize) -> Vec<Vec<SpotlightSearchItem>> {
    let kinds = [
        SpotlightResultKind::Application,
        SpotlightResultKind::Settings,
        SpotlightResultKind::SystemAction,
        SpotlightResultKind::File,
        SpotlightResultKind::Folder,
        SpotlightResultKind::Calculation,
    ];
    let mut batches: Vec<Vec<SpotlightSearchItem>> = vec![Vec::new(); 6];
    for i in 0..total {
        let p = i % 6;
        let mut item = SpotlightSearchItem::new(
            format!("item:{i}"),
            kinds[p],
            format!("Search Item {i}"),
            format!("C:\\Work\\Item_{}.txt", i % 160),
        );
        item.score = f64::from(u32::try_from((i * 17) % 1000).unwrap_or(0));
        batches[p].push(item);
    }
    batches
}

fn bench_merge_provider_batches_200_top10(group: &mut BenchmarkGroup<'_, WallTime>) {
    let batches = build_provider_batches(200);
    group.throughput(Throughput::Elements(200));
    group.bench_function("merge_provider_batches_200_top10", |b| {
        b.iter(|| black_box(merge_provider_batches(black_box(&batches), 10)));
    });
}

fn load_calc_queries() -> Vec<String> {
    let val: Value = serde_json::from_str(CALC_GOLDEN).unwrap_or(Value::Null);
    let mut out = Vec::with_capacity(64);
    for section in ["validCases", "invalidCases"] {
        if let Some(arr) = val.get(section).and_then(Value::as_array) {
            for item in arr {
                if let Some(q) = item.get("query").and_then(Value::as_str) {
                    out.push(q.to_owned());
                }
            }
        }
    }
    if out.is_empty() {
        out.push("1+2*3".to_owned());
    }
    out
}

fn bench_calculator_eval_batch_1k(group: &mut BenchmarkGroup<'_, WallTime>) {
    let base = load_calc_queries();
    let batch: Vec<String> = (0..1000).map(|i| base[i % base.len()].clone()).collect();
    let localized: Vec<String> = batch.iter().map(|q| q.replace('.', ",")).collect();
    let dot_fmt = LocaleNumberFormat::default();
    let comma_fmt = LocaleNumberFormat {
        decimal_separator: ",".to_owned(),
        negative_sign: "-".to_owned(),
    };

    group.throughput(Throughput::Elements(1000));
    group.bench_function("calculator_eval_batch_1k", |b| {
        b.iter(|| {
            let mut hits = 0usize;
            for expr in &batch {
                if try_evaluate_calculator(black_box(expr), &dot_fmt).is_some() {
                    hits += 1;
                }
            }
            black_box(hits)
        });
    });

    group.bench_function("calculator_eval_localized_comma_1k", |b| {
        b.iter(|| {
            let mut hits = 0usize;
            for expr in &localized {
                if try_evaluate_calculator(black_box(expr), &comma_fmt).is_some() {
                    hits += 1;
                }
            }
            black_box(hits)
        });
    });
}

fn push_u16_nul(buf: &mut Vec<u8>, s: &str) {
    for u in s.encode_utf16() {
        buf.extend_from_slice(&u.to_le_bytes());
    }
    buf.extend_from_slice(&[0, 0]);
}

fn build_everything_reply_buffer(count: usize) -> Vec<u8> {
    let header_bytes = EVERYTHING_LIST_HEADER_BYTES;
    let item_bytes = EVERYTHING_ITEM_BYTES;
    let table_start = header_bytes;
    let strings_start = table_start + count * item_bytes;
    let mut strings = Vec::with_capacity(count * 96);
    let mut table = Vec::with_capacity(count * item_bytes);

    for i in 0..count {
        let flags: u32 = if i % 5 == 0 { 1 } else { 2 };
        let name_off = u32::try_from(strings_start + strings.len()).unwrap_or(0);
        push_u16_nul(&mut strings, &format!("document_{i}.pdf"));
        let path_off = u32::try_from(strings_start + strings.len()).unwrap_or(0);
        push_u16_nul(
            &mut strings,
            &format!("C:\\Users\\Alice\\Work\\Folder{}", i % 32),
        );
        table.extend_from_slice(&flags.to_le_bytes());
        table.extend_from_slice(&name_off.to_le_bytes());
        table.extend_from_slice(&path_off.to_le_bytes());
    }

    let mut out = vec![0u8; header_bytes];
    let cnt = u32::try_from(count).unwrap_or(0);
    out[EVERYTHING_LIST_NUM_ITEMS_OFFSET..EVERYTHING_LIST_NUM_ITEMS_OFFSET + 4]
        .copy_from_slice(&cnt.to_le_bytes());
    out.extend_from_slice(&table);
    out.extend_from_slice(&strings);
    out
}

fn bench_everything_parse_reply_512(group: &mut BenchmarkGroup<'_, WallTime>) {
    let buf = build_everything_reply_buffer(512);
    assert_eq!(parse_everything_reply_bytes(&buf).len(), 512);
    group.throughput(Throughput::Elements(512));
    group.bench_function("everything_parse_reply_512", |b| {
        b.iter(|| black_box(parse_everything_reply_bytes(black_box(&buf))));
    });
}

fn load_wsearch_paths() -> Vec<String> {
    let val: Value = serde_json::from_str(WSEARCH_GOLDEN).unwrap_or(Value::Null);
    let mut out = Vec::new();
    if let Some(arr) = val.get("normalizePathCases").and_then(Value::as_array) {
        for case in arr {
            if let Some(p) = case.get("input").and_then(Value::as_str) {
                out.push(p.to_owned());
            }
        }
    }
    if out.is_empty() {
        out.push("file:///C:/Users/Alice/doc%20name.txt".to_owned());
    }
    out
}

fn bench_wsearch_build_sql_and_uri_norm_1k(group: &mut BenchmarkGroup<'_, WallTime>) {
    let paths = load_wsearch_paths();
    group.throughput(Throughput::Elements(1000));
    group.bench_function("wsearch_build_sql_and_uri_norm_1k", |b| {
        b.iter(|| {
            let mut total_len = 0usize;
            for i in 0..1000 {
                let raw_q = "report 2026*:\"draft\"";
                let sanitized = sanitize_wsearch_query(raw_q);
                let sql = build_wsearch_query_sql(WSearchSqlRequest {
                    sanitized: &sanitized,
                    original: "report 2026",
                    scope: "",
                    is_explicit_path: false,
                    fetch: 20,
                });
                if let Ok(s) = sql {
                    total_len += s.len();
                }
                let norm = normalize_wsearch_result_path(&paths[i % paths.len()]);
                total_len += norm.len();
            }
            black_box(total_len)
        });
    });
}

fn bench_local_walk_cached_4k_entries(group: &mut BenchmarkGroup<'_, WallTime>) {
    let entries: Vec<CachedDirectoryEntry> = (0..4096)
        .map(|i| {
            let attr = if i % 16 == 0 { 0x10 } else { 0x20 };
            CachedDirectoryEntry::new(format!("project_notes_v{i}.md"), attr)
        })
        .collect();
    let mut cache = DirectoryCache::new(NoopProbe);
    let ticket = cache.read("C:\\Users\\Alice\\Documents");
    cache.publish(&ticket, entries);

    let hidden_roots = vec!["C:\\Windows".to_owned()];
    group.throughput(Throughput::Elements(4096));
    group.bench_function("local_walk_cached_4k_entries", |b| {
        b.iter(|| {
            let ticket = cache.read("C:\\Users\\Alice\\Documents");
            let mut subdirs = Vec::with_capacity(256);
            let mut matches = Vec::with_capacity(32);
            if let Some(cached) = ticket.entries.as_ref() {
                let _ = scan_cached_entries(
                    ScanDirContext {
                        directory: &ticket.path,
                        entries: cached,
                        query: "notes_v42",
                        hidden_roots: &hidden_roots,
                        cancelled: None,
                        deadline: None,
                    },
                    &mut subdirs,
                    &mut matches,
                );
            }
            black_box((subdirs.len(), matches.len()))
        });
    });
}

fn build_sse_chunk_fixture() -> (Vec<String>, usize) {
    let val: Value = serde_json::from_str(AI_GOLDEN).unwrap_or(Value::Null);
    let sample = val
        .get("sseStreams")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|s| s.get("rawSse"))
        .and_then(Value::as_str)
        .unwrap_or("data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\n")
        .to_owned();
    let unit = "data: {\"choices\":[{\"delta\":{\"content\":\"token \"}}]}\n\n".to_owned();
    let mut chunks = Vec::with_capacity(1000);
    chunks.push(sample);
    for _ in 1..999 {
        chunks.push(unit.clone());
    }
    chunks.push("data: [DONE]\n\n".to_owned());
    let total_bytes: usize = chunks.iter().map(String::len).sum();
    (chunks, total_bytes)
}

fn bench_ai_sse_stream_decode_1k_chunks(group: &mut BenchmarkGroup<'_, WallTime>) {
    let (chunks, total_bytes) = build_sse_chunk_fixture();
    group.throughput(Throughput::Bytes(u64::try_from(total_bytes).unwrap_or(0)));
    group.bench_function("ai_sse_stream_decode_1k_chunks", |b| {
        b.iter(|| {
            let mut dec = SseStreamDecoder::new(AiProvider::OpenAi, AiUsageSnapshot::default());
            let mut events = Vec::with_capacity(8);
            for chunk in &chunks {
                let _ = dec.feed_bytes(chunk.as_bytes(), &mut events);
                events.clear();
            }
            black_box(dec.completed)
        });
    });
}

fn build_chat_chunk_fixture() -> (Vec<u8>, Vec<SpotlightAiMessage>) {
    let messages: Vec<SpotlightAiMessage> = (0..32)
        .map(|i| {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            SpotlightAiMessage::new(role, format!("Message {i}: {}", "x".repeat(1980)))
        })
        .collect();
    let json_bytes = serde_json::to_vec(&messages).unwrap_or_default();
    (json_bytes, messages)
}

fn bench_chat_chunk_hash_and_prune_64k(group: &mut BenchmarkGroup<'_, WallTime>) {
    let (json_bytes, messages) = build_chat_chunk_fixture();
    group.throughput(Throughput::Bytes(
        u64::try_from(json_bytes.len()).unwrap_or(0),
    ));
    group.bench_function("chat_chunk_hash_and_prune_64k", |b| {
        b.iter(|| {
            let hash = sha256_upper_hex(black_box(&json_bytes));
            let pruned = prune_chat_request_context(black_box(&messages));
            black_box((hash.len(), pruned.len()))
        });
    });
}

pub fn m09_spotlight_benches(c: &mut Criterion) {
    let mut group = c.benchmark_group("m09_spotlight");
    bench_rank_apps_500_top10(&mut group);
    bench_merge_provider_batches_200_top10(&mut group);
    bench_calculator_eval_batch_1k(&mut group);
    bench_everything_parse_reply_512(&mut group);
    bench_wsearch_build_sql_and_uri_norm_1k(&mut group);
    bench_local_walk_cached_4k_entries(&mut group);
    bench_ai_sse_stream_decode_1k_chunks(&mut group);
    bench_chat_chunk_hash_and_prune_64k(&mut group);
    group.finish();
}

criterion_group!(benches, m09_spotlight_benches);
criterion_main!(benches);
