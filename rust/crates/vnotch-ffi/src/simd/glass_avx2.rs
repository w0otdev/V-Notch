//! AVX2 (`x86_64`) Liquid Glass kernels matching `vnotch-core::glass` bit-for-bit.

#![allow(
    clippy::cast_ptr_alignment,
    reason = "_mm256_loadu_si256, _mm256_storeu_si256, _mm_loadl_epi64, and _mm_storel_epi64 operate on unaligned pointers"
)]

#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::{
    __m128i, __m256, __m256i, _mm_andnot_si128, _mm_castps_si128, _mm_castsi128_ps,
    _mm_cvtsi64_si128, _mm_loadl_epi64, _mm_mullo_epi32, _mm_or_si128, _mm_packus_epi16,
    _mm_set1_epi32, _mm_shuffle_ps, _mm_storel_epi64, _mm_storeu_si128, _mm256_add_epi32,
    _mm256_add_epi64, _mm256_add_ps, _mm256_and_si256, _mm256_blend_epi32, _mm256_blendv_epi8,
    _mm256_blendv_pd, _mm256_castsi256_pd, _mm256_castsi256_si128, _mm256_cmpeq_epi8,
    _mm256_cmpgt_epi32, _mm256_cmpgt_epi64, _mm256_cvtepi32_ps, _mm256_cvtepu8_epi32,
    _mm256_cvttpd_epi32, _mm256_cvttps_epi32, _mm256_extracti128_si256, _mm256_loadu_si256,
    _mm256_madd_epi16, _mm256_max_ps, _mm256_min_ps, _mm256_movemask_epi8, _mm256_mul_epu32,
    _mm256_mul_pd, _mm256_mul_ps, _mm256_mullo_epi32, _mm256_or_si256, _mm256_packus_epi32,
    _mm256_permute4x64_epi64, _mm256_set_epi64x, _mm256_set1_epi32, _mm256_set1_epi64x,
    _mm256_set1_pd, _mm256_set1_ps, _mm256_setr_epi8, _mm256_setzero_pd, _mm256_setzero_ps,
    _mm256_shuffle_epi8, _mm256_slli_epi32, _mm256_slli_epi64, _mm256_srai_epi32,
    _mm256_srli_epi32, _mm256_srli_epi64, _mm256_storeu_si256, _mm256_sub_epi32, _mm256_sub_epi64,
    _mm256_sub_pd, _mm256_xor_si256,
};

use vnotch_core::glass::hash::frame_hash_128_finish_tail;
use vnotch_core::glass::{ExactByteAverage, avalanche64};

