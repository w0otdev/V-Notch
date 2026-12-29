//! Criterion microbenchmarks for M12 Glass GPU (`vnotch-core::glass`).
#![allow(
    missing_docs,
    reason = "criterion_group! macro generates an undocumented pub fn benches()"
)]

use std::hint::black_box;

use criterion::measurement::WallTime;
use criterion::{BenchmarkGroup, Criterion, criterion_group, criterion_main};
use vnotch_core::glass::{
    BackdropSampleRect, DynamicFresnelInput, GlassInteractionState, GlassMapParams,
    HorizontalBlurRegion, RefractGatherConfig, RefractionLutParams, UploadDeltaRequest,
    VerticalBlurRegion, box_blur_horizontal, box_blur_vertical, build_refraction_lut,
    build_refraction_rows, build_refraction_rows_parallel, compute_cpu_rim_opacities,
    copy_changed_rows, frame_fingerprint_fnv1a, frame_hash_128, generate_micro_grain_pbgra32,
    refract_gather, sample_backdrop_optics, step_dynamic_fresnel,
};
use vnotch_rust::simd::glass::{
    box_blur_horizontal_fast, box_blur_vertical_fast, copy_changed_rows_fast,
    frame_fingerprint_fnv1a_fast, frame_hash_128_fast, generate_micro_grain_pbgra32_fast,
    refract_gather_fast,
};

const W: i32 = 512;
const H: i32 = 128;
const PIXELS: usize = 512 * 128;
const BGRA_BYTES: usize = PIXELS * 4;

fn seed_bgra(seed: u8) -> Vec<u8> {
    let mut out = vec![0u8; BGRA_BYTES];
    for (i, slot) in out.iter_mut().enumerate() {
        let mixed = ((i.wrapping_mul(131)) ^ usize::from(seed).wrapping_mul(17)) & 0xFF;
        *slot = u8::try_from(mixed).unwrap_or(0);
    }
    out
}

fn default_map_params() -> GlassMapParams {
    GlassMapParams {
        out_w: W,
        out_h: H,
        src_w: W + 48,
        src_h: H + 48,
        margin: 24,
        notch_w: 440,
        notch_h: 96,
        notch_off_x: 36,
        notch_off_y: 16,
        capture_shift_x: 0,
        capture_shift_y: 0,
        out_scale: 1.0,
        top_corner_radius: 18.0,
        bottom_corner_radius: 26.0,
        edge_bend: 1.65,
        chromatic_aberration: 0.56,
        distortion: 0.32,
        f_power: 4.0,
        refraction_a: 0.65,
        refraction_b: 0.92,
        refraction_c: 0.14,
        refraction_d: 0.25,
        refraction: 1.0,
        z_radius: 0.35,
        bevel_mode: 1,
    }
}

fn bench_hashing(group: &mut BenchmarkGroup<'_, WallTime>) {
    let bgra = seed_bgra(19);
    group.bench_function("m12_frame_hash_128_256k", |b| {
        b.iter(|| black_box(frame_hash_128_fast(black_box(&bgra))));
    });
    group.bench_function("m12_core_frame_hash_128_256k", |b| {
        b.iter(|| black_box(frame_hash_128(black_box(&bgra))));
    });
    group.bench_function("m12_frame_fingerprint_512x128", |b| {
        b.iter(|| black_box(frame_fingerprint_fnv1a_fast(black_box(&bgra), W, H)));
    });
    group.bench_function("m12_core_frame_fingerprint_512x128", |b| {
        b.iter(|| black_box(frame_fingerprint_fnv1a(black_box(&bgra), W, H)));
    });
}

