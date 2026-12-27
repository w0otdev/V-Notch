//! Interaction sound wave synthesis, action classification, pacing gate, and Spotlight SFX DSP.

use std::f64::consts::PI;

use crate::error::VnCoreError;

#[path = "sfx_kernels.rs"]
mod sfx_kernels;

use sfx_kernels::{BONG_KERNEL, GLASS_TAP_01_KERNEL, SPL_RELEASE_KERNEL};

/// Total number of interaction sound cues (`0..=9`).
pub const CUE_COUNT: usize = 10;
/// Number of pitch/timing variants synthesized per cue (`0..=5`).
pub const VARIANT_COUNT: usize = 6;
/// Byte length of the RIFF/WAVE PCM header.
pub const WAVE_HEADER_BYTES: usize = 44;
/// Maximum pre-synthesized PCM sample count per cached clip (`(16384 - 44) / 2`).
pub const CACHED_WAVE_MAX_SAMPLES: usize = (16_384 - WAVE_HEADER_BYTES) / 2;
/// Scratch buffer length (`6144` `f64` samples) required by [`create_wave`].
pub const WAVE_FLOAT_SCRATCH_LEN: usize = 6_144;

const SAMPLE_RATE: i32 = 44_100;
const GLOBAL_GATE_MS: i64 = 65;
const BURST_WINDOW_MS: i64 = 120;
const BURST_MAX: i32 = 6;
const BURST_SUPPRESS_FROM: i32 = 4;
const BURST_STEP_MS: i64 = 20;
const NEVER_PLAYED: i64 = i64::MIN / 2;

/// Semantic interaction sound cues (`0..=9`).
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InteractionCue {
    /// Default button click (`0`).
    Click = 0,
    /// Toggle switch enabled (`1`).
    ToggleOn = 1,
    /// Toggle switch disabled (`2`).
    ToggleOff = 2,
    /// Tab / navigation transition (`3`).
    Navigate = 3,
    /// List item / pill selection (`4`).
    Select = 4,
    /// Slider detent (`5`).
    Slider = 5,
    /// Menu / settings open (`6`).
    Menu = 6,
    /// Confirmation / save / apply (`7`).
    Confirm = 7,
    /// Destructive / delete / clear (`8`).
    Delete = 8,
    /// Media transport / countdown (`9`).
    Transport = 9,
}

impl TryFrom<i32> for InteractionCue {
    type Error = VnCoreError;

    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Click),
            1 => Ok(Self::ToggleOn),
            2 => Ok(Self::ToggleOff),
            3 => Ok(Self::Navigate),
            4 => Ok(Self::Select),
            5 => Ok(Self::Slider),
            6 => Ok(Self::Menu),
            7 => Ok(Self::Confirm),
            8 => Ok(Self::Delete),
            9 => Ok(Self::Transport),
            _ => Err(VnCoreError::InvalidArg(
                "interaction cue out of range 0..=9",
            )),
        }
    }
}

/// Inputs for [`InteractionGate::evaluate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GateEvalInput {
    /// Cue discriminant (`0..10`).
    pub cue: i32,
    /// Monotonic timestamp in milliseconds.
    pub now_ms: i64,
    /// True when the caller bypasses burst suppression and uses the global `65 ms` cooldown.
    pub has_override: bool,
    /// Random `u32` used for anti-repeat variant selection.
    pub random: u32,
}

/// Decision returned by [`InteractionGate::evaluate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GateDecision {
    /// Whether the cue should play.
    pub allow: bool,
    /// Selected variant index (`0..=5`) when `allow` is `true`, otherwise `0`.
    pub variant: i32,
    /// Current rapid-burst counter.
    pub burst_count: i32,
}

/// Pacing and anti-repetition gate state for interaction sounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InteractionGate {
    /// Timestamp (`ms`) of the most recently allowed sound.
    pub last_played: i64,
    /// Whether any sound has been allowed since reset.
    pub has_last: bool,
    /// Per-cue last-played timestamps (`ms`).
    pub last_cue_played: [i64; CUE_COUNT],
    /// Per-cue most recently selected variant index (`-1` if none).
    pub last_variants: [i32; CUE_COUNT],
    /// Consecutive rapid interaction count within `120 ms`.
    pub rapid_burst_count: i32,
}

impl Default for InteractionGate {
    fn default() -> Self {
        let mut gate = Self {
            last_played: 0,
            has_last: false,
            last_cue_played: [NEVER_PLAYED; CUE_COUNT],
            last_variants: [-1; CUE_COUNT],
            rapid_burst_count: 0,
        };
        gate.reset();
        gate
    }
}

