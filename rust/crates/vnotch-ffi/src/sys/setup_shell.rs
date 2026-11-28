//! Win32 process shutdown, detached cleanup worker/self-reap spawning, and Shell shortcuts.

use std::mem::{size_of, zeroed};
use std::path::Path;
use std::ptr::{null, null_mut};

use vnotch_core::VnCoreError;
use vnotch_core::security::paths::{SafeDeleteMode, safe_delete_path};
use vnotch_core::setup::{APP_EXE_NAME, APP_NAME};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_PARAMETER, GetLastError, HANDLE, INVALID_HANDLE_VALUE, LPARAM,
    WAIT_FAILED, WAIT_OBJECT_0, WPARAM,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessW, DETACHED_PROCESS, GetCurrentProcessId, OpenProcess,
    PROCESS_INFORMATION, PROCESS_SYNCHRONIZE, STARTUPINFOW, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, PostMessageW, SW_SHOWNORMAL, WM_CLOSE,
};
use windows_sys::core::BOOL;

use super::fs::Win32ReparseInspector;
use super::setup_fs::{query_known_setup_folders, to_wide_null};

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: `self.0` is an owned Win32 kernel handle.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// Enumerates other `V-Notch.exe` processes, posts `WM_CLOSE`, and waits up to `timeout_ms`.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if snapshot fails or any instance remains running after `timeout_ms`.
pub fn stop_running_vnotch_instances(timeout_ms: u32) -> Result<(), VnCoreError> {
    let pids = find_other_vnotch_pids()?;
    let mut still_running = Vec::new();
    for pid in pids {
        post_wm_close_to_pid(pid);
        match wait_for_process_exit(pid, timeout_ms) {
            Ok(true) => {}
            Ok(false) | Err(_) => still_running.push(pid.to_string()),
        }
    }
    if !still_running.is_empty() {
        return Err(VnCoreError::Failure(format!(
            "{APP_EXE_NAME} is still running (PID {}).",
            still_running.join(", ")
        )));
    }
    Ok(())
}

fn find_other_vnotch_pids() -> Result<Vec<u32>, VnCoreError> {
    // SAFETY: `GetCurrentProcessId` has no preconditions.
    let current_pid = unsafe { GetCurrentProcessId() };
    // SAFETY: Takes a system-wide process snapshot.
    let raw_snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw_snap == INVALID_HANDLE_VALUE || raw_snap.is_null() {
        return Err(VnCoreError::Failure(
            "CreateToolhelp32Snapshot failed".to_owned(),
        ));
    }
    let snap = OwnedHandle(raw_snap);
    // SAFETY: `PROCESSENTRY32W` is a plain POD struct.
    let mut entry: PROCESSENTRY32W = unsafe { zeroed() };
    entry.dwSize = u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(568);
    let mut pids = Vec::new();
    // SAFETY: `snap.0` is a valid snapshot handle and `entry.dwSize` is initialized.
    if unsafe { Process32FirstW(snap.0, &raw mut entry) } != 0 {
        loop {
            if entry.th32ProcessID != 0
                && entry.th32ProcessID != current_pid
                && exe_name_matches(&entry.szExeFile)
            {
                pids.push(entry.th32ProcessID);
            }
            // SAFETY: Advances the Toolhelp32 enumeration.
            if unsafe { Process32NextW(snap.0, &raw mut entry) } == 0 {
                break;
            }
        }
    }
    Ok(pids)
}

fn exe_name_matches(sz_exe: &[u16]) -> bool {
    let end = sz_exe.iter().position(|&c| c == 0).unwrap_or(sz_exe.len());
    let name = String::from_utf16_lossy(&sz_exe[..end]);
    name.eq_ignore_ascii_case(APP_EXE_NAME)
}

