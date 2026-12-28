//! Win32 registry discovery, startup registration, and Add/Remove Programs management.

use std::path::Path;
use std::ptr::{null, null_mut};

use vnotch_core::VnCoreError;
use vnotch_core::setup::paths::select_install_directory;
use vnotch_core::setup::{
    APP_NAME, APP_REGISTRY_PATH, APP_URL, LEGACY_INNO_UNINSTALL_KEY, PUBLISHER,
    STARTUP_REGISTRY_PATH, UNINSTALL_REGISTRY_PATH, UNINSTALLER_EXE_NAME,
};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_READ, KEY_SET_VALUE,
    KEY_WOW64_32KEY, KEY_WOW64_64KEY, KEY_WRITE, REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};

use super::fs::Win32ReparseInspector;
use super::setup_fs::{is_network_drive, query_known_setup_folders, to_wide_null};

struct OwnedRegKey(HKEY);

impl Drop for OwnedRegKey {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is an open registry key handle owned exclusively by this guard.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
}

fn open_subkey(root: HKEY, subkey: &str, access: u32) -> Option<OwnedRegKey> {
    let wide = to_wide_null(subkey).ok()?;
    let mut handle: HKEY = null_mut();
    // SAFETY: `wide` is NUL-terminated; `handle` receives the opened registry key.
    let rc = unsafe { RegOpenKeyExW(root, wide.as_ptr(), 0, access, &raw mut handle) };
    if rc == ERROR_SUCCESS && !handle.is_null() {
        Some(OwnedRegKey(handle))
    } else {
        None
    }
}

fn create_subkey(root: HKEY, subkey: &str, access: u32) -> Result<OwnedRegKey, VnCoreError> {
    let wide = to_wide_null(subkey)?;
    let mut handle: HKEY = null_mut();
    // SAFETY: `wide` is NUL-terminated; `handle` receives the created or opened registry key.
    let rc = unsafe {
        RegCreateKeyExW(
            root,
            wide.as_ptr(),
            0,
            null(),
            0,
            access,
            null(),
            &raw mut handle,
            null_mut(),
        )
    };
    if rc != ERROR_SUCCESS || handle.is_null() {
        return Err(VnCoreError::Failure(format!(
            "Failed to open registry key '{subkey}' (win32={rc})"
        )));
    }
    Ok(OwnedRegKey(handle))
}

fn query_string_value(key: HKEY, value_name: &str) -> Option<String> {
    let name_w = to_wide_null(value_name).ok()?;
    let mut reg_type = 0u32;
    let mut byte_len = 0u32;
    // SAFETY: Probes required byte length for `value_name`.
    let probe = unsafe {
        RegQueryValueExW(
            key,
            name_w.as_ptr(),
            null_mut(),
            &raw mut reg_type,
            null_mut(),
            &raw mut byte_len,
        )
    };
    if probe != ERROR_SUCCESS || reg_type != REG_SZ || byte_len < 2 {
        return None;
    }
    let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
    // SAFETY: `buf` has `byte_len` writable bytes for `RegQueryValueExW`.
    let rc = unsafe {
        RegQueryValueExW(
            key,
            name_w.as_ptr(),
            null_mut(),
            &raw mut reg_type,
            buf.as_mut_ptr().cast::<u8>(),
            &raw mut byte_len,
        )
    };
    if rc != ERROR_SUCCESS {
        return None;
    }
    let u16_len = (byte_len as usize) / 2;
    let slice = &buf[..u16_len.min(buf.len())];
    let trimmed = slice.split(|&c| c == 0).next().unwrap_or(slice);
    Some(String::from_utf16_lossy(trimmed))
}

