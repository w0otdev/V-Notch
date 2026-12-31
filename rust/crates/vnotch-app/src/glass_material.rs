//! Optical layers in the same paint order as `GlassMaterialClipHost` in `MainWindow.xaml`.
use crate::canvas::{Color, DARK_INK};
use crate::motion::mix;
use crate::render::byte;
use image::RgbaImage;
use std::sync::OnceLock;
use vnotch_core::glass::{
    CpuRimOpacities, GlassMapParams, RoundedRectQuery, compute_cpu_rim_opacities,
    generate_micro_grain_pbgra32, rounded_rect_edge_superellipse,
};
use vnotch_core::imaging::palette::{get_contrast_ratio, get_relative_luminance};
use vnotch_core::settings::LiquidGlassConfig;

pub(super) struct LightRange {
    mean: f64,
    darkest: Color,
    brightest: Color,
}

impl LightRange {
    pub(super) fn sample(image: &RgbaImage) -> Self {
        let (width, height) = image.dimensions();
        let mut darkest = [255; 3];
        let mut brightest = [0; 3];
        let mut low = 1.0;
        let mut high = 0.0;
        let mut sum = 0.0;
        let mut count = 0_u32;
        let dx = (width / 32).max(1) as usize;
        let dy = (height / 12).max(1) as usize;
        for y in (height / 8..height - height / 8).step_by(dy) {
            for x in (width / 16..width - width / 16).step_by(dx) {
                let [r, g, b, a] = image.get_pixel(x, y).0;
                let over_black = [r, g, b];
                let over_white = over_black.map(|v| v.saturating_add(255 - a));
                let min = get_relative_luminance(over_black);
                let max = get_relative_luminance(over_white);
                if min < low {
                    low = min;
                    darkest = over_black;
                }
                if max > high {
                    high = max;
                    brightest = over_white;
                }
                sum += f64::midpoint(min, max);
                count += 1;
            }
        }
        Self {
            mean: sum / f64::from(count.max(1)),
            darkest,
            brightest,
        }
    }

    pub(super) fn dark_ink(&self, previous: bool) -> bool {
        self.mean > if previous { 0.18 } else { 0.28 }
    }

    pub(super) fn overlay(&self, ink: Color, glow: u8) -> [u8; 4] {
        let lighten = ink == DARK_INK;
        let [r, g, b] = if lighten {
            self.darkest
        } else {
            self.brightest
        };
        let layer = |alpha| {
            let gray = if lighten { alpha } else { 0 };
            [gray, gray, gray, alpha]
        };
        let readable = |alpha| {
            let mut pixel = [r, g, b, 255];
            blend(&mut pixel, layer(alpha));
            if !lighten && glow > 0 {
                blend(&mut pixel, [glow; 4]);
            }
            get_contrast_ratio(ink, [pixel[0], pixel[1], pixel[2]]) >= 4.5
        };
        if readable(0) {
            return [0; 4];
        }
        let (mut low, mut high) = (1_u8, 255_u8);
        while low < high {
            let mid = u8::midpoint(low, high);
            if readable(mid) {
                high = mid;
            } else {
                low = mid + 1;
            }
        }
        layer(high)
    }
}

type Stop = (f64, u32);

