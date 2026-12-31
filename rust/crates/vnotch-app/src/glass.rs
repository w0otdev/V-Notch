//! Liquid Glass capture geometry and optics shared with the WPF controller.
use crate::Result;
use crate::canvas::{Color, DARK_INK, HISTORY_SECONDARY, MUTED_TEXT, WHITE};
use crate::motion::Frame;
use material::LightRange;
use vnotch_core::glass::{
    GlassMapOpticsExt, GlassMapParams, HorizontalBlurRegion, RefractGatherConfig,
    RefractionLutParams, SamplingMarginParams, VerticalBlurRegion, box_blur_horizontal_parallel,
    build_refraction_lut, build_refraction_rows_parallel_with_ext, clamp_capture_origin,
    compute_rim_width, compute_sampling_margin, gaussian_box_radii,
};
use vnotch_core::imaging::palette::{get_contrast_ratio, get_relative_luminance};
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_core::settings::LiquidGlassConfig;
use vnotch_rust::simd::glass::{box_blur_vertical_parallel_fast, refract_gather_parallel_fast};

type Rect = (i32, i32, i32, i32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GlassAccess {
    Live,
    Opaque,
    Contrast { fill: Color, ink: Color },
}

impl GlassAccess {
    pub(crate) fn system() -> Self {
        use vnotch_rust::sys::m12::cadence_registry::{
            high_contrast_colors, read_system_transparency,
        };

        if cfg!(test) {
            return Self::Live;
        }
        Self::from_preferences(read_system_transparency(), high_contrast_colors())
    }

    fn from_preferences(transparency: bool, contrast: Option<(Color, Color)>) -> Self {
        if let Some((mut fill, mut ink)) = contrast {
            if get_relative_luminance(fill) > get_relative_luminance(ink) {
                std::mem::swap(&mut fill, &mut ink);
            }
            if get_contrast_ratio(fill, MUTED_TEXT) < 4.5 {
                fill = [0; 3];
            }
            if get_contrast_ratio(fill, ink) < 4.5 {
                ink = WHITE;
            }
            Self::Contrast { fill, ink }
        } else if transparency {
            Self::Live
        } else {
            Self::Opaque
        }
    }
}

fn panel_opacity(frame: &Frame) -> f64 {
    frame
        .content_alpha
        .max(frame.nav_alpha)
        .max(frame.mixer_alpha)
        .max(frame.timer_alpha)
        .max(frame.settings_alpha)
        .max(frame.camera_alpha)
        .max(frame.notes_alpha)
        .max(frame.usage_alpha)
        .max(frame.tray_alpha)
}

fn notice_opacity(frame: &Frame) -> f64 {
    frame
        .notification
        .map_or(0., |pose| pose.alpha)
        .max(frame.device.map_or(0., |pose| pose.alpha))
}

fn material_density(frame: &Frame) -> f64 {
    let reading = frame
        .notes_alpha
        .max(frame.usage_alpha)
        .max(frame.content_alpha * frame.lyrics_blend);
    let compact = frame
        .music
        .map_or(0., |pose| pose.alpha)
        .max(frame.volume.map_or(0., |pose| pose.alpha));
    (panel_opacity(frame) * 0.65)
        .max(frame.tray_alpha * 0.85)
        .max(reading)
        .max(notice_opacity(frame) * 0.55)
        .max(compact * 0.15)
        .clamp(0.0, 1.0)
}

pub(crate) fn text_ink(frame: &Frame, idle: bool, compact_ink: Color) -> Option<(Color, f64)> {
    let notice = notice_opacity(frame);
    let panel = panel_opacity(frame);
    if notice > 0. || panel > 0. {
        let media = frame.content_alpha > 0.
            && notice <= 0.
            && frame.notes_alpha <= 0.
            && frame.usage_alpha <= 0.
            && frame.tray_alpha <= 0.;
        let ink = if media {
            frame.transport.palette.artist_ink
        } else {
            MUTED_TEXT
        };
        return Some((ink, panel.max(notice)));
    }
    if let Some(volume) = frame.volume {
        return Some((WHITE, volume.alpha));
    }
    let widget = if idle { frame.idle_alpha } else { 0. };
    let opacity = widget.max(frame.music.map_or(0., |pose| pose.alpha));
    (opacity > 0.).then_some((compact_ink, opacity))
}

pub(crate) fn canvas_brightness(image: &image::RgbaImage, requested: f64) -> f64 {
    let shade = LightRange::sample(image).overlay(HISTORY_SECONDARY, 0)[3];
    requested.min(f64::from(255 - shade) / 255.)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    pub source: Rect,
    pub map: GlassMapParams,
    extent: (f64, f64),
    origin: (f64, f64),
    bleed: i32,
    density: f64,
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
    fn blur(&self, config: &LiquidGlassConfig) -> f64 {
        crate::motion::mix(config.blur_amount, 1.0, self.density * 0.32)
    }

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
            density: material_density(frame),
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

#[derive(Default)]
pub struct CpuLens {
    geometry: Option<(GlassMapParams, f64)>,
    map: Vec<i32>,
    pixels: Vec<u8>,
    scratch: Vec<u8>,
    output: Vec<u8>,
}

impl CpuLens {
    fn prepare_map(&mut self, map: GlassMapParams, power_factor: f64) -> Result<()> {
        if self.geometry == Some((map, power_factor)) {
            return Ok(());
        }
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
        let count = map
            .out_w
            .checked_mul(map.out_h)
            .and_then(|n| n.checked_mul(6))
            .ok_or("glass map size overflow")?;
        self.geometry = None;
        self.map.resize(usize::try_from(count)?, 0);
        let optics = GlassMapOpticsExt {
            power_factor,
            anchor_top_center_distortion: true,
        };
        build_refraction_rows_parallel_with_ext(&map, optics, &lut, &mut self.map)?;
        self.geometry = Some((map, power_factor));
        Ok(())
    }

    fn blur(&mut self, map: &GlassMapParams, amount: f64) -> Result<()> {
        let (w, h) = (map.src_w, map.src_h);
        let sigma = blur_sigma(amount, map.out_scale);
        let mut radii = [0; 3];
        gaussian_box_radii(sigma, 3, &mut radii)?;
        for radius in radii {
            let radius = radius.clamp(0, (w.min(h) / 2).max(0));
            if radius == 0 {
                continue;
            }
            self.scratch.resize(self.pixels.len(), 0);
            box_blur_horizontal_parallel(
                &self.pixels,
                &mut self.scratch,
                HorizontalBlurRegion {
                    w,
                    radius,
                    y0: 0,
                    y1: h,
                },
            )?;
            box_blur_vertical_parallel_fast(
                &self.scratch,
                &mut self.pixels,
                VerticalBlurRegion {
                    w,
                    h,
                    radius,
                    x0: 0,
                    x1: w,
                },
            )?;
        }
        Ok(())
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "Gather uses the same float color parameters as the WPF bridge"
    )]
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
        self.prepare_map(map, config.power_factor)?;
        self.pixels.resize(source.len() * 4, 0);
        for (pixel, word) in self.pixels.as_chunks_mut::<4>().0.iter_mut().zip(source) {
            *pixel = word.to_le_bytes();
        }
        self.blur(&map, plan.blur(config))?;
        let count = map.out_w * map.out_h;
        self.output.resize(usize::try_from(count)? * 4, 0);
        refract_gather_parallel_fast(
            &self.pixels,
            &mut self.output,
            &self.map,
            RefractGatherConfig {
                src_stride: map.src_w * 4,
                start_pixel: 0,
                end_pixel: count,
                adjust_color: config.saturation.abs() > 1e-3 || config.brightness.abs() > 1e-3,
                sat_factor: (1.0 + config.saturation) as f32,
                bright_add: (config.brightness * 255.0) as f32,
            },
        )?;
        Ok(&self.output)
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
    spare: std::sync::Weak<parking_lot::Mutex<Vec<u8>>>,
    submitted: Plan,
    fitted: Plan,
    lighting: LiquidGlassConfig,
    align_columns: Vec<(u32, u32, u32)>,
}

impl Drop for GpuBackdrop {
    fn drop(&mut self) {
        const MAX_SPARE_BYTES: usize = 4 * 1024 * 1024;
        if self.source.as_raw().capacity() <= MAX_SPARE_BYTES
            && let Some(spare) = self.spare.upgrade()
            && let Some(mut slot) = spare.try_lock()
            && slot.is_empty()
        {
            *slot = std::mem::replace(&mut self.source, image::RgbaImage::new(0, 0)).into_raw();
        }
    }
}

/// Premultiplied backdrop and material, without controls or the exterior shadow.
pub struct Plate {
    pixels: image::RgbaImage,
    light: LightRange,
    gpu: Option<GpuBackdrop>,
    pub power: f64,
    pub shadow: f64,
    pub spread: f64,
}

fn pixel_bounds((width, height): (f64, f64)) -> (u32, u32) {
    let half = round_to_i32_ties_even((width * 0.5).ceil()).max(1);
    let rows = round_to_i32_ties_even(height.ceil()).max(1);
    (half.cast_unsigned() * 2, rows.cast_unsigned())
}

// WPF centers the logical lens at fractional coordinates, then translates
// the D3D surface back by the shader's whole-pixel animation bleed.
fn aligned_image(
    source: &image::RgbaImage,
    extent: (f64, f64),
    bleed: u32,
    material: Option<&material::RowMaterial<'_>>,
) -> image::RgbaImage {
    let (width, height) = pixel_bounds(extent);
    let mut pixels = image::RgbaImage::new(width, height);
    let offset = (f64::from(width) - extent.0) * 0.5;
    let axis = Span {
        scale: 1.0,
        offset: -f64::from(bleed),
    };
    let mut columns = Vec::new();
    sample_presented(
        (source, &mut pixels),
        ([axis; 2], offset),
        &mut columns,
        material,
    );
    pixels
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Bilinear weights in 0..=1 map cleanly to 0..=256"
)]
fn fill_sample_columns(
    columns: &mut Vec<(u32, u32, u32)>,
    horizontal: Span,
    (width, last_x, left): (u32, u32, f64),
) {
    columns.clear();
    columns.reserve(width as usize);
    for x in 0..width {
        let (lo, hi, fx) = horizontal.sample(f64::from(x) + 0.5 - left, last_x);
        columns.push((lo as u32, hi as u32, (fx * 256.0).round() as u32));
    }
}

