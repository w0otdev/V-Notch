//! Pure-Rust bounded image preview decode, header DPI parse, crop/resize, PNG encode, and pixel SHA-256.

use std::io::Cursor;

use image::codecs::png::{CompressionType, FilterType as PngFilterType, PngEncoder};
use image::imageops::FilterType;
use image::{ColorType, ImageEncoder, ImageReader};
use sha2::{Digest, Sha256};
use zeroize::Zeroize;

use crate::error::VnCoreError;

/// Default preview edge in pixels (`420`).
pub const PREVIEW_EDGE: u32 = 420;
/// Maximum preview target edge (`4096`).
pub const MAX_PREVIEW_EDGE: u32 = 4096;
/// Maximum pixel count for preview decode (`64 MP`).
pub const MAX_PREVIEW_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum pixel count for drop PNG re-encode (`32 MP`).
pub const MAX_DROP_PIXELS: u64 = 32_000_000;
/// Maximum single dimension for preview decode (`65535`).
pub const MAX_IMAGE_DIM: u32 = 65_535;
/// Byte size of the `[width, height, dpi_x_milli, dpi_y_milli]` header prepended by [`decode_card_thumbnail_frame`].
pub const THUMB_FRAME_HEADER_BYTES: usize = 16;

/// Metadata returned by [`decode_preview_bgra`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewMetadata {
    /// Cropped preview width in pixels.
    pub width: i32,
    /// Cropped preview height in pixels.
    pub height: i32,
    /// Horizontal DPI (`96.0` fallback).
    pub dpi_x: f64,
    /// Vertical DPI (`96.0` fallback).
    pub dpi_y: f64,
}

/// Target dimensions & sensitivity flag for [`decode_preview_bgra`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PreviewDecodeOptions {
    /// Target width (`0` = aspect-preserving default).
    pub target_width: i32,
    /// Target height (`0` = aspect-preserving default).
    pub target_height: i32,
    /// When `true`, scrubs intermediate decoded RGBA buffers before returning.
    pub is_personal: bool,
}

/// Raw `BGRA8` buffer dimensions for [`encode_bgra32_to_png`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgraImageDims {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Source row stride in bytes (`>= width * 4`).
    pub stride: usize,
}

fn compute_preview_output_size(
    (w, h): (u32, u32),
    opts: PreviewDecodeOptions,
    (dpi_x, dpi_y): (f64, f64),
) -> (u32, u32) {
    let edge = compute_preview_edge(w, h, opts.target_width, opts.target_height);
    let (scaled_w, scaled_h) = compute_scaled_size(w, h, edge);
    let (_, _, out_w, out_h) = compute_uniform_to_fill_crop(
        (scaled_w, scaled_h),
        (opts.target_width, opts.target_height),
        dpi_x,
        dpi_y,
    );
    (out_w, out_h)
}

/// Decodes `encoded` into `BGRA8` preview pixels written into `out_bgra`, returning [`PreviewMetadata`].
///
/// Enforces `<= 65535` dimensions and `<= 256 MP` BEFORE allocating decoded pixel buffers.
///
/// # Errors
/// Returns [`VnCoreError`] on invalid image data, oversized dimensions, or insufficient `out_bgra`.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "out_w and out_h are <= 4096"
)]
pub fn decode_preview_bgra(
    encoded: &[u8],
    opts: PreviewDecodeOptions,
    out_bgra: &mut [u8],
) -> Result<PreviewMetadata, VnCoreError> {
    let (dpi_x, dpi_y) = extract_dpi_from_header(encoded);
    let mut decoded = decode_dynamic_bounded(encoded, MAX_PREVIEW_PIXELS)?;
    let (w, h) = (decoded.width(), decoded.height());
    let (out_w, out_h) = compute_preview_output_size((w, h), opts, (dpi_x, dpi_y));
    let needed_bytes = (out_w as usize) * (out_h as usize) * 4;
    if out_bgra.len() < needed_bytes {
        if opts.is_personal {
            zeroize_dynamic_image(&mut decoded);
        }
        return Err(VnCoreError::BufferTooSmall {
            required: u32::try_from(needed_bytes).unwrap_or(u32::MAX),
        });
    }
    let src_crop = compute_uniform_to_fill_crop(
        (w, h),
        (opts.target_width, opts.target_height),
        dpi_x,
        dpi_y,
    );
    let cropped = crop_decoded_dynamic_image(decoded, src_crop, opts.is_personal)?;
    let mut scaled = fast_resize_rgba(cropped, (out_w, out_h), opts.is_personal);
    copy_rgba_crop_to_bgra(&scaled, (0, 0, out_w, out_h), out_bgra)?;
    if opts.is_personal {
        scaled.as_mut().zeroize();
    }
    Ok(PreviewMetadata {
        width: out_w as i32,
        height: out_h as i32,
        dpi_x,
        dpi_y,
    })
}

