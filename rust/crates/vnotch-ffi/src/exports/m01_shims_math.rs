//! Frozen legacy C++ ABI 2.1 compatibility shims for `AnimationMath`, `UiMotionAndParticles`,
//! and `Visualizer` (`Tests/MigrationBaseline/M01_FoundationBaselineTests.cs` + `M07`).

use std::ptr;

use vnotch_core::foundation::math::{
    CategoryPillMotionInput, ClipboardReflowInput, MorphComputeInput, MorphSampleInput, MotionMode,
    ProgressSpringState, SettingsSwitchInput, VolumeHudPaletteInput, VolumeHudStateInput,
    VolumeHudTransitionInput, bezier_samples, category_pill_motion, clipboard_motion_card_delay,
    clipboard_motion_compute_reflow_offset, clipboard_motion_compute_stagger,
    damped_spring_build_segments, elastic_slider_overscroll, karaoke_progress,
    morph_compute_points, morph_sample_contour, progress_spring_step, settings_switch_motion,
    spotlight_quick_actions_motion, update_pulse_rgb, volume_fill_width, volume_hud_palette,
    volume_hud_state, volume_hud_transition, volume_overscroll_spring,
};
use vnotch_core::foundation::particles::{
    DustParticle, DustRngState, DustStepInput, MAX_PARTICLES, dust_particles_dissolve_impulse,
    dust_particles_init, dust_particles_step,
};
use vnotch_core::foundation::visualizer::{VisualizerMorphInput, visualizer_compute_morph_quads};

use super::{read_pod, read_slice, write_pod, write_slice_mut};
use crate::abi::{VnStatus, ffi_guard};

// ---------------------------------------------------------------------------
// Frozen Packed ABI 2.1 Structs (Pack = 1 in M01_FoundationBaselineTests.cs)
// ---------------------------------------------------------------------------

/// Packed ABI 2.1 progress spring state (`36` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnProgressSpringState {
    /// Current rendered progress ratio.
    pub display_ratio: f64,
    /// Authoritative target progress ratio.
    pub target_ratio: f64,
    /// Exponentially filtered spring target.
    pub spring_target_ratio: f64,
    /// Current spring velocity.
    pub velocity: f64,
    /// Consecutive settled frame counter.
    pub settle_frames: i32,
}

/// Packed ABI 2.1 Volume HUD layout output (`24` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnVolumeHudLayoutOut {
    /// Rounded percentage `0..=100`.
    pub percentage: i32,
    /// Active lit tick count.
    pub active_ticks: i32,
    /// Highlighted tail start tick index.
    pub highlight_start_tick: i32,
    /// Segoe Fluent icon codepoint.
    pub icon_codepoint: i32,
    /// Volume percentage label X offset.
    pub label_offset_x: f64,
}

/// Packed ABI 2.1 Volume HUD overscroll output (`32` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnVolumeHudOverscrollOut {
    /// Horizontal stretch scale factor.
    pub scale_x: f64,
    /// Vertical squash/stretch scale factor.
    pub scale_y: f64,
    /// Horizontal translation in DIPs.
    pub translate_x: f64,
    /// Transform origin X (`0.0`, `0.5`, `1.0`).
    pub origin_x: f64,
}

/// Packed ABI 2.1 Volume HUD transition output (`112` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnVolumeHudTransitionParamsOut {
    /// Starting HUD horizontal scale.
    pub hud_from_scale_x: f64,
    /// Starting HUD vertical scale.
    pub hud_from_scale_y: f64,
    /// Ending HUD horizontal scale.
    pub hud_to_scale_x: f64,
    /// Ending HUD vertical scale.
    pub hud_to_scale_y: f64,
    /// Starting HUD vertical translation.
    pub hud_from_translate_y: f64,
    /// Ending HUD vertical translation.
    pub hud_to_translate_y: f64,
    /// Starting HUD blur radius.
    pub hud_from_blur: f64,
    /// Ending HUD blur radius.
    pub hud_to_blur: f64,
    /// Underlying media pill scale.
    pub media_to_scale: f64,
    /// Underlying media pill blur radius.
    pub media_to_blur: f64,
    /// Target HUD width.
    pub target_width: f64,
    /// Target HUD height.
    pub target_height: f64,
    /// Target HUD corner radius.
    pub target_corner_radius: f64,
    /// Morph duration in milliseconds.
    pub morph_duration_ms: i32,
    /// Fade duration in milliseconds.
    pub fade_duration_ms: i32,
}

/// Packed ABI 2.1 category pill motion output (`68` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnCategoryPillMotionOut {
    /// Initial horizontal scale.
    pub start_scale_x: f64,
    /// Peak stretch horizontal scale.
    pub peak_scale_x: f64,
    /// Settle overshoot horizontal scale.
    pub settle_overshoot_scale_x: f64,
    /// Mid-flight vertical dip scale.
    pub dip_scale_y: f64,
    /// Rebound vertical scale.
    pub rebound_scale_y: f64,
    /// Content pop scale.
    pub content_pop_scale: f64,
    /// Peak glow opacity.
    pub glow_peak_opacity: f64,
    /// Peak time in milliseconds.
    pub peak_time_ms: i32,
    /// Settle overshoot time in milliseconds.
    pub settle_overshoot_time_ms: i32,
    /// Total duration in milliseconds.
    pub duration_ms: i32,
}

