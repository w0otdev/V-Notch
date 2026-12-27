//! Thinking and Agent orb 3D-projected dot geometry and shuffled-bag state sequence.

use std::sync::LazyLock;

use crate::VnCoreError;

/// Maximum number of dots emitted by any orb state (`Composing` = 208).
pub const ORB_DOT_CAPACITY: usize = 208;

const REFERENCE_SIZE: f64 = 40.0;
const PRESET_BLEND: f64 = (REFERENCE_SIZE - 20.0) / 44.0;
const TRIANGLE_VERTS: [(f64, f64); 3] = [(0.0, -0.26), (0.24, 0.16), (-0.24, 0.16)];
const SQUARE_VERTS: [(f64, f64); 5] = [
    (0.0, -0.2),
    (0.2, -0.2),
    (0.2, 0.2),
    (-0.2, 0.2),
    (-0.2, -0.2),
];

/// Orb visual state variant for frame synthesis.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrbFrameKind {
    /// Small-orb working orbit animation (`39` dots).
    Working = 0,
    /// Small-orb composing wave ribbon (`208` dots).
    Composing = 1,
    /// Thinking-orb Rubik cube-sphere lattice solve (`152` dots).
    ThinkingSolving = 2,
    /// Agent-orb latitude search scan (`112` dots).
    Searching = 3,
    /// Agent-orb morphing circle/triangle/square (`18` dots).
    Shaping = 4,
    /// Agent-orb audio-wave sphere (`82` dots).
    Listening = 5,
    /// Agent-orb multi-move lattice solve (`<= 160` dots).
    AgentSolving = 6,
}

impl TryFrom<u32> for OrbFrameKind {
    type Error = VnCoreError;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Working),
            1 => Ok(Self::Composing),
            2 => Ok(Self::ThinkingSolving),
            3 => Ok(Self::Searching),
            4 => Ok(Self::Shaping),
            5 => Ok(Self::Listening),
            6 => Ok(Self::AgentSolving),
            _ => Err(VnCoreError::InvalidArg("unknown OrbFrameKind")),
        }
    }
}

/// Agent orb animation state cycled by [`OrbSequence`].
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentOrbState {
    /// Scanning sphere state.
    Searching = 3,
    /// Resampled polygon morph state.
    Shaping = 4,
    /// Pulsating sphere wave state.
    Listening = 5,
    /// Scrambled/unscrambled cube-sphere solve state.
    Solving = 6,
}

/// Projected 2D dot with depth and ink shading for WPF rendering.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct OrbDot {
    /// Horizontal center coordinate in DIPs.
    pub x: f64,
    /// Vertical center coordinate in DIPs.
    pub y: f64,
    /// Projected depth coordinate (sorted back-to-front).
    pub z: f64,
    /// Dot radius in DIPs.
    pub radius: f64,
    /// Ink darkness `[0.0, 1.0]`.
    pub ink: f64,
    /// Dot opacity `[0.0, 1.0]`.
    pub alpha: f64,
}

#[derive(Debug, Clone, Copy)]
struct Vec3 {
    x: f64,
    y: f64,
    z: f64,
}

#[derive(Debug, Clone, Copy)]
struct SolveTurn {
    axis: u8,
    side: f64,
    direction: f64,
}

const SOLVE_TURNS: [SolveTurn; 6] = [
    SolveTurn {
        axis: 0,
        side: 1.0,
        direction: 1.0,
    },
    SolveTurn {
        axis: 1,
        side: -1.0,
        direction: -1.0,
    },
    SolveTurn {
        axis: 2,
        side: 1.0,
        direction: -1.0,
    },
    SolveTurn {
        axis: 0,
        side: -1.0,
        direction: -1.0,
    },
    SolveTurn {
        axis: 1,
        side: 1.0,
        direction: 1.0,
    },
    SolveTurn {
        axis: 2,
        side: -1.0,
        direction: 1.0,
    },
];

static SOLVE_POINTS: LazyLock<[Vec3; 152]> = LazyLock::new(build_solve_points);

#[derive(Debug, Clone, Copy)]
struct AgentMove {
    axis: u8,
    low: f64,
    high: f64,
    angle: f64,
}

static AGENT_MOVES: LazyLock<[AgentMove; 14]> = LazyLock::new(build_agent_moves);
static REF_RADIUS_SCALE: LazyLock<f64> = LazyLock::new(|| (REFERENCE_SIZE / 300.0).powf(0.6));
static COMPOSING_ANGLE_SC: LazyLock<[(f64, f64); 20]> = LazyLock::new(|| {
    let mut arr = [(0.0f64, 0.0f64); 20];
    for (k, slot) in arr.iter_mut().enumerate() {
        #[allow(clippy::cast_precision_loss, reason = "Dot index 0..20 fits in f64")]
        let angle = (k as f64) / 20.0 * std::f64::consts::TAU;
        *slot = angle.sin_cos();
    }
    arr
});
static COMPOSING_LANE_SC: LazyLock<[(f64, f64); 10]> = LazyLock::new(|| {
    let mut arr = [(0.0f64, 0.0f64); 10];
    for (lane, slot) in arr.iter_mut().enumerate() {
        #[allow(clippy::cast_precision_loss, reason = "Lane index 0..10 fits in f64")]
        let angle = (lane as f64) * 0.22;
        *slot = angle.sin_cos();
    }
    arr
});
static COMPOSING_CORE_UNIT: LazyLock<[Vec3; 8]> = LazyLock::new(|| {
    let mut pts = [Vec3 {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    }; 8];
    let golden = std::f64::consts::PI * (3.0 - 5.0f64.sqrt());
    for (i, slot) in pts.iter_mut().enumerate() {
        #[allow(clippy::cast_precision_loss, reason = "Index 0..8 fits in f64")]
        let fi = i as f64;
        let y = 1.0 - 2.0 * (fi + 0.5) / 8.0;
        let radial = (1.0 - y * y).sqrt();
        let (sin_a, cos_a) = (fi * golden).sin_cos();
        *slot = Vec3 {
            x: radial * cos_a,
            y,
            z: radial * sin_a,
        };
    }
    pts
});

