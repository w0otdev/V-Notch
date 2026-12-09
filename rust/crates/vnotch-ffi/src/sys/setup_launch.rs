//! Validated setup launch plans and update staging paths.
use crate::sys::fs::Win32ReparseInspector;
use crate::sys::setup_fs::is_network_drive;
use serde::Serialize;
use std::os::windows::process::CommandExt;
use std::path::Path;
use vnotch_core::VnCoreError;
use vnotch_core::setup::{APP_EXE_NAME, UNINSTALLER_EXE_NAME};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LaunchPlan {
    file_name: String,
    arguments: Vec<String>,
    working_directory: String,
}

pub(crate) fn plan(exe: &str, directory: &str, mode: &str) -> Result<LaunchPlan, VnCoreError> {
    if exe.contains(['\0', '"']) || directory.contains('\0') {
        return Err(VnCoreError::InvalidArg("launch path"));
    }
    let arguments = match mode {
        "app" => vec![],
        "update" => vec!["--update".to_owned()],
        "uninstall" => vec![],
        "uninstallSilent" => vec!["/S".to_owned()],
        _ => return Err(VnCoreError::InvalidArg("launch mode")),
    };
    Ok(LaunchPlan {
        file_name: exe.to_owned(),
        arguments,
        working_directory: directory.to_owned(),
    })
}

pub(crate) fn launch(exe: &str, directory: &str, mode: &str) -> Result<bool, VnCoreError> {
    let plan = plan(exe, directory, mode)?;
    if !Path::new(&plan.file_name).is_file() {
        return Ok(false);
    }
    std::process::Command::new(&plan.file_name)
        .args(&plan.arguments)
        .current_dir(&plan.working_directory)
        .creation_flags(0x0800_0000)
        .spawn()
        .map_err(|e| VnCoreError::Failure(e.to_string()))?;
    Ok(true)
}

pub(crate) fn launch_installed(directory: &str, mode: &str) -> Result<bool, VnCoreError> {
    let directory = vnotch_core::setup::paths::validate_directory(
        directory,
        &Win32ReparseInspector,
        &is_network_drive,
    )?;
    let name = if mode == "app" {
        APP_EXE_NAME
    } else {
        UNINSTALLER_EXE_NAME
    };
    launch(
        &Path::new(&directory).join(name).to_string_lossy(),
        &directory,
        mode,
    )
}

pub(crate) fn staging(name: &str) -> Result<serde_json::Value, VnCoreError> {
    if name.is_empty()
        || name.contains("..")
        || name.chars().any(|c| c < ' ' || r#"<>:"/\|?*"#.contains(c))
    {
        return Err(VnCoreError::InvalidArg("Invalid installer file name"));
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let directory = std::env::temp_dir()
        .join("V-Notch")
        .join(format!("{}-{stamp}", std::process::id()));
    vnotch_core::security::paths::validate_delete_path(&directory, &[], &Win32ReparseInspector)?;
    Ok(serde_json::json!({"directory": directory, "path": directory.join(name)}))
}
