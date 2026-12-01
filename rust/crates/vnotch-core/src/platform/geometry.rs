//! Window placement, DPI scaling, rounded regions, and notch geometry calculations.

use crate::error::VnCoreError;

/// Default expanded notch width in DIPs when widgets or media are active.
pub const DEFAULT_EXPANDED_WIDTH: f64 = 480.0;
/// Compact expanded notch width in DIPs when no-widget mode is active without lyrics/music.
pub const COMPACT_NO_WIDGET_EXPANDED_WIDTH: f64 = 328.0;

const PLACEMENT_GAP_PX: f64 = 8.0;
const POPUP_MAX_HEIGHT_MIN: f64 = 60.0;
const POPUP_WORK_MARGIN_DIP: f64 = 16.0;
const POPUP_HEADER_CHROME_DIP: f64 = 90.0;
const VIEWPORT_MAX_HEIGHT_DIP: f64 = 260.0;
const VIEWPORT_CHANGE_EPSILON_DIP: f64 = 0.5;

/// Integer rectangle in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RectI32 {
    /// Left edge in screen pixels.
    pub left: i32,
    /// Top edge in screen pixels.
    pub top: i32,
    /// Width in pixels.
    pub width: i32,
    /// Height in pixels.
    pub height: i32,
}

/// Integer 2D point in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointI32 {
    /// X coordinate in pixels.
    pub x: i32,
    /// Y coordinate in pixels.
    pub y: i32,
}

/// Input for [`compute_screen_position`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenPositionRequest {
    /// Screen origin X in pixels.
    pub origin_x: f64,
    /// Screen origin Y in pixels.
    pub origin_y: f64,
    /// Local X in DIPs.
    pub local_x: f64,
    /// Local Y in DIPs.
    pub local_y: f64,
    /// Horizontal DPI scale factor.
    pub dpi_scale_x: f64,
    /// Vertical DPI scale factor.
    pub dpi_scale_y: f64,
}

/// Output of [`compute_screen_position`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenPosition {
    /// Physical screen X coordinate.
    pub x: f64,
    /// Physical screen Y coordinate.
    pub y: f64,
    /// Whether both `x` and `y` are finite.
    pub is_finite: bool,
}

/// Input for [`clamp_translation_placement`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TranslationClampRequest {
    /// Selection bounding box left edge.
    pub sel_left: f64,
    /// Selection bounding box top edge.
    pub sel_top: f64,
    /// Selection bounding box bottom edge.
    pub sel_bottom: f64,
    /// Monitor work-area left edge.
    pub work_left: f64,
    /// Monitor work-area top edge.
    pub work_top: f64,
    /// Monitor work-area right edge.
    pub work_right: f64,
    /// Monitor work-area bottom edge.
    pub work_bottom: f64,
    /// Popup width.
    pub width: f64,
    /// Popup height.
    pub height: f64,
}

/// Input for [`calc_rounded_window_region`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoundedRegionRequest {
    /// Window width in DIPs.
    pub width_dip: f64,
    /// Window height in DIPs.
    pub height_dip: f64,
    /// Outer margin in DIPs.
    pub margin_dip: f64,
    /// Corner radius in DIPs.
    pub corner_radius_dip: f64,
    /// Monitor DPI scale factor.
    pub dpi_scale: f64,
}

/// Rounded window region bounds in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoundedWindowRegion {
    /// Region left pixel.
    pub left: i32,
    /// Region top pixel.
    pub top: i32,
    /// Region right pixel.
    pub right: i32,
    /// Region bottom pixel.
    pub bottom: i32,
    /// Rounded corner ellipse diameter in pixels.
    pub corner_diameter: i32,
}

/// Input for [`compute_translation_drag_position`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DragPositionRequest {
    /// Window origin X at drag start.
    pub origin_x: f64,
    /// Window origin Y at drag start.
    pub origin_y: f64,
    /// Pointer start X.
    pub start_x: f64,
    /// Pointer start Y.
    pub start_y: f64,
    /// Current pointer X.
    pub screen_x: f64,
    /// Current pointer Y.
    pub screen_y: f64,
}

/// Input for [`compute_notch_geometry`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NotchGeometryRequest {
    /// Monitor left pixel.
    pub screen_left: i32,
    /// Monitor top pixel.
    pub screen_top: i32,
    /// Monitor width in pixels.
    pub screen_width: i32,
    /// Configured notch width in DIPs.
    pub settings_width: f64,
    /// Configured notch height in DIPs.
    pub settings_height: f64,
    /// Monitor DPI scale factor.
    pub scale: f64,
    /// Safe-area margin in pixels.
    pub margin: f64,
}

