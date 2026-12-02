//! Criterion microbenchmarks for M13 Webcam (`vnotch-core::webcam`).
#![allow(
    missing_docs,
    reason = "criterion_group! macro generates an undocumented pub fn benches()"
)]

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use vnotch_core::webcam::{CpuPublishRequest, WebcamFrameSlot};

fn seeded_frame_slot() -> (WebcamFrameSlot, u64) {
    let mut slot = WebcamFrameSlot::new(30, false);
    let generation = slot.try_begin_start().unwrap_or(1);
    for idx in 0..2u64 {
        let req = CpuPublishRequest {
            generation,
            width: 640,
            height: 480,
            now_ns: idx * 50_000_000,
        };
        let _ = slot.publish_cpu_frame(req, |buf| {
            buf[0] = 0x11;
            Ok(())
        });
        let _ = slot.take_cpu_front();
        slot.release_cpu_lease();
    }
    (slot, generation)
}

fn bench_frame_slot(c: &mut Criterion) {
    let (mut slot, generation) = seeded_frame_slot();
    let mut ts = 100_000_000u64;
    c.bench_function("m13_frame_slot_publish_acquire_steady_state", |b| {
        b.iter(|| {
            ts += 40_000_000;
            let req = CpuPublishRequest {
                generation,
                width: 640,
                height: 480,
                now_ns: ts,
            };
            let ok = slot
                .publish_cpu_frame(req, |buf| {
                    buf[0] = 0x22;
                    Ok(())
                })
                .unwrap_or(false);
            if let Some((meta, bytes)) = slot.take_cpu_front() {
                black_box((meta.byte_len, bytes[0]));
                slot.release_cpu_lease();
            }
            black_box(ok);
        });
    });
}

criterion_group!(benches, bench_frame_slot);
criterion_main!(benches);
