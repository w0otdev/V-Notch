//! AVX2 (`x86_64`) webcam pixel conversion kernels matching `WebcamPixelKernels.avx2.cpp` bit-for-bit.

#![allow(
    clippy::cast_ptr_alignment,
    reason = "_mm256_loadu_si256, _mm256_storeu_si256, _mm_loadu_si128, and _mm_loadl_epi64 operate on unaligned pointers"
)]

#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::{
    __m128i, __m256i, _mm_loadl_epi64, _mm_loadu_si128, _mm_shuffle_epi8, _mm_srli_si128,
    _mm256_add_epi16, _mm256_add_epi32, _mm256_blend_epi16, _mm256_cvtepu8_epi32,
    _mm256_loadu_si256, _mm256_max_epi32, _mm256_min_epi32, _mm256_mullo_epi16, _mm256_mullo_epi32,
    _mm256_or_si256, _mm256_packus_epi16, _mm256_set_m128i, _mm256_set1_epi16, _mm256_set1_epi32,
    _mm256_setr_epi8, _mm256_setzero_si256, _mm256_shuffle_epi8, _mm256_shufflehi_epi16,
    _mm256_shufflelo_epi16, _mm256_slli_epi32, _mm256_srai_epi32, _mm256_srli_epi16,
    _mm256_storeu_si256, _mm256_sub_epi32, _mm256_unpackhi_epi8, _mm256_unpacklo_epi8,
};

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn clamp_and_pack_bgra(blue_raw: __m256i, green_raw: __m256i, red_raw: __m256i) -> __m256i {
    let zero = _mm256_setzero_si256();
    let max_val = _mm256_set1_epi32(255);
    let blue = _mm256_min_epi32(
        _mm256_max_epi32(_mm256_srai_epi32::<8>(blue_raw), zero),
        max_val,
    );
    let green = _mm256_min_epi32(
        _mm256_max_epi32(_mm256_srai_epi32::<8>(green_raw), zero),
        max_val,
    );
    let red = _mm256_min_epi32(
        _mm256_max_epi32(_mm256_srai_epi32::<8>(red_raw), zero),
        max_val,
    );
    let opaque_alpha = _mm256_set1_epi32(0xFF00_0000_u32.cast_signed());
    _mm256_or_si256(
        _mm256_or_si256(blue, _mm256_slli_epi32::<8>(green)),
        _mm256_or_si256(_mm256_slli_epi32::<16>(red), opaque_alpha),
    )
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn yuv_to_bgra8_lanes(luma: __m256i, chroma_u: __m256i, chroma_v: __m256i) -> __m256i {
    let rounding = _mm256_set1_epi32(128);
    let lum = _mm256_mullo_epi32(
        _mm256_sub_epi32(luma, _mm256_set1_epi32(16)),
        _mm256_set1_epi32(298),
    );
    let blue_diff = _mm256_sub_epi32(chroma_u, _mm256_set1_epi32(128));
    let red_diff = _mm256_sub_epi32(chroma_v, _mm256_set1_epi32(128));

    let blue_raw = _mm256_add_epi32(
        _mm256_add_epi32(lum, _mm256_mullo_epi32(blue_diff, _mm256_set1_epi32(516))),
        rounding,
    );
    let green_raw = _mm256_add_epi32(
        _mm256_sub_epi32(
            _mm256_sub_epi32(lum, _mm256_mullo_epi32(blue_diff, _mm256_set1_epi32(100))),
            _mm256_mullo_epi32(red_diff, _mm256_set1_epi32(208)),
        ),
        rounding,
    );
    let red_raw = _mm256_add_epi32(
        _mm256_add_epi32(lum, _mm256_mullo_epi32(red_diff, _mm256_set1_epi32(409))),
        rounding,
    );
    // SAFETY: Caller verified AVX2 support.
    unsafe { clamp_and_pack_bgra(blue_raw, green_raw, red_raw) }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn premultiply_16(channels: __m256i) -> __m256i {
    let alpha = _mm256_shufflehi_epi16::<0xFF>(_mm256_shufflelo_epi16::<0xFF>(channels));
    let t = _mm256_add_epi16(_mm256_mullo_epi16(channels, alpha), _mm256_set1_epi16(127));
    let q = _mm256_srli_epi16::<8>(_mm256_add_epi16(
        _mm256_add_epi16(t, _mm256_set1_epi16(1)),
        _mm256_srli_epi16::<8>(t),
    ));
    _mm256_blend_epi16::<0x88>(q, channels)
}

#[target_feature(enable = "avx2")]
unsafe fn run_rgb_in_place_loop<const SWAP_RB: bool, const ALPHA_MODE: i32>(
    pixels: &mut [u8],
) -> usize {
    let swap_rb = _mm256_setr_epi8(
        2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15, 2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11,
        14, 13, 12, 15,
    );
    let opaque_alpha = _mm256_set1_epi32(0xFF00_0000_u32.cast_signed());
    let zero = _mm256_setzero_si256();
    let len = pixels.len();
    let mut i = 0usize;
    while i + 32 <= len {
        let ptr = pixels.as_mut_ptr().wrapping_add(i).cast::<__m256i>();
        // SAFETY: `i + 32 <= pixels.len()`, so 32-byte unaligned load/store is strictly in bounds.
        let mut block = unsafe { _mm256_loadu_si256(ptr) };
        if SWAP_RB {
            block = _mm256_shuffle_epi8(block, swap_rb);
        }
        if ALPHA_MODE == 2 {
            block = _mm256_or_si256(block, opaque_alpha);
        } else if ALPHA_MODE == 1 {
            // SAFETY: Caller verified AVX2 support for `premultiply_16`.
            let lo = unsafe { premultiply_16(_mm256_unpacklo_epi8(block, zero)) };
            // SAFETY: Caller verified AVX2 support for `premultiply_16`.
            let hi = unsafe { premultiply_16(_mm256_unpackhi_epi8(block, zero)) };
            block = _mm256_packus_epi16(lo, hi);
        }
        // SAFETY: `ptr` points within `pixels` for 32 bytes.
        unsafe { _mm256_storeu_si256(ptr, block) };
        i += 32;
    }
    i
}

/// Processes 32-byte blocks of `pixels` with AVX2 and returns the byte index where the scalar tail begins.
///
/// # Safety
/// Caller must ensure `is_x86_feature_detected!("avx2")` is true.
#[target_feature(enable = "avx2")]
pub unsafe fn rgb_in_place_avx2(pixels: &mut [u8], is_rgba: bool, alpha_mode: i32) -> usize {
    if pixels.len() < 32 {
        return 0;
    }
    // SAFETY: Caller verified AVX2 support.
    unsafe {
        if is_rgba {
            match alpha_mode {
                2 => run_rgb_in_place_loop::<true, 2>(pixels),
                1 => run_rgb_in_place_loop::<true, 1>(pixels),
                _ => run_rgb_in_place_loop::<true, 0>(pixels),
            }
        } else {
            match alpha_mode {
                2 => run_rgb_in_place_loop::<false, 2>(pixels),
                1 => run_rgb_in_place_loop::<false, 1>(pixels),
                _ => pixels.len() & !31usize,
            }
        }
    }
}

/// Converts multiples of 8 `Gray8` pixels to `BGRA8` using AVX2 and returns processed pixel count.
///
/// # Safety
/// Caller must ensure `is_x86_feature_detected!("avx2")` is true and `dst.len() >= pixel_count * 4`,
/// `src.len() >= pixel_count`.
#[target_feature(enable = "avx2")]
pub unsafe fn gray8_to_bgra8_avx2(src: &[u8], pixel_count: usize, dst: &mut [u8]) -> usize {
    let expand = _mm256_setr_epi8(
        0, 0, 0, -1, 1, 1, 1, -1, 2, 2, 2, -1, 3, 3, 3, -1, 0, 0, 0, -1, 1, 1, 1, -1, 2, 2, 2, -1,
        3, 3, 3, -1,
    );
    let opaque_alpha = _mm256_set1_epi32(0xFF00_0000_u32.cast_signed());
    let mut i = 0usize;
    while i + 8 <= pixel_count {
        // SAFETY: `i + 8 <= pixel_count <= src.len()` and `(i + 8) * 4 <= dst.len()`.
        unsafe {
            let gray = _mm_loadl_epi64(src.as_ptr().wrapping_add(i).cast::<__m128i>());
            let both_lanes = _mm256_set_m128i(_mm_srli_si128::<4>(gray), gray);
            let bgra = _mm256_or_si256(_mm256_shuffle_epi8(both_lanes, expand), opaque_alpha);
            _mm256_storeu_si256(dst.as_mut_ptr().wrapping_add(i * 4).cast::<__m256i>(), bgra);
        }
        i += 8;
    }
    i
}

/// Converts multiples of 8 `NV12` pixels in one row to `BGRA8` and returns processed pixel count.
///
/// # Safety
/// Caller must ensure `is_x86_feature_detected!("avx2")` is true, `luma_row.len() >= width`,
/// `chroma_row.len() >= width`, and `dst_row.len() >= width * 4`.
#[target_feature(enable = "avx2")]
pub unsafe fn nv12_row_avx2(
    luma_row: &[u8],
    chroma_row: &[u8],
    width: usize,
    dst_row: &mut [u8],
) -> usize {
    // SAFETY: Caller verified AVX2 support; `load_i8x16` reads a 16-byte stack array.
    let (pick_u, pick_v) = unsafe {
        (
            load_i8x16([0, 0, 2, 2, 4, 4, 6, 6, -1, -1, -1, -1, -1, -1, -1, -1]),
            load_i8x16([1, 1, 3, 3, 5, 5, 7, 7, -1, -1, -1, -1, -1, -1, -1, -1]),
        )
    };
    let mut x = 0usize;
    while x + 8 <= width {
        // SAFETY: `x + 8 <= width` guarantees 8-byte source reads and 32-byte destination writes.
        unsafe {
            let luma = _mm_loadl_epi64(luma_row.as_ptr().wrapping_add(x).cast::<__m128i>());
            let chroma = _mm_loadl_epi64(chroma_row.as_ptr().wrapping_add(x).cast::<__m128i>());
            let bgra = yuv_to_bgra8_lanes(
                _mm256_cvtepu8_epi32(luma),
                _mm256_cvtepu8_epi32(_mm_shuffle_epi8(chroma, pick_u)),
                _mm256_cvtepu8_epi32(_mm_shuffle_epi8(chroma, pick_v)),
            );
            _mm256_storeu_si256(
                dst_row.as_mut_ptr().wrapping_add(x * 4).cast::<__m256i>(),
                bgra,
            );
        }
        x += 8;
    }
    x
}

/// Converts multiples of 8 packed `YUY2` pixels to `BGRA8` and returns processed pixel count.
///
/// # Safety
/// Caller must ensure `is_x86_feature_detected!("avx2")` is true, `src.len() >= pixel_count * 2`,
/// and `dst.len() >= pixel_count * 4`.
#[target_feature(enable = "avx2")]
pub unsafe fn yuy2_to_bgra8_avx2(src: &[u8], pixel_count: usize, dst: &mut [u8]) -> usize {
    // SAFETY: Caller verified AVX2 support; `load_i8x16` reads 16-byte stack arrays.
    let (pick_y, pick_u, pick_v) = unsafe {
        (
            load_i8x16([0, 2, 4, 6, 8, 10, 12, 14, -1, -1, -1, -1, -1, -1, -1, -1]),
            load_i8x16([1, 1, 5, 5, 9, 9, 13, 13, -1, -1, -1, -1, -1, -1, -1, -1]),
            load_i8x16([3, 3, 7, 7, 11, 11, 15, 15, -1, -1, -1, -1, -1, -1, -1, -1]),
        )
    };
    let mut i = 0usize;
    while i + 8 <= pixel_count {
        // SAFETY: `i + 8 <= pixel_count` ensures 16-byte `src` load and 32-byte `dst` store.
        unsafe {
            let packed = _mm_loadu_si128(src.as_ptr().wrapping_add(i * 2).cast::<__m128i>());
            let bgra = yuv_to_bgra8_lanes(
                _mm256_cvtepu8_epi32(_mm_shuffle_epi8(packed, pick_y)),
                _mm256_cvtepu8_epi32(_mm_shuffle_epi8(packed, pick_u)),
                _mm256_cvtepu8_epi32(_mm_shuffle_epi8(packed, pick_v)),
            );
            _mm256_storeu_si256(dst.as_mut_ptr().wrapping_add(i * 4).cast::<__m256i>(), bgra);
        }
        i += 8;
    }
    i
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn load_i8x16(bytes: [i8; 16]) -> __m128i {
    // SAFETY: `bytes` is a 16-byte stack array; `_mm_loadu_si128` reads 16 bytes safely.
    unsafe { _mm_loadu_si128(bytes.as_ptr().cast::<__m128i>()) }
}