impl InteractionGate {
    /// Resets gate timestamps, variant history, and burst counter.
    pub fn reset(&mut self) {
        self.last_played = 0;
        self.has_last = false;
        self.last_cue_played = [NEVER_PLAYED; CUE_COUNT];
        self.last_variants = [-1; CUE_COUNT];
        self.rapid_burst_count = 0;
    }

    /// Evaluates whether `input.cue` may play at `input.now_ms` and selects a non-repeating variant.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if `input.cue` is outside `0..10`.
    pub fn evaluate(&mut self, input: GateEvalInput) -> Result<GateDecision, VnCoreError> {
        let cue_idx = usize::try_from(input.cue)
            .ok()
            .filter(|&c| c < CUE_COUNT)
            .ok_or(VnCoreError::InvalidArg("cue out of range 0..10"))?;

        if self.is_gated(&input, cue_idx) {
            return Ok(GateDecision {
                allow: false,
                variant: 0,
                burst_count: self.rapid_burst_count,
            });
        }

        self.last_played = input.now_ms;
        self.has_last = true;
        self.last_cue_played[cue_idx] = input.now_ms;
        let previous = self.last_variants[cue_idx];
        #[allow(clippy::cast_possible_truncation, reason = "VARIANT_COUNT == 6")]
        let choices = if previous < 0 {
            VARIANT_COUNT as u32
        } else {
            (VARIANT_COUNT - 1) as u32
        };
        let mut variant = (input.random % choices).cast_signed();
        if previous >= 0 && variant >= previous {
            variant += 1;
        }
        self.last_variants[cue_idx] = variant;
        Ok(GateDecision {
            allow: true,
            variant,
            burst_count: self.rapid_burst_count,
        })
    }

    fn is_gated(&mut self, input: &GateEvalInput, cue_idx: usize) -> bool {
        if !self.has_last {
            return false;
        }
        let elapsed = input.now_ms.wrapping_sub(self.last_played);
        if elapsed < GLOBAL_GATE_MS {
            return true;
        }
        let cue_elapsed = input.now_ms.wrapping_sub(self.last_cue_played[cue_idx]);
        if cue_elapsed < same_cue_cooldown_ms(input.cue, input.has_override) {
            return true;
        }
        self.rapid_burst_count = if elapsed < BURST_WINDOW_MS {
            (self.rapid_burst_count + 1).min(BURST_MAX)
        } else {
            0
        };
        !input.has_override
            && self.rapid_burst_count >= BURST_SUPPRESS_FROM
            && elapsed < GLOBAL_GATE_MS + i64::from(self.rapid_burst_count) * BURST_STEP_MS
    }
}

const fn same_cue_cooldown_ms(cue: i32, has_override: bool) -> i64 {
    if has_override {
        return GLOBAL_GATE_MS;
    }
    match cue {
        5 => 95,
        7 | 8 => 140,
        1..=3 => 105,
        _ => 85,
    }
}

const fn cue_params(cue: i32) -> (f64, f64) {
    match cue {
        1 => (0.032, 0.088),
        2 => (0.031, 0.080),
        3 => (0.029, 0.085),
        4 => (0.021, 0.090),
        5 => (0.017, 0.092),
        6 => (0.100, 1.000),
        7 => (0.041, 0.088),
        8 => (0.030, 0.076),
        9 => (0.026, 0.080),
        _ => (0.022, 0.085),
    }
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "IEEE-754 2^52 round-to-nearest-even matches f64::round_ties_even() as i16"
)]
fn round_ties_even_i16(v: f64) -> i16 {
    const MAGIC: f64 = 4_503_599_627_370_496.0;
    let a = v.abs();
    if a < MAGIC {
        let rounded = ((a + MAGIC) - MAGIC).copysign(v);
        rounded as i16
    } else {
        v.round_ties_even() as i16
    }
}

#[inline]
fn attack_env(dt: f64, attack_dur: f64) -> f64 {
    if dt < attack_dur {
        0.5 * (1.0 - (PI * (dt / attack_dur)).cos())
    } else {
        1.0
    }
}

#[inline]
fn sample_kernel(kernel: &[i16], pos: f64) -> f64 {
    let len = kernel.len();
    #[allow(clippy::cast_precision_loss, reason = "kernel len <= 4416 is exact")]
    let max_pos = (len - 1) as f64;
    if pos <= 0.0 || pos >= max_pos {
        return 0.0;
    }
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "pos in (0, len - 1)"
    )]
    let idx = pos as usize;
    #[allow(clippy::cast_precision_loss, reason = "idx < 4416 is exact")]
    let frac = pos - (idx as f64);
    let (y0, y1, y2, y3) = if idx >= 1 && idx + 2 < len {
        let w = &kernel[idx - 1..idx + 3];
        (
            f64::from(w[0]),
            f64::from(w[1]),
            f64::from(w[2]),
            f64::from(w[3]),
        )
    } else {
        (
            f64::from(kernel[idx.saturating_sub(1)]),
            f64::from(kernel[idx]),
            f64::from(kernel[idx + 1]),
            f64::from(kernel[(idx + 2).min(len - 1)]),
        )
    };
    let c0 = y1;
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    ((c3 * frac + c2) * frac + c1) * frac + c0
}

