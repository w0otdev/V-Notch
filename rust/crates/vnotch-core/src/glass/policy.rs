//! Glass render policy, display cadence math, adapter scoring, geometry, and GPU frame helpers.

use crate::error::VnCoreError;
use crate::glass::refraction::smoother01;

/// Maximum target FPS used by `LiquidGlassController` scheduling.
pub const MAX_TARGET_FPS: i32 = 240;
/// `E_PENDING` (`0x8000000A`) returned by per-window GPU composition fallback.
pub const HRESULT_PENDING: i32 = -2_147_483_638; // 0x8000000A_u32 as i32

/// Classification of a `GpuGlass` render `HRESULT` (`GlassGpuResultPolicy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlassGpuRenderOutcome {
    /// Frame submitted (`S_OK`).
    Submit,
    /// Frame unchanged or busy (`S_FALSE` / positive non-zero).
    KeepPrevious,
    /// Per-window compositor cannot provide crop yet (`E_PENDING` when `exact_windows`).
    UseBackdropFallback,
    /// Device or capture failure requiring recovery.
    Fail,
}

/// Maps `(exact_windows, hresult)` to [`GlassGpuRenderOutcome`].
#[must_use]
pub const fn classify_gpu_result(exact_windows: bool, hresult: i32) -> GlassGpuRenderOutcome {
    if exact_windows && hresult == HRESULT_PENDING {
        GlassGpuRenderOutcome::UseBackdropFallback
    } else if hresult < 0 {
        GlassGpuRenderOutcome::Fail
    } else if hresult == 0 {
        GlassGpuRenderOutcome::Submit
    } else {
        GlassGpuRenderOutcome::KeepPrevious
    }
}

/// Computes per-pass box blur radii approximating a Gaussian blur with `sigma`.
///
/// Returns the number of radii written into `out_radii`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `out_radii` is empty, or
/// `VnCoreError::BufferTooSmall` if `out_radii.len() < passes.max(1)`.
#[allow(
    clippy::cast_possible_truncation,
    reason = "safe_sigma <= 10000 fits in i32"
)]
pub fn gaussian_box_radii(
    sigma: f64,
    passes: i32,
    out_radii: &mut [i32],
) -> Result<usize, VnCoreError> {
    if out_radii.is_empty() {
        return Err(VnCoreError::InvalidArg("out_radii cannot be empty"));
    }
    let count_i32 = passes.max(1);
    let count = usize::try_from(count_i32).unwrap_or(1);
    if out_radii.len() < count {
        return Err(VnCoreError::BufferTooSmall { required: 0 });
    }
    if !sigma.is_finite() || sigma <= 0.0 {
        out_radii[..count].fill(0);
        return Ok(count);
    }

    let safe_sigma = sigma.min(10_000.0);
    let count_f = f64::from(count_i32);
    let ideal_width = ((12.0 * safe_sigma * safe_sigma / count_f) + 1.0).sqrt();
    let lower_width =
        ((ideal_width.floor() as i32) - (((ideal_width.floor() as i32) & 1) ^ 1)).max(1);
    let lw_f = f64::from(lower_width);
    let numerator = 12.0 * safe_sigma * safe_sigma
        - count_f * lw_f * lw_f
        - 4.0 * count_f * lw_f
        - 3.0 * count_f;
    let lower_count_raw = (numerator / (-4.0 * lw_f - 4.0)).round_ties_even() as i32;
    let lower_count = usize::try_from(lower_count_raw.clamp(0, count_i32)).unwrap_or(0);
    let (r_low, r_high) = ((lower_width - 1) / 2, (lower_width + 1) / 2);
    out_radii[..lower_count].fill(r_low);
    out_radii[lower_count..count].fill(r_high);
    Ok(count)
}

/// Computes the capture interval in milliseconds from configured FPS, display Hz, and Ultimate GPU mode.
#[must_use]
pub fn compute_capture_interval_ms(
    configured_fps: i32,
    display_refresh_hz: i32,
    ultimate_gpu: bool,
) -> f64 {
    let clamped_fps = configured_fps.clamp(1, 1000);
    let mut effective_fps = clamped_fps;
    if display_refresh_hz > 0 && !ultimate_gpu {
        effective_fps = clamped_fps.min(display_refresh_hz);
    }
    effective_fps = effective_fps.max(1);
    1000.0 / f64::from(effective_fps)
}

