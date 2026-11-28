//! Differential integration tests validating `vnotch-core::platform` against all 6 M04 golden datasets.
#![forbid(unsafe_code)]

use serde_json::Value;
use vnotch_core::platform::{
    CenteredBoundsRequest, CompactPillArbiter, CompactPillSlot, DragPositionRequest,
    DragReleaseInput, DragStepInput, ExpandedWidthFlags, GestureEndInput, GestureMoveInput,
    NavTabTokenSlice, NotchGeometryRequest, NotchPosition, NotificationDragState, PointI32,
    RectI32, RoundedRegionRequest, ScreenPositionRequest, ShellVisibilityFlags, TopEdgeZoneInput,
    TranslationClampRequest, VolumeWheelState, calc_rounded_window_region,
    calculate_centered_bounds, calculate_neighbor_offset, calculate_target_slot_hysteresis,
    can_probe_local_filesystem_path, can_probe_local_filesystem_path_u16,
    clamp_translation_placement, classify_file_icon_extension, classify_file_icon_extension_u16,
    compute_expanded_width, compute_file_icon_evict_count, compute_notch_geometry,
    compute_screen_position, compute_translation_drag_position, compute_translation_popup_limits,
    compute_translation_viewport_height, compute_zorder_burst_delays,
    eval_notification_drag_release, evaluate_gesture_end, evaluate_gesture_move,
    greeting_uses_english_handwriting, greeting_uses_vietnamese, greeting_uses_vietnamese_u16,
    is_blocked_window_class, is_blocked_window_class_u16, is_effectively_notch_visible,
    is_high_process_priority, is_high_process_priority_u16, is_in_top_edge_reveal_zone,
    is_os_reserved_hotkey, normalize_process_priority, parse_hotkey_modifiers_utf8,
    parse_hotkey_modifiers_utf16, parse_msc_icon_xml, parse_msc_icon_xml_u16, parse_unique_tokens,
    parse_unique_tokens_utf8_into, parse_unique_tokens_utf16_into, resolve_full_nav_tab_order,
    should_process_foreground_event, should_throttle_topmost_assert, step_notification_drag,
    step_volume_wheel,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const TICKS_PER_MS: i64 = 10_000;

fn jstr<'a>(val: &'a Value, key: &str) -> Result<&'a str, String> {
    val[key]
        .as_str()
        .ok_or_else(|| format!("missing string key '{key}'"))
}

fn jarr<'a>(val: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    val[key]
        .as_array()
        .ok_or_else(|| format!("missing array key '{key}'"))
}

fn jf64(val: &Value, key: &str) -> Result<f64, String> {
    val[key]
        .as_f64()
        .ok_or_else(|| format!("missing f64 key '{key}'"))
}

fn ji64(val: &Value, key: &str) -> Result<i64, String> {
    val[key]
        .as_i64()
        .ok_or_else(|| format!("missing i64 key '{key}'"))
}

fn ji32(val: &Value, key: &str) -> Result<i32, String> {
    ji64(val, key).and_then(|v| i32::try_from(v).map_err(|_| format!("out-of-range i32 '{key}'")))
}

fn ju32(val: &Value, key: &str) -> Result<u32, String> {
    val[key]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| format!("missing u32 key '{key}'"))
}

fn jbool(val: &Value, key: &str) -> Result<bool, String> {
    val[key]
        .as_bool()
        .ok_or_else(|| format!("missing bool key '{key}'"))
}

fn assert_near(actual: f64, expected: f64, tol: f64, label: &str) {
    let diff = (actual - expected).abs();
    assert!(
        diff <= tol,
        "{label}: expected {expected}, got {actual} (diff {diff})"
    );
}

fn parse_slot(name: &str) -> Result<CompactPillSlot, String> {
    match name {
        "None" => Ok(CompactPillSlot::None),
        "Clipboard" => Ok(CompactPillSlot::Clipboard),
        "Volume" => Ok(CompactPillSlot::Volume),
        "Bluetooth" => Ok(CompactPillSlot::Bluetooth),
        "Charging" => Ok(CompactPillSlot::Charging),
        "Greeting" => Ok(CompactPillSlot::Greeting),
        other => Err(format!("unknown slot '{other}'")),
    }
}

