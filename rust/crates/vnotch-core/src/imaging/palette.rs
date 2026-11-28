//! Palette extraction, WCAG contrast math, HSL/HSV helpers, and lyrics brightness lift.

use std::sync::LazyLock;

use super::oklab::{NUM_HUE_BUCKETS, hue_bucket_36};
use super::{CoreRect, PaletteResult};

const MAX_IMAGE_DIM: i32 = 16_384;

/// WCAG relative-luminance sRGB lookup table (`0.03928` threshold matching C++).
static WCAG_LINEAR_TABLE: LazyLock<[f64; 256]> = LazyLock::new(|| {
    let mut table = [0.0f64; 256];
    let mut v = 0usize;
    while v < 256 {
        #[allow(
            clippy::cast_precision_loss,
            reason = "v is in 0..=255 and exact in IEEE-754 f64"
        )]
        let x = v as f64 / 255.0;
        table[v] = if x <= 0.03928 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        };
        v += 1;
    }
    table
});

struct BucketAccumulators {
    sat_sum: [f32; NUM_HUE_BUCKETS],
    val_sum: [f32; NUM_HUE_BUCKETS],
    weight: [f32; NUM_HUE_BUCKETS],
    count: [i32; NUM_HUE_BUCKETS],
    peak_s: [f32; NUM_HUE_BUCKETS],
    peak_h: [f32; NUM_HUE_BUCKETS],
    peak_v: [f32; NUM_HUE_BUCKETS],
    peak_chroma: [f32; NUM_HUE_BUCKETS],
    peak_pixel: [[u8; 4]; NUM_HUE_BUCKETS],
}

impl BucketAccumulators {
    const fn new() -> Self {
        Self {
            sat_sum: [0.0; NUM_HUE_BUCKETS],
            val_sum: [0.0; NUM_HUE_BUCKETS],
            weight: [0.0; NUM_HUE_BUCKETS],
            count: [0; NUM_HUE_BUCKETS],
            peak_s: [0.0; NUM_HUE_BUCKETS],
            peak_h: [0.0; NUM_HUE_BUCKETS],
            peak_v: [0.0; NUM_HUE_BUCKETS],
            peak_chroma: [0.0; NUM_HUE_BUCKETS],
            peak_pixel: [[0; 4]; NUM_HUE_BUCKETS],
        }
    }
}

/// Clamps floating-point crop bounds `[left, top, right, bottom]` to integer pixel coordinates.
#[must_use]
pub fn get_clamped_crop_rect(
    bounds: [f64; 4],
    is_empty: bool,
    pixel_width: i32,
    pixel_height: i32,
) -> Option<CoreRect> {
    let [left, top, right, bottom] = bounds;
    if pixel_width <= 0
        || pixel_height <= 0
        || is_empty
        || !left.is_finite()
        || !top.is_finite()
        || !right.is_finite()
        || !bottom.is_finite()
    {
        return None;
    }

    let i_left = left.max(0.0);
    let i_top = top.max(0.0);
    let i_right = right.min(f64::from(pixel_width));
    let i_bottom = bottom.min(f64::from(pixel_height));
    if i_right <= i_left || i_bottom <= i_top {
        return None;
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "Clamped to positive i32 pixel bounds"
    )]
    Some(clamp_positive_rect(
        [i_left, i_top, i_right, i_bottom],
        pixel_width,
        pixel_height,
    ))
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Clamped to positive i32 pixel bounds"
)]
fn clamp_positive_rect(bounds: [f64; 4], pixel_width: i32, pixel_height: i32) -> CoreRect {
    let cl_left = bounds[0].floor().clamp(0.0, f64::from(pixel_width - 1)) as i32;
    let cl_top = bounds[1].floor().clamp(0.0, f64::from(pixel_height - 1)) as i32;
    let cl_right = bounds[2]
        .ceil()
        .clamp(f64::from(cl_left + 1), f64::from(pixel_width)) as i32;
    let cl_bottom = bounds[3]
        .ceil()
        .clamp(f64::from(cl_top + 1), f64::from(pixel_height)) as i32;
    CoreRect {
        x: cl_left,
        y: cl_top,
        width: cl_right - cl_left,
        height: cl_bottom - cl_top,
    }
}

/// Computes adaptive blur opacity from background luminance and brightness boost.
#[must_use]
pub fn get_adaptive_blur_opacity(luminance: f64, brightness_boost: f64) -> f64 {
    let lum = if luminance.is_finite() {
        luminance
    } else {
        0.0
    };
    let boost = if brightness_boost.is_finite() {
        brightness_boost
    } else {
        1.0
    }
    .clamp(0.5, 2.5);

    let full_base = 0.55 + (boost - 0.5) * (0.45 / 2.0);
    let base_opacity = if lum <= 0.72 {
        full_base
    } else {
        let t = ((lum - 0.72) / 0.28).clamp(0.0, 1.0);
        full_base - t * 0.10
    };
    base_opacity.clamp(0.0, 1.0)
}

