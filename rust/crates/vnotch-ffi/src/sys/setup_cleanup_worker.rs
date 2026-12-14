//! Detached cleanup runs the same verified native deletion code as the standalone uninstaller.
use crate::sys::fs::Win32ReparseInspector;
use crate::sys::setup_fs::{
    Win32AtomicVerifyDeleter, get_known_folder_path, is_network_drive, is_running_as_administrator,
    to_wide_null,
};
use crate::sys::setup_shell::{spawn_self_delete_cmd, wait_for_process_exit};
use base64::Engine as _;
use serde::Serialize;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use vnotch_core::VnCoreError;
use vnotch_core::seam::FileReparseInspector;
use vnotch_core::security::paths::is_reparse_point_attr;
use vnotch_core::setup::cleanup::{plan_install_cleanup, remove_installed_app_files};
use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{CreateDirectoryW, FILE_SHARE_READ};
use windows_sys::Win32::UI::Shell::FOLDERID_Windows;

const ELEVATED_DIR_SDDL: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

// The subprocess only loads/calls/unloads Rust. Paths are environment data, never script text.
const BOOTSTRAP: &str = r#"
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class VNotchCleanupBridge {
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern IntPtr LoadLibraryExW(string path, IntPtr hFile, uint dwFlags);
    [DllImport("kernel32.dll", CharSet=CharSet.Ansi)] public static extern IntPtr GetProcAddress(IntPtr library, string name);
    [DllImport("kernel32.dll")] public static extern bool FreeLibrary(IntPtr library);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)] public delegate int Cleanup([MarshalAs(UnmanagedType.LPWStr)] string directory, uint length, uint owner);
    public static int Run(string library, string directory, uint owner) {
        const uint LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR = 0x00000100;
        const uint LOAD_LIBRARY_SEARCH_SYSTEM32 = 0x00000800;
        IntPtr handle = LoadLibraryExW(library, IntPtr.Zero, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
        if (handle == IntPtr.Zero) return 1;
        try {
            IntPtr proc = GetProcAddress(handle, "vn_setup_cleanup_detached");
            if (proc == IntPtr.Zero) return 1;
            return ((Cleanup)Marshal.GetDelegateForFunctionPointer(proc, typeof(Cleanup)))(directory, (uint)directory.Length, owner);
        } finally { FreeLibrary(handle); }
    }
}
'@
exit [VNotchCleanupBridge]::Run($env:VNOTCH_CLEANUP_LIBRARY, $env:VNOTCH_CLEANUP_DIRECTORY, [uint32]$env:VNOTCH_CLEANUP_OWNER)
"#;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkerPlan {
    pub file_name: String,
    pub arguments: Vec<String>,
    pub working_directory: String,
    pub environment: BTreeMap<String, String>,
}

struct OwnedSecurityDescriptor(*mut c_void);

impl Drop for OwnedSecurityDescriptor {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was allocated by `ConvertStringSecurityDescriptorToSecurityDescriptorW`.
            unsafe {
                let _ = LocalFree(self.0);
            }
        }
    }
}

fn build_sddl_security_descriptor(sddl: &str) -> Result<OwnedSecurityDescriptor, VnCoreError> {
    let sddl_w = to_wide_null(sddl)?;
    let mut raw: *mut c_void = std::ptr::null_mut();
    // SAFETY: `sddl_w` is NUL-terminated; `raw` receives the `LocalAlloc` descriptor.
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl_w.as_ptr(),
            SDDL_REVISION_1,
            &raw mut raw,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(VnCoreError::Failure(
            "Failed to build cleanup directory security descriptor".to_owned(),
        ));
    }
    Ok(OwnedSecurityDescriptor(raw))
}

fn create_dir_with_sddl(
    path: &Path,
    sddl: Option<&str>,
    allow_existing: bool,
) -> Result<(), VnCoreError> {
    let wide = to_wide_null(&path.to_string_lossy())?;
    let sd = sddl.map(build_sddl_security_descriptor).transpose()?;
    let sa = sd.as_ref().map(|d| SECURITY_ATTRIBUTES {
        nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(24),
        lpSecurityDescriptor: d.0,
        bInheritHandle: 0,
    });
    let sa_ptr = sa.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
    // SAFETY: `wide` is NUL-terminated UTF-16 and `sa_ptr` is valid when non-null.
    if unsafe { CreateDirectoryW(wide.as_ptr(), sa_ptr) } == 0 {
        // SAFETY: Reads thread-local Win32 error immediately after `CreateDirectoryW`.
        let code = unsafe { GetLastError() };
        if !(allow_existing && code == ERROR_ALREADY_EXISTS) {
            return Err(VnCoreError::Failure(format!(
                "CreateDirectoryW failed (win32={code})"
            )));
        }
    }
    Ok(())
}