/// Packed ABI 2.1 settings switch motion output (`76` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnSettingsSwitchMotionOut {
    /// Target thumb X coordinate.
    pub target_x: f64,
    /// Peak horizontal scale.
    pub peak_scale_x: f64,
    /// Vertical dip scale.
    pub dip_scale_y: f64,
    /// Rebound horizontal scale.
    pub rebound_scale_x: f64,
    /// Rebound vertical scale.
    pub rebound_scale_y: f64,
    /// Pressed horizontal scale.
    pub press_scale_x: f64,
    /// Pressed vertical scale.
    pub press_scale_y: f64,
    /// Pressed horizontal shift.
    pub press_shift_x: f64,
    /// Peak time in milliseconds.
    pub peak_time_ms: i32,
    /// Rebound time in milliseconds.
    pub rebound_time_ms: i32,
    /// Total duration in milliseconds.
    pub duration_ms: i32,
}

/// Packed ABI 2.1 quick-actions slide motion output (`52` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnQuickActionsSlideMotionOut {
    /// Results pane start X.
    pub results_from_x: f64,
    /// Results pane end X.
    pub results_to_x: f64,
    /// Quick-actions pane start X.
    pub actions_from_x: f64,
    /// Quick-actions pane end X.
    pub actions_to_x: f64,
    /// Per-item slide distance.
    pub item_slide_x: f64,
    /// Exit duration in milliseconds.
    pub exit_duration_ms: i32,
    /// Enter duration in milliseconds.
    pub enter_duration_ms: i32,
    /// Item stagger step in milliseconds.
    pub stagger_step_ms: i32,
}

/// Packed ABI 2.1 dust particle (`45` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnDustParticle {
    /// X coordinate in DIPs.
    pub x: f32,
    /// Y coordinate in DIPs.
    pub y: f32,
    /// X velocity in DIPs/s.
    pub vx: f32,
    /// Y velocity in DIPs/s.
    pub vy: f32,
    /// Base particle radius in DIPs.
    pub base_radius: f32,
    /// Current rendered radius in DIPs.
    pub radius: f32,
    /// Peak alpha `[0.0, 1.0]`.
    pub peak_alpha: f32,
    /// Current rendered alpha `[0.0, 1.0]`.
    pub alpha: f32,
    /// Normalized lifecycle phase `[0.0, 1.0]`.
    pub life: f32,
    /// Inverse lifetime in `1/s`.
    pub life_speed: f32,
    /// Twinkle phase in radians.
    pub twinkle_phase: f32,
    /// Palette tint index `0..3`.
    pub tint_index: u8,
}

const _: () = assert!(size_of::<VnProgressSpringState>() == 36);
const _: () = assert!(size_of::<VnVolumeHudLayoutOut>() == 24);
const _: () = assert!(size_of::<VnVolumeHudOverscrollOut>() == 32);
const _: () = assert!(size_of::<VnVolumeHudTransitionParamsOut>() == 112);
const _: () = assert!(size_of::<VnCategoryPillMotionOut>() == 68);
const _: () = assert!(size_of::<VnSettingsSwitchMotionOut>() == 76);
const _: () = assert!(size_of::<VnQuickActionsSlideMotionOut>() == 52);
const _: () = assert!(size_of::<VnDustParticle>() == 45);

fn packed_to_particle(p: VnDustParticle) -> DustParticle {
    DustParticle {
        x: p.x,
        y: p.y,
        vx: p.vx,
        vy: p.vy,
        base_radius: p.base_radius,
        radius: p.radius,
        peak_alpha: p.peak_alpha,
        alpha: p.alpha,
        life: p.life,
        life_speed: p.life_speed,
        twinkle_phase: p.twinkle_phase,
        tint_index: p.tint_index,
    }
}

fn particle_to_packed(p: DustParticle) -> VnDustParticle {
    VnDustParticle {
        x: p.x,
        y: p.y,
        vx: p.vx,
        vy: p.vy,
        base_radius: p.base_radius,
        radius: p.radius,
        peak_alpha: p.peak_alpha,
        alpha: p.alpha,
        life: p.life,
        life_speed: p.life_speed,
        twinkle_phase: p.twinkle_phase,
        tint_index: p.tint_index,
    }
}

// ---------------------------------------------------------------------------
// Bezier, Karaoke & Springs
// ---------------------------------------------------------------------------

/// Legacy ABI 2.1 bezier LUT generator (`vn_bezier_samples`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_bezier_samples(
    p1: f64,
    p2: f64,
    values: *mut f64,
    intervals: i32,
    capacity: i32,
) {
    let _ = ffi_guard(|| {
        if values.is_null() || intervals <= 0 || capacity <= intervals {
            return Err(VnStatus::InvalidArg);
        }
        let n_int = usize::try_from(intervals).map_err(|_| VnStatus::InvalidArg)?;
        // SAFETY: `values` non-null and `capacity > intervals`.
        let dst = unsafe { write_slice_mut(values, capacity) }?;
        bezier_samples(p1, p2, n_int, dst).map_err(|e| VnStatus::from(&e))
    });
}