/// Inputs for [`should_submit_frame`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameSubmitQuery {
    /// Current `Stopwatch` timestamp ticks.
    pub now_ticks: i64,
    /// Last submitted `Stopwatch` timestamp ticks.
    pub last_submit_ticks: i64,
    /// `Stopwatch::Frequency` ticks per second.
    pub stopwatch_freq: i64,
    /// Active frame interval in milliseconds.
    pub active_interval_ms: f64,
    /// Force present regardless of elapsed time.
    pub force_present: bool,
}

/// Determines whether a pending GPU frame should be submitted at `now_ticks`.
#[must_use]
#[allow(
    clippy::cast_precision_loss,
    reason = "matches C++ static_cast<double>(elapsed_ticks) and stopwatch_freq"
)]
pub fn should_submit_frame(q: FrameSubmitQuery) -> bool {
    if q.force_present
        || q.last_submit_ticks <= 0
        || q.stopwatch_freq <= 0
        || !q.active_interval_ms.is_finite()
        || q.active_interval_ms <= 0.0
    {
        return true;
    }
    if q.now_ticks <= q.last_submit_ticks {
        return false;
    }
    let elapsed_ticks = q.now_ticks - q.last_submit_ticks;
    let elapsed_ms = (elapsed_ticks as f64) * 1000.0 / (q.stopwatch_freq as f64);
    elapsed_ms + 0.25 >= q.active_interval_ms * 0.94
}

fn contains_icase_ascii_u16(haystack: &[u16], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack.windows(needle.len()).any(|w| {
        w.iter()
            .zip(needle.iter())
            .all(|(&ch, &n)| u8::try_from(ch).is_ok_and(|b| b.eq_ignore_ascii_case(&n)))
    })
}

/// Adapter classification for D3D9 adapter priority scoring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdapterKind {
    /// Software adapter (Microsoft Basic / WARP).
    Software,
    /// NVIDIA GPU.
    Nvidia,
    /// Discrete Radeon RX/Pro or Intel Arc GPU.
    DiscreteAmdOrArc,
    /// AMD integrated/APU vendor ID.
    AmdIntegrated,
    /// Integrated Intel/other hardware adapter.
    Other,
}

const fn score_from_kind(kind: AdapterKind) -> i64 {
    match kind {
        AdapterKind::Software => -1000,
        AdapterKind::Nvidia => 100_100,
        AdapterKind::DiscreteAmdOrArc => 90_100,
        AdapterKind::AmdIntegrated => 1100,
        AdapterKind::Other => 100,
    }
}

/// Scores a D3D9 adapter by UTF-16 description and PCI vendor ID.
#[must_use]
pub fn score_d3d9_adapter_u16(description: &[u16], vendor_id: u32) -> i64 {
    let kind = if contains_icase_ascii_u16(description, b"Microsoft Basic")
        || contains_icase_ascii_u16(description, b"WARP")
    {
        AdapterKind::Software
    } else if vendor_id == 0x10DE
        || contains_icase_ascii_u16(description, b"NVIDIA")
        || contains_icase_ascii_u16(description, b"GeForce")
        || contains_icase_ascii_u16(description, b"RTX")
        || contains_icase_ascii_u16(description, b"GTX")
        || contains_icase_ascii_u16(description, b"Quadro")
    {
        AdapterKind::Nvidia
    } else if contains_icase_ascii_u16(description, b"Radeon RX")
        || contains_icase_ascii_u16(description, b"Radeon Pro")
        || contains_icase_ascii_u16(description, b"Intel(R) Arc")
    {
        AdapterKind::DiscreteAmdOrArc
    } else if vendor_id == 0x1002 || vendor_id == 0x1022 {
        AdapterKind::AmdIntegrated
    } else {
        AdapterKind::Other
    };
    score_from_kind(kind)
}

