//! Atomic install/upgrade state machine, rollback recovery, and initial settings creation.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::error::VnCoreError;
use crate::seam::FileReparseInspector;
use crate::security::paths::{
    SafeDeleteMode, is_directory_attr, is_reparse_point_attr, paths_overlap, safe_delete_path,
    validate_delete_path,
};
use crate::settings::{CURRENT_SETTINGS_VERSION, NotchSettings};

use super::manifest::{
    InstallManifest, InstalledFile, hash_file_sha256_upper, read_manifest_from_dir,
};
use super::paths::{normalize_windows_drive_path, validate_directory, validate_install_directory};
use super::{APP_EXE_NAME, MANIFEST_FILE_NAME};

/// Options passed to [`execute_install`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupInstallOptions {
    /// Directory containing staged V-Notch payload files.
    pub source_directory: String,
    /// Target installation directory.
    pub install_directory: String,
    /// Whether to add `HKCU\...\Run` startup registration.
    pub start_with_windows: bool,
    /// Selected UI language code (e.g. `"en"`, `"vi"`).
    #[serde(default = "default_language")]
    pub language: String,
}

fn default_language() -> String {
    "en".to_owned()
}

/// Coarse installation stage codes aligned with `VnSetupProgressPod::stage_code`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SetupStage {
    /// Stopping running `V-Notch.exe` processes.
    StopApp = 0,
    /// Creating or preparing target directories.
    PrepDir = 1,
    /// Copying payload files and writing manifest.
    CopyFile = 2,
    /// Creating Desktop and Start Menu shortcuts.
    Shortcuts = 3,
    /// Updating `HKCU\...\Run` startup preference.
    Startup = 4,
    /// Writing Windows Add/Remove Programs & App registry entries.
    Registry = 5,
    /// Writing initial `settings.json` when absent.
    Settings = 6,
    /// Installation completed.
    Done = 7,
}

/// Progress update emitted by [`execute_install`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupProgress {
    /// Current installation stage.
    pub stage: SetupStage,
    /// Localization key for status display.
    pub status_key: &'static str,
    /// Optional relative path argument for formatting.
    pub detail: Option<String>,
    /// Current 1-based file/step index.
    pub current_step: u32,
    /// Total file count.
    pub total_steps: u32,
    /// Whether progress bar should render indeterminate.
    pub is_indeterminate: bool,
}

/// Outcome returned by [`execute_install`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupInstallOutcome {
    /// Normalized installation directory path.
    pub install_directory: String,
    /// Number of payload files installed.
    pub installed_file_count: usize,
    /// Non-empty path to recovery folder when unowned modified files were backed up.
    pub preserved_recovery_dir: Option<PathBuf>,
}

/// Parameters controlling an atomic [`execute_install`] transaction.
pub struct InstallRequest<'a> {
    /// Source, target, startup, and language options.
    pub options: &'a SetupInstallOptions,
    /// Unique isolated recovery backup folder for this attempt.
    pub recovery_dir: &'a Path,
    /// Optional cooperative cancellation flag checked before commit.
    pub cancel: Option<&'a AtomicBool>,
}

/// Real OS/test seam for side effects during installation.
pub trait SetupInstallHost {
    /// Reparse-point inspector for path validation.
    fn inspector(&self) -> &dyn FileReparseInspector;

    /// Returns `true` when `root` (`X:\`) is a network drive.
    fn is_network_drive(&self, root: &str) -> bool;

    /// Stops any other running `V-Notch.exe` instances.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if running processes fail to exit within timeout.
    fn stop_running_instances(&mut self) -> Result<(), VnCoreError>;

    /// Copies `src` to `dst`, retrying transient sharing/lock violations.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if copying fails permanently.
    fn copy_file_with_retry(&mut self, src: &Path, dst: &Path) -> Result<(), VnCoreError>;

    /// Restores a backed-up file during pre-commit rollback (clearing read-only attributes if needed).
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if restoration fails.
    fn restore_backup_file(&mut self, saved: &Path, target: &Path) -> Result<(), VnCoreError> {
        fs::copy(saved, target)
            .map(|_| ())
            .map_err(|e| VnCoreError::Failure(e.to_string()))
    }

