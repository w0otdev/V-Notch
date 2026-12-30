use super::pods::{
    VnCliDecision, VnCliParseRequest, VnManifestEntryRef, VnSessionInitPod, ensure_out_ptr,
    read_opt_utf8, read_req, read_utf8, to_status, write_out,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::sys::app_file_cleanup::{
    execute_cleanup_sweep, is_safe_cleanup_path, manage_cleanup_lease,
};
use crate::sys::app_session::{AppSession, AppSessionEvent};
use crate::sys::fs::Win32ReparseInspector;
use crate::sys::setup_fs::query_known_setup_folders;
use std::path::PathBuf;
use vnotch_core::security::paths::migrate_legacy_local_data;
use vnotch_core::setup::cleanup::CleanupSweepRequest;
use vnotch_core::setup::cli::{parse_cli_full, parse_cli_summary};

const MAX_DRAIN_EVENTS: usize = 512;

/// Creates a session with the supplied notification window, wake message, and optional JSON configuration.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_session_create(
    init: *const VnSessionInitPod,
    init_json_utf8: *const u8,
    init_json_len: u32,
    out_session: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_session)?;
        write_out(out_session, 0)?;
        let pod = read_req(init)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let init_json = unsafe { read_opt_utf8(init_json_utf8, init_json_len) }?;
        let hwnd = isize::try_from(pod.notify_hwnd.cast_signed()).unwrap_or(0);
        let handle =
            AppSession::create(hwnd, pod.wake_msg, init_json).map_err(|ref e| to_status(e))?;
        write_out(out_session, handle)
    })
}

/// Releases the application session identified by the handle.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_session_destroy(session: i64) -> i32 {
    ffi_guard(|| {
        let _ = AppSession::destroy(session);
        Ok(())
    })
}

/// Drains up to 512 session events as JSON. The required byte count is reported even when the buffer is too small.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_events_drain(
    session: i64,
    out_buf: *mut u8,
    cap: u32,
    out_written: *mut u32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_written)?;
        write_out(out_written, 0)?;
        let Some(lease) = AppSession::acquire(session) else {
            return Err(VnStatus::InvalidArg);
        };
        let mut events: Vec<AppSessionEvent> = Vec::new();
        let _ = lease.drain_events(&mut events, MAX_DRAIN_EVENTS);
        let json = serde_json::to_vec(&events).map_err(|_| VnStatus::Fail)?;
        let required = u32::try_from(json.len()).map_err(|_| VnStatus::LimitExceeded)?;
        write_out(out_written, required)?;
        if cap < required {
            return Err(VnStatus::BufferTooSmall);
        }
        if required > 0 {
            if out_buf.is_null() {
                return Err(VnStatus::InvalidArg);
            }
            // SAFETY: `out_buf` is non-null with capacity `cap >= json.len()`.
            unsafe {
                std::ptr::copy_nonoverlapping(json.as_ptr(), out_buf, json.len());
            }
        }
        Ok(())
    })
}

/// Parses the command line into a startup decision and optionally returns the full arguments as JSON.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_app_parse_cli(
    req: *const VnCliParseRequest,
    out_decision: *mut VnCliDecision,
    out_parsed_args_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        let parsed_req = read_req(req)?;
        ensure_out_ptr(out_decision)?;
        write_out(out_decision, VnCliDecision::default())?;
        if !out_parsed_args_json.is_null() {
            write_out(out_parsed_args_json, VnOwnedBytes::empty())?;
        }
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let argv_json = unsafe { read_utf8(parsed_req.argv_json_utf8, parsed_req.argv_json_len) }?;
        let args = parse_cli_args_json(argv_json)?;
        let proc_path =
            // SAFETY: The caller keeps the optional UTF-8 buffer readable for its declared length throughout this call.
            unsafe { read_opt_utf8(parsed_req.process_path_utf8, parsed_req.process_path_len) }?;
        let summary = parse_cli_summary(&args, proc_path);
        write_out(
            out_decision,
            VnCliDecision {
                mode: summary.mode as u32,
                is_silent: u8::from(summary.is_silent()),
                has_setup_source: u8::from(summary.has_setup_source()),
                has_installer_path: u8::from(summary.has_installer_path()),
                reserved: 0,
            },
        )?;
        if !out_parsed_args_json.is_null() {
            let full = parse_cli_full(&args, proc_path);
            let json = serde_json::to_string(&full).map_err(|_| VnStatus::Fail)?;
            write_out(
                out_parsed_args_json,
                VnOwnedBytes::from_string(json).map_err(|ref e| to_status(e))?,
            )?;
        }
        Ok(())
    })
}

fn parse_cli_args_json(argv_json: &str) -> Result<Vec<String>, VnStatus> {
    if argv_json.trim().is_empty() {
        Ok(Vec::new())
    } else {
        serde_json::from_str(argv_json).map_err(|_| VnStatus::InvalidArg)
    }
}

/// Migrates legacy application data under the supplied root or the current local application data directory.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_app_migrate_legacy_data(
    local_appdata_override_utf8: *const u8,
    override_len: u32,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let override_str = unsafe { read_opt_utf8(local_appdata_override_utf8, override_len) }?;
        let base = match override_str {
            Some(s) if !s.trim().is_empty() => PathBuf::from(s),
            _ => PathBuf::from(query_known_setup_folders().local_app_data),
        };
        migrate_legacy_local_data(&base, &Win32ReparseInspector).map_err(|ref e| to_status(e))
    })
}

/// Acquires (0), releases (1), or queries (2) cleanup protection for a path.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_app_file_cleanup_lease_v2(
    op: u32,
    path_utf8: *const u8,
    path_len: u32,
    out_flag: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_flag)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let path = unsafe { read_utf8(path_utf8, path_len) }?;
        write_out(out_flag, u8::from(manage_cleanup_lease(op, path)))
    })
}

/// Checks whether the candidate path in the second field is safe to clean under the root in the first field.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_app_file_cleanup_is_safe_path_v2(
    pair: *const VnManifestEntryRef,
    out_safe: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_safe)?;
        let item = read_req(pair)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let root = unsafe { read_utf8(item.rel_path_utf8, item.rel_path_len) }?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let path = unsafe { read_utf8(item.sha256_utf8, item.sha256_len) }?;
        write_out(out_safe, u8::from(is_safe_cleanup_path(root, path)))
    })
}

/// Performs the requested cleanup sweep and reports the number of files and bytes deleted.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_app_file_cleanup_sweep_v2(
    req_json_utf8: *const u8,
    req_len: u32,
    out_files_deleted: *mut i32,
    out_bytes_deleted: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_files_deleted)?;
        ensure_out_ptr(out_bytes_deleted)?;
        write_out(out_files_deleted, 0)?;
        write_out(out_bytes_deleted, 0)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let raw = unsafe { read_utf8(req_json_utf8, req_len) }?;
        let req: CleanupSweepRequest =
            serde_json::from_str(raw).map_err(|_| VnStatus::InvalidArg)?;
        let (files, bytes) = execute_cleanup_sweep(&req);
        write_out(out_files_deleted, files)?;
        write_out(out_bytes_deleted, bytes)
    })
}
