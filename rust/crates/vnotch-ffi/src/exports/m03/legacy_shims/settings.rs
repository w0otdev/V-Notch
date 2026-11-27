//! Legacy ABI 2.1 settings, migration, DPAPI, and UTF-16 search compatibility shims.

use std::ptr;

use vnotch_core::seam::SecretProtector;
use vnotch_core::settings::{
    LiquidGlassConfig, NormalizedRow, PRIORITY_HIGH, SearchRowSpan, append_csv_token_if_missing,
    check_requires_restart, clamp_animation_fps, compute_dynamic_island_width_v3, evaluate_batch,
    get_normalized_score, has_accepted_spotify_canvas_consent, is_generated_backup_name,
    is_language_valid, is_match, normalize as normalize_search, normalize_liquid_glass,
    normalize_row, score_row, should_revoke_canvas_consent,
};

use super::{decode_utf16_lossy, write_bytes_out, write_utf16_out};
use crate::abi::{VnStatus, ffi_guard};
use crate::exports::m03::pods::{
    VnSettingsSearchMatchResult, VnSettingsSearchRowSpan, read_utf16_slice,
};
use crate::sys::m03::{Win32SecretProtector, Win32UnicodeNormalizer};

const EXTENDED_NORMALIZATION_MAGIC: u64 = 0x564E_5F4E_4F52_4D32;

/// Legacy packed scalar config matching C# `LiquidGlassConfig.VnLiquidGlassScalars` (`sizeof == 223`).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnLiquidGlassScalars {
    /// Blur amount `[0.0, 1.0]`.
    pub blur_amount: f64,
    /// Refraction index `[0.0, 1.5]`.
    pub refraction: f64,
    /// Edge bend `[0.0, 10.0]`.
    pub edge_bend: f64,
    /// Chromatic aberration `[0.0, 1.0]`.
    pub chromatic_aberration: f64,
    /// Edge highlight `[0.0, 1.0]`.
    pub edge_highlight: f64,
    /// Touch light intensity `[0.0, 3.0]`.
    pub touch_light: f64,
    /// Specular intensity `[0.0, 1.0]`.
    pub specular: f64,
    /// Fresnel intensity `[0.0, 1.0]`.
    pub fresnel: f64,
    /// Distortion amount `[0.0, 1.0]`.
    pub distortion: f64,
    /// Corner radius `[0, 50]`.
    pub corner_radius: i32,
    /// Virtual Z radius `[0.05, 0.60]`.
    pub z_radius: f64,
    /// Glass opacity `[0.0, 1.0]`.
    pub opacity: f64,
    /// Saturation `[-1.0, 1.0]`.
    pub saturation: f64,
    /// Brightness `[-0.5, 0.5]`.
    pub brightness: f64,
    /// Shadow opacity `[0.0, 1.0]`.
    pub shadow_opacity: f64,
    /// Shadow spread `[0, 40]`.
    pub shadow_spread: i32,
    /// Bevel mode (`0..=1`).
    pub bevel_mode: i32,
    /// Target FPS `[0, 240]`.
    pub target_fps: i32,
    /// Variant selector (`0..=1`).
    pub variant: i32,
    /// Squircle power factor `[0.5, 10.0]`.
    pub power_factor: f64,
    /// Refraction zone A `[0.0, 20.0]`.
    pub refraction_a: f64,
    /// Refraction zone B `[0.0, 20.0]`.
    pub refraction_b: f64,
    /// Refraction zone C `[0.0, 20.0]`.
    pub refraction_c: f64,
    /// Refraction zone D `[0.0, 20.0]`.
    pub refraction_d: f64,
    /// Falloff power `[0.1, 10.0]`.
    pub f_power: f64,
    /// Grain noise `[0.0, 1.0]`.
    pub noise: f64,
    /// Edge glow weight `[-2.0, 2.0]`.
    pub glow_weight: f64,
    /// Edge glow bias `[-2.0, 2.0]`.
    pub glow_bias: f64,
    /// Edge glow inner threshold `[-2.0, 2.0]`.
    pub glow_edge0: f64,
    /// Edge glow outer threshold `[-2.0, 2.0]`.
    pub glow_edge1: f64,
    /// Hide notch from screen capture (`0`/`1`).
    pub hide_from_screen_capture: u8,
    /// Enable GPU refraction (`0`/`1`).
    pub use_gpu_refraction: u8,
    /// Enable ultimate GPU pacing (`0`/`1`).
    pub use_ultimate_gpu: u8,
}

