use super::layers::{composite_scaled_over, fill_layer_alpha, patch_target};
use super::scratch::RenderScratch;
use super::viewport::Viewport;
use crate::canvas::Target;
use crate::clock::Clip;
use crate::media::MediaPalette;
use crate::motion::Frame;
use image::RgbaImage;

pub(super) struct LyricsPass<'a> {
    viewport: Viewport,
    surface: &'a mut RgbaImage,
    scratch: &'a mut RenderScratch,
    lyrics: &'a mut Option<crate::lyrics_view::View>,
    locale: &'a vnotch_core::i18n::LocaleService,
    dpi: u32,
}

impl<'r> LyricsPass<'r> {
    pub(super) fn bind(renderer: &'r mut super::Renderer) -> Self {
        Self {
            viewport: Viewport::from_renderer(renderer),
            surface: &mut renderer.surface,
            scratch: &mut renderer.scratch,
            lyrics: &mut renderer.lyrics,
            locale: &renderer.locale,
            dpi: renderer.dpi,
        }
    }

    fn view<'a>(
        slot: &'a mut Option<crate::lyrics_view::View>,
        dpi: u32,
        locale: &vnotch_core::i18n::LocaleService,
    ) -> crate::Result<&'a mut crate::lyrics_view::View> {
        match slot {
            Some(lyrics) => Ok(lyrics),
            None => Ok(slot.insert(crate::lyrics_view::View::new(dpi, locale)?)),
        }
    }

    pub(super) fn draw_right_lyrics(
        &mut self,
        (frame, playback): (&Frame, &crate::media::Playback),
        (left, base_y): (f64, f64),
        (base_scale, opacity): (f64, f64),
    ) -> crate::Result<()> {
        let lyrics = playback.lyrics.display();
        let reveal = lyrics.container_alpha(frame.now);
        if opacity <= 0.001 || !lyrics.active() || reveal <= 0.001 {
            return Ok(());
        }
        let zoom = base_scale * (0.96 + 0.04 * reveal);
        let slide_y = 10.0 * (1.0 - reveal);
        self.draw_lyrics(
            (playback, frame.transport.palette),
            (left, base_y + slide_y),
            (zoom, opacity),
        )
    }

    pub(super) fn draw_lyrics(
        &mut self,
        (playback, palette): (&crate::media::Playback, MediaPalette),
        (left, y): (f64, f64),
        (zoom, opacity): (f64, f64),
    ) -> crate::Result<()> {
        if (zoom - 1.0).abs() > 1e-4 {
            return self.draw_zoomed_lyrics((playback, palette), (left, y), (zoom, opacity));
        }
        let clip = self.viewport.clip(left + 323.0, y - 64.0, (134.0, 126.0));
        let target = Target {
            clip,
            image: self.surface,
            origin: (left + 455.0, y - 1.0),
            scale: self.viewport.scale,
            opacity,
        };
        let lyrics = Self::view(self.lyrics, self.dpi, self.locale)?;
        lyrics.paint(target, playback, palette)
    }

    fn draw_zoomed_lyrics(
        &mut self,
        (playback, palette): (&crate::media::Playback, MediaPalette),
        (left, y): (f64, f64),
        (zoom, opacity): (f64, f64),
    ) -> crate::Result<()> {
        let viewport = Viewport {
            active_clip: None,
            ..self.viewport
        };
        let clip = viewport.clip(left + 323.0, y - 64.0, (134.0, 126.0));
        let w = clip.right.saturating_sub(clip.left);
        let h = clip.bottom.saturating_sub(clip.top);
        if w == 0 || h == 0 || zoom <= 0.01 {
            return Ok(());
        }
        let scale = self.viewport.scale;
        let mut layer = self.scratch.take_patch((w, h));
        let origin = (
            left + 455.0 - f64::from(clip.left) / scale,
            y - 1.0 - f64::from(clip.top) / scale,
        );
        let sub = patch_target(&mut layer, origin, scale, opacity);
        let res = Self::view(self.lyrics, self.dpi, self.locale)
            .and_then(|v| v.paint(sub, playback, palette));
        if res.is_ok() {
            self.composite_zoomed_lyrics_layer(
                &mut layer,
                (clip, left, y),
                (zoom, palette.title_ink),
            );
        }
        self.scratch.patch_scratch = layer;
        res
    }

    fn composite_zoomed_lyrics_layer(
        &mut self,
        layer: &mut RgbaImage,
        (clip, left, y): (Clip, f64, f64),
        (zoom, ink): (f64, [u8; 3]),
    ) {
        fill_layer_alpha(layer, ink);
        let (sx, sy) = crate::motion::liquid_axes(zoom);
        let dst = self.viewport.clip(
            left + 395.925 + (323.0 - 395.925) * sx - 1.0,
            y - 64.0 * sy - 1.0,
            (134.0 * sx + 2.0, 126.0 * sy + 2.0),
        );
        let src_origin = (f64::from(clip.left), f64::from(clip.top));
        let pivot = (
            (left + 395.925) * self.viewport.scale,
            y * self.viewport.scale,
        );
        composite_scaled_over(self.surface, layer, (src_origin, dst), (pivot, zoom));
    }
}
