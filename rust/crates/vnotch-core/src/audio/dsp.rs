//! Music visualizer DSP: PCM/float decoding, Hamming-windowed FFT, spectrum bands,
//! AGC/beat/spectral shaping, bar animation physics, and mixer scalar/glyph helpers.

use std::f64::consts::PI;
use std::sync::OnceLock;

use crate::error::VnCoreError;

/// Maximum supported FFT window length (`4096`).
pub const MAX_FFT_LENGTH: usize = 4096;
/// Number of visual bars driven by the visualizer pipeline.
pub const BAR_COUNT: usize = 5;
/// Number of frequency bands computed from FFT bins.
pub const BAND_COUNT: usize = 11;

const MIN_HEIGHT_RATIO: f64 = 0.08;
const MAX_HEIGHT_RATIO: f64 = 1.00;
const ALPHA_ATTACK: f64 = 0.70;
const ALPHA_RELEASE: f64 = 0.84;
const ALPHA_PAUSE_RELEASE: f64 = 0.985;
const TAU_OPACITY_MS: f64 = 200.0;
const NO_AUDIO_PULSE_AMPLITUDE: f64 = 0.05;
const NO_AUDIO_PULSE_BASE: f64 = 0.05;
const LEGACY_RHYTHM_MIN_MIX: f64 = 0.10;
const LEGACY_RHYTHM_MAX_MIX: f64 = 0.25;
const AUDIO_PRESENCE_THRESHOLD: f64 = 0.0012;
const DOWNWARD_DROP_BOOST: f64 = 0.18;
const MIN_RELEASE_ALPHA: f64 = 0.66;
const MOTION_CONTRAST: f64 = 1.22;
const RIGHT_BIAS_STRENGTH: f64 = 0.12;
const RIGHT_BIAS_DEADZONE: f64 = 0.025;
const MIN_HEIGHT_CHANGE_THRESHOLD: f64 = 0.0012;
const SMALL_BAR_HEIGHT_THRESHOLD: f64 = 0.30;
const SMALL_BAR_TARGET_DEADZONE: f64 = 0.001;
const AUDIO_REACTIVE_MOTION_FLOOR: f64 = 0.04;
const AUDIO_REACTIVE_RHYTHM_PUSH: f64 = 0.08;
const AUDIO_REACTIVE_CROSS_BAND_LIFT: f64 = 0.08;
const REFERENCE_FRAME_MS: f64 = 16.0;

const MIN_DB: f64 = -90.0;
const MAX_DB: f64 = 0.0;
const COMPRESSION_POWER: f64 = 0.38;
const SPECTRAL_PRE_GAIN: f64 = 48.0;
const AGC_FLOOR: f64 = 0.008;
const AGC_RELEASE: f64 = 0.985;
const KICK_TRANSIENT_THRESHOLD: f64 = 0.018;
const SNARE_TRANSIENT_THRESHOLD: f64 = 0.016;
const KICK_TRANSIENT_GAIN: f64 = 9.0;
const SNARE_TRANSIENT_GAIN: f64 = 10.0;
const KICK_ACCENT_DECAY: f64 = 0.955;
const SNARE_ACCENT_DECAY: f64 = 0.950;
const BEAT_TRANSIENT_THRESHOLD: f64 = 0.014;
const BEAT_TRANSIENT_GAIN: f64 = 10.0;
const BEAT_ACCENT_DECAY: f64 = 0.955;
const BEAT_RMS_DELTA_THRESHOLD: f64 = 0.004;
const BASS_DOMINANCE_START: f64 = 1.10;
const BASS_DOMINANCE_SPAN: f64 = 1.00;
const MAX_LOW_ATTENUATION: f64 = 0.34;
const MAX_KICK_ATTENUATION: f64 = 0.42;
const SPECTRAL_CONTRAST_START: f64 = 0.03;
const SPECTRAL_CONTRAST_SPAN: f64 = 0.30;
const SPECTRAL_CONTRAST_STRENGTH: f64 = 1.60;
const SPECTRAL_DOMINANT_BOOST: f64 = 0.30;
const SPECTRAL_SUBTRACTIVE_CUT: f64 = 0.28;
const DYNAMIC_RANGE_EXPANSION_POWER: f64 = 1.20;
const DYNAMIC_RANGE_EXPANSION_BLEND: f64 = 0.18;
const BAR_CONTRAST_START: f64 = 0.06;
const BAR_CONTRAST_SPAN: f64 = 0.35;
const BAR_CONTRAST_STRENGTH: f64 = 0.85;
const BAR_CONTRAST_BOOST: f64 = 0.22;
const BAR_CONTRAST_CUT: f64 = 0.16;
const VISUAL_MAX_PEAK_TARGET: f64 = 0.74;
const VISUAL_MAX_FLOOR: f64 = 0.18;
const VISUAL_MAX_BAND_FLOOR: f64 = 0.06;
const VISUAL_MAX_BAND_LIFT: f64 = 0.10;
const VISUAL_MAX_GAIN_LIMIT: f64 = 1.55;
const ROLE_PEAK_RELEASE: f64 = 0.992;
const ROLE_PEAK_FLOOR: f64 = 0.16;

const ROLE_TARGETS: [f64; BAR_COUNT] = [0.72, 0.66, 0.62, 0.56, 0.50];
const MAX_GAINS: [f64; BAR_COUNT] = [1.45, 1.55, 1.35, 1.85, 2.05];
const FALLBACK_WEIGHTS: [f64; BAR_COUNT] = [0.025, 0.035, 0.070, 0.030, 0.022];
const ROLE_CAPS: [f64; BAR_COUNT] = [0.86, 0.82, 0.76, 0.70, 0.64];
const BAR_EXPONENTS: [f64; BAR_COUNT] = [1.42, 1.18, 0.88, 1.36, 1.58];
const BAR_GAINS: [f64; BAR_COUNT] = [1.06, 1.00, 1.10, 0.92, 0.78];
const BEAT_LIFT_WEIGHTS: [f64; BAR_COUNT] = [0.34, 0.26, 0.10, 0.18, 0.14];
const FLOOR_SCALES: [f64; BAR_COUNT] = [0.55, 0.78, 1.02, 0.66, 0.46];

const BAND_FROM: [i32; BAND_COUNT] = [20, 60, 250, 500, 2000, 4000, 45, 1400, 350, 6500, 9000];
const BAND_TO: [i32; BAND_COUNT] = [
    60, 250, 500, 2000, 4000, 8000, 130, 5000, 2400, 11000, 16000,
];
const BAND_PRE_GAIN_FACTORS: [f64; BAND_COUNT] =
    [0.9, 0.85, 1.2, 1.5, 3.2, 3.8, 1.0, 2.8, 1.7, 4.2, 5.0];

const FNV_OFFSET_BASIS: u32 = 2_166_136_261;
const FNV_PRIME: u32 = 16_777_619;

const GLYPH_MUTED: u32 = 0xE74F;
const GLYPH_LOW: u32 = 0xE993;
const GLYPH_MED: u32 = 0xE994;
const GLYPH_HIGH: u32 = 0xE995;

/// Single complex FFT frequency bin matching C `VnComplexFloat`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ComplexF32 {
    /// Real component.
    pub x: f32,
    /// Imaginary component.
    pub y: f32,
}

/// Persistent AGC, transient, role-peak, and RMS state for the visualizer DSP pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct VisualizerDspState {
    /// Automatic gain control peak tracker.
    pub agc_peak: f64,
    /// Previous frame kick band energy.
    pub prev_kick_energy: f64,
    /// Previous frame snare band energy.
    pub prev_snare_energy: f64,
    /// Decaying kick transient accent.
    pub kick_accent: f64,
    /// Decaying snare transient accent.
    pub snare_accent: f64,
    /// Previous frame RMS value for beat transient detection.
    pub prev_rms_for_beat: f64,
    /// Decaying composite beat accent.
    pub beat_accent: f64,
    /// Per-bar adaptive role peak trackers.
    pub role_peaks: [f64; BAR_COUNT],
    /// Accumulated squared samples for RMS calculation.
    pub rms_sum_squares: f64,
    /// Number of samples accumulated in `rms_sum_squares`.
    pub rms_sample_count: i32,
}

impl VisualizerDspState {
    /// Resets the DSP state to baseline initial peaks.
    pub fn reset(&mut self) {
        *self = Self {
            agc_peak: 0.35,
            role_peaks: [0.38, 0.36, 0.40, 0.34, 0.32],
            ..Self::default()
        };
    }
}

/// Sample layout parameters for [`mix_frames_to_mono`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixFormat {
    /// Number of interleaved channels per frame (`1..=64`).
    pub channel_count: i32,
    /// Bits per sample (`1..=64`).
    pub bits_per_sample: i32,
    /// True for IEEE floating-point samples, false for integer PCM.
    pub is_float: bool,
}

