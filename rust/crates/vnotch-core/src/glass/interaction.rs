//! 6-spring Liquid Glass interaction state and surface binder optical calculations.

const REST_LIGHT_X: f64 = 0.5;
const REST_LIGHT_Y: f64 = -0.08;
const POS_TOL: f64 = 0.0001;
const VEL_TOL: f64 = 0.001;

/// 6-spring pointer/press/light interaction state (`VnGlassInteractionState`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GlassInteractionState {
    /// Target pointer X in `[0.0, 1.0]`.
    pub target_x: f64,
    /// Target pointer Y in `[0.0, 1.0]`.
    pub target_y: f64,
    /// Current pointer X.
    pub x: f64,
    /// Current pointer Y.
    pub y: f64,
    /// Pointer X velocity.
    pub velocity_x: f64,
    /// Pointer Y velocity.
    pub velocity_y: f64,
    /// Current active intensity.
    pub active: f64,
    /// Target active intensity.
    pub active_target: f64,
    /// Active intensity velocity.
    pub active_velocity: f64,
    /// Current press intensity.
    pub press: f64,
    /// Target press intensity.
    pub press_target: f64,
    /// Press intensity velocity.
    pub press_velocity: f64,
    /// Current highlight X.
    pub light_x: f64,
    /// Current highlight Y.
    pub light_y: f64,
    /// Highlight X velocity.
    pub light_velocity_x: f64,
    /// Highlight Y velocity.
    pub light_velocity_y: f64,
}

#[inline]
fn step_spring_damped(
    value: &mut f64,
    velocity: &mut f64,
    target: f64,
    (stiffness, damp_factor, dt): (f64, f64, f64),
) {
    *velocity += (target - *value) * stiffness * dt;
    *velocity *= damp_factor;
    *value += *velocity * dt;
}

#[inline]
fn is_axis_settled(value: f64, velocity: f64, target: f64) -> bool {
    (value - target).abs() <= POS_TOL && velocity.abs() <= VEL_TOL
}

impl GlassInteractionState {
    /// Advances all 6 exponential-damped springs by `delta_time` (clamped to `[0, 0.05]`).
    /// Returns `true` when all axes have settled at their targets.
    pub fn advance(&mut self, delta_time: f64) -> bool {
        let dt = delta_time.clamp(0.0, 1.0 / 20.0);
        let damp18 = (-18.0 * dt).exp();
        let damp15 = (-15.0 * dt).exp();
        let damp14 = (-14.0 * dt).exp();

        self.step_primary_springs(dt, damp18, damp15);
        let light_target_x = REST_LIGHT_X + (self.x - REST_LIGHT_X) * self.press;
        let light_target_y = REST_LIGHT_Y + (self.y - REST_LIGHT_Y) * self.press;
        step_spring_damped(
            &mut self.light_x,
            &mut self.light_velocity_x,
            light_target_x,
            (75.0, damp14, dt),
        );
        step_spring_damped(
            &mut self.light_y,
            &mut self.light_velocity_y,
            light_target_y,
            (75.0, damp14, dt),
        );
        let settled = self.all_axes_settled(light_target_x, light_target_y);
        if settled {
            self.snap_to_targets();
        }
        settled
    }

    #[inline]
    fn step_primary_springs(&mut self, dt: f64, damp18: f64, damp15: f64) {
        step_spring_damped(
            &mut self.x,
            &mut self.velocity_x,
            self.target_x,
            (150.0, damp18, dt),
        );
        step_spring_damped(
            &mut self.y,
            &mut self.velocity_y,
            self.target_y,
            (150.0, damp18, dt),
        );
        step_spring_damped(
            &mut self.active,
            &mut self.active_velocity,
            self.active_target,
            (95.0, damp15, dt),
        );
        step_spring_damped(
            &mut self.press,
            &mut self.press_velocity,
            self.press_target,
            (210.0, damp18, dt),
        );
    }

