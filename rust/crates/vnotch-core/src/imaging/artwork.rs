//! Artwork FNV-1a fingerprinting, inset cover detection, icon bounds, and thumbnail heuristics.

use crate::error::VnCoreError;

use super::{CoreRect, IconCropBounds, SmtcThumbnailDecision, SmtcThumbnailInputs};

const FNV_OFFSET_BASIS: u64 = 14_695_981_039_346_656_037;
const FNV_PRIME: u64 = 1_099_511_628_211;
const MAX_IMAGE_DIM: i32 = 16_384;

/// Computes the 64-bit FNV-1a artwork fingerprint over dimensions and BGRA sample bytes.
#[must_use]
pub fn artwork_fingerprint_fnv1a(
    pixels: &[u8],
    source_size: [i32; 2],
    sampled_size: [i32; 2],
) -> u64 {
    let mut hash = FNV_OFFSET_BASIS;
    hash = mix_i32(hash, source_size[0]);
    hash = mix_i32(hash, source_size[1]);
    hash = mix_i32(hash, sampled_size[0]);
    hash = mix_i32(hash, sampled_size[1]);
    for &b in pixels {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

#[inline]
const fn mix_i32(mut hash: u64, value: i32) -> u64 {
    let bytes = value.to_le_bytes();
    let mut i = 0usize;
    while i < 4 {
        hash ^= bytes[i] as u64;
        hash = hash.wrapping_mul(FNV_PRIME);
        i += 1;
    }
    hash
}

/// Detects a uniform white border/mat in a downscaled BGRA8 sample and scales to source size.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if dimensions are out of range or `pixels` is too small.
pub fn detect_white_frame(
    pixels: &[u8],
    sample_dims: [i32; 2],
    source_dims: [i32; 2],
) -> Result<Option<CoreRect>, VnCoreError> {
    validate_frame_dims(pixels.len(), sample_dims, source_dims)?;
    Ok(detect_white_frame_core(pixels, sample_dims, source_dims))
}

/// Detects white mats and contrasting inset cover frames in a downscaled BGRA8 sample.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if dimensions are out of range or `pixels` is too small.
pub fn detect_any_frame(
    pixels: &[u8],
    sample_dims: [i32; 2],
    source_dims: [i32; 2],
) -> Result<Option<CoreRect>, VnCoreError> {
    validate_frame_dims(pixels.len(), sample_dims, source_dims)?;
    if let Some(rect) = detect_white_frame_core(pixels, sample_dims, source_dims) {
        return Ok(Some(rect));
    }
    Ok(detect_dark_textured_frame_core(
        pixels,
        sample_dims,
        source_dims,
        FrameContrast::LightInside,
    )
    .or_else(|| {
        detect_dark_textured_frame_core(pixels, sample_dims, source_dims, FrameContrast::DarkInside)
    })
    .or_else(|| {
        detect_dark_textured_frame_core(
            pixels,
            sample_dims,
            source_dims,
            FrameContrast::ColorBoundary,
        )
    }))
}

/// Computes padded opaque icon bounding box for BGRA8 notification icons (`dims = [w, h, stride]`).
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if dimensions, stride, or buffer size are invalid.
pub fn icon_crop_bounds(
    bgra: &[u8],
    dims: [i32; 3],
    alpha_threshold: u8,
) -> Result<IconCropBounds, VnCoreError> {
    let [width, height, stride] = dims;
    validate_icon_bounds(bgra.len(), width, height, stride)?;
    let Some(raw) = scan_opaque_bounds(bgra, dims, alpha_threshold) else {
        return Ok(IconCropBounds::default());
    };
    Ok(build_padded_icon_bounds(raw, width, height))
}

#[allow(clippy::cast_sign_loss, reason = "Positive validated dimensions")]
fn validate_icon_bounds(
    buf_len: usize,
    width: i32,
    height: i32,
    stride: i32,
) -> Result<(), VnCoreError> {
    if width <= 0 || height <= 0 || i64::from(stride) < i64::from(width) * 4 {
        return Err(VnCoreError::InvalidArg("invalid icon dimensions or stride"));
    }
    let (w, h, row_stride) = (width as usize, height as usize, stride as usize);
    let required = (h - 1).saturating_mul(row_stride).saturating_add(w * 4);
    if buf_len < required {
        return Err(VnCoreError::InvalidArg("icon buffer smaller than H*stride"));
    }
    Ok(())
}

#[allow(
    clippy::cast_sign_loss,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "Dimensions validated positive <= i32::MAX"
)]
fn scan_opaque_bounds(bgra: &[u8], dims: [i32; 3], alpha_threshold: u8) -> Option<[i32; 4]> {
    let [width, height, stride] = dims;
    let (w, h, row_stride) = (width as usize, height as usize, stride as usize);
    let (mut left, mut top, mut right, mut bottom) = (width, height, -1i32, -1i32);

    for y in 0..h {
        let row = &bgra[y * row_stride..y * row_stride + w * 4];
        let (chunks, _) = row.as_chunks::<4>();
        let yi = y as i32;
        for (x, px) in chunks.iter().enumerate() {
            if px[3] <= alpha_threshold {
                continue;
            }
            let xi = x as i32;
            left = left.min(xi);
            top = top.min(yi);
            right = right.max(xi);
            bottom = bottom.max(yi);
        }
    }
    (right >= left).then_some([left, top, right, bottom])
}

