//! Settings validation, normalization, and policies for live previews and saved changes.
use super::model::{LiquidGlassConfig, NotchSettings};

/// Minimum animation frame rate in frames per second.
pub const MIN_ANIMATION_FPS: i32 = 30;
/// Maximum animation frame rate in frames per second.
pub const MAX_ANIMATION_FPS: i32 = 550;
/// Canonical name for normal process priority.
pub const PRIORITY_NORMAL: &str = "Normal";
/// Canonical name for high process priority.
pub const PRIORITY_HIGH: &str = "High";
/// Version of the Spotify Canvas notice that users must accept to enable online playback.
pub const SPOTIFY_CANVAS_CONSENT_VERSION: i32 = 1;

/// Rounds to the nearest integer with ties to even, saturating at the `i32` bounds. Non-finite inputs return zero.
#[must_use]
pub fn round_to_even(value: f64) -> i32 {
    if !value.is_finite() {
        return 0;
    }
    let rounded = value.round_ties_even();
    if rounded >= f64::from(i32::MAX) {
        i32::MAX
    } else if rounded <= f64::from(i32::MIN) {
        i32::MIN
    } else {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Bounds checked against i32::MIN..=i32::MAX after round_ties_even"
        )]
        let out = rounded as i32;
        out
    }
}

/// Computes the version 3 island width by scaling the notch width by 1.12 and rounding to the nearest ten.
#[must_use]
pub fn compute_dynamic_island_width_v3(width: i32) -> i32 {
    round_to_even(f64::from(width) * 1.12 / 10.0) * 10
}

fn clamp_i32(field: &mut i32, min_val: i32, max_val: i32, changed: &mut bool) {
    let clamped = (*field).clamp(min_val, max_val);
    if clamped != *field {
        *field = clamped;
        *changed = true;
    }
}

fn clamp_f64(field: &mut f64, bounds: (f64, f64, f64), changed: &mut bool) {
    let (min_val, max_val, fallback) = bounds;
    if !field.is_finite() {
        *field = fallback;
        *changed = true;
        return;
    }
    let clamped = (*field).clamp(min_val, max_val);
    if (clamped - *field).abs() > f64::MIN_POSITIVE * f64::EPSILON {
        *field = clamped;
        *changed = true;
    }
}

/// Bounds the glass optics and refraction settings and reports whether any value changed.
pub fn normalize_liquid_glass(g: &mut LiquidGlassConfig) -> bool {
    let mut changed = false;
    normalize_glass_optics(g, &mut changed);
    normalize_glass_refraction(g, &mut changed);
    normalize_advanced_glass(g, &mut changed);
    changed
}

fn normalize_advanced_glass(g: &mut LiquidGlassConfig, changed: &mut bool) {
    let advanced = &mut g.advanced;
    if let Some(value) = &mut advanced.light_angle {
        clamp_i32(value, -180, 180, changed);
    }
    if let Some(value) = &mut advanced.light_travel {
        clamp_i32(value, 0, 180, changed);
    }
    if let Some(value) = &mut advanced.shadow_offset {
        clamp_i32(value, -40, 40, changed);
    }
    for value in [
        &mut advanced.tint_red,
        &mut advanced.tint_green,
        &mut advanced.tint_blue,
    ]
    .into_iter()
    .flatten()
    {
        clamp_i32(value, 0, 255, changed);
    }
    for value in [
        &mut advanced.dim,
        &mut advanced.rim_shade,
        &mut advanced.hairline,
        &mut advanced.outer_edge,
        &mut advanced.light_power,
        &mut advanced.tint_strength,
        &mut advanced.light_lift,
        &mut advanced.light_luminance,
        &mut advanced.light_luminance_mix,
        &mut advanced.light_lighten,
        &mut advanced.light_darken_to,
        &mut advanced.light_darken,
        &mut advanced.dark_lift,
        &mut advanced.dark_luminance,
        &mut advanced.dark_luminance_mix,
        &mut advanced.dark_lighten,
        &mut advanced.dark_darken_to,
        &mut advanced.dark_darken,
    ]
    .into_iter()
    .flatten()
    {
        clamp_i32(value, 0, 100, changed);
    }
}

