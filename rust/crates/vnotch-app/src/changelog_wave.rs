//! `ChangelogBlurWave` for both the Settings pane and its release notes.
//! `settings_page_turn::Wave` currently hardcodes a vertical 652-DIP pane.
use crate::motion::{progress, spline};
use image::{RgbaImage, imageops};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

struct Capture {
    sharp: RgbaImage,
    soft: RgbaImage,
    axis: Axis,
    forward: bool,
    elapsed: f64,
    duration: f64,
    band: f64,
    dimensions: (u32, u32),
}

#[derive(Default)]
pub struct Wave {
    last: Option<Duration>,
    capture: Option<Capture>,
}

impl Wave {
    pub fn stop(&mut self) {
        self.capture = None;
    }
    pub fn active(&self) -> bool {
        self.capture.is_some()
    }

    pub fn begin(
        &mut self,
        (source, scale): (&RgbaImage, f64),
        (axis, forward): (Axis, bool),
        (now, animate): (Duration, bool),
    ) {
        let rapid = self
            .last
            .replace(now)
            .is_some_and(|prior| now.saturating_sub(prior) < Duration::from_millis(110));
        self.stop();
        if rapid || !animate || !scale.is_finite() || scale <= 0.0 {
            return;
        }
        let width = f64::from(source.width()) / scale;
        let height = f64::from(source.height()) / scale;
        if width < 1.0 || height < 1.0 {
            return;
        }
        let (sharp, soft) = Self::textures(source, (width, height), scale);
        let (length, duration) = match axis {
            Axis::Horizontal => (width, 0.40),
            Axis::Vertical => (height, 0.35),
        };
        self.capture = Some(Capture {
            sharp,
            soft,
            axis,
            forward,
            elapsed: 0.0,
            duration,
            band: length.min((length * 0.30).clamp(64.0, 168.0)) * scale,
            dimensions: source.dimensions(),
        });
    }

    fn textures(
        source: &RgbaImage,
        (width, height): (f64, f64),
        scale: f64,
    ) -> (RgbaImage, RgbaImage) {
        use crate::canvas::pixel_bound;
        let ratio = scale.min((262_144.0 / (width * height)).sqrt());
        let sharp = imageops::thumbnail(
            source,
            pixel_bound((width * ratio).ceil()),
            pixel_bound((height * ratio).ceil()),
        );
        let soft = imageops::thumbnail(
            &sharp,
            pixel_bound((width / 7.0).ceil()),
            pixel_bound((height / 7.0).ceil()),
        );
        // Expand the two immutable textures only once. The moving band then
        // samples contiguous rows, including when the pane exceeds 256K texels.
        let expand = |layer: RgbaImage| {
            if layer.dimensions() == source.dimensions() {
                return layer;
            }
            imageops::resize(
                &layer,
                source.width(),
                source.height(),
                imageops::FilterType::Triangle,
            )
        };
        (expand(sharp), expand(soft))
    }

    pub fn advance(&mut self, dt: f64) {
        if let Some(c) = &mut self.capture {
            c.elapsed += dt.max(0.0);
            if c.elapsed >= c.duration {
                self.stop();
            }
        }
    }

    fn paint_row(dst: &mut [u8], sharp: &[u8], soft: &[u8], columns: &[[u8; 2]]) {
        for (x, &pair) in columns.iter().enumerate() {
            let range = 4 * x..4 * x + 4;
            composite(
                &mut dst[range.clone()],
                &sharp[range.clone()],
                &soft[range],
                pair,
            );
        }
    }

    fn weights(c: &Capture) -> impl Fn(u32) -> [u8; 2] + '_ {
        let (w, h) = c.dimensions;
        let length = f64::from(if c.axis == Axis::Vertical { h } else { w });
        let head =
            spline(progress(c.elapsed, c.duration), (0.4, 0.0), (0.2, 1.0)) * (length + c.band);
        move |index: u32| {
            let pos = f64::from(index) + 0.5;
            let pos = if c.forward { pos } else { length - pos };
            let f = 1.0 - (head - pos) / c.band;
            [
                crate::render::byte(255.0 * (f / 0.46).clamp(0.0, 1.0)),
                crate::render::byte(255.0 * ((f - 0.40) / 0.58).clamp(0.0, 1.0)),
            ]
        }
    }

    pub fn paint(&mut self, target: &mut RgbaImage) {
        let Some(c) = &self.capture else { return };
        if target.dimensions() != c.dimensions {
            self.stop();
            return;
        }
        let (w, h) = c.dimensions;
        let weights = Self::weights(c);
        let columns = if c.axis == Axis::Horizontal {
            (0..w).map(&weights).collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let stride = w as usize * 4;
        let rows = target
            .as_mut()
            .chunks_exact_mut(stride)
            .zip(c.sharp.as_raw().chunks_exact(stride))
            .zip(c.soft.as_raw().chunks_exact(stride));
        for (y, ((dst, sharp), soft)) in (0..h).zip(rows) {
            if columns.is_empty() {
                match weights(y) {
                    [0, 0] => {}
                    [_, 255] => dst.copy_from_slice(sharp),
                    pair => composite(dst, sharp, soft, pair),
                }
            } else {
                Self::paint_row(dst, sharp, soft, &columns);
            }
        }
    }
}

fn composite(dst: &mut [u8], sharp: &[u8], soft: &[u8], [blur, focus]: [u8; 2]) {
    let lerp = |a: u8, b: u8, t: u8| {
        let sum = u16::from(a) * u16::from(255 - t) + u16::from(b) * u16::from(t);
        ((sum + 127) / 255).to_le_bytes()[0]
    };
    for ((out, &hi), &lo) in dst.iter_mut().zip(sharp).zip(soft) {
        *out = lerp(lerp(*out, lo, blur), hi, focus);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rapid_selection_and_resize_discard_departing_content() {
        let src = RgbaImage::from_pixel(110, 80, image::Rgba([140, 140, 140, 255]));
        for axis in [Axis::Horizontal, Axis::Vertical] {
            let mut wave = Wave::default();
            wave.begin((&src, 1.0), (axis, true), (Duration::ZERO, true));
            let mut dst = RgbaImage::new(110, 80);
            wave.paint(&mut dst);
            assert_eq!(dst, src);
            wave.advance(0.15);
            wave.paint(&mut dst);
            wave.begin(
                (&src, 1.0),
                (axis, false),
                (Duration::from_millis(109), true),
            );
            assert!(!wave.active());
            wave.begin(
                (&src, 1.0),
                (axis, false),
                (Duration::from_millis(219), true),
            );
            assert!(wave.active());
            wave.paint(&mut RgbaImage::new(109, 80));
            assert!(!wave.active());
        }
    }
}