fn build_padded_icon_bounds(bounds: [i32; 4], width: i32, height: i32) -> IconCropBounds {
    let [mut left, mut top, mut right, mut bottom] = bounds;
    let max_span = (right - left + 1).max(bottom - top + 1);
    #[allow(
        clippy::cast_possible_truncation,
        reason = "padding <= ceil(max_span * 0.04)"
    )]
    let padding = ((f64::from(max_span) * 0.04).ceil() as i32).max(1);

    left = (left - padding).max(0);
    top = (top - padding).max(0);
    right = (right + padding).min(width - 1);
    bottom = (bottom + padding).min(height - 1);

    let should_crop = !(left == 0 && top == 0 && right == width - 1 && bottom == height - 1);
    IconCropBounds {
        crop: CoreRect {
            x: left,
            y: top,
            width: right - left + 1,
            height: bottom - top + 1,
        },
        has_opaque: true,
        should_crop,
    }
}

#[derive(Default)]
struct ProfileStats {
    bins: [u64; 8],
    lum_bins: u64,
    saturation_sum: f64,
    near_gray_count: i32,
    bright_count: i32,
    transparent_count: i32,
    opaque_count: i32,
}

/// Evaluates whether a sampled BGRA8 thumbnail has a low-entropy placeholder/icon profile.
#[must_use]
pub fn has_placeholder_profile(
    pixels: &[u8],
    pixel_count: i32,
    reject_simple_color_icons: bool,
) -> bool {
    if pixel_count <= 0 {
        return false;
    }
    let stats = collect_profile_stats(pixels);
    if stats.opaque_count <= 0 {
        return true;
    }
    if reject_simple_color_icons && stats.transparent_count.saturating_mul(50) >= pixel_count {
        return true;
    }

    let unique_bins: u32 = stats.bins.iter().map(|w| w.count_ones()).sum();
    let unique_lum = stats.lum_bins.count_ones();
    let avg_sat = stats.saturation_sum / f64::from(stats.opaque_count);
    let gray_ratio = f64::from(stats.near_gray_count) / f64::from(stats.opaque_count);
    let bright_ratio = f64::from(stats.bright_count) / f64::from(stats.opaque_count);

    (reject_simple_color_icons && unique_bins <= 18 && unique_lum < 12)
        || (unique_bins <= 18
            && unique_lum <= 12
            && avg_sat <= 0.08
            && gray_ratio >= 0.84
            && bright_ratio >= 0.02)
}

/// Detects browser AUMID/favicon fallback thumbnails (transparent-corner squircles, tiny icons,
/// or flat 2-tone vector logos like Helium/Chrome/Edge) so SMTC track transitions never lock onto
/// the browser logo while waiting for real album artwork.
#[must_use]
pub fn is_likely_browser_icon_bgra(pixels: &[u8], (orig_w, orig_h): (i32, i32)) -> bool {
    let (chunks, _) = pixels.as_chunks::<4>();
    if chunks.is_empty() {
        return true;
    }
    if orig_w > 0 && orig_h > 0 && orig_w.max(orig_h) <= 96 {
        return true;
    }
    if has_transparent_icon_corners(chunks) {
        return true;
    }
    let is_small_square = orig_w > 0 && orig_h > 0 && (orig_w - orig_h).abs() <= 4 && orig_w <= 300;
    if !is_small_square {
        return false;
    }
    let count = i32::try_from(chunks.len()).unwrap_or(i32::MAX);
    has_placeholder_profile(pixels, count, true) || has_flat_two_tone_palette(chunks)
}

fn has_transparent_icon_corners(chunks: &[[u8; 4]]) -> bool {
    let total = chunks.len();
    let transparent = chunks.iter().filter(|px| px[3] < 200).count();
    if transparent.saturating_mul(50) >= total {
        return true;
    }
    if total < 64 {
        return false;
    }
    let mut side = 1usize;
    while (side + 1).saturating_mul(side + 1) <= total {
        side += 1;
    }
    if side * side != total {
        return false;
    }
    let corners = [0, side - 1, total - side, total - 1];
    corners.into_iter().all(|idx| chunks[idx][3] < 64)
}

fn has_flat_two_tone_palette(chunks: &[[u8; 4]]) -> bool {
    let mut coarse = [0u32; 64];
    let mut fine = [0u64; 8];
    let mut opaque = 0u32;
    for px in chunks {
        if px[3] < 200 {
            continue;
        }
        opaque += 1;
        let c_idx = (((px[2] >> 6) as usize) << 4)
            | (((px[1] >> 6) as usize) << 2)
            | ((px[0] >> 6) as usize);
        coarse[c_idx] += 1;
        let f_idx = (((px[2] >> 5) as usize) << 6)
            | (((px[1] >> 5) as usize) << 3)
            | ((px[0] >> 5) as usize);
        fine[f_idx >> 6] |= 1u64 << (f_idx & 63);
    }
    if opaque == 0 {
        return true;
    }
    let (mut top1, mut top2) = (0u32, 0u32);
    for &cnt in &coarse {
        if cnt >= top1 {
            top2 = top1;
            top1 = cnt;
        } else if cnt > top2 {
            top2 = cnt;
        }
    }
    let unique_fine: u32 = fine.iter().map(|w| w.count_ones()).sum();
    (top1 + top2).saturating_mul(100) >= opaque.saturating_mul(82) && unique_fine <= 28
}

