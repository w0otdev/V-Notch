//! Criterion benchmarks for M02 Security, I18n & Log anchored to `01-test-baseline.md`.

#![forbid(unsafe_code)]
#![allow(
    missing_docs,
    reason = "criterion_group! macro generates an undocumented pub fn benches()"
)]

use std::fs;
use std::hint::black_box;
use std::io::Cursor;
use std::sync::Barrier;
use std::time::{Duration, Instant};

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use vnotch_core::i18n::LocaleService;
use vnotch_core::log::capture_policy::DiagnosticLogCapturePolicy;
use vnotch_core::log::runtime_log::{LogLevel, RuntimeLogEngine};
use vnotch_core::security::integrity::compute_bufread_sha256_hex;
use vnotch_core::security::scrubber::{scrub, scrub_into};
use vnotch_rust::exports::m02::vn_sensitive_data_scrub;

fn ordinary_1kib_payload() -> String {
    "INFO request=42 completed status=200 elapsed=7ms; ".repeat(22)
}

fn creds_64kib_payload() -> String {
    "account_access_token=example-secret-value; client_secret=other-secret-value; safe=42\n"
        .repeat(800)
}

fn sparse_20mib_payload() -> String {
    format!(
        "password='secret with spaces'\n{}\nAuthorization: Basic YWRtaW46MTIz\n",
        "x".repeat(20 * 1024 * 1024)
    )
}

fn dense_20mib_payload() -> String {
    "api_key=private-key; ".repeat(1_048_576)
}

fn bench_scrubber(c: &mut Criterion) {
    let mut group = c.benchmark_group("m02_scrubber");

    let ordinary_1kib = ordinary_1kib_payload();
    group.throughput(Throughput::Bytes(ordinary_1kib.len() as u64));
    group.bench_function("scrub_1kib_ordinary", |b| {
        b.iter(|| black_box(scrub(black_box(&ordinary_1kib))));
    });

    let creds_64kib = creds_64kib_payload();
    group.throughput(Throughput::Bytes(creds_64kib.len() as u64));
    group.bench_function("scrub_64kib_credentials", |b| {
        b.iter(|| black_box(scrub(black_box(&creds_64kib))));
    });
    group.finish();

    let mut large = c.benchmark_group("m02_scrubber_20mib");
    large.sample_size(15);

    let sparse_20mib = sparse_20mib_payload();
    let mut sparse_out = String::with_capacity(sparse_20mib.len() + 64);
    large.throughput(Throughput::Bytes(sparse_20mib.len() as u64));
    large.bench_function("scrub_20mib_sparse", |b| {
        b.iter(|| {
            sparse_out.clear();
            black_box(scrub_into(black_box(&sparse_20mib), &mut sparse_out));
        });
    });

    let dense_20mib = dense_20mib_payload();
    large.throughput(Throughput::Bytes(dense_20mib.len() as u64));
    large.bench_function("scrub_20mib_dense", |b| {
        b.iter(|| black_box(scrub(black_box(&dense_20mib))));
    });
    large.finish();
}

fn run_utf16_scrub(input: &[u16], out: &mut [u16]) -> i32 {
    let mut out_len = 0i32;
    let mut changed = 0u8;
    vn_sensitive_data_scrub(
        input.as_ptr(),
        i32::try_from(input.len()).unwrap_or(i32::MAX),
        out.as_mut_ptr(),
        i32::try_from(out.len()).unwrap_or(i32::MAX),
        &raw mut out_len,
        &raw mut changed,
    )
}

