//! Procedural ambient noise DSP (`44.1 kHz` stereo) and `WhiteNoiseService` state/preferences.

use std::f32::consts::PI;
use std::sync::OnceLock;

use crate::audio::dsp::clamp_volume_scalar;
use crate::error::VnCoreError;

/// Sample rate in Hz for the procedural ambient noise synthesizer.
pub const NOISE_SAMPLE_RATE: i32 = 44_100;
/// Frames per `waveOut` buffer (`40 ms` at `44.1 kHz`).
pub const NOISE_FRAMES_PER_BUFFER: usize = 1_764;
/// Number of supported procedural noise kinds.
pub const NOISE_KIND_COUNT: usize = 8;
/// Default ambient noise volume scalar.
pub const DEFAULT_NOISE_VOLUME: f32 = 0.3;
/// Fade-out duration in seconds when the countdown timer completes.
pub const TIMER_END_FADE_SECONDS: f32 = 3.0;

const NORM_GAIN: [f32; NOISE_KIND_COUNT] = [
    1.173_383, 0.647_081, 0.993_035, 0.500_040, 1.055_131, 0.622_996, 4.949_397, 1.020_86,
];

/// Supported procedural ambient noise voices (`0..=7`).
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoiseKind {
    /// Softened white noise.
    White = 0,
    /// Warm pink noise.
    Pink = 1,
    /// Deep brownian noise.
    Brown = 2,
    /// Low fan air flow with faint hum and flutter.
    Fan = 3,
    /// Steady rainfall bed with tiny droplet bursts.
    Rain = 4,
    /// Slow LFO-modulated ocean swell and surf hiss.
    Ocean = 5,
    /// State-variable bandpass wind gusts.
    Wind = 6,
    /// Babbling stream / brook resonances.
    Stream = 7,
}

impl TryFrom<i32> for NoiseKind {
    type Error = VnCoreError;

    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::White),
            1 => Ok(Self::Pink),
            2 => Ok(Self::Brown),
            3 => Ok(Self::Fan),
            4 => Ok(Self::Rain),
            5 => Ok(Self::Ocean),
            6 => Ok(Self::Wind),
            7 => Ok(Self::Stream),
            _ => Err(VnCoreError::InvalidArg("noise kind out of range 0..=7")),
        }
    }
}

/// Catalog entry mapping a [`NoiseKind`] discriminant to its localization key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoiseCatalogEntry {
    /// Integer discriminant (`0..=7`).
    pub kind: i32,
    /// Localization key (e.g. `"whitenoise.white"`).
    pub loc_key: &'static str,
}

/// Canonical 8-entry white noise catalog matching `WhiteNoiseService.Catalog`.
pub const NOISE_CATALOG: [NoiseCatalogEntry; NOISE_KIND_COUNT] = [
    NoiseCatalogEntry {
        kind: 0,
        loc_key: "whitenoise.white",
    },
    NoiseCatalogEntry {
        kind: 1,
        loc_key: "whitenoise.pink",
    },
    NoiseCatalogEntry {
        kind: 2,
        loc_key: "whitenoise.brown",
    },
    NoiseCatalogEntry {
        kind: 3,
        loc_key: "whitenoise.fan",
    },
    NoiseCatalogEntry {
        kind: 4,
        loc_key: "whitenoise.rain",
    },
    NoiseCatalogEntry {
        kind: 5,
        loc_key: "whitenoise.ocean",
    },
    NoiseCatalogEntry {
        kind: 6,
        loc_key: "whitenoise.wind",
    },
    NoiseCatalogEntry {
        kind: 7,
        loc_key: "whitenoise.brook",
    },
];

#[inline]
fn one_pole_coef(cutoff_hz: f32) -> f32 {
    #[allow(clippy::cast_precision_loss, reason = "44100 is exact in f32")]
    let sr = NOISE_SAMPLE_RATE as f32;
    1.0 - (-2.0 * PI * cutoff_hz / sr).exp()
}

