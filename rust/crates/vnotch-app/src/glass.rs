//! Liquid Glass capture geometry and optics shared with the WPF controller.
use crate::Result;
use crate::motion::Frame;
use parking_lot::Mutex;
use std::sync::Arc;
use vnotch_core::glass::{
    GlassMapOpticsExt, GlassMapParams, HorizontalBlurRegion, RefractGatherConfig,
    RefractionLutParams, SamplingMarginParams, VerticalBlurRegion, build_refraction_lut,
    build_refraction_rows_parallel_with_ext, clamp_capture_origin, compute_rim_width,
    compute_sampling_margin, gaussian_box_radii,
};
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_core::settings::LiquidGlassConfig;
use vnotch_rust::simd::glass::{
    box_blur_horizontal_parallel_fast, box_blur_vertical_parallel_fast,
    refract_gather_parallel_fast, swizzle_bgra_rgba_in_place_fast, swizzle_bgra_to_rgba_fast,
};

type Rect = (i32, i32, i32, i32);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    pub source: Rect,
    pub map: GlassMapParams,
    extent: (f64, f64),
    origin: (f64, f64),
    bleed: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub scale: f64,
    pub center: (i32, i32),
    pub desktop: Rect,
    pub island: bool,
}

struct Region {
    source: Rect,
    shift: (i32, i32),
    size: (i32, i32),
    margin: i32,
    overscan: i32,
}

pub fn expansion(frame: &Frame, view: &crate::motion::MainView) -> f64 {
    if view.reduced() {
        return 0.0;
    }
    let collapsed = Frame::initial_bounds(view.island, &view.settings).1;
    ((frame.height - collapsed) / 160.0).clamp(0.0, 1.0)
}

impl Placement {
    fn output_size(size: (i32, i32), overscan: i32) -> Result<(i32, i32)> {
        let (w, h) = size;
        let width = w.checked_add(2 * overscan).ok_or("glass width overflow")?;
        let height = h.checked_add(overscan).ok_or("glass height overflow")?;
        Ok((width, height))
    }

    fn island_t(self, frame: &Frame) -> f64 {
        frame
            .island_morph
            .unwrap_or_else(|| f64::from(self.island))
            .clamp(0.0, 1.0)
    }

    fn origin(self, frame: &Frame) -> (f64, f64) {
        let inset = 8.0 * self.scale * self.island_t(frame);
        (
            f64::from(self.center.0) - frame.width * self.scale * 0.5,
            f64::from(self.center.1) + inset,
        )
    }

    fn lens_size(self, frame: &Frame) -> Result<(i32, i32)> {
        let extent = (frame.width * self.scale, frame.height * self.scale);
        if !valid_extent(extent) || !frame.radius.is_finite() {
            return Err("invalid glass lens dimensions".into());
        }
        Ok((
            round_to_i32_ties_even(extent.0).max(8),
            round_to_i32_ties_even(extent.1).max(8),
        ))
    }

    fn padding(self, config: &LiquidGlassConfig, short_side: i32) -> (i32, i32) {
        let required = sampling_margin(config, self.scale, short_side);
        if config.use_gpu_refraction {
            (0, (required + 32).clamp(32, 160))
        } else {
            (
                round_to_i32_ties_even(80.0 * self.scale).clamp(64, 150),
                required,
            )
        }
    }

    fn region(
        self,
        frame: &Frame,
        config: &LiquidGlassConfig,
        origin: (f64, f64),
    ) -> Result<Region> {
        let (left, top, width, height) = self.desktop;
        if !self.scale.is_finite() || self.scale <= 0.0 || width <= 0 || height <= 0 {
            return Err("invalid glass capture geometry".into());
        }
        let (notch_w, notch_h) = self.lens_size(frame)?;
        let (overscan, margin) = self.padding(config, notch_w.min(notch_h));
        let (out_w, out_h) = Self::output_size((notch_w, notch_h), overscan)?;
        let requested_x = capture_start(origin.0, overscan + margin)?;
        let requested_y = capture_start(origin.1, margin)?;
        let (x, src_w, dx) =
            capture_axis(requested_x, out_w.saturating_add(2 * margin), left, width)?;
        let (y, src_h, dy) =
            capture_axis(requested_y, out_h.saturating_add(2 * margin), top, height)?;
        Ok(Region {
            source: (x, y, src_w, src_h),
            shift: (dx, dy),
            size: (notch_w, notch_h),
            margin,
            overscan,
        })
    }
}

// GetGlassCaptureRegion rounds the screen coordinate away from zero at ties.
fn capture_start(origin: f64, padding: i32) -> Result<i32> {
    let snapped = origin.round();
    if !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&snapped) {
        return Err("invalid glass capture origin".into());
    }
    round_to_i32_ties_even(snapped)
        .checked_sub(padding)
        .ok_or_else(|| "glass origin overflow".into())
}

// The WPF controller also limits the physical region to 4096px per axis.
fn valid_extent((width, height): (f64, f64)) -> bool {
    width > 0.0 && width <= 4096.0 && height > 0.0 && height <= 4096.0
}

fn blur_sigma(amount: f64, scale: f64) -> f64 {
    (28.0 * amount.clamp(0.0, 1.0).powi(2) * scale.clamp(0.5, 4.0)).min(60.0)
}

fn capture_axis(requested: i32, extent: i32, origin: i32, length: i32) -> Result<(i32, i32, i32)> {
    let size = extent.min(length);
    let position = clamp_capture_origin(requested, size, origin, length);
    position
        .checked_add(size)
        .ok_or("glass capture edge overflow")?;
    let shift = position
        .checked_sub(requested)
        .ok_or("glass capture shift overflow")?;
    Ok((position, size, shift))
}

fn sampling_margin(config: &LiquidGlassConfig, scale: f64, short_side: i32) -> i32 {
    compute_sampling_margin(SamplingMarginParams {
        rim_width: compute_rim_width(config.z_radius, scale, f64::from(short_side) * 0.5),
        refraction: config.refraction,
        chroma: config.chromatic_aberration,
        distortion: config.distortion,
        bevel_mode: config.bevel_mode,
        edge_bend: config.edge_bend,
    })
}

fn refraction_b(config: &LiquidGlassConfig) -> f64 {
    let strength = if config.refraction > 1e-4 {
        0.15 + 1.15 * config.refraction.clamp(0.0, 3.0)
    } else {
        0.0
    };
    config.refraction_b * strength
}

impl Region {
    fn map(
        &self,
        frame: &Frame,
        config: &LiquidGlassConfig,
        placement: Placement,
    ) -> GlassMapParams {
        let (notch_w, notch_h) = self.size;
        let (_, _, src_w, src_h) = self.source;
        let radius = if config.use_gpu_refraction {
            frame.radius
        } else {
            (frame.radius * 2.0).round_ties_even() * 0.5
        };
        GlassMapParams {
            out_w: notch_w + 2 * self.overscan,
            out_h: notch_h + self.overscan,
            src_w,
            src_h,
            margin: self.margin,
            notch_w,
            notch_h,
            notch_off_x: self.overscan,
            notch_off_y: 0,
            capture_shift_x: self.shift.0,
            capture_shift_y: self.shift.1,
            out_scale: placement.scale,
            top_corner_radius: radius * placement.island_t(frame),
            bottom_corner_radius: radius,
            edge_bend: config.edge_bend,
            chromatic_aberration: config.chromatic_aberration,
            distortion: config.distortion,
            f_power: config.f_power,
            refraction_a: config.refraction_a,
            refraction_b: refraction_b(config),
            refraction_c: config.refraction_c,
            refraction_d: (config.refraction_d * (0.25 / config.z_radius.clamp(0.04, 1.0)))
                .clamp(1.2, 24.0),
            refraction: config.refraction,
            z_radius: config.z_radius,
            bevel_mode: config.bevel_mode,
        }
    }
}

impl Plan {
    pub fn new(frame: &Frame, config: &LiquidGlassConfig, placement: Placement) -> Result<Self> {
        Self::at_origin(frame, config, placement, placement.origin(frame))
    }

    pub fn at_origin(
        frame: &Frame,
        config: &LiquidGlassConfig,
        placement: Placement,
        origin: (f64, f64),
    ) -> Result<Self> {
        let region = placement.region(frame, config, origin)?;
        // The GPU shader places its edge band inside the captured surface.
        let bleed = if config.use_gpu_refraction && frame.morphing {
            let extra_x = region.source.2 - region.size.0;
            let extra_y = region.source.3 - region.size.1;
            region.margin.min(64).min(extra_x.min(extra_y) / 2).max(0)
        } else {
            0
        };
        let plan = Self {
            source: region.source,
            origin,
            bleed,
            map: region.map(frame, config, placement),
            extent: (
                frame.width * placement.scale,
                frame.height * placement.scale,
            ),
        };
        plan.source_pixels()?;
        Ok(plan)
    }

    // A resize moves the left edge, while the monitor anchor stays fixed.
    fn same_viewport(&self, next: &Self) -> bool {
        let center = |p: &Self| p.origin.0 + p.extent.0 * 0.5;
        self.map.out_scale.to_bits() == next.map.out_scale.to_bits()
            && (center(self) - center(next)).abs() <= 96.0
            && (self.origin.1 - next.origin.1).abs() <= 96.0
    }

    // LiquidGlassController.AlignPresentedFrame anchors the bitmap to the
    // desktop, then fits only the portion that would expose an empty edge.
    fn presented_spans(&self, live: &Self) -> [Span; 2] {
        // WPF adds frame.X/Y to the float32 c4/c5 registers before
        // subtracting the live double coordinate. Half-pixel ties depend on it.
        let drift = |start: i32, origin: f64, current: f64| {
            let base = f64::from(start);
            let position = gpu::scalar(base) + gpu::scalar(origin - base);
            (f64::from(position) - current).round_ties_even()
        };
        let (x, y, w, h) = self.source;
        let drift_x = drift(x, self.origin.0, live.origin.0);
        let drift_y = drift(y, self.origin.1, live.origin.1);
        let (dx, dy) = if drift_x.abs() <= 96.0 && drift_y.abs() <= 96.0 {
            (drift_x, drift_y)
        } else {
            (0.0, 0.0)
        };
        // D3DImage dimensions include the capture margin even at rest.
        let bleed = f64::from(self.bleed);
        let width = f64::from(w).min(f64::from(gpu::scalar(self.extent.0)) + 2.0 * bleed);
        let height = f64::from(h).min(f64::from(gpu::scalar(self.extent.1)) + 2.0 * bleed);
        let (live_w, live_h) = live.extent;
        let inset = if self.bleed == 0 && (live_w > width + 1.0 || live_h > height + 1.0) {
            let radius = self
                .map
                .bottom_corner_radius
                .max(self.map.top_corner_radius);
            (radius * self.map.out_scale + 1.0).clamp(0.0, ((width - 1.0) * 0.5).max(0.0))
        } else {
            0.0
        };
        [
            Span::fit(dx - bleed, live_w, width, inset),
            Span::fit(dy - bleed, live_h, height, 0.0),
        ]
    }

    fn output_size(&self) -> (i32, i32) {
        (
            self.map.notch_w + 2 * self.bleed,
            self.map.notch_h + 2 * self.bleed,
        )
    }

    pub fn source_pixels(&self) -> Result<usize> {
        let pixels = i64::from(self.map.src_w) * i64::from(self.map.src_h);
        if !(1..=i64::from(i32::MAX / 4)).contains(&pixels) {
            return Err("glass source outside pixel offset range".into());
        }
        Ok(usize::try_from(pixels)?)
    }

    // Keep the full blur footprint but translate the map into the visible crop.
    // The kernel uses local coordinates for distortion and source coordinates for sampling.
    fn visible_map(&self) -> GlassMapParams {
        let mut map = self.map;
        map.out_w = map.notch_w;
        map.out_h = map.notch_h;
        map.capture_shift_x = map.capture_shift_x.saturating_sub(map.notch_off_x);
        map.notch_off_x = 0;
        map
    }
}

pub(crate) const BUFFER_SHRINK_FLOOR_BYTES: usize = 128 * 1024;
const BUFFER_POOL_MAX_SLOTS: usize = 2;
const COLUMNS_SHRINK_FLOOR_LEN: usize = 512;
const PARALLEL_PRESENTED_MIN_HEIGHT: u32 = 64;
const PARALLEL_PRESENTED_MIN_PIXELS: usize = 48_000;

pub(crate) const fn is_capacity_oversized<T>(
    capacity: usize,
    needed_elems: usize,
    floor_bytes: usize,
) -> bool {
    let elem_size = std::mem::size_of::<T>();
    let elem_size = if elem_size == 0 { 1 } else { elem_size };
    let floor_elems = floor_bytes.div_ceil(elem_size);
    let target = if needed_elems > floor_elems {
        needed_elems
    } else {
        floor_elems
    };
    capacity > target.saturating_mul(4)
}

pub(crate) fn trim_oversized_vec<T>(buf: &mut Vec<T>, floor_bytes: usize) {
    let elem_size = std::mem::size_of::<T>().max(1);
    let floor_elems = floor_bytes.div_ceil(elem_size);
    let target = buf.len().max(floor_elems);
    if buf.capacity() > target.saturating_mul(4) {
        buf.shrink_to(target.saturating_mul(2));
    }
}

pub(crate) fn trim_oversized_vec_tight<T>(buf: &mut Vec<T>, floor_bytes: usize) {
    let elem_size = std::mem::size_of::<T>().max(1);
    let floor_elems = floor_bytes.div_ceil(elem_size);
    let target = buf.len().max(floor_elems);
    if buf.capacity() > target.saturating_mul(4) {
        buf.shrink_to(target);
    }
}

#[derive(Default)]
struct PlatePoolInner {
    pixels: Vec<Vec<u8>>,
    columns: Vec<Vec<(u32, u32, u32)>>,
}

/// Bounded 2-slot buffer recycle pool shared between `Plate` replacement/drop and `worker::Pipeline`.
#[derive(Default)]
pub(crate) struct PlateBufferPool {
    inner: Mutex<PlatePoolInner>,
}