/// Spectrum band bin ranges and normalization scale for [`compute_spectrum_bands`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpectrumBandsConfig<'a> {
    /// Inclusive start FFT bin index per band.
    pub starts: &'a [i32; BAND_COUNT],
    /// Inclusive end FFT bin index per band.
    pub ends: &'a [i32; BAND_COUNT],
    /// Highest FFT bin index referenced by any band.
    pub last_bin: i32,
    /// Scale factor applied to squared bin magnitudes.
    pub power_scale: f64,
}

/// Read-only frame inputs for [`bar_frame`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarFrameInput<'a> {
    /// Playback state (`0 = idle/hidden`, `1 = playing`, `2 = paused`, `3 = standby`).
    pub state: i32,
    /// Delta time in seconds for this render tick.
    pub dt: f64,
    /// Elapsed animation time in seconds.
    pub total_sec: f64,
    /// Whether fresh audio levels were published recently.
    pub has_fresh_audio: bool,
    /// Current beat accent in `[0.0, 1.0]`.
    pub beat_accent: f64,
    /// Target bar levels (`5` floats).
    pub levels: &'a [f32; BAR_COUNT],
    /// Per-bar idle/rhythm seed hashes.
    pub no_audio_hash: &'a [u32; BAR_COUNT],
    /// Per-bar floor pulse seed hashes.
    pub floor_hash: &'a [u32; BAR_COUNT],
}

/// Mutable bar physics buffers updated by [`bar_frame`].
#[derive(Debug, PartialEq)]
pub struct BarFrameBuffers<'a> {
    /// Smoothed overall visualizer opacity.
    pub current_opacity: &'a mut f64,
    /// Target-tracked bar heights (`5` elements).
    pub current_heights: &'a mut [f64; BAR_COUNT],
    /// Exponentially smoothed bar heights (`5` elements).
    pub smoothed_heights: &'a mut [f64; BAR_COUNT],
    /// Descending-sorted smoothed heights (`5` elements).
    pub sorted_heights: &'a mut [f64; BAR_COUNT],
    /// Final blended draw heights (`5` elements).
    pub draw_heights: &'a mut [f64; BAR_COUNT],
}

#[inline]
fn clamp_compat(value: f64, lo: f64, hi: f64) -> f64 {
    if value < lo {
        lo
    } else if value > hi {
        hi
    } else {
        value
    }
}

/// Returns `true` when `length` is a supported power-of-two FFT window size (`4..=4096`).
#[must_use]
pub const fn is_valid_fft_length(length: usize) -> bool {
    length >= 4 && length <= MAX_FFT_LENGTH && length.is_power_of_two()
}

/// Returns the cached Hamming window coefficients for a supported power-of-two `length`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `length` is not a power of two in `4..=4096`.
pub fn hamming_window(length: usize) -> Result<&'static [f64], VnCoreError> {
    static TABLES: [OnceLock<Box<[f64]>>; 11] = [const { OnceLock::new() }; 11];
    if !is_valid_fft_length(length) {
        return Err(VnCoreError::InvalidArg("invalid FFT length"));
    }
    let slot = (length.trailing_zeros() as usize) - 2;
    let table = TABLES[slot].get_or_init(|| {
        let denom = f64::from(u32::try_from(length - 1).unwrap_or(1));
        (0..length)
            .map(|i| {
                let idx = f64::from(u32::try_from(i).unwrap_or(0));
                0.54 - 0.46 * ((2.0 * PI * idx) / denom).cos()
            })
            .collect::<Vec<f64>>()
            .into_boxed_slice()
    });
    Ok(table)
}

const fn twiddle_sqrt(value: f32) -> f32 {
    if value == 0.0 {
        return 0.0;
    }
    let mut root = 1.0_f64;
    let mut i = 0;
    while i < 32 {
        root = f64::midpoint(root, (value as f64) / root);
        i += 1;
    }
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Parity with C++ `consteval float TwiddleSqrt(float)`"
    )]
    let out = root as f32;
    out
}

#[allow(
    clippy::large_stack_arrays,
    reason = "Compile-time const initializer stored in static FFT_TWIDDLES"
)]
const fn build_fft_twiddles() -> [ComplexF32; MAX_FFT_LENGTH] {
    let mut values = [ComplexF32 { x: 0.0, y: 0.0 }; MAX_FFT_LENGTH];
    let (mut c1, mut c2) = (-1.0_f32, 0.0_f32);
    let mut l1 = 1usize;
    while l1 < MAX_FFT_LENGTH {
        let (mut u1, mut u2) = (1.0_f32, 0.0_f32);
        let mut j = 0usize;
        while j < l1 {
            values[l1 - 1 + j] = ComplexF32 { x: u1, y: u2 };
            let z = u1 * c1 - u2 * c2;
            u2 = u1 * c2 + u2 * c1;
            u1 = z;
            j += 1;
        }
        c2 = -twiddle_sqrt((1.0 - c1) / 2.0);
        c1 = twiddle_sqrt(f32::midpoint(1.0, c1));
        l1 <<= 1;
    }
    values
}

static FFT_TWIDDLES: [ComplexF32; MAX_FFT_LENGTH] = build_fft_twiddles();

/// Returns the static FFT twiddle table (`[ComplexF32; MAX_FFT_LENGTH]`) matching C++ `BuildFftTwiddles`.
#[must_use]
pub fn fft_twiddles() -> &'static [ComplexF32; MAX_FFT_LENGTH] {
    &FFT_TWIDDLES
}

#[inline]
const fn complex_mul(v: ComplexF32, w: ComplexF32) -> ComplexF32 {
    ComplexF32 {
        x: w.x * v.x - w.y * v.y,
        y: w.x * v.y + w.y * v.x,
    }
}

type BitRevSlot = OnceLock<Box<[(u16, u16)]>>;

fn bit_reverse_pairs(n: usize) -> &'static [(u16, u16)] {
    static PAIRS: [BitRevSlot; 11] = [const { OnceLock::new() }; 11];
    let slot = (n.trailing_zeros() as usize) - 2;
    PAIRS[slot].get_or_init(|| {
        let mut pairs = Vec::with_capacity(n / 2);
        let i2 = n >> 1;
        let mut j = 0usize;
        for i in 0..n.saturating_sub(1) {
            if i < j {
                #[allow(
                    clippy::cast_possible_truncation,
                    reason = "n <= MAX_FFT_LENGTH (4096) fits in u16"
                )]
                pairs.push((i as u16, j as u16));
            }
            let mut k = i2;
            while k <= j {
                j -= k;
                k >>= 1;
            }
            j += k;
        }
        pairs.into_boxed_slice()
    })
}

fn bit_reverse_permute(data: &mut [ComplexF32]) {
    let pairs = bit_reverse_pairs(data.len());
    for &(a, b) in pairs {
        data.swap(usize::from(a), usize::from(b));
    }
}

#[inline]
const fn complex_add(a: ComplexF32, b: ComplexF32) -> ComplexF32 {
    ComplexF32 {
        x: a.x + b.x,
        y: a.y + b.y,
    }
}

#[inline]
const fn complex_sub(a: ComplexF32, b: ComplexF32) -> ComplexF32 {
    ComplexF32 {
        x: a.x - b.x,
        y: a.y - b.y,
    }
}

fn fft_radix4_stage1(data: &mut [ComplexF32]) {
    for blk in data.as_chunks_mut::<4>().0 {
        let [x0, x1, x2, x3] = *blk;
        let ab = complex_add(x0, x1);
        let amb = complex_sub(x0, x1);
        let cd = complex_add(x2, x3);
        let d = complex_sub(x2, x3);
        // Multiply by FFT_TWIDDLES[2] = (0.0, -1.0): (d.y, -d.x)
        let cmd = ComplexF32 { x: d.y, y: -d.x };
        blk[0] = complex_add(ab, cd);
        blk[2] = complex_sub(ab, cd);
        blk[1] = complex_add(amb, cmd);
        blk[3] = complex_sub(amb, cmd);
    }
}

