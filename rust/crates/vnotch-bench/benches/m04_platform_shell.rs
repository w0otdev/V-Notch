//! Criterion microbenchmarks for M04 Platform Shell (`vnotch-core::platform` and `vnotch_rust`).
#![allow(
    missing_docs,
    reason = "criterion_group! macro generates an undocumented pub fn benches()"
)]
#![allow(
    clippy::undocumented_unsafe_blocks,
    reason = "Benchmark harness calls FFI exports with stack-allocated aligned POD buffers"
)]

use std::hint::black_box;

use criterion::measurement::WallTime;
use criterion::{BenchmarkGroup, Criterion, criterion_group, criterion_main};
use vnotch_core::platform::{
    CompactPillArbiter, CompactPillSlot, DragPositionRequest, DragReleaseInput, DragStepInput,
    GestureMoveInput, HoverState, NavTabTokenSlice, NotchGeometryRequest, NotchView,
    NotificationDragState, RoundedRegionRequest, ScreenPositionRequest, ShellCoordinator,
    SpotlightKeyEvent, SpotlightKeyboardConfig, SpotlightKeyboardState, TopEdgeZoneInput,
    TranslationClampRequest, VolumeWheelState, calc_rounded_window_region,
    can_probe_local_filesystem_path, clamp_translation_placement, classify_file_icon_extension,
    compute_notch_geometry, compute_screen_position, compute_translation_drag_position,
    eval_notification_drag_release, evaluate_gesture_move, greeting_uses_vietnamese,
    is_high_process_priority, is_in_top_edge_reveal_zone, is_raw_mouse_left_button_down,
    parse_hotkey_modifiers_utf8, parse_msc_icon_xml, parse_unique_tokens_utf8_into,
    step_notification_drag, step_volume_wheel,
};
use vnotch_rust::{
    VnCompactPillOut, VnCompactPillRequest, VnProcessEntry, VnShellDispatchRequest,
    VnTransitionPlanPod, VnTransitionSnapshotPod, vn_desktop_edge_probe_notch_obscured,
    vn_process_snapshot, vn_shell_compact_pill_command, vn_shell_coordinator_create,
    vn_shell_coordinator_destroy, vn_shell_coordinator_dispatch,
};

fn bench_coordinator_transitions(group: &mut BenchmarkGroup<'_, WallTime>) {
    group.bench_function("coordinator_request_and_complete", |b| {
        let mut coord = ShellCoordinator::new();
        b.iter(|| {
            let req = coord
                .transitions
                .request_view(NotchView::Media, "Bench", true);
            if let Some(plan) = req.plan {
                black_box(coord.transitions.complete_transition(plan.transition_id));
            }
            let back = coord
                .transitions
                .request_view(NotchView::Compact, "BenchReset", false);
            if let Some(plan) = back.plan {
                black_box(coord.transitions.complete_transition(plan.transition_id));
            }
        });
    });

    group.bench_function("coordinator_spotlight_handoff", |b| {
        let mut coord = ShellCoordinator::new();
        b.iter(|| {
            let (sid, snap) = coord.transitions.begin_spotlight_handoff();
            black_box(snap);
            black_box(coord.transitions.complete_spotlight_handoff(sid, true));
        });
    });

    group.bench_function("compact_pill_arbiter_acquire_release", |b| {
        let mut arbiter = CompactPillArbiter::new();
        b.iter(|| {
            let acq = arbiter.try_acquire(black_box(CompactPillSlot::Volume));
            black_box(acq);
            arbiter.release(acq.token);
        });
    });
}

fn bench_ffi_coordinator(group: &mut BenchmarkGroup<'_, WallTime>) {
    let mut coord_handle = 0i64;
    let created = vn_shell_coordinator_create(0, &raw mut coord_handle);
    if created != 0 || coord_handle <= 0 {
        return;
    }
    group.bench_function("ffi_coordinator_dispatch_and_pill", |b| {
        let req = VnShellDispatchRequest {
            id_arg: 0,
            op: 8,
            flags: 0,
            view: 0,
            shape: 0,
        };
        let pill_req = VnCompactPillRequest {
            expected_rev: 0,
            op: 0,
            slot_or_token: 2,
        };
        let mut plan = VnTransitionPlanPod::default();
        let mut snap = VnTransitionSnapshotPod::default();
        let mut pill_out = VnCompactPillOut::default();
        b.iter(|| {
            let _ = vn_shell_coordinator_dispatch(
                coord_handle,
                &raw const req,
                &raw mut plan,
                &raw mut snap,
            );
            let _ =
                vn_shell_compact_pill_command(coord_handle, &raw const pill_req, &raw mut pill_out);
            black_box((plan, snap, pill_out));
        });
    });
    let _ = vn_shell_coordinator_destroy(coord_handle);
}

fn bench_shell_coordinator_and_arbiter(c: &mut Criterion) {
    let mut group = c.benchmark_group("m04_shell_coordinator_and_arbiter");
    bench_coordinator_transitions(&mut group);
    bench_ffi_coordinator(&mut group);
    group.finish();
}

