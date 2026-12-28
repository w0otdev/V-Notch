//! Detached cleanup runs the same verified native deletion code as the standalone uninstaller.
use crate::sys::fs::Win32ReparseInspector;
use crate::sys::setup_fs::{
    ELEVATED_DIR_SDDL, Win32AtomicVerifyDeleter, create_dir_with_sddl, get_known_folder_path,
    is_network_drive, is_running_as_administrator,
};
use crate::sys::setup_shell::{spawn_self_delete_cmd, wait_for_process_exit};
use base64::Engine as _;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use vnotch_core::VnCoreError;
use vnotch_core::seam::FileReparseInspector;
use vnotch_core::security::paths::{
    is_directory_attr, is_reparse_point_attr, validate_delete_path,
};
use vnotch_core::setup::cleanup::{plan_install_cleanup, remove_installed_app_files};
use vnotch_core::setup::random_token_hex_128;
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
use windows_sys::Win32::UI::Shell::FOLDERID_Windows;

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

const CLEANUP_WORKER_FLAG: &str = "--cleanup-worker";
const CLEANUP_WORKER_EXE_ENV: &str = "VNOTCH_CLEANUP_EXE";
const CLEANUP_WORKER_EXE_NAME: &str = "vnotch-cleanup-worker.exe";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkerPlan {
    pub file_name: String,
    pub arguments: Vec<String>,
    pub working_directory: String,
    pub environment: BTreeMap<String, String>,
}

fn resolve_elevated_windows_temp() -> PathBuf {
    let windows = get_known_folder_path(&FOLDERID_Windows)
        .filter(|p| !p.trim().is_empty())
        .or_else(|| std::env::var("SystemRoot").ok())
        .unwrap_or_else(|| r"C:\Windows".to_owned());
    Path::new(&windows).join("Temp")
}

fn resolve_non_admin_temp_root() -> PathBuf {
    std::env::temp_dir().join("V-Notch")
}

pub(crate) fn prepare(directory: &str, owner: u32) -> Result<WorkerPlan, VnCoreError> {
    let (plan, _pin) = prepare_pinned(directory, owner)?;
    Ok(plan)
}

fn create_elevated_staging_folder(pid: u32, tok: &str) -> Result<PathBuf, VnCoreError> {
    let win_temp = resolve_elevated_windows_temp();
    validate_delete_path(&win_temp, &[], &Win32ReparseInspector)?;
    let Some(meta) = Win32ReparseInspector.inspect_entry(&win_temp)? else {
        return Err(VnCoreError::Failure(
            "Windows Temp directory does not exist.".to_owned(),
        ));
    };
    if is_reparse_point_attr(meta.attributes) || !is_directory_attr(meta.attributes) {
        return Err(VnCoreError::Failure(
            "Cleanup staging base cannot be a reparse point.".to_owned(),
        ));
    }
    let temp = win_temp.join(format!("V-Notch-{pid}-{tok}"));
    validate_delete_path(&temp, &[], &Win32ReparseInspector)?;
    create_dir_with_sddl(&temp, Some(ELEVATED_DIR_SDDL), false)?;
    Ok(temp)
}

fn create_staging_folder(directory: &str) -> Result<PathBuf, VnCoreError> {
    plan_install_cleanup(
        Path::new(directory),
        None,
        &Win32ReparseInspector,
        &is_network_drive,
    )?;
    let tok = random_token_hex_128()?;
    let pid = std::process::id();
    if is_running_as_administrator() {
        return create_elevated_staging_folder(pid, &tok);
    }
    let root = resolve_non_admin_temp_root();
    validate_delete_path(&root, &[], &Win32ReparseInspector)?;
    create_dir_with_sddl(&root, None, true)?;
    if let Some(meta) = Win32ReparseInspector.inspect_entry(&root)?
        && is_reparse_point_attr(meta.attributes)
    {
        return Err(VnCoreError::Failure(
            "Cleanup staging root cannot be a reparse point.".to_owned(),
        ));
    }
    let temp = root.join(format!("cleanup-{pid}-{tok}"));
    validate_delete_path(&temp, &[], &Win32ReparseInspector)?;
    create_dir_with_sddl(&temp, None, false)?;
    Ok(temp)
}

fn prepare_dll_pinned(
    directory: &str,
    owner: u32,
    source: &Path,
) -> Result<(WorkerPlan, File), VnCoreError> {
    let temp = create_staging_folder(directory)?;
    let library = temp.join("vnotch_rust.dll");
    let pin = match copy_worker(source, &library) {
        Ok(pin) => pin,
        Err(error) => {
            discard_worker(&library);
            return Err(error);
        }
    };
    Ok((build_plan(directory, owner, &library), pin))
}

fn prepare_exe_pinned(directory: &str, owner: u32) -> Result<(WorkerPlan, File), VnCoreError> {
    let source = std::env::current_exe().map_err(|error| io_error(&error))?;
    let temp = create_staging_folder(directory)?;
    let worker = temp.join(CLEANUP_WORKER_EXE_NAME);
    let pin = match copy_worker(&source, &worker) {
        Ok(pin) => pin,
        Err(error) => {
            discard_worker(&worker);
            return Err(error);
        }
    };
    Ok((build_exe_plan(directory, owner, &worker), pin))
}

fn prepare_pinned(directory: &str, owner: u32) -> Result<(WorkerPlan, File), VnCoreError> {
    if owner == 0 {
        return Err(VnCoreError::InvalidArg("owner process id"));
    }
    let source = crate::ml::current_module_dir()
        .ok_or(VnCoreError::InvalidArg("module path"))?
        .join("vnotch_rust.dll");
    if source.is_file() {
        prepare_dll_pinned(directory, owner, &source)
    } else {
        prepare_exe_pinned(directory, owner)
    }
}

