//! Differential integration tests validating `vnotch-core` M05 modules against all 6 golden datasets.
#![forbid(unsafe_code)]

use std::path::PathBuf;

use serde_json::Value;
use vnotch_core::ai_usage::{
    AiAccountUsage, AiQuotaAlert, AiQuotaNotificationsTracker, AiQuotaWindow, AiUsagePollPolicy,
    AiUsageState, WindowVisualInput, build_claude_bridge_command_utf8, compute_window_visual,
    parse_claude_usage, parse_codex_usage, unix_sec_to_utc_ticks,
};
use vnotch_core::notify::{
    BannerMetricsInput, BgraImageView, NotificationEvalInput, SeenNotificationRing,
    compute_banner_metrics, compute_icon_crop_bounds, extract_initials,
};
use vnotch_core::power::{
    BatterySnapshot, BluetoothBatteryDevice, CountdownEngine, NtBatteryStateInput,
    SYSTEM_BATTERY_DEVICE_ID, SystemPowerStatusInput, TICKS_PER_SECOND, WeatherAction,
    WeatherActiveFlags, WeatherSettingsInput, apply_nt_battery_state, apply_system_power_status,
    clean_city, decide_weather_settings_change, describe_weather_code,
    detect_bluetooth_device_type, extract_bluetooth_name_start_utf8, format_remaining_ticks,
    parse_bluetooth_battery_percentage, round_temperature, select_battery_source,
    weather_localization_key,
};
use vnotch_core::privacy::{
    ActiveAppItem, MICROPHONE_HOLD_TICKS, MICROPHONE_SIGNAL_THRESHOLD, MicGatePresence,
    MicrophoneActivityGate, bandicam_is_supported_output_path, ffmpeg_is_screen_capture_command,
    has_min_active_duration, is_capture_overlay, is_ignored_mic_process, merge_active_apps,
    normalize_app_name_slice_utf8,
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn load_golden(file_name: &str) -> TestResult<Value> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../Tests/golden/m05-power-privacy-notify")
        .join(file_name);
    let raw = std::fs::read_to_string(path)?;
    Ok(serde_json::from_str(&raw)?)
}

fn jarr<'a>(v: &'a Value, k: &str) -> TestResult<&'a [Value]> {
    Ok(v[k]
        .as_array()
        .ok_or_else(|| format!("missing array {k}"))?
        .as_slice())
}

fn jstr<'a>(v: &'a Value, k: &str) -> TestResult<&'a str> {
    Ok(v[k].as_str().ok_or_else(|| format!("missing str {k}"))?)
}

fn jbool(v: &Value, k: &str) -> TestResult<bool> {
    Ok(v[k].as_bool().ok_or_else(|| format!("missing bool {k}"))?)
}

fn ji64(v: &Value, k: &str) -> TestResult<i64> {
    Ok(v[k].as_i64().ok_or_else(|| format!("missing i64 {k}"))?)
}

fn ju64(v: &Value, k: &str) -> TestResult<u64> {
    Ok(v[k].as_u64().ok_or_else(|| format!("missing u64 {k}"))?)
}

fn jf64(v: &Value, k: &str) -> TestResult<f64> {
    Ok(v[k].as_f64().ok_or_else(|| format!("missing f64 {k}"))?)
}

fn ji32(v: &Value, k: &str) -> TestResult<i32> {
    Ok(i32::try_from(ji64(v, k)?)?)
}

fn ju8(v: &Value, k: &str) -> TestResult<u8> {
    Ok(u8::try_from(ju64(v, k)?)?)
}

fn ju32(v: &Value, k: &str) -> TestResult<u32> {
    Ok(u32::try_from(ju64(v, k)?)?)
}

fn check_battery_formatting(root: &Value) -> TestResult {
    for item in jarr(root, "batteryInfoFormattingCases")? {
        let snap = BatterySnapshot {
            has_battery: jbool(item, "hasBattery")?,
            is_plugged_in: jbool(item, "isPluggedIn")?,
            is_charging: jbool(item, "isCharging")?,
            percentage: ji32(item, "percentage")?,
            ..BatterySnapshot::default()
        };
        assert_eq!(
            snap.is_fully_charged(),
            jbool(item, "expectedIsFullyCharged")?
        );
        assert_eq!(
            snap.is_power_connected(),
            jbool(item, "expectedIsPowerConnected")?
        );
        assert!((snap.fill_ratio() - jf64(item, "expectedFillRatio")?).abs() < 1e-6);
        assert_eq!(snap.battery_icon(), jstr(item, "expectedIcon")?);
        assert_eq!(snap.percentage_text(), jstr(item, "expectedText")?);
    }
    Ok(())
}

