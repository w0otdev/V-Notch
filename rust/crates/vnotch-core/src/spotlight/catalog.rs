//! Built-in Spotlight system catalog, system command scoring, and system executable scoring.

use crate::settings::search::{get_normalized_score, normalize};

use super::visibility::{equals_icase, get_extension, get_file_name, get_stem, starts_with_icase};

/// Result category matching C# `VNotch.Models.SpotlightResultKind`.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum SpotlightResultKind {
    /// Launchable application or executable shortcut.
    Application = 0,
    /// Document or regular file.
    File = 1,
    /// Filesystem directory.
    Folder = 2,
    /// Inline calculator expression result.
    Calculation = 3,
    /// Windows `ms-settings:` URI page.
    Settings = 4,
    /// Built-in system power or shell action (`vnotch-action:*`, `shell:RecycleBinFolder`).
    SystemAction = 5,
}

impl SpotlightResultKind {
    /// Converts a raw ABI `i32` discriminant into [`SpotlightResultKind`].
    #[must_use]
    pub const fn from_i32(raw: i32) -> Option<Self> {
        match raw {
            0 => Some(Self::Application),
            1 => Some(Self::File),
            2 => Some(Self::Folder),
            3 => Some(Self::Calculation),
            4 => Some(Self::Settings),
            5 => Some(Self::SystemAction),
            _ => None,
        }
    }
}

/// Target template classification for a built-in catalog entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogTargetTemplate {
    /// Relative executable resolved under `%SystemRoot%`.
    WindowsTool(&'static str),
    /// Relative executable resolved under `%SystemRoot%\System32`.
    SystemTool(&'static str),
    /// Direct URI or shell target (`ms-settings:*`, `vnotch-action:*`, `shell:*`).
    Direct(&'static str),
}

/// Static definition of a Spotlight system catalog entry (`SpotlightSystemCatalog.cs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemCatalogEntry {
    /// Localization suffix under `spotlight.system.<key>`.
    pub key: &'static str,
    /// Result kind.
    pub kind: SpotlightResultKind,
    /// Target template or URI.
    pub target: CatalogTargetTemplate,
    /// Segoe Fluent Icon glyph.
    pub glyph: &'static str,
    /// Semicolon-separated fallback label + search keywords.
    pub keywords: &'static str,
    /// Whether launching requires explicit user confirmation.
    pub confirm: bool,
}

impl SystemCatalogEntry {
    /// Resolves the concrete Windows target string using `windows_dir` and `system32_dir`.
    #[must_use]
    pub fn resolve_target(&self, windows_dir: &str, system32_dir: &str) -> String {
        match self.target {
            CatalogTargetTemplate::WindowsTool(file) => join_win_path(windows_dir, file),
            CatalogTargetTemplate::SystemTool(file) => join_win_path(system32_dir, file),
            CatalogTargetTemplate::Direct(uri) => (*uri).to_owned(),
        }
    }

    /// Returns the fallback English title before the first `;` in `keywords`.
    #[must_use]
    pub fn fallback_title(&self) -> &'static str {
        let len = extract_fallback_len(self.keywords);
        &self.keywords[..len]
    }
}

fn join_win_path(base: &str, file: &str) -> String {
    let trimmed = base.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        file.to_owned()
    } else {
        format!("{trimmed}\\{file}")
    }
}

const fn tool(
    key: &'static str,
    file: &'static str,
    keywords: &'static str,
    windows_root: bool,
) -> SystemCatalogEntry {
    SystemCatalogEntry {
        key,
        kind: SpotlightResultKind::Application,
        target: if windows_root {
            CatalogTargetTemplate::WindowsTool(file)
        } else {
            CatalogTargetTemplate::SystemTool(file)
        },
        glyph: "\u{E713}",
        keywords,
        confirm: false,
    }
}

const fn setting(
    key: &'static str,
    target: &'static str,
    keywords: &'static str,
) -> SystemCatalogEntry {
    SystemCatalogEntry {
        key,
        kind: SpotlightResultKind::Settings,
        target: CatalogTargetTemplate::Direct(target),
        glyph: "\u{E713}",
        keywords,
        confirm: false,
    }
}