fn bench_box_blur(group: &mut BenchmarkGroup<'_, WallTime>) {
    let src = seed_bgra(41);
    let mut tmp = vec![0u8; BGRA_BYTES];
    let mut dst = vec![0u8; BGRA_BYTES];
    let h_reg = HorizontalBlurRegion {
        w: W,
        radius: 12,
        y0: 0,
        y1: H,
    };
    let v_reg = VerticalBlurRegion {
        w: W,
        h: H,
        radius: 12,
        x0: 0,
        x1: W,
    };

    group.bench_function("m12_box_blur_horiz_512x128_r12", |b| {
        b.iter(|| black_box(box_blur_horizontal_fast(black_box(&src), &mut tmp, h_reg)));
    });
    group.bench_function("m12_core_box_blur_horiz_512x128_r12", |b| {
        b.iter(|| black_box(box_blur_horizontal(black_box(&src), &mut tmp, h_reg)));
    });
    let _ = box_blur_horizontal_fast(&src, &mut tmp, h_reg);
    group.bench_function("m12_box_blur_vert_512x128_r12", |b| {
        b.iter(|| black_box(box_blur_vertical_fast(black_box(&tmp), &mut dst, v_reg)));
    });
    group.bench_function("m12_core_box_blur_vert_512x128_r12", |b| {
        b.iter(|| black_box(box_blur_vertical(black_box(&tmp), &mut dst, v_reg)));
    });
}

fn bench_refraction_rows(
    group: &mut BenchmarkGroup<'_, WallTime>,
    params: &GlassMapParams,
    lut: &[f64],
    map: &mut [i32],
) {
    group.bench_function("m12_refraction_rows_512x128", |b| {
        b.iter(|| black_box(build_refraction_rows(black_box(params), lut, (0, H), map)));
    });
    group.bench_function("m12_refraction_rows_parallel_512x128", |b| {
        b.iter(|| black_box(build_refraction_rows_parallel(black_box(params), lut, map)));
    });
}

fn bench_refraction(group: &mut BenchmarkGroup<'_, WallTime>) {
    let params = default_map_params();
    let lut_params = RefractionLutParams {
        f_power: params.f_power,
        refraction_a: params.refraction_a,
        refraction_b: params.refraction_b,
        refraction_c: params.refraction_c,
        refraction_d: params.refraction_d,
    };
    let mut lut = vec![0.0; 512];
    group.bench_function("m12_refraction_lut_512", |b| {
        b.iter(|| black_box(build_refraction_lut(black_box(lut_params), &mut lut)));
    });
    let _ = build_refraction_lut(lut_params, &mut lut);
    let mut map = vec![0i32; PIXELS * 6];
    bench_refraction_rows(group, &params, &lut, &mut map);
    let _ = build_refraction_rows(&params, &lut, (0, H), &mut map);
    bench_refract_gather(group, &params, &map);
}

fn bench_refract_gather_cases(
    group: &mut BenchmarkGroup<'_, WallTime>,
    src: &[u8],
    map: &[i32],
    cfg: RefractGatherConfig,
) {
    let mut dst = vec![0u8; BGRA_BYTES];
    group.bench_function("m12_refract_gather_512x128", |b| {
        b.iter(|| {
            black_box(refract_gather_fast(
                black_box(src),
                &mut dst,
                black_box(map),
                cfg,
            ))
        });
    });
    group.bench_function("m12_core_refract_gather_512x128", |b| {
        b.iter(|| {
            black_box(refract_gather(
                black_box(src),
                &mut dst,
                black_box(map),
                cfg,
            ))
        });
    });
    let raw_cfg = RefractGatherConfig {
        adjust_color: false,
        ..cfg
    };
    group.bench_function("m12_refract_gather_raw_512x128", |b| {
        b.iter(|| {
            black_box(refract_gather_fast(
                black_box(src),
                &mut dst,
                black_box(map),
                raw_cfg,
            ))
        });
    });
}

fn bench_refract_gather(
    group: &mut BenchmarkGroup<'_, WallTime>,
    params: &GlassMapParams,
    map: &[i32],
) {
    let src_bytes = usize::try_from((params.src_w * params.src_h) * 4).unwrap_or(0);
    let src = vec![0x7Au8; src_bytes];
    let cfg = RefractGatherConfig {
        src_stride: params.src_w * 4,
        start_pixel: 0,
        end_pixel: i32::try_from(PIXELS).unwrap_or(0),
        adjust_color: true,
        sat_factor: 1.15,
        bright_add: 4.0,
    };
    bench_refract_gather_cases(group, &src, map, cfg);
}

