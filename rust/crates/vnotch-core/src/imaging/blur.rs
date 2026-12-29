//! Separable sliding-window box blur, darkening/brightening, and subject-aware layer compositing.

use crate::error::VnCoreError;

/// Maximum supported box-blur radius (`2 * 256 + 1 = 513` prevents 24-bit reciprocal overflow).
pub const MAX_BLUR_RADIUS: i32 = 256;
const MAX_IMAGE_DIM: i32 = 16_384;
const VERTICAL_STRIP_WIDTH: usize = 1024;
const ROW_MASK_WORDS: usize = 128;

/// Parameters for [`fast_blur_bgra32`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FastBlurParams {
    /// Image width in pixels.
    pub width: i32,
    /// Image height in pixels.
    pub height: i32,
    /// Box blur radius in `[0, 256]`.
    pub radius: i32,
    /// Number of horizontal+vertical blur passes (`>= 0`).
    pub passes: i32,
    /// Brightness multiplier applied after blurring (`[0.0, 1.0]`).
    pub darken_factor: f32,
}

/// Parameters for [`composite_subject_layers`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubjectCompositeParams {
    /// Image width in pixels.
    pub width: i32,
    /// Image height in pixels.
    pub height: i32,
    /// Background row stride in bytes (`>= width * 4`).
    pub bg_stride: i32,
    /// Subject layer row stride in bytes (`>= width * 4`).
    pub sub_stride: i32,
    /// Normalized ellipse center X in `[0.0, 1.0]`.
    pub center_x: f32,
    /// Normalized ellipse center Y in `[0.0, 1.0]`.
    pub center_y: f32,
    /// Normalized subject width in `[0.0, 1.0]`.
    pub sub_width: f32,
    /// Normalized subject height in `[0.0, 1.0]`.
    pub sub_height: f32,
}

/// Parameters for [`subject_blur_bgra32`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubjectBlurParams {
    /// Image width in pixels.
    pub width: i32,
    /// Image height in pixels.
    pub height: i32,
    /// Background row stride in bytes (`>= width * 4`).
    pub stride: i32,
    /// Normalized ellipse center X in `[0.0, 1.0]`.
    pub center_x: f32,
    /// Normalized ellipse center Y in `[0.0, 1.0]`.
    pub center_y: f32,
    /// Normalized subject width in `[0.0, 1.0]`.
    pub sub_width: f32,
    /// Normalized subject height in `[0.0, 1.0]`.
    pub sub_height: f32,
    /// Background box-blur radius in `[0, 256]`.
    pub bg_radius: i32,
    /// Subject-layer box-blur radius in `[0, 256]`.
    pub sub_radius: i32,
    /// Background darkening factor in `[0.0, 1.0]`.
    pub bg_darken: f32,
    /// Subject brightening factor.
    pub sub_brighten: f32,
}

#[derive(Clone, Copy)]
struct BlurPlaneSpec {
    width: usize,
    height: usize,
    src_stride: usize,
    dst_stride: usize,
    radius: i32,
}

/// Returns the 24-bit fixed-point reciprocal `((1 << 24) + window - 1) / window`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `window` is outside `1..=513`.
pub const fn window_reciprocal(window: i32) -> Result<u32, VnCoreError> {
    if window <= 0 || window > 2 * MAX_BLUR_RADIUS + 1 {
        return Err(VnCoreError::InvalidArg("blur window out of range"));
    }
    #[allow(clippy::cast_sign_loss, reason = "window > 0 checked above")]
    let w = window as u32;
    Ok((1u32 << 24).div_ceil(w))
}

/// Validates blur dimensions (`w > 0`, `h > 0`, `0 <= radius <= 256`, `w * h <= i32::MAX / 4`).
#[must_use]
pub const fn is_valid_blur_dimensions(w: i32, h: i32, radius: i32) -> bool {
    w > 0
        && h > 0
        && radius >= 0
        && radius <= MAX_BLUR_RADIUS
        && (w as i64) * (h as i64) <= (i32::MAX as i64) / 4
}

#[inline]
fn apply_bgr_lut_in_place(pixels: &mut [u8], lut: &[u8; 256]) {
    let (chunks, tail) = pixels.as_chunks_mut::<4>();
    for chunk in chunks {
        chunk[0] = lut[usize::from(chunk[0])];
        chunk[1] = lut[usize::from(chunk[1])];
        chunk[2] = lut[usize::from(chunk[2])];
    }
    if let [b, g, r] = tail {
        *b = lut[usize::from(*b)];
        *g = lut[usize::from(*g)];
        *r = lut[usize::from(*r)];
    }
}

/// Multiplies BGR channels in-place by `factor` clamped to `[0.0, 1.0]`, preserving alpha.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `factor` is non-finite.
pub fn darken_pixels_in_place(pixels: &mut [u8], factor: f32) -> Result<(), VnCoreError> {
    if !factor.is_finite() {
        return Err(VnCoreError::InvalidArg("darken factor must be finite"));
    }
    let clamped = factor.clamp(0.0, 1.0);
    if clamped.to_bits() == 1.0_f32.to_bits() {
        return Ok(());
    }
    let mut lut = [0u8; 256];
    for v in 0u8..=255 {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped is in [0.0, 1.0]; product fits in u8"
        )]
        {
            lut[usize::from(v)] = (f32::from(v) * clamped) as u8;
        }
    }
    apply_bgr_lut_in_place(pixels, &lut);
    Ok(())
}

/// Multiplies BGR channels in-place by `factor` clamped to `[0.0, 255.0]` (non-finite defaults to `1.0`).
pub fn brighten_bgra_in_place(pixels: &mut [u8], factor: f32) {
    let safe_factor = if factor.is_finite() {
        factor.clamp(0.0, 255.0)
    } else {
        1.0
    };
    if safe_factor.to_bits() == 1.0_f32.to_bits() {
        return;
    }
    let mut lut = [0u8; 256];
    for v in 0u8..=255 {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "Product is clamped to [0.0, 255.0]"
        )]
        {
            lut[usize::from(v)] = (f32::from(v) * safe_factor).min(255.0) as u8;
        }
    }
    apply_bgr_lut_in_place(pixels, &lut);
}

/// Performs a horizontal sliding-window box blur from `source` to `target` (tightly packed BGRA).
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if dimensions/radius are invalid or slices are too small.
pub fn box_blur_horizontal(
    source: &[u8],
    target: &mut [u8],
    dims: [i32; 3],
) -> Result<(), VnCoreError> {
    let spec = validate_packed_spec::<4>([source.len(), target.len()], dims)?;
    if spec.radius == 0 {
        let byte_len = spec.width * spec.height * 4;
        target[..byte_len].copy_from_slice(&source[..byte_len]);
        return Ok(());
    }
    box_blur_horizontal_strided::<4>(source, target, spec);
    Ok(())
}