fn decode_dynamic_bounded(
    encoded: &[u8],
    max_pixels: u64,
) -> Result<image::DynamicImage, VnCoreError> {
    let reader = ImageReader::new(Cursor::new(encoded))
        .with_guessed_format()
        .map_err(|e| VnCoreError::Failure(format!("guess image format: {e}")))?;
    let format = reader
        .format()
        .ok_or_else(|| VnCoreError::Failure("unknown image format".to_owned()))?;
    let (w, h) = reader
        .into_dimensions()
        .map_err(|e| VnCoreError::Failure(format!("read image dimensions: {e}")))?;
    validate_dimensions(w, h, max_pixels)?;
    let decoded = ImageReader::with_format(Cursor::new(encoded), format)
        .decode()
        .map_err(|e| VnCoreError::Failure(format!("decode image: {e}")))?;
    if decoded.width() != w || decoded.height() != h {
        return Err(VnCoreError::InvalidArg(
            "decoded image dimensions mismatch header",
        ));
    }
    validate_dimensions(decoded.width(), decoded.height(), max_pixels)?;
    Ok(decoded)
}

fn dynamic_to_rgba_owned(mut decoded: image::DynamicImage, scrub_source: bool) -> image::RgbaImage {
    if let image::DynamicImage::ImageRgba8(img) = &mut decoded {
        std::mem::take(img)
    } else {
        let converted = decoded.to_rgba8();
        if scrub_source {
            zeroize_dynamic_image(&mut decoded);
        }
        converted
    }
}

fn decode_rgba_bounded(
    encoded: &[u8],
    max_pixels: u64,
    scrub_source: bool,
) -> Result<image::RgbaImage, VnCoreError> {
    let decoded = decode_dynamic_bounded(encoded, max_pixels)?;
    Ok(dynamic_to_rgba_owned(decoded, scrub_source))
}

fn zeroize_dynamic_image(decoded: &mut image::DynamicImage) {
    match decoded {
        image::DynamicImage::ImageLuma8(buf) => buf.as_mut().zeroize(),
        image::DynamicImage::ImageLumaA8(buf) => buf.as_mut().zeroize(),
        image::DynamicImage::ImageRgb8(buf) => buf.as_mut().zeroize(),
        image::DynamicImage::ImageRgba8(buf) => buf.as_mut().zeroize(),
        image::DynamicImage::ImageLuma16(buf) => buf.as_mut().zeroize(),
        image::DynamicImage::ImageLumaA16(buf) => buf.as_mut().zeroize(),
        image::DynamicImage::ImageRgb16(buf) => buf.as_mut().zeroize(),
        image::DynamicImage::ImageRgba16(buf) => buf.as_mut().zeroize(),
        image::DynamicImage::ImageRgb32F(buf) => buf.as_mut().zeroize(),
        image::DynamicImage::ImageRgba32F(buf) => buf.as_mut().zeroize(),
        _ => {}
    }
}

fn checked_crop_bounds(
    img_size: (u32, u32),
    crop: (u32, u32, u32, u32),
    channels: usize,
    raw_len: usize,
) -> Result<usize, VnCoreError> {
    let (img_w, img_h) = img_size;
    let (cx, cy, cw, ch) = crop;
    let Some(end_x) = cx.checked_add(cw) else {
        return Err(VnCoreError::InvalidArg("crop x overflow"));
    };
    let Some(end_y) = cy.checked_add(ch) else {
        return Err(VnCoreError::InvalidArg("crop y overflow"));
    };
    if cw == 0 || ch == 0 || end_x > img_w || end_y > img_h {
        return Err(VnCoreError::InvalidArg("crop bounds exceed decoded image"));
    }
    let src_stride = (img_w as usize)
        .checked_mul(channels)
        .ok_or(VnCoreError::InvalidArg("image stride overflow"))?;
    let expected_raw = src_stride
        .checked_mul(img_h as usize)
        .ok_or(VnCoreError::InvalidArg("image size overflow"))?;
    if raw_len < expected_raw {
        return Err(VnCoreError::InvalidArg("decoded pixel buffer truncated"));
    }
    Ok(src_stride)
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "2x2 average of u8 values is <= 255"
)]
fn avg_2x2_rgba(top: [u8; 8], bot: [u8; 8]) -> [u8; 4] {
    std::array::from_fn(|c| {
        let sum =
            u16::from(top[c]) + u16::from(top[c + 4]) + u16::from(bot[c]) + u16::from(bot[c + 4]);
        ((sum + 2) >> 2) as u8
    })
}

fn downsample_row0_in_place(buf: &mut [u8], src_stride: usize, out_w: usize) {
    let (row0, rest) = buf.split_at_mut(src_stride);
    let row1 = &rest[..out_w * 8];
    for (x, &bot) in row1.as_chunks::<8>().0.iter().enumerate() {
        let s = x * 8;
        let top = [
            row0[s],
            row0[s + 1],
            row0[s + 2],
            row0[s + 3],
            row0[s + 4],
            row0[s + 5],
            row0[s + 6],
            row0[s + 7],
        ];
        let d = x * 4;
        row0[d..d + 4].copy_from_slice(&avg_2x2_rgba(top, bot));
    }
}

