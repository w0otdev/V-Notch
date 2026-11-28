//! M04 Platform Shell FFI exports (ABI 2.2 coarse UTF-8/POD API + frozen ABI 2.1 shims).

#[cfg(feature = "legacy-shims")]
mod legacy_shims;
mod pods;
mod shell_abi;
mod stateless_abi;

#[cfg(feature = "legacy-shims")]
pub use legacy_shims::*;
pub use pods::*;
pub use shell_abi::*;
pub use stateless_abi::*;

#[cfg(test)]
mod tests {
    use std::ptr::{null, null_mut};

    use crate::abi::{VnOwnedBytes, VnStatus, vn_free_bytes};

    use super::*;

    fn dispatch_req(
        coord: i64,
        op: u32,
        view: i32,
        id_arg: i64,
    ) -> (VnTransitionPlanPod, VnTransitionSnapshotPod) {
        let req = VnShellDispatchRequest {
            id_arg,
            op,
            flags: 0,
            view,
            shape: 0,
        };
        let mut plan = VnTransitionPlanPod::default();
        let mut snap = VnTransitionSnapshotPod::default();
        assert_eq!(
            vn_shell_coordinator_dispatch(coord, &raw const req, &raw mut plan, &raw mut snap),
            VnStatus::Ok as i32
        );
        (plan, snap)
    }

    #[test]
    fn abi_v2_shell_coordinator_and_events_roundtrip_under_miri() {
        let mut session = 0i64;
        assert_eq!(
            vn_shell_events_create(0, &raw mut session),
            VnStatus::Ok as i32
        );
        let mut coord = 0i64;
        assert_eq!(
            vn_shell_coordinator_create(session, &raw mut coord),
            VnStatus::Ok as i32
        );
        let (plan, snap) = dispatch_req(coord, 0, 2, 0);
        assert_eq!(snap.won, 1);
        assert_eq!(plan.should_dispatch, 1);
        let (_, done) = dispatch_req(coord, 1, 0, plan.transition_id);
        assert_eq!(done.current_view, 2);
        let (_, invis) = dispatch_req(coord, 9, 0, 0);
        assert_eq!(invis.is_effectively_visible, 0);

        let mut owned = VnOwnedBytes::empty();
        assert_eq!(
            vn_shell_events_poll(session, 16, &raw mut owned),
            VnStatus::Ok as i32
        );
        // SAFETY: `owned` was populated by `vn_shell_events_poll` with valid UTF-8 JSON bytes.
        let json = unsafe {
            assert!(!owned.ptr.is_null());
            std::str::from_utf8(std::slice::from_raw_parts(owned.ptr, owned.len as usize))
        };
        assert!(json.is_ok_and(|s| s.contains("invisibleSaveRequested")));
        vn_free_bytes(owned.ptr, owned.len);
        assert_eq!(vn_shell_coordinator_destroy(coord), VnStatus::Ok as i32);
        assert_eq!(vn_shell_events_destroy(session), VnStatus::Ok as i32);
    }

    #[test]
    fn abi_v2_compact_pill_and_state_steps_work_under_miri() {
        let mut coord = 0i64;
        assert_eq!(
            vn_shell_coordinator_create(0, &raw mut coord),
            VnStatus::Ok as i32
        );
        let acq = VnCompactPillRequest {
            expected_rev: 0,
            op: 0,
            slot_or_token: 2,
        };
        let mut pill = VnCompactPillOut::default();
        assert_eq!(
            vn_shell_compact_pill_command(coord, &raw const acq, &raw mut pill),
            VnStatus::Ok as i32
        );
        assert_eq!(pill.ok, 1);
        let rel = VnCompactPillRequest {
            expected_rev: 0,
            op: 1,
            slot_or_token: pill.token,
        };
        assert_eq!(
            vn_shell_compact_pill_command(coord, &raw const rel, &raw mut pill),
            VnStatus::Ok as i32
        );
        assert_eq!(pill.ok, 1);
        assert_eq!(vn_shell_coordinator_destroy(coord), VnStatus::Ok as i32);
    }

    #[test]
    fn abi_v2_idle_hide_step_works_under_miri() {
        let mut coord = 0i64;
        assert_eq!(
            vn_shell_coordinator_create(0, &raw mut coord),
            VnStatus::Ok as i32
        );
        let mut idle_out = VnIdleHideStepOut::default();
        let idle_req = VnIdleHideStepRequest {
            delay_ms: 1000,
            now_ms: 500,
            flags: 0b101,
            pad0: 0,
        };
        assert_eq!(
            vn_shell_step_idle_hide(coord, &raw const idle_req, &raw mut idle_out),
            VnStatus::Ok as i32
        );
        assert_eq!(idle_out.hidden, 0);
        assert_eq!(vn_shell_coordinator_destroy(coord), VnStatus::Ok as i32);
    }