fn build_solve_points() -> [Vec3; 152] {
    let mut points = [Vec3 {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    }; 152];
    let mut idx = 0usize;
    let coords = [-5i32, -3, -1, 1, 3, 5];
    for ix in coords {
        for iy in coords {
            for iz in coords {
                if ix.abs().max(iy.abs()).max(iz.abs()) != 5 {
                    continue;
                }
                let (fx, fy, fz) = (f64::from(ix), f64::from(iy), f64::from(iz));
                let len = (fx * fx + fy * fy + fz * fz).sqrt();
                if idx < points.len() {
                    points[idx] = Vec3 {
                        x: fx / len,
                        y: fy / len,
                        z: fz / len,
                    };
                    idx += 1;
                }
            }
        }
    }
    points
}

fn build_agent_moves() -> [AgentMove; 14] {
    let mut moves = [AgentMove {
        axis: 0,
        low: 0.0,
        high: 0.5,
        angle: 0.0,
    }; 14];
    for (i, slot) in moves.iter_mut().enumerate() {
        #[allow(clippy::cast_precision_loss, reason = "Move index 0..14 fits in f64")]
        let fi = i as f64;
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "Axis index is bounded to 0..=2"
        )]
        let axis = ((orb_hash(fi, 2.3) * 3.0).floor() as usize).min(2) as u8;
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss,
            reason = "Band index is bounded to 0..=3"
        )]
        let band = ((orb_hash(fi, 5.9) * 4.0).floor() as usize).min(3) as f64;
        let low = -1.0 + 0.5 * band;
        let dir = if orb_hash(fi, 7.7) < 0.5 { 1.0 } else { -1.0 };
        *slot = AgentMove {
            axis,
            low,
            high: low + 0.5,
            angle: dir * std::f64::consts::FRAC_PI_2,
        };
    }
    moves
}

#[inline]
fn orb_hash(a: f64, b: f64) -> f64 {
    let h = (a * 12.9898 + b * 78.233).sin() * 43_758.545_3;
    h - h.floor()
}

#[inline]
const fn mix_preset(small: f64, large: f64) -> f64 {
    small + (large - small) * PRESET_BLEND
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Explicitly clamped >= 0.0 before casting to usize"
)]
fn round_half_up(value: f64) -> usize {
    (value + 0.5).floor().max(0.0) as usize
}

struct Projection {
    sin_yaw: f64,
    cos_yaw: f64,
    sin_tilt: f64,
    cos_tilt: f64,
    center: f64,
    scale: f64,
}

impl Projection {
    #[inline]
    fn new(yaw: f64, center: f64, tilt: f64, scale: f64) -> Self {
        let (sin_yaw, cos_yaw) = yaw.sin_cos();
        let (sin_tilt, cos_tilt) = tilt.sin_cos();
        Self {
            sin_yaw,
            cos_yaw,
            sin_tilt,
            cos_tilt,
            center,
            scale,
        }
    }

    #[inline]
    fn project(&self, x: f64, y: f64, z: f64) -> (f64, f64, f64) {
        let x1 = x * self.cos_yaw + z * self.sin_yaw;
        let z1 = -x * self.sin_yaw + z * self.cos_yaw;
        let y1 = y * self.cos_tilt - z1 * self.sin_tilt;
        (
            self.center + x1 * self.scale,
            self.center - y1 * self.scale,
            y * self.sin_tilt + z1 * self.cos_tilt,
        )
    }
}

/// Writes one animation frame of orb dots into `out_dots`, sorted back-to-front by `z`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `size` or `seconds` is non-finite or `size <= 0.0`,
/// or `VnCoreError::BufferTooSmall` if `out_dots` cannot hold the generated dots.
pub fn orb_write_frame(
    kind: OrbFrameKind,
    size: f64,
    seconds: f64,
    out_dots: &mut [OrbDot],
) -> Result<usize, VnCoreError> {
    if !size.is_finite() || size <= 0.0 || !seconds.is_finite() {
        return Err(VnCoreError::InvalidArg(
            "orb size must be positive and parameters must be finite",
        ));
    }

    match kind {
        OrbFrameKind::Working => {
            let count = write_working(out_dots, size, seconds * 3.9)?;
            out_dots[..count].sort_by(|a, b| a.z.total_cmp(&b.z));
            Ok(count)
        }
        OrbFrameKind::Composing => {
            let count = write_composing(out_dots, size, seconds * 3.12)?;
            out_dots[..count].sort_by(|a, b| a.z.total_cmp(&b.z));
            Ok(count)
        }
        OrbFrameKind::ThinkingSolving => {
            let count = write_thinking_solving(out_dots, size, seconds * 7.28)?;
            out_dots[..count].sort_by(|a, b| a.z.total_cmp(&b.z));
            Ok(count)
        }
        OrbFrameKind::Searching
        | OrbFrameKind::Shaping
        | OrbFrameKind::Listening
        | OrbFrameKind::AgentSolving => write_agent_frame(out_dots, kind, size, seconds),
    }
}

fn ensure_dot_capacity(out_dots: &[OrbDot], needed: usize) -> Result<(), VnCoreError> {
    if out_dots.len() < needed {
        return Err(VnCoreError::BufferTooSmall {
            required: u32::try_from(needed).unwrap_or(u32::MAX),
        });
    }
    Ok(())
}

fn write_working(dots: &mut [OrbDot], size: f64, t: f64) -> Result<usize, VnCoreError> {
    ensure_dot_capacity(dots, 39)?;
    let radius = size * 0.41;
    let scale = (size / 300.0).powf(0.6) * 2.4;
    let projection = Projection::new(t * 0.12, size / 2.0, 0.3, 1.0);
    let mut count = 0usize;
    for orbit in 0..3usize {
        write_working_orbit(
            &projection,
            orbit,
            (radius, scale, t),
            &mut dots[count..count + 13],
        );
        count += 13;
    }
    Ok(count)
}

