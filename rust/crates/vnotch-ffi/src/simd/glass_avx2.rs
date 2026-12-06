//! AVX2 (`x86_64`) Liquid Glass kernels matching `vnotch-core::glass` bit-for-bit.

#![allow(
    clippy::cast_ptr_alignment,
    reason = "_mm256_loadu_si256, _mm256_storeu_si256, _mm_loadl_epi64, and _mm_storel_epi64 operate on unaligned pointers"
)]

#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::{
    __m128i, __m256, __m256i, _mm_loadl_epi64, _mm_packus_epi16, _mm_storel_epi64,
    _mm256_add_epi32, _mm256_add_epi64, _mm256_add_ps, _mm256_blend_epi32, _mm256_castsi256_si128,
    _mm256_cmpgt_epi32, _mm256_cvtepi32_ps, _mm256_cvtepu8_epi32, _mm256_cvttps_epi32,
    _mm256_loadu_si256, _mm256_max_ps, _mm256_min_ps, _mm256_mul_epu32, _mm256_mul_ps,
    _mm256_mullo_epi32, _mm256_or_si256, _mm256_packus_epi32, _mm256_permute4x64_epi64,
    _mm256_set_epi64x, _mm256_set1_epi32, _mm256_set1_epi64x, _mm256_set1_ps, _mm256_setzero_ps,
    _mm256_slli_epi64, _mm256_srli_epi64, _mm256_storeu_si256, _mm256_sub_epi32, _mm256_xor_si256,
};

use vnotch_core::glass::hash::frame_hash_128_finish_tail;
use vnotch_core::glass::{ExactByteAverage, avalanche64};

const K_PRIME_LO: u64 = 0x9E37_79B1_85EB_CA87;
const K_PRIME_HI: u64 = 0xC2B2_AE3D_27D4_EB4F;
const K_IDX_PRIME: u64 = 0x1656_67B1_9E37_79F9;
const MULT_LO: i64 = 0x85EB_CA87_u64.cast_signed();
const MULT_HI: i64 = 0xC2B2_AE3D_u64.cast_signed();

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
    let (in_row, out_row) = in_out_rows;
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
            let next_sums = _mm256_add_epi32(sums, _mm256_sub_epi32(inp, outp));
            _mm256_storeu_si256(sums_ptr, next_sums);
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
unsafe fn quantize_adjust_8_lanes(vals: __m256, sat: __m256, offsets: __m256) -> [i32; 8] {
    let adjusted = _mm256_add_ps(_mm256_mul_ps(vals, sat), offsets);
    let clamped = _mm256_min_ps(
        _mm256_max_ps(adjusted, _mm256_setzero_ps()),
        _mm256_set1_ps(255.0),
    );
    let rounded = _mm256_cvttps_epi32(_mm256_add_ps(clamped, _mm256_set1_ps(0.5)));
    let mut out = [0i32; 8];
    // SAFETY: `out` holds 8 writable `i32` elements (32 bytes).
    unsafe {
        _mm256_storeu_si256(out.as_mut_ptr().cast(), rounded);
    }
    out
}

/// Vectorized saturation + luminance adjustment for 8 BGR pixels at once.
///
/// # Safety
/// Caller must ensure CPUID reported `avx2`, `b/g/r` contain values in `0..=255`, and `sat_factor`
/// and `bright_add` are finite.
#[target_feature(enable = "avx2")]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped lanes are guaranteed within 0..=255"
)]
pub unsafe fn pack_adjusted_bgra_8_avx2(
    bgr: ([i32; 8], [i32; 8], [i32; 8]),
    sat_factor: f32,
    bright_add: f32,
    out_px: &mut [[u8; 4]; 8],
) {
    let (bs, gs, rs) = bgr;
    // SAFETY: Stack `[i32; 8]` arrays are 32 bytes each.
    let (bv, gv, rv) = unsafe {
        (
            _mm256_loadu_si256(bs.as_ptr().cast()),
            _mm256_loadu_si256(gs.as_ptr().cast()),
            _mm256_loadu_si256(rs.as_ptr().cast()),
        )
    };
    let bf = _mm256_cvtepi32_ps(bv);
    let gf = _mm256_cvtepi32_ps(gv);
    let rf = _mm256_cvtepi32_ps(rv);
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
    // SAFETY: Caller verified AVX2 support.
    let (bo, go, ro) = unsafe {
        (
            quantize_adjust_8_lanes(bf, sat, offsets),
            quantize_adjust_8_lanes(gf, sat, offsets),
            quantize_adjust_8_lanes(rf, sat, offsets),
        )
    };
    for idx in 0..8 {
        out_px[idx] = [bo[idx] as u8, go[idx] as u8, ro[idx] as u8, 255];
    }
}
