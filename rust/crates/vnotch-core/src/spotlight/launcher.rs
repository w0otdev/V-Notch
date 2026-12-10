//! Target validation and system action classification for Spotlight launcher.

use super::catalog::{SpotlightResultKind, is_known_system_target, requires_system_confirmation};
use super::visibility::starts_with_icase;

/// Filesystem facts supplied by the platform adapter.
#[derive(Clone, Copy, Default)]
pub struct TargetFacts {
    /// Target is an existing regular file.
    pub file: bool,
    /// Target is an existing directory.
    pub directory: bool,
}

/// Launcher capability bits: valid, reveal, elevate, copy and confirmation required.
#[must_use]
pub fn target_capabilities(kind: SpotlightResultKind, target: &str, facts: TargetFacts) -> u32 {
    let TargetFacts { file, directory } = facts;
    if kind == SpotlightResultKind::Calculation {
        return if target.trim().is_empty() { 0 } else { 8 };
    }
    if !is_target_string_safe(target) || super::visibility::is_unc_path(target) {
        return 0;
    }
    let valid = match kind {
        SpotlightResultKind::Application => is_apps_folder_target(target) || file || directory,
        SpotlightResultKind::File => file,
        SpotlightResultKind::Folder => directory,
        SpotlightResultKind::Settings | SpotlightResultKind::SystemAction => {
            is_known_system_target(kind, target)
        }
        SpotlightResultKind::Calculation => false,
    };
    if !valid {
        return 0;
    }
    let reveal = matches!(
        kind,
        SpotlightResultKind::File | SpotlightResultKind::Folder
    ) || kind == SpotlightResultKind::Application && file;
    let elevate = file
        && matches!(
            kind,
            SpotlightResultKind::Application | SpotlightResultKind::File
        );
    1 | if reveal { 2 | 8 } else { 0 }
        | if elevate { 4 } else { 0 }
        | if requires_system_confirmation(kind, target) {
            16
        } else {
            0
        }
}

/// Built-in Spotlight system actions (`SpotlightLauncher.cpp`).
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemActionKind {
    /// Unrecognized system action target.
    Unknown = 0,
    /// Lock workstation (`LockWorkStation`).
    Lock = 1,
    /// Open Windows Recycle Bin (`shell:RecycleBinFolder`).
    RecycleBin = 2,
    /// Restart computer (`shutdown.exe /r /t 0`).
    Restart = 3,
    /// Shut down computer (`shutdown.exe /s /t 0`).
    Shutdown = 4,
    /// Sign out current user (`shutdown.exe /l`).
    SignOut = 5,
    /// Hibernate computer (`shutdown.exe /h`).
    Hibernate = 6,
    /// Restart into advanced boot options (`shutdown.exe /r /o /t 0`).
    AdvancedRestart = 7,
}

/// Shell target resolution mode (`AppSearchProvider.cpp`).
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellTargetMode {
    /// Empty or rejected (e.g., UNC path).
    Empty = 0,
    /// Use `path` directly (`shell:` prefix or existing on disk).
    UsePathDirectly = 1,
    /// Prefix `"shell:AppsFolder\\"` with `app_id`.
    PrefixAppsFolderWithAppId = 2,
    /// Prefix `"shell:AppsFolder\\"` with `path`.
    PrefixAppsFolderWithPath = 3,
}

/// Classifies a Spotlight system action target string and returns `(kind, wait_ms)`.
#[must_use]
pub fn classify_system_action(target: &str) -> (SystemActionKind, i32) {
    match target {
        "vnotch-action:lock" => (SystemActionKind::Lock, 3000),
        "shell:RecycleBinFolder" => (SystemActionKind::RecycleBin, 3000),
        "vnotch-action:restart" => (SystemActionKind::Restart, 3000),
        "vnotch-action:shutdown" => (SystemActionKind::Shutdown, 3000),
        "vnotch-action:signOut" => (SystemActionKind::SignOut, 3000),
        "vnotch-action:hibernate" => (SystemActionKind::Hibernate, 250),
        "vnotch-action:advancedRestart" => (SystemActionKind::AdvancedRestart, 3000),
        _ => (SystemActionKind::Unknown, 3000),
    }
}

/// Returns `true` when `target` is non-blank and free of NUL, CR, and LF characters.
#[must_use]
pub fn is_target_string_safe(target: &str) -> bool {
    if target.trim().is_empty() {
        return false;
    }
    !target.chars().any(|c| matches!(c, '\0' | '\r' | '\n'))
}

/// Returns `true` when `target` has the `"shell:AppsFolder\\"` prefix plus a non-empty suffix.
#[must_use]
pub fn is_apps_folder_target(target: &str) -> bool {
    const PREFIX: &str = "shell:AppsFolder\\";
    target.len() > PREFIX.len() && starts_with_icase(target, PREFIX)
}

/// Shell item target flags for [`classify_shell_target`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ShellTargetFlags {
    /// True when `path` is a UNC share path.
    pub is_unc: bool,
    /// True when `path` exists as a local file or directory on disk.
    pub exists_on_disk: bool,
}

/// Classifies a Shell item target into a launch resolution mode.
#[must_use]
pub fn classify_shell_target(path: &str, app_id: &str, flags: ShellTargetFlags) -> ShellTargetMode {
    if flags.is_unc {
        return ShellTargetMode::Empty;
    }
    if starts_with_icase(path, "shell:") || flags.exists_on_disk {
        return ShellTargetMode::UsePathDirectly;
    }
    if !app_id.is_empty() {
        return ShellTargetMode::PrefixAppsFolderWithAppId;
    }
    if !path.is_empty() {
        return ShellTargetMode::PrefixAppsFolderWithPath;
    }
    ShellTargetMode::Empty
}

/// Resolves a shell target string from `path`, `app_id`, and [`ShellTargetFlags`].
#[must_use]
pub fn resolve_shell_target(path: &str, app_id: &str, flags: ShellTargetFlags) -> String {
    match classify_shell_target(path, app_id, flags) {
        ShellTargetMode::Empty => String::new(),
        ShellTargetMode::UsePathDirectly => path.to_owned(),
        ShellTargetMode::PrefixAppsFolderWithAppId => format!("shell:AppsFolder\\{app_id}"),
        ShellTargetMode::PrefixAppsFolderWithPath => format!("shell:AppsFolder\\{path}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_system_actions_and_shell_targets() {
        assert_eq!(
            classify_system_action("vnotch-action:hibernate"),
            (SystemActionKind::Hibernate, 250)
        );
        assert_eq!(
            classify_system_action("vnotch-action:shutdown"),
            (SystemActionKind::Shutdown, 3000)
        );
        assert!(!is_target_string_safe("  \t "));
        assert!(!is_target_string_safe("bad\r\n.txt"));
        assert!(is_apps_folder_target("SHELL:APPSFOLDER\\Calc"));
        assert_eq!(
            classify_shell_target(
                r"\\server\app.exe",
                "",
                ShellTargetFlags {
                    is_unc: true,
                    exists_on_disk: false
                }
            ),
            ShellTargetMode::Empty
        );
        assert_eq!(
            classify_shell_target("missing", "Vendor.App!Id", ShellTargetFlags::default()),
            ShellTargetMode::PrefixAppsFolderWithAppId
        );
    }
}
