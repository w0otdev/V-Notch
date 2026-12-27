//! Ambient dust particle physics and deterministic R2/xorshift32 spawning.

use crate::VnCoreError;

const MIN_PARTICLES: usize = 24;
/// Maximum ambient dust particles allocated/initialized in one container (`180`).
pub const MAX_PARTICLES: usize = 180;
const TINT_VARIANTS: i32 = 3;
const R2_ALPHA_X: f64 = 0.754_877_666_246_692_7;
const R2_ALPHA_Y: f64 = 0.569_840_290_998_053_2;
const DUST_TINTS_RGB: [[u8; 3]; 3] = [[0xF6, 0xF8, 0xFC], [0xE0, 0xE6, 0xF2], [0xC8, 0xD1, 0xE0]];

/// Target `PBGRA32` surface geometry for [`dust_particles_rasterize_pbgra32`].
#[derive(Debug, Clone, Copy)]
pub struct DustRasterSurface {
    /// Surface width in device pixels.
    pub pixel_width: usize,
    /// Surface height in device pixels.
    pub pixel_height: usize,
    /// Row stride in `u32` pixels (`back_buffer_stride / 4`).
    pub stride_pixels: usize,
    /// DPI scale factor (`device_pixels / dips`).
    pub dpi_scale: f32,
}

/// Mutable RNG and Halton/R2 sequence cursor for dust particle spawning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DustRngState {
    /// Non-zero xorshift32 PRNG state (`0` falls back to `1`).
    pub rng_state: u32,
    /// Monotonic R2 sequence counter.
    pub r2_sequence: i32,
}

/// Naturally aligned dust particle state.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DustParticle {
    /// Horizontal position in DIPs.
    pub x: f32,
    /// Vertical position in DIPs.
    pub y: f32,
    /// Horizontal velocity in DIPs/sec.
    pub vx: f32,
    /// Vertical velocity in DIPs/sec.
    pub vy: f32,
    /// Base particle radius in DIPs.
    pub base_radius: f32,
    /// Current rendered radius in DIPs.
    pub radius: f32,
    /// Peak lifecycle alpha.
    pub peak_alpha: f32,
    /// Current rendered alpha.
    pub alpha: f32,
    /// Normalized lifetime progress `[0.0, 1.0)`.
    pub life: f32,
    /// Lifetime advance rate (`1.0 / lifetime_seconds`).
    pub life_speed: f32,
    /// Phase offset for sinusoidal twinkle.
    pub twinkle_phase: f32,
    /// Palette tint variant index (`0..3`).
    pub tint_index: u8,
}

/// Parameters for advancing dust particles by one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DustStepInput {
    /// Container width in DIPs.
    pub width: f64,
    /// Container height in DIPs.
    pub height: f64,
    /// Frame delta time in seconds.
    pub dt: f32,
    /// Whether particles are currently dissolving outward.
    pub is_dissolving: bool,
    /// Dissolve progress in `[0.0, 1.0]`.
    pub dissolve_progress: f64,
    /// Reform alpha multiplier in `[0.0, 1.0]`.
    pub reform_progress: f64,
}

#[inline]
fn dust_next_float(rng_state: &mut u32) -> f32 {
    let mut x = *rng_state;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *rng_state = x;
    #[allow(
        clippy::cast_precision_loss,
        reason = "Lower 24 bits fit exactly in f32 mantissa"
    )]
    let mantissa = (x & 0x00FF_FFFF) as f32;
    mantissa * (1.0f32 / 16_777_216.0f32)
}

#[inline]
fn fast_sin_f32(x: f32) -> f32 {
    let scaled = x * std::f32::consts::FRAC_1_PI;
    let biased = scaled + 0.5f32.copysign(x);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "Particle phases are small positive values in [0, 20]; truncating float->i32 compiles to cvttss2si"
    )]
    let (k, k_f) = (biased as i32, (biased as i32) as f32);
    let r = x - k_f * std::f32::consts::PI;
    let r2 = r * r;
    let poly = 1.0f32
        + r2 * (-1.0f32 / 6.0f32
            + r2 * (1.0f32 / 120.0f32
                + r2 * (-1.0f32 / 5040.0f32
                    + r2 * (1.0f32 / 362_880.0f32 - r2 / 39_916_800.0f32))));
    let sign = if (k & 1) == 0 { 1.0f32 } else { -1.0f32 };
    (r * poly) * sign
}

