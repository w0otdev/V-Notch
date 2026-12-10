//! Pure safe domain core for V-Notch (`#![forbid(unsafe_code)]`).
//!
//! Contains all OS-independent algorithms, state machines, parsers, and
//! narrow boundary seam traits implemented by `vnotch-ffi` and test fakes.

#![forbid(unsafe_code)]

pub mod ai_usage;
pub mod audio;
pub mod clipboard;
pub mod display;
pub mod error;
pub mod foundation;
pub mod glass;
pub mod i18n;
pub mod imaging;
pub mod log;
pub mod lyrics;
pub mod media;
pub mod network;
pub mod notify;
pub mod perf;
pub mod platform;
pub mod power;
pub mod privacy;
pub mod seam;
pub mod security;
pub mod settings;
pub mod setup;
pub mod spotlight;
pub mod translation;
pub mod updater;
pub mod webcam;

pub use error::{TranslationError, VnCoreError};