    fn all_axes_settled(&self, light_target_x: f64, light_target_y: f64) -> bool {
        is_axis_settled(self.x, self.velocity_x, self.target_x)
            && is_axis_settled(self.y, self.velocity_y, self.target_y)
            && is_axis_settled(self.active, self.active_velocity, self.active_target)
            && is_axis_settled(self.press, self.press_velocity, self.press_target)
            && is_axis_settled(self.light_x, self.light_velocity_x, light_target_x)
            && is_axis_settled(self.light_y, self.light_velocity_y, light_target_y)
    }

    /// Snaps all 6 axes immediately to their targets and zeros all velocities.
    pub fn snap_to_targets(&mut self) {
        self.x = self.target_x;
        self.y = self.target_y;
        self.active = self.active_target;
        self.press = self.press_target;
        self.light_x = REST_LIGHT_X + (self.x - REST_LIGHT_X) * self.press;
        self.light_y = REST_LIGHT_Y + (self.y - REST_LIGHT_Y) * self.press;
        self.velocity_x = 0.0;
        self.velocity_y = 0.0;
        self.active_velocity = 0.0;
        self.press_velocity = 0.0;
        self.light_velocity_x = 0.0;
        self.light_velocity_y = 0.0;
    }
}

/// CPU glass rim layer opacities (`VnCpuRimOpacities`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CpuRimOpacities {
    /// Clamped active Fresnel intensity.
    pub active_fresnel: f64,
    /// Outer rim opacity.
    pub rim: f64,
    /// Depth rim opacity.
    pub depth_rim: f64,
    /// Fresnel bloom opacity.
    pub fresnel_bloom: f64,
    /// Primary Fresnel opacity.
    pub fresnel: f64,
    /// Inner Fresnel opacity.
    pub inner_fresnel: f64,
    /// Specular highlight opacity.
    pub specular: f64,
    /// Cool chromatic rim opacity.
    pub cool_rim: f64,
    /// Warm chromatic rim opacity.
    pub warm_rim: f64,
}

/// Computes CPU rim layer opacities from normalized surface binder parameters.
#[must_use]
pub fn compute_cpu_rim_opacities(
    edge_highlight: f64,
    specular: f64,
    fresnel: f64,
    chroma: f64,
) -> CpuRimOpacities {
    let edge = edge_highlight.clamp(0.0, 1.0);
    let spec = specular.clamp(0.0, 1.0);
    let fres = fresnel.clamp(0.0, 1.0);
    let spectral = chroma.clamp(0.0, 2.0);
    let fresnel_energy = fres.sqrt();
    let spectral_opacity = (spectral * 0.30 + edge * 0.10).clamp(0.0, 0.52);

    CpuRimOpacities {
        active_fresnel: fres,
        rim: edge.sqrt() * 0.82,
        depth_rim: (edge * 0.34 + fres * 0.24).clamp(0.0, 0.46),
        fresnel_bloom: fresnel_energy * 0.30,
        fresnel: fresnel_energy * 0.94,
        inner_fresnel: fresnel_energy * 0.64,
        specular: spec * 0.92,
        cool_rim: spectral_opacity,
        warm_rim: spectral_opacity * 0.76,
    }
}

/// Input snapshot for [`step_dynamic_fresnel`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicFresnelInput {
    /// Current monotonic millisecond tick.
    pub now_ticks: i64,
    /// Previous monotonic millisecond tick (`0` on first step).
    pub last_ticks: i64,
    /// Active Fresnel energy level.
    pub active_fresnel_level: f64,
    /// Optical sample light X.
    pub light_x: f64,
    /// Optical sample light Y.
    pub light_y: f64,
    /// Optical sample contrast.
    pub contrast: f64,
    /// Sampled backdrop RGB `(r, g, b)`.
    pub optic_rgb: [u8; 3],
    /// Current Fresnel X coordinate.
    pub cur_x: f64,
    /// Current Fresnel Y coordinate.
    pub cur_y: f64,
    /// Current smoothed contrast.
    pub cur_contrast: f64,
    /// Current smoothed tint RGB `(r, g, b)`.
    pub cur_tint_rgb: [u8; 3],
}