#[inline]
fn dust_compute_lifecycle_alpha(life: f32, peak_alpha: f32, twinkle_phase: f32) -> f32 {
    let fade_in = (life * (1.0f32 / 0.22f32)).clamp(0.0f32, 1.0f32);
    let fade_out = ((1.0f32 - life) * (1.0f32 / 0.26f32)).clamp(0.0f32, 1.0f32);
    let t = fade_in.min(fade_out);
    let envelope = t * t * (3.0f32 - 2.0f32 * t);
    let twinkle =
        0.82f32 + 0.18f32 * fast_sin_f32(life * std::f32::consts::TAU * 1.5f32 + twinkle_phase);
    peak_alpha * envelope * twinkle
}

#[cold]
#[inline(never)]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Coordinates and velocities are small UI DIPs bounded within f32 range"
)]
fn dust_spawn_particle(
    particle: &mut DustParticle,
    bounds: (f64, f64),
    random_life_phase: bool,
    state: &mut DustRngState,
) {
    let (width, height) = bounds;
    state.r2_sequence = state.r2_sequence.wrapping_add(1);
    let seq = state.r2_sequence;
    let r2_u = ((0.5 + f64::from(seq) * R2_ALPHA_X) % 1.0).rem_euclid(1.0);
    let r2_v = ((0.5 + f64::from(seq) * R2_ALPHA_Y) % 1.0).rem_euclid(1.0);

    let jitter_x = (f64::from(dust_next_float(&mut state.rng_state)) - 0.5) * 4.5;
    let jitter_y = (f64::from(dust_next_float(&mut state.rng_state)) - 0.5) * 3.0;
    let pad_x = (width * 0.04).min(3.0);
    let pad_y = (height * 0.08).min(2.0);
    let pos_x = (pad_x + r2_u * (width - pad_x * 2.0).max(4.0) + jitter_x)
        .clamp(pad_x, width - pad_x) as f32;
    let pos_y = (pad_y + r2_v * (height - pad_y * 2.0).max(4.0) + jitter_y)
        .clamp(pad_y, height - pad_y) as f32;

    assign_particle_kinematics(
        particle,
        (pos_x, pos_y),
        (seq, random_life_phase),
        &mut state.rng_state,
    );
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Particle velocities and radii are small scalars fitting in f32"
)]
fn assign_particle_kinematics(
    particle: &mut DustParticle,
    pos: (f32, f32),
    seq_phase: (i32, bool),
    rng: &mut u32,
) {
    let (seq, random_life_phase) = seq_phase;
    let size_roll = dust_next_float(rng);
    let radius = if size_roll < 0.62f32 {
        0.62f32 + dust_next_float(rng) * 0.24f32
    } else if size_roll < 0.90f32 {
        0.88f32 + dust_next_float(rng) * 0.24f32
    } else {
        1.14f32 + dust_next_float(rng) * 0.22f32
    };
    let angle = dust_next_float(rng) * std::f32::consts::TAU;
    let speed = 7.5f32 + dust_next_float(rng) * 14.5f32;
    let lifetime = 0.60f32 + dust_next_float(rng) * 0.85f32;
    let life = if random_life_phase {
        dust_next_float(rng)
    } else {
        0.0f32
    };
    let peak_alpha = if size_roll < 0.62f32 {
        0.42f32 + dust_next_float(rng) * 0.46f32
    } else {
        0.55f32 + dust_next_float(rng) * 0.40f32
    };

    let (sin_a, cos_a) = angle.sin_cos();
    particle.x = pos.0;
    particle.y = pos.1;
    particle.vx = cos_a * speed;
    particle.vy = sin_a * speed * 0.78f32;
    particle.base_radius = radius;
    particle.radius = radius;
    particle.peak_alpha = peak_alpha;
    particle.life = life;
    particle.life_speed = 1.0f32 / lifetime;
    particle.twinkle_phase = dust_next_float(rng) * std::f32::consts::TAU;
    particle.tint_index = u8::try_from(seq.rem_euclid(TINT_VARIANTS)).unwrap_or(0);
    particle.alpha = dust_compute_lifecycle_alpha(life, peak_alpha, particle.twinkle_phase);
}