/// Legacy ABI 2.1 karaoke progress evaluator (`vn_karaoke_progress`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_karaoke_progress(
    position: f64,
    starts: *const f64,
    ends: *const f64,
    progress: *mut f64,
    count: i32,
) {
    let _ = ffi_guard(|| {
        if count <= 0 || starts.is_null() || ends.is_null() || progress.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: All pointers checked non-null for `count > 0`.
        let s = unsafe { read_slice(starts, count) }?;
        // SAFETY: All pointers checked non-null for `count > 0`.
        let e = unsafe { read_slice(ends, count) }?;
        // SAFETY: Output checked non-null for `count > 0`.
        let dst = unsafe { write_slice_mut(progress, count) }?;
        karaoke_progress(position, s, e, dst).map_err(|err| VnStatus::from(&err))
    });
}

/// Legacy ABI 2.1 damped spring segment builder (`vn_damped_spring_build_segments`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_damped_spring_build_segments(
    damping_ratio: f64,
    out_coefficients: *mut f64,
    coefficient_count: i32,
) -> i32 {
    ffi_guard(|| {
        if out_coefficients.is_null() || coefficient_count <= 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_coefficients` checked non-null for `coefficient_count`.
        let dst = unsafe { write_slice_mut(out_coefficients, coefficient_count) }?;
        damped_spring_build_segments(damping_ratio, dst).map_err(|e| VnStatus::from(&e))
    })
}

/// Legacy ABI 2.1 progress spring frame stepper (`vn_progress_spring_step`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_progress_spring_step(
    state: *mut VnProgressSpringState,
    frame_seconds: f64,
    playback_rate: f64,
    elapsed_ms: f64,
    out_finished: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_finished.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_pod` checks `state` non-null and reads packed bytes unaligned.
        let s = unsafe { read_pod(state) }?;
        let mut core = ProgressSpringState {
            display_ratio: s.display_ratio,
            target_ratio: s.target_ratio,
            spring_target_ratio: s.spring_target_ratio,
            velocity: s.velocity,
            settle_frames: s.settle_frames,
        };
        let finished = progress_spring_step(&mut core, frame_seconds, playback_rate, elapsed_ms);
        let updated = VnProgressSpringState {
            display_ratio: core.display_ratio,
            target_ratio: core.target_ratio,
            spring_target_ratio: core.spring_target_ratio,
            velocity: core.velocity,
            settle_frames: core.settle_frames,
        };
        // SAFETY: `state` is non-null packed pointer; `write_unaligned` is safe.
        unsafe { write_pod(state, updated) }?;
        // SAFETY: `out_finished` checked non-null above.
        unsafe { ptr::write(out_finished, u8::from(finished)) };
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// AnimationMath ABI 2.1 Shims
// ---------------------------------------------------------------------------

/// Legacy ABI 2.1 volume fill width (`vn_animation_compute_volume_fill_width`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_animation_compute_volume_fill_width(
    width: f64,
    level: f64,
    out_fill_width: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if out_fill_width.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_fill_width` checked non-null.
        unsafe { ptr::write(out_fill_width, volume_fill_width(width, level)) };
        Ok(())
    })
}

/// Legacy ABI 2.1 pulse RGB color (`vn_animation_compute_update_pulse_rgb`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_animation_compute_update_pulse_rgb(
    elapsed_ms: f64,
    out_r: *mut u8,
    out_g: *mut u8,
    out_b: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_r.is_null() || out_g.is_null() || out_b.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let [r, g, b] = update_pulse_rgb(elapsed_ms);
        // SAFETY: Output pointers checked non-null above.
        unsafe {
            ptr::write(out_r, r);
            ptr::write(out_g, g);
            ptr::write(out_b, b);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 Volume HUD layout & tick states (`vn_animation_compute_volume_hud_state`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_animation_compute_volume_hud_state(
    volume: f64,
    muted: u8,
    tick_count: i32,
    track_width: f64,
    label_width: f64,
    min_left_x: f64,
    out_layout: *mut VnVolumeHudLayoutOut,
    out_tick_states: *mut u8,
    tick_cap: i32,
) -> i32 {
    ffi_guard(|| {
        if out_layout.is_null() || out_tick_states.is_null() || tick_cap < 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_tick_states` validated for `tick_cap`.
        let ticks = unsafe { write_slice_mut(out_tick_states, tick_cap) }?;
        let layout = volume_hud_state(
            &VolumeHudStateInput {
                volume,
                muted: muted != 0,
                tick_count,
                track_width,
                label_width,
                min_left_x,
            },
            ticks,
        )
        .map_err(|e| VnStatus::from(&e))?;
        let packed = VnVolumeHudLayoutOut {
            percentage: layout.percentage,
            active_ticks: layout.active_ticks,
            highlight_start_tick: layout.highlight_start_tick,
            icon_codepoint: layout.icon_codepoint,
            label_offset_x: layout.label_offset_x,
        };
        // SAFETY: `write_pod` handles packed unaligned pointer cleanly.
        unsafe { write_pod(out_layout, packed) }
    })
}