/// Output snapshot from [`step_dynamic_fresnel`] (`VnDynamicFresnelStep`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicFresnelStep {
    /// Updated Fresnel X coordinate.
    pub fresnel_x: f64,
    /// Updated Fresnel Y coordinate.
    pub fresnel_y: f64,
    /// Updated smoothed contrast.
    pub fresnel_contrast: f64,
    /// Smoothed tint color `[r, g, b]`.
    pub tint_rgb: [u8; 3],
    /// Bright highlight tint `[r, g, b]`.
    pub bright_rgb: [u8; 3],
    /// Mid-tone tint `[r, g, b]`.
    pub mid_rgb: [u8; 3],
    /// Inner shadow alpha byte.
    pub inner_shadow_a: u8,
    /// Radial gradient origin X.
    pub origin_x: f64,
    /// Radial gradient origin Y.
    pub origin_y: f64,
    /// Radial gradient radius X.
    pub radius_x: f64,
    /// Radial gradient radius Y.
    pub radius_y: f64,
    /// Bloom layer opacity.
    pub bloom_opacity: f64,
    /// Primary Fresnel opacity.
    pub fresnel_opacity: f64,
    /// Inner Fresnel opacity.
    pub inner_fresnel_opacity: f64,
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "value is checked in (0.0, 255.0) before inline round-ties-to-even"
)]
fn round_to_byte(value: f64) -> u8 {
    if !value.is_finite() || value <= 0.0 {
        return 0;
    }
    if value >= 255.0 {
        return 255;
    }
    let trunc = value as i32;
    let frac = value - f64::from(trunc);
    let rounded = if frac > 0.5 || (frac.to_bits() == 0.5_f64.to_bits() && (trunc & 1) != 0) {
        trunc + 1
    } else {
        trunc
    };
    rounded.clamp(0, 255) as u8
}

fn build_fresnel_tint(rgb: [u8; 3]) -> [u8; 3] {
    let [red, green, blue] = rgb;
    let rf = f64::from(red);
    let gf = f64::from(green);
    let bf = f64::from(blue);
    let luminance = 0.299 * rf + 0.587 * gf + 0.114 * bf;
    let mut r = luminance + (rf - luminance) * 1.30;
    let mut g = luminance + (gf - luminance) * 1.30;
    let mut b = luminance + (bf - luminance) * 1.30;
    let peak = r.max(g).max(b);
    if peak < 12.0 {
        return [104, 116, 130];
    }
    if peak < 96.0 {
        let lift = 96.0 / peak;
        r *= lift;
        g *= lift;
        b *= lift;
    }
    [round_to_byte(r), round_to_byte(g), round_to_byte(b)]
}

fn interpolate_rgb(from: [u8; 3], to: [u8; 3], amount: f64) -> [u8; 3] {
    let t = amount.clamp(0.0, 1.0);
    [
        round_to_byte(f64::from(from[0]) + f64::from(i32::from(to[0]) - i32::from(from[0])) * t),
        round_to_byte(f64::from(from[1]) + f64::from(i32::from(to[1]) - i32::from(from[1])) * t),
        round_to_byte(f64::from(from[2]) + f64::from(i32::from(to[2]) - i32::from(from[2])) * t),
    ]
}

