//! `SettingsStore`, `SettingsEditSession`, `PerformancePresetSession`, `.vns` export/import, and backup rotation.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::base64::{is_encrypted, unprotect_string};
use super::migrator::migrate_json_str;
use super::model::{CURRENT_SETTINGS_VERSION, LiquidGlassConfig, NotchSettings, SECRET_FIELD_KEYS};
use super::normalize::{
    PRIORITY_HIGH, PRIORITY_NORMAL, RestartCheckEndpoint, check_requires_restart,
    has_accepted_spotify_canvas_consent, is_generated_backup_name, normalize_process_priority,
    normalize_settings, trim_unicode_whitespace,
};
use crate::error::VnCoreError;
use crate::perf::presets::{
    PERF_SELECTION_BACKUP, PERF_SELECTION_CUSTOM, PerfPresetState, SelectionMatchFlags,
    apply_preset, decide_selection, is_valid_preset_id,
};
use crate::seam::{Clock, CrossProcessLock, FileReparseInspector, FileReplacer, SecretProtector};
use crate::security::paths::{SafeDeleteMode, safe_delete_path, validate_delete_path};

/// Maximum number of rolling `settings.bak-*.json` files kept on disk.
pub const MAX_SETTINGS_BACKUPS: usize = 10;
/// Maximum `.vns` import payload size (2 MiB).
pub const MAX_IMPORT_PAYLOAD_BYTES: usize = 2 * 1024 * 1024;
/// Standard `.vns` backup file name used by `PerformancePresetSession`.
pub const PRESET_BACKUP_FILE_NAME: &str = "performance-user-backup.vns";
const SAVE_MUTEX_TIMEOUT_MS: u32 = 5000;

static MONOTONIC_NONCE: AtomicU64 = AtomicU64::new(1);

fn next_hex_id32(seed_ns: u64) -> String {
    let seq = MONOTONIC_NONCE.fetch_add(1, Ordering::Relaxed);
    let mut hasher = Sha256::new();
    hasher.update(seed_ns.to_le_bytes());
    hasher.update(seq.to_le_bytes());
    let digest = hasher.finalize();
    crate::encode_hex_lower(&digest[..16])
}

/// Computes the Windows named-mutex name `Local\VNotch_Settings_<SHA256>` for `settings_path`.
#[must_use]
pub fn create_mutex_name(settings_path: &str) -> String {
    let resolved = resolve_full_path_for_mutex(settings_path);
    let normalized = strip_windows_verbatim_prefix(&resolved);
    let upper = normalized.to_uppercase();
    let digest = Sha256::digest(upper.as_bytes());
    format!(
        "Local\\VNotch_Settings_{}",
        crate::encode_hex_upper(&digest)
    )
}

fn resolve_full_path_for_mutex(settings_path: &str) -> String {
    let raw = Path::new(settings_path);
    if let Ok(canon) = fs::canonicalize(raw) {
        return canon.to_string_lossy().into_owned();
    }
    if let Some(parent) = raw.parent()
        && !parent.as_os_str().is_empty()
        && let Ok(canon_parent) = fs::canonicalize(parent)
        && let Some(file_name) = raw.file_name()
    {
        return canon_parent.join(file_name).to_string_lossy().into_owned();
    }
    std::path::absolute(raw)
        .unwrap_or_else(|_| PathBuf::from(settings_path))
        .to_string_lossy()
        .into_owned()
}

fn strip_windows_verbatim_prefix(path: &str) -> std::borrow::Cow<'_, str> {
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        return std::borrow::Cow::Owned(format!(r"\\{unc}"));
    }
    if let Some(rest) = path.strip_prefix(r"\\?\") {
        return std::borrow::Cow::Borrowed(rest);
    }
    std::borrow::Cow::Borrowed(path)
}

/// Validates a file path for safe settings persistence (rejects null bytes and `..` traversal).
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `path` is empty, contains `\0`, or contains `..`.
pub fn validate_settings_path(path: &str) -> Result<(), VnCoreError> {
    if trim_unicode_whitespace(path).is_empty() || path.contains('\0') {
        return Err(VnCoreError::InvalidArg("invalid settings file path"));
    }
    for comp in Path::new(path).components() {
        if matches!(comp, Component::ParentDir) {
            return Err(VnCoreError::InvalidArg(
                "settings path must not contain parent traversal",
            ));
        }
    }
    Ok(())
}

/// Converts a `NotchSettings` snapshot into the compact [`PerfPresetState`] projection.
#[must_use]
pub fn to_perf_preset_state(settings: &NotchSettings) -> PerfPresetState {
    let is_liquid_glass = settings.notch_style.eq_ignore_ascii_case("liquidglass")
        || settings.notch_style.eq_ignore_ascii_case("liquid-glass");
    let is_high = normalize_process_priority(&settings.process_priority) == PRIORITY_HIGH;
    PerfPresetState {
        auto_animation_fps: settings.auto_animation_fps,
        animation_fps: settings.animation_fps,
        enable_blur_effects: settings.enable_blur_effects,
        enable_subject_blur: settings.enable_subject_blur,
        enable_smart_crop: settings.enable_smart_crop,
        show_media_art_background: settings.show_media_art_background,
        enable_shadow: settings.enable_shadow,
        is_liquid_glass,
        use_gpu_refraction: settings.liquid_glass.use_gpu_refraction,
        use_ultimate_gpu: settings.liquid_glass.use_ultimate_gpu,
        glass_target_fps: settings.liquid_glass.target_fps,
        gpu_preference: settings.gpu_preference.clamp(0, 2),
        process_priority: i32::from(is_high),
    }
}

/// Applies a [`PerfPresetState`] back onto `target`.
pub fn apply_perf_preset_state(state: PerfPresetState, target: &mut NotchSettings) {
    target.auto_animation_fps = state.auto_animation_fps;
    target.animation_fps = state.animation_fps;
    target.enable_blur_effects = state.enable_blur_effects;
    target.enable_subject_blur = state.enable_subject_blur;
    target.enable_smart_crop = state.enable_smart_crop;
    target.show_media_art_background = state.show_media_art_background;
    target.enable_shadow = state.enable_shadow;
    if !state.is_liquid_glass {
        "default".clone_into(&mut target.notch_style);
    }
    target.liquid_glass.use_gpu_refraction = state.use_gpu_refraction;
    target.liquid_glass.use_ultimate_gpu = state.use_ultimate_gpu;
    target.liquid_glass.target_fps = state.glass_target_fps;
    target.gpu_preference = state.gpu_preference;
    target.process_priority = if state.process_priority == 1 {
        PRIORITY_HIGH.to_owned()
    } else {
        PRIORITY_NORMAL.to_owned()
    };
}

/// Exports `settings` to a credential-free `.vns` JSON envelope string.
///
/// # Errors
/// Returns `VnCoreError::Failure` if JSON serialization fails.
pub fn export_settings_to_string(
    settings: &NotchSettings,
    app_version: &str,
    exported_at_iso: &str,
) -> Result<String, VnCoreError> {
    let mut clone = settings.clone_clean();
    clone.settings_version = CURRENT_SETTINGS_VERSION;
    clone.personalization_pending = false;
    clone.enable_ai_usage_monitoring = false;
    clone.spotify_canvas_consent_version = 0;
    clone.enable_spotify_canvas = false;
    clone.allow_online_canvas = false;

    let mut settings_val = serde_json::to_value(&clone)
        .map_err(|e| VnCoreError::Failure(format!("export serialize failed: {e}")))?;
    if let Some(obj) = settings_val.as_object_mut() {
        for key in SECRET_FIELD_KEYS {
            obj.remove(key);
        }
        obj.remove("CodexUsageExecutable");
    }
    let root = json!({
        "format": "vns",
        "fileVersion": 1,
        "appVersion": app_version,
        "exportedAt": exported_at_iso,
        "settings": settings_val,
    });
    serde_json::to_string_pretty(&root)
        .map_err(|e| VnCoreError::Failure(format!("export stringify failed: {e}")))
}

/// Imports a `.vns` envelope or raw settings JSON, stripping untrusted secrets/exec/consent.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on invalid JSON, `VnCoreError::LimitExceeded` over 2 MiB,
/// or `VnCoreError::Unauthorized` on secret protector failures.
pub fn import_settings_from_string(
    raw_json: &str,
    current: Option<&NotchSettings>,
    protector: &dyn SecretProtector,
) -> Result<(NotchSettings, bool), VnCoreError> {
    let cleaned = extract_import_payload_json(raw_json)?;
    let mut settings = migrate_json_str(&cleaned, protector)?.settings;
    restore_local_secrets(&mut settings, current);
    if let Some(profile) = current {
        settings.personalization_pending = profile.personalization_pending;
    }
    settings.spotify_canvas_consent_version = 0;
    settings.enable_spotify_canvas = false;
    settings.allow_online_canvas = false;
    normalize_settings(&mut settings);

    let requires_restart = current.is_some_and(|c| {
        check_requires_restart(
            RestartCheckEndpoint {
                gpu_preference: settings.gpu_preference,
                process_priority: &settings.process_priority,
            },
            RestartCheckEndpoint {
                gpu_preference: c.gpu_preference,
                process_priority: &c.process_priority,
            },
        )
    });
    Ok((settings, requires_restart))
}

