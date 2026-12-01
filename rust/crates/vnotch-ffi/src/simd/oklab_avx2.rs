//! AVX2+FMA Oklab 8-pixel palette metric kernel mirroring `Native/Services/Oklab.avx2.cpp`.

use std::arch::x86_64::{
    __m256, _CMP_EQ_OQ, _CMP_GE_OQ, _CMP_GT_OQ, _CMP_LT_OQ, _mm256_add_epi32, _mm256_add_ps,
    _mm256_and_ps, _mm256_and_si256, _mm256_blendv_ps, _mm256_castps_si256, _mm256_castsi256_ps,
    _mm256_cmp_ps, _mm256_cvtepi32_ps, _mm256_cvttps_epi32, _mm256_div_ps, _mm256_fmadd_ps,
    _mm256_fnmadd_ps, _mm256_i32gather_ps, _mm256_loadu_si256, _mm256_max_ps, _mm256_mul_ps,
    _mm256_rcp_ps, _mm256_set1_epi32, _mm256_set1_ps, _mm256_setr_ps, _mm256_setzero_ps,
    _mm256_setzero_si256, _mm256_sqrt_ps, _mm256_srli_epi32, _mm256_storeu_ps, _mm256_storeu_si256,
    _mm256_sub_epi32, _mm256_sub_ps, _mm256_xor_ps,
};

use vnotch_core::imaging::PaletteResult;
use vnotch_core::imaging::oklab::{LINEAR_SRGB, from_bgra, hue_bucket_36};
use vnotch_core::imaging::palette::PaletteAccumulator;

const TANGENTS: [f32; 8] = [
    0.176_326_98,
    0.363_970_23,
    0.577_350_26,
    0.839_099_6,
    1.191_753_6,
    1.732_050_8,
    2.747_477_5,
    5.671_282,
];

/// Extracts an Oklab palette using AVX2+FMA 8-pixel vector batches (`dims = [width, height, stride]`).
///
/// # Safety
/// Caller must verify `is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma")` before calling.
#[target_feature(enable = "avx2,fma")]
#[must_use]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "Bounds validated in (4..=16384)"
)]
pub unsafe fn extract_palette_avx2(pixels: &[u8], dims: [i32; 3]) -> PaletteResult {
    if !PaletteAccumulator::is_valid_bounds(pixels.len(), dims) {
        return PaletteResult::default();
    }
    let [width, height, stride] = dims;
    let (w, h, row_stride) = (width as usize, height as usize, stride as usize);
    let (center_x, center_y) = (width as f32 * 0.5, height as f32 * 0.5);
    let linear = &*LINEAR_SRGB;
    let mut acc = PaletteAccumulator::new();

    for y in 0..h {
        let dy = (y as f32 - center_y) / center_y;
        let dy_sq = dy * dy;
        let row = &pixels[y * row_stride..y * row_stride + w * 4];
        let (chunks, _) = row.as_chunks::<4>();
        let (octets, tail) = chunks.as_chunks::<8>();
        for (idx, oct) in octets.iter().enumerate() {
            let x = i32::try_from(idx * 8).unwrap_or(i32::MAX);
            // SAFETY: AVX2+FMA enabled on this function and `oct` is `[[u8; 4]; 8]` (32 readable bytes).
            unsafe {
                accumulate_eight_avx2(oct, linear, (x, [center_x, dy_sq]), &mut acc);
            }
        }
        accumulate_row_tail(tail, octets.len() * 8, [center_x, dy_sq], &mut acc);
    }
    acc.finish()
}

#[allow(clippy::cast_precision_loss, reason = "Row widths bounded by 16384")]
fn accumulate_row_tail(
    tail: &[[u8; 4]],
    tail_base: usize,
    geom: [f32; 2],
    acc: &mut PaletteAccumulator,
) {
    let [center_x, dy_sq] = geom;
    for (i, &bgra) in tail.iter().enumerate() {
        let lab = from_bgra(bgra);
        let chroma = (lab.a * lab.a + lab.b * lab.b).sqrt();
        let dx = ((tail_base + i) as f32 - center_x) / center_x;
        let weight = 1.0 + (1.0 - (dx * dx + dy_sq).sqrt()).max(0.0) * 0.5;
        let bucket = hue_bucket_36(lab.a, lab.b);
        acc.push_sample(bgra, [lab.l, chroma, weight], bucket);
    }
}

