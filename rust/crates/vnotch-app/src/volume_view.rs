//! `VolumeIndicatorContainer` in MainWindow.xaml.
use crate::Result;
use crate::canvas::{Canvas, Target, WHITE, pixel_bound};
use crate::clock::{Clip, ClockCanvas};
use crate::motion::{Curve, ValueTween};
use crate::text::{Font, Weight};
use crate::volume::Pose;
use image::RgbaImage;
use vnotch_core::foundation::math::{
    VolumeHudPaletteInput, VolumeHudStateInput, volume_hud_palette, volume_hud_state,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::Clip;

    #[test]
    fn reduced_motion_finishes_a_pending_label_translation_even_at_the_same_target() -> Result<()> {
        let mut view = View::new(96)?;
        let mut pose = Pose {
            hud_id: 1,
            ..Default::default()
        };
        view.sync_flow(&pose, ("10%", 30.0, 200.0));
        pose.now = 50.0;
        view.sync_flow(&pose, ("70%", 130.0, 200.0));
        pose.now = 60.0;
        pose.reduced = true;
        assert_eq!(view.sync_flow(&pose, ("70%", 130.0, 200.0)), 130.0);
        assert!(!view.flow.label_x.animating(60.0));
        assert!(!view.flow.digits.animating(60.0));
        Ok(())
    }

    #[test]
    fn resizing_the_hud_repositions_the_label_without_restarting_the_digits() -> Result<()> {
        let mut view = View::new(96)?;
        let mut pose = Pose {
            hud_id: 1,
            ..Default::default()
        };
        view.sync_flow(&pose, ("10%", 30.0, 180.0));
        pose.now = 100.0;
        view.sync_flow(&pose, ("55%", 90.0, 180.0));
        assert!(view.flow.label_x.animating(110.0));
        pose.now = 125.0;
        assert_eq!(view.sync_flow(&pose, ("55%", 110.0, 200.0)), 110.0);
        assert!(view.flow.digits.animating(125.0));
        assert!(!view.flow.digits.animating(600.0));
        Ok(())
    }

    #[test]
    fn muted_and_full_volume_draw_at_each_monitor_scale() -> Result<()> {
        for dpi in [96, 120, 144] {
            let mut panel = View::new(dpi)?;
            let mut render = |level, rtl| -> Result<u64> {
                let mut image = image::RgbaImage::new(360, 90);
                let target = Target {
                    clip: Clip {
                        left: 0,
                        top: 0,
                        right: 360,
                        bottom: 90,
                    },
                    image: &mut image,
                    scale: f64::from(dpi) / 96.0,
                    origin: (120.0, 30.0),
                    opacity: 1.0,
                };
                let pose = Pose {
                    level,
                    alpha: 1.0,
                    ..Pose::default()
                };
                panel.draw(target, (&pose, 240.0), (None, rtl))?;
                Ok(image.pixels().map(|p| u64::from(p[0])).sum())
            };
            let quiet = render(0.0, false)?;
            assert!(quiet > 0);
            assert!(render(1.0, false)? > quiet);
            assert!(render(1.0, true)? > quiet);
        }
        Ok(())
    }

    #[test]
    fn muted_pose_draws_slash_and_rolling_digits_animate_on_updates() -> Result<()> {
        let mut panel = View::new(96)?;
        let clip = Clip {
            left: 0,
            top: 0,
            right: 360,
            bottom: 90,
        };
        let mut render = |pose: Pose| -> Result<RgbaImage> {
            let mut image = RgbaImage::new(360, 90);
            let target = Target {
                clip,
                image: &mut image,
                scale: 1.0,
                origin: (180.0, 45.0),
                opacity: 1.0,
            };
            panel.draw(target, (&pose, 240.0), (Some([255, 80, 80]), false))?;
            Ok(image)
        };
        let base = Pose {
            level: 0.5,
            alpha: 1.0,
            hud_id: 1,
            now: 100.0,
            ..Pose::default()
        };
        let first = render(base)?;
        let updated = render(Pose {
            level: 0.55,
            now: 250.0,
            ..base
        })?;
        let muted = render(Pose {
            muted: true,
            now: 300.0,
            ..base
        })?;
        assert_ne!(first, updated);
        assert_ne!(first, muted);
        Ok(())
    }

    #[test]
    fn fading_volume_frames_reuse_cached_glow_masks() -> Result<()> {
        let mut panel = View::new(96)?;
        let clip = Clip {
            left: 0,
            top: 0,
            right: 360,
            bottom: 90,
        };
        let mut image = RgbaImage::new(360, 90);
        let mut pose = Pose {
            level: 0.6,
            alpha: 1.0,
            hud_id: 1,
            now: 100.0,
            ..Pose::default()
        };
        fn make_target(image: &mut RgbaImage, clip: Clip, opacity: f64) -> Target<'_> {
            Target {
                clip,
                image,
                scale: 1.0,
                origin: (180.0, 45.0),
                opacity,
            }
        }
        panel.draw(
            make_target(&mut image, clip, 1.0),
            (&pose, 240.0),
            (None, false),
        )?;
        let ticks_ptr = panel.glows.ticks.alpha.as_ptr();
        let speaker_ptr = panel.glows.speaker.alpha.as_ptr();
        assert!(panel.glows.ticks.key.is_some() && panel.glows.speaker.key.is_some());
        pose.alpha = 0.5;
        panel.draw(
            make_target(&mut image, clip, 0.5),
            (&pose, 240.0),
            (None, false),
        )?;
        assert_eq!(panel.glows.ticks.alpha.as_ptr(), ticks_ptr);
        assert_eq!(panel.glows.speaker.alpha.as_ptr(), speaker_ptr);
        Ok(())
    }
}

