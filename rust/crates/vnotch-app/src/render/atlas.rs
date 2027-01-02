use super::byte;
use super::layers::{blend_rgb_ink, blur_shadow, glass_ink};
use crate::canvas::Target;
use crate::clock::{ACCENT, Clip};
use crate::text::Font;
use image::{GrayImage, Rgba};

pub(super) const ATLAS_SCALE: f64 = 4.0;
const ICON: f64 = 36.0;
const NOTES_ICON: u32 = 16;
const ICON_COUNT: u32 = NOTES_ICON + 1;

pub(crate) fn nav_icon(index: u32) -> u32 {
    if index == 6 { NOTES_ICON } else { index }
}

pub(super) const PLAY_ICON: u32 = 15;
pub(super) const LABEL: f64 = 132.0;
pub(super) const FULL_BRIGHT_ICON: f64 = 1.0 / 0.45;

pub(crate) struct MainAtlas {
    atlas: GrayImage,
    pub(crate) icon_alpha: GrayImage,
    pub(super) glyph_bounds: Vec<Clip>,
}

fn rasterize_notes_glyph(
    atlas: &mut GrayImage,
    icon_alpha: &mut GrayImage,
    height: u32,
) -> crate::Result<()> {
    let mut font = Font::new(384)?;
    let symbol = font.label(crate::notes_view::SYMBOL, crate::notes_view::SYMBOL_SIZE)?;
    let w = u32::try_from(symbol.width)?;
    let h = u32::try_from(
        symbol
            .alpha
            .len()
            .checked_div(symbol.width)
            .ok_or("missing notes glyph")?,
    )?;
    if w > height || h > height {
        return Err("invalid notes glyph dimensions".into());
    }
    for y in 0..h {
        for x in 0..w {
            let pixel = image::Luma([byte(f64::from(symbol.alpha[(y * w + x) as usize]) * 0.45)]);
            let at = (
                NOTES_ICON * height + (height - w) / 2 + x,
                (height - h) / 2 + y,
            );
            atlas.put_pixel(at.0, at.1, pixel);
            icon_alpha.put_pixel(at.0, at.1, pixel);
        }
    }

    Ok(())
}

impl MainAtlas {
    fn load() -> crate::Result<Self> {
        let rgba = image::load_from_memory(include_bytes!("../icons.png"))?.into_rgba8();
        let height =
            vnotch_core::platform::round_to_i32_ties_even(ICON * ATLAS_SCALE).cast_unsigned();
        let full_w = rgba.width() + height * 2;
        let mut atlas = GrayImage::new(full_w, rgba.height());
        let mut icon_alpha = GrayImage::new(full_w, height);
        let mut alpha_rows = icon_alpha.as_mut().chunks_exact_mut(full_w as usize);
        let pixels = rgba.as_raw().as_chunks::<4>().0;
        let rows = pixels.chunks_exact(rgba.width() as usize);
        for (src, dst) in rows.zip(atlas.as_mut().chunks_exact_mut(full_w as usize)) {
            for (pixel, out) in src.iter().zip(dst) {
                let product = u16::from(pixel[0]) * u16::from(pixel[3]);
                *out = u8::try_from((product + 127) / 255).unwrap_or(u8::MAX);
            }
            if let Some(alpha) = alpha_rows.next() {
                for (pixel, out) in src.iter().zip(alpha) {
                    *out = pixel[3];
                }
            }
        }
        drop(rgba);
        rasterize_play_glyph(&mut atlas, &mut icon_alpha, PLAY_ICON * height);
        rasterize_notes_glyph(&mut atlas, &mut icon_alpha, height)?;
        playback_shadow(&mut icon_alpha)?;
        let glyph_bounds = (0..ICON_COUNT)
            .map(Tile::icon)
            .chain((0..3).map(Tile::label))
            .map(|tile| tile.ink_bounds(&atlas))
            .collect();
        Ok(Self {
            atlas,
            icon_alpha,
            glyph_bounds,
        })
    }
}

static MAIN_ATLAS: std::sync::OnceLock<MainAtlas> = std::sync::OnceLock::new();
static NETWORK_HEADER_ATLAS: std::sync::OnceLock<GrayImage> = std::sync::OnceLock::new();
static UPDATE_ICON_SHAPE: std::sync::OnceLock<Vec<Vec<f64>>> = std::sync::OnceLock::new();

