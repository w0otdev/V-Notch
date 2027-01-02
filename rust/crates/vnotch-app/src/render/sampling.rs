use super::byte;
use crate::canvas::Target;
use image::{Rgba, RgbaImage};

pub(super) type ArtworkColumn = (f64, Option<ArtworkSample>);

#[derive(Clone, Copy)]
pub(super) struct ArtworkSample {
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
    pub(super) fn new(unit: f64, size: u32) -> Option<Self> {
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

    pub(super) fn clamped(unit: f64, size: u32) -> Option<Self> {
        Self::new(unit.clamp(0.0, 1.0), size)
    }
}

pub(super) struct ArtworkRow<'a> {
    top: &'a [[u8; 4]],
    bottom: &'a [[u8; 4]],
    weight: f32,
    upper: f32,
}

impl<'a> ArtworkRow<'a> {
    pub(super) fn paint_cover(
        &self,
        (target, samples): (&mut Target<'_>, &[ArtworkColumn]),
        (sx, width, radius): (f64, f64, f64),
        (row, y2, img_y): (u32, f64, f64),
    ) {
        let cx = target.origin.0;
        let columns = target.clip.left..target.clip.right;
        let interior_clip = (0.5 + radius * target.scale).clamp(0.0, 1.0);
        for (col, &(x2, sample)) in columns.zip(samples) {
            let Some(sample) = sample else { continue };
            let dx_abs = (((f64::from(col) + 0.5) / target.scale - cx) / sx).abs();
            let img_x = (0.5 + (width * 0.5 - dx_abs) * sx * target.scale).clamp(0.0, 1.0);
            let r2 = x2 + y2;
            let clip = if r2 == 0.0 {
                interior_clip
            } else {
                (0.5 + (radius - r2.sqrt()) * target.scale).clamp(0.0, 1.0)
            };
            blend_artwork(
                target.image.get_pixel_mut(col, row),
                self.sample(sample),
                clip.min(img_x).min(img_y) * target.opacity,
            );
        }
    }

    pub(super) fn new(image: &'a RgbaImage, v: f64) -> Option<Self> {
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

    pub(super) fn clamped(image: &'a RgbaImage, v: f64) -> Option<Self> {
        Self::new(image, v.clamp(0.0, 1.0))
    }

    #[inline]
    pub(super) fn sample(&self, x: ArtworkSample) -> Rgba<u8> {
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
pub(super) fn blend_artwork(pixel: &mut Rgba<u8>, color: Rgba<u8>, opacity: f64) {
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