    /// Creates Desktop and Start Menu `.lnk` shortcuts.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if COM shortcut creation fails.
    fn create_shortcuts(
        &mut self,
        installed_exe: &Path,
        install_dir: &Path,
    ) -> Result<(), VnCoreError>;

    /// Updates `HKCU\...\Run` startup registration.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if registry access fails.
    fn configure_startup(
        &mut self,
        installed_exe: &Path,
        start_with_windows: bool,
    ) -> Result<(), VnCoreError>;

    /// Writes ARP and `Software\V-Notch` registry keys.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if registry access fails.
    fn register_uninstall(
        &mut self,
        installed_exe: &Path,
        install_dir: &Path,
    ) -> Result<(), VnCoreError>;

    /// Initializes `settings.json` with `language` when absent.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if initialization fails.
    fn save_settings(&mut self, language: &str) -> Result<(), VnCoreError>;
}

/// Creates `settings_path` with `language` and `CURRENT_SETTINGS_VERSION` only if absent.
///
/// # Errors
/// Returns [`VnCoreError`] if serialization or file creation fails.
pub fn initialize_settings_file(settings_path: &Path, language: &str) -> Result<(), VnCoreError> {
    if settings_path.exists() {
        return Ok(());
    }
    if let Some(parent) = settings_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    }
    let settings = NotchSettings {
        language: language.to_owned(),
        personalization_pending: true,
        settings_version: CURRENT_SETTINGS_VERSION,
        ..NotchSettings::default()
    };
    let json =
        serde_json::to_string_pretty(&settings).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(settings_path)
        .map_err(|e| VnCoreError::Failure(e.to_string()))?;
    file.write_all(json.as_bytes())
        .map_err(|e| VnCoreError::Failure(e.to_string()))
}

struct PayloadEntry {
    source_path: PathBuf,
    relative_path: String,
}

struct InstallRecoveryState {
    backup_dir: PathBuf,
    originals: Vec<(PathBuf, Option<PathBuf>)>,
    unowned_backups: HashSet<PathBuf>,
    committed: bool,
}

struct InstallContext<'a> {
    options: &'a SetupInstallOptions,
    install_dir: &'a Path,
    payload: &'a [PayloadEntry],
    previous_files: &'a HashMap<String, String>,
    cancel: Option<&'a AtomicBool>,
    host: &'a mut dyn SetupInstallHost,
    state: InstallRecoveryState,
    on_progress: &'a mut dyn FnMut(SetupProgress),
}

/// Executes atomic installation/upgrade with pre-commit rollback and unowned-file backup.
///
/// # Errors
/// Returns [`VnCoreError`] if validation, copy, rollback, or post-install registration fails.
pub fn execute_install(
    request: &InstallRequest<'_>,
    host: &mut dyn SetupInstallHost,
    on_progress: &mut dyn FnMut(SetupProgress),
) -> Result<SetupInstallOutcome, VnCoreError> {
    let (_source_dir, install_dir, payload) = prepare_install_inputs(request.options, host)?;
    let install_path = PathBuf::from(&install_dir);
    let previous_files = load_previous_map(&install_path, host.inspector())?;

    validate_delete_path(request.recovery_dir, &[], host.inspector())?;
    fs::create_dir_all(request.recovery_dir).map_err(|e| VnCoreError::Failure(e.to_string()))?;

    let mut ctx = InstallContext {
        options: request.options,
        install_dir: &install_path,
        payload: &payload,
        previous_files: &previous_files,
        cancel: request.cancel,
        host,
        state: InstallRecoveryState {
            backup_dir: request.recovery_dir.to_path_buf(),
            originals: Vec::with_capacity(payload.len() + 1),
            unowned_backups: HashSet::new(),
            committed: false,
        },
        on_progress,
    };

    let run_res = run_install_transaction(&mut ctx);
    finalize_install_transaction(run_res, &mut ctx, &install_dir)
}