/// Clamps a requested capture origin to virtual desktop bounds (`LiquidGlassController.ClampCaptureOrigin`).
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    reason = "clamped between i32 desktopOrigin and desktopOrigin + desktopLength - captureLength"
)]
pub fn clamp_capture_origin(
    requested: i32,
    capture_length: i32,
    desktop_origin: i32,
    desktop_length: i32,
) -> i32 {
    if capture_length <= 0 || desktop_length <= 0 {
        return requested;
    }
    if capture_length >= desktop_length {
        return desktop_origin;
    }
    let min = i64::from(desktop_origin);
    let max = min + i64::from(desktop_length) - i64::from(capture_length);
    i64::from(requested).clamp(min, max) as i32
}

/// Computes rim width in physical pixels (`LiquidGlassController.ComputeRimWidth`).
#[must_use]
pub fn compute_rim_width(normalized_radius: f64, output_scale: f64, min_half: f64) -> f64 {
    let safe_half = if min_half.is_finite() {
        min_half.max(0.0)
    } else {
        0.0
    };
    let safe_scale = if output_scale.is_finite() {
        output_scale.max(0.0)
    } else {
        1.0
    };
    safe_half.min((normalized_radius.clamp(0.02, 0.95) * 100.0 * safe_scale).max(3.0))
}

/// Evaluates the edge lens optical profile (`LiquidGlassController.LensProfile`).
#[must_use]
pub fn lens_profile(normalized_distance: f64, broad: bool) -> f64 {
    let s = smoother01(normalized_distance);
    let one_minus_s = 1.0 - s;
    let profile = (256.0 / 27.0) * s * one_minus_s * one_minus_s * one_minus_s;
    if broad { profile.sqrt() } else { profile }
}

/// Super-linear edge bend gain (`LiquidGlassController.EdgeBendGain`).
#[must_use]
pub fn edge_bend_gain(edge_bend: f64) -> f64 {
    let bend = if edge_bend.is_finite() {
        edge_bend.max(0.0)
    } else {
        0.0
    };
    0.58 * bend.powf(1.5)
}

/// Optical refraction ray travel amplitude (`LiquidGlassController.RefractionAmplitude`).
#[must_use]
pub fn refraction_amplitude(
    rim_width: f64,
    refraction: f64,
    bevel_mode: i32,
    edge_bend: f64,
) -> f64 {
    let r = refraction.max(0.0);
    let response = r / (0.65 + 0.35 * r).max(0.001);
    let bevel_mult = if bevel_mode >= 1 { 1.08 } else { 1.0 };
    rim_width * edge_bend_gain(edge_bend) * response * bevel_mult
}

/// Directional lens width scaling for rounded capsule side caps (`LiquidGlassController.DirectionalLensWidth`).
#[must_use]
pub fn directional_lens_width(rim_width: f64, inward_normal_x: f64, edge_bend: f64) -> f64 {
    let bend = if edge_bend.is_finite() {
        edge_bend.max(0.0)
    } else {
        0.0
    };
    let side_axis = inward_normal_x.abs().clamp(0.0, 1.0).powf(2.6);
    rim_width * (1.0 + 0.5 * bend * side_axis)
}

/// Validates GPU source and notch geometry (`LiquidGlassController.IsGpuGeometryValid`).
#[must_use]
pub fn is_gpu_geometry_valid(src_w: f64, src_h: f64, notch_w: f64, notch_h: f64) -> bool {
    src_w >= 1.0
        && src_h >= 1.0
        && notch_w >= 1.0
        && notch_h >= 1.0
        && src_w + 1.5 >= notch_w
        && src_h + 1.5 >= notch_h
}

/// Sampling margin calculation inputs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SamplingMarginParams {
    /// Optical rim width in pixels.
    pub rim_width: f64,
    /// Refraction strength.
    pub refraction: f64,
    /// Chromatic aberration strength.
    pub chroma: f64,
    /// Fluid noise distortion strength.
    pub distortion: f64,
    /// Bevel mode (`>= 1` enables bevel shelf).
    pub bevel_mode: i32,
    /// Edge bend gain.
    pub edge_bend: f64,
}