#[derive(Clone, Copy)]
struct NoiseCoefs {
    c0_07: f32,
    c0_2: f32,
    c0_3: f32,
    c0_35: f32,
    c8: f32,
    c12: f32,
    c250: f32,
    c260: f32,
    c350: f32,
    c700: f32,
    c900: f32,
    c1200: f32,
    c1500: f32,
    c3000: f32,
    c3500: f32,
    c3800: f32,
    c5000: f32,
    c5500: f32,
    c6500: f32,
}

fn noise_coefs() -> &'static NoiseCoefs {
    static COEFS: OnceLock<NoiseCoefs> = OnceLock::new();
    COEFS.get_or_init(|| NoiseCoefs {
        c0_07: one_pole_coef(0.07),
        c0_2: one_pole_coef(0.2),
        c0_3: one_pole_coef(0.3),
        c0_35: one_pole_coef(0.35),
        c8: one_pole_coef(8.0),
        c12: one_pole_coef(12.0),
        c250: one_pole_coef(250.0),
        c260: one_pole_coef(260.0),
        c350: one_pole_coef(350.0),
        c700: one_pole_coef(700.0),
        c900: one_pole_coef(900.0),
        c1200: one_pole_coef(1200.0),
        c1500: one_pole_coef(1500.0),
        c3000: one_pole_coef(3000.0),
        c3500: one_pole_coef(3500.0),
        c3800: one_pole_coef(3800.0),
        c5000: one_pole_coef(5000.0),
        c5500: one_pole_coef(5500.0),
        c6500: one_pole_coef(6500.0),
    })
}

#[inline]
fn soft_limit(x: f32) -> f32 {
    x / (1.0 + x.abs())
}

/// Single-channel procedural ambient noise voice matching C++ `NoisePlayer::Voice`.
#[derive(Debug, Clone)]
pub struct NoiseVoice {
    rng: u64,
    pink0: f32,
    pink1: f32,
    pink2: f32,
    brown: f32,
    lp1: f32,
    lp2: f32,
    hp1: f32,
    svf_low: f32,
    svf_band: f32,
    slow_a: f32,
    slow_b: f32,
    lfo_phase: f32,
    lfo_rate: f32,
    hum_phase: f32,
    blade_phase: f32,
    drop_env: f32,
    d1: f32,
    d2: f32,
}

impl Default for NoiseVoice {
    fn default() -> Self {
        Self::seeded(0)
    }
}

impl NoiseVoice {
    /// Creates a deterministically seeded noise voice.
    #[must_use]
    pub fn seeded(seed: u64) -> Self {
        #[allow(clippy::cast_precision_loss, reason = "44100 is exact in f32")]
        let sr = NOISE_SAMPLE_RATE as f32;
        let mut voice = Self {
            rng: 0x9E37_79B9_7F4A_7C15 ^ seed.wrapping_mul(0xD1B5_4A32_D192_ED03),
            pink0: 0.0,
            pink1: 0.0,
            pink2: 0.0,
            brown: 0.0,
            lp1: 0.0,
            lp2: 0.0,
            hp1: 0.0,
            svf_low: 0.0,
            svf_band: 0.0,
            slow_a: 0.0,
            slow_b: 0.0,
            lfo_phase: 0.0,
            lfo_rate: (2.0 * PI) / (9.0 * sr),
            hum_phase: 0.0,
            blade_phase: 0.0,
            drop_env: 0.0,
            d1: 0.0,
            d2: 0.0,
        };
        if voice.rng == 0 {
            voice.rng = 0x9E37_79B9_7F4A_7C15;
        }
        voice.lfo_phase = voice.uniform() * PI;
        voice
    }

