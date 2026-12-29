//! Numeric normalization, language/city sanitization, backup filename validation, and restart checks.

use super::model::{LiquidGlassConfig, NotchSettings};

/// Minimum allowed animation FPS (`AnimationConfig.MinFps`).
pub const MIN_ANIMATION_FPS: i32 = 30;
/// Maximum allowed animation FPS (`AnimationConfig.MaxFps`).
pub const MAX_ANIMATION_FPS: i32 = 550;
/// Canonical `"Normal"` process priority string.
pub const PRIORITY_NORMAL: &str = "Normal";
/// Canonical `"High"` process priority string.
pub const PRIORITY_HIGH: &str = "High";
/// Current Spotify Canvas notice consent version (`SpotifyCanvasConsent.CurrentNoticeVersion`).
pub const SPOTIFY_CANVAS_CONSENT_VERSION: i32 = 1;

/// Rounds `value` to nearest integer, breaking `.5` ties to even (`RoundToEven`).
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

/// Computes Dynamic Island width from notch width using V3 migration rounding.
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

/// Normalizes all scalar bounds of a `LiquidGlassConfig`, returning `true` if any field changed.
pub fn normalize_liquid_glass(g: &mut LiquidGlassConfig) -> bool {
    let mut changed = false;
    normalize_glass_optics(g, &mut changed);
    normalize_glass_refraction(g, &mut changed);
    changed
}

fn normalize_glass_optics(g: &mut LiquidGlassConfig, changed: &mut bool) {
    clamp_f64(&mut g.blur_amount, (0.0, 1.0, 0.3), changed);
    clamp_f64(&mut g.refraction, (0.0, 1.5, 1.0), changed);
    clamp_f64(&mut g.edge_bend, (0.0, 10.0, 1.65), changed);
    clamp_f64(&mut g.chromatic_aberration, (0.0, 1.0, 0.56), changed);
    clamp_f64(&mut g.edge_highlight, (0.0, 1.0, 0.1), changed);
    clamp_f64(&mut g.touch_light, (0.0, 3.0, 0.9), changed);
    clamp_f64(&mut g.specular, (0.0, 1.0, 0.0), changed);
    clamp_f64(&mut g.fresnel, (0.0, 1.0, 0.0), changed);
    clamp_f64(&mut g.distortion, (0.0, 1.0, 0.32), changed);
    clamp_i32(&mut g.corner_radius, 0, 50, changed);
    clamp_f64(&mut g.z_radius, (0.05, 0.60, 0.23), changed);
    clamp_f64(&mut g.opacity, (0.0, 1.0, 1.0), changed);
    clamp_f64(&mut g.saturation, (-1.0, 1.0, 0.15), changed);
    clamp_f64(&mut g.brightness, (-0.5, 0.5, -0.05), changed);
    clamp_f64(&mut g.shadow_opacity, (0.0, 1.0, 0.85), changed);
    clamp_i32(&mut g.shadow_spread, 0, 40, changed);
    clamp_i32(&mut g.bevel_mode, 0, 1, changed);
    clamp_i32(
        &mut g.target_fps,
        0,
        crate::glass::policy::MAX_TARGET_FPS,
        changed,
    );
    clamp_i32(&mut g.variant, 0, 1, changed);
}

fn normalize_glass_refraction(g: &mut LiquidGlassConfig, changed: &mut bool) {
    clamp_f64(&mut g.power_factor, (0.5, 10.0, 3.0), changed);
    clamp_f64(&mut g.refraction_a, (0.0, 20.0, 0.7), changed);
    clamp_f64(&mut g.refraction_b, (0.0, 20.0, 2.3), changed);
    clamp_f64(&mut g.refraction_c, (0.0, 20.0, 5.2), changed);
    clamp_f64(&mut g.refraction_d, (0.0, 20.0, 6.9), changed);
    clamp_f64(&mut g.f_power, (0.1, 10.0, 1.0), changed);
    clamp_f64(&mut g.noise, (0.0, 1.0, 0.066), changed);
    clamp_f64(&mut g.glow_weight, (-2.0, 2.0, 0.692), changed);
    clamp_f64(&mut g.glow_bias, (-2.0, 2.0, -0.040), changed);
    clamp_f64(&mut g.glow_edge0, (-2.0, 2.0, 0.441), changed);
    clamp_f64(&mut g.glow_edge1, (-2.0, 2.0, -0.474), changed);
}

/// Normalizes numeric, priority, language, and city fields of `settings`, returning `true` if modified.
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

/// Validates a UI language code (`1..=10` UTF-16 code units, no path separators or newlines, non-blank).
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

/// Strips control characters, caps at 100 UTF-16 units before trimming, and trims Unicode whitespace.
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

/// GPU preference + process priority pair compared by [`check_requires_restart`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestartCheckEndpoint<'a> {
    /// GPU preference (`0` = `Auto`, `1` = `PowerSaving`, `2` = `HighPerformance`).
    pub gpu_preference: i32,
    /// Process priority string (`"Normal"` or `"High"`).
    pub process_priority: &'a str,
}

/// Returns `true` when changing GPU preference or process priority requires restarting the app.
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

/// Normalizes process priority to `"High"` (exact ASCII case-insensitive match) or `"Normal"`.
#[must_use]
pub fn normalize_process_priority(priority: &str) -> &'static str {
    if priority.eq_ignore_ascii_case(PRIORITY_HIGH) {
        PRIORITY_HIGH
    } else {
        PRIORITY_NORMAL
    }
}

/// Returns `true` when `consent_version` matches the current Spotify Canvas consent version (`1`).
#[must_use]
pub const fn has_accepted_spotify_canvas_consent(consent_version: i32) -> bool {
    consent_version == SPOTIFY_CANVAS_CONSENT_VERSION
}

/// Checks whether a path or filename matches V-Notch's generated `settings.bak-...json` naming scheme.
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

/// Returns `true` if `ch` is Unicode whitespace per `vnotch::is_unicode_whitespace`.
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

/// Trims leading and trailing Unicode whitespace per `vnotch::trim_view`.
#[must_use]
pub fn trim_unicode_whitespace(s: &str) -> &str {
    s.trim_matches(is_unicode_whitespace)
}

/// Settings flags evaluated by [`network_privacy_allows`].
#[allow(
    clippy::struct_excessive_bools,
    reason = "Mirrors C# NetworkPrivacy policy settings flags verbatim"
)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NetworkPrivacyFlags {
    /// Global local-only offline override.
    pub enable_local_only_mode: bool,
    /// Online artwork lookup toggle.
    pub enable_online_artwork_lookup: bool,
    /// Online lyrics lookup toggle.
    pub enable_online_lyrics: bool,
    /// Online subtitles lookup toggle.
    pub allow_online_subtitles: bool,
    /// Online canvas general toggle.
    pub allow_online_canvas: bool,
    /// Spotify Canvas feature toggle.
    pub enable_spotify_canvas: bool,
    /// Spotify Canvas consent accepted flag.
    pub canvas_consent_accepted: bool,
    /// Online weather lookup toggle.
    pub allow_online_weather: bool,
    /// Online AI lookup toggle.
    pub allow_online_ai: bool,
    /// Currency rate lookup toggle.
    pub enable_currency_conversion: bool,
}

/// Evaluates whether `feature` is permitted under `flags` (`vn_netprivacy_allows`).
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
        assert_eq!(s.liquid_glass.target_fps, MAX_ANIMATION_FPS);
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