fn dispatch_presented_rows(
    dst: &mut [[u8; 4]],
    width: usize,
    height: u32,
    paint_row: impl Fn(u32, &mut [[u8; 4]]) + Sync,
) {
    use rayon::prelude::*;
    if height >= 64 {
        dst.par_chunks_mut(16 * width)
            .enumerate()
            .for_each(|(stripe, chunk)| {
                let y0 = u32::try_from(stripe * 16).unwrap_or(0);
                for (dy, row) in chunk.chunks_exact_mut(width).enumerate() {
                    paint_row(y0 + u32::try_from(dy).unwrap_or(0), row);
                }
            });
    } else {
        for (y, row) in (0_u32..).zip(dst.chunks_exact_mut(width)) {
            paint_row(y, row);
        }
    }
}

enum PresentedMode<'a> {
    Translate { start: usize, frac_q8: u32 },
    VerticalOnly { start: usize },
    General { columns: &'a [(u32, u32, u32)] },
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
    let (last_x, last_y) = (source.width() - 1, source.height() - 1);
    let (start, _, fraction) = horizontal.sample(0.5 - left, last_x);
    let horiz_unit = (horizontal.scale - 1.0).abs() < f64::EPSILON
        && horizontal.offset + left <= 0.0
        && start + width <= stride;
    let frac_q8 = (fraction * 256.0).round() as u32;
    let mode = if horiz_unit
        && (vertical.scale - 1.0).abs() < f64::EPSILON
        && vertical.offset.fract() == 0.0
    {
        PresentedMode::Translate { start, frac_q8 }
    } else if horiz_unit && frac_q8 == 0 {
        PresentedMode::VerticalOnly { start }
    } else {
        fill_sample_columns(columns, horizontal, (pixels.width(), last_x, left));
        PresentedMode::General {
            columns: columns.as_slice(),
        }
    };
    let src = source.as_raw().as_chunks::<4>().0;
    let dst = pixels.as_flat_samples_mut().samples.as_chunks_mut::<4>().0;
    dispatch_presented_rows(dst, width, height, |y, row| {
        sample_presented_row((src, stride, last_y), (y, row), vertical, &mode);
        if let Some(mat) = material {
            mat.apply_row(y, row);
        }
    });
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
    for (x, out) in row.iter_mut().enumerate() {
        let p0 = u32::from_le_bytes(source[x]);
        let p1 = u32::from_le_bytes(source[(x + 1).min(last)]);
        let rb = (((p0 & 0x00FF_00FF) * inv + (p1 & 0x00FF_00FF) * frac_q8 + 0x0080_0080) >> 8)
            & 0x00FF_00FF;
        let ga =
            (((p0 >> 8) & 0x00FF_00FF) * inv + ((p1 >> 8) & 0x00FF_00FF) * frac_q8 + 0x0080_0080)
                & 0xFF00_FF00;
        *out = (rb | ga).to_le_bytes();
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

#[allow(
    clippy::cast_possible_truncation,
    reason = "Weighted channel sum divided by 65536 fits strictly in 0..=255"
)]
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
    let ky = 256 - wy;
    for (out, &(lo, hi, wx)) in row.iter_mut().zip(columns) {
        let kx = 256 - wx;
        let w00 = u64::from(kx * ky);
        let w10 = u64::from(wx * ky);
        let w01 = u64::from(kx * wy);
        let w11 = u64::from(wx * wy);
        let (a0, a1) = (a[lo as usize], a[hi as usize]);
        let (b0, b1) = (b[lo as usize], b[hi as usize]);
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
        out[0] = (rb >> 16) as u8;
        out[1] = (ga >> 16) as u8;
        out[2] = (rb >> 48) as u8;
        out[3] = (ga >> 48) as u8;
    }
}

