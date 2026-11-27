//! Hardware-tier performance presets, selection resolution, and GPU adapter scoring.

use crate::error::VnCoreError;

/// Selection constant indicating rollback to saved user backup.
pub const PERF_SELECTION_BACKUP: i32 = -2;
/// Selection constant indicating custom hand-tuned settings.
pub const PERF_SELECTION_CUSTOM: i32 = -1;
/// Eco preset ID.
pub const PERF_PRESET_ECO: i32 = 0;
/// Everyday preset ID.
pub const PERF_PRESET_EVERYDAY: i32 = 1;
/// Balanced preset ID.
pub const PERF_PRESET_BALANCED: i32 = 2;
/// High-end preset ID.
pub const PERF_PRESET_HIGH_END: i32 = 3;
/// Total number of built-in performance presets.
pub const PERF_PRESET_COUNT: usize = 4;

/// Core-domain representation of `VnPerformancePresetState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Matches C ABI VnPerformancePresetState boolean fields"
)]
pub struct PerfPresetState {
    /// Auto-match animation FPS to monitor refresh rate.
    pub auto_animation_fps: bool,
    /// Target animation FPS.
    pub animation_fps: i32,
    /// Master blur toggle.
    pub enable_blur_effects: bool,
    /// Portrait subject blur toggle.
    pub enable_subject_blur: bool,
    /// Smart Crop AI framing toggle.
    pub enable_smart_crop: bool,
    /// Show media art behind notch.
    pub show_media_art_background: bool,
    /// Drop shadow toggle.
    pub enable_shadow: bool,
    /// Whether `NotchStyle == "liquid-glass"`.
    pub is_liquid_glass: bool,
    /// Liquid Glass GPU refraction toggle.
    pub use_gpu_refraction: bool,
    /// Liquid Glass uncapped GPU pacing toggle.
    pub use_ultimate_gpu: bool,
    /// Liquid Glass target FPS.
    pub glass_target_fps: i32,
    /// GPU preference (`0` = `Auto`, `1` = `PowerSaving`, `2` = `HighPerformance`).
    pub gpu_preference: i32,
    /// Process priority (`0` = `Normal`, `1` = `High`).
    pub process_priority: i32,
}

/// Snapshot match flags passed to [`decide_selection`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SelectionMatchFlags {
    /// Whether a user backup snapshot exists.
    pub has_backup: bool,
    /// Whether current settings match the user backup.
    pub matches_backup_full: bool,
    /// Whether current settings match the last applied built-in preset.
    pub matches_last_preset_full: bool,
}

/// Result of resolving active selection and whether a user backup should be captured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresetSelectionDecision {
    /// Active selection ID (`-2` = Backup, `-1` = Custom, `0..=3` = Preset).
    pub active_item: i32,
    /// Whether selecting a preset should first snapshot user settings as backup.
    pub should_backup_on_preset_select: bool,
}

/// Probed hardware characteristics used by [`classify_hardware_tier`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HardwareProfile {
    /// Total physical RAM rounded to GiB.
    pub ram_gib: u64,
    /// Active logical processor count.
    pub logical_cores: u32,
    /// Dedicated VRAM of best adapter in MiB.
    pub dedicated_vram_mib: u64,
    /// Whether a system battery is present.
    pub has_battery: bool,
}

#[derive(Clone, Copy)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Static built-in preset table mirroring PerformancePresets.cpp"
)]
struct PresetSpec {
    id: i32,
    auto_animation_fps: bool,
    animation_fps: i32,
    enable_blur_effects: bool,
    enable_subject_blur: bool,
    enable_smart_crop: bool,
    show_media_art_background: bool,
    enable_shadow: bool,
    keep_liquid_glass: bool,
    use_gpu_refraction: bool,
    use_ultimate_gpu: bool,
    glass_target_fps: i32,
    gpu_preference: i32,
    process_priority: i32,
}

const PRESETS: [PresetSpec; PERF_PRESET_COUNT] = [
    PresetSpec {
        id: PERF_PRESET_ECO,
        auto_animation_fps: false,
        animation_fps: 60,
        enable_blur_effects: false,
        enable_subject_blur: false,
        enable_smart_crop: false,
        show_media_art_background: false,
        enable_shadow: false,
        keep_liquid_glass: false,
        use_gpu_refraction: false,
        use_ultimate_gpu: false,
        glass_target_fps: 30,
        gpu_preference: 1,
        process_priority: 0,
    },
    PresetSpec {
        id: PERF_PRESET_EVERYDAY,
        auto_animation_fps: false,
        animation_fps: 60,
        enable_blur_effects: true,
        enable_subject_blur: false,
        enable_smart_crop: false,
        show_media_art_background: true,
        enable_shadow: false,
        keep_liquid_glass: false,
        use_gpu_refraction: false,
        use_ultimate_gpu: false,
        glass_target_fps: 60,
        gpu_preference: 1,
        process_priority: 0,
    },
    PresetSpec {
        id: PERF_PRESET_BALANCED,
        auto_animation_fps: true,
        animation_fps: 120,
        enable_blur_effects: true,
        enable_subject_blur: true,
        enable_smart_crop: true,
        show_media_art_background: true,
        enable_shadow: true,
        keep_liquid_glass: true,
        use_gpu_refraction: true,
        use_ultimate_gpu: false,
        glass_target_fps: 60,
        gpu_preference: 0,
        process_priority: 0,
    },
    PresetSpec {
        id: PERF_PRESET_HIGH_END,
        auto_animation_fps: true,
        animation_fps: 240,
        enable_blur_effects: true,
        enable_subject_blur: true,
        enable_smart_crop: true,
        show_media_art_background: true,
        enable_shadow: true,
        keep_liquid_glass: true,
        use_gpu_refraction: true,
        use_ultimate_gpu: true,
        glass_target_fps: 120,
        gpu_preference: 2,
        process_priority: 1,
    },
];