fn prepare_install_inputs(
    options: &SetupInstallOptions,
    host: &dyn SetupInstallHost,
) -> Result<(String, String, Vec<PayloadEntry>), VnCoreError> {
    let inspector = host.inspector();
    let source_dir = normalize_windows_drive_path(&options.source_directory);
    let install_dir = validate_install_directory(&options.install_directory, inspector, &|r| {
        host.is_network_drive(r)
    })?;
    if paths_overlap(&source_dir, &install_dir) {
        return Err(VnCoreError::InvalidArg(
            "The installation payload and destination must be separate folders.",
        ));
    }
    let source_path = Path::new(&source_dir);
    if !source_path.is_dir() {
        return Err(VnCoreError::Failure(format!(
            "Source directory not found: {source_dir}"
        )));
    }
    if !source_path.join(APP_EXE_NAME).is_file() {
        return Err(VnCoreError::Failure(format!(
            "Source executable not found: {}",
            source_path.join(APP_EXE_NAME).display()
        )));
    }
    validate_delete_path(source_path, &[], inspector)?;
    let mut payload = Vec::new();
    collect_payload_recursive(source_path, source_path, inspector, &mut payload)?;
    payload.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    if payload.is_empty() {
        return Err(VnCoreError::Failure(
            "Installation payload is empty.".to_owned(),
        ));
    }
    Ok((source_dir, install_dir, payload))
}

fn collect_payload_recursive(
    root: &Path,
    dir: &Path,
    inspector: &dyn FileReparseInspector,
    out: &mut Vec<PayloadEntry>,
) -> Result<(), VnCoreError> {
    let entries = fs::read_dir(dir).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    for entry in entries {
        let entry = entry.map_err(|e| VnCoreError::Failure(e.to_string()))?;
        let path = entry.path();
        validate_delete_path(&path, &[], inspector)?;
        if path.is_dir() {
            collect_payload_recursive(root, &path, inspector, out)?;
        } else if let Ok(rel) = path.strip_prefix(root) {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if !rel_str.eq_ignore_ascii_case(MANIFEST_FILE_NAME) {
                out.push(PayloadEntry {
                    source_path: path,
                    relative_path: rel_str,
                });
            }
        }
    }
    Ok(())
}

fn normalize_manifest_key(rel_path: &str) -> String {
    rel_path.replace('\\', "/").to_ascii_lowercase()
}

fn join_manifest_rel_path(root: &Path, rel_path: &str) -> PathBuf {
    rel_path
        .split(['/', '\\'])
        .filter(|seg| !seg.is_empty())
        .fold(root.to_path_buf(), |acc, seg| acc.join(seg))
}

fn load_previous_map(
    install_dir: &Path,
    inspector: &dyn FileReparseInspector,
) -> Result<HashMap<String, String>, VnCoreError> {
    let entries = read_manifest_from_dir(install_dir, inspector)?;
    let mut map = HashMap::with_capacity(entries.len());
    for entry in entries {
        map.insert(normalize_manifest_key(&entry.path), entry.sha256);
    }
    Ok(map)
}

fn run_install_transaction(ctx: &mut InstallContext<'_>) -> Result<(), VnCoreError> {
    check_cancelled(ctx.cancel)?;
    emit_indeterminate(
        ctx.on_progress,
        SetupStage::StopApp,
        "setup.install.closingRunning",
    );
    ctx.host.stop_running_instances()?;

    check_cancelled(ctx.cancel)?;
    emit_indeterminate(
        ctx.on_progress,
        SetupStage::PrepDir,
        "setup.install.preparingFolder",
    );
    fs::create_dir_all(ctx.install_dir).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    validate_delete_path(ctx.install_dir, &[], ctx.host.inspector())?;

    let total = u32::try_from(ctx.payload.len()).unwrap_or(u32::MAX);
    copy_payload_files(ctx, total)?;
    check_cancelled(ctx.cancel)?;

    let owned_paths = write_new_manifest(
        ctx.install_dir,
        ctx.payload,
        ctx.host.inspector(),
        &mut ctx.state,
    )?;
    ctx.state.committed = true;

    prune_stale_files(
        ctx.install_dir,
        &owned_paths,
        ctx.previous_files,
        ctx.host.inspector(),
    );
    run_post_commit_steps(ctx, total)
}

fn check_cancelled(cancel: Option<&AtomicBool>) -> Result<(), VnCoreError> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(VnCoreError::Cancelled);
    }
    Ok(())
}

