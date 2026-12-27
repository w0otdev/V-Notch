//! Safe installation cleanup planning, runtime log removal, and verified file deletion.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::VnCoreError;
use crate::seam::FileReparseInspector;
use crate::security::paths::{
    SafeDeleteMode, is_directory_attr, is_reparse_point_attr, safe_delete_path,
};

use super::manifest::read_manifest_from_dir;
use super::paths::validate_directory;
use super::{
    APP_EXE_NAME, APP_NAME, MANIFEST_FILE_NAME, RUNTIME_LOG_FILE_NAMES,
    TEMP_INSTALLER_ARTIFACT_NAMES,
};

/// Real OS/test seam for atomic open -> SHA-256 verify -> `FileDispositionInfo` delete.
pub trait AtomicVerifyDeleter: Send + Sync {
    /// Verifies `path` matches `expected_sha256` and deletes it atomically (`true` if deleted/absent, `false` if modified/preserved).
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on sharing violation, blocked reparse point, or OS failure.
    fn verify_and_delete(&self, path: &Path, expected_sha256: &str) -> Result<bool, VnCoreError>;

    /// Removes one validated empty directory without following reparse points.
    ///
    /// Returns `Ok(true)` if removed, `Ok(false)` if absent, or `Err` on failure.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on blocked reparse point, non-empty directory, or OS failure.
    fn remove_empty_dir(&self, path: &Path) -> Result<bool, VnCoreError> {
        match fs::remove_dir(path) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(VnCoreError::Failure(e.to_string())),
        }
    }
}

/// Single owned file scheduled for verified deletion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupTarget {
    /// Relative path inside the installation directory.
    pub relative_path: String,
    /// Normalized full path on disk.
    pub full_path: PathBuf,
    /// Expected 64-hex SHA-256 digest.
    pub sha256: String,
}

/// Complete installation cleanup plan produced without spawning subprocesses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupPlan {
    /// Validated installation directory root.
    pub install_dir: PathBuf,
    /// Manifest-owned files to verify and delete.
    pub targets: Vec<CleanupTarget>,
    /// Top-level runtime logs matching `vnotch-debug.log*` / `vnotch-crash.log*`.
    pub runtime_logs: Vec<PathBuf>,
    /// Root temp installer/sidecar files to delete.
    pub temp_artifacts: Vec<PathBuf>,
    /// Non-`.recovery` subdirectories under `%TEMP%\V-Notch` to delete.
    pub temp_vnotch_subdirs: Vec<PathBuf>,
}

/// Builds a [`CleanupPlan`] for `install_dir` (and optional `temp_dir`) after preflight validation.
///
/// # Errors
/// Returns [`VnCoreError`] if `install_dir` is invalid, lacks `V-Notch.exe`, or has a corrupt manifest.
pub fn plan_install_cleanup(
    install_dir: &Path,
    temp_dir: Option<&Path>,
    inspector: &dyn FileReparseInspector,
    is_network_drive: &dyn Fn(&str) -> bool,
) -> Result<CleanupPlan, VnCoreError> {
    let dir_str = install_dir
        .to_str()
        .ok_or(VnCoreError::InvalidArg("install_dir must be valid UTF-8"))?;
    let normalized = validate_directory(dir_str, inspector, is_network_drive)?;
    let root = PathBuf::from(&normalized);
    if !root.join(APP_EXE_NAME).is_file() {
        return Err(VnCoreError::Failure(
            "The installation directory does not contain V-Notch.exe.".to_owned(),
        ));
    }

    let entries = read_manifest_from_dir(&root, inspector)?;
    let targets = entries
        .into_iter()
        .map(|entry| CleanupTarget {
            full_path: root.join(&entry.path),
            relative_path: entry.path,
            sha256: entry.sha256,
        })
        .collect();

    let runtime_logs = collect_runtime_logs(&root)?;
    let (temp_artifacts, temp_vnotch_subdirs) = match temp_dir {
        Some(td) => collect_temp_artifacts(td, inspector),
        None => (Vec::new(), Vec::new()),
    };

    Ok(CleanupPlan {
        install_dir: root,
        targets,
        runtime_logs,
        temp_artifacts,
        temp_vnotch_subdirs,
    })
}

