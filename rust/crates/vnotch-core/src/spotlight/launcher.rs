//! Target validation and system action classification for Spotlight launcher.

use super::catalog::{SpotlightResultKind, is_known_system_target, requires_system_confirmation};
use super::visibility::starts_with_icase;

const BLOCKED_OPEN_EXTENSIONS: &[&str] = &[
    ".hta",
    ".scf",
    ".library-ms",
    ".url",
    ".vbs",
    ".vbe",
    ".js",
    ".jse",
    ".wsf",
    ".wsh",
    ".pif",
    ".scr",
];

const DIRECT_ELEVATABLE_EXTENSIONS: &[&str] = &[".exe", ".msi", ".bat", ".cmd", ".msc", ".cpl"];

fn normalized_extension(target: &str) -> &str {
    let trimmed = target.trim_end_matches(|c: char| c.is_whitespace() || c == '.');
    super::visibility::get_extension(trimmed)
}

/// Returns `true` when `target` is a fully-qualified local drive path (`X:\...`), non-UNC, and free of ADS colons.
#[must_use]
pub fn is_local_qualified_path(target: &str) -> bool {
    if !is_target_string_safe(target)
        || !super::visibility::is_path_fully_qualified(target)
        || super::visibility::is_unc_path(target)
    {
        return false;
    }
    let bytes = target.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
        && !target[2..].contains(':')
}

/// Returns `true` when `target` has a dangerous active/script/remote-shortcut extension blocked from open.
#[must_use]
pub fn is_blocked_open_extension(target: &str) -> bool {
    let ext = normalized_extension(target);
    BLOCKED_OPEN_EXTENSIONS
        .iter()
        .any(|blocked| ext.eq_ignore_ascii_case(blocked))
}

/// Returns `true` when `target` has an extension eligible for direct `"runas"` elevation.
#[must_use]
pub fn is_directly_elevatable_extension(target: &str) -> bool {
    let ext = normalized_extension(target);
    DIRECT_ELEVATABLE_EXTENSIONS
        .iter()
        .any(|allowed| ext.eq_ignore_ascii_case(allowed))
}

/// Returns `true` when `target` is a `.lnk` shortcut path.
#[must_use]
pub fn is_lnk_shortcut(target: &str) -> bool {
    normalized_extension(target).eq_ignore_ascii_case(".lnk")
}

/// Returns `true` when a resolved `.lnk` target is a local fully-qualified `.exe` or `.msi`.
#[must_use]
pub fn is_elevatable_shortcut_target(resolved_target: &str) -> bool {
    if !is_local_qualified_path(resolved_target) {
        return false;
    }
    let ext = normalized_extension(resolved_target);
    ext.eq_ignore_ascii_case(".exe") || ext.eq_ignore_ascii_case(".msi")
}

/// Filesystem facts supplied by the platform adapter.
#[derive(Clone, Copy, Default)]
pub struct TargetFacts {
    /// Target is an existing regular file.
    pub file: bool,
    /// Target is an existing directory.
    pub directory: bool,
}

fn is_valid_capability_target(
    kind: SpotlightResultKind,
    target: &str,
    local_qualified: bool,
    facts: TargetFacts,
) -> bool {
    match kind {
        SpotlightResultKind::Application => {
            is_apps_folder_target(target)
                || (local_qualified
                    && !is_blocked_open_extension(target)
                    && (facts.file || facts.directory))
        }
        SpotlightResultKind::File => local_qualified && facts.file,
        SpotlightResultKind::Folder => local_qualified && facts.directory,
        SpotlightResultKind::Settings | SpotlightResultKind::SystemAction => {
            is_known_system_target(kind, target)
        }
        SpotlightResultKind::Calculation => false,
    }
}

/// Launcher capability bits: valid, reveal, elevate, copy and confirmation required.
#[must_use]
pub fn target_capabilities(kind: SpotlightResultKind, target: &str, facts: TargetFacts) -> u32 {
    if kind == SpotlightResultKind::Calculation {
        return if target.trim().is_empty() { 0 } else { 8 };
    }
    if !is_target_string_safe(target) || super::visibility::is_unc_path(target) {
        return 0;
    }
    let local_qualified = is_local_qualified_path(target);
    if !is_valid_capability_target(kind, target, local_qualified, facts) {
        return 0;
    }
    let reveal = matches!(
        kind,
        SpotlightResultKind::File | SpotlightResultKind::Folder
    ) || kind == SpotlightResultKind::Application && facts.file;
    let elevate = facts.file
        && local_qualified
        && matches!(
            kind,
            SpotlightResultKind::Application | SpotlightResultKind::File
        )
        && (is_directly_elevatable_extension(target) || is_lnk_shortcut(target));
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

    #[test]
    fn enforces_qualified_local_paths_and_blocked_extensions() {
        assert!(is_local_qualified_path(r"C:\Tools\app.exe"));
        assert!(!is_local_qualified_path("app.exe"));
        assert!(!is_local_qualified_path(r"C:relative.exe"));
        assert!(!is_local_qualified_path(r"\\server\share\app.exe"));
        assert!(!is_local_qualified_path(r"C:\Tools\app.exe:stream"));

        for blocked in [
            r"C:\a.hta",
            r"C:\a.scf",
            r"C:\a.library-ms",
            r"C:\a.url",
            r"C:\a.vbs",
            r"C:\a.vbe",
            r"C:\a.js",
            r"C:\a.jse",
            r"C:\a.wsf",
            r"C:\a.wsh",
            r"C:\a.pif",
            r"C:\a.scr",
            r"C:\a.HTA.",
        ] {
            assert!(
                is_blocked_open_extension(blocked),
                "expected blocked: {blocked}"
            );
        }
        assert!(!is_blocked_open_extension(r"C:\a.exe"));
    }

    #[test]
    fn enforces_elevation_capabilities_and_shortcut_targets() {
        let file_facts = TargetFacts {
            file: true,
            directory: false,
        };
        assert_eq!(
            target_capabilities(SpotlightResultKind::File, "relative.exe", file_facts),
            0
        );
        assert_eq!(
            target_capabilities(SpotlightResultKind::File, r"C:\notes.txt", file_facts) & 4,
            0
        );
        assert_ne!(
            target_capabilities(SpotlightResultKind::File, r"C:\tool.exe", file_facts) & 4,
            0
        );
        assert_ne!(
            target_capabilities(SpotlightResultKind::File, r"C:\app.lnk", file_facts) & 4,
            0
        );
        assert!(is_elevatable_shortcut_target(r"C:\Program Files\app.exe"));
        assert!(!is_elevatable_shortcut_target(r"C:\Scripts\run.bat"));
        assert!(!is_elevatable_shortcut_target(r"\\server\share\app.exe"));
    }
}
