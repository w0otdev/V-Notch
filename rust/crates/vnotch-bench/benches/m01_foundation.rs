//! Criterion benchmarks for M01 Foundation kernels anchored to `docs/migration/adr/m01-foundation.md`.

#![forbid(unsafe_code)]
#![allow(
    missing_docs,
    reason = "criterion_group! macro generates an undocumented pub fn benches()"
)]

use std::hint::black_box;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use vnotch_core::foundation::catalog::{CatalogKind, CatalogQuery, catalog_select};
use vnotch_core::foundation::markdown::{
    MarkdownOptions, markdown_build_ir, markdown_close_stream_spans_utf8,
};
use vnotch_core::foundation::math::{
    ProgressSpringState, bezier_samples, karaoke_progress, progress_spring_step,
};
use vnotch_core::foundation::numberflow::{NumberFlowPart, number_flow_split};
use vnotch_core::foundation::orb::{ORB_DOT_CAPACITY, OrbDot, OrbFrameKind, orb_write_frame};
use vnotch_core::foundation::particles::{
    DustParticle, DustRasterSurface, DustRngState, DustStepInput, dust_particles_init,
    dust_particles_rasterize_pbgra32, dust_particles_step,
};

fn build_mixed_markdown(target_bytes: usize) -> String {
    const CHUNK: &str = concat!(
        "## Stream Section\n\n",
        "Paragraph with **bold**, *italic*, ~~strike~~, `inline_code()`, and ",
        "[link](https://example.com/path).\n\n",
        "- [x] Completed task item\n",
        "- [ ] Pending item with `tag`\n\n",
        "> Quote line with **emphasis**\n\n",
        "| ColA | ColB |\n| :--- | ---: |\n| 123 | 456 |\n\n",
        "```rust\nlet x = 42;\n```\n\n",
    );
    let mut out = String::with_capacity(target_bytes + CHUNK.len());
    while out.len() < target_bytes {
        out.push_str(CHUNK);
    }
    out.truncate(target_bytes);
    out
}

fn build_spotify_catalog_64k() -> String {
    const ENTRY: &str = concat!(
        "{\"uri\":\"spotify:track:1111111111111111111111\",\"name\":\"Wrong Track\",",
        "\"artists\":[{\"name\":\"Other Artist\"}],\"durationMs\":210000},",
    );
    let mut out = String::with_capacity(66 * 1024);
    out.push_str("{\"tracks\":[");
    while out.len() < 63 * 1024 {
        out.push_str(ENTRY);
    }
    out.push_str(concat!(
        "{\"uri\":\"spotify:track:4cOdK2wGLETKBW3PvgPWqT\",",
        "\"name\":\"Never Gonna Give You Up\",",
        "\"artists\":[{\"name\":\"Rick Astley\"}],\"durationMs\":213000}",
        "]}",
    ));
    out
}

fn bench_math_and_particles(c: &mut Criterion) {
    let mut group = configured_group(c, "m01_math_particles");
    let mut bezier_out = [0.0f64; 257];
    group.bench_function("bezier_samples_256", |b| {
        b.iter(|| {
            let _ = bezier_samples(
                black_box(0.42),
                black_box(0.58),
                black_box(256),
                &mut bezier_out,
            );
            black_box(&bezier_out);
        });
    });

    let starts: Vec<f64> = (0..256).map(|i| f64::from(i) * 0.25).collect();
    let ends: Vec<f64> = (0..256).map(|i| f64::from(i) * 0.25 + 0.20).collect();
    let mut karaoke_out = vec![0.0f64; 256];
    group.bench_function("karaoke_progress_256", |b| {
        b.iter(|| {
            let _ = karaoke_progress(black_box(32.1), &starts, &ends, &mut karaoke_out);
            black_box(&karaoke_out);
        });
    });

    bench_progress_spring(&mut group);
    bench_dust_180(&mut group);
    group.finish();
}

fn bench_progress_spring(
    group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>,
) {
    let mut spring = ProgressSpringState {
        display_ratio: 0.25,
        target_ratio: 0.85,
        spring_target_ratio: 0.85,
        velocity: 0.4,
        settle_frames: 0,
    };
    group.bench_function("progress_spring_step", |b| {
        b.iter(|| {
            let settled = progress_spring_step(
                black_box(&mut spring),
                black_box(1.0 / 60.0),
                black_box(1.0),
                black_box(16.666),
            );
            spring.display_ratio = 0.25;
            black_box(settled);
        });
    });
}

fn bench_dust_180(group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>) {
    let mut particles = [DustParticle::default(); 180];
    let mut rng_state = DustRngState {
        rng_state: 42,
        r2_sequence: 0,
    };
    let active = dust_particles_init(&mut particles, 240.0, 40.0, &mut rng_state).unwrap_or(180);
    let input = DustStepInput {
        width: 240.0,
        height: 40.0,
        dt: 1.0 / 60.0,
        is_dissolving: false,
        dissolve_progress: 0.0,
        reform_progress: 1.0,
    };
    group.bench_function("dust_particles_step_180", |b| {
        b.iter(|| {
            dust_particles_step(&mut particles[..active], black_box(&input), &mut rng_state);
            black_box(particles[0].x);
        });
    });
    bench_dust_rasterize(group, &particles[..active]);
}