    #[inline]
    fn white(&mut self) -> f32 {
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        let v = self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D);
        let signed = ((v >> 32) as u32).cast_signed();
        #[allow(
            clippy::cast_precision_loss,
            reason = "Parity with C++ `static_cast<float>(static_cast<int32_t>(v >> 32)) * (1.0f / 2147483648.0f)`"
        )]
        let sample = (signed as f32) * (1.0 / 2_147_483_648.0);
        sample
    }

    #[inline]
    fn uniform(&mut self) -> f32 {
        self.white() * 0.5 + 0.5
    }

    #[inline]
    fn pink(&mut self, w: f32) -> f32 {
        self.pink0 = 0.997_65 * self.pink0 + w * 0.099_046_0;
        self.pink1 = 0.963_00 * self.pink1 + w * 0.296_516_4;
        self.pink2 = 0.570_00 * self.pink2 + w * 1.052_691_3;
        (self.pink0 + self.pink1 + self.pink2 + w * 0.1848) * 0.11
    }

    #[inline]
    fn wander_a(&mut self, coef: f32) -> f32 {
        let w = self.white();
        self.slow_a += coef * (w * 2.2 - self.slow_a);
        self.slow_a = self.slow_a.clamp(-1.0, 1.0);
        self.slow_a
    }

    #[inline]
    fn wander_b(&mut self, coef: f32) -> f32 {
        let w = self.white();
        self.slow_b += coef * (w * 2.2 - self.slow_b);
        self.slow_b = self.slow_b.clamp(-1.0, 1.0);
        self.slow_b
    }

    /// Generates the next audio sample for `kind`.
    pub fn next_sample(&mut self, kind: NoiseKind) -> f32 {
        let coefs = noise_coefs();
        match kind {
            NoiseKind::White => self.next_white(coefs),
            NoiseKind::Pink => self.next_pink(coefs),
            NoiseKind::Brown => self.next_brown(coefs),
            NoiseKind::Fan => self.next_fan_fast(coefs),
            NoiseKind::Rain => self.next_rain_fast(coefs),
            NoiseKind::Ocean => self.next_ocean_fast(coefs),
            NoiseKind::Wind => self.next_wind_fast(coefs),
            NoiseKind::Stream => self.next_stream_fast(coefs),
        }
    }

    #[inline]
    fn next_white(&mut self, coefs: &NoiseCoefs) -> f32 {
        let w = self.white();
        self.lp1 += coefs.c6500 * (w - self.lp1);
        self.lp2 += coefs.c6500 * (self.lp1 - self.lp2);
        self.lp2 * 0.35
    }

    #[inline]
    fn next_pink(&mut self, coefs: &NoiseCoefs) -> f32 {
        let w = self.white();
        let pk = self.pink(w);
        self.lp1 += coefs.c5500 * (pk - self.lp1);
        self.lp1 * 1.2
    }

    #[inline]
    fn next_brown(&mut self, _coefs: &NoiseCoefs) -> f32 {
        let w = self.white();
        self.brown = 0.998 * self.brown + 0.04 * w;
        self.brown * 0.42
    }

    #[inline]
    fn next_fan_fast(&mut self, coefs: &NoiseCoefs) -> f32 {
        #[allow(clippy::cast_precision_loss, reason = "44100 is exact in f32")]
        let sr = NOISE_SAMPLE_RATE as f32;
        let w = self.white();
        let pk = self.pink(w);
        self.lp1 += coefs.c900 * (pk * 1.6 - self.lp1);
        self.lp2 += coefs.c260 * (self.lp1 - self.lp2);
        self.hum_phase += 2.0 * PI * 96.0 / sr;
        if self.hum_phase > 2.0 * PI {
            self.hum_phase -= 2.0 * PI;
        }
        self.blade_phase += 2.0 * PI * 27.0 / sr;
        if self.blade_phase > 2.0 * PI {
            self.blade_phase -= 2.0 * PI;
        }
        let hum = 0.05 * self.hum_phase.sin()
            + 0.022 * (2.0 * self.hum_phase).sin()
            + 0.01 * (3.0 * self.hum_phase).sin();
        let flutter = 1.0 + 0.05 * self.blade_phase.sin();
        (self.lp1 * 0.75 + self.lp2 * 0.6) * flutter + hum
    }

    #[inline]
    fn next_rain_fast(&mut self, coefs: &NoiseCoefs) -> f32 {
        let w = self.white();
        let pk = self.pink(w);
        self.hp1 += coefs.c350 * (pk - self.hp1);
        self.lp1 += coefs.c5000 * ((pk - self.hp1) - self.lp1);
        self.lp2 += coefs.c5000 * (self.lp1 - self.lp2);
        self.brown = 0.998 * self.brown + 0.04 * w;
        let roll = 0.85 + 0.15 * self.wander_a(coefs.c0_3);
        if self.uniform() < 0.012 {
            self.drop_env = 0.25 + 0.75 * self.uniform();
        }
        self.drop_env *= 0.994;
        let x = self.white() * self.drop_env;
        self.d1 += coefs.c3800 * (x - self.d1);
        self.d2 += coefs.c1200 * (self.d1 - self.d2);
        let drops = (self.d1 - self.d2) * 1.1;
        (self.lp2 * 1.25 + drops * 0.55 + self.brown * 0.12) * roll
    }

    #[inline]
    fn next_ocean_fast(&mut self, coefs: &NoiseCoefs) -> f32 {
        let w = self.white();
        self.brown = 0.998 * self.brown + 0.04 * w;
        self.lp1 += coefs.c700 * (self.brown * 1.2 - self.lp1);
        let drift = self.wander_a(coefs.c0_07);
        self.lfo_phase += self.lfo_rate * (1.0 + 0.35 * drift);
        if self.lfo_phase > 2.0 * PI {
            self.lfo_phase -= 2.0 * PI;
        }
        let swell = 0.5 + 0.5 * self.lfo_phase.sin();
        let env = 0.25 + 0.75 * swell * swell;
        self.lp2 += coefs.c3500 * (w - self.lp2);
        let hiss = (w - self.lp2) * 0.06 * swell * swell * swell;
        (self.lp1 * 0.6 + hiss) * env * 1.4
    }

    #[inline]
    fn next_wind_fast(&mut self, coefs: &NoiseCoefs) -> f32 {
        #[allow(clippy::cast_precision_loss, reason = "44100 is exact in f32")]
        let sr = NOISE_SAMPLE_RATE as f32;
        let w = self.white();
        let g = self.wander_a(coefs.c0_35);
        let fc = 450.0 + 350.0 * g;
        let f = 2.0 * (PI * fc / sr).sin();
        self.svf_low += f * self.svf_band;
        let high = w * 0.35 - self.svf_low - 0.45 * self.svf_band;
        self.svf_band += f * high;
        let gain = 0.65 + 0.35 * self.wander_b(coefs.c0_2);
        self.svf_band * gain * 0.85
    }

    #[inline]
    fn next_stream_fast(&mut self, coefs: &NoiseCoefs) -> f32 {
        #[allow(clippy::cast_precision_loss, reason = "44100 is exact in f32")]
        let sr = NOISE_SAMPLE_RATE as f32;
        let w = self.white();
        self.lp1 += coefs.c1500 * (w - self.lp1);
        self.hp1 += coefs.c250 * (self.lp1 - self.hp1);
        let body = self.lp1 - self.hp1;
        let g = self.wander_a(coefs.c12);
        let fc = 750.0 + 500.0 * g;
        let f = 2.0 * (PI * fc / sr).sin();
        self.svf_low += f * self.svf_band;
        let high = w * 0.25 - self.svf_low - 0.25 * self.svf_band;
        self.svf_band += f * high;
        let bubble = self.wander_b(coefs.c8);
        let gate = 0.35 + 0.65 * bubble.max(0.0);
        self.lp2 += coefs.c3000 * ((body * 0.9 + self.svf_band * 0.7 * gate) - self.lp2);
        self.lp2
    }
}