fn check_system_power_status(root: &Value) -> TestResult {
    for item in jarr(root, "systemPowerStatusCases")? {
        let mut snap = BatterySnapshot::default();
        apply_system_power_status(
            SystemPowerStatusInput {
                ac_line_status: ju8(item, "acLineStatus")?,
                battery_flag: ju8(item, "batteryFlag")?,
                battery_life_percent: ju8(item, "batteryLifePercent")?,
                system_status_flag: ju8(item, "systemStatusFlag")?,
                battery_life_time: ji32(item, "batteryLifeTime")?,
                battery_full_life_time: -1,
            },
            &mut snap,
        );
        assert_eq!(snap.has_battery, jbool(item, "expectedHasBattery")?);
        assert_eq!(snap.percentage, ji32(item, "expectedPercentage")?);
        assert_eq!(snap.is_plugged_in, jbool(item, "expectedIsPluggedIn")?);
        assert_eq!(snap.is_charging, jbool(item, "expectedIsCharging")?);
        assert_eq!(
            snap.is_battery_saver,
            jbool(item, "expectedIsBatterySaver")?
        );
        assert_eq!(
            snap.remaining_minutes,
            ji32(item, "expectedRemainingMinutes")?
        );
    }
    Ok(())
}

fn check_nt_battery_state(root: &Value) -> TestResult {
    for item in jarr(root, "ntBatteryStateCases")? {
        let mut snap = BatterySnapshot {
            has_battery: jbool(item, "initialHasBattery")?,
            percentage: ji32(item, "initialPercentage")?,
            remaining_minutes: ji32(item, "initialRemainingMinutes")?,
            ..BatterySnapshot::default()
        };
        apply_nt_battery_state(
            NtBatteryStateInput {
                ac_on_line: jbool(item, "acOnLine")?,
                battery_present: jbool(item, "batteryPresent")?,
                charging: jbool(item, "charging")?,
                max_capacity: ju32(item, "maxCapacity")?,
                remaining_capacity: ju32(item, "remainingCapacity")?,
                rate: ji32(item, "rate")?,
                estimated_time: 0,
            },
            &mut snap,
        );
        assert_eq!(snap.has_battery, jbool(item, "expectedHasBattery")?);
        assert_eq!(snap.percentage, ji32(item, "expectedPercentage")?);
        assert_eq!(snap.is_plugged_in, jbool(item, "expectedIsPluggedIn")?);
        assert_eq!(snap.is_charging, jbool(item, "expectedIsCharging")?);
        assert_eq!(
            snap.remaining_minutes,
            ji32(item, "expectedRemainingMinutes")?
        );
        assert!((snap.power_watts - jf64(item, "expectedPowerWatts")?).abs() < 1e-6);
        assert_eq!(snap.has_power_rate, jbool(item, "expectedHasPowerRate")?);
    }
    Ok(())
}

fn sample_bt_devices() -> [BluetoothBatteryDevice; 4] {
    [
        BluetoothBatteryDevice {
            id: "bt-offline".to_owned(),
            name: "AirPods Pro".to_owned(),
            percentage: 95,
            is_connected: false,
        },
        BluetoothBatteryDevice {
            id: "bt-invalid".to_owned(),
            name: "Bad Reading".to_owned(),
            percentage: 101,
            is_connected: true,
        },
        BluetoothBatteryDevice {
            id: "bt-headset".to_owned(),
            name: "WH-1000XM5".to_owned(),
            percentage: 72,
            is_connected: true,
        },
        BluetoothBatteryDevice {
            id: "bt-mouse".to_owned(),
            name: "MX Master 3S".to_owned(),
            percentage: 40,
            is_connected: true,
        },
    ]
}