/// Performs a vertical sliding-window box blur from `source` to `target` (tightly packed BGRA).
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if dimensions/radius are invalid or slices are too small.
pub fn box_blur_vertical(
    source: &[u8],
    target: &mut [u8],
    dims: [i32; 3],
) -> Result<(), VnCoreError> {
    let spec = validate_packed_spec::<4>([source.len(), target.len()], dims)?;
    if spec.radius == 0 {
        let byte_len = spec.width * spec.height * 4;
        target[..byte_len].copy_from_slice(&source[..byte_len]);
        return Ok(());
    }
    box_blur_vertical_strided::<4>(source, target, spec);
    Ok(())
}

/// Applies one separable box filter to a tightly packed, single-channel coverage mask.
/// Uses the same clamping and fixed-point rounding as the BGRA filter.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] for invalid dimensions, radius or buffer sizes.
pub fn box_blur_alpha(
    pixels: &mut [u8],
    scratch: &mut [u8],
    dims: [i32; 3],
) -> Result<(), VnCoreError> {
    let spec = validate_packed_spec::<1>([pixels.len(), scratch.len()], dims)?;
    if spec.radius == 0 {
        return Ok(());
    }
    let mut row_mask = RowNonZeroMask::new(spec.height);
    box_blur_horizontal_alpha(pixels, scratch, spec, &mut row_mask);
    box_blur_vertical_alpha(scratch, pixels, spec, &row_mask);
    Ok(())
}

struct RowNonZeroMask {
    enabled: bool,
    words: [u64; ROW_MASK_WORDS],
}

impl RowNonZeroMask {
    fn new(height: usize) -> Self {
        Self {
            enabled: height <= ROW_MASK_WORDS * 64,
            words: [0u64; ROW_MASK_WORDS],
        }
    }

    #[inline]
    fn mark(&mut self, y: usize) {
        if self.enabled {
            self.words[y >> 6] |= 1u64 << (y & 63);
        }
    }

    #[inline]
    fn is_nonzero(&self, y: usize) -> bool {
        !self.enabled || ((self.words[y >> 6] >> (y & 63)) & 1) != 0
    }
}

#[inline]
fn row_is_zero(row: &[u8]) -> bool {
    let (chunks, tail) = row.as_chunks::<32>();
    for chunk in chunks {
        let (words, _) = chunk.as_chunks::<8>();
        let acc = u64::from_ne_bytes(words[0])
            | u64::from_ne_bytes(words[1])
            | u64::from_ne_bytes(words[2])
            | u64::from_ne_bytes(words[3]);
        if acc != 0 {
            return false;
        }
    }
    tail.iter().all(|&b| b == 0)
}

#[inline]
fn split_eight_rows(buf: &[u8], width: usize) -> [&[u8]; 8] {
    let (r0, rest) = buf.split_at(width);
    let (r1, rest) = rest.split_at(width);
    let (r2, rest) = rest.split_at(width);
    let (r3, rest) = rest.split_at(width);
    let (r4, rest) = rest.split_at(width);
    let (r5, rest) = rest.split_at(width);
    let (r6, r7) = rest.split_at(width);
    [r0, r1, r2, r3, r4, r5, r6, r7]
}

#[inline]
fn split_eight_rows_mut(buf: &mut [u8], width: usize) -> [&mut [u8]; 8] {
    let (r0, rest) = buf.split_at_mut(width);
    let (r1, rest) = rest.split_at_mut(width);
    let (r2, rest) = rest.split_at_mut(width);
    let (r3, rest) = rest.split_at_mut(width);
    let (r4, rest) = rest.split_at_mut(width);
    let (r5, rest) = rest.split_at_mut(width);
    let (r6, r7) = rest.split_at_mut(width);
    [r0, r1, r2, r3, r4, r5, r6, r7]
}