fn emit_indeterminate(
    on_progress: &mut dyn FnMut(SetupProgress),
    stage: SetupStage,
    status_key: &'static str,
) {
    on_progress(SetupProgress {
        stage,
        status_key,
        detail: None,
        current_step: 0,
        total_steps: 0,
        is_indeterminate: true,
    });
}

fn copy_payload_files(ctx: &mut InstallContext<'_>, total: u32) -> Result<(), VnCoreError> {
    for (idx, item) in ctx.payload.iter().enumerate() {
        check_cancelled(ctx.cancel)?;
        let dst = join_manifest_rel_path(ctx.install_dir, &item.relative_path);
        if let Some(parent) = dst.parent() {
            let parent_str = parent.to_string_lossy();
            validate_directory(&parent_str, ctx.host.inspector(), &|r| {
                ctx.host.is_network_drive(r)
            })?;
            fs::create_dir_all(parent).map_err(|e| VnCoreError::Failure(e.to_string()))?;
        }
        validate_delete_path(&dst, &[], ctx.host.inspector())?;
        ensure_not_reparse_file(&dst, ctx.host.inspector())?;
        backup_existing_file(&dst, &item.relative_path, ctx)?;
        ctx.host.copy_file_with_retry(&item.source_path, &dst)?;
        (ctx.on_progress)(SetupProgress {
            stage: SetupStage::CopyFile,
            status_key: "setup.install.installingFile",
            detail: Some(item.relative_path.clone()),
            current_step: u32::try_from(idx + 1).unwrap_or(total),
            total_steps: total,
            is_indeterminate: false,
        });
    }
    Ok(())
}

fn ensure_not_reparse_file(
    dst: &Path,
    inspector: &dyn FileReparseInspector,
) -> Result<(), VnCoreError> {
    if let Some(meta) = inspector.inspect_entry(dst)?
        && is_reparse_point_attr(meta.attributes)
    {
        return Err(VnCoreError::Failure(
            "Installation cannot replace file links.".to_owned(),
        ));
    }
    Ok(())
}

fn is_regular_non_reparse_file(
    path: &Path,
    inspector: &dyn FileReparseInspector,
) -> Result<bool, VnCoreError> {
    let Some(meta) = inspector.inspect_entry(path)? else {
        return Ok(false);
    };
    if is_reparse_point_attr(meta.attributes) {
        return Err(VnCoreError::Failure(
            "Installation cannot replace file links.".to_owned(),
        ));
    }
    if let Ok(sm) = fs::symlink_metadata(path)
        && sm.file_type().is_symlink()
    {
        return Err(VnCoreError::Failure(
            "Installation cannot replace file links.".to_owned(),
        ));
    }
    Ok(!is_directory_attr(meta.attributes))
}

fn copy_file_create_new(
    src: &Path,
    dst: &Path,
    inspector: &dyn FileReparseInspector,
) -> Result<(), VnCoreError> {
    validate_delete_path(src, &[], inspector)?;
    validate_delete_path(dst, &[], inspector)?;
    ensure_not_reparse_file(dst, inspector)?;
    let mut input = fs::File::open(src).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dst)
        .map_err(|e| VnCoreError::Failure(e.to_string()))?;
    let res = std::io::copy(&mut input, &mut output)
        .and_then(|_| output.sync_all())
        .map_err(|e| VnCoreError::Failure(e.to_string()));
    if res.is_err() {
        let _ = fs::remove_file(dst);
    }
    res
}

fn backup_existing_file(
    dst: &Path,
    rel_path: &str,
    ctx: &mut InstallContext<'_>,
) -> Result<(), VnCoreError> {
    if !is_regular_non_reparse_file(dst, ctx.host.inspector())? {
        ctx.state.originals.push((dst.to_path_buf(), None));
        return Ok(());
    }
    let saved = ctx
        .state
        .backup_dir
        .join(ctx.state.originals.len().to_string());
    copy_file_create_new(dst, &saved, ctx.host.inspector())?;
    ctx.state
        .originals
        .push((dst.to_path_buf(), Some(saved.clone())));

    let key = normalize_manifest_key(rel_path);
    let owned = ctx.previous_files.get(&key).is_some_and(|expected| {
        hash_file_sha256_upper(&saved, ctx.host.inspector())
            .is_ok_and(|actual| actual.eq_ignore_ascii_case(expected))
    });
    if !owned {
        ctx.state.unowned_backups.insert(saved);
    }
    Ok(())
}

