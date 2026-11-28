//! Differential integration tests validating `vnotch-core::audio` against all 5 M07 golden datasets.
#![forbid(unsafe_code)]

use std::path::PathBuf;

use serde_json::Value;
use vnotch_core::audio::{
    AudioDeviceInfo, AudioMixerSnapshot, AudioSessionInfo, BAND_COUNT, BAR_COUNT, BarFrameBuffers,
    BarFrameInput, ComplexF32, FftEngine, GateEvalInput, InteractionGate, MixFormat, NOISE_CATALOG,
    NoisePreferences, SpectrumBandsConfig, VisualizerDspState, bar_frame, clamp_volume_scalar,
    classify_action_name, compute_display_targets, compute_hashes_str, compute_spectrum_bands,
    create_wave, decode_sample, mix_frames_to_mono, normalize_amplitude_f32, select_icon_glyph,
    sfx::WAVE_FLOAT_SCRATCH_LEN, step_spring, update_spectrum_ranges,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn load_golden(file_name: &str) -> Result<Value, Box<dyn std::error::Error>> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let path = manifest_dir
        .join("..")
        .join("..")
        .join("..")
        .join("Tests")
        .join("golden")
        .join("m07-audio-dsp")
        .join(file_name);
    let raw = std::fs::read_to_string(&path)?;
    Ok(serde_json::from_str(&raw)?)
}

fn jstr<'a>(val: &'a Value, key: &str) -> Result<&'a str, String> {
    val[key]
        .as_str()
        .ok_or_else(|| format!("missing string key '{key}'"))
}

fn jarr<'a>(val: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    val[key]
        .as_array()
        .ok_or_else(|| format!("missing array key '{key}'"))
}

fn jf64(val: &Value, key: &str) -> Result<f64, String> {
    val[key]
        .as_f64()
        .ok_or_else(|| format!("missing f64 key '{key}'"))
}

fn ji64(val: &Value, key: &str) -> Result<i64, String> {
    val[key]
        .as_i64()
        .ok_or_else(|| format!("missing i64 key '{key}'"))
}

fn ji32(val: &Value, key: &str) -> Result<i32, String> {
    ji64(val, key).and_then(|v| i32::try_from(v).map_err(|_| format!("out-of-range i32 '{key}'")))
}

fn ju32(val: &Value, key: &str) -> Result<u32, String> {
    val[key]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| format!("missing u32 key '{key}'"))
}

fn jbool(val: &Value, key: &str) -> Result<bool, String> {
    val[key]
        .as_bool()
        .ok_or_else(|| format!("missing bool key '{key}'"))
}

fn parse_special_f32(raw: &str) -> Result<f32, String> {
    match raw {
        "NaN" => Ok(f32::NAN),
        "Inf" => Ok(f32::INFINITY),
        "-Inf" => Ok(f32::NEG_INFINITY),
        _ => raw
            .parse::<f32>()
            .map_err(|e| format!("invalid f32 '{raw}': {e}")),
    }
}

fn parse_special_f64(raw: &str) -> Result<f64, String> {
    match raw {
        "NaN" => Ok(f64::NAN),
        "Inf" => Ok(f64::INFINITY),
        "-Inf" => Ok(f64::NEG_INFINITY),
        _ => raw
            .parse::<f64>()
            .map_err(|e| format!("invalid f64 '{raw}': {e}")),
    }
}

fn decode_hex(hex: &str) -> Result<Vec<u8>, String> {
    if !hex.len().is_multiple_of(2) {
        return Err(format!("odd hex length: {}", hex.len()));
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().as_chunks::<2>().0 {
        let s = std::str::from_utf8(pair).map_err(|e| e.to_string())?;
        let byte = u8::from_str_radix(s, 16).map_err(|e| e.to_string())?;
        out.push(byte);
    }
    Ok(out)
}

fn fnv1a_64_hex(bytes: &[u8]) -> String {
    let mut hash = 14_695_981_039_346_656_037_u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(1_099_511_628_211);
    }
    format!("{hash:016X}")
}