#[inline]
fn init_alpha_eight_sums(sp: [&[u8]; 8], width: usize, radius: usize) -> [u32; 8] {
    let first_w = u32::try_from(radius + 1).unwrap_or(1);
    let last_x = width - 1;
    let mut sums: [u32; 8] = std::array::from_fn(|r| u32::from(sp[r][0]) * first_w);
    for dx in 1..=radius {
        let nx = dx.min(last_x);
        for r in 0..8 {
            sums[r] += u32::from(sp[r][nx]);
        }
    }
    sums
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    clippy::needless_range_loop,
    reason = "sum * reciprocal >> 24 fits u8 and pre-sliced 8-row loop eliminates bounds checks"
)]
fn blur_alpha_eight_mid(
    sp: [&[u8]; 8],
    dp: &mut [&mut [u8]; 8],
    sums: &mut [u32; 8],
    ([mid_start, mid_end, radius], reciprocal): ([usize; 3], u32),
) {
    let mid_len = mid_end - mid_start;
    let out_off = mid_start - radius;
    let in_off = mid_start + radius + 1;
    let [d0, d1, d2, d3, d4, d5, d6, d7] = dp;
    let md = [
        &mut d0[mid_start..mid_end],
        &mut d1[mid_start..mid_end],
        &mut d2[mid_start..mid_end],
        &mut d3[mid_start..mid_end],
        &mut d4[mid_start..mid_end],
        &mut d5[mid_start..mid_end],
        &mut d6[mid_start..mid_end],
        &mut d7[mid_start..mid_end],
    ];
    let mi = std::array::from_fn::<_, 8, _>(|r| &sp[r][in_off..in_off + mid_len]);
    let mo = std::array::from_fn::<_, 8, _>(|r| &sp[r][out_off..out_off + mid_len]);
    for i in 0..mid_len {
        for r in 0..8 {
            md[r][i] = (sums[r].wrapping_mul(reciprocal) >> 24) as u8;
            sums[r] = sums[r]
                .wrapping_add(u32::from(mi[r][i]))
                .wrapping_sub(u32::from(mo[r][i]));
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::needless_range_loop,
    reason = "sum * reciprocal >> 24 fits u8 and shared column index x walks 8 rows in lockstep"
)]
fn blur_alpha_eight_rows(
    sp: [&[u8]; 8],
    mut dp: [&mut [u8]; 8],
    (width, radius): (usize, usize),
    reciprocal: u32,
) {
    let mut sums = init_alpha_eight_sums(sp, width, radius);
    let last_x = width - 1;
    let mid_start = radius.min(width);
    let mid_end = width.saturating_sub(radius + 1).max(mid_start);
    for x in 0..mid_start {
        let in_x = (x + 1 + radius).min(last_x);
        for r in 0..8 {
            dp[r][x] = (sums[r].wrapping_mul(reciprocal) >> 24) as u8;
            sums[r] = sums[r]
                .wrapping_add(u32::from(sp[r][in_x]))
                .wrapping_sub(u32::from(sp[r][0]));
        }
    }
    if mid_start < mid_end {
        blur_alpha_eight_mid(
            sp,
            &mut dp,
            &mut sums,
            ([mid_start, mid_end, radius], reciprocal),
        );
    }
    for x in mid_end..width {
        let out_x = x.saturating_sub(radius);
        for r in 0..8 {
            dp[r][x] = (sums[r].wrapping_mul(reciprocal) >> 24) as u8;
            sums[r] = sums[r]
                .wrapping_add(u32::from(sp[r][last_x]))
                .wrapping_sub(u32::from(sp[r][out_x]));
        }
    }
}

fn blur_alpha_single_row(
    src: &[u8],
    dst: &mut [u8],
    (width, radius): (usize, usize),
    reciprocal: u32,
) {
    let first_w = u32::try_from(radius + 1).unwrap_or(1);
    let last_x = width - 1;
    let mut sum = [u32::from(src[0]) * first_w];
    for dx in 1..=radius {
        sum[0] += u32::from(src[dx.min(last_x)]);
    }
    blur_horizontal_row::<1>(src, dst, &mut sum, ([width, radius], reciprocal));
}

fn blur_alpha_eight_sparse(
    sp: [&[u8]; 8],
    dp: [&mut [u8]; 8],
    nz_mask: u8,
    ((width, radius), reciprocal): ((usize, usize), u32),
) {
    for (r, d_row) in dp.into_iter().enumerate() {
        if (nz_mask & (1u8 << r)) == 0 {
            d_row.fill(0);
        } else {
            blur_alpha_single_row(sp[r], d_row, (width, radius), reciprocal);
        }
    }
}

fn blur_alpha_eight_block(
    (s8, d8): (&[u8], &mut [u8]),
    (y_base, width, radius, reciprocal): (usize, usize, usize, u32),
    row_mask: &mut RowNonZeroMask,
) {
    let sp = split_eight_rows(s8, width);
    let mut nz_mask = 0u8;
    for (r, row) in sp.iter().enumerate() {
        if !row_is_zero(row) {
            nz_mask |= 1u8 << r;
            row_mask.mark(y_base + r);
        }
    }
    if nz_mask == 0 {
        d8.fill(0);
    } else if nz_mask.count_ones() >= 4 {
        let dp = split_eight_rows_mut(d8, width);
        blur_alpha_eight_rows(sp, dp, (width, radius), reciprocal);
    } else {
        let dp = split_eight_rows_mut(d8, width);
        blur_alpha_eight_sparse(sp, dp, nz_mask, ((width, radius), reciprocal));
    }
}

fn box_blur_horizontal_alpha(
    source: &[u8],
    target: &mut [u8],
    spec: BlurPlaneSpec,
    row_mask: &mut RowNonZeroMask,
) {
    let window = 2 * spec.radius + 1;
    let reciprocal = window_reciprocal(window).unwrap_or(1u32 << 24);
    #[allow(clippy::cast_sign_loss, reason = "radius >= 0")]
    let radius = spec.radius as usize;
    let total = spec.width * spec.height;
    let mut s_it = source[..total].chunks_exact(spec.width * 8);
    let mut d_it = target[..total].chunks_exact_mut(spec.width * 8);
    let mut y_base = 0usize;
    for (s8, d8) in s_it.by_ref().zip(d_it.by_ref()) {
        blur_alpha_eight_block((s8, d8), (y_base, spec.width, radius, reciprocal), row_mask);
        y_base += 8;
    }
    for (offset, (s_row, d_row)) in s_it
        .remainder()
        .chunks_exact(spec.width)
        .zip(d_it.into_remainder().chunks_exact_mut(spec.width))
        .enumerate()
    {
        if row_is_zero(s_row) {
            d_row.fill(0);
        } else {
            row_mask.mark(y_base + offset);
            blur_alpha_single_row(s_row, d_row, (spec.width, radius), reciprocal);
        }
    }
}

/// Runs `passes` separable box blur passes followed by in-place darkening on tightly packed BGRA.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if dimensions, `passes`, `darken_factor`, or slice sizes are invalid.
pub fn fast_blur_bgra32(
    pixels: &mut [u8],
    scratch: &mut [u8],
    params: FastBlurParams,
) -> Result<(), VnCoreError> {
    if params.passes < 0 || !params.darken_factor.is_finite() {
        return Err(VnCoreError::InvalidArg("invalid fast-blur parameters"));
    }
    let spec = validate_packed_spec::<4>(
        [pixels.len(), scratch.len()],
        [params.width, params.height, params.radius],
    )?;
    if params.radius >= 1 {
        for _ in 0..params.passes {
            box_blur_horizontal_strided::<4>(pixels, scratch, spec);
            box_blur_vertical_strided::<4>(scratch, pixels, spec);
        }
    }
    let packed_len = spec.width * spec.height * 4;
    darken_pixels_in_place(&mut pixels[..packed_len], params.darken_factor)
}

/// Composites `subject_layer` onto `background` using an elliptical smoothstep mask.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if dimensions, strides, or buffer lengths are invalid.
pub fn composite_subject_layers(
    background: &mut [u8],
    subject_layer: &[u8],
    params: SubjectCompositeParams,
) -> Result<(), VnCoreError> {
    validate_composite_bounds(background.len(), subject_layer.len(), params)?;

    let norm_x = finite_clamp(params.center_x, 0.0, 1.0, 0.5);
    let norm_y = finite_clamp(params.center_y, 0.0, 1.0, 0.5);
    let norm_w = finite_clamp(params.sub_width, 0.0, 1.0, 0.36);
    let norm_h = finite_clamp(params.sub_height, 0.0, 1.0, 0.44);

    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_sign_loss,
        reason = "Dimensions and strides are positive and <= 16384"
    )]
    let (w, h, bg_s, sub_s) = (
        params.width as usize,
        params.height as usize,
        params.bg_stride as usize,
        params.sub_stride as usize,
    );
    #[allow(clippy::cast_precision_loss, reason = "w, h <= 16384 exact in f32")]
    let (wf, hf) = (w as f32, h as f32);
    let ellipse_x = norm_x * wf;
    let ellipse_y = norm_y * hf;
    let inv_width = 1.0 / (wf * 0.18).max(norm_w * wf * 0.55);
    let inv_height = 1.0 / (hf * 0.22).max(norm_h * hf * 0.55);

    for y in 0..h {
        #[allow(clippy::cast_precision_loss, reason = "y < 16384")]
        let dy = (y as f32 - ellipse_y) * inv_height;
        let bg_row = &mut background[y * bg_s..y * bg_s + w * 4];
        let sub_row = &subject_layer[y * sub_s..y * sub_s + w * 4];
        blend_composite_row(bg_row, sub_row, [ellipse_x, inv_width, dy * dy]);
    }
    Ok(())
}

