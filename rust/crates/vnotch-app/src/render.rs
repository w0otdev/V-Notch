//! Premultiplied RGBA surface shared by the layered window and frame comparison.

use super::canvas::Target;
use super::mixer_view::MixerView;
use super::timer::Control;
use super::timer_view::TimerView;
use super::widgets::Content;
use image::{GrayImage, Rgba, RgbaImage};
use vnotch_core::platform::NotchView;
use vnotch_core::power::TICKS_PER_SECOND;
use vnotch_rust::sys::m07::noise::NoiseSnapshot;
use windows_sys::Win32::Foundation::SYSTEMTIME;

use super::clock::{ACCENT, Clip, ClockCanvas, ClockFace};
use super::media::{MediaPalette, TRACK_LEFT, TRACK_WIDTH};
use super::motion::{Frame, MainView};
use super::text::Font;
use vnotch_rust::sys::m10::TransportAction;

pub const WIDTH: u32 = 984;
pub const HEIGHT: u32 = 416;
const ATLAS_SCALE: f64 = 4.0;
const ICON: f64 = 36.0;
const ICON_COUNT: u32 = 16;
const PLAY_ICON: u32 = 15;
const LABEL: f64 = 132.0;
// Top-bar status glyphs in `icons.png` bake 0.45 rest alpha; scale to full white.
const FULL_BRIGHT_ICON: f64 = 1.0 / 0.45;

#[derive(PartialEq)]
struct StaticScene {
    frame: Frame,
    date: [u16; 3],
    controls: Option<(NoiseSnapshot, bool, i64, f64)>,
    cover_revision: u64,
    media: (u64, i64, f64, Option<TransportAction>),
    glass_revision: u64,
    glass_shadow_fade: u64,
}

impl StaticScene {
    fn ineligible(frame: &Frame, view: &MainView) -> bool {
        let timer = &view.timer;
        (frame.page == NotchView::Timer && view.settings.clock_page_style != "analog")
            || (frame.page == NotchView::Media
                && (view.settings.expanded_widget != "clock"
                    || view.playback.lyrics.active()
                    || frame.lyrics_blend > 0.0
                    || view.widget_motion.animating()
                    || view.widget_motion.offset != 0.))
            || frame.morphing
            || frame.completion_ms.is_some()
            || frame.completion_restore.is_some()
            || frame.idle_shimmer.is_some()
            || frame.focus_ring.is_some()
            || frame.handoff.is_some()
            || frame.flying_cover.is_some()
            || frame.island_morph.is_some()
            || frame.shell_bounce_delta.abs() > 1e-6
            || frame.media_y.abs() > 1e-6
            || frame.timer_y.abs() > 1e-6
            || frame.collapse_waves.is_some()
            || timer.held != Control::None
            || timer.input().is_some()
            || view.playback.artwork.animating()
            || view.playback.artwork.pending_blur_active()
    }

    fn new(frame: &Frame, time: &SYSTEMTIME, view: &MainView, glass_revision: u64) -> Option<Self> {
        if Self::ineligible(frame, view) {
            return None;
        }
        let timer = &view.timer;
        let controls =
            if frame.page == NotchView::Timer && frame.timer_alpha >= 1.0 && frame.width >= 600.0 {
                let state = timer.state();
                let seconds = state.remaining_ticks / TICKS_PER_SECOND;
                let progress = (state.progress * 354.0 * 16.0).round();
                Some((timer.noise, state.is_running, seconds, progress))
            } else if frame.widget
                && frame.content_alpha >= 1.0
                && frame.widget_alpha >= 1.0
                && frame.timer_alpha <= 0.0
            {
                None
            } else {
                return None;
            };
        let mut normalized = without_timestamps(*frame);
        normalized.transport.text = [crate::media::TextRowPose::default(); 2];
        normalized.transport.text_animating = false;
        Some(Self {
            frame: normalized,
            date: [time.wYear, time.wMonth, time.wDay],
            controls,
            media: view.playback.key(),
            cover_revision: view.playback.artwork.revision,
            glass_revision,
            glass_shadow_fade: frame.glass_shadow_fade.to_bits(),
        })
    }
}

fn without_timestamps(mut frame: Frame) -> Frame {
    frame.now = 0.0;
    frame.timer.extra.now = 0.0;
    frame.usage.now = 0.0;
    if let Some(vol) = &mut frame.volume {
        vol.now = 0.0;
    }
    frame
}

fn clip_contains(outer: Clip, inner: Clip) -> bool {
    inner.left < inner.right
        && inner.top < inner.bottom
        && inner.left >= outer.left
        && inner.top >= outer.top
        && inner.right <= outer.right
        && inner.bottom <= outer.bottom
}

fn clip_eq(a: Clip, b: Clip) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

fn clock_time_key(time: &SYSTEMTIME) -> [u16; 4] {
    [time.wHour, time.wMinute, time.wSecond, time.wMilliseconds]
}

fn request_glass_lighting(
    request: &crate::glass::worker::Request,
) -> vnotch_core::settings::LiquidGlassConfig {
    let mut config = request.config.clone();
    let factor = request.expansion;
    config.shadow_opacity += (1.0 - config.shadow_opacity) * factor * 0.35;
    config.specular += (1.0 - config.specular) * factor * 0.15;
    config.fresnel += (1.0 - config.fresnel) * factor * 0.2;
    config.edge_highlight = (config.edge_highlight * (1.0 + factor * 0.5)).clamp(0.0, 1.0);
    config
}

#[derive(Default)]
struct GlassPatch {
    clip: Clip,
    pixels: Vec<[u8; 4]>,
    all_opaque: bool,
}

impl GlassPatch {
    fn clear(&mut self) {
        self.clip = Clip::default();
        self.pixels.clear();
        self.all_opaque = false;
    }

    fn is_empty(&self) -> bool {
        self.pixels.is_empty()
    }

    fn capture(&mut self, surface: &RgbaImage, clip: Clip) {
        self.clip = clip;
        self.pixels.clear();
        self.all_opaque = false;
        if clip.left >= clip.right || clip.top >= clip.bottom {
            return;
        }
        let width = (clip.right - clip.left) as usize;
        let height = (clip.bottom - clip.top) as usize;
        self.pixels.reserve(width * height);
        let stride = surface.width() as usize;
        let (pixels, _) = surface.as_raw().as_chunks::<4>();
        let mut opaque = true;
        for row in clip.top..clip.bottom {
            let start = row as usize * stride + clip.left as usize;
            let slice = &pixels[start..start + width];
            opaque &= slice.iter().all(|px| px[3] == 255);
            self.pixels.extend_from_slice(slice);
        }
        self.all_opaque = opaque;
    }

    fn restore_subrect(&self, surface: &mut RgbaImage, sub: Clip) -> bool {
        if !clip_contains(self.clip, sub) {
            return false;
        }
        let patch_w = (self.clip.right - self.clip.left) as usize;
        let sub_w = (sub.right - sub.left) as usize;
        let dx = (sub.left - self.clip.left) as usize;
        let stride = surface.width() as usize;
        let (pixels, _) = surface.as_mut().as_chunks_mut::<4>();
        for row in sub.top..sub.bottom {
            let src_off = (row - self.clip.top) as usize * patch_w + dx;
            let dst_off = row as usize * stride + sub.left as usize;
            pixels[dst_off..dst_off + sub_w]
                .copy_from_slice(&self.pixels[src_off..src_off + sub_w]);
        }
        true
    }
}

#[derive(Default)]
struct TextStrip {
    origin: (f64, f64),
    clip: Clip,
    raw: Vec<[u8; 4]>,
    text: [crate::media::TextRowPose; 2],
    backdrop: GlassPatch,
}

impl TextStrip {
    fn clear(&mut self) {
        self.raw.clear();
        self.backdrop.clear();
    }

    fn capture(
        &mut self,
        surface: &RgbaImage,
        (origin, clip): ((f64, f64), Clip),
        (text, glass): ([crate::media::TextRowPose; 2], bool),
    ) {
        self.origin = origin;
        self.clip = clip;
        self.text = text;
        self.raw.clear();
        let width = (clip.right - clip.left) as usize;
        let height = (clip.bottom - clip.top) as usize;
        self.raw.reserve_exact(width * height);
        let stride = surface.width() as usize;
        let (pixels, _) = surface.as_raw().as_chunks::<4>();
        for row in clip.top..clip.bottom {
            let start = row as usize * stride + clip.left as usize;
            if glass {
                self.raw.extend_from_slice(&pixels[start..start + width]);
            } else {
                for px in &pixels[start..start + width] {
                    self.raw.push([px[0], px[1], px[2], 255]);
                }
            }
        }
    }

    fn restore(&self, surface: &mut RgbaImage) {
        let clip = self.clip;
        let stride = surface.width() as usize;
        let width = (clip.right - clip.left) as usize;
        let (pixels, _) = surface.as_mut().as_chunks_mut::<4>();
        for (i, row) in (clip.top..clip.bottom).enumerate() {
            let start = row as usize * stride + clip.left as usize;
            pixels[start..start + width].copy_from_slice(&self.raw[i * width..(i + 1) * width]);
        }
    }
}

fn union_dirty(a: Clip, b: Clip) -> Clip {
    if a.left >= a.right || a.top >= a.bottom {
        return b;
    }
    if b.left >= b.right || b.top >= b.bottom {
        return a;
    }
    Clip {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

#[derive(Default)]
struct Dial {
    clip: Clip,
    raw: Vec<[u8; 4]>,
    shaded: Vec<[u8; 4]>,
    backdrop: GlassPatch,
    prev_hands: Option<Clip>,
    last_time: Option<[u16; 4]>,
}

impl Dial {
    fn clear(&mut self) {
        self.clip = Clip::default();
        self.raw.clear();
        self.shaded.clear();
        self.backdrop.clear();
        self.prev_hands = None;
        self.last_time = None;
    }

    fn capture_raw_only(&mut self, surface: &RgbaImage, clip: Clip) {
        self.clip = clip;
        self.raw.clear();
        let width = (clip.right - clip.left) as usize;
        let height = (clip.bottom - clip.top) as usize;
        self.raw.reserve_exact(width * height);
        let stride = surface.width() as usize;
        let (pixels, _) = surface.as_raw().as_chunks::<4>();
        for row in clip.top..clip.bottom {
            let start = row as usize * stride + clip.left as usize;
            self.raw.extend_from_slice(&pixels[start..start + width]);
        }
    }

    // Keep the unlit dial for hand antialiasing and lit pixels for unchanged ticks.
    // Full redraws invalidate both on every scene change.
    fn capture(&mut self, canvas: &ClockCanvas<'_>, frame: &Frame, (top, glass): (f64, bool)) {
        let clip = canvas.clip;
        let count = (clip.right - clip.left) as usize * (clip.bottom - clip.top) as usize;
        self.raw.reserve_exact(count);
        self.shaded.reserve_exact(count);
        for row in clip.top..clip.bottom {
            let y = (f64::from(row) + 0.5) / canvas.scale - top;
            for col in clip.left..clip.right {
                let mut pixel = canvas.image.get_pixel(col, row).0;
                self.raw.push(pixel);
                let x = (f64::from(col) + 0.5) / canvas.scale - f64::from(WIDTH) / 2.0;
                if glass {
                    if frame.glow > 0.0 {
                        apply_glass_glow(&mut pixel, hover_glow(frame, x, y));
                    } else if pixel[3] != 255 {
                        pixel[3] = pixel[3].max(pixel[0]).max(pixel[1]).max(pixel[2]);
                    }
                } else {
                    apply_opaque_glow(&mut pixel, hover_glow(frame, x, y));
                }
                self.shaded.push(pixel);
            }
        }
    }
}

impl Frame {
    fn bounce_axes(&self) -> Option<(f64, f64)> {
        let base = self
            .device
            .map(|pose| (pose.sx, pose.sy))
            .or_else(|| self.peek.map(|pose| pose.axes))
            .or_else(|| {
                self.volume
                    .map(|pose| pose.shell_scale)
                    .filter(|&(sx, sy)| (sx - 1.0).abs() > 1e-6 || (sy - 1.0).abs() > 1e-6)
            })
            .or_else(|| {
                (self.compact_hover_dx.abs() > 1e-6).then_some((1.0 + self.compact_hover_dx, 1.0))
            });
        if self.shell_bounce_delta.abs() > 1e-6 {
            let s = 1.0 + self.shell_bounce_delta;
            let (bx, by) = base.unwrap_or((1.0, 1.0));
            Some((bx * s, by * s))
        } else {
            base
        }
    }

    fn shadow_offset(&self, scale: f64) -> f64 {
        if self
            .music
            .is_some_and(crate::compact_music::Pose::transformed)
            || self
                .bounce_axes()
                .is_some_and(|(_, sy)| (sy - 1.0).abs() > f64::EPSILON)
        {
            1.0 / scale
        } else {
            0.0
        }
    }
}

struct SpectrumRegion {
    frame: Frame,
    revision: u64,
    glass_revision: u64,
    glass_shadow_fade: u64,
    shadow: bool,
    color: [u8; 3],
    clip: Clip,
    shell_clip: Clip,
    origin: (f64, f64),
    base_ink: GlassPatch,
    backdrop: GlassPatch,
}

#[derive(Clone, Copy)]
struct CoverBounds {
    center: (f64, f64),
    half: f64,
    radius: f64,
    axes: (f64, f64),
}

#[derive(PartialEq)]
struct TrayShellKey {
    width: u64,
    height: u64,
    radius: u64,
    island_t: u64,
    glow: u64,
    dpi: u32,
    enable_shadow: bool,
    glass: bool,
    glass_revision: u64,
}

struct TrayShellCache {
    key: TrayShellKey,
    clip: Clip,
    columns: std::ops::Range<u32>,
    edge_rows: Vec<u32>,
    backdrop: GlassPatch,
}

#[derive(PartialEq, Eq)]
struct BlurredCoverKey {
    fingerprint: u64,
    width: u32,
    height: u32,
    dst_width: u32,
    dst_height: u32,
    display_bucket: i32,
    radius: i32,
}

struct BlurredCover {
    key: BlurredCoverKey,
    image: RgbaImage,
}

pub(crate) struct MainAtlas {
    atlas: GrayImage,
    pub(crate) icon_alpha: GrayImage,
    glyph_bounds: Vec<Clip>,
}

static MAIN_ATLAS: std::sync::OnceLock<MainAtlas> = std::sync::OnceLock::new();
static NETWORK_HEADER_ATLAS: std::sync::OnceLock<GrayImage> = std::sync::OnceLock::new();
static UPDATE_ICON_SHAPE: std::sync::OnceLock<Vec<Vec<f64>>> = std::sync::OnceLock::new();

pub(crate) fn main_atlas() -> super::Result<&'static MainAtlas> {
    if let Some(cached) = MAIN_ATLAS.get() {
        return Ok(cached);
    }
    let (atlas, icon_alpha, glyph_bounds) = Renderer::load_glyphs()?;
    Ok(MAIN_ATLAS.get_or_init(|| MainAtlas {
        atlas,
        icon_alpha,
        glyph_bounds,
    }))
}

fn main_atlas_or_report() -> Option<&'static MainAtlas> {
    match main_atlas() {
        Ok(glyphs) => Some(glyphs),
        Err(error) => {
            crate::media::report(format_args!("Main atlas decode failed: {error}"));
            None
        }
    }
}

pub(crate) fn network_header_icons() -> super::Result<&'static GrayImage> {
    if let Some(cached) = NETWORK_HEADER_ATLAS.get() {
        return Ok(cached);
    }
    let atlas = image::load_from_memory(include_bytes!("network-header.png"))?.into_rgba8();
    let decoded = GrayImage::from_fn(atlas.width(), 80, |x, y| {
        image::Luma([atlas.get_pixel(x, y)[3]])
    });
    Ok(NETWORK_HEADER_ATLAS.get_or_init(|| decoded))
}

fn update_icon_shape() -> super::Result<&'static [Vec<f64>]> {
    if let Some(cached) = UPDATE_ICON_SHAPE.get() {
        return Ok(cached.as_slice());
    }
    let parsed: Vec<Vec<f64>> = serde_json::from_str(include_str!("update-notification.json"))?;
    Ok(UPDATE_ICON_SHAPE.get_or_init(|| parsed).as_slice())
}

#[cfg(test)]
pub(crate) fn main_atlas_initialized() -> bool {
    MAIN_ATLAS.get().is_some()
}

#[cfg(test)]
pub(crate) fn network_header_initialized() -> bool {
    NETWORK_HEADER_ATLAS.get().is_some()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContentPass {
    Direct,
    ShadowInk,
}

pub struct Renderer {
    glass: Option<crate::glass::Plate>,
    liquid_glass: bool,
    glass_style: (f64, f64, f64),
    glass_revision: u64,
    last_glass_align: Option<(crate::glass::Plan, vnotch_core::settings::LiquidGlassConfig)>,
    content_shadow: ContentShadow,
    spectrum: Option<SpectrumRegion>,
    dial: Dial,
    text_strip: TextStrip,
    privacy_base: Option<(Frame, RgbaImage)>,
    tray_shell: Option<TrayShellCache>,
    pending_tray_backdrop: GlassPatch,
    content_pass: ContentPass,
    previous: Option<StaticScene>,
    blur_scratch: Vec<u8>,
    panel_scratch: RgbaImage,
    panel_scratch_dirty: Option<Clip>,
    patch_scratch: RgbaImage,
    mask_scratch: Vec<u8>,
    scaled_columns: Vec<Option<ArtworkSample>>,
    greeting_text: Option<String>,
    copied_text: Option<String>,
    blurred_covers: [Option<BlurredCover>; 2],
    pin_shape: [Vec<f64>; 1],
    pub(super) locale: vnotch_core::i18n::LocaleService,
    pub(super) notice: Option<crate::notification_view::Panel>,
    pub(super) quota: Option<crate::notification_view::QuotaPanel>,
    pub(super) device_panel: Option<crate::device_notice_view::Panel>,
    pub(super) charge_panel: Option<crate::charging_view::Panel>,
    battery: Option<crate::battery_view::Glyphs>,
    controls: [Option<f64>; 5],
    fill: [u8; 3],
    active_fill: [u8; 3],
    border: Option<[u8; 3]>,
    enable_shadow: bool,
    pub dirty: Clip,
    last_bounds: Option<Clip>,
    active_clip: Option<Clip>,
    sample_columns: Vec<[usize; 4]>,
    artwork_columns: Vec<(f64, Option<ArtworkSample>)>,
    timer: Option<TimerView>,
    camera: Option<super::camera_view::CameraView>,
    usage: Option<super::usage_view::UsageView>,
    mixer: Option<MixerView>,
    pub tray: Option<super::tray_view::TrayView>,
    widgets: Option<crate::widgets::Widgets>,
    media_font: Option<Font>,
    lyrics: Option<crate::lyrics_view::View>,
    copied_font: Option<Font>,
    compact_title_font: Option<(u32, Font)>,
    volume: Option<crate::volume_view::View>,
    pub(super) dpi: u32,
    clock: ClockFace,
    month_offset: f64,
    month_width: f64,
    pub surface: RgbaImage,
    scale: f64,
    pub(super) island: bool,
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Coordinates and alpha are clipped to the finite surface and byte range"
)]
pub(super) fn byte(value: f64) -> u8 {
    (value + 0.5) as u8
}

// Match image::sample_bilinear's half-texel origin and f32 rounding. Each
// coordinate is shared by a whole column or row of the projected artwork.
#[derive(Clone, Copy)]
struct ArtworkSample {
    low: usize,
    high: usize,
    weight: f32,
}

impl ArtworkSample {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "Decoded artwork is at most 256px per axis and the index is clamped before conversion"
    )]
    fn new(unit: f64, size: u32) -> Option<Self> {
        let unit = unit as f32;
        let last = size.checked_sub(1)?;
        if !(0.0..=1.0).contains(&unit) {
            return None;
        }
        let pos = (size as f32 * unit - 0.5).clamp(0.0, last as f32);
        let low = pos as u32;
        Some(Self {
            low: low as usize,
            high: (low + 1).min(last) as usize,
            weight: pos - low as f32,
        })
    }

    fn clamped(unit: f64, size: u32) -> Option<Self> {
        Self::new(unit.clamp(0.0, 1.0), size)
    }
}

struct BackdropMask {
    rect: [f64; 4],
    center: (f64, f64),
    radius: f64,
    stops: [f64; 3],
}

impl BackdropMask {
    fn opacity(&self, distance: f64) -> f64 {
        Self::gradient(self.stops, distance)
    }

    fn gradient([inner, middle, outer]: [f64; 3], distance: f64) -> f64 {
        if distance <= 0.35 {
            inner + (middle - inner) * distance / 0.35
        } else if distance <= 0.65 {
            middle + (outer - middle) * (distance - 0.35) / 0.30
        } else {
            outer * (0.95 - distance) / 0.30
        }
    }
}

#[derive(Clone, Copy)]
enum WidgetBackground {
    Lyrics,
    Canvas(f64),
}

struct BackdropLayers<'a> {
    clip: Clip,
    current: (&'a RgbaImage, f64, f64),
    outgoing: Option<(&'a RgbaImage, f64, f64)>,
    fade: f64,
    alpha: f64,
}

struct ArtworkRow<'a> {
    top: &'a [[u8; 4]],
    bottom: &'a [[u8; 4]],
    weight: f32,
    upper: f32,
}

impl<'a> ArtworkRow<'a> {
    fn new(image: &'a RgbaImage, v: f64) -> Option<Self> {
        let y = ArtworkSample::new(v, image.height())?;
        let stride = image.width() as usize;
        let data = image.as_raw().as_chunks::<4>().0;
        let row = |index: usize| &data[index * stride..(index + 1) * stride];
        Some(Self {
            top: row(y.low),
            bottom: row(y.high),
            weight: y.weight,
            upper: 1.0 - y.weight,
        })
    }

    fn clamped(image: &'a RgbaImage, v: f64) -> Option<Self> {
        Self::new(image, v.clamp(0.0, 1.0))
    }

    #[inline]
    fn sample(&self, x: ArtworkSample) -> Rgba<u8> {
        let top_left = self.top[x.low];
        let bottom_left = self.bottom[x.low];
        let top_right = self.top[x.high];
        let bottom_right = self.bottom[x.high];
        if top_left == bottom_left && top_left == top_right && top_left == bottom_right {
            return Rgba(top_left);
        }
        let left = 1.0 - x.weight;
        let upper = self.upper;
        let nw = left * upper;
        let sw = left * self.weight;
        let ne = x.weight * upper;
        let se = x.weight * self.weight;
        let channel = |i: usize| {
            let value = nw * f32::from(top_left[i])
                + sw * f32::from(bottom_left[i])
                + ne * f32::from(top_right[i])
                + se * f32::from(bottom_right[i]);
            byte(f64::from(value))
        };
        let alpha = if top_left[3] & bottom_left[3] & top_right[3] & bottom_right[3] == 255 {
            255
        } else {
            channel(3)
        };
        Rgba([channel(0), channel(1), channel(2), alpha])
    }
}

#[inline]
fn blend_artwork(pixel: &mut Rgba<u8>, color: Rgba<u8>, opacity: f64) {
    let alpha = (opacity * f64::from(color[3]) / 255.0).clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }
    let keep = 1.0 - alpha;
    for channel in 0..3 {
        let base = f64::from(pixel[channel]);
        pixel[channel] = byte(base * keep + f64::from(color[channel]) * alpha);
    }
    pixel[3] = byte(255.0 - f64::from(255 - pixel[3]) * keep);
}

// The white glyph and its black shadow share a premultiplied atlas texel.
// The shadow contributes coverage even where the ink channel is zero.
fn glass_ink(pixel: &mut Rgba<u8>, color: [u8; 3], ink: f64, alpha: f64) {
    let keep = 1.0 - alpha.clamp(0.0, 1.0);
    let clamped_ink = ink.clamp(0.0, 1.0);
    for (base, value) in pixel.0[..3].iter_mut().zip(color) {
        *base = byte(f64::from(*base) * keep + f64::from(value) * clamped_ink);
    }
    pixel[3] = byte(255.0 - f64::from(255 - pixel[3]) * keep);
}

fn blend_rgb_ink(pixel: &mut Rgba<u8>, color: [u8; 3], ink: f64, alpha: f64) {
    let keep = 1.0 - alpha.clamp(0.0, 1.0);
    let clamped_ink = ink.clamp(0.0, 1.0);
    for (base, value) in pixel.0[..3].iter_mut().zip(color) {
        *base = byte(f64::from(*base) * keep + f64::from(value) * clamped_ink);
    }
}

// TrackTitle uses the bundled SF Pro Display Bold face (hhea ascent 1950,
// units per em 2048). The 4x atlas already rounded its baseline once.
// Position that baseline at the destination pixel chosen for the live text.
fn media_title_top(top: f64, scale: f64) -> f64 {
    const ASCENT: f64 = 14.0 * 1950.0 / 2048.0;
    let atlas_baseline = (ASCENT * ATLAS_SCALE).round() / ATLAS_SCALE;
    ((top + ASCENT) * scale).round() / scale - atlas_baseline
}

fn glass_progress(pixel: &mut Rgba<u8>, coverage: f64, fill: Option<f64>, palette: MediaPalette) {
    // MainWindow.LiquidGlass uses a #59FFFFFF track under the playback gradient.
    let alpha = coverage * fill.map_or(89.0 / 255.0, |_| 1.0);
    let keep = 1.0 - alpha.clamp(0.0, 1.0);
    for i in 0..3 {
        let ink = fill.map_or(255.0, |grad| {
            crate::motion::mix(
                f64::from(palette.progress_start[i]),
                f64::from(palette.progress_end[i]),
                grad,
            )
        });
        pixel[i] = byte(f64::from(pixel[i]) * keep + ink * alpha);
    }
    pixel[3] = byte(255.0 - f64::from(255 - pixel[3]) * keep);
}

#[derive(Default)]
struct ContentShadow {
    ink: Vec<[u8; 4]>,
    row_has_ink: Vec<bool>,
    row_x_bounds: Vec<(usize, usize)>,
    blurred: Vec<u8>,
    scratch: Vec<u8>,
    local_buf: Vec<u8>,
    geometry: Option<(u32, u32, u64)>,
    active_rows: (usize, usize),
    active_cols: (usize, usize),
    bounds_stale: bool,
}

fn content_shadow_radii(scale: f64) -> super::Result<[i32; 3]> {
    let mut radii = [0; 3];
    vnotch_core::glass::gaussian_box_radii(8.0 * scale / 3.0, 3, &mut radii)?;
    Ok(radii)
}

fn content_shadow_depth(scale: f64) -> u32 {
    vnotch_core::platform::round_to_i32_ties_even(1.2 * scale)
        .max(0)
        .cast_unsigned()
}

fn content_shadow_pad(scale: f64) -> u32 {
    content_shadow_radii(scale).map_or(24, |r| {
        u32::try_from((r[0] + r[1] + r[2]).max(0))
            .unwrap_or(0)
            .saturating_add(1)
    })
}

fn expanded_shadow_clip(sub: Clip, shell: Clip, scale: f64) -> Clip {
    let pad = content_shadow_pad(scale);
    let depth = content_shadow_depth(scale);
    Clip {
        left: sub.left.saturating_sub(pad).max(shell.left),
        top: sub.top.saturating_sub(pad).max(shell.top),
        right: sub.right.saturating_add(pad).min(shell.right),
        bottom: sub.bottom.saturating_add(pad + depth).min(shell.bottom),
    }
}

fn blur_shadow(
    pixels: &mut [u8],
    scratch: &mut Vec<u8>,
    (width, height): (u32, u32),
    radius: f64,
) -> super::Result<()> {
    let mut radii = [0; 3];
    vnotch_core::glass::gaussian_box_radii(radius / 3.0, 3, &mut radii)?;
    scratch.resize(pixels.len(), 0);
    let (width, height) = (i32::try_from(width)?, i32::try_from(height)?);
    for radius in radii {
        vnotch_core::imaging::blur::box_blur_alpha(pixels, scratch, [width, height, radius])?;
    }
    Ok(())
}

#[inline]
fn quad_is_zero(quad: &[[u8; 4]; 4]) -> bool {
    let lo = u64::from_ne_bytes([
        quad[0][0], quad[0][1], quad[0][2], quad[0][3], quad[1][0], quad[1][1], quad[1][2],
        quad[1][3],
    ]);
    let hi = u64::from_ne_bytes([
        quad[2][0], quad[2][1], quad[2][2], quad[2][3], quad[3][0], quad[3][1], quad[3][2],
        quad[3][3],
    ]);
    (lo | hi) == 0
}

fn update_ink_row(row: &mut [[u8; 4]], source: &[[u8; 4]]) -> (bool, usize, usize) {
    let (mut changed, mut first_x, mut last_x) = (false, row.len(), 0_usize);
    let (row_q, row_r) = row.as_chunks_mut::<4>();
    let (src_q, src_r) = source.as_chunks::<4>();
    for (chunk_idx, (old4, src4)) in row_q.iter_mut().zip(src_q).enumerate() {
        if quad_is_zero(src4) {
            if !quad_is_zero(old4) {
                changed |= (old4[0][3] | old4[1][3] | old4[2][3] | old4[3][3]) != 0;
                *old4 = [[0; 4]; 4];
            }
            continue;
        }
        let base_x = chunk_idx * 4;
        for (k, (old, &[r, g, b, a])) in old4.iter_mut().zip(src4).enumerate() {
            let alpha = a.max(r).max(g).max(b);
            changed |= old[3] != alpha;
            if alpha != 0 {
                let x = base_x + k;
                first_x = first_x.min(x);
                last_x = x + 1;
            }
            *old = [r, g, b, alpha];
        }
    }
    let tail_base = row_q.len() * 4;
    for (k, (old, &[r, g, b, a])) in row_r.iter_mut().zip(src_r).enumerate() {
        let alpha = a.max(r).max(g).max(b);
        changed |= old[3] != alpha;
        if alpha != 0 {
            let x = tail_base + k;
            first_x = first_x.min(x);
            last_x = x + 1;
        }
        *old = [r, g, b, alpha];
    }
    (changed, first_x, last_x)
}

type InkStripe<'a> = (&'a mut [[u8; 4]], &'a mut [bool], &'a mut [(usize, usize)]);

fn scan_ink_stripe(
    (ink_s, has_s, bnd_s): InkStripe<'_>,
    (pixels, stride, width, height): (&[[u8; 4]], usize, usize, usize),
    (left, top, y_base): (usize, usize, usize),
    rescan: bool,
) -> (bool, usize, usize, usize, usize) {
    let (mut chg, mut fy, mut ly) = (false, height, 0_usize);
    let (mut fx, mut lx) = (width, 0_usize);
    for (dr, ((row, has_ink), bnd)) in ink_s
        .chunks_exact_mut(width)
        .zip(has_s.iter_mut())
        .zip(bnd_s.iter_mut())
        .enumerate()
    {
        let row_idx = y_base + dr;
        let start = (top + row_idx) * stride + left;
        let source = &pixels[start..start + width];
        let (rx0, rx1) = if !rescan && source == row {
            *bnd
        } else {
            let (rc, r0, r1) = update_ink_row(row, source);
            chg |= rc;
            *has_ink = r0 < r1;
            *bnd = (r0, r1);
            (r0, r1)
        };
        if rx0 < rx1 {
            fy = fy.min(row_idx);
            ly = row_idx;
            fx = fx.min(rx0);
            lx = lx.max(rx1);
        }
    }
    (chg, fy, ly, fx, lx)
}

impl ContentShadow {
    fn scan_ink_rows_parallel(
        &mut self,
        (pixels, stride): (&[[u8; 4]], usize),
        (left, top, width, height): (usize, usize, usize, usize),
        rescan: bool,
    ) -> (bool, (usize, usize), (usize, usize)) {
        use rayon::prelude::*;
        let stripe_rows = (height / 8).clamp(8, 24);
        let ink_chunks = self.ink.par_chunks_mut(stripe_rows * width);
        let has_chunks = self.row_has_ink.par_chunks_mut(stripe_rows);
        let bounds_chunks = self.row_x_bounds.par_chunks_mut(stripe_rows);
        let (changed, first_y, last_y, first_x, last_x) =
            vnotch_rust::sys::runtime::with_glass_pool(|| {
                ink_chunks
                    .zip(has_chunks)
                    .zip(bounds_chunks)
                    .enumerate()
                    .map(|(stripe, ((ink_s, has_s), bnd_s))| {
                        scan_ink_stripe(
                            (ink_s, has_s, bnd_s),
                            (pixels, stride, width, height),
                            (left, top, stripe * stripe_rows),
                            rescan,
                        )
                    })
                    .reduce(
                        || (false, height, 0_usize, width, 0_usize),
                        |a, b| {
                            (
                                a.0 || b.0,
                                a.1.min(b.1),
                                a.2.max(b.2),
                                a.3.min(b.3),
                                a.4.max(b.4),
                            )
                        },
                    )
            });
        (changed, (first_y, last_y), (first_x, last_x))
    }

    fn scan_ink_rows(
        &mut self,
        surface: &RgbaImage,
        clip: Clip,
        rescan: bool,
    ) -> (bool, (usize, usize), (usize, usize)) {
        let (width, height) = (
            (clip.right - clip.left) as usize,
            (clip.bottom - clip.top) as usize,
        );
        self.ink.resize(width * height, [0; 4]);
        self.row_has_ink.resize(height, false);
        self.row_x_bounds.resize(height, (width, 0));
        let stride = surface.width() as usize;
        let pixels = surface.as_raw().as_chunks::<4>().0;
        let (left, top) = (clip.left as usize, clip.top as usize);
        if height >= 32 && width.saturating_mul(height) >= 48_000 {
            return self.scan_ink_rows_parallel(
                (pixels, stride),
                (left, top, width, height),
                rescan,
            );
        }
        let (chg, fy, ly, fx, lx) = scan_ink_stripe(
            (&mut self.ink, &mut self.row_has_ink, &mut self.row_x_bounds),
            (pixels, stride, width, height),
            (left, top, 0),
            rescan,
        );
        (chg, (fy, ly), (fx, lx))
    }

    fn pack_ink_alpha(&mut self, width: usize, [x0, y0, x1, y1]: [usize; 4]) -> usize {
        let (sub_w, sub_h) = (x1 - x0, y1 - y0);
        let sub_len = sub_w * sub_h;
        self.local_buf.resize(sub_len, 0);
        for (dy, rel_y) in (y0..y1).enumerate() {
            let src = &self.ink[rel_y * width + x0..rel_y * width + x1];
            let dst = &mut self.local_buf[dy * sub_w..(dy + 1) * sub_w];
            for (d, px) in dst.iter_mut().zip(src) {
                *d = px[3];
            }
        }
        sub_len
    }

    fn blur_active_2d_packed(
        &mut self,
        width: usize,
        bounds @ [x0, y0, x1, y1]: [usize; 4],
        radii: [i32; 3],
    ) -> super::Result<()> {
        let sub_w = x1 - x0;
        let sub_len = self.pack_ink_alpha(width, bounds);
        self.scratch.resize(sub_len, 0);
        let dims = [i32::try_from(sub_w)?, i32::try_from(y1 - y0)?];
        for radius in radii {
            vnotch_core::imaging::blur::box_blur_alpha(
                &mut self.local_buf[..sub_len],
                &mut self.scratch[..sub_len],
                [dims[0], dims[1], radius],
            )?;
        }
        for (dy, rel_y) in (y0..y1).enumerate() {
            let row = &mut self.blurred[rel_y * width..(rel_y + 1) * width];
            row[..x0].fill(0);
            row[x0..x1].copy_from_slice(&self.local_buf[dy * sub_w..(dy + 1) * sub_w]);
            row[x1..].fill(0);
        }
        Ok(())
    }

    fn blur_active_full_width(
        &mut self,
        width: usize,
        (y0, y1): (usize, usize),
        radii: [i32; 3],
    ) -> super::Result<()> {
        let (slice_start, slice_end) = (y0 * width, y1 * width);
        for (dst, px) in self.blurred[slice_start..slice_end]
            .iter_mut()
            .zip(&self.ink[slice_start..slice_end])
        {
            *dst = px[3];
        }
        let sub_len = slice_end - slice_start;
        self.scratch.resize(sub_len, 0);
        let dims = [i32::try_from(width)?, i32::try_from(y1 - y0)?];
        for radius in radii {
            vnotch_core::imaging::blur::box_blur_alpha(
                &mut self.blurred[slice_start..slice_end],
                &mut self.scratch[..sub_len],
                [dims[0], dims[1], radius],
            )?;
        }
        Ok(())
    }

    fn blur_active_rows(
        &mut self,
        (width, height): (usize, usize),
        ((first_y, last_y), (first_x, last_x)): ((usize, usize), (usize, usize)),
        scale: f64,
    ) -> super::Result<()> {
        self.blurred.resize(width * height, 0);
        if first_y >= height || first_x >= last_x {
            self.blurred.fill(0);
            self.active_rows = (height, height);
            self.active_cols = (width, width);
            return Ok(());
        }
        let radii = content_shadow_radii(scale)?;
        let pad = usize::try_from((radii[0] + radii[1] + radii[2]).max(0))
            .unwrap_or(0)
            .saturating_add(1);
        let (y0, y1) = (first_y.saturating_sub(pad), (last_y + 1 + pad).min(height));
        let (x0, x1) = (first_x.saturating_sub(pad), (last_x + pad).min(width));
        self.blurred[..y0 * width].fill(0);
        self.blurred[y1 * width..].fill(0);
        if x0 == 0 && x1 == width {
            self.blur_active_full_width(width, (y0, y1), radii)?;
        } else {
            self.blur_active_2d_packed(width, [x0, y0, x1, y1], radii)?;
        }
        self.active_rows = (y0, y1);
        self.active_cols = (x0, x1);
        Ok(())
    }

    fn capture(&mut self, surface: &RgbaImage, clip: Clip, scale: f64) -> super::Result<()> {
        let size = (clip.right - clip.left, clip.bottom - clip.top);
        let geometry = (size.0, size.1, scale.to_bits());
        let geometry_changed = self.geometry.take() != Some(geometry);
        let (width, height) = (size.0 as usize, size.1 as usize);
        if width == 0 || height == 0 {
            return Err("empty content shadow clip".into());
        }
        let rescan = geometry_changed || self.bounds_stale;
        let (rows_changed, y_bounds, x_bounds) = self.scan_ink_rows(surface, clip, rescan);
        if geometry_changed || rows_changed {
            self.blur_active_rows((width, height), (y_bounds, x_bounds), scale)?;
        }
        self.bounds_stale = false;
        self.geometry = Some(geometry);
        Ok(())
    }
}

#[inline]
fn diff_ink_pixel(old: &mut [u8; 4], [r, g, b, a]: [u8; 4]) -> (bool, bool) {
    let alpha = a.max(r).max(g).max(b);
    let next = [r, g, b, alpha];
    if *old == next {
        return (false, false);
    }
    let alpha_chg = old[3] != alpha;
    *old = next;
    (true, alpha_chg)
}

fn diff_ink_subrow(
    ink_row: &mut [[u8; 4]],
    src_row: &[[u8; 4]],
    sx0: usize,
) -> (bool, usize, usize) {
    let (mut changed, mut dx0, mut dx1) = (false, sx0 + ink_row.len(), sx0);
    let (ink_q, ink_r) = ink_row.as_chunks_mut::<4>();
    let (src_q, src_r) = src_row.as_chunks::<4>();
    for (chunk, (old4, src4)) in ink_q.iter_mut().zip(src_q).enumerate() {
        if quad_is_zero(src4) && quad_is_zero(old4) {
            continue;
        }
        let base = sx0 + chunk * 4;
        for (k, (old, &src)) in old4.iter_mut().zip(src4).enumerate() {
            let (c, ac) = diff_ink_pixel(old, src);
            changed |= c;
            if ac {
                dx0 = dx0.min(base + k);
                dx1 = dx1.max(base + k + 1);
            }
        }
    }
    let tail_base = sx0 + ink_q.len() * 4;
    for (k, (old, &src)) in ink_r.iter_mut().zip(src_r).enumerate() {
        let (c, ac) = diff_ink_pixel(old, src);
        changed |= c;
        if ac {
            dx0 = dx0.min(tail_base + k);
            dx1 = dx1.max(tail_base + k + 1);
        }
    }
    (changed, dx0, dx1)
}

#[inline]
fn expand_box([x0, y0, x1, y1]: [usize; 4], pad: usize, (w, h): (usize, usize)) -> [usize; 4] {
    [
        x0.saturating_sub(pad),
        y0.saturating_sub(pad),
        x1.saturating_add(pad).min(w),
        y1.saturating_add(pad).min(h),
    ]
}

fn compact_local_alpha(buf: &mut [u8], curr: [usize; 4], next: [usize; 4]) {
    if curr == next {
        return;
    }
    let cw = curr[2] - curr[0];
    let (nw, nh) = (next[2] - next[0], next[3] - next[1]);
    let (dx, dy) = (next[0] - curr[0], next[1] - curr[1]);
    for r in 0..nh {
        let src_start = (dy + r) * cw + dx;
        buf.copy_within(src_start..src_start + nw, r * nw);
    }
}

impl ContentShadow {
    fn diff_ink_subrect(
        &mut self,
        surface: &RgbaImage,
        shell_clip: Clip,
        sub_clip: Clip,
    ) -> Option<[usize; 4]> {
        let width = (shell_clip.right - shell_clip.left) as usize;
        let stride = surface.width() as usize;
        let pixels = surface.as_raw().as_chunks::<4>().0;
        let (sx0, sy0) = (
            (sub_clip.left - shell_clip.left) as usize,
            (sub_clip.top - shell_clip.top) as usize,
        );
        let (sx1, sy1) = (
            (sub_clip.right - shell_clip.left) as usize,
            (sub_clip.bottom - shell_clip.top) as usize,
        );
        let (mut dx0, mut dy0, mut dx1, mut dy1) = (sx1, sy1, sx0, sy0);
        let mut any_change = false;
        for rel_y in sy0..sy1 {
            let y = shell_clip.top as usize + rel_y;
            let src_row =
                &pixels[y * stride + sub_clip.left as usize..y * stride + sub_clip.right as usize];
            let ink_row = &mut self.ink[rel_y * width + sx0..rel_y * width + sx1];
            let (row_chg, rx0, rx1) = diff_ink_subrow(ink_row, src_row, sx0);
            any_change |= row_chg;
            if rx0 < rx1 {
                dx0 = dx0.min(rx0);
                dx1 = dx1.max(rx1);
                dy0 = dy0.min(rel_y);
                dy1 = dy1.max(rel_y + 1);
            }
        }
        if any_change {
            self.bounds_stale = true;
        }
        (dx0 < dx1 && dy0 < dy1).then_some([dx0, dy0, dx1, dy1])
    }

    fn scatter_local_blurred(&mut self, width: usize, curr: [usize; 4], out: [usize; 4]) {
        let cw = curr[2] - curr[0];
        let (off_x, out_w) = (out[0] - curr[0], out[2] - out[0]);
        for rel_y in out[1]..out[3] {
            let src_start = (rel_y - curr[1]) * cw + off_x;
            let dst_start = rel_y * width + out[0];
            self.blurred[dst_start..dst_start + out_w]
                .copy_from_slice(&self.local_buf[src_start..src_start + out_w]);
        }
    }

    fn blur_local_subrect(
        &mut self,
        (width, height): (usize, usize),
        dirty: [usize; 4],
        scale: f64,
    ) -> super::Result<[usize; 4]> {
        let radii = content_shadow_radii(scale)?;
        let r = radii.map(|v| usize::try_from(v.max(0)).unwrap_or(0));
        let rem = [r[0] + r[1] + r[2], r[1] + r[2], r[2], 0];
        let out = expand_box(dirty, rem[0], (width, height));
        let mut curr = expand_box(out, rem[0], (width, height));
        let _ = self.pack_ink_alpha(width, curr);
        for pass in 0..3 {
            let (cw, ch) = (curr[2] - curr[0], curr[3] - curr[1]);
            let len = cw * ch;
            if radii[pass] > 0 {
                self.scratch.resize(len, 0);
                vnotch_core::imaging::blur::box_blur_alpha(
                    &mut self.local_buf[..len],
                    &mut self.scratch[..len],
                    [i32::try_from(cw)?, i32::try_from(ch)?, radii[pass]],
                )?;
            }
            let next = expand_box(out, rem[pass + 1], (width, height));
            if pass < 2 {
                compact_local_alpha(&mut self.local_buf, curr, next);
                curr = next;
            }
        }
        self.scatter_local_blurred(width, curr, out);
        self.active_rows = (
            self.active_rows.0.min(out[1]),
            self.active_rows.1.max(out[3]),
        );
        self.active_cols = (
            self.active_cols.0.min(out[0]),
            self.active_cols.1.max(out[2]),
        );
        Ok(out)
    }

    fn update_from_surface(
        &mut self,
        surface: &RgbaImage,
        (shell_clip, sub_clip): (Clip, Clip),
        scale: f64,
    ) -> super::Result<Clip> {
        let size = (
            shell_clip.right - shell_clip.left,
            shell_clip.bottom - shell_clip.top,
        );
        if self.geometry != Some((size.0, size.1, scale.to_bits()))
            || !clip_contains(shell_clip, sub_clip)
        {
            return Err("content shadow subrect geometry mismatch".into());
        }
        let Some(dirty) = self.diff_ink_subrect(surface, shell_clip, sub_clip) else {
            return Ok(sub_clip);
        };
        let (width, height) = (size.0 as usize, size.1 as usize);
        let [ox0, oy0, ox1, oy1] = self.blur_local_subrect((width, height), dirty, scale)?;
        let depth = content_shadow_depth(scale) as usize;
        let shadow_clip = Clip {
            left: shell_clip.left + u32::try_from(ox0).unwrap_or(0),
            top: shell_clip.top + u32::try_from(oy0).unwrap_or(0),
            right: shell_clip.left + u32::try_from(ox1).unwrap_or(0),
            bottom: shell_clip.top + u32::try_from((oy1 + depth).min(height)).unwrap_or(0),
        };
        Ok(union_dirty(sub_clip, shadow_clip))
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Fixed-point alpha weights are bounded within 0..=65536 and channel outputs in 0..=255"
    )]
    fn compose_bounds(
        &self,
        surface: &mut RgbaImage,
        (shell_clip, [x0, y0, x1, y1]): (Clip, [usize; 4]),
        (scale, shadow_alpha): (f64, f64),
    ) {
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let width = (shell_clip.right - shell_clip.left) as usize;
        let depth = content_shadow_depth(scale) as usize;
        let offset = depth * width;
        let shade_q16 = (shadow_alpha.clamp(0.0, 1.0) * (65_536.0 / 510.0)).round() as u32;
        let len = x1 - x0;
        let stride = surface.width() as usize;
        let (pixels, _) = surface.as_mut().as_chunks_mut::<4>();
        let (ink, blurred) = (&self.ink, &self.blurred);
        let left_px = shell_clip.left as usize + x0;
        let row_start = shell_clip.top + u32::try_from(y0).unwrap_or(0);
        let row_end = shell_clip.top + u32::try_from(y1).unwrap_or(0);
        for_each_shell_row(
            pixels,
            (stride, len),
            row_start..row_end,
            |row, full_line| {
                let rel_y = (row - shell_clip.top) as usize;
                let start = rel_y * width + x0;
                let line = &mut full_line[left_px..left_px + len];
                let ink_row = &ink[start..start + len];
                if rel_y >= depth {
                    compose_shadowed_row(
                        line,
                        ink_row,
                        &blurred[start - offset..start - offset + len],
                        shade_q16,
                    );
                } else {
                    compose_unshadowed_row(line, ink_row);
                }
            },
        );
    }

    fn compose(&self, surface: &mut RgbaImage, clip: Clip, (scale, shadow_alpha): (f64, f64)) {
        let (width, height) = (
            (clip.right - clip.left) as usize,
            (clip.bottom - clip.top) as usize,
        );
        let (row0, row1) = self.active_rows;
        let (col0, col1) = self.active_cols;
        if row0 >= row1 || col0 >= col1 {
            return;
        }
        let depth = content_shadow_depth(scale) as usize;
        let bounds = [
            col0.min(width),
            row0.min(height),
            col1.min(width),
            row1.saturating_add(depth).min(height),
        ];
        self.compose_bounds(surface, (clip, bounds), (scale, shadow_alpha));
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Fixed-point alpha weights are bounded within 0..=65536 and channel outputs in 0..=255"
    )]
    fn compose_subrect_from_backdrop(
        &self,
        surface: &mut RgbaImage,
        (shell_clip, sub): (Clip, Clip),
        (backdrop, scale, shadow_alpha): (&GlassPatch, f64, f64),
    ) -> bool {
        if !clip_contains(shell_clip, sub) || !clip_contains(backdrop.clip, sub) {
            return false;
        }
        let width = (shell_clip.right - shell_clip.left) as usize;
        let bg_w = (backdrop.clip.right - backdrop.clip.left) as usize;
        let bg_dx = (sub.left - backdrop.clip.left) as usize;
        let x0 = (sub.left - shell_clip.left) as usize;
        let len = (sub.right - sub.left) as usize;
        let depth = content_shadow_depth(scale) as usize;
        let offset = depth * width;
        let shade_q16 = (shadow_alpha.clamp(0.0, 1.0) * (65_536.0 / 510.0)).round() as u32;
        let stride = surface.width() as usize;
        let (pixels, _) = surface.as_mut().as_chunks_mut::<4>();
        for row in sub.top..sub.bottom {
            let rel_y = (row - shell_clip.top) as usize;
            let start = rel_y * width + x0;
            let dst_off = row as usize * stride + sub.left as usize;
            let bg_off = (row - backdrop.clip.top) as usize * bg_w + bg_dx;
            let dst = &mut pixels[dst_off..dst_off + len];
            let bg = &backdrop.pixels[bg_off..bg_off + len];
            let ink = &self.ink[start..start + len];
            if rel_y >= depth {
                let shade = &self.blurred[start - offset..start - offset + len];
                compose_shadowed_row_from_bg(dst, (bg, ink), shade, shade_q16);
            } else {
                compose_unshadowed_row_from_bg(dst, bg, ink);
            }
        }
        true
    }
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Fixed-point channel outputs are strictly in 0..=255"
)]
fn scale_rb_q16(r: u8, b: u8, keep: u32) -> (u8, u8) {
    let rb = (u64::from(r) | (u64::from(b) << 32)) * u64::from(keep) + 0x0000_8000_0000_8000;
    (((rb >> 16) & 0xFF) as u8, (rb >> 48) as u8)
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Fixed-point channel outputs are strictly in 0..=255"
)]
fn compose_shadowed_pixel(pixel: &mut [u8; 4], ink: [u8; 4], shade: u8, shade_q16: u32) {
    if ink[3] == 0 {
        if shade == 0 {
            return;
        }
        let keep = 65_536_u32.saturating_sub(u32::from(shade) * shade_q16);
        let (r, b) = scale_rb_q16(pixel[0], pixel[2], keep);
        pixel[0] = r;
        pixel[1] = ((u32::from(pixel[1]) * keep + 32_768) >> 16) as u8;
        pixel[2] = b;
        if pixel[3] != 255 {
            pixel[3] = 255 - (((u32::from(255 - pixel[3]) * keep + 32_768) >> 16) as u8);
        }
    } else if ink[3] == 255 {
        *pixel = ink;
    } else {
        let inv_shade = 65_536_u32.saturating_sub(u32::from(shade) * shade_q16);
        let ink_keep = (u64::from(255 - ink[3]) * 65_793 + 128) >> 8;
        let keep = ((ink_keep * u64::from(inv_shade) + 32_768) >> 16) as u32;
        blend_content_pixel(pixel, ink, keep);
    }
}

fn compose_shadowed_row_from_bg(
    dst: &mut [[u8; 4]],
    (bg, ink): (&[[u8; 4]], &[[u8; 4]]),
    shade_row: &[u8],
    shade_q16: u32,
) {
    let (dst_q, dst_r) = dst.as_chunks_mut::<4>();
    let (bg_q, bg_r) = bg.as_chunks::<4>();
    let (ink_q, ink_r) = ink.as_chunks::<4>();
    let (shade_q, shade_r) = shade_row.as_chunks::<4>();
    for (((d4, b4), i4), s4) in dst_q.iter_mut().zip(bg_q).zip(ink_q).zip(shade_q) {
        if u32::from_ne_bytes(*s4) == 0 && (i4[0][3] | i4[1][3] | i4[2][3] | i4[3][3]) == 0 {
            *d4 = *b4;
            continue;
        }
        for (((d, &b), &i), &s) in d4.iter_mut().zip(b4).zip(i4).zip(s4) {
            if i[3] == 255 {
                *d = i;
            } else {
                let mut px = b;
                compose_shadowed_pixel(&mut px, i, s, shade_q16);
                *d = px;
            }
        }
    }
    for (((d, &b), &i), &s) in dst_r.iter_mut().zip(bg_r).zip(ink_r).zip(shade_r) {
        if i[3] == 255 {
            *d = i;
        } else {
            let mut px = b;
            compose_shadowed_pixel(&mut px, i, s, shade_q16);
            *d = px;
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Fixed-point channel outputs are strictly in 0..=255"
)]
fn compose_unshadowed_row_from_bg(dst: &mut [[u8; 4]], bg: &[[u8; 4]], ink: &[[u8; 4]]) {
    for ((d, &b), &i) in dst.iter_mut().zip(bg).zip(ink) {
        if i[3] == 0 {
            *d = b;
        } else if i[3] == 255 {
            *d = i;
        } else {
            let mut px = b;
            let keep = ((u64::from(255 - i[3]) * 65_793 + 128) >> 8) as u32;
            blend_content_pixel(&mut px, i, keep);
            *d = px;
        }
    }
}

fn compose_shadowed_row(
    line: &mut [[u8; 4]],
    ink_row: &[[u8; 4]],
    shade_row: &[u8],
    shade_q16: u32,
) {
    let (line_q, line_r) = line.as_chunks_mut::<4>();
    let (ink_q, ink_r) = ink_row.as_chunks::<4>();
    let (shade_q, shade_r) = shade_row.as_chunks::<4>();
    for ((l4, i4), s4) in line_q.iter_mut().zip(ink_q).zip(shade_q) {
        if u32::from_ne_bytes(*s4) == 0 && (i4[0][3] | i4[1][3] | i4[2][3] | i4[3][3]) == 0 {
            continue;
        }
        for ((pixel, &ink), &shade) in l4.iter_mut().zip(i4).zip(s4) {
            compose_shadowed_pixel(pixel, ink, shade, shade_q16);
        }
    }
    for ((pixel, &ink), &shade) in line_r.iter_mut().zip(ink_r).zip(shade_r) {
        compose_shadowed_pixel(pixel, ink, shade, shade_q16);
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Fixed-point channel outputs are strictly in 0..=255"
)]
fn compose_unshadowed_row(line: &mut [[u8; 4]], ink_row: &[[u8; 4]]) {
    for (pixel, &ink) in line.iter_mut().zip(ink_row) {
        if ink[3] == 0 {
            continue;
        }
        if ink[3] == 255 {
            *pixel = ink;
            continue;
        }
        let keep = ((u64::from(255 - ink[3]) * 65_793 + 128) >> 8) as u32;
        blend_content_pixel(pixel, ink, keep);
    }
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Fixed-point channel outputs are strictly in 0..=255"
)]
fn blend_content_pixel(pixel: &mut [u8; 4], ink: [u8; 4], keep: u32) {
    let (r, b) = scale_rb_q16(pixel[0], pixel[2], keep);
    pixel[0] = r.saturating_add(ink[0]);
    pixel[1] = (((u32::from(pixel[1]) * keep + 32_768) >> 16) as u8).saturating_add(ink[1]);
    pixel[2] = b.saturating_add(ink[2]);
    pixel[3] = 255 - (((u32::from(255 - pixel[3]) * keep + 32_768) >> 16) as u8);
}

fn atlas_sum(atlas: &[u8], rows: [usize; 4], offsets: &[usize; 4]) -> u32 {
    let mut sum = 0;
    for start in rows {
        for &index in offsets {
            sum += u32::from(atlas[start + index]);
        }
    }
    sum
}

fn distance(edge: f64, y: f64, frame: &Frame, island_t: f64) -> f64 {
    let height = frame.height;
    let radius = frame.radius;
    let vertical = (y - height * 0.5).abs() - height * 0.5;
    let r = if y > height * 0.5 {
        radius
    } else {
        radius * island_t
    };
    if let Some((sx, sy)) = frame.bounce_axes() {
        // The compact bounce transforms the two axes of each corner independently.
        let dx = edge / sx + r;
        let dy = vertical / sy + r;
        if dx > 0.0 && dy > 0.0 {
            return (dx * dx + dy * dy).sqrt() - r;
        }
        return edge.max(vertical);
    }
    let dx = edge + r;
    let dy = vertical + r;
    if dx > 0.0 && dy > 0.0 {
        (dx * dx + dy * dy).sqrt() - r
    } else {
        edge.max(vertical)
    }
}

fn hover_glow(frame: &Frame, x: f64, y: f64) -> f64 {
    let dx = x / (frame.width * 0.9);
    let dy = y / (frame.height * 1.1);
    radial_glow(frame.glow, (dx * dx + dy * dy).sqrt())
}

fn radial_glow(opacity: f64, r: f64) -> f64 {
    let stop = if r < 0.65 {
        40.0 - 32.0 * r / 0.65
    } else {
        8.0 * (1.0 - r).max(0.0) / 0.35
    };
    stop * opacity
}

// NotchSoftShadow.AlphaAt uses sigma = 20/3 and a 4 DIP downward offset.
fn band_alpha(distance: f64) -> f64 {
    if distance >= 20.0 {
        return 0.0;
    }
    if distance <= -24.0 {
        return 0.6;
    }
    let z = distance.abs() * 0.15 / std::f64::consts::SQRT_2;
    let t = 1.0 / (1.0 + 0.327_591_1 * z);
    let erf = 1.0
        - (((((1.061_405_429 * t - 1.453_152_027) * t) + 1.421_413_741) * t - 0.284_496_736) * t
            + 0.254_829_592)
            * t
            * (-z * z).exp();
    0.3 * (1.0 - distance.signum() * erf)
}

#[cfg(test)]
mod shadow_tests {
    use super::*;

    #[test]
    fn artwork_scanlines_match_image_sampling_at_edges_and_fractional_scales() {
        for (w, h) in [(0, 0), (1, 1), (1, 17), (21, 1), (73, 64), (128, 192)] {
            let image = RgbaImage::from_fn(w, h, |x, y| {
                Rgba((x * 173 + y * 367).wrapping_mul(0x753a_98e7).to_le_bytes())
            });
            for j in -1_i16..=80 {
                let v = f32::from(j) / 79.0;
                let row = ArtworkRow::new(&image, f64::from(v));
                for i in -1_i16..=152 {
                    let u = f32::from(i) / 151.0;
                    let x = ArtworkSample::new(f64::from(u), w);
                    let actual = row.as_ref().zip(x).map(|(line, col)| line.sample(col));
                    assert_eq!(actual, image::imageops::sample_bilinear(&image, u, v));
                }
            }
        }
    }

    #[test]
    fn clock_drag_invalidates_static_scene_until_settled() -> crate::Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.);
        let time = SYSTEMTIME::default();
        let cached =
            |view: &mut MainView, now| StaticScene::new(&view.frame(now), &time, view, 0).is_some();
        assert!(cached(&mut view, 1000.));
        view.widget_motion.drag(10.);
        assert!(!cached(&mut view, 1010.));
        view.widget_motion.snap(1020.);
        assert!(!cached(&mut view, 1100.));
        assert!(cached(&mut view, 1210.));
        Ok(())
    }

    #[test]
    fn lyrics_and_canvas_use_distinct_masks_and_preserve_shell_alpha() -> crate::Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.);
        let frame = view.frame(1100.);
        let image = RgbaImage::from_pixel(40, 78, Rgba([255, 255, 255, 255]));
        for dpi in [96, 120, 144] {
            let mut renderer = Renderer::new(dpi, false)?;
            let clip = renderer.media_clip(&frame, 0.);
            let mut sample = |style| {
                renderer.surface.fill(0);
                renderer.widget_background(
                    &frame,
                    (0., clip, frame.expanded_width()),
                    (&image, 1., style),
                );
                assert!(renderer.surface.pixels().all(|p| p[3] == 0));
                renderer.surface.pixels().map(|p| p[0]).max().unwrap()
            };
            assert!((184..=187).contains(&sample(WidgetBackground::Lyrics)));
            assert!((235..=238).contains(&sample(WidgetBackground::Canvas(1.))));
            assert!((46..=48).contains(&sample(WidgetBackground::Canvas(0.2))));
        }
        Ok(())
    }

    #[test]
    fn clipping_media_masks_preserves_the_final_shell() -> crate::Result<()> {
        let texture = RgbaImage::from_fn(73, 41, |x, y| {
            Rgba([x.to_le_bytes()[0], y.to_le_bytes()[0], 223, 255])
        });
        let mask = BackdropMask {
            rect: [293.5, 72.0, 350.0, 200.0],
            center: (0.30, 0.56),
            radius: 0.52,
            stops: [255.0, 153.0, 68.0],
        };
        for (dpi, island) in [(96, false), (120, true), (144, false)] {
            let mut renderer = Renderer::new(dpi, island)?;
            let mut view = MainView::new(crate::Layout {
                island,
                widget: true,
            })?;
            view.toggle(0.0);
            let top = if island { 8.0 } else { 0.0 };
            for elapsed in [38.5, 152.2, 575.0] {
                let frame = view.frame(elapsed);
                let mut layers = BackdropLayers {
                    current: (&texture, 0.79, 1.0),
                    outgoing: Some((&texture, 0.31, 1.0)),
                    fade: 0.6,
                    alpha: frame.content_alpha,
                    clip: Clip {
                        left: 0,
                        top: 0,
                        right: renderer.surface.width(),
                        bottom: renderer.surface.height(),
                    },
                };
                renderer.surface.fill(0);
                renderer.backdrop_mask(&mask, &layers);
                renderer.shell(&frame, top);
                let reference = renderer.surface.clone();
                layers.clip = renderer.media_clip(&frame, top);
                renderer.surface.fill(0);
                renderer.backdrop_mask(&mask, &layers);
                renderer.shell(&frame, top);
                assert!(
                    renderer.surface == reference,
                    "dpi={dpi}, elapsed={elapsed}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn media_title_aligns_the_atlas_baseline_to_the_device_grid() {
        for (top, scale, baseline) in [
            (28.735, 1.0, 42.0),
            (29.235, 1.0, 43.0),
            (44.735, 1.25, 73.0),
            (44.735, 1.5, 87.0),
        ] {
            let placed = media_title_top(top, scale);
            assert!(((placed + 13.25) * scale - baseline).abs() < 1e-9);
        }
    }

    #[test]
    fn group_shadow_casts_below_opaque_ink_without_darkening_it() -> super::super::Result<()> {
        let mut layer = RgbaImage::new(40, 40);
        for row in 16..24 {
            for col in 16..24 {
                layer.put_pixel(col, row, Rgba([255; 4]));
            }
        }
        let clip = Clip {
            left: 0,
            top: 0,
            right: 40,
            bottom: 40,
        };
        let mut shadow = ContentShadow::default();
        shadow.capture(&layer, clip, 1.0)?;
        let mut backdrop = RgbaImage::from_pixel(40, 40, Rgba([120, 150, 210, 255]));
        shadow.compose(&mut backdrop, clip, (1.0, 1.0));
        assert_eq!(backdrop.get_pixel(19, 19).0, [255; 4]);
        assert_eq!(backdrop.get_pixel(0, 0).0, [120, 150, 210, 255]);
        assert!(backdrop.get_pixel(19, 24)[0] < backdrop.get_pixel(19, 15)[0]);
        assert_eq!(backdrop.get_pixel(19, 24)[3], 255);
        Ok(())
    }

    #[test]
    fn shadow_reuses_coverage_across_background_and_color_changes() -> super::super::Result<()> {
        let mut layer = RgbaImage::new(54, 35);
        let clip = Clip {
            left: 5,
            top: 2,
            right: 45,
            bottom: 32,
        };
        let mut shadow = ContentShadow::default();
        for x in 16..26 {
            for y in 11..21 {
                layer.put_pixel(x, y, Rgba([160, 0, 0, 0]));
            }
        }
        shadow.capture(&layer, clip, 1.0)?;
        let mask = shadow.blurred.clone();
        assert!(mask.iter().any(|&v| v > 0));
        // Scratch is only populated by the filter. A cache hit needs no filter passes.
        shadow.scratch.clear();
        layer.put_pixel(0, 0, Rgba([255; 4]));
        layer.put_pixel(20, 16, Rgba([0, 160, 0, 160]));
        shadow.capture(&layer, clip, 1.0)?;
        assert!(shadow.scratch.is_empty());
        assert_eq!(shadow.blurred, mask);
        let mut backdrop = RgbaImage::from_pixel(54, 35, Rgba([30, 60, 90, 255]));
        shadow.compose(&mut backdrop, clip, (1.0, 1.0));
        assert!(backdrop.get_pixel(20, 16)[1] >= 160);
        layer.put_pixel(20, 16, Rgba([0; 4]));
        shadow.capture(&layer, clip, 1.0)?;
        assert_ne!(shadow.blurred, mask);
        Ok(())
    }

    #[test]
    fn shadow_invalidates_on_scale_shape_and_filter_error() -> super::super::Result<()> {
        let layer = RgbaImage::from_fn(40, 40, |x, y| {
            Rgba([0, 0, 0, if x < 6 && y < 6 { 255 } else { 0 }])
        });
        let wide = Clip {
            left: 0,
            top: 0,
            right: 40,
            bottom: 20,
        };
        let tall = Clip {
            right: 20,
            bottom: 40,
            ..wide
        };
        let mut shadow = ContentShadow::default();
        for (clip, scale) in [(wide, 1.0), (wide, 1.5), (tall, 1.5)] {
            shadow.capture(&layer, clip, scale)?;
            let mut fresh = ContentShadow::default();
            fresh.capture(&layer, clip, scale)?;
            assert_eq!(shadow.blurred, fresh.blurred);
        }
        assert!(shadow.capture(&layer, Clip::default(), 1.5).is_err());
        shadow.capture(&layer, tall, 1.5)?;
        assert_eq!(shadow.blurred.len(), 800);
        assert!(shadow.blurred[0] > 0);
        Ok(())
    }

    #[test]
    fn glass_artwork_rim_is_translucent_and_scales_with_the_cover() -> super::super::Result<()> {
        let mut renderer = Renderer::new(96, false)?;
        renderer.surface.fill(0);
        renderer.thumbnail_rim((80.0, 80.0), 1.0, 1.0);
        assert_eq!(renderer.surface.get_pixel(80, 29)[3], 19);
        assert_eq!(renderer.surface.get_pixel(80, 30)[3], 0);
        assert_eq!(renderer.surface.get_pixel(29, 29)[3], 0);
        // Both axes are inside the straight edges, but the arc still crosses this pixel.
        assert!(renderer.surface.get_pixel(33, 33)[3] > 0);
        renderer.thumbnail_rim((80.0, 80.0), 0.5, 0.5);
        assert!(renderer.surface.get_pixel(80, 54)[3] > 0);
        assert_eq!(renderer.surface.get_pixel(80, 80)[3], 0);
        Ok(())
    }

    #[test]
    fn translucent_glass_ink_preserves_the_backdrop_and_atlas_shadow() {
        let mut background = Rgba([40, 120, 80, 160]);
        glass_ink(&mut background, [255; 3], 0.0, 0.0);
        assert_eq!(background.0, [40, 120, 80, 160]);
        glass_ink(&mut background, [255; 3], 0.25, 0.5);
        assert_eq!(background.0, [84, 124, 104, 208]);
        glass_ink(&mut background, [255; 3], 0.0, 0.5);
        assert_eq!(background.0, [42, 62, 52, 232]);
    }

    #[test]
    fn glass_progress_preserves_the_backdrop_outside_the_track() {
        let mut pixel = Rgba([50, 100, 150, 255]);
        let palette = MediaPalette::default();
        glass_progress(&mut pixel, 0.0, None, palette);
        assert_eq!(pixel.0, [50, 100, 150, 255]);
        glass_progress(&mut pixel, 1.0, None, palette);
        assert_eq!(pixel.0, [122, 154, 187, 255]);
        glass_progress(&mut pixel, 1.0, Some(1.0), palette);
        assert_eq!(pixel.0, [179, 179, 179, 255]);
    }

    #[test]
    fn optimized_rows_match_the_scalar_outline_and_glow() -> crate::Result<()> {
        for island in [false, true] {
            let mut view = MainView::new(crate::Layout {
                island,
                widget: true,
            })?;
            let mut renderer = Renderer::new(120, island)?;
            let top = if island { 8.0 } else { 0.0 };
            view.toggle(0.0);
            for elapsed in [0., 18., 75., 185., 360., 600.] {
                let frame = view.frame(elapsed);
                // Direct surface mutation invalidates cached dirty bounds before shell() runs.
                renderer.last_bounds = None;
                for (i, pixel) in renderer.surface.pixels_mut().enumerate() {
                    *pixel = if i % 247 < 100 {
                        Rgba([26, 26, 26, 0])
                    } else if i % 13 == 0 {
                        Rgba([15, 88, 250, 0])
                    } else {
                        Rgba([0; 4])
                    };
                }
                let mut expected = renderer.surface.clone();
                renderer.shell(&frame, top);
                for (col, row, pixel) in expected.enumerate_pixels_mut() {
                    let x = (f64::from(col) + 0.5 - f64::from(WIDTH) * renderer.scale / 2.0)
                        / renderer.scale;
                    let y = (f64::from(row) + 0.5) / renderer.scale - top;
                    let side = x.abs() - frame.width / 2.0;
                    if side >= 31.0 || y >= frame.height + 24.0 {
                        *pixel = Rgba([0; 4]);
                        continue;
                    }
                    let coverage = |y| {
                        let ear = if island { 0.0 } else { ear_width(y) };
                        (0.5 - distance(side - ear, y, &frame, f64::from(island)) * renderer.scale)
                            .clamp(0.0, 1.0)
                    };
                    let face = coverage(y);
                    let backing = coverage(y + 0.5);
                    let mut alpha = face;
                    if face < 1.0 {
                        let shadow = ShadowRow::new(y, &frame, f64::from(island));
                        alpha += (1.0 - face) * (backing + (1.0 - backing) * shadow.opacity(side));
                    }
                    composite(pixel, face, alpha, hover_glow(&frame, x, y));
                }
                for (x, y, actual) in renderer.surface.enumerate_pixels() {
                    assert_eq!(
                        actual,
                        expected.get_pixel(x, y),
                        "at {x}/{y} t={elapsed} island={island}"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn aligned_glyphs_match_scalar_sampling_with_fractional_offsets() -> crate::Result<()> {
        for dpi in [96, 120, 144] {
            let mut renderer = Renderer::new(dpi, false)?;
            let glyphs = main_atlas()?;
            for k in 0..8 {
                let x = 120.0 + f64::from(k) / 7.0;
                let y = if k == 0 { 4.0 } else { x };
                for tile in [
                    Tile::icon(4),
                    Tile::label(0),
                    Tile::date(18, 0.94),
                    Tile::month(12, 1.0),
                ] {
                    renderer.surface.fill(0);
                    renderer.rotated_tile((glyphs, tile), (x, y), 0.91);
                    let reference = renderer.surface.clone();
                    renderer.surface.fill(0);
                    renderer.aligned_tile((glyphs, tile), (x, y), 0.91);
                    assert!(renderer.surface == reference, "dpi={dpi}, offset={k}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn interpolated_shadow_error_is_below_one_alpha_level() {
        for i in -24000..=20000 {
            let edge = f64::from(i) / 1000.0;
            assert!((super::shadow_alpha(edge) - super::band_alpha(edge)).abs() < 1.0 / 255.0);
        }
    }

    fn peak_rgb(
        surface: &RgbaImage,
        xs: std::ops::Range<u32>,
        ys: std::ops::Range<u32>,
    ) -> [u8; 3] {
        let mut best = [0u8; 3];
        for y in ys {
            for x in xs.clone() {
                let p = surface.get_pixel(x, y);
                if p[0] > best[0] {
                    best = [p[0], p[1], p[2]];
                }
            }
        }
        best
    }

    fn crimson_view() -> crate::Result<MainView> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings.enable_blur_effects = true;
        view.settings.enable_subject_blur = true;
        view.settings.show_media_art_background = true;
        view.settings.media_blur_brightness_boost = 2.0;
        view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
            track: "Một Cái Ôm".into(),
            artist: "MCK".into(),
            is_playing: true,
            position_ticks: 46 * TICKS_PER_SECOND,
            duration_ticks: 202 * TICKS_PER_SECOND,
            ..Default::default()
        });
        view.playback
            .artwork
            .load_with_backdrop(crate::artwork::dark_crimson_cover(), 0.0)?;
        Ok(view)
    }

    #[test]
    fn crimson_cover_tints_expanded_media_and_glows_dark_backdrop() -> crate::Result<()> {
        let mut view = crimson_view()?;
        view.toggle(0.0);
        view.frame(1100.0);
        let frame = view.frame(1700.0);
        let mut ui = Renderer::new(96, false)?;
        ui.configure(&view.settings);
        ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
        let bg = peak_rgb(&ui.surface, 368..373, 60..90);
        assert!(bg[0] >= 18 && bg[0] > bg[1].saturating_mul(2));
        view.settings.show_media_art_background = false;
        ui.configure(&view.settings);
        ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
        let bar = peak_rgb(&ui.surface, 376..410, 84..88);
        let time = peak_rgb(&ui.surface, 374..410, 98..112);
        let title = peak_rgb(&ui.surface, 374..480, 30..46);
        let play = peak_rgb(&ui.surface, 456..471, 115..129);
        assert!(bar[0] >= 140 && bar[0] > bar[1].saturating_mul(2));
        assert!(time[0] >= 140 && time[0] > time[1].saturating_mul(2));
        assert!(title[0] > title[1] && play[0] > play[1]);
        Ok(())
    }

    #[test]
    fn crimson_cover_tints_compact_visualizer_and_receive_stays_neutral() -> crate::Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        let song = vnotch_rust::sys::m10::MediaSnapshot {
            track: "Một Cái Ôm".into(),
            is_playing: true,
            ..Default::default()
        };
        view.playback.update(song.clone());
        view.music.update(&song, 0.0);
        view.music.bars.heights = [0.85; 5];
        view.music.bars.opacity = 1.0;
        let cover = crate::artwork::dark_crimson_cover();
        view.playback.artwork.receive(0, Some(cover.clone()), 0.0);
        let mut ui = Renderer::new(96, false)?;
        let frame = view.frame(1000.0);
        ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
        let neutral = peak_rgb(&ui.surface, 580..605, 6..24);
        assert!(neutral[0] > 100 && neutral[0] == neutral[1] && neutral[1] == neutral[2]);
        view.playback.artwork.receive(0, None, 1000.0);
        view.playback.artwork.load_with_backdrop(cover, 1000.0)?;
        view.frame(1000.0);
        let tinted_frame = view.frame(1600.0);
        ui.draw(&tinted_frame, &SYSTEMTIME::default(), &view)?;
        let tinted = peak_rgb(&ui.surface, 580..605, 6..24);
        assert!(tinted[0] >= 120 && tinted[0] > tinted[1].saturating_mul(2));
        Ok(())
    }

    #[test]
    fn seek_hover_blurs_transport_icons_only_when_blur_effects_enabled() -> crate::Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
            track: "Sample".into(),
            is_playing: true,
            is_seek_enabled: true,
            duration_ticks: 100 * TICKS_PER_SECOND,
            ..Default::default()
        });
        view.toggle(0.0);
        view.frame(900.0);
        view.playback.hover(Some((200.0, 85.0)), 900.0, false);
        let frame = view.frame(1200.0);
        assert!(frame.transport.seek_hover > 0.5);
        let mut ui = Renderer::new(96, false)?;
        view.settings.enable_blur_effects = false;
        ui.configure(&view.settings);
        ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
        let sharp = ui.surface.clone();
        view.settings.enable_blur_effects = true;
        ui.configure(&view.settings);
        ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
        assert!(ui.surface != sharp);
        let sharp_peak = peak_rgb(&sharp, 455..472, 114..130)[0];
        let blur_peak = peak_rgb(&ui.surface, 455..472, 114..130)[0];
        assert!(blur_peak < sharp_peak);
        assert_eq!(ui.surface.get_pixel(390, 38), sharp.get_pixel(390, 38));
        Ok(())
    }

    #[test]
    fn outgoing_thumbnail_blur_applies_only_with_backdrop_and_setting() -> crate::Result<()> {
        let checker = RgbaImage::from_fn(64, 64, |x, y| {
            if (x / 4 + y / 4) % 2 == 0 {
                Rgba([240, 40, 40, 255])
            } else {
                Rgba([10, 10, 10, 255])
            }
        });
        let next = RgbaImage::from_pixel(64, 64, Rgba([20, 40, 220, 255]));
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings.show_media_art_background = false;
        view.toggle(0.0);
        view.frame(800.0);
        view.playback.artwork.load_with_backdrop(checker, 800.0)?;
        view.playback.artwork.start_pending_out_blur(900.0, false);
        view.playback.artwork.load_with_backdrop(next, 1000.0)?;
        let frame = view.frame(1180.0);
        let mut ui = Renderer::new(96, false)?;
        view.settings.enable_blur_effects = false;
        ui.configure(&view.settings);
        ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
        let sharp = ui.surface.clone();
        view.settings.enable_blur_effects = true;
        ui.configure(&view.settings);
        ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
        assert!(ui.surface != sharp);
        Ok(())
    }

    #[test]
    fn compact_volume_morph_blurs_cover_only_when_enabled() -> crate::Result<()> {
        let checker = RgbaImage::from_fn(64, 64, |x, y| {
            if (x / 4 + y / 4) % 2 == 0 {
                Rgba([240, 60, 60, 255])
            } else {
                Rgba([10, 10, 10, 255])
            }
        });
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.playback.artwork.load_with_backdrop(checker, 0.0)?;
        let mut frame = view.frame(1000.0);
        frame.music = Some(crate::compact_music::Pose {
            alpha: 0.5,
            cover_alpha: 0.5,
            cover_scale: 0.9,
            axes: (1.0, 1.0),
            hide_cover: false,
        });
        frame.volume = Some(crate::volume::Pose {
            level: 0.5,
            alpha: 0.5,
            ..crate::volume::Pose::default()
        });
        let mut ui = Renderer::new(96, false)?;
        view.settings.enable_blur_effects = false;
        ui.configure(&view.settings);
        ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
        let sharp = ui.surface.clone();
        view.settings.enable_blur_effects = true;
        ui.configure(&view.settings);
        ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
        assert!(ui.surface != sharp);
        Ok(())
    }

    fn mck_120_dpi_view() -> crate::Result<MainView> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        let mut data = view.settings.clone_clean();
        data.notch_style = "default".into();
        data.enable_dynamic_island_mode = false;
        data.enable_blur_effects = true;
        data.show_media_art_background = true;
        data.enable_subject_blur = true;
        data.media_blur_brightness_boost = 2.0;
        data.expanded_widget = "clock".into();
        data.visible_nav_tabs = "Media,Secondary,Timer,AudioMixer,Camera,AiUsage".into();
        view.load_settings(&data);
        view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
            track: "Một Cái Ôm - MCK".into(),
            artist: "MCK // Nger".into(),
            is_playing: true,
            is_seek_enabled: true,
            position_ticks: 46 * TICKS_PER_SECOND,
            duration_ticks: 202 * TICKS_PER_SECOND,
            ..Default::default()
        });
        view.playback
            .artwork
            .load_with_backdrop(crate::artwork::dark_crimson_cover(), 0.0)?;
        Ok(view)
    }

    fn maybe_save_mck_proof(
        rest: &RgbaImage,
        hovered: &RgbaImage,
        summary: &str,
    ) -> crate::Result<()> {
        let Ok(dir) = std::env::var("VNOTCH_SAVE_MEDIA_PROOF_DIR") else {
            return Ok(());
        };
        let root = std::path::Path::new(&dir);
        rest.save(root.join("media_color_blur_verified.png"))?;
        hovered.save(root.join("media_seek_hover_blur_verified.png"))?;
        std::fs::write(root.join("media_proof_metrics.txt"), summary)?;
        Ok(())
    }

    fn verify_mck_proof_pixels(
        rest: &RgbaImage,
        hovered: &RgbaImage,
        hovered_sharp: &RgbaImage,
        palette: MediaPalette,
    ) -> String {
        assert_eq!(rest.get_pixel(312, 2)[3], 255);
        assert_eq!(rest.get_pixel(917, 2)[3], 255);
        for slot in 0..6u32 {
            let cx = 346 + slot * 32;
            assert!(peak_rgb(rest, (cx - 10)..(cx + 12), 10..26)[0] > 80);
        }
        let bar = peak_rgb(rest, 470..512, 105..110);
        let t0 = peak_rgb(rest, 468..505, 123..139);
        let t1 = peak_rgb(rest, 655..691, 123..139);
        let title = peak_rgb(rest, 468..685, 37..56);
        let glow = peak_rgb(rest, 460..466, 75..112);
        let rest_ctl = peak_rgb(rest, 568..590, 142..163);
        let hover_sharp = peak_rgb(hovered_sharp, 568..590, 142..163);
        let hover_blur = peak_rgb(hovered, 568..590, 142..163);
        assert!(bar[0] > bar[1].saturating_add(40) && bar[0] > bar[2].saturating_add(40));
        assert!(t0[0] > t0[2].saturating_add(25) && t1[0] > t1[2].saturating_add(25));
        assert!(title[0] > title[1] && rest_ctl[0] > rest_ctl[1]);
        assert!(glow[0] >= 18 && glow[0] > glow[2].saturating_add(8));
        assert!(hover_blur[0] < hover_sharp[0] && hovered != hovered_sharp);
        format!(
            "ears=({},{}) bar={bar:?} t0={t0:?} t1={t1:?} title={title:?} glow={glow:?} rest_ctl={rest_ctl:?} hover_sharp={hover_sharp:?} hover_blur={hover_blur:?} palette={palette:?}\n",
            rest.get_pixel(312, 2)[3],
            rest.get_pixel(917, 2)[3],
        )
    }

    #[test]
    fn mck_120_dpi_media_color_blur_and_seek_hover_proof() -> crate::Result<()> {
        let mut view = mck_120_dpi_view()?;
        view.toggle(0.0);
        view.frame(1100.0);
        let mut frame = view.frame(1700.0);
        let time = SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDay: 24,
            wHour: 10,
            wMinute: 10,
            wSecond: 30,
            ..Default::default()
        };
        let mut ui = Renderer::new(120, false)?;
        ui.configure(&view.settings);
        ui.draw(&frame, &time, &view)?;
        let rest = ui.surface.clone();
        frame.transport.seek_hover = 1.0;
        ui.configure(&view.settings);
        ui.draw(&frame, &time, &view)?;
        let hovered = ui.surface.clone();
        view.settings.enable_blur_effects = false;
        ui.configure(&view.settings);
        ui.draw(&frame, &time, &view)?;
        let summary =
            verify_mck_proof_pixels(&rest, &hovered, &ui.surface, frame.transport.palette);
        maybe_save_mck_proof(&rest, &hovered, &summary)
    }

    #[test]
    fn battery_glyph_scales_around_center_and_pip_and_day_text_render() -> crate::Result<()> {
        let mut ui = Renderer::new(96, false)?;
        let pose = crate::battery::Pose {
            fill: 0.75,
            label: Some(75),
            ..Default::default()
        };
        ui.surface.fill(0);
        ui.battery_glyph(pose, (200.0, 40.0), (1.0, 1.0))?;
        let normal = ui.surface.clone();
        ui.surface.fill(0);
        ui.battery_glyph(pose, (200.0, 40.0), (1.0, 1.10))?;
        assert_ne!(ui.surface, normal);
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings.expanded_widget = "digitalclock".into();
        view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
            track: "Video".into(),
            is_playing: true,
            is_picture_in_picture: true,
            ..Default::default()
        });
        view.toggle(0.0);
        let frame = view.frame(1000.0);
        assert!(frame.pip_alpha > 0.99);
        let time = SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDay: 24,
            ..Default::default()
        };
        ui.configure(&view.settings);
        ui.draw(&frame, &time, &view)?;
        assert!(ui.surface.pixels().any(|p| p[0] > 180));
        Ok(())
    }

    fn rect_peak_luma(img: &RgbaImage, [x0, y0, x1, y1]: [u32; 4]) -> u8 {
        (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| img.get_pixel(x, y)[0]))
            .max()
            .unwrap_or(0)
    }

    #[test]
    fn ethernet_header_cells_preserve_aspect_ratio_and_full_alpha() -> crate::Result<()> {
        let header = network_header_icons()?;
        for cell in [1_u32, 2_u32] {
            let (mut min_x, mut max_x, mut min_y, mut max_y, mut max_a) = (80, 0, 80, 0, 0_u8);
            for y in 0..80 {
                for x in 0..80 {
                    let a = header.get_pixel(cell * 80 + x, y)[0];
                    if a > 0 {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                        max_a = max_a.max(a);
                    }
                }
            }
            assert!(
                max_x - min_x > max_y - min_y,
                "ethernet cell {cell} must stay wider than tall"
            );
            assert_eq!(max_a, 255);
        }
        Ok(())
    }

    #[test]
    fn control_center_status_and_settings_icons_render_full_bright_at_rest() -> crate::Result<()> {
        let mut ui = Renderer::new(96, false)?;
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        let mut frame = view.frame(1000.0);
        frame.controls.hover = [0.0; 5];
        frame.network_icon = Some(2);
        frame.battery = crate::battery::Pose {
            fill: 1.0,
            ..Default::default()
        };
        let right = f64::from(WIDTH) * 0.5 + frame.width * 0.5;
        ui.surface.fill(0);
        ui.status(&frame, 8.0, right)?;
        ui.settings(&frame, 8.0, (right, frame.width));
        for id in 0..5 {
            let offset = frame.battery.offset(&ui.controls, id).unwrap_or(0.0);
            let cx = vnotch_core::platform::round_to_i32_ties_even(right - offset).cast_unsigned();
            let peak = rect_peak_luma(&ui.surface, [cx - 12, 10, cx + 12, 34]);
            assert!(peak >= 250, "control center icon {id} peak {peak} < 250");
        }
        Ok(())
    }

    #[test]
    fn tray_interior_fast_path_matches_full_redraw_pixel_for_pixel() -> crate::Result<()> {
        for island in [false, true] {
            let mut view = MainView::new(crate::Layout {
                island,
                widget: true,
            })?;
            view.toggle(0.0);
            view.navigate(NotchView::Secondary, 1000.0);
            view.tray.data = crate::compare::sample_cards();
            view.tray.width = 624.0;
            view.tray.settle_motion();
            let frame1 = view.frame(2000.0);
            let mut fast = Renderer::new(120, island)?;
            let time = SYSTEMTIME::default();
            fast.draw(&frame1, &time, &view)?;
            assert!(fast.tray_shell.is_some());
            view.tray.scroll_clamped((140.0, 90.0), 624.0, 2000.0);
            view.tray.step(2016.0, 624.0);
            let frame2 = view.frame(2016.0);
            fast.draw(&frame2, &time, &view)?;
            let mut reference = Renderer::new(120, island)?;
            reference.draw(&frame2, &time, &view)?;
            if fast.surface != reference.surface {
                let first = fast
                    .surface
                    .enumerate_pixels()
                    .find(|&(x, y, p)| p != reference.surface.get_pixel(x, y))
                    .map(|(x, y, p)| (x, y, p.0, reference.surface.get_pixel(x, y).0));
                panic!("tray fast-path mismatch (island={island}): {first:?}");
            }
            assert!(fast.dirty.bottom < reference.dirty.bottom);
        }
        Ok(())
    }

    #[test]
    fn widgets_animating_tracks_usage_view_entrance_number_flow_and_hide() -> crate::Result<()> {
        let mut renderer = Renderer::new(96, false)?;
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings.enable_ai_usage_monitoring = false;
        view.settings.ai_usage_motion_intensity = 100;
        view.navigate(NotchView::AiUsage, 1000.0);

        let frame = view.frame(1620.0);
        assert!(!view.running());
        renderer.configure(&view.settings);
        renderer.draw(&frame, &Default::default(), &view)?;
        assert!(renderer.widgets_animating(1620.0) && renderer.widgets_animating(1684.0));
        assert!(!renderer.widgets_animating(1685.0));

        let settled = view.frame(2000.0);
        renderer.draw(&settled, &Default::default(), &view)?;
        assert!(!renderer.widgets_animating(2000.0));

        if let Some(usage) = renderer.usage.as_mut() {
            usage.trigger_quota_flow_for_test("10%", "25%", 2100.0);
        }
        assert!(renderer.widgets_animating(2599.0) && !renderer.widgets_animating(2600.0));

        if let Some(usage) = renderer.usage.as_mut() {
            usage.trigger_quota_flow_for_test("25%", "40%", 2700.0);
        }
        view.set_reduced(true);
        view.navigate(NotchView::Compact, 2750.0);
        renderer.draw(&view.frame(2750.0), &Default::default(), &view)?;
        assert!(!renderer.widgets_animating(2750.0));
        Ok(())
    }

    #[test]
    fn calendar_applies_single_hover_scale_and_dims_greeting_caption() -> crate::Result<()> {
        let mut renderer = Renderer::new(96, false)?;
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings.expanded_widget = "calendar".into();
        view.toggle(0.0);
        let time = SYSTEMTIME {
            wYear: 2026,
            wMonth: 4,
            wDay: 7,
            ..Default::default()
        };
        let frame = view.frame(1000.0);
        renderer.configure(&view.settings);
        renderer.draw(&frame, &time, &view)?;
        let base = renderer.surface.clone();

        // Legacy frame.widget_hover must not add a second scale on top of WidgetHover.
        let mut dup = frame;
        dup.widget_hover = 1.0;
        renderer.draw(&dup, &time, &view)?;
        assert!(renderer.surface == base);

        let greeting_box = [614, 108, 714, 127];
        let rest_peak = rect_peak_luma(&base, greeting_box);
        assert!(rest_peak > 120);

        if let Some(widgets) = renderer.widgets_mut() {
            assert!(widgets.hover.set(true, "calendar", (1000.0, true)));
        }
        renderer.draw(&frame, &time, &view)?;
        let hovered_peak = rect_peak_luma(&renderer.surface, greeting_box);
        assert!(hovered_peak < rest_peak);
        assert!((f64::from(hovered_peak) - f64::from(rest_peak) * 0.85).abs() <= 3.0);
        Ok(())
    }

    fn setup_live_lyrics(view: &mut MainView) -> crate::Result<()> {
        use vnotch_core::lyrics::{LyricFormatKind, parse_lyrics};
        use vnotch_rust::sys::m10::{MediaEvent, MediaSnapshot};

        view.toggle(0.0);
        let snap = MediaSnapshot {
            track: "Track".into(),
            position_ticks: 10_000_000,
            duration_ticks: 180 * TICKS_PER_SECOND,
            ..Default::default()
        };
        view.playback.update(snap.clone());
        view.playback.lyrics.set_active_for_test(true);
        assert!(view.playback.lyrics.receive(MediaEvent::LyricsCompleted {
            job_id: 1,
            provider: "test".into(),
            lyrics: Some(parse_lyrics(
                b"[00:01.00]Hello",
                false,
                LyricFormatKind::Lrc
            )?),
        }));
        view.playback.lyrics.reconcile(
            0,
            &snap,
            crate::lyrics::Presentation {
                expanded: true,
                reduced: false,
            },
        );
        view.playback.lyrics.sample(10_000_000, 1000.0);
        view.playback.lyrics.sample(10_000_000, 1500.0);
        Ok(())
    }

    #[test]
    fn calendar_applies_single_lyrics_opacity_without_widget_hover_leak() -> crate::Result<()> {
        let mut renderer = Renderer::new(96, false)?;
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: false,
        })?;
        setup_live_lyrics(&mut view)?;
        let settled_frame = view.frame(1500.0);
        renderer.configure(&view.settings);
        renderer.draw(&settled_frame, &Default::default(), &view)?;
        let settled = renderer.surface.clone();
        let lyrics_box = [575, 40, 710, 130];
        let settled_peak = rect_peak_luma(&settled, lyrics_box);
        assert!(settled_peak > 150);

        let _ = crate::widgets::Widgets::get(&mut renderer.widgets, 96)?;
        if let Some(widgets) = renderer.widgets_mut() {
            widgets.hover.set(true, "calendar", (1500.0, true));
        }
        renderer.draw(&settled_frame, &Default::default(), &view)?;
        assert!(renderer.surface == settled);

        view.playback.lyrics.hide_at(2000.0);
        view.playback.lyrics.sample(10_000_000, 2220.0);
        let mut mid_frame = view.frame(2220.0);
        mid_frame.lyrics_blend = 0.5;
        let alpha = view.playback.lyrics.container_alpha(2220.0);
        renderer.draw(&mid_frame, &Default::default(), &view)?;
        let mid_peak = rect_peak_luma(&renderer.surface, lyrics_box);
        let expected = f64::from(settled_peak) * alpha;
        let doubled = expected * alpha;
        assert!(
            (f64::from(mid_peak) - expected).abs() <= 12.0,
            "mid_peak={mid_peak} settled_peak={settled_peak} alpha={alpha:.4} expected={expected:.2} doubled={doubled:.2}"
        );
        assert!(
            f64::from(mid_peak) > doubled + 15.0,
            "double-applied opacity: mid_peak={mid_peak} expected={expected:.2} doubled={doubled:.2}"
        );
        mid_frame.lyrics_blend = 1.0;
        renderer.draw(&mid_frame, &Default::default(), &view)?;
        assert_eq!(rect_peak_luma(&renderer.surface, lyrics_box), mid_peak);
        Ok(())
    }

    #[test]
    fn calendar_widget_opacity_ignores_duplicate_lyrics_blend_factor() -> crate::Result<()> {
        let mut renderer = Renderer::new(96, false)?;
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings.expanded_widget = "calendar".into();
        view.toggle(0.0);
        let time = SYSTEMTIME {
            wYear: 2026,
            wMonth: 4,
            wDay: 7,
            ..Default::default()
        };
        let mut frame = view.frame(1000.0);
        renderer.configure(&view.settings);
        renderer.draw(&frame, &time, &view)?;
        let expected = renderer.surface.clone();

        frame.lyrics_blend = 0.5;
        renderer.draw(&frame, &time, &view)?;
        assert!(renderer.surface == expected);
        Ok(())
    }
}

// Distances vary continuously during resize. Linear interpolation at 1/32 DIP
// keeps the Gaussian edge smooth without evaluating exp for every pixel.
#[allow(
    clippy::cast_sign_loss,
    clippy::cast_possible_truncation,
    reason = "The clamped distance maps to 0..1408"
)]
fn shadow_alpha(edge: f64) -> f64 {
    static BANDS: std::sync::LazyLock<[f64; 1409]> = std::sync::LazyLock::new(|| {
        std::array::from_fn(|index| band_alpha(f64::from(index as u16) / 32.0 - 24.0))
    });
    if edge >= 20.0 {
        return 0.0;
    }
    if edge <= -24.0 {
        return 0.6;
    }
    let pos = (edge + 24.0) * 32.0;
    let index = (pos as usize).min(BANDS.len() - 2);
    let fraction = pos - f64::from(index as u16);
    BANDS[index] + fraction * (BANDS[index + 1] - BANDS[index])
}

// Integrate horizontal Gaussian bands along the changing rounded outline.
// The opaque shadow silhouette also sits half a DIP above NotchBorder.
struct ShadowRow {
    bands: [(f64, f64); 16],
    full_opacity: f64,
    radius: f64,
    straight: bool,
    outer_edge: f64,
    count: usize,
}

struct GlassShadow<'a> {
    frame: &'a Frame,
    island_t: f64,
    power: f64,
    scale: f64,
    strength: f64,
    normalization: f64,
}

impl GlassShadow<'_> {
    #[inline]
    fn fast_coverage(&self, x: f64, y: f64) -> Option<f64> {
        let margin = 0.5 / self.scale + 1e-4;
        let (bx, by) = (self.frame.width * 0.5, self.frame.height * 0.5);
        let ax = x.abs();
        if ax >= bx + margin || y <= -margin || y >= self.frame.height + margin {
            return Some(0.0);
        }
        if self.power >= 2.0 && ax <= bx - margin && y >= margin && y <= self.frame.height - margin
        {
            let radius = self.frame.radius.min(bx.min(by));
            let r = if y < by {
                radius * self.island_t.clamp(0.0, 1.0)
            } else {
                radius
            };
            let qx = ax - (bx - r);
            let qy = (y - by).abs() - (by - r);
            if qx <= 0.0
                || qy <= 0.0
                || (r > margin && qx * qx + qy * qy <= (r - margin) * (r - margin))
            {
                return Some(1.0);
            }
        }
        None
    }

    fn composite_pixel(&self, pixel: &mut Rgba<u8>, shade: Option<&ShadowRow>, (x, y): (f64, f64)) {
        let frame = self.frame;
        let coverage = match self.fast_coverage(x, y) {
            Some(0.0) => {
                let behind = shade.map_or(0.0, |band| self.opacity(band, x));
                *pixel = Rgba([0, 0, 0, byte(255.0 * behind)]);
                return;
            }
            Some(cov) => cov,
            None => {
                let inside = crate::glass::inside(frame, self.island_t, self.power, (x, y));
                self.coverage(inside, x, y)
            }
        };
        if coverage >= 1.0 && pixel[3] == 255 && frame.glow == 0.0 {
            return;
        }
        let glow = hover_glow(frame, x, y);
        let behind = if coverage < 1.0 {
            shade.map_or(0.0, |band| self.opacity(band, x))
        } else {
            0.0
        };
        apply_glass_border_pixel(&mut pixel.0, (coverage, behind, glow));
    }

    fn composite_pair(
        &self,
        (left_px, right_px): (&mut [u8; 4], &mut [u8; 4]),
        shade: Option<&ShadowRow>,
        (x, y): (f64, f64),
    ) {
        let (cov_l, cov_r) = match self.fast_coverage(x, y) {
            Some(0.0) => {
                let a = byte(255.0 * shade.map_or(0.0, |b| self.opacity(b, x)));
                (*left_px, *right_px) = ([0, 0, 0, a], [0, 0, 0, a]);
                return;
            }
            Some(cov) => (cov, cov),
            None => {
                let d = crate::glass::inside(self.frame, self.island_t, self.power, (x, y));
                (self.coverage(d, x, y), self.coverage(d, -x, y))
            }
        };
        let glow = if self.frame.glow > 0.0 {
            hover_glow(self.frame, x, y)
        } else {
            0.0
        };
        let behind = if cov_l < 1.0 || cov_r < 1.0 {
            shade.map_or(0.0, |b| self.opacity(b, x))
        } else {
            0.0
        };
        let l_behind = if cov_l < 1.0 { behind } else { 0.0 };
        let r_behind = if cov_r < 1.0 { behind } else { 0.0 };
        apply_glass_border_pixel(left_px, (cov_l, l_behind, glow));
        apply_glass_border_pixel(right_px, (cov_r, r_behind, glow));
    }

    fn coverage(&self, inside: f64, x: f64, y: f64) -> f64 {
        let depth = inside * self.scale;
        if depth.abs() >= 0.5 {
            return (depth + 0.5).clamp(0.0, 1.0);
        }
        let radius = self.frame.radius;
        if x.abs() <= self.frame.width * 0.5 - radius {
            crate::glass::edge_coverage(depth, y < self.frame.height * 0.5)
        } else if (self.island_t <= 0.0 || y >= radius * self.island_t)
            && y <= self.frame.height - radius
        {
            crate::glass::edge_coverage(depth, x < 0.0)
        } else {
            depth + 0.5
        }
    }

    fn opacity(&self, band: &ShadowRow, x: f64) -> f64 {
        let edge = (x.abs() - self.frame.width * 0.5) * self.normalization;
        (band.opacity(edge) * self.strength / 0.6 - 1.0 / 255.0).max(0.0)
    }
}

fn shadow_row_inset(row: f64, (height, radius): (f64, f64), (top_r, ear_w): (f64, f64)) -> f64 {
    let bdy = (radius - (height - row)).max(0.0);
    let bot = radius - (radius * radius - bdy * bdy).max(0.0).sqrt();
    let top = if top_r > 0.0 {
        let tdy = (top_r - row).max(0.0);
        top_r - (top_r * top_r - tdy * tdy).max(0.0).sqrt()
    } else {
        0.0
    };
    let ear = if ear_w > 0.0 {
        ear_width(row) * ear_w
    } else {
        0.0
    };
    bot.max(top) - ear
}

impl ShadowRow {
    fn new(y: f64, frame: &Frame, island_t: f64) -> Self {
        Self::integrate(y - 3.5, (frame.height, frame.radius), island_t, true)
    }

    // DropShadowEffect has depth 4 DIP and its source sits 0.5 DIP higher.
    // Normalize the configured blur into the same Gaussian table as the plain shell.
    fn glass(y: f64, frame: &Frame, island_t: f64, normalization: f64) -> Self {
        Self::integrate(
            (y - 3.5) * normalization,
            (frame.height * normalization, frame.radius * normalization),
            island_t,
            false,
        )
    }

    fn integrate(center: f64, (height, radius): (f64, f64), island_t: f64, has_ears: bool) -> Self {
        let t = island_t.clamp(0.0, 1.0);
        let top_r = radius * t;
        let ear_w = if has_ears { 1.0 - t } else { 0.0 };
        let from = (center - 20.0).max(0.0);
        let step = (center + 20.0).min(height).max(from) - from;
        let top_corner = top_r.max(if ear_w > 0.0 { 10.0 } else { 0.0 });
        if from >= top_corner && from + step <= height - radius {
            static STRAIGHT_FULL: std::sync::LazyLock<f64> =
                std::sync::LazyLock::new(|| band_alpha(-20.0) - band_alpha(20.0));
            let full_opacity = if (from - (center - 20.0)).abs() < f64::EPSILON
                && (from + step - (center + 20.0)).abs() < f64::EPSILON
            {
                *STRAIGHT_FULL
            } else {
                band_alpha(from - center) - band_alpha(from + step - center)
            };
            return Self {
                bands: [(0.0, 0.0); 16],
                full_opacity,
                radius,
                straight: true,
                outer_edge: 20.0,
                count: 0,
            };
        }
        let step = step / 16.0;
        let bands: [(f64, f64); 16] = std::array::from_fn(|index| {
            let start = from + f64::from(u32::try_from(index).unwrap_or_default()) * step;
            let weight = (shadow_alpha(start - center) - shadow_alpha(start + step - center)) / 0.6;
            (
                shadow_row_inset(start + step * 0.5, (height, radius), (top_r, ear_w)),
                weight,
            )
        });
        Self::from_bands(bands, radius)
    }

    fn from_bands(bands: [(f64, f64); 16], radius: f64) -> Self {
        let full_opacity = bands.iter().map(|&(_, w)| 0.6 * w).sum();
        // Several adjacent Gaussian bands intersect the same straight edge.
        // Fold their weights before walking the row.
        let mut merged = [(0.0_f64, 0.0_f64); 16];
        let mut count: usize = 0;
        let mut outer_edge = 0.0_f64;
        for (inset, weight) in bands {
            if count > 0 && merged[count - 1].0.to_bits() == inset.to_bits() {
                merged[count - 1].1 += weight;
            } else {
                merged[count] = (inset, weight);
                count += 1;
                outer_edge = outer_edge.max(20.0 - inset);
            }
        }
        let straight = count == 1 && merged[0].0.abs() < f64::EPSILON;
        Self {
            bands: merged,
            count,
            outer_edge,
            full_opacity,
            radius,
            straight,
        }
    }

    fn opacity(&self, edge: f64) -> f64 {
        if edge + self.radius <= -24.0 {
            return self.full_opacity;
        }
        if self.straight {
            return self.full_opacity * shadow_alpha(edge) / 0.6;
        }
        if edge >= self.outer_edge {
            return 0.0;
        }
        self.bands
            .iter()
            .take(self.count)
            .map(|&(inset, weight)| weight * shadow_alpha(edge + inset))
            .sum()
    }
}

// Invert the y coordinate of the cubic LeftEar/RightEar in MainWindow.xaml.
fn ear_width(y: f64) -> f64 {
    if !(0.0..10.0).contains(&y) {
        return 0.0;
    }
    let mut lo = 0.0;
    let mut hi = 1.0;
    for _ in 0..14 {
        let t = f64::midpoint(lo, hi);
        if t * t * (13.2 - 3.2 * t) < y {
            lo = t;
        } else {
            hi = t;
        }
    }
    (10.0 - hi * (18.6 - hi * (4.2 + 3.4 * hi))).max(0.0)
}

#[derive(Clone, Copy)]
struct Tile {
    ink: [u8; 3],
    source_x: f64,
    source_y: f64,
    width: f64,
    height: f64,
    scale: f64,
    angle: f64,
    shadowed: bool,
    clip_x: Option<(f64, f64)>,
}

impl Tile {
    fn paint(self, pixel: &mut Rgba<u8>, coverage: f64, alpha: Option<(f64, bool)>) {
        if let Some((a, write_alpha)) = alpha {
            if write_alpha {
                glass_ink(pixel, self.ink, coverage, a);
            } else {
                blend_rgb_ink(pixel, self.ink, coverage, a);
            }
        } else {
            for (channel, color) in self.ink.into_iter().enumerate() {
                pixel[channel] = pixel[channel].max(byte(f64::from(color) * coverage));
            }
        }
    }

    fn transform(self, scale: f64, angle: f64) -> Self {
        Self {
            scale,
            angle,
            ..self
        }
    }

    fn tinted(self, ink: [u8; 3]) -> Self {
        Self { ink, ..self }
    }

    fn with_shadow(self, shadowed: bool) -> Self {
        Self { shadowed, ..self }
    }

    fn clipped_x(self, min_x: f64, max_x: f64) -> Self {
        Self {
            clip_x: Some((min_x, max_x)),
            ..self
        }
    }

    // Transparent padding in the atlas fixes each icon's alignment in WPF.
    // Preserve that origin but restrict the expensive 4x4 sampling to the ink.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Fixed atlas rectangles use integral, nonnegative texel coordinates"
    )]
    fn ink_bounds(self, atlas: &GrayImage) -> Clip {
        let mut bounds = Clip {
            left: atlas.width(),
            top: atlas.height(),
            ..Clip::default()
        };
        let x0 = (self.source_x * ATLAS_SCALE) as u32;
        let y0 = (self.source_y * ATLAS_SCALE) as u32;
        for y in y0..y0 + (self.height * ATLAS_SCALE) as u32 {
            for x in x0..x0 + (self.width * ATLAS_SCALE) as u32 {
                if atlas.get_pixel(x, y)[0] > 0 {
                    bounds.left = bounds.left.min(x);
                    bounds.top = bounds.top.min(y);
                    bounds.right = bounds.right.max(x + 1);
                    bounds.bottom = bounds.bottom.max(y + 1);
                }
            }
        }
        bounds
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Icon and label indices come from the fixed atlas grid"
    )]
    fn bounds(self, glyphs: &[Clip]) -> Option<Clip> {
        if self.source_y == 0.0 {
            glyphs.get((self.source_x / ICON) as usize).copied()
        } else if self.source_y == ICON {
            glyphs
                .get(ICON_COUNT as usize + (self.source_x / LABEL) as usize)
                .copied()
        } else {
            None
        }
    }

    fn month(month: u16, scale: f64) -> Self {
        Self {
            ink: [255; 3],
            source_x: f64::from(month - 1) * 42.0,
            source_y: 64.0,
            width: 42.0,
            height: 24.0,
            scale,
            angle: 0.0,
            shadowed: false,
            clip_x: None,
        }
    }

    fn date(day: u16, scale: f64) -> Self {
        let index = day - 1;
        Self {
            ink: ACCENT,
            source_x: f64::from(index % 16) * 24.0,
            source_y: 88.0 + f64::from(index / 16) * 20.0,
            width: 24.0,
            height: 20.0,
            scale,
            angle: 0.0,
            shadowed: false,
            clip_x: None,
        }
    }

    fn icon(index: u32) -> Self {
        Self {
            ink: [255; 3],
            source_x: f64::from(index) * ICON,
            source_y: 0.0,
            width: ICON,
            height: ICON,
            scale: 1.0,
            angle: 0.0,
            shadowed: false,
            clip_x: None,
        }
    }

    fn label(index: u32) -> Self {
        Self {
            ink: [255; 3],
            source_x: f64::from(index) * LABEL,
            source_y: ICON,
            width: LABEL,
            height: 28.0,
            scale: 1.0,
            angle: 0.0,
            shadowed: false,
            clip_x: None,
        }
    }
}

fn push_cubic(
    points: &mut Vec<(f64, f64)>,
    p0: (f64, f64),
    (p1, p2): ((f64, f64), (f64, f64)),
    p3: (f64, f64),
) {
    for step in 1..=16_u32 {
        let t = f64::from(step) / 16.0;
        let u = 1.0 - t;
        let x =
            u * u * u * p0.0 + 3.0 * u * u * t * p1.0 + 3.0 * u * t * t * p2.0 + t * t * t * p3.0;
        let y =
            u * u * u * p0.1 + 3.0 * u * u * t * p1.1 + 3.0 * u * t * t * p2.1 + t * t * t * p3.1;
        points.push((x, y));
    }
}

// Flattens WPF's PlayButtonSvgIcon (MediaPlaybackView.xaml) with Stretch="Fill" into a
// 12.8 x 12.8 DIP box centered at (17.875, 17.875) DIPs to match PauseButtonSvgIcon in slot 9.
#[allow(
    clippy::approx_constant,
    reason = "Exact SVG cubic control point from MediaPlaybackView.xaml PlayButtonSvgIcon"
)]
fn play_glyph_raw_points() -> Vec<(f64, f64)> {
    let mut raw = vec![(9.629, 44.68)];
    let curves = [
        (
            (9.629, 44.68),
            ((8.475, 45.84), (6.734, 46.19)),
            (5.222, 45.565),
        ),
        (
            (5.222, 45.565),
            ((3.709, 44.942), (2.722, 43.465)),
            (2.722, 41.83),
        ),
        (
            (2.722, 4.043),
            ((2.722, 2.406), (3.709, 0.931)),
            (5.222, 0.307),
        ),
        (
            (5.222, 0.307),
            ((6.735, -0.318), (8.475, 0.032)),
            (9.629, 1.192),
        ),
        (
            (27.491, 19.143),
            ((29.579, 21.241), (29.579, 24.631)),
            (27.491, 26.728),
        ),
    ];
    for (idx, (p0, ctrl, p3)) in curves.into_iter().enumerate() {
        if matches!(idx, 2 | 4) {
            raw.push(p0);
        }
        push_cubic(&mut raw, p0, ctrl, p3);
    }
    raw
}

fn play_glyph_polygon() -> Vec<(f64, f64)> {
    let raw = play_glyph_raw_points();
    let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
    for &(x, y) in &raw {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let (w, h) = ((max_x - min_x).max(1e-6), (max_y - min_y).max(1e-6));
    let (target_w, target_h) = (12.8 * ATLAS_SCALE, 12.8 * (45.975 / 46.0) * ATLAS_SCALE);
    let center = 17.875 * ATLAS_SCALE;
    raw.into_iter()
        .map(|(x, y)| {
            (
                center + ((x - min_x) / w - 0.5) * target_w,
                center + ((y - min_y) / h - 0.5) * target_h,
            )
        })
        .collect()
}

fn point_in_polygon((px, py): (f64, f64), poly: &[(f64, f64)]) -> bool {
    let mut inside = false;
    let mut j = poly.len().saturating_sub(1);
    for i in 0..poly.len() {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        if ((yi > py) != (yj > py)) && px < (xj - xi) * (py - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn rasterize_play_glyph(atlas: &mut GrayImage, icon_alpha: &mut GrayImage, origin_x: u32) {
    let poly = play_glyph_polygon();
    let samples = [0.125, 0.375, 0.625, 0.875];
    for y in 42..102_u32 {
        for x in 42..102_u32 {
            let mut hits = 0_u32;
            for sy in samples {
                for sx in samples {
                    if point_in_polygon((f64::from(x) + sx, f64::from(y) + sy), &poly) {
                        hits += 1;
                    }
                }
            }
            if hits > 0 {
                let cov = byte(f64::from(hits) * 255.0 / 16.0);
                atlas.put_pixel(origin_x + x, y, image::Luma([cov]));
                icon_alpha.put_pixel(origin_x + x, y, image::Luma([cov]));
            }
        }
    }
}

fn playback_shadow_region(alpha: &mut GrayImage, origin: u32, width: u32) -> super::Result<()> {
    let side = alpha.height();
    let mut shadow = Vec::with_capacity(usize::try_from(side * width)?);
    for y in 0..side {
        for x in origin..origin + width {
            shadow.push(alpha.get_pixel(x, y)[0]);
        }
    }
    blur_shadow(
        &mut shadow,
        &mut Vec::new(),
        (width, side),
        6.0 * ATLAS_SCALE,
    )?;
    let depth = vnotch_core::platform::round_to_i32_ties_even(1.2 * ATLAS_SCALE).cast_unsigned();
    for y in depth..side {
        for x in 0..width {
            let mask = f64::from(shadow[((y - depth) * width + x) as usize]);
            let value = &mut alpha.get_pixel_mut(origin + x, y)[0];
            *value = byte(f64::from(*value) + f64::from(255 - *value) * mask * (0.55 / 255.0));
        }
    }
    Ok(())
}

// The transport buttons are exported separately, so their parent's DropShadowEffect
// must be added to the alpha mask before the icons are scaled and faded.
fn playback_shadow(alpha: &mut GrayImage) -> super::Result<()> {
    let side = alpha.height();
    playback_shadow_region(alpha, 8 * side, 3 * side)?;
    playback_shadow_region(alpha, PLAY_ICON * side, side)
}

impl Renderer {
    fn load_glyphs() -> super::Result<(GrayImage, GrayImage, Vec<Clip>)> {
        let rgba = image::load_from_memory(include_bytes!("icons.png"))?.into_rgba8();
        let height =
            vnotch_core::platform::round_to_i32_ties_even(ICON * ATLAS_SCALE).cast_unsigned();
        let full_w = rgba.width() + height;
        // All atlas resources are monochrome. Store only the premultiplied ink mask,
        // plus WPF's PlayButtonSvgIcon rasterized into slot 15.
        let mut atlas = GrayImage::new(full_w, rgba.height());
        for y in 0..rgba.height() {
            for x in 0..rgba.width() {
                let pixel = rgba.get_pixel(x, y);
                let luma = byte(f64::from(pixel[0]) * f64::from(pixel[3]) / 255.0);
                atlas.put_pixel(x, y, image::Luma([luma]));
            }
        }
        // Only the icon row contains the nav/transport buttons' DropShadowEffect.
        let mut icon_alpha = GrayImage::new(full_w, height);
        for y in 0..height {
            for x in 0..rgba.width() {
                icon_alpha.put_pixel(x, y, image::Luma([rgba.get_pixel(x, y)[3]]));
            }
        }
        rasterize_play_glyph(&mut atlas, &mut icon_alpha, PLAY_ICON * height);
        playback_shadow(&mut icon_alpha)?;
        let glyph_bounds = (0..ICON_COUNT)
            .map(Tile::icon)
            .chain((0..3).map(Tile::label))
            .map(|tile| tile.ink_bounds(&atlas))
            .collect();
        Ok((atlas, icon_alpha, glyph_bounds))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Initialize the renderer and its lazy resources together"
    )]
    pub fn new(dpi: u32, island: bool) -> super::Result<Self> {
        Ok(Self {
            content_shadow: ContentShadow::default(),
            glass: None,
            liquid_glass: false,
            glass_style: (3.0, 20.0, 0.0),
            glass_revision: 0,
            last_glass_align: None,
            previous: None,
            blur_scratch: Vec::new(),
            panel_scratch: RgbaImage::new(0, 0),
            panel_scratch_dirty: None,
            patch_scratch: RgbaImage::new(0, 0),
            mask_scratch: Vec::new(),
            scaled_columns: Vec::new(),
            greeting_text: None,
            copied_text: None,
            blurred_covers: [None, None],
            pin_shape: [Vec::new()],
            dial: Dial::default(),
            text_strip: TextStrip::default(),
            privacy_base: None,
            tray_shell: None,
            pending_tray_backdrop: GlassPatch::default(),
            content_pass: ContentPass::Direct,
            spectrum: None,
            battery: None,
            controls: super::settings_editor::control_offsets(
                &vnotch_core::settings::NotchSettings::default(),
            ),
            locale: vnotch_core::i18n::LocaleService::new(&[]),
            fill: [0; 3],
            active_fill: [0; 3],
            border: None,
            enable_shadow: true,
            last_bounds: None,
            active_clip: None,
            dirty: Clip::default(),
            sample_columns: Vec::new(),
            artwork_columns: Vec::new(),
            clock: ClockFace::new(92.0, true)?,
            month_offset: 0.0,
            month_width: 27.0,
            timer: None,
            camera: None,
            usage: None,
            mixer: None,
            tray: None,
            widgets: None,
            notice: None,
            quota: None,
            device_panel: None,
            charge_panel: None,
            media_font: None,
            lyrics: None,
            copied_font: None,
            compact_title_font: None,
            volume: None,
            dpi,
            surface: RgbaImage::new(WIDTH * dpi / 96, HEIGHT * dpi / 96),
            scale: f64::from(dpi) / 96.0,
            island,
        })
    }

    fn glass_enabled(&self) -> bool {
        self.liquid_glass || self.glass.is_some()
    }

    pub fn set_glass(&mut self, plate: Option<crate::glass::Plate>) {
        if self.glass.is_none() && plate.is_none() {
            return;
        }
        if plate.is_none() {
            self.content_shadow = ContentShadow::default();
        }
        self.glass = plate;
        self.glass_revision = self.glass_revision.wrapping_add(1);
        self.last_glass_align = None;
        self.previous = None;
        self.privacy_base = None;
        self.tray_shell = None;
        self.spectrum = None;
    }

    pub fn align_glass(&mut self, request: &crate::glass::worker::Request) {
        if let Some(plate) = &mut self.glass {
            plate.align(request);
            let next = (request.plan, request_glass_lighting(request));
            if self.last_glass_align.as_ref() != Some(&next) {
                self.last_glass_align = Some(next);
                self.glass_revision = self.glass_revision.wrapping_add(1);
                self.privacy_base = None;
            }
        }
    }

    pub fn configure(&mut self, data: &vnotch_core::settings::NotchSettings) {
        use super::settings_editor::{color, control_offsets};
        self.liquid_glass = data.notch_style.eq_ignore_ascii_case("liquidglass");
        self.glass_style = (
            data.liquid_glass.power_factor,
            f64::from(data.liquid_glass.shadow_spread.clamp(0, 60)),
            0.0,
        );
        if !self.liquid_glass {
            self.set_glass(None);
        }
        self.glass_revision = self.glass_revision.wrapping_add(1);
        self.last_glass_align = None;
        self.previous = None;
        if self.last_bounds.is_some_and(|old| {
            old.right > self.surface.width() || old.bottom > self.surface.height()
        }) {
            self.last_bounds = None;
        }
        self.privacy_base = None;
        self.tray_shell = None;
        self.spectrum = None;
        if let Some(tray) = &mut self.tray {
            tray.invalidate_theme();
        }
        self.island = data.enable_dynamic_island_mode;
        self.controls = control_offsets(data);
        self.enable_shadow = data.enable_shadow;
        let appearance = data.notch_appearance();
        self.fill = color(&appearance.fill).unwrap_or_default();
        self.active_fill = color(&appearance.active_fill).unwrap_or_default();
        self.border = color(&appearance.border).filter(|_| data.enable_notch_border);
        if self.locale.current_language() != data.language {
            self.locale.set_language(&data.language);
            self.clear_localized_views();
        }
    }

    fn clear_localized_views(&mut self) {
        self.greeting_text = None;
        self.copied_text = None;
        self.lyrics = None;
        self.device_panel = None;
        self.charge_panel = None;
        self.timer = None;
        self.tray = None;
        self.camera = None;
        self.usage = None;
        self.mixer = None;
    }

    fn trim_idle_scratch(&mut self, view: &MainView) {
        let music_active = view.playback.active() || view.music.active() || view.preview_music;
        let col_limit = if music_active { 128 } else { 0 };
        if self.panel_scratch.as_raw().capacity() > 0 {
            self.panel_scratch = RgbaImage::new(0, 0);
            self.panel_scratch_dirty = None;
        }
        if self.patch_scratch.as_raw().capacity() > 0 {
            self.patch_scratch = RgbaImage::new(0, 0);
        }
        if self.blur_scratch.capacity() > 0 {
            self.blur_scratch = Vec::new();
        }
        if self.mask_scratch.capacity() > 0 {
            self.mask_scratch = Vec::new();
        }
        if self.sample_columns.capacity() > col_limit {
            self.sample_columns = Vec::new();
        }
        if self.artwork_columns.capacity() > col_limit {
            self.artwork_columns = Vec::new();
        }
        if self.scaled_columns.capacity() > 0 {
            self.scaled_columns = Vec::new();
        }
        self.trim_idle_caches(music_active);
    }

    fn trim_idle_caches(&mut self, music_active: bool) {
        if self.dial.raw.capacity() > 0
            || self.dial.shaded.capacity() > 0
            || self.dial.backdrop.pixels.capacity() > 0
        {
            self.dial = Dial::default();
        }
        if self.text_strip.raw.capacity() > 0 || self.text_strip.backdrop.pixels.capacity() > 0 {
            self.text_strip = TextStrip::default();
        }
        if self.pending_tray_backdrop.pixels.capacity() > 0 {
            self.pending_tray_backdrop = GlassPatch::default();
        }
        let keep_shadow = self.glass_enabled() && (music_active || self.spectrum.is_some());
        if !keep_shadow && self.content_shadow.ink.capacity() > 0 {
            self.content_shadow = ContentShadow::default();
        }
        if let Some(font) = &mut self.media_font {
            font.trim_idle();
        }
        if let Some(font) = &mut self.copied_font {
            font.trim_idle();
        }
        if let Some((_, font)) = &mut self.compact_title_font {
            font.trim_idle();
        }
    }

    /// Drops off-screen page renderers, inactive transient overlays, and scratch
    /// buffers once the notch settles back into compact mode.
    pub fn trim_settled_compact(&mut self, view: &MainView) {
        if view.target() != NotchView::Compact || view.running() || view.completing() {
            return;
        }
        self.timer = None;
        self.camera = None;
        self.usage = None;
        self.mixer = None;
        self.tray = None;
        self.tray_shell = None;
        self.lyrics = None;
        if !view.volume.dragging() && view.volume.active_ticks().is_none() {
            self.volume = None;
        }
        if !view.privacy.animating() {
            self.privacy_base = None;
        }
        if view.notification.is_none() {
            self.notice = None;
            self.quota = None;
        }
        if view.device.is_none() {
            self.device_panel = None;
            self.charge_panel = None;
        }
        if !view.playback.active() {
            self.blurred_covers = [None, None];
        }
        self.trim_idle_scratch(view);
    }

    fn sync_device_panel(&mut self, view: &MainView) -> super::Result<()> {
        use crate::device_notice::Content;
        match view.device.as_ref().map(|d| &d.content) {
            Some(Content::Charging(charge)) => {
                self.device_panel = None;
                if self.charge_panel.is_none() {
                    self.prepare_charge_panel(charge)?;
                }
            }
            Some(Content::Bluetooth(connection)) => {
                self.charge_panel = None;
                if self.device_panel.is_none() {
                    self.prepare_device_panel(connection)?;
                }
            }
            None => {
                self.device_panel = None;
                self.charge_panel = None;
            }
        }
        Ok(())
    }

    pub fn draw_greeting(&mut self, frame: &Frame, startup: &crate::greeting::Startup, now: f64) {
        self.previous = None;
        self.spectrum = None;
        self.privacy_base = None;
        self.tray_shell = None;
        self.clear_previous_shell();
        let top = if self.island { 8.0 } else { 0.0 };
        self.paint_glass_backdrop(frame, top);
        self.shell(frame, top);
        let center = f64::from(WIDTH) / 2.0;
        let clip = self.clip(center - frame.width / 2.0, top, (frame.width, frame.height));
        let mut canvas = ClockCanvas {
            image: &mut self.surface,
            clip,
            center: (center * self.scale, (top + frame.height / 2.0) * self.scale),
            scale: self.scale,
            opacity: 1.0,
        };
        startup.paint(&mut canvas, frame.width, now);
    }

    fn redraw_static(
        &mut self,
        frame: &Frame,
        (top, time): (f64, &SYSTEMTIME),
        view: &MainView,
    ) -> super::Result<()> {
        self.redraw_clock(frame, (top, time), view)?;
        if frame.page == NotchView::Media
            && !self.text_strip.raw.is_empty()
            && self.text_strip.text != frame.transport.text
        {
            self.redraw_media_text(frame, top, view)?;
        }
        if self.dirty.left >= self.dirty.right || self.dirty.top >= self.dirty.bottom {
            let clock = self.clock_clip(frame, top, view);
            self.dirty = Clip {
                left: clock.left,
                top: clock.top,
                right: (clock.left + 1).min(self.surface.width()),
                bottom: (clock.top + 1).min(self.surface.height()),
            };
        }
        Ok(())
    }

    fn widgets_active(&self, now: f64) -> bool {
        self.widgets.as_ref().is_some_and(|w| {
            let pose = w.hover.pose(now);
            w.animating(now) || (pose.scale - 1.0).abs() > 1e-6 || pose.offset_y.abs() > 1e-6
        })
    }

    fn island_t(&self, frame: &Frame) -> f64 {
        frame.island_morph.unwrap_or_else(|| f64::from(self.island))
    }

    fn shell_top(&self, frame: &Frame) -> f64 {
        8.0 * self.island_t(frame)
    }

    fn is_settled_compact(frame: &Frame, view: &MainView) -> bool {
        view.target() == NotchView::Compact
            && !view.running()
            && !view.completing()
            && frame.page == NotchView::Compact
            && !frame.morphing
            && frame.completion_ms.is_none()
            && frame.content_alpha <= 0.0
            && frame.timer_alpha <= 0.0
            && frame.mixer_alpha <= 0.0
            && frame.tray_alpha <= 0.0
            && frame.camera_alpha <= 0.0
            && frame.usage_alpha <= 0.0
            && frame.aux_collapse_delta.abs() <= 1e-6
            && frame.aux_collapse_y.abs() <= 1e-6
    }

    fn static_fast_path_ready(&self, frame: &Frame) -> bool {
        if !self.glass_enabled() {
            return self.active_fill == [0; 3];
        }
        if self.dial.backdrop.is_empty() {
            return false;
        }
        let need_text_backdrop = self.uses_content_shadow(frame)
            && frame.page == NotchView::Media
            && !self.text_strip.raw.is_empty()
            && self.text_strip.text != frame.transport.text;
        !need_text_backdrop || !self.text_strip.backdrop.is_empty()
    }

    fn draw_body(
        &mut self,
        (frame, top, time): (&Frame, f64, &SYSTEMTIME),
        view: &MainView,
    ) -> super::Result<()> {
        if self.redraw_spectrum(frame, view)? {
            return Ok(());
        }
        let scene = (!self.widgets_active(frame.now))
            .then(|| StaticScene::new(frame, time, view, self.glass_revision))
            .flatten();
        if scene.is_some() && self.previous == scene && self.static_fast_path_ready(frame) {
            return self.redraw_static(frame, (top, time), view);
        }
        self.previous = None;
        self.dial.clear();
        self.text_strip.clear();
        if self.redraw_privacy(frame, top, view) {
            self.tray_shell = None;
            return Ok(());
        }
        if self.redraw_tray_interior(frame, top, view)? {
            return Ok(());
        }
        self.draw_full((frame, top, time), view, scene)
    }

    pub fn draw(&mut self, frame: &Frame, time: &SYSTEMTIME, view: &MainView) -> super::Result<()> {
        self.sync_device_panel(view)?;
        let top = self.shell_top(frame);
        self.draw_body((frame, top, time), view)?;
        if Self::is_settled_compact(frame, view) {
            if frame.privacy.is_none() {
                self.privacy_base = None;
            }
            if frame.volume.is_none()
                && !view.volume.dragging()
                && view.volume.active_ticks().is_none()
            {
                self.volume = None;
            }
            self.trim_settled_compact(view);
        }
        Ok(())
    }

    fn draw_full(
        &mut self,
        (frame, top, time): (&Frame, f64, &SYSTEMTIME),
        view: &MainView,
        scene: Option<StaticScene>,
    ) -> super::Result<()> {
        self.tray_shell = None;
        self.spectrum = None;
        self.pending_tray_backdrop.clear();
        self.clear_previous_shell();
        self.draw_layers(frame, (time, scene.is_some()), view)?;
        self.shell(frame, top);
        if frame.idle_alpha > 0.0 && view.settings.idle_widget != "none" {
            self.idle_widgets(frame, time, view)?;
        }
        self.draw_privacy(frame, top, view);
        self.capture_tray_shell(frame, top, view);
        // A cached dial repaint would leave a rolling countdown or hovered widget stuck.
        if !self
            .timer
            .as_ref()
            .is_some_and(|page| page.animating(frame.now))
            && !self.widgets_active(frame.now)
        {
            if scene.is_some() {
                self.dial.last_time = Some(clock_time_key(time));
            }
            self.previous = scene;
        }
        Ok(())
    }

    fn is_settled_tray(frame: &Frame, view: &MainView) -> bool {
        frame.page == NotchView::Secondary
            && frame.tray_alpha >= 1.0
            && frame.tray_x.abs() < 1e-6
            && !frame.morphing
            && frame.shell_bounce_delta.abs() < 1e-6
            && frame.bounce_axes().is_none()
            && frame.content_alpha <= 0.0
            && frame.timer_alpha <= 0.0
            && frame.mixer_alpha <= 0.0
            && frame.camera_alpha <= 0.0
            && frame.usage_alpha <= 0.0
            && frame.idle_alpha <= 0.0
            && frame.music.is_none()
            && frame.flying_cover.is_none()
            && frame.volume.is_none()
            && frame.device.is_none()
            && frame.notification.is_none()
            && frame.focus_ring.is_none()
            && frame.handoff.is_none()
            && frame.privacy.is_none()
            && frame.update.is_none()
            && frame.icons.iter().all(|icon| icon.lift <= 0.01)
            && view.tray.drop_feedback_pose().glow <= 0.001
    }

    fn tray_shell_key(&self, frame: &Frame, view: &MainView) -> Option<TrayShellKey> {
        let glass = self.glass_enabled();
        let skin_ok = glass || (self.active_fill == [0; 3] && self.border.is_none());
        (skin_ok && Self::is_settled_tray(frame, view)).then(|| TrayShellKey {
            width: frame.width.to_bits(),
            height: frame.height.to_bits(),
            radius: frame.radius.to_bits(),
            island_t: self.island_t(frame).to_bits(),
            glow: frame.glow.to_bits(),
            dpi: self.dpi,
            enable_shadow: self.enable_shadow,
            glass,
            glass_revision: self.glass_revision,
        })
    }

    fn tray_interior_clip(&self, frame: &Frame, top: f64) -> Clip {
        let center = f64::from(WIDTH) * 0.5;
        self.clip(
            center - frame.width * 0.5 + 8.0,
            top,
            (frame.width - 16.0, frame.height - 8.0),
        )
    }

    fn plain_tray_edge_rows(&self, frame: &Frame, top: f64, clip: Clip) -> Vec<u32> {
        let center = f64::from(WIDTH) * 0.5;
        let island_t = self.island_t(frame);
        let side = ((f64::from(clip.left) + 0.5) / self.scale - center).abs() - frame.width * 0.5;
        let mut edge_rows = Vec::new();
        for row in clip.top..clip.bottom {
            let y = (f64::from(row) + 0.5) / self.scale - top;
            let ear = ear_width(y) * (1.0 - island_t);
            if distance(side - ear, y, frame, island_t) > -0.5 / self.scale {
                edge_rows.push(row);
            }
        }
        edge_rows
    }

    fn capture_tray_shell(&mut self, frame: &Frame, top: f64, view: &MainView) {
        let Some(key) = self.tray_shell_key(frame, view) else {
            return;
        };
        let clip = self.tray_interior_clip(frame, top);
        let (columns, edge_rows, backdrop) = if key.glass {
            if self.pending_tray_backdrop.is_empty() {
                return;
            }
            (
                0..0,
                Vec::new(),
                std::mem::take(&mut self.pending_tray_backdrop),
            )
        } else {
            let range = clip.left..clip.right;
            if !plain_shell_paired(self.surface.width(), &range, self.scale, false) {
                return;
            }
            let center = f64::from(WIDTH) * 0.5;
            let half = frame.width * 0.5 + 31.0;
            let columns = self.columns(center - half, center + half);
            let edge_rows = self.plain_tray_edge_rows(frame, top, clip);
            (columns, edge_rows, GlassPatch::default())
        };
        self.tray_shell = Some(TrayShellCache {
            key,
            clip,
            columns,
            edge_rows,
            backdrop,
        });
    }

    fn clear_tray_region(&mut self, clip: Clip, columns: &std::ops::Range<u32>, edge_rows: &[u32]) {
        let stride = self.surface.width() as usize;
        let (pixels, _) = self.surface.as_mut().as_chunks_mut::<4>();
        for row in clip.top..clip.bottom {
            let start = row as usize * stride;
            pixels[start + clip.left as usize..start + clip.right as usize].fill([0, 0, 0, 0]);
        }
        for &row in edge_rows {
            let start = row as usize * stride;
            pixels[start + columns.start as usize..start + columns.end as usize].fill([0, 0, 0, 0]);
        }
    }

    fn finish_tray_interior_alpha(
        &mut self,
        (frame, top): (&Frame, f64),
        clip: Clip,
        edge_rows: &[u32],
    ) {
        let stride = self.surface.width() as usize;
        let scale = self.scale;
        let (pixels, _) = self.surface.as_mut().as_chunks_mut::<4>();
        for row in clip.top..clip.bottom {
            if edge_rows.binary_search(&row).is_ok() {
                continue;
            }
            let start = row as usize * stride;
            let band = &mut pixels[start + clip.left as usize..start + clip.right as usize];
            let y = (f64::from(row) + 0.5) / scale - top;
            opaque_band(band, frame, scale, y);
        }
    }

    fn redraw_tray_interior(
        &mut self,
        frame: &Frame,
        top: f64,
        view: &MainView,
    ) -> super::Result<bool> {
        let Some(key) = self.tray_shell_key(frame, view) else {
            return Ok(false);
        };
        if self.tray_shell.as_ref().is_none_or(|c| c.key != key) {
            return Ok(false);
        }
        let Some(cache) = self.tray_shell.take() else {
            return Ok(false);
        };
        if cache.key.glass {
            if !cache
                .backdrop
                .restore_subrect(&mut self.surface, cache.clip)
            {
                return Ok(false);
            }
        } else {
            self.clear_tray_region(cache.clip, &cache.columns, &cache.edge_rows);
        }
        let draw_res = self.paint_tray_interior(frame, top, view);
        if let Err(err) = draw_res {
            self.tray_shell = Some(cache);
            return Err(err);
        }
        self.finish_tray_redraw((frame, top), &cache);
        self.tray_shell = Some(cache);
        Ok(true)
    }

    fn paint_tray_interior(
        &mut self,
        frame: &Frame,
        top: f64,
        view: &MainView,
    ) -> super::Result<()> {
        self.tray_panel(frame, top, view)?;
        if frame.nav_alpha > 0.0 {
            self.chrome(frame, top, view.tray.width)?;
        }
        Ok(())
    }

    fn finish_tray_redraw(&mut self, (frame, top): (&Frame, f64), cache: &TrayShellCache) {
        if cache.key.glass {
            self.finish_glass_shell_clip(frame, top, cache.clip);
            self.dirty = cache.clip;
            return;
        }
        self.finish_tray_interior_alpha((frame, top), cache.clip, &cache.edge_rows);
        if cache.edge_rows.is_empty() {
            self.dirty = cache.clip;
        } else {
            self.plain_shell_rows((frame, top), &cache.columns, &cache.edge_rows);
            self.dirty = Clip {
                left: cache.clip.left.min(cache.columns.start),
                right: cache.clip.right.max(cache.columns.end),
                top: cache.clip.top,
                bottom: cache.clip.bottom,
            };
        }
    }

    fn plain_shell_rows(
        &mut self,
        (frame, top): (&Frame, f64),
        columns: &std::ops::Range<u32>,
        rows: &[u32],
    ) {
        let scale = self.scale;
        let paired = plain_shell_paired(self.surface.width(), columns, scale, false);
        let (island_t, shadow_offset) = (self.island_t(frame), frame.shadow_offset(scale));
        let stride = self.surface.width() as usize;
        let (pixels, _) = self.surface.as_mut().as_chunks_mut::<4>();
        for &row in rows {
            let offset = row as usize * stride;
            let line = &mut pixels[offset + columns.start as usize..offset + columns.end as usize];
            let y = (f64::from(row) + 0.5) / scale - top;
            let shadow = self
                .enable_shadow
                .then(|| ShadowRow::new(y + shadow_offset, frame, island_t));
            let style = ShellRow::new(frame, (y, scale), island_t, shadow);
            if paired {
                style.symmetric(line);
            } else {
                style.tinted(line, columns.start, ([0; 3], None));
            }
        }
    }

    fn paint_glass_backdrop(&mut self, frame: &Frame, top: f64) {
        if let Some(plate) = &self.glass {
            plate.paint(&mut self.surface, frame, (self.scale, top));
            return;
        }
        if !self.liquid_glass {
            return;
        }
        // Use the plain shell's opaque base until capture supplies a plate.
        self.paint_plain_base(self.shell_clip(frame, top));
    }

    fn shell_clip_bounds(&self, frame: &Frame, top: f64) -> Clip {
        let center = f64::from(WIDTH) * 0.5;
        let (half, bottom_pad) = if let Some(plate) = &self.glass {
            (frame.width * 0.5 + plate.spread + 2.0, plate.spread + 4.0)
        } else if self.liquid_glass {
            (
                frame.width * 0.5 + self.glass_style.1 + 2.0,
                self.glass_style.1 + 4.0,
            )
        } else {
            (frame.width * 0.5 + 31.0, 24.0)
        };
        let columns = self.columns(center - half, center + half);
        let rows = self.rows(0.0, top + frame.height + bottom_pad);
        Clip {
            left: columns.start,
            top: rows.start,
            right: columns.end,
            bottom: rows.end,
        }
    }

    fn uses_content_shadow(&self, frame: &Frame) -> bool {
        self.glass_enabled()
            && self.enable_shadow
            && !frame.morphing
            && frame.tray_alpha <= 0.0
            && (frame.content_alpha > 0.0 || frame.nav_alpha > 0.0 || frame.music.is_some())
    }

    fn shell_clip(&self, frame: &Frame, top: f64) -> Clip {
        let left = (f64::from(WIDTH) - frame.width) * 0.5;
        self.clip(left, top, (frame.width, frame.height))
    }

    fn capture_shadow_backdrops(
        &mut self,
        frame: &Frame,
        (top, shell_clip, capture_static): (f64, Clip, bool),
        view: &MainView,
    ) {
        if let Some(spec) = &mut self.spectrum
            && spec.shadow
            && clip_contains(shell_clip, spec.clip)
        {
            let expand = expanded_shadow_clip(spec.clip, shell_clip, self.scale);
            spec.shell_clip = shell_clip;
            spec.backdrop.capture(&self.surface, expand);
        }
        if !capture_static {
            return;
        }
        let clock_clip = self.clock_clip(frame, top, view);
        if clip_contains(shell_clip, clock_clip) {
            let expand = expanded_shadow_clip(clock_clip, shell_clip, self.scale);
            self.dial.backdrop.capture(&self.surface, expand);
        }
        if frame.page == NotchView::Media
            && !self.text_strip.raw.is_empty()
            && clip_contains(shell_clip, self.text_strip.clip)
        {
            let expand = expanded_shadow_clip(self.text_strip.clip, shell_clip, self.scale);
            self.text_strip.backdrop.capture(&self.surface, expand);
        }
    }

    fn glass_clip_strictly_interior(&self, frame: &Frame, top: f64, clip: Clip) -> bool {
        if clip.left >= clip.right || clip.top >= clip.bottom {
            return true;
        }
        let (power, spread, shadow) = self.glass_shell_params();
        let profile = GlassShadow {
            frame,
            island_t: self.island_t(frame),
            power,
            scale: self.scale,
            strength: shadow,
            normalization: 20.0 / spread.max(1.0),
        };
        let center = f64::from(WIDTH) * 0.5;
        let x_l = (f64::from(clip.left) + 0.5) / self.scale - center;
        let x_r = (f64::from(clip.right - 1) + 0.5) / self.scale - center;
        let max_ax = x_l.abs().max(x_r.abs());
        let y_t = (f64::from(clip.top) + 0.5) / self.scale - top;
        let y_b = (f64::from(clip.bottom - 1) + 0.5) / self.scale - top;
        profile.fast_coverage(max_ax, y_t) == Some(1.0)
            && profile.fast_coverage(max_ax, y_b) == Some(1.0)
    }

    fn finish_shadowed_patch(
        &mut self,
        frame: &Frame,
        (top, shell_clip, sub_clip): (f64, Clip, Clip),
        backdrop: &GlassPatch,
    ) -> super::Result<Clip> {
        let compose_rect = self.content_shadow.update_from_surface(
            &self.surface,
            (shell_clip, sub_clip),
            self.scale,
        )?;
        let composed = self.content_shadow.compose_subrect_from_backdrop(
            &mut self.surface,
            (shell_clip, compose_rect),
            (backdrop, self.scale, 1.0 - frame.glass_shadow_fade),
        );
        if !composed {
            return Err("glass backdrop patch does not cover shadow compose rect".into());
        }
        let skip_shell = frame.glow == 0.0
            && backdrop.all_opaque
            && self.glass_clip_strictly_interior(frame, top, compose_rect);
        if !skip_shell {
            self.finish_glass_shell_clip(frame, top, compose_rect);
        }
        Ok(compose_rect)
    }

    fn draw_layers(
        &mut self,
        frame: &Frame,
        (time, capture_static): (&SYSTEMTIME, bool),
        view: &MainView,
    ) -> super::Result<()> {
        let top = self.shell_top(frame);
        self.active_clip = Some(self.shell_clip_bounds(frame, top));
        let result = self.draw_layers_clipped(frame, (top, time, capture_static), view);
        self.active_clip = None;
        result
    }

    fn draw_layers_clipped(
        &mut self,
        frame: &Frame,
        (top, time, capture_static): (f64, &SYSTEMTIME, bool),
        view: &MainView,
    ) -> super::Result<()> {
        if self.uses_content_shadow(frame) {
            self.content_pass = ContentPass::ShadowInk;
            let res = self.draw_content(frame, time, view);
            self.content_pass = ContentPass::Direct;
            res?;
            let clip = self.shell_clip(frame, top);
            self.content_shadow
                .capture(&self.surface, clip, self.scale)?;
            self.paint_glass_backdrop(frame, top);
            self.capture_shadow_backdrops(frame, (top, clip, capture_static), view);
            self.content_shadow.compose(
                &mut self.surface,
                clip,
                (self.scale, 1.0 - frame.glass_shadow_fade),
            );
            return Ok(());
        }
        self.paint_glass_backdrop(frame, top);
        if self.glass_enabled() && self.tray_shell_key(frame, view).is_some() {
            let tray_clip = self.tray_interior_clip(frame, top);
            self.pending_tray_backdrop.capture(&self.surface, tray_clip);
        }
        self.draw_content(frame, time, view)
    }

    pub(super) fn widgets_mut(&mut self) -> Option<&mut crate::widgets::Widgets> {
        self.widgets.as_mut()
    }

    pub(super) fn widgets_animating(&self, now: f64) -> bool {
        self.widgets.as_ref().is_some_and(|w| w.animating(now))
            || self.timer.as_ref().is_some_and(|page| page.animating(now))
            || self.usage.as_ref().is_some_and(|page| page.animating(now))
    }

    fn draw_volume(&mut self, frame: &Frame, top: f64, view: &MainView) -> super::Result<()> {
        if let Some(pose) = frame.volume.filter(|pose| pose.alpha > 0.0) {
            let left = (f64::from(WIDTH) - frame.width) * 0.5;
            let clip = self.clip(left, top, (frame.width, frame.height));
            if self.volume.is_none() {
                self.volume = Some(crate::volume_view::View::new(self.dpi)?);
            }
            let target = Target {
                clip,
                image: &mut self.surface,
                scale: self.scale,
                origin: (
                    left + frame.width * 0.5 + pose.offset.0,
                    top + frame.height * 0.5 + pose.offset.1,
                ),
                opacity: pose.alpha,
            };
            if let Some(panel) = &mut self.volume {
                panel.draw(
                    target,
                    (&pose, frame.width),
                    (
                        view.playback.artwork.tint(),
                        vnotch_core::i18n::is_rtl_culture(&self.locale.current_culture()),
                    ),
                )?;
            }
        }
        Ok(())
    }

    fn draw_content(
        &mut self,
        frame: &Frame,
        time: &SYSTEMTIME,
        view: &MainView,
    ) -> super::Result<()> {
        let top = self.shell_top(frame);
        if frame.content_alpha > 0.0 {
            self.media_layer(frame, time, view)?;
        }
        self.panels(frame, time, view)?;
        if frame.nav_alpha > 0.0 {
            self.chrome(frame, top, view.tray.width)?;
        }
        self.notification(frame, top, view.settings.enable_blur_effects)?;
        self.compact_music(frame, top, view)?;
        if let Some(flying) = frame.flying_cover {
            self.draw_flying_cover((frame, flying), top, &view.playback.artwork);
        }
        self.draw_volume(frame, top, view)?;
        self.draw_device(frame, top, view)?;
        if let Some(ring) = frame.focus_ring {
            self.draw_focus_ring(ring, top);
        }
        if let Some((alpha, blur_dip)) = frame.handoff {
            self.apply_handoff(frame, top, (alpha, blur_dip));
        }
        Ok(())
    }

    fn take_patch_scratch(&mut self, dims: (u32, u32)) -> RgbaImage {
        let mut layer = std::mem::replace(&mut self.patch_scratch, RgbaImage::new(0, 0));
        reuse_rgba_scratch(&mut layer, dims);
        layer
    }

    fn flying_cover_shadow(&mut self, bounds: CoverBounds, opacity: f64) {
        let extent = (bounds.half + 10.0) * 2.0;
        let clip = self.clip(
            bounds.center.0 - bounds.half - 10.0,
            bounds.center.1 - bounds.half - 10.0,
            (extent, extent + 2.0),
        );
        let (w, h) = (
            clip.right.saturating_sub(clip.left),
            clip.bottom.saturating_sub(clip.top),
        );
        if w == 0 || h == 0 {
            return;
        }
        fill_rounded_rect_mask(&mut self.mask_scratch, bounds, clip, self.scale);
        let radius = 8.0 * self.scale;
        if blur_shadow(
            &mut self.mask_scratch,
            &mut self.blur_scratch,
            (w, h),
            radius,
        )
        .is_err()
        {
            return;
        }
        let depth = vnotch_core::platform::round_to_i32_ties_even(1.2 * self.scale)
            .max(0)
            .cast_unsigned();
        apply_shadow_mask(
            &mut self.surface,
            &self.mask_scratch,
            clip,
            (depth, opacity),
        );
    }

    fn draw_flying_cover(
        &mut self,
        (frame, flying): (&Frame, crate::motion::FlyingCover),
        top: f64,
        artwork: &super::artwork::Artwork,
    ) {
        if flying.alpha <= 0.0 {
            return;
        }
        let Some(image) = &artwork.current else {
            return;
        };
        let bounds = CoverBounds {
            center: (
                f64::from(WIDTH) * 0.5 + flying.center.0,
                top + flying.center.1,
            ),
            half: flying.size * 0.5,
            radius: flying.radius,
            axes: (1.0, 1.0),
        };
        if self.glass_enabled() && self.enable_shadow && flying.shadow_opacity > 0.001 {
            self.flying_cover_shadow(bounds, flying.shadow_opacity * flying.alpha);
        }
        self.cover(image, bounds, (1.0, flying.alpha, 1.0));
        if self.glass_enabled() {
            self.cover_rim(bounds, (1.0, flying.alpha));
        }
        self.paint_pin(
            bounds,
            frame.pin,
            (flying.alpha, frame.transport.pin_scale, flying.pin_size),
        );
    }

    fn draw_focus_ring(&mut self, ring: crate::motion::FocusRing, top: f64) {
        let [x, y, w, h] = ring.rect;
        let clip = self.clip(x - 3.0, top + y - 3.0, (w + 6.0, h + 6.0));
        let font = match &mut self.media_font {
            Some(font) => font,
            None => match Font::new(self.dpi) {
                Ok(font) => self.media_font.insert(font),
                Err(_) => return,
            },
        };
        let target = Target {
            image: &mut self.surface,
            clip,
            origin: (0.0, top),
            scale: self.scale,
            opacity: 0.9,
        };
        let mut canvas = crate::canvas::Canvas { target, font };
        crate::menu_motion::draw_curved_rim(
            &mut canvas,
            [x, y, w, h],
            (ring.radius, 1.5),
            (crate::canvas::WHITE, 0.9),
        );
    }

    fn blur_handoff_patch(&mut self, clip: Clip, blur_dip: f64) {
        let (w, h) = (
            clip.right.saturating_sub(clip.left),
            clip.bottom.saturating_sub(clip.top),
        );
        if blur_dip <= 0.25 || w == 0 || h == 0 {
            return;
        }
        let mut radii = [0; 3];
        let sigma = (blur_dip * self.scale) / 3.0;
        if vnotch_core::glass::gaussian_box_radii(sigma, 3, &mut radii).is_ok()
            && radii.iter().any(|&r| r > 0)
        {
            let mut patch = std::mem::replace(&mut self.patch_scratch, RgbaImage::new(0, 0));
            reuse_rgba_scratch(&mut patch, (w, h));
            copy_subimage(&self.surface, clip, &mut patch);
            blur_rgba_layer(&mut patch, &mut self.blur_scratch, radii);
            blit_subimage(&mut self.surface, (clip.left, clip.top), &patch);
            self.patch_scratch = patch;
        }
    }

    fn apply_handoff(&mut self, frame: &Frame, top: f64, (alpha, blur_dip): (f64, f64)) {
        let left = (f64::from(WIDTH) - frame.width) * 0.5;
        let clip = self.clip(left, top, (frame.width, frame.height));
        self.blur_handoff_patch(clip, blur_dip);
        let gain = alpha.clamp(0.0, 1.0);
        if (gain - 1.0).abs() <= 1e-4 {
            return;
        }
        let lut: [u8; 256] =
            std::array::from_fn(|v| byte(f64::from(u8::try_from(v).unwrap_or(255)) * gain));
        let stride = self.surface.width() as usize;
        let (pixels, _) = self.surface.as_mut().as_chunks_mut::<4>();
        let (x0, x1) = (clip.left as usize, clip.right as usize);
        for y in clip.top..clip.bottom {
            let start = y as usize * stride;
            for px in &mut pixels[start + x0..start + x1] {
                px[0] = lut[usize::from(px[0])];
                px[1] = lut[usize::from(px[1])];
                px[2] = lut[usize::from(px[2])];
            }
        }
    }

    fn draw_charge_battery(
        &mut self,
        badge: crate::charging_view::BatteryPlacement,
        (min_x, max_x): (f64, f64),
        opacity: f64,
    ) -> super::Result<()> {
        self.tile(
            Tile::icon(12)
                .transform(badge.scale, 0.0)
                .clipped_x(min_x, max_x),
            badge.center,
            opacity * FULL_BRIGHT_ICON,
        );
        self.battery_glyph(badge.pose, badge.center, (opacity, badge.scale))
    }

    fn draw_device(&mut self, frame: &Frame, top: f64, view: &MainView) -> super::Result<()> {
        let (Some(pose), Some(device)) = (frame.device.filter(|p| p.alpha > 0.0), &view.device)
        else {
            return Ok(());
        };
        let left = (f64::from(WIDTH) - frame.width) / 2.0;
        let clip = self.clip(left, top, (frame.width, frame.height));
        let y = top + frame.height / 2.0 - device.content.inset(self.island) * pose.sy;
        let width = frame.width / pose.sx;
        let target = Target {
            image: &mut self.surface,
            origin: (f64::from(WIDTH) / 2.0, y),
            clip,
            opacity: pose.alpha,
            scale: self.scale,
        };
        match (
            &device.content,
            &mut self.device_panel,
            &mut self.charge_panel,
        ) {
            (crate::device_notice::Content::Bluetooth(conn), Some(panel), _) => {
                panel.draw(target, (width, pose), conn)
            }
            (crate::device_notice::Content::Charging(_), _, Some(panel)) => {
                let badge = panel.draw(target, width, pose)?;
                self.draw_charge_battery(badge, (left, left + frame.width), pose.alpha)
            }
            _ => Err("Missing compact notification panel".into()),
        }
    }

    fn clear_previous_shell(&mut self) {
        // The last shell pass already cleared everything outside its shadow.
        if let Some(old) = self.last_bounds {
            let stride = self.surface.width() as usize * 4;
            for row in self
                .surface
                .as_mut()
                .chunks_exact_mut(stride)
                .take(old.bottom as usize)
            {
                row[old.left as usize * 4..old.right as usize * 4].fill(0);
            }
        } else {
            self.surface.fill(0);
        }
    }

    fn draw_privacy(&mut self, frame: &Frame, top: f64, view: &MainView) {
        if let Some(dot) = frame.privacy {
            if view.settings.idle_widget == "none" && frame.music.is_none() {
                let (clip, _) = self.dot_bounds(frame, top);
                let image = image::imageops::crop_imm(
                    &self.surface,
                    clip.left,
                    clip.top,
                    clip.right - clip.left,
                    clip.bottom - clip.top,
                )
                .to_image();
                self.privacy_base = Some((*frame, image));
            }
            self.privacy_dot(frame, top, dot);
        }
    }

    fn redraw_privacy(&mut self, frame: &Frame, top: f64, view: &MainView) -> bool {
        let Some((mut cached, image)) = self.privacy_base.take() else {
            return false;
        };
        let Some(dot) = frame.privacy else {
            return false;
        };
        let same_margin = cached
            .privacy
            .is_some_and(|prev| (prev.margin - dot.margin).abs() < 1e-6);
        cached.privacy = Some(dot);
        if !same_margin
            || without_timestamps(*frame) != without_timestamps(cached)
            || view.settings.idle_widget != "none"
        {
            return false;
        }
        let (clip, _) = self.dot_bounds(frame, top);
        self.dirty = clip;
        image::imageops::replace(&mut self.surface, &image, clip.left.into(), clip.top.into());
        self.privacy_base = Some((cached, image));
        self.privacy_dot(frame, top, dot);
        true
    }

    fn dot_bounds(&self, frame: &Frame, top: f64) -> (Clip, (f64, f64)) {
        let margin = frame
            .privacy
            .map_or(if frame.music.is_some() { 34.0 } else { 27.0 }, |dot| {
                dot.margin
            });
        let center = f64::midpoint(f64::from(WIDTH), frame.width) - margin - 3.5;
        let y = top
            + if self.island {
                frame.height * 0.5
            } else {
                11.2 + 3.5
            };
        let clip = self.clip(center - 5.0, y - 5.0, (10.0, 10.0));
        (clip, (center, y))
    }

    fn privacy_dot(&mut self, frame: &Frame, top: f64, dot: crate::privacy::Dot) {
        let (clip, (center, y)) = self.dot_bounds(frame, top);
        let mut target = Target {
            image: &mut self.surface,
            clip,
            origin: (center, y),
            scale: self.scale,
            opacity: dot.alpha,
        };
        let radius = 3.5 * dot.scale;
        for row in clip.top..clip.bottom {
            let dy = f64::from(row) + 0.5 - y * self.scale;
            for col in clip.left..clip.right {
                let dx = f64::from(col) + 0.5 - center * self.scale;
                let coverage = (radius * self.scale + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0);
                target.blend((col, row), dot.color, coverage);
            }
        }
    }

    fn draw_quota(
        &mut self,
        frame: &Frame,
        top: f64,
        pose: crate::notification::Pose,
    ) -> super::Result<()> {
        let center = f64::from(WIDTH) * 0.5;
        let clip = self.clip(center - frame.width / 2.0, top, (frame.width, frame.height));
        if let Some(panel) = &mut self.quota {
            let target = Target {
                image: &mut self.surface,
                origin: (center, top),
                clip,
                scale: self.scale,
                opacity: 1.0,
            };
            return panel.draw(target, pose);
        }
        Ok(())
    }

    fn notification(&mut self, frame: &Frame, top: f64, blur: bool) -> super::Result<()> {
        let Some(pose) = frame.notification else {
            self.notice = None;
            self.quota = None;
            return Ok(());
        };
        let center = f64::from(WIDTH) * 0.5;
        if self.quota.is_some() {
            return self.draw_quota(frame, top, pose);
        }
        let Some(panel) = &self.notice else {
            return Ok(());
        };
        // The banner is centered in the slot, even while the border is smaller
        // than the content. WPF applies the render transform to its layout clip.
        let y = top + (frame.height - panel.height) * 0.5;
        let pivot_y = y + 0.2 * panel.height;
        let clip_y = pivot_y + (top + 12.0 - pivot_y) * pose.scale + pose.y;
        let left = center - frame.width * pose.scale / 2.0 + pose.x;
        let width = frame.width * pose.scale;
        let height = (frame.height - 24.0).max(0.0) * pose.scale;
        let clip = self.clip(left, clip_y, (width, height));
        if let Some(panel) = &mut self.notice {
            let target = Target {
                image: &mut self.surface,
                origin: (center, y),
                clip,
                scale: self.scale,
                opacity: 1.0,
            };
            panel.draw(target, pose, blur)?;
            self.banner_edges(clip, [left, clip_y, left + width, clip_y + height]);
        }
        Ok(())
    }

    fn banner_edges(&mut self, clip: Clip, rect: [f64; 4]) {
        // The layout clip is fractional. Before the shell pass the buffer holds
        // only foreground RGB, so scale the boundary pixels by covered area.
        let [left, top, right, bottom] = rect.map(|v| v * self.scale);
        let mut shade = |col: u32, row: u32, coverage: f64| {
            let pixel = self.surface.get_pixel_mut(col, row);
            for value in &mut pixel.0[..3] {
                *value = byte(f64::from(*value) * coverage.clamp(0.0, 1.0));
            }
        };
        if clip.left >= clip.right || clip.top >= clip.bottom {
            return;
        }
        for col in clip.left..clip.right {
            shade(col, clip.top, f64::from(clip.top + 1) - top);
            shade(col, clip.bottom - 1, bottom - f64::from(clip.bottom - 1));
        }
        for row in clip.top..clip.bottom {
            shade(clip.left, row, f64::from(clip.left + 1) - left);
            shade(clip.right - 1, row, right - f64::from(clip.right - 1));
        }
    }

    fn idle_widgets(
        &mut self,
        frame: &Frame,
        time: &SYSTEMTIME,
        view: &MainView,
    ) -> super::Result<()> {
        let top = self.shell_top(frame);
        let restore_y = frame.completion_restore.map_or(0.0, |r| r.y);
        let center = f64::from(WIDTH) / 2.0;
        let reserved = if frame.privacy.is_some() { 32.0 } else { 0.0 };
        let clip = self.clip(
            center - frame.width / 2.0 + 8.0,
            top,
            (frame.width - 16.0 - reserved, frame.height),
        );
        let target = Target {
            clip,
            image: &mut self.surface,
            origin: (
                center - reserved * 0.5,
                top + restore_y + frame.height / 2.0,
            ),
            scale: self.scale,
            opacity: frame.idle_alpha,
        };
        crate::widgets::Widgets::get(&mut self.widgets, self.dpi)?.compact(
            target,
            frame,
            &Content {
                time,
                view,
                frame,
                locale: &self.locale,
            },
        )?;

        Ok(())
    }

    fn panels(&mut self, frame: &Frame, time: &SYSTEMTIME, view: &MainView) -> super::Result<()> {
        let top = self.shell_top(frame);
        let collapsing = frame.aux_collapse_delta.abs() > 1e-6 || frame.aux_collapse_y.abs() > 1e-6;
        if collapsing {
            return self.draw_scaled_panels(frame, (top, time), view);
        }
        self.draw_panels_direct(frame, (top, time), view)
    }

    fn draw_panels_direct(
        &mut self,
        frame: &Frame,
        (top, time): (f64, &SYSTEMTIME),
        view: &MainView,
    ) -> super::Result<()> {
        if frame.timer_alpha > 0.0 || frame.completion_ms.is_some() {
            self.timer_panel(frame, time, view)?;
        }
        if frame.mixer_alpha > 0.0 {
            self.mixer_panel(frame, top, view)?;
        }
        if frame.tray_alpha > 0.0 {
            self.tray_panel(frame, top, view)?;
        }
        if frame.camera_alpha > 0.0 {
            self.camera_panel(frame, top, view)?;
        }
        if frame.usage_alpha > 0.0 {
            self.usage_panel(frame, top, view)?;
        } else if let Some(panel) = &mut self.usage {
            panel.clear_animations();
        }
        Ok(())
    }

    fn scaled_panels_clip(&self, frame: &Frame, top: f64) -> Clip {
        let mut min_dx = 0.0_f64;
        let mut max_dx = 0.0_f64;
        for (active, dx) in [
            (
                frame.timer_alpha > 0.0 || frame.completion_ms.is_some(),
                frame.timer_x,
            ),
            (frame.mixer_alpha > 0.0, frame.mixer_x),
            (frame.tray_alpha > 0.0, frame.tray_x),
            (frame.camera_alpha > 0.0, frame.camera_x),
            (frame.usage_alpha > 0.0, frame.usage_x),
        ] {
            if active {
                min_dx = min_dx.min(dx);
                max_dx = max_dx.max(dx);
            }
        }
        let max_w = frame.width.max(488.0);
        let half = max_w * 0.5 + 2.0;
        let center = f64::from(WIDTH) * 0.5;
        let cols = self.columns(center - half + min_dx, center + half + max_dx);
        let rows = self.rows(0.0, top.max(8.0) + frame.height + 2.0);
        Clip {
            left: cols.start,
            top: rows.start,
            right: cols.end,
            bottom: rows.end,
        }
    }

    fn prepare_panel_scratch(&mut self) {
        let (width, height) = (self.surface.width(), self.surface.height());
        if self.panel_scratch.dimensions() == (width, height) {
            if let Some(old) = self.panel_scratch_dirty.take() {
                clear_rgba_clip(&mut self.panel_scratch, old);
            } else {
                self.panel_scratch.as_mut().fill(0);
            }
        } else {
            self.panel_scratch = RgbaImage::new(width, height);
            self.panel_scratch_dirty = None;
        }
    }

    fn draw_scaled_panels(
        &mut self,
        frame: &Frame,
        (top, time): (f64, &SYSTEMTIME),
        view: &MainView,
    ) -> super::Result<()> {
        self.prepare_panel_scratch();
        let saved_clip = self.active_clip.take();
        let panel_clip = self.scaled_panels_clip(frame, top);
        self.active_clip = Some(panel_clip);
        std::mem::swap(&mut self.surface, &mut self.panel_scratch);
        let result = self.draw_panels_direct(frame, (top, time), view);
        std::mem::swap(&mut self.surface, &mut self.panel_scratch);
        self.active_clip = saved_clip;
        self.panel_scratch_dirty = Some(panel_clip);
        result?;
        let zoom = (1.0 + frame.aux_collapse_delta).clamp(0.5, 1.5);
        let pivot = (
            f64::from(WIDTH) * 0.5 * self.scale,
            (top + frame.height * 0.5) * self.scale,
        );
        let dy = frame.aux_collapse_y * self.scale;
        let clip = self.clip(
            (f64::from(WIDTH) - frame.width) * 0.5,
            top,
            (frame.width, frame.height),
        );
        composite_scaled_layer(
            (&mut self.surface, &self.panel_scratch),
            clip,
            (pivot, zoom, dy),
            &mut self.scaled_columns,
        );
        Ok(())
    }

    fn clock_layout(&self, frame: &Frame, top: f64, view: &MainView) -> (f64, f64, f64) {
        if frame.page == NotchView::Timer {
            (f64::from(WIDTH) / 2.0 - 205.0, top + 129.0, 150.0)
        } else {
            let y = top + frame.content_y + if self.island { 3.5 } else { 0.0 } + 80.5;
            let x = (f64::from(WIDTH) - media_content_width(frame, view)) / 2.0
                + 412.0
                + self.month_offset;
            (x, y, 92.0)
        }
    }

    fn clock_clip(&self, frame: &Frame, top: f64, view: &MainView) -> Clip {
        let (cx, cy, size) = self.clock_layout(frame, top, view);
        self.clip(cx - size / 2.0, cy - size / 2.0, (size, size))
    }

    fn restore_dial_subrect(&mut self, clock_clip: Clip, sub: Clip) {
        let stride = self.surface.width() as usize;
        let dial_w = (clock_clip.right - clock_clip.left) as usize;
        let sub_w = (sub.right - sub.left) as usize;
        let dx = (sub.left - clock_clip.left) as usize;
        let (pixels, _) = self.surface.as_mut().as_chunks_mut::<4>();
        for row in sub.top..sub.bottom {
            let src_off = (row - clock_clip.top) as usize * dial_w + dx;
            let dst_off = row as usize * stride + sub.left as usize;
            pixels[dst_off..dst_off + sub_w]
                .copy_from_slice(&self.dial.raw[src_off..src_off + sub_w]);
        }
    }

    fn paint_shadowed_dial(
        &mut self,
        (cx, cy, clock_clip): (f64, f64, Clip),
        (time, is_timer): (&SYSTEMTIME, bool),
    ) {
        self.restore_dial_clip(clock_clip, false);
        if !is_timer {
            let date = Tile::date(time.wDay.clamp(1, 31), 1.0);
            self.tile(date, (cx + self.clock.radius * 0.56, cy), 1.0);
        }
        let face = self
            .timer
            .as_ref()
            .filter(|_| is_timer)
            .map_or(&self.clock, |page| &page.clock);
        let mut canvas = ClockCanvas {
            image: &mut self.surface,
            clip: clock_clip,
            center: (cx * self.scale, cy * self.scale),
            scale: self.scale,
            opacity: 1.0,
        };
        face.dial(&mut canvas);
        self.dial.capture_raw_only(canvas.image, clock_clip);
    }

    fn paint_clock_hands(
        &mut self,
        (cx, cy, clip): (f64, f64, Clip),
        (time, is_timer): (&SYSTEMTIME, bool),
    ) {
        let face = self
            .timer
            .as_ref()
            .filter(|_| is_timer)
            .map_or(&self.clock, |page| &page.clock);
        let mut canvas = ClockCanvas {
            image: &mut self.surface,
            clip,
            center: (cx * self.scale, cy * self.scale),
            scale: self.scale,
            opacity: 1.0,
        };
        face.hands(&mut canvas, time);
    }

    fn prepare_shadowed_dial_patch(
        &mut self,
        (cx, cy, clock_clip): (f64, f64, Clip),
        (curr_hands, time, is_timer): (Clip, &SYSTEMTIME, bool),
    ) -> Clip {
        if !self.dial.raw.is_empty() && clip_eq(self.dial.clip, clock_clip) {
            let sub = self
                .dial
                .prev_hands
                .map_or(clock_clip, |prev| union_dirty(prev, curr_hands));
            if clip_contains(clock_clip, sub) {
                self.restore_dial_subrect(clock_clip, sub);
                return sub;
            }
            self.restore_dial_clip(clock_clip, false);
        } else {
            self.paint_shadowed_dial((cx, cy, clock_clip), (time, is_timer));
        }
        clock_clip
    }

    fn redraw_clock_shadowed(
        &mut self,
        frame: &Frame,
        (top, time): (f64, &SYSTEMTIME),
        view: &MainView,
    ) -> super::Result<()> {
        let is_timer = frame.page == NotchView::Timer;
        let (cx, cy, size) = self.clock_layout(frame, top, view);
        let clock_clip = self.clip(cx - size / 2.0, cy - size / 2.0, (size, size));
        let radius = self
            .timer
            .as_ref()
            .filter(|_| is_timer)
            .map_or(self.clock.radius, |page| page.clock.radius);
        let curr_hands = clock_hands_clip(radius, (cx, cy), (self.scale, clock_clip), time);
        let sub_clip =
            self.prepare_shadowed_dial_patch((cx, cy, clock_clip), (curr_hands, time, is_timer));
        self.paint_clock_hands((cx, cy, sub_clip), (time, is_timer));
        let shell_clip = self.shell_clip(frame, top);
        let backdrop = std::mem::take(&mut self.dial.backdrop);
        let res = self.finish_shadowed_patch(frame, (top, shell_clip, sub_clip), &backdrop);
        self.dial.backdrop = backdrop;
        self.dirty = res?;
        self.dial.prev_hands = Some(curr_hands);
        self.dial.last_time = Some(clock_time_key(time));
        Ok(())
    }

    fn redraw_clock_unshadowed(
        &mut self,
        frame: &Frame,
        (top, time): (f64, &SYSTEMTIME),
        view: &MainView,
    ) {
        let glass = self.glass_enabled();
        let is_timer = frame.page == NotchView::Timer;
        let (cx, cy, size) = self.clock_layout(frame, top, view);
        self.dirty = self.clip(cx - size / 2.0, cy - size / 2.0, (size, size));
        self.restore_dial_clip(self.dirty, glass);
        if self.dial.raw.is_empty() && !is_timer {
            let date = Tile::date(time.wDay.clamp(1, 31), 1.0);
            self.tile(date, (cx + self.clock.radius * 0.56, cy), 1.0);
        }
        let face = self
            .timer
            .as_ref()
            .filter(|_| is_timer)
            .map_or(&self.clock, |page| &page.clock);
        let mut canvas = ClockCanvas {
            image: &mut self.surface,
            clip: self.dirty,
            center: (cx * self.scale, cy * self.scale),
            scale: self.scale,
            opacity: 1.0,
        };
        if self.dial.raw.is_empty() {
            face.dial(&mut canvas);
            self.dial.capture(&canvas, frame, (top, glass));
        }
        face.hands(&mut canvas, time);
        self.shade_hands(frame, top, glass);
        self.dial.last_time = Some(clock_time_key(time));
    }

    // In either settled view the clock lies wholly inside the opaque shell.
    // Repaint its face without traversing the shadow, chrome or timer controls.
    fn redraw_clock(
        &mut self,
        frame: &Frame,
        (top, time): (f64, &SYSTEMTIME),
        view: &MainView,
    ) -> super::Result<()> {
        let glass = self.glass_enabled();
        if glass && self.dial.last_time == Some(clock_time_key(time)) {
            self.dirty = Clip::default();
            return Ok(());
        }
        if glass && self.uses_content_shadow(frame) {
            return self.redraw_clock_shadowed(frame, (top, time), view);
        }
        self.redraw_clock_unshadowed(frame, (top, time), view);
        Ok(())
    }

    fn restore_dial_clip(&mut self, clip: Clip, use_backdrop: bool) {
        if self.dial.raw.is_empty() && use_backdrop {
            let _ = self.dial.backdrop.restore_subrect(&mut self.surface, clip);
            return;
        }
        let stride = self.surface.width() as usize;
        let width = (clip.right - clip.left) as usize;
        let (pixels, _) = self.surface.as_mut().as_chunks_mut::<4>();
        for (i, row) in (clip.top..clip.bottom).enumerate() {
            let start = row as usize * stride + clip.left as usize;
            let line = &mut pixels[start..start + width];
            if self.dial.raw.is_empty() {
                line.fill([0; 4]);
            } else {
                line.copy_from_slice(&self.dial.raw[i * width..(i + 1) * width]);
            }
        }
    }

    fn shade_hands(&mut self, frame: &Frame, top: f64, glass: bool) {
        let clip = self.dirty;
        let stride = self.surface.width() as usize;
        let width = (clip.right - clip.left) as usize;
        let (pixels, _) = self.surface.as_mut().as_chunks_mut::<4>();
        let cache = self
            .dial
            .raw
            .chunks_exact(width)
            .zip(self.dial.shaded.chunks_exact(width));
        for (row, (raw, lit)) in (clip.top..clip.bottom).zip(cache) {
            let y = (f64::from(row) + 0.5) / self.scale - top;
            let start = row as usize * stride + clip.left as usize;
            let line = &mut pixels[start..start + width];
            for (col, ((pixel, base), shaded)) in
                (clip.left..clip.right).zip(line.iter_mut().zip(raw).zip(lit))
            {
                if pixel == base {
                    *pixel = *shaded;
                } else if glass {
                    if frame.glow > 0.0 {
                        let x = (f64::from(col) + 0.5) / self.scale - f64::from(WIDTH) / 2.0;
                        apply_glass_glow(pixel, hover_glow(frame, x, y));
                    } else if pixel[3] != 255 {
                        pixel[3] = pixel[3].max(pixel[0]).max(pixel[1]).max(pixel[2]);
                    }
                } else {
                    let x = (f64::from(col) + 0.5) / self.scale - f64::from(WIDTH) / 2.0;
                    apply_opaque_glow(pixel, hover_glow(frame, x, y));
                }
            }
        }
    }

    fn shade_clip(&mut self, clip: Clip, frame: &Frame, top: f64) {
        let stride = self.surface.width() as usize;
        let width = (clip.right - clip.left) as usize;
        let (pixels, _) = self.surface.as_mut().as_chunks_mut::<4>();
        for row in clip.top..clip.bottom {
            let y = (f64::from(row) + 0.5) / self.scale - top;
            let start = row as usize * stride + clip.left as usize;
            for (col, pixel) in (clip.left..clip.right).zip(&mut pixels[start..start + width]) {
                let x = (f64::from(col) + 0.5) / self.scale - f64::from(WIDTH) / 2.0;
                apply_opaque_glow(pixel, hover_glow(frame, x, y));
            }
        }
    }

    fn finish_media_text(&mut self, frame: &Frame, top: f64, clip: Clip) -> super::Result<()> {
        let dirty = if self.glass_enabled() && self.uses_content_shadow(frame) {
            let shell_clip = self.shell_clip(frame, top);
            let backdrop = std::mem::take(&mut self.text_strip.backdrop);
            let res = self.finish_shadowed_patch(frame, (top, shell_clip, clip), &backdrop);
            self.text_strip.backdrop = backdrop;
            res?
        } else if self.glass_enabled() {
            self.finish_glass_shell_clip(frame, top, clip);
            clip
        } else {
            if frame.glow > 0.0 {
                self.shade_clip(clip, frame, top);
            }
            clip
        };
        self.text_strip.text = frame.transport.text;
        self.dirty = union_dirty(self.dirty, dirty);
        Ok(())
    }

    fn redraw_media_text(&mut self, frame: &Frame, top: f64, view: &MainView) -> super::Result<()> {
        let clip = self.text_strip.clip;
        let origin = self.text_strip.origin;
        self.text_strip.restore(&mut self.surface);
        let font = match &mut self.media_font {
            Some(font) => font,
            None => self.media_font.insert(Font::new(self.dpi)?),
        };
        let mut target = Target {
            image: &mut self.surface,
            origin,
            scale: self.scale,
            clip,
            opacity: 1.0,
        };
        let p = frame.transport.palette;
        for (idx, size, offset, ink) in
            [(0, 14.0, 9.35, p.title_ink), (1, 11.0, 31.56, p.artist_ink)]
        {
            Self::draw_media_text_row(
                &mut target,
                font,
                (
                    view.playback.display_text(idx),
                    view.playback.outgoing_text(idx),
                ),
                (size, offset, ink, frame.transport.text[idx]),
            )?;
        }
        self.finish_media_text(frame, top, clip)
    }

    fn camera_panel(&mut self, frame: &Frame, top: f64, view: &MainView) -> super::Result<()> {
        let left = (f64::from(WIDTH) - 488.0) / 2.0 + frame.camera_x;
        let height = (frame.height - 52.0).max(0.0);
        let clip = self.clip(left, top + 36.0, (488.0, height));
        if self.camera.is_none() {
            self.camera = Some(super::camera_view::CameraView::new(self.dpi, &self.locale)?);
        }
        if let Some(panel) = &mut self.camera {
            let zoom = 1.0 + frame.camera_scale_delta;
            let target = Target {
                clip,
                image: &mut self.surface,
                origin: (
                    (left + 244.0) / zoom - 244.0,
                    (top + 36.0 + height * 0.5) / zoom - height * 0.5,
                ),
                scale: self.scale * zoom,
                opacity: frame.camera_alpha,
            };
            panel.draw(target, view, frame)?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn usage_hit(&self, point: (f64, f64)) -> Option<crate::usage_view::Action> {
        self.usage.as_ref()?.hit(point)
    }

    pub fn usage_buttons(&self) -> &[(crate::canvas::Rect, crate::usage_view::Action)] {
        self.usage
            .as_ref()
            .map_or(&[], |page| page.buttons.as_slice())
    }

    pub fn usage_button_slot(&self, index: usize) -> Option<usize> {
        self.usage.as_ref()?.button_slot(index)
    }

    pub fn usage_hit_index(&self, point: (f64, f64)) -> Option<(usize, crate::usage_view::Action)> {
        self.usage.as_ref()?.hit_index(point)
    }

    fn usage_panel(&mut self, frame: &Frame, top: f64, view: &MainView) -> super::Result<()> {
        let left = (f64::from(WIDTH) - 480.0) / 2.0 + frame.usage_x;
        let clip = self.clip(left, top, (480.0, frame.height));
        if self.usage.is_none() {
            self.usage = Some(super::usage_view::UsageView::new(self.dpi, &self.locale)?);
        }
        if let Some(panel) = &mut self.usage {
            let zoom = 1.0 + frame.usage_scale_delta;
            let pivot_y = 2.0 + (frame.height - 10.0) * 0.5;
            let target = Target {
                clip,
                image: &mut self.surface,
                origin: (
                    (left + 240.0) / zoom - 240.0,
                    (top + pivot_y) / zoom - pivot_y,
                ),
                scale: self.scale * zoom,
                opacity: frame.usage_alpha,
            };
            panel.draw(target, frame, view, &self.locale)?;
        }
        Ok(())
    }

    fn tray_panel(&mut self, frame: &Frame, top: f64, view: &MainView) -> super::Result<()> {
        let center = f64::from(WIDTH) / 2.0 + frame.tray_x;
        let clip = self.clip(
            center - frame.width / 2.0 + 8.0,
            top,
            (frame.width - 16.0, frame.height - 8.0),
        );
        if self.tray.is_none() {
            self.tray = Some(super::tray_view::TrayView::new(self.dpi, &self.locale)?);
        }
        if let Some(page) = &mut self.tray {
            let target = Target {
                origin: (center - view.tray.width / 2.0, top),
                scale: self.scale,
                clip,
                image: &mut self.surface,
                opacity: frame.tray_alpha,
            };
            page.draw(target, view, frame)?;
        }
        Ok(())
    }

    fn mixer_panel(&mut self, frame: &Frame, top: f64, view: &MainView) -> super::Result<()> {
        let center = f64::from(WIDTH) / 2.0 + frame.mixer_x;
        let clip = self.clip(
            center - frame.width / 2.0 + 19.0,
            top + 40.0,
            (frame.width - 38.0, frame.height - 54.0),
        );
        if self.mixer.is_none() {
            self.mixer = Some(MixerView::new(self.dpi, &self.locale)?);
        }
        if let Some(page) = &mut self.mixer {
            let target = Target {
                clip,
                image: &mut self.surface,
                origin: (center - 360.0, top),
                scale: self.scale,
                opacity: frame.mixer_alpha,
            };
            page.draw(target, &view.mixer, frame.mixer_time)?;
        }
        Ok(())
    }

    pub fn timer_input_position(
        &mut self,
        timer: &crate::timer::Timer,
        x: f64,
    ) -> super::Result<usize> {
        let Some(page) = &mut self.timer else {
            return Ok(0);
        };
        page.input_position(timer, x, self.scale)
    }

    fn capture_timer_clock_backdrop(&mut self, frame: &Frame, top: f64, view: &MainView) {
        if self.glass_enabled()
            && self.content_pass == ContentPass::Direct
            && frame.page == NotchView::Timer
            && frame.timer_alpha >= 1.0
            && frame.width >= 600.0
            && view.settings.clock_page_style == "analog"
        {
            let clock_clip = self.clock_clip(frame, top, view);
            self.dial.backdrop.capture(&self.surface, clock_clip);
        }
    }

    fn draw_timer_page(
        &mut self,
        frame: &Frame,
        time: &SYSTEMTIME,
        view: &MainView,
    ) -> super::Result<()> {
        let top = if self.island { 8.0 } else { 0.0 };
        let center = f64::from(WIDTH) / 2.0;
        let left = center - frame.width / 2.0;
        let size = (
            (frame.width - 40.0).max(0.0),
            (frame.height - 48.0).max(0.0),
        );
        let clip = self.clip(left + frame.timer_x + 20.0, top + 34.0, size);
        self.capture_timer_clock_backdrop(frame, top, view);
        let Some(page) = &mut self.timer else {
            return Ok(());
        };
        let (dy, zoom) = frame.timer_restart.unwrap_or((0.0, 1.0));
        let dy = dy + frame.timer_y;
        let target = Target {
            clip,
            image: &mut self.surface,
            origin: (
                (center + frame.timer_x) / zoom - 300.0,
                (top + dy + 188.0) / zoom - 188.0,
            ),
            scale: self.scale * zoom,
            opacity: frame.timer_alpha,
        };
        let content = Content {
            view,
            frame,
            time,
            locale: &self.locale,
        };
        page.draw(target, &content)
    }

    fn timer_panel(
        &mut self,
        frame: &Frame,
        time: &SYSTEMTIME,
        view: &MainView,
    ) -> super::Result<()> {
        if self.timer.is_none() {
            self.timer = Some(TimerView::new(self.dpi, &self.locale)?);
        }
        // Restart overlaps the outgoing completion pill and the entering timer.
        if frame.timer_alpha > 0.0 {
            self.draw_timer_page(frame, time, view)?;
        }
        if let Some(ms) = frame.completion_ms {
            let top = if self.island { 8.0 } else { 0.0 };
            let left = f64::from(WIDTH) / 2.0 - frame.width / 2.0;
            let clip = self.clip(left, top, (frame.width, frame.height));
            let glass = self.glass_enabled();
            let Some(page) = &mut self.timer else {
                return Ok(());
            };
            let target = Target {
                clip,
                image: &mut self.surface,
                origin: (left, top),
                scale: self.scale,
                opacity: 1.0 - (1.0 - (ms / 220.0).min(1.0)).powi(2),
            };
            page.completion(target, (frame, &view.completion_actions, glass), ms)?;
        }
        Ok(())
    }

    fn clip(&self, x: f64, y: f64, (w, h): (f64, f64)) -> Clip {
        let columns = self.columns(x, x + w);
        let rows = self.rows(y, y + h);
        Clip {
            left: columns.start,
            top: rows.start,
            right: columns.end,
            bottom: rows.end,
        }
    }

    fn chrome(&mut self, frame: &Frame, top: f64, tray_width: f64) -> super::Result<()> {
        let center = f64::from(WIDTH) / 2.0;
        let left = center - frame.width / 2.0;
        let right = center + frame.width / 2.0;
        let raised = frame.controls.raised.is_some_and(|i| i < 4);
        if !raised {
            self.status(frame, top, right)?;
        }
        self.nav_tabs(frame, left, top);
        self.settings(frame, top, (right, tray_width));
        if raised {
            self.status(frame, top, right)?;
        }
        Ok(())
    }

    fn nav_tabs(&mut self, frame: &Frame, left: f64, top: f64) {
        let active = match frame.page {
            NotchView::Secondary => 1,
            NotchView::Timer => 2,
            NotchView::AudioMixer => 3,
            NotchView::Camera => 4,
            NotchView::AiUsage => 5,
            _ => 0,
        };
        let lifted = frame.icons.iter().position(|icon| icon.lift > 0.01);
        for (index, icon) in (0..6).zip(frame.icons) {
            if !icon.visible || lifted == Some(index as usize) {
                continue;
            }
            self.draw_nav_tab(frame, (index, icon, active), (left, top));
        }
        if let Some(idx) = lifted
            && let Ok(index) = u32::try_from(idx)
        {
            let icon = frame.icons[idx];
            if icon.visible {
                let x = left + 25.0 + icon.offset;
                let y = top + 14.0 + frame.nav_y;
                self.draw_nav_tab_shadow(
                    index,
                    (x, y),
                    (icon.lift, frame.nav_alpha * 0.45 * icon.lift),
                );
                self.draw_nav_tab(frame, (index, icon, active), (left, top));
            }
        }
    }

    fn draw_nav_tab_shadow(&mut self, index: u32, (x, y): (f64, f64), (lift, alpha): (f64, f64)) {
        let clip = self.clip(x - 16.0, y - 16.0, (32.0, 32.0));
        let (width, height) = (
            clip.right.saturating_sub(clip.left),
            clip.bottom.saturating_sub(clip.top),
        );
        if width == 0 || height == 0 || alpha <= 0.001 {
            return;
        }
        let local = (
            x - f64::from(clip.left) / self.scale,
            y - f64::from(clip.top) / self.scale,
        );
        let mut layer = self.take_patch_scratch((width, height));
        let saved_clip = self.active_clip.take();
        std::mem::swap(&mut self.surface, &mut layer);
        let source = if index == 0 { 1.0 } else { 0.45 };
        self.tile(
            Tile::icon(index).transform(1.0 + 0.14 * lift, 0.0),
            local,
            alpha / source,
        );
        std::mem::swap(&mut self.surface, &mut layer);
        self.active_clip = saved_clip;
        for px in layer.as_mut().as_chunks_mut::<4>().0 {
            *px = [0, 0, 0, px[0].max(px[1]).max(px[2]).max(px[3])];
        }
        let (glass, mut radii) = (self.glass_enabled(), [0; 3]);
        if vnotch_core::glass::gaussian_box_radii((6.0 * lift * self.scale) / 3.0, 3, &mut radii)
            .is_ok()
            && radii.iter().any(|&r| r > 0)
        {
            blur_rgba_layer(&mut layer, &mut self.blur_scratch, radii);
        }
        composite_over(&mut self.surface, &layer, (clip.left, clip.top), glass);
        self.patch_scratch = layer;
    }

    fn draw_nav_tab(
        &mut self,
        frame: &Frame,
        (index, icon, active): (u32, crate::navigation::Icon, u32),
        (left, top): (f64, f64),
    ) {
        let x = left + 25.0 + icon.offset;
        let source = if index == 0 { 1.0 } else { 0.45 };
        let desired = if icon.opacity > 0.0 {
            icon.opacity
        } else if index == active {
            1.0
        } else {
            0.45
        };
        let scale = 1.0 + 0.14 * icon.lift;
        self.tile(
            Tile::icon(index).transform(scale, 0.0),
            (x, top + 14.0 + frame.nav_y - 2.5 * icon.lift),
            frame.nav_alpha * desired / source,
        );
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Render all five control offsets in the same drag and opacity pass"
    )]
    fn status(&mut self, frame: &Frame, top: f64, right: f64) -> super::Result<()> {
        if let Some(pose) = frame.update {
            let center = (right - frame.width + pose.x, top + pose.y);
            let clip = self.clip(center.0 - 12.0, center.1 - 12.0, (24.0, 24.0));
            let shape = update_icon_shape()?;
            let mut target = Target {
                image: &mut self.surface,
                clip,
                origin: (0.0, 0.0),
                opacity: pose.alpha,
                scale: self.scale,
            };
            crate::settings_view::paint_update_notification(&mut target, shape, center, pose.scale);
        }
        if frame.widget && frame.page != NotchView::Secondary {
            let usage = frame.page == NotchView::AiUsage;
            let (opacity, dx, dy) = if usage {
                (frame.usage_alpha, frame.usage_x - 1.0, 1.0)
            } else {
                (1.0 - frame.tray_alpha, 0.0, 0.0)
            };
            let mut items = [
                (11, frame.status_y, frame.nav_alpha),
                (12, frame.status_y, frame.nav_alpha),
                (13, frame.network_y, frame.network_alpha),
                (14, frame.status_y, frame.display_alpha),
            ];
            if let Some(raised) = frame.controls.raised.filter(|&i| i < 4) {
                items[raised..].rotate_left(1);
            }
            for (index, y, alpha) in items {
                let id = index as usize - 11;
                let Some(offset) = frame.battery.offset(&self.controls, id) else {
                    continue;
                };
                let mut center = (
                    right - offset + dx + frame.controls.dx[id],
                    top + 14.0 + y + dy,
                );
                center.0 += f64::from(id == 1) * frame.battery.extra() / 2.0;
                let scale =
                    (1.0 + frame.controls.scale_delta[id]) * (1.0 + frame.controls.press[id]);
                if id == 2
                    && let Some(icon) = frame.network_icon
                {
                    self.network_glyph((icon, scale), center, alpha * opacity)?;
                } else {
                    self.tile(
                        Tile::icon(index).transform(scale, 0.0),
                        center,
                        alpha * opacity * FULL_BRIGHT_ICON,
                    );
                }
                if id == 1 && frame.battery != crate::battery::Pose::default() {
                    self.battery_glyph(frame.battery, center, (alpha * opacity, scale))?;
                }
            }
        }
        Ok(())
    }

    fn network_glyph(
        &mut self,
        (index, scale): (u32, f64),
        origin: (f64, f64),
        opacity: f64,
    ) -> super::Result<()> {
        let clip = self.clip(origin.0 - 12.0, origin.1 - 12.0, (24.0, 24.0));
        let icons = network_header_icons()?;
        if self.media_font.is_none() {
            self.media_font = Some(Font::new(self.dpi)?);
        }
        if let Some(font) = &mut self.media_font {
            let target = Target {
                image: &mut self.surface,
                origin,
                opacity,
                scale: self.scale,
                clip,
            };
            crate::canvas::Canvas { target, font }.icon(
                (icons, index),
                (0.0, 0.0),
                (scale, 0.0, crate::canvas::WHITE),
            );
        }
        Ok(())
    }

    fn battery_glyph(
        &mut self,
        pose: crate::battery::Pose,
        origin: (f64, f64),
        (opacity, scale): (f64, f64),
    ) -> super::Result<()> {
        let clip = self.clip(
            origin.0 - pose.extra() - 18.0,
            origin.1 - 15.0,
            (pose.extra() + 36.0, 30.0),
        );
        if self.media_font.is_none() {
            self.media_font = Some(Font::new(self.dpi)?);
        }
        if self.battery.is_none() {
            self.battery = Some(crate::battery_view::Glyphs::load()?);
        }
        if (scale - 1.0).abs() <= 1e-6 {
            if let Some((glyphs, font)) = self.battery.as_ref().zip(self.media_font.as_mut()) {
                let target = Target {
                    image: &mut self.surface,
                    origin,
                    scale: self.scale,
                    clip,
                    opacity,
                };
                glyphs.draw(target, font, pose)?;
            }
            return Ok(());
        }
        self.draw_scaled_battery(pose, (clip, origin), (opacity, scale))
    }

    fn draw_battery_into(
        &mut self,
        layer: &mut RgbaImage,
        (local, opacity): ((f64, f64), f64),
        pose: crate::battery::Pose,
    ) -> super::Result<bool> {
        let Some((glyphs, font)) = self.battery.as_ref().zip(self.media_font.as_mut()) else {
            return Ok(false);
        };
        let clip = Clip {
            left: 0,
            top: 0,
            right: layer.width(),
            bottom: layer.height(),
        };
        let sub = Target {
            image: layer,
            origin: local,
            scale: self.scale,
            clip,
            opacity,
        };
        glyphs.draw(sub, font, pose).map(|()| true)
    }

    fn draw_scaled_battery(
        &mut self,
        pose: crate::battery::Pose,
        (clip, origin): (Clip, (f64, f64)),
        (opacity, scale): (f64, f64),
    ) -> super::Result<()> {
        let (w, h) = (
            clip.right.saturating_sub(clip.left),
            clip.bottom.saturating_sub(clip.top),
        );
        if w == 0 || h == 0 {
            return Ok(());
        }
        let mut layer = self.take_patch_scratch((w, h));
        let local = (
            origin.0 - f64::from(clip.left) / self.scale,
            origin.1 - f64::from(clip.top) / self.scale,
        );
        let res = self.draw_battery_into(&mut layer, (local, opacity), pose);
        if let Ok(true) = res {
            let pivot = (local.0 * self.scale, local.1 * self.scale);
            composite_scaled_patch(
                &mut self.surface,
                &layer,
                (clip.left, clip.top),
                (pivot, scale),
            );
        }
        self.patch_scratch = layer;
        res.map(|_| ())
    }

    fn settings(&mut self, frame: &Frame, top: f64, (right, tray_width): (f64, f64)) {
        let tray = frame.page == NotchView::Secondary;
        let usage = frame.page == NotchView::AiUsage;
        let Some(base_offset) = frame.battery.offset(&self.controls, 4) else {
            return;
        };
        let offset = if frame.widget {
            base_offset - frame.controls.dx[4]
        } else {
            27.0
        };
        let x = if usage {
            right - offset - 1.0 + frame.usage_x
        } else if tray {
            f64::from(WIDTH) / 2.0 + frame.tray_x + tray_width / 2.0 - 42.0
        } else {
            right - offset
        };
        let scale = frame.settings_scale
            * (1.0 + frame.controls.scale_delta[4])
            * (1.0 + frame.controls.press[4]);
        let angle = (frame.settings_angle + frame.controls.settings_spin - 45.0).to_radians();
        let page_alpha = if tray {
            frame.tray_alpha
        } else if usage {
            frame.usage_alpha
        } else {
            1.0 - frame.tray_alpha
        };
        self.tile(
            Tile::icon(6).transform(scale, angle),
            (x, top + if usage { 15.0 } else { 14.0 } + frame.settings_y),
            frame.settings_alpha * FULL_BRIGHT_ICON * page_alpha,
        );
    }

    fn month_label(
        &mut self,
        center: (f64, f64),
        transform: (f64, f64),
        content: (&SYSTEMTIME, &MainView, &Frame),
    ) -> super::Result<()> {
        let (scale, opacity) = transform;
        let (x, y) = center;
        let (time, view, frame) = content;
        if self.locale.current_language() == "en" {
            self.month_offset = 0.0;
            self.month_width = 27.0;
            self.tile(
                Tile::month(time.wMonth.clamp(1, 12), scale),
                center,
                opacity,
            );
            return Ok(());
        }
        let origin = (x - 13.5 * scale, y);
        let target = Target {
            clip: self.clip(origin.0 - 2.0, y - 15.0, (60.0, 30.0)),
            image: &mut self.surface,
            origin,
            scale: self.scale,
            opacity,
        };
        let (offset, width) = crate::widgets::Widgets::get(&mut self.widgets, self.dpi)?.month(
            target,
            &Content {
                time,
                view,
                frame,
                locale: &self.locale,
            },
            scale,
        )?;
        self.month_offset = offset;
        self.month_width = width;
        Ok(())
    }

    fn lyrics_view(&mut self) -> super::Result<&mut crate::lyrics_view::View> {
        if self.lyrics.is_none() {
            self.lyrics = Some(crate::lyrics_view::View::new(self.dpi, &self.locale)?);
        }
        Ok(self.lyrics.as_mut().ok_or("missing lyrics view")?)
    }

    fn draw_lyrics(
        &mut self,
        (view, palette): (&MainView, MediaPalette),
        (left, y): (f64, f64),
        (zoom, opacity): (f64, f64),
    ) -> super::Result<()> {
        if (zoom - 1.0).abs() > 1e-4 {
            return self.draw_zoomed_lyrics((view, palette), (left, y), (zoom, opacity));
        }
        let clip = self.clip(left + 323.0, y - 64.0, (134.0, 126.0));
        let target = Target {
            clip,
            image: &mut self.surface,
            origin: (left + 455.0, y - 1.0),
            scale: self.scale,
            opacity,
        };
        let lyrics = match &mut self.lyrics {
            Some(lyrics) => lyrics,
            None => self
                .lyrics
                .insert(crate::lyrics_view::View::new(self.dpi, &self.locale)?),
        };
        lyrics.paint(target, &view.playback, palette)
    }

    fn composite_zoomed_lyrics_layer(
        &mut self,
        layer: &mut RgbaImage,
        (clip, left, y): (Clip, f64, f64),
        (zoom, ink): (f64, [u8; 3]),
    ) {
        fill_layer_alpha(layer, ink);
        let dst = self.clip(
            left + 395.925 + (323.0 - 395.925) * zoom - 1.0,
            y - 64.0 * zoom - 1.0,
            (134.0 * zoom + 2.0, 126.0 * zoom + 2.0),
        );
        let src_origin = (f64::from(clip.left), f64::from(clip.top));
        let pivot = ((left + 395.925) * self.scale, y * self.scale);
        composite_scaled_over(&mut self.surface, layer, (src_origin, dst), (pivot, zoom));
    }

    fn draw_zoomed_lyrics(
        &mut self,
        (view, palette): (&MainView, MediaPalette),
        (left, y): (f64, f64),
        (zoom, opacity): (f64, f64),
    ) -> super::Result<()> {
        let saved_clip = self.active_clip.take();
        let clip = self.clip(left + 323.0, y - 64.0, (134.0, 126.0));
        self.active_clip = saved_clip;
        let w = clip.right.saturating_sub(clip.left);
        let h = clip.bottom.saturating_sub(clip.top);
        if w == 0 || h == 0 || zoom <= 0.01 {
            return Ok(());
        }
        let scale = self.scale;
        let mut layer = self.take_patch_scratch((w, h));
        let origin = (
            left + 455.0 - f64::from(clip.left) / scale,
            y - 1.0 - f64::from(clip.top) / scale,
        );
        let sub = patch_target(&mut layer, origin, scale, opacity);
        let res = self
            .lyrics_view()
            .and_then(|v| v.paint(sub, &view.playback, palette));
        if res.is_ok() {
            self.composite_zoomed_lyrics_layer(
                &mut layer,
                (clip, left, y),
                (zoom, palette.title_ink),
            );
        }
        self.patch_scratch = layer;
        res
    }

    fn draw_widget_day(
        &mut self,
        center: (f64, f64),
        (scale, opacity): (f64, f64),
        day: u16,
    ) -> super::Result<()> {
        const DAYS: [&str; 31] = [
            "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
            "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30",
            "31",
        ];
        let clip = self.clip(center.0 - 24.0, center.1 - 14.0, (48.0, 28.0));
        let font = match &mut self.media_font {
            Some(font) => font,
            None => self.media_font.insert(Font::new(self.dpi)?),
        };
        let text = DAYS[usize::from(day.clamp(1, 31) - 1)];
        let mut target = Target {
            clip,
            image: &mut self.surface,
            origin: (0.0, 0.0),
            scale: self.scale,
            opacity,
        };
        let label = font.label(text, 16.5)?;
        target.draw_label_scaled(label, center, (scale, [255; 3]))
    }

    fn draw_clock_month_day(
        &mut self,
        (left, y, motion_offset): (f64, f64, f64),
        (scale, opacity): (f64, f64),
        content: (&SYSTEMTIME, &MainView, &Frame),
    ) -> super::Result<f64> {
        let x = |offset: f64| left + 395.925 + (offset - 395.925) * scale + motion_offset;
        self.month_label((x(338.5), y - 10.0 * scale), (scale, opacity), content)?;
        let day_x = x(325.0 + self.month_width * 0.5);
        self.draw_widget_day((day_x, y + 11.0 * scale), (scale, opacity), content.0.wDay)?;
        Ok(((325.0 + self.month_width + 6.0) - 364.0).clamp(0.0, 24.0))
    }

    fn draw_right_widget(
        &mut self,
        frame: &Frame,
        ((left, y), (scale, opacity)): ((f64, f64), (f64, f64)),
        (time, view): (&SYSTEMTIME, &MainView),
    ) -> super::Result<()> {
        let (motion, mode) = (&view.widget_motion, view.visible_widget());
        let x = |offset: f64| left + 395.925 + (offset - 395.925) * scale + motion.offset;
        let opacity = opacity * motion.opacity;
        if mode == "clock" {
            self.month_label((x(338.5), y), (scale, opacity), (time, view, frame))?;
            self.media_clock((x(412.0 + self.month_offset), y), (scale, opacity), time);
            return Ok(());
        }
        let shift = if matches!(mode, "wordclock" | "digitalclock") {
            let pos = (left, y, motion.offset);
            self.draw_clock_month_day(pos, (scale, opacity), (time, view, frame))?
        } else {
            0.0
        };
        let target = Target {
            clip: self.clip(x(318.0), y - 48.0 * scale, (144.0 * scale, 96.0 * scale)),
            image: &mut self.surface,
            origin: (x(322.0), y),
            scale: self.scale,
            opacity,
        };
        let content = Content {
            view,
            frame,
            time,
            locale: &self.locale,
        };
        let widgets = crate::widgets::Widgets::get(&mut self.widgets, self.dpi)?;
        widgets.set_now(frame.now);
        widgets.expanded(target, &content, (scale, shift))
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "DirectWrite uses f32 font sizes; greeting em size is <= 10 DIPs"
    )]
    fn draw_fitted_greeting(
        canvas: &mut crate::canvas::Canvas<'_>,
        text: &str,
        (right_x, y, max_cx): (f64, f64, f64),
        (base_adv, scale): (f64, f64),
    ) -> super::Result<()> {
        let font_scale = canvas.font.scale();
        let fit = (136.0 / base_adv).clamp(0.82, 1.0);
        let fit_em = (10.0 * fit) as f32;
        {
            let label = canvas.font.label(text, fit_em)?;
            let fit_adv = label.advance / font_scale;
            if fit_adv <= 136.0 {
                let cx = (right_x - fit_adv * 0.5 * scale).min(max_cx);
                return canvas
                    .target
                    .draw_label_scaled(label, (cx, y), (scale, [255; 3]));
            }
        }
        let Some(label) =
            canvas
                .font
                .trimmed_label_overflow(text, 136.0 * canvas.target.scale, fit_em)?
        else {
            return Ok(());
        };
        let fit_w = label.advance / font_scale;
        let cx = (right_x - fit_w * 0.5 * scale).min(max_cx);
        canvas
            .target
            .draw_label_scaled(label, (cx, y), (scale, [255; 3]))
    }

    fn draw_digital_greeting(
        canvas: &mut crate::canvas::Canvas<'_>,
        text: &str,
        (center_x, right_x, y): (f64, f64, f64),
        scale: f64,
    ) -> super::Result<()> {
        let font_scale = canvas.font.scale();
        let base_adv = {
            let label = canvas.font.label(text, 10.0)?;
            let adv = label.advance / font_scale;
            if adv <= 94.0 {
                return canvas
                    .target
                    .draw_label_scaled(label, (center_x, y), (scale, [255; 3]));
            }
            adv
        };
        Self::draw_fitted_greeting(canvas, text, (right_x, y, center_x), (base_adv, scale))
    }

    fn draw_calendar_greeting(
        canvas: &mut crate::canvas::Canvas<'_>,
        text: &str,
        (left_x, right_x, y): (f64, f64, f64),
        scale: f64,
    ) -> super::Result<()> {
        let font_scale = canvas.font.scale();
        let base_adv = {
            let label = canvas.font.label(text, 10.0)?;
            let adv = label.advance / font_scale;
            if adv <= 90.0 {
                return canvas.target.draw_label_scaled(
                    label,
                    (left_x + adv * 0.5 * scale, y),
                    (scale, [255; 3]),
                );
            }
            adv
        };
        Self::draw_fitted_greeting(canvas, text, (right_x, y, right_x), (base_adv, scale))
    }

    fn draw_widget_greeting(
        &mut self,
        (left, y): (f64, f64),
        (scale, opacity): (f64, f64),
        view: &MainView,
    ) -> super::Result<()> {
        let mode = view.visible_widget();
        let motion = &view.widget_motion;
        let alpha = opacity * motion.opacity * (153.0 / 255.0);
        if !matches!(mode, "calendar" | "digitalclock") || alpha <= 0.001 {
            return Ok(());
        }
        let x = |offset: f64| left + 395.925 + (offset - 395.925) * scale + motion.offset;
        let clip = self.clip(x(320.0), y - 10.0 * scale, (142.0 * scale, 20.0 * scale));
        let text = self
            .greeting_text
            .get_or_insert_with(|| self.locale.get("greeting.enjoyDay"))
            .as_str();
        let font = match &mut self.media_font {
            Some(font) => font,
            None => self.media_font.insert(Font::new(self.dpi)?),
        };
        let target = Target {
            clip,
            image: &mut self.surface,
            origin: (0.0, 0.0),
            scale: self.scale,
            opacity: alpha,
        };
        let mut canvas = crate::canvas::Canvas { target, font };
        if mode == "digitalclock" {
            Self::draw_digital_greeting(&mut canvas, text, (x(410.0), x(458.0), y), scale)
        } else {
            Self::draw_calendar_greeting(&mut canvas, text, (x(370.0), x(458.0), y), scale)
        }
    }

    fn draw_right_lyrics(
        &mut self,
        (frame, view): (&Frame, &MainView),
        (left, base_y): (f64, f64),
        (base_scale, opacity): (f64, f64),
    ) -> super::Result<()> {
        let lyrics = &view.playback.lyrics;
        let reveal = lyrics.container_alpha(frame.now);
        if opacity <= 0.001 || !lyrics.active() || reveal <= 0.001 {
            return Ok(());
        }
        let zoom = base_scale * (0.96 + 0.04 * reveal);
        let slide_y = 10.0 * (1.0 - reveal);
        // lyrics_view::View::paint applies lyrics.container_alpha once; pass unblended opacity.
        self.draw_lyrics(
            (view, frame.transport.palette),
            (left, base_y + slide_y),
            (zoom, opacity),
        )
    }

    fn calendar(
        &mut self,
        frame: &Frame,
        top: f64,
        inputs: (&SYSTEMTIME, &MainView),
    ) -> super::Result<()> {
        let (_, view) = inputs;
        // Scale MediaRightColumn around its center, including the offset of each child.
        let left = (f64::from(WIDTH) - media_content_width(frame, view)) / 2.0 + frame.media_x;
        let hover = self
            .widgets
            .as_ref()
            .map_or_default(|w| w.hover.pose(frame.now));
        let base_scale = frame.widget_scale;
        let base_y =
            top + frame.content_y + if self.island { 3.5 } else { 0.0 } + frame.widget_y + 80.5;
        let opacity = frame.content_alpha * frame.widget_alpha;
        let widget_opacity = opacity * view.playback.lyrics.widget_reveal_alpha(frame.now);
        if widget_opacity > 0.001 && view.has_widget() {
            let widget_pose = (
                (left, base_y + hover.offset_y),
                (base_scale * hover.scale, widget_opacity),
            );
            self.draw_right_widget(frame, widget_pose, inputs)?;
            self.draw_widget_greeting(
                (left, base_y + 33.0 * base_scale),
                (base_scale, widget_opacity * hover.greeting_opacity),
                view,
            )?;
        }
        self.draw_right_lyrics((frame, view), (left, base_y), (base_scale, opacity))
    }

    fn media_clock(
        &mut self,
        (cx, y): (f64, f64),
        (scale, opacity): (f64, f64),
        time: &SYSTEMTIME,
    ) {
        if self.glass_enabled()
            && self.content_pass == ContentPass::Direct
            && (scale - 1.0).abs() <= 1e-6
            && opacity >= 1.0
        {
            let clock_clip = self.clip(cx - 46.0, y - 46.0, (92.0, 92.0));
            self.dial.backdrop.capture(&self.surface, clock_clip);
        }
        let date = Tile::date(time.wDay.clamp(1, 31), scale);
        self.tile(date, (cx + self.clock.radius * 0.56 * scale, y), opacity);
        let mut canvas = ClockCanvas {
            clip: self.clip(0.0, 0.0, (f64::from(WIDTH), f64::from(HEIGHT))),
            image: &mut self.surface,
            center: (cx * self.scale, y * self.scale),
            scale: scale * self.scale,
            opacity,
        };
        self.clock.paint(&mut canvas, time);
    }

    fn media_layer(
        &mut self,
        frame: &Frame,
        time: &SYSTEMTIME,
        view: &MainView,
    ) -> super::Result<()> {
        let mut layer = *frame;
        layer.content_y += frame.media_y;
        let mut top = if self.island { 8.0 } else { 0.0 };
        let clip = self.media_clip(frame, top);
        let original = self.scale;
        if frame.media_scale_delta != 0.0 {
            let zoom = 1.0 + frame.media_scale_delta;
            let center = f64::from(WIDTH) * 0.5;
            layer.media_x = (center + frame.media_x) / zoom - center;
            let pivot = top + if self.island { 74.0 } else { 70.5 };
            top += pivot * (1.0 / zoom - 1.0);
            self.scale *= zoom;
        }
        self.media_background(&layer, (top, clip), view);
        if view.playback.lyrics.active() && layer.lyrics_blend > 0.001 {
            self.lyrics_background(&layer, (top, clip), view);
        }
        let result = self.media(&layer, top, view).and_then(|()| {
            if layer.widget && layer.widget_alpha > 0.0 {
                self.calendar(&layer, top, (time, view))?;
            }
            Ok(())
        });
        self.scale = original;
        result
    }

    fn media_clip(&self, frame: &Frame, top: f64) -> Clip {
        // Only the plain shell can show artwork. Its ears extend 10 DIPs beyond
        // each side. Compute this before the outgoing media layer changes scale.
        let margin = if self.island { 1.0 } else { 11.0 };
        let width = frame.width + margin * 2.0;
        let columns = self.columns(
            (f64::from(WIDTH) - width) * 0.5,
            f64::midpoint(f64::from(WIDTH), width),
        );
        let rows = self.rows(top - 1.0, top + frame.height + 2.0);
        Clip {
            left: columns.start,
            top: rows.start,
            right: columns.end,
            bottom: rows.end,
        }
    }

    fn lyrics_background(&mut self, frame: &Frame, (top, clip): (f64, Clip), view: &MainView) {
        let blend = frame.lyrics_blend.clamp(0.0, 1.0);
        let reduced = view.playback.lyrics.reduced;
        let area = (top, clip, media_content_width(frame, view));
        if let Some(image) = view.playback.video.visible_frame(frame.now, reduced) {
            let opacity = blend * view.playback.video.canvas_opacity(frame.now, reduced);
            let brightness = view.settings.spotify_canvas_brightness.clamp(0.2, 1.0);
            self.widget_background(
                frame,
                area,
                (image, opacity, WidgetBackground::Canvas(brightness)),
            );
        }
        let fallback = view
            .playback
            .video
            .blur_fallback_opacity(frame.now, reduced);
        if !self.glass_enabled() && fallback > 0.001 {
            for (image, opacity) in view
                .playback
                .artwork
                .lyrics_layers(&view.settings)
                .into_iter()
                .flatten()
            {
                self.widget_background(
                    frame,
                    area,
                    (image, opacity * blend * fallback, WidgetBackground::Lyrics),
                );
            }
        }
    }

    fn fill_widget_columns(
        &mut self,
        cols: std::ops::Range<u32>,
        (x, width, iw_zoom): (f64, f64, f64),
        image_w: u32,
    ) {
        self.artwork_columns.clear();
        for col in cols {
            let u = ((f64::from(col) + 0.5) / self.scale - x) / width;
            let dx = (u - 0.75) / 0.55;
            let sample = ArtworkSample::new(0.5 + (u - 0.5) * width / iw_zoom, image_w);
            self.artwork_columns.push((dx * dx, sample));
        }
    }

    fn paint_widget_rows(
        &mut self,
        (left, right, row0, row1): (u32, u32, u32, u32),
        (y, height, ih_zoom): (f64, f64, f64),
        (image, eff_opacity, style): (&RgbaImage, f64, WidgetBackground),
    ) {
        let (scale, stride) = (self.scale, self.surface.width() as usize);
        let (x0, x1) = (left as usize, right as usize);
        let samples = &self.artwork_columns;
        let pixels = self.surface.as_mut().as_chunks_mut::<4>().0;
        for_each_shell_row(pixels, (stride, x1 - x0), row0..row1, |row, line| {
            let v = ((f64::from(row) + 0.5) / scale - y) / height;
            let dy = (v - 0.60) / 0.60;
            if let Some(src_row) = ArtworkRow::new(image, 0.5 + (v - 0.5) * height / ih_zoom) {
                widget_row_paint(
                    &mut line[x0..x1],
                    samples,
                    &src_row,
                    (dy, eff_opacity, style),
                );
            }
        });
    }

    fn widget_background(
        &mut self,
        frame: &Frame,
        (top, clip, content_width): (f64, Clip, f64),
        (image, opacity, style): (&RgbaImage, f64, WidgetBackground),
    ) {
        let inset = match style {
            WidgetBackground::Canvas(_) => 0.,
            WidgetBackground::Lyrics => 30.,
        };
        let x = (f64::from(WIDTH) - content_width) * 0.5 + frame.media_x + 260.0 + inset;
        let y = top + frame.content_y + if self.island { -14.5 } else { -18.0 };
        let (width, height) = (content_width - 248.0 - inset, 191.0);
        let bounds = self.clip(x, y, (width, height));
        let (left, right) = (bounds.left.max(clip.left), bounds.right.min(clip.right));
        let (row0, row1) = (bounds.top.max(clip.top), bounds.bottom.min(clip.bottom));
        if width <= 0.
            || opacity <= 0.
            || frame.content_alpha <= 0.
            || left >= right
            || row0 >= row1
        {
            return;
        }
        let (iw, ih) = (f64::from(image.width()), f64::from(image.height()));
        let zoom = (width / iw).max(height / ih);
        self.fill_widget_columns(left..right, (x, width, iw * zoom), image.width());
        let bg_w = frame.collapse_waves.map_or(1.0, |(_, _, bg)| bg);
        self.paint_widget_rows(
            (left, right, row0, row1),
            (y, height, ih * zoom),
            (image, opacity * frame.content_alpha * bg_w, style),
        );
    }

    fn backdrop_fade(elapsed: f64, crossfade: bool) -> f64 {
        if crossfade {
            let t = crate::motion::progress(elapsed - 80.0, 550.0);
            if t < 0.5 {
                4.0 * t.powi(3)
            } else {
                1.0 - 4.0 * (1.0 - t).powi(3)
            }
        } else {
            1.0 - (1.0 - crate::motion::progress(elapsed, 500.0)).powi(2)
        }
    }

    fn backdrop_masks(&self, frame: &Frame, top: f64, content_width: f64) -> [BackdropMask; 2] {
        let left = (f64::from(WIDTH) - content_width) * 0.5 + frame.media_x + 8.0;
        let middle = top + frame.content_y + if self.island { 82.0 } else { 78.5 };
        let width = frame.width.max(480.0) * (2.0 / 3.0);
        let height = (frame.height * 1.24).clamp(140.0, 220.0);
        // The two radial masks use different bounds, origins and opacity stops.
        [
            BackdropMask {
                rect: [left - 40.0, middle - 11.0, width, height],
                center: (0.30, 0.56),
                radius: 0.52,
                stops: [255.0, 153.0, 68.0],
            },
            BackdropMask {
                rect: [left - 16.0, middle - 2.0, width * 0.84, height * 0.82],
                center: (0.22, 0.36),
                radius: 0.46,
                stops: [221.0, 119.0, 51.0],
            },
        ]
    }

    fn media_background(&mut self, frame: &Frame, (top, clip): (f64, Clip), view: &MainView) {
        let artwork = &view.playback.artwork;
        let Some((image, opacity)) = artwork.backdrop(&view.settings) else {
            return;
        };
        if self.glass_enabled() {
            return;
        }
        let outgoing = artwork
            .outgoing_backdrop(&view.settings)
            .map(|(old, alpha)| (old, alpha, artwork.outgoing_backdrop_gain(&view.settings)));
        let fade = Self::backdrop_fade(frame.cover_elapsed, outgoing.is_some());
        let bg_w = frame.collapse_waves.map_or(1.0, |(_, _, bg)| bg);
        let layers = BackdropLayers {
            clip,
            current: (image, opacity, artwork.backdrop_gain(&view.settings)),
            outgoing: outgoing.filter(|_| fade < 1.0),
            fade,
            alpha: frame.content_alpha * bg_w,
        };
        let content_width = media_content_width(frame, view);
        for mask in self.backdrop_masks(frame, top, content_width) {
            self.backdrop_mask(&mask, &layers);
        }
    }
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Weighted channel sum divided by 65536 fits in 0..=255"
)]
fn blend_backdrop_px(dst: &mut [u8; 4], color: Rgba<u8>, (opacity, gain): (f64, f64)) {
    let alpha = (opacity * f64::from(color[3]) / 255.0).clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }
    let w = (alpha * 65_536.0).round() as u32;
    let inv = 65_536 - w;
    let (s0, s1, s2) = if (gain - 1.0).abs() > f64::EPSILON {
        (
            u32::from(byte((f64::from(color[0]) * gain).min(255.0))),
            u32::from(byte((f64::from(color[1]) * gain).min(255.0))),
            u32::from(byte((f64::from(color[2]) * gain).min(255.0))),
        )
    } else {
        (
            u32::from(color[0]),
            u32::from(color[1]),
            u32::from(color[2]),
        )
    };
    let rb_dst = u64::from(dst[0]) | (u64::from(dst[2]) << 32);
    let rb_src = u64::from(s0) | (u64::from(s2) << 32);
    let rb = rb_dst * u64::from(inv) + rb_src * u64::from(w) + 0x0000_8000_0000_8000;
    dst[0] = (rb >> 16) as u8;
    dst[1] = ((u32::from(dst[1]) * inv + s1 * w + 32_768) >> 16) as u8;
    dst[2] = (rb >> 48) as u8;
    dst[3] = 255 - (((u32::from(255 - dst[3]) * inv + 32_768) >> 16) as u8);
}

fn widget_row_paint(
    scanline: &mut [[u8; 4]],
    artwork_columns: &[(f64, Option<ArtworkSample>)],
    line: &ArtworkRow<'_>,
    (dy, opacity, style): (f64, f64, WidgetBackground),
) {
    let limit2 = match style {
        WidgetBackground::Lyrics => 0.9025,
        WidgetBackground::Canvas(_) => 0.9604,
    };
    let dy2 = dy * dy;
    if dy2 >= limit2 {
        return;
    }
    let limit = limit2 - dy2;
    for (pixel, &(dx2, sample)) in scanline.iter_mut().zip(artwork_columns) {
        let Some(sample) = sample.filter(|_| dx2 < limit) else {
            continue;
        };
        let (mask, brightness) = widget_mask((dx2 + dy2).sqrt(), style);
        let color = line.sample(sample);
        let alpha = opacity * mask / 255.0 * (f64::from(color[3]) / 255.);
        for (value, sample) in pixel[..3].iter_mut().zip(color.0) {
            *value =
                byte(f64::from(*value) * (1.0 - alpha) + f64::from(sample) * brightness * alpha);
        }
    }
}

fn backdrop_row_paint(
    scanline: &mut [[u8; 4]],
    artwork_columns: &[(f64, Option<ArtworkSample>)],
    mask: &BackdropMask,
    (layers, sample_y): (&BackdropLayers<'_>, f64),
) {
    let (image, opacity, gain) = layers.current;
    let dy = (sample_y - mask.center.1) / mask.radius;
    if dy.abs() >= 0.95 {
        return;
    }
    let Some(line) = ArtworkRow::new(image, sample_y) else {
        return;
    };
    let prior = layers
        .outgoing
        .and_then(|(old, a, g)| Some((ArtworkRow::new(old, sample_y)?, a, g)));
    let dy2 = dy * dy;
    let limit = 0.9025 - dy2;
    for (channels, &(dx2, sample)) in scanline.iter_mut().zip(artwork_columns) {
        let Some(sample) = sample.filter(|_| dx2 < limit) else {
            continue;
        };
        let alpha = layers.alpha * mask.opacity((dx2 + dy2).sqrt()) / 255.0;
        if let Some((previous, old_opacity, old_gain)) = &prior {
            blend_backdrop_px(
                channels,
                previous.sample(sample),
                (alpha * old_opacity * (1.0 - layers.fade), *old_gain),
            );
        }
        blend_backdrop_px(
            channels,
            line.sample(sample),
            (alpha * opacity * layers.fade, gain),
        );
    }
}

impl Renderer {
    fn backdrop_mask(&mut self, mask: &BackdropMask, layers: &BackdropLayers<'_>) {
        let [x, mid, w, h] = mask.rect;
        let image = layers.current.0;
        let y = mid - h * 0.5;
        let mut clip = self.clip(x, y, (w, h));
        clip.left = clip.left.max(layers.clip.left);
        clip.right = clip.right.min(layers.clip.right);
        clip.top = clip.top.max(layers.clip.top);
        clip.bottom = clip.bottom.min(layers.clip.bottom);
        if clip.left >= clip.right || clip.top >= clip.bottom {
            return;
        }
        self.extend_last_bounds(clip);
        let scale = self.scale;
        self.artwork_columns.clear();
        for col in clip.left..clip.right {
            let sample_x = ((f64::from(col) + 0.5) / scale - x) / w;
            let dx = (sample_x - mask.center.0) / mask.radius;
            self.artwork_columns
                .push((dx * dx, ArtworkSample::new(sample_x, image.width())));
        }
        let stride = self.surface.width() as usize;
        let (left, right) = (clip.left as usize, clip.right as usize);
        let cols = &self.artwork_columns;
        let pixels = self.surface.as_mut().as_chunks_mut::<4>().0;
        for_each_shell_row(
            pixels,
            (stride, right - left),
            clip.top..clip.bottom,
            |row, full_line| {
                let sample_y = ((f64::from(row) + 0.5) / scale - y) / h;
                backdrop_row_paint(&mut full_line[left..right], cols, mask, (layers, sample_y));
            },
        );
    }

    fn media(&mut self, frame: &Frame, top: f64, view: &MainView) -> super::Result<()> {
        let player = &view.playback;
        let blur = view.settings.enable_blur_effects;
        // ExpandedContent tracks the live width tween when settled and stays at its rest width during morphs.
        let left = (f64::from(WIDTH) - media_content_width(frame, view)) / 2.0 + frame.media_x;
        let y = top + frame.content_y + if self.island { 3.5 } else { 0.0 };
        self.thumbnail(frame, (&player.artwork, blur), (left + 63.0, y + 78.5));
        let text_y = y + frame.playback_y + 24.735;
        let opacity = frame.content_alpha * frame.playback_alpha;
        let start = left + TRACK_LEFT;
        let pose = &frame.transport;
        if player.active() {
            self.track((start, text_y), player, (opacity, pose))?;
        } else {
            self.empty_labels(
                (start, text_y),
                (opacity, pose.seek_hover),
                frame.idle_shimmer,
            );
        }
        let fraction = pose.seek_fraction.unwrap_or_else(|| player.fraction());
        let (transport_w, progress_w, _) = frame.collapse_waves.unwrap_or((1.0, 1.0, 1.0));
        self.progress_bar(
            (start, text_y + 57.0),
            (opacity * progress_w, fraction),
            pose,
        );
        self.transport(
            (start, text_y + 93.53),
            (opacity * transport_w, player.snapshot.is_playing, blur),
            pose,
        );
        Ok(())
    }

    fn spectrum_skin_cacheable(&self, frame: &Frame) -> bool {
        if !self.glass_enabled() {
            return frame.glow <= 1e-6 && self.fill == [0; 3] && self.border.is_none();
        }
        !frame.morphing
            && frame.content_alpha <= 0.0
            && frame.nav_alpha <= 0.0
            && frame.timer_alpha <= 0.0
            && frame.mixer_alpha <= 0.0
            && frame.tray_alpha <= 0.0
            && frame.camera_alpha <= 0.0
            && frame.usage_alpha <= 0.0
            && frame.idle_alpha <= 0.0
            && frame.notification.is_none()
            && frame.device.is_none()
            && frame.focus_ring.is_none()
            && frame.handoff.is_none()
    }

    fn spectrum_cacheable(&self, frame: &Frame, view: &MainView) -> bool {
        let Some(pose) = frame.music else {
            return false;
        };
        let radius_ok = frame.radius <= 20.0
            || (!self.island
                && frame.compact_hover.active()
                && frame.radius <= 24.0
                && frame.height >= 50.0);
        pose.alpha >= 1.0
            && pose.cover_alpha >= 1.0
            && !pose.hide_cover
            && !pose.transformed()
            && frame.peek.is_none()
            && frame.volume.is_none()
            && !view.music.thumb_hover_animating(frame.now)
            && frame.cover_elapsed >= 820.0
            && !view.playback.artwork.animating()
            && !view.playback.artwork.pending_blur_active()
            && frame.privacy.is_none()
            && frame.flying_cover.is_none()
            && frame.island_morph.is_none()
            && frame.compact_hover_dx.abs() <= 1e-6
            && frame.shell_bounce_delta.abs() <= 1e-6
            && frame.completion_restore.is_none()
            && self.spectrum_skin_cacheable(frame)
            && frame.width >= 80.0
            && frame.height >= 30.0
            && radius_ok
    }

    fn spectrum_region_matches(
        &self,
        region: &SpectrumRegion,
        frame: &Frame,
        view: &MainView,
    ) -> bool {
        let color = frame.transport.palette.visualizer_ink;
        self.spectrum_cacheable(frame, view)
            && without_timestamps(*frame) == without_timestamps(region.frame)
            && region.revision == view.playback.artwork.revision
            && region.color == color
            && region.glass_revision == self.glass_revision
            && region.glass_shadow_fade == frame.glass_shadow_fade.to_bits()
            && region.shadow == self.uses_content_shadow(frame)
            && (!self.glass_enabled() || !region.base_ink.is_empty())
            && (!region.shadow || !region.backdrop.is_empty())
    }

    fn restore_spectrum_base(&mut self, region: &SpectrumRegion) -> super::Result<()> {
        let clip = region.clip;
        if self.glass_enabled() {
            if !region.base_ink.restore_subrect(&mut self.surface, clip) {
                return Err("spectrum glass base patch mismatch".into());
            }
            return Ok(());
        }
        self.paint_plain_base(clip);
        Ok(())
    }

    fn paint_plain_base(&mut self, clip: Clip) {
        let stride = self.surface.width() as usize;
        let (pixels, _) = self.surface.as_mut().as_chunks_mut::<4>();
        for row in clip.top..clip.bottom {
            let start = row as usize * stride;
            pixels[start + clip.left as usize..start + clip.right as usize].fill([0, 0, 0, 255]);
        }
    }

    fn paint_spectrum_fast(
        &mut self,
        region: &SpectrumRegion,
        frame: &Frame,
        view: &MainView,
    ) -> super::Result<()> {
        let clip = region.clip;
        let color = frame.transport.palette.visualizer_ink;
        self.restore_spectrum_base(region)?;
        view.music.bars.draw(
            Target {
                image: &mut self.surface,
                clip,
                origin: region.origin,
                scale: self.scale,
                opacity: 1.0,
            },
            ((1.0, 1.0), color),
            view.music.feedback(),
        )?;
        let top = self.shell_top(frame);
        self.dirty = if region.shadow {
            self.finish_shadowed_patch(frame, (top, region.shell_clip, clip), &region.backdrop)?
        } else if self.glass_enabled() {
            self.finish_glass_shell_clip(frame, top, clip);
            clip
        } else {
            clip
        };
        Ok(())
    }

    fn redraw_spectrum(&mut self, frame: &Frame, view: &MainView) -> super::Result<bool> {
        let Some(region) = self.spectrum.take() else {
            return Ok(false);
        };
        if !self.spectrum_region_matches(&region, frame, view) {
            return Ok(false);
        }
        self.paint_spectrum_fast(&region, frame, view)?;
        self.spectrum = Some(region);
        Ok(true)
    }

    fn compact_bars(
        &mut self,
        frame: &Frame,
        view: &MainView,
        ((x, y), axes, opacity): ((f64, f64), (f64, f64), f64),
    ) -> super::Result<()> {
        if opacity <= 0.0 {
            return Ok(());
        }
        let (scale_x, scale_y) = axes;
        let clip = self.clip(x - 1.0, y - 9.5, (20.0 * scale_x + 2.0, 19.0));
        let origin = (x, y - 8.5 * scale_y);
        self.cache_spectrum(frame, view, (clip, origin));
        let target = Target {
            image: &mut self.surface,
            clip,
            origin,
            scale: self.scale,
            opacity,
        };
        let color = frame.transport.palette.visualizer_ink;
        view.music
            .bars
            .draw(target, (axes, color), view.music.feedback())
    }

    fn compact_cover_bounds(
        frame: &Frame,
        top: f64,
        geom: crate::compact_music::CompactGeometry,
    ) -> CoverBounds {
        let left = (f64::from(WIDTH) - frame.width) * 0.5;
        CoverBounds {
            center: (left + geom.cover_center.0, top + geom.cover_center.1),
            half: 11.0,
            radius: frame.compact_hover.cover_radius,
            axes: geom.axes,
        }
    }

    fn compact_title(
        &mut self,
        frame: &Frame,
        (left, top): (f64, f64),
        view: &MainView,
    ) -> super::Result<()> {
        if frame.compact_hover.info_alpha <= 0.001 {
            return Ok(());
        }
        let clip = self.clip(left, top, (frame.width, frame.height));
        let font = cached_bold_font(&mut self.compact_title_font, self.dpi)?;
        let target = Target {
            image: &mut self.surface,
            clip,
            origin: (left, top),
            scale: self.scale,
            opacity: 1.0,
        };
        view.paint_compact_title(frame, target, font)
    }

    fn compact_music(&mut self, frame: &Frame, top: f64, view: &MainView) -> super::Result<()> {
        let Some(pose) = frame.music else {
            return Ok(());
        };
        let bars_alpha = frame.volume.map_or(pose.alpha, |hud| hud.visualizer_alpha);
        if pose.alpha <= 0.0 && pose.cover_alpha <= 0.0 && bars_alpha <= 0.0 {
            return Ok(());
        }
        let top = top + frame.completion_restore.map_or(0.0, |r| r.y);
        self.draw_compact_music_layers((frame, view), (top, pose, bars_alpha))
    }

    fn blurred_cover_clip(
        &self,
        frame: &Frame,
        (bounds, shell_clip): (CoverBounds, Clip),
        radii: [i32; 3],
    ) -> Clip {
        let pad = f64::from(radii[0] + radii[1] + radii[2]) / self.scale + 2.0;
        let scale = frame.music.map_or(1.0, |p| p.cover_scale) * frame.compact_hover.cover_scale;
        let (hw, hh) = (
            bounds.half * scale * bounds.axes.0 + pad,
            bounds.half * scale * bounds.axes.1 + pad,
        );
        let area = self.clip(
            bounds.center.0 - hw,
            bounds.center.1 - hh,
            (hw * 2.0, hh * 2.0),
        );
        Clip {
            left: area.left.max(shell_clip.left),
            top: area.top.max(shell_clip.top),
            right: area.right.min(shell_clip.right),
            bottom: area.bottom.min(shell_clip.bottom),
        }
    }

    fn draw_blurred_compact_cover(
        &mut self,
        (frame, view): (&Frame, &MainView),
        (bounds, shell_clip): (CoverBounds, Clip),
        radii: [i32; 3],
    ) {
        let clip = self.blurred_cover_clip(frame, (bounds, shell_clip), radii);
        let (cw, ch) = (
            clip.right.saturating_sub(clip.left),
            clip.bottom.saturating_sub(clip.top),
        );
        if cw == 0 || ch == 0 {
            return;
        }
        let local = CoverBounds {
            center: (
                bounds.center.0 - f64::from(clip.left) / self.scale,
                bounds.center.1 - f64::from(clip.top) / self.scale,
            ),
            ..bounds
        };
        let mut patch = std::mem::replace(&mut self.patch_scratch, RgbaImage::new(0, 0));
        reuse_rgba_scratch(&mut patch, (cw, ch));
        let saved_clip = self.active_clip.take();
        std::mem::swap(&mut self.surface, &mut patch);
        self.compact_cover((frame, view), local, 0.0);
        std::mem::swap(&mut self.surface, &mut patch);
        self.active_clip = saved_clip;
        blur_rgba_layer(&mut patch, &mut self.blur_scratch, radii);
        composite_over(&mut self.surface, &patch, (clip.left, clip.top), true);
        self.patch_scratch = patch;
    }

    fn draw_compact_music_layers(
        &mut self,
        (frame, view): (&Frame, &MainView),
        (top, pose, bars_alpha): (f64, crate::compact_music::Pose, f64),
    ) -> super::Result<()> {
        let Some(geom) = crate::compact_music::compact_geometry(frame, self.island) else {
            return Ok(());
        };
        let (scale_x, scale_y) = geom.axes;
        let left = (f64::from(WIDTH) - frame.width) * 0.5;
        let y = self.music_center(frame, top, scale_y);
        let bounds = Self::compact_cover_bounds(frame, top, geom);
        let cover_alpha = pose.cover_alpha * frame.peek.map_or(1.0, |p| p.cover_alpha);
        if frame.flying_cover.is_none() && !pose.hide_cover && cover_alpha > 0.0 {
            let blur =
                volume_cover_blur(frame, pose.cover_alpha, view.settings.enable_blur_effects);
            if let Some(radii) = volume_blur_radii(blur, self.scale) {
                let shell_clip = self.clip(left, top, (frame.width, frame.height));
                self.draw_blurred_compact_cover((frame, view), (bounds, shell_clip), radii);
            } else {
                self.compact_cover((frame, view), bounds, blur);
            }
            let pin_scale =
                frame.compact_hover.cover_scale * pose.cover_scale * frame.transport.pin_scale;
            self.media_pin(bounds, frame.pin, (cover_alpha, pin_scale));
        }
        if pose.alpha > 0.0 {
            if let Some(peek) = frame.peek.filter(|peek| peek.text_alpha > 0.0) {
                let x = left + (geom.inset + peek.text_x) * peek.axes.0;
                self.copied_label(frame, (top, x), peek)?;
            }
            self.compact_title(frame, (left, top), view)?;
        }
        let x = left + frame.width - (geom.inset + 16.0) * scale_x;
        self.compact_bars(frame, view, ((x, y), (scale_x, scale_y), bars_alpha))
    }

    fn music_center(&self, frame: &Frame, top: f64, sy: f64) -> f64 {
        top + crate::compact_music::compact_row_center_y(frame, self.island, sy)
    }

    fn copied_label_text(&mut self) -> &str {
        let locale = &self.locale;
        self.copied_text
            .get_or_insert_with(|| {
                locale
                    .get("clipboard.copied")
                    .trim_start_matches(['✓', ' '])
                    .to_owned()
            })
            .as_str()
    }

    fn copied_label(
        &mut self,
        frame: &Frame,
        (top, x): (f64, f64),
        peek: crate::compact_music::PeekPose,
    ) -> super::Result<()> {
        let clip = self.clip(
            (f64::from(WIDTH) - frame.width) * 0.5,
            top,
            (frame.width, frame.height),
        );
        let ((sx, sy), start) = (peek.axes, x * self.scale);
        let y = if self.island {
            self.music_center(frame, top, sy) + 2.0 * sy
        } else {
            top + 15.75 * sy
        };
        let _ = self.copied_label_text();
        let value = self.copied_text.as_deref().unwrap_or("");
        let font = match self.copied_font.as_mut() {
            Some(font) => font,
            None => self
                .copied_font
                .insert(Font::animated(self.dpi, crate::text::Weight::Semibold)?),
        };
        let label = font.projected_ref(value, 11.0, (start - start.floor(), sx, sy))?;
        let center = (start.floor() + label.advance * 0.5) / self.scale;
        Target {
            image: &mut self.surface,
            clip,
            origin: (0.0, 0.0),
            scale: self.scale,
            opacity: peek.text_alpha,
        }
        .draw_label(label, (center, y), [255; 3])
    }

    fn cache_spectrum(
        &mut self,
        frame: &Frame,
        view: &MainView,
        (clip, origin): (Clip, (f64, f64)),
    ) {
        if !self.spectrum_cacheable(frame, view) {
            return;
        }
        let glass = self.glass_enabled();
        let shell_clip = if glass {
            self.shell_clip(frame, self.shell_top(frame))
        } else {
            Clip::default()
        };
        if glass && !clip_contains(shell_clip, clip) {
            return;
        }
        let mut base_ink = GlassPatch::default();
        if glass {
            base_ink.capture(&self.surface, clip);
        }
        self.spectrum = Some(SpectrumRegion {
            frame: *frame,
            revision: view.playback.artwork.revision,
            glass_revision: self.glass_revision,
            glass_shadow_fade: frame.glass_shadow_fade.to_bits(),
            shadow: self.uses_content_shadow(frame),
            color: frame.transport.palette.visualizer_ink,
            clip,
            shell_clip,
            origin,
            base_ink,
            backdrop: GlassPatch::default(),
        });
    }

    fn ensure_blurred_cover(
        &mut self,
        image: &RgbaImage,
        dip_radius: f64,
        display_size: f64,
    ) -> Option<usize> {
        let key = blur_cover_key(image, dip_radius, display_size, self.scale)?;
        if self.blurred_covers[0]
            .as_ref()
            .is_some_and(|c| c.key == key)
        {
            return Some(0);
        }
        if self.blurred_covers[1]
            .as_ref()
            .is_some_and(|c| c.key == key)
        {
            self.blurred_covers.swap(0, 1);
            return Some(0);
        }
        let mut copy = prepare_blurred_cover_source(
            self.blurred_covers[1].take().map(|old| old.image),
            image,
            (key.dst_width, key.dst_height),
        )?;
        blur_cover_into(&mut copy, &mut self.blur_scratch, key.radius)?;
        self.blurred_covers[1] = Some(BlurredCover { key, image: copy });
        self.blurred_covers.swap(0, 1);
        Some(0)
    }

    fn draw_cover_blurred(
        &mut self,
        (image, dip_radius, display_size): (&RgbaImage, f64, f64),
        bounds: CoverBounds,
        pose: (f64, f64, f64),
    ) {
        if let Some(slot) = self.ensure_blurred_cover(image, dip_radius, display_size)
            && let Some(cached) = self.blurred_covers[slot].take()
        {
            self.cover(&cached.image, bounds, pose);
            self.blurred_covers[slot] = Some(cached);
        } else {
            self.cover(image, bounds, pose);
        }
    }

    fn compact_cover(
        &mut self,
        (frame, view): (&Frame, &MainView),
        bounds: CoverBounds,
        volume_blur: f64,
    ) {
        if frame.flying_cover.is_some() {
            return;
        }
        let Some(pose) = frame.music else { return };
        if pose.hide_cover {
            return;
        }
        let opacity = pose.cover_alpha * frame.peek.map_or(1.0, |peek| peek.cover_alpha);
        if opacity <= 0.0 {
            return;
        }
        let cover_scale = frame.compact_hover.cover_scale * pose.cover_scale;
        let artwork = &view.playback.artwork;
        let live_blur = view.settings.enable_blur_effects;
        let (out_blur, in_blur) = compact_cover_blurs(frame, artwork, volume_blur, live_blur);
        let (outgoing, incoming) = super::artwork::transition(frame.cover_elapsed);
        for (image, (alpha, zoom), radius) in [
            (&artwork.previous, outgoing, out_blur),
            (&artwork.current, incoming, in_blur),
        ] {
            if let Some(image) = image {
                self.draw_cover_blurred(
                    (image, radius, 22.0),
                    bounds,
                    (cover_scale, alpha * opacity, zoom),
                );
            }
        }
        if self.glass_enabled() && (artwork.current.is_some() || artwork.previous.is_some()) {
            self.cover_rim(bounds, (cover_scale, opacity));
        }
    }

    fn empty_thumbnail(
        &mut self,
        frame: &Frame,
        (artwork, blur): (&super::artwork::Artwork, bool),
        (bounds, alpha): (CoverBounds, f64),
    ) {
        if let Some((old, exit_alpha, exit_scale, blur_r)) = artwork.exit_pose(frame.now) {
            self.draw_cover_blurred(
                (old, if blur { blur_r } else { 0.0 }, 102.0),
                bounds,
                (frame.cover_scale, exit_alpha * alpha, exit_scale),
            );
        }
        let fallback_alpha = alpha * artwork.fallback_alpha(frame.now);
        if fallback_alpha > 0.001 {
            self.tile(
                Tile::icon(7).transform(frame.cover_scale, 0.0),
                bounds.center,
                fallback_alpha,
            );
        }
    }

    fn thumbnail_images(
        &mut self,
        frame: &Frame,
        (artwork, blur): (&super::artwork::Artwork, bool),
        (bounds, alpha): (CoverBounds, f64),
    ) {
        let Some(image) = &artwork.current else {
            self.empty_thumbnail(frame, (artwork, blur), (bounds, alpha));
            return;
        };
        let art_blur = if blur {
            artwork.out_blur_radius(frame.now, false)
        } else {
            0.0
        };
        let (outgoing, incoming) = super::artwork::transition(frame.cover_elapsed);
        if let Some(old) = &artwork.previous {
            self.draw_cover_blurred(
                (old, art_blur, 102.0),
                bounds,
                (frame.cover_scale, outgoing.0 * alpha, outgoing.1),
            );
        }
        let current_blur = if artwork.previous.is_none() && artwork.pending_blur_active() {
            art_blur
        } else {
            0.0
        };
        self.draw_cover_blurred(
            (image, current_blur, 102.0),
            bounds,
            (frame.cover_scale, incoming.0 * alpha, incoming.1),
        );
    }

    fn thumbnail(
        &mut self,
        frame: &Frame,
        (artwork, blur): (&super::artwork::Artwork, bool),
        center: (f64, f64),
    ) {
        let alpha = frame.content_alpha * frame.cover_alpha;
        let bounds = CoverBounds {
            center,
            half: 51.0,
            radius: 14.0,
            axes: (1.0, 1.0),
        };
        if frame.flying_cover.is_none() {
            self.thumbnail_images(frame, (artwork, blur), (bounds, alpha));
            if self.glass_enabled() {
                self.thumbnail_rim(center, frame.cover_scale, alpha);
            }
            if frame.pip_alpha > 0.001 {
                self.draw_pip_badge(bounds, alpha * frame.pip_alpha, frame.cover_scale);
            }
            let pin_zoom = frame.cover_scale * frame.transport.pin_scale;
            self.media_pin(bounds, frame.pin, (alpha, pin_zoom));
        }
    }

    fn draw_pip_badge(&mut self, bounds: CoverBounds, opacity: f64, zoom: f64) {
        if opacity <= 0.001 || zoom <= 0.01 {
            return;
        }
        let w = 26.0 * zoom;
        let h = 15.0 * zoom;
        let x = bounds.center.0 - (bounds.half - 6.0) * zoom;
        let y = bounds.center.1 + (bounds.half - 6.0) * zoom - h;
        let clip = self.clip(x - 1.0, y - 1.0, (w + 2.0, h + 2.0));
        let font = match &mut self.media_font {
            Some(font) => font,
            None => match Font::new(self.dpi) {
                Ok(font) => self.media_font.insert(font),
                Err(_) => return,
            },
        };
        let target = Target {
            image: &mut self.surface,
            clip,
            origin: (0.0, 0.0),
            scale: self.scale,
            opacity: opacity * 0.72,
        };
        let mut canvas = crate::canvas::Canvas { target, font };
        canvas.fill([x, y, w, h], 5.0 * zoom, [0; 3]);
        canvas.target.opacity = opacity;
        crate::menu_motion::draw_curved_rim(
            &mut canvas,
            [x, y, w, h],
            (5.0 * zoom, 0.75),
            (crate::canvas::WHITE, 0.22),
        );
        let _ = canvas.label("PiP", (x + w * 0.5, y + h * 0.5), (9.0, [255; 3]));
    }

    const PIN_POINTS: [(f64, f64); 25] = [
        (6.0, 3.0),
        (5.25, 3.25),
        (5.0, 4.0),
        (5.25, 4.75),
        (6.0, 5.0),
        (7.0, 5.0),
        (7.0, 9.0),
        (4.5, 11.5),
        (4.125, 12.125),
        (4.0, 13.0),
        (9.0, 13.0),
        (9.0, 17.0),
        (10.0, 19.0),
        (11.0, 17.0),
        (11.0, 13.0),
        (16.0, 13.0),
        (15.875, 12.125),
        (15.5, 11.5),
        (13.0, 9.0),
        (13.0, 5.0),
        (14.0, 5.0),
        (14.75, 4.75),
        (15.0, 4.0),
        (14.75, 3.25),
        (14.0, 3.0),
    ];

    fn media_pin(&mut self, bounds: CoverBounds, reveal: f64, (opacity, zoom): (f64, f64)) {
        let t = ((bounds.half - 11.0) / 40.0).clamp(0.0, 1.0);
        self.paint_pin(bounds, reveal, (opacity, zoom, 12.0 + 6.0 * t));
    }

    fn paint_pin(
        &mut self,
        bounds: CoverBounds,
        reveal: f64,
        (opacity, zoom, base_size): (f64, f64, f64),
    ) {
        if reveal <= 0.0 || opacity <= 0.0 || base_size <= 0.0 {
            return;
        }
        // MediaPinBadge.cs anchors the pin outside the rounded thumbnail clip.
        let t = ((bounds.half - 11.0) / 40.0).clamp(0.0, 1.0);
        let offset = (bounds.half - 2.0 - t) * zoom;
        let center = (
            bounds.center.0 + offset * bounds.axes.0,
            bounds.center.1 + offset * bounds.axes.1,
        );
        let size = base_size * (0.8 + 0.2 * reveal) * zoom;
        let (sin, cos) = (23.0 + 12.0 * reveal).to_radians().sin_cos();
        let mut coords = [0.0; Self::PIN_POINTS.len() * 2];
        for (dst, (x, y)) in coords
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(Self::PIN_POINTS)
        {
            let (x, y) = (x - 10.0, y - 10.0);
            dst[0] = 12.0 + x * cos - y * sin;
            dst[1] = 12.0 + x * sin + y * cos;
        }
        let clip = self.clip(center.0 - 14.0, center.1 - 14.0, (28.0, 28.0));
        let shape = &mut self.pin_shape[0];
        shape.clear();
        shape.extend_from_slice(&coords);
        let mut target = Target {
            clip,
            image: &mut self.surface,
            opacity: opacity * reveal,
            origin: (0.0, 0.0),
            scale: self.scale,
        };
        crate::settings_view::paint_media_pin(&mut target, &self.pin_shape, center, size);
    }

    fn cover_rim(&mut self, bounds: CoverBounds, (zoom, opacity): (f64, f64)) {
        let (cx, cy) = bounds.center;
        let (sx, sy) = bounds.axes;
        if opacity <= 0.0 || zoom <= 0.0 || sx <= 0.0 || sy <= 0.0 {
            return;
        }
        let half = bounds.half * zoom;
        let radius = bounds.radius * zoom;
        let columns = self.columns(cx - half * sx - 1.0, cx + half * sx + 1.0);
        for row in self.rows(cy - half * sy - 1.0, cy + half * sy + 1.0) {
            let dy = (((f64::from(row) + 0.5) / self.scale - cy) / sy).abs() - half + radius;
            for col in columns.clone() {
                let dx = (((f64::from(col) + 0.5) / self.scale - cx) / sx).abs() - half + radius;
                if dx.min(dy) <= 0.0 && dx.max(dy) < radius - zoom * 0.5 - 0.5 / self.scale {
                    continue;
                }
                let distance = dx.max(dy).min(0.0) + dx.max(0.0).hypot(dy.max(0.0));
                let outer = 0.5 + (radius - distance) * self.scale;
                let inner = outer - 0.5 * zoom * self.scale;
                let coverage = outer.clamp(0.0, 1.0) - inner.clamp(0.0, 1.0);
                let alpha = (38.0 / 255.0) * opacity * coverage;
                glass_ink(self.surface.get_pixel_mut(col, row), [255; 3], alpha, alpha);
            }
        }
    }

    fn thumbnail_rim(&mut self, center: (f64, f64), zoom: f64, opacity: f64) {
        self.cover_rim(
            CoverBounds {
                center,
                half: 51.0,
                radius: 14.0,
                axes: (1.0, 1.0),
            },
            (zoom, opacity),
        );
    }

    fn cover_columns(
        &mut self,
        columns: std::ops::Range<u32>,
        (cx, sx, half, radius): (f64, f64, f64, f64),
        (width, source): (f64, u32),
    ) {
        self.artwork_columns.clear();
        let limit = width * 0.5 + 0.5 / (sx * self.scale);
        for col in columns {
            let dx = ((f64::from(col) + 0.5) / self.scale - cx) / sx;
            let x = (dx.abs() - half + radius).max(0.0);
            let sample = (dx.abs() < limit)
                .then(|| ArtworkSample::clamped(0.5 + dx / width, source))
                .flatten();
            self.artwork_columns.push((x * x, sample));
        }
    }

    fn cover_row(
        &mut self,
        (line, columns, row): (&ArtworkRow<'_>, std::ops::Range<u32>, u32),
        (cx, sx, width): (f64, f64, f64),
        (y2, img_y, radius, opacity): (f64, f64, f64, f64),
    ) {
        let interior_clip = (0.5 + radius * self.scale).clamp(0.0, 1.0);
        for (col, &(x2, sample)) in columns.zip(&self.artwork_columns) {
            let Some(sample) = sample else { continue };
            let dx_abs = (((f64::from(col) + 0.5) / self.scale - cx) / sx).abs();
            let img_x = (0.5 + (width * 0.5 - dx_abs) * sx * self.scale).clamp(0.0, 1.0);
            let r2 = x2 + y2;
            let clip = if r2 == 0.0 {
                interior_clip
            } else {
                (0.5 + (radius - r2.sqrt()) * self.scale).clamp(0.0, 1.0)
            };
            blend_artwork(
                self.surface.get_pixel_mut(col, row),
                line.sample(sample),
                clip.min(img_x).min(img_y) * opacity,
            );
        }
    }

    fn cover(
        &mut self,
        image: &RgbaImage,
        bounds: CoverBounds,
        (scale, opacity, zoom): (f64, f64, f64),
    ) {
        let ((cx, cy), (sx, sy)) = (bounds.center, bounds.axes);
        if opacity <= 0.0 || scale <= 0.0 || sx <= 0.0 || sy <= 0.0 || zoom <= 0.0 {
            return;
        }
        // On track changes only the image inside the rounded clip zooms.
        let (half, radius) = (bounds.half * scale, bounds.radius * scale);
        let factor = half * 2.0 * zoom / f64::from(image.width().max(image.height()));
        let (w, h) = (
            f64::from(image.width()) * factor,
            f64::from(image.height()) * factor,
        );
        let pad = 0.5 / self.scale;
        let cols = self.columns(cx - half * sx - pad, cx + half * sx + pad);
        self.cover_columns(cols.clone(), (cx, sx, half, radius), (w, image.width()));
        for row in self.rows(cy - half * sy - pad, cy + half * sy + pad) {
            let dy = ((f64::from(row) + 0.5) / self.scale - cy) / sy;
            let img_y = (0.5 + (h * 0.5 - dy.abs()) * sy * self.scale).clamp(0.0, 1.0);
            let Some(line) = (img_y > 0.0)
                .then(|| ArtworkRow::clamped(image, 0.5 + dy / h))
                .flatten()
            else {
                continue;
            };
            let y2 = (dy.abs() - half + radius).max(0.0).powi(2);
            self.cover_row(
                (&line, cols.clone(), row),
                (cx, sx, w),
                (y2, img_y, radius, opacity),
            );
        }
    }

    fn draw_media_text_row(
        target: &mut Target<'_>,
        font: &mut Font,
        (text, out_text): (&str, Option<&str>),
        (size, y_off, ink, pose): (f32, f64, [u8; 3], crate::media::TextRowPose),
    ) -> super::Result<()> {
        let base_opacity = target.opacity;
        if let Some(out) = pose.outgoing
            && let Some(prev) = out_text
            && out.alpha > 0.001
        {
            target.opacity = base_opacity * out.alpha;
            let label = font.label(prev, size)?;
            let cx = label.advance / (2.0 * target.scale) + out.x;
            target.draw_label_faded(label, ((cx, y_off), out.fade), ink)?;
        }
        if !text.is_empty() && pose.incoming.alpha > 0.001 {
            target.opacity = base_opacity * pose.incoming.alpha;
            let label = font.label(text, size)?;
            let cx = label.advance / (2.0 * target.scale) + pose.incoming.x;
            target.draw_label_faded(label, ((cx, y_off), pose.incoming.fade), ink)?;
        }
        target.opacity = base_opacity;
        Ok(())
    }

    fn draw_media_times(
        target: &mut Target<'_>,
        font: &mut Font,
        (position, duration): (&str, &str),
        pose: &crate::media::TransportPose,
    ) -> super::Result<()> {
        let time_y = 76.0 + 3.0 * pose.seek_hover;
        let ink = crate::motion::blend_rgb(pose.palette.time_ink, [255; 3], 0.35 * pose.seek_hover);
        let scale = 1.0 + 0.22 * pose.seek_hover;
        for (text, right) in [(position, false), (duration, true)] {
            if text.is_empty() {
                continue;
            }
            if (scale - 1.0).abs() <= 1e-6 {
                let label = font.label(text, 10.5)?;
                let half = label.advance / (2.0 * target.scale);
                let cx = if right { TRACK_WIDTH - half } else { half };
                target.draw_label(label, (cx, time_y), ink)?;
            } else {
                let label = font.projected_ref(text, 10.5, (0.0, scale, scale))?;
                let half = label.advance / (2.0 * target.scale);
                let cx = if right { TRACK_WIDTH - half } else { half };
                target.draw_label(label, (cx, time_y), ink)?;
            }
        }
        Ok(())
    }

    fn track(
        &mut self,
        (x, y): (f64, f64),
        player: &super::media::Playback,
        (opacity, pose): (f64, &crate::media::TransportPose),
    ) -> super::Result<()> {
        let glass = self.glass_enabled();
        if (glass || self.active_fill == [0; 3]) && opacity >= 1.0 {
            let strip = self.clip(x, y - 1.0, (TRACK_WIDTH, 48.0));
            self.text_strip
                .capture(&self.surface, ((x, y), strip), (pose.text, glass));
        }
        let clip = self.clip(x, y - 1.0, (TRACK_WIDTH, 92.0));
        let font = match &mut self.media_font {
            Some(font) => font,
            None => self.media_font.insert(Font::new(self.dpi)?),
        };
        let mut target = Target {
            image: &mut self.surface,
            origin: (x, y),
            scale: self.scale,
            clip,
            opacity,
        };
        let p = pose.palette;
        for (idx, size, offset, ink) in
            [(0, 14.0, 9.35, p.title_ink), (1, 11.0, 31.56, p.artist_ink)]
        {
            Self::draw_media_text_row(
                &mut target,
                font,
                (player.display_text(idx), player.outgoing_text(idx)),
                (size, offset, ink, pose.text[idx]),
            )?;
        }
        let (position, duration) = player.times();
        Self::draw_media_times(&mut target, font, (&position, &duration), pose)
    }

    fn empty_labels(
        &mut self,
        (start, text_y): (f64, f64),
        (opacity, seek_hover): (f64, f64),
        shimmer: Option<f64>,
    ) {
        let end = start + TRACK_WIDTH;
        let time_y = text_y + 66.0 + 3.0 * seek_hover;
        let title_top = media_title_top(text_y, self.scale);
        let title_center = (start + LABEL / 2.0 - 2.0, title_top + 12.0);
        if let Some(phase) = shimmer {
            self.draw_shimmer_title(title_center, opacity, phase);
        } else {
            self.tile(Tile::label(0), title_center, opacity);
        }
        for (index, x, top) in [
            (1, start, text_y + 24.0),
            (2, start, time_y),
            (2, end - 22.906_667, time_y),
        ] {
            self.tile(
                Tile::label(index),
                (x + LABEL / 2.0 - 2.0, top + 12.0),
                opacity,
            );
        }
    }

    fn shimmer_gain(u: f64, sweep: f64) -> f64 {
        let dist = ((u - sweep) / 0.24).abs();
        let band = if dist < 1.0 {
            0.5 + 0.5 * (dist * std::f64::consts::PI).cos()
        } else {
            0.0
        };
        0.65 + 0.35 * band
    }

    fn draw_shimmer_title(&mut self, (cx, cy): (f64, f64), opacity: f64, phase: f64) {
        let Some(glyphs) = main_atlas_or_report() else {
            return;
        };
        let tile = Tile::label(0);
        let (columns, scanlines) = self.tile_ranges(glyphs, tile, (cx, cy));
        let step = 1.0 / self.scale;
        self.sample_columns.clear();
        for col in columns.clone() {
            let x = f64::from(col) / self.scale - cx;
            self.sample_columns
                .push(atlas_samples(x, step, tile.width, tile.source_x));
        }
        let stride = glyphs.atlas.width() as usize;
        let atlas = glyphs.atlas.as_raw();
        let sweep = -0.3 + phase * 1.6;
        let left_x = cx - tile.width * 0.5;
        for row in scanlines {
            let y = f64::from(row) / self.scale - cy;
            let rows = atlas_samples(y, step, tile.height, tile.source_y).map(|r| r * stride);
            for (col, offsets) in columns.clone().zip(&self.sample_columns) {
                let sum = atlas_sum(atlas, rows, offsets);
                if sum == 0 {
                    continue;
                }
                let u = (f64::from(col) / self.scale - left_x) / tile.width;
                let gain = Self::shimmer_gain(u, sweep);
                let coverage = f64::from(sum) * opacity * gain / (16.0 * 255.0);
                let glass_alpha = self.glass_enabled().then_some((coverage, true));
                tile.paint(self.surface.get_pixel_mut(col, row), coverage, glass_alpha);
            }
        }
    }

    fn transport(
        &mut self,
        (start, y): (f64, f64),
        (opacity, playing, blur_effects): (f64, bool, bool),
        pose: &crate::media::TransportPose,
    ) {
        let alpha = opacity * (1.0 - 0.55 * pose.seek_hover);
        if alpha <= 0.0 {
            return;
        }
        if blur_effects && pose.seek_hover > 0.01 {
            let mut radii = [0; 3];
            let sigma = (4.0 * pose.seek_hover * self.scale) / 3.0;
            if vnotch_core::glass::gaussian_box_radii(sigma, 3, &mut radii).is_ok()
                && radii.iter().any(|&r| r > 0)
            {
                self.draw_blurred_transport((start, y), (alpha, playing, radii), pose);
                return;
            }
        }
        self.draw_transport_icons((start, y), (alpha, playing, true), pose);
    }

    fn draw_blurred_transport(
        &mut self,
        (start, y): (f64, f64),
        (alpha, playing, radii): (f64, bool, [i32; 3]),
        pose: &crate::media::TransportPose,
    ) {
        let mut dst_x = crate::canvas::pixel_bound(((start - 12.0) * self.scale).floor());
        let mut dst_y = crate::canvas::pixel_bound(((y - 17.0) * self.scale).floor());
        let mut right = crate::canvas::pixel_bound(((start + 192.0) * self.scale).ceil())
            .min(self.surface.width());
        let mut bottom =
            crate::canvas::pixel_bound(((y + 17.0) * self.scale).ceil()).min(self.surface.height());
        if let Some(clip) = self.active_clip {
            dst_x = dst_x.max(clip.left);
            dst_y = dst_y.max(clip.top);
            right = right.min(clip.right);
            bottom = bottom.min(clip.bottom);
        }
        let (width, height) = (right.saturating_sub(dst_x), bottom.saturating_sub(dst_y));
        if width == 0 || height == 0 {
            return;
        }
        let mut layer = std::mem::replace(&mut self.patch_scratch, RgbaImage::new(0, 0));
        reuse_rgba_scratch(&mut layer, (width, height));
        let saved_clip = self.active_clip.take();
        std::mem::swap(&mut self.surface, &mut layer);
        let origin = (
            start - f64::from(dst_x) / self.scale,
            y - f64::from(dst_y) / self.scale,
        );
        self.draw_transport_icons(origin, (alpha, playing, false), pose);
        std::mem::swap(&mut self.surface, &mut layer);
        self.active_clip = saved_clip;
        fill_layer_alpha(&mut layer, pose.palette.title_ink);
        blur_rgba_layer(&mut layer, &mut self.blur_scratch, radii);
        let glass = self.glass_enabled();
        composite_over(&mut self.surface, &layer, (dst_x, dst_y), glass);
        self.patch_scratch = layer;
    }

    fn draw_transport_icons(
        &mut self,
        (start, y): (f64, f64),
        (alpha, playing, shadowed): (f64, bool, bool),
        pose: &crate::media::TransportPose,
    ) {
        let ink = pose.palette.title_ink;
        let morph = if pose.play_morph_animating {
            pose.play_morph
        } else {
            f64::from(playing)
        };
        self.draw_skip_button(
            (8, ink, shadowed),
            (start + 16.0, y),
            (pose.scales[0], alpha, -pose.skip[0]),
        );
        self.draw_play_pause(
            (start + 89.5, y),
            (pose.scales[1], ink, shadowed),
            (alpha, morph),
        );
        self.draw_skip_button(
            (10, ink, shadowed),
            (start + 163.0, y),
            (pose.scales[2], alpha, pose.skip[1]),
        );
    }

    fn draw_skip_button(
        &mut self,
        (icon, ink, shadowed): (u32, [u8; 3], bool),
        (x, y): (f64, f64),
        (scale, opacity, signed_skip): (f64, f64, f64),
    ) {
        const SKIP_SLIDE: f64 = 220.0 * 16.0 / 512.0;
        let t = signed_skip.abs();
        if t <= 0.001 || t >= 0.999 {
            self.tile(
                Tile::icon(icon)
                    .tinted(ink)
                    .with_shadow(shadowed)
                    .transform(scale, 0.0),
                (x, y),
                opacity,
            );
            return;
        }
        let dir = signed_skip.signum();
        let half = 8.0 * scale;
        let base = Tile::icon(icon)
            .tinted(ink)
            .with_shadow(shadowed)
            .clipped_x(x - half, x + half)
            .transform(scale, 0.0);
        self.tile(base, (x + dir * SKIP_SLIDE * t, y), opacity * (1.0 - t));
        self.tile(base, (x - dir * SKIP_SLIDE * (1.0 - t), y), opacity * t);
    }

    fn draw_play_pause(
        &mut self,
        (x, y): (f64, f64),
        (scale, ink, shadowed): (f64, [u8; 3], bool),
        (opacity, morph): (f64, f64),
    ) {
        if morph < 0.999 {
            let play = 1.0 - morph;
            let zoom = scale * (0.3 + 0.7 * play);
            self.tile(
                Tile::icon(PLAY_ICON)
                    .tinted(ink)
                    .with_shadow(shadowed)
                    .transform(zoom, 0.0),
                (x, y),
                opacity * play,
            );
        }
        if morph > 0.001 {
            let zoom = scale * (0.3 + 0.7 * morph);
            self.tile(
                Tile::icon(9)
                    .tinted(ink)
                    .with_shadow(shadowed)
                    .transform(zoom, 0.0),
                (x, y),
                opacity * morph,
            );
        }
    }

    fn progress_bar(
        &mut self,
        (start, bar_y): (f64, f64),
        (opacity, fraction): (f64, f64),
        pose: &crate::media::TransportPose,
    ) {
        let radius = 2.0 + 3.0 * pose.seek_hover;
        let pad = TRACK_WIDTH * 0.02 * pose.seek_hover;
        let bar_start = start - pad;
        let bar_end = start + TRACK_WIDTH + pad;
        let length = (bar_end - bar_start) * fraction;
        let scale = self.scale;
        let glass = self.glass_enabled();
        for row in self.rows(bar_y - radius - 1.0, bar_y + radius + 1.0) {
            let dy = (f64::from(row) + 0.5) / scale - bar_y;
            for column in self.columns(bar_start - 1.0, bar_end + 1.0) {
                let x = (f64::from(column) + 0.5) / scale;
                let dx = x - x.clamp(bar_start + radius, bar_end - radius);
                let cov = (0.5 + (radius - (dx * dx + dy * dy).sqrt()) * scale).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                paint_progress_sample(
                    self.surface.get_pixel_mut(column, row),
                    (x - bar_start, length, scale),
                    (cov * opacity, glass),
                    pose,
                );
            }
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Float-to-u32 saturates negative bounds and the upper bound is clipped to the bitmap"
    )]
    fn rows(&self, from: f64, to: f64) -> std::ops::Range<u32> {
        let mut start = (from * self.scale) as u32;
        let mut end = ((to * self.scale).ceil() as u32).min(self.surface.height());
        if let Some(clip) = self.active_clip {
            start = start.max(clip.top);
            end = end.min(clip.bottom);
        }
        start.min(end)..end
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Float-to-u32 saturates negative bounds and the upper bound is clipped to the bitmap"
    )]
    fn columns(&self, from: f64, to: f64) -> std::ops::Range<u32> {
        let mut start = (from * self.scale) as u32;
        let mut end = ((to * self.scale).ceil() as u32).min(self.surface.width());
        if let Some(clip) = self.active_clip {
            start = start.max(clip.left);
            end = end.min(clip.right);
        }
        start.min(end)..end
    }

    fn tile(&mut self, tile: Tile, center: (f64, f64), opacity: f64) {
        if opacity <= 0.0 {
            return;
        }
        let Some(glyphs) = main_atlas_or_report() else {
            return;
        };
        if tile.angle.abs() < f64::EPSILON {
            self.aligned_tile((glyphs, tile), center, opacity);
        } else {
            self.rotated_tile((glyphs, tile), center, opacity);
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Only nonnegative coordinates inside the embedded 4x atlas reach get_pixel"
    )]
    fn rotated_tile_sum(
        (glyphs, tile): (&MainAtlas, Tile),
        (x, y, step): (f64, f64, f64),
        (sin, cos): (f64, f64),
        (max_x, max_y): (u32, u32),
    ) -> f64 {
        let (half_w, half_h) = (tile.width / 2.0, tile.height / 2.0);
        let mut sum = 0.0;
        for sy in [0.125, 0.375, 0.625, 0.875] {
            for sx in [0.125, 0.375, 0.625, 0.875] {
                let (dx, dy) = (x + sx * step, y + sy * step);
                let (u, v) = (cos * dx + sin * dy + half_w, cos * dy - sin * dx + half_h);
                if (0.0..tile.width).contains(&u) && (0.0..tile.height).contains(&v) {
                    let ax = (((tile.source_x + u) * ATLAS_SCALE) as u32).min(max_x);
                    let ay = (((tile.source_y + v) * ATLAS_SCALE) as u32).min(max_y);
                    sum += f64::from(glyphs.atlas.get_pixel(ax, ay)[0]);
                }
            }
        }
        sum
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Only nonnegative coordinates inside the embedded 4x atlas reach get_pixel"
    )]
    fn rotated_tile(
        &mut self,
        (glyphs, tile): (&MainAtlas, Tile),
        (cx, cy): (f64, f64),
        opacity: f64,
    ) {
        let (size, trig) = (tile.scale, tile.angle.sin_cos());
        let (half_w, half_h) = (tile.width / 2.0, tile.height / 2.0);
        let step = 1.0 / (self.scale * size);
        let limits = (
            (((tile.source_x + tile.width) * ATLAS_SCALE) as u32)
                .min(glyphs.atlas.width())
                .saturating_sub(1),
            (((tile.source_y + tile.height) * ATLAS_SCALE) as u32)
                .min(glyphs.atlas.height())
                .saturating_sub(1),
        );
        for row in self.rows(cy - half_h, cy + half_h) {
            let y = (f64::from(row) / self.scale - cy) / size;
            for col in self.columns(cx - half_w, cx + half_w) {
                let x = (f64::from(col) / self.scale - cx) / size;
                let sum = Self::rotated_tile_sum((glyphs, tile), (x, y, step), trig, limits);
                if sum > 0.0 {
                    let coverage = sum * opacity / (16.0 * 255.0);
                    let blend = self.glass_enabled().then_some((coverage, true));
                    tile.paint(self.surface.get_pixel_mut(col, row), coverage, blend);
                }
            }
        }
    }

    fn tile_ranges(
        &self,
        glyphs: &MainAtlas,
        tile: Tile,
        (cx, cy): (f64, f64),
    ) -> (std::ops::Range<u32>, std::ops::Range<u32>) {
        let half_w = tile.width / 2.0;
        let half_h = tile.height / 2.0;
        let mut columns = self.columns(cx - half_w, cx + half_w);
        let mut scanlines = self.rows(cy - half_h, cy + half_h);
        if let Some((min_x, max_x)) = tile.clip_x {
            let clip = self.columns(min_x, max_x);
            columns = columns.start.max(clip.start)..columns.end.min(clip.end);
        }
        if (self.glass_enabled() || tile.shadowed) && tile.source_y == 0.0 {
            return (columns, scanlines);
        }
        if let Some(bounds) = tile.bounds(&glyphs.glyph_bounds) {
            let x = |u| cx + (f64::from(u) / ATLAS_SCALE - tile.source_x - half_w) * tile.scale;
            let y = |v| cy + (f64::from(v) / ATLAS_SCALE - tile.source_y - half_h) * tile.scale;
            let ink_x = self.columns(x(bounds.left), x(bounds.right));
            let ink_y = self.rows(y(bounds.top), y(bounds.bottom));
            columns = columns.start.max(ink_x.start)..columns.end.min(ink_x.end);
            scanlines = scanlines.start.max(ink_y.start)..scanlines.end.min(ink_y.end);
        }
        (columns, scanlines)
    }

    // All unrotated glyphs use the same 4x4 sample lattice. Compute each
    // column and each row once, keeping the 16 samples identical to tile().
    fn aligned_tile(
        &mut self,
        (glyphs, tile): (&MainAtlas, Tile),
        (cx, cy): (f64, f64),
        opacity: f64,
    ) {
        let (columns, scanlines) = self.tile_ranges(glyphs, tile, (cx, cy));
        let step = 1.0 / (self.scale * tile.scale);
        self.sample_columns.clear();
        for col in columns.clone() {
            let x = (f64::from(col) / self.scale - cx) / tile.scale;
            self.sample_columns
                .push(atlas_samples(x, step, tile.width, tile.source_x));
        }
        let stride = glyphs.atlas.width() as usize;
        let atlas = glyphs.atlas.as_raw();
        let use_alpha = (self.glass_enabled() || tile.shadowed) && tile.source_y == 0.0;
        let write_alpha = self.glass_enabled();
        for row in scanlines {
            let y = (f64::from(row) / self.scale - cy) / tile.scale;
            let rows = atlas_samples(y, step, tile.height, tile.source_y).map(|r| r * stride);
            for (col, offsets) in columns.clone().zip(&self.sample_columns) {
                let sum = atlas_sum(atlas, rows, offsets);
                let alpha = if use_alpha {
                    atlas_sum(glyphs.icon_alpha.as_raw(), rows, offsets)
                } else {
                    sum
                };
                if alpha > 0 {
                    let coverage = f64::from(sum) * opacity / (16.0 * 255.0);
                    let blend = (write_alpha || tile.shadowed)
                        .then(|| (f64::from(alpha) * opacity / (16.0 * 255.0), write_alpha));
                    tile.paint(self.surface.get_pixel_mut(col, row), coverage, blend);
                }
            }
        }
    }

    fn clear_outside(&mut self, columns: &std::ops::Range<u32>, bottom: u32) {
        // `mark_damage` runs immediately before this and sets `self.dirty` to
        // `old_bounds ∪ new_bounds` (or the full surface when `last_bounds` was `None`),
        // so pixels outside `self.dirty` are already transparent and stay untouched.
        let (width, height) = self.surface.dimensions();
        let (dl, dr) = (self.dirty.left.min(width), self.dirty.right.min(width));
        let (dt, db) = (self.dirty.top.min(height), self.dirty.bottom.min(height));
        if dl >= dr || dt >= db {
            return;
        }
        let col_start = columns.start.clamp(dl, dr);
        let col_end = columns.end.clamp(col_start, dr);
        let active_bottom = bottom.clamp(dt, db);
        let stride = width as usize * 4;
        let data = self.surface.as_mut();
        if dl < col_start || col_end < dr {
            let (ls, le) = (dl as usize * 4, col_start as usize * 4);
            let (rs, re) = (col_end as usize * 4, dr as usize * 4);
            for row in dt..active_bottom {
                let off = row as usize * stride;
                if ls < le {
                    data[off + ls..off + le].fill(0);
                }
                if rs < re {
                    data[off + rs..off + re].fill(0);
                }
            }
        }
        if active_bottom < db {
            let (s, e) = (dl as usize * 4, dr as usize * 4);
            for row in active_bottom..db {
                let off = row as usize * stride;
                data[off + s..off + e].fill(0);
            }
        }
    }

    fn extend_last_bounds(&mut self, clip: Clip) {
        if let Some(bounds) = &mut self.last_bounds {
            bounds.left = bounds.left.min(clip.left);
            bounds.right = bounds.right.max(clip.right);
            bounds.top = bounds.top.min(clip.top);
            bounds.bottom = bounds.bottom.max(clip.bottom);
        }
    }

    fn mark_damage(&mut self, columns: &std::ops::Range<u32>, bottom: u32) {
        let bounds = Clip {
            left: columns.start,
            right: columns.end,
            top: 0,
            bottom,
        };
        // Include the old shadow when shrinking. On creation or after a settings
        // change upload the entire DIB, including the transparent margins.
        self.dirty = match self.last_bounds.replace(bounds) {
            Some(old) => Clip {
                left: bounds.left.min(old.left),
                right: bounds.right.max(old.right),
                top: 0,
                bottom: bounds.bottom.max(old.bottom),
            },
            None => Clip {
                left: 0,
                right: self.surface.width(),
                top: 0,
                bottom: self.surface.height(),
            },
        };
    }

    fn shell_fill(&self, frame: &Frame) -> [u8; 3] {
        if frame.page == NotchView::Compact {
            self.fill
        } else {
            self.active_fill
        }
    }

    fn glass_shell(&mut self, frame: &Frame, top: f64, (power, spread, shadow): (f64, f64, f64)) {
        let (scale, center) = (self.scale, f64::from(WIDTH) * 0.5);
        let extent = frame.width * 0.5 + spread + 2.0;
        let columns = self.columns(center - extent, center + extent);
        let rows = self.rows(0.0, top + frame.height + spread + 4.0);
        self.mark_damage(&columns, rows.end);
        self.clear_outside(&columns, rows.end);
        let island_t = self.island_t(frame);
        let profile = GlassShadow {
            frame,
            island_t,
            power,
            scale,
            strength: shadow,
            normalization: 20.0 / spread.max(1.0),
        };
        let surface_w = self.surface.width();
        let geom = GlassRowGeom::new(frame.width, (scale, center, surface_w), &columns);
        let use_shadow = self.enable_shadow && shadow > 0.0;
        let active_cols = columns.end.saturating_sub(columns.start) as usize;
        let (pixels, _) = self.surface.as_mut().as_chunks_mut::<4>();
        for_each_shell_row(
            pixels,
            (surface_w as usize, active_cols),
            rows,
            |row, line| {
                let y = (f64::from(row) + 0.5) / scale - top;
                let shade =
                    use_shadow.then(|| ShadowRow::glass(y, frame, island_t, profile.normalization));
                glass_shell_row(line, &profile, shade.as_ref(), (y, &geom));
            },
        );
    }

    fn glass_shell_params(&self) -> (f64, f64, f64) {
        if let Some(plate) = &self.glass {
            (plate.power, plate.spread, plate.shadow)
        } else {
            self.glass_style
        }
    }

    fn finish_glass_shell_clip(&mut self, frame: &Frame, top: f64, clip: Clip) {
        if clip.left >= clip.right || clip.top >= clip.bottom {
            return;
        }
        let (power, spread, shadow) = self.glass_shell_params();
        let (scale, center) = (self.scale, f64::from(WIDTH) * 0.5);
        let extent = frame.width * 0.5 + spread + 2.0;
        let cols = self.columns(center - extent, center + extent);
        let profile = GlassShadow {
            frame,
            island_t: self.island_t(frame),
            power,
            scale,
            strength: shadow,
            normalization: 20.0 / spread.max(1.0),
        };
        let use_shadow = self.enable_shadow && shadow > 0.0;
        let surface_w = self.surface.width();
        let stride = surface_w as usize;
        let (pixels, _) = self.surface.as_mut().as_chunks_mut::<4>();
        for row in clip.top..clip.bottom {
            let y = (f64::from(row) + 0.5) / scale - top;
            let line = &mut pixels[row as usize * stride..(row as usize + 1) * stride];
            finish_glass_shell_row(
                line,
                &profile,
                ((clip.left, clip.right), &cols, surface_w),
                (y, use_shadow),
            );
        }
    }

    fn shell(&mut self, frame: &Frame, top: f64) {
        if let Some(plate) = &self.glass {
            self.glass_shell(frame, top, (plate.power, plate.spread, plate.shadow));
        } else if self.liquid_glass {
            self.glass_shell(frame, top, self.glass_style);
        } else {
            self.plain_shell(frame, top);
        }
    }
}

struct GlassRowGeom<'a> {
    outer_margin: f64,
    surface_w: u32,
    columns: &'a std::ops::Range<u32>,
    box_span: (u32, u32),
}

impl<'a> GlassRowGeom<'a> {
    fn new(
        frame_w: f64,
        (scale, center, surface_w): (f64, f64, u32),
        columns: &'a std::ops::Range<u32>,
    ) -> Self {
        let outer_margin = 0.5 / scale + 1e-4;
        let outer_half = frame_w * 0.5 + outer_margin;
        let box_l = crate::canvas::pixel_bound(((center - outer_half) * scale).floor())
            .clamp(columns.start, columns.end);
        let box_r = crate::canvas::pixel_bound(((center + outer_half) * scale).ceil())
            .clamp(box_l, columns.end);
        Self {
            outer_margin,
            surface_w,
            columns,
            box_span: (box_l, box_r),
        }
    }
}

fn shadow_keep_table(gain: f64) -> [f64; 256] {
    std::array::from_fn(|shade| {
        1.0 - (f64::from(u8::try_from(shade).unwrap_or(255)) * gain).clamp(0.0, 1.0)
    })
}

fn shadow_full_lut(keep: f64) -> ([u8; 256], [u8; 256]) {
    let rgb = std::array::from_fn(|v| byte(f64::from(u8::try_from(v).unwrap_or(255)) * keep));
    let alpha = std::array::from_fn(|a| {
        let inv = 255 - u8::try_from(a).unwrap_or(255);
        byte(255.0 - f64::from(inv) * keep)
    });
    (rgb, alpha)
}

#[inline]
fn apply_shadow_pixel(px: &mut [u8; 4], keep: f64) {
    px[0] = byte(f64::from(px[0]) * keep);
    px[1] = byte(f64::from(px[1]) * keep);
    px[2] = byte(f64::from(px[2]) * keep);
    if px[3] != 255 {
        px[3] = byte(255.0 - f64::from(255 - px[3]) * keep);
    }
}

#[inline]
fn apply_full_shadow_pixel(px: &mut [u8; 4], rgb: &[u8; 256], alpha: &[u8; 256]) {
    *px = [
        rgb[usize::from(px[0])],
        rgb[usize::from(px[1])],
        rgb[usize::from(px[2])],
        alpha[usize::from(px[3])],
    ];
}

fn apply_shadow_mask(
    surface: &mut RgbaImage,
    mask: &[u8],
    clip: Clip,
    (depth, opacity): (u32, f64),
) {
    let (w, h) = (
        clip.right.saturating_sub(clip.left) as usize,
        clip.bottom.saturating_sub(clip.top),
    );
    if w == 0 || depth >= h || opacity <= 0.0 {
        return;
    }
    let keep_lut = shadow_keep_table(opacity.clamp(0.0, 1.0) / 255.0);
    let (full_rgb, full_alpha) = shadow_full_lut(keep_lut[255]);
    let stride = surface.width() as usize;
    let (pixels, _) = surface.as_mut().as_chunks_mut::<4>();
    for row in depth..h {
        let src = ((row - depth) as usize) * w;
        let dst = (clip.top + row) as usize * stride + clip.left as usize;
        for (px, &shade) in pixels[dst..dst + w].iter_mut().zip(&mask[src..src + w]) {
            match shade {
                0 => {}
                255 => apply_full_shadow_pixel(px, &full_rgb, &full_alpha),
                _ => apply_shadow_pixel(px, keep_lut[usize::from(shade)]),
            }
        }
    }
}

#[inline]
fn apply_glass_border_pixel(px: &mut [u8; 4], (coverage, behind, glow): (f64, f64, f64)) {
    if coverage >= 1.0 && px[3] == 255 && glow == 0.0 {
        return;
    }
    let ink = px[3].max(px[0]).max(px[1]).max(px[2]);
    let face = crate::motion::mix(f64::from(ink), 255.0, glow / 255.0) / 255.0;
    let opacity = face * coverage;
    composite(
        image::Pixel::from_slice_mut(px),
        coverage,
        opacity + behind * (1.0 - opacity),
        glow,
    );
}

fn hand_marker_bounds(
    bounds: &mut (f64, f64, f64, f64),
    degrees: f64,
    (start, end): (f64, f64),
    (width, scale): (f64, f64),
) {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (s0, s1) = (start + width * 0.5, end - width * 0.5);
    let ((x0, y0), (x1, y1)) = ((s0 * sin, -s0 * cos), (s1 * sin, -s1 * cos));
    let pad = width * 0.5 + 1.5 / scale.max(f64::EPSILON);
    bounds.0 = bounds.0.min(x0.min(x1) - pad);
    bounds.1 = bounds.1.min(y0.min(y1) - pad);
    bounds.2 = bounds.2.max(x0.max(x1) + pad);
    bounds.3 = bounds.3.max(y0.max(y1) + pad);
}

fn clock_hands_clip(
    radius: f64,
    (cx, cy): (f64, f64),
    (scale, clock_clip): (f64, Clip),
    time: &SYSTEMTIME,
) -> Clip {
    let (h, m, s) = vnotch_core::foundation::controls::analog_clock_compute_hand_angles(
        time.wHour.into(),
        time.wMinute.into(),
        time.wSecond.into(),
        time.wMilliseconds.into(),
    );
    let hub = (radius * 0.06).max(2.5) + 1.5 / scale.max(f64::EPSILON);
    let mut b = (-hub, -hub, hub, hub);
    let hands = [
        (h, -radius * 0.11, radius * 0.52, radius * 0.085),
        (m, -radius * 0.13, radius * 0.74, radius * 0.065),
        (s, -radius * 0.22, radius * 0.82, (radius * 0.022).max(1.2)),
    ];
    for (deg, start, end, width) in hands {
        hand_marker_bounds(&mut b, deg, (start, end), (width, scale));
    }
    let pb = crate::canvas::pixel_bound;
    let left = pb(((cx + b.0) * scale).floor()).clamp(clock_clip.left, clock_clip.right);
    let top = pb(((cy + b.1) * scale).floor()).clamp(clock_clip.top, clock_clip.bottom);
    let right = pb(((cx + b.2) * scale).ceil()).clamp(left, clock_clip.right);
    let bottom = pb(((cy + b.3) * scale).ceil()).clamp(top, clock_clip.bottom);
    Clip {
        left,
        top,
        right,
        bottom,
    }
}

fn finish_glass_shell_row(
    line: &mut [[u8; 4]],
    profile: &GlassShadow<'_>,
    ((left, right), cols, surface_w): ((u32, u32), &std::ops::Range<u32>, u32),
    (y, use_shadow): (f64, bool),
) {
    let (scale, center, frame) = (profile.scale, f64::from(WIDTH) * 0.5, profile.frame);
    let (in_l, in_r) = glass_shell_inner_span(frame, profile.island_t, (y, scale), cols);
    let mid_l = left.max(in_l).min(right);
    let mid_r = right.min(in_r).max(mid_l);
    glass_shell_interior(
        &mut line[mid_l as usize..mid_r as usize],
        frame,
        (mid_l, surface_w, y, scale),
    );
    if left < mid_l || mid_r < right {
        let mut shade = None;
        for col in (left..mid_l).chain(mid_r..right) {
            let x = (f64::from(col) + 0.5) / scale - center;
            let raw = &mut line[col as usize];
            if frame.glow == 0.0 && raw[3] == 255 && profile.fast_coverage(x, y) == Some(1.0) {
                continue;
            }
            if use_shadow && shade.is_none() {
                shade = Some(ShadowRow::glass(
                    y,
                    frame,
                    profile.island_t,
                    profile.normalization,
                ));
            }
            let px = image::Pixel::from_slice_mut(raw);
            profile.composite_pixel(px, shade.as_ref(), (x, y));
        }
    }
}

fn mirror_exterior_shadow(
    span: &mut [[u8; 4]],
    profile: &GlassShadow<'_>,
    shade: Option<&ShadowRow>,
    (start_col, scale, center): (u32, f64, f64),
) {
    let (left, right) = span.split_at_mut(span.len() / 2);
    glass_shell_exterior_shadow(left, profile, shade, (start_col, scale, center));
    for (dst, &src) in right.iter_mut().rev().zip(left.iter()) {
        *dst = src;
    }
}

fn mirror_exterior_edges(
    line: &mut [[u8; 4]],
    profile: &GlassShadow<'_>,
    shade: Option<&ShadowRow>,
    (cols, edge_l, edge_r): (&std::ops::Range<u32>, u32, u32),
) {
    let ext_len = (edge_l - cols.start) as usize;
    if ext_len == 0 {
        return;
    }
    let center = f64::from(WIDTH) * 0.5;
    let left_ext = &mut line[cols.start as usize..edge_l as usize];
    glass_shell_exterior_shadow(
        left_ext,
        profile,
        shade,
        (cols.start, profile.scale, center),
    );
    let (head, tail) = line.split_at_mut(edge_r as usize);
    let src = &head[cols.start as usize..edge_l as usize];
    for (dst, &px) in tail[..ext_len].iter_mut().rev().zip(src.iter()) {
        *dst = px;
    }
}

fn glass_shell_row_symmetric(
    line: &mut [[u8; 4]],
    profile: &GlassShadow<'_>,
    shade: Option<&ShadowRow>,
    (y, geom, (edge_l, edge_r), (in_l, in_r)): (f64, &GlassRowGeom<'_>, (u32, u32), (u32, u32)),
) {
    let (scale, center) = (profile.scale, f64::from(WIDTH) * 0.5);
    mirror_exterior_edges(line, profile, shade, (geom.columns, edge_l, edge_r));
    let half = geom.surface_w as usize / 2;
    let pair_end = if in_l < in_r {
        in_l
    } else {
        geom.surface_w / 2
    };
    let (left_half, right_half) = line.split_at_mut(half);
    for col in edge_l..pair_end {
        let x = (f64::from(col) + 0.5) / scale - center;
        let r_off = half - 1 - col as usize;
        profile.composite_pair(
            (&mut left_half[col as usize], &mut right_half[r_off]),
            shade,
            (x, y),
        );
    }
    if in_l < in_r {
        glass_shell_interior(
            &mut line[in_l as usize..in_r as usize],
            profile.frame,
            (in_l, geom.surface_w, y, scale),
        );
    }
}

fn glass_shell_row_general(
    line: &mut [[u8; 4]],
    profile: &GlassShadow<'_>,
    shade: Option<&ShadowRow>,
    (y, geom, (edge_l, edge_r), (in_l, in_r)): (f64, &GlassRowGeom<'_>, (u32, u32), (u32, u32)),
) {
    let (scale, center, cols) = (profile.scale, f64::from(WIDTH) * 0.5, geom.columns);
    glass_shell_exterior_shadow(
        &mut line[cols.start as usize..edge_l as usize],
        profile,
        shade,
        (cols.start, scale, center),
    );
    for col in (edge_l..in_l).chain(in_r..edge_r) {
        let x = (f64::from(col) + 0.5) / scale - center;
        let px = image::Pixel::from_slice_mut(&mut line[col as usize]);
        profile.composite_pixel(px, shade, (x, y));
    }
    glass_shell_interior(
        &mut line[in_l as usize..in_r as usize],
        profile.frame,
        (in_l, geom.surface_w, y, scale),
    );
    glass_shell_exterior_shadow(
        &mut line[edge_r as usize..cols.end as usize],
        profile,
        shade,
        (edge_r, scale, center),
    );
}

fn glass_shell_row(
    line: &mut [[u8; 4]],
    profile: &GlassShadow<'_>,
    shade: Option<&ShadowRow>,
    (y, geom): (f64, &GlassRowGeom<'_>),
) {
    let (scale, center, frame) = (profile.scale, f64::from(WIDTH) * 0.5, profile.frame);
    let cols = geom.columns;
    let sym = geom.surface_w.is_multiple_of(2)
        && (f64::from(geom.surface_w) - f64::from(WIDTH) * scale).abs() < f64::EPSILON
        && cols.start + cols.end == geom.surface_w;
    if y < -geom.outer_margin || y > frame.height + geom.outer_margin {
        let span = &mut line[cols.start as usize..cols.end as usize];
        if sym {
            mirror_exterior_shadow(span, profile, shade, (cols.start, scale, center));
        } else {
            glass_shell_exterior_shadow(span, profile, shade, (cols.start, scale, center));
        }
        return;
    }
    let (in_l, in_r) = glass_shell_inner_span(frame, profile.island_t, (y, scale), cols);
    let (edge_l, edge_r) = if in_l < in_r {
        (geom.box_span.0.min(in_l), geom.box_span.1.max(in_r))
    } else {
        geom.box_span
    };
    if sym && edge_l + edge_r == geom.surface_w && (in_l == in_r || in_l + in_r == geom.surface_w) {
        glass_shell_row_symmetric(
            line,
            profile,
            shade,
            (y, geom, (edge_l, edge_r), (in_l, in_r)),
        );
    } else {
        glass_shell_row_general(
            line,
            profile,
            shade,
            (y, geom, (edge_l, edge_r), (in_l, in_r)),
        );
    }
}

fn active_shadow_span(
    (start_col, end_col): (u32, u32),
    (outer_limit, center, scale): (f64, f64, f64),
) -> (u32, u32) {
    if outer_limit <= 0.0 {
        return (start_col, start_col);
    }
    let al = crate::canvas::pixel_bound(((center - outer_limit) * scale - 0.5).floor())
        .clamp(start_col, end_col);
    let ar = crate::canvas::pixel_bound(((center + outer_limit) * scale + 0.5).ceil())
        .clamp(al, end_col);
    (al, ar)
}

fn paint_glass_exterior_span(
    line: &mut [[u8; 4]],
    profile: &GlassShadow<'_>,
    band: &ShadowRow,
    (start_col, inv_scale, center, outer_limit): (u32, f64, f64, f64),
) {
    if line.is_empty() {
        return;
    }
    let end_col = start_col + u32::try_from(line.len()).unwrap_or(0);
    let (active_l, active_r) =
        active_shadow_span((start_col, end_col), (outer_limit, center, profile.scale));
    let (rel_l, rel_r) = (
        (active_l - start_col) as usize,
        (active_r - start_col) as usize,
    );
    line[..rel_l].fill([0, 0, 0, 0]);
    for (i, px) in line[rel_l..rel_r].iter_mut().enumerate() {
        let col = active_l + u32::try_from(i).unwrap_or(0);
        let x = (f64::from(col) + 0.5) * inv_scale - center;
        let alpha = if x.abs() >= outer_limit {
            0.0
        } else {
            profile.opacity(band, x)
        };
        *px = [0, 0, 0, byte(255.0 * alpha)];
    }
    line[rel_r..].fill([0, 0, 0, 0]);
}

fn flat_shadow_span(
    (start_col, end_col): (u32, u32),
    (flat_limit, center, scale): (f64, f64, f64),
) -> (u32, u32) {
    if flat_limit <= 0.0 {
        return (start_col, start_col);
    }
    let fl = crate::canvas::pixel_bound(((center - flat_limit) * scale).ceil())
        .clamp(start_col, end_col);
    let fr = crate::canvas::pixel_bound(((center + flat_limit) * scale - 1.0).floor())
        .clamp(fl, end_col);
    (fl, fr)
}

fn glass_shell_exterior_shadow(
    line: &mut [[u8; 4]],
    profile: &GlassShadow<'_>,
    shade: Option<&ShadowRow>,
    (start_col, scale, center): (u32, f64, f64),
) {
    if line.is_empty() {
        return;
    }
    let Some(band) = shade.filter(|b| b.full_opacity > 0.0) else {
        line.fill([0, 0, 0, 0]);
        return;
    };
    let (inv_scale, half_w) = (1.0 / scale, profile.frame.width * 0.5);
    let flat_limit = half_w - (24.0 + band.radius) / profile.normalization;
    let flat_alpha =
        byte(255.0 * (band.full_opacity * profile.strength / 0.6 - 1.0 / 255.0).max(0.0));
    let outer_limit = half_w + band.outer_edge / profile.normalization;
    let end_col = start_col + u32::try_from(line.len()).unwrap_or(0);
    let (flat_l, flat_r) = flat_shadow_span((start_col, end_col), (flat_limit, center, scale));
    let (left_len, mid_len) = ((flat_l - start_col) as usize, (flat_r - flat_l) as usize);
    paint_glass_exterior_span(
        &mut line[..left_len],
        profile,
        band,
        (start_col, inv_scale, center, outer_limit),
    );
    if mid_len > 0 {
        line[left_len..left_len + mid_len].fill([0, 0, 0, flat_alpha]);
    }
    paint_glass_exterior_span(
        &mut line[left_len + mid_len..],
        profile,
        band,
        (flat_r, inv_scale, center, outer_limit),
    );
}

fn glass_shell_inner_span(
    frame: &Frame,
    island_t: f64,
    (y, scale): (f64, f64),
    columns: &std::ops::Range<u32>,
) -> (u32, u32) {
    let margin = 0.5 / scale + 1e-4;
    if y < margin || y > frame.height - margin {
        return (columns.end, columns.end);
    }
    let bx = frame.width * 0.5;
    let by = frame.height * 0.5;
    let radius = frame.radius.min(bx.min(by));
    let top_r = radius * island_t.clamp(0.0, 1.0);
    let corner_row = y < top_r || y > frame.height - radius;
    let h_margin = if corner_row {
        radius.max(margin)
    } else {
        margin
    };
    let inner_half = (bx - h_margin).max(0.0);
    if inner_half <= 0.0 {
        return (columns.end, columns.end);
    }
    let center = f64::from(WIDTH) * 0.5;
    let left = crate::canvas::pixel_bound(((center - inner_half) * scale).ceil())
        .clamp(columns.start, columns.end);
    let right = crate::canvas::pixel_bound(((center + inner_half) * scale).floor())
        .clamp(left, columns.end);
    (left, right)
}

fn glass_shell_interior_no_glow(line: &mut [[u8; 4]]) {
    const OPAQUE_PAIR: u64 = 0xFF00_0000_FF00_0000;
    let (quads, rest) = line.as_chunks_mut::<4>();
    for quad in quads {
        let lo = u64::from_le_bytes([
            quad[0][0], quad[0][1], quad[0][2], quad[0][3], quad[1][0], quad[1][1], quad[1][2],
            quad[1][3],
        ]);
        let hi = u64::from_le_bytes([
            quad[2][0], quad[2][1], quad[2][2], quad[2][3], quad[3][0], quad[3][1], quad[3][2],
            quad[3][3],
        ]);
        if (lo & hi & OPAQUE_PAIR) == OPAQUE_PAIR {
            continue;
        }
        for px in quad {
            if px[3] != 255 {
                px[3] = px[3].max(px[0]).max(px[1]).max(px[2]);
            }
        }
    }
    for px in rest {
        if px[3] != 255 {
            px[3] = px[3].max(px[0]).max(px[1]).max(px[2]);
        }
    }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Table indices 0..=255 fit losslessly in f64"
)]
const ONE_MINUS_OVER_255: [f64; 256] = {
    let mut table = [0.0; 256];
    let mut i = 0;
    while i < 256 {
        table[i] = 1.0 - (i as f64) / 255.0;
        i += 1;
    }
    table
};

#[inline]
fn apply_glass_glow(px: &mut [u8; 4], glow: f64) {
    if px[3] == 255 {
        let [r, g, b, _] = *px;
        px[0] = byte(f64::from(r) + ONE_MINUS_OVER_255[usize::from(r)] * glow);
        px[1] = byte(f64::from(g) + ONE_MINUS_OVER_255[usize::from(g)] * glow);
        px[2] = byte(f64::from(b) + ONE_MINUS_OVER_255[usize::from(b)] * glow);
    } else if *px == [0; 4] {
        let g = byte(glow);
        *px = [g, g, g, g];
    } else {
        let [r, g, b, a] = *px;
        let ink = a.max(r).max(g).max(b);
        let face = crate::motion::mix(f64::from(ink), 255.0, glow / 255.0) / 255.0;
        px[0] = byte(f64::from(r) + ONE_MINUS_OVER_255[usize::from(r)] * glow);
        px[1] = byte(f64::from(g) + ONE_MINUS_OVER_255[usize::from(g)] * glow);
        px[2] = byte(f64::from(b) + ONE_MINUS_OVER_255[usize::from(b)] * glow);
        px[3] = byte(255.0 * face);
    }
}

fn apply_glass_glow_span(
    active: &mut [[u8; 4]],
    (glow_l, glow_r, surface_w): (u32, u32, u32),
    glow_at: impl Fn(u32) -> f64,
    symmetric_grid: bool,
) {
    if symmetric_grid {
        let sym_l = glow_l.max(surface_w.saturating_sub(glow_r));
        let sym_r = glow_r.min(surface_w.saturating_sub(glow_l));
        if sym_l < sym_r {
            let (head, rest) = active.split_at_mut((sym_l - glow_l) as usize);
            let (body, tail) = rest.split_at_mut((sym_r - sym_l) as usize);
            for (i, px) in head.iter_mut().enumerate() {
                apply_glass_glow(px, glow_at(glow_l + u32::try_from(i).unwrap_or(0)));
            }
            let (left_half, right_half) = body.split_at_mut(body.len() / 2);
            for (i, (lp, rp)) in left_half
                .iter_mut()
                .zip(right_half.iter_mut().rev())
                .enumerate()
            {
                let glow = glow_at(sym_l + u32::try_from(i).unwrap_or(0));
                apply_glass_glow(lp, glow);
                apply_glass_glow(rp, glow);
            }
            for (i, px) in tail.iter_mut().enumerate() {
                apply_glass_glow(px, glow_at(sym_r + u32::try_from(i).unwrap_or(0)));
            }
            return;
        }
    }
    for (i, px) in active.iter_mut().enumerate() {
        apply_glass_glow(px, glow_at(glow_l + u32::try_from(i).unwrap_or(0)));
    }
}

fn glass_shell_interior(
    line: &mut [[u8; 4]],
    frame: &Frame,
    (start_col, surface_w, y, scale): (u32, u32, f64, f64),
) {
    let dy = y / (frame.height * 1.1);
    let dy2 = dy * dy;
    if line.is_empty() || frame.glow == 0.0 || dy2 >= 1.0 {
        glass_shell_interior_no_glow(line);
        return;
    }
    let (rx, center) = (frame.width * 0.9, f64::from(WIDTH) * 0.5);
    let max_x = rx * (1.0 - dy2).sqrt();
    let end_col = start_col + u32::try_from(line.len()).unwrap_or(0);
    let glow_l =
        crate::canvas::pixel_bound(((center - max_x) * scale).floor()).clamp(start_col, end_col);
    let glow_r =
        crate::canvas::pixel_bound(((center + max_x) * scale).ceil()).clamp(glow_l, end_col);
    let (l_len, r_off) = ((glow_l - start_col) as usize, (glow_r - start_col) as usize);
    glass_shell_interior_no_glow(&mut line[..l_len]);
    glass_shell_interior_no_glow(&mut line[r_off..]);
    let active = &mut line[l_len..r_off];
    if active.is_empty() {
        return;
    }
    let glow_at = |col: u32| {
        let dx = ((f64::from(col) + 0.5) / scale - center) / rx;
        let r2 = dx * dx + dy2;
        if r2 >= 1.0 {
            0.0
        } else {
            radial_glow(frame.glow, r2.sqrt())
        }
    };
    let sym = surface_w.is_multiple_of(2)
        && (f64::from(surface_w) - f64::from(WIDTH) * scale).abs() < f64::EPSILON;
    apply_glass_glow_span(active, (glow_l, glow_r, surface_w), glow_at, sym);
}

fn plain_shell_paired(
    surface_w: u32,
    columns: &std::ops::Range<u32>,
    scale: f64,
    customized: bool,
) -> bool {
    !customized
        && surface_w.is_multiple_of(2)
        && columns.start + columns.end == surface_w
        && (f64::from(surface_w) - f64::from(WIDTH) * scale).abs() < f64::EPSILON
}

fn for_each_shell_row(
    pixels: &mut [[u8; 4]],
    (stride, active_cols): (usize, usize),
    rows: std::ops::Range<u32>,
    paint_row: impl Fn(u32, &mut [[u8; 4]]) + Sync,
) {
    use rayon::prelude::*;
    let row_count = rows.end.saturating_sub(rows.start);
    let active_pixels = (row_count as usize).saturating_mul(active_cols);
    let active = &mut pixels[rows.start as usize * stride..rows.end as usize * stride];
    if row_count >= 32 && active_pixels >= 24_000 {
        let stripe_rows = (row_count as usize / 8).clamp(8, 16);
        let paint_row = &paint_row;
        vnotch_rust::sys::runtime::with_glass_pool(|| {
            active
                .par_chunks_mut(stripe_rows * stride)
                .enumerate()
                .for_each(|(stripe, chunk)| {
                    let r0 = rows.start + u32::try_from(stripe * stripe_rows).unwrap_or(0);
                    for (dr, line) in chunk.chunks_exact_mut(stride).enumerate() {
                        paint_row(r0 + u32::try_from(dr).unwrap_or(0), line);
                    }
                });
        });
    } else {
        for (dr, line) in active.chunks_exact_mut(stride).enumerate() {
            paint_row(rows.start + u32::try_from(dr).unwrap_or(0), line);
        }
    }
}

impl Renderer {
    fn plain_shell(&mut self, frame: &Frame, top: f64) {
        let (scale, fill, center) = (self.scale, self.shell_fill(frame), f64::from(WIDTH) * 0.5);
        let customized = fill != [0; 3] || self.border.is_some();
        let shadow_sy = frame.bounce_axes().map_or(1.0, |(_, sy)| sy);
        let shadow_frame = Frame {
            height: frame.height / shadow_sy,
            ..*frame
        };
        let half = frame.width * 0.5 + 31.0;
        let columns = self.columns(center - half, center + half);
        let rows = self.rows(0.0, top + frame.height + 24.0);
        self.mark_damage(&columns, rows.end);
        self.clear_outside(&columns, rows.end);
        let paired = plain_shell_paired(self.surface.width(), &columns, scale, customized);
        let (island_t, shadow_offset) = (self.island_t(frame), frame.shadow_offset(scale));
        let (stride, active_cols, enable_shadow, border) = (
            self.surface.width() as usize,
            columns.end.saturating_sub(columns.start) as usize,
            self.enable_shadow,
            self.border,
        );
        let (pixels, _) = self.surface.as_mut().as_chunks_mut::<4>();
        for_each_shell_row(pixels, (stride, active_cols), rows, |row, full_line| {
            let line = &mut full_line[columns.start as usize..columns.end as usize];
            let y = (f64::from(row) + 0.5) / scale - top;
            let shadow = enable_shadow
                .then(|| ShadowRow::new(y / shadow_sy + shadow_offset, &shadow_frame, island_t));
            let style = ShellRow::new(frame, (y, scale), island_t, shadow);
            if paired {
                style.symmetric(line);
            } else {
                style.tinted(line, columns.start, (fill, border));
            }
        });
    }
}

struct ShellRow<'a> {
    frame: &'a Frame,
    y: f64,
    scale: f64,
    shadow: Option<ShadowRow>,
    ear: f64,
    back_ear: f64,
    island_t: f64,
}

impl<'a> ShellRow<'a> {
    fn new(
        frame: &'a Frame,
        (y, scale): (f64, f64),
        island_t: f64,
        shadow: Option<ShadowRow>,
    ) -> Self {
        let ear_weight = 1.0 - island_t;
        Self {
            frame,
            y,
            scale,
            shadow,
            ear: ear_width(y) * ear_weight,
            back_ear: ear_width(y + 0.5) * ear_weight,
            island_t,
        }
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "Offsets are bounded by the surface width"
    )]
    fn center_band(&self, middle: &mut [[u8; 4]], coverage: f64, base_alpha: f64) {
        let inside = middle.len() / 2;
        if coverage >= 1.0 {
            opaque_band(middle, self.frame, self.scale, self.y);
        } else if coverage == 0.0 {
            middle.fill([0, 0, 0, byte(255.0 * base_alpha)]);
        } else {
            for (x, pixel) in middle.iter_mut().enumerate() {
                let dx = (x as f64 + 0.5 - inside as f64) / self.scale;
                composite(
                    image::Pixel::from_slice_mut(pixel),
                    coverage,
                    base_alpha,
                    hover_glow(self.frame, dx, self.y),
                );
            }
        }
    }

    fn sample(&self, x: f64) -> (f64, f64, f64) {
        let side = x.abs() - self.frame.width * 0.5;
        let edge = distance(side - self.ear, self.y, self.frame, self.island_t);
        let face = (0.5 - edge * self.scale).clamp(0.0, 1.0);
        let mut alpha = face;
        if face < 1.0
            && side < 31.0
            && self.y < self.frame.height + 24.0
            && let Some(shadow) = &self.shadow
        {
            let transformed = self
                .frame
                .music
                .is_some_and(crate::compact_music::Pose::transformed);
            let axes = self.frame.bounce_axes();
            let bouncing = axes.is_some_and(|(_, sy)| (sy - 1.0).abs() > f64::EPSILON);
            let back = if (bouncing && self.y > self.frame.height * 0.5)
                || (transformed && self.island_t < 0.5)
            {
                // The scaled backing snaps to the face's antialiasing grid.
                edge + 0.125 / self.scale
            } else {
                distance(
                    side - self.back_ear,
                    self.y + 0.5,
                    self.frame,
                    self.island_t,
                )
            };
            let backing = (0.5 - back * self.scale).clamp(0.0, 1.0);
            let shadow_x = side / axes.map_or(1.0, |(sx, _)| sx);
            alpha += (1.0 - alpha) * (backing + (1.0 - backing) * shadow.opacity(shadow_x));
        }
        (face, alpha, edge)
    }

    // The outline and shadow are identical on the left and right. Below the
    // shell, leave a full Gaussian tail before filling the constant middle.
    #[allow(
        clippy::cast_precision_loss,
        reason = "Offsets are bounded by the surface width"
    )]
    fn symmetric(&self, line: &mut [[u8; 4]]) {
        let center = line.len() / 2;
        let (coverage, base_alpha, _) = self.sample(0.0);
        // Between the corners the outline is vertical right up to its outer pixel.
        let rounded = self.frame.bounce_axes().is_some()
            || self.y > self.frame.height - self.frame.radius
            || self.island_t > 0.0 && self.y < self.frame.radius;
        let margin = if coverage < 1.0 {
            self.frame.radius + 24.0
        } else if rounded {
            self.frame.radius * self.frame.bounce_axes().map_or(1.0, |(sx, _)| sx)
                + 0.5 / self.scale
        } else {
            0.5 / self.scale
        };
        let inside = scaled_span(self.frame.width * 0.5 - margin, self.scale, center);
        let (left, rest) = line.split_at_mut(center - inside);
        let (middle, right) = rest.split_at_mut(2 * inside);
        self.center_band(middle, coverage, base_alpha);
        for (index, (a, b)) in left.iter_mut().rev().zip(right).enumerate() {
            let x = ((inside + index) as f64 + 0.5) / self.scale;
            let (face, alpha, _) = self.sample(x);
            if face == 0.0 {
                *a = [0, 0, 0, byte(255.0 * alpha)];
                *b = *a;
            } else {
                let glow = hover_glow(self.frame, x, self.y);
                for pixel in [a, b] {
                    composite(image::Pixel::from_slice_mut(pixel), face, alpha, glow);
                }
            }
        }
    }

    fn tinted(&self, line: &mut [[u8; 4]], start: u32, (fill, border): ([u8; 3], Option<[u8; 3]>)) {
        for (col, channels) in (start..).zip(line) {
            let pixel: &mut Rgba<u8> = image::Pixel::from_slice_mut(channels);
            let x = (f64::from(col) + 0.5) / self.scale - f64::from(WIDTH) * 0.5;
            let (coverage, alpha, edge) = self.sample(x);
            let glow = hover_glow(self.frame, x, self.y);
            if (fill != [0; 3] || border.is_some()) && coverage > 0.0 {
                let outline = border.unwrap_or(fill);
                let border = (edge * self.scale + self.scale + 0.5).clamp(0.0, 1.0);
                for i in 0..3 {
                    let base = f64::from(fill[i]) * (1.0 - border) + f64::from(outline[i]) * border;
                    pixel[i] =
                        byte(f64::from(pixel[i]) + (1.0 - f64::from(pixel[i]) / 255.0) * base);
                }
            }

            composite(pixel, coverage, alpha, glow);
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "A row span saturates at zero and is clipped to half the surface"
)]
fn scaled_span(half_width: f64, scale: f64, limit: usize) -> usize {
    ((half_width * scale + 0.5) as usize).min(limit)
}

// A fully open notch has just seven rounded gray levels in the glow. Invert
// the two gradient stops once per level, retaining full precision over ink.
#[allow(
    clippy::cast_precision_loss,
    reason = "Offsets are bounded by the surface width"
)]
fn opaque_band(pixels: &mut [[u8; 4]], frame: &Frame, scale: f64, y: f64) {
    if frame.glow == 0.0 {
        for px in pixels {
            px[3] = 255;
        }
        return;
    }
    let center = pixels.len() / 2;
    let dy = y / (frame.height * 1.1);
    let dx = scale * frame.width * 0.9;
    let mut inner = 0;
    let peak = byte(radial_glow(frame.glow, dy.abs()));
    for gray in (0..=peak).rev() {
        let outer = if gray == 0 {
            center
        } else {
            let stop = (f64::from(gray) - 0.5) / frame.glow;
            let radius = if stop >= 8.0 {
                (40.0 - stop) * 0.65 / 32.0
            } else {
                1.0 - stop * 0.35 / 8.0
            };
            scaled_span((radius * radius - dy * dy).max(0.0).sqrt(), dx, center)
        };
        for segment in [
            center - outer..center - inner,
            center + inner..center + outer,
        ] {
            let start = segment.start as f64 + 0.5 - center as f64;
            opaque_segment(&mut pixels[segment], frame, (start, y, scale), gray);
        }
        inner = outer;
    }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Offsets are bounded by the surface width"
)]
fn opaque_segment(
    pixels: &mut [[u8; 4]],
    frame: &Frame,
    (start, y, scale): (f64, f64, f64),
    gray: u8,
) {
    for (chunk_index, chunk) in pixels.chunks_mut(16).enumerate() {
        let start = start + (chunk_index * 16) as f64;
        if chunk == [[0; 4]; 16] {
            chunk.fill([gray, gray, gray, 255]);
            continue;
        }
        // Each half-row is monotonic. If the two ends of a uniform
        // run round to the same color, so does every pixel between.
        let mut first = chunk[0];
        if chunk == [first; 16] {
            let mut last = first;
            apply_opaque_glow(&mut first, hover_glow(frame, start / scale, y));
            apply_opaque_glow(&mut last, hover_glow(frame, (start + 15.0) / scale, y));
            if first == last {
                chunk.fill(first);
                continue;
            }
        }
        for (index, pixel) in chunk.iter_mut().enumerate() {
            if *pixel == [0; 4] {
                *pixel = [gray, gray, gray, 255];
            } else {
                let glow = hover_glow(frame, (start + index as f64) / scale, y);
                apply_opaque_glow(pixel, glow);
            }
        }
    }
}

fn apply_opaque_glow(pixel: &mut [u8; 4], glow: f64) {
    if pixel[0] == pixel[1] && pixel[1] == pixel[2] {
        let base = f64::from(pixel[0]);
        let gray = byte(base + (1.0 - base / 255.0) * glow);
        *pixel = [gray, gray, gray, 255];
    } else {
        composite(image::Pixel::from_slice_mut(pixel), 1.0, 1.0, glow);
    }
}

fn widget_mask(distance: f64, style: WidgetBackground) -> (f64, f64) {
    match style {
        WidgetBackground::Lyrics => (BackdropMask::gradient([187., 102., 34.], distance), 1.),
        WidgetBackground::Canvas(brightness) => {
            let mask = if distance < 0.35 {
                238.0 - 68.0 * distance / 0.35
            } else if distance < 0.70 {
                170.0 - 102.0 * (distance - 0.35) / 0.35
            } else {
                68.0 * (0.98 - distance) / 0.28
            };
            (mask, brightness)
        }
    }
}

fn cover_fingerprint(image: &RgbaImage) -> u64 {
    let raw = image.as_raw();
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut mix = |value: u64| {
        hash ^= value;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    };
    mix(u64::from(image.width()));
    mix(u64::from(image.height()));
    let (chunks, tail) = raw.as_chunks::<8>();
    let step = (chunks.len() / 64).max(1);
    for chunk in chunks.iter().step_by(step) {
        mix(u64::from_le_bytes(*chunk));
    }
    if let Some(last) = chunks.last() {
        mix(u64::from_le_bytes(*last));
    }
    for &byte_val in tail {
        mix(u64::from(byte_val));
    }
    hash
}

fn blurred_cover_target_dims(
    (src_w, src_h): (u32, u32),
    display_size: f64,
    scale: f64,
) -> (u32, u32) {
    let max_edge = src_w.max(src_h);
    let target = vnotch_core::platform::round_to_i32_ties_even(
        (display_size * scale * 1.5).ceil().clamp(64.0, 256.0),
    )
    .max(64)
    .cast_unsigned();
    if max_edge <= target {
        return (src_w, src_h);
    }
    let ratio = f64::from(target) / f64::from(max_edge);
    let dst_w = vnotch_core::platform::round_to_i32_ties_even(f64::from(src_w) * ratio)
        .clamp(1, i32::try_from(target).unwrap_or(256))
        .cast_unsigned();
    let dst_h = vnotch_core::platform::round_to_i32_ties_even(f64::from(src_h) * ratio)
        .clamp(1, i32::try_from(target).unwrap_or(256))
        .cast_unsigned();
    (dst_w, dst_h)
}

fn prepare_blurred_cover_source(
    old: Option<RgbaImage>,
    image: &RgbaImage,
    (dst_w, dst_h): (u32, u32),
) -> Option<RgbaImage> {
    let needed = (dst_w as usize)
        .checked_mul(dst_h as usize)?
        .checked_mul(4)?;
    let mut raw = old.map_or_else(Vec::new, RgbaImage::into_raw);
    if dst_w == image.width() && dst_h == image.height() {
        raw.clear();
        raw.extend_from_slice(image.as_raw());
    } else {
        raw.clear();
        raw.resize(needed, 0);
        let sw = i32::try_from(image.width()).ok()?;
        let sh = i32::try_from(image.height()).ok()?;
        let dw = i32::try_from(dst_w).ok()?;
        let dh = i32::try_from(dst_h).ok()?;
        vnotch_core::imaging::pipeline::downscale_bgra32_box(
            image.as_raw(),
            [sw, sh, sw * 4],
            &mut raw[..needed],
            [dw, dh],
        )
        .ok()?;
    }
    RgbaImage::from_raw(dst_w, dst_h, raw)
}

fn blur_cover_key(
    image: &RgbaImage,
    dip_radius: f64,
    display_size: f64,
    scale: f64,
) -> Option<BlurredCoverKey> {
    if dip_radius <= 0.25 || image.width() == 0 || image.height() == 0 {
        return None;
    }
    let (dst_width, dst_height) =
        blurred_cover_target_dims(image.dimensions(), display_size, scale);
    let edge = f64::from(dst_width.max(dst_height));
    let radius = vnotch_core::platform::round_to_i32_ties_even(
        dip_radius * edge / (display_size.max(1.0) * 3.0),
    )
    .clamp(1, vnotch_core::imaging::blur::MAX_BLUR_RADIUS);
    Some(BlurredCoverKey {
        fingerprint: cover_fingerprint(image),
        width: image.width(),
        height: image.height(),
        dst_width,
        dst_height,
        display_bucket: vnotch_core::platform::round_to_i32_ties_even(display_size),
        radius,
    })
}

fn blur_cover_into(copy: &mut RgbaImage, scratch: &mut Vec<u8>, radius: i32) -> Option<()> {
    let width = i32::try_from(copy.width()).ok()?;
    let height = i32::try_from(copy.height()).ok()?;
    let len = copy.as_raw().len();
    scratch.resize(len, 0);
    let params = vnotch_core::imaging::blur::FastBlurParams {
        width,
        height,
        radius,
        passes: 3,
        darken_factor: 1.0,
    };
    vnotch_core::imaging::blur::fast_blur_bgra32(copy.as_mut(), &mut scratch[..len], params).ok()
}

fn cached_bold_font(slot: &mut Option<(u32, Font)>, dpi: u32) -> super::Result<&mut Font> {
    if slot.as_ref().is_none_or(|(cached, _)| *cached != dpi) {
        *slot = Some((dpi, Font::animated(dpi, crate::text::Weight::Bold)?));
    }
    slot.as_mut()
        .map(|(_, font)| font)
        .ok_or_else(|| "compact title font unavailable".into())
}

pub(crate) fn media_content_width(frame: &Frame, view: &MainView) -> f64 {
    if !view.running()
        && frame.page == NotchView::Media
        && frame.shell_bounce_delta.abs() <= 1e-6
        && frame.width > 0.0
    {
        frame.width
    } else {
        frame.expanded_width()
    }
}

fn patch_target(image: &mut RgbaImage, origin: (f64, f64), scale: f64, opacity: f64) -> Target<'_> {
    let clip = Clip {
        left: 0,
        top: 0,
        right: image.width(),
        bottom: image.height(),
    };
    Target {
        clip,
        image,
        origin,
        scale,
        opacity,
    }
}

fn clear_rgba_clip(image: &mut RgbaImage, clip: Clip) {
    let (width, height) = image.dimensions();
    let (left, right) = (
        clip.left.min(width) as usize,
        clip.right.min(width) as usize,
    );
    let (top, bottom) = (clip.top.min(height), clip.bottom.min(height));
    if left >= right || top >= bottom {
        return;
    }
    let stride = width as usize * 4;
    let data = image.as_mut();
    for row in top..bottom {
        let off = row as usize * stride;
        data[off + left * 4..off + right * 4].fill(0);
    }
}

fn reuse_rgba_scratch(slot: &mut RgbaImage, (w, h): (u32, u32)) {
    if slot.dimensions() == (w, h) {
        slot.as_mut().fill(0);
        return;
    }
    let needed = (w as usize) * (h as usize) * 4;
    let mut raw = std::mem::replace(slot, RgbaImage::new(0, 0)).into_raw();
    raw.clear();
    raw.resize(needed, 0);
    *slot = RgbaImage::from_raw(w, h, raw).unwrap_or_else(|| RgbaImage::new(w, h));
}

fn copy_subimage(src: &RgbaImage, clip: Clip, dst: &mut RgbaImage) {
    let w = (clip.right - clip.left) as usize;
    let src_stride = src.width() as usize;
    let dst_stride = dst.width() as usize;
    let (src_px, _) = src.as_raw().as_chunks::<4>();
    let (dst_px, _) = dst.as_mut().as_chunks_mut::<4>();
    for (row, dst_row) in (clip.top..clip.bottom).zip(dst_px.chunks_exact_mut(dst_stride)) {
        let s0 = row as usize * src_stride + clip.left as usize;
        dst_row[..w].copy_from_slice(&src_px[s0..s0 + w]);
    }
}

fn blit_subimage(dst: &mut RgbaImage, (ox, oy): (u32, u32), src: &RgbaImage) {
    let w = src.width() as usize;
    let dst_stride = dst.width() as usize;
    let (src_px, _) = src.as_raw().as_chunks::<4>();
    let (dst_px, _) = dst.as_mut().as_chunks_mut::<4>();
    for (row, src_row) in (0..src.height()).zip(src_px.chunks_exact(w)) {
        let d0 = (oy + row) as usize * dst_stride + ox as usize;
        dst_px[d0..d0 + w].copy_from_slice(src_row);
    }
}

fn fill_rounded_rect_mask(mask: &mut Vec<u8>, bounds: CoverBounds, clip: Clip, scale: f64) {
    let w = clip.right.saturating_sub(clip.left);
    let h = clip.bottom.saturating_sub(clip.top);
    let (cx, cy) = bounds.center;
    mask.clear();
    mask.resize((w as usize) * (h as usize), 0);
    for row in 0..h {
        let dy =
            ((f64::from(clip.top + row) + 0.5) / scale - cy).abs() - bounds.half + bounds.radius;
        let row_off = (row as usize) * (w as usize);
        for col in 0..w {
            let dx = ((f64::from(clip.left + col) + 0.5) / scale - cx).abs() - bounds.half
                + bounds.radius;
            let dist = dx.max(dy).min(0.0) + dx.max(0.0).hypot(dy.max(0.0));
            let cov = (0.5 + (bounds.radius - dist) * scale).clamp(0.0, 1.0);
            mask[row_off + (col as usize)] = byte(cov * 255.0);
        }
    }
}

fn volume_blur_radii(blur: f64, scale: f64) -> Option<[i32; 3]> {
    if blur <= 0.0 {
        return None;
    }
    let mut radii = [0; 3];
    let sigma = (blur * scale) / 3.0;
    (vnotch_core::glass::gaussian_box_radii(sigma, 3, &mut radii).is_ok()
        && radii.iter().any(|&r| r > 0))
    .then_some(radii)
}

fn compact_cover_blurs(
    frame: &Frame,
    artwork: &super::artwork::Artwork,
    volume_blur: f64,
    live_blur: bool,
) -> (f64, f64) {
    let art_blur = if live_blur {
        artwork.out_blur_radius(frame.now, true)
    } else {
        0.0
    };
    let out_blur = if artwork.previous.is_some() {
        art_blur.max(volume_blur)
    } else {
        volume_blur
    };
    let in_blur = if artwork.previous.is_none() && artwork.pending_blur_active() {
        art_blur.max(volume_blur)
    } else {
        volume_blur
    };
    (out_blur, in_blur)
}

fn volume_cover_blur(frame: &Frame, alpha: f64, live_blur: bool) -> f64 {
    let Some(hud) = frame.volume else {
        return 0.0;
    };
    if hud.media_blur > 0.0 {
        return hud.media_blur;
    }
    if live_blur && (0.01..0.99).contains(&alpha) {
        6.0 * (1.0 - alpha)
    } else {
        0.0
    }
}

fn fill_layer_alpha(layer: &mut RgbaImage, ink: [u8; 3]) {
    let peak = f64::from(ink[0].max(ink[1]).max(ink[2]).max(1));
    for px in layer.pixels_mut() {
        let lum = px[0].max(px[1]).max(px[2]);
        if lum > 0 {
            let est = byte((f64::from(lum) * 255.0 / peak).min(255.0));
            px[3] = px[3].max(est);
        }
    }
}

fn blur_rgba_layer(layer: &mut RgbaImage, scratch: &mut Vec<u8>, radii: [i32; 3]) {
    let (Ok(w), Ok(h)) = (i32::try_from(layer.width()), i32::try_from(layer.height())) else {
        return;
    };
    let len = layer.as_raw().len();
    scratch.resize(len, 0);
    let buf = &mut scratch[..len];
    for radius in radii {
        let clamped = radius.min(vnotch_core::imaging::blur::MAX_BLUR_RADIUS);
        if clamped <= 0 {
            continue;
        }
        let dims = [w, h, clamped];
        if vnotch_core::imaging::blur::box_blur_horizontal(layer.as_raw(), buf, dims).is_ok() {
            let _ = vnotch_core::imaging::blur::box_blur_vertical(buf, layer.as_mut(), dims);
        }
    }
}

fn composite_over(dst: &mut RgbaImage, src: &RgbaImage, (ox, oy): (u32, u32), keep_alpha: bool) {
    let w = src.width() as usize;
    let dst_stride = dst.width() as usize;
    let (src_px, _) = src.as_raw().as_chunks::<4>();
    let (dst_px, _) = dst.as_mut().as_chunks_mut::<4>();
    for (row, src_row) in (0..src.height()).zip(src_px.chunks_exact(w)) {
        let d0 = (oy + row) as usize * dst_stride + ox as usize;
        for (out, &px) in dst_px[d0..d0 + w].iter_mut().zip(src_row) {
            if px == [0; 4] {
                continue;
            }
            let keep = 1.0 - f64::from(px[3]) / 255.0;
            out[0] = byte((f64::from(out[0]) * keep + f64::from(px[0])).min(255.0));
            out[1] = byte((f64::from(out[1]) * keep + f64::from(px[1])).min(255.0));
            out[2] = byte((f64::from(out[2]) * keep + f64::from(px[2])).min(255.0));
            if keep_alpha {
                out[3] = byte(255.0 - f64::from(255 - out[3]) * keep);
            }
        }
    }
}

fn composite_scaled_over(
    dst: &mut RgbaImage,
    src: &RgbaImage,
    (src_origin, clip): ((f64, f64), Clip),
    (pivot, zoom): ((f64, f64), f64),
) {
    let (w, h) = (f64::from(src.width()), f64::from(src.height()));
    for row in clip.top..clip.bottom {
        let sy = ((f64::from(row) + 0.5 - pivot.1) / zoom + pivot.1 - src_origin.1) / h;
        let Some(line) = ArtworkRow::new(src, sy) else {
            continue;
        };
        for col in clip.left..clip.right {
            let sx = ((f64::from(col) + 0.5 - pivot.0) / zoom + pivot.0 - src_origin.0) / w;
            let Some(sample) = ArtworkSample::new(sx, src.width()) else {
                continue;
            };
            let px = line.sample(sample);
            if px.0 != [0; 4] {
                let out = dst.get_pixel_mut(col, row);
                let keep = 1.0 - f64::from(px[3]) / 255.0;
                for c in 0..3 {
                    out[c] = byte((f64::from(out[c]) * keep + f64::from(px[c])).min(255.0));
                }
                out[3] = byte(255.0 - f64::from(255 - out[3]) * keep);
            }
        }
    }
}

fn composite_scaled_layer(
    (dst, src): (&mut RgbaImage, &RgbaImage),
    clip: Clip,
    (pivot, zoom, dy): ((f64, f64), f64, f64),
    cols: &mut Vec<Option<ArtworkSample>>,
) {
    if clip.left >= clip.right || clip.top >= clip.bottom {
        return;
    }
    let (width, height) = (f64::from(src.width()), f64::from(src.height()));
    cols.clear();
    cols.extend((clip.left..clip.right).map(|col| {
        let sx = ((f64::from(col) + 0.5 - pivot.0) / zoom + pivot.0) / width;
        ArtworkSample::new(sx, src.width())
    }));
    let stride = dst.width() as usize;
    let (left, span) = (clip.left as usize, cols.len());
    let dst_px = dst.as_mut().as_chunks_mut::<4>().0;
    for_each_shell_row(
        dst_px,
        (stride, span),
        clip.top..clip.bottom,
        |row, full_line| {
            let sy = ((f64::from(row) + 0.5 - dy - pivot.1) / zoom + pivot.1) / height;
            let Some(line) = ArtworkRow::new(src, sy) else {
                return;
            };
            for (out, &sample) in full_line[left..left + span].iter_mut().zip(cols.iter()) {
                let Some(sample) = sample else { continue };
                let px = line.sample(sample);
                if px.0 != [0; 4] {
                    out[0] = out[0].saturating_add(px[0]);
                    out[1] = out[1].saturating_add(px[1]);
                    out[2] = out[2].saturating_add(px[2]);
                }
            }
        },
    );
}

fn composite_scaled_patch(
    dst: &mut RgbaImage,
    src: &RgbaImage,
    (ox, oy): (u32, u32),
    (pivot, zoom): ((f64, f64), f64),
) {
    let (w, h) = (f64::from(src.width()), f64::from(src.height()));
    for row in 0..src.height() {
        let sy = ((f64::from(row) + 0.5 - pivot.1) / zoom + pivot.1) / h;
        let Some(line) = ArtworkRow::new(src, sy) else {
            continue;
        };
        for col in 0..src.width() {
            let sx = ((f64::from(col) + 0.5 - pivot.0) / zoom + pivot.0) / w;
            let Some(sample) = ArtworkSample::new(sx, src.width()) else {
                continue;
            };
            let px = line.sample(sample);
            if px.0 != [0; 4] {
                let out = dst.get_pixel_mut(ox + col, oy + row);
                for c in 0..3 {
                    out[c] = out[c].max(px[c]);
                }
            }
        }
    }
}

fn paint_progress_sample(
    pixel: &mut Rgba<u8>,
    (x_rel, length, scale): (f64, f64, f64),
    (alpha, glass): (f64, bool),
    pose: &crate::media::TransportPose,
) {
    if let Some(shimmer) = pose.indeterminate_alpha {
        let base = if glass { 255.0 } else { 38.0 };
        let track_alpha = if glass { alpha * (89.0 / 255.0) } else { alpha };
        let fill_alpha = alpha * shimmer.clamp(0.0, 1.0);
        for i in 0..3 {
            let bg = f64::from(pixel[i]);
            let tracked = bg + (base - bg) * track_alpha;
            let ink = f64::from(pose.palette.progress_start[i]);
            pixel[i] = byte(tracked + (ink - tracked) * fill_alpha);
        }
        if glass {
            let keep = (1.0 - track_alpha) * (1.0 - fill_alpha);
            pixel[3] = byte(255.0 - f64::from(255 - pixel[3]) * keep);
        }
        return;
    }
    if glass {
        paint_glass_progress_sample(pixel, (x_rel, length, scale), alpha, pose.palette);
    } else {
        paint_progress_pixel(pixel, (x_rel, length, scale), alpha, pose.palette);
    }
}

fn progress_fill_coverage(x_rel: f64, length: f64, scale: f64) -> f64 {
    if length <= 0.0 {
        return 0.0;
    }
    let half = 0.5 / scale;
    let overlap = (x_rel + half).min(length) - (x_rel - half).max(0.0);
    (overlap * scale).clamp(0.0, 1.0)
}

fn paint_glass_progress_sample(
    pixel: &mut Rgba<u8>,
    (x_rel, length, scale): (f64, f64, f64),
    alpha: f64,
    palette: MediaPalette,
) {
    let fill_cov = progress_fill_coverage(x_rel, length, scale);
    if fill_cov <= 0.0 {
        glass_progress(pixel, alpha, None, palette);
        return;
    }
    let grad = (x_rel / length.max(1.0)).clamp(0.0, 1.0);
    if fill_cov >= 1.0 {
        glass_progress(pixel, alpha, Some(grad), palette);
        return;
    }
    let mut track = *pixel;
    let mut filled = *pixel;
    glass_progress(&mut track, alpha, None, palette);
    glass_progress(&mut filled, alpha, Some(grad), palette);
    for i in 0..4 {
        pixel[i] = byte(crate::motion::mix(
            f64::from(track[i]),
            f64::from(filled[i]),
            fill_cov,
        ));
    }
}

fn paint_progress_pixel(
    pixel: &mut Rgba<u8>,
    (x_rel, length, scale): (f64, f64, f64),
    alpha: f64,
    palette: MediaPalette,
) {
    let fill_cov = progress_fill_coverage(x_rel, length, scale);
    let grad = (x_rel / length.max(1.0)).clamp(0.0, 1.0);
    for i in 0..3 {
        let fill = crate::motion::mix(
            f64::from(palette.progress_start[i]),
            f64::from(palette.progress_end[i]),
            grad,
        );
        let ink = 38.0 + (fill - 38.0) * fill_cov;
        let bg = f64::from(pixel[i]);
        pixel[i] = byte(bg + (ink - bg) * alpha);
    }
}

fn composite(pixel: &mut Rgba<u8>, coverage: f64, alpha: f64, glow: f64) {
    for value in &mut pixel.0[..3] {
        let base = f64::from(*value);
        *value = byte(coverage * (base + (1.0 - base / 255.0) * glow));
    }
    pixel[3] = byte(255.0 * alpha);
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Atlas coordinates are bounded by the resources embedded at compile time"
)]
fn atlas_samples(coord: f64, step: f64, size: f64, source: f64) -> [usize; 4] {
    let max_idx = ((source + size) * ATLAS_SCALE) as usize;
    let limit = max_idx.saturating_sub(1);
    [0.125, 0.375, 0.625, 0.875].map(|fraction| {
        let offset = coord + fraction * step + size / 2.0;
        if (0.0..size).contains(&offset) && max_idx > 0 {
            (((source + offset) * ATLAS_SCALE) as usize).min(limit)
        } else {
            // The atlas reserves the first row and column as empty padding.
            0
        }
    })
}

#[cfg(test)]
mod text_strip_tests {
    use super::*;

    #[test]
    fn atlas_samples_clamps_ulp_boundary_inside_last_icon_tile() {
        let near_end = f64::from_bits(36.0_f64.to_bits() - 1);
        let samples = atlas_samples(near_end - 18.0, 0.0, 36.0, 540.0);
        assert_eq!(samples, [2303; 4]);
    }

    #[test]
    fn marquee_static_fast_path_matches_full_redraw() -> super::super::Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
            track: "Very Long Song Title That Exceeds Media Viewport Width".into(),
            artist: "M83".into(),
            is_playing: true,
            ..Default::default()
        });
        view.toggle(0.0);
        let first = view.frame(1000.0);
        let next = view.frame(2800.0);
        assert!(next.transport.text[0].incoming.x < -1.0);
        let time = SYSTEMTIME::default();
        let mut cached = Renderer::new(120, false)?;
        cached.draw(&first, &time, &view)?;
        cached.draw(&next, &time, &view)?;
        let mut fresh = Renderer::new(120, false)?;
        fresh.draw(&next, &time, &view)?;
        assert_eq!(cached.surface, fresh.surface);
        Ok(())
    }

    #[test]
    fn indeterminate_progress_shimmer_brightens_track_pixels() {
        let mut pose = crate::media::TransportPose::default();
        let mut idle = Rgba([0, 0, 0, 255]);
        paint_progress_sample(&mut idle, (10.0, 0.0, 1.0), (1.0, false), &pose);
        assert_eq!(idle.0, [38, 38, 38, 255]);
        pose.indeterminate_alpha = Some(0.8);
        let mut live = Rgba([0, 0, 0, 255]);
        paint_progress_sample(&mut live, (10.0, 0.0, 1.0), (1.0, false), &pose);
        assert!(live.0[0] > 200);
        let mut glass = Rgba([0, 0, 0, 0]);
        pose.indeterminate_alpha = Some(0.55);
        paint_progress_sample(&mut glass, (10.0, 0.0, 1.0), (1.0, true), &pose);
        assert!(glass.0[0] > 100 && glass.0[3] > 100);
    }

    #[test]
    fn progress_fill_coverage_is_continuous_on_left_cap_near_zero() {
        assert_eq!(progress_fill_coverage(-0.25, 0.0, 1.0), 0.0);
        let tiny = progress_fill_coverage(-0.25, 0.001, 1.0);
        assert!(tiny > 0.0 && tiny < 0.01);
        assert!((progress_fill_coverage(5.0, 10.0, 1.0) - 1.0).abs() < 1e-9);
        assert!((progress_fill_coverage(10.0, 10.0, 1.0) - 0.5).abs() < 1e-9);
    }

    fn checker_cover(light: [u8; 4], dark: [u8; 4]) -> RgbaImage {
        RgbaImage::from_fn(64, 64, |x, y| {
            if (x / 4 + y / 4) % 2 == 0 {
                Rgba(light)
            } else {
                Rgba(dark)
            }
        })
    }

    fn compact_music_view(island: bool, track: &str) -> super::super::Result<MainView> {
        let mut view = MainView::new(crate::Layout {
            island,
            widget: true,
        })?;
        view.settings.enable_dynamic_island_mode = island;
        let song = vnotch_rust::sys::m10::MediaSnapshot {
            track: track.into(),
            is_playing: true,
            ..Default::default()
        };
        view.playback.update(song.clone());
        view.music.update(&song, 0.0);
        Ok(view)
    }

    fn region_peak(image: &RgbaImage, xs: std::ops::Range<u32>, ys: std::ops::Range<u32>) -> u8 {
        let mut peak = 0_u8;
        for y in ys {
            for x in xs.clone() {
                peak = peak.max(image.get_pixel(x, y)[0]);
            }
        }
        peak
    }

    fn settle_paused_bars(view: &mut MainView, start: f64) {
        for step in 1..=180 {
            let now = start + f64::from(step) * 16.0;
            view.frame(now);
            view.music.bars.advance(now, false, Default::default());
        }
    }

    fn draw_with_blur(
        ui: &mut Renderer,
        view: &mut MainView,
        frame: &Frame,
        blur: bool,
    ) -> super::super::Result<RgbaImage> {
        view.settings.enable_blur_effects = blur;
        ui.configure(&view.settings);
        ui.draw(frame, &SYSTEMTIME::default(), view)?;
        Ok(ui.surface.clone())
    }

    fn draw_frame(
        ui: &mut Renderer,
        view: &mut MainView,
        now: f64,
    ) -> super::super::Result<RgbaImage> {
        let frame = view.frame(now);
        ui.draw(&frame, &SYSTEMTIME::default(), view)?;
        Ok(ui.surface.clone())
    }

    #[test]
    fn compact_music_draws_and_clips_hovered_title_for_notch_and_island() -> super::super::Result<()>
    {
        let cover = RgbaImage::from_pixel(32, 32, Rgba([240, 40, 40, 255]));
        let pb = crate::canvas::pixel_bound;
        for island in [false, true] {
            let mut view = compact_music_view(
                island,
                "A Very Long Compact Title That Should Clip Inside Shell",
            )?;
            view.playback
                .artwork
                .load_with_backdrop(cover.clone(), 0.0)?;
            let mut ui = Renderer::new(96, island)?;
            ui.configure(&view.settings);
            view.frame(1000.0);
            view.music.set_thumbnail_hovered(true, 1000.0);
            let hovered = view.frame(2500.0);
            ui.draw(&hovered, &SYSTEMTIME::default(), &view)?;
            let (left, top) = (
                (f64::from(WIDTH) - hovered.width) * 0.5,
                if island { 8.0 } else { 0.0 },
            );
            let geom = crate::compact_music::compact_geometry(&hovered, island).unwrap();
            let (sx, sy) = (
                pb(left + geom.cover_rect[0] + 24.0),
                pb(top + geom.cover_rect[1] + 14.0),
            );
            assert!(ui.surface.get_pixel(sx, sy)[0] > 180);
            let row_top = crate::compact_music::compact_row_top(&hovered, island, 1.0);
            let title_top = pb(top + row_top + if island { 32.0 } else { 38.0 });
            let xs = pb(left + geom.inset)..pb(left + hovered.width - geom.inset);
            assert!(region_peak(&ui.surface, xs, title_top..pb(top + hovered.height)) > 120);
            assert_eq!(ui.surface.get_pixel(pb(left + 2.0), title_top + 6)[0], 0);
        }
        Ok(())
    }

    #[test]
    fn compact_marquee_redraws_on_pause_track_change_and_reduced_motion() -> super::super::Result<()>
    {
        let mut view = compact_music_view(
            false,
            "An Overflowing Compact Track Title That Scrolls While Paused",
        )?;
        let mut song = view.playback.snapshot.clone();
        let mut ui = Renderer::new(96, false)?;
        ui.configure(&view.settings);
        song.is_playing = false;
        view.playback.update(song.clone());
        view.music.update(&song, 1000.0);
        settle_paused_bars(&mut view, 1000.0);
        view.music.set_thumbnail_hovered(true, 4000.0);
        assert!(view.needs_timer());
        let paused_a = draw_frame(&mut ui, &mut view, 4500.0)?;
        let paused_b = draw_frame(&mut ui, &mut view, 6200.0)?;
        assert_ne!(paused_a, paused_b);
        song.track = "Second Completely Different Long Track Name For Marquee".into();
        view.playback.update(song.clone());
        view.music.update(&song, 6300.0);
        assert_ne!(draw_frame(&mut ui, &mut view, 6350.0)?, paused_b);
        let scrolling = draw_frame(&mut ui, &mut view, 8000.0)?;
        view.set_reduced(true);
        assert_ne!(draw_frame(&mut ui, &mut view, 8000.0)?, scrolling);
        assert!(!view.needs_timer());
        view.set_reduced(false);
        assert!(view.needs_timer());
        let resumed = draw_frame(&mut ui, &mut view, 8100.0)?;
        assert_ne!(draw_frame(&mut ui, &mut view, 9800.0)?, resumed);
        Ok(())
    }

    #[test]
    fn compact_bars_use_volume_visualizer_alpha_even_when_cover_alpha_is_zero()
    -> super::super::Result<()> {
        let mut view = compact_music_view(false, "Volume Fade")?;
        let levels = vnotch_rust::sys::m07::seqlock::AudioLevelsSnapshot {
            is_active: 1,
            has_fresh_audio: 1,
            levels: [0.9; 5],
            ..Default::default()
        };
        for step in 1..=30 {
            view.music
                .bars
                .advance(f64::from(step) * 16.0, true, levels);
        }
        let mut ui = Renderer::new(96, false)?;
        let mut frame = view.frame(1000.0);
        frame.music = Some(crate::compact_music::Pose {
            alpha: 0.0,
            cover_alpha: 0.0,
            cover_scale: 0.76,
            axes: (1.0, 1.0),
            hide_cover: false,
        });
        frame.volume = Some(crate::volume::Pose {
            alpha: 0.0,
            visualizer_alpha: 0.85,
            ..Default::default()
        });
        ui.surface.fill(0);
        ui.compact_music(&frame, 0.0, &view)?;
        let left = (f64::from(WIDTH) - frame.width) * 0.5;
        let bar_x = crate::canvas::pixel_bound(left + frame.width - 26.0);
        let bar_end = crate::canvas::pixel_bound(left + frame.width);
        let peak_only_bars = region_peak(&ui.surface, bar_x..bar_end, 4..26);
        assert!(peak_only_bars > 80);
        frame.music.as_mut().unwrap().alpha = 0.2;
        frame.volume.as_mut().unwrap().visualizer_alpha = 0.15;
        ui.surface.fill(0);
        ui.compact_music(&frame, 0.0, &view)?;
        assert!(region_peak(&ui.surface, bar_x..bar_end, 4..26) < peak_only_bars);
        Ok(())
    }

    #[test]
    fn spectrum_cache_is_blocked_during_hover_volume_and_artwork_transitions()
    -> super::super::Result<()> {
        let mut view = compact_music_view(false, "Cache Check")?;
        view.settings.corner_radius = 16;
        view.settings.enable_notch_border = false;
        view.load_settings(&view.settings.clone_clean());
        let cover_a = checker_cover([240, 40, 40, 255], [20, 20, 20, 255]);
        let cover_b = checker_cover([40, 80, 240, 255], [20, 20, 20, 255]);
        view.playback.artwork.load_with_backdrop(cover_a, 0.0)?;
        let mut ui = Renderer::new(96, false)?;
        ui.configure(&view.settings);
        ui.draw(&view.frame(1000.0), &SYSTEMTIME::default(), &view)?;
        assert!(ui.spectrum.is_some());
        view.music.set_thumbnail_hovered(true, 1100.0);
        let hover_frame = view.frame(1150.0);
        assert!(!ui.redraw_spectrum(&hover_frame, &view)?);
        ui.draw(&hover_frame, &SYSTEMTIME::default(), &view)?;
        assert!(ui.spectrum.is_none());
        view.music.cancel_thumbnail_hover(1200.0);
        let settled = view.frame(2000.0);
        ui.draw(&settled, &SYSTEMTIME::default(), &view)?;
        assert!(ui.spectrum.is_some());
        let mut vol = settled;
        vol.volume = Some(crate::volume::Pose::default());
        assert!(!ui.redraw_spectrum(&vol, &view)?);
        ui.draw(&vol, &SYSTEMTIME::default(), &view)?;
        assert!(ui.spectrum.is_none());
        ui.draw(&settled, &SYSTEMTIME::default(), &view)?;
        assert!(ui.spectrum.is_some());
        view.playback.artwork.start_pending_out_blur(2100.0, false);
        ui.draw(&view.frame(2150.0), &SYSTEMTIME::default(), &view)?;
        assert!(ui.spectrum.is_none());
        view.playback.artwork.load_with_backdrop(cover_b, 2200.0)?;
        ui.draw(&view.frame(2300.0), &SYSTEMTIME::default(), &view)?;
        assert!(ui.spectrum.is_none());
        Ok(())
    }

    #[test]
    fn pending_and_incoming_artwork_blur_only_blurs_outgoing_cover() -> super::super::Result<()> {
        let cover_a = checker_cover([240, 40, 40, 255], [10, 10, 10, 255]);
        let cover_b = checker_cover([20, 220, 60, 255], [10, 10, 10, 255]);
        for expanded in [false, true] {
            let mut view = compact_music_view(false, "Blur Track")?;
            view.settings.show_media_art_background = false;
            if expanded {
                view.toggle(0.0);
                view.frame(800.0);
            }
            view.playback
                .artwork
                .load_with_backdrop(cover_a.clone(), 0.0)?;
            let mut ui = Renderer::new(96, false)?;
            view.playback.artwork.start_pending_out_blur(1000.0, false);
            let pending = view.frame(1150.0);
            let pending_sharp = draw_with_blur(&mut ui, &mut view, &pending, false)?;
            let pending_blur = draw_with_blur(&mut ui, &mut view, &pending, true)?;
            assert_ne!(pending_blur, pending_sharp);
            view.playback
                .artwork
                .load_with_backdrop(cover_b.clone(), 1150.0)?;
            let arrival = view.frame(1150.0);
            let arrival_sharp = draw_with_blur(&mut ui, &mut view, &arrival, false)?;
            let arrival_blur = draw_with_blur(&mut ui, &mut view, &arrival, true)?;
            assert_ne!(arrival_blur, arrival_sharp);
            let incoming_only = view.frame(1710.0);
            let in_sharp = draw_with_blur(&mut ui, &mut view, &incoming_only, false)?;
            let in_blur = draw_with_blur(&mut ui, &mut view, &incoming_only, true)?;
            assert_eq!(in_blur, in_sharp);
        }
        Ok(())
    }

    #[test]
    fn compact_music_box_blurs_when_volume_media_blur_exceeds_threshold() -> super::super::Result<()>
    {
        let cover = checker_cover([240, 40, 40, 255], [10, 10, 10, 255]);
        let mut view = compact_music_view(false, "Volume Blur")?;
        view.playback.artwork.load_with_backdrop(cover, 0.0)?;
        let mut ui = Renderer::new(96, false)?;
        let mut frame = view.frame(1000.0);
        frame.volume = Some(crate::volume::Pose {
            alpha: 0.5,
            visualizer_alpha: 0.8,
            media_blur: 0.0,
            ..Default::default()
        });
        ui.surface.fill(0);
        ui.compact_music(&frame, 0.0, &view)?;
        let sharp = ui.surface.clone();
        frame.volume.as_mut().unwrap().media_blur = 6.0;
        ui.surface.fill(0);
        ui.compact_music(&frame, 0.0, &view)?;
        assert_ne!(ui.surface, sharp);
        Ok(())
    }

    #[test]
    fn lifted_nav_tab_casts_soft_blurred_drop_shadow() -> super::super::Result<()> {
        let mut ui = Renderer::new(96, false)?;
        let mut frame = Frame {
            page: NotchView::Media,
            width: 480.0,
            height: 147.0,
            nav_alpha: 1.0,
            ..Default::default()
        };
        frame.icons[0] = crate::navigation::Icon {
            offset: 0.0,
            lift: 1.0,
            opacity: 1.0,
            visible: true,
            ..Default::default()
        };
        ui.surface.fill(200);
        let before = ui.surface.clone();
        ui.nav_tabs(&frame, 252.0, 0.0);
        let darkened = ui
            .surface
            .pixels()
            .zip(before.pixels())
            .filter(|(a, b)| a[0] < b[0] && a[0] > 0)
            .count();
        assert!(darkened > 20);
        Ok(())
    }

    #[test]
    fn continuous_island_morph_shadow_interpolates_between_notch_and_island() {
        let frame = Frame {
            width: 240.0,
            height: 36.0,
            radius: 16.0,
            ..Default::default()
        };
        let notch = ShadowRow::new(4.0, &frame, 0.0).opacity(2.0);
        let half = ShadowRow::new(4.0, &frame, 0.5).opacity(2.0);
        let island = ShadowRow::new(4.0, &frame, 1.0).opacity(2.0);
        assert!(notch > half && half > island);
    }

    #[test]
    fn blend_artwork_and_blurred_patch_preserve_alpha_for_dark_covers() -> super::super::Result<()>
    {
        let mut black_dst = Rgba([0, 0, 0, 0]);
        blend_artwork(&mut black_dst, Rgba([0, 0, 0, 255]), 1.0);
        assert_eq!(black_dst.0, [0, 0, 0, 255]);
        let mut semi_dst = Rgba([0, 0, 0, 0]);
        blend_artwork(&mut semi_dst, Rgba([200, 100, 50, 255]), 0.5);
        assert_eq!(semi_dst.0, [100, 50, 25, 128]);
        let mut ui = Renderer::new(96, false)?;
        ui.surface.fill(0);
        let mut patch = RgbaImage::new(24, 24);
        for y in 4..20 {
            for x in 4..20 {
                patch.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
        }
        blur_rgba_layer(&mut patch, &mut ui.blur_scratch, [1, 1, 1]);
        composite_over(&mut ui.surface, &patch, (16, 16), true);
        assert!(ui.surface.get_pixel(28, 28)[3] > 200);
        Ok(())
    }

    #[test]
    fn static_scene_ineligible_while_artwork_animates_or_blurs() -> super::super::Result<()> {
        let mut view = compact_music_view(false, "Clock Artwork")?;
        view.settings.expanded_widget = "clock".into();
        view.toggle(0.0);
        let time = SYSTEMTIME::default();
        assert!(StaticScene::new(&view.frame(1000.0), &time, &view, 0).is_some());
        let cover = RgbaImage::from_pixel(32, 32, Rgba([200, 80, 40, 255]));
        view.playback.artwork.load_with_backdrop(cover, 1000.0)?;
        view.playback.artwork.start_pending_out_blur(1050.0, false);
        assert!(StaticScene::new(&view.frame(1100.0), &time, &view, 0).is_none());
        Ok(())
    }

    #[test]
    fn flying_cover_draws_pin_and_shadow_and_hides_stationary_pins() -> super::super::Result<()> {
        let cover = RgbaImage::from_pixel(32, 32, Rgba([220, 40, 40, 255]));
        let mut view = compact_music_view(false, "Flying Pin")?;
        view.playback.artwork.load_with_backdrop(cover, 0.0)?;
        let mut ui = Renderer::new(96, false)?;
        let mut frame = view.frame(1000.0);
        (frame.content_alpha, frame.cover_alpha, frame.pin) = (1.0, 1.0, 1.0);
        let flying = crate::motion::FlyingCover {
            center: (-40.0, 50.0),
            size: 60.0,
            radius: 10.0,
            alpha: 1.0,
            shadow_opacity: 0.5,
            pin_size: 15.0,
        };
        frame.flying_cover = Some(flying);
        ui.surface.fill(0);
        ui.thumbnail(&frame, (&view.playback.artwork, false), (315.0, 82.5));
        assert!(ui.surface.pixels().all(|p| p.0 == [0; 4]));
        let bounds = CoverBounds {
            center: (f64::from(WIDTH) * 0.5 - 40.0, 50.0),
            half: 30.0,
            radius: 10.0,
            axes: (1.0, 1.0),
        };
        ui.flying_cover_shadow(bounds, 0.5);
        assert!(ui.surface.get_pixel(452, 82)[3] > 0);
        ui.surface.fill(0);
        ui.draw_flying_cover((&frame, flying), 0.0, &view.playback.artwork);
        let surface = &ui.surface;
        let pin = (70..90).flat_map(|y| (474..492).map(move |x| surface.get_pixel(x, y)[1]));
        assert!(pin.max().unwrap_or(0) > 150);
        Ok(())
    }

    #[test]
    fn compact_cover_hides_when_flagged_and_draws_glass_rim() -> super::super::Result<()> {
        let cover = RgbaImage::from_pixel(32, 32, Rgba([200, 40, 40, 255]));
        let mut view = compact_music_view(false, "Compact Pose")?;
        view.playback.artwork.load_with_backdrop(cover, 0.0)?;
        let mut ui = Renderer::new(96, false)?;
        let mut frame = view.frame(1000.0);
        let bounds = CoverBounds {
            center: (400.0, 20.0),
            half: 11.0,
            radius: 6.0,
            axes: (1.0, 1.0),
        };
        frame.music = Some(crate::compact_music::Pose {
            alpha: 1.0,
            cover_alpha: 1.0,
            cover_scale: 1.0,
            axes: (1.0, 1.0),
            hide_cover: true,
        });
        ui.surface.fill(0);
        ui.compact_cover((&frame, &view), bounds, 0.0);
        assert!(ui.surface.pixels().all(|p| p.0 == [0; 4]));
        ui.cover_rim(bounds, (1.0, 1.0));
        assert!(ui.surface.get_pixel(400, 9)[3] > 0);
        Ok(())
    }

    #[test]
    fn media_content_width_tracks_live_width_only_when_settled() -> super::super::Result<()> {
        let mut view = compact_music_view(false, "Width Tween")?;
        view.toggle(0.0);
        let morph = view.frame(100.0);
        assert!(view.running());
        assert!((media_content_width(&morph, &view) - morph.expanded_width()).abs() < 1e-6);
        let mut settled = view.frame(1000.0);
        assert!(!view.running());
        settled.width = 412.0;
        assert!((media_content_width(&settled, &view) - 412.0).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn volume_cover_blur_ramps_smoothly_without_threshold_jump() -> super::super::Result<()> {
        let mut view = compact_music_view(false, "Smooth Blur")?;
        let frame = view.frame(1000.0);
        let sample = |blur| {
            let mut f = frame;
            f.volume = Some(crate::volume::Pose {
                media_blur: blur,
                ..Default::default()
            });
            volume_cover_blur(&f, 0.8, true)
        };
        assert!(sample(0.2) < sample(0.35) && sample(0.35) < sample(0.36));
        Ok(())
    }

    #[test]
    fn volume_media_blur_only_blurs_compact_cover() -> super::super::Result<()> {
        let cover = checker_cover([240, 40, 40, 255], [10, 10, 10, 255]);
        let mut view = compact_music_view(false, "Only Cover")?;
        view.playback.artwork.load_with_backdrop(cover, 0.0)?;
        let mut ui = Renderer::new(96, false)?;
        let mut frame = view.frame(1000.0);
        frame.pin = 1.0;
        frame.volume = Some(crate::volume::Pose {
            alpha: 0.5,
            visualizer_alpha: 0.9,
            media_blur: 0.0,
            ..Default::default()
        });
        ui.surface.fill(0);
        ui.compact_music(&frame, 0.0, &view)?;
        let sharp = ui.surface.clone();
        if let Some(vol) = &mut frame.volume {
            vol.media_blur = 6.0;
        }
        ui.surface.fill(0);
        ui.compact_music(&frame, 0.0, &view)?;
        let left = (f64::from(WIDTH) - frame.width) * 0.5;
        let bar_x = crate::canvas::pixel_bound(left + frame.width - 24.0);
        let bar_end = crate::canvas::pixel_bound(left + frame.width - 4.0);
        for y in 4..26 {
            for x in bar_x..bar_end {
                assert_eq!(ui.surface.get_pixel(x, y), sharp.get_pixel(x, y));
            }
        }
        assert_ne!(ui.surface, sharp);
        Ok(())
    }

    #[test]
    fn cover_has_straight_edge_aa_at_unit_zoom_and_no_smear_when_shrunk() -> super::super::Result<()>
    {
        let image = RgbaImage::from_pixel(32, 32, Rgba([240, 240, 240, 255]));
        let mut ui = Renderer::new(96, false)?;
        let bounds = CoverBounds {
            center: (100.3, 100.0),
            half: 11.0,
            radius: 4.0,
            axes: (1.0, 1.0),
        };
        ui.surface.fill(0);
        ui.cover(&image, bounds, (1.0, 1.0, 1.0));
        let aa_px = ui.surface.get_pixel(111, 100)[3];
        assert!(aa_px > 0 && aa_px < 255);
        let expanded = CoverBounds {
            center: (100.0, 100.0),
            half: 51.0,
            radius: 14.0,
            axes: (1.0, 1.0),
        };
        ui.surface.fill(0);
        ui.cover(&image, expanded, (1.0, 1.0, 0.88));
        assert_eq!(ui.surface.get_pixel(149, 100)[3], 0);
        assert_eq!(ui.surface.get_pixel(100, 100)[3], 255);
        Ok(())
    }

    #[test]
    fn pending_out_blur_works_without_backdrop_and_zoomed_lyrics_renders()
    -> super::super::Result<()> {
        let cover = checker_cover([240, 40, 40, 255], [10, 10, 10, 255]);
        let mut view = compact_music_view(false, "No Backdrop")?;
        view.playback.artwork.current = Some(cover);
        view.playback.artwork.start_pending_out_blur(1000.0, false);
        let pending = view.frame(1150.0);
        let mut ui = Renderer::new(96, false)?;
        let sharp = draw_with_blur(&mut ui, &mut view, &pending, false)?;
        let blurred = draw_with_blur(&mut ui, &mut view, &pending, true)?;
        assert_ne!(blurred, sharp);
        view.playback.lyrics.set_active_for_test(true);
        ui.surface.fill(0);
        ui.draw_lyrics((&view, MediaPalette::default()), (252.0, 84.0), (0.96, 1.0))?;
        Ok(())
    }

    fn settled_clock_renderer() -> super::super::Result<(MainView, Renderer)> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings.expanded_widget = "clock".into();
        view.toggle(0.0);
        let mut ui = Renderer::new(96, false)?;
        ui.configure(&view.settings);
        Ok((view, ui))
    }

    fn draw_at(
        ui: &mut Renderer,
        view: &mut MainView,
        now: f64,
        time: &SYSTEMTIME,
    ) -> super::super::Result<()> {
        let frame = view.frame(now);
        ui.draw(&frame, time, view)
    }

    #[test]
    fn hovered_clock_widget_leaves_no_rim_artifacts_and_animates_back_to_rest()
    -> super::super::Result<()> {
        let (mut view, mut ui) = settled_clock_renderer()?;
        let t0 = SYSTEMTIME::default();
        let t1 = SYSTEMTIME { wSecond: 1, ..t0 };
        draw_at(&mut ui, &mut view, 1000.0, &t0)?;
        let rest = ui.surface.clone();
        assert!(ui.previous.is_some());

        let widgets = crate::widgets::Widgets::get(&mut ui.widgets, 96)?;
        assert!(widgets.hover.set(true, "clock", (1000.0, false)));
        draw_at(&mut ui, &mut view, 1500.0, &t0)?;
        let hovered_t0 = ui.surface.clone();
        draw_at(&mut ui, &mut view, 2500.0, &t1)?;
        assert!(ui.previous.is_none());

        let (_, mut fresh) = settled_clock_renderer()?;
        let fresh_w = crate::widgets::Widgets::get(&mut fresh.widgets, 96)?;
        assert!(fresh_w.hover.set(true, "clock", (1000.0, false)));
        draw_at(&mut fresh, &mut view, 2500.0, &t1)?;
        assert_eq!(ui.surface, fresh.surface);

        assert!(
            ui.widgets_mut()
                .unwrap()
                .hover
                .set(false, "clock", (2500.0, false))
        );
        draw_at(&mut ui, &mut view, 2600.0, &t0)?;
        assert!(ui.surface != hovered_t0 && ui.surface != rest && ui.previous.is_none());
        draw_at(&mut ui, &mut view, 3000.0, &t0)?;
        assert!(ui.surface == rest && ui.previous.is_some());
        Ok(())
    }

    #[test]
    fn clear_outside_zeros_all_pixels_outside_shrunk_compact_shell() -> super::super::Result<()> {
        let mut ui = Renderer::new(96, false)?;
        let expanded = Frame {
            width: 920.0,
            height: 268.0,
            radius: 24.0,
            ..Frame::default()
        };
        ui.surface.fill(255);
        ui.shell(&expanded, 0.0);
        let old = ui.last_bounds.unwrap();
        assert!(old.right - old.left >= 920 && old.bottom >= 268);

        let compact = Frame {
            width: 220.0,
            height: 36.0,
            radius: 16.0,
            ..Frame::default()
        };
        ui.shell(&compact, 0.0);
        let new = ui.last_bounds.unwrap();
        assert!(new.right < old.right && new.bottom < old.bottom);
        for (x, y, px) in ui.surface.enumerate_pixels() {
            if x < new.left || x >= new.right || y >= new.bottom {
                assert_eq!(px.0, [0; 4], "stale pixel at ({x},{y})");
            }
        }
        Ok(())
    }

    #[test]
    fn clear_outside_and_configure_never_touch_rows_below_dirty_bounds() -> super::super::Result<()>
    {
        let mut ui = Renderer::new(96, false)?;
        let compact = Frame {
            width: 220.0,
            height: 36.0,
            radius: 16.0,
            ..Frame::default()
        };
        ui.shell(&compact, 0.0);
        let bounds = ui.last_bounds.unwrap();
        assert!(bounds.bottom < ui.surface.height());

        // Plant a sentinel pixel strictly outside `bounds` to verify steady-state
        // compact repaints and `configure` tweaks never touch untouched bottom rows.
        let sentinel_row = ui.surface.height() - 1;
        let sentinel = image::Rgba([11, 22, 33, 44]);
        ui.surface.put_pixel(0, sentinel_row, sentinel);

        ui.configure(&vnotch_core::settings::NotchSettings::default());
        assert!(ui.last_bounds.is_some());
        ui.shell(&compact, 0.0);
        assert_eq!(ui.dirty.bottom, bounds.bottom);
        assert_eq!(ui.dirty.left, bounds.left);
        assert_eq!(ui.dirty.right, bounds.right);
        assert_eq!(*ui.surface.get_pixel(0, sentinel_row), sentinel);
        Ok(())
    }

    #[test]
    fn settled_compact_draw_releases_offscreen_views_and_scratch() -> super::super::Result<()> {
        let mut ui = Renderer::new(96, false)?;
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.set_reduced(true);
        view.navigate(NotchView::Secondary, 100.0);
        ui.draw(&view.frame(100.0), &SYSTEMTIME::default(), &view)?;
        view.navigate(NotchView::Timer, 200.0);
        ui.draw(&view.frame(200.0), &SYSTEMTIME::default(), &view)?;
        assert!(ui.tray.is_some() && ui.timer.is_some());

        ui.panel_scratch = RgbaImage::new(64, 64);
        ui.patch_scratch = RgbaImage::new(64, 64);
        ui.blur_scratch = vec![1; 1024];
        ui.mask_scratch = vec![2; 1024];
        ui.sample_columns = vec![[0; 4]; 64];
        ui.artwork_columns = vec![(0.0, None); 64];
        ui.scaled_columns = vec![None; 64];
        ui.dial.raw = vec![[0; 4]; 64];
        ui.text_strip.raw = vec![[0; 4]; 64];

        view.navigate(NotchView::Compact, 300.0);
        ui.draw(&view.frame(300.0), &SYSTEMTIME::default(), &view)?;
        assert!(
            ui.tray.is_none()
                && ui.timer.is_none()
                && ui.camera.is_none()
                && ui.usage.is_none()
                && ui.mixer.is_none()
                && ui.lyrics.is_none()
                && ui.volume.is_none()
                && ui.privacy_base.is_none()
                && ui.notice.is_none()
                && ui.quota.is_none()
                && ui.device_panel.is_none()
                && ui.charge_panel.is_none()
        );
        assert_eq!(
            ui.panel_scratch.as_raw().capacity()
                + ui.patch_scratch.as_raw().capacity()
                + ui.blur_scratch.capacity()
                + ui.mask_scratch.capacity()
                + ui.sample_columns.capacity()
                + ui.artwork_columns.capacity()
                + ui.scaled_columns.capacity()
                + ui.dial.raw.capacity()
                + ui.text_strip.raw.capacity(),
            0
        );
        Ok(())
    }

    #[test]
    fn settled_compact_hover_allows_spectrum_fast_path_in_notch_mode() -> super::super::Result<()> {
        let mut view = compact_music_view(false, "Short")?;
        view.settings.corner_radius = 16;
        view.settings.enable_notch_border = false;
        view.load_settings(&view.settings.clone_clean());
        let cover = checker_cover([240, 40, 40, 255], [20, 20, 20, 255]);
        view.playback.artwork.load_with_backdrop(cover, 0.0)?;
        let _ = view.frame(0.0);
        let mut ui = Renderer::new(96, false)?;
        ui.configure(&view.settings);
        view.music.set_thumbnail_hovered(true, 1000.0);
        let settled = view.frame(1600.0);
        assert!(settled.compact_hover.active());
        ui.draw(&settled, &SYSTEMTIME::default(), &view)?;
        assert!(ui.spectrum.is_some());
        assert!(ui.redraw_spectrum(&view.frame(1620.0), &view)?);
        Ok(())
    }

    #[test]
    fn play_pause_renders_distinct_play_and_pause_glyphs_with_default_shadow()
    -> super::super::Result<()> {
        let mut paused_ui = Renderer::new(96, false)?;
        let bg = Rgba([160, 140, 40, 0]);
        for px in paused_ui.surface.pixels_mut() {
            *px = bg;
        }
        paused_ui.draw_play_pause((100.0, 100.0), (1.0, [255; 3], true), (1.0, 0.0));
        // Play triangle fills center, tapers toward right nose, casts dark shadow, keeps alpha=0.
        let play_center = paused_ui.surface.get_pixel(100, 100).0;
        let play_top_left = paused_ui.surface.get_pixel(96, 95).0;
        let play_top_right = paused_ui.surface.get_pixel(104, 95).0;
        let play_shadow = paused_ui.surface.get_pixel(100, 109).0;
        assert!(play_center[0] > 230 && play_center[3] == 0);
        assert!(play_top_left[0] > 230 && play_top_right[0] < 180);
        assert!(play_shadow[0] < bg[0] && play_shadow[3] == 0);

        let mut playing_ui = Renderer::new(96, false)?;
        for px in playing_ui.surface.pixels_mut() {
            *px = bg;
        }
        playing_ui.draw_play_pause((100.0, 100.0), (1.0, [255; 3], true), (1.0, 1.0));
        // Pause bars leave center gap dark and illuminate symmetric left and right bars.
        let pause_center = playing_ui.surface.get_pixel(100, 100).0;
        let pause_left = playing_ui.surface.get_pixel(96, 100).0;
        let pause_right = playing_ui.surface.get_pixel(104, 100).0;
        let pause_shadow = playing_ui.surface.get_pixel(96, 109).0;
        assert!(pause_center[0] < bg[0] && pause_center[3] == 0);
        assert!(pause_left[0] > 230 && pause_right[0] > 230);
        assert!(pause_shadow[0] < bg[0] && pause_shadow[3] == 0);
        assert_ne!(paused_ui.surface, playing_ui.surface);
        Ok(())
    }

    #[test]
    fn widget_day_renders_full_bright_matching_month_header() -> super::super::Result<()> {
        let mut ui = Renderer::new(96, false)?;
        ui.surface.fill(0);
        ui.draw_widget_day((60.0, 60.0), (1.0, 1.0), 27)?;
        let peak = (40..80_u32)
            .flat_map(|y| (40..80_u32).map(move |x| (x, y)))
            .map(|(x, y)| ui.surface.get_pixel(x, y).0[0])
            .max()
            .unwrap_or(0);
        assert!(peak >= 245, "widget day peak brightness {peak} is too dim");
        Ok(())
    }

    #[test]
    fn vietnamese_digital_clock_separates_month_and_shows_full_greeting() -> super::super::Result<()>
    {
        for dpi in [96_u32, 120] {
            let scale = f64::from(dpi) / 96.0;
            let mut renderer = Renderer::new(dpi, false)?;
            let mut view = MainView::new(crate::Layout {
                island: false,
                widget: true,
            })?;
            view.settings.language = "vi".into();
            view.settings.expanded_widget = "digitalclock".into();
            view.settings.enable_hello_greeting = true;
            view.toggle(0.0);
            let frame = view.frame(1500.0);
            let time = SYSTEMTIME {
                wYear: 2026,
                wMonth: 12,
                wDay: 27,
                wHour: 16,
                wMinute: 21,
                ..Default::default()
            };
            renderer.configure(&view.settings);
            renderer.draw(&frame, &time, &view)?;
            assert!(
                renderer.month_width > 40.0,
                "expected wide Vietnamese month width at {dpi} DPI, got {}",
                renderer.month_width
            );
            let left =
                (f64::from(WIDTH) - media_content_width(&frame, &view)) / 2.0 + frame.media_x;
            let base_y = renderer.shell_top(&frame) + frame.content_y + frame.widget_y + 80.5;
            let gap_start = crate::canvas::pixel_bound(
                ((left + 325.0 + renderer.month_width + 1.0) * scale).floor(),
            );
            let gap_end = crate::canvas::pixel_bound(
                ((left + 325.0 + renderer.month_width + 5.0) * scale).ceil(),
            );
            let y0 = crate::canvas::pixel_bound(((base_y - 16.0) * scale).floor());
            let y1 = crate::canvas::pixel_bound(((base_y - 4.0) * scale).ceil());
            let clean_col = (gap_start..=gap_end)
                .any(|col| (y0..=y1).all(|row| renderer.surface.get_pixel(col, row).0[0] < 16));
            assert!(
                clean_col,
                "month label overlapped digital clock at {dpi} DPI (month_width={})",
                renderer.month_width
            );

            // Greeting renders beyond the old 94 DIP cap (left of x=362) without ellipsis.
            let greeting = renderer.locale.get("greeting.enjoyDay");
            let mut font = Font::new(dpi)?;
            let adv = font.label(&greeting, 10.0)?.advance / scale;
            assert!(
                adv > 94.0 && adv <= 136.0,
                "unexpected vi greeting width {adv}"
            );
            let greet_x0 = crate::canvas::pixel_bound(((left + 322.0) * scale).floor());
            let greet_x1 = crate::canvas::pixel_bound(((left + 360.0) * scale).ceil());
            let gy0 = crate::canvas::pixel_bound(((base_y + 27.0) * scale).floor());
            let gy1 = crate::canvas::pixel_bound(((base_y + 39.0) * scale).ceil());
            let left_ink = (gy0..=gy1)
                .flat_map(|row| (greet_x0..=greet_x1).map(move |col| (col, row)))
                .any(|(col, row)| renderer.surface.get_pixel(col, row).0[0] > 40);
            assert!(
                left_ink,
                "expected full Vietnamese greeting to extend cleanly into left column at {dpi} DPI"
            );
        }
        Ok(())
    }

    #[test]
    fn vietnamese_calendar_shows_spaced_month_and_full_greeting() -> super::super::Result<()> {
        let time = SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDay: 27,
            wHour: 19,
            wMinute: 26,
            ..Default::default()
        };
        for dpi in [96_u32, 120, 144] {
            let scale = f64::from(dpi) / 96.0;
            let mut renderer = Renderer::new(dpi, false)?;
            let mut view = MainView::new(crate::Layout {
                island: false,
                widget: true,
            })?;
            view.settings.language = "vi".into();
            view.settings.expanded_widget = "calendar".into();
            view.settings.enable_hello_greeting = true;
            view.toggle(0.0);
            let frame = view.frame(1500.0);
            renderer.configure(&view.settings);
            renderer.draw(&frame, &time, &view)?;
            let left =
                (f64::from(WIDTH) - media_content_width(&frame, &view)) / 2.0 + frame.media_x;
            let base_y = renderer.shell_top(&frame) + frame.content_y + frame.widget_y + 80.5;
            let x0 = crate::canvas::pixel_bound(((left + 322.0) * scale).floor());
            let x1 = crate::canvas::pixel_bound(((left + 360.0) * scale).ceil());
            let y0 = crate::canvas::pixel_bound(((base_y + 27.0) * scale).floor());
            let y1 = crate::canvas::pixel_bound(((base_y + 39.0) * scale).ceil());
            let left_ink = (y0..=y1)
                .flat_map(|r| (x0..=x1).map(move |c| (c, r)))
                .any(|(c, r)| renderer.surface.get_pixel(c, r).0[0] > 40);
            assert!(left_ink, "calendar vi greeting truncated at {dpi} DPI");
        }
        let mut renderer = Renderer::new(144, false)?;
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings.language = "vi".into();
        view.settings.expanded_widget = "wordclock".into();
        view.toggle(0.0);
        renderer.configure(&view.settings);
        renderer.draw(&view.frame(1500.0), &time, &view)?;
        Ok(())
    }

    #[test]
    fn hovered_progress_bar_head_has_no_outside_bleed_or_ghost_cap() -> super::super::Result<()> {
        let mut ui = Renderer::new(96, false)?;
        let bg = Rgba([20, 16, 12, 0]);
        for px in ui.surface.pixels_mut() {
            *px = bg;
        }
        let mut pose = crate::media::TransportPose::default();
        pose.seek_hover = 1.0;
        pose.seek_active = true;
        pose.palette = MediaPalette::from_tint(Some([215, 117, 72]));
        ui.progress_bar((100.0, 80.0), (1.0, 0.5), &pose);
        let head_x = 190_u32;
        assert_eq!(ui.surface.get_pixel(head_x, 72).0, bg.0);
        assert_eq!(ui.surface.get_pixel(head_x, 88).0, bg.0);
        assert_eq!(ui.surface.get_pixel(head_x + 3, 80).0, [38, 38, 38, 0]);
        Ok(())
    }

    #[test]
    fn glass_shell_exterior_shadow_fast_path_matches_scalar_bit_for_bit() -> super::super::Result<()>
    {
        for dpi in [96_u32, 120, 144] {
            for glow_level in [0.0_f64, 0.15, 0.35] {
                let mut view = MainView::new(crate::Layout {
                    island: false,
                    widget: true,
                })?;
                view.settings.notch_style = "liquidglass".into();
                view.toggle(0.0);
                let mut frame = view.frame(1200.0);
                frame.glow = glow_level;
                let mut ui = Renderer::new(dpi, false)?;
                ui.configure(&view.settings);
                // Populate interior with opaque, translucent, and empty pixels covering 0..=255.
                let ui_w = ui.surface.width() as usize;
                for (y, row) in ui
                    .surface
                    .as_mut()
                    .as_chunks_mut::<4>()
                    .0
                    .chunks_exact_mut(ui_w)
                    .enumerate()
                {
                    for (x, px) in row.iter_mut().enumerate() {
                        *px = match (x + y) % 4 {
                            0 => [0, 0, 0, 0],
                            1 => [
                                u8::try_from((x * 7 + y) % 256).unwrap_or(0),
                                u8::try_from((x * 3 + y * 5) % 256).unwrap_or(0),
                                u8::try_from((x * 11 + y * 2) % 256).unwrap_or(0),
                                255,
                            ],
                            2 => {
                                let a = u8::try_from((x * 5 + y * 13) % 255).unwrap_or(0);
                                [a.min(180), a.min(90), a.min(220), a]
                            }
                            _ => [
                                u8::try_from((x * 17) % 256).unwrap_or(0),
                                u8::try_from((y * 19) % 256).unwrap_or(0),
                                85,
                                255,
                            ],
                        };
                    }
                }
                let (power, spread, shadow) = (3.2, 24.0, 0.55);
                let top = ui.shell_top(&frame);
                let scale = ui.scale;
                let center = f64::from(WIDTH) * 0.5;
                let extent = frame.width * 0.5 + spread + 2.0;
                let columns = ui.columns(center - extent, center + extent);
                let rows = ui.rows(0.0, top + frame.height + spread + 4.0);
                let mut reference = ui.surface.clone();
                ui.glass_shell(&frame, top, (power, spread, shadow));

                let island_t = ui.island_t(&frame);
                let profile = GlassShadow {
                    frame: &frame,
                    island_t,
                    power,
                    scale,
                    strength: shadow,
                    normalization: 20.0 / spread.max(1.0),
                };
                let stride = reference.width() as usize;
                let (pixels, _) = reference.as_mut().as_chunks_mut::<4>();
                let (active_rows, below) = pixels.split_at_mut(rows.end as usize * stride);
                below.fill([0, 0, 0, 0]);
                for row_px in active_rows.chunks_exact_mut(stride) {
                    row_px[..columns.start as usize].fill([0, 0, 0, 0]);
                    row_px[columns.end as usize..].fill([0, 0, 0, 0]);
                }
                for row in rows {
                    let y = (f64::from(row) + 0.5) / scale - top;
                    let shade = ShadowRow::glass(y, &frame, island_t, profile.normalization);
                    let line = &mut active_rows[row as usize * stride..];
                    for col in columns.clone() {
                        let x = (f64::from(col) + 0.5) / scale - center;
                        profile.composite_pixel(
                            image::Pixel::from_slice_mut(&mut line[col as usize]),
                            Some(&shade),
                            (x, y),
                        );
                    }
                }
                for y in 0..ui.surface.height() {
                    for x in 0..ui.surface.width() {
                        let got = ui.surface.get_pixel(x, y).0;
                        let exp = reference.get_pixel(x, y).0;
                        assert_eq!(
                            got, exp,
                            "glass_shell mismatch at dpi={dpi} glow={glow_level} ({x},{y})"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Test fixed-point shadow weights fit in u32/u8"
    )]
    fn content_shadow_row_bounds_and_fast_compose_match_scalar_bit_for_bit()
    -> super::super::Result<()> {
        for (scale, shadow_alpha) in [(1.0_f64, 1.0_f64), (1.25, 0.65), (1.5, 0.0)] {
            let mut layer = RgbaImage::new(96, 80);
            for y in 26..42 {
                for x in 18..64 {
                    let px = match (x + y) % 4 {
                        0 => [255, 180, 90, 255],
                        1 => [80, 120, 40, 140],
                        2 => [160, 0, 0, 0],
                        _ => [0, 0, 0, 0],
                    };
                    layer.put_pixel(x, y, Rgba(px));
                }
            }
            let clip = Clip {
                left: 6,
                top: 4,
                right: 90,
                bottom: 76,
            };
            let mut fast = ContentShadow::default();
            fast.capture(&layer, clip, scale)?;

            // Full-frame reference blur + scalar compose.
            let (clip_w, clip_h) = (clip.right - clip.left, clip.bottom - clip.top);
            let mut ref_ink = Vec::with_capacity((clip_w * clip_h) as usize);
            let mut ref_blur = Vec::with_capacity((clip_w * clip_h) as usize);
            for y in clip.top..clip.bottom {
                for x in clip.left..clip.right {
                    let [r, g, b, a] = layer.get_pixel(x, y).0;
                    let alpha = a.max(r).max(g).max(b);
                    ref_ink.push([r, g, b, alpha]);
                    ref_blur.push(alpha);
                }
            }
            let mut scratch = Vec::new();
            blur_shadow(&mut ref_blur, &mut scratch, (clip_w, clip_h), 8.0 * scale)?;
            assert_eq!(fast.blurred, ref_blur, "blur mismatch at scale={scale}");

            let mut dst_fast = RgbaImage::from_fn(96, 80, |x, y| {
                Rgba([
                    u8::try_from((x * 7 + y * 3) % 256).unwrap_or(0),
                    u8::try_from((x * 5 + y * 11) % 256).unwrap_or(0),
                    u8::try_from((x * 13 + y * 2) % 256).unwrap_or(0),
                    if (x + y) % 3 == 0 { 255 } else { 190 },
                ])
            });
            let mut dst_ref = dst_fast.clone();
            fast.compose(&mut dst_fast, clip, (scale, shadow_alpha));

            let depth = vnotch_core::platform::round_to_i32_ties_even(1.2 * scale)
                .max(0)
                .cast_unsigned();
            let offset = depth as usize * clip_w as usize;
            let shade_q16 = (shadow_alpha.clamp(0.0, 1.0) * (65_536.0 / 510.0)).round() as u32;
            for y in clip.top..clip.bottom {
                for x in clip.left..clip.right {
                    let idx = (y - clip.top) as usize * clip_w as usize + (x - clip.left) as usize;
                    let ink = ref_ink[idx];
                    let shade = if idx >= offset {
                        ref_blur[idx - offset]
                    } else {
                        0
                    };
                    if ink[3] > 0 || shade > 0 {
                        let px = dst_ref.get_pixel_mut(x, y);
                        let ink_keep_q16 = (u64::from(255 - ink[3]) * 65_793 + 128) >> 8;
                        let inv_shade = 65_536_u32.saturating_sub(u32::from(shade) * shade_q16);
                        let keep_q16 =
                            ((ink_keep_q16 * u64::from(inv_shade) + 32_768) >> 16) as u32;
                        for c in 0..3 {
                            px[c] = (((u32::from(px[c]) * keep_q16 + 32_768) >> 16) as u8)
                                .saturating_add(ink[c]);
                        }
                        px[3] = 255 - (((u32::from(255 - px[3]) * keep_q16 + 32_768) >> 16) as u8);
                    }
                }
            }
            assert_eq!(
                dst_fast, dst_ref,
                "compose mismatch at scale={scale} shadow_alpha={shadow_alpha}"
            );
        }
        // Clip-width resize must recompute row_has_ink even when new rows match stale stride bytes.
        let mut wide_layer = RgbaImage::new(20, 8);
        for x in 0..10 {
            wide_layer.put_pixel(x, 1, Rgba([255, 255, 255, 255]));
        }
        let wide_clip = Clip {
            left: 0,
            top: 0,
            right: 20,
            bottom: 4,
        };
        let mut resized = ContentShadow::default();
        resized.capture(&wide_layer, wide_clip, 1.0)?;
        assert!(!resized.row_has_ink[2]);
        let mut narrow_layer = RgbaImage::new(20, 8);
        for x in 0..10 {
            narrow_layer.put_pixel(x, 2, Rgba([255, 255, 255, 255]));
        }
        let narrow_clip = Clip {
            left: 0,
            top: 0,
            right: 10,
            bottom: 8,
        };
        resized.capture(&narrow_layer, narrow_clip, 1.0)?;
        assert!(resized.row_has_ink[2]);
        let mut fresh = ContentShadow::default();
        fresh.capture(&narrow_layer, narrow_clip, 1.0)?;
        assert_eq!(resized.blurred, fresh.blurred);
        assert_eq!(resized.active_rows, fresh.active_rows);
        let mut out_resized = RgbaImage::from_pixel(20, 8, Rgba([40, 60, 80, 255]));
        let mut out_fresh = out_resized.clone();
        resized.compose(&mut out_resized, narrow_clip, (1.0, 1.0));
        fresh.compose(&mut out_fresh, narrow_clip, (1.0, 1.0));
        assert_eq!(out_resized, out_fresh);
        Ok(())
    }

    #[test]
    fn idle_compact_draw_trims_oversized_panel_and_blur_scratch() -> super::super::Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        let mut ui = Renderer::new(96, false)?;
        ui.panel_scratch = RgbaImage::new(WIDTH, HEIGHT);
        ui.blur_scratch = vec![0; 128 * 1024];
        ui.mask_scratch = vec![0; 128 * 1024];
        let frame = view.frame(0.0);
        ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
        assert_eq!(ui.panel_scratch.dimensions(), (0, 0));
        assert_eq!(ui.panel_scratch.as_raw().capacity(), 0);
        assert_eq!(ui.blur_scratch.capacity(), 0);
        assert_eq!(ui.mask_scratch.capacity(), 0);
        Ok(())
    }
}

#[cfg(test)]
mod cold_start_tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn assert_all_secondary_atlases_uninitialized(stage: &str) {
        let atlases = [
            ("icons.png", main_atlas_initialized()),
            ("network-header.png", network_header_initialized()),
            (
                "battery-icons.png",
                crate::battery_view::atlas_initialized(),
            ),
            (
                "bluetooth-icons.png",
                crate::bluetooth_view::atlas_initialized(),
            ),
            ("camera-icons.png", crate::camera_view::atlas_initialized()),
            (
                "display-icons.png",
                crate::display_view::atlas_initialized(),
            ),
            ("mixer-icons.png", crate::mixer_view::atlas_initialized()),
            (
                "network-icons.png",
                crate::network_view::atlas_initialized(),
            ),
            (
                "notification-icon.png",
                crate::notification_view::atlas_initialized(),
            ),
            (
                "onboarding flags",
                crate::onboarding::any_flag_initialized(),
            ),
            ("power-icons.png", crate::power_view::atlas_initialized()),
            (
                "settings-icons.png",
                crate::settings_view::atlas_initialized(),
            ),
            ("QR.PNG", crate::settings_view::qr_initialized()),
            (
                "system-tray-icons.png",
                crate::system_tray::atlas_initialized(),
            ),
            ("tray PNGs", crate::tray_view::atlas_initialized()),
            ("usage-icons.png", crate::usage_view::atlas_initialized()),
        ];
        for (name, initialized) in atlases {
            assert!(!initialized, "{stage}: {name} decoded eagerly");
        }
    }

    fn test_target(image: &mut RgbaImage) -> Target<'_> {
        let clip = Clip {
            left: 0,
            top: 0,
            right: image.width(),
            bottom: image.height(),
        };
        Target {
            image,
            clip,
            origin: (0.0, 0.0),
            scale: 1.0,
            opacity: 1.0,
        }
    }

    fn verify_bluetooth_and_power_lazy_draw(
        renderer: &mut Renderer,
        locale: &vnotch_core::i18n::LocaleService,
    ) -> super::super::Result<()> {
        let mut bluetooth = crate::bluetooth_view::View::new(96)?;
        let mut power = crate::power_view::View::new(96)?;
        assert_all_secondary_atlases_uninitialized("after bluetooth/power constructors");
        bluetooth.draw(
            &crate::bluetooth::Menu::sample("Devices3"),
            locale,
            "default",
        )?;
        assert!(
            crate::bluetooth_view::atlas_initialized() && !crate::power_view::atlas_initialized()
        );
        let device = crate::device_notice::Connection {
            name: "Studio Headphones".into(),
            icon: 1,
            connected: true,
        };
        renderer.prepare_device_panel(&device)?;
        let mut scratch = RgbaImage::new(720, 380);
        if let Some(panel) = &mut renderer.device_panel {
            let pose = crate::device_notice::Pose {
                alpha: 1.0,
                y: 0.0,
                icon_scale: 1.0,
                sx: 1.0,
                sy: 1.0,
                roll_ms: 0.0,
            };
            panel.draw(test_target(&mut scratch), (220.0, pose), &device)?;
        }
        power.draw(&crate::power_view::Menu::default(), None, locale, "default")?;
        assert!(crate::power_view::atlas_initialized());
        let rtl_locale = vnotch_core::i18n::LocaleService::new(&[]);
        rtl_locale.set_language("ar");
        bluetooth.draw(
            &crate::bluetooth::Menu::sample("Wireless7"),
            &rtl_locale,
            "default",
        )
    }

    fn verify_display_network_and_tray_menu_lazy_draw(
        locale: &vnotch_core::i18n::LocaleService,
    ) -> super::super::Result<()> {
        let mut network = crate::network_view::View::new(96)?;
        let mut display = crate::display_view::View::new(96)?;
        let mut system_tray = crate::system_tray::View::new(
            96,
            locale,
            &crate::system_tray::State {
                hidden: false,
                invisible: false,
            },
        )?;
        assert!(
            !crate::display_view::atlas_initialized() && !crate::network_view::atlas_initialized()
        );
        assert!(!crate::system_tray::atlas_initialized());
        display.draw(&crate::display::Menu::sample("Custom"), locale, "default")?;
        assert!(crate::display_view::atlas_initialized());
        let net_menu = crate::network_view::Menu::new(
            crate::network::Page::Network,
            &crate::network::Snapshot::default(),
            locale,
            false,
        );
        network.draw(&net_menu, locale, "default")?;
        assert!(crate::network_view::atlas_initialized());
        let _ =
            system_tray.opening(&crate::system_tray::Menu::default(), (0.0, 1.0), (0.5, 0.5))?;
        assert!(crate::system_tray::atlas_initialized());
        Ok(())
    }

    fn verify_settings_lazy_draw() -> super::super::Result<()> {
        let mut settings = crate::settings_view::SettingsView::new(96)?;
        assert!(
            !crate::settings_view::atlas_initialized() && !crate::settings_view::qr_initialized()
        );
        let defaults = vnotch_core::settings::NotchSettings::default();
        let appearance = crate::settings_editor::Editor::new(
            &defaults,
            crate::settings_editor::Section::Appearance,
        );
        settings.draw(&appearance)?;
        assert!(crate::settings_view::atlas_initialized() && main_atlas_initialized());
        assert!(!crate::settings_view::qr_initialized());
        let donating = crate::settings_editor::Editor::new(
            &defaults,
            crate::settings_editor::Section::Donating,
        );
        settings.draw(&donating)?;
        assert!(crate::settings_view::qr_initialized());
        Ok(())
    }

    fn verify_notch_panels_lazy_draw(
        locale: &vnotch_core::i18n::LocaleService,
    ) -> super::super::Result<()> {
        let mut tray = crate::tray_view::TrayView::new(96, locale)?;
        let mut usage = crate::usage_view::UsageView::new(96, locale)?;
        let mut mixer = crate::mixer_view::MixerView::new(96, locale)?;
        let mut camera = crate::camera_view::CameraView::new(96, locale)?;
        assert!(!crate::tray_view::atlas_initialized() && !crate::usage_view::atlas_initialized());
        assert!(
            !crate::mixer_view::atlas_initialized() && !crate::camera_view::atlas_initialized()
        );
        let mut scratch = RgbaImage::new(720, 380);
        mixer.draw(
            test_target(&mut scratch),
            &crate::mixer::Mixer::default(),
            0.0,
        )?;
        assert!(crate::mixer_view::atlas_initialized());
        let mut expanded = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        expanded.toggle(0.0);
        expanded.camera.failed = true;
        expanded.settings.ai_usage_show_codex = true;
        let frame = expanded.frame(1000.0);
        camera.draw(test_target(&mut scratch), &expanded, &frame)?;
        assert!(crate::camera_view::atlas_initialized());
        usage.draw(test_target(&mut scratch), &frame, &expanded, locale)?;
        assert!(crate::usage_view::atlas_initialized());
        tray.draw(test_target(&mut scratch), &expanded, &frame)?;
        assert!(crate::tray_view::atlas_initialized());
        Ok(())
    }

    fn verify_overlays_and_flags_lazy_draw(renderer: &mut Renderer) -> super::super::Result<()> {
        let battery = crate::battery_view::Glyphs::load()?;
        assert!(
            !crate::battery_view::atlas_initialized()
                && !crate::notification_view::atlas_initialized()
        );
        assert!(!crate::onboarding::any_flag_initialized() && !network_header_initialized());
        let mut scratch = RgbaImage::new(720, 380);
        let mut font = Font::new(96)?;
        let plug = crate::battery::Pose {
            mark: crate::battery::Mark::Plug,
            ..Default::default()
        };
        battery.draw(test_target(&mut scratch), &mut font, plug)?;
        assert!(crate::battery_view::atlas_initialized());
        let mut compact = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        compact.settings.show_system_notifications = true;
        let msg = vnotch_rust::sys::m05::AppNotificationEventPayload {
            normalized_app: "App".into(),
            normalized_title: "Hello".into(),
            ..Default::default()
        };
        assert!(renderer.notify(&mut compact, &msg, 0.0)?);
        renderer.draw(&compact.frame(120.0), &SYSTEMTIME::default(), &compact)?;
        assert!(crate::notification_view::atlas_initialized());
        let flag = crate::onboarding::flag_image(0)?;
        assert!(flag.width() > 0 && flag.height() > 0 && crate::onboarding::any_flag_initialized());
        renderer.network_glyph((1, 1.0), (100.0, 20.0), 1.0)?;
        assert!(network_header_initialized());
        Ok(())
    }

    #[test]
    fn cold_start_compact_frame_completes_under_100ms() -> super::super::Result<()> {
        let start = Instant::now();
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        let mut renderer = Renderer::new(96, false)?;
        let frame = view.frame(0.0);
        let time = SYSTEMTIME::default();
        renderer.draw(&frame, &time, &view)?;
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_millis(100),
            "Cold start compact frame took {elapsed:?}, exceeding 100ms budget"
        );
        assert!(renderer.tray.is_none());
        assert!(renderer.camera.is_none());
        assert!(renderer.usage.is_none());
        assert!(renderer.mixer.is_none());
        assert!(renderer.timer.is_none());
        assert!(renderer.battery.is_none());
        assert!(renderer.device_panel.is_none());
        assert!(renderer.notice.is_none());
        assert!(renderer.quota.is_none());
        Ok(())
    }

    #[test]
    #[ignore = "Isolated child process invoked by cold_start_defers_secondary_oncelock_atlases_until_first_draw"]
    fn cold_start_isolated_process_probe() -> super::super::Result<()> {
        assert_all_secondary_atlases_uninitialized("before cold start");
        let start = Instant::now();
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        let mut renderer = Renderer::new(96, false)?;
        let frame = view.frame(0.0);
        renderer.draw(&frame, &SYSTEMTIME::default(), &view)?;
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_millis(100),
            "Isolated cold start compact frame took {elapsed:?}, exceeding 100ms budget"
        );
        assert_all_secondary_atlases_uninitialized("after first compact notch frame");

        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        verify_bluetooth_and_power_lazy_draw(&mut renderer, &locale)?;
        verify_display_network_and_tray_menu_lazy_draw(&locale)?;
        verify_settings_lazy_draw()?;
        verify_notch_panels_lazy_draw(&locale)?;
        verify_overlays_and_flags_lazy_draw(&mut renderer)
    }

    #[test]
    fn cold_start_defers_secondary_oncelock_atlases_until_first_draw() -> super::super::Result<()> {
        let exe = std::env::current_exe()?;
        let output = std::process::Command::new(exe)
            .args([
                "--exact",
                "render::cold_start_tests::cold_start_isolated_process_probe",
                "--ignored",
                "--nocapture",
            ])
            .output()?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            return Err(format!("Isolated cold-start probe failed:\n{stdout}\n{stderr}").into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod view_switch_perf_tests {
    use super::*;
    use std::io::Write;
    use std::time::Instant;
    use vnotch_core::settings::{LiquidGlassConfig, NotchSettings};
    use windows_sys::Win32::Foundation::SYSTEMTIME;

    fn make_glass_request(
        frame: &Frame,
        config: &LiquidGlassConfig,
        scale: f64,
    ) -> super::super::Result<crate::glass::worker::Request> {
        let plan = crate::glass::Plan::new(
            frame,
            config,
            crate::glass::Placement {
                scale,
                center: (960, 0),
                desktop: (0, 0, 1920, 1080),
                island: false,
            },
        )?;
        Ok(crate::glass::worker::Request {
            plan,
            config: config.clone(),
            interval_ms: 1000.0 / 60.0,
            expansion: 0.0,
            input: crate::glass::interaction::LensInput::SHADER_DEFAULTS,
            invisible_mode: false,
        })
    }

    #[test]
    fn glass_stays_visible_before_first_capture_and_after_reset() -> super::super::Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        "liquidglass".clone_into(&mut view.settings.notch_style);
        view.settings.liquid_glass.opacity = 0.0;
        view.settings.liquid_glass.use_gpu_refraction = true;
        let frame = view.frame(0.0);
        let mut ui = Renderer::new(96, false)?;
        ui.configure(&view.settings);
        let center = (WIDTH / 2, crate::canvas::pixel_bound(frame.height * 0.5));
        let alpha = |ui: &Renderer| ui.surface.get_pixel(center.0, center.1)[3];
        ui.paint_glass_backdrop(&frame, 0.0);
        assert_eq!(alpha(&ui), 255);
        let req = make_glass_request(&frame, &view.settings.liquid_glass, ui.scale)?;
        let plate = crate::glass::Plate::synthetic_for_test(&req.plan, &req.config, true)?;
        ui.set_glass(Some(plate));
        ui.paint_glass_backdrop(&frame, 0.0);
        assert!(alpha(&ui) < 255);
        ui.set_glass(None);
        ui.paint_glass_backdrop(&frame, 0.0);
        assert_eq!(alpha(&ui), 255);
        assert_eq!(ui.surface.get_pixel(0, 0)[3], 0);
        Ok(())
    }

    fn make_test_view(glass: bool) -> super::super::Result<MainView> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings = NotchSettings {
            language: "vi".into(),
            expanded_widget: "digitalclock".into(),
            notch_style: if glass {
                "liquidglass".into()
            } else {
                "default".into()
            },
            enable_blur_effects: true,
            ai_usage_show_codex: true,
            ..Default::default()
        };
        view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
            track: "Thái Đinh - Những Ngày Vắng Em".into(),
            artist: "Thái Đinh".into(),
            is_playing: true,
            position_ticks: 92 * TICKS_PER_SECOND,
            duration_ticks: 250 * TICKS_PER_SECOND,
            ..Default::default()
        });
        view.camera.failed = true;
        Ok(view)
    }

    fn make_renderer(view: &mut MainView, glass: bool) -> super::super::Result<Renderer> {
        let mut renderer = Renderer::new(144, false)?;
        renderer.configure(&view.settings);
        if glass {
            let mut config = view.settings.liquid_glass.clone();
            config.use_gpu_refraction = true;
            let base = view.frame(0.0);
            let req = make_glass_request(&base, &config, renderer.scale)?;
            let plate = crate::glass::Plate::synthetic_for_test(&req.plan, &config, true)?;
            renderer.set_glass(Some(plate));
        }
        Ok(renderer)
    }

    fn time_transition(
        label: &str,
        from_tab: Option<NotchView>,
        to_tab: NotchView,
        glass: bool,
    ) -> super::super::Result<()> {
        let mut view = make_test_view(glass)?;
        let mut renderer = make_renderer(&mut view, glass)?;
        let time = SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDay: 27,
            wHour: 16,
            wMinute: 21,
            wSecond: 30,
            ..Default::default()
        };
        if let Some(start) = from_tab {
            view.navigate(start, 0.0);
            let settled = view.frame(1000.0);
            renderer.draw(&settled, &time, &view)?;
        } else {
            let settled = view.frame(0.0);
            renderer.draw(&settled, &time, &view)?;
        }
        let t0 = 1200.0;
        if to_tab == NotchView::Compact {
            view.navigate(NotchView::Compact, t0);
        } else if from_tab.is_none() {
            view.navigate(to_tab, t0);
        } else {
            view.navigate_tab(to_tab, t0);
        }
        let mut config = view.settings.liquid_glass.clone();
        config.use_gpu_refraction = true;
        let frames = 30_usize;
        let mut total_draw_ms = 0.0_f64;
        let mut max_draw_ms = 0.0_f64;
        let mut total_align_ms = 0.0_f64;
        for i in 0..frames {
            let now = t0 + 10.0 + f64::from(u32::try_from(i)?) * 8.0;
            let frame = view.frame(now);
            if glass {
                let req = make_glass_request(&frame, &config, renderer.scale)?;
                let a0 = Instant::now();
                renderer.align_glass(&req);
                total_align_ms += a0.elapsed().as_secs_f64() * 1000.0;
            }
            let d0 = Instant::now();
            renderer.draw(&frame, &time, &view)?;
            let dt = d0.elapsed().as_secs_f64() * 1000.0;
            total_draw_ms += dt;
            if dt > max_draw_ms {
                max_draw_ms = dt;
            }
        }
        let avg_draw = total_draw_ms / frames as f64;
        let avg_align = total_align_ms / frames as f64;
        let skin = if glass { "glass" } else { "plain" };
        let _ = writeln!(
            std::io::stderr(),
            "[perf] {skin:5} {label:22} avg_draw={avg_draw:6.2}ms max_draw={max_draw_ms:6.2}ms avg_align={avg_align:6.2}ms total={:6.2}ms",
            avg_draw + avg_align
        );
        Ok(())
    }

    fn measure_samples(label: &str, dpi: u32, samples: &mut [f64]) {
        samples.sort_by(f64::total_cmp);
        let p50 = samples[samples.len() / 2];
        let p99 = samples[(samples.len() * 99) / 100];
        let max = samples.last().copied().unwrap_or(0.0);
        let _ = writeln!(
            std::io::stderr(),
            "[latency] dpi={dpi:3} {label:32} p50={p50:5.2}ms p99={p99:5.2}ms max={max:5.2}ms"
        );
    }

    fn make_256_cover(phase: u32) -> RgbaImage {
        RgbaImage::from_fn(256, 256, |x, y| {
            let c = ((x + phase) / 8 + y / 8) % 2;
            if c == 0 {
                Rgba([220, 70, 140, 255])
            } else {
                Rgba([30, 50, 190, 255])
            }
        })
    }

    fn probe_dpi_worst_case(dpi: u32, glass: bool) -> super::super::Result<()> {
        let mut view = make_test_view(glass)?;
        view.settings.show_media_art_background = true;
        view.tray.data = crate::compare::sample_cards();
        view.tray.width = 624.0;
        view.playback
            .artwork
            .load_with_backdrop(make_256_cover(0), 0.0)?;
        let mut ui = Renderer::new(dpi, false)?;
        ui.configure(&view.settings);
        let mut config = view.settings.liquid_glass.clone();
        config.use_gpu_refraction = true;
        if glass {
            let base = view.frame(0.0);
            let req = make_glass_request(&base, &config, ui.scale)?;
            ui.set_glass(Some(crate::glass::Plate::synthetic_for_test(
                &req.plan, &config, true,
            )?));
        }
        let time = SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDay: 27,
            wHour: 16,
            wMinute: 21,
            wSecond: 30,
            ..Default::default()
        };
        for tab in [
            NotchView::Media,
            NotchView::Secondary,
            NotchView::Timer,
            NotchView::AudioMixer,
            NotchView::Camera,
            NotchView::AiUsage,
            NotchView::Compact,
        ] {
            view.navigate(tab, 0.0);
            let frame = view.frame(1000.0);
            if glass {
                ui.align_glass(&make_glass_request(&frame, &config, ui.scale)?);
            }
            ui.draw(&frame, &time, &view)?;
        }
        let skin = if glass { "glass" } else { "plain" };
        probe_post_trim_expands(&mut ui, &mut view, (&time, &config, dpi, skin))?;
        probe_cover_blur_transition(&mut ui, &mut view, (&time, &config, dpi, skin))
    }

    fn probe_post_trim_expands(
        ui: &mut Renderer,
        view: &mut MainView,
        (time, config, dpi, skin): (&SYSTEMTIME, &LiquidGlassConfig, u32, &str),
    ) -> super::super::Result<()> {
        let mut all_ms = Vec::with_capacity(180);
        for tab in [
            NotchView::Media,
            NotchView::Secondary,
            NotchView::Timer,
            NotchView::AudioMixer,
            NotchView::Camera,
            NotchView::AiUsage,
        ] {
            view.navigate(NotchView::Compact, 0.0);
            let compact = view.frame(2000.0);
            ui.draw(&compact, time, view)?;
            view.navigate(tab, 2100.0);
            let mut samples = Vec::with_capacity(24);
            for step in 0..24_u32 {
                let frame = view.frame(2110.0 + f64::from(step) * 16.0);
                if ui.glass_enabled() {
                    ui.align_glass(&make_glass_request(&frame, config, ui.scale)?);
                }
                let start = Instant::now();
                ui.draw(&frame, time, view)?;
                let ms = start.elapsed().as_secs_f64() * 1000.0;
                samples.push(ms);
                all_ms.push(ms);
            }
            measure_samples(&format!("{skin} trim->expand {tab:?}"), dpi, &mut samples);
        }
        measure_samples(&format!("{skin} ALL trim->expand"), dpi, &mut all_ms);
        Ok(())
    }

    fn probe_cover_blur_transition(
        ui: &mut Renderer,
        view: &mut MainView,
        (time, config, dpi, skin): (&SYSTEMTIME, &LiquidGlassConfig, u32, &str),
    ) -> super::super::Result<()> {
        view.navigate(NotchView::Media, 0.0);
        let settled = view.frame(1000.0);
        ui.draw(&settled, time, view)?;
        view.playback.artwork.start_pending_out_blur(1100.0, false);
        view.playback
            .artwork
            .load_with_backdrop(make_256_cover(16), 1200.0)?;
        let mut samples = Vec::with_capacity(30);
        for step in 0..30_u32 {
            let frame = view.frame(1200.0 + f64::from(step) * 16.0);
            if ui.glass_enabled() {
                ui.align_glass(&make_glass_request(&frame, config, ui.scale)?);
            }
            let start = Instant::now();
            ui.draw(&frame, time, view)?;
            samples.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        measure_samples(&format!("{skin} cover blur 256x256"), dpi, &mut samples);
        Ok(())
    }

    #[test]
    #[ignore = "Manual latency probe across all views and 96-192 DPI"]
    fn worst_case_frame_latency_probe() -> super::super::Result<()> {
        for dpi in [96_u32, 120, 144, 192] {
            for glass in [false, true] {
                probe_dpi_worst_case(dpi, glass)?;
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "Manual performance probe for view-switch latency"]
    fn view_switch_perf_baseline() -> super::super::Result<()> {
        let cases: [(&str, Option<NotchView>, NotchView); 7] = [
            ("Compact -> Media", None, NotchView::Media),
            (
                "Media -> Secondary",
                Some(NotchView::Media),
                NotchView::Secondary,
            ),
            ("Media -> Timer", Some(NotchView::Media), NotchView::Timer),
            (
                "Media -> AudioMixer",
                Some(NotchView::Media),
                NotchView::AudioMixer,
            ),
            ("Media -> Camera", Some(NotchView::Media), NotchView::Camera),
            (
                "Media -> AiUsage",
                Some(NotchView::Media),
                NotchView::AiUsage,
            ),
            (
                "Secondary -> Compact",
                Some(NotchView::Secondary),
                NotchView::Compact,
            ),
        ];
        for glass in [false, true] {
            for (label, from_tab, to_tab) in cases {
                time_transition(label, from_tab, to_tab, glass)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod glass_opt_tests {
    use super::*;

    fn scalar_apply_shadow_mask(
        surface: &mut RgbaImage,
        mask: &[u8],
        clip: Clip,
        (depth, opacity): (u32, f64),
    ) {
        let (w, h) = (
            clip.right.saturating_sub(clip.left),
            clip.bottom.saturating_sub(clip.top),
        );
        let gain = opacity.clamp(0.0, 1.0) / 255.0;
        for row in depth..h {
            let src = ((row - depth) as usize) * (w as usize);
            for col in 0..w {
                let shade = mask[src + (col as usize)];
                if shade > 0 {
                    let px = surface.get_pixel_mut(clip.left + col, clip.top + row);
                    glass_ink(px, [0; 3], 0.0, f64::from(shade) * gain);
                }
            }
        }
    }

    fn assert_shadow_mask_case(clip: Clip, depth: u32, opacity: f64) {
        let (width, height) = (clip.right - clip.left, clip.bottom - clip.top);
        let mut fast =
            RgbaImage::from_fn(width + clip.left + 7, height + clip.top + 5, |cx, cy| {
                let red = u8::try_from((cx * 13 + cy * 5) % 256).unwrap_or(0);
                let green = u8::try_from((cx * 7 + cy * 19) % 256).unwrap_or(0);
                let blue = u8::try_from((cx * 23 + cy * 11) % 256).unwrap_or(0);
                let alpha = if (cx + cy) % 5 == 0 {
                    255
                } else {
                    u8::try_from((cx * 3 + cy * 17) % 256).unwrap_or(0)
                };
                Rgba([red, green, blue, alpha])
            });
        let mut expected = fast.clone();
        let mask: Vec<u8> = (0..(width * height) as usize)
            .map(|idx| u8::try_from((idx * 29 + idx / 7) % 256).unwrap_or(0))
            .collect();
        apply_shadow_mask(&mut fast, &mask, clip, (depth, opacity));
        scalar_apply_shadow_mask(&mut expected, &mask, clip, (depth, opacity));
        assert_eq!(fast, expected, "depth={depth} opacity={opacity}");
    }

    #[test]
    fn apply_shadow_mask_lut_matches_glass_ink_bit_for_bit() {
        let clip = Clip {
            left: 5,
            top: 3,
            right: 5 + 32,
            bottom: 3 + 20,
        };
        let opacities = [
            0.0_f64,
            0.1,
            0.18,
            0.25,
            1.0 / 3.0,
            0.35,
            0.5,
            2.0 / 3.0,
            0.72,
            0.75,
            5.0 / 6.0,
            0.99,
            1.0,
        ];
        for opacity in opacities {
            for depth in [0_u32, 1, 3, 20] {
                assert_shadow_mask_case(clip, depth, opacity);
            }
        }
    }

    #[test]
    fn apply_shadow_pixel_exhaustive_matches_glass_ink() {
        for opacity in [0.18_f64, 0.25, 0.35, 0.5, 0.72, 5.0 / 6.0, 1.0] {
            let gain = opacity.clamp(0.0, 1.0) / 255.0;
            let keep_lut = shadow_keep_table(gain);
            let (full_rgb, full_alpha) = shadow_full_lut(keep_lut[255]);
            for shade in 1_u8..=255 {
                let keep = keep_lut[usize::from(shade)];
                for v in 0_u8..=255 {
                    let mut fast = [v, v.wrapping_mul(3), 255 - v, v];
                    let mut expected = Rgba(fast);
                    if shade == 255 {
                        fast = [
                            full_rgb[usize::from(fast[0])],
                            full_rgb[usize::from(fast[1])],
                            full_rgb[usize::from(fast[2])],
                            full_alpha[usize::from(fast[3])],
                        ];
                    } else {
                        apply_shadow_pixel(&mut fast, keep);
                    }
                    glass_ink(&mut expected, [0; 3], 0.0, f64::from(shade) * gain);
                    assert_eq!(fast, expected.0, "opacity={opacity} shade={shade} v={v}");
                }
            }
        }
    }

    fn scalar_exterior_span(
        line: &mut [[u8; 4]],
        profile: &GlassShadow<'_>,
        band: &ShadowRow,
        (start_col, inv_scale, center, outer_limit): (u32, f64, f64, f64),
    ) {
        for (i, px) in line.iter_mut().enumerate() {
            let col = start_col + u32::try_from(i).unwrap_or(0);
            let x = (f64::from(col) + 0.5) * inv_scale - center;
            let alpha = if x.abs() >= outer_limit {
                0.0
            } else {
                profile.opacity(band, x)
            };
            *px = [0, 0, 0, byte(255.0 * alpha)];
        }
    }

    fn assert_exterior_span_case(
        (scale, width, spread): (f64, f64, f64),
        (start_col, len): (u32, usize),
        (y, strength): (f64, f64),
    ) {
        let frame = Frame {
            width,
            height: 120.0,
            radius: 22.0,
            ..Frame::default()
        };
        let profile = GlassShadow {
            frame: &frame,
            island_t: 0.35,
            power: 3.2,
            scale,
            strength,
            normalization: 20.0 / spread.max(1.0),
        };
        let band = ShadowRow::glass(y, &frame, profile.island_t, profile.normalization);
        let center = f64::from(WIDTH) * 0.5;
        let outer = frame.width * 0.5 + band.outer_edge / profile.normalization;
        let args = (start_col, 1.0 / scale, center, outer);
        let mut fast = vec![[99, 88, 77, 66]; len];
        let mut expected = fast.clone();
        paint_glass_exterior_span(&mut fast, &profile, &band, args);
        scalar_exterior_span(&mut expected, &profile, &band, args);
        assert_eq!(fast, expected, "span scale={scale} w={width} y={y}");
        let mut row_fast = vec![[99, 88, 77, 66]; len];
        glass_shell_exterior_shadow(
            &mut row_fast,
            &profile,
            Some(&band),
            (start_col, scale, center),
        );
        assert_eq!(row_fast, expected, "row scale={scale} w={width} y={y}");
    }

    #[test]
    fn paint_glass_exterior_span_matches_scalar_bit_for_bit() {
        for scale in [1.0_f64, 1.25, 1.5, 2.0] {
            for (width, spread) in [(180.0_f64, 16.0_f64), (360.0, 24.0), (540.0, 32.0)] {
                for (start_col, len) in [(0_u32, 900_usize), (120, 400), (450, 250), (10, 0)] {
                    for (y, strength) in [
                        (-18.0_f64, 0.55_f64),
                        (40.0, 0.4),
                        (138.0, 0.65),
                        (220.0, 0.55),
                    ] {
                        assert_exterior_span_case(
                            (scale, width, spread),
                            (start_col, len),
                            (y, strength),
                        );
                    }
                }
            }
        }
    }

    fn scalar_compose_shadow(
        shadow: &ContentShadow,
        dst: &mut RgbaImage,
        clip: Clip,
        (scale, shadow_alpha): (f64, f64),
    ) -> super::super::Result<()> {
        let (width, height) = (
            (clip.right - clip.left) as usize,
            (clip.bottom - clip.top) as usize,
        );
        let depth = vnotch_core::platform::round_to_i32_ties_even(1.2 * scale)
            .max(0)
            .cast_unsigned() as usize;
        let offset = depth * width;
        let shade_q16 =
            vnotch_core::platform::round_to_i32_ties_even(shadow_alpha * (65_536.0 / 510.0))
                .cast_unsigned();
        for rel_y in shadow.active_rows.0..shadow.active_rows.1.saturating_add(depth).min(height) {
            for rel_x in 0..width {
                let idx = rel_y * width + rel_x;
                let px = dst.get_pixel_mut(
                    clip.left + u32::try_from(rel_x)?,
                    clip.top + u32::try_from(rel_y)?,
                );
                let shade = if idx >= offset {
                    shadow.blurred[idx - offset]
                } else {
                    0
                };
                compose_shadowed_row(
                    std::slice::from_mut(&mut px.0),
                    &[shadow.ink[idx]],
                    &[shade],
                    shade_q16,
                );
            }
        }
        Ok(())
    }

    #[test]
    fn parallel_content_shadow_matches_scalar_bit_for_bit() -> super::super::Result<()> {
        let clip = Clip {
            left: 8,
            top: 4,
            right: 488,
            bottom: 164,
        };
        let mut layer = RgbaImage::new(500, 172);
        for y in 20..140_u32 {
            for x in 30..450_u32 {
                if (x + y) % 13 == 0 {
                    layer.put_pixel(x, y, Rgba([220, 150, 90, 210]));
                }
            }
        }
        let mut shadow = ContentShadow::default();
        shadow.capture(&layer, clip, 1.5)?;
        let mut fast_dst = RgbaImage::from_pixel(500, 172, Rgba([40, 70, 110, 255]));
        let mut ref_dst = fast_dst.clone();
        shadow.compose(&mut fast_dst, clip, (1.5, 0.85));
        scalar_compose_shadow(&shadow, &mut ref_dst, clip, (1.5, 0.85))?;
        assert_eq!(fast_dst, ref_dst);
        Ok(())
    }

    #[test]
    fn parallel_backdrop_mask_matches_scalar_row_paint_bit_for_bit() -> super::super::Result<()> {
        let bg = RgbaImage::from_fn(128, 128, |x, y| {
            Rgba([
                u8::try_from((x * 5 + y) % 256).unwrap_or(0),
                u8::try_from((y * 7) % 256).unwrap_or(0),
                200,
                255,
            ])
        });
        let mask = BackdropMask {
            rect: [40.0, 100.0, 320.0, 180.0],
            center: (0.30, 0.56),
            radius: 0.52,
            stops: [255.0, 153.0, 68.0],
        };
        let mut ui = Renderer::new(144, false)?;
        let layers = BackdropLayers {
            clip: Clip {
                left: 0,
                top: 0,
                right: ui.surface.width(),
                bottom: ui.surface.height(),
            },
            current: (&bg, 0.85, 1.1),
            outgoing: Some((&bg, 0.5, 1.0)),
            fade: 0.65,
            alpha: 0.9,
        };
        ui.backdrop_mask(&mask, &layers);
        let mut reference = RgbaImage::new(ui.surface.width(), ui.surface.height());
        let [x, mid, w, h] = mask.rect;
        let y = mid - h * 0.5;
        let clip = ui.clip(x, y, (w, h));
        let stride = reference.width() as usize;
        let ref_px = reference.as_mut().as_chunks_mut::<4>().0;
        for row in clip.top..clip.bottom {
            let sample_y = ((f64::from(row) + 0.5) / ui.scale - y) / h;
            let start = row as usize * stride;
            backdrop_row_paint(
                &mut ref_px[start + clip.left as usize..start + clip.right as usize],
                &ui.artwork_columns,
                &mask,
                (&layers, sample_y),
            );
        }
        assert_eq!(ui.surface, reference);
        assert!(ui.surface.pixels().any(|p| p.0[3] > 0));
        Ok(())
    }

    #[test]
    fn blurred_cover_reuses_buffer_across_aspect_ratios_and_caps_blur_work()
    -> super::super::Result<()> {
        let square = RgbaImage::from_fn(256, 256, |x, y| {
            Rgba([
                u8::try_from((x * 3) % 256).unwrap_or(0),
                u8::try_from((y * 5) % 256).unwrap_or(0),
                180,
                255,
            ])
        });
        let wide = RgbaImage::from_fn(256, 144, |x, y| {
            Rgba([
                180,
                u8::try_from((x * 7) % 256).unwrap_or(0),
                u8::try_from((y * 9) % 256).unwrap_or(0),
                255,
            ])
        });
        let mut ui = Renderer::new(144, false)?;
        let slot_sq = ui
            .ensure_blurred_cover(&square, 6.0, 22.0)
            .ok_or("missing compact blur")?;
        let dims_sq = ui.blurred_covers[slot_sq]
            .as_ref()
            .ok_or("missing slot")?
            .image
            .dimensions();
        assert!(
            dims_sq.0 <= 64 && dims_sq.1 <= 64,
            "compact blur should downscale: {dims_sq:?}"
        );
        let slot_wide = ui
            .ensure_blurred_cover(&wide, 6.0, 102.0)
            .ok_or("missing wide blur")?;
        let cap_wide = ui.blurred_covers[slot_wide]
            .as_ref()
            .ok_or("missing slot")?
            .image
            .as_raw()
            .capacity();
        let slot_next = ui
            .ensure_blurred_cover(&wide, 10.0, 102.0)
            .ok_or("missing next blur")?;
        let cap_next = ui.blurred_covers[slot_next]
            .as_ref()
            .ok_or("missing slot")?
            .image
            .as_raw()
            .capacity();
        assert!(cap_next >= cap_wide && ui.blur_scratch.capacity() >= cap_next);
        Ok(())
    }

    fn synthetic_glass_request(
        frame: &Frame,
        view: &MainView,
        dpi: u32,
        island: bool,
    ) -> super::super::Result<crate::glass::worker::Request> {
        let mut config = view.settings.liquid_glass.clone();
        config.use_gpu_refraction = true;
        let plan = crate::glass::Plan::new(
            frame,
            &config,
            crate::glass::Placement {
                scale: f64::from(dpi) / 96.0,
                center: (960, 0),
                desktop: (0, 0, 1920, 1080),
                island,
            },
        )?;
        Ok(crate::glass::worker::Request {
            plan,
            config,
            interval_ms: 1000.0 / 60.0,
            expansion: crate::glass::expansion(frame, view),
            input: crate::glass::interaction::LensInput::SHADER_DEFAULTS,
            invisible_mode: false,
        })
    }

    fn glass_renderer_with_plate(
        frame: &Frame,
        view: &MainView,
        dpi: u32,
        island: bool,
    ) -> super::super::Result<(Renderer, crate::glass::worker::Request)> {
        let mut ui = Renderer::new(dpi, island)?;
        ui.configure(&view.settings);
        let req = synthetic_glass_request(frame, view, dpi, island)?;
        let plate = crate::glass::Plate::synthetic_for_test(&req.plan, &req.config, true)?;
        ui.set_glass(Some(plate));
        ui.align_glass(&req);
        Ok((ui, req))
    }

    fn assert_surfaces_match(got: &RgbaImage, exp: &RgbaImage, label: &str) {
        if got != exp {
            let first = got
                .enumerate_pixels()
                .find(|&(x, y, p)| p != exp.get_pixel(x, y))
                .map(|(x, y, p)| (x, y, p.0, exp.get_pixel(x, y).0));
            panic!("{label} mismatch: {first:?}");
        }
    }

    fn compact_music_glass_view(enable_shadow: bool) -> super::super::Result<MainView> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        "liquidglass".clone_into(&mut view.settings.notch_style);
        view.settings.enable_shadow = enable_shadow;
        let song = vnotch_rust::sys::m10::MediaSnapshot {
            track: "Midnight City".into(),
            is_playing: true,
            ..Default::default()
        };
        view.music.update(&song, 0.0);
        let cover = RgbaImage::from_pixel(16, 16, Rgba([220, 60, 180, 255]));
        view.playback.artwork.receive(0, Some(cover), 0.0);
        Ok(view)
    }

    fn assert_glass_spectrum_case(
        dpi: u32,
        enable_shadow: bool,
        glow: f64,
    ) -> super::super::Result<()> {
        let mut view = compact_music_glass_view(enable_shadow)?;
        let mut frame = view.frame(1000.0);
        frame.glow = glow;
        let time = SYSTEMTIME::default();
        let (mut fast, mut req) = glass_renderer_with_plate(&frame, &view, dpi, false)?;
        view.music.bars.heights = [0.2, 0.5, 0.8, 0.4, 0.6];
        fast.draw(&frame, &time, &view)?;
        assert!(fast.spectrum.is_some());

        view.music.bars.heights = [0.9, 0.3, 0.15, 0.75, 0.45];
        fast.align_glass(&req);
        let rev_before = fast.glass_revision;
        assert!(fast.redraw_spectrum(&frame, &view)?);
        assert_eq!(fast.glass_revision, rev_before);

        let (mut reference, _) = glass_renderer_with_plate(&frame, &view, dpi, false)?;
        reference.draw(&frame, &time, &view)?;
        assert_surfaces_match(
            &fast.surface,
            &reference.surface,
            &format!("glass spectrum dpi={dpi} shadow={enable_shadow} glow={glow}"),
        );

        req.expansion = 0.5;
        fast.align_glass(&req);
        assert_ne!(fast.glass_revision, rev_before);
        assert!(!fast.redraw_spectrum(&frame, &view)?);
        Ok(())
    }

    #[test]
    fn liquid_glass_spectrum_fast_path_matches_draw_full() -> super::super::Result<()> {
        for dpi in [96_u32, 120, 144] {
            for enable_shadow in [false, true] {
                for glow in [0.0_f64, 0.25] {
                    assert_glass_spectrum_case(dpi, enable_shadow, glow)?;
                }
            }
        }
        Ok(())
    }

    fn media_clock_glass_view(enable_shadow: bool) -> super::super::Result<MainView> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        "liquidglass".clone_into(&mut view.settings.notch_style);
        view.settings.enable_shadow = enable_shadow;
        view.settings.expanded_widget = "clock".into();
        view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
            track: "Very Long Song Title That Exceeds Media Viewport Width".into(),
            artist: "M83".into(),
            is_playing: true,
            ..Default::default()
        });
        view.toggle(0.0);
        Ok(view)
    }

    fn assert_glass_media_static_case(
        dpi: u32,
        enable_shadow: bool,
        glow: f64,
    ) -> super::super::Result<()> {
        let mut view = media_clock_glass_view(enable_shadow)?;
        let mut first = view.frame(1000.0);
        let mut next = view.frame(2800.0);
        (first.glow, next.glow) = (glow, glow);
        let t0 = SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDay: 24,
            wHour: 10,
            wMinute: 10,
            wSecond: 15,
            ..Default::default()
        };
        let (mut fast, _) = glass_renderer_with_plate(&first, &view, dpi, false)?;
        fast.draw(&first, &t0, &view)?;
        assert!(fast.previous.is_some());
        let mut last_t = t0;
        for sec in [22_u16, 23, 37, 52] {
            last_t = SYSTEMTIME { wSecond: sec, ..t0 };
            fast.draw(&next, &last_t, &view)?;
            assert!(fast.previous.is_some());
        }

        let (mut reference, _) = glass_renderer_with_plate(&next, &view, dpi, false)?;
        reference.draw(&next, &last_t, &view)?;
        assert_surfaces_match(
            &fast.surface,
            &reference.surface,
            &format!("glass static media dpi={dpi} shadow={enable_shadow} glow={glow}"),
        );

        let mut faded = next;
        faded.glass_shadow_fade = 0.5;
        let scene_a = StaticScene::new(&next, &last_t, &view, fast.glass_revision);
        let scene_b = StaticScene::new(&faded, &last_t, &view, fast.glass_revision);
        assert!(scene_a != scene_b);
        Ok(())
    }

    fn assert_glass_timer_clock_case(enable_shadow: bool) -> super::super::Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        "liquidglass".clone_into(&mut view.settings.notch_style);
        "analog".clone_into(&mut view.settings.clock_page_style);
        view.settings.enable_shadow = enable_shadow;
        view.navigate(NotchView::Timer, 0.0);
        let frame = view.frame(2000.0);
        let t0 = SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDay: 24,
            wHour: 10,
            wMinute: 10,
            wSecond: 15,
            ..Default::default()
        };
        let (mut fast, _) = glass_renderer_with_plate(&frame, &view, 120, false)?;
        fast.draw(&frame, &t0, &view)?;
        assert!(fast.previous.is_some());
        let mut last_t = t0;
        for sec in [27_u16, 28, 43] {
            last_t = SYSTEMTIME { wSecond: sec, ..t0 };
            fast.draw(&frame, &last_t, &view)?;
        }
        let (mut reference, _) = glass_renderer_with_plate(&frame, &view, 120, false)?;
        reference.draw(&frame, &last_t, &view)?;
        assert_surfaces_match(
            &fast.surface,
            &reference.surface,
            &format!("glass timer clock shadow={enable_shadow}"),
        );
        Ok(())
    }

    #[test]
    fn liquid_glass_static_clock_and_marquee_match_draw_full() -> super::super::Result<()> {
        for dpi in [96_u32, 120, 144] {
            for enable_shadow in [false, true] {
                for glow in [0.0_f64, 0.25] {
                    assert_glass_media_static_case(dpi, enable_shadow, glow)?;
                }
            }
        }
        for enable_shadow in [false, true] {
            assert_glass_timer_clock_case(enable_shadow)?;
        }
        Ok(())
    }

    fn assert_glass_tray_case(island: bool, glow: f64) -> super::super::Result<()> {
        let mut view = MainView::new(crate::Layout {
            island,
            widget: true,
        })?;
        "liquidglass".clone_into(&mut view.settings.notch_style);
        view.toggle(0.0);
        view.navigate(NotchView::Secondary, 1000.0);
        view.tray.data = crate::compare::sample_cards();
        view.tray.width = 624.0;
        view.tray.settle_motion();
        let mut frame1 = view.frame(2000.0);
        frame1.glow = glow;
        let time = SYSTEMTIME::default();
        let (mut fast, _) = glass_renderer_with_plate(&frame1, &view, 120, island)?;
        fast.draw(&frame1, &time, &view)?;
        assert!(fast.tray_shell.is_some());

        view.tray.scroll_clamped((140.0, 90.0), 624.0, 2000.0);
        view.tray.step(2016.0, 624.0);
        let mut frame2 = view.frame(2016.0);
        frame2.glow = glow;
        fast.draw(&frame2, &time, &view)?;

        let (mut reference, _) = glass_renderer_with_plate(&frame2, &view, 120, island)?;
        reference.draw(&frame2, &time, &view)?;
        assert_surfaces_match(
            &fast.surface,
            &reference.surface,
            &format!("glass tray island={island} glow={glow}"),
        );
        Ok(())
    }

    #[test]
    fn liquid_glass_tray_interior_fast_path_matches_draw_full() -> super::super::Result<()> {
        for island in [false, true] {
            for glow in [0.0_f64, 0.25] {
                assert_glass_tray_case(island, glow)?;
            }
        }
        Ok(())
    }

    fn shadow_test_backdrop() -> RgbaImage {
        RgbaImage::from_fn(132, 90, |x, y| {
            Rgba([
                u8::try_from((x * 11 + y * 3) % 256).unwrap_or(0),
                u8::try_from((x * 7 + y * 5) % 256).unwrap_or(0),
                u8::try_from((x * 3 + y * 13) % 256).unwrap_or(0),
                255,
            ])
        })
    }

    fn assert_content_shadow_local_case(scale: f64) -> super::super::Result<()> {
        let clip = Clip {
            left: 4,
            top: 2,
            right: 124,
            bottom: 82,
        };
        let mut layer = RgbaImage::new(132, 90);
        for y in 24..36 {
            for x in 48..68 {
                layer.put_pixel(x, y, Rgba([220, 140, 60, 200]));
            }
        }
        let mut fast = ContentShadow::default();
        fast.capture(&layer, clip, scale)?;
        assert!(fast.active_cols.0 > 0 && fast.active_cols.1 < (clip.right - clip.left) as usize);
        let sub = Clip {
            left: 52,
            top: 20,
            right: 78,
            bottom: 44,
        };
        for y in 28..38 {
            for x in 56..74 {
                layer.put_pixel(x, y, Rgba([90, 240, 180, 255]));
            }
        }
        let compose_rect = fast.update_from_surface(&layer, (clip, sub), scale)?;
        let mut full = ContentShadow::default();
        full.capture(&layer, clip, scale)?;
        assert_eq!(fast.blurred, full.blurred, "local blur scale={scale}");
        let (mut dst_local, mut dst_full) = (shadow_test_backdrop(), shadow_test_backdrop());
        fast.compose(&mut dst_local, clip, (scale, 0.85));
        full.compose(&mut dst_full, clip, (scale, 0.85));
        assert_eq!(dst_local, dst_full);
        assert!(clip_contains(clip, compose_rect));
        layer.put_pixel(60, 30, Rgba([0; 4]));
        fast.capture(&layer, clip, scale)?;
        full.capture(&layer, clip, scale)?;
        assert_eq!(fast.blurred, full.blurred);
        Ok(())
    }

    fn assert_edge_corner_update(
        fast: &mut ContentShadow,
        layer: &RgbaImage,
        (clip, sub): (Clip, Clip),
        scale: f64,
    ) -> super::super::Result<()> {
        let compose_rect = fast.update_from_surface(layer, (clip, sub), scale)?;
        let mut full = ContentShadow::default();
        full.capture(layer, clip, scale)?;
        assert_eq!(fast.blurred, full.blurred, "edge blur scale={scale}");
        let mut patch = GlassPatch::default();
        let bg = shadow_test_backdrop();
        let (mut dst_fused, mut dst_full) = (bg.clone(), bg);
        full.compose(&mut dst_full, clip, (scale, 0.85));
        patch.capture(&shadow_test_backdrop(), clip);
        assert!(patch.all_opaque);
        assert!(fast.compose_subrect_from_backdrop(
            &mut dst_fused,
            (clip, clip),
            (&patch, scale, 0.85),
        ));
        assert_eq!(dst_fused, dst_full);
        assert!(clip_contains(clip, compose_rect));
        Ok(())
    }

    fn assert_content_shadow_edge_subrect_case(scale: f64) -> super::super::Result<()> {
        let clip = Clip {
            left: 4,
            top: 2,
            right: 84,
            bottom: 62,
        };
        let mut layer = RgbaImage::new(92, 70);
        for y in 2..12 {
            for x in 4..14 {
                layer.put_pixel(x, y, Rgba([180, 120, 90, 210]));
            }
        }
        let mut fast = ContentShadow::default();
        fast.capture(&layer, clip, scale)?;
        let corners = [
            Clip {
                left: 4,
                top: 2,
                right: 16,
                bottom: 14,
            },
            Clip {
                left: 72,
                top: 50,
                right: 84,
                bottom: 62,
            },
        ];
        for (i, sub) in corners.into_iter().enumerate() {
            for y in sub.top..sub.bottom.min(sub.top + 6) {
                for x in sub.left..sub.right.min(sub.left + 6) {
                    let v = if i == 0 { 255 } else { 190 };
                    layer.put_pixel(x, y, Rgba([v, 110, 200, v]));
                }
            }
            assert_edge_corner_update(&mut fast, &layer, (clip, sub), scale)?;
        }
        Ok(())
    }

    #[test]
    fn content_shadow_2d_bounds_and_local_update_match_full_capture_bit_for_bit()
    -> super::super::Result<()> {
        for scale in [1.0_f64, 1.25, 1.5] {
            assert_content_shadow_local_case(scale)?;
            assert_content_shadow_edge_subrect_case(scale)?;
        }
        Ok(())
    }
}
