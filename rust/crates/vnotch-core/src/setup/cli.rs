//! Command-line routing and silent flag parsing for V-Notch and `vnotch-uninstall`.

use serde::{Deserialize, Serialize};

/// Resolved application launch mode from CLI arguments and executable path.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CliMode {
    /// Normal desktop tray/notch application launch.
    MainApp = 0,
    /// Interactive setup wizard (`--setup`, `--setup-source`, or `*Setup*.exe`).
    Setup = 1,
    /// Automated in-place update (`--update`).
    AutoUpdate = 2,
    /// Application uninstallation (`--uninstall`).
    Uninstall = 3,
    /// AI quota preview helper (`--preview-quota`).
    PreviewQuota = 4,
    /// Restart wait launch (`--restart`).
    Restart = 5,
}

/// Zero-allocation summary of CLI routing flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CliDecisionSummary {
    /// Selected launch mode.
    pub mode: CliMode,
    /// Bitmask of boolean CLI flags (`1=silent, 2=setup_source, 4=installer_path, 8=setup_or_uninstall`).
    flags: u8,
}

impl CliDecisionSummary {
    const FLAG_SILENT: u8 = 1 << 0;
    const FLAG_SETUP_SOURCE: u8 = 1 << 1;
    const FLAG_INSTALLER_PATH: u8 = 1 << 2;
    const FLAG_SETUP_OR_UNINSTALL: u8 = 1 << 3;

    /// Whether any silent/quiet flag is present.
    #[must_use]
    pub const fn is_silent(self) -> bool {
        (self.flags & Self::FLAG_SILENT) != 0
    }

    /// Whether a non-whitespace `--setup-source` value was provided.
    #[must_use]
    pub const fn has_setup_source(self) -> bool {
        (self.flags & Self::FLAG_SETUP_SOURCE) != 0
    }

    /// Whether a non-whitespace `--installer-path` value was provided.
    #[must_use]
    pub const fn has_installer_path(self) -> bool {
        (self.flags & Self::FLAG_INSTALLER_PATH) != 0
    }

    /// Whether `App.IsSetupOrUninstall` evaluates to `true`.
    #[must_use]
    pub const fn is_setup_or_uninstall(self) -> bool {
        (self.flags & Self::FLAG_SETUP_OR_UNINSTALL) != 0
    }
}

/// Owned parsed CLI metadata serialized across the FFI boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliParsedArgs {
    /// Selected launch mode.
    pub mode: CliMode,
    /// Whether setup or uninstall flow should run instead of the main shell.
    pub is_setup_or_uninstall: bool,
    /// Whether silent/unattended mode was requested.
    pub is_silent: bool,
    /// Value of `--setup-source` when present and non-whitespace.
    pub setup_source: Option<String>,
    /// Value of `--installer-path` when present and non-whitespace.
    pub installer_path: Option<String>,
    /// First argument after `--preview-quota` when present.
    pub preview_quota_arg: Option<String>,
    /// Second argument after `--preview-quota` (defaults to `"Codex"` when omitted).
    pub preview_quota_provider: Option<String>,
}

/// Returns `true` if `arg` matches a supported silent/quiet uninstaller flag.
#[must_use]
pub fn is_silent_arg(arg: &str) -> bool {
    arg.eq_ignore_ascii_case("/S")
        || arg.eq_ignore_ascii_case("/silent")
        || arg.eq_ignore_ascii_case("--silent")
        || arg.eq_ignore_ascii_case("/quiet")
        || arg.eq_ignore_ascii_case("--quiet")
}

/// Extracts the value for `flag` from `--flag value` or `--flag=value` (case-insensitive).
#[must_use]
pub fn try_get_argument_value<'a, S: AsRef<str>>(args: &'a [S], flag: &str) -> Option<&'a str> {
    for (idx, item) in args.iter().enumerate() {
        let arg = item.as_ref();
        if arg.eq_ignore_ascii_case(flag) {
            return args.get(idx + 1).map(AsRef::as_ref);
        }
        if let Some((key, value)) = arg.split_once('=')
            && key.eq_ignore_ascii_case(flag)
        {
            return Some(value);
        }
    }
    None
}

/// Returns `true` when the executable filename stem contains `"Setup"` (ASCII case-insensitive).
#[must_use]
pub fn process_stem_contains_setup(process_path: Option<&str>) -> bool {
    let Some(path) = process_path else {
        return false;
    };
    let file_name = path.rsplit(['\\', '/']).next().unwrap_or("");
    let stem = file_name
        .rsplit_once('.')
        .map_or(file_name, |(head, _)| head);
    stem.as_bytes()
        .windows(5)
        .any(|window| window.eq_ignore_ascii_case(b"setup"))
}

/// Returns `true` when CLI args or executable name select setup or uninstall mode.
#[must_use]
pub fn is_setup_or_uninstall<S: AsRef<str>>(args: &[S], process_path: Option<&str>) -> bool {
    let has_mode_flag = args.iter().any(|item| {
        let arg = item.as_ref();
        arg.eq_ignore_ascii_case("--setup")
            || arg.eq_ignore_ascii_case("--update")
            || arg.eq_ignore_ascii_case("--uninstall")
    });
    has_mode_flag
        || try_get_argument_value(args, "--setup-source").is_some_and(|v| !v.trim().is_empty())
        || process_stem_contains_setup(process_path)
}

