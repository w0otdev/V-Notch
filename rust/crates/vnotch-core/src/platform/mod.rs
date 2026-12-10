//! Pure safe M04 platform geometry, navigation tab ordering, pill arbitration, input policies, shell state machines, and classification rules.

pub mod arbiter;
pub mod geometry;
pub mod icon_cache;
pub mod input_policies;
pub mod nav_tabs;
pub mod rules;
pub mod shell_state;
pub mod timer;

pub use arbiter::{
    CompactPillAcquireResult, CompactPillArbiter, CompactPillRawOutcome, CompactPillRawState,
    CompactPillSlot,
};
pub use geometry::{
    COMPACT_NO_WIDGET_EXPANDED_WIDTH, CenteredBoundsRequest, DEFAULT_EXPANDED_WIDTH,
    DragPositionRequest, ExpandedWidthFlags, NotchGeometry, NotchGeometryRequest, NotchPosition,
    PointI32, RectI32, RoundedRegionRequest, RoundedWindowRegion, ScreenPosition,
    ScreenPositionRequest, ShellVisibilityFlags, TranslationClampRequest,
    calc_rounded_window_region, calc_scaled_pixels, calculate_centered_bounds,
    clamp_translation_placement, compute_expanded_width, compute_notch_geometry,
    compute_screen_position, compute_translation_drag_position, compute_translation_popup_limits,
    compute_translation_viewport_height, is_effectively_notch_visible,
    notch_position_ratio_from_anchor, round_to_i32_ties_even,
};
pub use icon_cache::{
    IconSlotCache, MAX_ICON_CACHE_SLOTS, NEGATIVE_ICON_TTL_MS, is_safe_msc_xml_text,
};
pub use input_policies::{
    DragReleaseInput, DragReleaseOutput, DragStepInput, DragStepOutput, GestureEndInput,
    GestureEndResult, GestureKind, GestureMoveInput, GestureMoveResult, NotificationDragState,
    ParsedHotkey, SpotlightKeyEvent, SpotlightKeyboardAction, SpotlightKeyboardConfig,
    SpotlightKeyboardState, SpotlightObservedConfig, TopEdgeZoneInput, VolumeWheelOutput,
    VolumeWheelState, decode_message_position, eval_notification_drag_release,
    evaluate_gesture_end, evaluate_gesture_move, is_alt_space_key, is_escape_key,
    is_in_top_edge_reveal_zone, is_os_reserved_hotkey, is_raw_mouse_left_button_down,
    parse_hotkey_modifiers_utf8, parse_hotkey_modifiers_utf16, should_dispatch_fallback_toggle,
    step_notification_drag, step_volume_wheel,
};
pub use nav_tabs::{
    DEFAULT_NAV_TABS, NavTabTokenSlice, SUPPORTED_NAV_TAB_KEYS, calculate_neighbor_offset,
    calculate_target_slot_hysteresis, is_unicode_whitespace_char, is_unicode_whitespace_u16,
    parse_unique_tokens, parse_unique_tokens_utf8_into, parse_unique_tokens_utf16_into,
    resolve_full_nav_tab_order,
};
pub use rules::{
    CoalescingPostDecision, CoalescingPostInput, FileIconExtensionFlags, FullscreenHidePolicy,
    FullscreenType, MscIconParseResult, ScreenRect, WindowStyleFlags,
    can_probe_local_filesystem_path, can_probe_local_filesystem_path_u16,
    classify_file_icon_extension, classify_file_icon_extension_u16, classify_fullscreen_rect,
    compute_file_icon_evict_count, evaluate_coalescing_post, greeting_uses_english_handwriting,
    greeting_uses_vietnamese, greeting_uses_vietnamese_u16, is_blocked_window_class,
    is_blocked_window_class_u16, is_high_process_priority, is_high_process_priority_u16,
    normalize_process_priority, parse_msc_icon_xml, parse_msc_icon_xml_u16,
    should_hide_for_fullscreen_type,
};
pub use shell_state::{
    DisplayOwnership, FullscreenAutoHideState, FullscreenEvalOutput, FullscreenEvalParams,
    HoverState, HoverStepOutput, IdleAutoHideState, IdleHideStepFlags, IdleHideStepOutput,
    NotchShapeState, NotchTransitionCoordinator, NotchTransitionSnapshot, NotchView,
    ShellCoordinator, TransitionDispatchOutcome, TransitionPlan, compute_zorder_burst_delays,
    should_process_foreground_event, should_throttle_topmost_assert,
};
pub use timer::{
    ProgressiveBlurCascadeInput, ProgressiveBlurStep, SmoothScrollInput, SmoothScrollOutput,
    compute_due_timestamp, compute_progressive_blur_cascade, compute_wakeup_delay_ms,
    smooth_scroll_step,
};

#[cfg(test)]
pub(super) fn miri_safe_proptest_config() -> proptest::test_runner::Config {
    #[cfg(miri)]
    {
        proptest::test_runner::Config {
            cases: 8,
            failure_persistence: None,
            ..proptest::test_runner::Config::default()
        }
    }
    #[cfg(not(miri))]
    {
        proptest::test_runner::Config::default()
    }
}
