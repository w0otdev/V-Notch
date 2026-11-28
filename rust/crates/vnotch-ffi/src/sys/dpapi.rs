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
        dpapi_run(plaintext, None, true)
    }

    fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
        if ciphertext.is_empty() {
            return Err(VnCoreError::InvalidArg("DPAPI ciphertext cannot be empty"));
        }
        dpapi_run(ciphertext, None, false)
    }

    fn protect_with_entropy(
        &self,
        plaintext: &[u8],
        entropy: Option<&[u8]>,
    ) -> Result<Vec<u8>, VnCoreError> {
        dpapi_run(plaintext, entropy, true)
    }

    fn unprotect_with_entropy(
        &self,
        ciphertext: &[u8],
        entropy: Option<&[u8]>,
    ) -> Result<Vec<u8>, VnCoreError> {
        if ciphertext.is_empty() {
            return Err(VnCoreError::InvalidArg("DPAPI ciphertext cannot be empty"));
        }
        dpapi_run(ciphertext, entropy, false)
    }
}

fn to_blob(bytes: &[u8], dummy: &mut u8) -> Result<CRYPT_INTEGER_BLOB, VnCoreError> {
    let len = u32::try_from(bytes.len())
        .map_err(|_| VnCoreError::LimitExceeded("DPAPI buffer exceeds u32::MAX"))?;
    Ok(CRYPT_INTEGER_BLOB {
        cbData: len,
        pbData: if bytes.is_empty() {
            ptr::from_mut(dummy)
        } else {
            bytes.as_ptr().cast_mut()
        },
    })
}

fn dpapi_run(input: &[u8], entropy: Option<&[u8]>, encrypt: bool) -> Result<Vec<u8>, VnCoreError> {
    let mut dummy_in = 0u8;
    let in_blob = to_blob(input, &mut dummy_in)?;
    let ent_blob = match entropy {
        Some(bytes) if !bytes.is_empty() => Some(to_blob(bytes, &mut dummy_in)?),
        _ => None,
    };
    let ent_ptr = ent_blob.as_ref().map_or(ptr::null(), ptr::from_ref);
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };
    // SAFETY: `in_blob` and optional `ent_blob` reference valid slices for this call, and `out_blob`
    // is a stack struct populated by DPAPI (`LocalAlloc`), wrapped immediately in `LocalBlobGuard`.
    let ok = unsafe {
        if encrypt {
            CryptProtectData(
                &raw const in_blob,
                ptr::null(),
                ent_ptr,
                ptr::null_mut(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &raw mut out_blob,
            )
        } else {
            CryptUnprotectData(
                &raw const in_blob,
                ptr::null_mut(),
                ent_ptr,
                ptr::null_mut(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &raw mut out_blob,
            )
        }
    };
    copy_dpapi_output(ok, out_blob, encrypt)
}

fn copy_dpapi_output(
    ok: i32,
    out_blob: CRYPT_INTEGER_BLOB,
    encrypt: bool,
) -> Result<Vec<u8>, VnCoreError> {
    if ok == 0 {
        return Err(if encrypt {
            VnCoreError::Failure("CryptProtectData failed".to_owned())
        } else {
            VnCoreError::Unauthorized("CryptUnprotectData failed")
        });
    }
    let guard = LocalBlobGuard(out_blob);
    if guard.0.cbData == 0 || guard.0.pbData.is_null() {
        return Ok(Vec::new());
    }
    // SAFETY: `guard.0.pbData` is valid for `guard.0.cbData` bytes and zeroized on `guard` drop.
    let slice = unsafe { slice::from_raw_parts(guard.0.pbData, guard.0.cbData as usize) };
    Ok(slice.to_vec())
}