fn normalize_glass_optics(g: &mut LiquidGlassConfig, changed: &mut bool) {
    clamp_f64(&mut g.blur_amount, (0.0, 1.0, 0.15), changed);
    clamp_f64(&mut g.glass_tint, (0.0, 1.0, 0.5), changed);
    clamp_f64(&mut g.refraction, (0.0, 1.5, 1.0), changed);
    clamp_f64(&mut g.edge_bend, (0.0, 10.0, 1.50), changed);
    clamp_f64(&mut g.chromatic_aberration, (0.0, 1.0, 0.12), changed);
    clamp_f64(&mut g.edge_highlight, (0.0, 1.0, 0.36), changed);
    clamp_f64(&mut g.touch_light, (0.0, 3.0, 0.0), changed);
    clamp_f64(&mut g.specular, (0.0, 1.0, 0.0), changed);
    clamp_f64(&mut g.fresnel, (0.0, 1.0, 0.0), changed);
    clamp_f64(&mut g.distortion, (0.0, 1.0, 0.0), changed);
    clamp_i32(&mut g.corner_radius, 0, 50, changed);
    clamp_f64(&mut g.z_radius, (0.05, 0.60, 0.26), changed);
    clamp_f64(&mut g.opacity, (0.0, 1.0, 1.0), changed);
    clamp_f64(&mut g.saturation, (-1.0, 1.0, 0.05), changed);
    clamp_f64(&mut g.brightness, (-0.5, 0.5, 0.0), changed);
    clamp_f64(&mut g.shadow_opacity, (0.0, 1.0, 0.35), changed);
    clamp_i32(&mut g.shadow_spread, 0, 40, changed);
    clamp_i32(&mut g.bevel_mode, 0, 1, changed);
    clamp_i32(&mut g.target_fps, 0, 240, changed);
    clamp_i32(&mut g.variant, 0, 1, changed);
}

fn normalize_glass_refraction(g: &mut LiquidGlassConfig, changed: &mut bool) {
    clamp_f64(&mut g.power_factor, (0.5, 10.0, 3.0), changed);
    clamp_f64(&mut g.refraction_a, (0.0, 20.0, 0.7), changed);
    clamp_f64(&mut g.refraction_b, (0.0, 20.0, 2.3), changed);
    clamp_f64(&mut g.refraction_c, (0.0, 20.0, 5.2), changed);
    clamp_f64(&mut g.refraction_d, (0.0, 20.0, 6.9), changed);
    clamp_f64(&mut g.f_power, (0.1, 10.0, 1.0), changed);
    clamp_f64(&mut g.noise, (0.0, 1.0, 0.0), changed);
    clamp_f64(&mut g.glow_weight, (-2.0, 2.0, 0.692), changed);
    clamp_f64(&mut g.glow_bias, (-2.0, 2.0, -0.040), changed);
    clamp_f64(&mut g.glow_edge0, (-2.0, 2.0, 0.441), changed);
    clamp_f64(&mut g.glow_edge1, (-2.0, 2.0, -0.474), changed);
}

/// Normalizes settings in place and returns whether any field changed.
pub fn normalize_settings(settings: &mut NotchSettings) -> bool {
    let mut changed = false;
    sanitize_debug_window_coords(settings, &mut changed);
    normalize_core_ranges(settings, &mut changed);
    normalize_extended_ranges(settings, &mut changed);
    if normalize_liquid_glass(&mut settings.liquid_glass) {
        changed = true;
    }
    if let Some(custom) = &mut settings.liquid_glass_custom
        && normalize_liquid_glass(custom)
    {
        changed = true;
    }
    normalize_text_policies(settings, &mut changed);
    changed
}