/// Computes brightness dim overlay strength in `[0.0, 0.65]` over a BGRA8 pixel buffer.
#[must_use]
pub fn compute_brightness_dim(pixels: &[u8], pixel_count: i32) -> f64 {
    if pixel_count <= 0 {
        return 0.0;
    }
    let available = i32::try_from(pixels.len() / 4).unwrap_or(i32::MAX);
    let count = pixel_count.min(available);
    if count <= 0 {
        return 0.0;
    }

    let mut total_luminance = 0.0f64;
    let mut bright_pixel_count = 0i32;
    let (chunks, _) = pixels.as_chunks::<4>();
    #[allow(clippy::cast_sign_loss, reason = "count > 0 verified above")]
    for px in chunks.iter().take(count as usize) {
        let lum = 0.2126 * (f64::from(px[2]) / 255.0)
            + 0.7152 * (f64::from(px[1]) / 255.0)
            + 0.0722 * (f64::from(px[0]) / 255.0);
        total_luminance += lum;
        if lum > 0.75 {
            bright_pixel_count += 1;
        }
    }

    let avg_luminance = total_luminance / f64::from(count);
    let bright_ratio = f64::from(bright_pixel_count) / f64::from(count);
    combine_brightness_dim(avg_luminance, bright_ratio)
}

fn combine_brightness_dim(avg_luminance: f64, bright_ratio: f64) -> f64 {
    let lum_contrib = if avg_luminance > 0.55 {
        ((avg_luminance - 0.55) / 0.45).clamp(0.0, 1.0) * 0.45
    } else {
        0.0
    };
    let ratio_contrib = if bright_ratio > 0.40 {
        ((bright_ratio - 0.40) / 0.50).clamp(0.0, 1.0) * 0.40
    } else {
        0.0
    };

    let mut combined = lum_contrib.max(ratio_contrib);
    if avg_luminance > 0.55 && bright_ratio > 0.40 {
        combined += lum_contrib.min(ratio_contrib) * 0.3;
    }
    combined.clamp(0.0, 0.65)
}

/// Safe streaming 36-bucket Oklab accumulator shared by safe scalar and SIMD kernels.
pub struct PaletteAccumulator {
    buckets: BucketAccumulators,
    total_pixels: i32,
    total_color_pixels: i32,
}

impl Default for PaletteAccumulator {
    fn default() -> Self {
        Self::new()
    }
}

impl PaletteAccumulator {
    /// Creates an empty 36-bucket palette accumulator.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            buckets: BucketAccumulators::new(),
            total_pixels: 0,
            total_color_pixels: 0,
        }
    }

    /// Validates BGRA buffer bounds for palette extraction (`dims = [width, height, stride]`).
    #[must_use]
    pub fn is_valid_bounds(buf_len: usize, dims: [i32; 3]) -> bool {
        is_valid_palette_bounds(buf_len, dims[0], dims[1], dims[2])
    }

    /// Accumulates one precomputed pixel sample (`metrics = [lab_l, chroma, zone_weight]`).
    #[inline]
    pub fn push_sample(&mut self, bgra: [u8; 4], metrics: [f32; 3], bucket: usize) {
        if bgra[3] < 80 {
            return;
        }
        self.total_pixels += 1;
        let [lab_l, chroma, zone_weight] = metrics;
        if lab_l < 0.10 || chroma < 0.025 || bucket >= NUM_HUE_BUCKETS {
            return;
        }
        self.total_color_pixels += 1;
        record_bucket_sample(
            &mut self.buckets,
            bucket,
            [chroma, lab_l, zone_weight],
            bgra,
        );
    }

    /// Finalizes dominant primary, secondary, accent, and WCAG-checked text colors.
    #[must_use]
    pub fn finish(&mut self) -> PaletteResult {
        #[allow(clippy::cast_precision_loss, reason = "total_pixels <= 16384^2")]
        if self.total_pixels > 0
            && (self.total_color_pixels as f32 / self.total_pixels as f32) < 0.08
        {
            return PaletteResult::default();
        }
        let top = select_top_hue_buckets(&mut self.buckets, self.total_color_pixels);
        finalize_palette_result(&self.buckets, &top)
    }
}