#[derive(Clone, Copy)]
struct SynthTiming {
    samples: usize,
    v_pitch: f64,
    v_time: f64,
}

fn synth_cue_float(cue: i32, timing: SynthTiming, float_buf: &mut [f64; WAVE_FLOAT_SCRATCH_LEN]) {
    float_buf[..timing.samples].fill(0.0);
    match cue {
        0 => synth_click(timing.v_pitch, float_buf),
        1 | 2 => synth_glass_tap(cue == 1, timing.samples, timing.v_pitch, float_buf),
        3 => synth_navigate(timing, float_buf),
        4 => synth_select(timing.samples, timing.v_pitch, float_buf),
        5 => synth_slider(timing.samples, timing.v_pitch, float_buf),
        6 => synth_menu_bong(timing.samples, timing.v_pitch, float_buf),
        7 => synth_confirm(timing, float_buf),
        8 => synth_delete(timing, float_buf),
        9 => synth_transport(timing, float_buf),
        _ => {}
    }
}

fn synth_click(v_pitch: f64, float_buf: &mut [f64; WAVE_FLOAT_SCRATCH_LEN]) {
    let rate = f64::from(SAMPLE_RATE);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "small positive constant"
    )]
    let start = (rate * 0.0006) as usize;
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "small positive constant"
    )]
    let end = (rate * 0.0136) as usize;
    for (rel, dst) in float_buf[start..end].iter_mut().enumerate() {
        let i = start + rel;
        #[allow(clippy::cast_precision_loss, reason = "rel < 1000")]
        let d_samples = rel as f64;
        let dt = d_samples / rate;
        let att = attack_env(dt, 0.0022);
        let pos = d_samples * 0.48 * v_pitch;
        let fade = if i > end - 110 {
            #[allow(clippy::cast_precision_loss, reason = "end - 1 - i < 110")]
            let rem = (end - 1 - i) as f64;
            0.5 * (1.0 - (PI * rem / 110.0).cos())
        } else {
            1.0
        };
        let warm_sub = 4600.0 * (2.0 * PI * 165.0 * v_pitch * dt).sin() * att * (-dt * 230.0).exp();
        *dst = fade * (0.55 * att * sample_kernel(&SPL_RELEASE_KERNEL, pos) + warm_sub);
    }
}

fn synth_select(samples: usize, v_pitch: f64, float_buf: &mut [f64; WAVE_FLOAT_SCRATCH_LEN]) {
    let rate = f64::from(SAMPLE_RATE);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "small positive constant"
    )]
    let start = (rate * 0.0006) as usize;
    let end = samples.saturating_sub(1);
    for (rel, dst) in float_buf[start..end].iter_mut().enumerate() {
        #[allow(clippy::cast_precision_loss, reason = "rel < 4410")]
        let d_samples = rel as f64;
        let dt = d_samples / rate;
        let att = attack_env(dt, 0.0024);
        let env = att * (-dt * 260.0).exp();
        let wood = 5000.0
            * (0.84 * (2.0 * PI * 215.0 * v_pitch * dt).sin()
                + 0.16 * (2.0 * PI * 322.0 * v_pitch * dt).sin())
            * env;
        let tap = 0.28 * att * sample_kernel(&SPL_RELEASE_KERNEL, d_samples * 0.54 * v_pitch);
        *dst = wood + tap;
    }
}

fn synth_slider(samples: usize, v_pitch: f64, float_buf: &mut [f64; WAVE_FLOAT_SCRATCH_LEN]) {
    let rate = f64::from(SAMPLE_RATE);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "small positive constant"
    )]
    let start = (rate * 0.0005) as usize;
    let end = samples.saturating_sub(1);
    for (rel, dst) in float_buf[start..end].iter_mut().enumerate() {
        #[allow(clippy::cast_precision_loss, reason = "rel < 4410")]
        let d_samples = rel as f64;
        let dt = d_samples / rate;
        let att = attack_env(dt, 0.0020);
        let env = att * (-dt * 320.0).exp();
        let detent = 5200.0 * (2.0 * PI * 195.0 * v_pitch * dt).sin() * env;
        let tick = 0.25 * att * sample_kernel(&SPL_RELEASE_KERNEL, d_samples * 0.58 * v_pitch);
        *dst = detent + tick;
    }
}