fn sanitize_debug_window_coords(settings: &mut NotchSettings, changed: &mut bool) {
    if settings.debug_window_x.is_some_and(|v| !v.is_finite()) {
        settings.debug_window_x = None;
        *changed = true;
    }
    if settings.debug_window_y.is_some_and(|v| !v.is_finite()) {
        settings.debug_window_y = None;
        *changed = true;
    }
}

fn normalize_core_ranges(s: &mut NotchSettings, changed: &mut bool) {
    clamp_i32(&mut s.width, 100, 4000, changed);
    clamp_i32(&mut s.height, 20, 200, changed);
    clamp_i32(&mut s.corner_radius, 0, 50, changed);
    if s.dynamic_island_width < 100 || s.dynamic_island_width > 4000 {
        s.dynamic_island_width = compute_dynamic_island_width_v3(s.width).clamp(100, 4000);
        *changed = true;
    }
    if s.dynamic_island_height < 24 || s.dynamic_island_height > 300 {
        s.dynamic_island_height = 40;
        *changed = true;
    }
    clamp_i32(&mut s.notification_duration, 1000, 30000, changed);
    clamp_i32(
        &mut s.animation_fps,
        MIN_ANIMATION_FPS,
        MAX_ANIMATION_FPS,
        changed,
    );
    clamp_f64(&mut s.spotify_canvas_brightness, (0.2, 1.0, 0.6), changed);
    clamp_f64(&mut s.opacity, (0.1, 1.0, 0.95), changed);
}

fn normalize_extended_ranges(s: &mut NotchSettings, changed: &mut bool) {
    clamp_f64(&mut s.animation_speed, (0.5, 2.0, 2.0), changed);
    clamp_i32(&mut s.hover_expand_delay, 0, 500, changed);
    clamp_i32(&mut s.hover_collapse_delay, 100, 2000, changed);
    clamp_i32(&mut s.hover_zone_margin, 10, 100, changed);
    clamp_i32(&mut s.idle_auto_hide_delay, 1, 60000, changed);
    clamp_f64(&mut s.idle_opacity, (0.0, 100.0, 100.0), changed);
    clamp_f64(&mut s.media_blur_brightness_boost, (0.0, 2.0, 2.0), changed);
    clamp_f64(&mut s.media_blur_dark_overlay, (0.0, 1.0, 0.0), changed);
    clamp_f64(&mut s.compact_expand_multiplier, (1.0, 1.6, 1.2), changed);
    clamp_f64(&mut s.medium_expand_multiplier, (1.4, 2.6, 1.8), changed);
    clamp_f64(&mut s.large_expand_multiplier, (2.0, 4.0, 2.5), changed);
    clamp_i32(&mut s.spotlight_ai_words_per_second, 2, 30, changed);
    clamp_i32(&mut s.gpu_preference, 0, 2, changed);
}

fn normalize_text_policies(s: &mut NotchSettings, changed: &mut bool) {
    *changed |= s.normalize_notch_appearance();
    let control_center_order = normalize_control_center_order(&s.control_center_order);
    if s.control_center_order != control_center_order {
        s.control_center_order = control_center_order;
        *changed = true;
    }
    let norm_priority = normalize_process_priority(&s.process_priority);
    if s.process_priority != norm_priority {
        norm_priority.clone_into(&mut s.process_priority);
        *changed = true;
    }
    if !is_language_valid(&s.language) {
        "en".clone_into(&mut s.language);
        *changed = true;
    }
    let clean_city = clean_manual_city(&s.manual_city);
    if s.manual_city != clean_city {
        s.manual_city = clean_city;
        *changed = true;
    }
}

fn normalize_control_center_order(value: &str) -> String {
    let defaults = ["bluetooth", "battery", "network", "display", "settings"];
    let mut order = Vec::with_capacity(defaults.len());
    for token in value.split(',') {
        let token = token.trim().to_ascii_lowercase();
        if defaults.contains(&token.as_str()) && !order.contains(&token) {
            order.push(token);
        }
    }
    if !order.iter().any(|item| item == "bluetooth")
        && let Some(index) = order.iter().position(|item| item == "battery")
    {
        order.insert(index, "bluetooth".to_owned());
    }
    for token in defaults {
        if !order.iter().any(|item| item == token) {
            order.push(token.to_owned());
        }
    }
    order.join(",")
}