/// Legacy ABI 2.1 Volume HUD tick palette (`vn_animation_compute_volume_hud_palette`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_animation_compute_volume_hud_palette(
    tick_count: i32,
    active_ticks: i32,
    highlight_start_tick: i32,
    media_r: u8,
    media_g: u8,
    media_b: u8,
    has_media_tint: u8,
    out_argb: *mut u32,
    out_scale_y: *mut f64,
    tick_cap: i32,
) -> i32 {
    ffi_guard(|| {
        if out_argb.is_null() || out_scale_y.is_null() || tick_cap < 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Both slices non-null for `tick_cap`.
        let argb = unsafe { write_slice_mut(out_argb, tick_cap) }?;
        // SAFETY: Both slices non-null for `tick_cap`.
        let scale = unsafe { write_slice_mut(out_scale_y, tick_cap) }?;
        let _ = highlight_start_tick;
        let media_rgb = (has_media_tint != 0).then_some([media_r, media_g, media_b]);
        volume_hud_palette(
            &VolumeHudPaletteInput {
                tick_count,
                active_ticks,
                media_rgb,
            },
            argb,
            scale,
        )
        .map_err(|e| VnStatus::from(&e))
    })
}

/// Legacy ABI 2.1 Volume HUD overscroll spring (`vn_animation_compute_volume_overscroll_spring`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_animation_compute_volume_overscroll_spring(
    current_volume: f64,
    step_delta: f64,
    out_overscroll: *mut VnVolumeHudOverscrollOut,
) -> i32 {
    ffi_guard(|| {
        let o = volume_overscroll_spring(current_volume, step_delta);
        let packed = VnVolumeHudOverscrollOut {
            scale_x: o.scale_x,
            scale_y: o.scale_y,
            translate_x: o.translate_x,
            origin_x: o.origin_x,
        };
        // SAFETY: `write_pod` checks null and writes unaligned.
        unsafe { write_pod(out_overscroll, packed) }
    })
}

/// Legacy ABI 2.1 Volume HUD transition params (`vn_animation_compute_volume_hud_transition`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_animation_compute_volume_hud_transition(
    entering: u8,
    island_mode: u8,
    enable_blur: u8,
    collapsed_width: f64,
    collapsed_height: f64,
    collapsed_radius: f64,
    out_params: *mut VnVolumeHudTransitionParamsOut,
) -> i32 {
    ffi_guard(|| {
        let p = volume_hud_transition(&VolumeHudTransitionInput {
            entering: entering != 0,
            island_mode: island_mode != 0,
            enable_blur: enable_blur != 0,
            collapsed_width,
            collapsed_height,
            collapsed_radius,
        });
        let packed = VnVolumeHudTransitionParamsOut {
            hud_from_scale_x: p.hud_from_scale_x,
            hud_from_scale_y: p.hud_from_scale_y,
            hud_to_scale_x: p.hud_to_scale_x,
            hud_to_scale_y: p.hud_to_scale_y,
            hud_from_translate_y: p.hud_from_translate_y,
            hud_to_translate_y: p.hud_to_translate_y,
            hud_from_blur: p.hud_from_blur,
            hud_to_blur: p.hud_to_blur,
            media_to_scale: p.media_to_scale,
            media_to_blur: p.media_to_blur,
            target_width: p.target_width,
            target_height: p.target_height,
            target_corner_radius: p.target_corner_radius,
            morph_duration_ms: p.morph_duration_ms,
            fade_duration_ms: p.fade_duration_ms,
        };
        // SAFETY: `write_pod` checks null and writes unaligned.
        unsafe { write_pod(out_params, packed) }
    })
}

/// Legacy ABI 2.1 category pill motion (`vn_animation_compute_category_pill_motion`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_animation_compute_category_pill_motion(
    current_x: f64,
    current_width: f64,
    target_x: f64,
    target_width: f64,
    reduced_motion: u8,
    out_motion: *mut VnCategoryPillMotionOut,
) -> i32 {
    ffi_guard(|| {
        let out = category_pill_motion(&CategoryPillMotionInput {
            current_x,
            current_width,
            target_x,
            target_width,
            motion_mode: if reduced_motion != 0 {
                MotionMode::Reduced
            } else {
                MotionMode::Normal
            },
        })
        .map_err(|e| VnStatus::from(&e))?;
        let packed = VnCategoryPillMotionOut {
            start_scale_x: out.start_scale_x,
            peak_scale_x: out.peak_scale_x,
            settle_overshoot_scale_x: out.settle_overshoot_scale_x,
            dip_scale_y: out.dip_scale_y,
            rebound_scale_y: out.rebound_scale_y,
            content_pop_scale: out.content_pop_scale,
            glow_peak_opacity: out.glow_peak_opacity,
            peak_time_ms: out.peak_time_ms,
            settle_overshoot_time_ms: out.settle_overshoot_time_ms,
            duration_ms: out.duration_ms,
        };
        // SAFETY: `write_pod` checks null and writes unaligned.
        unsafe { write_pod(out_motion, packed) }
    })
}