fn write_working_orbit(
    projection: &Projection,
    orbit: usize,
    params: (f64, f64, f64),
    dst: &mut [OrbDot],
) {
    let (radius, scale, t) = params;
    #[allow(clippy::cast_precision_loss, reason = "Orbit index 0..3 fits in f64")]
    let fo = orbit as f64;
    let (h1, h2, h3) = (orb_hash(fo, 1.7), orb_hash(fo, 5.2), orb_hash(fo, 8.9));
    let (r, theta, phi) = (
        radius * (0.45 + 0.52 * h1),
        h1 * std::f64::consts::TAU,
        (2.0 * h2 - 1.0).acos(),
    );
    let (nx, ny, nz) = (phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin());
    let len = ny.hypot(nx).max(1e-6);
    let (ux, uy) = (-ny / len, nx / len);
    let (vx, vy, vz) = (-nz * uy, nz * ux, nx * uy - ny * ux);
    let speed = (0.25 + 0.55 * h3) * if h3 > 0.5 { 1.0 } else { -1.0 };

    for (i, slot) in dst.iter_mut().enumerate() {
        let ghost = i < 10;
        #[allow(
            clippy::cast_precision_loss,
            reason = "Particle index 0..13 fits in f64"
        )]
        let fi = i as f64;
        let angle = if ghost {
            fi / 10.0 * std::f64::consts::TAU
        } else {
            t * speed + (fi - 10.0) / 3.0 * std::f64::consts::TAU + h2 * 6.0
        };
        let (sin_a, cos_a) = angle.sin_cos();
        let p = projection.project(
            (ux * cos_a + vx * sin_a) * r,
            (uy * cos_a + vy * sin_a) * r,
            vz * sin_a * r,
        );
        *slot = working_dot_from_projected(p, r, scale, ghost);
    }
}

#[inline]
fn working_dot_from_projected(p: (f64, f64, f64), r: f64, scale: f64, ghost: bool) -> OrbDot {
    let depth = f64::midpoint(p.2 / r, 1.0);
    OrbDot {
        x: p.0,
        y: p.1,
        z: p.2,
        radius: ((if ghost { 0.9 } else { 1.2 + 1.6 * depth }) * scale).max(0.3),
        ink: if ghost { 0.72 } else { 0.3 - 0.22 * depth },
        alpha: if ghost { 0.2 + 0.3 * depth } else { 1.0 },
    }
}

fn write_composing(dots: &mut [OrbDot], size: f64, t: f64) -> Result<usize, VnCoreError> {
    ensure_dot_capacity(dots, 208)?;
    let radius = size * 0.39;
    let scale = (size / 300.0).powf(0.6);
    let projection = Projection::new(0.0, size / 2.0, 0.3, 1.0);
    write_composing_core(&projection, radius, scale, &mut dots[..8]);
    let (tilt_sin, tilt_cos) = 0.55f64.sin_cos();
    let angle_sc = &*COMPOSING_ANGLE_SC;
    let lane_sc = &*COMPOSING_LANE_SC;
    let mut wave3_sc = [(0.0f64, 0.0f64); 20];
    let mut fifth_harm = [0.0f64; 20];
    for k in 0..20usize {
        #[allow(clippy::cast_precision_loss, reason = "Dot index 0..20 fits in f64")]
        let angle = (k as f64) / 20.0 * std::f64::consts::TAU;
        wave3_sc[k] = (angle * 3.0 - t * 1.7).sin_cos();
        fifth_harm[k] = 0.07 * (angle * 5.0 + t * 1.1).sin();
    }
    let waves = ComposingWaves {
        angle_sc,
        wave3_sc: &wave3_sc,
        fifth_harm: &fifth_harm,
    };
    let mut count = 8usize;
    for (lane, &lane_trig) in lane_sc.iter().enumerate() {
        let lane_cfg = ComposingLaneCfg {
            lane,
            radius,
            scale,
            tilt_cos,
            tilt_sin,
            lane_trig,
        };
        write_composing_lane(&projection, lane_cfg, waves, &mut dots[count..count + 20]);
        count += 20;
    }
    Ok(count)
}

#[derive(Clone, Copy)]
struct ComposingLaneCfg {
    lane: usize,
    radius: f64,
    scale: f64,
    tilt_cos: f64,
    tilt_sin: f64,
    lane_trig: (f64, f64),
}

#[derive(Clone, Copy)]
struct ComposingWaves<'a> {
    angle_sc: &'a [(f64, f64); 20],
    wave3_sc: &'a [(f64, f64); 20],
    fifth_harm: &'a [f64; 20],
}

fn write_composing_core(projection: &Projection, radius: f64, scale: f64, dst: &mut [OrbDot]) {
    let inv_radius = 1.0 / radius;
    let dot_r = (0.8 * scale).max(0.3);
    for (pt, slot) in COMPOSING_CORE_UNIT.iter().zip(dst.iter_mut()) {
        let (px, py, pz) = projection.project(pt.x * radius, pt.y * radius, pt.z * radius);
        let depth = f64::midpoint(pz * inv_radius, 1.0);
        *slot = OrbDot {
            x: px,
            y: py,
            z: pz,
            radius: dot_r,
            ink: 0.78,
            alpha: 0.1 + 0.22 * depth,
        };
    }
}

fn write_composing_lane(
    projection: &Projection,
    cfg: ComposingLaneCfg,
    waves: ComposingWaves<'_>,
    dst: &mut [OrbDot],
) {
    let (sin_lane, cos_lane) = cfg.lane_trig;
    #[allow(clippy::cast_precision_loss, reason = "Lane index 0..10 fits in f64")]
    let fl = cfg.lane as f64;
    let lane_offset = (fl - 4.5) * 0.075;
    let edge = (fl - 4.5).abs() / 4.5;
    let radius_mult = 1.073 * (1.0 - 0.25 * edge) * cfg.scale;
    let ink_base = 0.52 + 0.18 * edge;
    let inv_radius = 1.0 / cfg.radius;
    for (k, slot) in dst.iter_mut().enumerate() {
        let (sin_a, cos_a) = waves.angle_sc[k];
        let (sin_w3, cos_w3) = waves.wave3_sc[k];
        let wobble = 0.16 * (sin_w3 * cos_lane + cos_w3 * sin_lane) + waves.fifth_harm[k];
        let offset = lane_offset + wobble;
        let (x, y, z) = (
            cos_a,
            cfg.tilt_cos * sin_a - cfg.tilt_sin * offset,
            cfg.tilt_sin * sin_a + cfg.tilt_cos * offset,
        );
        let factor = cfg.radius / (x * x + y * y + z * z).sqrt();
        let (px, py, pz) = projection.project(x * factor, y * factor, z * factor);
        let depth = f64::midpoint(pz * inv_radius, 1.0);
        *slot = OrbDot {
            x: px,
            y: py,
            z: pz,
            radius: ((1.1 + 1.7 * depth) * radius_mult).max(0.3),
            ink: ink_base - 0.44 * depth,
            alpha: 0.4 + 0.6 * depth,
        };
    }
}