pub(crate) fn main_atlas() -> crate::Result<&'static MainAtlas> {
    if let Some(cached) = MAIN_ATLAS.get() {
        return Ok(cached);
    }
    let atlas = MainAtlas::load()?;
    Ok(MAIN_ATLAS.get_or_init(|| atlas))
}

pub(super) fn main_atlas_or_report() -> Option<&'static MainAtlas> {
    match main_atlas() {
        Ok(glyphs) => Some(glyphs),
        Err(error) => {
            crate::media::report(format_args!("Main atlas decode failed: {error}"));
            None
        }
    }
}

pub(crate) fn network_header_icons() -> crate::Result<&'static GrayImage> {
    if let Some(cached) = NETWORK_HEADER_ATLAS.get() {
        return Ok(cached);
    }
    let atlas = image::load_from_memory(include_bytes!("../network-header.png"))?.into_rgba8();
    let decoded = GrayImage::from_fn(atlas.width(), 80, |x, y| {
        image::Luma([atlas.get_pixel(x, y)[3]])
    });
    Ok(NETWORK_HEADER_ATLAS.get_or_init(|| decoded))
}

pub(super) fn update_icon_shape() -> crate::Result<&'static [Vec<f64>]> {
    if let Some(cached) = UPDATE_ICON_SHAPE.get() {
        return Ok(cached.as_slice());
    }
    let parsed: Vec<Vec<f64>> = serde_json::from_str(include_str!("../update-notification.json"))?;
    Ok(UPDATE_ICON_SHAPE.get_or_init(|| parsed).as_slice())
}

#[cfg(test)]
pub(crate) fn main_atlas_initialized() -> bool {
    MAIN_ATLAS.get().is_some()
}

#[cfg(test)]
pub(crate) fn network_header_initialized() -> bool {
    NETWORK_HEADER_ATLAS.get().is_some()
}

fn atlas_sum(atlas: &[u8], rows: [usize; 4], offsets: &[usize; 4]) -> u32 {
    let mut sum = 0;
    for start in rows {
        for &index in offsets {
            sum += u32::from(atlas[start + index]);
        }
    }
    sum
}

#[derive(Clone, Copy)]
pub(super) struct Tile {
    ink: [u8; 3],
    pub(super) source_x: f64,
    pub(super) source_y: f64,
    pub(super) width: f64,
    pub(super) height: f64,
    pub(super) axes: (f64, f64),
    pub(super) angle: f64,
    pub(super) shadowed: bool,
    pub(super) clip_x: Option<(f64, f64)>,
}

