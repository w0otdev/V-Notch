use crate::clock::Clip;
use image::RgbaImage;

#[derive(Default)]
pub(super) struct ContentShadow {
    pub(super) ink: Vec<[u8; 4]>,
    pub(super) row_has_ink: Vec<bool>,
    pub(super) blurred: Vec<u8>,
    pub(super) scratch: Vec<u8>,
    geometry: Option<(u32, u32, u64)>,
    pub(super) active_rows: (usize, usize),
}

fn update_ink_row(row: &mut [[u8; 4]], source: &[[u8; 4]]) -> (bool, bool) {
    let (mut changed, mut any) = (false, false);
    for (old, &[r, g, b, a]) in row.iter_mut().zip(source) {
        let alpha = a.max(r).max(g).max(b);
        changed |= old[3] != alpha;
        any |= alpha != 0;
        *old = [r, g, b, alpha];
    }
    (changed, any)
}

impl ContentShadow {
    fn scan_ink_rows(
        &mut self,
        surface: &RgbaImage,
        clip: Clip,
        geometry_changed: bool,
    ) -> (bool, usize, usize) {
        let (width, height) = (
            (clip.right - clip.left) as usize,
            (clip.bottom - clip.top) as usize,
        );
        self.ink.resize(width * height, [0; 4]);
        self.row_has_ink.resize(height, false);
        let stride = surface.width() as usize;
        let pixels = surface.as_raw().as_chunks::<4>().0;
        let (mut changed, mut first_ink, mut last_ink) = (false, height, 0_usize);
        for (row_idx, (y, row)) in (clip.top..clip.bottom)
            .zip(self.ink.chunks_exact_mut(width))
            .enumerate()
        {
            let start = y as usize * stride + clip.left as usize;
            let source = &pixels[start..start + width];
            let row_any = if !geometry_changed && source == row {
                self.row_has_ink[row_idx]
            } else {
                let (row_changed, any) = update_ink_row(row, source);
                changed |= row_changed;
                self.row_has_ink[row_idx] = any;
                any
            };
            if row_any {
                first_ink = first_ink.min(row_idx);
                last_ink = row_idx;
            }
        }
        (changed, first_ink, last_ink)
    }

    fn blur_active_rows(
        &mut self,
        (width, height): (usize, usize),
        (first_ink, last_ink): (usize, usize),
        scale: f64,
    ) -> crate::Result<()> {
        self.blurred.resize(width * height, 0);
        if first_ink >= height {
            self.blurred.fill(0);
            self.active_rows = (height, height);
            return Ok(());
        }
        let mut radii = [0; 3];
        vnotch_core::glass::gaussian_box_radii(8.0 * scale / 3.0, 3, &mut radii)?;
        let pad = usize::try_from((radii[0] + radii[1] + radii[2]).max(0))
            .unwrap_or(0)
            .saturating_add(1);
        let y0 = first_ink.saturating_sub(pad);
        let y1 = (last_ink + 1 + pad).min(height);
        self.blurred[..y0 * width].fill(0);
        self.blurred[y1 * width..].fill(0);
        let (slice_start, slice_end) = (y0 * width, y1 * width);
        for (dst, px) in self.blurred[slice_start..slice_end]
            .iter_mut()
            .zip(&self.ink[slice_start..slice_end])
        {
            *dst = px[3];
        }
        let sub_len = slice_end - slice_start;
        self.scratch.resize(sub_len, 0);
        let dims = [i32::try_from(width)?, i32::try_from(y1 - y0)?];
        for radius in radii {
            vnotch_core::imaging::blur::box_blur_alpha(
                &mut self.blurred[slice_start..slice_end],
                &mut self.scratch[..sub_len],
                [dims[0], dims[1], radius],
            )?;
        }
        self.active_rows = (y0, y1);
        Ok(())
    }

