//! Criterion microbenchmarks for M13 Webcam (`vnotch-core::webcam` and `vnotch_rust`).
#![allow(
    missing_docs,
    reason = "criterion_group! macro generates an undocumented pub fn benches()"
)]
#![allow(
    clippy::undocumented_unsafe_blocks,
    reason = "Benchmark harness calls FFI exports with pinned aligned slices"
)]

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use vnotch_core::webcam::{CpuPublishRequest, WebcamFrameSlot};
use vnotch_rust::{
    VnWebcamPlaneCopyRequest, VnWebcamPlaneDesc, vn_webcam_convert_gray8_to_bgra8,
    vn_webcam_convert_nv12_to_bgra8, vn_webcam_convert_rgb_in_place,
    vn_webcam_convert_rgb24_to_bgra8, vn_webcam_convert_yuy2_to_bgra8,
    vn_webcam_validate_and_copy_plane,
};

fn low_u8(v: usize) -> u8 {
    u8::try_from(v & 0xFF).unwrap_or(0)
}

fn seeded_nv12(w: usize, h: usize) -> Vec<u8> {
    let px = w * h;
    let mut buf = vec![0u8; px + px / 2];
    for (i, slot) in buf[..px].iter_mut().enumerate() {
        *slot = low_u8(16 + ((i * 5) % 220));
    }
    for i in (px..buf.len()).step_by(2) {
        buf[i] = low_u8(32 + ((i * 3) % 192));
        buf[i + 1] = low_u8(48 + ((i * 7) % 192));
    }
    buf
}

fn seeded_yuy2(pixels: usize) -> Vec<u8> {
    let mut buf = vec![0u8; pixels * 2];
    for i in (0..pixels).step_by(2) {
        let o = i * 2;
        buf[o] = low_u8(16 + ((i * 3) % 220));
        buf[o + 1] = low_u8(40 + ((i * 7) % 180));
        if o + 3 < buf.len() {
            buf[o + 2] = low_u8(16 + (((i + 1) * 3) % 220));
            buf[o + 3] = low_u8(50 + ((i * 11) % 180));
        }
    }
    buf
}

fn bench_nv12(c: &mut Criterion) {
    let nv12_1080 = seeded_nv12(1920, 1080);
    let mut dst_1080 = vec![0u8; 1920 * 1080 * 4];
    c.bench_function("m13_nv12_to_bgra8_1080p", |b| {
        b.iter(|| {
            let rc = vn_webcam_convert_nv12_to_bgra8(
                black_box(nv12_1080.as_ptr()),
                1920,
                1080,
                dst_1080.as_mut_ptr(),
            );
            black_box((rc, dst_1080[0]));
        });
    });

    let nv12_480 = seeded_nv12(640, 480);
    let mut dst_480 = vec![0u8; 640 * 480 * 4];
    c.bench_function("m13_nv12_to_bgra8_640x480", |b| {
        b.iter(|| {
            let rc = vn_webcam_convert_nv12_to_bgra8(
                black_box(nv12_480.as_ptr()),
                640,
                480,
                dst_480.as_mut_ptr(),
            );
            black_box((rc, dst_480[0]));
        });
    });
}

fn bench_yuy2(c: &mut Criterion) {
    let yuy2_1080 = seeded_yuy2(1920 * 1080);
    let mut dst_1080 = vec![0u8; 1920 * 1080 * 4];
    c.bench_function("m13_yuy2_to_bgra8_1080p", |b| {
        b.iter(|| {
            let rc = vn_webcam_convert_yuy2_to_bgra8(
                black_box(yuy2_1080.as_ptr()),
                1920 * 1080,
                dst_1080.as_mut_ptr(),
            );
            black_box((rc, dst_1080[0]));
        });
    });

    let yuy2_480 = seeded_yuy2(640 * 480);
    let mut dst_480 = vec![0u8; 640 * 480 * 4];
    c.bench_function("m13_yuy2_to_bgra8_640x480", |b| {
        b.iter(|| {
            let rc = vn_webcam_convert_yuy2_to_bgra8(
                black_box(yuy2_480.as_ptr()),
                640 * 480,
                dst_480.as_mut_ptr(),
            );
            black_box((rc, dst_480[0]));
        });
    });
}

