//! Single-pass BGRA32 box downscaling, unified artwork analysis, and combined downscale+blur.

use crate::error::VnCoreError;
use crate::imaging::PaletteResult;
use crate::imaging::artwork::artwork_fingerprint_fnv1a;
use crate::imaging::blur::{
    FastBlurParams, SubjectBlurParams, fast_blur_bgra32, subject_blur_bgra32,
};
use crate::imaging::palette::{
    brighten_lyrics_in_place, compute_brightness_dim, ensure_text_on_dark_bg,
};

const FP_MAX_EDGE: i32 = 64;
const PALETTE_SAMPLE_EDGE: i32 = 36;
const DIM_SAMPLE_EDGE: i32 = 32;
const MAX_BOX_TAPS: usize = 8;

/// Unified single-pass artwork analysis output (`40` bytes, naturally aligned).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UnifiedArtworkAnalysis {
    /// FNV-1a 64-bit content fingerprint computed at `<= 64px` edge.
    pub fingerprint: u64,
    /// Brightness dim overlay opacity in `[0.0, 1.0]`.
    pub brightness_dim: f64,
    /// Extracted color palette (`18` bytes).
    pub palette: PaletteResult,
    /// Contrast-adjusted sub/accent red channel for dark Dynamic Island background.
    pub resolved_sub_r: u8,
    /// Contrast-adjusted sub/accent green channel.
    pub resolved_sub_g: u8,
    /// Contrast-adjusted sub/accent blue channel.
    pub resolved_sub_b: u8,
    /// Explicit ABI alignment padding (`0`).
    #[allow(clippy::pub_underscore_fields, reason = "Explicit ABI alignment field")]
    pub _reserved: [u8; 3],
}

const _: () = assert!(size_of::<UnifiedArtworkAnalysis>() == 40);

impl Default for UnifiedArtworkAnalysis {
    fn default() -> Self {
        Self {
            fingerprint: 0,
            brightness_dim: 0.0,
            palette: PaletteResult::default(),
            resolved_sub_r: 180,
            resolved_sub_g: 180,
            resolved_sub_b: 180,
            _reserved: [0; 3],
        }
    }
}

/// Parameters for combined downscale + blur/brighten operations.
#[derive(Debug, Clone, Copy)]
pub struct DownscaleBlurParams {
    /// Target width in pixels.
    pub dst_width: i32,
    /// Target height in pixels.
    pub dst_height: i32,
    /// Background box-blur radius.
    pub bg_radius: i32,
    /// Subject box-blur radius.
    pub sub_radius: i32,
    /// Number of blur passes.
    pub passes: i32,
    /// Background darken multiplier.
    pub bg_darken: f32,
    /// Subject brighten multiplier.
    pub sub_brighten: f32,
    /// Subject normalized bounds `[center_x, center_y, width, height]`.
    pub subject_rect: [f32; 4],
}

fn validate_src_plane(src: &[u8], dims: [i32; 3]) -> Result<(usize, usize, usize), VnCoreError> {
    let [w, h, stride] = dims;
    let (Ok(wu), Ok(hu), Ok(su)) = (
        usize::try_from(w),
        usize::try_from(h),
        usize::try_from(stride),
    ) else {
        return Err(VnCoreError::InvalidArg("invalid source dimensions"));
    };
    let row_bytes = wu
        .checked_mul(4)
        .ok_or(VnCoreError::InvalidArg("source width overflow"))?;
    if wu == 0 || hu == 0 || su < row_bytes {
        return Err(VnCoreError::InvalidArg("invalid source stride"));
    }
    let min_len = (hu - 1)
        .checked_mul(su)
        .and_then(|v| v.checked_add(row_bytes))
        .ok_or(VnCoreError::InvalidArg("source buffer size overflow"))?;
    if src.len() < min_len {
        let required = u32::try_from(min_len).unwrap_or(u32::MAX);
        return Err(VnCoreError::BufferTooSmall { required });
    }
    Ok((wu, hu, su))
}