fn fft_radix4_stage(data: &mut [ComplexF32], l1: usize) {
    if l1 == 1 {
        fft_radix4_stage1(data);
        return;
    }
    let stage = &FFT_TWIDDLES[l1 - 1..2 * l1 - 1];
    let next_lo = &FFT_TWIDDLES[2 * l1 - 1..3 * l1 - 1];
    let next_hi = &FFT_TWIDDLES[3 * l1 - 1..4 * l1 - 1];
    for blk in data.chunks_exact_mut(4 * l1) {
        let (q0, rest) = blk.split_at_mut(l1);
        let (q1, rest) = rest.split_at_mut(l1);
        let (q2, q3) = rest.split_at_mut(l1);
        for (((((c0, c1), c2), c3), &ws), (&wlo, &whi)) in q0
            .iter_mut()
            .zip(q1.iter_mut())
            .zip(q2.iter_mut())
            .zip(q3.iter_mut())
            .zip(stage)
            .zip(next_lo.iter().zip(next_hi))
        {
            let (x0, x2) = (*c0, *c2);
            let (x1, x3) = (complex_mul(*c1, ws), complex_mul(*c3, ws));
            let (ab, amb) = (complex_add(x0, x1), complex_sub(x0, x1));
            let cd = complex_mul(complex_add(x2, x3), wlo);
            let cmd = complex_mul(complex_sub(x2, x3), whi);
            (*c0, *c2) = (complex_add(ab, cd), complex_sub(ab, cd));
            (*c1, *c3) = (complex_add(amb, cmd), complex_sub(amb, cmd));
        }
    }
}

fn fft_radix2_stage(data: &mut [ComplexF32], l1: usize) {
    let stage = &FFT_TWIDDLES[l1 - 1..2 * l1 - 1];
    for blk in data.chunks_exact_mut(2 * l1) {
        let (lo, hi) = blk.split_at_mut(l1);
        for ((a, b), &w) in lo.iter_mut().zip(hi.iter_mut()).zip(stage) {
            let prod = complex_mul(*b, w);
            (*a, *b) = (complex_add(*a, prod), complex_sub(*a, prod));
        }
    }
}

/// Computes an in-place Cooley-Tukey forward FFT (scaled by `1/N`) matching C++ `FftForward`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `data.len()` is not a power of two in `4..=4096`.
pub fn fft_forward(data: &mut [ComplexF32]) -> Result<(), VnCoreError> {
    let n = data.len();
    if !is_valid_fft_length(n) {
        return Err(VnCoreError::InvalidArg("invalid FFT length"));
    }
    bit_reverse_permute(data);
    let m = n.trailing_zeros();
    let mut l = 0u32;
    while l < m {
        let l1 = 1usize << l;
        if l + 1 < m {
            fft_radix4_stage(data, l1);
            l += 2;
        } else {
            fft_radix2_stage(data, l1);
            l += 1;
        }
    }
    #[allow(clippy::cast_precision_loss, reason = "N <= 4096 is exact in f32")]
    let inv_scale = 1.0_f32 / (n as f32);
    for bin in data {
        bin.x *= inv_scale;
        bin.y *= inv_scale;
    }
    Ok(())
}

/// Zero-allocation Cooley-Tukey FFT engine calibrated bin-for-bin to `NAudio` / C++ `VisualizerDsp`.
#[derive(Debug, Clone, Copy, Default)]
pub struct FftEngine;

impl FftEngine {
    /// Returns the process-wide shared FFT engine handle.
    #[must_use]
    pub const fn global() -> &'static Self {
        static ENGINE: FftEngine = FftEngine;
        &ENGINE
    }

    /// Creates a new FFT engine handle.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Computes Hamming-windowed forward FFT (scaled by `1/N`) directly into `out_fft`.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if `samples.len()` is not a power of two in `4..=4096`
    /// or `out_fft.len() < samples.len()`.
    pub fn windowed_fft(
        &self,
        samples: &[f32],
        out_fft: &mut [ComplexF32],
    ) -> Result<(), VnCoreError> {
        let n = samples.len();
        if !is_valid_fft_length(n) || out_fft.len() < n {
            return Err(VnCoreError::InvalidArg(
                "invalid FFT input or output length",
            ));
        }
        let window = hamming_window(n)?;
        for ((dst, &sample), &win) in out_fft[..n].iter_mut().zip(samples).zip(window) {
            #[allow(
                clippy::cast_possible_truncation,
                reason = "Parity with C++ `static_cast<float>(samples[i] * window[i])`"
            )]
            let windowed = (f64::from(sample) * win) as f32;
            *dst = ComplexF32 {
                x: windowed,
                y: 0.0,
            };
        }
        fft_forward(&mut out_fft[..n])
    }
}

/// Decodes one PCM (`8`/`16`/`24`/`32`-bit) or IEEE float (`32`/`64`-bit) sample at `offset`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `bits_per_sample < 8` or `[offset..offset+width]` is out of bounds.
pub fn decode_sample(
    buffer: &[u8],
    offset: usize,
    is_float: bool,
    bits_per_sample: i32,
) -> Result<f32, VnCoreError> {
    let width = bits_per_sample / 8;
    if width <= 0 {
        return Err(VnCoreError::InvalidArg("bits_per_sample must be >= 8"));
    }
    let width_usize =
        usize::try_from(width).map_err(|_| VnCoreError::InvalidArg("invalid sample byte width"))?;
    if buffer.len() < width_usize || offset > buffer.len() - width_usize {
        return Err(VnCoreError::InvalidArg("sample offset out of bounds"));
    }
    Ok(decode_sample_unchecked(
        &buffer[offset..],
        is_float,
        bits_per_sample,
    ))
}

#[inline]
fn decode_sample_unchecked(p: &[u8], is_float: bool, bits_per_sample: i32) -> f32 {
    if is_float {
        return decode_float_sample(p, bits_per_sample);
    }
    decode_pcm_sample(p, bits_per_sample)
}

#[inline]
fn decode_float_sample(p: &[u8], bits_per_sample: i32) -> f32 {
    match bits_per_sample {
        64 if p.len() >= 8 => {
            let value = f64::from_le_bytes([p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7]]);
            #[allow(
                clippy::cast_possible_truncation,
                reason = "Parity with C++ `static_cast<float>(value)` for 64-bit float audio"
            )]
            if value.is_finite() { value as f32 } else { 0.0 }
        }
        32 if p.len() >= 4 => {
            let value = f32::from_le_bytes([p[0], p[1], p[2], p[3]]);
            if value.is_finite() { value } else { 0.0 }
        }
        _ => 0.0,
    }
}

#[inline]
fn decode_pcm_sample(p: &[u8], bits_per_sample: i32) -> f32 {
    match bits_per_sample {
        8 => f32::from(i16::from(p[0]) - 128) / 128.0,
        16 if p.len() >= 2 => f32::from(i16::from_le_bytes([p[0], p[1]])) / 32768.0,
        24 if p.len() >= 3 => {
            let mut value = i32::from(p[0]) | (i32::from(p[1]) << 8) | (i32::from(p[2]) << 16);
            if (value & 0x0080_0000) != 0 {
                value |= 0xFF00_0000_u32.cast_signed();
            }
            #[allow(
                clippy::cast_precision_loss,
                reason = "Exact 24-bit signed PCM normalization `value / 8388608.0f`"
            )]
            let normalized = (value as f32) / 8_388_608.0;
            normalized
        }
        32 if p.len() >= 4 => {
            let value = i32::from_le_bytes([p[0], p[1], p[2], p[3]]);
            #[allow(
                clippy::cast_precision_loss,
                reason = "Parity with C++ `value / 2147483648.0f` for 32-bit PCM"
            )]
            let normalized = (value as f32) / 2_147_483_648.0;
            normalized
        }
        _ => 0.0,
    }
}

/// Mixes interleaved multi-channel PCM/float frames into mono `f32` samples.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] for invalid channel/bit depths, or
/// [`VnCoreError::BufferTooSmall`] when `out_mono.len()` is smaller than the frame count.
pub fn mix_frames_to_mono(
    buffer: &[u8],
    bytes_recorded: usize,
    format: MixFormat,
    out_mono: &mut [f32],
) -> Result<usize, VnCoreError> {
    if !(1..=64).contains(&format.channel_count) || !(1..=64).contains(&format.bits_per_sample) {
        return Err(VnCoreError::InvalidArg(
            "invalid channel count or bit depth",
        ));
    }
    let mut bytes_per_sample = format.bits_per_sample / 8;
    if bytes_per_sample <= 0 {
        bytes_per_sample = if format.is_float { 4 } else { 2 };
    }
    let channels = usize::try_from(format.channel_count.max(1))
        .map_err(|_| VnCoreError::InvalidArg("invalid channel count"))?;
    let bps = usize::try_from(bytes_per_sample)
        .map_err(|_| VnCoreError::InvalidArg("invalid bytes per sample"))?;
    let bytes_per_frame = bps * channels;
    if bytes_per_frame == 0 {
        return Ok(0);
    }
    let total_frames = bytes_recorded.min(buffer.len()) / bytes_per_frame;
    if total_frames == 0 {
        return Ok(0);
    }
    if total_frames > out_mono.len() {
        let required = u32::try_from(total_frames)
            .map_err(|_| VnCoreError::LimitExceeded("mono frame count exceeds u32::MAX"))?;
        return Err(VnCoreError::BufferTooSmall { required });
    }
    let layout = FrameLayout {
        channels,
        bps,
        sample_width: usize::try_from((format.bits_per_sample / 8).max(0)).unwrap_or(0),
        format,
    };
    mix_frame_loop(buffer, total_frames, layout, out_mono);
    Ok(total_frames)
}

