//! ABI 2.2 naturally-aligned `_v2` and `_utf8` FFI exports for `UiMotionAndParticles`,
//! `AnimationMath`, `WordClock`, and control math kernels.

use std::{ptr, slice};

use vnotch_core::foundation::controls::{
    ClockTickSegment, ElasticSliderLayoutInput, ElasticSliderMouseInput, ProgressInterpolateInput,
    WordClockInput, analog_clock_calculate_face_radius, analog_clock_compute_hand_angles,
    analog_clock_compute_ticks, elastic_slider_compute_indicator_layout,
    elastic_slider_compute_metrics, elastic_slider_eval_mouse, highlighted_text_fill_mask_utf8,
    progress_format_time, progress_interpolate_ticks, word_clock_format_time,
};
use vnotch_core::foundation::math::{
    CategoryPillMotionInput, ClipboardReflowInput, MenuNavStepInput, MenuSurfaceMotionState,
    MorphComputeInput, MorphSampleInput, MotionMode, NavHoverSpringState, NavHoverStepInput,
    NavPillSpringState, ProgressSpringState, SettingsSwitchInput, VolumeHudPaletteInput,
    VolumeHudStateInput, VolumeHudTransitionInput, category_pill_motion,
    clipboard_motion_card_delay, clipboard_motion_compute_reflow_offset,
    clipboard_motion_compute_stagger, damped_spring_build_segments, elastic_slider_overscroll,
    morph_compute_points, morph_sample_contour, progress_spring_step, settings_switch_motion,
    spotlight_quick_actions_motion, step_menu_highlight, step_menu_surface, step_nav_hover,
    step_nav_pill, update_pulse_rgb, volume_fill_width, volume_hud_palette, volume_hud_state,
    volume_hud_transition, volume_overscroll_spring,
};
use vnotch_core::foundation::particles::{
    DustParticle, DustRasterSurface, DustRngState, DustStepInput, MAX_PARTICLES,
    dust_particles_dissolve_impulse, dust_particles_init, dust_particles_rasterize_pbgra32,
    dust_particles_step,
};
use vnotch_core::platform::{
    ProgressiveBlurCascadeInput, ProgressiveBlurStep, SmoothScrollInput,
    compute_progressive_blur_cascade, smooth_scroll_step,
};

use super::{read_pod, read_slice, read_utf8, write_pod, write_slice_mut, write_utf8_exact};
use crate::abi::{VnStatus, ffi_guard};

// ---------------------------------------------------------------------------
// ABI 2.2 PODs & Compile-Time Size Assertions
// ---------------------------------------------------------------------------

/// Naturally aligned particle POD for ABI 2.2 (`size_of == 48`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnDustParticleV2 {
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
    /// Explicit tail alignment padding.
    pub reserved: [u8; 3],
}

/// Request POD for `vn_dust_init_v2` (`size_of == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnDustInitRequest {
    /// Container width in DIPs.
    pub width: f64,
    /// Container height in DIPs.
    pub height: f64,
    /// Persistent xorshift32 RNG state (`0` falls back to `1`).
    pub rng_state: u32,
    /// Persistent Halton/R2 sequence cursor.
    pub r2_sequence: i32,
}

/// Request POD for `vn_dust_step_frame_v2` (`size_of == 72`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnDustStepRequest {
    /// Container width in DIPs.
    pub width: f64,
    /// Container height in DIPs.
    pub height: f64,
    /// Frame delta time in seconds.
    pub dt: f64,
    /// Animation speed multiplier.
    pub speed: f64,
    /// Target container opacity `[0.0, 1.0]`.
    pub opacity: f64,
    /// Dissolve burst origin X.
    pub burst_x: f64,
    /// Dissolve burst origin Y.
    pub burst_y: f64,
    /// Dissolve burst impulse strength.
    pub burst_strength: f32,
    /// Persistent xorshift32 RNG state.
    pub rng_state: u32,
    /// Persistent Halton/R2 sequence cursor.
    pub r2_sequence: i32,
    /// Bitflags (`bit0=apply_burst, bit1=reduced_motion`).
    pub flags: u16,
    /// Non-zero when particles are dissolving outward (`0` during normal/reform ticks even if `opacity == 0`).
    pub is_dissolving: u8,
    /// Explicit tail alignment padding (`0`).
    pub reserved: u8,
}

/// Request POD for `vn_dust_rasterize_pbgra32_v2` (`size_of == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnDustRasterizeRequest {
    /// Target `WriteableBitmap.BackBuffer` (`PBGRA32` `u32` pixels).
    pub pixel_buffer: *mut u32,
    /// Target width in device pixels.
    pub pixel_width: i32,
    /// Target height in device pixels.
    pub pixel_height: i32,
    /// Target stride in `u32` pixels (`BackBufferStride / 4`).
    pub stride_pixels: i32,
    /// DPI scale factor (`device_pixels / dips`).
    pub dpi_scale: f32,
}
const _: () = assert!(size_of::<VnDustRasterizeRequest>() == 24);

/// Naturally aligned progress-bar spring state for ABI 2.2 (`size_of == 56`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnProgressSpringStateV2 {
    /// Current rendered progress ratio.
    pub display_ratio: f64,
    /// Authoritative target progress ratio.
    pub target_ratio: f64,
    /// Filtered spring target ratio.
    pub spring_target_ratio: f64,
    /// Current spring velocity.
    pub velocity: f64,
    /// Playback speed multiplier (`<= 0` falls back to `1.0`).
    pub playback_rate: f64,
    /// Elapsed animation time in milliseconds (`> 2000` snaps to target).
    pub elapsed_ms: f64,
    /// Consecutive settled frames count.
    pub settle_frames: i32,
    /// Explicit tail alignment padding.
    pub pad0: i32,
}

/// Request POD for `vn_animation_compute_category_pill_motion_v2` (`size_of == 40`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnCategoryPillMotionRequest {
    /// Current pill X offset.
    pub current_x: f64,
    /// Current pill width.
    pub current_width: f64,
    /// Target pill X offset.
    pub target_x: f64,
    /// Target pill width.
    pub target_width: f64,
    /// Non-zero when reduced motion is enabled.
    pub reduced_motion: u8,
    /// Explicit tail alignment padding.
    pub reserved: [u8; 7],
}

/// Output POD for `vn_animation_compute_category_pill_motion_v2` (`size_of == 72`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnCategoryPillMotionOutV2 {
    /// Initial horizontal scale.
    pub start_scale_x: f64,
    /// Peak stretch horizontal scale.
    pub peak_scale_x: f64,
    /// Settle overshoot horizontal scale.
    pub settle_overshoot_scale_x: f64,
    /// Vertical compression scale.
    pub dip_scale_y: f64,
    /// Rebound vertical scale.
    pub rebound_scale_y: f64,
    /// Content pop scale.
    pub content_pop_scale: f64,
    /// Peak glow opacity.
    pub glow_peak_opacity: f64,
    /// Peak timestamp in ms.
    pub peak_time_ms: i32,
    /// Settle overshoot timestamp in ms.
    pub settle_overshoot_time_ms: i32,
    /// Total animation duration in ms.
    pub duration_ms: i32,
    /// Explicit tail alignment padding.
    pub pad0: i32,
}

/// Request POD for `vn_word_clock_format_v2` (`size_of == 48`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnWordClockFormatRequest {
    /// Language code UTF-8 pointer.
    pub lang_utf8: *const u8,
    /// Prefix string UTF-8 pointer.
    pub prefix_utf8: *const u8,
    /// O'clock suffix UTF-8 pointer.
    pub oclock_utf8: *const u8,
    /// Language code byte length.
    pub lang_len: u32,
    /// Prefix byte length.
    pub prefix_len: u32,
    /// O'clock suffix byte length.
    pub oclock_len: u32,
    /// Hour `0..=23`.
    pub hour24: i32,
    /// Minute `0..=59`.
    pub minute: i32,
    /// Explicit tail alignment padding.
    pub pad0: u32,
}

/// Request POD for `vn_damped_spring_build_segments_v2` (`size_of == 16`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnDampedSpringRequest {
    /// Spring damping ratio in `(0.0, 1.0]`.
    pub damping_ratio: f64,
    /// Number of `f64` coefficients (`4 * segments`).
    pub coefficient_count: i32,
    /// Explicit tail alignment padding.
    pub pad0: i32,
}

/// Request POD for `vn_animation_compute_volume_hud_state_v2` (`size_of == 40`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnVolumeHudStateRequest {
    /// Normalized volume `[0.0, 1.0]`.
    pub volume: f64,
    /// Track width in DIPs.
    pub track_width: f64,
    /// Label width in DIPs.
    pub label_width: f64,
    /// Minimum left X offset.
    pub min_left_x: f64,
    /// Total number of tick segments.
    pub tick_count: i32,
    /// Non-zero when muted.
    pub muted: u8,
    /// Explicit tail alignment padding.
    pub reserved: [u8; 3],
}

/// Output POD for `vn_animation_compute_volume_hud_state_v2` (`size_of == 32`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnVolumeHudLayoutOutV2 {
    /// Rounded percentage `0..=100`.
    pub percentage: i32,
    /// Active lit ticks count.
    pub active_ticks: i32,
    /// Highlight tail start index.
    pub highlight_start_tick: i32,
    /// Segoe Fluent icon codepoint.
    pub icon_codepoint: i32,
    /// Label X offset in DIPs.
    pub label_offset_x: f64,
    /// Explicit tail alignment padding.
    pub pad0: [u8; 8],
}

/// Request POD for `vn_animation_compute_volume_hud_palette_v2` (`size_of == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnVolumeHudPaletteRequest {
    /// Total number of ticks.
    pub tick_count: i32,
    /// Active lit ticks count.
    pub active_ticks: i32,
    /// Highlight tail start index.
    pub highlight_start_tick: i32,
    /// Media tint red channel.
    pub media_r: u8,
    /// Media tint green channel.
    pub media_g: u8,
    /// Media tint blue channel.
    pub media_b: u8,
    /// Non-zero when media tint is present.
    pub has_media_tint: u8,
    /// Explicit tail alignment padding.
    pub reserved: [u8; 8],
}