/// Executes full subject-aware blur + darken + brighten + composite with zero heap allocations.
///
/// Preserves row padding bytes in `background` when `stride > width * 4`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if dimensions, strides, radii, or slice lengths are invalid.
pub fn subject_blur_bgra32(
    background: &mut [u8],
    subject_layer: &mut [u8],
    scratch: &mut [u8],
    params: SubjectBlurParams,
) -> Result<(), VnCoreError> {
    validate_subject_blur_params(background.len(), subject_layer.len(), scratch.len(), params)?;
    #[allow(clippy::cast_sign_loss, reason = "Positive validated dimensions")]
    let (w, h, stride) = (
        params.width as usize,
        params.height as usize,
        params.stride as usize,
    );
    let packed_stride = w * 4;
    let packed_len = packed_stride * h;

    copy_strided_to_packed(background, stride, &mut subject_layer[..packed_len], [w, h]);
    blur_subject_background(background, scratch, [w, h, stride], params.bg_radius);
    darken_strided_bgra(background, [w, h, stride], params.bg_darken)?;
    blur_and_brighten_subject(
        &mut subject_layer[..packed_len],
        &mut scratch[..packed_len],
        [w, h],
        (params.sub_radius, params.sub_brighten),
    );

    composite_subject_layers(
        background,
        &subject_layer[..packed_len],
        SubjectCompositeParams {
            width: params.width,
            height: params.height,
            bg_stride: params.stride,
            sub_stride: i32::try_from(packed_stride).unwrap_or(i32::MAX),
            center_x: params.center_x,
            center_y: params.center_y,
            sub_width: params.sub_width,
            sub_height: params.sub_height,
        },
    )
}

fn blur_subject_background(
    background: &mut [u8],
    scratch: &mut [u8],
    geom: [usize; 3],
    bg_radius: i32,
) {
    if bg_radius < 1 {
        return;
    }
    let [w, h, stride] = geom;
    let packed_stride = w * 4;
    let to_scratch = BlurPlaneSpec {
        width: w,
        height: h,
        src_stride: stride,
        dst_stride: packed_stride,
        radius: bg_radius,
    };
    let to_bg = BlurPlaneSpec {
        width: w,
        height: h,
        src_stride: packed_stride,
        dst_stride: stride,
        radius: bg_radius,
    };
    for _ in 0..2 {
        box_blur_horizontal_strided::<4>(background, scratch, to_scratch);
        box_blur_vertical_strided::<4>(scratch, background, to_bg);
    }
}

fn blur_and_brighten_subject(
    subject_layer: &mut [u8],
    scratch: &mut [u8],
    dims: [usize; 2],
    sub_opts: (i32, f32),
) {
    let [w, h] = dims;
    let (sub_radius, sub_brighten) = sub_opts;
    let packed_stride = w * 4;
    if sub_radius >= 1 {
        let spec = BlurPlaneSpec {
            width: w,
            height: h,
            src_stride: packed_stride,
            dst_stride: packed_stride,
            radius: sub_radius,
        };
        box_blur_horizontal_strided::<4>(subject_layer, scratch, spec);
        box_blur_vertical_strided::<4>(scratch, subject_layer, spec);
    }
    brighten_bgra_in_place(subject_layer, sub_brighten);
}

#[allow(
    clippy::cast_sign_loss,
    reason = "Dimensions are positive and checked against i32::MAX / 4"
)]
fn validate_packed_spec<const CHANNELS: usize>(
    lens: [usize; 2],
    dims: [i32; 3],
) -> Result<BlurPlaneSpec, VnCoreError> {
    let [src_len, dst_len] = lens;
    let [w, h, radius] = dims;
    if !is_valid_blur_dimensions(w, h, radius) {
        return Err(VnCoreError::InvalidArg("invalid blur dimensions or radius"));
    }
    let width = w as usize;
    let height = h as usize;
    let stride = width * CHANNELS;
    let needed = stride * height;
    if src_len < needed || dst_len < needed {
        return Err(VnCoreError::InvalidArg(
            "blur buffer smaller than packed image",
        ));
    }
    Ok(BlurPlaneSpec {
        width,
        height,
        src_stride: stride,
        dst_stride: stride,
        radius,
    })
}

fn box_blur_horizontal_strided<const CHANNELS: usize>(
    source: &[u8],
    target: &mut [u8],
    spec: BlurPlaneSpec,
) {
    let window = 2 * spec.radius + 1;
    let reciprocal = window_reciprocal(window).unwrap_or(1u32 << 24);
    #[allow(clippy::cast_sign_loss, reason = "radius >= 0")]
    let radius = spec.radius as usize;
    let first_edge_count = u32::try_from(radius + 1).unwrap_or(1);
    let last_x = spec.width - 1;

    for y in 0..spec.height {
        let src = &source[y * spec.src_stride..y * spec.src_stride + spec.width * CHANNELS];
        let dst = &mut target[y * spec.dst_stride..y * spec.dst_stride + spec.width * CHANNELS];
        let mut sum: [u32; CHANNELS] =
            std::array::from_fn(|c| u32::from(src[c]) * first_edge_count);
        for dx in 1..=radius {
            let nx = dx.min(last_x) * CHANNELS;
            for c in 0..CHANNELS {
                sum[c] += u32::from(src[nx + c]);
            }
        }
        blur_horizontal_row(src, dst, &mut sum, ([spec.width, radius], reciprocal));
    }
}

