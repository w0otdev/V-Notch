//! Standalone V-Notch uninstaller binary (`uninstall.exe`), zero `.NET` or `VNotch.Native.dll` deps.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), windows_subsystem = "windows")]

use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use serde_json::Value;
use vnotch_core::VnCoreError;
use vnotch_core::seam::FileReparseInspector as _;
use vnotch_core::security::paths::{
    SafeDeleteMode, is_directory_attr, is_reparse_point_attr, paths_overlap, safe_delete_path,
    validate_delete_path,
};
use vnotch_core::setup::claude_cleanup::remove_claude_usage_bridge;
use vnotch_core::setup::cleanup::{
    plan_install_cleanup, remove_installed_app_files, remove_runtime_logs,
    remove_temp_installer_artifacts,
};
use vnotch_core::setup::cli::is_silent_arg;
use vnotch_core::setup::paths::{requires_admin_for_install_path, validate_directory};
use vnotch_core::setup::{
    APP_NAME, CLEANUP_RETRY_ATTEMPTS, CLEANUP_RETRY_DELAY_MS, CLEANUP_WORKER_WAIT_PARENT_MS,
    PROCESS_EXIT_TIMEOUT_MS, random_token_hex_128,
};
use vnotch_rust::sys::cli_instance::current_exe_and_dir;
use vnotch_rust::sys::fs::Win32ReparseInspector;
use vnotch_rust::sys::setup_fs::{
    ELEVATED_DIR_SDDL, KnownSetupFolders, Win32AtomicVerifyDeleter, create_dir_with_sddl,
    is_network_drive, is_running_as_administrator, query_known_setup_folders,
    set_default_dll_directories_system32,
};
use vnotch_rust::sys::setup_reg::{remove_startup_registration, remove_uninstall_registration};
use vnotch_rust::sys::setup_shell::{
    remove_shortcuts, spawn_cleanup_worker, spawn_self_delete_cmd, stop_running_vnotch_instances,
    wait_for_process_exit,
};
use vnotch_rust::sys::uninstall_ui::{
    get_user_default_ui_language_code, show_uninstall_dialog_utf8,
};

const IDYES: i32 = 6;
const DELETE_ATTEMPTS: usize = 5;
const DELETE_RETRY_DELAY_MS: u64 = 250;

include!(concat!(env!("OUT_DIR"), "/uninstall_locales.rs"));

struct LocCatalog {
    active: &'static [(u16, u16); UNINSTALLER_KEYS.len()],
    fallback: &'static [(u16, u16); UNINSTALLER_KEYS.len()],
}

impl LocCatalog {
    fn lookup_lang(code: &str) -> Option<&'static [(u16, u16); UNINSTALLER_KEYS.len()]> {
        UNINSTALL_LOCALES
            .iter()
            .find(|(lang, _)| *lang == code)
            .map(|(_, entries)| entries)
    }

    fn load(lang: &str) -> Self {
        static EMPTY: [(u16, u16); UNINSTALLER_KEYS.len()] = [(0, 0); UNINSTALLER_KEYS.len()];
        let fallback = Self::lookup_lang("en").unwrap_or(&EMPTY);
        let lower = lang.to_ascii_lowercase();
        let base = lower.split('-').next().unwrap_or("en");
        let active = Self::lookup_lang(&lower)
            .or_else(|| Self::lookup_lang(base))
            .unwrap_or(fallback);
        Self { active, fallback }
    }

    fn slice(span: (u16, u16)) -> Option<&'static str> {
        let (off, len) = span;
        if len == 0 {
            return None;
        }
        let start = usize::from(off);
        let end = start.checked_add(usize::from(len))?;
        UNINSTALL_LOCALE_BLOB.get(start..end)
    }

    fn get<'a>(&'a self, key: &'a str) -> &'a str {
        let Some(idx) = UNINSTALLER_KEYS.iter().position(|&k| k == key) else {
            return key;
        };
        self.active
            .get(idx)
            .copied()
            .and_then(Self::slice)
            .or_else(|| self.fallback.get(idx).copied().and_then(Self::slice))
            .unwrap_or(key)
    }

    fn format(&self, key: &str, arg0: &str) -> String {
        self.get(key).replace("{0}", arg0)
    }
}

fn main() -> ExitCode {
    let _ = set_default_dll_directories_system32();
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    if let Some(worker) = parse_cleanup_worker_args(&args) {
        return run_cleanup_worker(worker.0, &worker.1);
    }
    run_interactive_or_silent(&args)
}

