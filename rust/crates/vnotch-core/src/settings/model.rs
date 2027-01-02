//! `NotchSettings`, `LiquidGlassConfig`, and `NotchPosition` models with tolerance equality and clamping.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

use super::base64::{protect_string, unprotect_string};
use crate::clipboard::model::DEFAULT_RETENTION_DAYS;
use crate::error::VnCoreError;
use crate::seam::SecretProtector;

/// Current settings schema version matching `SettingsMigrator.CurrentVersion`.
pub const CURRENT_SETTINGS_VERSION: i32 = 16;
/// Default system battery identifier (`NotchSettings.SystemBatteryDeviceId`).
pub const SYSTEM_BATTERY_DEVICE_ID: &str = "";
/// Auto Bluetooth battery identifier (`NotchSettings.AutoBluetoothBatteryDeviceId`).
pub const AUTO_BLUETOOTH_BATTERY_DEVICE_ID: &str = "__auto_bluetooth__";
/// Default lyrics provider priority list (`LyricsProviderOrder.Default`).
pub const DEFAULT_LYRICS_PROVIDER_PRIORITY: &str = "BiniLyrics,BetterLyrics,BetterLyrics Portato,PaxSenix,PaxSenix: Spotify,PaxSenix: Musixmatch,LyricsPlus,SimpMusic,Unison,YouTube captions,YouTube Music,Megalobiz,KuGou,LRCLIB,Musixmatch,Genius";
/// Default AI Codex accent color.
pub const DEFAULT_CODEX_COLOR: &str = "#00D491";
/// Default AI Claude accent color.
pub const DEFAULT_CLAUDE_COLOR: &str = "#D97757";
const DEFAULT_FILL: &str = "#000000";
const DEFAULT_BORDER: &str = "#D7D9DE";
/// Floating-point equality tolerance matching `NotchSettings.DoubleEquals`.
pub const DOUBLE_EQ_TOLERANCE: f64 = 0.0001;

/// Protected credential JSON property names encrypted on disk with DPAPI.
pub const SECRET_FIELD_KEYS: [&str; 6] = [
    "YouTubeApiKey",
    "SpotlightOpenAIApiKey",
    "SpotlightGeminiApiKey",
    "SpotlightClaudeApiKey",
    "SpotlightDeepSeekApiKey",
    "PaxSenixApiKey",
];

/// Relative anchor position of a dragged notch on its target monitor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct NotchPosition {
    /// Horizontal center fraction in `[0.0, 1.0]`.
    pub x_fraction: f64,
    /// Vertical top fraction in `[0.0, 1.0]`.
    pub y_fraction: f64,
}

impl NotchPosition {
    /// Compares two positions using `NotchSettings` tolerance semantics (`NaN != NaN`).
    #[must_use]
    pub fn value_equals(&self, other: &Self) -> bool {
        approx_eq_f64(self.x_fraction, other.x_fraction, false)
            && approx_eq_f64(self.y_fraction, other.y_fraction, false)
    }
}

/// Optional native material overrides. Missing values follow the selected material.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AdvancedGlass {
    /// Dim in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dim: Option<i32>,
    /// Dark override.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dark_face: Option<bool>,
    /// Adaptive override.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adaptive: Option<bool>,
    /// Adapt Content override.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adapt_to_content: Option<bool>,
    /// Contrast override.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub increase_contrast: Option<bool>,
    /// Reduce Transparency override.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reduce_transparency: Option<bool>,
    /// Reduce Motion override.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reduce_motion: Option<bool>,
    /// Light Angle in degrees.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light_angle: Option<i32>,
    /// Light Travel in degrees.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light_travel: Option<i32>,
    /// Rim Shade in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rim_shade: Option<i32>,
    /// Hairline in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hairline: Option<i32>,
    /// Outer Edge in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outer_edge: Option<i32>,
    /// Light Power in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light_power: Option<i32>,
    /// Shadow Offset in points.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadow_offset: Option<i32>,
    /// Tint Strength in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tint_strength: Option<i32>,
    /// Tint Red channel (0–255).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tint_red: Option<i32>,
    /// Tint Green channel (0–255).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tint_green: Option<i32>,
    /// Tint Blue channel (0–255).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tint_blue: Option<i32>,
    /// Light Lift in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light_lift: Option<i32>,
    /// Light Luminance in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light_luminance: Option<i32>,
    /// Light Luminance Mix in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light_luminance_mix: Option<i32>,
    /// Light Lighten in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light_lighten: Option<i32>,
    /// Light Darken To in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light_darken_to: Option<i32>,
    /// Light Darken in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light_darken: Option<i32>,
    /// Dark Lift in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dark_lift: Option<i32>,
    /// Dark Luminance in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dark_luminance: Option<i32>,
    /// Dark Luminance Mix in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dark_luminance_mix: Option<i32>,
    /// Dark Lighten in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dark_lighten: Option<i32>,
    /// Dark Darken To in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dark_darken_to: Option<i32>,
    /// Dark Darken in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dark_darken: Option<i32>,
}

/// Liquid glass shader and compositor parameters (`LiquidGlassConfig`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct LiquidGlassConfig {
    /// Native material and light controls.
    pub advanced: AdvancedGlass,
    /// Gaussian background blur amount `[0.0, 1.0]`.
    pub blur_amount: f64,
    /// Native glass appearance from clear (0) to tinted (1).
    pub glass_tint: f64,
    /// Use the dark face for glass that follows the color scheme.
    pub dark_glass: bool,
    /// Custom settings explicitly derived from a Regular material preset.
    pub custom_regular: bool,
    /// Index of refraction `[0.0, 1.5]`.
    pub refraction: f64,
    /// Edge bend strength `[0.0, 10.0]`.
    pub edge_bend: f64,
    /// Chromatic aberration intensity `[0.0, 1.0]`.
    pub chromatic_aberration: f64,
    /// Edge highlight strength `[0.0, 1.0]`.
    pub edge_highlight: f64,
    /// Touch light intensity `[0.0, 3.0]`.
    pub touch_light: f64,
    /// Specular intensity `[0.0, 1.0]`.
    pub specular: f64,
    /// Fresnel intensity `[0.0, 1.0]`.
    pub fresnel: f64,
    /// Distortion amount `[0.0, 1.0]`.
    pub distortion: f64,
    /// Squircle corner radius `[0, 50]`.
    pub corner_radius: i32,
    /// Depth radius `[0.05, 0.60]`.
    pub z_radius: f64,
    /// Glass opacity `[0.0, 1.0]`.
    pub opacity: f64,
    /// Color saturation offset `[-1.0, 1.0]`.
    pub saturation: f64,
    /// Color brightness offset `[-0.5, 0.5]`.
    pub brightness: f64,
    /// Drop shadow opacity `[0.0, 1.0]`.
    pub shadow_opacity: f64,
    /// Drop shadow spread `[0, 40]`.
    pub shadow_spread: i32,
    /// Bevel rendering mode `[0, 1]`.
    pub bevel_mode: i32,
    /// Target compositor FPS `[0, 240]`.
    pub target_fps: i32,
    /// Visual variant (`0` = Regular, `1` = Clear).
    pub variant: i32,
    /// Squircle superellipse power factor `[0.5, 10.0]`.
    pub power_factor: f64,
    /// Refraction polynomial coefficient A `[0.0, 20.0]`.
    pub refraction_a: f64,
    /// Refraction polynomial coefficient B `[0.0, 20.0]`.
    pub refraction_b: f64,
    /// Refraction polynomial coefficient C `[0.0, 20.0]`.
    pub refraction_c: f64,
    /// Refraction polynomial coefficient D `[0.0, 20.0]`.
    pub refraction_d: f64,
    /// Fresnel power `[0.1, 10.0]`.
    #[serde(rename = "FPower")]
    pub f_power: f64,
    /// Subtle surface grain noise `[0.0, 1.0]`.
    pub noise: f64,
    /// Specular glow weight `[-2.0, 2.0]`.
    pub glow_weight: f64,
    /// Specular glow bias `[-2.0, 2.0]`.
    pub glow_bias: f64,
    /// Specular glow smoothstep edge 0 `[-2.0, 2.0]`.
    pub glow_edge0: f64,
    /// Specular glow smoothstep edge 1 `[-2.0, 2.0]`.
    pub glow_edge1: f64,
    /// Legacy screen-capture exclusion flag.
    pub hide_from_screen_capture: bool,
    /// Whether GPU refraction lens is enabled.
    pub use_gpu_refraction: bool,
    /// Whether uncapped ultimate GPU pacing is enabled.
    pub use_ultimate_gpu: bool,
    /// Unknown forward-compatible JSON fields.
    #[serde(flatten)]
    pub extension_data: BTreeMap<String, Value>,
}

impl Default for LiquidGlassConfig {
    #[allow(
        clippy::too_many_lines,
        reason = "Flat LiquidGlassConfig default values"
    )]
    fn default() -> Self {
        Self {
            blur_amount: 0.15,
            advanced: AdvancedGlass::default(),
            glass_tint: 0.5,
            dark_glass: false,
            custom_regular: false,
            refraction: 1.0,
            edge_bend: 1.50,
            chromatic_aberration: 0.12,
            edge_highlight: 0.36,
            touch_light: 0.0,
            specular: 0.0,
            fresnel: 0.0,
            distortion: 0.0,
            corner_radius: 20,
            z_radius: 0.26,
            opacity: 1.0,
            saturation: 0.05,
            brightness: 0.0,
            shadow_opacity: 0.35,
            shadow_spread: 16,
            bevel_mode: 0,
            target_fps: 0,
            variant: 0,
            power_factor: 3.0,
            refraction_a: 0.7,
            refraction_b: 2.3,
            refraction_c: 5.2,
            refraction_d: 6.9,
            f_power: 1.0,
            noise: 0.0,
            glow_weight: 0.692,
            glow_bias: -0.040,
            glow_edge0: 0.441,
            glow_edge1: -0.474,
            hide_from_screen_capture: false,
            use_gpu_refraction: true,
            use_ultimate_gpu: false,
            extension_data: BTreeMap::new(),
        }
    }
}

impl LiquidGlassConfig {
    /// Effective material dimming in percent for the surface's default appearance.
    pub fn dim_percent(&self, dark: bool) -> i32 {
        let clear_dark = self.variant == 1 && self.advanced.dark_face.unwrap_or(dark);
        self.advanced.dim.unwrap_or(if clear_dark { 35 } else { 0 })
    }

    /// Compares two `LiquidGlassConfig` values using native `allow_nan_equal = true` semantics.
    #[inline]
    #[must_use]
    pub fn value_equals(&self, other: &Self) -> bool {
        self.flags_and_ints_eq(other)
            && self.advanced == other.advanced
            && self.scalars_optical_eq(other)
            && self.scalars_refraction_eq(other)
            && extension_data_equals(&self.extension_data, &other.extension_data)
    }