const fn action_confirmed(
    key: &'static str,
    target: &'static str,
    glyph: &'static str,
    keywords: &'static str,
) -> SystemCatalogEntry {
    SystemCatalogEntry {
        key,
        kind: SpotlightResultKind::SystemAction,
        target: CatalogTargetTemplate::Direct(target),
        glyph,
        keywords,
        confirm: true,
    }
}

const fn action_immediate(
    key: &'static str,
    target: &'static str,
    glyph: &'static str,
    keywords: &'static str,
) -> SystemCatalogEntry {
    SystemCatalogEntry {
        key,
        kind: SpotlightResultKind::SystemAction,
        target: CatalogTargetTemplate::Direct(target),
        glyph,
        keywords,
        confirm: false,
    }
}

/// Complete built-in Spotlight system catalog (40 entries matching `SpotlightSystemCatalog.cs`).
pub const SYSTEM_CATALOG_ENTRIES: &[SystemCatalogEntry] = &[
    tool(
        "registry",
        "regedit.exe",
        "Registry Editor;regedit;trinh sua so dang ky",
        true,
    ),
    tool(
        "taskManager",
        "Taskmgr.exe",
        "Task Manager;taskmgr;quan ly tac vu",
        false,
    ),
    tool(
        "resourceMonitor",
        "resmon.exe",
        "Resource Monitor;resmon;giam sat tai nguyen",
        false,
    ),
    tool(
        "controlPanel",
        "control.exe",
        "Control Panel;bang dieu khien",
        false,
    ),
    tool(
        "terminal",
        "cmd.exe",
        "Command Prompt;cmd;dong lenh",
        false,
    ),
    tool(
        "powershell",
        r"WindowsPowerShell\v1.0\powershell.exe",
        "Windows PowerShell;powershell",
        false,
    ),
    tool("services", "services.msc", "Services;dich vu", false),
    tool(
        "deviceManager",
        "devmgmt.msc",
        "Device Manager;devmgmt;quan ly thiet bi",
        false,
    ),
    tool(
        "diskManager",
        "diskmgmt.msc",
        "Disk Management;diskmgmt;quan ly o dia",
        false,
    ),
    tool(
        "eventViewer",
        "eventvwr.msc",
        "Event Viewer;eventvwr;nhat ky su kien",
        false,
    ),
    tool(
        "remoteDesktop",
        "mstsc.exe",
        "Remote Desktop;mstsc;ket noi may tinh tu xa",
        false,
    ),
    setting(
        "settingsHome",
        "ms-settings:",
        "Windows Settings;settings;cai dat windows",
    ),
    setting(
        "display",
        "ms-settings:display",
        "Display;screen;resolution;brightness;man hinh;do phan giai;do sang",
    ),
    setting(
        "sound",
        "ms-settings:sound",
        "Sound;audio;volume;am thanh;loa;am luong",
    ),
    setting("bluetooth", "ms-settings:bluetooth", "Bluetooth"),
    setting(
        "wifi",
        "ms-settings:network-wifi",
        "Wi-Fi;wifi;wireless;mang khong day",
    ),
    setting(
        "network",
        "ms-settings:network-status",
        "Network;internet;mang",
    ),
    setting("vpn", "ms-settings:network-vpn", "VPN"),
    setting(
        "apps",
        "ms-settings:appsfeatures",
        "Installed apps;uninstall apps;ung dung da cai;go ung dung",
    ),
    setting(
        "defaultApps",
        "ms-settings:defaultapps",
        "Default apps;ung dung mac dinh",
    ),
    setting(
        "startup",
        "ms-settings:startupapps",
        "Startup apps;ung dung khoi dong",
    ),
    setting(
        "storage",
        "ms-settings:storagesense",
        "Storage;disk space;dung luong;luu tru",
    ),
    setting(
        "power",
        "ms-settings:powersleep",
        "Power;sleep;battery;nguon;pin;che do ngu",
    ),
    setting(
        "notifications",
        "ms-settings:notifications",
        "Notifications;thong bao",
    ),
    setting(
        "personalization",
        "ms-settings:personalization",
        "Personalization;themes;background;ca nhan hoa;hinh nen;chu de",
    ),
    setting("taskbar", "ms-settings:taskbar", "Taskbar;thanh tac vu"),
    setting(
        "dateTime",
        "ms-settings:dateandtime",
        "Date and time;clock;ngay gio;dong ho",
    ),
    setting(
        "language",
        "ms-settings:regionlanguage",
        "Language;region;ngon ngu;khu vuc",
    ),
    setting(
        "accounts",
        "ms-settings:yourinfo",
        "Accounts;user;tai khoan;nguoi dung",
    ),
    setting("privacy", "ms-settings:privacy", "Privacy;quyen rieng tu"),
    setting(
        "update",
        "ms-settings:windowsupdate",
        "Windows Update;cap nhat windows",
    ),
    setting(
        "recovery",
        "ms-settings:recovery",
        "Recovery;reset PC;khoi phuc;dat lai may tinh",
    ),
    setting(
        "about",
        "ms-settings:about",
        "About PC;system information;thong tin may tinh;gioi thieu",
    ),
    action_immediate(
        "recycleBin",
        "shell:RecycleBinFolder",
        "\u{E74D}",
        "Open Recycle Bin;recycle bin;trash;thung rac;mo thung rac",
    ),
    action_immediate(
        "lock",
        "vnotch-action:lock",
        "\u{E72E}",
        "Lock computer;lock;khoa may",
    ),
    action_confirmed(
        "restart",
        "vnotch-action:restart",
        "\u{E777}",
        "Restart computer;restart;reboot;khoi dong lai",
    ),
    action_confirmed(
        "shutdown",
        "vnotch-action:shutdown",
        "\u{E7E8}",
        "Shut down;shutdown;power off;tat may",
    ),
    action_confirmed(
        "signOut",
        "vnotch-action:signOut",
        "\u{E8AC}",
        "Sign out;log out;logoff;dang xuat",
    ),
    action_confirmed(
        "hibernate",
        "vnotch-action:hibernate",
        "\u{E708}",
        "Hibernate;ngu dong",
    ),
    action_confirmed(
        "advancedRestart",
        "vnotch-action:advancedRestart",
        "\u{E777}",
        "Restart with advanced boot options;advanced startup;khoi dong nang cao",
    ),
];

