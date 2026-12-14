//! Dynamic ML runtime loaders: ONNX Runtime + DirectML (`ort_api`, `ort_dml`)
//! and optional native translation runtimes (`ct2_lite`, `llama_qwen`).
//!
//! Neither `VNotch.Translation.dll` (`ct2_lite`) nor `llama.dll` (`llama_qwen`) is
//! statically linked into `vnotch_rust.dll`, avoiding build-time C++/SDK dependencies
//! and mapping absent runtimes cleanly to `TranslationError::RuntimeMissing`.

#![allow(
    clippy::missing_errors_doc,
    reason = "Runtime loaders map all missing-DLL and loader failures to VnCoreError::Translation(RuntimeMissing)"
)]

pub mod ct2_lite;
pub mod llama_qwen;
pub mod ort_api;
pub mod ort_dml;

use std::ffi::CStr;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};
use vnotch_core::seam::{AuthenticodeDetails, AuthenticodeVerifier};
use vnotch_core::security::paths::{
    has_blocked_reparse_point, is_fully_qualified_windows_path, local_path_is_unc,
};
use vnotch_core::translation::policy::verify_sha256_digest;
use vnotch_core::{TranslationError, VnCoreError};
use windows_sys::Win32::Foundation::{FreeLibrary, HANDLE, HMODULE};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, GetFileInformationByHandle,
};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleFileNameW, GetModuleHandleExW, GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
    LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};

use crate::sys::fs::Win32ReparseInspector;
use crate::sys::m03::Win32AuthenticodeVerifier;

pub(crate) fn runtime_missing(detail: impl Into<String>) -> VnCoreError {
    VnCoreError::Translation(TranslationError::RuntimeMissing(detail.into()))
}

/// Converts a UTF-8 string into a null-terminated UTF-16 buffer for Win32 APIs.
#[must_use]
pub(crate) fn to_wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Resolves the path of the currently executing module (`vnotch_rust.dll` / test binary).
pub(crate) fn current_module_path() -> Option<PathBuf> {
    let mut owner: HMODULE = std::ptr::null_mut();
    let addr = (current_module_path as *const ()).cast::<u16>();
    // SAFETY: `GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | UNCHANGED_REFCOUNT` borrows a static
    // code address within this module without incrementing reference count or closing the handle.
    let ok = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            addr,
            &raw mut owner,
        )
    };
    if ok == 0 || owner.is_null() {
        return None;
    }
    let mut buf = vec![0_u16; 32_768];
    // SAFETY: `owner` is a valid `HMODULE` and `buf` holds `32_768` writable `u16` elements.
    let len = unsafe {
        let cap = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        GetModuleFileNameW(owner, buf.as_mut_ptr(), cap)
    } as usize;
    if len == 0 || len >= buf.len() {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
}

/// Resolves the directory containing the currently executing module (`vnotch_rust.dll` / test binary).
pub(crate) fn current_module_dir() -> Option<PathBuf> {
    current_module_path()
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
}

/// Validates that `path` is a local, absolute, non-UNC, non-traversal path with no blocked reparse ancestors.
pub(crate) fn validate_non_reparse_local_path(path: &Path) -> Result<&str, VnCoreError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(runtime_missing(
            "runtime path must be absolute without traversal",
        ));
    }
    let Some(raw) = path.to_str() else {
        return Err(runtime_missing("runtime path must be valid UTF-8"));
    };
    if raw.contains('\0') || local_path_is_unc(raw) || !is_fully_qualified_windows_path(raw) {
        return Err(runtime_missing("runtime path must be a local Windows path"));
    }
    if has_blocked_reparse_point(path, &Win32ReparseInspector)
        .map_err(|_| runtime_missing("failed inspecting runtime path reparse points"))?
    {
        return Err(runtime_missing("runtime path contains a reparse point"));
    }
    Ok(raw)
}