fn box_downsample_2x_in_place(
    buf: &mut Vec<u8>,
    (src_w, src_h): (usize, usize),
    scrub_tail: bool,
) -> (usize, usize) {
    let out_w = (src_w / 2).max(1);
    let out_h = (src_h / 2).max(1);
    let src_stride = src_w * 4;
    let dst_stride = out_w * 4;
    downsample_row0_in_place(buf, src_stride, out_w);
    for y in 1..out_h {
        let r0_start = (y * 2) * src_stride;
        let (head, tail) = buf.split_at_mut(r0_start);
        let dst_row = &mut head[y * dst_stride..(y + 1) * dst_stride];
        let row0 = &tail[..out_w * 8];
        let row1 = &tail[src_stride..src_stride + out_w * 8];
        for ((dst, &top), &bot) in dst_row
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(row0.as_chunks::<8>().0)
            .zip(row1.as_chunks::<8>().0)
        {
            *dst = avg_2x2_rgba(top, bot);
        }
    }
    let new_len = out_w * out_h * 4;
    if scrub_tail {
        buf[new_len..].zeroize();
    }
    buf.truncate(new_len);
    (out_w, out_h)
}

fn fast_resize_rgba(
    cur: image::RgbaImage,
    scaled_size: (u32, u32),
    scrub_intermediates: bool,
) -> image::RgbaImage {
    let (scaled_w, scaled_h) = scaled_size;
    let (mut w, mut h) = cur.dimensions();
    let mut buf = cur.into_raw();
    while w >= scaled_w.saturating_mul(2) && h >= scaled_h.saturating_mul(2) && w >= 4 && h >= 4 {
        let (next_w, next_h) =
            box_downsample_2x_in_place(&mut buf, (w as usize, h as usize), scrub_intermediates);
        #[allow(
            clippy::cast_possible_truncation,
            reason = "next_w/next_h <= MAX_IMAGE_DIM"
        )]
        {
            w = next_w as u32;
            h = next_h as u32;
        }
    }
    let mut cur = image::RgbaImage::from_raw(w, h, buf).unwrap_or_default();
    if cur.width() == scaled_w && cur.height() == scaled_h {
        return cur;
    }
    let resized = image::imageops::resize(&cur, scaled_w, scaled_h, FilterType::Triangle);
    if scrub_intermediates {
        cur.as_mut().zeroize();
    }
    resized
}

fn crop_rgba_region(
    mut img: image::RgbaImage,
    crop: (u32, u32, u32, u32),
    scrub_source: bool,
) -> Result<image::RgbaImage, VnCoreError> {
    let (cx, cy, cw, ch) = crop;
    if cx == 0 && cy == 0 && cw == img.width() && ch == img.height() {
        return Ok(img);
    }
    let src_stride = checked_crop_bounds(img.dimensions(), crop, 4, img.as_raw().len())?;
    let dst_stride = (cw as usize) * 4;
    let raw = img.as_raw();
    let mut sub = vec![0u8; dst_stride * (ch as usize)];
    for y in 0..ch as usize {
        let start = (cy as usize + y) * src_stride + (cx as usize) * 4;
        sub[y * dst_stride..(y + 1) * dst_stride].copy_from_slice(&raw[start..start + dst_stride]);
    }
    if scrub_source {
        img.as_mut().zeroize();
    }
    image::RgbaImage::from_raw(cw, ch, sub)
        .ok_or_else(|| VnCoreError::Failure("construct cropped rgba image".to_owned()))
}

fn compute_card_target_dims(crop_size: (u32, u32), target_size: (i32, i32)) -> (u32, u32) {
    let (cw, ch) = crop_size;
    let (tw, th) = target_size;
    let edge = if tw > 0 && th > 0 {
        u32::try_from(tw.max(th))
            .unwrap_or(PREVIEW_EDGE)
            .clamp(1, PREVIEW_EDGE)
    } else {
        PREVIEW_EDGE
    };
    compute_scaled_size(cw, ch, edge)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "Validated dimensions <= 420 and DPI milli fits in i32"
)]
fn pack_pbgra_frame(img: &image::RgbaImage, dpi: (f64, f64)) -> Vec<u8> {
    let w = img.width() as usize;
    let h = img.height() as usize;
    let pixel_bytes = w * h * 4;
    let mut frame = vec![0u8; THUMB_FRAME_HEADER_BYTES + pixel_bytes];
    let horiz_dpi = (dpi.0.clamp(1.0, 9600.0) * 1000.0).round() as i32;
    let vert_dpi = (dpi.1.clamp(1.0, 9600.0) * 1000.0).round() as i32;
    frame[0..4].copy_from_slice(&(w as i32).to_le_bytes());
    frame[4..8].copy_from_slice(&(h as i32).to_le_bytes());
    frame[8..12].copy_from_slice(&horiz_dpi.to_le_bytes());
    frame[12..16].copy_from_slice(&vert_dpi.to_le_bytes());
    let stride = w * 4;
    for (src_row, dst_row) in img
        .as_raw()
        .chunks_exact(stride)
        .zip(frame[THUMB_FRAME_HEADER_BYTES..].chunks_exact_mut(stride))
    {
        premultiply_rgba_row_to_bgra(src_row, dst_row);
    }
    frame
}