const GPU_UNPREMUL_MIN_ALPHA: u8 = 32;

fn unpremultiply_pixel(px: [u8; 4]) -> [u8; 4] {
    let alpha = u16::from(px[3]);
    if alpha == 0 || alpha == 255 {
        return [px[0], px[1], px[2], 255];
    }
    let scale = |channel: u8| {
        let num = u16::from(channel) * 255 + alpha / 2;
        u8::try_from((num / alpha).min(255)).unwrap_or(255)
    };
    [scale(px[0]), scale(px[1]), scale(px[2]), 255]
}

fn restore_gpu_row(row: &mut [[u8; 4]]) -> bool {
    if row.iter().all(|px| px[3] == 255) {
        return true;
    }
    let Some(first) = row.iter().position(|px| px[3] >= GPU_UNPREMUL_MIN_ALPHA) else {
        return false;
    };
    let last = row
        .iter()
        .rposition(|px| px[3] >= GPU_UNPREMUL_MIN_ALPHA)
        .unwrap_or(first);
    for px in &mut row[first..=last] {
        if px[3] >= GPU_UNPREMUL_MIN_ALPHA {
            *px = unpremultiply_pixel(*px);
        }
    }
    let left_edge = row[first];
    row[..first].fill(left_edge);
    let mut carry = left_edge;
    for px in &mut row[first..=last] {
        if px[3] == 255 {
            carry = *px;
        } else {
            *px = carry;
        }
    }
    let right_edge = row[last];
    row[last + 1..].fill(right_edge);
    true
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
    if valid_rows.iter().all(|&valid| valid) {
        return;
    }
    for row_idx in 0..height {
        if valid_rows[row_idx] {
            continue;
        }
        let source_row = (0..height)
            .filter(|&other| valid_rows[other])
            .min_by_key(|&other| other.abs_diff(row_idx));
        if let Some(src_idx) = source_row {
            let src_start = src_idx * width;
            pixels.copy_within(src_start..src_start + width, row_idx * width);
        } else {
            for px in &mut pixels[row_idx * width..(row_idx + 1) * width] {
                *px = unpremultiply_pixel(*px);
            }
        }
    }
}