    fn scalars_optical_eq(&self, other: &Self) -> bool {
        approx_eq_f64(self.blur_amount, other.blur_amount, true)
            && approx_eq_f64(self.glass_tint, other.glass_tint, true)
            && self.dark_glass == other.dark_glass
            && self.custom_regular == other.custom_regular
            && approx_eq_f64(self.refraction, other.refraction, true)
            && approx_eq_f64(self.edge_bend, other.edge_bend, true)
            && approx_eq_f64(self.chromatic_aberration, other.chromatic_aberration, true)
            && approx_eq_f64(self.edge_highlight, other.edge_highlight, true)
            && approx_eq_f64(self.touch_light, other.touch_light, true)
            && approx_eq_f64(self.specular, other.specular, true)
            && approx_eq_f64(self.fresnel, other.fresnel, true)
            && approx_eq_f64(self.distortion, other.distortion, true)
            && approx_eq_f64(self.z_radius, other.z_radius, true)
            && approx_eq_f64(self.opacity, other.opacity, true)
            && approx_eq_f64(self.saturation, other.saturation, true)
            && approx_eq_f64(self.brightness, other.brightness, true)
            && approx_eq_f64(self.shadow_opacity, other.shadow_opacity, true)
    }

    fn scalars_refraction_eq(&self, other: &Self) -> bool {
        approx_eq_f64(self.power_factor, other.power_factor, true)
            && approx_eq_f64(self.refraction_a, other.refraction_a, true)
            && approx_eq_f64(self.refraction_b, other.refraction_b, true)
            && approx_eq_f64(self.refraction_c, other.refraction_c, true)
            && approx_eq_f64(self.refraction_d, other.refraction_d, true)
            && approx_eq_f64(self.f_power, other.f_power, true)
            && approx_eq_f64(self.noise, other.noise, true)
            && approx_eq_f64(self.glow_weight, other.glow_weight, true)
            && approx_eq_f64(self.glow_bias, other.glow_bias, true)
            && approx_eq_f64(self.glow_edge0, other.glow_edge0, true)
            && approx_eq_f64(self.glow_edge1, other.glow_edge1, true)
    }

    fn flags_and_ints_eq(&self, other: &Self) -> bool {
        self.corner_radius == other.corner_radius
            && self.shadow_spread == other.shadow_spread
            && self.bevel_mode == other.bevel_mode
            && self.target_fps == other.target_fps
            && self.variant == other.variant
            && self.hide_from_screen_capture == other.hide_from_screen_capture
            && self.use_gpu_refraction == other.use_gpu_refraction
            && self.use_ultimate_gpu == other.use_ultimate_gpu
    }
}

