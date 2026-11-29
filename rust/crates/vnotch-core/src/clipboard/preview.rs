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
/// Maximum pixel count for preview decode (`256 MP`).
pub const MAX_PREVIEW_PIXELS: u64 = 256 * 1024 * 1024;
/// Maximum pixel count for drop PNG re-encode (`32 MP`).
pub const MAX_DROP_PIXELS: u64 = 32_000_000;
/// Maximum single dimension for preview decode (`65535`).
pub const MAX_IMAGE_DIM: u32 = 65_535;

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
    let (w, h) = probe_dimensions(encoded, MAX_PREVIEW_PIXELS)?;
    let (dpi_x, dpi_y) = extract_dpi_from_header(encoded);
    let edge = compute_preview_edge(w, h, opts.target_width, opts.target_height);
    let (scaled_w, scaled_h) = compute_scaled_size(w, h, edge);
    let mut scaled = decode_and_scale(encoded, (w, h), (scaled_w, scaled_h), opts.is_personal)?;

    let (crop_x, crop_y, crop_w, crop_h) = compute_uniform_to_fill_crop(
        (scaled_w, scaled_h),
        (opts.target_width, opts.target_height),
        dpi_x,
        dpi_y,
    );
    let needed_bytes = (crop_w as usize) * (crop_h as usize) * 4;
    if out_bgra.len() < needed_bytes {
        if opts.is_personal {
            scaled.as_mut().zeroize();
        }
        return Err(VnCoreError::BufferTooSmall {
            required: u32::try_from(needed_bytes).unwrap_or(u32::MAX),
        });
    }
    copy_rgba_crop_to_bgra(&scaled, (crop_x, crop_y, crop_w, crop_h), out_bgra);
    if opts.is_personal {
        scaled.as_mut().zeroize();
    }
    Ok(PreviewMetadata {
        width: crop_w as i32,
        height: crop_h as i32,
        dpi_x,
        dpi_y,
    })
}

