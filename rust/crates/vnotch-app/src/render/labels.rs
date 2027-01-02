use super::cache::RenderCache;
use super::fonts::{RenderFonts, cached_bold_font};
use super::redraw::TextStrip;
use super::viewport::{CoverBounds, Viewport};
use super::{Renderer, WIDTH};
use crate::canvas::{Canvas, Color, Target, WHITE};
use crate::media::TRACK_WIDTH;
use crate::motion::{Frame, MainView};
use image::RgbaImage;

pub(super) struct MediaLabels<'a> {
    viewport: Viewport,
    surface: &'a mut RgbaImage,
    fonts: &'a mut RenderFonts,
    dpi: u32,
    locale: &'a vnotch_core::i18n::LocaleService,
    cache: &'a mut RenderCache,
    cache_track: bool,
}

impl<'a> MediaLabels<'a> {
    pub(super) fn bind(renderer: &'a mut Renderer) -> Self {
        Self {
            viewport: Viewport::from_renderer(renderer),
            cache_track: !renderer.style.glass_enabled(renderer.glass.as_ref())
                && renderer.style.active_fill == [0; 3],
            surface: &mut renderer.surface,
            fonts: &mut renderer.fonts,
            dpi: renderer.dpi,
            locale: &renderer.locale,
            cache: &mut renderer.cache,
        }
    }

    pub(super) fn compact_title(
        &mut self,
        frame: &Frame,
        (left, top): (f64, f64),
        (view, ink): (&MainView, Option<Color>),
    ) -> crate::Result<()> {
        if frame.compact_hover.info_alpha <= 0.001 {
            return Ok(());
        }
        let clip = self.viewport.clip(left, top, (frame.width, frame.height));
        let font = cached_bold_font(&mut self.fonts.compact_title, self.dpi)?;
        let target = Target {
            image: self.surface,
            clip,
            origin: (left, top),
            scale: self.viewport.scale,
            opacity: if ink.is_some() { 1.0 } else { 238.0 / 255.0 },
        };
        view.paint_compact_title(frame, Canvas { target, font }, ink.unwrap_or(WHITE))
    }

    pub(super) fn copied_label(
        &mut self,
        frame: &Frame,
        (top, x): (f64, f64),
        (peek, ink): (crate::compact_music::PeekPose, Color),
    ) -> crate::Result<()> {
        let clip = self.viewport.clip(
            (f64::from(WIDTH) - frame.width) * 0.5,
            top,
            (frame.width, frame.height),
        );
        let ((sx, sy), start) = (peek.axes, x * self.viewport.scale);
        let y = if self.viewport.island {
            top + crate::compact_music::compact_row_center_y(frame, self.viewport.island, sy)
                + 2.0 * sy
        } else {
            top + 15.75 * sy
        };
        let value = self.cache.copied_label_text(self.locale);
        let font = self.fonts.copied(self.dpi)?;
        let label = font.projected_ref(value, 11.0, (start - start.floor(), sx, sy))?;
        let center = (start.floor() + label.advance * 0.5) / self.viewport.scale;
        Target {
            image: self.surface,
            clip,
            origin: (0.0, 0.0),
            scale: self.viewport.scale,
            opacity: peek.text_alpha,
        }
        .draw_label(label, (center, y), ink)
    }

    pub(super) fn draw_pip_badge(&mut self, bounds: CoverBounds, opacity: f64, zoom: f64) {
        if opacity <= 0.001 || zoom <= 0.01 {
            return;
        }
        let (sx, sy) = crate::motion::liquid_axes(zoom);
        let radius = crate::motion::ButtonTransform::scaled(zoom).radius(5.0);
        let w = 26.0 * sx;
        let h = 15.0 * sy;
        let x = bounds.center.0 - (bounds.half - 6.0) * sx;
        let y = bounds.center.1 + (bounds.half - 6.0) * sy - h;
        let clip = self.viewport.clip(x - 1.0, y - 1.0, (w + 2.0, h + 2.0));
        let Ok(font) = self.fonts.media(self.dpi) else {
            return;
        };
        let target = Target {
            image: self.surface,
            clip,
            origin: (0.0, 0.0),
            scale: self.viewport.scale,
            opacity: opacity * 0.72,
        };
        let mut canvas = crate::canvas::Canvas { target, font };
        canvas.fill([x, y, w, h], radius, [0; 3]);
        canvas.target.opacity = opacity;
        crate::menu_motion::draw_curved_rim(
            &mut canvas,
            [x, y, w, h],
            (radius, 0.75),
            (crate::canvas::WHITE, 0.22),
        );
        let _ = canvas.label("PiP", (x + w * 0.5, y + h * 0.5), (9.0, [255; 3]));
    }

    pub(super) fn track(
        &mut self,
        (x, y): (f64, f64),
        player: &crate::media::Playback,
        (opacity, pose): (f64, &crate::media::TransportPose),
    ) -> crate::Result<()> {
        if self.cache_track && opacity >= 1.0 {
            let strip = self.viewport.clip(x, y - 1.0, (TRACK_WIDTH, 48.0));
            self.cache
                .text_strip
                .capture(self.surface, ((x, y), strip), pose.text);
        }
        let clip = self.viewport.clip(x, y - 1.0, (TRACK_WIDTH, 92.0));
        let font = self.fonts.media(self.dpi)?;
        let mut target = Target {
            image: self.surface,
            origin: (x, y),
            scale: self.viewport.scale,
            clip,
            opacity,
        };
        TextStrip::draw_rows(&mut target, font, player, pose)?;
        let (position, duration) = player.times();
        TextStrip::draw_times(&mut target, font, (&position, &duration), pose)
    }
}
