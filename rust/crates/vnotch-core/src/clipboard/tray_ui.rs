//! Tray reconcile diff, category pill drag-reorder math, and smooth scroll/overscroll stepping.

/// Output of [`eval_category_ghost`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CategoryGhostEval {
    /// Ghost left offset.
    pub ghost_left: f64,
    /// Ghost top offset.
    pub ghost_top: f64,
    /// Ghost opacity (`1.0` when valid, `0.5` otherwise).
    pub ghost_opacity: f64,
    /// Whether pointer is inside reorderable bounds.
    pub reorder_valid: bool,
}

/// Input parameters for [`eval_category_ghost`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CategoryGhostInput {
    /// Pointer X relative to scroll container.
    pub point_x: f64,
    /// Pointer Y relative to scroll container.
    pub point_y: f64,
    /// Grip X offset inside source pill.
    pub grip_x: f64,
    /// Scroll viewport width.
    pub scroll_width: f64,
    /// Scroll viewport height.
    pub scroll_height: f64,
    /// Dragged pill height.
    pub source_height: f64,
    /// Whether drag state is currently valid.
    pub state_valid: bool,
}

/// Input parameters for [`compute_category_gap_x`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CategoryGapInput {
    /// Source pill index.
    pub source_index: i32,
    /// Target `before` pill index (`< 0` means end).
    pub before_index: i32,
    /// Origin X of the `before` pill.
    pub before_origin_x: f64,
    /// Origin X of the last pill.
    pub last_origin_x: f64,
    /// Width of the last pill.
    pub last_width: f64,
    /// Right margin of the last pill.
    pub last_margin_right: f64,
    /// Dragged pill span (`width + margin`).
    pub span: f64,
}

/// Output of [`step_category_frame`] and [`step_cards_frame`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollFrameStep {
    /// Target offset clamped to `[0.0, max_width]`.
    pub clamped_target: f64,
    /// Next interpolated scroll offset.
    pub next_offset: f64,
    /// Next decayed elastic overscroll offset.
    pub next_elastic_x: f64,
    /// True when animation settled or reduced motion is enabled.
    pub stop: bool,
}

/// Computes tray reconcile change count and marks surviving existing indices in `survivor_mask`.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "Tray entry counts fit in i32"
)]
pub fn compute_reconcile_diff(
    desired_to_existing: &[i32],
    existing_survivor_mask: &mut [u8],
) -> i32 {
    let existing_count = existing_survivor_mask.len();
    existing_survivor_mask.fill(0);
    let mut surviving_count = 0i32;
    let mut added_count = 0i32;
    for &old_idx in desired_to_existing {
        if let Ok(u) = usize::try_from(old_idx)
            && u < existing_count
        {
            if existing_survivor_mask[u] == 0 {
                existing_survivor_mask[u] = 1;
                surviving_count += 1;
            }
        } else {
            added_count += 1;
        }
    }
    let removed_count = (existing_count as i32) - surviving_count;
    let mut changes = removed_count + added_count;
    let mut cursor = 0usize;
    for &old_idx in desired_to_existing {
        let Ok(u) = usize::try_from(old_idx) else {
            continue;
        };
        if u >= existing_count {
            continue;
        }
        while cursor < existing_count && existing_survivor_mask[cursor] == 0 {
            cursor += 1;
        }
        if cursor != u {
            changes += 1;
        }
        cursor += 1;
    }
    changes
}

/// Evaluates drag-ghost position and validity for category pill reordering.
#[must_use]
pub fn eval_category_ghost(input: CategoryGhostInput) -> CategoryGhostEval {
    let reorder_valid = input.state_valid
        && input.point_x >= 0.0
        && input.point_x <= input.scroll_width
        && input.point_y >= 0.0
        && input.point_y <= input.scroll_height;
    CategoryGhostEval {
        ghost_left: input.point_x - input.grip_x,
        ghost_top: ((input.scroll_height - input.source_height) / 2.0).max(0.0),
        ghost_opacity: if reorder_valid { 1.0 } else { 0.5 },
        reorder_valid,
    }
}

/// Resolves `(destination_index, changed)` for a category pill drop.
#[must_use]
pub const fn resolve_category_move(
    count: i32,
    source_index: i32,
    before_index: i32,
) -> (i32, bool) {
    if count <= 0
        || source_index < 0
        || source_index >= count
        || before_index == source_index
        || before_index >= count
    {
        return (source_index, false);
    }
    let mut destination = if before_index < 0 {
        count - 1
    } else {
        before_index
    };
    if before_index >= 0 && destination > source_index {
        destination -= 1;
    }
    (destination, source_index != destination)
}