fn resolve_worker_temp_root() -> PathBuf {
    let base = if is_running_as_administrator() {
        let windows = get_known_folder_path(&FOLDERID_Windows)
            .filter(|p| !p.trim().is_empty())
            .or_else(|| std::env::var("SystemRoot").ok())
            .unwrap_or_else(|| r"C:\Windows".to_owned());
        Path::new(&windows).join("Temp")
    } else {
        std::env::temp_dir()
    };
    base.join("V-Notch")
}

pub(crate) fn prepare(directory: &str, owner: u32) -> Result<WorkerPlan, VnCoreError> {
    let (plan, _pin) = prepare_pinned(directory, owner)?;
    Ok(plan)
}

fn create_staging_folder(directory: &str) -> Result<PathBuf, VnCoreError> {
    plan_install_cleanup(
        Path::new(directory),
        None,
        &Win32ReparseInspector,
        &is_network_drive,
    )?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = resolve_worker_temp_root();
    let sddl = is_running_as_administrator().then_some(ELEVATED_DIR_SDDL);
    create_dir_with_sddl(&root, sddl, true)?;
    if let Some(meta) = Win32ReparseInspector.inspect_entry(&root)?
        && is_reparse_point_attr(meta.attributes)
    {
        return Err(VnCoreError::Failure(
            "Cleanup staging root cannot be a reparse point.".to_owned(),
        ));
    }
    let temp = root.join(format!("cleanup-{}-{stamp}", std::process::id()));
    vnotch_core::security::paths::validate_delete_path(&temp, &[], &Win32ReparseInspector)?;
    create_dir_with_sddl(&temp, sddl, false)?;
    Ok(temp)
}

fn prepare_pinned(directory: &str, owner: u32) -> Result<(WorkerPlan, File), VnCoreError> {
    if owner == 0 {
        return Err(VnCoreError::InvalidArg("owner process id"));
    }
    let source = crate::ml::current_module_dir()
        .ok_or(VnCoreError::InvalidArg("module path"))?
        .join("vnotch_rust.dll");
    let temp = create_staging_folder(directory)?;
    let library = temp.join("vnotch_rust.dll");
    let pin = match copy_worker(&source, &library) {
        Ok(pin) => pin,
        Err(error) => {
            discard_worker(&library);
            return Err(error);
        }
    };
    Ok((build_plan(directory, owner, &library), pin))
}

fn build_plan(directory: &str, owner: u32, library: &Path) -> WorkerPlan {
    let system = system_directory();
    let encoded = base64::engine::general_purpose::STANDARD.encode(
        BOOTSTRAP
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    WorkerPlan {
        file_name: Path::new(&system)
            .join(r"WindowsPowerShell\v1.0\powershell.exe")
            .to_string_lossy()
            .into_owned(),
        arguments: vec![
            "-NoProfile".to_owned(),
            "-NonInteractive".to_owned(),
            "-EncodedCommand".to_owned(),
            encoded,
        ],
        working_directory: system,
        environment: BTreeMap::from([
            ("VNOTCH_CLEANUP_DIRECTORY".to_owned(), directory.to_owned()),
            ("VNOTCH_CLEANUP_OWNER".to_owned(), owner.to_string()),
            (
                "VNOTCH_CLEANUP_LIBRARY".to_owned(),
                library.to_string_lossy().into_owned(),
            ),
        ]),
    }
}

pub(crate) fn schedule(directory: &str, owner: u32) -> Result<(), VnCoreError> {
    let (plan, pin) = prepare_pinned(directory, owner)?;
    let launch = std::process::Command::new(&plan.file_name)
        .args(&plan.arguments)
        .envs(&plan.environment)
        .current_dir(&plan.working_directory)
        .creation_flags(0x0800_0008)
        .spawn();
    drop(pin);
    if let Err(error) = launch {
        if let Some(library) = plan.environment.get("VNOTCH_CLEANUP_LIBRARY") {
            discard_worker(Path::new(library));
        }
        return Err(io_error(&error));
    }
    Ok(())
}

pub(crate) fn run(directory: &str, owner: u32) -> Result<(), VnCoreError> {
    let folder = detached_folder()?;
    let result = cleanup_after_exit(directory, owner);
    {
        let _ = spawn_self_delete_cmd(&folder.join("vnotch_rust.dll"), &folder);
    }
    result
}

fn detached_folder() -> Result<PathBuf, VnCoreError> {
    let folder = crate::ml::current_module_dir().ok_or(VnCoreError::InvalidArg("module path"))?;
    let temp = resolve_worker_temp_root();
    let expected = std::env::var_os("VNOTCH_CLEANUP_LIBRARY").map(PathBuf::from);
    if folder.parent() != Some(temp.as_path())
        || !folder
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("cleanup-"))
        || expected.as_deref() != Some(folder.join("vnotch_rust.dll").as_path())
    {
        return Err(VnCoreError::InvalidArg(
            "cleanup must run from a detached module",
        ));
    }
    vnotch_core::security::paths::validate_delete_path(&folder, &[], &Win32ReparseInspector)?;
    Ok(folder)
}