/// Extracts an Oklab-bucketed color palette from a BGRA8 image.
#[must_use]
pub fn extract_advanced_palette(
    pixels: &[u8],
    width: i32,
    height: i32,
    stride: i32,
) -> PaletteResult {
    if !is_valid_palette_bounds(pixels.len(), width, height, stride) {
        return PaletteResult::default();
    }

    let mut acc = BucketAccumulators::new();
    let (total_pixels, total_color_pixels) =
        accumulate_oklab_buckets(pixels, [width, height, stride], &mut acc);

    #[allow(clippy::cast_precision_loss, reason = "total_pixels <= 16384^2")]
    if total_pixels > 0 && (total_color_pixels as f32 / total_pixels as f32) < 0.08 {
        return PaletteResult::default();
    }

    let top = select_top_hue_buckets(&mut acc, total_color_pixels);
    finalize_palette_result(&acc, &top)
}

#[allow(
    clippy::cast_sign_loss,
    reason = "Bounds check guarantees positive width, height, stride"
)]
fn is_valid_palette_bounds(buf_len: usize, width: i32, height: i32, stride: i32) -> bool {
    if width <= 4 || height <= 4 || width > MAX_IMAGE_DIM || height > MAX_IMAGE_DIM {
        return false;
    }
    if i64::from(stride) < i64::from(width) * 4 {
        return false;
    }
    let last_row_start = (height as usize - 1).saturating_mul(stride as usize);
    let required = last_row_start.saturating_add((width as usize).saturating_mul(4));
    buf_len >= required
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "Dimensions are validated in (4..=16384)"
)]
fn accumulate_oklab_buckets(
    pixels: &[u8],
    dims: [i32; 3],
    acc: &mut BucketAccumulators,
) -> (i32, i32) {
    let [width, height, stride] = dims;
    let (w, h, row_stride) = (width as usize, height as usize, stride as usize);
    let (center_x, center_y) = (width as f32 * 0.5, height as f32 * 0.5);
    let linear = &*crate::imaging::oklab::LINEAR_SRGB;
    let (mut total_pixels, mut total_color_pixels) = (0i32, 0i32);

    for y in 0..h {
        let dy = (y as f32 - center_y) / center_y;
        let row = &pixels[y * row_stride..y * row_stride + w * 4];
        let (chunks, _) = row.as_chunks::<4>();
        let (octets, tail) = chunks.as_chunks::<8>();
        for (idx, oct) in octets.iter().enumerate() {
            let (tp, tcp) =
                accumulate_oklab_oct(oct, [center_x, dy * dy, (idx * 8) as f32], linear, acc);
            total_pixels += tp;
            total_color_pixels += tcp;
        }
        let tail_base = octets.len() * 8;
        for (i, &bgra) in tail.iter().enumerate() {
            let (tp, tcp) = accumulate_oklab_scalar(
                bgra,
                [center_x, dy * dy, (tail_base + i) as f32],
                linear,
                acc,
            );
            total_pixels += tp;
            total_color_pixels += tcp;
        }
    }
    (total_pixels, total_color_pixels)
}

#[inline]
#[allow(clippy::cast_precision_loss, reason = "i in 0..8")]
fn accumulate_oklab_oct(
    oct: &[[u8; 4]; 8],
    geom: [f32; 3],
    linear: &[f32; 256],
    acc: &mut BucketAccumulators,
) -> (i32, i32) {
    let [center_x, dy_sq, base_x] = geom;
    let mut labs = [crate::imaging::oklab::Oklab::default(); 8];
    let mut chromas = [0.0f32; 8];
    let mut buckets = [0usize; 8];
    let mut weights = [0.0f32; 8];
    for i in 0..8 {
        let lab = crate::imaging::oklab::from_bgra_with_lut(oct[i], linear);
        labs[i] = lab;
        chromas[i] = (lab.a * lab.a + lab.b * lab.b).sqrt();
        buckets[i] = hue_bucket_36(lab.a, lab.b);
        let dx = (base_x + i as f32 - center_x) / center_x;
        weights[i] = 1.0 + (1.0 - (dx * dx + dy_sq).sqrt()).max(0.0) * 0.5;
    }
    let (mut tp, mut tcp) = (0i32, 0i32);
    for i in 0..8 {
        if oct[i][3] < 80 {
            continue;
        }
        tp += 1;
        if labs[i].l < 0.10 || chromas[i] < 0.025 {
            continue;
        }
        tcp += 1;
        record_bucket_sample(acc, buckets[i], [chromas[i], labs[i].l, weights[i]], oct[i]);
    }
    (tp, tcp)
}