fn synth_menu_bong(samples: usize, v_pitch: f64, float_buf: &mut [f64; WAVE_FLOAT_SCRATCH_LEN]) {
    const START: usize = 16;
    #[allow(clippy::cast_precision_loss, reason = "BONG_KERNEL len == 4416")]
    let max_pos = (BONG_KERNEL.len() - 1) as f64;
    let end = samples.saturating_sub(1);
    for (rel, dst) in float_buf[START..end].iter_mut().enumerate() {
        let i = START + rel;
        #[allow(clippy::cast_precision_loss, reason = "rel < 4410")]
        let pos = (rel as f64) * v_pitch;
        if pos >= max_pos {
            break;
        }
        let w = if rel < 6 {
            #[allow(clippy::cast_precision_loss, reason = "rel < 6")]
            let d = rel as f64;
            0.5 * (1.0 - (PI * d / 6.0).cos())
        } else if i > samples - 128 {
            #[allow(clippy::cast_precision_loss, reason = "< 128")]
            let rem = (samples - 1 - i) as f64;
            0.5 * (1.0 - (PI * rem / 128.0).cos())
        } else {
            1.0
        };
        *dst = sample_kernel(&BONG_KERNEL, pos) * w;
    }
}

fn synth_transport(timing: SynthTiming, float_buf: &mut [f64; WAVE_FLOAT_SCRATCH_LEN]) {
    let rate = f64::from(SAMPLE_RATE);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "small positive constant"
    )]
    let start = (rate * 0.0006) as usize;
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "small positive constant"
    )]
    let lock_start = (rate * (0.0058 * timing.v_time)) as usize;
    let end = timing.samples.saturating_sub(1);
    for (rel, dst) in float_buf[start..end].iter_mut().enumerate() {
        let i = start + rel;
        #[allow(clippy::cast_precision_loss, reason = "rel < 4410")]
        let d_samples = rel as f64;
        let dt = d_samples / rate;
        let att = attack_env(dt, 0.0024);
        let sub_env = att * (-dt * 200.0).exp();
        let sub = 5600.0 * (2.0 * PI * 145.0 * timing.v_pitch * dt).sin() * sub_env;
        let chug =
            0.42 * att * sample_kernel(&SPL_RELEASE_KERNEL, d_samples * 0.48 * timing.v_pitch);
        let lock_click = if i >= lock_start {
            #[allow(clippy::cast_precision_loss, reason = "i < 4410")]
            let lock_d = (i - lock_start) as f64;
            0.38 * sample_kernel(&SPL_RELEASE_KERNEL, lock_d * 0.56 * timing.v_pitch)
        } else {
            0.0
        };
        *dst = sub + chug + lock_click;
    }
}

fn synth_glass_tap(
    is_on: bool,
    samples: usize,
    v_pitch: f64,
    float_buf: &mut [f64; WAVE_FLOAT_SCRATCH_LEN],
) {
    const START: usize = 16;
    let rate = v_pitch * if is_on { 1.0 } else { 0.94 };
    #[allow(
        clippy::cast_precision_loss,
        reason = "GLASS_TAP_01_KERNEL len == 1312"
    )]
    let max_pos = (GLASS_TAP_01_KERNEL.len() - 1) as f64;
    let end = samples.saturating_sub(1);
    for (rel, dst) in float_buf[START..end].iter_mut().enumerate() {
        let i = START + rel;
        #[allow(clippy::cast_precision_loss, reason = "rel < 4410")]
        let pos = (rel as f64) * rate;
        if pos >= max_pos {
            break;
        }
        let w = if rel < 6 {
            #[allow(clippy::cast_precision_loss, reason = "rel < 6")]
            let d = rel as f64;
            0.5 * (1.0 - (PI * d / 6.0).cos())
        } else if i > samples - 96 {
            #[allow(clippy::cast_precision_loss, reason = "< 96")]
            let rem = (samples - 1 - i) as f64;
            0.5 * (1.0 - (PI * rem / 96.0).cos())
        } else {
            1.0
        };
        *dst = sample_kernel(&GLASS_TAP_01_KERNEL, pos) * w;
    }
}