fn set_string_value(key: HKEY, value_name: &str, value: &str) -> Result<(), VnCoreError> {
    let name_w = to_wide_null(value_name)?;
    let val_w = to_wide_null(value)?;
    let byte_len = u32::try_from(val_w.len() * 2)
        .map_err(|_| VnCoreError::LimitExceeded("registry value too large"))?;
    // SAFETY: `name_w` and `val_w` are NUL-terminated UTF-16 buffers.
    let rc = unsafe {
        RegSetValueExW(
            key,
            name_w.as_ptr(),
            0,
            REG_SZ,
            val_w.as_ptr().cast::<u8>(),
            byte_len,
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(VnCoreError::Failure(format!(
            "RegSetValueExW failed for '{value_name}' (win32={rc})"
        )));
    }
    Ok(())
}

/// Discovers an existing V-Notch install directory across HKCU/HKLM (64/32-bit views), or falls back.
#[must_use]
pub fn select_default_install_dir() -> String {
    let mut candidates = Vec::new();
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let access = KEY_QUERY_VALUE | view;
            if let Some(k) = open_subkey(hive, UNINSTALL_REGISTRY_PATH, access) {
                candidates.push(query_string_value(k.0, "InstallLocation"));
            }
            if let Some(k) = open_subkey(hive, APP_REGISTRY_PATH, access) {
                candidates.push(query_string_value(k.0, "InstallDir"));
            }
            if let Some(k) = open_subkey(hive, LEGACY_INNO_UNINSTALL_KEY, access) {
                candidates.push(query_string_value(k.0, "InstallLocation"));
                candidates.push(query_string_value(k.0, "Inno Setup: App Path"));
            }
        }
    }
    let refs: Vec<Option<&str>> = candidates.iter().map(Option::as_deref).collect();
    let folders = query_known_setup_folders();
    let fallback = Path::new(&folders.local_app_data)
        .join("Programs")
        .join(APP_NAME)
        .to_string_lossy()
        .into_owned();
    select_install_directory(&refs, &fallback, &Win32ReparseInspector, &is_network_drive)
}

const LEGACY_PREVIEW_APP_NAME: &str = "V-Notch Native Preview";

fn delete_startup_value(key: HKEY, name: &str) -> Result<(), VnCoreError> {
    let name_w = to_wide_null(name)?;
    // SAFETY: `key` is an open writable registry handle and `name_w` is NUL-terminated.
    let rc = unsafe { RegDeleteValueW(key, name_w.as_ptr()) };
    if rc != ERROR_SUCCESS && rc != ERROR_FILE_NOT_FOUND {
        return Err(VnCoreError::Failure(format!(
            "Failed to delete startup value (win32={rc})"
        )));
    }
    Ok(())
}

/// Adds or removes `HKCU\...\Run` `"V-Notch"` pointing to `"<installed_exe>"` and removes any
/// legacy `"V-Notch Native Preview"` value.
///
/// # Errors
/// Returns [`VnCoreError`] if the startup registry key cannot be opened or updated.
pub fn configure_startup(
    installed_exe: &Path,
    start_with_windows: bool,
) -> Result<(), VnCoreError> {
    let key = create_subkey(HKEY_CURRENT_USER, STARTUP_REGISTRY_PATH, KEY_SET_VALUE)?;
    configure_startup_key(key.0, installed_exe, start_with_windows)
}

fn configure_startup_key(
    key: HKEY,
    installed_exe: &Path,
    start_with_windows: bool,
) -> Result<(), VnCoreError> {
    if start_with_windows {
        set_string_value(key, APP_NAME, &format!("\"{}\"", installed_exe.display()))?;
    } else {
        delete_startup_value(key, APP_NAME)?;
    }
    delete_startup_value(key, LEGACY_PREVIEW_APP_NAME)
}

/// Removes `HKCU\...\Run` `"V-Notch"` and any legacy `"V-Notch Native Preview"` entry if present.
///
/// # Errors
/// Returns [`VnCoreError`] if the key exists and deleting either value fails.
pub fn remove_startup_registration() -> Result<(), VnCoreError> {
    let Some(key) = open_subkey(HKEY_CURRENT_USER, STARTUP_REGISTRY_PATH, KEY_SET_VALUE) else {
        return Ok(());
    };
    delete_startup_value(key.0, APP_NAME)?;
    delete_startup_value(key.0, LEGACY_PREVIEW_APP_NAME)
}

/// Writes ARP uninstall metadata under `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\V-Notch`
/// and `HKCU\Software\V-Notch`.
///
/// # Errors
/// Returns [`VnCoreError`] if registry key creation or value writes fail.
pub fn register_uninstall(
    installed_exe: &Path,
    install_dir: &Path,
    app_version: &str,
) -> Result<(), VnCoreError> {
    let key = create_subkey(HKEY_CURRENT_USER, UNINSTALL_REGISTRY_PATH, KEY_SET_VALUE)?;
    write_uninstall_key(key.0, installed_exe, install_dir, app_version)?;
    let app_key = create_subkey(HKEY_CURRENT_USER, APP_REGISTRY_PATH, KEY_SET_VALUE)?;
    set_string_value(app_key.0, "InstallDir", &install_dir.to_string_lossy())
}