fn collect_runtime_logs(install_dir: &Path) -> Result<Vec<PathBuf>, VnCoreError> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    for name in RUNTIME_LOG_FILE_NAMES {
        let candidate = install_dir.join(name);
        if candidate.is_file() && seen.insert(name.to_ascii_lowercase()) {
            found.push(candidate);
        }
    }
    if install_dir.is_dir() {
        let entries = fs::read_dir(install_dir).map_err(|e| VnCoreError::Failure(e.to_string()))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            if (lower.starts_with("vnotch-debug.log") || lower.starts_with("vnotch-crash.log"))
                && seen.insert(lower)
            {
                found.push(path);
            }
        }
    }
    Ok(found)
}

fn collect_temp_artifacts(
    temp_dir: &Path,
    inspector: &dyn FileReparseInspector,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    if !temp_dir.is_dir() {
        return (Vec::new(), Vec::new());
    }
    let mut root_files = Vec::new();
    for name in TEMP_INSTALLER_ARTIFACT_NAMES {
        let path = temp_dir.join(name);
        if path.is_file() {
            root_files.push(path);
        }
    }

    let mut subdirs = Vec::new();
    let vnotch_temp = temp_dir.join(APP_NAME);
    if vnotch_temp.is_dir()
        && let Ok(Some(meta)) = inspector.inspect_entry(&vnotch_temp)
        && !is_reparse_point_attr(meta.attributes)
        && let Ok(entries) = fs::read_dir(&vnotch_temp)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let is_recovery = entry
                .file_name()
                .to_str()
                .is_some_and(|n| n.to_ascii_lowercase().ends_with(".recovery"));
            if !is_recovery {
                subdirs.push(path);
            }
        }
    }
    (root_files, subdirs)
}

/// Removes top-level V-Notch runtime and crash logs from `dir` safely.
///
/// # Errors
/// Returns [`VnCoreError`] if directory validation or deletion fails.
pub fn remove_runtime_logs(
    dir: &Path,
    inspector: &dyn FileReparseInspector,
    is_network_drive: &dyn Fn(&str) -> bool,
) -> Result<(), VnCoreError> {
    let Some(dir_str) = dir.to_str() else {
        return Err(VnCoreError::InvalidArg("directory must be valid UTF-8"));
    };
    if dir_str.trim().is_empty() || !dir.is_dir() {
        return Ok(());
    }
    let normalized = validate_directory(dir_str, inspector, is_network_drive)?;
    let root = Path::new(&normalized);
    for log_path in collect_runtime_logs(root)? {
        if log_path.is_file() {
            safe_delete_path(&log_path, SafeDeleteMode::File, &[], inspector)?;
        }
    }
    Ok(())
}

/// Removes temp installer artifacts and non-`.recovery` `%TEMP%\V-Notch` subdirectories.
///
/// # Errors
/// Returns [`VnCoreError`] if deleting top-level installer artifacts fails.
pub fn remove_temp_installer_artifacts(
    temp_dir: &Path,
    inspector: &dyn FileReparseInspector,
) -> Result<(), VnCoreError> {
    if !temp_dir.is_dir() {
        return Ok(());
    }
    let (root_files, subdirs) = collect_temp_artifacts(temp_dir, inspector);
    for file in root_files {
        if file.is_file() {
            safe_delete_path(&file, SafeDeleteMode::File, &[], inspector)?;
        }
    }
    for sub in subdirs {
        let _ = safe_delete_path(&sub, SafeDeleteMode::Directory, &[], inspector);
    }
    Ok(())
}

/// Deletes runtime logs, SHA-256-verified manifest files, manifest, and empty directories.
///
/// Returns `Ok(true)` if any modified/unverified file was preserved.
///
/// # Errors
/// Returns [`VnCoreError`] if directory/manifest validation or atomic deletion fails.
pub fn remove_installed_app_files(
    dir: &Path,
    inspector: &dyn FileReparseInspector,
    is_network_drive: &dyn Fn(&str) -> bool,
    deleter: &dyn AtomicVerifyDeleter,
) -> Result<bool, VnCoreError> {
    let Some(dir_str) = dir.to_str() else {
        return Err(VnCoreError::InvalidArg("directory must be valid UTF-8"));
    };
    if dir_str.trim().is_empty() || !dir.is_dir() {
        return Ok(false);
    }
    let normalized = validate_directory(dir_str, inspector, is_network_drive)?;
    let root = PathBuf::from(&normalized);
    remove_runtime_logs(&root, inspector, is_network_drive)?;

    let targets = read_manifest_from_dir(&root, inspector)?;
    let mut preserved = false;
    for entry in &targets {
        let target_path = root.join(&entry.path);
        if !target_path.exists() {
            continue;
        }
        if !deleter.verify_and_delete(&target_path, &entry.sha256)? {
            preserved = true;
        }
    }

    let manifest_path = root.join(MANIFEST_FILE_NAME);
    if !preserved && manifest_path.is_file() {
        safe_delete_path(&manifest_path, SafeDeleteMode::File, &[], inspector)?;
    }

    prune_empty_dirs(&root, &targets, inspector, deleter);
    if !preserved {
        let _ = try_remove_safe_empty_dir(&root, inspector, deleter);
    }
    Ok(preserved)
}

