//! Pure safe animation, spring, bezier, karaoke, morph, and UI motion math.

use crate::VnCoreError;

const NATURAL_FREQUENCY: f64 = 12.0;
const SPRING_STIFFNESS: f64 = 105.0;
const SPRING_DAMPING: f64 = 28.0;
const SETTLE_THRESHOLD: f64 = 0.0012;
const VELOCITY_SETTLE: f64 = 0.004;
const TARGET_FOLLOW_SPEED: f64 = 30.0;
const MAX_VELOCITY: f64 = 2.4;
const MAX_STEP_PER_FRAME: f64 = 0.030;
const REFERENCE_FRAME_SECONDS: f64 = 0.016_666_7;
const SETTLE_FRAMES_REQUIRED: i32 = 3;
const TIMEOUT_MS: f64 = 1400.0;
const MIN_FRAME_SECONDS: f64 = 0.001;
const MAX_FRAME_SECONDS: f64 = 0.033;
const MIN_RATE: f64 = 0.5;
const MAX_RATE: f64 = 3.0;
const PULSE_PERIOD_MS: f64 = 3000.0;
const CONTOUR_STACK_CAP: usize = 256;

/// Motion preference controlling animated vs instantaneous transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotionMode {
    /// Standard animated motion curves.
    Normal,
    /// Reduced-motion accessibility mode (zero-duration snap).
    Reduced,
}

/// Progress-bar spring integrator state matching `VnProgressSpringState`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProgressSpringState {
    /// Current rendered progress ratio in `[0.0, 1.0]`.
    pub display_ratio: f64,
    /// Authoritative target ratio in `[0.0, 1.0]`.
    pub target_ratio: f64,
    /// Exponentially filtered spring target ratio.
    pub spring_target_ratio: f64,
    /// Current spring velocity.
    pub velocity: f64,
    /// Consecutive frames within the settle threshold.
    pub settle_frames: i32,
}

/// Volume HUD layout output matching `VnVolumeHudLayoutOut`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolumeHudLayout {
    /// Rounded volume percentage `0..=100`.
    pub percentage: i32,
    /// Count of lit tick segments.
    pub active_ticks: i32,
    /// Index of the first highlighted tick near the active edge.
    pub highlight_start_tick: i32,
    /// Segoe Fluent icon codepoint (`0xE74F`, `0xE993..=0xE995`).
    pub icon_codepoint: i32,
    /// Computed horizontal label offset in DIPs.
    pub label_offset_x: f64,
}

/// Input parameters for computing Volume HUD layout state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolumeHudStateInput {
    /// Normalized volume `[0.0, 1.0]`.
    pub volume: f64,
    /// Whether audio output is muted.
    pub muted: bool,
    /// Total number of tick segments (`> 0`).
    pub tick_count: i32,
    /// Track width in DIPs.
    pub track_width: f64,
    /// Label width in DIPs.
    pub label_width: f64,
    /// Minimum left X offset for the label.
    pub min_left_x: f64,
}

/// Input parameters for computing Volume HUD per-tick palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolumeHudPaletteInput {
    /// Total number of tick segments (`> 0`).
    pub tick_count: i32,
    /// Number of active lit ticks.
    pub active_ticks: i32,
    /// Optional vibrant media tint RGB.
    pub media_rgb: Option<[u8; 3]>,
}

/// Volume HUD overscroll spring transform parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolumeHudOverscroll {
    /// Horizontal scale factor.
    pub scale_x: f64,
    /// Vertical scale factor.
    pub scale_y: f64,
    /// Horizontal translation in DIPs.
    pub translate_x: f64,
    /// Transform origin X in `[0.0, 1.0]`.
    pub origin_x: f64,
}

/// Input parameters for Volume HUD transition calculation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolumeHudTransitionInput {
    /// Whether the HUD is entering (`true`) or exiting (`false`).
    pub entering: bool,
    /// Whether the notch is in compact island mode.
    pub island_mode: bool,
    /// Whether blur transitions are enabled.
    pub enable_blur: bool,
    /// Collapsed pill width in DIPs.
    pub collapsed_width: f64,
    /// Collapsed pill height in DIPs.
    pub collapsed_height: f64,
    /// Collapsed pill corner radius in DIPs.
    pub collapsed_radius: f64,
}

/// Computed Volume HUD enter/exit transition parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolumeHudTransitionParams {
    /// Starting horizontal scale of the HUD.
    pub hud_from_scale_x: f64,
    /// Starting vertical scale of the HUD.
    pub hud_from_scale_y: f64,
    /// Ending horizontal scale of the HUD.
    pub hud_to_scale_x: f64,
    /// Ending vertical scale of the HUD.
    pub hud_to_scale_y: f64,
    /// Starting vertical translation of the HUD.
    pub hud_from_translate_y: f64,
    /// Ending vertical translation of the HUD.
    pub hud_to_translate_y: f64,
    /// Starting blur radius of the HUD.
    pub hud_from_blur: f64,
    /// Ending blur radius of the HUD.
    pub hud_to_blur: f64,
    /// Target scale of underlying media content.
    pub media_to_scale: f64,
    /// Target blur radius of underlying media content.
    pub media_to_blur: f64,
    /// Target container width in DIPs.
    pub target_width: f64,
    /// Target container height in DIPs.
    pub target_height: f64,
    /// Target container corner radius in DIPs.
    pub target_corner_radius: f64,
    /// Container morph animation duration in milliseconds.
    pub morph_duration_ms: i32,
    /// Content fade animation duration in milliseconds.
    pub fade_duration_ms: i32,
}

/// Input parameters for category pill spring motion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CategoryPillMotionInput {
    /// Current pill X offset.
    pub current_x: f64,
    /// Current pill width.
    pub current_width: f64,
    /// Target pill X offset.
    pub target_x: f64,
    /// Target pill width (`> 0`).
    pub target_width: f64,
    /// Motion preference mode.
    pub motion_mode: MotionMode,
}

/// Computed category pill spring motion parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CategoryPillMotion {
    /// Initial horizontal scale factor.
    pub start_scale_x: f64,
    /// Peak stretch horizontal scale factor.
    pub peak_scale_x: f64,
    /// Settle overshoot horizontal scale factor.
    pub settle_overshoot_scale_x: f64,
    /// Mid-flight vertical compression scale factor.
    pub dip_scale_y: f64,
    /// Rebound vertical scale factor.
    pub rebound_scale_y: f64,
    /// Content pop scale factor.
    pub content_pop_scale: f64,
    /// Peak glow opacity.
    pub glow_peak_opacity: f64,
    /// Peak timestamp in milliseconds.
    pub peak_time_ms: i32,
    /// Settle overshoot timestamp in milliseconds.
    pub settle_overshoot_time_ms: i32,
    /// Total animation duration in milliseconds.
    pub duration_ms: i32,
}

/// Input parameters for settings toggle switch motion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SettingsSwitchInput {
    /// Switch track width in DIPs.
    pub track_width: f64,
    /// Switch thumb width in DIPs.
    pub thumb_width: f64,
    /// Horizontal margin inside track.
    pub margin_x: f64,
    /// Whether the switch is toggled on.
    pub is_checked: bool,
    /// Whether the switch is currently pressed.
    pub is_pressed: bool,
    /// Motion preference mode.
    pub motion_mode: MotionMode,
}

/// Computed settings toggle switch motion parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SettingsSwitchMotion {
    /// Target thumb X offset.
    pub target_x: f64,
    /// Peak horizontal stretch scale.
    pub peak_scale_x: f64,
    /// Mid-flight vertical dip scale.
    pub dip_scale_y: f64,
    /// Rebound horizontal scale.
    pub rebound_scale_x: f64,
    /// Rebound vertical scale.
    pub rebound_scale_y: f64,
    /// Pressed horizontal scale.
    pub press_scale_x: f64,
    /// Pressed vertical scale.
    pub press_scale_y: f64,
    /// Pressed horizontal shift in DIPs.
    pub press_shift_x: f64,
    /// Peak timestamp in milliseconds.
    pub peak_time_ms: i32,
    /// Rebound timestamp in milliseconds.
    pub rebound_time_ms: i32,
    /// Total duration in milliseconds.
    pub duration_ms: i32,
}

/// Computed Spotlight quick-actions panel slide motion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuickActionsSlideMotion {
    /// Starting X offset of the results pane.
    pub results_from_x: f64,
    /// Ending X offset of the results pane.
    pub results_to_x: f64,
    /// Starting X offset of the quick-actions pane.
    pub actions_from_x: f64,
    /// Ending X offset of the quick-actions pane.
    pub actions_to_x: f64,
    /// Per-item horizontal slide offset.
    pub item_slide_x: f64,
    /// Exit phase duration in milliseconds.
    pub exit_duration_ms: i32,
    /// Enter phase duration in milliseconds.
    pub enter_duration_ms: i32,
    /// Stagger delay step between items in milliseconds.
    pub stagger_step_ms: i32,
}

/// Input parameters for clipboard card reflow offset calculation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClipboardReflowInput {
    /// Card origin X coordinate.
    pub origin_x: f64,
    /// Rendered horizontal offset.
    pub rendered_offset_x: f64,
    /// Current scroll offset.
    pub scroll_offset: f64,
    /// Previous visual X coordinate.
    pub previous_x: f64,
    /// Whether a previous layout pass exists.
    pub has_previous_layout: bool,
    /// Previous layout X coordinate.
    pub previous_layout_x: f64,
    /// Whether the item retains the same render transform.
    pub same_transform: bool,
}

/// Output of clipboard card reflow offset calculation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClipboardReflowResult {
    /// New logical layout X coordinate.
    pub layout_x: f64,
    /// Delta offset for spring animation.
    pub offset_x: f64,
    /// Whether the card should animate to its new position.
    pub should_animate: bool,
}