fn extract_import_payload_json(raw_json: &str) -> Result<String, VnCoreError> {
    if trim_unicode_whitespace(raw_json).is_empty() {
        return Err(VnCoreError::InvalidArg("settings file content is empty"));
    }
    if raw_json.len() > MAX_IMPORT_PAYLOAD_BYTES {
        return Err(VnCoreError::LimitExceeded(
            "settings payload exceeds 2 MB limit",
        ));
    }
    let mut parsed: Value = serde_json::from_str(raw_json)
        .map_err(|_| VnCoreError::InvalidArg("failed to parse settings JSON"))?;
    if let Some(inner) = parsed.as_object_mut().and_then(|o| o.remove("settings")) {
        parsed = inner;
    }
    let Value::Object(mut obj) = parsed else {
        return Err(VnCoreError::InvalidArg("settings must be an object"));
    };
    for key in SECRET_FIELD_KEYS {
        obj.remove(key);
    }
    serde_json::to_string(&Value::Object(obj))
        .map_err(|e| VnCoreError::Failure(format!("import serialize failed: {e}")))
}

fn restore_local_secrets(target: &mut NotchSettings, current: Option<&NotchSettings>) {
    let Some(c) = current else {
        target.enable_ai_usage_monitoring = false;
        target.codex_usage_executable = String::new();
        target.spotlight_open_ai_api_key = Some(String::new());
        target.spotlight_gemini_api_key = Some(String::new());
        target.spotlight_claude_api_key = Some(String::new());
        target.spotlight_deep_seek_api_key = Some(String::new());
        target.you_tube_api_key = Some(String::new());
        return;
    };
    target.enable_ai_usage_monitoring = c.enable_ai_usage_monitoring;
    target
        .codex_usage_executable
        .clone_from(&c.codex_usage_executable);
    target
        .spotlight_open_ai_api_key
        .clone_from(&c.spotlight_open_ai_api_key);
    target
        .spotlight_gemini_api_key
        .clone_from(&c.spotlight_gemini_api_key);
    target
        .spotlight_claude_api_key
        .clone_from(&c.spotlight_claude_api_key);
    target
        .spotlight_deep_seek_api_key
        .clone_from(&c.spotlight_deep_seek_api_key);
    target.you_tube_api_key.clone_from(&c.you_tube_api_key);
    for key in SECRET_FIELD_KEYS {
        if let Some(value) = c.extension_data.get(key) {
            target.extension_data.insert(key.to_owned(), value.clone());
        }
    }
}

/// Merges live credentials and accepted consent into a backup snapshot during preset rollback.
#[must_use]
pub fn merge_live_secrets_into_backup(
    backup: &NotchSettings,
    current: &NotchSettings,
    loaded_from_disk_envelope: bool,
) -> NotchSettings {
    let mut target = backup.clone_clean();
    target
        .spotlight_open_ai_api_key
        .clone_from(&current.spotlight_open_ai_api_key);
    target
        .spotlight_gemini_api_key
        .clone_from(&current.spotlight_gemini_api_key);
    target
        .spotlight_claude_api_key
        .clone_from(&current.spotlight_claude_api_key);
    target
        .spotlight_deep_seek_api_key
        .clone_from(&current.spotlight_deep_seek_api_key);
    target
        .you_tube_api_key
        .clone_from(&current.you_tube_api_key);
    for key in SECRET_FIELD_KEYS {
        target.extension_data.remove(key);
        if let Some(value) = current.extension_data.get(key) {
            target.extension_data.insert(key.to_owned(), value.clone());
        }
    }
    target
        .codex_usage_executable
        .clone_from(&current.codex_usage_executable);
    if !loaded_from_disk_envelope {
        return target;
    }
    target.enable_ai_usage_monitoring = current.enable_ai_usage_monitoring;
    if has_accepted_spotify_canvas_consent(current.spotify_canvas_consent_version) {
        target.spotify_canvas_consent_version = current.spotify_canvas_consent_version;
        target.enable_spotify_canvas = current.enable_spotify_canvas;
    }
    target
}

/// Owns committed and preview snapshots for one settings editing session.
#[derive(Debug, Clone)]
pub struct SettingsEditSession {
    baseline: NotchSettings,
    applied: NotchSettings,
}

impl SettingsEditSession {
    /// Creates a new editing session initialized with `settings`.
    #[must_use]
    pub fn new(settings: &NotchSettings) -> Self {
        Self {
            baseline: settings.clone_clean(),
            applied: settings.clone_clean(),
        }
    }

    /// Returns a clean clone of the baseline snapshot.
    #[must_use]
    pub fn baseline(&self) -> NotchSettings {
        self.baseline.clone_clean()
    }

    /// Returns a clean clone of the currently previewed snapshot.
    #[must_use]
    pub fn applied(&self) -> NotchSettings {
        self.applied.clone_clean()
    }

    /// Updates `applied` if `settings` differs from `applied`, returning `true` when changed.
    pub fn preview(&mut self, settings: &NotchSettings) -> bool {
        if self.applied.value_equals(settings) {
            return false;
        }
        self.applied = settings.clone_clean();
        true
    }

    /// Updates `baseline` to `settings`.
    pub fn commit(&mut self, settings: &NotchSettings) {
        self.baseline = settings.clone_clean();
    }

    /// Resets both `baseline` and `applied` to `settings`.
    pub fn reset(&mut self, settings: &NotchSettings) {
        self.baseline = settings.clone_clean();
        self.applied = settings.clone_clean();
    }

    /// Reverts `applied` back to `baseline` and returns the baseline snapshot.
    pub fn revert(&mut self) -> NotchSettings {
        self.applied = self.baseline.clone_clean();
        self.baseline.clone_clean()
    }

    /// Updates `baseline.invisible_mode` and returns the baseline snapshot.
    pub fn commit_invisible_mode(&mut self, enabled: bool) -> NotchSettings {
        self.baseline.invisible_mode = enabled;
        self.baseline.clone_clean()
    }

    /// Marks `has_seen_cpp26_notice = true` on both `baseline` and `applied`.
    pub fn commit_cpp26_notice_seen(&mut self) -> NotchSettings {
        self.baseline.has_seen_cpp26_notice = true;
        self.applied.has_seen_cpp26_notice = true;
        self.baseline.clone_clean()
    }

    /// Initializes `applied.liquid_glass_custom` if absent.
    pub fn ensure_custom_glass(&mut self, config: &LiquidGlassConfig) {
        if self.applied.liquid_glass_custom.is_none() {
            self.applied.liquid_glass_custom = Some(config.clone());
        }
    }
}

/// Serializable state summary returned by [`PerformancePresetSession`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetSessionState {
    /// Active selection ID (`-2` = Backup, `-1` = Custom, `0..=3` = Preset).
    pub active_selection: i32,
    /// Whether a user backup snapshot is available for rollback.
    pub has_user_backup: bool,
    /// UTC timestamp in milliseconds when the backup was saved (`0` if none).
    pub backup_saved_at_unix_ms: i64,
    /// Whether a preset selection or rollback produced a candidate snapshot.
    pub prepared: bool,
    /// Whether a user backup was captured during `PrepareSelect`.
    pub captured_backup: bool,
    /// Resulting candidate settings snapshot (if applicable).
    pub snapshot: Option<NotchSettings>,
}

/// Owns preset selection state, `.vns` user backup persistence, and secret-preserving rollback.
#[derive(Debug)]
pub struct PerformancePresetSession {
    backup_snapshot: Option<NotchSettings>,
    last_applied_preset_snapshot: Option<NotchSettings>,
    backup_loaded_from_disk_envelope: bool,
    disk_backup_checked: bool,
    preferred_selection: i32,
    backup_saved_at_unix_ms: i64,
    backup_path_override: Option<String>,
    default_backup_dir: Option<String>,
}

impl PerformancePresetSession {
    /// Creates an empty preset session storing `.vns` backups in `default_backup_dir`.
    #[must_use]
    pub fn new(default_backup_dir: Option<String>) -> Self {
        Self {
            backup_snapshot: None,
            last_applied_preset_snapshot: None,
            backup_loaded_from_disk_envelope: false,
            disk_backup_checked: false,
            preferred_selection: PERF_SELECTION_CUSTOM,
            backup_saved_at_unix_ms: 0,
            backup_path_override: None,
            default_backup_dir,
        }
    }

    /// Overrides the `.vns` backup path (used by tests and custom stores).
    pub fn set_backup_path_override(&mut self, path: Option<String>) {
        self.backup_path_override = path.filter(|s| !trim_unicode_whitespace(s).is_empty());
        self.disk_backup_checked = false;
    }

    /// Returns `true` if an in-memory or disk-loaded user backup exists.
    #[must_use]
    pub const fn has_user_backup(&self) -> bool {
        self.backup_snapshot.is_some()
    }

    /// Ensures any existing `.vns` backup file is loaded from disk once.
    pub fn ensure_disk_backup_loaded(
        &mut self,
        current_settings: &NotchSettings,
        protector: &dyn SecretProtector,
    ) {
        if self.disk_backup_checked || self.backup_snapshot.is_some() {
            return;
        }
        self.disk_backup_checked = true;
        let Some(path) = self.resolve_backup_path() else {
            return;
        };
        let Ok(raw_json) = fs::read_to_string(&path) else {
            return;
        };
        if let Ok((restored, _)) =
            import_settings_from_string(&raw_json, Some(current_settings), protector)
        {
            self.backup_snapshot = Some(restored);
            self.backup_loaded_from_disk_envelope = true;
            self.backup_saved_at_unix_ms = file_mtime_unix_ms(&path).unwrap_or(0);
        }
    }

    /// Resets preferred selection to Custom when external edits diverge from the last snapshot.
    pub fn notify_external_changed(&mut self, snapshot: &NotchSettings) {
        if let Some(last) = &self.last_applied_preset_snapshot
            && !snapshot.value_equals(last)
        {
            self.preferred_selection = PERF_SELECTION_CUSTOM;
            return;
        }
        if self.preferred_selection == PERF_SELECTION_BACKUP
            && self
                .backup_snapshot
                .as_ref()
                .is_none_or(|b| !snapshot.value_equals(b))
        {
            self.preferred_selection = PERF_SELECTION_CUSTOM;
        }
    }
}

