//! Squircle LUT, refraction LUT, per-pixel refraction map builder, and gather kernels.

#[cfg_attr(
    miri,
    allow(
        unused_imports,
        reason = "rayon parallel gather falls back to sequential under Miri"
    )
)]
use rayon::prelude::*;

use crate::error::VnCoreError;

/// Sentinel in `cell[4]` marking a two-tap filtered footprint cell.
pub const FILTERED_FOOTPRINT: i32 = -1;
const GATHER_PAR_THRESHOLD_PIXELS: usize = 40_000;
const GATHER_PAR_CHUNK_PIXELS: usize = 4_096;
const MAP_PAR_THRESHOLD_ROWS: i32 = 64;
const MAP_PAR_STRIPE_ROWS: usize = 16;

/// Signed distance and inward unit normal from a rounded rectangle boundary.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassEdge {
    /// Positive inside the rounded rectangle, negative outside.
    pub inside: f64,
    /// Inward X normal component.
    pub inward_x: f64,
    /// Inward Y normal component.
    pub inward_y: f64,
}

/// Parameters for [`rounded_rect_edge`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoundedRectQuery {
    /// Local X coordinate relative to center.
    pub px: f64,
    /// Local Y coordinate relative to center.
    pub py: f64,
    /// Half-width of rectangle.
    pub bx: f64,
    /// Half-height of rectangle.
    pub by: f64,
    /// Top corner radius.
    pub top_radius: f64,
    /// Bottom corner radius.
    pub bottom_radius: f64,
}

/// Parameters for [`pack_sample_coord`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SampleCoordInput {
    /// Sample X coordinate in source pixels.
    pub sx: f64,
    /// Sample Y coordinate in source pixels.
    pub sy: f64,
    /// Source width in pixels.
    pub src_w: i32,
    /// Maximum valid source X (`src_w - 1`).
    pub max_x: i32,
    /// Maximum valid source Y (`src_h - 1`).
    pub max_y: i32,
}

/// Parameters for [`build_refraction_lut`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RefractionLutParams {
    /// Exponent applied to clamped transmittance curve.
    pub f_power: f64,
    /// Exponential offset parameter `a`.
    pub refraction_a: f64,
    /// Exponential amplitude parameter `b`.
    pub refraction_b: f64,
    /// Base multiplier parameter `c`.
    pub refraction_c: f64,
    /// Decay rate parameter `d`.
    pub refraction_d: f64,
}

/// Parameters for [`build_refraction_rows`] matching `VnGlassMapParams`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassMapParams {
    /// Output width in pixels.
    pub out_w: i32,
    /// Output height in pixels.
    pub out_h: i32,
    /// Source width in pixels.
    pub src_w: i32,
    /// Source height in pixels.
    pub src_h: i32,
    /// Sampling margin around output rectangle in pixels.
    pub margin: i32,
    /// Notch width in pixels.
    pub notch_w: i32,
    /// Notch height in pixels.
    pub notch_h: i32,
    /// Notch X offset inside output image.
    pub notch_off_x: i32,
    /// Notch Y offset inside output image.
    pub notch_off_y: i32,
    /// Subpixel/integer capture shift X.
    pub capture_shift_x: i32,
    /// Subpixel/integer capture shift Y.
    pub capture_shift_y: i32,
    /// Output DPI scale factor.
    pub out_scale: f64,
    /// Top corner radius in DIPs.
    pub top_corner_radius: f64,
    /// Bottom corner radius in DIPs.
    pub bottom_corner_radius: f64,
    /// Edge bend gain factor.
    pub edge_bend: f64,
    /// Chromatic aberration strength.
    pub chromatic_aberration: f64,
    /// Fluid noise distortion strength.
    pub distortion: f64,
    /// Refraction power factor.
    pub f_power: f64,
    /// Refraction curve parameter `a`.
    pub refraction_a: f64,
    /// Refraction curve parameter `b`.
    pub refraction_b: f64,
    /// Refraction curve parameter `c`.
    pub refraction_c: f64,
    /// Refraction curve parameter `d`.
    pub refraction_d: f64,
    /// Overall refraction strength.
    pub refraction: f64,
    /// Normalized rim thickness.
    pub z_radius: f64,
    /// Bevel mode (`>= 1` enables bevel shelf).
    pub bevel_mode: i32,
}

/// Parameters for [`refract_gather`] and [`refract_gather_parallel`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RefractGatherConfig {
    /// Source row stride in bytes (`> 0`).
    pub src_stride: i32,
    /// Inclusive start pixel index (`>= 0`).
    pub start_pixel: i32,
    /// Exclusive end pixel index (`>= start_pixel`).
    pub end_pixel: i32,
    /// Non-zero applies saturation + brightness adjustment.
    pub adjust_color: bool,
    /// Saturation multiplier (non-finite treated as `1.0`).
    pub sat_factor: f32,
    /// Brightness additive offset (non-finite treated as `0.0`).
    pub bright_add: f32,
}

/// Quintic smootherstep clamped to `[0.0, 1.0]`.
#[must_use]
pub fn smoother01(x: f64) -> f64 {
    let t = x.clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Extended optical options for [`build_refraction_rows_with_ext`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassMapOpticsExt {
    /// Superellipse corner exponent (`2.0` = circular, `3.0` = squircle).
    pub power_factor: f64,
    /// Anchor distortion noise vertically to the top edge so resize does not swim ripples.
    pub anchor_top_center_distortion: bool,
}

impl Default for GlassMapOpticsExt {
    fn default() -> Self {
        Self {
            power_factor: 2.0,
            anchor_top_center_distortion: false,
        }
    }
}

/// Evaluates signed distance and inward normal to a rounded rectangle centered at `(0, 0)`.
#[must_use]
pub fn rounded_rect_edge(q: RoundedRectQuery) -> GlassEdge {
    rounded_rect_edge_superellipse(q, 2.0)
}

#[inline]
fn normalize_power_factor(power_factor: f64) -> f64 {
    if power_factor.is_finite() && power_factor > 0.1 {
        power_factor
    } else {
        2.0
    }
}

#[inline]
fn superellipse_corner_edge(
    r: f64,
    (qx, qy): (f64, f64),
    (nx, ny): (f64, f64),
    power_factor: f64,
) -> GlassEdge {
    let n = normalize_power_factor(power_factor);
    if (n - 2.0).abs() < 0.01 {
        let length = (qx * qx + qy * qy).sqrt().max(1e-12);
        return GlassEdge {
            inside: r - length,
            inward_x: nx * qx / length,
            inward_y: ny * qy / length,
        };
    }
    let (len_n, dx, dy) = if (n - 3.0).abs() < 0.01 {
        let len3 = (qx * qx * qx + qy * qy * qy).max(1e-4).cbrt();
        (len3, qx * qx, qy * qy)
    } else {
        let (clamped_x, clamped_y) = (qx.max(1e-4), qy.max(1e-4));
        let len_p = (clamped_x.powf(n) + clamped_y.powf(n)).powf(1.0 / n);
        (len_p, clamped_x.powf(n - 1.0), clamped_y.powf(n - 1.0))
    };
    let d_len = (dx * dx + dy * dy).sqrt().max(1e-9);
    GlassEdge {
        inside: r - len_n,
        inward_x: nx * dx / d_len,
        inward_y: ny * dy / d_len,
    }
}

/// Evaluates signed distance (without unit normals) to a superellipse rounded rectangle centered at `(0, 0)`.
#[must_use]
pub fn rounded_rect_inside_superellipse(q: RoundedRectQuery, power_factor: f64) -> f64 {
    let r = if q.py < 0.0 {
        q.top_radius
    } else {
        q.bottom_radius
    };
    let qx = q.px.abs() - (q.bx - r);
    let qy = (if q.py < 0.0 { -q.py } else { q.py }) - (q.by - r);
    if qx > 0.0 && qy > 0.0 {
        CornerShape::from_power_factor(power_factor).corner_inside(r, qx, qy)
    } else if qx > qy {
        r - qx
    } else {
        r - qy
    }
}

/// Evaluates signed distance and inward normal to a superellipse rounded rectangle centered at `(0, 0)`.
#[must_use]
pub fn rounded_rect_edge_superellipse(q: RoundedRectQuery, power_factor: f64) -> GlassEdge {
    let r = if q.py < 0.0 {
        q.top_radius
    } else {
        q.bottom_radius
    };
    let qx = q.px.abs() - (q.bx - r);
    let qy = (if q.py < 0.0 { -q.py } else { q.py }) - (q.by - r);
    let nx = if q.px < 0.0 { 1.0 } else { -1.0 };
    let ny = if q.py < 0.0 { 1.0 } else { -1.0 };
    if qx > 0.0 && qy > 0.0 {
        superellipse_corner_edge(r, (qx, qy), (nx, ny), power_factor)
    } else if qx > qy {
        GlassEdge {
            inside: r - qx,
            inward_x: nx,
            inward_y: 0.0,
        }
    } else {
        GlassEdge {
            inside: r - qy,
            inward_x: 0.0,
            inward_y: ny,
        }
    }
}

#[inline]
fn glass_hash_premul(ix: i32, iy_mul: i32) -> f64 {
    let raw = ix.wrapping_mul(374_761_393).wrapping_add(iy_mul);
    let mut h = raw.cast_unsigned();
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    f64::from((h ^ (h >> 16)) & 0x00FF_FFFF) * (1.0 / 16_777_216.0)
}

#[inline]
fn glass_hash(ix: i32, iy: i32) -> f64 {
    glass_hash_premul(ix, iy.wrapping_mul(668_265_263))
}

/// Row-hoisted, cell-cached 2D value noise evaluator bit-exact with [`value_noise`].
struct RowNoiseSampler {
    valid_y: bool,
    fy: f64,
    iy_mul: i32,
    iy1_mul: i32,
    cached_ix: i32,
    h00: f64,
    h10: f64,
    h01: f64,
    h11: f64,
    dh0: f64,
    dh1: f64,
}

impl RowNoiseSampler {
    #[inline]
    fn new(py: f64) -> Self {
        let (valid_y, fy, iy_mul, next_iy_mul) = if py.is_finite() {
            let cy = py.clamp(-1e8, 1e8);
            let iy = floor_i32(cy);
            (
                true,
                smoother01(cy - f64::from(iy)),
                iy.wrapping_mul(668_265_263),
                iy.wrapping_add(1).wrapping_mul(668_265_263),
            )
        } else {
            (false, 0.0, 0, 0)
        };
        Self {
            valid_y,
            fy,
            iy_mul,
            iy1_mul: next_iy_mul,
            cached_ix: i32::MIN,
            h00: 0.0,
            h10: 0.0,
            h01: 0.0,
            h11: 0.0,
            dh0: 0.0,
            dh1: 0.0,
        }
    }

    #[inline]
    fn sample_clamped(&mut self, cx: f64) -> f64 {
        let ix = floor_i32(cx);
        if ix != self.cached_ix {
            if self.cached_ix != i32::MIN && ix == self.cached_ix.wrapping_add(1) {
                self.h00 = self.h10;
                self.h01 = self.h11;
                self.h10 = glass_hash_premul(ix + 1, self.iy_mul);
                self.h11 = glass_hash_premul(ix + 1, self.iy1_mul);
            } else {
                self.h00 = glass_hash_premul(ix, self.iy_mul);
                self.h10 = glass_hash_premul(ix + 1, self.iy_mul);
                self.h01 = glass_hash_premul(ix, self.iy1_mul);
                self.h11 = glass_hash_premul(ix + 1, self.iy1_mul);
            }
            self.dh0 = self.h10 - self.h00;
            self.dh1 = self.h11 - self.h01;
            self.cached_ix = ix;
        }
        let fx = smoother01(cx - f64::from(ix));
        let top = self.h00 + self.dh0 * fx;
        let bottom = self.h01 + self.dh1 * fx;
        top + (bottom - top) * self.fy
    }

    #[inline]
    fn sample_fast(&mut self, px: f64, bounded: bool) -> f64 {
        if bounded {
            return self.sample_clamped(px);
        }
        if !self.valid_y || !px.is_finite() {
            return 0.5;
        }
        self.sample_clamped(px.clamp(-1e8, 1e8))
    }
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "caller clamps v within [-1e8, 1e8] before calling floor_i32"
)]
fn floor_i32(v: f64) -> i32 {
    let t = v as i32;
    if f64::from(t) > v { t - 1 } else { t }
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "caller checks 0.0 <= v <= 256.0 before calling round_ties_even_nonneg"
)]
fn round_ties_even_nonneg(v: f64) -> i32 {
    let t = v as i32;
    let frac = v - f64::from(t);
    if frac > 0.5 || (frac.to_bits() == 0.5_f64.to_bits() && (t & 1) != 0) {
        t + 1
    } else {
        t
    }
}