fn collect_profile_stats(pixels: &[u8]) -> ProfileStats {
    let mut stats = ProfileStats::default();
    let (chunks, _) = pixels.as_chunks::<4>();
    for px in chunks {
        if px[3] < 200 {
            stats.transparent_count += 1;
            continue;
        }
        stats.opaque_count += 1;
        let (b, g, r) = (i32::from(px[0]), i32::from(px[1]), i32::from(px[2]));
        let max_c = r.max(g.max(b));
        let min_c = r.min(g.min(b));
        let delta = max_c - min_c;
        if delta <= 12 {
            stats.near_gray_count += 1;
        }
        if max_c >= 220 && min_c >= 220 {
            stats.bright_count += 1;
        }
        #[allow(clippy::cast_sign_loss, reason = "bin in 0..=511")]
        let bin = (((r >> 5) << 6) | ((g >> 5) << 3) | (b >> 5)) as usize;
        stats.bins[bin >> 6] |= 1u64 << (bin & 63);
        let lum = (r * 77 + g * 150 + b * 29) >> 10;
        stats.lum_bins |= 1u64 << (lum & 63);
        stats.saturation_sum += if max_c == 0 {
            0.0
        } else {
            f64::from(delta) / f64::from(max_c)
        };
    }
    stats
}

/// Evaluates SMTC thumbnail accept/reject/skip policy from session & source flags.
#[must_use]
pub fn decide_smtc_thumbnail(x: &SmtcThumbnailInputs) -> SmtcThumbnailDecision {
    let aspect = if x.pixel_height == 0 {
        0.0
    } else {
        f64::from(x.pixel_width) / f64::from(x.pixel_height)
    };
    if should_reject_smtc_thumbnail(x, aspect) {
        return SmtcThumbnailDecision::Reject;
    }

    let is_square = (aspect - 1.0).abs() < 0.05;
    let should_prefer_verified_yt =
        x.is_youtube_like_source != 0 && x.has_verified_youtube_thumb == 0 && x.track_changed == 0;

    if !is_generic_or_placeholder_icon(x, is_square) && !should_prefer_verified_yt {
        SmtcThumbnailDecision::Accept
    } else {
        SmtcThumbnailDecision::Skip
    }
}

fn should_reject_smtc_thumbnail(x: &SmtcThumbnailInputs, aspect: f64) -> bool {
    if x.is_soundcloud_source != 0
        && x.has_verified_soundcloud_thumb == 0
        && x.likely_soundcloud_artwork == 0
        && (x.track_changed != 0 || (x.recent_track_change != 0 && x.cached_thumbnail_is_null != 0))
    {
        return true;
    }
    if x.is_youtube_like_source != 0
        && x.browser_session_changed != 0
        && x.track_changed != 0
        && x.has_verified_youtube_thumb == 0
    {
        return true;
    }
    x.is_youtube_like_source != 0
        && aspect > 1.3
        && (x.track_changed != 0 || (x.recent_track_change != 0 && x.cached_thumbnail_is_null != 0))
}

fn is_generic_or_placeholder_icon(x: &SmtcThumbnailInputs, is_square: bool) -> bool {
    if x.likely_soundcloud_artwork != 0 && x.is_youtube_like_source == 0 {
        return false;
    }
    if !is_square {
        return false;
    }
    let is_sc_placeholder = x.is_soundcloud_source != 0
        && x.has_verified_soundcloud_thumb == 0
        && x.likely_soundcloud_artwork == 0;
    if is_sc_placeholder {
        return true;
    }
    let is_unverified_browser_icon = x.is_browser_session != 0 && x.has_verified_youtube_thumb == 0;
    (x.is_browser_or_youtube_platform != 0 && x.pixel_width <= 300) || is_unverified_browser_icon
}

#[allow(clippy::cast_sign_loss, reason = "Validated >= 8")]
fn validate_frame_dims(
    buf_len: usize,
    sample_dims: [i32; 2],
    source_dims: [i32; 2],
) -> Result<(), VnCoreError> {
    let [w, h] = sample_dims;
    let [width, height] = source_dims;
    if w < 8 || h < 8 || w > MAX_IMAGE_DIM || h > MAX_IMAGE_DIM || width <= 0 || height <= 0 {
        return Err(VnCoreError::InvalidArg("invalid frame detector dimensions"));
    }
    let needed = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if buf_len < needed {
        return Err(VnCoreError::InvalidArg("frame buffer smaller than w*h*4"));
    }
    Ok(())
}

#[inline]
#[allow(
    clippy::cast_sign_loss,
    reason = "Caller ensures 0 <= x < w and 0 <= y < h"
)]
fn pixel_brightness(pixels: &[u8], w: i32, x: i32, y: i32) -> f64 {
    let idx = (y as usize * w as usize + x as usize) * 4;
    f64::from(i32::from(pixels[idx]) + i32::from(pixels[idx + 1]) + i32::from(pixels[idx + 2]))
        / 3.0
}