fn extract_rgb8_crop(
    rgb: &image::RgbImage,
    crop: (u32, u32, u32, u32),
) -> Result<image::RgbaImage, VnCoreError> {
    let (cx, cy, cw, ch) = crop;
    let src_stride = checked_crop_bounds(rgb.dimensions(), crop, 3, rgb.as_raw().len())?;
    let raw = rgb.as_raw();
    let mut out = vec![0u8; (cw as usize) * (ch as usize) * 4];
    let dst_stride = (cw as usize) * 4;
    for y in 0..ch as usize {
        let src_start = (cy as usize + y) * src_stride + (cx as usize) * 3;
        let src_row = &raw[src_start..src_start + (cw as usize) * 3];
        let dst_row = &mut out[y * dst_stride..(y + 1) * dst_stride];
        for (s, d) in src_row
            .as_chunks::<3>()
            .0
            .iter()
            .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
        {
            d[0] = s[0];
            d[1] = s[1];
            d[2] = s[2];
            d[3] = 255;
        }
    }
    image::RgbaImage::from_raw(cw, ch, out)
        .ok_or_else(|| VnCoreError::Failure("construct rgb8 crop image".to_owned()))
}

fn crop_decoded_dynamic_image(
    mut decoded: image::DynamicImage,
    crop: (u32, u32, u32, u32),
    scrub_source: bool,
) -> Result<image::RgbaImage, VnCoreError> {
    match &mut decoded {
        image::DynamicImage::ImageRgba8(img) => {
            crop_rgba_region(std::mem::take(img), crop, scrub_source)
        }
        image::DynamicImage::ImageRgb8(rgb) => {
            let cropped = extract_rgb8_crop(rgb, crop)?;
            if scrub_source {
                rgb.as_mut().zeroize();
            }
            Ok(cropped)
        }
        other => {
            let (cx, cy, cw, ch) = crop;
            let is_full = cx == 0 && cy == 0 && cw == other.width() && ch == other.height();
            let converted = if is_full {
                other.to_rgba8()
            } else {
                let mut sub = other.crop_imm(cx, cy, cw, ch);
                let rgba = sub.to_rgba8();
                if scrub_source {
                    zeroize_dynamic_image(&mut sub);
                }
                rgba
            };
            if scrub_source {
                zeroize_dynamic_image(other);
            }
            Ok(converted)
        }
    }
}

/// Decodes an encoded image directly into a cropped, scaled PBGRA32 card thumbnail frame.
///
/// # Errors
/// Returns [`VnCoreError`] when the input image header or pixel stream cannot be decoded or exceeds [`MAX_PREVIEW_PIXELS`].
pub fn decode_card_thumbnail_frame(
    encoded: &[u8],
    opts: PreviewDecodeOptions,
) -> Result<Vec<u8>, VnCoreError> {
    let dpi = extract_dpi_from_header(encoded);
    let decoded = decode_dynamic_bounded(encoded, MAX_PREVIEW_PIXELS)?;
    let (w, h) = (decoded.width(), decoded.height());
    let crop = compute_uniform_to_fill_crop(
        (w, h),
        (opts.target_width, opts.target_height),
        dpi.0,
        dpi.1,
    );
    let cropped = crop_decoded_dynamic_image(decoded, crop, opts.is_personal)?;
    let out_dims =
        compute_card_target_dims((crop.2, crop.3), (opts.target_width, opts.target_height));
    let mut scaled = fast_resize_rgba(cropped, out_dims, opts.is_personal);
    let frame = pack_pbgra_frame(&scaled, dpi);
    if opts.is_personal {
        scaled.as_mut().zeroize();
    }
    Ok(frame)
}

/// Decodes and re-encodes an image (drop/attachment) to clean PNG bytes (`<= max_out_bytes`).
///
/// # Errors
/// Returns [`VnCoreError`] on corrupt image, `> 32 MP`, or encoded PNG exceeding `max_out_bytes`.
pub fn reencode_to_png(
    encoded: &[u8],
    max_pixels: u64,
    max_out_bytes: usize,
) -> Result<Vec<u8>, VnCoreError> {
    let mut rgba = decode_rgba_bounded(encoded, max_pixels, true)?;
    let (w, h) = rgba.dimensions();
    let mut out = Vec::with_capacity((w as usize).saturating_mul(h as usize).min(256 * 1024));
    let encode_res = PngEncoder::new(&mut out)
        .write_image(rgba.as_raw(), w, h, ColorType::Rgba8.into())
        .map_err(|e| VnCoreError::Failure(format!("encode png: {e}")));
    rgba.as_mut().zeroize();
    encode_res?;
    if out.len() > max_out_bytes {
        return Err(VnCoreError::LimitExceeded("encoded PNG exceeds max bytes"));
    }
    Ok(out)
}