/// Deterministic 2D value noise in `[0.0, 1.0]` used by refraction distortion.
#[must_use]
pub fn value_noise(px: f64, py: f64) -> f64 {
    if !px.is_finite() || !py.is_finite() {
        return 0.5;
    }
    let cx = px.clamp(-1e8, 1e8);
    let cy = py.clamp(-1e8, 1e8);
    let ix = floor_i32(cx);
    let iy = floor_i32(cy);
    let fx = smoother01(cx - f64::from(ix));
    let fy = smoother01(cy - f64::from(iy));
    let h00 = glass_hash(ix, iy);
    let h10 = glass_hash(ix + 1, iy);
    let h01 = glass_hash(ix, iy + 1);
    let h11 = glass_hash(ix + 1, iy + 1);
    let top = h00 + (h10 - h00) * fx;
    let bottom = h01 + (h11 - h01) * fx;
    top + (bottom - top) * fy
}

#[inline]
fn lerp_f64(a: f64, b: f64, t: f64) -> f64 {
    if (a <= 0.0 && b >= 0.0) || (a >= 0.0 && b <= 0.0) {
        t * b + (1.0 - t) * a
    } else if (t - 1.0).abs() == 0.0 {
        b
    } else {
        a + t * (b - a)
    }
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "fast-path checks 0.0 <= coord < max_f before truncating to i32"
)]
fn quantize_axis_f64(coord: f64, max_bound: i32, max_f: f64) -> (i32, i32) {
    if coord >= 0.0 && coord < max_f {
        let idx = coord as i32;
        let frac = coord - f64::from(idx);
        return (idx, round_ties_even_nonneg(frac * 256.0));
    }
    if !coord.is_finite() || coord < 0.0 {
        return (0, 0);
    }
    if max_bound > 0 {
        (max_bound - 1, 256)
    } else {
        (0, 0)
    }
}

#[inline]
fn quantize_axis_coord(coord: f64, max_bound: i32) -> (i32, i32) {
    quantize_axis_f64(coord, max_bound, f64::from(max_bound))
}

/// Packs a floating-point source sample coordinate into `(byte_idx, packed_weights)`.
#[must_use]
pub fn pack_sample_coord(input: SampleCoordInput) -> (i32, i32) {
    let (ix, wx) = quantize_axis_coord(input.sx, input.max_x);
    let (iy, wy) = quantize_axis_coord(input.sy, input.max_y);
    let flags = i32::from(input.max_x > 0) | (i32::from(input.max_y > 0) << 1);
    let out_idx = (iy * input.src_w + ix) << 2;
    let out_aux = flags | (wx << 2) | (wy << 12);
    (out_idx, out_aux)
}

/// Bilinearly interpolates a single BGRA channel from packed coordinate `(idx, aux)`.
/// Out-of-bounds offsets saturate to `0` so callers cannot trigger a slice panic.
#[must_use]
pub fn bilerp_channel(src: &[u8], idx_aux: (usize, i32), stride: usize, chan: usize) -> i32 {
    let (idx, aux) = idx_aux;
    let step_x = if (aux & 1) != 0 { 4 } else { 0 };
    let step_y = if (aux & 2) != 0 { stride } else { 0 };
    let wx = (aux >> 2) & 0x1FF;
    let wy = (aux >> 12) & 0x1FF;

    let Some(bas) = idx.checked_add(chan) else {
        return 0;
    };
    let read = |off: Option<usize>| i32::from(off.and_then(|o| src.get(o).copied()).unwrap_or(0));
    let p00 = read(Some(bas));
    let p10 = read(bas.checked_add(step_x));
    let p01 = read(bas.checked_add(step_y));
    let p11 = read(bas.checked_add(step_x).and_then(|o| o.checked_add(step_y)));

    let top = (p00 << 8) + (p10 - p00) * wx;
    let bot = (p01 << 8) + (p11 - p01) * wx;
    ((top << 8) + (bot - top) * wy) >> 16
}

#[inline]
fn bilerp_channel_checked(
    src: &[u8],
    idx_aux: (usize, i32),
    stride: usize,
    chan: usize,
) -> Result<i32, VnCoreError> {
    let (idx, aux) = idx_aux;
    let step_x = if (aux & 1) != 0 { 4 } else { 0 };
    let step_y = if (aux & 2) != 0 { stride } else { 0 };
    let bas = idx.checked_add(chan).ok_or(VnCoreError::InvalidArg(
        "refract source index out of bounds",
    ))?;
    let off10 = bas.checked_add(step_x).ok_or(VnCoreError::InvalidArg(
        "refract source index out of bounds",
    ))?;
    let off01 = bas.checked_add(step_y).ok_or(VnCoreError::InvalidArg(
        "refract source index out of bounds",
    ))?;
    let max_off = off10
        .checked_add(step_y)
        .filter(|&off| off < src.len())
        .ok_or(VnCoreError::InvalidArg(
            "refract source index out of bounds",
        ))?;
    let win = &src[..=max_off];
    let p00 = i32::from(win[bas]);
    let p10 = i32::from(win[off10]);
    let p01 = i32::from(win[off01]);
    let p11 = i32::from(win[max_off]);
    let wx = (aux >> 2) & 0x1FF;
    let wy = (aux >> 12) & 0x1FF;
    let top = (p00 << 8) + (p10 - p00) * wx;
    let bot = (p01 << 8) + (p11 - p01) * wx;
    Ok(((top << 8) + (bot - top) * wy) >> 16)
}

#[inline]
fn apply_f_pow(v: f64, f_pow: f64) -> f64 {
    if (f_pow - 1.0).abs() == 0.0 {
        v
    } else if (f_pow - 2.0).abs() == 0.0 {
        v * v
    } else if (f_pow - 3.0).abs() == 0.0 {
        v * v * v
    } else if (f_pow - 4.0).abs() == 0.0 {
        let v2 = v * v;
        v2 * v2
    } else if (f_pow - 0.5).abs() == 0.0 {
        v.sqrt()
    } else if (f_pow - 1.5).abs() == 0.0 {
        v * v.sqrt()
    } else {
        v.powf(f_pow)
    }
}

/// Builds the 1D optical refraction curve LUT (`out_lut.len() >= 2`).
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `out_lut.len() < 2` or any parameter is non-finite.
pub fn build_refraction_lut(
    params: RefractionLutParams,
    out_lut: &mut [f64],
) -> Result<(), VnCoreError> {
    if out_lut.len() <= 1
        || !params.f_power.is_finite()
        || !params.refraction_a.is_finite()
        || !params.refraction_b.is_finite()
        || !params.refraction_c.is_finite()
        || !params.refraction_d.is_finite()
    {
        return Err(VnCoreError::InvalidArg("invalid refraction LUT parameters"));
    }

    let f_pow = params.f_power.max(0.1);
    #[allow(
        clippy::cast_precision_loss,
        reason = "LUT length is bounded by caller allocation and fits in f64 mantissa"
    )]
    let inv_lut_max = 1.0 / ((out_lut.len() - 1) as f64);
    let base_val = (params.refraction_c * std::f64::consts::E).max(0.0001);
    let ln_base = base_val.ln();

    for (i, slot) in out_lut.iter_mut().enumerate() {
        #[allow(clippy::cast_precision_loss, reason = "index fits in f64 mantissa")]
        let dist_norm = (i as f64) * inv_lut_max;
        let exponent =
            (-params.refraction_d * dist_norm - params.refraction_a).clamp(-700.0, 700.0);
        let p_val = (exponent * ln_base).exp();
        let f_val = if p_val.is_finite() {
            1.0 - params.refraction_b * p_val
        } else {
            0.0001
        };
        let out_val = apply_f_pow(f_val.max(0.0001), f_pow);
        *slot = if out_val.is_finite() { out_val } else { 1.0 };
    }
    Ok(())
}