#[inline]
#[allow(
    clippy::cast_sign_loss,
    reason = "Caller ensures 0 <= x < w and 0 <= y < h"
)]
fn is_white_pixel(pixels: &[u8], width: i32, px_x: i32, px_y: i32) -> bool {
    let idx = (px_y as usize * width as usize + px_x as usize) * 4;
    let blue = i32::from(pixels[idx]);
    let green = i32::from(pixels[idx + 1]);
    let red = i32::from(pixels[idx + 2]);
    let alpha = i32::from(pixels[idx + 3]);
    let min_ch = blue.min(green.min(red));
    let max_ch = blue.max(green.max(red));
    alpha >= 240 && min_ch >= 225 && (max_ch - min_ch) <= 24
}

fn is_mat_line(pixels: &[u8], dims: [i32; 2], pads: [i32; 2], row_or_col: (i32, bool)) -> bool {
    let [w, h] = dims;
    let [pad_x, pad_y] = pads;
    let (position, is_row) = row_or_col;
    let start = if is_row { pad_x } else { pad_y };
    let end = if is_row { w - pad_x } else { h - pad_y };
    let mut white = 0i32;
    for p in start..end {
        let (x, y) = if is_row { (p, position) } else { (position, p) };
        if is_white_pixel(pixels, w, x, y) {
            white += 1;
        }
    }
    f64::from(white) >= f64::from(end - start) * 0.85
}

fn has_picture_edge(pixels: &[u8], w: i32, bounds: [i32; 4], row_or_col: (i32, bool)) -> bool {
    let [left, right, top, bottom] = bounds;
    let (position, is_row) = row_or_col;
    let start = if is_row { left } else { top };
    let end = if is_row { right } else { bottom };
    let mut content = 0i32;
    for p in start..=end {
        let (x, y) = if is_row { (p, position) } else { (position, p) };
        if !is_white_pixel(pixels, w, x, y) {
            content += 1;
        }
    }
    f64::from(content) >= f64::from(end - start + 1) * 0.7
}

fn detect_white_frame_core(
    pixels: &[u8],
    sample_dims: [i32; 2],
    source_dims: [i32; 2],
) -> Option<CoreRect> {
    let [w, h] = sample_dims;
    let [width, height] = source_dims;
    #[allow(clippy::cast_possible_truncation, reason = "w,h <= 16384")]
    let pad_x = ((f64::from(w) * 0.02).ceil() as i32).max(1);
    #[allow(clippy::cast_possible_truncation, reason = "w,h <= 16384")]
    let pad_y = ((f64::from(h) * 0.02).ceil() as i32).max(1);
    let pads = [pad_x, pad_y];

    let mut left = pad_x;
    let mut right = w - pad_x - 1;
    let mut top = pad_y;
    let mut bottom = h - pad_y - 1;
    while left < w / 3 && is_mat_line(pixels, sample_dims, pads, (left, false)) {
        left += 1;
    }
    while right > (w * 2) / 3 && is_mat_line(pixels, sample_dims, pads, (right, false)) {
        right -= 1;
    }
    while top < h / 3 && is_mat_line(pixels, sample_dims, pads, (top, true)) {
        top += 1;
    }
    while bottom > (h * 2) / 3 && is_mat_line(pixels, sample_dims, pads, (bottom, true)) {
        bottom -= 1;
    }

    let bounds = [left, right, top, bottom];
    if !valid_white_mat_bounds(bounds, sample_dims, pads)
        || !all_edges_have_picture(pixels, w, bounds)
    {
        return None;
    }
    Some(scale_white_rect(bounds, sample_dims, [width, height]))
}

fn valid_white_mat_bounds(bounds: [i32; 4], sample_dims: [i32; 2], pads: [i32; 2]) -> bool {
    let [left, right, top, bottom] = bounds;
    let [w, h] = sample_dims;
    let [pad_x, pad_y] = pads;
    left > pad_x
        && right < w - pad_x - 1
        && top > pad_y
        && bottom < h - pad_y - 1
        && left < w / 3
        && right > (w * 2) / 3
        && top < h / 3
        && bottom > (h * 2) / 3
}

fn all_edges_have_picture(pixels: &[u8], w: i32, bounds: [i32; 4]) -> bool {
    let [left, right, top, bottom] = bounds;
    has_picture_edge(pixels, w, bounds, (left, false))
        && has_picture_edge(pixels, w, bounds, (right, false))
        && has_picture_edge(pixels, w, bounds, (top, true))
        && has_picture_edge(pixels, w, bounds, (bottom, true))
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Scaled coordinates fit i32"
)]
fn scale_white_rect(bounds: [i32; 4], sample_dims: [i32; 2], source_dims: [i32; 2]) -> CoreRect {
    let [left, right, top, bottom] = bounds;
    let [w, h] = sample_dims;
    let [width, height] = source_dims;
    let x = (f64::from(left + 1) * f64::from(width) / f64::from(w)).ceil() as i32;
    let y = (f64::from(top + 1) * f64::from(height) / f64::from(h)).ceil() as i32;
    let x2 = (f64::from(right) * f64::from(width) / f64::from(w)).floor() as i32;
    let y2 = (f64::from(bottom) * f64::from(height) / f64::from(h)).floor() as i32;
    CoreRect {
        x,
        y,
        width: x2 - x,
        height: y2 - y,
    }
}