fn parse_cleanup_worker_args(args: &[String]) -> Option<(u32, String)> {
    if args.first().map(String::as_str) != Some("--cleanup-worker") {
        return None;
    }
    let mut pid: Option<u32> = None;
    let mut dir: Option<String> = None;
    let mut idx = 1usize;
    while idx + 1 < args.len() {
        match args[idx].as_str() {
            "--pid" => pid = args[idx + 1].parse::<u32>().ok(),
            "--dir" => dir = Some(args[idx + 1].clone()),
            _ => {}
        }
        idx += 2;
    }
    Some((pid?, dir?))
}

fn should_run_worker_cleanup(wait_result: &Result<bool, VnCoreError>) -> bool {
    matches!(wait_result, Ok(true))
}

fn cleanup_installed_files_with_retries(install_dir: &str) -> bool {
    for _ in 0..CLEANUP_RETRY_ATTEMPTS {
        let res = remove_installed_app_files(
            Path::new(install_dir),
            &Win32ReparseInspector,
            &is_network_drive,
            &Win32AtomicVerifyDeleter,
        );
        if res.is_ok() {
            return true;
        }
        thread::sleep(Duration::from_millis(CLEANUP_RETRY_DELAY_MS));
    }
    false
}

fn run_cleanup_worker(parent_pid: u32, install_dir: &str) -> ExitCode {
    let wait_res = wait_for_process_exit(parent_pid, CLEANUP_WORKER_WAIT_PARENT_MS);
    let cleaned =
        should_run_worker_cleanup(&wait_res) && cleanup_installed_files_with_retries(install_dir);
    if let Ok((worker_exe, temp_dir)) = current_exe_and_dir() {
        let _ = spawn_self_delete_cmd(&worker_exe, &temp_dir);
    }
    if cleaned {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn run_interactive_or_silent(args: &[String]) -> ExitCode {
    let silent = args.iter().any(|a| is_silent_arg(a));
    let folders = query_known_setup_folders();
    let loc = LocCatalog::load(&resolve_saved_language(&folders));
    if !silent && !confirm_uninstall(&loc) {
        return ExitCode::from(1);
    }
    let Ok((current_exe, exe_dir)) = current_exe_and_dir() else {
        return ExitCode::from(2);
    };
    let exe_dir_str = exe_dir.to_string_lossy().into_owned();
    let Ok(install_dir) =
        validate_directory(&exe_dir_str, &Win32ReparseInspector, &is_network_drive)
    else {
        return ExitCode::from(1);
    };
    if check_elevation_gate(&install_dir, &folders, &loc, silent) {
        return ExitCode::from(1);
    }
    if let Some(code) = preflight_and_stop(&install_dir, &loc, silent) {
        return code;
    }
    let mut errors = Vec::new();
    run_best_effort_cleanup(&install_dir, &folders, &loc, &mut errors);
    record_err(
        &mut errors,
        loc.get("uninstall.action.removeInstallFolder"),
        schedule_worker_cleanup(&current_exe, &install_dir, &folders),
    );
    show_result_dialog(&loc, &errors, silent);
    ExitCode::from(if errors.is_empty() { 0 } else { 2 })
}

fn confirm_uninstall(loc: &LocCatalog) -> bool {
    show_uninstall_dialog_utf8(
        loc.get("uninstall.confirmMessage"),
        loc.get("uninstall.title"),
        0,
    ) == Ok(IDYES)
}

fn check_elevation_gate(
    install_dir: &str,
    folders: &KnownSetupFolders,
    loc: &LocCatalog,
    silent: bool,
) -> bool {
    let protected = [
        folders.windows.as_str(),
        folders.program_files.as_str(),
        folders.program_files_x86.as_str(),
        folders.program_data.as_str(),
    ];
    if requires_admin_for_install_path(install_dir, &protected) && !is_running_as_administrator() {
        if !silent {
            let _ = show_uninstall_dialog_utf8(
                loc.get("setup.uninstall.adminRequired"),
                loc.get("uninstall.title"),
                2,
            );
        }
        return true;
    }
    false
}

fn preflight_and_stop(install_dir: &str, loc: &LocCatalog, silent: bool) -> Option<ExitCode> {
    let mut errors = Vec::new();
    record_err(
        &mut errors,
        loc.get("uninstall.action.removeInstallFolder"),
        plan_install_cleanup(
            Path::new(install_dir),
            None,
            &Win32ReparseInspector,
            &is_network_drive,
        )
        .map(|_| ()),
    );
    if errors.is_empty() {
        record_err(
            &mut errors,
            loc.get("uninstall.action.stopApp"),
            stop_running_vnotch_instances(PROCESS_EXIT_TIMEOUT_MS),
        );
    }
    if errors.is_empty() {
        return None;
    }
    if !silent {
        let msg = loc.format("uninstall.warningMessage", &errors.join("\n  - "));
        let _ = show_uninstall_dialog_utf8(&msg, loc.get("uninstall.warningTitle"), 2);
    }
    Some(ExitCode::from(2))
}

fn run_best_effort_cleanup(
    install_dir: &str,
    folders: &KnownSetupFolders,
    loc: &LocCatalog,
    errors: &mut Vec<String>,
) {
    record_err(
        errors,
        loc.get("uninstall.action.removeStartup"),
        remove_startup_registration(),
    );
    record_err(
        errors,
        loc.get("uninstall.action.removeRegistry"),
        remove_uninstall_registration(),
    );
    record_err(
        errors,
        loc.get("uninstall.action.removeShortcuts"),
        remove_shortcuts(),
    );
    remove_claude_bridge_best_effort(folders, loc, errors);
    record_err(
        errors,
        loc.get("uninstall.action.removeData"),
        remove_app_data_and_temp(install_dir, folders),
    );
}

fn remove_claude_bridge_best_effort(
    folders: &KnownSetupFolders,
    loc: &LocCatalog,
    errors: &mut Vec<String>,
) {
    let claude_dir = std::env::var_os("CLAUDE_CONFIG_DIR").map_or_else(
        || Path::new(&folders.user_profile).join(".claude"),
        PathBuf::from,
    );
    let claude_str = claude_dir.to_string_lossy();
    if claude_str.starts_with("\\\\") || claude_str.starts_with("//") {
        return;
    }
    let claude_allowed_unc = [
        folders.local_app_data.clone(),
        folders.roaming_app_data.clone(),
        folders.user_profile.clone(),
    ];
    record_err(
        errors,
        loc.get("aiUsage.remove"),
        remove_claude_usage_bridge(
            &Path::new(&folders.local_app_data)
                .join(APP_NAME)
                .join("ai-usage"),
            &claude_dir.join("settings.json"),
            &claude_allowed_unc,
            &Win32ReparseInspector,
        )
        .map(|_| ()),
    );
}

fn remove_app_data_and_temp(
    install_dir: &str,
    folders: &KnownSetupFolders,
) -> Result<(), VnCoreError> {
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
        if !paths_overlap(&dir.to_string_lossy(), install_dir) {
            retry_delete_dir(&dir, &allowed_unc)?;
        }
    }
    remove_runtime_logs(
        Path::new(install_dir),
        &Win32ReparseInspector,
        &is_network_drive,
    )?;
    remove_temp_installer_artifacts(Path::new(&folders.temp_dir), &Win32ReparseInspector)
}

fn retry_delete_dir(dir: &Path, allowed_unc: &[String]) -> Result<(), VnCoreError> {
    if !dir.exists() {
        return Ok(());
    }
    for attempt in 1..=DELETE_ATTEMPTS {
        match safe_delete_path(
            dir,
            SafeDeleteMode::Directory,
            allowed_unc,
            &Win32ReparseInspector,
        ) {
            Ok(()) => return Ok(()),
            Err(err) if attempt < DELETE_ATTEMPTS => {
                let _ = err;
                thread::sleep(Duration::from_millis(
                    DELETE_RETRY_DELAY_MS * u64::try_from(attempt).unwrap_or(1),
                ));
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn resolve_elevated_windows_temp(folders: &KnownSetupFolders) -> PathBuf {
    if folders.windows.is_empty() {
        PathBuf::from(r"C:\Windows\Temp")
    } else {
        Path::new(&folders.windows).join("Temp")
    }
}

fn write_unique_worker_binary(current_exe: &Path, worker_exe: &Path) -> Result<File, VnCoreError> {
    const SHARE_READ: u32 = 1;
    let mut src = File::open(current_exe).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    let mut dst = OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(SHARE_READ)
        .open(worker_exe)
        .map_err(|e| VnCoreError::Failure(e.to_string()))?;
    std::io::copy(&mut src, &mut dst)
        .and_then(|_| dst.sync_all())
        .map_err(|e| VnCoreError::Failure(e.to_string()))?;
    drop(dst);
    // Hold shared-read handle across `spawn_cleanup_worker` so attacker cannot swap before CreateProcessW.
    OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ)
        .open(worker_exe)
        .map_err(|e| VnCoreError::Failure(e.to_string()))
}

fn create_worker_staging_dir(
    folders: &KnownSetupFolders,
    pid: u32,
    tok: &str,
) -> Result<PathBuf, VnCoreError> {
    if is_running_as_administrator() {
        let win_temp = resolve_elevated_windows_temp(folders);
        validate_delete_path(&win_temp, &[], &Win32ReparseInspector)?;
        let Some(meta) = Win32ReparseInspector.inspect_entry(&win_temp)? else {
            return Err(VnCoreError::Failure(
                "Windows Temp directory does not exist.".to_owned(),
            ));
        };
        if is_reparse_point_attr(meta.attributes) || !is_directory_attr(meta.attributes) {
            return Err(VnCoreError::Failure(
                "Temp directory cannot be a reparse point.".to_owned(),
            ));
        }
        let dir = win_temp.join(format!("{APP_NAME}-{pid}-{tok}"));
        validate_delete_path(&dir, &[], &Win32ReparseInspector)?;
        create_dir_with_sddl(&dir, Some(ELEVATED_DIR_SDDL), false)?;
        return Ok(dir);
    }
    let dir = PathBuf::from(&folders.temp_dir).join(APP_NAME);
    validate_delete_path(&dir, &[], &Win32ReparseInspector)?;
    fs::create_dir_all(&dir).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    if let Some(meta) = Win32ReparseInspector.inspect_entry(&dir)?
        && is_reparse_point_attr(meta.attributes)
    {
        return Err(VnCoreError::Failure(
            "Temp directory cannot be a reparse point.".to_owned(),
        ));
    }
    Ok(dir)
}

fn schedule_worker_cleanup(
    current_exe: &Path,
    install_dir: &str,
    folders: &KnownSetupFolders,
) -> Result<(), VnCoreError> {
    let _ = remove_runtime_logs(
        Path::new(install_dir),
        &Win32ReparseInspector,
        &is_network_drive,
    );
    let pid = std::process::id();
    let tok = random_token_hex_128()?;
    let staging_dir = create_worker_staging_dir(folders, pid, &tok)?;
    let worker_exe = staging_dir.join(format!("uninst-{pid}-{tok}.exe"));
    let _pin = write_unique_worker_binary(current_exe, &worker_exe)?;
    spawn_cleanup_worker(&worker_exe, pid, install_dir)
}

fn resolve_saved_language(folders: &KnownSetupFolders) -> String {
    let settings_path = Path::new(&folders.roaming_app_data)
        .join(APP_NAME)
        .join("settings.json");
    if let Ok(raw) = fs::read_to_string(settings_path)
        && let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw)
        && let Some(Value::String(lang)) = map.get("Language")
        && !lang.trim().is_empty()
    {
        return lang.clone();
    }
    get_user_default_ui_language_code()
}

fn show_result_dialog(loc: &LocCatalog, errors: &[String], silent: bool) {
    if silent {
        return;
    }
    if errors.is_empty() {
        let _ = show_uninstall_dialog_utf8(
            loc.get("uninstall.successMessage"),
            loc.get("uninstall.successTitle"),
            1,
        );
    } else {
        let msg = loc.format("uninstall.warningMessage", &errors.join("\n  - "));
        let _ = show_uninstall_dialog_utf8(&msg, loc.get("uninstall.warningTitle"), 2);
    }
}

fn record_err(errors: &mut Vec<String>, action: &str, res: Result<(), VnCoreError>) {
    if let Err(err) = res {
        errors.push(format!("{action}: {err}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtered_locales_contain_all_17_languages_with_only_uninstaller_keys() {
        assert_eq!(UNINSTALL_LOCALES.len(), 17);
        let en = LocCatalog::load("en");
        assert_ne!(
            en.get("uninstall.confirmMessage"),
            "uninstall.confirmMessage"
        );
        assert_ne!(
            en.get("setup.uninstall.adminRequired"),
            "setup.uninstall.adminRequired"
        );
        assert_ne!(en.get("aiUsage.remove"), "aiUsage.remove");
        assert_eq!(en.get("settings.title"), "settings.title");
        assert!(!UNINSTALLER_KEYS.contains(&"settings.title"));
    }

    #[test]
    fn worker_arg_parser_extracts_pid_and_dir() {
        let args = vec![
            "--cleanup-worker".to_owned(),
            "--pid".to_owned(),
            "4242".to_owned(),
            "--dir".to_owned(),
            r"C:\Apps\V-Notch".to_owned(),
        ];
        assert_eq!(
            parse_cleanup_worker_args(&args),
            Some((4242, r"C:\Apps\V-Notch".to_owned()))
        );
        assert_eq!(parse_cleanup_worker_args(&["/S".to_owned()]), None);
    }

    #[test]
    fn worker_skips_cleanup_when_parent_wait_times_out_or_errors() {
        assert!(should_run_worker_cleanup(&Ok(true)));
        assert!(!should_run_worker_cleanup(&Ok(false)));
        assert!(!should_run_worker_cleanup(&Err(VnCoreError::Failure(
            "access denied".to_owned(),
        ))));
    }
}