/// Legacy ABI 2.1 settings switch motion (`vn_animation_compute_settings_switch_motion`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_animation_compute_settings_switch_motion(
    track_width: f64,
    thumb_width: f64,
    margin_x: f64,
    is_checked: u8,
    is_pressed: u8,
    reduced_motion: u8,
    out_motion: *mut VnSettingsSwitchMotionOut,
) -> i32 {
    ffi_guard(|| {
        let m = settings_switch_motion(&SettingsSwitchInput {
            track_width,
            thumb_width,
            margin_x,
            is_checked: is_checked != 0,
            is_pressed: is_pressed != 0,
            motion_mode: if reduced_motion != 0 {
                MotionMode::Reduced
            } else {
                MotionMode::Normal
            },
        });
        let packed = VnSettingsSwitchMotionOut {
            target_x: m.target_x,
            peak_scale_x: m.peak_scale_x,
            dip_scale_y: m.dip_scale_y,
            rebound_scale_x: m.rebound_scale_x,
            rebound_scale_y: m.rebound_scale_y,
            press_scale_x: m.press_scale_x,
            press_scale_y: m.press_scale_y,
            press_shift_x: m.press_shift_x,
            peak_time_ms: m.peak_time_ms,
            rebound_time_ms: m.rebound_time_ms,
            duration_ms: m.duration_ms,
        };
        // SAFETY: `write_pod` checks null and writes unaligned.
        unsafe { write_pod(out_motion, packed) }
    })
}

