use super::redraw::without_timestamps;
use super::shell::paint_plain_base;
use super::viewport::Viewport;
use crate::canvas::Target;
use crate::clock::Clip;
use crate::motion::Frame;
use image::RgbaImage;

pub(super) struct SpectrumLayer<'a> {
    viewport: Viewport,
    surface: &'a mut RgbaImage,
    dirty: &'a mut Clip,
    region: &'a mut Option<SpectrumRegion>,
    fill: [u8; 3],
    glass_ink: Option<crate::canvas::Color>,
    border: Option<[u8; 3]>,
}

impl<'a> SpectrumLayer<'a> {
    pub(super) fn bind(renderer: &'a mut super::Renderer) -> Self {
        let adapt_ink = renderer.style.liquid_glass
            && (renderer.style.compact_ink == crate::canvas::DARK_INK || !renderer.live_glass());
        Self {
            viewport: Viewport::from_renderer(renderer),
            surface: &mut renderer.surface,
            dirty: &mut renderer.dirty,
            region: &mut renderer.cache.spectrum,
            fill: renderer.style.fill,
            glass_ink: adapt_ink.then_some(renderer.style.compact_ink),
            border: renderer.style.border,
        }
    }

    pub(super) fn redraw(
        &mut self,
        frame: &Frame,
        music: &crate::compact_music::Music,
        artwork: &crate::artwork::Artwork,
    ) -> crate::Result<bool> {
        let Some(region) = self.region.take() else {
            return Ok(false);
        };
        let color = frame.transport.palette.visualizer_ink;
        if !SpectrumRegion::cacheable(
            frame,
            music,
            artwork,
            (self.viewport.island, self.fill, self.border),
        ) || !region.matches(frame, artwork.revision)
        {
            return Ok(false);
        }
        let clip = region.clip;
        paint_plain_base(self.surface, clip);
        *self.dirty = clip;
        music.bars.draw(
            Target {
                image: self.surface,
                clip,
                origin: region.origin,
                scale: self.viewport.scale,
                opacity: 1.0,
            },
            ((1.0, 1.0), color),
            music.feedback(),
        )?;
        *self.region = Some(region);
        Ok(true)
    }

    pub(super) fn compact_bars(
        &mut self,
        frame: &Frame,
        (music, artwork): (&crate::compact_music::Music, &crate::artwork::Artwork),
        ((x, y), axes, opacity): ((f64, f64), (f64, f64), f64),
    ) -> crate::Result<()> {
        if opacity <= 0.0 {
            return Ok(());
        }
        let (scale_x, scale_y) = axes;
        let clip = self
            .viewport
            .clip(x - 1.0, y - 9.5, (20.0 * scale_x + 2.0, 19.0));
        let origin = (x, y - 8.5 * scale_y);
        self.cache_spectrum(frame, (music, artwork), (clip, origin));
        let target = Target {
            image: self.surface,
            clip,
            origin,
            scale: self.viewport.scale,
            opacity,
        };
        let color = self
            .glass_ink
            .unwrap_or(frame.transport.palette.visualizer_ink);
        music.bars.draw(target, (axes, color), music.feedback())
    }

    fn cache_spectrum(
        &mut self,
        frame: &Frame,
        (music, artwork): (&crate::compact_music::Music, &crate::artwork::Artwork),
        (clip, origin): (Clip, (f64, f64)),
    ) {
        if SpectrumRegion::cacheable(
            frame,
            music,
            artwork,
            (self.viewport.island, self.fill, self.border),
        ) {
            *self.region = Some(SpectrumRegion {
                frame: *frame,
                revision: artwork.revision,
                color: frame.transport.palette.visualizer_ink,
                clip,
                origin,
            });
        }
    }
}

pub(super) struct SpectrumRegion {
    frame: Frame,
    revision: u64,
    color: [u8; 3],
    clip: Clip,
    origin: (f64, f64),
}

impl SpectrumRegion {
    fn cacheable(
        frame: &Frame,
        music: &crate::compact_music::Music,
        artwork: &crate::artwork::Artwork,
        (island, fill, border): (bool, [u8; 3], Option<[u8; 3]>),
    ) -> bool {
        let Some(pose) = frame.music else {
            return false;
        };
        let radius_ok = frame.radius <= 20.0
            || (!island
                && frame.compact_hover.active()
                && frame.radius <= 24.0
                && frame.height >= 50.0);
        pose.alpha >= 1.0
            && pose.cover_alpha >= 1.0
            && !pose.hide_cover
            && !pose.transformed()
            && frame.peek.is_none()
            && frame.volume.is_none()
            && !music.thumb_hover_animating(frame.now)
            && frame.cover_elapsed >= 820.0
            && !artwork.animating()
            && !artwork.pending_blur_active()
            && frame.privacy.is_none()
            && frame.flying_cover.is_none()
            && frame.island_morph.is_none()
            && frame.compact_hover_dx.abs() <= 1e-6
            && frame.glow <= 1e-6
            && frame.shell_bounce_delta.abs() <= 1e-6
            && frame.completion_restore.is_none()
            && fill == [0; 3]
            && border.is_none()
            && frame.width >= 80.0
            && frame.height >= 30.0
            && radius_ok
    }

    fn matches(&self, frame: &Frame, revision: u64) -> bool {
        without_timestamps(*frame) == without_timestamps(self.frame)
            && self.revision == revision
            && self.color == frame.transport.palette.visualizer_ink
    }
}