fn swizzle_bgra_to_rgba(bgra: &[u8], row_bytes: usize, stride: usize, height: usize) -> Vec<u8> {
    let mut rgba = vec![0u8; row_bytes * height];
    for (src_row, dst_row) in bgra
        .chunks_exact(stride)
        .take(height)
        .zip(rgba.chunks_exact_mut(row_bytes))
    {
        for (src_px, dst_px) in src_row[..row_bytes]
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
        {
            dst_px[0] = src_px[2];
            dst_px[1] = src_px[1];
            dst_px[2] = src_px[0];
            dst_px[3] = src_px[3];
        }
    }
    rgba
}

/// Encodes raw `BGRA8` pixels (from WPF `BitmapSource`) to PNG bytes.
///
/// # Errors
/// Returns [`VnCoreError`] on invalid dimensions/stride, `> 32 MP`, or size > `max_out_bytes`.
pub fn encode_bgra32_to_png(
    bgra: &[u8],
    dims: BgraImageDims,
    max_out_bytes: usize,
) -> Result<Vec<u8>, VnCoreError> {
    validate_dimensions(dims.width, dims.height, MAX_DROP_PIXELS)?;
    let row_bytes = (dims.width as usize) * 4;
    let height = dims.height as usize;
    let needed = dims
        .stride
        .checked_mul(height)
        .ok_or(VnCoreError::InvalidArg("stride * height overflow"))?;
    if dims.stride < row_bytes || bgra.len() < needed {
        return Err(VnCoreError::InvalidArg(
            "BGRA buffer smaller than stride * height",
        ));
    }
    let rgba = swizzle_bgra_to_rgba(bgra, row_bytes, dims.stride, height);
    let mut out = Vec::with_capacity((row_bytes * height) / 4);
    PngEncoder::new_with_quality(&mut out, CompressionType::Fast, PngFilterType::Sub)
        .write_image(&rgba, dims.width, dims.height, ColorType::Rgba8.into())
        .map_err(|e| VnCoreError::Failure(format!("encode bgra png: {e}")))?;
    if out.len() > max_out_bytes {
        return Err(VnCoreError::LimitExceeded("encoded PNG exceeds max bytes"));
    }
    Ok(out)
}

/// Decodes and scales an image attachment to `<= max_edge` PNG bytes for preview storage.
///
/// # Errors
/// Returns [`VnCoreError`] on corrupt or oversized image.
pub fn create_attachment_preview_png(
    encoded: &[u8],
    max_edge: u32,
) -> Result<Vec<u8>, VnCoreError> {
    let rgba = decode_rgba_bounded(encoded, MAX_PREVIEW_PIXELS, false)?;
    let (w, h) = rgba.dimensions();
    let (out_w, out_h) = compute_scaled_size(w, h, max_edge);
    let scaled = fast_resize_rgba(rgba, (out_w, out_h), false);
    let mut out = Vec::with_capacity(((out_w as usize) * (out_h as usize)).min(256 * 1024));
    PngEncoder::new_with_quality(&mut out, CompressionType::Fast, PngFilterType::Sub)
        .write_image(scaled.as_raw(), out_w, out_h, ColorType::Rgba8.into())
        .map_err(|e| VnCoreError::Failure(format!("encode preview png: {e}")))?;
    Ok(out)
}

/// Computes `vn_clipboard_hash_image` (`[w_le, h_le] || PBGRA32 pixels`) SHA-256 from encoded bytes.
///
/// # Errors
/// Returns [`VnCoreError`] if the image cannot be decoded or exceeds dimension caps.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "Validated width and height are <= MAX_IMAGE_DIM (65535)"
)]
pub fn hash_encoded_image_sha256(encoded: &[u8]) -> Result<[u8; 32], VnCoreError> {
    let rgba = decode_rgba_bounded(encoded, MAX_PREVIEW_PIXELS, false)?;
    let (w, h) = rgba.dimensions();
    let row_bytes = (w as usize) * 4;
    let total_bytes = row_bytes * (h as usize);
    if rgba.as_raw().len() < total_bytes {
        return Err(VnCoreError::InvalidArg("decoded image buffer truncated"));
    }
    let mut hasher = Sha256::new();
    hasher.update((w as i32).to_le_bytes());
    hasher.update((h as i32).to_le_bytes());
    let mut pbgra_row = vec![0u8; row_bytes];
    for row in rgba.as_raw()[..total_bytes].chunks_exact(row_bytes) {
        premultiply_rgba_row_to_bgra(row, &mut pbgra_row);
        hasher.update(&pbgra_row);
    }
    Ok(hasher.finalize().into())
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Premultiplied channels stay <= 255"
)]
fn premultiply_rgba_row_to_bgra(rgba_row: &[u8], dst_row: &mut [u8]) {
    for (dst, px) in dst_row
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(rgba_row.as_chunks::<4>().0)
    {
        let a = u16::from(px[3]);
        if a == 255 {
            *dst = [px[2], px[1], px[0], 255];
        } else if a == 0 {
            dst.fill(0);
        } else {
            dst[0] = ((u16::from(px[2]) * a + 127) / 255) as u8;
            dst[1] = ((u16::from(px[1]) * a + 127) / 255) as u8;
            dst[2] = ((u16::from(px[0]) * a + 127) / 255) as u8;
            dst[3] = px[3];
        }
    }
}

