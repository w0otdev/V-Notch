//! Runtime-dispatched AVX2+FMA Cooley-Tukey radix-4 / radix-2 FFT kernel matching
//! `Native/Services/VisualizerFftKernel.avx2.cpp`.

#[cfg(all(target_arch = "x86_64", not(miri)))]
use std::arch::x86_64::{
    __m256, _mm256_add_ps, _mm256_fmaddsub_ps, _mm256_loadu_ps, _mm256_movehdup_ps,
    _mm256_moveldup_ps, _mm256_mul_ps, _mm256_permute_ps, _mm256_set1_ps, _mm256_storeu_ps,
    _mm256_sub_ps,
};
use vnotch_core::VnCoreError;
use vnotch_core::audio::dsp::fft_forward;
#[cfg(all(target_arch = "x86_64", not(miri)))]
use vnotch_core::audio::dsp::fft_twiddles;
use vnotch_core::audio::{ComplexF32, hamming_window, is_valid_fft_length};

/// Computes Hamming-windowed forward FFT (scaled by `1/N`), using AVX2+FMA when supported.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `samples.len()` is invalid or `out_fft.len() < samples.len()`.
pub fn windowed_fft_fast(samples: &[f32], out_fft: &mut [ComplexF32]) -> Result<(), VnCoreError> {
    let n = samples.len();
    if !is_valid_fft_length(n) || out_fft.len() < n {
        return Err(VnCoreError::InvalidArg(
            "invalid FFT input or output length",
        ));
    }
    let window = hamming_window(n)?;
    for ((dst, &sample), &win) in out_fft[..n].iter_mut().zip(samples).zip(window) {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Parity with C++ `static_cast<float>(samples[i] * window[i])`"
        )]
        let windowed = (f64::from(sample) * win) as f32;
        *dst = ComplexF32 {
            x: windowed,
            y: 0.0,
        };
    }
    fft_forward_fast(&mut out_fft[..n])
}