fn average_box_pixel(src: &[u8], stride: usize, xr: (usize, usize), yr: (usize, usize)) -> [u8; 4] {
    let step_x = ((xr.1 - xr.0) / MAX_BOX_TAPS).max(1);
    let step_y = ((yr.1 - yr.0) / MAX_BOX_TAPS).max(1);
    let (mut sum_b, mut sum_g, mut sum_r, mut sum_a, mut count) = (0u32, 0u32, 0u32, 0u32, 0u32);
    let mut sy = yr.0;
    while sy < yr.1 {
        let row = &src[sy * stride..];
        let mut sx = xr.0;
        while sx < xr.1 {
            let off = sx * 4;
            sum_b += u32::from(row[off]);
            sum_g += u32::from(row[off + 1]);
            sum_r += u32::from(row[off + 2]);
            sum_a += u32::from(row[off + 3]);
            count += 1;
            sx += step_x;
        }
        sy += step_y;
    }
    let denom = count.max(1);
    let half = denom / 2;
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Average of u8 values fits in u8"
    )]
    [
        ((sum_b + half) / denom) as u8,
        ((sum_g + half) / denom) as u8,
        ((sum_r + half) / denom) as u8,
        ((sum_a + half) / denom) as u8,
    ]
}

/// Downscales (or resamples) a strided `BGRA32` plane into a packed `dst_w * dst_h * 4` buffer.
///
/// # Errors
/// Returns [`VnCoreError`] when dimensions are invalid or buffers are smaller than required.
pub fn downscale_bgra32_box(
    src: &[u8],
    src_dims: [i32; 3],
    dst: &mut [u8],
    dst_dims: [i32; 2],
) -> Result<(), VnCoreError> {
    let (sw, sh, s_stride) = validate_src_plane(src, src_dims)?;
    let (Ok(dw), Ok(dh)) = (usize::try_from(dst_dims[0]), usize::try_from(dst_dims[1])) else {
        return Err(VnCoreError::InvalidArg("invalid destination dimensions"));
    };
    let needed = dw
        .checked_mul(dh)
        .and_then(|px| px.checked_mul(4))
        .ok_or(VnCoreError::InvalidArg("destination size overflow"))?;
    if dw == 0 || dh == 0 || dst.len() < needed {
        return Err(VnCoreError::InvalidArg("destination buffer too small"));
    }
    if sw == dw && sh == dh {
        let row_bytes = dw * 4;
        for y in 0..dh {
            dst[y * row_bytes..(y + 1) * row_bytes]
                .copy_from_slice(&src[y * s_stride..y * s_stride + row_bytes]);
        }
        return Ok(());
    }
    for dy in 0..dh {
        let sy0 = (dy * sh) / dh;
        let sy1 = (((dy + 1) * sh) / dh).max(sy0 + 1).min(sh);
        for dx in 0..dw {
            let sx0 = (dx * sw) / dw;
            let sx1 = (((dx + 1) * sw) / dw).max(sx0 + 1).min(sw);
            let px = average_box_pixel(src, s_stride, (sx0, sx1), (sy0, sy1));
            let out_off = (dy * dw + dx) * 4;
            dst[out_off..out_off + 4].copy_from_slice(&px);
        }
    }
    Ok(())
}

fn compute_scaled_edge(width: i32, height: i32, max_edge: i32) -> (i32, i32) {
    let longest = width.max(height);
    if longest <= max_edge {
        return (width, height);
    }
    let scale = f64::from(max_edge) / f64::from(longest);
    #[allow(clippy::cast_possible_truncation, reason = "Clamped to [1, max_edge]")]
    let sw = (f64::from(width) * scale)
        .round()
        .clamp(1.0, f64::from(max_edge)) as i32;
    #[allow(clippy::cast_possible_truncation, reason = "Clamped to [1, max_edge]")]
    let sh = (f64::from(height) * scale)
        .round()
        .clamp(1.0, f64::from(max_edge)) as i32;
    (sw, sh)
}

fn resolve_island_sub_color(pal: &PaletteResult) -> (u8, u8, u8) {
    if pal.is_monotone != 0 || pal.primary_a == 0 {
        return (180, 180, 180);
    }
    if pal.accent_a != 0 {
        return (pal.accent_r, pal.accent_g, pal.accent_b);
    }
    if pal.secondary_a != 0 {
        return (pal.secondary_r, pal.secondary_g, pal.secondary_b);
    }
    ensure_text_on_dark_bg(
        [pal.primary_r, pal.primary_g, pal.primary_b],
        [0, 0, 0],
        4.5,
    )
    .into()
}

