//! Schema V0..V14 -> V15 JSON migration, CSV tab appending, and plaintext credential sealing.

use serde::Serialize;
use serde_json::{Map, Value, json};

use super::base64::{is_encrypted, protect_string};
use super::model::{CURRENT_SETTINGS_VERSION, NotchSettings, SECRET_FIELD_KEYS};
use super::normalize::{
    MAX_ANIMATION_FPS, MIN_ANIMATION_FPS, compute_dynamic_island_width_v3,
    has_accepted_spotify_canvas_consent, is_unicode_whitespace, trim_unicode_whitespace,
};
use crate::error::VnCoreError;
use crate::seam::SecretProtector;

/// Result of migrating raw `settings.json` text.
#[derive(Debug, Clone)]
pub struct MigrationOutcome {
    /// Migrated, decrypted, and property-constrained settings snapshot.
    pub settings: NotchSettings,
    /// `true` when schema steps, plaintext credential protection, or consent revocation mutated disk state.
    pub migrated: bool,
    /// `true` when `SettingsVersion > CURRENT_SETTINGS_VERSION` (preserved unmodified).
    pub is_forward_version: bool,
}

/// Structured failure diagnostic emitted when settings JSON migration fails validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationDiagnostic {
    /// Machine-readable category (`UNSUPPORTED_VERSION`, `MALFORMED_JSON`, `INVALID_SETTINGS`).
    pub error_code: &'static str,
    /// Parsed negative `SettingsVersion` when rejected for unsupported negative schema version.
    pub unsupported_version: Option<i32>,
    /// Human-readable error message matching baseline `JsonException` messages.
    pub message: String,
}

/// Builds a [`MigrationDiagnostic`] describing why `migrate_json_str` rejected `raw_json`.
#[must_use]
pub fn diagnose_migration_invalid_arg(raw_json: &str) -> MigrationDiagnostic {
    if trim_unicode_whitespace(raw_json).is_empty() {
        return MigrationDiagnostic {
            error_code: "INVALID_SETTINGS",
            unsupported_version: None,
            message: "Settings JSON is null or empty".to_owned(),
        };
    }
    match serde_json::from_str::<Value>(raw_json) {
        Err(err) => MigrationDiagnostic {
            error_code: "MALFORMED_JSON",
            unsupported_version: None,
            message: format!("Settings JSON is malformed: {err}"),
        },
        Ok(Value::Object(root)) => diagnose_object_invalid_arg(&root),
        Ok(_) => MigrationDiagnostic {
            error_code: "INVALID_SETTINGS",
            unsupported_version: None,
            message: "Settings JSON is malformed or has an unsupported version.".to_owned(),
        },
    }
}

fn diagnose_object_invalid_arg(root: &Map<String, Value>) -> MigrationDiagnostic {
    if let Some(version) = root
        .get("SettingsVersion")
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        && version < 0
    {
        return MigrationDiagnostic {
            error_code: "UNSUPPORTED_VERSION",
            unsupported_version: Some(version),
            message: format!("Unsupported settings version: {version}"),
        };
    }
    MigrationDiagnostic {
        error_code: "INVALID_SETTINGS",
        unsupported_version: None,
        message: "Settings JSON is malformed or has an unsupported version.".to_owned(),
    }
}

/// Clamps `parsed_fps` to `[min_fps, max_fps]`, returning `InvalidArg` if `min_fps > max_fps`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` when `min_fps > max_fps`.
pub const fn clamp_animation_fps(
    parsed_fps: i32,
    min_fps: i32,
    max_fps: i32,
) -> Result<i32, VnCoreError> {
    if min_fps > max_fps {
        return Err(VnCoreError::InvalidArg("min_fps exceeds max_fps"));
    }
    Ok(if parsed_fps < min_fps {
        min_fps
    } else if parsed_fps > max_fps {
        max_fps
    } else {
        parsed_fps
    })
}

/// Spotify Canvas consent flags evaluated during migration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CanvasConsentState {
    /// Whether the user has accepted the current consent version.
    pub has_accepted: bool,
    /// Whether Spotify Canvas is enabled.
    pub enable_canvas: bool,
    /// Whether online Canvas fetching is allowed.
    pub allow_online: bool,
    /// Stored consent version integer.
    pub consent_version: i32,
}

/// Returns `true` when legacy/unconsented Spotify Canvas flags must be revoked.
#[must_use]
pub const fn should_revoke_canvas_consent(state: CanvasConsentState) -> bool {
    !state.has_accepted && (state.enable_canvas || state.allow_online || state.consent_version != 0)
}