/// Legacy packed normalization parameters matching C# `VnSettingsNormalizationParams` (`sizeof == 579`).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnSettingsNormalizationParams {
    /// Notch width `[100, 4000]`.
    pub width: i32,
    /// Notch height `[20, 200]`.
    pub height: i32,
    /// Notch corner radius `[0, 50]`.
    pub corner_radius: i32,
    /// Dynamic Island width `[100, 4000]`.
    pub dynamic_island_width: i32,
    /// Dynamic Island height `[24, 300]`.
    pub dynamic_island_height: i32,
    /// Notification toast duration ms `[1000, 30000]`.
    pub notification_duration: i32,
    /// Animation FPS `[min_fps, max_fps]`.
    pub animation_fps: i32,
    /// Lower FPS bound.
    pub min_fps: i32,
    /// Upper FPS bound.
    pub max_fps: i32,
    /// Spotify Canvas brightness `[0.2, 1.0]`.
    pub spotify_canvas_brightness: f64,
    /// Master notch opacity `[0.1, 1.0]`.
    pub opacity: f64,
    /// Magic sentinel (`0x564E_5F4E_4F52_4D32`) enabling extended fields.
    pub extended_magic: u64,
    /// Animation speed multiplier `[0.5, 2.0]`.
    pub animation_speed: f64,
    /// Hover expand delay ms `[0, 500]`.
    pub hover_expand_delay: i32,
    /// Hover collapse delay ms `[100, 2000]`.
    pub hover_collapse_delay: i32,
    /// Hover zone margin px `[10, 100]`.
    pub hover_zone_margin: i32,
    /// Idle auto-hide delay ms `[1, 60000]`.
    pub idle_auto_hide_delay: i32,
    /// Media blur brightness boost `[0.0, 2.0]`.
    pub media_blur_brightness_boost: f64,
    /// Media blur dark overlay `[0.0, 1.0]`.
    pub media_blur_dark_overlay: f64,
    /// Compact mode expansion multiplier `[1.0, 1.6]`.
    pub compact_expand_multiplier: f64,
    /// Medium mode expansion multiplier `[1.4, 2.6]`.
    pub medium_expand_multiplier: f64,
    /// Large mode expansion multiplier `[2.0, 4.0]`.
    pub large_expand_multiplier: f64,
    /// Spotlight AI streaming speed `[2, 30]`.
    pub spotlight_ai_words_per_second: i32,
    /// GPU preference (`0..=2`).
    pub gpu_preference: i32,
    /// Primary Liquid Glass config.
    pub liquid_glass: VnLiquidGlassScalars,
    /// Non-zero when `liquid_glass_custom` is populated.
    pub has_liquid_glass_custom: u8,
    /// Optional custom Liquid Glass config.
    pub liquid_glass_custom: VnLiquidGlassScalars,
}

const _: () = assert!(size_of::<VnLiquidGlassScalars>() == 223);
const _: () = assert!(size_of::<VnSettingsNormalizationParams>() == 579);

fn clamp_i32_field(field: &mut i32, min_val: i32, max_val: i32, changed: &mut bool) {
    let clamped = (*field).clamp(min_val, max_val);
    if clamped != *field {
        *field = clamped;
        *changed = true;
    }
}

fn clamp_f64_field(field: &mut f64, bounds: (f64, f64, f64), changed: &mut bool) {
    let (min_val, max_val, fallback) = bounds;
    if !field.is_finite() {
        *field = fallback;
        *changed = true;
        return;
    }
    let clamped = (*field).clamp(min_val, max_val);
    if (clamped - *field).abs() > f64::MIN_POSITIVE {
        *field = clamped;
        *changed = true;
    }
}

fn scalars_to_core(s: &VnLiquidGlassScalars) -> LiquidGlassConfig {
    let mut cfg = LiquidGlassConfig {
        blur_amount: s.blur_amount,
        refraction: s.refraction,
        edge_bend: s.edge_bend,
        chromatic_aberration: s.chromatic_aberration,
        edge_highlight: s.edge_highlight,
        touch_light: s.touch_light,
        specular: s.specular,
        fresnel: s.fresnel,
        distortion: s.distortion,
        corner_radius: s.corner_radius,
        z_radius: s.z_radius,
        opacity: s.opacity,
        saturation: s.saturation,
        brightness: s.brightness,
        shadow_opacity: s.shadow_opacity,
        shadow_spread: s.shadow_spread,
        bevel_mode: s.bevel_mode,
        target_fps: s.target_fps,
        variant: s.variant,
        ..LiquidGlassConfig::default()
    };
    copy_refraction_to_core(s, &mut cfg);
    cfg
}

fn copy_refraction_to_core(s: &VnLiquidGlassScalars, cfg: &mut LiquidGlassConfig) {
    cfg.power_factor = s.power_factor;
    cfg.refraction_a = s.refraction_a;
    cfg.refraction_b = s.refraction_b;
    cfg.refraction_c = s.refraction_c;
    cfg.refraction_d = s.refraction_d;
    cfg.f_power = s.f_power;
    cfg.noise = s.noise;
    cfg.glow_weight = s.glow_weight;
    cfg.glow_bias = s.glow_bias;
    cfg.glow_edge0 = s.glow_edge0;
    cfg.glow_edge1 = s.glow_edge1;
    cfg.hide_from_screen_capture = s.hide_from_screen_capture != 0;
    cfg.use_gpu_refraction = s.use_gpu_refraction != 0;
    cfg.use_ultimate_gpu = s.use_ultimate_gpu != 0;
}

fn apply_core_scalars(core: &LiquidGlassConfig, s: &mut VnLiquidGlassScalars) {
    s.blur_amount = core.blur_amount;
    s.refraction = core.refraction;
    s.edge_bend = core.edge_bend;
    s.chromatic_aberration = core.chromatic_aberration;
    s.edge_highlight = core.edge_highlight;
    s.touch_light = core.touch_light;
    s.specular = core.specular;
    s.fresnel = core.fresnel;
    s.distortion = core.distortion;
    s.corner_radius = core.corner_radius;
    s.z_radius = core.z_radius;
    s.opacity = core.opacity;
    s.saturation = core.saturation;
    s.brightness = core.brightness;
    s.shadow_opacity = core.shadow_opacity;
    s.shadow_spread = core.shadow_spread;
    s.bevel_mode = core.bevel_mode;
    s.target_fps = core.target_fps;
    s.variant = core.variant;
    s.power_factor = core.power_factor;
    s.refraction_a = core.refraction_a;
    s.refraction_b = core.refraction_b;
    s.refraction_c = core.refraction_c;
    s.refraction_d = core.refraction_d;
    s.f_power = core.f_power;
    s.noise = core.noise;
    s.glow_weight = core.glow_weight;
    s.glow_bias = core.glow_bias;
    s.glow_edge0 = core.glow_edge0;
    s.glow_edge1 = core.glow_edge1;
}