#[inline]
fn accumulate_oklab_scalar(
    bgra: [u8; 4],
    geom: [f32; 3],
    linear: &[f32; 256],
    acc: &mut BucketAccumulators,
) -> (i32, i32) {
    if bgra[3] < 80 {
        return (0, 0);
    }
    let [center_x, dy_sq, x_f] = geom;
    let lab = crate::imaging::oklab::from_bgra_with_lut(bgra, linear);
    let chroma = (lab.a * lab.a + lab.b * lab.b).sqrt();
    if lab.l < 0.10 || chroma < 0.025 {
        return (1, 0);
    }
    let bucket = hue_bucket_36(lab.a, lab.b);
    let dx = (x_f - center_x) / center_x;
    let zone_weight = 1.0 + (1.0 - (dx * dx + dy_sq).sqrt()).max(0.0) * 0.5;
    record_bucket_sample(acc, bucket, [chroma, lab.l, zone_weight], bgra);
    (1, 1)
}

#[inline]
fn record_bucket_sample(
    acc: &mut BucketAccumulators,
    bucket: usize,
    metrics: [f32; 3],
    bgra: [u8; 4],
) {
    let [chroma, lab_l, zone_weight] = metrics;
    acc.sat_sum[bucket] += chroma * zone_weight;
    acc.val_sum[bucket] += lab_l * zone_weight;
    acc.weight[bucket] += zone_weight;
    acc.count[bucket] += 1;

    let vibrancy = chroma * lab_l;
    if vibrancy > acc.peak_chroma[bucket] {
        acc.peak_chroma[bucket] = vibrancy;
        acc.peak_pixel[bucket] = bgra;
    }
}

fn hue_bucket_dist(a_idx: usize, b_idx: usize) -> usize {
    let diff = a_idx.abs_diff(b_idx);
    diff.min(NUM_HUE_BUCKETS - diff)
}

#[derive(Default)]
struct TopBuckets {
    best: Option<usize>,
    second: Option<usize>,
    best_score: f32,
    second_score: f32,
    non_indigo_best: Option<usize>,
    non_indigo_score: f32,
}

#[allow(
    clippy::cast_precision_loss,
    reason = "total_color_pixels <= 16384^2 fits well with float area scoring"
)]
fn select_top_hue_buckets(acc: &mut BucketAccumulators, total_color_pixels: i32) -> TopBuckets {
    let mut top = TopBuckets {
        best_score: -1.0,
        second_score: -1.0,
        non_indigo_score: -1.0,
        ..TopBuckets::default()
    };
    let min_alt_pixels = (total_color_pixels / 20).max(1);
    let inv_color_pixels = 1.0 / total_color_pixels.max(1) as f32;

    for i in 0..NUM_HUE_BUCKETS {
        if acc.count[i] == 0 {
            continue;
        }
        let score = score_bucket(acc, i, inv_color_pixels);
        update_top_buckets(acc, &mut top, (i, score), min_alt_pixels);
    }

    apply_indigo_override(acc, &mut top);
    top
}

#[allow(clippy::cast_precision_loss, reason = "bucket count <= 16384^2")]
fn score_bucket(acc: &mut BucketAccumulators, idx: usize, inv_color_pixels: f32) -> f32 {
    let px = acc.peak_pixel[idx];
    let (h, s, v) = rgb_to_hsv(
        f32::from(px[2]) / 255.0,
        f32::from(px[1]) / 255.0,
        f32::from(px[0]) / 255.0,
    );
    acc.peak_h[idx] = h;
    acc.peak_v[idx] = v.max(0.4);
    acc.peak_s[idx] = s * v.max(0.3);

    let area = acc.count[idx] as f32 * inv_color_pixels;
    let avg_sat = acc.sat_sum[idx] / acc.weight[idx];
    let avg_val = acc.val_sum[idx] / acc.weight[idx];
    let score = area.powf(0.3) * avg_sat * avg_val;
    if is_harsh_blue_indigo_hue(f64::from(h)) {
        score * 0.15
    } else {
        score
    }
}

fn update_top_buckets(
    acc: &BucketAccumulators,
    top: &mut TopBuckets,
    idx_and_score: (usize, f32),
    min_alt_pixels: i32,
) {
    let (idx, score) = idx_and_score;
    if !is_harsh_blue_indigo_hue(f64::from(acc.peak_h[idx]))
        && acc.count[idx] >= min_alt_pixels
        && score > top.non_indigo_score
    {
        top.non_indigo_score = score;
        top.non_indigo_best = Some(idx);
    }
    if score > top.best_score {
        if let Some(prev_best) = top.best
            && hue_bucket_dist(idx, prev_best) >= 4
            && top.best_score > top.second_score
        {
            top.second_score = top.best_score;
            top.second = Some(prev_best);
        }
        top.best_score = score;
        top.best = Some(idx);
    } else if score > top.second_score
        && top.best.is_some_and(|best| hue_bucket_dist(idx, best) >= 4)
    {
        top.second_score = score;
        top.second = Some(idx);
    }
}