/// Request POD for `vn_animation_compute_volume_hud_transition_v2` (`size_of == 32`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnVolumeHudTransitionRequest {
    /// Collapsed pill width in DIPs.
    pub collapsed_width: f64,
    /// Collapsed pill height in DIPs.
    pub collapsed_height: f64,
    /// Collapsed pill corner radius.
    pub collapsed_radius: f64,
    /// Non-zero if entering HUD.
    pub entering: u8,
    /// Non-zero if in island mode.
    pub island_mode: u8,
    /// Non-zero if blur transitions enabled.
    pub enable_blur: u8,
    /// Explicit tail alignment padding.
    pub reserved: [u8; 5],
}

/// Output POD for `vn_animation_compute_volume_hud_transition_v2` (`size_of == 112`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnVolumeHudTransitionOutV2 {
    /// Starting HUD horizontal scale.
    pub hud_from_scale_x: f64,
    /// Starting HUD vertical scale.
    pub hud_from_scale_y: f64,
    /// Ending HUD horizontal scale.
    pub hud_to_scale_x: f64,
    /// Ending HUD vertical scale.
    pub hud_to_scale_y: f64,
    /// Starting HUD Y translation.
    pub hud_from_translate_y: f64,
    /// Ending HUD Y translation.
    pub hud_to_translate_y: f64,
    /// Starting HUD blur radius.
    pub hud_from_blur: f64,
    /// Ending HUD blur radius.
    pub hud_to_blur: f64,
    /// Underlying media scale.
    pub media_to_scale: f64,
    /// Underlying media blur radius.
    pub media_to_blur: f64,
    /// Target HUD width.
    pub target_width: f64,
    /// Target HUD height.
    pub target_height: f64,
    /// Target HUD corner radius.
    pub target_corner_radius: f64,
    /// Morph duration in ms.
    pub morph_duration_ms: i32,
    /// Fade duration in ms.
    pub fade_duration_ms: i32,
}

/// Request POD for `vn_animation_compute_settings_switch_motion_v2` (`size_of == 32`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnSettingsSwitchRequest {
    /// Track width in DIPs.
    pub track_width: f64,
    /// Thumb width in DIPs.
    pub thumb_width: f64,
    /// Horizontal inner margin in DIPs.
    pub margin_x: f64,
    /// Non-zero when checked.
    pub is_checked: u8,
    /// Non-zero when pressed.
    pub is_pressed: u8,
    /// Non-zero when reduced motion is enabled.
    pub reduced_motion: u8,
    /// Explicit tail alignment padding.
    pub reserved: [u8; 5],
}

/// Output POD for `vn_animation_compute_settings_switch_motion_v2` (`size_of == 80`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnSettingsSwitchMotionOutV2 {
    /// Target thumb X offset.
    pub target_x: f64,
    /// Peak stretch horizontal scale.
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
    /// Peak timestamp in ms.
    pub peak_time_ms: i32,
    /// Rebound timestamp in ms.
    pub rebound_time_ms: i32,
    /// Total duration in ms.
    pub duration_ms: i32,
    /// Explicit tail alignment padding.
    pub pad0: i32,
}

/// Request POD for `vn_animation_compute_spotlight_quick_actions_motion_v2` (`size_of == 16`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnSpotlightQuickActionsRequest {
    /// Spotlight viewport width in DIPs.
    pub viewport_width: f64,
    /// Non-zero when entering quick actions.
    pub entering: u8,
    /// Non-zero when reduced motion is enabled.
    pub reduced_motion: u8,
    /// Explicit tail alignment padding.
    pub reserved: [u8; 6],
}

/// Output POD for `vn_animation_compute_spotlight_quick_actions_motion_v2` (`size_of == 56`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnQuickActionsSlideMotionOutV2 {
    /// Results pane start X.
    pub results_from_x: f64,
    /// Results pane end X.
    pub results_to_x: f64,
    /// Quick-actions pane start X.
    pub actions_from_x: f64,
    /// Quick-actions pane end X.
    pub actions_to_x: f64,
    /// Per-item horizontal slide.
    pub item_slide_x: f64,
    /// Exit duration in ms.
    pub exit_duration_ms: i32,
    /// Enter duration in ms.
    pub enter_duration_ms: i32,
    /// Stagger delay step in ms.
    pub stagger_step_ms: i32,
    /// Explicit tail alignment padding.
    pub pad0: i32,
}

/// Request POD for `vn_morph_settings_icon_sample_contour_v2` (`size_of == 32`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnMorphSampleContourRequest {
    /// Interleaved `[x, y, ...]` source vertex coordinates.
    pub raw_xy: *const f64,
    /// Optional 6-element affine transform matrix (`nullable`).
    pub matrix6: *const f64,
    /// Number of input vertices.
    pub raw_point_count: i32,
    /// Desired resampled point count.
    pub sample_count: i32,
    /// Non-zero if polyline is closed.
    pub is_closed: u8,
    /// Explicit tail alignment padding.
    pub reserved: [u8; 7],
}

/// Output POD for `vn_morph_settings_icon_sample_contour_v2` (`size_of == 32`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnSampledContourStatsOut {
    /// Mean X coordinate.
    pub center_x: f64,
    /// Mean Y coordinate.
    pub center_y: f64,
    /// Minimum X coordinate.
    pub min_x: f64,
    /// Bounding box area.
    pub bbox_area: f64,
}

/// Request POD for `vn_morph_settings_icon_compute_points_v2` (`size_of == 56`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnMorphComputePointsRequest {
    /// Optional source contour `[x, y, ...]`.
    pub from_xy: *const f64,
    /// Optional destination contour `[x, y, ...]`.
    pub to_xy: *const f64,
    /// Fallback center X.
    pub center_x: f64,
    /// Fallback center Y.
    pub center_y: f64,
    /// Morph progress `[0.0, 1.0]`.
    pub progress: f64,
    /// Point count in `from_xy`.
    pub from_point_count: i32,
    /// Point count in `to_xy`.
    pub to_point_count: i32,
    /// Target resampled point count (`> 0`).
    pub sample_count: i32,
    /// Explicit tail alignment padding (`0`).
    pub pad0: i32,
}

/// Request POD for `vn_clipboard_motion_stagger_v2` (`size_of == 16`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnClipboardStaggerRequest {
    /// Candidate indices array pointer.
    pub candidate_indices: *const i32,
    /// Number of items.
    pub count: i32,
    /// Base delay in ms.
    pub base_delay_ms: i32,
}

/// Request POD for `vn_clipboard_motion_reflow_v2` (`size_of == 48`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnClipboardReflowRequest {
    /// Card origin X.
    pub origin_x: f64,
    /// Rendered horizontal offset.
    pub rendered_offset_x: f64,
    /// Current scroll offset.
    pub scroll_offset: f64,
    /// Previous visual X.
    pub previous_x: f64,
    /// Previous logical layout X.
    pub previous_layout_x: f64,
    /// Non-zero if previous layout exists.
    pub has_previous_layout: u8,
    /// Non-zero if transform is unchanged.
    pub same_transform: u8,
    /// Explicit tail alignment padding.
    pub reserved: [u8; 6],
}

/// Output POD for `vn_clipboard_motion_reflow_v2` (`size_of == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnClipboardReflowOut {
    /// Logical layout X.
    pub layout_x: f64,
    /// Horizontal animation offset.
    pub offset_x: f64,
    /// Non-zero if reflow should animate.
    pub should_animate: u8,
    /// Explicit tail alignment padding.
    pub reserved: [u8; 7],
}

/// Request POD for `vn_analog_clock_compute_ticks_v2` (`size_of == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnAnalogClockTicksRequest {
    /// Clock face center X.
    pub center_x: f64,
    /// Clock face center Y.
    pub center_y: f64,
    /// Clock face radius.
    pub radius: f64,
}

/// Naturally aligned clock tick segment POD (`size_of == 40`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnClockTickSegmentV2 {
    /// Inner endpoint X.
    pub x1: f64,
    /// Inner endpoint Y.
    pub y1: f64,
    /// Outer endpoint X.
    pub x2: f64,
    /// Outer endpoint Y.
    pub y2: f64,
    /// Non-zero for 12-hour major ticks.
    pub is_major: u8,
    /// Explicit tail alignment padding.
    pub reserved: [u8; 7],
}

/// Request POD for `vn_elastic_slider_eval_mouse_v2` (`size_of == 48`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnElasticSliderEvalRequest {
    /// Cursor X coordinate.
    pub mouse_x: f64,
    /// Slider width in DIPs.
    pub width: f64,
    /// Track edge padding in DIPs.
    pub track_edge_pad: f64,
    /// Minimum slider value.
    pub min_val: f64,
    /// Maximum slider value.
    pub max_val: f64,
    /// Tick frequency.
    pub tick_freq: f64,
}

/// Output POD for `vn_elastic_slider_eval_mouse_v2` (`size_of == 32`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnElasticSliderEvalOut {
    /// Drag overscroll distance in px.
    pub drag_overflow: f64,
    /// Clamped normalized fraction.
    pub clamped_fraction: f64,
    /// Snapped slider value.
    pub snapped_value: f64,
    /// Overscroll direction `-1`, `0`, `+1`.
    pub overscroll_dir: i32,
    /// Explicit tail alignment padding.
    pub pad0: i32,
}

/// Request POD for `vn_highlighted_text_fill_mask_utf8` (`size_of == 32`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnHighlightMaskRequest {
    /// UTF-8 target text pointer.
    pub text: *const u8,
    /// UTF-8 search query pointer.
    pub query: *const u8,
    /// Byte length of `text`.
    pub text_len: u32,
    /// Byte length of `query`.
    pub query_len: u32,
    /// Capacity of `out_mask` in bytes (`>= text.encode_utf16().count()`).
    pub mask_cap: u32,
    /// Explicit tail alignment padding (`0`).
    pub pad0: u32,
}