#[inline]
fn blur_horizontal_row<const CHANNELS: usize>(
    src: &[u8],
    dst: &mut [u8],
    sum: &mut [u32; CHANNELS],
    geom_and_recip: ([usize; 2], u32),
) {
    let ([width, radius], reciprocal) = geom_and_recip;
    let last_x = width - 1;
    let mid_start = radius.min(width);
    let mid_end = width.saturating_sub(radius + 1).max(mid_start);

    blur_horiz_clamped(src, dst, sum, (0..mid_start, [radius, last_x], reciprocal));
    blur_horiz_interior(src, dst, sum, ([mid_start, mid_end, radius], reciprocal));
    blur_horiz_clamped(
        src,
        dst,
        sum,
        (mid_end..width, [radius, last_x], reciprocal),
    );
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "sum[c] * reciprocal >> 24 fits u8"
)]
fn blur_horiz_clamped<const CHANNELS: usize>(
    src: &[u8],
    dst: &mut [u8],
    sum: &mut [u32; CHANNELS],
    cfg: (std::ops::Range<usize>, [usize; 2], u32),
) {
    let (range, [radius, last_x], reciprocal) = cfg;
    for x in range {
        let out_off = x * CHANNELS;
        for c in 0..CHANNELS {
            dst[out_off + c] = ((sum[c] * reciprocal) >> 24) as u8;
        }
        let out_x = x.saturating_sub(radius) * CHANNELS;
        let in_x = (x + 1 + radius).min(last_x) * CHANNELS;
        for c in 0..CHANNELS {
            sum[c] = sum[c] + u32::from(src[in_x + c]) - u32::from(src[out_x + c]);
        }
    }
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "sum[c] * reciprocal >> 24 fits u8"
)]
fn blur_horiz_interior<const CHANNELS: usize>(
    src: &[u8],
    dst: &mut [u8],
    sum: &mut [u32; CHANNELS],
    cfg: ([usize; 3], u32),
) {
    let ([start, end, radius], reciprocal) = cfg;
    if start >= end {
        return;
    }
    let count = end - start;
    let (dst_px, _) = dst[start * CHANNELS..end * CHANNELS].as_chunks_mut::<CHANNELS>();
    let (in_px, _) = src[(start + radius + 1) * CHANNELS..].as_chunks::<CHANNELS>();
    let (out_px, _) = src[(start - radius) * CHANNELS..].as_chunks::<CHANNELS>();
    for ((d, &inp), &outp) in dst_px.iter_mut().zip(&in_px[..count]).zip(&out_px[..count]) {
        for c in 0..CHANNELS {
            d[c] = ((sum[c] * reciprocal) >> 24) as u8;
            sum[c] = sum[c] + u32::from(inp[c]) - u32::from(outp[c]);
        }
    }
}

fn box_blur_vertical_strided<const CHANNELS: usize>(
    source: &[u8],
    target: &mut [u8],
    spec: BlurPlaneSpec,
) {
    let window = 2 * spec.radius + 1;
    let reciprocal = window_reciprocal(window).unwrap_or(1u32 << 24);
    #[allow(clippy::cast_sign_loss, reason = "radius >= 0")]
    let radius = spec.radius as usize;
    let first_edge_count = i32::try_from(radius + 1).unwrap_or(1);
    let row_bytes = spec.width * CHANNELS;
    let mut sums = [0i32; VERTICAL_STRIP_WIDTH];

    for strip in (0..row_bytes).step_by(VERTICAL_STRIP_WIDTH) {
        let count = VERTICAL_STRIP_WIDTH.min(row_bytes - strip);
        init_vertical_strip(
            source,
            spec,
            [strip, count, radius],
            (first_edge_count, &mut sums),
        );
        run_vertical_strip(
            (source, target),
            spec,
            [strip, count, radius],
            (reciprocal, &mut sums),
        );
    }
}

fn init_vertical_strip(
    source: &[u8],
    spec: BlurPlaneSpec,
    strip_dims: [usize; 3],
    state: (i32, &mut [i32; VERTICAL_STRIP_WIDTH]),
) {
    let [strip, count, radius] = strip_dims;
    let (first_edge_count, sums) = state;
    let first_row = &source[strip..strip + count];
    for c in 0..count {
        sums[c] = i32::from(first_row[c]) * first_edge_count;
    }
    let last_y = spec.height - 1;
    for dy in 1..=radius {
        let row_off = dy.min(last_y) * spec.src_stride + strip;
        let row = &source[row_off..row_off + count];
        for c in 0..count {
            sums[c] += i32::from(row[c]);
        }
    }
}

fn run_vertical_strip(
    (source, target): (&[u8], &mut [u8]),
    spec: BlurPlaneSpec,
    [strip, count, radius]: [usize; 3],
    (reciprocal, sums): (u32, &mut [i32; VERTICAL_STRIP_WIDTH]),
) {
    let last_y = spec.height - 1;
    let top_end = spec.height.min(radius);
    let bot_start = top_end.max(spec.height.saturating_sub(radius + 1));
    let src_row =
        |y: usize| &source[y * spec.src_stride + strip..y * spec.src_stride + strip + count];
    let mut step = |y: usize, add_row: &[u8], sub_row: &[u8]| {
        let dst = y * spec.dst_stride + strip;
        let out = &mut target[dst..dst + count];
        step_vertical_row(out, &mut sums[..count], (add_row, sub_row), reciprocal);
    };
    let row0 = src_row(0);
    for y in 0..top_end {
        step(y, src_row((y + radius + 1).min(last_y)), row0);
    }
    for y in top_end..bot_start {
        step(y, src_row(y + radius + 1), src_row(y - radius));
    }
    let last_row = src_row(last_y);
    for y in bot_start..spec.height {
        step(y, last_row, src_row(y.saturating_sub(radius)));
    }
}

#[inline]
#[allow(
    clippy::cast_sign_loss,
    clippy::cast_possible_truncation,
    reason = "sums[c] >= 0 and scaled result fits in u8"
)]
fn step_vertical_row(
    dst_row: &mut [u8],
    sums: &mut [i32],
    src_rows: (&[u8], &[u8]),
    reciprocal: u32,
) {
    let (in_row, out_row) = src_rows;
    let (dst_chunks, dst_tail) = dst_row.as_chunks_mut::<32>();
    let (sum_chunks, sum_tail) = sums.as_chunks_mut::<32>();
    let (in_chunks, in_tail) = in_row.as_chunks::<32>();
    let (out_chunks, out_tail) = out_row.as_chunks::<32>();
    for (((d, s), inp), outp) in dst_chunks
        .iter_mut()
        .zip(sum_chunks)
        .zip(in_chunks)
        .zip(out_chunks)
    {
        for c in 0..32 {
            d[c] = ((s[c] as u32).wrapping_mul(reciprocal) >> 24) as u8;
            s[c] = s[c].wrapping_add(i32::from(inp[c]) - i32::from(outp[c]));
        }
    }
    for (((d, s), &inp), &outp) in dst_tail.iter_mut().zip(sum_tail).zip(in_tail).zip(out_tail) {
        *d = ((*s as u32).wrapping_mul(reciprocal) >> 24) as u8;
        *s = s.wrapping_add(i32::from(inp) - i32::from(outp));
    }
}

#[inline]
#[allow(
    clippy::cast_sign_loss,
    clippy::cast_possible_truncation,
    reason = "sums[c] >= 0 and scaled result fits in u8"
)]
fn step_vertical_write_only(dst_row: &mut [u8], sums: &[i32], reciprocal: u32) {
    let (dst_chunks, dst_tail) = dst_row.as_chunks_mut::<32>();
    let (sum_chunks, sum_tail) = sums.as_chunks::<32>();
    for (d, s) in dst_chunks.iter_mut().zip(sum_chunks) {
        for c in 0..32 {
            d[c] = ((s[c] as u32).wrapping_mul(reciprocal) >> 24) as u8;
        }
    }
    for (d, &s) in dst_tail.iter_mut().zip(sum_tail) {
        *d = ((s as u32).wrapping_mul(reciprocal) >> 24) as u8;
    }
}