    pub(super) fn capture(
        &mut self,
        surface: &RgbaImage,
        clip: Clip,
        scale: f64,
    ) -> crate::Result<()> {
        let size = (clip.right - clip.left, clip.bottom - clip.top);
        let geometry = (size.0, size.1, scale.to_bits());
        let geometry_changed = self.geometry.take() != Some(geometry);
        let mut changed = geometry_changed;
        let (width, height) = (size.0 as usize, size.1 as usize);
        if width == 0 || height == 0 {
            return Err("empty content shadow clip".into());
        }
        let (rows_changed, first_ink, last_ink) =
            self.scan_ink_rows(surface, clip, geometry_changed);
        changed |= rows_changed;
        if changed {
            self.blur_active_rows((width, height), (first_ink, last_ink), scale)?;
        }
        self.geometry = Some(geometry);
        Ok(())
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Fixed-point alpha weights are bounded within 0..=65536 and channel outputs in 0..=255"
    )]
    pub(super) fn compose(
        &self,
        surface: &mut RgbaImage,
        clip: Clip,
        (scale, shadow_alpha): (f64, f64),
    ) {
        let depth = vnotch_core::platform::round_to_i32_ties_even(1.2 * scale)
            .max(0)
            .cast_unsigned();
        let (width, height) = (
            (clip.right - clip.left) as usize,
            (clip.bottom - clip.top) as usize,
        );
        let (act_y0, act_y1) = self.active_rows;
        if act_y0 >= act_y1 {
            return;
        }
        let row_begin = act_y0.min(height);
        let row_end = act_y1.saturating_add(depth as usize).min(height);
        let offset = depth as usize * width;
        let shade_q16 = (shadow_alpha.clamp(0.0, 1.0) * (65_536.0 / 510.0)).round() as u32;
        let stride = surface.width() as usize;
        let (pixels, _) = surface.as_mut().as_chunks_mut::<4>();
        for rel_y in row_begin..row_end {
            let y = clip.top + u32::try_from(rel_y).unwrap_or(0);
            let start = rel_y * width;
            let row_start = y as usize * stride + clip.left as usize;
            let line = &mut pixels[row_start..row_start + width];
            let ink_row = &self.ink[start..start + width];
            if start >= offset {
                compose_shadowed_row(
                    line,
                    ink_row,
                    &self.blurred[start - offset..start - offset + width],
                    shade_q16,
                );
            } else {
                compose_unshadowed_row(line, ink_row);
            }
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Fixed-point channel outputs are strictly in 0..=255"
)]
fn compose_shadowed_row(
    line: &mut [[u8; 4]],
    ink_row: &[[u8; 4]],
    shade_row: &[u8],
    shade_q16: u32,
) {
    for ((pixel, &ink), &shade) in line.iter_mut().zip(ink_row).zip(shade_row) {
        if ink[3] == 0 {
            if shade == 0 {
                continue;
            }
            let keep = 65_536_u32.saturating_sub(u32::from(shade) * shade_q16);
            pixel[0] = ((u32::from(pixel[0]) * keep + 32_768) >> 16) as u8;
            pixel[1] = ((u32::from(pixel[1]) * keep + 32_768) >> 16) as u8;
            pixel[2] = ((u32::from(pixel[2]) * keep + 32_768) >> 16) as u8;
            if pixel[3] != 255 {
                pixel[3] = 255 - (((u32::from(255 - pixel[3]) * keep + 32_768) >> 16) as u8);
            }
        } else if ink[3] == 255 {
            *pixel = ink;
        } else {
            let inv_shade = 65_536_u32.saturating_sub(u32::from(shade) * shade_q16);
            let ink_keep = (u64::from(255 - ink[3]) * 65_793 + 128) >> 8;
            let keep = ((ink_keep * u64::from(inv_shade) + 32_768) >> 16) as u32;
            blend_content_pixel(pixel, ink, keep);
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Fixed-point channel outputs are strictly in 0..=255"
)]
fn compose_unshadowed_row(line: &mut [[u8; 4]], ink_row: &[[u8; 4]]) {
    for (pixel, &ink) in line.iter_mut().zip(ink_row) {
        if ink[3] == 0 {
            continue;
        }
        if ink[3] == 255 {
            *pixel = ink;
            continue;
        }
        let keep = ((u64::from(255 - ink[3]) * 65_793 + 128) >> 8) as u32;
        blend_content_pixel(pixel, ink, keep);
    }
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Fixed-point channel outputs are strictly in 0..=255"
)]
fn blend_content_pixel(pixel: &mut [u8; 4], ink: [u8; 4], keep: u32) {
    pixel[0] = (((u32::from(pixel[0]) * keep + 32_768) >> 16) as u8).saturating_add(ink[0]);
    pixel[1] = (((u32::from(pixel[1]) * keep + 32_768) >> 16) as u8).saturating_add(ink[1]);
    pixel[2] = (((u32::from(pixel[2]) * keep + 32_768) >> 16) as u8).saturating_add(ink[2]);
    pixel[3] = 255 - (((u32::from(255 - pixel[3]) * keep + 32_768) >> 16) as u8);
}