/// Naturally aligned Volume HUD overscroll output (`size_of == 32`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnVolumeHudOverscrollOutV2 {
    /// Horizontal scale factor.
    pub scale_x: f64,
    /// Vertical scale factor.
    pub scale_y: f64,
    /// Horizontal translation in DIPs.
    pub translate_x: f64,
    /// Transform origin X in `[0.0, 1.0]`.
    pub origin_x: f64,
}

/// Naturally aligned nav/menu pill spring state (`size_of == 48`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnNavPillSpringStateV2 {
    /// Pill top edge in DIPs.
    pub top: f64,
    /// Pill bottom edge in DIPs.
    pub bottom: f64,
    /// Top edge velocity in DIPs/s.
    pub top_velocity: f64,
    /// Bottom edge velocity in DIPs/s.
    pub bottom_velocity: f64,
    /// Horizontal squash/stretch scale.
    pub width_scale: f64,
    /// Width scale velocity.
    pub width_velocity: f64,
}

/// Naturally aligned nav/menu pill visual output (`size_of == 24`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnNavPillVisualV2 {
    /// Vertical center translation in DIPs.
    pub translate_y: f64,
    /// Horizontal scale factor.
    pub scale_x: f64,
    /// Vertical scale factor.
    pub scale_y: f64,
}

/// Request POD for `vn_animation_step_menu_highlight_v2` / `vn_animation_step_nav_pill_v2` (`size_of == 32`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnMenuNavPillStepRequest {
    /// Target Y coordinate in DIPs.
    pub target_y: f64,
    /// Item height in DIPs.
    pub item_height: f64,
    /// Frame delta time in seconds.
    pub elapsed_seconds: f64,
    /// Non-zero when reduced motion is enabled.
    pub reduced_motion: u8,
    /// Explicit tail alignment padding (`0`).
    pub reserved: [u8; 7],
}

/// Naturally aligned popup menu surface motion state (`size_of == 80`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnMenuSurfaceMotionStateV2 {
    /// Horizontal scale factor.
    pub scale_x: f64,
    /// Vertical scale factor.
    pub scale_y: f64,
    /// Horizontal translation in DIPs.
    pub x: f64,
    /// Vertical translation in DIPs.
    pub y: f64,
    /// Surface opacity `[0.0, 1.0]`.
    pub opacity: f64,
    /// Horizontal scale velocity.
    pub scale_x_velocity: f64,
    /// Vertical scale velocity.
    pub scale_y_velocity: f64,
    /// Horizontal translation velocity.
    pub x_velocity: f64,
    /// Vertical translation velocity.
    pub y_velocity: f64,
    /// Opacity velocity.
    pub opacity_velocity: f64,
}

/// Naturally aligned settings nav hover spring state (`size_of == 48`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnNavHoverSpringStateV2 {
    /// Vertical position in DIPs.
    pub y: f64,
    /// Vertical velocity in DIPs/s.
    pub y_velocity: f64,
    /// Hover pill opacity.
    pub opacity: f64,
    /// Hover opacity velocity.
    pub opacity_velocity: f64,
    /// Selected accent opacity.
    pub selected_opacity: f64,
    /// Selected accent velocity.
    pub selected_velocity: f64,
}

/// Request POD for `vn_animation_step_nav_hover_v2` (`size_of == 24`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnNavHoverStepRequest {
    /// Target vertical position in DIPs.
    pub target_y: f64,
    /// Frame delta time in seconds.
    pub elapsed_seconds: f64,
    /// Non-zero when hover pill is visible.
    pub visible: u8,
    /// Non-zero when hovered item is selected.
    pub selected: u8,
    /// Non-zero when reduced motion is enabled.
    pub reduced_motion: u8,
    /// Explicit tail alignment padding (`0`).
    pub reserved: [u8; 5],
}

/// Request POD for `vn_ui_smooth_scroll_step_v2` (`size_of == 56`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnSmoothScrollStepRequest {
    /// Current scroll offset in DIPs.
    pub current_offset: f64,
    /// Target scroll offset in DIPs.
    pub target_offset: f64,
    /// Current velocity in DIPs/frame.
    pub velocity: f64,
    /// Maximum scrollable extent in DIPs.
    pub max_scroll: f64,
    /// Velocity friction `[0.0, 0.999]`.
    pub friction: f64,
    /// Settle velocity/distance threshold.
    pub min_velocity: f64,
    /// Elapsed frame time in seconds.
    pub dt_seconds: f64,
}

/// Output POD for `vn_ui_smooth_scroll_step_v2` (`size_of == 24`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnSmoothScrollStepOut {
    /// Next scroll offset in DIPs.
    pub next_offset: f64,
    /// Next velocity.
    pub next_velocity: f64,
    /// Non-zero when scroll has settled.
    pub settled: u8,
    /// Explicit tail alignment padding (`0`).
    pub reserved: [u8; 7],
}

/// Request POD for `vn_ui_compute_progressive_blur_cascade_v2` (`size_of == 16`, `align_of == 4`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnProgressiveBlurCascadeRequest {
    /// Number of items (`>= 0`).
    pub item_count: i32,
    /// Base delay in milliseconds.
    pub base_delay_ms: i32,
    /// Slide direction (`< 0` from top, `>= 0` from bottom).
    pub direction: i32,
    /// Non-zero for popup menu list curve.
    pub is_menu_list: u8,
    /// Explicit tail alignment padding (`0`).
    pub reserved: [u8; 3],
}

/// Naturally aligned progressive blur step POD (`size_of == 40`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnProgressiveBlurStepV2 {
    /// Stagger delay in milliseconds.
    pub delay_ms: i32,
    /// Fade duration in milliseconds.
    pub fade_duration_ms: i32,
    /// Blur decay duration in milliseconds.
    pub blur_duration_ms: i32,
    /// Slide duration in milliseconds.
    pub slide_duration_ms: i32,
    /// Initial blur radius in DIPs.
    pub start_blur_radius: f64,
    /// Initial opacity (`0.0`).
    pub start_opacity: f64,
    /// Initial vertical translation offset in DIPs.
    pub start_translate_y: f64,
}

/// Request POD for `vn_analog_clock_compute_hand_angles_v2` (`size_of == 16`, `align_of == 4`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnClockHandAnglesRequest {
    /// Hour (`0..24`).
    pub hour: i32,
    /// Minute (`0..60`).
    pub minute: i32,
    /// Second (`0..60`).
    pub second: i32,
    /// Millisecond (`0..1000`).
    pub millisecond: i32,
}

/// Output POD for `vn_analog_clock_compute_hand_angles_v2` (`size_of == 24`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnClockHandAnglesOut {
    /// Hour hand angle in degrees.
    pub hour_angle: f64,
    /// Minute hand angle in degrees.
    pub minute_angle: f64,
    /// Second hand angle in degrees.
    pub second_angle: f64,
}

/// Request POD for `vn_animation_compute_elastic_slider_overscroll_v2` (`size_of == 24`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnElasticSliderOverscrollRequest {
    /// Overflow distance in px.
    pub overflow_px: f64,
    /// Usable track width in DIPs.
    pub usable_width: f64,
    /// Non-zero when reduced motion is enabled.
    pub reduced_motion: u8,
    /// Explicit tail alignment padding.
    pub pad0: [u8; 7],
}

/// Output POD for `vn_animation_compute_elastic_slider_overscroll_v2` (`size_of == 16`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnElasticSliderOverscrollOut {
    /// Horizontal scale factor.
    pub scale_x: f64,
    /// Vertical scale factor.
    pub scale_y: f64,
}

/// Request POD for `vn_elastic_slider_compute_metrics_v2` (`size_of == 32`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnElasticSliderMetricsRequest {
    /// Current slider value.
    pub value: f64,
    /// Minimum slider value.
    pub min_val: f64,
    /// Maximum slider value.
    pub max_val: f64,
    /// Tick frequency.
    pub tick_freq: f64,
}

/// Output POD for `vn_elastic_slider_compute_metrics_v2` (`size_of == 32`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnElasticSliderMetricsOut {
    /// Normalized fraction `[0.0, 1.0]`.
    pub fraction: f64,
    /// Effective tick step.
    pub effective_step: f64,
    /// Snapped value.
    pub snapped_value: f64,
    /// Discrete tick count.
    pub tick_count: i32,
    /// Explicit tail alignment padding.
    pub pad0: i32,
}

/// Request POD for `vn_elastic_slider_compute_indicator_layout_v2` (`size_of == 48`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnElasticSliderLayoutRequest {
    /// Current slider value.
    pub value: f64,
    /// Minimum slider value.
    pub min_val: f64,
    /// Maximum slider value.
    pub max_val: f64,
    /// Total control width in DIPs.
    pub width: f64,
    /// Track edge padding in DIPs.
    pub track_edge_pad: f64,
    /// Indicator thumb width in DIPs.
    pub indicator_width: f64,
}

/// Output POD for `vn_elastic_slider_compute_indicator_layout_v2` (`size_of == 16`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnElasticSliderLayoutOut {
    /// Target indicator left X in DIPs.
    pub target_left: f64,
    /// Fill bar width in DIPs.
    pub fill_width: f64,
}

/// Request POD for `vn_progress_interpolate_ticks_v2` (`size_of == 40`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnProgressInterpolateRequest {
    /// Last reported position in 100ns ticks.
    pub last_position_ticks: i64,
    /// Total track duration in 100ns ticks.
    pub duration_ticks: i64,
    /// Elapsed wall time in 100ns ticks.
    pub elapsed_ticks: i64,
    /// Playback speed multiplier.
    pub playback_rate: f64,
    /// Non-zero when actively playing.
    pub is_playing: u8,
    /// Non-zero when UI refresh is throttled.
    pub is_throttled: u8,
    /// Non-zero for browser/YouTube sources.
    pub is_web_or_youtube: u8,
    /// Explicit tail alignment padding.
    pub pad0: [u8; 5],
}

/// Output POD for `vn_progress_interpolate_ticks_v2` (`size_of == 16`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnProgressInterpolateOut {
    /// Interpolated display ticks.
    pub display_ticks: i64,
    /// Normalized progress ratio `[0.0, 1.0]`.
    pub ratio: f64,
}