fn fill_chirp_input(samples: &mut [f32]) {
    #[allow(clippy::cast_precision_loss, reason = "n <= 4096")]
    let dur = (samples.len() as f64) / 48_000.0;
    for (i, dst) in samples.iter_mut().enumerate() {
        #[allow(clippy::cast_precision_loss, reason = "i < 4096")]
        let t = (i as f64) / 48_000.0;
        #[allow(clippy::cast_possible_truncation, reason = "matches C# (float) cast")]
        let v = (0.8
            * (2.0 * std::f64::consts::PI * (100.0 * t + 0.5 * (3900.0 / dur) * t * t)).sin())
            as f32;
        *dst = v;
    }
}

fn fill_multitone_input(samples: &mut [f32]) {
    for (i, dst) in samples.iter_mut().enumerate() {
        #[allow(clippy::cast_precision_loss, reason = "i < 4096")]
        let t = (i as f64) / 96_000.0;
        #[allow(clippy::cast_possible_truncation, reason = "matches C# (float) cast")]
        let v = (0.4 * (2.0 * std::f64::consts::PI * 50.0 * t).sin()
            + 0.35 * (2.0 * std::f64::consts::PI * 1000.0 * t).sin()
            + 0.25 * (2.0 * std::f64::consts::PI * 12_000.0 * t).sin()) as f32;
        *dst = v;
    }
}

fn build_golden_fft_input(kind: &str, n: usize) -> Result<Vec<f32>, String> {
    let mut samples = vec![0.0_f32; n];
    match kind {
        "sine_440" => {
            for (i, dst) in samples.iter_mut().enumerate() {
                #[allow(clippy::cast_precision_loss, reason = "i < 4096")]
                let i_f = i as f32;
                *dst = 0.75 * (2.0 * std::f32::consts::PI * 440.0 * i_f / 44_100.0).sin();
            }
        }
        "chirp_100_4000" => fill_chirp_input(&mut samples),
        "multitone_50_1k_12k" => fill_multitone_input(&mut samples),
        "silence" => {}
        "impulse_center" => samples[n / 2] = 1.0,
        _ => return Err(format!("unknown FFT input kind '{kind}'")),
    }
    Ok(samples)
}

fn build_golden_stream_pcm_stereo(frame_count: usize, sample_rate: i32) -> Vec<u8> {
    let mut pcm = vec![0u8; frame_count * 4];
    let sr = f64::from(sample_rate);
    for f in 0..frame_count {
        let mut s = 0.0_f64;
        if (512..1024).contains(&f) {
            #[allow(clippy::cast_precision_loss, reason = "f < 2048")]
            let t = ((f - 512) as f64) / sr;
            s = 0.4 * (2.0 * std::f64::consts::PI * 80.0 * t).sin()
                + 0.25 * (2.0 * std::f64::consts::PI * 3000.0 * t).sin();
        } else if (1024..1536).contains(&f) {
            #[allow(clippy::cast_precision_loss, reason = "f < 2048")]
            let t = ((f - 1024) as f64) / sr;
            s = 0.6 * (2.0 * std::f64::consts::PI * 60.0 * t).sin()
                + 0.35 * (2.0 * std::f64::consts::PI * 10_000.0 * t).sin();
        } else if f >= 1536 {
            #[allow(clippy::cast_precision_loss, reason = "f < 2048")]
            let t = ((f - 1536) as f64) / sr;
            s = 0.15 * (2.0 * std::f64::consts::PI * 440.0 * t).sin();
        }
        #[allow(
            clippy::cast_possible_truncation,
            reason = "clamped to [-32768, 32767]"
        )]
        let l = (s * 32_767.0).round_ties_even().clamp(-32_768.0, 32_767.0) as i16;
        #[allow(
            clippy::cast_possible_truncation,
            reason = "clamped to [-32768, 32767]"
        )]
        let r = (s * 0.8 * 32_767.0)
            .round_ties_even()
            .clamp(-32_768.0, 32_767.0) as i16;
        pcm[f * 4..f * 4 + 2].copy_from_slice(&l.to_le_bytes());
        pcm[f * 4 + 2..f * 4 + 4].copy_from_slice(&r.to_le_bytes());
    }
    pcm
}

fn assert_near(actual: f64, expected: f64, tol: f64, label: &str) {
    let diff = (actual - expected).abs();
    assert!(
        diff <= tol,
        "{label}: expected {expected}, got {actual} (diff {diff} > {tol})"
    );
}

