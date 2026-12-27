//! M04 C ABI 2.2 stateless geometry, input policy, monitor, desktop, process, startup, icon, and `SendInput` exports.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" FFI export validates pointer nullness, lengths, and alignment inside ffi_guard"
)]

use vnotch_core::VnCoreError;
use vnotch_core::foundation::text_policy::{
    build_font_spec, resolve_rendering_policy, snap_bundled_weight,
};
use vnotch_core::platform::{
    CenteredBoundsRequest, CoalescingPostInput, DragPositionRequest, DragReleaseInput,
    DragStepInput, ExpandedWidthFlags, FullscreenHidePolicy, GestureEndInput, GestureMoveInput,
    NavTabTokenSlice, NotchGeometryRequest, NotchPosition, NotificationDragState, PointI32,
    RectI32, RoundedRegionRequest, ScreenPositionRequest, ShellVisibilityFlags, TopEdgeZoneInput,
    TranslationClampRequest, VolumeWheelState, calc_rounded_window_region, calc_scaled_pixels,
    calculate_centered_bounds, calculate_neighbor_offset, calculate_target_slot_hysteresis,
    can_probe_local_filesystem_path, clamp_translation_placement, classify_file_icon_extension,
    compute_due_timestamp, compute_expanded_width, compute_file_icon_evict_count,
    compute_notch_geometry, compute_screen_position, compute_translation_drag_position,
    compute_translation_popup_limits, compute_translation_viewport_height, compute_wakeup_delay_ms,
    compute_zorder_burst_delays, eval_notification_drag_release, evaluate_coalescing_post,
    evaluate_gesture_end, evaluate_gesture_move, greeting_uses_english_handwriting,
    greeting_uses_vietnamese, is_blocked_window_class, is_effectively_notch_visible,
    is_high_process_priority, is_in_top_edge_reveal_zone, is_os_reserved_hotkey,
    notch_position_ratio_from_anchor, parse_hotkey_modifiers_utf8, parse_msc_icon_xml,
    parse_unique_tokens_utf8_into, should_process_foreground_event, should_throttle_topmost_assert,
    step_notification_drag, step_volume_wheel,
};
use vnotch_core::setup::cleanup::{
    CleanupCandidateMetrics, is_atomic_temporary, is_guid_name, is_path_relation_protected,
    should_delete_candidate,
};

use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::sys::m04::desktop_probe::{
    desktop_edge_probe_notch_obscured, desktop_edge_probe_notch_rect_obscured,
    fullscreen_detect_type, fullscreen_get_window_monitor, fullscreen_is_blocked_class,
    fullscreen_should_hide, get_desktop_layer_insert_after, invalidate_desktop_host_cache,
    is_window_directly_above_desktop, monitor_get_device_id_utf8, monitor_get_scale,
};
use crate::sys::m04::process_startup::{
    capture_process_snapshot, resolve_process_name_and_exec_utf8, startup_is_enabled,
    startup_set_enabled_u16,
};
use crate::sys::m04::shell_icons::extract_icon_or_thumbnail_bgra8;

use super::pods::{
    VnAppNotifyDragStateV2, VnCenteredBoundsOut, VnCenteredBoundsRequest,
    VnCleanupCandidateRequest, VnDragPositionRequest, VnDragReleaseOut, VnDragReleaseRequest,
    VnDragStepOut, VnDragStepRequest, VnFileIconExtensionFlagsV2, VnGestureEndRequest,
    VnGestureMoveOut, VnGestureMoveRequest, VnHotkeyParseOut, VnMscIconParseOut,
    VnNavNeighborOffsetRequest, VnNavSlotHysteresisRequest, VnNavTabTokenSliceV2,
    VnNavTokenSliceBuffer, VnNotchGeometryRequest, VnNotchGeometryV2, VnNotchPositionRequest,
    VnProcessEntry, VnProcessInfoOut, VnRoundedRegionRequest, VnRoundedWindowRegionV2,
    VnScreenPosOut, VnScreenPosRequest, VnShellIconHeader, VnShellIconRequest,
    VnTextRenderingPolicyV2, VnTopEdgeZoneRequest, VnTranslationClampRequest,
    VnTwoUtf8SlicesRequest, VnViewportHeightRequest, VnVolumeWheelStateV2, VnVolumeWheelStepOut,
    VnVolumeWheelStepRequest, VnWin32Rect, VnZOrderThrottleRequest, ensure_out_ptr, ensure_out_u8,
    read_mut, read_req, read_utf8, to_status, write_out, write_out_bool,
};

// ---------------------------------------------------------------------------
// Geometry & Window Placement
// ---------------------------------------------------------------------------

/// Computes physical screen position from DIP local coordinates and origin.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_calc_screen_geometry_v2(
    req: *const VnScreenPosRequest,
    out_pos: *mut VnScreenPosOut,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_pos)?;
        let p = read_req(req)?;
        let res = compute_screen_position(ScreenPositionRequest {
            origin_x: p.origin_x,
            origin_y: p.origin_y,
            local_x: p.local_x,
            local_y: p.local_y,
            dpi_scale_x: p.dpi_scale_x,
            dpi_scale_y: p.dpi_scale_y,
        });
        write_out(
            out_pos,
            VnScreenPosOut {
                x: res.x,
                y: res.y,
                finite: u8::from(res.is_finite),
                reserved: [0; 7],
            },
        )?;
        Ok(())
    })
}