fn bench_dust_rasterize(
    group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>,
    particles: &[DustParticle],
) {
    let mut surface = vec![0u32; 240 * 40];
    let surf_spec = DustRasterSurface {
        pixel_width: 240,
        pixel_height: 40,
        stride_pixels: 240,
        dpi_scale: 1.0,
    };
    group.bench_function("dust_particles_rasterize_pbgra32_240x40", |b| {
        b.iter(|| {
            dust_particles_rasterize_pbgra32(black_box(particles), &mut surface, surf_spec);
            black_box(surface[120]);
        });
    });
}

fn bench_orb_and_numberflow(c: &mut Criterion) {
    let mut group = configured_group(c, "m01_orb_numberflow");
    bench_orb_frames(&mut group);
    let mut parts: Vec<NumberFlowPart> = Vec::with_capacity(64);
    group.bench_function("number_flow_split_64", |b| {
        b.iter(|| {
            number_flow_split(
                black_box("1,234.56 ms"),
                black_box("1,233.98 ms"),
                '.',
                &mut parts,
            );
            black_box(parts.len());
        });
    });
    group.finish();
}

fn bench_orb_frames(group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>) {
    let mut dots = [OrbDot::default(); ORB_DOT_CAPACITY];
    group.bench_function("orb_write_frame_composing", |b| {
        b.iter(|| {
            let count = orb_write_frame(
                OrbFrameKind::Composing,
                black_box(120.0),
                black_box(1.25),
                &mut dots,
            );
            let _ = black_box(count);
        });
    });
    group.bench_function("orb_write_frame_agent_solving", |b| {
        b.iter(|| {
            let count = orb_write_frame(
                OrbFrameKind::AgentSolving,
                black_box(120.0),
                black_box(2.35),
                &mut dots,
            );
            let _ = black_box(count);
        });
    });
}

fn bench_markdown_and_catalog(c: &mut Criterion) {
    let mut group = configured_group(c, "m01_markdown_catalog");
    bench_markdown_group(&mut group);
    bench_catalog_group(&mut group);
    group.finish();
}

fn bench_markdown_group(
    group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>,
) {
    let small_md = build_mixed_markdown(4096);
    let stream_unclosed = format!("{small_md}\n```rust\nlet pending = **bold");
    let large_md = build_mixed_markdown(64 * 1024);
    let opts = MarkdownOptions::default();

    group.bench_function("markdown_close_spans_4k", |b| {
        b.iter(|| {
            let closed = markdown_close_stream_spans_utf8(black_box(&stream_unclosed));
            black_box(closed);
        });
    });
    group.bench_function("markdown_parse_ir_4k", |b| {
        b.iter(|| {
            let _ = black_box(markdown_build_ir(black_box(&small_md), opts));
        });
    });
    group.bench_function("markdown_parse_ir_64k", |b| {
        b.iter(|| {
            let _ = black_box(markdown_build_ir(black_box(&large_md), opts));
        });
    });
}

fn bench_catalog_group(
    group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>,
) {
    let catalog_64k = build_spotify_catalog_64k();
    let query = CatalogQuery {
        title: "Never Gonna Give You Up",
        artist: "Rick Astley",
        album: "",
        target_ms: 213_000,
        context_bytes: &[],
        context_id: 0,
    };
    group.bench_function("catalog_select_64k", |b| {
        b.iter(|| {
            let res = catalog_select(
                black_box(catalog_64k.as_bytes()),
                CatalogKind::SpotifyGeneric,
                &query,
            );
            let _ = black_box(res);
        });
    });
}

fn bench_ffi_roundtrip(c: &mut Criterion) {
    let mut group = configured_group(c, "m01_ffi_roundtrip");
    group.bench_function("ffi_guard_destroy_noop", |b| {
        b.iter(|| {
            let rc = vnotch_rust::exports::m01::vn_orb_sequence_destroy(black_box(0));
            black_box(rc);
        });
    });
    group.bench_function("ffi_pod_orb_dots_alloc", |b| {
        b.iter(|| {
            let mut local_dots =
                [vnotch_rust::exports::m01::VnOrbDotPod::default(); ORB_DOT_CAPACITY];
            let mut core_dots = [OrbDot::default(); ORB_DOT_CAPACITY];
            let count = orb_write_frame(
                OrbFrameKind::AgentSolving,
                black_box(120.0),
                black_box(1.25),
                &mut core_dots,
            );
            if let Ok(n) = count {
                for (dst, src) in local_dots[..n].iter_mut().zip(&core_dots[..n]) {
                    dst.x = src.x;
                    dst.y = src.y;
                    dst.z = src.z;
                    dst.radius = src.radius;
                    dst.ink = src.ink;
                    dst.alpha = src.alpha;
                }
            }
            let _ = black_box((count, local_dots[0].x));
        });
    });
    group.finish();
}

fn configured_group<'a>(
    c: &'a mut Criterion,
    name: &str,
) -> criterion::BenchmarkGroup<'a, criterion::measurement::WallTime> {
    let mut group = c.benchmark_group(name);
    group.warm_up_time(Duration::from_secs(2));
    group.measurement_time(Duration::from_secs(5));
    group.sample_size(100);
    group
}

criterion_group!(
    benches,
    bench_math_and_particles,
    bench_orb_and_numberflow,
    bench_markdown_and_catalog,
    bench_ffi_roundtrip
);
criterion_main!(benches);