fn verify_screen_and_clamp(doc: &Value) -> TestResult {
    for item in jarr(doc, "windowScreenGeometry")? {
        let pos = compute_screen_position(ScreenPositionRequest {
            origin_x: jf64(item, "originX")?,
            origin_y: jf64(item, "originY")?,
            local_x: jf64(item, "localX")?,
            local_y: jf64(item, "localY")?,
            dpi_scale_x: jf64(item, "dpiScaleX")?,
            dpi_scale_y: jf64(item, "dpiScaleY")?,
        });
        assert_near(pos.x, jf64(item, "expectedX")?, 1e-12, "screenGeo.x");
        assert_near(pos.y, jf64(item, "expectedY")?, 1e-12, "screenGeo.y");
        assert_eq!(pos.is_finite, jbool(item, "expectedFinite")?);
    }
    for item in jarr(doc, "translationClampPlacement")? {
        let (x, y) = clamp_translation_placement(TranslationClampRequest {
            sel_left: jf64(item, "selLeft")?,
            sel_top: jf64(item, "selTop")?,
            sel_bottom: jf64(item, "selBottom")?,
            work_left: jf64(item, "workLeft")?,
            work_top: jf64(item, "workTop")?,
            work_right: jf64(item, "workRight")?,
            work_bottom: jf64(item, "workBottom")?,
            width: jf64(item, "width")?,
            height: jf64(item, "height")?,
        });
        assert_near(x, jf64(item, "expectedX")?, 1e-12, "clamp.x");
        assert_near(y, jf64(item, "expectedY")?, 1e-12, "clamp.y");
    }
    Ok(())
}

fn verify_region_and_popup_math(doc: &Value) -> TestResult {
    for item in jarr(doc, "roundedWindowRegion")? {
        let r = calc_rounded_window_region(RoundedRegionRequest {
            width_dip: jf64(item, "widthDip")?,
            height_dip: jf64(item, "heightDip")?,
            margin_dip: jf64(item, "marginDip")?,
            corner_radius_dip: jf64(item, "cornerRadiusDip")?,
            dpi_scale: jf64(item, "dpiScale")?,
        });
        assert_eq!(r.left, ji32(item, "left")?);
        assert_eq!(r.top, ji32(item, "top")?);
        assert_eq!(r.right, ji32(item, "right")?);
        assert_eq!(r.bottom, ji32(item, "bottom")?);
        assert_eq!(r.corner_diameter, ji32(item, "cornerDiameter")?);
    }
    for item in jarr(doc, "translationPopupLimits")? {
        let (max_h, panel_max_h) =
            compute_translation_popup_limits(jf64(item, "workHeight")?, jf64(item, "dpiScaleY")?)?;
        assert_near(max_h, jf64(item, "maxHeight")?, 1e-12, "maxHeight");
        assert_near(
            panel_max_h,
            jf64(item, "panelMaxHeight")?,
            1e-12,
            "panelMax",
        );
    }
    Ok(())
}

fn verify_viewport_and_drag_math(doc: &Value) -> TestResult {
    for item in jarr(doc, "translationViewportHeight")? {
        let (h, changed) = compute_translation_viewport_height(
            jf64(item, "panelMaxHeight")?,
            jf64(item, "chromeHeight")?,
            jf64(item, "currentMaxHeight")?,
        )?;
        assert_near(h, jf64(item, "expectedHeight")?, 1e-12, "vpHeight");
        assert_eq!(changed, jbool(item, "expectedChanged")?);
    }
    for item in jarr(doc, "translationDragPosition")? {
        let (dx, dy) = compute_translation_drag_position(DragPositionRequest {
            origin_x: jf64(item, "originX")?,
            origin_y: jf64(item, "originY")?,
            start_x: jf64(item, "startX")?,
            start_y: jf64(item, "startY")?,
            screen_x: jf64(item, "screenX")?,
            screen_y: jf64(item, "screenY")?,
        })?;
        assert_eq!(dx, ji32(item, "expectedX")?);
        assert_eq!(dy, ji32(item, "expectedY")?);
    }
    Ok(())
}

