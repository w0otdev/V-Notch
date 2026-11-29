//! Spotlight window measure width and entrance animation size calculations.

/// Default fallback width when neither actual nor configured width is positive finite.
pub const DEFAULT_MEASURE_WIDTH: f64 = 768.0;

/// Four-sided layout margins matching WPF `Thickness`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LayoutMargins {
    /// Left margin in DIPs.
    pub left: f64,
    /// Top margin in DIPs.
    pub top: f64,
    /// Right margin in DIPs.
    pub right: f64,
    /// Bottom margin in DIPs.
    pub bottom: f64,
}

fn is_positive_finite(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

/// Resolves Spotlight measure width from `actual_width`, `configured_width`, or `768.0`.
#[must_use]
pub fn resolve_measure_width(actual_width: f64, configured_width: f64) -> f64 {
    if is_positive_finite(actual_width) {
        return actual_width;
    }
    if is_positive_finite(configured_width) {
        return configured_width;
    }
    DEFAULT_MEASURE_WIDTH
}

/// Computes `(width, height)` for the Spotlight entrance animation clamped to `>= 1.0`.
#[must_use]
pub fn calculate_entrance_size(
    measure_width: f64,
    desired_height: f64,
    actual_height: f64,
    margins: LayoutMargins,
) -> (f64, f64) {
    let width = (measure_width - margins.left - margins.right).max(1.0);
    let mut height = desired_height - margins.top - margins.bottom;
    if !is_positive_finite(height) {
        height = if is_positive_finite(actual_height) {
            actual_height.max(1.0)
        } else {
            1.0
        };
    }
    (width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_metrics_handle_non_finite_and_clamps() {
        assert!((resolve_measure_width(f64::NAN, f64::INFINITY) - 768.0).abs() < 1e-9);
        assert!((resolve_measure_width(640.0, 800.0) - 640.0).abs() < 1e-9);
        let (w, h) = calculate_entrance_size(
            20.0,
            10.0,
            200.0,
            LayoutMargins {
                left: 16.0,
                top: 12.0,
                right: 16.0,
                bottom: 12.0,
            },
        );
        assert!((w - 1.0).abs() < 1e-9);
        assert!((h - 200.0).abs() < 1e-9);
    }
}