/// Returns `true` when `preset_id` is in `0..=3`.
#[must_use]
pub const fn is_valid_preset_id(preset_id: i32) -> bool {
    preset_id >= 0 && preset_id < 4
}

const fn normalize_state(raw: PerfPresetState) -> PerfPresetState {
    PerfPresetState {
        gpu_preference: if raw.gpu_preference >= 0 && raw.gpu_preference <= 2 {
            raw.gpu_preference
        } else {
            0
        },
        process_priority: if raw.process_priority == 1 { 1 } else { 0 },
        ..raw
    }
}

const fn apply_spec(spec: PresetSpec, current: PerfPresetState) -> PerfPresetState {
    let base = normalize_state(current);
    let is_liquid_glass = spec.keep_liquid_glass && base.is_liquid_glass;
    let (use_gpu_refraction, use_ultimate_gpu, glass_target_fps) = if is_liquid_glass {
        (
            spec.use_gpu_refraction,
            spec.use_ultimate_gpu,
            spec.glass_target_fps,
        )
    } else if !spec.keep_liquid_glass {
        (false, false, spec.glass_target_fps)
    } else {
        (
            base.use_gpu_refraction,
            spec.use_ultimate_gpu && base.use_ultimate_gpu,
            base.glass_target_fps,
        )
    };
    PerfPresetState {
        auto_animation_fps: spec.auto_animation_fps,
        animation_fps: spec.animation_fps,
        enable_blur_effects: spec.enable_blur_effects,
        enable_subject_blur: spec.enable_subject_blur,
        enable_smart_crop: spec.enable_smart_crop,
        show_media_art_background: spec.show_media_art_background,
        enable_shadow: spec.enable_shadow,
        is_liquid_glass,
        use_gpu_refraction,
        use_ultimate_gpu,
        glass_target_fps,
        gpu_preference: spec.gpu_preference,
        process_priority: spec.process_priority,
    }
}

const fn state_equals(lhs_raw: PerfPresetState, rhs_raw: PerfPresetState) -> bool {
    let lhs = normalize_state(lhs_raw);
    let rhs = normalize_state(rhs_raw);
    let core_matches = lhs.auto_animation_fps == rhs.auto_animation_fps
        && lhs.animation_fps == rhs.animation_fps
        && lhs.enable_blur_effects == rhs.enable_blur_effects
        && lhs.enable_subject_blur == rhs.enable_subject_blur
        && lhs.enable_smart_crop == rhs.enable_smart_crop
        && lhs.show_media_art_background == rhs.show_media_art_background
        && lhs.enable_shadow == rhs.enable_shadow
        && lhs.is_liquid_glass == rhs.is_liquid_glass
        && lhs.gpu_preference == rhs.gpu_preference
        && lhs.process_priority == rhs.process_priority;
    if !core_matches {
        return false;
    }
    if !lhs.is_liquid_glass {
        return true;
    }
    lhs.use_gpu_refraction == rhs.use_gpu_refraction
        && lhs.use_ultimate_gpu == rhs.use_ultimate_gpu
        && lhs.glass_target_fps == rhs.glass_target_fps
}

/// Applies built-in preset `preset_id` to `current`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `preset_id` is not in `0..=3`.
pub fn apply_preset(
    preset_id: i32,
    current: PerfPresetState,
) -> Result<PerfPresetState, VnCoreError> {
    let Ok(idx) = usize::try_from(preset_id) else {
        return Err(VnCoreError::InvalidArg("invalid preset_id"));
    };
    let Some(&spec) = PRESETS.get(idx) else {
        return Err(VnCoreError::InvalidArg("preset_id out of range"));
    };
    Ok(apply_spec(spec, current))
}

/// Returns the matching preset ID (`0..=3`) or `PERF_SELECTION_CUSTOM` (`-1`).
#[must_use]
pub fn match_preset(state: PerfPresetState) -> i32 {
    for spec in PRESETS {
        if state_equals(state, apply_spec(spec, state)) {
            return spec.id;
        }
    }
    PERF_SELECTION_CUSTOM
}