fn synth_navigate(timing: SynthTiming, float_buf: &mut [f64; WAVE_FLOAT_SCRATCH_LEN]) {
    let rate = f64::from(SAMPLE_RATE);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "small positive constant"
    )]
    let s1 = (rate * 0.0006) as usize;
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "small positive constant"
    )]
    let s2 = (rate * (0.0078 * timing.v_time)) as usize;
    let end = timing.samples.saturating_sub(1);
    for (rel, dst) in float_buf[s1..end].iter_mut().enumerate() {
        let i = s1 + rel;
        #[allow(clippy::cast_precision_loss, reason = "rel < 4410")]
        let d_samples = rel as f64;
        let dt = d_samples / rate;
        let f_glide = (155.0 + 90.0 * (dt / 0.022).min(1.0)) * timing.v_pitch;
        let swoosh_sin = if dt < 0.025 {
            (PI * (dt / 0.025)).sin()
        } else {
            PI.sin()
        };
        let swoosh_env = swoosh_sin * (-dt * 135.0).exp();
        let mut tap = 0.30 * sample_kernel(&SPL_RELEASE_KERNEL, d_samples * 0.50 * timing.v_pitch);
        if i >= s2 {
            #[allow(clippy::cast_precision_loss, reason = "i < 4410")]
            let d2 = (i - s2) as f64;
            tap += 0.35 * sample_kernel(&SPL_RELEASE_KERNEL, d2 * 0.58 * timing.v_pitch);
        }
        *dst = tap + 4600.0 * (2.0 * PI * f_glide * dt).sin() * swoosh_env;
    }
}

fn synth_confirm(timing: SynthTiming, float_buf: &mut [f64; WAVE_FLOAT_SCRATCH_LEN]) {
    const NOTES: [(f64, f64, f64, f64, f64); 3] = [
        (0.0006, 164.81, 4400.0, 0.22, 0.48),
        (0.0092, 207.65, 4800.0, 0.22, 0.54),
        (0.0182, 246.94, 5400.0, 0.26, 0.60),
    ];
    let rate = f64::from(SAMPLE_RATE);
    let end = timing.samples.saturating_sub(1);
    for &(delay, freq, amp, k_mix, k_rate) in &NOTES {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "small positive constant"
        )]
        let st = (rate * delay * timing.v_time) as usize;
        for (rel, dst) in float_buf[st..end].iter_mut().enumerate() {
            #[allow(clippy::cast_precision_loss, reason = "rel < 4410")]
            let d_samples = rel as f64;
            let dt = d_samples / rate;
            let att = attack_env(dt, 0.0024);
            let env = att * (-dt * 215.0).exp();
            let chime = amp
                * (0.90 * (2.0 * PI * freq * timing.v_pitch * dt).sin()
                    + 0.10 * (2.0 * PI * freq * 1.5 * timing.v_pitch * dt).sin())
                * env;
            let sp = k_mix
                * att
                * sample_kernel(&SPL_RELEASE_KERNEL, d_samples * k_rate * timing.v_pitch);
            *dst += chime + sp;
        }
    }
}

fn synth_delete(timing: SynthTiming, float_buf: &mut [f64; WAVE_FLOAT_SCRATCH_LEN]) {
    let rate = f64::from(SAMPLE_RATE);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "small positive constant"
    )]
    let s1 = (rate * 0.0006) as usize;
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "small positive constant"
    )]
    let s2 = (rate * (0.0086 * timing.v_time)) as usize;
    let end = timing.samples.saturating_sub(1);
    for (rel, dst) in float_buf[s1..end].iter_mut().enumerate() {
        let i = s1 + rel;
        #[allow(clippy::cast_precision_loss, reason = "rel < 4410")]
        let d_samples = rel as f64;
        let dt = d_samples / rate;
        let att = attack_env(dt, 0.0024);
        let env = att * (-dt * 195.0).exp();
        let phase =
            2.0 * PI * timing.v_pitch * (118.0 * dt + (77.0 / 140.0) * (1.0 - (-dt * 140.0).exp()));
        let drop = 5400.0 * phase.sin() * env;
        let mut thud =
            0.30 * att * sample_kernel(&SPL_RELEASE_KERNEL, d_samples * 0.50 * timing.v_pitch);
        if i >= s2 {
            #[allow(clippy::cast_precision_loss, reason = "i < 4410")]
            let d2 = (i - s2) as f64;
            thud += 0.38 * sample_kernel(&SPL_RELEASE_KERNEL, d2 * 0.42 * timing.v_pitch);
        }
        *dst = drop + thud;
    }
}

fn write_wave_header(out_buf: &mut [u8], samples: usize) {
    #[allow(clippy::cast_possible_truncation, reason = "samples <= 4410")]
    let data_bytes = (samples * 2) as u32;
    let sr = SAMPLE_RATE.cast_unsigned();
    out_buf[0..4].copy_from_slice(b"RIFF");
    out_buf[4..8].copy_from_slice(&(36 + data_bytes).to_le_bytes());
    out_buf[8..16].copy_from_slice(b"WAVEfmt ");
    out_buf[16..20].copy_from_slice(&16_u32.to_le_bytes());
    out_buf[20..22].copy_from_slice(&1_u16.to_le_bytes());
    out_buf[22..24].copy_from_slice(&1_u16.to_le_bytes());
    out_buf[24..28].copy_from_slice(&sr.to_le_bytes());
    out_buf[28..32].copy_from_slice(&(sr * 2).to_le_bytes());
    out_buf[32..34].copy_from_slice(&2_u16.to_le_bytes());
    out_buf[34..36].copy_from_slice(&16_u16.to_le_bytes());
    out_buf[36..40].copy_from_slice(b"data");
    out_buf[40..44].copy_from_slice(&data_bytes.to_le_bytes());
}