fn verify_windowed_fft_case(engine: FftEngine, c: &Value) -> TestResult {
    let n = usize::try_from(ji32(c, "fftLength")?)?;
    let sample_rate = ji32(c, "sampleRate")?;
    let samples = build_golden_fft_input(jstr(c, "kind")?, n)?;
    let mut fft = vec![ComplexF32::default(); n];
    engine.windowed_fft(&samples, &mut fft)?;

    let (_, peak_bin) =
        fft[..=n / 2]
            .iter()
            .enumerate()
            .fold((-1.0_f64, 0usize), |best, (i, bin)| {
                let m = f64::from(bin.x) * f64::from(bin.x) + f64::from(bin.y) * f64::from(bin.y);
                if m > best.0 { (m, i) } else { best }
            });
    assert_eq!(peak_bin, usize::try_from(ji32(c, "peakBin")?)?);

    for b in jarr(c, "sampledBins")? {
        let idx = usize::try_from(ji32(b, "index")?)?;
        assert_near(
            f64::from(fft[idx].x),
            f64::from(f32::from_bits(ju32(b, "xBits")?)),
            1e-6,
            "fft.x",
        );
        assert_near(
            f64::from(fft[idx].y),
            f64::from(f32::from_bits(ju32(b, "yBits")?)),
            1e-6,
            "fft.y",
        );
    }
    verify_fft_case_bands(c, sample_rate, n, &fft)
}

fn verify_fft_case_bands(c: &Value, sample_rate: i32, n: usize, fft: &[ComplexF32]) -> TestResult {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "n <= 4096"
    )]
    let ranges = update_spectrum_ranges(sample_rate, n as i32, (n / 2) as i32)?;
    assert_eq!(ranges.last_bin, ji32(c, "lastBin")?);
    for (i, v) in jarr(c, "starts")?.iter().enumerate() {
        assert_eq!(ranges.starts[i], i32::try_from(v.as_i64().unwrap_or(-1))?);
    }
    for (i, v) in jarr(c, "ends")?.iter().enumerate() {
        assert_eq!(ranges.ends[i], i32::try_from(v.as_i64().unwrap_or(-1))?);
    }
    #[allow(clippy::cast_precision_loss, reason = "n <= 4096")]
    let scale = (2.0 / (n as f64)) * (2.0 / (n as f64));
    let (mut powers, mut energies) = (vec![0.0_f64; n / 2], [0.0_f64; BAND_COUNT]);
    let cfg = SpectrumBandsConfig {
        starts: &ranges.starts,
        ends: &ranges.ends,
        last_bin: ranges.last_bin,
        power_scale: scale,
    };
    compute_spectrum_bands(fft, &cfg, &mut powers, &mut energies)?;
    for (i, v) in jarr(c, "bandEnergyBits")?.iter().enumerate() {
        assert_near(
            energies[i],
            f64::from_bits(v.as_i64().unwrap_or(0).cast_unsigned()),
            1e-6,
            "bandEnergy",
        );
    }
    Ok(())
}

#[test]
fn fft_and_spectrum_golden_cases_match_within_tolerance() -> TestResult {
    let doc = load_golden("fft-and-spectrum-cases.json")?;
    let engine = *FftEngine::global();
    for c in jarr(&doc, "windowedFft")? {
        verify_windowed_fft_case(engine, c)?;
    }
    for r in jarr(&doc, "spectrumRangesMatrix")? {
        let ranges = update_spectrum_ranges(
            ji32(r, "sampleRate")?,
            ji32(r, "fftLength")?,
            ji32(r, "powersLength")?,
        )?;
        assert_eq!(ranges.last_bin, ji32(r, "lastBin")?);
        for (i, v) in jarr(r, "starts")?.iter().enumerate() {
            assert_eq!(ranges.starts[i], i32::try_from(v.as_i64().unwrap_or(-1))?);
        }
        for (i, v) in jarr(r, "ends")?.iter().enumerate() {
            assert_eq!(ranges.ends[i], i32::try_from(v.as_i64().unwrap_or(-1))?);
        }
    }
    Ok(())
}