fn verify_notch_and_overlay_bounds(doc: &Value) -> TestResult {
    for item in jarr(doc, "notchPosition")? {
        let screen = RectI32 {
            left: ji32(item, "screenX")?,
            top: ji32(item, "screenY")?,
            width: ji32(item, "screenW")?,
            height: ji32(item, "screenH")?,
        };
        let pos = NotchPosition {
            x_fraction: jf64(item, "xFraction")?,
            y_fraction: jf64(item, "yFraction")?,
        };
        let resolved = pos.resolve(screen, ji32(item, "notchW")?, ji32(item, "notchH")?)?;
        assert_eq!(
            resolved,
            PointI32 {
                x: ji32(item, "expectedX")?,
                y: ji32(item, "expectedY")?
            }
        );
    }
    for item in jarr(doc, "overlayCenteredBounds")? {
        let (x, w, h) = calculate_centered_bounds(CenteredBoundsRequest {
            screen_left: ji32(item, "screenLeft")?,
            screen_width: ji32(item, "screenWidth")?,
            width_dip: jf64(item, "widthDip")?,
            height_dip: jf64(item, "heightDip")?,
            dpi_scale: jf64(item, "dpiScale")?,
        });
        assert_eq!(x, ji32(item, "expectedX")?);
        assert_eq!(w, ji32(item, "expectedWidth")?);
        assert_eq!(h, ji32(item, "expectedHeight")?);
    }
    Ok(())
}

#[test]
fn golden_window_placement_and_geometry() -> TestResult {
    let raw =
        include_str!("../../../../Tests/golden/m04-platform-shell/window-placement-geometry.json");
    let doc: Value = serde_json::from_str(raw)?;
    verify_screen_and_clamp(&doc)?;
    verify_region_and_popup_math(&doc)?;
    verify_viewport_and_drag_math(&doc)?;
    verify_notch_and_overlay_bounds(&doc)?;
    for item in jarr(&doc, "notchManagerGeometry")? {
        let g = compute_notch_geometry(NotchGeometryRequest {
            screen_left: ji32(item, "screenLeft")?,
            screen_top: ji32(item, "screenTop")?,
            screen_width: ji32(item, "screenWidth")?,
            settings_width: jf64(item, "settingsWidth")?,
            settings_height: jf64(item, "settingsHeight")?,
            scale: jf64(item, "scale")?,
            margin: jf64(item, "margin")?,
        });
        assert_near(g.notch_left, jf64(item, "notchLeft")?, 1e-12, "notchLeft");
        assert_near(g.safe_width, jf64(item, "safeWidth")?, 1e-12, "safeWidth");
        assert_near(g.safe_height, jf64(item, "safeHeight")?, 1e-12, "safeH");
    }
    Ok(())
}

fn verify_nav_hysteresis_and_offsets(doc: &Value) -> TestResult {
    for item in jarr(doc, "hysteresisCases")? {
        let slot = calculate_target_slot_hysteresis(
            ji32(item, "currentTarget")?,
            jf64(item, "visualPos")?,
            jf64(item, "pitch")?,
            ji32(item, "totalSlots")?,
        )?;
        assert_eq!(slot, ji32(item, "expectedSlot")?);
    }
    for item in jarr(doc, "neighborOffsetCases")? {
        let off = calculate_neighbor_offset(
            ji32(item, "index")?,
            ji32(item, "initialSlot")?,
            ji32(item, "targetSlot")?,
            jf64(item, "pitch")?,
        )?;
        assert_near(off, jf64(item, "expectedOffset")?, 1e-12, "neighborOffset");
    }
    Ok(())
}