fn validate_map_params(
    p: &GlassMapParams,
    lut_len: usize,
    out_map_len: usize,
) -> Result<(), VnCoreError> {
    if lut_len <= 1 || p.out_w <= 0 || p.out_h <= 0 || p.src_w <= 0 || p.src_h <= 0 {
        return Err(VnCoreError::InvalidArg("invalid refraction map dimensions"));
    }
    let src_px = i64::from(p.src_w) * i64::from(p.src_h);
    let out_px = i64::from(p.out_w) * i64::from(p.out_h);
    if src_px > i64::from(i32::MAX / 4) || out_px > i64::from(i32::MAX / 6) {
        return Err(VnCoreError::InvalidArg(
            "refraction map pixel count overflow",
        ));
    }
    let needed = usize::try_from(out_px * 6).unwrap_or(usize::MAX);
    if out_map_len < needed {
        return Err(VnCoreError::InvalidArg(
            "out_map smaller than out_w * out_h * 6",
        ));
    }
    let all_finite = p.out_scale.is_finite()
        && p.top_corner_radius.is_finite()
        && p.bottom_corner_radius.is_finite()
        && p.edge_bend.is_finite()
        && p.chromatic_aberration.is_finite()
        && p.distortion.is_finite()
        && p.f_power.is_finite()
        && p.refraction_a.is_finite()
        && p.refraction_b.is_finite()
        && p.refraction_c.is_finite()
        && p.refraction_d.is_finite()
        && p.refraction.is_finite()
        && p.z_radius.is_finite();
    if !all_finite {
        return Err(VnCoreError::InvalidArg(
            "non-finite field in GlassMapParams",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
enum CornerShape {
    Circle,
    Squircle,
    General { n: f64, inv_n: f64 },
}

impl CornerShape {
    #[inline]
    fn from_power_factor(power_factor: f64) -> Self {
        let n = normalize_power_factor(power_factor);
        if (n - 2.0).abs() < 0.01 {
            Self::Circle
        } else if (n - 3.0).abs() < 0.01 {
            Self::Squircle
        } else {
            Self::General { n, inv_n: 1.0 / n }
        }
    }

    #[inline]
    fn corner_inside(self, r: f64, qx: f64, qy: f64) -> f64 {
        match self {
            Self::Circle => r - (qx * qx + qy * qy).sqrt().max(1e-12),
            Self::Squircle => r - (qx * qx * qx + qy * qy * qy).max(1e-4).cbrt(),
            Self::General { n, inv_n } => {
                let (clamped_x, clamped_y) = (qx.max(1e-4), qy.max(1e-4));
                r - (clamped_x.powf(n) + clamped_y.powf(n)).powf(inv_n)
            }
        }
    }
}

#[derive(Clone, Copy)]
struct PackBounds {
    src_w: i32,
    max_x: i32,
    max_y: i32,
    max_x_f: f64,
    max_y_f: f64,
    flags: i32,
}

impl PackBounds {
    fn new(src_w: i32, src_h: i32) -> Self {
        let (max_x, max_y) = (src_w - 1, src_h - 1);
        Self {
            src_w,
            max_x,
            max_y,
            max_x_f: f64::from(max_x),
            max_y_f: f64::from(max_y),
            flags: i32::from(max_x > 0) | (i32::from(max_y > 0) << 1),
        }
    }

    #[inline]
    fn pack(self, sx: f64, sy: f64) -> (i32, i32) {
        let (ix, wx) = quantize_axis_f64(sx, self.max_x, self.max_x_f);
        let (iy, wy) = quantize_axis_f64(sy, self.max_y, self.max_y_f);
        (
            (iy * self.src_w + ix) << 2,
            self.flags | (wx << 2) | (wy << 12),
        )
    }

    #[inline]
    fn pack_with_y(self, sx: f64, (iy, wy): (i32, i32)) -> (i32, i32) {
        let (ix, wx) = quantize_axis_f64(sx, self.max_x, self.max_x_f);
        (
            (iy * self.src_w + ix) << 2,
            self.flags | (wx << 2) | (wy << 12),
        )
    }

    #[inline]
    fn quantize_y(self, sy: f64) -> (i32, i32) {
        quantize_axis_f64(sy, self.max_y, self.max_y_f)
    }
}

struct RowBuildCtx {
    out_w: i32,
    bounds: PackBounds,
    x_delta_i64: i64,
    y_delta_i64: i64,
    margin: f64,
    shift_x: f64,
    shift_y: f64,
    half_x: f64,
    half_y: f64,
    cx: f64,
    cy: f64,
    mirror_sum: i64,
    top_r: f64,
    bottom_r: f64,
    u_chroma: f64,
    distort: f64,
    rim: f64,
    inv_rim: f64,
    lift: f64,
    dome_pull: f64,
    lever: f64,
    inv_half_x: f64,
    inv_half_y: f64,
    lut_scale: f64,
    corner_shape: CornerShape,
    anchor_top_center_distortion: bool,
    bounded_coords: bool,
}

impl RowBuildCtx {
    fn rim_and_bend(p: &GlassMapParams, min_half: f64) -> (f64, f64, f64) {
        let refract_strength = p.refraction.clamp(0.0, 3.0);
        let rim = min_half.min((p.z_radius.clamp(0.02, 0.95) * 100.0 * p.out_scale).max(3.0));
        let bevel_shelf = if p.bevel_mode >= 1 { 0.22 } else { 0.0 };
        let bend_gain = if refract_strength > 1e-4 {
            0.20 + 1.15 * refract_strength
        } else {
            0.0
        };
        let dome_pull = (0.18 + bevel_shelf) * refract_strength.min(1.8);
        let lever = rim * 1.5 * p.edge_bend.max(0.0) * bend_gain;
        (rim, dome_pull, lever)
    }

    fn center_and_bounds(
        p: &GlassMapParams,
        (half_x, half_y): (f64, f64),
    ) -> ((f64, f64), i64, bool) {
        let mirror_sum = 2 * i64::from(p.notch_off_x) + i64::from(p.notch_w) - 1;
        let cx = f64::from(p.notch_off_x) + (f64::from(p.notch_w) - 1.0) * 0.5;
        let cy = f64::from(p.notch_off_y) + (f64::from(p.notch_h) - 1.0) * 0.5;
        let bounded = cx.abs() + half_x + f64::from(p.out_w) < 1e9
            && cy.abs() + half_y + f64::from(p.out_h) < 1e9;
        ((cx, cy), mirror_sum, bounded)
    }

    #[allow(clippy::cast_precision_loss, reason = "lut_len fits in f64")]
    fn from_params(p: &GlassMapParams, lut_len: usize, ext: GlassMapOpticsExt) -> Self {
        let (half_x, half_y) = (f64::from(p.notch_w) * 0.5, f64::from(p.notch_h) * 0.5);
        let min_half = half_x.min(half_y).max(0.0);
        let top_r = (p.top_corner_radius * p.out_scale).clamp(0.0, min_half);
        let (rim, dome_pull, lever) = Self::rim_and_bend(p, min_half);
        let ((cx, cy), mirror_sum, bounded_coords) = Self::center_and_bounds(p, (half_x, half_y));
        Self {
            out_w: p.out_w,
            bounds: PackBounds::new(p.src_w, p.src_h),
            x_delta_i64: i64::from(p.margin) - i64::from(p.capture_shift_x),
            y_delta_i64: i64::from(p.margin) - i64::from(p.capture_shift_y),
            margin: f64::from(p.margin),
            shift_x: f64::from(p.capture_shift_x),
            shift_y: f64::from(p.capture_shift_y),
            half_x,
            half_y,
            cx,
            cy,
            mirror_sum,
            top_r,
            bottom_r: (p.bottom_corner_radius * p.out_scale).clamp(0.0, min_half),
            u_chroma: p.chromatic_aberration.clamp(0.0, 2.0),
            distort: p.distortion.clamp(0.0, 2.0),
            rim,
            inv_rim: 1.0 / rim.max(1.0),
            lift: if top_r < 0.5 { rim * 2.0 + 1.0 } else { 0.0 },
            dome_pull,
            lever,
            inv_half_x: 1.0 / half_x.max(0.5),
            inv_half_y: 1.0 / half_y.max(0.5),
            lut_scale: (lut_len - 1) as f64,
            corner_shape: CornerShape::from_power_factor(ext.power_factor),
            anchor_top_center_distortion: ext.anchor_top_center_distortion,
            bounded_coords,
        }
    }

    #[inline]
    fn pack(&self, sx: f64, sy: f64) -> (i32, i32) {
        self.bounds.pack(sx, sy)
    }

    #[inline]
    fn pack_with_y(&self, sx: f64, qy: (i32, i32)) -> (i32, i32) {
        self.bounds.pack_with_y(sx, qy)
    }

    #[inline]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "clamped coordinates fit in i32 and src_px <= i32::MAX / 4"
    )]
    fn fill_passthrough_span(&self, cells: &mut [[i32; 6]], x_start: usize, row_off_bytes: i32) {
        if cells.is_empty() {
            return;
        }
        let max_x_i64 = i64::from(self.bounds.max_x);
        let first_raw = (x_start as i64) + self.x_delta_i64;
        let last_raw = first_raw + (cells.len() as i64) - 1;
        if first_raw >= 0 && last_raw <= max_x_i64 {
            let mut off = row_off_bytes + (first_raw as i32) * 4;
            for cell in cells {
                *cell = [off, 0, off, 0, off, 0];
                off += 4;
            }
            return;
        }
        for (idx, cell) in cells.iter_mut().enumerate() {
            let ix = (first_raw + (idx as i64)).clamp(0, max_x_i64) as i32;
            let off = row_off_bytes + ix * 4;
            *cell = [off, 0, off, 0, off, 0];
        }
    }

    #[inline]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_possible_wrap,
        reason = "span bounds clamped to [outer_l, outer_r] <= out_w"
    )]
    fn compute_inner_span(
        &self,
        r: f64,
        qy: f64,
        (outer_l, outer_r): (usize, usize),
    ) -> (usize, usize) {
        if r - qy < self.rim {
            return (outer_r, outer_r);
        }
        let flat_limit = if qy <= 0.0 {
            self.half_x - self.rim
        } else {
            self.half_x - r
        };
        if flat_limit <= 0.0 {
            return (outer_r, outer_r);
        }
        // Shrink slightly inward so boundary pixels still take exact SDF check.
        let il = ((self.cx - flat_limit).ceil() as i64 + 1).clamp(outer_l as i64, outer_r as i64)
            as usize;
        let ir =
            ((self.cx + flat_limit).floor() as i64 - 1).clamp(il as i64, outer_r as i64) as usize;
        (il, ir)
    }

    #[inline]
    fn make_row_noise(&self, ly: f64) -> Option<(RowNoiseSampler, RowNoiseSampler)> {
        if self.distort <= 0.0 {
            return None;
        }
        let noise_y = if self.anchor_top_center_distortion {
            ly + self.half_y
        } else {
            ly
        };
        let py = noise_y * 0.055;
        Some((RowNoiseSampler::new(py), RowNoiseSampler::new(py + 43.1)))
    }

    #[inline]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_possible_wrap,
        reason = "span bounds clamped to [0, out_w]"
    )]
    fn compute_outer_span(&self, out_w: usize) -> (usize, usize) {
        let outer_l = ((self.cx - self.half_x).floor() as i64).clamp(0, out_w as i64) as usize;
        let outer_r = ((self.cx + self.half_x).ceil() as i64 + 1)
            .clamp(outer_l as i64, out_w as i64) as usize;
        (outer_l, outer_r)
    }

    #[inline]
    fn eval_inside(&self, r: f64, qx: f64, qy: f64) -> f64 {
        if qx > 0.0 && qy > 0.0 {
            self.corner_shape.corner_inside(r, qx, qy)
        } else if qx > qy {
            r - qx
        } else {
            r - qy
        }
    }

    #[inline]
    fn build_rim_optics_mode(axis_y: f64, radial_step: f64, ca_s: f64) -> RimOpticsMode {
        if radial_step.abs() > 1.5 {
            let spread = (radial_step.abs() - 1.0) * 0.25;
            RimOpticsMode::Filtered {
                spread,
                dy: axis_y * spread,
                chroma_q8: round_ties_even_nonneg((256.0 * (ca_s / spread).min(1.0)).max(0.0)),
            }
        } else if ca_s <= 0.01 {
            RimOpticsMode::Mono
        } else {
            RimOpticsMode::Chroma {
                ca_s,
                ca_y: axis_y * ca_s,
            }
        }
    }

    #[inline]
    fn compute_rim_optics(
        &self,
        rim_lut: RimLut<'_>,
        inside: f64,
        (axis_y, row_base_y): (f64, f64),
    ) -> RimOptics {
        let depth = inside * self.inv_rim;
        let one_minus_dist = (1.0 - depth).max(0.0);
        let grazing = one_minus_dist * one_minus_dist;
        let pos = depth * depth * self.lut_scale;
        let (a, b, idx) = rim_lut.sample_pair(pos);
        #[allow(clippy::cast_precision_loss, reason = "idx < lut.len() fits in f64")]
        let ray = lerp_f64(a, b, pos - (idx as f64)) - grazing * self.dome_pull;
        let factor = ray.clamp(0.05, 1.25);
        let travel = (1.0 - factor) * self.lever * one_minus_dist;
        let slope = if (ray - factor).abs() == 0.0 {
            (b - a) * self.lut_scale * (2.0 * depth) + 2.0 * one_minus_dist * self.dome_pull
        } else {
            0.0
        };
        let radial_step = 1.0 - self.lever * self.inv_rim * (1.0 - factor + one_minus_dist * slope);
        let ca_s = (self.u_chroma * 2.0).min(3.0) * grazing;
        RimOptics {
            travel,
            sy_base: row_base_y + axis_y * travel,
            ds: self.distort * 5.0 * grazing,
            mode: Self::build_rim_optics_mode(axis_y, radial_step, ca_s),
        }
    }

    #[inline]
    fn write_rim_optics_mode(
        &self,
        mode: RimOpticsMode,
        ((sx, sy), axis_x): ((f64, f64), f64),
        cell: &mut [i32; 6],
    ) {
        match mode {
            RimOpticsMode::Filtered {
                spread,
                dy,
                chroma_q8,
            } => {
                let dx = axis_x * spread;
                (cell[0], cell[1]) = self.pack(sx - dx, sy - dy);
                (cell[2], cell[3]) = self.pack(sx + dx, sy + dy);
                cell[4] = FILTERED_FOOTPRINT;
                cell[5] = chroma_q8;
            }
            RimOpticsMode::Mono => {
                let (s_idx, s_aux) = self.pack(sx, sy);
                *cell = [s_idx, s_aux, s_idx, s_aux, s_idx, s_aux];
            }
            RimOpticsMode::Chroma { ca_s, ca_y } => {
                let ca_x = axis_x * ca_s;
                (cell[0], cell[1]) = self.pack(sx + ca_x, sy + ca_y);
                (cell[2], cell[3]) = self.pack(sx, sy);
                (cell[4], cell[5]) = self.pack(sx - ca_x, sy - ca_y);
            }
            RimOpticsMode::Passthrough => {}
        }
    }

    #[inline]
    #[allow(clippy::cast_possible_truncation, reason = "clamped ix fits in i32")]
    fn emit_rim_optics(
        &self,
        optics: RimOptics,
        (x, lx, row_off_bytes): (i32, f64, i32),
        (noise, cell): (&mut Option<RowNoisePair>, &mut [i32; 6]),
    ) {
        if matches!(optics.mode, RimOpticsMode::Passthrough) {
            let ix =
                (i64::from(x) + self.x_delta_i64).clamp(0, i64::from(self.bounds.max_x)) as i32;
            let off = row_off_bytes + ix * 4;
            *cell = [off, 0, off, 0, off, 0];
            return;
        }
        let axis_x = -lx * self.inv_half_x;
        let mut sx = (f64::from(x) + (self.margin - self.shift_x)) + axis_x * optics.travel;
        let mut sy = optics.sy_base;
        if let Some((noise_x, noise_y)) = noise.as_mut() {
            let px = lx * 0.055;
            sx += (noise_x.sample_fast(px, self.bounded_coords) * 2.0 - 1.0) * optics.ds;
            sy += (noise_y.sample_fast(px + 19.7, self.bounded_coords) * 2.0 - 1.0) * optics.ds;
        }
        self.write_rim_optics_mode(optics.mode, ((sx, sy), axis_x), cell);
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "pixel x fits in i32"
    )]
    fn eval_rim_span_general(
        &self,
        rim_lut: RimLut<'_>,
        meta: RowSpanMeta,
        dst: &mut RimSpanDst<'_>,
    ) {
        let bx_minus_r = self.half_x - meta.r;
        let axis_y = -meta.ly * self.inv_half_y;
        for (rel, cell) in dst.span.iter_mut().enumerate() {
            let x = (dst.start + rel) as i32;
            let lx = f64::from(x) - self.cx;
            let inside = self.eval_inside(meta.r, lx.abs() - bx_minus_r, meta.qy);
            let optics = if inside <= 0.0 || inside >= self.rim {
                RimOptics::PASSTHROUGH
            } else {
                self.compute_rim_optics(rim_lut, inside, (axis_y, meta.row_base_y))
            };
            self.emit_rim_optics(optics, (x, lx, meta.row_off_bytes), (dst.noise, cell));
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "pixel x fits in i32"
    )]
    fn eval_rim_span_record(
        &self,
        (rim_lut, meta): (RimLut<'_>, RowSpanMeta),
        dst: &mut RimSpanDst<'_>,
        mirror: &mut RimMirrorCache,
    ) {
        let bx_minus_r = self.half_x - meta.r;
        let axis_y = -meta.ly * self.inv_half_y;
        let cached_len = dst.span.len().min(RIM_MIRROR_CAP);
        mirror.start = dst.start;
        mirror.len = cached_len;
        for (rel, cell) in dst.span.iter_mut().enumerate() {
            let x = (dst.start + rel) as i32;
            let lx = f64::from(x) - self.cx;
            let inside = self.eval_inside(meta.r, lx.abs() - bx_minus_r, meta.qy);
            let optics = if inside <= 0.0 || inside >= self.rim {
                RimOptics::PASSTHROUGH
            } else {
                self.compute_rim_optics(rim_lut, inside, (axis_y, meta.row_base_y))
            };
            if rel < cached_len {
                mirror.entries[rel] = optics;
            }
            self.emit_rim_optics(optics, (x, lx, meta.row_off_bytes), (dst.noise, cell));
        }
    }

    #[inline]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_possible_wrap,
        reason = "mirror indices are clamped within [right_start, right_end] and [0, mirror.len]"
    )]
    fn mirror_slice_bounds(
        &self,
        (right_start, right_len): (usize, usize),
        mirror: &RimMirrorCache,
    ) -> Option<MirrorSliceBounds> {
        if mirror.len == 0 || right_len == 0 {
            return None;
        }
        let rs = right_start as i64;
        let re = rs + right_len as i64;
        let cs = mirror.start as i64;
        let ce = cs + mirror.len as i64;
        let hit_lo = (self.mirror_sum - ce + 1).clamp(rs, re);
        let hit_hi = (self.mirror_sum - cs + 1).clamp(hit_lo, re);
        if hit_lo >= hit_hi {
            return None;
        }
        let mid_len = (hit_hi - hit_lo) as usize;
        let cache_hi = (self.mirror_sum - hit_lo - cs + 1) as usize;
        Some(MirrorSliceBounds {
            pre_len: (hit_lo - rs) as usize,
            mid_len,
            hit_lo: hit_lo as usize,
            hit_hi: hit_hi as usize,
            cache_lo: cache_hi - mid_len,
            cache_hi,
        })
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "pixel x fits in i32"
    )]
    fn replay_rim_mirror(
        &self,
        cached: &[RimOptics],
        row_off_bytes: i32,
        dst: &mut RimSpanDst<'_>,
    ) {
        for (rel, (cell, &optics)) in dst.span.iter_mut().zip(cached.iter().rev()).enumerate() {
            let x = (dst.start + rel) as i32;
            let lx = f64::from(x) - self.cx;
            self.emit_rim_optics(optics, (x, lx, row_off_bytes), (dst.noise, cell));
        }
    }

    fn eval_rim_span_mirrored(
        &self,
        (rim_lut, meta): (RimLut<'_>, RowSpanMeta),
        dst: &mut RimSpanDst<'_>,
        mirror: &RimMirrorCache,
    ) {
        let Some(b) = self.mirror_slice_bounds((dst.start, dst.span.len()), mirror) else {
            self.eval_rim_span_general(rim_lut, meta, dst);
            return;
        };
        let (pre_span, rest) = dst.span.split_at_mut(b.pre_len);
        let (mid_span, post_span) = rest.split_at_mut(b.mid_len);
        if !pre_span.is_empty() {
            let mut pre = RimSpanDst::new(pre_span, dst.start, dst.noise);
            self.eval_rim_span_general(rim_lut, meta, &mut pre);
        }
        let mut mid = RimSpanDst::new(mid_span, b.hit_lo, dst.noise);
        self.replay_rim_mirror(
            &mirror.entries[b.cache_lo..b.cache_hi],
            meta.row_off_bytes,
            &mut mid,
        );
        if !post_span.is_empty() {
            let mut post = RimSpanDst::new(post_span, b.hit_hi, dst.noise);
            self.eval_rim_span_general(rim_lut, meta, &mut post);
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_possible_wrap,
        reason = "split index is clamped to [start, end]"
    )]
    fn eval_rim_span_symmetric(
        &self,
        (rim_lut, meta): (RimLut<'_>, RowSpanMeta),
        dst: &mut RimSpanDst<'_>,
        mirror: &mut RimMirrorCache,
    ) {
        let start = dst.start as i64;
        let end = start + dst.span.len() as i64;
        let mid_abs = (self.mirror_sum + 1).div_euclid(2).clamp(start, end);
        if mid_abs <= start || mid_abs >= end {
            self.eval_rim_span_general(rim_lut, meta, dst);
            return;
        }
        let (left_span, right_span) = dst.span.split_at_mut((mid_abs - start) as usize);
        let mut left = RimSpanDst::new(left_span, dst.start, dst.noise);
        self.eval_rim_span_record((rim_lut, meta), &mut left, mirror);
        let mut right = RimSpanDst::new(right_span, mid_abs as usize, dst.noise);
        self.eval_rim_span_mirrored((rim_lut, meta), &mut right, mirror);
    }

    #[inline]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_possible_wrap,
        reason = "flat span indices are clamped to [start, start + len]"
    )]
    fn compute_flat_rim_subspan(
        &self,
        r: f64,
        qy: f64,
        (start, len): (usize, usize),
    ) -> (usize, usize) {
        let flat_half = (self.half_x - r) + qy.min(0.0);
        if flat_half <= 1.0 {
            return (0, 0);
        }
        let end = start + len;
        let fl = ((self.cx - flat_half).ceil() as i64 + 1).clamp(start as i64, end as i64) as usize;
        let fr = ((self.cx + flat_half).floor() as i64 - 1).clamp(fl as i64, end as i64) as usize;
        (fl - start, fr - start)
    }

    fn build_flat_rim_mode(
        &self,
        (axis_y, sy_base): (f64, f64),
        (radial_step, ca_s): (f64, f64),
    ) -> FlatRimMode {
        if radial_step.abs() > 1.5 {
            let spread = (radial_step.abs() - 1.0) * 0.25;
            let dy = axis_y * spread;
            FlatRimMode::Filtered(FlatFilteredMode {
                spread,
                dy,
                chroma_q8: round_ties_even_nonneg((256.0 * (ca_s / spread).min(1.0)).max(0.0)),
                qy_minus: self.bounds.quantize_y(sy_base - dy),
                qy_plus: self.bounds.quantize_y(sy_base + dy),
            })
        } else if ca_s <= 0.01 {
            FlatRimMode::Mono {
                qy: self.bounds.quantize_y(sy_base),
            }
        } else {
            let ca_y = axis_y * ca_s;
            FlatRimMode::Chroma(FlatChromaMode {
                ca_s,
                ca_y,
                qy_plus: self.bounds.quantize_y(sy_base + ca_y),
                qy_mid: self.bounds.quantize_y(sy_base),
                qy_minus: self.bounds.quantize_y(sy_base - ca_y),
            })
        }
    }

    fn build_flat_rim_row(
        &self,
        rim_lut: RimLut<'_>,
        inside: f64,
        (ly, row_base_y): (f64, f64),
    ) -> FlatRimRow {
        let depth = inside * self.inv_rim;
        let one_minus_dist = (1.0 - depth).max(0.0);
        let grazing = one_minus_dist * one_minus_dist;
        let pos = depth * depth * self.lut_scale;
        let (a, b, idx) = rim_lut.sample_pair(pos);
        #[allow(clippy::cast_precision_loss, reason = "idx < lut.len() fits in f64")]
        let ray = lerp_f64(a, b, pos - (idx as f64)) - grazing * self.dome_pull;
        let factor = ray.clamp(0.05, 1.25);
        let axis_y = -ly * self.inv_half_y;
        let travel = (1.0 - factor) * self.lever * one_minus_dist;
        let sy_base = row_base_y + axis_y * travel;
        let slope = if (ray - factor).abs() == 0.0 {
            (b - a) * self.lut_scale * (2.0 * depth) + 2.0 * one_minus_dist * self.dome_pull
        } else {
            0.0
        };
        let radial_step = 1.0 - self.lever * self.inv_rim * (1.0 - factor + one_minus_dist * slope);
        let ca_s = (self.u_chroma * 2.0).min(3.0) * grazing;
        FlatRimRow {
            travel,
            sy_base,
            ds: self.distort * 5.0 * grazing,
            mode: self.build_flat_rim_mode((axis_y, sy_base), (radial_step, ca_s)),
        }
    }

    #[inline]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "pixel x fits in i32"
    )]
    fn eval_flat_no_noise_loop<F>(
        &self,
        (travel, dst_start): (f64, usize),
        span: &mut [[i32; 6]],
        mut write_cell: F,
    ) where
        F: FnMut(f64, f64, &mut [i32; 6]),
    {
        let base_x_delta = self.margin - self.shift_x;
        for (rel, cell) in span.iter_mut().enumerate() {
            let x = (dst_start + rel) as i32;
            let lx = f64::from(x) - self.cx;
            let axis_x = -lx * self.inv_half_x;
            let sx = (f64::from(x) + base_x_delta) + axis_x * travel;
            write_cell(sx, axis_x, cell);
        }
    }

    fn eval_flat_rim_no_noise(&self, flat: FlatRimRow, dst_start: usize, span: &mut [[i32; 6]]) {
        let cfg = (flat.travel, dst_start);
        match flat.mode {
            FlatRimMode::Filtered(m) => self.eval_flat_no_noise_loop(cfg, span, |sx, ax, cell| {
                let dx = ax * m.spread;
                (cell[0], cell[1]) = self.pack_with_y(sx - dx, m.qy_minus);
                (cell[2], cell[3]) = self.pack_with_y(sx + dx, m.qy_plus);
                cell[4] = FILTERED_FOOTPRINT;
                cell[5] = m.chroma_q8;
            }),
            FlatRimMode::Mono { qy } => self.eval_flat_no_noise_loop(cfg, span, |sx, _, cell| {
                let (s_idx, s_aux) = self.pack_with_y(sx, qy);
                *cell = [s_idx, s_aux, s_idx, s_aux, s_idx, s_aux];
            }),
            FlatRimMode::Chroma(m) => self.eval_flat_no_noise_loop(cfg, span, |sx, ax, cell| {
                let ca_x = ax * m.ca_s;
                (cell[0], cell[1]) = self.pack_with_y(sx + ca_x, m.qy_plus);
                (cell[2], cell[3]) = self.pack_with_y(sx, m.qy_mid);
                (cell[4], cell[5]) = self.pack_with_y(sx - ca_x, m.qy_minus);
            }),
        }
    }

    #[inline]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "pixel x fits in i32"
    )]
    fn eval_flat_with_noise_loop<F>(
        &self,
        (flat, dst_start): (FlatRimRow, usize),
        (span, (noise_x, noise_y)): (&mut [[i32; 6]], &mut RowNoisePair),
        mut write_cell: F,
    ) where
        F: FnMut((f64, f64), f64, &mut [i32; 6]),
    {
        let base_x_delta = self.margin - self.shift_x;
        let bounded = self.bounded_coords;
        for (rel, cell) in span.iter_mut().enumerate() {
            let x = (dst_start + rel) as i32;
            let lx = f64::from(x) - self.cx;
            let axis_x = -lx * self.inv_half_x;
            let px = lx * 0.055;
            let sx = (f64::from(x) + base_x_delta)
                + axis_x * flat.travel
                + (noise_x.sample_fast(px, bounded) * 2.0 - 1.0) * flat.ds;
            let sy = flat.sy_base + (noise_y.sample_fast(px + 19.7, bounded) * 2.0 - 1.0) * flat.ds;
            write_cell((sx, sy), axis_x, cell);
        }
    }

    fn eval_flat_rim_with_noise(
        &self,
        (flat, dst_start): (FlatRimRow, usize),
        span: &mut [[i32; 6]],
        noise: &mut RowNoisePair,
    ) {
        let cfg = (flat, dst_start);
        match flat.mode {
            FlatRimMode::Filtered(m) => {
                self.eval_flat_with_noise_loop(cfg, (span, noise), |(sx, sy), ax, cell| {
                    let dx = ax * m.spread;
                    (cell[0], cell[1]) = self.pack(sx - dx, sy - m.dy);
                    (cell[2], cell[3]) = self.pack(sx + dx, sy + m.dy);
                    cell[4] = FILTERED_FOOTPRINT;
                    cell[5] = m.chroma_q8;
                });
            }
            FlatRimMode::Mono { .. } => {
                self.eval_flat_with_noise_loop(cfg, (span, noise), |(sx, sy), _, cell| {
                    let (s_idx, s_aux) = self.pack(sx, sy);
                    *cell = [s_idx, s_aux, s_idx, s_aux, s_idx, s_aux];
                });
            }
            FlatRimMode::Chroma(m) => {
                self.eval_flat_with_noise_loop(cfg, (span, noise), |(sx, sy), ax, cell| {
                    let ca_x = ax * m.ca_s;
                    (cell[0], cell[1]) = self.pack(sx + ca_x, sy + m.ca_y);
                    (cell[2], cell[3]) = self.pack(sx, sy);
                    (cell[4], cell[5]) = self.pack(sx - ca_x, sy - m.ca_y);
                });
            }
        }
    }

    fn eval_rim_span(
        &self,
        (rim_lut, meta): (RimLut<'_>, RowSpanMeta),
        dst: &mut RimSpanDst<'_>,
        mirror: &mut RimMirrorCache,
    ) {
        let inside_flat = meta.r - meta.qy;
        let (fl, fr) = if inside_flat > 0.0 && inside_flat < self.rim {
            self.compute_flat_rim_subspan(meta.r, meta.qy, (dst.start, dst.span.len()))
        } else {
            (0, 0)
        };
        if fl >= fr {
            self.eval_rim_span_symmetric((rim_lut, meta), dst, mirror);
            return;
        }
        let (left_span, rest) = dst.span.split_at_mut(fl);
        let (mid_span, right_span) = rest.split_at_mut(fr - fl);
        let mut left = RimSpanDst::new(left_span, dst.start, dst.noise);
        self.eval_rim_span_record((rim_lut, meta), &mut left, mirror);
        let flat = self.build_flat_rim_row(rim_lut, inside_flat, (meta.ly, meta.row_base_y));
        if let Some(noise_pair) = dst.noise.as_mut() {
            self.eval_flat_rim_with_noise((flat, dst.start + fl), mid_span, noise_pair);
        } else {
            self.eval_flat_rim_no_noise(flat, dst.start + fl, mid_span);
        }
        let mut right = RimSpanDst::new(right_span, dst.start + fr, dst.noise);
        self.eval_rim_span_mirrored((rim_lut, meta), &mut right, mirror);
    }

    fn eval_row_spans(
        &self,
        (rim_lut, meta): (RimLut<'_>, RowSpanMeta),
        cells: &mut [[i32; 6]],
        mirror: &mut RimMirrorCache,
    ) {
        let (outer_l, outer_r) = self.compute_outer_span(cells.len());
        let (inner_l, inner_r) = self.compute_inner_span(meta.r, meta.qy, (outer_l, outer_r));
        let mut noise = self.make_row_noise(meta.ly);
        self.fill_passthrough_span(&mut cells[..outer_l], 0, meta.row_off_bytes);
        if inner_l < inner_r {
            let mut left = RimSpanDst::new(&mut cells[outer_l..inner_l], outer_l, &mut noise);
            self.eval_rim_span_record((rim_lut, meta), &mut left, mirror);
            self.fill_passthrough_span(&mut cells[inner_l..inner_r], inner_l, meta.row_off_bytes);
            let mut right = RimSpanDst::new(&mut cells[inner_r..outer_r], inner_r, &mut noise);
            self.eval_rim_span_mirrored((rim_lut, meta), &mut right, mirror);
        } else {
            let mut full = RimSpanDst::new(&mut cells[outer_l..outer_r], outer_l, &mut noise);
            self.eval_rim_span((rim_lut, meta), &mut full, mirror);
        }
        self.fill_passthrough_span(&mut cells[outer_r..], outer_r, meta.row_off_bytes);
    }

    #[allow(clippy::cast_possible_truncation, reason = "clamped iy fits in i32")]
    fn build_row(
        &self,
        rim_lut: RimLut<'_>,
        (y, dst_row): (i32, &mut [i32]),
        mirror: &mut RimMirrorCache,
    ) {
        let cells = dst_row.as_chunks_mut::<6>().0;
        let iy = (i64::from(y) + self.y_delta_i64).clamp(0, i64::from(self.bounds.max_y)) as i32;
        let row_off_bytes = iy * self.bounds.src_w * 4;
        let ly = f64::from(y) - self.cy;
        let py_lifted = ly + self.lift;
        let r = if py_lifted < 0.0 {
            self.top_r
        } else {
            self.bottom_r
        };
        let qy = py_lifted.abs() - (self.half_y + self.lift - r);
        if ly < -self.half_y || qy >= r {
            self.fill_passthrough_span(cells, 0, row_off_bytes);
            return;
        }
        let meta = RowSpanMeta {
            r,
            qy,
            ly,
            row_base_y: f64::from(y) + self.margin - self.shift_y,
            row_off_bytes,
        };
        self.eval_row_spans((rim_lut, meta), cells, mirror);
    }
}

/// Computes refraction map rows `[y_start, y_end)` (6 `i32`s per pixel).
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on invalid dimensions, non-finite floats, or short slices.
pub fn build_refraction_rows(
    params: &GlassMapParams,
    lut: &[f64],
    y_range: (i32, i32),
    out_map: &mut [i32],
) -> Result<(), VnCoreError> {
    build_refraction_rows_with_ext(
        (params, GlassMapOpticsExt::default()),
        lut,
        y_range,
        out_map,
    )
}

/// Computes refraction map rows `[y_start, y_end)` with superellipse power and top-center distortion anchoring.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on invalid dimensions, non-finite floats, or short slices.
pub fn build_refraction_rows_with_ext(
    (params, ext): (&GlassMapParams, GlassMapOpticsExt),
    lut: &[f64],
    y_range: (i32, i32),
    out_map: &mut [i32],
) -> Result<(), VnCoreError> {
    validate_map_params(params, lut.len(), out_map.len())?;
    let y0 = y_range.0.clamp(0, params.out_h);
    let y1 = y_range.1.clamp(y0, params.out_h);
    let ctx = RowBuildCtx::from_params(params, lut.len(), ext);
    let lut_all_finite = lut.iter().all(|v| v.is_finite());
    let row_ints = usize::try_from(ctx.out_w).unwrap_or(0) * 6;
    let rim_lut = RimLut {
        lut,
        all_finite: lut_all_finite,
    };

    let mut mirror = RimMirrorCache::new();
    for y in y0..y1 {
        let row_offset = usize::try_from(y).unwrap_or(0) * row_ints;
        let dst_row = &mut out_map[row_offset..row_offset + row_ints];
        ctx.build_row(rim_lut, (y, dst_row), &mut mirror);
    }
    Ok(())
}

/// Computes all refraction map rows (`0..params.out_h`), parallelized across `rayon` stripes.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on invalid dimensions, non-finite floats, or short slices.
pub fn build_refraction_rows_parallel(
    params: &GlassMapParams,
    lut: &[f64],
    out_map: &mut [i32],
) -> Result<(), VnCoreError> {
    build_refraction_rows_parallel_with_ext(params, GlassMapOpticsExt::default(), lut, out_map)
}

/// Computes all refraction map rows with superellipse power and top-center distortion anchoring.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on invalid dimensions, non-finite floats, or short slices.
pub fn build_refraction_rows_parallel_with_ext(
    params: &GlassMapParams,
    ext: GlassMapOpticsExt,
    lut: &[f64],
    out_map: &mut [i32],
) -> Result<(), VnCoreError> {
    validate_map_params(params, lut.len(), out_map.len())?;
    #[cfg(not(miri))]
    if params.out_h >= MAP_PAR_THRESHOLD_ROWS {
        let ctx = RowBuildCtx::from_params(params, lut.len(), ext);
        let rim_lut = RimLut {
            lut,
            all_finite: lut.iter().all(|v| v.is_finite()),
        };
        let row_ints = usize::try_from(ctx.out_w).unwrap_or(0) * 6;
        let total_ints = usize::try_from(params.out_h).unwrap_or(0) * row_ints;
        out_map[..total_ints]
            .par_chunks_mut(MAP_PAR_STRIPE_ROWS * row_ints)
            .enumerate()
            .for_each(|(stripe_idx, stripe)| {
                let mut mirror = RimMirrorCache::new();
                let y_base = stripe_idx * MAP_PAR_STRIPE_ROWS;
                for (dy, dst_row) in stripe.chunks_exact_mut(row_ints).enumerate() {
                    let y = i32::try_from(y_base + dy).unwrap_or(0);
                    ctx.build_row(rim_lut, (y, dst_row), &mut mirror);
                }
            });
        return Ok(());
    }
    let _ = (MAP_PAR_THRESHOLD_ROWS, MAP_PAR_STRIPE_ROWS);
    build_refraction_rows_with_ext((params, ext), lut, (0, params.out_h), out_map)
}

type RowNoisePair = (RowNoiseSampler, RowNoiseSampler);

const RIM_MIRROR_CAP: usize = 96;

#[derive(Clone, Copy)]
struct RowSpanMeta {
    r: f64,
    qy: f64,
    ly: f64,
    row_base_y: f64,
    row_off_bytes: i32,
}

#[derive(Clone, Copy)]
enum RimOpticsMode {
    Passthrough,
    Filtered {
        spread: f64,
        dy: f64,
        chroma_q8: i32,
    },
    Mono,
    Chroma {
        ca_s: f64,
        ca_y: f64,
    },
}

#[derive(Clone, Copy)]
struct RimOptics {
    travel: f64,
    sy_base: f64,
    ds: f64,
    mode: RimOpticsMode,
}

impl RimOptics {
    const PASSTHROUGH: Self = Self {
        travel: 0.0,
        sy_base: 0.0,
        ds: 0.0,
        mode: RimOpticsMode::Passthrough,
    };
}

struct RimMirrorCache {
    start: usize,
    len: usize,
    entries: [RimOptics; RIM_MIRROR_CAP],
}

impl RimMirrorCache {
    const fn new() -> Self {
        Self {
            start: 0,
            len: 0,
            entries: [RimOptics::PASSTHROUGH; RIM_MIRROR_CAP],
        }
    }
}

struct MirrorSliceBounds {
    pre_len: usize,
    mid_len: usize,
    hit_lo: usize,
    hit_hi: usize,
    cache_lo: usize,
    cache_hi: usize,
}

#[derive(Clone, Copy)]
struct FlatFilteredMode {
    spread: f64,
    dy: f64,
    chroma_q8: i32,
    qy_minus: (i32, i32),
    qy_plus: (i32, i32),
}

#[derive(Clone, Copy)]
struct FlatChromaMode {
    ca_s: f64,
    ca_y: f64,
    qy_plus: (i32, i32),
    qy_mid: (i32, i32),
    qy_minus: (i32, i32),
}

#[derive(Clone, Copy)]
enum FlatRimMode {
    Filtered(FlatFilteredMode),
    Mono { qy: (i32, i32) },
    Chroma(FlatChromaMode),
}

#[derive(Clone, Copy)]
struct FlatRimRow {
    travel: f64,
    sy_base: f64,
    ds: f64,
    mode: FlatRimMode,
}

struct RimSpanDst<'a> {
    span: &'a mut [[i32; 6]],
    start: usize,
    noise: &'a mut Option<RowNoisePair>,
}