#[target_feature(enable = "avx2,fma")]
#[allow(
    clippy::cast_sign_loss,
    reason = "clamped bucket in 0..=35; 8-lane AVX2 store"
)]
unsafe fn accumulate_eight_avx2(
    oct: &[[u8; 4]; 8],
    linear: &[f32; 256],
    ctx: (i32, [f32; 2]),
    acc: &mut PaletteAccumulator,
) {
    let (x, geom) = ctx;
    let mut out_l = [0.0f32; 8];
    let mut out_c = [0.0f32; 8];
    let mut out_w = [0.0f32; 8];
    let mut out_b = [0i32; 8];

    // SAFETY: AVX2+FMA verified; `oct` has 32 bytes, `linear` has 256 floats, output arrays have 8 lanes.
    unsafe {
        let (lab_l, lab_a, lab_b) = convert_eight(oct.as_ptr().cast(), linear.as_ptr());
        let (bucket, chroma, weight) = compute_metrics_eight([lab_a, lab_b], x, geom);
        _mm256_storeu_ps(out_l.as_mut_ptr(), lab_l);
        _mm256_storeu_ps(out_c.as_mut_ptr(), chroma);
        _mm256_storeu_ps(out_w.as_mut_ptr(), weight);
        _mm256_storeu_si256(out_b.as_mut_ptr().cast(), bucket);
    }

    for i in 0..8 {
        acc.push_sample(
            oct[i],
            [out_l[i], out_c[i], out_w[i]],
            (out_b[i].clamp(0, 35)) as usize,
        );
    }
}

#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn cube_root_avx2(value: __m256) -> __m256 {
    let pos = _mm256_max_ps(value, _mm256_set1_ps(1e-20));
    let bits_f = _mm256_cvtepi32_ps(_mm256_castps_si256(pos));
    let third = _mm256_set1_ps(1.0 / 3.0);
    let guess = _mm256_add_epi32(
        _mm256_cvttps_epi32(_mm256_mul_ps(bits_f, third)),
        _mm256_set1_epi32(709_921_077),
    );
    let mut root = _mm256_castsi256_ps(guess);
    let two = _mm256_set1_ps(2.0);
    for _ in 0..3 {
        let sq = _mm256_mul_ps(root, root);
        let mut inv = _mm256_rcp_ps(sq);
        inv = _mm256_mul_ps(inv, _mm256_fnmadd_ps(sq, inv, two));
        root = _mm256_mul_ps(third, _mm256_fmadd_ps(pos, inv, _mm256_add_ps(root, root)));
    }
    _mm256_and_ps(
        root,
        _mm256_cmp_ps::<_CMP_GT_OQ>(value, _mm256_setzero_ps()),
    )
}

#[target_feature(enable = "avx2,fma")]
#[inline]
fn fma_mat(r: __m256, g: __m256, b: __m256, coeffs: [f32; 3]) -> __m256 {
    _mm256_fmadd_ps(
        r,
        _mm256_set1_ps(coeffs[0]),
        _mm256_fmadd_ps(
            g,
            _mm256_set1_ps(coeffs[1]),
            _mm256_mul_ps(b, _mm256_set1_ps(coeffs[2])),
        ),
    )
}

#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn gather_rgb_avx2(bgra: *const u8, linear: *const f32) -> [__m256; 3] {
    // SAFETY: Caller supplies valid 32-byte `bgra` slice and 256-entry `linear` LUT.
    let packed = unsafe { _mm256_loadu_si256(bgra.cast()) };
    let mask = _mm256_set1_epi32(255);
    // SAFETY: Masked indices are strictly in `0..=255` within `linear`.
    let blue = unsafe { _mm256_i32gather_ps::<4>(linear, _mm256_and_si256(packed, mask)) };
    // SAFETY: Masked indices are strictly in `0..=255` within `linear`.
    let green = unsafe {
        _mm256_i32gather_ps::<4>(
            linear,
            _mm256_and_si256(_mm256_srli_epi32::<8>(packed), mask),
        )
    };
    // SAFETY: Masked indices are strictly in `0..=255` within `linear`.
    let red = unsafe {
        _mm256_i32gather_ps::<4>(
            linear,
            _mm256_and_si256(_mm256_srli_epi32::<16>(packed), mask),
        )
    };
    [red, green, blue]
}

#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn convert_eight(bgra: *const u8, linear: *const f32) -> (__m256, __m256, __m256) {
    // SAFETY: AVX2+FMA enabled and pointers satisfy caller invariants.
    unsafe {
        let [red, green, blue] = gather_rgb_avx2(bgra, linear);
        let lms_l = cube_root_avx2(fma_mat(
            red,
            green,
            blue,
            [0.412_221_47, 0.536_332_55, 0.051_445_99],
        ));
        let lms_m = cube_root_avx2(fma_mat(
            red,
            green,
            blue,
            [0.211_903_5, 0.680_699_5, 0.107_396_96],
        ));
        let lms_s = cube_root_avx2(fma_mat(
            red,
            green,
            blue,
            [0.088_302_46, 0.281_718_84, 0.629_978_7],
        ));
        lms_to_oklab(lms_l, lms_m, lms_s)
    }
}