impl Tile {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Only nonnegative coordinates inside the embedded 4x atlas reach get_pixel"
    )]
    pub(super) fn paint_rotated(self, target: &mut Target<'_>, glyphs: &MainAtlas, glass: bool) {
        let (cx, cy) = target.origin;
        let (sx, sy) = self.axes;
        let trig = self.angle.sin_cos();
        let step = (1.0 / (target.scale * sx), 1.0 / (target.scale * sy));
        let limits = (
            (((self.source_x + self.width) * ATLAS_SCALE) as u32)
                .min(glyphs.atlas.width())
                .saturating_sub(1),
            (((self.source_y + self.height) * ATLAS_SCALE) as u32)
                .min(glyphs.atlas.height())
                .saturating_sub(1),
        );
        for row in target.clip.top..target.clip.bottom {
            let y = (f64::from(row) / target.scale - cy) / sy;
            for col in target.clip.left..target.clip.right {
                let x = (f64::from(col) / target.scale - cx) / sx;
                let sum = Tile::rotated_tile_sum((glyphs, self), (x, y, step), trig, limits);
                if sum > 0.0 {
                    let coverage = sum * target.opacity / (16.0 * 255.0);
                    let pixel = target.image.get_pixel_mut(col, row);
                    self.paint(pixel, coverage, glass.then_some((coverage, true)));
                }
            }
        }
    }

    pub(super) fn paint_aligned(
        self,
        target: &mut Target<'_>,
        (glyphs, glass): (&MainAtlas, bool),
        (samples, step): (&[[usize; 4]], f64),
    ) {
        let cy = target.origin.1;
        let columns = target.clip.left..target.clip.right;
        let stride = glyphs.atlas.width() as usize;
        let atlas = glyphs.atlas.as_raw();
        let use_alpha = (glass || self.shadowed) && self.source_y == 0.0;
        for row in target.clip.top..target.clip.bottom {
            let y = (f64::from(row) / target.scale - cy) / self.axes.1;
            let rows = atlas_samples(y, step, self.height, self.source_y).map(|r| r * stride);
            for (col, offsets) in columns.clone().zip(samples) {
                let sum = atlas_sum(atlas, rows, offsets);
                let alpha = if use_alpha {
                    atlas_sum(glyphs.icon_alpha.as_raw(), rows, offsets)
                } else {
                    sum
                };
                if alpha > 0 {
                    let coverage = f64::from(sum) * target.opacity / (16.0 * 255.0);
                    let blend = (glass || self.shadowed)
                        .then(|| (f64::from(alpha) * target.opacity / (16.0 * 255.0), glass));
                    self.paint(target.image.get_pixel_mut(col, row), coverage, blend);
                }
            }
        }
    }

    pub(super) fn paint_shimmer(
        self,
        target: &mut Target<'_>,
        (glyphs, glass): (&MainAtlas, bool),
        (samples, step, phase): (&[[usize; 4]], f64, f64),
    ) {
        let (cx, cy) = target.origin;
        let columns = target.clip.left..target.clip.right;
        let stride = glyphs.atlas.width() as usize;
        let atlas = glyphs.atlas.as_raw();
        let sweep = -0.3 + phase * 1.6;
        let left_x = cx - self.width * 0.5;
        for row in target.clip.top..target.clip.bottom {
            let y = f64::from(row) / target.scale - cy;
            let rows = atlas_samples(y, step, self.height, self.source_y).map(|r| r * stride);
            for (col, offsets) in columns.clone().zip(samples) {
                let sum = atlas_sum(atlas, rows, offsets);
                if sum == 0 {
                    continue;
                }
                let u = (f64::from(col) / target.scale - left_x) / self.width;
                let gain = Tile::shimmer_gain(u, sweep);
                let coverage = f64::from(sum) * target.opacity * gain / (16.0 * 255.0);
                let glass_alpha = glass.then_some((coverage, true));
                self.paint(target.image.get_pixel_mut(col, row), coverage, glass_alpha);
            }
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Only nonnegative coordinates inside the embedded 4x atlas reach get_pixel"
    )]
    fn rotated_tile_sum(
        (glyphs, tile): (&MainAtlas, Tile),
        (x, y, step): (f64, f64, (f64, f64)),
        (sin, cos): (f64, f64),
        (max_x, max_y): (u32, u32),
    ) -> f64 {
        let (half_w, half_h) = (tile.width / 2.0, tile.height / 2.0);
        let mut sum = 0.0;
        for sy in [0.125, 0.375, 0.625, 0.875] {
            for sx in [0.125, 0.375, 0.625, 0.875] {
                let (dx, dy) = (x + sx * step.0, y + sy * step.1);
                let (u, v) = (cos * dx + sin * dy + half_w, cos * dy - sin * dx + half_h);
                if (0.0..tile.width).contains(&u) && (0.0..tile.height).contains(&v) {
                    let ax = (((tile.source_x + u) * ATLAS_SCALE) as u32).min(max_x);
                    let ay = (((tile.source_y + v) * ATLAS_SCALE) as u32).min(max_y);
                    sum += f64::from(glyphs.atlas.get_pixel(ax, ay)[0]);
                }
            }
        }
        sum
    }

    fn shimmer_gain(u: f64, sweep: f64) -> f64 {
        let dist = ((u - sweep) / 0.24).abs();
        let band = if dist < 1.0 {
            0.5 + 0.5 * (dist * std::f64::consts::PI).cos()
        } else {
            0.0
        };
        0.65 + 0.35 * band
    }

    fn paint(self, pixel: &mut Rgba<u8>, coverage: f64, alpha: Option<(f64, bool)>) {
        if let Some((a, write_alpha)) = alpha {
            if write_alpha {
                glass_ink(pixel, self.ink, coverage, a);
            } else {
                blend_rgb_ink(pixel, self.ink, coverage, a);
            }
        } else {
            for (channel, color) in self.ink.into_iter().enumerate() {
                pixel[channel] = pixel[channel].max(byte(f64::from(color) * coverage));
            }
        }
    }

    pub(super) fn transform(self, scale: f64, angle: f64) -> Self {
        Self {
            axes: crate::motion::liquid_axes(scale),
            angle,
            ..self
        }
    }

    pub(super) fn tinted(self, ink: [u8; 3]) -> Self {
        Self { ink, ..self }
    }

    pub(super) fn with_shadow(self, shadowed: bool) -> Self {
        Self { shadowed, ..self }
    }

    pub(super) fn clipped_x(self, min_x: f64, max_x: f64) -> Self {
        Self {
            clip_x: Some((min_x, max_x)),
            ..self
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Fixed atlas rectangles use integral, nonnegative texel coordinates"
    )]
    fn ink_bounds(self, atlas: &GrayImage) -> Clip {
        let mut bounds = Clip {
            left: atlas.width(),
            top: atlas.height(),
            ..Clip::default()
        };
        let x0 = (self.source_x * ATLAS_SCALE) as u32;
        let y0 = (self.source_y * ATLAS_SCALE) as u32;
        for y in y0..y0 + (self.height * ATLAS_SCALE) as u32 {
            for x in x0..x0 + (self.width * ATLAS_SCALE) as u32 {
                if atlas.get_pixel(x, y)[0] > 0 {
                    bounds.left = bounds.left.min(x);
                    bounds.top = bounds.top.min(y);
                    bounds.right = bounds.right.max(x + 1);
                    bounds.bottom = bounds.bottom.max(y + 1);
                }
            }
        }
        bounds
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Icon and label indices come from the fixed atlas grid"
    )]
    pub(super) fn bounds(self, glyphs: &[Clip]) -> Option<Clip> {
        if self.source_y == 0.0 {
            glyphs.get((self.source_x / ICON) as usize).copied()
        } else if self.source_y == ICON {
            glyphs
                .get(ICON_COUNT as usize + (self.source_x / LABEL) as usize)
                .copied()
        } else {
            None
        }
    }

    pub(super) fn month(month: u16, scale: f64) -> Self {
        Self {
            ink: [255; 3],
            source_x: f64::from(month - 1) * 42.0,
            source_y: 64.0,
            width: 42.0,
            height: 24.0,
            axes: crate::motion::liquid_axes(scale),
            angle: 0.0,
            shadowed: false,
            clip_x: None,
        }
    }

    pub(super) fn date(day: u16, scale: f64) -> Self {
        let index = day - 1;
        Self {
            ink: ACCENT,
            source_x: f64::from(index % 16) * 24.0,
            source_y: 88.0 + f64::from(index / 16) * 20.0,
            width: 24.0,
            height: 20.0,
            axes: crate::motion::liquid_axes(scale),
            angle: 0.0,
            shadowed: false,
            clip_x: None,
        }
    }

    pub(super) fn icon(index: u32) -> Self {
        Self {
            ink: [255; 3],
            source_x: f64::from(index) * ICON,
            source_y: 0.0,
            width: ICON,
            height: ICON,
            axes: (1.0, 1.0),
            angle: 0.0,
            shadowed: false,
            clip_x: None,
        }
    }

    pub(super) fn label(index: u32) -> Self {
        Self {
            ink: [255; 3],
            source_x: f64::from(index) * LABEL,
            source_y: ICON,
            width: LABEL,
            height: 28.0,
            axes: (1.0, 1.0),
            angle: 0.0,
            shadowed: false,
            clip_x: None,
        }
    }
}

