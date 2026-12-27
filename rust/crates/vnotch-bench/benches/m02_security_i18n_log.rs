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
use vnotch_core::security::paths::paths_overlap;
use vnotch_core::security::scrubber::{scrub, scrub_into};
use vnotch_rust::exports::m02::{VnBufferTransformRequest, vn_sec_scrub_utf8};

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

fn run_utf8_scrub(input: &[u8], out: &mut [u8]) -> i32 {
    let mut out_len = 0u32;
    let mut changed = 0u8;
    let req = VnBufferTransformRequest {
        in_ptr: input.as_ptr(),
        out_buf: out.as_mut_ptr(),
        in_len: u32::try_from(input.len()).unwrap_or(u32::MAX),
        out_cap: u32::try_from(out.len()).unwrap_or(u32::MAX),
    };
    vn_sec_scrub_utf8(&raw const req, &raw mut out_len, &raw mut changed)
}

fn bench_scrubber_utf8_ffi(c: &mut Criterion) {
    let mut group = c.benchmark_group("m02_scrubber_utf8_ffi");

    let ord = ordinary_1kib_payload();
    let mut ord_out = vec![0u8; ord.len() + 64];
    group.throughput(Throughput::Bytes(ord.len() as u64));
    group.bench_function("scrub_1kib_ordinary_utf8", |b| {
        b.iter(|| black_box(run_utf8_scrub(black_box(ord.as_bytes()), &mut ord_out)));
    });

    let cred = creds_64kib_payload();
    let mut cred_out = vec![0u8; cred.len() + 64];
    group.throughput(Throughput::Bytes(cred.len() as u64));
    group.bench_function("scrub_64kib_credentials_utf8", |b| {
        b.iter(|| black_box(run_utf8_scrub(black_box(cred.as_bytes()), &mut cred_out)));
    });
    group.finish();

    let mut large = c.benchmark_group("m02_scrubber_20mib_utf8_ffi");
    large.sample_size(15);

    let sparse = sparse_20mib_payload();
    let mut sparse_out = vec![0u8; sparse.len() + 64];
    large.throughput(Throughput::Bytes(sparse.len() as u64));
    large.bench_function("scrub_20mib_sparse_utf8", |b| {
        b.iter(|| {
            black_box(run_utf8_scrub(
                black_box(sparse.as_bytes()),
                &mut sparse_out,
            ))
        });
    });

    let dense = dense_20mib_payload();
    let mut dense_out = vec![0u8; dense.len() + 64];
    large.throughput(Throughput::Bytes(dense.len() as u64));
    large.bench_function("scrub_20mib_dense_utf8", |b| {
        b.iter(|| black_box(run_utf8_scrub(black_box(dense.as_bytes()), &mut dense_out)));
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

fn bench_locale_hotpaths(c: &mut Criterion) {
    let locales = LocaleService::new(&[]);
    let _ = locales.set_language("vi");
    c.bench_function("m02_locale_lookup_get", |b| {
        b.iter(|| locales.get_with(black_box("common.close"), |s| black_box(s.len())));
    });
    c.bench_function("m02_locale_service_new", |b| {
        b.iter(|| {
            let svc = LocaleService::new(black_box(&[]));
            black_box(svc.get_with("common.close", str::len))
        });
    });
    c.bench_function("m02_locale_set_language_switch", |b| {
        let mut toggle = false;
        b.iter(|| {
            toggle = !toggle;
            let lang = if toggle { "ja" } else { "vi" };
            black_box(locales.set_language(black_box(lang)))
        });
    });
    c.bench_function("m02_locale_find_translations_cold", |b| {
        b.iter(|| {
            locales.release_translation_index();
            black_box(locales.find_translations(black_box("Close")))
        });
    });
}

fn bench_paths_overlap_hotpath(c: &mut Criterion) {
    c.bench_function("m02_paths_overlap_batch", |b| {
        let pairs = [
            (
                r"C:\Users\Alice\AppData\Local\V-Notch\",
                r"c:/users/alice/appdata/local/v-notch/logs/app.log",
            ),
            (
                r"C:\Users\Alice\AppData\Local\V-Notch",
                r"C:\Users\Alice\AppData\Local\V-Notch-Backup",
            ),
            (r"\\server\share\dir\", r"//SERVER/SHARE/dir/sub/file.txt"),
            (r"D:\Projects\V-Notch\rust", r"C:\Projects\V-Notch\rust"),
        ];
        b.iter(|| {
            let mut hits = 0usize;
            for &(a, c_path) in &pairs {
                hits += usize::from(paths_overlap(black_box(a), black_box(c_path)));
            }
            black_box(hits)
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
    bench_locale_hotpaths(c);
    bench_paths_overlap_hotpath(c);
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
    bench_scrubber_utf8_ffi,
    bench_i18n_and_log
);
criterion_main!(benches);
