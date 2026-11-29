//! Pure safe pixel-format conversion kernels matching `WebcamPixelConverter.cpp` bit-for-bit.

use crate::error::VnCoreError;
use crate::webcam::{MAX_PIXELS, WebcamAlphaMode};

/// Premultiplies one color channel `channel` by `alpha` using `(c * a + 127) / 255`.
///
/// Exact identity with the AVX2 `Premultiply16` kernel `(x + 1 + (x >> 8)) >> 8` for `x = c * a + 127`.
#[inline]
#[must_use]
pub const fn premultiply_channel(channel: u8, alpha: u8) -> u8 {
    let prod = (channel as u32) * (alpha as u32) + 127;
    let approx = (prod + 1 + (prod >> 8)) >> 8;
    #[allow(
        clippy::cast_possible_truncation,
        reason = "max input 255*255+127=65152 yields 255 <= u8::MAX"
    )]
    {
        approx as u8
    }
}

/// Converts a single BT.601 limited-range `(luma, chroma_u, chroma_v)` triple into `[B, G, R, 255]`.
#[inline]
#[must_use]
pub fn write_yuv_bt601(luma: u8, chroma_u: u8, chroma_v: u8) -> [u8; 4] {
    let lum = 298 * (i32::from(luma) - 16);
    let blue_diff = i32::from(chroma_u) - 128;
    let red_diff = i32::from(chroma_v) - 128;
    let blue = clamp_u8((lum + 516 * blue_diff + 128) >> 8);
    let green = clamp_u8((lum - 100 * blue_diff - 208 * red_diff + 128) >> 8);
    let red = clamp_u8((lum + 409 * red_diff + 128) >> 8);
    [blue, green, red, 255]
}

#[inline]
fn clamp_u8(val: i32) -> u8 {
    u8::try_from(val.clamp(0, 255)).unwrap_or(0)
}

/// Converts an RGB/BGR buffer in place into premultiplied or opaque `BGRA8`.
///
/// Trailing bytes shorter than one 4-byte pixel are preserved untouched, matching C++.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `pixels.len() > i32::MAX as usize`.
pub fn convert_rgb_in_place(
    pixels: &mut [u8],
    is_rgba: bool,
    alpha_mode: i32,
) -> Result<(), VnCoreError> {
    if i32::try_from(pixels.len()).is_err() {
        return Err(VnCoreError::InvalidArg("pixel buffer exceeds i32::MAX"));
    }
    let mode = WebcamAlphaMode::from_raw(alpha_mode);
    if !is_rgba
        && !matches!(
            mode,
            Some(WebcamAlphaMode::Straight | WebcamAlphaMode::Ignore)
        )
    {
        return Ok(());
    }
    match (is_rgba, mode) {
        (true, Some(WebcamAlphaMode::Ignore)) => rgb_loop_swap_opaque(pixels),
        (true, Some(WebcamAlphaMode::Straight)) => rgb_loop_swap_premul(pixels),
        (true, _) => rgb_loop_swap_only(pixels),
        (false, Some(WebcamAlphaMode::Ignore)) => rgb_loop_opaque(pixels),
        (false, Some(WebcamAlphaMode::Straight)) => rgb_loop_premul(pixels),
        (false, _) => {}
    }
    Ok(())
}

fn rgb_loop_swap_opaque(pixels: &mut [u8]) {
    let (chunks, _) = pixels.as_chunks_mut::<4>();
    for px in chunks {
        px.swap(0, 2);
        px[3] = 255;
    }
}

fn rgb_loop_swap_premul(pixels: &mut [u8]) {
    let (chunks, _) = pixels.as_chunks_mut::<4>();
    for px in chunks {
        let alpha = px[3];
        let blue = premultiply_channel(px[2], alpha);
        let green = premultiply_channel(px[1], alpha);
        let red = premultiply_channel(px[0], alpha);
        px[0] = blue;
        px[1] = green;
        px[2] = red;
    }
}

fn rgb_loop_swap_only(pixels: &mut [u8]) {
    let (chunks, _) = pixels.as_chunks_mut::<4>();
    for px in chunks {
        px.swap(0, 2);
    }
}