fn normalize_packed_params(p: &mut VnSettingsNormalizationParams) -> bool {
    let mut changed = false;
    let mut width = p.width;
    let mut height = p.height;
    let mut corner = p.corner_radius;
    clamp_i32_field(&mut width, 100, 4000, &mut changed);
    clamp_i32_field(&mut height, 20, 200, &mut changed);
    clamp_i32_field(&mut corner, 0, 50, &mut changed);
    p.width = width;
    p.height = height;
    p.corner_radius = corner;

    if p.dynamic_island_width < 100 || p.dynamic_island_width > 4000 {
        p.dynamic_island_width = compute_dynamic_island_width_v3(p.width).clamp(100, 4000);
        changed = true;
    }
    if p.dynamic_island_height < 24 || p.dynamic_island_height > 300 {
        p.dynamic_island_height = 40;
        changed = true;
    }
    let mut notif = p.notification_duration;
    clamp_i32_field(&mut notif, 1000, 30000, &mut changed);
    p.notification_duration = notif;

    normalize_fps_and_opacity(p, &mut changed);
    if p.extended_magic == EXTENDED_NORMALIZATION_MAGIC {
        normalize_extended_fields(p, &mut changed);
    }
    changed
}

fn normalize_fps_and_opacity(p: &mut VnSettingsNormalizationParams, changed: &mut bool) {
    let mut min_fps = if p.min_fps > 0 { p.min_fps } else { 30 };
    let mut max_fps = if p.max_fps > 0 { p.max_fps } else { 240 };
    if min_fps > max_fps {
        std::mem::swap(&mut min_fps, &mut max_fps);
        p.min_fps = min_fps;
        p.max_fps = max_fps;
        *changed = true;
    }
    let mut fps = p.animation_fps;
    clamp_i32_field(&mut fps, min_fps, max_fps, changed);
    p.animation_fps = fps;
    let mut canvas = p.spotify_canvas_brightness;
    let mut opacity = p.opacity;
    clamp_f64_field(&mut canvas, (0.2, 1.0, 0.6), changed);
    clamp_f64_field(&mut opacity, (0.1, 1.0, 0.95), changed);
    p.spotify_canvas_brightness = canvas;
    p.opacity = opacity;
}

fn normalize_extended_fields(p: &mut VnSettingsNormalizationParams, changed: &mut bool) {
    normalize_extended_delays_and_multipliers(p, changed);
    let (mut wps, mut gpu) = (p.spotlight_ai_words_per_second, p.gpu_preference);
    clamp_i32_field(&mut wps, 2, 30, changed);
    clamp_i32_field(&mut gpu, 0, 2, changed);
    p.spotlight_ai_words_per_second = wps;
    p.gpu_preference = gpu;
    p.liquid_glass = normalize_packed_glass(p.liquid_glass, changed);
    if p.has_liquid_glass_custom != 0 {
        p.liquid_glass_custom = normalize_packed_glass(p.liquid_glass_custom, changed);
    }
}

fn normalize_extended_delays_and_multipliers(
    p: &mut VnSettingsNormalizationParams,
    changed: &mut bool,
) {
    let mut speed = p.animation_speed;
    clamp_f64_field(&mut speed, (0.5, 2.0, 2.0), changed);
    p.animation_speed = speed;

    let (mut exp, mut col, mut mar, mut idle) = (
        p.hover_expand_delay,
        p.hover_collapse_delay,
        p.hover_zone_margin,
        p.idle_auto_hide_delay,
    );
    clamp_i32_field(&mut exp, 0, 500, changed);
    clamp_i32_field(&mut col, 100, 2000, changed);
    clamp_i32_field(&mut mar, 10, 100, changed);
    clamp_i32_field(&mut idle, 1, 60000, changed);
    p.hover_expand_delay = exp;
    p.hover_collapse_delay = col;
    p.hover_zone_margin = mar;
    p.idle_auto_hide_delay = idle;

    let (mut mb_b, mut mb_d, mut c_m, mut m_m, mut l_m) = (
        p.media_blur_brightness_boost,
        p.media_blur_dark_overlay,
        p.compact_expand_multiplier,
        p.medium_expand_multiplier,
        p.large_expand_multiplier,
    );
    clamp_f64_field(&mut mb_b, (0.0, 2.0, 2.0), changed);
    clamp_f64_field(&mut mb_d, (0.0, 1.0, 0.0), changed);
    clamp_f64_field(&mut c_m, (1.0, 1.6, 1.2), changed);
    clamp_f64_field(&mut m_m, (1.4, 2.6, 1.8), changed);
    clamp_f64_field(&mut l_m, (2.0, 4.0, 2.5), changed);
    p.media_blur_brightness_boost = mb_b;
    p.media_blur_dark_overlay = mb_d;
    p.compact_expand_multiplier = c_m;
    p.medium_expand_multiplier = m_m;
    p.large_expand_multiplier = l_m;
}

