use super::WIDTH;
use super::redraw::without_timestamps;
use super::viewport::Viewport;
use crate::canvas::Target;
use crate::clock::Clip;
use crate::motion::Frame;
use image::RgbaImage;

pub(super) struct PrivacyLayer<'a> {
    viewport: Viewport,
    surface: &'a mut RgbaImage,
    base: &'a mut Option<(Frame, RgbaImage)>,
    dirty: &'a mut Clip,
}

impl<'a> PrivacyLayer<'a> {
    pub(super) fn bind(renderer: &'a mut super::Renderer) -> Self {
        Self {
            viewport: Viewport::from_renderer(renderer),
            surface: &mut renderer.surface,
            base: &mut renderer.cache.privacy_base,
            dirty: &mut renderer.dirty,
        }
    }

    pub(super) fn draw(&mut self, frame: &Frame, top: f64, idle_widget: &str) {
        if let Some(dot) = frame.privacy {
            if idle_widget == "none" && frame.music.is_none() {
                let (clip, _) = self.dot_bounds(frame, top);
                let image = image::imageops::crop_imm(
                    &*self.surface,
                    clip.left,
                    clip.top,
                    clip.right - clip.left,
                    clip.bottom - clip.top,
                )
                .to_image();
                *self.base = Some((*frame, image));
            }
            self.privacy_dot(frame, top, dot);
        }
    }

    pub(super) fn redraw(&mut self, frame: &Frame, top: f64, idle_widget: &str) -> bool {
        let Some((mut cached, image)) = self.base.take() else {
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
            || idle_widget != "none"
        {
            return false;
        }
        let (clip, _) = self.dot_bounds(frame, top);
        *self.dirty = clip;
        image::imageops::replace(self.surface, &image, clip.left.into(), clip.top.into());
        *self.base = Some((cached, image));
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
            + if self.viewport.island {
                frame.height * 0.5
            } else {
                11.2 + 3.5
            };
        let clip = self.viewport.clip(center - 5.0, y - 5.0, (10.0, 10.0));
        (clip, (center, y))
    }

    fn privacy_dot(&mut self, frame: &Frame, top: f64, dot: crate::privacy::Dot) {
        let (clip, (center, y)) = self.dot_bounds(frame, top);
        let mut target = Target {
            image: self.surface,
            clip,
            origin: (center, y),
            scale: self.viewport.scale,
            opacity: dot.alpha,
        };
        let radius = 3.5 * dot.scale;
        for row in clip.top..clip.bottom {
            let dy = f64::from(row) + 0.5 - y * self.viewport.scale;
            for col in clip.left..clip.right {
                let dx = f64::from(col) + 0.5 - center * self.viewport.scale;
                let coverage = (radius * self.viewport.scale + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0);
                target.blend((col, row), dot.color, coverage);
            }
        }
    }
}