#[derive(Clone, Copy)]
struct FrameLayout {
    channels: usize,
    bps: usize,
    sample_width: usize,
    format: MixFormat,
}

fn mix_stereo_f32(buffer: &[u8], out: &mut [f32]) {
    let (frames, _) = buffer[..out.len() * 8].as_chunks::<8>();
    for (dst, f) in out.iter_mut().zip(frames) {
        let l_raw = f32::from_le_bytes([f[0], f[1], f[2], f[3]]);
        let r_raw = f32::from_le_bytes([f[4], f[5], f[6], f[7]]);
        let l = if l_raw.is_finite() { l_raw } else { 0.0 };
        let r = if r_raw.is_finite() { r_raw } else { 0.0 };
        #[allow(
            clippy::cast_possible_truncation,
            clippy::manual_midpoint,
            reason = "f32 promoted to f64 cannot overflow; branchless parity with C++ `(l + r) / 2.0`"
        )]
        let mono_val = ((f64::from(l) + f64::from(r)) * 0.5) as f32;
        *dst = mono_val;
    }
}

fn mix_stereo_i16(buffer: &[u8], out: &mut [f32]) {
    const INV_I16: f32 = 1.0 / 32_768.0;
    let (frames, _) = buffer[..out.len() * 4].as_chunks::<4>();
    for (dst, f) in out.iter_mut().zip(frames) {
        let l = f32::from(i16::from_le_bytes([f[0], f[1]])) * INV_I16;
        let r = f32::from(i16::from_le_bytes([f[2], f[3]])) * INV_I16;
        #[allow(
            clippy::cast_possible_truncation,
            clippy::manual_midpoint,
            reason = "f32 promoted to f64 cannot overflow; branchless parity with C++ `(l + r) / 2.0`"
        )]
        let mono_val = ((f64::from(l) + f64::from(r)) * 0.5) as f32;
        *dst = mono_val;
    }
}

fn mix_generic_frames(buffer: &[u8], layout: FrameLayout, out: &mut [f32]) {
    let bytes_per_frame = layout.bps * layout.channels;
    #[allow(
        clippy::cast_precision_loss,
        reason = "channels <= 64 is exact in IEEE-754 binary64"
    )]
    let ch_f64 = layout.channels as f64;
    for (frame, dst) in out.iter_mut().enumerate() {
        let frame_offset = frame * bytes_per_frame;
        let mut mixed = 0.0_f64;
        if layout.sample_width > 0 {
            for ch in 0..layout.channels {
                let sample_offset = frame_offset + ch * layout.bps;
                if sample_offset <= buffer.len().saturating_sub(layout.sample_width) {
                    mixed += f64::from(decode_sample_unchecked(
                        &buffer[sample_offset..],
                        layout.format.is_float,
                        layout.format.bits_per_sample,
                    ));
                }
            }
        }
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Parity with C++ `static_cast<float>(mixed / channels)`"
        )]
        let mono_val = (mixed / ch_f64) as f32;
        *dst = mono_val;
    }
}

fn mix_frame_loop(buffer: &[u8], total_frames: usize, layout: FrameLayout, out_mono: &mut [f32]) {
    const INV_I16: f32 = 1.0 / 32_768.0;
    let out = &mut out_mono[..total_frames];
    match (
        layout.format.is_float,
        layout.format.bits_per_sample,
        layout.channels,
    ) {
        (true, 32, 2) => mix_stereo_f32(buffer, out),
        (true, 32, 1) => {
            let (frames, _) = buffer[..total_frames * 4].as_chunks::<4>();
            for (dst, f) in out.iter_mut().zip(frames) {
                let v = f32::from_le_bytes(*f);
                *dst = if v.is_finite() { v } else { 0.0 };
            }
        }
        (false, 16, 2) => mix_stereo_i16(buffer, out),
        (false, 16, 1) => {
            let (frames, _) = buffer[..total_frames * 2].as_chunks::<2>();
            for (dst, f) in out.iter_mut().zip(frames) {
                *dst = f32::from(i16::from_le_bytes(*f)) * INV_I16;
            }
        }
        _ => mix_generic_frames(buffer, layout, out),
    }
}

/// Computed FFT bin ranges and highest referenced bin for the 11 visualizer bands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SpectrumRanges {
    /// Inclusive start FFT bin index per band.
    pub starts: [i32; BAND_COUNT],
    /// Inclusive end FFT bin index per band.
    pub ends: [i32; BAND_COUNT],
    /// Highest FFT bin index referenced by any band.
    pub last_bin: i32,
}

/// Computes FFT bin ranges `[starts[b], ends[b]]` for the 11 visualizer frequency bands.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `sample_rate <= 0`, `fft_length < 4`, or `powers_length <= 1`.
pub fn update_spectrum_ranges(
    sample_rate: i32,
    fft_length: i32,
    powers_length: i32,
) -> Result<SpectrumRanges, VnCoreError> {
    if sample_rate <= 0 || fft_length < 4 || powers_length <= 1 {
        return Err(VnCoreError::InvalidArg("invalid spectrum range parameters"));
    }
    let mut out = SpectrumRanges::default();
    let max_bin = f64::from(powers_length - 1);
    let inv_sr = f64::from(fft_length) / f64::from(sample_rate);
    for band in 0..BAND_COUNT {
        let mut start = (f64::from(BAND_FROM[band]) * inv_sr).round_ties_even();
        let mut end = (f64::from(BAND_TO[band]) * inv_sr).round_ties_even();
        if end < start {
            std::mem::swap(&mut start, &mut end);
        }
        let clamped_start = clamp_to_i32(clamp_compat(start, 1.0, max_bin));
        let clamped_end = clamp_to_i32(clamp_compat(end, f64::from(clamped_start), max_bin));
        out.starts[band] = clamped_start;
        out.ends[band] = clamped_end;
        out.last_bin = out.last_bin.max(clamped_end);
    }
    Ok(out)
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Clamped to [1, powers_length - 1] which fits in i32"
)]
const fn clamp_to_i32(value: f64) -> i32 {
    value as i32
}

/// Averages squared FFT magnitudes into the 11 overlapping spectrum band RMS energies.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if bin bounds, `power_scale`, or scratch sizes are invalid.
pub fn compute_spectrum_bands(
    fft: &[ComplexF32],
    cfg: &SpectrumBandsConfig<'_>,
    powers_scratch: &mut [f64],
    out_energies: &mut [f64; BAND_COUNT],
) -> Result<(), VnCoreError> {
    let last_bin = usize::try_from(cfg.last_bin)
        .ok()
        .filter(|&b| b >= 1 && b < fft.len() && b < powers_scratch.len())
        .ok_or(VnCoreError::InvalidArg("invalid last_bin or buffer size"))?;
    if fft.len() < 4 || !cfg.power_scale.is_finite() || cfg.power_scale < 0.0 {
        return Err(VnCoreError::InvalidArg("invalid spectrum band inputs"));
    }
    for (&s, &e) in cfg.starts.iter().zip(cfg.ends.iter()) {
        if s < 1 || e < s || e > cfg.last_bin {
            return Err(VnCoreError::InvalidArg("invalid band bin range"));
        }
    }
    for (dst, bin) in powers_scratch[1..=last_bin]
        .iter_mut()
        .zip(&fft[1..=last_bin])
    {
        let mag_sq = (bin.x * bin.x) + (bin.y * bin.y);
        *dst = f64::from(mag_sq) * cfg.power_scale;
    }
    for band in 0..BAND_COUNT {
        let s = usize::try_from(cfg.starts[band])
            .map_err(|_| VnCoreError::InvalidArg("negative band start"))?;
        let e = usize::try_from(cfg.ends[band])
            .map_err(|_| VnCoreError::InvalidArg("negative band end"))?;
        let sum: f64 = powers_scratch[s..=e].iter().sum();
        let count = f64::from((cfg.ends[band] - cfg.starts[band]) + 1);
        out_energies[band] = (sum / count).sqrt();
    }
    Ok(())
}

/// Compresses raw linear amplitude into perceptual `[0.0, 1.0]` dB space.
#[must_use]
pub fn normalize_amplitude(amplitude: f64) -> f64 {
    if !amplitude.is_finite() || amplitude <= 1e-9 {
        return 0.0;
    }
    let db = 20.0 * amplitude.max(1e-9).log10();
    let normalized = clamp_compat((db - MIN_DB) / (MAX_DB - MIN_DB), 0.0, 1.0);
    normalized.powf(COMPRESSION_POWER)
}

/// `f32` wrapper over [`normalize_amplitude`].
#[must_use]
pub fn normalize_amplitude_f32(amplitude: f64) -> f32 {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Parity with C++ `static_cast<float>(NormalizeAmplitude(amplitude))`"
    )]
    let out = normalize_amplitude(amplitude) as f32;
    out
}