/// Initializes an active slice of dust particles inside `particles` and returns the active count.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `particles` is empty.
pub fn dust_particles_init(
    particles: &mut [DustParticle],
    width: f64,
    height: f64,
    state: &mut DustRngState,
) -> Result<usize, VnCoreError> {
    if particles.is_empty() {
        return Err(VnCoreError::InvalidArg("particle buffer cannot be empty"));
    }

    let w = width.max(12.0);
    let h = height.max(14.0);

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Area-derived particle count is clamped to [24, 180]"
    )]
    let target_count = ((w * h) / 22.0).round_ties_even().clamp(0.0, 180.0) as usize;
    let max_allowed = MAX_PARTICLES.min(particles.len());
    let min_allowed = MIN_PARTICLES.min(max_allowed);
    let active_count = target_count.clamp(min_allowed, max_allowed);

    if state.rng_state == 0 {
        state.rng_state = 1;
    }
    for particle in &mut particles[..active_count] {
        dust_spawn_particle(particle, (w, h), true, state);
    }
    Ok(active_count)
}

/// Advances `particles` by `input.dt` seconds, respawning expired or out-of-bounds particles.
#[allow(
    clippy::cast_possible_truncation,
    reason = "Dissolve/reform factors are normalized [0, 1] scalars cast to f32"
)]
pub fn dust_particles_step(
    particles: &mut [DustParticle],
    input: &DustStepInput,
    state: &mut DustRngState,
) {
    if particles.is_empty() || !input.dt.is_finite() || input.dt <= 0.0 {
        return;
    }
    let dt = input.dt.min(0.25);
    if input.is_dissolving {
        step_dissolving(particles, input, dt);
        return;
    }

    let (w, h) = (input.width.max(12.0), input.height.max(14.0));
    let (max_w, max_h) = ((w as f32) - 1.5f32, (h as f32) - 1.5f32);
    let reform_factor = input.reform_progress as f32;
    if state.rng_state == 0 {
        state.rng_state = 1;
    }

    for particle in particles {
        particle.life += particle.life_speed * dt;
        let curl = fast_sin_f32(particle.twinkle_phase + particle.life * 4.2f32) * 6.0f32;
        particle.x += (particle.vx + curl * 0.25f32) * dt;
        particle.y += (particle.vy - curl * 0.18f32) * dt;

        if particle.life < 1.0f32
            && (1.5f32..=max_w).contains(&particle.x)
            && (1.5f32..=max_h).contains(&particle.y)
        {
            particle.alpha = dust_compute_lifecycle_alpha(
                particle.life,
                particle.peak_alpha,
                particle.twinkle_phase,
            ) * reform_factor;
        } else {
            dust_spawn_particle(particle, (w, h), false, state);
            particle.alpha *= reform_factor;
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Dissolve factors are normalized [0, 1] scalars cast to f32"
)]
fn step_dissolving(particles: &mut [DustParticle], input: &DustStepInput, dt: f32) {
    let drag = (-4.8f32 * dt).exp();
    let remain = (1.0 - input.dissolve_progress) as f32;
    let alpha_fade = remain * remain;
    let radius_scale = 1.0f32 - (input.dissolve_progress as f32) * 0.35f32;
    for particle in particles {
        particle.x += particle.vx * dt;
        particle.y += particle.vy * dt;
        particle.vx *= drag;
        particle.vy *= drag;
        particle.radius = (particle.base_radius * radius_scale).max(0.35f32);
        particle.alpha = particle.peak_alpha * alpha_fade;
    }
}

/// Applies a radial outward scatter impulse from `origin` to all active dust particles.
#[allow(
    clippy::cast_possible_truncation,
    reason = "Container dimensions are small UI DIPs fitting in f32"
)]
pub fn dust_particles_dissolve_impulse(
    particles: &mut [DustParticle],
    bounds: (f64, f64),
    origin: (f32, f32),
    rng_state: &mut u32,
) {
    let w = bounds.0.max(12.0);
    let h = bounds.1.max(14.0);
    let max_dist = ((w * w + h * h) as f32).sqrt().max(24.0f32);
    let (origin_x, origin_y) = origin;

    let mut rng = if *rng_state == 0 { 1 } else { *rng_state };
    for particle in particles {
        let dx = particle.x - origin_x;
        let dy = particle.y - origin_y;
        let dist = dx.hypot(dy);

        let base_angle = if dist > 0.5f32 {
            dy.atan2(dx)
        } else {
            dust_next_float(&mut rng) * std::f32::consts::TAU
        };
        let scatter_angle = base_angle + (dust_next_float(&mut rng) - 0.5f32) * 0.65f32;
        let proximity = 1.0f32 - (dist / max_dist).clamp(0.0f32, 0.75f32);
        let speed =
            (85.0f32 + dust_next_float(&mut rng) * 165.0f32) * (0.75f32 + 0.55f32 * proximity);

        let (sin_s, cos_s) = scatter_angle.sin_cos();
        particle.vx = cos_s * speed;
        particle.vy = sin_s * speed;
        particle.peak_alpha = particle
            .alpha
            .max(0.45f32 + dust_next_float(&mut rng) * 0.45f32);
    }
    *rng_state = rng;
}