/// Input parameters for contour arc-length resampling.
#[derive(Debug, Clone, Copy)]
pub struct MorphSampleInput<'a> {
    /// Flat interleaved `[x0, y0, x1, y1, ...]` source vertices.
    pub raw_xy: &'a [f64],
    /// Affine 2D transform `[m11, m12, m21, m22, ox, oy]`.
    pub matrix6: [f64; 6],
    /// Whether to close the polyline back to its first vertex.
    pub is_closed: bool,
    /// Desired number of resampled points (`> 0`).
    pub sample_count: usize,
}

/// Input parameters for morph point interpolation or procedural gear fallback.
#[derive(Debug, Clone, Copy)]
pub struct MorphComputeInput<'a> {
    /// Optional source contour `[x, y, ...]`.
    pub from_xy: Option<&'a [f64]>,
    /// Optional destination contour `[x, y, ...]`.
    pub to_xy: Option<&'a [f64]>,
    /// Center point `(x, y)` fallback when a contour is omitted.
    pub center: (f64, f64),
    /// Normalized morph progress `[0.0, 1.0]`.
    pub progress: f64,
    /// Desired point count (`> 0`).
    pub sample_count: usize,
}

/// Output summary of contour resampling for morphing icons.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SampledContourStats {
    /// Mean X coordinate of sampled points.
    pub center_x: f64,
    /// Mean Y coordinate of sampled points.
    pub center_y: f64,
    /// Minimum X coordinate of sampled points.
    pub min_x: f64,
    /// Axis-aligned bounding-box area of sampled points.
    pub bbox_area: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Point2d {
    x: f64,
    y: f64,
}

/// Samples a cubic Bezier easing curve `(0,0) -> (p1,0) -> (p2,1) -> (1,1)` into `out_values`.
///
/// Writes `intervals + 1` samples covering `t = 0.0` through `t = 1.0`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `intervals == 0` or `out_values.len() <= intervals`.
pub fn bezier_samples(
    p1: f64,
    p2: f64,
    intervals: usize,
    out_values: &mut [f64],
) -> Result<(), VnCoreError> {
    if intervals == 0 || out_values.len() <= intervals {
        return Err(VnCoreError::InvalidArg(
            "invalid intervals or output buffer too small for bezier samples",
        ));
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "UI bezier interval counts fit comfortably within f64 53-bit mantissa"
    )]
    let inv = 1.0 / (intervals as f64);
    let coefs = (1.0 + 3.0 * p1 - 3.0 * p2, 3.0 * p2 - 6.0 * p1, 3.0 * p1);
    let (chunks, remainder) = out_values[..intervals].as_chunks_mut::<4>();
    for (chunk_idx, chunk) in chunks.iter_mut().enumerate() {
        for (sub_idx, dst) in chunk.iter_mut().enumerate() {
            #[allow(
                clippy::cast_precision_loss,
                reason = "Interval index fits within f64 53-bit mantissa"
            )]
            let t = ((chunk_idx * 4 + sub_idx) as f64) * inv;
            *dst = t * (coefs.2 + t * (coefs.1 + coefs.0 * t));
        }
    }
    let rem_base = chunks.len() * 4;
    for (offset, dst) in remainder.iter_mut().enumerate() {
        #[allow(
            clippy::cast_precision_loss,
            reason = "Interval index fits within f64 53-bit mantissa"
        )]
        let t = ((rem_base + offset) as f64) * inv;
        let inv_t = 1.0 - t;
        *dst = 3.0 * inv_t * inv_t * t * p1 + 3.0 * inv_t * t * t * p2 + t * t * t;
    }
    out_values[intervals] = 1.0;
    Ok(())
}

/// Computes per-word karaoke progress (`-1.0` future, `-2.0` finished, `[0, 1)` active).
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if slices are empty or mismatched in length.
pub fn karaoke_progress(
    position: f64,
    starts: &[f64],
    ends: &[f64],
    out_progress: &mut [f64],
) -> Result<(), VnCoreError> {
    let count = starts.len();
    if count == 0 || ends.len() != count || out_progress.len() < count {
        return Err(VnCoreError::InvalidArg(
            "invalid slice lengths for karaoke progress",
        ));
    }

    let (s_chunks, s_rem) = starts.as_chunks::<4>();
    let (e_chunks, e_rem) = ends.as_chunks::<4>();
    let (o_chunks, o_rem) = out_progress[..count].as_chunks_mut::<4>();

    for ((sc, ec), oc) in s_chunks.iter().zip(e_chunks).zip(o_chunks) {
        for i in 0..4 {
            oc[i] = eval_karaoke_word(position, sc[i], ec[i]);
        }
    }
    for ((&s, &e), dst) in s_rem.iter().zip(e_rem).zip(o_rem) {
        *dst = eval_karaoke_word(position, s, e);
    }
    Ok(())
}

#[inline]
fn eval_karaoke_word(position: f64, start: f64, end: f64) -> f64 {
    if position < start {
        -1.0
    } else if position >= end {
        -2.0
    } else {
        (position - start) / (end - start)
    }
}

fn step_response(damping_ratio: f64, damped_frequency: f64, t: f64) -> f64 {
    if damping_ratio >= 1.0 || damped_frequency <= 1e-9 {
        return 1.0 - (-NATURAL_FREQUENCY * t).exp() * (1.0 + NATURAL_FREQUENCY * t);
    }
    let decay = (-damping_ratio * NATURAL_FREQUENCY * t).exp();
    let phase = damped_frequency * t;
    1.0 - decay * (phase.cos() + damping_ratio * NATURAL_FREQUENCY / damped_frequency * phase.sin())
}

/// Builds cubic Hermite polynomial segments (`a + b*t + c*t^2 + d*t^3`) for a damped spring.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `out_coefficients.len()` is not a positive multiple of 4
/// or `damping_ratio` is outside `(0.0, 1.0]`.
pub fn damped_spring_build_segments(
    damping_ratio: f64,
    out_coefficients: &mut [f64],
) -> Result<(), VnCoreError> {
    let count = out_coefficients.len();
    if count < 4
        || !count.is_multiple_of(4)
        || !damping_ratio.is_finite()
        || damping_ratio <= 0.0
        || damping_ratio > 1.0
    {
        return Err(VnCoreError::InvalidArg(
            "invalid damping ratio or coefficient buffer length",
        ));
    }
    let segments = count / 4;
    fill_spring_segments(damping_ratio, segments, out_coefficients);
    Ok(())
}

fn fill_spring_segments(damping_ratio: f64, segments: usize, out_coefficients: &mut [f64]) {
    #[allow(
        clippy::cast_precision_loss,
        reason = "Segment count fits within f64 53-bit mantissa"
    )]
    let interval = 1.0 / (segments as f64);
    let frequency = NATURAL_FREQUENCY * (1.0 - damping_ratio * damping_ratio).max(0.0).sqrt();
    let end_response = step_response(damping_ratio, frequency, 1.0);
    let (mut prev_val, mut prev_slope) = (0.0, 0.0);

    for i in 0..=segments {
        let (val, slope) = spring_node_value_slope(
            (i, segments),
            interval,
            damping_ratio,
            (frequency, end_response),
        );
        if i > 0 {
            let delta = val - prev_val;
            out_coefficients[(i - 1) * 4..i * 4].copy_from_slice(&[
                prev_val,
                prev_slope,
                3.0 * delta - 2.0 * prev_slope - slope,
                -2.0 * delta + prev_slope + slope,
            ]);
        }
        (prev_val, prev_slope) = (val, slope);
    }
}

fn spring_node_value_slope(
    idx_segments: (usize, usize),
    interval: f64,
    damping_ratio: f64,
    freq_end: (f64, f64),
) -> (f64, f64) {
    let (i, segments) = idx_segments;
    let (frequency, end_response) = freq_end;
    #[allow(
        clippy::cast_precision_loss,
        reason = "Segment index fits within f64 53-bit mantissa"
    )]
    let time = if i == segments {
        0.0
    } else {
        1.0 - (i as f64) * interval
    };
    let val = match i {
        0 => 0.0,
        x if x == segments => 1.0,
        _ => 1.0 - step_response(damping_ratio, frequency, time) / end_response,
    };
    let decay = (-damping_ratio * NATURAL_FREQUENCY * time).exp();
    let derivative = if frequency <= 1e-9 {
        NATURAL_FREQUENCY * NATURAL_FREQUENCY * time * decay
    } else {
        NATURAL_FREQUENCY * NATURAL_FREQUENCY * decay * (frequency * time).sin() / frequency
    };
    (val, derivative * interval / end_response)
}