fn rgb_loop_opaque(pixels: &mut [u8]) {
    let (chunks, _) = pixels.as_chunks_mut::<4>();
    for px in chunks {
        px[3] = 255;
    }
}

fn rgb_loop_premul(pixels: &mut [u8]) {
    let (chunks, _) = pixels.as_chunks_mut::<4>();
    for px in chunks {
        let alpha = px[3];
        px[0] = premultiply_channel(px[0], alpha);
        px[1] = premultiply_channel(px[1], alpha);
        px[2] = premultiply_channel(px[2], alpha);
    }
}

/// Expands `pixel_count` bytes of `Gray8` into `BGRA8` (`[v, v, v, 255]`).
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `pixel_count > MAX_PIXELS as usize` or slices are too small.
pub fn convert_gray8_to_bgra8(
    src: &[u8],
    pixel_count: usize,
    dst: &mut [u8],
) -> Result<(), VnCoreError> {
    let dst_bytes = validate_pixel_count_and_dst(pixel_count, dst)?;
    if src.len() < pixel_count {
        return Err(VnCoreError::InvalidArg("gray8 source slice too small"));
    }
    let (dst_chunks, _) = dst[..dst_bytes].as_chunks_mut::<4>();
    for (&val, out) in src[..pixel_count].iter().zip(dst_chunks) {
        *out = [val, val, val, 255];
    }
    Ok(())
}

/// Converts a contiguous `NV12` image (`Y` plane followed by interleaved `UV` plane) to `BGRA8`.
///
/// Requires positive, even `width` and `height` with `width * height <= MAX_PIXELS`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on odd/non-positive/overflowing dimensions or undersized slices.
pub fn convert_nv12_to_bgra8(
    src: &[u8],
    width: i32,
    height: i32,
    dst: &mut [u8],
) -> Result<(), VnCoreError> {
    let (w, pixels) = validate_nv12_dimensions(width, height)?;
    let required_src = pixels + pixels / 2;
    let required_dst = pixels * 4;
    if src.len() < required_src || dst.len() < required_dst {
        return Err(VnCoreError::InvalidArg("nv12 buffer too small"));
    }
    let (y_plane, uv_plane) = src[..required_src].split_at(pixels);
    for (row_idx, (luma_row, dst_row)) in y_plane
        .chunks_exact(w)
        .zip(dst[..required_dst].chunks_exact_mut(w * 4))
        .enumerate()
    {
        let chroma_row_start = (row_idx >> 1) * w;
        let chroma_row = &uv_plane[chroma_row_start..chroma_row_start + w];
        convert_nv12_row(luma_row, chroma_row, dst_row);
    }
    Ok(())
}

/// Converts one luma row and corresponding chroma row of an `NV12` frame into `BGRA8`.
pub(crate) fn convert_nv12_row(luma_row: &[u8], chroma_row: &[u8], dst_row: &mut [u8]) {
    let (luma_pairs, _) = luma_row.as_chunks::<2>();
    let (uv_pairs, _) = chroma_row.as_chunks::<2>();
    let (out_pairs, _) = dst_row.as_chunks_mut::<8>();
    for ((&[y0, y1], &[u, v]), out_pair) in luma_pairs.iter().zip(uv_pairs).zip(out_pairs) {
        let p0 = write_yuv_bt601(y0, u, v);
        let p1 = write_yuv_bt601(y1, u, v);
        out_pair[..4].copy_from_slice(&p0);
        out_pair[4..].copy_from_slice(&p1);
    }
}

fn validate_nv12_dimensions(width: i32, height: i32) -> Result<(usize, usize), VnCoreError> {
    if width <= 0 || height <= 0 || (width & 1) != 0 || (height & 1) != 0 {
        return Err(VnCoreError::InvalidArg(
            "nv12 requires positive even width and height",
        ));
    }
    let total = i64::from(width) * i64::from(height);
    if total > i64::from(MAX_PIXELS) {
        return Err(VnCoreError::InvalidArg("nv12 dimensions exceed MAX_PIXELS"));
    }
    let w = usize::try_from(width).map_err(|_| VnCoreError::InvalidArg("invalid width"))?;
    let pixels = usize::try_from(total).map_err(|_| VnCoreError::InvalidArg("invalid pixels"))?;
    Ok((w, pixels))
}

