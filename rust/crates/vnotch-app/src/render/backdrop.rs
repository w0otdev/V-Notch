use super::layers::for_each_shell_row;
use super::sampling::{ArtworkColumn, ArtworkRow};
use super::scratch::RenderScratch;
use super::viewport::{BackdropMask, Viewport, intersect_clip};
use super::{WIDTH, byte};
use crate::canvas::Target;
use crate::clock::Clip;
use crate::motion::Frame;
use image::{Rgba, RgbaImage};

#[derive(Clone, Copy)]
pub(super) enum WidgetBackground {
    Lyrics,
    Canvas(f64),
}

impl WidgetBackground {
    fn bounds(
        self,
        frame: &Frame,
        (top, content_width): (f64, f64),
        island: bool,
    ) -> (f64, f64, f64, f64) {
        let inset = match self {
            WidgetBackground::Canvas(_) => 0.,
            WidgetBackground::Lyrics => 30.,
        };
        let x = (f64::from(WIDTH) - content_width) * 0.5 + frame.media_x + 260.0 + inset;
        let y = top + frame.content_y + if island { -14.5 } else { -18.0 };
        (x, y, content_width - 248.0 - inset, 191.0)
    }

    fn paint_rows(
        self,
        target: &mut Target<'_>,
        (height, ih_zoom): (f64, f64),
        (image, samples): (&RgbaImage, &[ArtworkColumn]),
    ) {
        let (scale, stride) = (target.scale, target.image.width() as usize);
        let clip = target.clip;
        let (x0, x1) = (clip.left as usize, clip.right as usize);
        let y = target.origin.1;
        let opacity = target.opacity;
        let pixels = target.image.as_mut().as_chunks_mut::<4>().0;
        for_each_shell_row(pixels, stride, clip.top..clip.bottom, |row, line| {
            let v = ((f64::from(row) + 0.5) / scale - y) / height;
            let dy = (v - 0.60) / 0.60;
            if let Some(src_row) = ArtworkRow::new(image, 0.5 + (v - 0.5) * height / ih_zoom) {
                widget_row_paint(&mut line[x0..x1], samples, &src_row, (dy, opacity, self));
            }
        });
    }
}

pub(super) struct BackdropPainter<'a> {
    viewport: Viewport,
    surface: &'a mut RgbaImage,
    scratch: &'a mut RenderScratch,
    last_bounds: &'a mut Option<Clip>,
    glass: bool,
}

impl<'a> BackdropPainter<'a> {
    pub(super) fn bind(renderer: &'a mut super::Renderer) -> Self {
        Self {
            viewport: Viewport::from_renderer(renderer),
            glass: renderer.style.glass_enabled(renderer.glass.as_ref()),
            surface: &mut renderer.surface,
            scratch: &mut renderer.scratch,
            last_bounds: &mut renderer.cache.last_bounds,
        }
    }

    pub(super) fn media_background(
        &mut self,
        frame: &Frame,
        (top, clip, content_width): (f64, Clip, f64),
        source: (
            &crate::artwork::Artwork,
            &vnotch_core::settings::NotchSettings,
        ),
    ) {
        let Some(layers) = BackdropLayers::new(frame, clip, source, self.glass) else {
            return;
        };
        for mask in BackdropMask::media(frame, top, content_width, self.viewport.island) {
            self.backdrop_mask(&mask, &layers);
        }
    }

    pub(super) fn backdrop_mask(&mut self, mask: &BackdropMask, layers: &BackdropLayers<'_>) {
        let [x, mid, w, h] = mask.rect;
        let image = layers.current.0;
        let y = mid - h * 0.5;
        let clip = intersect_clip(self.viewport.clip(x, y, (w, h)), layers.clip);
        if clip.left >= clip.right || clip.top >= clip.bottom {
            return;
        }
        self.extend_last_bounds(clip);
        let scale = self.viewport.scale;
        let cols =
            self.scratch
                .fill_backdrop_columns((scale, clip.left..clip.right), mask, image.width());
        let stride = self.surface.width() as usize;
        let (left, right) = (clip.left as usize, clip.right as usize);
        let pixels = self.surface.as_mut().as_chunks_mut::<4>().0;
        for_each_shell_row(pixels, stride, clip.top..clip.bottom, |row, full_line| {
            let sample_y = ((f64::from(row) + 0.5) / scale - y) / h;
            backdrop_row_paint(&mut full_line[left..right], cols, mask, (layers, sample_y));
        });
    }