fn write_new_manifest(
    install_dir: &Path,
    payload: &[PayloadEntry],
    inspector: &dyn FileReparseInspector,
    state: &mut InstallRecoveryState,
) -> Result<HashSet<String>, VnCoreError> {
    let manifest_path = install_dir.join(MANIFEST_FILE_NAME);
    validate_delete_path(&manifest_path, &[], inspector)?;
    ensure_not_reparse_file(&manifest_path, inspector)?;
    if !state.originals.iter().any(|(p, _)| p == &manifest_path) {
        let saved = if is_regular_non_reparse_file(&manifest_path, inspector)? {
            let s = state.backup_dir.join("manifest");
            copy_file_create_new(&manifest_path, &s, inspector)?;
            Some(s)
        } else {
            None
        };
        state.originals.push((manifest_path.clone(), saved));
    }

    let mut files = Vec::with_capacity(payload.len());
    let mut owned = HashSet::with_capacity(payload.len());
    for item in payload {
        let full_path = join_manifest_rel_path(install_dir, &item.relative_path);
        let sha256 = hash_file_sha256_upper(&full_path, inspector)?;
        owned.insert(normalize_manifest_key(&item.relative_path));
        files.push(InstalledFile {
            path: item.relative_path.clone(),
            sha256,
        });
    }
    let doc = InstallManifest { version: 2, files };
    let json = serde_json::to_string(&doc).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    write_manifest_atomic(install_dir, &manifest_path, &json, inspector)?;
    Ok(owned)
}

static MANIFEST_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn verify_and_rename_manifest(
    tmp: &Path,
    manifest_path: &Path,
    inspector: &dyn FileReparseInspector,
) -> Result<(), VnCoreError> {
    validate_delete_path(manifest_path, &[], inspector)?;
    ensure_not_reparse_file(manifest_path, inspector)?;
    fs::rename(tmp, manifest_path).map_err(|e| VnCoreError::Failure(e.to_string()))
}

fn write_manifest_atomic(
    install_dir: &Path,
    manifest_path: &Path,
    json: &str,
    inspector: &dyn FileReparseInspector,
) -> Result<(), VnCoreError> {
    validate_delete_path(install_dir, &[], inspector)?;
    for _ in 0..8 {
        let seq = MANIFEST_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = install_dir.join(format!(
            "{MANIFEST_FILE_NAME}.{}.{seq:08x}.tmp",
            std::process::id()
        ));
        validate_delete_path(&tmp, &[], inspector)?;
        let mut f = match OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(VnCoreError::Failure(err.to_string())),
        };
        let write_res = f
            .write_all(json.as_bytes())
            .and_then(|()| f.sync_all())
            .map_err(|e| VnCoreError::Failure(e.to_string()))
            .and_then(|()| {
                drop(f);
                verify_and_rename_manifest(&tmp, manifest_path, inspector)
            });
        if write_res.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        return write_res;
    }
    Err(VnCoreError::Failure(
        "failed to create unique temporary manifest file".to_owned(),
    ))
}

fn prune_stale_files(
    install_dir: &Path,
    owned_paths: &HashSet<String>,
    previous_files: &HashMap<String, String>,
    inspector: &dyn FileReparseInspector,
) {
    for (rel_lower, expected_sha) in previous_files {
        if owned_paths.contains(rel_lower) {
            continue;
        }
        let stale = join_manifest_rel_path(install_dir, rel_lower);
        if stale.is_file()
            && hash_file_sha256_upper(&stale, inspector)
                .is_ok_and(|actual| actual.eq_ignore_ascii_case(expected_sha))
        {
            let _ = safe_delete_path(&stale, SafeDeleteMode::File, &[], inspector);
        }
    }
}