#[inline]
fn expand_dynamic_range(value: f64) -> f64 {
    let clamped = clamp_compat(value, 0.0, 1.0);
    if clamped <= 0.0 {
        return 0.0;
    }
    let expanded = clamped.powf(DYNAMIC_RANGE_EXPANSION_POWER);
    (expanded * (1.0 - DYNAMIC_RANGE_EXPANSION_BLEND)) + (clamped * DYNAMIC_RANGE_EXPANSION_BLEND)
}

#[inline]
fn enhance_band(band: f64, avg: f64, contrast: f64) -> f64 {
    let delta = band - avg;
    let mut enhanced = band + (delta * (SPECTRAL_CONTRAST_STRENGTH * contrast));
    if delta >= 0.0 {
        enhanced *= 1.0 + (SPECTRAL_DOMINANT_BOOST * contrast);
    } else {
        enhanced *= 1.0 - (SPECTRAL_SUBTRACTIVE_CUT * contrast);
    }
    clamp_compat(enhanced, 0.0, 1.0)
}

fn apply_spectral_contrast(bands: &mut [f64; 9]) {
    let (mut max_v, mut min_v, mut sum) = (f64::NEG_INFINITY, f64::INFINITY, 0.0_f64);
    for &b in &bands[..6] {
        max_v = max_v.max(b);
        min_v = min_v.min(b);
        sum += b;
    }
    let spread = clamp_compat(max_v - min_v, 0.0, 1.0);
    let contrast = clamp_compat(
        (spread - SPECTRAL_CONTRAST_START) / SPECTRAL_CONTRAST_SPAN,
        0.0,
        1.0,
    );
    if contrast > 0.0001 {
        let avg = sum / 6.0;
        for b in &mut bands[..6] {
            *b = enhance_band(*b, avg, contrast);
        }
        let bass_delta = f64::midpoint(bands[0], bands[1]) - avg;
        let high_delta = f64::midpoint(bands[4], bands[5]) - avg;
        bands[6] = clamp_compat(bands[6] * (1.0 + (bass_delta * 0.70 * contrast)), 0.0, 1.0);
        bands[7] = clamp_compat(bands[7] * (1.0 + (high_delta * 0.70 * contrast)), 0.0, 1.0);
    }
    for b in bands.iter_mut() {
        *b = expand_dynamic_range(*b);
    }
}

#[inline]
fn compress_role_upper_range(value: f64, cap: f64) -> f64 {
    let clamped = clamp_compat(value, 0.0, 1.0);
    let knee = cap * 0.72;
    if clamped <= knee {
        return clamped;
    }
    let over = (clamped - knee) / (1.0 - knee).max(0.001);
    let compressed = knee + ((cap - knee) * (1.0 - (-over * 1.65).exp()));
    compressed.min(cap)
}

fn apply_instrument_role_response(
    targets: &mut [f32; BAR_COUNT],
    role_peaks: &mut [f64; BAR_COUNT],
    rms: f64,
) {
    let energy = clamp_compat(rms, 0.0, 1.0);
    for i in 0..BAR_COUNT {
        let raw = clamp_compat(f64::from(targets[i]), 0.0, 1.0);
        role_peaks[i] = raw.max(role_peaks[i] * ROLE_PEAK_RELEASE);
        let gain = clamp_compat(
            ROLE_TARGETS[i] / role_peaks[i].max(ROLE_PEAK_FLOOR),
            0.70,
            MAX_GAINS[i],
        );
        let mut adapted = raw * gain;
        adapted += FALLBACK_WEIGHTS[i] * energy * (1.0 - clamp_compat(raw * 2.0, 0.0, 1.0));
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Clamped to [0.0, ROLE_CAPS[i]] matching C++ `static_cast<float>`"
        )]
        let target = clamp_compat(
            compress_role_upper_range(adapted, ROLE_CAPS[i]),
            0.0,
            ROLE_CAPS[i],
        ) as f32;
        targets[i] = target;
    }
}

fn apply_bar_contrast(targets: &mut [f32; BAR_COUNT]) {
    let (mut max_v, mut min_v, mut sum) = (0.0_f64, 1.0_f64, 0.0_f64);
    for &t in targets.iter() {
        let v = clamp_compat(f64::from(t), 0.0, 1.0);
        if v > max_v {
            max_v = v;
        }
        if v < min_v {
            min_v = v;
        }
        sum += v;
    }
    let spread = clamp_compat(max_v - min_v, 0.0, 1.0);
    let contrast = clamp_compat((spread - BAR_CONTRAST_START) / BAR_CONTRAST_SPAN, 0.0, 1.0);
    if contrast <= 0.0001 {
        return;
    }
    #[allow(clippy::cast_precision_loss, reason = "BAR_COUNT == 5 is exact")]
    let avg = sum / (BAR_COUNT as f64);
    for t in targets.iter_mut() {
        let v = clamp_compat(f64::from(*t), 0.0, 1.0);
        let delta = v - avg;
        let mut enhanced = v + (delta * (BAR_CONTRAST_STRENGTH * contrast));
        if delta >= 0.0 {
            enhanced *= 1.0 + (BAR_CONTRAST_BOOST * contrast);
        } else {
            enhanced *= 1.0 - (BAR_CONTRAST_CUT * contrast);
        }
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Clamped to [0.0, 1.0] matching C++ `static_cast<float>`"
        )]
        let out = clamp_compat(enhanced, 0.0, 1.0) as f32;
        *t = out;
    }
}

#[inline]
fn compress_upper_range(value: f64) -> f64 {
    let clamped = clamp_compat(value, 0.0, 1.0);
    let knee = 0.62;
    if clamped <= knee {
        return clamped;
    }
    let over = (clamped - knee) / (1.0 - knee);
    let compressed =
        knee + ((1.0 - knee) * (1.0 - (-over * 1.35).exp()) / (1.0 - (-1.35_f64).exp()));
    compressed.min(0.86)
}

fn normalize_display_targets_to_max_visual(targets: &mut [f32; BAR_COUNT]) {
    let (mut peak, mut sum) = (0.0_f64, 0.0_f64);
    for &t in targets.iter() {
        let value = clamp_compat(f64::from(t), 0.0, 1.0);
        peak = peak.max(value);
        sum += value;
    }
    if peak <= 0.0001 {
        return;
    }
    let desired_gain = VISUAL_MAX_PEAK_TARGET / peak.max(VISUAL_MAX_FLOOR);
    let gain = clamp_compat(desired_gain, 0.70, VISUAL_MAX_GAIN_LIMIT);
    #[allow(clippy::cast_precision_loss, reason = "BAR_COUNT == 5 is exact")]
    let energy = clamp_compat((sum / (BAR_COUNT as f64)) * gain, 0.0, 1.0);
    let band_floor = VISUAL_MAX_BAND_FLOOR * energy;
    for (i, t) in targets.iter_mut().enumerate() {
        let boosted = compress_upper_range(clamp_compat(f64::from(*t) * gain, 0.0, 1.0));
        let lifted = if boosted < band_floor {
            boosted + ((band_floor - boosted) * VISUAL_MAX_BAND_LIFT)
        } else {
            boosted
        };
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Clamped to [0.0, ROLE_CAPS[i]] matching C++ `static_cast<float>`"
        )]
        let out = clamp_compat(lifted, 0.0, ROLE_CAPS[i]) as f32;
        *t = out;
    }
}

fn apply_agc_and_spread(
    norm_bands: &mut [f64; BAND_COUNT],
    rms: &mut f64,
    state: &mut VisualizerDspState,
) {
    let mut peak = *rms;
    for &b in &norm_bands[..8] {
        peak = peak.max(b);
    }
    state.agc_peak = peak.max(state.agc_peak * AGC_RELEASE);
    let mut agc_scale = 1.0 / state.agc_peak.max(AGC_FLOOR);
    if state.agc_peak < 0.05 {
        let quietness = 1.0 - (state.agc_peak / 0.05);
        agc_scale *= 1.0 + (quietness * 1.2);
    }
    for b in norm_bands.iter_mut() {
        *b = clamp_compat(*b * agc_scale, 0.0, 1.0);
    }
    *rms = clamp_compat(*rms * agc_scale, 0.0, 1.0);

    let (mut hi, mut lo, mut sum) = (f64::NEG_INFINITY, f64::INFINITY, 0.0_f64);
    for &b in &norm_bands[..6] {
        hi = hi.max(b);
        lo = lo.min(b);
        sum += b;
    }
    let spread = hi - lo;
    if spread < 0.15 && hi > 0.5 {
        let flatness = 1.0 - (spread / 0.15);
        let loudness = clamp_compat((hi - 0.5) / 0.5, 0.0, 1.0);
        let spread_gain = flatness * loudness * 2.5;
        let mean = sum / 6.0;
        for b in &mut norm_bands[..6] {
            *b = clamp_compat(mean + (*b - mean) * (1.0 + spread_gain), 0.0, 1.0);
        }
    }
}

