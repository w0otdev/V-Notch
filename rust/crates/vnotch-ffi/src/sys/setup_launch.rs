//! Validated setup launch plans and update staging paths.
use crate::sys::fs::Win32ReparseInspector;
use crate::sys::setup_fs::{is_network_drive, to_wide_null};
use serde::Serialize;
use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use vnotch_core::VnCoreError;
use vnotch_core::setup::{APP_EXE_NAME, UNINSTALLER_EXE_NAME};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LaunchPlan {
    file_name: String,
    arguments: Vec<String>,
    working_directory: String,
}

pub(crate) fn plan(exe: &str, directory: &str, mode: &str) -> Result<LaunchPlan, VnCoreError> {
    if exe.contains(['\0', '"']) || directory.contains('\0') {
        return Err(VnCoreError::InvalidArg("launch path"));
    }
    let arguments = match mode {
        "update" => vec!["--update".to_owned()],
        "app" | "uninstall" => vec![],
        "uninstallSilent" => vec!["/S".to_owned()],
        _ => return Err(VnCoreError::InvalidArg("launch mode")),
    };
    Ok(LaunchPlan {
        file_name: exe.to_owned(),
        arguments,
        working_directory: directory.to_owned(),
    })
}

pub(crate) fn launch(exe: &str, directory: &str, mode: &str) -> Result<bool, VnCoreError> {
    let plan = plan(exe, directory, mode)?;
    if !Path::new(&plan.file_name).is_file() {
        return Ok(false);
    }
    std::process::Command::new(&plan.file_name)
        .args(&plan.arguments)
        .current_dir(&plan.working_directory)
        .creation_flags(0x0800_0000)
        .spawn()
        .map_err(|e| VnCoreError::Failure(e.to_string()))?;
    Ok(true)
}

pub(crate) fn launch_installed(directory: &str, mode: &str) -> Result<bool, VnCoreError> {
    let directory = vnotch_core::setup::paths::validate_directory(
        directory,
        &Win32ReparseInspector,
        &is_network_drive,
    )?;
    let name = if mode == "app" {
        APP_EXE_NAME
    } else {
        UNINSTALLER_EXE_NAME
    };
    launch(
        &Path::new(&directory).join(name).to_string_lossy(),
        &directory,
        mode,
    )
}

struct TokenGuard(HANDLE);

impl Drop for TokenGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is an open process token handle owned by this guard.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct LocalAllocGuard(*mut c_void);

impl Drop for LocalAllocGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was allocated by `ConvertSidToStringSidW` or `ConvertStringSecurityDescriptorToSecurityDescriptorW`.
            unsafe {
                let _ = LocalFree(self.0);
            }
        }
    }
}

fn query_token_user_buf(token: HANDLE) -> Result<Vec<u64>, VnCoreError> {
    let mut needed = 0u32;
    // SAFETY: Queries required buffer length for `TokenUser`.
    let _ = unsafe { GetTokenInformation(token, TokenUser, null_mut(), 0, &raw mut needed) };
    if needed == 0 {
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

fn current_user_sid_string() -> Result<String, VnCoreError> {
    let mut token: HANDLE = null_mut();
    // SAFETY: `GetCurrentProcess()` returns a pseudo-handle; `token` receives the opened token handle.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
        return Err(VnCoreError::Failure("OpenProcessToken failed".to_owned()));
    }
    let _token_guard = TokenGuard(token);
    let buf = query_token_user_buf(token)?;
    // SAFETY: `GetTokenInformation(TokenUser)` initializes `TOKEN_USER` at buffer start.
    let token_user = unsafe { &*buf.as_ptr().cast::<TOKEN_USER>() };
    let mut sid_ptr: *mut u16 = null_mut();
    // SAFETY: `token_user.User.Sid` is valid inside `buf`; `sid_ptr` receives `LocalAlloc` string.
    if unsafe { ConvertSidToStringSidW(token_user.User.Sid, &raw mut sid_ptr) } == 0
        || sid_ptr.is_null()
    {
        return Err(VnCoreError::Failure(
            "ConvertSidToStringSidW failed".to_owned(),
        ));
    }
    let _sid_guard = LocalAllocGuard(sid_ptr.cast::<c_void>());
    let mut len = 0usize;
    // SAFETY: `ConvertSidToStringSidW` returns a NUL-terminated UTF-16 string.
    unsafe {
        while *sid_ptr.add(len) != 0 {
            len += 1;
        }
        Ok(String::from_utf16_lossy(std::slice::from_raw_parts(
            sid_ptr, len,
        )))
    }
}

fn build_sddl_descriptor(sddl: &str) -> Result<LocalAllocGuard, VnCoreError> {
    let sddl_w = to_wide_null(sddl)?;
    let mut sd: *mut c_void = null_mut();
    // SAFETY: `sddl_w` is NUL-terminated UTF-16 and `sd` receives a `LocalAlloc` security descriptor.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl_w.as_ptr(),
            SDDL_REVISION_1,
            &raw mut sd,
            null_mut(),
        )
    } == 0
        || sd.is_null()
    {
        return Err(VnCoreError::Failure(
            "ConvertStringSecurityDescriptorToSecurityDescriptorW failed".to_owned(),
        ));
    }
    Ok(LocalAllocGuard(sd))
}