fn bench_optics_and_interaction(group: &mut BenchmarkGroup<'_, WallTime>) {
    let dib = seed_bgra(77);
    let rect = BackdropSampleRect {
        src_w: W,
        src_h: H,
        sample_x: 32,
        sample_y: 8,
        sample_w: 448,
        sample_h: 96,
    };
    group.bench_function("m12_backdrop_optics_8x8", |b| {
        b.iter(|| black_box(sample_backdrop_optics(black_box(&dib), black_box(rect))));
    });
    let mut state = GlassInteractionState {
        target_x: 0.8,
        target_y: 0.35,
        active_target: 1.0,
        press_target: 0.6,
        ..Default::default()
    };
    group.bench_function("m12_interaction_advance_6spring", |b| {
        b.iter(|| black_box(state.advance(black_box(1.0 / 120.0))));
    });
    bench_binder_step(group);
}

fn bench_binder_step(group: &mut BenchmarkGroup<'_, WallTime>) {
    let fresnel_in = DynamicFresnelInput {
        now_ticks: 1_000_000,
        last_ticks: 916_667,
        active_fresnel_level: 0.72,
        light_x: 0.68,
        light_y: 0.22,
        contrast: 0.55,
        optic_rgb: [120, 140, 160],
        cur_x: 0.5,
        cur_y: 0.1,
        cur_contrast: 0.4,
        cur_tint_rgb: [110, 125, 145],
    };
    group.bench_function("m12_binder_step", |b| {
        b.iter(|| {
            let rim = compute_cpu_rim_opacities(0.5, 0.7, 0.8, 0.4);
            let step = step_dynamic_fresnel(black_box(fresnel_in));
            black_box((rim, step))
        });
    });
}

fn bench_upload_delta_half_dirty(
    group: &mut BenchmarkGroup<'_, WallTime>,
    src: &[u8],
    req: UploadDeltaRequest,
    half_start: usize,
) {
    let mut dirty_fast = src.to_vec();
    group.bench_function("m12_upload_delta_512x128_half_dirty", |b| {
        b.iter(|| {
            dirty_fast[half_start..].fill(0xAA);
            black_box(copy_changed_rows_fast(black_box(src), &mut dirty_fast, req))
        });
    });
    let mut dirty_core = src.to_vec();
    group.bench_function("m12_core_upload_delta_512x128_half_dirty", |b| {
        b.iter(|| {
            dirty_core[half_start..].fill(0xAA);
            black_box(copy_changed_rows(black_box(src), &mut dirty_core, req))
        });
    });
}

fn bench_upload_delta(group: &mut BenchmarkGroup<'_, WallTime>) {
    let row_bytes = W * 4;
    let src = seed_bgra(11);
    let mut same_fast = src.clone();
    let mut same_core = src.clone();
    let req = UploadDeltaRequest {
        source_stride: row_bytes,
        destination_stride: row_bytes,
        row_bytes,
        height: H,
    };
    group.bench_function("m12_upload_delta_512x128_unchanged", |b| {
        b.iter(|| black_box(copy_changed_rows_fast(black_box(&src), &mut same_fast, req)));
    });
    group.bench_function("m12_core_upload_delta_512x128_unchanged", |b| {
        b.iter(|| black_box(copy_changed_rows(black_box(&src), &mut same_core, req)));
    });
    let half_start = usize::try_from(H / 2 * row_bytes).unwrap_or(0);
    bench_upload_delta_half_dirty(group, &src, req, half_start);
}

fn bench_grain(group: &mut BenchmarkGroup<'_, WallTime>) {
    let mut tile = vec![0u32; 256 * 256];
    group.bench_function("m12_generate_micro_grain_256x256", |b| {
        b.iter(|| {
            generate_micro_grain_pbgra32_fast(&mut tile, black_box(1337));
            black_box(tile[1024])
        });
    });
    group.bench_function("m12_core_generate_micro_grain_256x256", |b| {
        b.iter(|| {
            generate_micro_grain_pbgra32(&mut tile, black_box(1337));
            black_box(tile[1024])
        });
    });
}

fn m12_benches(c: &mut Criterion) {
    let mut group = c.benchmark_group("m12_glass");
    bench_hashing(&mut group);
    bench_box_blur(&mut group);
    bench_refraction(&mut group);
    bench_optics_and_interaction(&mut group);
    bench_upload_delta(&mut group);
    bench_grain(&mut group);
    group.finish();
}

criterion_group!(benches, m12_benches);
criterion_main!(benches);