fn cleanup_after_exit(directory: &str, owner: u32) -> Result<(), VnCoreError> {
    use vnotch_core::setup::{
        CLEANUP_RETRY_ATTEMPTS, CLEANUP_RETRY_DELAY_MS, CLEANUP_WORKER_WAIT_PARENT_MS,
    };
    if !wait_for_process_exit(owner, CLEANUP_WORKER_WAIT_PARENT_MS)? {
        return Err(VnCoreError::Failure(
            "Owner process still running".to_owned(),
        ));
    }
    let mut result = Ok(());
    for _ in 0..CLEANUP_RETRY_ATTEMPTS {
        result = remove_installed_app_files(
            Path::new(directory),
            &Win32ReparseInspector,
            &is_network_drive,
            &Win32AtomicVerifyDeleter,
        )
        .map(|_| ());
        if result.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(CLEANUP_RETRY_DELAY_MS));
    }
    result
}

fn system_directory() -> String {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = [0u16; 260];
    // SAFETY: buffer holds the advertised 260 UTF-16 code units; the API returns their initialized length.
    let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), 260) };
    if let Ok(length) = usize::try_from(length)
        && length > 0
        && length < buffer.len()
    {
        return String::from_utf16_lossy(&buffer[..length]);
    }
    std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned()) + r"\System32"
}

fn io_error(error: &std::io::Error) -> VnCoreError {
    VnCoreError::Failure(error.to_string())
}

fn copy_worker(source: &Path, target: &Path) -> Result<File, VnCoreError> {
    let mut input = File::open(source).map_err(|error| io_error(&error))?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(FILE_SHARE_READ)
        .open(target)
        .map_err(|error| io_error(&error))?;
    std::io::copy(&mut input, &mut output).map_err(|error| io_error(&error))?;
    output.sync_all().map_err(|error| io_error(&error))?;
    drop(output);
    // Hold shared-read handle across `Command::spawn()` so attacker cannot replace the DLL first.
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(target)
        .map_err(|error| io_error(&error))
}
fn discard_worker(library: &Path) {
    use vnotch_core::security::paths::{SafeDeleteMode, safe_delete_path};
    let _ = safe_delete_path(library, SafeDeleteMode::File, &[], &Win32ReparseInspector);
    if let Some(folder) = library.parent() {
        let _ = std::fs::remove_dir(folder);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_uses_load_library_ex_with_safe_search_flags() {
        assert!(BOOTSTRAP.contains("LoadLibraryExW"));
        assert!(BOOTSTRAP.contains("LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR"));
        assert!(BOOTSTRAP.contains("LOAD_LIBRARY_SEARCH_SYSTEM32"));
        assert!(!BOOTSTRAP.contains("LoadLibraryW("));
    }

    #[test]
    fn worker_temp_root_targets_windows_temp_when_elevated() {
        let root = resolve_worker_temp_root();
        assert_eq!(root.file_name().and_then(|n| n.to_str()), Some("V-Notch"));
        if is_running_as_administrator() {
            let parent_name = root
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str());
            assert_eq!(parent_name, Some("Temp"));
        }
    }
}