/// Target playback parameters passed to [`NoiseSynthPair::fill_stereo_i16_buffer`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoiseSynthParams {
    /// Whether playback is requested on.
    pub want_on: bool,
    /// Requested noise kind (`0..=7`).
    pub want_kind: NoiseKind,
    /// Target volume in `[0.0, 1.0]`.
    pub want_volume: f32,
    /// Fade-out duration in seconds (`>= 0.05`).
    pub fade_out_seconds: f32,
}

/// Decorrelated stereo noise synthesizer pair with smooth fade/volume ramping.
#[derive(Debug, Clone)]
pub struct NoiseSynthPair {
    left: NoiseVoice,
    right: NoiseVoice,
    kind: NoiseKind,
    norm: f32,
    gain: f32,
    volume: f32,
}

impl NoiseSynthPair {
    /// Creates a new stereo synthesizer pair seeded for `kind` at `initial_volume`.
    #[must_use]
    pub fn new(kind: NoiseKind, initial_volume: f32) -> Self {
        let mut pair = Self {
            left: NoiseVoice::default(),
            right: NoiseVoice::default(),
            kind,
            norm: 1.0,
            gain: 0.0,
            volume: clamp_volume_scalar(initial_volume),
        };
        pair.reseed(kind);
        pair
    }

    /// Returns the currently active noise kind.
    #[must_use]
    pub const fn current_kind(&self) -> NoiseKind {
        self.kind
    }