fn bench_rgb_and_gray_1080p(c: &mut Criterion) {
    const PIXELS_1080P: usize = 1920 * 1080;
    let gray: Vec<u8> = (0..PIXELS_1080P).map(|i| low_u8(i * 13)).collect();
    let mut dst = vec![0u8; PIXELS_1080P * 4];
    c.bench_function("m13_gray8_to_bgra8_1080p", |b| {
        b.iter(|| {
            let rc = vn_webcam_convert_gray8_to_bgra8(
                black_box(gray.as_ptr()),
                1920 * 1080,
                dst.as_mut_ptr(),
            );
            black_box((rc, dst[0]));
        });
    });

    let rgb24: Vec<u8> = (0..PIXELS_1080P * 3).map(|i| low_u8(i * 7)).collect();
    let rgb24_px_i32 = i32::try_from(PIXELS_1080P).unwrap_or(0);
    c.bench_function("m13_rgb24_to_bgra8_1080p", |b| {
        b.iter(|| {
            let rc = vn_webcam_convert_rgb24_to_bgra8(
                black_box(rgb24.as_ptr()),
                rgb24_px_i32,
                0,
                dst.as_mut_ptr(),
            );
            black_box((rc, dst[0]));
        });
    });

    let mut rgba: Vec<u8> = (0..PIXELS_1080P * 4).map(|i| low_u8(i * 11)).collect();
    let len_i32 = i32::try_from(rgba.len()).unwrap_or(i32::MAX);
    c.bench_function("m13_rgb_in_place_1080p_rgba_straight", |b| {
        b.iter(|| {
            let rc = vn_webcam_convert_rgb_in_place(black_box(rgba.as_mut_ptr()), len_i32, 1, 1);
            black_box((rc, rgba[0]));
        });
    });
}

fn bench_plane_copy_strided(c: &mut Criterion) {
    let src_stride = 640 * 4 + 16;
    let dst_pitch = 640 * 4 + 32;
    let src = vec![0x5Au8; 480 * src_stride];
    let mut dst = vec![0u8; 480 * dst_pitch];
    let desc = VnWebcamPlaneDesc {
        width: 640,
        height: 480,
        start_index: 0,
        stride: i32::try_from(src_stride).unwrap_or(0),
        buffer_capacity: u32::try_from(src.len()).unwrap_or(0),
    };
    let ffi_req = VnWebcamPlaneCopyRequest {
        src: src.as_ptr(),
        desc,
        src_cap: u32::try_from(src.len()).unwrap_or(0),
        format: 0,
        alpha_mode: 0,
        dst: dst.as_mut_ptr(),
        dst_pitch: i32::try_from(dst_pitch).unwrap_or(0),
        reserved: 0,
    };
    c.bench_function("m13_validate_and_copy_plane_strided_640x480", |b| {
        b.iter(|| {
            let rc = vn_webcam_validate_and_copy_plane(black_box(&raw const ffi_req));
            black_box((rc, dst[0]));
        });
    });
}

fn bench_plane_copy_nv12(c: &mut Criterion) {
    let nv12_src = seeded_nv12(640, 480);
    let mut nv12_dst = vec![0u8; 640 * 480 * 4];
    let desc = VnWebcamPlaneDesc {
        width: 640,
        height: 480,
        start_index: 0,
        stride: 640,
        buffer_capacity: u32::try_from(nv12_src.len()).unwrap_or(0),
    };
    let ffi_req = VnWebcamPlaneCopyRequest {
        src: nv12_src.as_ptr(),
        desc,
        src_cap: u32::try_from(nv12_src.len()).unwrap_or(0),
        format: 5,
        alpha_mode: 0,
        dst: nv12_dst.as_mut_ptr(),
        dst_pitch: 640 * 4,
        reserved: 0,
    };
    c.bench_function("m13_validate_and_copy_plane_nv12_640x480", |b| {
        b.iter(|| {
            let rc = vn_webcam_validate_and_copy_plane(black_box(&raw const ffi_req));
            black_box((rc, nv12_dst[0]));
        });
    });
}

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

criterion_group!(
    benches,
    bench_nv12,
    bench_yuy2,
    bench_rgb_and_gray_1080p,
    bench_plane_copy_strided,
    bench_plane_copy_nv12,
    bench_frame_slot
);
criterion_main!(benches);
