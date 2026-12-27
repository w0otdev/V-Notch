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

#[must_use]
pub(crate) fn encode_hex(bytes: &[u8], uppercase: bool) -> String {
    const LOWER: &[u8; 16] = b"0123456789abcdef";
    const UPPER: &[u8; 16] = b"0123456789ABCDEF";
    let table = if uppercase { UPPER } else { LOWER };
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(char::from(table[usize::from(b >> 4)]));
        out.push(char::from(table[usize::from(b & 0x0F)]));
    }
    out
}

#[inline]
#[must_use]
pub(crate) fn encode_hex_lower(bytes: &[u8]) -> String {
    encode_hex(bytes, false)
}

#[inline]
#[must_use]
pub(crate) fn encode_hex_upper(bytes: &[u8]) -> String {
    encode_hex(bytes, true)
}