    pub(super) fn lyrics_background(
        &mut self,
        frame: &Frame,
        area: (f64, Clip, f64),
        (playback, settings): (
            &crate::media::Playback,
            &vnotch_core::settings::NotchSettings,
        ),
    ) {
        let blend = frame.lyrics_blend.clamp(0.0, 1.0);
        let reduced = playback.lyrics.reduced;
        if let Some(image) = playback.video.visible_frame(frame.now, reduced) {
            let opacity = blend * playback.video.canvas_opacity(frame.now, reduced);
            let brightness = settings.spotify_canvas_brightness.clamp(0.2, 1.0);
            let brightness = if self.glass && opacity > 0. {
                crate::glass::canvas_brightness(image, brightness)
            } else {
                brightness
            };
            self.widget_background(
                frame,
                area,
                (image, opacity, WidgetBackground::Canvas(brightness)),
            );
        }
        let fallback = playback.video.blur_fallback_opacity(frame.now, reduced);
        if !self.glass && fallback > 0.001 {
            for (image, opacity) in playback
                .artwork
                .lyrics_layers(settings)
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

    pub(super) fn widget_background(
        &mut self,
        frame: &Frame,
        (top, clip, content_width): (f64, Clip, f64),
        (image, opacity, style): (&RgbaImage, f64, WidgetBackground),
    ) {
        let (x, y, width, height) = style.bounds(frame, (top, content_width), self.viewport.island);
        let clip = intersect_clip(self.viewport.clip(x, y, (width, height)), clip);
        if width <= 0.
            || opacity <= 0.
            || frame.content_alpha <= 0.
            || clip.left >= clip.right
            || clip.top >= clip.bottom
        {
            return;
        }
        let (iw, ih) = (f64::from(image.width()), f64::from(image.height()));
        let zoom = (width / iw).max(height / ih);
        self.scratch.fill_widget_columns(
            (self.viewport.scale, clip.left..clip.right),
            (x, width, iw * zoom),
            image.width(),
        );
        let bg_w = frame.collapse_waves.map_or(1.0, |(_, _, bg)| bg);
        let mut target = Target {
            image: self.surface,
            clip,
            origin: (x, y),
            scale: self.viewport.scale,
            opacity: opacity * frame.content_alpha * bg_w,
        };
        style.paint_rows(
            &mut target,
            (height, ih * zoom),
            (image, &self.scratch.artwork_columns),
        );
    }

    fn extend_last_bounds(&mut self, clip: Clip) {
        if let Some(bounds) = self.last_bounds.as_mut() {
            bounds.left = bounds.left.min(clip.left);
            bounds.right = bounds.right.max(clip.right);
            bounds.top = bounds.top.min(clip.top);
            bounds.bottom = bounds.bottom.max(clip.bottom);
        }
    }
}

pub(super) struct BackdropLayers<'a> {
    pub(super) clip: Clip,
    pub(super) current: (&'a RgbaImage, f64, f64),
    pub(super) outgoing: Option<(&'a RgbaImage, f64, f64)>,
    pub(super) fade: f64,
    pub(super) alpha: f64,
}

impl<'a> BackdropLayers<'a> {
    fn new(
        frame: &Frame,
        clip: Clip,
        (artwork, settings): (
            &'a crate::artwork::Artwork,
            &vnotch_core::settings::NotchSettings,
        ),
        glass: bool,
    ) -> Option<Self> {
        let (image, opacity) = artwork.backdrop(settings)?;
        if glass {
            return None;
        }
        let outgoing = artwork
            .outgoing_backdrop(settings)
            .map(|(old, alpha)| (old, alpha, artwork.outgoing_backdrop_gain(settings)));
        let fade = Self::fade(frame.cover_elapsed, outgoing.is_some());
        let bg_w = frame.collapse_waves.map_or(1.0, |(_, _, bg)| bg);
        Some(Self {
            clip,
            current: (image, opacity, artwork.backdrop_gain(settings)),
            outgoing: outgoing.filter(|_| fade < 1.0),
            fade,
            alpha: frame.content_alpha * bg_w,
        })
    }

    fn fade(elapsed: f64, crossfade: bool) -> f64 {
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
    artwork_columns: &[ArtworkColumn],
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

pub(super) fn backdrop_row_paint(
    scanline: &mut [[u8; 4]],
    artwork_columns: &[ArtworkColumn],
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