impl PlateBufferPool {
    pub(crate) fn take_pixels(&self, needed: usize) -> Vec<u8> {
        let reused = {
            let mut inner = self.inner.lock();
            best_fit_slot(&inner.pixels, needed).map(|idx| inner.pixels.swap_remove(idx))
        };
        let Some(mut buf) = reused else {
            return vec![0; needed];
        };
        buf.resize(needed, 0);
        trim_oversized_vec(&mut buf, BUFFER_SHRINK_FLOOR_BYTES);
        buf
    }

    pub(crate) fn recycle_pixels(&self, buf: Vec<u8>) {
        if buf.capacity() == 0 {
            return;
        }
        let mut inner = self.inner.lock();
        if inner.pixels.len() < BUFFER_POOL_MAX_SLOTS {
            inner.pixels.push(buf);
        } else {
            drop(inner);
            drop(buf);
        }
    }

    pub(crate) fn take_columns(&self) -> Vec<(u32, u32, u32)> {
        let mut cols = self.inner.lock().columns.pop().unwrap_or_default();
        cols.clear();
        cols
    }

    pub(crate) fn recycle_columns(&self, mut cols: Vec<(u32, u32, u32)>) {
        if cols.capacity() == 0 {
            return;
        }
        cols.clear();
        if cols.capacity() > COLUMNS_SHRINK_FLOOR_LEN.saturating_mul(4) {
            cols.shrink_to(COLUMNS_SHRINK_FLOOR_LEN.saturating_mul(2));
        }
        let mut inner = self.inner.lock();
        if inner.columns.len() < BUFFER_POOL_MAX_SLOTS {
            inner.columns.push(cols);
        } else {
            drop(inner);
            drop(cols);
        }
    }

    pub(crate) fn has_oversized_buffers(&self, needed_pixel_bytes: usize) -> bool {
        let inner = self.inner.lock();
        inner.pixels.iter().any(|buf| {
            is_capacity_oversized::<u8>(
                buf.capacity(),
                needed_pixel_bytes,
                BUFFER_SHRINK_FLOOR_BYTES,
            )
        }) || inner
            .columns
            .iter()
            .any(|cols| cols.capacity() > COLUMNS_SHRINK_FLOOR_LEN.saturating_mul(4))
    }

    pub(crate) fn shrink_oversized(&self, needed_pixel_bytes: usize) {
        let floor = needed_pixel_bytes.max(BUFFER_SHRINK_FLOOR_BYTES);
        let mut inner = self.inner.lock();
        for buf in &mut inner.pixels {
            if buf.capacity() > floor.saturating_mul(4) {
                buf.truncate(needed_pixel_bytes);
                buf.shrink_to(floor);
            }
        }
        for cols in &mut inner.columns {
            if cols.capacity() > COLUMNS_SHRINK_FLOOR_LEN.saturating_mul(4) {
                cols.clear();
                cols.shrink_to(COLUMNS_SHRINK_FLOOR_LEN);
            }
        }
    }

    pub(crate) fn clear(&self) {
        let (pixels, columns) = {
            let mut inner = self.inner.lock();
            (
                std::mem::take(&mut inner.pixels),
                std::mem::take(&mut inner.columns),
            )
        };
        drop(pixels);
        drop(columns);
    }

    #[cfg(test)]
    fn slot_counts(&self) -> (usize, usize) {
        let inner = self.inner.lock();
        (inner.pixels.len(), inner.columns.len())
    }
}

