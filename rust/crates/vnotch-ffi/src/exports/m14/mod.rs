//! M14 App Bootstrap, Setup, and Uninstall FFI exports (ABI 2.2 coarse API).

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" FFI export validates pointer nullness, lengths, and alignment inside ffi_guard"
)]

mod install_bridge;
mod uninstall_bridge;
pub use uninstall_bridge::*;
mod pods;
pub use install_bridge::*;

use std::path::{Path, PathBuf};

use serde::Deserialize;
use vnotch_core::VnCoreError;
use vnotch_core::security::paths::{
    SafeDeleteMode, migrate_legacy_local_data, paths_overlap, safe_delete_path,
};
use vnotch_core::setup::claude_cleanup::remove_claude_usage_bridge;
use vnotch_core::setup::cleanup::{
    CleanupSweepRequest, plan_install_cleanup, remove_installed_app_files, remove_runtime_logs,
    remove_temp_installer_artifacts,
};
use vnotch_core::setup::cli::{parse_cli_full, parse_cli_summary};
use vnotch_core::setup::install::SetupInstallOptions;
use vnotch_core::setup::manifest::{read_manifest_from_dir, validate_manifest_entry_utf8};
use vnotch_core::setup::paths::{
    requires_admin_for_install_path, validate_directory, validate_install_directory,
};
use vnotch_core::setup::uninstall::{
    SetupWizardMode, UninstallStepHost, build_setup_wizard_model, execute_uninstall_cleanup_steps,
};
use vnotch_core::setup::{APP_NAME, PROCESS_EXIT_TIMEOUT_MS};

pub use pods::{
    VnCliDecision, VnCliParseRequest, VnDialogModelRequest, VnManifestEntryRef, VnSessionInitPod,
    VnSetupProgressPod,
};
use pods::{ensure_out_ptr, read_opt_utf8, read_req, read_utf8, to_status, write_out};

use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::sys::app_file_cleanup::{
    execute_cleanup_sweep, is_safe_cleanup_path, manage_cleanup_lease,
};
use crate::sys::app_session::{AppSession, AppSessionEvent};
use crate::sys::fs::Win32ReparseInspector;
use crate::sys::setup_fs::{
    Win32AtomicVerifyDeleter, is_network_drive, is_running_as_administrator,
    query_known_setup_folders,
};
use crate::sys::setup_reg::{
    remove_startup_registration, remove_uninstall_registration, select_default_install_dir,
};
use crate::sys::setup_shell::{remove_shortcuts, stop_running_vnotch_instances};

const MAX_DRAIN_EVENTS: usize = 512;

/// Creates the root `AppSession` handle (`vn_session_create`).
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

/// Signals shutdown and tears down `AppSession` (`vn_session_destroy`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_session_destroy(session: i64) -> i32 {
    ffi_guard(|| {
        let _ = AppSession::destroy(session);
        Ok(())
    })
}

/// Drains queued [`AppSessionEvent`] items as UTF-8 JSON into `out_buf` (`vn_events_drain`).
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

/// Parses CLI arguments and executable path (`vn_app_parse_cli`).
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
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let proc_path =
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

/// Migrates legacy `%LOCALAPPDATA%\VNotch` into `%LOCALAPPDATA%\V-Notch` (`vn_app_migrate_legacy_data`).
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

/// Probes HKCU/HKLM registry keys and returns the default install directory (`vn_setup_select_install_dir`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_setup_select_install_dir(out_dir_utf8: *mut VnOwnedBytes) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_dir_utf8)?;
        write_out(out_dir_utf8, VnOwnedBytes::empty())?;
        let dir = select_default_install_dir();
        write_out(
            out_dir_utf8,
            VnOwnedBytes::from_string(dir).map_err(|ref e| to_status(e))?,
        )
    })
}

/// Validates and normalizes a setup/cleanup directory (`vn_setup_validate_install_dir`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_setup_validate_install_dir(
    dir_utf8: *const u8,
    dir_len: u32,
    validation_mode: u32,
    out_normalized_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_normalized_utf8)?;
        write_out(out_normalized_utf8, VnOwnedBytes::empty())?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let dir = unsafe { read_utf8(dir_utf8, dir_len) }?;
        let normalized = match validation_mode {
            0 => validate_directory(dir, &Win32ReparseInspector, &is_network_drive),
            1 => validate_install_directory(dir, &Win32ReparseInspector, &is_network_drive),
            _ => return Err(VnStatus::InvalidArg),
        }
        .map_err(|ref e| to_status(e))?;
        write_out(
            out_normalized_utf8,
            VnOwnedBytes::from_string(normalized).map_err(|ref e| to_status(e))?,
        )
    })
}