    #[test]
    fn abi_v2_stateless_alignment_checks_under_miri() {
        let mut unaligned_buf = [0u8; 64];
        #[allow(
            clippy::cast_ptr_alignment,
            reason = "Intentional misaligned test pointer"
        )]
        let bad_ptr = unaligned_buf
            .as_mut_ptr()
            .wrapping_add(1)
            .cast::<VnScreenPosOut>();
        let screen_req = VnScreenPosRequest {
            origin_x: 100.0,
            origin_y: 20.0,
            local_x: 10.0,
            local_y: 5.0,
            dpi_scale_x: 1.5,
            dpi_scale_y: 1.5,
        };
        assert_eq!(
            vn_shell_calc_screen_geometry_v2(&raw const screen_req, bad_ptr),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(
            vn_shell_calc_screen_geometry_v2(null(), bad_ptr),
            VnStatus::InvalidArg as i32
        );
        let mut screen_out = VnScreenPosOut::default();
        assert_eq!(
            vn_shell_calc_screen_geometry_v2(&raw const screen_req, &raw mut screen_out),
            VnStatus::Ok as i32
        );
        assert_eq!(screen_out.finite, 1);
        assert!((screen_out.x - 115.0).abs() < 1e-9);
    }

    #[test]
    fn abi_v2_stateless_nav_and_hotkey_under_miri() {
        let raw = b"Timer, timer, Media, AIUsage, Unknown";
        let mut slices = [VnNavTabTokenSliceV2::default(); 8];
        let mut buf = VnNavTokenSliceBuffer {
            slices: slices.as_mut_ptr(),
            cap: 8,
            written: 0,
        };
        assert_eq!(
            vn_shell_nav_tabs_parse_unique_tokens_v2(
                raw.as_ptr(),
                u32::try_from(raw.len()).unwrap_or(0),
                &raw mut buf
            ),
            VnStatus::Ok as i32
        );
        assert_eq!(buf.written, 4);

        let hk = b"Ctrl+Shift+V";
        let mut hk_out = VnHotkeyParseOut::default();
        assert_eq!(
            vn_hotkey_parse_modifiers_utf8(
                hk.as_ptr(),
                u32::try_from(hk.len()).unwrap_or(0),
                &raw mut hk_out
            ),
            VnStatus::Ok as i32
        );
        assert_eq!(hk_out.valid, 1);
        assert_eq!(hk_out.mods, 6);
    }

    #[test]
    fn abi_v2_stateless_msc_xml_under_miri() {
        let xml = br#"<Icon Index="3" File="%SystemRoot%\system32\imageres.dll" />"#;
        let mut msc_out = VnMscIconParseOut::default();
        assert_eq!(
            vn_file_icon_parse_msc_icon_xml_utf8(
                xml.as_ptr(),
                u32::try_from(xml.len()).unwrap_or(0),
                &raw mut msc_out
            ),
            VnStatus::Ok as i32
        );
        assert_eq!(msc_out.matched, 1);
        assert_eq!(msc_out.index, 3);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_shims_packed_structs_and_null_guards_work_under_miri() {
        let mut reg = VnRoundedWindowRegionLegacy::default();
        assert_eq!(
            vn_window_calc_rounded_region(200.0, 40.0, 4.0, 12.0, 1.5, &raw mut reg),
            VnStatus::Ok as i32
        );
        let right = { reg.right };
        assert!(right > 0);

        let mut ext_flags = VnFileIconExtensionFlagsLegacy::default();
        let ext: Vec<u16> = ".png".encode_utf16().collect();
        assert_eq!(
            vn_file_icon_provider_classify_extension(ext.as_ptr(), 4, &raw mut ext_flags),
            VnStatus::Ok as i32
        );
        assert_eq!(ext_flags.is_image, 1);

        let mut err = 0i32;
        assert_eq!(
            vn_startup_set_enabled(2, null(), 0, &raw mut err),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(
            vn_process_priority_is_high(null(), 0, null_mut()),
            VnStatus::InvalidArg as i32
        );
    }

    fn unaligned_mut<T>(buf: &mut [u8; 64]) -> *mut T {
        #[allow(
            clippy::cast_ptr_alignment,
            reason = "Intentional misaligned test pointer"
        )]
        buf.as_mut_ptr().wrapping_add(1).cast::<T>()
    }

    #[test]
    fn abi_v2_invalid_out_ptr_causes_zero_state_mutation_under_miri() {
        let mut coord = 0i64;
        assert_eq!(
            vn_shell_coordinator_create(0, &raw mut coord),
            VnStatus::Ok as i32
        );
        let mut unaligned = [0u8; 64];
        let bad_pill = unaligned_mut::<VnCompactPillOut>(&mut unaligned);
        let acq = VnCompactPillRequest {
            expected_rev: 0,
            op: 0,
            slot_or_token: 2,
        };
        assert_eq!(
            vn_shell_compact_pill_command(coord, &raw const acq, bad_pill),
            VnStatus::InvalidArg as i32
        );
        let check = VnCompactPillRequest {
            expected_rev: 0,
            op: 3,
            slot_or_token: 0,
        };
        let mut pill = VnCompactPillOut::default();
        assert_eq!(
            vn_shell_compact_pill_command(coord, &raw const check, &raw mut pill),
            VnStatus::Ok as i32
        );
        assert_eq!((pill.rev, pill.token), (0, 0));
        assert_eq!(vn_shell_coordinator_destroy(coord), VnStatus::Ok as i32);
    }

    #[test]
    fn abi_v2_invalid_out_ptr_on_io_and_owned_bytes_under_miri() {
        assert_eq!(
            vn_shell_events_create(0, null_mut()),
            VnStatus::InvalidArg as i32
        );
        let dev = br"\\.\DISPLAY1";
        let mut unaligned = [0u8; 64];
        let bad_bytes = unaligned_mut::<VnOwnedBytes>(&mut unaligned);
        assert_eq!(
            vn_monitor_get_device_id_utf8(
                dev.as_ptr(),
                u32::try_from(dev.len()).unwrap_or(0),
                bad_bytes
            ),
            VnStatus::InvalidArg as i32
        );

        let mut wheel = VnVolumeWheelStateV2::default();
        let wheel_req = VnVolumeWheelStepRequest {
            now_utc_ticks: 1000,
            raw_delta: 120,
            indicator_active: 1,
            reserved: [0; 3],
        };
        assert_eq!(
            vn_shell_step_volume_wheel_v2(&raw mut wheel, &raw const wheel_req, null_mut()),
            VnStatus::InvalidArg as i32
        );
        assert_eq!((wheel.last_wheel_utc_ticks, wheel.is_wheel_active), (0, 0));
    }

    #[test]
    fn abi_v2_nav_tabs_and_notch_position_edges_under_miri() {
        let csv: String = (0..70)
            .map(|i| format!("tab{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut slices = vec![VnNavTabTokenSliceV2::default(); 75];
        let mut buf = VnNavTokenSliceBuffer {
            slices: slices.as_mut_ptr(),
            cap: 75,
            written: 0,
        };
        assert_eq!(
            vn_shell_nav_tabs_parse_unique_tokens_v2(
                csv.as_ptr(),
                u32::try_from(csv.len()).unwrap_or(0),
                &raw mut buf
            ),
            VnStatus::Ok as i32
        );
        assert_eq!(buf.written, 70);

        let bad_req = VnNotchPositionRequest {
            x_frac: 0.5,
            y_frac: 0.0,
            scr_x: 0,
            scr_y: 0,
            scr_w: -100,
            scr_h: 1080,
            notch_w: 200,
            notch_h: 32,
        };
        let (mut ox, mut oy) = (0i32, 0i32);
        assert_eq!(
            vn_notch_position_resolve(&raw const bad_req, &raw mut ox, &raw mut oy),
            VnStatus::InvalidArg as i32
        );
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_shims_validate_out_ptrs_and_large_nav_tabs_under_miri() {
        let (mut slot, mut tok, mut next, mut rev) = (0i32, 0i32, 1i32, 0i64);
        assert_eq!(
            vn_compact_pill_try_acquire(
                2,
                &raw mut slot,
                &raw mut tok,
                &raw mut next,
                &raw mut rev,
                null_mut(),
                &raw mut slot,
                &raw mut tok
            ),
            VnStatus::InvalidArg as i32
        );
        assert_eq!((slot, tok, next, rev), (0, 0, 1, 0));

        let csv: Vec<u16> = (0..70)
            .map(|i| format!("k{i}"))
            .collect::<Vec<_>>()
            .join(",")
            .encode_utf16()
            .collect();
        let mut out = vec![VnNavTabTokenSliceLegacy::default(); 72];
        let mut written = 0i32;
        assert_eq!(
            vn_nav_tabs_parse_unique_tokens(
                csv.as_ptr(),
                i32::try_from(csv.len()).unwrap_or(0),
                out.as_mut_ptr(),
                72,
                &raw mut written
            ),
            VnStatus::Ok as i32
        );
        assert_eq!(written, 70);
    }

    #[cfg(not(miri))]
    #[test]
    fn win32_live_process_snapshot_and_startup_probe_succeed() {
        let mut entries = [VnProcessEntry::default(); 8];
        let mut written = 0i32;
        let mut total = 0i32;
        assert_eq!(
            vn_process_snapshot(entries.as_mut_ptr(), 8, &raw mut written, &raw mut total),
            VnStatus::Ok as i32
        );
        assert!(total > 0);
        assert!(written > 0 && written <= 8);

        let mut info = VnProcessInfoOut::default();
        let self_pid = std::process::id();
        assert_eq!(
            vn_process_resolver_get_name_and_exec_utf8(self_pid, &raw mut info),
            VnStatus::Ok as i32
        );
        assert!(info.name_utf8.len > 0 && info.exec_utf8.len > 0);
        vn_free_bytes(info.name_utf8.ptr, info.name_utf8.len);
        vn_free_bytes(info.exec_utf8.ptr, info.exec_utf8.len);
    }
}