/// Checks that a language code is nonblank, fits in ten UTF-16 units, and excludes NUL, line breaks, and path separators.
#[must_use]
pub fn is_language_valid(lang: &str) -> bool {
    let utf16_len: usize = lang.chars().map(char::len_utf16).sum();
    if utf16_len == 0 || utf16_len > 10 {
        return false;
    }
    let mut has_non_ws = false;
    for ch in lang.chars() {
        if matches!(ch, '\0' | '\r' | '\n' | '/' | '\\') {
            return false;
        }
        if !is_unicode_whitespace(ch) {
            has_non_ws = true;
        }
    }
    has_non_ws
}

/// Removes control characters, limits the city to 100 UTF-16 units, then trims whitespace.
#[must_use]
pub fn clean_manual_city(city: &str) -> String {
    let mut buf = String::with_capacity(city.len().min(100));
    let mut u16_count = 0usize;
    for ch in city.chars() {
        if is_control_char(ch) {
            continue;
        }
        let step = ch.len_utf16();
        if u16_count + step > 100 {
            break;
        }
        buf.push(ch);
        u16_count += step;
    }
    trim_unicode_whitespace(&buf).to_owned()
}

/// Startup settings compared by [`check_requires_restart`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestartCheckEndpoint<'a> {
    /// GPU preference for automatic (0), power saving (1), or high performance (2) mode.
    pub gpu_preference: i32,
    /// Process priority used for the case-insensitive restart check.
    pub process_priority: &'a str,
}

/// Returns whether the GPU preference or process priority differs between the two configurations.
#[must_use]
pub fn check_requires_restart(
    imported: RestartCheckEndpoint<'_>,
    current: RestartCheckEndpoint<'_>,
) -> bool {
    imported.gpu_preference != current.gpu_preference
        || !imported
            .process_priority
            .eq_ignore_ascii_case(current.process_priority)
}

/// Maps a case-insensitive match for "High" to [`PRIORITY_HIGH`] and all other values to [`PRIORITY_NORMAL`].
#[must_use]
pub fn normalize_process_priority(priority: &str) -> &'static str {
    if priority.eq_ignore_ascii_case(PRIORITY_HIGH) {
        PRIORITY_HIGH
    } else {
        PRIORITY_NORMAL
    }
}

/// Returns whether the accepted version matches the current Spotify Canvas notice.
#[must_use]
pub const fn has_accepted_spotify_canvas_consent(consent_version: i32) -> bool {
    consent_version == SPOTIFY_CANVAS_CONSENT_VERSION
}

/// Checks the file name against the timestamped settings backup format, including the optional hexadecimal suffix.
#[must_use]
pub fn is_generated_backup_name(path_or_name: &str) -> bool {
    let name = extract_file_name(path_or_name);
    let len = name.len();
    if len != 37 && len != 70 {
        return false;
    }
    let Some(rest) = name.strip_prefix("settings.bak-") else {
        return false;
    };
    let Some(stamp) = rest.strip_suffix(".json") else {
        return false;
    };
    validate_backup_stamp(stamp)
}

fn extract_file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn validate_backup_stamp(mut stamp: &str) -> bool {
    if stamp.len() == 52 {
        let bytes = stamp.as_bytes();
        if bytes[19] != b'-' || !bytes[20..].iter().all(u8::is_ascii_hexdigit) {
            return false;
        }
        stamp = &stamp[..19];
    }
    let b = stamp.as_bytes();
    if b.len() != 19 || b[8] != b'-' || b[15] != b'-' {
        return false;
    }
    let (Some(year), Some(month), Some(day)) = (
        parse_digits(&stamp[0..4]),
        parse_digits(&stamp[4..6]),
        parse_digits(&stamp[6..8]),
    ) else {
        return false;
    };
    let (Some(hour), Some(minute), Some(second), Some(ms)) = (
        parse_digits(&stamp[9..11]),
        parse_digits(&stamp[11..13]),
        parse_digits(&stamp[13..15]),
        parse_digits(&stamp[16..19]),
    ) else {
        return false;
    };
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) {
        return false;
    }
    let max_day = days_in_month(year, month);
    (1..=max_day).contains(&day) && hour <= 23 && minute <= 59 && second <= 59 && ms <= 999
}