fn verify_nav_tokens(doc: &Value) -> TestResult {
    for item in jarr(doc, "parseUniqueTokenCases")? {
        let raw_s = jstr(item, "raw")?;
        let expected: Vec<&str> = jarr(item, "expected")?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(parse_unique_tokens(raw_s), expected);
        let mut u8_slices = [NavTabTokenSlice::default(); 32];
        let n8 = parse_unique_tokens_utf8_into(raw_s, &mut u8_slices)?;
        let actual8: Vec<&str> = u8_slices[..n8]
            .iter()
            .map(|s| &raw_s[s.offset..s.offset + s.length])
            .collect();
        assert_eq!(actual8, expected);
        let raw_u16: Vec<u16> = raw_s.encode_utf16().collect();
        let mut u16_slices = [NavTabTokenSlice::default(); 32];
        let n16 = parse_unique_tokens_utf16_into(&raw_u16, &mut u16_slices)?;
        let actual16: Vec<String> = u16_slices[..n16]
            .iter()
            .map(|s| String::from_utf16_lossy(&raw_u16[s.offset..s.offset + s.length]))
            .collect();
        assert_eq!(actual16, expected);
    }
    Ok(())
}

#[test]
fn golden_nav_tab_ordering() -> TestResult {
    let raw = include_str!("../../../../Tests/golden/m04-platform-shell/nav-tab-ordering.json");
    let doc: Value = serde_json::from_str(raw)?;
    verify_nav_hysteresis_and_offsets(&doc)?;
    verify_nav_tokens(&doc)?;
    for item in jarr(&doc, "resolveFullOrderCases")? {
        let raw_order = item["rawOrder"].as_str();
        let expected: Vec<&str> = jarr(item, "expected")?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(resolve_full_nav_tab_order(raw_order, None), expected);
    }
    Ok(())
}

fn step_arbiter_golden(arb: &mut CompactPillArbiter, step: &Value) -> TestResult {
    match jstr(step, "op")? {
        "tryAcquire" => {
            let res = arb.try_acquire(parse_slot(jstr(step, "slot")?)?);
            assert_eq!(res.won, jbool(step, "expectedWon")?);
            assert_eq!(res.preempted, parse_slot(jstr(step, "expectedPreempted")?)?);
            assert_eq!(res.token, ji32(step, "expectedToken")?);
        }
        "release" => arb.release(ji32(step, "token")?),
        "forceClear" => arb.force_clear(),
        "canRestoreMedia" => {
            assert_eq!(
                arb.can_restore_media(ji64(step, "revision")?),
                jbool(step, "expectedCanRestore")?
            );
            return Ok(());
        }
        other => return Err(format!("unknown arbiter op '{other}'").into()),
    }
    assert_eq!(
        arb.active_slot(),
        parse_slot(jstr(step, "expectedActiveSlot")?)?
    );
    assert_eq!(arb.active_token(), ji32(step, "expectedActiveToken")?);
    assert_eq!(arb.revision(), ji64(step, "expectedRevision")?);
    Ok(())
}

#[test]
fn golden_compact_pill_arbiter() -> TestResult {
    let raw = include_str!("../../../../Tests/golden/m04-platform-shell/compact-pill-arbiter.json");
    let doc: Value = serde_json::from_str(raw)?;
    for seq in jarr(&doc, "sequences")? {
        let mut arb = CompactPillArbiter::new();
        for step in jarr(seq, "steps")? {
            step_arbiter_golden(&mut arb, step)?;
        }
    }
    Ok(())
}

fn verify_gestures(doc: &Value) -> TestResult {
    for item in jarr(doc, "gestureMoveCases")? {
        let res = evaluate_gesture_move(GestureMoveInput {
            start_x: jf64(item, "startX")?,
            start_y: jf64(item, "startY")?,
            current_x: jf64(item, "currentX")?,
            current_y: jf64(item, "currentY")?,
            elapsed_ms: jf64(item, "elapsedMs")?,
        });
        assert_near(res.dx, jf64(item, "expectedDx")?, 1e-12, "gesture.dx");
        assert_near(res.dy, jf64(item, "expectedDy")?, 1e-12, "gesture.dy");
        assert_eq!(res.kind as i32, ji32(item, "expectedKind")?);
    }
    for item in jarr(doc, "gestureEndCases")? {
        let res = evaluate_gesture_end(GestureEndInput {
            start_x: jf64(item, "startX")?,
            start_y: jf64(item, "startY")?,
            end_x: jf64(item, "endX")?,
            end_y: jf64(item, "endY")?,
            elapsed_tap_ms: jf64(item, "elapsedTapMs")?,
        });
        assert_eq!(res.is_tap, jbool(item, "expectedIsTap")?);
        assert_eq!(res.is_double_tap, jbool(item, "expectedIsDoubleTap")?);
    }
    Ok(())
}