#[test]
fn visualizer_stream_dsp_golden_cases_match_baseline() -> TestResult {
    let doc = load_golden("visualizer-stream-dsp-cases.json")?;

    for c in jarr(&doc, "decodeSample")? {
        let bytes = decode_hex(jstr(c, "bytesHex")?)?;
        let offset = usize::try_from(ji32(c, "offset")?)?;
        let sample = decode_sample(
            &bytes,
            offset,
            jbool(c, "isFloat")?,
            ji32(c, "bitsPerSample")?,
        )?;
        assert_eq!(sample.to_bits(), ju32(c, "expectedBits")?);
    }

    for c in jarr(&doc, "normalizeAmplitude")? {
        let amp = parse_special_f64(jstr(c, "amplitude")?)?;
        let actual = normalize_amplitude_f32(amp);
        assert_eq!(actual.to_bits(), ju32(c, "expectedBits")?);
    }

    verify_stream_cadence(&doc["streamCadence"])?;
    verify_hashes_spring_and_bar_frames(&doc)?;
    Ok(())
}

struct CadenceStep<'a> {
    frame_end: usize,
    rms: f32,
    energies: &'a [f64; BAND_COUNT],
    targets: &'a [f32; BAR_COUNT],
    dsp: &'a VisualizerDspState,
}

fn assert_slice_f64_near(actual: &[f64], expected: &[Value], tol: f64, label: &str) {
    for (i, v) in expected.iter().enumerate() {
        assert_near(actual[i], v.as_f64().unwrap_or(0.0), tol, label);
    }
}

fn assert_slice_f32_near(actual: &[f32], expected: &[Value], tol: f64, label: &str) {
    for (i, v) in expected.iter().enumerate() {
        assert_near(f64::from(actual[i]), v.as_f64().unwrap_or(0.0), tol, label);
    }
}

fn assert_cadence_step(step: &Value, actual: &CadenceStep<'_>) -> TestResult {
    assert_eq!(actual.frame_end, usize::try_from(ji32(step, "frameEnd")?)?);
    assert_near(
        f64::from(actual.rms),
        jf64(step, "rmsNormalized")?,
        1e-6,
        "rms",
    );
    assert_slice_f64_near(actual.energies, jarr(step, "energies")?, 1e-6, "energy");
    assert_slice_f32_near(actual.targets, jarr(step, "targets")?, 1e-5, "target");
    assert_near(actual.dsp.agc_peak, jf64(step, "agcPeak")?, 1e-5, "agcPeak");
    assert_near(
        actual.dsp.beat_accent,
        jf64(step, "beatAccent")?,
        1e-5,
        "beatAccent",
    );
    assert_near(
        actual.dsp.kick_accent,
        jf64(step, "kickAccent")?,
        1e-5,
        "kickAccent",
    );
    assert_near(
        actual.dsp.snare_accent,
        jf64(step, "snareAccent")?,
        1e-5,
        "snareAccent",
    );
    assert_slice_f64_near(
        &actual.dsp.role_peaks,
        jarr(step, "rolePeaks")?,
        1e-5,
        "rolePeak",
    );
    Ok(())
}

fn decode_cadence_mono(cadence: &Value, sr: i32) -> Result<Vec<f32>, Box<dyn std::error::Error>> {
    let pcm_stereo = build_golden_stream_pcm_stereo(2048, sr);
    let mut mono = vec![0.0_f32; 2048];
    assert_eq!(
        mix_frames_to_mono(
            &pcm_stereo,
            pcm_stereo.len(),
            MixFormat {
                channel_count: 2,
                bits_per_sample: 16,
                is_float: false
            },
            &mut mono
        )?,
        2048
    );
    let mono_bytes: Vec<u8> = mono.iter().flat_map(|s| s.to_le_bytes()).collect();
    assert_eq!(fnv1a_64_hex(&mono_bytes), jstr(cadence, "monoFnv1a64")?);
    Ok(mono)
}

struct CadenceState<'a> {
    ranges: vnotch_core::audio::SpectrumRanges,
    dsp: VisualizerDspState,
    ring: [f32; 512],
    fft: [ComplexF32; 512],
    powers: [f64; 256],
    targets: [f32; BAR_COUNT],
    pos: usize,
    rms_count: i32,
    rms_sum: f64,
    rms: f32,
    rms_window: i32,
    steps: &'a [Value],
    step_idx: usize,
}