fn parse_digits(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u32>().ok()
}

const fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

const fn is_control_char(ch: char) -> bool {
    let code = ch as u32;
    code <= 0x1F || (code >= 0x7F && code <= 0x9F)
}

/// Returns whether the settings parser treats this character as Unicode whitespace.
#[must_use]
pub const fn is_unicode_whitespace(ch: char) -> bool {
    let code = ch as u32;
    if code <= 0x20 {
        return code == 0x20 || (code >= 0x09 && code <= 0x0D);
    }
    matches!(
        code,
        0x0085 | 0x00A0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000
    )
}

/// Trims Unicode whitespace from both ends of the string.
#[must_use]
pub fn trim_unicode_whitespace(s: &str) -> &str {
    s.trim_matches(is_unicode_whitespace)
}

/// Feature permissions and consent flags evaluated by [`network_privacy_allows`].
#[allow(
    clippy::struct_excessive_bools,
    reason = "Mirrors C# NetworkPrivacy policy settings flags verbatim"
)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NetworkPrivacyFlags {
    /// Blocks network access for every feature when enabled.
    pub enable_local_only_mode: bool,
    /// Permits online artwork lookups.
    pub enable_online_artwork_lookup: bool,
    /// Permits online lyrics lookups.
    pub enable_online_lyrics: bool,
    /// Permits online subtitle lookups.
    pub allow_online_subtitles: bool,
    /// Permits network requests for Canvas videos.
    pub allow_online_canvas: bool,
    /// Enables the Spotify Canvas feature.
    pub enable_spotify_canvas: bool,
    /// Records acceptance of the current Spotify Canvas notice.
    pub canvas_consent_accepted: bool,
    /// Permits online weather lookups.
    pub allow_online_weather: bool,
    /// Permits requests to online AI providers.
    pub allow_online_ai: bool,
    /// Enables exchange rate lookups for currency conversion.
    pub enable_currency_conversion: bool,
}

/// Checks network access for a feature ID. Local-only mode and unknown IDs always deny access.
#[must_use]
pub const fn network_privacy_allows(feature: i32, flags: NetworkPrivacyFlags) -> bool {
    if flags.enable_local_only_mode {
        return false;
    }
    match feature {
        0 | 7 | 8 => true,
        1 => flags.enable_online_artwork_lookup,
        2 => flags.enable_online_lyrics,
        3 => flags.allow_online_subtitles,
        4 => {
            flags.allow_online_canvas
                && flags.enable_spotify_canvas
                && flags.canvas_consent_accepted
        }
        5 => flags.allow_online_weather,
        6 => flags.allow_online_ai,
        9 => flags.enable_currency_conversion,
        _ => false,
    }
}

/// Returns the high-performance GPU preference for ultimate glass refraction, or the configured preference otherwise.
#[must_use]
pub fn effective_gpu(data: &NotchSettings) -> i32 {
    if data.notch_style.eq_ignore_ascii_case("liquidglass")
        && data.liquid_glass.use_gpu_refraction
        && data.liquid_glass.use_ultimate_gpu
    {
        2
    } else {
        data.gpu_preference
    }
}

/// Builds a restart comparison from the effective GPU and normalized process priority.
#[must_use]
pub fn restart_endpoint(data: &NotchSettings) -> RestartCheckEndpoint<'static> {
    RestartCheckEndpoint {
        gpu_preference: effective_gpu(data),
        process_priority: normalize_process_priority(&data.process_priority),
    }
}