fn verify_notification_drag(doc: &Value) -> TestResult {
    let mut drag_state = NotificationDragState {
        last_x: 100.0,
        last_y: 100.0,
        last_timestamp: 90,
        ..Default::default()
    };
    for item in jarr(doc, "notificationDragSteps")? {
        let out = step_notification_drag(
            &mut drag_state,
            DragStepInput {
                point_x: jf64(item, "pointX")?,
                point_y: jf64(item, "pointY")?,
                origin_x: jf64(item, "originX")?,
                origin_y: jf64(item, "originY")?,
                timestamp: ji64(item, "timestamp")?,
            },
        );
        assert_eq!(out.moved, jbool(item, "expectedMoved")?);
        assert_eq!(out.started_dragging, jbool(item, "expectedStarted")?);
        assert_near(out.translate_x, jf64(item, "expectedTx")?, 1e-10, "drag.tx");
        assert_near(out.translate_y, jf64(item, "expectedTy")?, 1e-10, "drag.ty");
        assert_near(
            out.opacity,
            jf64(item, "expectedOpacity")?,
            1e-10,
            "opacity",
        );
        assert_eq!(drag_state.is_dragging, jbool(item, "expectedDragging")?);
    }
    verify_notification_drag_releases(doc)
}

fn verify_notification_drag_releases(doc: &Value) -> TestResult {
    for item in jarr(doc, "notificationDragReleases")? {
        let out = eval_notification_drag_release(DragReleaseInput {
            point_x: jf64(item, "pointX")?,
            origin_x: jf64(item, "originX")?,
            last_timestamp: ji64(item, "lastTimestamp")?,
            timestamp: ji64(item, "timestamp")?,
            velocity: jf64(item, "velocity")?,
            is_dragging: jbool(item, "isDragging")?,
        });
        assert_eq!(out.dismiss, jbool(item, "expectedDismiss")?);
        assert_eq!(out.dismiss_direction, ji32(item, "expectedDir")?);
        assert_eq!(out.is_click, jbool(item, "expectedIsClick")?);
    }
    Ok(())
}

fn verify_wheel_and_hotkeys(doc: &Value) -> TestResult {
    let mut wheel = VolumeWheelState::default();
    for item in jarr(doc, "volumeWheelSequence")? {
        wheel.suppress_until_utc_ticks = ji64(item, "suppressUntilMs")? * TICKS_PER_MS;
        let out = step_volume_wheel(
            &mut wheel,
            ji32(item, "rawDelta")?,
            ji64(item, "nowMs")? * TICKS_PER_MS,
            jbool(item, "indicatorActive")?,
        );
        assert_eq!(out.volume_delta, ji32(item, "expectedDelta")?);
        assert_eq!(out.accepted, jbool(item, "expectedAccepted")?);
        assert_eq!(out.suppressed, jbool(item, "expectedSuppressed")?);
        assert_eq!(wheel.is_wheel_active, jbool(item, "expectedWheelActive")?);
    }
    for item in jarr(doc, "hotkeyParseCases")? {
        let text = jstr(item, "text")?;
        let p8 = parse_hotkey_modifiers_utf8(text);
        let p16 = parse_hotkey_modifiers_utf16(&text.encode_utf16().collect::<Vec<_>>());
        let expected_valid = jbool(item, "expectedValid")?;
        assert_eq!(p8.valid, expected_valid);
        assert_eq!(p16.valid, expected_valid);
        if expected_valid {
            assert_eq!(p8.modifiers, ju32(item, "expectedModifiers")?);
            assert_eq!(
                &text[p8.key_start..p8.key_start + p8.key_len],
                jstr(item, "expectedKey")?
            );
        }
    }
    Ok(())
}