fn check_select_source(root: &Value) -> TestResult {
    let system = BatterySnapshot {
        device_id: SYSTEM_BATTERY_DEVICE_ID.to_owned(),
        device_name: "System".to_owned(),
        percentage: 88,
        has_battery: true,
        is_battery_saver: true,
        ..BatterySnapshot::default()
    };
    let bt_devices = sample_bt_devices();
    for item in jarr(root, "selectSourceCases")? {
        let selected = select_battery_source(&system, jstr(item, "deviceId")?, &bt_devices);
        assert_eq!(selected.device_id, jstr(item, "expectedDeviceId")?);
        assert_eq!(selected.device_name, jstr(item, "expectedDeviceName")?);
        assert_eq!(selected.percentage, ji32(item, "expectedPercentage")?);
        assert_eq!(selected.has_battery, jbool(item, "expectedHasBattery")?);
        assert_eq!(
            selected.is_battery_saver,
            jbool(item, "expectedIsBatterySaver")?
        );
    }
    Ok(())
}

fn check_bluetooth_helpers(root: &Value) -> TestResult {
    for item in jarr(root, "btParsePercentageCases")? {
        let bytes: Vec<u8> = jarr(item, "bytes")?
            .iter()
            .map(|e| -> TestResult<u8> { Ok(u8::try_from(e.as_u64().ok_or("byte u64")?)?) })
            .collect::<TestResult<Vec<u8>>>()?;
        assert_eq!(
            parse_bluetooth_battery_percentage(&bytes),
            ji32(item, "expected")?
        );
    }
    for item in jarr(root, "btDeviceTypeCases")? {
        assert_eq!(
            i64::from(detect_bluetooth_device_type(jstr(item, "name")?) as i32),
            ji64(item, "expectedType")?
        );
    }
    for item in jarr(root, "btExtractNameStartCases")? {
        let start = i64::try_from(extract_bluetooth_name_start_utf8(jstr(item, "id")?))?;
        assert_eq!(start, ji64(item, "expectedStart")?);
    }
    Ok(())
}

#[test]
fn battery_and_bluetooth_golden_differential() -> TestResult {
    let root = load_golden("battery-and-bluetooth.json")?;
    check_battery_formatting(&root)?;
    check_system_power_status(&root)?;
    check_nt_battery_state(&root)?;
    check_select_source(&root)?;
    check_bluetooth_helpers(&root)
}

fn check_privacy_path_and_process_cases(root: &Value) -> TestResult {
    for item in jarr(root, "bandicamPathCases")? {
        assert_eq!(
            bandicam_is_supported_output_path(jstr(item, "path")?),
            jbool(item, "expected")?
        );
    }
    for item in jarr(root, "ffmpegCommandCases")? {
        assert_eq!(
            ffmpeg_is_screen_capture_command(jstr(item, "command")?),
            jbool(item, "expected")?
        );
    }
    for item in jarr(root, "ignoredMicProcessCases")? {
        assert_eq!(
            is_ignored_mic_process(jstr(item, "name")?),
            jbool(item, "expected")?
        );
    }
    for item in jarr(root, "captureOverlayCases")? {
        assert_eq!(
            is_capture_overlay(
                jstr(item, "className")?,
                jstr(item, "processName")?,
                jbool(item, "borderlessFullscreen")?,
            ),
            jbool(item, "expected")?
        );
    }
    Ok(())
}

fn check_privacy_slice_duration_and_gate(root: &Value) -> TestResult {
    for item in jarr(root, "normalizeAppNameSliceCases")? {
        let raw = jstr(item, "raw")?;
        let (start, len) = normalize_app_name_slice_utf8(raw);
        assert_eq!(&raw[start..start + len], jstr(item, "expected")?);
    }
    for item in jarr(root, "minActiveDurationCases")? {
        assert_eq!(
            has_min_active_duration(
                ji64(item, "startFileTime")?,
                ji64(item, "utcNowTicks")?,
                ji64(item, "minimumTicks")?,
            ),
            jbool(item, "expected")?
        );
    }
    let mut gate = MicrophoneActivityGate::new(MICROPHONE_SIGNAL_THRESHOLD, MICROPHONE_HOLD_TICKS);
    let base_ticks = 639_000_000_000_000_000i64;
    for step in jarr(root, "micGateSequence")? {
        let delta_ticks = ji64(step, "deltaMs")? * 10_000;
        let presence = if jbool(step, "hasCandidate")? && jbool(step, "hasActiveSession")? {
            MicGatePresence::ActiveCandidate
        } else {
            MicGatePresence::Inactive
        };
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Golden normalized peak ratio fits f32"
        )]
        let peak = jf64(step, "peakLevel")? as f32;
        assert_eq!(
            gate.evaluate(presence, peak, base_ticks + delta_ticks),
            jbool(step, "expectedActive")?
        );
    }
    Ok(())
}

