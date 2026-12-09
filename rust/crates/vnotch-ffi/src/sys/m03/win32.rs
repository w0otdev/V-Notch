//! Win32 clock, DPAPI, NLS normalization, named mutex, atomic file replacement, and Authenticode seams.

use std::ffi::c_void;
use std::fs::OpenOptions;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::ptr::{null, null_mut};

use vnotch_core::VnCoreError;
use vnotch_core::seam::{
    AuthenticodeDetails, AuthenticodeVerifier, Clock, CrossProcessLock, FileReplacer,
    SecretProtector, UnicodeNormalizer,
};
use vnotch_core::settings::DefaultUnicodeNormalizer;
use vnotch_core::updater::encode_upper_hex;
use windows_sys::Win32::Foundation::{
    CloseHandle, FILETIME, GetLastError, HANDLE, LocalFree, WAIT_ABANDONED, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows_sys::Win32::Globalization::{
    LCMAP_LINGUISTIC_CASING, LCMAP_LOWERCASE, LCMapStringEx, LOCALE_NAME_INVARIANT,
    NormalizationKD, NormalizeString,
};
use windows_sys::Win32::Security::Cryptography::{
    CERT_CHAIN_PARA, CERT_CHAIN_POLICY_AUTHENTICODE, CERT_CHAIN_POLICY_PARA,
    CERT_CHAIN_POLICY_STATUS, CERT_CONTEXT, CERT_FIND_SUBJECT_CERT, CERT_INFO,
    CERT_NAME_SIMPLE_DISPLAY_TYPE, CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED,
    CERT_QUERY_FORMAT_FLAG_BINARY, CERT_QUERY_OBJECT_FILE, CERT_SHA1_HASH_PROP_ID,
    CMSG_SIGNER_INFO, CMSG_SIGNER_INFO_PARAM, CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN,
    CertCloseStore, CertFindCertificateInStore, CertFreeCertificateChain,
    CertFreeCertificateContext, CertGetCertificateChain, CertGetCertificateContextProperty,
    CertGetNameStringW, CertVerifyCertificateChainPolicy, CryptMsgClose, CryptMsgGetParam,
    CryptProtectData, CryptQueryObject, CryptUnprotectData, HCERTSTORE, PKCS_7_ASN_ENCODING,
    X509_ASN_ENCODING,
};
use windows_sys::Win32::Security::WinTrust::{
    WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOKE_WHOLECHAIN,
    WTD_STATEACTION_IGNORE, WTD_UI_NONE, WinVerifyTrust,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_SHARE_READ, REPLACEFILE_WRITE_THROUGH, ReplaceFileW,
};
use windows_sys::Win32::System::SystemInformation::{GetSystemTimeAsFileTime, GetTickCount64};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows_sys::core::GUID;

const FILETIME_TO_DOTNET_TICKS: i64 = 504_911_232_000_000_000;
const WINTRUST_GENERIC_VERIFY_V2: GUID = GUID::from_u128(0x00AA_C56B_CD44_11D0_8CC2_00C0_4FC2_95EE);

/// Encodes a `&str` as a null-terminated UTF-16 vector (rejecting embedded NULs).
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `s` contains an interior NUL character.
pub fn to_wide_null(s: &str) -> Result<Vec<u16>, VnCoreError> {
    if s.contains('\0') {
        return Err(VnCoreError::InvalidArg("string contains interior NUL"));
    }
    Ok(s.encode_utf16().chain(std::iter::once(0)).collect())
}

/// Win32 wall-clock & monotonic timer implementation of [`Clock`].
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32Clock;

impl Clock for Win32Clock {
    fn monotonic_ms(&self) -> u64 {
        // SAFETY: `GetTickCount64` has no preconditions and takes no pointers.
        unsafe { GetTickCount64() }
    }

    fn utc_ticks(&self) -> i64 {
        let mut ft = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        // SAFETY: `ft` is a valid stack-allocated `FILETIME` out-parameter.
        unsafe {
            GetSystemTimeAsFileTime(&raw mut ft);
        }
        let raw = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
        i64::try_from(raw)
            .unwrap_or(i64::MAX)
            .saturating_add(FILETIME_TO_DOTNET_TICKS)
    }
}

/// Win32 current-user DPAPI implementation of [`SecretProtector`].
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32SecretProtector;

impl SecretProtector for Win32SecretProtector {
    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
        dpapi_transform(plaintext, None, true)
    }

    fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
        if ciphertext.is_empty() {
            return Err(VnCoreError::Unauthorized("DPAPI ciphertext is empty"));
        }
        dpapi_transform(ciphertext, None, false)
    }

    fn protect_with_entropy(
        &self,
        plaintext: &[u8],
        entropy: Option<&[u8]>,
    ) -> Result<Vec<u8>, VnCoreError> {
        dpapi_transform(plaintext, entropy, true)
    }

    fn unprotect_with_entropy(
        &self,
        ciphertext: &[u8],
        entropy: Option<&[u8]>,
    ) -> Result<Vec<u8>, VnCoreError> {
        if ciphertext.is_empty() {
            return Err(VnCoreError::Unauthorized("DPAPI ciphertext is empty"));
        }
        dpapi_transform(ciphertext, entropy, false)
    }
}