/// Computes bounded desktop capture sampling margin in pixels (`[12, 512]`).
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    reason = "result is clamped to [12, 512]"
)]
pub fn compute_sampling_margin(p: SamplingMarginParams) -> i32 {
    let amplitude = refraction_amplitude(
        p.rim_width,
        p.refraction.clamp(0.0, 3.0),
        p.bevel_mode,
        p.edge_bend,
    );
    let chroma_offset = (p.chroma.clamp(0.0, 2.0) * (1.25 + p.rim_width * 0.085)).min(8.0);
    let fluid_offset = p.distortion.clamp(0.0, 2.0) * 2.25;
    ((amplitude + chroma_offset + fluid_offset + 3.0).ceil() as i32).clamp(12, 512)
}

/// Amortized pixel/map buffer capacity growth (`LiquidGlassController.GrowPixelBufferCapacity`).
#[must_use]
pub fn grow_pixel_buffer_capacity(current: i32, required: i32) -> i32 {
    if current >= required {
        return current;
    }
    let slack = (current / 4).clamp(4096, 65_536);
    required.max(current.saturating_add(slack))
}

/// Enforces minimum frame interval cap (`1000.0 / MaxTargetFps`).
#[must_use]
pub fn choose_locked_frame_interval_ms(configured_interval_ms: f64) -> f64 {
    (1000.0 / f64::from(MAX_TARGET_FPS)).max(configured_interval_ms)
}

/// Inputs for [`choose_frame_interval_ms`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameIntervalInput {
    /// Configured active frame interval in ms.
    pub active_interval_ms: f64,
    /// Milliseconds elapsed since last frame presentation or wake.
    pub unchanged_ms: i64,
    /// Whether the shell is eligible to back off (idle, not animating, has frame, no force refresh).
    pub can_back_off: bool,
}

/// Idle frame interval backoff policy (`LiquidGlassController.ChooseFrameIntervalMs`).
#[must_use]
pub fn choose_frame_interval_ms(input: FrameIntervalInput) -> f64 {
    if input.can_back_off && input.unchanged_ms >= 250 {
        (1000.0_f64 / 30.0).max(input.active_interval_ms)
    } else {
        input.active_interval_ms
    }
}

/// CPU work-adaptive interval backoff (`LiquidGlassController.ChooseProcessingIntervalMs`).
#[must_use]
pub fn choose_processing_interval_ms(interval_ms: f64, work_ms: f64, gpu_mode: bool) -> f64 {
    if gpu_mode {
        interval_ms
    } else {
        interval_ms.max((work_ms * 1.25).min(100.0))
    }
}

/// Next frame deadline clamped to `now_ms + interval_ms`.
#[must_use]
pub fn compute_next_frame_deadline(
    previous_deadline_ms: f64,
    interval_ms: f64,
    now_ms: f64,
) -> f64 {
    (previous_deadline_ms + interval_ms).min(now_ms + interval_ms)
}

/// Immutable view of GPU frame geometry and shader lens registers.
#[derive(Debug, Clone, Copy)]
pub struct GpuFrameView<'a> {
    /// `[x, y, width, height]` in physical pixels.
    pub geom: [i32; 4],
    /// Blur amount.
    pub blur: f32,
    /// Refraction bitmask (bit 0 participates in equality).
    pub refract: i32,
    /// 32x4 lens constant registers.
    pub lens: &'a [[f32; 4]; 32],
}

/// Compares two GPU frame descriptors matching `D3DImageFramePresenter.GpuFrame.FrameEquals`.
#[must_use]
pub fn gpu_frame_equals(lhs: GpuFrameView<'_>, rhs: GpuFrameView<'_>) -> bool {
    lhs.geom == rhs.geom
        && lhs.blur.to_bits() == rhs.blur.to_bits()
        && (lhs.refract & 1) == (rhs.refract & 1)
        && lhs.lens.iter().zip(rhs.lens.iter()).all(|(a, b)| {
            a.iter()
                .zip(b.iter())
                .all(|(x, y)| x.to_bits() == y.to_bits())
        })
}