#[derive(Clone, Copy, Default)]
struct CandidateScore {
    position: i32,
    score: f64,
}

#[derive(Clone, Copy)]
struct FrameSample<'a> {
    pixels: &'a [u8],
    dims: [i32; 2],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameContrast {
    LightInside,
    DarkInside,
    ColorBoundary,
}

#[allow(
    clippy::cast_sign_loss,
    reason = "Edge scans stay at least three pixels inside the sample"
)]
fn color_distance(pixels: &[u8], w: i32, a: (i32, i32), b: (i32, i32)) -> f64 {
    let a_index = (a.1 as usize * w as usize + a.0 as usize) * 4;
    let b_index = (b.1 as usize * w as usize + b.0 as usize) * 4;
    (0..3)
        .map(|channel| f64::from(pixels[a_index + channel].abs_diff(pixels[b_index + channel])))
        .fold(0.0, f64::max)
}

fn edge_support(
    sample: FrameSample<'_>,
    edge: (i32, bool, i32),
    span: [i32; 2],
    contrast: FrameContrast,
) -> f64 {
    let [start, end] = span;
    if end <= start {
        return 0.0;
    }
    let mut supported = 0i32;
    for p in start..end {
        if edge_pixel_supported(sample, edge, p, contrast) {
            supported += 1;
        }
    }
    f64::from(supported) / f64::from(end - start)
}

fn edge_pixel_supported(
    sample: FrameSample<'_>,
    edge: (i32, bool, i32),
    p: i32,
    contrast: FrameContrast,
) -> bool {
    let (position, is_row, direction) = edge;
    if contrast == FrameContrast::ColorBoundary {
        return color_boundary_supported(sample, (position, is_row), p);
    }
    let FrameSample {
        pixels,
        dims: [w, _],
    } = sample;
    let in_pos = position + direction * 2;
    let out_pos = position - direction * 2;
    let (inside, outside) = if is_row {
        (
            pixel_brightness(pixels, w, p, in_pos),
            pixel_brightness(pixels, w, p, out_pos),
        )
    } else {
        (
            pixel_brightness(pixels, w, in_pos, p),
            pixel_brightness(pixels, w, out_pos, p),
        )
    };
    let (dark, light) = if contrast == FrameContrast::DarkInside {
        (inside, outside)
    } else {
        (outside, inside)
    };
    dark <= 85.0 && (light - dark) >= 30.0
}

fn color_boundary_supported(sample: FrameSample<'_>, edge: (i32, bool), p: i32) -> bool {
    let (position, is_row) = edge;
    let FrameSample {
        pixels,
        dims: [w, _],
    } = sample;
    let point = |offset| {
        if is_row {
            (p, position + offset)
        } else {
            (position + offset, p)
        }
    };
    let across = color_distance(pixels, w, point(-1), point(1));
    let same_side = color_distance(pixels, w, point(-3), point(-1)).max(color_distance(
        pixels,
        w,
        point(1),
        point(3),
    ));
    // A frame is a sharp color discontinuity, not a soft gradient in the backdrop.
    across >= 12.0 && across >= same_side * 1.5
}

fn find_edge_candidates(
    sample: FrameSample<'_>,
    is_row: bool,
    direction: i32,
    contrast: FrameContrast,
) -> ([i32; 8], usize) {
    let [w, h] = sample.dims;
    let length = if is_row { h } else { w };
    let across = if is_row { w } else { h };
    let color_boundary = contrast == FrameContrast::ColorBoundary;
    let (start, end) = if color_boundary {
        (3, length - 3)
    } else {
        edge_scan_range(length, direction)
    };
    if start >= end {
        return ([0; 8], 0);
    }

    let ac_span = if color_boundary {
        [0, across]
    } else {
        [(across * 2) / 5, (across * 3) / 5]
    };
    let mut stack_buf = [CandidateScore::default(); 256];
    let mut stack_len = 0usize;
    let mut overflow: Vec<CandidateScore> = Vec::new();
    for p in start..end {
        let score = edge_support(sample, (p, is_row, direction), ac_span, contrast);
        if score >= if color_boundary { 0.15 } else { 0.8 } {
            push_candidate(
                CandidateScore { position: p, score },
                &mut stack_buf,
                &mut stack_len,
                &mut overflow,
            );
        }
    }
    sort_edge_candidates(&mut stack_buf[..stack_len], &mut overflow, color_boundary)
}

fn sort_edge_candidates(
    stack_buf: &mut [CandidateScore],
    overflow: &mut [CandidateScore],
    color_boundary: bool,
) -> ([i32; 8], usize) {
    let slice = if overflow.is_empty() {
        stack_buf
    } else {
        overflow
    };
    slice.sort_by(|a, b| b.score.total_cmp(&a.score));
    select_spaced_candidates(slice, if color_boundary { 8 } else { 4 })
}

fn edge_scan_range(length: i32, direction: i32) -> (i32, i32) {
    if direction > 0 {
        (3.max(length / 25), (length * 2) / 5)
    } else {
        ((length * 3) / 5, (length - 3).min((length * 24) / 25))
    }
}