fn apply_indigo_override(acc: &BucketAccumulators, top: &mut TopBuckets) {
    if let Some(best) = top.best
        && is_harsh_blue_indigo_hue(f64::from(acc.peak_h[best]))
        && let Some(alt) = top.non_indigo_best
    {
        if top.second.is_none() || top.second == Some(alt) {
            top.second = Some(best);
            top.second_score = top.best_score;
        }
        top.best = Some(alt);
        top.best_score = top.non_indigo_score;
    }
}

fn finalize_palette_result(acc: &BucketAccumulators, top: &TopBuckets) -> PaletteResult {
    let [pr, pg, pb] = top
        .best
        .map_or([30, 30, 30], |idx| bucket_peak_rgb(acc, idx));
    let ([sr, sg, sb], sa) = top
        .second
        .map_or(([0, 0, 0], 0u8), |idx| (bucket_peak_rgb(acc, idx), 255u8));
    let [ar, ag, ab] = resolve_accent_color(acc, top, [pr, pg, pb], ([sr, sg, sb], sa));

    let is_flat_bg = top.best_score > 0.0
        && top.second_score > 0.0
        && (top.best_score / (top.best_score + top.second_score)) > 0.85;
    let primary_lum = get_relative_luminance([pr, pg, pb]);
    let text_ch = contrast_text_channel(primary_lum);
    build_palette_result(
        [pr, pg, pb],
        ([sr, sg, sb], sa),
        [ar, ag, ab],
        (is_flat_bg, text_ch),
    )
}

fn contrast_text_channel(primary_lum: f64) -> u8 {
    if (primary_lum + 0.05) / 0.05 >= 1.05 / (primary_lum + 0.05) {
        0
    } else {
        255
    }
}

fn build_palette_result(
    p: [u8; 3],
    sec: ([u8; 3], u8),
    acc: [u8; 3],
    flags: (bool, u8),
) -> PaletteResult {
    let ([sr, sg, sb], sa) = sec;
    let (is_flat_bg, text_ch) = flags;
    PaletteResult {
        primary_r: p[0],
        primary_g: p[1],
        primary_b: p[2],
        primary_a: 255,
        secondary_r: sr,
        secondary_g: sg,
        secondary_b: sb,
        secondary_a: sa,
        accent_r: acc[0],
        accent_g: acc[1],
        accent_b: acc[2],
        accent_a: 255,
        is_monotone: 0,
        is_flat_bg: u8::from(is_flat_bg),
        text_r: text_ch,
        text_g: text_ch,
        text_b: text_ch,
        text_a: 255,
    }
}

fn resolve_accent_color(
    acc: &BucketAccumulators,
    top: &TopBuckets,
    primary: [u8; 3],
    secondary: ([u8; 3], u8),
) -> [u8; 3] {
    let accent = ensure_text_on_dark_bg(primary, [0, 0, 0], 4.5);
    let (ah, as_, al) = to_hsl(accent);
    let best_indigo = top
        .best
        .is_some_and(|idx| is_harsh_blue_indigo_hue(f64::from(acc.peak_h[idx])));
    if !is_harsh_blue_indigo_hue(ah) && !best_indigo {
        return accent;
    }
    if let Some(sec) = top.second
        && secondary.1 != 0
        && !is_harsh_blue_indigo_hue(f64::from(acc.peak_h[sec]))
    {
        return ensure_text_on_dark_bg(secondary.0, [0, 0, 0], 4.5);
    }
    hsl_to_color(
        ah.clamp(0.59, 0.64),
        as_.clamp(0.72, 0.90),
        al.max(0.64).clamp(0.62, 0.70),
    )
}

fn bucket_peak_rgb(acc: &BucketAccumulators, idx: usize) -> [u8; 3] {
    let p_h = acc.peak_h[idx];
    let p_v_raw = acc.peak_v[idx];
    let p_s = (acc.peak_s[idx] / p_v_raw.max(0.3)).clamp(0.50, 1.0);
    let p_v = p_v_raw.max(0.45);
    hsv_to_color(p_h, p_s, p_v)
}

const fn is_harsh_blue_indigo_hue(h: f64) -> bool {
    h >= 0.583 && h <= 0.755
}

fn rgb_to_hsv(red: f32, green: f32, blue: f32) -> (f32, f32, f32) {
    let max_c = red.max(green.max(blue));
    let min_c = red.min(green.min(blue));
    let delta = max_c - min_c;
    let sat = if max_c > 0.0 { delta / max_c } else { 0.0 };
    let mut hue = 0.0f32;
    if delta > 0.001 {
        hue = if (max_c - red).abs() < 0.0001 {
            (green - blue) / delta + if green < blue { 6.0 } else { 0.0 }
        } else if (max_c - green).abs() < 0.0001 {
            (blue - red) / delta + 2.0
        } else {
            (red - green) / delta + 4.0
        };
        hue /= 6.0;
    }
    (hue, sat, max_c)
}