/// Computes notch window outer and safe-content rectangles for monitor metrics.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_notch_compute_geometry_v2(
    req: *const VnNotchGeometryRequest,
    out_geom: *mut VnNotchGeometryV2,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_geom)?;
        let p = read_req(req)?;
        let g = compute_notch_geometry(NotchGeometryRequest {
            screen_left: p.screen_left,
            screen_top: p.screen_top,
            screen_width: p.screen_width,
            settings_width: p.settings_width,
            settings_height: p.settings_height,
            scale: p.scale,
            margin: p.margin,
        });
        write_out(
            out_geom,
            VnNotchGeometryV2 {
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

/// Resolves notch pixel origin inside a monitor rectangle from normalized fractions.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_notch_position_resolve(
    req: *const VnNotchPositionRequest,
    out_x: *mut i32,
    out_y: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_x)?;
        ensure_out_ptr(out_y)?;
        let p = read_req(req)?;
        let pos = NotchPosition {
            x_fraction: p.x_frac,
            y_fraction: p.y_frac,
        };
        let pt: PointI32 = pos
            .resolve(
                RectI32 {
                    left: p.scr_x,
                    top: p.scr_y,
                    width: p.scr_w,
                    height: p.scr_h,
                },
                p.notch_w,
                p.notch_h,
            )
            .map_err(to_status)?;
        write_out(out_x, pt.x)?;
        write_out(out_y, pt.y)?;
        Ok(())
    })
}

/// Computes pixel rounded-rectangle GDI region parameters from DIP bounds.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_calc_rounded_region_v2(
    req: *const VnRoundedRegionRequest,
    out_region: *mut VnRoundedWindowRegionV2,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_region)?;
        let p = read_req(req)?;
        let r = calc_rounded_window_region(RoundedRegionRequest {
            width_dip: p.width_dip,
            height_dip: p.height_dip,
            margin_dip: p.margin_dip,
            corner_radius_dip: p.corner_radius_dip,
            dpi_scale: p.dpi_scale,
        });
        write_out(
            out_region,
            VnRoundedWindowRegionV2 {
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

/// Clamps translation popup placement inside monitor work bounds.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_translation_clamp_placement_v2(
    req: *const VnTranslationClampRequest,
    out_x: *mut f64,
    out_y: *mut f64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_x)?;
        ensure_out_ptr(out_y)?;
        let p = read_req(req)?;
        let (x, y) = clamp_translation_placement(TranslationClampRequest {
            sel_left: p.sel_left,
            sel_top: p.sel_top,
            sel_bottom: p.sel_bottom,
            work_left: p.work_left,
            work_top: p.work_top,
            work_right: p.work_right,
            work_bottom: p.work_bottom,
            width: p.width,
            height: p.height,
        });
        write_out(out_x, x)?;
        write_out(out_y, y)?;
        Ok(())
    })
}

/// Computes maximum translation popup and panel heights in DIPs.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_translation_compute_popup_limits_v2(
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

/// Computes translation viewport height and change flag.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_translation_compute_viewport_height_v2(
    req: *const VnViewportHeightRequest,
    out_height: *mut f64,
    out_changed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_height)?;
        ensure_out_u8(out_changed)?;
        let p = read_req(req)?;
        let (h, changed) = compute_translation_viewport_height(
            p.panel_max_height,
            p.chrome_height,
            p.current_max_height,
        )
        .map_err(to_status)?;
        write_out(out_height, h)?;
        write_out_bool(out_changed, changed)?;
        Ok(())
    })
}

/// Computes updated translation drag position in screen pixels.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_translation_compute_drag_position_v2(
    req: *const VnDragPositionRequest,
    out_x: *mut i32,
    out_y: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_x)?;
        ensure_out_ptr(out_y)?;
        let p = read_req(req)?;
        let (x, y) = compute_translation_drag_position(DragPositionRequest {
            origin_x: p.origin_x,
            origin_y: p.origin_y,
            start_x: p.start_x,
            start_y: p.start_y,
            screen_x: p.screen_x,
            screen_y: p.screen_y,
        })
        .map_err(to_status)?;
        write_out(out_x, x)?;
        write_out(out_y, y)?;
        Ok(())
    })
}

/// Pure centered bounds helper used internally or via C# overlay callers.
#[must_use]
pub fn calc_centered_bounds_helper(req: CenteredBoundsRequest) -> (i32, i32, i32) {
    calculate_centered_bounds(req)
}

/// Computes horizontally centered `(x, width, height)` pixel bounds for an overlay window.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_calc_centered_bounds_v2(
    req: *const VnCenteredBoundsRequest,
    out_bounds: *mut VnCenteredBoundsOut,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_bounds)?;
        let p = read_req(req)?;
        let (x, width, height) = calc_centered_bounds_helper(CenteredBoundsRequest {
            screen_left: p.screen_left,
            screen_width: p.screen_width,
            width_dip: p.width_dip,
            height_dip: p.height_dip,
            dpi_scale: p.dpi_scale,
        });
        write_out(out_bounds, VnCenteredBoundsOut { x, width, height })?;
        Ok(())
    })
}

/// Computes expanded notch width in DIPs (`flags: bit0=no_widget, bit1=lyrics, bit2=music_expanded`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_compute_expanded_width_v2(flags: u32, out_width: *mut f64) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_width)?;
        let width = compute_expanded_width(ExpandedWidthFlags {
            is_no_widget_mode: (flags & 1) != 0,
            is_lyrics_active: (flags & 2) != 0,
            is_music_expanded: (flags & 4) != 0,
        });
        write_out(out_width, width)?;
        Ok(())
    })
}

/// Computes effective notch visibility (`flags: bit0=visible, bit1=fullscreen_hidden, bit2=idle_hidden`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_is_effectively_visible_v2(flags: u32, out_visible: *mut u8) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_visible)?;
        let visible = is_effectively_notch_visible(ShellVisibilityFlags {
            is_notch_visible: (flags & 1) != 0,
            is_hidden_by_fullscreen: (flags & 2) != 0,
            is_hidden_by_idle: (flags & 4) != 0,
        });
        write_out_bool(out_visible, visible)?;
        Ok(())
    })
}

