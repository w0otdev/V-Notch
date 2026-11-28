//! Runtime-dispatched SIMD kernels for hot audio DSP loops.

pub mod fft_avx2;

pub use fft_avx2::{fft_forward_fast, windowed_fft_fast};
