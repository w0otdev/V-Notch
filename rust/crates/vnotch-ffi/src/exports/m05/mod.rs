//! M05 C ABI 2.2 exports (`Power/Bluetooth`, `Privacy`, `Notifications`, `AI Usage`, `Weather`, `Countdown/Calendar`).

pub mod ai_usage_abi;
pub mod countdown_abi;
pub mod display_abi;
#[path = "pods.rs"]
mod m05_pods;
pub mod network_abi;
pub mod notify_abi;
pub mod power_abi;
pub mod privacy_abi;
pub mod weather_abi;

use m05_pods as pods;

pub use ai_usage_abi::*;
pub use countdown_abi::*;
pub use display_abi::*;
pub use m05_pods::{
    VnAiCardSummaryPod, VnAiCardSummaryRequest, VnAiWindowEntryPod, VnAiWindowVisualPod,
    VnAiWindowVisualRequest, VnBatterySnapshotPod, VnBtBatteryQueryRequest,
    VnBtNotifyCommandRequest, VnCalendarGeometryPod, VnCalendarScrollRequest,
    VnCalendarScrollResultPod, VnCountdownSnapshotPod, VnNetworkHeaderPod, VnNotifyActivateRequest,
    VnNtBatteryStatePod, VnSystemPowerStatusPod, VnWeatherModuleDecisionPod,
    VnWeatherModuleRequest,
};
pub use network_abi::*;
pub use notify_abi::*;
pub use power_abi::*;
pub use privacy_abi::*;
pub use weather_abi::*;

use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::sys::m05::{drain_m05_session_events, set_m05_session_wake_hwnd};

/// Drains up to `max_events` queued M05 session events as a UTF-8 JSON array (`vn_m05_poll_events`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates `out_events_json` nullness and alignment before writing inside ffi_guard"
)]
pub extern "system" fn vn_m05_poll_events(
    session: i64,
    max_events: u32,
    out_events_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_events_json.is_null() || !out_events_json.is_aligned() || session <= 0 {
            return Err(VnStatus::InvalidArg);
        }
        let cap = usize::try_from(max_events.min(4096)).unwrap_or(4096);
        let mut events = Vec::with_capacity(cap.min(256));
        let _ = drain_m05_session_events(session, &mut events, cap);
        // SAFETY: `out_events_json` was validated non-null and aligned above.
        unsafe { pods::write_owned_json(out_events_json, &events) }
    })
}

