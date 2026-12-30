#[inline]
fn row_is_zero(row: &[[u8; 4]]) -> bool {
    row.iter().all(|px| *px == [0; 4])
}

pub(super) fn swizzle_rgba_to_bgra_scalar(src: &[[u8; 4]], dst: &mut [[u8; 4]]) {
    for (s, d) in src.iter().zip(dst.iter_mut()) {
        *d = [s[2], s[1], s[0], s[3]];
    }
}

#[cfg(all(any(target_arch = "x86", target_arch = "x86_64"), not(miri)))]
#[allow(
    clippy::cast_ptr_alignment,
    reason = "_mm_loadu_si128 and _mm_storeu_si128 accept unaligned pointers"
)]
#[target_feature(enable = "ssse3")]
unsafe fn swizzle_rgba_to_bgra_ssse3(src: &[[u8; 4]], dst: &mut [[u8; 4]]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::{
        __m128i, _mm_loadu_si128, _mm_setr_epi8, _mm_shuffle_epi8, _mm_storeu_si128,
    };
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::{
        __m128i, _mm_loadu_si128, _mm_setr_epi8, _mm_shuffle_epi8, _mm_storeu_si128,
    };
    let mask = _mm_setr_epi8(2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15);
    let chunks = src.len() / 4;
    for i in 0..chunks {
        let offset = i * 4;
        // SAFETY: `offset + 4 <= src.len() == dst.len()`, unaligned 16-byte load/store is valid.
        unsafe {
            let v = _mm_loadu_si128(src.as_ptr().add(offset).cast::<__m128i>());
            _mm_storeu_si128(
                dst.as_mut_ptr().add(offset).cast::<__m128i>(),
                _mm_shuffle_epi8(v, mask),
            );
        }
    }
    swizzle_rgba_to_bgra_scalar(&src[chunks * 4..], &mut dst[chunks * 4..]);
}

#[cfg(all(any(target_arch = "x86", target_arch = "x86_64"), not(miri)))]
#[allow(
    clippy::cast_ptr_alignment,
    reason = "_mm256_loadu_si256 and _mm256_storeu_si256 accept unaligned pointers"
)]
#[target_feature(enable = "avx2")]
unsafe fn swizzle_rgba_to_bgra_avx2(src: &[[u8; 4]], dst: &mut [[u8; 4]]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::{
        __m256i, _mm256_loadu_si256, _mm256_setr_epi8, _mm256_shuffle_epi8, _mm256_storeu_si256,
    };
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::{
        __m256i, _mm256_loadu_si256, _mm256_setr_epi8, _mm256_shuffle_epi8, _mm256_storeu_si256,
    };
    let mask = _mm256_setr_epi8(
        2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15, 2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11,
        14, 13, 12, 15,
    );
    let chunks = src.len() / 8;
    for i in 0..chunks {
        let offset = i * 8;
        // SAFETY: `offset + 8 <= src.len() == dst.len()`, unaligned 32-byte load/store is valid.
        unsafe {
            let v = _mm256_loadu_si256(src.as_ptr().add(offset).cast::<__m256i>());
            _mm256_storeu_si256(
                dst.as_mut_ptr().add(offset).cast::<__m256i>(),
                _mm256_shuffle_epi8(v, mask),
            );
        }
    }
    swizzle_rgba_to_bgra_scalar(&src[chunks * 8..], &mut dst[chunks * 8..]);
}

fn swizzle_rgba_to_bgra_row(src: &[[u8; 4]], dst: &mut [[u8; 4]]) {
    let count = src.len().min(dst.len());
    let (src, dst) = (&src[..count], &mut dst[..count]);
    #[cfg(all(any(target_arch = "x86", target_arch = "x86_64"), not(miri)))]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: Runtime detection verified AVX2 and `src.len() == dst.len()`.
            unsafe { swizzle_rgba_to_bgra_avx2(src, dst) };
            return;
        }
        if is_x86_feature_detected!("ssse3") {
            // SAFETY: Runtime detection verified SSSE3 and `src.len() == dst.len()`.
            unsafe { swizzle_rgba_to_bgra_ssse3(src, dst) };
            return;
        }
    }
    swizzle_rgba_to_bgra_scalar(src, dst);
}

pub(super) fn swizzle_padded_surface(
    image: &image::RgbaImage,
    dst_px: &mut [[u8; 4]],
    cap_w: usize,
) {
    let (src_px, _) = image.as_raw().as_chunks::<4>();
    let (w, h) = (image.width() as usize, image.height() as usize);
    for row in 0..h {
        let dst_row = &mut dst_px[row * cap_w..(row + 1) * cap_w];
        swizzle_rgba_to_bgra_row(&src_px[row * w..(row + 1) * w], &mut dst_row[..w]);
        dst_row[w..].fill([0; 4]);
    }
    dst_px[h * cap_w..].fill([0; 4]);
}