#[inline]
const fn mul_div_255(a: u32, b: u32) -> u32 {
    let t = a * b + 128;
    (t + (t >> 8)) >> 8
}

#[inline]
fn blend_premul_pbgra32(dst: u32, tint_rgb: [u8; 3], src_alpha: u32) -> u32 {
    if src_alpha == 0 {
        return dst;
    }
    let sr = mul_div_255(u32::from(tint_rgb[0]), src_alpha);
    let sg = mul_div_255(u32::from(tint_rgb[1]), src_alpha);
    let sb = mul_div_255(u32::from(tint_rgb[2]), src_alpha);
    if dst == 0 || src_alpha >= 255 {
        return (src_alpha << 24) | (sr << 16) | (sg << 8) | sb;
    }
    let inv = 255 - src_alpha;
    let db = mul_div_255(dst & 0xFF, inv) + sb;
    let dg = mul_div_255((dst >> 8) & 0xFF, inv) + sg;
    let dr = mul_div_255((dst >> 16) & 0xFF, inv) + sr;
    let da = mul_div_255((dst >> 24) & 0xFF, inv) + src_alpha;
    (da.min(255) << 24) | (dr.min(255) << 16) | (dg.min(255) << 8) | db.min(255)
}

#[inline]
fn dust_pixel_coverage(r: f32, inner_sq: f32, d2: f32) -> f32 {
    if d2 <= inner_sq {
        1.0
    } else {
        (r + 0.5 - d2.sqrt()).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Copy)]