fn hsv_to_color(hue: f32, sat: f32, val: f32) -> [u8; 3] {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "hue is in [0, 1); sector is in 0..6"
    )]
    let sector = ((hue * 6.0) as i32).rem_euclid(6);
    #[allow(clippy::cast_precision_loss, reason = "sector is in 0..6")]
    let frac = hue * 6.0 - sector as f32;
    let base = val * (1.0 - sat);
    let fall = val * (1.0 - frac * sat);
    let rise = val * (1.0 - (1.0 - frac) * sat);

    let (red, green, blue) = match sector {
        0 => (val, rise, base),
        1 => (fall, val, base),
        2 => (base, val, rise),
        3 => (base, fall, val),
        4 => (rise, base, val),
        _ => (val, base, fall),
    };

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Values are clamped to [0.0, 255.0]"
    )]
    [
        (red * 255.0).clamp(0.0, 255.0) as u8,
        (green * 255.0).clamp(0.0, 255.0) as u8,
        (blue * 255.0).clamp(0.0, 255.0) as u8,
    ]
}

/// Converts sRGB `[r, g, b]` to normalized HSL `(h, s, l)` in `[0.0, 1.0]`.
#[must_use]
pub fn to_hsl(rgb: [u8; 3]) -> (f64, f64, f64) {
    let red = f64::from(rgb[0]) / 255.0;
    let green = f64::from(rgb[1]) / 255.0;
    let blue = f64::from(rgb[2]) / 255.0;
    let max_c = red.max(green.max(blue));
    let min_c = red.min(green.min(blue));
    let light = f64::midpoint(max_c, min_c);
    let delta = max_c - min_c;
    let mut hue = 0.0;
    let mut sat = 0.0;
    if delta > 0.0001 {
        sat = if light > 0.5 {
            delta / (2.0 - max_c - min_c)
        } else {
            delta / (max_c + min_c)
        };
        hue = if (max_c - red).abs() < 0.0001 {
            ((green - blue) / delta + if green < blue { 6.0 } else { 0.0 }) / 6.0
        } else if (max_c - green).abs() < 0.0001 {
            ((blue - red) / delta + 2.0) / 6.0
        } else {
            ((red - green) / delta + 4.0) / 6.0
        };
    }
    (hue, sat, light)
}

/// Converts normalized HSL `(hue, sat, light)` to sRGB `[r, g, b]`.
#[must_use]
pub fn hsl_to_color(hue: f64, sat: f64, light: f64) -> [u8; 3] {
    if !hue.is_finite() || !sat.is_finite() || !light.is_finite() {
        return [0, 0, 0];
    }
    let hue = hue - hue.floor();
    let sat = sat.clamp(0.0, 1.0);
    let light = light.clamp(0.0, 1.0);
    let (red, green, blue) = if sat == 0.0 {
        (light, light, light)
    } else {
        let high = if light < 0.5 {
            light * (1.0 + sat)
        } else {
            light + (1.0 - light) * sat
        };
        let low = if light < 0.5 {
            light * (1.0 - sat)
        } else {
            light - (1.0 - light) * sat
        };
        (
            hue_to_rgb(low, high, hue + 1.0 / 3.0),
            hue_to_rgb(low, high, hue),
            hue_to_rgb(low, high, hue - 1.0 / 3.0),
        )
    };
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Values are clamped to [0.0, 255.0]"
    )]
    [
        (red * 255.0).clamp(0.0, 255.0) as u8,
        (green * 255.0).clamp(0.0, 255.0) as u8,
        (blue * 255.0).clamp(0.0, 255.0) as u8,
    ]
}

fn hue_to_rgb(p: f64, q: f64, mut t: f64) -> f64 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        return p + (q - p) * 6.0 * t;
    }
    if t <= 1.0 / 2.0 {
        return q;
    }
    if t < 2.0 / 3.0 {
        return q - (q - p) * (6.0 * t - 3.0);
    }
    p
}

/// Computes WCAG relative luminance in `[0.0, 1.0]` for an sRGB `[r, g, b]` color.
#[must_use]
pub fn get_relative_luminance(rgb: [u8; 3]) -> f64 {
    let table = &*WCAG_LINEAR_TABLE;
    0.2126 * table[usize::from(rgb[0])]
        + 0.7152 * table[usize::from(rgb[1])]
        + 0.0722 * table[usize::from(rgb[2])]
}