fn write_thinking_solving(dots: &mut [OrbDot], size: f64, t: f64) -> Result<usize, VnCoreError> {
    let points = &*SOLVE_POINTS;
    ensure_dot_capacity(dots, points.len())?;
    let (turn_duration, slot_duration) = (1.65, 2.2);
    let phase = t.rem_euclid(slot_duration);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Turn slot index modulo 6 is in 0..6"
    )]
    let turn = SOLVE_TURNS[((t / slot_duration).rem_euclid(6.0)) as usize % SOLVE_TURNS.len()];
    let progress = (phase / turn_duration).min(1.0);
    let eased = progress * progress * progress * (progress * (progress * 6.0 - 15.0) + 10.0);
    let (sin_a, cos_a) = (turn.direction * std::f64::consts::FRAC_PI_2 * eased).sin_cos();
    let projection = Projection::new(0.4 + t * 0.16, size / 2.0, 0.35, size * 0.41);
    let radius_scale = (size / 300.0).powf(0.6);
    for (dst, pt) in dots[..points.len()].iter_mut().zip(points.iter()) {
        *dst = project_solving_point(pt, turn, (sin_a, cos_a), (&projection, radius_scale));
    }
    Ok(points.len())
}

#[inline]
fn project_solving_point(
    pt: &Vec3,
    turn: SolveTurn,
    angle: (f64, f64),
    proj_scale: (&Projection, f64),
) -> OrbDot {
    let (mut x, mut y, mut z) = (pt.x, pt.y, pt.z);
    let (sin_a, cos_a) = angle;
    let coord = match turn.axis {
        0 => x,
        1 => y,
        _ => z,
    };
    if coord * turn.side > 0.3 {
        match turn.axis {
            0 => (y, z) = (y * cos_a - z * sin_a, y * sin_a + z * cos_a),
            1 => (x, z) = (x * cos_a + z * sin_a, -x * sin_a + z * cos_a),
            _ => (x, y) = (x * cos_a - y * sin_a, x * sin_a + y * cos_a),
        }
    }
    let (px, py, pz) = proj_scale.0.project(x, y, z);
    let depth = f64::midpoint(pz, 1.0);
    OrbDot {
        x: px,
        y: py,
        z: pz,
        radius: ((0.63 + 1.785 * depth) * proj_scale.1).max(0.3),
        ink: 0.62 - 0.54 * depth,
        alpha: 1.0,
    }
}

fn write_agent_frame(
    dots: &mut [OrbDot],
    kind: OrbFrameKind,
    size: f64,
    seconds: f64,
) -> Result<usize, VnCoreError> {
    let count = match kind {
        OrbFrameKind::Listening => write_agent_listening(dots, seconds * mix_preset(3.998, 4.388))?,
        OrbFrameKind::AgentSolving => write_agent_solving(dots, seconds * mix_preset(1.95, 1.82))?,
        OrbFrameKind::Shaping => write_agent_shaping(dots, seconds * mix_preset(2.08, 2.405))?,
        OrbFrameKind::Searching => write_agent_searching(dots, seconds * mix_preset(2.665, 2.015))?,
        _ => return Err(VnCoreError::InvalidArg("non-agent orb frame kind")),
    };

    for i in 1..count {
        let dot = dots[i];
        let mut j = i;
        while j > 0 && dots[j - 1].z > dot.z {
            dots[j] = dots[j - 1];
            j -= 1;
        }
        dots[j] = dot;
    }

    let scale = size / REFERENCE_SIZE;
    for dot in &mut dots[..count] {
        dot.x *= scale;
        dot.y *= scale;
        dot.radius *= scale;
    }
    Ok(count)
}

fn write_agent_searching(dots: &mut [OrbDot], t: f64) -> Result<usize, VnCoreError> {
    let dot_radius = mix_preset(1.75, 1.15);
    let (rings, longitudes) = lattice_counts(0.105, 0.42, 17.0, 44.0);
    let radius_scale = *REF_RADIUS_SCALE;
    let proj = Projection::new(
        t * 0.5,
        REFERENCE_SIZE / 2.0,
        0.4 + 0.06 * (t * 0.35).sin(),
        REFERENCE_SIZE * 0.41,
    );
    let scan = t * (0.5 + 1.2 * mix_preset(4.335, 4.08));
    let mut count = 0usize;
    #[allow(
        clippy::cast_precision_loss,
        reason = "Ring/long counts <= 32 fit in f64"
    )]
    let (rings_f, longs_f) = (rings as f64, longitudes as f64);

    for ring in 0..=rings {
        #[allow(clippy::cast_precision_loss, reason = "Ring index fits in f64")]
        let (sin_lat, cos_lat) = (-std::f64::consts::FRAC_PI_2
            + (ring as f64) / rings_f * std::f64::consts::PI)
            .sin_cos();
        let lon_count = round_half_up(cos_lat.abs() * longs_f).max(1);
        ensure_dot_capacity(dots, count + lon_count)?;
        count += fill_searching_ring(
            &mut dots[count..count + lon_count],
            (sin_lat, cos_lat),
            (&proj, dot_radius, radius_scale),
            (t, scan),
        );
    }
    Ok(count)
}