/// Launchable system executable extensions (`SystemFileSearchProvider.cpp`).
pub const LAUNCHABLE_SYSTEM_EXTENSIONS: &[&str] = &[".cpl", ".msc", ".exe", ".com", ".cmd", ".bat"];

/// Returns the byte length of the fallback title before the first `;` in `keywords`.
#[must_use]
pub fn extract_fallback_len(keywords: &str) -> usize {
    keywords.find(';').unwrap_or(keywords.len())
}

/// Returns `true` when localized `text` is blank or unchanged from `key`.
#[must_use]
pub fn should_use_fallback(text: &str, key: &str) -> bool {
    text.trim().is_empty() || text == key
}

/// Finds a built-in catalog entry matching `target` (direct URI or tool suffix).
#[must_use]
pub fn find_system_entry_by_target(target: &str) -> Option<&'static SystemCatalogEntry> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return None;
    }
    for entry in SYSTEM_CATALOG_ENTRIES {
        match entry.target {
            CatalogTargetTemplate::Direct(uri) => {
                if equals_icase(trimmed, uri) {
                    return Some(entry);
                }
            }
            CatalogTargetTemplate::WindowsTool(file)
            | CatalogTargetTemplate::SystemTool(file) => {
                if equals_icase(trimmed, file) || ends_with_path_suffix(trimmed, file) {
                    return Some(entry);
                }
            }
        }
    }
    None
}

fn ends_with_path_suffix(path: &str, suffix: &str) -> bool {
    let norm = path.replace('/', "\\");
    if norm.len() <= suffix.len() {
        return false;
    }
    let prefix_end = norm.len() - suffix.len();
    if !norm.is_char_boundary(prefix_end) {
        return false;
    }
    norm.as_bytes()[prefix_end - 1] == b'\\' && equals_icase(&norm[prefix_end..], suffix)
}

/// Returns `true` when `(kind, target)` identifies a known built-in catalog item.
#[must_use]
pub fn is_known_system_target(kind: SpotlightResultKind, target: &str) -> bool {
    find_system_entry_by_target(target).is_some_and(|e| e.kind == kind)
}

/// Returns `true` when `(kind, target)` requires user confirmation before execution.
#[must_use]
pub fn requires_system_confirmation(kind: SpotlightResultKind, target: &str) -> bool {
    find_system_entry_by_target(target).is_some_and(|e| e.kind == kind && e.confirm)
}