const TINT: &[Stop] = &[(0.0, 0x0cff_ffff), (0.5, 0x06ff_ffff), (1.0, 0x160a_0e14)];
const DEPTH: &[Stop] = &[
    (0.0, 0),
    (0.42, 0x0800_0000),
    (0.78, 0xb800_0000),
    (1.0, 0x5400_0000),
];
const COOL: &[Stop] = &[
    (0.0, 0xe57d_92ff),
    (0.26, 0x8871_c8ff),
    (0.58, 0x247b_dfff),
    (1.0, 0x007b_dfff),
];
const WARM: &[Stop] = &[
    (0.0, 0xe5ff_d27a),
    (0.3, 0x7cff_ab5c),
    (0.64, 0x18ff_9348),
    (1.0, 0x00ff_9348),
];
const RIM: &[Stop] = &[
    (0.0, 0xffff_ffff),
    (0.16, 0xb8e9_f7ff),
    (0.38, 0x30ff_ffff),
    (0.57, 0x1800_0000),
    (0.76, 0xa600_0000),
    (0.91, 0x48ff_ffff),
    (1.0, 0xd8ff_ffff),
];
const SPECULAR: &[Stop] = &[
    (0.0, 0xffff_ffff),
    (0.13, 0xffff_ffff),
    (0.34, 0x8cff_ffff),
    (0.68, 0x10ff_ffff),
    (1.0, 0x00ff_ffff),
];
const FRESNEL: &[Stop] = &[
    (0.0, 0xffff_ffff),
    (0.18, 0xe8d2_e6f4),
    (0.48, 0x687e_9ab4),
    (0.78, 0x0e7e_9ab4),
    (1.0, 0x007e_9ab4),
];
const INNER: &[Stop] = &[
    (0.0, 0xffff_ffff),
    (0.2, 0x88a0_b8cc),
    (0.48, 0x107e_9ab4),
    (0.74, 0x7000_0000),
    (1.0, 0xa8d2_e6f4),
];

fn gradient(stops: &[Stop], position: f64) -> [f64; 4] {
    let i = stops
        .partition_point(|&(t, _)| t < position)
        .clamp(1, stops.len() - 1);
    let (a, from) = stops[i - 1];
    let (b, to) = stops[i];
    let progress = ((position - a) / (b - a)).clamp(0.0, 1.0);
    let from = from.to_be_bytes();
    let to = to.to_be_bytes();
    std::array::from_fn(|index| mix(f64::from(from[index]), f64::from(to[index]), progress))
}

// The gradient brush is rasterized into Pbgra32 before the layer's opacity
// is applied. Quantize once per scanline for the vertical glass tint.
fn brush(color: [f64; 4], opacity: f64) -> [u8; 4] {
    let [alpha, r, g, b] = color;
    let alpha = f64::from(byte(alpha));
    let premultiply = |channel| byte(f64::from(byte(channel * alpha / 255.0)) * opacity);
    [
        premultiply(r),
        premultiply(g),
        premultiply(b),
        byte(alpha * opacity),
    ]
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Exact (n + 127) / 255 for all n in 0..=65025 fits in u8"
)]
fn div255_round(n: u16) -> u8 {
    let t = u32::from(n) + 128;
    ((t + (t >> 8)) >> 8) as u8
}

#[inline]
pub(super) fn blend(pixel: &mut [u8; 4], layer: [u8; 4]) {
    let keep = u16::from(255 - layer[3]);
    pixel[0] = layer[0] + div255_round(u16::from(pixel[0]) * keep);
    pixel[1] = layer[1] + div255_round(u16::from(pixel[1]) * keep);
    pixel[2] = layer[2] + div255_round(u16::from(pixel[2]) * keep);
    pixel[3] = layer[3] + div255_round(u16::from(pixel[3]) * keep);
}

fn grain_tile() -> &'static [u32] {
    static TILE: OnceLock<Vec<u32>> = OnceLock::new();
    TILE.get_or_init(|| {
        let mut pixels = vec![0; 256 * 256];
        generate_micro_grain_pbgra32(&mut pixels, 1337);
        pixels
    })
}

struct Rim {
    levels: CpuRimOpacities,
    outer: f64,
    gpu: bool,
    width: f64,
    height: f64,
    scale: f64,
}

impl Rim {
    fn diagonal(&self, (x, y): (f64, f64), sx: f64, sy: f64) -> f64 {
        let dx = self.width * (1.0 - 2.0 * sx);
        let dy = self.height * (1.0 - 2.0 * sy);
        ((x - sx * self.width) * dx + (y - sy * self.height) * dy) / (dx * dx + dy * dy)
    }

