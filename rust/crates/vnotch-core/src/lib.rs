//! Pure safe domain core for V-Notch (`#![forbid(unsafe_code)]`).
//!
//! Contains all OS-independent algorithms, state machines, parsers, and
//! narrow boundary seam traits implemented by `vnotch-ffi` and test fakes.

#![forbid(unsafe_code)]

pub mod error;
pub mod i18n;
pub mod log;
pub mod seam;
pub mod security;

pub use error::{TranslationError, VnCoreError};