fn bench_keyboard_and_raw_mouse(group: &mut BenchmarkGroup<'_, WallTime>) {
    group.bench_function("spotlight_keyboard_process_key", |b| {
        let mut state = SpotlightKeyboardState::default();
        let cfg = SpotlightKeyboardConfig {
            enabled: true,
            fallback: true,
            open: true,
            escape_session: 1,
        };
        let mut tick = 100u32;
        b.iter(|| {
            tick = tick.wrapping_add(10);
            black_box(state.process(
                cfg,
                SpotlightKeyEvent {
                    vk_code: black_box(0x41),
                    flags: 0,
                    time: tick,
                    message: 0x0100,
                },
            ));
        });
    });

    group.bench_function("raw_mouse_wm_input_left_down_48b", |b| {
        let mut packet = [0u8; 48];
        packet[4..8].copy_from_slice(&48u32.to_le_bytes());
        packet[28] = 1;
        b.iter(|| {
            let down = is_raw_mouse_left_button_down(black_box(&packet), 8);
            assert!(down);
            black_box(down);
        });
    });
}

fn bench_gesture_and_wheel(group: &mut BenchmarkGroup<'_, WallTime>) {
    group.bench_function("gesture_move_step", |b| {
        b.iter(|| {
            black_box(evaluate_gesture_move(black_box(GestureMoveInput {
                start_x: 100.0,
                start_y: 20.0,
                current_x: 185.0,
                current_y: 26.0,
                elapsed_ms: 95.0,
            })))
        });
    });

    group.bench_function("volume_wheel_step", |b| {
        let mut state = VolumeWheelState::default();
        let mut ticks = 10_000_000i64;
        b.iter(|| {
            ticks += 200_000;
            black_box(step_volume_wheel(&mut state, 120, ticks, true));
        });
    });
}

fn bench_notification_drag(group: &mut BenchmarkGroup<'_, WallTime>) {
    group.bench_function("notification_drag_step_and_release", |b| {
        let mut drag = NotificationDragState::default();
        let mut ts = 1_000_000i64;
        b.iter(|| {
            ts += 160_000;
            let step = step_notification_drag(
                &mut drag,
                DragStepInput {
                    point_x: 280.0,
                    point_y: 12.0,
                    origin_x: 200.0,
                    origin_y: 10.0,
                    timestamp: ts,
                },
            );
            let rel = eval_notification_drag_release(DragReleaseInput {
                point_x: 280.0,
                origin_x: 200.0,
                last_timestamp: ts - 160_000,
                timestamp: ts,
                velocity: drag.velocity,
                is_dragging: drag.is_dragging,
            });
            drag.is_dragging = false;
            black_box((step, rel));
        });
    });
}

fn bench_hover_and_hotkey(group: &mut BenchmarkGroup<'_, WallTime>) {
    group.bench_function("hover_and_top_edge_step", |b| {
        let mut hover = HoverState::new(12);
        hover.update_bounds((800.0, 0.0, 320.0, 38.0));
        let mut now = 1000i64;
        b.iter(|| {
            now += 16;
            let zone = is_in_top_edge_reveal_zone(TopEdgeZoneInput {
                notch_left: 800.0,
                notch_top: 0.0,
                notch_width: 320.0,
                notch_height: 38.0,
                hover_zone_margin: 12,
                px: 910.0,
                py: 2.0,
            });
            black_box((zone, hover.step(910.0, 12.0, now)));
        });
    });

    group.bench_function("hotkey_parse_modifiers_utf8", |b| {
        b.iter(|| {
            black_box(parse_hotkey_modifiers_utf8(black_box(
                "Ctrl+Shift+Alt+Space",
            )))
        });
    });
}

fn bench_input_policies_hot_loop(c: &mut Criterion) {
    let mut group = c.benchmark_group("m04_input_policies_hot_loop");
    bench_keyboard_and_raw_mouse(&mut group);
    bench_gesture_and_wheel(&mut group);
    bench_notification_drag(&mut group);
    bench_hover_and_hotkey(&mut group);
    group.finish();
}

fn bench_screen_and_notch_geometry(group: &mut BenchmarkGroup<'_, WallTime>) {
    group.bench_function("compute_screen_position", |b| {
        b.iter(|| {
            black_box(compute_screen_position(black_box(ScreenPositionRequest {
                origin_x: 100.0,
                origin_y: 25.0,
                local_x: 42.5,
                local_y: 12.0,
                dpi_scale_x: 1.5,
                dpi_scale_y: 1.5,
            })))
        });
    });

    group.bench_function("compute_notch_geometry", |b| {
        b.iter(|| {
            black_box(compute_notch_geometry(black_box(NotchGeometryRequest {
                screen_left: 0,
                screen_top: 0,
                screen_width: 2560,
                settings_width: 240.0,
                settings_height: 38.0,
                scale: 1.25,
                margin: 12.0,
            })))
        });
    });
}

