//! Optical layers in the same paint order as `GlassMaterialClipHost` in `MainWindow.xaml`.
use crate::motion::mix;
use crate::render::byte;
use image::RgbaImage;
use std::sync::OnceLock;
use vnotch_core::glass::{
    CpuRimOpacities, GlassMapParams, RoundedRectQuery, compute_cpu_rim_opacities,
    generate_micro_grain_pbgra32, rounded_rect_edge_superellipse,
};
use vnotch_core::settings::LiquidGlassConfig;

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

fn blend(pixel: &mut [u8; 4], layer: [u8; 4]) {
    let keep = u16::from(255 - layer[3]);
    for (channel, ink) in pixel.iter_mut().zip(layer) {
        let base = (u16::from(*channel) * keep + 127) / 255;
        *channel = ink + base.to_le_bytes()[0];
    }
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
fn clip_backdrop(pixel: &mut [u8; 4], alpha: f64) {
    if alpha < 1.0 {
        for channel in pixel {
            *channel = byte(f64::from(*channel) * alpha);
        }
    }
}

fn grain_samples(tile: &[u32], row: usize, column: u32) -> (u32, u32) {
    let current = tile[row + (column % 256) as usize];
    let previous = tile[row + (column.wrapping_sub(1) % 256) as usize];
    (current, previous)
}

pub(super) fn apply(
    pixels: &mut RgbaImage,
    plan: &super::Plan,
    config: &LiquidGlassConfig,
    gpu: bool,
) {
    let (width, height) = plan.extent;
    let map = &plan.map;
    let tint = tint_opacity(config);
    let noise = (config.noise * 1.5).clamp(0.0, 1.0);
    let opacity = config.opacity.clamp(0.0, 1.0);
    let grain = (!gpu && noise > 0.005).then(grain_tile);
    let left = (f64::from(pixels.width()) - width) * 0.5;
    let scale = map.out_scale;
    let radius = (map.bottom_corner_radius * scale).min(width.min(height) * 0.5);
    let rim = Rim::new(map, (width, height), config, gpu);
    let band = 3.2 * scale + 0.5;
    for (row, line) in (0_u32..).zip(pixels.rows_mut()) {
        let y = f64::from(row) + 0.5;
        let base = brush(gradient(TINT, y / height), tint);
        let near_edge = y.min(height - y) <= band;
        let tile_row = ((row % 256) * 256) as usize;
        for (column, px) in (0_u32..).zip(line) {
            let x = f64::from(column) + 0.5 - left;
            let pixel = &mut px.0;
            clip_backdrop(pixel, opacity);
            if let Some(tile) = grain {
                apply_grain(pixel, grain_samples(tile, tile_row, column), left, noise);
            }
            blend(pixel, base);
            if near_edge || x.min(width - x) <= radius + band {
                let depth = depth_at(plan, config.power_factor, radius, (x, y));
                if depth >= -0.5 && depth <= band {
                    rim.apply(pixel, (x, y), depth);
                }
            }
        }
    }
}
