//! Optical layers in the same paint order as `GlassMaterialClipHost` in `MainWindow.xaml`.
use crate::motion::mix;
use crate::render::byte;
use image::RgbaImage;
use std::sync::OnceLock;
use vnotch_core::glass::{
    CpuRimOpacities, GlassMapParams, RoundedRectQuery, compute_cpu_rim_opacities,
    generate_micro_grain_pbgra32, rounded_rect_inside_superellipse,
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
fn blend(pixel: &mut [u8; 4], layer: [u8; 4]) {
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

struct Diagonal {
    ox: f64,
    oy: f64,
    dx: f64,
    dy: f64,
    denom: f64,
}

impl Diagonal {
    fn new((width, height): (f64, f64), (sx, sy): (f64, f64)) -> Self {
        let dx = width * (1.0 - 2.0 * sx);
        let dy = height * (1.0 - 2.0 * sy);
        Self {
            ox: sx * width,
            oy: sy * height,
            dx,
            dy,
            denom: dx * dx + dy * dy,
        }
    }

    #[inline]
    fn eval(&self, (x, y): (f64, f64)) -> f64 {
        ((x - self.ox) * self.dx + (y - self.oy) * self.dy) / self.denom
    }
}

#[inline]
fn stroke_rim(pixel: &mut [u8; 4], stops: &[Stop], opacity: f64, position: impl FnOnce() -> f64) {
    if opacity > 0.0 {
        blend(pixel, brush(gradient(stops, position()), opacity));
    }
}

struct Rim {
    levels: CpuRimOpacities,
    outer: f64,
    gpu: bool,
    width: f64,
    height: f64,
    scale: f64,
    depth_diag: Diagonal,
    inner_diag: Diagonal,
    outer_diag: Diagonal,
}

impl Rim {
    fn apply_cpu_under(
        &self,
        pixel: &mut [u8; 4],
        point: (f64, f64),
        (depth, cov_115): (f64, f64),
    ) {
        let (u, v) = (point.0 / self.width, point.1 / self.height);
        let radial = |cx: f64, cy: f64, rx: f64, ry: f64| ((u - cx) / rx).hypot((v - cy) / ry);
        let coverage = |thickness: f64| (0.5 + thickness * self.scale - depth).clamp(0.0, 1.0);
        let levels = &self.levels;
        stroke_rim(pixel, DEPTH, levels.depth_rim * coverage(1.2), || {
            self.depth_diag.eval(point)
        });
        stroke_rim(pixel, COOL, levels.cool_rim * coverage(1.8), || {
            radial(0.14, 0.72, 0.68, 0.82)
        });
        stroke_rim(pixel, WARM, levels.warm_rim * coverage(1.65), || {
            radial(0.9, 0.2, 0.58, 0.76)
        });
        let bloom = levels.fresnel_bloom * coverage(3.2);
        let fresnel_op = levels.fresnel * cov_115;
        if bloom > 0.0 || fresnel_op > 0.0 {
            let fresnel = radial(0.5, 0.5, 0.82, 0.88);
            stroke_rim(pixel, FRESNEL, bloom, || fresnel);
            stroke_rim(pixel, FRESNEL, fresnel_op, || fresnel);
        }
        let inner = levels.inner_fresnel * (coverage(1.95) - cov_115);
        stroke_rim(pixel, INNER, inner, || self.inner_diag.eval(point));
    }

    fn apply(&self, pixel: &mut [u8; 4], point: (f64, f64), depth: f64) {
        let coverage = |thickness: f64| (0.5 + thickness * self.scale - depth).clamp(0.0, 1.0);
        if self.gpu {
            stroke_rim(pixel, RIM, self.outer * coverage(0.75), || {
                self.outer_diag.eval(point)
            });
            return;
        }
        let cov_115 = coverage(1.15);
        self.apply_cpu_under(pixel, point, (depth, cov_115));
        stroke_rim(pixel, RIM, self.outer * coverage(0.75), || {
            self.outer_diag.eval(point)
        });
        if self.levels.specular > 0.0 {
            stroke_rim(pixel, SPECULAR, self.levels.specular * cov_115, || {
                let (u, v) = (point.0 / self.width, point.1 / self.height);
                ((u - 0.18) / 0.38).hypot((v - 0.02) / 0.62)
            });
        }
    }
}

#[inline]
fn apply_grain_values(pixel: &mut [u8; 4], alpha: f64, ink: f64) {
    let keep = 1.0 - alpha;
    for channel in &mut pixel[..3] {
        *channel = byte(f64::from(*channel) * keep + ink);
    }
    if pixel[3] != 255 {
        pixel[3] = byte(mix(f64::from(pixel[3]), 255.0, alpha));
    }
}

fn apply_grain(pixel: &mut [u8; 4], samples: (u32, u32), shift: f64, noise: f64) {
    // Filter in premultiplied space, including across the horizontal tile boundary.
    let (alpha, ink) = if shift == 0.0 {
        if (samples.0 >> 16) == 0 {
            return;
        }
        let [a, gray, _, _] = samples.0.to_be_bytes();
        (f64::from(a) * noise / 255.0, f64::from(gray) * noise)
    } else {
        if ((samples.0 | samples.1) >> 16) == 0 {
            return;
        }
        let [a, gray, _, _] = samples.0.to_be_bytes();
        let [adjacent_a, adjacent_gray, _, _] = samples.1.to_be_bytes();
        (
            mix(f64::from(a), f64::from(adjacent_a), shift) * noise / 255.0,
            mix(f64::from(gray), f64::from(adjacent_gray), shift) * noise,
        )
    };
    apply_grain_values(pixel, alpha, ink);
}

fn depth_at(plan: &super::Plan, power: f64, radius: f64, (x, y): (f64, f64)) -> f64 {
    let (width, height) = plan.extent;
    let map = &plan.map;
    let scale = map.out_scale;
    rounded_rect_inside_superellipse(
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
            depth_diag: Diagonal::new((width, height), (0.0, 0.0)),
            inner_diag: Diagonal::new((width, height), (0.14, 0.08)),
            outer_diag: Diagonal::new((width, height), (0.04, 0.0)),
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

fn apply_interior_span(line: &mut [[u8; 4]], base: [u8; 4], clip_lut: Option<&[u8; 256]>) {
    if clip_lut.is_none() && base == [0, 0, 0, 0] {
        return;
    }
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

fn build_row_grain_table(tile_row: &[u32], shift: f64, noise: f64) -> [(f64, f64, bool); 256] {
    std::array::from_fn(|col| {
        let cur = tile_row[col];
        if shift == 0.0 {
            if (cur >> 16) == 0 {
                return (0.0, 0.0, false);
            }
            let [a, gray, _, _] = cur.to_be_bytes();
            let alpha = f64::from(a) * noise / 255.0;
            let ink = f64::from(gray) * noise;
            return (alpha, ink, alpha != 0.0 || ink != 0.0);
        }
        let prev = tile_row[(col + 255) & 255];
        if ((cur | prev) >> 16) == 0 {
            return (0.0, 0.0, false);
        }
        let [a, gray, _, _] = cur.to_be_bytes();
        let [adjacent_a, adjacent_gray, _, _] = prev.to_be_bytes();
        let alpha = mix(f64::from(a), f64::from(adjacent_a), shift) * noise / 255.0;
        let ink = mix(f64::from(gray), f64::from(adjacent_gray), shift) * noise;
        (alpha, ink, alpha != 0.0 || ink != 0.0)
    })
}

fn apply_interior_grain_short(
    line: &mut [[u8; 4]],
    (row_slice, start_col): (&[u32], usize),
    (shift, noise, base): (f64, f64, [u8; 4]),
    clip_lut: Option<&[u8; 256]>,
) {
    let keep = u32::from(255 - base[3]);
    let base_rb = u32::from(base[0]) | (u32::from(base[2]) << 16);
    let base_ga = u32::from(base[1]) | (u32::from(base[3]) << 16);
    let mut col = start_col & 255;
    for px in line {
        clip_backdrop_lut(px, clip_lut);
        let cur = row_slice[col];
        if shift == 0.0 {
            if (cur >> 16) != 0 {
                apply_grain(px, (cur, 0), 0.0, noise);
            }
        } else {
            let prev = row_slice[(col + 255) & 255];
            if ((cur | prev) >> 16) != 0 {
                apply_grain(px, (cur, prev), shift, noise);
            }
        }
        *px = blend_swar_pixel(*px, base_rb, base_ga, keep);
        col = (col + 1) & 255;
    }
}

fn apply_interior_grain_span(
    line: &mut [[u8; 4]],
    (tile, tile_row, start_col): (&[u32], usize, usize),
    (shift, noise, base): (f64, f64, [u8; 4]),
    clip_lut: Option<&[u8; 256]>,
) {
    let row_slice = &tile[tile_row..tile_row + 256];
    if line.len() < 64 {
        apply_interior_grain_short(line, (row_slice, start_col), (shift, noise, base), clip_lut);
        return;
    }
    let keep = u32::from(255 - base[3]);
    let base_rb = u32::from(base[0]) | (u32::from(base[2]) << 16);
    let base_ga = u32::from(base[1]) | (u32::from(base[3]) << 16);
    let table = build_row_grain_table(row_slice, shift, noise);
    let mut col = start_col & 255;
    for px in line {
        clip_backdrop_lut(px, clip_lut);
        let (alpha, ink, active) = table[col];
        if active {
            apply_grain_values(px, alpha, ink);
        }
        *px = blend_swar_pixel(*px, base_rb, base_ga, keep);
        col = (col + 1) & 255;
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
        let (in_l, in_r) = if near_edge {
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
        if let Some(tile) = self.grain {
            apply_interior_grain_span(
                &mut line[in_l..in_r],
                (tile, tile_row, in_l),
                (self.left, self.noise, base),
                self.clip_lut.as_ref(),
            );
        } else {
            apply_interior_span(&mut line[in_l..in_r], base, self.clip_lut.as_ref());
        }
    }
}

pub(super) fn apply(
    pixels: &mut RgbaImage,
    plan: &super::Plan,
    config: &LiquidGlassConfig,
    gpu: bool,
) {
    let (pw, ph) = pixels.dimensions();
    let pass = RowMaterial::new(pw, plan, config, gpu);
    let stride = pw as usize;
    let (raw, _) = pixels.as_mut().as_chunks_mut::<4>();
    super::dispatch_presented_rows(raw, stride, ph, |row, line| pass.apply_row(row, line));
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

    fn scalar_apply_grain(pixel: &mut [u8; 4], samples: (u32, u32), shift: f64, noise: f64) {
        let [a, gray, _, _] = samples.0.to_be_bytes();
        let [adjacent_a, adjacent_gray, _, _] = samples.1.to_be_bytes();
        let alpha = mix(f64::from(a), f64::from(adjacent_a), shift) * noise / 255.0;
        let ink = mix(f64::from(gray), f64::from(adjacent_gray), shift) * noise;
        for channel in &mut pixel[..3] {
            *channel = byte(f64::from(*channel) * (1.0 - alpha) + ink);
        }
        pixel[3] = byte(mix(f64::from(pixel[3]), 255.0, alpha));
    }

    fn make_grain_row(len: usize) -> Vec<[u8; 4]> {
        (0..len)
            .map(|i| {
                let n = u32::try_from(i).unwrap_or(0);
                let a = match i % 4 {
                    0 => 255,
                    1 => 0,
                    _ => u8::try_from((n * 31 + 17) % 255).unwrap_or(0),
                };
                [
                    a.min(u8::try_from((n * 11 + 7) % 256).unwrap_or(0)),
                    a.min(u8::try_from((n * 17 + 23) % 256).unwrap_or(0)),
                    a.min(u8::try_from((n * 29 + 3) % 256).unwrap_or(0)),
                    a,
                ]
            })
            .collect()
    }

    fn assert_grain_span_matches(len: usize, start_col: usize, params: (f64, f64, f64)) {
        let (opacity, shift, noise) = params;
        let tile = grain_tile();
        let base = brush(gradient(TINT, 0.35), 0.55);
        let lut = build_clip_lut(opacity);
        let mut fast = make_grain_row(len);
        let mut expected = fast.clone();
        let tile_row = 19 * 256;
        apply_interior_grain_span(
            &mut fast,
            (tile, tile_row, start_col),
            (shift, noise, base),
            lut.as_ref(),
        );
        for (idx, px) in expected.iter_mut().enumerate() {
            let col = u32::try_from(start_col + idx).unwrap_or(0);
            clip_backdrop_lut(px, lut.as_ref());
            scalar_apply_grain(px, grain_samples(tile, tile_row, col), shift, noise);
            blend(px, base);
        }
        assert_eq!(
            fast, expected,
            "len={len} start={start_col} opacity={opacity} shift={shift} noise={noise}"
        );
    }

    #[test]
    fn interior_grain_span_matches_edge_col_scalar_bit_for_bit() {
        for len in [17_usize, 63, 64, 320, 600] {
            for shift in [0.0_f64, 0.25, 0.5, 1.25] {
                for (opacity, noise) in [(1.0, 0.08), (0.72, 0.22), (0.0, 0.45), (0.85, 0.0)] {
                    assert_grain_span_matches(len, 13, (opacity, shift, noise));
                }
            }
        }
    }

    fn scalar_diag(rim: &Rim, (x, y): (f64, f64), (sx, sy): (f64, f64)) -> f64 {
        let dx = rim.width * (1.0 - 2.0 * sx);
        let dy = rim.height * (1.0 - 2.0 * sy);
        ((x - sx * rim.width) * dx + (y - sy * rim.height) * dy) / (dx * dx + dy * dy)
    }

    fn scalar_stroke(pixel: &mut [u8; 4], stops: &[Stop], pos: f64, opacity: f64) {
        if opacity > 0.0 {
            blend(pixel, brush(gradient(stops, pos), opacity));
        }
    }

    fn scalar_rim_apply(rim: &Rim, pixel: &mut [u8; 4], point: (f64, f64), depth: f64) {
        let (u, v) = (point.0 / rim.width, point.1 / rim.height);
        let rad = |cx: f64, cy: f64, rx: f64, ry: f64| ((u - cx) / rx).hypot((v - cy) / ry);
        let cov = |t: f64| (0.5 + t * rim.scale - depth).clamp(0.0, 1.0);
        let lv = &rim.levels;
        if !rim.gpu {
            let d0 = scalar_diag(rim, point, (0.0, 0.0));
            scalar_stroke(pixel, DEPTH, d0, lv.depth_rim * cov(1.2));
            scalar_stroke(
                pixel,
                COOL,
                rad(0.14, 0.72, 0.68, 0.82),
                lv.cool_rim * cov(1.8),
            );
            scalar_stroke(
                pixel,
                WARM,
                rad(0.9, 0.2, 0.58, 0.76),
                lv.warm_rim * cov(1.65),
            );
            let fr = rad(0.5, 0.5, 0.82, 0.88);
            scalar_stroke(pixel, FRESNEL, fr, lv.fresnel_bloom * cov(3.2));
            scalar_stroke(pixel, FRESNEL, fr, lv.fresnel * cov(1.15));
            let inner = lv.inner_fresnel * (cov(1.95) - cov(1.15));
            scalar_stroke(pixel, INNER, scalar_diag(rim, point, (0.14, 0.08)), inner);
        }
        let d_rim = scalar_diag(rim, point, (0.04, 0.0));
        scalar_stroke(pixel, RIM, d_rim, rim.outer * cov(0.75));
        if !rim.gpu && lv.specular > 0.0 {
            let spot = rad(0.18, 0.02, 0.38, 0.62);
            scalar_stroke(pixel, SPECULAR, spot, lv.specular * cov(1.15));
        }
    }

    fn test_glass_map(out_scale: f64) -> GlassMapParams {
        GlassMapParams {
            out_w: 420,
            out_h: 140,
            src_w: 420,
            src_h: 140,
            margin: 0,
            notch_w: 420,
            notch_h: 140,
            notch_off_x: 0,
            notch_off_y: 0,
            capture_shift_x: 0,
            capture_shift_y: 0,
            out_scale,
            top_corner_radius: 12.0,
            bottom_corner_radius: 22.0,
            edge_bend: 0.0,
            chromatic_aberration: 0.0,
            distortion: 0.0,
            f_power: 1.0,
            refraction_a: 0.0,
            refraction_b: 0.0,
            refraction_c: 0.0,
            refraction_d: 1.0,
            refraction: 0.0,
            z_radius: 0.25,
            bevel_mode: 0,
        }
    }

    #[test]
    fn rim_precomputed_diagonals_match_scalar_bit_for_bit() {
        let config = LiquidGlassConfig::default();
        for gpu in [false, true] {
            for scale in [1.0_f64, 1.25, 1.5] {
                let map = test_glass_map(scale);
                let rim = Rim::new(&map, (420.0, 140.0), &config, gpu);
                for (i, depth) in [-0.25_f64, 0.2, 1.1, 2.3, 3.8].into_iter().enumerate() {
                    let pt = (
                        3.5 + f64::from(u32::try_from(i).unwrap_or(0)) * 83.25,
                        11.75,
                    );
                    let mut fast = [40, 90, 150, 210];
                    let mut expected = fast;
                    rim.apply(&mut fast, pt, depth);
                    scalar_rim_apply(&rim, &mut expected, pt, depth);
                    assert_eq!(fast, expected, "gpu={gpu} scale={scale} depth={depth}");
                }
            }
        }
    }
}