fn write_uninstall_key(
    key: HKEY,
    installed_exe: &Path,
    install_dir: &Path,
    app_version: &str,
) -> Result<(), VnCoreError> {
    let exe_str = installed_exe.to_string_lossy();
    let dir_str = install_dir.to_string_lossy();
    set_string_value(key, "DisplayName", APP_NAME)?;
    set_string_value(key, "DisplayVersion", app_version)?;
    set_string_value(key, "Publisher", PUBLISHER)?;
    set_string_value(key, "URLInfoAbout", APP_URL)?;
    set_string_value(key, "DisplayIcon", &exe_str)?;
    set_string_value(key, "InstallLocation", &dir_str)?;

    let uninst = install_dir.join(UNINSTALLER_EXE_NAME);
    if uninst.is_file() {
        let u = uninst.to_string_lossy();
        set_string_value(key, "UninstallString", &format!("\"{u}\""))?;
        set_string_value(key, "QuietUninstallString", &format!("\"{u}\" /S"))?;
    } else {
        set_string_value(
            key,
            "UninstallString",
            &format!("\"{exe_str}\" --uninstall"),
        )?;
        set_string_value(
            key,
            "QuietUninstallString",
            &format!("\"{exe_str}\" --uninstall --quiet"),
        )?;
    }

    Ok(())
}

/// Removes ARP, app, and legacy Inno registry trees across HKCU/HKLM 64/32 views.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if any existing registry key cannot be deleted.
pub fn remove_uninstall_registration() -> Result<(), VnCoreError> {
    let mut first_err: Option<VnCoreError> = None;
    for (hive, subkey) in [
        (HKEY_CURRENT_USER, UNINSTALL_REGISTRY_PATH),
        (HKEY_LOCAL_MACHINE, UNINSTALL_REGISTRY_PATH),
        (HKEY_CURRENT_USER, APP_REGISTRY_PATH),
        (HKEY_CURRENT_USER, LEGACY_INNO_UNINSTALL_KEY),
        (HKEY_LOCAL_MACHINE, LEGACY_INNO_UNINSTALL_KEY),
    ] {
        capture_first_err(&mut first_err, delete_tree_checked(hive, subkey));
    }
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            if let Some(root) = open_view_root(hive, view) {
                capture_first_err(
                    &mut first_err,
                    delete_tree_checked(root.0, UNINSTALL_REGISTRY_PATH),
                );
                capture_first_err(
                    &mut first_err,
                    delete_tree_checked(root.0, LEGACY_INNO_UNINSTALL_KEY),
                );
                if hive == HKEY_CURRENT_USER {
                    capture_first_err(
                        &mut first_err,
                        delete_tree_checked(root.0, APP_REGISTRY_PATH),
                    );
                }
            }
        }
    }
    first_err.map_or(Ok(()), Err)
}

fn capture_first_err(first: &mut Option<VnCoreError>, res: Result<(), VnCoreError>) {
    if first.is_none()
        && let Err(err) = res
    {
        *first = Some(err);
    }
}

fn open_view_root(hive: HKEY, view: u32) -> Option<OwnedRegKey> {
    let empty = [0u16; 1];
    let mut handle: HKEY = null_mut();
    // SAFETY: Opening empty subkey `""` on a predefined hive returns a view-scoped HKEY.
    let rc = unsafe {
        RegOpenKeyExW(
            hive,
            empty.as_ptr(),
            0,
            KEY_READ | KEY_WRITE | view,
            &raw mut handle,
        )
    };
    if rc == ERROR_SUCCESS && !handle.is_null() {
        Some(OwnedRegKey(handle))
    } else {
        None
    }
}

fn delete_tree_checked(root: HKEY, subkey: &str) -> Result<(), VnCoreError> {
    let wide = to_wide_null(subkey)?;
    // SAFETY: `root` is a valid HKEY and `wide` is NUL-terminated.
    let rc = unsafe { RegDeleteTreeW(root, wide.as_ptr()) };
    if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND || rc == ERROR_PATH_NOT_FOUND {
        Ok(())
    } else {
        Err(VnCoreError::Failure(format!(
            "RegDeleteTreeW failed (win32={rc})"
        )))
    }
}