/// Integrates one frame step of the progress-bar spring and returns `true` when settled or timed out.
#[inline]
pub fn progress_spring_step(
    state: &mut ProgressSpringState,
    frame_seconds: f64,
    playback_rate: f64,
    elapsed_ms: f64,
) -> bool {
    state.target_ratio = if state.target_ratio.is_finite() {
        state.target_ratio.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if !(state.display_ratio * 0.0 + state.spring_target_ratio * 0.0 + state.velocity * 0.0)
        .is_finite()
    {
        snap_progress_spring(state);
        return true;
    }
    state.settle_frames = state.settle_frames.max(0);

    let dt = if frame_seconds.is_finite() {
        frame_seconds
    } else {
        MIN_FRAME_SECONDS
    }
    .clamp(MIN_FRAME_SECONDS, MAX_FRAME_SECONDS);
    let rate = if playback_rate.is_finite() && playback_rate > 0.0 {
        playback_rate
    } else {
        1.0
    }
    .clamp(MIN_RATE, MAX_RATE);
    integrate_progress_spring(state, dt * rate, elapsed_ms)
}

#[cold]
#[inline(never)]
fn snap_progress_spring(state: &mut ProgressSpringState) {
    state.display_ratio = state.target_ratio;
    state.spring_target_ratio = state.target_ratio;
    state.velocity = 0.0;
    state.settle_frames = 0;
}

#[inline]
fn integrate_progress_spring(
    state: &mut ProgressSpringState,
    scaled_dt: f64,
    elapsed_ms: f64,
) -> bool {
    const INV_REF_FRAME: f64 = 1.0 / REFERENCE_FRAME_SECONDS;
    let target_follow = 1.0 - (-TARGET_FOLLOW_SPEED * scaled_dt).exp();
    state.spring_target_ratio += (state.target_ratio - state.spring_target_ratio) * target_follow;
    let force = SPRING_STIFFNESS * (state.spring_target_ratio - state.display_ratio)
        - SPRING_DAMPING * state.velocity;
    state.velocity = (state.velocity + force * scaled_dt).clamp(-MAX_VELOCITY, MAX_VELOCITY);

    let previous = state.display_ratio;
    state.display_ratio += state.velocity * scaled_dt;
    let step = state.display_ratio - previous;
    let max_step = MAX_STEP_PER_FRAME * (scaled_dt * INV_REF_FRAME);
    if step.abs() > max_step {
        state.display_ratio = previous + max_step.copysign(step);
    }
    if (previous - state.spring_target_ratio) * (state.display_ratio - state.spring_target_ratio)
        < 0.0
    {
        state.display_ratio = state.spring_target_ratio;
        state.velocity = 0.0;
    }

    if (state.target_ratio - state.display_ratio).abs() < SETTLE_THRESHOLD
        && state.velocity.abs() < VELOCITY_SETTLE
    {
        state.settle_frames += 1;
    } else {
        state.settle_frames = 0;
    }
    finalize_progress_spring(state, elapsed_ms)
}

#[inline]
fn finalize_progress_spring(state: &mut ProgressSpringState, elapsed_ms: f64) -> bool {
    let finished = state.settle_frames >= SETTLE_FRAMES_REQUIRED
        || !elapsed_ms.is_finite()
        || elapsed_ms > TIMEOUT_MS;
    if finished {
        state.display_ratio = state.target_ratio;
        state.velocity = 0.0;
        state.settle_frames = 0;
    }
    state.display_ratio = state.display_ratio.clamp(0.0, 1.0);
    finished
}

/// Computes clamped volume fill bar width (`0.0` on non-finite inputs).
#[must_use]
pub fn volume_fill_width(width: f64, level: f64) -> f64 {
    if !width.is_finite() || !level.is_finite() {
        return 0.0;
    }
    width.max(0.0) * level.clamp(0.0, 1.0)
}

/// Computes the update-badge cosine pulse RGB color at `elapsed_ms`.
#[must_use]
pub fn update_pulse_rgb(elapsed_ms: f64) -> [u8; 3] {
    let e = if elapsed_ms.is_finite() && elapsed_ms >= 0.0 {
        elapsed_ms
    } else {
        0.0
    };
    let phase = (e % PULSE_PERIOD_MS) / PULSE_PERIOD_MS;
    let mix = 0.5 - 0.5 * (phase * std::f64::consts::TAU).cos();
    [
        round_to_u8(48.0 + (255.0 - 48.0) * mix),
        round_to_u8(209.0 + (255.0 - 209.0) * mix),
        round_to_u8(88.0 + (255.0 - 88.0) * mix),
    ]
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Result is explicitly clamped to [0.0, 255.0] before casting to u8"
)]
fn round_to_u8(val: f64) -> u8 {
    val.round().clamp(0.0, 255.0) as u8
}

/// Computes Volume HUD layout metrics and per-tick states (`0 = off, 1 = active, 2 = highlight`).
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `tick_count <= 0`, or `VnCoreError::BufferTooSmall`
/// if `out_tick_states.len() < tick_count`.
pub fn volume_hud_state(
    input: &VolumeHudStateInput,
    out_tick_states: &mut [u8],
) -> Result<VolumeHudLayout, VnCoreError> {
    if input.tick_count <= 0 {
        return Err(VnCoreError::InvalidArg("tick_count must be positive"));
    }
    let count = usize::try_from(input.tick_count)
        .map_err(|_| VnCoreError::InvalidArg("tick_count out of range"))?;
    if out_tick_states.len() < count {
        return Err(VnCoreError::BufferTooSmall {
            required: u32::try_from(count).unwrap_or(u32::MAX),
        });
    }

    let clamped_vol = if input.volume.is_finite() {
        input.volume.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let effective_vol = if input.muted { 0.0 } else { clamped_vol };
    let layout = compute_hud_layout_metrics(input, effective_vol);

    for (i, slot) in out_tick_states[..count].iter_mut().enumerate() {
        let idx = i32::try_from(i).unwrap_or(i32::MAX);
        *slot = if idx >= layout.active_ticks {
            0
        } else if idx >= layout.highlight_start_tick {
            2
        } else {
            1
        };
    }
    Ok(layout)
}

fn compute_hud_layout_metrics(input: &VolumeHudStateInput, effective_vol: f64) -> VolumeHudLayout {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Percentage and active tick counts are clamped to [0, max] before casting to i32"
    )]
    let percentage = (effective_vol * 100.0).round().clamp(0.0, 100.0) as i32;
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Tick count fits within f64 53-bit mantissa and result is clamped to [0, tick_count]"
    )]
    let raw_active = (effective_vol * f64::from(input.tick_count))
        .round()
        .clamp(0.0, f64::from(input.tick_count)) as i32;
    let active = if effective_vol > 0.005 && raw_active == 0 {
        1
    } else {
        raw_active
    };
    let safe_track = clamp_positive_or(input.track_width, 160.0);
    let safe_label = clamp_positive_or(input.label_width, 28.0);
    let safe_min_x = if input.min_left_x.is_finite() && input.min_left_x >= 0.0 {
        input.min_left_x.min(1e6)
    } else {
        30.0
    };
    let raw_x = (f64::from(active) / f64::from(input.tick_count)) * safe_track - safe_label;
    VolumeHudLayout {
        percentage,
        active_ticks: active,
        highlight_start_tick: (active - 5).max(0),
        icon_codepoint: select_volume_icon(input.muted, effective_vol),
        label_offset_x: raw_x.clamp(safe_min_x, safe_min_x.max(safe_track - safe_label)),
    }
}

#[inline]
fn select_volume_icon(muted: bool, effective_vol: f64) -> i32 {
    if muted || effective_vol <= 0.01 {
        0xE74F
    } else if effective_vol < 0.33 {
        0xE993
    } else if effective_vol < 0.66 {
        0xE994
    } else {
        0xE995
    }
}

#[inline]
fn clamp_positive_or(v: f64, fallback: f64) -> f64 {
    if v.is_finite() && v > 0.0 {
        v.min(1e6)
    } else {
        fallback
    }
}

/// Computes per-tick ARGB colors and vertical scale factors for the Volume HUD.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `tick_count <= 0` or `VnCoreError::BufferTooSmall`
/// if output slices have fewer than `tick_count` elements.
pub fn volume_hud_palette(
    input: &VolumeHudPaletteInput,
    out_argb: &mut [u32],
    out_scale_y: &mut [f64],
) -> Result<(), VnCoreError> {
    if input.tick_count <= 0 {
        return Err(VnCoreError::InvalidArg("tick_count must be positive"));
    }
    let count = usize::try_from(input.tick_count)
        .map_err(|_| VnCoreError::InvalidArg("tick_count out of range"))?;
    if out_argb.len() < count || out_scale_y.len() < count {
        return Err(VnCoreError::BufferTooSmall {
            required: u32::try_from(count).unwrap_or(u32::MAX),
        });
    }
    let clamped_active = input.active_ticks.clamp(0, input.tick_count);
    let (start_rgb, end_rgb) = resolve_palette_endpoints(input.media_rgb);
    let denom = (clamped_active - 1).max(1);
    for i in 0..count {
        let idx = i32::try_from(i).unwrap_or(i32::MAX);
        (out_argb[i], out_scale_y[i]) =
            compute_palette_tick(idx, clamped_active, denom, (&start_rgb, &end_rgb));
    }
    Ok(())
}

fn resolve_palette_endpoints(media_rgb: Option<[u8; 3]>) -> ([f64; 3], [f64; 3]) {
    match media_rgb {
        Some([r, g, b]) => {
            let s = [f64::from(r), f64::from(g), f64::from(b)];
            (s, [s[0] * 0.65, s[1] * 0.65, s[2] * 0.65])
        }
        None => ([255.0; 3], [204.0; 3]),
    }
}

fn compute_palette_tick(
    idx: i32,
    clamped_active: i32,
    denom: i32,
    endpoints: (&[f64; 3], &[f64; 3]),
) -> (u32, f64) {
    if idx >= clamped_active {
        return (0x38FF_FFFF, 0.86);
    }
    let t = if clamped_active <= 1 {
        0.0
    } else {
        f64::from(idx) / f64::from(denom)
    };
    let (start_rgb, end_rgb) = endpoints;
    let c =
        [0, 1, 2].map(|k| u32::from(round_to_u8(start_rgb[k] + (end_rgb[k] - start_rgb[k]) * t)));
    let scale = match (clamped_active - 1) - idx {
        0 => 1.18,
        1 => 1.12,
        2 => 1.06,
        _ => 1.0,
    };
    ((0xFF << 24) | (c[0] << 16) | (c[1] << 8) | c[2], scale)
}