fn fill_searching_ring(
    dst: &mut [OrbDot],
    lat: (f64, f64),
    render: (&Projection, f64, f64),
    timing: (f64, f64),
) -> usize {
    #[allow(clippy::cast_precision_loss, reason = "Longitude count fits in f64")]
    let lon_count_f = dst.len() as f64;
    let phase_shift = timing.0 * 0.5 - timing.1;
    for (j, slot) in dst.iter_mut().enumerate() {
        #[allow(clippy::cast_precision_loss, reason = "j fits in f64")]
        let lon = (j as f64) / lon_count_f * std::f64::consts::TAU;
        let (sin_lon, cos_lon) = lon.sin_cos();
        let (px, py, pz) = render.0.project(lat.1 * cos_lon, lat.0, lat.1 * sin_lon);
        let depth = f64::midpoint(pz, 1.0);
        let (sin_d, cos_d) = (lon + phase_shift).sin_cos();
        let delta = sin_d.atan2(cos_d);
        let boost = (-delta * delta / 0.18).exp() * pz.max(0.0);
        *slot = OrbDot {
            x: px,
            y: py,
            z: pz,
            radius: (((0.6 + 1.7 * depth) * render.1 + boost) * render.2).max(0.3),
            ink: 0.62 - 0.54 * depth,
            alpha: 0.45 + 0.55 * boost.min(1.0),
        };
    }
    dst.len()
}

fn lattice_counts(lo: f64, hi: f64, base_rings: f64, base_lons: f64) -> (usize, usize) {
    let density = mix_preset(lo, hi).sqrt();
    (
        round_half_up(base_rings * density),
        round_half_up(base_lons * density),
    )
}

fn write_agent_listening(dots: &mut [OrbDot], t: f64) -> Result<usize, VnCoreError> {
    let dot_radius = mix_preset(1.6, 1.0);
    let (rings, longitudes) = lattice_counts(0.105, 0.341, 15.0, 40.0);
    let (radius, radius_scale) = (REFERENCE_SIZE * 0.437, *REF_RADIUS_SCALE);
    let proj = Projection::new(t * 0.18, REFERENCE_SIZE / 2.0, 0.38, 1.0);
    let mut count = 0usize;
    #[allow(
        clippy::cast_precision_loss,
        reason = "Ring/long counts <= 32 fit in f64"
    )]
    let (rings_f, longs_f) = (rings as f64, longitudes as f64);

    for ring in 0..=rings {
        #[allow(clippy::cast_precision_loss, reason = "Ring index fits in f64")]
        let fr = ring as f64;
        let (sin_lat, cos_lat) =
            (-std::f64::consts::FRAC_PI_2 + fr / rings_f * std::f64::consts::PI).sin_cos();
        let wave = 0.62 * (t * 2.1 - fr * 0.52).sin() + 0.38 * (t * 1.27 + fr * 0.83).sin();
        let (rr, crest) = (radius * (0.88 + 0.105 * wave), wave.max(0.0));
        let lon_count = round_half_up(cos_lat.abs() * longs_f).max(1);
        ensure_dot_capacity(dots, count + lon_count)?;
        count += fill_listening_ring(
            &mut dots[count..count + lon_count],
            (sin_lat, cos_lat, rr),
            (&proj, radius, dot_radius, radius_scale),
            crest,
        );
    }
    Ok(count)
}

fn fill_listening_ring(
    dst: &mut [OrbDot],
    geom: (f64, f64, f64),
    render: (&Projection, f64, f64, f64),
    crest: f64,
) -> usize {
    #[allow(clippy::cast_precision_loss, reason = "Longitude count fits in f64")]
    let lon_count_f = dst.len() as f64;
    let ring_r = geom.1 * geom.2;
    let ring_y = geom.0 * geom.2;
    let inv_radius = 1.0 / render.1;
    let radius_mult = render.2 * (1.0 + 0.4 * crest) * render.3;
    let ink_base = 0.66 - 0.1 * crest;
    for (j, slot) in dst.iter_mut().enumerate() {
        #[allow(clippy::cast_precision_loss, reason = "j fits in f64")]
        let lon = (j as f64) / lon_count_f * std::f64::consts::TAU;
        let (sin_lon, cos_lon) = lon.sin_cos();
        let (px, py, pz) = render.0.project(ring_r * cos_lon, ring_y, ring_r * sin_lon);
        let depth = f64::midpoint(pz * inv_radius, 1.0);
        *slot = OrbDot {
            x: px,
            y: py,
            z: pz,
            radius: ((0.6 + 1.7 * depth) * radius_mult).max(0.3),
            ink: ink_base - 0.56 * depth,
            alpha: 1.0,
        };
    }
    dst.len()
}

#[derive(Clone, Copy)]
struct PreparedAgentMove {
    axis: u8,
    is_active: bool,
    low: f64,
    high: f64,
    sin_a: f64,
    cos_a: f64,
}

fn prepare_agent_moves(t: f64) -> ([PreparedAgentMove; 14], usize) {
    let moves = &*AGENT_MOVES;
    let (amounts, active) = compute_agent_solve_amounts(moves.len(), t);
    let mut prepared = [PreparedAgentMove {
        axis: 0,
        is_active: false,
        low: 0.0,
        high: 0.0,
        sin_a: 0.0,
        cos_a: 1.0,
    }; 14];
    let mut prep_len = 0usize;
    for (i, mv) in moves.iter().enumerate() {
        if amounts[i] > 0.0 {
            let (sin_a, cos_a) = (mv.angle * amounts[i]).sin_cos();
            prepared[prep_len] = PreparedAgentMove {
                axis: mv.axis,
                is_active: active == Some(i),
                low: mv.low,
                high: mv.high,
                sin_a,
                cos_a,
            };
            prep_len += 1;
        }
    }
    (prepared, prep_len)
}

fn write_agent_solving(dots: &mut [OrbDot], t: f64) -> Result<usize, VnCoreError> {
    let (prepared, prep_len) = prepare_agent_moves(t);
    let active_moves = &prepared[..prep_len];

    let dot_radius = mix_preset(1.9, 1.05);
    let (rings, longitudes) = lattice_counts(0.088, 0.35, 15.0, 40.0);
    let radius_scale = *REF_RADIUS_SCALE;
    let proj = Projection::new(
        t * 0.55,
        REFERENCE_SIZE / 2.0,
        0.35 + 0.1 * (t * 0.9).sin(),
        REFERENCE_SIZE * 0.41,
    );
    let mut count = 0usize;
    #[allow(
        clippy::cast_precision_loss,
        reason = "Ring/long counts <= 32 fit in f64"
    )]
    let (rings_f, longs_f) = (rings as f64, longitudes as f64);

    for ring in 0..=rings {
        #[allow(clippy::cast_precision_loss, reason = "Ring index fits in f64")]
        let (sin_lat, cos_lat) = (-std::f64::consts::FRAC_PI_2
            + (ring as f64) / rings_f * std::f64::consts::PI)
            .sin_cos();
        let lon_count = round_half_up(cos_lat.abs() * longs_f).max(1);
        ensure_dot_capacity(dots, count + lon_count)?;
        count += fill_solving_ring(
            &mut dots[count..count + lon_count],
            (sin_lat, cos_lat),
            (&proj, dot_radius, radius_scale),
            active_moves,
        );
    }
    Ok(count)
}