struct LocalBlobGuard(CRYPT_INTEGER_BLOB);

impl Drop for LocalBlobGuard {
    fn drop(&mut self) {
        if !self.0.pbData.is_null() {
            let len = self.0.cbData as usize;
            // SAFETY: `pbData` was allocated by `CryptProtectData`/`CryptUnprotectData` with `cbData` bytes.
            unsafe {
                for i in 0..len {
                    std::ptr::write_volatile(self.0.pbData.add(i), 0);
                }
                let _ = LocalFree(self.0.pbData.cast::<c_void>());
            }
            self.0.pbData = null_mut();
            self.0.cbData = 0;
        }
    }
}

fn dpapi_transform(
    input: &[u8],
    entropy: Option<&[u8]>,
    encrypt: bool,
) -> Result<Vec<u8>, VnCoreError> {
    let mut dummy = 0u8;
    let in_len = u32::try_from(input.len())
        .map_err(|_| VnCoreError::LimitExceeded("DPAPI input exceeds u32::MAX"))?;
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: in_len,
        pbData: if input.is_empty() {
            &raw mut dummy
        } else {
            input.as_ptr().cast_mut()
        },
    };
    let ent_blob = match entropy {
        Some(bytes) if !bytes.is_empty() => Some(CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(bytes.len())
                .map_err(|_| VnCoreError::LimitExceeded("DPAPI entropy exceeds u32::MAX"))?,
            pbData: bytes.as_ptr().cast_mut(),
        }),
        _ => None,
    };
    let mut out_guard = LocalBlobGuard(CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    });
    if call_crypt_protect_or_unprotect(&in_blob, ent_blob.as_ref(), &mut out_guard.0, encrypt) == 0
    {
        return Err(VnCoreError::Unauthorized("Windows DPAPI operation failed"));
    }
    if out_guard.0.cbData == 0 || out_guard.0.pbData.is_null() {
        return Ok(Vec::new());
    }
    // SAFETY: `Crypt*Data` succeeded with non-null `pbData` and valid `cbData` length.
    let slice =
        unsafe { std::slice::from_raw_parts(out_guard.0.pbData, out_guard.0.cbData as usize) };
    Ok(slice.to_vec())
}