#[inline]
#[allow(
    clippy::cast_sign_loss,
    clippy::cast_possible_truncation,
    reason = "sums[c] >= 0 and scaled result fits in u8"
)]
fn step_vertical_add_only(dst_row: &mut [u8], sums: &mut [i32], in_row: &[u8], reciprocal: u32) {
    let (dst_chunks, dst_tail) = dst_row.as_chunks_mut::<32>();
    let (sum_chunks, sum_tail) = sums.as_chunks_mut::<32>();
    let (in_chunks, in_tail) = in_row.as_chunks::<32>();
    for ((d, s), inp) in dst_chunks.iter_mut().zip(sum_chunks).zip(in_chunks) {
        for c in 0..32 {
            d[c] = ((s[c] as u32).wrapping_mul(reciprocal) >> 24) as u8;
            s[c] = s[c].wrapping_add(i32::from(inp[c]));
        }
    }
    for ((d, s), &inp) in dst_tail.iter_mut().zip(sum_tail).zip(in_tail) {
        *d = ((*s as u32).wrapping_mul(reciprocal) >> 24) as u8;
        *s = s.wrapping_add(i32::from(inp));
    }
}

#[inline]
#[allow(
    clippy::cast_sign_loss,
    clippy::cast_possible_truncation,
    reason = "sums[c] >= 0 and scaled result fits in u8"
)]
fn step_vertical_sub_only(dst_row: &mut [u8], sums: &mut [i32], out_row: &[u8], reciprocal: u32) {
    let (dst_chunks, dst_tail) = dst_row.as_chunks_mut::<32>();
    let (sum_chunks, sum_tail) = sums.as_chunks_mut::<32>();
    let (out_chunks, out_tail) = out_row.as_chunks::<32>();
    for ((d, s), outp) in dst_chunks.iter_mut().zip(sum_chunks).zip(out_chunks) {
        for c in 0..32 {
            d[c] = ((s[c] as u32).wrapping_mul(reciprocal) >> 24) as u8;
            s[c] = s[c].wrapping_sub(i32::from(outp[c]));
        }
    }
    for ((d, s), &outp) in dst_tail.iter_mut().zip(sum_tail).zip(out_tail) {
        *d = ((*s as u32).wrapping_mul(reciprocal) >> 24) as u8;
        *s = s.wrapping_sub(i32::from(outp));
    }
}

#[inline]
fn load_row_into_sums(sums: &mut [i32], in_row: &[u8]) {
    let (sum_chunks, sum_tail) = sums.as_chunks_mut::<32>();
    let (in_chunks, in_tail) = in_row.as_chunks::<32>();
    for (s, inp) in sum_chunks.iter_mut().zip(in_chunks) {
        for c in 0..32 {
            s[c] = i32::from(inp[c]);
        }
    }
    for (s, &inp) in sum_tail.iter_mut().zip(in_tail) {
        *s = i32::from(inp);
    }
}

fn init_vertical_strip_alpha(
    source: &[u8],
    (spec, row_mask): (BlurPlaneSpec, &RowNonZeroMask),
    [strip, count, radius]: [usize; 3],
    (first_edge_count, sums): (i32, &mut [i32; VERTICAL_STRIP_WIDTH]),
) -> usize {
    let mut active = if row_mask.is_nonzero(0) {
        let first_row = &source[strip..strip + count];
        for c in 0..count {
            sums[c] = i32::from(first_row[c]) * first_edge_count;
        }
        radius + 1
    } else {
        sums[..count].fill(0);
        0
    };
    let last_y = spec.height - 1;
    for dy in 1..=radius {
        let ny = dy.min(last_y);
        if row_mask.is_nonzero(ny) {
            let row_off = ny * spec.src_stride + strip;
            let row = &source[row_off..row_off + count];
            for c in 0..count {
                sums[c] += i32::from(row[c]);
            }
            active += 1;
        }
    }
    active
}

fn run_vertical_strip_alpha(
    (source, target): (&[u8], &mut [u8]),
    (spec, row_mask): (BlurPlaneSpec, &RowNonZeroMask),
    [strip, count, radius]: [usize; 3],
    (reciprocal, sums, mut active): (u32, &mut [i32; VERTICAL_STRIP_WIDTH], usize),
) {
    let last_y = spec.height - 1;
    let src_row =
        |y: usize| &source[y * spec.src_stride + strip..y * spec.src_stride + strip + count];
    for y in 0..spec.height {
        let add_y = (y + radius + 1).min(last_y);
        let sub_y = y.saturating_sub(radius);
        let add_nz = row_mask.is_nonzero(add_y);
        let sub_nz = row_mask.is_nonzero(sub_y);
        let dst = y * spec.dst_stride + strip;
        let out = &mut target[dst..dst + count];
        if active == 0 {
            out.fill(0);
            if add_nz {
                load_row_into_sums(&mut sums[..count], src_row(add_y));
            }
        } else {
            match (add_nz, sub_nz) {
                (false, false) => step_vertical_write_only(out, &sums[..count], reciprocal),
                (true, false) => {
                    step_vertical_add_only(out, &mut sums[..count], src_row(add_y), reciprocal);
                }
                (false, true) => {
                    step_vertical_sub_only(out, &mut sums[..count], src_row(sub_y), reciprocal);
                }
                (true, true) => step_vertical_row(
                    out,
                    &mut sums[..count],
                    (src_row(add_y), src_row(sub_y)),
                    reciprocal,
                ),
            }
        }
        active = active + usize::from(add_nz) - usize::from(sub_nz);
    }
}

fn box_blur_vertical_alpha(
    source: &[u8],
    target: &mut [u8],
    spec: BlurPlaneSpec,
    row_mask: &RowNonZeroMask,
) {
    let window = 2 * spec.radius + 1;
    let reciprocal = window_reciprocal(window).unwrap_or(1u32 << 24);
    #[allow(clippy::cast_sign_loss, reason = "radius >= 0")]
    let radius = spec.radius as usize;
    let first_edge_count = i32::try_from(radius + 1).unwrap_or(1);
    let row_bytes = spec.width;
    let mut sums = [0i32; VERTICAL_STRIP_WIDTH];

    for strip in (0..row_bytes).step_by(VERTICAL_STRIP_WIDTH) {
        let count = VERTICAL_STRIP_WIDTH.min(row_bytes - strip);
        let active = init_vertical_strip_alpha(
            source,
            (spec, row_mask),
            [strip, count, radius],
            (first_edge_count, &mut sums),
        );
        run_vertical_strip_alpha(
            (source, target),
            (spec, row_mask),
            [strip, count, radius],
            (reciprocal, &mut sums, active),
        );
    }
}