/// Computes horizontal preview shift for a category pill during drag reorder.
#[must_use]
pub const fn compute_category_preview_shift(
    item_index: i32,
    source_index: i32,
    destination_index: i32,
    span: f64,
) -> f64 {
    if source_index < destination_index
        && item_index > source_index
        && item_index <= destination_index
    {
        -span
    } else if source_index > destination_index
        && item_index >= destination_index
        && item_index < source_index
    {
        span
    } else {
        0.0
    }
}

/// Computes insertion gap X coordinate during category pill drag reorder.
#[must_use]
pub fn compute_category_gap_x(input: CategoryGapInput) -> f64 {
    if input.before_index >= 0 {
        let shift = if input.before_index > input.source_index {
            input.span
        } else {
            0.0
        };
        input.before_origin_x - shift
    } else {
        input.last_origin_x + input.last_width + input.last_margin_right - input.span
    }
}

/// Input parameters for [`step_category_frame`] and [`step_cards_frame`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollStepInput {
    /// Target scroll offset.
    pub scroll_target: f64,
    /// Total scrollable width.
    pub scrollable_width: f64,
    /// Current scroll offset.
    pub current_offset: f64,
    /// Current elastic overscroll displacement (category bar only).
    pub current_elastic_x: f64,
    /// Frame delta time in seconds.
    pub seconds: f64,
    /// Whether reduced motion is enabled.
    pub reduce_motion: bool,
}

/// Computes category bar auto-scroll speed during pill drag-drop.
#[must_use]
pub fn category_drop_speed(x: f64, width: f64) -> f64 {
    if !width.is_finite() || !x.is_finite() || width <= 0.0 || x < 0.0 || x > width {
        return 0.0;
    }
    let edge = 40.0_f64.min(width / 2.0);
    if x < edge {
        -12.0 * (1.0 - x / edge)
    } else if x > width - edge {
        12.0 * (1.0 - (width - x) / edge)
    } else {
        0.0
    }
}

/// Computes bounded `tanh` elastic overscroll displacement (`<= 20 DIPs`).
#[must_use]
pub fn category_overscroll(excess: f64, reduce_motion: bool) -> f64 {
    if reduce_motion {
        0.0
    } else {
        -20.0 * (excess / 120.0).tanh()
    }
}

/// Steps category bar smooth scroll + elastic relaxation for one frame.
#[must_use]
pub fn step_category_frame(input: ScrollStepInput) -> ScrollFrameStep {
    let max_width = if input.scrollable_width > 0.0 {
        input.scrollable_width
    } else {
        0.0
    };
    let clamped_target = input.scroll_target.clamp(0.0, max_width);
    let remaining = clamped_target - input.current_offset;
    let next_elastic_x = if input.current_elastic_x.abs() > 0.05 {
        input.current_elastic_x * (-24.0 * input.seconds).exp()
    } else {
        0.0
    };
    let stop = (remaining.abs() < 0.5 && next_elastic_x.abs() < 0.1) || input.reduce_motion;
    let next_offset = if stop {
        clamped_target
    } else {
        input.current_offset + remaining * (1.0 - (-22.0 * input.seconds).exp())
    };
    ScrollFrameStep {
        clamped_target,
        next_offset,
        next_elastic_x,
        stop,
    }
}

/// Steps clipboard cards smooth horizontal scroll for one frame.
#[must_use]
pub fn step_cards_frame(input: ScrollStepInput) -> ScrollFrameStep {
    let max_width = if input.scrollable_width > 0.0 {
        input.scrollable_width
    } else {
        0.0
    };
    let clamped_target = input.scroll_target.clamp(0.0, max_width);
    let current = input.current_offset.clamp(0.0, max_width);
    let remaining = clamped_target - current;
    let stop = remaining.abs() < 0.5 || input.reduce_motion;
    let next_offset = if stop {
        clamped_target
    } else {
        current + remaining * (1.0 - (-22.0 * input.seconds).exp())
    };
    ScrollFrameStep {
        clamped_target,
        next_offset,
        next_elastic_x: 0.0,
        stop,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconcile_and_scroll_and_reorder_math() {
        let mut mask = [0u8; 3];
        let changes = compute_reconcile_diff(&[2, 0, -1], &mut mask);
        assert!(changes > 0);
        assert_eq!(mask, [1, 0, 1]);

        assert_eq!(resolve_category_move(5, 1, 4), (3, true));
        assert_eq!(resolve_category_move(5, 1, 1), (1, false));
        assert!((category_overscroll(120.0, true)).abs() < f64::EPSILON);
        assert!(category_overscroll(120.0, false) < 0.0);
    }
}