    fn apply(&self, pixel: &mut [u8; 4], point: (f64, f64), depth: f64) {
        let (x, y) = point;
        let diagonal = |sx, sy| self.diagonal(point, sx, sy);
        let (u, v) = (x / self.width, y / self.height);
        let radial = |cx: f64, cy: f64, rx: f64, ry: f64| ((u - cx) / rx).hypot((v - cy) / ry);
        let coverage = |thickness: f64| (0.5 + thickness * self.scale - depth).clamp(0.0, 1.0);
        let mut stroke = |stops: &[Stop], position: f64, opacity: f64| {
            if opacity > 0.0 {
                blend(pixel, brush(gradient(stops, position), opacity));
            }
        };
        let levels = &self.levels;
        if !self.gpu {
            stroke(DEPTH, diagonal(0.0, 0.0), levels.depth_rim * coverage(1.2));
            let cool = radial(0.14, 0.72, 0.68, 0.82);
            let warm = radial(0.9, 0.2, 0.58, 0.76);
            stroke(COOL, cool, levels.cool_rim * coverage(1.8));
            stroke(WARM, warm, levels.warm_rim * coverage(1.65));
            let fresnel = radial(0.5, 0.5, 0.82, 0.88);
            stroke(FRESNEL, fresnel, levels.fresnel_bloom * coverage(3.2));
            stroke(FRESNEL, fresnel, levels.fresnel * coverage(1.15));
            let inner = levels.inner_fresnel * (coverage(1.95) - coverage(1.15));
            stroke(INNER, diagonal(0.14, 0.08), inner);
        }
        stroke(RIM, diagonal(0.04, 0.0), self.outer * coverage(0.75));
        if !self.gpu && levels.specular > 0.0 {
            let spot = radial(0.18, 0.02, 0.38, 0.62);
            stroke(SPECULAR, spot, levels.specular * coverage(1.15));
        }
    }
}

fn apply_grain(pixel: &mut [u8; 4], samples: (u32, u32), shift: f64, noise: f64) {
    // Filter in premultiplied space, including across the horizontal tile boundary.
    let [a, gray, _, _] = samples.0.to_be_bytes();
    let [adjacent_a, adjacent_gray, _, _] = samples.1.to_be_bytes();
    let alpha = mix(f64::from(a), f64::from(adjacent_a), shift) * noise / 255.0;
    let ink = mix(f64::from(gray), f64::from(adjacent_gray), shift) * noise;
    for channel in &mut pixel[..3] {
        *channel = byte(f64::from(*channel) * (1.0 - alpha) + ink);
    }
    pixel[3] = byte(mix(f64::from(pixel[3]), 255.0, alpha));
}

fn depth_at(plan: &super::Plan, power: f64, radius: f64, (x, y): (f64, f64)) -> f64 {
    let (width, height) = plan.extent;
    let map = &plan.map;
    let scale = map.out_scale;
    rounded_rect_edge_superellipse(
        RoundedRectQuery {
            px: x - width / 2.0,
            py: y - height / 2.0,
            bx: width / 2.0,
            by: height / 2.0,
            top_radius: (map.top_corner_radius * scale).min(radius),
            bottom_radius: radius,
        },
        power,
    )
    .inside
}

impl Rim {
    fn new(
        map: &GlassMapParams,
        (width, height): (f64, f64),
        config: &LiquidGlassConfig,
        gpu: bool,
    ) -> Self {
        Self {
            levels: compute_cpu_rim_opacities(
                config.edge_highlight,
                config.specular,
                config.fresnel,
                config.chromatic_aberration,
            ),
            outer: (config.edge_highlight * 0.50).clamp(0.0, 0.65),
            gpu,
            width,
            height,
            scale: map.out_scale,
        }
    }
}

fn tint_opacity(config: &LiquidGlassConfig) -> f64 {
    if config.variant == 1 {
        0.16
    } else {
        (0.42 + config.blur_amount * 0.42 - config.brightness * 0.85).clamp(0.14, 0.96)
    }
}

// The host clips the backdrop to its layout slot before the shared contour.
fn build_clip_lut(alpha: f64) -> Option<[u8; 256]> {
    (alpha < 1.0).then(|| {
        std::array::from_fn(|value| {
            let v = u8::try_from(value).unwrap_or(255);
            byte(f64::from(v) * alpha)
        })
    })
}