fn push_candidate(
    cand: CandidateScore,
    stack_buf: &mut [CandidateScore; 256],
    stack_len: &mut usize,
    overflow: &mut Vec<CandidateScore>,
) {
    if !overflow.is_empty() {
        overflow.push(cand);
    } else if *stack_len < stack_buf.len() {
        stack_buf[*stack_len] = cand;
        *stack_len += 1;
    } else {
        overflow.extend_from_slice(stack_buf);
        overflow.push(cand);
    }
}

fn select_spaced_candidates(sorted: &[CandidateScore], limit: usize) -> ([i32; 8], usize) {
    let mut selected = [0i32; 8];
    let mut count = 0usize;
    for candidate in sorted {
        let far_enough = selected[..count]
            .iter()
            .all(|&pos| (pos - candidate.position).abs() > 3);
        if far_enough {
            selected[count] = candidate.position;
            count += 1;
            if count == limit {
                break;
            }
        }
    }
    (selected, count)
}

struct EdgeSupportCache {
    position: i32,
    prefix: Vec<i32>,
}

// Quad scoring reuses each candidate edge across many combinations. Prefix sums
// keep each variable-span support lookup constant-time instead of rescanning pixels.
fn build_edge_support_cache(
    sample: FrameSample<'_>,
    positions: &[i32],
    axis: (bool, i32),
    contrast: FrameContrast,
) -> Vec<EdgeSupportCache> {
    let (is_row, direction) = axis;
    let across = if is_row {
        sample.dims[0]
    } else {
        sample.dims[1]
    };
    let capacity = usize::try_from(across).unwrap_or(0).saturating_add(1);
    positions
        .iter()
        .map(|&position| {
            let mut prefix = Vec::with_capacity(capacity);
            prefix.push(0);
            let mut supported = 0;
            for p in 0..across {
                supported += i32::from(edge_pixel_supported(
                    sample,
                    (position, is_row, direction),
                    p,
                    contrast,
                ));
                prefix.push(supported);
            }
            EdgeSupportCache { position, prefix }
        })
        .collect()
}

fn cached_edge_support(prefix: &[i32], span: [i32; 2]) -> f64 {
    let [start, end] = span;
    if end <= start {
        return 0.0;
    }
    let (Ok(start), Ok(end)) = (usize::try_from(start), usize::try_from(end)) else {
        return 0.0;
    };
    let Some((&start_count, &end_count)) = prefix.get(start).zip(prefix.get(end)) else {
        return 0.0;
    };
    f64::from(end_count - start_count) / f64::from(span[1] - span[0])
}

fn detect_dark_textured_frame_core(
    pixels: &[u8],
    sample_dims: [i32; 2],
    source_dims: [i32; 2],
    contrast: FrameContrast,
) -> Option<CoreRect> {
    let sample = FrameSample {
        pixels,
        dims: sample_dims,
    };
    let (lefts, n_lefts) = find_edge_candidates(sample, false, 1, contrast);
    let (rights, n_rights) = find_edge_candidates(sample, false, -1, contrast);
    let (tops, n_tops) = find_edge_candidates(sample, true, 1, contrast);
    let (bottoms, n_bottoms) = find_edge_candidates(sample, true, -1, contrast);
    let left_support = build_edge_support_cache(sample, &lefts[..n_lefts], (false, 1), contrast);
    let right_support =
        build_edge_support_cache(sample, &rights[..n_rights], (false, -1), contrast);
    let top_support = build_edge_support_cache(sample, &tops[..n_tops], (true, 1), contrast);
    let bottom_support =
        build_edge_support_cache(sample, &bottoms[..n_bottoms], (true, -1), contrast);
    let dims = [
        sample_dims[0],
        sample_dims[1],
        source_dims[0],
        source_dims[1],
    ];
    best_dark_frame_quad(
        pixels,
        dims,
        contrast,
        [&left_support, &right_support, &top_support, &bottom_support],
    )
}

fn best_dark_frame_quad(
    pixels: &[u8],
    dims: [i32; 4],
    contrast: FrameContrast,
    support: [&[EdgeSupportCache]; 4],
) -> Option<CoreRect> {
    let [left_support, right_support, top_support, bottom_support] = support;
    let mut best_score = 0.0f64;
    let mut best_rect: Option<CoreRect> = None;
    for left in left_support {
        for right in right_support {
            for top in top_support {
                for bottom in bottom_support {
                    let quad = [left.position, right.position, top.position, bottom.position];
                    if let Some((score, rect)) = score_dark_frame_quad(
                        pixels,
                        (dims, quad),
                        contrast,
                        [&left.prefix, &right.prefix, &top.prefix, &bottom.prefix],
                    ) && score > best_score
                    {
                        best_score = score;
                        best_rect = Some(rect);
                    }
                }
            }
        }
    }
    best_rect
}

fn score_dark_frame_quad(
    pixels: &[u8],
    geometry: ([i32; 4], [i32; 4]),
    contrast: FrameContrast,
    support_prefixes: [&[i32]; 4],
) -> Option<(f64, CoreRect)> {
    let (dims, quad) = geometry;
    let [w, h, _, _] = dims;
    let [left, right, top, bottom] = quad;
    let (cw, ch) = (right - left, bottom - top);
    if !valid_dark_frame_size([cw, ch], [w, h], contrast) {
        return None;
    }

    let sample = FrameSample {
        pixels,
        dims: [w, h],
    };
    let (minimum_support, average_support) = quad_edge_support(support_prefixes, quad);
    let min_support = if contrast == FrameContrast::ColorBoundary {
        0.65
    } else {
        0.85
    };
    if minimum_support < min_support || average_support < 0.8 {
        return None;
    }
    if contrast == FrameContrast::ColorBoundary && !has_frame_corners(sample, quad) {
        return None;
    }

    let score = average_support + 0.05 * f64::from(cw * ch) / f64::from(w * h);
    let inset = if contrast == FrameContrast::ColorBoundary {
        1.0
    } else {
        3.0
    };
    Some((score, scale_dark_quad(quad, dims, inset)))
}