/// Restores the default layout, colors, and visibility options for the AI usage display.
pub fn reset_usage_display(data: &mut NotchSettings) {
    let defaults = NotchSettings::default();
    data.ai_usage_show_codex = defaults.ai_usage_show_codex;
    data.ai_usage_show_claude = defaults.ai_usage_show_claude;
    data.ai_usage_claude_first = defaults.ai_usage_claude_first;
    data.ai_usage_compact = defaults.ai_usage_compact;
    data.ai_usage_show_used_percent = defaults.ai_usage_show_used_percent;
    data.ai_usage_show_weekly = defaults.ai_usage_show_weekly;
    data.ai_usage_show_resets = defaults.ai_usage_show_resets;
    data.ai_usage_show_plan = defaults.ai_usage_show_plan;
    data.ai_usage_show_logos = defaults.ai_usage_show_logos;
    data.ai_usage_show_account = defaults.ai_usage_show_account;
    data.ai_usage_status_colors = defaults.ai_usage_status_colors;
    data.ai_usage_bar_height = defaults.ai_usage_bar_height;
    data.ai_usage_motion_intensity = defaults.ai_usage_motion_intensity;
    data.ai_usage_codex_color = defaults.ai_usage_codex_color;
    data.ai_usage_claude_color = defaults.ai_usage_claude_color;
}

/// Toggles Spotify Canvas and online access together, recording or clearing consent.
pub fn toggle_canvas_consent(data: &mut NotchSettings) {
    let enabled = !(data.enable_spotify_canvas && data.allow_online_canvas);
    data.enable_spotify_canvas = enabled;
    data.allow_online_canvas = enabled;
    data.spotify_canvas_consent_version = if enabled {
        SPOTIFY_CANVAS_CONSENT_VERSION
    } else {
        0
    };
}

/// Flips a boolean setting and reveals the AI usage tab when monitoring becomes enabled.
pub fn toggle_setting(data: &mut NotchSettings, field: fn(&mut NotchSettings) -> &mut bool) {
    let was_ai_usage = data.enable_ai_usage_monitoring;
    let flag = field(data);
    *flag = !*flag;
    if !was_ai_usage && data.enable_ai_usage_monitoring {
        data.visible_nav_tabs =
            super::append_csv_token_if_missing(&data.visible_nav_tabs, "AiUsage");
    }
}

/// Restores the default tab order and visibility and shows the camera.
pub fn reset_navigation(data: &mut NotchSettings) {
    use crate::platform::nav_tabs::DEFAULT_NAV_TABS;
    DEFAULT_NAV_TABS.clone_into(&mut data.nav_tab_order);
    DEFAULT_NAV_TABS.clone_into(&mut data.visible_nav_tabs);
    data.hide_camera = false;
}

/// Toggles the indexed tab and returns false for the fixed first tab or an invalid index.
pub fn toggle_navigation_tab(data: &mut NotchSettings, index: usize) -> bool {
    use crate::platform::nav_tabs::{SUPPORTED_NAV_TAB_KEYS, parse_unique_tokens};
    if index == 4 {
        data.hide_camera = !data.hide_camera;
        return true;
    }
    if index == 0 || index >= SUPPORTED_NAV_TAB_KEYS.len() {
        return false;
    }
    let key = SUPPORTED_NAV_TAB_KEYS[index];
    let mut visible = parse_unique_tokens(&data.visible_nav_tabs);
    if visible.iter().any(|s| s.eq_ignore_ascii_case(key)) {
        visible.retain(|s| !s.eq_ignore_ascii_case(key));
    } else {
        visible.push(key);
    }
    data.visible_nav_tabs = visible.join(",");
    true
}

/// Restores editor defaults, retains the C++ notice acknowledgement, and clears Canvas consent.
pub fn reset_editor_settings(data: &mut NotchSettings) {
    let seen = data.has_seen_cpp26_notice;
    *data = NotchSettings {
        has_seen_cpp26_notice: seen,
        enable_spotify_canvas: false,
        allow_online_canvas: false,
        spotify_canvas_consent_version: 0,
        ..NotchSettings::default()
    };
}