fn post_wm_close_to_pid(target_pid: u32) {
    unsafe extern "system" fn enum_cb(
        hwnd: windows_sys::Win32::Foundation::HWND,
        lparam: LPARAM,
    ) -> BOOL {
        let mut owner_pid = 0u32;
        // SAFETY: `hwnd` is supplied by `EnumWindows` and `owner_pid` is writable stack storage.
        unsafe {
            GetWindowThreadProcessId(hwnd, &raw mut owner_pid);
        }
        let wanted = u32::try_from(lparam).unwrap_or(0);
        if owner_pid != 0 && owner_pid == wanted {
            // SAFETY: `PostMessageW(WM_CLOSE)` is thread-safe for valid top-level windows.
            unsafe {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM::default(), LPARAM::default());
            }
        }
        1
    }
    // SAFETY: Passes `target_pid` by value in `LPARAM` to `enum_cb`.
    unsafe {
        let _ = EnumWindows(Some(enum_cb), isize::try_from(target_pid).unwrap_or(0));
    }
}

fn classify_open_process_error(pid: u32, err: u32) -> Result<bool, VnCoreError> {
    if err == ERROR_INVALID_PARAMETER {
        return Ok(true);
    }
    Err(VnCoreError::Failure(format!(
        "OpenProcess({pid}) failed (win32={err})."
    )))
}