/// Precomputes derived shader lens constants in-place (`GlassFrame.h:24-68`).
pub fn prepare_lens_constants(lens: &mut [[f32; 4]; 32]) {
    lens[0][1] = 1.0 / lens[0][0].max(1.0);
    lens[1][1] = 1.0 / lens[1][0].max(1.0);
    let half = 0.5 * lens[2][0].min(lens[3][0]);
    let rim = (half * 0.65).min(if lens[3][1] > 0.0 { lens[3][1] } else { 24.0 });
    let bevel = lens[31][0].clamp(0.0, 1.0);
    let b = lens[10][0].max(0.0);
    let base = lens[11][0].max(0.1) * std::f32::consts::E;
    let rate = lens[12][0].max(0.1) * (1.0 - 0.42 * bevel);
    lens[6][1] = rim;
    lens[6][2] = 1.0 / rim.max(1.0);
    lens[10][1] = b * base.powf(-lens[9][0].max(0.0));
    let profile_scale = (rim / half.max(1.0)).max(0.5);
    lens[12][1] = rate * base.log2() * profile_scale;
    lens[12][2] = std::f32::consts::LN_2 * lens[12][1];
    lens[12][3] = profile_scale;
    lens[15][1] = (0.16 + 0.20 * bevel) * (b * 0.45).min(1.0);
    let bend = lens[30][0].max(0.0);
    lens[30][1] = rim * (bend / (1.0 + bend));
    lens[30][2] = lens[30][1] / profile_scale;
    prepare_lighting_constants(lens, rim, bevel);
}