const _: () = assert!(size_of::<VnDustParticleV2>() == 48);
const _: () = assert!(size_of::<VnDustInitRequest>() == 24);
const _: () = assert!(size_of::<VnDustStepRequest>() == 72);
const _: () = assert!(size_of::<VnProgressSpringStateV2>() == 56);
const _: () = assert!(size_of::<VnCategoryPillMotionRequest>() == 40);
const _: () = assert!(size_of::<VnCategoryPillMotionOutV2>() == 72);
const _: () = assert!(size_of::<VnWordClockFormatRequest>() == 48);
const _: () = assert!(size_of::<VnDampedSpringRequest>() == 16);
const _: () = assert!(size_of::<VnVolumeHudStateRequest>() == 40);
const _: () = assert!(size_of::<VnVolumeHudLayoutOutV2>() == 32);
const _: () = assert!(size_of::<VnVolumeHudPaletteRequest>() == 24);
const _: () = assert!(size_of::<VnVolumeHudTransitionRequest>() == 32);
const _: () = assert!(size_of::<VnVolumeHudTransitionOutV2>() == 112);
const _: () = assert!(size_of::<VnSettingsSwitchRequest>() == 32);
const _: () = assert!(size_of::<VnSettingsSwitchMotionOutV2>() == 80);
const _: () = assert!(size_of::<VnSpotlightQuickActionsRequest>() == 16);
const _: () = assert!(size_of::<VnQuickActionsSlideMotionOutV2>() == 56);
const _: () = assert!(size_of::<VnMorphSampleContourRequest>() == 32);
const _: () = assert!(size_of::<VnSampledContourStatsOut>() == 32);
const _: () = assert!(size_of::<VnMorphComputePointsRequest>() == 56);
const _: () = assert!(size_of::<VnClipboardStaggerRequest>() == 16);
const _: () = assert!(size_of::<VnClipboardReflowRequest>() == 48);
const _: () = assert!(size_of::<VnClipboardReflowOut>() == 24);
const _: () = assert!(size_of::<VnAnalogClockTicksRequest>() == 24);
const _: () = assert!(size_of::<VnClockTickSegmentV2>() == 40);
const _: () = assert!(size_of::<VnElasticSliderEvalRequest>() == 48);
const _: () = assert!(size_of::<VnElasticSliderEvalOut>() == 32);
const _: () = assert!(size_of::<VnHighlightMaskRequest>() == 32);
const _: () = assert!(
    size_of::<VnVolumeHudOverscrollOutV2>() == 32 && align_of::<VnVolumeHudOverscrollOutV2>() == 8
);
const _: () =
    assert!(size_of::<VnNavPillSpringStateV2>() == 48 && align_of::<VnNavPillSpringStateV2>() == 8);
const _: () = assert!(size_of::<VnNavPillVisualV2>() == 24 && align_of::<VnNavPillVisualV2>() == 8);
const _: () = assert!(
    size_of::<VnMenuNavPillStepRequest>() == 32 && align_of::<VnMenuNavPillStepRequest>() == 8
);
const _: () = assert!(
    size_of::<VnMenuSurfaceMotionStateV2>() == 80 && align_of::<VnMenuSurfaceMotionStateV2>() == 8
);
const _: () = assert!(
    size_of::<VnNavHoverSpringStateV2>() == 48 && align_of::<VnNavHoverSpringStateV2>() == 8
);
const _: () =
    assert!(size_of::<VnNavHoverStepRequest>() == 24 && align_of::<VnNavHoverStepRequest>() == 8);
const _: () = assert!(
    size_of::<VnSmoothScrollStepRequest>() == 56 && align_of::<VnSmoothScrollStepRequest>() == 8
);
const _: () =
    assert!(size_of::<VnSmoothScrollStepOut>() == 24 && align_of::<VnSmoothScrollStepOut>() == 8);
const _: () = assert!(
    size_of::<VnProgressiveBlurCascadeRequest>() == 16
        && align_of::<VnProgressiveBlurCascadeRequest>() == 4
);
const _: () = assert!(
    size_of::<VnProgressiveBlurStepV2>() == 40 && align_of::<VnProgressiveBlurStepV2>() == 8
);
const _: () = assert!(
    size_of::<VnClockHandAnglesRequest>() == 16 && align_of::<VnClockHandAnglesRequest>() == 4
);
const _: () =
    assert!(size_of::<VnClockHandAnglesOut>() == 24 && align_of::<VnClockHandAnglesOut>() == 8);
const _: () = assert!(
    size_of::<VnElasticSliderOverscrollRequest>() == 24
        && align_of::<VnElasticSliderOverscrollRequest>() == 8
);
const _: () = assert!(
    size_of::<VnElasticSliderOverscrollOut>() == 16
        && align_of::<VnElasticSliderOverscrollOut>() == 8
);
const _: () = assert!(
    size_of::<VnElasticSliderMetricsRequest>() == 32
        && align_of::<VnElasticSliderMetricsRequest>() == 8
);
const _: () = assert!(
    size_of::<VnElasticSliderMetricsOut>() == 32 && align_of::<VnElasticSliderMetricsOut>() == 8
);
const _: () = assert!(
    size_of::<VnElasticSliderLayoutRequest>() == 48
        && align_of::<VnElasticSliderLayoutRequest>() == 8
);
const _: () = assert!(
    size_of::<VnElasticSliderLayoutOut>() == 16 && align_of::<VnElasticSliderLayoutOut>() == 8
);
const _: () = assert!(
    size_of::<VnProgressInterpolateRequest>() == 40
        && align_of::<VnProgressInterpolateRequest>() == 8
);
const _: () = assert!(
    size_of::<VnProgressInterpolateOut>() == 16 && align_of::<VnProgressInterpolateOut>() == 8
);

// ---------------------------------------------------------------------------
// Dust Particles V2
// ---------------------------------------------------------------------------

fn to_core_particle(p: VnDustParticleV2) -> DustParticle {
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

fn from_core_particle(p: DustParticle) -> VnDustParticleV2 {
    VnDustParticleV2 {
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
        reserved: [0; 3],
    }
}

/// Initializes a naturally aligned dust particle buffer (`vn_dust_init_v2`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_dust_init_v2(
    io_req: *mut VnDustInitRequest,
    particles: *mut VnDustParticleV2,
    count: i32,
    out_active: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_active.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_active` checked non-null above.
        unsafe { ptr::write(out_active, 0) };
        if count <= 0 || particles.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_pod` checks `io_req` non-null.
        let mut req = unsafe { read_pod(io_req) }?;
        // SAFETY: `particles` validated non-null for `count` writable elements.
        let dst = unsafe { write_slice_mut(particles, count) }?;
        let mut buf = [DustParticle::default(); MAX_PARTICLES];
        let init_cap = dst.len().min(MAX_PARTICLES);
        let mut rng = DustRngState {
            rng_state: req.rng_state,
            r2_sequence: req.r2_sequence,
        };
        let active = dust_particles_init(&mut buf[..init_cap], req.width, req.height, &mut rng)
            .map_err(|e| VnStatus::from(&e))?;
        for (slot, p) in dst[..active].iter_mut().zip(&buf[..active]) {
            *slot = from_core_particle(*p);
        }
        req.rng_state = rng.rng_state;
        req.r2_sequence = rng.r2_sequence;
        // SAFETY: `write_pod` checks `io_req` non-null.
        unsafe { write_pod(io_req, req) }?;
        let active_i32 = i32::try_from(active).map_err(|_| VnStatus::LimitExceeded)?;
        // SAFETY: `out_active` checked non-null above.
        unsafe { ptr::write(out_active, active_i32) };
        Ok(())
    })
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "UI viewport and animation timing scalars narrow cleanly to f32 particle domain"
)]
#[inline]
const fn to_f32_scalar(v: f64) -> f32 {
    v as f32
}

fn apply_burst_if_enabled(req: &VnDustStepRequest, chunk: &mut [DustParticle], rng: &mut u32) {
    if (req.flags & 1) == 0 || !req.burst_strength.is_finite() || req.burst_strength <= 0.0 {
        return;
    }
    dust_particles_dissolve_impulse(
        chunk,
        (req.width, req.height),
        (to_f32_scalar(req.burst_x), to_f32_scalar(req.burst_y)),
        rng,
    );
    if (req.burst_strength - 1.0).abs() > f32::EPSILON {
        for p in chunk {
            p.vx *= req.burst_strength;
            p.vy *= req.burst_strength;
        }
    }
}

fn step_dust_v2_slice(req: &mut VnDustStepRequest, dst: &mut [VnDustParticleV2]) {
    let mut buf = [DustParticle::default(); MAX_PARTICLES];
    let mut rng = DustRngState {
        rng_state: req.rng_state,
        r2_sequence: req.r2_sequence,
    };
    let step_dt = if (req.flags & 2) != 0 {
        0.0f32
    } else {
        to_f32_scalar(req.dt * req.speed)
    };
    let clamped_opacity = req.opacity.clamp(0.0, 1.0);
    let step_in = DustStepInput {
        width: req.width,
        height: req.height,
        dt: step_dt,
        is_dissolving: req.is_dissolving != 0,
        dissolve_progress: 1.0 - clamped_opacity,
        reform_progress: clamped_opacity,
    };
    for chunk_dst in dst.chunks_mut(MAX_PARTICLES) {
        let len = chunk_dst.len();
        for (slot, src) in buf[..len].iter_mut().zip(chunk_dst.iter().copied()) {
            *slot = to_core_particle(src);
        }
        apply_burst_if_enabled(req, &mut buf[..len], &mut rng.rng_state);
        dust_particles_step(&mut buf[..len], &step_in, &mut rng);
        for (slot, p) in chunk_dst.iter_mut().zip(&buf[..len]) {
            *slot = from_core_particle(*p);
        }
    }
    req.rng_state = rng.rng_state;
    req.r2_sequence = rng.r2_sequence;
}