/// Waits up to `timeout_ms` for `pid` to terminate (`Ok(true)` if exited or already absent).
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if `OpenProcess` or `WaitForSingleObject` fails (e.g.
/// `ERROR_ACCESS_DENIED` on an elevated process), while `ERROR_INVALID_PARAMETER` reports `Ok(true)`.
pub fn wait_for_process_exit(pid: u32, timeout_ms: u32) -> Result<bool, VnCoreError> {
    if pid == 0 {
        return Ok(true);
    }
    // SAFETY: Requests `SYNCHRONIZE` access to wait on `pid`.
    let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if raw.is_null() {
        // SAFETY: Reads thread-local Win32 error code immediately after `OpenProcess` returned null.
        let err = unsafe { GetLastError() };
        return classify_open_process_error(pid, err);
    }
    let handle = OwnedHandle(raw);
    // SAFETY: `handle.0` is an open process handle with `SYNCHRONIZE` right.
    let rc = unsafe { WaitForSingleObject(handle.0, timeout_ms) };
    if rc == WAIT_FAILED {
        // SAFETY: Reads thread-local Win32 error code immediately after `WaitForSingleObject` failed.
        let err = unsafe { GetLastError() };
        return Err(VnCoreError::Failure(format!(
            "WaitForSingleObject({pid}) failed (win32={err})."
        )));
    }
    Ok(rc == WAIT_OBJECT_0)
}

/// Removes Desktop `V-Notch.lnk` and Start Menu `Programs\V-Notch` shortcut directory safely.
///
/// # Errors
/// Returns [`VnCoreError`] if safe file/directory deletion fails.
pub fn remove_shortcuts() -> Result<(), VnCoreError> {
    let folders = query_known_setup_folders();
    if !folders.desktop.is_empty() {
        let desktop_lnk = Path::new(&folders.desktop).join(format!("{APP_NAME}.lnk"));
        if desktop_lnk.is_file() {
            safe_delete_path(
                &desktop_lnk,
                SafeDeleteMode::File,
                &[],
                &Win32ReparseInspector,
            )?;
        }
    }
    if !folders.programs.is_empty() {
        let start_menu = Path::new(&folders.programs).join(APP_NAME);
        safe_delete_path(
            &start_menu,
            SafeDeleteMode::ShortcutDirectory,
            &[],
            &Win32ReparseInspector,
        )?;
    }
    Ok(())
}

/// Launches `V-Notch.exe` inside `install_dir` via `ShellExecuteW`.
pub fn launch_installed_app(install_dir: &str) {
    let exe = Path::new(install_dir).join(APP_EXE_NAME);
    if !exe.is_file() {
        return;
    }
    let (Ok(exe_w), Ok(dir_w), Ok(open_w)) = (
        to_wide_null(&exe.to_string_lossy()),
        to_wide_null(install_dir),
        to_wide_null("open"),
    ) else {
        return;
    };
    // SAFETY: All string pointers are NUL-terminated UTF-16LE.
    unsafe {
        let _ = ShellExecuteW(
            null_mut(),
            open_w.as_ptr(),
            exe_w.as_ptr(),
            null(),
            dir_w.as_ptr(),
            SW_SHOWNORMAL,
        );
    }
}

/// Spawns detached temp cleanup worker `<worker_exe> --cleanup-worker --pid <pid> --dir <dir>`.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if `CreateProcessW` fails.
pub fn spawn_cleanup_worker(
    worker_exe: &Path,
    parent_pid: u32,
    install_dir: &str,
) -> Result<(), VnCoreError> {
    let worker_str = worker_exe.to_string_lossy();
    let escaped_dir = install_dir.replace('"', "");
    let cmdline =
        format!("\"{worker_str}\" --cleanup-worker --pid {parent_pid} --dir \"{escaped_dir}\"");
    let sys_dir = system32_dir();
    spawn_detached_process(Some(worker_exe), &cmdline, &sys_dir)
}

/// Spawns a bounded detached `cmd.exe` loop to delete `worker_exe` and empty `temp_dir` after exit.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if `CreateProcessW` fails.
pub fn spawn_self_delete_cmd(worker_exe: &Path, temp_dir: &Path) -> Result<(), VnCoreError> {
    let w_str = worker_exe.to_string_lossy().replace('"', "");
    let t_str = temp_dir.to_string_lossy().replace('"', "");
    let cmd_exe = Path::new(&system32_dir()).join("cmd.exe");
    let cmdline = format!(
        "\"{}\" /d /c \"for /L %i in (1,1,10) do @(del /f /q \"{w_str}\" >nul 2>&1 & if not exist \"{w_str}\" (rmdir \"{t_str}\" >nul 2>&1 & exit /b 0) & ping -n 2 127.0.0.1 >nul)\"",
        cmd_exe.display()
    );
    spawn_detached_process(Some(&cmd_exe), &cmdline, &system32_dir())
}

fn system32_dir() -> String {
    let folders = query_known_setup_folders();
    Path::new(&folders.windows)
        .join("System32")
        .to_string_lossy()
        .into_owned()
}

fn spawn_detached_process(
    app_path: Option<&Path>,
    cmdline: &str,
    working_dir: &str,
) -> Result<(), VnCoreError> {
    let app_w = app_path
        .map(|p| to_wide_null(&p.to_string_lossy()))
        .transpose()?;
    let mut cmd_w = to_wide_null(cmdline)?;
    let workdir_w = to_wide_null(working_dir)?;
    // SAFETY: `STARTUPINFOW` is a plain POD struct.
    let mut si: STARTUPINFOW = unsafe { zeroed() };
    si.cb = u32::try_from(size_of::<STARTUPINFOW>()).unwrap_or(104);
    // SAFETY: `PROCESS_INFORMATION` is a plain POD out-parameter for `CreateProcessW`.
    let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };
    let flags = DETACHED_PROCESS | CREATE_NO_WINDOW;
    // SAFETY: Mutable NUL-terminated `cmd_w` and valid POD `si`/`pi` structs.
    let ok = unsafe {
        CreateProcessW(
            app_w.as_ref().map_or(null(), Vec::as_ptr),
            cmd_w.as_mut_ptr(),
            null(),
            null(),
            0,
            flags,
            null(),
            workdir_w.as_ptr(),
            &raw mut si,
            &raw mut pi,
        )
    };
    if ok == 0 {
        // SAFETY: Reads Win32 error code immediately after `CreateProcessW`.
        let code = unsafe { GetLastError() };
        return Err(VnCoreError::Failure(format!(
            "CreateProcessW failed (win32={code})"
        )));
    }
    let _p = OwnedHandle(pi.hProcess);
    let _t = OwnedHandle(pi.hThread);
    Ok(())
}

