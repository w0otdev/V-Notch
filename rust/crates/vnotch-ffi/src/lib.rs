//! FFI boundary, generational handle tables, and OS integration for V-Notch.
//!
//! This is the sole workspace crate permitted to contain `unsafe` code and
//! `extern "system"` C ABI entry points.

#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]

pub mod abi;
pub mod events;
#[cfg(feature = "ffi-exports")]
pub mod exports;
pub mod handles;
#[cfg(feature = "ffi-exports")]
pub mod ml;
pub mod simd;
pub mod sys;

#[cfg(feature = "ffi-exports")]
pub use abi::{vn_abi_capabilities, vn_abi_query, vn_free_bytes, vn_free_string};
#[cfg(feature = "ffi-exports")]
pub use exports::m01::*;
#[cfg(feature = "ffi-exports")]
pub use exports::m02::*;
#[cfg(feature = "ffi-exports")]
pub use exports::m03::*;
#[cfg(feature = "ffi-exports")]
pub use exports::m04::*;
#[cfg(feature = "ffi-exports")]
pub use exports::m05::*;
#[cfg(feature = "ffi-exports")]
pub use exports::m06::*;
#[cfg(feature = "ffi-exports")]
pub use exports::m07::*;
#[cfg(feature = "ffi-exports")]
pub use exports::m08::*;
#[cfg(feature = "ffi-exports")]
pub use exports::m09::*;
#[cfg(feature = "ffi-exports")]
pub use exports::m10::*;
#[cfg(feature = "ffi-exports")]
pub use exports::m11::*;
#[cfg(feature = "ffi-exports")]
pub use exports::m12::*;
#[cfg(feature = "ffi-exports")]
pub use exports::m13::*;
#[cfg(feature = "ffi-exports")]
pub use exports::m14::*;