/// Converts `pixel_count` packed `YUY2` pixels (`Y0, U, Y1, V`) into `BGRA8`.
///
/// An odd trailing pixel reads `[Y0, U]` and substitutes `V = 128`, matching `WebcamPixelConverter.cpp`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `pixel_count > MAX_PIXELS as usize` or buffers are too small.
pub fn convert_yuy2_to_bgra8(
    src: &[u8],
    pixel_count: usize,
    dst: &mut [u8],
) -> Result<(), VnCoreError> {
    let dst_bytes = validate_pixel_count_and_dst(pixel_count, dst)?;
    let src_bytes = pixel_count
        .checked_mul(2)
        .ok_or(VnCoreError::InvalidArg("yuy2 source byte overflow"))?;
    if src.len() < src_bytes {
        return Err(VnCoreError::InvalidArg("yuy2 source slice too small"));
    }
    let pair_count = pixel_count / 2;
    let pair_src_bytes = pair_count * 4;
    let pair_dst_bytes = pair_count * 8;
    let (src_pairs, _) = src[..pair_src_bytes].as_chunks::<4>();
    let (dst_pairs, _) = dst[..pair_dst_bytes].as_chunks_mut::<8>();
    for (&[y0, u, y1, v], out) in src_pairs.iter().zip(dst_pairs) {
        out[..4].copy_from_slice(&write_yuv_bt601(y0, u, v));
        out[4..].copy_from_slice(&write_yuv_bt601(y1, u, v));
    }
    if pixel_count % 2 == 1 {
        let luma = src[pair_src_bytes];
        let chroma_u = src[pair_src_bytes + 1];
        dst[pair_dst_bytes..dst_bytes].copy_from_slice(&write_yuv_bt601(luma, chroma_u, 128));
    }
    Ok(())
}

/// Converts `pixel_count` packed 24-bit `RGB24` or `BGR24` pixels into opaque `BGRA8`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `pixel_count > MAX_PIXELS as usize` or buffers are too small.
pub fn convert_rgb24_to_bgra8(
    src: &[u8],
    pixel_count: usize,
    is_bgr: bool,
    dst: &mut [u8],
) -> Result<(), VnCoreError> {
    let dst_bytes = validate_pixel_count_and_dst(pixel_count, dst)?;
    let src_bytes = pixel_count
        .checked_mul(3)
        .ok_or(VnCoreError::InvalidArg("rgb24 source byte overflow"))?;
    if src.len() < src_bytes {
        return Err(VnCoreError::InvalidArg("rgb24 source slice too small"));
    }
    let (src_px, _) = src[..src_bytes].as_chunks::<3>();
    let (dst_px, _) = dst[..dst_bytes].as_chunks_mut::<4>();
    for (&[c0, c1, c2], out) in src_px.iter().zip(dst_px) {
        *out = if is_bgr {
            [c0, c1, c2, 255]
        } else {
            [c2, c1, c0, 255]
        };
    }
    Ok(())
}