fn best_fit_slot(slots: &[Vec<u8>], needed: usize) -> Option<usize> {
    if slots.is_empty() {
        return None;
    }
    let fit = slots
        .iter()
        .enumerate()
        .filter(|(_, buf)| buf.capacity() >= needed)
        .min_by_key(|(_, buf)| buf.capacity())
        .map(|(idx, _)| idx);
    fit.or_else(|| {
        slots
            .iter()
            .enumerate()
            .max_by_key(|(_, buf)| buf.capacity())
            .map(|(idx, _)| idx)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SampleBounds {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

struct AnalyticOptics {
    half_x: f64,
    half_y: f64,
    cx: f64,
    cy: f64,
    rim: f64,
    dome_pull: f64,
    lever: f64,
    ca_max: f64,
    ds_max: f64,
}

impl AnalyticOptics {
    fn from_map(map: &GlassMapParams) -> Self {
        let (half_x, half_y) = (f64::from(map.notch_w) * 0.5, f64::from(map.notch_h) * 0.5);
        let min_half = half_x.min(half_y).max(0.0);
        let refract = map.refraction.clamp(0.0, 3.0);
        let rim = min_half.min((map.z_radius.clamp(0.02, 0.95) * 100.0 * map.out_scale).max(3.0));
        let bevel = if map.bevel_mode >= 1 { 0.22 } else { 0.0 };
        let bend_gain = if refract > 1e-4 {
            0.20 + 1.15 * refract
        } else {
            0.0
        };
        Self {
            half_x,
            half_y,
            cx: f64::from(map.notch_off_x) + (f64::from(map.notch_w) - 1.0) * 0.5,
            cy: f64::from(map.notch_off_y) + (f64::from(map.notch_h) - 1.0) * 0.5,
            rim,
            dome_pull: (0.18 + bevel) * refract.min(1.8),
            lever: rim * 1.5 * map.edge_bend.max(0.0) * bend_gain,
            ca_max: (map.chromatic_aberration.clamp(0.0, 2.0) * 2.0).min(3.0),
            ds_max: map.distortion.clamp(0.0, 2.0) * 5.0,
        }
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "512-entry LUT length fits losslessly in f64"
    )]
    fn interval_pads(&self, lut: &[f64]) -> (f64, f64) {
        let (mut f_min, mut f_max) = (f64::INFINITY, f64::NEG_INFINITY);
        let mut max_step = 0.0_f64;
        for (idx, &val) in lut.iter().enumerate() {
            f_min = f_min.min(val);
            f_max = f_max.max(val);
            if idx > 0 {
                max_step = max_step.max((val - lut[idx - 1]).abs());
            }
        }
        let factor_min = (f_min - self.dome_pull).clamp(0.05, 1.25);
        let factor_max = f_max.clamp(0.05, 1.25);
        let travel_min = (1.0 - factor_max).min(0.0) * self.lever;
        let travel_max = (1.0 - factor_min).max(0.0) * self.lever;
        let lut_scale = (lut.len() - 1) as f64;
        let max_slope = max_step * lut_scale * 2.0 + 2.0 * self.dome_pull;
        let delta_mag = (1.0 - factor_min).abs().max((1.0 - factor_max).abs());
        let max_radial = 1.0 + self.lever / self.rim.max(1.0) * (delta_mag + max_slope);
        let spread_max = if max_radial > 1.5 {
            (max_radial - 1.0) * 0.25
        } else {
            0.0
        };
        let radial_pad = self.ca_max.max(spread_max);
        let (s_min, s_max) = (travel_min - radial_pad, travel_max + radial_pad);
        let axis_pad = |half: f64| {
            let h = half.max(0.5);
            ((h - s_min).abs().max((h - s_max).abs()) - h).max(0.0) + self.ds_max
        };
        (axis_pad(self.half_x), axis_pad(self.half_y))
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Clamped source coordinates fit strictly in 0..=src_w/src_h"
)]
fn analytic_sample_bounds(map: &GlassMapParams, lut: &[f64]) -> Option<SampleBounds> {
    if map.out_w <= 0 || map.out_h <= 0 || map.src_w <= 0 || map.src_h <= 0 || lut.len() < 2 {
        return None;
    }
    let optics = AnalyticOptics::from_map(map);
    let (pad_x, pad_y) = optics.interval_pads(lut);
    let base_x = f64::from(map.margin) - f64::from(map.capture_shift_x);
    let base_y = f64::from(map.margin) - f64::from(map.capture_shift_y);
    let visible = map.notch_w > 0 && map.notch_h > 0;
    let (left_min, right_max, top_min, bot_max) = if visible {
        (
            0.0_f64.min(optics.cx - optics.half_x - pad_x),
            f64::from(map.out_w - 1).max(optics.cx + optics.half_x + pad_x),
            0.0_f64.min(optics.cy - optics.half_y - pad_y),
            f64::from(map.out_h - 1).max(optics.cy + optics.half_y + pad_y),
        )
    } else {
        (0.0, f64::from(map.out_w - 1), 0.0, f64::from(map.out_h - 1))
    };
    let x0 = ((base_x + left_min - 1e-6).floor() as i32).clamp(0, map.src_w - 1);
    let y0 = ((base_y + top_min - 1e-6).floor() as i32).clamp(0, map.src_h - 1);
    let x1 = ((base_x + right_max + 1e-6).floor() as i32 + 2).clamp(x0 + 1, map.src_w);
    let y1 = ((base_y + bot_max + 1e-6).floor() as i32 + 2).clamp(y0 + 1, map.src_h);
    Some(SampleBounds { x0, y0, x1, y1 })
}

fn collect_active_radii((w, h): (i32, i32), sigma: f64) -> Result<([i32; 3], usize, i32)> {
    let mut raw = [0; 3];
    gaussian_box_radii(sigma, 3, &mut raw)?;
    let max_r = (w.min(h) / 2).max(0);
    let mut active = [0; 3];
    let mut count = 0;
    let mut total = 0;
    for r in raw {
        let clamped = r.clamp(0, max_r);
        if clamped > 0 {
            active[count] = clamped;
            count += 1;
            total += clamped;
        }
    }
    Ok((active, count, total))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BlurCrop {
    bx0: i32,
    by0: i32,
    crop_w: i32,
    crop_h: i32,
    bounds: SampleBounds,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct LensKey {
    map: GlassMapParams,
    power_factor: f64,
    total_r: i32,
}

#[derive(Clone, Copy)]
enum GatherSource {
    Raw,
    Pixels,
    BlurCrop(i32),
}

fn build_map_lut(map: &GlassMapParams) -> Result<[f64; 512]> {
    let mut lut = [0.0; 512];
    build_refraction_lut(
        RefractionLutParams {
            f_power: map.f_power,
            refraction_a: map.refraction_a,
            refraction_b: map.refraction_b,
            refraction_c: map.refraction_c,
            refraction_d: map.refraction_d,
        },
        &mut lut,
    )?;
    Ok(lut)
}

fn compute_blur_crop(
    map: &GlassMapParams,
    bounds: Option<SampleBounds>,
    total_r: i32,
) -> Option<BlurCrop> {
    let b = (total_r > 0).then_some(bounds).flatten()?;
    let (bx0, bx1) = ((b.x0 - total_r).max(0), (b.x1 + total_r).min(map.src_w));
    let (by0, by1) = ((b.y0 - total_r).max(0), (b.y1 + total_r).min(map.src_h));
    let (crop_w, crop_h) = (bx1 - bx0, by1 - by0);
    (crop_w + 64 <= map.src_w).then_some(BlurCrop {
        bx0,
        by0,
        crop_w,
        crop_h,
        bounds: b,
    })
}

fn effective_crop_map(map: GlassMapParams, crop: Option<BlurCrop>) -> GlassMapParams {
    crop.map_or(map, |c| GlassMapParams {
        src_w: c.crop_w,
        src_h: c.crop_h,
        capture_shift_x: map.capture_shift_x.saturating_add(c.bx0),
        capture_shift_y: map.capture_shift_y.saturating_add(c.by0),
        ..map
    })
}

fn pack_blur_crop(src: &[u8], dst: &mut Vec<u8>, src_w: i32, crop: BlurCrop) -> Result<()> {
    use rayon::prelude::*;
    let (bx0, by0) = (usize::try_from(crop.bx0)?, usize::try_from(crop.by0)?);
    let (crop_w, crop_h) = (usize::try_from(crop.crop_w)?, usize::try_from(crop.crop_h)?);
    let row_bytes = crop_w * 4;
    let src_stride = usize::try_from(src_w)? * 4;
    dst.resize(crop_h * row_bytes, 0);
    let copy_rows = |y_base: usize, chunk: &mut [u8]| {
        for (dy, dst_row) in chunk.chunks_exact_mut(row_bytes).enumerate() {
            let src_off = (by0 + y_base + dy) * src_stride + bx0 * 4;
            dst_row.copy_from_slice(&src[src_off..src_off + row_bytes]);
        }
    };
    if crop_h >= 64 {
        dst.par_chunks_mut(16 * row_bytes)
            .enumerate()
            .for_each(|(stripe, chunk)| copy_rows(stripe * 16, chunk));
    } else {
        copy_rows(0, dst);
    }
    Ok(())
}

#[derive(Default)]
pub struct CpuLens {
    geometry: Option<LensKey>,
    sample_bounds: Option<SampleBounds>,
    crop: Option<BlurCrop>,
    map: Vec<i32>,
    pixels: Vec<u8>,
    scratch: Vec<u8>,
    blur_crop: Vec<u8>,
    output: Vec<u8>,
}

impl CpuLens {
    #[cfg(test)]
    fn prepare_map(&mut self, map: GlassMapParams, power_factor: f64) -> Result<()> {
        self.prepare_map_with_blur(map, power_factor, 0)
    }

    fn prepare_map_with_blur(
        &mut self,
        map: GlassMapParams,
        power_factor: f64,
        total_r: i32,
    ) -> Result<()> {
        let key = LensKey {
            map,
            power_factor,
            total_r,
        };
        if self.geometry == Some(key) {
            return Ok(());
        }
        let lut = build_map_lut(&map)?;
        let bounds = analytic_sample_bounds(&map, &lut);
        let crop = compute_blur_crop(&map, bounds, total_r);
        let effective = effective_crop_map(map, crop);
        let count = map
            .out_w
            .checked_mul(map.out_h)
            .and_then(|n| n.checked_mul(6))
            .ok_or("glass map size overflow")?;
        self.geometry = None;
        self.sample_bounds = None;
        self.crop = None;
        self.map.resize(usize::try_from(count)?, 0);
        let optics = GlassMapOpticsExt {
            power_factor,
            anchor_top_center_distortion: true,
        };
        vnotch_rust::sys::runtime::with_glass_pool(|| {
            build_refraction_rows_parallel_with_ext(&effective, optics, &lut, &mut self.map)
        })?;
        self.sample_bounds = bounds;
        self.crop = crop;
        self.geometry = Some(key);
        Ok(())
    }

    fn blur_one_pass(
        &mut self,
        (w, sub_h, radius): (i32, i32, i32),
        (sub_y0, vx0, vx1): (i32, i32, i32),
        source: Option<&[u8]>,
    ) -> Result<()> {
        let row_bytes = usize::try_from(w)? * 4;
        let start = usize::try_from(sub_y0)? * row_bytes;
        let sub_bytes = usize::try_from(sub_h)? * row_bytes;
        let input: &[u8] = match source {
            Some(src) => &src[start..start + sub_bytes],
            None => &self.pixels[start..start + sub_bytes],
        };
        let h_reg = HorizontalBlurRegion {
            w,
            radius,
            y0: 0,
            y1: sub_h,
        };
        box_blur_horizontal_parallel_fast(input, &mut self.scratch[..sub_bytes], h_reg)?;
        let v_reg = VerticalBlurRegion {
            w,
            h: sub_h,
            radius,
            x0: vx0,
            x1: vx1,
        };
        box_blur_vertical_parallel_fast(
            &self.scratch[..sub_bytes],
            &mut self.pixels[start..start + sub_bytes],
            v_reg,
        )?;
        Ok(())
    }

    fn blur_crop_pass(
        &mut self,
        (crop_w, sub_h, radius): (i32, i32, i32),
        (sub_y0, vx0, vx1): (i32, i32, i32),
    ) -> Result<()> {
        let row_bytes = usize::try_from(crop_w)? * 4;
        let start = usize::try_from(sub_y0)? * row_bytes;
        let sub_bytes = usize::try_from(sub_h)? * row_bytes;
        let h_reg = HorizontalBlurRegion {
            w: crop_w,
            radius,
            y0: 0,
            y1: sub_h,
        };
        let sub_crop = &self.blur_crop[start..start + sub_bytes];
        box_blur_horizontal_parallel_fast(sub_crop, &mut self.scratch[..sub_bytes], h_reg)?;
        let v_reg = VerticalBlurRegion {
            w: crop_w,
            h: sub_h,
            radius,
            x0: vx0,
            x1: vx1,
        };
        box_blur_vertical_parallel_fast(
            &self.scratch[..sub_bytes],
            &mut self.blur_crop[start..start + sub_bytes],
            v_reg,
        )?;
        Ok(())
    }

    fn blur_cropped_2d(
        &mut self,
        src_w: i32,
        (crop, source): (BlurCrop, &[u8]),
        (active, total_r): (&[i32], i32),
    ) -> Result<()> {
        self.pixels.clear();
        pack_blur_crop(source, &mut self.blur_crop, src_w, crop)?;
        self.scratch.resize(self.blur_crop.len(), 0);
        let mut rem = total_r;
        for &radius in active {
            let sub_y0 = (crop.bounds.y0 - rem - crop.by0).max(0);
            let sub_y1 = (crop.bounds.y1 + rem - crop.by0).min(crop.crop_h);
            rem -= radius;
            let vx0 = (crop.bounds.x0 - rem - crop.bx0).max(0);
            let vx1 = (crop.bounds.x1 + rem - crop.bx0).min(crop.crop_w);
            self.blur_crop_pass((crop.crop_w, sub_y1 - sub_y0, radius), (sub_y0, vx0, vx1))?;
        }
        Ok(())
    }

    fn blur_cropped_rows(
        &mut self,
        (w, h): (i32, i32),
        (bounds, source): (SampleBounds, &[u8]),
        (active, total_r): (&[i32], i32),
    ) -> Result<()> {
        self.blur_crop.clear();
        self.pixels.resize(source.len(), 0);
        let init_h = (bounds.y1 + total_r).min(h) - (bounds.y0 - total_r).max(0);
        self.scratch
            .resize(usize::try_from(init_h)? * usize::try_from(w)? * 4, 0);
        let mut rem = total_r;
        for (idx, &radius) in active.iter().enumerate() {
            let sub_y0 = (bounds.y0 - rem).max(0);
            let sub_y1 = (bounds.y1 + rem).min(h);
            rem -= radius;
            let vx0 = (bounds.x0 - rem).max(0);
            let vx1 = (bounds.x1 + rem).min(w);
            self.blur_one_pass(
                (w, sub_y1 - sub_y0, radius),
                (sub_y0, vx0, vx1),
                (idx == 0).then_some(source),
            )?;
        }
        Ok(())
    }

    fn blur_from(
        &mut self,
        map: &GlassMapParams,
        (active, total_r): (&[i32], i32),
        source: &[u8],
    ) -> Result<GatherSource> {
        if active.is_empty() {
            return Ok(GatherSource::Raw);
        }
        if let Some(crop) = self.crop {
            self.blur_cropped_2d(map.src_w, (crop, source), (active, total_r))?;
            return Ok(GatherSource::BlurCrop(crop.crop_w));
        }
        let (w, h) = (map.src_w, map.src_h);
        let bounds = self.sample_bounds.unwrap_or(SampleBounds {
            x0: 0,
            y0: 0,
            x1: w,
            y1: h,
        });
        self.blur_cropped_rows((w, h), (bounds, source), (active, total_r))?;
        Ok(GatherSource::Pixels)
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "Gather uses the same float color parameters as the WPF bridge"
    )]
    fn render_bgra_inner(
        &mut self,
        map: GlassMapParams,
        config: &LiquidGlassConfig,
        source_bytes: &[u8],
    ) -> Result<()> {
        let (w, h) = (map.src_w, map.src_h);
        let sigma = blur_sigma(config.blur_amount, map.out_scale);
        let (active, count, total_r) = collect_active_radii((w, h), sigma)?;
        self.prepare_map_with_blur(map, config.power_factor, total_r)?;
        let gather_mode = self.blur_from(&map, (&active[..count], total_r), source_bytes)?;
        let (gather_src, src_w) = match gather_mode {
            GatherSource::Raw => {
                self.pixels.clear();
                self.scratch.clear();
                self.blur_crop.clear();
                (source_bytes, w)
            }
            GatherSource::Pixels => (self.pixels.as_slice(), w),
            GatherSource::BlurCrop(crop_w) => (self.blur_crop.as_slice(), crop_w),
        };
        let px_count = map.out_w * map.out_h;
        self.output.resize(usize::try_from(px_count)? * 4, 0);
        refract_gather_parallel_fast(
            gather_src,
            &mut self.output,
            &self.map,
            RefractGatherConfig {
                src_stride: src_w * 4,
                start_pixel: 0,
                end_pixel: px_count,
                adjust_color: config.saturation.abs() > 1e-3 || config.brightness.abs() > 1e-3,
                sat_factor: (1.0 + config.saturation) as f32,
                bright_add: (config.brightness * 255.0) as f32,
            },
        )?;
        Ok(())
    }

    pub(crate) fn render_bgra(
        &mut self,
        plan: &Plan,
        config: &LiquidGlassConfig,
        source: &[u32],
    ) -> Result<&[u8]> {
        if source.len() != plan.source_pixels()? {
            return Err("glass input length does not match the capture region".into());
        }
        let map = plan.visible_map();
        let source_bytes = gpu::source_as_le_bytes(source);
        vnotch_rust::sys::runtime::with_glass_pool(|| {
            self.render_bgra_inner(map, config, source_bytes)
                .map_err(|e| e.to_string())
        })?;
        Ok(&self.output)
    }

    pub(crate) fn has_oversized_buffers(&self) -> bool {
        is_capacity_oversized::<i32>(
            self.map.capacity(),
            self.map.len(),
            BUFFER_SHRINK_FLOOR_BYTES,
        ) || is_capacity_oversized::<u8>(
            self.pixels.capacity(),
            self.pixels.len(),
            BUFFER_SHRINK_FLOOR_BYTES,
        ) || is_capacity_oversized::<u8>(
            self.scratch.capacity(),
            self.scratch.len(),
            BUFFER_SHRINK_FLOOR_BYTES,
        ) || is_capacity_oversized::<u8>(
            self.blur_crop.capacity(),
            self.blur_crop.len(),
            BUFFER_SHRINK_FLOOR_BYTES,
        ) || is_capacity_oversized::<u8>(
            self.output.capacity(),
            self.output.len(),
            BUFFER_SHRINK_FLOOR_BYTES,
        )
    }

    pub(crate) fn shrink_oversized(&mut self) {
        trim_oversized_vec_tight(&mut self.map, BUFFER_SHRINK_FLOOR_BYTES);
        trim_oversized_vec_tight(&mut self.pixels, BUFFER_SHRINK_FLOOR_BYTES);
        trim_oversized_vec_tight(&mut self.scratch, BUFFER_SHRINK_FLOOR_BYTES);
        trim_oversized_vec_tight(&mut self.blur_crop, BUFFER_SHRINK_FLOOR_BYTES);
        trim_oversized_vec_tight(&mut self.output, BUFFER_SHRINK_FLOOR_BYTES);
    }

    #[cfg(test)]
    pub fn render(
        &mut self,
        plan: &Plan,
        config: &LiquidGlassConfig,
        source: &[u32],
    ) -> Result<Vec<u8>> {
        self.render_bgra(plan, config, source).map(<[u8]>::to_vec)
    }
}

#[path = "glass_gpu.rs"]
pub(crate) mod gpu;

#[path = "glass_interaction.rs"]
pub mod interaction;

#[path = "glass_material.rs"]
mod material;

#[path = "glass_worker.rs"]
pub mod worker;

#[derive(Clone, Copy)]
struct Span {
    scale: f64,
    offset: f64,
}

impl Span {
    fn fit(offset: f64, live: f64, rendered: f64, inset: f64) -> Self {
        let usable = rendered - 2.0 * inset;
        if live > usable {
            let scale = live / usable;
            return Self {
                scale,
                offset: -inset * scale,
            };
        }
        Self {
            scale: 1.0,
            offset: offset.max(live - (rendered - inset)).min(-inset),
        }
    }

    fn sample(self, position: f64, last: u32) -> (usize, usize, f64) {
        let at = ((position - self.offset) / self.scale - 0.5).clamp(0.0, f64::from(last));
        let index = round_to_i32_ties_even(at.floor()).cast_unsigned();
        (index as usize, (index + 1).min(last) as usize, at.fract())
    }
}

// Retain the uncut shader output, so the live clip can use its animation
// border. Never resample a previously scaled or tinted presentation.
struct GpuBackdrop {
    source: image::RgbaImage,
    submitted: Plan,
    fitted: Plan,
    lighting: LiquidGlassConfig,
    align_columns: Vec<(u32, u32, u32)>,
}

/// Premultiplied backdrop and material, without controls or the exterior shadow.
pub struct Plate {
    pixels: image::RgbaImage,
    gpu: Option<GpuBackdrop>,
    pool: Option<Arc<PlateBufferPool>>,
    pub power: f64,
    pub shadow: f64,
    pub spread: f64,
}

impl Drop for Plate {
    fn drop(&mut self) {
        let Some(pool) = self.pool.take() else {
            return;
        };
        let pixels = std::mem::replace(&mut self.pixels, image::RgbaImage::new(0, 0)).into_raw();
        pool.recycle_pixels(pixels);
        if let Some(gpu) = self.gpu.take() {
            pool.recycle_pixels(gpu.source.into_raw());
            pool.recycle_columns(gpu.align_columns);
        }
    }
}

fn pixel_bounds((width, height): (f64, f64)) -> (u32, u32) {
    let half = round_to_i32_ties_even((width * 0.5).ceil()).max(1);
    let rows = round_to_i32_ties_even(height.ceil()).max(1);
    (half.cast_unsigned() * 2, rows.cast_unsigned())
}

// WPF centers the logical lens at fractional coordinates, then translates
// the D3D surface back by the shader's whole-pixel animation bleed.
fn aligned_image_into(
    source: &image::RgbaImage,
    (extent, bleed): ((f64, f64), u32),
    material: Option<&material::RowMaterial<'_>>,
    (pool, columns): (Option<&PlateBufferPool>, &mut Vec<(u32, u32, u32)>),
) -> image::RgbaImage {
    let (width, height) = pixel_bounds(extent);
    let needed = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    let raw = match pool {
        Some(pool) => pool.take_pixels(needed),
        None => vec![0; needed],
    };
    let mut pixels = image::RgbaImage::from_raw(width, height, raw)
        .unwrap_or_else(|| image::RgbaImage::new(width, height));
    let offset = (f64::from(width) - extent.0) * 0.5;
    let axis = Span {
        scale: 1.0,
        offset: -f64::from(bleed),
    };
    sample_presented(
        (source, &mut pixels),
        ([axis; 2], offset),
        columns,
        material,
    );
    pixels
}

#[cfg(test)]
fn aligned_image(
    source: &image::RgbaImage,
    extent: (f64, f64),
    bleed: u32,
    material: Option<&material::RowMaterial<'_>>,
) -> image::RgbaImage {
    let mut columns = Vec::new();
    aligned_image_into(source, (extent, bleed), material, (None, &mut columns))
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Bilinear weights in 0..=1 map cleanly to 0..=256"
)]
fn fill_sample_columns_slice(
    columns: &mut [(u32, u32, u32)],
    horizontal: Span,
    (last_x, left): (u32, f64),
) {
    for (x, slot) in columns.iter_mut().enumerate() {
        let (lo, hi, fx) = horizontal.sample(
            f64::from(u32::try_from(x).unwrap_or(0)) + 0.5 - left,
            last_x,
        );
        *slot = (lo as u32, hi as u32, (fx * 256.0).round() as u32);
    }
}

fn fill_sample_columns(
    columns: &mut Vec<(u32, u32, u32)>,
    horizontal: Span,
    (width, last_x, left): (u32, u32, f64),
) {
    columns.resize(width as usize, (0, 0, 0));
    fill_sample_columns_slice(columns, horizontal, (last_x, left));
}

pub(super) const fn should_parallel_presented(width: usize, height: u32) -> bool {
    height >= PARALLEL_PRESENTED_MIN_HEIGHT
        && width.saturating_mul(height as usize) >= PARALLEL_PRESENTED_MIN_PIXELS
}

pub(super) fn dispatch_presented_rows(
    dst: &mut [[u8; 4]],
    width: usize,
    height: u32,
    paint_row: impl Fn(u32, &mut [[u8; 4]]) + Sync,
) {
    use rayon::prelude::*;
    if should_parallel_presented(width, height) {
        vnotch_rust::sys::runtime::with_glass_pool(|| {
            dst.par_chunks_mut(16 * width)
                .enumerate()
                .for_each(|(stripe, chunk)| {
                    let y0 = u32::try_from(stripe * 16).unwrap_or(0);
                    for (dy, row) in chunk.chunks_exact_mut(width).enumerate() {
                        paint_row(y0 + u32::try_from(dy).unwrap_or(0), row);
                    }
                });
        });
    } else {
        for (y, row) in (0_u32..).zip(dst.chunks_exact_mut(width)) {
            paint_row(y, row);
        }
    }
}

enum PresentedMode<'a> {
    Translate { start: usize, frac_q8: u32 },
    ClampedTranslate { frac_q8: u32 },
    VerticalOnly { start: usize },
    General { columns: &'a [(u32, u32, u32)] },
}

#[derive(Clone, Copy)]
enum RowPost<'a> {
    None,
    Material(&'a material::RowMaterial<'a>),
    SwizzleMaterial(&'a material::RowMaterial<'a>),
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Bilinear weights in 0..=1 map cleanly to 0..=256"
)]
fn sample_presented_row(
    (src, stride, last_y): (&[[u8; 4]], usize, u32),
    (y, row): (u32, &mut [[u8; 4]]),
    vertical: Span,
    mode: &PresentedMode<'_>,
) {
    let (top, bottom, fy) = vertical.sample(f64::from(y) + 0.5, last_y);
    let a = &src[top * stride..][..stride];
    match *mode {
        PresentedMode::Translate { start, frac_q8 } => translate_row(&a[start..], row, frac_q8),
        PresentedMode::ClampedTranslate { frac_q8 } => translate_row_clamped(a, row, frac_q8),
        PresentedMode::VerticalOnly { start } => {
            let b = &src[bottom * stride..][..stride];
            interpolate_vertical_row(&a[start..], &b[start..], row, (fy * 256.0).round() as u32);
        }
        PresentedMode::General { columns } => {
            let b = &src[bottom * stride..][..stride];
            interpolate_row([a, b], row, columns, (fy * 256.0).round() as u32);
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Bilinear weights in 0..=1 map cleanly to 0..=256"
)]
fn select_presented_mode(
    [horizontal, vertical]: [Span; 2],
    (stride, width, left): (usize, usize, f64),
    columns: &mut Vec<(u32, u32, u32)>,
) -> PresentedMode<'_> {
    let last_x = u32::try_from(stride.saturating_sub(1)).unwrap_or(0);
    let vert_unit = (vertical.scale - 1.0).abs() < f64::EPSILON && vertical.offset.fract() == 0.0;
    let horiz_scale_one = (horizontal.scale - 1.0).abs() < f64::EPSILON;
    if vert_unit
        && horiz_scale_one
        && horizontal.offset == 0.0
        && left > 0.0
        && left < 1.0
        && (left * 256.0).fract() == 0.0
    {
        let frac_q8 = ((1.0 - left) * 256.0).round() as u32;
        return PresentedMode::ClampedTranslate { frac_q8 };
    }
    let (start, _, fraction) = horizontal.sample(0.5 - left, last_x);
    let horiz_unit = horiz_scale_one && horizontal.offset + left <= 0.0 && start + width <= stride;
    let frac_q8 = (fraction * 256.0).round() as u32;
    if horiz_unit && vert_unit {
        PresentedMode::Translate { start, frac_q8 }
    } else if horiz_unit && frac_q8 == 0 {
        PresentedMode::VerticalOnly { start }
    } else {
        fill_sample_columns(
            columns,
            horizontal,
            (u32::try_from(width).unwrap_or(0), last_x, left),
        );
        PresentedMode::General {
            columns: columns.as_slice(),
        }
    }
}

fn dispatch_presented_slice(
    (src, stride, last_y): (&[[u8; 4]], usize, u32),
    (dst, width, height): (&mut [[u8; 4]], usize, u32),
    (vertical, mode): (Span, &PresentedMode<'_>),
    post: RowPost<'_>,
) {
    dispatch_presented_rows(dst, width, height, |y, row| {
        sample_presented_row((src, stride, last_y), (y, row), vertical, mode);
        match post {
            RowPost::None => {}
            RowPost::Material(mat) => mat.apply_row(y, row),
            RowPost::SwizzleMaterial(mat) => {
                swizzle_bgra_rgba_in_place_fast(row.as_flattened_mut());
                mat.apply_row(y, row);
            }
        }
    });
}

fn sample_presented(
    (source, pixels): (&image::RgbaImage, &mut image::RgbaImage),
    ([horizontal, vertical], left): ([Span; 2], f64),
    columns: &mut Vec<(u32, u32, u32)>,
    material: Option<&material::RowMaterial<'_>>,
) {
    let (stride, width, height) = (
        source.width() as usize,
        pixels.width() as usize,
        pixels.height(),
    );
    let last_y = source.height() - 1;
    let mode = select_presented_mode([horizontal, vertical], (stride, width, left), columns);
    let src = source.as_raw().as_chunks::<4>().0;
    let dst = pixels.as_flat_samples_mut().samples.as_chunks_mut::<4>().0;
    let post = material.map_or(RowPost::None, RowPost::Material);
    dispatch_presented_slice(
        (src, stride, last_y),
        (dst, width, height),
        (vertical, &mode),
        post,
    );
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Bilinear weights in 0..=1 map cleanly to 0..=256"
)]
fn sample_presented_bgra_cpu(
    (src, src_w, src_h): (&[[u8; 4]], u32, u32),
    (dst, dst_w, dst_h): (&mut [[u8; 4]], u32, u32),
    left: f64,
    material: &material::RowMaterial<'_>,
) {
    let (stride, width) = (src_w as usize, dst_w as usize);
    let (last_x, last_y) = (src_w - 1, src_h - 1);
    let axis = Span {
        scale: 1.0,
        offset: 0.0,
    };
    if left > 0.0 && left < 1.0 && (left * 256.0).fract() == 0.0 {
        let mode = PresentedMode::ClampedTranslate {
            frac_q8: ((1.0 - left) * 256.0).round() as u32,
        };
        dispatch_presented_slice(
            (src, stride, last_y),
            (dst, width, dst_h),
            (axis, &mode),
            RowPost::SwizzleMaterial(material),
        );
        return;
    }
    let mut stack_cols = [(0_u32, 0_u32, 0_u32); 1024];
    let mut heap_cols = Vec::new();
    let cols: &mut [(u32, u32, u32)] = if width <= stack_cols.len() {
        &mut stack_cols[..width]
    } else {
        heap_cols.resize(width, (0, 0, 0));
        &mut heap_cols
    };
    fill_sample_columns_slice(cols, axis, (last_x, left));
    let mode = PresentedMode::General { columns: cols };
    dispatch_presented_slice(
        (src, stride, last_y),
        (dst, width, dst_h),
        (axis, &mode),
        RowPost::SwizzleMaterial(material),
    );
}

fn interpolate_vertical_row(a: &[[u8; 4]], b: &[[u8; 4]], row: &mut [[u8; 4]], wy: u32) {
    if wy == 0 {
        row.copy_from_slice(&a[..row.len()]);
        return;
    }
    if wy == 256 {
        row.copy_from_slice(&b[..row.len()]);
        return;
    }
    let ky = 256 - wy;
    for ((out, &pa), &pb) in row.iter_mut().zip(a).zip(b) {
        let p0 = u32::from_le_bytes(pa);
        let p1 = u32::from_le_bytes(pb);
        let rb =
            (((p0 & 0x00FF_00FF) * ky + (p1 & 0x00FF_00FF) * wy + 0x0080_0080) >> 8) & 0x00FF_00FF;
        let ga = (((p0 >> 8) & 0x00FF_00FF) * ky + ((p1 >> 8) & 0x00FF_00FF) * wy + 0x0080_0080)
            & 0xFF00_FF00;
        *out = (rb | ga).to_le_bytes();
    }
}

fn translate_row(source: &[[u8; 4]], row: &mut [[u8; 4]], frac_q8: u32) {
    if frac_q8 == 0 {
        row.copy_from_slice(&source[..row.len()]);
        return;
    }
    let inv = 256 - frac_q8;
    let last = source.len() - 1;
    let main = row.len().min(last);
    for (out, pair) in row[..main].iter_mut().zip(source.windows(2)) {
        let p0 = u32::from_le_bytes(pair[0]);
        let p1 = u32::from_le_bytes(pair[1]);
        let rb = (((p0 & 0x00FF_00FF) * inv + (p1 & 0x00FF_00FF) * frac_q8 + 0x0080_0080) >> 8)
            & 0x00FF_00FF;
        let ga =
            (((p0 >> 8) & 0x00FF_00FF) * inv + ((p1 >> 8) & 0x00FF_00FF) * frac_q8 + 0x0080_0080)
                & 0xFF00_FF00;
        *out = (rb | ga).to_le_bytes();
    }
    if main < row.len() {
        row[main..].fill(source[last]);
    }
}

fn translate_row_clamped(source: &[[u8; 4]], row: &mut [[u8; 4]], frac_q8: u32) {
    if row.is_empty() || source.is_empty() {
        return;
    }
    row[0] = source[0];
    let inv = 256 - frac_q8;
    let mid = row.len().min(source.len());
    let mut prev = u32::from_le_bytes(source[0]);
    for (out, &src_px) in row[1..mid].iter_mut().zip(&source[1..mid]) {
        let cur = u32::from_le_bytes(src_px);
        let rb = (((prev & 0x00FF_00FF) * inv + (cur & 0x00FF_00FF) * frac_q8 + 0x0080_0080) >> 8)
            & 0x00FF_00FF;
        let ga = (((prev >> 8) & 0x00FF_00FF) * inv
            + ((cur >> 8) & 0x00FF_00FF) * frac_q8
            + 0x0080_0080)
            & 0xFF00_FF00;
        *out = (rb | ga).to_le_bytes();
        prev = cur;
    }
    if mid < row.len() {
        row[mid..].fill(source[source.len() - 1]);
    }
}

fn interpolate_row_wy0(a: &[[u8; 4]], row: &mut [[u8; 4]], columns: &[(u32, u32, u32)]) {
    for (out, &(lo, hi, wx)) in row.iter_mut().zip(columns) {
        let p0 = u32::from_le_bytes(a[lo as usize]);
        if wx == 0 || lo == hi {
            *out = p0.to_le_bytes();
            continue;
        }
        let p1 = u32::from_le_bytes(a[hi as usize]);
        let kx = 256 - wx;
        let rb =
            (((p0 & 0x00FF_00FF) * kx + (p1 & 0x00FF_00FF) * wx + 0x0080_0080) >> 8) & 0x00FF_00FF;
        let ga = (((p0 >> 8) & 0x00FF_00FF) * kx + ((p1 >> 8) & 0x00FF_00FF) * wx + 0x0080_0080)
            & 0xFF00_FF00;
        *out = (rb | ga).to_le_bytes();
    }
}

#[inline]
fn lerp_vertical_px(p0: [u8; 4], p1: [u8; 4], (ky, wy): (u32, u32)) -> [u8; 4] {
    let u0 = u32::from_le_bytes(p0);
    let u1 = u32::from_le_bytes(p1);
    let rb = (((u0 & 0x00FF_00FF) * ky + (u1 & 0x00FF_00FF) * wy + 0x0080_0080) >> 8) & 0x00FF_00FF;
    let ga = (((u0 >> 8) & 0x00FF_00FF) * ky + ((u1 >> 8) & 0x00FF_00FF) * wy + 0x0080_0080)
        & 0xFF00_FF00;
    (rb | ga).to_le_bytes()
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Weighted channel sum divided by 65536 fits strictly in 0..=255"
)]
#[inline]
fn bilerp_rgba_px([a0, a1, b0, b1]: [[u8; 4]; 4], (wx, wy): (u32, u32)) -> [u8; 4] {
    let (kx, ky) = (256 - wx, 256 - wy);
    let (w00, w10) = (u64::from(kx * ky), u64::from(wx * ky));
    let (w01, w11) = (u64::from(kx * wy), u64::from(wx * wy));
    let rb = (u64::from(a0[0]) | (u64::from(a0[2]) << 32)) * w00
        + (u64::from(a1[0]) | (u64::from(a1[2]) << 32)) * w10
        + (u64::from(b0[0]) | (u64::from(b0[2]) << 32)) * w01
        + (u64::from(b1[0]) | (u64::from(b1[2]) << 32)) * w11
        + 0x0000_8000_0000_8000;
    let ga = (u64::from(a0[1]) | (u64::from(a0[3]) << 32)) * w00
        + (u64::from(a1[1]) | (u64::from(a1[3]) << 32)) * w10
        + (u64::from(b0[1]) | (u64::from(b0[3]) << 32)) * w01
        + (u64::from(b1[1]) | (u64::from(b1[3]) << 32)) * w11
        + 0x0000_8000_0000_8000;
    [
        (rb >> 16) as u8,
        (ga >> 16) as u8,
        (rb >> 48) as u8,
        (ga >> 48) as u8,
    ]
}