fn normalize_packed_glass(
    mut packed: VnLiquidGlassScalars,
    changed: &mut bool,
) -> VnLiquidGlassScalars {
    let mut core = scalars_to_core(&packed);
    if normalize_liquid_glass(&mut core) {
        *changed = true;
    }
    apply_core_scalars(&core, &mut packed);
    packed
}

fn double_equals(a: f64, b: f64) -> bool {
    if a.is_finite() && b.is_finite() {
        return (a - b).abs() <= 0.0001;
    }
    if a.is_nan() && b.is_nan() {
        return true;
    }
    if a.is_infinite() && b.is_infinite() {
        return a.is_sign_positive() == b.is_sign_positive();
    }
    false
}

fn scalars_equal(a: &VnLiquidGlassScalars, b: &VnLiquidGlassScalars) -> bool {
    double_equals(a.blur_amount, b.blur_amount)
        && double_equals(a.refraction, b.refraction)
        && double_equals(a.edge_bend, b.edge_bend)
        && double_equals(a.chromatic_aberration, b.chromatic_aberration)
        && double_equals(a.edge_highlight, b.edge_highlight)
        && double_equals(a.touch_light, b.touch_light)
        && double_equals(a.specular, b.specular)
        && double_equals(a.fresnel, b.fresnel)
        && double_equals(a.distortion, b.distortion)
        && a.corner_radius == b.corner_radius
        && double_equals(a.z_radius, b.z_radius)
        && double_equals(a.opacity, b.opacity)
        && double_equals(a.saturation, b.saturation)
        && double_equals(a.brightness, b.brightness)
        && double_equals(a.shadow_opacity, b.shadow_opacity)
        && a.shadow_spread == b.shadow_spread
        && a.bevel_mode == b.bevel_mode
        && a.target_fps == b.target_fps
        && a.variant == b.variant
        && double_equals(a.power_factor, b.power_factor)
        && double_equals(a.refraction_a, b.refraction_a)
        && double_equals(a.refraction_b, b.refraction_b)
        && double_equals(a.refraction_c, b.refraction_c)
        && double_equals(a.refraction_d, b.refraction_d)
        && double_equals(a.f_power, b.f_power)
        && double_equals(a.noise, b.noise)
        && double_equals(a.glow_weight, b.glow_weight)
        && double_equals(a.glow_bias, b.glow_bias)
        && double_equals(a.glow_edge0, b.glow_edge0)
        && double_equals(a.glow_edge1, b.glow_edge1)
        && (a.hide_from_screen_capture != 0) == (b.hide_from_screen_capture != 0)
        && (a.use_gpu_refraction != 0) == (b.use_gpu_refraction != 0)
        && (a.use_ultimate_gpu != 0) == (b.use_ultimate_gpu != 0)
}

/// Legacy ABI 2.1 numeric settings normalizer (`vn_settings_service_normalize_numeric`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates pointers inside ffi_guard"
)]
pub extern "system" fn vn_settings_service_normalize_numeric(
    inout_params: *mut VnSettingsNormalizationParams,
    out_changed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if inout_params.is_null() || out_changed.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `inout_params` points to a packed `VnSettingsNormalizationParams`.
        let mut params = unsafe { ptr::read_unaligned(inout_params) };
        let changed = normalize_packed_params(&mut params);
        // SAFETY: `inout_params` and `out_changed` were verified non-null.
        unsafe {
            ptr::write_unaligned(inout_params, params);
            ptr::write(out_changed, u8::from(changed));
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 language code validator (`vn_settings_service_is_language_valid`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates pointers inside ffi_guard"
)]
pub extern "system" fn vn_settings_service_is_language_valid(
    lang: *const u16,
    lang_len: i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_valid.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf16_slice` validates non-negative length and non-null pointer.
        let slice = unsafe { read_utf16_slice(lang, lang_len)? };
        let valid = !slice.is_empty()
            && slice.len() <= 10
            && !slice
                .iter()
                .any(|&c| matches!(c, 0x0000 | 0x000D | 0x000A | 0x002F | 0x005C))
            && is_language_valid(&String::from_utf16_lossy(slice));
        // SAFETY: `out_valid` is non-null.
        unsafe { ptr::write(out_valid, u8::from(valid)) };
        Ok(())
    })
}

/// Legacy ABI 2.1 manual city cleaner (`vn_settings_service_clean_manual_city`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates pointers inside ffi_guard"
)]
pub extern "system" fn vn_settings_service_clean_manual_city(
    city: *const u16,
    city_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_len.is_null() || out_cap < 0 || (out_cap > 0 && out_buf.is_null()) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf16_slice` checks length and null precondition.
        let slice = unsafe { read_utf16_slice(city, city_len)? };
        let filtered: Vec<u16> = slice
            .iter()
            .copied()
            .filter(|&c| c > 0x001F && !(0x007F..=0x009F).contains(&c))
            .take(100)
            .collect();
        let cleaned = String::from_utf16_lossy(&filtered);
        let trimmed = cleaned.trim();
        // SAFETY: Output buffer arguments validated above.
        unsafe { write_utf16_out(trimmed, out_buf, out_cap, out_len) }
    })
}

