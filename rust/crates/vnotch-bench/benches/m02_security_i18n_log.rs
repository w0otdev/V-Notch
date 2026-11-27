//! Criterion benchmarks for M02 Security, I18n & Log anchored to `01-test-baseline.md`.

#![forbid(unsafe_code)]
#![allow(
    missing_docs,
    reason = "criterion_group! macro generates an undocumented pub fn benches()"
)]

use std::hint::black_box;
use std::io::Cursor;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use vnotch_core::i18n::LocaleService;
use vnotch_core::log::capture_policy::DiagnosticLogCapturePolicy;
use vnotch_core::security::integrity::compute_reader_sha256_hex;
use vnotch_core::security::scrubber::scrub;

fn bench_scrubber(c: &mut Criterion) {
    let mut group = c.benchmark_group("m02_scrubber");

    let ordinary_1kib = "INFO request=42 completed status=200 elapsed=7ms; ".repeat(22);
    group.throughput(Throughput::Bytes(ordinary_1kib.len() as u64));
    group.bench_function("scrub_1kib_ordinary", |b| {
        b.iter(|| black_box(scrub(black_box(&ordinary_1kib))));
    });

    let creds_64kib =
        "account_access_token=example-secret-value; client_secret=other-secret-value; safe=42\n"
            .repeat(800);
    group.throughput(Throughput::Bytes(creds_64kib.len() as u64));
    group.bench_function("scrub_64kib_credentials", |b| {
        b.iter(|| black_box(scrub(black_box(&creds_64kib))));
    });
    group.finish();

    let mut large = c.benchmark_group("m02_scrubber_20mib");
    large.sample_size(15);

    let sparse_20mib = format!(
        "password='secret with spaces'\n{}\nAuthorization: Basic YWRtaW46MTIz\n",
        "x".repeat(20 * 1024 * 1024)
    );
    large.throughput(Throughput::Bytes(sparse_20mib.len() as u64));
    large.bench_function("scrub_20mib_sparse", |b| {
        b.iter(|| black_box(scrub(black_box(&sparse_20mib))));
    });

    let dense_20mib = "api_key=private-key; ".repeat(1_048_576);
    large.throughput(Throughput::Bytes(dense_20mib.len() as u64));
    large.bench_function("scrub_20mib_dense", |b| {
        b.iter(|| black_box(scrub(black_box(&dense_20mib))));
    });
    large.finish();
}

fn bench_i18n_and_log(c: &mut Criterion) {
    let policy = DiagnosticLogCapturePolicy::new();
    let mut tick = 10_000i64;
    c.bench_function("m02_log_try_capture_cas", |b| {
        b.iter(|| {
            tick = tick.wrapping_add(1_000);
            black_box(policy.try_capture(black_box(tick)));
        });
    });

    let locales = LocaleService::new(&[]);
    let _ = locales.set_language("vi");
    c.bench_function("m02_locale_lookup_get", |b| {
        b.iter(|| locales.get_with(black_box("common.close"), |s| black_box(s.len())));
    });

    let payload_64mib = vec![0x5Au8; 64 * 1024 * 1024];
    let mut sha = c.benchmark_group("m02_sha256");
    sha.sample_size(10);
    sha.throughput(Throughput::Bytes(payload_64mib.len() as u64));
    sha.bench_function("sha256_64mib_stream", |b| {
        b.iter(|| {
            black_box(compute_reader_sha256_hex(Cursor::new(black_box(
                &payload_64mib,
            ))))
        });
    });
    sha.finish();
}

criterion_group!(benches, bench_scrubber, bench_i18n_and_log);
criterion_main!(benches);