fn fill_solving_ring(
    dst: &mut [OrbDot],
    lat: (f64, f64),
    render: (&Projection, f64, f64),
    prepared_moves: &[PreparedAgentMove],
) -> usize {
    #[allow(clippy::cast_precision_loss, reason = "Longitude count fits in f64")]
    let lon_count_f = dst.len() as f64;
    for (j, slot) in dst.iter_mut().enumerate() {
        #[allow(clippy::cast_precision_loss, reason = "j fits in f64")]
        let lon = (j as f64) / lon_count_f * std::f64::consts::TAU;
        let (sin_lon, cos_lon) = lon.sin_cos();
        let (sx, sy, sz, in_act) =
            apply_prepared_moves((lat.1 * cos_lon, lat.0, lat.1 * sin_lon), prepared_moves);
        let (px, py, pz) = render.0.project(sx, sy, sz);
        let depth = f64::midpoint(pz, 1.0);
        *slot = OrbDot {
            x: px,
            y: py,
            z: pz,
            radius: (((0.6 + 1.7 * depth + if in_act { 0.3 } else { 0.0 }) * render.1) * render.2)
                .max(0.3),
            ink: 0.62 - 0.54 * depth - if in_act { 0.14 } else { 0.0 },
            alpha: 1.0,
        };
    }
    dst.len()
}

fn compute_agent_solve_amounts(move_count: usize, t: f64) -> ([f64; 14], Option<usize>) {
    let (slot_duration, rest) = (0.42, 1.2);
    #[allow(clippy::cast_precision_loss, reason = "move_count == 14 fits in f64")]
    let moves_f = move_count as f64;
    let cycle = t.rem_euclid(2.0 * moves_f * slot_duration + rest);
    let mut amounts = [0.0f64; 14];
    let mut active = None;
    if cycle < 2.0 * moves_f * slot_duration {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "Slot index is bounded within [0, 28)"
        )]
        let slot = (cycle / slot_duration) as usize;
        #[allow(clippy::cast_precision_loss, reason = "Slot index < 28 fits in f64")]
        let progress = (cycle - (slot as f64) * slot_duration) / slot_duration;
        let eased = 1.0 - (1.0 - (progress / 0.7).min(1.0)).powi(3);
        let act = if slot < move_count {
            slot
        } else {
            2 * move_count - 1 - slot
        };
        amounts[..act].fill(1.0);
        amounts[act] = if slot < move_count {
            eased
        } else {
            1.0 - eased
        };
        active = Some(act);
    }
    (amounts, active)
}

#[inline]
fn apply_prepared_moves(
    pos: (f64, f64, f64),
    moves: &[PreparedAgentMove],
) -> (f64, f64, f64, bool) {
    let (mut x, mut y, mut z) = pos;
    let mut in_active = false;
    for mv in moves {
        let coord = match mv.axis {
            0 => x,
            1 => y,
            _ => z,
        };
        if coord < mv.low || coord >= mv.high {
            continue;
        }
        in_active |= mv.is_active;
        match mv.axis {
            0 => (y, z) = (y * mv.cos_a - z * mv.sin_a, y * mv.sin_a + z * mv.cos_a),
            1 => (x, z) = (x * mv.cos_a + z * mv.sin_a, -x * mv.sin_a + z * mv.cos_a),
            _ => (x, y) = (x * mv.cos_a - y * mv.sin_a, x * mv.sin_a + y * mv.cos_a),
        }
    }
    (x, y, z, in_active)
}

fn write_agent_shaping(dots: &mut [OrbDot], t: f64) -> Result<usize, VnCoreError> {
    const SAMPLES: usize = 160;
    let (hold, morph, spread) = (1.4, 0.9, 1.45);
    let segment = hold + morph;
    let cycle = t.rem_euclid(segment * 3.0);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Shape index modulo 3 is in 0..3"
    )]
    let shape = (cycle / segment) as usize % 3;
    #[allow(clippy::cast_precision_loss, reason = "Shape index 0..3 fits in f64")]
    let local = cycle - (shape as f64) * segment;
    let progress = if local > hold {
        (local - hold) / morph
    } else {
        0.0
    };
    let blend = progress * progress * (3.0 - 2.0 * progress);

    let (points, lengths, total) = build_shaping_ring::<SAMPLES>(shape, blend, spread);
    let count = round_half_up(34.0 * mix_preset(0.53, 0.54)).max(6);
    ensure_dot_capacity(dots, count)?;
    let pulse = 1.0 + 0.02 * (local * 3.1).sin();
    let radius = (0.021 * mix_preset(1.011, 0.395) * 1.35 * spread * REFERENCE_SIZE).max(0.35);
    resample_shaping_dots(&points, &lengths, (total, count, pulse, radius), dots);
    Ok(count)
}

fn build_shaping_ring<const SAMPLES: usize>(
    shape: usize,
    blend: f64,
    spread: f64,
) -> ([(f64, f64); SAMPLES], [f64; SAMPLES], f64) {
    let mut points = [(0.0f64, 0.0f64); SAMPLES];
    let mut lengths = [0.0f64; SAMPLES];
    #[allow(clippy::cast_precision_loss, reason = "SAMPLES=160 fits in f64")]
    let samples_f = SAMPLES as f64;
    for (i, pt) in points.iter_mut().enumerate() {
        #[allow(clippy::cast_precision_loss, reason = "i < 160 fits in f64")]
        let frac = (i as f64) / samples_f;
        let (a, b) = (shape_point(shape, frac), shape_point((shape + 1) % 3, frac));
        *pt = (
            (a.0 + (b.0 - a.0) * blend) * spread,
            (a.1 + (b.1 - a.1) * blend) * spread,
        );
    }
    let mut total = 0.0;
    for i in 0..SAMPLES {
        let (a, b) = (points[i], points[(i + 1) % SAMPLES]);
        lengths[i] = (b.0 - a.0).hypot(b.1 - a.1);
        total += lengths[i];
    }
    (points, lengths, total)
}

