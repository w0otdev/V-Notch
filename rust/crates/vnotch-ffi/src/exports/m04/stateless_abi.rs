//! M04 C ABI 2.2 stateless geometry, input policy, monitor, desktop, process, startup, icon, and `SendInput` exports.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" FFI export validates pointer nullness, lengths, and alignment inside ffi_guard"
)]

use vnotch_core::platform::{
    CenteredBoundsRequest, DragPositionRequest, DragReleaseInput, DragStepInput,
    FullscreenHidePolicy, GestureEndInput, GestureMoveInput, NavTabTokenSlice,
    NotchGeometryRequest, NotchPosition, NotificationDragState, PointI32, RectI32,
    RoundedRegionRequest, ScreenPositionRequest, TopEdgeZoneInput, TranslationClampRequest,
    VolumeWheelState, calc_rounded_window_region, calculate_centered_bounds,
    calculate_neighbor_offset, calculate_target_slot_hysteresis, clamp_translation_placement,
    classify_file_icon_extension, compute_notch_geometry, compute_screen_position,
    compute_translation_drag_position, compute_translation_popup_limits,
    compute_translation_viewport_height, eval_notification_drag_release, evaluate_gesture_end,
    evaluate_gesture_move, greeting_uses_english_handwriting, greeting_uses_vietnamese,
    is_high_process_priority, is_in_top_edge_reveal_zone, is_os_reserved_hotkey,
    parse_hotkey_modifiers_utf8, parse_msc_icon_xml, parse_unique_tokens_utf8_into,
    step_notification_drag, step_volume_wheel,
};

use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::sys::m03::to_wide_null;
use crate::sys::m04::desktop_probe::{
    desktop_edge_probe_notch_obscured, fullscreen_detect_type, fullscreen_should_hide,
    get_desktop_layer_insert_after, invalidate_desktop_host_cache, monitor_get_device_id_utf8,
    monitor_get_scale,
};
use crate::sys::m04::process_startup::{
    capture_process_snapshot, resolve_process_name_and_exec_utf8, startup_is_enabled,
    startup_set_enabled_u16,
};
use crate::sys::m04::shell_icons::extract_icon_or_thumbnail_bgra8;
use crate::sys::m04::win32_misc::send_unicode_text_u16;

use super::pods::{
    VnAppNotifyDragStateV2, VnDragPositionRequest, VnDragReleaseOut, VnDragReleaseRequest,
    VnDragStepOut, VnDragStepRequest, VnFileIconExtensionFlagsV2, VnGestureEndRequest,
    VnGestureMoveOut, VnGestureMoveRequest, VnHotkeyParseOut, VnMscIconParseOut,
    VnNavNeighborOffsetRequest, VnNavSlotHysteresisRequest, VnNavTabTokenSliceV2,
    VnNavTokenSliceBuffer, VnNotchGeometryRequest, VnNotchGeometryV2, VnNotchPositionRequest,
    VnProcessEntry, VnProcessInfoOut, VnRoundedRegionRequest, VnRoundedWindowRegionV2,
    VnScreenPosOut, VnScreenPosRequest, VnShellIconHeader, VnShellIconRequest,
    VnTopEdgeZoneRequest, VnTranslationClampRequest, VnViewportHeightRequest, VnVolumeWheelStateV2,
    VnVolumeWheelStepOut, VnVolumeWheelStepRequest, ensure_out_ptr, ensure_out_u8, read_mut,
    read_req, read_utf8, to_status, write_out, write_out_bool,
};

// ---------------------------------------------------------------------------
// Geometry & Window Placement
// ---------------------------------------------------------------------------

/// Computes physical screen position from DIP local coordinates and origin.
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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

// ---------------------------------------------------------------------------
// Nav Tabs & Input Policies
// ---------------------------------------------------------------------------

/// Computes target tab slot with 30% hysteresis around `current_target`.
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
pub extern "system" fn vn_shell_nav_tabs_parse_unique_tokens_v2(
    raw_utf8: *const u8,
    raw_len: u32,
    io_buf: *mut VnNavTokenSliceBuffer,
) -> i32 {
    ffi_guard(|| {
        let text = read_utf8(raw_utf8, raw_len)?;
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
        let written = parse_unique_tokens_utf8_into(text, scratch).map_err(to_status)?;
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
pub extern "system" fn vn_hotkey_parse_modifiers_utf8(
    text_utf8: *const u8,
    text_len: u32,
    out_parsed: *mut VnHotkeyParseOut,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_parsed)?;
        let text = read_utf8(text_utf8, text_len)?;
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
pub extern "system" fn vn_monitor_get_device_id_utf8(
    dev_name_utf8: *const u8,
    dev_len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_utf8)?;
        let dev = read_utf8(dev_name_utf8, dev_len)?;
        let id = monitor_get_device_id_utf8(dev);
        let owned = VnOwnedBytes::from_string(id).map_err(to_status)?;
        write_out(out_utf8, owned)?;
        Ok(())
    })
}

/// Evaluates whether `notch_hwnd` should hide for fullscreen window `hwnd`.
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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

