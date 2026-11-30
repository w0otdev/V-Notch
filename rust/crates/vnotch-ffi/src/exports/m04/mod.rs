//! M04 Platform Shell FFI exports (ABI 2.2 coarse UTF-8/POD API + frozen ABI 2.1 shims).

#[cfg(feature = "legacy-shims")]
mod legacy_shims;
mod pods;
mod shell_abi;
mod stateless_abi;
mod win32_abi;

#[cfg(feature = "legacy-shims")]
pub use legacy_shims::*;
pub use pods::*;
pub use shell_abi::*;
pub use stateless_abi::*;
pub use win32_abi::*;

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
        let mut unaligned_buf = AlignedTestBuf([0u8; 64]);
        let bad_ptr = unaligned_mut::<VnScreenPosOut>(&mut unaligned_buf);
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
        assert_eq!(err, 87);
        assert_eq!(
            vn_process_priority_is_high(null(), 0, null_mut()),
            VnStatus::InvalidArg as i32
        );
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_startup_set_enabled_sets_invalid_arg_win32_error_under_miri() {
        for (enable, len) in [(2u8, 0i32), (1, 0), (1, -1), (1, 1), (0, -1), (0, 1)] {
            let mut err = 0i32;
            assert_eq!(
                vn_startup_set_enabled(enable, null(), len, &raw mut err),
                VnStatus::InvalidArg as i32
            );
            assert_eq!(err, 87);
        }
        let blank: [u16; 2] = [u16::from(b' '), u16::from(b'\t')];
        let mut err = 0i32;
        assert_eq!(
            vn_startup_set_enabled(1, blank.as_ptr(), 2, &raw mut err),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(err, 87);
        let quoted: [u16; 3] = [u16::from(b'a'), u16::from(b'"'), u16::from(b'b')];
        err = 0;
        assert_eq!(
            vn_startup_set_enabled(1, quoted.as_ptr(), 3, &raw mut err),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(err, 87);
    }

    #[test]
    fn abi_v2_ui_scheduled_timer_math_roundtrip_under_miri() {
        let mut due = 0i64;
        assert_eq!(
            vn_ui_scheduled_timer_compute_due_timestamp(1000, 0.5, 10_000_000, &raw mut due),
            VnStatus::Ok as i32
        );
        assert_eq!(due, 5_001_000);
        assert_eq!(
            vn_ui_scheduled_timer_compute_due_timestamp(1000, 0.5, 10_000_000, null_mut()),
            VnStatus::InvalidArg as i32
        );

        let mut delay_ms = 0.0f64;
        assert_eq!(
            vn_ui_scheduled_timer_compute_wakeup_delay_ms(
                5_001_000,
                1000,
                10_000_000,
                &raw mut delay_ms
            ),
            VnStatus::Ok as i32
        );
        assert!((delay_ms - 500.0).abs() < f64::EPSILON);
        assert_eq!(
            vn_ui_scheduled_timer_compute_wakeup_delay_ms(5_001_000, 1000, 10_000_000, null_mut()),
            VnStatus::InvalidArg as i32
        );
    }

    fn slice_token(csv: &str, s: VnNavTabTokenSliceV2) -> &str {
        let off = usize::try_from(s.offset).unwrap_or(0);
        let len = usize::try_from(s.length).unwrap_or(0);
        &csv[off..off + len]
    }

    #[test]
    fn abi_v2_nav_tabs_overflow_populates_written_and_retries_under_miri() {
        let csv: String = (0..70)
            .map(|i| format!("Tab{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let len = u32::try_from(csv.len()).unwrap_or(0);
        let mut stack = [VnNavTabTokenSliceV2::default(); 64];
        let mut buf = VnNavTokenSliceBuffer {
            slices: stack.as_mut_ptr(),
            cap: 64,
            written: 0,
        };
        assert_eq!(
            vn_shell_nav_tabs_parse_unique_tokens_v2(csv.as_ptr(), len, &raw mut buf),
            VnStatus::BufferTooSmall as i32
        );
        assert_eq!(buf.written, 70);

        let mut heap = vec![VnNavTabTokenSliceV2::default(); buf.written as usize];
        buf.slices = heap.as_mut_ptr();
        buf.cap = buf.written;
        buf.written = 0;
        assert_eq!(
            vn_shell_nav_tabs_parse_unique_tokens_v2(csv.as_ptr(), len, &raw mut buf),
            VnStatus::Ok as i32
        );
        assert_eq!(buf.written, 70);
        assert_eq!(slice_token(&csv, heap[0]), "Tab0");
        assert_eq!(slice_token(&csv, heap[69]), "Tab69");
    }

    #[test]
    fn abi_v2_startup_set_enabled_utf8_invalid_args_set_win32_87_under_miri() {
        for (enable, len) in [(2u8, 0u32), (1, 0), (0, 1)] {
            let mut win32 = 0i32;
            assert_eq!(
                vn_startup_set_enabled_utf8(enable, null(), len, &raw mut win32),
                VnStatus::InvalidArg as i32
            );
            assert_eq!(win32, 87);
        }
        for bad in [b"  \t".as_slice(), b"C:\\a\"b.exe".as_slice()] {
            let mut win32 = 0i32;
            assert_eq!(
                vn_startup_set_enabled_utf8(
                    1,
                    bad.as_ptr(),
                    u32::try_from(bad.len()).unwrap_or(0),
                    &raw mut win32
                ),
                VnStatus::InvalidArg as i32
            );
            assert_eq!(win32, 87);
        }
    }

    #[test]
    fn abi_v2_centered_bounds_work_under_miri() {
        let req = VnCenteredBoundsRequest {
            width_dip: 400.0,
            height_dip: 300.0,
            dpi_scale: 1.5,
            screen_left: 100,
            screen_width: 1920,
        };
        let mut out = VnCenteredBoundsOut::default();
        assert_eq!(
            vn_shell_calc_centered_bounds_v2(&raw const req, &raw mut out),
            0
        );
        assert_eq!((out.x, out.width, out.height), (760, 600, 450));
    }

    #[test]
    fn abi_v2_expanded_width_and_visibility_work_under_miri() {
        let mut width = 0.0f64;
        assert_eq!(vn_shell_compute_expanded_width_v2(1, &raw mut width), 0);
        assert!((width - 328.0).abs() < f64::EPSILON);
        assert_eq!(vn_shell_compute_expanded_width_v2(3, &raw mut width), 0);
        assert!((width - 480.0).abs() < f64::EPSILON);

        let mut vis = 0u8;
        assert_eq!(vn_shell_is_effectively_visible_v2(1, &raw mut vis), 0);
        assert_eq!(vis, 1);
        assert_eq!(vn_shell_is_effectively_visible_v2(3, &raw mut vis), 0);
        assert_eq!(vis, 0);
    }

    #[test]
    fn abi_v2_zorder_policies_work_under_miri() {
        let z_req = VnZOrderThrottleRequest {
            now_tick: 120,
            last_tick: 100,
            throttle_ms: 80,
            force: 0,
            reserved: [0; 7],
        };
        let mut throttle = 0u8;
        assert_eq!(
            vn_shell_zorder_should_throttle_topmost_v2(&raw const z_req, &raw mut throttle),
            VnStatus::Ok as i32
        );
        assert_eq!(throttle, 1);

        let (mut first, mut rem) = (0i64, 0i64);
        assert_eq!(
            vn_shell_zorder_compute_burst_delays_v2(600, 1, &raw mut first, &raw mut rem),
            VnStatus::Ok as i32
        );
        assert_eq!((first, rem), (250, 350));
        assert_eq!(
            vn_shell_zorder_compute_burst_delays_v2(-1, 1, &raw mut first, &raw mut rem),
            VnStatus::InvalidArg as i32
        );

        let mut proc_fg = 0u8;
        assert_eq!(
            vn_shell_zorder_should_process_foreground_v2(3, 123, 456, &raw mut proc_fg),
            VnStatus::Ok as i32
        );
        assert_eq!(proc_fg, 1);
    }

    #[test]
    fn abi_v2_file_icon_and_blocked_class_policies_work_under_miri() {
        let unc = b"\\\\server\\share\\file.txt";
        let mut can_probe = 1u8;
        assert_eq!(
            vn_file_icon_can_probe_local_path_v2(unc.as_ptr(), 23, &raw mut can_probe),
            VnStatus::Ok as i32
        );
        assert_eq!(can_probe, 0);

        let mut evict = -1i32;
        assert_eq!(
            vn_file_icon_compute_evict_count_v2(100, 128, &raw mut evict),
            VnStatus::Ok as i32
        );
        assert_eq!(evict, 0);
        assert_eq!(
            vn_file_icon_compute_evict_count_v2(150, 128, &raw mut evict),
            VnStatus::Ok as i32
        );
        assert_eq!(evict, 32);

        let cls = b"Shell_TrayWnd";
        let mut blocked = 0u8;
        assert_eq!(
            vn_shell_fullscreen_is_blocked_class_utf8(cls.as_ptr(), 13, &raw mut blocked),
            VnStatus::Ok as i32
        );
        assert_eq!(blocked, 1);
    }

    #[test]
    fn abi_v2_hover_configure_updates_bounds_and_steps_under_miri() {
        let mut coord = 0i64;
        assert_eq!(
            vn_shell_coordinator_create(0, &raw mut coord),
            VnStatus::Ok as i32
        );
        let cfg = VnHoverConfigureRequest {
            notch_left: 100.0,
            notch_top: 0.0,
            notch_width: 200.0,
            notch_height: 32.0,
            hover_zone_margin: 50,
            flags: 1 | 4,
        };
        assert_eq!(vn_shell_hover_configure(coord, &raw const cfg), 0);
        let s1 = VnHoverStepRequest {
            px: 150.0,
            py: 10.0,
            now_ms: 1000,
        };
        let s2 = VnHoverStepRequest {
            px: 150.0,
            py: 10.0,
            now_ms: 1200,
        };
        let mut out = VnHoverStepOut::default();
        assert_eq!(vn_shell_step_hover(coord, &raw const s1, &raw mut out), 0);
        assert_eq!(out.hovering, 0);
        assert_eq!(vn_shell_step_hover(coord, &raw const s2, &raw mut out), 0);
        assert_eq!((out.hovering, out.enter_edge), (1, 1));
        assert_eq!(vn_shell_coordinator_destroy(coord), 0);
    }

    #[test]
    fn abi_v2_events_poll_empty_returns_empty_owned_bytes_under_miri() {
        let mut session = 0i64;
        assert_eq!(vn_shell_events_create(0, &raw mut session), 0);
        let mut owned = VnOwnedBytes {
            ptr: std::ptr::NonNull::<u8>::dangling().as_ptr(),
            len: 99,
            _reserved: 0,
        };
        assert_eq!(vn_shell_events_poll(session, 16, &raw mut owned), 0);
        assert!(owned.ptr.is_null());
        assert_eq!(owned.len, 0);
        assert_eq!(vn_shell_events_destroy(session), 0);
    }

    #[test]
    fn abi_v2_idle_hide_sync_flags_work_under_miri() {
        let mut coord = 0i64;
        assert_eq!(vn_shell_coordinator_create(0, &raw mut coord), 0);
        let sync_frozen = VnIdleHideStepRequest::FLAG_ENABLED
            | VnIdleHideStepRequest::FLAG_FROZEN
            | VnIdleHideStepRequest::FLAG_EMPTY_AND_IDLE
            | VnIdleHideStepRequest::FLAG_CURRENT_HIDDEN
            | VnIdleHideStepRequest::FLAG_SYNC_HIDDEN;
        let mut out = VnIdleHideStepOut::default();
        let req = VnIdleHideStepRequest {
            delay_ms: 500,
            now_ms: 0,
            flags: sync_frozen,
            pad0: 0,
        };
        assert_eq!(
            vn_shell_step_idle_hide(coord, &raw const req, &raw mut out),
            0
        );
        assert_eq!((out.hidden, out.changed), (1, 0));
        let unfrozen = VnIdleHideStepRequest {
            now_ms: 11_000,
            flags: sync_frozen & !VnIdleHideStepRequest::FLAG_FROZEN,
            ..req
        };
        assert_eq!(
            vn_shell_step_idle_hide(coord, &raw const unfrozen, &raw mut out),
            0
        );
        assert_eq!((out.hidden, out.changed), (1, 0));
        assert_eq!(vn_shell_coordinator_destroy(coord), 0);
    }

    #[test]
    fn abi_v2_scaled_pixels_and_anchor_ratio_work_under_miri() {
        let mut px = 0i32;
        assert_eq!(vn_shell_calc_scaled_pixels_v2(100.5, 1.5, &raw mut px), 0);
        assert_eq!(px, 151);
        assert_eq!(
            vn_shell_calc_scaled_pixels_v2(100.0, 0.0, &raw mut px),
            VnStatus::InvalidArg as i32
        );

        let mut ratio = -1.0f64;
        assert_eq!(
            vn_notch_position_from_anchor_v2(960.0, 0, 1920, &raw mut ratio),
            0
        );
        assert!((ratio - 0.5).abs() < f64::EPSILON);
        assert_eq!(
            vn_notch_position_from_anchor_v2(960.0, 0, 0, &raw mut ratio),
            VnStatus::InvalidArg as i32
        );
    }

    #[cfg(not(miri))]
    #[test]
    fn abi_v2_fullscreen_sync_clears_hidden_when_suppressed() {
        let mut coord = 0i64;
        assert_eq!(vn_shell_coordinator_create(0, &raw mut coord), 0);
        let req = VnFullscreenEvalRequest {
            fg_hwnd: 0,
            notch_hwnd: 0,
            now_ms: 1000,
            flags: VnFullscreenEvalRequest::FLAG_HIDE_EXCLUSIVE
                | VnFullscreenEvalRequest::FLAG_HIDE_WINDOWED
                | VnFullscreenEvalRequest::FLAG_SUPPRESSED
                | VnFullscreenEvalRequest::FLAG_CURRENT_HIDDEN
                | VnFullscreenEvalRequest::FLAG_SYNC_HIDDEN,
            pad0: 0,
        };
        let mut out = VnFullscreenEvalOut::default();
        assert_eq!(
            vn_shell_eval_fullscreen(coord, &raw const req, &raw mut out),
            0
        );
        assert_eq!((out.hidden, out.changed), (0, 1));
        assert_eq!(vn_shell_coordinator_destroy(coord), 0);
    }

    #[repr(C, align(16))]
    struct AlignedTestBuf([u8; 64]);

    fn unaligned_mut<T>(buf: &mut AlignedTestBuf) -> *mut T {
        #[allow(
            clippy::cast_ptr_alignment,
            reason = "Intentional misaligned test pointer (16-byte base + 1 byte)"
        )]
        buf.0.as_mut_ptr().wrapping_add(1).cast::<T>()
    }

    #[test]
    fn abi_v2_invalid_out_ptr_causes_zero_state_mutation_under_miri() {
        let mut coord = 0i64;
        assert_eq!(
            vn_shell_coordinator_create(0, &raw mut coord),
            VnStatus::Ok as i32
        );
        let mut unaligned = AlignedTestBuf([0u8; 64]);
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
        let mut unaligned = AlignedTestBuf([0u8; 64]);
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

    #[test]
    fn abi_v2_cleanup_guid_and_atomic_work_under_miri() {
        let guid = b"0123456789abcdefABCDEF0123456789";
        let mut flag = 0u8;
        assert_eq!(
            vn_app_file_cleanup_is_guid_name_v2(
                guid.as_ptr(),
                u32::try_from(guid.len()).unwrap(),
                &raw mut flag
            ),
            0
        );
        assert_eq!(flag, 1);

        let name = b"app.0123456789abcdefABCDEF0123456789.tmp";
        let dest = b"app";
        let pair = VnTwoUtf8SlicesRequest {
            first_utf8: name.as_ptr(),
            second_utf8: dest.as_ptr(),
            first_len: u32::try_from(name.len()).unwrap(),
            second_len: u32::try_from(dest.len()).unwrap(),
        };
        assert_eq!(
            vn_app_file_cleanup_is_atomic_temporary_v2(&raw const pair, &raw mut flag),
            0
        );
        assert_eq!(flag, 1);
    }

    #[test]
    fn abi_v2_cleanup_candidate_and_path_work_under_miri() {
        let mut flag = 0u8;
        let cand = VnCleanupCandidateRequest {
            age_ticks: 50,
            min_age_ticks: 20,
            retention_ticks: 100,
            total_bytes: 600,
            max_bytes: 500,
        };
        assert_eq!(
            vn_app_file_cleanup_should_delete_candidate_v2(&raw const cand, &raw mut flag),
            0
        );
        assert_eq!(flag, 1);

        let paths = VnTwoUtf8SlicesRequest {
            first_utf8: b"C:\\App\\sub".as_ptr(),
            second_utf8: b"c:\\app".as_ptr(),
            first_len: 10,
            second_len: 6,
        };
        assert_eq!(
            vn_app_file_cleanup_is_path_relation_protected_v2(&raw const paths, &raw mut flag),
            0
        );
        assert_eq!(flag, 1);
    }

    #[test]
    fn abi_v2_coalesce_and_text_policy_work_under_miri() {
        let (mut flag, mut flag2) = (0u8, 0u8);
        assert_eq!(
            vn_coalescing_action_queue_evaluate_post_v2(0, 0, &raw mut flag, &raw mut flag2),
            0
        );
        assert_eq!((flag, flag2), (1, 1));

        let mut spec = VnOwnedBytes::empty();
        assert_eq!(
            vn_text_build_font_spec_v2(b"Inter".as_ptr(), 5, &raw mut spec),
            0
        );
        assert!(spec.len > 0);
        vn_free_bytes(spec.ptr, spec.len);

        let (mut weight, mut pol) = (0i32, VnTextRenderingPolicyV2::default());
        assert_eq!(vn_text_snap_bundled_weight_v2(450, 1, &raw mut weight), 0);
        assert_eq!(weight, 500);
        assert_eq!(
            vn_text_resolve_rendering_policy_v2(0, 0, 1, &raw mut pol),
            0
        );
        assert_eq!((pol.rendering_mode, pol.hinting_mode), (2, 2));
    }

    #[test]
    fn abi_v2_win32_exports_reject_null_and_invalid_args_under_miri() {
        let invalid = VnStatus::InvalidArg as i32;
        for rc in [
            vn_win32_get_foreground_window(null_mut()),
            vn_win32_get_dpi_for_monitor(0, 0, null_mut(), null_mut()),
            vn_win32_set_window_pos_v2(null()),
            vn_win32_register_hotkey_v2(null(), null_mut()),
            vn_win32_capture_screen_rect_v2(null()),
            vn_win32_set_rounded_window_region_v2(null()),
            vn_win32_send_message_timeout_v2(null(), null_mut(), null_mut()),
            vn_win32_win_event_hook_install_v2(null(), null_mut()),
            vn_win32_create_hard_link_utf8(null(), null_mut()),
            vn_win32_get_window_text_utf8(0, null_mut()),
            vn_win32_get_class_name_utf8(0, null_mut()),
        ] {
            assert_eq!(rc, invalid);
        }
    }

    #[test]
    fn abi_v2_empty_utf8_and_zero_cap_enum_work_under_miri() {
        let mut spec = VnOwnedBytes::empty();
        assert_eq!(vn_text_build_font_spec_v2(null(), 0, &raw mut spec), 0);
        assert!(spec.len > 0);
        vn_free_bytes(spec.ptr, spec.len);

        let invalid = VnStatus::InvalidArg as i32;
        let (mut buf, mut written, mut slot, mut err) = ([0i64; 2], 0i32, 99i32, 99i32);
        assert_eq!(
            vn_win32_enum_top_level_windows(buf.as_mut_ptr(), 0, &raw mut written),
            invalid
        );
        assert_eq!(
            vn_win32_enum_child_windows(0, buf.as_mut_ptr(), 0, &raw mut written),
            invalid
        );
        assert_eq!(
            vn_win32_keyboard_hook_install_v2(0, 0, &raw mut slot, &raw mut err),
            invalid
        );
        assert_eq!((slot, err), (-1, 0));

        slot = 99;
        let wreq = VnWinEventHookInstallRequest {
            event_min: 3,
            event_max: 3,
            callback: 0,
            context: 0,
        };
        assert_eq!(
            vn_win32_win_event_hook_install_v2(&raw const wreq, &raw mut slot),
            invalid
        );
        assert_eq!(slot, -1);
    }

    #[cfg(not(miri))]
    #[test]
    fn win32_promoted_and_new_os_queries_succeed() {
        let (mut pid, mut tid, mut seq, mut dpi) = (0i64, 0u32, 0u32, 0u32);
        assert_eq!(vn_win32_get_current_process(&raw mut pid), 0);
        assert_eq!(vn_win32_get_current_thread_id(&raw mut tid), 0);
        assert_eq!(vn_win32_get_clipboard_sequence_number(&raw mut seq), 0);
        assert!(pid != 0 && tid != 0);

        let mut fg = 0i64;
        assert_eq!(vn_win32_get_foreground_window(&raw mut fg), 0);
        if fg != 0 {
            assert_eq!(vn_win32_get_dpi_for_window(fg, &raw mut dpi), 0);
            assert!(dpi >= 96);
        }
    }

    #[cfg(not(miri))]
    #[test]
    fn win32_timer_wait_display_and_hooks_match_contract() {
        let mut hz = 0u32;
        assert_eq!(
            vn_win32_get_display_frequency_utf8(null(), 0, &raw mut hz),
            0
        );
        assert!(hz > 0);

        let (mut children, mut written) = ([0i64; 4], 0i32);
        assert_eq!(
            vn_win32_enum_child_windows(0, children.as_mut_ptr(), 4, &raw mut written),
            0
        );

        let (mut timer, mut wait_res) = (0i64, 0i32);
        assert_eq!(vn_win32_create_high_resolution_timer(&raw mut timer), 0);
        assert_ne!(timer, 0);
        assert_eq!(
            vn_win32_wait_for_any_of_two(timer, timer, 0, &raw mut wait_res),
            0
        );
        assert_eq!(wait_res, 258);
        assert_eq!(
            vn_win32_wait_for_any_of_two(-123_456, -123_456, 0, &raw mut wait_res),
            VnStatus::Fail as i32
        );
        assert_eq!(wait_res, -1);
        // SAFETY: `timer` was returned by `vn_win32_create_high_resolution_timer`.
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(
                timer as windows_sys::Win32::Foundation::HANDLE,
            )
        };
    }

    #[cfg(not(miri))]
    #[test]
    fn win32_win_event_hook_supports_eight_slots() {
        extern "system" fn dummy_event_cb(_ctx: i64, _evt: u32, _hwnd: i64) {}
        let req = VnWinEventHookInstallRequest {
            event_min: 3,
            event_max: 3,
            callback: dummy_event_cb as *const () as usize,
            context: 0x1234,
        };
        let mut slots = [-1i32; 8];
        for slot in &mut slots {
            assert_eq!(vn_win32_win_event_hook_install_v2(&raw const req, slot), 0);
            assert!((0..8).contains(slot));
        }
        let mut overflow = -1i32;
        assert_eq!(
            vn_win32_win_event_hook_install_v2(&raw const req, &raw mut overflow),
            VnStatus::LimitExceeded as i32
        );
        assert_eq!(overflow, -1);
        for slot in slots {
            assert_eq!(vn_win32_win_event_hook_uninstall(slot), 0);
        }
    }
}