/// Parameters for [`PerformancePresetSession::prepare_select`].
pub struct PresetSelectParams<'a> {
    /// Target preset ID (`0..=3`).
    pub preset_id: i32,
    /// Current settings snapshot prior to applying the preset.
    pub current_snapshot: &'a NotchSettings,
    /// Running application version recorded inside `.vns` backup metadata.
    pub app_version: &'a str,
}

impl PerformancePresetSession {
    /// Resolves the active preset selection ID (`-2`, `-1`, or `0..=3`).
    #[must_use]
    pub fn resolve_active_selection(&self, snapshot: &NotchSettings) -> i32 {
        let perf_state = to_perf_preset_state(snapshot);
        let flags = self.selection_flags(snapshot);
        decide_selection(perf_state, flags, self.preferred_selection).active_item
    }

    fn selection_flags(&self, snapshot: &NotchSettings) -> SelectionMatchFlags {
        SelectionMatchFlags {
            has_backup: self.backup_snapshot.is_some(),
            matches_backup_full: self
                .backup_snapshot
                .as_ref()
                .is_some_and(|b| snapshot.value_equals(b)),
            matches_last_preset_full: self
                .last_applied_preset_snapshot
                .as_ref()
                .is_some_and(|p| snapshot.value_equals(p)),
        }
    }

    /// Prepares applying a preset to `params.current_snapshot`, capturing a `.vns` user backup if needed.
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` if `params.preset_id` is invalid.
    pub fn prepare_select(
        &mut self,
        params: &PresetSelectParams<'_>,
        protector: &dyn SecretProtector,
        clock: &dyn Clock,
    ) -> Result<PresetSessionState, VnCoreError> {
        if !is_valid_preset_id(params.preset_id) {
            return Err(VnCoreError::InvalidArg("invalid preset_id"));
        }
        self.ensure_disk_backup_loaded(params.current_snapshot, protector);
        let perf_state = to_perf_preset_state(params.current_snapshot);
        let decision = decide_selection(
            perf_state,
            self.selection_flags(params.current_snapshot),
            self.preferred_selection,
        );
        let next_native = apply_preset(params.preset_id, perf_state)?;
        let captured = decision.should_backup_on_preset_select;
        if captured {
            self.capture_user_backup(params.current_snapshot, params.app_version, clock)?;
        }
        let mut candidate = params.current_snapshot.clone_clean();
        apply_perf_preset_state(next_native, &mut candidate);
        self.preferred_selection = params.preset_id;
        self.last_applied_preset_snapshot = None;
        Ok(PresetSessionState {
            active_selection: params.preset_id,
            has_user_backup: self.has_user_backup(),
            backup_saved_at_unix_ms: self.backup_saved_at_unix_ms,
            prepared: true,
            captured_backup: captured,
            snapshot: Some(candidate),
        })
    }

    /// Records that a prepared preset snapshot was committed to settings.
    pub fn commit_preset_applied(&mut self, applied: &NotchSettings) {
        self.last_applied_preset_snapshot = Some(applied.clone_clean());
    }

    /// Prepares rolling back to the saved user backup while preserving live credentials and consent.
    pub fn prepare_rollback(
        &mut self,
        current_snapshot: &NotchSettings,
        protector: &dyn SecretProtector,
    ) -> PresetSessionState {
        self.ensure_disk_backup_loaded(current_snapshot, protector);
        let Some(backup) = &self.backup_snapshot else {
            return PresetSessionState {
                active_selection: self.resolve_active_selection(current_snapshot),
                has_user_backup: false,
                backup_saved_at_unix_ms: self.backup_saved_at_unix_ms,
                prepared: false,
                captured_backup: false,
                snapshot: None,
            };
        };
        let restored = merge_live_secrets_into_backup(
            backup,
            current_snapshot,
            self.backup_loaded_from_disk_envelope,
        );
        self.preferred_selection = PERF_SELECTION_BACKUP;
        self.last_applied_preset_snapshot = None;
        PresetSessionState {
            active_selection: PERF_SELECTION_BACKUP,
            has_user_backup: true,
            backup_saved_at_unix_ms: self.backup_saved_at_unix_ms,
            prepared: true,
            captured_backup: false,
            snapshot: Some(restored),
        }
    }

    /// Records that a prepared rollback snapshot was committed.
    pub fn commit_rollback_applied(&mut self, restored: &NotchSettings) {
        self.backup_snapshot = Some(restored.clone_clean());
        self.backup_loaded_from_disk_envelope = false;
    }

    /// Returns current session status without mutating snapshots.
    #[must_use]
    pub fn status(&self, current_snapshot: &NotchSettings) -> PresetSessionState {
        PresetSessionState {
            active_selection: self.resolve_active_selection(current_snapshot),
            has_user_backup: self.has_user_backup(),
            backup_saved_at_unix_ms: self.backup_saved_at_unix_ms,
            prepared: false,
            captured_backup: false,
            snapshot: None,
        }
    }

    fn resolve_backup_path(&self) -> Option<PathBuf> {
        if let Some(over) = &self.backup_path_override {
            return Some(PathBuf::from(over));
        }
        self.default_backup_dir
            .as_ref()
            .map(|dir| Path::new(dir).join(PRESET_BACKUP_FILE_NAME))
    }

    fn capture_user_backup(
        &mut self,
        snapshot: &NotchSettings,
        app_version: &str,
        clock: &dyn Clock,
    ) -> Result<(), VnCoreError> {
        let iso = format_iso_utc_from_ticks(clock.utc_ticks());
        let json = export_settings_to_string(snapshot, app_version, &iso)?;
        if let Some(path) = self.resolve_backup_path() {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|e| {
                    VnCoreError::Failure(format!("create preset backup directory failed: {e}"))
                })?;
            }
            let tmp_path = PathBuf::from(format!(
                "{}.{}.tmp",
                path.to_string_lossy(),
                next_hex_id32(clock.monotonic_ms())
            ));
            let write_res = write_and_sync(&tmp_path, json.as_bytes()).and_then(|()| {
                fs::rename(&tmp_path, &path)
                    .map_err(|e| VnCoreError::Failure(format!("commit preset backup failed: {e}")))
            });
            if write_res.is_err() {
                let _ = fs::remove_file(&tmp_path);
            }
            write_res?;
        }
        self.backup_snapshot = Some(snapshot.clone_clean());
        self.backup_saved_at_unix_ms = ticks_to_unix_ms(clock.utc_ticks());
        self.backup_loaded_from_disk_envelope = false;
        Ok(())
    }
}

/// File metadata cache key `(byte_length, modified_unix_ns)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    /// File length in bytes.
    pub len: u64,
    /// Modification timestamp in nanoseconds since Unix epoch.
    pub modified_unix_ns: u128,
}

/// Host dependencies injected into [`SettingsStoreCore`].
pub struct StoreContext<'a> {
    /// DPAPI / secret encryption provider.
    pub protector: &'a dyn SecretProtector,
    /// Cross-process named mutex provider.
    pub lock: &'a dyn CrossProcessLock,
    /// Atomic file replacement provider.
    pub replacer: &'a dyn FileReplacer,
    /// Monotonic and UTC clock provider.
    pub clock: &'a dyn Clock,
    /// Windows file attribute & reparse-point safety inspector.
    pub inspector: &'a dyn FileReparseInspector,
}

/// Result of loading settings from disk via [`SettingsStoreCore`].
#[derive(Debug, Clone)]
pub struct StoreLoadResult {
    /// Loaded (or recovered default) settings snapshot.
    pub settings: NotchSettings,
    /// Warning messages emitted during quarantine or DPAPI recovery.
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy)]
struct PersistMigration<'a> {
    settings: &'a NotchSettings,
    should_save: bool,
    stamp: Option<FileStamp>,
}

#[derive(Clone, Copy)]
struct WriteSettingsTarget<'a> {
    path_str: &'a str,
    json: &'a str,
    keep_existing_backup: bool,
}

/// Pure-safe core implementation of `SettingsService` cache, backup, quarantine, and atomic save.
pub struct SettingsStoreCore {
    settings_path: PathBuf,
    app_folder: PathBuf,
    mutex_name: String,
    cached_stamp: Option<FileStamp>,
    cached_settings: Option<NotchSettings>,
    load_failed: bool,
    edit_session: Option<SettingsEditSession>,
    preset_session: PerformancePresetSession,
}