/// Resolves the UI active selection ID (`-2`, `-1`, or `0..=3`).
#[must_use]
pub const fn resolve_active_selection(
    matched_preset: i32,
    flags: SelectionMatchFlags,
    preferred_selection: i32,
) -> i32 {
    let backup_exact = flags.has_backup && flags.matches_backup_full;
    let preset_exact = flags.matches_last_preset_full;
    if preferred_selection == PERF_SELECTION_BACKUP && backup_exact {
        return PERF_SELECTION_BACKUP;
    }
    if is_valid_preset_id(preferred_selection)
        && matched_preset == preferred_selection
        && (preset_exact || !backup_exact)
    {
        return matched_preset;
    }
    if backup_exact {
        return PERF_SELECTION_BACKUP;
    }
    matched_preset
}

/// Determines whether applying a preset should capture a user backup first.
#[must_use]
pub const fn should_capture_user_backup(
    matched_preset: i32,
    flags: SelectionMatchFlags,
    preferred_selection: i32,
) -> bool {
    if !flags.has_backup {
        return true;
    }
    let backup_exact = flags.matches_backup_full;
    if backup_exact || flags.matches_last_preset_full {
        return false;
    }
    if is_valid_preset_id(matched_preset) && preferred_selection == PERF_SELECTION_CUSTOM {
        return false;
    }
    true
}

/// Evaluates active preset selection and backup capture policy together.
#[must_use]
pub fn decide_selection(
    current_state: PerfPresetState,
    flags: SelectionMatchFlags,
    preferred_selection: i32,
) -> PresetSelectionDecision {
    let matched_preset = match_preset(current_state);
    let active_item = resolve_active_selection(matched_preset, flags, preferred_selection);
    let should_backup_on_preset_select =
        should_capture_user_backup(matched_preset, flags, preferred_selection);
    PresetSelectionDecision {
        active_item,
        should_backup_on_preset_select,
    }
}

/// Classifies hardware profile into recommended preset tier (`0..=3`).
#[must_use]
pub const fn classify_hardware_tier(hw: HardwareProfile) -> i32 {
    if hw.ram_gib <= 8 || (hw.logical_cores > 0 && hw.logical_cores <= 4) {
        return PERF_PRESET_ECO;
    }
    if hw.dedicated_vram_mib >= 4096 && hw.ram_gib >= 16 && hw.logical_cores >= 8 {
        return PERF_PRESET_HIGH_END;
    }
    if hw.has_battery && hw.dedicated_vram_mib < 2048 {
        return PERF_PRESET_EVERYDAY;
    }
    PERF_PRESET_BALANCED
}

/// Scores a DXGI adapter (`VRAM MiB + 100_000` for discrete GPU vendors).
#[must_use]
pub fn score_gpu_adapter(name: &str, vram_bytes: u64) -> i64 {
    let mut score = i64::try_from(vram_bytes / (1024 * 1024)).unwrap_or(i64::MAX - 100_000);
    let is_discrete = ["NVIDIA", "GeForce", "RTX", "GTX", "Radeon RX", "Arc"]
        .iter()
        .any(|tag| contains_ascii_icase(name, tag));
    if is_discrete {
        score = score.saturating_add(100_000);
    }
    score
}

fn contains_ascii_icase(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return n.is_empty();
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_and_match_cover_all_presets_and_custom() {
        let glass_start = PerfPresetState {
            is_liquid_glass: true,
            use_gpu_refraction: true,
            use_ultimate_gpu: false,
            glass_target_fps: 60,
            animation_fps: 144,
            ..PerfPresetState::default()
        };
        for id in 0..4 {
            let applied = apply_preset(id, glass_start).unwrap();
            assert_eq!(match_preset(applied), id);
            if id == PERF_PRESET_ECO || id == PERF_PRESET_EVERYDAY {
                assert!(!applied.is_liquid_glass);
                assert!(!applied.use_gpu_refraction);
                assert!(!applied.use_ultimate_gpu);
            } else {
                assert!(applied.is_liquid_glass);
                assert!(applied.use_gpu_refraction);
            }
        }
        assert!(apply_preset(-1, glass_start).is_err());
        assert!(apply_preset(99, glass_start).is_err());
        assert_eq!(match_preset(glass_start), PERF_SELECTION_CUSTOM);
    }

    #[test]
    fn hardware_tier_classification_matches_cpp_static_asserts() {
        let cases = [
            ((8, 8, 4096, false), PERF_PRESET_ECO),
            ((16, 8, 512, true), PERF_PRESET_EVERYDAY),
            ((16, 12, 0, false), PERF_PRESET_BALANCED),
            ((32, 16, 8192, true), PERF_PRESET_HIGH_END),
        ];
        for ((ram_gib, logical_cores, dedicated_vram_mib, has_battery), expected) in cases {
            let profile = HardwareProfile {
                ram_gib,
                logical_cores,
                dedicated_vram_mib,
                has_battery,
            };
            assert_eq!(classify_hardware_tier(profile), expected);
        }
    }
}