#[target_feature(enable = "avx2,fma")]
#[inline]
fn lms_to_oklab(lms_l: __m256, lms_m: __m256, lms_s: __m256) -> (__m256, __m256, __m256) {
    let lab_l = fma_mat(
        lms_l,
        lms_m,
        lms_s,
        [0.210_454_26, 0.793_617_8, -0.004_072_05],
    );
    let lab_a = fma_mat(
        lms_l,
        lms_m,
        lms_s,
        [1.977_998_5, -2.428_592_2, 0.450_593_7],
    );
    let lab_b = fma_mat(
        lms_l,
        lms_m,
        lms_s,
        [0.025_904_04, 0.782_771_77, -0.808_675_77],
    );
    (lab_l, lab_a, lab_b)
}

#[target_feature(enable = "avx2,fma")]
#[inline]
fn hue_bucket_avx2(lab_a: __m256, lab_b: __m256) -> std::arch::x86_64::__m256i {
    let zero = _mm256_setzero_ps();
    let neg_a = _mm256_cmp_ps::<_CMP_LT_OQ>(lab_a, zero);
    let neg_b = _mm256_cmp_ps::<_CMP_LT_OQ>(lab_b, zero);
    let abs_mask = _mm256_castsi256_ps(_mm256_set1_epi32(0x7FFF_FFFF));
    let abs_a = _mm256_and_ps(lab_a, abs_mask);
    let abs_b = _mm256_and_ps(lab_b, abs_mask);
    let swap = _mm256_xor_ps(neg_a, neg_b);
    let u = _mm256_blendv_ps(abs_a, abs_b, swap);
    let v = _mm256_blendv_ps(abs_b, abs_a, swap);

    let mut bucket = _mm256_setzero_si256();
    for tangent in TANGENTS {
        let crossed = _mm256_cmp_ps::<_CMP_GE_OQ>(v, _mm256_mul_ps(u, _mm256_set1_ps(tangent)));
        bucket = _mm256_sub_epi32(bucket, _mm256_castps_si256(crossed));
    }
    let base = _mm256_blendv_ps(
        _mm256_blendv_ps(zero, _mm256_set1_ps(27.0), neg_b),
        _mm256_blendv_ps(_mm256_set1_ps(9.0), _mm256_set1_ps(18.0), neg_b),
        neg_a,
    );
    bucket = _mm256_add_epi32(bucket, _mm256_cvttps_epi32(base));
    let on_axis = _mm256_and_ps(
        _mm256_cmp_ps::<_CMP_EQ_OQ>(u, zero),
        _mm256_cmp_ps::<_CMP_GT_OQ>(v, zero),
    );
    _mm256_sub_epi32(bucket, _mm256_castps_si256(on_axis))
}

#[target_feature(enable = "avx2,fma")]
#[inline]
#[allow(clippy::cast_precision_loss, reason = "x < 16384")]
fn compute_metrics_eight(
    ab: [__m256; 2],
    x: i32,
    geom: [f32; 2],
) -> (std::arch::x86_64::__m256i, __m256, __m256) {
    let [lab_a, lab_b] = ab;
    let [center_x, dy_sq] = geom;
    let zero = _mm256_setzero_ps();
    let bucket = hue_bucket_avx2(lab_a, lab_b);
    let dx = _mm256_div_ps(
        _mm256_sub_ps(
            _mm256_add_ps(
                _mm256_set1_ps(x as f32),
                _mm256_setr_ps(0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0),
            ),
            _mm256_set1_ps(center_x),
        ),
        _mm256_set1_ps(center_x),
    );
    let dist = _mm256_sqrt_ps(_mm256_add_ps(_mm256_mul_ps(dx, dx), _mm256_set1_ps(dy_sq)));
    let weight = _mm256_fmadd_ps(
        _mm256_set1_ps(0.5),
        _mm256_max_ps(zero, _mm256_sub_ps(_mm256_set1_ps(1.0), dist)),
        _mm256_set1_ps(1.0),
    );
    let chroma = _mm256_sqrt_ps(_mm256_fmadd_ps(lab_a, lab_a, _mm256_mul_ps(lab_b, lab_b)));
    (bucket, chroma, weight)
}

#[cfg(test)]
mod tests {
    use vnotch_core::imaging::palette::extract_advanced_palette;

    use crate::simd::extract_palette_fast;

    #[test]
    fn avx2_palette_matches_scalar_core_within_one_lsb() {
        let mut px = vec![0u8; 64 * 64 * 4];
        let mut state = 19u64;
        for chunk in px.as_chunks_mut::<4>().0 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let b = state.to_le_bytes();
            *chunk = [b[4], b[5], b[6], 255];
        }
        let scalar = extract_advanced_palette(&px, 64, 64, 64 * 4);
        let simd = extract_palette_fast(&px, 64, 64, 64 * 4);
        assert!(simd.primary_r.abs_diff(scalar.primary_r) <= 1);
        assert!(simd.primary_g.abs_diff(scalar.primary_g) <= 1);
        assert!(simd.primary_b.abs_diff(scalar.primary_b) <= 1);
        assert_eq!(simd.is_monotone, scalar.is_monotone);
        assert_eq!(simd.text_r, scalar.text_r);
    }
}