fn probe_dimensions(encoded: &[u8], max_pixels: u64) -> Result<(u32, u32), VnCoreError> {
    let reader = ImageReader::new(Cursor::new(encoded))
        .with_guessed_format()
        .map_err(|e| VnCoreError::Failure(format!("guess image format: {e}")))?;
    let (w, h) = reader
        .into_dimensions()
        .map_err(|e| VnCoreError::Failure(format!("read image dimensions: {e}")))?;
    validate_dimensions(w, h, max_pixels)?;
    Ok((w, h))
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

fn decode_and_scale(
    encoded: &[u8],
    src_size: (u32, u32),
    scaled_size: (u32, u32),
    is_personal: bool,
) -> Result<image::RgbaImage, VnCoreError> {
    let (w, h) = src_size;
    let (scaled_w, scaled_h) = scaled_size;
    let reader = ImageReader::new(Cursor::new(encoded))
        .with_guessed_format()
        .map_err(|e| VnCoreError::Failure(format!("re-open image reader: {e}")))?;
    let mut decoded = reader
        .decode()
        .map_err(|e| VnCoreError::Failure(format!("decode image: {e}")))?;
    let mut rgba = if let image::DynamicImage::ImageRgba8(img) = &mut decoded {
        std::mem::take(img)
    } else {
        let converted = decoded.to_rgba8();
        if is_personal {
            zeroize_dynamic_image(&mut decoded);
        }
        converted
    };
    let scaled = if scaled_w != w || scaled_h != h {
        image::imageops::resize(&rgba, scaled_w, scaled_h, FilterType::Triangle)
    } else {
        std::mem::take(&mut rgba)
    };
    if is_personal {
        rgba.as_mut().zeroize();
    }
    Ok(scaled)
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
    let (w, h) = probe_dimensions(encoded, max_pixels)?;
    let reader = ImageReader::new(Cursor::new(encoded))
        .with_guessed_format()
        .map_err(|e| VnCoreError::Failure(format!("re-open image reader: {e}")))?;
    let mut decoded = reader
        .decode()
        .map_err(|e| VnCoreError::Failure(format!("decode image: {e}")))?;
    let mut rgba = if let image::DynamicImage::ImageRgba8(img) = &mut decoded {
        std::mem::take(img)
    } else {
        let converted = decoded.to_rgba8();
        zeroize_dynamic_image(&mut decoded);
        converted
    };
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
    let reader = ImageReader::new(Cursor::new(encoded))
        .with_guessed_format()
        .map_err(|e| VnCoreError::Failure(format!("guess preview format: {e}")))?;
    let (w, h) = reader
        .into_dimensions()
        .map_err(|e| VnCoreError::Failure(format!("read preview dimensions: {e}")))?;
    validate_dimensions(w, h, MAX_PREVIEW_PIXELS)?;

    let reader = ImageReader::new(Cursor::new(encoded))
        .with_guessed_format()
        .map_err(|e| VnCoreError::Failure(format!("re-open preview reader: {e}")))?;
    let decoded = reader
        .decode()
        .map_err(|e| VnCoreError::Failure(format!("decode preview attachment: {e}")))?;
    let rgba = decoded.to_rgba8();
    let (out_w, out_h) = compute_scaled_size(w, h, max_edge);
    let scaled = if out_w != w || out_h != h {
        image::imageops::resize(&rgba, out_w, out_h, FilterType::Triangle)
    } else {
        rgba
    };
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(scaled.as_raw(), out_w, out_h, ColorType::Rgba8.into())
        .map_err(|e| VnCoreError::Failure(format!("encode preview png: {e}")))?;
    Ok(out)
}

/// Computes `vn_clipboard_hash_pixels` SHA-256 over `[width_le32, height_le32] || rows(width*4)`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if dimensions or stride are invalid.
pub fn hash_pixels_sha256(
    pixels: &[u8],
    width: i32,
    height: i32,
    stride: usize,
) -> Result<[u8; 32], VnCoreError> {
    if width <= 0 || height <= 0 || width > i32::MAX / 4 {
        return Err(VnCoreError::InvalidArg("invalid pixel dimensions"));
    }
    let w = usize::try_from(width).map_err(|_| VnCoreError::InvalidArg("negative width"))?;
    let h = usize::try_from(height).map_err(|_| VnCoreError::InvalidArg("negative height"))?;
    let row_bytes = w * 4;
    let total = stride
        .checked_mul(h)
        .ok_or(VnCoreError::InvalidArg("pixel buffer overflow"))?;
    if stride < row_bytes || pixels.len() < total {
        return Err(VnCoreError::InvalidArg(
            "pixel slice smaller than stride * height",
        ));
    }
    let mut hasher = Sha256::new();
    hasher.update(width.to_le_bytes());
    hasher.update(height.to_le_bytes());
    for y in 0..h {
        let start = y * stride;
        hasher.update(&pixels[start..start + row_bytes]);
    }
    Ok(hasher.finalize().into())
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
    let (w, h) = probe_dimensions(encoded, MAX_PREVIEW_PIXELS)?;
    let reader = ImageReader::new(Cursor::new(encoded))
        .with_guessed_format()
        .map_err(|e| VnCoreError::Failure(format!("re-open image reader: {e}")))?;
    let decoded = reader
        .decode()
        .map_err(|e| VnCoreError::Failure(format!("decode image for hash: {e}")))?;
    let rgba = decoded.to_rgba8();
    let mut hasher = Sha256::new();
    hasher.update((w as i32).to_le_bytes());
    hasher.update((h as i32).to_le_bytes());
    let mut pbgra_row = vec![0u8; (w as usize) * 4];
    for row in rgba.as_raw().chunks_exact((w as usize) * 4) {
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

fn copy_rgba_crop_to_bgra(img: &image::RgbaImage, crop: (u32, u32, u32, u32), out_bgra: &mut [u8]) {
    let (crop_x, crop_y, crop_w, crop_h) = crop;
    let src_w = img.width() as usize;
    let raw = img.as_raw();
    let dst_stride = (crop_w as usize) * 4;
    for y in 0..crop_h as usize {
        let src_start = ((crop_y as usize + y) * src_w + (crop_x as usize)) * 4;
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
}
