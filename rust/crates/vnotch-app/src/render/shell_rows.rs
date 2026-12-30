use super::layers::composite;
use super::shadow::{ShadowRow, distance, ear_width, hover_glow, radial_glow};
use super::{WIDTH, byte};
use crate::motion::Frame;
use image::Rgba;

pub(super) fn plain_shell_paired(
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

pub(super) struct ShellRow<'a> {
    frame: &'a Frame,
    y: f64,
    scale: f64,
    shadow: Option<ShadowRow>,
    ear: f64,
    back_ear: f64,
    island_t: f64,
}

impl<'a> ShellRow<'a> {
    pub(super) fn new(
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

    #[allow(
        clippy::cast_precision_loss,
        reason = "Offsets are bounded by the surface width"
    )]
    pub(super) fn symmetric(&self, line: &mut [[u8; 4]]) {
        let center = line.len() / 2;
        let (coverage, base_alpha, _) = self.sample(0.0);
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

    pub(super) fn tinted(
        &self,
        line: &mut [[u8; 4]],
        start: u32,
        (fill, border): ([u8; 3], Option<[u8; 3]>),
    ) {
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

#[allow(
    clippy::cast_precision_loss,
    reason = "Offsets are bounded by the surface width"
)]
pub(super) fn opaque_band(pixels: &mut [[u8; 4]], frame: &Frame, scale: f64, y: f64) {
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

pub(super) fn apply_opaque_glow(pixel: &mut [u8; 4], glow: f64) {
    if pixel[0] == pixel[1] && pixel[1] == pixel[2] {
        let base = f64::from(pixel[0]);
        let gray = byte(base + (1.0 - base / 255.0) * glow);
        *pixel = [gray, gray, gray, 255];
    } else {
        composite(image::Pixel::from_slice_mut(pixel), 1.0, 1.0, glow);
    }
}
