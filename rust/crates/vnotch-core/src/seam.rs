//! Narrow boundary seam traits connecting `vnotch-core` to OS I/O, external ML DLLs, and test fakes.

use std::path::Path;

use crate::error::VnCoreError;

/// File attribute and reparse-point metadata returned by [`FileReparseInspector`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileEntryMeta {
    /// Win32 `dwFileAttributes` bitmask (`FILE_ATTRIBUTE_DIRECTORY = 0x10`, `REPARSE_POINT = 0x400`).
    pub attributes: u32,
    /// Win32 `WIN32_FIND_DATAW::dwReserved0` reparse tag when `REPARSE_POINT` is set.
    pub reparse_tag: u32,
}

/// Narrow OS seam for inspecting Windows file attributes and reparse tags (`FindFirstFileW` in `vnotch-ffi`).
pub trait FileReparseInspector: Send + Sync {
    /// Inspects `path`, returning `Ok(None)` if not found or `Ok(Some(meta))` if present.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` on OS inspection failure other than not-found.
    fn inspect_entry(&self, path: &Path) -> Result<Option<FileEntryMeta>, VnCoreError>;
}

/// Time source seam for deterministic scheduling, timers, and timeline tests.
pub trait Clock: Send + Sync {
    /// Returns monotonic elapsed milliseconds from an unspecified epoch.
    fn monotonic_ms(&self) -> u64;

    /// Returns UTC wall-clock time as 100-nanosecond ticks since 0001-01-01 (.NET `DateTime.Ticks`).
    fn utc_ticks(&self) -> i64;
}

/// Minimal HTTP response payload returned across the `HttpTransport` seam.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    /// HTTP status code (e.g., `200`, `404`).
    pub status: u16,
    /// Raw UTF-8 or binary response body.
    pub body: Vec<u8>,
}

/// Outbound HTTP/S transport seam implemented over `reqwest`/SChannel in `vnotch-ffi`.
pub trait HttpTransport: Send + Sync {
    /// Performs a synchronous GET request for small feeds/manifests within `timeout_ms`.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` on transport failure or `VnCoreError::Cancelled` on abort.
    fn get_bytes(&self, url: &str, timeout_ms: u32) -> Result<HttpResponse, VnCoreError>;
}

/// OS secret protection seam (DPAPI in `vnotch-ffi`, deterministic XOR/echo in unit tests).
pub trait SecretProtector: Send + Sync {
    /// Encrypts plaintext secrets for the current Windows user context.
    ///
    /// # Errors
    /// Returns `VnCoreError::Unauthorized` or `VnCoreError::Failure` if protection fails.
    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, VnCoreError>;

    /// Decrypts a payload previously sealed by [`SecretProtector::protect`].
    ///
    /// # Errors
    /// Returns `VnCoreError::Unauthorized` if integrity/auth verification fails.
    fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, VnCoreError>;

    /// Encrypts `plaintext` with optional application entropy (`pOptionalEntropy` in Win32 DPAPI).
    ///
    /// # Errors
    /// Returns `VnCoreError::Unauthorized` or `VnCoreError::Failure` if protection fails.
    fn protect_with_entropy(
        &self,
        plaintext: &[u8],
        entropy: Option<&[u8]>,
    ) -> Result<Vec<u8>, VnCoreError> {
        match entropy {
            None => self.protect(plaintext),
            Some(ent) => {
                let mut combined =
                    Vec::with_capacity(ent.len().saturating_add(plaintext.len()).saturating_add(4));
                let tag = u32::try_from(ent.len())
                    .map_err(|_| VnCoreError::LimitExceeded("DPAPI entropy exceeds u32::MAX"))?;
                combined.extend_from_slice(&tag.to_le_bytes());
                combined.extend_from_slice(ent);
                combined.extend_from_slice(plaintext);
                self.protect(&combined)
            }
        }
    }