fn validate_pixel_count_and_dst(pixel_count: usize, dst: &[u8]) -> Result<usize, VnCoreError> {
    let max_pixels = usize::try_from(MAX_PIXELS).unwrap_or(0);
    if pixel_count > max_pixels {
        return Err(VnCoreError::InvalidArg("pixel count exceeds MAX_PIXELS"));
    }
    let dst_bytes = pixel_count
        .checked_mul(4)
        .ok_or(VnCoreError::InvalidArg("destination byte count overflow"))?;
    if dst.len() < dst_bytes {
        return Err(VnCoreError::InvalidArg("destination slice too small"));
    }
    Ok(dst_bytes)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn premultiply_channel_matches_exact_division_for_all_u8_pairs() {
        for c in 0u8..=255 {
            for a in 0u8..=255 {
                let exact = u8::try_from((u16::from(c) * u16::from(a) + 127) / 255).unwrap();
                assert_eq!(premultiply_channel(c, a), exact, "c={c} a={a}");
            }
        }
    }

    #[test]
    fn rgb24_and_bgr24_convert_correctly_and_reject_oversized() {
        let rgb = [10u8, 20, 30, 40, 50, 60];
        let mut dst = [0u8; 8];
        convert_rgb24_to_bgra8(&rgb, 2, false, &mut dst).unwrap();
        assert_eq!(dst, [30, 20, 10, 255, 60, 50, 40, 255]);
        convert_rgb24_to_bgra8(&rgb, 2, true, &mut dst).unwrap();
        assert_eq!(dst, [10, 20, 30, 255, 40, 50, 60, 255]);

        let max_plus_one = usize::try_from(MAX_PIXELS).unwrap() + 1;
        assert!(convert_rgb24_to_bgra8(&rgb, max_plus_one, false, &mut dst).is_err());
        assert!(convert_rgb24_to_bgra8(&rgb, 3, false, &mut dst).is_err());
    }

    #[test]
    fn yuy2_odd_pixel_uses_neutral_v128() {
        let src = [100u8, 80];
        let mut dst = [0u8; 4];
        convert_yuy2_to_bgra8(&src, 1, &mut dst).unwrap();
        assert_eq!(dst, write_yuv_bt601(100, 80, 128));
    }

    #[test]
    fn nv12_rejects_odd_and_overflow_dimensions() {
        let buf = [0u8; 64];
        let mut dst = [0u8; 64];
        assert!(convert_nv12_to_bgra8(&buf, 3, 2, &mut dst).is_err());
        assert!(convert_nv12_to_bgra8(&buf, 2, 3, &mut dst).is_err());
        assert!(convert_nv12_to_bgra8(&buf, 0, 2, &mut dst).is_err());
        assert!(convert_nv12_to_bgra8(&buf, 65536, 8192, &mut dst).is_err());
    }

    proptest! {
        #![proptest_config(crate::webcam::miri_safe_proptest_config())]

        #[test]
        fn rgb_in_place_preserves_trailing_unaligned_bytes(
            mut buf in prop::collection::vec(any::<u8>(), 0..96),
            is_rgba in any::<bool>(),
            alpha_mode in -1i32..4,
        ) {
            let tail_start = (buf.len() / 4) * 4;
            let expected_tail = buf[tail_start..].to_vec();
            convert_rgb_in_place(&mut buf, is_rgba, alpha_mode).unwrap();
            prop_assert_eq!(&buf[tail_start..], expected_tail.as_slice());
            if alpha_mode == 2 {
                let (chunks, _) = buf.as_chunks::<4>();
                for px in chunks {
                    prop_assert_eq!(px[3], 255);
                }
            }
        }

        #[test]
        fn gray8_sets_equal_rgb_and_opaque_alpha(
            src in prop::collection::vec(any::<u8>(), 0..64),
        ) {
            let mut dst = vec![0xAAu8; src.len() * 4];
            convert_gray8_to_bgra8(&src, src.len(), &mut dst).unwrap();
            let (chunks, _) = dst.as_chunks::<4>();
            for (&g, px) in src.iter().zip(chunks) {
                prop_assert_eq!(px, &[g, g, g, 255]);
            }
        }

        #[test]
        fn yuy2_always_outputs_opaque_alpha_for_even_and_odd_counts(
            pixel_count in 0usize..48,
            fill in prop::collection::vec(any::<u8>(), 96),
        ) {
            let src = &fill[..pixel_count * 2];
            let mut dst = vec![0u8; pixel_count * 4];
            convert_yuy2_to_bgra8(src, pixel_count, &mut dst).unwrap();
            let (chunks, _) = dst.as_chunks::<4>();
            for px in chunks {
                prop_assert_eq!(px[3], 255);
            }
        }

        #[test]
        fn nv12_always_outputs_opaque_alpha(
            half_w in 1i32..10,
            half_h in 1i32..10,
            seed in any::<u8>(),
        ) {
            let w = half_w * 2;
            let h = half_h * 2;
            let pixels = usize::try_from(w * h).unwrap();
            let src = vec![seed; pixels + pixels / 2];
            let mut dst = vec![0u8; pixels * 4];
            convert_nv12_to_bgra8(&src, w, h, &mut dst).unwrap();
            let (chunks, _) = dst.as_chunks::<4>();
            for px in chunks {
                prop_assert_eq!(px[3], 255);
            }
        }
    }
}
