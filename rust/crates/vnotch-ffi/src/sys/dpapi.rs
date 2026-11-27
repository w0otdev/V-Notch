//! Win32 DPAPI (`CryptProtectData` / `CryptUnprotectData`) with zeroizing `LocalFree` guard.

use std::ptr;
use std::slice;

use vnotch_core::VnCoreError;
use vnotch_core::seam::SecretProtector;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use zeroize::Zeroize;

/// RAII guard that zeroes DPAPI-allocated `LocalAlloc` memory before calling `LocalFree`.
struct LocalBlobGuard(CRYPT_INTEGER_BLOB);

impl Drop for LocalBlobGuard {
    fn drop(&mut self) {
        if !self.0.pbData.is_null() {
            if self.0.cbData > 0 {
                // SAFETY: `pbData` was allocated by Win32 DPAPI (`LocalAlloc`) with `cbData` bytes
                // and has not been freed yet.
                unsafe {
                    slice::from_raw_parts_mut(self.0.pbData, self.0.cbData as usize).zeroize();
                }
            }
            // SAFETY: `pbData` is a valid non-null `HLOCAL` returned by `CryptProtectData` or
            // `CryptUnprotectData`.
            unsafe {
                LocalFree(self.0.pbData.cast());
            }
            self.0.pbData = ptr::null_mut();
            self.0.cbData = 0;
        }
    }
}

/// Concrete Windows DPAPI implementation of [`SecretProtector`].
pub struct Win32DpapiProtector;

impl SecretProtector for Win32DpapiProtector {
    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
        let len = u32::try_from(plaintext.len())
            .map_err(|_| VnCoreError::LimitExceeded("DPAPI plaintext exceeds u32::MAX"))?;
        let mut dummy = 0u8;
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: len,
            pbData: if plaintext.is_empty() {
                ptr::from_mut(&mut dummy)
            } else {
                plaintext.as_ptr().cast_mut()
            },
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };
        // SAFETY: `in_blob` points to valid memory of length `len` (`dummy` when empty), and
        // `out_blob` is a stack-allocated output struct populated by `CryptProtectData`.
        let ok = unsafe {
            CryptProtectData(
                &raw const in_blob,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &raw mut out_blob,
            )
        };
        if ok == 0 {
            return Err(VnCoreError::Failure("CryptProtectData failed".to_owned()));
        }
        let guard = LocalBlobGuard(out_blob);
        if guard.0.cbData == 0 || guard.0.pbData.is_null() {
            return Ok(Vec::new());
        }
        // SAFETY: `guard.0.pbData` is non-null with `guard.0.cbData` initialized bytes from DPAPI.
        let slice = unsafe { slice::from_raw_parts(guard.0.pbData, guard.0.cbData as usize) };
        Ok(slice.to_vec())
    }

    fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
        if ciphertext.is_empty() {
            return Err(VnCoreError::InvalidArg("DPAPI ciphertext cannot be empty"));
        }
        let len = u32::try_from(ciphertext.len())
            .map_err(|_| VnCoreError::LimitExceeded("DPAPI ciphertext exceeds u32::MAX"))?;
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: len,
            pbData: ciphertext.as_ptr().cast_mut(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };
        // SAFETY: `in_blob` references `ciphertext` for `len` bytes and `out_blob` receives the
        // decrypted `LocalAlloc` buffer.
        let ok = unsafe {
            CryptUnprotectData(
                &raw const in_blob,
                ptr::null_mut(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &raw mut out_blob,
            )
        };
        if ok == 0 {
            return Err(VnCoreError::Unauthorized("CryptUnprotectData failed"));
        }
        let guard = LocalBlobGuard(out_blob);
        if guard.0.cbData == 0 || guard.0.pbData.is_null() {
            return Ok(Vec::new());
        }
        // SAFETY: `guard.0.pbData` is valid for `guard.0.cbData` bytes and zeroized on `guard` drop.
        let slice = unsafe { slice::from_raw_parts(guard.0.pbData, guard.0.cbData as usize) };
        Ok(slice.to_vec())
    }
}