impl SettingsStoreCore {
    /// Creates a store rooted at `settings_path` (creating its parent directory if missing).
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` if `settings_path` is invalid or lacks a parent directory.
    pub fn new(settings_path: &str) -> Result<Self, VnCoreError> {
        validate_settings_path(settings_path)?;
        let path = PathBuf::from(settings_path);
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or(VnCoreError::InvalidArg(
                "settings path must include a directory",
            ))?
            .to_path_buf();
        fs::create_dir_all(&parent)
            .map_err(|e| VnCoreError::Failure(format!("create settings dir failed: {e}")))?;
        let mutex_name = create_mutex_name(settings_path);
        let dir_str = parent.to_string_lossy().into_owned();
        Ok(Self {
            settings_path: path,
            app_folder: parent,
            mutex_name,
            cached_stamp: None,
            cached_settings: None,
            load_failed: false,
            edit_session: None,
            preset_session: PerformancePresetSession::new(Some(dir_str)),
        })
    }

    /// Returns the Windows named-mutex name (`Local\VNotch_Settings_<SHA256>`).
    #[must_use]
    pub fn mutex_name(&self) -> &str {
        &self.mutex_name
    }

    /// Mutable access to the embedded [`PerformancePresetSession`].
    pub fn preset_session_mut(&mut self) -> &mut PerformancePresetSession {
        &mut self.preset_session
    }

    /// Mutable access to the embedded [`SettingsEditSession`].
    pub fn edit_session_mut(&mut self) -> &mut Option<SettingsEditSession> {
        &mut self.edit_session
    }

    /// Loads settings using stamp cache when valid, else migrates, normalizes, or recovers corrupt files.
    pub fn load(&mut self, ctx: &StoreContext<'_>) -> StoreLoadResult {
        if validate_delete_path(&self.settings_path, &[], ctx.inspector).is_err() {
            self.load_failed = true;
            return StoreLoadResult {
                settings: fallback_corrupt_defaults(),
                warnings: Vec::new(),
            };
        }
        let stamp = read_file_stamp(&self.settings_path);
        if let (Some(cur_stamp), Some(cached_s), Some(cached)) =
            (stamp, self.cached_stamp, &self.cached_settings)
            && cur_stamp == cached_s
        {
            return StoreLoadResult {
                settings: cached.clone_clean(),
                warnings: Vec::new(),
            };
        }
        if !self.settings_path.exists() {
            return self.init_missing_settings(ctx);
        }
        let Ok(raw) = fs::read_to_string(&self.settings_path) else {
            self.load_failed = true;
            return StoreLoadResult {
                settings: fallback_corrupt_defaults(),
                warnings: Vec::new(),
            };
        };
        self.load_from_raw(&raw, stamp, ctx)
    }

    fn init_missing_settings(&mut self, ctx: &StoreContext<'_>) -> StoreLoadResult {
        self.load_failed = false;
        let defaults = NotchSettings {
            settings_version: CURRENT_SETTINGS_VERSION,
            personalization_pending: true,
            ..NotchSettings::default()
        };
        let warnings = match self.initialize_if_missing(&defaults, ctx) {
            Ok(true) => Vec::new(),
            Ok(false) => {
                // Another process published its settings after the initial existence check.
                if let Ok(raw) = fs::read_to_string(&self.settings_path) {
                    return self.load_from_raw(&raw, None, ctx);
                }
                self.load_failed = true;
                vec!["Concurrent settings initialization could not be read".to_owned()]
            }
            Err(err) => {
                self.load_failed = true;
                vec![format!("Initial settings write failed: {err}")]
            }
        };
        StoreLoadResult {
            settings: defaults,
            warnings,
        }
    }

    fn load_from_raw(
        &mut self,
        raw: &str,
        stamp: Option<FileStamp>,
        ctx: &StoreContext<'_>,
    ) -> StoreLoadResult {
        match migrate_json_str(raw, ctx.protector) {
            Ok(mut outcome) => {
                self.load_failed = false;
                let normalized = normalize_settings(&mut outcome.settings);
                let req = PersistMigration {
                    settings: &outcome.settings,
                    should_save: !outcome.is_forward_version && (outcome.migrated || normalized),
                    stamp,
                };
                self.persist_migration_if_needed(req, ctx);
                let warnings = self.protect_legacy_backup_files(ctx);
                if !warnings.is_empty() {
                    self.cached_stamp = None;
                    self.cached_settings = None;
                }
                StoreLoadResult {
                    settings: outcome.settings,
                    warnings,
                }
            }
            Err(VnCoreError::Unauthorized(_)) => self.recover_bad_dpapi(raw, ctx),
            Err(_) => self.recover_corrupt_json(raw, ctx),
        }
    }

    fn persist_migration_if_needed(&mut self, req: PersistMigration<'_>, ctx: &StoreContext<'_>) {
        let mut saved = true;
        if req.should_save && self.save_internal(req.settings, true, ctx).is_err() {
            saved = false;
        }
        if saved {
            self.prune_backups(ctx.inspector);
            if let Some(s) = req.stamp
                && Some(s) == read_file_stamp(&self.settings_path)
            {
                self.cached_settings = Some(req.settings.clone_clean());
                self.cached_stamp = Some(s);
            }
        }
    }

    fn recover_corrupt_json(&mut self, raw: &str, ctx: &StoreContext<'_>) -> StoreLoadResult {
        let quarantined = self.quarantine_corrupt_file(raw, false, ctx);
        let defaults = fallback_corrupt_defaults();
        if quarantined.is_none() {
            self.load_failed = true;
        } else {
            self.load_failed = false;
            let _ = self.save_internal(&defaults, true, ctx);
        }
        StoreLoadResult {
            settings: defaults,
            warnings: Vec::new(),
        }
    }

    fn recover_bad_dpapi(&mut self, raw: &str, ctx: &StoreContext<'_>) -> StoreLoadResult {
        let warnings = vec!["Failed to decrypt one or more saved API keys.".to_owned()];
        let Ok(Value::Object(mut doc)) = serde_json::from_str::<Value>(raw) else {
            self.load_failed = true;
            return StoreLoadResult {
                settings: fallback_local_only_defaults(),
                warnings,
            };
        };
        if !strip_unreadable_dpapi_fields(&mut doc, ctx.protector) {
            self.load_failed = true;
            let imported = import_settings_from_string(raw, None, ctx.protector)
                .map_or_else(|_| fallback_local_only_defaults(), |(s, _)| s);
            return StoreLoadResult {
                settings: imported,
                warnings,
            };
        }
        self.finish_dpapi_recovery(raw, &doc, ctx)
    }

    fn finish_dpapi_recovery(
        &mut self,
        raw: &str,
        doc: &Map<String, Value>,
        ctx: &StoreContext<'_>,
    ) -> StoreLoadResult {
        let warnings = vec!["Failed to decrypt one or more saved API keys.".to_owned()];
        let cleaned = serde_json::to_string(doc).unwrap_or_default();
        let Ok(mut recovered) = migrate_json_str(&cleaned, ctx.protector).map(|o| o.settings)
        else {
            self.load_failed = true;
            return StoreLoadResult {
                settings: fallback_local_only_defaults(),
                warnings,
            };
        };
        normalize_settings(&mut recovered);
        let q_ok = self.quarantine_corrupt_file(raw, true, ctx).is_some();
        self.load_failed = !q_ok;
        if q_ok {
            let _ = self.save_internal(&recovered, false, ctx);
        }
        StoreLoadResult {
            settings: recovered,
            warnings,
        }
    }

    /// Atomically persists `settings` under cross-process lock, creating deduplicated backups.
    ///
    /// # Errors
    /// Returns `VnCoreError::Unauthorized` if initial load failed or DPAPI fails, or `VnCoreError::Failure` on I/O error.
    pub fn save(
        &mut self,
        settings: &NotchSettings,
        keep_existing_backup: bool,
        ctx: &StoreContext<'_>,
    ) -> Result<(), VnCoreError> {
        self.save_internal(settings, keep_existing_backup, ctx)
    }

    fn save_internal(
        &mut self,
        settings: &NotchSettings,
        keep_existing_backup: bool,
        ctx: &StoreContext<'_>,
    ) -> Result<(), VnCoreError> {
        self.save_with_policy(settings, Some(keep_existing_backup), ctx)
            .map(|_| ())
    }

    /// Publish first-launch settings only if the destination is still absent.
    /// Returns false when another writer won the race.
    ///
    /// # Errors
    /// Returns an error if path validation, locking, serialization or publication fails.
    pub fn initialize_if_missing(
        &mut self,
        settings: &NotchSettings,
        ctx: &StoreContext<'_>,
    ) -> Result<bool, VnCoreError> {
        self.save_with_policy(settings, None, ctx)
    }

    fn save_with_policy(
        &mut self,
        settings: &NotchSettings,
        replace_with_backup: Option<bool>,
        ctx: &StoreContext<'_>,
    ) -> Result<bool, VnCoreError> {
        if self.load_failed {
            return Err(VnCoreError::Unauthorized(
                "reload settings before overwriting unreadable data",
            ));
        }
        let path_str = self.settings_path.to_string_lossy().into_owned();
        validate_settings_path(&path_str)?;
        validate_delete_path(&self.settings_path, &[], ctx.inspector).map_err(|_| {
            VnCoreError::Unauthorized("settings path blocked by unsafe path or reparse point")
        })?;
        let _guard = ctx.lock.acquire(&self.mutex_name, SAVE_MUTEX_TIMEOUT_MS)?;
        if replace_with_backup.is_none()
            && self
                .settings_path
                .try_exists()
                .map_err(|err| VnCoreError::Failure(format!("inspect settings: {err}")))?
        {
            return Ok(false);
        }

        let mut to_save = settings.clone_clean();
        to_save.settings_version = to_save.settings_version.max(CURRENT_SETTINGS_VERSION);
        let json = to_save.to_protected_json_string(ctx.protector, true)?;
        let target = WriteSettingsTarget {
            path_str: &path_str,
            json: &json,
            keep_existing_backup: replace_with_backup.unwrap_or(false),
        };
        if !self.write_and_replace_settings(target, replace_with_backup.is_none(), ctx)? {
            return Ok(false);
        }
        self.cached_stamp = read_file_stamp(&self.settings_path);
        self.cached_settings = Some(to_save);
        Ok(true)
    }

    fn write_and_replace_settings(
        &self,
        target: WriteSettingsTarget<'_>,
        create_only: bool,
        ctx: &StoreContext<'_>,
    ) -> Result<bool, VnCoreError> {
        let tmp_name = format!(
            "{}.{}.tmp",
            target.path_str,
            next_hex_id32(ctx.clock.monotonic_ms())
        );
        let tmp_path = PathBuf::from(&tmp_name);
        validate_delete_path(&tmp_path, &[], ctx.inspector).map_err(|_| {
            VnCoreError::Unauthorized("temp settings path blocked by reparse point")
        })?;
        write_and_sync(&tmp_path, target.json.as_bytes())?;
        if create_only {
            return self.publish_initial_settings(&tmp_path);
        }
        if self.settings_path.exists() {
            if target.keep_existing_backup
                && let Err(err) = self.backup_existing_settings(ctx)
            {
                let _ = fs::remove_file(&tmp_path);
                return Err(err);
            }
            if let Err(err) = ctx.replacer.replace_file(&tmp_name, target.path_str) {
                let _ = fs::remove_file(&tmp_path);
                return Err(err);
            }
        } else if let Err(err) = fs::rename(&tmp_path, &self.settings_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(VnCoreError::Failure(format!(
                "move temp settings failed: {err}"
            )));
        }
        Ok(true)
    }

    fn publish_initial_settings(&self, source: &Path) -> Result<bool, VnCoreError> {
        // A hard link publishes a complete file without overwriting a concurrent writer.
        let result = fs::hard_link(source, &self.settings_path);
        fs::remove_file(source)
            .map_err(|err| VnCoreError::Failure(format!("remove initial settings temp: {err}")))?;
        match result {
            Ok(()) => Ok(true),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(err) => Err(VnCoreError::Failure(format!(
                "publish initial settings: {err}"
            ))),
        }
    }

    fn backup_existing_settings(&self, ctx: &StoreContext<'_>) -> Result<(), VnCoreError> {
        let current = fs::read_to_string(&self.settings_path)
            .map_err(|e| VnCoreError::Failure(format!("read current settings for backup: {e}")))?;
        if trim_unicode_whitespace(&current).is_empty() {
            return Ok(());
        }
        let existing = self.sorted_backups();
        if let Some(latest) = existing.last()
            && let Ok(prev) = fs::read_to_string(latest)
            && prev == current
        {
            return Ok(());
        }
        let stamp = format_backup_timestamp_from_ticks(ctx.clock.utc_ticks());
        let nonce = next_hex_id32(ctx.clock.monotonic_ms());
        let backup_path = self
            .app_folder
            .join(format!("settings.bak-{stamp}-{nonce}.json"));
        validate_delete_path(&backup_path, &[], ctx.inspector).map_err(|_| {
            VnCoreError::Unauthorized("backup settings path blocked by reparse point")
        })?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&backup_path)
            .map_err(|e| VnCoreError::Failure(format!("create backup failed: {e}")))?;
        file.write_all(current.as_bytes())
            .and_then(|()| file.sync_data())
            .map_err(|e| VnCoreError::Failure(format!("write backup failed: {e}")))?;
        self.prune_backups(ctx.inspector);
        Ok(())
    }

    fn sorted_backups(&self) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(&self.app_folder) else {
            return Vec::new();
        };
        let mut out: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(is_generated_backup_name)
            })
            .collect();
        out.sort_by(|a, b| {
            let sa = a.to_string_lossy().to_ascii_lowercase();
            let sb = b.to_string_lossy().to_ascii_lowercase();
            sa.cmp(&sb)
        });
        out
    }

    fn prune_backups(&self, inspector: &dyn FileReparseInspector) {
        let existing = self.sorted_backups();
        let excess = existing.len().saturating_sub(MAX_SETTINGS_BACKUPS);
        for old in existing.into_iter().take(excess) {
            let _ = safe_delete_path(&old, SafeDeleteMode::File, &[], inspector);
        }
    }

    fn protect_legacy_backup_files(&self, ctx: &StoreContext<'_>) -> Vec<String> {
        let mut warnings = Vec::new();
        let Ok(entries) = fs::read_dir(&self.app_folder) else {
            return vec!["Failed enumerating settings backups for protection.".to_owned()];
        };
        for entry in entries {
            let result = entry
                .map_err(|_| {
                    VnCoreError::Failure("Failed reading settings backup entry.".to_owned())
                })
                .and_then(|entry| self.protect_single_legacy_backup(&entry.path(), ctx));
            if let Err(err) = result {
                warnings.push(err.to_string());
            }
        }
        warnings
    }

    fn protect_single_legacy_backup(
        &self,
        path: &Path,
        ctx: &StoreContext<'_>,
    ) -> Result<(), VnCoreError> {
        if path == self.settings_path || validate_delete_path(path, &[], ctx.inspector).is_err() {
            return Ok(());
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return Ok(());
        };
        if !is_generated_backup_name(name) && name != "settings.bak-legacy.json" {
            return Ok(());
        }
        let raw = fs::read_to_string(path).map_err(|_| {
            VnCoreError::Failure("Failed reading settings backup for protection.".to_owned())
        })?;
        let Value::Object(mut obj) = serde_json::from_str::<Value>(&raw).map_err(|_| {
            VnCoreError::Failure("Failed parsing settings backup for protection.".to_owned())
        })?
        else {
            return Err(VnCoreError::InvalidArg("settings backup must be an object"));
        };
        if !seal_plain_keys_in_map(&mut obj, ctx.protector)? {
            return Ok(());
        }
        replace_protected_backup(path, &obj, ctx)
    }

    fn quarantine_corrupt_file(
        &self,
        raw: &str,
        preserve_cipher: bool,
        ctx: &StoreContext<'_>,
    ) -> Option<PathBuf> {
        validate_delete_path(&self.settings_path, &[], ctx.inspector).ok()?;
        let stamp = format_corrupt_timestamp_from_ticks(ctx.clock.utc_ticks());
        let nonce = next_hex_id32(ctx.clock.monotonic_ms());
        let path = self
            .app_folder
            .join(format!("settings.corrupt-{stamp}-{nonce}.json"));
        validate_delete_path(&path, &[], ctx.inspector).ok()?;
        let body = if preserve_cipher {
            preserve_encrypted_and_redact_plain(raw)
        } else {
            scrub_settings_secrets(raw)
        };
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .ok()?;
        file.write_all(body.as_bytes()).ok()?;
        Some(path)
    }
}

fn replace_protected_backup(
    path: &Path,
    obj: &Map<String, Value>,
    ctx: &StoreContext<'_>,
) -> Result<(), VnCoreError> {
    let updated = serde_json::to_vec(obj).map_err(|_| {
        VnCoreError::Failure("Failed serializing protected settings backup.".to_owned())
    })?;
    let tmp_str = format!(
        "{}.{}.tmp",
        path.to_string_lossy(),
        next_hex_id32(ctx.clock.monotonic_ms())
    );
    let tmp_path = PathBuf::from(&tmp_str);
    validate_delete_path(&tmp_path, &[], ctx.inspector)?;
    let result = write_and_sync(&tmp_path, &updated)
        .and_then(|()| ctx.replacer.replace_file(&tmp_str, &path.to_string_lossy()))
        .map_err(|_| {
            VnCoreError::Failure("Failed replacing protected settings backup.".to_owned())
        });
    if let Err(err) = fs::remove_file(&tmp_path)
        && err.kind() != std::io::ErrorKind::NotFound
    {
        return Err(VnCoreError::Failure(
            "Failed cleaning protected settings backup temporary file.".to_owned(),
        ));
    }
    result
}

fn write_and_sync(path: &Path, bytes: &[u8]) -> Result<(), VnCoreError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| VnCoreError::Failure(format!("open temp file failed: {e}")))?;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_data()) {
        drop(file);
        fs::remove_file(path).map_err(|cleanup| {
            VnCoreError::Failure(format!(
                "write temp file failed: {err}, cleanup failed: {cleanup}"
            ))
        })?;
        return Err(VnCoreError::Failure(format!(
            "write temp file failed: {err}"
        )));
    }
    Ok(())
}

fn strip_unreadable_dpapi_fields(
    doc: &mut Map<String, Value>,
    protector: &dyn SecretProtector,
) -> bool {
    let mut removed = false;
    for key in SECRET_FIELD_KEYS {
        let should_remove = match doc.get(key) {
            Some(Value::String(s)) if is_encrypted(s) => unprotect_string(s, protector).is_err(),
            _ => false,
        };
        if should_remove {
            doc.remove(key);
            removed = true;
        }
    }
    removed
}

fn seal_plain_keys_in_map(
    doc: &mut Map<String, Value>,
    protector: &dyn SecretProtector,
) -> Result<bool, VnCoreError> {
    let mut changed = false;
    for key in SECRET_FIELD_KEYS {
        let Some(Value::String(val)) = doc.get(key) else {
            continue;
        };
        if !val.is_empty() && !is_encrypted(val) {
            let sealed = super::base64::protect_string(val, protector).map_err(|_| {
                VnCoreError::Failure(format!("Failed protecting settings backup field {key}."))
            })?;
            doc.insert(key.to_owned(), json!(sealed));
            changed = true;
        }
    }
    Ok(changed)
}

fn preserve_encrypted_and_redact_plain(raw: &str) -> String {
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(raw) else {
        return scrub_settings_secrets(raw);
    };
    let needs_redact = SECRET_FIELD_KEYS.iter().any(
        |key| matches!(obj.get(*key), Some(Value::String(v)) if !is_encrypted(v) && !v.is_empty()),
    );
    if !needs_redact {
        return raw.to_owned();
    }
    redact_plain_protected_keys_preserving_order(raw).unwrap_or_else(|| scrub_settings_secrets(raw))
}

fn redact_plain_protected_keys_preserving_order(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut i = skip_ascii_ws(bytes, 0);
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i += 1;
    let mut out = String::with_capacity(raw.len());
    out.push_str(&raw[..i]);
    loop {
        let ws_start = i;
        i = skip_ascii_ws(bytes, i);
        out.push_str(&raw[ws_start..i]);
        if bytes.get(i) == Some(&b'}') {
            out.push_str(&raw[i..]);
            return Some(out);
        }
        i = append_redacted_member(raw, bytes, i, &mut out)?;
        if bytes.get(i) == Some(&b',') {
            out.push(',');
            i += 1;
        }
    }
}

fn append_redacted_member(
    raw: &str,
    bytes: &[u8],
    start: usize,
    out: &mut String,
) -> Option<usize> {
    if bytes.get(start) != Some(&b'"') {
        return None;
    }
    let (key_end, _) = scan_json_string(raw, start);
    let key: String = serde_json::from_str(&raw[start..key_end]).ok()?;
    let colon_pos = skip_ascii_ws(bytes, key_end);
    if bytes.get(colon_pos) != Some(&b':') {
        return None;
    }
    let val_start = skip_ascii_ws(bytes, colon_pos + 1);
    out.push_str(&raw[start..val_start]);
    let val_end = skip_json_value(raw, val_start)?;
    let redact = SECRET_FIELD_KEYS.contains(&key.as_str())
        && bytes.get(val_start) == Some(&b'"')
        && serde_json::from_str::<String>(&raw[val_start..val_end])
            .is_ok_and(|v| !v.is_empty() && !is_encrypted(&v));
    if redact {
        out.push_str("\"[REDACTED]\"");
    } else {
        out.push_str(&raw[val_start..val_end]);
    }
    let after = skip_ascii_ws(bytes, val_end);
    out.push_str(&raw[val_end..after]);
    Some(after)
}

fn skip_ascii_ws(bytes: &[u8], mut i: usize) -> usize {
    while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    i
}

fn skip_json_value(raw: &str, start: usize) -> Option<usize> {
    let bytes = raw.as_bytes();
    let first = *bytes.get(start)?;
    if first == b'"' {
        return Some(scan_json_string(raw, start).0);
    }
    if matches!(first, b'{' | b'[') {
        let mut depth = 0usize;
        let mut i = start;
        while i < bytes.len() {
            match bytes[i] {
                b'"' => i = scan_json_string(raw, i).0,
                b'{' | b'[' => {
                    depth += 1;
                    i += 1;
                }
                b'}' | b']' => {
                    depth -= 1;
                    i += 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => i += 1,
            }
        }
        return None;
    }
    let mut i = start;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && !matches!(bytes[i], b',' | b'}') {
        i += 1;
    }
    Some(i)
}

fn scrub_settings_secrets(raw: &str) -> String {
    let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(raw) else {
        return scrub_malformed_json_secrets(raw);
    };
    let keys_to_redact: Vec<String> = obj
        .iter()
        .filter(|(k, v)| {
            is_sensitive_settings_key(k)
                || matches!(v, Value::String(s) if looks_like_secret_token(s))
        })
        .map(|(k, _)| k.clone())
        .collect();
    for key in keys_to_redact {
        obj.insert(key, json!("[REDACTED]"));
    }
    serde_json::to_string(&Value::Object(obj)).unwrap_or_else(|_| scrub_malformed_json_secrets(raw))
}

fn is_sensitive_settings_key(key: &str) -> bool {
    if SECRET_FIELD_KEYS
        .iter()
        .any(|k| k.eq_ignore_ascii_case(key))
    {
        return true;
    }
    let lower = key.to_ascii_lowercase();
    lower.ends_with("apikey")
        || lower.ends_with("api_key")
        || lower.ends_with("spdc")
        || lower.ends_with("sp_dc")
}

fn looks_like_secret_token(val: &str) -> bool {
    let trimmed = val.trim();
    (trimmed.starts_with("sk-") && trimmed.len() >= 10)
        || (trimmed.starts_with("AIza") && trimmed.len() >= 16)
        || is_encrypted(trimmed)
}

fn scrub_malformed_json_secrets(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            i = process_quoted_segment(raw, i, &mut out);
        } else if starts_bare_secret_token(bytes, i) {
            out.push_str("[REDACTED]");
            i = skip_bare_token(bytes, i);
        } else {
            let ch = raw[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn process_quoted_segment(raw: &str, start: usize, out: &mut String) -> usize {
    let (end, inner) = scan_json_string(raw, start);
    if is_sensitive_settings_key(inner)
        && let Some(val_start) = find_colon_value_start(raw.as_bytes(), end)
    {
        out.push_str(&raw[start..val_start]);
        out.push_str("\"[REDACTED]\"");
        return skip_malformed_value(raw, val_start);
    }
    if looks_like_secret_token(inner) {
        out.push_str("\"[REDACTED]\"");
    } else {
        out.push_str(&raw[start..end]);
    }
    end
}

fn scan_json_string(raw: &str, quote_pos: usize) -> (usize, &str) {
    let bytes = raw.as_bytes();
    let mut i = quote_pos + 1;
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
        } else if b == b'\\' {
            escaped = true;
        } else if b == b'"' {
            return (i + 1, &raw[quote_pos + 1..i]);
        }
        i += 1;
    }
    (bytes.len(), &raw[quote_pos + 1..])
}

fn find_colon_value_start(bytes: &[u8], mut i: usize) -> Option<usize> {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= bytes.len() || bytes[i] != b':' {
        return None;
    }
    i += 1;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    (i < bytes.len()).then_some(i)
}

fn skip_malformed_value(raw: &str, val_start: usize) -> usize {
    let bytes = raw.as_bytes();
    if bytes.get(val_start) == Some(&b'"') {
        return scan_json_string(raw, val_start).0;
    }
    let mut i = val_start;
    while i < bytes.len() && !matches!(bytes[i], b',' | b'}' | b']' | b'\r' | b'\n') {
        i += 1;
    }
    i
}

fn starts_bare_secret_token(bytes: &[u8], pos: usize) -> bool {
    if pos > 0 && (bytes[pos - 1].is_ascii_alphanumeric() || bytes[pos - 1] == b'_') {
        return false;
    }
    bytes.get(pos..pos + 3) == Some(b"sk-")
        && bytes.get(pos + 3..pos + 10).is_some_and(|s| {
            s.iter()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
}

fn skip_bare_token(bytes: &[u8], mut pos: usize) -> usize {
    while pos < bytes.len()
        && (bytes[pos].is_ascii_alphanumeric() || matches!(bytes[pos], b'-' | b'_'))
    {
        pos += 1;
    }
    pos
}

fn fallback_corrupt_defaults() -> NotchSettings {
    NotchSettings {
        settings_version: CURRENT_SETTINGS_VERSION,
        enable_browser_url_inspection: false,
        ..NotchSettings::default()
    }
}

fn fallback_local_only_defaults() -> NotchSettings {
    NotchSettings {
        settings_version: CURRENT_SETTINGS_VERSION,
        enable_local_only_mode: true,
        enable_browser_url_inspection: false,
        ..NotchSettings::default()
    }
}

fn read_file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(FileStamp {
        len: meta.len(),
        modified_unix_ns: modified.as_nanos(),
    })
}

const TICKS_AT_UNIX_EPOCH: i64 = 621_355_968_000_000_000;

fn ticks_to_unix_ms(utc_ticks: i64) -> i64 {
    utc_ticks.saturating_sub(TICKS_AT_UNIX_EPOCH) / 10_000
}

fn utc_components_from_ticks(utc_ticks: i64) -> (i64, u32, u32, u32, u32, u32, u32) {
    let unix_ms = u64::try_from(ticks_to_unix_ms(utc_ticks).max(0)).unwrap_or(0);
    let total_secs = unix_ms / 1000;
    let ms = u32::try_from(unix_ms % 1000).unwrap_or(0);
    let days = i64::try_from(total_secs / 86_400).unwrap_or(0);
    let rem_secs = u32::try_from(total_secs % 86_400).unwrap_or(0);
    let hour = rem_secs / 3600;
    let minute = (rem_secs % 3600) / 60;
    let second = rem_secs % 60;
    let (year, month, day) = civil_from_days(days);
    (year, month, day, hour, minute, second, ms)
}

fn civil_from_days(days_since_unix_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_unix_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + i64::from(m <= 2);
    (
        year,
        u32::try_from(m).unwrap_or(1),
        u32::try_from(d).unwrap_or(1),
    )
}

fn format_backup_timestamp_from_ticks(utc_ticks: i64) -> String {
    let (y, m, d, hh, mm, ss, ms) = utc_components_from_ticks(utc_ticks);
    format!("{y:04}{m:02}{d:02}-{hh:02}{mm:02}{ss:02}-{ms:03}")
}

fn format_corrupt_timestamp_from_ticks(utc_ticks: i64) -> String {
    let (y, m, d, hh, mm, ss, _) = utc_components_from_ticks(utc_ticks);
    format!("{y:04}{m:02}{d:02}-{hh:02}{mm:02}{ss:02}")
}

fn format_iso_utc_from_ticks(utc_ticks: i64) -> String {
    let (y, m, d, hh, mm, ss, ms) = utc_components_from_ticks(utc_ticks);
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.{ms:03}0000Z")
}

fn file_mtime_unix_ms(path: &Path) -> Option<i64> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let dur = modified.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(dur.as_millis()).ok()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU64;

    use super::*;
    use crate::perf::presets::PERF_PRESET_ECO;

    struct TestProtector;
    impl SecretProtector for TestProtector {
        fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            Ok(plaintext.iter().map(|b| b ^ 0x5A).collect())
        }
        fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            Ok(ciphertext.iter().map(|b| b ^ 0x5A).collect())
        }
    }

    struct NoopLock;
    impl CrossProcessLock for NoopLock {
        fn acquire(
            &self,
            _name: &str,
            _timeout_ms: u32,
        ) -> Result<Box<dyn Send + Sync>, VnCoreError> {
            Ok(Box::new(()))
        }
    }

    struct StdReplacer;
    impl FileReplacer for StdReplacer {
        fn replace_file(&self, temp_source: &str, destination: &str) -> Result<(), VnCoreError> {
            fs::rename(temp_source, destination).map_err(|e| VnCoreError::Failure(e.to_string()))
        }
    }

    struct FakeClock(AtomicU64);
    impl Clock for FakeClock {
        fn monotonic_ms(&self) -> u64 {
            self.0.fetch_add(10, Ordering::Relaxed)
        }
        fn utc_ticks(&self) -> i64 {
            TICKS_AT_UNIX_EPOCH
                + 1_700_000_000_000 * 10_000
                + i64::try_from(self.0.load(Ordering::Relaxed)).unwrap_or(0) * 10_000
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let id = next_hex_id32(99);
        let dir = std::env::temp_dir().join(format!("vnotch-core-{name}-{id}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn import_and_export_strip_every_secret_including_forward_fields() {
        let mut doc = json!({"SettingsVersion": CURRENT_SETTINGS_VERSION + 1});
        for key in SECRET_FIELD_KEYS.into_iter().chain(["PaxSenixApiKey"]) {
            doc[key] = json!("fixture-secret");
        }
        let envelope = json!({"format": "vns", "settings": doc}).to_string();
        let payload = extract_import_payload_json(&envelope).unwrap();
        assert!(!payload.contains("fixture-secret"));
        let settings: NotchSettings = serde_json::from_value(doc).unwrap();
        let exported = export_settings_to_string(&settings, "test", "test").unwrap();
        assert!(!exported.contains("fixture-secret"));
        let (imported, _) = import_settings_from_string(&envelope, None, &TestProtector).unwrap();
        assert!(!imported.extension_data.contains_key("PaxSenixApiKey"));
        let mut current = settings.clone();
        current
            .extension_data
            .insert("PaxSenixApiKey".to_owned(), json!("local-pax"));
        let (imported, _) =
            import_settings_from_string(&envelope, Some(&current), &TestProtector).unwrap();
        assert_eq!(imported.extension_data["PaxSenixApiKey"], "local-pax");
        let protected = current
            .to_protected_json_string(&TestProtector, false)
            .unwrap();
        assert!(!protected.contains("local-pax"));
        let restored = NotchSettings::from_protected_json_str(&protected, &TestProtector).unwrap();
        assert_eq!(restored.extension_data["PaxSenixApiKey"], "local-pax");
    }

    struct FailingProtector;
    impl SecretProtector for FailingProtector {
        fn protect(&self, _: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            Err(VnCoreError::Unauthorized("fixture encryption failure"))
        }
        fn unprotect(&self, _: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            Err(VnCoreError::Unauthorized("fixture decryption failure"))
        }
    }

    struct FailingReplacer;
    impl FileReplacer for FailingReplacer {
        fn replace_file(&self, _: &str, _: &str) -> Result<(), VnCoreError> {
            Err(VnCoreError::Failure("fixture replace failure".to_owned()))
        }
    }

    #[test]
    #[cfg_attr(miri, ignore)] // Filesystem integration uses Windows FFI.
    fn load_reports_backup_failure_and_retries_with_working_protector() {
        let dir = temp_dir("backup-load-retry");
        let path = dir.join("settings.json");
        let backup = dir.join("settings.bak-legacy.json");
        fs::write(
            &path,
            json!({"SettingsVersion": CURRENT_SETTINGS_VERSION}).to_string(),
        )
        .unwrap();
        fs::write(&backup, r#"{"YouTubeApiKey":"fixture-secret"}"#).unwrap();
        let clock = FakeClock(AtomicU64::new(100));
        let mut ctx = StoreContext {
            protector: &FailingProtector,
            lock: &NoopLock,
            replacer: &StdReplacer,
            clock: &clock,
            inspector: &NoopInspector,
        };
        let mut store = SettingsStoreCore::new(&path.to_string_lossy()).unwrap();
        assert_ne!(store.load(&ctx).warnings, [] as [String; 0]);
        ctx.protector = &TestProtector;
        assert_eq!(store.load(&ctx).warnings, [] as [String; 0]);
        assert!(
            !fs::read_to_string(backup)
                .unwrap()
                .contains("fixture-secret")
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[cfg_attr(miri, ignore)] // Filesystem integration uses Windows FFI.
    fn backup_protection_reports_failures_and_preserves_original_until_success() {
        let dir = temp_dir("backup-protection");
        let path = dir.join("settings.bak-legacy.json");
        let raw = r#"{"YouTubeApiKey":"fixture-secret","PaxSenixApiKey":"fixture-pax"}"#;
        fs::write(&path, raw).unwrap();
        let store = SettingsStoreCore::new(&dir.join("settings.json").to_string_lossy()).unwrap();
        let clock = FakeClock(AtomicU64::new(100));
        let mut ctx = StoreContext {
            protector: &FailingProtector,
            lock: &NoopLock,
            replacer: &StdReplacer,
            clock: &clock,
            inspector: &NoopInspector,
        };
        let warnings = store.protect_legacy_backup_files(&ctx);
        assert_eq!(warnings.len(), 1);
        assert!(!warnings[0].contains("fixture-secret"));
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        ctx.protector = &TestProtector;
        ctx.replacer = &FailingReplacer;
        assert_eq!(store.protect_legacy_backup_files(&ctx).len(), 1);
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        ctx.replacer = &StdReplacer;
        assert_eq!(store.protect_legacy_backup_files(&ctx), [] as [String; 0]);
        let protected: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        for key in ["YouTubeApiKey", "PaxSenixApiKey"] {
            assert!(is_encrypted(protected[key].as_str().unwrap()));
        }
        assert!(
            !fs::read_dir(&dir).unwrap().any(|e| e
                .unwrap()
                .path()
                .extension()
                .is_some_and(|e| e == "tmp"))
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn edit_session_preview_commit_revert_reset() {
        let initial = NotchSettings {
            width: 230,
            opacity: 0.9,
            ..NotchSettings::default()
        };
        let mut session = SettingsEditSession::new(&initial);
        for i in 0..5 {
            let mut preview = session.applied();
            assert!(!session.preview(&preview));
            preview.width = 250 + i;
            assert!(session.preview(&preview));
            let reverted = session.revert();
            assert_eq!(reverted.width, session.baseline().width);
            preview.width = 230 + i;
            session.commit(&preview);
            session.reset(&preview);
            assert_eq!(session.baseline().width, 230 + i);
        }
        assert!(session.commit_invisible_mode(true).invisible_mode);
        assert!(session.commit_cpp26_notice_seen().has_seen_cpp26_notice);
    }

    #[test]
    fn export_import_strips_secrets_and_checks_restart() {
        let current = NotchSettings {
            width: 300,
            process_priority: "Normal".to_owned(),
            enable_ai_usage_monitoring: true,
            codex_usage_executable: r"C:\tools\codex.exe".to_owned(),
            you_tube_api_key: Some("local-yt-secret".to_owned()),
            enable_spotify_canvas: true,
            allow_online_canvas: true,
            spotify_canvas_consent_version: 1,
            ..NotchSettings::default()
        };
        let exported =
            export_settings_to_string(&current, "2.4.2", "2026-11-26T00:00:00Z").unwrap();
        assert!(!exported.contains("YouTubeApiKey"));
        assert!(!exported.contains("CodexUsageExecutable"));

        let tampered = r#"{"format":"vns","settings":{"SettingsVersion":14,"Width":420,"GpuPreference":2,"ProcessPriority":"High","YouTubeApiKey":"attacker","CodexUsageExecutable":"evil.exe","EnableAiUsageMonitoring":false,"EnableSpotifyCanvas":true,"AllowOnlineCanvas":true,"SpotifyCanvasConsentVersion":1,"NavTabOrder":"Media,Timer"}}"#;
        let (imported, restart) =
            import_settings_from_string(tampered, Some(&current), &TestProtector).unwrap();
        assert!(restart);
        assert_eq!(imported.width, 420);
        assert_eq!(
            imported.you_tube_api_key.as_deref(),
            Some("local-yt-secret")
        );
        assert_eq!(imported.codex_usage_executable, r"C:\tools\codex.exe");
        assert!(imported.enable_ai_usage_monitoring);
        assert!(!imported.enable_spotify_canvas);
        assert_eq!(imported.nav_tab_order, "Media,Timer,AiUsage,Notes");
    }

    struct NoopInspector;
    impl FileReparseInspector for NoopInspector {
        fn inspect_entry(
            &self,
            path: &Path,
        ) -> Result<Option<crate::seam::FileEntryMeta>, VnCoreError> {
            match fs::symlink_metadata(path) {
                Ok(meta) => Ok(Some(crate::seam::FileEntryMeta {
                    attributes: if meta.is_dir() { 0x10 } else { 0 },
                    reparse_tag: 0,
                })),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(err) => Err(VnCoreError::Failure(err.to_string())),
            }
        }
    }

    struct BlockedJunctionInspector(PathBuf);
    impl FileReparseInspector for BlockedJunctionInspector {
        fn inspect_entry(
            &self,
            path: &Path,
        ) -> Result<Option<crate::seam::FileEntryMeta>, VnCoreError> {
            if path == self.0 {
                return Ok(Some(crate::seam::FileEntryMeta {
                    attributes: 0x0410,
                    reparse_tag: 0xA000_0003,
                }));
            }
            Ok(None)
        }
    }

    #[test]
    fn first_write_failure_is_reported_and_a_later_load_can_retry() {
        let dir = temp_dir("initial-write");
        let path = dir.join("settings.json");
        let clock = FakeClock(AtomicU64::new(100));
        let ctx = StoreContext {
            protector: &TestProtector,
            lock: &NoopLock,
            replacer: &StdReplacer,
            clock: &clock,
            inspector: &NoopInspector,
        };
        let mut store = SettingsStoreCore::new(&path.to_string_lossy()).unwrap();
        fs::remove_dir(&dir).unwrap();
        assert_ne!(store.load(&ctx).warnings, [] as [String; 0]);
        fs::create_dir(&dir).unwrap();
        assert_eq!(store.load(&ctx).warnings, [] as [String; 0]);
        assert!(path.is_file());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn quarantine_blocked_by_junction_sets_load_failed_and_rejects_save() {
        let clock = FakeClock(AtomicU64::new(100));
        let folder = PathBuf::from(r"C:\vnotch_miri\app");
        let inspector = BlockedJunctionInspector(folder.clone());
        let ctx = StoreContext {
            protector: &TestProtector,
            lock: &NoopLock,
            replacer: &StdReplacer,
            clock: &clock,
            inspector: &inspector,
        };
        let mut store = SettingsStoreCore {
            settings_path: folder.join("settings.json"),
            app_folder: folder,
            mutex_name: "Local\\Test".to_owned(),
            cached_stamp: None,
            cached_settings: None,
            load_failed: false,
            edit_session: None,
            preset_session: PerformancePresetSession::new(None),
        };
        let res = store.load_from_raw("{broken original", None, &ctx);
        assert!(!res.settings.enable_browser_url_inspection);
        assert!(store.load_failed);
        let save_res = store.save(&NotchSettings::default(), true, &ctx);
        assert!(matches!(save_res, Err(VnCoreError::Unauthorized(_))));
    }

    #[test]
    #[cfg_attr(miri, ignore)] // Requires Windows `CreateDirectoryW` filesystem FFI not supported by Miri
    fn junction_load_leaves_corrupt_file_untouched_and_blocks_save() {
        let dir = temp_dir("junction-quarantine");
        let path = dir.join("settings.json");
        fs::write(&path, "{broken original").unwrap();
        let clock = FakeClock(AtomicU64::new(100));
        let inspector = BlockedJunctionInspector(dir.clone());
        let ctx = StoreContext {
            protector: &TestProtector,
            lock: &NoopLock,
            replacer: &StdReplacer,
            clock: &clock,
            inspector: &inspector,
        };
        let mut store = SettingsStoreCore::new(&path.to_string_lossy()).unwrap();
        let loaded = store.load(&ctx).settings;
        assert!(!loaded.enable_browser_url_inspection);
        assert!(matches!(
            store.save(&NotchSettings::default(), true, &ctx),
            Err(VnCoreError::Unauthorized(_))
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), "{broken original");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg_attr(miri, ignore)] // Requires Windows `CreateDirectoryW` filesystem FFI not supported by Miri
    fn store_dedups_backups_prunes_beyond_ten_and_recovers_corrupt() {
        let dir = temp_dir("store");
        let path = dir.join("settings.json");
        let path_str = path.to_string_lossy().into_owned();
        let clock = FakeClock(AtomicU64::new(100));
        let ctx = StoreContext {
            protector: &TestProtector,
            lock: &NoopLock,
            replacer: &StdReplacer,
            clock: &clock,
            inspector: &NoopInspector,
        };
        let mut store = SettingsStoreCore::new(&path_str).unwrap();
        let mut s = store.load(&ctx).settings;
        assert!(path.exists());
        store.save(&s, true, &ctx).unwrap();
        let count1 = store.sorted_backups().len();
        store.save(&s, true, &ctx).unwrap();
        assert_eq!(store.sorted_backups().len(), count1);
        for i in 0..14 {
            s.width = 200 + i;
            store.save(&s, true, &ctx).unwrap();
        }
        assert_eq!(store.sorted_backups().len(), 10);
        fs::write(&path, "{corrupt json").unwrap();
        let mut store2 = SettingsStoreCore::new(&path_str).unwrap();
        assert!(!store2.load(&ctx).settings.enable_browser_url_inspection);
        let _ = fs::remove_dir_all(&dir);
    }

    fn preset_session_initial() -> NotchSettings {
        NotchSettings {
            width: 265,
            animation_fps: 165,
            notch_style: "liquid-glass".to_owned(),
            you_tube_api_key: Some("secret-during-session".to_owned()),
            enable_spotify_canvas: true,
            allow_online_canvas: true,
            spotify_canvas_consent_version: 1,
            ..NotchSettings::default()
        }
    }

    #[test]
    #[cfg_attr(miri, ignore)] // Requires Windows `CreateDirectoryW` filesystem FFI not supported by Miri
    fn preset_session_backup_and_rollback_preserve_live_secrets() {
        let dir = temp_dir("preset-sess");
        let backup_file = dir.join(PRESET_BACKUP_FILE_NAME);
        let clock = FakeClock(AtomicU64::new(100));
        let initial = preset_session_initial();
        let mut session = PerformancePresetSession::new(None);
        session.set_backup_path_override(Some(backup_file.to_string_lossy().into_owned()));
        let params = PresetSelectParams {
            preset_id: PERF_PRESET_ECO,
            current_snapshot: &initial,
            app_version: "2.4.2",
        };
        let prep = session
            .prepare_select(&params, &TestProtector, &clock)
            .unwrap();
        assert!(prep.captured_backup && backup_file.exists());
        let eco = prep.snapshot.unwrap();
        assert_eq!(
            (eco.notch_style.as_str(), eco.animation_fps),
            ("default", 60)
        );
        session.commit_preset_applied(&eco);
        assert_eq!(session.resolve_active_selection(&eco), PERF_PRESET_ECO);
        let restored = session
            .prepare_rollback(&eco, &TestProtector)
            .snapshot
            .unwrap();
        assert_eq!(restored.width, 265);
        assert_eq!(
            restored.you_tube_api_key.as_deref(),
            Some("secret-during-session")
        );
        verify_reloaded_disk_backup(&backup_file, &initial);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn to_perf_preset_state_recognizes_liquidglass_and_preserves_skin_on_balanced() {
        let mut settings = NotchSettings {
            notch_style: "LiquidGlass".to_owned(),
            ..NotchSettings::default()
        };
        settings.liquid_glass.use_gpu_refraction = false;
        settings.liquid_glass.use_ultimate_gpu = true;
        settings.liquid_glass.target_fps = 144;

        let state = to_perf_preset_state(&settings);
        assert!(state.is_liquid_glass);

        let balanced = apply_preset(crate::perf::presets::PERF_PRESET_BALANCED, state).unwrap();
        assert!(balanced.is_liquid_glass);
        apply_perf_preset_state(balanced, &mut settings);
        assert_eq!(settings.notch_style, "LiquidGlass");
        assert!(settings.liquid_glass.use_gpu_refraction);
        assert!(!settings.liquid_glass.use_ultimate_gpu);
        assert_eq!(settings.liquid_glass.target_fps, 60);
        assert_eq!(
            crate::perf::presets::match_preset(to_perf_preset_state(&settings)),
            crate::perf::presets::PERF_PRESET_BALANCED
        );

        let eco = apply_preset(PERF_PRESET_ECO, to_perf_preset_state(&settings)).unwrap();
        apply_perf_preset_state(eco, &mut settings);
        assert_eq!(settings.notch_style, "default");
    }

    fn verify_reloaded_disk_backup(backup_file: &Path, initial: &NotchSettings) {
        let mut reloaded = PerformancePresetSession::new(None);
        reloaded.set_backup_path_override(Some(backup_file.to_string_lossy().into_owned()));
        let disk_rb = reloaded.prepare_rollback(initial, &TestProtector);
        assert!(disk_rb.prepared);
        let disk_restored = disk_rb.snapshot.unwrap();
        assert_eq!(
            disk_restored.you_tube_api_key.as_deref(),
            Some("secret-during-session")
        );
        assert!(disk_restored.enable_spotify_canvas);
    }

    #[test]
    fn scrub_settings_secrets_redacts_corrupt_and_truncated_json() {
        let corrupt = r#"{ "DeepSeekApiKey": "sk-1234567890abcdef1234567890", "SpotlightDeepSeekApiKey": "sk-1234567890abcdef1234567890", "Width": 250, corrupt_tail"#;
        let scrubbed = scrub_settings_secrets(corrupt);
        assert!(scrubbed.contains("[REDACTED]"));
        assert!(!scrubbed.contains("sk-1234567890abcdef1234567890"));
        assert!(scrubbed.contains("\"Width\": 250"));

        let truncated_val = r#"{"YouTubeApiKey":"AIzaSySecretValueWith\"Quote\"Unclosed"#;
        let scrubbed_trunc = scrub_settings_secrets(truncated_val);
        assert_eq!(scrubbed_trunc, r#"{"YouTubeApiKey":"[REDACTED]""#);

        let bare = "broken sk-abcdef1234567890 tail";
        let scrubbed_bare = scrub_settings_secrets(bare);
        assert_eq!(scrubbed_bare, "broken [REDACTED] tail");
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn create_mutex_name_matches_existing_and_non_existent_paths() {
        let dir = temp_dir("mutex-name");
        let existing = dir.join("settings.json");
        fs::write(&existing, "{}").unwrap();
        let m_existing = create_mutex_name(&existing.to_string_lossy());
        fs::remove_file(&existing).unwrap();
        let m_missing = create_mutex_name(&existing.to_string_lossy());
        assert_eq!(m_existing, m_missing);
        assert!(m_existing.starts_with(r"Local\VNotch_Settings_"));
        assert_eq!(m_existing.len(), r"Local\VNotch_Settings_".len() + 64);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn preset_session_propagates_backup_write_failures() {
        let dir = temp_dir("preset-backup-fail");
        let blocker = dir.join("blocked-backup-dir");
        fs::create_dir_all(&blocker).unwrap();
        let mut session = PerformancePresetSession::new(None);
        session.set_backup_path_override(Some(blocker.to_string_lossy().into_owned()));
        let clock = FakeClock(AtomicU64::new(10));
        let settings = NotchSettings::default();
        let params = PresetSelectParams {
            preset_id: 0,
            current_snapshot: &settings,
            app_version: "1.0.0",
        };
        assert!(
            session
                .prepare_select(&params, &TestProtector, &clock)
                .is_err()
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