/// Legacy ABI 2.1 elastic slider overscroll (`vn_animation_compute_elastic_slider_overscroll`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_animation_compute_elastic_slider_overscroll(
    overflow_px: f64,
    usable_width: f64,
    reduced_motion: u8,
    out_scale_x: *mut f64,
    out_scale_y: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if out_scale_x.is_null() || out_scale_y.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let (sx, sy) = elastic_slider_overscroll(
            overflow_px,
            usable_width,
            if reduced_motion != 0 {
                MotionMode::Reduced
            } else {
                MotionMode::Normal
            },
        );
        // SAFETY: Output pointers checked non-null above.
        unsafe {
            ptr::write(out_scale_x, sx);
            ptr::write(out_scale_y, sy);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 quick-actions slide motion (`vn_animation_compute_spotlight_quick_actions_motion`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_animation_compute_spotlight_quick_actions_motion(
    entering: u8,
    viewport_width: f64,
    reduced_motion: u8,
    out_motion: *mut VnQuickActionsSlideMotionOut,
) -> i32 {
    ffi_guard(|| {
        let m = spotlight_quick_actions_motion(
            entering != 0,
            viewport_width,
            if reduced_motion != 0 {
                MotionMode::Reduced
            } else {
                MotionMode::Normal
            },
        );
        let packed = VnQuickActionsSlideMotionOut {
            results_from_x: m.results_from_x,
            results_to_x: m.results_to_x,
            actions_from_x: m.actions_from_x,
            actions_to_x: m.actions_to_x,
            item_slide_x: m.item_slide_x,
            exit_duration_ms: m.exit_duration_ms,
            enter_duration_ms: m.enter_duration_ms,
            stagger_step_ms: m.stagger_step_ms,
        };
        // SAFETY: `write_pod` checks null and writes unaligned.
        unsafe { write_pod(out_motion, packed) }
    })
}

// ---------------------------------------------------------------------------
// Dust Particles ABI 2.1 Shims
// ---------------------------------------------------------------------------

/// Legacy ABI 2.1 dust particle initializer (`vn_dust_particles_init`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_dust_particles_init(
    particles: *mut VnDustParticle,
    capacity: i32,
    width: f64,
    height: f64,
    io_rng_state: *mut u32,
    io_r2_sequence: *mut i32,
    out_active_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if particles.is_null()
            || capacity <= 0
            || io_rng_state.is_null()
            || io_r2_sequence.is_null()
            || out_active_count.is_null()
        {
            return Err(VnStatus::InvalidArg);
        }
        let cap = usize::try_from(capacity).map_err(|_| VnStatus::InvalidArg)?;
        let mut buf = [DustParticle::default(); MAX_PARTICLES];
        let init_len = cap.min(MAX_PARTICLES);
        // SAFETY: `io_rng_state` and `io_r2_sequence` validated non-null.
        let mut state = unsafe {
            DustRngState {
                rng_state: ptr::read(io_rng_state),
                r2_sequence: ptr::read(io_r2_sequence),
            }
        };
        let active = dust_particles_init(&mut buf[..init_len], width, height, &mut state)
            .map_err(|e| VnStatus::from(&e))?;
        for (idx, p) in buf[..active].iter().enumerate() {
            // SAFETY: `particles` has `cap >= active` elements; `write_unaligned` handles `Pack = 1`.
            unsafe { particles.add(idx).write_unaligned(particle_to_packed(*p)) };
        }
        let active_i32 = i32::try_from(active).map_err(|_| VnStatus::LimitExceeded)?;
        // SAFETY: Output pointers validated non-null above.
        unsafe {
            ptr::write(io_rng_state, state.rng_state);
            ptr::write(io_r2_sequence, state.r2_sequence);
            ptr::write(out_active_count, active_i32);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 dust particle frame step (`vn_dust_particles_step`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_dust_particles_step(
    particles: *mut VnDustParticle,
    active_count: i32,
    width: f64,
    height: f64,
    dt: f32,
    is_dissolving: u8,
    dissolve_progress: f64,
    reform_progress: f64,
    io_rng_state: *mut u32,
    io_r2_sequence: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if active_count < 0 || io_rng_state.is_null() || io_r2_sequence.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        if active_count == 0 {
            return Ok(());
        }
        if particles.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let count = usize::try_from(active_count).map_err(|_| VnStatus::InvalidArg)?;
        let input = DustStepInput {
            width,
            height,
            dt,
            is_dissolving: is_dissolving != 0,
            dissolve_progress,
            reform_progress,
        };
        // SAFETY: `particles` valid for `count` packed items; RNG pointers non-null.
        unsafe { step_dust_packed_slice(particles, count, &input, (io_rng_state, io_r2_sequence)) };
        Ok(())
    })
}

/// # Safety
/// Caller guarantees `particles` has at least `offset + dst.len()` valid packed items.
unsafe fn load_packed_particles(
    particles: *const VnDustParticle,
    offset: usize,
    dst: &mut [DustParticle],
) {
    for (i, slot) in dst.iter_mut().enumerate() {
        // SAFETY: `particles` valid for `offset + i` packed elements.
        *slot = packed_to_particle(unsafe { particles.add(offset + i).read_unaligned() });
    }
}

/// # Safety
/// Caller guarantees `particles` has at least `offset + src.len()` writable packed items.
unsafe fn store_packed_particles(
    particles: *mut VnDustParticle,
    offset: usize,
    src: &[DustParticle],
) {
    for (i, p) in src.iter().enumerate() {
        // SAFETY: `particles` valid for `offset + i` packed elements.
        unsafe {
            particles
                .add(offset + i)
                .write_unaligned(particle_to_packed(*p));
        }
    }
}

/// # Safety
/// Caller must ensure `particles` holds `count` elements and `rng_ptrs` are valid non-null pointers.
unsafe fn step_dust_packed_slice(
    particles: *mut VnDustParticle,
    count: usize,
    input: &DustStepInput,
    rng_ptrs: (*mut u32, *mut i32),
) {
    let (io_rng_state, io_r2_sequence) = rng_ptrs;
    let mut buf = [DustParticle::default(); MAX_PARTICLES];
    // SAFETY: Caller guarantees RNG pointers are non-null and aligned.
    let mut state = unsafe {
        DustRngState {
            rng_state: ptr::read(io_rng_state),
            r2_sequence: ptr::read(io_r2_sequence),
        }
    };
    let mut offset = 0usize;
    while offset < count {
        let chunk = (count - offset).min(MAX_PARTICLES);
        // SAFETY: `particles` valid for `offset + chunk <= count`.
        unsafe { load_packed_particles(particles, offset, &mut buf[..chunk]) };
        dust_particles_step(&mut buf[..chunk], input, &mut state);
        // SAFETY: `particles` valid for `offset + chunk <= count`.
        unsafe { store_packed_particles(particles, offset, &buf[..chunk]) };
        offset += chunk;
    }
    // SAFETY: Caller guarantees RNG pointers are non-null and aligned.
    unsafe {
        ptr::write(io_rng_state, state.rng_state);
        ptr::write(io_r2_sequence, state.r2_sequence);
    }
}

/// Legacy ABI 2.1 dust particle dissolve impulse (`vn_dust_particles_dissolve_impulse`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_dust_particles_dissolve_impulse(
    particles: *mut VnDustParticle,
    active_count: i32,
    width: f64,
    height: f64,
    origin_x: f32,
    origin_y: f32,
    io_rng_state: *mut u32,
) -> i32 {
    ffi_guard(|| {
        if active_count < 0 || io_rng_state.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        if active_count == 0 {
            return Ok(());
        }
        let count = usize::try_from(active_count).map_err(|_| VnStatus::InvalidArg)?;
        if particles.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `particles` valid for `count` packed items; `io_rng_state` checked non-null.
        unsafe {
            dissolve_impulse_packed_chunks(
                (particles, count),
                (width, height),
                (origin_x, origin_y),
                io_rng_state,
            );
        }
        Ok(())
    })
}

/// # Safety
/// Caller ensures `particles` holds `count` elements and `io_rng_state` is valid non-null.
unsafe fn dissolve_impulse_packed_chunks(
    target: (*mut VnDustParticle, usize),
    bounds: (f64, f64),
    origin: (f32, f32),
    io_rng_state: *mut u32,
) {
    let (particles, count) = target;
    let mut buf = [DustParticle::default(); MAX_PARTICLES];
    // SAFETY: `io_rng_state` checked non-null by caller.
    let mut rng = unsafe { ptr::read(io_rng_state) };
    let mut offset = 0usize;
    while offset < count {
        let chunk = (count - offset).min(MAX_PARTICLES);
        // SAFETY: `particles` valid for `offset + chunk <= count`.
        unsafe { load_packed_particles(particles, offset, &mut buf[..chunk]) };
        dust_particles_dissolve_impulse(&mut buf[..chunk], bounds, origin, &mut rng);
        // SAFETY: `particles` valid for `offset + chunk <= count`.
        unsafe { store_packed_particles(particles, offset, &buf[..chunk]) };
        offset += chunk;
    }
    // SAFETY: `io_rng_state` checked non-null by caller.
    unsafe { ptr::write(io_rng_state, rng) };
}

// ---------------------------------------------------------------------------
// Morph, Clipboard & Visualizer ABI 2.1 Shims
// ---------------------------------------------------------------------------

/// Legacy ABI 2.1 icon contour sampler (`vn_morph_settings_icon_sample_contour`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_morph_settings_icon_sample_contour(
    raw_xy: *const f64,
    raw_point_count: i32,
    matrix6: *const f64,
    is_closed: u8,
    sample_count: i32,
    out_sampled_xy: *mut f64,
    out_cap_doubles: i32,
    out_center_x: *mut f64,
    out_center_y: *mut f64,
    out_min_x: *mut f64,
    out_bbox_area: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if out_sampled_xy.is_null()
            || out_center_x.is_null()
            || out_center_y.is_null()
            || out_min_x.is_null()
            || out_bbox_area.is_null()
            || out_cap_doubles < 0
        {
            return Err(VnStatus::InvalidArg);
        }
        let n_samples = usize::try_from(sample_count).map_err(|_| VnStatus::InvalidArg)?;
        let raw_doubles = raw_point_count.checked_mul(2).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: Input/output buffers and optional `matrix6` validated for the specified lengths.
        let stats = unsafe {
            let raw_slice = read_slice(raw_xy, raw_doubles)?;
            let mat = super::read_opt_matrix6(matrix6);
            let out_xy = write_slice_mut(out_sampled_xy, out_cap_doubles)?;
            let input = MorphSampleInput {
                raw_xy: raw_slice,
                matrix6: mat,
                is_closed: is_closed != 0,
                sample_count: n_samples,
            };
            morph_sample_contour(&input, out_xy).map_err(|e| VnStatus::from(&e))?
        };
        // SAFETY: All four scalar out pointers checked non-null above.
        unsafe {
            ptr::write(out_center_x, stats.center_x);
            ptr::write(out_center_y, stats.center_y);
            ptr::write(out_min_x, stats.min_x);
            ptr::write(out_bbox_area, stats.bbox_area);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 morph point interpolator (`vn_morph_settings_icon_compute_points`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_morph_settings_icon_compute_points(
    from_xy: *const f64,
    from_point_count: i32,
    to_xy: *const f64,
    to_point_count: i32,
    center_x: f64,
    center_y: f64,
    progress: f64,
    sample_count: i32,
    out_xy: *mut f64,
    out_cap_doubles: i32,
    out_point_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_xy.is_null() || out_point_count.is_null() || sample_count <= 0 || out_cap_doubles < 0
        {
            return Err(VnStatus::InvalidArg);
        }
        let n_samples = usize::try_from(sample_count).map_err(|_| VnStatus::InvalidArg)?;
        // SAFETY: Optional input slices and output buffer validated by lengths.
        let (from_slice, to_slice, dst) = unsafe {
            (
                super::read_opt_xy_points(from_xy, from_point_count)?,
                super::read_opt_xy_points(to_xy, to_point_count)?,
                write_slice_mut(out_xy, out_cap_doubles)?,
            )
        };
        let written = morph_compute_points(
            &MorphComputeInput {
                from_xy: from_slice,
                to_xy: to_slice,
                center: (center_x, center_y),
                progress,
                sample_count: n_samples,
            },
            dst,
        )
        .map_err(|e| VnStatus::from(&e))?;
        let written_i32 = i32::try_from(written).map_err(|_| VnStatus::LimitExceeded)?;
        // SAFETY: `out_point_count` checked non-null.
        unsafe { ptr::write(out_point_count, written_i32) };
        Ok(())
    })
}

/// Legacy ABI 2.1 clipboard stagger (`vn_clipboard_motion_compute_stagger`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_clipboard_motion_compute_stagger(
    candidate_indices: *const i32,
    count: i32,
    base_delay_ms: i32,
    out_sorted_positions: *mut i32,
    out_delays_ms: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if count < 0 {
            return Err(VnStatus::InvalidArg);
        }
        if count == 0 {
            return Ok(());
        }
        if candidate_indices.is_null() || out_sorted_positions.is_null() || out_delays_ms.is_null()
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: All 3 buffers checked non-null for `count`.
        let indices = unsafe { read_slice(candidate_indices, count) }?;
        // SAFETY: Output checked non-null for `count`.
        let sorted = unsafe { write_slice_mut(out_sorted_positions, count) }?;
        // SAFETY: Output checked non-null for `count`.
        let delays = unsafe { write_slice_mut(out_delays_ms, count) }?;
        clipboard_motion_compute_stagger(indices, base_delay_ms, sorted, delays)
            .map_err(|e| VnStatus::from(&e))
    })
}