fn resample_shaping_dots<const SAMPLES: usize>(
    points: &[(f64, f64); SAMPLES],
    lengths: &[f64; SAMPLES],
    params: (f64, usize, f64, f64),
    dots: &mut [OrbDot],
) {
    let (total, count, pulse, radius) = params;
    let (mut index, mut accumulated) = (0usize, 0.0);
    #[allow(clippy::cast_precision_loss, reason = "Dot count ~18 fits in f64")]
    let count_f = count as f64;
    for (i, dst) in dots[..count].iter_mut().enumerate() {
        #[allow(clippy::cast_precision_loss, reason = "Dot index fits in f64")]
        let target = (i as f64) / count_f * total;
        while index < SAMPLES - 1 && accumulated + lengths[index] < target {
            accumulated += lengths[index];
            index += 1;
        }
        let (a, b) = (points[index], points[(index + 1) % SAMPLES]);
        let f = if lengths[index] > 0.0 {
            ((target - accumulated) / lengths[index]).min(1.0)
        } else {
            0.0
        };
        *dst = OrbDot {
            x: REFERENCE_SIZE / 2.0 + (a.0 + (b.0 - a.0) * f) * pulse * REFERENCE_SIZE,
            y: REFERENCE_SIZE / 2.0 + (a.1 + (b.1 - a.1) * f) * pulse * REFERENCE_SIZE,
            z: 0.0,
            radius,
            ink: 0.1,
            alpha: 1.0,
        };
    }
}

fn shape_point(shape: usize, fraction: f64) -> (f64, f64) {
    if shape == 0 {
        let angle = -std::f64::consts::FRAC_PI_2 + fraction * std::f64::consts::TAU;
        return (angle.cos() * 0.24, angle.sin() * 0.24);
    }
    let vertices: &[(f64, f64)] = if shape == 1 {
        &TRIANGLE_VERTS
    } else {
        &SQUARE_VERTS
    };
    let mut lengths = [0.0f64; 5];
    let mut total = 0.0;
    for i in 0..vertices.len() {
        let (a, b) = (vertices[i], vertices[(i + 1) % vertices.len()]);
        lengths[i] = (b.0 - a.0).hypot(b.1 - a.1);
        total += lengths[i];
    }
    let mut target = fraction * total;
    let mut index = 0usize;
    while index < vertices.len() - 1 && target > lengths[index] {
        target -= lengths[index];
        index += 1;
    }
    let (from, to) = (vertices[index], vertices[(index + 1) % vertices.len()]);
    let f = if lengths[index] > 0.0 {
        (target / lengths[index]).min(1.0)
    } else {
        0.0
    };
    (from.0 + (to.0 - from.0) * f, from.1 + (to.1 - from.1) * f)
}

/// Evaluates `cubic-bezier(0.16, 1.0, 0.3, 1.0)` via 16-iteration bisection for Agent transitions.
#[must_use]
pub fn orb_agent_transition_ease(progress: f64) -> f64 {
    let mut low = 0.0;
    let mut high = 1.0;
    for _ in 0..16 {
        let t = f64::midpoint(low, high);
        let inv = 1.0 - t;
        let x = 3.0 * inv * inv * t * 0.16 + 3.0 * inv * t * t * 0.3 + t * t * t;
        if x < progress {
            low = t;
        } else {
            high = t;
        }
    }
    1.0 - (1.0 - f64::midpoint(low, high)).powi(3)
}

/// Exact .NET `Net5CompatSeedImpl` Knuth subtractive PRNG for deterministic `Random(seed)` parity.
#[derive(Debug, Clone)]
struct DotNetRandom {
    seed_array: [i32; 56],
    inext: usize,
    inextp: usize,
}

impl DotNetRandom {
    const MBIG: i32 = i32::MAX;
    const MSEED: i32 = 161_803_398;

    fn from_seed(seed: i32) -> Self {
        let mut seed_array = [0i32; 56];
        let subtraction = if seed == i32::MIN {
            i32::MAX
        } else {
            seed.abs()
        };
        let mut mj = Self::MSEED.wrapping_sub(subtraction);
        seed_array[55] = mj;
        let (mut mk, mut ii) = (1i32, 0usize);
        for _ in 1..55 {
            ii = (ii + 21) % 55;
            seed_array[ii] = mk;
            mk = mj.wrapping_sub(mk);
            if mk < 0 {
                mk = mk.wrapping_add(Self::MBIG);
            }
            mj = seed_array[ii];
        }
        Self::warm_up(&mut seed_array);
        Self {
            seed_array,
            inext: 0,
            inextp: 21,
        }
    }

    fn warm_up(seed_array: &mut [i32; 56]) {
        for _ in 1..5 {
            for i in 1..56 {
                let n = (i + 30) % 55;
                seed_array[i] = seed_array[i].wrapping_sub(seed_array[1 + n]);
                if seed_array[i] == Self::MBIG {
                    seed_array[i] -= 1;
                }
                if seed_array[i] < 0 {
                    seed_array[i] = seed_array[i].wrapping_add(Self::MBIG);
                }
            }
        }
    }

    fn internal_sample(&mut self) -> i32 {
        let mut loc_inext = self.inext + 1;
        let mut loc_inextp = self.inextp + 1;
        if loc_inext >= 56 {
            loc_inext = 1;
        }
        if loc_inextp >= 56 {
            loc_inextp = 1;
        }
        let mut ret = self.seed_array[loc_inext].wrapping_sub(self.seed_array[loc_inextp]);
        if ret == Self::MBIG {
            ret -= 1;
        }
        if ret < 0 {
            ret = ret.wrapping_add(Self::MBIG);
        }
        self.seed_array[loc_inext] = ret;
        self.inext = loc_inext;
        self.inextp = loc_inextp;
        ret
    }