/// Computes Volume HUD overscroll spring deformation when pushing past `0%` or `100%`.
#[must_use]
pub fn volume_overscroll_spring(current_volume: f64, step_delta: f64) -> VolumeHudOverscroll {
    let vol = if current_volume.is_finite() {
        current_volume.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let delta = if step_delta.is_finite() {
        step_delta.clamp(-10.0, 10.0)
    } else {
        0.0
    };
    let raw = vol + delta;
    if raw > 1.0001 {
        let intensity = ((raw - 1.0) / 0.15).clamp(0.35, 1.0);
        VolumeHudOverscroll {
            scale_x: 1.0 + 0.055 * intensity,
            scale_y: 1.0 - 0.035 * intensity,
            translate_x: 4.5 * intensity,
            origin_x: 0.0,
        }
    } else if raw < -0.0001 {
        let intensity = ((-raw) / 0.15).clamp(0.35, 1.0);
        VolumeHudOverscroll {
            scale_x: 1.0 - 0.045 * intensity,
            scale_y: 1.0 + 0.030 * intensity,
            translate_x: -4.5 * intensity,
            origin_x: 1.0,
        }
    } else {
        VolumeHudOverscroll {
            scale_x: 1.0,
            scale_y: 1.0,
            translate_x: 0.0,
            origin_x: 0.5,
        }
    }
}

/// Computes Volume HUD enter/exit morph and blur transition parameters.
#[must_use]
pub fn volume_hud_transition(input: &VolumeHudTransitionInput) -> VolumeHudTransitionParams {
    let base_w = clamp_positive_or(input.collapsed_width, 196.0);
    let base_h = clamp_positive_or(input.collapsed_height, 32.0);
    let base_r = if input.collapsed_radius.is_finite() && input.collapsed_radius >= 0.0 {
        input.collapsed_radius.min(1e6)
    } else {
        14.0
    };
    if input.entering {
        build_hud_enter_transition(base_w, base_h, base_r, input)
    } else {
        build_hud_exit_transition(base_w, base_h, base_r, input.enable_blur)
    }
}

fn build_hud_enter_transition(
    base_w: f64,
    base_h: f64,
    base_r: f64,
    input: &VolumeHudTransitionInput,
) -> VolumeHudTransitionParams {
    let target_h = base_h + 20.0;
    let target_r = if input.island_mode {
        target_h * 0.5
    } else {
        base_r.max(18.0)
    };
    VolumeHudTransitionParams {
        hud_from_scale_x: 0.86,
        hud_from_scale_y: 0.78,
        hud_to_scale_x: 1.0,
        hud_to_scale_y: 1.0,
        hud_from_translate_y: -6.0,
        hud_to_translate_y: 0.0,
        hud_from_blur: if input.enable_blur { 10.0 } else { 0.0 },
        hud_to_blur: 0.0,
        media_to_scale: 0.76,
        media_to_blur: if input.enable_blur { 7.0 } else { 0.0 },
        target_width: base_w + 44.0,
        target_height: target_h,
        target_corner_radius: target_r,
        morph_duration_ms: 350,
        fade_duration_ms: 240,
    }
}

fn build_hud_exit_transition(
    base_w: f64,
    base_h: f64,
    base_r: f64,
    enable_blur: bool,
) -> VolumeHudTransitionParams {
    VolumeHudTransitionParams {
        hud_from_scale_x: 1.0,
        hud_from_scale_y: 1.0,
        hud_to_scale_x: 0.88,
        hud_to_scale_y: 0.76,
        hud_from_translate_y: 0.0,
        hud_to_translate_y: -5.5,
        hud_from_blur: 0.0,
        hud_to_blur: if enable_blur { 9.0 } else { 0.0 },
        media_to_scale: 1.0,
        media_to_blur: 0.0,
        target_width: base_w,
        target_height: base_h,
        target_corner_radius: base_r,
        morph_duration_ms: 340,
        fade_duration_ms: 220,
    }
}

/// Computes category pill spring stretch/squish motion parameters.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `input.target_width` is non-finite or `<= 0.0`.
pub fn category_pill_motion(
    input: &CategoryPillMotionInput,
) -> Result<CategoryPillMotion, VnCoreError> {
    if !input.target_width.is_finite() || input.target_width <= 0.0 {
        return Err(VnCoreError::InvalidArg(
            "target_width must be positive and finite",
        ));
    }
    if input.motion_mode == MotionMode::Reduced {
        return Ok(CategoryPillMotion {
            start_scale_x: 1.0,
            peak_scale_x: 1.0,
            settle_overshoot_scale_x: 1.0,
            dip_scale_y: 1.0,
            rebound_scale_y: 1.0,
            content_pop_scale: 1.0,
            glow_peak_opacity: 0.0,
            peak_time_ms: 0,
            settle_overshoot_time_ms: 0,
            duration_ms: 0,
        });
    }
    Ok(compute_pill_spring_params(input))
}

fn compute_pill_spring_params(input: &CategoryPillMotionInput) -> CategoryPillMotion {
    let safe_w = if input.current_width.is_finite() && input.current_width > 1.0 {
        input.current_width
    } else {
        input.target_width
    };
    let start_scale_x = (safe_w / input.target_width).clamp(0.25, 4.0);
    let raw_ratio = if input.current_x.is_finite() && input.target_x.is_finite() {
        (input.target_x - input.current_x).abs() / input.target_width.max(48.0)
    } else {
        0.0
    };
    let travel = if raw_ratio.is_finite() {
        raw_ratio.clamp(0.0, 6.0)
    } else {
        6.0
    };
    let stretch_delta = (0.065 + travel * 0.042).clamp(0.065, 0.24);
    CategoryPillMotion {
        start_scale_x,
        peak_scale_x: (start_scale_x + (1.0 - start_scale_x) * 0.45 + stretch_delta)
            .clamp(0.40, 4.25),
        settle_overshoot_scale_x: 1.0 - (0.016 + travel * 0.007).clamp(0.016, 0.042),
        dip_scale_y: 1.0 - (0.055 + travel * 0.020).clamp(0.055, 0.135),
        rebound_scale_y: 1.0 + (0.022 + travel * 0.006).clamp(0.022, 0.045),
        content_pop_scale: (1.045 + travel * 0.008).clamp(1.045, 1.075),
        glow_peak_opacity: (0.55 + travel * 0.075).clamp(0.55, 0.92),
        peak_time_ms: 85,
        settle_overshoot_time_ms: 190,
        duration_ms: 280,
    }
}

/// Computes settings toggle switch motion parameters.
#[must_use]
pub fn settings_switch_motion(input: &SettingsSwitchInput) -> SettingsSwitchMotion {
    let safe_track = clamp_positive_or(input.track_width, 0.0);
    let safe_thumb = clamp_positive_or(input.thumb_width, 1.0).max(1.0);
    let safe_margin = if input.margin_x.is_finite() {
        input.margin_x.clamp(-1e6, 1e6)
    } else {
        0.0
    };
    let travel = (safe_track - safe_thumb - safe_margin * 2.0).max(0.0);
    let target_x = if input.is_checked { travel } else { 0.0 };
    if input.motion_mode == MotionMode::Reduced {
        return SettingsSwitchMotion {
            target_x,
            peak_scale_x: 1.0,
            dip_scale_y: 1.0,
            rebound_scale_x: 1.0,
            rebound_scale_y: 1.0,
            press_scale_x: 1.0,
            press_scale_y: 1.0,
            press_shift_x: 0.0,
            peak_time_ms: 0,
            rebound_time_ms: 0,
            duration_ms: 0,
        };
    }
    build_switch_spring(target_x, travel, input)
}

fn build_switch_spring(
    target_x: f64,
    travel: f64,
    input: &SettingsSwitchInput,
) -> SettingsSwitchMotion {
    let travel_ratio = (travel / 28.0).clamp(0.75, 1.35);
    let press_shift_x = if !input.is_pressed {
        0.0
    } else if input.is_checked {
        -1.8
    } else {
        1.8
    };
    SettingsSwitchMotion {
        target_x,
        peak_scale_x: 1.0 + 0.22 * travel_ratio,
        dip_scale_y: 1.0 - 0.10 * travel_ratio,
        rebound_scale_x: 0.96,
        rebound_scale_y: 1.035,
        press_scale_x: if input.is_pressed { 1.15 } else { 1.0 },
        press_scale_y: if input.is_pressed { 0.94 } else { 1.0 },
        press_shift_x,
        peak_time_ms: 75,
        rebound_time_ms: 175,
        duration_ms: 250,
    }
}

/// Computes elastic slider overscroll `(scale_x, scale_y)` factors.
#[must_use]
pub fn elastic_slider_overscroll(
    overflow_px: f64,
    usable_width: f64,
    motion_mode: MotionMode,
) -> (f64, f64) {
    if motion_mode == MotionMode::Reduced || !overflow_px.is_finite() || overflow_px.abs() < 0.5 {
        return (1.0, 1.0);
    }
    let abs_over = overflow_px.abs().min(1e6);
    let safe_usable = if usable_width.is_finite() && usable_width > 0.0 {
        usable_width.min(1e6)
    } else {
        0.0
    };
    let max_over = (safe_usable * 0.22).max(40.0);
    let entry = abs_over / max_over;
    let sigmoid = 2.0 * (1.0 / (1.0 + (-entry * 1.6).exp()) - 0.5);
    (
        1.0 + (sigmoid * 0.048).clamp(0.0, 0.055),
        1.0 - (sigmoid * 0.075).clamp(0.0, 0.085),
    )
}

/// Computes Spotlight quick-actions slide motion parameters.
#[must_use]
pub fn spotlight_quick_actions_motion(
    entering: bool,
    viewport_width: f64,
    motion_mode: MotionMode,
) -> QuickActionsSlideMotion {
    if motion_mode == MotionMode::Reduced {
        return QuickActionsSlideMotion {
            results_from_x: 0.0,
            results_to_x: 0.0,
            actions_from_x: 0.0,
            actions_to_x: 0.0,
            item_slide_x: 0.0,
            exit_duration_ms: 0,
            enter_duration_ms: 0,
            stagger_step_ms: 0,
        };
    }
    let safe_w = if viewport_width.is_finite() && viewport_width > 120.0 {
        viewport_width.min(1e6)
    } else {
        720.0
    };
    let travel = (safe_w * 0.08).clamp(42.0, 64.0);
    build_quick_actions_slide(entering, travel)
}

fn build_quick_actions_slide(entering: bool, travel: f64) -> QuickActionsSlideMotion {
    if entering {
        QuickActionsSlideMotion {
            results_from_x: 0.0,
            results_to_x: -travel,
            actions_from_x: travel,
            actions_to_x: 0.0,
            item_slide_x: 14.0,
            exit_duration_ms: 200,
            enter_duration_ms: 280,
            stagger_step_ms: 18,
        }
    } else {
        QuickActionsSlideMotion {
            results_from_x: -travel,
            results_to_x: 0.0,
            actions_from_x: 0.0,
            actions_to_x: travel,
            item_slide_x: 0.0,
            exit_duration_ms: 190,
            enter_duration_ms: 270,
            stagger_step_ms: 0,
        }
    }
}

/// Computes stable stagger order and per-card animation delays for clipboard items.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if output slices are shorter than `candidate_indices`.
pub fn clipboard_motion_compute_stagger(
    candidate_indices: &[i32],
    base_delay_ms: i32,
    out_sorted_positions: &mut [i32],
    out_delays_ms: &mut [i32],
) -> Result<(), VnCoreError> {
    let count = candidate_indices.len();
    if out_sorted_positions.len() < count || out_delays_ms.len() < count {
        return Err(VnCoreError::InvalidArg(
            "clipboard stagger output buffers too small",
        ));
    }

    for (i, pos) in out_sorted_positions[..count].iter_mut().enumerate() {
        *pos = i32::try_from(i)
            .map_err(|_| VnCoreError::InvalidArg("candidate_indices length exceeds i32::MAX"))?;
    }
    out_sorted_positions[..count].sort_by_key(|&pos| {
        usize::try_from(pos)
            .ok()
            .and_then(|idx| candidate_indices.get(idx).copied())
            .unwrap_or(i32::MAX)
    });
    for (k, delay) in out_delays_ms[..count].iter_mut().enumerate() {
        let clamped_k = i32::try_from(k.min(7)).unwrap_or(7);
        *delay = clamped_k * 40 + base_delay_ms;
    }
    Ok(())
}

/// Computes the animation delay for a single clipboard card index.
#[must_use]
pub fn clipboard_motion_card_delay(
    item_index: i32,
    animated_count: i32,
    base_delay_ms: i32,
) -> i32 {
    let visual_index = if item_index >= 0 {
        item_index
    } else {
        (animated_count - 1).max(0)
    };
    visual_index.min(7) * 40 + base_delay_ms
}

/// Computes clipboard card horizontal reflow offset and whether animation should run.
#[must_use]
pub fn clipboard_motion_compute_reflow_offset(
    input: &ClipboardReflowInput,
) -> ClipboardReflowResult {
    let layout_x = input.origin_x - input.rendered_offset_x + input.scroll_offset;
    let offset_x = input.previous_x - layout_x;
    let skip = input.has_previous_layout
        && (layout_x - input.previous_layout_x).abs() < 0.5
        && input.same_transform;
    ClipboardReflowResult {
        layout_x,
        offset_x,
        should_animate: !skip,
    }
}

/// Transforms and arc-length resamples a 2D polyline contour without silent truncation.
///
/// Uses a `256`-vertex stack buffer for common icon paths and spills to `Vec` only if larger.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if inputs are invalid, `VnCoreError::BufferTooSmall` if
/// `out_sampled_xy.len() < sample_count * 2`, or `VnCoreError::Failure` for degenerate contours.
pub fn morph_sample_contour(
    input: &MorphSampleInput<'_>,
    out_sampled_xy: &mut [f64],
) -> Result<SampledContourStats, VnCoreError> {
    let raw_point_count = input.raw_xy.len() / 2;
    if raw_point_count < 2 || !input.raw_xy.len().is_multiple_of(2) || input.sample_count == 0 {
        return Err(VnCoreError::InvalidArg(
            "invalid contour points or sample_count",
        ));
    }
    let required = input
        .sample_count
        .checked_mul(2)
        .ok_or(VnCoreError::InvalidArg("sample_count overflow"))?;
    if out_sampled_xy.len() < required {
        return Err(VnCoreError::BufferTooSmall {
            required: u32::try_from(required).unwrap_or(u32::MAX),
        });
    }

    let mut stack_buf = [Point2d::default(); CONTOUR_STACK_CAP + 1];
    let mut heap_buf = Vec::new();
    let vertices = if raw_point_count <= CONTOUR_STACK_CAP {
        &mut stack_buf[..]
    } else {
        heap_buf.resize(raw_point_count + 1, Point2d::default());
        &mut heap_buf[..]
    };

    let v_count =
        collect_transformed_vertices(input.raw_xy, &input.matrix6, input.is_closed, vertices)?;
    resample_contour_vertices(
        &vertices[..v_count],
        input.sample_count,
        &mut out_sampled_xy[..required],
    )
}

fn collect_transformed_vertices(
    raw_xy: &[f64],
    matrix6: &[f64; 6],
    is_closed: bool,
    vertices: &mut [Point2d],
) -> Result<usize, VnCoreError> {
    let [m11, m12, m21, m22, ox, oy] = *matrix6;
    let mut v_count = 0usize;
    for &[px, py] in raw_xy.as_chunks::<2>().0 {
        let tx = px * m11 + py * m21 + ox;
        let ty = px * m12 + py * m22 + oy;
        if !tx.is_finite() || !ty.is_finite() {
            continue;
        }
        if v_count > 0 && (tx - vertices[v_count - 1].x).hypot(ty - vertices[v_count - 1].y) <= 1e-6
        {
            continue;
        }
        vertices[v_count] = Point2d { x: tx, y: ty };
        v_count += 1;
    }
    if v_count < 2 {
        return Err(VnCoreError::Failure(
            "degenerate contour (< 2 vertices)".into(),
        ));
    }
    if is_closed
        && (vertices[v_count - 1].x - vertices[0].x).hypot(vertices[v_count - 1].y - vertices[0].y)
            > 1e-6
    {
        vertices[v_count] = vertices[0];
        v_count += 1;
    }
    Ok(v_count)
}

fn resample_contour_vertices(
    vertices: &[Point2d],
    sample_count: usize,
    out_sampled_xy: &mut [f64],
) -> Result<SampledContourStats, VnCoreError> {
    let mut stack_lengths = [0.0f64; CONTOUR_STACK_CAP + 1];
    let mut heap_lengths = Vec::new();
    let lengths = if vertices.len() <= stack_lengths.len() {
        &mut stack_lengths[..vertices.len()]
    } else {
        heap_lengths.resize(vertices.len(), 0.0);
        &mut heap_lengths[..]
    };
    for i in 1..vertices.len() {
        lengths[i] = lengths[i - 1]
            + (vertices[i].x - vertices[i - 1].x).hypot(vertices[i].y - vertices[i - 1].y);
    }
    let total_length = lengths[vertices.len() - 1];
    if !total_length.is_finite() || total_length <= 1e-6 {
        return Err(VnCoreError::Failure("zero-length contour".into()));
    }

    Ok(emit_resampled_points(
        vertices,
        lengths,
        (total_length, sample_count),
        out_sampled_xy,
    ))
}

fn emit_resampled_points(
    vertices: &[Point2d],
    lengths: &[f64],
    total_and_count: (f64, usize),
    out_sampled_xy: &mut [f64],
) -> SampledContourStats {
    let (total_length, sample_count) = total_and_count;
    let mut edge = 1usize;
    let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut sum_x, mut sum_y) = (0.0f64, 0.0f64);
    #[allow(
        clippy::cast_precision_loss,
        reason = "Contour sample counts fit within f64 53-bit mantissa"
    )]
    let denom = sample_count as f64;
    for i in 0..sample_count {
        #[allow(
            clippy::cast_precision_loss,
            reason = "Contour sample index fits within f64 53-bit mantissa"
        )]
        let distance = total_length * (i as f64) / denom;
        let (sx, sy) = sample_contour_step(vertices, lengths, &mut edge, distance);
        (out_sampled_xy[i * 2], out_sampled_xy[i * 2 + 1]) = (sx, sy);
        (min_x, max_x, min_y, max_y) = (min_x.min(sx), max_x.max(sx), min_y.min(sy), max_y.max(sy));
        sum_x += sx;
        sum_y += sy;
    }
    SampledContourStats {
        center_x: sum_x / denom,
        center_y: sum_y / denom,
        min_x,
        bbox_area: (max_x - min_x) * (max_y - min_y),
    }
}