/// Creates Desktop and Start Menu `.lnk` shortcuts via `IShellLinkW` COM.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if COM initialization or shortcut persistence fails.
#[cfg(feature = "ffi-exports")]
pub fn create_shortcuts(installed_exe: &Path, install_dir: &Path) -> Result<(), VnCoreError> {
    let folders = query_known_setup_folders();
    if !folders.desktop.is_empty() {
        let desktop_lnk = Path::new(&folders.desktop).join(format!("{APP_NAME}.lnk"));
        create_single_shortcut(&desktop_lnk, installed_exe, install_dir)?;
    }
    if !folders.programs.is_empty() {
        let start_dir = Path::new(&folders.programs).join(APP_NAME);
        std::fs::create_dir_all(&start_dir).map_err(|e| VnCoreError::Failure(e.to_string()))?;
        create_single_shortcut(
            &start_dir.join(format!("{APP_NAME}.lnk")),
            installed_exe,
            install_dir,
        )?;
    }
    Ok(())
}

#[cfg(feature = "ffi-exports")]
fn create_single_shortcut(
    shortcut_path: &Path,
    target_path: &Path,
    working_dir: &Path,
) -> Result<(), VnCoreError> {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};

    // SAFETY: Initializes STA COM for this thread; `S_FALSE` / `RPC_E_CHANGED_MODE` are handled cleanly.
    let hr_init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let res = save_shell_link(shortcut_path, target_path, working_dir);
    if hr_init.is_ok() {
        // SAFETY: Balances successful `CoInitializeEx` on this thread.
        unsafe { CoUninitialize() };
    }
    res
}

#[cfg(feature = "ffi-exports")]
fn save_shell_link(
    shortcut_path: &Path,
    target_path: &Path,
    working_dir: &Path,
) -> Result<(), VnCoreError> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{HSTRING, Interface, PCWSTR};

    // SAFETY: Instantiates documented in-proc `ShellLink` COM class.
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .map_err(|e| VnCoreError::Failure(format!("ShellLink CoCreateInstance failed: {e}")))?;
    let target_h = HSTRING::from(target_path.as_os_str());
    let dir_h = HSTRING::from(working_dir.as_os_str());
    let desc_h = HSTRING::from(APP_NAME);
    let shortcut_h = HSTRING::from(shortcut_path.as_os_str());
    // SAFETY: `link` is a valid `IShellLinkW` COM pointer and HSTRINGs remain live across calls.
    unsafe {
        link.SetPath(PCWSTR(target_h.as_ptr()))
            .and_then(|()| link.SetWorkingDirectory(PCWSTR(dir_h.as_ptr())))
            .and_then(|()| link.SetIconLocation(PCWSTR(target_h.as_ptr()), 0))
            .and_then(|()| link.SetDescription(PCWSTR(desc_h.as_ptr())))
            .map_err(|e| VnCoreError::Failure(format!("IShellLinkW configuration failed: {e}")))?;
        let persist: IPersistFile = link
            .cast()
            .map_err(|e| VnCoreError::Failure(format!("IPersistFile QI failed: {e}")))?;
        persist
            .Save(PCWSTR(shortcut_h.as_ptr()), true)
            .map_err(|e| VnCoreError::Failure(format!("IPersistFile::Save failed: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_GEN_FAILURE};

    use super::*;

    #[test]
    fn open_process_error_only_treats_invalid_parameter_as_exited() {
        assert!(classify_open_process_error(1234, ERROR_INVALID_PARAMETER).unwrap());
        assert!(classify_open_process_error(1234, ERROR_ACCESS_DENIED).is_err());
        assert!(classify_open_process_error(1234, ERROR_GEN_FAILURE).is_err());
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn wait_for_process_exit_handles_missing_and_self_pid() {
        assert!(wait_for_process_exit(u32::MAX - 3, 0).unwrap());
        // SAFETY: `GetCurrentProcessId` has no preconditions.
        let self_pid = unsafe { GetCurrentProcessId() };
        assert!(!wait_for_process_exit(self_pid, 0).unwrap());
    }
}
