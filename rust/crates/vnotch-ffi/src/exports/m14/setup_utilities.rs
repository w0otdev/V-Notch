//! Setup utility commands. System policy stays in native code, including test-injected registry roots.
use super::pods::{read_utf8, write_out};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::sys::fs::Win32ReparseInspector;
use crate::sys::setup_fs::is_network_drive;
use crate::sys::{setup_reg, setup_shell};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;
use vnotch_core::VnCoreError;

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase")]
enum Request {
    CleanupPrepare {
        directory: String,
        owner: u32,
    },
    CleanupSchedule {
        directory: String,
        owner: u32,
    },
    ReadDirectories {
        root: String,
    },
    SelectDirectory {
        candidates: Vec<Option<String>>,
        fallback: String,
    },
    InitialStartup {
        path: String,
    },
    ConfigureStartup {
        key: String,
        exe: String,
        start: bool,
    },
    RegisterUninstall {
        key: String,
        app: Option<String>,
        exe: String,
        directory: String,
        version: String,
    },
    RemoveRegistration {
        user: String,
        machine: String,
    },
    RemoveStartup {
        root: String,
    },
    InitializeSettings {
        path: String,
        language: String,
    },
    Launch {
        exe: String,
        directory: String,
        mode: String,
    },
    LaunchInstalled {
        directory: String,
        mode: String,
    },
    LaunchPlan {
        exe: String,
        directory: String,
        mode: String,
    },
    Staging {
        name: String,
    },
    ValidInstall {
        path: String,
    },
    Shortcut {
        path: String,
        target: String,
        directory: String,
    },
}

fn execute(request: Request) -> Result<Value, VnCoreError> {
    use crate::sys::setup_launch;
    match request {
        Request::Launch {
            exe,
            directory,
            mode,
        } => Ok(json!(setup_launch::launch(&exe, &directory, &mode)?)),
        Request::LaunchInstalled { directory, mode } => {
            Ok(json!(setup_launch::launch_installed(&directory, &mode)?))
        }
        Request::LaunchPlan {
            exe,
            directory,
            mode,
        } => Ok(json!(setup_launch::plan(&exe, &directory, &mode)?)),
        Request::Staging { name } => setup_launch::staging(&name),
        other => execute_location(other),
    }
}
fn execute_location(request: Request) -> Result<Value, VnCoreError> {
    use crate::sys::setup_cleanup_worker;
    match request {
        Request::ValidInstall { path } => Ok(json!(valid_install(&path))),
        Request::CleanupPrepare { directory, owner } => {
            Ok(json!(setup_cleanup_worker::prepare(&directory, owner)?))
        }
        Request::CleanupSchedule { directory, owner } => {
            changed(setup_cleanup_worker::schedule(&directory, owner))
        }
        Request::ReadDirectories { root } => Ok(json!(setup_reg::read_install_directories(&root)?)),
        Request::SelectDirectory {
            candidates,
            fallback,
        } => Ok(select_directory(&candidates, &fallback)),
        Request::InitialStartup { path } => Ok(json!(setup_reg::initial_startup_preference(
            Path::new(&path)
        ))),
        other => execute_registration(other),
    }
}
fn valid_install(path: &str) -> bool {
    vnotch_core::setup::paths::validate_directory(path, &Win32ReparseInspector, &is_network_drive)
        .is_ok()
        && Path::new(path)
            .join(vnotch_core::setup::APP_EXE_NAME)
            .is_file()
}
fn select_directory(candidates: &[Option<String>], fallback: &str) -> Value {
    let refs: Vec<_> = candidates.iter().map(Option::as_deref).collect();
    json!(vnotch_core::setup::paths::select_install_directory(
        &refs,
        fallback,
        &Win32ReparseInspector,
        &is_network_drive
    ))
}
fn execute_registration(request: Request) -> Result<Value, VnCoreError> {
    let result = match request {
        Request::ConfigureStartup { key, exe, start } => {
            setup_reg::configure_named_startup(&key, Path::new(&exe), start)
        }
        Request::RegisterUninstall {
            key,
            app,
            exe,
            directory,
            version,
        } => setup_reg::register_named_uninstall(
            (&key, app.as_deref()),
            Path::new(&exe),
            Path::new(&directory),
            &version,
        ),
        Request::RemoveRegistration { user, machine } => {
            setup_reg::remove_named_registration(&user, &machine)
        }
        Request::RemoveStartup { root } => setup_reg::remove_named_startup(&root),
        other => return execute_files(other),
    };
    changed(result)
}
fn execute_files(request: Request) -> Result<Value, VnCoreError> {
    let result = match request {
        Request::InitializeSettings { path, language } => {
            vnotch_core::setup::install::initialize_settings_file(Path::new(&path), &language)
        }
        Request::Shortcut {
            path,
            target,
            directory,
        } => setup_shell::create_single_shortcut(
            Path::new(&path),
            Path::new(&target),
            Path::new(&directory),
        ),
        _ => Err(VnCoreError::InvalidArg("setup operation")),
    };
    changed(result)
}
fn changed(result: Result<(), VnCoreError>) -> Result<Value, VnCoreError> {
    result.map(|()| json!(true))
}

/// Executes a setup utility with a serialized response.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_setup_utility(json: *const u8, len: u32, out: *mut VnOwnedBytes) -> i32 {
    ffi_guard(|| {
        write_out(out, VnOwnedBytes::empty())?;
        if len > 65536 {
            return Err(VnStatus::LimitExceeded);
        }
        let request =
            // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
            serde_json::from_str(unsafe { read_utf8(json, len) }?).map_err(|_| VnStatus::InvalidArg)?;
        let value = execute(request).map_err(|e| VnStatus::from(&e))?;
        write_out(
            out,
            VnOwnedBytes::from_string(value.to_string()).map_err(|_| VnStatus::Fail)?,
        )
    })
}

/// The callback must remain alive during the synchronous call and may not unwind.
pub type CopyDelayCallback = unsafe extern "system" fn(u32) -> i32;

/// Copies using the production retry policy with an optional delay adapter.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_setup_copy_retry(
    json: *const u8,
    len: u32,
    callback: Option<CopyDelayCallback>,
    out_error: *mut u32,
) -> i32 {
    #[derive(Deserialize)]
    struct Request {
        source: String,
        destination: String,
        retries: usize,
    }
    ffi_guard(|| {
        write_out(out_error, 0)?;
        let request: Request =
            // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
            serde_json::from_str(unsafe { read_utf8(json, len) }?).map_err(|_| VnStatus::InvalidArg)?;
        let result = crate::sys::setup_fs::copy_file_with_delay(
            Path::new(&request.source),
            Path::new(&request.destination),
            request.retries,
            &mut |ms| {
                if let Some(callback) = callback {
                    // SAFETY: Caller retains callback for this call and catches managed exceptions.
                    unsafe { callback(u32::try_from(ms).unwrap_or(u32::MAX)) == 0 }
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                    true
                }
            },
        );
        write_out(out_error, result.err().unwrap_or(0))
    })
}

/// Runs verified cleanup after the owner exits from a detached copy of the module.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_setup_cleanup_detached(path: *const u16, len: u32, owner: u32) -> i32 {
    ffi_guard(|| {
        if path.is_null() || !path.is_aligned() || len == 0 || len > 32768 || owner == 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller provides the declared UTF-16 slice for the synchronous call.
        let directory =
            String::from_utf16(unsafe { std::slice::from_raw_parts(path, len as usize) })
                .map_err(|_| VnStatus::InvalidArg)?;
        crate::sys::setup_cleanup_worker::run(&directory, owner).map_err(|e| VnStatus::from(&e))
    })
}