/// Advances dust particles one frame using `VnDustStepRequest` (`vn_dust_step_frame_v2`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_dust_step_frame_v2(
    io_req: *mut VnDustStepRequest,
    particles: *mut VnDustParticleV2,
    count: i32,
    out_active: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_active.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_active` checked non-null above.
        unsafe { ptr::write(out_active, 0) };
        if count < 0 || (count > 0 && particles.is_null()) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_pod` checks `io_req` non-null.
        let mut req = unsafe { read_pod(io_req) }?;
        if count == 0 {
            return Ok(());
        }
        // SAFETY: `particles` validated non-null for `count` elements.
        let dst = unsafe { write_slice_mut(particles, count) }?;
        step_dust_v2_slice(&mut req, dst);
        // SAFETY: `write_pod` checks `io_req` non-null.
        unsafe { write_pod(io_req, req) }?;
        // SAFETY: `out_active` checked non-null above.
        unsafe { ptr::write(out_active, count) };
        Ok(())
    })
}

fn validate_dust_raster_surface(
    r: &VnDustRasterizeRequest,
) -> Result<(DustRasterSurface, i32), VnStatus> {
    if r.pixel_width <= 0 || r.pixel_height <= 0 || r.stride_pixels < r.pixel_width {
        return Err(VnStatus::InvalidArg);
    }
    let (Ok(pw), Ok(ph), Ok(sp)) = (
        usize::try_from(r.pixel_width),
        usize::try_from(r.pixel_height),
        usize::try_from(r.stride_pixels),
    ) else {
        return Err(VnStatus::InvalidArg);
    };
    let total_px = (ph - 1)
        .checked_mul(sp)
        .and_then(|v| v.checked_add(pw))
        .and_then(|v| i32::try_from(v).ok())
        .ok_or(VnStatus::InvalidArg)?;
    Ok((
        DustRasterSurface {
            pixel_width: pw,
            pixel_height: ph,
            stride_pixels: sp,
            dpi_scale: r.dpi_scale,
        },
        total_px,
    ))
}

/// Rasterizes active dust particles directly into a `PBGRA32` pixel buffer (`vn_dust_rasterize_pbgra32_v2`).
///
/// # Safety
/// `req`, `req.pixel_buffer`, and `particles` must point to valid aligned memory for the call duration.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_dust_rasterize_pbgra32_v2(
    req: *const VnDustRasterizeRequest,
    particles: *const VnDustParticleV2,
    count: i32,
) -> i32 {
    ffi_guard(|| {
        if count < 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_pod` checks `req` non-null and aligned.
        let r = unsafe { read_pod(req) }?;
        let (surf, total_px) = validate_dust_raster_surface(&r)?;
        // SAFETY: `write_slice_mut` checks `r.pixel_buffer` non-null and aligned for `total_px` elements.
        let out_buf = unsafe { write_slice_mut(r.pixel_buffer, total_px) }?;
        // SAFETY: `read_slice` checks `particles` when `count > 0`.
        let src = unsafe { read_slice(particles, count) }?;
        let mut core_buf = [DustParticle::default(); MAX_PARTICLES];
        let capped = src.len().min(MAX_PARTICLES);
        for (dst_p, src_p) in core_buf[..capped].iter_mut().zip(&src[..capped]) {
            *dst_p = to_core_particle(*src_p);
        }
        dust_particles_rasterize_pbgra32(&core_buf[..capped], out_buf, surf);
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// AnimationMath, Morph & Clipboard V2
// ---------------------------------------------------------------------------

/// Steps the naturally aligned progress spring (`vn_progress_spring_step_v2`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_progress_spring_step_v2(
    io_state: *mut VnProgressSpringStateV2,
    target_ratio: f64,
    dt: f64,
    out_active: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_active.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_pod` checks `io_state` non-null and supports unaligned caller buffers.
        let mut s = unsafe { read_pod(io_state) }?;
        let mut core = ProgressSpringState {
            display_ratio: s.display_ratio,
            target_ratio,
            spring_target_ratio: s.spring_target_ratio,
            velocity: s.velocity,
            settle_frames: s.settle_frames,
        };
        let finished = progress_spring_step(&mut core, dt, s.playback_rate, s.elapsed_ms);
        s.display_ratio = core.display_ratio;
        s.target_ratio = core.target_ratio;
        s.spring_target_ratio = core.spring_target_ratio;
        s.velocity = core.velocity;
        s.settle_frames = core.settle_frames;
        // SAFETY: `write_pod` checks `io_state` non-null and supports unaligned caller buffers.
        unsafe { write_pod(io_state, s) }?;
        // SAFETY: `out_active` checked non-null above.
        unsafe { ptr::write(out_active, u8::from(!finished)) };
        Ok(())
    })
}

/// Computes category pill stretch/squish motion (`vn_animation_compute_category_pill_motion_v2`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_animation_compute_category_pill_motion_v2(
    req: *const VnCategoryPillMotionRequest,
    out_motion: *mut VnCategoryPillMotionOutV2,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_pod` validates `req`.
        let r = unsafe { read_pod(req) }?;
        let out = category_pill_motion(&CategoryPillMotionInput {
            current_x: r.current_x,
            current_width: r.current_width,
            target_x: r.target_x,
            target_width: r.target_width,
            motion_mode: if r.reduced_motion != 0 {
                MotionMode::Reduced
            } else {
                MotionMode::Normal
            },
        })
        .map_err(|e| VnStatus::from(&e))?;
        let pod = VnCategoryPillMotionOutV2 {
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
            pad0: 0,
        };
        // SAFETY: `write_pod` validates `out_motion`.
        unsafe { write_pod(out_motion, pod) }
    })
}

/// Builds damped spring cubic Hermite segments (`vn_damped_spring_build_segments_v2`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_damped_spring_build_segments_v2(
    req: *const VnDampedSpringRequest,
    out_coefficients: *mut f64,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_pod` checks `req`.
        let r = unsafe { read_pod(req) }?;
        if r.coefficient_count <= 0 || out_coefficients.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Buffer checked non-null for `r.coefficient_count`.
        let dst = unsafe { write_slice_mut(out_coefficients, r.coefficient_count) }?;
        damped_spring_build_segments(r.damping_ratio, dst).map_err(|e| VnStatus::from(&e))
    })
}

/// Computes Volume HUD layout and tick states (`vn_animation_compute_volume_hud_state_v2`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_animation_compute_volume_hud_state_v2(
    req: *const VnVolumeHudStateRequest,
    out_layout: *mut VnVolumeHudLayoutOutV2,
    out_tick_states: *mut u8,
    tick_cap: i32,
) -> i32 {
    ffi_guard(|| {
        if out_layout.is_null() || out_tick_states.is_null() || tick_cap < 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_pod` checks `req`.
        let r = unsafe { read_pod(req) }?;
        // SAFETY: `out_tick_states` non-null for `tick_cap`.
        let ticks = unsafe { write_slice_mut(out_tick_states, tick_cap) }?;
        let layout = volume_hud_state(
            &VolumeHudStateInput {
                volume: r.volume,
                muted: r.muted != 0,
                tick_count: r.tick_count,
                track_width: r.track_width,
                label_width: r.label_width,
                min_left_x: r.min_left_x,
            },
            ticks,
        )
        .map_err(|e| VnStatus::from(&e))?;
        let pod = VnVolumeHudLayoutOutV2 {
            percentage: layout.percentage,
            active_ticks: layout.active_ticks,
            highlight_start_tick: layout.highlight_start_tick,
            icon_codepoint: layout.icon_codepoint,
            label_offset_x: layout.label_offset_x,
            pad0: [0; 8],
        };
        // SAFETY: `out_layout` non-null.
        unsafe { write_pod(out_layout, pod) }
    })
}

/// Computes Volume HUD tick palette (`vn_animation_compute_volume_hud_palette_v2`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_animation_compute_volume_hud_palette_v2(
    req: *const VnVolumeHudPaletteRequest,
    out_argb: *mut u32,
    out_scale_y: *mut f64,
    tick_cap: i32,
) -> i32 {
    ffi_guard(|| {
        if out_argb.is_null() || out_scale_y.is_null() || tick_cap < 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_pod` checks `req`.
        let r = unsafe { read_pod(req) }?;
        // SAFETY: `out_argb` non-null for `tick_cap`.
        let argb = unsafe { write_slice_mut(out_argb, tick_cap) }?;
        // SAFETY: `out_scale_y` non-null for `tick_cap`.
        let scale = unsafe { write_slice_mut(out_scale_y, tick_cap) }?;
        let media_rgb = (r.has_media_tint != 0).then_some([r.media_r, r.media_g, r.media_b]);
        volume_hud_palette(
            &VolumeHudPaletteInput {
                tick_count: r.tick_count,
                active_ticks: r.active_ticks,
                media_rgb,
            },
            argb,
            scale,
        )
        .map_err(|e| VnStatus::from(&e))
    })
}

/// Computes Volume HUD transition parameters (`vn_animation_compute_volume_hud_transition_v2`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_animation_compute_volume_hud_transition_v2(
    req: *const VnVolumeHudTransitionRequest,
    out_params: *mut VnVolumeHudTransitionOutV2,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_pod` checks `req`.
        let r = unsafe { read_pod(req) }?;
        let p = volume_hud_transition(&VolumeHudTransitionInput {
            entering: r.entering != 0,
            island_mode: r.island_mode != 0,
            enable_blur: r.enable_blur != 0,
            collapsed_width: r.collapsed_width,
            collapsed_height: r.collapsed_height,
            collapsed_radius: r.collapsed_radius,
        });
        let pod = VnVolumeHudTransitionOutV2 {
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
        // SAFETY: `write_pod` checks `out_params`.
        unsafe { write_pod(out_params, pod) }
    })
}

/// Computes settings switch motion parameters (`vn_animation_compute_settings_switch_motion_v2`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_animation_compute_settings_switch_motion_v2(
    req: *const VnSettingsSwitchRequest,
    out_motion: *mut VnSettingsSwitchMotionOutV2,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_pod` checks `req`.
        let r = unsafe { read_pod(req) }?;
        let m = settings_switch_motion(&SettingsSwitchInput {
            track_width: r.track_width,
            thumb_width: r.thumb_width,
            margin_x: r.margin_x,
            is_checked: r.is_checked != 0,
            is_pressed: r.is_pressed != 0,
            motion_mode: if r.reduced_motion != 0 {
                MotionMode::Reduced
            } else {
                MotionMode::Normal
            },
        });
        let pod = VnSettingsSwitchMotionOutV2 {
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
            pad0: 0,
        };
        // SAFETY: `write_pod` checks `out_motion`.
        unsafe { write_pod(out_motion, pod) }
    })
}