fn swizzle_full_width_rows(
    (source, dest): (&[[u8; 4]], &mut [[u8; 4]]),
    (width, prev_written): (usize, u32),
    clip: crate::clock::Clip,
) -> u32 {
    if clip.top >= clip.bottom {
        return prev_written;
    }
    let hot_end = clip.bottom.min(prev_written);
    let mut next_written = prev_written;
    if clip.top < hot_end {
        let start = clip.top as usize * width;
        let end = hot_end as usize * width;
        swizzle_rgba_to_bgra_row(&source[start..end], &mut dest[start..end]);
    }
    for row in hot_end.max(clip.top)..clip.bottom {
        let start = row as usize * width;
        let end = start + width;
        if row_is_zero(&source[start..end]) {
            continue;
        }
        swizzle_rgba_to_bgra_row(&source[start..end], &mut dest[start..end]);
        next_written = next_written.max(row + 1);
    }
    next_written
}

pub(super) fn swizzle_dirty_rows(
    (source, dest): (&[[u8; 4]], &mut [[u8; 4]]),
    (width, prev_written, mirror_x): (usize, u32, bool),
    (clip, left, right): (crate::clock::Clip, u32, u32),
) -> u32 {
    if !mirror_x && clip.left == 0 && clip.right as usize == width {
        return swizzle_full_width_rows((source, dest), (width, prev_written), clip);
    }
    let mut next_written = prev_written;
    for row in clip.top..clip.bottom {
        let offset = row as usize * width;
        let range = offset + clip.left as usize..offset + clip.right as usize;
        if row >= prev_written && row_is_zero(&source[range.clone()]) {
            continue;
        }
        let dst_row = &mut dest[offset + left as usize..offset + right as usize];
        swizzle_rgba_to_bgra_row(&source[range], dst_row);
        if mirror_x {
            dst_row.reverse();
        }
        next_written = next_written.max(row + 1);
    }
    next_written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swizzle_rgba_to_bgra_matches_scalar_across_lengths() {
        for len in [0, 1, 3, 4, 7, 8, 15, 16, 33] {
            let src: Vec<[u8; 4]> = (0..len)
                .map(|i| {
                    let b = u8::try_from(i % 251).unwrap();
                    [
                        b,
                        b.wrapping_add(17),
                        b.wrapping_add(53),
                        b.wrapping_add(97),
                    ]
                })
                .collect();
            let mut actual = vec![[0; 4]; len];
            let mut expected = vec![[0; 4]; len];
            swizzle_rgba_to_bgra_row(&src, &mut actual);
            swizzle_rgba_to_bgra_scalar(&src, &mut expected);
            assert_eq!(actual, expected, "mismatch for length {len}");
        }
    }

    fn assert_swizzle_mirrored(src: &[[u8; 4]], w: usize, h: usize) {
        let mut mir = vec![[0_u8; 4]; w * h];
        let partial = crate::clock::Clip {
            left: 3,
            top: 1,
            right: 19,
            bottom: 6,
        };
        let (ml, mr) = (
            u32::try_from(w).unwrap() - partial.right,
            u32::try_from(w).unwrap() - partial.left,
        );
        let _ = swizzle_dirty_rows((src, &mut mir), (w, 0, true), (partial, ml, mr));
        for row in partial.top..partial.bottom {
            let off = row as usize * w;
            let mut row_exp = vec![[0_u8; 4]; (partial.right - partial.left) as usize];
            swizzle_rgba_to_bgra_scalar(
                &src[off + partial.left as usize..off + partial.right as usize],
                &mut row_exp,
            );
            row_exp.reverse();
            assert_eq!(mir[off + ml as usize..off + mr as usize], row_exp);
        }
    }

    #[test]
    fn swizzle_dirty_rows_contiguous_partial_and_mirrored_match_scalar() {
        let (w, h) = (24_usize, 10_usize);
        let mut src = vec![[0_u8; 4]; w * h];
        for row in 0..7 {
            for col in 0..w {
                let v = u8::try_from((row * 29 + col * 7) % 251 + 1).unwrap();
                src[row * w + col] = [v, v.wrapping_add(11), v.wrapping_add(37), 255];
            }
        }
        let mut dst = vec![[0_u8; 4]; w * h];
        let full = crate::clock::Clip {
            left: 0,
            top: 0,
            right: u32::try_from(w).unwrap(),
            bottom: u32::try_from(h).unwrap(),
        };
        let written = swizzle_dirty_rows((&src, &mut dst), (w, 0, false), (full, 0, full.right));
        assert_eq!(written, 7);
        let hot = crate::clock::Clip { bottom: 7, ..full };
        let written2 =
            swizzle_dirty_rows((&src, &mut dst), (w, written, false), (hot, 0, full.right));
        assert_eq!(written2, 7);
        let mut expected = vec![[0_u8; 4]; w * h];
        swizzle_rgba_to_bgra_scalar(&src, &mut expected);
        assert_eq!(dst, expected);
        assert_swizzle_mirrored(&src, w, h);
    }
}
