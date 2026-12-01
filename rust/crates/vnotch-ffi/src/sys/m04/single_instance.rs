//! Win32 SID-scoped single-instance named mutex guard shared by M04 and M14.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};

use vnotch_core::VnCoreError;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_INSUFFICIENT_BUFFER, GetLastError, HANDLE, LocalFree,
    SetLastError, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, OpenProcessToken, ReleaseMutex, WaitForSingleObject,
};

use crate::sys::m03::to_wide_null;

struct TokenHandleGuard(HANDLE);

impl Drop for TokenHandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is an open token handle owned exclusively by this guard.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

struct LocalSidStrGuard(*mut u16);

impl Drop for LocalSidStrGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was allocated by `ConvertSidToStringSidW` and must be freed via `LocalFree`.
            unsafe {
                let _ = LocalFree(self.0.cast::<c_void>());
            }
        }
    }
}

fn query_token_user_buf(token: HANDLE) -> Result<Vec<u64>, VnCoreError> {
    let mut needed = 0u32;
    // SAFETY: Queries required buffer byte length for `TokenUser`.
    let _ = unsafe { GetTokenInformation(token, TokenUser, null_mut(), 0, &raw mut needed) };
    // SAFETY: `GetLastError` reads thread-local Win32 error state.
    if unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER || needed == 0 {
        return Err(VnCoreError::Failure(
            "GetTokenInformation size probe failed".to_owned(),
        ));
    }
    let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
    // SAFETY: `buf` is 8-byte aligned and at least `needed` bytes long.
    if unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr().cast::<c_void>(),
            needed,
            &raw mut needed,
        )
    } == 0
    {
        return Err(VnCoreError::Failure(
            "GetTokenInformation(TokenUser) failed".to_owned(),
        ));
    }
    Ok(buf)
}

/// Resolves the current user's SID-scoped single-instance mutex name (`Local\VNotch_SingleInstance_<SID>`).
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if process token or SID conversion fails.
pub fn current_user_single_instance_mutex_name() -> Result<String, VnCoreError> {
    let mut token: HANDLE = null_mut();
    // SAFETY: `GetCurrentProcess()` returns a pseudo-handle; `token` receives the opened process token.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
        return Err(VnCoreError::Failure("OpenProcessToken failed".to_owned()));
    }
    let _token_guard = TokenHandleGuard(token);
    let buf = query_token_user_buf(token)?;
    // SAFETY: `GetTokenInformation(TokenUser)` initializes `TOKEN_USER` at buffer start.
    let token_user = unsafe { &*buf.as_ptr().cast::<TOKEN_USER>() };
    let mut sid_ptr: *mut u16 = null_mut();
    // SAFETY: `token_user.User.Sid` is valid within `buf`; `sid_ptr` receives `LocalAlloc` string.
    if unsafe { ConvertSidToStringSidW(token_user.User.Sid, &raw mut sid_ptr) } == 0
        || sid_ptr.is_null()
    {
        return Err(VnCoreError::Failure(
            "ConvertSidToStringSidW failed".to_owned(),
        ));
    }
    let _sid_guard = LocalSidStrGuard(sid_ptr);
    let mut len = 0usize;
    // SAFETY: `ConvertSidToStringSidW` guarantees a NUL-terminated UTF-16 string at `sid_ptr`.
    unsafe {
        while *sid_ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(sid_ptr, len);
        Ok(format!(
            "Local\\VNotch_SingleInstance_{}",
            String::from_utf16_lossy(slice)
        ))
    }
}

/// Owned Win32 named mutex handle for single-instance enforcement.
pub struct SingleInstanceMutex {
    handle: isize,
    owns_mutex: AtomicBool,
}

impl Drop for SingleInstanceMutex {
    fn drop(&mut self) {
        if self.handle != 0 {
            if self.owns_mutex.swap(false, Ordering::AcqRel) {
                // SAFETY: `self.handle` is a live kernel mutex owned by this guard.
                unsafe {
                    let _ = ReleaseMutex(self.handle as HANDLE);
                }
            }
            // SAFETY: `self.handle` is an owned Win32 handle.
            unsafe {
                CloseHandle(self.handle as HANDLE);
            }
            self.handle = 0;
        }
    }
}

impl SingleInstanceMutex {
    /// Creates or opens `mutex_name` (or default SID-scoped name when `None`/empty) and optionally waits up to `wait_for_restart_ms`.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] on embedded NUL or [`VnCoreError::Failure`] if `CreateMutexW` fails.
    pub fn acquire(
        mutex_name: Option<&str>,
        wait_for_restart_ms: u32,
    ) -> Result<(Self, bool), VnCoreError> {
        let resolved_name = match mutex_name {
            Some(s) if !s.is_empty() => s.to_owned(),
            _ => current_user_single_instance_mutex_name()?,
        };
        let wide = to_wide_null(&resolved_name)?;
        // SAFETY: Clears thread-local error before `CreateMutexW` with NUL-terminated `wide`.
        let (handle, created_new) = unsafe {
            SetLastError(0);
            let h = CreateMutexW(null(), 1, wide.as_ptr());
            let err = GetLastError();
            (h, err != ERROR_ALREADY_EXISTS)
        };
        if handle.is_null() {
            return Err(VnCoreError::Failure("CreateMutexW failed".to_owned()));
        }
        let guard = Self {
            handle: handle as isize,
            owns_mutex: AtomicBool::new(created_new),
        };
        if !created_new && wait_for_restart_ms > 0 {
            let _ = guard.wait(wait_for_restart_ms)?;
        }
        let is_owner = guard.owns_mutex.load(Ordering::Acquire);
        Ok((guard, is_owner))
    }

    /// Waits up to `timeout_ms` to acquire ownership of the mutex (handling abandoned mutexes).
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if `WaitForSingleObject` fails.
    pub fn wait(&self, timeout_ms: u32) -> Result<bool, VnCoreError> {
        if self.owns_mutex.load(Ordering::Acquire) {
            return Ok(true);
        }
        // SAFETY: `self.handle` is an open Win32 mutex handle.
        let rc = unsafe { WaitForSingleObject(self.handle as HANDLE, timeout_ms) };
        match rc {
            WAIT_OBJECT_0 | WAIT_ABANDONED => {
                self.owns_mutex.store(true, Ordering::Release);
                Ok(true)
            }
            WAIT_TIMEOUT => Ok(false),
            _ => Err(VnCoreError::Failure(
                "WaitForSingleObject failed on single-instance mutex".to_owned(),
            )),
        }
    }
}