/// Computes Spotlight quick-actions slide parameters (`vn_animation_compute_spotlight_quick_actions_motion_v2`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_animation_compute_spotlight_quick_actions_motion_v2(
    req: *const VnSpotlightQuickActionsRequest,
    out_motion: *mut VnQuickActionsSlideMotionOutV2,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_pod` checks `req`.
        let r = unsafe { read_pod(req) }?;
        let m = spotlight_quick_actions_motion(
            r.entering != 0,
            r.viewport_width,
            if r.reduced_motion != 0 {
                MotionMode::Reduced
            } else {
                MotionMode::Normal
            },
        );
        let pod = VnQuickActionsSlideMotionOutV2 {
            results_from_x: m.results_from_x,
            results_to_x: m.results_to_x,
            actions_from_x: m.actions_from_x,
            actions_to_x: m.actions_to_x,
            item_slide_x: m.item_slide_x,
            exit_duration_ms: m.exit_duration_ms,
            enter_duration_ms: m.enter_duration_ms,
            stagger_step_ms: m.stagger_step_ms,
            pad0: 0,
        };
        // SAFETY: `write_pod` checks `out_motion`.
        unsafe { write_pod(out_motion, pod) }
    })
}

/// Resamples a 2D contour using `VnMorphSampleContourRequest` (`vn_morph_settings_icon_sample_contour_v2`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_morph_settings_icon_sample_contour_v2(
    req: *const VnMorphSampleContourRequest,
    out_sampled_xy: *mut f64,
    cap_doubles: i32,
    out_stats: *mut VnSampledContourStatsOut,
) -> i32 {
    ffi_guard(|| {
        if out_sampled_xy.is_null() || out_stats.is_null() || cap_doubles < 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_pod` checks `req`.
        let r = unsafe { read_pod(req) }?;
        let sample_count = usize::try_from(r.sample_count).map_err(|_| VnStatus::InvalidArg)?;
        let raw_doubles = r
            .raw_point_count
            .checked_mul(2)
            .ok_or(VnStatus::InvalidArg)?;
        // SAFETY: Caller supplies valid `raw_xy`, optional `matrix6`, and `out_sampled_xy`.
        let (raw_xy, matrix, out_xy) = unsafe {
            (
                read_slice(r.raw_xy, raw_doubles)?,
                super::read_opt_matrix6(r.matrix6)?,
                write_slice_mut(out_sampled_xy, cap_doubles)?,
            )
        };
        let stats = morph_sample_contour(
            &MorphSampleInput {
                raw_xy,
                matrix6: matrix,
                is_closed: r.is_closed != 0,
                sample_count,
            },
            out_xy,
        )
        .map_err(|e| VnStatus::from(&e))?;
        let out = VnSampledContourStatsOut {
            center_x: stats.center_x,
            center_y: stats.center_y,
            min_x: stats.min_x,
            bbox_area: stats.bbox_area,
        };
        // SAFETY: `write_pod` validates `out_stats`.
        unsafe { write_pod(out_stats, out) }
    })
}

/// Computes interpolated morph contour points (`vn_morph_settings_icon_compute_points_v2`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_morph_settings_icon_compute_points_v2(
    req: *const VnMorphComputePointsRequest,
    out_xy: *mut f64,
    cap_doubles: i32,
    out_point_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_point_count.is_null() || cap_doubles < 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_point_count` checked non-null.
        unsafe { ptr::write(out_point_count, 0) };
        // SAFETY: `read_pod` checks `req`.
        let r = unsafe { read_pod(req) }?;
        let sample_count = validate_morph_compute_request(&r, cap_doubles, out_xy)?;
        // SAFETY: Optional point buffers and output buffer validated by length.
        let (from_xy, to_xy, dst) = unsafe {
            (
                super::read_opt_xy_points(r.from_xy, r.from_point_count)?,
                super::read_opt_xy_points(r.to_xy, r.to_point_count)?,
                write_slice_mut(out_xy, cap_doubles)?,
            )
        };
        let written = morph_compute_points(
            &MorphComputeInput {
                from_xy,
                to_xy,
                center: (r.center_x, r.center_y),
                progress: r.progress,
                sample_count,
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

fn validate_morph_compute_request(
    r: &VnMorphComputePointsRequest,
    cap_doubles: i32,
    out_xy: *mut f64,
) -> Result<usize, VnStatus> {
    if r.sample_count <= 0 {
        return Err(VnStatus::InvalidArg);
    }
    let sample_count = usize::try_from(r.sample_count).map_err(|_| VnStatus::InvalidArg)?;
    let req_doubles = r.sample_count.checked_mul(2).ok_or(VnStatus::InvalidArg)?;
    if cap_doubles < req_doubles {
        return Err(VnStatus::BufferTooSmall);
    }
    if out_xy.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    Ok(sample_count)
}

/// Computes clipboard card stagger order and delays (`vn_clipboard_motion_stagger_v2`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_clipboard_motion_stagger_v2(
    req: *const VnClipboardStaggerRequest,
    out_sorted_positions: *mut i32,
    out_delays_ms: *mut i32,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_pod` checks `req`.
        let r = unsafe { read_pod(req) }?;
        if r.count == 0 {
            return Ok(());
        }
        if r.count < 0
            || r.candidate_indices.is_null()
            || out_sorted_positions.is_null()
            || out_delays_ms.is_null()
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: All 3 buffers checked non-null for `r.count`.
        let indices = unsafe { read_slice(r.candidate_indices, r.count) }?;
        // SAFETY: Output checked non-null for `r.count`.
        let sorted = unsafe { write_slice_mut(out_sorted_positions, r.count) }?;
        // SAFETY: Output checked non-null for `r.count`.
        let delays = unsafe { write_slice_mut(out_delays_ms, r.count) }?;
        clipboard_motion_compute_stagger(indices, r.base_delay_ms, sorted, delays)
            .map_err(|e| VnStatus::from(&e))
    })
}

/// Computes clipboard reflow offset (`vn_clipboard_motion_reflow_v2`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_clipboard_motion_reflow_v2(
    req: *const VnClipboardReflowRequest,
    out_reflow: *mut VnClipboardReflowOut,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_pod` checks `req`.
        let r = unsafe { read_pod(req) }?;
        let reflow = clipboard_motion_compute_reflow_offset(&ClipboardReflowInput {
            origin_x: r.origin_x,
            rendered_offset_x: r.rendered_offset_x,
            scroll_offset: r.scroll_offset,
            previous_x: r.previous_x,
            has_previous_layout: r.has_previous_layout != 0,
            previous_layout_x: r.previous_layout_x,
            same_transform: r.same_transform != 0,
        });
        // SAFETY: `write_pod` checks `out_reflow`.
        unsafe {
            write_pod(
                out_reflow,
                VnClipboardReflowOut {
                    layout_x: reflow.layout_x,
                    offset_x: reflow.offset_x,
                    should_animate: u8::from(reflow.should_animate),
                    reserved: [0; 7],
                },
            )
        }
    })
}

// ---------------------------------------------------------------------------
// Controls V2 / UTF-8
// ---------------------------------------------------------------------------

/// Formats word-clock text directly as UTF-8 (`vn_word_clock_format_v2`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_word_clock_format_v2(
    req: *const VnWordClockFormatRequest,
    out_utf8: *mut u8,
    cap: u32,
    out_len: *mut u32,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_pod` checks `req`.
        let r = unsafe { read_pod(req) }?;
        // SAFETY: UTF-8 slices validated by `read_utf8`.
        let lang = unsafe { read_utf8(r.lang_utf8, r.lang_len) }?;
        // SAFETY: UTF-8 slices validated by `read_utf8`.
        let prefix = unsafe { read_utf8(r.prefix_utf8, r.prefix_len) }?;
        // SAFETY: UTF-8 slices validated by `read_utf8`.
        let oclock = unsafe { read_utf8(r.oclock_utf8, r.oclock_len) }?;
        let text = word_clock_format_time(&WordClockInput {
            lang,
            hour24: r.hour24,
            minute: r.minute,
            prefix,
            oclock,
        });
        write_utf8_exact(&text, out_utf8, cap, out_len)
    })
}

/// Formats media progress duration directly as UTF-8 (`vn_progress_format_time_utf8`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_progress_format_time_utf8(
    time_ticks: i64,
    out_utf8: *mut u8,
    cap: u32,
    out_len: *mut u32,
) -> i32 {
    ffi_guard(|| write_utf8_exact(&progress_format_time(time_ticks), out_utf8, cap, out_len))
}