/// Complete persisted user preferences model matching `VNotch.Models.NotchSettings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "JSON DTO matching C# NotchSettings boolean properties"
)]
pub struct NotchSettings {
    /// Schema version (`0..=15`, or `> 15` for forward compatibility).
    pub settings_version: i32,
    /// Ghost / invisible capture mode toggle.
    pub invisible_mode: bool,
    /// Interaction audio feedback toggle.
    pub enable_interaction_sounds: bool,
    /// Interaction sound volume `[0.0, 1.0]`.
    pub interaction_sound_volume: f64,
    /// Reduce application motion in addition to system and battery preferences.
    pub reduce_motion: bool,
    /// Last executed application version string.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub last_run_version: String,
    /// Accent color name or hex code.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub accent_color: String,
    /// Compact content when the pill has no active presentation.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub idle_widget: String,
    /// Include seconds in the compact clock.
    pub idle_show_seconds: bool,
    /// Include the local date beside the compact clock.
    pub idle_show_date: bool,
    /// Reveal compact content only while hovering over the notch.
    pub idle_hover_only: bool,
    /// Compact widget opacity in percent.
    pub idle_opacity: f64,
    /// Solid skin background in #RRGGBB.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub notch_fill_color: String,
    /// Show a thin contour over the notch skin.
    pub enable_notch_border: bool,
    /// Contour color retained while the border is hidden.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub notch_border_color: String,
    /// Notch base width `[1, 8192]` (normalized to `[100, 4000]`).
    pub width: i32,
    /// Dynamic Island pill width `[1, 8192]`.
    pub dynamic_island_width: i32,
    /// Dynamic Island pill height `[1, 8192]`.
    pub dynamic_island_height: i32,
    /// Notch base height `[1, 8192]` (normalized to `[20, 200]`).
    pub height: i32,
    /// Notch corner radius `[0, 4096]` (normalized to `[0, 50]`).
    pub corner_radius: i32,
    /// Window opacity `[0.1, 1.0]`.
    pub opacity: f64,
    /// Media blur brightness multiplier `[0.0, 2.0]`.
    pub media_blur_brightness_boost: f64,
    /// Media blur dark overlay opacity `[0.0, 1.0]`.
    pub media_blur_dark_overlay: f64,
    /// Brighten dark lyrics backgrounds toggle.
    pub brighten_dark_lyrics_background: bool,
    /// Master blur toggle.
    pub enable_blur_effects: bool,
    /// Show media artwork behind notch toggle.
    pub show_media_art_background: bool,
    /// Target animation FPS `[30, 550]`.
    pub animation_fps: i32,
    /// Auto-match animation FPS to monitor refresh rate.
    pub auto_animation_fps: bool,
    /// Allow user to drag notch position.
    pub allow_notch_dragging: bool,
    /// Saved custom dragged notch coordinates.
    pub custom_notch_position: Option<NotchPosition>,
    /// Selected monitor index.
    pub monitor_index: i32,
    /// Selected monitor device ID.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub monitor_device_id: String,
    /// Hide webcam widget toggle.
    pub hide_camera: bool,
    /// Auto-delete sensitive clipboard entries.
    pub clipboard_auto_delete_sensitive: bool,
    /// Encrypt legacy clipboard files and local label metadata.
    pub clipboard_encrypt_history_files: bool,
    /// Maximum age of ordinary clipboard entries in days.
    pub clipboard_retention_days: i32,
    /// Capture text clipboard changes.
    pub clipboard_capture_text: bool,
    /// Capture image clipboard changes.
    pub clipboard_capture_images: bool,
    /// Capture file-drop clipboard changes.
    pub clipboard_capture_files: bool,
    /// Clipboard capture debounce delay in ms `[100, 2000]`.
    pub clipboard_capture_delay: i32,
    /// Global clipboard drawer hotkey.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub clipboard_hotkey: String,
    /// Global shortcut for muting or unmuting the default microphone.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub microphone_hotkey: String,
    /// Global shortcut for collapsing the notch.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub collapse_hotkey: String,
    /// Global shortcut for expanding the notch.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub expand_hotkey: String,
    /// Active live translation model ID.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub translation_model_id: String,
    /// Live translation enabled flag.
    pub enable_live_translation: bool,
    /// Suppress live translation in fullscreen apps.
    pub translation_ignore_fullscreen: bool,
    /// Semicolon-separated process names excluded from translation.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub translation_excluded_apps: String,
    /// Auto-translate detected subtitles.
    pub auto_live_translation: bool,
    /// Format translated text punctuation.
    pub format_translation_text: bool,
    /// Post-process translations with humanizer.
    pub enable_translation_humanizer: bool,
    /// Translation source language code.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub translation_source_language: String,
    /// Translation target language code.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub translation_target_language: String,
    /// Inline currency conversion toggle.
    pub enable_currency_conversion: bool,
    /// Target currency code or `"auto"`.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub translation_target_currency: String,
    /// Idle minutes before unloading translation model `[0, 60]`.
    pub translation_model_idle_minutes: i32,
    /// Translation cache TTL in minutes `[1, 240]`.
    pub translation_cache_minutes: i32,
    /// Maximum cached translation entries `[0, 512]`.
    pub translation_cache_entries: i32,
    /// Offloaded GPU layers `[0, 128]`.
    pub translation_gpu_layers: i32,
    /// Inference thread count `[0, 64]`.
    pub translation_threads: i32,
    /// Batch thread count `[0, 64]`.
    pub translation_batch_threads: i32,
    /// Context token window `[2048, 8192]`.
    pub translation_context_size: i32,
    /// Prompt batch size `[32, 512]`.
    pub translation_batch_size: i32,
    /// Maximum output tokens `[128, 1024]`.
    pub translation_output_tokens: i32,
    /// Sampling temperature percent `[0, 100]`.
    pub translation_temperature_percent: i32,
    /// Nucleus top-p percent `[1, 100]`.
    pub translation_top_p_percent: i32,
    /// Top-K sampling limit `[1, 100]`.
    pub translation_top_k: i32,
    /// Translation timeout in seconds `[15, 600]`.
    pub translation_timeout_seconds: i32,
    /// Selected webcam device ID.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub camera_device_id: String,
    /// Selected audio visualizer device ID.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub visualizer_audio_device_id: String,
    /// Selected battery monitoring device ID.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub battery_device_id: String,
    /// Launch at Windows logon toggle.
    pub auto_start: bool,
    /// Keep notch behind normal windows.
    pub stay_behind_windows: bool,
    /// Expand notch on mouse hover.
    pub enable_hover_expand: bool,
    /// Disable automatic collapse on pointer exit.
    pub disable_mouse_leave_auto_close: bool,
    /// Keep media panel pinned across track changes.
    pub keep_media_pinned_on_track_change: bool,
    /// Reopen last active view when expanding.
    pub reopen_last_view_on_expand: bool,
    /// Animation speed multiplier `[0.5, 2.0]`.
    pub animation_speed: f64,
    /// Hover expand delay in ms `[0, 500]`.
    pub hover_expand_delay: i32,
    /// Hover collapse delay in ms `[100, 2000]`.
    pub hover_collapse_delay: i32,
    /// Hover trigger margin in px `[10, 100]`.
    pub hover_zone_margin: i32,
    /// Compact expansion width multiplier `[1.0, 1.6]`.
    pub compact_expand_multiplier: f64,
    /// Medium expansion width multiplier `[1.4, 2.6]`.
    pub medium_expand_multiplier: f64,
    /// Large expansion width multiplier `[2.0, 4.0]`.
    pub large_expand_multiplier: f64,
    /// Drop shadow toggle.
    pub enable_shadow: bool,
    /// Notch visual style (`"default"` or `"liquid-glass"`).
    #[serde(deserialize_with = "deserialize_null_default")]
    pub notch_style: String,
    /// Active Liquid Glass configuration.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub liquid_glass: LiquidGlassConfig,
    /// Saved custom Liquid Glass snapshot.
    pub liquid_glass_custom: Option<LiquidGlassConfig>,
    /// Selected Liquid Glass preset (`"custom"`, `"frosted"`, `"dark"`).
    #[serde(deserialize_with = "deserialize_null_default")]
    pub liquid_glass_preset: String,
    /// Floating Dynamic Island mode toggle.
    pub enable_dynamic_island_mode: bool,
    /// Hide on exclusive fullscreen apps.
    pub hide_on_exclusive_fullscreen: bool,
    /// Hide on windowed/borderless fullscreen apps.
    pub hide_on_windowed_fullscreen: bool,
    /// Enable performance diagnostic overlay.
    pub enable_debug_mode: bool,
    /// Saved diagnostic overlay X coordinate.
    pub debug_window_x: Option<f64>,
    /// Saved diagnostic overlay Y coordinate.
    pub debug_window_y: Option<f64>,
    /// Auto-hide notch when idle.
    pub enable_idle_auto_hide: bool,
    /// Idle auto-hide delay in ms `[1, 60000]`.
    pub idle_auto_hide_delay: i32,
    /// Show music change notifications.
    pub show_music_notifications: bool,
    /// Show system notifications.
    pub show_system_notifications: bool,
    /// Auto-dismiss notifications.
    pub auto_dismiss_notifications: bool,
    /// Show the Bluetooth control in the expanded status bar.
    pub show_bluetooth_indicator: bool,
    /// Show battery pill indicator.
    pub show_battery_indicator: bool,
    /// Show percentage text beside the battery icon.
    pub show_battery_percentage: bool,
    /// Show the network control in the expanded status bar.
    pub show_network_indicator: bool,
    /// Show the display control in the expanded status bar.
    pub show_display_indicator: bool,
    /// Show the Settings shortcut in expanded views.
    pub show_settings_button: bool,
    /// Comma-separated order of the battery, network, display, and Settings controls.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub control_center_order: String,
    /// Notification toast duration in ms `[1000, 30000]`.
    pub notification_duration: i32,
    /// AI Smart Crop artwork framing toggle.
    pub enable_smart_crop: bool,
    /// Portrait subject blur toggle.
    pub enable_subject_blur: bool,
    /// Trackpad/mouse gesture controls toggle.
    pub enable_gesture_controls: bool,
    /// First-launch Hello greeting toggle.
    pub enable_hello_greeting: bool,
    /// Spotlight launcher enabled flag.
    pub enable_spotlight: bool,
    /// Default Spotlight queries to AI chat mode.
    pub spotlight_default_ai: bool,
    /// Spotlight AI streaming cadence `[2, 30]` words/sec.
    pub spotlight_ai_words_per_second: i32,
    /// Selected Spotlight AI provider name.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub spotlight_ai_provider: String,
    /// `OpenAI` API key (DPAPI-encrypted on disk).
    #[serde(rename = "SpotlightOpenAIApiKey")]
    pub spotlight_open_ai_api_key: Option<String>,
    /// `OpenAI` model override.
    #[serde(
        rename = "SpotlightOpenAIModel",
        deserialize_with = "deserialize_null_default"
    )]
    pub spotlight_open_ai_model: String,
    /// Gemini API key (DPAPI-encrypted on disk).
    pub spotlight_gemini_api_key: Option<String>,
    /// Gemini model override.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub spotlight_gemini_model: String,
    /// Claude API key (DPAPI-encrypted on disk).
    pub spotlight_claude_api_key: Option<String>,
    /// Claude model override.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub spotlight_claude_model: String,
    /// `DeepSeek` API key (DPAPI-encrypted on disk).
    pub spotlight_deep_seek_api_key: Option<String>,
    /// `DeepSeek` model override.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub spotlight_deep_seek_model: String,
    /// Shared lyrics overlay toggle for Spotify, TIDAL and `YouTube Music`.
    pub enable_spotify_lyrics: bool,
    /// Comma-separated lyrics provider priority order.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub lyrics_provider_priority: String,
    /// Spotify Canvas video background toggle for Spotify, TIDAL and `YouTube Music`.
    pub enable_spotify_canvas: bool,
    /// Spotify Canvas consent acknowledgement version.
    pub spotify_canvas_consent_version: i32,
    /// Spotify Canvas brightness `[0.2, 1.0]`.
    pub spotify_canvas_brightness: f64,
    /// `YouTube` subtitles overlay toggle.
    pub enable_you_tube_subtitles: bool,
    /// Ignore auto-generated `YouTube` captions.
    pub ignore_you_tube_auto_subtitles: bool,
    /// Weather widget enabled flag.
    pub enable_weather: bool,
    /// Manual city override for weather lookup.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub manual_city: String,
    /// `YouTube` Data API lookup toggle.
    pub enable_you_tube_api: bool,
    /// `YouTube` Data API key (DPAPI-encrypted on disk).
    pub you_tube_api_key: Option<String>,
    /// Subtitle language priority list.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub subtitle_priority: String,
    /// Active UI locale code.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub language: String,
    /// Default expanded widget tab.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub expanded_widget: String,
    /// AI subscription usage monitoring toggle.
    pub enable_ai_usage_monitoring: bool,
    /// Track Codex usage quota.
    pub track_codex_usage: bool,
    /// Track Claude usage quota.
    pub track_claude_usage: bool,
    /// Custom Codex CLI executable path.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub codex_usage_executable: String,
    /// Ordered comma-separated navigation tabs.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub nav_tab_order: String,
    /// A fresh profile is waiting for its initial navigation choices.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub personalization_pending: bool,
    /// Visible comma-separated navigation tabs.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub visible_nav_tabs: String,
    /// Clock widget face style.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub clock_page_style: String,
    /// Windows process priority class (`"Normal"` or `"High"`).
    #[serde(deserialize_with = "deserialize_null_default")]
    pub process_priority: String,
    /// GPU preference (`0` = `Auto`, `1` = `PowerSaving`, `2` = `HighPerformance`).
    pub gpu_preference: i32,
    /// Whether user dismissed the native runtime notice.
    pub has_seen_cpp26_notice: bool,
    /// Strict offline local-only mode toggle.
    pub enable_local_only_mode: bool,
    /// Allow online AI requests.
    pub allow_online_ai: bool,
    /// Allow online subtitle requests.
    pub allow_online_subtitles: bool,
    /// Allow online Spotify Canvas fetches.
    pub allow_online_canvas: bool,
    /// Allow online weather fetches.
    pub allow_online_weather: bool,
    /// Persist Spotlight AI conversation history.
    pub save_ai_chat_history: bool,
    /// Automatically check GitHub releases for updates.
    pub auto_check_updates: bool,
    /// Include prerelease builds when checking updates.
    pub include_prerelease_updates: bool,
    /// Allow online album artwork lookup.
    pub enable_online_artwork_lookup: bool,
    /// Allow online lyrics lookup.
    pub enable_online_lyrics: bool,
    /// Allow browser window title URL inspection.
    pub enable_browser_url_inspection: bool,
    /// Enable camera/microphone privacy indicators.
    pub enable_privacy_indicators: bool,
    /// Enable runtime diagnostic logging.
    pub enable_diagnostic_logging: bool,
    /// Enable Spotlight query history.
    pub enable_spotlight_history: bool,
    /// Show Codex quota in AI usage widget.
    pub ai_usage_show_codex: bool,
    /// Show Claude quota in AI usage widget.
    pub ai_usage_show_claude: bool,
    /// Display Claude before Codex in AI usage widget.
    pub ai_usage_claude_first: bool,
    /// Compact layout for AI usage widget.
    pub ai_usage_compact: bool,
    /// Show used percentage instead of remaining.
    pub ai_usage_show_used_percent: bool,
    /// Show weekly quota row.
    pub ai_usage_show_weekly: bool,
    /// Show reset countdown timestamps.
    pub ai_usage_show_resets: bool,
    /// Show subscription plan badge.
    pub ai_usage_show_plan: bool,
    /// Show provider logos.
    pub ai_usage_show_logos: bool,
    /// Show account identifiers.
    pub ai_usage_show_account: bool,
    /// Color-code quota bars by health threshold.
    pub ai_usage_status_colors: bool,
    /// AI usage progress bar height in px `[3, 10]`.
    pub ai_usage_bar_height: i32,
    /// AI usage motion intensity percent `[0, 100]`.
    pub ai_usage_motion_intensity: i32,
    /// Codex quota bar hex color.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub ai_usage_codex_color: String,
    /// Claude quota bar hex color.
    #[serde(deserialize_with = "deserialize_null_default")]
    pub ai_usage_claude_color: String,
    /// Forward-compatible unknown JSON fields (preserved when `settings_version > 15`).
    #[serde(flatten)]
    pub extension_data: BTreeMap<String, Value>,
    /// Transient dirty tracking flag (not serialized).
    #[serde(skip)]
    pub is_dirty: bool,
}