/// Appends `raw_token` to a comma-separated list unless an ASCII case-insensitive match is present.
#[must_use]
pub fn append_csv_token_if_missing(csv: &str, raw_token: &str) -> String {
    let token = trim_unicode_whitespace(raw_token);
    if token.is_empty() {
        return csv.to_owned();
    }
    for part in csv.split(',') {
        if trim_unicode_whitespace(part).eq_ignore_ascii_case(token) {
            return csv.to_owned();
        }
    }
    let trimmed_csv = trim_unicode_whitespace(csv)
        .trim_end_matches(|c: char| c == ',' || is_unicode_whitespace(c));
    if trimmed_csv.is_empty() {
        token.to_owned()
    } else {
        format!("{trimmed_csv},{token}")
    }
}

/// Migrates raw `settings.json` from schema V0..V14 to V15 and protects plaintext credentials.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` for empty/non-object/negative-version JSON or
/// `VnCoreError::Unauthorized` if DPAPI sealing/unsealing fails.
pub fn migrate_json_str(
    raw_json: &str,
    protector: &dyn SecretProtector,
) -> Result<MigrationOutcome, VnCoreError> {
    if trim_unicode_whitespace(raw_json).is_empty() {
        return Err(VnCoreError::InvalidArg("settings JSON is null or empty"));
    }
    let parsed: Value = serde_json::from_str(raw_json)
        .map_err(|_| VnCoreError::InvalidArg("malformed settings JSON"))?;
    let Value::Object(mut root) = parsed else {
        return Err(VnCoreError::InvalidArg(
            "settings JSON root must be an object",
        ));
    };

    let start_version = parse_start_version(&root)?;
    let is_forward_version = start_version > CURRENT_SETTINGS_VERSION;
    let mut migrated = run_schema_steps(&mut root, start_version, is_forward_version);
    migrated |= root.remove("SpotifySpDc").is_some();
    if !is_forward_version {
        root.insert(
            "SettingsVersion".to_owned(),
            json!(CURRENT_SETTINGS_VERSION),
        );
    }
    if protect_plaintext_secrets(&mut root, protector)? {
        migrated = true;
    }

    finalize_migration(
        root,
        MigrationFlags {
            start_version,
            is_forward_version,
            migrated,
        },
        protector,
    )
}

struct MigrationFlags {
    start_version: i32,
    is_forward_version: bool,
    migrated: bool,
}

fn finalize_migration(
    root: Map<String, Value>,
    mut flags: MigrationFlags,
    protector: &dyn SecretProtector,
) -> Result<MigrationOutcome, VnCoreError> {
    let normalized_json = serde_json::to_string(&Value::Object(root))
        .map_err(|e| VnCoreError::Failure(format!("migration serialize failed: {e}")))?;
    let mut settings = NotchSettings::from_protected_json_str(&normalized_json, protector)?;
    settings.settings_version = if flags.is_forward_version {
        flags.start_version
    } else {
        CURRENT_SETTINGS_VERSION
    };
    if apply_consent_revocation(&mut settings) && !flags.is_forward_version {
        flags.migrated = true;
    }
    if flags.start_version < CURRENT_SETTINGS_VERSION {
        flags.migrated = true;
    } else if flags.is_forward_version {
        flags.migrated = false;
    }
    Ok(MigrationOutcome {
        settings,
        migrated: flags.migrated,
        is_forward_version: flags.is_forward_version,
    })
}

fn parse_start_version(root: &Map<String, Value>) -> Result<i32, VnCoreError> {
    let start = match root.get("SettingsVersion").and_then(Value::as_i64) {
        Some(v) => i32::try_from(v)
            .map_err(|_| VnCoreError::InvalidArg("SettingsVersion out of i32 range"))?,
        None => 0,
    };
    if start < 0 {
        return Err(VnCoreError::InvalidArg(
            "unsupported negative SettingsVersion",
        ));
    }
    Ok(start)
}

fn run_schema_steps(
    root: &mut Map<String, Value>,
    start_version: i32,
    is_forward_version: bool,
) -> bool {
    if is_forward_version {
        return false;
    }
    let mut version = start_version;
    let mut migrated = false;
    while version < CURRENT_SETTINGS_VERSION {
        apply_migration_step(root, version);
        migrated = true;
        version += 1;
    }
    migrated
}

