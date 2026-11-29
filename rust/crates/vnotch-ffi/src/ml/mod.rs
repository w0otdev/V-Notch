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
use std::path::PathBuf;

use vnotch_core::{TranslationError, VnCoreError};
use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleFileNameW, GetModuleHandleExW, GetProcAddress, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LoadLibraryExW,
};

pub(crate) fn runtime_missing(detail: impl Into<String>) -> VnCoreError {
    VnCoreError::Translation(TranslationError::RuntimeMissing(detail.into()))
}

/// Converts a UTF-8 string into a null-terminated UTF-16 buffer for Win32 APIs.
#[must_use]
pub(crate) fn to_wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Resolves the directory containing the currently executing module (`vnotch_rust.dll` / test binary).
pub(crate) fn current_module_dir() -> Option<PathBuf> {
    let mut owner: HMODULE = std::ptr::null_mut();
    let addr = (current_module_dir as *const ()).cast::<u16>();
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
    let path_str = String::from_utf16_lossy(&buf[..len]);
    PathBuf::from(path_str).parent().map(PathBuf::from)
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

/// Loads a DLL with restricted `LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS`.
pub(crate) fn load_library_restricted(path_wide_null: &[u16]) -> Result<OwnedModule, VnCoreError> {
    if path_wide_null.is_empty() || *path_wide_null.last().unwrap_or(&1) != 0 {
        return Err(runtime_missing("invalid runtime path"));
    }
    // SAFETY: `path_wide_null` is null-terminated; flags restrict search to the DLL directory and System32.
    let module = unsafe {
        LoadLibraryExW(
            path_wide_null.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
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