impl<'a> RimSpanDst<'a> {
    #[inline]
    const fn new(
        span: &'a mut [[i32; 6]],
        start: usize,
        noise: &'a mut Option<RowNoisePair>,
    ) -> Self {
        Self { span, start, noise }
    }
}

#[derive(Clone, Copy)]
struct RimLut<'a> {
    lut: &'a [f64],
    all_finite: bool,
}

impl RimLut<'_> {
    #[inline]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "pos >= 0.0 and LUT index bounded"
    )]
    fn sample_pair(self, pos: f64) -> (f64, f64, usize) {
        let idx = (pos as usize).min(self.lut.len() - 2);
        if self.all_finite {
            (self.lut[idx], self.lut[idx + 1], idx)
        } else {
            let la = if self.lut[idx].is_finite() {
                self.lut[idx]
            } else {
                1.0
            };
            let lb = if self.lut[idx + 1].is_finite() {
                self.lut[idx + 1]
            } else {
                la
            };
            (la, lb, idx)
        }
    }
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "SWAR 2-channel bilinear result shifted by 16 fits strictly in 0..=255"
)]
fn bilerp_bgr_fast3(
    src: &[u8],
    b_u: usize,
    stride: usize,
    (wx, wy): (i32, i32),
) -> Result<[i32; 3], VnCoreError> {
    let r1 = b_u.checked_add(stride).ok_or(VnCoreError::InvalidArg(
        "refract source index out of bounds",
    ))?;
    let r1_end = r1.checked_add(7).ok_or(VnCoreError::InvalidArg(
        "refract source index out of bounds",
    ))?;
    let row1 = src.get(r1..r1_end).ok_or(VnCoreError::InvalidArg(
        "refract source index out of bounds",
    ))?;
    let row0 = &src[b_u..b_u + 7];
    let (ix, iy) = (256 - wx, 256 - wy);
    let g = ((i32::from(row0[1]) * ix + i32::from(row0[5]) * wx) * iy
        + (i32::from(row1[1]) * ix + i32::from(row1[5]) * wx) * wy)
        >> 16;
    if wx <= 256 && wy <= 256 {
        let (keep_x, keep_y) = (u64::from(ix.cast_unsigned()), u64::from(iy.cast_unsigned()));
        let (weight_x, weight_y) = (u64::from(wx.cast_unsigned()), u64::from(wy.cast_unsigned()));
        let r0_0 = u64::from(row0[0]) | (u64::from(row0[2]) << 32);
        let r0_1 = u64::from(row0[4]) | (u64::from(row0[6]) << 32);
        let r1_0 = u64::from(row1[0]) | (u64::from(row1[2]) << 32);
        let r1_1 = u64::from(row1[4]) | (u64::from(row1[6]) << 32);
        let br = (r0_0 * keep_x + r0_1 * weight_x) * keep_y
            + (r1_0 * keep_x + r1_1 * weight_x) * weight_y;
        return Ok([((br >> 16) & 0xFF) as i32, g, (br >> 48) as i32]);
    }
    Ok([
        ((i32::from(row0[0]) * ix + i32::from(row0[4]) * wx) * iy
            + (i32::from(row1[0]) * ix + i32::from(row1[4]) * wx) * wy)
            >> 16,
        g,
        ((i32::from(row0[2]) * ix + i32::from(row0[6]) * wx) * iy
            + (i32::from(row1[2]) * ix + i32::from(row1[6]) * wx) * wy)
            >> 16,
    ])
}