#[inline]
fn sample_contour_step(
    vertices: &[Point2d],
    lengths: &[f64],
    edge: &mut usize,
    distance: f64,
) -> (f64, f64) {
    while *edge < vertices.len() - 1 && lengths[*edge] < distance {
        *edge += 1;
    }
    let seg_len = lengths[*edge] - lengths[*edge - 1];
    let frac = if seg_len > 0.0 {
        (distance - lengths[*edge - 1]) / seg_len
    } else {
        0.0
    };
    (
        vertices[*edge - 1].x + (vertices[*edge].x - vertices[*edge - 1].x) * frac,
        vertices[*edge - 1].y + (vertices[*edge].y - vertices[*edge - 1].y) * frac,
    )
}

/// Interpolates between `from_xy` and `to_xy` contours or synthesizes the procedural gear fallback.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `sample_count == 0`, or `VnCoreError::BufferTooSmall`
/// if `out_xy.len() < sample_count * 2`.
pub fn morph_compute_points(
    input: &MorphComputeInput<'_>,
    out_xy: &mut [f64],
) -> Result<usize, VnCoreError> {
    if input.sample_count == 0 {
        return Err(VnCoreError::InvalidArg("sample_count must be positive"));
    }
    let required = input
        .sample_count
        .checked_mul(2)
        .ok_or(VnCoreError::InvalidArg("sample_count overflow"))?;
    if out_xy.len() < required {
        return Err(VnCoreError::BufferTooSmall {
            required: u32::try_from(required).unwrap_or(u32::MAX),
        });
    }
    if input.from_xy.is_some() || input.to_xy.is_some() {
        interpolate_contours(input, out_xy);
    } else {
        synthesize_procedural_gear(input.sample_count, input.progress, input.center, out_xy);
    }
    Ok(input.sample_count)
}

