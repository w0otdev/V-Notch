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

const FILTERED_FOOTPRINT: i32 = -1;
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
        let n = if power_factor.is_finite() && power_factor > 0.1 {
            power_factor
        } else {
            2.0
        };
        if (n - 2.0).abs() < 0.01 {
            let length = (qx * qx + qy * qy).sqrt();
            GlassEdge {
                inside: r - length,
                inward_x: nx * qx / length,
                inward_y: ny * qy / length,
            }
        } else if (n - 3.0).abs() < 0.01 {
            let qx3 = qx * qx * qx;
            let qy3 = qy * qy * qy;
            let len_n = (qx3 + qy3).max(1e-4).cbrt();
            let dx = qx * qx;
            let dy = qy * qy;
            let d_len = (dx * dx + dy * dy).sqrt().max(1e-9);
            GlassEdge {
                inside: r - len_n,
                inward_x: nx * dx / d_len,
                inward_y: ny * dy / d_len,
            }
        } else {
            let qx_c = qx.max(1e-4);
            let qy_c = qy.max(1e-4);
            let len_n = (qx_c.powf(n) + qy_c.powf(n)).powf(1.0 / n);
            let dx = qx_c.powf(n - 1.0);
            let dy = qy_c.powf(n - 1.0);
            let d_len = (dx * dx + dy * dy).sqrt().max(1e-9);
            GlassEdge {
                inside: r - len_n,
                inward_x: nx * dx / d_len,
                inward_y: ny * dy / d_len,
            }
        }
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
fn glass_hash(ix: i32, iy: i32) -> f64 {
    let raw = ix
        .wrapping_mul(374_761_393)
        .wrapping_add(iy.wrapping_mul(668_265_263));
    let mut h = raw.cast_unsigned();
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    f64::from((h ^ (h >> 16)) & 0x00FF_FFFF) * (1.0 / 16_777_216.0)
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
fn quantize_axis_coord(coord: f64, max_bound: i32) -> (i32, i32) {
    let safe = if coord.is_finite() {
        coord.clamp(-1.0, f64::from(max_bound.max(0)) + 1.0)
    } else {
        0.0
    };
    let idx = floor_i32(safe);
    let frac = safe - f64::from(idx);
    if idx < 0 {
        (0, 0)
    } else if idx >= max_bound {
        if max_bound > 0 {
            (max_bound - 1, 256)
        } else {
            (0, 0)
        }
    } else {
        (
            idx,
            round_ties_even_nonneg((frac * 256.0).clamp(0.0, 256.0)).clamp(0, 256),
        )
    }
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

fn bilerp_channel_checked(
    src: &[u8],
    idx_aux: (usize, i32),
    stride: usize,
    chan: usize,
) -> Result<i32, VnCoreError> {
    let (idx, aux) = idx_aux;
    let step_x = if (aux & 1) != 0 { 4 } else { 0 };
    let step_y = if (aux & 2) != 0 { stride } else { 0 };
    let max_off = idx
        .checked_add(chan)
        .and_then(|b| b.checked_add(step_x))
        .and_then(|o| o.checked_add(step_y))
        .filter(|&off| off < src.len())
        .ok_or(VnCoreError::InvalidArg(
            "refract source index out of bounds",
        ))?;
    let _ = max_off;
    Ok(bilerp_channel(src, idx_aux, stride, chan))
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

    for (i, slot) in out_lut.iter_mut().enumerate() {
        #[allow(clippy::cast_precision_loss, reason = "index fits in f64 mantissa")]
        let dist_norm = (i as f64) * inv_lut_max;
        let exponent =
            (-params.refraction_d * dist_norm - params.refraction_a).clamp(-700.0, 700.0);
        let p_val = base_val.powf(exponent);
        let f_val = if p_val.is_finite() {
            1.0 - params.refraction_b * p_val
        } else {
            0.0001
        };
        let out_val = f_val.max(0.0001).powf(f_pow);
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

struct RowBuildCtx {
    out_w: i32,
    src_w: i32,
    max_x: i32,
    max_y: i32,
    margin: f64,
    shift_x: f64,
    shift_y: f64,
    half_x: f64,
    half_y: f64,
    cx: f64,
    cy: f64,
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
    power_factor: f64,
    anchor_top_center_distortion: bool,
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

    fn from_params(p: &GlassMapParams, lut_len: usize, ext: GlassMapOpticsExt) -> Self {
        let (half_x, half_y) = (f64::from(p.notch_w) * 0.5, f64::from(p.notch_h) * 0.5);
        let min_half = half_x.min(half_y).max(0.0);
        let top_r = (p.top_corner_radius * p.out_scale).clamp(0.0, min_half);
        let (rim, dome_pull, lever) = Self::rim_and_bend(p, min_half);
        #[allow(clippy::cast_precision_loss, reason = "lut_len fits in f64")]
        let lut_scale = (lut_len - 1) as f64;
        Self {
            out_w: p.out_w,
            src_w: p.src_w,
            max_x: p.src_w - 1,
            max_y: p.src_h - 1,
            margin: f64::from(p.margin),
            shift_x: f64::from(p.capture_shift_x),
            shift_y: f64::from(p.capture_shift_y),
            half_x,
            half_y,
            cx: f64::from(p.notch_off_x) + (f64::from(p.notch_w) - 1.0) * 0.5,
            cy: f64::from(p.notch_off_y) + (f64::from(p.notch_h) - 1.0) * 0.5,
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
            lut_scale,
            power_factor: if ext.power_factor.is_finite() && ext.power_factor > 0.1 {
                ext.power_factor
            } else {
                2.0
            },
            anchor_top_center_distortion: ext.anchor_top_center_distortion,
        }
    }

    fn pack(&self, sx: f64, sy: f64) -> (i32, i32) {
        pack_sample_coord(SampleCoordInput {
            sx,
            sy,
            src_w: self.src_w,
            max_x: self.max_x,
            max_y: self.max_y,
        })
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "clamped base coordinates fit in i32"
    )]
    fn build_cell(&self, lut: &[f64], pos_xy: (i32, f64, f64), cell: &mut [i32; 6]) {
        let (x, ly, row_base_y) = pos_xy;
        let lx = f64::from(x) - self.cx;
        let base_x = f64::from(x) + self.margin - self.shift_x;
        let edge = rounded_rect_edge_superellipse(
            RoundedRectQuery {
                px: lx,
                py: ly + self.lift,
                bx: self.half_x,
                by: self.half_y + self.lift,
                top_radius: self.top_r,
                bottom_radius: self.bottom_r,
            },
            self.power_factor,
        );
        if ly < -self.half_y || edge.inside <= 0.0 || edge.inside >= self.rim {
            let ix = base_x.clamp(0.0, f64::from(self.max_x)) as i32;
            let iy = row_base_y.clamp(0.0, f64::from(self.max_y)) as i32;
            let off = (iy * self.src_w + ix) * 4;
            *cell = [off, 0, off, 0, off, 0];
            return;
        }
        self.build_rim_cell(lut, (edge.inside, (lx, ly), (base_x, row_base_y)), cell);
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "pos >= 0.0 and LUT index bounded"
    )]
    fn build_rim_cell(
        &self,
        lut: &[f64],
        geom: (f64, (f64, f64), (f64, f64)),
        cell: &mut [i32; 6],
    ) {
        let (inside, local, base) = geom;
        let one_minus_dist = (1.0 - inside * self.inv_rim).max(0.0);
        let grazing = one_minus_dist * one_minus_dist;
        let depth = inside * self.inv_rim;
        let pos = depth * depth * self.lut_scale;
        let idx = (pos as usize).min(lut.len() - 2);
        let a = if lut[idx].is_finite() { lut[idx] } else { 1.0 };
        let b = if lut[idx + 1].is_finite() {
            lut[idx + 1]
        } else {
            a
        };
        #[allow(clippy::cast_precision_loss, reason = "idx < lut.len() fits in f64")]
        let ray = lerp_f64(a, b, pos - (idx as f64)) - grazing * self.dome_pull;
        let factor = ray.clamp(0.05, 1.25);
        let axis = (-local.0 * self.inv_half_x, -local.1 * self.inv_half_y);
        let travel = (1.0 - factor) * self.lever * one_minus_dist;
        let sample = self.displaced_coords(base, local, (axis, travel, grazing));
        let slope = if (ray - factor).abs() == 0.0 {
            (b - a) * self.lut_scale * (2.0 * depth) + 2.0 * one_minus_dist * self.dome_pull
        } else {
            0.0
        };
        let radial_step = 1.0 - self.lever * self.inv_rim * (1.0 - factor + one_minus_dist * slope);
        self.write_rim_cell(cell, (sample, axis), (grazing, radial_step));
    }

    fn displaced_coords(
        &self,
        base: (f64, f64),
        local: (f64, f64),
        motion: ((f64, f64), f64, f64),
    ) -> (f64, f64) {
        let (axis, travel, grazing) = motion;
        let mut sx = base.0 + axis.0 * travel;
        let mut sy = base.1 + axis.1 * travel;
        if self.distort > 0.0 {
            let noise_y = if self.anchor_top_center_distortion {
                local.1 + self.half_y
            } else {
                local.1
            };
            let nx = value_noise(local.0 * 0.055, noise_y * 0.055) * 2.0 - 1.0;
            let ny = value_noise(local.0 * 0.055 + 19.7, noise_y * 0.055 + 43.1) * 2.0 - 1.0;
            let ds = self.distort * 5.0 * grazing;
            sx += nx * ds;
            sy += ny * ds;
        }
        (sx, sy)
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "dispersion weight is in [0, 256]"
    )]
    fn write_rim_cell(
        &self,
        cell: &mut [i32; 6],
        geom: ((f64, f64), (f64, f64)),
        optics: (f64, f64),
    ) {
        let (sample, axis) = geom;
        let (grazing, radial_step) = optics;
        let ca_s = (self.u_chroma * 2.0).min(3.0) * grazing;
        if radial_step.abs() > 1.5 {
            let spread = (radial_step.abs() - 1.0) * 0.25;
            let (dx, dy) = (axis.0 * spread, axis.1 * spread);
            (cell[0], cell[1]) = self.pack(sample.0 - dx, sample.1 - dy);
            (cell[2], cell[3]) = self.pack(sample.0 + dx, sample.1 + dy);
            cell[4] = FILTERED_FOOTPRINT;
            cell[5] = round_ties_even_nonneg((256.0 * (ca_s / spread).min(1.0)).max(0.0));
        } else if ca_s <= 0.01 {
            let (s_idx, s_aux) = self.pack(sample.0, sample.1);
            *cell = [s_idx, s_aux, s_idx, s_aux, s_idx, s_aux];
        } else {
            let (ca_x, ca_y) = (axis.0 * ca_s, axis.1 * ca_s);
            (cell[0], cell[1]) = self.pack(sample.0 + ca_x, sample.1 + ca_y);
            (cell[2], cell[3]) = self.pack(sample.0, sample.1);
            (cell[4], cell[5]) = self.pack(sample.0 - ca_x, sample.1 - ca_y);
        }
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
        params,
        GlassMapOpticsExt::default(),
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
    params: &GlassMapParams,
    ext: GlassMapOpticsExt,
    lut: &[f64],
    y_range: (i32, i32),
    out_map: &mut [i32],
) -> Result<(), VnCoreError> {
    validate_map_params(params, lut.len(), out_map.len())?;
    let y0 = y_range.0.clamp(0, params.out_h);
    let y1 = y_range.1.clamp(y0, params.out_h);
    let ctx = RowBuildCtx::from_params(params, lut.len(), ext);
    let row_ints = usize::try_from(ctx.out_w).unwrap_or(0) * 6;

    for y in y0..y1 {
        let ly = f64::from(y) - ctx.cy;
        let row_base_y = f64::from(y) + ctx.margin - ctx.shift_y;
        let row_offset = usize::try_from(y).unwrap_or(0) * row_ints;
        let dst_row = &mut out_map[row_offset..row_offset + row_ints];
        for (x_usize, cell) in dst_row.as_chunks_mut::<6>().0.iter_mut().enumerate() {
            let x = i32::try_from(x_usize).unwrap_or(0);
            ctx.build_cell(lut, (x, ly, row_base_y), cell);
        }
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
        let row_ints = usize::try_from(ctx.out_w).unwrap_or(0) * 6;
        let total_ints = usize::try_from(params.out_h).unwrap_or(0) * row_ints;
        out_map[..total_ints]
            .par_chunks_mut(MAP_PAR_STRIPE_ROWS * row_ints)
            .enumerate()
            .for_each(|(stripe_idx, stripe)| {
                let y_base = stripe_idx * MAP_PAR_STRIPE_ROWS;
                for (dy, dst_row) in stripe.chunks_exact_mut(row_ints).enumerate() {
                    let y = i32::try_from(y_base + dy).unwrap_or(0);
                    let ly = f64::from(y) - ctx.cy;
                    let row_base_y = f64::from(y) + ctx.margin - ctx.shift_y;
                    for (x_u, cell) in dst_row.as_chunks_mut::<6>().0.iter_mut().enumerate() {
                        ctx.build_cell(
                            lut,
                            (i32::try_from(x_u).unwrap_or(0), ly, row_base_y),
                            cell,
                        );
                    }
                }
            });
        return Ok(());
    }
    let _ = (MAP_PAR_THRESHOLD_ROWS, MAP_PAR_STRIPE_ROWS);
    build_refraction_rows_with_ext(params, ext, lut, (0, params.out_h), out_map)
}

#[inline]
fn read_footprint(src: &[u8], m: &[i32; 6], stride: usize) -> Result<[i32; 3], VnCoreError> {
    let idx0 = usize::try_from(m[0]).map_err(|_| VnCoreError::InvalidArg("negative map index"))?;
    let idx1 = usize::try_from(m[2]).map_err(|_| VnCoreError::InvalidArg("negative map index"))?;
    let chroma = m[5];
    let weights = [128 + chroma / 2, 128, 128 - 58 * chroma / 256];
    let mut colors = [0i32; 3];
    for ch in 0..3 {
        let outer = bilerp_channel_checked(src, (idx0, m[1]), stride, ch)?;
        let inner = bilerp_channel_checked(src, (idx1, m[3]), stride, ch)?;
        colors[ch] = (outer * (256 - weights[ch]) + inner * weights[ch] + 128) >> 8;
    }
    Ok(colors)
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
    let step_x = if (aux_b & 1) != 0 { 4 } else { 0 };
    let step_y = if (aux_b & 2) != 0 { stride } else { 0 };
    let max_end = b_u
        .checked_add(step_x)
        .and_then(|o| o.checked_add(step_y))
        .and_then(|o| o.checked_add(3))
        .filter(|&end| end <= src.len())
        .ok_or(VnCoreError::InvalidArg(
            "refract source index out of bounds",
        ))?;
    let _ = max_end;
    let wx = (aux_b >> 2) & 0x1FF;
    let wy = (aux_b >> 12) & 0x1FF;
    let inv_w = (256 - wx, 256 - wy);
    let mut out = [0i32; 3];
    for ch in 0..3 {
        let p00 = i32::from(src[b_u + ch]);
        let p10 = i32::from(src[b_u + step_x + ch]);
        let p01 = i32::from(src[b_u + step_y + ch]);
        let p11 = i32::from(src[b_u + step_x + step_y + ch]);
        out[ch] = ((p00 * inv_w.0 + p10 * wx) * inv_w.1 + (p01 * inv_w.0 + p11 * wx) * wy) >> 16;
    }
    Ok(out)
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
    for (cell, out_px) in cells.iter().zip(pixels.iter_mut()) {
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
        out_pow_cos[i] = angle.cos().powf(exp_val);
        out_pow_sin[i] = angle.sin().powf(exp_val);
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