fn bench_scrubber_utf16_ffi(c: &mut Criterion) {
    let mut group = c.benchmark_group("m02_scrubber_utf16_ffi");

    let ord_u16: Vec<u16> = ordinary_1kib_payload().encode_utf16().collect();
    let mut ord_out = vec![0u16; ord_u16.len() + 64];
    group.throughput(Throughput::Bytes((ord_u16.len() * 2) as u64));
    group.bench_function("scrub_1kib_ordinary_utf16", |b| {
        b.iter(|| black_box(run_utf16_scrub(black_box(&ord_u16), &mut ord_out)));
    });

    let cred_u16: Vec<u16> = creds_64kib_payload().encode_utf16().collect();
    let mut cred_out = vec![0u16; cred_u16.len() + 64];
    group.throughput(Throughput::Bytes((cred_u16.len() * 2) as u64));
    group.bench_function("scrub_64kib_credentials_utf16", |b| {
        b.iter(|| black_box(run_utf16_scrub(black_box(&cred_u16), &mut cred_out)));
    });
    group.finish();

    let mut large = c.benchmark_group("m02_scrubber_20mib_utf16_ffi");
    large.sample_size(15);

    let sparse_u16: Vec<u16> = sparse_20mib_payload().encode_utf16().collect();
    let mut sparse_out = vec![0u16; sparse_u16.len() + 64];
    large.throughput(Throughput::Bytes((sparse_u16.len() * 2) as u64));
    large.bench_function("scrub_20mib_sparse_utf16", |b| {
        b.iter(|| black_box(run_utf16_scrub(black_box(&sparse_u16), &mut sparse_out)));
    });

    let dense_u16: Vec<u16> = dense_20mib_payload().encode_utf16().collect();
    let mut dense_out = vec![0u16; dense_u16.len() + 64];
    large.throughput(Throughput::Bytes((dense_u16.len() * 2) as u64));
    large.bench_function("scrub_20mib_dense_utf16", |b| {
        b.iter(|| black_box(run_utf16_scrub(black_box(&dense_u16), &mut dense_out)));
    });
    large.finish();
}

fn bench_runtime_log_enqueue_10k(c: &mut Criterion) {
    let bench_dir = std::env::temp_dir().join("vnotch-bench-runtime-log");
    let _ = fs::remove_dir_all(&bench_dir);
    let _ = fs::create_dir_all(&bench_dir);
    if let Ok(engine) = RuntimeLogEngine::create(&bench_dir.join("bench.log"), LogLevel::Info, true)
    {
        c.bench_function("m02_runtime_log_enqueue_10k", |b| {
            b.iter(|| {
                for _ in 0..10_000 {
                    black_box(engine.enqueue_scrubbed(
                        LogLevel::Info,
                        "BENCH",
                        black_box("request_id=42 elapsed=7ms ok"),
                    ));
                }
            });
        });
        let _ = engine.shutdown(5_000);
    }
    let _ = fs::remove_dir_all(&bench_dir);
}

fn bench_log_cas_8_threads(c: &mut Criterion, policy: &DiagnosticLogCapturePolicy) {
    c.bench_function("m02_log_try_capture_cas_8_threads", |b| {
        b.iter_custom(|iters| {
            let per_thread = iters.div_ceil(8).max(1);
            let total_ops = per_thread * 8;
            let start = Barrier::new(8);
            let done = Barrier::new(8);
            std::thread::scope(|scope| {
                for tid in 1..8i64 {
                    let start_ref = &start;
                    let done_ref = &done;
                    scope.spawn(move || {
                        let mut t = 10_000 + tid;
                        start_ref.wait();
                        for _ in 0..per_thread {
                            t = t.wrapping_add(1_000);
                            black_box(policy.try_capture(black_box(t)));
                        }
                        done_ref.wait();
                    });
                }
                let mut t = 10_000i64;
                start.wait();
                let t0 = Instant::now();
                for _ in 0..per_thread {
                    t = t.wrapping_add(1_000);
                    black_box(policy.try_capture(black_box(t)));
                }
                done.wait();
                let elapsed = t0.elapsed();
                let scaled_nanos = (elapsed.as_nanos() * u128::from(iters)) / u128::from(total_ops);
                Duration::from_nanos(u64::try_from(scaled_nanos).unwrap_or(u64::MAX))
            })
        });
    });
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
    bench_log_cas_8_threads(c, &policy);

    let locales = LocaleService::new(&[]);
    let _ = locales.set_language("vi");
    c.bench_function("m02_locale_lookup_get", |b| {
        b.iter(|| locales.get_with(black_box("common.close"), |s| black_box(s.len())));
    });

    bench_runtime_log_enqueue_10k(c);

    let payload_64mib = vec![0x5Au8; 64 * 1024 * 1024];
    let mut sha = c.benchmark_group("m02_sha256");
    sha.sample_size(10);
    sha.throughput(Throughput::Bytes(payload_64mib.len() as u64));
    sha.bench_function("sha256_64mib_stream", |b| {
        b.iter(|| {
            black_box(compute_bufread_sha256_hex(Cursor::new(black_box(
                &payload_64mib,
            ))))
        });
    });
    sha.finish();
}

criterion_group!(
    benches,
    bench_scrubber,
    bench_scrubber_utf16_ffi,
    bench_i18n_and_log
);
criterion_main!(benches);