#[inline]
fn compute_blend_weight(distance_squared: f32, inv_feather: f32) -> f32 {
    if distance_squared <= 1.0 {
        return 1.0;
    }
    let u = (distance_squared.sqrt() - 1.0) * inv_feather;
    if u >= 1.0 {
        return 0.0;
    }
    1.0 - u * u * (3.0 - 2.0 * u)
}

#[inline]
fn finite_clamp(v: f32, lo: f32, hi: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback
    }
}

fn blend_composite_row(bg_row: &mut [u8], sub_row: &[u8], ellipse: [f32; 3]) {
    const FEATHER: f32 = 0.40;
    const INV_FEATHER: f32 = 2.5;
    const OUTER_SQ: f32 = (1.0 + FEATHER) * (1.0 + FEATHER);
    let [ellipse_x, inv_rx, dy_sq] = ellipse;
    let (bg_pxs, _) = bg_row.as_chunks_mut::<4>();
    if dy_sq >= OUTER_SQ {
        for bg_px in bg_pxs {
            bg_px[3] = 255;
        }
        return;
    }
    let (sub_pxs, _) = sub_row.as_chunks::<4>();
    for (x, (bg_px, sub_px)) in bg_pxs.iter_mut().zip(sub_pxs.iter()).enumerate() {
        #[allow(clippy::cast_precision_loss, reason = "x < 16384")]
        let dx = (x as f32 - ellipse_x) * inv_rx;
        let d2 = dx * dx + dy_sq;
        if d2 <= 1.0 {
            *bg_px = [sub_px[0], sub_px[1], sub_px[2], 255];
        } else if d2 >= OUTER_SQ {
            bg_px[3] = 255;
        } else {
            let t = compute_blend_weight(d2, INV_FEATHER);
            blend_pixel_feather(bg_px, *sub_px, t);
        }
    }
}

#[inline]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "t in [0,1] keeps interpolated channel in [0,255]"
)]
fn blend_pixel_feather(bg_px: &mut [u8; 4], sub_px: [u8; 4], t: f32) {
    bg_px[0] =
        (f32::from(bg_px[0]) + (i32::from(sub_px[0]) - i32::from(bg_px[0])) as f32 * t) as u8;
    bg_px[1] =
        (f32::from(bg_px[1]) + (i32::from(sub_px[1]) - i32::from(bg_px[1])) as f32 * t) as u8;
    bg_px[2] =
        (f32::from(bg_px[2]) + (i32::from(sub_px[2]) - i32::from(bg_px[2])) as f32 * t) as u8;
    bg_px[3] = 255;
}

#[allow(clippy::cast_sign_loss, reason = "Checked positive dimensions")]
fn validate_composite_bounds(
    bg_len: usize,
    sub_len: usize,
    params: SubjectCompositeParams,
) -> Result<(), VnCoreError> {
    if params.width <= 0
        || params.height <= 0
        || params.width > MAX_IMAGE_DIM
        || params.height > MAX_IMAGE_DIM
        || i64::from(params.bg_stride) < i64::from(params.width) * 4
        || i64::from(params.sub_stride) < i64::from(params.width) * 4
    {
        return Err(VnCoreError::InvalidArg("invalid composite dimensions"));
    }
    let w = params.width as usize;
    let h = params.height as usize;
    let bg_req = (h - 1) * (params.bg_stride as usize) + w * 4;
    let sub_req = (h - 1) * (params.sub_stride as usize) + w * 4;
    if bg_len < bg_req || sub_len < sub_req {
        return Err(VnCoreError::InvalidArg("composite buffer too small"));
    }
    Ok(())
}

#[allow(clippy::cast_sign_loss, reason = "Checked positive dimensions")]
fn validate_subject_blur_params(
    bg_len: usize,
    sub_len: usize,
    scratch_len: usize,
    params: SubjectBlurParams,
) -> Result<(), VnCoreError> {
    if params.width <= 0
        || params.height <= 0
        || params.width > MAX_IMAGE_DIM
        || params.height > MAX_IMAGE_DIM
        || i64::from(params.stride) < i64::from(params.width) * 4
        || i64::from(params.stride) * i64::from(params.height) > i64::from(i32::MAX)
        || params.bg_radius < 0
        || params.bg_radius > MAX_BLUR_RADIUS
        || params.sub_radius < 0
        || params.sub_radius > MAX_BLUR_RADIUS
    {
        return Err(VnCoreError::InvalidArg("invalid subject-blur parameters"));
    }
    let w = params.width as usize;
    let h = params.height as usize;
    let bg_req = (h - 1) * (params.stride as usize) + w * 4;
    let packed_req = w * 4 * h;
    if bg_len < bg_req || sub_len < packed_req || scratch_len < packed_req {
        return Err(VnCoreError::InvalidArg("subject-blur buffer too small"));
    }
    Ok(())
}

fn copy_strided_to_packed(src: &[u8], src_stride: usize, dst: &mut [u8], dims: [usize; 2]) {
    let [width, height] = dims;
    let row_bytes = width * 4;
    if src_stride == row_bytes {
        dst.copy_from_slice(&src[..row_bytes * height]);
        return;
    }
    for y in 0..height {
        let s_row = &src[y * src_stride..y * src_stride + row_bytes];
        let d_row = &mut dst[y * row_bytes..(y + 1) * row_bytes];
        d_row.copy_from_slice(s_row);
    }
}

