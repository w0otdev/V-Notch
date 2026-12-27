//! Visualizer bar layout and morphing quad geometry (`Play`, `Pause`, `Check`).

use crate::VnCoreError;

/// Input configuration for stepping visualizer bar rectangles and opacities.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisualizerStepInput<'a> {
    /// Current target bar heights (optional).
    pub current_heights: Option<&'a [f64]>,
    /// Smoothed bar heights (optional).
    pub smoothed_heights: Option<&'a [f64]>,
    /// Draw-interpolated bar heights (optional; required to emit bar rects).
    pub draw_heights: Option<&'a [f64]>,
    /// Number of visualizer bars (`> 0`).
    pub bar_count: usize,
    /// Container width in DIPs.
    pub width: f64,
    /// Container height in DIPs.
    pub height: f64,
    /// Horizontal DPI scale factor.
    pub dpi_scale_x: f64,
    /// Vertical DPI scale factor.
    pub dpi_scale_y: f64,
    /// Current frame opacity.
    pub current_opacity: f64,
    /// Icon morph blend factor `[0.0, 1.0]`.
    pub icon_mix: f64,
}

/// Output scalars produced by [`visualizer_step_bars`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisualizerStepOutput {
    /// Corner radius for each bar pill.
    pub corner_radius: f64,
    /// Blended frame opacity.
    pub frame_opacity: f64,
    /// Morph overlay opacity.
    pub morph_opacity: f64,
    /// Bars opacity (`1.0 - morph_opacity`).
    pub bars_opacity: f64,
    /// Whether smoothed heights have settled within tolerance.
    pub draw_settled: bool,
}

/// Input parameters for computing morphed icon quads from visualizer bar rectangles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisualizerMorphInput {
    /// Number of bars.
    pub bar_count: usize,
    /// Container width in DIPs.
    pub width: f64,
    /// Container height in DIPs.
    pub height: f64,
    /// Play-triangle morph weight.
    pub play_mix: f64,
    /// Checkmark morph weight.
    pub check_mix: f64,
    /// Overall bar-to-icon morph mix.
    pub icon_mix: f64,
}

/// Computes DPI-snapped visualizer bar rectangles and transition opacities.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `bar_count == 0`, or `VnCoreError::BufferTooSmall`
/// if `out_bar_rects_xywh` is `Some` with fewer than `bar_count * 4` elements.
pub fn visualizer_step_bars(
    input: &VisualizerStepInput<'_>,
    out_bar_rects_xywh: Option<&mut [f64]>,
) -> Result<VisualizerStepOutput, VnCoreError> {
    validate_step_bars(input, out_bar_rects_xywh.as_deref())?;
    let safe_dpi_x = if input.dpi_scale_x > 0.0 {
        input.dpi_scale_x
    } else {
        1.0
    };
    let safe_dpi_y = if input.dpi_scale_y > 0.0 {
        input.dpi_scale_y
    } else {
        1.0
    };
    let bar_width = input.width * 0.10;
    let snapped_w = ((bar_width * safe_dpi_x).round_ties_even() / safe_dpi_x).max(1.0);
    if let (Some(rects), Some(draw_h)) = (out_bar_rects_xywh, input.draw_heights) {
        write_bar_rects(
            input,
            draw_h,
            (bar_width, snapped_w, safe_dpi_x, safe_dpi_y),
            rects,
        );
    }
    let morph_t = (input.icon_mix / 0.18).clamp(0.0, 1.0);
    let morph_opacity = morph_t * morph_t * (3.0 - 2.0 * morph_t);
    Ok(VisualizerStepOutput {
        corner_radius: snapped_w * 0.5,
        frame_opacity: input.current_opacity + (1.0 - input.current_opacity) * input.icon_mix,
        morph_opacity,
        bars_opacity: 1.0 - morph_opacity,
        draw_settled: check_bars_settled(
            input.current_heights,
            input.smoothed_heights,
            input.bar_count,
        ),
    })
}