/// Computes the WCAG contrast ratio in `[1.0, 21.0]` between two sRGB colors.
#[must_use]
pub fn get_contrast_ratio(c1: [u8; 3], c2: [u8; 3]) -> f64 {
    let mut l1 = get_relative_luminance(c1);
    let mut l2 = get_relative_luminance(c2);
    if l1 < l2 {
        std::mem::swap(&mut l1, &mut l2);
    }
    (l1 + 0.05) / (l2 + 0.05)
}

#[derive(Clone, Copy)]
struct ContrastSearch {
    hue: f64,
    saturation: f64,
    lightness: f64,
    lighten: bool,
    lower_lightness: f64,
    upper_lightness: f64,
}

impl ContrastSearch {
    fn candidate(self, step: i32) -> [u8; 3] {
        let t = f64::from(step) / 100.0;
        let l = if self.lighten {
            self.lightness + (1.0 - self.lightness) * t
        } else {
            self.lightness * (1.0 - t)
        };
        hsl_to_color(
            self.hue,
            self.saturation,
            l.clamp(self.lower_lightness, self.upper_lightness),
        )
    }

    fn find_step(self, bg_lum: f64, min_ratio: f64, min_lum: f64) -> i32 {
        let mut low = 0;
        let mut high = 101;
        while low < high {
            let step = low + (high - low) / 2;
            let cand = self.candidate(step);
            let lum = get_relative_luminance(cand);
            let meets_contrast = if self.lighten {
                lum >= bg_lum && (lum + 0.05) / (bg_lum + 0.05) >= min_ratio
            } else {
                lum <= bg_lum && (bg_lum + 0.05) / (lum + 0.05) >= min_ratio
            };
            if lum >= min_lum && meets_contrast {
                high = step;
            } else {
                low = step + 1;
            }
        }
        low
    }
}

/// Adjusts `fg` luminance/lightness so it meets `min_ratio` and minimum luminance `0.18` on `bg`.
#[must_use]
pub fn ensure_text_on_dark_bg(fg: [u8; 3], bg: [u8; 3], min_ratio: f64) -> [u8; 3] {
    let (h, s, l) = to_hsl(fg);
    let mut best = fg;
    if get_relative_luminance(best) < 0.18 || l < 0.40 {
        best = hsl_to_color(h, s.max(0.18), l.max(0.60).clamp(0.55, 0.65));
    }
    if get_contrast_ratio(best, bg) >= min_ratio && get_relative_luminance(best) >= 0.18 {
        return best;
    }

    let bg_lum = get_relative_luminance(bg);
    let search = ContrastSearch {
        hue: h,
        saturation: s.max(0.18),
        lightness: l,
        lighten: true,
        lower_lightness: 0.55,
        upper_lightness: 0.72,
    };
    if bg_lum > 0.18
        && let Some(c) = fallback_dark_bg_candidate(search, bg, min_ratio)
    {
        return c;
    }
    let first = search.find_step(bg_lum, min_ratio, 0.18);
    if first <= 100 {
        search.candidate(first)
    } else {
        [255, 255, 255]
    }
}

fn fallback_dark_bg_candidate(
    search: ContrastSearch,
    bg: [u8; 3],
    min_ratio: f64,
) -> Option<[u8; 3]> {
    let mut low = 0;
    let mut high = 101;
    while low < high {
        let step = low + (high - low) / 2;
        if get_relative_luminance(search.candidate(step)) >= 0.18 {
            high = step;
        } else {
            low = step + 1;
        }
    }
    if low > 100 {
        return Some([255, 255, 255]);
    }
    let fallback = search.candidate(low);
    (get_contrast_ratio(fallback, bg) >= min_ratio).then_some(fallback)
}

/// Adjusts `fg` lightness so its contrast against `bg` meets `min_ratio`.
#[must_use]
pub fn ensure_contrast(fg: [u8; 3], bg: [u8; 3], min_ratio: f64) -> [u8; 3] {
    if get_contrast_ratio(fg, bg) >= min_ratio {
        return fg;
    }
    let (h, s, l) = to_hsl(fg);
    let bg_lum = get_relative_luminance(bg);
    let search = ContrastSearch {
        hue: h,
        saturation: s.max(0.18),
        lightness: l,
        lighten: bg_lum < 0.45,
        lower_lightness: 0.0,
        upper_lightness: 1.0,
    };

    let init = search.candidate(0);
    if get_contrast_ratio(init, bg) >= min_ratio {
        return init;
    }
    let first = search.find_step(bg_lum, min_ratio, 0.0);
    if first <= 100 {
        return search.candidate(first);
    }
    if get_contrast_ratio([255, 255, 255], bg) >= get_contrast_ratio([0, 0, 0], bg) {
        [255, 255, 255]
    } else {
        [0, 0, 0]
    }
}