/// Registers or clears (`hwnd == 0`) the Win32 `PostMessageW` wakeup `HWND` for `session` (`vn_m05_set_wake_hwnd`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_m05_set_wake_hwnd(session: i64, hwnd: isize) -> i32 {
    ffi_guard(|| {
        if !set_m05_session_wake_hwnd(session, hwnd) {
            return Err(VnStatus::InvalidArg);
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use std::ptr::{null, null_mut};

    use super::*;
    use crate::abi::{VnOwnedBytes, VnStatus, vn_free_bytes};
    use crate::exports::m05::m05_pods::VnNetPrivacyFlagsV2;

    const VN_OK: i32 = VnStatus::Ok as i32;
    const VN_ERR_INVALID_ARG: i32 = VnStatus::InvalidArg as i32;

    #[cfg(not(miri))]
    #[test]
    fn destroying_session_disarms_live_queue_and_rejects_stale_wake() {
        use crate::sys::app_session::AppSession;
        let session = AppSession::create(0, 0, None).unwrap();
        let queue = crate::sys::m05::acquire_m05_session_queue(session);
        assert_eq!(vn_m05_set_wake_hwnd(session, 123), VN_OK);
        assert_eq!(queue.target_hwnd(), 123);
        assert!(AppSession::destroy(session));
        assert_eq!(queue.target_hwnd(), 0);
        assert_eq!(vn_m05_set_wake_hwnd(session, 456), VN_ERR_INVALID_ARG);
    }

    #[test]
    fn abi22_pod_sizes_and_alignment_match_adr() {
        assert_eq!(size_of::<VnBatterySnapshotPod>(), 32);
        assert_eq!(align_of::<VnBatterySnapshotPod>(), 8);
        assert_eq!(size_of::<VnCountdownSnapshotPod>(), 40);
        assert_eq!(align_of::<VnCountdownSnapshotPod>(), 8);
        assert_eq!(size_of::<VnBtBatteryQueryRequest>(), 16);
        assert_eq!(align_of::<VnBtBatteryQueryRequest>(), 8);
        assert_eq!(size_of::<VnBtNotifyCommandRequest>(), 24);
        assert_eq!(align_of::<VnBtNotifyCommandRequest>(), 8);
        assert_eq!(size_of::<VnNotifyActivateRequest>(), 24);
        assert_eq!(align_of::<VnNotifyActivateRequest>(), 8);
        assert_eq!(size_of::<VnCalendarGeometryPod>(), 24);
        assert_eq!(align_of::<VnCalendarGeometryPod>(), 8);
        assert_eq!(size_of::<VnCalendarScrollRequest>(), 16);
        assert_eq!(align_of::<VnCalendarScrollRequest>(), 8);
        assert_eq!(size_of::<VnCalendarScrollResultPod>(), 24);
        assert_eq!(align_of::<VnCalendarScrollResultPod>(), 8);
    }

    #[test]
    fn abi22_rejects_null_and_misaligned_pointers() {
        assert_eq!(vn_power_bt_create(0, null_mut()), VN_ERR_INVALID_ARG);
        assert_eq!(vn_power_bt_destroy(0), VN_ERR_INVALID_ARG);
        assert_eq!(vn_privacy_create(0, 1000, null_mut()), VN_ERR_INVALID_ARG);
        assert_eq!(vn_privacy_destroy(-1), VN_ERR_INVALID_ARG);
        assert_eq!(vn_notify_create(0, 1, null_mut()), VN_ERR_INVALID_ARG);
        let mut activated = 0u8;
        assert_eq!(
            vn_notify_activate_notification(1, 0, std::ptr::null(), &raw mut activated),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(vn_notify_destroy(999_999), VN_ERR_INVALID_ARG);
        assert_eq!(vn_ai_usage_create(0, null_mut()), VN_ERR_INVALID_ARG);
        assert_eq!(vn_ai_usage_destroy(0), VN_ERR_INVALID_ARG);
        assert_eq!(vn_weather_create(0, null_mut()), VN_ERR_INVALID_ARG);
        assert_eq!(vn_weather_destroy(0), VN_ERR_INVALID_ARG);
        assert_eq!(vn_countdown_create(0, null_mut()), VN_ERR_INVALID_ARG);
        assert_eq!(vn_countdown_destroy(0), VN_ERR_INVALID_ARG);
        assert_eq!(vn_calendar_get_geometry_v2(null_mut()), VN_ERR_INVALID_ARG);

        let unaligned_geom = std::ptr::without_provenance_mut::<VnCalendarGeometryPod>(9);
        assert_eq!(
            vn_calendar_get_geometry_v2(unaligned_geom),
            VN_ERR_INVALID_ARG
        );

        let unaligned_handle = std::ptr::without_provenance_mut::<i64>(9);
        assert_eq!(vn_countdown_create(0, unaligned_handle), VN_ERR_INVALID_ARG);
    }

    #[test]
    fn abi22_countdown_parse_and_custom_duration_roundtrip() {
        let mut handle = 0i64;
        assert_eq!(vn_countdown_create(0, &raw mut handle), VN_OK);
        assert!(handle > 0);

        let mut ticks = 0i64;
        let mut ok = 0u8;
        assert_eq!(
            vn_countdown_parse_duration(b"1:30".as_ptr(), 4, &raw mut ticks, &raw mut ok),
            VN_OK
        );
        assert_eq!((ok, ticks), (1, 900_000_000));

        let mut snap = zeroed_countdown_pod();
        assert_eq!(vn_countdown_command(handle, 6, ticks, &raw mut snap), VN_OK);
        assert_eq!(snap.duration_ticks, 900_000_000);
        assert_eq!(vn_countdown_command(handle, 7, 0, &raw mut snap), VN_OK);
        assert_eq!(vn_countdown_destroy(handle), VN_OK);
        assert_eq!(vn_countdown_destroy(handle), VN_ERR_INVALID_ARG);
    }

    #[cfg(not(miri))]
    #[test]
    fn abi22_countdown_and_calendar_roundtrip() {
        let mut handle = 0i64;
        assert_eq!(vn_countdown_create(0, &raw mut handle), VN_OK);
        let mut snap = zeroed_countdown_pod();
        assert_eq!(
            vn_countdown_command(handle, 6, 900_000_000, &raw mut snap),
            VN_OK
        );
        assert_eq!(vn_countdown_command(handle, 1, 0, &raw mut snap), VN_OK);
        assert_eq!(snap.is_running, 1);
        assert_eq!(vn_countdown_destroy(handle), VN_OK);
    }

    #[test]
    fn abi22_calendar_geometry_and_scroll_roundtrip() {
        let mut geom = VnCalendarGeometryPod {
            cell_width: 0.0,
            highlight_diameter: 0.0,
            total_days: 0,
            pad0: 0,
        };
        assert_eq!(vn_calendar_get_geometry_v2(&raw mut geom), VN_OK);
        assert_eq!(geom.total_days, 11);

        let req = VnCalendarScrollRequest {
            accumulator: 0.0,
            delta: 120,
            current_center_idx: 5,
        };
        let mut scroll_out = VnCalendarScrollResultPod {
            remaining: 0.0,
            new_idx: 0,
            old_idx: 0,
            step_count: 0,
            pad0: 0,
        };
        assert_eq!(
            vn_calendar_scroll_step(&raw const req, &raw mut scroll_out),
            VN_OK
        );
        assert_ne!(scroll_out.new_idx, 5);
    }

    #[test]
    fn abi22_banner_metrics_roundtrip() {
        let metrics_req = br#"{"collapsedWidth":230.0,"collapsedHeight":34.0,"expandedWidth":580.0,"cornerRadiusCollapsed":8.0,"cornerRadiusExpanded":20.0,"isDynamicIsland":true,"reduceMotion":false,"configuredDurationMs":5000,"titleLen":5,"bodyLen":12,"hasNewlineInBody":false}"#;
        let mut owned = VnOwnedBytes::empty();
        assert_eq!(
            vn_notify_compute_banner_metrics(
                metrics_req.as_ptr(),
                u32::try_from(metrics_req.len()).unwrap_or(0),
                &raw mut owned,
            ),
            VN_OK
        );
        assert!(!owned.ptr.is_null() && owned.len > 0);
        assert_eq!(vn_free_bytes(owned.ptr, owned.len), VN_OK);
    }

    #[test]
    fn abi22_claude_setup_partial_null_rejects_before_mutation() {
        let mut action_kind = 0xAAu8;
        let mut prompt_mode = -99i32;
        assert_eq!(
            vn_ai_usage_resolve_claude_setup_v2(7, 0, &raw mut action_kind, null_mut()),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(action_kind, 0xAA);
        assert_eq!(
            vn_ai_usage_resolve_claude_setup_v2(7, 0, null_mut(), &raw mut prompt_mode),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(prompt_mode, -99);
    }

    #[test]
    fn abi22_account_windows_partial_null_rejects_before_mutation() {
        let entry = VnAiWindowEntryPod {
            duration_minutes: 300,
            is_codex_bucket: 1,
            matches_first_bucket: 1,
            has_duration: 1,
            pad0: 0,
        };
        let mut short_idx = -77i32;
        assert_eq!(
            vn_ai_usage_resolve_account_windows_v2(
                &raw const entry,
                1,
                &raw mut short_idx,
                null_mut()
            ),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(short_idx, -77);
        assert_eq!(
            vn_ai_usage_resolve_account_windows_v2(
                &raw const entry,
                1,
                null_mut(),
                &raw mut short_idx
            ),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(short_idx, -77);
    }

    #[test]
    fn abi22_weather_module_request_provenance_is_miri_safe() {
        let prev = b"Hanoi";
        let next = b"Da Nang";
        let req = VnWeatherModuleRequest {
            prev_city_utf8: prev.as_ptr(),
            new_city_utf8: next.as_ptr(),
            prev_city_len: u32::try_from(prev.len()).unwrap_or(0),
            new_city_len: u32::try_from(next.len()).unwrap_or(0),
            prev_flags: 0b101,
            cur_flags: 0b101,
            is_running: 1,
            is_fetching: 0,
            pad0: 0,
        };
        let mut dec = VnWeatherModuleDecisionPod::default();
        assert_eq!(
            vn_weather_evaluate_module_v2(&raw const req, &raw mut dec),
            VN_OK
        );
        assert_eq!((dec.action, dec.can_refresh), (3, 1));
    }

    #[test]
    fn abi22_claude_bridge_and_netprivacy_work_under_miri() {
        let script = b"C:\\Users\\test\\claude-statusline.ps1";
        let mut out = VnOwnedBytes::empty();
        assert_eq!(
            vn_claude_bridge_build_command_v2(
                script.as_ptr(),
                u32::try_from(script.len()).unwrap(),
                &raw mut out
            ),
            VN_OK
        );
        // SAFETY: `out` holds valid UTF-8 command bytes allocated above.
        let cmd = unsafe { std::slice::from_raw_parts(out.ptr, out.len as usize) };
        let cmd_str = std::str::from_utf8(cmd).unwrap();
        assert!(
            cmd_str
                .starts_with(r#""%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" "#)
        );
        assert!(cmd_str.contains("-EncodedCommand "));
        vn_free_bytes(out.ptr, out.len);

        let flags = VnNetPrivacyFlagsV2 {
            enable_local_only_mode: 0,
            allow_online_weather: 1,
            ..VnNetPrivacyFlagsV2::default()
        };
        let mut allowed = 0u8;
        assert_eq!(
            vn_netprivacy_allows_v2(5, &raw const flags, &raw mut allowed),
            VN_OK
        );
        assert_eq!(allowed, 1);
        assert_eq!(
            vn_netprivacy_allows_v2(5, null(), &raw mut allowed),
            VN_ERR_INVALID_ARG
        );
    }

    #[cfg(not(miri))]
    #[test]
    fn stalling_pnp_provider_times_out_within_three_point_one_seconds() {
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        use vnotch_core::VnCoreError;
        use vnotch_core::power::RawBtBatteryCandidate;

        use crate::sys::m05::{BluetoothPnPProvider, PowerBtMonitorHost};

        struct StallingProvider;
        impl BluetoothPnPProvider for StallingProvider {
            fn collect_candidates(
                &self,
            ) -> Result<(Vec<String>, Vec<RawBtBatteryCandidate>), VnCoreError> {
                std::thread::sleep(Duration::from_secs(20));
                Ok((Vec::new(), Vec::new()))
            }
        }

        let host = PowerBtMonitorHost::with_provider(Arc::new(StallingProvider));
        let start = Instant::now();
        let res = host.refresh_devices_blocking(true);
        let elapsed = start.elapsed();
        assert!(matches!(res, Err(VnCoreError::TimedOut(_))));
        assert!(
            elapsed <= Duration::from_millis(3_300),
            "PnP timeout took {elapsed:?}, expected <= 3.3s"
        );
    }

    #[cfg(not(miri))]
    #[test]
    fn rapid_create_schedule_restart_destroy_500x_zero_hangs() {
        use crate::sys::m05::{
            AiUsageMonitorHost, CountdownHost, NotificationMonitorHost, PowerBtMonitorHost,
            PrivacyMonitorHost, WeatherEngineHost,
        };

        for _ in 0..500 {
            let power = PowerBtMonitorHost::default();
            power.try_schedule_restart();
            drop(power);

            let privacy = PrivacyMonitorHost::new();
            privacy.try_schedule_restart();
            drop(privacy);

            let notify = NotificationMonitorHost::new();
            notify.try_schedule_restart();
            drop(notify);

            let ai_usage = AiUsageMonitorHost::new();
            ai_usage.try_schedule_restart();
            drop(ai_usage);

            let weather = WeatherEngineHost::new();
            weather.try_schedule_restart();
            drop(weather);

            let countdown = CountdownHost::new();
            countdown.try_schedule_restart();
            drop(countdown);
        }
    }

    fn zeroed_countdown_pod() -> VnCountdownSnapshotPod {
        VnCountdownSnapshotPod {
            duration_ticks: 0,
            remaining_ticks: 0,
            progress: 0.0,
            is_running: 0,
            completed_edge: 0,
            reserved: [0; 6],
            active_run_id: 0,
        }
    }

    #[cfg(not(miri))]
    #[test]
    fn abi22_bt_trailing_out_validation_is_atomic() {
        let mut bt_h = 0i64;
        assert_eq!(vn_power_bt_create(9_101, &raw mut bt_h), VN_OK);
        let mut bat = VnBatterySnapshotPod {
            percentage: 77,
            is_charging: 0,
            is_plugged_in: 0,
            is_battery_saver: 0,
            has_battery: 0,
            remaining_minutes: 0,
            pad0: [0; 4],
            power_watts: 0.0,
            has_power_rate: 0,
            reserved: [0; 7],
        };
        let query = VnBtBatteryQueryRequest {
            device_id_utf8: std::ptr::null(),
            id_len: 0,
            pad0: 0,
        };
        let unaligned_bytes = std::ptr::without_provenance_mut::<VnOwnedBytes>(9);
        assert_eq!(
            vn_power_bt_query_battery(bt_h, &raw const query, &raw mut bat, null_mut()),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(
            vn_power_bt_query_battery(bt_h, &raw const query, &raw mut bat, unaligned_bytes),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(bat.percentage, 77);
        assert_eq!(vn_power_bt_destroy(bt_h), VN_OK);
    }

    #[test]
    fn abi22_countdown_trailing_out_validation_is_atomic() {
        let mut cd_h = 0i64;
        assert_eq!(vn_countdown_create(0, &raw mut cd_h), VN_OK);
        let unaligned_snap = std::ptr::without_provenance_mut::<VnCountdownSnapshotPod>(9);
        assert_eq!(
            vn_countdown_command(cd_h, 1, 0, null_mut()),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(
            vn_countdown_command(cd_h, 1, 0, unaligned_snap),
            VN_ERR_INVALID_ARG
        );
        let mut snap = zeroed_countdown_pod();
        assert_eq!(vn_countdown_command(cd_h, 7, 0, &raw mut snap), VN_OK);
        assert_eq!(snap.is_running, 0);
        assert_eq!(vn_countdown_destroy(cd_h), VN_OK);

        let mut ticks = -999i64;
        let mut ok = 99u8;
        let unaligned_i64 = std::ptr::without_provenance_mut::<i64>(9);
        assert_eq!(
            vn_countdown_parse_duration(b"1:30".as_ptr(), 4, &raw mut ticks, null_mut()),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(
            vn_countdown_parse_duration(b"1:30".as_ptr(), 4, unaligned_i64, &raw mut ok),
            VN_ERR_INVALID_ARG
        );
        assert_eq!((ticks, ok), (-999, 99));
    }

    #[test]
    fn abi22_notify_and_ai_trailing_out_validation() {
        let mut notify_h = 0i64;
        assert_eq!(vn_notify_create(0, 0, &raw mut notify_h), VN_OK);
        let act_req = VnNotifyActivateRequest {
            app_id_utf8: b"app".as_ptr(),
            app_name_utf8: b"App".as_ptr(),
            id_len: 3,
            name_len: 3,
        };
        let rc = vn_notify_activate_app(notify_h, &raw const act_req, null_mut());
        assert_eq!(rc, VN_ERR_INVALID_ARG);
        assert_eq!(vn_notify_destroy(notify_h), VN_OK);

        let mut ai_h = 0i64;
        assert_eq!(vn_ai_usage_create(0, &raw mut ai_h), VN_OK);
        let bad = std::ptr::without_provenance_mut::<VnOwnedBytes>(9);
        assert_eq!(
            vn_ai_usage_claude_bridge_op(ai_h, 1, null_mut()),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(
            vn_ai_usage_claude_bridge_op(ai_h, 1, bad),
            VN_ERR_INVALID_ARG
        );
        let bad_u32 = std::ptr::without_provenance_mut::<u32>(3);
        assert_eq!(
            vn_ai_usage_preview_register(0x1234, null_mut()),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(
            vn_ai_usage_preview_register(0x1234, bad_u32),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(vn_ai_usage_destroy(ai_h), VN_OK);
    }

    #[cfg(not(miri))]
    fn bt_notify_req(op: u32, json: &'static [u8]) -> VnBtNotifyCommandRequest {
        VnBtNotifyCommandRequest {
            device_json: if json.is_empty() {
                std::ptr::null()
            } else {
                json.as_ptr()
            },
            json_len: u32::try_from(json.len()).unwrap_or(0),
            op,
            flags: if op == 0 { 0b11 } else { 0 },
            auto_dismiss_ms: 0,
        }
    }

    #[cfg(not(miri))]
    #[test]
    fn m05_session_event_queue_delivers_bt_events() {
        use crate::sys::m05::{M05Event, drain_m05_session_events};

        const S: i64 = 9_202;
        let (mut bt, mut shown) = (0i64, 0u8);
        assert_eq!(vn_power_bt_create(S, &raw mut bt), VN_OK);
        let show_r = bt_notify_req(0, br#"{"name":"AirPods"}"#);
        let dismiss_r = bt_notify_req(1, b"");
        let rc1 = vn_power_bt_notification_command(bt, &raw const show_r, &raw mut shown);
        let rc2 = vn_power_bt_notification_command(bt, &raw const dismiss_r, &raw mut shown);
        assert_eq!((rc1, rc2), (VN_OK, VN_OK));

        let mut ev = Vec::new();
        assert!(drain_m05_session_events(S, &mut ev, 16) >= 2);
        assert!(ev.iter().any(|e| matches!(
            e,
            M05Event::BtNotificationShow { generation: 1, device_json } if device_json == r#"{"name":"AirPods"}"#
        )));
        assert!(
            ev.iter()
                .any(|e| matches!(e, M05Event::BtNotificationDismiss { generation: 1 }))
        );
        assert_eq!(vn_power_bt_destroy(bt), VN_OK);
    }

    #[cfg(not(miri))]
    #[test]
    fn m05_session_event_queue_delivers_countdown_events() {
        use crate::sys::m05::{M05Event, drain_m05_session_events};

        const S: i64 = 9_203;
        let mut cd = 0i64;
        assert_eq!(vn_countdown_create(S, &raw mut cd), VN_OK);
        let mut snap = zeroed_countdown_pod();
        assert_eq!(
            vn_countdown_command(cd, 6, 100_000_000, &raw mut snap),
            VN_OK
        );
        assert_eq!(vn_countdown_command(cd, 1, 0, &raw mut snap), VN_OK);
        assert_eq!(
            vn_countdown_command(cd, 0, 2_000_000_000, &raw mut snap),
            VN_OK
        );
        assert_eq!(snap.completed_edge, 1);

        let mut ev = Vec::new();
        assert!(drain_m05_session_events(S, &mut ev, 16) >= 1);
        assert!(ev.iter().any(|e| matches!(
            e,
            M05Event::CountdownTick(p) if p.completed_edge
        )));
        assert_eq!(vn_countdown_destroy(cd), VN_OK);
    }

    #[cfg(not(miri))]
    #[test]
    fn single_flight_pnp_coalesces_overlapping_refreshes() {
        use crate::sys::m05::{BluetoothPnPProvider, PowerBtMonitorHost};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;
        use vnotch_core::VnCoreError;
        use vnotch_core::power::RawBtBatteryCandidate;

        struct CountingProvider(AtomicUsize);
        impl BluetoothPnPProvider for CountingProvider {
            fn collect_candidates(
                &self,
            ) -> Result<(Vec<String>, Vec<RawBtBatteryCandidate>), VnCoreError> {
                self.0.fetch_add(1, Ordering::AcqRel);
                std::thread::sleep(Duration::from_millis(120));
                Ok((Vec::new(), Vec::new()))
            }
        }

        let provider = Arc::new(CountingProvider(AtomicUsize::new(0)));
        let host = Arc::new(PowerBtMonitorHost::with_session_and_provider(
            0,
            Arc::clone(&provider) as Arc<dyn BluetoothPnPProvider>,
        ));
        let threads: Vec<_> = (0..4)
            .map(|_| {
                std::thread::spawn({
                    let h = Arc::clone(&host);
                    move || h.refresh_devices_blocking(true)
                })
            })
            .collect();
        for t in threads {
            assert!(t.join().is_ok_and(|res| res.is_ok()));
        }
        assert_eq!(provider.0.load(Ordering::Acquire), 1);
    }

    #[test]
    fn abi22_bt_and_poll_events_null_guards_are_miri_safe() {
        let mut bat = VnBatterySnapshotPod {
            percentage: 55,
            is_charging: 0,
            is_plugged_in: 0,
            is_battery_saver: 0,
            has_battery: 0,
            remaining_minutes: 0,
            pad0: [0; 4],
            power_watts: 0.0,
            has_power_rate: 0,
            reserved: [0; 7],
        };
        let query = VnBtBatteryQueryRequest {
            device_id_utf8: std::ptr::null(),
            id_len: 0,
            pad0: 0,
        };
        let bad_bytes = std::ptr::without_provenance_mut::<VnOwnedBytes>(9);
        assert_eq!(
            vn_power_bt_query_battery(999_999, &raw const query, &raw mut bat, null_mut()),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(bat.percentage, 55);
        let mut dummy_bytes = VnOwnedBytes::empty();
        assert_eq!(
            vn_m05_poll_events(0, 8, &raw mut dummy_bytes),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(vn_m05_poll_events(1, 8, null_mut()), VN_ERR_INVALID_ARG);
        assert_eq!(vn_m05_poll_events(1, 8, bad_bytes), VN_ERR_INVALID_ARG);
        assert_eq!(vn_m05_set_wake_hwnd(0, 0x10), VN_ERR_INVALID_ARG);
    }

    #[test]
    fn vn_m05_poll_events_and_wake_hwnd_roundtrip() {
        use crate::sys::m05::{M05Event, acquire_m05_session_queue};

        const S: i64 = 9_301;
        assert_eq!(vn_m05_set_wake_hwnd(S, 0x1234), VN_OK);
        let q = acquire_m05_session_queue(S);
        assert_eq!(q.target_hwnd(), 0x1234);
        assert_eq!(vn_m05_set_wake_hwnd(S, 0), VN_OK);
        assert_eq!(q.target_hwnd(), 0);

        assert!(
            q.push(M05Event::CalendarTick {
                local_year: 2026,
                local_month: 11,
                local_day: 28,
                day_rollover: true,
            })
            .is_ok()
        );

        let mut bytes = VnOwnedBytes::empty();
        assert_eq!(vn_m05_poll_events(S, 16, &raw mut bytes), VN_OK);
        assert!(!bytes.ptr.is_null() && bytes.len > 0);
        // SAFETY: `bytes` was returned by `vn_m05_poll_events` with valid UTF-8 JSON.
        let json = unsafe { std::slice::from_raw_parts(bytes.ptr, bytes.len as usize) };
        let text = std::str::from_utf8(json).unwrap_or("");
        assert!(
            text.contains("\"kind\":\"calendarTick\"") && text.contains("\"day_rollover\":true")
        );
        assert_eq!(vn_free_bytes(bytes.ptr, bytes.len), VN_OK);
    }

    #[test]
    fn privacy_filetime_non_packaged_and_location_snapshot_checks() {
        use crate::sys::m05::{
            PrivacyStateSnapshot, decode_non_packaged_path, is_ignored_mic_consumer_with_services,
        };
        use vnotch_core::privacy::{FILETIME_OFFSET_TICKS, has_min_active_duration};

        let sample_ft = 134_000_000_000_000_000i64;
        let utc_ticks = sample_ft + FILETIME_OFFSET_TICKS + 10_000_000;
        assert!(has_min_active_duration(sample_ft, utc_ticks, 0));
        assert!(!has_min_active_duration(sample_ft, sample_ft, 0));

        assert_eq!(
            decode_non_packaged_path(r"C:#Program Files#MySvc#agent.exe").as_deref(),
            Some(r"C:\Program Files\MySvc\agent.exe")
        );
        let svcs = vec![r"C:\Program Files\MySvc\agent.exe".to_owned()];
        assert!(is_ignored_mic_consumer_with_services(
            r"C:#Program Files#MySvc#agent.exe",
            &svcs
        ));
        assert!(is_ignored_mic_consumer_with_services("audiodg", &svcs));
        assert!(!is_ignored_mic_consumer_with_services(
            r"C:#Apps#Discord.exe",
            &svcs
        ));

        let snap = PrivacyStateSnapshot {
            location_apps: vec!["Maps".to_owned()],
            location_in_use: true,
            ..PrivacyStateSnapshot::default()
        };
        let encoded = serde_json::to_string(&snap).unwrap_or_default();
        assert!(
            encoded.contains("\"locationApps\":[\"Maps\"]")
                && encoded.contains("\"locationInUse\":true")
        );
    }

    #[test]
    fn winrt_toast_text_joining_and_countdown_ops_are_miri_safe() {
        use crate::sys::m05::{
            COUNTDOWN_OP_SNAPSHOT, COUNTDOWN_OP_TICK, join_toast_text_elements,
            parse_retry_after_header_ms, winrt_datetime_to_unix_ms,
        };

        assert_eq!(
            join_toast_text_elements(&[]),
            (String::new(), String::new())
        );
        assert_eq!(
            join_toast_text_elements(&["Title", "B1", "", "B2", "B3"]),
            ("Title".into(), "B1\nB2\nB3".into())
        );
        assert_eq!(
            winrt_datetime_to_unix_ms(116_444_736_000_000_000 + 25_000_000),
            2_500
        );
        assert_eq!((COUNTDOWN_OP_TICK, COUNTDOWN_OP_SNAPSHOT), (0, 7));

        assert_eq!(parse_retry_after_header_ms("42", 1_000), Some(42_000));
        assert_eq!(
            parse_retry_after_header_ms("Wed, 21 Oct 2015 07:28:30 GMT", 1_445_412_480_000),
            Some(30_000)
        );
    }

    #[cfg(not(miri))]
    #[test]
    fn single_flight_pnp_releases_guard_on_provider_panic() {
        use crate::sys::m05::{BluetoothPnPProvider, PowerBtMonitorHost};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use vnotch_core::VnCoreError;
        use vnotch_core::power::RawBtBatteryCandidate;

        struct PanicOnceProvider(AtomicUsize);
        impl BluetoothPnPProvider for PanicOnceProvider {
            fn collect_candidates(
                &self,
            ) -> Result<(Vec<String>, Vec<RawBtBatteryCandidate>), VnCoreError> {
                assert_ne!(
                    self.0.fetch_add(1, Ordering::AcqRel),
                    0,
                    "simulated PnP panic"
                );
                Ok((Vec::new(), Vec::new()))
            }
        }

        let prov = Arc::new(PanicOnceProvider(AtomicUsize::new(0)));
        let host = PowerBtMonitorHost::with_session_and_provider(0, prov);
        assert!(host.refresh_devices_blocking(true).is_err());
        assert!(host.refresh_devices_blocking(true).is_ok());
    }

    #[cfg(not(miri))]
    fn poll_m05_events_string(session: i64) -> String {
        let mut bytes = VnOwnedBytes::empty();
        assert_eq!(vn_m05_poll_events(session, 32, &raw mut bytes), VN_OK);
        let text = if !bytes.ptr.is_null() && bytes.len > 0 {
            // SAFETY: Valid UTF-8 JSON returned by `vn_m05_poll_events`.
            unsafe {
                std::str::from_utf8(std::slice::from_raw_parts(bytes.ptr, bytes.len as usize))
            }
            .unwrap_or("")
            .to_owned()
        } else {
            String::new()
        };
        assert_eq!(vn_free_bytes(bytes.ptr, bytes.len), VN_OK);
        text
    }

    #[cfg(not(miri))]
    #[test]
    fn bt_notify_try_show_honors_inline_auto_dismiss_ms() {
        const S: i64 = 9_302;
        let (mut bt_h, mut shown) = (0i64, 0u8);
        assert_eq!(vn_power_bt_create(S, &raw mut bt_h), VN_OK);
        let req = VnBtNotifyCommandRequest {
            device_json: br#"{"id":1}"#.as_ptr(),
            json_len: 8,
            op: 0,
            flags: 0b11,
            auto_dismiss_ms: 60,
        };
        assert_eq!(
            vn_power_bt_notification_command(bt_h, &raw const req, &raw mut shown),
            VN_OK
        );
        assert_eq!(shown, 1);

        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(2_000);
        let (mut seen_show, mut seen_dismiss) = (false, false);
        while !(seen_show && seen_dismiss) && std::time::Instant::now() < deadline {
            let text = poll_m05_events_string(S);
            seen_show |= text.contains("btNotificationShow");
            seen_dismiss |= text.contains("btNotificationDismiss");
            if !(seen_show && seen_dismiss) {
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
        }

        assert_eq!(vn_power_bt_destroy(bt_h), VN_OK);
        assert!(
            seen_show && seen_dismiss,
            "show={seen_show} dismiss={seen_dismiss}"
        );
    }

    #[cfg(not(miri))]
    #[test]
    fn abi_hosts_autostart_and_destroy_cleanly() {
        let (mut n, mut a, mut w, mut c) = (0i64, 0i64, 0i64, 0i64);
        assert_eq!(vn_notify_create(9_303, 1, &raw mut n), VN_OK);
        assert_eq!(vn_ai_usage_create(9_303, &raw mut a), VN_OK);
        let ai_cfg = br#"{"enableCodex":false,"enableClaude":true}"#;
        let ai_len = u32::try_from(ai_cfg.len()).unwrap_or(0);
        assert_eq!(
            vn_ai_usage_apply_settings(a, ai_cfg.as_ptr(), ai_len),
            VN_OK
        );
        assert_eq!(vn_weather_create(9_303, &raw mut w), VN_OK);
        let w_cfg = br#"{"enableWeather":true,"localOnly":false,"allowOnline":true,"city":"Hanoi","lastRefreshMs":0,"nowMs":0}"#;
        let w_len = u32::try_from(w_cfg.len()).unwrap_or(0);
        assert_eq!(vn_weather_apply_settings(w, w_cfg.as_ptr(), w_len), VN_OK);
        assert_eq!(vn_countdown_create(9_303, &raw mut c), VN_OK);
        let mut snap = zeroed_countdown_pod();
        assert_eq!(vn_countdown_command(c, 1, 0, &raw mut snap), VN_OK);
        assert_eq!(
            (
                vn_notify_destroy(n),
                vn_ai_usage_destroy(a),
                vn_weather_destroy(w),
                vn_countdown_destroy(c)
            ),
            (VN_OK, VN_OK, VN_OK, VN_OK)
        );
    }

    #[test]
    fn non_ascii_paths_and_http_date_year_bounds_never_panic() {
        use crate::sys::m05::{
            decode_non_packaged_path, is_ignored_mic_consumer_with_services,
            parse_retry_after_header_ms,
        };

        assert!(!is_ignored_mic_consumer_with_services("a😀", &[]));
        assert!(is_ignored_mic_consumer_with_services("audiodg.exe", &[]));
        assert!(decode_non_packaged_path(r"#SystemRoot#a😀").is_some());
        assert_eq!(
            parse_retry_after_header_ms("Wed, 21 Oct 1969 07:28:30 GMT", 0),
            None
        );
        assert_eq!(
            parse_retry_after_header_ms("Wed, 21 Oct 10000 07:28:30 GMT", 0),
            None
        );
        assert_eq!(
            parse_retry_after_header_ms("Wed, 21 Oct 999999999999999999 07:28:30 GMT", 0),
            None
        );
    }

    #[cfg(not(miri))]
    fn make_test_forecast(city: &str, temperature: i32) -> vnotch_core::power::WeatherForecast {
        vnotch_core::power::WeatherForecast {
            city: city.to_owned(),
            temperature,
            high: temperature + 3,
            low: temperature - 4,
            weather_code: 0,
            condition: "Clear".to_owned(),
            localization_key: "ClearSky".to_owned(),
            is_day: true,
        }
    }

    #[cfg(not(miri))]
    fn wait_weather_snapshot(
        host: &crate::sys::m05::WeatherEngineHost,
        expected: &vnotch_core::power::WeatherForecast,
    ) {
        for _ in 0..50 {
            if host.snapshot().as_ref() == Some(expected) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(host.snapshot().as_ref(), Some(expected));
    }

    #[cfg(not(miri))]
    #[test]
    fn weather_refresh_wakes_actor_immediately() {
        use crate::sys::m05::{WeatherEngineHost, WeatherHostSettings};
        use vnotch_core::power::WeatherAction;

        let host = WeatherEngineHost::for_session(9_304);
        let hanoi = make_test_forecast("Hanoi", 24);
        let da_nang = make_test_forecast("Da Nang", 28);
        host.seed_cached_forecast_for_test(Some("Hanoi"), hanoi.clone(), 1_000);
        host.seed_cached_forecast_for_test(Some("Da Nang"), da_nang.clone(), 1_000);

        let mut cfg = WeatherHostSettings {
            enable_weather: true,
            local_only: false,
            allow_online: true,
            city: "Hanoi".to_owned(),
            last_refresh_ms: 0,
            now_ms: 1_000,
            disable_background_actor: false,
        };
        assert_eq!(host.apply_settings(cfg.clone()), WeatherAction::Start);
        wait_weather_snapshot(&host, &hanoi);

        cfg.city = "Da Nang".to_owned();
        assert_eq!(host.apply_settings(cfg), WeatherAction::Refresh);
        wait_weather_snapshot(&host, &da_nang);
    }
}