    /// Decrypts `ciphertext` sealed by [`SecretProtector::protect_with_entropy`].
    ///
    /// # Errors
    /// Returns `VnCoreError::Unauthorized` if integrity/auth verification or entropy check fails.
    fn unprotect_with_entropy(
        &self,
        ciphertext: &[u8],
        entropy: Option<&[u8]>,
    ) -> Result<Vec<u8>, VnCoreError> {
        match entropy {
            None => self.unprotect(ciphertext),
            Some(ent) => {
                let plain = self.unprotect(ciphertext)?;
                if plain.len() < 4 + ent.len() {
                    return Err(VnCoreError::Unauthorized("DPAPI entropy mismatch"));
                }
                let expected_len =
                    u32::from_le_bytes([plain[0], plain[1], plain[2], plain[3]]) as usize;
                if expected_len != ent.len() || &plain[4..4 + ent.len()] != ent {
                    return Err(VnCoreError::Unauthorized("DPAPI entropy mismatch"));
                }
                Ok(plain[4 + ent.len()..].to_vec())
            }
        }
    }
}

/// System clipboard I/O seam for safe reading/writing of UTF-8 text snapshots.
pub trait ClipboardBackend: Send + Sync {
    /// Reads current UTF-8 text from the clipboard, returning `None` if no text is present.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if the clipboard cannot be opened.
    fn read_text(&self) -> Result<Option<String>, VnCoreError>;

    /// Writes UTF-8 text to the clipboard.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if the clipboard cannot be updated.
    fn write_text(&self, text: &str) -> Result<(), VnCoreError>;
}

/// Master audio endpoint control seam (WASAPI in `vnotch-ffi`).
pub trait AudioHardware: Send + Sync {
    /// Reads current master scalar volume in `[0.0, 1.0]` and mute state.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if the audio endpoint is unavailable.
    fn get_master_volume(&self) -> Result<(f32, bool), VnCoreError>;

    /// Sets master scalar volume in `[0.0, 1.0]` and mute state.
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` if `scalar` is out of range or non-finite.
    fn set_master_volume(&self, scalar: f32, muted: bool) -> Result<(), VnCoreError>;
}

/// GPU glass capture/presentation seam (WGC/D3D11/D3D9Ex in `vnotch-ffi`).
pub trait GpuGlassBackend: Send + Sync {
    /// Signals whether the GPU glass backend is initialized and ready for frame submission.
    fn is_ready(&self) -> bool;

    /// Presents the latest prepared glass frame if available.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` on device loss or presentation failure.
    fn present(&self) -> Result<(), VnCoreError>;
}

/// Dynamic ML inference engine seam (`onnxruntime.dll`, `VNotch.Translation.dll`, `llama.dll`).
pub trait MlInferenceEngine: Send + Sync {
    /// Reports whether the external native runtime is loaded and ready.
    fn is_runtime_loaded(&self) -> bool;

    /// Executes an opaque byte-framed inference request and returns the response bytes.
    ///
    /// # Errors
    /// Returns `VnCoreError::Translation` or `VnCoreError::Failure` on inference errors.
    fn infer(&self, input: &[u8]) -> Result<Vec<u8>, VnCoreError>;
}

/// OS-backed Unicode NFKD decomposition + invariant lowercasing seam (`NormalizeString` + `LCMapStringEx`).
pub trait UnicodeNormalizer: Send + Sync {
    /// Applies NFKD decomposition and invariant lowercasing to `input`.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if OS normalization fails.
    fn nfkd_lowercase(&self, input: &str) -> Result<String, VnCoreError>;
}

/// Cross-process named mutex seam (`CreateMutexW` on Windows, in-process fallback in tests).
pub trait CrossProcessLock: Send + Sync {
    /// Acquires an exclusive lock identified by `name` within `timeout_ms`.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` on timeout or OS lock error.
    fn acquire(&self, name: &str, timeout_ms: u32) -> Result<Box<dyn Send + Sync>, VnCoreError>;
}