#[inline]
fn bilerp_bgr_general(
    src: &[u8],
    b_u: usize,
    (aux, stride): (i32, usize),
    (wx, wy): (i32, i32),
) -> Result<[i32; 3], VnCoreError> {
    let step_x = if (aux & 1) != 0 { 4 } else { 0 };
    let step_y = if (aux & 2) != 0 { stride } else { 0 };
    let off10 = b_u.checked_add(step_x).ok_or(VnCoreError::InvalidArg(
        "refract source index out of bounds",
    ))?;
    let off01 = b_u.checked_add(step_y).ok_or(VnCoreError::InvalidArg(
        "refract source index out of bounds",
    ))?;
    let off11 = off10.checked_add(step_y).ok_or(VnCoreError::InvalidArg(
        "refract source index out of bounds",
    ))?;
    let max_end =
        off11
            .checked_add(3)
            .filter(|&end| end <= src.len())
            .ok_or(VnCoreError::InvalidArg(
                "refract source index out of bounds",
            ))?;
    let win = &src[..max_end];
    let (p00, p10) = (&win[b_u..b_u + 3], &win[off10..off10 + 3]);
    let (p01, p11) = (&win[off01..off01 + 3], &win[off11..off11 + 3]);
    let (ix, iy) = (256 - wx, 256 - wy);
    Ok([
        ((i32::from(p00[0]) * ix + i32::from(p10[0]) * wx) * iy
            + (i32::from(p01[0]) * ix + i32::from(p11[0]) * wx) * wy)
            >> 16,
        ((i32::from(p00[1]) * ix + i32::from(p10[1]) * wx) * iy
            + (i32::from(p01[1]) * ix + i32::from(p11[1]) * wx) * wy)
            >> 16,
        ((i32::from(p00[2]) * ix + i32::from(p10[2]) * wx) * iy
            + (i32::from(p01[2]) * ix + i32::from(p11[2]) * wx) * wy)
            >> 16,
    ])
}