fn try_remove_safe_empty_dir(
    dir: &Path,
    inspector: &dyn FileReparseInspector,
    deleter: &dyn AtomicVerifyDeleter,
) -> bool {
    let Ok(Some(meta)) = inspector.inspect_entry(dir) else {
        return false;
    };
    if is_reparse_point_attr(meta.attributes) || !is_directory_attr(meta.attributes) {
        return false;
    }
    matches!(deleter.remove_empty_dir(dir), Ok(true))
}

fn prune_empty_dirs(
    root: &Path,
    targets: &[super::manifest::InstalledFile],
    inspector: &dyn FileReparseInspector,
    deleter: &dyn AtomicVerifyDeleter,
) {
    let root_str = root.to_string_lossy();
    for entry in targets {
        let full = root.join(&entry.path);
        let mut parent = full.parent();
        while let Some(dir) = parent {
            let dir_str = dir.to_string_lossy();
            if dir_str.eq_ignore_ascii_case(&root_str)
                || !dir_str
                    .get(..root_str.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(&root_str))
            {
                break;
            }
            if !try_remove_safe_empty_dir(dir, inspector, deleter) {
                break;
            }
            parent = dir.parent();
        }
    }
}

/// Returns `true` when `name` is exactly 32 ASCII hexadecimal characters (`vn_app_file_cleanup_is_guid_name`).
#[must_use]
pub fn is_guid_name(name: &str) -> bool {
    name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Returns `true` when `name` matches `<destination>.<32-hex-guid>.tmp` (`vn_app_file_cleanup_is_atomic_temporary`).
#[must_use]
pub fn is_atomic_temporary(name: &str, destination: &str) -> bool {
    let expected_len = destination.len().saturating_add(37);
    if name.len() != expected_len || !name.is_char_boundary(destination.len()) {
        return false;
    }
    let (prefix, rest) = name.split_at(destination.len());
    if !prefix.eq_ignore_ascii_case(destination) {
        return false;
    }
    let Some(after_dot) = rest.strip_prefix('.') else {
        return false;
    };
    if after_dot.len() != 36 || !after_dot.is_char_boundary(32) {
        return false;
    }
    let (guid, ext) = after_dot.split_at(32);
    ext.eq_ignore_ascii_case(".tmp") && is_guid_name(guid)
}

/// Metrics describing a cleanup candidate file (`vn_app_file_cleanup_should_delete_candidate`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CleanupCandidateMetrics {
    /// File age in 100ns ticks.
    pub age_ticks: i64,
    /// Minimum protected age in 100ns ticks.
    pub min_age_ticks: i64,
    /// Retention horizon in 100ns ticks.
    pub retention_ticks: i64,
    /// Current total directory size in bytes.
    pub total_bytes: i64,
    /// Configured byte budget cap.
    pub max_bytes: i64,
}

/// Evaluates whether a cleanup candidate file should be deleted (`vn_app_file_cleanup_should_delete_candidate`).
#[must_use]
pub const fn should_delete_candidate(metrics: CleanupCandidateMetrics) -> bool {
    if metrics.age_ticks < metrics.min_age_ticks {
        return false;
    }
    !(metrics.age_ticks < metrics.retention_ticks && metrics.total_bytes <= metrics.max_bytes)
}

