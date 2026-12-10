//! Criterion microbenchmarks for M06 Imaging & Color (`vnotch-core::imaging`).
#![forbid(unsafe_code)]
#![allow(
    missing_docs,
    reason = "criterion_group! macro generates an undocumented pub fn benches()"
)]

use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use vnotch_core::imaging::CoreDetection;
use vnotch_core::imaging::artwork::detect_any_frame;
use vnotch_core::imaging::blur::{
    FastBlurParams, SubjectBlurParams, fast_blur_bgra32, subject_blur_bgra32,
};
use vnotch_core::imaging::palette::extract_advanced_palette;
use vnotch_core::imaging::pipeline::{
    DownscaleBlurParams, analyze_artwork_unified_with, downscale_fast_blur_bgra32,
};
use vnotch_core::imaging::smartcrop::preprocess::{MODEL_TENSOR_LEN, preprocess_bgra32};
use vnotch_core::imaging::smartcrop::saliency::compute_saliency_crop_rect;
use vnotch_core::imaging::smartcrop::yolox::{YOLOX_ANCHORS, YOLOX_CHANNELS, parse_yolox_and_nms};

fn seeded_opaque_bgra(width: usize, height: usize) -> Vec<u8> {
    let mut buf = vec![0u8; width * height * 4];
    let mut state: u64 = 19;
    for px in buf.as_chunks_mut::<4>().0 {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let bytes = state.to_le_bytes();
        *px = [bytes[4], bytes[5], bytes[6], 255];
    }
    buf
}

fn white_mat_artwork_bgra(width: usize, height: usize) -> Vec<u8> {
    let mut buf = vec![255u8; width * height * 4];
    for y in 120..(height - 120) {
        for x in 180..(width - 180) {
            let idx = (y * width + x) * 4;
            let [b, g, r] = u8_rgb_from_coord(x, y);
            buf[idx..idx + 4].copy_from_slice(&[b, g, r, 255]);
        }
    }
    buf
}

fn u8_rgb_from_coord(px: usize, py: usize) -> [u8; 3] {
    let red = u8::try_from((px * 3 + py) & 0xFF).unwrap_or(0);
    let green = u8::try_from((px + py * 5) & 0xFF).unwrap_or(0);
    let blue = u8::try_from((px ^ py) & 0xFF).unwrap_or(0);
    [blue, green, red]
}

fn make_yolox_tensor(candidate_count: usize) -> Vec<f32> {
    let mut buf = vec![0.0f32; YOLOX_ANCHORS * YOLOX_CHANNELS];
    for i in 0..candidate_count {
        let row = (i * 43) % 1508;
        let off = row * YOLOX_CHANNELS;
        buf[off] = 0.5;
        buf[off + 1] = 0.5;
        buf[off + 2] = 1.6;
        buf[off + 3] = 2.0;
        buf[off + 4] = 0.90;
        let class_idx = i % 20;
        let offset = f32::from(u8::try_from(i % 5).unwrap_or(0)) * 0.05;
        buf[off + 5 + class_idx] = 0.85 - offset;
    }
    buf
}

fn bench_palette(c: &mut Criterion) {
    let mut group = c.benchmark_group("m06_palette");
    let px64 = seeded_opaque_bgra(64, 64);
    group.throughput(Throughput::Elements(64 * 64));
    group.bench_function("m06_palette_64x64", |b| {
        b.iter(|| black_box(extract_advanced_palette(black_box(&px64), 64, 64, 64 * 4)));
    });

    let px256 = seeded_opaque_bgra(256, 256);
    group.throughput(Throughput::Elements(256 * 256));
    group.bench_function("m06_palette_256x256", |b| {
        b.iter(|| {
            black_box(extract_advanced_palette(
                black_box(&px256),
                256,
                256,
                256 * 4,
            ))
        });
    });
    group.finish();
}

fn bench_palette_avx2(c: &mut Criterion) {
    let mut group = c.benchmark_group("m06_palette_avx2");
    let px64 = seeded_opaque_bgra(64, 64);
    let px256 = seeded_opaque_bgra(256, 256);
    group.bench_function("m06_palette_64x64_avx2", |b| {
        b.iter(|| {
            black_box(vnotch_rust::simd::extract_palette_fast(
                black_box(&px64),
                64,
                64,
                64 * 4,
            ))
        });
    });
    group.bench_function("m06_palette_256x256_avx2", |b| {
        b.iter(|| {
            black_box(vnotch_rust::simd::extract_palette_fast(
                black_box(&px256),
                256,
                256,
                256 * 4,
            ))
        });
    });
    group.finish();
}

fn bench_preprocess(c: &mut Criterion) {
    let mut group = c.benchmark_group("m06_smartcrop_preprocess");
    let (w, h) = (2097, 1182);
    let px = white_mat_artwork_bgra(w, h);
    let mut tensor = vec![0.0f32; MODEL_TENSOR_LEN];
    group.throughput(Throughput::Bytes(u64::try_from(px.len()).unwrap_or(0)));
    group.bench_function("m06_smartcrop_preprocess_2097x1182", |b| {
        b.iter(|| {
            let dims = [2097, 1182, 2097 * 4];
            black_box(preprocess_bgra32(
                black_box(&px),
                dims,
                black_box(&mut tensor),
            ))
        });
    });
    group.finish();
}