impl CadenceState<'_> {
    fn step(&mut self, frame: usize, sample: f32) -> TestResult {
        self.ring[self.pos] = sample;
        self.pos += 1;
        self.rms_sum += f64::from(sample) * f64::from(sample);
        self.rms_count += 1;
        if self.rms_count >= self.rms_window {
            self.rms = normalize_amplitude_f32((self.rms_sum / f64::from(self.rms_count)).sqrt());
            (self.rms_sum, self.rms_count) = (0.0, 0);
        }
        if self.pos == 512 {
            self.pos = 0;
            FftEngine::global().windowed_fft(&self.ring, &mut self.fft)?;
            let mut energies = [0.0_f64; BAND_COUNT];
            let cfg = SpectrumBandsConfig {
                starts: &self.ranges.starts,
                ends: &self.ranges.ends,
                last_bin: self.ranges.last_bin,
                power_scale: (2.0 / 512.0) * (2.0 / 512.0),
            };
            compute_spectrum_bands(&self.fft, &cfg, &mut self.powers, &mut energies)?;
            compute_display_targets(&energies, self.rms, &mut self.dsp, &mut self.targets)?;
            let actual = CadenceStep {
                frame_end: frame + 1,
                rms: self.rms,
                energies: &energies,
                targets: &self.targets,
                dsp: &self.dsp,
            };
            assert_cadence_step(&self.steps[self.step_idx], &actual)?;
            self.step_idx += 1;
        }
        Ok(())
    }
}

fn verify_stream_cadence(cadence: &Value) -> TestResult {
    let (sr, rms_window) = (ji32(cadence, "sampleRate")?, ji32(cadence, "rmsWindow")?);
    let mono = decode_cadence_mono(cadence, sr)?;
    let mut dsp = VisualizerDspState::default();
    dsp.reset();
    let steps = jarr(cadence, "steps")?;
    let mut st = CadenceState {
        ranges: update_spectrum_ranges(sr, 512, 256)?,
        dsp,
        ring: [0.0; 512],
        fft: [ComplexF32::default(); 512],
        powers: [0.0; 256],
        targets: [0.0; BAR_COUNT],
        pos: 0,
        rms_count: 0,
        rms_sum: 0.0,
        rms: 0.0,
        rms_window,
        steps,
        step_idx: 0,
    };
    for (f, &m) in mono.iter().enumerate() {
        st.step(f, m)?;
    }
    assert_eq!(st.step_idx, steps.len());
    Ok(())
}

fn parse_bar_levels(bf: &Value) -> Result<[f32; BAR_COUNT], String> {
    let mut lvls = [0.0_f32; BAR_COUNT];
    for (i, jl) in jarr(bf, "levels")?.iter().enumerate() {
        #[allow(clippy::cast_possible_truncation, reason = "golden levels are f32")]
        let v = jl.as_f64().unwrap_or(0.0) as f32;
        lvls[i] = v;
    }
    Ok(lvls)
}

fn verify_bar_frame_case(
    bf: &Value,
    track_no_audio: &[u32; BAR_COUNT],
    track_floor: &[u32; BAR_COUNT],
) -> TestResult {
    let lvls = parse_bar_levels(bf)?;
    let (mut op, mut h, mut sm, mut so, mut dr) = (
        0.2_f64,
        [0.08_f64; BAR_COUNT],
        [0.08_f64; BAR_COUNT],
        [0.0_f64; BAR_COUNT],
        [0.0_f64; BAR_COUNT],
    );
    let input = BarFrameInput {
        state: ji32(bf, "state")?,
        dt: 0.016,
        total_sec: 1.25,
        has_fresh_audio: jbool(bf, "fresh")?,
        beat_accent: jf64(bf, "beatAccent")?,
        levels: &lvls,
        no_audio_hash: track_no_audio,
        floor_hash: track_floor,
    };
    let mut buffers = BarFrameBuffers {
        current_opacity: &mut op,
        current_heights: &mut h,
        smoothed_heights: &mut sm,
        sorted_heights: &mut so,
        draw_heights: &mut dr,
    };
    assert_eq!(bar_frame(&input, &mut buffers), jbool(bf, "settled")?);
    assert_near(op, jf64(bf, "opacity")?, 1e-12, "opacity");
    assert_slice_f64_near(&h, jarr(bf, "heights")?, 1e-12, "heights");
    assert_slice_f64_near(&sm, jarr(bf, "smoothed")?, 1e-12, "smoothed");
    assert_slice_f64_near(&so, jarr(bf, "sorted")?, 1e-12, "sorted");
    assert_slice_f64_near(&dr, jarr(bf, "draw")?, 1e-12, "draw");
    Ok(())
}