fn interpolate_row(
    [a, b]: [&[[u8; 4]]; 2],
    row: &mut [[u8; 4]],
    columns: &[(u32, u32, u32)],
    wy: u32,
) {
    if wy == 0 {
        interpolate_row_wy0(a, row, columns);
        return;
    }
    if wy == 256 {
        interpolate_row_wy0(b, row, columns);
        return;
    }
    let ky = 256 - wy;
    for (out, &(lo, hi, wx)) in row.iter_mut().zip(columns) {
        *out = if wx == 0 || lo == hi {
            lerp_vertical_px(a[lo as usize], b[lo as usize], (ky, wy))
        } else {
            bilerp_rgba_px(
                [
                    a[lo as usize],
                    a[hi as usize],
                    b[lo as usize],
                    b[hi as usize],
                ],
                (wx, wy),
            )
        };
    }
}

const GPU_UNPREMUL_MIN_ALPHA: u8 = 32;
const ALPHA_MASK_U64: u64 = 0xFF00_0000_FF00_0000;

const UNPREMUL_RECIP24: [u32; 256] = {
    let mut table = [0_u32; 256];
    let mut a = 1_u32;
    while a < 256 {
        table[a as usize] = (1_u32 << 24).div_ceil(a);
        a += 1;
    }
    table
};

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Clamped numerator * UNPREMUL_RECIP24[a] >> 24 lies strictly in 0..=255"
)]
fn unpremultiply_pixel(px: [u8; 4]) -> [u8; 4] {
    let a = px[3];
    if a == 0 || a == 255 {
        return [px[0], px[1], px[2], 255];
    }
    let recip = UNPREMUL_RECIP24[usize::from(a)];
    let half = u32::from(a >> 1);
    let scale = |channel: u8| {
        let clamped = u32::from(channel.min(a));
        (((clamped * 255 + half) * recip) >> 24) as u8
    };
    [scale(px[0]), scale(px[1]), scale(px[2]), 255]
}

