//! Criterion benchmarks for M07 Audio DSP anchored to `docs/migration/adr/m07-audio-dsp.md`.
#![forbid(unsafe_code)]
#![allow(
    missing_docs,
    reason = "criterion_group! macro generates an undocumented pub fn benches()"
)]

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use vnotch_core::audio::noise::NoiseSynthParams;
use vnotch_core::audio::sfx::WAVE_FLOAT_SCRATCH_LEN;
use vnotch_core::audio::{
    BAND_COUNT, BAR_COUNT, ComplexF32, FftEngine, LoopbackFormat, MixFormat, NoiseKind,
    NoiseSynthPair, PacketSlice, SpectrumBandsConfig, VisualizerDspState, VisualizerStream,
    compute_display_targets, compute_spectrum_bands, create_wave, fft_forward, mix_frames_to_mono,
    update_spectrum_ranges,
};

fn build_stereo_f32_512() -> Vec<u8> {
    let mut pcm = Vec::with_capacity(512 * 8);
    for i in 0..512 {
        #[allow(clippy::cast_precision_loss, reason = "i < 512")]
        let fi = i as f32;
        let sample = 0.3 * (2.0 * std::f32::consts::PI * 16.0 * fi / 512.0).sin()
            + 0.1 * (2.0 * std::f32::consts::PI * 70.0 * fi / 512.0).sin();
        pcm.extend_from_slice(&sample.to_le_bytes());
        pcm.extend_from_slice(&sample.to_le_bytes());
    }
    pcm
}

fn bench_fft_sizes(c: &mut Criterion) {
    let mut group = c.benchmark_group("m07_fft_forward");
    for &n in &[512usize, 2048usize, 4096usize] {
        let mut bins = vec![ComplexF32::default(); n];
        for (i, slot) in bins.iter_mut().enumerate() {
            #[allow(clippy::cast_precision_loss, reason = "i <= 4096")]
            let fi = i as f32;
            *slot = ComplexF32 {
                x: (fi * 0.017).sin(),
                y: 0.0,
            };
        }
        group.bench_function(format!("n_{n}_scalar"), |b| {
            let mut scratch = bins.clone();
            b.iter(|| {
                scratch.copy_from_slice(&bins);
                let _ = fft_forward(black_box(&mut scratch));
            });
        });
        group.bench_function(format!("n_{n}_avx2"), |b| {
            let mut scratch = bins.clone();
            b.iter(|| {
                scratch.copy_from_slice(&bins);
                let _ = vnotch_rust::simd::fft_forward_fast(black_box(&mut scratch));
            });
        });
    }
    group.finish();
}

fn bench_dsp_512(c: &mut Criterion) {
    let pcm = build_stereo_f32_512();
    let ranges = update_spectrum_ranges(44_100, 512, 256).unwrap_or_default();
    let engine = *FftEngine::global();
    let fmt = MixFormat {
        channel_count: 2,
        bits_per_sample: 32,
        is_float: true,
    };
    let (mut mono, mut fft, mut powers) =
        ([0.0_f32; 512], [ComplexF32::default(); 512], [0.0_f64; 256]);
    let (mut energies, mut targets) = ([0.0_f64; BAND_COUNT], [0.0_f32; BAR_COUNT]);
    let mut dsp = VisualizerDspState::default();
    dsp.reset();
    let cfg = SpectrumBandsConfig {
        starts: &ranges.starts,
        ends: &ranges.ends,
        last_bin: ranges.last_bin,
        power_scale: (2.0 / 512.0) * (2.0 / 512.0),
    };
    c.bench_function("m07_audio_dsp/dsp_512_stereo_f32", |b| {
        b.iter(|| {
            let _ = mix_frames_to_mono(black_box(&pcm), pcm.len(), fmt, &mut mono);
            let _ = engine.windowed_fft(&mono, &mut fft);
            let _ = compute_spectrum_bands(&fft, &cfg, &mut powers, &mut energies);
            let _ = compute_display_targets(&energies, 0.25, &mut dsp, &mut targets);
            black_box(targets);
        });
    });
}

fn bench_stream_512(c: &mut Criterion) {
    let pcm = build_stereo_f32_512();
    let mut stream = VisualizerStream::new(44_100);
    let stream_fmt = LoopbackFormat {
        sample_rate: 44_100,
        channels: 2,
        bits_per_sample: 32,
        is_float: true,
    };
    let mut now_ms = 1_000_u64;
    c.bench_function("m07_audio_dsp/visualizer_stream_process_512", |b| {
        b.iter(|| {
            now_ms = now_ms.wrapping_add(11);
            let packet = PacketSlice {
                data: Some(black_box(&pcm)),
                frames: 512,
                block_align: 8,
            };
            black_box(stream.process_packet(packet, &stream_fmt, now_ms));
        });
    });
}

fn bench_sfx_and_noise(c: &mut Criterion) {
    let mut group = c.benchmark_group("m07_sfx_and_noise");
    let mut wave_buf = vec![0u8; 16_384];
    let mut scratch_vec = vec![0.0_f64; WAVE_FLOAT_SCRATCH_LEN];
    group.bench_function("interaction_create_wave_10_cues", |b| {
        b.iter(|| {
            if let Ok(scratch) =
                <&mut [f64] as TryInto<&mut [f64; WAVE_FLOAT_SCRATCH_LEN]>>::try_into(
                    &mut scratch_vec,
                )
            {
                for cue in 0..10 {
                    let _ = create_wave(cue, 0, &mut wave_buf, scratch);
                }
            }
            black_box(&wave_buf[..64]);
        });
    });

    let mut pair = NoiseSynthPair::new(NoiseKind::Pink, 0.45);
    let mut out_pcm = vec![0_i16; 1764 * 2];
    let params = NoiseSynthParams {
        want_on: true,
        want_kind: NoiseKind::Pink,
        want_volume: 0.45,
        fade_out_seconds: 1.0,
    };
    group.bench_function("noise_synth_pair_fill_1764", |b| {
        b.iter(|| {
            pair.fill_stereo_i16_buffer(black_box(&mut out_pcm), params);
            black_box(out_pcm[0]);
        });
    });
    group.finish();
}

fn bench_poll_spectrum(c: &mut Criterion) {
    let seqlock = vnotch_rust::sys::m07::seqlock::AudioLevelsSeqLock::new();
    seqlock.write(vnotch_rust::sys::m07::seqlock::AudioLevelsSnapshot {
        levels: [0.2, 0.4, 0.6, 0.3, 0.1],
        beat_accent: 0.25,
        timestamp_ms: 12_345,
        is_active: 1,
        has_fresh_audio: 1,
        reserved: [0; 6],
    });
    c.bench_function("m07_audio_dsp/audio_poll_spectrum_seqlock", |b| {
        b.iter(|| black_box(seqlock.read()));
    });
}

criterion_group!(
    benches,
    bench_fft_sizes,
    bench_dsp_512,
    bench_stream_512,
    bench_sfx_and_noise,
    bench_poll_spectrum
);
criterion_main!(benches);
