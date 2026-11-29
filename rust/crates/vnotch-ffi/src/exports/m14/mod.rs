//! M14 App Bootstrap, Setup, and Uninstall FFI exports (ABI 2.2 coarse API + 4 ABI 2.1 shims).

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" FFI export validates pointer nullness, lengths, and alignment inside ffi_guard"
)]

#[cfg(feature = "legacy-shims")]
mod legacy_shims;
mod pods;

use std::path::{Path, PathBuf};

use serde::Deserialize;
use vnotch_core::VnCoreError;
use vnotch_core::security::paths::{
    SafeDeleteMode, migrate_legacy_local_data, paths_overlap, safe_delete_path,
};
use vnotch_core::setup::claude_cleanup::remove_claude_usage_bridge;
use vnotch_core::setup::cleanup::{
    plan_install_cleanup, remove_runtime_logs, remove_temp_installer_artifacts,
};
use vnotch_core::setup::cli::{parse_cli_full, parse_cli_summary};
use vnotch_core::setup::install::SetupInstallOptions;
use vnotch_core::setup::manifest::validate_manifest_entry_utf8;
use vnotch_core::setup::paths::{
    requires_admin_for_install_path, validate_directory, validate_install_directory,
};
use vnotch_core::setup::uninstall::{
    SetupWizardMode, UninstallStepHost, build_setup_wizard_model, execute_uninstall_cleanup_steps,
};
use vnotch_core::setup::{APP_NAME, PROCESS_EXIT_TIMEOUT_MS};

#[cfg(feature = "legacy-shims")]
pub use legacy_shims::*;
pub use pods::{
    VnCliDecision, VnCliParseRequest, VnDialogModelRequest, VnManifestEntryRef, VnSessionInitPod,
    VnSetupProgressPod, VnShowMessageRequest,
};
use pods::{ensure_out_ptr, read_opt_utf8, read_req, read_utf8, to_status, write_out};

use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::sys::app_session::{AppSession, AppSessionEvent};
use crate::sys::fs::Win32ReparseInspector;
use crate::sys::setup_fs::{
    is_network_drive, is_running_as_administrator, query_known_setup_folders,
};
use crate::sys::setup_reg::{
    remove_startup_registration, remove_uninstall_registration, select_default_install_dir,
};
use crate::sys::setup_shell::{remove_shortcuts, stop_running_vnotch_instances};
use crate::sys::uninstall_ui::show_message_utf8;

const MAX_DRAIN_EVENTS: usize = 512;

/// Creates the root `AppSession` handle (`vn_session_create`).
#[unsafe(no_mangle)]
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
        let init_json = read_opt_utf8(init_json_utf8, init_json_len)?;
        let hwnd = isize::try_from(pod.notify_hwnd.cast_signed()).unwrap_or(0);
        let handle =
            AppSession::create(hwnd, pod.wake_msg, init_json).map_err(|ref e| to_status(e))?;
        write_out(out_session, handle)
    })
}

/// Signals shutdown and tears down `AppSession` (`vn_session_destroy`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_session_destroy(session: i64) -> i32 {
    ffi_guard(|| {
        let _ = AppSession::destroy(session);
        Ok(())
    })
}

/// Drains queued [`AppSessionEvent`] items as UTF-8 JSON into `out_buf` (`vn_events_drain`).
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
        let argv_json = read_utf8(parsed_req.argv_json_utf8, parsed_req.argv_json_len)?;
        let args: Vec<String> = if argv_json.trim().is_empty() {
            Vec::new()
        } else {
            serde_json::from_str(argv_json).map_err(|_| VnStatus::InvalidArg)?
        };
        let proc_path = read_opt_utf8(parsed_req.process_path_utf8, parsed_req.process_path_len)?;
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

/// Migrates legacy `%LOCALAPPDATA%\VNotch` into `%LOCALAPPDATA%\V-Notch` (`vn_app_migrate_legacy_data`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_app_migrate_legacy_data(
    local_appdata_override_utf8: *const u8,
    override_len: u32,
) -> i32 {
    ffi_guard(|| {
        let override_str = read_opt_utf8(local_appdata_override_utf8, override_len)?;
        let base = match override_str {
            Some(s) if !s.trim().is_empty() => PathBuf::from(s),
            _ => PathBuf::from(query_known_setup_folders().local_app_data),
        };
        migrate_legacy_local_data(&base, &Win32ReparseInspector).map_err(|ref e| to_status(e))
    })
}