fn build_exe_plan(directory: &str, owner: u32, worker_exe: &Path) -> WorkerPlan {
    WorkerPlan {
        file_name: worker_exe.to_string_lossy().into_owned(),
        arguments: vec![CLEANUP_WORKER_FLAG.to_owned()],
        working_directory: system_directory(),
        environment: BTreeMap::from([
            ("VNOTCH_CLEANUP_DIRECTORY".to_owned(), directory.to_owned()),
            ("VNOTCH_CLEANUP_OWNER".to_owned(), owner.to_string()),
            (
                CLEANUP_WORKER_EXE_ENV.to_owned(),
                worker_exe.to_string_lossy().into_owned(),
            ),
        ]),
    }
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
        if let Some(target) = plan
            .environment
            .get("VNOTCH_CLEANUP_LIBRARY")
            .or_else(|| plan.environment.get(CLEANUP_WORKER_EXE_ENV))
        {
            discard_worker(Path::new(target));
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

pub(crate) fn run_exe_worker() -> Result<(), VnCoreError> {
    let directory = std::env::var("VNOTCH_CLEANUP_DIRECTORY")
        .map_err(|_| VnCoreError::InvalidArg("cleanup directory"))?;
    let owner = std::env::var("VNOTCH_CLEANUP_OWNER")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|&pid| pid > 0)
        .ok_or(VnCoreError::InvalidArg("owner process id"))?;
    let expected = std::env::var_os(CLEANUP_WORKER_EXE_ENV)
        .map(PathBuf::from)
        .ok_or(VnCoreError::InvalidArg("cleanup worker executable"))?;
    let exe = std::env::current_exe().map_err(|error| io_error(&error))?;
    let folder = validate_detached_exe(&exe, &expected)?;
    let result = cleanup_after_exit(&directory, owner);
    let _ = spawn_self_delete_cmd(&exe, &folder);
    result
}

fn validate_detached_exe(exe: &Path, expected: &Path) -> Result<PathBuf, VnCoreError> {
    let folder = exe
        .parent()
        .ok_or(VnCoreError::InvalidArg("cleanup worker folder"))?
        .to_path_buf();
    let (expected_parent, expected_prefix) = if is_running_as_administrator() {
        (resolve_elevated_windows_temp(), "V-Notch-")
    } else {
        (resolve_non_admin_temp_root(), "cleanup-")
    };
    if folder.parent() != Some(expected_parent.as_path())
        || !folder
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with(expected_prefix))
        || exe != expected
        || exe != folder.join(CLEANUP_WORKER_EXE_NAME)
    {
        return Err(VnCoreError::InvalidArg(
            "cleanup must run from a detached executable",
        ));
    }
    validate_delete_path(&folder, &[], &Win32ReparseInspector)?;
    Ok(folder)
}

fn detached_folder() -> Result<PathBuf, VnCoreError> {
    let folder = crate::ml::current_module_dir().ok_or(VnCoreError::InvalidArg("module path"))?;
    let expected = std::env::var_os("VNOTCH_CLEANUP_LIBRARY").map(PathBuf::from);
    let (expected_parent, expected_prefix) = if is_running_as_administrator() {
        (resolve_elevated_windows_temp(), "V-Notch-")
    } else {
        (resolve_non_admin_temp_root(), "cleanup-")
    };
    if folder.parent() != Some(expected_parent.as_path())
        || !folder
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with(expected_prefix))
        || expected.as_deref() != Some(folder.join("vnotch_rust.dll").as_path())
    {
        return Err(VnCoreError::InvalidArg(
            "cleanup must run from a detached module",
        ));
    }
    validate_delete_path(&folder, &[], &Win32ReparseInspector)?;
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
    fn exe_fallback_plan_sets_worker_flag_and_rejects_untrusted_location() {
        let fake_worker = Path::new(r"C:\Temp\cleanup-1-abc\vnotch-cleanup-worker.exe");
        let plan = build_exe_plan(r"C:\Apps\V-Notch", 4242, fake_worker);
        assert_eq!(plan.file_name, fake_worker.to_string_lossy());
        assert_eq!(plan.arguments, vec![CLEANUP_WORKER_FLAG]);
        assert_eq!(
            plan.environment
                .get("VNOTCH_CLEANUP_DIRECTORY")
                .map(String::as_str),
            Some(r"C:\Apps\V-Notch")
        );
        assert_eq!(
            plan.environment
                .get("VNOTCH_CLEANUP_OWNER")
                .map(String::as_str),
            Some("4242")
        );
        assert_eq!(
            plan.environment
                .get(CLEANUP_WORKER_EXE_ENV)
                .map(String::as_str),
            Some(r"C:\Temp\cleanup-1-abc\vnotch-cleanup-worker.exe")
        );
        assert!(validate_detached_exe(fake_worker, fake_worker).is_err());
    }

    #[test]
    fn worker_temp_root_targets_windows_temp_when_elevated() {
        let elevated_base = resolve_elevated_windows_temp();
        assert_eq!(
            elevated_base.file_name().and_then(|n| n.to_str()),
            Some("Temp")
        );
        let non_admin_root = resolve_non_admin_temp_root();
        assert_eq!(
            non_admin_root.file_name().and_then(|n| n.to_str()),
            Some("V-Notch")
        );
    }
}