fn parse_active_items(arr: &[Value]) -> TestResult<Vec<ActiveAppItem<'_>>> {
    arr.iter()
        .map(|e| {
            Ok(ActiveAppItem {
                name: jstr(e, "name")?,
                last_start_file_time: ji64(e, "fileTime")?,
            })
        })
        .collect()
}

fn parse_usize_list(arr: &[Value]) -> TestResult<Vec<usize>> {
    arr.iter()
        .map(|e| Ok(usize::try_from(e.as_u64().ok_or("usize")?)?))
        .collect()
}

#[test]
fn privacy_and_recorders_golden_differential() -> TestResult {
    let root = load_golden("privacy-and-recorders.json")?;
    check_privacy_path_and_process_cases(&root)?;
    check_privacy_slice_duration_and_gate(&root)?;

    let merge_obj = &root["mergeActiveAppsCases"];
    let unsorted = parse_active_items(jarr(merge_obj, "unsortedDedupLatest")?)?;
    let expected_unsorted = parse_usize_list(jarr(merge_obj, "expectedUnsortedIndices")?)?;
    assert_eq!(merge_active_apps(&unsorted, false), expected_unsorted);

    let sorted = parse_active_items(jarr(merge_obj, "sortedByName")?)?;
    let expected_sorted = parse_usize_list(jarr(merge_obj, "expectedSortedIndices")?)?;
    assert_eq!(merge_active_apps(&sorted, true), expected_sorted);
    Ok(())
}

fn check_notify_filter(root: &Value) -> TestResult {
    let mut ring = SeenNotificationRing::new();
    let now_ms = 1_700_000_000_000i64;
    for item in jarr(root, "filterAndFormatCases")? {
        let res = ring.evaluate_and_format(NotificationEvalInput {
            notification_id: ju32(item, "id")?,
            creation_unix_ms: now_ms + ji64(item, "creationOffsetMs")?,
            now_unix_ms: now_ms,
            app_id: jstr(item, "appId")?,
            app_name: jstr(item, "appName")?,
            title: jstr(item, "title")?,
            body: jstr(item, "body")?,
        });
        assert_eq!(res.accepted, jbool(item, "expectedAccepted")?);
        assert_eq!(res.normalized_app, jstr(item, "expectedApp")?);
        assert_eq!(res.normalized_title, jstr(item, "expectedTitle")?);
        assert_eq!(res.normalized_body, jstr(item, "expectedBody")?);
    }
    Ok(())
}

fn check_notify_banner_metrics(root: &Value) -> TestResult {
    for item in jarr(root, "bannerMetricsCases")? {
        let title = jstr(item, "title")?;
        let body = jstr(item, "body")?;
        let metrics = compute_banner_metrics(BannerMetricsInput {
            collapsed_width: jf64(item, "collapsedWidth")?,
            collapsed_height: jf64(item, "collapsedHeight")?,
            expanded_width: jf64(item, "expandedWidth")?,
            corner_radius_collapsed: jf64(item, "cornerRadiusCollapsed")?,
            corner_radius_expanded: jf64(item, "cornerRadiusExpanded")?,
            is_dynamic_island: jbool(item, "isDynamicIsland")?,
            reduce_motion: jbool(item, "reduceMotion")?,
            configured_duration_ms: ji32(item, "configuredDurationMs")?,
            title_len: i32::try_from(title.encode_utf16().count())?,
            body_len: i32::try_from(body.encode_utf16().count())?,
            has_newline_in_body: body.contains('\n'),
        });
        assert!((metrics.target_width - jf64(item, "expectedWidth")?).abs() < 1e-4);
        assert!((metrics.target_height - jf64(item, "expectedHeight")?).abs() < 1e-4);
        assert!((metrics.target_corner_radius - jf64(item, "expectedCornerRadius")?).abs() < 1e-4);
        assert_eq!(metrics.morph_duration_ms, ji32(item, "expectedMorphMs")?);
        assert_eq!(metrics.content_fade_ms, ji32(item, "expectedFadeMs")?);
        assert_eq!(
            metrics.dismiss_duration_ms,
            ji32(item, "expectedDismissMs")?
        );
        assert_eq!(u8::from(metrics.has_body), ju8(item, "expectedHasBody")?);
        assert_eq!(
            u8::from(metrics.is_multiline_body),
            ju8(item, "expectedIsMultiline")?
        );
    }
    Ok(())
}

