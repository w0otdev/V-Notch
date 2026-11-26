//! Smoke benchmark verifying `criterion = "0.7"` compiles and runs without `cl.exe`.

#![forbid(unsafe_code)]
#![allow(
    missing_docs,
    reason = "criterion_group! macro generates an undocumented pub fn benches()"
)]

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use vnotch_core::VnCoreError;
use vnotch_rust::abi::VnStatus;
use vnotch_rust::handles::HandleRegistry;

fn bench_handle_acquire(c: &mut Criterion) {
    let registry = HandleRegistry::new();
    let Ok(handle) = registry.insert(42u64) else {
        return;
    };
    let status = VnStatus::from(&VnCoreError::Cancelled);
    black_box(status);
    c.bench_function("abi_smoke_handle_acquire", |b| {
        b.iter(|| {
            let lease = registry.acquire(black_box(handle));
            black_box(lease);
        });
    });
    let _removed = registry.remove(handle);
}

criterion_group!(benches, bench_handle_acquire);
criterion_main!(benches);