fn normalize_loudness_with_stats(wave: &mut [u8], energy: f64, peak: i32) {
    const TARGET_RMS: f64 = 5547.34;
    const MAX_PEAK: f64 = 27866.0;
    let count = (wave.len().saturating_sub(WAVE_HEADER_BYTES)) / 2;
    if count == 0 || peak == 0 {
        return;
    }
    #[allow(clippy::cast_precision_loss, reason = "count <= 4410")]
    let eff_count = (count as f64).min(f64::from(SAMPLE_RATE) * 0.038);
    let gain = (TARGET_RMS / (energy / eff_count).sqrt()).min(MAX_PEAK / f64::from(peak));
    for chunk in wave[WAVE_HEADER_BYTES..].as_chunks_mut::<2>().0 {
        let val = f64::from(i16::from_le_bytes(*chunk));
        *chunk = round_ties_even_i16(val * gain).to_le_bytes();
    }
}

/// Synthesizes one RIFF/WAVE clip for `(cue, variant)` into `out_buf`, using caller `float_scratch`.
///
/// Out-of-range `cue` falls back to `Click` (`cue = 0`), while `variant` must be in `0..6`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `variant` is outside `0..6`, or
/// [`VnCoreError::BufferTooSmall`] if `out_buf.len()` is smaller than `byte_len`.
pub fn create_wave(
    cue: i32,
    variant: i32,
    out_buf: &mut [u8],
    float_scratch: &mut [f64; WAVE_FLOAT_SCRATCH_LEN],
) -> Result<usize, VnCoreError> {
    if !(0..6).contains(&variant) {
        return Err(VnCoreError::InvalidArg("variant out of range 0..6"));
    }
    let (dur, cut) = cue_params(cue);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "dur in [0.017, 0.100], SAMPLE_RATE == 44100"
    )]
    let samples = (f64::from(SAMPLE_RATE) * dur) as usize;
    let byte_len = WAVE_HEADER_BYTES + samples * 2;
    if out_buf.len() < byte_len {
        let required = u32::try_from(byte_len)
            .map_err(|_| VnCoreError::LimitExceeded("wave byte length exceeds u32::MAX"))?;
        return Err(VnCoreError::BufferTooSmall { required });
    }

    let v_offset = f64::from(variant) - 2.5;
    let timing = SynthTiming {
        samples,
        v_pitch: 1.0 + v_offset * 0.018,
        v_time: 1.0 + v_offset * 0.010,
    };
    synth_cue_float(cue, timing, float_scratch);
    write_wave_header(out_buf, samples);
    let (energy, peak) = filter_and_encode_pcm(
        FilterSpec {
            cue,
            samples,
            coef: cut * (1.0 + v_offset * 0.012),
        },
        float_scratch,
        out_buf,
    );
    normalize_loudness_with_stats(&mut out_buf[..byte_len], energy, peak);
    Ok(byte_len)
}

#[derive(Clone, Copy)]
struct FilterSpec {
    cue: i32,
    samples: usize,
    coef: f64,
}

struct FourPoleFilter {
    lp: [f64; 4],
    click_end: usize,
    coef: f64,
}

impl FourPoleFilter {
    #[inline]
    fn step(&mut self, src: f64, i: usize) -> i16 {
        let w = if i < 64 {
            #[allow(clippy::cast_precision_loss, reason = "i < 64")]
            let idx = i as f64;
            0.5 * (1.0 - (PI * idx / 64.0).cos())
        } else if i > self.click_end - 112 {
            #[allow(clippy::cast_precision_loss, reason = "rem < 112")]
            let rem = (self.click_end - 1 - i) as f64;
            0.5 * (1.0 - (PI * rem / 112.0).cos())
        } else {
            1.0
        };
        let v = src * w;
        self.lp[0] += self.coef * (v - self.lp[0]);
        self.lp[1] += self.coef * (self.lp[0] - self.lp[1]);
        self.lp[2] += self.coef * (self.lp[1] - self.lp[2]);
        self.lp[3] += self.coef * (self.lp[2] - self.lp[3]);
        round_ties_even_i16(self.lp[3])
    }
}

#[inline]
fn encode_filtered_sample(
    i: usize,
    src: f64,
    (samples, raw_cue): (usize, bool),
    filter: &mut FourPoleFilter,
) -> i16 {
    if i == 0 || i == samples - 1 || i >= filter.click_end {
        0
    } else if raw_cue {
        round_ties_even_i16(src)
    } else {
        filter.step(src, i)
    }
}