fn verify_hashes_spring_and_bar_frames(doc: &Value) -> TestResult {
    for c in jarr(doc, "computeHashes")? {
        let (mut no_audio, mut floor) = ([0u32; BAR_COUNT], [0u32; BAR_COUNT]);
        compute_hashes_str(jstr(c, "sid")?, &mut no_audio, &mut floor);
        for (i, v) in jarr(c, "noAudioHash")?.iter().enumerate() {
            assert_eq!(u64::from(no_audio[i]), v.as_u64().unwrap_or(u64::MAX));
        }
        for (i, v) in jarr(c, "floorHash")?.iter().enumerate() {
            assert_eq!(u64::from(floor[i]), v.as_u64().unwrap_or(u64::MAX));
        }
    }
    let spring = &doc["stepSpring"];
    let (mut sv, mut svel) = (0.0_f64, 0.0_f64);
    for s in jarr(spring, "steps")? {
        step_spring(&mut sv, &mut svel, 1.0, 0.016);
        assert_near(sv, jf64(s, "value")?, 1e-12, "spring.value");
        assert_near(svel, jf64(s, "velocity")?, 1e-12, "spring.velocity");
    }
    let (mut snap_v, mut snap_vel) = (0.9995_f64, 0.005_f64);
    step_spring(&mut snap_v, &mut snap_vel, 1.0, 0.016);
    assert_near(snap_v, jf64(spring, "snapValue")?, 1e-12, "snapValue");
    assert_near(
        snap_vel,
        jf64(spring, "snapVelocity")?,
        1e-12,
        "snapVelocity",
    );
    let (mut track_no_audio, mut track_floor) = ([0u32; BAR_COUNT], [0u32; BAR_COUNT]);
    compute_hashes_str("track-golden", &mut track_no_audio, &mut track_floor);
    for bf in jarr(doc, "barFrames")? {
        verify_bar_frame_case(bf, &track_no_audio, &track_floor)?;
    }
    Ok(())
}

fn verify_wave_header(w: &Value, buf: &[u8], len: usize) -> TestResult {
    assert_eq!(len, usize::try_from(ji32(w, "byteLen")?)?);
    assert_eq!(
        (&buf[0..4], &buf[8..16], &buf[36..40]),
        (
            b"RIFF".as_slice(),
            b"WAVEfmt ".as_slice(),
            b"data".as_slice()
        )
    );
    assert_eq!(
        u32::from_le_bytes(buf[4..8].try_into()?),
        ju32(w, "riffChunkSize")?
    );
    assert_eq!(
        u32::from_le_bytes(buf[24..28].try_into()?),
        ju32(w, "sampleRate")?
    );
    assert_eq!(
        u32::from_le_bytes(buf[40..44].try_into()?),
        ju32(w, "dataSize")?
    );
    assert_eq!((len - 44) / 2, usize::try_from(ji32(w, "sampleCount")?)?);
    Ok(())
}

fn verify_wave_case(
    w: &Value,
    buf: &mut [u8],
    scratch: &mut [f64; WAVE_FLOAT_SCRATCH_LEN],
) -> TestResult {
    let len = create_wave(ji32(w, "cue")?, ji32(w, "variant")?, buf, scratch)?;
    verify_wave_header(w, buf, len)?;
    let (mut min_s, mut max_s, mut peak_abs) = (i16::MAX, i16::MIN, 0i32);
    for &chunk in buf[44..len].as_chunks::<2>().0 {
        let s = i16::from_le_bytes(chunk);
        (min_s, max_s, peak_abs) = (min_s.min(s), max_s.max(s), peak_abs.max(i32::from(s).abs()));
    }
    assert_eq!(
        (i32::from(min_s), i32::from(max_s), peak_abs),
        (
            ji32(w, "minSample")?,
            ji32(w, "maxSample")?,
            ji32(w, "peakAbs")?
        )
    );
    for probe in jarr(w, "sampleProbes")? {
        let off = 44 + usize::try_from(ji32(probe, "index")?)? * 2;
        assert_eq!(
            i32::from(i16::from_le_bytes([buf[off], buf[off + 1]])),
            ji32(probe, "value")?
        );
    }
    assert_eq!(fnv1a_64_hex(&buf[..len]), jstr(w, "waveFnv1a64")?);
    Ok(())
}