fn bench_rounded_region_op(group: &mut BenchmarkGroup<'_, WallTime>) {
    group.bench_function("calc_rounded_window_region", |b| {
        b.iter(|| {
            black_box(calc_rounded_window_region(black_box(
                RoundedRegionRequest {
                    width_dip: 360.0,
                    height_dip: 48.0,
                    margin_dip: 4.0,
                    corner_radius_dip: 16.0,
                    dpi_scale: 1.5,
                },
            )))
        });
    });
}

fn bench_translation_and_nav_tabs(group: &mut BenchmarkGroup<'_, WallTime>) {
    group.bench_function("clamp_translation_and_drag", |b| {
        b.iter(|| {
            let clamped = clamp_translation_placement(black_box(TranslationClampRequest {
                sel_left: 420.0,
                sel_top: 300.0,
                sel_bottom: 324.0,
                work_left: 0.0,
                work_top: 0.0,
                work_right: 1920.0,
                work_bottom: 1040.0,
                width: 340.0,
                height: 220.0,
            }));
            let drag = compute_translation_drag_position(black_box(DragPositionRequest {
                origin_x: 400.0,
                origin_y: 280.0,
                start_x: 100.0,
                start_y: 100.0,
                screen_x: 520.0,
                screen_y: 350.0,
            }));
            let _ = black_box((clamped, drag));
        });
    });

    let twenty_tokens = "Media, Timer, media, Secondary, AudioMixer, Camera, AIUsage, Notes, Translator, Clipboard, Timer, Calendar, Battery, Bluetooth, Volume, Display, Hotkey, Rules, Focus, Widgets";
    group.bench_function("nav_tabs_parse_20_unique_tokens_utf8", |b| {
        let mut slices = [NavTabTokenSlice::default(); 32];
        b.iter(|| {
            let _ = black_box(parse_unique_tokens_utf8_into(
                black_box(twenty_tokens),
                &mut slices,
            ));
        });
    });
}

fn bench_geometry_and_nav_tabs(c: &mut Criterion) {
    let mut group = c.benchmark_group("m04_geometry_and_nav_tabs");
    bench_screen_and_notch_geometry(&mut group);
    bench_rounded_region_op(&mut group);
    bench_translation_and_nav_tabs(&mut group);
    group.finish();
}

fn bench_rule_and_xml_ops(group: &mut BenchmarkGroup<'_, WallTime>) {
    group.bench_function("path_priority_greeting_icon_rules", |b| {
        b.iter(|| {
            let can_probe =
                can_probe_local_filesystem_path(black_box(r"C:\Users\demo\Documents\photo.png"));
            let is_high = is_high_process_priority(black_box("High"));
            let uses_vi = greeting_uses_vietnamese(black_box("vi-VN"));
            let ext_flags = classify_file_icon_extension(black_box(".lnk"));
            black_box((can_probe, is_high, uses_vi, ext_flags));
        });
    });

    let mut xml_4k = String::with_capacity(4200);
    xml_4k.push_str("<MMC_ConsoleFile>");
    while xml_4k.len() < 4000 {
        xml_4k
            .push_str("<BinaryStorage><Data Name=\"pad\">0123456789abcdef</Data></BinaryStorage>");
    }
    xml_4k.push_str(
        "<Icon Index=\"12\" File=\"%SystemRoot%\\System32\\mmcndmgr.dll\" /></MMC_ConsoleFile>",
    );
    group.bench_function("parse_msc_icon_xml_4k", |b| {
        b.iter(|| black_box(parse_msc_icon_xml(black_box(&xml_4k))));
    });
}

fn bench_win32_probe_and_snapshot(group: &mut BenchmarkGroup<'_, WallTime>) {
    group.bench_function("desktop_edge_probe_notch_obscured", |b| {
        let mut obscured = 0u8;
        b.iter(|| {
            let rc = vn_desktop_edge_probe_notch_obscured(0, &raw mut obscured);
            black_box((rc, obscured));
        });
    });

    group.bench_function("process_snapshot_live_host", |b| {
        let mut entries = vec![VnProcessEntry::default(); 512];
        let mut written = 0i32;
        let mut total = 0i32;
        let cap = i32::try_from(entries.len()).unwrap_or(512);
        b.iter(|| {
            let rc =
                vn_process_snapshot(entries.as_mut_ptr(), cap, &raw mut written, &raw mut total);
            assert_eq!(rc, 0);
            assert!(total >= 1);
            black_box((written, total));
        });
    });
}

fn bench_process_and_icon_policies(c: &mut Criterion) {
    let mut group = c.benchmark_group("m04_process_and_icon_policies");
    bench_rule_and_xml_ops(&mut group);
    bench_win32_probe_and_snapshot(&mut group);
    group.finish();
}

criterion_group!(
    benches,
    bench_shell_coordinator_and_arbiter,
    bench_input_policies_hot_loop,
    bench_geometry_and_nav_tabs,
    bench_process_and_icon_policies
);
criterion_main!(benches);