/// Checks whether `dir_utf8` requires elevation and whether current process is elevated (`vn_setup_requires_admin`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_setup_requires_admin(
    dir_utf8: *const u8,
    dir_len: u32,
    out_requires_admin: *mut u8,
    out_is_admin: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_requires_admin)?;
        ensure_out_ptr(out_is_admin)?;
        write_out(out_requires_admin, 0)?;
        write_out(out_is_admin, 0)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let dir = unsafe { read_utf8(dir_utf8, dir_len) }?;
        if dir.trim().is_empty() {
            return Err(VnStatus::InvalidArg);
        }
        let folders = query_known_setup_folders();
        let protected = [
            folders.windows.as_str(),
            folders.program_files.as_str(),
            folders.program_files_x86.as_str(),
            folders.program_data.as_str(),
        ];
        write_out(
            out_requires_admin,
            u8::from(requires_admin_for_install_path(dir, &protected)),
        )?;
        write_out(out_is_admin, u8::from(is_running_as_administrator()))
    })
}

/// Validates a UTF-8 `(rel_path, sha256)` manifest entry (`vn_setup_validate_manifest_entry_utf8`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_setup_validate_manifest_entry_utf8(
    entry: *const VnManifestEntryRef,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_valid)?;
        write_out(out_valid, 0)?;
        let item = read_req(entry)?;
        let (Ok(rel), Ok(sha)) = (
            // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
            unsafe { read_utf8(item.rel_path_utf8, item.rel_path_len) },
            // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
            unsafe { read_utf8(item.sha256_utf8, item.sha256_len) },
        ) else {
            return Ok(());
        };
        write_out(out_valid, u8::from(validate_manifest_entry_utf8(rel, sha)))
    })
}

/// Plans installation directory cleanup without spawning subprocesses (`vn_setup_plan_cleanup`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_setup_plan_cleanup(
    install_dir_utf8: *const u8,
    dir_len: u32,
    out_plan_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_plan_json)?;
        write_out(out_plan_json, VnOwnedBytes::empty())?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let dir = unsafe { read_utf8(install_dir_utf8, dir_len) }?;
        let temp_dir = std::env::temp_dir();
        let plan = plan_install_cleanup(
            Path::new(dir),
            Some(&temp_dir),
            &Win32ReparseInspector,
            &is_network_drive,
        )
        .map_err(|ref e| to_status(e))?;
        let json = serde_json::to_string(&plan).map_err(|_| VnStatus::Fail)?;
        write_out(
            out_plan_json,
            VnOwnedBytes::from_string(json).map_err(|ref e| to_status(e))?,
        )
    })
}

/// Starts an async setup installation job on `session` (`vn_setup_execute_install`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_setup_execute_install(
    session: i64,
    options_json_utf8: *const u8,
    options_len: u32,
    out_job_id: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_job_id)?;
        write_out(out_job_id, 0)?;
        let Some(lease) = AppSession::acquire(session) else {
            return Err(VnStatus::InvalidArg);
        };
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let raw = unsafe { read_utf8(options_json_utf8, options_len) }?;
        let options: SetupInstallOptions =
            serde_json::from_str(raw).map_err(|_| VnStatus::InvalidArg)?;
        let job_id = lease
            .start_install_job(options)
            .map_err(|ref e| to_status(e))?;
        write_out(out_job_id, job_id)
    })
}

/// Requests cooperative cancellation of a live install job (`vn_setup_cancel_install`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_setup_cancel_install(session: i64, job_id: u64) -> i32 {
    ffi_guard(|| {
        let Some(lease) = AppSession::acquire(session) else {
            return Err(VnStatus::InvalidArg);
        };
        let _ = lease.cancel_install_job(job_id);
        Ok(())
    })
}