fn darken_strided_bgra(
    pixels: &mut [u8],
    geom: [usize; 3],
    factor: f32,
) -> Result<(), VnCoreError> {
    let [width, height, stride] = geom;
    let row_bytes = width * 4;
    if stride == row_bytes {
        return darken_pixels_in_place(&mut pixels[..row_bytes * height], factor);
    }
    for y in 0..height {
        let row = &mut pixels[y * stride..y * stride + row_bytes];
        darken_pixels_in_place(row, factor)?;
    }
    Ok(())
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
    fn alpha_blur_matches_bgra_at_clamped_edges_and_strip_boundaries() -> Result<(), VnCoreError> {
        for dims in [[1, 1, 4], [3, 5, 8], [17, 2, 0], [43, 13, 3], [527, 7, 2]] {
            let [width, height, _] = dims;
            let count = usize::try_from(width * height).unwrap();
            let mut alpha: Vec<u8> = (0u8..=255)
                .cycle()
                .take(count)
                .map(|n| n.wrapping_mul(53))
                .collect();
            let mut bgra: Vec<u8> = alpha.iter().flat_map(|&a| [a / 2, 0, 1, a]).collect();
            let mut scratch = vec![0; bgra.len()];
            box_blur_horizontal(&bgra, &mut scratch, dims)?;
            box_blur_vertical(&scratch, &mut bgra, dims)?;
            box_blur_alpha(&mut alpha, &mut scratch[..count], dims)?;
            let (pixels, remainder) = bgra.as_chunks::<4>();
            assert_eq!(remainder, &[] as &[u8]);
            assert!(
                alpha.iter().copied().eq(pixels.iter().map(|p| p[3])),
                "{dims:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn alpha_blur_rejects_invalid_geometry_before_writing() {
        let mut pixels = [71; 12];
        for dims in [
            [4, 4, 1],
            [0, 4, 1],
            [3, 4, -1],
            [3, 4, MAX_BLUR_RADIUS + 1],
        ] {
            assert!(box_blur_alpha(&mut pixels, &mut [0; 16], dims).is_err());
        }
        assert!(box_blur_alpha(&mut pixels, &mut [0; 11], [4, 3, 1]).is_err());
        assert_eq!(pixels, [71; 12]);
    }

    #[test]
    fn fast_blur_preserves_uniform_image_and_darkens() {
        let mut pixels = [200u8, 120, 80, 255].repeat(16 * 16);
        let mut scratch = vec![0u8; pixels.len()];
        fast_blur_bgra32(
            &mut pixels,
            &mut scratch,
            FastBlurParams {
                width: 16,
                height: 16,
                radius: 2,
                passes: 2,
                darken_factor: 0.5,
            },
        )
        .unwrap();
        assert_eq!(&pixels[..4], &[100, 60, 40, 255]);
    }

    #[test]
    fn subject_blur_preserves_row_padding_sentinel() {
        let (w, h, stride) = (16, 16, 80);
        let mut bg = vec![0u8; h * stride];
        for y in 0..h {
            for x in 0..w {
                let i = y * stride + x * 4;
                bg[i..i + 4].copy_from_slice(&[100, 100, 100, 90]);
            }
        }
        bg[w * 4] = 0xAB;
        let (mut sub, mut scratch) = (vec![0u8; w * 4 * h], vec![0u8; w * 4 * h]);
        let params = SubjectBlurParams {
            width: 16,
            height: 16,
            stride: 80,
            center_x: 0.5,
            center_y: 0.5,
            sub_width: 0.25,
            sub_height: 0.25,
            bg_radius: 2,
            sub_radius: 1,
            bg_darken: 0.5,
            sub_brighten: 1.5,
        };
        subject_blur_bgra32(&mut bg, &mut sub, &mut scratch, params).unwrap();
        assert_eq!(bg[w * 4], 0xAB);
        let center_idx = (h / 2) * stride + (w / 2) * 4;
        assert_eq!(&bg[center_idx..center_idx + 4], &[150, 150, 150, 255]);
        assert_eq!(&bg[0..4], &[50, 50, 50, 255]);
    }

    #[test]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "test verifies exact f32-to-u8 truncation parity"
    )]
    fn darken_and_brighten_lut_match_direct_f32_math() {
        let base: Vec<u8> = (0u8..=255).flat_map(|v| [v, v, v, 0xCA]).collect();
        for factor in [0.0f32, 0.5, 1.0] {
            let mut buf = base.clone();
            darken_pixels_in_place(&mut buf, factor).unwrap();
            for (v, chunk) in buf.as_chunks::<4>().0.iter().enumerate() {
                let expected = (f32::from(u8::try_from(v).unwrap()) * factor) as u8;
                assert_eq!(chunk, &[expected, expected, expected, 0xCA]);
            }
        }
        for factor in [0.0f32, 1.0, 1.35] {
            let mut buf = base.clone();
            brighten_bgra_in_place(&mut buf, factor);
            for (v, chunk) in buf.as_chunks::<4>().0.iter().enumerate() {
                let expected = (f32::from(u8::try_from(v).unwrap()) * factor).min(255.0) as u8;
                assert_eq!(chunk, &[expected, expected, expected, 0xCA]);
            }
        }
    }

    #[test]
    fn box_blur_alpha_multi_row_matches_single_row_reference() {
        for (w, h, r) in [
            (17i32, 1i32, 3i32),
            (31, 9, 5),
            (64, 25, 11),
            (128, 128, 7),
            (10, 12, 20),
        ] {
            let len = usize::try_from(w * h).unwrap();
            let src: Vec<u8> = (0..len)
                .map(|i| u8::try_from((i.wrapping_mul(73) ^ 0x3C) & 0xFF).unwrap())
                .collect();
            let mut fast = src.clone();
            let mut fast_scratch = vec![0u8; len];
            box_blur_alpha(&mut fast, &mut fast_scratch, [w, h, r]).unwrap();

            let spec = validate_packed_spec::<1>([len, len], [w, h, r]).unwrap();
            let mut ref_buf = src.clone();
            let mut ref_scratch = vec![0u8; len];
            box_blur_horizontal_strided::<1>(&ref_buf, &mut ref_scratch, spec);
            box_blur_vertical_strided::<1>(&ref_scratch, &mut ref_buf, spec);
            assert_eq!(fast, ref_buf, "w={w} h={h} r={r}");
        }
    }

    #[test]
    fn box_blur_alpha_sparse_and_zero_rows_match_reference_bit_exact() {
        for (w, h, r) in [
            (65i32, 33i32, 4i32),
            (512, 128, 6),
            (37, 25, 12),
            (19, 10, 15),
        ] {
            let wu = usize::try_from(w).unwrap();
            let hu = usize::try_from(h).unwrap();
            let len = wu * hu;
            for mode in 0..3 {
                let mut src = vec![0u8; len];
                if mode == 1 {
                    for y in [hu / 3, hu / 3 + 1, (2 * hu) / 3] {
                        for x in (wu / 4)..(3 * wu / 4) {
                            src[y * wu + x] =
                                u8::try_from(((x * 37 + y * 13) & 0xFF).max(1)).unwrap();
                        }
                    }
                } else if mode == 2 {
                    src[(hu / 2) * wu + wu / 2] = 255;
                }
                let mut fast = src.clone();
                let mut fast_scratch = vec![0u8; len];
                box_blur_alpha(&mut fast, &mut fast_scratch, [w, h, r]).unwrap();

                let spec = validate_packed_spec::<1>([len, len], [w, h, r]).unwrap();
                let mut ref_buf = src;
                let mut ref_scratch = vec![0u8; len];
                box_blur_horizontal_strided::<1>(&ref_buf, &mut ref_scratch, spec);
                box_blur_vertical_strided::<1>(&ref_scratch, &mut ref_buf, spec);
                assert_eq!(fast, ref_buf, "w={w} h={h} r={r} mode={mode}");
            }
        }
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn window_reciprocal_never_overflows_for_max_sum(window in 1i32..=513) {
            let recip = window_reciprocal(window).unwrap();
            #[allow(clippy::cast_sign_loss, reason = "window is in 1..=513")]
            let max_sum = 255u32 * (window as u32);
            let scaled = max_sum.checked_mul(recip).unwrap() >> 24;
            prop_assert!(scaled <= 255);
        }
    }
}