#[inline]
fn load_pair_u64(a: [u8; 4], b: [u8; 4]) -> u64 {
    u64::from(u32::from_le_bytes(a)) | (u64::from(u32::from_le_bytes(b)) << 32)
}

#[inline]
fn all_opaque(span: &[[u8; 4]]) -> bool {
    let (quads, rem) = span.as_chunks::<4>();
    for &[p0, p1, p2, p3] in quads {
        let mask = load_pair_u64(p0, p1) & load_pair_u64(p2, p3);
        if (mask & ALPHA_MASK_U64) != ALPHA_MASK_U64 {
            return false;
        }
    }
    rem.iter().all(|px| px[3] == 255)
}

fn restore_gpu_span(span: &mut [[u8; 4]], mut carry: [u8; 4]) {
    for px in span {
        if px[3] >= GPU_UNPREMUL_MIN_ALPHA {
            *px = unpremultiply_pixel(*px);
            carry = *px;
        } else {
            *px = carry;
        }
    }
}

fn restore_gpu_row(row: &mut [[u8; 4]]) -> bool {
    if all_opaque(row) {
        return true;
    }
    let Some(first) = row.iter().position(|px| px[3] >= GPU_UNPREMUL_MIN_ALPHA) else {
        return false;
    };
    let last = row
        .iter()
        .rposition(|px| px[3] >= GPU_UNPREMUL_MIN_ALPHA)
        .unwrap_or(first);
    let left_edge = unpremultiply_pixel(row[first]);
    row[..=first].fill(left_edge);
    let inner = &mut row[first + 1..=last];
    if let (Some(ol), Some(or)) = (
        inner.iter().position(|px| px[3] == 255),
        inner.iter().rposition(|px| px[3] == 255),
    ) && ol <= or
        && all_opaque(&inner[ol..=or])
    {
        restore_gpu_span(&mut inner[..ol], left_edge);
        let right_carry = inner[or];
        restore_gpu_span(&mut inner[or + 1..], right_carry);
    } else {
        restore_gpu_span(inner, left_edge);
    }
    let right_edge = row[last];
    row[last + 1..].fill(right_edge);
    true
}

fn nearest_valid_row(row_idx: usize, prev: usize, next: usize) -> Option<usize> {
    match (prev != usize::MAX, next != usize::MAX) {
        (true, true) => Some(if row_idx - prev <= next - row_idx {
            prev
        } else {
            next
        }),
        (true, false) => Some(prev),
        (false, true) => Some(next),
        (false, false) => None,
    }
}

fn fill_invalid_gpu_rows(pixels: &mut [[u8; 4]], valid_rows: &[bool], width: usize) {
    let height = valid_rows.len();
    let mut prev_valid = vec![usize::MAX; height];
    let mut last_seen = usize::MAX;
    for (idx, &valid) in valid_rows.iter().enumerate() {
        if valid {
            last_seen = idx;
        }
        prev_valid[idx] = last_seen;
    }
    let mut next_seen = usize::MAX;
    for row_idx in (0..height).rev() {
        if valid_rows[row_idx] {
            next_seen = row_idx;
            continue;
        }
        if let Some(src) = nearest_valid_row(row_idx, prev_valid[row_idx], next_seen) {
            let src_start = src * width;
            pixels.copy_within(src_start..src_start + width, row_idx * width);
        } else {
            for px in &mut pixels[row_idx * width..(row_idx + 1) * width] {
                *px = unpremultiply_pixel(*px);
            }
        }
    }
}

// `refractPs.cso` premultiplies its superellipse alpha when `bleed == 0`.
// Recover opaque extruded RGB before `material::apply` and `GlassShadow` clip once.
fn restore_unclipped_gpu_rgba(rgba: &mut [u8], width: usize) {
    if width == 0 {
        return;
    }
    let pixels = rgba.as_chunks_mut::<4>().0;
    let height = pixels.len() / width;
    let mut stack_valid = [false; 512];
    let mut heap_valid = Vec::new();
    let valid_rows: &mut [bool] = if height <= stack_valid.len() {
        &mut stack_valid[..height]
    } else {
        heap_valid.resize(height, false);
        &mut heap_valid
    };
    for (row_idx, row) in pixels.chunks_exact_mut(width).enumerate() {
        valid_rows[row_idx] = restore_gpu_row(row);
    }
    if !valid_rows.iter().all(|&valid| valid) {
        fill_invalid_gpu_rows(pixels, valid_rows, width);
    }
}

impl Plate {
    fn align_with_backdrop(
        (plan, config): (&Plan, &LiquidGlassConfig),
        source: image::RgbaImage,
        gpu: bool,
        pool: Option<&PlateBufferPool>,
    ) -> Result<(image::RgbaImage, Option<GpuBackdrop>)> {
        let (pw, _) = pixel_bounds(plan.extent);
        let row_mat = material::RowMaterial::new(pw, plan, config, gpu);
        let mut columns = pool.map_or_else(Vec::new, PlateBufferPool::take_columns);
        let pixels = aligned_image_into(
            &source,
            (plan.extent, u32::try_from(plan.bleed)?),
            Some(&row_mat),
            (pool, &mut columns),
        );
        let backdrop = if gpu {
            Some(GpuBackdrop {
                source,
                submitted: *plan,
                fitted: *plan,
                lighting: config.clone(),
                align_columns: columns,
            })
        } else {
            if let Some(p) = pool {
                p.recycle_pixels(source.into_raw());
                p.recycle_columns(columns);
            }
            None
        };
        Ok((pixels, backdrop))
    }

    fn from_rgba_pooled(
        (plan, config): (&Plan, &LiquidGlassConfig),
        source: image::RgbaImage,
        gpu: bool,
        pool: Option<Arc<PlateBufferPool>>,
    ) -> Result<Self> {
        let w = source.width();
        let (pixels, backdrop) = if !gpu
            && source.dimensions() == pixel_bounds(plan.extent)
            && (f64::from(w) - plan.extent.0).abs() < f64::EPSILON
        {
            let mut pixels = source;
            material::apply(&mut pixels, plan, config, gpu);
            (pixels, None)
        } else {
            Self::align_with_backdrop((plan, config), source, gpu, pool.as_deref())?
        };
        Ok(Self {
            pixels,
            gpu: backdrop,
            pool,
            power: config.power_factor,
            shadow: config.shadow_opacity.clamp(0.0, 1.0),
            spread: f64::from(config.shadow_spread.clamp(0, 60)),
        })
    }

    #[cfg(test)]
    fn from_rgba(
        plan: &Plan,
        config: &LiquidGlassConfig,
        source: image::RgbaImage,
        gpu: bool,
    ) -> Result<Self> {
        Self::from_rgba_pooled((plan, config), source, gpu, None)
    }

    fn build_cpu_bgra_pixels(
        (plan, config): (&Plan, &LiquidGlassConfig),
        (bgra, w, h): (&[u8], u32, u32),
        pool: Option<&PlateBufferPool>,
    ) -> Result<image::RgbaImage> {
        let (pw, ph) = pixel_bounds(plan.extent);
        let needed = usize::try_from(u64::from(pw) * u64::from(ph) * 4)?;
        let mut raw = pool.map_or_else(|| vec![0; needed], |p| p.take_pixels(needed));
        let row_mat = material::RowMaterial::new(pw, plan, config, false);
        let exact = (w, h) == (pw, ph) && (f64::from(w) - plan.extent.0).abs() < f64::EPSILON;
        if exact {
            let stride = w as usize;
            let row_bytes = stride * 4;
            let dst = raw.as_chunks_mut::<4>().0;
            dispatch_presented_rows(dst, stride, h, |y, row| {
                let off = (y as usize) * row_bytes;
                swizzle_bgra_to_rgba_fast(&bgra[off..off + row_bytes], row.as_flattened_mut());
                row_mat.apply_row(y, row);
            });
        } else {
            let left = (f64::from(pw) - plan.extent.0) * 0.5;
            let src = bgra.as_chunks::<4>().0;
            let dst = raw.as_chunks_mut::<4>().0;
            sample_presented_bgra_cpu((src, w, h), (dst, pw, ph), left, &row_mat);
        }
        image::RgbaImage::from_raw(pw, ph, raw).ok_or_else(|| "invalid glass bitmap".into())
    }

    pub(crate) fn from_bgra_slice_pooled(
        (plan, config): (&Plan, &LiquidGlassConfig),
        bgra: &[u8],
        pool: Option<Arc<PlateBufferPool>>,
    ) -> Result<Self> {
        let (w, h) = plan.output_size();
        let (w, h) = (u32::try_from(w)?, u32::try_from(h)?);
        let expected = usize::try_from(u64::from(w) * u64::from(h) * 4)?;
        if bgra.len() != expected {
            return Err("invalid glass output buffer".into());
        }
        let pixels = Self::build_cpu_bgra_pixels((plan, config), (bgra, w, h), pool.as_deref())?;
        Ok(Self {
            pixels,
            gpu: None,
            pool,
            power: config.power_factor,
            shadow: config.shadow_opacity.clamp(0.0, 1.0),
            spread: f64::from(config.shadow_spread.clamp(0, 60)),
        })
    }

    pub(crate) fn from_bgra_pooled(
        (plan, config): (&Plan, &LiquidGlassConfig),
        mut bgra: Vec<u8>,
        gpu: bool,
        pool: Option<Arc<PlateBufferPool>>,
    ) -> Result<Self> {
        let (w, h) = plan.output_size();
        let (w, h) = (u32::try_from(w)?, u32::try_from(h)?);
        if bgra.len() != usize::try_from(u64::from(w) * u64::from(h) * 4)? {
            if let Some(ref p) = pool {
                p.recycle_pixels(bgra);
            }
            return Err("invalid glass output buffer".into());
        }
        swizzle_bgra_rgba_in_place_fast(&mut bgra);
        if gpu && plan.bleed == 0 {
            restore_unclipped_gpu_rgba(&mut bgra, usize::try_from(w)?);
        }
        let source = image::RgbaImage::from_raw(w, h, bgra).ok_or("invalid glass bitmap")?;
        Self::from_rgba_pooled((plan, config), source, gpu, pool)
    }

    #[cfg(test)]
    fn from_bgra(
        plan: &Plan,
        config: &LiquidGlassConfig,
        bgra: Vec<u8>,
        gpu: bool,
    ) -> Result<Self> {
        Self::from_bgra_pooled((plan, config), bgra, gpu, None)
    }

    #[cfg(test)]
    pub(crate) fn synthetic_for_test(
        plan: &Plan,
        config: &LiquidGlassConfig,
        gpu: bool,
    ) -> Result<Self> {
        let (ow, oh) = plan.output_size();
        let src = image::RgbaImage::from_fn(u32::try_from(ow)?, u32::try_from(oh)?, |x, y| {
            image::Rgba([
                x.to_le_bytes()[0],
                y.to_le_bytes()[0],
                x.wrapping_add(y).to_le_bytes()[0],
                255,
            ])
        });
        Self::from_rgba(plan, config, src, gpu)
    }

    pub fn align(&mut self, live: &worker::Request) {
        let Some(gpu) = &mut self.gpu else { return };
        let config = live.lighting();
        if gpu.fitted == live.plan && gpu.lighting == config {
            return;
        }
        let extent = live.plan.extent;
        let (width, height) = pixel_bounds(extent);
        if self.pixels.dimensions() != (width, height) {
            let needed = (width as usize) * (height as usize) * 4;
            let mut raw =
                std::mem::replace(&mut self.pixels, image::RgbaImage::new(0, 0)).into_raw();
            raw.resize(needed, 0);
            trim_oversized_vec(&mut raw, BUFFER_SHRINK_FLOOR_BYTES);
            self.pixels = image::RgbaImage::from_raw(width, height, raw)
                .unwrap_or_else(|| image::RgbaImage::new(width, height));
        }
        let left = (f64::from(width) - extent.0) * 0.5;
        let spans = gpu.submitted.presented_spans(&live.plan);
        let row_mat = material::RowMaterial::new(width, &live.plan, &config, true);
        sample_presented(
            (&gpu.source, &mut self.pixels),
            (spans, left),
            &mut gpu.align_columns,
            Some(&row_mat),
        );
        self.power = config.power_factor;
        self.shadow = config.shadow_opacity.clamp(0.0, 1.0);
        self.spread = f64::from(config.shadow_spread.clamp(0, 60));
        gpu.fitted = live.plan;
        gpu.lighting = config;
    }

    pub fn paint(&self, target: &mut image::RgbaImage, frame: &Frame, (scale, top): (f64, f64)) {
        self.paint_at(
            target,
            (frame.width, frame.height),
            (scale, f64::from(target.width()) / (2.0 * scale), top),
        );
    }

    pub fn paint_at(
        &self,
        target: &mut image::RgbaImage,
        (width_dip, height_dip): (f64, f64),
        (scale, center_x, top): (f64, f64, f64),
    ) {
        let extent = (width_dip * scale, height_dip * scale);
        if !valid_extent(extent) {
            return;
        }
        let (width, height) = pixel_bounds(extent);
        let left = i64::from(round_to_i32_ties_even(center_x * scale)) - i64::from(width / 2);
        let y = i64::from(round_to_i32_ties_even(top * scale));
        if self.pixels.dimensions() == (width, height) {
            blit_plate_exact(target, &self.pixels, (left, y));
        } else {
            // During a spring transition the UI can advance while the lens is still rendering.
            blit_plate_scaled(target, &self.pixels, (left, y), (width, height));
        }
    }
}

