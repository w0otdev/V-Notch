//! BGRA32 letterbox preprocessing (`416x416` CHW `f32`) and bounded downscaling.

use crate::error::VnCoreError;

/// YOLOX-Nano square input edge in pixels.
pub const MODEL_INPUT_SIZE: usize = 416;
/// Number of pixels in one `416x416` color plane.
pub const MODEL_PLANE_LEN: usize = MODEL_INPUT_SIZE * MODEL_INPUT_SIZE;
/// Total `f32` elements in `[1, 3, 416, 416]` CHW tensor.
pub const MODEL_TENSOR_LEN: usize = 3 * MODEL_PLANE_LEN;

struct AxisLut<'a> {
    x0: &'a [usize],
    x1: &'a [usize],
    wx: &'a [f32],
}

/// Preprocesses BGRA32 pixels into a `[3, 416, 416]` CHW `f32` tensor padded with `114.0`.
///
/// Returns the isotropic resize scale factor (`min(416 / width, 416 / height)`).
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if dimensions, stride, or buffer capacities are invalid.
pub fn preprocess_bgra32(
    pixels: &[u8],
    dims: [i32; 3],
    tensor: &mut [f32],
) -> Result<f32, VnCoreError> {
    let [width, height, stride] = dims;
    validate_source_buffer(pixels.len(), width, height, stride)?;
    if tensor.len() < MODEL_TENSOR_LEN {
        return Err(VnCoreError::InvalidArg("tensor capacity < 3 * 416 * 416"));
    }

    tensor[..MODEL_TENSOR_LEN].fill(114.0);
    let (scale, dst_w, dst_h) = compute_letterbox_dims(width, height);
    let mut x0 = [0usize; MODEL_INPUT_SIZE];
    let mut x1 = [0usize; MODEL_INPUT_SIZE];
    let mut wx = [0.0f32; MODEL_INPUT_SIZE];
    #[allow(clippy::cast_sign_loss, reason = "width, height, stride > 0")]
    let (src_w, src_h, src_stride) = (width as usize, height as usize, stride as usize);
    build_axis_lut(
        [src_w, dst_w],
        &mut x0[..dst_w],
        &mut x1[..dst_w],
        &mut wx[..dst_w],
    );

    resize_chw_rows(
        pixels,
        [src_w, src_h, src_stride, dst_w, dst_h],
        &AxisLut {
            x0: &x0[..dst_w],
            x1: &x1[..dst_w],
            wx: &wx[..dst_w],
        },
        &mut tensor[..MODEL_TENSOR_LEN],
    );
    Ok(scale)
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "width, height are positive and validated <= i32::MAX / 4"
)]
fn compute_letterbox_dims(width: i32, height: i32) -> (f32, usize, usize) {
    let side_f = MODEL_INPUT_SIZE as f32;
    let scale = (side_f / width as f32).min(side_f / height as f32);
    let w = ((width as f32 * scale) as i32).clamp(1, 416) as usize;
    let h = ((height as f32 * scale) as i32).clamp(1, 416) as usize;
    (scale, w, h)
}

/// Bilinearly downscales BGRA32 pixels so `max(w, h) <= max_dim`, writing packed BGRA into `out_buf`.
///
/// Returns `[out_width, out_height, out_stride]`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if source dimensions, stride, or `max_dim` are invalid.
pub fn downscale_bgra_max_dim(
    pixels: &[u8],
    dims: [i32; 3],
    max_dim: f64,
    out_buf: &mut Vec<u8>,
) -> Result<[i32; 3], VnCoreError> {
    let [width, height, stride] = dims;
    validate_source_buffer(pixels.len(), width, height, stride)?;
    if !max_dim.is_finite() || max_dim < 1.0 {
        return Err(VnCoreError::InvalidArg("max_dim must be finite and >= 1"));
    }

    let (out_w, out_h) = scaled_dims(width, height, max_dim);
    #[allow(
        clippy::cast_sign_loss,
        reason = "out_w, out_h, width, height, stride > 0"
    )]
    let (sw, sh, ss, dw, dh) = (
        width as usize,
        height as usize,
        stride as usize,
        out_w as usize,
        out_h as usize,
    );
    let out_stride = dw * 4;
    out_buf.resize(out_stride * dh, 0);
    if dw == sw && dh == sh {
        copy_packed_rows(pixels, ss, out_buf, [out_stride, dh]);
    } else {
        bilinear_downscale_rows(pixels, [sw, sh, ss, dw, dh], out_buf);
    }
    Ok([out_w, out_h, out_w * 4])
}