impl Default for NotchSettings {
    #[allow(
        clippy::too_many_lines,
        reason = "Flat 158-field NotchSettings::default() struct literal matching C# model"
    )]
    fn default() -> Self {
        Self {
            settings_version: 0,
            invisible_mode: false,
            enable_interaction_sounds: true,
            interaction_sound_volume: 0.0,
            reduce_motion: false,
            last_run_version: String::new(),
            accent_color: "default".to_owned(),
            idle_widget: "none".to_owned(),
            idle_show_seconds: false,
            idle_show_date: false,
            idle_hover_only: false,
            idle_opacity: 100.0,
            notch_fill_color: DEFAULT_FILL.to_owned(),
            enable_notch_border: false,
            notch_border_color: DEFAULT_BORDER.to_owned(),
            width: 230,
            dynamic_island_width: 220,
            dynamic_island_height: 40,
            height: 34,
            corner_radius: 8,
            opacity: 1.0,
            media_blur_brightness_boost: 2.0,
            media_blur_dark_overlay: 0.0,
            brighten_dark_lyrics_background: false,
            enable_blur_effects: true,
            show_media_art_background: true,
            animation_fps: 240,
            auto_animation_fps: true,
            allow_notch_dragging: false,
            custom_notch_position: None,
            monitor_index: 0,
            monitor_device_id: String::new(),
            hide_camera: false,
            clipboard_auto_delete_sensitive: false,
            clipboard_encrypt_history_files: false,
            clipboard_retention_days: DEFAULT_RETENTION_DAYS,
            clipboard_capture_text: true,
            clipboard_capture_images: true,
            clipboard_capture_files: true,
            clipboard_capture_delay: 250,
            clipboard_hotkey: String::new(),
            microphone_hotkey: String::new(),
            collapse_hotkey: String::new(),
            expand_hotkey: String::new(),
            translation_model_id: "small100-int8-v1".to_owned(),
            enable_live_translation: false,
            translation_ignore_fullscreen: true,
            translation_excluded_apps: "cs2;csgo;VALORANT-Win64-Shipping;GenshinImpact".to_owned(),
            auto_live_translation: false,
            format_translation_text: true,
            enable_translation_humanizer: true,
            translation_source_language: "auto".to_owned(),
            translation_target_language: "vi".to_owned(),
            enable_currency_conversion: true,
            translation_target_currency: "auto".to_owned(),
            translation_model_idle_minutes: 5,
            translation_cache_minutes: 30,
            translation_cache_entries: 128,
            translation_gpu_layers: 36,
            translation_threads: 0,
            translation_batch_threads: 0,
            translation_context_size: 2048,
            translation_batch_size: 512,
            translation_output_tokens: 768,
            translation_temperature_percent: 20,
            translation_top_p_percent: 80,
            translation_top_k: 20,
            translation_timeout_seconds: 90,
            camera_device_id: String::new(),
            visualizer_audio_device_id: String::new(),
            battery_device_id: SYSTEM_BATTERY_DEVICE_ID.to_owned(),
            auto_start: true,
            stay_behind_windows: false,
            enable_hover_expand: false,
            disable_mouse_leave_auto_close: true,
            keep_media_pinned_on_track_change: true,
            reopen_last_view_on_expand: false,
            animation_speed: 2.0,
            hover_expand_delay: 0,
            hover_collapse_delay: 500,
            hover_zone_margin: 60,
            compact_expand_multiplier: 1.2,
            medium_expand_multiplier: 1.8,
            large_expand_multiplier: 2.5,
            enable_shadow: true,
            notch_style: "default".to_owned(),
            liquid_glass: LiquidGlassConfig::default(),
            liquid_glass_custom: None,
            liquid_glass_preset: "custom".to_owned(),
            enable_dynamic_island_mode: false,
            hide_on_exclusive_fullscreen: false,
            hide_on_windowed_fullscreen: false,
            enable_debug_mode: false,
            debug_window_x: None,
            debug_window_y: None,
            enable_idle_auto_hide: false,
            idle_auto_hide_delay: 5000,
            show_music_notifications: true,
            show_system_notifications: true,
            auto_dismiss_notifications: true,
            show_bluetooth_indicator: true,
            show_battery_indicator: true,
            show_battery_percentage: false,
            show_network_indicator: true,
            show_display_indicator: true,
            show_settings_button: true,
            control_center_order: "bluetooth,battery,network,display,settings".to_owned(),
            notification_duration: 5000,
            enable_smart_crop: true,
            enable_subject_blur: true,
            enable_gesture_controls: true,
            enable_hello_greeting: true,
            enable_spotlight: true,
            spotlight_default_ai: false,
            spotlight_ai_words_per_second: 9,
            spotlight_ai_provider: "OpenAI".to_owned(),
            spotlight_open_ai_api_key: Some(String::new()),
            spotlight_open_ai_model: String::new(),
            spotlight_gemini_api_key: Some(String::new()),
            spotlight_gemini_model: String::new(),
            spotlight_claude_api_key: Some(String::new()),
            spotlight_claude_model: String::new(),
            spotlight_deep_seek_api_key: Some(String::new()),
            spotlight_deep_seek_model: String::new(),
            enable_spotify_lyrics: true,
            lyrics_provider_priority: DEFAULT_LYRICS_PROVIDER_PRIORITY.to_owned(),
            enable_spotify_canvas: true,
            spotify_canvas_consent_version: 1,
            spotify_canvas_brightness: 0.7,
            enable_you_tube_subtitles: true,
            ignore_you_tube_auto_subtitles: true,
            enable_weather: false,
            manual_city: String::new(),
            enable_you_tube_api: false,
            you_tube_api_key: Some(String::new()),
            subtitle_priority: "native,english,auto".to_owned(),
            language: "en".to_owned(),
            expanded_widget: "clock".to_owned(),
            enable_ai_usage_monitoring: false,
            track_codex_usage: true,
            track_claude_usage: true,
            codex_usage_executable: String::new(),
            nav_tab_order: crate::platform::DEFAULT_NAV_TABS.to_owned(),
            personalization_pending: false,
            visible_nav_tabs: crate::platform::DEFAULT_NAV_TABS.to_owned(),
            clock_page_style: "analog".to_owned(),
            process_priority: "Normal".to_owned(),
            gpu_preference: 0,
            has_seen_cpp26_notice: false,
            enable_local_only_mode: false,
            allow_online_ai: true,
            allow_online_subtitles: true,
            allow_online_canvas: true,
            allow_online_weather: true,
            save_ai_chat_history: true,
            auto_check_updates: true,
            include_prerelease_updates: false,
            enable_online_artwork_lookup: true,
            enable_online_lyrics: true,
            enable_browser_url_inspection: true,
            enable_privacy_indicators: true,
            enable_diagnostic_logging: true,
            enable_spotlight_history: true,
            ai_usage_show_codex: true,
            ai_usage_show_claude: true,
            ai_usage_claude_first: false,
            ai_usage_compact: false,
            ai_usage_show_used_percent: false,
            ai_usage_show_weekly: true,
            ai_usage_show_resets: true,
            ai_usage_show_plan: true,
            ai_usage_show_logos: true,
            ai_usage_show_account: true,
            ai_usage_status_colors: true,
            ai_usage_bar_height: 5,
            ai_usage_motion_intensity: 75,
            ai_usage_codex_color: DEFAULT_CODEX_COLOR.to_owned(),
            ai_usage_claude_color: DEFAULT_CLAUDE_COLOR.to_owned(),
            extension_data: BTreeMap::new(),
            is_dirty: false,
        }
    }
}

/// Presentation values shared by the Settings preview and the compact shell.
#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Independent UI visibility and validation flags"
)]
pub struct NotchAppearance {
    idle_widget: &'static str,
    /// Show the local clock in the compact notch.
    pub show_time: bool,
    /// Show the last permitted weather reading.
    pub show_weather: bool,
    show_idle_options: bool,
    /// Update on second boundaries instead of minutes.
    pub show_seconds: bool,
    /// Append the system short date.
    pub show_date: bool,
    /// Reveal compact content only while hovered.
    pub hover_only: bool,
    /// Widget opacity normalized to 0..=1.
    pub widget_opacity: f64,
    /// Validated idle fill in #RRGGBB notation.
    pub fill: String,
    /// Validated outline in #RRGGBB notation.
    pub border: String,
    valid_fill: bool,
    valid_border: bool,
    /// Use dark foreground on a light idle fill.
    pub dark_ink: bool,
    /// High-contrast fill for expanded views.
    pub active_fill: String,
}

fn idle_widget(value: &str) -> &'static str {
    match value {
        "time" => "time",
        "weather" => "weather",
        "both" => "both",
        _ => "none",
    }
}

impl NotchSettings {
    /// Audible fallback for invalid gain and explicit unmute at zero volume.
    pub const FALLBACK_SOUND_VOLUME: f64 = 0.55;

    /// Resolve colors and widget selection before the UI creates brushes.
    #[must_use]
    pub fn notch_appearance(&self) -> NotchAppearance {
        use crate::imaging::palette::get_contrast_ratio;

        let mode = idle_widget(&self.idle_widget);
        let fill = normalize_hex_color(self.notch_fill_color.trim(), DEFAULT_FILL);
        let border = normalize_hex_color(self.notch_border_color.trim(), DEFAULT_BORDER);
        let [_, r, g, b] = u32::from_str_radix(&fill[1..], 16)
            .unwrap_or_default()
            .to_be_bytes();
        // Media and notifications use white text. Shade all channels together so
        // neutral backgrounds stay neutral, unlike artwork palette accents.
        let mut active = [r, g, b];
        while get_contrast_ratio(active, [255; 3]) < 4.5 {
            active = active.map(|channel| channel - channel.div_ceil(16));
        }
        let [ar, ag, ab] = active;
        let show_time = matches!(mode, "time" | "both");
        NotchAppearance {
            idle_widget: mode,
            show_time,
            show_idle_options: mode != "none",
            show_seconds: show_time && self.idle_show_seconds,
            show_date: show_time && self.idle_show_date,
            hover_only: mode != "none" && self.idle_hover_only,
            widget_opacity: self.idle_opacity.clamp(0.0, 100.0) / 100.0,
            show_weather: matches!(mode, "weather" | "both"),
            valid_fill: fill.eq_ignore_ascii_case(self.notch_fill_color.trim()),
            valid_border: border.eq_ignore_ascii_case(self.notch_border_color.trim()),
            dark_ink: active != [r, g, b] && !self.notch_style.eq_ignore_ascii_case("liquidglass"),
            active_fill: format!("#{ar:02X}{ag:02X}{ab:02X}"),
            fill,
            border,
        }
    }

    pub(super) fn normalize_notch_appearance(&mut self) -> bool {
        let mode = idle_widget(&self.idle_widget);
        let fill = normalize_hex_color(self.notch_fill_color.trim(), DEFAULT_FILL);
        let border = normalize_hex_color(self.notch_border_color.trim(), DEFAULT_BORDER);
        let changed = mode != self.idle_widget
            || fill != self.notch_fill_color
            || border != self.notch_border_color;
        mode.clone_into(&mut self.idle_widget);
        self.notch_fill_color = fill;
        self.notch_border_color = border;
        changed
    }

    /// Returns a clean clone with `is_dirty = false`, matching `NotchSettings.Clone()`.
    #[must_use]
    pub fn clone_clean(&self) -> Self {
        let mut copy = self.clone();
        copy.is_dirty = false;
        copy.extension_data.remove("SpotifySpDc");
        copy
    }

    /// Enforces C# property-setter clamping and `OnDeserialized` extension-data stripping.
    pub fn apply_property_constraints(&mut self) {
        self.extension_data.remove("SpotifySpDc");
        self.normalize_notch_appearance();
        self.idle_opacity = clamp_double_fallback(self.idle_opacity, 0.0, 100.0, 100.0);
        self.interaction_sound_volume = clamp_double_fallback(
            self.interaction_sound_volume,
            0.0,
            1.0,
            Self::FALLBACK_SOUND_VOLUME,
        );
        self.width = self.width.clamp(1, 8192);
        self.dynamic_island_width = self.dynamic_island_width.clamp(1, 8192);
        self.dynamic_island_height = self.dynamic_island_height.clamp(1, 8192);
        self.height = self.height.clamp(1, 8192);
        self.corner_radius = self.corner_radius.clamp(0, 4096);
        self.clipboard_capture_delay = self.clipboard_capture_delay.clamp(100, 2000);
        // A missing or invalid duration must not cause immediate deletion.
        self.clipboard_retention_days = match self.clipboard_retention_days {
            ..=0 => DEFAULT_RETENTION_DAYS,
            days => days.min(90),
        };
        self.clamp_translation_bounds();
        self.ai_usage_bar_height = self.ai_usage_bar_height.clamp(3, 10);
        self.ai_usage_motion_intensity = self.ai_usage_motion_intensity.clamp(0, 100);
        self.ai_usage_codex_color =
            normalize_ai_usage_color(&self.ai_usage_codex_color, DEFAULT_CODEX_COLOR);
        self.ai_usage_claude_color =
            normalize_ai_usage_color(&self.ai_usage_claude_color, DEFAULT_CLAUDE_COLOR);
        if self.settings_version <= CURRENT_SETTINGS_VERSION {
            self.extension_data.clear();
        }
    }