fn normalize_win_key(path: &Path) -> Option<String> {
    let mut s = path.to_str()?.trim().replace('/', r"\");
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    Some(s)
}

fn is_same_or_descendant_str(path: &str, root: &str) -> bool {
    if path.eq_ignore_ascii_case(root) {
        return true;
    }
    let pb = path.as_bytes();
    let rb = root.as_bytes();
    pb.len() > rb.len()
        && pb[..rb.len()].eq_ignore_ascii_case(rb)
        && (root.ends_with('\\') || pb[rb.len()] == b'\\')
}

fn is_under_root(path: &Path, root: &Path) -> bool {
    if let (Some(p), Some(r)) = (normalize_win_key(path), normalize_win_key(root))
        && is_same_or_descendant_str(&p, &r)
    {
        return true;
    }
    if let (Ok(cp), Ok(cr)) = (std::fs::canonicalize(path), std::fs::canonicalize(root))
        && let (Some(p), Some(r)) = (normalize_win_key(&cp), normalize_win_key(&cr))
    {
        return is_same_or_descendant_str(&p, &r);
    }
    false
}

/// Validates that `dir` is a local, non-reparse directory residing under `current_module_dir()`,
/// `%LOCALAPPDATA%`, or (when `allow_temp_when_unsigned` and this binary is unsigned) `std::env::temp_dir()`.
pub(crate) fn validate_allowed_runtime_dir(
    dir: &Path,
    allow_temp_when_unsigned: bool,
) -> Result<(), VnCoreError> {
    let _ = validate_non_reparse_local_path(dir)?;
    let mut allowed_roots = Vec::with_capacity(3);
    if let Some(mod_dir) = current_module_dir() {
        allowed_roots.push(mod_dir);
    }
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        let p = PathBuf::from(local_app_data);
        if p.is_absolute() && p.to_str().is_some_and(|s| !local_path_is_unc(s)) {
            allowed_roots.push(p);
        }
    }
    if allow_temp_when_unsigned && self_authenticode_details().is_none() {
        allowed_roots.push(std::env::temp_dir());
    }
    if allowed_roots.iter().any(|root| is_under_root(dir, root)) {
        Ok(())
    } else {
        Err(VnCoreError::Unauthorized(
            "runtime directory outside allowed roots",
        ))
    }
}

/// Opens a DLL with `FILE_SHARE_READ` + `FILE_FLAG_OPEN_REPARSE_POINT` after ancestor inspection,
/// verifying via `GetFileInformationByHandle` that the opened file itself is not a reparse point or directory.
pub(crate) fn open_locked_non_reparse_dll(path: &Path) -> Result<File, VnCoreError> {
    let _ = validate_non_reparse_local_path(path)?;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| runtime_missing("failed opening runtime DLL"))?;
    // SAFETY: `BY_HANDLE_FILE_INFORMATION` is a plain Win32 POD struct filled by `GetFileInformationByHandle`.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let handle: HANDLE = file.as_raw_handle().cast();
    // SAFETY: `handle` is an open Win32 file handle owned by `file`.
    if unsafe { GetFileInformationByHandle(handle, &raw mut info) } == 0 {
        return Err(runtime_missing("GetFileInformationByHandle failed"));
    }
    if (info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)) != 0 {
        return Err(runtime_missing(
            "runtime DLL is a reparse point or directory",
        ));
    }
    Ok(file)
}