struct SplatRect {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    cx: f32,
    cy: f32,
    r: f32,
    inner_sq: f32,
    outer_sq: f32,
    base_alpha: f32,
    tint: [u8; 3],
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "Bounds are validated within surface dimensions and alpha is non-negative"
)]
fn splat_particle_rect(out_pbgra: &mut [u32], stride_pixels: usize, rect: SplatRect) {
    for py in rect.y0..=rect.y1 {
        let dy = (py as f32 + 0.5) - rect.cy;
        let dy2 = dy * dy;
        let row_base = py * stride_pixels;
        let mut dx = (rect.x0 as f32 + 0.5) - rect.cx;
        for slot in &mut out_pbgra[row_base + rect.x0..=row_base + rect.x1] {
            let d2 = dx * dx + dy2;
            dx += 1.0;
            if d2 < rect.outer_sq {
                let cov = dust_pixel_coverage(rect.r, rect.inner_sq, d2);
                let sa = (rect.base_alpha * cov + 0.5) as u32;
                *slot = blend_premul_pbgra32(*slot, rect.tint, sa);
            }
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "Bounds are clamped to [0, surf.pixel_width/height) prior to usize cast"
)]
fn splat_particle_pbgra32(p: &DustParticle, out_pbgra: &mut [u32], surf: DustRasterSurface) {
    if p.alpha <= 0.015 || !p.x.is_finite() || !p.y.is_finite() || !p.radius.is_finite() {
        return;
    }
    let (cx, cy) = (p.x * surf.dpi_scale, p.y * surf.dpi_scale);
    let r = (p.radius * surf.dpi_scale).max(0.65);
    let reach = r + 0.55;
    let max_x = surf.pixel_width.saturating_sub(1) as f32;
    let max_y = surf.pixel_height.saturating_sub(1) as f32;
    if cx + reach < 0.0 || cy + reach < 0.0 || cx - reach > max_x || cy - reach > max_y {
        return;
    }
    let rect = SplatRect {
        x0: (cx - reach).floor().max(0.0) as usize,
        y0: (cy - reach).floor().max(0.0) as usize,
        x1: (cx + reach).ceil().min(max_x) as usize,
        y1: (cy + reach).ceil().min(max_y) as usize,
        cx,
        cy,
        r,
        inner_sq: if r > 0.5 { (r - 0.5) * (r - 0.5) } else { -1.0 },
        outer_sq: reach * reach,
        base_alpha: (p.alpha.clamp(0.0, 1.0) * 242.0).clamp(8.0, 245.0),
        tint: DUST_TINTS_RGB[usize::from(p.tint_index) % DUST_TINTS_RGB.len()],
    };
    splat_particle_rect(out_pbgra, surf.stride_pixels, rect);
}

/// Clears `out_pbgra` and rasterizes active anti-aliased spoiler dust motes in premultiplied `PBGRA32`.
pub fn dust_particles_rasterize_pbgra32(
    particles: &[DustParticle],
    out_pbgra: &mut [u32],
    surf: DustRasterSurface,
) {
    if surf.pixel_width == 0
        || surf.pixel_height == 0
        || surf.stride_pixels < surf.pixel_width
        || !surf.dpi_scale.is_finite()
        || surf.dpi_scale <= 0.0
    {
        return;
    }
    let Some(needed) = (surf.pixel_height - 1)
        .checked_mul(surf.stride_pixels)
        .and_then(|v| v.checked_add(surf.pixel_width))
    else {
        return;
    };
    if out_pbgra.len() < needed {
        return;
    }
    if surf.stride_pixels == surf.pixel_width {
        out_pbgra[..needed].fill(0);
    } else {
        for y in 0..surf.pixel_height {
            let start = y * surf.stride_pixels;
            out_pbgra[start..start + surf.pixel_width].fill(0);
        }
    }
    for p in particles {
        splat_particle_pbgra32(p, out_pbgra, surf);
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn fast_sin_f32_matches_libm_within_ulp_tolerance() {
        for i in -500..=500 {
            #[allow(clippy::cast_precision_loss, reason = "Test loop index fits in f32")]
            let x = (i as f32) * 0.05;
            let err = (fast_sin_f32(x) - x.sin()).abs();
            assert!(err < 1e-5, "x={x} err={err}");
        }
    }

    #[test]
    fn dust_init_step_is_deterministic() {
        let mut buf_a = [DustParticle::default(); 64];
        let mut buf_b = [DustParticle::default(); 64];
        let mut state_a = DustRngState {
            rng_state: 42,
            r2_sequence: 0,
        };
        let mut state_b = DustRngState {
            rng_state: 42,
            r2_sequence: 0,
        };
        let act_a = dust_particles_init(&mut buf_a, 120.0, 32.0, &mut state_a).unwrap();
        let act_b = dust_particles_init(&mut buf_b, 120.0, 32.0, &mut state_b).unwrap();
        assert_eq!(act_a, act_b);
        #[cfg(not(miri))]
        assert_eq!(buf_a[0], buf_b[0]);
        #[cfg(miri)]
        {
            // Miri deliberately adds <= few-ULP nondeterminism to libm `sin`/`cos`.
            let (a, b) = (buf_a[0], buf_b[0]);
            assert_eq!(a.x, b.x);
            assert_eq!(a.y, b.y);
            assert!((a.vx - b.vx).abs() < 1e-4);
            assert!((a.vy - b.vy).abs() < 1e-4);
            assert_eq!(a.tint_index, b.tint_index);
        }
    }

    #[test]
    fn dust_step_and_impulse_remain_finite() {
        let mut state_zero = DustRngState {
            rng_state: 0,
            r2_sequence: 0,
        };
        let mut full = [DustParticle::default(); 180];
        let active = dust_particles_init(&mut full, 200.0, 36.0, &mut state_zero).unwrap();
        assert!((24..=180).contains(&active));
        let step_in = DustStepInput {
            width: 200.0,
            height: 36.0,
            dt: 0.016,
            is_dissolving: false,
            dissolve_progress: 0.0,
            reform_progress: 1.0,
        };
        for _ in 0..5 {
            dust_particles_step(&mut full[..active], &step_in, &mut state_zero);
        }
        dust_particles_dissolve_impulse(
            &mut full[..active],
            (200.0, 36.0),
            (100.0, 18.0),
            &mut state_zero.rng_state,
        );
        let dissolve_in = DustStepInput {
            is_dissolving: true,
            dissolve_progress: 0.5,
            ..step_in
        };
        dust_particles_step(&mut full[..active], &dissolve_in, &mut state_zero);
        assert!(full[..active].iter().all(|p| p.x.is_finite()
            && p.y.is_finite()
            && p.alpha.is_finite()
            && p.tint_index < 3));
    }

    #[test]
    fn dust_step_guards_nan_and_large_dt_and_recovers_poisoned_particles() {
        let mut state = DustRngState {
            rng_state: 7,
            r2_sequence: 0,
        };
        let mut buf = [DustParticle::default(); 64];
        let active = dust_particles_init(&mut buf, 160.0, 40.0, &mut state).unwrap();
        let all_finite = |ps: &[DustParticle]| {
            ps.iter().all(|p| {
                p.x.is_finite() && p.y.is_finite() && p.life.is_finite() && p.alpha.is_finite()
            })
        };
        let base = DustStepInput {
            width: 160.0,
            height: 40.0,
            dt: 0.016,
            is_dissolving: false,
            dissolve_progress: 0.0,
            reform_progress: 1.0,
        };
        for dt in [f32::NAN, f32::INFINITY, -0.5, 50.0] {
            let step = DustStepInput { dt, ..base };
            dust_particles_step(&mut buf[..active], &step, &mut state);
            let dissolve = DustStepInput {
                is_dissolving: true,
                dissolve_progress: 0.25,
                ..step
            };
            dust_particles_step(&mut buf[..active], &dissolve, &mut state);
            assert!(all_finite(&buf[..active]));
        }
        buf[0].x = f32::NAN;
        buf[1].y = f32::NAN;
        buf[2].life = f32::NAN;
        dust_particles_step(&mut buf[..active], &base, &mut state);
        assert!(all_finite(&buf[..3]));
    }

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]

        #[test]
        fn dust_init_produces_valid_particles(
            width in 10.0f64..600.0,
            height in 10.0f64..200.0,
            seed in any::<u32>(),
        ) {
            let mut buf = [DustParticle::default(); 180];
            let mut state = DustRngState { rng_state: seed, r2_sequence: 0 };
            let count = dust_particles_init(&mut buf, width, height, &mut state).unwrap();
            prop_assert!((24..=180).contains(&count));
            for p in &buf[..count] {
                prop_assert!(p.x.is_finite() && p.y.is_finite() && p.radius > 0.0);
                prop_assert!(p.tint_index < 3);
            }
        }
    }
}