    fn clamp_translation_bounds(&mut self) {
        self.translation_model_idle_minutes = self.translation_model_idle_minutes.clamp(0, 60);
        self.translation_cache_minutes = self.translation_cache_minutes.clamp(1, 240);
        self.translation_cache_entries = self.translation_cache_entries.clamp(0, 512);
        self.translation_gpu_layers = self.translation_gpu_layers.clamp(0, 128);
        self.translation_threads = self.translation_threads.clamp(0, 64);
        self.translation_batch_threads = self.translation_batch_threads.clamp(0, 64);
        self.translation_context_size = self.translation_context_size.clamp(2048, 8192);
        self.translation_batch_size = self.translation_batch_size.clamp(32, 512);
        self.translation_output_tokens = self.translation_output_tokens.clamp(128, 1024);
        self.translation_temperature_percent = self.translation_temperature_percent.clamp(0, 100);
        self.translation_top_p_percent = self.translation_top_p_percent.clamp(1, 100);
        self.translation_top_k = self.translation_top_k.clamp(1, 100);
        self.translation_timeout_seconds = self.translation_timeout_seconds.clamp(15, 600);
    }

    /// Parses plain JSON (no DPAPI decryption) and applies property constraints.
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` if `raw_json` is not valid `NotchSettings` JSON.
    pub fn from_plain_json_str(raw_json: &str) -> Result<Self, VnCoreError> {
        let mut settings: Self = serde_json::from_str(raw_json)
            .map_err(|_| VnCoreError::InvalidArg("invalid NotchSettings JSON"))?;
        settings.apply_property_constraints();
        Ok(settings)
    }

    /// Parses disk JSON, decrypting `"enc:..."` credentials via `protector` and rejecting plaintext secrets.
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` on malformed JSON or `VnCoreError::Unauthorized` on bad DPAPI fields.
    pub fn from_protected_json_str(
        raw_json: &str,
        protector: &dyn SecretProtector,
    ) -> Result<Self, VnCoreError> {
        let mut root: serde_json::Map<String, Value> = serde_json::from_str(raw_json)
            .map_err(|_| VnCoreError::InvalidArg("invalid NotchSettings JSON"))?;
        root.remove("SpotifySpDc");
        decrypt_secret_fields(&mut root, protector)?;
        let mut settings: Self = serde_json::from_value(Value::Object(root))
            .map_err(|_| VnCoreError::InvalidArg("invalid NotchSettings fields"))?;
        settings.apply_property_constraints();
        Ok(settings)
    }

    /// Serializes settings to JSON with the 6 credential fields encrypted via `protector`.
    ///
    /// # Errors
    /// Returns `VnCoreError::Unauthorized` or `VnCoreError::Failure` if protection/serialization fails.
    pub fn to_protected_json_string(
        &self,
        protector: &dyn SecretProtector,
        pretty: bool,
    ) -> Result<String, VnCoreError> {
        let mut val = serde_json::to_value(self)
            .map_err(|e| VnCoreError::Failure(format!("settings serialize failed: {e}")))?;
        if let Some(obj) = val.as_object_mut() {
            obj.remove("SpotifySpDc");
            encrypt_secret_fields(obj, protector)?;
        }
        let raw = if pretty {
            serde_json::to_string_pretty(&val)
        } else {
            serde_json::to_string(&val)
        }
        .map_err(|e| VnCoreError::Failure(format!("settings stringify failed: {e}")))?;
        Ok(escape_plus_in_json_strings(raw))
    }

    /// Compares two `NotchSettings` snapshots using C# `ValueEquals` semantics (`NaN != NaN` on top-level).
    #[must_use]
    pub fn value_equals(&self, other: &Self) -> bool {
        self.scalars_eq(other)
            && self.floats_and_positions_eq(other)
            && self.liquid_glass_eq(other)
            && self.strings_eq(other)
            && extension_data_equals(&self.extension_data, &other.extension_data)
    }

    fn scalars_eq(&self, o: &Self) -> bool {
        self.core_geom_scalars_eq(o)
            && self.clip_trans_scalars_eq(o)
            && self.behavior_notif_scalars_eq(o)
            && self.media_privacy_scalars_eq(o)
            && self.ai_usage_flags_eq(o)
    }

    fn core_geom_scalars_eq(&self, o: &Self) -> bool {
        self.settings_version == o.settings_version
            && self.invisible_mode == o.invisible_mode
            && self.enable_interaction_sounds == o.enable_interaction_sounds
            && self.reduce_motion == o.reduce_motion
            && self.width == o.width
            && self.dynamic_island_width == o.dynamic_island_width
            && self.dynamic_island_height == o.dynamic_island_height
            && self.height == o.height
            && self.corner_radius == o.corner_radius
            && self.brighten_dark_lyrics_background == o.brighten_dark_lyrics_background
            && self.enable_blur_effects == o.enable_blur_effects
            && self.show_media_art_background == o.show_media_art_background
            && self.animation_fps == o.animation_fps
            && self.auto_animation_fps == o.auto_animation_fps
            && self.allow_notch_dragging == o.allow_notch_dragging
            && self.monitor_index == o.monitor_index
            && self.hide_camera == o.hide_camera
    }

    fn clip_trans_scalars_eq(&self, o: &Self) -> bool {
        self.clipboard_auto_delete_sensitive == o.clipboard_auto_delete_sensitive
            && self.clipboard_encrypt_history_files == o.clipboard_encrypt_history_files
            && self.clipboard_retention_days == o.clipboard_retention_days
            && self.clipboard_capture_text == o.clipboard_capture_text
            && self.clipboard_capture_images == o.clipboard_capture_images
            && self.clipboard_capture_files == o.clipboard_capture_files
            && self.clipboard_capture_delay == o.clipboard_capture_delay
            && self.enable_live_translation == o.enable_live_translation
            && self.translation_ignore_fullscreen == o.translation_ignore_fullscreen
            && self.auto_live_translation == o.auto_live_translation
            && self.format_translation_text == o.format_translation_text
            && self.enable_translation_humanizer == o.enable_translation_humanizer
            && self.enable_currency_conversion == o.enable_currency_conversion
            && self.translation_model_idle_minutes == o.translation_model_idle_minutes
            && self.translation_cache_minutes == o.translation_cache_minutes
            && self.translation_cache_entries == o.translation_cache_entries
            && self.translation_gpu_layers == o.translation_gpu_layers
            && self.translation_threads == o.translation_threads
            && self.translation_batch_threads == o.translation_batch_threads
            && self.translation_context_size == o.translation_context_size
            && self.translation_batch_size == o.translation_batch_size
            && self.translation_output_tokens == o.translation_output_tokens
            && self.translation_temperature_percent == o.translation_temperature_percent
            && self.translation_top_p_percent == o.translation_top_p_percent
            && self.translation_top_k == o.translation_top_k
            && self.translation_timeout_seconds == o.translation_timeout_seconds
    }

    fn behavior_notif_scalars_eq(&self, o: &Self) -> bool {
        self.auto_start == o.auto_start
            && self.stay_behind_windows == o.stay_behind_windows
            && self.enable_hover_expand == o.enable_hover_expand
            && self.disable_mouse_leave_auto_close == o.disable_mouse_leave_auto_close
            && self.keep_media_pinned_on_track_change == o.keep_media_pinned_on_track_change
            && self.reopen_last_view_on_expand == o.reopen_last_view_on_expand
            && self.hover_expand_delay == o.hover_expand_delay
            && self.hover_collapse_delay == o.hover_collapse_delay
            && self.hover_zone_margin == o.hover_zone_margin
            && self.enable_shadow == o.enable_shadow
            && self.enable_notch_border == o.enable_notch_border
            && self.idle_show_seconds == o.idle_show_seconds
            && self.idle_show_date == o.idle_show_date
            && self.idle_hover_only == o.idle_hover_only
            && self.enable_dynamic_island_mode == o.enable_dynamic_island_mode
            && self.hide_on_exclusive_fullscreen == o.hide_on_exclusive_fullscreen
            && self.hide_on_windowed_fullscreen == o.hide_on_windowed_fullscreen
            && self.enable_debug_mode == o.enable_debug_mode
            && self.enable_idle_auto_hide == o.enable_idle_auto_hide
            && self.idle_auto_hide_delay == o.idle_auto_hide_delay
            && self.show_music_notifications == o.show_music_notifications
            && self.show_system_notifications == o.show_system_notifications
            && self.auto_dismiss_notifications == o.auto_dismiss_notifications
            && self.show_bluetooth_indicator == o.show_bluetooth_indicator
            && self.show_battery_indicator == o.show_battery_indicator
            && self.show_battery_percentage == o.show_battery_percentage
            && self.show_network_indicator == o.show_network_indicator
            && self.show_display_indicator == o.show_display_indicator
            && self.show_settings_button == o.show_settings_button
            && self.notification_duration == o.notification_duration
    }

    fn media_privacy_scalars_eq(&self, o: &Self) -> bool {
        self.enable_smart_crop == o.enable_smart_crop
            && self.enable_subject_blur == o.enable_subject_blur
            && self.enable_gesture_controls == o.enable_gesture_controls
            && self.enable_hello_greeting == o.enable_hello_greeting
            && self.enable_spotlight == o.enable_spotlight
            && self.spotlight_default_ai == o.spotlight_default_ai
            && self.spotlight_ai_words_per_second == o.spotlight_ai_words_per_second
            && self.enable_spotify_lyrics == o.enable_spotify_lyrics
            && self.enable_spotify_canvas == o.enable_spotify_canvas
            && self.spotify_canvas_consent_version == o.spotify_canvas_consent_version
            && self.enable_you_tube_subtitles == o.enable_you_tube_subtitles
            && self.ignore_you_tube_auto_subtitles == o.ignore_you_tube_auto_subtitles
            && self.enable_weather == o.enable_weather
            && self.enable_you_tube_api == o.enable_you_tube_api
            && self.privacy_scalars_eq(o)
    }