fn bilinear_downscale_rows(pixels: &[u8], dims: [usize; 5], out_buf: &mut [u8]) {
    let [sw, _, _, dw, _] = dims;
    if dw <= 512 {
        let (mut x0, mut x1, mut wx) = ([0usize; 512], [0usize; 512], [0.0f32; 512]);
        build_axis_lut([sw, dw], &mut x0[..dw], &mut x1[..dw], &mut wx[..dw]);
        resize_bgra_rows(
            pixels,
            dims,
            &AxisLut {
                x0: &x0[..dw],
                x1: &x1[..dw],
                wx: &wx[..dw],
            },
            out_buf,
        );
        return;
    }
    let (mut x0, mut x1, mut wx) = (vec![0usize; dw], vec![0usize; dw], vec![0.0f32; dw]);
    build_axis_lut([sw, dw], &mut x0, &mut x1, &mut wx);
    resize_bgra_rows(
        pixels,
        dims,
        &AxisLut {
            x0: &x0,
            x1: &x1,
            wx: &wx,
        },
        out_buf,
    );
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "scale in (0, 1] and dims > 0"
)]
fn scaled_dims(width: i32, height: i32, max_dim: f64) -> (i32, i32) {
    let scale = (max_dim / f64::from(width.max(height))).min(1.0);
    if scale < 1.0 {
        (
            ((f64::from(width) * scale).round() as i32).max(1),
            ((f64::from(height) * scale).round() as i32).max(1),
        )
    } else {
        (width, height)
    }
}

fn copy_packed_rows(src: &[u8], src_stride: usize, dst: &mut [u8], dims: [usize; 2]) {
    let [row_bytes, height] = dims;
    for y in 0..height {
        let src_row = &src[y * src_stride..y * src_stride + row_bytes];
        let dst_row = &mut dst[y * row_bytes..(y + 1) * row_bytes];
        dst_row.copy_from_slice(src_row);
    }
}

fn validate_source_buffer(
    buf_len: usize,
    width: i32,
    height: i32,
    stride: i32,
) -> Result<(), VnCoreError> {
    if width <= 0
        || height <= 0
        || width > i32::MAX / 4
        || i64::from(stride) < i64::from(width) * 4
        || i64::from(stride) * i64::from(height) > i64::try_from(buf_len).unwrap_or(i64::MAX)
    {
        return Err(VnCoreError::InvalidArg(
            "invalid source image dimensions or buffer length",
        ));
    }
    Ok(())
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Coordinates are clamped to [0, src_len - 1]"
)]
fn build_axis_lut(lens: [usize; 2], idx0: &mut [usize], idx1: &mut [usize], weights: &mut [f32]) {
    let [src_len, dst_len] = lens;
    let max_coord = (src_len - 1) as f64;
    for x in 0..dst_len {
        let sx =
            ((x as f64 + 0.5) * (src_len as f64) / (dst_len as f64) - 0.5).clamp(0.0, max_coord);
        let i0 = sx as usize;
        idx0[x] = i0;
        idx1[x] = (i0 + 1).min(src_len - 1);
        weights[x] = (sx - i0 as f64) as f32;
    }
}