#[inline]
fn bilerp_bgr_checked(
    src: &[u8],
    b_u: usize,
    aux: i32,
    stride: usize,
) -> Result<[i32; 3], VnCoreError> {
    if aux == 0 {
        let px = src
            .get(b_u..b_u.saturating_add(3))
            .ok_or(VnCoreError::InvalidArg(
                "refract source index out of bounds",
            ))?;
        return Ok([i32::from(px[0]), i32::from(px[1]), i32::from(px[2])]);
    }
    let weights = ((aux >> 2) & 0x1FF, (aux >> 12) & 0x1FF);
    if (aux & 3) == 3 {
        bilerp_bgr_fast3(src, b_u, stride, weights)
    } else {
        bilerp_bgr_general(src, b_u, (aux, stride), weights)
    }
}

#[inline]
fn read_footprint(src: &[u8], m: &[i32; 6], stride: usize) -> Result<[i32; 3], VnCoreError> {
    let idx0 = usize::try_from(m[0]).map_err(|_| VnCoreError::InvalidArg("negative map index"))?;
    let idx1 = usize::try_from(m[2]).map_err(|_| VnCoreError::InvalidArg("negative map index"))?;
    let outer = bilerp_bgr_checked(src, idx0, m[1], stride)?;
    let inner = bilerp_bgr_checked(src, idx1, m[3], stride)?;
    let chroma = m[5];
    let w0 = 128 + chroma / 2;
    let w2 = 128 - 58 * chroma / 256;
    Ok([
        (outer[0] * (256 - w0) + inner[0] * w0 + 128) >> 8,
        (outer[1] * 128 + inner[1] * 128 + 128) >> 8,
        (outer[2] * (256 - w2) + inner[2] * w2 + 128) >> 8,
    ])
}