    fn privacy_scalars_eq(&self, o: &Self) -> bool {
        self.enable_ai_usage_monitoring == o.enable_ai_usage_monitoring
            && self.track_codex_usage == o.track_codex_usage
            && self.track_claude_usage == o.track_claude_usage
            && self.has_seen_cpp26_notice == o.has_seen_cpp26_notice
            && self.enable_local_only_mode == o.enable_local_only_mode
            && self.allow_online_ai == o.allow_online_ai
            && self.allow_online_subtitles == o.allow_online_subtitles
            && self.allow_online_canvas == o.allow_online_canvas
            && self.allow_online_weather == o.allow_online_weather
            && self.save_ai_chat_history == o.save_ai_chat_history
            && self.auto_check_updates == o.auto_check_updates
            && self.include_prerelease_updates == o.include_prerelease_updates
            && self.enable_online_artwork_lookup == o.enable_online_artwork_lookup
            && self.enable_online_lyrics == o.enable_online_lyrics
            && self.enable_browser_url_inspection == o.enable_browser_url_inspection
            && self.enable_privacy_indicators == o.enable_privacy_indicators
            && self.enable_diagnostic_logging == o.enable_diagnostic_logging
            && self.enable_spotlight_history == o.enable_spotlight_history
            && self.gpu_preference == o.gpu_preference
    }

    fn ai_usage_flags_eq(&self, o: &Self) -> bool {
        self.ai_usage_show_codex == o.ai_usage_show_codex
            && self.ai_usage_show_claude == o.ai_usage_show_claude
            && self.ai_usage_claude_first == o.ai_usage_claude_first
            && self.ai_usage_compact == o.ai_usage_compact
            && self.ai_usage_show_used_percent == o.ai_usage_show_used_percent
            && self.ai_usage_show_weekly == o.ai_usage_show_weekly
            && self.ai_usage_show_resets == o.ai_usage_show_resets
            && self.ai_usage_show_plan == o.ai_usage_show_plan
            && self.ai_usage_show_logos == o.ai_usage_show_logos
            && self.ai_usage_show_account == o.ai_usage_show_account
            && self.ai_usage_status_colors == o.ai_usage_status_colors
            && self.ai_usage_bar_height == o.ai_usage_bar_height
            && self.ai_usage_motion_intensity == o.ai_usage_motion_intensity
    }

    fn floats_and_positions_eq(&self, o: &Self) -> bool {
        top_f64_eq(self.interaction_sound_volume, o.interaction_sound_volume)
            && top_f64_eq(self.opacity, o.opacity)
            && top_f64_eq(self.idle_opacity, o.idle_opacity)
            && top_f64_eq(
                self.media_blur_brightness_boost,
                o.media_blur_brightness_boost,
            )
            && top_f64_eq(self.media_blur_dark_overlay, o.media_blur_dark_overlay)
            && top_f64_eq(self.animation_speed, o.animation_speed)
            && top_f64_eq(self.compact_expand_multiplier, o.compact_expand_multiplier)
            && top_f64_eq(self.medium_expand_multiplier, o.medium_expand_multiplier)
            && top_f64_eq(self.large_expand_multiplier, o.large_expand_multiplier)
            && top_f64_eq(self.spotify_canvas_brightness, o.spotify_canvas_brightness)
            && option_f64_eq(self.debug_window_x, o.debug_window_x)
            && option_f64_eq(self.debug_window_y, o.debug_window_y)
            && option_position_eq(
                self.custom_notch_position.as_ref(),
                o.custom_notch_position.as_ref(),
            )
    }

    fn strings_eq(&self, o: &Self) -> bool {
        self.core_trans_strings_eq(o) && self.nav_ai_strings_eq(o) && self.ai_media_strings_eq(o)
    }

    fn core_trans_strings_eq(&self, o: &Self) -> bool {
        str_bytes_eq(&self.last_run_version, &o.last_run_version)
            && str_bytes_eq(&self.accent_color, &o.accent_color)
            && str_bytes_eq(&self.idle_widget, &o.idle_widget)
            && str_bytes_eq(&self.notch_fill_color, &o.notch_fill_color)
            && str_bytes_eq(&self.notch_border_color, &o.notch_border_color)
            && str_bytes_eq(&self.monitor_device_id, &o.monitor_device_id)
            && str_bytes_eq(&self.clipboard_hotkey, &o.clipboard_hotkey)
            && str_bytes_eq(&self.microphone_hotkey, &o.microphone_hotkey)
            && str_bytes_eq(&self.collapse_hotkey, &o.collapse_hotkey)
            && str_bytes_eq(&self.expand_hotkey, &o.expand_hotkey)
            && str_bytes_eq(&self.translation_model_id, &o.translation_model_id)
            && str_bytes_eq(
                &self.translation_excluded_apps,
                &o.translation_excluded_apps,
            )
            && str_bytes_eq(
                &self.translation_source_language,
                &o.translation_source_language,
            )
            && str_bytes_eq(
                &self.translation_target_language,
                &o.translation_target_language,
            )
            && str_bytes_eq(
                &self.translation_target_currency,
                &o.translation_target_currency,
            )
            && str_bytes_eq(&self.camera_device_id, &o.camera_device_id)
            && str_bytes_eq(
                &self.visualizer_audio_device_id,
                &o.visualizer_audio_device_id,
            )
            && str_bytes_eq(&self.battery_device_id, &o.battery_device_id)
            && str_bytes_eq(&self.notch_style, &o.notch_style)
            && str_bytes_eq(&self.liquid_glass_preset, &o.liquid_glass_preset)
    }

    fn nav_ai_strings_eq(&self, o: &Self) -> bool {
        str_bytes_eq(&self.codex_usage_executable, &o.codex_usage_executable)
            && str_bytes_eq(&self.control_center_order, &o.control_center_order)
            && str_bytes_eq(&self.nav_tab_order, &o.nav_tab_order)
            && self.personalization_pending == o.personalization_pending
            && str_bytes_eq(&self.visible_nav_tabs, &o.visible_nav_tabs)
            && str_bytes_eq(&self.clock_page_style, &o.clock_page_style)
            && str_bytes_eq(&self.process_priority, &o.process_priority)
            && str_bytes_eq(&self.ai_usage_codex_color, &o.ai_usage_codex_color)
            && str_bytes_eq(&self.ai_usage_claude_color, &o.ai_usage_claude_color)
    }

    fn ai_media_strings_eq(&self, o: &Self) -> bool {
        str_bytes_eq(&self.spotlight_ai_provider, &o.spotlight_ai_provider)
            && opt_str_bytes_eq(
                self.spotlight_open_ai_api_key.as_ref(),
                o.spotlight_open_ai_api_key.as_ref(),
            )
            && str_bytes_eq(&self.spotlight_open_ai_model, &o.spotlight_open_ai_model)
            && opt_str_bytes_eq(
                self.spotlight_gemini_api_key.as_ref(),
                o.spotlight_gemini_api_key.as_ref(),
            )
            && str_bytes_eq(&self.spotlight_gemini_model, &o.spotlight_gemini_model)
            && opt_str_bytes_eq(
                self.spotlight_claude_api_key.as_ref(),
                o.spotlight_claude_api_key.as_ref(),
            )
            && str_bytes_eq(&self.spotlight_claude_model, &o.spotlight_claude_model)
            && opt_str_bytes_eq(
                self.spotlight_deep_seek_api_key.as_ref(),
                o.spotlight_deep_seek_api_key.as_ref(),
            )
            && str_bytes_eq(
                &self.spotlight_deep_seek_model,
                &o.spotlight_deep_seek_model,
            )
            && str_bytes_eq(&self.lyrics_provider_priority, &o.lyrics_provider_priority)
            && str_bytes_eq(&self.manual_city, &o.manual_city)
            && opt_str_bytes_eq(self.you_tube_api_key.as_ref(), o.you_tube_api_key.as_ref())
            && str_bytes_eq(&self.subtitle_priority, &o.subtitle_priority)
            && str_bytes_eq(&self.language, &o.language)
            && str_bytes_eq(&self.expanded_widget, &o.expanded_widget)
    }

    fn liquid_glass_eq(&self, o: &Self) -> bool {
        if !self.liquid_glass.value_equals(&o.liquid_glass) {
            return false;
        }
        match (&self.liquid_glass_custom, &o.liquid_glass_custom) {
            (None, None) => true,
            (Some(a), Some(b)) => a.value_equals(b),
            _ => false,
        }
    }
}

#[inline]
fn top_f64_eq(a: f64, b: f64) -> bool {
    approx_eq_f64(a, b, false)
}

#[inline]
fn str_bytes_eq(a: &str, b: &str) -> bool {
    a.as_bytes() == b.as_bytes()
}

#[inline]
fn opt_str_bytes_eq(a: Option<&String>, b: Option<&String>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x.as_bytes() == y.as_bytes(),
        _ => false,
    }
}

/// Compares two `f64` values within `0.0001` tolerance, respecting `allow_nan_equal`.
#[inline]
#[must_use]
pub fn approx_eq_f64(a: f64, b: f64, allow_nan_equal: bool) -> bool {
    if a.to_bits() == b.to_bits() {
        return allow_nan_equal || !a.is_nan();
    }
    if a.is_finite() && b.is_finite() {
        return (a - b).abs() <= DOUBLE_EQ_TOLERANCE;
    }
    if a.is_nan() && b.is_nan() {
        return allow_nan_equal;
    }
    if a.is_infinite() && b.is_infinite() {
        return a.is_sign_positive() == b.is_sign_positive();
    }
    false
}

#[inline]
fn option_f64_eq(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => approx_eq_f64(x, y, false),
        _ => false,
    }
}

#[inline]
fn option_position_eq(a: Option<&NotchPosition>, b: Option<&NotchPosition>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x.value_equals(y),
        _ => false,
    }
}

#[inline]
fn extension_data_equals(a: &BTreeMap<String, Value>, b: &BTreeMap<String, Value>) -> bool {
    if a.is_empty() && b.is_empty() {
        return true;
    }
    if a.len() != b.len() {
        return false;
    }
    a.iter().all(|(k, v)| b.get(k) == Some(v))
}

/// Clamps `value` to `[min, max]`, returning `fallback` when non-finite.
#[must_use]
pub fn clamp_double_fallback(value: f64, min: f64, max: f64, fallback: f64) -> f64 {
    if value.is_finite() && min.is_finite() && max.is_finite() && min <= max {
        value.clamp(min, max)
    } else {
        fallback
    }
}

