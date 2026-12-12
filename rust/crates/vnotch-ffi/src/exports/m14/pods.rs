//! Naturally aligned `#[repr(C)]` POD request/response structs and FFI read/write helpers for M14.

use std::mem::size_of;
use std::ptr;

use vnotch_core::VnCoreError;

use crate::abi::VnStatus;

/// Session creation descriptor (`16` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VnSessionInitPod {
    /// Target Win32 HWND for coalesced wakeup messages (`0` disables `PostMessageW`).
    pub notify_hwnd: u64,
    /// Custom Win32 message ID (`0` uses `WM_VNOTCH_WAKE`).
    pub wake_msg: u32,
    /// Reserved zero padding.
    pub reserved: u32,
}
const _: () = assert!(size_of::<VnSessionInitPod>() == 16);

/// Compact CLI routing decision (`8` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VnCliDecision {
    /// Launch mode (`0=MainApp, 1=Setup, 2=AutoUpdate, 3=Uninstall, 4=PreviewQuota, 5=Restart`).
    pub mode: u32,
    /// `1` if `/S`, `/silent`, `--silent`, `/quiet`, or `--quiet` is present.
    pub is_silent: u8,
    /// `1` if a non-whitespace `--setup-source` argument was supplied.
    pub has_setup_source: u8,
    /// `1` if a non-whitespace `--installer-path` argument was supplied.
    pub has_installer_path: u8,
    /// Reserved zero padding.
    pub reserved: u8,
}
const _: () = assert!(size_of::<VnCliDecision>() == 8);

/// Setup install progress POD (`12` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VnSetupProgressPod {
    /// Completed file count.
    pub current_step: u32,
    /// Total payload file count.
    pub total_steps: u32,
    /// Non-zero when progress bar should render indeterminate.
    pub is_indeterminate: u8,
    /// Coarse stage (`0=StopApp..=7=Done`).
    pub stage_code: u8,
    /// Reserved zero padding.
    pub reserved: u16,
}
const _: () = assert!(size_of::<VnSetupProgressPod>() == 12);

/// Request struct for `vn_app_parse_cli` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnCliParseRequest {
    /// UTF-8 JSON array of CLI argument strings (`["--setup"]`).
    pub argv_json_utf8: *const u8,
    /// Optional UTF-8 executable path (`null`/`0` when omitted).
    pub process_path_utf8: *const u8,
    /// Byte length of `argv_json_utf8`.
    pub argv_json_len: u32,
    /// Byte length of `process_path_utf8`.
    pub process_path_len: u32,
}
const _: () = assert!(size_of::<VnCliParseRequest>() == 24);

/// Request struct for `vn_setup_validate_manifest_entry_utf8` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnManifestEntryRef {
    /// Relative payload path UTF-8 bytes.
    pub rel_path_utf8: *const u8,
    /// Expected 64-hex SHA-256 UTF-8 bytes.
    pub sha256_utf8: *const u8,
    /// Byte length of `rel_path_utf8`.
    pub rel_path_len: u32,
    /// Byte length of `sha256_utf8`.
    pub sha256_len: u32,
}
const _: () = assert!(size_of::<VnManifestEntryRef>() == 24);

/// Request struct for `vn_setup_build_dialog_model` (`16` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnDialogModelRequest {
    /// Optional UTF-8 JSON context (`{"isUpgrade":true,"isAutoUpdate":false}`).
    pub context_json_utf8: *const u8,
    /// Byte length of `context_json_utf8`.
    pub context_len: u32,
    /// Dialog kind (`0=SetupWizard`).
    pub dialog_kind: u32,
}
const _: () = assert!(size_of::<VnDialogModelRequest>() == 16);

pub(crate) fn to_status(err: &VnCoreError) -> VnStatus {
    VnStatus::from(err)
}

pub(crate) fn ensure_out_ptr<T>(out: *mut T) -> Result<(), VnStatus> {
    if out.is_null() || !out.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    Ok(())
}

pub(crate) fn read_req<T: Copy>(req: *const T) -> Result<T, VnStatus> {
    if req.is_null() || !req.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `req` is verified non-null and properly aligned for `T`.
    Ok(unsafe { ptr::read(req) })
}

///
/// # Safety
/// Non-empty input must be readable and immutable for the returned borrow lifetime.
pub(crate) unsafe fn read_utf8<'a>(ptr_u8: *const u8, len: u32) -> Result<&'a str, VnStatus> {
    if len == 0 {
        return Ok("");
    }
    if ptr_u8.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Caller guarantees `ptr_u8` is valid for `len` bytes across this call.
    let bytes = unsafe { std::slice::from_raw_parts(ptr_u8, len as usize) };
    std::str::from_utf8(bytes).map_err(|_| VnStatus::InvalidArg)
}

///
/// # Safety
/// Non-empty input must be readable and immutable for the returned borrow lifetime.
pub(crate) unsafe fn read_opt_utf8<'a>(
    ptr_u8: *const u8,
    len: u32,
) -> Result<Option<&'a str>, VnStatus> {
    if ptr_u8.is_null() {
        if len != 0 {
            return Err(VnStatus::InvalidArg);
        }
        return Ok(None);
    }
    // SAFETY: The caller guarantees readable, immutable input for the returned borrow lifetime.
    unsafe { read_utf8(ptr_u8, len) }.map(Some)
}

pub(crate) fn write_out<T>(out: *mut T, value: T) -> Result<(), VnStatus> {
    ensure_out_ptr(out)?;
    // SAFETY: `out` is verified non-null and aligned for `T`.
    unsafe { ptr::write(out, value) };
    Ok(())
}

#[cfg(test)]
mod utf8_tests {
    use super::*;

    #[test]
    fn utf8_reader_checks_empty_null_and_encoding() {
        // SAFETY: Rejected null inputs are never dereferenced; byte literals have static storage.
        unsafe {
            assert_eq!(read_utf8(std::ptr::null(), 0), Ok(""));
            assert_eq!(read_utf8(std::ptr::null(), 1), Err(VnStatus::InvalidArg));
            assert_eq!(read_utf8(b"\xff".as_ptr(), 1), Err(VnStatus::InvalidArg));
            assert_eq!(read_utf8(b"text".as_ptr(), 4), Ok("text"));
        }
    }
}