#[test]
fn golden_gesture_drag_wheel_hotkey_hover() -> TestResult {
    let raw = include_str!(
        "../../../../Tests/golden/m04-platform-shell/gesture-drag-wheel-hotkey-hover.json"
    );
    let doc: Value = serde_json::from_str(raw)?;
    verify_gestures(&doc)?;
    verify_notification_drag(&doc)?;
    verify_wheel_and_hotkeys(&doc)?;
    for item in jarr(&doc, "hotkeyOsReservedCases")? {
        assert_eq!(
            is_os_reserved_hotkey(ju32(item, "modifiers")?, ju32(item, "vk")?),
            jbool(item, "expectedReserved")?
        );
    }
    for item in jarr(&doc, "hoverTopEdgeCases")? {
        let in_zone = is_in_top_edge_reveal_zone(TopEdgeZoneInput {
            notch_left: jf64(item, "notchLeft")?,
            notch_top: jf64(item, "notchTop")?,
            notch_width: jf64(item, "notchWidth")?,
            notch_height: jf64(item, "notchHeight")?,
            hover_zone_margin: ji32(item, "margin")?,
            px: jf64(item, "px")?,
            py: jf64(item, "py")?,
        });
        assert_eq!(in_zone, jbool(item, "expectedInZone")?);
    }
    Ok(())
}

fn verify_greeting_and_shell(doc: &Value) -> TestResult {
    for item in jarr(doc, "greetingLanguageCases")? {
        let lang = item["language"].as_str().unwrap_or("");
        let exp_vi = jbool(item, "usesVietnamese")?;
        assert_eq!(greeting_uses_vietnamese(lang), exp_vi);
        assert_eq!(
            greeting_uses_vietnamese_u16(&lang.encode_utf16().collect::<Vec<_>>()),
            exp_vi
        );
        assert_eq!(
            greeting_uses_english_handwriting(lang),
            jbool(item, "usesEnglishHandwriting")?
        );
    }
    for item in jarr(doc, "notchShellVisibilityCases")? {
        assert_eq!(
            is_effectively_notch_visible(ShellVisibilityFlags {
                is_notch_visible: jbool(item, "isNotchVisible")?,
                is_hidden_by_fullscreen: jbool(item, "isHiddenByFullscreen")?,
                is_hidden_by_idle: jbool(item, "isHiddenByIdle")?,
            }),
            jbool(item, "expected")?
        );
    }
    for item in jarr(doc, "notchShellExpandedWidthCases")? {
        let w = compute_expanded_width(ExpandedWidthFlags {
            is_no_widget_mode: jbool(item, "isNoWidgetMode")?,
            is_lyrics_active: jbool(item, "isLyricsActive")?,
            is_music_expanded: jbool(item, "isMusicExpanded")?,
        });
        assert_near(w, jf64(item, "expectedWidth")?, 1e-12, "expandedWidth");
    }
    Ok(())
}

fn verify_zorder_and_blocked_classes(doc: &Value) -> TestResult {
    for item in jarr(doc, "zOrderThrottleCases")? {
        let t = should_throttle_topmost_assert(
            jbool(item, "force")?,
            ji64(item, "nowTick")?,
            ji64(item, "lastTick")?,
            ji64(item, "throttleMs")?,
        );
        assert_eq!(t, jbool(item, "expectedThrottle")?);
    }
    for item in jarr(doc, "zOrderBurstCases")? {
        let (first, rem) =
            compute_zorder_burst_delays(ji64(item, "durationMs")?, jbool(item, "aggressive")?);
        assert_eq!(first, ji64(item, "expectedFirstMs")?);
        assert_eq!(rem, ji64(item, "expectedRemainingMs")?);
    }
    for item in jarr(doc, "zOrderForegroundCases")? {
        assert_eq!(
            should_process_foreground_event(
                ju32(item, "eventType")?,
                ji64(item, "hwnd")?,
                ji64(item, "selfHwnd")?
            ),
            jbool(item, "expectedProcess")?
        );
    }
    for item in jarr(doc, "fullscreenBlockedClassCases")? {
        let cls = jstr(item, "className")?;
        let exp = jbool(item, "expectedBlocked")?;
        assert_eq!(is_blocked_window_class(cls), exp);
        assert_eq!(
            is_blocked_window_class_u16(&cls.encode_utf16().collect::<Vec<_>>()),
            exp
        );
    }
    Ok(())
}

