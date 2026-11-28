//! Clipboard tray multi-selection, lasso hit testing, edge auto-scroll, and index merging.

/// Action chosen by [`resolve_select_action`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum SelectionAction {
    /// No selection change.
    NoOp = 0,
    /// Include contiguous range `[start, end]`.
    IncludeRange = 1,
    /// Toggle single item.
    ToggleSingle = 2,
    /// Replace selection with single item.
    ReplaceSingle = 3,
}

/// Output of [`resolve_select_action`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectActionResult {
    /// Resolved action.
    pub action: SelectionAction,
    /// Inclusive range start (when `action == IncludeRange`).
    pub start: i32,
    /// Inclusive range end (when `action == IncludeRange`).
    pub end: i32,
}

/// Input parameters for [`resolve_select_action`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Mirrors the 4 boolean modifier/membership states of ClipboardSelectionModel"
)]
pub struct SelectActionInput {
    /// Shift key held.
    pub shift: bool,
    /// Anchor exists.
    pub has_anchor: bool,
    /// Anchor item index.
    pub anchor_index: i32,
    /// Clicked item index.
    pub item_index: i32,
    /// Control key held.
    pub control: bool,
    /// Item is already in target set.
    pub already_in_targets: bool,
}

/// Input parameters for [`compute_lasso_range`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LassoRangeInput {
    /// Total cards in tray.
    pub card_count: i32,
    /// Reference card index.
    pub ref_index: i32,
    /// Card width.
    pub container_width: f64,
    /// Card left margin.
    pub margin_left: f64,
    /// Card right margin.
    pub margin_right: f64,
    /// Row origin X.
    pub origin_x: f64,
    /// Row origin Y.
    pub origin_y: f64,
    /// Card container height.
    pub container_height: f64,
    /// Current horizontal scroll offset.
    pub scroll_offset: f64,
    /// Lasso rect left.
    pub rect_left: f64,
    /// Lasso rect top.
    pub rect_top: f64,
    /// Lasso rect right.
    pub rect_right: f64,
    /// Lasso rect bottom.
    pub rect_bottom: f64,
    /// Row top Y.
    pub row_top: f64,
    /// Row bottom Y.
    pub row_bottom: f64,
    /// Whether pointer swept enough distance.
    pub swept: bool,
}

/// Output of [`compute_lasso_range`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LassoRangeResult {
    /// First hit card index.
    pub first: i32,
    /// Last hit card index (`-1` when empty).
    pub last: i32,
    /// Whether lasso rect intersects the card row.
    pub hits_row: bool,
    /// Whether lasso rect extends vertically outside the card bounds.
    pub expand_vertical: bool,
}

/// Clamps `[first, last]` into `[0, item_count - 1]`.
#[must_use]
pub fn clamp_include_range(item_count: i32, first: i32, last: i32) -> (i32, i32) {
    (first.max(0), (item_count - 1).min(last))
}

/// Resolves click/modifier selection transition (`ClipboardSelectionModel.cpp:27-56`).
#[must_use]
pub fn resolve_select_action(input: SelectActionInput) -> SelectActionResult {
    if input.shift && input.has_anchor {
        if input.anchor_index >= 0 && input.item_index >= 0 {
            return SelectActionResult {
                action: SelectionAction::IncludeRange,
                start: input.anchor_index.min(input.item_index),
                end: input.anchor_index.max(input.item_index),
            };
        }
        return SelectActionResult {
            action: SelectionAction::NoOp,
            start: 0,
            end: -1,
        };
    }
    if input.control {
        return SelectActionResult {
            action: SelectionAction::ToggleSingle,
            start: 0,
            end: -1,
        };
    }
    if !input.already_in_targets {
        return SelectActionResult {
            action: SelectionAction::ReplaceSingle,
            start: 0,
            end: -1,
        };
    }
    SelectActionResult {
        action: SelectionAction::NoOp,
        start: 0,
        end: -1,
    }
}