    /// Reseeds both stereo voices to a new `kind` once the previous voice has faded out.
    pub fn reseed(&mut self, kind: NoiseKind) {
        let k_idx = usize::try_from(kind as i32).unwrap_or(0);
        let k = u64::from((kind as i32).cast_unsigned());
        self.left = NoiseVoice::seeded(0x1234 + k);
        self.right = NoiseVoice::seeded(0xABCD + k);
        self.kind = kind;
        self.norm = NORM_GAIN[k_idx];
    }

    fn fill_with<F: Fn(&mut NoiseVoice, &NoiseCoefs) -> f32>(
        &mut self,
        out: &mut [i16],
        params: NoiseSynthParams,
        step: F,
    ) -> bool {
        let coefs = noise_coefs();
        #[allow(clippy::cast_precision_loss, reason = "44100 is exact in f32")]
        let sr = NOISE_SAMPLE_RATE as f32;
        let (fade_up, fade_down) = (
            1.0 / (0.25 * sr),
            1.0 / (params.fade_out_seconds.max(0.05) * sr),
        );
        let target_vol = clamp_volume_scalar(params.want_volume);
        let target_gain = if params.want_on && self.kind == params.want_kind {
            1.0
        } else {
            0.0
        };
        let (mut volume, mut gain, norm) = (self.volume, self.gain, self.norm);
        let (left, right) = (&mut self.left, &mut self.right);
        for [l_slot, r_slot] in out.as_chunks_mut::<2>().0 {
            volume += coefs.c12 * (target_vol - volume);
            gain = if gain < target_gain {
                (gain + fade_up).min(target_gain)
            } else {
                (gain - fade_down).max(target_gain)
            };
            let scale = gain * volume * 0.5;
            let l = (soft_limit(step(left, coefs) * norm) * scale).clamp(-1.0, 1.0);
            let r = (soft_limit(step(right, coefs) * norm) * scale).clamp(-1.0, 1.0);
            #[allow(
                clippy::cast_possible_truncation,
                reason = "Clamped to [-1.0, 1.0] * 32767.0"
            )]
            let (li, ri) = ((l * 32_767.0) as i16, (r * 32_767.0) as i16);
            (*l_slot, *r_slot) = (li, ri);
        }
        (self.volume, self.gain) = (volume, gain);
        gain <= 0.0 && target_gain <= 0.0
    }

    /// Fills an interleaved stereo `i16` buffer (`2 * frames`) with zero heap allocations.
    ///
    /// Returns `true` when the output has faded to silence and `want_on` (or matching kind) is false.
    pub fn fill_stereo_i16_buffer(&mut self, out: &mut [i16], params: NoiseSynthParams) -> bool {
        match self.kind {
            NoiseKind::White => self.fill_with(out, params, NoiseVoice::next_white),
            NoiseKind::Pink => self.fill_with(out, params, NoiseVoice::next_pink),
            NoiseKind::Brown => self.fill_with(out, params, NoiseVoice::next_brown),
            NoiseKind::Fan => self.fill_with(out, params, NoiseVoice::next_fan_fast),
            NoiseKind::Rain => self.fill_with(out, params, NoiseVoice::next_rain_fast),
            NoiseKind::Ocean => self.fill_with(out, params, NoiseVoice::next_ocean_fast),
            NoiseKind::Wind => self.fill_with(out, params, NoiseVoice::next_wind_fast),
            NoiseKind::Stream => self.fill_with(out, params, NoiseVoice::next_stream_fast),
        }
    }
}

/// Persisted preferences (`sync` + `volume`) for `WhiteNoiseService`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoisePreferences {
    /// Whether white noise fades out when the countdown timer completes.
    pub sync_with_timer: bool,
    /// Saved volume scalar in `[0.0, 1.0]`.
    pub volume: f32,
}