/// Computed notch bounds and expanded safe-area bounds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NotchGeometry {
    /// Notch left coordinate.
    pub notch_left: f64,
    /// Notch top coordinate.
    pub notch_top: f64,
    /// Notch width.
    pub notch_width: f64,
    /// Notch height.
    pub notch_height: f64,
    /// Safe-area left coordinate.
    pub safe_left: f64,
    /// Safe-area top coordinate.
    pub safe_top: f64,
    /// Safe-area width.
    pub safe_width: f64,
    /// Safe-area height.
    pub safe_height: f64,
}

/// Input for [`calculate_centered_bounds`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CenteredBoundsRequest {
    /// Screen left pixel.
    pub screen_left: i32,
    /// Screen width in pixels.
    pub screen_width: i32,
    /// Overlay width in DIPs.
    pub width_dip: f64,
    /// Overlay height in DIPs.
    pub height_dip: f64,
    /// Monitor DPI scale factor.
    pub dpi_scale: f64,
}

/// Relative anchor of the notch top-center within a monitor rectangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NotchPosition {
    /// Normalized horizontal fraction `[0.0, 1.0]`.
    pub x_fraction: f64,
    /// Normalized vertical fraction `[0.0, 1.0]`.
    pub y_fraction: f64,
}

impl NotchPosition {
    /// Computes a clamped [`NotchPosition`] from a screen rectangle and anchor pixel point.
    #[must_use]
    pub fn from_anchor(screen: RectI32, anchor: PointI32) -> Self {
        let xf = ((f64::from(anchor.x) - f64::from(screen.left)) / f64::from(screen.width))
            .clamp(0.0, 1.0);
        let yf = ((f64::from(anchor.y) - f64::from(screen.top)) / f64::from(screen.height))
            .clamp(0.0, 1.0);
        Self {
            x_fraction: xf,
            y_fraction: yf,
        }
    }

    /// Resolves pixel anchor coordinates within `screen` for a notch of `(notch_width, notch_height)`.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if `screen.width <= 0` or `screen.height <= 0`.
    pub fn resolve(
        self,
        screen: RectI32,
        notch_width: i32,
        notch_height: i32,
    ) -> Result<PointI32, VnCoreError> {
        if screen.width <= 0 || screen.height <= 0 {
            return Err(VnCoreError::InvalidArg(
                "screen dimensions must be positive",
            ));
        }
        let width = notch_width.clamp(0, screen.width);
        let height = notch_height.clamp(0, screen.height);
        let x_frac = if self.x_fraction.is_finite() {
            self.x_fraction.clamp(0.0, 1.0)
        } else {
            0.5
        };
        let y_frac = if self.y_fraction.is_finite() {
            self.y_fraction.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let raw_x = round_to_i32_ties_even(x_frac * f64::from(screen.width));
        let min_x = width / 2;
        let max_x = screen.width - (width + 1) / 2;
        let clamped_x = raw_x.clamp(min_x, max_x);
        let raw_y = round_to_i32_ties_even(y_frac * f64::from(screen.height));
        let clamped_y = raw_y.min(screen.height - height);
        Ok(PointI32 {
            x: screen.left.saturating_add(clamped_x),
            y: screen.top.saturating_add(clamped_y),
        })
    }
}

/// Shell visibility flags for [`is_effectively_notch_visible`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShellVisibilityFlags {
    /// Base user-configured notch visibility.
    pub is_notch_visible: bool,
    /// Hidden because a fullscreen window covers the monitor.
    pub is_hidden_by_fullscreen: bool,
    /// Hidden due to idle auto-hide.
    pub is_hidden_by_idle: bool,
}

/// Mode flags for [`compute_expanded_width`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExpandedWidthFlags {
    /// Whether no-widget mode is enabled.
    pub is_no_widget_mode: bool,
    /// Whether live lyrics are active.
    pub is_lyrics_active: bool,
    /// Whether music view is expanded.
    pub is_music_expanded: bool,
}

#[inline]
fn clamp_f64_compat(value: f64, min_val: f64, max_val: f64) -> f64 {
    if value < min_val {
        min_val
    } else if value > max_val {
        max_val
    } else {
        value
    }
}

#[inline]
fn math_f64_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a > b {
        a
    } else {
        b
    }
}

/// IEEE-754 binary64 `1.5 * 2^52`, shifting `[-(2^50), +(2^50)]` into `[2^52, 2^53)` (ULP = 1.0) with even parity.
const ROUND_TIES_EVEN_MAGIC: f64 = 6_755_399_441_055_744.0;