/// Normalizes `#RRGGBB` AI usage hex colors to uppercase, falling back on invalid inputs.
#[must_use]
pub fn normalize_ai_usage_color(value: &str, fallback: &str) -> String {
    normalize_hex_color(value, fallback)
}

fn normalize_hex_color(value: &str, fallback: &str) -> String {
    let bytes = value.as_bytes();
    if bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(u8::is_ascii_hexdigit) {
        value.to_ascii_uppercase()
    } else {
        fallback.to_owned()
    }
}

fn decrypt_secret_fields(
    root: &mut serde_json::Map<String, Value>,
    protector: &dyn SecretProtector,
) -> Result<(), VnCoreError> {
    for key in SECRET_FIELD_KEYS {
        let Some(val) = root.get_mut(key) else {
            continue;
        };
        if let Value::String(stored) = val {
            *stored = unprotect_string(stored, protector)?;
        }
    }
    Ok(())
}

fn encrypt_secret_fields(
    root: &mut serde_json::Map<String, Value>,
    protector: &dyn SecretProtector,
) -> Result<(), VnCoreError> {
    for key in SECRET_FIELD_KEYS {
        let Some(Value::String(plain)) = root.get_mut(key) else {
            continue;
        };
        *plain = protect_string(plain, protector)?;
    }
    Ok(())
}