/// Runs the 7-step uninstall cleanup pipeline (excluding self-delete spawn) (`vn_setup_execute_uninstall_steps`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_setup_execute_uninstall_steps(
    install_dir_utf8: *const u8,
    dir_len: u32,
    out_has_warnings: *mut u8,
    out_errors_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_has_warnings)?;
        ensure_out_ptr(out_errors_json)?;
        write_out(out_has_warnings, 0)?;
        write_out(out_errors_json, VnOwnedBytes::empty())?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let dir = unsafe { read_utf8(install_dir_utf8, dir_len) }?;
        let mut host = Win32UninstallStepsHost;
        let outcome = execute_uninstall_cleanup_steps(dir, &mut host);
        write_out(out_has_warnings, u8::from(!outcome.warnings.is_empty()))?;
        let json = serde_json::to_string(&outcome.warnings).map_err(|_| VnStatus::Fail)?;
        write_out(
            out_errors_json,
            VnOwnedBytes::from_string(json).map_err(|ref e| to_status(e))?,
        )?;
        if outcome.succeeded {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct WizardModelContext {
    is_upgrade: bool,
    is_auto_update: bool,
}

/// Builds a setup wizard/dialog view model JSON (`vn_setup_build_dialog_model`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_setup_build_dialog_model(
    session: i64,
    req: *const VnDialogModelRequest,
    out_model_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_model_json)?;
        write_out(out_model_json, VnOwnedBytes::empty())?;
        let parsed = read_req(req)?;
        if parsed.dialog_kind != 0 {
            return Err(VnStatus::InvalidArg);
        }
        if session != 0 && AppSession::acquire(session).is_none() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let ctx_str = unsafe { read_opt_utf8(parsed.context_json_utf8, parsed.context_len) }?;
        let ctx = match ctx_str {
            Some(s) if !s.trim().is_empty() => {
                serde_json::from_str::<WizardModelContext>(s).map_err(|_| VnStatus::InvalidArg)?
            }
            _ => WizardModelContext::default(),
        };
        let mode = if ctx.is_auto_update {
            SetupWizardMode::AutoUpdate
        } else if ctx.is_upgrade {
            SetupWizardMode::Upgrade
        } else {
            SetupWizardMode::Fresh
        };
        let model = build_setup_wizard_model(mode);
        let json = serde_json::to_string(&model).map_err(|_| VnStatus::Fail)?;
        write_out(
            out_model_json,
            VnOwnedBytes::from_string(json).map_err(|ref e| to_status(e))?,
        )
    })
}

/// Reads and validates `installed-files.json` from `dir_utf8` as UTF-8 JSON (`vn_setup_read_manifest`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_setup_read_manifest(
    dir_utf8: *const u8,
    dir_len: u32,
    out_entries_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_entries_json)?;
        write_out(out_entries_json, VnOwnedBytes::empty())?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let dir = unsafe { read_utf8(dir_utf8, dir_len) }?;
        let entries = read_manifest_from_dir(Path::new(dir), &Win32ReparseInspector)
            .map_err(|ref e| to_status(e))?;
        let json = serde_json::to_string(&entries).map_err(|_| VnStatus::Fail)?;
        write_out(
            out_entries_json,
            VnOwnedBytes::from_string(json).map_err(|ref e| to_status(e))?,
        )
    })
}

/// Runs one native install-cleanup action (`0 = RuntimeLogs`, `1 = TempArtifacts`, `2 = InstalledAppFiles`) (`vn_setup_cleanup_action`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_setup_cleanup_action(op: u32, dir_utf8: *const u8, dir_len: u32) -> i32 {
    ffi_guard(|| {
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let opt_dir = unsafe { read_opt_utf8(dir_utf8, dir_len) }?;
        match op {
            0 => {
                let d = opt_dir.unwrap_or("");
                remove_runtime_logs(Path::new(d), &Win32ReparseInspector, &is_network_drive)
                    .map_err(|ref e| to_status(e))
            }
            1 => {
                let root = match opt_dir {
                    Some(s) if !s.trim().is_empty() => PathBuf::from(s),
                    _ => std::env::temp_dir(),
                };
                remove_temp_installer_artifacts(&root, &Win32ReparseInspector)
                    .map_err(|ref e| to_status(e))
            }
            2 => {
                let d = opt_dir.unwrap_or("");
                remove_installed_app_files(
                    Path::new(d),
                    &Win32ReparseInspector,
                    &is_network_drive,
                    &Win32AtomicVerifyDeleter,
                )
                .map(|_| ())
                .map_err(|ref e| to_status(e))
            }
            _ => Err(VnStatus::InvalidArg),
        }
    })
}