fn filter_and_encode_pcm(
    spec: FilterSpec,
    float_buf: &[f64; WAVE_FLOAT_SCRATCH_LEN],
    out_buf: &mut [u8],
) -> (f64, i32) {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "small positive constant"
    )]
    let click_end = if spec.cue == 0 {
        (f64::from(SAMPLE_RATE) * 0.014) as usize
    } else {
        spec.samples
    };
    let mut filter = FourPoleFilter {
        lp: [0.0; 4],
        click_end,
        coef: spec.coef,
    };
    let raw_cue = spec.cue == 1 || spec.cue == 2 || spec.cue == 6;
    let (pcm_slots, _) = out_buf[WAVE_HEADER_BYTES..].as_chunks_mut::<2>();
    let (mut energy, mut peak) = (0.0_f64, 0_i32);
    for (i, (&src, dst)) in float_buf
        .iter()
        .zip(pcm_slots)
        .enumerate()
        .take(spec.samples)
    {
        let sample = encode_filtered_sample(i, src, (spec.samples, raw_cue), &mut filter);
        let s32 = i32::from(sample);
        energy += f64::from(s32) * f64::from(s32);
        peak = peak.max(s32.abs());
        *dst = sample.to_le_bytes();
    }
    (energy, peak)
}

#[inline]
fn contains_u16(haystack: &[u16], needle: &str) -> bool {
    let nlen = needle.len();
    if nlen == 0 {
        return true;
    }
    if haystack.len() < nlen {
        return false;
    }
    let nb = needle.as_bytes();
    haystack
        .windows(nlen)
        .any(|win| win.iter().zip(nb).all(|(&h, &n)| h == u16::from(n)))
}

#[inline]
fn starts_with_u16(haystack: &[u16], prefix: &str) -> bool {
    let plen = prefix.len();
    if haystack.len() < plen {
        return false;
    }
    haystack[..plen]
        .iter()
        .zip(prefix.as_bytes())
        .all(|(&h, &p)| h == u16::from(p))
}

/// Classifies a UTF-16 WPF element name and tab-item flag into an [`InteractionCue`].
#[must_use]
pub fn classify_action_name_u16(name: &[u16], is_tab_item: bool) -> InteractionCue {
    if contains_u16(name, "Cancel") || contains_u16(name, "Close") || contains_u16(name, "Dismiss")
    {
        return InteractionCue::Click;
    }
    if contains_u16(name, "ClearSearch")
        || contains_u16(name, "SearchingClear")
        || contains_u16(name, "Pill")
        || contains_u16(name, "Reveal")
    {
        return InteractionCue::Select;
    }
    if is_tab_item
        || starts_with_u16(name, "Nav")
        || contains_u16(name, "Tab")
        || contains_u16(name, "IconButton")
        || contains_u16(name, "BackButton")
        || contains_u16(name, "Header")
    {
        return InteractionCue::Navigate;
    }
    if contains_u16(name, "Delete")
        || contains_u16(name, "Remove")
        || contains_u16(name, "Clear")
        || contains_u16(name, "Reset")
        || contains_u16(name, "Empty")
        || contains_u16(name, "Disconnect")
    {
        return InteractionCue::Delete;
    }
    classify_confirm_transport_menu_u16(name)
}

fn classify_confirm_transport_menu_u16(name: &[u16]) -> InteractionCue {
    if contains_u16(name, "Save")
        || contains_u16(name, "Apply")
        || contains_u16(name, "Copy")
        || contains_u16(name, "Confirm")
        || contains_u16(name, "Approve")
        || contains_u16(name, "Unlock")
        || contains_u16(name, "Connect")
        || contains_u16(name, "Export")
        || contains_u16(name, "Import")
        || contains_u16(name, "Download")
        || contains_u16(name, "Replace")
        || contains_u16(name, "TranslateButton")
    {
        return InteractionCue::Confirm;
    }
    if contains_u16(name, "Play")
        || contains_u16(name, "Pause")
        || contains_u16(name, "Next")
        || contains_u16(name, "Prev")
        || contains_u16(name, "CountdownStart")
        || contains_u16(name, "CountdownPlus")
        || contains_u16(name, "CountdownMinus")
        || contains_u16(name, "StopButton")
        || contains_u16(name, "MuteButton")
    {
        return InteractionCue::Transport;
    }
    if starts_with_u16(name, "Menu")
        || contains_u16(name, "More")
        || contains_u16(name, "SettingsButton")
    {
        return InteractionCue::Menu;
    }
    InteractionCue::Click
}

