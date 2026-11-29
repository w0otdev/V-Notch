//! AVX2 (`x86_64`) webcam pixel conversion kernels matching `WebcamPixelKernels.avx2.cpp` bit-for-bit.

#![allow(
    clippy::cast_ptr_alignment,
    reason = "_mm256_loadu_si256, _mm256_storeu_si256, _mm_loadu_si128, and _mm_loadl_epi64 operate on unaligned pointers"
)]

#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::{
    __m128i, __m256i, _mm_loadl_epi64, _mm_loadu_si128, _mm_shuffle_epi8, _mm_srli_si128,
    _mm256_add_epi16, _mm256_add_epi32, _mm256_blend_epi16, _mm256_castsi256_si128,
    _mm256_cvtepu8_epi32, _mm256_extracti128_si256, _mm256_loadu_si256, _mm256_max_epi32,
    _mm256_min_epi32, _mm256_mullo_epi16, _mm256_mullo_epi32, _mm256_or_si256, _mm256_packus_epi16,
    _mm256_set_m128i, _mm256_set1_epi16, _mm256_set1_epi32, _mm256_setr_epi8, _mm256_setzero_si256,
    _mm256_shuffle_epi8, _mm256_shufflehi_epi16, _mm256_shufflelo_epi16, _mm256_slli_epi32,
    _mm256_srai_epi32, _mm256_srli_epi16, _mm256_storeu_si256, _mm256_sub_epi32,
    _mm256_unpackhi_epi8, _mm256_unpacklo_epi8,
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
unsafe fn chroma_offsets_bt601(
    chroma_u: __m256i,
    chroma_v: __m256i,
) -> (__m256i, __m256i, __m256i) {
    let rounding = _mm256_set1_epi32(128);
    let blue_diff = _mm256_sub_epi32(chroma_u, rounding);
    let red_diff = _mm256_sub_epi32(chroma_v, rounding);
    let b_off = _mm256_add_epi32(
        _mm256_mullo_epi32(blue_diff, _mm256_set1_epi32(516)),
        rounding,
    );
    let g_off = _mm256_sub_epi32(
        rounding,
        _mm256_add_epi32(
            _mm256_mullo_epi32(blue_diff, _mm256_set1_epi32(100)),
            _mm256_mullo_epi32(red_diff, _mm256_set1_epi32(208)),
        ),
    );
    let r_off = _mm256_add_epi32(
        _mm256_mullo_epi32(red_diff, _mm256_set1_epi32(409)),
        rounding,
    );
    (b_off, g_off, r_off)
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn yuv_to_bgra8_from_offsets(
    luma: __m256i,
    offsets: (__m256i, __m256i, __m256i),
) -> __m256i {
    let lum = _mm256_mullo_epi32(
        _mm256_sub_epi32(luma, _mm256_set1_epi32(16)),
        _mm256_set1_epi32(298),
    );
    // SAFETY: Caller verified AVX2 support.
    unsafe {
        clamp_and_pack_bgra(
            _mm256_add_epi32(lum, offsets.0),
            _mm256_add_epi32(lum, offsets.1),
            _mm256_add_epi32(lum, offsets.2),
        )
    }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn yuv_to_bgra8_lanes(luma: __m256i, chroma_u: __m256i, chroma_v: __m256i) -> __m256i {
    // SAFETY: Caller verified AVX2 support.
    unsafe {
        let offsets = chroma_offsets_bt601(chroma_u, chroma_v);
        yuv_to_bgra8_from_offsets(luma, offsets)
    }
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

/// Converts multiples of 8 `Gray8` pixels (unrolled x2) to `BGRA8` using AVX2 and returns processed pixel count.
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
    while i + 16 <= pixel_count {
        // SAFETY: `i + 16 <= pixel_count <= src.len()` and `(i + 16) * 4 <= dst.len()`.
        unsafe {
            let g16 = _mm_loadu_si128(src.as_ptr().wrapping_add(i).cast::<__m128i>());
            let lo8 = _mm256_set_m128i(_mm_srli_si128::<4>(g16), g16);
            let hi_src = _mm_srli_si128::<8>(g16);
            let hi8 = _mm256_set_m128i(_mm_srli_si128::<4>(hi_src), hi_src);
            let b0 = _mm256_or_si256(_mm256_shuffle_epi8(lo8, expand), opaque_alpha);
            let b1 = _mm256_or_si256(_mm256_shuffle_epi8(hi8, expand), opaque_alpha);
            let out = dst.as_mut_ptr().wrapping_add(i * 4).cast::<__m256i>();
            _mm256_storeu_si256(out, b0);
            _mm256_storeu_si256(out.add(1), b1);
        }
        i += 16;
    }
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

/// Converts a pair of adjacent `NV12` luma rows sharing `chroma_row`, reusing decoded chroma math.
///
/// # Safety
/// Caller must ensure `is_x86_feature_detected!("avx2")` is true, `luma_pair` rows each have
/// `>= width` bytes, `chroma_row.len() >= width`, and `dst_pair` rows each have `>= width * 4` bytes.
#[target_feature(enable = "avx2")]
pub unsafe fn nv12_two_rows_avx2(
    luma_pair: (&[u8], &[u8]),
    chroma_row: &[u8],
    width: usize,
    dst_pair: (&mut [u8], &mut [u8]),
) -> usize {
    // SAFETY: Caller verified AVX2 support; `load_i8x16` reads 16-byte stack arrays.
    let (pick_u, pick_v) = unsafe {
        (
            load_i8x16([0, 0, 2, 2, 4, 4, 6, 6, -1, -1, -1, -1, -1, -1, -1, -1]),
            load_i8x16([1, 1, 3, 3, 5, 5, 7, 7, -1, -1, -1, -1, -1, -1, -1, -1]),
        )
    };
    let (y_top, y_bot) = luma_pair;
    let (d_top, d_bot) = dst_pair;
    let mut x = 0usize;
    while x + 8 <= width {
        // SAFETY: `x + 8 <= width` guarantees 8-byte source reads and 32-byte destination writes.
        unsafe {
            let chroma = _mm_loadl_epi64(chroma_row.as_ptr().wrapping_add(x).cast::<__m128i>());
            let off = chroma_offsets_bt601(
                _mm256_cvtepu8_epi32(_mm_shuffle_epi8(chroma, pick_u)),
                _mm256_cvtepu8_epi32(_mm_shuffle_epi8(chroma, pick_v)),
            );
            let l0 = _mm256_cvtepu8_epi32(_mm_loadl_epi64(y_top.as_ptr().add(x).cast::<__m128i>()));
            let l1 = _mm256_cvtepu8_epi32(_mm_loadl_epi64(y_bot.as_ptr().add(x).cast::<__m128i>()));
            _mm256_storeu_si256(
                d_top.as_mut_ptr().add(x * 4).cast(),
                yuv_to_bgra8_from_offsets(l0, off),
            );
            _mm256_storeu_si256(
                d_bot.as_mut_ptr().add(x * 4).cast(),
                yuv_to_bgra8_from_offsets(l1, off),
            );
        }
        x += 8;
    }
    x
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn yuy2_shuffle_masks() -> (__m256i, __m256i, __m256i) {
    // SAFETY: Caller verified AVX2; `load_i8x16` reads 16-byte stack arrays.
    unsafe {
        let luma128 = load_i8x16([0, 2, 4, 6, 8, 10, 12, 14, -1, -1, -1, -1, -1, -1, -1, -1]);
        let blue128 = load_i8x16([1, 1, 5, 5, 9, 9, 13, 13, -1, -1, -1, -1, -1, -1, -1, -1]);
        let red128 = load_i8x16([3, 3, 7, 7, 11, 11, 15, 15, -1, -1, -1, -1, -1, -1, -1, -1]);
        (
            _mm256_set_m128i(luma128, luma128),
            _mm256_set_m128i(blue128, blue128),
            _mm256_set_m128i(red128, red128),
        )
    }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn yuy2_16px_step_avx2(
    src_ptr: *const u8,
    dst_ptr: *mut u8,
    masks: (__m256i, __m256i, __m256i),
) {
    let (shuf_luma, shuf_blue, shuf_red) = masks;
    // SAFETY: Caller guarantees 32 readable bytes at `src_ptr` and 64 writable bytes at `dst_ptr`.
    unsafe {
        let p = _mm256_loadu_si256(src_ptr.cast::<__m256i>());
        let (ys, us, vs) = (
            _mm256_shuffle_epi8(p, shuf_luma),
            _mm256_shuffle_epi8(p, shuf_blue),
            _mm256_shuffle_epi8(p, shuf_red),
        );
        let bgra0 = yuv_to_bgra8_lanes(
            _mm256_cvtepu8_epi32(_mm256_castsi256_si128(ys)),
            _mm256_cvtepu8_epi32(_mm256_castsi256_si128(us)),
            _mm256_cvtepu8_epi32(_mm256_castsi256_si128(vs)),
        );
        let bgra1 = yuv_to_bgra8_lanes(
            _mm256_cvtepu8_epi32(_mm256_extracti128_si256::<1>(ys)),
            _mm256_cvtepu8_epi32(_mm256_extracti128_si256::<1>(us)),
            _mm256_cvtepu8_epi32(_mm256_extracti128_si256::<1>(vs)),
        );
        let out = dst_ptr.cast::<__m256i>();
        _mm256_storeu_si256(out, bgra0);
        _mm256_storeu_si256(out.add(1), bgra1);
    }
}

/// Converts multiples of 16 packed `YUY2` pixels (with 8-pixel tail) to `BGRA8`.
///
/// # Safety
/// Caller must ensure `is_x86_feature_detected!("avx2")` is true, `src.len() >= pixel_count * 2`,
/// and `dst.len() >= pixel_count * 4`.
#[target_feature(enable = "avx2")]
pub unsafe fn yuy2_to_bgra8_avx2(src: &[u8], pixel_count: usize, dst: &mut [u8]) -> usize {
    // SAFETY: Caller verified AVX2 support.
    let masks = unsafe { yuy2_shuffle_masks() };
    let (shuf_luma, shuf_blue, shuf_red) = masks;
    let mut i = 0usize;
    while i + 16 <= pixel_count {
        // SAFETY: `i + 16 <= pixel_count` ensures 32-byte `src` load and 64-byte `dst` store.
        unsafe {
            yuy2_16px_step_avx2(src.as_ptr().add(i * 2), dst.as_mut_ptr().add(i * 4), masks);
        }
        i += 16;
    }
    while i + 8 <= pixel_count {
        // SAFETY: `i + 8 <= pixel_count` ensures 16-byte `src` load and 32-byte `dst` store.
        unsafe {
            let packed = _mm_loadu_si128(src.as_ptr().add(i * 2).cast::<__m128i>());
            let bgra = yuv_to_bgra8_lanes(
                _mm256_cvtepu8_epi32(_mm_shuffle_epi8(packed, _mm256_castsi256_si128(shuf_luma))),
                _mm256_cvtepu8_epi32(_mm_shuffle_epi8(packed, _mm256_castsi256_si128(shuf_blue))),
                _mm256_cvtepu8_epi32(_mm_shuffle_epi8(packed, _mm256_castsi256_si128(shuf_red))),
            );
            _mm256_storeu_si256(dst.as_mut_ptr().add(i * 4).cast::<__m256i>(), bgra);
        }
        i += 8;
    }
    i
}

/// Converts packed 24-bit `RGB24` or `BGR24` pixels into `BGRA8` using AVX2 and returns processed pixel count.
///
/// # Safety
/// Caller must ensure `is_x86_feature_detected!("avx2")` is true, `src.len() >= pixel_count * 3`,
/// and `dst.len() >= pixel_count * 4`.
#[target_feature(enable = "avx2")]
pub unsafe fn rgb24_to_bgra8_avx2(
    src: &[u8],
    pixel_count: usize,
    is_bgr: bool,
    dst: &mut [u8],
) -> usize {
    // SAFETY: Caller verified AVX2 support; `load_i8x16` reads a 16-byte stack array.
    let shuf = unsafe {
        if is_bgr {
            load_i8x16([0, 1, 2, -1, 3, 4, 5, -1, 6, 7, 8, -1, 9, 10, 11, -1])
        } else {
            load_i8x16([2, 1, 0, -1, 5, 4, 3, -1, 8, 7, 6, -1, 11, 10, 9, -1])
        }
    };
    let opaque_alpha = _mm256_set1_epi32(0xFF00_0000_u32.cast_signed());
    let mut i = 0usize;
    // Reading 16 bytes at `i * 3 + 12` requires `i * 3 + 28 <= pixel_count * 3`, satisfied by `i + 10 <= pixel_count`.
    while i + 10 <= pixel_count {
        // SAFETY: `i + 10 <= pixel_count` guarantees `i * 3 + 28 <= src.len()` and `(i + 8) * 4 <= dst.len()`.
        unsafe {
            let p = src.as_ptr().add(i * 3);
            let lo = _mm_shuffle_epi8(_mm_loadu_si128(p.cast::<__m128i>()), shuf);
            let hi = _mm_shuffle_epi8(_mm_loadu_si128(p.add(12).cast::<__m128i>()), shuf);
            let bgra = _mm256_or_si256(_mm256_set_m128i(hi, lo), opaque_alpha);
            _mm256_storeu_si256(dst.as_mut_ptr().add(i * 4).cast::<__m256i>(), bgra);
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