fn apply_migration_step(root: &mut Map<String, Value>, version: i32) {
    match version {
        0 => migrate_v0(root),
        2 => ensure_prop(root, "MediaBlurBrightnessBoost", json!(1.4)),
        3 => migrate_v3(root),
        4 => migrate_v4(root),
        5 => ensure_prop(root, "DynamicIslandHeight", json!(40)),
        6 => ensure_prop(root, "ReopenLastViewOnExpand", json!(false)),
        7 => migrate_v7(root),
        9 => {
            root.remove("PaxSenixApiKey");
        }
        10 => migrate_v10(root),
        11 => ensure_prop(root, "EnableSpotlight", json!(true)),
        12 => migrate_v12(root),
        13 => migrate_v13(root),
        14 => append_nav_tab(root, "AiUsage"),
        15 => append_nav_tab(root, "Notes"),
        _ => {}
    }
}

fn ensure_prop(root: &mut Map<String, Value>, key: &str, default_val: Value) {
    if !root.contains_key(key) {
        root.insert(key.to_owned(), default_val);
    }
}

fn migrate_v0(root: &mut Map<String, Value>) {
    ensure_prop(root, "NotchStyle", json!("default"));
    ensure_prop(root, "HoverZoneMargin", json!(60));
}

fn migrate_v3(root: &mut Map<String, Value>) {
    if !root.contains_key("DynamicIslandWidth") {
        let width = root
            .get("Width")
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok())
            .unwrap_or(230);
        root.insert(
            "DynamicIslandWidth".to_owned(),
            json!(compute_dynamic_island_width_v3(width)),
        );
    }
}

fn migrate_v4(root: &mut Map<String, Value>) {
    ensure_prop(root, "EnableBlurEffects", json!(true));
    ensure_prop(root, "AnimationFps", json!(MAX_ANIMATION_FPS));
}

fn migrate_v7(root: &mut Map<String, Value>) {
    ensure_prop(root, "EnableWeather", json!(false));
    ensure_prop(root, "ManualCity", json!(""));
}

fn migrate_v10(root: &mut Map<String, Value>) {
    let parsed = root
        .get("AnimationFps")
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .unwrap_or(MAX_ANIMATION_FPS);
    let clamped = parsed.clamp(MIN_ANIMATION_FPS, MAX_ANIMATION_FPS);
    root.insert("AnimationFps".to_owned(), json!(clamped));
}

fn migrate_v12(root: &mut Map<String, Value>) {
    ensure_prop(root, "EnableLocalOnlyMode", json!(false));
    ensure_prop(root, "AutoCheckUpdates", json!(true));
    ensure_prop(root, "EnableOnlineArtworkLookup", json!(true));
    ensure_prop(root, "EnableOnlineLyrics", json!(true));
    ensure_prop(root, "EnableBrowserUrlInspection", json!(true));
    ensure_prop(root, "EnablePrivacyIndicators", json!(true));
    ensure_prop(root, "EnableDiagnosticLogging", json!(true));
    ensure_prop(root, "EnableSpotlightHistory", json!(true));
}

fn migrate_v13(root: &mut Map<String, Value>) {
    // Schema upgrades must preserve the user's existing opt-in and opt-out choices.
    ensure_prop(root, "EnableSpotifyCanvas", json!(true));
    ensure_prop(root, "AllowOnlineCanvas", json!(true));
    ensure_prop(root, "SpotifyCanvasConsentVersion", json!(1));
}

fn append_nav_tab(root: &mut Map<String, Value>, tab: &str) {
    for key in ["NavTabOrder", "VisibleNavTabs"] {
        if let Some(Value::String(csv)) = root.get(key) {
            let updated = append_csv_token_if_missing(csv, tab);
            root.insert(key.to_owned(), json!(updated));
        }
    }
}

fn protect_plaintext_secrets(
    root: &mut Map<String, Value>,
    protector: &dyn SecretProtector,
) -> Result<bool, VnCoreError> {
    let mut protected_any = false;
    for key in SECRET_FIELD_KEYS {
        let Some(Value::String(raw)) = root.get(key) else {
            continue;
        };
        if !raw.is_empty() && !is_encrypted(raw) {
            let sealed = protect_string(raw, protector)?;
            root.insert(key.to_owned(), json!(sealed));
            protected_any = true;
        }
    }
    Ok(protected_any)
}