/// Summarizes CLI routing decisions with zero heap allocations.
#[must_use]
pub fn parse_cli_summary<S: AsRef<str>>(
    args: &[S],
    process_path: Option<&str>,
) -> CliDecisionSummary {
    let is_silent = args.iter().any(|a| is_silent_arg(a.as_ref()));
    let setup_source =
        try_get_argument_value(args, "--setup-source").filter(|v| !v.trim().is_empty());
    let installer_path =
        try_get_argument_value(args, "--installer-path").filter(|v| !v.trim().is_empty());
    let mode = resolve_cli_mode(args, process_path, setup_source.is_some());
    let mut flags = 0u8;
    if is_silent {
        flags |= CliDecisionSummary::FLAG_SILENT;
    }
    if setup_source.is_some() {
        flags |= CliDecisionSummary::FLAG_SETUP_SOURCE;
    }
    if installer_path.is_some() {
        flags |= CliDecisionSummary::FLAG_INSTALLER_PATH;
    }
    if is_setup_or_uninstall(args, process_path) {
        flags |= CliDecisionSummary::FLAG_SETUP_OR_UNINSTALL;
    }
    CliDecisionSummary { mode, flags }
}

fn resolve_cli_mode<S: AsRef<str>>(
    args: &[S],
    process_path: Option<&str>,
    has_setup_source: bool,
) -> CliMode {
    if args
        .first()
        .is_some_and(|a| a.as_ref() == "--preview-quota")
    {
        return CliMode::PreviewQuota;
    }
    let has_update = args
        .iter()
        .any(|a| a.as_ref().eq_ignore_ascii_case("--update"));
    if has_update {
        return CliMode::AutoUpdate;
    }
    let has_setup = args
        .iter()
        .any(|a| a.as_ref().eq_ignore_ascii_case("--setup"));
    if has_setup || has_setup_source || process_stem_contains_setup(process_path) {
        return CliMode::Setup;
    }
    if args
        .iter()
        .any(|a| a.as_ref().eq_ignore_ascii_case("--uninstall"))
    {
        return CliMode::Uninstall;
    }
    if args.iter().any(|a| a.as_ref() == "--restart") {
        return CliMode::Restart;
    }
    CliMode::MainApp
}

/// Parses full owned CLI metadata for FFI JSON responses.
#[must_use]
pub fn parse_cli_full<S: AsRef<str>>(args: &[S], process_path: Option<&str>) -> CliParsedArgs {
    let summary = parse_cli_summary(args, process_path);
    let setup_source = try_get_argument_value(args, "--setup-source")
        .filter(|v| !v.trim().is_empty())
        .map(str::to_owned);
    let installer_path = try_get_argument_value(args, "--installer-path")
        .filter(|v| !v.trim().is_empty())
        .map(str::to_owned);
    let (preview_quota_arg, preview_quota_provider) =
        if summary.mode == CliMode::PreviewQuota && matches!(args.len(), 2 | 3) {
            (
                Some(args[1].as_ref().to_owned()),
                Some(args.get(2).map_or("Codex", AsRef::as_ref).to_owned()),
            )
        } else {
            (None, None)
        };
    CliParsedArgs {
        mode: summary.mode,
        is_setup_or_uninstall: summary.is_setup_or_uninstall(),
        is_silent: summary.is_silent(),
        setup_source,
        installer_path,
        preview_quota_arg,
        preview_quota_provider,
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn silent_flags_and_setup_detection_match_contract() {
        assert!(is_silent_arg("/S"));
        assert!(is_silent_arg("/s"));
        assert!(is_silent_arg("--SILENT"));
        assert!(is_silent_arg("/quiet"));
        assert!(!is_silent_arg("-s"));

        let args = ["--setup-source=D:\\pkg", "/SILENT"];
        let summary = parse_cli_summary(&args, Some(r"C:\Apps\V-Notch\V-Notch.exe"));
        assert_eq!(summary.mode, CliMode::Setup);
        assert!(summary.is_silent());
        assert!(summary.has_setup_source());
        assert!(summary.is_setup_or_uninstall());
    }

    #[test]
    fn preview_quota_and_restart_modes_resolve_cleanly() {
        let quota = parse_cli_full(&["--preview-quota", "snap"], None);
        assert_eq!(quota.mode, CliMode::PreviewQuota);
        assert_eq!(quota.preview_quota_arg.as_deref(), Some("snap"));
        assert_eq!(quota.preview_quota_provider.as_deref(), Some("Codex"));
        assert!(!quota.is_setup_or_uninstall);

        let restart = parse_cli_summary(&["--restart"], Some(r"C:\V-Notch.exe"));
        assert_eq!(restart.mode, CliMode::Restart);
        assert!(!restart.is_setup_or_uninstall());
    }

    proptest! {
        #![proptest_config(crate::setup::miri_safe_proptest_config())]

        #[test]
        fn proptest_cli_never_panics_and_silent_matches_exact_set(
            args in proptest::collection::vec("\\PC{0,48}", 0..8),
            proc_path in proptest::option::of("\\PC{0,64}"),
        ) {
            let summary = parse_cli_summary(&args, proc_path.as_deref());
            let expected_silent = args.iter().any(|a| {
                matches!(
                    a.to_ascii_lowercase().as_str(),
                    "/s" | "/silent" | "--silent" | "/quiet" | "--quiet"
                )
            });
            prop_assert_eq!(summary.is_silent(), expected_silent);
            let parsed = parse_cli_full(&args, proc_path.as_deref());
            prop_assert_eq!(parsed.mode, summary.mode);
            prop_assert_eq!(parsed.is_setup_or_uninstall, summary.is_setup_or_uninstall());
        }
    }
}