fn blit_plate_exact(
    target: &mut image::RgbaImage,
    src: &image::RgbaImage,
    (left, top): (i64, i64),
) {
    let (tw, th) = (i64::from(target.width()), i64::from(target.height()));
    let (sw, sh) = (i64::from(src.width()), i64::from(src.height()));
    let (dx0, dy0) = (left.max(0), top.max(0));
    let (dx1, dy1) = ((left + sw).min(tw), (top + sh).min(th));
    if dx0 >= dx1 || dy0 >= dy1 {
        return;
    }
    let sx0 = usize::try_from(dx0 - left).unwrap_or(0);
    let sy0 = usize::try_from(dy0 - top).unwrap_or(0);
    let out_col = usize::try_from(dx0).unwrap_or(0);
    let out_row = usize::try_from(dy0).unwrap_or(0);
    let cols = usize::try_from(dx1 - dx0).unwrap_or(0);
    let rows = usize::try_from(dy1 - dy0).unwrap_or(0);
    let (t_stride, s_stride) = (target.width() as usize, src.width() as usize);
    let dst_px = target.as_mut().as_chunks_mut::<4>().0;
    let src_px = src.as_raw().as_chunks::<4>().0;
    for r in 0..rows {
        let d_off = (out_row + r) * t_stride + out_col;
        let s_off = (sy0 + r) * s_stride + sx0;
        dst_px[d_off..d_off + cols].copy_from_slice(&src_px[s_off..s_off + cols]);
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Bilinear coordinates and weights stay within bounded image dimensions"
)]
fn fill_plate_scale_columns(out: &mut [(u32, u32, u32)], ox0: u32, col_step: f64, last_x: u32) {
    for (i, slot) in out.iter_mut().enumerate() {
        let p = ((f64::from(ox0 + i as u32) + 0.5) * col_step - 0.5).clamp(0.0, f64::from(last_x));
        let lo = p.floor() as u32;
        let hi = (lo + 1).min(last_x);
        *slot = (lo, hi, ((p - p.floor()) * 256.0).round() as u32);
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Clipped destination coordinates and bilinear weights stay within bounded dimensions"
)]
fn blit_plate_scaled_rows(
    (target, src): (&mut image::RgbaImage, &image::RgbaImage),
    columns: &[(u32, u32, u32)],
    (dx0, dy0, rows, oy0): (usize, usize, usize, u32),
    (row_step, last_y): (f64, u32),
) {
    let (t_stride, s_stride) = (target.width() as usize, src.width() as usize);
    let dst_px = target.as_mut().as_chunks_mut::<4>().0;
    let src_px = src.as_raw().as_chunks::<4>().0;
    for r in 0..rows {
        let p = ((f64::from(oy0 + r as u32) + 0.5) * row_step - 0.5).clamp(0.0, f64::from(last_y));
        let y0 = p.floor() as usize;
        let y1 = (y0 + 1).min(last_y as usize);
        let wy = ((p - p.floor()) * 256.0).round() as u32;
        let d_off = (dy0 + r) * t_stride + dx0;
        interpolate_row(
            [
                &src_px[y0 * s_stride..][..s_stride],
                &src_px[y1 * s_stride..][..s_stride],
            ],
            &mut dst_px[d_off..d_off + columns.len()],
            columns,
            wy,
        );
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Clipped destination coordinates and bilinear weights stay within bounded dimensions"
)]
fn blit_plate_scaled(
    target: &mut image::RgbaImage,
    src: &image::RgbaImage,
    (left, top): (i64, i64),
    (width, height): (u32, u32),
) {
    if src.width() == 0 || src.height() == 0 || width == 0 || height == 0 {
        return;
    }
    let (dx0, dy0) = (left.max(0), top.max(0));
    let dx1 = (left + i64::from(width)).min(i64::from(target.width()));
    let dy1 = (top + i64::from(height)).min(i64::from(target.height()));
    if dx0 >= dx1 || dy0 >= dy1 {
        return;
    }
    let (col_step, row_step) = (
        f64::from(src.width()) / f64::from(width),
        f64::from(src.height()) / f64::from(height),
    );
    let cols = usize::try_from(dx1 - dx0).unwrap_or(0);
    let mut stack_cols = [(0_u32, 0_u32, 0_u32); 1024];
    let mut heap_cols = Vec::new();
    let columns = if cols <= stack_cols.len() {
        &mut stack_cols[..cols]
    } else {
        heap_cols.resize(cols, (0, 0, 0));
        heap_cols.as_mut_slice()
    };
    fill_plate_scale_columns(columns, (dx0 - left) as u32, col_step, src.width() - 1);
    let dst_rect = (
        usize::try_from(dx0).unwrap_or(0),
        usize::try_from(dy0).unwrap_or(0),
        usize::try_from(dy1 - dy0).unwrap_or(0),
        (dy0 - top) as u32,
    );
    blit_plate_scaled_rows(
        (target, src),
        columns,
        dst_rect,
        (row_step, src.height() - 1),
    );
}

// The WPF software rasterizer rounds the coordinate to 1/16 px and
// resolves coverage on an eight-sample grid. Leading edges exclude ties.
#[inline]
pub fn edge_coverage(depth_px: f64, leading: bool) -> f64 {
    let phase = if leading { 0.25 } else { 0.75 };
    ((depth_px * 8.0 + 4.0 + phase).floor() * 0.125).clamp(0.0, 1.0)
}