/// Acquires, releases, or queries an active cleanup path protection lease (`vn_app_file_cleanup_lease_v2`).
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

/// Checks whether `(rel_path_utf8=root, sha256_utf8=path)` is a reparse-free path inside `root` (`vn_app_file_cleanup_is_safe_path_v2`).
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

/// Executes a bounded policy cleanup sweep in native Rust (`vn_app_file_cleanup_sweep_v2`).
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

struct Win32UninstallStepsHost;

impl UninstallStepHost for Win32UninstallStepsHost {
    fn validate_cleanup_preflight(&mut self, install_dir: &str) -> Result<(), VnCoreError> {
        let _ = plan_install_cleanup(
            Path::new(install_dir),
            None,
            &Win32ReparseInspector,
            &is_network_drive,
        )?;
        Ok(())
    }

    fn stop_running_instances(&mut self) -> Result<(), VnCoreError> {
        stop_running_vnotch_instances(PROCESS_EXIT_TIMEOUT_MS)
    }

    fn remove_startup(&mut self) -> Result<(), VnCoreError> {
        remove_startup_registration()
    }

    fn remove_uninstall_registry(&mut self) -> Result<(), VnCoreError> {
        remove_uninstall_registration()
    }

    fn remove_shortcuts(&mut self) -> Result<(), VnCoreError> {
        remove_shortcuts()
    }

    fn remove_app_data(&mut self, install_dir: &str) -> Result<(), VnCoreError> {
        let folders = query_known_setup_folders();
        let mut first_err: Option<VnCoreError> = None;
        capture_first_err(&mut first_err, remove_app_data_trees(install_dir, &folders));
        capture_first_err(&mut first_err, remove_claude_bridge_m14(&folders));
        capture_first_err(
            &mut first_err,
            remove_runtime_logs(
                Path::new(install_dir),
                &Win32ReparseInspector,
                &is_network_drive,
            ),
        );
        capture_first_err(
            &mut first_err,
            remove_temp_installer_artifacts(Path::new(&folders.temp_dir), &Win32ReparseInspector),
        );
        first_err.map_or(Ok(()), Err)
    }

    fn schedule_directory_cleanup(&mut self, install_dir: &str) -> Result<(), VnCoreError> {
        // When invoked via `VNotch.Native.dll`, validate path only; standalone `vnotch-uninstall`
        // performs detached worker spawn directly via `sys::setup_shell::spawn_cleanup_worker`.
        let _ = validate_directory(install_dir, &Win32ReparseInspector, &is_network_drive)?;
        Ok(())
    }
}

fn capture_first_err(first: &mut Option<VnCoreError>, res: Result<(), VnCoreError>) {
    if first.is_none()
        && let Err(err) = res
    {
        *first = Some(err);
    }
}

fn remove_claude_bridge_m14(
    folders: &crate::sys::setup_fs::KnownSetupFolders,
) -> Result<(), VnCoreError> {
    let claude_dir = std::env::var_os("CLAUDE_CONFIG_DIR").map_or_else(
        || Path::new(&folders.user_profile).join(".claude"),
        PathBuf::from,
    );
    let claude_str = claude_dir.to_string_lossy();
    if claude_str.starts_with("\\\\") || claude_str.starts_with("//") {
        return Ok(());
    }
    let allowed_unc = [
        folders.local_app_data.clone(),
        folders.roaming_app_data.clone(),
        folders.user_profile.clone(),
    ];
    remove_claude_usage_bridge(
        &Path::new(&folders.local_app_data)
            .join(APP_NAME)
            .join("ai-usage"),
        &claude_dir.join("settings.json"),
        &allowed_unc,
        &Win32ReparseInspector,
    )
    .map(|_| ())
}

