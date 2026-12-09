//! Detached cleanup runs the same verified native deletion code as the standalone uninstaller.
use crate::sys::fs::Win32ReparseInspector;
use crate::sys::setup_fs::{Win32AtomicVerifyDeleter, is_network_drive};
use crate::sys::setup_shell::{spawn_self_delete_cmd, wait_for_process_exit};
use base64::Engine as _;
use serde::Serialize;
use std::collections::BTreeMap;
use std::os::windows::process::CommandExt;
use std::path::Path;
use vnotch_core::VnCoreError;
use vnotch_core::setup::cleanup::{plan_install_cleanup, remove_installed_app_files};

// The subprocess only loads/calls/unloads Rust. Paths are environment data, never script text.
const BOOTSTRAP: &str = r#"
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class VNotchCleanupBridge {
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern IntPtr LoadLibraryW(string path);
    [DllImport("kernel32.dll", CharSet=CharSet.Ansi)] public static extern IntPtr GetProcAddress(IntPtr library, string name);
    [DllImport("kernel32.dll")] public static extern bool FreeLibrary(IntPtr library);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)] public delegate int Cleanup([MarshalAs(UnmanagedType.LPWStr)] string directory, uint length, uint owner);
    public static int Run(string library, string directory, uint owner) {
        IntPtr handle = LoadLibraryW(library);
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

pub(crate) fn prepare(directory: &str, owner: u32) -> Result<WorkerPlan, VnCoreError> {
    if owner == 0 {
        return Err(VnCoreError::InvalidArg("owner process id"));
    }
    plan_install_cleanup(
        Path::new(directory),
        None,
        &Win32ReparseInspector,
        &is_network_drive,
    )?;
    let source = crate::ml::current_module_dir()
        .ok_or(VnCoreError::InvalidArg("module path"))?
        .join("vnotch_rust.dll");
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp = std::env::temp_dir()
        .join("V-Notch")
        .join(format!("cleanup-{}-{stamp}", std::process::id()));
    vnotch_core::security::paths::validate_delete_path(&temp, &[], &Win32ReparseInspector)?;
    if let Some(parent) = temp.parent() {
        std::fs::create_dir_all(parent).map_err(|error| io_error(&error))?;
    }
    std::fs::create_dir(&temp).map_err(|error| io_error(&error))?;
    let library = temp.join("vnotch_rust.dll");
    if let Err(error) = copy_worker(&source, &library) {
        discard_worker(&library);
        return Err(error);
    }
    Ok(build_plan(directory, owner, &library))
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
    let plan = prepare(directory, owner)?;
    let launch = std::process::Command::new(&plan.file_name)
        .args(&plan.arguments)
        .envs(&plan.environment)
        .current_dir(&plan.working_directory)
        .creation_flags(0x0800_0008)
        .spawn();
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

fn detached_folder() -> Result<std::path::PathBuf, VnCoreError> {
    let folder = crate::ml::current_module_dir().ok_or(VnCoreError::InvalidArg("module path"))?;
    let temp = std::env::temp_dir().join("V-Notch");
    let expected = std::env::var_os("VNOTCH_CLEANUP_LIBRARY").map(std::path::PathBuf::from);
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

fn copy_worker(source: &Path, target: &Path) -> Result<(), VnCoreError> {
    let mut input = std::fs::File::open(source).map_err(|error| io_error(&error))?;
    let mut output = std::fs::File::create_new(target).map_err(|error| io_error(&error))?;
    std::io::copy(&mut input, &mut output).map_err(|error| io_error(&error))?;
    output.sync_all().map_err(|error| io_error(&error))
}
fn discard_worker(library: &Path) {
    use vnotch_core::security::paths::{SafeDeleteMode, safe_delete_path};
    let _ = safe_delete_path(library, SafeDeleteMode::File, &[], &Win32ReparseInspector);
    if let Some(folder) = library.parent() {
        let _ = std::fs::remove_dir(folder);
    }
}
