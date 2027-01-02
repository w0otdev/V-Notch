use super::{
    NotchSettings, Result, dialogs_win32, enable_monitor_dpi, frame_clock, settings_win32,
    system_reduces_motion,
};
use std::ptr::null_mut;
use std::time::Duration;

const OFFICIAL_RELEASES_URL: &str = "https://github.com/w0otdev/V-Notch/releases";

fn format_integrity_message(
    locale: &vnotch_core::i18n::LocaleService,
    hash_mismatch: bool,
) -> String {
    if hash_mismatch {
        locale
            .get("integrity.hashMismatch")
            .replace("{0}", env!("CARGO_PKG_VERSION"))
    } else {
        locale
            .get("integrity.untrustedSource")
            .replace("{0}", "https://untrusted.example.invalid/V-Notch.exe")
    }
}

fn confirm_integrity_alert(
    data: &NotchSettings,
    locale: &vnotch_core::i18n::LocaleService,
    message: &str,
    reduced: bool,
) -> bool {
    let options = crate::dialogs::Options {
        title: locale.get("integrity.warningTitle"),
        confirm: locale.get("integrity.openOfficialRepo"),
        cancel: locale.get("integrity.ignore"),
        danger: true,
        ..Default::default()
    };
    let dialog = crate::dialogs::Confirmation::new(locale, message, options, reduced)
        .with_fps(frame_clock::dialog_fps(data, None));
    let palette = crate::settings_view::dialog_palette(&data.accent_color);
    dialogs_win32::confirm(null_mut(), dialog, palette)
}

fn confirm_download_source(data: &NotchSettings, url: &str, reduced: bool) -> bool {
    let locale = vnotch_core::i18n::LocaleService::new(&[]);
    locale.set_language(&data.language);
    let message = locale.get("integrity.untrustedSource").replace("{0}", url);
    confirm_integrity_alert(data, &locale, &message, reduced)
}

fn silent_install_exit_code(
    events: &[vnotch_rust::sys::app_session::AppSessionEvent],
    target_job: u64,
) -> Option<i32> {
    use vnotch_rust::sys::app_session::AppSessionEvent;
    events.iter().find_map(|event| match event {
        AppSessionEvent::InstallFinished {
            job_id, succeeded, ..
        } if *job_id == target_job => Some(i32::from(!*succeeded)),
        _ => None,
    })
}