/// Scales DIPs into physical pixels using round-half-to-even.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_calc_scaled_pixels_v2(
    dip: f64,
    scale: f64,
    out_px: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let px = calc_scaled_pixels(dip, scale).map_err(to_status)?;
        write_out(out_px, px)?;
        Ok(())
    })
}

/// Computes the clamped normalized horizontal anchor ratio `[0.0, 1.0]` within a screen span.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_notch_position_from_anchor_v2(
    anchor_x: f64,
    screen_left: i32,
    screen_width: i32,
    out_ratio: *mut f64,
) -> i32 {
    ffi_guard(|| {
        let ratio = notch_position_ratio_from_anchor(anchor_x, screen_left, screen_width)
            .map_err(to_status)?;
        write_out(out_ratio, ratio)?;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Nav Tabs & Input Policies
// ---------------------------------------------------------------------------

/// Computes target tab slot with 30% hysteresis around `current_target`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_nav_tabs_target_slot_hysteresis_v2(
    req: *const VnNavSlotHysteresisRequest,
    out_slot: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_slot)?;
        let p = read_req(req)?;
        let slot = calculate_target_slot_hysteresis(
            p.current_target,
            p.visual_pos,
            p.pitch,
            p.total_slots,
        )
        .map_err(to_status)?;
        write_out(out_slot, slot)?;
        Ok(())
    })
}

/// Computes horizontal translation offset for neighbor nav tab item.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_nav_tabs_neighbor_offset_v2(
    req: *const VnNavNeighborOffsetRequest,
    out_offset: *mut f64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_offset)?;
        let p = read_req(req)?;
        let offset = calculate_neighbor_offset(p.index, p.initial_slot, p.target_slot, p.pitch)
            .map_err(to_status)?;
        write_out(out_offset, offset)?;
        Ok(())
    })
}

/// Parses comma/whitespace-delimited unique UTF-8 tab keys into caller slice buffer.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_nav_tabs_parse_unique_tokens_v2(
    raw_utf8: *const u8,
    raw_len: u32,
    io_buf: *mut VnNavTokenSliceBuffer,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let text = unsafe { read_utf8(raw_utf8, raw_len) }?;
        let mut buf = read_mut(io_buf)?;
        if buf.slices.is_null() || !buf.slices.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let cap = usize::try_from(buf.cap).map_err(|_| VnStatus::InvalidArg)?;
        let mut stack = [NavTabTokenSlice::default(); 64];
        let mut heap = Vec::new();
        let scratch: &mut [NavTabTokenSlice] = if cap <= stack.len() {
            &mut stack[..cap]
        } else {
            let max_possible = text.len().div_ceil(2).saturating_add(1);
            heap.resize(cap.min(max_possible), NavTabTokenSlice::default());
            &mut heap
        };
        let written = match parse_unique_tokens_utf8_into(text, scratch) {
            Ok(n) => n,
            Err(VnCoreError::BufferTooSmall { required }) => {
                buf.written = required;
                write_out(io_buf, buf)?;
                return Err(VnStatus::BufferTooSmall);
            }
            Err(err) => return Err(to_status(err)),
        };
        // SAFETY: `buf.slices` is non-null, 4-byte aligned, and valid for `buf.cap >= written` elements.
        let dest = unsafe { std::slice::from_raw_parts_mut(buf.slices, cap) };
        for (dst, &src) in dest.iter_mut().zip(&scratch[..written]) {
            *dst = VnNavTabTokenSliceV2::from(src);
        }
        buf.written = u32::try_from(written).unwrap_or(u32::MAX);
        write_out(io_buf, buf)?;
        Ok(())
    })
}

/// Classifies continuous touch/pointer swipe displacement and velocity.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_gesture_evaluate_move_v2(
    req: *const VnGestureMoveRequest,
    out_res: *mut VnGestureMoveOut,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_res)?;
        let p = read_req(req)?;
        let res = evaluate_gesture_move(GestureMoveInput {
            start_x: p.start_x,
            start_y: p.start_y,
            current_x: p.current_x,
            current_y: p.current_y,
            elapsed_ms: p.elapsed_ms,
        });
        write_out(
            out_res,
            VnGestureMoveOut {
                dx: res.dx,
                dy: res.dy,
                gesture_kind: res.kind as i32,
                pad0: 0,
            },
        )?;
        Ok(())
    })
}

/// Classifies gesture release as tap and/or double-tap.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_gesture_evaluate_end_v2(
    req: *const VnGestureEndRequest,
    out_is_tap: *mut u8,
    out_is_double_tap: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_is_tap)?;
        ensure_out_u8(out_is_double_tap)?;
        let p = read_req(req)?;
        let res = evaluate_gesture_end(GestureEndInput {
            start_x: p.start_x,
            start_y: p.start_y,
            end_x: p.end_x,
            end_y: p.end_y,
            elapsed_tap_ms: p.elapsed_tap_ms,
        });
        write_out_bool(out_is_tap, res.is_tap)?;
        write_out_bool(out_is_double_tap, res.is_double_tap)?;
        Ok(())
    })
}

fn step_drag_state(st_pod: &mut VnAppNotifyDragStateV2, p: VnDragStepRequest) -> VnDragStepOut {
    let mut state = NotificationDragState {
        last_x: st_pod.last_x,
        last_y: st_pod.last_y,
        last_timestamp: st_pod.last_timestamp,
        velocity: st_pod.velocity,
        is_dragging: st_pod.is_dragging != 0,
    };
    let step = step_notification_drag(
        &mut state,
        DragStepInput {
            point_x: p.point_x,
            point_y: p.point_y,
            origin_x: p.origin_x,
            origin_y: p.origin_y,
            timestamp: p.timestamp,
        },
    );
    *st_pod = VnAppNotifyDragStateV2 {
        last_x: state.last_x,
        last_y: state.last_y,
        last_timestamp: state.last_timestamp,
        velocity: state.velocity,
        is_dragging: u8::from(state.is_dragging),
        reserved: [0; 7],
    };
    VnDragStepOut {
        tx: step.translate_x,
        ty: step.translate_y,
        opacity: step.opacity,
        moved: u8::from(step.moved),
        started: u8::from(step.started_dragging),
        reserved: [0; 6],
    }
}

