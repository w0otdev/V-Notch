//! Frozen ABI 2.1 legacy compatibility shims for geometry, nav-tabs, policies, process, startup, and icons.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 shim signatures preserved verbatim until Gate C"
)]

use vnotch_core::platform::arbiter::compact_pill_try_acquire_raw;
use vnotch_core::platform::{
    CompactPillRawState, DragPositionRequest, DragReleaseInput, DragStepInput,
    FullscreenHidePolicy, GestureEndInput, GestureMoveInput, NavTabTokenSlice,
    NotchGeometryRequest, NotificationDragState, RoundedRegionRequest, ScreenPositionRequest,
    SpotlightKeyEvent, SpotlightKeyboardConfig, SpotlightKeyboardState, SpotlightObservedConfig,
    TopEdgeZoneInput, TranslationClampRequest, VolumeWheelState, calc_rounded_window_region,
    calculate_neighbor_offset, calculate_target_slot_hysteresis,
    can_probe_local_filesystem_path_u16, clamp_translation_placement,
    classify_file_icon_extension_u16, compute_expanded_width, compute_file_icon_evict_count,
    compute_notch_geometry, compute_screen_position, compute_translation_drag_position,
    compute_translation_popup_limits, compute_translation_viewport_height,
    compute_zorder_burst_delays, eval_notification_drag_release, evaluate_gesture_end,
    evaluate_gesture_move, greeting_uses_english_handwriting, greeting_uses_vietnamese_u16,
    is_alt_space_key, is_blocked_window_class_u16, is_effectively_notch_visible, is_escape_key,
    is_high_process_priority_u16, is_in_top_edge_reveal_zone, parse_hotkey_modifiers_utf16,
    parse_msc_icon_xml_u16, parse_unique_tokens_utf16_into, should_dispatch_fallback_toggle,
    should_process_foreground_event, should_throttle_topmost_assert, step_notification_drag,
    step_volume_wheel,
};

use crate::abi::{VnStatus, ffi_guard};
use crate::sys::m04::desktop_probe::{
    fullscreen_detect_type, fullscreen_get_window_monitor, fullscreen_is_blocked_class,
    fullscreen_should_hide, monitor_get_device_id_u16,
};
use crate::sys::m04::process_startup::{
    resolve_process_name_and_exec_u16, startup_set_enabled_u16,
};

use super::super::pods::{
    VnAppNotifyDragStateLegacy, VnFileIconExtensionFlagsLegacy, VnNavTabTokenSliceLegacy,
    VnNotchGeometryLegacy, VnRoundedWindowRegionLegacy, VnVolumeWheelStateLegacy, ensure_out_ptr,
    ensure_out_u8, read_unaligned_req, to_status, write_out, write_out_bool, write_u16_out,
    write_unaligned_out,
};

pub(super) fn read_u16_view<'a>(ptr: *const u16, len: i32) -> Result<&'a [u16], VnStatus> {
    if len < 0 {
        return Err(VnStatus::InvalidArg);
    }
    if len == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    let count = usize::try_from(len).map_err(|_| VnStatus::InvalidArg)?;
    // SAFETY: Checked non-null, 2-byte aligned, and positive `len`.
    Ok(unsafe { std::slice::from_raw_parts(ptr, count) })
}

// ---------------------------------------------------------------------------
// 1. Placement, Screen Geometry, Rounded Region, Notch & Overlay Math
// ---------------------------------------------------------------------------