/// Computes an in-place forward FFT (scaled by `1/N`), dispatching to AVX2+FMA on capable CPUs.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `data.len()` is not a power of two in `4..=4096`.
pub fn fft_forward_fast(data: &mut [ComplexF32]) -> Result<(), VnCoreError> {
    if !is_valid_fft_length(data.len()) {
        return Err(VnCoreError::InvalidArg("invalid FFT length"));
    }
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            let twiddles = fft_twiddles();
            // SAFETY: CPU support for `avx2` and `fma` was verified immediately above, and
            // `data.len()` was validated as a power of two in `4..=4096` matching `twiddles`.
            unsafe {
                fft_forward_avx2(data, twiddles);
            }
            return Ok(());
        }
    }
    fft_forward(data)
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[inline]
const fn complex_mul(v: ComplexF32, w: ComplexF32) -> ComplexF32 {
    ComplexF32 {
        x: w.x * v.x - w.y * v.y,
        y: w.x * v.y + w.y * v.x,
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[inline]
const fn complex_add(a: ComplexF32, b: ComplexF32) -> ComplexF32 {
    ComplexF32 {
        x: a.x + b.x,
        y: a.y + b.y,
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[inline]
const fn complex_sub(a: ComplexF32, b: ComplexF32) -> ComplexF32 {
    ComplexF32 {
        x: a.x - b.x,
        y: a.y - b.y,
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
fn bit_reverse_permute(data: &mut [ComplexF32]) {
    let n = data.len();
    let i2 = n >> 1;
    let mut j = 0usize;
    for i in 0..n.saturating_sub(1) {
        if i < j {
            data.swap(i, j);
        }
        let mut k = i2;
        while k <= j {
            j -= k;
            k >>= 1;
        }
        j += k;
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[inline]
#[target_feature(enable = "avx2,fma")]
unsafe fn complex_mul_avx2(value: __m256, w: __m256) -> __m256 {
    let swapped = _mm256_permute_ps(value, 0xB1);
    let wr = _mm256_moveldup_ps(w);
    let wi = _mm256_movehdup_ps(w);
    _mm256_fmaddsub_ps(value, wr, _mm256_mul_ps(swapped, wi))
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[inline]
#[target_feature(enable = "avx2,fma")]
/// # Safety
/// `pa` and `pa + 6*quarter` must be valid for 8 `f32` reads/writes, and `first`/`second`
/// must be valid for 8 `f32` reads at the offsets used below.
unsafe fn radix4_kernel_avx2(pa: *mut f32, first: *const f32, second: *const f32, quarter: usize) {
    // SAFETY: Caller guarantees non-overlapping 8-float lanes for `pa + {0,2,4,6}*quarter` and twiddles.
    unsafe {
        let (pb, pc, pd) = (
            pa.add(2 * quarter),
            pa.add(4 * quarter),
            pa.add(6 * quarter),
        );
        let w1 = _mm256_loadu_ps(first);
        let (av, cv) = (_mm256_loadu_ps(pa), _mm256_loadu_ps(pc));
        let (bv, dv) = (
            complex_mul_avx2(_mm256_loadu_ps(pb), w1),
            complex_mul_avx2(_mm256_loadu_ps(pd), w1),
        );
        let (ab, amb) = (_mm256_add_ps(av, bv), _mm256_sub_ps(av, bv));
        let w2_lo = _mm256_loadu_ps(second);
        let w2_hi = _mm256_loadu_ps(second.add(2 * quarter));
        let (cd, cmd) = (
            complex_mul_avx2(_mm256_add_ps(cv, dv), w2_lo),
            complex_mul_avx2(_mm256_sub_ps(cv, dv), w2_hi),
        );
        _mm256_storeu_ps(pa, _mm256_add_ps(ab, cd));
        _mm256_storeu_ps(pc, _mm256_sub_ps(ab, cd));
        _mm256_storeu_ps(pb, _mm256_add_ps(amb, cmd));
        _mm256_storeu_ps(pd, _mm256_sub_ps(amb, cmd));
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "avx2,fma")]
/// # Safety
/// `quarter` must be >= 4, `data.len()` must be a non-zero multiple of `4 * quarter`,
/// and `stage.len() >= quarter` and `next.len() >= 2 * quarter`.
unsafe fn radix4_bulk_avx2(
    data: &mut [ComplexF32],
    stage: &[ComplexF32],
    next: &[ComplexF32],
    quarter: usize,
) {
    let end = quarter & !3;
    let flat = data.as_mut_ptr().cast::<f32>();
    let first = stage.as_ptr().cast::<f32>();
    let second = next.as_ptr().cast::<f32>();
    let n = data.len();
    let mut block = 0usize;
    while block < n {
        let mut k = 0usize;
        while k < end {
            // SAFETY: `block + k + 3 * quarter + 3 < n`, `k + 3 < quarter`, and `k + quarter + 3 < 2 * quarter`.
            unsafe {
                radix4_kernel_avx2(
                    flat.add(2 * (block + k)),
                    first.add(2 * k),
                    second.add(2 * k),
                    quarter,
                );
            }
            k += 4;
        }
        block += 4 * quarter;
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "avx2,fma")]
/// # Safety
/// `l1` must be >= 4, `data.len()` must be a non-zero multiple of `2 * l1`, and `stage.len() >= l1`.
unsafe fn radix2_bulk_avx2(data: &mut [ComplexF32], stage: &[ComplexF32], l1: usize) {
    let end = l1 & !3;
    let flat = data.as_mut_ptr().cast::<f32>();
    let w_ptr = stage.as_ptr().cast::<f32>();
    let n = data.len();
    let l2 = l1 << 1;
    let mut block = 0usize;
    while block < n {
        let mut k = 0usize;
        while k < end {
            // SAFETY: `block + k + l1 + 3 < n` and `k + 3 < l1`.
            unsafe {
                let pa = flat.add(2 * (block + k));
                let pb = pa.add(2 * l1);
                let av = _mm256_loadu_ps(pa);
                let bv = _mm256_loadu_ps(pb);
                let w = _mm256_loadu_ps(w_ptr.add(2 * k));
                let t = complex_mul_avx2(bv, w);
                _mm256_storeu_ps(pa, _mm256_add_ps(av, t));
                _mm256_storeu_ps(pb, _mm256_sub_ps(av, t));
            }
            k += 4;
        }
        block += l2;
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
fn radix4_scalar_stage(
    data: &mut [ComplexF32],
    stage: &[ComplexF32],
    next: &[ComplexF32],
    l1: usize,
) {
    for blk in data.chunks_exact_mut(4 * l1) {
        let (q0, rest) = blk.split_at_mut(l1);
        let (q1, rest) = rest.split_at_mut(l1);
        let (q2, q3) = rest.split_at_mut(l1);
        for k in 0..l1 {
            let (x0, x2) = (q0[k], q2[k]);
            let (x1, x3) = (complex_mul(q1[k], stage[k]), complex_mul(q3[k], stage[k]));
            let (ab, amb) = (complex_add(x0, x1), complex_sub(x0, x1));
            let cd = complex_mul(complex_add(x2, x3), next[k]);
            let cmd = complex_mul(complex_sub(x2, x3), next[k + l1]);
            (q0[k], q2[k]) = (complex_add(ab, cd), complex_sub(ab, cd));
            (q1[k], q3[k]) = (complex_add(amb, cmd), complex_sub(amb, cmd));
        }
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
fn radix2_scalar_stage(data: &mut [ComplexF32], stage: &[ComplexF32], l1: usize) {
    for blk in data.chunks_exact_mut(2 * l1) {
        let (lo, hi) = blk.split_at_mut(l1);
        for ((a, b), &w) in lo.iter_mut().zip(hi.iter_mut()).zip(stage) {
            let prod = complex_mul(*b, w);
            (*a, *b) = (complex_add(*a, prod), complex_sub(*a, prod));
        }
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "avx2,fma")]
/// # Safety
/// `data.len()` must be a power of two in `4..=4096`.
unsafe fn fft_forward_avx2(data: &mut [ComplexF32], twiddles: &[ComplexF32; 4096]) {
    let n = data.len();
    bit_reverse_permute(data);
    let m = n.trailing_zeros();
    let mut l = 0u32;
    while l < m {
        let l1 = 1usize << l;
        let stage = &twiddles[l1 - 1..2 * l1 - 1];
        if l + 1 < m {
            let next = &twiddles[(l1 << 1) - 1..(l1 << 2) - 1];
            if l1 >= 4 {
                // SAFETY: `l1` is a power of two `>= 4` dividing `n / 4`, and slices match `l1` / `2 * l1`.
                unsafe {
                    radix4_bulk_avx2(data, stage, next, l1);
                }
            } else {
                radix4_scalar_stage(data, stage, next, l1);
            }
            l += 2;
        } else {
            if l1 >= 4 {
                // SAFETY: `l1` is a power of two `>= 4` dividing `n / 2`, and `stage.len() == l1`.
                unsafe {
                    radix2_bulk_avx2(data, stage, l1);
                }
            } else {
                radix2_scalar_stage(data, stage, l1);
            }
            l += 1;
        }
    }
    scale_fft_avx2(data);
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "avx2,fma")]
fn scale_fft_avx2(data: &mut [ComplexF32]) {
    #[allow(clippy::cast_precision_loss, reason = "N <= 4096 is exact in f32")]
    let inv_scale = 1.0_f32 / (data.len() as f32);
    let scale_v = _mm256_set1_ps(inv_scale);
    let flat = data.as_mut_ptr().cast::<f32>();
    let total_floats = data.len() * 2;
    let mut idx = 0usize;
    while idx + 8 <= total_floats {
        // SAFETY: `data.len() >= 4` is a power of two so `total_floats` is a multiple of 8.
        unsafe {
            let p = flat.add(idx);
            _mm256_storeu_ps(p, _mm256_mul_ps(_mm256_loadu_ps(p), scale_v));
        }
        idx += 8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simd_fft_matches_scalar_core_across_all_valid_sizes() {
        for shift in 2..=12 {
            let n = 1usize << shift;
            let samples: Vec<f32> = (0..n)
                .map(|i| {
                    #[allow(clippy::cast_precision_loss, reason = "i <= 4096")]
                    let fi = i as f32;
                    0.7 * (fi * 0.13).sin() - 0.25 * (fi * 0.41).cos()
                })
                .collect();
            let mut scalar = vec![ComplexF32::default(); n];
            let mut fast = vec![ComplexF32::default(); n];
            vnotch_core::audio::FftEngine::global()
                .windowed_fft(&samples, &mut scalar)
                .unwrap();
            windowed_fft_fast(&samples, &mut fast).unwrap();
            for (s, f) in scalar.iter().zip(&fast) {
                assert!((s.x - f.x).abs() <= 1e-6);
                assert!((s.y - f.y).abs() <= 1e-6);
            }
        }
    }
}