/// Scores one normalized term against `norm_query` (`SystemCommandProvider.cpp`).
#[must_use]
pub fn score_normalized_command_term(term: &str, norm_query: &str) -> f64 {
    if term.is_empty() || norm_query.is_empty() {
        return 0.0;
    }
    if term == norm_query {
        return 1450.0;
    }
    if term.starts_with(norm_query) {
        let diff = term.chars().count().saturating_sub(norm_query.chars().count());
        let penalty = i32::try_from(diff.min(100)).unwrap_or(100);
        return 1250.0 - f64::from(penalty);
    }
    if term.split(' ').any(|w| w == norm_query) {
        return 1100.0;
    }
    if get_normalized_score(term, norm_query, false) > 0 {
        return 850.0;
    }
    0.0
}

/// Scores a system command entry across `;`-separated `keywords`, `title`, and `file_name`.
#[must_use]
pub fn score_system_command_entry(
    keywords: &str,
    title: &str,
    file_name: &str,
    norm_query: &str,
) -> f64 {
    if norm_query.is_empty() {
        return 0.0;
    }
    let mut best = 0.0f64;
    for raw_term in keywords.split(';') {
        let norm_term = normalize(raw_term, None);
        best = best.max(score_normalized_command_term(&norm_term, norm_query));
    }
    if !title.is_empty() {
        let norm_title = normalize(title, None);
        best = best.max(score_normalized_command_term(&norm_title, norm_query));
    }
    if !file_name.is_empty() {
        let norm_file = normalize(file_name, None);
        best = best.max(score_normalized_command_term(&norm_file, norm_query));
    }
    best
}

/// Returns `true` when `ext` is a launchable system file extension.
#[must_use]
pub fn is_launchable_system_ext(ext: &str) -> bool {
    LAUNCHABLE_SYSTEM_EXTENSIONS
        .iter()
        .any(|&allowed| equals_icase(ext, allowed))
}

/// Scores a system directory executable (`SystemFileSearchProvider.cpp`).
#[must_use]
pub fn score_system_file(kind: SpotlightResultKind, target: &str, requested: &str) -> f64 {
    if kind != SpotlightResultKind::Application || requested.is_empty() {
        return 0.0;
    }
    let name = get_file_name(target);
    let stem = get_stem(name);
    if equals_icase(name, requested)
        || equals_icase(stem, requested)
        || equals_icase(target, requested)
    {
        return 1200.0;
    }
    if starts_with_icase(stem, requested) {
        return 140.0;
    }
    if requested.chars().count() >= 3 && contains_icase(stem, requested) {
        return 80.0;
    }
    0.0
}

fn contains_icase(haystack: &str, needle: &str) -> bool {
    if haystack.is_ascii() && needle.is_ascii() {
        let hb = haystack.as_bytes();
        let nb = needle.as_bytes();
        return hb
            .windows(nb.len())
            .any(|w| w.eq_ignore_ascii_case(nb));
    }
    haystack
        .to_lowercase()
        .contains(&needle.to_lowercase())
}

/// Classifies a file in `System32` / `SysWOW64` / `Windows` for `SystemFileSearchProvider`.
#[must_use]
pub fn is_launchable_system_file(path: &str) -> bool {
    is_launchable_system_ext(get_extension(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_catalog_and_scoring_match_baseline() {
        assert_eq!(SYSTEM_CATALOG_ENTRIES.len(), 40);
        assert_eq!(extract_fallback_len("Display;screen;brightness"), 7);
        assert_eq!(extract_fallback_len("Bluetooth"), 9);
        assert!(is_known_system_target(
            SpotlightResultKind::Settings,
            "ms-settings:display"
        ));
        assert!(requires_system_confirmation(
            SpotlightResultKind::SystemAction,
            "vnotch-action:shutdown"
        ));
        assert!(!requires_system_confirmation(
            SpotlightResultKind::SystemAction,
            "vnotch-action:lock"
        ));

        let score = score_system_file(
            SpotlightResultKind::Application,
            r"C:\Sys\toolone.exe",
            "toolone",
        );
        assert!((score - 1200.0).abs() < 1e-9);
    }
}
