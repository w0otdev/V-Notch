//! Win32 uninstaller UI dialogs (`MessageBoxW` + dynamic `ComCtl32` v6 `TaskDialogIndirect`) and UI language lookup.

use std::mem::{size_of, transmute, zeroed};
use std::ptr::null_mut;

use vnotch_core::VnCoreError;
use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE, HWND};
use windows_sys::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::Win32::UI::Controls::{
    TASKDIALOGCONFIG, TD_INFORMATION_ICON, TD_WARNING_ICON, TDCBF_NO_BUTTON, TDCBF_OK_BUTTON,
    TDCBF_YES_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDNO, IDYES, MB_DEFBUTTON2, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND,
    MB_YESNO, MessageBoxW,
};
use windows_sys::core::BOOL;

use super::setup_fs::to_wide_null;

/// Maximum text/title code-unit length enforced by `vn_setup_show_message`.
pub const MAX_DIALOG_TEXT_LEN: usize = 32_768;

struct LoadedLibrary(HMODULE);

impl Drop for LoadedLibrary {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was returned by `LoadLibraryExW` and is owned exclusively by this guard.
            unsafe {
                let _ = FreeLibrary(self.0);
            }
        }
    }
}

/// Displays a native Win32 `MessageBoxW` from UTF-16 slices (`mode`: `0=YesNo`, `1=OkInfo`, `2=OkWarn`).
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] on out-of-range length/mode or interior NUL, or
/// [`VnCoreError::Failure`] if `MessageBoxW` returns `0`.
pub fn show_message_utf16(text: &[u16], title: &[u16], mode: i32) -> Result<i32, VnCoreError> {
    if text.len() > MAX_DIALOG_TEXT_LEN
        || title.len() > MAX_DIALOG_TEXT_LEN
        || !(0..=2).contains(&mode)
    {
        return Err(VnCoreError::InvalidArg("invalid dialog arguments"));
    }
    let mut text_z = Vec::with_capacity(text.len() + 1);
    text_z.extend_from_slice(text);
    text_z.push(0);
    let mut title_z = Vec::with_capacity(title.len() + 1);
    title_z.extend_from_slice(title);
    title_z.push(0);
    show_message_wide_z(&text_z, &title_z, mode)
}

/// Displays a native Win32 `MessageBoxW` from UTF-8 strings.
///
/// # Errors
/// Returns [`VnCoreError`] on invalid arguments or `MessageBoxW` failure.
pub fn show_message_utf8(text: &str, title: &str, mode: i32) -> Result<i32, VnCoreError> {
    if !(0..=2).contains(&mode) {
        return Err(VnCoreError::InvalidArg("invalid message mode"));
    }
    let text_z = to_wide_null(text)?;
    let title_z = to_wide_null(title)?;
    if text_z.len() - 1 > MAX_DIALOG_TEXT_LEN || title_z.len() - 1 > MAX_DIALOG_TEXT_LEN {
        return Err(VnCoreError::InvalidArg("dialog text exceeds 32768 units"));
    }
    show_message_wide_z(&text_z, &title_z, mode)
}

fn show_message_wide_z(text_z: &[u16], title_z: &[u16], mode: i32) -> Result<i32, VnCoreError> {
    let buttons = match mode {
        0 => MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        1 => MB_OK | MB_ICONINFORMATION,
        2 => MB_OK | MB_ICONWARNING,
        _ => return Err(VnCoreError::InvalidArg("invalid message mode")),
    };
    // SAFETY: `text_z` and `title_z` are NUL-terminated UTF-16LE strings.
    let rc = unsafe {
        MessageBoxW(
            null_mut() as HWND,
            text_z.as_ptr(),
            title_z.as_ptr(),
            buttons | MB_SETFOREGROUND,
        )
    };
    if rc == 0 {
        return Err(VnCoreError::Failure("MessageBoxW failed".to_owned()));
    }
    Ok(rc)
}