/// Steps notification card drag physics (`VnAppNotifyDragStateV2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_appnotify_step_drag_v2(
    io_state: *mut VnAppNotifyDragStateV2,
    req: *const VnDragStepRequest,
    out_res: *mut VnDragStepOut,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_res)?;
        let mut st_pod = read_mut(io_state)?;
        let p = read_req(req)?;
        let res_pod = step_drag_state(&mut st_pod, p);
        write_out(io_state, st_pod)?;
        write_out(out_res, res_pod)?;
        Ok(())
    })
}

/// Evaluates notification card release dismissal vs click.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_appnotify_eval_release_v2(
    req: *const VnDragReleaseRequest,
    out_res: *mut VnDragReleaseOut,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_res)?;
        let p = read_req(req)?;
        let res = eval_notification_drag_release(DragReleaseInput {
            point_x: p.point_x,
            origin_x: p.origin_x,
            last_timestamp: p.last_ts,
            timestamp: p.ts,
            velocity: p.velocity,
            is_dragging: p.is_dragging != 0,
        });
        write_out(
            out_res,
            VnDragReleaseOut {
                dir: res.dismiss_direction,
                dismiss: u8::from(res.dismiss),
                is_click: u8::from(res.is_click),
                reserved: [0; 2],
            },
        )?;
        Ok(())
    })
}

/// Steps high-resolution volume scroll wheel sub-notch accumulator and suppression.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_step_volume_wheel_v2(
    io_state: *mut VnVolumeWheelStateV2,
    req: *const VnVolumeWheelStepRequest,
    out_res: *mut VnVolumeWheelStepOut,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_res)?;
        let mut st_pod = read_mut(io_state)?;
        let p = read_req(req)?;
        let mut state = VolumeWheelState {
            accumulator: st_pod.accumulator,
            last_wheel_utc_ticks: st_pod.last_wheel_utc_ticks,
            suppress_until_utc_ticks: st_pod.suppress_until_utc_ticks,
            is_wheel_active: st_pod.is_wheel_active != 0,
        };
        let step = step_volume_wheel(
            &mut state,
            p.raw_delta,
            p.now_utc_ticks,
            p.indicator_active != 0,
        );
        st_pod = VnVolumeWheelStateV2 {
            accumulator: state.accumulator,
            last_wheel_utc_ticks: state.last_wheel_utc_ticks,
            suppress_until_utc_ticks: state.suppress_until_utc_ticks,
            is_wheel_active: u8::from(state.is_wheel_active),
            reserved: [0; 7],
        };
        write_out(io_state, st_pod)?;
        write_out(
            out_res,
            VnVolumeWheelStepOut {
                volume_delta: step.volume_delta,
                accepted: u8::from(step.accepted),
                suppressed: u8::from(step.suppressed),
                reserved: [0; 2],
            },
        )?;
        Ok(())
    })
}

/// Checks whether `(px, py)` falls inside the 3px top-edge reveal strip above notch bounds.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_is_top_edge_reveal_v2(
    req: *const VnTopEdgeZoneRequest,
    out_in_zone: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_in_zone)?;
        let p = read_req(req)?;
        let inside = is_in_top_edge_reveal_zone(TopEdgeZoneInput {
            notch_left: p.notch_left,
            notch_top: p.notch_top,
            notch_width: p.notch_width,
            notch_height: p.notch_height,
            hover_zone_margin: p.hover_zone_margin,
            px: p.px,
            py: p.py,
        });
        write_out_bool(out_in_zone, inside)?;
        Ok(())
    })
}

/// Parses UTF-8 hotkey expressions (e.g., `"Ctrl+Shift+V"`) into modifier bitmask and key span.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_hotkey_parse_modifiers_utf8(
    text_utf8: *const u8,
    text_len: u32,
    out_parsed: *mut VnHotkeyParseOut,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_parsed)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let text = unsafe { read_utf8(text_utf8, text_len) }?;
        let parsed = parse_hotkey_modifiers_utf8(text);
        write_out(
            out_parsed,
            VnHotkeyParseOut {
                mods: parsed.modifiers,
                key_start: u32::try_from(parsed.key_start).unwrap_or(0),
                key_len: u32::try_from(parsed.key_len).unwrap_or(0),
                valid: u8::from(parsed.valid),
                reserved: [0; 3],
            },
        )?;
        Ok(())
    })
}

/// Returns whether `(modifiers, vk)` is an OS-reserved Windows shortcut.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_hotkey_is_os_reserved(
    modifiers: u32,
    vk: u32,
    out_reserved: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_reserved)?;
        write_out_bool(out_reserved, is_os_reserved_hotkey(modifiers, vk))?;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Monitor, Fullscreen, Desktop Probe & Z-Order
// ---------------------------------------------------------------------------

/// Queries effective per-monitor DPI scale around pixel point `(center_x, center_y)`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_monitor_get_scale(
    center_x: i32,
    center_y: i32,
    out_scale: *mut f64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_scale)?;
        write_out(out_scale, monitor_get_scale(center_x, center_y))?;
        Ok(())
    })
}

/// Resolves stable `PnP` monitor device ID for a Win32 GDI device name (`UTF-8` -> `VnOwnedBytes`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_monitor_get_device_id_utf8(
    dev_name_utf8: *const u8,
    dev_len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_utf8)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let dev = unsafe { read_utf8(dev_name_utf8, dev_len) }?;
        let id = monitor_get_device_id_utf8(dev);
        let owned = VnOwnedBytes::from_string(id).map_err(to_status)?;
        write_out(out_utf8, owned)?;
        Ok(())
    })
}