/// Returns the desktop WorkerW/Progman Z-order anchor `HWND` (`HWND_BOTTOM = 1` fallback).
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_invalidate_desktop_host_cache() -> i32 {
    ffi_guard(|| {
        invalidate_desktop_host_cache();
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Process, Startup, File Icons & Unicode SendInput
// ---------------------------------------------------------------------------

/// Captures a snapshot of active OS processes into `buffer[..capacity]`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_process_snapshot(
    buffer: *mut VnProcessEntry,
    capacity: i32,
    out_written: *mut i32,
    out_total: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if capacity < 0 || buffer.is_null() || !buffer.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let cap = usize::try_from(capacity).map_err(|_| VnStatus::InvalidArg)?;
        if out_written.is_null()
            || !out_written.is_aligned()
            || out_total.is_null()
            || !out_total.is_aligned()
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `buffer` is non-null, 4-byte aligned, and writable for `cap` `VnProcessEntry` items.
        let slice = unsafe { std::slice::from_raw_parts_mut(buffer, cap) };
        let (written, total) = capture_process_snapshot(slice).map_err(to_status)?;
        write_out(out_written, written)?;
        write_out(out_total, total)?;
        Ok(())
    })
}

/// Resolves stem name and full executable path for `pid` into owned UTF-8 buffers.
#[unsafe(no_mangle)]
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
        let exec_owned = VnOwnedBytes::from_string(exec).map_err(to_status)?;
        write_out(
            out_info,
            VnProcessInfoOut {
                name_utf8: name_owned,
                exec_utf8: exec_owned,
            },
        )?;
        Ok(())
    })
}

/// Returns whether a UTF-8 process priority setting selects `"High"`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_process_priority_is_high_utf8(
    priority_utf8: *const u8,
    len: u32,
    out_is_high: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_is_high)?;
        let s = read_utf8(priority_utf8, len)?;
        write_out_bool(out_is_high, is_high_process_priority(s))?;
        Ok(())
    })
}

/// Returns whether the `V-Notch` HKCU Run startup registry value exists.
#[unsafe(no_mangle)]
pub extern "system" fn vn_startup_is_enabled(out_enabled: *mut u8) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_enabled)?;
        write_out_bool(out_enabled, startup_is_enabled())?;
        Ok(())
    })
}

/// Validates and updates the `V-Notch` HKCU Run startup registry entry.
#[unsafe(no_mangle)]
pub extern "system" fn vn_startup_set_enabled_utf8(
    enable: u8,
    exe_path_utf8: *const u8,
    path_len: u32,
    out_win32_err: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if enable > 1 || out_win32_err.is_null() || !out_win32_err.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        write_out(out_win32_err, 0)?;
        let wide_exe = if enable == 1 {
            let s = read_utf8(exe_path_utf8, path_len)?;
            if s.trim().is_empty() || s.contains('"') || s.as_bytes().contains(&0) {
                return Err(VnStatus::InvalidArg);
            }
            s.encode_utf16().collect::<Vec<u16>>()
        } else {
            Vec::new()
        };
        match startup_set_enabled_u16(enable != 0, &wide_exe) {
            Ok(()) => Ok(()),
            Err(win32) => {
                write_out(out_win32_err, win32)?;
                Err(VnStatus::Fail)
            }
        }
    })
}

/// Evaluates startup greeting typography rules for `lang_utf8`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_startup_greeting_policy_utf8(
    lang_utf8: *const u8,
    lang_len: u32,
    out_uses_vi: *mut u8,
    out_uses_en_handwriting: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_uses_vi)?;
        ensure_out_u8(out_uses_en_handwriting)?;
        let lang = read_utf8(lang_utf8, lang_len)?;
        write_out_bool(out_uses_vi, greeting_uses_vietnamese(lang))?;
        write_out_bool(
            out_uses_en_handwriting,
            greeting_uses_english_handwriting(lang),
        )?;
        Ok(())
    })
}

/// Classifies a UTF-8 file extension into `VnFileIconExtensionFlagsV2`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_file_icon_classify_extension_utf8(
    ext_utf8: *const u8,
    ext_len: u32,
    out_flags: *mut VnFileIconExtensionFlagsV2,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_flags)?;
        let ext = read_utf8(ext_utf8, ext_len)?;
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
#[unsafe(no_mangle)]
pub extern "system" fn vn_file_icon_parse_msc_icon_xml_utf8(
    xml_utf8: *const u8,
    xml_len: u32,
    out_res: *mut VnMscIconParseOut,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_res)?;
        let xml = read_utf8(xml_utf8, xml_len)?;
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
#[unsafe(no_mangle)]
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
        let path = read_utf8(parsed.path_utf8, parsed.path_len)?;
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

/// Injects UTF-8 text via Win32 `SendInput` `KEYEVENTF_UNICODE` key down/up pairs.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_send_unicode_text_utf8(
    text_utf8: *const u8,
    text_len: u32,
    out_sent: *mut i32,
    out_expected: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let s = read_utf8(text_utf8, text_len)?;
        if out_sent.is_null()
            || !out_sent.is_aligned()
            || out_expected.is_null()
            || !out_expected.is_aligned()
        {
            return Err(VnStatus::InvalidArg);
        }
        let units: Vec<u16> = if s.is_empty() {
            Vec::new()
        } else {
            let mut w = to_wide_null(s).map_err(to_status)?;
            let _ = w.pop();
            w
        };
        let (sent, expected) = send_unicode_text_u16(&units).map_err(to_status)?;
        write_out(out_sent, sent)?;
        write_out(out_expected, expected)?;
        Ok(())
    })
}