/// Steps the dynamic Fresnel tint, origin, and opacity curves by elapsed time.
#[must_use]
#[allow(
    clippy::cast_precision_loss,
    reason = "tick difference clamped to [0, 0.25] seconds"
)]
pub fn step_dynamic_fresnel(input: DynamicFresnelInput) -> DynamicFresnelStep {
    let elapsed_s = if input.last_ticks == 0 {
        1.0
    } else {
        ((input.now_ticks - input.last_ticks) as f64 / 1000.0).clamp(0.0, 0.25)
    };
    let response = 1.0 - (-elapsed_s * 1.1).exp();
    let target_x = (0.42 + input.light_x * 0.08).clamp(0.34, 0.50);
    let target_y = (0.34 + input.light_y * 0.07).clamp(0.27, 0.41);
    let next_x = input.cur_x + (target_x - input.cur_x) * response;
    let next_y = input.cur_y + (target_y - input.cur_y) * response;
    let next_contrast =
        input.cur_contrast + (input.contrast.clamp(0.0, 1.0) - input.cur_contrast) * response;

    let target_tint = build_fresnel_tint(input.optic_rgb);
    let tint_rgb = interpolate_rgb(input.cur_tint_rgb, target_tint, response);
    let bright_rgb = interpolate_rgb(tint_rgb, [255, 255, 255], 0.68);
    let mid_rgb = interpolate_rgb(tint_rgb, [255, 255, 255], 0.42);

    let fresnel_energy = input.active_fresnel_level.clamp(0.0, 1.0).sqrt();
    let contrast_response = 0.94 + next_contrast * 0.12;

    DynamicFresnelStep {
        fresnel_x: next_x,
        fresnel_y: next_y,
        fresnel_contrast: next_contrast,
        tint_rgb,
        bright_rgb,
        mid_rgb,
        inner_shadow_a: round_to_byte(82.0 + next_contrast * 48.0),
        origin_x: (0.5 + (next_x - 0.5) * 0.72).clamp(0.30, 0.62),
        origin_y: (0.5 + (next_y - 0.5) * 0.72).clamp(0.26, 0.58),
        radius_x: 0.84 - next_contrast * 0.08,
        radius_y: 0.90 - next_contrast * 0.06,
        bloom_opacity: (fresnel_energy * (0.24 + next_contrast * 0.08)).clamp(0.0, 0.42),
        fresnel_opacity: (fresnel_energy * 0.98 * contrast_response).clamp(0.0, 1.0),
        inner_fresnel_opacity: (fresnel_energy * (0.58 + next_contrast * 0.10)).clamp(0.0, 0.76),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::glass::miri_safe_proptest_config;

    #[test]
    fn interaction_state_settles_after_snap() {
        let mut s = GlassInteractionState {
            target_x: 0.9,
            target_y: 0.2,
            active_target: 1.0,
            press_target: 1.0,
            ..Default::default()
        };
        assert!(!s.advance(1.0 / 60.0));
        s.snap_to_targets();
        assert!(s.advance(1.0 / 60.0));
    }

    #[test]
    fn round_to_byte_matches_round_ties_even_on_half_boundaries() {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "test helper clamps rounded value to [0, 255]"
        )]
        let ref_byte = |v: f64| -> u8 {
            u8::try_from((v.round_ties_even() as i32).clamp(0, 255)).unwrap_or(0)
        };
        for i in 0..=255 {
            let v = f64::from(i) + 0.5;
            assert_eq!(round_to_byte(v), ref_byte(v));
            assert_eq!(round_to_byte(v - 1e-12), ref_byte(v - 1e-12));
            assert_eq!(round_to_byte(v + 1e-12), ref_byte(v + 1e-12));
        }
        assert_eq!(round_to_byte(f64::NAN), 0);
        assert_eq!(round_to_byte(-0.5), 0);
        assert_eq!(round_to_byte(255.5), 255);
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn rim_opacities_stay_in_unit_bounds(
            edge in -1.0f64..3.0,
            spec in -1.0f64..3.0,
            fres in -1.0f64..3.0,
            chroma in -1.0f64..5.0,
        ) {
            let r = compute_cpu_rim_opacities(edge, spec, fres, chroma);
            prop_assert!((0.0..=1.0).contains(&r.active_fresnel));
            prop_assert!((0.0..=1.0).contains(&r.rim));
            prop_assert!((0.0..=0.52).contains(&r.cool_rim));
            prop_assert!((0.0..=0.94).contains(&r.fresnel));
        }
    }
}