fn check_notify_crop(root: &Value) -> TestResult {
    for item in jarr(root, "iconCropBoundsCases")? {
        let w = ji32(item, "width")?;
        let h = ji32(item, "height")?;
        let mut bgra = vec![0u8; usize::try_from(w * h * 4)?];
        for pt in jarr(item, "opaquePoints")? {
            let x = i32::try_from(pt[0].as_i64().ok_or("x")?)?;
            let y = i32::try_from(pt[1].as_i64().ok_or("y")?)?;
            let idx = usize::try_from((y * w + x) * 4)?;
            bgra[idx..idx + 4].copy_from_slice(&[255, 255, 255, 255]);
        }
        let res = compute_icon_crop_bounds(
            BgraImageView {
                data: &bgra,
                width: w,
                height: h,
                stride: w * 4,
            },
            8,
        )?;
        assert_eq!(res.has_opaque, jbool(item, "expectedHasOpaque")?);
        assert_eq!(res.should_crop, jbool(item, "expectedShouldCrop")?);
        let exp: Vec<i32> = jarr(item, "expectedRect")?
            .iter()
            .map(|e| Ok(i32::try_from(e.as_i64().ok_or("rect")?)?))
            .collect::<TestResult<Vec<i32>>>()?;
        assert_eq!(
            [res.rect.x, res.rect.y, res.rect.width, res.rect.height],
            exp.as_slice()
        );
    }
    Ok(())
}

#[test]
fn app_notifications_golden_differential() -> TestResult {
    let root = load_golden("app-notifications.json")?;
    check_notify_filter(&root)?;
    check_notify_banner_metrics(&root)?;
    for item in jarr(&root, "extractInitialsCases")? {
        assert_eq!(
            extract_initials(jstr(item, "title")?, jstr(item, "appName")?),
            jstr(item, "expected")?
        );
    }
    check_notify_crop(&root)
}

fn assert_windows_match(
    windows: &[AiQuotaWindow],
    expected: &[Value],
    check_bucket: bool,
) -> TestResult {
    assert_eq!(windows.len(), expected.len());
    for (actual, exp) in windows.iter().zip(expected.iter()) {
        assert_eq!(actual.label_key, jstr(exp, "labelKey")?);
        assert!((actual.used_percent - jf64(exp, "usedPercent")?).abs() < 1e-6);
        let exp_dur = exp["durationMinutes"]
            .as_i64()
            .map(i32::try_from)
            .transpose()?;
        assert_eq!(actual.duration_minutes, exp_dur);
        assert_eq!(actual.resets_at_unix_sec.is_some(), jbool(exp, "hasReset")?);
        if check_bucket {
            assert_eq!(actual.bucket.as_deref(), exp["bucket"].as_str());
        }
    }
    Ok(())
}

fn check_ai_parsing(root: &Value, now_sec: i64) -> TestResult {
    for item in jarr(root, "codexParsingCases")? {
        let usage = parse_codex_usage(
            &item["json"],
            now_sec,
            Some("pro"),
            Some("user@example.test"),
        );
        assert_eq!(format!("{:?}", usage.state), jstr(item, "expectedState")?);
        assert_windows_match(&usage.windows, jarr(item, "expectedWindows")?, true)?;
    }
    for item in jarr(root, "claudeParsingCases")? {
        let usage = parse_claude_usage(&item["json"], now_sec);
        assert_eq!(format!("{:?}", usage.state), jstr(item, "expectedState")?);
        assert_windows_match(&usage.windows, jarr(item, "expectedWindows")?, false)?;
    }
    Ok(())
}

