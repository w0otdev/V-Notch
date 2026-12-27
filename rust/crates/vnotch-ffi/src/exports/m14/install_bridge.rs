//! Synchronous install bridge for caller-supplied registration and presentation callbacks.
use super::pods::{read_utf8, write_out};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::sys::fs::Win32ReparseInspector;
use crate::sys::setup_fs::{copy_file_with_retry, is_network_drive, restore_backup_clear_readonly};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use vnotch_core::setup::install::{
    InstallRequest, SetupInstallHost, SetupInstallOptions, SetupProgress, execute_install,
};
use vnotch_core::{VnCoreError, seam::FileReparseInspector};

/// Caller must retain the callback until the synchronous export returns, and catch managed exceptions.
pub type InstallCallback = unsafe extern "system" fn(u32, *const u8, u32) -> i32;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    options: SetupInstallOptions,
    recovery_root: Option<String>,
}

struct Host<'a> {
    callback: InstallCallback,
    cancel: &'a AtomicBool,
}
impl Host<'_> {
    fn call(&self, op: u32, payload: &impl Serialize) -> Result<(), VnCoreError> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(VnCoreError::Cancelled);
        }
        let bytes = serde_json::to_vec(payload).map_err(|e| VnCoreError::Failure(e.to_string()))?;
        let len = u32::try_from(bytes.len())
            .map_err(|_| VnCoreError::LimitExceeded("callback payload"))?;
        // SAFETY: The caller retains this function pointer until the export returns; bytes live across the call.
        if unsafe { (self.callback)(op, bytes.as_ptr(), len) } != 0 {
            self.cancel.store(true, Ordering::Release);
            return Err(VnCoreError::Cancelled);
        }
        Ok(())
    }
}

impl SetupInstallHost for Host<'_> {
    fn inspector(&self) -> &dyn FileReparseInspector {
        &Win32ReparseInspector
    }
    fn is_network_drive(&self, root: &str) -> bool {
        is_network_drive(root)
    }
    fn stop_running_instances(&mut self) -> Result<(), VnCoreError> {
        self.call(0, &())
    }
    fn copy_file_with_retry(&mut self, src: &Path, dst: &Path) -> Result<(), VnCoreError> {
        copy_file_with_retry(src, dst, 5)
    }
    fn restore_backup_file(&mut self, saved: &Path, target: &Path) -> Result<(), VnCoreError> {
        restore_backup_clear_readonly(saved, target)
    }
    fn create_shortcuts(&mut self, exe: &Path, dir: &Path) -> Result<(), VnCoreError> {
        self.call(1, &(exe, dir))
    }
    fn configure_startup(&mut self, exe: &Path, start: bool) -> Result<(), VnCoreError> {
        self.call(2, &(exe, start))
    }
    fn register_uninstall(&mut self, exe: &Path, dir: &Path) -> Result<(), VnCoreError> {
        self.call(3, &(exe, dir))
    }
    fn save_settings(&mut self, language: &str) -> Result<(), VnCoreError> {
        self.call(4, &language)
    }
}

/// Runs the same Rust transaction used by production setup with injectable registration callbacks.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_setup_install_with_callbacks(
    json: *const u8,
    len: u32,
    callback: Option<InstallCallback>,
    out_error: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        write_out(out_error, VnOwnedBytes::empty())?;
        let callback = callback.ok_or(VnStatus::InvalidArg)?;
        let config: Config =
            // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
            serde_json::from_str(unsafe { read_utf8(json, len) }?).map_err(|_| VnStatus::InvalidArg)?;
        run(config, callback, out_error)
    })
}

fn run(
    config: Config,
    callback: InstallCallback,
    out_error: *mut VnOwnedBytes,
) -> Result<(), VnStatus> {
    let cancel = AtomicBool::new(false);
    let root = config
        .recovery_root
        .map_or_else(|| std::env::temp_dir().join("V-Notch"), PathBuf::from);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let recovery = root.join(format!("{}-{stamp}.recovery", std::process::id()));
    let _lease = crate::sys::app_file_cleanup::CleanupLease::acquire(&recovery)
        .map_err(|e| VnStatus::from(&e))?;
    let request = InstallRequest {
        options: &config.options,
        recovery_dir: &recovery,
        cancel: Some(&cancel),
    };
    let mut host = Host {
        callback,
        cancel: &cancel,
    };
    let progress = Host {
        callback,
        cancel: &cancel,
    };
    let result = execute_install(&request, &mut host, &mut |value: SetupProgress| {
        let _ = progress.call(5, &value);
    });
    report_result(result.map(|_| ()), out_error)
}

fn report_result(
    result: Result<(), VnCoreError>,
    out_error: *mut VnOwnedBytes,
) -> Result<(), VnStatus> {
    if let Err(error) = result {
        let status = VnStatus::from(&error);
        let message = error.to_string();
        let kind = if message.contains("Source directory not found:") {
            "directory"
        } else if message.contains("Source executable not found:") {
            "file"
        } else if status == VnStatus::InvalidArg {
            "argument"
        } else {
            "io"
        };
        let payload = serde_json::json!({"kind": kind, "message": message}).to_string();
        write_out(
            out_error,
            VnOwnedBytes::from_string(payload).map_err(|_| VnStatus::Fail)?,
        )?;
        return Err(status);
    }
    Ok(())
}