#[inline]
fn sample_mono_pixel(
    src: &[u8],
    b_u: usize,
    aux_b: i32,
    stride: usize,
) -> Result<[i32; 3], VnCoreError> {
    if (aux_b >> 2) == 0 {
        let px = src
            .get(b_u..b_u.saturating_add(3))
            .ok_or(VnCoreError::InvalidArg(
                "refract source index out of bounds",
            ))?;
        return Ok([i32::from(px[0]), i32::from(px[1]), i32::from(px[2])]);
    }
    bilerp_bgr_checked(src, b_u, aux_b, stride)
}

/// Samples and bounds-checks one BGR pixel (mono, footprint, or per-channel chromatic aberration).
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on negative or out-of-bounds map offsets.
#[inline]
pub fn sample_pixel_bgr_checked(
    src: &[u8],
    m: &[i32; 6],
    stride: usize,
) -> Result<[i32; 3], VnCoreError> {
    sample_pixel_bgr(src, m, stride)
}

#[inline]
fn sample_pixel_bgr(src: &[u8], m: &[i32; 6], stride: usize) -> Result<[i32; 3], VnCoreError> {
    let [idx_b, aux_b, idx_g, aux_g, idx_r, aux_r] = *m;
    let b_u = usize::try_from(idx_b).map_err(|_| VnCoreError::InvalidArg("negative map index"))?;
    if idx_b == idx_r && aux_b == aux_r {
        sample_mono_pixel(src, b_u, aux_b, stride)
    } else if idx_r == FILTERED_FOOTPRINT {
        read_footprint(src, m, stride)
    } else {
        let g_u =
            usize::try_from(idx_g).map_err(|_| VnCoreError::InvalidArg("negative map index"))?;
        let r_u =
            usize::try_from(idx_r).map_err(|_| VnCoreError::InvalidArg("negative map index"))?;
        Ok([
            bilerp_channel_checked(src, (b_u, aux_b), stride, 0)?,
            bilerp_channel_checked(src, (g_u, aux_g), stride, 1)?,
            bilerp_channel_checked(src, (r_u, aux_r), stride, 2)?,
        ])
    }
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "matches C++ PackAdjustedBgra SSE float->int32->u8 saturation"
)]
fn pack_adjusted_bgra(bgr: [i32; 3], sat: f32, offset: f32) -> [u8; 4] {
    let adjust = |c: i32| -> u8 {
        let color = (c as f32) * sat + offset;
        let capped = if color <= f32::MAX {
            color.min(255.0)
        } else {
            0.0
        };
        let rounded = (capped + 0.5) as i32;
        rounded.clamp(0, 255) as u8
    };
    [adjust(bgr[0]), adjust(bgr[1]), adjust(bgr[2]), 255]
}

fn gather_range(
    src: &[u8],
    dst_slice: &mut [u8],
    map_slice: &[i32],
    cfg: &RefractGatherConfig,
) -> Result<(), VnCoreError> {
    let stride = usize::try_from(cfg.src_stride).unwrap_or(0);
    let cells = map_slice.as_chunks::<6>().0;
    let pixels = dst_slice.as_chunks_mut::<4>().0;
    if !cfg.adjust_color {
        return gather_raw(src, cells, pixels, stride);
    }
    let safe_sat = if cfg.sat_factor.is_finite() {
        cfg.sat_factor
    } else {
        1.0
    };
    let safe_bright = if cfg.bright_add.is_finite() {
        cfg.bright_add
    } else {
        0.0
    };
    let one_minus_sat = 1.0f32 - safe_sat;
    for (cell, out_px) in cells.iter().zip(pixels.iter_mut()) {
        let bgr = sample_pixel_bgr(src, cell, stride)?;
        #[allow(
            clippy::cast_precision_loss,
            reason = "77*r+150*g+29*b <= 65280 fits exactly in f32"
        )]
        let lum = ((77 * bgr[2] + 150 * bgr[1] + 29 * bgr[0]) as f32 * (1.0 / 256.0))
            * one_minus_sat
            + safe_bright;
        *out_px = pack_adjusted_bgra(bgr, safe_sat, lum);
    }
    Ok(())
}

#[inline]
fn passthrough_base_8(c8: &[[i32; 6]; 8], src_len: usize) -> Option<usize> {
    let base = c8[0][0];
    if base < 0 || c8[0][1] != 0 || c8[0][4] != base || c8[0][5] != 0 {
        return None;
    }
    let mut expected = base;
    for cell in &c8[1..] {
        expected = expected.checked_add(4)?;
        if cell[0] != expected || cell[1] != 0 || cell[4] != expected || cell[5] != 0 {
            return None;
        }
    }
    let off = usize::try_from(base).ok()?;
    (off.checked_add(32)? <= src_len).then_some(off)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "bilerp output is in 0..=255"
)]
fn gather_raw(
    src: &[u8],
    cells: &[[i32; 6]],
    pixels: &mut [[u8; 4]],
    stride: usize,
) -> Result<(), VnCoreError> {
    let (cell_chunks, cell_rem) = cells.as_chunks::<8>();
    let (px_chunks, px_rem) = pixels.as_chunks_mut::<8>();
    for (c8, p8) in cell_chunks.iter().zip(px_chunks.iter_mut()) {
        if let Some(off) = passthrough_base_8(c8, src.len()) {
            for (dst, src_px) in p8.iter_mut().zip(src[off..off + 32].as_chunks::<4>().0) {
                *dst = [src_px[0], src_px[1], src_px[2], 255];
            }
        } else {
            for (cell, out_px) in c8.iter().zip(p8.iter_mut()) {
                let [b, g, r] = sample_pixel_bgr(src, cell, stride)?;
                *out_px = [b as u8, g as u8, r as u8, 255];
            }
        }
    }
    for (cell, out_px) in cell_rem.iter().zip(px_rem.iter_mut()) {
        let [b, g, r] = sample_pixel_bgr(src, cell, stride)?;
        *out_px = [b as u8, g as u8, r as u8, 255];
    }
    Ok(())
}

fn validate_gather_bounds(
    src_len: usize,
    dst_len: usize,
    map_len: usize,
    cfg: &RefractGatherConfig,
) -> Result<(usize, usize), VnCoreError> {
    if cfg.src_stride <= 0 || cfg.start_pixel < 0 || cfg.end_pixel < cfg.start_pixel {
        return Err(VnCoreError::InvalidArg(
            "invalid refract gather range or stride",
        ));
    }
    let start = usize::try_from(cfg.start_pixel).unwrap_or(0);
    let end = usize::try_from(cfg.end_pixel).unwrap_or(0);
    if end > start {
        let min_dst = end
            .checked_mul(4)
            .ok_or(VnCoreError::InvalidArg("dst byte overflow"))?;
        let min_map = end
            .checked_mul(6)
            .ok_or(VnCoreError::InvalidArg("map int overflow"))?;
        if dst_len < min_dst || map_len < min_map || src_len < 4 {
            return Err(VnCoreError::InvalidArg("refract gather buffer too small"));
        }
    }
    Ok((start, end))
}

/// Gathers refracted BGRA8 pixels for `[start_pixel, end_pixel)` using precomputed `refract_map`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on invalid ranges, strides, or out-of-bounds map entries.
pub fn refract_gather(
    src: &[u8],
    dst: &mut [u8],
    refract_map: &[i32],
    cfg: RefractGatherConfig,
) -> Result<(), VnCoreError> {
    let (start, end) = validate_gather_bounds(src.len(), dst.len(), refract_map.len(), &cfg)?;
    if start == end {
        return Ok(());
    }
    gather_range(
        src,
        &mut dst[start * 4..end * 4],
        &refract_map[start * 6..end * 6],
        &cfg,
    )
}

