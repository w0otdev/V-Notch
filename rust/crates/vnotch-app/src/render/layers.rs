use super::byte;
use super::sampling::{ArtworkRow, ArtworkSample};
use crate::canvas::Target;
use crate::clock::Clip;
use image::{Rgba, RgbaImage};

pub(super) fn glass_ink(pixel: &mut Rgba<u8>, color: [u8; 3], ink: f64, alpha: f64) {
    let keep = 1.0 - alpha.clamp(0.0, 1.0);
    let clamped_ink = ink.clamp(0.0, 1.0);
    for (base, value) in pixel.0[..3].iter_mut().zip(color) {
        *base = byte(f64::from(*base) * keep + f64::from(value) * clamped_ink);
    }
    pixel[3] = byte(255.0 - f64::from(255 - pixel[3]) * keep);
}

pub(super) fn blend_rgb_ink(pixel: &mut Rgba<u8>, color: [u8; 3], ink: f64, alpha: f64) {
    let keep = 1.0 - alpha.clamp(0.0, 1.0);
    let clamped_ink = ink.clamp(0.0, 1.0);
    for (base, value) in pixel.0[..3].iter_mut().zip(color) {
        *base = byte(f64::from(*base) * keep + f64::from(value) * clamped_ink);
    }
}

pub(super) fn blur_shadow(
    pixels: &mut [u8],
    scratch: &mut Vec<u8>,
    (width, height): (u32, u32),
    radius: f64,
) -> crate::Result<()> {
    let mut radii = [0; 3];
    vnotch_core::glass::gaussian_box_radii(radius / 3.0, 3, &mut radii)?;
    scratch.resize(pixels.len(), 0);
    let (width, height) = (i32::try_from(width)?, i32::try_from(height)?);
    for radius in radii {
        vnotch_core::imaging::blur::box_blur_alpha(pixels, scratch, [width, height, radius])?;
    }
    Ok(())
}

pub(super) fn for_each_shell_row(
    pixels: &mut [[u8; 4]],
    stride: usize,
    rows: std::ops::Range<u32>,
    paint_row: impl Fn(u32, &mut [[u8; 4]]) + Sync,
) {
    use rayon::prelude::*;
    let active = &mut pixels[rows.start as usize * stride..rows.end as usize * stride];
    if rows.end - rows.start >= 64 {
        active
            .par_chunks_mut(16 * stride)
            .enumerate()
            .for_each(|(stripe, chunk)| {
                let r0 = rows.start + u32::try_from(stripe * 16).unwrap_or(0);
                for (dr, line) in chunk.chunks_exact_mut(stride).enumerate() {
                    paint_row(r0 + u32::try_from(dr).unwrap_or(0), line);
                }
            });
    } else {
        for (dr, line) in active.chunks_exact_mut(stride).enumerate() {
            paint_row(rows.start + u32::try_from(dr).unwrap_or(0), line);
        }
    }
}

pub(super) fn patch_target(
    image: &mut RgbaImage,
    origin: (f64, f64),
    scale: f64,
    opacity: f64,
) -> Target<'_> {
    let clip = Clip {
        left: 0,
        top: 0,
        right: image.width(),
        bottom: image.height(),
    };
    Target {
        clip,
        image,
        origin,
        scale,
        opacity,
    }
}

pub(super) fn clear_outside(surface: &mut RgbaImage, columns: &std::ops::Range<u32>, bottom: u32) {
    let stride = surface.width() as usize * 4;
    let (rows, below) = surface.as_mut().split_at_mut(bottom as usize * stride);
    below.fill(0);
    for row in rows.chunks_exact_mut(stride) {
        row[..columns.start as usize * 4].fill(0);
        row[columns.end as usize * 4..].fill(0);
    }
}

pub(super) fn clear_outside_dirty(
    surface: &mut RgbaImage,
    dirty: Clip,
    columns: &std::ops::Range<u32>,
    bottom: u32,
) {
    let (width, height) = surface.dimensions();
    let (dl, dr) = (dirty.left.min(width), dirty.right.min(width));
    let (dt, db) = (dirty.top.min(height), dirty.bottom.min(height));
    if dl >= dr || dt >= db {
        return;
    }
    let col_start = columns.start.clamp(dl, dr);
    let col_end = columns.end.clamp(col_start, dr);
    let active_bottom = bottom.clamp(dt, db);
    let stride = width as usize * 4;
    let data = surface.as_mut();
    if dl < col_start || col_end < dr {
        let (ls, le) = (dl as usize * 4, col_start as usize * 4);
        let (rs, re) = (col_end as usize * 4, dr as usize * 4);
        for row in dt..active_bottom {
            let off = row as usize * stride;
            if ls < le {
                data[off + ls..off + le].fill(0);
            }
            if rs < re {
                data[off + rs..off + re].fill(0);
            }
        }
    }
    if active_bottom < db {
        let (s, e) = (dl as usize * 4, dr as usize * 4);
        for row in active_bottom..db {
            let off = row as usize * stride;
            data[off + s..off + e].fill(0);
        }
    }
}