fn call_crypt_protect_or_unprotect(
    in_blob: &CRYPT_INTEGER_BLOB,
    ent_blob: Option<&CRYPT_INTEGER_BLOB>,
    out_blob: &mut CRYPT_INTEGER_BLOB,
    encrypt: bool,
) -> i32 {
    let ent_ptr = ent_blob.map_or(null(), std::ptr::from_ref);
    // SAFETY: `in_blob` and optional `ent_blob` point to valid caller bytes and `out_blob` receives LocalAlloc buffer.
    unsafe {
        if encrypt {
            CryptProtectData(
                in_blob,
                null(),
                ent_ptr,
                null_mut(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                out_blob,
            )
        } else {
            CryptUnprotectData(
                in_blob,
                null_mut(),
                ent_ptr,
                null_mut(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                out_blob,
            )
        }
    }
}

/// Win32 NLS `NormalizationKD` + `LCMAP_LOWERCASE` implementation of [`UnicodeNormalizer`].
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32UnicodeNormalizer;

impl UnicodeNormalizer for Win32UnicodeNormalizer {
    fn nfkd_lowercase(&self, input: &str) -> Result<String, VnCoreError> {
        let utf16: Vec<u16> = input.encode_utf16().collect();
        if utf16.is_empty() {
            return Ok(String::new());
        }
        let nfkd = win32_nfkd(&utf16)
            .and_then(|d| win32_lowercase(&d))
            .map(|out| String::from_utf16_lossy(&out));
        match nfkd {
            Some(s) => Ok(s),
            None => DefaultUnicodeNormalizer.nfkd_lowercase(input),
        }
    }
}

fn win32_nfkd(src: &[u16]) -> Option<Vec<u16>> {
    let src_len = i32::try_from(src.len()).ok()?;
    // SAFETY: Querying required length by passing `null_mut(), 0` with valid `src` slice.
    let est = unsafe { NormalizeString(NormalizationKD, src.as_ptr(), src_len, null_mut(), 0) };
    if est <= 0 {
        return None;
    }
    let cap = usize::try_from(est).ok()?;
    let mut buf = vec![0u16; cap];
    // SAFETY: `buf` has capacity `est` matching `NormalizeString` contract.
    let written = unsafe {
        NormalizeString(
            NormalizationKD,
            src.as_ptr(),
            src_len,
            buf.as_mut_ptr(),
            est,
        )
    };
    if written <= 0 {
        return None;
    }
    buf.truncate(usize::try_from(written).ok()?);
    Some(buf)
}

fn win32_lowercase(src: &[u16]) -> Option<Vec<u16>> {
    let src_len = i32::try_from(src.len()).ok()?;
    let flags = LCMAP_LOWERCASE | LCMAP_LINGUISTIC_CASING;
    let req = call_lcmap_invariant(flags, src, &mut []);
    if req <= 0 {
        return None;
    }
    let mut buf = vec![0u16; usize::try_from(req).ok()?];
    let written = call_lcmap_invariant(flags, src, &mut buf);
    if written <= 0 || src_len <= 0 {
        return None;
    }
    buf.truncate(usize::try_from(written).ok()?);
    Some(buf)
}

fn call_lcmap_invariant(flags: u32, src: &[u16], dst: &mut [u16]) -> i32 {
    let Ok(src_len) = i32::try_from(src.len()) else {
        return 0;
    };
    let Ok(dst_len) = i32::try_from(dst.len()) else {
        return 0;
    };
    let dst_ptr = if dst.is_empty() {
        null_mut()
    } else {
        dst.as_mut_ptr()
    };
    // SAFETY: `LOCALE_NAME_INVARIANT`, `src`, and optional `dst` buffer length satisfy `LCMapStringEx`.
    unsafe {
        LCMapStringEx(
            LOCALE_NAME_INVARIANT,
            flags,
            src.as_ptr(),
            src_len,
            dst_ptr,
            dst_len,
            null(),
            null(),
            0,
        )
    }
}

struct OwnedMutexGuard(isize);

impl Drop for OwnedMutexGuard {
    fn drop(&mut self) {
        if self.0 != 0 {
            let h = self.0 as HANDLE;
            // SAFETY: `OwnedMutexGuard` owns an acquired mutex handle `h`.
            unsafe {
                let _ = ReleaseMutex(h);
                let _ = CloseHandle(h);
            }
        }
    }
}

/// Win32 named mutex implementation of [`CrossProcessLock`].
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32CrossProcessLock;

impl CrossProcessLock for Win32CrossProcessLock {
    fn acquire(&self, name: &str, timeout_ms: u32) -> Result<Box<dyn Send + Sync>, VnCoreError> {
        let wide = to_wide_null(name)?;
        // SAFETY: `wide` is null-terminated UTF-16 mutex name.
        let handle = unsafe { CreateMutexW(null(), 0, wide.as_ptr()) };
        if handle.is_null() {
            // SAFETY: Reading `GetLastError` immediately after failed `CreateMutexW`.
            let err = unsafe { GetLastError() };
            return Err(VnCoreError::Failure(format!("CreateMutexW failed ({err})")));
        }
        // SAFETY: `handle` is a valid Win32 mutex handle.
        let wait_rc = unsafe { WaitForSingleObject(handle, timeout_ms) };
        if wait_rc == WAIT_OBJECT_0 || wait_rc == WAIT_ABANDONED {
            Ok(Box::new(OwnedMutexGuard(handle as isize)))
        } else {
            // SAFETY: Mutex was not acquired; close the handle cleanly.
            unsafe {
                let _ = CloseHandle(handle);
            }
            if wait_rc == WAIT_TIMEOUT {
                Err(VnCoreError::TimedOut(
                    "timed out waiting for cross-process settings mutex",
                ))
            } else {
                Err(VnCoreError::Failure(format!(
                    "WaitForSingleObject failed ({wait_rc})"
                )))
            }
        }
    }
}

/// Win32 `ReplaceFileW(..., REPLACEFILE_WRITE_THROUGH)` implementation of [`FileReplacer`].
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32FileReplacer;

impl FileReplacer for Win32FileReplacer {
    fn replace_file(&self, temp_source: &str, destination: &str) -> Result<(), VnCoreError> {
        self.replace_file_with_backup(temp_source, destination, None)
    }

    fn replace_file_with_backup(
        &self,
        temp_source: &str,
        destination: &str,
        backup_destination: Option<&str>,
    ) -> Result<(), VnCoreError> {
        let dst_w = to_wide_replace_path(destination)?;
        let src_w = to_wide_replace_path(temp_source)?;
        let bak_w = backup_destination.map(to_wide_replace_path).transpose()?;
        let bak_ptr = bak_w.as_ref().map_or(null(), Vec::as_ptr);
        // SAFETY: `dst_w`, `src_w`, and optional `bak_w` are null-terminated UTF-16 paths.
        let ok = unsafe {
            ReplaceFileW(
                dst_w.as_ptr(),
                src_w.as_ptr(),
                bak_ptr,
                REPLACEFILE_WRITE_THROUGH,
                null(),
                null(),
            )
        };
        if ok != 0 {
            return Ok(());
        }
        // SAFETY: `GetLastError` reads thread-local Win32 error after `ReplaceFileW` failed.
        let err = unsafe { GetLastError() };
        if backup_destination.is_some() && std::path::Path::new(destination).exists() {
            return Err(VnCoreError::Failure(format!(
                "atomic file replace with backup failed (win32 error {err})"
            )));
        }
        std::fs::rename(temp_source, destination)
            .map_err(|e| VnCoreError::Failure(format!("atomic file replace failed: {e}")))
    }
}

fn to_wide_replace_path(path: &str) -> Result<Vec<u16>, VnCoreError> {
    let wide = to_wide_null(path)?;
    if wide.len() <= 260 || path.starts_with(r"\\?\") || path.starts_with(r"\\.\") {
        return Ok(wide);
    }
    // ReplaceFileW still enforces MAX_PATH without an extended absolute path.
    // Resolve relative segments without following symlinks before adding the prefix.
    let full = std::path::absolute(path).map_err(|error| {
        VnCoreError::Failure(format!("resolve replacement path failed: {error}"))
    })?;
    let full = full.to_string_lossy();
    if full.starts_with(r"\\?\") || full.starts_with(r"\\.\") {
        return to_wide_null(&full);
    }
    let extended = full
        .strip_prefix(r"\\")
        .map_or_else(|| format!(r"\\?\{full}"), |unc| format!(r"\\?\UNC\{unc}"));
    to_wide_null(&extended)
}

/// Win32 `WinVerifyTrust` + `CryptQueryObject` + `CertGetCertificateChain` verifier.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32AuthenticodeVerifier;

impl AuthenticodeVerifier for Win32AuthenticodeVerifier {
    fn inspect_signature(&self, installer_path: &str) -> Result<AuthenticodeDetails, VnCoreError> {
        let path_w = to_wide_null(installer_path)?;
        // Hold a shared-read handle across both trust check and signer extraction to block swaps.
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(installer_path)
            .ok();
        let h_file = file
            .as_ref()
            .map_or(null_mut(), |f| f.as_raw_handle().cast::<c_void>());
        let is_valid_signature = win_verify_trust_with_handle(&path_w, h_file);
        let (thumbprint, publisher, is_chain_valid) = extract_signer_details(&path_w);
        drop(file);
        Ok(AuthenticodeDetails {
            is_valid_signature,
            thumbprint,
            publisher,
            is_chain_valid,
        })
    }
}

/// Performs synchronous Win32 `WinVerifyTrust` Authenticode validation on a UTF-16 path.
#[must_use]
pub fn win_verify_trust_file(path_w: &[u16]) -> bool {
    win_verify_trust_with_handle(path_w, null_mut())
}

fn win_verify_trust_with_handle(path_w: &[u16], h_file: HANDLE) -> bool {
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: u32::try_from(size_of::<WINTRUST_FILE_INFO>()).unwrap_or(0),
        pcwszFilePath: path_w.as_ptr(),
        hFile: h_file,
        pgKnownSubject: null_mut(),
    };
    let mut data = WINTRUST_DATA {
        cbStruct: u32::try_from(size_of::<WINTRUST_DATA>()).unwrap_or(0),
        pPolicyCallbackData: null_mut(),
        pSIPClientData: null_mut(),
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &raw mut file,
        },
        dwStateAction: WTD_STATEACTION_IGNORE,
        hWVTStateData: null_mut(),
        pwszURLReference: null_mut(),
        dwProvFlags: 0,
        dwUIContext: 0,
        pSignatureSettings: null_mut(),
    };
    let mut action = WINTRUST_GENERIC_VERIFY_V2;
    // SAFETY: `action` and `data` point to valid initialized stack structs and `path_w` is NUL-terminated.
    unsafe {
        WinVerifyTrust(
            null_mut(),
            &raw mut action,
            (&raw mut data).cast::<c_void>(),
        ) == 0
    }
}