/// Returns whether the banner appearance, language, or dismissal policy changed.
#[must_use]
pub fn banner_layout_changed(old: &NotchSettings, data: &NotchSettings) -> bool {
    old.enable_dynamic_island_mode != data.enable_dynamic_island_mode
        || old.auto_dismiss_notifications != data.auto_dismiss_notifications
        || old.notification_duration != data.notification_duration
        || old.language != data.language
        || old.accent_color != data.accent_color
}

/// Returns whether usage monitoring, provider tracking, the executable, or network permissions changed.
#[must_use]
pub fn usage_settings_changed(old: &NotchSettings, next: &NotchSettings) -> bool {
    old.enable_ai_usage_monitoring != next.enable_ai_usage_monitoring
        || old.codex_usage_executable != next.codex_usage_executable
        || old.track_codex_usage != next.track_codex_usage
        || old.track_claude_usage != next.track_claude_usage
        || old.enable_local_only_mode != next.enable_local_only_mode
        || old.allow_online_ai != next.allow_online_ai
}

/// Checks whether the inspector was toggled or its visible configuration changed while enabled.
#[must_use]
pub fn inspector_settings_changed(old: &NotchSettings, next: &NotchSettings) -> bool {
    old.enable_debug_mode != next.enable_debug_mode
        || (next.enable_debug_mode
            && (old.language != next.language
                || old.invisible_mode != next.invisible_mode
                || old.enable_dynamic_island_mode != next.enable_dynamic_island_mode))
}

/// Allows online AI during a preview only when both saved and proposed settings permit it.
#[must_use]
pub fn effective_online_ai(
    data: &NotchSettings,
    baseline: &NotchSettings,
    committed: bool,
) -> bool {
    (committed || (!baseline.enable_local_only_mode && baseline.allow_online_ai))
        && !data.enable_local_only_mode
        && data.allow_online_ai
}

/// Uses the saved provider, models, and chat history preference until the Spotlight edits are committed.
#[must_use]
pub fn effective_spotlight_settings(
    data: &NotchSettings,
    baseline: &NotchSettings,
    committed: bool,
) -> NotchSettings {
    let mut effective = data.clone_clean();
    if !committed {
        effective
            .spotlight_ai_provider
            .clone_from(&baseline.spotlight_ai_provider);
        effective
            .spotlight_open_ai_model
            .clone_from(&baseline.spotlight_open_ai_model);
        effective
            .spotlight_gemini_model
            .clone_from(&baseline.spotlight_gemini_model);
        effective
            .spotlight_claude_model
            .clone_from(&baseline.spotlight_claude_model);
        effective
            .spotlight_deep_seek_model
            .clone_from(&baseline.spotlight_deep_seek_model);
        effective.save_ai_chat_history = baseline.save_ai_chat_history;
    }
    effective
}