/// Classifies a UTF-8 WPF element name and tab-item flag into an [`InteractionCue`].
#[must_use]
pub fn classify_action_name(name: &str, is_tab_item: bool) -> InteractionCue {
    if name.len() <= 128 {
        let mut stack = [0u16; 128];
        let mut len = 0usize;
        for unit in name.encode_utf16() {
            if len < stack.len() {
                stack[len] = unit;
                len += 1;
            }
        }
        return classify_action_name_u16(&stack[..len], is_tab_item);
    }
    let units: Vec<u16> = name.encode_utf16().collect();
    classify_action_name_u16(&units, is_tab_item)
}

/// Applies Spotlight SFX two-pole `0.26` low-pass softening and `22000 / max` peak normalization.
pub fn soften_and_normalize_pcm(pcm: &mut Vec<i16>, channels: usize) {
    if channels == 0 || channels > 8 {
        return;
    }
    let usable = pcm.len() - (pcm.len() % channels);
    pcm.truncate(usable);
    let max_after = apply_two_pole_lowpass(pcm, channels);
    normalize_pcm_peak(pcm, max_after);
}

fn apply_two_pole_lowpass(pcm: &mut [i16], channels: usize) -> i32 {
    const LOW_PASS_COEF: f64 = 0.26;
    let mut pole1 = [0.0_f64; 8];
    let mut pole2 = [0.0_f64; 8];
    let mut max_after = 1_i32;

    for (i, sample) in pcm.iter_mut().enumerate() {
        let ch = i % channels;
        let x = f64::from(*sample);
        pole1[ch] += LOW_PASS_COEF * (x - pole1[ch]);
        pole2[ch] += LOW_PASS_COEF * (pole1[ch] - pole2[ch]);
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Filtered 16-bit PCM sample fits easily in i32"
        )]
        let filtered = pole2[ch].round() as i32;
        max_after = max_after.max(filtered.abs());
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Clamped to i16::MIN..=i16::MAX"
        )]
        let clamped = filtered.clamp(-32_768, 32_767) as i16;
        *sample = clamped;
    }
    max_after
}

fn normalize_pcm_peak(pcm: &mut [i16], max_after: i32) {
    const MAX_NORMALIZE_GAIN: f64 = 2.8;
    const NORMALIZE_TARGET: f64 = 22_000.0;
    const PCM_CLAMP: i32 = 28_000;
    let scale = MAX_NORMALIZE_GAIN.min(NORMALIZE_TARGET / f64::from(max_after));
    for sample in pcm.iter_mut() {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Scaled sample clamped to [-28000, 28000] fits in i16"
        )]
        let normalized =
            ((f64::from(*sample) * scale).round() as i32).clamp(-PCM_CLAMP, PCM_CLAMP) as i16;
        *sample = normalized;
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
    fn create_wave_validates_args_and_capacity() {
        let mut scratch_vec = vec![0.0_f64; WAVE_FLOAT_SCRATCH_LEN];
        let scratch: &mut [f64; WAVE_FLOAT_SCRATCH_LEN] = (&mut *scratch_vec).try_into().unwrap();
        let mut buf = vec![0u8; 16_384];
        assert!(create_wave(0, -1, &mut buf, scratch).is_err());
        assert!(create_wave(0, 6, &mut buf, scratch).is_err());
        assert!(matches!(
            create_wave(0, 0, &mut buf[..44], scratch),
            Err(VnCoreError::BufferTooSmall { required: 1984 })
        ));
        let len = create_wave(999, 0, &mut buf, scratch).unwrap();
        assert_eq!(len, 1984);
        assert_eq!(&buf[0..4], b"RIFF");
        assert_eq!(&buf[8..16], b"WAVEfmt ");
        assert_eq!(&buf[36..40], b"data");
    }

    #[test]
    fn soften_and_normalize_bounds_samples() {
        let mut pcm = vec![30_000_i16, -30_000, 15_000, -15_000, 0, 0, 500];
        soften_and_normalize_pcm(&mut pcm, 2);
        assert_eq!(pcm.len(), 6);
        assert!(pcm.iter().all(|&s| (-28_000..=28_000).contains(&s)));
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn interaction_gate_never_repeats_variant_for_same_cue(
            cue in 0i32..10,
            rands in prop::collection::vec(any::<u32>(), 1..12),
        ) {
            let mut gate = InteractionGate::default();
            let mut now = 1_000_i64;
            let mut prev_variant: Option<i32> = None;
            for r in rands {
                let dec = gate.evaluate(GateEvalInput {
                    cue,
                    now_ms: now,
                    has_override: false,
                    random: r,
                }).unwrap();
                if dec.allow {
                    prop_assert!((0..6).contains(&dec.variant));
                    if let Some(prev) = prev_variant {
                        prop_assert_ne!(dec.variant, prev);
                    }
                    prev_variant = Some(dec.variant);
                }
                now += 200;
            }
        }
    }
}