/// Evaluates whether `notch_hwnd` should hide for fullscreen window `hwnd`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_fullscreen_should_hide_v2(
    hwnd: isize,
    notch_hwnd: isize,
    hide_flags: u32,
    out_hide: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_hide)?;
        let policy = FullscreenHidePolicy {
            hide_on_exclusive: (hide_flags & 1) != 0,
            hide_on_windowed: (hide_flags & 2) != 0,
        };
        let hide = fullscreen_should_hide(hwnd, notch_hwnd, policy);
        write_out_bool(out_hide, hide)?;
        Ok(())
    })
}

/// Classifies `hwnd` as `0=None`, `1=Exclusive`, or `2=Windowed` fullscreen.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_fullscreen_detect_type_v2(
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

/// Probes whether `self_hwnd` top-edge notch strip is occluded by any higher top-level window.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_desktop_edge_probe_notch_obscured(
    self_hwnd: isize,
    out_obscured: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_obscured)?;
        let obscured = desktop_edge_probe_notch_obscured(self_hwnd);
        write_out_bool(out_obscured, obscured)?;
        Ok(())
    })
}

/// Probes external windows against the notch's resting screen rectangle.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_desktop_edge_probe_notch_rect_obscured(
    self_hwnd: isize,
    notch_rect: *const VnWin32Rect,
    out_obscured: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_obscured)?;
        let rect = read_req(notch_rect)?;
        let obscured = desktop_edge_probe_notch_rect_obscured(
            self_hwnd,
            windows_sys::Win32::Foundation::RECT {
                left: rect.left,
                top: rect.top,
                right: rect.right,
                bottom: rect.bottom,
            },
        );
        write_out_bool(out_obscured, obscured)?;
        Ok(())
    })
}

/// Returns an anchor above the desktop or an unobscured overlapping taskbar (`HWND_NOTOPMOST` fallback).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_win32_get_desktop_layer_insert_after(
    window: i64,
    out_insert_after: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_insert_after)?;
        let anchor = get_desktop_layer_insert_after(window);
        write_out(out_insert_after, anchor)?;
        Ok(())
    })
}

/// Invalidates the cached desktop `WorkerW`/`SHELLDLL_DefView` host HWNDs.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_win32_invalidate_desktop_host_cache() -> i32 {
    ffi_guard(|| {
        invalidate_desktop_host_cache();
        Ok(())
    })
}

/// Checks placement above the desktop or an unobscured taskbar and returns the required anchor HWND.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_win32_is_window_directly_above_desktop_v2(
    window: i64,
    out_above: *mut u8,
    out_anchor: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_above)?;
        ensure_out_ptr(out_anchor)?;
        let (above, anchor) = is_window_directly_above_desktop(window);
        write_out_bool(out_above, above)?;
        write_out(out_anchor, anchor)?;
        Ok(())
    })
}

/// Returns the nearest `HMONITOR` handle for `hwnd` (`0` when `hwnd == 0`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_monitor_from_window_v2(hwnd: isize, out_monitor: *mut isize) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_monitor)?;
        write_out(out_monitor, fullscreen_get_window_monitor(hwnd))?;
        Ok(())
    })
}

/// Returns whether `hwnd`'s Win32 class name is in the blocked shell/IME set.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_fullscreen_is_blocked_window(
    hwnd: isize,
    out_blocked: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_blocked)?;
        write_out_bool(out_blocked, fullscreen_is_blocked_class(hwnd))?;
        Ok(())
    })
}

/// Returns whether a UTF-8 Win32 class name is in the blocked shell/IME set.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_fullscreen_is_blocked_class_utf8(
    name_utf8: *const u8,
    name_len: u32,
    out_blocked: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_blocked)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let name = unsafe { read_utf8(name_utf8, name_len) }?;
        write_out_bool(out_blocked, is_blocked_window_class(name))?;
        Ok(())
    })
}

/// Evaluates whether topmost Z-order re-assertion should be throttled.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_zorder_should_throttle_topmost_v2(
    req: *const VnZOrderThrottleRequest,
    out_throttle: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_throttle)?;
        let p = read_req(req)?;
        let throttle =
            should_throttle_topmost_assert(p.force != 0, p.now_tick, p.last_tick, p.throttle_ms);
        write_out_bool(out_throttle, throttle)?;
        Ok(())
    })
}

/// Computes the two-stage Z-order re-assertion burst delays in milliseconds.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_zorder_compute_burst_delays_v2(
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

/// Returns whether a `WinEvent` foreground notification should be processed for `hwnd`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_zorder_should_process_foreground_v2(
    event_type: u32,
    hwnd: i64,
    self_hwnd: i64,
    out_process: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_process)?;
        write_out_bool(
            out_process,
            should_process_foreground_event(event_type, hwnd, self_hwnd),
        )?;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Process, Startup, File Icons & Unicode SendInput
// ---------------------------------------------------------------------------

/// Captures a snapshot of active OS processes into `buffer[..capacity]`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_process_snapshot(
    buffer: *mut VnProcessEntry,
    capacity: i32,
    out_written: *mut i32,
    out_total: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let cap = usize::try_from(capacity).map_err(|_| VnStatus::InvalidArg)?;
        if cap > 0 && (buffer.is_null() || !buffer.is_aligned()) {
            return Err(VnStatus::InvalidArg);
        }
        if out_written.is_null()
            || !out_written.is_aligned()
            || out_total.is_null()
            || !out_total.is_aligned()
        {
            return Err(VnStatus::InvalidArg);
        }
        let slice = if cap == 0 {
            &mut []
        } else {
            // SAFETY: `buffer` is non-null, aligned, and writable for `cap` `VnProcessEntry` items.
            unsafe { std::slice::from_raw_parts_mut(buffer, cap) }
        };
        let (written, total) = capture_process_snapshot(slice).map_err(to_status)?;
        write_out(out_written, written)?;
        write_out(out_total, total)?;
        Ok(())
    })
}