fn bench_yolox_decode(c: &mut Criterion) {
    let mut group = c.benchmark_group("m06_yolox_decode_nms");
    let t32 = make_yolox_tensor(32);
    let t300 = make_yolox_tensor(300);
    let mut out = [CoreDetection::default(); 64];

    group.bench_function("m06_yolox_decode_nms_32", |b| {
        b.iter(|| {
            black_box(parse_yolox_and_nms(
                black_box(&t32),
                [2097, 1182],
                416.0 / 2097.0,
                black_box(&mut out),
            ))
        });
    });
    group.bench_function("m06_yolox_decode_nms_300", |b| {
        b.iter(|| {
            black_box(parse_yolox_and_nms(
                black_box(&t300),
                [2097, 1182],
                416.0 / 2097.0,
                black_box(&mut out),
            ))
        });
    });
    group.finish();
}

fn bench_fast_blur(c: &mut Criterion) {
    let mut group = c.benchmark_group("m06_fast_blur");
    let blur128_src = seeded_opaque_bgra(128, 128);
    let mut blur128_buf = blur128_src.clone();
    let mut blur128_scratch = vec![0u8; 128 * 128 * 4];
    group.bench_function("m06_fast_blur_128x128", |b| {
        b.iter(|| {
            blur128_buf.copy_from_slice(&blur128_src);
            black_box(fast_blur_bgra32(
                black_box(&mut blur128_buf),
                black_box(&mut blur128_scratch),
                FastBlurParams {
                    width: 128,
                    height: 128,
                    radius: 8,
                    passes: 2,
                    darken_factor: 0.72,
                },
            ))
        });
    });
    group.finish();
}

fn bench_subject_blur(c: &mut Criterion) {
    let mut group = c.benchmark_group("m06_subject_blur");
    let sub192_src = seeded_opaque_bgra(192, 192);
    let mut sub192_bg = sub192_src.clone();
    let mut sub192_subject = vec![0u8; 192 * 192 * 4];
    let mut sub192_scratch = vec![0u8; 192 * 192 * 4];
    group.bench_function("m06_subject_blur_192x192", |b| {
        b.iter(|| {
            sub192_bg.copy_from_slice(&sub192_src);
            black_box(subject_blur_bgra32(
                black_box(&mut sub192_bg),
                black_box(&mut sub192_subject),
                black_box(&mut sub192_scratch),
                SubjectBlurParams {
                    width: 192,
                    height: 192,
                    stride: 192 * 4,
                    center_x: 0.5,
                    center_y: 0.45,
                    sub_width: 0.35,
                    sub_height: 0.45,
                    bg_radius: 16,
                    sub_radius: 6,
                    bg_darken: 0.65,
                    sub_brighten: 1.15,
                },
            ))
        });
    });
    group.finish();
}

fn bench_heuristics(c: &mut Criterion) {
    let mut group = c.benchmark_group("m06_heuristics");
    let frame120 = white_mat_artwork_bgra(120, 120);
    group.bench_function("m06_frame_detect_120x120", |b| {
        b.iter(|| {
            black_box(detect_any_frame(
                black_box(&frame120),
                [120, 120],
                [1080, 1080],
            ))
        });
    });

    let sal96 = seeded_opaque_bgra(96, 96);
    group.bench_function("m06_saliency_96x96", |b| {
        b.iter(|| {
            black_box(compute_saliency_crop_rect(
                black_box(&sal96),
                [96, 96, 96 * 4],
                [1080, 1080],
                512,
            ))
        });
    });
    group.finish();
}

fn bench_unified_pipeline(c: &mut Criterion) {
    let mut group = c.benchmark_group("m06_unified_pipeline");
    let px512 = seeded_opaque_bgra(512, 512);
    group.bench_function("m06_analyze_artwork_unified_512x512_avx2", |b| {
        b.iter(|| {
            black_box(analyze_artwork_unified_with(
                black_box(&px512),
                [512, 512, 512 * 4],
                vnotch_rust::simd::extract_palette_fast,
            ))
        });
    });
    let mut dst128 = vec![0u8; 128 * 128 * 4];
    let params = DownscaleBlurParams {
        dst_width: 128,
        dst_height: 128,
        bg_radius: 8,
        sub_radius: 0,
        passes: 3,
        bg_darken: 0.96,
        sub_brighten: 1.0,
        subject_rect: [0.5, 0.5, 0.4, 0.4],
    };
    group.bench_function("m06_downscale_fast_blur_512_to_128", |b| {
        b.iter(|| {
            black_box(downscale_fast_blur_bgra32(
                black_box(&px512),
                [512, 512, 512 * 4],
                &mut dst128,
                &params,
            ))
        });
    });
    group.finish();
}

criterion_group!(
    benches,
    bench_palette,
    bench_palette_avx2,
    bench_preprocess,
    bench_yolox_decode,
    bench_fast_blur,
    bench_subject_blur,
    bench_heuristics,
    bench_unified_pipeline
);
criterion_main!(benches);