/// Streams SHA-256 over an already-locked `file` and verifies it matches `expected_hex`.
pub(crate) fn verify_locked_dll_sha256(
    file: &mut File,
    expected_hex: &str,
) -> Result<(), VnCoreError> {
    file.seek(SeekFrom::Start(0))
        .map_err(|_| runtime_missing("failed seeking runtime DLL"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0_u8; 65_536].into_boxed_slice();
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|_| runtime_missing("failed reading runtime DLL"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest: [u8; 32] = hasher.finalize().into();
    verify_sha256_digest(&digest, expected_hex)
}

/// Returns valid Authenticode details for `current_module_path()` when this binary is signed and chain-valid.
pub(crate) fn self_authenticode_details() -> Option<AuthenticodeDetails> {
    let self_path = current_module_path()?;
    let self_str = self_path.to_str()?;
    let details = Win32AuthenticodeVerifier.inspect_signature(self_str).ok()?;
    (details.is_valid_signature && details.is_chain_valid).then_some(details)
}

/// Verifies `dll_path` matches the Authenticode signer thumbprint and publisher of `current_module_path()`
/// whenever `vnotch_rust.dll` itself carries a valid Authenticode signature.
pub(crate) fn verify_first_party_dll_matches_self_signature(
    dll_path: &Path,
) -> Result<(), VnCoreError> {
    let Some(self_sig) = self_authenticode_details() else {
        return Ok(());
    };
    let dll_str = dll_path
        .to_str()
        .ok_or_else(|| runtime_missing("runtime path must be valid UTF-8"))?;
    let dll_sig = Win32AuthenticodeVerifier
        .inspect_signature(dll_str)
        .map_err(|_| runtime_missing("failed inspecting runtime Authenticode signature"))?;
    let thumb_match = !self_sig.thumbprint.trim().is_empty()
        && dll_sig
            .thumbprint
            .trim()
            .eq_ignore_ascii_case(self_sig.thumbprint.trim());
    let pub_match = !self_sig.publisher.trim().is_empty()
        && dll_sig
            .publisher
            .trim()
            .eq_ignore_ascii_case(self_sig.publisher.trim());
    if !(dll_sig.is_valid_signature && dll_sig.is_chain_valid && thumb_match && pub_match) {
        return Err(VnCoreError::Unauthorized(
            "first-party runtime Authenticode signature mismatch",
        ));
    }
    Ok(())
}

/// RAII wrapper around a dynamically loaded `HMODULE`.
pub(crate) struct OwnedModule(pub(crate) HMODULE);

// SAFETY: `HMODULE` is process-global and thread-safe; `FreeLibrary` is synchronized by OS loader.
unsafe impl Send for OwnedModule {}
// SAFETY: Shared read-only proc addresses inside a loaded DLL are safe across threads.
unsafe impl Sync for OwnedModule {}

impl Drop for OwnedModule {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was returned by `LoadLibraryExW` and is owned exclusively by this wrapper.
            unsafe {
                let _ = FreeLibrary(self.0);
            }
        }
    }
}

/// Loads a DLL with restricted `LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32`.
pub(crate) fn load_library_restricted(path_wide_null: &[u16]) -> Result<OwnedModule, VnCoreError> {
    if path_wide_null.is_empty() || *path_wide_null.last().unwrap_or(&1) != 0 {
        return Err(runtime_missing("invalid runtime path"));
    }
    // SAFETY: `path_wide_null` is null-terminated; flags restrict search to the DLL directory and System32.
    let module = unsafe {
        LoadLibraryExW(
            path_wide_null.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if module.is_null() {
        return Err(runtime_missing("LoadLibraryExW failed"));
    }
    Ok(OwnedModule(module))
}

/// Resolves an exported symbol address from `module` via `GetProcAddress`.
///
/// # Safety
/// Caller must ensure `F` matches the exact C ABI signature of `symbol`.
pub(crate) unsafe fn resolve_proc<F: Copy>(
    module: HMODULE,
    symbol: &CStr,
) -> Result<F, VnCoreError> {
    if module.is_null() || std::mem::size_of::<F>() != std::mem::size_of::<usize>() {
        return Err(runtime_missing("invalid symbol lookup"));
    }
    // SAFETY: `module` is a loaded HMODULE and `symbol` is a null-terminated ASCII CStr.
    let proc = unsafe { GetProcAddress(module, symbol.as_ptr().cast::<u8>()) };
    let Some(func) = proc else {
        return Err(runtime_missing(format!(
            "missing export {}",
            symbol.to_string_lossy()
        )));
    };
    // SAFETY: Caller guarantees `F` matches the C function pointer layout (`size_of::<F>() == size_of::<usize>()`).
    Ok(unsafe { std::mem::transmute_copy::<_, F>(&func) })
}

/// Resolves an optional exported symbol address from `module`, returning `None` if absent.
///
/// # Safety
/// Caller must ensure `F` matches the exact C ABI signature of `symbol`.
pub(crate) unsafe fn resolve_proc_opt<F: Copy>(module: HMODULE, symbol: &CStr) -> Option<F> {
    // SAFETY: Forwarded to `resolve_proc` with identical caller safety preconditions.
    unsafe { resolve_proc(module, symbol) }.ok()
}