/// Resolves stem name and full executable path for `pid` into owned UTF-8 buffers.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_process_resolver_get_name_and_exec_utf8(
    pid: u32,
    out_info: *mut VnProcessInfoOut,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_info)?;
        let Some((name, exec)) = resolve_process_name_and_exec_utf8(pid) else {
            return Err(VnStatus::Fail);
        };
        let name_owned = VnOwnedBytes::from_string(name).map_err(to_status)?;
        let exec_owned = match VnOwnedBytes::from_string(exec).map_err(to_status) {
            Ok(bytes) => bytes,
            Err(err) => {
                // SAFETY: `name_owned` was allocated above and ownership has not transferred to caller.
                unsafe {
                    let _ = crate::abi::free_owned_bytes(name_owned.ptr, name_owned.len);
                }
                return Err(err);
            }
        };
        if let Err(err) = write_out(
            out_info,
            VnProcessInfoOut {
                name_utf8: name_owned,
                exec_utf8: exec_owned,
            },
        ) {
            // SAFETY: Ownership was not transferred because `write_out` failed.
            unsafe {
                let _ = crate::abi::free_owned_bytes(name_owned.ptr, name_owned.len);
                let _ = crate::abi::free_owned_bytes(exec_owned.ptr, exec_owned.len);
            }
            return Err(err);
        }
        Ok(())
    })
}

/// Returns whether a UTF-8 process priority setting selects `"High"`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_process_priority_is_high_utf8(
    priority_utf8: *const u8,
    len: u32,
    out_is_high: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_is_high)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let s = unsafe { read_utf8(priority_utf8, len) }?;
        write_out_bool(out_is_high, is_high_process_priority(s))?;
        Ok(())
    })
}

/// Returns whether the `V-Notch` HKCU Run startup registry value exists.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_startup_is_enabled(out_enabled: *mut u8) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_enabled)?;
        write_out_bool(out_enabled, startup_is_enabled())?;
        Ok(())
    })
}

/// Validates and updates the `V-Notch` HKCU Run startup registry entry.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_startup_set_enabled_utf8(
    enable: u8,
    exe_path_utf8: *const u8,
    path_len: u32,
    out_win32_err: *mut i32,
) -> i32 {
    ffi_guard(|| {
        const ERROR_INVALID_PARAMETER: i32 = 87;
        ensure_out_ptr(out_win32_err)?;
        write_out(out_win32_err, ERROR_INVALID_PARAMETER)?;
        if enable > 1 || (path_len > 0 && exe_path_utf8.is_null()) {
            return Err(VnStatus::InvalidArg);
        }
        let wide_exe = if enable == 1 {
            // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
            let s = unsafe { read_utf8(exe_path_utf8, path_len) }?;
            if s.trim().is_empty() || s.contains('"') || s.as_bytes().contains(&0) {
                return Err(VnStatus::InvalidArg);
            }
            s.encode_utf16().collect::<Vec<u16>>()
        } else {
            if path_len > 0 {
                // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
                let _ = unsafe { read_utf8(exe_path_utf8, path_len) }?;
            }
            Vec::new()
        };
        match startup_set_enabled_u16(enable != 0, &wide_exe) {
            Ok(()) => {
                write_out(out_win32_err, 0)?;
                Ok(())
            }
            Err(win32) => {
                write_out(out_win32_err, win32)?;
                Err(VnStatus::Fail)
            }
        }
    })
}

/// Evaluates startup greeting typography rules for `lang_utf8`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_startup_greeting_policy_utf8(
    lang_utf8: *const u8,
    lang_len: u32,
    out_uses_vi: *mut u8,
    out_uses_en_handwriting: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_uses_vi)?;
        ensure_out_u8(out_uses_en_handwriting)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let lang = unsafe { read_utf8(lang_utf8, lang_len) }?;
        write_out_bool(out_uses_vi, greeting_uses_vietnamese(lang))?;
        write_out_bool(
            out_uses_en_handwriting,
            greeting_uses_english_handwriting(lang),
        )?;
        Ok(())
    })
}

/// Returns whether a UTF-8 path is eligible for local filesystem icon probing.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_file_icon_can_probe_local_path_v2(
    path_utf8: *const u8,
    path_len: u32,
    out_can_probe: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_can_probe)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let path = unsafe { read_utf8(path_utf8, path_len) }?;
        write_out_bool(out_can_probe, can_probe_local_filesystem_path(path))?;
        Ok(())
    })
}

/// Computes how many entries to evict from the file icon cache.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_file_icon_compute_evict_count_v2(
    current_count: i32,
    max_cache_size: i32,
    out_remove_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_out(
            out_remove_count,
            compute_file_icon_evict_count(current_count, max_cache_size),
        )?;
        Ok(())
    })
}

/// Classifies a UTF-8 file extension into `VnFileIconExtensionFlagsV2`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_file_icon_classify_extension_utf8(
    ext_utf8: *const u8,
    ext_len: u32,
    out_flags: *mut VnFileIconExtensionFlagsV2,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_flags)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let ext = unsafe { read_utf8(ext_utf8, ext_len) }?;
        let flags = classify_file_icon_extension(ext);
        write_out(
            out_flags,
            VnFileIconExtensionFlagsV2 {
                is_image: u8::from(flags.is_image()),
                is_video: u8::from(flags.is_video()),
                is_svg: u8::from(flags.is_svg()),
                is_exe_or_lnk: u8::from(flags.is_exe_or_lnk()),
                is_msc: u8::from(flags.is_msc()),
                is_lnk: u8::from(flags.is_lnk()),
                reserved: [0; 2],
            },
        )?;
        Ok(())
    })
}