/// Probes HKCU/HKLM registry keys and returns the default install directory (`vn_setup_select_install_dir`).
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
pub extern "system" fn vn_setup_validate_install_dir(
    dir_utf8: *const u8,
    dir_len: u32,
    validation_mode: u32,
    out_normalized_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_normalized_utf8)?;
        write_out(out_normalized_utf8, VnOwnedBytes::empty())?;
        let dir = read_utf8(dir_utf8, dir_len)?;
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
#[unsafe(no_mangle)]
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
        let dir = read_utf8(dir_utf8, dir_len)?;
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
#[unsafe(no_mangle)]
pub extern "system" fn vn_setup_validate_manifest_entry_utf8(
    entry: *const VnManifestEntryRef,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_valid)?;
        write_out(out_valid, 0)?;
        let item = read_req(entry)?;
        let (Ok(rel), Ok(sha)) = (
            read_utf8(item.rel_path_utf8, item.rel_path_len),
            read_utf8(item.sha256_utf8, item.sha256_len),
        ) else {
            return Ok(());
        };
        write_out(out_valid, u8::from(validate_manifest_entry_utf8(rel, sha)))
    })
}

/// Plans installation directory cleanup without spawning subprocesses (`vn_setup_plan_cleanup`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_setup_plan_cleanup(
    install_dir_utf8: *const u8,
    dir_len: u32,
    out_plan_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_plan_json)?;
        write_out(out_plan_json, VnOwnedBytes::empty())?;
        let dir = read_utf8(install_dir_utf8, dir_len)?;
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
#[unsafe(no_mangle)]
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
        let raw = read_utf8(options_json_utf8, options_len)?;
        let options: SetupInstallOptions =
            serde_json::from_str(raw).map_err(|_| VnStatus::InvalidArg)?;
        let job_id = lease
            .start_install_job(options)
            .map_err(|ref e| to_status(e))?;
        write_out(out_job_id, job_id)
    })
}

/// Requests cooperative cancellation of a live install job (`vn_setup_cancel_install`).
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
        let dir = read_utf8(install_dir_utf8, dir_len)?;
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
#[unsafe(no_mangle)]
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
        let ctx_str = read_opt_utf8(parsed.context_json_utf8, parsed.context_len)?;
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

/// Displays a native Win32 `MessageBoxW` from UTF-8 inputs (`vn_setup_show_message_utf8`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_setup_show_message_utf8(
    req: *const VnShowMessageRequest,
    out_result: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_result)?;
        write_out(out_result, 0)?;
        let parsed = read_req(req)?;
        let text = read_utf8(parsed.text_utf8, parsed.text_len)?;
        let title = read_utf8(parsed.title_utf8, parsed.title_len)?;
        let button = show_message_utf8(text, title, parsed.mode).map_err(|ref e| to_status(e))?;
        write_out(out_result, button)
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
        remove_uninstall_registration();
        Ok(())
    }

    fn remove_shortcuts(&mut self) -> Result<(), VnCoreError> {
        remove_shortcuts()
    }

    fn remove_app_data(&mut self, install_dir: &str) -> Result<(), VnCoreError> {
        let folders = query_known_setup_folders();
        remove_app_data_trees(install_dir, &folders);
        let claude_dir = std::env::var_os("CLAUDE_CONFIG_DIR").map_or_else(
            || Path::new(&folders.user_profile).join(".claude"),
            PathBuf::from,
        );
        let allowed_unc = [
            folders.local_app_data.clone(),
            folders.roaming_app_data.clone(),
            folders.user_profile.clone(),
            claude_dir.to_string_lossy().into_owned(),
        ];
        let _ = remove_claude_usage_bridge(
            &Path::new(&folders.local_app_data)
                .join(APP_NAME)
                .join("ai-usage"),
            &claude_dir.join("settings.json"),
            &allowed_unc,
            &Win32ReparseInspector,
        );
        let _ = remove_runtime_logs(
            Path::new(install_dir),
            &Win32ReparseInspector,
            &is_network_drive,
        );
        remove_temp_installer_artifacts(Path::new(&folders.temp_dir), &Win32ReparseInspector)
    }

    fn schedule_directory_cleanup(&mut self, install_dir: &str) -> Result<(), VnCoreError> {
        // When invoked via `VNotch.Native.dll`, validate path only; standalone `vnotch-uninstall`
        // performs detached worker spawn directly via `sys::setup_shell::spawn_cleanup_worker`.
        let _ = validate_directory(install_dir, &Win32ReparseInspector, &is_network_drive)?;
        Ok(())
    }
}