/// Legacy ABI 2.1 `vn_window_screen_geometry_compute_position`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_window_screen_geometry_compute_position(
    origin_x: f64,
    origin_y: f64,
    local_x: f64,
    local_y: f64,
    dpi_scale_x: f64,
    dpi_scale_y: f64,
    out_x: *mut f64,
    out_y: *mut f64,
    out_finite: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_x)?;
        ensure_out_ptr(out_y)?;
        ensure_out_u8(out_finite)?;
        let res = compute_screen_position(ScreenPositionRequest {
            origin_x,
            origin_y,
            local_x,
            local_y,
            dpi_scale_x,
            dpi_scale_y,
        });
        write_out(out_x, res.x)?;
        write_out(out_y, res.y)?;
        write_out_bool(out_finite, res.is_finite)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_translation_clamp_placement`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_clamp_placement(
    sel_left: f64,
    sel_top: f64,
    sel_bottom: f64,
    work_left: f64,
    work_top: f64,
    work_right: f64,
    work_bottom: f64,
    width: f64,
    height: f64,
    out_x: *mut f64,
    out_y: *mut f64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_x)?;
        ensure_out_ptr(out_y)?;
        let (x, y) = clamp_translation_placement(TranslationClampRequest {
            sel_left,
            sel_top,
            sel_bottom,
            work_left,
            work_top,
            work_right,
            work_bottom,
            width,
            height,
        });
        write_out(out_x, x)?;
        write_out(out_y, y)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_window_calc_rounded_region`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_window_calc_rounded_region(
    width_dip: f64,
    height_dip: f64,
    margin_dip: f64,
    corner_radius_dip: f64,
    dpi_scale: f64,
    out_region: *mut VnRoundedWindowRegionLegacy,
) -> i32 {
    ffi_guard(|| {
        if out_region.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let r = calc_rounded_window_region(RoundedRegionRequest {
            width_dip,
            height_dip,
            margin_dip,
            corner_radius_dip,
            dpi_scale,
        });
        write_unaligned_out(
            out_region,
            VnRoundedWindowRegionLegacy {
                left: r.left,
                top: r.top,
                right: r.right,
                bottom: r.bottom,
                corner_diameter: r.corner_diameter,
            },
        )?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_translation_compute_popup_limits`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_compute_popup_limits(
    work_height: f64,
    dpi_scale_y: f64,
    out_max_height: *mut f64,
    out_panel_max_height: *mut f64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_max_height)?;
        ensure_out_ptr(out_panel_max_height)?;
        let (max_h, panel_max_h) =
            compute_translation_popup_limits(work_height, dpi_scale_y).map_err(to_status)?;
        write_out(out_max_height, max_h)?;
        write_out(out_panel_max_height, panel_max_h)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_translation_compute_viewport_height`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_compute_viewport_height(
    panel_max_height: f64,
    chrome_height: f64,
    current_max_height: f64,
    out_height: *mut f64,
    out_changed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_height)?;
        ensure_out_u8(out_changed)?;
        let (h, changed) = compute_translation_viewport_height(
            panel_max_height,
            chrome_height,
            current_max_height,
        )
        .map_err(to_status)?;
        write_out(out_height, h)?;
        write_out_bool(out_changed, changed)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_translation_compute_drag_position`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_compute_drag_position(
    origin_x: f64,
    origin_y: f64,
    start_x: f64,
    start_y: f64,
    screen_x: f64,
    screen_y: f64,
    out_x: *mut i32,
    out_y: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_x)?;
        ensure_out_ptr(out_y)?;
        let (x, y) = compute_translation_drag_position(DragPositionRequest {
            origin_x,
            origin_y,
            start_x,
            start_y,
            screen_x,
            screen_y,
        })
        .map_err(to_status)?;
        write_out(out_x, x)?;
        write_out(out_y, y)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_notch_manager_compute_geometry`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_notch_manager_compute_geometry(
    screen_left: i32,
    screen_top: i32,
    screen_width: i32,
    settings_width: f64,
    settings_height: f64,
    scale: f64,
    margin: f64,
    out_geom: *mut VnNotchGeometryLegacy,
) -> i32 {
    ffi_guard(|| {
        if out_geom.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let g = compute_notch_geometry(NotchGeometryRequest {
            screen_left,
            screen_top,
            screen_width,
            settings_width,
            settings_height,
            scale,
            margin,
        });
        write_unaligned_out(
            out_geom,
            VnNotchGeometryLegacy {
                notch_left: g.notch_left,
                notch_top: g.notch_top,
                notch_width: g.notch_width,
                notch_height: g.notch_height,
                safe_left: g.safe_left,
                safe_top: g.safe_top,
                safe_width: g.safe_width,
                safe_height: g.safe_height,
            },
        )?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_notchshell_is_effectively_visible`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_notchshell_is_effectively_visible(
    is_notch_visible: u8,
    is_hidden_by_fullscreen: u8,
    is_hidden_by_idle: u8,
    out_visible: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let vis = is_effectively_notch_visible(vnotch_core::platform::ShellVisibilityFlags {
            is_notch_visible: is_notch_visible != 0,
            is_hidden_by_fullscreen: is_hidden_by_fullscreen != 0,
            is_hidden_by_idle: is_hidden_by_idle != 0,
        });
        write_out_bool(out_visible, vis)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_notchshell_compute_expanded_width`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_notchshell_compute_expanded_width(
    is_no_widget_mode: u8,
    is_lyrics_active: u8,
    is_music_expanded: u8,
    out_width: *mut f64,
) -> i32 {
    ffi_guard(|| {
        let w = compute_expanded_width(vnotch_core::platform::ExpandedWidthFlags {
            is_no_widget_mode: is_no_widget_mode != 0,
            is_lyrics_active: is_lyrics_active != 0,
            is_music_expanded: is_music_expanded != 0,
        });
        write_out(out_width, w)?;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// 2. Nav Tabs, Monitor, Z-Order & Fullscreen
// ---------------------------------------------------------------------------

/// Legacy ABI 2.1 `vn_nav_tabs_calculate_target_slot_hysteresis`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_nav_tabs_calculate_target_slot_hysteresis(
    current_target: i32,
    visual_pos: f64,
    pitch: f64,
    total_slots: i32,
    out_slot: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let slot = calculate_target_slot_hysteresis(current_target, visual_pos, pitch, total_slots)
            .map_err(to_status)?;
        write_out(out_slot, slot)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_nav_tabs_calculate_neighbor_offset`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_nav_tabs_calculate_neighbor_offset(
    index: i32,
    initial_slot: i32,
    target_slot: i32,
    pitch: f64,
    out_offset: *mut f64,
) -> i32 {
    ffi_guard(|| {
        let offset = calculate_neighbor_offset(index, initial_slot, target_slot, pitch)
            .map_err(to_status)?;
        write_out(out_offset, offset)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_nav_tabs_parse_unique_tokens`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_nav_tabs_parse_unique_tokens(
    raw_ptr: *const u16,
    raw_len: i32,
    out_slices: *mut VnNavTabTokenSliceLegacy,
    slice_cap: i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let units = read_u16_view(raw_ptr, raw_len)?;
        if out_written.is_null() || !out_written.is_aligned() || slice_cap < 0 {
            return Err(VnStatus::InvalidArg);
        }
        if slice_cap > 0 && out_slices.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let cap = usize::try_from(slice_cap).map_err(|_| VnStatus::InvalidArg)?;
        let mut stack = [NavTabTokenSlice::default(); 64];
        let mut heap = Vec::new();
        let scratch: &mut [NavTabTokenSlice] = if cap <= stack.len() {
            &mut stack[..cap]
        } else {
            let max_possible = units.len().div_ceil(2).saturating_add(1);
            heap.resize(cap.min(max_possible), NavTabTokenSlice::default());
            &mut heap
        };
        let written = parse_unique_tokens_utf16_into(units, scratch).map_err(to_status)?;
        for (idx, &src) in scratch[..written].iter().enumerate() {
            let pod = VnNavTabTokenSliceLegacy {
                offset: i32::try_from(src.offset).unwrap_or(0),
                length: i32::try_from(src.length).unwrap_or(0),
            };
            // SAFETY: `out_slices` has capacity `slice_cap >= written` checked above.
            write_unaligned_out(unsafe { out_slices.add(idx) }, pod)?;
        }
        write_out(out_written, i32::try_from(written).unwrap_or(i32::MAX))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_monitor_get_device_id`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_monitor_get_device_id(
    dev_name_ptr: *const u16,
    dev_name_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_len)?;
        let units = read_u16_view(dev_name_ptr, dev_name_len)?;
        let id_u16 = monitor_get_device_id_u16(units);
        write_u16_out(out_buf, out_cap, out_len, &id_u16)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_zorder_manager_should_throttle_assert`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_zorder_manager_should_throttle_assert(
    force: u8,
    now_tick: i64,
    last_tick: i64,
    throttle_ms: i64,
    out_throttle: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_out_bool(
            out_throttle,
            should_throttle_topmost_assert(force != 0, now_tick, last_tick, throttle_ms),
        )?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_zorder_manager_compute_burst_delays`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_zorder_manager_compute_burst_delays(
    duration_ms: i64,
    aggressive: u8,
    out_first_delay_ms: *mut i64,
    out_remaining_ms: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_first_delay_ms)?;
        ensure_out_ptr(out_remaining_ms)?;
        if duration_ms < 0 {
            return Err(VnStatus::InvalidArg);
        }
        let (first, remaining) = compute_zorder_burst_delays(duration_ms, aggressive != 0);
        write_out(out_first_delay_ms, first)?;
        write_out(out_remaining_ms, remaining)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_zorder_manager_should_process_foreground`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_zorder_manager_should_process_foreground(
    event_type: u32,
    hwnd: i64,
    self_hwnd: i64,
    out_process: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_out_bool(
            out_process,
            should_process_foreground_event(event_type, hwnd, self_hwnd),
        )?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_fullscreen_detect_type`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_fullscreen_detect_type(
    hwnd: isize,
    notch_hwnd: isize,
    notch_monitor: isize,
    out_type: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_type)?;
        let ftype = fullscreen_detect_type(hwnd, notch_hwnd, notch_monitor);
        write_out(out_type, ftype as i32)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_fullscreen_get_window_monitor`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_fullscreen_get_window_monitor(
    hwnd: isize,
    out_monitor: *mut isize,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_monitor)?;
        write_out(out_monitor, fullscreen_get_window_monitor(hwnd))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_fullscreen_is_blocked_class`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_fullscreen_is_blocked_class(hwnd: isize, out_blocked: *mut u8) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_blocked)?;
        write_out_bool(out_blocked, fullscreen_is_blocked_class(hwnd))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_fullscreen_is_blocked_class_name`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_fullscreen_is_blocked_class_name(
    name_ptr: *const u16,
    name_len: i32,
    out_blocked: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_blocked)?;
        let name = read_u16_view(name_ptr, name_len)?;
        write_out_bool(out_blocked, is_blocked_window_class_u16(name))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_fullscreen_should_hide_for_hwnd`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_fullscreen_should_hide_for_hwnd(
    hwnd: isize,
    notch_hwnd: isize,
    hide_on_exclusive: u8,
    hide_on_windowed: u8,
    out_should_hide: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_should_hide)?;
        let hide = fullscreen_should_hide(
            hwnd,
            notch_hwnd,
            FullscreenHidePolicy {
                hide_on_exclusive: hide_on_exclusive != 0,
                hide_on_windowed: hide_on_windowed != 0,
            },
        );
        write_out_bool(out_should_hide, hide)?;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// 3. Compact Pill, Gesture, Drag, Volume Wheel, Spotlight & Hotkey
// ---------------------------------------------------------------------------

/// Legacy ABI 2.1 `vn_compact_pill_try_acquire`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_compact_pill_try_acquire(
    requested_slot: i32,
    io_active_slot: *mut i32,
    io_active_token: *mut i32,
    io_next_token: *mut i32,
    io_revision: *mut i64,
    out_won: *mut u8,
    out_preempted: *mut i32,
    out_token: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_won)?;
        ensure_out_ptr(out_preempted)?;
        ensure_out_ptr(out_token)?;
        if io_active_slot.is_null()
            || !io_active_slot.is_aligned()
            || io_active_token.is_null()
            || !io_active_token.is_aligned()
            || io_next_token.is_null()
            || !io_next_token.is_aligned()
            || io_revision.is_null()
            || !io_revision.is_aligned()
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validated non-null and aligned for all 4 mutable state pointers above.
        let mut raw = unsafe {
            CompactPillRawState {
                active_slot: *io_active_slot,
                active_token: *io_active_token,
                next_token: *io_next_token,
                revision: *io_revision,
            }
        };
        let outcome = compact_pill_try_acquire_raw(requested_slot, &mut raw);
        write_out(io_active_slot, raw.active_slot)?;
        write_out(io_active_token, raw.active_token)?;
        write_out(io_next_token, raw.next_token)?;
        write_out(io_revision, raw.revision)?;
        write_out_bool(out_won, outcome.won)?;
        write_out(out_preempted, outcome.preempted)?;
        write_out(out_token, outcome.token)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_gesture_evaluate_move`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_gesture_evaluate_move(
    start_x: f64,
    start_y: f64,
    current_x: f64,
    current_y: f64,
    elapsed_ms: f64,
    out_delta_x: *mut f64,
    out_delta_y: *mut f64,
    out_gesture_kind: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_delta_x)?;
        ensure_out_ptr(out_delta_y)?;
        ensure_out_ptr(out_gesture_kind)?;
        let res = evaluate_gesture_move(GestureMoveInput {
            start_x,
            start_y,
            current_x,
            current_y,
            elapsed_ms,
        });
        write_out(out_delta_x, res.dx)?;
        write_out(out_delta_y, res.dy)?;
        write_out(out_gesture_kind, res.kind as i32)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_gesture_evaluate_end`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_gesture_evaluate_end(
    start_x: f64,
    start_y: f64,
    end_x: f64,
    end_y: f64,
    elapsed_tap_ms: f64,
    out_is_tap: *mut u8,
    out_is_double_tap: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_is_tap)?;
        ensure_out_u8(out_is_double_tap)?;
        let res = evaluate_gesture_end(GestureEndInput {
            start_x,
            start_y,
            end_x,
            end_y,
            elapsed_tap_ms,
        });
        write_out_bool(out_is_tap, res.is_tap)?;
        write_out_bool(out_is_double_tap, res.is_double_tap)?;
        Ok(())
    })
}

fn run_legacy_drag_step(
    legacy: &mut VnAppNotifyDragStateLegacy,
    input: DragStepInput,
) -> vnotch_core::platform::DragStepOutput {
    let mut st = NotificationDragState {
        last_x: legacy.last_x,
        last_y: legacy.last_y,
        last_timestamp: legacy.last_timestamp,
        velocity: legacy.velocity,
        is_dragging: legacy.is_dragging != 0,
    };
    let step = step_notification_drag(&mut st, input);
    *legacy = VnAppNotifyDragStateLegacy {
        last_x: st.last_x,
        last_y: st.last_y,
        last_timestamp: st.last_timestamp,
        velocity: st.velocity,
        is_dragging: u8::from(st.is_dragging),
        reserved: [0; 3],
    };
    step
}

/// Legacy ABI 2.1 `vn_appnotify_step_drag_interaction`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_appnotify_step_drag_interaction(
    io_state: *mut VnAppNotifyDragStateLegacy,
    point_x: f64,
    point_y: f64,
    origin_x: f64,
    origin_y: f64,
    timestamp: i64,
    out_translate_x: *mut f64,
    out_translate_y: *mut f64,
    out_opacity: *mut f64,
    out_moved: *mut u8,
    out_started_dragging: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_translate_x)?;
        ensure_out_ptr(out_translate_y)?;
        ensure_out_ptr(out_opacity)?;
        ensure_out_u8(out_moved)?;
        ensure_out_u8(out_started_dragging)?;
        let mut legacy = read_unaligned_req(io_state)?;
        let step = run_legacy_drag_step(
            &mut legacy,
            DragStepInput {
                point_x,
                point_y,
                origin_x,
                origin_y,
                timestamp,
            },
        );
        write_unaligned_out(io_state, legacy)?;
        write_out(out_translate_x, step.translate_x)?;
        write_out(out_translate_y, step.translate_y)?;
        write_out(out_opacity, step.opacity)?;
        write_out_bool(out_moved, step.moved)?;
        write_out_bool(out_started_dragging, step.started_dragging)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_appnotify_eval_drag_release`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_appnotify_eval_drag_release(
    point_x: f64,
    origin_x: f64,
    last_timestamp: i64,
    timestamp: i64,
    velocity: f64,
    is_dragging: u8,
    out_dismiss: *mut u8,
    out_dismiss_direction: *mut i32,
    out_is_click: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_dismiss)?;
        ensure_out_ptr(out_dismiss_direction)?;
        ensure_out_u8(out_is_click)?;
        let res = eval_notification_drag_release(DragReleaseInput {
            point_x,
            origin_x,
            last_timestamp,
            timestamp,
            velocity,
            is_dragging: is_dragging != 0,
        });
        write_out_bool(out_dismiss, res.dismiss)?;
        write_out(out_dismiss_direction, res.dismiss_direction)?;
        write_out_bool(out_is_click, res.is_click)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_mainwindow_step_volume_wheel`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_mainwindow_step_volume_wheel(
    io_state: *mut VnVolumeWheelStateLegacy,
    raw_delta: i32,
    now_utc_ticks: i64,
    is_indicator_active: u8,
    out_volume_delta: *mut i32,
    out_accepted: *mut u8,
    out_suppressed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_volume_delta)?;
        ensure_out_u8(out_accepted)?;
        ensure_out_u8(out_suppressed)?;
        let legacy = read_unaligned_req(io_state)?;
        let mut st = VolumeWheelState {
            accumulator: legacy.accumulator,
            last_wheel_utc_ticks: legacy.last_wheel_utc_ticks,
            suppress_until_utc_ticks: legacy.suppress_until_utc_ticks,
            is_wheel_active: legacy.is_wheel_active != 0,
        };
        let step = step_volume_wheel(&mut st, raw_delta, now_utc_ticks, is_indicator_active != 0);
        write_unaligned_out(
            io_state,
            VnVolumeWheelStateLegacy {
                accumulator: st.accumulator,
                last_wheel_utc_ticks: st.last_wheel_utc_ticks,
                suppress_until_utc_ticks: st.suppress_until_utc_ticks,
                is_wheel_active: u8::from(st.is_wheel_active),
                reserved: [0; 3],
            },
        )?;
        write_out(out_volume_delta, step.volume_delta)?;
        write_out_bool(out_accepted, step.accepted)?;
        write_out_bool(out_suppressed, step.suppressed)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_spotlight_is_alt_space_key`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_is_alt_space_key(
    vk_code: u32,
    flags: u32,
    out_match: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_out_bool(out_match, is_alt_space_key(vk_code, flags))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_spotlight_is_escape_key`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_is_escape_key(vk_code: u32, out_match: *mut u8) -> i32 {
    ffi_guard(|| {
        write_out_bool(out_match, is_escape_key(vk_code))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_spotlight_should_dispatch_fallback_toggle`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_should_dispatch_fallback_toggle(
    space_already_down: u8,
    last_space_time: u32,
    current_time: u32,
    out_dispatch: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_out_bool(
            out_dispatch,
            should_dispatch_fallback_toggle(space_already_down != 0, last_space_time, current_time),
        )?;
        Ok(())
    })
}

struct SpotlightIoPtrs {
    has_observed: *mut u8,
    obs_enabled: *mut u8,
    obs_fallback: *mut u8,
    obs_escape_session: *mut i32,
    space_down: *mut u8,
    escape_down: *mut u8,
    last_space_time: *mut u32,
}

fn read_spotlight_io(ptrs: &SpotlightIoPtrs) -> Result<SpotlightKeyboardState, VnStatus> {
    if ptrs.has_observed.is_null()
        || ptrs.obs_enabled.is_null()
        || ptrs.obs_fallback.is_null()
        || ptrs.obs_escape_session.is_null()
        || !ptrs.obs_escape_session.is_aligned()
        || ptrs.space_down.is_null()
        || ptrs.escape_down.is_null()
        || ptrs.last_space_time.is_null()
        || !ptrs.last_space_time.is_aligned()
    {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Caller pointers are validated non-null and aligned above.
    unsafe {
        Ok(SpotlightKeyboardState {
            observed: (*ptrs.has_observed != 0).then_some(SpotlightObservedConfig {
                enabled: *ptrs.obs_enabled != 0,
                fallback: *ptrs.obs_fallback != 0,
                escape_session: *ptrs.obs_escape_session,
            }),
            space_down: *ptrs.space_down != 0,
            escape_down: *ptrs.escape_down != 0,
            last_space_time: *ptrs.last_space_time,
        })
    }
}

fn write_spotlight_io(ptrs: &SpotlightIoPtrs, st: &SpotlightKeyboardState) -> Result<(), VnStatus> {
    let obs = st.observed.unwrap_or_default();
    write_out_bool(ptrs.has_observed, st.observed.is_some())?;
    write_out_bool(ptrs.obs_enabled, obs.enabled)?;
    write_out_bool(ptrs.obs_fallback, obs.fallback)?;
    write_out(ptrs.obs_escape_session, obs.escape_session)?;
    write_out_bool(ptrs.space_down, st.space_down)?;
    write_out_bool(ptrs.escape_down, st.escape_down)?;
    write_out(ptrs.last_space_time, st.last_space_time)
}

/// Legacy ABI 2.1 `vn_spotlight_kbd_process`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_kbd_process(
    enabled: u8,
    fallback: u8,
    open: u8,
    escape_session: i32,
    io_has_observed: *mut u8,
    io_obs_enabled: *mut u8,
    io_obs_fallback: *mut u8,
    io_obs_escape_session: *mut i32,
    io_space_down: *mut u8,
    io_escape_down: *mut u8,
    io_last_space_time: *mut u32,
    vk_code: u32,
    flags: u32,
    time: u32,
    message: i32,
    out_action: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_action)?;
        let ptrs = SpotlightIoPtrs {
            has_observed: io_has_observed,
            obs_enabled: io_obs_enabled,
            obs_fallback: io_obs_fallback,
            obs_escape_session: io_obs_escape_session,
            space_down: io_space_down,
            escape_down: io_escape_down,
            last_space_time: io_last_space_time,
        };
        let mut st = read_spotlight_io(&ptrs)?;
        let act = st.process(
            SpotlightKeyboardConfig {
                enabled: enabled != 0,
                fallback: fallback != 0,
                open: open != 0,
                escape_session,
            },
            SpotlightKeyEvent {
                vk_code,
                flags,
                time,
                message,
            },
        );
        write_spotlight_io(&ptrs, &st)?;
        write_out(out_action, act as i32)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_hotkey_parse_modifiers`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_hotkey_parse_modifiers(
    text: *const u16,
    text_len: i32,
    out_modifiers: *mut u32,
    out_key_start: *mut i32,
    out_key_len: *mut i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_modifiers)?;
        ensure_out_ptr(out_key_start)?;
        ensure_out_ptr(out_key_len)?;
        ensure_out_u8(out_valid)?;
        let units = read_u16_view(text, text_len)?;
        let parsed = parse_hotkey_modifiers_utf16(units);
        write_out(out_modifiers, parsed.modifiers)?;
        write_out(out_key_start, i32::try_from(parsed.key_start).unwrap_or(0))?;
        write_out(out_key_len, i32::try_from(parsed.key_len).unwrap_or(0))?;
        write_out_bool(out_valid, parsed.valid)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_hover_is_in_top_edge_reveal_zone`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_hover_is_in_top_edge_reveal_zone(
    notch_left: f64,
    notch_top: f64,
    notch_width: f64,
    notch_height: f64,
    hover_zone_margin: i32,
    px: f64,
    py: f64,
    out_in_zone: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let inside = is_in_top_edge_reveal_zone(TopEdgeZoneInput {
            notch_left,
            notch_top,
            notch_width,
            notch_height,
            hover_zone_margin,
            px,
            py,
        });
        write_out_bool(out_in_zone, inside)?;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// 4. Process, Startup, Greeting & File Icon Rules
// ---------------------------------------------------------------------------

/// Legacy ABI 2.1 `vn_process_resolver_get_name_and_exec`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_process_resolver_get_name_and_exec(
    process_id: u32,
    name_buf: *mut u16,
    name_cap: i32,
    out_name_len: *mut i32,
    exec_buf: *mut u16,
    exec_cap: i32,
    out_exec_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_name_len.is_null()
            || !out_name_len.is_aligned()
            || out_exec_len.is_null()
            || !out_exec_len.is_aligned()
            || name_cap < 0
            || exec_cap < 0
        {
            return Err(VnStatus::InvalidArg);
        }
        let Some((name, exec)) = resolve_process_name_and_exec_u16(process_id) else {
            write_out(out_name_len, 0)?;
            write_out(out_exec_len, 0)?;
            return Ok(());
        };
        let r1 = write_u16_out(name_buf, name_cap, out_name_len, &name);
        let r2 = write_u16_out(exec_buf, exec_cap, out_exec_len, &exec);
        r1?;
        r2?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_process_priority_is_high` (also called by M03).
#[unsafe(no_mangle)]
pub extern "system" fn vn_process_priority_is_high(
    priority: *const u16,
    priority_len: i32,
    out_is_high: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let units = read_u16_view(priority, priority_len)?;
        write_out_bool(out_is_high, is_high_process_priority_u16(units))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_startup_set_enabled`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_startup_set_enabled(
    enable: u8,
    exe_path: *const u16,
    exe_path_len: i32,
    out_win32_error: *mut i32,
) -> i32 {
    ffi_guard(|| {
        const ERROR_INVALID_PARAMETER: i32 = 87;
        ensure_out_ptr(out_win32_error)?;
        write_out(out_win32_error, ERROR_INVALID_PARAMETER)?;
        if enable > 1 {
            return Err(VnStatus::InvalidArg);
        }
        let units = read_u16_view(exe_path, exe_path_len)?;
        if enable == 1 {
            let is_blank = units.is_empty()
                || units
                    .iter()
                    .all(|&c| char::from_u32(u32::from(c)).is_some_and(char::is_whitespace));
            if is_blank || units.contains(&u16::from(b'"')) || units.contains(&0) {
                return Err(VnStatus::InvalidArg);
            }
        }
        match startup_set_enabled_u16(enable != 0, units) {
            Ok(()) => {
                write_out(out_win32_error, 0)?;
                Ok(())
            }
            Err(win32) => {
                write_out(out_win32_error, win32)?;
                Err(VnStatus::Fail)
            }
        }
    })
}

/// Legacy ABI 2.1 `vn_startup_greeting_uses_vietnamese`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_startup_greeting_uses_vietnamese(
    lang_ptr: *const u16,
    lang_len: i32,
    out_result: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_result)?;
        let units = read_u16_view(lang_ptr, lang_len)?;
        write_out_bool(out_result, greeting_uses_vietnamese_u16(units))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_startup_greeting_uses_english_handwriting`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_startup_greeting_uses_english_handwriting(
    lang_ptr: *const u16,
    lang_len: i32,
    out_result: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_result)?;
        let units = read_u16_view(lang_ptr, lang_len)?;
        let utf8 = String::from_utf16_lossy(units);
        write_out_bool(out_result, greeting_uses_english_handwriting(&utf8))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_file_icon_can_probe_local_path`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_file_icon_can_probe_local_path(
    path: *const u16,
    len: i32,
    out_can_probe: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_can_probe)?;
        let units = read_u16_view(path, len)?;
        write_out_bool(out_can_probe, can_probe_local_filesystem_path_u16(units))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_file_icon_provider_classify_extension`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_file_icon_provider_classify_extension(
    ext: *const u16,
    ext_len: i32,
    out_flags: *mut VnFileIconExtensionFlagsLegacy,
) -> i32 {
    ffi_guard(|| {
        if out_flags.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let units = read_u16_view(ext, ext_len)?;
        let f = classify_file_icon_extension_u16(units);
        write_unaligned_out(
            out_flags,
            VnFileIconExtensionFlagsLegacy {
                is_image: u8::from(f.is_image()),
                is_video: u8::from(f.is_video()),
                is_svg: u8::from(f.is_svg()),
                is_exe_or_lnk: u8::from(f.is_exe_or_lnk()),
                is_msc: u8::from(f.is_msc()),
                is_lnk: u8::from(f.is_lnk()),
            },
        )?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_file_icon_provider_parse_msc_icon_xml`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_file_icon_provider_parse_msc_icon_xml(
    xml: *const u16,
    xml_len: i32,
    out_index: *mut i32,
    out_file_start: *mut i32,
    out_file_len: *mut i32,
    out_matched: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_index)?;
        ensure_out_ptr(out_file_start)?;
        ensure_out_ptr(out_file_len)?;
        ensure_out_u8(out_matched)?;
        let units = read_u16_view(xml, xml_len)?;
        let parsed = parse_msc_icon_xml_u16(units);
        write_out(out_index, parsed.index)?;
        write_out(
            out_file_start,
            i32::try_from(parsed.file_start).unwrap_or(0),
        )?;
        write_out(out_file_len, i32::try_from(parsed.file_len).unwrap_or(0))?;
        write_out_bool(out_matched, parsed.matched)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_file_icon_provider_compute_evict_count`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_file_icon_provider_compute_evict_count(
    current_count: i32,
    max_cache_size: i32,
    out_remove_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let remove = compute_file_icon_evict_count(current_count, max_cache_size);
        write_out(out_remove_count, remove)?;
        Ok(())
    })
}