fn valid_dark_frame_size(size: [i32; 2], sample_dims: [i32; 2], contrast: FrameContrast) -> bool {
    let [cw, ch] = size;
    let [w, h] = sample_dims;
    if cw <= 0 || ch <= 0 {
        return false;
    }
    let aspect = f64::from(cw) / f64::from(ch);
    let min_width = if contrast == FrameContrast::ColorBoundary {
        f64::from(w.min(h)) * 0.45
    } else {
        f64::from(w) * 0.3
    };
    (0.85..=1.15).contains(&aspect)
        && f64::from(cw) >= min_width
        && f64::from(ch) >= f64::from(h) * 0.45
}

fn quad_edge_support(support_prefixes: [&[i32]; 4], quad: [i32; 4]) -> (f64, f64) {
    let [left, right, top, bottom] = quad;
    let s_left = cached_edge_support(support_prefixes[0], [top + 3, bottom - 3]);
    let s_right = cached_edge_support(support_prefixes[1], [top + 3, bottom - 3]);
    let s_top = cached_edge_support(support_prefixes[2], [left + 3, right - 3]);
    let s_bottom = cached_edge_support(support_prefixes[3], [left + 3, right - 3]);
    let average_support = (s_left + s_right + s_top + s_bottom) * 0.25;
    (
        s_left.min(s_right).min(s_top.min(s_bottom)),
        average_support,
    )
}

