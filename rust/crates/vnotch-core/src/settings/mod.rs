//! Settings schema, V0..V14 migration, DPAPI sealing, search matching, and atomic persistence.

pub mod base64;
pub mod migrator;
pub mod model;
pub mod normalize;
pub mod search;
pub mod store;
pub mod unicode_tables;

pub use base64::{decode_base64, encode_base64, is_encrypted, protect_string, unprotect_string};
pub use migrator::{
    CanvasConsentState, MigrationDiagnostic, MigrationOutcome, append_csv_token_if_missing,
    clamp_animation_fps, diagnose_migration_invalid_arg, migrate_json_str,
    should_revoke_canvas_consent,
};
pub use model::{
    AUTO_BLUETOOTH_BATTERY_DEVICE_ID, CURRENT_SETTINGS_VERSION, DEFAULT_CLAUDE_COLOR,
    DEFAULT_CODEX_COLOR, DEFAULT_LYRICS_PROVIDER_PRIORITY, LiquidGlassConfig, NotchPosition,
    NotchSettings, SECRET_FIELD_KEYS, SYSTEM_BATTERY_DEVICE_ID, approx_eq_f64,
};
pub use normalize::{
    MAX_ANIMATION_FPS, MIN_ANIMATION_FPS, NetworkPrivacyFlags, PRIORITY_HIGH, PRIORITY_NORMAL,
    RestartCheckEndpoint, SPOTIFY_CANVAS_CONSENT_VERSION, check_requires_restart,
    clean_manual_city, compute_dynamic_island_width_v3, has_accepted_spotify_canvas_consent,
    is_generated_backup_name, is_language_valid, network_privacy_allows, normalize_liquid_glass,
    normalize_process_priority, normalize_settings, round_to_even,
};
pub use search::{
    DefaultUnicodeNormalizer, MAX_BATCH_MATCHES, NormalizedRow, SearchBatchOutcome,
    SearchMatchResult, SearchRowSpan, evaluate_batch, get_normalized_score, is_match, normalize,
    normalize_row, score_row,
};
pub use store::{
    FileStamp, MAX_IMPORT_PAYLOAD_BYTES, MAX_SETTINGS_BACKUPS, PRESET_BACKUP_FILE_NAME,
    PerformancePresetSession, PresetSelectParams, PresetSessionState, SettingsEditSession,
    SettingsStoreCore, StoreContext, StoreLoadResult, apply_perf_preset_state, create_mutex_name,
    export_settings_to_string, import_settings_from_string, merge_live_secrets_into_backup,
    to_perf_preset_state, validate_settings_path,
};