fn eval_quota_step(
    tracker: &mut AiQuotaNotificationsTracker,
    step: &Value,
    now_sec: i64,
    alerts: &mut Vec<AiQuotaAlert>,
) -> TestResult {
    alerts.clear();
    let step_now = now_sec + ji64(step, "nowOffsetMinutes")? * 60;
    let updated = now_sec + ji64(step, "updatedOffsetMinutes")? * 60;
    let reset =
        jbool(step, "hasReset")?.then_some(now_sec + ji64(step, "resetOffsetMinutes")? * 60);
    let state = match ji64(step, "state")? {
        2 => AiUsageState::Loading,
        3 => AiUsageState::Ready,
        _ => AiUsageState::Unavailable,
    };
    let usage = AiAccountUsage {
        provider: "Codex".to_owned(),
        state,
        updated_at_unix_sec: Some(updated),
        windows: vec![AiQuotaWindow {
            label_key: "aiUsage.primary".to_owned(),
            used_percent: jf64(step, "usedPercent")?,
            duration_minutes: Some(300),
            resets_at_unix_sec: reset,
            bucket: Some("codex".to_owned()),
        }],
        plan: None,
        account_label: Some("acct@example.test".to_owned()),
    };
    tracker.evaluate_usage(&usage, step_now, alerts);
    let expected = ji32(step, "expectedThreshold")?;
    if expected == 0 {
        assert_eq!(*alerts, []);
    } else {
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].threshold_percent, expected);
    }
    Ok(())
}

fn check_quota_alert_sequences(root: &Value, now_sec: i64) -> TestResult {
    for seq in jarr(root, "quotaAlertSequences")? {
        let mut tracker = AiQuotaNotificationsTracker::default();
        let mut alerts: Vec<AiQuotaAlert> = Vec::new();
        for step in jarr(seq, "steps")? {
            eval_quota_step(&mut tracker, step, now_sec, &mut alerts)?;
        }
    }
    Ok(())
}

fn check_window_visuals(root: &Value, now_ticks: i64) -> TestResult {
    for item in jarr(root, "windowVisualCases")? {
        let has_resets_at = jbool(item, "hasResetsAt")?;
        let resets_at = if has_resets_at {
            now_ticks + ji64(item, "resetOffsetSeconds")? * TICKS_PER_SECOND
        } else {
            0
        };
        let has_updated_at = jbool(item, "hasUpdatedAt")?;
        let updated_at = if has_updated_at {
            now_ticks + ji64(item, "updatedOffsetSeconds")? * TICKS_PER_SECOND
        } else {
            0
        };
        let vis = compute_window_visual(WindowVisualInput {
            used_percent: jf64(item, "usedPercent")?,
            duration_minutes: ji32(item, "durationMinutes")?,
            has_resets_at,
            resets_at_utc_ticks: resets_at,
            has_updated_at,
            updated_at_utc_ticks: updated_at,
            now_utc_ticks: now_ticks,
        });
        assert!((vis.clamped_used_percent - jf64(item, "expectedClampedUsed")?).abs() < 1e-6);
        assert!(
            (vis.clamped_remaining_percent - jf64(item, "expectedClampedRemaining")?).abs() < 1e-6
        );
        assert!((vis.row_opacity - jf64(item, "expectedRowOpacity")?).abs() < 1e-6);
        assert_eq!(vis.is_expired, ju8(item, "expectedIsExpired")?);
        assert_eq!(vis.is_stale, ju8(item, "expectedIsStale")?);
        assert_eq!(vis.severity_tier, ju8(item, "expectedSeverity")?);
        assert_eq!(vis.reset_mode, ju8(item, "expectedResetMode")?);
        assert_eq!(vis.reset_hours, ji32(item, "expectedResetHours")?);
        assert_eq!(vis.reset_minutes, ji32(item, "expectedResetMinutes")?);
    }
    Ok(())
}

fn check_bridge_and_poll_policy(root: &Value) -> TestResult {
    for item in jarr(root, "claudeBridgeCommandCases")? {
        let cmd = build_claude_bridge_command_utf8(jstr(item, "script")?);
        if let Some(exp) = item.get("expectedCommand").and_then(Value::as_str) {
            assert_eq!(cmd, exp);
        }
        assert!(cmd.starts_with("powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand "));
    }
    for item in jarr(root, "pollPolicyCases")? {
        let mut policy = AiUsagePollPolicy::default();
        let state = match jstr(item, "state")? {
            "NotInstalled" => AiUsageState::NotInstalled,
            "SignedOut" => AiUsageState::SignedOut,
            "Unsupported" => AiUsageState::Unsupported,
            "Unavailable" => AiUsageState::Unavailable,
            "Ready" => AiUsageState::Ready,
            other => return Err(format!("unexpected state {other}").into()),
        };
        for min in jarr(item, "expectedMinutes")? {
            assert_eq!(
                policy.after_minutes(state),
                u32::try_from(min.as_u64().ok_or("min")?)?
            );
        }
    }
    Ok(())
}