/// Legacy ABI 2.1 restart requirement checker (`vn_settings_service_check_requires_restart`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 7 arguments"
)]
pub extern "system" fn vn_settings_service_check_requires_restart(
    imported_gpu: i32,
    current_gpu: i32,
    imported_priority: *const u16,
    imported_priority_len: i32,
    current_priority: *const u16,
    current_priority_len: i32,
    out_requires_restart: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_requires_restart.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller guarantees UTF-16 slices are valid for their given lengths.
        let imported = unsafe { decode_utf16_lossy(imported_priority, imported_priority_len)? };
        // SAFETY: Caller guarantees UTF-16 slices are valid for their given lengths.
        let current = unsafe { decode_utf16_lossy(current_priority, current_priority_len)? };
        let restart = check_requires_restart(
            vnotch_core::settings::RestartCheckEndpoint {
                gpu_preference: imported_gpu,
                process_priority: &imported,
            },
            vnotch_core::settings::RestartCheckEndpoint {
                gpu_preference: current_gpu,
                process_priority: &current,
            },
        );
        // SAFETY: `out_requires_restart` checked non-null.
        unsafe { ptr::write(out_requires_restart, u8::from(restart)) };
        Ok(())
    })
}

/// Legacy ABI 2.1 V3 Dynamic Island width migrator (`vn_settings_migrator_compute_dynamic_island_width_v3`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates `out_width` inside ffi_guard"
)]
pub extern "system" fn vn_settings_migrator_compute_dynamic_island_width_v3(
    width: i32,
    out_width: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_width.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let val = compute_dynamic_island_width_v3(width);
        // SAFETY: `out_width` checked non-null.
        unsafe { ptr::write(out_width, val) };
        Ok(())
    })
}