/// Computes naturally aligned 60 analog clock tick segments (`vn_analog_clock_compute_ticks_v2`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_analog_clock_compute_ticks_v2(
    req: *const VnAnalogClockTicksRequest,
    out_segments: *mut VnClockTickSegmentV2,
    segment_cap: i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_written.is_null() || segment_cap < 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_pod` checks `req`.
        let r = unsafe { read_pod(req) }?;
        if segment_cap < 60 {
            // SAFETY: `out_written` non-null.
            unsafe { ptr::write(out_written, 0) };
            return Err(VnStatus::BufferTooSmall);
        }
        // SAFETY: `out_segments` non-null checked in `write_slice_mut` for 60 elements.
        let dst = unsafe { write_slice_mut(out_segments, segment_cap) }?;
        let mut segs = [ClockTickSegment::default(); 60];
        let _ = analog_clock_compute_ticks(r.center_x, r.center_y, r.radius, &mut segs)
            .map_err(|e| VnStatus::from(&e))?;
        for (slot, seg) in dst[..60].iter_mut().zip(segs) {
            *slot = VnClockTickSegmentV2 {
                x1: seg.x1,
                y1: seg.y1,
                x2: seg.x2,
                y2: seg.y2,
                is_major: u8::from(seg.is_major),
                reserved: [0; 7],
            };
        }
        // SAFETY: `out_written` non-null.
        unsafe { ptr::write(out_written, 60) };
        Ok(())
    })
}

/// Evaluates elastic slider mouse drag (`vn_elastic_slider_eval_mouse_v2`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_elastic_slider_eval_mouse_v2(
    req: *const VnElasticSliderEvalRequest,
    out_eval: *mut VnElasticSliderEvalOut,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_pod` checks `req`.
        let r = unsafe { read_pod(req) }?;
        let eval = elastic_slider_eval_mouse(&ElasticSliderMouseInput {
            mouse_x: r.mouse_x,
            width: r.width,
            track_edge_pad: r.track_edge_pad,
            min_val: r.min_val,
            max_val: r.max_val,
            tick_freq: r.tick_freq,
        })
        .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `write_pod` checks `out_eval`.
        unsafe {
            write_pod(
                out_eval,
                VnElasticSliderEvalOut {
                    drag_overflow: eval.drag_overflow,
                    clamped_fraction: eval.clamped_fraction,
                    snapped_value: eval.snapped_value,
                    overscroll_dir: eval.overscroll_dir,
                    pad0: 0,
                },
            )
        }
    })
}

/// Fills a per-UTF-16-code-unit highlight mask for UTF-8 inputs (`vn_highlighted_text_fill_mask_utf8`),
/// matching WPF `string` UTF-16 indexing and writing the UTF-16 unit count into `*out_written`.
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_highlighted_text_fill_mask_utf8(
    req: *const VnHighlightMaskRequest,
    out_mask: *mut u8,
    out_matched: *mut u8,
    out_written: *mut u32,
) -> i32 {
    ffi_guard(|| {
        if out_matched.is_null() || out_written.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Output scalar pointers validated non-null above.
        unsafe {
            ptr::write(out_matched, 0);
            ptr::write(out_written, 0);
        }
        // SAFETY: `read_pod` checks `req`.
        let r = unsafe { read_pod(req) }?;
        // SAFETY: UTF-8 inputs validated by `read_utf8`.
        let (text, query) = unsafe {
            (
                read_utf8(r.text, r.text_len)?,
                read_utf8(r.query, r.query_len)?,
            )
        };
        let needed_u16 = text.encode_utf16().count();
        let needed_u32 = u32::try_from(needed_u16).map_err(|_| VnStatus::LimitExceeded)?;
        // SAFETY: `out_written` validated non-null above.
        unsafe { ptr::write(out_written, needed_u32) };
        if r.mask_cap < needed_u32 {
            return Err(VnStatus::BufferTooSmall);
        }
        let mask_slice = if needed_u16 == 0 {
            &mut []
        } else if out_mask.is_null() {
            return Err(VnStatus::InvalidArg);
        } else {
            // SAFETY: `out_mask` validated non-null and `r.mask_cap >= needed_u32 == needed_u16`.
            unsafe { slice::from_raw_parts_mut(out_mask, needed_u16) }
        };
        let (matched, _) = highlighted_text_fill_mask_utf8(text, query, mask_slice)
            .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_matched` checked non-null above.
        unsafe { ptr::write(out_matched, u8::from(matched)) };
        Ok(())
    })
}

fn read_aligned_v2<T: Copy>(ptr: *const T) -> Result<T, VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Caller passed a non-null, naturally aligned pointer to `T`.
    Ok(unsafe { ptr::read(ptr) })
}

fn write_aligned_v2<T>(ptr: *mut T, value: T) -> Result<(), VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Caller passed a non-null, naturally aligned writable pointer to `T`.
    unsafe { ptr::write(ptr, value) };
    Ok(())
}

fn nav_pill_to_pod(s: NavPillSpringState) -> VnNavPillSpringStateV2 {
    VnNavPillSpringStateV2 {
        top: s.top,
        bottom: s.bottom,
        top_velocity: s.top_velocity,
        bottom_velocity: s.bottom_velocity,
        width_scale: s.width_scale,
        width_velocity: s.width_velocity,
    }
}

fn nav_pill_from_pod(raw: VnNavPillSpringStateV2) -> NavPillSpringState {
    NavPillSpringState {
        top: raw.top,
        bottom: raw.bottom,
        top_velocity: raw.top_velocity,
        bottom_velocity: raw.bottom_velocity,
        width_scale: raw.width_scale,
        width_velocity: raw.width_velocity,
    }
}

fn step_nav_pill_common(
    io_state: *mut VnNavPillSpringStateV2,
    req: *const VnMenuNavPillStepRequest,
    outputs: (*mut VnNavPillVisualV2, *mut u8),
    menu_mode: bool,
) -> i32 {
    let (out_visual, out_settled) = outputs;
    ffi_guard(|| {
        if out_visual.is_null() || !out_visual.is_aligned() || out_settled.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let r = read_aligned_v2(req)?;
        let mut core_st = nav_pill_from_pod(read_aligned_v2(io_state.cast_const())?);
        let step_in = MenuNavStepInput {
            target_y: r.target_y,
            item_height: r.item_height,
            elapsed_seconds: r.elapsed_seconds,
            reduced_motion: r.reduced_motion != 0,
        };
        let (vis, settled) = if menu_mode {
            step_menu_highlight(&mut core_st, step_in)
        } else {
            step_nav_pill(&mut core_st, step_in)
        };
        let out_vis = VnNavPillVisualV2 {
            translate_y: vis.translate_y,
            scale_x: vis.scale_x,
            scale_y: vis.scale_y,
        };
        write_aligned_v2(io_state, nav_pill_to_pod(core_st))?;
        write_aligned_v2(out_visual, out_vis)?;
        write_aligned_v2(out_settled, u8::from(settled))
    })
}

/// Computes volume fill width in DIPs (`vn_animation_compute_volume_fill_width_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness and alignment inside ffi_guard"
)]
pub extern "system" fn vn_animation_compute_volume_fill_width_v2(
    width: f64,
    level: f64,
    out_fill_width: *mut f64,
) -> i32 {
    ffi_guard(|| write_aligned_v2(out_fill_width, volume_fill_width(width, level)))
}

/// Computes Volume HUD overscroll spring transform (`vn_animation_compute_volume_overscroll_spring_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness and alignment inside ffi_guard"
)]
pub extern "system" fn vn_animation_compute_volume_overscroll_spring_v2(
    current_volume: f64,
    step_delta: f64,
    out_overscroll: *mut VnVolumeHudOverscrollOutV2,
) -> i32 {
    ffi_guard(|| {
        let o = volume_overscroll_spring(current_volume, step_delta);
        write_aligned_v2(
            out_overscroll,
            VnVolumeHudOverscrollOutV2 {
                scale_x: o.scale_x,
                scale_y: o.scale_y,
                translate_x: o.translate_x,
                origin_x: o.origin_x,
            },
        )
    })
}

/// Advances fluid menu highlight spring (`vn_animation_step_menu_highlight_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_animation_step_menu_highlight_v2(
    io_state: *mut VnNavPillSpringStateV2,
    req: *const VnMenuNavPillStepRequest,
    out_visual: *mut VnNavPillVisualV2,
    out_settled: *mut u8,
) -> i32 {
    step_nav_pill_common(io_state, req, (out_visual, out_settled), true)
}

/// Advances settings navigation pill spring (`vn_animation_step_nav_pill_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_animation_step_nav_pill_v2(
    io_state: *mut VnNavPillSpringStateV2,
    req: *const VnMenuNavPillStepRequest,
    out_visual: *mut VnNavPillVisualV2,
    out_settled: *mut u8,
) -> i32 {
    step_nav_pill_common(io_state, req, (out_visual, out_settled), false)
}

/// Advances popup menu surface spring (`vn_animation_step_menu_surface_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness and alignment inside ffi_guard"
)]
pub extern "system" fn vn_animation_step_menu_surface_v2(
    io_state: *mut VnMenuSurfaceMotionStateV2,
    elapsed_seconds: f64,
    reduced_motion: u8,
    out_settled: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_settled.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let raw = read_aligned_v2(io_state.cast_const())?;
        let mut core = MenuSurfaceMotionState {
            scale_x: raw.scale_x,
            scale_y: raw.scale_y,
            x: raw.x,
            y: raw.y,
            opacity: raw.opacity,
            scale_x_velocity: raw.scale_x_velocity,
            scale_y_velocity: raw.scale_y_velocity,
            x_velocity: raw.x_velocity,
            y_velocity: raw.y_velocity,
            opacity_velocity: raw.opacity_velocity,
        };
        let settled = step_menu_surface(&mut core, elapsed_seconds, reduced_motion != 0);
        write_aligned_v2(
            io_state,
            VnMenuSurfaceMotionStateV2 {
                scale_x: core.scale_x,
                scale_y: core.scale_y,
                x: core.x,
                y: core.y,
                opacity: core.opacity,
                scale_x_velocity: core.scale_x_velocity,
                scale_y_velocity: core.scale_y_velocity,
                x_velocity: core.x_velocity,
                y_velocity: core.y_velocity,
                opacity_velocity: core.opacity_velocity,
            },
        )?;
        write_aligned_v2(out_settled, u8::from(settled))
    })
}

fn nav_hover_from_pod(raw: VnNavHoverSpringStateV2) -> NavHoverSpringState {
    NavHoverSpringState {
        y: raw.y,
        y_velocity: raw.y_velocity,
        opacity: raw.opacity,
        opacity_velocity: raw.opacity_velocity,
        selected_opacity: raw.selected_opacity,
        selected_velocity: raw.selected_velocity,
    }
}

fn nav_hover_to_pod(core: NavHoverSpringState) -> VnNavHoverSpringStateV2 {
    VnNavHoverSpringStateV2 {
        y: core.y,
        y_velocity: core.y_velocity,
        opacity: core.opacity,
        opacity_velocity: core.opacity_velocity,
        selected_opacity: core.selected_opacity,
        selected_velocity: core.selected_velocity,
    }
}