/// Legacy ABI 2.1 clipboard card delay (`vn_clipboard_motion_card_delay`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_clipboard_motion_card_delay(
    item_index: i32,
    animated_count: i32,
    base_delay_ms: i32,
    out_delay_ms: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_delay_ms.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let delay = clipboard_motion_card_delay(item_index, animated_count, base_delay_ms);
        // SAFETY: `out_delay_ms` checked non-null.
        unsafe { ptr::write(out_delay_ms, delay) };
        Ok(())
    })
}

/// Legacy ABI 2.1 clipboard reflow offset (`vn_clipboard_motion_compute_reflow_offset`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_clipboard_motion_compute_reflow_offset(
    origin_x: f64,
    rendered_offset_x: f64,
    scroll_offset: f64,
    previous_x: f64,
    has_previous_layout: u8,
    previous_layout_x: f64,
    same_transform: u8,
    out_layout_x: *mut f64,
    out_offset_x: *mut f64,
    out_should_animate: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_layout_x.is_null() || out_offset_x.is_null() || out_should_animate.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let reflow = clipboard_motion_compute_reflow_offset(&ClipboardReflowInput {
            origin_x,
            rendered_offset_x,
            scroll_offset,
            previous_x,
            has_previous_layout: has_previous_layout != 0,
            previous_layout_x,
            same_transform: same_transform != 0,
        });
        // SAFETY: Output pointers checked non-null above.
        unsafe {
            ptr::write(out_layout_x, reflow.layout_x);
            ptr::write(out_offset_x, reflow.offset_x);
            ptr::write(out_should_animate, u8::from(reflow.should_animate));
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 visualizer bar layout & opacities (`vn_visualizer_step_bars`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_visualizer_step_bars(
    current_heights: *const f64,
    smoothed_heights: *const f64,
    draw_heights: *const f64,
    bar_count: i32,
    width: f64,
    height: f64,
    dpi_scale_x: f64,
    dpi_scale_y: f64,
    current_opacity: f64,
    icon_mix: f64,
    out_bar_rects_xywh: *mut f64,
    out_rects_cap_doubles: i32,
    out_corner_radius: *mut f64,
    out_frame_opacity: *mut f64,
    out_morph_opacity: *mut f64,
    out_bars_opacity: *mut f64,
    out_draw_settled: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let req = super::VnVisualizerStepRequest {
            current_heights,
            smoothed_heights,
            draw_heights,
            width,
            height,
            dpi_scale_x,
            dpi_scale_y,
            current_opacity,
            icon_mix,
            bar_count,
            pad0: 0,
        };
        if out_rects_cap_doubles < 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Array pointers inside `req` and `out_bar_rects_xywh` validated by count/capacity.
        let out = unsafe {
            super::run_visualizer_step_v2(&req, out_bar_rects_xywh, out_rects_cap_doubles)
        }?;
        // SAFETY: Each optional scalar pointer is written only when non-null.
        unsafe {
            write_opt_scalar(out_corner_radius, out.corner_radius);
            write_opt_scalar(out_frame_opacity, out.frame_opacity);
            write_opt_scalar(out_morph_opacity, out.morph_opacity);
            write_opt_scalar(out_bars_opacity, out.bars_opacity);
            write_opt_scalar(out_draw_settled, out.draw_settled);
        }
        Ok(())
    })
}

