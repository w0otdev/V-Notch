//! Criterion micro-benchmark harness anchored to `docs/migration/01-test-baseline.md`.

#![forbid(unsafe_code)]

/// Smoke-test marker ensuring the benchmark library crate compiles cleanly.
#[must_use]
pub const fn benchmark_suite_version() -> u32 {
    1
}