/// Rounds `value` to `i32` using round-half-to-even (`std::rint` / `Math.Round`), returning `i32::MIN` on non-finite or overflow.
#[must_use]
pub fn round_to_i32_ties_even(value: f64) -> i32 {
    if !(-2_147_483_649.0..=2_147_483_648.0).contains(&value) {
        return i32::MIN;
    }
    let rounded = (value + ROUND_TIES_EVEN_MAGIC) - ROUND_TIES_EVEN_MAGIC;
    if !(-2_147_483_648.0..=2_147_483_647.0).contains(&rounded) {
        return i32::MIN;
    }
    #[allow(
        clippy::cast_possible_truncation,
        reason = "rounded is a finite integer verified within [i32::MIN, i32::MAX]"
    )]
    {
        rounded as i32
    }
}

/// Computes physical screen coordinates from origin, local DIP offset, and DPI scales.
#[must_use]
pub fn compute_screen_position(req: ScreenPositionRequest) -> ScreenPosition {
    let x = req.origin_x + (req.local_x * req.dpi_scale_x).round();
    let y = req.origin_y + (req.local_y * req.dpi_scale_y).round();
    ScreenPosition {
        x,
        y,
        is_finite: x.is_finite() && y.is_finite(),
    }
}

/// Clamps translation popup placement inside the monitor work area, flipping above selection if clipped below.
#[must_use]
pub fn clamp_translation_placement(req: TranslationClampRequest) -> (f64, f64) {
    let max_x = math_f64_max(req.work_left, req.work_right - req.width);
    let x = clamp_f64_compat(req.sel_left, req.work_left, max_x);

    let mut y = req.sel_bottom + PLACEMENT_GAP_PX;
    if y + req.height > req.work_bottom {
        y = req.sel_top - req.height - PLACEMENT_GAP_PX;
    }
    let max_y = math_f64_max(req.work_top, req.work_bottom - req.height);
    let clamped_y = clamp_f64_compat(y, req.work_top, max_y);
    (x, clamped_y)
}

/// Computes physical pixel rounded-rectangle window region from DIP dimensions and DPI scale.
#[must_use]
pub fn calc_rounded_window_region(req: RoundedRegionRequest) -> RoundedWindowRegion {
    let scale = if req.dpi_scale > 0.0 && req.dpi_scale.is_finite() {
        req.dpi_scale
    } else {
        1.0
    };
    let min_dim_dip = req.margin_dip * 2.0 + 1.0;
    let left = round_to_i32_ties_even(req.margin_dip * scale);
    let top = left;
    let right_raw =
        round_to_i32_ties_even((math_f64_max(req.width_dip, min_dim_dip) - req.margin_dip) * scale);
    let bottom_raw = round_to_i32_ties_even(
        (math_f64_max(req.height_dip, min_dim_dip) - req.margin_dip) * scale,
    );
    let right = left.saturating_add(1).max(right_raw);
    let bottom = top.saturating_add(1).max(bottom_raw);
    let corner_diameter = 1.max(round_to_i32_ties_even(req.corner_radius_dip * 2.0 * scale));
    RoundedWindowRegion {
        left,
        top,
        right,
        bottom,
        corner_diameter,
    }
}

/// Computes translation popup maximum height and panel maximum height in DIPs.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if inputs are non-finite or `dpi_scale_y <= 0.0`.
pub fn compute_translation_popup_limits(
    work_height: f64,
    dpi_scale_y: f64,
) -> Result<(f64, f64), VnCoreError> {
    if dpi_scale_y <= 0.0 || !work_height.is_finite() || !dpi_scale_y.is_finite() {
        return Err(VnCoreError::InvalidArg(
            "popup limits require finite work_height and positive finite dpi_scale_y",
        ));
    }
    let max_height = POPUP_MAX_HEIGHT_MIN.max(work_height / dpi_scale_y - POPUP_WORK_MARGIN_DIP);
    let panel_max_height = 1.0_f64.max(max_height - POPUP_HEADER_CHROME_DIP);
    Ok((max_height, panel_max_height))
}

/// Computes translation scroll viewport height and whether it changed by at least `0.5` DIP.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `panel_max_height` or `chrome_height` is `NaN`.
pub fn compute_translation_viewport_height(
    panel_max_height: f64,
    chrome_height: f64,
    current_max_height: f64,
) -> Result<(f64, bool), VnCoreError> {
    if panel_max_height.is_nan() || chrome_height.is_nan() {
        return Err(VnCoreError::InvalidArg(
            "viewport height inputs cannot be NaN",
        ));
    }
    let height = (panel_max_height - chrome_height).clamp(1.0, VIEWPORT_MAX_HEIGHT_DIP);
    let changed = (current_max_height - height).abs() >= VIEWPORT_CHANGE_EPSILON_DIP;
    Ok((height, changed))
}