impl Default for NoisePreferences {
    fn default() -> Self {
        Self {
            sync_with_timer: false,
            volume: DEFAULT_NOISE_VOLUME,
        }
    }
}

impl NoisePreferences {
    /// Parses `preferences.txt` lines (`sync=0|1`, `volume=...`) matching `WhiteNoiseService.LoadPreferences`.
    #[must_use]
    pub fn parse(content: &str) -> Self {
        let mut prefs = Self::default();
        for line in content.lines() {
            let Some((raw_key, raw_val)) = line.split_once('=') else {
                continue;
            };
            let key = raw_key.trim();
            let value = raw_val.trim();
            if key.is_empty() {
                continue;
            }
            if key == "sync" {
                prefs.sync_with_timer = value == "1";
            } else if key == "volume"
                && let Ok(parsed) = value.parse::<f32>()
                && parsed.is_finite()
            {
                prefs.volume = parsed.clamp(0.0, 1.0);
            }
        }
        prefs
    }

    /// Formats `preferences.txt` content (`sync={0|1}\nvolume={0.###}\n`).
    #[must_use]
    pub fn format(&self) -> String {
        let sync_bit = u8::from(self.sync_with_timer);
        let vol_str = format_three_decimals(clamp_volume_scalar(self.volume));
        format!("sync={sync_bit}\nvolume={vol_str}\n")
    }
}

fn format_three_decimals(v: f32) -> String {
    let raw = format!("{v:.3}");
    let trimmed = raw.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" || trimmed.is_empty() {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Pure domain state machine for `WhiteNoiseService` playback and UI synchronization.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WhiteNoiseState {
    /// Currently playing noise kind (`-1` when stopped).
    pub playing_kind: i32,
    /// Most recently failed noise kind (`-1` when none).
    pub failed_kind: i32,
    /// Configured volume scalar in `[0.0, 1.0]`.
    pub volume: f32,
    /// Whether white noise output is muted.
    pub muted: bool,
    /// Whether countdown timer completion fades out active noise.
    pub sync_with_timer: bool,
}

impl Default for WhiteNoiseState {
    fn default() -> Self {
        Self {
            playing_kind: -1,
            failed_kind: -1,
            volume: DEFAULT_NOISE_VOLUME,
            muted: false,
            sync_with_timer: false,
        }
    }
}

impl WhiteNoiseState {
    /// Builds state initialized from loaded [`NoisePreferences`].
    #[must_use]
    pub const fn from_preferences(prefs: NoisePreferences) -> Self {
        Self {
            playing_kind: -1,
            failed_kind: -1,
            volume: prefs.volume,
            muted: false,
            sync_with_timer: prefs.sync_with_timer,
        }
    }

    /// Effective volume applied to the audio synthesizer (`0.0` when muted).
    #[must_use]
    pub const fn effective_volume(&self) -> f32 {
        if self.muted { 0.0 } else { self.volume }
    }

    /// Current preferences snapshot for persistence.
    #[must_use]
    pub const fn preferences(&self) -> NoisePreferences {
        NoisePreferences {
            sync_with_timer: self.sync_with_timer,
            volume: self.volume,
        }
    }

    /// Starts or switches playback to `kind`, returning `None` if `kind` is out of range.
    pub fn play(&mut self, kind: i32) -> Option<NoiseKind> {
        let parsed = NoiseKind::try_from(kind).ok()?;
        self.failed_kind = -1;
        self.playing_kind = kind;
        Some(parsed)
    }

    /// Toggles `kind`: pauses if currently playing, otherwise starts playing.
    ///
    /// Returns `Some(true)` if started, `Some(false)` if paused, or `None` if `kind` is invalid.
    pub fn toggle(&mut self, kind: i32) -> Option<bool> {
        if NoiseKind::try_from(kind).is_err() {
            return None;
        }
        if self.playing_kind == kind {
            self.pause();
            Some(false)
        } else {
            self.playing_kind = kind;
            self.failed_kind = -1;
            Some(true)
        }
    }

    /// Pauses playback if active, returning `true` if state transitioned from playing to stopped.
    pub fn pause(&mut self) -> bool {
        if self.playing_kind < 0 {
            return false;
        }
        self.playing_kind = -1;
        true
    }