/// Applies the per-process DirectX GPU preference.
/// # Errors
/// Returns a registry error or an invalid preference.
pub fn set_gpu_preference(path: &str, preference: u32) -> Result<(), VnCoreError> {
    if path.is_empty() || preference > 2 {
        return Err(VnCoreError::InvalidArg("GPU preference"));
    }
    let key = create_subkey(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\DirectX\UserGpuPreferences",
        KEY_SET_VALUE,
    )?;
    if preference != 0 {
        return set_string_value(key.0, path, &format!("GpuPreference={preference};"));
    }
    let name = to_wide_null(path)?;
    // SAFETY: Key is owned and name is NUL-terminated.
    let result = unsafe { RegDeleteValueW(key.0, name.as_ptr()) };
    if result != ERROR_SUCCESS && result != ERROR_FILE_NOT_FOUND {
        return Err(VnCoreError::Failure(format!(
            "GPU preference delete failed: {result}"
        )));
    }
    Ok(())
}

fn open_named_key(name: &str, access: u32) -> Result<OwnedRegKey, VnCoreError> {
    let (hive, path) = name.split_once('\\').unwrap_or((name, ""));
    let root = match hive {
        "HKEY_CURRENT_USER" => HKEY_CURRENT_USER,
        "HKEY_LOCAL_MACHINE" => HKEY_LOCAL_MACHINE,
        _ => return Err(VnCoreError::InvalidArg("registry hive")),
    };
    open_subkey(root, path, access)
        .ok_or_else(|| VnCoreError::Failure("Registry key unavailable".to_owned()))
}

pub(crate) fn read_install_directories(root: &str) -> Result<Vec<Option<String>>, VnCoreError> {
    let root = open_named_key(root, KEY_READ)?;
    Ok([
        (UNINSTALL_REGISTRY_PATH, "InstallLocation"),
        (APP_REGISTRY_PATH, "InstallDir"),
        (LEGACY_INNO_UNINSTALL_KEY, "InstallLocation"),
        (LEGACY_INNO_UNINSTALL_KEY, "Inno Setup: App Path"),
    ]
    .iter()
    .map(|(key, value)| {
        open_subkey(root.0, key, KEY_READ).and_then(|k| query_string_value(k.0, value))
    })
    .collect())
}

pub(crate) fn initial_startup_preference(dir: &Path) -> bool {
    !dir.join(vnotch_core::setup::APP_EXE_NAME).is_file()
        || open_subkey(HKEY_CURRENT_USER, STARTUP_REGISTRY_PATH, KEY_READ)
            .and_then(|k| query_string_value(k.0, APP_NAME))
            .is_some_and(|s| !s.trim().is_empty())
}

pub(crate) fn configure_named_startup(
    name: &str,
    exe: &Path,
    start: bool,
) -> Result<(), VnCoreError> {
    let key = open_named_key(name, KEY_SET_VALUE)?;
    configure_startup_key(key.0, exe, start)
}

pub(crate) fn register_named_uninstall(
    names: (&str, Option<&str>),
    exe: &Path,
    dir: &Path,
    version: &str,
) -> Result<(), VnCoreError> {
    let key = open_named_key(names.0, KEY_SET_VALUE)?;
    write_uninstall_key(key.0, exe, dir, version)?;
    if let Some(name) = names.1 {
        let key = open_named_key(name, KEY_SET_VALUE)?;
        set_string_value(key.0, "InstallDir", &dir.to_string_lossy())?;
    }
    Ok(())
}

pub(crate) fn remove_named_registration(user: &str, machine: &str) -> Result<(), VnCoreError> {
    let user = open_named_key(user, KEY_WRITE)?;
    let machine = open_named_key(machine, KEY_WRITE)?;
    let mut first_error = None;
    for (root, path) in [
        (user.0, UNINSTALL_REGISTRY_PATH),
        (machine.0, UNINSTALL_REGISTRY_PATH),
        (user.0, APP_REGISTRY_PATH),
        (user.0, LEGACY_INNO_UNINSTALL_KEY),
        (machine.0, LEGACY_INNO_UNINSTALL_KEY),
    ] {
        capture_first_err(&mut first_error, delete_tree_checked(root, path));
    }
    first_error.map_or(Ok(()), Err)
}

pub(crate) fn remove_named_startup(root: &str) -> Result<(), VnCoreError> {
    let root = open_named_key(root, KEY_WRITE)?;
    if let Some(key) = open_subkey(root.0, STARTUP_REGISTRY_PATH, KEY_SET_VALUE) {
        configure_startup_key(key.0, Path::new(""), false)?;
    }
    Ok(())
}
