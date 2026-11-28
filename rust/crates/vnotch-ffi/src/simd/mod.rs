//! Runtime-dispatched SIMD kernels for `vnotch-ffi` (`x86_64` AVX2 with safe `vnotch-core` fallback).

#[cfg(all(target_arch = "x86_64", feature = "ffi-exports", not(miri)))]
pub mod webcam_avx2;

pub mod webcam;