/// Displays an uninstaller dialog preferring manifest-gated `TaskDialogIndirect`, falling back to `MessageBoxW`.
///
/// # Errors
/// Returns [`VnCoreError`] on invalid arguments or if both dialog paths fail.
pub fn show_uninstall_dialog_utf8(text: &str, title: &str, mode: i32) -> Result<i32, VnCoreError> {
    if !(0..=2).contains(&mode) {
        return Err(VnCoreError::InvalidArg("invalid dialog mode"));
    }
    let text_z = to_wide_null(text)?;
    let title_z = to_wide_null(title)?;
    if text_z.len() - 1 > MAX_DIALOG_TEXT_LEN || title_z.len() - 1 > MAX_DIALOG_TEXT_LEN {
        return Err(VnCoreError::InvalidArg("dialog text exceeds 32768 units"));
    }
    if let Some(button) = try_task_dialog_indirect(&text_z, &title_z, mode) {
        return Ok(button);
    }
    show_message_wide_z(&text_z, &title_z, mode)
}

type TaskDialogIndirectFn =
    unsafe extern "system" fn(*const TASKDIALOGCONFIG, *mut i32, *mut i32, *mut BOOL) -> i32;

fn try_task_dialog_indirect(text_z: &[u16], title_z: &[u16], mode: i32) -> Option<i32> {
    let comctl_w = to_wide_null("comctl32.dll").ok()?;
    // SAFETY: Loads `comctl32.dll` strictly from `System32` (never CWD/app directory).
    let module =
        unsafe { LoadLibraryExW(comctl_w.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if module.is_null() {
        return None;
    }
    let _guard = LoadedLibrary(module);
    // SAFETY: Probes optional `ComCtl32` v6 export `TaskDialogIndirect` dynamically.
    let proc = unsafe { GetProcAddress(module, c"TaskDialogIndirect".as_ptr().cast::<u8>()) }?;
    // SAFETY: `proc` is the `TaskDialogIndirect` entry point matching `TaskDialogIndirectFn`.
    let task_dialog: TaskDialogIndirectFn = unsafe { transmute(proc) };
    let cfg = build_task_dialog_config(text_z, title_z, mode)?;
    let mut pressed = 0i32;
    // SAFETY: `cfg` and its pointed UTF-16 slices live across this synchronous call.
    let hr = unsafe { task_dialog(&raw const cfg, &raw mut pressed, null_mut(), null_mut()) };
    if hr >= 0 && pressed != 0 {
        Some(if mode == 0 && pressed != IDYES {
            IDNO
        } else {
            pressed
        })
    } else {
        None
    }
}

fn build_task_dialog_config(
    text_z: &[u16],
    title_z: &[u16],
    mode: i32,
) -> Option<TASKDIALOGCONFIG> {
    // SAFETY: `TASKDIALOGCONFIG` is a plain POD C struct; `cbSize` is initialized below.
    let mut cfg: TASKDIALOGCONFIG = unsafe { zeroed() };
    cfg.cbSize = u32::try_from(size_of::<TASKDIALOGCONFIG>()).ok()?;
    cfg.dwFlags = TDF_ALLOW_DIALOG_CANCELLATION;
    cfg.pszWindowTitle = title_z.as_ptr();
    cfg.pszContent = text_z.as_ptr();
    if mode == 0 {
        cfg.dwCommonButtons = TDCBF_YES_BUTTON | TDCBF_NO_BUTTON;
        cfg.nDefaultButton = IDNO;
        cfg.Anonymous1.pszMainIcon = TD_WARNING_ICON;
    } else {
        cfg.dwCommonButtons = TDCBF_OK_BUTTON;
        cfg.Anonymous1.pszMainIcon = if mode == 1 {
            TD_INFORMATION_ICON
        } else {
            TD_WARNING_ICON
        };
    }
    Some(cfg)
}

/// Resolves the current Windows user's two-letter UI language tag (falling back to `"en"`).
#[must_use]
pub fn get_user_default_ui_language_code() -> String {
    // SAFETY: `GetUserDefaultUILanguage` has no preconditions.
    let lang_id = unsafe { GetUserDefaultUILanguage() };
    let mut buf = [0u16; 85];
    let cap = i32::try_from(buf.len()).unwrap_or(85);
    // SAFETY: `buf` has `cap` writable `u16` elements for `LCIDToLocaleName`.
    let len = unsafe { LCIDToLocaleName(u32::from(lang_id), buf.as_mut_ptr(), cap, 0) };
    let Ok(u16_len) = usize::try_from(len.saturating_sub(1)) else {
        return "en".to_owned();
    };
    if u16_len == 0 {
        return "en".to_owned();
    }
    let tag = String::from_utf16_lossy(&buf[..u16_len]);
    tag.split('-').next().unwrap_or("en").to_ascii_lowercase()
}