fn prepare_lighting_constants(lens: &mut [[f32; 4]; 32], rim: f32, bevel: f32) {
    let specular = lens[15][0].clamp(0.0, 2.5);
    lens[16][1] = 0.72 * lens[16][0].clamp(0.0, 2.5) + 0.42 * specular;
    lens[16][2] = lens[16][1].sqrt();
    lens[15][2] = 0.14 + 0.35 * specular;
    lens[26][1] = (lens[6][0] * 0.85).max(18.0 + 10.0 * bevel);
    lens[26][2] = 1.0 / lens[26][1];
    lens[26][3] = lens[6][0].max(lens[7][0]).max(rim).max(lens[26][1]);
    lens[31][1] = (rim * (0.12 + 0.06 * bevel)).max(1.5);
    lens[31][2] = 1.0 / (0.2 - lens[31][1]);
    let w = lens[2][0].max(1.0);
    let h = lens[3][0].max(1.0);
    lens[2][2] = -2.0 / w;
    lens[3][2] = -2.0 / h;
    if lens[24][0] * lens[25][0] > 0.001 {
        lens[22][1] = (lens[22][0].clamp(0.0, 1.0) - 0.5) * w;
        lens[23][1] = (lens[23][0].clamp(0.0, 1.0) - 0.5) * h;
        let press = lens[25][0].clamp(0.0, 1.0) * lens[24][0].clamp(0.0, 1.0);
        let spread = press.powi(4);
        let inverse_radius = |size: f32| {
            let reach = (size * 0.55).max(w.min(h) * 0.85);
            1.0 / (rim + (reach - rim) * spread).max(1.0)
        };
        lens[22][2] = inverse_radius(w);
        lens[23][2] = inverse_radius(h);
        lens[25][2] = lens[27][0].max(0.0) * rim * 0.18;
        lens[25][3] = press * (0.22 * specular + 0.32 * lens[26][0].max(0.0)).min(1.0);
    }
    let tracking = if lens[27][0] > 0.0 {
        0.75 * lens[24][0].clamp(0.0, 1.0)
    } else {
        0.0
    };
    let follow = |light: f32, pointer: f32| light + tracking * (pointer.clamp(0.0, 1.0) - light);
    lens[28][1] = (follow(lens[28][0], lens[22][0]) - 0.5) * w;
    lens[29][1] = (follow(lens[29][0], lens[23][0]) - 0.5) * h;
    lens[28][2] = 1.0 / (w * 0.72).max(1.0);
    lens[29][2] = 1.0 / (h * 0.95).max(1.0);
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::glass::miri_safe_proptest_config;

    #[test]
    fn rim_light_follows_hover_without_requiring_a_press() {
        let mut lens = [[0.0; 4]; 32];
        lens[2][0] = 200.;
        lens[3][0] = 80.;
        lens[22][0] = 0.9;
        lens[23][0] = 0.8;
        lens[24][0] = 1.;
        lens[27][0] = 1.;
        lens[28][0] = 0.5;
        lens[29][0] = -0.08;
        prepare_lens_constants(&mut lens);
        assert!(lens[28][1] > 0. && lens[29][1] > 0.);
        lens[22][0] = 0.1;
        prepare_lens_constants(&mut lens);
        assert!(lens[28][1] < 0.);
        lens[27][0] = 0.;
        prepare_lens_constants(&mut lens);
        assert!(lens[28][1].abs() < f32::EPSILON);
        assert!(lens[29][1] < 0.);
    }

    #[test]
    fn contact_spreads_from_the_pointer_as_pressure_rises() {
        let mut lens = [[0.; 4]; 32];
        lens[2][0] = 600.;
        lens[3][0] = 180.;
        lens[15][0] = 0.25;
        lens[22][0] = 0.25;
        lens[23][0] = 0.5;
        lens[24][0] = 1.;
        lens[25][0] = 0.7;
        prepare_lens_constants(&mut lens);
        assert_eq!(lens[22][1], -150.);
        assert_eq!(lens[23][1], 0.);
        assert!(lens[25][3] > 0.);
        assert!(150. * lens[22][2] > 1.);
        assert!(90. * lens[23][2] > 1.);
        lens[25][0] = 1.;
        prepare_lens_constants(&mut lens);
        assert!(150. * lens[22][2] < 1.);
        assert!(90. * lens[23][2] < 1.);
    }

    #[test]
    fn gpu_result_policy_and_geometry_match_baseline() {
        assert_eq!(
            classify_gpu_result(true, HRESULT_PENDING),
            GlassGpuRenderOutcome::UseBackdropFallback
        );
        assert_eq!(
            classify_gpu_result(false, HRESULT_PENDING),
            GlassGpuRenderOutcome::Fail
        );
        assert_eq!(classify_gpu_result(true, -1), GlassGpuRenderOutcome::Fail);
        assert_eq!(classify_gpu_result(true, 0), GlassGpuRenderOutcome::Submit);
        assert_eq!(
            classify_gpu_result(true, 1),
            GlassGpuRenderOutcome::KeepPrevious
        );

        assert_eq!(clamp_capture_origin(50, 200, 100, 1920), 100);
        assert_eq!(clamp_capture_origin(2000, 200, 100, 1920), 1820);
        assert!((compute_rim_width(0.0, 1.0, 50.0) - 3.0).abs() < 1e-12);
        assert!((edge_bend_gain(f64::NAN)).abs() < 1e-12);
        assert!(is_gpu_geometry_valid(99.0, 39.0, 100.0, 40.0));
        assert!(!is_gpu_geometry_valid(98.0, 40.0, 100.0, 40.0));
        assert_eq!(grow_pixel_buffer_capacity(0, 100), 4096);
        assert_eq!(grow_pixel_buffer_capacity(100_000, 101_000), 125_000);
    }

    #[test]
    fn compute_rim_width_handles_small_zero_and_nan_min_half() {
        assert!((compute_rim_width(0.25, 1.0, 1.5) - 1.5).abs() < 1e-12);
        assert!((compute_rim_width(0.25, 1.0, 0.0) - 0.0).abs() < 1e-12);
        assert!((compute_rim_width(0.25, 1.0, f64::NAN) - 0.0).abs() < 1e-12);
        assert!((compute_rim_width(0.25, f64::NAN, 50.0) - 25.0).abs() < 1e-12);
        assert!((compute_rim_width(f64::NAN, 1.0, 50.0) - 3.0).abs() < 1e-12);
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn capture_interval_is_always_positive_and_finite(
            fps in -500i32..5000,
            hz in -100i32..1000,
            ult in any::<bool>(),
        ) {
            let ms = compute_capture_interval_ms(fps, hz, ult);
            prop_assert!(ms.is_finite() && (1.0..=1000.0).contains(&ms));
        }
    }
}