fn push_cubic(
    points: &mut Vec<(f64, f64)>,
    p0: (f64, f64),
    (p1, p2): ((f64, f64), (f64, f64)),
    p3: (f64, f64),
) {
    for step in 1..=16_u32 {
        let t = f64::from(step) / 16.0;
        let u = 1.0 - t;
        let x =
            u * u * u * p0.0 + 3.0 * u * u * t * p1.0 + 3.0 * u * t * t * p2.0 + t * t * t * p3.0;
        let y =
            u * u * u * p0.1 + 3.0 * u * u * t * p1.1 + 3.0 * u * t * t * p2.1 + t * t * t * p3.1;
        points.push((x, y));
    }
}

#[allow(
    clippy::approx_constant,
    reason = "Exact SVG cubic control point from MediaPlaybackView.xaml PlayButtonSvgIcon"
)]
fn play_glyph_raw_points() -> Vec<(f64, f64)> {
    let mut raw = vec![(9.629, 44.68)];
    let curves = [
        (
            (9.629, 44.68),
            ((8.475, 45.84), (6.734, 46.19)),
            (5.222, 45.565),
        ),
        (
            (5.222, 45.565),
            ((3.709, 44.942), (2.722, 43.465)),
            (2.722, 41.83),
        ),
        (
            (2.722, 4.043),
            ((2.722, 2.406), (3.709, 0.931)),
            (5.222, 0.307),
        ),
        (
            (5.222, 0.307),
            ((6.735, -0.318), (8.475, 0.032)),
            (9.629, 1.192),
        ),
        (
            (27.491, 19.143),
            ((29.579, 21.241), (29.579, 24.631)),
            (27.491, 26.728),
        ),
    ];
    for (idx, (p0, ctrl, p3)) in curves.into_iter().enumerate() {
        if matches!(idx, 2 | 4) {
            raw.push(p0);
        }
        push_cubic(&mut raw, p0, ctrl, p3);
    }
    raw
}