#[inline]
unsafe fn write_opt_scalar<T>(dst: *mut T, value: T) {
    if !dst.is_null() {
        // SAFETY: Caller guarantees `dst` is valid for aligned writes when non-null.
        unsafe { ptr::write(dst, value) };
    }
}

/// Legacy ABI 2.1 visualizer morph quads (`vn_visualizer_compute_morph_quads`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_visualizer_compute_morph_quads(
    bar_rects_xywh: *const f64,
    bar_count: i32,
    width: f64,
    height: f64,
    play_mix: f64,
    check_mix: f64,
    icon_mix: f64,
    out_quad_points_xy: *mut f64,
    out_cap_doubles: i32,
) -> i32 {
    ffi_guard(|| {
        let count = usize::try_from(bar_count).map_err(|_| VnStatus::InvalidArg)?;
        if count == 0
            || bar_rects_xywh.is_null()
            || out_quad_points_xy.is_null()
            || out_cap_doubles < 0
        {
            return Err(VnStatus::InvalidArg);
        }
        let rect_len = bar_count.checked_mul(4).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: Input buffer checked non-null for `rect_len`.
        let rects = unsafe { read_slice(bar_rects_xywh, rect_len) }?;
        // SAFETY: Output buffer checked non-null for `out_cap_doubles`.
        let quads = unsafe { write_slice_mut(out_quad_points_xy, out_cap_doubles) }?;
        visualizer_compute_morph_quads(
            &VisualizerMorphInput {
                bar_count: count,
                width,
                height,
                play_mix,
                check_mix,
                icon_mix,
            },
            rects,
            quads,
        )
        .map_err(|e| VnStatus::from(&e))
    })
}