/// Parses `.msc` XML `<Icon Index="..." File="...">` attributes in UTF-8.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_file_icon_parse_msc_icon_xml_utf8(
    xml_utf8: *const u8,
    xml_len: u32,
    out_res: *mut VnMscIconParseOut,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_res)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let xml = unsafe { read_utf8(xml_utf8, xml_len) }?;
        let parsed = parse_msc_icon_xml(xml);
        write_out(
            out_res,
            VnMscIconParseOut {
                index: parsed.index,
                file_start: u32::try_from(parsed.file_start).unwrap_or(0),
                file_len: u32::try_from(parsed.file_len).unwrap_or(0),
                matched: u8::from(parsed.matched),
                reserved: [0; 3],
            },
        )?;
        Ok(())
    })
}

/// Extracts and decodes an icon or shell thumbnail to premultiplied/raw top-down BGRA8 `VnOwnedBytes`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_get_icon_or_thumbnail_utf8(
    req: *const VnShellIconRequest,
    out_header: *mut VnShellIconHeader,
    out_bgra8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        let parsed = read_req(req)?;
        if out_header.is_null()
            || !out_header.is_aligned()
            || out_bgra8.is_null()
            || !out_bgra8.is_aligned()
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let path = unsafe { read_utf8(parsed.path_utf8, parsed.path_len) }?;
        if path.is_empty() {
            return Err(VnStatus::InvalidArg);
        }
        let (w, h, pixels) =
            extract_icon_or_thumbnail_bgra8(path, parsed.kind, parsed.size_or_index, parsed.flags)
                .map_err(to_status)?;
        let width = u32::try_from(w).map_err(|_| VnStatus::Fail)?;
        let height = u32::try_from(h).map_err(|_| VnStatus::Fail)?;
        let stride = width.checked_mul(4).ok_or(VnStatus::Fail)?;
        let owned = VnOwnedBytes::from_vec(pixels).map_err(to_status)?;
        write_out(
            out_header,
            VnShellIconHeader {
                width,
                height,
                stride,
                format: 0,
            },
        )?;
        write_out(out_bgra8, owned)?;
        Ok(())
    })
}

/// Computes the next stopwatch due timestamp in ticks, clamped against `i64` overflow.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_ui_scheduled_timer_compute_due_timestamp(
    now_timestamp: i64,
    interval_seconds: f64,
    stopwatch_frequency: i64,
    out_due_timestamp: *mut i64,
) -> i32 {
    ffi_guard(|| {
        let due = compute_due_timestamp(now_timestamp, interval_seconds, stopwatch_frequency);
        write_out(out_due_timestamp, due)?;
        Ok(())
    })
}

/// Computes the clamped ceiling wake-up delay in milliseconds `[1.0, i32::MAX as f64]`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_ui_scheduled_timer_compute_wakeup_delay_ms(
    next_timestamp: i64,
    now_timestamp: i64,
    stopwatch_frequency: i64,
    out_delay_ms: *mut f64,
) -> i32 {
    ffi_guard(|| {
        let delay_ms = compute_wakeup_delay_ms(next_timestamp, now_timestamp, stopwatch_frequency);
        write_out(out_delay_ms, delay_ms)?;
        Ok(())
    })
}

/// Checks whether UTF-8 `name` is a 32-hex GUID name (`vn_app_file_cleanup_is_guid_name_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_app_file_cleanup_is_guid_name_v2(
    name_utf8: *const u8,
    name_len: u32,
    out_is_guid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_is_guid)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let name = unsafe { read_utf8(name_utf8, name_len) }?;
        write_out_bool(out_is_guid, is_guid_name(name))
    })
}

/// Checks whether `first` (`name`) is `<second>.<32-hex>.tmp` (`vn_app_file_cleanup_is_atomic_temporary_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_app_file_cleanup_is_atomic_temporary_v2(
    req: *const VnTwoUtf8SlicesRequest,
    out_is_temp: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_is_temp)?;
        let r = read_req(req)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let name = unsafe { read_utf8(r.first_utf8, r.first_len) }?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let dest = unsafe { read_utf8(r.second_utf8, r.second_len) }?;
        write_out_bool(out_is_temp, is_atomic_temporary(name, dest))
    })
}

/// Evaluates cleanup deletion eligibility (`vn_app_file_cleanup_should_delete_candidate_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_app_file_cleanup_should_delete_candidate_v2(
    req: *const VnCleanupCandidateRequest,
    out_should_delete: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_should_delete)?;
        let r = read_req(req)?;
        let del = should_delete_candidate(CleanupCandidateMetrics {
            age_ticks: r.age_ticks,
            min_age_ticks: r.min_age_ticks,
            retention_ticks: r.retention_ticks,
            total_bytes: r.total_bytes,
            max_bytes: r.max_bytes,
        });
        write_out_bool(out_should_delete, del)
    })
}

/// Checks whether `first` (`path`) and `second` (`active`) overlap hierarchically (`vn_app_file_cleanup_is_path_relation_protected_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_app_file_cleanup_is_path_relation_protected_v2(
    req: *const VnTwoUtf8SlicesRequest,
    out_protected: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_protected)?;
        let r = read_req(req)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let path = unsafe { read_utf8(r.first_utf8, r.first_len) }?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let active = unsafe { read_utf8(r.second_utf8, r.second_len) }?;
        write_out_bool(out_protected, is_path_relation_protected(path, active))
    })
}

/// Evaluates coalescing action queue enqueue/worker-start flags (`vn_coalescing_action_queue_evaluate_post_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_coalescing_action_queue_evaluate_post_v2(
    key_already_pending: u8,
    is_running: u8,
    out_should_enqueue_key: *mut u8,
    out_should_start_worker: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_should_enqueue_key)?;
        ensure_out_u8(out_should_start_worker)?;
        if std::ptr::eq(out_should_enqueue_key, out_should_start_worker) {
            return Err(VnStatus::InvalidArg);
        }
        let d = evaluate_coalescing_post(CoalescingPostInput {
            key_already_pending: key_already_pending != 0,
            is_running: is_running != 0,
        });
        write_out_bool(out_should_enqueue_key, d.should_enqueue_key)?;
        write_out_bool(out_should_start_worker, d.should_start_worker)
    })
}