fn chars_eq_icase(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

/// Returns `true` when `path` equals `active` or either is a direct/nested child of the other (`vn_app_file_cleanup_is_path_relation_protected`).
#[must_use]
pub fn is_path_relation_protected(path: &str, active: &str) -> bool {
    let mut ia = path.chars();
    let mut ib = active.chars();
    loop {
        match (ia.next(), ib.next()) {
            (Some(ca), Some(cb)) => {
                if !chars_eq_icase(ca, cb) {
                    return false;
                }
            }
            (None | Some('\\'), None) | (None, Some('\\')) => return true,
            _ => return false,
        }
    }
}

/// Declarative file/directory cleanup policy evaluated by the native sweeper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupPolicySpec {
    /// Target directory root to sweep.
    pub root: String,
    /// `true` to match immediate subdirectories; `false` to match immediate files.
    pub directories: bool,
    /// `0 = Any`, `1 = GuidName`, `2 = RoamingAtomics`, `3 = ExactNames`.
    pub match_kind: u32,
    /// Case-insensitive exact filenames when `match_kind == 3`.
    #[serde(default)]
    pub exact_names: Vec<String>,
    /// Maximum retention horizon in 100ns ticks.
    pub retention_ticks: i64,
    /// Directory byte quota cap.
    pub max_bytes: i64,
    /// Minimum age before quota/retention eviction in 100ns ticks.
    pub min_age_ticks: i64,
}

impl CleanupPolicySpec {
    /// Returns `true` when top-level entry `name` satisfies this policy's matcher.
    #[must_use]
    pub fn matches_name(&self, name: &str) -> bool {
        match self.match_kind {
            0 => true,
            1 => is_guid_name(name),
            2 => {
                is_atomic_temporary(name, "settings.json")
                    || is_atomic_temporary(name, "spotlight-usage.json")
                    || name == "spotlight-usage.preferences.json.tmp"
            }
            3 => self
                .exact_names
                .iter()
                .any(|item| item.eq_ignore_ascii_case(name)),
            _ => false,
        }
    }
}