struct OwnedCertStore(HCERTSTORE);

impl Drop for OwnedCertStore {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `HCERTSTORE` was returned by `CryptQueryObject` and is closed once.
            unsafe {
                let _ = CertCloseStore(self.0, 0);
            }
        }
    }
}

struct OwnedCryptMsg(*mut c_void);

impl Drop for OwnedCryptMsg {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `HCRYPTMSG` was returned by `CryptQueryObject` and is closed once.
            unsafe {
                let _ = CryptMsgClose(self.0);
            }
        }
    }
}

struct OwnedCertContext(*const CERT_CONTEXT);

impl Drop for OwnedCertContext {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `CERT_CONTEXT` was returned by CryptoAPI and is freed once.
            unsafe {
                let _ = CertFreeCertificateContext(self.0);
            }
        }
    }
}

fn query_embedded_msg_and_store(path_w: &[u16]) -> Option<(OwnedCertStore, OwnedCryptMsg)> {
    let mut store: HCERTSTORE = null_mut();
    let mut msg: *mut c_void = null_mut();
    // SAFETY: Querying embedded PKCS#7 store and message handle from NUL-terminated `path_w`.
    let ok = unsafe {
        CryptQueryObject(
            CERT_QUERY_OBJECT_FILE,
            path_w.as_ptr().cast::<c_void>(),
            CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED,
            CERT_QUERY_FORMAT_FLAG_BINARY,
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            &raw mut store,
            &raw mut msg,
            null_mut(),
        )
    };
    let store_guard = OwnedCertStore(store);
    let msg_guard = OwnedCryptMsg(msg);
    if ok == 0 || store_guard.0.is_null() || msg_guard.0.is_null() {
        return None;
    }
    Some((store_guard, msg_guard))
}