#[test]
fn golden_startup_greeting_shell_state_zorder_fullscreen() -> TestResult {
    let raw = include_str!(
        "../../../../Tests/golden/m04-platform-shell/startup-greeting-shell-state.json"
    );
    let doc: Value = serde_json::from_str(raw)?;
    verify_greeting_and_shell(&doc)?;
    verify_zorder_and_blocked_classes(&doc)
}

fn verify_priority_and_paths(doc: &Value) -> TestResult {
    for item in jarr(doc, "processPriorityCases")? {
        let input = item["input"].as_str();
        assert_eq!(
            normalize_process_priority(input),
            jstr(item, "expectedNormalized")?
        );
        let exp = jbool(item, "expectedIsHigh")?;
        assert_eq!(is_high_process_priority(input.unwrap_or("")), exp);
        let u16_in: Vec<u16> = input.unwrap_or("").encode_utf16().collect();
        assert_eq!(is_high_process_priority_u16(&u16_in), exp);
    }
    for item in jarr(doc, "fileIconLocalProbeCases")? {
        let path = item["path"].as_str().unwrap_or("");
        let exp = jbool(item, "expectedCanProbe")?;
        assert_eq!(can_probe_local_filesystem_path(path), exp);
        assert_eq!(
            can_probe_local_filesystem_path_u16(&path.encode_utf16().collect::<Vec<_>>()),
            exp
        );
    }
    Ok(())
}

fn verify_icon_extensions_and_msc(doc: &Value) -> TestResult {
    for item in jarr(doc, "fileIconExtCases")? {
        let ext = jstr(item, "ext")?;
        let f8 = classify_file_icon_extension(ext);
        let f16 = classify_file_icon_extension_u16(&ext.encode_utf16().collect::<Vec<_>>());
        assert_eq!(f8, f16);
        assert_eq!(f8.is_image(), jbool(item, "isImage")?);
        assert_eq!(f8.is_video(), jbool(item, "isVideo")?);
        assert_eq!(f8.is_svg(), jbool(item, "isSvg")?);
        assert_eq!(f8.is_exe_or_lnk(), jbool(item, "isExeOrLnk")?);
        assert_eq!(f8.is_msc(), jbool(item, "isMsc")?);
        assert_eq!(f8.is_lnk(), jbool(item, "isLnk")?);
    }
    for item in jarr(doc, "fileIconMscXmlCases")? {
        let xml = jstr(item, "xml")?;
        let r8 = parse_msc_icon_xml(xml);
        let u16_xml: Vec<u16> = xml.encode_utf16().collect();
        let r16 = parse_msc_icon_xml_u16(&u16_xml);
        let matched = jbool(item, "matched")?;
        assert_eq!(r8.matched, matched);
        assert_eq!(r16.matched, matched);
        if matched {
            assert_eq!(r8.index, ji32(item, "index")?);
            assert_eq!(
                &xml[r8.file_start..r8.file_start + r8.file_len],
                jstr(item, "file")?
            );
            assert_eq!(
                String::from_utf16_lossy(&u16_xml[r16.file_start..r16.file_start + r16.file_len]),
                jstr(item, "file")?
            );
        }
    }
    Ok(())
}

#[test]
fn golden_path_process_priority_and_file_icon_rules() -> TestResult {
    let raw = include_str!(
        "../../../../Tests/golden/m04-platform-shell/path-process-priority-rules.json"
    );
    let doc: Value = serde_json::from_str(raw)?;
    verify_priority_and_paths(&doc)?;
    verify_icon_extensions_and_msc(&doc)?;
    for item in jarr(&doc, "fileIconEvictCases")? {
        assert_eq!(
            compute_file_icon_evict_count(ji32(item, "currentCount")?, ji32(item, "maxCacheSize")?),
            ji32(item, "expectedRemoveCount")?
        );
    }
    Ok(())
}