fn run_setup_silent(source: String, language: String) -> Result<i32> {
    use vnotch_core::setup::install::SetupInstallOptions;
    use vnotch_rust::sys::app_session::AppSession;

    let directory = vnotch_rust::sys::setup_reg::select_default_install_dir();
    let start_with_windows = crate::setup_backend::utility(&serde_json::json!({
        "operation": "initialStartup",
        "path": directory,
    }))
    .ok()
    .and_then(|v| v.as_bool())
    .unwrap_or(true);
    let handle = AppSession::create(0, 0, None)?;
    let result = (|| -> Result<i32> {
        let session = AppSession::acquire(handle).ok_or("Setup session unavailable")?;
        let job_id = session.start_install_job(SetupInstallOptions {
            source_directory: source,
            install_directory: directory,
            language,
            start_with_windows,
        })?;
        let mut events = Vec::new();
        loop {
            events.clear();
            let _ = session.drain_events(&mut events, 64);
            if let Some(code) = silent_install_exit_code(&events, job_id) {
                return Ok(code);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    })();
    let _ = AppSession::destroy(handle);
    result
}

fn resolve_setup_source(cli_source: Option<String>, exe: &std::path::Path) -> Result<String> {
    match cli_source {
        Some(source) => Ok(source),
        None => exe
            .parent()
            .and_then(std::path::Path::to_str)
            .map(str::to_owned)
            .ok_or_else(|| "Missing setup directory".into()),
    }
}

pub fn run_setup(
    cli: vnotch_core::setup::cli::CliParsedArgs,
    exe: &std::path::Path,
) -> Result<i32> {
    use vnotch_core::security::integrity::check_download_origin;
    use vnotch_core::setup::cli::CliMode;

    enable_monitor_dpi()?;
    let mut data = crate::settings::setup_preferences().unwrap_or_else(|error| {
        crate::media::report(format_args!("Setup preferences: {error}"));
        NotchSettings::default()
    });
    data.language = startup_locale().current_language();
    let installer = cli
        .installer_path
        .as_deref()
        .map_or(exe, std::path::Path::new);
    let reduced = system_reduces_motion();
    if !cli.is_silent
        && let (false, Some(url)) = check_download_origin(installer)
        && !url.trim().is_empty()
        && confirm_download_source(&data, &url, reduced)
    {
        settings_win32::open_link(null_mut(), OFFICIAL_RELEASES_URL);
        return Ok(0);
    }
    let source = resolve_setup_source(cli.setup_source, exe)?;
    if cli.is_silent {
        return run_setup_silent(source, data.language);
    }
    let wizard = crate::setup::Wizard::open(
        source,
        data.language.clone(),
        (cli.mode == CliMode::AutoUpdate, reduced),
    )?;
    dialogs_win32::run_setup(wizard, &data)
}

fn resolve_startup_language(saved: Option<&str>, os_culture: &str) -> String {
    if let Some(lang) = saved
        .map(str::trim)
        .and_then(|value| value.split(['-', '_']).next())
        .filter(|lang| !lang.is_empty())
    {
        return lang.to_ascii_lowercase();
    }
    let primary = os_culture.split(['-', '_']).next().unwrap_or("en");
    let culture = vnotch_core::i18n::resolve_default_culture(primary);
    culture
        .split('-')
        .next()
        .unwrap_or("en")
        .to_ascii_lowercase()
}

fn startup_locale() -> vnotch_core::i18n::LocaleService {
    let saved = crate::settings::profile_path()
        .ok()
        .filter(|dir| dir.join("settings.json").is_file())
        .and_then(|_| {
            crate::settings::setup_preferences()
                .inspect_err(|error| {
                    crate::media::report(format_args!("Startup preferences: {error}"));
                })
                .ok()
        })
        .map(|prefs| prefs.language);
    let os_culture = vnotch_rust::sys::uninstall_ui::get_user_default_ui_language_code();
    let locale = vnotch_core::i18n::LocaleService::new(&[]);
    locale.set_language(&resolve_startup_language(saved.as_deref(), &os_culture));
    locale
}

pub fn already_running() {
    let _ = enable_monitor_dpi();
    let locale = startup_locale();
    dialogs_win32::message(
        null_mut(),
        "V-Notch",
        &locale.get("error.alreadyRunning"),
        windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONINFORMATION,
    );
}

pub fn run_integrity_alert(hash_mismatch: bool) -> Result<()> {
    enable_monitor_dpi()?;
    let data = crate::settings::setup_preferences().unwrap_or_default();
    let locale = startup_locale();
    let message = format_integrity_message(&locale, hash_mismatch);
    if confirm_integrity_alert(&data, &locale, &message, system_reduces_motion()) {
        settings_win32::open_link(null_mut(), OFFICIAL_RELEASES_URL);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UninstallNotice {
    InvalidDir,
    AdminRequired,
}

trait UninstallHost {
    fn launch_standalone(&mut self, dir: &str, silent: bool) -> bool;
    fn valid_install(&mut self, dir: &str) -> bool;
    fn confirm(&mut self) -> bool;
    fn requires_admin_blocked(&mut self, dir: &str) -> bool;
    fn notify(&mut self, notice: UninstallNotice);
    fn run_cleanup_steps(&mut self, dir: &str) -> bool;
    fn schedule_dir_cleanup(&mut self, dir: &str) -> bool;
}

fn execute_uninstall_flow(
    silent: bool,
    install_dir: Option<&str>,
    host: &mut dyn UninstallHost,
) -> i32 {
    let Some(dir) = install_dir else {
        if !silent {
            host.notify(UninstallNotice::InvalidDir);
        }
        return 1;
    };
    if host.launch_standalone(dir, silent) {
        return 0;
    }
    if !host.valid_install(dir) {
        if !silent {
            host.notify(UninstallNotice::InvalidDir);
        }
        return 1;
    }
    if !silent && !host.confirm() {
        return 1;
    }
    if host.requires_admin_blocked(dir) {
        if !silent {
            host.notify(UninstallNotice::AdminRequired);
        }
        return 1;
    }
    if host.run_cleanup_steps(dir) && host.schedule_dir_cleanup(dir) {
        0
    } else {
        2
    }
}

struct Win32UninstallHost {
    locale: vnotch_core::i18n::LocaleService,
}

impl UninstallHost for Win32UninstallHost {
    fn launch_standalone(&mut self, dir: &str, silent: bool) -> bool {
        let mode = if silent {
            "uninstallSilent"
        } else {
            "uninstall"
        };
        matches!(
            crate::setup_backend::utility(&serde_json::json!({
                "operation": "launchInstalled",
                "directory": dir,
                "mode": mode,
            })),
            Ok(serde_json::Value::Bool(true))
        )
    }

    fn valid_install(&mut self, dir: &str) -> bool {
        matches!(
            crate::setup_backend::utility(&serde_json::json!({
                "operation": "validInstall",
                "path": dir,
            })),
            Ok(serde_json::Value::Bool(true))
        )
    }

    fn confirm(&mut self) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONQUESTION, MB_YESNO};
        dialogs_win32::message(
            null_mut(),
            &self.locale.get("setup.uninstall.title"),
            &self.locale.get("setup.uninstall.confirm"),
            MB_YESNO | MB_ICONQUESTION,
        ) == IDYES
    }

    fn requires_admin_blocked(&mut self, dir: &str) -> bool {
        use vnotch_core::setup::paths::requires_admin_for_install_path;
        use vnotch_rust::sys::setup_fs::{is_running_as_administrator, query_known_setup_folders};
        let folders = query_known_setup_folders();
        let protected = [
            folders.windows.as_str(),
            folders.program_files.as_str(),
            folders.program_files_x86.as_str(),
            folders.program_data.as_str(),
        ];
        requires_admin_for_install_path(dir, &protected) && !is_running_as_administrator()
    }

    fn notify(&mut self, notice: UninstallNotice) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_ICONINFORMATION};
        let (msg_key, title_key, icon) = match notice {
            UninstallNotice::InvalidDir => (
                "setup.uninstall.invalidDir",
                "setup.uninstall.title",
                MB_ICONERROR,
            ),
            UninstallNotice::AdminRequired => (
                "setup.uninstall.adminRequired",
                "setup.windowTitle",
                MB_ICONINFORMATION,
            ),
        };
        dialogs_win32::message(
            null_mut(),
            &self.locale.get(title_key),
            &self.locale.get(msg_key),
            icon,
        );
    }

    fn run_cleanup_steps(&mut self, dir: &str) -> bool {
        vnotch_rust::run_uninstall_steps(dir, |warning| {
            crate::media::report(format_args!("Uninstall warning: {warning}"));
        })
    }

    fn schedule_dir_cleanup(&mut self, dir: &str) -> bool {
        matches!(
            crate::setup_backend::utility(&serde_json::json!({
                "operation": "cleanupSchedule",
                "directory": dir,
                "owner": std::process::id(),
            })),
            Ok(serde_json::Value::Bool(true))
        )
    }
}