/// Parses `(dpi_x, dpi_y)` directly from PNG `pHYs`, JPEG JFIF `APP0`, or TIFF IFD tags (`96.0` fallback).
#[must_use]
pub fn extract_dpi_from_header(encoded: &[u8]) -> (f64, f64) {
    let parsed = if encoded.starts_with(b"\x89PNG\r\n\x1a\n") {
        parse_png_phys_dpi(encoded)
    } else if encoded.starts_with(&[0xFF, 0xD8]) {
        parse_jpeg_jfif_dpi(encoded)
    } else if encoded.starts_with(b"II*\0") || encoded.starts_with(b"MM\0*") {
        parse_tiff_dpi(encoded)
    } else {
        None
    };
    match parsed {
        Some((dx, dy)) if dx.is_finite() && dx > 0.0 && dy.is_finite() && dy > 0.0 => (dx, dy),
        _ => (96.0, 96.0),
    }
}

fn parse_png_phys_dpi(data: &[u8]) -> Option<(f64, f64)> {
    let mut pos = 8usize;
    while pos + 12 <= data.len() {
        let len = u32::from_be_bytes(data[pos..pos + 4].try_into().ok()?) as usize;
        let kind = &data[pos + 4..pos + 8];
        let payload_start = pos + 8;
        let next_pos = payload_start.checked_add(len)?.checked_add(4)?;
        if next_pos > data.len() {
            break;
        }
        if kind == b"pHYs" && len >= 9 {
            let ppu_x = u32::from_be_bytes(data[payload_start..payload_start + 4].try_into().ok()?);
            let ppu_y =
                u32::from_be_bytes(data[payload_start + 4..payload_start + 8].try_into().ok()?);
            let unit = data[payload_start + 8];
            if unit == 1 && ppu_x > 0 && ppu_y > 0 {
                return Some((f64::from(ppu_x) * 0.0254, f64::from(ppu_y) * 0.0254));
            }
            return None;
        }
        if kind == b"IDAT" || kind == b"IEND" {
            break;
        }
        pos = next_pos;
    }
    None
}

fn parse_jpeg_jfif_dpi(data: &[u8]) -> Option<(f64, f64)> {
    let mut pos = 2usize;
    while pos + 4 <= data.len() && data[pos] == 0xFF {
        while pos < data.len() && data[pos] == 0xFF {
            pos += 1;
        }
        let marker = *data.get(pos)?;
        pos += 1;
        if marker == 0x00 || (0xD0..=0xD9).contains(&marker) {
            continue;
        }
        if marker == 0xDA {
            break;
        }
        let seg_len = usize::from(u16::from_be_bytes(data.get(pos..pos + 2)?.try_into().ok()?));
        if seg_len < 2 || pos + seg_len > data.len() {
            break;
        }
        if let Some(dpi) = parse_app0_jfif_payload(marker, &data[pos + 2..pos + seg_len]) {
            return Some(dpi);
        }
        pos += seg_len;
    }
    None
}

fn parse_app0_jfif_payload(marker: u8, payload: &[u8]) -> Option<(f64, f64)> {
    if marker != 0xE0 || payload.len() < 12 || !payload.starts_with(b"JFIF\0") {
        return None;
    }
    let units = payload[7];
    let x_den = u16::from_be_bytes([payload[8], payload[9]]);
    let y_den = u16::from_be_bytes([payload[10], payload[11]]);
    if x_den == 0 || y_den == 0 {
        return None;
    }
    match units {
        1 => Some((f64::from(x_den), f64::from(y_den))),
        2 => Some((f64::from(x_den) * 2.54, f64::from(y_den) * 2.54)),
        _ => None,
    }
}

fn parse_tiff_dpi(data: &[u8]) -> Option<(f64, f64)> {
    let le = data.starts_with(b"II");
    let ifd_off = read_tiff_u32(data, 4, le)? as usize;
    let count = usize::from(read_tiff_u16(data, ifd_off, le)?);
    let mut x_res = None;
    let mut y_res = None;
    let mut unit = 2u16;
    for i in 0..count {
        let entry = ifd_off + 2 + i * 12;
        if entry + 12 > data.len() {
            break;
        }
        let tag = read_tiff_u16(data, entry, le)?;
        let ty = read_tiff_u16(data, entry + 2, le)?;
        let cnt = read_tiff_u32(data, entry + 4, le)?;
        let val = read_tiff_u32(data, entry + 8, le)?;
        if tag == 282 && ty == 5 && cnt >= 1 {
            x_res = read_tiff_rational(data, val as usize, le);
        } else if tag == 283 && ty == 5 && cnt >= 1 {
            y_res = read_tiff_rational(data, val as usize, le);
        } else if tag == 296 && ty == 3 && cnt >= 1 {
            unit = read_tiff_u16(data, entry + 8, le)?;
        }
    }
    let scale = if unit == 3 { 2.54 } else { 1.0 };
    Some((x_res? * scale, y_res? * scale))
}