fn escape_plus_in_json_strings(json: String) -> String {
    if !json.contains('+') {
        return json;
    }
    let mut out = String::with_capacity(json.len() + 16);
    let mut in_string = false;
    let mut escaped = false;
    for ch in json.chars() {
        if in_string {
            if escaped {
                escaped = false;
                out.push(ch);
            } else if ch == '\\' {
                escaped = true;
                out.push(ch);
            } else if ch == '"' {
                in_string = false;
                out.push(ch);
            } else if ch == '+' {
                out.push_str("\\u002B");
            } else {
                out.push(ch);
            }
        } else {
            if ch == '"' {
                in_string = true;
            }
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestProtector;

    impl SecretProtector for TestProtector {
        fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            Ok(plaintext.iter().map(|b| b ^ 0x5A).collect())
        }

        fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            Ok(ciphertext.iter().map(|b| b ^ 0x5A).collect())
        }
    }

    #[test]
    fn clipboard_retention_defaults_and_bounds() {
        let mut settings = NotchSettings::from_plain_json_str("{}").unwrap();
        assert_eq!(settings.clipboard_retention_days, 30);
        assert!(!settings.clipboard_encrypt_history_files);
        for (input, expected) in [(-1, 30), (0, 30), (1, 1), (14, 14), (999, 90)] {
            settings.clipboard_retention_days = input;
            settings.apply_property_constraints();
            assert_eq!(settings.clipboard_retention_days, expected);
        }
    }

    #[test]
    fn idle_widget_modes_survive_preview() {
        let original = NotchSettings::from_plain_json_str("{}").unwrap();
        assert_eq!(original.idle_widget, "none");
        assert_eq!(original.notch_fill_color, "#000000");
        assert!(!original.enable_notch_border);

        for (mode, clock, weather) in [
            ("none", false, false),
            ("time", true, false),
            ("weather", false, true),
            ("both", true, true),
        ] {
            let mut settings = original.clone();
            mode.clone_into(&mut settings.idle_widget);
            let view = settings.notch_appearance();
            assert_eq!((view.show_time, view.show_weather), (clock, weather));
            assert_eq!(settings.value_equals(&original), mode == "none");
        }
    }

    #[test]
    fn idle_options_survive_reload_and_follow_the_selected_mode() {
        let mut settings = NotchSettings {
            idle_show_seconds: true,
            idle_show_date: true,
            idle_hover_only: true,
            idle_opacity: 65.0,
            ..NotchSettings::default()
        };
        assert!(!settings.notch_appearance().show_idle_options);
        assert!(!settings.notch_appearance().show_seconds);
        settings.idle_widget = "weather".to_owned();
        assert!(settings.notch_appearance().show_idle_options);
        assert!(!settings.notch_appearance().show_date);
        settings.idle_widget = "both".to_owned();
        let json = serde_json::to_string(&settings).unwrap();
        let restored = NotchSettings::from_plain_json_str(&json).unwrap();
        let view = restored.notch_appearance();
        assert!(view.show_seconds && view.show_date && view.hover_only);
        assert!((view.widget_opacity - 0.65).abs() < f64::EPSILON);
        settings.idle_opacity = 140.0;
        settings.apply_property_constraints();
        assert!((settings.idle_opacity - 100.0).abs() < f64::EPSILON);
    }

    #[test]
    fn idle_opacity_constraints_handle_lower_bound_and_nonfinite_inputs() {
        for (value, expected) in [
            (-1.0, 0.0),
            (0.0, 0.0),
            (65.5, 65.5),
            (100.0, 100.0),
            (f64::NAN, 100.0),
            (f64::INFINITY, 100.0),
            (f64::NEG_INFINITY, 100.0),
        ] {
            let mut settings = NotchSettings {
                idle_opacity: value,
                ..NotchSettings::default()
            };
            settings.apply_property_constraints();
            assert!((settings.idle_opacity - expected).abs() < f64::EPSILON);
        }
    }

    #[test]
    fn notch_colors_survive_edit_and_reload() {
        let original = NotchSettings::default();
        let mut edited = original.clone();
        edited.enable_notch_border = true;
        assert!(!edited.value_equals(&original));
        let mut colored = edited.clone();
        "#abcdef".clone_into(&mut colored.notch_border_color);
        assert!(!colored.value_equals(&edited));
        let mut filled = colored.clone();
        "#f0f0f0".clone_into(&mut filled.notch_fill_color);
        assert!(!filled.value_equals(&colored));
        let json = serde_json::to_string(&filled).unwrap();
        let restored = NotchSettings::from_plain_json_str(&json).unwrap();
        assert_eq!(restored.notch_border_color, "#ABCDEF");
        assert_eq!(restored.notch_fill_color, "#F0F0F0");
        assert!(restored.enable_notch_border);
        let view = restored.notch_appearance();
        assert!(view.dark_ink);
        assert_ne!(view.active_fill, view.fill);
        assert_eq!(&view.active_fill[1..3], &view.active_fill[3..5]);
        assert_eq!(&view.active_fill[3..5], &view.active_fill[5..7]);
        assert!(!original.notch_appearance().dark_ink);
    }

    #[test]
    fn idle_appearance_rejects_invalid_colors_and_keeps_glass_ink_light() {
        let mut settings = NotchSettings {
            idle_widget: "unsupported".to_owned(),
            notch_fill_color: "#12345".to_owned(),
            notch_border_color: "#12345G".to_owned(),
            ..NotchSettings::default()
        };
        let preview = settings.notch_appearance();
        assert!(!preview.valid_fill && !preview.valid_border);
        settings.apply_property_constraints();
        assert!(settings.value_equals(&NotchSettings::default()));

        "#FFFFFF".clone_into(&mut settings.notch_fill_color);
        "liquidglass".clone_into(&mut settings.notch_style);
        assert!(!settings.notch_appearance().dark_ink);
    }

    #[test]
    fn clamping_and_ai_color_normalization_match_baseline() {
        let mut s = make_out_of_range_settings();
        s.apply_property_constraints();
        assert_clamped_translation_and_geometry(&s);

        s.interaction_sound_volume = f64::NAN;
        s.apply_property_constraints();
        assert!((s.interaction_sound_volume - 0.55).abs() < f64::EPSILON);
    }

    fn make_out_of_range_settings() -> NotchSettings {
        NotchSettings {
            interaction_sound_volume: -5.0,
            width: 0,
            height: 99_999,
            dynamic_island_width: -10,
            dynamic_island_height: 10_000,
            corner_radius: -1,
            clipboard_capture_delay: 50,
            translation_model_idle_minutes: 99,
            translation_cache_minutes: 0,
            translation_cache_entries: 9999,
            translation_gpu_layers: 999,
            translation_threads: -1,
            translation_batch_threads: 999,
            translation_context_size: 100,
            translation_batch_size: 9999,
            translation_output_tokens: 10,
            translation_temperature_percent: 150,
            translation_top_p_percent: 0,
            translation_top_k: 500,
            translation_timeout_seconds: 1,
            ai_usage_bar_height: 1,
            ai_usage_motion_intensity: 200,
            ai_usage_codex_color: "#12abef".to_owned(),
            ai_usage_claude_color: "not-a-color".to_owned(),
            ..NotchSettings::default()
        }
    }

    fn assert_clamped_translation_and_geometry(s: &NotchSettings) {
        assert!((s.interaction_sound_volume - 0.0).abs() < f64::EPSILON);
        assert_eq!(s.width, 1);
        assert_eq!(s.height, 8192);
        assert_eq!(s.dynamic_island_width, 1);
        assert_eq!(s.dynamic_island_height, 8192);
        assert_eq!(s.corner_radius, 0);
        assert_eq!(s.clipboard_capture_delay, 100);
        assert_eq!(s.translation_model_idle_minutes, 60);
        assert_eq!(s.translation_cache_minutes, 1);
        assert_eq!(s.translation_cache_entries, 512);
        assert_eq!(s.translation_gpu_layers, 128);
        assert_eq!(s.translation_threads, 0);
        assert_eq!(s.translation_batch_threads, 64);
        assert_eq!(s.translation_context_size, 2048);
        assert_eq!(s.translation_batch_size, 512);
        assert_eq!(s.translation_output_tokens, 128);
        assert_eq!(s.translation_temperature_percent, 100);
        assert_eq!(s.translation_top_p_percent, 1);
        assert_eq!(s.translation_top_k, 100);
        assert_eq!(s.translation_timeout_seconds, 15);
        assert_eq!(s.ai_usage_bar_height, 3);
        assert_eq!(s.ai_usage_motion_intensity, 100);
        assert_eq!(s.ai_usage_codex_color, "#12ABEF");
        assert_eq!(s.ai_usage_claude_color, DEFAULT_CLAUDE_COLOR);
    }

    #[test]
    fn value_equals_preserves_nan_divergence_and_tolerance() {
        let mut a = NotchSettings {
            settings_version: 99,
            is_dirty: true,
            opacity: 0.85,
            debug_window_x: Some(120.0),
            liquid_glass_custom: Some(LiquidGlassConfig {
                blur_amount: 0.45,
                target_fps: 120,
                ..LiquidGlassConfig::default()
            }),
            ..NotchSettings::default()
        };
        a.extension_data
            .insert("FutureKey".to_owned(), serde_json::json!({ "nested": 42 }));
        let mut b = a.clone_clean();
        assert!(!b.is_dirty);
        assert!(a.value_equals(&b));
        b.opacity = 0.85005;
        assert!(a.value_equals(&b));
        b.opacity = 0.8505;
        assert!(!a.value_equals(&b));
    }

    #[test]
    fn value_equals_handles_non_finite_top_level_vs_liquid_glass() {
        let nan_a = NotchSettings {
            debug_window_x: Some(f64::NAN),
            ..NotchSettings::default()
        };
        let nan_b = NotchSettings {
            debug_window_x: Some(f64::NAN),
            ..NotchSettings::default()
        };
        assert!(!nan_a.value_equals(&nan_b));
        let glass_a = LiquidGlassConfig {
            blur_amount: f64::NAN,
            refraction: f64::INFINITY,
            ..LiquidGlassConfig::default()
        };
        let glass_b = LiquidGlassConfig {
            blur_amount: f64::NAN,
            refraction: f64::INFINITY,
            ..LiquidGlassConfig::default()
        };
        assert!(glass_a.value_equals(&glass_b));
        let glass_neg_inf = LiquidGlassConfig {
            refraction: f64::NEG_INFINITY,
            ..LiquidGlassConfig::default()
        };
        assert!(!glass_a.value_equals(&glass_neg_inf));
    }

    #[test]
    fn protected_json_encrypts_and_rejects_plaintext_or_bad_cipher() {
        let p = TestProtector;
        let orig = NotchSettings {
            settings_version: CURRENT_SETTINGS_VERSION,
            you_tube_api_key: Some("yt-key".to_owned()),
            spotlight_open_ai_api_key: Some("sk-openai".to_owned()),
            ..NotchSettings::default()
        };
        let json = orig.to_protected_json_string(&p, true).unwrap();
        assert!(json.contains("\"YouTubeApiKey\": \"enc:"));
        let decoded = NotchSettings::from_protected_json_str(&json, &p).unwrap();
        assert_eq!(decoded.you_tube_api_key.as_deref(), Some("yt-key"));
        assert!(
            NotchSettings::from_protected_json_str(r#"{"YouTubeApiKey":"plaintext"}"#, &p).is_err()
        );
        assert!(
            NotchSettings::from_protected_json_str(r#"{"YouTubeApiKey":"enc:bad!!!"}"#, &p)
                .is_err()
        );
        let empty = NotchSettings::from_protected_json_str(
            r#"{"YouTubeApiKey":null,"SpotifySpDc":""}"#,
            &p,
        )
        .unwrap();
        assert_eq!(empty.you_tube_api_key, None);
        assert!(!empty.extension_data.contains_key("SpotifySpDc"));
    }

    #[test]
    fn control_center_flags_use_expected_defaults_and_roundtrip_independently() {
        let defaults = NotchSettings::from_plain_json_str("{}").unwrap();
        assert!(defaults.show_bluetooth_indicator);
        assert!(defaults.show_battery_indicator);
        assert!(defaults.show_network_indicator);
        assert!(defaults.show_display_indicator);
        assert!(defaults.show_settings_button);
        assert!(!defaults.show_battery_percentage);
        for (field, enabled) in [
            ("ShowBluetoothIndicator", false),
            ("ShowBatteryIndicator", false),
            ("ShowNetworkIndicator", false),
            ("ShowDisplayIndicator", false),
            ("ShowSettingsButton", false),
            ("ShowBatteryPercentage", true),
        ] {
            let changed =
                NotchSettings::from_plain_json_str(&format!(r#"{{"{field}":{enabled}}}"#)).unwrap();
            assert!(!defaults.value_equals(&changed), "{field}");
            if field == "ShowBatteryIndicator" {
                assert!(changed.show_bluetooth_indicator);
            }
            let json = serde_json::to_string(&changed).unwrap();
            let value: serde_json::Value = serde_json::from_str(&json).unwrap();
            assert_eq!(value[field], enabled, "{field}");
            let restored = NotchSettings::from_plain_json_str(&json).unwrap();
            assert!(changed.value_equals(&restored), "{field}");
        }
    }

    #[test]
    fn control_center_order_normalizes_and_roundtrips() {
        let defaults = NotchSettings::default();
        assert_eq!(
            defaults.control_center_order,
            "bluetooth,battery,network,display,settings"
        );
        let mut changed = NotchSettings::from_plain_json_str(
            r#"{"ControlCenterOrder":" Display,unknown,DISPLAY,battery ","ShowBatteryPercentage":false}"#,
        ).unwrap();
        super::super::normalize::normalize_settings(&mut changed);
        assert_eq!(
            changed.control_center_order,
            "display,bluetooth,battery,network,settings"
        );
        assert!(!changed.show_battery_percentage);
        assert!(!defaults.value_equals(&changed));
        let round =
            NotchSettings::from_plain_json_str(&serde_json::to_string(&changed).unwrap()).unwrap();
        assert!(changed.value_equals(&round));
        let mut order_only = defaults.clone();
        order_only.control_center_order = "settings,display,network,battery".to_owned();
        assert!(!defaults.value_equals(&order_only));
    }

    #[test]
    fn control_center_legacy_order_and_independent_bluetooth_slot_roundtrip() {
        for (value, expected) in [
            (
                "settings,display,network,battery",
                "settings,display,network,bluetooth,battery",
            ),
            (
                "battery,network,bluetooth,display,settings",
                "battery,network,bluetooth,display,settings",
            ),
        ] {
            let mut settings = NotchSettings {
                control_center_order: value.to_owned(),
                ..NotchSettings::default()
            };
            super::super::normalize::normalize_settings(&mut settings);
            assert_eq!(settings.control_center_order, expected);
            let mut restored =
                NotchSettings::from_plain_json_str(&serde_json::to_string(&settings).unwrap())
                    .unwrap();
            super::super::normalize::normalize_settings(&mut restored);
            assert_eq!(restored.control_center_order, expected);
        }
    }

    #[test]
    fn advanced_glass_preserves_explicit_zero_and_normalizes_saved_values() {
        let mut settings = NotchSettings::default();
        let advanced = &mut settings.liquid_glass.advanced;
        advanced.dim = Some(0);
        advanced.dark_face = Some(false);
        advanced.tint_red = Some(300);
        advanced.light_angle = Some(-230);
        settings.liquid_glass_custom = Some(settings.liquid_glass.clone());
        let json = serde_json::to_string(&settings).unwrap();
        let mut saved = NotchSettings::from_plain_json_str(&json).unwrap();
        super::super::normalize::normalize_settings(&mut saved);
        let advanced = &saved.liquid_glass.advanced;
        assert_eq!(advanced.dim, Some(0));
        assert_eq!(advanced.dark_face, Some(false));
        assert_eq!(advanced.tint_red, Some(255));
        assert_eq!(advanced.light_angle, Some(-180));
        assert_eq!(advanced.hairline, None);
        assert_eq!(&saved.liquid_glass_custom.unwrap().advanced, advanced);
    }

    #[test]
    fn new_glass_is_quiet_and_saved_optics_take_precedence() {
        let defaults = NotchSettings::default().liquid_glass;
        assert!(defaults.touch_light.abs() < f64::EPSILON);
        assert!((defaults.chromatic_aberration - 0.20).abs() < f64::EPSILON);
        assert!((defaults.distortion - 0.08).abs() < f64::EPSILON);
        let saved = NotchSettings::from_plain_json_str(
            r#"{"LiquidGlass":{"TouchLight":0.9,"EdgeBend":1.65,"Distortion":0.32},
                "LiquidGlassCustom":{"TouchLight":0.75}}"#,
        )
        .unwrap();
        assert!((saved.liquid_glass.touch_light - 0.9).abs() < f64::EPSILON);
        assert!((saved.liquid_glass.edge_bend - 1.65).abs() < f64::EPSILON);
        assert!((saved.liquid_glass.distortion - 0.32).abs() < f64::EPSILON);
        assert!((saved.liquid_glass_custom.unwrap().touch_light - 0.75).abs() < f64::EPSILON);
    }

    #[test]
    fn existing_settings_leave_new_shortcuts_unassigned_and_track_each_change() {
        let saved = NotchSettings::from_plain_json_str(
            r#"{"ClipboardHotkey":"Alt+F9","MicrophoneHotkey":null}"#,
        )
        .unwrap();
        assert_eq!(saved.clipboard_hotkey, "Alt+F9");
        assert!(saved.microphone_hotkey.is_empty());
        assert!(saved.collapse_hotkey.is_empty());
        assert!(saved.expand_hotkey.is_empty());
        let mut draft = saved.clone_clean();
        draft.microphone_hotkey = "Ctrl+Alt+M".into();
        assert!(!saved.value_equals(&draft));
        draft.microphone_hotkey.clear();
        draft.collapse_hotkey = "Ctrl+Alt+Up".into();
        assert!(!saved.value_equals(&draft));
        draft.collapse_hotkey.clear();
        draft.expand_hotkey = "Ctrl+Alt+Down".into();
        assert!(!saved.value_equals(&draft));
    }

    #[test]
    fn explicit_null_liquid_glass_and_strings_deserialize_to_defaults() {
        let json = r#"{
            "SettingsVersion": 14,
            "AnimationSpeed": -3.0,
            "HoverExpandDelay": 9999,
            "LiquidGlass": null,
            "ManualCity": null,
            "Language": null
        }"#;
        let parsed = NotchSettings::from_plain_json_str(json).unwrap();
        assert_eq!(parsed.liquid_glass, LiquidGlassConfig::default());
        assert_eq!(parsed.manual_city, "");
        assert!(NotchSettings::from_plain_json_str(r#"{"Width":null}"#).is_err());
    }

    #[test]
    fn protected_json_escapes_plus_in_base64_as_u002b_and_roundtrips() {
        struct FixedPlusProtector;
        impl SecretProtector for FixedPlusProtector {
            fn protect(&self, _plaintext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
                // Bytes 0xFB, 0xEF, 0xBE encode to "++++" in standard Base64.
                Ok(vec![0xFB, 0xEF, 0xBE])
            }

            fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
                assert_eq!(ciphertext, &[0xFB, 0xEF, 0xBE]);
                Ok(b"decoded-secret".to_vec())
            }
        }

        let s = NotchSettings {
            settings_version: CURRENT_SETTINGS_VERSION,
            you_tube_api_key: Some("ignored".to_owned()),
            ..NotchSettings::default()
        };
        let raw = s
            .to_protected_json_string(&FixedPlusProtector, true)
            .unwrap();
        assert!(
            raw.contains(r#""enc:\u002B\u002B\u002B\u002B""#),
            "raw={raw}"
        );
        let round = NotchSettings::from_protected_json_str(&raw, &FixedPlusProtector).unwrap();
        assert_eq!(round.you_tube_api_key.as_deref(), Some("decoded-secret"));
    }
}