fn has_frame_corners(sample: FrameSample<'_>, quad: [i32; 4]) -> bool {
    let [left, right, top, bottom] = quad;
    let mut supported = 0;
    for (x, dx) in [(left, 1), (right, -1)] {
        for (y, dy) in [(top, 1), (bottom, -1)] {
            let outside = (x - dx * 2, y - dy * 2);
            let inside = (x + dx * 2, y + dy * 2);
            let distance = |point| color_distance(sample.pixels, sample.dims[0], outside, point);
            let variation = distance((inside.0, outside.1)).max(distance((outside.0, inside.1)));
            if variation * 1.5 <= distance(inside).max(12.0) {
                supported += 1;
            }
        }
    }
    // A frame's exterior continues around its corners. Allow one corner obscured
    // by texture or resampling, but reject letterbox edges joined to subject edges.
    supported >= 3
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Scaled coordinates fit i32"
)]
fn scale_dark_quad(quad: [i32; 4], dims: [i32; 4], inset: f64) -> CoreRect {
    let [left, right, top, bottom] = quad;
    let [w, h, width, height] = dims;
    let x = ((f64::from(left) + inset) * f64::from(width) / f64::from(w)).ceil() as i32;
    let y = ((f64::from(top) + inset) * f64::from(height) / f64::from(h)).ceil() as i32;
    let x2 = ((f64::from(right) - inset) * f64::from(width) / f64::from(w)).floor() as i32;
    let y2 = ((f64::from(bottom) - inset) * f64::from(height) / f64::from(h)).floor() as i32;
    CoreRect {
        x,
        y,
        width: x2 - x,
        height: y2 - y,
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn letterboxed_picture_with_bright_subject_is_not_an_inset_cover() {
        let mut pixels = vec![255; 384 * 216 * 4];
        for y in 0..216 {
            for x in 0..384 {
                let picture = (96..288).contains(&x);
                let subject = (139..246).contains(&x) && (44..184).contains(&y);
                let color = if picture && !subject {
                    [60, 120, 60]
                } else {
                    [250; 3]
                };
                let offset = (y * 384 + x) * 4;
                pixels[offset..offset + 3].copy_from_slice(&color);
            }
        }
        assert_eq!(
            detect_any_frame(&pixels, [384, 216], [640, 360]).unwrap(),
            None
        );
    }

    #[test]
    fn inset_covers_support_mixed_polarity_low_contrast_and_equal_brightness_colors() {
        const W: usize = 384;
        const H: usize = 216;
        for left in [24, 112, 196] {
            for pattern in 0..3 {
                let mut pixels = vec![255; W * H * 4];
                for y in 0..H {
                    for x in 0..W {
                        let inside = (left..left + 160).contains(&x) && (22..190).contains(&y);
                        let rgb = match (pattern, inside) {
                            (0, true) if y < 106 => [80, 120, 150],
                            (0, true) => [15, 50, 70],
                            (0, false) => {
                                let value = if x < W / 2 { 20 } else { 140 };
                                [value, value, value]
                            }
                            (1, true) => [100, 100, 100],
                            (1, false) => [80, 80, 80],
                            (_, true) => [110, 70, 60],
                            (_, false) => [80, 100, 60],
                        };
                        let offset = (y * W + x) * 4;
                        pixels[offset..offset + 3].copy_from_slice(&rgb);
                    }
                }
                let frame = detect_any_frame(&pixels, [384, 216], [768, 432])
                    .unwrap()
                    .unwrap();
                let left = i32::try_from(left).unwrap();
                assert!((left * 2..=left * 2 + 12).contains(&frame.x));
                assert!((44..=56).contains(&frame.y));
                assert!(frame.x + frame.width <= (left + 160) * 2);
                assert!(frame.y + frame.height <= 380);
                assert!(frame.width >= 300 && frame.height >= 316);
            }
        }
    }

    #[test]
    fn color_boundaries_do_not_turn_horizons_circles_gradients_or_letterboxing_into_covers() {
        const W: usize = 384;
        const H: usize = 216;
        for pattern in 0..6 {
            let mut pixels = vec![255; W * H * 4];
            for y in 0..H {
                for x in 0..W {
                    let value = non_frame_pixel(pattern, (x, y));
                    let offset = (y * W + x) * 4;
                    pixels[offset..offset + 3].fill(value);
                }
            }
            assert_eq!(
                detect_any_frame(&pixels, [384, 216], [384, 216]).unwrap(),
                None
            );
        }
    }

    fn non_frame_pixel(pattern: i32, position: (usize, usize)) -> u8 {
        let (x, y) = position;
        let sx = i32::try_from(x).unwrap();
        let sy = i32::try_from(y).unwrap();
        let inside_circle = (sx - 192).pow(2) + (sy - 108).pow(2) < 85 * 85;
        match pattern {
            0 if y > 80 => 120,
            1 if inside_circle => 60,
            1 => 120,
            2 if inside_circle => 120,
            0 | 2 => 60,
            3 => u8::try_from(x * 100 / 384 + y * 80 / 216).unwrap(),
            4 if (20..196).contains(&y) => 120,
            4 => 40,
            _ => {
                let distance = (sx - 112).min(272 - sx).min(sy - 22).min(190 - sy);
                u8::try_from(70 + distance.clamp(0, 12) * 2).unwrap()
            }
        }
    }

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
    fn icon_crop_bounds_handles_empty_and_padded() {
        let empty = vec![0u8; 16 * 16 * 4];
        let res = icon_crop_bounds(&empty, [16, 16, 64], 10).unwrap();
        assert!(!res.has_opaque);
        assert!(!res.should_crop);

        let mut padded = vec![50u8; 16 * 80];
        for y in 4..12 {
            for x in 4..12 {
                let i = y * 80 + x * 4;
                padded[i..i + 4].copy_from_slice(&[200, 210, 220, 255]);
            }
        }
        let cropped = icon_crop_bounds(&padded, [16, 16, 80], 128).unwrap();
        assert!(cropped.has_opaque);
        assert!(cropped.should_crop);
        assert_eq!(
            cropped.crop,
            CoreRect {
                x: 3,
                y: 3,
                width: 10,
                height: 10
            }
        );
    }

    #[test]
    fn detects_browser_app_icons_and_keeps_opaque_album_art() {
        let mut helium_rounded = vec![0u8; 32 * 32 * 4];
        for y in 0..32usize {
            for x in 0..32usize {
                let i = (y * 32 + x) * 4;
                let corner = !(3..29).contains(&x) && !(3..29).contains(&y);
                if corner {
                    helium_rounded[i..i + 4].copy_from_slice(&[0, 0, 0, 0]);
                } else if x == 15 || x == 16 || y == 15 || y == 16 || x == y || x + y == 31 {
                    helium_rounded[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
                } else {
                    helium_rounded[i..i + 4].copy_from_slice(&[226, 99, 65, 255]);
                }
            }
        }
        assert!(is_likely_browser_icon_bgra(&helium_rounded, (256, 256)));

        let mut helium_opaque = helium_rounded.clone();
        for px in helium_opaque.as_chunks_mut::<4>().0 {
            if px[3] == 0 {
                *px = [226, 99, 65, 255];
            }
        }
        assert!(is_likely_browser_icon_bgra(&helium_opaque, (256, 256)));

        let mut photo_cover = vec![0u8; 32 * 32 * 4];
        for y in 0..32u8 {
            for x in 0..32u8 {
                let i = (usize::from(y) * 32 + usize::from(x)) * 4;
                photo_cover[i..i + 4].copy_from_slice(&[
                    x.wrapping_mul(7),
                    y.wrapping_mul(8),
                    x.wrapping_add(y).wrapping_mul(4),
                    255,
                ]);
            }
        }
        assert!(!is_likely_browser_icon_bgra(&photo_cover, (500, 500)));
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn fingerprint_is_deterministic_and_sensitive_to_dimensions(
            sw in any::<i32>(), sh in any::<i32>(),
            dw in any::<i32>(), dh in any::<i32>(),
            bytes in prop::collection::vec(any::<u8>(), 0..64),
        ) {
            let h1 = artwork_fingerprint_fnv1a(&bytes, [sw, sh], [dw, dh]);
            let h2 = artwork_fingerprint_fnv1a(&bytes, [sw, sh], [dw, dh]);
            prop_assert_eq!(h1, h2);
            let h3 = artwork_fingerprint_fnv1a(&bytes, [sw.wrapping_add(1), sh], [dw, dh]);
            prop_assert_ne!(h1, h3);
        }
    }
}