/// Batch request payload passed to `vn_app_file_cleanup_sweep_v2`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupSweepRequest {
    /// Policies evaluated in order under a shared scan budget.
    pub policies: Vec<CleanupPolicySpec>,
    /// Reference timestamp as Win32 `FILETIME` (100ns ticks since `1601-01-01` UTC).
    pub now_file_time: i64,
    /// Maximum filesystem entries visited before aborting the sweep.
    pub entry_limit: usize,
    /// Maximum wall-clock sweep duration in milliseconds.
    pub time_limit_ms: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seam::FileEntryMeta;
    use crate::setup::manifest::{InstallManifest, InstalledFile, hash_file_sha256_upper};

    struct StdInspector;
    impl FileReparseInspector for StdInspector {
        fn inspect_entry(&self, path: &Path) -> Result<Option<FileEntryMeta>, VnCoreError> {
            match fs::symlink_metadata(path) {
                Ok(m) => Ok(Some(FileEntryMeta {
                    attributes: if m.is_dir() { 0x10 } else { 0x80 },
                    reparse_tag: 0,
                })),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(VnCoreError::Failure(e.to_string())),
            }
        }
    }

    struct StdVerifyDeleter;
    impl AtomicVerifyDeleter for StdVerifyDeleter {
        fn verify_and_delete(
            &self,
            path: &Path,
            expected_sha256: &str,
        ) -> Result<bool, VnCoreError> {
            if !path.exists() {
                return Ok(true);
            }
            let actual = hash_file_sha256_upper(path, &StdInspector)?;
            if !actual.eq_ignore_ascii_case(expected_sha256) {
                return Ok(false);
            }
            fs::remove_file(path).map_err(|e| VnCoreError::Failure(e.to_string()))?;
            Ok(true)
        }
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn remove_installed_app_files_deletes_verified_clean_dir() {
        let base = std::env::temp_dir().join(format!("vnotch-clean1-{}", std::process::id()));
        let clean = base.join("clean");
        fs::create_dir_all(clean.join("lib")).unwrap();
        let exe = clean.join("V-Notch.exe");
        let dll = clean.join("lib").join("helper.dll");
        fs::write(&exe, b"exe").unwrap();
        fs::write(&dll, b"dll").unwrap();
        fs::write(clean.join("vnotch-debug.log"), b"log").unwrap();

        let manifest = InstallManifest {
            version: 2,
            files: vec![
                InstalledFile {
                    path: "V-Notch.exe".to_owned(),
                    sha256: hash_file_sha256_upper(&exe, &StdInspector).unwrap(),
                },
                InstalledFile {
                    path: "lib/helper.dll".to_owned(),
                    sha256: hash_file_sha256_upper(&dll, &StdInspector)
                        .unwrap()
                        .to_ascii_lowercase(),
                },
            ],
        };
        fs::write(
            clean.join(MANIFEST_FILE_NAME),
            serde_json::to_string(&manifest).unwrap(),
        )
        .unwrap();

        let preserved =
            remove_installed_app_files(&clean, &StdInspector, &|_| false, &StdVerifyDeleter)
                .unwrap();
        assert!(!preserved);
        assert!(!clean.exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn remove_installed_app_files_preserves_tampered_file() {
        let base = std::env::temp_dir().join(format!("vnotch-clean2-{}", std::process::id()));
        let partial = base.join("partial");
        fs::create_dir_all(&partial).unwrap();
        let edited = partial.join("user.json");
        fs::write(&edited, b"orig").unwrap();
        let part_manifest = InstallManifest {
            version: 2,
            files: vec![InstalledFile {
                path: "user.json".to_owned(),
                sha256: hash_file_sha256_upper(&edited, &StdInspector).unwrap(),
            }],
        };
        fs::write(
            partial.join(MANIFEST_FILE_NAME),
            serde_json::to_string(&part_manifest).unwrap(),
        )
        .unwrap();
        fs::write(&edited, b"modified").unwrap();

        let preserved =
            remove_installed_app_files(&partial, &StdInspector, &|_| false, &StdVerifyDeleter)
                .unwrap();
        assert!(preserved);
        assert!(edited.exists());
        assert!(partial.join(MANIFEST_FILE_NAME).exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn app_file_cleanup_predicates_match_policy() {
        let guid = "0123456789abcdefABCDEF0123456789";
        assert!(is_guid_name(guid));
        assert!(!is_guid_name("0123456789abcdef"));
        assert!(!is_guid_name("0123456789abcdefABCDEF012345678g"));

        let temp = format!("Settings.JSON.{guid}.TMP");
        assert!(is_atomic_temporary(&temp, "settings.json"));
        assert!(!is_atomic_temporary(&temp, "other.json"));
        assert!(!is_atomic_temporary(
            "settings.json.1234.tmp",
            "settings.json"
        ));

        let should_del = |age_ticks, min_age_ticks, retention_ticks, total_bytes, max_bytes| {
            should_delete_candidate(CleanupCandidateMetrics {
                age_ticks,
                min_age_ticks,
                retention_ticks,
                total_bytes,
                max_bytes,
            })
        };
        assert!(!should_del(10, 20, 100, 1000, 500));
        assert!(!should_del(50, 20, 100, 400, 500));
        assert!(should_del(50, 20, 100, 600, 500));
        assert!(should_del(100, 20, 100, 400, 500));

        assert!(is_path_relation_protected(r"C:\App\Data", r"c:\app\data"));
        assert!(is_path_relation_protected(
            r"C:\App\Data\sub",
            r"c:\app\data"
        ));
        assert!(is_path_relation_protected(r"C:\App", r"c:\app\data"));
        assert!(!is_path_relation_protected(r"C:\App2", r"c:\app"));
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn prune_empty_dirs_skips_reparse_directories() {
        struct ReparseSubdirInspector {
            blocked: PathBuf,
        }
        impl FileReparseInspector for ReparseSubdirInspector {
            fn inspect_entry(&self, path: &Path) -> Result<Option<FileEntryMeta>, VnCoreError> {
                if path == self.blocked {
                    return Ok(Some(FileEntryMeta {
                        attributes: 0x10 | 0x400,
                        reparse_tag: 0xA000_0003,
                    }));
                }
                StdInspector.inspect_entry(path)
            }
        }

        let base = std::env::temp_dir().join(format!("vnotch-prune-rep-{}", std::process::id()));
        let sub = base.join("junction_sub");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&sub).unwrap();
        let inspector = ReparseSubdirInspector {
            blocked: sub.clone(),
        };
        let targets = vec![InstalledFile {
            path: "junction_sub/a.dll".to_owned(),
            sha256: "0".repeat(64),
        }];

        prune_empty_dirs(&base, &targets, &inspector, &StdVerifyDeleter);
        assert!(sub.exists());
        let _ = fs::remove_dir_all(&base);
    }
}