pub(super) fn clear_rgba_clip(image: &mut RgbaImage, clip: Clip) {
    let (width, height) = image.dimensions();
    let (left, right) = (
        clip.left.min(width) as usize,
        clip.right.min(width) as usize,
    );
    let (top, bottom) = (clip.top.min(height), clip.bottom.min(height));
    if left >= right || top >= bottom {
        return;
    }
    let stride = width as usize * 4;
    let data = image.as_mut();
    for row in top..bottom {
        let off = row as usize * stride;
        data[off + left * 4..off + right * 4].fill(0);
    }
}

pub(super) fn reuse_rgba_scratch(slot: &mut RgbaImage, (w, h): (u32, u32)) {
    if slot.dimensions() == (w, h) {
        slot.as_mut().fill(0);
        return;
    }
    let needed = (w as usize) * (h as usize) * 4;
    let mut raw = std::mem::replace(slot, RgbaImage::new(0, 0)).into_raw();
    raw.clear();
    raw.resize(needed, 0);
    *slot = RgbaImage::from_raw(w, h, raw).unwrap_or_else(|| RgbaImage::new(w, h));
}

pub(super) fn copy_subimage(src: &RgbaImage, clip: Clip, dst: &mut RgbaImage) {
    let w = (clip.right - clip.left) as usize;
    let src_stride = src.width() as usize;
    let dst_stride = dst.width() as usize;
    let (src_px, _) = src.as_raw().as_chunks::<4>();
    let (dst_px, _) = dst.as_mut().as_chunks_mut::<4>();
    for (row, dst_row) in (clip.top..clip.bottom).zip(dst_px.chunks_exact_mut(dst_stride)) {
        let s0 = row as usize * src_stride + clip.left as usize;
        dst_row[..w].copy_from_slice(&src_px[s0..s0 + w]);
    }
}

pub(super) fn blit_subimage(dst: &mut RgbaImage, (ox, oy): (u32, u32), src: &RgbaImage) {
    let w = src.width() as usize;
    let dst_stride = dst.width() as usize;
    let (src_px, _) = src.as_raw().as_chunks::<4>();
    let (dst_px, _) = dst.as_mut().as_chunks_mut::<4>();
    for (row, src_row) in (0..src.height()).zip(src_px.chunks_exact(w)) {
        let d0 = (oy + row) as usize * dst_stride + ox as usize;
        dst_px[d0..d0 + w].copy_from_slice(src_row);
    }
}

pub(super) fn fill_layer_alpha(layer: &mut RgbaImage, ink: [u8; 3]) {
    let peak = f64::from(ink[0].max(ink[1]).max(ink[2]).max(1));
    for px in layer.pixels_mut() {
        let lum = px[0].max(px[1]).max(px[2]);
        if lum > 0 {
            let est = byte((f64::from(lum) * 255.0 / peak).min(255.0));
            px[3] = px[3].max(est);
        }
    }
}

pub(super) fn blur_rgba_layer(layer: &mut RgbaImage, scratch: &mut Vec<u8>, radii: [i32; 3]) {
    let (Ok(w), Ok(h)) = (i32::try_from(layer.width()), i32::try_from(layer.height())) else {
        return;
    };
    let len = layer.as_raw().len();
    scratch.resize(len, 0);
    let buf = &mut scratch[..len];
    for radius in radii {
        let clamped = radius.min(vnotch_core::imaging::blur::MAX_BLUR_RADIUS);
        if clamped <= 0 {
            continue;
        }
        let dims = [w, h, clamped];
        if vnotch_core::imaging::blur::box_blur_horizontal(layer.as_raw(), buf, dims).is_ok() {
            let _ = vnotch_core::imaging::blur::box_blur_vertical(buf, layer.as_mut(), dims);
        }
    }
}

pub(super) fn composite_over(
    dst: &mut RgbaImage,
    src: &RgbaImage,
    (ox, oy): (u32, u32),
    keep_alpha: bool,
) {
    let w = src.width() as usize;
    let dst_stride = dst.width() as usize;
    let (src_px, _) = src.as_raw().as_chunks::<4>();
    let (dst_px, _) = dst.as_mut().as_chunks_mut::<4>();
    for (row, src_row) in (0..src.height()).zip(src_px.chunks_exact(w)) {
        let d0 = (oy + row) as usize * dst_stride + ox as usize;
        for (out, &px) in dst_px[d0..d0 + w].iter_mut().zip(src_row) {
            if px == [0; 4] {
                continue;
            }
            let keep = 1.0 - f64::from(px[3]) / 255.0;
            out[0] = byte((f64::from(out[0]) * keep + f64::from(px[0])).min(255.0));
            out[1] = byte((f64::from(out[1]) * keep + f64::from(px[1])).min(255.0));
            out[2] = byte((f64::from(out[2]) * keep + f64::from(px[2])).min(255.0));
            if keep_alpha {
                out[3] = byte(255.0 - f64::from(255 - out[3]) * keep);
            }
        }
    }
}