/// Computes quadratic horizontal auto-scroll speed near viewport edges.
#[must_use]
pub fn compute_scroll_speed(x: f64, width: f64) -> f64 {
    if width <= 0.0 {
        return 0.0;
    }
    let edge = 48.0_f64.min(width * 0.5);
    let right_strength = if x > width - edge {
        ((x - width + edge) / edge).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let strength = if x < edge {
        -((edge - x) / edge).clamp(0.0, 1.0)
    } else {
        right_strength
    };
    720.0 * strength * strength.abs()
}

/// Computes card index range hit by a lasso selection rectangle.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Card indices are bounded by card_count within i32 range"
)]
pub fn compute_lasso_range(input: LassoRangeInput) -> LassoRangeResult {
    let pitch = input.container_width + input.margin_left + input.margin_right;
    if pitch <= 0.0 || input.card_count <= 0 {
        return LassoRangeResult {
            first: 0,
            last: -1,
            hits_row: false,
            expand_vertical: false,
        };
    }
    let first_x = input.origin_x + input.scroll_offset - f64::from(input.ref_index) * pitch;
    let first =
        (((input.rect_left - first_x - input.container_width) / pitch).ceil() as i32).max(0);
    let last = (((input.rect_right - first_x) / pitch).floor() as i32).min(input.card_count - 1);
    let hits_row =
        input.swept && input.rect_bottom >= input.row_top && input.rect_top <= input.row_bottom;
    let expand_vertical = hits_row
        && (input.rect_bottom < input.origin_y
            || input.rect_top > input.origin_y + input.container_height);
    LassoRangeResult {
        first,
        last,
        hits_row,
        expand_vertical,
    }
}

/// Deduplicates and sorts `selected_indices` within `0..card_count` using `scratch_mask`.
pub fn filter_ordered_indices(
    selected_indices: &[i32],
    card_count: usize,
    scratch_mask: &mut [u8],
    out_ordered: &mut [i32],
) -> usize {
    if selected_indices.is_empty()
        || card_count == 0
        || scratch_mask.len() < card_count
        || out_ordered.len() < card_count
    {
        return 0;
    }
    scratch_mask[..card_count].fill(0);
    for &idx in selected_indices {
        if let Ok(u) = usize::try_from(idx)
            && u < card_count
        {
            scratch_mask[u] = 1;
        }
    }
    let mut write = 0usize;
    for (idx, &flag) in scratch_mask[..card_count].iter().enumerate() {
        if flag != 0
            && let Ok(val) = i32::try_from(idx)
        {
            out_ordered[write] = val;
            write += 1;
        }
    }
    write
}

/// Preserves optimistic tray ordering and appends remaining `0..desired_count` indices.
pub fn merge_optimistic_order(
    desired_count: usize,
    optimistic_to_desired: &[i32],
    scratch_taken_mask: &mut [u8],
    out_merged: &mut [i32],
) -> usize {
    if desired_count == 0
        || scratch_taken_mask.len() < desired_count
        || out_merged.len() < desired_count
    {
        return 0;
    }
    scratch_taken_mask[..desired_count].fill(0);
    let mut write = 0usize;
    for &idx in optimistic_to_desired {
        if let Ok(u) = usize::try_from(idx)
            && u < desired_count
            && scratch_taken_mask[u] == 0
        {
            scratch_taken_mask[u] = 1;
            out_merged[write] = idx;
            write += 1;
        }
    }
    for (idx, &taken) in scratch_taken_mask[..desired_count].iter().enumerate() {
        if taken == 0
            && let Ok(val) = i32::try_from(idx)
        {
            out_merged[write] = val;
            write += 1;
        }
    }
    write
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_helpers_match_expected_outputs() {
        assert_eq!(clamp_include_range(5, -2, 10), (0, 4));
        assert_eq!(clamp_include_range(0, 0, 0), (0, -1));
        let mut mask = [0u8; 5];
        let mut out = [0i32; 5];
        let count = filter_ordered_indices(&[4, -1, 1, 4, 99, 2], 5, &mut mask, &mut out);
        assert_eq!(&out[..count], &[1, 2, 4]);
        let merged = merge_optimistic_order(5, &[3, -1, 1, 3, 9], &mut mask, &mut out);
        assert_eq!(&out[..merged], &[3, 1, 0, 2, 4]);
    }
}