/// Atomic file replacement seam (`ReplaceFileW`/`MoveFileExW` on Windows, `std::fs::rename` fallback).
pub trait FileReplacer: Send + Sync {
    /// Atomically replaces `destination` with `temp_source`.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if replacement fails.
    fn replace_file(&self, temp_source: &str, destination: &str) -> Result<(), VnCoreError>;

    /// Atomically replaces `destination` with `temp_source`, saving prior contents to `backup_destination` when provided.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if replacement fails.
    fn replace_file_with_backup(
        &self,
        temp_source: &str,
        destination: &str,
        backup_destination: Option<&str>,
    ) -> Result<(), VnCoreError> {
        let _ = backup_destination;
        self.replace_file(temp_source, destination)
    }
}

/// Extracted Windows Authenticode signature and certificate details for policy evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticodeDetails {
    /// Whether `WinVerifyTrust` succeeded with whole-chain revocation checks.
    pub is_valid_signature: bool,
    /// Signer certificate SHA-1 thumbprint (uppercase hex without spaces).
    pub thumbprint: String,
    /// Signer certificate simple subject name.
    pub publisher: String,
    /// Whether X.509 certificate chain building succeeded.
    pub is_chain_valid: bool,
}

/// Windows Authenticode verification seam (`WinVerifyTrust` + `CryptQueryObject` in `vnotch-ffi`).
pub trait AuthenticodeVerifier: Send + Sync {
    /// Verifies the Authenticode signature of `file_path` and extracts signer details.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if the file cannot be inspected.
    fn inspect_signature(&self, file_path: &str) -> Result<AuthenticodeDetails, VnCoreError>;
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use proptest::prelude::*;

    use super::*;

    struct FakeClock {
        mono: AtomicU64,
        utc_ticks: i64,
    }

    impl Clock for FakeClock {
        fn monotonic_ms(&self) -> u64 {
            self.mono.load(Ordering::Relaxed)
        }

        fn utc_ticks(&self) -> i64 {
            self.utc_ticks
        }
    }

    struct FakeProtector;

    impl SecretProtector for FakeProtector {
        fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            Ok(plaintext.iter().map(|b| b ^ 0x5A).collect())
        }

        fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            Ok(ciphertext.iter().map(|b| b ^ 0x5A).collect())
        }
    }

    struct FakeAudio;

    impl AudioHardware for FakeAudio {
        fn get_master_volume(&self) -> Result<(f32, bool), VnCoreError> {
            Ok((0.5, false))
        }

        fn set_master_volume(&self, scalar: f32, _muted: bool) -> Result<(), VnCoreError> {
            if !scalar.is_finite() || !(0.0..=1.0).contains(&scalar) {
                return Err(VnCoreError::InvalidArg("scalar must be within [0.0, 1.0]"));
            }
            Ok(())
        }
    }

    #[test]
    fn seam_traits_work_across_trait_objects() {
        let clock: Box<dyn Clock> = Box::new(FakeClock {
            mono: AtomicU64::new(1_250),
            utc_ticks: 638_000_000_000_000_000,
        });
        assert_eq!(clock.monotonic_ms(), 1_250);
        assert_eq!(clock.utc_ticks(), 638_000_000_000_000_000);

        let audio = FakeAudio;
        assert_eq!(audio.get_master_volume().unwrap(), (0.5, false));
        assert!(audio.set_master_volume(1.2, false).is_err());
        assert!(audio.set_master_volume(f32::NAN, false).is_err());
    }

    fn miri_safe_proptest_config() -> ProptestConfig {
        #[cfg(miri)]
        {
            ProptestConfig {
                cases: 8,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }
        #[cfg(not(miri))]
        {
            ProptestConfig::default()
        }
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn secret_protector_roundtrips_arbitrary_bytes(payload in prop::collection::vec(any::<u8>(), 0..512)) {
            let protector = FakeProtector;
            let sealed = protector.protect(&payload).unwrap();
            let opened = protector.unprotect(&sealed).unwrap();
            prop_assert_eq!(opened, payload);
        }
    }
}