/// Applies gamma brightness lift in-place when weighted average luminance is below `150.0`.
pub fn brighten_lyrics_in_place(pixels: &mut [u8]) -> bool {
    let mut luminance = 0.0f64;
    let mut weight = 0.0f64;
    let (chunks, _) = pixels.as_chunks::<4>();
    for px in chunks {
        let alpha = f64::from(px[3]) / 255.0;
        luminance +=
            (0.0722 * f64::from(px[0]) + 0.7152 * f64::from(px[1]) + 0.2126 * f64::from(px[2]))
                * alpha;
        weight += alpha;
    }
    if weight == 0.0 || (luminance / weight) >= 150.0 {
        return false;
    }

    let average = (luminance / weight).max(1.0);
    let gamma = ((150.0f64 / 255.0).ln() / (average / 255.0).ln()).clamp(0.45, 1.0);
    let mut lookup = [0u8; 256];
    for (i, slot) in lookup.iter_mut().enumerate() {
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "i is in 0..=255 and result is bounded in [0, 255]"
        )]
        {
            *slot = (255.0 * (i as f64 / 255.0).powf(gamma)).round_ties_even() as u8;
        }
    }

    let (mut_chunks, _) = pixels.as_chunks_mut::<4>();
    for px in mut_chunks {
        px[0] = lookup[usize::from(px[0])];
        px[1] = lookup[usize::from(px[1])];
        px[2] = lookup[usize::from(px[2])];
    }
    true
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn miri_safe_proptest_config() -> ProptestConfig {
        #[cfg(miri)]
        {
            ProptestConfig {
                cases: 8,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }
        #[cfg(not(miri))]
        {
            ProptestConfig::default()
        }
    }

    #[test]
    fn clamped_crop_rect_handles_invalid_and_normal_bounds() {
        assert_eq!(
            get_clamped_crop_rect([10.2, 20.8, 90.3, 80.1], false, 100, 100),
            Some(CoreRect {
                x: 10,
                y: 20,
                width: 81,
                height: 61
            })
        );
        assert_eq!(
            get_clamped_crop_rect([0.0, 0.0, 50.0, 50.0], true, 100, 100),
            None
        );
        assert_eq!(
            get_clamped_crop_rect([f64::NAN, 0.0, 50.0, 50.0], false, 100, 100),
            None
        );
    }

    #[test]
    fn lyrics_brightness_leaves_bright_and_transparent_untouched() {
        let mut bright = [200u8, 200, 200, 255, 200, 200, 200, 255];
        assert!(!brighten_lyrics_in_place(&mut bright));

        let mut transparent = [20u8, 20, 20, 0];
        assert!(!brighten_lyrics_in_place(&mut transparent));

        let mut dark = [30u8, 60, 90, 255];
        assert!(brighten_lyrics_in_place(&mut dark));
        assert_eq!(dark, [97, 133, 160, 255]);
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn adaptive_blur_opacity_stays_in_unit_interval(lum in -2.0f64..2.0, boost in -2.0f64..5.0) {
            let op = get_adaptive_blur_opacity(lum, boost);
            prop_assert!((0.0..=1.0).contains(&op));
        }

        #[test]
        fn contrast_ratio_is_symmetric_and_bounded(
            r1 in any::<u8>(), g1 in any::<u8>(), b1 in any::<u8>(),
            r2 in any::<u8>(), g2 in any::<u8>(), b2 in any::<u8>(),
        ) {
            let ab = get_contrast_ratio([r1, g1, b1], [r2, g2, b2]);
            let ba = get_contrast_ratio([r2, g2, b2], [r1, g1, b1]);
            prop_assert!((ab - ba).abs() < 1e-12);
            prop_assert!((1.0..=21.0001).contains(&ab));
        }

        #[test]
        fn ensure_contrast_always_achieves_target_or_best_bw(
            sr in any::<u8>(), sg in any::<u8>(), sb in any::<u8>(),
            mr in any::<u8>(), mg in any::<u8>(), mb in any::<u8>(),
        ) {
            let out = ensure_contrast([sr, sg, sb], [mr, mg, mb], 4.5);
            let ratio = get_contrast_ratio(out, [mr, mg, mb]);
            let max_possible = get_contrast_ratio([255, 255, 255], [mr, mg, mb])
                .max(get_contrast_ratio([0, 0, 0], [mr, mg, mb]));
            prop_assert!(ratio >= 4.5 || (ratio - max_possible).abs() < 1e-9);
        }
    }
}