fn run_post_commit_steps(ctx: &mut InstallContext<'_>, total: u32) -> Result<(), VnCoreError> {
    let exe_path = ctx.install_dir.join(APP_EXE_NAME);
    emit_ctx_step(
        ctx,
        SetupStage::Shortcuts,
        "setup.install.creatingShortcuts",
        total,
    );
    ctx.host.create_shortcuts(&exe_path, ctx.install_dir)?;
    emit_ctx_step(
        ctx,
        SetupStage::Startup,
        "setup.install.savingStartup",
        total,
    );
    ctx.host
        .configure_startup(&exe_path, ctx.options.start_with_windows)?;
    emit_ctx_step(
        ctx,
        SetupStage::Registry,
        "setup.install.registeringUninstall",
        total,
    );
    ctx.host.register_uninstall(&exe_path, ctx.install_dir)?;
    emit_ctx_step(
        ctx,
        SetupStage::Settings,
        "setup.install.savingPreferences",
        total,
    );
    ctx.host.save_settings(&ctx.options.language)?;
    emit_ctx_step(ctx, SetupStage::Done, "setup.install.complete", total);
    Ok(())
}

fn emit_ctx_step(ctx: &mut InstallContext<'_>, stage: SetupStage, key: &'static str, total: u32) {
    (ctx.on_progress)(SetupProgress {
        stage,
        status_key: key,
        detail: None,
        current_step: total,
        total_steps: total,
        is_indeterminate: false,
    });
}

fn finalize_install_transaction(
    run_res: Result<(), VnCoreError>,
    ctx: &mut InstallContext<'_>,
    install_dir: &str,
) -> Result<SetupInstallOutcome, VnCoreError> {
    if let Err(err) = run_res {
        if !ctx.state.committed {
            rollback_pre_commit(&ctx.state, ctx.host, &err)?;
        }
        cleanup_recovery_folder(&ctx.state, ctx.host.inspector());
        return Err(err);
    }
    let preserved = cleanup_recovery_folder(&ctx.state, ctx.host.inspector());
    Ok(SetupInstallOutcome {
        install_directory: install_dir.to_owned(),
        installed_file_count: ctx.payload.len(),
        preserved_recovery_dir: preserved,
    })
}

fn rollback_pre_commit(
    state: &InstallRecoveryState,
    host: &mut dyn SetupInstallHost,
    original_err: &VnCoreError,
) -> Result<(), VnCoreError> {
    let mut errors = Vec::new();
    for (target, backup) in state.originals.iter().rev() {
        let res = match backup {
            None => safe_delete_path(target, SafeDeleteMode::File, &[], host.inspector())
                .map_err(|e| e.to_string()),
            Some(saved) => host
                .restore_backup_file(saved, target)
                .map_err(|e| e.to_string()),
        };
        if let Err(msg) = res {
            errors.push(msg);
        }
    }
    if !errors.is_empty() {
        let _ = write_restore_map(&state.backup_dir, &state.originals, None, host.inspector());
        return Err(VnCoreError::Failure(format!(
            "Installation rollback failed ({original_err}): {}; recovery copies remain at {}",
            errors.join("; "),
            state.backup_dir.display()
        )));
    }
    Ok(())
}

fn cleanup_recovery_folder(
    state: &InstallRecoveryState,
    inspector: &dyn FileReparseInspector,
) -> Option<PathBuf> {
    if state.committed && !state.unowned_backups.is_empty() {
        for (_, saved_opt) in &state.originals {
            if let Some(saved) = saved_opt
                && !state.unowned_backups.contains(saved)
            {
                let _ = safe_delete_path(saved, SafeDeleteMode::File, &[], inspector);
            }
        }
        let _ = write_restore_map(
            &state.backup_dir,
            &state.originals,
            Some(&state.unowned_backups),
            inspector,
        );
        return Some(state.backup_dir.clone());
    }
    let _ = safe_delete_path(&state.backup_dir, SafeDeleteMode::Directory, &[], inspector);
    None
}