#[inline]
fn clip_backdrop_lut(pixel: &mut [u8; 4], lut: Option<&[u8; 256]>) {
    if let Some(table) = lut {
        pixel[0] = table[usize::from(pixel[0])];
        pixel[1] = table[usize::from(pixel[1])];
        pixel[2] = table[usize::from(pixel[2])];
        pixel[3] = table[usize::from(pixel[3])];
    }
}

fn grain_samples(tile: &[u32], row: usize, column: u32) -> (u32, u32) {
    let current = tile[row + (column % 256) as usize];
    let previous = tile[row + (column.wrapping_sub(1) % 256) as usize];
    (current, previous)
}

#[inline]
fn apply_edge_pixel(
    pixel: &mut [u8; 4],
    (x, y): (f64, f64),
    (plan, config, radius, band): (&super::Plan, &LiquidGlassConfig, f64, f64),
    rim: &Rim,
) {
    let depth = depth_at(plan, config.power_factor, radius, (x, y));
    if depth >= -0.5 && depth <= band {
        rim.apply(pixel, (x, y), depth);
    }
}

#[inline]
fn blend_swar_pixel(px: [u8; 4], base_rb: u32, base_ga: u32, keep: u32) -> [u8; 4] {
    let packed = u32::from_le_bytes(px);
    let rb = packed & 0x00FF_00FF;
    let ga = (packed >> 8) & 0x00FF_00FF;
    let t_rb = rb * keep + 0x0080_0080;
    let t_ga = ga * keep + 0x0080_0080;
    let out_rb = (((t_rb + ((t_rb >> 8) & 0x00FF_00FF)) >> 8) & 0x00FF_00FF) + base_rb;
    let out_ga = ((((t_ga + ((t_ga >> 8) & 0x00FF_00FF)) >> 8) & 0x00FF_00FF) + base_ga) << 8;
    (out_rb | out_ga).to_le_bytes()
}

pub(super) fn apply_interior_span(
    line: &mut [[u8; 4]],
    base: [u8; 4],
    clip_lut: Option<&[u8; 256]>,
) {
    let keep = u32::from(255 - base[3]);
    let base_rb = u32::from(base[0]) | (u32::from(base[2]) << 16);
    let base_ga = u32::from(base[1]) | (u32::from(base[3]) << 16);
    if let Some(table) = clip_lut {
        for px in line {
            let clipped = [
                table[usize::from(px[0])],
                table[usize::from(px[1])],
                table[usize::from(px[2])],
                table[usize::from(px[3])],
            ];
            *px = blend_swar_pixel(clipped, base_rb, base_ga, keep);
        }
    } else {
        for px in line {
            *px = blend_swar_pixel(*px, base_rb, base_ga, keep);
        }
    }
}

pub(super) struct RowMaterial<'a> {
    plan: &'a super::Plan,
    config: &'a LiquidGlassConfig,
    clip_lut: Option<[u8; 256]>,
    grain: Option<&'static [u32]>,
    noise: f64,
    tint: f64,
    width: f64,
    height: f64,
    pw: u32,
    left: f64,
    radius: f64,
    top_r: f64,
    rim: Rim,
    band: f64,
}

impl<'a> RowMaterial<'a> {
    pub(super) fn new(
        pw: u32,
        plan: &'a super::Plan,
        config: &'a LiquidGlassConfig,
        gpu: bool,
    ) -> Self {
        let (width, height) = plan.extent;
        let map = &plan.map;
        let (tint, opacity) = (tint_opacity(config), config.opacity.clamp(0.0, 1.0));
        let clip_lut = build_clip_lut(opacity);
        let noise = (config.noise * 1.5).clamp(0.0, 1.0);
        let grain = (!gpu && noise > 0.005).then(grain_tile);
        let scale = map.out_scale;
        let left = (f64::from(pw) - width) * 0.5;
        let radius = (map.bottom_corner_radius * scale).min(width.min(height) * 0.5);
        let top_r = (map.top_corner_radius * scale).min(radius);
        let rim = Rim::new(map, (width, height), config, gpu);
        let band = if gpu {
            0.75 * scale + 0.5
        } else {
            3.2 * scale + 0.5
        };
        Self {
            plan,
            config,
            clip_lut,
            grain,
            noise,
            tint,
            width,
            height,
            pw,
            left,
            radius,
            top_r,
            rim,
            band,
        }
    }