fn remove_app_data_trees(install_dir: &str, folders: &crate::sys::setup_fs::KnownSetupFolders) {
    let allowed_unc = [
        folders.roaming_app_data.clone(),
        folders.local_app_data.clone(),
        Path::new(&folders.local_app_data)
            .join("VNotch")
            .to_string_lossy()
            .into_owned(),
    ];
    for dir in [
        Path::new(&folders.roaming_app_data).join(APP_NAME),
        Path::new(&folders.local_app_data).join(APP_NAME),
        Path::new(&folders.local_app_data).join("VNotch"),
    ] {
        let dir_str = dir.to_string_lossy();
        if !paths_overlap(&dir_str, install_dir) {
            let _ = safe_delete_path(
                &dir,
                SafeDeleteMode::Directory,
                &allowed_unc,
                &Win32ReparseInspector,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ptr::{null, null_mut};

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

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn miri_legacy_show_message_preserves_out_result_on_invalid_args() {
        let text: Vec<u16> = "Confirm?".encode_utf16().collect();
        let title: Vec<u16> = "V-Notch".encode_utf16().collect();
        let mut res = 123i32;
        assert_eq!(
            vn_setup_show_message(
                null(),
                0,
                title.as_ptr(),
                i32::try_from(title.len()).unwrap(),
                0,
                &raw mut res
            ),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(res, 123);
        assert_eq!(
            vn_setup_show_message(
                text.as_ptr(),
                i32::try_from(text.len()).unwrap(),
                title.as_ptr(),
                i32::try_from(title.len()).unwrap(),
                3,
                &raw mut res
            ),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(res, 123);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn miri_legacy_manifest_shim_matches_contract() {
        let mut valid = 99u8;
        let exe: Vec<u16> = "V-Notch.exe".encode_utf16().collect();
        let sha: Vec<u16> = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
            .encode_utf16()
            .collect();
        assert_eq!(
            vn_install_cleanup_validate_manifest_entry(
                exe.as_ptr(),
                i32::try_from(exe.len()).unwrap(),
                sha.as_ptr(),
                64,
                &raw mut valid
            ),
            VnStatus::Ok as i32
        );
        assert_eq!(valid, 1);
        assert_eq!(
            vn_install_cleanup_validate_manifest_entry(
                exe.as_ptr(),
                i32::try_from(exe.len()).unwrap(),
                sha.as_ptr(),
                64,
                null_mut()
            ),
            VnStatus::InvalidArg as i32
        );
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn miri_legacy_path_shims_match_contract() {
        let mut valid = 99u8;
        let dir: Vec<u16> = r"C:\Apps\V-Notch".encode_utf16().collect();
        let root: Vec<u16> = r"C:\".encode_utf16().collect();
        assert_eq!(
            vn_install_cleanup_has_valid_input_syntax(
                dir.as_ptr(),
                i32::try_from(dir.len()).unwrap(),
                &raw mut valid
            ),
            VnStatus::Ok as i32
        );
        assert_eq!(valid, 1);
        assert_eq!(
            vn_install_cleanup_has_valid_full_path_segments(
                dir.as_ptr(),
                i32::try_from(dir.len()).unwrap(),
                root.as_ptr(),
                i32::try_from(root.len()).unwrap(),
                &raw mut valid
            ),
            VnStatus::Ok as i32
        );
        assert_eq!(valid, 1);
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
