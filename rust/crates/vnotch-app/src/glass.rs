//! Liquid Glass capture geometry and optics shared with the WPF controller.
use crate::Result;
#[cfg(test)]
use crate::canvas::DARK_INK;
use crate::canvas::{Color, HISTORY_SECONDARY, MUTED_TEXT, WHITE};
use crate::motion::Frame;
use material::LightRange;
use vnotch_core::glass::{
    GlassMapOpticsExt, GlassMapParams, HorizontalBlurRegion, RefractGatherConfig,
    RefractionLutParams, SamplingMarginParams, VerticalBlurRegion, box_blur_horizontal_parallel,
    build_refraction_lut, clamp_capture_origin, compute_rim_width, compute_sampling_margin,
    gaussian_box_radii, refraction::build_liquid_glass_map,
};
use vnotch_core::imaging::palette::{get_contrast_ratio, get_relative_luminance};
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_core::settings::LiquidGlassConfig;
use vnotch_rust::simd::glass::{box_blur_vertical_parallel_fast, refract_gather_parallel_fast};
use vnotch_rust::sys::m12::gpu_glass::{CompositionFrame, CompositionLayout, LensSampling};

type Rect = (i32, i32, i32, i32);

pub(crate) fn shell_config(settings: &vnotch_core::settings::NotchSettings) -> LiquidGlassConfig {
    if settings.liquid_glass_preset != "custom" {
        return crate::settings_glass::resolved(settings);
    }
    let mut config = settings.liquid_glass.clone();
    if config.use_gpu_refraction && !config.custom_regular && !config.dark_glass {
        config.variant = 1;
    }
    config
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GlassAccess {
    Live,
    Opaque,
    Contrast { fill: Color, ink: Color },
}

impl GlassAccess {
    pub(crate) fn for_liquid_glass(self) -> Self {
        match self {
            Self::Opaque => Self::Live,
            access => access,
        }
    }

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

pub(crate) fn content_shadow_alpha(frame: &Frame) -> f64 {
    let visible = panel_opacity(frame).max(frame.music.map_or(0., |pose| pose.alpha));
    (visible * (1. - frame.tray_alpha) * (1. - frame.glass_shadow_fade)).clamp(0., 1.)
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

pub(crate) fn text_ink(frame: &Frame, idle: f64, compact_ink: Color) -> Option<(Color, f64)> {
    if frame.page != vnotch_core::platform::NotchView::Compact
        || panel_opacity(frame) > 0.
        || notice_opacity(frame) > 0.
        || frame.volume.is_some()
    {
        return None;
    }
    let widget = frame.idle_alpha * idle;
    let opacity = widget.max(frame.music.map_or(0., |pose| pose.alpha));
    (opacity > 0.).then_some((compact_ink, opacity))
}

fn compressed_backdrop(color: Color) -> Color {
    let [r, g, b] = color.map(f64::from);
    let luma = (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.;
    if luma <= 0.28 {
        return color;
    }
    let excess = luma - 0.28;
    let gain = 1. - excess * excess / ((excess + 0.21) * luma);
    color.map(|value| crate::render::byte(f64::from(value) * gain))
}

pub(crate) fn bright_pixel_weight([r, g, b]: Color) -> f64 {
    let luma = 0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b);
    ((luma - 64.) / 191.).clamp(0., 1.)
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
    spotlight: bool,
    pub(crate) menu: bool,
    density: f64,
    media: f64,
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
            refraction_b: config.refraction_b,
            refraction_c: config.refraction_c,
            refraction_d: config.refraction_d,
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

    pub fn spotlight(
        frame: &Frame,
        config: &LiquidGlassConfig,
        placement: Placement,
        origin: (f64, f64),
    ) -> Result<Self> {
        let mut plan = Self::at_origin(frame, config, placement, origin)?;
        plan.spotlight = true;
        Ok(plan)
    }

    pub(crate) fn menu(
        config: &LiquidGlassConfig,
        placement: Placement,
        [x, y, width, height]: crate::canvas::Rect,
        starts: [crate::canvas::Rect; 2],
    ) -> Result<Self> {
        let scale = placement.scale;
        let origin = ((x * scale).round_ties_even(), (y * scale).round_ties_even());
        let mut frame = Frame {
            width,
            height,
            radius: f64::from(crate::menu_motion::LiquidMorph::RADIUS),
            ..Default::default()
        };
        let mut plan = Self::at_origin(&frame, config, placement, origin)?;
        plan.menu = true;
        let (mut left, mut top) = (x, y);
        let (mut right, mut bottom) = (x + width, y + height);
        for [sx, sy, w, h] in starts {
            left = left.min(sx);
            top = top.min(sy);
            right = right.max(sx + w);
            bottom = bottom.max(sy + h);
        }
        frame.width = right - left;
        frame.height = bottom - top;
        if valid_extent((frame.width * scale, frame.height * scale)) {
            let region = placement.region(&frame, config, (left * scale, top * scale))?;
            plan.map.capture_shift_x += region.source.0 - plan.source.0;
            plan.map.capture_shift_y += region.source.1 - plan.source.1;
            plan.source = region.source;
            plan.map.src_w = plan.source.2;
            plan.map.src_h = plan.source.3;
            plan.source_pixels()?;
        }
        Ok(plan)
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
            spotlight: false,
            menu: false,
            media: if config.variant == 1 {
                (frame.content_alpha * (1.0 - frame.lyrics_blend)).clamp(0., 1.)
            } else {
                0.
            },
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

    fn lens_sampling(
        &self,
        live: &Self,
        config: &LiquidGlassConfig,
        bounds: (u32, u32),
    ) -> LensSampling {
        let bleed = f64::from(self.bleed);
        let left = (f64::from(bounds.0) - live.extent.0) * 0.5;
        LensSampling {
            offset: [
                gpu::scalar(left + (self.origin.0 - live.origin.0).round_ties_even() - bleed),
                gpu::scalar((self.origin.1 - live.origin.1).round_ties_even() - bleed),
            ],
            step: [1., 1.],
            opacity: gpu::scalar(config.opacity.clamp(0., 1.)),
            dimming: gpu::scalar(0.35 * live.media),
        }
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

fn white_menu_backdrop(map: &GlassMapParams, source: &[u32]) -> bool {
    let Ok(left) = usize::try_from(map.margin.saturating_sub(map.capture_shift_x)) else {
        return false;
    };
    let Ok(top) = usize::try_from(map.margin.saturating_sub(map.capture_shift_y)) else {
        return false;
    };
    let right = left + map.out_w.cast_unsigned() as usize;
    let bottom = top + map.out_h.cast_unsigned() as usize;
    let stride = map.src_w.cast_unsigned() as usize;
    right <= stride
        && bottom <= map.src_h.cast_unsigned() as usize
        && source[top * stride..bottom * stride]
            .chunks_exact(stride)
            .all(|row| {
                row[left..right]
                    .iter()
                    .all(|pixel| pixel & 0x00ff_ffff == 0x00ff_ffff)
            })
}

#[derive(Default)]
pub struct CpuLens {
    geometry: Option<(GlassMapParams, f64)>,
    map: Vec<i32>,
    shell: Vec<material::ShellSample>,
    pixels: Vec<u8>,
    scratch: Vec<u8>,
    output: Vec<u8>,
}

impl CpuLens {
    fn prepare_map(
        &mut self,
        map: GlassMapParams,
        power_factor: f64,
        lens: &[[f32; 4]; 32],
    ) -> Result<()> {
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
                refraction_d: map.refraction_d * if map.bevel_mode >= 1 { 0.58 } else { 1.0 },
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
        build_liquid_glass_map(&map, optics, &lut, &mut self.map)?;
        material::prepare_shell(&mut self.shell, &map, power_factor, &lut, lens)?;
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
        input: interaction::LensInput,
    ) -> Result<&[u8]> {
        if source.len() != plan.source_pixels()? {
            return Err("glass input length does not match the capture region".into());
        }
        let mut map = plan.visible_map();
        map.z_radius = config.z_radius;
        if plan.menu && map.chromatic_aberration > 0. && !white_menu_backdrop(&map, source) {
            map.chromatic_aberration = 0.;
        }
        let mut lens = gpu::shader_frame(&Plan { map, ..*plan }, config, input).lens;
        vnotch_core::glass::prepare_lens_constants(&mut lens);
        self.prepare_map(map, config.power_factor, &lens)?;
        let capture = gpu::source_as_le_bytes(source);
        self.pixels.clear();
        self.pixels.extend_from_slice(capture);
        self.blur(&map, config.blur_amount)?;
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
        material::shade_shell(
            &self.shell,
            (&self.pixels, capture, usize::try_from(map.src_w)? * 4),
            (
                self.map.as_chunks::<6>().0,
                self.output.as_chunks_mut::<4>().0,
            ),
            (config, &lens),
        )?;
        material::shade_contact(&mut self.output, &mut self.scratch, &map, &lens)?;
        Ok(&self.output)
    }

    #[cfg(test)]
    pub fn render(
        &mut self,
        plan: &Plan,
        config: &LiquidGlassConfig,
        source: &[u32],
    ) -> Result<Vec<u8>> {
        self.render_bgra(
            plan,
            config,
            source,
            interaction::LensInput::SHADER_DEFAULTS,
        )
        .map(<[u8]>::to_vec)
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
    composition: Option<CompositionFrame>,
    source: Option<image::RgbaImage>,
    spare: std::sync::Weak<parking_lot::Mutex<Vec<u8>>>,
    submitted: Plan,
    fitted: Plan,
    lighting: LiquidGlassConfig,
    align_columns: Vec<(u32, u32, u32)>,
}

impl Drop for Plate {
    fn drop(&mut self) {
        const MAX_SPARE_BYTES: usize = 8 * 1024 * 1024;
        let Some(gpu) = &mut self.gpu else { return };
        let source = gpu.source.as_mut().unwrap_or(&mut self.pixels);
        if source.as_raw().capacity() <= MAX_SPARE_BYTES
            && let Some(spare) = gpu.spare.upgrade()
            && let Some(mut slot) = spare.try_lock()
            && slot.is_empty()
        {
            *slot = std::mem::take(source).into_raw();
        }
    }
}

/// Premultiplied backdrop and material, without controls or the exterior shadow.
pub struct Plate {
    pixels: image::RgbaImage,
    light: Option<LightRange>,
    gpu: Option<GpuBackdrop>,
    pub power: f64,
    pub shadow: f64,
    pub spread: f64,
}

pub(crate) struct ComposedGlass {
    pub frame: CompositionFrame,
    pub layout: CompositionLayout,
    pub rows: u32,
}

pub(crate) struct GlassShape {
    pub size: (f64, f64),
    pub center_x: f64,
    pub top: f64,
    pub scale: f64,
    pub radii: (f64, f64),
    pub power: f64,
}

pub(crate) enum GlassSurface {
    Notch { glow: f64, mirrored: bool },
    Spotlight { readability: f64, fade: f64 },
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
    material: Option<&material::RowMaterial>,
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
    copy_only: bool,
    paint_row: impl Fn(u32, &mut [[u8; 4]]) + Sync,
) {
    use rayon::prelude::*;
    if !copy_only && dst.len() >= 196_608 && dst.len() >= 64 * width {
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
    material: Option<&material::RowMaterial>,
) {
    let (stride, width) = (source.width() as usize, pixels.width() as usize);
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
    let material = material.filter(|mat| !mat.is_identity());
    let copy_only =
        material.is_none() && matches!(mode, PresentedMode::Translate { frac_q8: 0, .. });
    dispatch_presented_rows(dst, width, copy_only, |y, row| {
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
    let (blocks, tail) = row.as_flattened().as_chunks::<16>();
    let mask = 0xff00_0000_ff00_0000_ff00_0000_ff00_0000_u128;
    let coverage = blocks
        .iter()
        .fold(mask, |bits, &block| bits & u128::from_le_bytes(block));
    if coverage == mask && tail.as_chunks::<4>().0.iter().all(|px| px[3] == 255) {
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
    row[..first].fill(left_edge);
    let mut carry = left_edge;
    for px in &mut row[first..=last] {
        if px[3] >= GPU_UNPREMUL_MIN_ALPHA {
            carry = unpremultiply_pixel(*px);
        }
        *px = carry;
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
    fn from_composition(
        plan: &Plan,
        config: &LiquidGlassConfig,
        frame: CompositionFrame,
    ) -> Result<Self> {
        let light = (!plan.spotlight && !plan.menu)
            .then(|| LightRange::sample_composition(&frame, plan, config))
            .transpose()?;
        let shadow = if plan.menu {
            config.shadow_opacity
        } else {
            light
                .as_ref()
                .map_or(0., |l| l.shadow_opacity(config.shadow_opacity))
        };
        Ok(Self {
            shadow,
            light,
            pixels: image::RgbaImage::default(),
            gpu: Some(GpuBackdrop {
                composition: Some(frame),
                source: None,
                spare: std::sync::Weak::new(),
                submitted: *plan,
                fitted: *plan,
                lighting: config.clone(),
                align_columns: Vec::new(),
            }),
            power: config.power_factor,
            spread: f64::from(config.shadow_spread.clamp(0, 60)),
        })
    }

    pub(crate) fn prepare_notch(&mut self) -> Result<()> {
        if self.light.is_none()
            && let Some(gpu) = &self.gpu
            && let Some(frame) = &gpu.composition
        {
            let light = LightRange::sample_composition(frame, &gpu.submitted, &gpu.lighting)?;
            self.shadow = light.shadow_opacity(gpu.lighting.shadow_opacity);
            self.light = Some(light);
        }
        Ok(())
    }

    pub(crate) fn composition_frame(&self) -> Option<&CompositionFrame> {
        self.gpu.as_ref()?.composition.as_ref()
    }

    pub(crate) fn compose(
        &self,
        shape: GlassShape,
        surface: GlassSurface,
        shadow: bool,
    ) -> Option<ComposedGlass> {
        use gpu::scalar;
        let gpu = self.gpu.as_ref()?;
        let frame = gpu.composition.as_ref()?.clone();
        let GlassShape { size: (w, h), center_x, top, scale, radii, power } = shape;
        let (cx, cy) = (center_x * scale, (top + h * 0.5) * scale);
        let (bx, by) = (w * 0.5 * scale, h * 0.5 * scale);
        let bound = bx.min(by);
        let bounds = pixel_bounds((w * scale, h * scale));
        let width = f64::from(bounds.0);
        let mut layout = CompositionLayout {
            center: [scalar(cx), scalar(cy)],
            half_size: [scalar(bx), scalar(by)],
            radii: [scalar((radii.0 * scale).min(bound)), scalar((radii.1 * scale).min(bound))],
            power: scalar(power),
            scale: scalar(scale),
            plate: [
                scalar(cx.round_ties_even() - width * 0.5),
                scalar((top * scale).round_ties_even()),
                scalar(width),
                scalar(f64::from(bounds.1)),
            ],
            columns: [0.; 2],
            sampling: gpu.submitted.lens_sampling(&gpu.fitted, &gpu.lighting, bounds),
            spotlight: false,
            shadow: 0.,
            normalization: scalar(20. / self.spread.max(1.)),
            glow: 0.,
            readability: 0.,
            light_grid: LightRange::grid(bounds),
            fade: 1.,
            mirrored: false,
            menu: None,
        };
        let (side, bottom) = match surface {
            GlassSurface::Notch { glow, mirrored } => {
                layout.mirrored = mirrored;
                layout.glow = scalar(glow);
                layout.shadow = if shadow { scalar(self.shadow) } else { 0. };
                (self.spread + 2., self.spread + 4.)
            }
            GlassSurface::Spotlight { readability, fade } => {
                layout.spotlight = true;
                layout.readability = scalar(readability.clamp(0., 1.));
                layout.shadow = f32::from(shadow);
                layout.fade = scalar(fade);
                (24., 25.)
            }
        };
        let extent = bx + side * scale;
        layout.columns = [scalar((cx - extent).floor()), scalar((cx + extent).ceil())];
        let offset = f64::from(gpu.lighting.advanced.shadow_offset.unwrap_or(0).max(0));
        let rows = crate::canvas::pixel_bound(((top + h + bottom + offset) * scale).ceil());
        Some(ComposedGlass { frame, layout, rows })
    }

    pub(crate) fn materialize(&mut self) -> Result<()> {
        if let Some(gpu) = self.gpu.as_ref()
            && let Some(frame) = &gpu.composition
        {
            let rgba = frame.read_rgba()?;
            let mut plate = Self::from_rgba_bytes(&gpu.submitted, &gpu.lighting, rgba, true)?;
            plate.align_to(&gpu.fitted, gpu.lighting.clone());
            *self = plate;
        }
        Ok(())
    }

    fn from_rgba(
        plan: &Plan,
        config: &LiquidGlassConfig,
        mut source: image::RgbaImage,
        gpu: bool,
    ) -> Result<Self> {
        let bounds = pixel_bounds(plan.extent);
        let aligned = plan.bleed == 0
            && source.dimensions() == bounds
            && (f64::from(bounds.0) - plan.extent.0).abs() < f64::EPSILON;
        let row_mat = material::RowMaterial::new(bounds.0, plan, config, gpu);
        let (pixels, original) = if aligned && row_mat.is_identity() {
            (source, None)
        } else if aligned && !gpu {
            material::apply(&mut source, &row_mat);
            (source, None)
        } else {
            let bleed = u32::try_from(plan.bleed)?;
            let pixels = aligned_image(&source, plan.extent, bleed, Some(&row_mat));
            (pixels, Some(source))
        };
        let light = LightRange::sample(&pixels);
        Ok(Self {
            shadow: light.shadow_opacity(config.shadow_opacity),
            light: Some(light),
            pixels,
            gpu: gpu.then(|| GpuBackdrop {
                composition: None,
                source: original,
                spare: std::sync::Weak::new(),
                submitted: *plan,
                fitted: *plan,
                lighting: config.clone(),
                align_columns: Vec::new(),
            }),
            power: config.power_factor,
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

    #[cfg(test)]
    fn from_bgra(
        plan: &Plan,
        config: &LiquidGlassConfig,
        mut bgra: Vec<u8>,
        gpu: bool,
    ) -> Result<Self> {
        for px in bgra.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        Self::from_rgba_bytes(plan, config, bgra, gpu)
    }

    fn from_rgba_bytes(
        plan: &Plan,
        config: &LiquidGlassConfig,
        mut rgba: Vec<u8>,
        gpu: bool,
    ) -> Result<Self> {
        let (w, h) = plan.output_size();
        let (w, h) = (u32::try_from(w)?, u32::try_from(h)?);
        if rgba.len() != usize::try_from(u64::from(w) * u64::from(h) * 4)? {
            return Err("invalid glass output buffer".into());
        }
        if gpu && plan.bleed == 0 {
            restore_unclipped_gpu_rgba(&mut rgba, usize::try_from(w)?);
        }
        let source = image::RgbaImage::from_raw(w, h, rgba).ok_or("invalid glass bitmap")?;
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
        self.align_to(&live.plan, live.lighting());
    }

    fn align_to(&mut self, plan: &Plan, config: LiquidGlassConfig) {
        let Some(gpu) = &mut self.gpu else { return };
        if gpu.fitted == *plan && gpu.lighting == config {
            return;
        }
        if gpu.composition.is_some() {
            self.power = config.power_factor;
            if let Some(light) = &self.light {
                self.shadow = light.shadow_opacity(config.shadow_opacity);
            }
            self.spread = f64::from(config.shadow_spread.clamp(0, 60));
            gpu.fitted = *plan;
            gpu.lighting = config;
            return;
        }
        let source = gpu
            .source
            .get_or_insert_with(|| std::mem::take(&mut self.pixels));
        let extent = plan.extent;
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
        let spans = gpu.submitted.presented_spans(plan);
        let row_mat = material::RowMaterial::new(width, plan, &config, true);
        sample_presented(
            (source, &mut self.pixels),
            (spans, left),
            &mut gpu.align_columns,
            Some(&row_mat),
        );
        self.power = config.power_factor;
        let light = LightRange::sample(&self.pixels);
        self.shadow = light.shadow_opacity(config.shadow_opacity);
        self.light = Some(light);
        self.spread = f64::from(config.shadow_spread.clamp(0, 60));
        gpu.fitted = *plan;
        gpu.lighting = config;
    }

    pub(crate) fn reading_shade(&self) -> f64 {
        self.light.as_ref().map_or(0., LightRange::reading_shade)
    }

    pub(crate) fn protect_text(
        &self,
        (target, clip): (&mut image::RgbaImage, crate::clock::Clip),
        (ink, opacity): (Color, f64),
        peak_glow: f64,
    ) {
        let Some(light) = &self.light else { return };
        let overlay = light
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
            material::apply_interior_span(line, overlay);
        }
    }

    pub(crate) fn compress_highlights(target: &mut image::RgbaImage, clip: crate::clock::Clip) {
        let stride = target.width() as usize;
        let pixels = target.as_mut().as_chunks_mut::<4>().0;
        for row in clip.top..clip.bottom {
            let offset = row as usize * stride;
            for pixel in &mut pixels[offset + clip.left as usize..offset + clip.right as usize] {
                let [r, g, b, alpha] = *pixel;
                let [red, green, blue] = compressed_backdrop([r, g, b]);
                *pixel = [red, green, blue, alpha];
            }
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
        if self.pixels.is_empty() || !valid_extent(extent) {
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

thread_local! {
    static INLINE_LENS: std::cell::Cell<(CpuLens, Vec<u32>)> = std::cell::Cell::default();
}

pub(crate) fn inline_menu(
    target: &mut crate::canvas::Target<'_>,
    rect: crate::canvas::Rect,
    radius: f64,
) -> Result<()> {
    let [_, _, width, height] = rect;
    let (reach, exponent) = liquid_rust::smooth_corner(
        gpu::scalar(radius),
        liquid_rust::IOS_SMOOTHING,
        gpu::scalar(width.min(height) * 0.5),
    );
    inline_frame(
        target,
        crate::menu_motion::LiquidFrame {
            rect,
            radius: f64::from(reach),
            exponent: f64::from(exponent),
        },
    )
}

pub(crate) fn inline_frame(
    target: &mut crate::canvas::Target<'_>,
    shape: crate::menu_motion::LiquidFrame,
) -> Result<()> {
    let [x, y, width, height] = shape.rect;
    let scale = target.scale;
    let (w, h) = target.image.dimensions();
    let mut clip = crate::tray_view::clip_subrect(target, shape.rect);
    clip.right = clip.right.min(w);
    clip.bottom = clip.bottom.min(h);
    if target.opacity <= 0. || clip.left >= clip.right || clip.top >= clip.bottom {
        return Ok(());
    }
    let placement = Placement {
        scale,
        center: (0, 0),
        desktop: (0, 0, i32::try_from(w)?, i32::try_from(h)?),
        island: true,
    };
    let origin = ((x + target.origin.0) * scale, (y + target.origin.1) * scale);
    let config = LiquidGlassConfig {
        use_gpu_refraction: false,
        power_factor: shape.exponent,
        ..crate::settings_glass::regular()
    };
    let frame = Frame {
        width,
        height,
        radius: shape.radius,
        ..Default::default()
    };
    let mut plan = Plan::at_origin(&frame, &config, placement, origin)?;
    plan.menu = true;
    let (left, top, cols, rows) = plan.source;
    let (mut lens, mut source) = INLINE_LENS.take();
    source.clear();
    source.reserve(plan.source_pixels()?);
    for row in top..top + rows {
        let start = (row.cast_unsigned() as usize * w as usize + left.cast_unsigned() as usize) * 4;
        let line = &target.image.as_raw()[start..start + cols.cast_unsigned() as usize * 4];
        source.extend(
            line.as_chunks::<4>()
                .0
                .iter()
                .map(|&[r, g, b, a]| u32::from_le_bytes([b, g, r, a])),
        );
    }
    let pixels = lens.render_bgra(
        &plan,
        &config,
        &source,
        interaction::LensInput::SHADER_DEFAULTS,
    )?;
    let stride = plan.map.notch_w.cast_unsigned();
    let ox = round_to_i32_ties_even(origin.0);
    let oy = round_to_i32_ties_even(origin.1);
    let _overlay = crate::canvas::GlassOverlay::begin();
    for row in clip.top..clip.bottom {
        let sy = (row.cast_signed() - oy)
            .clamp(0, plan.map.notch_h - 1)
            .cast_unsigned();
        let py = (f64::from(row) + 0.5 - origin.1) / scale;
        for col in clip.left..clip.right {
            let px = (f64::from(col) + 0.5 - origin.0) / scale - width * 0.5;
            let depth = inside(&frame, 1., shape.exponent, (px, py)) * scale;
            let coverage = (depth + 0.5).clamp(0., 1.);
            if coverage == 0. {
                continue;
            }
            let sx = (col.cast_signed() - ox)
                .clamp(0, plan.map.notch_w - 1)
                .cast_unsigned();
            let offset = (sy * stride + sx) as usize * 4;
            let color = [pixels[offset + 2], pixels[offset + 1], pixels[offset]];
            let edge = (0.5 + scale - depth).clamp(0., 1.);
            let shade = config.fresnel + 0.35 * bright_pixel_weight(color);
            let ink = crate::canvas::tint(color, crate::canvas::HISTORY_SURFACE, shade);
            let alpha = f64::from(target.image.get_pixel(col, row)[3]) / 255.;
            let lit = crate::canvas::tint(WHITE, ink, alpha * (1. - edge * config.edge_highlight));
            let opacity = crate::motion::mix(config.glow_weight, config.opacity, alpha);
            target.blend((col, row), lit, coverage * opacity);
        }
    }
    INLINE_LENS.set((lens, source));
    Ok(())
}

fn menu_depth(depth: f64, button: crate::canvas::Rect, point: (f64, f64), spacing: f64) -> f64 {
    let [left, top, width, height] = button;
    if spacing <= 0. || width <= 0. || height <= 0. || depth <= -spacing {
        return depth;
    }
    let radius = width.min(height) * 0.5;
    let dx = (point.0 - left - width * 0.5).abs() - width * 0.5 + radius;
    let dy = (point.1 - top - height * 0.5).abs() - height * 0.5 + radius;
    if dx.max(dy) >= radius + spacing {
        return depth;
    }
    let distance = dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - radius;
    let overlap = (spacing - (depth + distance).abs()).max(0.);
    if overlap == 0. && depth < 0. {
        return depth;
    }
    (depth.max(-distance) + overlap * overlap / (4. * spacing)).min(distance)
}

pub(crate) fn menu_shadow_opacity(config: &LiquidGlassConfig, enabled: bool) -> f64 {
    if !enabled {
        return 0.;
    }
    let opacity = config.shadow_opacity.clamp(0., 1.);
    opacity * (2. - opacity)
}

fn protect_menu_pixel(pixel: &mut [u8; 4], opacity: f64) {
    let [r, g, b, a] = *pixel;
    let peak = f64::from(r.max(g).max(b).saturating_add(255 - a));
    let headroom = 255. * (1. - crate::tray_view::GLASS_READING_SHADE);
    let excess = peak - headroom * 0.5;
    if excess > 0. {
        let shade = crate::render::byte(255. * opacity * excess / (headroom + excess));
        material::blend(pixel, [0, 0, 0, shade]);
    }
}

pub(crate) fn paint_menu(
    image: &mut image::RgbaImage,
    controls: &image::RgbaImage,
    (plate, config, shadow): (Option<&Plate>, &LiquidGlassConfig, bool),
    (frame, (left, top), scale): (crate::menu_motion::LiquidFrame, (f64, f64), f64),
    (button, spacing, opacity): (crate::canvas::Rect, f64, f64),
) {
    use crate::render::byte;
    let [_, _, width, height] = frame.rect;
    if image.dimensions() != controls.dimensions() {
        *image = image::RgbaImage::new(controls.width(), controls.height());
    } else {
        image.as_mut().fill(0);
    }
    if let Some(lens) = plate {
        lens.paint_at(image, (width, height), (scale, left + width * 0.5, top));
    }
    let pose = Frame {
        width: width * scale,
        height: height * scale,
        radius: frame.radius * scale,
        ..Default::default()
    };
    let cx = (left + width * 0.5) * scale;
    let protection = if plate.is_some() { 1. } else { opacity };
    let shadow_alpha = menu_shadow_opacity(config, shadow);
    let offset = f64::from(
        config
            .advanced
            .shadow_offset
            .unwrap_or(crate::power_view::SHADOW_OFFSET),
    ) * scale;
    let spread = f64::from(config.shadow_spread.max(1)) * scale;
    let frost = byte(255. * config.opacity * config.edge_highlight * config.glass_tint);
    let mut interior = [frost; 4];
    protect_menu_pixel(&mut interior, protection);
    let reach = (spread + offset.max(0.)).max(spacing);
    let limit = |end: f64| crate::canvas::pixel_bound((end * scale + reach).ceil()) as usize + 2;
    let cols = limit(left + width);
    let rows = limit(top + height);
    let pixels = image
        .enumerate_rows_mut()
        .take(rows)
        .flat_map(|(_, row)| row.take(cols));
    for (x, y, pixel) in pixels {
        let point = (f64::from(x) + 0.5 - cx, f64::from(y) + 0.5 - top * scale);
        let panel = inside(&pose, 1., frame.exponent, point);
        let depth = menu_depth(
            panel,
            button,
            (f64::from(x) + 0.5, f64::from(y) + 0.5),
            spacing,
        );
        let coverage = (depth + 0.5).clamp(0., 1.);
        let behind = if shadow_alpha > 0. && coverage < 1. && depth >= panel {
            let shifted = inside(&pose, 1., frame.exponent, (point.0, point.1 - offset));
            shadow_alpha * crate::power_view::shadow_blur(-shifted, spread)
        } else {
            0.
        };
        if coverage == 0. {
            pixel.0 = [0, 0, 0, byte(behind * 255.)];
            continue;
        }
        if pixel.0[3] == 0 && depth >= scale + 0.5 {
            pixel.0 = interior;
        } else {
            if pixel.0[3] == 0 {
                pixel.0 = [frost; 4];
                let rim = byte((scale + 0.5 - depth).clamp(0., 1.) * config.edge_highlight * 255.);
                material::blend(&mut pixel.0, [rim; 4]);
            }
            protect_menu_pixel(&mut pixel.0, protection * (depth / scale).clamp(0., 1.));
        }
        if opacity > 0. && panel > -0.5 {
            let mut ink = controls.get_pixel(x, y).0;
            if ink != [0; 4] {
                ink[3] = ink.into_iter().max().unwrap_or_default();
                let alpha = opacity * ((panel + 0.5).clamp(0., 1.) / coverage).min(1.);
                material::blend(&mut pixel.0, ink.map(|v| byte(f64::from(v) * alpha)));
            }
        }
        if coverage < 1. {
            pixel.0 = pixel.0.map(|v| byte(f64::from(v) * coverage));
            pixel.0[3] = pixel.0[3].saturating_add(byte(behind * (1. - coverage) * 255.));
        }
    }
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
    fn menu_capture_covers_button_and_handoff_on_a_negative_monitor() -> Result<()> {
        let placement = Placement {
            scale: 1.5,
            center: (0, 0),
            desktop: (-2400, 0, 2400, 1500),
            island: true,
        };
        let target = [-570., 160., 250., 340.];
        let button = [-460., 20., 32., 28.];
        let previous = [-920., 64., 300., 410.];
        let config = LiquidGlassConfig::default();
        let plan = Plan::menu(&config, placement, target, [button, previous])?;
        let (left, top, w, h) = plan.source;
        assert!(left <= -1380 && top <= 30 && left + w >= -480 && top + h >= 750);
        assert_eq!(plan.origin, (-855., 240.));
        assert_eq!(plan.extent, (375., 510.));
        assert_eq!((plan.map.src_w, plan.map.src_h), (w, h));
        assert_eq!(plan.source_pixels()?, usize::try_from(w * h)?);
        assert_eq!(left + plan.map.margin - plan.map.capture_shift_x, -855);
        assert_eq!(top + plan.map.margin - plan.map.capture_shift_y, 240);
        Ok(())
    }

    #[test]
    fn popup_bridge_connects_only_near_the_trigger_and_leaves_the_icon_clear() {
        let button = [20., 0., 28., 28.];
        let spacing = f64::from(crate::menu_motion::LiquidMorph::SPACING);
        let near = menu_depth(-2., button, (34., 30.), spacing);
        assert!(near > 0.);
        assert!(menu_depth(-12., button, (34., 40.), spacing) < 0.);
        assert!(menu_depth(10., button, (34., 14.), spacing) < 0.);
    }

    #[test]
    fn submenu_neck_connects_the_row_then_releases_the_same_gap() {
        let source = [0., 0., 36., 36.];
        for scale in [1., 1.25, 2.] {
            let button = source.map(|v| v * scale);
            let midpoint = (38.5 * scale, 18. * scale);
            let spacing = f64::from(crate::menu_motion::LiquidMorph::SPACING) * scale;
            let depth = -2.5 * scale;
            assert!(menu_depth(depth, button, midpoint, spacing) > 0.);
            assert!(menu_depth(depth, button, (midpoint.0, 0.), spacing) < 0.);
            assert_eq!(menu_depth(depth, button, midpoint, 0.), depth);
        }
    }

    #[test]
    fn detached_menu_protects_each_side_of_a_mixed_backdrop() {
        let config = LiquidGlassConfig::default();
        let pixels = image::RgbaImage::from_fn(80, 60, |x, _| {
            image::Rgba(match x {
                0..20 => [255; 4],
                20..40 => [12, 24, 32, 255],
                40..60 => [80, 100, 112, 128],
                _ => [160, 240, 255, 255],
            })
        });
        let plate = Plate {
            light: Some(LightRange::sample(&pixels)),
            pixels,
            gpu: None,
            power: config.power_factor,
            shadow: 0.,
            spread: f64::from(config.shadow_spread),
        };
        let frame = crate::menu_motion::LiquidFrame {
            rect: [0., 0., 80., 60.],
            radius: 12.,
            exponent: 2.,
        };
        let mut image = image::RgbaImage::default();
        let mut controls = image::RgbaImage::new(128, 104);
        controls.put_pixel(30, 50, image::Rgba([255; 4]));
        let pose = (frame, (crate::power_view::LEFT, crate::power_view::TOP), 1.);
        paint_menu(
            &mut image,
            &controls,
            (Some(&plate), &config, true),
            pose,
            ([0.; 4], 0., 1.),
        );
        assert_eq!(image.get_pixel(30, 50).0, [255; 4]);
        assert_eq!(image.get_pixel(54, 50).0, [12, 24, 32, 255]);
        for x in [34, 74, 94] {
            let [r, g, b, a] = image.get_pixel(x, 50).0;
            let over_white = [r, g, b].map(|v| v + (255 - a));
            assert!(get_contrast_ratio(HISTORY_SECONDARY, over_white) >= 4.5);
        }
        let lit = *image.get_pixel(34, 50);
        paint_menu(
            &mut image,
            &controls,
            (Some(&plate), &config, true),
            pose,
            ([0.; 4], 0., 0.),
        );
        assert_eq!(*image.get_pixel(34, 50), lit);
        assert_eq!(*image.get_pixel(30, 50), lit);
        let side = image.get_pixel(106, 50)[3];
        let bottom = image.get_pixel(64, 82)[3];
        assert!(side > 0 && bottom > side && bottom < 255);
        assert!(image.get_pixel(64, 91)[3] < bottom);
        paint_menu(
            &mut image,
            &controls,
            (Some(&plate), &config, false),
            pose,
            ([0.; 4], 0., 1.),
        );
        assert_eq!(image.get_pixel(64, 82).0, [0; 4]);
        assert_eq!(image.get_pixel(106, 50).0, [0; 4]);
    }

    #[test]
    fn detached_menu_clips_controls_and_keeps_the_fallback_translucent() {
        let mut controls = image::RgbaImage::new(100, 80);
        let mut image = image::RgbaImage::default();
        controls.put_pixel(0, 0, image::Rgba([255; 4]));
        controls.put_pixel(50, 40, image::Rgba([255; 4]));
        let frame = crate::menu_motion::LiquidFrame {
            rect: [-30., 10., 80., 60.],
            radius: 12.,
            exponent: 2.,
        };
        paint_menu(
            &mut image,
            &controls,
            (None, &LiquidGlassConfig::default(), false),
            (frame, (10., 10.), 1.),
            ([0.; 4], 0., 1.),
        );
        assert_eq!(image.get_pixel(0, 0).0, [0; 4]);
        assert_eq!(image.get_pixel(50, 40).0, [255; 4]);
        let [r, g, b, alpha] = image.get_pixel(40, 40).0;
        assert!(alpha > 0 && alpha < 255);
        let over_white = [r, g, b].map(|v| v + (255 - alpha));
        assert!(get_contrast_ratio(HISTORY_SECONDARY, over_white) >= 4.5);
        paint_menu(
            &mut image,
            &controls,
            (None, &LiquidGlassConfig::default(), false),
            (frame, (10., 10.), 1.),
            ([0.; 4], 0., 0.),
        );
        assert_eq!(image.get_pixel(50, 40), image.get_pixel(40, 40));
        let frost = image.get_pixel(40, 40).0;
        assert!(frost[3] < alpha);
        assert_eq!(frost, [frost[3]; 4]);
    }

    #[test]
    fn menu_fallback_preserves_ink_and_clears_stale_pixels_during_growth() {
        let mut controls = image::RgbaImage::new(100, 80);
        controls.put_pixel(50, 40, image::Rgba([120, 0, 0, 0]));
        let mut image = image::RgbaImage::from_pixel(100, 80, image::Rgba([255; 4]));
        let frame = crate::menu_motion::LiquidFrame {
            rect: [0., 0., 80., 60.],
            radius: 12.,
            exponent: 2.,
        };
        let config = LiquidGlassConfig::default();
        paint_menu(
            &mut image,
            &controls,
            (None, &config, false),
            (frame, (10., 10.), 1.),
            ([0.; 4], 0., 0.5),
        );
        let mut expected = [crate::render::byte(
            255. * config.opacity * config.edge_highlight * config.glass_tint,
        ); 4];
        protect_menu_pixel(&mut expected, 0.5);
        assert_eq!(image.get_pixel(49, 40).0, expected);
        material::blend(&mut expected, [60, 0, 0, 60]);
        assert_eq!(image.get_pixel(50, 40).0, expected);
        assert_eq!(image.get_pixel(99, 79).0, [0; 4]);
    }

    #[test]
    fn inline_morph_keeps_a_transparent_overlay_light_until_the_backdrop_arrives() -> Result<()> {
        let mut image = image::RgbaImage::new(120, 100);
        let mut target = crate::canvas::Target {
            image: &mut image,
            origin: (0., 0.),
            scale: 1.,
            opacity: 1.,
            clip: crate::clock::Clip {
                left: 0,
                top: 0,
                right: 120,
                bottom: 100,
            },
        };
        inline_menu(&mut target, [10., 10., 100., 80.], 12.)?;
        let [r, g, b, alpha] = image.get_pixel(60, 50).0;
        assert!(alpha > 0 && alpha < 128);
        assert_eq!([r, g, b], [alpha; 3]);
        assert_eq!(image.get_pixel(0, 0).0, [0; 4]);
        Ok(())
    }

    #[test]
    fn inline_glass_preserves_backdrop_hue_and_clips_during_a_morph() -> Result<()> {
        let blue = [20, 120, 220, 255];
        let mut image = image::RgbaImage::from_pixel(240, 100, image::Rgba(blue));
        let mut target = crate::canvas::Target {
            image: &mut image,
            origin: (10., 0.),
            scale: 1.25,
            opacity: 1.,
            clip: crate::clock::Clip {
                left: 20,
                top: 0,
                right: 200,
                bottom: 100,
            },
        };
        inline_menu(&mut target, [0., 8., 175., 64.], 12.)?;
        let [r, _, b, _] = image.get_pixel(110, 50).0;
        assert!(b > r);
        assert_ne!(image.get_pixel(110, 50).0, blue);
        assert_eq!(image.get_pixel(19, 50).0, blue);
        assert_eq!(image.get_pixel(200, 50).0, blue);
        assert_eq!(image.get_pixel(20, 10).0, blue);
        Ok(())
    }

    #[test]
    fn default_native_shell_uses_showcase_clear_and_preserves_explicit_presets() {
        let mut settings = vnotch_core::settings::NotchSettings::default();
        assert_eq!(shell_config(&settings).variant, 1);
        assert_eq!(settings.liquid_glass.variant, 0);
        settings.liquid_glass_custom = Some(settings.liquid_glass.clone());
        assert_eq!(shell_config(&settings).variant, 1);
        settings.liquid_glass_preset = "regular".into();
        assert_eq!(shell_config(&settings).variant, 0);
        settings.liquid_glass_preset = "custom".into();
        settings.liquid_glass.use_gpu_refraction = false;
        assert_eq!(shell_config(&settings).variant, 0);
    }

    #[test]
    fn glass_readability_protects_mixed_backgrounds() {
        let image =
            |gray| image::RgbaImage::from_pixel(100, 30, image::Rgba([gray, gray, gray, 255]));
        let white = LightRange::sample(&image(255));
        let mut split = image(255);
        for (x, _, pixel) in split.enumerate_pixels_mut() {
            if x < 50 {
                *pixel = image::Rgba([0, 0, 0, 255]);
            }
        }
        let mixed = LightRange::sample(&split);
        assert!(mixed.shadow_opacity(1.) > white.shadow_opacity(1.));
        assert_eq!(mixed.shadow_opacity(0.), 0.);
        let stripes = image::RgbaImage::from_fn(128, 48, |x, _| {
            let value = if x / 4 % 2 == 0 { 0 } else { 255 };
            image::Rgba([value, value, value, 255])
        });
        let detailed = LightRange::sample(&stripes);
        assert!(detailed.shadow_opacity(1.) > mixed.shadow_opacity(1.));
        for (ink, background) in [(DARK_INK, [0; 3]), ([255; 3], [255; 3])] {
            let mut px = [background[0], background[1], background[2], 255];
            material::blend(&mut px, mixed.overlay(ink, 0));
            assert!(get_contrast_ratio(ink, [px[0], px[1], px[2]]) >= 4.5);
        }
    }

    #[test]
    fn bright_glass_protects_white_compact_labels() -> Result<()> {
        let config = LiquidGlassConfig::default();
        let plan = plan(&config)?;
        let (width, height) = plan.output_size();
        let src = image::RgbaImage::from_pixel(
            u32::try_from(width)?,
            u32::try_from(height)?,
            image::Rgba([255; 4]),
        );
        let plate = Plate::from_rgba(&plan, &config, src, false)?;
        let mut frame = Frame {
            page: vnotch_core::platform::NotchView::Compact,
            idle_alpha: 1.,
            ..Default::default()
        };
        assert!(text_ink(&frame, 0., WHITE).is_none());
        assert_eq!(text_ink(&frame, 0.5, WHITE), Some((WHITE, 0.5)));
        assert_eq!(text_ink(&frame, 1., WHITE), Some((WHITE, 1.)));
        frame.content_alpha = 1.;
        assert_eq!(text_ink(&frame, 1., WHITE), None);
        let ink = WHITE;
        let mut image = plate.pixels.clone();
        let clip = crate::clock::Clip {
            left: 0,
            top: 0,
            right: image.width(),
            bottom: image.height(),
        };
        let original = image.clone();
        plate.protect_text((&mut image, clip), (ink, 0.), 0.);
        assert_eq!(image, original);
        plate.protect_text((&mut image, clip), (ink, 1.), 0.);
        let [r, g, b, _] = image.get_pixel(image.width() / 2, image.height() / 2).0;
        assert!(get_contrast_ratio(ink, [r, g, b]) >= 4.5);
        Ok(())
    }

    #[test]
    fn expanded_panels_do_not_tint_the_entire_capture() {
        use vnotch_core::platform::NotchView;
        for page in [
            NotchView::Secondary,
            NotchView::Notes,
            NotchView::Timer,
            NotchView::AudioMixer,
            NotchView::Camera,
            NotchView::AiUsage,
        ] {
            let frame = Frame {
                page,
                nav_alpha: 1.,
                ..Default::default()
            };
            assert_eq!(text_ink(&frame, 1., WHITE), None, "{page:?}");
        }
    }

    fn gray_plate(plan: &Plan, config: &LiquidGlassConfig, gray: u8) -> Result<Plate> {
        let (width, height) = plan.output_size();
        let source = image::RgbaImage::from_pixel(
            u32::try_from(width)?,
            u32::try_from(height)?,
            image::Rgba([gray, gray, gray, 255]),
        );
        Plate::from_rgba(plan, config, source, true)
    }

    #[test]
    fn glass_media_shadow_preserves_light_text_coverage() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings.notch_style = "liquidglass".into();
        view.settings.enable_shadow = true;
        view.playback.snapshot.track = "REACTION MEDIA".into();
        view.playback.snapshot.artist = "Music Channel".into();
        view.navigate(vnotch_core::platform::NotchView::Media, 0.);
        let frame = view.frame(1000.);
        let config = &view.settings.liquid_glass;
        let plan = Plan::new(
            &frame,
            config,
            Placement {
                scale: 1.,
                center: (960, 0),
                desktop: (0, 0, 1920, 1080),
                island: false,
            },
        )?;
        let mut renderer = Renderer::new(96, false)?;
        renderer.configure(&view.settings);
        renderer.set_glass(Some(gray_plate(&plan, config, 174)?));
        renderer.draw(&frame, &SYSTEMTIME::default(), &view)?;
        let left = (f64::from(WIDTH) - crate::render::media_content_width(&frame, &view)) * 0.5;
        let start = crate::canvas::pixel_bound(left + crate::media::TRACK_LEFT);
        for rows in [37..58, 62..83] {
            let mut legible = 0;
            for row in rows {
                for x in start..start + 130 {
                    let pixel = renderer.surface.get_pixel(x, row);
                    if pixel[0].max(pixel[1]).max(pixel[2]) > 200 {
                        legible += 1;
                    }
                }
            }
            assert!(legible >= 8, "only {legible} readable glyph pixels");
        }
        Ok(())
    }

    #[test]
    fn glass_media_keeps_light_controls_on_gray() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings.notch_style = "liquidglass".into();
        view.navigate(vnotch_core::platform::NotchView::Media, 0.);
        let mut frame = view.frame(1000.);
        frame.transport.palette = crate::media::MediaPalette::from_tint(Some([0, 255, 0]));
        let config = &view.settings.liquid_glass;
        let plan = Plan::new(
            &frame,
            config,
            Placement {
                scale: 1.,
                center: (960, 0),
                desktop: (0, 0, 1920, 1080),
                island: false,
            },
        )?;
        let plate = gray_plate(&plan, config, 128)?;

        let mut renderer = Renderer::new(96, false)?;
        renderer.configure(&view.settings);
        renderer.set_glass(Some(plate));
        renderer.draw(&frame, &SYSTEMTIME::default(), &view)?;
        let left = (f64::from(WIDTH) - crate::render::media_content_width(&frame, &view)) * 0.5;
        for offset in [16., 89.5, 163.] {
            let x = crate::canvas::pixel_bound(left + crate::media::TRACK_LEFT + offset);
            let lit = (108..132)
                .any(|y| (x - 8..=x + 8).any(|col| renderer.surface.get_pixel(col, y)[1] > 200));
            assert!(lit, "dark media control at {x}");
        }
        Ok(())
    }

    #[test]
    fn glass_highlights_preserve_dark_pixels_and_white_text_contrast() {
        assert_eq!(compressed_backdrop([12, 24, 60]), [12, 24, 60]);
        for color in [WHITE, [255, 224, 224], [239, 255, 198]] {
            assert!(get_contrast_ratio(WHITE, compressed_backdrop(color)) >= 4.5);
        }
    }

    #[test]
    fn glass_shadow_tracks_controls_through_morph() {
        let mut frame = Frame {
            morphing: true,
            ..Default::default()
        };
        for alpha in [0., 0.25, 0.75, 1.] {
            frame.timer_alpha = alpha;
            assert_eq!(content_shadow_alpha(&frame), alpha);
        }
        frame.morphing = false;
        assert_eq!(content_shadow_alpha(&frame), 1.);
        frame.tray_alpha = 0.5;
        assert_eq!(content_shadow_alpha(&frame), 0.5);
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
    fn media_glass_uses_the_requested_blur_even_with_lyrics() -> Result<()> {
        let frame = Frame {
            page: vnotch_core::platform::NotchView::Media,
            width: 480.,
            height: 148.,
            radius: 20.,
            content_alpha: 1.,
            lyrics_blend: 1.,
            ..Frame::default()
        };
        let placement = Placement {
            scale: 1.,
            center: (960, 0),
            desktop: (0, 0, 1920, 1080),
            island: false,
        };
        for amount in [0., 0.15, 1.] {
            let config = LiquidGlassConfig {
                blur_amount: amount,
                use_gpu_refraction: true,
                ..Default::default()
            };
            let plan = Plan::new(&frame, &config, placement)?;
            let gpu = gpu::shader_frame(&plan, &config, interaction::LensInput::SHADER_DEFAULTS);
            assert_eq!(gpu.blur, gpu::scalar(blur_sigma(amount, 1.)));
        }
        Ok(())
    }

    #[test]
    fn clear_media_preserves_dark_detail_and_dims_bright_pixels_before_text() -> Result<()> {
        let clear = LiquidGlassConfig {
            variant: 1,
            noise: 0.0,
            ..LiquidGlassConfig::default()
        };
        let frame = Frame {
            width: 200.,
            height: 80.,
            radius: 20.,
            content_alpha: 1.,
            ..Frame::default()
        };
        let plan = Plan::new(
            &frame,
            &clear,
            Placement {
                scale: 1.,
                center: (960, 0),
                desktop: (0, 0, 1920, 1080),
                island: true,
            },
        )?;
        assert_eq!(plan.media, 1.);
        let image = image::RgbaImage::from_fn(200, 80, |x, _| {
            let gray = if x < 100 { 32 } else { 255 };
            image::Rgba([gray, gray, gray, 255])
        });
        for gpu in [false, true] {
            let plate = Plate::from_rgba(&plan, &clear, image.clone(), gpu)?;
            assert_eq!(plate.pixels.get_pixel(50, 40).0, [32, 32, 32, 255]);
            assert_eq!(plate.pixels.get_pixel(150, 40).0, [166, 166, 166, 255]);
            let mut protected = plate.pixels.clone();
            let clip = crate::clock::Clip {
                left: 0,
                top: 0,
                right: 200,
                bottom: 80,
            };
            plate.protect_text((&mut protected, clip), (WHITE, 1.), 0.);
            let [r, g, b, _] = protected.get_pixel(150, 40).0;
            assert!(get_contrast_ratio(WHITE, [r, g, b]) >= 4.5);
        }
        Ok(())
    }

    #[test]
    fn neutral_capture_with_no_lighting_has_no_painted_color_or_rim() -> Result<()> {
        let config = LiquidGlassConfig {
            use_gpu_refraction: false,
            saturation: 0.,
            brightness: 0.,
            noise: 0.,
            chromatic_aberration: 1.,
            edge_highlight: 0.,
            specular: 0.,
            fresnel: 0.,
            glow_weight: 0.,
            ..LiquidGlassConfig::default()
        };
        let plan = plan(&config)?;
        let source = vec![0xff80_8080; plan.source_pixels()?];
        let bgra = CpuLens::default().render(&plan, &config, &source)?;
        for gpu in [false, true] {
            let plate = Plate::from_bgra(&plan, &config, bgra.clone(), gpu)?;
            assert!(plate.pixels.pixels().all(|p| p.0 == [128, 128, 128, 255]));
        }
        Ok(())
    }

    #[test]
    fn cpu_glass_keeps_directional_glow_at_the_outer_rim() -> Result<()> {
        let config = LiquidGlassConfig {
            use_gpu_refraction: false,
            blur_amount: 0.,
            edge_highlight: 0.,
            glow_weight: 0.692,
            ..Default::default()
        };
        let plan = Plan::new(
            &Frame {
                width: 200.,
                height: 80.,
                radius: 20.,
                ..Frame::default()
            },
            &config,
            Placement {
                scale: 1.,
                center: (960, 0),
                desktop: (0, 0, 1920, 1080),
                island: false,
            },
        )?;
        let source = vec![0xffc0_c0c0; plan.source_pixels()?];
        let pixels = CpuLens::default().render(&plan, &config, &source)?;
        let pixel = |x: usize, y: usize| pixels[(y * 200 + x) * 4];
        let center = pixel(100, 40);
        assert!(pixel(100, 79) < center);
        for d in 4..26 {
            assert!(pixel(100, 79 - d).abs_diff(center) <= 1, "inset {d}");
        }
        Ok(())
    }

    #[test]
    fn cpu_frost_filters_the_same_stripes_at_the_rim_and_center() -> Result<()> {
        let config = LiquidGlassConfig {
            use_gpu_refraction: false,
            blur_amount: 0.45,
            distortion: 0.,
            saturation: 0.,
            brightness: 0.,
            chromatic_aberration: 0.,
            edge_highlight: 0.,
            specular: 0.,
            fresnel: 0.,
            glow_weight: 0.,
            ..Default::default()
        };
        let plan = plan(&config)?;
        let map = plan.visible_map();
        let source = (0..map.src_h)
            .flat_map(|_| {
                (0..map.src_w).map(|x| if x % 2 == 0 { 0xff00_0000 } else { 0xffff_ffff })
            })
            .collect::<Vec<_>>();
        let pixels = CpuLens::default().render(&plan, &config, &source)?;
        for y in [0, 1, map.out_h / 2, map.out_h - 2, map.out_h - 1] {
            let index = usize::try_from((y * map.out_w + map.out_w / 2) * 4)?;
            assert!(pixels[index].abs_diff(pixels[index + 4]) < 12, "row {y}");
        }
        Ok(())
    }

    #[test]
    fn square_top_and_rounded_bottom_bend_equally_and_keep_the_center_still() -> Result<()> {
        let config = LiquidGlassConfig {
            use_gpu_refraction: false,
            distortion: 0.,
            blur_amount: 0.,
            brightness: 0.,
            saturation: 0.,
            chromatic_aberration: 0.,
            edge_highlight: 0.,
            glow_weight: 0.,
            ..LiquidGlassConfig::default()
        };
        let plan = Plan::new(
            &Frame {
                width: 200.,
                height: 80.,
                radius: 20.,
                ..Frame::default()
            },
            &config,
            Placement {
                scale: 1.,
                center: (960, 0),
                desktop: (0, 0, 1920, 1080),
                island: false,
            },
        )?;
        let map = plan.visible_map();
        let source = (0..map.src_h)
            .flat_map(|y| {
                (0..map.src_w).map(move |x| {
                    u32::from_le_bytes([x.to_le_bytes()[0], y.to_le_bytes()[0], 0, 255])
                })
            })
            .collect::<Vec<_>>();
        let bgra = CpuLens::default().render(&plan, &config, &source)?;
        let x = map.notch_w / 2;
        let offset = |y: i32| -> Result<i32> {
            let i = usize::try_from((y * map.notch_w + x) * 4)?;
            let expected = (x + map.margin - map.capture_shift_x).to_le_bytes()[0];
            if y == map.notch_h / 2 {
                assert_eq!(bgra[i], expected);
            } else {
                let dx = bgra[i].wrapping_sub(expected).cast_signed();
                assert!(dx.unsigned_abs() <= 1);
            }
            Ok(i32::from(bgra[i + 1]) - (y + map.margin - map.capture_shift_y))
        };
        let top = offset(1)?;
        assert!(top > 0 && top < map.notch_h / 4);
        assert!((top + offset(map.notch_h - 2)?).abs() <= 1);
        assert_eq!(offset(map.notch_h / 2)?, 0);
        let mut flat_profile = plan;
        flat_profile.map.refraction_b = 0.;
        let physical = CpuLens::default().render(&flat_profile, &config, &source)?;
        let sample = (200 + 100) * 4 + 1;
        assert!(bgra[sample] >= physical[sample] + 3);
        let row = |x: usize, y: usize| bgra[(y * 200 + x) * 4 + 1];
        for side in [1, 198] {
            assert!(row(side, 20) > row(100, 20));
            assert!(row(side, 59) < row(100, 59));
        }
        let outside = (0..map.src_h)
            .flat_map(|y| {
                (0..map.src_w).map(move |x| {
                    if x < map.margin - map.capture_shift_x && y < 19 {
                        0xffff_0000
                    } else {
                        0xff00_0000
                    }
                })
            })
            .collect::<Vec<_>>();
        let reflective = LiquidGlassConfig {
            fresnel: 1.,
            ..config
        };
        let reflected = CpuLens::default().render(&plan, &reflective, &outside)?;
        let left = (20 * 200 + 1) * 4;
        assert!(reflected[left + 2] > 0);
        assert_eq!(reflected[left], 0);
        assert_eq!(reflected[(20 * 200 + 100) * 4 + 2], 0);
        Ok(())
    }

    #[test]
    fn cpu_glass_moves_the_reflection_without_tinting_the_center() -> Result<()> {
        use super::interaction::LensInput;
        let config = LiquidGlassConfig {
            use_gpu_refraction: false,
            blur_amount: 0.,
            brightness: 0.,
            noise: 0.,
            ..Default::default()
        };
        let plan = plan(&config)?;
        let source = vec![0xff10_1010; plan.source_pixels()?];
        let mut cpu = CpuLens::default();
        let (w, h) = (
            usize::try_from(plan.map.notch_w)?,
            usize::try_from(plan.map.notch_h)?,
        );
        let mut render = |side| -> Result<[u8; 3]> {
            let input = LensInput {
                light: (side, 0.5),
                ..LensInput::SHADER_DEFAULTS
            };
            let pixels = cpu.render_bgra(&plan, &config, &source, input)?;
            for x in [0, w / 2, w - 1] {
                assert_eq!(pixels[x * 4], 16);
            }
            Ok([0, w / 2, w - 1].map(|x| pixels[(h / 2 * w + x) * 4]))
        };
        let left = render(0.)?;
        let right = render(1.)?;
        assert!(left[0] > right[0] && right[2] > left[2]);
        assert_eq!((left[1], right[1]), (16, 16));
        assert!(left[2] > left[1] + 32 && right[0] > right[1] + 32);
        Ok(())
    }

    #[test]
    fn cpu_contact_lights_and_bends_the_backdrop_until_release() -> Result<()> {
        use super::interaction::LensInput;
        let config = LiquidGlassConfig {
            use_gpu_refraction: false,
            blur_amount: 0.,
            brightness: 0.,
            saturation: 0.,
            noise: 0.,
            ..Default::default()
        };
        let plan = plan(&config)?;
        let w = usize::try_from(plan.map.notch_w)?;
        let h = usize::try_from(plan.map.notch_h)?;
        let hit = LensInput {
            pointer: (0.25, 0.5),
            active: 1.,
            press: 0.7,
            ..LensInput::SHADER_DEFAULTS
        };
        let released = LensInput { press: 0., ..hit };
        let mut cpu = CpuLens::default();
        let source = vec![0xff10_1010; plan.source_pixels()?];
        let offset = |x: usize| (h / 2 * w + x) * 4;
        let lit = cpu.render_bgra(&plan, &config, &source, hit)?;
        assert!(lit[offset(w / 4)] > 16);
        assert_eq!(lit[offset(w * 3 / 4)], 16);
        let still = cpu.render_bgra(&plan, &config, &source, released)?;
        assert_eq!(still[offset(w / 4)], 16);

        let map = plan.visible_map();
        let boundary = map.notch_w * 3 / 8 + map.margin - map.capture_shift_x;
        let stripes = (0..map.src_h)
            .flat_map(|_| {
                (0..map.src_w).map(|x| {
                    if x < boundary {
                        0xff00_0000
                    } else {
                        0xffff_ffff
                    }
                })
            })
            .collect::<Vec<_>>();
        let edge = offset(w * 3 / 8);
        assert!(cpu.render_bgra(&plan, &config, &stripes, hit)?[edge] < 255);
        assert_eq!(
            cpu.render_bgra(&plan, &config, &stripes, released)?[edge],
            255
        );
        Ok(())
    }

    #[test]
    fn menu_dispersion_requires_white_behind_the_panel() -> Result<()> {
        let config = LiquidGlassConfig {
            use_gpu_refraction: false,
            chromatic_aberration: 1.,
            ..Default::default()
        };
        let mut plan = plan(&config)?;
        plan.menu = true;
        let mut source = vec![0x00ff_ffff; plan.source_pixels()?];
        let mut lens = CpuLens::default();
        lens.render(&plan, &config, &source)?;
        assert_eq!(lens.geometry.unwrap().0.chromatic_aberration, 1.);
        let mut neutral = plan;
        neutral.map.chromatic_aberration = 0.;
        lens.render(&neutral, &config, &source)?;
        assert_eq!(lens.geometry.unwrap().0.chromatic_aberration, 0.);

        for background in [0xfffe_fefe, 0xffff_ff00, 0xff22_2222] {
            source.fill(background);
            for row in source.chunks_exact_mut(usize::try_from(plan.map.src_w)?) {
                let middle = row.len() / 2;
                row[middle - 2..middle + 2].fill(0xffff_ffff);
            }
            let actual = lens.render(&plan, &config, &source)?;
            assert_eq!(lens.geometry.unwrap().0.chromatic_aberration, 0.);
            assert_eq!(actual, lens.render(&neutral, &config, &source)?);
        }
        Ok(())
    }

    #[test]
    fn dispersion_uses_background_detail_only_on_the_bevel() -> Result<()> {
        let mut config = LiquidGlassConfig {
            use_gpu_refraction: false,
            brightness: 0.,
            saturation: 0.,
            blur_amount: 0.,
            chromatic_aberration: 0.,
            distortion: 0.,
            ..LiquidGlassConfig::default()
        };
        let render = |config: &LiquidGlassConfig| -> Result<Vec<u8>> {
            let plan = plan(config)?;
            let source = (0..plan.map.src_h)
                .flat_map(|y| {
                    let gray = if y % 2 == 0 { 0xff00_0000 } else { 0xffff_ffff };
                    (0..plan.map.src_w).map(move |_| gray)
                })
                .collect::<Vec<_>>();
            CpuLens::default().render(&plan, config, &source)
        };
        let neutral = render(&config)?;
        config.chromatic_aberration = 1.;
        let dispersed = render(&config)?;
        let map = plan(&config)?.map;
        let stride = usize::try_from(map.notch_w)? * 4;
        let column = usize::try_from(map.notch_w / 2)? * 4;
        let center = usize::try_from(map.notch_h / 2)? * stride + column;
        assert_eq!(&neutral[center..center + 4], &dispersed[center..center + 4]);
        assert!(
            neutral
                .chunks_exact(4)
                .all(|p| p[0] == p[1] && p[1] == p[2])
        );
        let has_dispersion = |row: &[u8]| {
            let p = &row[column..column + 4];
            p[0] != p[1] || p[1] != p[2]
        };
        assert!(dispersed.chunks_exact(stride).take(4).any(has_dispersion));
        assert!(dispersed.rchunks_exact(stride).take(4).any(has_dispersion));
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
    fn composition_alignment_keeps_the_desktop_pixel_and_motion_border() -> Result<()> {
        let config = LiquidGlassConfig::default();
        let mut source = plan(&config)?;
        source.bleed = 44;
        source.origin = (-1200.25, -200.);
        source.extent = (300.5, 44.);
        source.source = (-1244, -200, 388, 132);
        let mut live = source;
        live.origin = (-1204.75, -199.);
        live.extent = (309.5, 56.);
        let sampling = source.lens_sampling(&live, &config, pixel_bounds(live.extent));
        assert_eq!(sampling.offset, [-39.75, -45.]);
        assert_eq!(sampling.step, [1., 1.]);
        let handoff = source.lens_sampling(&live, &config, (620, 112));
        assert_eq!(handoff.offset, [115.25, -45.]);
        assert_eq!(handoff.step, [1., 1.]);
        live.origin.0 -= 565.;
        live.extent = (1439.5, 1172.);
        let expanded = source.lens_sampling(&live, &config, (1440, 1172));
        assert_eq!(expanded.offset, [526.25, -45.]);
        assert_eq!(expanded.step, [1., 1.]);
        Ok(())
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
    fn moving_glass_keeps_exact_and_fractional_samples_inside_the_bleed() {
        let source = image::RgbaImage::from_fn(906, 90, |x, y| {
            image::Rgba([x.to_le_bytes()[0], y.to_le_bytes()[0], 30, 255])
        });
        let exact = aligned_image(&source, (900., 84.), 3, None);
        let shifted = aligned_image(&source, (899., 84.), 3, None);
        for (x, y, px) in exact.enumerate_pixels() {
            let left = source.get_pixel(x + 2, y + 3);
            let right = source.get_pixel(x + 3, y + 3);
            assert_eq!(px, right);
            let expected = std::array::from_fn(|i| {
                (u16::from(left[i]) + u16::from(right[i]))
                    .div_ceil(2)
                    .to_le_bytes()[0]
            });
            assert_eq!(shifted.get_pixel(x, y).0, expected);
        }
    }

    #[test]
    fn gpu_conversion_preserves_opaque_pixels_and_extends_visible_edges() {
        let mut pixels = [
            [0, 0, 0, 0],
            [10, 20, 30, 255],
            [60, 40, 20, 128],
            [0, 0, 0, 0],
        ];
        assert!(restore_gpu_row(&mut pixels));
        assert_eq!(
            pixels,
            [
                [10, 20, 30, 255],
                [10, 20, 30, 255],
                [120, 80, 40, 255],
                [120, 80, 40, 255]
            ]
        );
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
        assert!(transparent.pixels.pixels().all(|px| px.0 == [0; 4]));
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
        let mut constants =
            gpu::shader_frame(&plan, &config, interaction::LensInput::SHADER_DEFAULTS).lens;
        vnotch_core::glass::prepare_lens_constants(&mut constants);
        lens.prepare_map(full, config.power_factor, &constants)?;
        let stride = usize::try_from(full.out_w)? * 6;
        let start = usize::try_from(full.notch_off_x)? * 6;
        let width = usize::try_from(full.notch_w)? * 6;
        let expected: Vec<i32> = lens
            .map
            .chunks_exact(stride)
            .take(usize::try_from(full.notch_h)?)
            .flat_map(|row| row[start..start + width].iter().copied())
            .collect();
        lens.prepare_map(plan.visible_map(), config.power_factor, &constants)?;
        assert_eq!(lens.map.len(), expected.len());
        assert!(lens.map == expected);
        Ok(())
    }

    #[test]
    fn cpu_glass_reuses_the_lens_but_refreshes_changed_pixels() -> crate::Result<()> {
        let config = LiquidGlassConfig {
            saturation: 0.0,
            brightness: 0.0,
            edge_highlight: 0.,
            glow_weight: 0.,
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