/// Legacy ABI 2.1 FPS migrator clamp (`vn_settings_migrator_clamp_animation_fps`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates `out_fps` inside ffi_guard"
)]
pub extern "system" fn vn_settings_migrator_clamp_animation_fps(
    parsed_fps: i32,
    min_fps: i32,
    max_fps: i32,
    out_fps: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_fps.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let val =
            clamp_animation_fps(parsed_fps, min_fps, max_fps).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_fps` checked non-null.
        unsafe { ptr::write(out_fps, val) };
        Ok(())
    })
}

/// Legacy ABI 2.1 Spotify Canvas consent revocation (`vn_settings_migrator_should_revoke_canvas_consent`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 5 arguments"
)]
pub extern "system" fn vn_settings_migrator_should_revoke_canvas_consent(
    has_accepted: u8,
    enable_canvas: u8,
    allow_online: u8,
    consent_version: i32,
    out_revoke: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_revoke.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let revoke = should_revoke_canvas_consent(vnotch_core::settings::CanvasConsentState {
            has_accepted: has_accepted != 0,
            enable_canvas: enable_canvas != 0,
            allow_online: allow_online != 0,
            consent_version,
        });
        // SAFETY: `out_revoke` checked non-null.
        unsafe { ptr::write(out_revoke, u8::from(revoke)) };
        Ok(())
    })
}

/// Legacy ABI 2.1 CSV token append (`vn_settings_migrator_append_csv_token_if_missing`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 7 arguments"
)]
pub extern "system" fn vn_settings_migrator_append_csv_token_if_missing(
    csv_ptr: *const u16,
    csv_len: i32,
    token_ptr: *const u16,
    token_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: Caller guarantees valid UTF-16 slices.
        let csv = unsafe { decode_utf16_lossy(csv_ptr, csv_len)? };
        // SAFETY: Caller guarantees valid UTF-16 slices.
        let token = unsafe { decode_utf16_lossy(token_ptr, token_len)? };
        let merged = append_csv_token_if_missing(&csv, &token);
        // SAFETY: Output buffer bounds validated inside `write_utf16_out`.
        unsafe { write_utf16_out(&merged, out_buf, out_cap, out_len) }
    })
}

/// Legacy ABI 2.1 backup filename validator (`vn_settings_is_generated_backup_name`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates pointers inside ffi_guard"
)]
pub extern "system" fn vn_settings_is_generated_backup_name(
    name: *const u16,
    len: i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_valid.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller guarantees `(name, len)` is readable UTF-16.
        let s = unsafe { decode_utf16_lossy(name, len)? };
        // SAFETY: `out_valid` verified non-null.
        unsafe { ptr::write(out_valid, u8::from(is_generated_backup_name(&s))) };
        Ok(())
    })
}

/// Legacy ABI 2.1 Liquid Glass scalar equality (`vn_liquid_glass_config_equals`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates pointers inside ffi_guard"
)]
pub extern "system" fn vn_liquid_glass_config_equals(
    a: *const VnLiquidGlassScalars,
    b: *const VnLiquidGlassScalars,
    out_equal: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if a.is_null() || b.is_null() || out_equal.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `a` and `b` are non-null packed structs.
        let (left, right) = unsafe { (ptr::read_unaligned(a), ptr::read_unaligned(b)) };
        let eq = scalars_equal(&left, &right);
        // SAFETY: `out_equal` verified non-null.
        unsafe { ptr::write(out_equal, u8::from(eq)) };
        Ok(())
    })
}

/// Legacy ABI 2.1 DPAPI byte encryption (`vn_dpapi_protect_bytes`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates pointers inside ffi_guard"
)]
pub extern "system" fn vn_dpapi_protect_bytes(
    plain_ptr: *const u8,
    plain_len: i32,
    out_buf: *mut u8,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if plain_len < 0 || (plain_len > 0 && plain_ptr.is_null()) || out_len.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let byte_count = usize::try_from(plain_len).map_err(|_| VnStatus::InvalidArg)?;
        let input = if byte_count == 0 {
            &[][..]
        } else {
            // SAFETY: `plain_ptr` is non-null and readable for `byte_count` bytes.
            unsafe { std::slice::from_raw_parts(plain_ptr, byte_count) }
        };
        let protected = Win32SecretProtector
            .protect(input)
            .map_err(|_| VnStatus::Fail)?;
        // SAFETY: `write_bytes_out` checks `out_buf`/`out_cap`/`out_len`.
        unsafe { write_bytes_out(&protected, out_buf, out_cap, out_len) }
    })
}

/// Legacy ABI 2.1 DPAPI byte decryption (`vn_dpapi_unprotect_bytes`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates pointers inside ffi_guard"
)]
pub extern "system" fn vn_dpapi_unprotect_bytes(
    enc_ptr: *const u8,
    enc_len: i32,
    out_buf: *mut u8,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if enc_len < 0 || (enc_len > 0 && enc_ptr.is_null()) || out_len.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let byte_count = usize::try_from(enc_len).map_err(|_| VnStatus::InvalidArg)?;
        let input = if byte_count == 0 {
            &[][..]
        } else {
            // SAFETY: `enc_ptr` is non-null and readable for `byte_count` bytes.
            unsafe { std::slice::from_raw_parts(enc_ptr, byte_count) }
        };
        let plain = Win32SecretProtector
            .unprotect(input)
            .map_err(|_| VnStatus::Fail)?;
        // SAFETY: `write_bytes_out` checks `out_buf`/`out_cap`/`out_len`.
        unsafe { write_bytes_out(&plain, out_buf, out_cap, out_len) }
    })
}

/// Legacy ABI 2.1 process priority classifier (`vn_process_priority_is_high`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates pointers inside ffi_guard"
)]
pub extern "system" fn vn_process_priority_is_high(
    priority: *const u16,
    priority_len: i32,
    out_is_high: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_is_high.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller guarantees `(priority, priority_len)` is valid UTF-16.
        let s = unsafe { decode_utf16_lossy(priority, priority_len)? };
        let is_high = s.trim().eq_ignore_ascii_case(PRIORITY_HIGH);
        // SAFETY: `out_is_high` checked non-null.
        unsafe { ptr::write(out_is_high, u8::from(is_high)) };
        Ok(())
    })
}

/// Legacy ABI 2.1 Spotify Canvas consent version check (`vn_spotify_canvas_consent_has_accepted`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates `out_accepted` inside ffi_guard"
)]
pub extern "system" fn vn_spotify_canvas_consent_has_accepted(
    consent_version: i32,
    out_accepted: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_accepted.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let accepted = has_accepted_spotify_canvas_consent(consent_version);
        // SAFETY: `out_accepted` checked non-null.
        unsafe { ptr::write(out_accepted, u8::from(accepted)) };
        Ok(())
    })
}

/// Legacy ABI 2.1 search string normalizer (`vn_settings_search_normalize`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 5 arguments"
)]
pub extern "system" fn vn_settings_search_normalize(
    input_ptr: *const u16,
    input_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: Caller guarantees valid UTF-16 slice.
        let input = unsafe { decode_utf16_lossy(input_ptr, input_len)? };
        let norm = normalize_search(&input, Some(&Win32UnicodeNormalizer));
        // SAFETY: `write_utf16_out` validates buffer arguments.
        unsafe { write_utf16_out(&norm, out_buf, out_cap, out_len) }
    })
}

/// Legacy ABI 2.1 normalized string scorer (`vn_settings_search_get_normalized_score`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 6 arguments"
)]
pub extern "system" fn vn_settings_search_get_normalized_score(
    norm_source_ptr: *const u16,
    norm_source_len: i32,
    norm_query_ptr: *const u16,
    norm_query_len: i32,
    allow_fuzzy: u8,
    out_score: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_score.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller guarantees valid UTF-16 slices.
        let src = unsafe { decode_utf16_lossy(norm_source_ptr, norm_source_len)? };
        // SAFETY: Caller guarantees valid UTF-16 slices.
        let qry = unsafe { decode_utf16_lossy(norm_query_ptr, norm_query_len)? };
        let score = get_normalized_score(&src, &qry, allow_fuzzy != 0);
        // SAFETY: `out_score` checked non-null.
        unsafe { ptr::write(out_score, score) };
        Ok(())
    })
}

/// Legacy ABI 2.1 row scorer (`vn_settings_search_score_row`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 10 arguments"
)]
pub extern "system" fn vn_settings_search_score_row(
    norm_title_ptr: *const u16,
    norm_title_len: i32,
    norm_content_ptr: *const u16,
    norm_content_len: i32,
    norm_combined_ptr: *const u16,
    norm_combined_len: i32,
    norm_query_ptr: *const u16,
    norm_query_len: i32,
    allow_fuzzy: u8,
    out_score: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_score.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller guarantees all 4 UTF-16 spans are valid.
        let title = unsafe { decode_utf16_lossy(norm_title_ptr, norm_title_len)? };
        // SAFETY: Validated UTF-16 slice.
        let content = unsafe { decode_utf16_lossy(norm_content_ptr, norm_content_len)? };
        // SAFETY: Validated UTF-16 slice.
        let combined = unsafe { decode_utf16_lossy(norm_combined_ptr, norm_combined_len)? };
        // SAFETY: Validated UTF-16 slice.
        let query = unsafe { decode_utf16_lossy(norm_query_ptr, norm_query_len)? };
        let score = score_row(
            NormalizedRow {
                title: &title,
                content: &content,
                combined: &combined,
            },
            &query,
            allow_fuzzy != 0,
        );
        // SAFETY: `out_score` checked non-null.
        unsafe { ptr::write(out_score, score) };
        Ok(())
    })
}

/// Legacy ABI 2.1 unnormalized search matcher (`vn_settings_search_is_match`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 5 arguments"
)]
pub extern "system" fn vn_settings_search_is_match(
    source_ptr: *const u16,
    source_len: i32,
    query_ptr: *const u16,
    query_len: i32,
    out_is_match: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_is_match.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller guarantees readable UTF-16 slices.
        let src = unsafe { decode_utf16_lossy(source_ptr, source_len)? };
        // SAFETY: Caller guarantees readable UTF-16 slices.
        let qry = unsafe { decode_utf16_lossy(query_ptr, query_len)? };
        let matched = is_match(&src, &qry, Some(&Win32UnicodeNormalizer));
        // SAFETY: `out_is_match` verified non-null.
        unsafe { ptr::write(out_is_match, u8::from(matched)) };
        Ok(())
    })
}

/// Legacy ABI 2.1 normalized search matcher (`vn_settings_search_is_normalized_match`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 5 arguments"
)]
pub extern "system" fn vn_settings_search_is_normalized_match(
    candidate_ptr: *const u16,
    candidate_len: i32,
    query_ptr: *const u16,
    query_len: i32,
    out_result: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_result.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller guarantees readable UTF-16 slices.
        let cand = unsafe { decode_utf16_lossy(candidate_ptr, candidate_len)? };
        // SAFETY: Caller guarantees readable UTF-16 slices.
        let qry = unsafe { decode_utf16_lossy(query_ptr, query_len)? };
        let matched = get_normalized_score(&cand, &qry, false) > 0;
        // SAFETY: `out_result` verified non-null.
        unsafe { ptr::write(out_result, u8::from(matched)) };
        Ok(())
    })
}

/// Legacy ABI 2.1 UTF-16 row normalizer (`vn_settings_search_normalize_row`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 10 arguments"
)]
pub extern "system" fn vn_settings_search_normalize_row(
    title_ptr: *const u16,
    title_len: i32,
    content_ptr: *const u16,
    content_len: i32,
    section_ptr: *const u16,
    section_len: i32,
    out_arena_buf: *mut u16,
    arena_cap: i32,
    out_span: *mut VnSettingsSearchRowSpan,
    out_arena_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if arena_cap < 0
            || (arena_cap > 0 && out_arena_buf.is_null())
            || out_span.is_null()
            || out_arena_len.is_null()
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller guarantees input UTF-16 spans are valid.
        let title = unsafe { decode_utf16_lossy(title_ptr, title_len)? };
        // SAFETY: Validated UTF-16 input span.
        let content = unsafe { decode_utf16_lossy(content_ptr, content_len)? };
        // SAFETY: Validated UTF-16 input span.
        let section = unsafe { decode_utf16_lossy(section_ptr, section_len)? };

        let (arena_u8, span_u8) =
            normalize_row(&title, &content, &section, Some(&Win32UnicodeNormalizer));
        let title_u16 = encode_subslice(&arena_u8, span_u8.title_offset, span_u8.title_len);
        let content_u16 = encode_subslice(&arena_u8, span_u8.content_offset, span_u8.content_len);
        let merged_u16 = encode_subslice(&arena_u8, span_u8.combined_offset, span_u8.combined_len);
        let (t_len, c_len, m_len) = (
            i32::try_from(title_u16.len()).map_err(|_| VnStatus::LimitExceeded)?,
            i32::try_from(content_u16.len()).map_err(|_| VnStatus::LimitExceeded)?,
            i32::try_from(merged_u16.len()).map_err(|_| VnStatus::LimitExceeded)?,
        );
        let total = t_len
            .checked_add(c_len)
            .and_then(|v| v.checked_add(m_len))
            .ok_or(VnStatus::LimitExceeded)?;

        // SAFETY: `out_span`, `out_arena_len`, and `out_arena_buf` validated by caller/guard.
        unsafe {
            copy_normalized_row_u16(
                (&title_u16, &content_u16, &merged_u16),
                (t_len, c_len, m_len, total),
                (out_arena_buf, arena_cap),
                (out_span, out_arena_len),
            )
        }
    })
}

fn encode_subslice(arena: &str, offset: usize, len: usize) -> Vec<u16> {
    arena[offset..offset + len].encode_utf16().collect()
}

/// # Safety
/// Caller guarantees `out_span` and `out_arena_len` are writable, and `out_arena_buf` has `arena_cap` capacity.
unsafe fn copy_normalized_row_u16(
    parts: (&[u16], &[u16], &[u16]),
    lens: (i32, i32, i32, i32),
    dst: (*mut u16, i32),
    out_ptrs: (*mut VnSettingsSearchRowSpan, *mut i32),
) -> Result<(), VnStatus> {
    let (title_u16, content_u16, merged_u16) = parts;
    let (t_len, c_len, m_len, total) = lens;
    let (out_arena_buf, arena_cap) = dst;
    let (out_span, out_arena_len) = out_ptrs;
    // SAFETY: Caller verified `out_span` and `out_arena_len` non-null.
    unsafe {
        ptr::write(out_arena_len, total);
        ptr::write(
            out_span,
            VnSettingsSearchRowSpan {
                title_offset: 0,
                title_len: t_len,
                content_offset: t_len,
                content_len: c_len,
                combined_offset: t_len + c_len,
                combined_len: m_len,
            },
        );
    }
    if total > arena_cap || (total > 0 && out_arena_buf.is_null()) {
        return Err(VnStatus::BufferTooSmall);
    }
    if !out_arena_buf.is_null() && total > 0 {
        let mut off = 0usize;
        for chunk in [title_u16, content_u16, merged_u16] {
            // SAFETY: `out_arena_buf` has capacity `arena_cap >= total` and `off + chunk.len() <= total`.
            unsafe {
                ptr::copy_nonoverlapping(chunk.as_ptr(), out_arena_buf.add(off), chunk.len());
            };
            off += chunk.len();
        }
    }
    Ok(())
}

/// Legacy ABI 2.1 UTF-16 batch search evaluator (`vn_settings_search_evaluate_batch`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 9 arguments"
)]
pub extern "system" fn vn_settings_search_evaluate_batch(
    arena_ptr: *const u16,
    arena_len: i32,
    rows_ptr: *const VnSettingsSearchRowSpan,
    row_count: i32,
    query_ptr: *const u16,
    query_len: i32,
    out_results: *mut VnSettingsSearchMatchResult,
    results_cap: i32,
    out_match_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let count_rows = usize::try_from(row_count).map_err(|_| VnStatus::InvalidArg)?;
        if (count_rows > 0 && rows_ptr.is_null())
            || results_cap < 0
            || (results_cap > 0 && out_results.is_null())
            || out_match_count.is_null()
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Arena/query pointers validated against non-negative lengths.
        let arena_u16 = unsafe { read_utf16_slice(arena_ptr, arena_len)? };
        // SAFETY: Validated UTF-16 slice.
        let query = unsafe { decode_utf16_lossy(query_ptr, query_len)? };
        let rows = if count_rows == 0 {
            &[][..]
        } else {
            // SAFETY: `rows_ptr` is non-null for `count_rows` elements.
            unsafe { std::slice::from_raw_parts(rows_ptr, count_rows) }
        };
        let (utf8_arena, utf8_spans) = build_utf8_arena(arena_u16, rows);
        let outcome = evaluate_batch(
            &utf8_arena,
            &utf8_spans,
            &query,
            Some(&Win32UnicodeNormalizer),
        );
        // SAFETY: `out_results` and `out_match_count` verified above.
        unsafe {
            write_legacy_search_results(&outcome.matches, out_results, results_cap, out_match_count)
        }
    })
}

/// # Safety
/// `out_match_count` must be writable; `out_results` must hold `results_cap` elements if non-null.
unsafe fn write_legacy_search_results(
    matches: &[vnotch_core::settings::SearchMatchResult],
    out_results: *mut VnSettingsSearchMatchResult,
    results_cap: i32,
    out_match_count: *mut i32,
) -> Result<(), VnStatus> {
    let count = i32::try_from(matches.len()).map_err(|_| VnStatus::LimitExceeded)?;
    // SAFETY: `out_match_count` verified non-null.
    unsafe { ptr::write(out_match_count, count) };
    if !out_results.is_null() {
        let to_copy = usize::try_from(count.min(results_cap)).unwrap_or(0);
        for (idx, m) in matches.iter().take(to_copy).enumerate() {
            let row_index = i32::try_from(m.row_index).unwrap_or(i32::MAX);
            // SAFETY: `idx < to_copy <= results_cap`, within caller output buffer.
            unsafe {
                ptr::write(
                    out_results.add(idx),
                    VnSettingsSearchMatchResult {
                        row_index,
                        score: m.score,
                    },
                );
            }
        }
        if count > results_cap {
            return Err(VnStatus::BufferTooSmall);
        }
    }
    Ok(())
}

fn build_utf8_arena(
    arena_u16: &[u16],
    rows: &[VnSettingsSearchRowSpan],
) -> (String, Vec<SearchRowSpan>) {
    let mut arena_u8 = String::with_capacity(arena_u16.len());
    let mut spans = Vec::with_capacity(rows.len());
    let push_slice = |arena: &mut String, offset: i32, len: i32| -> (usize, usize) {
        let (Ok(start), Ok(sub_len)) = (usize::try_from(offset), usize::try_from(len)) else {
            return (0, 0);
        };
        let Some(end) = start.checked_add(sub_len) else {
            return (0, 0);
        };
        if sub_len == 0 || end > arena_u16.len() {
            return (0, 0);
        }
        let byte_start = arena.len();
        arena.push_str(&String::from_utf16_lossy(&arena_u16[start..end]));
        (byte_start, arena.len() - byte_start)
    };
    for r in rows {
        let (title_offset, title_len) = push_slice(&mut arena_u8, r.title_offset, r.title_len);
        let (content_offset, content_len) =
            push_slice(&mut arena_u8, r.content_offset, r.content_len);
        let (combined_offset, combined_len) =
            push_slice(&mut arena_u8, r.combined_offset, r.combined_len);
        spans.push(SearchRowSpan {
            title_offset,
            title_len,
            content_offset,
            content_len,
            combined_offset,
            combined_len,
        });
    }
    (arena_u8, spans)
}