fn read_tiff_u16(data: &[u8], off: usize, le: bool) -> Option<u16> {
    let b: [u8; 2] = data.get(off..off + 2)?.try_into().ok()?;
    Some(if le {
        u16::from_le_bytes(b)
    } else {
        u16::from_be_bytes(b)
    })
}

fn read_tiff_u32(data: &[u8], off: usize, le: bool) -> Option<u32> {
    let b: [u8; 4] = data.get(off..off + 4)?.try_into().ok()?;
    Some(if le {
        u32::from_le_bytes(b)
    } else {
        u32::from_be_bytes(b)
    })
}

fn read_tiff_rational(data: &[u8], off: usize, le: bool) -> Option<f64> {
    let num = read_tiff_u32(data, off, le)?;
    let den = read_tiff_u32(data, off + 4, le)?;
    (den > 0).then(|| f64::from(num) / f64::from(den))
}

fn validate_dimensions(w: u32, h: u32, max_pixels: u64) -> Result<(), VnCoreError> {
    if w == 0 || h == 0 || w > MAX_IMAGE_DIM || h > MAX_IMAGE_DIM {
        return Err(VnCoreError::LimitExceeded("image dimensions out of range"));
    }
    let pixels = u64::from(w) * u64::from(h);
    if pixels > max_pixels {
        return Err(VnCoreError::LimitExceeded("image pixel budget exceeded"));
    }
    Ok(())
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "edge is clamped to [420, 4096]"
)]
fn compute_preview_edge(w: u32, h: u32, target_w: i32, target_h: i32) -> u32 {
    if target_w > 0 && target_h > 0 {
        let scale = (f64::from(target_w) / f64::from(w)).max(f64::from(target_h) / f64::from(h));
        let max_target = target_w
            .max(target_h)
            .clamp(PREVIEW_EDGE.cast_signed(), MAX_PREVIEW_EDGE.cast_signed());
        let scaled_edge = (scale * f64::from(w.max(h))).ceil();
        f64::from(max_target).min(scaled_edge) as u32
    } else {
        PREVIEW_EDGE
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "scaled dimensions <= edge <= 65535"
)]
fn compute_scaled_size(w: u32, h: u32, edge: u32) -> (u32, u32) {
    if w >= h {
        let out_w = w.min(edge);
        let out_h = 1.max((u64::from(h) * u64::from(out_w) / u64::from(w)) as u32);
        (out_w, out_h)
    } else {
        let out_h = h.min(edge);
        let out_w = 1.max((u64::from(w) * u64::from(out_h) / u64::from(h)) as u32);
        (out_w, out_h)
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "crop coordinates are clamped within [0, out_w/out_h]"
)]
fn compute_uniform_to_fill_crop(
    out_size: (u32, u32),
    target_size: (i32, i32),
    dpi_x: f64,
    dpi_y: f64,
) -> (u32, u32, u32, u32) {
    let (out_w, out_h) = out_size;
    let (target_w, target_h) = target_size;
    if target_w <= 0 || target_h <= 0 {
        return (0, 0, out_w, out_h);
    }
    let aspect = (f64::from(target_w) / f64::from(target_h)) * dpi_x / dpi_y;
    if f64::from(out_w) > f64::from(out_h) * aspect {
        let crop_w = (f64::from(out_h) * aspect)
            .round()
            .max(1.0)
            .min(f64::from(out_w)) as u32;
        let crop_x = (out_w - crop_w) / 2;
        (crop_x, 0, crop_w, out_h)
    } else {
        let crop_h = (f64::from(out_w) / aspect)
            .round()
            .max(1.0)
            .min(f64::from(out_h)) as u32;
        let crop_y = (out_h - crop_h) / 2;
        (0, crop_y, out_w, crop_h)
    }
}