fn query_signer_info_bytes(msg: *mut c_void) -> Option<Vec<u8>> {
    let mut info_len: u32 = 0;
    // SAFETY: `msg` is an active PKCS#7 `HCRYPTMSG` handle; probing byte length first.
    let ok = unsafe {
        CryptMsgGetParam(
            msg,
            CMSG_SIGNER_INFO_PARAM,
            0,
            null_mut(),
            &raw mut info_len,
        )
    };
    let len = info_len as usize;
    if ok == 0 || len < size_of::<CMSG_SIGNER_INFO>() || len > 64 * 1024 {
        return None;
    }
    let mut buf = vec![0u8; len];
    // SAFETY: `buf` has capacity `info_len` bytes returned by the first `CryptMsgGetParam` call.
    let fill_ok = unsafe {
        CryptMsgGetParam(
            msg,
            CMSG_SIGNER_INFO_PARAM,
            0,
            buf.as_mut_ptr().cast::<c_void>(),
            &raw mut info_len,
        )
    };
    (fill_ok != 0 && (info_len as usize) >= size_of::<CMSG_SIGNER_INFO>()).then_some(buf)
}

fn find_primary_signer_cert(store: HCERTSTORE, msg: *mut c_void) -> Option<OwnedCertContext> {
    let buf = query_signer_info_bytes(msg)?;
    // SAFETY: `query_signer_info_bytes` verified `buf.len() >= size_of::<CMSG_SIGNER_INFO>()`.
    let signer = unsafe { std::ptr::read_unaligned(buf.as_ptr().cast::<CMSG_SIGNER_INFO>()) };
    // SAFETY: `CERT_INFO` is plain C POD; Issuer/SerialNumber come from embedded `signer`.
    let mut cert_info: CERT_INFO = unsafe { std::mem::zeroed() };
    cert_info.Issuer = signer.Issuer;
    cert_info.SerialNumber = signer.SerialNumber;
    // SAFETY: `store` and `cert_info` live for the call duration; result is wrapped in RAII guard.
    let cert_ctx = unsafe {
        CertFindCertificateInStore(
            store,
            X509_ASN_ENCODING | PKCS_7_ASN_ENCODING,
            0,
            CERT_FIND_SUBJECT_CERT,
            (&raw const cert_info).cast::<c_void>(),
            null(),
        )
    };
    (!cert_ctx.is_null()).then_some(OwnedCertContext(cert_ctx))
}