fn apply_consent_revocation(settings: &mut NotchSettings) -> bool {
    let has_accepted = has_accepted_spotify_canvas_consent(settings.spotify_canvas_consent_version);
    if should_revoke_canvas_consent(CanvasConsentState {
        has_accepted,
        enable_canvas: settings.enable_spotify_canvas,
        allow_online: settings.allow_online_canvas,
        consent_version: settings.spotify_canvas_consent_version,
    }) {
        settings.spotify_canvas_consent_version = 0;
        settings.enable_spotify_canvas = false;
        settings.allow_online_canvas = false;
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    struct XorProtector;

    #[test]
    fn notes_are_appended_once_and_can_be_hidden_after_upgrade() {
        let raw = r#"{"SettingsVersion":15,"NavTabOrder":"Timer,Media,NOTES","VisibleNavTabs":"Media,Timer"}"#;
        let mut settings = migrate_json_str(raw, &XorProtector).unwrap().settings;
        assert_eq!(settings.nav_tab_order, "Timer,Media,NOTES");
        assert_eq!(settings.visible_nav_tabs, "Media,Timer,Notes");
        settings.visible_nav_tabs = "Media,Timer".into();
        let saved = serde_json::to_string(&settings).unwrap();
        let restored = migrate_json_str(&saved, &XorProtector).unwrap().settings;
        assert_eq!(restored.visible_nav_tabs, "Media,Timer");
    }

    #[test]
    fn schema_upgrades_preserve_accepted_canvas_preferences() {
        let protector = XorProtector;
        for version in 0..=CURRENT_SETTINGS_VERSION {
            for (enabled, allow_online) in
                [(true, true), (false, false), (true, false), (false, true)]
            {
                let raw = json!({
                    "SettingsVersion": version,
                    "EnableSpotifyCanvas": enabled,
                    "AllowOnlineCanvas": allow_online,
                    "SpotifyCanvasConsentVersion": 1,
                    "SpotifyCanvasBrightness": 0.45
                });
                let upgraded = migrate_json_str(&raw.to_string(), &protector).unwrap();
                let saved = serde_json::to_string(&upgraded.settings).unwrap();
                let reloaded = migrate_json_str(&saved, &protector).unwrap();
                assert_eq!(
                    reloaded.settings.enable_spotify_canvas, enabled,
                    "version={version}"
                );
                assert_eq!(
                    reloaded.settings.allow_online_canvas, allow_online,
                    "version={version}"
                );
                assert_eq!(reloaded.settings.spotify_canvas_consent_version, 1);
                assert!((reloaded.settings.spotify_canvas_brightness - 0.45).abs() < f64::EPSILON);
                assert!(!reloaded.migrated);
            }
        }
    }

    impl SecretProtector for XorProtector {
        fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            Ok(plaintext.iter().map(|b| b ^ 0x5A).collect())
        }

        fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            Ok(ciphertext.iter().map(|b| b ^ 0x5A).collect())
        }
    }

    #[test]
    fn append_csv_token_handles_empty_case_and_duplicates() {
        assert_eq!(append_csv_token_if_missing("", "AiUsage"), "AiUsage");
        assert_eq!(
            append_csv_token_if_missing("Media,Timer", "AiUsage"),
            "Media,Timer,AiUsage"
        );
        assert_eq!(
            append_csv_token_if_missing("Media, aiusage ,Timer", "AiUsage"),
            "Media, aiusage ,Timer"
        );
        assert_eq!(
            append_csv_token_if_missing("Media,Timer, ", "AiUsage"),
            "Media,Timer,AiUsage"
        );
        assert_eq!(append_csv_token_if_missing("Media", ""), "Media");
    }

    #[test]
    fn migrator_rejects_invalid_and_protects_plaintext_secrets() {
        let p = XorProtector;
        for bad in [
            "",
            "   \r\n ",
            "null",
            "[1,2,3]",
            "{bad",
            r#"{"SettingsVersion":-1}"#,
        ] {
            assert!(migrate_json_str(bad, &p).is_err(), "expected err for {bad}");
        }
        let neg_diag = diagnose_migration_invalid_arg(r#"{"SettingsVersion":-5}"#);
        assert_eq!(neg_diag.error_code, "UNSUPPORTED_VERSION");
        assert_eq!(neg_diag.unsupported_version, Some(-5));
        assert_eq!(neg_diag.message, "Unsupported settings version: -5");
        assert_eq!(
            diagnose_migration_invalid_arg("{bad").error_code,
            "MALFORMED_JSON"
        );

        let json = r#"{
            "SettingsVersion": 15,
            "YouTubeApiKey": "plain-yt",
            "SpotifySpDc": "plain-spdc",
            "EnableSpotifyCanvas": true,
            "AllowOnlineCanvas": false,
            "SpotifyCanvasConsentVersion": 0
        }"#;
        let out = migrate_json_str(json, &p).unwrap();
        assert!(out.migrated);
        assert_eq!(out.settings.you_tube_api_key.as_deref(), Some("plain-yt"));
        assert!(!out.settings.extension_data.contains_key("SpotifySpDc"));
        assert!(!out.settings.enable_spotify_canvas);
        assert!(!out.settings.allow_online_canvas);
        assert_eq!(out.settings.spotify_canvas_consent_version, 0);
    }
}