fn copy_rgba_crop_to_bgra(
    img: &image::RgbaImage,
    crop: (u32, u32, u32, u32),
    out_bgra: &mut [u8],
) -> Result<(), VnCoreError> {
    let (crop_x, crop_y, crop_w, crop_h) = crop;
    let src_stride = checked_crop_bounds(img.dimensions(), crop, 4, img.as_raw().len())?;
    let raw = img.as_raw();
    let dst_stride = (crop_w as usize) * 4;
    let needed = dst_stride
        .checked_mul(crop_h as usize)
        .ok_or(VnCoreError::InvalidArg("output preview size overflow"))?;
    if out_bgra.len() < needed {
        return Err(VnCoreError::BufferTooSmall {
            required: u32::try_from(needed).unwrap_or(u32::MAX),
        });
    }
    for y in 0..crop_h as usize {
        let src_start = (crop_y as usize + y) * src_stride + (crop_x as usize) * 4;
        let src_row = &raw[src_start..src_start + dst_stride];
        let dst_row = &mut out_bgra[y * dst_stride..(y + 1) * dst_stride];
        for (dst, px) in dst_row
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(src_row.as_chunks::<4>().0)
        {
            *dst = [px[2], px[1], px[0], px[3]];
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg_attr(miri, ignore)]
    #[test]
    fn png_roundtrip_preview_and_hash() {
        let mut rgba = vec![0u8; 840 * 420 * 4];
        for (idx, px) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            px[0] = u8::try_from(idx % 251).unwrap();
            px[1] = u8::try_from((idx * 3) % 251).unwrap();
            px[2] = u8::try_from((idx * 7) % 251).unwrap();
            px[3] = 255;
        }
        let dims = BgraImageDims {
            width: 840,
            height: 420,
            stride: 840 * 4,
        };
        let png = encode_bgra32_to_png(&rgba, dims, 20 * 1024 * 1024).unwrap();

        let mut out_bgra = vec![0u8; 420 * 420 * 4];
        let meta =
            decode_preview_bgra(&png, PreviewDecodeOptions::default(), &mut out_bgra).unwrap();
        assert_eq!((meta.width, meta.height), (420, 210));
        assert!((meta.dpi_x - 96.0).abs() < f64::EPSILON);

        let sized_opts = PreviewDecodeOptions {
            target_width: 210,
            target_height: 280,
            is_personal: true,
        };
        let sized = decode_preview_bgra(&png, sized_opts, &mut out_bgra).unwrap();
        assert_eq!((sized.width, sized.height), (158, 210));

        let digest = hash_encoded_image_sha256(&png).unwrap();
        assert_ne!(digest, [0u8; 32]);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn card_thumbnail_frame_crops_tall_images_within_edge_budget() {
        let tall_bgra = vec![200u8; 256 * 2048 * 4];
        let dims = BgraImageDims {
            width: 256,
            height: 2048,
            stride: 256 * 4,
        };
        let png = encode_bgra32_to_png(&tall_bgra, dims, 20 * 1024 * 1024).unwrap();
        let opts = PreviewDecodeOptions {
            target_width: 210,
            target_height: 190,
            is_personal: true,
        };
        let frame = decode_card_thumbnail_frame(&png, opts).unwrap();
        let w = i32::from_le_bytes(frame[0..4].try_into().unwrap());
        let h = i32::from_le_bytes(frame[4..8].try_into().unwrap());
        assert!((1..=420).contains(&w) && (1..=420).contains(&h));
        assert_eq!((w, h), (210, 190));
        let expected_len = THUMB_FRAME_HEADER_BYTES
            + usize::try_from(w).unwrap() * usize::try_from(h).unwrap() * 4;
        assert_eq!(frame.len(), expected_len);
    }

    #[test]
    fn checked_crop_rejects_out_of_bounds_or_truncated_buffers() {
        let img = image::RgbaImage::from_raw(4, 4, vec![0u8; 4 * 4 * 4]).unwrap();
        assert!(matches!(
            crop_rgba_region(img.clone(), (2, 0, 3, 2), false),
            Err(VnCoreError::InvalidArg(_))
        ));
        assert!(matches!(
            checked_crop_bounds((4, 4), (0, 0, 4, 4), 4, 10),
            Err(VnCoreError::InvalidArg(_))
        ));
        let mut small_out = vec![0u8; 4];
        assert!(matches!(
            copy_rgba_crop_to_bgra(&img, (0, 0, 4, 4), &mut small_out),
            Err(VnCoreError::BufferTooSmall { required: 64 })
        ));
    }

    #[test]
    fn box_downsample_2x_in_place_matches_reference_average() {
        for (w, h) in [(8usize, 6usize), (9usize, 7usize)] {
            let src: Vec<u8> = (0..w * h * 4)
                .map(|i| u8::try_from((i * 37 + 11) % 256).unwrap())
                .collect();
            let mut in_place = src.clone();
            let (out_w, out_h) = box_downsample_2x_in_place(&mut in_place, (w, h), true);
            assert_eq!((out_w, out_h), (w / 2, h / 2));
            assert_eq!(in_place.len(), out_w * out_h * 4);
            for y in 0..out_h {
                for x in 0..out_w {
                    for c in 0..4 {
                        let p = |px, py| u16::from(src[(py * w + px) * 4 + c]);
                        let sum = p(x * 2, y * 2)
                            + p(x * 2 + 1, y * 2)
                            + p(x * 2, y * 2 + 1)
                            + p(x * 2 + 1, y * 2 + 1);
                        let expected = u8::try_from((sum + 2) >> 2).unwrap();
                        assert_eq!(in_place[(y * out_w + x) * 4 + c], expected);
                    }
                }
            }
        }
    }
}