/// Gathers refracted BGRA8 pixels, using `rayon` chunks when `end_pixel - start_pixel >= 40_000`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on invalid ranges, strides, or out-of-bounds map entries.
pub fn refract_gather_parallel(
    src: &[u8],
    dst: &mut [u8],
    refract_map: &[i32],
    cfg: RefractGatherConfig,
) -> Result<(), VnCoreError> {
    let (start, end) = validate_gather_bounds(src.len(), dst.len(), refract_map.len(), &cfg)?;
    let count = end - start;
    if count == 0 {
        return Ok(());
    }
    #[cfg(not(miri))]
    if count >= GATHER_PAR_THRESHOLD_PIXELS {
        let dst_slice = &mut dst[start * 4..end * 4];
        let map_slice = &refract_map[start * 6..end * 6];
        return dst_slice
            .par_chunks_mut(GATHER_PAR_CHUNK_PIXELS * 4)
            .enumerate()
            .try_for_each(|(chunk_idx, dst_chunk)| {
                let px_offset = chunk_idx * GATHER_PAR_CHUNK_PIXELS;
                let px_count = dst_chunk.len() / 4;
                let map_chunk = &map_slice[px_offset * 6..(px_offset + px_count) * 6];
                gather_range(src, dst_chunk, map_chunk, &cfg)
            });
    }
    let _ = (GATHER_PAR_THRESHOLD_PIXELS, GATHER_PAR_CHUNK_PIXELS);
    gather_range(
        src,
        &mut dst[start * 4..end * 4],
        &refract_map[start * 6..end * 6],
        &cfg,
    )
}

/// Computes unit-quadrant squircle LUT (`|cos|^p`, `|sin|^p`) for `segments >= 2`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `segments <= 1` or output slices are too short.
pub fn compute_squircle_lut(
    power: f64,
    segments: i32,
    out_pow_cos: &mut [f64],
    out_pow_sin: &mut [f64],
) -> Result<(), VnCoreError> {
    if segments <= 1 {
        return Err(VnCoreError::InvalidArg("segments must be > 1"));
    }
    let seg_usize = usize::try_from(segments).unwrap_or(0);
    if out_pow_cos.len() < seg_usize || out_pow_sin.len() < seg_usize {
        return Err(VnCoreError::InvalidArg(
            "squircle LUT output buffer too small",
        ));
    }
    let safe_power = if power.is_finite() && power > 0.1 {
        power
    } else {
        2.0
    };
    let exp_val = 2.0 / safe_power;
    let seg_f64 = f64::from(segments);

    out_pow_cos[0] = 0.0;
    out_pow_sin[0] = 0.0;
    for i in 1..seg_usize {
        #[allow(clippy::cast_precision_loss, reason = "i < segments fits in f64")]
        let angle = std::f64::consts::FRAC_PI_2 * (i as f64) / seg_f64;
        let (sin_a, cos_a) = angle.sin_cos();
        out_pow_cos[i] = cos_a.powf(exp_val);
        out_pow_sin[i] = sin_a.powf(exp_val);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::glass::miri_safe_proptest_config;

    #[test]
    fn superellipse_corner_extends_beyond_circular_arc() {
        let q = RoundedRectQuery {
            px: 45.0,
            py: 45.0,
            bx: 50.0,
            by: 50.0,
            top_radius: 20.0,
            bottom_radius: 20.0,
        };
        let circle = rounded_rect_edge_superellipse(q, 2.0);
        let squircle = rounded_rect_edge_superellipse(q, 3.0);
        // At corner diagonal (qx=15, qy=15), L2 = 21.21 (>20, outside circle),
        // while L3 = 15 * 2^(1/3) = 18.90 (<20, inside squircle!).
        assert!(circle.inside < 0.0);
        assert!(squircle.inside > 0.0);
    }

    #[test]
    fn row_noise_sampler_matches_value_noise_bit_exact() {
        for py in [-12.345, 0.0, 43.1, 123.75, f64::NAN] {
            let mut sampler = RowNoiseSampler::new(py);
            for i in -120..=120 {
                let px = f64::from(i) * 0.055;
                let got = sampler.sample_fast(px, py.is_finite());
                let want = value_noise(px, py);
                assert_eq!(got.to_bits(), want.to_bits());
            }
            for px in [-50.25, 19.7, -3.25, 99.9] {
                let got = sampler.sample_fast(px, py.is_finite());
                assert_eq!(got.to_bits(), value_noise(px, py).to_bits());
            }
        }
    }

    fn build_row_general_reference(
        ctx: &RowBuildCtx,
        rim_lut: RimLut<'_>,
        y: i32,
        cells: &mut [[i32; 6]],
    ) {
        let iy =
            i32::try_from((i64::from(y) + ctx.y_delta_i64).clamp(0, i64::from(ctx.bounds.max_y)))
                .unwrap();
        let row_off_bytes = iy * ctx.bounds.src_w * 4;
        let ly = f64::from(y) - ctx.cy;
        let py_lifted = ly + ctx.lift;
        let r = if py_lifted < 0.0 {
            ctx.top_r
        } else {
            ctx.bottom_r
        };
        let qy = py_lifted.abs() - (ctx.half_y + ctx.lift - r);
        if ly < -ctx.half_y || qy >= r {
            ctx.fill_passthrough_span(cells, 0, row_off_bytes);
            return;
        }
        let meta = RowSpanMeta {
            r,
            qy,
            ly,
            row_base_y: f64::from(y) + ctx.margin - ctx.shift_y,
            row_off_bytes,
        };
        let mut noise = ctx.make_row_noise(ly);
        ctx.eval_rim_span_general(rim_lut, meta, &mut RimSpanDst::new(cells, 0, &mut noise));
    }

    fn build_map_general_reference(
        params: &GlassMapParams,
        ext: GlassMapOpticsExt,
        lut: &[f64],
    ) -> Vec<i32> {
        let ctx = RowBuildCtx::from_params(params, lut.len(), ext);
        let rim_lut = RimLut {
            lut,
            all_finite: true,
        };
        let row_ints = usize::try_from(ctx.out_w).unwrap() * 6;
        let mut out = vec![0i32; usize::try_from(params.out_h).unwrap() * row_ints];
        for y in 0..params.out_h {
            let cells = out[usize::try_from(y).unwrap() * row_ints..][..row_ints]
                .as_chunks_mut::<6>()
                .0;
            build_row_general_reference(&ctx, rim_lut, y, cells);
        }
        out
    }

    fn sample_map_params(
        notch_off_x: i32,
        notch_w: i32,
        distort: f64,
        chroma: f64,
    ) -> GlassMapParams {
        GlassMapParams {
            out_w: 120,
            out_h: 64,
            src_w: 160,
            src_h: 96,
            margin: 12,
            notch_w,
            notch_h: 52,
            notch_off_x,
            notch_off_y: 6,
            capture_shift_x: 3,
            capture_shift_y: -2,
            out_scale: 1.5,
            top_corner_radius: 10.0,
            bottom_corner_radius: 14.0,
            edge_bend: 1.4,
            chromatic_aberration: chroma,
            distortion: distort,
            f_power: 1.6,
            refraction_a: 0.2,
            refraction_b: 0.8,
            refraction_c: 1.1,
            refraction_d: 2.5,
            refraction: 1.2,
            z_radius: 0.16,
            bevel_mode: 1,
        }
    }

    #[test]
    fn mirror_and_flat_rim_match_general_scan_bit_exact() {
        let mut lut = [0.0f64; 256];
        let lut_params = RefractionLutParams {
            f_power: 1.6,
            refraction_a: 0.2,
            refraction_b: 0.8,
            refraction_c: 1.1,
            refraction_d: 2.5,
        };
        build_refraction_lut(lut_params, &mut lut).unwrap();
        let cases = [
            (10, 100, 0.0, 0.0, 2.0, 1.4),
            (10, 99, 0.7, 0.6, 3.0, 1.4),
            (-12, 100, 0.5, 0.4, 2.5, 3.2),
            (38, 95, 0.0, 0.5, 3.0, 3.5),
            (46, 28, 0.8, 0.0, 2.0, 1.8),
        ];
        for (off_x, nw, distort, chroma, pf, bend) in cases {
            let mut p = sample_map_params(off_x, nw, distort, chroma);
            p.edge_bend = bend;
            let ext = GlassMapOpticsExt {
                power_factor: pf,
                anchor_top_center_distortion: distort > 0.0,
            };
            let mut got = vec![0i32; 120 * 64 * 6];
            build_refraction_rows_with_ext((&p, ext), &lut, (0, p.out_h), &mut got).unwrap();
            assert_eq!(got, build_map_general_reference(&p, ext, &lut));
        }
    }

    #[test]
    fn pack_sample_coord_handles_non_finite_and_edges() {
        let (idx, aux) = pack_sample_coord(SampleCoordInput {
            sx: f64::NAN,
            sy: f64::INFINITY,
            src_w: 10,
            max_x: 9,
            max_y: 9,
        });
        assert_eq!(idx, 0);
        assert_eq!(aux, 3);
    }

    #[test]
    fn refract_gather_rejects_oob_map_entries_and_bilerp_saturates() {
        let src = [10u8, 20, 30, 255];
        let mut dst = [0u8; 4];
        let oob_bilerp = [0, 7, 0, 7, 0, 7];
        let oob_exact = [4, 0, 4, 0, 4, 0];
        let cfg = RefractGatherConfig {
            src_stride: 4,
            start_pixel: 0,
            end_pixel: 1,
            adjust_color: false,
            sat_factor: 1.0,
            bright_add: 0.0,
        };
        assert!(refract_gather(&src, &mut dst, &oob_bilerp, cfg).is_err());
        assert!(refract_gather(&src, &mut dst, &oob_exact, cfg).is_err());
        assert_eq!(bilerp_channel(&src, (usize::MAX - 1, 3), 8, 2), 0);
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn squircle_lut_is_bounded_and_symmetric(power in -10.0f64..20.0, segments in 2i32..=32) {
            let n = usize::try_from(segments).unwrap();
            let mut cos_lut = vec![0.0; n];
            let mut sin_lut = vec![0.0; n];
            compute_squircle_lut(power, segments, &mut cos_lut, &mut sin_lut).unwrap();
            prop_assert!(cos_lut[0].abs() < 1e-15);
            prop_assert!(sin_lut[0].abs() < 1e-15);
            for i in 1..n {
                prop_assert!((0.0..=1.0).contains(&cos_lut[i]));
                prop_assert!((0.0..=1.0).contains(&sin_lut[i]));
                prop_assert!((cos_lut[i] - sin_lut[n - i]).abs() < 1e-12);
            }
        }
    }
}