    fn next_range(&mut self, min_val: usize, max_val: usize) -> usize {
        let range = max_val - min_val;
        let sample = f64::from(self.internal_sample()) * (1.0 / f64::from(Self::MBIG));
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss,
            reason = "Sample is in [0.0, 1.0) and range is <= 4"
        )]
        let offset = (sample * (range as f64)) as usize;
        min_val + offset.min(range - 1)
    }

    fn shuffle<T>(&mut self, values: &mut [T]) {
        for i in 0..values.len().saturating_sub(1) {
            let j = self.next_range(i, values.len());
            if j != i {
                values.swap(i, j);
            }
        }
    }
}

/// Shuffled-bag sequence avoiding back-to-back repeats across cycles.
#[derive(Debug, Clone)]
pub struct OrbSequence {
    bag: [AgentOrbState; 4],
    index: usize,
    last: Option<AgentOrbState>,
    rng: DotNetRandom,
}

impl OrbSequence {
    /// Creates a deterministic sequence matching .NET `new AgentOrbSequence(new Random(seed))`.
    #[must_use]
    pub fn with_dotnet_seed(seed: i32) -> Self {
        Self {
            bag: [
                AgentOrbState::Searching,
                AgentOrbState::Shaping,
                AgentOrbState::Listening,
                AgentOrbState::Solving,
            ],
            index: 4,
            last: None,
            rng: DotNetRandom::from_seed(seed),
        }
    }

    /// Draws the next [`AgentOrbState`] from the shuffled bag, guaranteeing no consecutive repeats.
    pub fn next_state(&mut self) -> AgentOrbState {
        if self.index == self.bag.len() {
            self.rng.shuffle(&mut self.bag);
            if Some(self.bag[0]) == self.last {
                let other = self.rng.next_range(1, self.bag.len());
                self.bag.swap(0, other);
            }
            self.index = 0;
        }
        let state = self.bag[self.index];
        self.index += 1;
        self.last = Some(state);
        state
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn orb_frames_produce_sorted_finite_dots() {
        let mut dots = [OrbDot::default(); ORB_DOT_CAPACITY];
        let cases = [
            (OrbFrameKind::Working, 20.0, 0.153_846_153_846_153_85, 39),
            (OrbFrameKind::Composing, 20.0, 0.192_307_692_307_692_32, 208),
            (OrbFrameKind::ThinkingSolving, 34.0, 0.25, 152),
            (OrbFrameKind::Searching, 40.0, 0.37, 112),
            (OrbFrameKind::Shaping, 40.0, 0.37, 18),
            (OrbFrameKind::Listening, 40.0, 0.37, 82),
            (OrbFrameKind::AgentSolving, 40.0, 0.37, 156),
        ];
        for (kind, size, sec, expected_min) in cases {
            let count = orb_write_frame(kind, size, sec, &mut dots).unwrap();
            if kind == OrbFrameKind::AgentSolving {
                assert!(count > 0 && count <= 160);
            } else {
                assert_eq!(count, expected_min);
            }
            for i in 0..count {
                assert!(dots[i].x.is_finite() && dots[i].y.is_finite() && dots[i].z.is_finite());
                assert!(dots[i].radius >= 0.3);
                if i > 0 {
                    assert!(dots[i].z >= dots[i - 1].z);
                }
            }
        }
    }

    #[test]
    fn orb_sequence_seed_420_matches_dotnet_golden_12() {
        let mut seq = OrbSequence::with_dotnet_seed(420);
        let actual: Vec<AgentOrbState> = (0..12).map(|_| seq.next_state()).collect();
        let expected = [
            AgentOrbState::Searching,
            AgentOrbState::Shaping,
            AgentOrbState::Listening,
            AgentOrbState::Solving,
            AgentOrbState::Searching,
            AgentOrbState::Solving,
            AgentOrbState::Shaping,
            AgentOrbState::Listening,
            AgentOrbState::Searching,
            AgentOrbState::Solving,
            AgentOrbState::Listening,
            AgentOrbState::Shaping,
        ];
        assert_eq!(actual, expected);
    }

    #[test]
    fn agent_transition_ease_is_monotonic_and_bounded() {
        assert!((orb_agent_transition_ease(0.0) - 0.0).abs() < 1e-4);
        assert!((orb_agent_transition_ease(1.0) - 1.0).abs() < 1e-4);
        let mid = orb_agent_transition_ease(0.5);
        assert!(mid > 0.5 && mid < 1.0);
    }

    #[test]
    fn orb_working_matches_upstream_golden_vectors() {
        let mut dots = [OrbDot::default(); ORB_DOT_CAPACITY];
        let c1 = orb_write_frame(OrbFrameKind::Working, 20.0, 0.6 / 3.9, &mut dots).unwrap();
        assert_eq!(c1, 39);
        let first_a = [
            dots[0].x,
            dots[0].y,
            dots[0].z,
            dots[0].radius,
            dots[0].ink,
            dots[0].alpha,
        ];
        let exp_a = [
            11.235_898, 9.940_794, -7.451_958, 0.425_401, 0.72, 0.202_026,
        ];
        for (a, e) in first_a.iter().zip(exp_a) {
            assert!((a - e).abs() < 1e-5, "got {first_a:?}, expected {exp_a:?}");
        }

        let c2 = orb_write_frame(OrbFrameKind::Working, 20.0, 3.3 / 3.9, &mut dots).unwrap();
        assert_eq!(c2, 39);
        let first_b = [
            dots[0].x,
            dots[0].y,
            dots[0].z,
            dots[0].radius,
            dots[0].ink,
            dots[0].alpha,
        ];
        let exp_b = [9.799_297, 10.124_795, -7.550_283, 0.567_387, 0.299_946, 1.0];
        for (a, e) in first_b.iter().zip(exp_b) {
            assert!((a - e).abs() < 1e-5, "got {first_b:?}, expected {exp_b:?}");
        }
    }

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]

        #[test]
        fn orb_sequence_never_repeats_consecutive_states(seed in any::<i32>()) {
            let mut seq = OrbSequence::with_dotnet_seed(seed);
            let mut prev = seq.next_state();
            for _ in 0..32 {
                let next = seq.next_state();
                prop_assert_ne!(next, prev);
                prev = next;
            }
        }
    }
}