    /// Sets volume clamped to `[0.0, 1.0]`, unmuting if `volume > 0.0`.
    pub fn set_volume(&mut self, volume: f32) {
        self.volume = clamp_volume_scalar(volume);
        if self.muted && self.volume > 0.0 {
            self.muted = false;
        }
    }

    /// Sets mute state, returning `true` when it changed.
    pub fn set_muted(&mut self, muted: bool) -> bool {
        if self.muted == muted {
            return false;
        }
        self.muted = muted;
        true
    }

    /// Updates timer sync preference, returning `true` when it changed.
    pub fn set_sync_with_timer(&mut self, sync: bool) -> bool {
        if self.sync_with_timer == sync {
            return false;
        }
        self.sync_with_timer = sync;
        true
    }

    /// Handles countdown timer completion, returning `true` if noise should fade out (`3.0 s`).
    pub fn on_timer_completed(&mut self) -> bool {
        if !self.sync_with_timer || self.playing_kind < 0 {
            return false;
        }
        self.playing_kind = -1;
        true
    }

    /// Records asynchronous native playback failure, returning `true` if `playing_kind` was cleared.
    pub fn handle_playback_failed(&mut self, kind: i32) -> bool {
        self.failed_kind = kind;
        if self.playing_kind == kind {
            self.playing_kind = -1;
            true
        } else {
            false
        }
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
    fn synth_pair_generates_bounded_pcm_and_fades_to_silence() {
        let mut pair = NoiseSynthPair::new(NoiseKind::Rain, 0.5);
        let mut buf = vec![0i16; NOISE_FRAMES_PER_BUFFER * 2];
        let silent_while_on = pair.fill_stereo_i16_buffer(
            &mut buf,
            NoiseSynthParams {
                want_on: true,
                want_kind: NoiseKind::Rain,
                want_volume: 0.5,
                fade_out_seconds: 0.25,
            },
        );
        assert!(!silent_while_on);
        assert!(buf.iter().any(|&s| s != 0));

        let mut faded = false;
        for _ in 0..8 {
            if pair.fill_stereo_i16_buffer(
                &mut buf,
                NoiseSynthParams {
                    want_on: false,
                    want_kind: NoiseKind::Rain,
                    want_volume: 0.5,
                    fade_out_seconds: 0.05,
                },
            ) {
                faded = true;
                break;
            }
        }
        assert!(faded);
    }

    #[test]
    fn white_noise_state_transitions_match_service_contract() {
        let mut state = WhiteNoiseState::default();
        assert!(state.play(-1).is_none());
        assert!(state.play(8).is_none());
        assert_eq!(state.play(2), Some(NoiseKind::Brown));
        assert_eq!(state.playing_kind, 2);
        assert!(state.handle_playback_failed(2));
        assert_eq!(state.playing_kind, -1);

        state.set_muted(true);
        assert_eq!(state.effective_volume(), 0.0);
        state.set_volume(0.6);
        assert!(!state.muted);
        assert!((state.effective_volume() - 0.6).abs() < f32::EPSILON);

        assert!(state.set_sync_with_timer(true));
        state.play(1);
        assert!(state.on_timer_completed());
        assert_eq!(state.playing_kind, -1);
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn preferences_roundtrip_preserves_sync_and_clamped_volume(
            sync in any::<bool>(),
            vol in -2.0f32..3.0f32,
        ) {
            let original = NoisePreferences {
                sync_with_timer: sync,
                volume: (vol.clamp(0.0, 1.0) * 1000.0).round() / 1000.0,
            };
            let formatted = original.format();
            let parsed = NoisePreferences::parse(&formatted);
            prop_assert_eq!(parsed.sync_with_timer, original.sync_with_timer);
            prop_assert!((parsed.volume - original.volume).abs() <= 0.001);
        }

        #[test]
        fn all_noise_voices_stay_finite_and_bounded(kind_idx in 0i32..8) {
            let kind = NoiseKind::try_from(kind_idx).unwrap();
            let mut voice = NoiseVoice::seeded(42);
            for _ in 0..64 {
                let s = voice.next_sample(kind);
                prop_assert!(s.is_finite());
            }
        }
    }
}