const K_PRIME_LO: u64 = 0x9E37_79B1_85EB_CA87;
const K_PRIME_HI: u64 = 0xC2B2_AE3D_27D4_EB4F;
const K_IDX_PRIME: u64 = 0x1656_67B1_9E37_79F9;
const MULT_LO: i64 = 0x85EB_CA87_u64.cast_signed();
const MULT_HI: i64 = 0xC2B2_AE3D_u64.cast_signed();
const GRAIN_INV_U53: f64 = 1.0 / 9_007_199_254_740_992.0;
const GRAIN_SCALE_ALPHA: f64 = 55.0 * GRAIN_INV_U53;
const GRAIN_SPLITMIX_STEP: u64 = 0x9E37_79B9_7F4A_7C15;
const GRAIN_MUL1: u64 = 0xBF58_476D_1CE4_E5B9;
const GRAIN_MUL2: u64 = 0x94D0_49BB_1331_11EB;

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn rotl_epi64<const N: i32>(x: __m256i) -> __m256i {
    // SAFETY: Caller verified AVX2 support.
    let hi = _mm256_slli_epi64::<N>(x);
    let lo = match N {
        31 => _mm256_srli_epi64::<33>(x),
        _ => _mm256_srli_epi64::<37>(x),
    };
    _mm256_or_si256(hi, lo)
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn step_hash_lanes(
    v: __m256i,
    idx_vec: &mut __m256i,
    acc_lo: &mut __m256i,
    acc_hi: &mut __m256i,
) {
    let x = _mm256_xor_si256(v, *idx_vec);
    *idx_vec = _mm256_add_epi64(*idx_vec, _mm256_set1_epi64x(K_IDX_PRIME.cast_signed()));
    let p_lo = _mm256_mul_epu32(x, _mm256_set1_epi64x(MULT_LO));
    let p_hi = _mm256_mul_epu32(_mm256_srli_epi64::<32>(x), _mm256_set1_epi64x(MULT_HI));
    let next_lo = _mm256_xor_si256(*acc_lo, _mm256_add_epi64(v, p_hi));
    let next_hi = _mm256_xor_si256(*acc_hi, _mm256_add_epi64(x, p_lo));
    // SAFETY: Caller verified AVX2 support.
    unsafe {
        *acc_lo = _mm256_add_epi64(rotl_epi64::<31>(next_lo), p_lo);
        *acc_hi = _mm256_add_epi64(rotl_epi64::<27>(next_hi), p_hi);
    }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn fold_hash_lanes(
    acc_lo0: __m256i,
    acc_hi0: __m256i,
    acc_lo1: __m256i,
    acc_hi1: __m256i,
) -> (u64, u64) {
    let (mut l0, mut l1, mut h0, mut h1) = ([0u64; 4], [0u64; 4], [0u64; 4], [0u64; 4]);
    // SAFETY: Temporary `[u64; 4]` arrays have 32 writable bytes each.
    unsafe {
        _mm256_storeu_si256(l0.as_mut_ptr().cast(), acc_lo0);
        _mm256_storeu_si256(l1.as_mut_ptr().cast(), acc_lo1);
        _mm256_storeu_si256(h0.as_mut_ptr().cast(), acc_hi0);
        _mm256_storeu_si256(h1.as_mut_ptr().cast(), acc_hi1);
    }
    let lo = avalanche64(l0[0] ^ l1[1])
        ^ avalanche64(l0[2] ^ l1[3])
        ^ avalanche64(l1[0] ^ l0[1])
        ^ avalanche64(l1[2] ^ l0[3]);
    let hi = avalanche64(h0[0] ^ h1[1])
        ^ avalanche64(h0[2] ^ h1[3])
        ^ avalanche64(h1[0] ^ h0[1])
        ^ avalanche64(h1[2] ^ h0[3]);
    (lo, hi)
}

#[target_feature(enable = "avx2")]
unsafe fn hash_64b_chunks_avx2(data: &[u8], lo: u64, hi: u64) -> (usize, u64, u64) {
    let mut acc_lo0 = _mm256_set_epi64x(
        (lo ^ K_PRIME_LO).cast_signed(),
        (lo ^ K_PRIME_LO.wrapping_mul(3)).cast_signed(),
        (lo ^ K_PRIME_LO.wrapping_mul(5)).cast_signed(),
        (lo ^ K_PRIME_LO.wrapping_mul(7)).cast_signed(),
    );
    let mut acc_hi0 = _mm256_set_epi64x(
        (hi ^ K_PRIME_HI).cast_signed(),
        (hi ^ K_PRIME_HI.wrapping_mul(3)).cast_signed(),
        (hi ^ K_PRIME_HI.wrapping_mul(5)).cast_signed(),
        (hi ^ K_PRIME_HI.wrapping_mul(7)).cast_signed(),
    );
    let mut acc_lo1 = _mm256_xor_si256(acc_lo0, _mm256_set1_epi64x(K_IDX_PRIME.cast_signed()));
    let mut acc_hi1 = _mm256_xor_si256(acc_hi0, _mm256_set1_epi64x(K_PRIME_LO.cast_signed()));
    let mut idx_vec = _mm256_set_epi64x(4, 3, 2, 1);
    let (chunks, rem) = data.as_chunks::<64>();
    for chunk in chunks {
        let p = chunk.as_ptr().cast::<__m256i>();
        // SAFETY: `chunk` is 64 contiguous bytes, so both 32-byte unaligned loads are in bounds.
        let (v0, v1) = unsafe { (_mm256_loadu_si256(p), _mm256_loadu_si256(p.add(1))) };
        // SAFETY: Caller verified AVX2 support.
        unsafe {
            step_hash_lanes(v0, &mut idx_vec, &mut acc_lo0, &mut acc_hi0);
            step_hash_lanes(v1, &mut idx_vec, &mut acc_lo1, &mut acc_hi1);
        }
    }
    // SAFETY: Caller verified AVX2 support.
    let (fold_lo, fold_hi) = unsafe { fold_hash_lanes(acc_lo0, acc_hi0, acc_lo1, acc_hi1) };
    (data.len() - rem.len(), fold_lo, fold_hi)
}

/// # Safety
/// Caller must ensure CPUID reported `avx2`.
#[must_use]
#[target_feature(enable = "avx2")]
pub unsafe fn frame_hash_128_avx2(data: &[u8]) -> (u64, u64) {
    if data.is_empty() {
        return (0, 0);
    }
    let length = data.len() as u64;
    let mut lo = 0xCBF2_9CE4_8422_2325_u64 ^ length;
    let mut hi = 0x8422_2325_CBF2_9CE4_u64 ^ length.wrapping_mul(K_PRIME_LO);
    let mut offset = 0usize;
    if data.len() >= 64 {
        // SAFETY: Caller verified AVX2 support.
        (offset, lo, hi) = unsafe { hash_64b_chunks_avx2(data, lo, hi) };
    }
    frame_hash_128_finish_tail(data, offset, lo, hi)
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn divide_and_slide_vert_row_shift24_avx2(
    dst_row: &mut [u8],
    col_sums: &mut [i32],
    (in_row, out_row): (&[u8], &[u8]),
    recip24: u32,
) {
    let recip_vec = _mm256_set1_epi32(recip24.cast_signed());
    let mut c = 0usize;
    while c + 8 <= col_sums.len() {
        // SAFETY: `c + 8 <= col_sums.len() == dst_row.len() == in_row.len() == out_row.len()`.
        unsafe {
            let sums_ptr = col_sums.as_mut_ptr().add(c).cast::<__m256i>();
            let sums = _mm256_loadu_si256(sums_ptr);
            let q = _mm256_srli_epi32::<24>(_mm256_mullo_epi32(sums, recip_vec));
            let packed16 = _mm256_permute4x64_epi64::<0xD8>(_mm256_packus_epi32(q, q));
            let packed8 = _mm_packus_epi16(
                _mm256_castsi256_si128(packed16),
                _mm256_castsi256_si128(packed16),
            );
            _mm_storel_epi64(dst_row.as_mut_ptr().add(c).cast::<__m128i>(), packed8);
            let inp = _mm256_cvtepu8_epi32(_mm_loadl_epi64(in_row.as_ptr().add(c).cast()));
            let outp = _mm256_cvtepu8_epi32(_mm_loadl_epi64(out_row.as_ptr().add(c).cast()));
            _mm256_storeu_si256(
                sums_ptr,
                _mm256_add_epi32(sums, _mm256_sub_epi32(inp, outp)),
            );
        }
        c += 8;
    }
    while c < col_sums.len() {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "exact shift24 quotient <= 255 for valid window sums"
        )]
        {
            dst_row[c] = (col_sums[c].cast_unsigned().wrapping_mul(recip24) >> 24) as u8;
        }
        col_sums[c] += i32::from(in_row[c]) - i32::from(out_row[c]);
        c += 1;
    }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn divide_and_slide_vert_row_wide_avx2(
    dst_row: &mut [u8],
    col_sums: &mut [i32],
    (in_row, out_row): (&[u8], &[u8]),
    divisor: ExactByteAverage,
) {
    let (div_u32, recip_u64) = divisor.raw_parts();
    let div_vec = _mm256_set1_epi32(div_u32.cast_signed());
    let recip_vec = _mm256_set1_epi64x(recip_u64.cast_signed());
    let mut c = 0usize;
    while c + 8 <= col_sums.len() {
        // SAFETY: `c + 8 <= col_sums.len() == dst_row.len() == in_row.len() == out_row.len()`.
        unsafe {
            let sums_ptr = col_sums.as_mut_ptr().add(c).cast::<__m256i>();
            let sums = _mm256_loadu_si256(sums_ptr);
            let q_even = _mm256_srli_epi64::<32>(_mm256_mul_epu32(sums, recip_vec));
            let q_odd = _mm256_mul_epu32(_mm256_srli_epi64::<32>(sums), recip_vec);
            let q_raw = _mm256_blend_epi32::<0xAA>(q_even, q_odd);
            let corr = _mm256_cmpgt_epi32(_mm256_mullo_epi32(q_raw, div_vec), sums);
            let q = _mm256_add_epi32(q_raw, corr);
            let packed16 = _mm256_permute4x64_epi64::<0xD8>(_mm256_packus_epi32(q, q));
            let packed8 = _mm_packus_epi16(
                _mm256_castsi256_si128(packed16),
                _mm256_castsi256_si128(packed16),
            );
            _mm_storel_epi64(dst_row.as_mut_ptr().add(c).cast::<__m128i>(), packed8);
            let inp = _mm256_cvtepu8_epi32(_mm_loadl_epi64(in_row.as_ptr().add(c).cast()));
            let outp = _mm256_cvtepu8_epi32(_mm_loadl_epi64(out_row.as_ptr().add(c).cast()));
            _mm256_storeu_si256(
                sums_ptr,
                _mm256_add_epi32(sums, _mm256_sub_epi32(inp, outp)),
            );
        }
        c += 8;
    }
    while c < col_sums.len() {
        dst_row[c] = divisor.divide(col_sums[c]);
        col_sums[c] += i32::from(in_row[c]) - i32::from(out_row[c]);
        c += 1;
    }
}

/// # Safety
/// Caller must ensure CPUID reported `avx2`, `col_sums.len() == dst_row.len()`, and `col_sums`
/// entries stay within `0..=255 * divisor` (`divisor <= 2 * MAX_RADIUS + 1`).
#[target_feature(enable = "avx2")]
pub unsafe fn divide_and_slide_vert_row_avx2(
    dst_row: &mut [u8],
    col_sums: &mut [i32],
    in_out_rows: (&[u8], &[u8]),
    divisor: ExactByteAverage,
) {
    let (div_u32, _) = divisor.raw_parts();
    if div_u32 <= 256 {
        let recip24 = (1u32 << 24).div_ceil(div_u32.max(1));
        // SAFETY: Caller verified AVX2 and exact shift24 domain (`div_u32 <= 256`, `sum <= 255 * div`).
        unsafe {
            divide_and_slide_vert_row_shift24_avx2(dst_row, col_sums, in_out_rows, recip24);
        }
    } else {
        // SAFETY: Caller verified AVX2 and matching slice lengths.
        unsafe {
            divide_and_slide_vert_row_wide_avx2(dst_row, col_sums, in_out_rows, divisor);
        }
    }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn load_two_px_epi32(p0: [u8; 4], p1: [u8; 4]) -> __m256i {
    let packed = u64::from(u32::from_le_bytes(p0)) | (u64::from(u32::from_le_bytes(p1)) << 32);
    _mm256_cvtepu8_epi32(_mm_cvtsi64_si128(packed.cast_signed()))
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn write_four_horiz_px_avx2(
    sums01: __m256i,
    sums23: __m256i,
    recip24_vec: __m256i,
    dsts: &mut [&mut [u8; 4]; 4],
) {
    let q01 = _mm256_srli_epi32::<24>(_mm256_mullo_epi32(sums01, recip24_vec));
    let q23 = _mm256_srli_epi32::<24>(_mm256_mullo_epi32(sums23, recip24_vec));
    let p16 = _mm256_packus_epi32(q01, q23);
    let lo = _mm256_castsi256_si128(p16);
    let hi = _mm256_extracti128_si256::<1>(p16);
    let p8 = _mm_packus_epi16(lo, hi);
    let mut out = [[0u8; 4]; 4];
    // SAFETY: `out` is 16 contiguous writable bytes.
    unsafe {
        _mm_storeu_si128(out.as_mut_ptr().cast(), p8);
    }
    *dsts[0] = out[0];
    *dsts[1] = out[2];
    *dsts[2] = out[1];
    *dsts[3] = out[3];
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn init_four_horiz_sums_avx2(
    sp: [&[[u8; 4]]; 4],
    width: usize,
    rad: usize,
) -> (__m256i, __m256i) {
    let left_w = _mm256_set1_epi32(i32::try_from(rad + 1).unwrap_or(1));
    // SAFETY: Caller verified AVX2 and non-empty `sp` rows of length `width`.
    let (mut s01, mut s23) = unsafe {
        (
            _mm256_mullo_epi32(load_two_px_epi32(sp[0][0], sp[1][0]), left_w),
            _mm256_mullo_epi32(load_two_px_epi32(sp[2][0], sp[3][0]), left_w),
        )
    };
    let interior_end = rad.min(width - 1);
    for x in 1..=interior_end {
        // SAFETY: `x <= width - 1` and AVX2 is enabled.
        unsafe {
            s01 = _mm256_add_epi32(s01, load_two_px_epi32(sp[0][x], sp[1][x]));
            s23 = _mm256_add_epi32(s23, load_two_px_epi32(sp[2][x], sp[3][x]));
        }
    }
    if rad >= width {
        let right_w = _mm256_set1_epi32(i32::try_from(rad - (width - 1)).unwrap_or(0));
        let last = width - 1;
        // SAFETY: `last < width` and AVX2 is enabled.
        unsafe {
            s01 = _mm256_add_epi32(
                s01,
                _mm256_mullo_epi32(load_two_px_epi32(sp[0][last], sp[1][last]), right_w),
            );
            s23 = _mm256_add_epi32(
                s23,
                _mm256_mullo_epi32(load_two_px_epi32(sp[2][last], sp[3][last]), right_w),
            );
        }
    }
    (s01, s23)
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn blur_four_horiz_mid_avx2(
    sp: [&[[u8; 4]]; 4],
    dp: &mut [&mut [[u8; 4]]; 4],
    sums: &mut (__m256i, __m256i),
    (left_end, right_start, rad, recip24_vec): (usize, usize, usize, __m256i),
) {
    let mid_len = right_start - left_end;
    let out_off = left_end - rad;
    let in_off = left_end + rad + 1;
    let [d0, d1, d2, d3] = dp;
    let (md0, md1, md2, md3) = (
        &mut d0[left_end..right_start],
        &mut d1[left_end..right_start],
        &mut d2[left_end..right_start],
        &mut d3[left_end..right_start],
    );
    for i in 0..mid_len {
        // SAFETY: `i < mid_len`, `out_off + i < width`, `in_off + i < width`, AVX2 verified.
        unsafe {
            write_four_horiz_px_avx2(
                sums.0,
                sums.1,
                recip24_vec,
                &mut [&mut md0[i], &mut md1[i], &mut md2[i], &mut md3[i]],
            );
            let in01 = load_two_px_epi32(sp[0][in_off + i], sp[1][in_off + i]);
            let out01 = load_two_px_epi32(sp[0][out_off + i], sp[1][out_off + i]);
            sums.0 = _mm256_add_epi32(sums.0, _mm256_sub_epi32(in01, out01));
            let in23 = load_two_px_epi32(sp[2][in_off + i], sp[3][in_off + i]);
            let out23 = load_two_px_epi32(sp[2][out_off + i], sp[3][out_off + i]);
            sums.1 = _mm256_add_epi32(sums.1, _mm256_sub_epi32(in23, out23));
        }
    }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn blur_four_horiz_left_avx2(
    sp: [&[[u8; 4]]; 4],
    dp: &mut [&mut [[u8; 4]]; 4],
    sums: &mut (__m256i, __m256i),
    (left_end, width, rad, recip24_vec): (usize, usize, usize, __m256i),
) {
    let [d0, d1, d2, d3] = dp;
    // SAFETY: Caller verified AVX2 and non-empty rows of length `width >= left_end`.
    unsafe {
        let out01 = load_two_px_epi32(sp[0][0], sp[1][0]);
        let out23 = load_two_px_epi32(sp[2][0], sp[3][0]);
        for x in 0..left_end {
            write_four_horiz_px_avx2(
                sums.0,
                sums.1,
                recip24_vec,
                &mut [&mut d0[x], &mut d1[x], &mut d2[x], &mut d3[x]],
            );
            let in_x = (width - 1).min(x + 1 + rad);
            sums.0 = _mm256_add_epi32(
                sums.0,
                _mm256_sub_epi32(load_two_px_epi32(sp[0][in_x], sp[1][in_x]), out01),
            );
            sums.1 = _mm256_add_epi32(
                sums.1,
                _mm256_sub_epi32(load_two_px_epi32(sp[2][in_x], sp[3][in_x]), out23),
            );
        }
    }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn blur_four_horiz_right_avx2(
    sp: [&[[u8; 4]]; 4],
    dp: &mut [&mut [[u8; 4]]; 4],
    sums: &mut (__m256i, __m256i),
    (right_start, width, rad, recip24_vec): (usize, usize, usize, __m256i),
) {
    let [d0, d1, d2, d3] = dp;
    let last = width - 1;
    // SAFETY: Caller verified AVX2 and `right_start <= width`, `last < width`.
    unsafe {
        let in01 = load_two_px_epi32(sp[0][last], sp[1][last]);
        let in23 = load_two_px_epi32(sp[2][last], sp[3][last]);
        for x in right_start..width {
            write_four_horiz_px_avx2(
                sums.0,
                sums.1,
                recip24_vec,
                &mut [&mut d0[x], &mut d1[x], &mut d2[x], &mut d3[x]],
            );
            let out_x = x.saturating_sub(rad);
            sums.0 = _mm256_add_epi32(
                sums.0,
                _mm256_sub_epi32(in01, load_two_px_epi32(sp[0][out_x], sp[1][out_x])),
            );
            sums.1 = _mm256_add_epi32(
                sums.1,
                _mm256_sub_epi32(in23, load_two_px_epi32(sp[2][out_x], sp[3][out_x])),
            );
        }
    }
}

/// Blurs 4 contiguous BGRA8 rows horizontally using AVX2 for `1 <= radius <= 127`.
///
#[inline]
fn split_four_px_rows(src_4: &[u8], row_bytes: usize) -> [&[[u8; 4]]; 4] {
    let (s0, rest) = src_4.split_at(row_bytes);
    let (s1, rest) = rest.split_at(row_bytes);
    let (s2, s3) = rest.split_at(row_bytes);
    [
        s0.as_chunks::<4>().0,
        s1.as_chunks::<4>().0,
        s2.as_chunks::<4>().0,
        s3.as_chunks::<4>().0,
    ]
}

#[inline]
fn split_four_px_rows_mut(dst_4: &mut [u8], row_bytes: usize) -> [&mut [[u8; 4]]; 4] {
    let (d0, rest) = dst_4.split_at_mut(row_bytes);
    let (d1, rest) = rest.split_at_mut(row_bytes);
    let (d2, d3) = rest.split_at_mut(row_bytes);
    [
        d0.as_chunks_mut::<4>().0,
        d1.as_chunks_mut::<4>().0,
        d2.as_chunks_mut::<4>().0,
        d3.as_chunks_mut::<4>().0,
    ]
}

/// # Safety
/// Caller must ensure CPUID reported `avx2`, `src_4.len() == dst_4.len() == width * 16`,
/// `width >= 1`, and `1 <= rad <= 127`.
#[target_feature(enable = "avx2")]
pub unsafe fn blur_four_horiz_rows_avx2(
    src_4: &[u8],
    dst_4: &mut [u8],
    (width, rad): (usize, usize),
    recip24: u32,
) {
    let row_bytes = width * 4;
    let sp = split_four_px_rows(src_4, row_bytes);
    let mut dp = split_four_px_rows_mut(dst_4, row_bytes);
    let recip24_vec = _mm256_set1_epi32(recip24.cast_signed());
    let left_end = width.min(rad);
    let right_start = left_end.max(width.saturating_sub(rad + 1));
    // SAFETY: Caller verified AVX2 and exact 4-row slices of `width` pixels.
    unsafe {
        let mut sums = init_four_horiz_sums_avx2(sp, width, rad);
        blur_four_horiz_left_avx2(sp, &mut dp, &mut sums, (left_end, width, rad, recip24_vec));
        if left_end < right_start {
            blur_four_horiz_mid_avx2(
                sp,
                &mut dp,
                &mut sums,
                (left_end, right_start, rad, recip24_vec),
            );
        }
        blur_four_horiz_right_avx2(
            sp,
            &mut dp,
            &mut sums,
            (right_start, width, rad, recip24_vec),
        );
    }
}

/// # Safety
/// Caller must ensure CPUID reported `avx2`, `col_sums.len() == row.len()`, and no `i32` overflow.
#[target_feature(enable = "avx2")]
pub unsafe fn accum_vert_init_row_avx2(col_sums: &mut [i32], row: &[u8]) {
    let mut c = 0usize;
    while c + 8 <= col_sums.len() {
        // SAFETY: `c + 8 <= col_sums.len() == row.len()`.
        unsafe {
            let sums_ptr = col_sums.as_mut_ptr().add(c).cast::<__m256i>();
            let sums = _mm256_loadu_si256(sums_ptr);
            let px = _mm256_cvtepu8_epi32(_mm_loadl_epi64(row.as_ptr().add(c).cast()));
            _mm256_storeu_si256(sums_ptr, _mm256_add_epi32(sums, px));
        }
        c += 8;
    }
    while c < col_sums.len() {
        col_sums[c] += i32::from(row[c]);
        c += 1;
    }
}

/// # Safety
/// Caller must ensure CPUID reported `avx2`, `col_sums.len() == row.len()`, and no `i32` overflow.
#[target_feature(enable = "avx2")]
pub unsafe fn init_vert_edge_row_avx2(col_sums: &mut [i32], row: &[u8], weight: i32) {
    let w_vec = _mm256_set1_epi32(weight);
    let mut c = 0usize;
    while c + 8 <= col_sums.len() {
        // SAFETY: `c + 8 <= col_sums.len() == row.len()`.
        unsafe {
            let sums_ptr = col_sums.as_mut_ptr().add(c).cast::<__m256i>();
            let px = _mm256_cvtepu8_epi32(_mm_loadl_epi64(row.as_ptr().add(c).cast()));
            _mm256_storeu_si256(sums_ptr, _mm256_mullo_epi32(px, w_vec));
        }
        c += 8;
    }
    while c < col_sums.len() {
        col_sums[c] = i32::from(row[c]) * weight;
        c += 1;
    }
}

/// # Safety
/// Caller must ensure CPUID reported `avx2`, `col_sums.len() == row.len()`, and no `i32` overflow.
#[target_feature(enable = "avx2")]
pub unsafe fn add_vert_edge_row_avx2(col_sums: &mut [i32], row: &[u8], weight: i32) {
    let w_vec = _mm256_set1_epi32(weight);
    let mut c = 0usize;
    while c + 8 <= col_sums.len() {
        // SAFETY: `c + 8 <= col_sums.len() == row.len()`.
        unsafe {
            let sums_ptr = col_sums.as_mut_ptr().add(c).cast::<__m256i>();
            let sums = _mm256_loadu_si256(sums_ptr);
            let px = _mm256_cvtepu8_epi32(_mm_loadl_epi64(row.as_ptr().add(c).cast()));
            _mm256_storeu_si256(
                sums_ptr,
                _mm256_add_epi32(sums, _mm256_mullo_epi32(px, w_vec)),
            );
        }
        c += 8;
    }
    while c < col_sums.len() {
        col_sums[c] += i32::from(row[c]) * weight;
        c += 1;
    }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn quantize_adjust_8_lanes_vec(vals: __m256, sat: __m256, offsets: __m256) -> __m256i {
    let adjusted = _mm256_add_ps(_mm256_mul_ps(vals, sat), offsets);
    let clamped = _mm256_min_ps(
        _mm256_max_ps(adjusted, _mm256_setzero_ps()),
        _mm256_set1_ps(255.0),
    );
    _mm256_cvttps_epi32(_mm256_add_ps(clamped, _mm256_set1_ps(0.5)))
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn adjust_and_store_bgr_vecs(
    (bv, gv, rv): (__m256i, __m256i, __m256i),
    sat_factor: f32,
    bright_add: f32,
    out_px: &mut [[u8; 4]; 8],
) {
    let (bf, gf, rf) = (
        _mm256_cvtepi32_ps(bv),
        _mm256_cvtepi32_ps(gv),
        _mm256_cvtepi32_ps(rv),
    );
    let lum_num = _mm256_add_epi32(
        _mm256_add_epi32(
            _mm256_mullo_epi32(rv, _mm256_set1_epi32(77)),
            _mm256_mullo_epi32(gv, _mm256_set1_epi32(150)),
        ),
        _mm256_mullo_epi32(bv, _mm256_set1_epi32(29)),
    );
    let scale = _mm256_set1_ps((1.0 - sat_factor) * (1.0 / 256.0));
    let offsets = _mm256_add_ps(
        _mm256_mul_ps(_mm256_cvtepi32_ps(lum_num), scale),
        _mm256_set1_ps(bright_add),
    );
    let sat = _mm256_set1_ps(sat_factor);
    // SAFETY: Caller verified AVX2 support; `out_px` has 32 writable bytes.
    unsafe {
        let bo = quantize_adjust_8_lanes_vec(bf, sat, offsets);
        let go = _mm256_slli_epi32::<8>(quantize_adjust_8_lanes_vec(gf, sat, offsets));
        let ro = _mm256_slli_epi32::<16>(quantize_adjust_8_lanes_vec(rf, sat, offsets));
        let alpha = _mm256_set1_epi32(0xFF00_0000u32.cast_signed());
        let packed = _mm256_or_si256(_mm256_or_si256(bo, go), _mm256_or_si256(ro, alpha));
        _mm256_storeu_si256(out_px.as_mut_ptr().cast(), packed);
    }
}

/// Stores 8 raw BGR `i32` lanes into BGRA8 with opaque alpha `255` using AVX2.
///
/// # Safety
/// Caller must ensure CPUID reported `avx2`.
#[target_feature(enable = "avx2")]
pub unsafe fn pack_raw_bgra_8_vecs_avx2(
    (bv, gv, rv): (__m256i, __m256i, __m256i),
    out_px: &mut [[u8; 4]; 8],
) {
    let mask = _mm256_set1_epi32(0xFF);
    let bo = _mm256_and_si256(bv, mask);
    let go = _mm256_slli_epi32::<8>(_mm256_and_si256(gv, mask));
    let ro = _mm256_slli_epi32::<16>(_mm256_and_si256(rv, mask));
    let alpha = _mm256_set1_epi32(0xFF00_0000u32.cast_signed());
    let packed = _mm256_or_si256(_mm256_or_si256(bo, go), _mm256_or_si256(ro, alpha));
    // SAFETY: `out_px` has 32 writable bytes and AVX2 is verified by caller.
    unsafe { _mm256_storeu_si256(out_px.as_mut_ptr().cast(), packed) };
}

/// Vectorized saturation + luminance adjustment for 8 BGR vector lanes at once.
///
/// # Safety
/// Caller must ensure CPUID reported `avx2` and `sat_factor`/`bright_add` are finite.
#[target_feature(enable = "avx2")]
pub unsafe fn pack_adjusted_bgra_8_vecs_avx2(
    bgr: (__m256i, __m256i, __m256i),
    (sat_factor, bright_add): (f32, f32),
    out_px: &mut [[u8; 4]; 8],
) {
    // SAFETY: Caller verified AVX2 and finite floats.
    unsafe { adjust_and_store_bgr_vecs(bgr, sat_factor, bright_add, out_px) };
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn decode_bilerp_weights_avx2(auxs: __m256i) -> (__m256i, __m256i) {
    let mask_9 = _mm256_set1_epi32(0x1FF);
    let wx = _mm256_and_si256(_mm256_srli_epi32::<2>(auxs), mask_9);
    let wy = _mm256_and_si256(_mm256_srli_epi32::<12>(auxs), mask_9);
    let ix = _mm256_sub_epi32(_mm256_set1_epi32(256), wx);
    let x_weights = _mm256_or_si256(
        _mm256_and_si256(ix, _mm256_set1_epi32(0xFFFF)),
        _mm256_slli_epi32::<16>(wx),
    );
    (x_weights, wy)
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn bilerp_pair_8_avx2(
    top_pairs: &[i32; 8],
    bot_pairs: &[i32; 8],
    x_weights: __m256i,
    wy: __m256i,
) -> __m256i {
    // SAFETY: `top_pairs` and `bot_pairs` are 32-byte `[i32; 8]` slices.
    let (p_top, p_bot) = unsafe {
        (
            _mm256_loadu_si256(top_pairs.as_ptr().cast()),
            _mm256_loadu_si256(bot_pairs.as_ptr().cast()),
        )
    };
    let top = _mm256_madd_epi16(p_top, x_weights);
    let bot = _mm256_madd_epi16(p_bot, x_weights);
    let delta = _mm256_mullo_epi32(_mm256_sub_epi32(bot, top), wy);
    _mm256_srai_epi32::<16>(_mm256_add_epi32(_mm256_slli_epi32::<8>(top), delta))
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn bilerp_chan_8_avx2<const CHAN: usize>(
    src: &[u8],
    stride: usize,
    idxs: &[usize; 8],
    auxs: __m256i,
) -> __m256i {
    let mut top_pairs = [0i32; 8];
    let mut bot_pairs = [0i32; 8];
    let sp = src.as_ptr();
    for i in 0..8 {
        // SAFETY: Caller verified `idxs[i] + stride + 7 <= src.len()` and `CHAN <= 2`.
        unsafe {
            let b0 = idxs[i] + CHAN;
            let b1 = b0 + stride;
            top_pairs[i] = i32::from(*sp.add(b0)) | (i32::from(*sp.add(b0 + 4)) << 16);
            bot_pairs[i] = i32::from(*sp.add(b1)) | (i32::from(*sp.add(b1 + 4)) << 16);
        }
    }
    // SAFETY: Caller verified AVX2 support.
    unsafe {
        let (x_weights, wy) = decode_bilerp_weights_avx2(auxs);
        bilerp_pair_8_avx2(&top_pairs, &bot_pairs, x_weights, wy)
    }
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "masked packed 16-bit lane pair fits in u32/i32"
)]
#[target_feature(enable = "avx2")]
unsafe fn bilerp_bgr_8_avx2(
    src: &[u8],
    stride: usize,
    idxs: &[usize; 8],
    auxs: __m256i,
) -> (__m256i, __m256i, __m256i) {
    let (mut b_top, mut b_bot) = ([0i32; 8], [0i32; 8]);
    let (mut g_top, mut g_bot) = ([0i32; 8], [0i32; 8]);
    let (mut r_top, mut r_bot) = ([0i32; 8], [0i32; 8]);
    let sp = src.as_ptr();
    for i in 0..8 {
        // SAFETY: Caller verified `idxs[i] + stride + 8 <= src.len()`.
        let (t64, b64) = unsafe {
            (
                sp.add(idxs[i]).cast::<u64>().read_unaligned(),
                sp.add(idxs[i] + stride).cast::<u64>().read_unaligned(),
            )
        };
        b_top[i] = (((t64 & 0xFF) | ((t64 >> 16) & 0x00FF_0000)) as u32).cast_signed();
        b_bot[i] = (((b64 & 0xFF) | ((b64 >> 16) & 0x00FF_0000)) as u32).cast_signed();
        g_top[i] = ((((t64 >> 8) & 0xFF) | ((t64 >> 24) & 0x00FF_0000)) as u32).cast_signed();
        g_bot[i] = ((((b64 >> 8) & 0xFF) | ((b64 >> 24) & 0x00FF_0000)) as u32).cast_signed();
        r_top[i] = ((((t64 >> 16) & 0xFF) | ((t64 >> 32) & 0x00FF_0000)) as u32).cast_signed();
        r_bot[i] = ((((b64 >> 16) & 0xFF) | ((b64 >> 32) & 0x00FF_0000)) as u32).cast_signed();
    }
    // SAFETY: Caller verified AVX2 support.
    unsafe {
        let (xw, wy) = decode_bilerp_weights_avx2(auxs);
        (
            bilerp_pair_8_avx2(&b_top, &b_bot, xw, wy),
            bilerp_pair_8_avx2(&g_top, &g_bot, xw, wy),
            bilerp_pair_8_avx2(&r_top, &r_bot, xw, wy),
        )
    }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn sample_chroma_split_8_avx2(
    src: &[u8],
    stride: usize,
    c8: &[[i32; 6]; 8],
    (b_idxs, b_aux_v): (&[usize; 8], __m256i),
) -> (__m256i, __m256i, __m256i) {
    let (mut g_idxs, mut r_idxs) = ([0usize; 8], [0usize; 8]);
    let (mut g_aux, mut r_aux) = ([0i32; 8], [0i32; 8]);
    for i in 0..8 {
        g_idxs[i] = c8[i][2].cast_unsigned() as usize;
        g_aux[i] = c8[i][3];
        r_idxs[i] = c8[i][4].cast_unsigned() as usize;
        r_aux[i] = c8[i][5];
    }
    // SAFETY: Caller verified AVX2 and per-channel bounds/aux invariants.
    unsafe {
        let bv = bilerp_chan_8_avx2::<0>(src, stride, b_idxs, b_aux_v);
        let gv = bilerp_chan_8_avx2::<1>(
            src,
            stride,
            &g_idxs,
            _mm256_loadu_si256(g_aux.as_ptr().cast()),
        );
        let rv = bilerp_chan_8_avx2::<2>(
            src,
            stride,
            &r_idxs,
            _mm256_loadu_si256(r_aux.as_ptr().cast()),
        );
        (bv, gv, rv)
    }
}

/// Samples 8 chroma or mono refraction cells using AVX2 2×2 bilinear interpolation.
///
/// # Safety
/// Caller must ensure CPUID reported `avx2`, every cell in `c8` has non-negative indices
/// `<= src.len() - stride - 8`, `c[4] != FILTERED_FOOTPRINT`, `(aux == 0 || (aux & 3) == 3)`
/// for all 3 channels, and mono cells have matching `c[2]/c[3]`.
#[must_use]
#[target_feature(enable = "avx2")]
pub unsafe fn sample_chroma_or_mono_8_avx2(
    src: &[u8],
    stride: usize,
    c8: &[[i32; 6]; 8],
) -> (__m256i, __m256i, __m256i) {
    let mut b_idxs = [0usize; 8];
    let mut b_aux = [0i32; 8];
    let mut all_mono = true;
    for i in 0..8 {
        b_idxs[i] = c8[i][0].cast_unsigned() as usize;
        b_aux[i] = c8[i][1];
        all_mono &= c8[i][0] == c8[i][4] && c8[i][1] == c8[i][5];
    }
    // SAFETY: `b_aux` is a 32-byte `[i32; 8]` array and caller verified bounds & AVX2.
    unsafe {
        let b_aux_v = _mm256_loadu_si256(b_aux.as_ptr().cast());
        if all_mono {
            bilerp_bgr_8_avx2(src, stride, &b_idxs, b_aux_v)
        } else {
            sample_chroma_split_8_avx2(src, stride, c8, (&b_idxs, b_aux_v))
        }
    }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn blend_footprint_8_avx2(
    (ob, og, or): (__m256i, __m256i, __m256i),
    (ib, ig, ir): (__m256i, __m256i, __m256i),
    ch: __m256i,
) -> (__m256i, __m256i, __m256i) {
    let (c128, c256) = (_mm256_set1_epi32(128), _mm256_set1_epi32(256));
    let w0 = _mm256_add_epi32(c128, _mm256_srai_epi32::<1>(ch));
    let w2 = _mm256_sub_epi32(
        c128,
        _mm256_srai_epi32::<8>(_mm256_mullo_epi32(ch, _mm256_set1_epi32(58))),
    );
    let bv = _mm256_srai_epi32::<8>(_mm256_add_epi32(
        _mm256_add_epi32(
            _mm256_mullo_epi32(ob, _mm256_sub_epi32(c256, w0)),
            _mm256_mullo_epi32(ib, w0),
        ),
        c128,
    ));
    let gv = _mm256_srai_epi32::<1>(_mm256_add_epi32(
        _mm256_add_epi32(og, ig),
        _mm256_set1_epi32(1),
    ));
    let rv = _mm256_srai_epi32::<8>(_mm256_add_epi32(
        _mm256_add_epi32(
            _mm256_mullo_epi32(or, _mm256_sub_epi32(c256, w2)),
            _mm256_mullo_epi32(ir, w2),
        ),
        c128,
    ));
    (bv, gv, rv)
}

/// Samples 8 `FILTERED_FOOTPRINT` cells using AVX2 2-tap bilinear interpolation and blending.
///
/// # Safety
/// Caller must ensure CPUID reported `avx2`, every cell in `c8` has `c[4] == FILTERED_FOOTPRINT`,
/// non-negative `c[0], c[2] <= src.len() - stride - 8`, `0 <= c[5] <= 1_000_000`, and
/// `(aux == 0 || (aux & 3) == 3)` for `c[1]` and `c[3]`.
#[must_use]
#[target_feature(enable = "avx2")]
pub unsafe fn sample_footprint_8_avx2(
    src: &[u8],
    stride: usize,
    c8: &[[i32; 6]; 8],
) -> (__m256i, __m256i, __m256i) {
    let (mut idx0, mut idx1) = ([0usize; 8], [0usize; 8]);
    let (mut aux0, mut aux1, mut chroma) = ([0i32; 8], [0i32; 8], [0i32; 8]);
    for i in 0..8 {
        idx0[i] = c8[i][0].cast_unsigned() as usize;
        aux0[i] = c8[i][1];
        idx1[i] = c8[i][2].cast_unsigned() as usize;
        aux1[i] = c8[i][3];
        chroma[i] = c8[i][5];
    }
    // SAFETY: Stack `[i32; 8]` arrays are 32 bytes each and caller verified bounds & AVX2.
    unsafe {
        let outer = bilerp_bgr_8_avx2(src, stride, &idx0, _mm256_loadu_si256(aux0.as_ptr().cast()));
        let inner = bilerp_bgr_8_avx2(src, stride, &idx1, _mm256_loadu_si256(aux1.as_ptr().cast()));
        blend_footprint_8_avx2(outer, inner, _mm256_loadu_si256(chroma.as_ptr().cast()))
    }
}

/// Vectorized saturation + luminance adjustment for 8 BGR pixels at once.
///
/// # Safety
/// Caller must ensure CPUID reported `avx2`, `b/g/r` contain values in `0..=255`, and `sat_factor`
/// and `bright_add` are finite.
#[target_feature(enable = "avx2")]
pub unsafe fn pack_adjusted_bgra_8_avx2(
    bgr: ([i32; 8], [i32; 8], [i32; 8]),
    sat_factor: f32,
    bright_add: f32,
    out_px: &mut [[u8; 4]; 8],
) {
    let (bs, gs, rs) = bgr;
    // SAFETY: Stack `[i32; 8]` arrays are 32 bytes each and AVX2 is verified by caller.
    unsafe {
        let bv = _mm256_loadu_si256(bs.as_ptr().cast());
        let gv = _mm256_loadu_si256(gs.as_ptr().cast());
        let rv = _mm256_loadu_si256(rs.as_ptr().cast());
        adjust_and_store_bgr_vecs((bv, gv, rv), sat_factor, bright_add, out_px);
    }
}

/// Copies 8 contiguous BGRA pixels with alpha forced to `255` using AVX2.
///
/// # Safety
/// Caller must ensure CPUID reported `avx2` and `src_32.len() == 32`.
#[target_feature(enable = "avx2")]
pub unsafe fn copy_opaque_bgra_8_avx2(src_32: &[u8], out_px: &mut [[u8; 4]; 8]) {
    let alpha = _mm256_set1_epi32(0xFF00_0000u32.cast_signed());
    // SAFETY: `src_32` has 32 readable bytes and `out_px` has 32 writable bytes.
    unsafe {
        let raw = _mm256_loadu_si256(src_32.as_ptr().cast());
        _mm256_storeu_si256(out_px.as_mut_ptr().cast(), _mm256_or_si256(raw, alpha));
    }
}

/// Loads 8 contiguous BGRA pixels, adjusts saturation/brightness, and stores with alpha `255`.
///
/// # Safety
/// Caller must ensure CPUID reported `avx2`, `src_32.len() == 32`, and floats are finite.
#[target_feature(enable = "avx2")]
pub unsafe fn adjust_passthrough_bgra_8_avx2(
    src_32: &[u8],
    sat_factor: f32,
    bright_add: f32,
    out_px: &mut [[u8; 4]; 8],
) {
    let mask = _mm256_set1_epi32(0xFF);
    // SAFETY: `src_32` has 32 readable bytes and AVX2 is verified by caller.
    unsafe {
        let raw = _mm256_loadu_si256(src_32.as_ptr().cast());
        let bv = _mm256_and_si256(raw, mask);
        let gv = _mm256_and_si256(_mm256_srli_epi32::<8>(raw), mask);
        let rv = _mm256_and_si256(_mm256_srli_epi32::<16>(raw), mask);
        adjust_and_store_bgr_vecs((bv, gv, rv), sat_factor, bright_add, out_px);
    }
}

/// Swaps B and R channels in-place across 4-byte BGRA/RGBA pixels using AVX2.
///
/// # Safety
/// Caller must ensure CPUID reported `avx2`.
#[target_feature(enable = "avx2")]
pub unsafe fn swizzle_bgra_rgba_in_place_avx2(bytes: &mut [u8]) {
    let mask = _mm256_setr_epi8(
        2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15, 2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11,
        14, 13, 12, 15,
    );
    let (chunks, rem) = bytes.as_chunks_mut::<32>();
    for chunk in chunks {
        let ptr = chunk.as_mut_ptr().cast::<__m256i>();
        // SAFETY: `chunk` is 32 contiguous bytes.
        unsafe {
            let v = _mm256_loadu_si256(ptr);
            _mm256_storeu_si256(ptr, _mm256_shuffle_epi8(v, mask));
        }
    }
    for px in rem.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
}

/// Copies BGRA/RGBA pixels from `src` to `dst` while swapping B and R channels using AVX2.
///
/// # Safety
/// Caller must ensure CPUID reported `avx2` and `src.len() == dst.len()`.
#[target_feature(enable = "avx2")]
pub unsafe fn swizzle_bgra_to_rgba_avx2(src: &[u8], dst: &mut [u8]) {
    let mask = _mm256_setr_epi8(
        2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15, 2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11,
        14, 13, 12, 15,
    );
    let (s_chunks, s_rem) = src.as_chunks::<32>();
    let (d_chunks, d_rem) = dst.as_chunks_mut::<32>();
    for (s, d) in s_chunks.iter().zip(d_chunks.iter_mut()) {
        // SAFETY: `s` and `d` are 32 contiguous bytes each.
        unsafe {
            let v = _mm256_loadu_si256(s.as_ptr().cast());
            _mm256_storeu_si256(d.as_mut_ptr().cast(), _mm256_shuffle_epi8(v, mask));
        }
    }
    for (s, d) in s_rem
        .as_chunks::<4>()
        .0
        .iter()
        .zip(d_rem.as_chunks_mut::<4>().0)
    {
        *d = [s[2], s[1], s[0], s[3]];
    }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn mul64_const_avx2(x: __m256i, c_lo: __m256i, c_hi: __m256i) -> __m256i {
    let x_hi = _mm256_srli_epi64::<32>(x);
    let lo_lo = _mm256_mul_epu32(x, c_lo);
    let cross = _mm256_add_epi64(_mm256_mul_epu32(x, c_hi), _mm256_mul_epu32(x_hi, c_lo));
    _mm256_add_epi64(lo_lo, _mm256_slli_epi64::<32>(cross))
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn splitmix_mul_consts(c: u64) -> (__m256i, __m256i) {
    (
        _mm256_set1_epi64x((c & 0xFFFF_FFFF).cast_signed()),
        _mm256_set1_epi64x((c >> 32).cast_signed()),
    )
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn splitmix_upper53_4x_avx2(
    mut z: __m256i,
    (m1_lo, m1_hi): (__m256i, __m256i),
    (m2_lo, m2_hi): (__m256i, __m256i),
) -> __m256i {
    z = _mm256_xor_si256(z, _mm256_srli_epi64::<30>(z));
    // SAFETY: Caller verified AVX2 support.
    z = unsafe { mul64_const_avx2(z, m1_lo, m1_hi) };
    z = _mm256_xor_si256(z, _mm256_srli_epi64::<27>(z));
    // SAFETY: Caller verified AVX2 support.
    z = unsafe { mul64_const_avx2(z, m2_lo, m2_hi) };
    _mm256_srli_epi64::<11>(_mm256_xor_si256(z, _mm256_srli_epi64::<31>(z)))
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn pack_grain_4px_avx2(u1: __m256i, u2: __m256i) -> __m128i {
    let lt_mask = _mm256_cmpgt_epi64(u2, u1);
    let diff_u53 = _mm256_blendv_epi8(_mm256_sub_epi64(u1, u2), _mm256_sub_epi64(u2, u1), lt_mask);
    let bias_i = _mm256_set1_epi64x(0x4330_0000_0000_0000_u64.cast_signed());
    let bias_d = _mm256_set1_pd(4_503_599_627_370_496.0);
    // Bit 52 of `0x4330_0000_0000_0000` is 1, so `or` yields `2^52 + (diff_u53 & (2^52 - 1))`;
    // subtract `2^52` only when bit 52 of `diff_u53` is 0 to convert exact 53-bit integers to f64.
    let base = _mm256_castsi256_pd(_mm256_or_si256(diff_u53, bias_i));
    let hi_bit = _mm256_castsi256_pd(_mm256_slli_epi64::<11>(diff_u53));
    let abs_pd = _mm256_sub_pd(base, _mm256_blendv_pd(bias_d, _mm256_setzero_pd(), hi_bit));
    let alpha = _mm256_cvttpd_epi32(_mm256_mul_pd(abs_pd, _mm256_set1_pd(GRAIN_SCALE_ALPHA)));
    let lt_lo = _mm_castsi128_ps(_mm256_castsi256_si128(lt_mask));
    let lt_hi = _mm_castsi128_ps(_mm256_extracti128_si256::<1>(lt_mask));
    let lt_32 = _mm_castps_si128(_mm_shuffle_ps::<0x88>(lt_lo, lt_hi));
    let mul_mask = _mm_or_si128(
        _mm_andnot_si128(lt_32, _mm_set1_epi32(0x0001_0101)),
        _mm_set1_epi32(0x0100_0000),
    );
    _mm_mullo_epi32(alpha, mul_mask)
}

#[inline]
fn grain_pixel_scalar(s1: u64, s2: u64) -> u32 {
    let splitmix = |mut z: u64| {
        z = (z ^ (z >> 30)).wrapping_mul(GRAIN_MUL1);
        z = (z ^ (z >> 27)).wrapping_mul(GRAIN_MUL2);
        (z ^ (z >> 31)) >> 11
    };
    let u1 = splitmix(s1);
    let u2 = splitmix(s2);
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "abs_diff < 2^53 fits exactly in f64 mantissa; result is in [0.0, 55.0]"
    )]
    let alpha = ((u1.abs_diff(u2) as f64) * GRAIN_SCALE_ALPHA) as u32;
    let mask = if u1 >= u2 { 0x0101_0101 } else { 0x0100_0000 };
    alpha.wrapping_mul(mask)
}

/// Fills `out_pixels` with deterministic zero-mean triangular micro-grain (`PBGRA32`) using AVX2.
///
/// # Safety
/// Caller must ensure CPUID reported `avx2`.
#[target_feature(enable = "avx2")]
pub unsafe fn generate_micro_grain_pbgra32_avx2(out_pixels: &mut [u32], seed: u64) {
    let init = if seed == 0 { 1337 } else { seed };
    let step = GRAIN_SPLITMIX_STEP;
    // SAFETY: Caller verified AVX2 support.
    let (m1, m2) = unsafe {
        (
            splitmix_mul_consts(GRAIN_MUL1),
            splitmix_mul_consts(GRAIN_MUL2),
        )
    };
    let step8 = _mm256_set1_epi64x(step.wrapping_mul(8).cast_signed());
    let mut s_odd = _mm256_set_epi64x(
        init.wrapping_add(step.wrapping_mul(7)).cast_signed(),
        init.wrapping_add(step.wrapping_mul(5)).cast_signed(),
        init.wrapping_add(step.wrapping_mul(3)).cast_signed(),
        init.wrapping_add(step).cast_signed(),
    );
    let mut s_even = _mm256_add_epi64(s_odd, _mm256_set1_epi64x(step.cast_signed()));
    let (chunks, rem) = out_pixels.as_chunks_mut::<4>();
    let chunk_count = chunks.len() as u64;
    for chunk in chunks {
        // SAFETY: Caller verified AVX2 and `chunk` is 16 contiguous writable bytes.
        unsafe {
            let u1 = splitmix_upper53_4x_avx2(s_odd, m1, m2);
            let u2 = splitmix_upper53_4x_avx2(s_even, m1, m2);
            _mm_storeu_si128(chunk.as_mut_ptr().cast(), pack_grain_4px_avx2(u1, u2));
        }
        s_odd = _mm256_add_epi64(s_odd, step8);
        s_even = _mm256_add_epi64(s_even, step8);
    }
    let mut state = init.wrapping_add(step.wrapping_mul(chunk_count.wrapping_mul(8)));
    for slot in rem {
        let s1 = state.wrapping_add(step);
        let s2 = s1.wrapping_add(step);
        state = s2;
        *slot = grain_pixel_scalar(s1, s2);
    }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn cmpeq_32_avx2(ap: *const u8, bp: *const u8) -> __m256i {
    // SAFETY: Caller guarantees 32 readable bytes at `ap` and `bp`, and AVX2 support.
    unsafe { _mm256_cmpeq_epi8(_mm256_loadu_si256(ap.cast()), _mm256_loadu_si256(bp.cast())) }
}

/// Returns the index of the first differing byte between `a` and `b` using 64-byte AVX2 scans.
///
/// # Safety
/// Caller must ensure CPUID reported `avx2` and `a.len() == b.len()`.
#[must_use]
#[target_feature(enable = "avx2")]
pub unsafe fn find_first_diff_avx2(a: &[u8], b: &[u8]) -> Option<usize> {
    let (len, ap, bp) = (a.len(), a.as_ptr(), b.as_ptr());
    let mut off = 0usize;
    while off + 64 <= len {
        // SAFETY: `off + 64 <= len == a.len() == b.len()` and AVX2 is verified by caller.
        let (eq0, eq1) = unsafe {
            (
                cmpeq_32_avx2(ap.add(off), bp.add(off)),
                cmpeq_32_avx2(ap.add(off + 32), bp.add(off + 32)),
            )
        };
        if _mm256_movemask_epi8(_mm256_and_si256(eq0, eq1)) != -1 {
            let m0 = _mm256_movemask_epi8(eq0).cast_unsigned();
            return Some(if m0 == u32::MAX {
                off + 32 + (!_mm256_movemask_epi8(eq1).cast_unsigned()).trailing_zeros() as usize
            } else {
                off + (!m0).trailing_zeros() as usize
            });
        }
        off += 64;
    }
    if off + 32 <= len {
        // SAFETY: `off + 32 <= len == a.len() == b.len()` and AVX2 is verified by caller.
        let m = _mm256_movemask_epi8(unsafe { cmpeq_32_avx2(ap.add(off), bp.add(off)) })
            .cast_unsigned();
        if m != u32::MAX {
            return Some(off + (!m).trailing_zeros() as usize);
        }
        off += 32;
    }
    a[off..]
        .iter()
        .zip(&b[off..])
        .position(|(x, y)| x != y)
        .map(|r| off + r)
}

/// Returns the index of the last differing byte between `a` and `b` using 64-byte AVX2 scans.
///
/// # Safety
/// Caller must ensure CPUID reported `avx2` and `a.len() == b.len()`.
#[must_use]
#[target_feature(enable = "avx2")]
pub unsafe fn rfind_first_diff_avx2(a: &[u8], b: &[u8]) -> Option<usize> {
    let (ap, bp) = (a.as_ptr(), b.as_ptr());
    let mut end = a.len();
    while end >= 64 {
        // SAFETY: `end >= 64` and `end <= a.len() == b.len()`, AVX2 verified by caller.
        let (eq0, eq1) = unsafe {
            (
                cmpeq_32_avx2(ap.add(end - 64), bp.add(end - 64)),
                cmpeq_32_avx2(ap.add(end - 32), bp.add(end - 32)),
            )
        };
        if _mm256_movemask_epi8(_mm256_and_si256(eq0, eq1)) != -1 {
            let m1 = _mm256_movemask_epi8(eq1).cast_unsigned();
            return Some(if m1 == u32::MAX {
                let m0 = _mm256_movemask_epi8(eq0).cast_unsigned();
                (end - 64) + (31 - (!m0).leading_zeros() as usize)
            } else {
                (end - 32) + (31 - (!m1).leading_zeros() as usize)
            });
        }
        end -= 64;
    }
    if end >= 32 {
        // SAFETY: `end >= 32` and `end <= a.len() == b.len()`, AVX2 verified by caller.
        let m = _mm256_movemask_epi8(unsafe { cmpeq_32_avx2(ap.add(end - 32), bp.add(end - 32)) })
            .cast_unsigned();
        if m != u32::MAX {
            return Some((end - 32) + (31 - (!m).leading_zeros() as usize));
        }
        end -= 32;
    }
    a[..end].iter().zip(&b[..end]).rposition(|(x, y)| x != y)
}