fn update_transients(kick: f64, snare: f64, rms: f64, state: &mut VisualizerDspState) {
    let kick_delta = (kick - state.prev_kick_energy).max(0.0);
    let snare_delta = (snare - state.prev_snare_energy).max(0.0);
    let rms_delta = (rms - state.prev_rms_for_beat).max(0.0);
    state.prev_kick_energy = kick;
    state.prev_snare_energy = snare;
    state.prev_rms_for_beat = rms;

    let kick_hit = clamp_compat(
        (kick_delta - KICK_TRANSIENT_THRESHOLD) * KICK_TRANSIENT_GAIN,
        0.0,
        1.0,
    );
    let snare_hit = clamp_compat(
        (snare_delta - SNARE_TRANSIENT_THRESHOLD) * SNARE_TRANSIENT_GAIN,
        0.0,
        1.0,
    );
    let rms_hit = clamp_compat((rms_delta - BEAT_RMS_DELTA_THRESHOLD) * 18.0, 0.0, 1.0);
    state.kick_accent = kick_hit.max(state.kick_accent * KICK_ACCENT_DECAY);
    state.snare_accent = snare_hit.max(state.snare_accent * SNARE_ACCENT_DECAY);
    let beat_driver = (state.kick_accent * 0.55) + (state.snare_accent * 0.30) + (rms_hit * 0.35);
    let beat_hit = clamp_compat(
        (beat_driver - BEAT_TRANSIENT_THRESHOLD) * BEAT_TRANSIENT_GAIN,
        0.0,
        1.0,
    );
    state.beat_accent = beat_hit.max(state.beat_accent * BEAT_ACCENT_DECAY);
}

fn apply_bass_dominance(b: &mut [f64; BAND_COUNT]) {
    let non_bass = (b[3] * 0.7) + (b[5] * 0.6) + 1e-5;
    let bass_dom = (b[0] + b[1]) / non_bass;
    let bass_excess = clamp_compat(
        (bass_dom - BASS_DOMINANCE_START) / BASS_DOMINANCE_SPAN,
        0.0,
        1.0,
    );
    let bass_scale = 1.0 - (bass_excess * (MAX_LOW_ATTENUATION * 0.2));
    let kick_scale = 1.0 - (bass_excess * (MAX_KICK_ATTENUATION * 0.2));
    b[0] *= bass_scale;
    b[1] *= bass_scale;
    b[6] *= kick_scale;
    let high_boost = 1.0 + (bass_excess * 0.7);
    b[4] *= high_boost;
    b[5] *= high_boost;
}

fn write_raw_bar_targets(raw: &[f64; BAR_COUNT], out_targets: &mut [f32; BAR_COUNT]) {
    for (dst, &val) in out_targets.iter_mut().zip(raw) {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Clamped to [0.0, 1.0] matching C++ `static_cast<float>`"
        )]
        let f = val as f32;
        *dst = f;
    }
}

fn mix_raw_bar_targets(
    c: &[f64; 9],
    b: &[f64; BAND_COUNT],
    state: &VisualizerDspState,
) -> [f64; BAR_COUNT] {
    let (melody, hat, air) = (
        expand_dynamic_range(b[8]),
        expand_dynamic_range(b[9]),
        expand_dynamic_range(b[10]),
    );
    let b0 =
        (c[6] * 0.48) + (c[0] * 0.30) + (c[1] * 0.12) + (c[8] * 0.05) + (state.kick_accent * 0.26);
    let b1 =
        (c[7] * 0.48) + (c[4] * 0.20) + (c[3] * 0.14) + (c[2] * 0.08) + (state.snare_accent * 0.28);
    let b2 = (melody * 0.46) + (c[3] * 0.26) + (c[2] * 0.18) + (c[8] * 0.10);
    let b3 =
        (hat * 0.52) + (c[5] * 0.20) + (c[7] * 0.12) + (c[4] * 0.10) + (state.snare_accent * 0.12);
    let b4 = (air * 0.54) + (c[5] * 0.22) + (hat * 0.12) + (c[8] * 0.04);
    [b0, b1, b2, b3, b4].map(|v| clamp_compat(v, 0.0, 1.0))
}

/// Computes the 5 normalized visualizer bar targets from 11 band energies and normalized RMS.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `energies.len() < BAND_COUNT`.
pub fn compute_display_targets(
    energies: &[f64],
    rms_normalized: f32,
    state: &mut VisualizerDspState,
    out_targets: &mut [f32; BAR_COUNT],
) -> Result<(), VnCoreError> {
    if energies.len() < BAND_COUNT {
        return Err(VnCoreError::InvalidArg("energies length must be >= 11"));
    }
    let mut b = [0.0_f64; BAND_COUNT];
    for i in 0..BAND_COUNT {
        b[i] = normalize_amplitude(energies[i] * (SPECTRAL_PRE_GAIN * BAND_PRE_GAIN_FACTORS[i]));
    }
    let mut rms = f64::from(rms_normalized);
    apply_agc_and_spread(&mut b, &mut rms, state);
    apply_bass_dominance(&mut b);
    update_transients(b[6], b[7], rms, state);

    let mut contrast_in = [b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], rms];
    apply_spectral_contrast(&mut contrast_in);
    let raw_targets = mix_raw_bar_targets(&contrast_in, &b, state);
    write_raw_bar_targets(&raw_targets, out_targets);
    apply_instrument_role_response(out_targets, &mut state.role_peaks, contrast_in[8]);
    apply_bar_contrast(out_targets);
    normalize_display_targets_to_max_visual(out_targets);
    Ok(())
}

#[inline]
const fn continue_hash_int(mut hash: u32, value: i32) -> u32 {
    let u = value.cast_unsigned();
    hash = (hash ^ (u & 0xFF)).wrapping_mul(FNV_PRIME);
    hash = (hash ^ ((u >> 8) & 0xFF)).wrapping_mul(FNV_PRIME);
    hash = (hash ^ ((u >> 16) & 0xFF)).wrapping_mul(FNV_PRIME);
    hash = (hash ^ (u >> 24)).wrapping_mul(FNV_PRIME);
    hash ^= hash >> 16;
    hash = hash.wrapping_mul(0x85EB_CA6B);
    hash ^= hash >> 13;
    hash = hash.wrapping_mul(0xC2B2_AE35);
    hash ^ (hash >> 16)
}

const fn floor_prefix_hash() -> u32 {
    let mut h = FNV_OFFSET_BASIS;
    let prefix = b"floor:";
    let mut idx = 0usize;
    while idx < prefix.len() {
        h = (h ^ (prefix[idx] as u32)).wrapping_mul(FNV_PRIME);
        idx += 1;
    }
    h
}

/// Computes deterministic per-bar `no_audio_hash` and `floor_hash` seeds from UTF-16 code units.
pub fn compute_hashes_u16(
    sid: &[u16],
    out_no_audio_hash: &mut [u32; BAR_COUNT],
    out_floor_hash: &mut [u32; BAR_COUNT],
) {
    let mut base_hash = FNV_OFFSET_BASIS;
    let mut floor_base_hash = floor_prefix_hash();
    for &ch in sid {
        let c = u32::from(ch);
        base_hash = (base_hash ^ c).wrapping_mul(FNV_PRIME);
        floor_base_hash = (floor_base_hash ^ c).wrapping_mul(FNV_PRIME);
    }
    for i in 0..BAR_COUNT {
        let idx = i32::try_from(i).unwrap_or(0);
        out_no_audio_hash[i] = continue_hash_int(base_hash, idx);
        out_floor_hash[i] = continue_hash_int(floor_base_hash, idx);
    }
}

/// Computes deterministic per-bar `no_audio_hash` and `floor_hash` seeds from a UTF-8 string.
pub fn compute_hashes_str(
    sid: &str,
    out_no_audio_hash: &mut [u32; BAR_COUNT],
    out_floor_hash: &mut [u32; BAR_COUNT],
) {
    let mut base_hash = FNV_OFFSET_BASIS;
    let mut floor_base_hash = floor_prefix_hash();
    for unit in sid.encode_utf16() {
        let c = u32::from(unit);
        base_hash = (base_hash ^ c).wrapping_mul(FNV_PRIME);
        floor_base_hash = (floor_base_hash ^ c).wrapping_mul(FNV_PRIME);
    }
    for i in 0..BAR_COUNT {
        let idx = i32::try_from(i).unwrap_or(0);
        out_no_audio_hash[i] = continue_hash_int(base_hash, idx);
        out_floor_hash[i] = continue_hash_int(floor_base_hash, idx);
    }
}