fn validate_step_bars(
    input: &VisualizerStepInput<'_>,
    out_rects: Option<&[f64]>,
) -> Result<(), VnCoreError> {
    if input.bar_count == 0 {
        return Err(VnCoreError::InvalidArg("bar_count must be positive"));
    }
    let required = input
        .bar_count
        .checked_mul(4)
        .ok_or(VnCoreError::InvalidArg("bar_count overflow"))?;
    if let Some(rects) = out_rects
        && rects.len() < required
    {
        return Err(VnCoreError::BufferTooSmall {
            required: u32::try_from(required).unwrap_or(u32::MAX),
        });
    }
    if out_rects.is_some()
        && let Some(draw_h) = input.draw_heights
        && draw_h.len() < input.bar_count
    {
        return Err(VnCoreError::InvalidArg(
            "draw_heights shorter than bar_count",
        ));
    }
    Ok(())
}

/// True when the smoothed heights have reached the same resting tolerance as the WPF renderer.
#[must_use]
pub fn check_bars_settled(
    current: Option<&[f64]>,
    smoothed: Option<&[f64]>,
    bar_count: usize,
) -> bool {
    let (Some(cur), Some(smo)) = (current, smoothed) else {
        return true;
    };
    let limit = bar_count.min(cur.len()).min(smo.len());
    (0..limit).all(|i| (smo[i] - cur[i]).abs() <= 0.0012)
}

fn write_bar_rects(
    input: &VisualizerStepInput<'_>,
    draw_h: &[f64],
    geom: (f64, f64, f64, f64),
    rects: &mut [f64],
) {
    let (bar_width, snapped_w, safe_dpi_x, safe_dpi_y) = geom;
    let spacing = (input.width * 0.05) + 0.2;
    #[allow(
        clippy::cast_precision_loss,
        reason = "Bar count is small (typically 5) and fits in f64 mantissa"
    )]
    let count_f = input.bar_count as f64;
    let start_x = (input.width - ((bar_width * count_f) + (spacing * (count_f - 1.0)))) / 2.0;
    let step_x = bar_width + spacing;
    let half_h_container = input.height / 2.0;

    for (i, &dh) in draw_h[..input.bar_count].iter().enumerate() {
        #[allow(
            clippy::cast_precision_loss,
            reason = "Bar index is small and fits in f64 mantissa"
        )]
        let x = start_x + (i as f64) * step_x;
        let half_height = dh * input.height / 2.0;
        let top = ((half_h_container - half_height) * safe_dpi_y).round_ties_even() / safe_dpi_y;
        let bottom = ((half_h_container + half_height) * safe_dpi_y).round_ties_even() / safe_dpi_y;
        let rx = (x * safe_dpi_x).round_ties_even() / safe_dpi_x;

        let base = i * 4;
        rects[base] = rx;
        rects[base + 1] = top;
        rects[base + 2] = snapped_w;
        rects[base + 3] = (bottom - top).max(0.0);
    }
}

/// Computes morphed 4-corner quad points `(x, y)` for each visualizer bar.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `bar_count == 0` or `bar_rects_xywh` is too small,
/// or `VnCoreError::BufferTooSmall` if `out_quad_points_xy.len() < bar_count * 8`.
pub fn visualizer_compute_morph_quads(
    input: &VisualizerMorphInput,
    bar_rects_xywh: &[f64],
    out_quad_points_xy: &mut [f64],
) -> Result<(), VnCoreError> {
    if input.bar_count == 0 || bar_rects_xywh.len() < input.bar_count * 4 {
        return Err(VnCoreError::InvalidArg(
            "invalid bar_count or bar_rects_xywh length",
        ));
    }
    let required = input
        .bar_count
        .checked_mul(8)
        .ok_or(VnCoreError::InvalidArg("bar_count overflow"))?;
    if out_quad_points_xy.len() < required {
        return Err(VnCoreError::BufferTooSmall {
            required: u32::try_from(required).unwrap_or(u32::MAX),
        });
    }

    let size = input.width.min(input.height);
    let transform = (
        (input.width - size) / 2.0,
        (input.height - size) / 2.0,
        size / 24.0,
    );
    for i in 0..input.bar_count {
        compute_single_bar_morph(
            input,
            &bar_rects_xywh[i * 4..i * 4 + 4],
            (i, transform.0, transform.1, transform.2),
            &mut out_quad_points_xy[i * 8..i * 8 + 8],
        );
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Default)]
struct EdgeHoriz {
    icon_x: f64,
    play_half_height: f64,
    check_y_base: f64,
}

fn compute_bar_edges(
    input: &VisualizerMorphInput,
    i: usize,
    offset_x: f64,
    scale: f64,
) -> [EdgeHoriz; 2] {
    [
        compute_single_edge(input, i, 0, (offset_x, scale)),
        compute_single_edge(input, i, 1, (offset_x, scale)),
    ]
}