/// Advances settings navigation hover spring (`vn_animation_step_nav_hover_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness and alignment inside ffi_guard"
)]
pub extern "system" fn vn_animation_step_nav_hover_v2(
    io_state: *mut VnNavHoverSpringStateV2,
    req: *const VnNavHoverStepRequest,
    out_settled: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_settled.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let mut core = nav_hover_from_pod(read_aligned_v2(io_state.cast_const())?);
        let r = read_aligned_v2(req)?;
        let settled = step_nav_hover(
            &mut core,
            NavHoverStepInput {
                target_y: r.target_y,
                visible: r.visible != 0,
                selected: r.selected != 0,
                elapsed_seconds: r.elapsed_seconds,
                reduced_motion: r.reduced_motion != 0,
            },
        );
        write_aligned_v2(io_state, nav_hover_to_pod(core))?;
        write_aligned_v2(out_settled, u8::from(settled))
    })
}

/// Advances smooth inertial scroll (`vn_ui_smooth_scroll_step_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness and alignment inside ffi_guard"
)]
pub extern "system" fn vn_ui_smooth_scroll_step_v2(
    req: *const VnSmoothScrollStepRequest,
    out_step: *mut VnSmoothScrollStepOut,
) -> i32 {
    ffi_guard(|| {
        let r = read_aligned_v2(req)?;
        let out = smooth_scroll_step(SmoothScrollInput {
            current_offset: r.current_offset,
            target_offset: r.target_offset,
            velocity: r.velocity,
            max_scroll: r.max_scroll,
            friction: r.friction,
            min_velocity: r.min_velocity,
            dt_seconds: r.dt_seconds,
        });
        write_aligned_v2(
            out_step,
            VnSmoothScrollStepOut {
                next_offset: out.next_offset,
                next_velocity: out.next_velocity,
                settled: u8::from(out.settled),
                reserved: [0; 7],
            },
        )
    })
}

fn blur_step_to_pod(item: ProgressiveBlurStep) -> VnProgressiveBlurStepV2 {
    VnProgressiveBlurStepV2 {
        delay_ms: item.delay_ms,
        fade_duration_ms: item.fade_duration_ms,
        blur_duration_ms: item.blur_duration_ms,
        slide_duration_ms: item.slide_duration_ms,
        start_blur_radius: item.start_blur_radius,
        start_opacity: item.start_opacity,
        start_translate_y: item.start_translate_y,
    }
}

const fn zero_blur_step() -> ProgressiveBlurStep {
    ProgressiveBlurStep {
        delay_ms: 0,
        fade_duration_ms: 0,
        blur_duration_ms: 0,
        slide_duration_ms: 0,
        start_blur_radius: 0.0,
        start_opacity: 0.0,
        start_translate_y: 0.0,
    }
}

/// Computes progressive blur reveal cascade (`vn_ui_compute_progressive_blur_cascade_v2`).
///
/// # Safety
/// `out_steps` must be writable and 8-byte aligned for `out_cap` elements when `out_cap > 0`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_ui_compute_progressive_blur_cascade_v2(
    req: *const VnProgressiveBlurCascadeRequest,
    out_steps: *mut VnProgressiveBlurStepV2,
    out_cap: i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let r = read_aligned_v2(req)?;
        if r.item_count < 0
            || out_cap < 0
            || out_steps.is_null()
            || !out_steps.is_aligned()
            || out_written.is_null()
            || !out_written.is_aligned()
        {
            return Err(VnStatus::InvalidArg);
        }
        let cap = usize::try_from(out_cap).map_err(|_| VnStatus::InvalidArg)?;
        let mut core_buf =
            vec![zero_blur_step(); cap.min(usize::try_from(r.item_count).unwrap_or(0))];
        let input = ProgressiveBlurCascadeInput {
            item_count: r.item_count,
            base_delay_ms: r.base_delay_ms,
            direction: r.direction,
            is_menu_list: r.is_menu_list != 0,
        };
        let written = compute_progressive_blur_cascade(input, &mut core_buf)
            .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_steps` is non-null, aligned, and has capacity `cap >= written`.
        let dst = unsafe { slice::from_raw_parts_mut(out_steps, written) };
        for (slot, item) in dst.iter_mut().zip(core_buf) {
            *slot = blur_step_to_pod(item);
        }
        write_aligned_v2(out_written, i32::try_from(written).unwrap_or(i32::MAX))
    })
}

/// Calculates analog clock face radius (`vn_analog_clock_calculate_face_radius`).
///
/// # Safety
/// `out_radius` must be non-null, 8-byte aligned, and writable.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_analog_clock_calculate_face_radius(
    width: f64,
    height: f64,
    face_padding: f64,
    out_radius: *mut f64,
) -> i32 {
    ffi_guard(|| {
        write_aligned_v2(
            out_radius,
            analog_clock_calculate_face_radius(width, height, face_padding),
        )
    })
}

/// Computes analog clock hand angles (`vn_analog_clock_compute_hand_angles_v2`).
///
/// # Safety
/// `req` and `out_angles` must be non-null and naturally aligned.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_analog_clock_compute_hand_angles_v2(
    req: *const VnClockHandAnglesRequest,
    out_angles: *mut VnClockHandAnglesOut,
) -> i32 {
    ffi_guard(|| {
        let r = read_aligned_v2(req)?;
        let (hour_angle, minute_angle, second_angle) =
            analog_clock_compute_hand_angles(r.hour, r.minute, r.second, r.millisecond);
        write_aligned_v2(
            out_angles,
            VnClockHandAnglesOut {
                hour_angle,
                minute_angle,
                second_angle,
            },
        )
    })
}

/// Computes update pulse RGB accent (`vn_animation_compute_update_pulse_rgb`).
///
/// # Safety
/// `out_r`, `out_g`, and `out_b` must be non-null and writable.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
        // SAFETY: All three output pointers checked non-null above.
        unsafe {
            ptr::write(out_r, r);
            ptr::write(out_g, g);
            ptr::write(out_b, b);
        }
        Ok(())
    })
}

/// Computes elastic slider overscroll squash/stretch (`vn_animation_compute_elastic_slider_overscroll_v2`).
///
/// # Safety
/// `req` and `out_scale` must be non-null and naturally aligned.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_animation_compute_elastic_slider_overscroll_v2(
    req: *const VnElasticSliderOverscrollRequest,
    out_scale: *mut VnElasticSliderOverscrollOut,
) -> i32 {
    ffi_guard(|| {
        let r = read_aligned_v2(req)?;
        let mode = if r.reduced_motion != 0 {
            MotionMode::Reduced
        } else {
            MotionMode::Normal
        };
        let (scale_x, scale_y) = elastic_slider_overscroll(r.overflow_px, r.usable_width, mode);
        write_aligned_v2(out_scale, VnElasticSliderOverscrollOut { scale_x, scale_y })
    })
}

/// Computes elastic slider metrics (`vn_elastic_slider_compute_metrics_v2`).
///
/// # Safety
/// `req` and `out_metrics` must be non-null and naturally aligned.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_elastic_slider_compute_metrics_v2(
    req: *const VnElasticSliderMetricsRequest,
    out_metrics: *mut VnElasticSliderMetricsOut,
) -> i32 {
    ffi_guard(|| {
        let r = read_aligned_v2(req)?;
        let m = elastic_slider_compute_metrics(r.value, r.min_val, r.max_val, r.tick_freq);
        write_aligned_v2(
            out_metrics,
            VnElasticSliderMetricsOut {
                fraction: m.fraction,
                effective_step: m.effective_step,
                snapped_value: m.snapped_value,
                tick_count: m.tick_count,
                pad0: 0,
            },
        )
    })
}

/// Computes elastic slider indicator layout (`vn_elastic_slider_compute_indicator_layout_v2`).
///
/// # Safety
/// `req` and `out_layout` must be non-null and naturally aligned.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_elastic_slider_compute_indicator_layout_v2(
    req: *const VnElasticSliderLayoutRequest,
    out_layout: *mut VnElasticSliderLayoutOut,
) -> i32 {
    ffi_guard(|| {
        let r = read_aligned_v2(req)?;
        let layout = elastic_slider_compute_indicator_layout(&ElasticSliderLayoutInput {
            value: r.value,
            min_val: r.min_val,
            max_val: r.max_val,
            width: r.width,
            track_edge_pad: r.track_edge_pad,
            indicator_width: r.indicator_width,
        })
        .map_err(|e| VnStatus::from(&e))?;
        write_aligned_v2(
            out_layout,
            VnElasticSliderLayoutOut {
                target_left: layout.target_left,
                fill_width: layout.fill_width,
            },
        )
    })
}

/// Interpolates media playback progress ticks (`vn_progress_interpolate_ticks_v2`).
///
/// # Safety
/// `req` and `out_progress` must be non-null and naturally aligned.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_progress_interpolate_ticks_v2(
    req: *const VnProgressInterpolateRequest,
    out_progress: *mut VnProgressInterpolateOut,
) -> i32 {
    ffi_guard(|| {
        let r = read_aligned_v2(req)?;
        let (display_ticks, ratio) = progress_interpolate_ticks(&ProgressInterpolateInput {
            last_position_ticks: r.last_position_ticks,
            duration_ticks: r.duration_ticks,
            elapsed_ticks: r.elapsed_ticks,
            playback_rate: r.playback_rate,
            is_playing: r.is_playing != 0,
            is_throttled: r.is_throttled != 0,
            is_web_or_youtube: r.is_web_or_youtube != 0,
        });
        write_aligned_v2(
            out_progress,
            VnProgressInterpolateOut {
                display_ticks,
                ratio,
            },
        )
    })
}

/// Computes clipboard card entrance delay (`vn_clipboard_motion_card_delay`).
///
/// # Safety
/// `out_delay_ms` must be non-null, 4-byte aligned, and writable.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub unsafe extern "system" fn vn_clipboard_motion_card_delay(
    item_index: i32,
    animated_count: i32,
    base_delay_ms: i32,
    out_delay_ms: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_aligned_v2(
            out_delay_ms,
            clipboard_motion_card_delay(item_index, animated_count, base_delay_ms),
        )
    })
}