fn play_glyph_polygon() -> Vec<(f64, f64)> {
    let raw = play_glyph_raw_points();
    let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
    for &(x, y) in &raw {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let (w, h) = ((max_x - min_x).max(1e-6), (max_y - min_y).max(1e-6));
    let (target_w, target_h) = (12.8 * ATLAS_SCALE, 12.8 * (45.975 / 46.0) * ATLAS_SCALE);
    let center = 17.875 * ATLAS_SCALE;
    raw.into_iter()
        .map(|(x, y)| {
            (
                center + ((x - min_x) / w - 0.5) * target_w,
                center + ((y - min_y) / h - 0.5) * target_h,
            )
        })
        .collect()
}

fn play_glyph_crossings(poly: &[(f64, f64)], py: f64, crossings: &mut Vec<f64>) {
    crossings.clear();
    let mut j = poly.len().saturating_sub(1);
    for i in 0..poly.len() {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        if (yi > py) != (yj > py) {
            crossings.push((xj - xi) * (py - yi) / (yj - yi) + xi);
        }
        j = i;
    }
    crossings.sort_unstable_by(f64::total_cmp);
}

fn rasterize_play_glyph(atlas: &mut GrayImage, icon_alpha: &mut GrayImage, origin_x: u32) {
    const SPAN: std::ops::Range<u32> = 42..102;
    let poly = play_glyph_polygon();
    let samples = [0.125, 0.375, 0.625, 0.875];
    let mut crossings = Vec::new();
    for y in SPAN {
        let mut coverage = [0_u8; (SPAN.end - SPAN.start) as usize];
        for sy in samples {
            play_glyph_crossings(&poly, f64::from(y) + sy, &mut crossings);
            for &[left, right] in crossings.as_chunks::<2>().0 {
                for (x, hits) in SPAN.zip(&mut coverage) {
                    for sx in samples {
                        *hits += u8::from((left..right).contains(&(f64::from(x) + sx)));
                    }
                }
            }
        }
        for (x, hits) in SPAN.zip(coverage) {
            if hits > 0 {
                let cov = byte(f64::from(hits) * 255.0 / 16.0);
                atlas.put_pixel(origin_x + x, y, image::Luma([cov]));
                icon_alpha.put_pixel(origin_x + x, y, image::Luma([cov]));
            }
        }
    }
}

fn playback_shadow_region(alpha: &mut GrayImage, origin: u32, width: u32) -> crate::Result<()> {
    let side = alpha.height();
    let mut shadow = Vec::with_capacity(usize::try_from(side * width)?);
    for y in 0..side {
        for x in origin..origin + width {
            shadow.push(alpha.get_pixel(x, y)[0]);
        }
    }
    blur_shadow(
        &mut shadow,
        &mut Vec::new(),
        (width, side),
        6.0 * ATLAS_SCALE,
    )?;
    let depth = vnotch_core::platform::round_to_i32_ties_even(1.2 * ATLAS_SCALE).cast_unsigned();
    for y in depth..side {
        for x in 0..width {
            let mask = f64::from(shadow[((y - depth) * width + x) as usize]);
            let value = &mut alpha.get_pixel_mut(origin + x, y)[0];
            *value = byte(f64::from(*value) + f64::from(255 - *value) * mask * (0.55 / 255.0));
        }
    }
    Ok(())
}

fn playback_shadow(alpha: &mut GrayImage) -> crate::Result<()> {
    let side = alpha.height();
    playback_shadow_region(alpha, 8 * side, 3 * side)?;
    playback_shadow_region(alpha, PLAY_ICON * side, side)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Atlas coordinates are bounded by the resources embedded at compile time"
)]
pub(super) fn atlas_samples(coord: f64, step: f64, size: f64, source: f64) -> [usize; 4] {
    let max_idx = ((source + size) * ATLAS_SCALE) as usize;
    let limit = max_idx.saturating_sub(1);
    [0.125, 0.375, 0.625, 0.875].map(|fraction| {
        let offset = coord + fraction * step + size / 2.0;
        if (0.0..size).contains(&offset) && max_idx > 0 {
            (((source + offset) * ATLAS_SCALE) as usize).min(limit)
        } else {
            0
        }
    })
}