#[inline]
pub fn inside(frame: &Frame, island_t: f64, power: f64, (x, y): (f64, f64)) -> f64 {
    use vnotch_core::glass::{RoundedRectQuery, rounded_rect_inside_superellipse};
    let bx = frame.width * 0.5;
    let by = frame.height * 0.5;
    let radius = frame.radius.min(bx.min(by));
    rounded_rect_inside_superellipse(
        RoundedRectQuery {
            px: x,
            py: y - by,
            bx,
            by,
            top_radius: radius * island_t.clamp(0.0, 1.0),
            bottom_radius: radius,
        },
        power,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::MainView;
    use crate::render::{Renderer, WIDTH};
    use windows_sys::Win32::Foundation::SYSTEMTIME;

    #[test]
    fn fractional_glass_edges_use_complementary_coverage() {
        for (fraction, expected) in [(0.05, 0.125), (0.39, 0.375), (0.42, 0.5), (0.89, 0.875)] {
            assert_eq!(edge_coverage(fraction - 0.5, false), expected);
            assert_eq!(edge_coverage(0.5 - fraction, true), 1.0 - expected);
        }
    }

    fn plan(config: &LiquidGlassConfig) -> crate::Result<Plan> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        Plan::new(
            &view.frame(0.0),
            config,
            Placement {
                scale: 1.0,
                center: (960, 0),
                desktop: (0, 0, 1920, 1080),
                island: false,
            },
        )
    }

    #[test]
    fn delayed_gpu_frames_follow_whole_screen_pixels_at_fractional_dpi() -> Result<()> {
        let mut submitted = plan(&LiquidGlassConfig::default())?;
        submitted.bleed = 44;
        submitted.origin = (-1200.25, -200.0);
        submitted.extent = (300.5, 44.0);
        submitted.source = (-1244, -200, 388, 132);
        let mut live = submitted;
        live.origin = (-1204.75, -199.0);
        live.extent = (309.5, 56.0);
        let [x, y] = submitted.presented_spans(&live);
        assert_eq!((x.scale, x.offset), (1.0, -40.0));
        assert_eq!((y.scale, y.offset), (1.0, -45.0));
        live.origin.0 += 1920.0;
        let [x, y] = submitted.presented_spans(&live);
        assert_eq!((x.offset, y.offset), (-44.0, -44.0));
        Ok(())
    }

    #[test]
    fn alignment_uses_the_presented_registers_and_full_texture() -> Result<()> {
        let mut submitted = plan(&LiquidGlassConfig::default())?;
        submitted.source = (776, 0, 368, 143);
        submitted.origin = (819.909_445_625, 10.0);
        submitted.bleed = 44;
        submitted.extent = (280.181_108_75, 55.468_947_5);
        let mut live = submitted;
        live.origin.0 = 820.409_438_125;
        live.extent.0 = 279.181_123_75;
        // The float32 sum of the integer capture origin and c4 rounds
        // just below the half-pixel boundary during the closing spring.
        assert_eq!(submitted.presented_spans(&live)[0].offset, -45.0);

        submitted.bleed = 0;
        submitted.map.notch_h = 55;
        submitted.extent.1 = 55.25;
        let vertical = submitted.presented_spans(&submitted)[1];
        assert_eq!((vertical.scale, vertical.offset), (1.0, 0.0));
        Ok(())
    }

    #[test]
    fn presenting_a_larger_lens_keeps_the_opaque_interior() -> Result<()> {
        let mut submitted = plan(&LiquidGlassConfig::default())?;
        submitted.extent = (100.0, 40.0);
        submitted.map.notch_w = 100;
        submitted.map.notch_h = 40;
        submitted.bleed = 0;
        submitted.map.bottom_corner_radius = 9.0;
        let mut live = submitted;
        live.extent = (120.0, 80.0);
        let [x, y] = submitted.presented_spans(&live);
        assert_eq!((x.scale, x.offset), (1.5, -15.0));
        assert_eq!((y.scale, y.offset), (2.0, 0.0));
        let source = image::RgbaImage::from_fn(100, 40, |x, y| {
            image::Rgba([x.to_le_bytes()[0], y.to_le_bytes()[0], 0, 255])
        });
        let mut pixels = image::RgbaImage::new(120, 80);
        sample_presented((&source, &mut pixels), ([x, y], 0.0), &mut Vec::new(), None);
        assert_eq!(pixels.get_pixel(0, 0).0, [10, 0, 0, 255]);
        assert_eq!(pixels.get_pixel(119, 79).0, [89, 39, 0, 255]);
        Ok(())
    }

    #[test]
    fn malformed_extents_are_rejected_before_any_image_allocation() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: false,
        })?;
        let placement = Placement {
            scale: 1.25,
            center: (0, 0),
            desktop: (-1920, 0, 3840, 1080),
            island: false,
        };
        let mut frame = view.frame(0.0);
        for width in [f64::INFINITY, f64::NAN, 0.0, -1.0, 4097.0] {
            frame.width = width;
            assert!(Plan::new(&frame, &view.settings.liquid_glass, placement).is_err());
        }
        Ok(())
    }

    #[test]
    fn in_motion_the_gpu_keeps_a_border_around_the_visible_lens() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: false,
        })?;
        let mut frame = view.frame(0.0);
        frame.morphing = true;
        let config = LiquidGlassConfig {
            use_gpu_refraction: true,
            ..Default::default()
        };
        let placement = Placement {
            scale: 1.5,
            center: (-960, 0),
            desktop: (-1920, 0, 1920, 1080),
            island: false,
        };
        let lens = Plan::new(&frame, &config, placement)?;
        assert_eq!(lens.origin.0, -1132.5);
        assert_eq!(lens.source.0 + lens.map.margin, -1133);
        assert_eq!(lens.bleed, lens.map.margin.min(64));
        let (w, h) = lens.output_size();
        let mut pixels = vec![0; usize::try_from(w * h * 4)?];
        let first = usize::try_from((w + 1) * lens.bleed * 4)?;
        pixels[first..first + 4].copy_from_slice(&[40, 50, 60, 255]);
        let image = image::RgbaImage::from_raw(u32::try_from(w)?, u32::try_from(h)?, pixels)
            .ok_or("invalid test image")?;
        let visible = aligned_image(&image, lens.extent, u32::try_from(lens.bleed)?, None);
        assert_eq!(visible.dimensions(), (346, 51));
        assert_eq!(visible.get_pixel(1, 0).0, [20, 25, 30, 128]);
        Ok(())
    }

    #[test]
    fn gpu_uses_native_crop_and_its_own_sampling_margin() -> Result<()> {
        let mut config = LiquidGlassConfig {
            use_gpu_refraction: false,
            ..Default::default()
        };
        let cpu = plan(&config)?;
        config.use_gpu_refraction = true;
        let gpu = plan(&config)?;
        assert!(cpu.map.notch_off_x > 0);
        assert_eq!(gpu.map.notch_off_x, 0);
        assert_eq!(gpu.map.out_w, gpu.map.notch_w);
        assert_eq!(gpu.map.margin, (cpu.map.margin + 32).clamp(32, 160));
        assert_eq!(gpu.map.margin - gpu.map.capture_shift_y, 0);
        Ok(())
    }

    #[test]
    fn glass_keeps_the_notch_aligned_when_sampling_at_the_virtual_screen_edge() -> crate::Result<()>
    {
        let mut view = MainView::new(crate::Layout {
            island: true,
            widget: true,
        })?;
        let frame = view.frame(0.0);
        let config = LiquidGlassConfig::default();
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for center in [(-1760, -768), (0, 0), (1740, 950)] {
                let plan = Plan::new(
                    &frame,
                    &config,
                    Placement {
                        scale,
                        center,
                        desktop: (-1920, -768, 3840, 1848),
                        island: true,
                    },
                )?;
                let (left, top, w, h) = plan.source;
                let map = &plan.map;
                assert!(left >= -1920 && top >= -768 && left + w <= 1920 && top + h <= 1080);
                assert_eq!(
                    left + map.margin + map.notch_off_x - map.capture_shift_x,
                    round_to_i32_ties_even(
                        (f64::from(center.0) - frame.width * scale / 2.0).round()
                    )
                );
                assert_eq!(
                    top + map.margin - map.capture_shift_y,
                    center.1 + round_to_i32_ties_even(8.0 * scale)
                );
                assert!(map.top_corner_radius > 0.0);
            }
        }
        Ok(())
    }

    #[test]
    fn fractional_width_centers_the_pixels_and_covers_the_last_row() {
        let source = image::RgbaImage::from_fn(3, 1, |x, _| {
            image::Rgba([x.to_le_bytes()[0] * 100, 20, 30, 255])
        });
        let plate = aligned_image(&source, (3.0, 1.5), 0, None);
        assert_eq!(plate.dimensions(), (4, 2));
        for row in plate.rows() {
            assert_eq!(row.map(|p| p[0]).collect::<Vec<_>>(), [0, 50, 150, 200]);
        }
    }

    #[test]
    fn translucent_lens_preserves_alpha_for_the_desktop_compositor() -> crate::Result<()> {
        let mut config = LiquidGlassConfig {
            opacity: 0.0,
            noise: 0.0,
            ..Default::default()
        };
        let plan = plan(&config)?;
        let source = vec![0xff44_6688; plan.source_pixels()?];
        let bgra = CpuLens::default().render(&plan, &config, &source)?;
        let transparent = Plate::from_bgra(&plan, &config, bgra.clone(), false)?;
        // Tint and rims still paint on top of a fully transparent backdrop.
        assert!(transparent.pixels.get_pixel(100, 14)[3] < 12);
        config.opacity = 0.95;
        let plate = Plate::from_bgra(&plan, &config, bgra, false)?;
        assert!((242..=243).contains(&plate.pixels.get_pixel(100, 14)[3]));
        for px in plate.pixels.pixels() {
            assert!(px.0[..3].iter().all(|&value| value <= px[3]));
        }
        Ok(())
    }

    #[test]
    fn visible_map_matches_the_full_wpf_overscan_crop() -> crate::Result<()> {
        let config = LiquidGlassConfig {
            use_gpu_refraction: false,
            ..Default::default()
        };
        let plan = plan(&config)?;
        let full = plan.map;
        let mut lens = CpuLens::default();
        lens.prepare_map(full, config.power_factor)?;
        let stride = usize::try_from(full.out_w)? * 6;
        let start = usize::try_from(full.notch_off_x)? * 6;
        let width = usize::try_from(full.notch_w)? * 6;
        let expected: Vec<i32> = lens
            .map
            .chunks_exact(stride)
            .take(usize::try_from(full.notch_h)?)
            .flat_map(|row| row[start..start + width].iter().copied())
            .collect();
        lens.prepare_map(plan.visible_map(), config.power_factor)?;
        assert_eq!(lens.map.len(), expected.len());
        assert!(lens.map == expected);
        Ok(())
    }

    #[test]
    fn cpu_glass_reuses_the_lens_but_refreshes_changed_pixels() -> crate::Result<()> {
        let config = LiquidGlassConfig {
            saturation: 0.0,
            brightness: 0.0,
            use_gpu_refraction: false,
            ..Default::default()
        };
        let plan = plan(&config)?;
        let mut source = vec![0xff26_74c8; plan.source_pixels()?];
        let mut lens = CpuLens::default();
        let first = lens.render(&plan, &config, &source)?;
        assert!(first.chunks_exact(4).all(|p| p == [200, 116, 38, 255]));
        let map_ptr = lens.map.as_ptr();
        source.fill(0xffcf_4511);
        let second = lens.render(&plan, &config, &source)?;
        assert!(second.chunks_exact(4).all(|p| p == [17, 69, 207, 255]));
        assert_eq!(map_ptr, lens.map.as_ptr());
        assert!(lens.render(&plan, &config, &source[1..]).is_err());
        Ok(())
    }

    #[test]
    fn glass_updates_the_real_shell_and_does_not_pollute_default_render_cache() -> crate::Result<()>
    {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        let mut renderer = Renderer::new(96, false)?;
        view.settings.idle_widget = "none".into();
        let time = SYSTEMTIME::default();
        let frame = view.frame(0.0);
        renderer.configure(&view.settings);
        renderer.draw(&frame, &time, &view)?;
        let original = renderer.surface.clone();
        view.settings.notch_style = "liquidglass".into();
        renderer.configure(&view.settings);
        let config = &view.settings.liquid_glass;
        let plan = plan(config)?;
        let mut lens = CpuLens::default();
        for (color, channel) in [(0xffcf_4511, 0), (0xff26_74c8, 2)] {
            let pixels = vec![color; plan.source_pixels()?];
            let bgra = lens.render(&plan, config, &pixels)?;
            renderer.set_glass(Some(Plate::from_bgra(&plan, config, bgra, false)?));
            renderer.draw(&frame, &time, &view)?;
            let center = renderer.surface.get_pixel(WIDTH / 2, 14);
            assert!(center[channel] > 150);
            assert!(
                renderer
                    .surface
                    .pixels()
                    .all(|p| p.0[..3].iter().all(|&c| c <= p[3]))
            );
            assert_eq!(renderer.surface.get_pixel(0, 0)[3], 0);
        }
        view.settings.notch_style = "default".into();
        renderer.configure(&view.settings);
        renderer.draw(&frame, &time, &view)?;
        assert!(renderer.surface == original);
        Ok(())
    }

    #[test]
    fn reduced_motion_locks_glass_expansion_to_zero() -> crate::Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        let open = view.frame(600.0);
        assert!(expansion(&open, &view) > 0.5);
        view.set_reduced(true);
        assert_eq!(expansion(&open, &view), 0.0);
        Ok(())
    }

    #[test]
    fn island_morph_continuously_interpolates_glass_origin_top_radius_and_inside() -> Result<()> {
        let mut frame = Frame {
            width: 240.0,
            height: 36.0,
            radius: 16.0,
            island_morph: Some(0.5),
            ..Default::default()
        };
        let placement = Placement {
            scale: 2.0,
            center: (960, 0),
            desktop: (0, 0, 1920, 1080),
            island: false,
        };
        let plan = Plan::new(&frame, &LiquidGlassConfig::default(), placement)?;
        assert!((plan.origin.1 - 8.0).abs() < 1e-6);
        assert!((plan.map.top_corner_radius - 8.0).abs() < 1e-6);
        let corner = (118.0, 2.0);
        let notch_in = inside(&frame, 0.0, 2.0, corner);
        let half_in = inside(&frame, 0.5, 2.0, corner);
        let island_in = inside(&frame, 1.0, 2.0, corner);
        assert!(notch_in > half_in && half_in > island_in);
        frame.island_morph = None;
        let flat = Plan::new(&frame, &LiquidGlassConfig::default(), placement)?;
        assert!(flat.origin.1.abs() < 1e-6 && flat.map.top_corner_radius.abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn pending_liquid_glass_renders_opaque_shell_without_ears() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings.idle_widget = "none".into();
        view.settings.notch_style = "liquidglass".into();
        let mut renderer = Renderer::new(96, false)?;
        renderer.configure(&view.settings);
        let frame = view.frame(0.0);
        renderer.draw(&frame, &SYSTEMTIME::default(), &view)?;
        let center = renderer.surface.get_pixel(WIDTH / 2, 14).0;
        assert_eq!(center[3], 255);
        let ear_x = WIDTH / 2 + round_to_i32_ties_even(frame.width * 0.5 + 4.0).cast_unsigned();
        assert_eq!(renderer.surface.get_pixel(ear_x, 2)[3], 0);
        Ok(())
    }

    fn premultiplied_gpu_bgra(plan: &Plan, frame: &Frame, power: f64, rgb: [u8; 3]) -> Vec<u8> {
        let (w, h) = plan.output_size();
        let scale = plan.map.out_scale;
        let mut bgra = vec![0u8; usize::try_from(w * h * 4).unwrap_or(0)];
        for y in 0..h {
            for x in 0..w {
                let lx = (f64::from(x) + 0.5 - plan.extent.0 * 0.5) / scale;
                let ly = (f64::from(y) + 0.5) / scale;
                let alpha = (inside(frame, 0.0, power, (lx, ly)) * scale + 0.5).clamp(0.0, 1.0);
                let idx = usize::try_from((y * w + x) * 4).unwrap_or(0);
                bgra[idx] = crate::render::byte(f64::from(rgb[2]) * alpha);
                bgra[idx + 1] = crate::render::byte(f64::from(rgb[1]) * alpha);
                bgra[idx + 2] = crate::render::byte(f64::from(rgb[0]) * alpha);
                bgra[idx + 3] = crate::render::byte(255.0 * alpha);
            }
        }
        bgra
    }

    fn assert_no_edge_trench(surface: &image::RgbaImage, row: u32, backdrop: [u8; 3]) {
        assert!(
            surface
                .pixels()
                .all(|p| p.0[..3].iter().all(|&c| c <= p[3]))
        );
        for col in 0..surface.width() {
            let px = surface.get_pixel(col, row).0;
            if px[3] == 0 {
                continue;
            }
            let keep = 1.0 - f64::from(px[3]) / 255.0;
            let comp_b = f64::from(px[2]) + keep * f64::from(backdrop[2]);
            assert!(
                comp_b >= f64::from(backdrop[2]) - 4.0,
                "dark edge trench at col {col}: px={px:?}, comp_b={comp_b}"
            );
        }
    }

    #[test]
    fn settled_gpu_silhouette_has_no_dark_outer_trench_at_fractional_dpi() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings.idle_widget = "none".into();
        view.settings.notch_style = "liquidglass".into();
        view.settings.liquid_glass.edge_highlight = 0.0;
        view.settings.liquid_glass.shadow_opacity = 0.0;
        let mut frame = view.frame(0.0);
        (frame.width, frame.height, frame.radius) = (500.0, 170.0, 20.0);
        let placement = Placement {
            scale: 1.25,
            center: (960, 0),
            desktop: (0, 0, 2560, 1440),
            island: false,
        };
        let plan = Plan::new(&frame, &view.settings.liquid_glass, placement)?;
        assert_eq!(plan.bleed, 0);
        let backdrop = [1u8, 42, 52];
        let bgra = premultiplied_gpu_bgra(
            &plan,
            &frame,
            view.settings.liquid_glass.power_factor,
            backdrop,
        );
        let plate = Plate::from_bgra(&plan, &view.settings.liquid_glass, bgra, true)?;
        assert!(plate.pixels.pixels().all(|px| px[3] == 255));
        let mut renderer = Renderer::new(120, false)?;
        renderer.configure(&view.settings);
        renderer.set_glass(Some(plate));
        renderer.draw(&frame, &SYSTEMTIME::default(), &view)?;
        assert_no_edge_trench(&renderer.surface, 120, backdrop);
        Ok(())
    }

    #[test]
    fn swar_translate_and_interpolate_rows_match_scalar_bit_for_bit() {
        let row_a: Vec<[u8; 4]> = (0_u32..64)
            .map(|i| {
                [
                    u8::try_from((i * 7 + 3) % 256).unwrap_or(0),
                    u8::try_from((i * 13 + 17) % 256).unwrap_or(0),
                    u8::try_from((i * 29 + 5) % 256).unwrap_or(0),
                    u8::try_from((i * 3 + 64) % 256).unwrap_or(0),
                ]
            })
            .collect();
        let row_b: Vec<[u8; 4]> = (0_u32..64)
            .map(|i| {
                [
                    u8::try_from((i * 19 + 9) % 256).unwrap_or(0),
                    u8::try_from((i * 5 + 211) % 256).unwrap_or(0),
                    u8::try_from((i * 11 + 77) % 256).unwrap_or(0),
                    u8::try_from((i * 17 + 128) % 256).unwrap_or(0),
                ]
            })
            .collect();
        for frac_q8 in [0_u32, 1, 64, 128, 193, 255] {
            let mut fast = vec![[0_u8; 4]; 64];
            translate_row(&row_a, &mut fast, frac_q8);
            let inv = 256 - frac_q8;
            let last = row_a.len() - 1;
            let expected: Vec<[u8; 4]> = (0..64)
                .map(|x| {
                    let (p0, p1) = (row_a[x], row_a[(x + 1).min(last)]);
                    std::array::from_fn(|c| {
                        u8::try_from(
                            (u32::from(p0[c]) * inv + u32::from(p1[c]) * frac_q8 + 128) >> 8,
                        )
                        .unwrap_or(0)
                    })
                })
                .collect();
            assert_eq!(fast, expected, "translate frac_q8={frac_q8}");
        }
        let cols: Vec<(u32, u32, u32)> = (0_u32..64)
            .map(|i| (i, (i + 1).min(63), (i * 37) % 257))
            .collect();
        for wy in [0_u32, 1, 63, 128, 255, 256] {
            let mut fast = vec![[0_u8; 4]; 64];
            interpolate_row([&row_a, &row_b], &mut fast, &cols, wy);
            let keep_y = 256 - wy;
            let expected: Vec<[u8; 4]> = cols
                .iter()
                .map(|&(lo, hi, wx)| {
                    let keep_x = 256 - wx;
                    let (a0, a1, b0, b1) = (
                        row_a[lo as usize],
                        row_a[hi as usize],
                        row_b[lo as usize],
                        row_b[hi as usize],
                    );
                    std::array::from_fn(|c| {
                        let top = u32::from(a0[c]) * keep_x + u32::from(a1[c]) * wx;
                        let bot = u32::from(b0[c]) * keep_x + u32::from(b1[c]) * wx;
                        u8::try_from((top * keep_y + bot * wy + 32_768) >> 16).unwrap_or(0)
                    })
                })
                .collect();
            assert_eq!(fast, expected, "interpolate wy={wy}");

            let mut vert = vec![[0_u8; 4]; 64];
            interpolate_vertical_row(&row_a, &row_b, &mut vert, wy);
            let expected_vert: Vec<[u8; 4]> = (0..64)
                .map(|x| {
                    let (p0, p1) = (row_a[x], row_b[x]);
                    std::array::from_fn(|c| {
                        u8::try_from((u32::from(p0[c]) * keep_y + u32::from(p1[c]) * wy + 128) >> 8)
                            .unwrap_or(0)
                    })
                })
                .collect();
            assert_eq!(vert, expected_vert, "interpolate_vertical wy={wy}");
        }
    }

    #[test]
    fn restore_unclipped_gpu_rgba_matches_two_pass_reference() {
        let (w, h) = (24usize, 8usize);
        let mut raw = vec![0u8; w * h * 4];
        for y in 1..h - 1 {
            for x in 0..w {
                let idx = (y * w + x) * 4;
                let a = if x < 2 || x >= w - 2 {
                    12u8
                } else if x == 2 || x == w - 3 {
                    96u8
                } else if y == 3 && x == 10 {
                    16u8
                } else {
                    255u8
                };
                raw[idx] = u8::try_from((x * 9 + y * 5) % usize::from(a.max(1))).unwrap_or(0);
                raw[idx + 1] = u8::try_from((x * 7 + y * 11) % usize::from(a.max(1))).unwrap_or(0);
                raw[idx + 2] = u8::try_from((x * 13 + y * 3) % usize::from(a.max(1))).unwrap_or(0);
                raw[idx + 3] = a;
            }
        }
        let mut expected = raw.clone();
        let exp_px = expected.as_chunks_mut::<4>().0;
        let mut valid = vec![false; h];
        for (ry, row) in exp_px.chunks_exact_mut(w).enumerate() {
            if let Some(first) = row.iter().position(|p| p[3] >= GPU_UNPREMUL_MIN_ALPHA) {
                let last = row
                    .iter()
                    .rposition(|p| p[3] >= GPU_UNPREMUL_MIN_ALPHA)
                    .unwrap();
                for p in &mut row[first..=last] {
                    if p[3] >= GPU_UNPREMUL_MIN_ALPHA {
                        *p = unpremultiply_pixel(*p);
                    }
                }
                let le = row[first];
                row[..first].fill(le);
                let mut carry = le;
                for p in &mut row[first..=last] {
                    if p[3] == 255 {
                        carry = *p;
                    } else {
                        *p = carry;
                    }
                }
                let re = row[last];
                row[last + 1..].fill(re);
                valid[ry] = true;
            }
        }
        for ry in 0..h {
            if !valid[ry] {
                let src = (0..h)
                    .filter(|&o| valid[o])
                    .min_by_key(|&o| o.abs_diff(ry))
                    .unwrap();
                exp_px.copy_within(src * w..(src + 1) * w, ry * w);
            }
        }
        restore_unclipped_gpu_rgba(&mut raw, w);
        assert_eq!(raw, expected);
    }

    #[test]
    fn parallel_presented_dispatch_gates_small_and_medium_surfaces() {
        assert!(!should_parallel_presented(346, 51));
        assert!(!should_parallel_presented(800, 63));
        assert!(!should_parallel_presented(400, 64));
        assert!(!should_parallel_presented(749, 64));
        assert!(should_parallel_presented(750, 64));
        assert!(should_parallel_presented(960, 500));
    }

    #[test]
    fn plate_buffer_pool_reuses_two_slots_and_align_columns() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        let config = LiquidGlassConfig {
            use_gpu_refraction: true,
            ..Default::default()
        };
        let mut frame = view.frame(0.0);
        frame.morphing = true;
        let placement = Placement {
            scale: 1.5,
            center: (960, 0),
            desktop: (0, 0, 2560, 1440),
            island: false,
        };
        let compact_plan = Plan::new(&frame, &config, placement)?;
        let (cw, ch) = compact_plan.output_size();
        let bytes = usize::try_from(cw * ch * 4)?;
        let pool = Arc::new(PlateBufferPool::default());

        let mut src_a = pool.take_pixels(bytes);
        src_a.fill(0x9A);
        let expected = Plate::from_bgra(&compact_plan, &config, src_a.clone(), true)?
            .pixels
            .as_raw()
            .clone();
        let mut plate_a = Plate::from_bgra_pooled(
            (&compact_plan, &config),
            src_a,
            true,
            Some(Arc::clone(&pool)),
        )?;
        assert_eq!(plate_a.pixels.as_raw(), &expected);
        let ptr_source_a = plate_a.gpu.as_ref().ok_or("gpu")?.source.as_raw().as_ptr();
        let mut live_frame = frame;
        live_frame.width += 180.0;
        plate_a.align(&worker::Request {
            plan: Plan::new(&live_frame, &config, placement)?,
            config: config.clone(),
            interval_ms: 1000.0 / 60.0,
            expansion: 0.25,
            input: interaction::LensInput::SHADER_DEFAULTS,
            invisible_mode: false,
        });
        let ptr_cols_a = plate_a.gpu.as_ref().ok_or("gpu")?.align_columns.as_ptr();
        drop(plate_a);
        assert_eq!(pool.slot_counts(), (2, 1));

        let mut src_b = pool.take_pixels(bytes);
        assert_eq!(src_b.as_ptr(), ptr_source_a);
        src_b.fill(0x9A);
        let plate_b = Plate::from_bgra_pooled(
            (&compact_plan, &config),
            src_b,
            true,
            Some(Arc::clone(&pool)),
        )?;
        assert_eq!(
            plate_b.gpu.as_ref().ok_or("gpu")?.align_columns.as_ptr(),
            ptr_cols_a
        );
        assert_eq!(plate_b.pixels.as_raw(), &expected);
        Ok(())
    }

    #[test]
    fn plate_buffer_pool_bounds_slots_and_shrinks_oversized_buffers() {
        let pool = PlateBufferPool::default();
        pool.recycle_pixels(vec![0; 1024]);
        pool.recycle_pixels(vec![0; 2048]);
        pool.recycle_pixels(vec![0; 4096]);
        assert_eq!(pool.slot_counts().0, 2);

        let compact_bytes = 70_584;
        pool.clear();
        pool.recycle_pixels(vec![0; 2 * 1024 * 1024]);
        assert!(pool.has_oversized_buffers(compact_bytes));
        pool.shrink_oversized(compact_bytes);
        assert!(!pool.has_oversized_buffers(compact_bytes));
        let shrunk = pool.take_pixels(compact_bytes);
        assert!(shrunk.capacity() <= compact_bytes.max(BUFFER_SHRINK_FLOOR_BYTES) * 2);
    }

    #[test]
    fn cpu_lens_shrinks_oversized_buffers_without_changing_pixels() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        let config = LiquidGlassConfig {
            use_gpu_refraction: false,
            ..Default::default()
        };
        let placement = Placement {
            scale: 1.5,
            center: (960, 0),
            desktop: (0, 0, 2560, 1440),
            island: false,
        };
        let mut expanded_frame = view.frame(0.0);
        (expanded_frame.width, expanded_frame.height) = (640.0, 360.0);
        let expanded_plan = Plan::new(&expanded_frame, &config, placement)?;
        let compact_plan = Plan::new(&view.frame(0.0), &config, placement)?;

        let mut lens = CpuLens::default();
        let expanded_src = vec![0xFF55_7799; expanded_plan.source_pixels()?];
        let _ = lens.render_bgra(&expanded_plan, &config, &expanded_src)?;
        let peak_map_cap = lens.map.capacity();

        let compact_src = vec![0xFF33_66AA; compact_plan.source_pixels()?];
        let before_shrink = lens
            .render_bgra(&compact_plan, &config, &compact_src)?
            .to_vec();
        assert!(lens.has_oversized_buffers());
        lens.shrink_oversized();
        assert!(!lens.has_oversized_buffers());
        assert!(lens.map.capacity() < peak_map_cap / 2);

        let after_shrink = lens
            .render_bgra(&compact_plan, &config, &compact_src)?
            .to_vec();
        assert_eq!(before_shrink, after_shrink);
        Ok(())
    }

    fn synthetic_bgra_source(count: usize, seed: u32) -> Vec<u32> {
        (0..count)
            .map(|i| {
                let n = u32::try_from(i).unwrap_or(0).wrapping_add(seed);
                let b = (n.wrapping_mul(37).wrapping_add(11)) & 0xFF;
                let g = (n.wrapping_mul(73).wrapping_add(29)) & 0xFF;
                let r = (n.wrapping_mul(131).wrapping_add(53)) & 0xFF;
                b | (g << 8) | (r << 16) | 0xFF00_0000
            })
            .collect()
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "Test reference mirrors render_bgra float color parameters"
    )]
    fn full_blur_reference_render(
        plan: &Plan,
        config: &LiquidGlassConfig,
        source: &[u32],
    ) -> Result<Vec<u8>> {
        let mut lens = CpuLens::default();
        let map = plan.visible_map();
        lens.prepare_map(map, config.power_factor)?;
        let src_bytes = gpu::source_as_le_bytes(source);
        let (w, h) = (map.src_w, map.src_h);
        let (active, count, _) =
            collect_active_radii((w, h), blur_sigma(config.blur_amount, map.out_scale))?;
        let mut cur = src_bytes.to_vec();
        let mut tmp = vec![0_u8; src_bytes.len()];
        for &radius in &active[..count] {
            box_blur_horizontal_parallel_fast(
                &cur,
                &mut tmp,
                HorizontalBlurRegion {
                    w,
                    radius,
                    y0: 0,
                    y1: h,
                },
            )?;
            box_blur_vertical_parallel_fast(
                &tmp,
                &mut cur,
                VerticalBlurRegion {
                    w,
                    h,
                    radius,
                    x0: 0,
                    x1: w,
                },
            )?;
        }
        let gather_src = if count > 0 { cur.as_slice() } else { src_bytes };
        let px_count = map.out_w * map.out_h;
        let mut out = vec![0_u8; usize::try_from(px_count)? * 4];
        refract_gather_parallel_fast(
            gather_src,
            &mut out,
            &lens.map,
            RefractGatherConfig {
                src_stride: map.src_w * 4,
                start_pixel: 0,
                end_pixel: px_count,
                adjust_color: config.saturation.abs() > 1e-3 || config.brightness.abs() > 1e-3,
                sat_factor: (1.0 + config.saturation) as f32,
                bright_add: (config.brightness * 255.0) as f32,
            },
        )?;
        Ok(out)
    }

    fn assert_taps_within_bounds(
        map: &GlassMapParams,
        crop: Option<BlurCrop>,
        entries: &[i32],
        bounds: SampleBounds,
    ) {
        let (stride_w, ox, oy) = crop.map_or((map.src_w, 0, 0), |c| (c.crop_w, c.bx0, c.by0));
        for cell in entries.chunks_exact(6) {
            let taps = if cell[4] < 0 {
                &[(cell[0], cell[1]), (cell[2], cell[3])][..]
            } else {
                &[(cell[0], cell[1]), (cell[2], cell[3]), (cell[4], cell[5])][..]
            };
            for &(idx, aux) in taps {
                let px = idx >> 2;
                let (x, y) = (px % stride_w + ox, px / stride_w + oy);
                let dx = i32::from((aux & 1) != 0);
                let dy = i32::from((aux & 2) != 0);
                assert!(
                    x >= bounds.x0 && x + dx < bounds.x1,
                    "x={x} dx={dx} bounds={bounds:?}"
                );
                assert!(
                    y >= bounds.y0 && y + dy < bounds.y1,
                    "y={y} dy={dy} bounds={bounds:?}"
                );
            }
        }
    }

    #[test]
    fn cropped_cpu_blur_matches_full_buffer_bit_for_bit() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        let compact = view.frame(0.0);
        let mut expanded = compact;
        (expanded.width, expanded.height) = (512.0, 128.0);
        let cases = [
            (
                &compact,
                Placement {
                    scale: 1.0,
                    center: (960, 0),
                    desktop: (0, 0, 1920, 1080),
                    island: false,
                },
            ),
            (
                &expanded,
                Placement {
                    scale: 1.25,
                    center: (960, 0),
                    desktop: (0, 0, 1920, 1080),
                    island: false,
                },
            ),
            (
                &expanded,
                Placement {
                    scale: 1.5,
                    center: (120, 0),
                    desktop: (0, 0, 1920, 1080),
                    island: true,
                },
            ),
            (
                &compact,
                Placement {
                    scale: 1.25,
                    center: (1890, 0),
                    desktop: (0, 0, 1920, 1080),
                    island: true,
                },
            ),
        ];
        let configs = [
            LiquidGlassConfig {
                use_gpu_refraction: false,
                ..Default::default()
            },
            LiquidGlassConfig {
                use_gpu_refraction: false,
                blur_amount: 0.85,
                refraction: 1.6,
                edge_bend: 1.4,
                distortion: 0.9,
                chromatic_aberration: 1.2,
                ..Default::default()
            },
        ];
        let mut lens = CpuLens::default();
        for (cfg_i, config) in configs.iter().enumerate() {
            for (case_i, &(frame, placement)) in cases.iter().enumerate() {
                let plan = Plan::new(frame, config, placement)?;
                let source = synthetic_bgra_source(
                    plan.source_pixels()?,
                    u32::try_from(cfg_i * 17 + case_i).unwrap_or(0),
                );
                lens.pixels.fill(0xA5);
                lens.scratch.fill(0x5A);
                lens.blur_crop.fill(0x3C);
                let actual = lens.render_bgra(&plan, config, &source)?.to_vec();
                let bounds = lens.sample_bounds.ok_or("missing sample bounds")?;
                assert_taps_within_bounds(&plan.visible_map(), lens.crop, &lens.map, bounds);
                let expected = full_blur_reference_render(&plan, config, &source)?;
                assert_eq!(actual, expected, "cfg={cfg_i} case={case_i}");
            }
        }
        Ok(())
    }

    #[test]
    fn unpremultiply_recip24_matches_exact_division_for_all_inputs() {
        for alpha in 1_u8..=254 {
            let a16 = u16::from(alpha);
            for ch in 0_u8..=255 {
                let expected =
                    u8::try_from(((u16::from(ch) * 255 + a16 / 2) / a16).min(255)).unwrap_or(255);
                let got = unpremultiply_pixel([ch, ch.wrapping_add(1), ch.wrapping_add(2), alpha]);
                assert_eq!(got[0], expected, "ch={ch} alpha={alpha}");
                assert_eq!(got[3], 255);
            }
        }
        assert_eq!(unpremultiply_pixel([12, 34, 56, 0]), [12, 34, 56, 255]);
        assert_eq!(unpremultiply_pixel([12, 34, 56, 255]), [12, 34, 56, 255]);
    }

    #[test]
    fn fused_from_bgra_slice_pooled_matches_from_bgra_bit_for_bit() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        let config = LiquidGlassConfig {
            use_gpu_refraction: false,
            ..Default::default()
        };
        let mut exact_frame = view.frame(0.0);
        (exact_frame.width, exact_frame.height) = (512.0, 128.0);
        let mut shifted_frame = exact_frame;
        shifted_frame.width = 514.0;
        let placement = Placement {
            scale: 1.25,
            center: (960, 0),
            desktop: (0, 0, 1920, 1080),
            island: false,
        };
        let pool = Arc::new(PlateBufferPool::default());
        for (idx, frame) in [&exact_frame, &shifted_frame].into_iter().enumerate() {
            let plan = Plan::new(frame, &config, placement)?;
            let (ow, oh) = plan.output_size();
            let bgra_u32 =
                synthetic_bgra_source(usize::try_from(ow * oh)?, u32::try_from(idx).unwrap_or(0));
            let bgra = gpu::source_as_le_bytes(&bgra_u32);
            let fused =
                Plate::from_bgra_slice_pooled((&plan, &config), bgra, Some(Arc::clone(&pool)))?;
            let reference = Plate::from_bgra(&plan, &config, bgra.to_vec(), false)?;
            assert_eq!(
                fused.pixels.as_raw(),
                reference.pixels.as_raw(),
                "case={idx}"
            );
            assert_eq!(fused.pixels.dimensions(), reference.pixels.dimensions());
        }
        Ok(())
    }
}