    fn apply_edge_col(
        &self,
        pixel: &mut [u8; 4],
        (col, tile_row, y): (u32, usize, f64),
        (base, near_edge, x_limit): ([u8; 4], bool, f64),
    ) {
        let x = f64::from(col) + 0.5 - self.left;
        clip_backdrop_lut(pixel, self.clip_lut.as_ref());
        if let Some(tile) = self.grain {
            apply_grain(
                pixel,
                grain_samples(tile, tile_row, col),
                self.left,
                self.noise,
            );
        }
        blend(pixel, base);
        if near_edge || x.min(self.width - x) <= x_limit {
            apply_edge_pixel(
                pixel,
                (x, y),
                (self.plan, self.config, self.radius, self.band),
                &self.rim,
            );
        }
    }

    pub(super) fn apply_row(&self, row: u32, line: &mut [[u8; 4]]) {
        let stride = line.len();
        let y = f64::from(row) + 0.5;
        let base = brush(gradient(TINT, y / self.height), self.tint);
        let near_edge = y.min(self.height - y) <= self.band;
        let x_limit = if y < self.top_r + self.band || y > self.height - self.radius - self.band {
            self.radius + self.band
        } else {
            self.band
        };
        let (in_l, in_r) = if self.grain.is_some() || near_edge {
            (stride, stride)
        } else {
            let l = crate::canvas::pixel_bound((self.left + x_limit).ceil()).min(self.pw) as usize;
            let r = crate::canvas::pixel_bound((self.left + self.width - x_limit).floor())
                .clamp(u32::try_from(l).unwrap_or(self.pw), self.pw) as usize;
            (l.min(stride), r.min(stride))
        };
        let tile_row = ((row % 256) * 256) as usize;
        for col in (0..in_l).chain(in_r..stride) {
            self.apply_edge_col(
                &mut line[col],
                (u32::try_from(col).unwrap_or(0), tile_row, y),
                (base, near_edge, x_limit),
            );
        }
        apply_interior_span(&mut line[in_l..in_r], base, self.clip_lut.as_ref());
    }
}

pub(super) fn apply(
    pixels: &mut RgbaImage,
    plan: &super::Plan,
    config: &LiquidGlassConfig,
    gpu: bool,
) {
    let pw = pixels.width();
    let pass = RowMaterial::new(pw, plan, config, gpu);
    let stride = pw as usize;
    let (raw, _) = pixels.as_mut().as_chunks_mut::<4>();
    for (row, line) in (0_u32..).zip(raw.chunks_exact_mut(stride)) {
        pass.apply_row(row, line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swar_interior_span_and_clip_lut_match_scalar_bit_for_bit() {
        let bases = [
            brush(gradient(TINT, 0.0), 0.16),
            brush(gradient(TINT, 0.5), 0.42),
            brush(gradient(TINT, 1.0), 0.96),
        ];
        for opacity in [0.0, 0.37, 0.85, 1.0] {
            let lut = build_clip_lut(opacity);
            for base in bases {
                let mut swar_row: Vec<[u8; 4]> = (0_u32..256)
                    .map(|i| {
                        let a = u8::try_from(i).unwrap_or(255);
                        let r = a.min(u8::try_from((i * 7 + 13) % 256).unwrap_or(0));
                        let g = a.min(u8::try_from((i * 11 + 5) % 256).unwrap_or(0));
                        let b = a.min(u8::try_from((i * 19 + 3) % 256).unwrap_or(0));
                        [r, g, b, a]
                    })
                    .collect();
                let mut scalar_row = swar_row.clone();
                apply_interior_span(&mut swar_row, base, lut.as_ref());
                for px in &mut scalar_row {
                    if opacity < 1.0 {
                        for ch in px.iter_mut() {
                            *ch = byte(f64::from(*ch) * opacity);
                        }
                    }
                    blend(px, base);
                }
                assert_eq!(swar_row, scalar_row, "opacity={opacity} base={base:?}");
            }
        }
    }
}
