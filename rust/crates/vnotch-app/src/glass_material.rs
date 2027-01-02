use crate::canvas::{Color, DARK_INK};
use crate::motion::mix;
use crate::render::byte;
use image::RgbaImage;
use std::sync::OnceLock;
use vnotch_core::glass::{
    GlassMapParams, RoundedRectQuery, SampleCoordInput, bilerp_channel,
    generate_micro_grain_pbgra32, pack_sample_coord,
    refraction::{liquid_glass_axis, liquid_glass_slope, sample_pixel_bgr_checked},
    rounded_rect_edge_superellipse, smoother01,
};
use vnotch_core::imaging::palette::{get_contrast_ratio, get_relative_luminance};
use vnotch_core::settings::LiquidGlassConfig;

fn linear_to_srgb(linear: f64) -> f64 {
    if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

#[cfg_attr(test, derive(Debug, PartialEq))]
pub(super) struct LightRange {
    mean: f64,
    detail: f64,
    darkest: Color,
    brightest: Color,
}

impl LightRange {
    pub(super) fn sample(image: &RgbaImage) -> Self {
        let (grid, size) = Self::grid(image.dimensions());
        let [left, top, dx, dy] = grid;
        Self::measure(size, |x, y| image.get_pixel(left + x * dx, top + y * dy).0)
    }

    pub(super) fn grid((w, h): (u32, u32)) -> ([u32; 4], (u32, u32)) {
        let (x, y) = (w / 16, h / 8);
        let (dx, dy) = ((w / 32).max(1), (h / 12).max(1));
        ([x, y, dx, dy], ((w - 2 * x).div_ceil(dx), (h - 2 * y).div_ceil(dy)))
    }

    pub(super) fn sample_composition(
        frame: &super::CompositionFrame,
        plan: &super::Plan,
        config: &LiquidGlassConfig,
    ) -> crate::Result<Self> {
        let bounds = super::pixel_bounds(plan.extent);
        let (grid, size) = Self::grid(bounds);
        let mut pixels = [[0; 4]; 64 * 24];
        let active = &mut pixels[..(size.0 * size.1) as usize];
        frame.sample_light(grid, size, active.as_flattened_mut())?;
        RowMaterial::new(bounds.0, plan, config, true).apply_row(0, active);
        Ok(Self::measure(size, |x, y| active[(y * size.0 + x) as usize]))
    }

    fn measure((width, height): (u32, u32), pixel: impl Fn(u32, u32) -> [u8; 4]) -> Self {
        let mut darkest = [255; 3];
        let mut brightest = [0; 3];
        let mut low = 1.0;
        let mut high = 0.0;
        let mut sum = 0.0;
        let mut count = 0_u32;
        let mut above = [None; 64];
        let mut variation = 0.;
        for y in 0..height {
            let mut left: Option<f64> = None;
            for (x, top) in (0..width).zip(&mut above) {
                let [r, g, b, a] = pixel(x, y);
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
                let luminance = f64::midpoint(min, max);
                variation += (luminance - left.unwrap_or(luminance)).abs()
                    + (luminance - top.unwrap_or(luminance)).abs();
                left = Some(luminance);
                *top = Some(luminance);
                sum += luminance;
                count += 1;
            }
        }
        Self {
            mean: sum / f64::from(count.max(1)),
            detail: variation / f64::from(count.max(1)),
            darkest,
            brightest,
        }
    }

    pub(super) fn shadow_opacity(&self, opacity: f64) -> f64 {
        let flat_light = (0.65 + 0.20 * self.mean) / (1. + 3. * self.detail);
        opacity.clamp(0., 1.) * (1. - flat_light)
    }

    pub(super) fn reading_shade(&self) -> f64 {
        let target = 1.05 / 4.5 - 0.05;
        let gain = linear_to_srgb(target) / linear_to_srgb(self.mean.max(target));
        (1. - gain).min(0.35)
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

pub(super) struct ShellSample {
    index: usize,
    mirror: (usize, i32),
    position: (f64, f64),
    reflection: [f64; 3],
    direction: f64,
    depth: f64,
    roll: f64,
    clarity: f64,
    fresnel: f64,
}

pub(super) fn prepare_shell(
    shell: &mut Vec<ShellSample>,
    map: &GlassMapParams,
    power: f64,
    lut: &[f64; 512],
    lens: &[[f32; 4]; 32],
) -> crate::Result<()> {
    shell.clear();
    let half_w = f64::from(map.notch_w) * 0.5;
    let half_h = f64::from(map.notch_h) * 0.5;
    let limit = half_w.min(half_h);
    let rim = f64::from(lens[6][1]);
    let top = (map.top_corner_radius * map.out_scale).clamp(0., limit);
    let bottom = (map.bottom_corner_radius * map.out_scale).clamp(0., limit);
    let roll_scale = rim / f64::from(lens[31][1]);
    let dome = f64::from(lens[15][1]);
    let inset = rim.max(top).max(bottom);
    for y in 0..map.out_h {
        let py = f64::from(y - map.notch_off_y) + 0.5 - half_h;
        let in_center = half_h - py.abs() >= inset;
        for x in 0..map.out_w {
            let px = f64::from(x - map.notch_off_x) + 0.5 - half_w;
            if in_center && half_w - px.abs() >= inset {
                continue;
            }
            let edge = rounded_rect_edge_superellipse(
                RoundedRectQuery {
                    px,
                    py,
                    bx: half_w,
                    by: half_h,
                    top_radius: top,
                    bottom_radius: bottom,
                },
                power,
            );
            if edge.inside <= 0.0 || edge.inside >= rim {
                continue;
            }
            let depth = edge.inside / rim;
            let pos = depth * f64::from(lens[12][3]) * 511.;
            let index =
                usize::try_from(vnotch_core::platform::round_to_i32_ties_even(pos.floor()))?
                    .min(510);
            let curve = mix(lut[index], lut[index + 1], pos.fract());
            let bend = 1. - curve + (1. - depth).powi(2) * dome;
            let (sin_i, _) = liquid_glass_slope(depth, bend, 0., roll_scale);
            let roll = smoother01(1. - depth * roll_scale);
            let mut sample = shell_sample(map, edge, rim, (x, y), (px, py), (sin_i, roll))?;
            let side_fade = smoother01((py + half_h - edge.inside) / (2. * f64::from(lens[31][1])));
            let exposed = mix(side_fade, 1., top.min(1.));
            sample.fresnel *= exposed;
            sample.direction *= exposed * roll;
            shell.push(sample);
        }
    }
    Ok(())
}

fn shell_sample(
    map: &GlassMapParams,
    edge: vnotch_core::glass::GlassEdge,
    rim: f64,
    (x, y): (i32, i32),
    (px, py): (f64, f64),
    (sin_i, roll): (f64, f64),
) -> crate::Result<ShellSample> {
    let origin_x = f64::from(map.margin) - f64::from(map.capture_shift_x);
    let origin_y = f64::from(map.margin) - f64::from(map.capture_shift_y);
    let depth = edge.inside / rim;
    let cos_i = (1. - sin_i * sin_i).sqrt();
    let half_w = 0.5 * f64::from(map.notch_w);
    let half_h = 0.5 * f64::from(map.notch_h);
    let position = (px / half_w, py / half_h);
    let axis = liquid_glass_axis(edge, position, depth);
    let length = (position.0 * position.0 + position.1 * position.1).sqrt();
    let direction = -(0.479_425_54 * position.0 + 0.877_582_56 * position.1) / length.max(1e-6);
    let reflection = [
        -axis.0 * 2. * sin_i * cos_i,
        -axis.1 * 2. * sin_i * cos_i,
        2. * cos_i * cos_i - 1.,
    ];
    let travel = rim * (0.65 + depth);
    let mirror =
        |p: f64, size: i32| f64::from(size) - (f64::from(size) - (p + 0.5).abs()).abs() - 0.5;
    let (offset, weights) = pack_sample_coord(SampleCoordInput {
        sx: mirror(origin_x + f64::from(x) + reflection[0] * travel, map.src_w),
        sy: mirror(origin_y + f64::from(y) + reflection[1] * travel, map.src_h),
        src_w: map.src_w,
        max_x: map.src_w - 1,
        max_y: map.src_h - 1,
    });
    Ok(ShellSample {
        index: usize::try_from(y * map.out_w + x)?,
        mirror: (usize::try_from(offset)?, weights),
        position: (px, py),
        reflection,
        direction,
        depth,
        roll,
        clarity: 1.0 - smoother01(depth),
        fresnel: (0.04 + 0.96 * (1. - cos_i).powi(5)) * (1.0 - depth).powi(2),
    })
}

pub(super) fn shade_shell(
    shell: &[ShellSample],
    (plate, capture, stride): (&[u8], &[u8], usize),
    (cells, pixels): (&[[i32; 6]], &mut [[u8; 4]]),
    (config, lens): (&LiquidGlassConfig, &[[f32; 4]; 32]),
) -> crate::Result<()> {
    use vnotch_core::imaging::oklab::LINEAR_SRGB;

    let x = f64::from(lens[28][1] * lens[28][2]);
    let y = f64::from(lens[29][1] * lens[29][2]);
    let distance = (x * x + y * y + 0.16).sqrt();
    let glow = f64::from(lens[15][0]);
    let touch = f64::from(lens[24][0] * lens[26][0] * (1. + lens[25][0]));
    let reflection = 4. * f64::from(lens[16][2]);
    for sample in shell {
        let filtered = sample_pixel_bgr_checked(plate, &cells[sample.index], stride)?;
        let weight = (reflection * sample.fresnel).clamp(0., 1.);
        let distance_to_edge = sample.depth * f64::from(lens[12][3]);
        let t = ((config.glow_edge0 - distance_to_edge) * f64::from(lens[17][2])).clamp(0., 1.);
        let gain = 1. + f64::from(lens[15][3]) * sample.direction * t * t * (3. - 2. * t);
        let [rx, ry, rz] = sample.reflection;
        let projection = (rx * x + ry * y) / distance;
        let key = (-0.4 * rz / distance + projection).clamp(0., 1.);
        let opposite = (-0.4 * rz / distance - projection).clamp(0., 1.);
        let dx = x - sample.position.0 * f64::from(lens[28][2]);
        let dy = y - sample.position.1 * f64::from(lens[29][2]);
        let proximity = 1. - 0.65 * smoother01((dx * dx + dy * dy).sqrt());
        let specular = key.powi(4) * (0.75 + 0.25 * proximity) + 0.75 * opposite.powi(4);
        let light = sample.fresnel
            * (glow * (0.05 + 7. * sample.roll * specular)
                + touch * 8. * sample.roll * key.powi(18) * proximity);
        let mut color = [0.; 3];
        for (channel, value) in color.iter_mut().enumerate() {
            let reflected = bilerp_channel(capture, sample.mirror, stride, channel);
            let transmitted = LINEAR_SRGB[usize::try_from(filtered[channel].clamp(0, 255))?];
            let reflected = LINEAR_SRGB[usize::try_from(reflected)?];
            let linear = mix(f64::from(transmitted), f64::from(reflected), weight) * gain;
            *value = 255. * linear_to_srgb((linear + light) / (1. + light));
        }
        let luma = (77. * color[2] + 150. * color[1] + 29. * color[0]) / 256.;
        let pixel = &mut pixels[sample.index];
        for (value, channel) in color.into_iter().zip(&mut pixel[..3]) {
            let adjusted = value + (value - luma) * config.saturation + 255. * config.brightness;
            *channel = byte(mix(
                f64::from(*channel),
                adjusted.clamp(0., 255.),
                sample.clarity,
            ));
        }
    }
    Ok(())
}

pub(super) fn shade_contact(
    pixels: &mut [u8],
    scratch: &mut Vec<u8>,
    map: &GlassMapParams,
    lens: &[[f32; 4]; 32],
) -> crate::Result<()> {
    use vnotch_core::imaging::oklab::LINEAR_SRGB;

    let press = lens[24][0].clamp(0., 1.) * lens[25][0].clamp(0., 1.);
    if press <= 0.001 {
        return Ok(());
    }
    let stride = usize::try_from(map.out_w)? * 4;
    let center_x = f64::from(lens[22][1] + 0.5 * lens[2][0]) - 0.5;
    let center_y = f64::from(lens[23][1] + 0.5 * lens[3][0]) - 0.5;
    let flex = f64::from(press * lens[25][2] * 3.);
    let light = f64::from(lens[25][3]);
    scratch.clear();
    scratch.extend_from_slice(pixels);
    for (y, row) in (0..map.out_h).zip(pixels.chunks_exact_mut(stride)) {
        let dy = (f64::from(y) - center_y) * f64::from(lens[23][2]);
        if dy.abs() >= 1. {
            continue;
        }
        for (x, pixel) in (0..map.out_w).zip(row.chunks_exact_mut(4)) {
            let dx = (f64::from(x) - center_x) * f64::from(lens[22][2]);
            let falloff = 1. - dx * dx - dy * dy;
            if falloff <= 0. {
                continue;
            }
            let contact = falloff * falloff;
            let (offset, weights) = pack_sample_coord(SampleCoordInput {
                sx: f64::from(x) - dx * flex * contact,
                sy: f64::from(y) - dy * flex * contact,
                src_w: map.out_w,
                max_x: map.out_w - 1,
                max_y: map.out_h - 1,
            });
            let sample = (usize::try_from(offset)?, weights);
            for (channel, value) in pixel[..3].iter_mut().enumerate() {
                let color = bilerp_channel(scratch, sample, stride, channel);
                let linear = f64::from(LINEAR_SRGB[usize::try_from(color)?]);
                let response = (0.04 + linear) * (1. - linear);
                *value = byte(255. * linear_to_srgb(linear + contact * light * response));
            }
        }
    }
    Ok(())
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

pub(super) fn apply_interior_span(line: &mut [[u8; 4]], base: [u8; 4]) {
    let keep = u32::from(255 - base[3]);
    let base_rb = u32::from(base[0]) | (u32::from(base[2]) << 16);
    let base_ga = u32::from(base[1]) | (u32::from(base[3]) << 16);
    for px in line {
        *px = blend_swar_pixel(*px, base_rb, base_ga, keep);
    }
}

pub(super) struct RowMaterial {
    clip_lut: Option<[u8; 256]>,
    grain: Option<&'static [u32]>,
    noise: f64,
    left: f64,
    dimming: f64,
}

impl RowMaterial {
    pub(super) fn new(pw: u32, plan: &super::Plan, config: &LiquidGlassConfig, gpu: bool) -> Self {
        let noise = (config.noise * 1.5).clamp(0.0, 1.0);
        Self {
            clip_lut: build_clip_lut(config.opacity.clamp(0.0, 1.0)),
            grain: (!gpu && noise > 0.005).then(grain_tile),
            noise,
            left: (f64::from(pw) - plan.extent.0) * 0.5,
            dimming: 0.35 * plan.media,
        }
    }

    pub(super) fn is_identity(&self) -> bool {
        self.grain.is_none() && self.dimming == 0.0 && self.clip_lut.is_none()
    }

    pub(super) fn apply_row(&self, row: u32, line: &mut [[u8; 4]]) {
        if self.is_identity() {
            return;
        }
        let tile_row = ((row % 256) * 256) as usize;
        for (col, pixel) in (0u32..).zip(line) {
            if self.dimming > 0.0 {
                let [r, g, b, _] = *pixel;
                let gain = 1.0 - self.dimming * super::bright_pixel_weight([r, g, b]);
                for channel in &mut pixel[..3] {
                    *channel = byte(f64::from(*channel) * gain);
                }
            }
            if let Some(tile) = self.grain {
                apply_grain(
                    pixel,
                    grain_samples(tile, tile_row, col),
                    self.left,
                    self.noise,
                );
            }
            clip_backdrop_lut(pixel, self.clip_lut.as_ref());
        }
    }
}

pub(super) fn apply(pixels: &mut RgbaImage, pass: &RowMaterial) {
    let stride = pixels.width() as usize;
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
        let bases = [[0, 0, 0, 89], [85, 85, 85, 85], [1, 2, 3, 255]];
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
                for pixel in &mut swar_row {
                    clip_backdrop_lut(pixel, lut.as_ref());
                }
                apply_interior_span(&mut swar_row, base);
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