/// Computes artwork fingerprint, Dynamic Island palette, and brightness dim in one pass.
///
/// # Errors
/// Returns [`VnCoreError`] if `src` dimensions or buffer bounds are invalid.
pub fn analyze_artwork_unified_with(
    src: &[u8],
    src_dims: [i32; 3],
    extract_fn: fn(&[u8], i32, i32, i32) -> PaletteResult,
) -> Result<UnifiedArtworkAnalysis, VnCoreError> {
    let _ = validate_src_plane(src, src_dims)?;
    let (fp_w, fp_h) = compute_scaled_edge(src_dims[0], src_dims[1], FP_MAX_EDGE);
    let mut buf64 = [0u8; (FP_MAX_EDGE as usize) * (FP_MAX_EDGE as usize) * 4];
    let fp_bytes = usize::try_from(fp_w * fp_h * 4).unwrap_or(0);
    downscale_bgra32_box(src, src_dims, &mut buf64[..fp_bytes], [fp_w, fp_h])?;
    let fingerprint =
        artwork_fingerprint_fnv1a(&buf64[..fp_bytes], [src_dims[0], src_dims[1]], [fp_w, fp_h]);

    let mut buf32 = [0u8; (DIM_SAMPLE_EDGE as usize) * (DIM_SAMPLE_EDGE as usize) * 4];
    downscale_bgra32_box(
        src,
        src_dims,
        &mut buf32,
        [DIM_SAMPLE_EDGE, DIM_SAMPLE_EDGE],
    )?;
    let brightness_dim = compute_brightness_dim(&buf32, DIM_SAMPLE_EDGE * DIM_SAMPLE_EDGE);

    let palette = artwork_palette(src, src_dims, extract_fn)?;
    let (sub_r, sub_g, sub_b) = resolve_island_sub_color(&palette);
    Ok(UnifiedArtworkAnalysis {
        fingerprint,
        brightness_dim,
        palette,
        resolved_sub_r: sub_r,
        resolved_sub_g: sub_g,
        resolved_sub_b: sub_b,
        _reserved: [0; 3],
    })
}

fn artwork_palette(
    src: &[u8],
    src_dims: [i32; 3],
    extract_fn: fn(&[u8], i32, i32, i32) -> PaletteResult,
) -> Result<PaletteResult, VnCoreError> {
    Ok(if src_dims[0] > 4 && src_dims[1] > 4 {
        let mut buf36 = [0u8; (PALETTE_SAMPLE_EDGE as usize) * (PALETTE_SAMPLE_EDGE as usize) * 4];
        downscale_bgra32_box(
            src,
            src_dims,
            &mut buf36,
            [PALETTE_SAMPLE_EDGE, PALETTE_SAMPLE_EDGE],
        )?;
        extract_fn(
            &buf36,
            PALETTE_SAMPLE_EDGE,
            PALETTE_SAMPLE_EDGE,
            PALETTE_SAMPLE_EDGE * 4,
        )
    } else {
        PaletteResult::default()
    })
}

/// Downscales `src` into `dst` and applies separable box blur + darkening in one call.
///
/// # Errors
/// Returns [`VnCoreError`] when dimensions, radius, or buffer sizes are invalid.
pub fn downscale_fast_blur_bgra32(
    src: &[u8],
    src_dims: [i32; 3],
    dst: &mut [u8],
    params: &DownscaleBlurParams,
) -> Result<(), VnCoreError> {
    let needed = usize::try_from(params.dst_width)
        .ok()
        .and_then(|w| usize::try_from(params.dst_height).ok().map(|h| (w, h)))
        .and_then(|(w, h)| w.checked_mul(h)?.checked_mul(4))
        .ok_or(VnCoreError::InvalidArg("invalid blur target size"))?;
    downscale_bgra32_box(
        src,
        src_dims,
        &mut dst[..needed],
        [params.dst_width, params.dst_height],
    )?;
    let mut scratch = vec![0u8; needed];
    fast_blur_bgra32(
        &mut dst[..needed],
        &mut scratch,
        FastBlurParams {
            width: params.dst_width,
            height: params.dst_height,
            radius: params.bg_radius,
            passes: params.passes,
            darken_factor: params.bg_darken,
        },
    )
}

