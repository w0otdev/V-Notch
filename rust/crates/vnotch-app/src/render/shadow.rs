use super::byte;
use super::layers::{composite, glass_ink};
use crate::clock::Clip;
use crate::motion::Frame;
use image::{Rgba, RgbaImage};

pub(super) fn distance(edge: f64, y: f64, frame: &Frame, island_t: f64) -> f64 {
    let height = frame.height;
    let radius = frame.radius;
    let vertical = (y - height * 0.5).abs() - height * 0.5;
    let r = if y > height * 0.5 {
        radius
    } else {
        radius * island_t
    };
    if let Some((sx, sy)) = frame.bounce_axes() {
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

pub(super) fn hover_glow(frame: &Frame, x: f64, y: f64) -> f64 {
    let dx = x / (frame.width * 0.9);
    let dy = y / (frame.height * 1.1);
    radial_glow(frame.glow, (dx * dx + dy * dy).sqrt())
}

pub(super) fn radial_glow(opacity: f64, r: f64) -> f64 {
    let stop = if r < 0.65 {
        40.0 - 32.0 * r / 0.65
    } else {
        8.0 * (1.0 - r).max(0.0) / 0.35
    };
    stop * opacity
}

pub(super) fn band_alpha(distance: f64) -> f64 {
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

#[allow(
    clippy::cast_sign_loss,
    clippy::cast_possible_truncation,
    reason = "The clamped distance maps to 0..1408"
)]
pub(super) fn shadow_alpha(edge: f64) -> f64 {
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

pub(super) struct ShadowRow {
    bands: [(f64, f64); 16],
    pub(super) full_opacity: f64,
    pub(super) radius: f64,
    straight: bool,
    pub(super) outer_edge: f64,
    count: usize,
}

pub(super) struct GlassShadow<'a> {
    pub(super) frame: &'a Frame,
    pub(super) island_t: f64,
    pub(super) power: f64,
    pub(super) scale: f64,
    pub(super) strength: f64,
    pub(super) normalization: f64,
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

    pub(super) fn composite_pixel(
        &self,
        pixel: &mut Rgba<u8>,
        shade: Option<&ShadowRow>,
        (x, y): (f64, f64),
    ) {
        use crate::motion::mix;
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
        let ink = pixel[3].max(pixel[0]).max(pixel[1]).max(pixel[2]);
        let face = mix(f64::from(ink), 255.0, glow / 255.0) / 255.0;
        let behind = if coverage < 1.0 {
            shade.as_ref().map_or(0.0, |band| self.opacity(band, x))
        } else {
            0.0
        };
        let opacity = face * coverage;
        composite(pixel, coverage, opacity + behind * (1.0 - opacity), glow);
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

    pub(super) fn opacity(&self, band: &ShadowRow, x: f64) -> f64 {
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
    pub(super) fn new(y: f64, frame: &Frame, island_t: f64) -> Self {
        Self::integrate(y - 3.5, (frame.height, frame.radius), island_t, true)
    }

    pub(super) fn glass(y: f64, frame: &Frame, island_t: f64, normalization: f64) -> Self {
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

    pub(super) fn opacity(&self, edge: f64) -> f64 {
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

pub(super) fn ear_width(y: f64) -> f64 {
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

pub(super) fn apply_shadow_mask(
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
