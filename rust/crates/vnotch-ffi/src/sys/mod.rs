//! Windows OS integration seams for `vnotch-ffi`.

pub mod dpapi;
pub mod fs;
#[cfg(feature = "ffi-exports")]
pub mod m03;
#[cfg(feature = "ffi-exports")]
pub mod m04;
#[cfg(feature = "ffi-exports")]
pub mod m05;
#[cfg(feature = "ffi-exports")]
pub mod m07;
#[cfg(feature = "ffi-exports")]
pub mod m08;
#[cfg(feature = "ffi-exports")]
pub mod m09;
#[cfg(feature = "ffi-exports")]
pub mod m10;
#[cfg(feature = "ffi-exports")]
pub mod m11;
#[cfg(feature = "ffi-exports")]
pub mod m12;
#[cfg(feature = "ffi-exports")]
pub mod memory;
#[cfg(feature = "ffi-exports")]
pub mod webcam;