fn interpolate_contours(input: &MorphComputeInput<'_>, out_xy: &mut [f64]) {
    let (cx, cy) = input.center;
    for j in 0..input.sample_count {
        let (ax, ay) = point_or_center(input.from_xy, j, cx, cy);
        let (bx, by) = point_or_center(input.to_xy, j, cx, cy);
        out_xy[j * 2] = ax + (bx - ax) * input.progress;
        out_xy[j * 2 + 1] = ay + (by - ay) * input.progress;
    }
}

fn synthesize_procedural_gear(
    sample_count: usize,
    progress: f64,
    center: (f64, f64),
    out_xy: &mut [f64],
) {
    let t = progress.clamp(0.0, 1.0);
    let (rotation, tooth_amp) = (t * std::f64::consts::FRAC_PI_4, 4.0 * (1.0 - t));
    #[allow(
        clippy::cast_precision_loss,
        reason = "Sample counts fit within f64 53-bit mantissa"
    )]
    let denom = sample_count as f64;
    for j in 0..sample_count {
        #[allow(
            clippy::cast_precision_loss,
            reason = "Sample index fits within f64 53-bit mantissa"
        )]
        let angle = rotation + std::f64::consts::TAU * (j as f64) / denom;
        let r = 18.0 + tooth_amp * ((angle * 8.0).cos() * 2.5).clamp(-1.0, 1.0);
        (out_xy[j * 2], out_xy[j * 2 + 1]) =
            (center.0 + angle.cos() * r, center.1 + angle.sin() * r);
    }
}

#[inline]
fn point_or_center(coords: Option<&[f64]>, idx: usize, cx: f64, cy: f64) -> (f64, f64) {
    match coords {
        Some(slice) if idx * 2 + 1 < slice.len() => (slice[idx * 2], slice[idx * 2 + 1]),
        _ => (cx, cy),
    }
}

/// Critically damped spring state for menu highlight and settings navigation pills.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NavPillSpringState {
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

/// Visual transform derived from [`NavPillSpringState`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NavPillVisual {
    /// Vertical center translation offset in DIPs.
    pub translate_y: f64,
    /// Horizontal scale factor.
    pub scale_x: f64,
    /// Vertical scale factor.
    pub scale_y: f64,
}

/// Critically damped motion state for popup menu surfaces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MenuSurfaceMotionState {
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

/// Critically damped spring state for settings navigation hover highlight.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NavHoverSpringState {
    /// Current vertical position in DIPs.
    pub y: f64,
    /// Vertical velocity in DIPs/s.
    pub y_velocity: f64,
    /// Hover pill opacity `[0.0, 1.0]`.
    pub opacity: f64,
    /// Hover opacity velocity.
    pub opacity_velocity: f64,
    /// Selected-state accent opacity `[0.0, 1.0]`.
    pub selected_opacity: f64,
    /// Selected-state opacity velocity.
    pub selected_velocity: f64,
}

/// Input parameters for [`step_menu_highlight`] and [`step_nav_pill`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MenuNavStepInput {
    /// Target top coordinate in DIPs.
    pub target_y: f64,
    /// Item height in DIPs.
    pub item_height: f64,
    /// Frame elapsed time in seconds.
    pub elapsed_seconds: f64,
    /// Whether reduced-motion accessibility mode is active.
    pub reduced_motion: bool,
}

/// Input parameters for [`step_nav_hover`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Three independent UI state flags matching C# caller"
)]
pub struct NavHoverStepInput {
    /// Target vertical position in DIPs.
    pub target_y: f64,
    /// Whether hover pill is visible.
    pub visible: bool,
    /// Whether hovered item is selected.
    pub selected: bool,
    /// Frame elapsed time in seconds.
    pub elapsed_seconds: f64,
    /// Whether reduced-motion accessibility mode is active.
    pub reduced_motion: bool,
}

#[derive(Debug, Clone, Copy)]
struct SpringStepSpec {
    target: f64,
    frequency: f64,
    seconds: f64,
}

#[inline]
fn advance_critically_damped_spring(position: &mut f64, velocity: &mut f64, spec: SpringStepSpec) {
    let offset = *position - spec.target;
    let impulse = *velocity + spec.frequency * offset;
    let decay = (-spec.frequency * spec.seconds).exp();
    *position = spec.target + (offset + impulse * spec.seconds) * decay;
    *velocity = (*velocity - spec.frequency * impulse * spec.seconds) * decay;
}

#[inline]
fn spring_at_rest(position: f64, velocity: f64, target: f64, eps: (f64, f64)) -> bool {
    (position - target).abs() < eps.0 && velocity.abs() < eps.1
}