#[test]
fn interaction_sounds_golden_cases_match_exact_bytes() -> TestResult {
    let doc = load_golden("interaction-sounds-cases.json")?;
    let mut buf = vec![0u8; 16_384];
    let mut scratch_vec = vec![0.0_f64; WAVE_FLOAT_SCRATCH_LEN];
    let scratch: &mut [f64; WAVE_FLOAT_SCRATCH_LEN] = (&mut *scratch_vec).try_into()?;
    for w in jarr(&doc, "waveSynthesis")? {
        verify_wave_case(w, &mut buf, scratch)?;
    }
    for cl in jarr(&doc, "classifyAction")? {
        assert_eq!(
            classify_action_name(jstr(cl, "name")?, jbool(cl, "isTabItem")?) as i32,
            ji32(cl, "expectedCue")?
        );
    }
    let mut gate = InteractionGate::default();
    gate.reset();
    for gs in jarr(&doc, "gateSequence")? {
        let dec = gate.evaluate(GateEvalInput {
            cue: ji32(gs, "cue")?,
            now_ms: ji64(gs, "nowMs")?,
            has_override: jbool(gs, "hasOverride")?,
            random: ju32(gs, "random")?,
        })?;
        assert_eq!(
            (dec.allow, dec.variant, dec.burst_count),
            (
                jbool(gs, "allow")?,
                ji32(gs, "variant")?,
                ji32(gs, "burstCount")?
            )
        );
    }
    Ok(())
}

fn verify_snapshot_structure_key(sc: &Value) -> TestResult {
    let sessions = jarr(sc, "sessions")?
        .iter()
        .map(|js| {
            Ok(AudioSessionInfo {
                process_id: ju32(js, "pid")?,
                display_name: String::new(),
                exe_path: None,
                raw_identifier: String::new(),
                volume: 0.5,
                is_muted: false,
                is_system_sounds: jbool(js, "isSystemSounds")?,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let parse_devs = |key: &str| -> Result<Vec<AudioDeviceInfo>, String> {
        jarr(sc, key)?
            .iter()
            .map(|d| {
                Ok(AudioDeviceInfo {
                    id: jstr(d, "id")?.to_owned(),
                    friendly_name: jstr(d, "name")?.to_owned(),
                    is_default: jbool(d, "isDefault")?,
                })
            })
            .collect()
    };
    let snap = AudioMixerSnapshot {
        output: parse_devs("outputs")?,
        input: parse_devs("inputs")?,
        sessions,
        ..AudioMixerSnapshot::default()
    };
    assert_eq!(snap.structure_key(), jstr(sc, "expectedStructureKey")?);
    Ok(())
}

#[test]
fn audio_mixer_and_white_noise_golden_cases_match_exact() -> TestResult {
    let mixer_doc = load_golden("audio-mixer-snapshot-cases.json")?;
    for g in jarr(&mixer_doc, "glyphSelection")? {
        assert_eq!(
            select_icon_glyph(parse_special_f32(jstr(g, "volume")?)?, jbool(g, "muted")?),
            ju32(g, "codepoint")?
        );
    }
    for sc in jarr(&mixer_doc, "snapshotStructureKeys")? {
        verify_snapshot_structure_key(sc)?;
    }
    let wn_doc = load_golden("white-noise-clamp-prefs-cases.json")?;
    for c in jarr(&wn_doc, "volumeClampScalar")? {
        let actual = clamp_volume_scalar(parse_special_f32(jstr(c, "input")?)?);
        #[allow(clippy::cast_possible_truncation, reason = "golden scalar is f32")]
        let expected = jf64(c, "expected")? as f32;
        assert_near(f64::from(actual), f64::from(expected), 1e-6, "clamp");
    }
    for (i, item) in jarr(&wn_doc, "catalog")?.iter().enumerate() {
        assert_eq!(
            (NOISE_CATALOG[i].kind, NOISE_CATALOG[i].loc_key),
            (ji32(item, "kind")?, jstr(item, "locKey")?)
        );
    }
    for pc in jarr(&wn_doc, "preferencesCases")? {
        let parsed = NoisePreferences::parse(jstr(pc, "content")?);
        assert_eq!(parsed.sync_with_timer, jbool(pc, "expectedSync")?);
        assert_near(
            f64::from(parsed.volume),
            jf64(pc, "expectedVolume")?,
            1e-5,
            "prefs.volume",
        );
    }
    Ok(())
}