fn create_owner_system_dir(path: &Path) -> Result<(), VnCoreError> {
    let sid = current_user_sid_string()?;
    let sd_guard = build_sddl_descriptor(&format!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;{sid})"))?;
    let path_w = to_wide_null(&path.to_string_lossy())?;
    let sa = SECURITY_ATTRIBUTES {
        nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(24),
        lpSecurityDescriptor: sd_guard.0,
        bInheritHandle: 0,
    };
    // SAFETY: `path_w` is NUL-terminated UTF-16 and `sa` points to a valid `SECURITY_ATTRIBUTES`.
    if unsafe { CreateDirectoryW(path_w.as_ptr(), &raw const sa) } == 0 {
        // SAFETY: Reads thread-local error immediately after `CreateDirectoryW`.
        let err = unsafe { GetLastError() };
        return Err(VnCoreError::Failure(format!(
            "CreateDirectoryW failed for staging directory (win32={err})"
        )));
    }
    Ok(())
}

fn csprng_hex_16() -> Result<String, VnCoreError> {
    let mut raw = [0u8; 16];
    // SAFETY: `raw` is a 16-byte stack buffer populated by the system preferred RNG.
    let status = unsafe {
        BCryptGenRandom(
            null_mut(),
            raw.as_mut_ptr(),
            16,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return Err(VnCoreError::Failure(
            "BCryptGenRandom failed for staging directory".to_owned(),
        ));
    }
    let mut out = String::with_capacity(32);
    for b in raw {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    Ok(out)
}

fn resolve_staging_parent() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA")
        && !local.to_string_lossy().trim().is_empty()
    {
        return PathBuf::from(local)
            .join("V-Notch")
            .join("Updates")
            .join("Staging");
    }
    std::env::temp_dir().join("V-Notch")
}

pub(crate) fn staging(name: &str) -> Result<serde_json::Value, VnCoreError> {
    if name.is_empty()
        || name.contains("..")
        || name.chars().any(|c| c < ' ' || r#"<>:"/\|?*"#.contains(c))
    {
        return Err(VnCoreError::InvalidArg("Invalid installer file name"));
    }
    let parent = resolve_staging_parent();
    vnotch_core::security::paths::validate_delete_path(&parent, &[], &Win32ReparseInspector)?;
    std::fs::create_dir_all(&parent).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    vnotch_core::security::paths::validate_delete_path(&parent, &[], &Win32ReparseInspector)?;
    let rand_hex = csprng_hex_16()?;
    let directory = parent.join(format!("{}-{rand_hex}", std::process::id()));
    vnotch_core::security::paths::validate_delete_path(&directory, &[], &Win32ReparseInspector)?;
    create_owner_system_dir(&directory)?;
    Ok(serde_json::json!({"directory": directory, "path": directory.join(name)}))
}