fn remove_app_data_trees(
    install_dir: &str,
    folders: &crate::sys::setup_fs::KnownSetupFolders,
) -> Result<(), VnCoreError> {
    let allowed_unc = [
        folders.roaming_app_data.clone(),
        folders.local_app_data.clone(),
        Path::new(&folders.local_app_data)
            .join("VNotch")
            .to_string_lossy()
            .into_owned(),
    ];
    let mut first_err: Option<VnCoreError> = None;
    for dir in [
        Path::new(&folders.roaming_app_data).join(APP_NAME),
        Path::new(&folders.local_app_data).join(APP_NAME),
        Path::new(&folders.local_app_data).join("VNotch"),
    ] {
        let dir_str = dir.to_string_lossy();
        if !paths_overlap(&dir_str, install_dir) {
            capture_first_err(
                &mut first_err,
                safe_delete_path(
                    &dir,
                    SafeDeleteMode::Directory,
                    &allowed_unc,
                    &Win32ReparseInspector,
                ),
            );
        }
    }
    first_err.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use std::ptr::null;

    use crate::abi::vn_free_bytes;

    use super::*;

    #[test]
    fn miri_cli_parse_ffi_roundtrip() {
        let argv = br#"["--setup-source=D:\\pkg","/S"]"#;
        let proc_path = br"C:\Apps\V-Notch\V-Notch.exe";
        let req = VnCliParseRequest {
            argv_json_utf8: argv.as_ptr(),
            process_path_utf8: proc_path.as_ptr(),
            argv_json_len: u32::try_from(argv.len()).unwrap(),
            process_path_len: u32::try_from(proc_path.len()).unwrap(),
        };
        let mut decision = VnCliDecision::default();
        let mut owned = VnOwnedBytes::empty();
        assert_eq!(
            vn_app_parse_cli(&raw const req, &raw mut decision, &raw mut owned),
            VnStatus::Ok as i32
        );
        assert_eq!(decision.mode, 1);
        assert_eq!(decision.is_silent, 1);
        assert_eq!(decision.has_setup_source, 1);
        assert_eq!(vn_free_bytes(owned.ptr, owned.len), VnStatus::Ok as i32);
    }

    #[test]
    fn miri_manifest_and_wizard_model_ffi_roundtrip() {
        let sha = b"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let rel = b"sub/app.dll";
        let entry = VnManifestEntryRef {
            rel_path_utf8: rel.as_ptr(),
            sha256_utf8: sha.as_ptr(),
            rel_path_len: u32::try_from(rel.len()).unwrap(),
            sha256_len: u32::try_from(sha.len()).unwrap(),
        };
        let mut valid = 0u8;
        assert_eq!(
            vn_setup_validate_manifest_entry_utf8(&raw const entry, &raw mut valid),
            VnStatus::Ok as i32
        );
        assert_eq!(valid, 1);

        let ctx = br#"{"isUpgrade":true,"isAutoUpdate":false}"#;
        let dlg_req = VnDialogModelRequest {
            context_json_utf8: ctx.as_ptr(),
            context_len: u32::try_from(ctx.len()).unwrap(),
            dialog_kind: 0,
        };
        let mut model_bytes = VnOwnedBytes::empty();
        assert_eq!(
            vn_setup_build_dialog_model(0, &raw const dlg_req, &raw mut model_bytes),
            VnStatus::Ok as i32
        );
        assert!(model_bytes.len > 0);
        assert_eq!(
            vn_free_bytes(model_bytes.ptr, model_bytes.len),
            VnStatus::Ok as i32
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn session_create_drain_and_destroy_roundtrip() {
        let init = VnSessionInitPod {
            notify_hwnd: 0,
            wake_msg: 0,
            reserved: 0,
        };
        let mut session = 0i64;
        assert_eq!(
            vn_session_create(&raw const init, null(), 0, &raw mut session),
            VnStatus::Ok as i32
        );
        assert!(session > 0);
        let mut buf = [0u8; 256];
        let mut written = 0u32;
        assert_eq!(
            vn_events_drain(session, buf.as_mut_ptr(), 256, &raw mut written),
            VnStatus::Ok as i32
        );
        assert!(written >= 2);
        assert_eq!(vn_session_destroy(session), VnStatus::Ok as i32);
    }
}

mod maintenance_abi;
pub use maintenance_abi::*;

mod setup_utilities;
pub use setup_utilities::*;