pub(super) fn composite_scaled_over(
    dst: &mut RgbaImage,
    src: &RgbaImage,
    (src_origin, clip): ((f64, f64), Clip),
    (pivot, zoom): ((f64, f64), f64),
) {
    let (scale_x, scale_y) = crate::motion::liquid_axes(zoom);
    let (w, h) = (f64::from(src.width()), f64::from(src.height()));
    for row in clip.top..clip.bottom {
        let sy = ((f64::from(row) + 0.5 - pivot.1) / scale_y + pivot.1 - src_origin.1) / h;
        let Some(line) = ArtworkRow::new(src, sy) else {
            continue;
        };
        for col in clip.left..clip.right {
            let sx = ((f64::from(col) + 0.5 - pivot.0) / scale_x + pivot.0 - src_origin.0) / w;
            let Some(sample) = ArtworkSample::new(sx, src.width()) else {
                continue;
            };
            let px = line.sample(sample);
            if px.0 != [0; 4] {
                let out = dst.get_pixel_mut(col, row);
                let keep = 1.0 - f64::from(px[3]) / 255.0;
                for c in 0..3 {
                    out[c] = byte((f64::from(out[c]) * keep + f64::from(px[c])).min(255.0));
                }
                out[3] = byte(255.0 - f64::from(255 - out[3]) * keep);
            }
        }
    }
}

pub(super) fn composite_scaled_layer(
    (dst, src): (&mut RgbaImage, &RgbaImage),
    clip: Clip,
    (pivot, zoom, dy): ((f64, f64), f64, f64),
    cols: &mut Vec<Option<ArtworkSample>>,
) {
    if clip.left >= clip.right || clip.top >= clip.bottom {
        return;
    }
    let (width, height) = (f64::from(src.width()), f64::from(src.height()));
    let (scale_x, scale_y) = crate::motion::liquid_axes(zoom);
    cols.clear();
    cols.extend((clip.left..clip.right).map(|col| {
        let sx = ((f64::from(col) + 0.5 - pivot.0) / scale_x + pivot.0) / width;
        ArtworkSample::new(sx, src.width())
    }));
    let stride = dst.width() as usize;
    let (left, span) = (clip.left as usize, cols.len());
    let dst_px = dst.as_mut().as_chunks_mut::<4>().0;
    for_each_shell_row(dst_px, stride, clip.top..clip.bottom, |row, full_line| {
        let sy = ((f64::from(row) + 0.5 - dy - pivot.1) / scale_y + pivot.1) / height;
        let Some(line) = ArtworkRow::new(src, sy) else {
            return;
        };
        for (out, &sample) in full_line[left..left + span].iter_mut().zip(cols.iter()) {
            let Some(sample) = sample else { continue };
            let px = line.sample(sample);
            if px.0 != [0; 4] {
                out[0] = out[0].saturating_add(px[0]);
                out[1] = out[1].saturating_add(px[1]);
                out[2] = out[2].saturating_add(px[2]);
            }
        }
    });
}

pub(super) fn composite_scaled_patch(
    dst: &mut RgbaImage,
    src: &RgbaImage,
    (ox, oy): (u32, u32),
    (pivot, zoom): ((f64, f64), f64),
) {
    let (scale_x, scale_y) = crate::motion::liquid_axes(zoom);
    let (w, h) = (f64::from(src.width()), f64::from(src.height()));
    for row in 0..src.height() {
        let sy = ((f64::from(row) + 0.5 - pivot.1) / scale_y + pivot.1) / h;
        let Some(line) = ArtworkRow::new(src, sy) else {
            continue;
        };
        for col in 0..src.width() {
            let sx = ((f64::from(col) + 0.5 - pivot.0) / scale_x + pivot.0) / w;
            let Some(sample) = ArtworkSample::new(sx, src.width()) else {
                continue;
            };
            let px = line.sample(sample);
            if px.0 != [0; 4] {
                let out = dst.get_pixel_mut(ox + col, oy + row);
                for c in 0..3 {
                    out[c] = out[c].max(px[c]);
                }
            }
        }
    }
}

pub(super) fn composite(pixel: &mut Rgba<u8>, coverage: f64, alpha: f64, glow: f64) {
    for value in &mut pixel.0[..3] {
        let base = f64::from(*value);
        *value = byte(coverage * (base + (1.0 - base / 255.0) * glow));
    }
    pixel[3] = byte(255.0 * alpha);
}