fn resize_chw_rows(pixels: &[u8], dims: [usize; 5], lut: &AxisLut<'_>, tensor: &mut [f32]) {
    let [_src_w, src_h, src_stride, dst_w, dst_h] = dims;
    let (b_plane, rest) = tensor.split_at_mut(MODEL_PLANE_LEN);
    let (g_plane, r_plane) = rest.split_at_mut(MODEL_PLANE_LEN);

    for y in 0..dst_h {
        let (y0, y1, wy) = sample_y_coord(src_h, dst_h, y);
        let top = &pixels[y0 * src_stride..];
        let bottom = &pixels[y1 * src_stride..];
        let row_off = y * MODEL_INPUT_SIZE;
        let b_row = &mut b_plane[row_off..row_off + dst_w];
        let g_row = &mut g_plane[row_off..row_off + dst_w];
        let r_row = &mut r_plane[row_off..row_off + dst_w];

        for x in 0..dst_w {
            let p0 = lut.x0[x] * 4;
            let p1 = lut.x1[x] * 4;
            let w_x = lut.wx[x];
            b_row[x] = bilerp_u8([top[p0], top[p1], bottom[p0], bottom[p1]], [w_x, wy]);
            g_row[x] = bilerp_u8(
                [top[p0 + 1], top[p1 + 1], bottom[p0 + 1], bottom[p1 + 1]],
                [w_x, wy],
            );
            r_row[x] = bilerp_u8(
                [top[p0 + 2], top[p1 + 2], bottom[p0 + 2], bottom[p1 + 2]],
                [w_x, wy],
            );
        }
    }
}

fn resize_bgra_rows(pixels: &[u8], dims: [usize; 5], lut: &AxisLut<'_>, out_buf: &mut [u8]) {
    let [_src_w, src_h, src_stride, dst_w, dst_h] = dims;
    let dst_stride = dst_w * 4;
    for y in 0..dst_h {
        let (y0, y1, wy) = sample_y_coord(src_h, dst_h, y);
        let top = &pixels[y0 * src_stride..];
        let bottom = &pixels[y1 * src_stride..];
        let dst_row = &mut out_buf[y * dst_stride..(y + 1) * dst_stride];
        for x in 0..dst_w {
            let p0 = lut.x0[x] * 4;
            let p1 = lut.x1[x] * 4;
            let w_x = lut.wx[x];
            let d = x * 4;
            for c in 0..4 {
                let val = bilerp_u8(
                    [top[p0 + c], top[p1 + c], bottom[p0 + c], bottom[p1 + c]],
                    [w_x, wy],
                );
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "Bilinear blend of u8s stays in [0.0, 255.0]"
                )]
                {
                    dst_row[d + c] = val.round_ties_even().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

#[inline]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Coordinates clamped to [0, src_h - 1]"
)]
fn sample_y_coord(src_h: usize, dst_h: usize, y: usize) -> (usize, usize, f32) {
    let max_y = (src_h - 1) as f64;
    let sy = ((y as f64 + 0.5) * (src_h as f64) / (dst_h as f64) - 0.5).clamp(0.0, max_y);
    let y0 = sy as usize;
    let y1 = (y0 + 1).min(src_h - 1);
    let wy = (sy - y0 as f64) as f32;
    (y0, y1, wy)
}

#[inline]
fn bilerp_u8(corners: [u8; 4], weights: [f32; 2]) -> f32 {
    let [tl, tr, bl, br] = corners;
    let [wx, wy] = weights;
    let a = f32::from(tl);
    let d = f32::from(bl);
    let upper = a + (f32::from(tr) - a) * wx;
    let lower = d + (f32::from(br) - d) * wx;
    upper + (lower - upper) * wy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preprocess_letterboxes_with_114_padding() {
        let pixels = [10u8, 20, 30, 255].repeat(800 * 400);
        let mut tensor = vec![0.0f32; MODEL_TENSOR_LEN];
        let scale = preprocess_bgra32(&pixels, [800, 400, 3200], &mut tensor).unwrap();
        assert!((scale - 0.52).abs() < 1e-4);
        assert!((tensor[0] - 10.0).abs() < 1e-3);
        assert!((tensor[MODEL_PLANE_LEN] - 20.0).abs() < 1e-3);
        assert!((tensor[2 * MODEL_PLANE_LEN] - 30.0).abs() < 1e-3);
        assert_eq!(tensor[208 * 416], 114.0);
    }

    #[test]
    fn downscale_respects_max_dim() {
        let pixels = [50u8, 100, 150, 255].repeat(320 * 160);
        let mut out = Vec::new();
        let [w, h, stride] =
            downscale_bgra_max_dim(&pixels, [320, 160, 1280], 64.0, &mut out).unwrap();
        assert_eq!((w, h, stride), (64, 32, 256));
        assert_eq!(&out[0..4], &[50, 100, 150, 255]);
    }
}