#[test]
fn ai_usage_golden_differential() -> TestResult {
    let root = load_golden("ai-usage.json")?;
    let now_sec = 1_800_000_000i64;
    let now_ticks = unix_sec_to_utc_ticks(now_sec);
    check_ai_parsing(&root, now_sec)?;
    check_quota_alert_sequences(&root, now_sec)?;
    check_window_visuals(&root, now_ticks)?;
    check_bridge_and_poll_policy(&root)
}

fn check_weather_basics(root: &Value) -> TestResult {
    for item in jarr(root, "cleanCityCases")? {
        let actual = item["input"].as_str().and_then(clean_city);
        assert_eq!(actual.is_some(), jbool(item, "expectedHasValue")?);
        assert_eq!(actual.as_deref(), item["expected"].as_str());
    }
    for item in jarr(root, "wmoCodeCases")? {
        let code = ji32(item, "code")?;
        assert_eq!(
            describe_weather_code(code),
            jstr(item, "expectedDescription")?
        );
        assert_eq!(
            weather_localization_key(code),
            jstr(item, "expectedLocKey")?
        );
    }
    for item in jarr(root, "roundTemperatureCases")? {
        assert_eq!(
            round_temperature(jf64(item, "value")?),
            ji32(item, "expected")?
        );
    }
    Ok(())
}

#[test]
fn weather_golden_differential() -> TestResult {
    let root = load_golden("weather.json")?;
    check_weather_basics(&root)?;

    for item in jarr(&root, "weatherSettingsDecisionCases")? {
        let (action, should_clear) = decide_weather_settings_change(
            WeatherSettingsInput {
                previous: WeatherActiveFlags {
                    enable_weather: ju64(item, "prevEnable")? != 0,
                    local_only: ju64(item, "prevLocalOnly")? != 0,
                    allow_online: ju64(item, "prevAllowOnline")? != 0,
                },
                current: WeatherActiveFlags {
                    enable_weather: ju64(item, "enable")? != 0,
                    local_only: ju64(item, "localOnly")? != 0,
                    allow_online: ju64(item, "allowOnline")? != 0,
                },
                is_running: ju64(item, "isRunning")? != 0,
                is_fetching: ju64(item, "isFetching")? != 0,
            },
            jstr(item, "prevCity")?,
            jstr(item, "newCity")?,
        );
        assert_eq!(action as i64, ji64(item, "expectedAction")?);
        assert_eq!(u64::from(should_clear), ju64(item, "expectedShouldClear")?);
        let _ = WeatherAction::Refresh;
    }
    Ok(())
}

#[test]
fn countdown_golden_differential() -> TestResult {
    let root = load_golden("countdown-timer.json")?;
    let mut engine = CountdownEngine::new();
    for item in jarr(&root, "setCustomDurationClampCases")? {
        let snap = engine.set_custom_duration(ji64(item, "inputSeconds")? * TICKS_PER_SECOND, 0);
        assert_eq!(
            snap.duration_ticks,
            ji64(item, "expectedDurationSeconds")? * TICKS_PER_SECOND
        );
        assert_eq!(snap.remaining_ticks, snap.duration_ticks);
        assert!(!snap.is_running);
        assert_eq!(
            format_remaining_ticks(snap.remaining_ticks),
            jstr(item, "expectedDisplay")?
        );
    }
    let seq = &root["trackerLifecycleSequence"];
    let mut seq_engine = CountdownEngine::new();
    seq_engine.set_custom_duration(ji64(seq, "durationSeconds")? * TICKS_PER_SECOND, 0);
    for step in jarr(seq, "steps")? {
        let ts = ji64(step, "timestampSeconds")? * TICKS_PER_SECOND;
        let snap = match jstr(step, "op")? {
            "start" => seq_engine.start(ts),
            "advance" => seq_engine.advance(ts),
            "pause" => seq_engine.pause(ts),
            other => return Err(format!("unexpected op {other}").into()),
        };
        assert_eq!(snap.is_running, jbool(step, "expectedIsRunning")?);
        assert_eq!(snap.completed_edge, jbool(step, "expectedCompleted")?);
        assert_eq!(
            snap.remaining_ticks,
            ji64(step, "expectedRemainingSeconds")? * TICKS_PER_SECOND
        );
    }
    Ok(())
}