/// Computes rounded target window position during translation popup drag.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if any coordinate is non-finite.
pub fn compute_translation_drag_position(
    req: DragPositionRequest,
) -> Result<(i32, i32), VnCoreError> {
    if !req.origin_x.is_finite()
        || !req.origin_y.is_finite()
        || !req.start_x.is_finite()
        || !req.start_y.is_finite()
        || !req.screen_x.is_finite()
        || !req.screen_y.is_finite()
    {
        return Err(VnCoreError::InvalidArg(
            "drag position inputs must all be finite",
        ));
    }
    let pos_x = req.origin_x + (req.screen_x - req.start_x);
    let pos_y = req.origin_y + (req.screen_y - req.start_y);
    Ok((round_to_i32_ties_even(pos_x), round_to_i32_ties_even(pos_y)))
}

/// Computes notch pixel bounds and expanded safe-area bounds on the target monitor.
#[must_use]
pub fn compute_notch_geometry(req: NotchGeometryRequest) -> NotchGeometry {
    let notch_width = req.settings_width * req.scale;
    let notch_height = req.settings_height * req.scale;
    let notch_left = f64::from(req.screen_left) + (f64::from(req.screen_width) - notch_width) / 2.0;
    let notch_top = f64::from(req.screen_top);
    NotchGeometry {
        notch_left,
        notch_top,
        notch_width,
        notch_height,
        safe_left: notch_left - req.margin,
        safe_top: notch_top,
        safe_width: notch_width + req.margin * 2.0,
        safe_height: notch_height + req.margin,
    }
}

/// Computes horizontally centered `(x, width, height)` bounds in physical pixels.
#[must_use]
pub fn calculate_centered_bounds(req: CenteredBoundsRequest) -> (i32, i32, i32) {
    let width = round_to_i32_ties_even(req.width_dip * req.dpi_scale);
    let height = round_to_i32_ties_even(req.height_dip * req.dpi_scale);
    let x = req.screen_left + (req.screen_width - width) / 2;
    (x, width, height)
}

/// Scales DIPs into physical pixels using round-half-to-even.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `dip` or `scale` is non-finite or `scale <= 0.0`.
pub fn calc_scaled_pixels(dip: f64, scale: f64) -> Result<i32, VnCoreError> {
    if !dip.is_finite() || !scale.is_finite() || scale <= 0.0 {
        return Err(VnCoreError::InvalidArg(
            "dip and scale must be finite with positive scale",
        ));
    }
    Ok(round_to_i32_ties_even(dip * scale))
}

/// Computes the clamped normalized horizontal anchor ratio `[0.0, 1.0]` within a screen span.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `anchor_x` is non-finite or `screen_width <= 0`.
pub fn notch_position_ratio_from_anchor(
    anchor_x: f64,
    screen_left: i32,
    screen_width: i32,
) -> Result<f64, VnCoreError> {
    if !anchor_x.is_finite() || screen_width <= 0 {
        return Err(VnCoreError::InvalidArg(
            "anchor_x must be finite and screen_width must be positive",
        ));
    }
    Ok(((anchor_x - f64::from(screen_left)) / f64::from(screen_width)).clamp(0.0, 1.0))
}

/// Returns whether the notch is effectively visible given fullscreen and idle hide states.
#[must_use]
pub const fn is_effectively_notch_visible(flags: ShellVisibilityFlags) -> bool {
    flags.is_notch_visible && !flags.is_hidden_by_fullscreen && !flags.is_hidden_by_idle
}