pub fn run_uninstall(silent: bool, exe: &std::path::Path) -> i32 {
    use vnotch_core::setup::paths::validate_directory;
    use vnotch_rust::sys::fs::Win32ReparseInspector;
    use vnotch_rust::sys::setup_fs::is_network_drive;

    let _ = enable_monitor_dpi();
    let validated = exe
        .parent()
        .and_then(std::path::Path::to_str)
        .and_then(|dir| validate_directory(dir, &Win32ReparseInspector, &is_network_drive).ok());
    let mut host = Win32UninstallHost {
        locale: startup_locale(),
    };
    execute_uninstall_flow(silent, validated.as_deref(), &mut host)
}

pub fn run_cleanup_worker() -> i32 {
    match vnotch_rust::sys::app_session::run_detached_cleanup_worker() {
        Ok(()) => 0,
        Err(error) => {
            crate::media::report(format_args!("Detached cleanup worker: {error}"));
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::cleanup_worker::build_cleanup_policies;
    use super::*;

    #[test]
    fn startup_language_prefers_saved_and_falls_back_to_os_culture() {
        assert_eq!(resolve_startup_language(Some("vi"), "en-US"), "vi");
        assert_eq!(resolve_startup_language(Some(" JA "), "en-US"), "ja");
        assert_eq!(resolve_startup_language(Some("zh-CN"), "en-US"), "zh");
        assert_eq!(resolve_startup_language(Some("  "), "vi-VN"), "vi");
        assert_eq!(resolve_startup_language(None, "ja_JP"), "ja");
        assert_eq!(resolve_startup_language(None, "fr-CA"), "fr");
        assert_eq!(resolve_startup_language(None, "xx-YY"), "en");
        assert_eq!(resolve_startup_language(None, ""), "en");
    }

    const STUB_STANDALONE: u8 = 1 << 0;
    const STUB_VALID: u8 = 1 << 1;
    const STUB_CONFIRM: u8 = 1 << 2;
    const STUB_ADMIN_BLOCKED: u8 = 1 << 3;
    const STUB_STEPS_OK: u8 = 1 << 4;
    const STUB_SCHEDULE_OK: u8 = 1 << 5;
    const STUB_DEFAULTS: u8 = STUB_VALID | STUB_CONFIRM | STUB_STEPS_OK | STUB_SCHEDULE_OK;

    struct UninstallStub {
        flags: u8,
        notices: Vec<UninstallNotice>,
        confirm_calls: usize,
    }

    impl UninstallStub {
        fn with_flags(flags: u8) -> Self {
            Self {
                flags,
                notices: Vec::new(),
                confirm_calls: 0,
            }
        }
    }

    impl UninstallHost for UninstallStub {
        fn launch_standalone(&mut self, _: &str, _: bool) -> bool {
            self.flags & STUB_STANDALONE != 0
        }
        fn valid_install(&mut self, _: &str) -> bool {
            self.flags & STUB_VALID != 0
        }
        fn confirm(&mut self) -> bool {
            self.confirm_calls += 1;
            self.flags & STUB_CONFIRM != 0
        }
        fn requires_admin_blocked(&mut self, _: &str) -> bool {
            self.flags & STUB_ADMIN_BLOCKED != 0
        }
        fn notify(&mut self, notice: UninstallNotice) {
            self.notices.push(notice);
        }
        fn run_cleanup_steps(&mut self, _: &str) -> bool {
            self.flags & STUB_STEPS_OK != 0
        }
        fn schedule_dir_cleanup(&mut self, _: &str) -> bool {
            self.flags & STUB_SCHEDULE_OK != 0
        }
    }

    #[test]
    fn uninstall_flow_handles_standalone_invalid_and_declined_paths() {
        let mut s = UninstallStub::with_flags(STUB_DEFAULTS | STUB_STANDALONE);
        assert_eq!(
            execute_uninstall_flow(false, Some(r"C:\V-Notch"), &mut s),
            0
        );
        let mut s = UninstallStub::with_flags(STUB_DEFAULTS);
        assert_eq!(execute_uninstall_flow(false, None, &mut s), 1);
        assert_eq!(s.notices, [UninstallNotice::InvalidDir]);
        let mut s = UninstallStub::with_flags(STUB_DEFAULTS & !STUB_VALID);
        assert_eq!(execute_uninstall_flow(true, Some(r"C:\V-Notch"), &mut s), 1);
        assert!(s.notices.is_empty());
        let mut s = UninstallStub::with_flags(STUB_DEFAULTS & !STUB_CONFIRM);
        assert_eq!(
            execute_uninstall_flow(false, Some(r"C:\V-Notch"), &mut s),
            1
        );
        assert_eq!(s.confirm_calls, 1);
    }

    #[test]
    fn uninstall_flow_handles_admin_silent_and_schedule_failure() {
        let mut s = UninstallStub::with_flags(STUB_DEFAULTS | STUB_ADMIN_BLOCKED);
        assert_eq!(
            execute_uninstall_flow(false, Some(r"C:\Program Files\V-Notch"), &mut s),
            1
        );
        assert_eq!(s.notices, [UninstallNotice::AdminRequired]);
        let mut s = UninstallStub::with_flags(STUB_DEFAULTS & !STUB_SCHEDULE_OK);
        assert_eq!(execute_uninstall_flow(true, Some(r"C:\V-Notch"), &mut s), 2);
        assert_eq!(s.confirm_calls, 0);
        let mut s = UninstallStub::with_flags(STUB_DEFAULTS & !STUB_STEPS_OK);
        assert_eq!(execute_uninstall_flow(true, Some(r"C:\V-Notch"), &mut s), 2);
        let mut s = UninstallStub::with_flags(STUB_DEFAULTS);
        assert_eq!(execute_uninstall_flow(true, Some(r"C:\V-Notch"), &mut s), 0);
    }

    #[test]
    fn integrity_messages_and_cleanup_policies_match_wpf_contracts() {
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        locale.set_language("en");
        let hash = format_integrity_message(&locale, true);
        let source = format_integrity_message(&locale, false);
        assert!(hash.contains(env!("CARGO_PKG_VERSION")));
        assert!(source.contains("https://untrusted.example.invalid/V-Notch.exe"));
        let policies = build_cleanup_policies(
            std::path::Path::new(r"C:\Users\u\AppData\Roaming"),
            std::path::Path::new(r"C:\Users\u\AppData\Local"),
            std::path::Path::new(r"C:\Temp"),
        );
        assert!(policies.iter().any(|p| p.match_kind == 1 && p.directories));
        assert!(policies.iter().any(|p| p.match_kind == 2 && !p.directories));
        assert!(
            policies
                .iter()
                .any(|p| p.exact_names.iter().any(|n| n == "spotlight-chats.enc.tmp"))
        );
        let first_id = crate::translation_models::catalog()
            .next()
            .map_or("", |model| model.id);
        assert!(!first_id.is_empty());
        assert!(policies.iter().any(|p| {
            p.root
                .ends_with(&format!(r"NativePreview\Models\{first_id}"))
                && p.exact_names
                    .iter()
                    .any(|n| n == "verified.txt.install.part")
                && p.exact_names.iter().any(|n| n.ends_with(".install.part"))
        }));
    }

    #[test]
    fn silent_install_exit_code_matches_only_target_job_completion() {
        use vnotch_rust::sys::app_session::AppSessionEvent;
        let events = [
            AppSessionEvent::PrewarmCompleted { language: None },
            AppSessionEvent::InstallFinished {
                job_id: 1,
                succeeded: false,
                outcome: None,
                error: Some("other".into()),
            },
            AppSessionEvent::InstallFinished {
                job_id: 2,
                succeeded: true,
                outcome: None,
                error: None,
            },
        ];
        assert_eq!(silent_install_exit_code(&events, 3), None);
        assert_eq!(silent_install_exit_code(&events, 1), Some(1));
        assert_eq!(silent_install_exit_code(&events, 2), Some(0));
    }
}