#[inline]
fn sanitize_f64_clamped(value: f64, min: f64, max: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

#[inline]
fn snap_nav_pill(target: f64, height: f64) -> NavPillSpringState {
    NavPillSpringState {
        top: target,
        bottom: target + height,
        top_velocity: 0.0,
        bottom_velocity: 0.0,
        width_scale: 1.0,
        width_velocity: 0.0,
    }
}

fn nav_pill_state_valid(state: &NavPillSpringState, require_ordered: bool) -> bool {
    let ordered = !require_ordered || state.bottom > state.top;
    state.top.is_finite()
        && state.bottom.is_finite()
        && state.top_velocity.is_finite()
        && state.bottom_velocity.is_finite()
        && state.width_scale.is_finite()
        && state.width_velocity.is_finite()
        && state.top.abs() < 1e8
        && state.bottom.abs() < 1e8
        && ordered
        && state.top_velocity.abs() < 1e9
        && state.bottom_velocity.abs() < 1e9
        && state.width_scale > 0.1
        && state.width_scale < 4.0
}

/// Advances the fluid menu highlight spring (`vn_animation_step_menu_highlight`).
#[must_use]
pub fn step_menu_highlight(
    state: &mut NavPillSpringState,
    input: MenuNavStepInput,
) -> (NavPillVisual, bool) {
    let target = sanitize_f64_clamped(input.target_y, 0.0, 1e6, 0.0);
    let height = sanitize_f64_clamped(input.item_height, 16.0, 1e6, 32.0);
    let seconds = sanitize_f64_clamped(input.elapsed_seconds, 0.0, 0.1, 0.0);
    let mut settled = false;

    if input.reduced_motion || !nav_pill_state_valid(state, true) {
        *state = snap_nav_pill(target, height);
        settled = true;
    } else if seconds > 0.0 {
        settled = integrate_menu_highlight(state, target, height, seconds);
    }

    let visual = NavPillVisual {
        translate_y: (state.top + state.bottom - height) * 0.5,
        scale_y: (state.bottom - state.top) / height,
        scale_x: state.width_scale,
    };
    (visual, settled)
}

fn menu_highlight_settled(
    state: &NavPillSpringState,
    center_pv: (f64, f64),
    extent_pv: (f64, f64),
    target_height: (f64, f64),
) -> bool {
    let (target, height) = target_height;
    spring_at_rest(center_pv.0, center_pv.1, target + height * 0.5, (0.02, 0.2))
        && spring_at_rest(extent_pv.0, extent_pv.1, height, (0.02, 0.2))
        && spring_at_rest(
            state.width_scale,
            state.width_velocity,
            1.0,
            (0.0004, 0.008),
        )
}

fn step_spring_pair((p, v): (&mut f64, &mut f64), target: f64, frequency: f64, seconds: f64) {
    let spec = SpringStepSpec {
        target,
        frequency,
        seconds,
    };
    advance_critically_damped_spring(p, v, spec);
}

fn integrate_menu_highlight(
    state: &mut NavPillSpringState,
    target: f64,
    height: f64,
    seconds: f64,
) -> bool {
    let mut c = (
        f64::midpoint(state.top, state.bottom),
        f64::midpoint(state.top_velocity, state.bottom_velocity),
    );
    let mut e = (
        state.bottom - state.top,
        state.bottom_velocity - state.top_velocity,
    );
    step_spring_pair((&mut c.0, &mut c.1), target + height * 0.5, 30.0, seconds);
    let speed = c.1.hypot(40.0) - 40.0;
    let travel = speed / (speed + 600.0);
    step_spring_pair(
        (&mut e.0, &mut e.1),
        height * (1.0 + 0.24 * travel),
        32.0,
        seconds,
    );
    step_spring_pair(
        (&mut state.width_scale, &mut state.width_velocity),
        1.0 - 0.035 * travel,
        30.0,
        seconds,
    );
    state.top = c.0 - e.0 * 0.5;
    state.bottom = c.0 + e.0 * 0.5;
    state.top_velocity = c.1 - e.1 * 0.5;
    state.bottom_velocity = c.1 + e.1 * 0.5;
    if menu_highlight_settled(state, c, e, (target, height)) {
        *state = snap_nav_pill(target, height);
        return true;
    }
    false
}

fn menu_surface_valid(state: &MenuSurfaceMotionState) -> bool {
    state.scale_x.is_finite()
        && state.scale_y.is_finite()
        && state.x.is_finite()
        && state.y.is_finite()
        && state.opacity.is_finite()
        && state.scale_x_velocity.is_finite()
        && state.scale_y_velocity.is_finite()
        && state.x_velocity.is_finite()
        && state.y_velocity.is_finite()
        && state.opacity_velocity.is_finite()
        && state.scale_x > 0.1
        && state.scale_x < 4.0
        && state.scale_y > 0.1
        && state.scale_y < 4.0
        && state.x.abs() < 1e6
        && state.y.abs() < 1e6
}

fn menu_surface_settled(state: &MenuSurfaceMotionState) -> bool {
    spring_at_rest(state.scale_x, state.scale_x_velocity, 1.0, (0.0001, 0.002))
        && spring_at_rest(state.scale_y, state.scale_y_velocity, 1.0, (0.0001, 0.002))
        && spring_at_rest(state.x, state.x_velocity, 0.0, (0.015, 0.15))
        && spring_at_rest(state.y, state.y_velocity, 0.0, (0.015, 0.15))
        && spring_at_rest(state.opacity, state.opacity_velocity, 1.0, (0.001, 0.01))
}

const MENU_SURFACE_SNAP: MenuSurfaceMotionState = MenuSurfaceMotionState {
    scale_x: 1.0,
    scale_y: 1.0,
    x: 0.0,
    y: 0.0,
    opacity: 1.0,
    scale_x_velocity: 0.0,
    scale_y_velocity: 0.0,
    x_velocity: 0.0,
    y_velocity: 0.0,
    opacity_velocity: 0.0,
};

/// Advances the popup menu surface motion spring (`vn_animation_step_menu_surface`).
#[must_use]
pub fn step_menu_surface(
    state: &mut MenuSurfaceMotionState,
    elapsed_seconds: f64,
    reduced_motion: bool,
) -> bool {
    let seconds = sanitize_f64_clamped(elapsed_seconds, 0.0, 0.1, 0.0);
    if reduced_motion || !menu_surface_valid(state) {
        *state = MENU_SURFACE_SNAP;
        return true;
    }
    if seconds > 0.0 {
        for (pos, vel, target, frequency) in [
            (&mut state.scale_x, &mut state.scale_x_velocity, 1.0, 30.0),
            (&mut state.scale_y, &mut state.scale_y_velocity, 1.0, 34.0),
            (&mut state.x, &mut state.x_velocity, 0.0, 30.0),
            (&mut state.y, &mut state.y_velocity, 0.0, 32.0),
            (&mut state.opacity, &mut state.opacity_velocity, 1.0, 42.0),
        ] {
            let spec = SpringStepSpec {
                target,
                frequency,
                seconds,
            };
            advance_critically_damped_spring(pos, vel, spec);
        }
    }
    if menu_surface_settled(state) {
        *state = MENU_SURFACE_SNAP;
        return true;
    }
    false
}

/// Advances the settings navigation selection pill spring (`vn_animation_step_nav_pill`).
#[must_use]
pub fn step_nav_pill(
    state: &mut NavPillSpringState,
    input: MenuNavStepInput,
) -> (NavPillVisual, bool) {
    let height = sanitize_f64_clamped(input.item_height, 24.0, 1e6, 30.0);
    let target = sanitize_f64_clamped(input.target_y, 0.0, 1e6, 0.0);
    let seconds = sanitize_f64_clamped(input.elapsed_seconds, 0.0, 0.1, 0.0);
    let mut settled = false;

    if input.reduced_motion || !nav_pill_state_valid(state, false) {
        *state = snap_nav_pill(target, height);
        settled = true;
    } else if seconds > 0.0 {
        settled = integrate_nav_pill(state, target, height, seconds);
    }

    let visual = NavPillVisual {
        translate_y: (state.top + state.bottom - height) * 0.5,
        scale_y: ((state.bottom - state.top) / height).clamp(0.72, 2.1),
        scale_x: state.width_scale.clamp(0.90, 1.035),
    };
    (visual, settled)
}

fn nav_pill_settled(state: &NavPillSpringState, target: f64, height: f64) -> bool {
    (state.top - target).abs() < 0.025
        && (state.bottom - target - height).abs() < 0.025
        && state.top_velocity.abs() < 0.25
        && state.bottom_velocity.abs() < 0.25
        && (state.width_scale - 1.0).abs() < 0.0005
        && state.width_velocity.abs() < 0.01
}

fn integrate_nav_pill(
    state: &mut NavPillSpringState,
    target: f64,
    height: f64,
    seconds: f64,
) -> bool {
    let center = f64::midpoint(state.top, state.bottom);
    let distance = target + height * 0.5 - center;
    let leading = 36.0;
    let trailing = leading - 15.0 / (1.0 + (distance.abs() / height) * 0.25);
    let (top_freq, bot_freq) = if distance >= 0.0 {
        (trailing, leading)
    } else {
        (leading, trailing)
    };
    step_spring_pair(
        (&mut state.top, &mut state.top_velocity),
        target,
        top_freq,
        seconds,
    );
    step_spring_pair(
        (&mut state.bottom, &mut state.bottom_velocity),
        target + height,
        bot_freq,
        seconds,
    );
    let stretch = ((state.bottom - state.top) / height).clamp(0.72, 2.1);
    let width = (1.0 / stretch.sqrt()).clamp(0.90, 1.035);
    step_spring_pair(
        (&mut state.width_scale, &mut state.width_velocity),
        width,
        32.0,
        seconds,
    );
    if nav_pill_settled(state, target, height) {
        *state = snap_nav_pill(target, height);
        return true;
    }
    false
}

fn nav_hover_valid(state: &NavHoverSpringState) -> bool {
    state.y.is_finite()
        && state.y_velocity.is_finite()
        && state.opacity.is_finite()
        && state.opacity_velocity.is_finite()
        && state.selected_opacity.is_finite()
        && state.selected_velocity.is_finite()
        && state.y.abs() < 1e8
        && state.y_velocity.abs() < 1e9
}

fn nav_hover_settled(
    state: &NavHoverSpringState,
    target: f64,
    opacity: f64,
    selected_opacity: f64,
) -> bool {
    spring_at_rest(state.y, state.y_velocity, target, (0.01, 0.1))
        && spring_at_rest(
            state.opacity,
            state.opacity_velocity,
            opacity,
            (0.001, 0.01),
        )
        && spring_at_rest(
            state.selected_opacity,
            state.selected_velocity,
            selected_opacity,
            (0.001, 0.01),
        )
}

fn integrate_nav_hover(state: &mut NavHoverSpringState, targets: (f64, f64, f64), seconds: f64) {
    let (target, opacity, selected_opacity) = targets;
    for (pos, vel, tgt, frequency) in [
        (&mut state.y, &mut state.y_velocity, target, 34.0),
        (
            &mut state.opacity,
            &mut state.opacity_velocity,
            opacity,
            32.0,
        ),
        (
            &mut state.selected_opacity,
            &mut state.selected_velocity,
            selected_opacity,
            32.0,
        ),
    ] {
        let spec = SpringStepSpec {
            target: tgt,
            frequency,
            seconds,
        };
        advance_critically_damped_spring(pos, vel, spec);
    }
}

/// Advances the settings navigation hover spring (`vn_animation_step_nav_hover`).
#[must_use]
pub fn step_nav_hover(state: &mut NavHoverSpringState, input: NavHoverStepInput) -> bool {
    let target = sanitize_f64_clamped(input.target_y, 0.0, 1e6, 0.0);
    let opacity = if input.visible { 1.0 } else { 0.0 };
    let selected_opacity = if input.selected { 1.0 } else { 0.0 };
    let seconds = sanitize_f64_clamped(input.elapsed_seconds, 0.0, 0.1, 0.0);
    let snap = NavHoverSpringState {
        y: target,
        y_velocity: 0.0,
        opacity,
        opacity_velocity: 0.0,
        selected_opacity,
        selected_velocity: 0.0,
    };
    if input.reduced_motion || !nav_hover_valid(state) {
        *state = snap;
        return true;
    }
    integrate_nav_hover(state, (target, opacity, selected_opacity), seconds);
    if nav_hover_settled(state, target, opacity, selected_opacity) {
        *state = snap;
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn bezier_and_karaoke_match_exact_boundaries() {
        let mut out = [0.0; 5];
        bezier_samples(0.42, 0.58, 4, &mut out).unwrap();
        let expected = [0.0, 0.274_375, 0.5, 0.725_625, 1.0];
        for (a, e) in out.iter().zip(expected) {
            assert!((a - e).abs() <= 1e-12);
        }

        let starts = [0.0, 1000.0, 2000.0, 2500.0, 3000.0, 4000.0, 5000.0];
        let ends = [1000.0, 2000.0, 3000.0, 3500.0, 4000.0, 5000.0, 6000.0];
        let mut prog = [0.0; 7];
        karaoke_progress(2500.0, &starts, &ends, &mut prog).unwrap();
        assert_eq!(prog, [-2.0, -2.0, 0.5, 0.0, -1.0, -1.0, -1.0]);
    }

    #[test]
    fn spring_recovers_from_nan_and_settles_to_target() {
        let mut s = ProgressSpringState {
            display_ratio: f64::NAN,
            target_ratio: 1.5,
            spring_target_ratio: 0.0,
            velocity: f64::INFINITY,
            settle_frames: -3,
        };
        assert!(progress_spring_step(&mut s, 0.016, 1.0, 16.0));
        assert_eq!(s.display_ratio, 1.0);
        assert_eq!(s.velocity, 0.0);

        let mut anim = ProgressSpringState {
            display_ratio: 0.0,
            target_ratio: 0.8,
            spring_target_ratio: 0.0,
            velocity: 0.0,
            settle_frames: 0,
        };
        let mut elapsed = 0.0;
        let mut steps = 0;
        let mut finished = false;
        while !finished && steps < 200 {
            elapsed += 16.6667;
            finished = progress_spring_step(&mut anim, 0.016_666_7, 1.0, elapsed);
            assert!((0.0..=1.0).contains(&anim.display_ratio));
            steps += 1;
        }
        assert!(finished);
        assert!((anim.display_ratio - 0.8).abs() <= 1e-6);
        assert!(steps > 5 && steps < 100);
    }

    #[test]
    fn morph_sample_contour_handles_over_2048_points_without_truncation() {
        let count = 2100usize;
        let mut raw = Vec::with_capacity(count * 2);
        for i in 0..count {
            #[allow(
                clippy::cast_precision_loss,
                reason = "Test vertex count 2100 fits exactly in f64"
            )]
            let angle = std::f64::consts::TAU * (i as f64) / (count as f64);
            raw.push(10.0 + 5.0 * angle.cos());
            raw.push(10.0 + 5.0 * angle.sin());
        }
        let mut sampled = vec![0.0; 64];
        let stats = morph_sample_contour(
            &MorphSampleInput {
                raw_xy: &raw,
                matrix6: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                is_closed: true,
                sample_count: 32,
            },
            &mut sampled,
        )
        .unwrap();
        assert!((stats.center_x - 10.0).abs() < 0.1);
        assert!((stats.center_y - 10.0).abs() < 0.1);
        assert!(stats.bbox_area > 95.0);
    }

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]

        #[test]
        fn bezier_endpoints_and_finiteness_hold(
            p1 in -2.0f64..2.0,
            p2 in -2.0f64..2.0,
            intervals in 1usize..64,
        ) {
            let mut out = vec![0.0; intervals + 1];
            bezier_samples(p1, p2, intervals, &mut out).unwrap();
            prop_assert!((out[0] - 0.0).abs() <= 1e-12);
            prop_assert!((out[intervals] - 1.0).abs() <= 1e-12);
            prop_assert!(out.iter().all(|v| v.is_finite()));
        }

        #[test]
        fn karaoke_outputs_always_in_valid_range(
            pos in -1000.0f64..5000.0,
            len in 1usize..32,
        ) {
            #[allow(clippy::cast_precision_loss, reason = "len < 32 fits in f64")]
            let starts: Vec<f64> = (0..len).map(|i| (i as f64) * 100.0).collect();
            #[allow(clippy::cast_precision_loss, reason = "len < 32 fits in f64")]
            let ends: Vec<f64> = (0..len).map(|i| ((i + 1) as f64) * 100.0).collect();
            let mut prog = vec![0.0; len];
            karaoke_progress(pos, &starts, &ends, &mut prog).unwrap();
            for v in prog {
                prop_assert!((v - -1.0).abs() < 1e-12 || (v - -2.0).abs() < 1e-12 || (0.0..1.0).contains(&v));
            }
        }

        #[test]
        fn progress_spring_always_stays_bounded(
            display in -2.0f64..2.0,
            target in -2.0f64..2.0,
            dt in 0.0f64..0.1,
            rate in 0.1f64..5.0,
            elapsed in 0.0f64..2000.0,
        ) {
            let mut state = ProgressSpringState {
                display_ratio: display,
                target_ratio: target,
                spring_target_ratio: display.clamp(0.0, 1.0),
                velocity: 0.0,
                settle_frames: 0,
            };
            let _ = progress_spring_step(&mut state, dt, rate, elapsed);
            prop_assert!(state.display_ratio.is_finite());
            prop_assert!((0.0..=1.0).contains(&state.display_ratio));
        }

        #[test]
        fn damped_spring_starts_at_zero_and_ends_at_one(
            ratio in 0.05f64..=1.0,
            segs in 1usize..16,
        ) {
            let mut coeffs = vec![0.0; segs * 4];
            damped_spring_build_segments(ratio, &mut coeffs).unwrap();
            prop_assert!((coeffs[0] - 0.0).abs() <= 1e-12);
            let n = coeffs.len();
            let end = coeffs[n - 4] + coeffs[n - 3] + coeffs[n - 2] + coeffs[n - 1];
            prop_assert!((end - 1.0).abs() <= 1e-10);
        }

        #[test]
        fn nav_and_menu_springs_always_stay_finite_and_converge_under_reduced_motion(
            top in -1e4f64..1e4f64,
            height in 16.0f64..200.0,
            target in -100.0f64..1e4f64,
            dt in -0.1f64..0.2,
            reduced in any::<bool>(),
        ) {
            let mut pill = NavPillSpringState {
                top,
                bottom: top + height,
                top_velocity: 0.0,
                bottom_velocity: 0.0,
                width_scale: 1.0,
                width_velocity: 0.0,
            };
            let step_in = MenuNavStepInput {
                target_y: target,
                item_height: height,
                elapsed_seconds: dt,
                reduced_motion: reduced,
            };
            let (vis_menu, settled_menu) = step_menu_highlight(&mut pill, step_in);
            prop_assert!(vis_menu.translate_y.is_finite() && vis_menu.scale_x.is_finite() && vis_menu.scale_y.is_finite());
            if reduced {
                prop_assert!(settled_menu);
            }

            let mut nav = NavPillSpringState {
                top,
                bottom: top + height,
                top_velocity: 0.0,
                bottom_velocity: 0.0,
                width_scale: 1.0,
                width_velocity: 0.0,
            };
            let (vis_nav, settled_nav) = step_nav_pill(&mut nav, step_in);
            prop_assert!(vis_nav.translate_y.is_finite() && vis_nav.scale_x.is_finite() && vis_nav.scale_y.is_finite());
            if reduced {
                prop_assert!(settled_nav);
            }

            let mut hover = NavHoverSpringState {
                y: top,
                y_velocity: 0.0,
                opacity: 0.5,
                opacity_velocity: 0.0,
                selected_opacity: 0.5,
                selected_velocity: 0.0,
            };
            let settled_hover = step_nav_hover(
                &mut hover,
                NavHoverStepInput {
                    target_y: target,
                    visible: true,
                    selected: false,
                    elapsed_seconds: dt,
                    reduced_motion: reduced,
                },
            );
            prop_assert!(hover.y.is_finite() && hover.opacity.is_finite());
            if reduced {
                prop_assert!(settled_hover);
            }

            let mut surface = MenuSurfaceMotionState {
                scale_x: 0.9,
                scale_y: 0.9,
                x: 4.0,
                y: -8.0,
                opacity: 0.0,
                scale_x_velocity: 0.0,
                scale_y_velocity: 0.0,
                x_velocity: 0.0,
                y_velocity: 0.0,
                opacity_velocity: 0.0,
            };
            let settled_surf = step_menu_surface(&mut surface, dt, reduced);
            prop_assert!(surface.scale_x.is_finite() && surface.opacity.is_finite());
            if reduced {
                prop_assert!(settled_surf);
            }
        }
    }

    #[test]
    fn menu_and_nav_pill_springs_settle() {
        let mut pill = snap_nav_pill(0.0, 36.0);
        let mut nav = snap_nav_pill(0.0, 40.0);
        let (mut settled, mut nav_settled) = (false, false);
        for _ in 0..180 {
            settled = settled
                || step_menu_highlight(
                    &mut pill,
                    MenuNavStepInput {
                        target_y: 108.0,
                        item_height: 36.0,
                        elapsed_seconds: 0.016,
                        reduced_motion: false,
                    },
                )
                .1;
            nav_settled = nav_settled
                || step_nav_pill(
                    &mut nav,
                    MenuNavStepInput {
                        target_y: 160.0,
                        item_height: 40.0,
                        elapsed_seconds: 0.016,
                        reduced_motion: false,
                    },
                )
                .1;
        }
        assert!(settled && nav_settled);
        assert!((pill.top - 108.0).abs() < 1e-9);
    }

    #[test]
    fn menu_surface_spring_settles() {
        let mut surf = MenuSurfaceMotionState {
            scale_x: 0.85,
            scale_y: 0.85,
            x: 0.0,
            y: -12.0,
            opacity: 0.0,
            scale_x_velocity: 0.0,
            scale_y_velocity: 0.0,
            x_velocity: 0.0,
            y_velocity: 0.0,
            opacity_velocity: 0.0,
        };
        let mut settled = false;
        for _ in 0..180 {
            settled = settled || step_menu_surface(&mut surf, 0.016, false);
        }
        assert!(settled);
    }

    #[test]
    fn nav_hover_spring_settles() {
        let mut hover = NavHoverSpringState {
            y: 0.0,
            y_velocity: 0.0,
            opacity: 0.0,
            opacity_velocity: 0.0,
            selected_opacity: 0.0,
            selected_velocity: 0.0,
        };
        let input = NavHoverStepInput {
            target_y: 80.0,
            visible: true,
            selected: true,
            elapsed_seconds: 0.016,
            reduced_motion: false,
        };
        let mut settled = false;
        for _ in 0..180 {
            settled = settled || step_nav_hover(&mut hover, input);
        }
        assert!(settled);
        assert!((hover.opacity - 1.0).abs() < 1e-9);
    }
}