fn write_restore_map(
    backup_dir: &Path,
    originals: &[(PathBuf, Option<PathBuf>)],
    filter: Option<&HashSet<PathBuf>>,
    inspector: &dyn FileReparseInspector,
) -> Result<(), VnCoreError> {
    let mut map: BTreeMap<String, Option<String>> = BTreeMap::new();
    for (target, saved) in originals {
        let include = match (saved, filter) {
            (Some(s), Some(allowed)) => allowed.contains(s),
            (_, Some(_)) => false,
            (_, None) => true,
        };
        if include {
            map.insert(
                target.to_string_lossy().into_owned(),
                saved.as_ref().map(|p| p.to_string_lossy().into_owned()),
            );
        }
    }
    let json = serde_json::to_string(&map).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    let map_path = backup_dir.join("restore-map.json");
    validate_delete_path(&map_path, &[], inspector)?;
    ensure_not_reparse_file(&map_path, inspector)?;
    safe_delete_path(&map_path, SafeDeleteMode::File, &[], inspector)?;
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&map_path)
        .map_err(|e| VnCoreError::Failure(e.to_string()))?;
    f.write_all(json.as_bytes())
        .and_then(|()| f.sync_all())
        .map_err(|e| VnCoreError::Failure(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seam::FileEntryMeta;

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

    struct TestInstallHost {
        inspector: StdInspector,
        fail_stop: bool,
        trace: Vec<String>,
        settings_path: PathBuf,
    }

    impl SetupInstallHost for TestInstallHost {
        fn inspector(&self) -> &dyn FileReparseInspector {
            &self.inspector
        }

        fn is_network_drive(&self, _root: &str) -> bool {
            false
        }

        fn stop_running_instances(&mut self) -> Result<(), VnCoreError> {
            self.trace.push("stop".to_owned());
            if self.fail_stop {
                return Err(VnCoreError::Failure("simulated stop failure".to_owned()));
            }
            Ok(())
        }

        fn copy_file_with_retry(&mut self, src: &Path, dst: &Path) -> Result<(), VnCoreError> {
            fs::copy(src, dst).map_err(|e| VnCoreError::Failure(e.to_string()))?;
            Ok(())
        }

        fn create_shortcuts(&mut self, exe: &Path, dir: &Path) -> Result<(), VnCoreError> {
            self.trace
                .push(format!("shortcuts:{}|{}", exe.display(), dir.display()));
            Ok(())
        }

        fn configure_startup(
            &mut self,
            exe: &Path,
            start_with_windows: bool,
        ) -> Result<(), VnCoreError> {
            self.trace
                .push(format!("startup:{}|{start_with_windows}", exe.display()));
            Ok(())
        }

        fn register_uninstall(&mut self, exe: &Path, dir: &Path) -> Result<(), VnCoreError> {
            self.trace
                .push(format!("register:{}|{}", exe.display(), dir.display()));
            Ok(())
        }

        fn save_settings(&mut self, language: &str) -> Result<(), VnCoreError> {
            self.trace.push(format!("settings:{language}"));
            initialize_settings_file(&self.settings_path, language)
        }
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn pre_commit_stop_failure_rolls_back_and_removes_recovery() {
        let base = std::env::temp_dir().join(format!("vnotch-inst-fail-{}", std::process::id()));
        let (src, dest, rec) = (
            base.join("src"),
            base.join("dest"),
            base.join("r1.recovery"),
        );
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&dest).unwrap();
        fs::write(src.join(APP_EXE_NAME), b"exe-v1").unwrap();
        fs::write(dest.join(APP_EXE_NAME), b"user-custom-exe").unwrap();

        let mut host = TestInstallHost {
            inspector: StdInspector,
            fail_stop: true,
            trace: Vec::new(),
            settings_path: base.join("settings.json"),
        };
        let opts = SetupInstallOptions {
            source_directory: src.to_string_lossy().into_owned(),
            install_directory: dest.to_string_lossy().into_owned(),
            start_with_windows: true,
            language: "vi".to_owned(),
        };
        let req = InstallRequest {
            options: &opts,
            recovery_dir: &rec,
            cancel: None,
        };
        assert!(execute_install(&req, &mut host, &mut |_| {}).is_err());
        assert_eq!(
            fs::read(dest.join(APP_EXE_NAME)).unwrap(),
            b"user-custom-exe"
        );
        assert!(!rec.exists());
        let _ = fs::remove_dir_all(&base);
    }

    fn run_test_install(
        src: &Path,
        dest: &Path,
        rec: &Path,
        start_with_windows: bool,
    ) -> SetupInstallOutcome {
        let mut host = TestInstallHost {
            inspector: StdInspector,
            fail_stop: false,
            trace: Vec::new(),
            settings_path: rec.with_extension("settings.json"),
        };
        let opts = SetupInstallOptions {
            source_directory: src.to_string_lossy().into_owned(),
            install_directory: dest.to_string_lossy().into_owned(),
            start_with_windows,
            language: "vi".to_owned(),
        };
        execute_install(
            &InstallRequest {
                options: &opts,
                recovery_dir: rec,
                cancel: None,
            },
            &mut host,
            &mut |_| {},
        )
        .unwrap()
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn install_preserves_unowned_backup_and_upgrade_prunes_stale() {
        let base = std::env::temp_dir().join(format!("vnotch-inst-ok-{}", std::process::id()));
        let (src1, src2, dest) = (base.join("src1"), base.join("src2"), base.join("dest"));
        fs::create_dir_all(&src1).unwrap();
        fs::create_dir_all(&src2).unwrap();
        fs::create_dir_all(&dest).unwrap();
        fs::write(src1.join(APP_EXE_NAME), b"exe-v1").unwrap();
        fs::write(src1.join("stale.dll"), b"stale-v1").unwrap();
        fs::write(src1.join(MANIFEST_FILE_NAME), b"{}").unwrap();
        fs::write(dest.join(APP_EXE_NAME), b"user-custom-exe").unwrap();

        let rec2 = base.join("r2.recovery");
        let out1 = run_test_install(&src1, &dest, &rec2, true);
        assert_eq!(out1.installed_file_count, 2);
        let map: BTreeMap<String, String> =
            serde_json::from_str(&fs::read_to_string(rec2.join("restore-map.json")).unwrap())
                .unwrap();
        let saved = map
            .get(&dest.join(APP_EXE_NAME).to_string_lossy().into_owned())
            .unwrap();
        assert_eq!(fs::read(saved).unwrap(), b"user-custom-exe");

        fs::write(src2.join(APP_EXE_NAME), b"exe-v2").unwrap();
        let rec3 = base.join("r3.recovery");
        let out2 = run_test_install(&src2, &dest, &rec3, false);
        assert_eq!(out2.preserved_recovery_dir, None);
        assert!(!dest.join("stale.dll").exists());
        assert!(!rec3.exists());
        let _ = fs::remove_dir_all(&base);
    }

    fn seed_forward_slash_v1_install(dest: &Path) {
        fs::create_dir_all(dest.join("sub")).unwrap();
        let pairs = [
            (APP_EXE_NAME, &b"exe-v1"[..]),
            ("sub/app.dll", &b"dll-v1"[..]),
            ("sub/old.dll", &b"old-v1"[..]),
        ];
        let mut files = Vec::with_capacity(pairs.len());
        for (rel, content) in pairs {
            let full = join_manifest_rel_path(dest, rel);
            fs::write(&full, content).unwrap();
            files.push(InstalledFile {
                path: rel.to_owned(),
                sha256: hash_file_sha256_upper(&full, &StdInspector).unwrap(),
            });
        }
        let prev = InstallManifest { version: 2, files };
        fs::write(
            dest.join(MANIFEST_FILE_NAME),
            serde_json::to_string(&prev).unwrap(),
        )
        .unwrap();
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn upgrade_over_forward_slash_v2_manifest_preserves_owned_files() {
        let base = std::env::temp_dir().join(format!("vnotch-inst-slash-{}", std::process::id()));
        let (src_v2, dest) = (base.join("src_v2"), base.join("dest"));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(src_v2.join("sub")).unwrap();
        seed_forward_slash_v1_install(&dest);

        fs::write(src_v2.join(APP_EXE_NAME), b"exe-v2").unwrap();
        fs::write(src_v2.join("sub").join("app.dll"), b"dll-v2").unwrap();
        let rec = base.join("upgrade.recovery");
        let outcome = run_test_install(&src_v2, &dest, &rec, false);

        assert_eq!(outcome.preserved_recovery_dir, None);
        assert!(!rec.exists());
        assert_eq!(
            fs::read(dest.join("sub").join("app.dll")).unwrap(),
            b"dll-v2"
        );
        assert!(!dest.join("sub").join("old.dll").exists());
        let written_files = crate::setup::manifest::parse_manifest_str(
            &fs::read_to_string(dest.join(MANIFEST_FILE_NAME)).unwrap(),
        )
        .unwrap();
        assert!(written_files.iter().any(|f| f.path == "sub/app.dll"));
        let _ = fs::remove_dir_all(&base);
    }
}
