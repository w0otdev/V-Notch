//! Frozen ABI 2.1 UTF-16 compatibility shims required by `M14_AppSetupUninstallBaselineTests.cs`.

use vnotch_core::setup::manifest::validate_manifest_entry_utf16;
use vnotch_core::setup::paths::{has_valid_full_path_segments_utf16, has_valid_input_syntax_utf16};

use crate::abi::{VnStatus, ffi_guard};
use crate::sys::uninstall_ui::{MAX_DIALOG_TEXT_LEN, show_message_utf16};

use super::pods::to_status;

unsafe fn read_u16_slice<'a>(ptr: *const u16, len: i32) -> Option<&'a [u16]> {
    if ptr.is_null() || !ptr.is_aligned() || len <= 0 {
        return None;
    }
    let count = usize::try_from(len).ok()?;
    // SAFETY: Caller guarantees `ptr` points to `count` readable aligned `u16` units.
    Some(unsafe { std::slice::from_raw_parts(ptr, count) })
}

/// Frozen ABI 2.1 `vn_install_cleanup_validate_manifest_entry` UTF-16 shim.
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 shim matching M14_AppSetupUninstallBaselineTests.cs"
)]
pub extern "system" fn vn_install_cleanup_validate_manifest_entry(
    rel_path: *const u16,
    path_len: i32,
    sha256: *const u16,
    sha_len: i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_valid.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_valid` is verified non-null; initialize to `0` up front.
        unsafe { *out_valid = 0 };
        if sha_len != 64 {
            return Ok(());
        }
        // SAFETY: Both slices are read only when non-null, aligned, and positive length.
        let Some(path_u16) = (unsafe { read_u16_slice(rel_path, path_len) }) else {
            return Ok(());
        };
        // SAFETY: `sha_len == 64` verified above.
        let Some(sha_u16) = (unsafe { read_u16_slice(sha256, sha_len) }) else {
            return Ok(());
        };
        // SAFETY: `out_valid` is non-null writable `u8`.
        unsafe { *out_valid = u8::from(validate_manifest_entry_utf16(path_u16, sha_u16)) };
        Ok(())
    })
}

/// Frozen ABI 2.1 `vn_install_cleanup_has_valid_input_syntax` UTF-16 shim.
#[unsafe(no_mangle)]
pub extern "system" fn vn_install_cleanup_has_valid_input_syntax(
    dir_ptr: *const u16,
    dir_len: i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_valid.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `dir_ptr` is validated for null/alignment/positive length before dereference.
        let valid =
            unsafe { read_u16_slice(dir_ptr, dir_len) }.is_some_and(has_valid_input_syntax_utf16);
        // SAFETY: `out_valid` is non-null writable `u8`.
        unsafe { *out_valid = u8::from(valid) };
        Ok(())
    })
}

/// Frozen ABI 2.1 `vn_install_cleanup_has_valid_full_path_segments` UTF-16 shim.
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 shim matching M14_AppSetupUninstallBaselineTests.cs"
)]
pub extern "system" fn vn_install_cleanup_has_valid_full_path_segments(
    full_ptr: *const u16,
    full_len: i32,
    root_ptr: *const u16,
    root_len: i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_valid.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Both pointers are checked for null/alignment/positive length before dereference.
        let valid = match unsafe {
            (
                read_u16_slice(full_ptr, full_len),
                read_u16_slice(root_ptr, root_len),
            )
        } {
            (Some(full), Some(root)) => has_valid_full_path_segments_utf16(full, root),
            _ => false,
        };
        // SAFETY: `out_valid` is non-null writable `u8`.
        unsafe { *out_valid = u8::from(valid) };
        Ok(())
    })
}

/// Frozen ABI 2.1 `vn_setup_show_message` UTF-16 shim (`SetupDialogs.cpp` parity).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 shim matching M14_AppSetupUninstallBaselineTests.cs"
)]
pub extern "system" fn vn_setup_show_message(
    text: *const u16,
    text_length: i32,
    title: *const u16,
    title_length: i32,
    mode: i32,
    out_result: *mut i32,
) -> i32 {
    ffi_guard(|| {
        // Validate bounds BEFORE zeroing `*out_result` (`SetupDialogs.cpp:6-9`, `M14:411-412`).
        let max_len = i32::try_from(MAX_DIALOG_TEXT_LEN).unwrap_or(32_768);
        if text.is_null()
            || !text.is_aligned()
            || title.is_null()
            || !title.is_aligned()
            || out_result.is_null()
            || !out_result.is_aligned()
            || !(0..=max_len).contains(&text_length)
            || !(0..=max_len).contains(&title_length)
            || !(0..=2).contains(&mode)
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_result` is verified non-null and aligned.
        unsafe { *out_result = 0 };
        // SAFETY: Lengths are verified in `0..=32768` and pointers are non-null aligned.
        let text_u16 =
            unsafe { std::slice::from_raw_parts(text, usize::try_from(text_length).unwrap_or(0)) };
        // SAFETY: Same validated bounds for `title`.
        let title_u16 = unsafe {
            std::slice::from_raw_parts(title, usize::try_from(title_length).unwrap_or(0))
        };
        let button = show_message_utf16(text_u16, title_u16, mode).map_err(|ref e| to_status(e))?;
        // SAFETY: `out_result` is verified non-null and aligned.
        unsafe { *out_result = button };
        Ok(())
    })
}