fn extract_signer_details(path_w: &[u16]) -> (String, String, bool) {
    let Some((store, msg)) = query_embedded_msg_and_store(path_w) else {
        return (String::new(), String::new(), false);
    };
    let Some(cert) = find_primary_signer_cert(store.0, msg.0) else {
        return (String::new(), String::new(), false);
    };
    inspect_cert_context(cert.0)
}

fn inspect_cert_context(cert: *const CERT_CONTEXT) -> (String, String, bool) {
    let thumb = query_sha1_thumbprint(cert);
    let publisher = query_simple_subject(cert);
    let chain_valid = verify_cert_chain_authenticode(cert);
    (thumb, publisher, chain_valid)
}

fn query_sha1_thumbprint(cert: *const CERT_CONTEXT) -> String {
    let mut buf = [0u8; 20];
    let mut len = u32::try_from(buf.len()).unwrap_or(20);
    // SAFETY: `cert` is valid and `buf` is a 20-byte stack buffer for SHA-1 hash.
    let ok = unsafe {
        CertGetCertificateContextProperty(
            cert,
            CERT_SHA1_HASH_PROP_ID,
            buf.as_mut_ptr().cast::<c_void>(),
            &raw mut len,
        )
    };
    if ok == 0 || len as usize > buf.len() {
        return String::new();
    }
    encode_upper_hex(&buf[..len as usize])
}