/// Preserves saved retention and encryption during previews and defers enabling sensitive item deletion until commit.
#[must_use]
pub fn effective_clipboard_settings(
    data: &NotchSettings,
    baseline: &NotchSettings,
    committed: bool,
) -> NotchSettings {
    let mut effective = data.clone_clean();
    effective.clipboard_auto_delete_sensitive = data.clipboard_auto_delete_sensitive
        && (committed || baseline.clipboard_auto_delete_sensitive);
    if !committed {
        effective.clipboard_retention_days = baseline.clipboard_retention_days;
        effective.clipboard_encrypt_history_files = baseline.clipboard_encrypt_history_files;
    }
    effective
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_dirty_liquid_glass_pair() -> (LiquidGlassConfig, Option<LiquidGlassConfig>) {
        let lg = LiquidGlassConfig {
            blur_amount: 5.0,
            corner_radius: 200,
            target_fps: 999,
            ..LiquidGlassConfig::default()
        };
        let lg_custom = Some(LiquidGlassConfig {
            z_radius: 0.001,
            shadow_spread: 999,
            ..LiquidGlassConfig::default()
        });
        (lg, lg_custom)
    }

    fn make_dirty_settings() -> NotchSettings {
        let (liquid_glass, liquid_glass_custom) = make_dirty_liquid_glass_pair();
        NotchSettings {
            settings_version: 15,
            width: 20,
            height: 999,
            corner_radius: 999,
            dynamic_island_width: 9999,
            dynamic_island_height: 999,
            notification_duration: 100,
            animation_fps: 9999,
            spotify_canvas_brightness: 0.01,
            opacity: 0.01,
            animation_speed: 9.0,
            hover_expand_delay: 9999,
            hover_collapse_delay: 10,
            hover_zone_margin: 500,
            idle_auto_hide_delay: 0,
            media_blur_brightness_boost: 9.0,
            media_blur_dark_overlay: 2.0,
            compact_expand_multiplier: 0.2,
            medium_expand_multiplier: 9.0,
            large_expand_multiplier: 9.0,
            spotlight_ai_words_per_second: 1,
            gpu_preference: 9,
            process_priority: "  hIgH  ".to_owned(),
            language: "en/bad".to_owned(),
            manual_city: "  Ho\u{0007} Chi\n Minh  ".to_owned(),
            liquid_glass,
            liquid_glass_custom,
            ..NotchSettings::default()
        }
    }

    #[test]
    fn dirty_settings_normalization_matches_baseline() {
        let mut s = make_dirty_settings();
        assert!(normalize_settings(&mut s));
        assert_eq!(s.width, 100);
        assert_eq!(s.height, 200);
        assert_eq!(s.corner_radius, 50);
        assert_eq!(s.dynamic_island_width, 110);
        assert_eq!(s.dynamic_island_height, 40);
        assert_eq!(s.notification_duration, 1000);
        assert_eq!(s.animation_fps, 550);
        assert!((s.spotify_canvas_brightness - 0.2).abs() < f64::EPSILON);
        assert!((s.opacity - 0.1).abs() < f64::EPSILON);
        assert_eq!(s.process_priority, "Normal");
        assert_eq!(normalize_process_priority("hIgH"), "High");
        assert_eq!(s.language, "en");
        assert_eq!(s.manual_city, "Ho Chi Minh");
        assert!((s.liquid_glass.blur_amount - 1.0).abs() < f64::EPSILON);
        assert_eq!(s.liquid_glass.corner_radius, 50);
        assert_eq!(s.liquid_glass.target_fps, 240);
        let custom = s.liquid_glass_custom.as_ref().unwrap();
        assert!((custom.z_radius - 0.05).abs() < f64::EPSILON);
        assert_eq!(custom.shadow_spread, 40);
    }

    #[test]
    fn clean_manual_city_caps_at_100_before_trim() {
        let with_spaces = format!("  {}  ", "A".repeat(150));
        assert_eq!(clean_manual_city(&with_spaces), "A".repeat(98));
        let no_spaces = "B".repeat(150);
        assert_eq!(clean_manual_city(&no_spaces), "B".repeat(100));
    }

    #[test]
    fn network_privacy_allows_known_online_features_and_fails_closed_on_unknown() {
        let flags = NetworkPrivacyFlags {
            enable_local_only_mode: false,
            enable_online_artwork_lookup: true,
            enable_online_lyrics: true,
            allow_online_subtitles: true,
            allow_online_canvas: true,
            enable_spotify_canvas: true,
            canvas_consent_accepted: true,
            allow_online_weather: true,
            allow_online_ai: true,
            enable_currency_conversion: true,
        };
        assert!(network_privacy_allows(0, flags));
        assert!(network_privacy_allows(7, flags));
        assert!(network_privacy_allows(8, flags));
        assert!(!network_privacy_allows(-1, flags));
        assert!(!network_privacy_allows(10, flags));
        assert!(!network_privacy_allows(99, flags));
    }
}