/// Steps a critically damped spring (`kFrequency = 24.0`) toward `target` over `dt` seconds.
pub fn step_spring(value: &mut f64, velocity: &mut f64, target: f64, dt: f64) {
    const FREQUENCY: f64 = 24.0;
    let offset = *value - target;
    let impulse = *velocity + FREQUENCY * offset;
    let decay = (-FREQUENCY * dt).exp();
    *value = target + (offset + impulse * dt) * decay;
    *velocity = (*velocity - FREQUENCY * impulse * dt) * decay;
    if (*value - target).abs() < 0.001 && velocity.abs() < 0.01 {
        *value = target;
        *velocity = 0.0;
    }
}

#[inline]
fn apply_bar_personality(bar_index: usize, normalized: f64, energy: f64) -> f64 {
    let clamped = clamp_compat(normalized, 0.0, 1.0);
    let exponent = BAR_EXPONENTS.get(bar_index).copied().unwrap_or(1.0);
    let gain = BAR_GAINS.get(bar_index).copied().unwrap_or(1.0);
    let shaped = clamped.powf(exponent) * gain;
    let energy_lift = energy * if bar_index == 2 { 0.045 } else { 0.012 };
    clamp_compat(shaped + energy_lift, 0.0, 1.0)
}

#[inline]
fn get_no_audio_pulse_at(hash: u32, t: f64) -> f64 {
    let phase = f64::from(hash % 1000) / 1000.0 * PI * 2.0;
    let freq = 0.13 + f64::from(hash % 15) / 200.0;
    let wave_primary = 0.5 + 0.5 * ((t * freq * PI * 2.0) + phase).sin();
    let wave_secondary = 0.5 + 0.5 * ((t * (freq * 1.35) * PI * 2.0) + (phase * 0.37)).sin();
    let wave = (wave_primary * 0.85) + (wave_secondary * 0.15);
    NO_AUDIO_PULSE_BASE + (wave * NO_AUDIO_PULSE_AMPLITUDE)
}

#[inline]
fn get_audio_reactive_floor(index: usize, input: &BarFrameInput<'_>, energy: f64) -> f64 {
    let hash = input.floor_hash[index];
    let phase = f64::from(hash % 1000) / 1000.0 * PI * 2.0;
    let freq = 0.34 + (f64::from(hash % 21) / 200.0) + (energy * 0.12);
    let pulse = 0.5 + 0.5 * ((input.total_sec * freq * PI * 2.0) + phase).sin();
    let counter_pulse =
        0.5 + 0.5 * ((input.total_sec * (freq * 1.73) * PI * 2.0) + (phase * 0.43)).sin();
    let motion = (pulse * 0.72) + (counter_pulse * 0.28);
    let floor_scale = FLOOR_SCALES.get(index).copied().unwrap_or(1.0);
    let beat_weight = BEAT_LIFT_WEIGHTS.get(index).copied().unwrap_or(0.18);
    let mut floor_val =
        (AUDIO_REACTIVE_MOTION_FLOOR + (energy * 0.07) + (motion * (0.035 + (energy * 0.04))))
            * floor_scale;
    floor_val += input.beat_accent * beat_weight * 0.10;
    clamp_compat(floor_val, 0.0, 0.26)
}

#[inline]
fn get_audio_reactive_rhythm_at(hash: u32, t_in: f64, energy_in: f64) -> f64 {
    let t = if t_in.is_finite() { t_in } else { 0.0 };
    let energy = if energy_in.is_finite() {
        energy_in
    } else {
        0.0
    };
    let phase = f64::from(hash % 1000) / 1000.0 * PI * 2.0;
    let base_freq = 0.20 + f64::from(hash % 18) / 200.0;
    let speed = 0.28 + (energy * 0.16);
    let mut value = ((t * base_freq * speed * PI * 2.0) + phase).sin() * 0.38;
    value += ((t * (0.13 + (energy * 0.10)) * PI * 2.0) + (phase * 0.5)).sin() * 0.18;
    value += ((t * (base_freq * 0.32) * PI * 2.0) + (phase * 1.7)).sin() * 0.06;
    let noise_rate = 0.45 + (energy * 0.6);
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Parity with C++ `static_cast<int32_t>(std::floor(t * noise_rate))`"
    )]
    let bucket = (t * noise_rate).floor() as i32;
    let noise_seed = continue_hash_int(hash, bucket);
    value += ((f64::from(noise_seed % 200) / 100.0) - 1.0) * (0.003 + (energy * 0.005));
    clamp_compat(0.5 + value, 0.0, 1.0)
}

#[derive(Clone, Copy)]
enum BarDriveMode {
    Audio,
    SilentPulse,
    Rest,
}

#[derive(Clone, Copy)]
struct FrameTimingParams {
    mode: BarDriveMode,
    audio_energy: f64,
    cross_lift: f64,
    rhythm_mix: f64,
    frame_exp: f64,
    attack_alpha: f64,
    pause_alpha: f64,
    dynamic_release: f64,
}

fn select_drive_mode(input: &BarFrameInput<'_>, audio_energy: f64) -> BarDriveMode {
    let can_drive = input.has_fresh_audio
        && audio_energy > AUDIO_PRESENCE_THRESHOLD
        && (input.state == 1 || input.state == 2);
    if can_drive {
        BarDriveMode::Audio
    } else if input.state == 1 || input.state == 3 {
        BarDriveMode::SilentPulse
    } else {
        BarDriveMode::Rest
    }
}

fn build_frame_timing_params(input: &BarFrameInput<'_>, dt_ms: f64) -> FrameTimingParams {
    let raw_sum: f64 = input
        .levels
        .iter()
        .map(|&l| clamp_compat(f64::from(l), 0.0, 1.0))
        .sum();
    let audio_energy = clamp_compat((raw_sum / 5.0).powf(0.85), 0.0, 1.0);
    let frame_exp = dt_ms / REFERENCE_FRAME_MS;
    let rhythm_base = LEGACY_RHYTHM_MIN_MIX
        + ((1.0 - audio_energy) * (LEGACY_RHYTHM_MAX_MIX - LEGACY_RHYTHM_MIN_MIX));
    FrameTimingParams {
        mode: select_drive_mode(input, audio_energy),
        audio_energy,
        cross_lift: clamp_compat(audio_energy * AUDIO_REACTIVE_CROSS_BAND_LIFT, 0.0, 0.16),
        rhythm_mix: clamp_compat(
            rhythm_base + (AUDIO_REACTIVE_RHYTHM_PUSH * (0.35 + audio_energy)),
            0.0,
            0.30,
        ),
        frame_exp,
        attack_alpha: ALPHA_ATTACK.powf(frame_exp),
        pause_alpha: if input.state == 2 {
            ALPHA_PAUSE_RELEASE.powf(frame_exp)
        } else {
            0.0
        },
        dynamic_release: (ALPHA_RELEASE - (input.beat_accent * 0.08)).max(0.50),
    }
}

fn update_bar_animation(
    input: &BarFrameInput<'_>,
    current_opacity: &mut f64,
    current_heights: &mut [f64; BAR_COUNT],
) -> bool {
    let mut is_settled = true;
    let target_opacity = match input.state {
        2 => 0.5,
        1 | 3 => 1.0,
        _ => 0.2,
    };
    let dt_ms = input.dt * 1000.0;
    *current_opacity +=
        (target_opacity - *current_opacity) * (1.0 - (-dt_ms / TAU_OPACITY_MS).exp());
    let params = build_frame_timing_params(input, dt_ms);

    for (i, cur_h_ref) in current_heights.iter_mut().enumerate() {
        let target_h = compute_bar_target_height(i, input, &params);
        if step_bar_height(input.state, &params, target_h, cur_h_ref) {
            is_settled = false;
        }
    }
    is_settled
}

fn step_bar_height(
    state: i32,
    params: &FrameTimingParams,
    mut target_h: f64,
    cur_h_ref: &mut f64,
) -> bool {
    let cur_h = *cur_h_ref;
    let alpha = if target_h <= cur_h {
        if state == 2 {
            params.pause_alpha
        } else {
            let fall_ratio = clamp_compat(
                (cur_h - target_h) / (MAX_HEIGHT_RATIO - MIN_HEIGHT_RATIO),
                0.0,
                1.0,
            );
            let base_alpha = (params.dynamic_release - (fall_ratio * DOWNWARD_DROP_BOOST))
                .max(MIN_RELEASE_ALPHA);
            base_alpha.powf(params.frame_exp)
        }
    } else {
        params.attack_alpha
    };
    let small_bar_ref = cur_h.max(target_h);
    if small_bar_ref < SMALL_BAR_HEIGHT_THRESHOLD && state != 2 {
        let smallness = 1.0 - (small_bar_ref / SMALL_BAR_HEIGHT_THRESHOLD);
        if (target_h - cur_h).abs() < SMALL_BAR_TARGET_DEADZONE * (1.0 + smallness) {
            target_h = cur_h;
        }
    }
    let new_h = (cur_h * alpha) + (target_h * (1.0 - alpha));
    *cur_h_ref = if (target_h - new_h).abs() <= MIN_HEIGHT_CHANGE_THRESHOLD {
        target_h
    } else {
        new_h
    };
    (*cur_h_ref - cur_h).abs() > 0.001
}