/// Downscales `src` into `dst` and applies subject-aware two-layer blur in one call.
///
/// # Errors
/// Returns [`VnCoreError`] when dimensions, radii, or buffer sizes are invalid.
pub fn downscale_subject_blur_bgra32(
    src: &[u8],
    src_dims: [i32; 3],
    dst: &mut [u8],
    params: &DownscaleBlurParams,
) -> Result<(), VnCoreError> {
    let needed = usize::try_from(params.dst_width)
        .ok()
        .and_then(|w| usize::try_from(params.dst_height).ok().map(|h| (w, h)))
        .and_then(|(w, h)| w.checked_mul(h)?.checked_mul(4))
        .ok_or(VnCoreError::InvalidArg("invalid subject blur size"))?;
    downscale_bgra32_box(
        src,
        src_dims,
        &mut dst[..needed],
        [params.dst_width, params.dst_height],
    )?;
    let mut sub_layer = vec![0u8; needed];
    let mut scratch = vec![0u8; needed];
    subject_blur_bgra32(
        &mut dst[..needed],
        &mut sub_layer,
        &mut scratch,
        SubjectBlurParams {
            width: params.dst_width,
            height: params.dst_height,
            stride: params.dst_width * 4,
            center_x: params.subject_rect[0],
            center_y: params.subject_rect[1],
            sub_width: params.subject_rect[2],
            sub_height: params.subject_rect[3],
            bg_radius: params.bg_radius,
            sub_radius: params.sub_radius,
            bg_darken: params.bg_darken,
            sub_brighten: params.sub_brighten,
        },
    )
}

/// Downscales `src` into `dst` and applies dark-lyrics background brightening in one call.
///
/// # Errors
/// Returns [`VnCoreError`] when dimensions or buffer sizes are invalid.
pub fn downscale_lyrics_brighten_bgra32(
    src: &[u8],
    src_dims: [i32; 3],
    dst: &mut [u8],
    dst_dims: [i32; 2],
) -> Result<bool, VnCoreError> {
    let needed = usize::try_from(dst_dims[0])
        .ok()
        .and_then(|w| usize::try_from(dst_dims[1]).ok().map(|h| (w, h)))
        .and_then(|(w, h)| w.checked_mul(h)?.checked_mul(4))
        .ok_or(VnCoreError::InvalidArg("invalid lyrics backdrop size"))?;
    downscale_bgra32_box(src, src_dims, &mut dst[..needed], dst_dims)?;
    Ok(brighten_lyrics_in_place(&mut dst[..needed]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imaging::palette::extract_advanced_palette;

    #[test]
    fn unified_analysis_extracts_palette_dim_and_hash_in_one_pass() {
        let mut pixels = vec![0u8; 80 * 40 * 4];
        for y in 0..40 {
            for x in 0..80 {
                let off = (y * 80 + x) * 4;
                if x < 40 {
                    pixels[off..off + 4].copy_from_slice(&[20, 80, 235, 255]);
                } else {
                    pixels[off..off + 4].copy_from_slice(&[230, 60, 20, 255]);
                }
            }
        }
        let out =
            analyze_artwork_unified_with(&pixels, [80, 40, 320], extract_advanced_palette).unwrap();
        assert_ne!(out.fingerprint, 0);
        assert_eq!(out.palette.is_monotone, 0);
        assert!(out.brightness_dim >= 0.0);
    }

    #[test]
    fn downscale_fast_blur_produces_valid_output() {
        let src = vec![200u8; 64 * 64 * 4];
        let mut dst = vec![0u8; 32 * 32 * 4];
        let params = DownscaleBlurParams {
            dst_width: 32,
            dst_height: 32,
            bg_radius: 4,
            sub_radius: 0,
            passes: 3,
            bg_darken: 0.96,
            sub_brighten: 1.0,
            subject_rect: [0.5, 0.5, 0.4, 0.4],
        };
        downscale_fast_blur_bgra32(&src, [64, 64, 256], &mut dst, &params).unwrap();
        assert!(dst[0] > 180 && dst[0] < 200);
        assert_eq!(dst[3], 200);
    }
}