fn query_simple_subject(cert: *const CERT_CONTEXT) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: `cert` is valid and `buf` holds 256 UTF-16 code units.
    let chars = unsafe {
        CertGetNameStringW(
            cert,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            null(),
            buf.as_mut_ptr(),
            u32::try_from(buf.len()).unwrap_or(256),
        )
    };
    if chars <= 1 {
        return String::new();
    }
    let used = (chars as usize).saturating_sub(1).min(buf.len());
    String::from_utf16_lossy(&buf[..used])
}

fn verify_cert_chain_authenticode(cert: *const CERT_CONTEXT) -> bool {
    // SAFETY: `CERT_CHAIN_PARA` is plain C POD with empty optional fields.
    let mut para: CERT_CHAIN_PARA = unsafe { std::mem::zeroed() };
    para.cbSize = u32::try_from(size_of::<CERT_CHAIN_PARA>()).unwrap_or(0);
    let mut chain_ctx = null_mut();
    // SAFETY: `cert` and `para` are initialized; `chain_ctx` receives chain pointer freed below.
    let ok = unsafe {
        CertGetCertificateChain(
            null_mut(),
            cert,
            null(),
            null_mut(),
            &raw const para,
            0,
            null(),
            &raw mut chain_ctx,
        )
    };
    if ok == 0 || chain_ctx.is_null() {
        return false;
    }
    let policy_para = CERT_CHAIN_POLICY_PARA {
        cbSize: u32::try_from(size_of::<CERT_CHAIN_POLICY_PARA>()).unwrap_or(0),
        dwFlags: 0,
        pvExtraPolicyPara: null_mut(),
    };
    // SAFETY: `CERT_CHAIN_POLICY_STATUS` is plain C out-param POD.
    let mut status: CERT_CHAIN_POLICY_STATUS = unsafe { std::mem::zeroed() };
    status.cbSize = u32::try_from(size_of::<CERT_CHAIN_POLICY_STATUS>()).unwrap_or(0);
    // SAFETY: Valid `chain_ctx`, `policy_para`, and `status` out-param.
    let policy_ok = unsafe {
        CertVerifyCertificateChainPolicy(
            CERT_CHAIN_POLICY_AUTHENTICODE,
            chain_ctx,
            &raw const policy_para,
            &raw mut status,
        )
    };
    // SAFETY: `chain_ctx` was allocated by `CertGetCertificateChain`.
    unsafe { CertFreeCertificateChain(chain_ctx) };
    policy_ok != 0 && status.dwError == 0
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn unsigned_file_reports_invalid_and_empty_signer_details() {
        let tmp =
            std::env::temp_dir().join(format!("vnotch-win32-auth-{}.bin", std::process::id()));
        let write_res = std::fs::write(&tmp, b"MZ\x00\x00unsigned");
        assert!(write_res.is_ok());
        let res = Win32AuthenticodeVerifier.inspect_signature(&tmp.to_string_lossy());
        let _ = std::fs::remove_file(&tmp);
        assert!(res.is_ok());
        if let Ok(details) = res {
            assert!(!details.is_valid_signature);
            assert_eq!(details.thumbprint, "");
            assert_eq!(details.publisher, "");
            assert!(!details.is_chain_valid);
        }
    }

    #[test]
    fn embedded_signed_binary_yields_thumbprint_and_publisher_if_present() {
        let candidate = r"C:\Program Files\dotnet\dotnet.exe";
        if !Path::new(candidate).exists() {
            return;
        }
        let Ok(path_w) = to_wide_null(candidate) else {
            return;
        };
        if query_embedded_msg_and_store(&path_w).is_none() {
            return;
        }
        let Ok(details) = Win32AuthenticodeVerifier.inspect_signature(candidate) else {
            return;
        };
        assert_eq!(details.thumbprint.len(), 40);
        assert_ne!(details.publisher, "");
    }
}
