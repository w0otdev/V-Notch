//! Runtime-dispatched `x86_64` AVX2+FMA SIMD kernels for M06 imaging, M07 audio DSP, and M13 webcam paths.

pub mod fft_avx2;
pub mod glass;
#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
pub mod glass_avx2;
#[cfg(all(target_arch = "x86_64", feature = "ffi-exports"))]
pub mod oklab_avx2;
pub mod webcam;
#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
pub mod webcam_avx2;

pub use fft_avx2::{fft_forward_fast, windowed_fft_fast};
use vnotch_core::imaging::PaletteResult;
use vnotch_core::imaging::palette::extract_advanced_palette;

/// Extracts a Dynamic Island palette, dispatching to AVX2+FMA on supported `x86_64` CPUs.
#[must_use]
pub fn extract_palette_fast(pixels: &[u8], width: i32, height: i32, stride: i32) -> PaletteResult {
    #[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
    if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
        // SAFETY: Runtime CPUID verified both `avx2` and `fma` instruction sets are present.
        return unsafe { oklab_avx2::extract_palette_avx2(pixels, [width, height, stride]) };
    }
    extract_advanced_palette(pixels, width, height, stride)
}