#[derive(Default)]
struct PercentFlow {
    hud_id: u64,
    digits: crate::widgets::NumberFlow,
    label_x: ValueTween,
    track: f64,
}

#[derive(Clone, Copy)]
struct PercentText {
    buf: [u8; 16],
    len: usize,
}

impl PercentText {
    fn new(percent: i32) -> Self {
        use std::io::Write;
        let mut buf = [0u8; 16];
        let mut cursor = std::io::Cursor::new(&mut buf[..]);
        let _ = write!(cursor, "{percent}%");
        let len = usize::try_from(cursor.position()).unwrap_or(0);
        Self { buf, len }
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

#[derive(PartialEq)]
struct TicksGlowKey {
    size: (u32, u32),
    sub_origin: (u64, u64),
    scale: u64,
    track: u64,
    pose_scale: (u64, u64),
    active_ticks: i32,
    tick_scales: [u64; 40],
    rtl: bool,
}

#[derive(PartialEq)]
struct SpeakerGlowKey {
    size: (u32, u32),
    sub_origin: (u64, u64),
    scale: u64,
    speaker_x: u64,
    speaker_scale: (u64, u64),
    codepoint: i32,
    rtl: bool,
}

struct GlowMask<K> {
    key: Option<K>,
    alpha: Vec<u8>,
}

impl<K> Default for GlowMask<K> {
    fn default() -> Self {
        Self {
            key: None,
            alpha: Vec::new(),
        }
    }
}

#[derive(Default)]
struct GlowCache {
    ticks: GlowMask<TicksGlowKey>,
    speaker: GlowMask<SpeakerGlowKey>,
    rgba: Vec<u8>,
    blur: Vec<u8>,
}

pub struct View {
    font: Font,
    flow: PercentFlow,
    glows: GlowCache,
}

#[derive(Clone, Copy)]
struct HudOverlay {
    label_center: (f64, f64),
    speaker_x: f64,
    codepoint: i32,
    media_rgb: Option<[u8; 3]>,
    rtl: bool,
}

fn glow_region(target: &Target<'_>, bounds: [f64; 4]) -> Option<(u32, u32, u32, u32)> {
    let scale = target.scale;
    let ox = pixel_bound(((target.origin.0 + bounds[0]) * scale).floor()).max(target.clip.left);
    let oy = pixel_bound(((target.origin.1 + bounds[1]) * scale).floor()).max(target.clip.top);
    let rx = pixel_bound(((target.origin.0 + bounds[0] + bounds[2]) * scale).ceil())
        .min(target.clip.right);
    let ry = pixel_bound(((target.origin.1 + bounds[1] + bounds[3]) * scale).ceil())
        .min(target.clip.bottom);
    let (w, h) = (rx.saturating_sub(ox), ry.saturating_sub(oy));
    (w > 0 && h > 0).then_some((ox, oy, w, h))
}

fn blur_alpha_inplace(
    alpha: &mut [u8],
    scratch: &mut Vec<u8>,
    (w, h): (u32, u32),
    radius_px: f64,
) -> bool {
    let mut radii = [0; 3];
    if vnotch_core::glass::gaussian_box_radii(radius_px / 3.0, 3, &mut radii).is_err() {
        return false;
    }
    let (Ok(wi), Ok(hi)) = (i32::try_from(w), i32::try_from(h)) else {
        return false;
    };
    scratch.resize(alpha.len(), 0);
    let buf = &mut scratch[..alpha.len()];
    for r in radii {
        if r > 0 && vnotch_core::imaging::blur::box_blur_alpha(alpha, buf, [wi, hi, r]).is_err() {
            return false;
        }
    }
    true
}

fn composite_alpha_mask(
    target: &mut Target<'_>,
    alpha: &[u8],
    (ox, oy, w, h): (u32, u32, u32, u32),
    (opacity, tint): (f64, [u8; 3]),
) {
    let saved = target.opacity;
    target.opacity = opacity;
    let stride = w as usize;
    for y in 0..h {
        let row = &alpha[y as usize * stride..(y as usize + 1) * stride];
        for (x, &sample) in row.iter().enumerate() {
            if sample > 0
                && let Ok(dx) = u32::try_from(x)
            {
                target.blend((ox + dx, oy + y), tint, f64::from(sample) / 255.0);
            }
        }
    }
    target.opacity = saved;
}

fn ticks_glow_key(
    (w, h): (u32, u32),
    (sub_origin, scale): ((f64, f64), f64),
    (pose, track, rtl): (&Pose, f64, bool),
    active_ticks: i32,
) -> TicksGlowKey {
    let active = usize::try_from(active_ticks.clamp(0, 40)).unwrap_or(0);
    let mut tick_scales = [0u64; 40];
    for (dst, &src) in tick_scales[..active].iter_mut().zip(&pose.tick_scales) {
        *dst = src.to_bits();
    }
    TicksGlowKey {
        size: (w, h),
        sub_origin: (sub_origin.0.to_bits(), sub_origin.1.to_bits()),
        scale: scale.to_bits(),
        track: track.to_bits(),
        pose_scale: (pose.scale.0.to_bits(), pose.scale.1.to_bits()),
        active_ticks,
        tick_scales,
        rtl,
    }
}

fn glow_sub_origin(target: &Target<'_>, (ox, oy): (u32, u32)) -> (f64, f64) {
    (
        target.origin.0 - f64::from(ox) / target.scale,
        target.origin.1 - f64::from(oy) / target.scale,
    )
}

fn extract_layer_alpha(layer: &RgbaImage, dst: &mut Vec<u8>) {
    dst.clear();
    dst.extend(
        layer
            .as_raw()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[0].max(p[1]).max(p[2]).max(p[3])),
    );
}

fn speaker_glow_key(
    size: (u32, u32),
    (sub_origin, scale): ((f64, f64), f64),
    (speaker_x, speaker_scale): (f64, (f64, f64)),
    (codepoint, rtl): (i32, bool),
) -> SpeakerGlowKey {
    SpeakerGlowKey {
        size,
        sub_origin: (sub_origin.0.to_bits(), sub_origin.1.to_bits()),
        scale: scale.to_bits(),
        speaker_x: speaker_x.to_bits(),
        speaker_scale: (speaker_scale.0.to_bits(), speaker_scale.1.to_bits()),
        codepoint,
        rtl,
    }
}

fn render_glow_mask<K: PartialEq>(
    mask: &mut GlowMask<K>,
    (rgba, blur): (&mut Vec<u8>, &mut Vec<u8>),
    (key, (w, h), sub_origin, scale, radius_px): (K, (u32, u32), (f64, f64), f64, f64),
    paint: impl FnOnce(&mut Target<'_>),
) -> bool {
    if mask.key.as_ref() == Some(&key) {
        return true;
    }
    rgba.clear();
    rgba.resize(w as usize * h as usize * 4, 0);
    let Some(mut layer) = RgbaImage::from_vec(w, h, std::mem::take(rgba)) else {
        mask.key = None;
        return false;
    };
    let clip = Clip {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    };
    let mut sub = Target {
        clip,
        image: &mut layer,
        scale,
        origin: sub_origin,
        opacity: 1.0,
    };
    paint(&mut sub);
    extract_layer_alpha(&layer, &mut mask.alpha);
    *rgba = layer.into_raw();
    let ok = blur_alpha_inplace(&mut mask.alpha, blur, (w, h), radius_px);
    mask.key = ok.then_some(key);
    ok
}

impl View {
    pub fn new(dpi: u32) -> Result<Self> {
        Ok(Self {
            font: Font::animated(dpi, Weight::Bold)?,
            flow: PercentFlow::default(),
            glows: GlowCache::default(),
        })
    }

    fn ticks(
        canvas: &mut Canvas<'_>,
        pose: &Pose,
        (track, rtl): (f64, bool),
        (colors, scales): ([u32; 40], [f64; 40]),
    ) {
        let (sx, sy) = pose.scale;
        let x = |offset: f64| (offset - track * 0.5) * sx * if rtl { -1.0 } else { 1.0 };
        for (i, (argb, scale)) in (0..40).zip(colors.into_iter().zip(scales)) {
            let [alpha, red, green, blue] = argb.to_be_bytes();
            let center = x((f64::from(i) + 0.5) * track / 40.0);
            let h = 9.2 * sy * scale;
            canvas.target.opacity = pose.alpha * f64::from(alpha) / 255.0;
            canvas.fill(
                [center - 1.2 * sx, 10.0 * sy - h * 0.5, 2.4 * sx, h],
                1.2 * sx,
                [red, green, blue],
            );
        }
    }

    fn draw_active_ticks_mask(
        target: &mut Target<'_>,
        pose: &Pose,
        (track, rtl, active_ticks): (f64, bool, i32),
        font: &mut Font,
    ) {
        let (sx, sy) = pose.scale;
        let x = |offset: f64| (offset - track * 0.5) * sx * if rtl { -1.0 } else { 1.0 };
        let mut canvas = Canvas {
            target: Target {
                image: target.image,
                clip: target.clip,
                scale: target.scale,
                origin: target.origin,
                opacity: 1.0,
            },
            font,
        };
        for (i, scale) in (0..active_ticks.clamp(0, 40)).zip(pose.tick_scales) {
            let center = x((f64::from(i) + 0.5) * track / 40.0);
            let h = 9.2 * sy * scale;
            canvas.fill(
                [center - 1.2 * sx, 10.0 * sy - h * 0.5, 2.4 * sx, h],
                1.2 * sx,
                WHITE,
            );
        }
    }

    fn waves(
        icon: &mut ClockCanvas<'_>,
        (sx, sy): (f64, f64),
        (codepoint, rtl): (i32, bool),
        opacity: f64,
    ) {
        let dir = if rtl { -1.0 } else { 1.0 };
        let base = icon.center;
        let wave1 = if codepoint >= 0xE993 { 1.0 } else { 0.22 };
        let wave2 = if codepoint >= 0xE995 {
            1.0
        } else if codepoint == 0xE994 {
            0.32
        } else {
            0.15
        };
        for (edge, radius, h, alpha) in
            [(16.3_f64, 3.8_f64, 2.5_f64, wave1), (19.1, 6.8, 5.0, wave2)]
        {
            icon.opacity = opacity * alpha;
            let origin_x = edge - (radius * radius - h * h).sqrt();
            let half_deg = (h / radius).clamp(-1.0, 1.0).asin().to_degrees();
            icon.center = (base.0 + (origin_x - 12.0) * sx * dir * icon.scale, base.1);
            icon.stroke_arc_scaled(
                (radius, (sx * dir, sy)),
                (-half_deg, 2.0 * half_deg),
                (2.1, WHITE),
            );
        }
        icon.center = base;
    }

    fn speaker_on_target(
        target: &mut Target<'_>,
        (offset, rtl): (f64, bool),
        (sx, sy): (f64, f64),
        (codepoint, media_rgb): (i32, Option<[u8; 3]>),
    ) {
        let center = (
            (target.origin.0 + offset) * target.scale,
            (target.origin.1 - 7.0 * sy) * target.scale,
        );
        let mut icon = ClockCanvas {
            image: target.image,
            clip: target.clip,
            center,
            scale: target.scale * 17.0 / 24.0,
            opacity: target.opacity,
        };
        let dir = if rtl { -1.0 } else { 1.0 };
        let point = |x: f64, y: f64| ((x - 12.0) * sx * dir, (y - 12.0) * sy);
        let horn = [
            point(3.6, 9.2),
            point(7.4, 9.2),
            point(12.6, 5.1),
            point(12.6, 18.9),
            point(7.4, 14.8),
            point(3.6, 14.8),
        ];
        icon.fill_rounded_polygon(&horn, 0.85 * sx.min(sy), WHITE);
        if codepoint == 0xE74F {
            for pen in [(4.4, [5; 3]), (2.2, media_rgb.unwrap_or(WHITE))] {
                icon.stroke_over(point(2.8, 3.6), point(20.6, 20.4), pen);
            }
        } else {
            Self::waves(&mut icon, (sx, sy), (codepoint, rtl), target.opacity);
        }
    }

    fn palette(active_ticks: i32, media_rgb: Option<[u8; 3]>) -> Result<([u32; 40], [f64; 40])> {
        let mut colors = [0; 40];
        let mut scales = [0.0; 40];
        volume_hud_palette(
            &VolumeHudPaletteInput {
                tick_count: 40,
                active_ticks,
                media_rgb,
            },
            &mut colors,
            &mut scales,
        )?;
        Ok((colors, scales))
    }

    fn layout(
        &mut self,
        (volume, muted): (f64, bool),
        track: f64,
        scale: f64,
    ) -> Result<(
        PercentText,
        f64,
        vnotch_core::foundation::math::VolumeHudLayout,
    )> {
        let mut request = VolumeHudStateInput {
            volume,
            muted,
            tick_count: 40,
            track_width: track,
            label_width: 28.0,
            min_left_x: 30.0,
        };
        let mut states = [0; 40];
        let percent = volume_hud_state(&request, &mut states)?.percentage;
        let label = PercentText::new(percent);
        request.label_width = self.font.label(label.as_str(), 12.0)?.advance / scale;
        let layout = volume_hud_state(&request, &mut states)?;
        Ok((label, request.label_width, layout))
    }

    fn sync_flow(&mut self, pose: &Pose, (label, label_x, track): (&str, f64, f64)) -> f64 {
        let reset = pose.reduced || pose.hud_id == 0 || self.flow.hud_id != pose.hud_id;
        if reset {
            self.flow.hud_id = pose.hud_id;
            self.flow.digits = crate::widgets::NumberFlow::default();
        }
        let resized = (self.flow.track - track).abs() > f64::EPSILON;
        self.flow.track = track;
        if !reset && !resized && (self.flow.label_x.value(pose.now) - label_x).abs() > 0.5 {
            self.flow.label_x.set(label_x, pose.now, 150.0);
        } else {
            self.flow.label_x = ValueTween::snap(label_x, Curve::AppleOut);
        }
        self.flow.digits.sync(label, '.', (pose.now, reset));
        self.flow.label_x.value(pose.now)
    }

    fn draw_glyph(
        (font, target): (&mut Font, &mut Target<'_>),
        text: &str,
        center: (f64, f64),
        (sx, sy): (f64, f64),
    ) -> Result<()> {
        if (sx - 1.0).abs() < 1e-6 && (sy - 1.0).abs() < 1e-6 {
            let label = font.label(text, 12.0)?;
            target.draw_label(label, center, WHITE)
        } else {
            let glyphs = font.projected(text, 12.0, (0.0, sx, sy))?;
            target.draw_label(&glyphs, center, WHITE)
        }
    }

    fn paint_ticks_glow(
        &mut self,
        target: &mut Target<'_>,
        (pose, track, rtl): (&Pose, f64, bool),
        (active_ticks, tint): (i32, [u8; 3]),
    ) {
        let opacity = pose.alpha * 0.65;
        if active_ticks <= 0 || opacity <= 0.001 || target.opacity <= 0.001 {
            return;
        }
        let (sx, sy) = pose.scale;
        let bounds = [
            -track * 0.5 * sx - 12.0,
            10.0 * sy - 14.0,
            track * sx + 24.0,
            28.0,
        ];
        let Some(rect @ (ox, oy, w, h)) = glow_region(target, bounds) else {
            return;
        };
        let (sub_origin, scale) = (glow_sub_origin(target, (ox, oy)), target.scale);
        let key = ticks_glow_key(
            (w, h),
            (sub_origin, scale),
            (pose, track, rtl),
            active_ticks,
        );
        let (g, font) = (&mut self.glows, &mut self.font);
        let args = (key, (w, h), sub_origin, scale, 8.0 * scale);
        let draw = |s: &mut Target<'_>| {
            Self::draw_active_ticks_mask(s, pose, (track, rtl, active_ticks), font);
        };
        if render_glow_mask(&mut g.ticks, (&mut g.rgba, &mut g.blur), args, draw) {
            composite_alpha_mask(target, &g.ticks.alpha, rect, (opacity, tint));
        }
    }

    fn paint_speaker_glow(
        &mut self,
        target: &mut Target<'_>,
        (pose, rtl): (&Pose, bool),
        (codepoint, speaker_x, media_rgb): (i32, f64, Option<[u8; 3]>),
    ) {
        let opacity = pose.alpha * 0.52;
        if pose.muted || codepoint == 0xE74F || opacity <= 0.001 || target.opacity <= 0.001 {
            return;
        }
        let (sx, sy) = pose.scale;
        let bounds = [speaker_x - 16.0, -7.0 * sy - 16.0, 32.0, 32.0];
        let Some(rect @ (ox, oy, w, h)) = glow_region(target, bounds) else {
            return;
        };
        let (sub_origin, scale) = (glow_sub_origin(target, (ox, oy)), target.scale);
        let (icon_x, icon_y) = crate::motion::liquid_axes(pose.icon_scale);
        let sp_scale = (sx * icon_x, sy * icon_y);
        let key = speaker_glow_key(
            (w, h),
            (sub_origin, scale),
            (speaker_x, sp_scale),
            (codepoint, rtl),
        );
        let g = &mut self.glows;
        let args = (key, (w, h), sub_origin, scale, 6.0 * scale);
        let draw = |s: &mut Target<'_>| {
            Self::speaker_on_target(s, (speaker_x, rtl), sp_scale, (codepoint, media_rgb));
        };
        if render_glow_mask(&mut g.speaker, (&mut g.rgba, &mut g.blur), args, draw) {
            let tint = media_rgb.unwrap_or(WHITE);
            composite_alpha_mask(target, &g.speaker.alpha, rect, (opacity, tint));
        }
    }

    fn paint_glows(
        &mut self,
        target: &mut Target<'_>,
        (pose, track, rtl): (&Pose, f64, bool),
        (active_ticks, codepoint, speaker_x, media_rgb): (i32, i32, f64, Option<[u8; 3]>),
    ) {
        self.paint_ticks_glow(
            target,
            (pose, track, rtl),
            (active_ticks, media_rgb.unwrap_or(WHITE)),
        );
        self.paint_speaker_glow(target, (pose, rtl), (codepoint, speaker_x, media_rgb));
    }

    fn draw_percent_and_speaker(
        &mut self,
        target: &mut Target<'_>,
        (pose, label): (&Pose, &str),
        overlay: HudOverlay,
    ) -> Result<()> {
        let (sx, sy) = pose.scale;
        let (icon_x, icon_y) = crate::motion::liquid_axes(pose.icon_scale);
        let speaker_scale = (sx * icon_x, sy * icon_y);
        if self.flow.digits.animating(pose.now) {
            let mut canvas = Canvas {
                target: Target {
                    image: &mut *target.image,
                    origin: target.origin,
                    scale: target.scale,
                    opacity: target.opacity,
                    clip: target.clip,
                },
                font: &mut self.font,
            };
            let (x, y) = overlay.label_center;
            self.flow
                .digits
                .draw(&mut canvas, (x, y, 12.0, WHITE), (pose.now, 0))?;
        } else {
            Self::draw_glyph(
                (&mut self.font, target),
                label,
                overlay.label_center,
                pose.scale,
            )?;
        }
        Self::speaker_on_target(
            target,
            (overlay.speaker_x, overlay.rtl),
            speaker_scale,
            (overlay.codepoint, overlay.media_rgb),
        );
        Ok(())
    }

    fn draw_ticks(
        &mut self,
        target: &mut Target<'_>,
        (pose, track, rtl): (&Pose, f64, bool),
        colors: [u32; 40],
    ) {
        let mut canvas = Canvas {
            target: Target {
                clip: target.clip,
                image: &mut *target.image,
                origin: target.origin,
                scale: target.scale,
                opacity: target.opacity,
            },
            font: &mut self.font,
        };
        Self::ticks(&mut canvas, pose, (track, rtl), (colors, pose.tick_scales));
    }

    pub fn draw(
        &mut self,
        mut target: Target<'_>,
        (pose, width): (&Pose, f64),
        (media_rgb, rtl): (Option<[u8; 3]>, bool),
    ) -> Result<()> {
        let (sx, sy) = pose.scale;
        let track = (width - 28.0).max(1.0);
        let x = |offset: f64| (offset - track * 0.5) * sx * if rtl { -1.0 } else { 1.0 };
        let (label, label_width, layout) =
            self.layout((pose.level, pose.muted), track, target.scale)?;
        let (colors, _) = Self::palette(layout.active_ticks, media_rgb)?;
        let speaker_x = x(8.5);
        let glow_args = (
            layout.active_ticks,
            layout.icon_codepoint,
            speaker_x,
            media_rgb,
        );
        self.paint_glows(&mut target, (pose, track, rtl), glow_args);
        let glided_x = self.sync_flow(pose, (label.as_str(), layout.label_offset_x, track));
        self.draw_ticks(&mut target, (pose, track, rtl), colors);
        target.opacity = pose.alpha * 250.0 / 255.0;
        let overlay = HudOverlay {
            label_center: (x(glided_x + label_width * 0.5), -6.5 * sy),
            speaker_x,
            codepoint: layout.icon_codepoint,
            media_rgb,
            rtl,
        };
        self.draw_percent_and_speaker(&mut target, (pose, label.as_str()), overlay)
    }
}