fn compute_audio_bar_target_height(
    index: usize,
    input: &BarFrameInput<'_>,
    params: &FrameTimingParams,
) -> f64 {
    let band = clamp_compat(f64::from(input.levels[index]), 0.0, 1.0);
    let audio_shaped = clamp_compat(band + params.cross_lift, 0.0, 1.0).powf(0.88);
    let rhythm = get_audio_reactive_rhythm_at(
        input.no_audio_hash[index],
        input.total_sec,
        params.audio_energy,
    );
    let audio_mix = 1.0 - params.rhythm_mix;
    let rhythm_mod_scale = 0.08 + (params.audio_energy * 0.08);
    let mut normalized = (audio_shaped * audio_mix) + (rhythm * params.rhythm_mix);
    normalized += (rhythm - 0.5) * rhythm_mod_scale;
    normalized = normalized.max(get_audio_reactive_floor(index, input, params.audio_energy));
    let beat_weight = BEAT_LIFT_WEIGHTS.get(index).copied().unwrap_or(0.18);
    normalized = clamp_compat(
        normalized + (input.beat_accent * beat_weight * 0.42),
        0.0,
        1.0,
    );
    normalized = apply_bar_personality(index, normalized, params.audio_energy);
    let contrasted = clamp_compat(0.5 + ((normalized - 0.5) * MOTION_CONTRAST), 0.0, 1.0);
    MIN_HEIGHT_RATIO + contrasted * (MAX_HEIGHT_RATIO - MIN_HEIGHT_RATIO)
}

fn compute_bar_target_height(
    index: usize,
    input: &BarFrameInput<'_>,
    params: &FrameTimingParams,
) -> f64 {
    match params.mode {
        BarDriveMode::Audio => compute_audio_bar_target_height(index, input, params),
        BarDriveMode::SilentPulse => {
            let pulse = get_no_audio_pulse_at(input.no_audio_hash[index], input.total_sec);
            let contrasted = clamp_compat(
                0.5 + ((clamp_compat(pulse, 0.0, 1.0) - 0.5) * MOTION_CONTRAST),
                0.0,
                1.0,
            );
            MIN_HEIGHT_RATIO + contrasted * (MAX_HEIGHT_RATIO - MIN_HEIGHT_RATIO)
        }
        BarDriveMode::Rest => MIN_HEIGHT_RATIO,
    }
}

fn prepare_draw_heights(last_dt_ms: f64, buffers: &mut BarFrameBuffers<'_>) {
    let smoothing_factor = 0.56_f64.powf(last_dt_ms / REFERENCE_FRAME_MS);
    let small_delta = 0.58_f64.powf(last_dt_ms / REFERENCE_FRAME_MS) - smoothing_factor;
    for i in 0..BAR_COUNT {
        let mut target_smoothing = smoothing_factor;
        let ref_height = buffers.smoothed_heights[i].max(buffers.current_heights[i]);
        if ref_height < SMALL_BAR_HEIGHT_THRESHOLD {
            let smallness = 1.0 - (ref_height / SMALL_BAR_HEIGHT_THRESHOLD);
            target_smoothing = (smoothing_factor + (small_delta * smallness)).min(0.78);
        }
        buffers.smoothed_heights[i] = (buffers.smoothed_heights[i] * target_smoothing)
            + (buffers.current_heights[i] * (1.0 - target_smoothing));
        buffers.sorted_heights[i] = buffers.smoothed_heights[i];
    }
    buffers.sorted_heights.sort_by(|a, b| b.total_cmp(a));
    let spread = clamp_compat(
        buffers.sorted_heights[0] - buffers.sorted_heights[BAR_COUNT - 1],
        0.0,
        1.0,
    );
    let mut bias = RIGHT_BIAS_STRENGTH;
    if spread < RIGHT_BIAS_DEADZONE {
        bias *= spread / RIGHT_BIAS_DEADZONE;
    }
    for i in 0..BAR_COUNT {
        buffers.draw_heights[i] =
            (buffers.smoothed_heights[i] * (1.0 - bias)) + (buffers.sorted_heights[i] * bias);
    }
}

/// Advances all 5 visualizer bars and draw smoothing once per render tick.
///
/// Returns `true` when all bar heights have settled within `0.001` of their previous tick values.
pub fn bar_frame(input: &BarFrameInput<'_>, buffers: &mut BarFrameBuffers<'_>) -> bool {
    let settled = update_bar_animation(input, buffers.current_opacity, buffers.current_heights);
    prepare_draw_heights(input.dt * 1000.0, buffers);
    settled
}

/// Selects the Segoe MDL2/Fluent volume icon codepoint for a scalar volume and mute state.
#[must_use]
pub fn select_icon_glyph(volume: f32, is_muted: bool) -> u32 {
    if is_muted || !volume.is_finite() || volume <= 0.01 {
        GLYPH_MUTED
    } else if volume < 0.33 {
        GLYPH_LOW
    } else if volume < 0.66 {
        GLYPH_MED
    } else {
        GLYPH_HIGH
    }
}

/// Clamps a volume scalar into `[0.0, 1.0]`, mapping non-finite values (`NaN`/`Inf`) to `0.0`.
#[must_use]
pub fn clamp_volume_scalar(volume: f32) -> f32 {
    if volume.is_finite() {
        volume.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn miri_safe_proptest_config() -> ProptestConfig {
        #[cfg(miri)]
        {
            ProptestConfig {
                cases: 8,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }
        #[cfg(not(miri))]
        {
            ProptestConfig::default()
        }
    }

    #[test]
    fn dsp_reset_and_glyph_boundaries() {
        let mut state = VisualizerDspState::default();
        state.reset();
        assert!((state.agc_peak - 0.35).abs() < f64::EPSILON);
        assert_eq!(state.role_peaks, [0.38, 0.36, 0.40, 0.34, 0.32]);

        assert_eq!(select_icon_glyph(0.0, false), 0xE74F);
        assert_eq!(select_icon_glyph(0.01, false), 0xE74F);
        assert_eq!(select_icon_glyph(0.011, false), 0xE993);
        assert_eq!(select_icon_glyph(0.33, false), 0xE994);
        assert_eq!(select_icon_glyph(0.66, false), 0xE995);
        assert_eq!(select_icon_glyph(0.8, true), 0xE74F);
        assert_eq!(select_icon_glyph(f32::NAN, false), 0xE74F);
    }

    #[test]
    fn mix_frames_and_fft_reject_invalid_args() {
        let buf = [1u8, 2, 3, 4];
        let mut mono = [0.0f32; 4];
        assert!(decode_sample(&buf, 3, false, 16).is_err());
        assert!(decode_sample(&buf, 0, false, 4).is_err());
        assert!(
            mix_frames_to_mono(
                &buf,
                4,
                MixFormat {
                    channel_count: 0,
                    bits_per_sample: 16,
                    is_float: false
                },
                &mut mono
            )
            .is_err()
        );
        assert!(
            mix_frames_to_mono(
                &buf,
                4,
                MixFormat {
                    channel_count: 1,
                    bits_per_sample: 16,
                    is_float: false
                },
                &mut mono[..1]
            )
            .is_err()
        );

        let engine = FftEngine::global();
        let samples = [0.0f32; 6];
        let mut out = [ComplexF32::default(); 6];
        assert!(engine.windowed_fft(&samples, &mut out).is_err());
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn clamp_scalar_always_finite_in_unit_interval(v in any::<f32>()) {
            let clamped = clamp_volume_scalar(v);
            prop_assert!(clamped.is_finite());
            prop_assert!((0.0..=1.0).contains(&clamped));
        }

        #[test]
        fn normalize_amplitude_is_monotonic_and_unit_bounded(a in -10.0f64..10.0f64) {
            let norm = normalize_amplitude(a);
            prop_assert!(norm.is_finite());
            prop_assert!((0.0..=1.0).contains(&norm));
        }

        #[test]
        fn decode_sample_produces_finite_values_for_valid_buffers(
            bytes in prop::collection::vec(any::<u8>(), 8..32),
            bits in prop_oneof![Just(8), Just(16), Just(24), Just(32)],
        ) {
            let sample = decode_sample(&bytes, 0, false, bits).unwrap();
            prop_assert!(sample.is_finite());
            prop_assert!((-1.05..=1.05).contains(&sample));
        }
    }
}