fn compute_single_edge(
    input: &VisualizerMorphInput,
    i: usize,
    r: usize,
    transform: (f64, f64),
) -> EdgeHoriz {
    #[allow(
        clippy::cast_precision_loss,
        reason = "Bar count and indices fit within f64 53-bit mantissa"
    )]
    let (bar_count_d, play_idx, slice_idx, check_idx) = (
        input.bar_count as f64,
        (i + r) as f64,
        ((if i < 3 { i } else { i - 3 }) + r) as f64,
        ((if i < 2 { i } else { i - 2 }) + r) as f64,
    );
    let play_x = 7.0 + 13.0 * play_idx / bar_count_d;
    let play_half_height = 8.0 * (20.0 - play_x) / 13.0;
    let pause_x = if i < 3 { 6.0 } else { 14.0 } + 4.0 * slice_idx / if i < 3 { 3.0 } else { 2.0 };
    let mut ix = pause_x + (play_x - pause_x) * input.play_mix;
    let check_x = if i < 2 {
        3.0 + 6.0 * check_idx / 2.0
    } else {
        9.0 + 12.0 * check_idx / 3.0
    };
    let check_y_base = if i < 2 { check_x + 9.0 } else { 27.0 - check_x };
    ix += (check_x - ix) * input.check_mix;
    EdgeHoriz {
        icon_x: transform.0 + ix * transform.1,
        play_half_height,
        check_y_base,
    }
}

fn compute_single_bar_morph(
    input: &VisualizerMorphInput,
    rect: &[f64],
    bar_transform: (usize, f64, f64, f64),
    out_quad: &mut [f64],
) {
    let (i, offset_x, offset_y, scale) = bar_transform;
    let (bar_left, bar_top) = (rect[0], rect[1]);
    let (bar_right, bar_bottom) = (bar_left + rect[2], bar_top + rect[3]);
    let edges = compute_bar_edges(input, i, offset_x, scale);

    for corner in 0..4usize {
        let right = corner == 1 || corner == 2;
        let bottom = corner >= 2;
        let edge = edges[usize::from(right)];
        let play_y = 12.0
            + if bottom {
                edge.play_half_height
            } else {
                -edge.play_half_height
            };
        let pause_y = if bottom { 20.0 } else { 4.0 };
        let mut icon_y = pause_y + (play_y - pause_y) * input.play_mix;
        let check_y = edge.check_y_base + if bottom { 1.7 } else { -1.7 };
        icon_y = offset_y + (icon_y + (check_y - icon_y) * input.check_mix) * scale;

        let bar_corner_x = if right { bar_right } else { bar_left };
        let bar_corner_y = if bottom { bar_bottom } else { bar_top };
        out_quad[corner * 2] = bar_corner_x + (edge.icon_x - bar_corner_x) * input.icon_mix;
        out_quad[corner * 2 + 1] = bar_corner_y + (icon_y - bar_corner_y) * input.icon_mix;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visualizer_step_and_morph_match_baseline() {
        let cur = [0.5; 5];
        let smooth = [0.5; 5];
        let draw = [0.4, 0.8, 0.6, 0.2, 1.0];
        let mut rects = [0.0; 20];
        let step_in = VisualizerStepInput {
            current_heights: Some(&cur),
            smoothed_heights: Some(&smooth),
            draw_heights: Some(&draw),
            bar_count: 5,
            width: 24.0,
            height: 24.0,
            dpi_scale_x: 1.0,
            dpi_scale_y: 1.0,
            current_opacity: 0.5,
            icon_mix: 0.09,
        };
        let out = visualizer_step_bars(&step_in, Some(&mut rects)).unwrap();
        assert!(out.draw_settled);
        assert!((out.morph_opacity - 0.5).abs() <= 1e-6);
        assert!((out.bars_opacity - 0.5).abs() <= 1e-6);

        let mut quads = [0.0; 40];
        let morph_in = VisualizerMorphInput {
            bar_count: 5,
            width: 24.0,
            height: 24.0,
            play_mix: 1.0,
            check_mix: 0.0,
            icon_mix: 1.0,
        };
        visualizer_compute_morph_quads(&morph_in, &rects, &mut quads).unwrap();
        assert!(quads.iter().all(|v| v.is_finite()));
    }
}
