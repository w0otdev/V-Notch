//! M05 C ABI 2.2 exports (`Power/Bluetooth`, `Privacy`, `Notifications`, `AI Usage`, `Weather`, `Countdown/Calendar`)
//! and frozen ABI 2.1 compatibility shims.

pub mod ai_usage_abi;
pub mod countdown_abi;
#[cfg(feature = "legacy-shims")]
pub mod legacy_shims;
pub mod notify_abi;
pub mod pods;
pub mod power_abi;
pub mod privacy_abi;
pub mod weather_abi;

pub use ai_usage_abi::*;
pub use countdown_abi::*;
#[cfg(feature = "legacy-shims")]
pub use legacy_shims::*;
pub use notify_abi::*;
pub use pods::*;
pub use power_abi::*;
pub use privacy_abi::*;
pub use weather_abi::*;

#[cfg(test)]
mod tests {
    use std::ptr::null_mut;

    use super::*;
    use crate::abi::{VnOwnedBytes, VnStatus, vn_free_bytes};

    const VN_OK: i32 = VnStatus::Ok as i32;
    const VN_ERR_INVALID_ARG: i32 = VnStatus::InvalidArg as i32;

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
    fn abi22_countdown_and_calendar_roundtrip() {
        let mut handle = 0i64;
        assert_eq!(vn_countdown_create(0, &raw mut handle), VN_OK);
        assert!(handle > 0);

        let dur_txt = b"1:30";
        let mut ticks = 0i64;
        let mut ok = 0u8;
        assert_eq!(
            vn_countdown_parse_duration(dur_txt.as_ptr(), 4, &raw mut ticks, &raw mut ok),
            VN_OK
        );
        assert_eq!(ok, 1);
        assert_eq!(ticks, 900_000_000);

        let mut snap = VnCountdownSnapshotPod {
            duration_ticks: 0,
            remaining_ticks: 0,
            progress: 0.0,
            is_running: 0,
            completed_edge: 0,
            reserved: [0; 6],
            active_run_id: 0,
        };
        assert_eq!(vn_countdown_command(handle, 6, ticks, &raw mut snap), VN_OK);
        assert_eq!(snap.duration_ticks, 900_000_000);
        assert_eq!(vn_countdown_command(handle, 1, 0, &raw mut snap), VN_OK);
        assert_eq!(snap.is_running, 1);
        assert_eq!(vn_calendar_set_day_tick_enabled(handle, 1), VN_OK);
        assert_eq!(vn_countdown_destroy(handle), VN_OK);
        assert_eq!(vn_countdown_destroy(handle), VN_ERR_INVALID_ARG);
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

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_shims_pure_boundary_checks_are_miri_safe() {
        let mut rounded = -1i32;
        assert_eq!(
            vn_weather_service_round_temperature(f64::NAN, &raw mut rounded),
            VN_OK
        );
        assert_eq!(rounded, 0);

        let mut out_flag = 99u8;
        assert_eq!(vn_weather_can_refresh(1, 0, 1, 0, &raw mut out_flag), VN_OK);
        assert_eq!(out_flag, 1);

        let mut h = 0isize;
        assert_eq!(vn_ai_quota_notifications_create(&raw mut h), VN_OK);
        assert!(h > 0);
        assert_eq!(vn_ai_quota_notifications_destroy(h), VN_OK);
        assert_eq!(vn_ai_quota_notifications_destroy(0), VN_OK);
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
}