/// Computes the expanded notch width in DIPs.
#[must_use]
pub const fn compute_expanded_width(flags: ExpandedWidthFlags) -> f64 {
    if flags.is_no_widget_mode && !flags.is_lyrics_active && !flags.is_music_expanded {
        COMPACT_NO_WIDGET_EXPANDED_WIDTH
    } else {
        DEFAULT_EXPANDED_WIDTH
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn screen_position_handles_non_finite() {
        let pos = compute_screen_position(ScreenPositionRequest {
            origin_x: f64::NAN,
            origin_y: 0.0,
            local_x: 1.0,
            local_y: 1.0,
            dpi_scale_x: 1.0,
            dpi_scale_y: 1.0,
        });
        assert!(!pos.is_finite);
    }

    #[test]
    fn rounded_region_clamps_non_finite_dpi_to_one() {
        let r = calc_rounded_window_region(RoundedRegionRequest {
            width_dip: 100.0,
            height_dip: 100.0,
            margin_dip: 10.0,
            corner_radius_dip: 8.0,
            dpi_scale: f64::NAN,
        });
        assert_eq!(r.left, 10);
        assert_eq!(r.corner_diameter, 16);
    }

    #[test]
    fn notch_position_handles_nan_and_clamps_anchor() {
        let nan_pos = NotchPosition {
            x_fraction: f64::NAN,
            y_fraction: f64::NEG_INFINITY,
        };
        let screen = RectI32 {
            left: 0,
            top: 0,
            width: 1920,
            height: 1080,
        };
        assert_eq!(
            nan_pos.resolve(screen, 200, 32),
            Ok(PointI32 { x: 960, y: 0 })
        );
        let clamped = NotchPosition::from_anchor(screen, PointI32 { x: -100, y: 2000 });
        assert_eq!(
            clamped,
            NotchPosition {
                x_fraction: 0.0,
                y_fraction: 1.0
            }
        );
    }

    #[test]
    fn notch_position_rejects_non_positive_screen_dimensions() {
        let pos = NotchPosition {
            x_fraction: 0.5,
            y_fraction: 0.0,
        };
        for (w, h) in [(-1, 1080), (1920, 0), (0, -5)] {
            let screen = RectI32 {
                left: 0,
                top: 0,
                width: w,
                height: h,
            };
            assert!(matches!(
                pos.resolve(screen, 200, 32),
                Err(VnCoreError::InvalidArg(_))
            ));
        }
    }

    #[test]
    fn round_to_i32_ties_even_matches_libm_edge_cases() {
        let cases = [
            (0.0, 0),
            (-0.0, 0),
            (0.5, 0),
            (-0.5, 0),
            (1.5, 2),
            (-1.5, -2),
            (2.5, 2),
            (-2.5, -2),
            (0.499_999_999_999_999_94, 0),
            (-0.499_999_999_999_999_94, 0),
            (f64::from(i32::MAX) - 0.5, i32::MAX - 1),
            (f64::from(i32::MAX) + 0.4, i32::MAX),
            (f64::from(i32::MAX) + 0.5, i32::MIN),
            (f64::from(i32::MIN) - 0.5, i32::MIN),
            (f64::from(i32::MIN) - 1.0, i32::MIN),
            (f64::NAN, i32::MIN),
            (f64::INFINITY, i32::MIN),
            (f64::NEG_INFINITY, i32::MIN),
        ];
        for (input, expected) in cases {
            assert_eq!(round_to_i32_ties_even(input), expected, "input={input}");
        }
    }

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]

        #[test]
        fn round_to_i32_ties_even_matches_std_ties_even(x in prop::num::f64::ANY) {
            let expected = if x.is_finite() {
                let r = x.round_ties_even();
                if (-2_147_483_648.0..=2_147_483_647.0).contains(&r) {
                    #[allow(clippy::cast_possible_truncation, reason = "verified range")]
                    { r as i32 }
                } else {
                    i32::MIN
                }
            } else {
                i32::MIN
            };
            prop_assert_eq!(round_to_i32_ties_even(x), expected);
        }

        #[test]
        fn rounded_region_always_has_positive_area_for_valid_inputs(
            w in 0.0f64..5000.0,
            h in 0.0f64..5000.0,
            m in 0.0f64..100.0,
            r in 0.0f64..100.0,
            s in 0.5f64..4.0,
        ) {
            let region = calc_rounded_window_region(RoundedRegionRequest {
                width_dip: w,
                height_dip: h,
                margin_dip: m,
                corner_radius_dip: r,
                dpi_scale: s,
            });
            prop_assert!(region.right > region.left);
            prop_assert!(region.bottom > region.top);
            prop_assert!(region.corner_diameter >= 1);
        }

        #[test]
        fn notch_position_resolve_stays_inside_screen(
            xf in -2.0f64..3.0,
            yf in -2.0f64..3.0,
            nw in 0i32..2500,
            nh in 0i32..1500,
        ) {
            let screen = RectI32 { left: 100, top: 50, width: 1920, height: 1080 };
            let pos = NotchPosition { x_fraction: xf, y_fraction: yf }
                .resolve(screen, nw, nh)
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            prop_assert!(pos.x >= screen.left && pos.x <= screen.left + screen.width);
            prop_assert!(pos.y >= screen.top && pos.y <= screen.top + screen.height);
        }
    }
}