/// Builds the canonical UTF-8 font fallback chain (`vn_text_build_font_spec_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_text_build_font_spec_v2(
    fallbacks_utf8: *const u8,
    fallbacks_len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_utf8)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let fallbacks = unsafe { read_utf8(fallbacks_utf8, fallbacks_len) }?;
        let spec = build_font_spec(fallbacks);
        let owned = VnOwnedBytes::from_string(spec).map_err(to_status)?;
        write_out(out_utf8, owned)
    })
}

/// Snaps requested font weight for bundled SF Pro Rounded Heavy (`vn_text_snap_bundled_weight_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_text_snap_bundled_weight_v2(
    requested_weight: i32,
    is_bundled_sf_pro: u8,
    out_weight: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_weight)?;
        write_out(
            out_weight,
            snap_bundled_weight(requested_weight, is_bundled_sf_pro != 0),
        )
    })
}

/// Resolves WPF text rendering policy (`vn_text_resolve_rendering_policy_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_text_resolve_rendering_policy_v2(
    element_role: i32,
    has_explicit_rendering_mode: u8,
    current_rendering_mode: i32,
    out_policy: *mut VnTextRenderingPolicyV2,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_policy)?;
        let p = resolve_rendering_policy(
            element_role,
            has_explicit_rendering_mode != 0,
            current_rendering_mode,
        );
        write_out(
            out_policy,
            VnTextRenderingPolicyV2 {
                formatting_mode: p.formatting_mode,
                rendering_mode: p.rendering_mode,
                hinting_mode: p.hinting_mode,
                use_layout_rounding: u8::from(p.use_layout_rounding),
                snaps_to_device_pixels: u8::from(p.snaps_to_device_pixels),
                reserved: [0; 2],
            },
        )
    })
}

/// Looks up or stores an entry in the native 256-slot `FileIconProvider` cache (`vn_file_icon_cache_op_v2`).
///
/// `packed_op`: `bits 0..=3 = op (0=Lookup, 1=StorePos, 2=StoreNeg)`, `bits 8..=15 = kind (0..=4)`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_file_icon_cache_op_v2(
    packed_op: u32,
    raw_utf8: *const u8,
    raw_len: u32,
    out_slot: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_slot)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let raw = unsafe { read_utf8(raw_utf8, raw_len) }?;
        let op = packed_op & 0xFF;
        let kind = (packed_op >> 8) & 0xFF;
        // SAFETY: `GetTickCount64` has no preconditions.
        let now_ms = i64::try_from(unsafe {
            windows_sys::Win32::System::SystemInformation::GetTickCount64()
        })
        .unwrap_or(i64::MAX);
        let slot = crate::sys::m04::shell_icons::with_icon_slot_cache(|cache| match op {
            0 => cache.lookup(kind, raw, now_ms),
            1 => cache.store_positive(kind, raw, now_ms),
            2 => cache.store_negative(kind, raw, now_ms),
            _ => -1,
        });
        write_out(out_slot, slot)
    })
}

/// Invalidates file/app icon slots for `path_utf8`, writing 3 cleared slot indices into `out_slots3` (`vn_file_icon_cache_invalidate_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_file_icon_cache_invalidate_v2(
    path_utf8: *const u8,
    path_len: u32,
    out_slots3: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_slots3)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let path = unsafe { read_utf8(path_utf8, path_len) }?;
        let cleared =
            crate::sys::m04::shell_icons::with_icon_slot_cache(|cache| cache.invalidate_file(path));
        for (i, slot) in cleared.into_iter().enumerate() {
            // SAFETY: Caller passes a 3-element `i32` array validated aligned via `ensure_out_ptr`.
            unsafe {
                std::ptr::write(out_slots3.add(i), slot);
            }
        }
        Ok(())
    })
}

/// Trims the native 256-slot icon cache to `max_entries` (`<= 0` clears all), writing the 4x`u64` positive mask (`vn_file_icon_cache_trim_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_file_icon_cache_trim_v2(max_entries: i32, out_mask4: *mut u64) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_mask4)?;
        let cap = usize::try_from(max_entries.max(0)).unwrap_or(0);
        // SAFETY: `GetTickCount64` has no preconditions.
        let now_ms = i64::try_from(unsafe {
            windows_sys::Win32::System::SystemInformation::GetTickCount64()
        })
        .unwrap_or(i64::MAX);
        let mask =
            crate::sys::m04::shell_icons::with_icon_slot_cache(|cache| cache.trim(cap, now_ms));
        for (i, word) in mask.into_iter().enumerate() {
            // SAFETY: Caller passes a 4-element `u64` array validated aligned via `ensure_out_ptr`.
            unsafe {
                std::ptr::write(out_mask4.add(i), word);
            }
        }
        Ok(())
    })
}

/// Validates and resolves an `.msc` file's icon target path and index (`vn_file_icon_resolve_msc_target_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_file_icon_resolve_msc_target_v2(
    msc_utf8: *const u8,
    msc_len: u32,
    out_index: *mut i32,
    out_path_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_index)?;
        ensure_out_ptr(out_path_utf8)?;
        write_out(out_index, 0)?;
        write_out(out_path_utf8, VnOwnedBytes::empty())?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let msc = unsafe { read_utf8(msc_utf8, msc_len) }?;
        if let Some((target_path, index)) =
            crate::sys::m04::shell_icons::resolve_msc_icon_target(msc)
        {
            let owned = VnOwnedBytes::from_string(target_path).map_err(to_status)?;
            write_out(out_index, index)?;
            write_out(out_path_utf8, owned)?;
        }
        Ok(())
    })
}
