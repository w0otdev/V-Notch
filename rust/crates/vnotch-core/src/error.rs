//! Typed error enums for `vnotch-core`, mapped to `VnStatus` at the FFI edge.

use thiserror::Error;

/// Translation-domain error codes preserved across ABI 2.1/2.2.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TranslationError {
    /// Translation request was cancelled before completion.
    #[error("translation cancelled")]
    Cancelled,
    /// Source or target language code is not supported.
    #[error("unsupported translation language: {0}")]
    UnsupportedLanguage(String),
    /// External translation runtime DLL is missing or failed to load.
    #[error("translation runtime missing: {0}")]
    RuntimeMissing(String),
    /// Translation model file is missing or invalid.
    #[error("translation model invalid: {0}")]
    ModelInvalid(String),
    /// Input text exceeds the allowed translation byte or character limit.
    #[error("translation text too long: {len} > {max}")]
    TextTooLong {
        /// Actual input length.
        len: usize,
        /// Maximum supported length.
        max: usize,
    },
}

/// Core domain error propagated throughout `vnotch-core` via `?`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum VnCoreError {
    /// Caller supplied an invalid argument, malformed UTF-8, or out-of-range value.
    #[error("invalid argument: {0}")]
    InvalidArg(&'static str),
    /// Caller-supplied buffer is smaller than required (`*out_written = required`).
    #[error("buffer too small: required {required} bytes")]
    BufferTooSmall {
        /// Required buffer capacity in bytes or elements.
        required: u32,
    },
    /// General I/O, OS, or subsystem operation failure.
    #[error("operation failed: {0}")]
    Failure(String),
    /// Queue, payload, or handle capacity limit was exceeded.
    #[error("limit exceeded: {0}")]
    LimitExceeded(&'static str),
    /// Operation was cancelled via cooperative cancellation.
    #[error("operation cancelled")]
    Cancelled,
    /// Operation timed out waiting on an OS synchronization primitive or I/O.
    #[error("operation timed out: {0}")]
    TimedOut(&'static str),
    /// Authentication, passcode, DPAPI, or signature verification failed.
    #[error("unauthorized: {0}")]
    Unauthorized(&'static str),
    /// Translation subsystem error mapped to `VN_TRANSLATION_*` codes.
    #[error(transparent)]
    Translation(#[from] TranslationError),
}

#[cfg(test)]
mod tests {
    use super::{TranslationError, VnCoreError};

    #[test]
    fn core_error_preserves_translation_variants() {
        let err: VnCoreError = TranslationError::TextTooLong { len: 500, max: 256 }.into();
        assert_eq!(
            err,
            VnCoreError::Translation(TranslationError::TextTooLong { len: 500, max: 256 })
        );
        assert!(err.to_string().contains("500 > 256"));
    }
}