impl Plate {
    fn from_rgba(
        plan: &Plan,
        config: &LiquidGlassConfig,
        source: image::RgbaImage,
        gpu: bool,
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
            let (pw, _) = pixel_bounds(plan.extent);
            let row_mat = material::RowMaterial::new(pw, plan, config, gpu);
            let pixels = aligned_image(
                &source,
                plan.extent,
                u32::try_from(plan.bleed)?,
                Some(&row_mat),
            );
            let backdrop = gpu.then_some(GpuBackdrop {
                source,
                spare: std::sync::Weak::new(),
                submitted: *plan,
                fitted: *plan,
                lighting: config.clone(),
                align_columns: Vec::new(),
            });
            (pixels, backdrop)
        };
        Ok(Self {
            light: LightRange::sample(&pixels),
            pixels,
            gpu: backdrop,
            power: config.power_factor,
            shadow: config.shadow_opacity.clamp(0.0, 1.0),
            spread: f64::from(config.shadow_spread.clamp(0, 60)),
        })
    }

    fn from_bgra_slice(plan: &Plan, config: &LiquidGlassConfig, bgra: &[u8]) -> Result<Self> {
        let (w, h) = plan.output_size();
        let (w, h) = (u32::try_from(w)?, u32::try_from(h)?);
        let expected = usize::try_from(u64::from(w) * u64::from(h) * 4)?;
        if bgra.len() != expected {
            return Err("invalid glass output buffer".into());
        }
        let mut rgba = vec![0; expected];
        for (src, dst) in bgra
            .as_chunks::<4>()
            .0
            .iter()
            .zip(rgba.as_chunks_mut::<4>().0)
        {
            *dst = [src[2], src[1], src[0], src[3]];
        }
        let source = image::RgbaImage::from_raw(w, h, rgba).ok_or("invalid glass bitmap")?;
        Self::from_rgba(plan, config, source, false)
    }

    fn from_bgra(
        plan: &Plan,
        config: &LiquidGlassConfig,
        mut bgra: Vec<u8>,
        gpu: bool,
    ) -> Result<Self> {
        let (w, h) = plan.output_size();
        let (w, h) = (u32::try_from(w)?, u32::try_from(h)?);
        if bgra.len() != usize::try_from(u64::from(w) * u64::from(h) * 4)? {
            return Err("invalid glass output buffer".into());
        }
        for px in bgra.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        if gpu && plan.bleed == 0 {
            restore_unclipped_gpu_rgba(&mut bgra, usize::try_from(w)?);
        }
        let source = image::RgbaImage::from_raw(w, h, bgra).ok_or("invalid glass bitmap")?;
        Self::from_rgba(plan, config, source, gpu)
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
            if raw.capacity() > needed.max(131_072) * 4 {
                raw.shrink_to(needed.max(131_072) * 2);
            }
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
        self.light = LightRange::sample(&self.pixels);
        self.shadow = config.shadow_opacity.clamp(0.0, 1.0);
        self.spread = f64::from(config.shadow_spread.clamp(0, 60));
        gpu.fitted = live.plan;
        gpu.lighting = config;
    }

    pub(crate) fn compact_ink(&self, frame: &Frame, previous: Color) -> Color {
        let compact = frame.page == vnotch_core::platform::NotchView::Compact
            && frame.volume.is_none()
            && notice_opacity(frame) <= 0.
            && panel_opacity(frame) <= 0.;
        if compact && self.light.dark_ink(previous == DARK_INK) {
            DARK_INK
        } else {
            WHITE
        }
    }

    pub(crate) fn reading_shade(&self) -> f64 {
        f64::from(self.light.overlay(MUTED_TEXT, 0)[3]) / 255.0
    }

    pub(crate) fn protect_text(
        &self,
        target: &mut image::RgbaImage,
        clip: crate::clock::Clip,
        (ink, opacity): (Color, f64),
        peak_glow: f64,
    ) {
        let overlay = self
            .light
            .overlay(ink, crate::render::byte(peak_glow))
            .map(|v| crate::render::byte(f64::from(v) * opacity.clamp(0., 1.)));
        if overlay[3] == 0 {
            return;
        }
        let stride = target.width() as usize;
        let pixels = target.as_mut().as_chunks_mut::<4>().0;
        for y in clip.top..clip.bottom {
            let start = y as usize * stride;
            let line = &mut pixels[start + clip.left as usize..start + clip.right as usize];
            material::apply_interior_span(line, overlay, None);
        }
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
    use vnotch_core::glass::{RoundedRectQuery, rounded_rect_edge_superellipse};
    let bx = frame.width * 0.5;
    let by = frame.height * 0.5;
    let radius = frame.radius.min(bx.min(by));
    rounded_rect_edge_superellipse(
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
    .inside
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::MainView;
    use crate::render::{Renderer, WIDTH};
    use windows_sys::Win32::Foundation::SYSTEMTIME;

    #[test]
    fn glass_readability_switches_ink_with_hysteresis_and_protects_mixed_backgrounds() {
        let image =
            |gray| image::RgbaImage::from_pixel(100, 30, image::Rgba([gray, gray, gray, 255]));
        let white = LightRange::sample(&image(255));
        let black = LightRange::sample(&image(0));
        let gray = LightRange::sample(&image(128));
        assert!(white.dark_ink(false));
        assert!(!black.dark_ink(true));
        assert!(!gray.dark_ink(false));
        assert!(gray.dark_ink(true));
        let mut split = image(255);
        for (x, _, pixel) in split.enumerate_pixels_mut() {
            if x < 50 {
                *pixel = image::Rgba([0, 0, 0, 255]);
            }
        }
        let mixed = LightRange::sample(&split);
        for (ink, background) in [(DARK_INK, [0; 3]), ([255; 3], [255; 3])] {
            let mut px = [background[0], background[1], background[2], 255];
            material::blend(&mut px, mixed.overlay(ink, 0));
            assert!(get_contrast_ratio(ink, [px[0], px[1], px[2]]) >= 4.5);
        }
    }

    #[test]
    fn bright_glass_uses_dark_compact_labels_and_shades_expanded_media() -> Result<()> {
        let config = LiquidGlassConfig::default();
        let plan = plan(&config)?;
        let (w, h) = plan.output_size();
        let src = image::RgbaImage::from_pixel(
            u32::try_from(w)?,
            u32::try_from(h)?,
            image::Rgba([255; 4]),
        );
        let plate = Plate::from_rgba(&plan, &config, src, false)?;
        let mut frame = Frame {
            page: vnotch_core::platform::NotchView::Compact,
            idle_alpha: 1.,
            ..Default::default()
        };
        assert_eq!(plate.compact_ink(&frame, WHITE), DARK_INK);
        assert!(text_ink(&frame, false, DARK_INK).is_none());
        assert_eq!(text_ink(&frame, true, DARK_INK), Some((DARK_INK, 1.)));
        frame.content_alpha = 1.;
        assert_eq!(plate.compact_ink(&frame, DARK_INK), WHITE);
        let ink = frame.transport.palette.artist_ink;
        assert_eq!(text_ink(&frame, true, WHITE), Some((ink, 1.)));
        let mut image = plate.pixels.clone();
        let clip = crate::clock::Clip {
            left: 0,
            top: 0,
            right: image.width(),
            bottom: image.height(),
        };
        let original = image.clone();
        plate.protect_text(&mut image, clip, (ink, 0.), 0.);
        assert_eq!(image, original);
        plate.protect_text(&mut image, clip, (ink, 1.), 0.);
        let [r, g, b, _] = image.get_pixel(image.width() / 2, image.height() / 2).0;
        assert!(get_contrast_ratio(ink, [r, g, b]) >= 4.5);
        Ok(())
    }

    #[test]
    fn glass_lyrics_limit_bright_video_and_keep_dark_frames_at_user_brightness() {
        let video =
            |gray| image::RgbaImage::from_pixel(64, 48, image::Rgba([gray, gray, gray, 255]));
        assert!((canvas_brightness(&video(16), 0.7) - 0.7).abs() < f64::EPSILON);
        assert!((canvas_brightness(&video(255), 0.2) - 0.2).abs() < f64::EPSILON);
        let white = crate::render::byte(canvas_brightness(&video(255), 1.) * 255.);
        assert!(get_contrast_ratio(HISTORY_SECONDARY, [white; 3]) >= 4.5);
    }

    #[test]
    fn expanded_glass_softens_detail_without_rewriting_the_preset() -> Result<()> {
        let config = LiquidGlassConfig::default();
        let mut plan = plan(&config)?;
        let compact = plan.blur(&config);
        plan.density = material_density(&Frame {
            content_alpha: 1.,
            ..Frame::default()
        });
        let expanded = plan.blur(&config);
        plan.density = material_density(&Frame {
            notes_alpha: 1.,
            ..Frame::default()
        });
        assert!(compact < expanded && expanded < plan.blur(&config));
        let notes = plan.blur(&config);
        plan.density = material_density(&Frame {
            content_alpha: 1.,
            lyrics_blend: 1.,
            ..Frame::default()
        });
        assert!((plan.blur(&config) - notes).abs() < f64::EPSILON);
        assert_eq!(config, LiquidGlassConfig::default());
        Ok(())
    }

    #[test]
    fn contrast_theme_uses_the_darker_system_swatch_for_light_content() {
        let white = [255; 3];
        let black = [0; 3];
        for pair in [(black, white), (white, black)] {
            let access = GlassAccess::from_preferences(true, Some(pair));
            assert_eq!(
                access,
                GlassAccess::Contrast {
                    fill: black,
                    ink: white
                }
            );
        }
        assert_eq!(
            GlassAccess::from_preferences(false, None),
            GlassAccess::Opaque
        );
        assert_eq!(GlassAccess::from_preferences(true, None), GlassAccess::Live);
    }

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
}
