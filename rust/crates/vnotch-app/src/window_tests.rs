use super::window_workers::sync_system_worker;
use super::*;
use windows_sys::Win32::Foundation::SIZE;

#[test]
fn closing_the_main_window_keeps_the_owner_alive_for_hotkey_cleanup() -> Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindow, PM_REMOVE, PeekMessageW, WM_QUIT};

    let hwnd = power_win32::create(
        null_mut(),
        POINT::default(),
        w!("VNotchCloseTest"),
        w!("V-Notch"),
    )?;
    let mut msg = MSG::default();
    // SAFETY: This test owns the hidden HWND and its thread's message queue.
    unsafe {
        procedure(hwnd, WM_CLOSE, 0, 0);
        assert_ne!(IsWindow(hwnd), 0);
        assert_ne!(
            PeekMessageW(&raw mut msg, null_mut(), WM_QUIT, WM_QUIT, PM_REMOVE),
            0
        );
        assert_eq!(msg.message, WM_QUIT);
        assert_ne!(DestroyWindow(hwnd), 0);
    }
    Ok(())
}

#[test]
fn layered_presents_retry_a_resize_and_use_the_current_frame_bounds() -> Result<()> {
    let surface = Surface::allocate_surface((), SIZE { cx: 64, cy: 48 }, 96)?;
    let position = POINT { x: 40, y: 60 };
    assert!(surface.show_at(null_mut(), position, 255).is_err());
    assert!(surface.resized.get());

    let hwnd = power_win32::create(null_mut(), position, w!("VNotchPresentTest"), w!(""))?;
    let result = (|| -> Result<()> {
        for alpha in [255, 128, 0, 255] {
            surface.show_at(hwnd, position, alpha)?;
            assert!(!surface.resized.get());
            let bounds = settings_win32::bounds(hwnd)?;
            assert_eq!((bounds.left, bounds.top), (position.x, position.y));
            assert_eq!(bounds.right - bounds.left, surface.size.cx);
            assert_eq!(bounds.bottom - bounds.top, surface.size.cy);

            let frame = SIZE { cx: 32, cy: 24 };
            surface.show_frame_at(hwnd, (position, frame), 255)?;
            let bounds = settings_win32::bounds(hwnd)?;
            assert_eq!(bounds.right - bounds.left, frame.cx);
            assert_eq!(bounds.bottom - bounds.top, frame.cy);
        }
        Ok(())
    })();
    // SAFETY: This thread created and owns the hidden layered window.
    unsafe { DestroyWindow(hwnd) };
    result
}

#[test]
fn invisible_mode_survives_layered_upload_and_can_be_cleared() -> Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
    };
    let hwnd = power_win32::create(
        null_mut(),
        POINT::default(),
        w!("VNotchTrayAffinityTest"),
        w!("V-Notch"),
    )?;
    let mut buffer = None;
    let image = image::RgbaImage::new(16, 16);
    let mut pose = power_win32::entrance();
    pose.scale_x = 1.0;
    pose.scale_y = 1.0;
    power_win32::upload(&mut buffer, &image, pose, 1.0)?;
    let surface = buffer.unwrap();
    // SAFETY: This hidden window is local to the test thread.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        for enabled in [false, true, true, false, true, false] {
            apply_visibility(hwnd, enabled);
            surface.show_at(hwnd, POINT::default(), 255)?;
            let mut actual = 0;
            assert_ne!(GetWindowDisplayAffinity(hwnd, &raw mut actual), 0);
            assert_eq!(
                actual,
                if enabled {
                    WDA_EXCLUDEFROMCAPTURE
                } else {
                    WDA_NONE
                }
            );
            assert_eq!(GetWindowLongPtrW(hwnd, GWL_EXSTYLE), style);
        }
        DestroyWindow(hwnd);
    }
    Ok(())
}

#[test]
fn hit_testing_uses_signed_screen_positions_on_the_requested_monitor() {
    let original = HIT_AREA.replace(RECT {
        left: -1520,
        right: -1260,
        top: -90,
        bottom: -50,
    });
    let pack = |x: i16, y: i16| {
        let [a, b] = x.to_le_bytes();
        let [c, d] = y.to_le_bytes();
        i32::from_le_bytes([a, b, c, d]) as LPARAM
    };
    assert!(!outside_at(pack(-1520, -90)));
    assert!(!outside_at(pack(-1261, -51)));
    assert!(outside_at(pack(-1260, -51)));
    assert!(outside_at(pack(-1400, -50)));
    assert!(outside_at(pack(1400, 50)));
    HIT_AREA.set(original);
}

#[test]
fn idle_reposition_cannot_separate_the_window_from_its_hit_area() {
    let anchor = POINT { x: 790, y: 0 };
    let mut pos = WINDOWPOS {
        x: 790,
        y: 30,
        cx: 980,
        cy: 520,
        ..Default::default()
    };
    align_popup(&mut pos, anchor);
    assert_eq!((pos.x, pos.y, pos.cx, pos.cy), (790, 0, 980, 520));
    pos.flags = SWP_NOMOVE;
    pos.y = 50;
    align_popup(&mut pos, anchor);
    assert_eq!(pos.y, 50);
}

#[test]
fn deferred_power_broadcast_handles_status_change_and_sleep_resume() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        PBT_APMPOWERSTATUSCHANGE, WM_POWERBROADCAST,
    };
    assert_eq!(
        deferred_event(WM_POWERBROADCAST, PBT_APMPOWERSTATUSCHANGE as usize),
        Some(POWER_CHANGED)
    );
    assert_eq!(
        deferred_event(WM_POWERBROADCAST, PBT_APMRESUMESUSPEND),
        Some(RESUME)
    );
    assert_eq!(
        deferred_event(WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC),
        Some(RESUME)
    );
    assert_eq!(deferred_event(WM_POWERBROADCAST, 0x0004), None);
}

#[test]
fn ime_gating_forwards_keydown_and_control_chars_while_composing_and_clears_on_blur() {
    let mut composing = false;
    assert!(!step_ime_state(&mut composing, WM_KEYDOWN, 0));
    assert!(!step_ime_state(&mut composing, WM_CHAR, 13));
    assert!(step_ime_state(&mut composing, WM_IME_STARTCOMPOSITION, 0));
    assert!(composing);
    assert!(step_ime_state(&mut composing, WM_KEYDOWN, 0));
    for key in [8, 13, 27, 127] {
        assert!(step_ime_state(&mut composing, WM_CHAR, key));
    }
    let committed = usize::from('日'.encode_utf16(&mut [0; 2])[0]);
    assert!(!step_ime_state(&mut composing, WM_CHAR, committed));
    assert!(!step_ime_state(&mut composing, BLUR, 0));
    assert!(!composing);
    assert!(!step_ime_state(&mut composing, WM_KEYDOWN, 0));
    assert!(!step_ime_state(&mut composing, WM_CHAR, 27));
    assert!(step_ime_state(&mut composing, WM_IME_STARTCOMPOSITION, 0));
    assert!(step_ime_state(&mut composing, WM_IME_ENDCOMPOSITION, 0));
    assert!(!composing);
}

#[test]
fn synchronous_ime_messages_track_composition_and_queue_committed_utf16() -> Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PM_REMOVE, PeekMessageW};
    let hwnd = power_win32::create(
        null_mut(),
        POINT::default(),
        w!("VNotchImeProcTest"),
        w!("V-Notch"),
    )?;
    let saved = WINDOW_INPUT.with(|input| input.composing.replace(false));
    let unit = usize::from('東'.encode_utf16(&mut [0; 2])[0]);
    let mut msg = MSG::default();
    // SAFETY: This hidden test window belongs to the current thread and is destroyed below.
    unsafe {
        procedure(hwnd, WM_IME_STARTCOMPOSITION, 0, 0);
        assert!(WINDOW_INPUT.with(|input| input.composing.get()));
        assert_eq!(procedure(hwnd, WM_IME_CHAR, unit, 1), 0);
        assert_ne!(
            PeekMessageW(&raw mut msg, hwnd, WM_CHAR, WM_CHAR, PM_REMOVE),
            0
        );
        assert_eq!(msg.wParam, unit);
        procedure(hwnd, WM_IME_ENDCOMPOSITION, 0, 0);
        assert!(!WINDOW_INPUT.with(|input| input.composing.get()));
        procedure(hwnd, WM_IME_STARTCOMPOSITION, 0, 0);
        procedure(hwnd, WM_KILLFOCUS, 0, 0);
        assert!(!WINDOW_INPUT.with(|input| input.composing.get()));
        while PeekMessageW(&raw mut msg, hwnd, BLUR, BLUR, PM_REMOVE) != 0 {}
        assert_ne!(DestroyWindow(hwnd), 0);
    }
    WINDOW_INPUT.with(|input| input.composing.set(saved));
    Ok(())
}

#[test]
fn dpi_change_preserves_drag_flag_while_display_change_cancels_drag() -> Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PM_REMOVE, PeekMessageW};
    let hwnd = power_win32::create(
        null_mut(),
        POINT::default(),
        w!("VNotchRepositionFlagTest"),
        w!("V-Notch"),
    )?;
    let mut msg = MSG::default();
    // SAFETY: This hidden test window belongs to the current thread and is destroyed below.
    unsafe {
        assert_eq!(procedure(hwnd, WM_DPICHANGED, 0, 0), 0);
        assert_ne!(
            PeekMessageW(&raw mut msg, hwnd, REPOSITION, REPOSITION, PM_REMOVE),
            0
        );
        assert_eq!(msg.wParam, 1);
        assert_eq!(procedure(hwnd, WM_DISPLAYCHANGE, 0, 0), 0);
        assert_ne!(
            PeekMessageW(&raw mut msg, hwnd, REPOSITION, REPOSITION, PM_REMOVE),
            0
        );
        assert_eq!(msg.wParam, 0);
        assert_ne!(DestroyWindow(hwnd), 0);
    }
    Ok(())
}

#[test]
fn session_change_messages_defer_only_lock_and_unlock_reasons() -> Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PM_REMOVE, PeekMessageW};
    let hwnd = power_win32::create(
        null_mut(),
        POINT::default(),
        w!("VNotchSessionProcTest"),
        w!("V-Notch"),
    )?;
    let mut msg = MSG::default();
    // SAFETY: The test calls the window procedure synchronously with scalar session message parameters.
    unsafe {
        assert_eq!(
            procedure(hwnd, session_win32::WM_WTSSESSION_CHANGE, 5, 0),
            0
        );
        assert_eq!(
            PeekMessageW(
                &raw mut msg,
                hwnd,
                SESSION_CHANGE,
                SESSION_CHANGE,
                PM_REMOVE
            ),
            0
        );
        for reason in [
            session_win32::WTS_SESSION_LOCK,
            session_win32::WTS_SESSION_UNLOCK,
        ] {
            assert_eq!(
                procedure(hwnd, session_win32::WM_WTSSESSION_CHANGE, reason, 0),
                0
            );
            assert_ne!(
                PeekMessageW(
                    &raw mut msg,
                    hwnd,
                    SESSION_CHANGE,
                    SESSION_CHANGE,
                    PM_REMOVE
                ),
                0
            );
            assert_eq!(msg.wParam, reason);
        }
        assert_ne!(DestroyWindow(hwnd), 0);
    }
    Ok(())
}

#[test]
fn double_clicks_reach_normal_press_handlers_and_track_the_second_left_click() {
    let mut input = PageInput::default();
    assert_eq!(input.pointer_message(WM_LBUTTONDOWN), WM_LBUTTONDOWN);
    assert!(!input.double_click);
    assert_eq!(input.pointer_message(WM_LBUTTONDBLCLK), WM_LBUTTONDOWN);
    assert_eq!(input.pointer_message(WM_LBUTTONUP), WM_LBUTTONUP);
    assert!(input.double_click);
    assert_eq!(input.pointer_message(WM_LBUTTONDOWN), WM_LBUTTONDOWN);
    assert!(!input.double_click);
    assert_eq!(input.pointer_message(WM_RBUTTONDBLCLK), WM_RBUTTONDOWN);
    assert_eq!(input.pointer_message(WM_MBUTTONDBLCLK), WM_MBUTTONDOWN);
}

#[test]
fn page_button_release_requires_the_same_control_and_action() {
    use crate::usage_view::Action;
    let mut input = PageInput::default();
    input.pressed_button = Some(PageButton::Camera);
    assert_eq!(input.release_button(None), None);
    assert_eq!(input.release_button(Some(PageButton::Camera)), None);
    input.pressed_button = Some(PageButton::Usage(0, Action::Settings));
    assert_eq!(
        input.release_button(Some(PageButton::Usage(0, Action::Refresh))),
        None
    );
    input.pressed_button = Some(PageButton::Usage(1, Action::Refresh));
    assert_eq!(
        input.release_button(Some(PageButton::Usage(0, Action::Refresh))),
        None
    );
    input.pressed_button = Some(PageButton::Camera);
    assert_eq!(
        input.release_button(Some(PageButton::Camera)),
        Some(PageButton::Camera)
    );
}

#[test]
fn timer_focus_rectangles_resolve_to_the_same_controls_as_pointer_hits() {
    for &(control, [x, y, width, height], _) in &TIMER_BUTTONS {
        assert_eq!(Control::at(x + width / 2.0, y + height / 2.0), control);
    }
    assert_eq!(timer_button_count(true), 3);
    assert_eq!(timer_button_count(false), TIMER_BUTTONS.len());
}

#[test]
fn startup_releases_input_and_hold_when_motion_is_disabled() -> Result<()> {
    let settings = NotchSettings {
        enable_hello_greeting: true,
        ..Default::default()
    };
    let mut startup = StartupState {
        animation: Some(Startup::new(&settings)?),
        hold_until: 0.0,
    };
    startup.finish(1200.0, false);
    assert!(startup.blocked(1200.0));
    startup.finish(1300.0, true);
    assert!(!startup.active());
    assert_eq!(startup.hold_until, 4300.0);
    startup.finish(1500.0, true);
    assert_eq!(startup.hold_until, 4300.0);
    Ok(())
}

#[test]
fn volume_drag_ends_when_the_left_button_is_released_outside_the_window() {
    let mut msg = MSG {
        message: WM_MOUSEMOVE,
        wParam: 1,
        ..Default::default()
    };
    assert!(!ends_volume_drag(&msg));
    msg.wParam = 8;
    assert!(ends_volume_drag(&msg));
    for event in [WM_LBUTTONUP, RELEASE] {
        msg.message = event;
        assert!(ends_volume_drag(&msg));
    }
    msg.message = WM_MOUSEWHEEL;
    assert!(!ends_volume_drag(&msg));
}

#[test]
fn separate_notch_shortcuts_are_idempotent_and_can_reverse_a_transition() -> Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    assert!(!view.set_expanded(false, 0.0));
    assert!(view.set_expanded(true, 10.0));
    assert_eq!(view.target(), NotchView::Media);
    assert!(!view.set_expanded(true, 20.0));
    assert!(view.set_expanded(false, 30.0));
    assert_eq!(view.target(), NotchView::Compact);
    assert!(!view.set_expanded(false, 40.0));
    view.navigate_tab(NotchView::AudioMixer, 50.0);
    assert!(!view.set_expanded(true, 60.0));
    assert_eq!(view.target(), NotchView::AudioMixer);
    assert!(view.set_expanded(false, 70.0));
    Ok(())
}

#[test]
fn accessibility_escape_and_nav_cycling_respect_expanded_state() -> Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    assert_eq!(view.target(), NotchView::Compact);
    view.toggle(0.0);
    assert_eq!(view.target(), NotchView::Media);
    let forward = view.navigation.next_tab(view.target(), false);
    assert_ne!(forward, NotchView::Media);
    assert_eq!(view.navigation.next_tab(forward, true), NotchView::Media);
    view.navigate_tab(forward, 100.0);
    assert_eq!(view.target(), forward);
    view.navigate(NotchView::Compact, 200.0);
    assert_eq!(view.target(), NotchView::Compact);
    Ok(())
}

fn save_session_unlock_proof(dir: &std::path::Path) -> Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
        track: "Midnight City".into(),
        artist: "M83".into(),
        is_playing: true,
        ..Default::default()
    });
    view.toggle(0.0);
    let frame = view.frame(1000.0);
    let mut renderer = Renderer::new(120, false)?;
    renderer.draw(&frame, &SYSTEMTIME::default(), &view)?;
    let mut fb = session_unlock::Feedback::default();
    assert!(fb.on_unlock(0.0, false));
    let clip = fb
        .paint(&mut renderer.surface, &frame, (1.25, false, 780.0))
        .ok_or("session unlock clip missing")?;
    assert!(clip.right > clip.left && clip.bottom > clip.top);
    renderer
        .surface
        .save(dir.join("session_unlock_verified.png"))?;
    Ok(())
}

fn save_marquee_proof(dir: &std::path::Path) -> Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
        track: "Symphony No. 9 in D Minor, Op. 125 — Live Philharmonic Studio Recording".into(),
        artist: "Berliner Philharmoniker & Herbert von Karajan — Extended Remaster".into(),
        is_playing: true,
        duration_ticks: 240 * 10_000_000,
        position_ticks: 68 * 10_000_000,
        ..Default::default()
    });
    view.toggle(0.0);
    let _ = view.frame(1000.0);
    let frame = view.frame(2800.0);
    let row = frame.transport.text[0].incoming;
    assert!(row.x < -1.0 && row.fade.0 > 0.0 && row.fade.1 > 0.0);
    let mut renderer = Renderer::new(120, false)?;
    renderer.draw(&frame, &SYSTEMTIME::default(), &view)?;
    renderer.surface.save(dir.join("marquee_verified.png"))?;
    Ok(())
}

fn save_clipboard_drop_reorder_proof(dir: &std::path::Path) -> Result<()> {
    use crate::tray::CategoryPress;
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.toggle(0.0);
    view.navigate(NotchView::Secondary, 1000.0);
    view.tray.data = crate::compare::sample_cards();
    view.tray.width = 624.0;
    let mut renderer = Renderer::new(120, false)?;
    let frame = view.frame(1800.0);
    renderer.draw(&frame, &SYSTEMTIME::default(), &view)?;
    let slots = renderer.tray.as_ref().unwrap().category_slots.clone();
    let (first, target) = (&slots[0], &slots[2]);
    view.tray.play_drop_feedback(1800.0);
    view.tray.begin_category_press(CategoryPress {
        id: first.id.clone(),
        start: (20.0 + first.x + first.width * 0.5, 54.0),
        grip_x: first.width * 0.5,
        width: first.width,
        height: 28.0,
    });
    assert!(view.tray.try_begin_category_reorder(
        (40.0 + first.x + first.width, 54.0),
        (4.0, 4.0),
        1820.0
    ));
    let dest = (20.0 + target.x + target.width * 0.5, 54.0);
    assert!(view.tray.update_category_reorder(dest, &slots, 1840.0));
    view.tray.step(1950.0, 624.0);
    let frame = view.frame(1950.0);
    renderer.draw(&frame, &SYSTEMTIME::default(), &view)?;
    renderer
        .surface
        .save(dir.join("clipboard_drop_reorder_verified.png"))?;
    Ok(())
}

#[test]
#[ignore = "Generates 120 DPI visual proof PNGs when VNOTCH_VISUAL_PROOF_DIR is set"]
fn render_phase_c_visual_proofs() -> Result<()> {
    let dir = std::path::PathBuf::from(
        std::env::var_os("VNOTCH_VISUAL_PROOF_DIR")
            .ok_or("Set VNOTCH_VISUAL_PROOF_DIR to export proof PNGs")?,
    );
    std::fs::create_dir_all(&dir)?;
    save_session_unlock_proof(&dir)?;
    save_marquee_proof(&dir)?;
    save_clipboard_drop_reorder_proof(&dir)?;
    Ok(())
}

#[test]
fn accessibility_volume_keys_respect_rtl_and_bounds() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        VK_DOWN, VK_END, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_SPACE, VK_UP,
    };
    assert_eq!(
        volume_key_action(VK_LEFT, false),
        Some(VolumeKeyAction::Step(-120))
    );
    assert_eq!(
        volume_key_action(VK_RIGHT, false),
        Some(VolumeKeyAction::Step(120))
    );
    assert_eq!(
        volume_key_action(VK_LEFT, true),
        Some(VolumeKeyAction::Step(120))
    );
    assert_eq!(
        volume_key_action(VK_RIGHT, true),
        Some(VolumeKeyAction::Step(-120))
    );
    assert_eq!(
        volume_key_action(VK_DOWN, true),
        Some(VolumeKeyAction::Step(-120))
    );
    assert_eq!(
        volume_key_action(VK_UP, true),
        Some(VolumeKeyAction::Step(120))
    );
    assert_eq!(
        volume_key_action(VK_NEXT, false),
        Some(VolumeKeyAction::Step(-240))
    );
    assert_eq!(
        volume_key_action(VK_PRIOR, false),
        Some(VolumeKeyAction::Step(240))
    );
    assert_eq!(
        volume_key_action(VK_HOME, false),
        Some(VolumeKeyAction::Absolute(0))
    );
    assert_eq!(
        volume_key_action(VK_END, true),
        Some(VolumeKeyAction::Absolute(100))
    );
    assert_eq!(volume_key_action(VK_SPACE, false), None);
}

#[test]
fn media_title_click_activation_requires_active_expanded_media() -> Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.toggle(0.0);
    let open = view.frame(800.0);
    let check = |msg, pb: &crate::media::Playback, pt| {
        should_activate_track_text(msg, &open, pb, (false, pt))
    };
    assert!(!check(WM_LBUTTONDOWN, &view.playback, (180.0, 42.0)));
    view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
        track: "Midnight City".into(),
        ..Default::default()
    });
    assert!(check(WM_LBUTTONDOWN, &view.playback, (180.0, 42.0)));
    assert!(!check(WM_RBUTTONUP, &view.playback, (180.0, 42.0)));
    assert!(!check(WM_LBUTTONDOWN, &view.playback, (180.0, 82.0)));
    Ok(())
}

#[test]
fn cursor_resolution_handles_drag_wait_ibeam_hand_and_arrow() -> Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.toggle(0.0);
    let mut frame = view.frame(800.0);
    let check = |pt, flags| resolve_cursor(&frame, &view, (Some(pt), flags));
    assert_eq!(check((25.0, 14.0), 0), CursorKind::Hand);
    assert_eq!(check((453.0, 14.0), 0), CursorKind::Hand);
    assert_eq!(check((240.0, 14.0), 0), CursorKind::Arrow);
    assert_eq!(check((25.0, 14.0), CURSOR_FLAG_DRAG), CursorKind::SizeWe);
    assert_eq!(check((25.0, 14.0), CURSOR_FLAG_QUOTA), CursorKind::Arrow);
    assert_eq!(check((25.0, 14.0), CURSOR_FLAG_IBEAM), CursorKind::IBeam);
    let mut badge = crate::control_center::UpdateBadge::new(&view.settings);
    badge.installing = true;
    frame.update = Some(badge.sample(&mut frame, 800.0));
    let u = frame.update.unwrap();
    view.update = Some(badge);
    assert_eq!(
        resolve_cursor(&frame, &view, (Some((u.x, u.y)), 0)),
        CursorKind::Wait
    );
    Ok(())
}

#[test]
fn cursor_tracks_visible_controls_instead_of_timer_and_mixer_backgrounds() -> Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.navigate(NotchView::Timer, 0.0);
    let frame = view.frame(1000.0);
    assert!(!expanded_cursor_hand(&frame, &view, (300.0, 95.0)));
    assert!(expanded_cursor_hand(&frame, &view, (104.0, 265.0)));
    view.navigate(NotchView::AudioMixer, 1100.0);
    view.mixer.update(crate::compare::sample_mixer(), 1100.0);
    let frame = view.frame(2000.0);
    assert!(expanded_cursor_hand(&frame, &view, (300.0, 85.0)));
    assert!(!expanded_cursor_hand(&frame, &view, (450.0, 85.0)));
    Ok(())
}

#[test]
fn media_cursor_and_keyboard_slots_match_wpf_for_empty_live_and_seekable_playback() -> Result<()> {
    use vnotch_core::media::progress::TICKS_PER_SECOND;
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.toggle(0.0);
    let frame = view.frame(800.0);
    let cursor = |view: &MainView, pt| resolve_cursor(&frame, view, (Some(pt), 0));
    assert_eq!(cursor(&view, (200.0, 85.0)), CursorKind::Arrow);
    assert_eq!(cursor(&view, (138.0, 122.0)), CursorKind::Hand);
    assert_eq!(cursor(&view, (211.5, 122.0)), CursorKind::Hand);
    assert_eq!(cursor(&view, (285.0, 122.0)), CursorKind::Hand);
    assert_eq!(cursor(&view, (180.0, 42.0)), CursorKind::Arrow);
    assert_eq!(media_action_for_slot(0), Some(TransportAction::Previous));
    assert_eq!(
        media_action_for_slot(1),
        Some(TransportAction::TogglePlayPause)
    );
    assert_eq!(media_action_for_slot(2), Some(TransportAction::Next));
    assert_eq!(media_action_for_slot(3), None);
    view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
        track: "Live Broadcast".into(),
        is_playing: true,
        is_indeterminate: true,
        is_seek_enabled: true,
        duration_ticks: 7200 * TICKS_PER_SECOND,
        ..Default::default()
    });
    assert_eq!(cursor(&view, (200.0, 85.0)), CursorKind::Arrow);
    assert_eq!(cursor(&view, (211.5, 122.0)), CursorKind::Hand);
    assert_eq!(cursor(&view, (180.0, 42.0)), CursorKind::Hand);
    view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
        track: "VOD".into(),
        is_playing: true,
        is_indeterminate: false,
        is_seek_enabled: true,
        duration_ticks: 180 * TICKS_PER_SECOND,
        ..Default::default()
    });
    assert_eq!(cursor(&view, (200.0, 85.0)), CursorKind::Hand);
    view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
        track: "Locked VOD".into(),
        is_playing: true,
        is_indeterminate: false,
        is_seek_enabled: false,
        duration_ticks: 180 * TICKS_PER_SECOND,
        ..Default::default()
    });
    assert_eq!(cursor(&view, (200.0, 85.0)), CursorKind::Arrow);
    Ok(())
}

#[test]
fn escape_cancels_active_nav_or_control_drag_first() -> Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.toggle(0.0);
    let frame = view.frame(800.0);
    assert!(view.navigation.press((25.0, 14.0), 800.0));
    view.navigation.move_to(40.0, 820.0)?;
    assert!(view.navigation.dragging());
    assert!(view.navigation.cancel_drag(830.0));
    assert!(!view.navigation.dragging());
    assert!(view.controls.press(&view.settings, &frame, (453.0, 14.0)));
    view.controls.move_to(430.0, 840.0);
    assert!(view.controls.dragging());
    assert!(view.controls.cancel_drag(850.0));
    assert!(!view.controls.dragging());
    Ok(())
}

fn compact_hover_view(island: bool, track: &str) -> Result<MainView> {
    let mut view = MainView::new(Layout {
        island,
        widget: true,
    })?;
    view.settings.enable_dynamic_island_mode = island;
    view.settings.enable_hover_expand = false;
    view.settings.hover_expand_delay = 250;
    let song = vnotch_rust::sys::m10::MediaSnapshot {
        track: track.into(),
        is_playing: true,
        ..Default::default()
    };
    view.playback.update(song.clone());
    view.music.update(&song, 0.0);
    view.frame(1000.0);
    Ok(view)
}

fn step_thumb_timer(
    hover: &mut CompactThumbHover,
    view: &mut MainView,
    cursor: Option<(f64, f64)>,
    (now, flags): (f64, u8),
) -> bool {
    let (frame, leave_due) = CompactThumbHover::prepare_timer(view, now);
    hover.on_timer(view, (&frame, cursor), (now, leave_due, flags))
}

#[test]
fn compact_thumbnail_gestures_block_expansion_but_allow_pinning() -> Result<()> {
    let mut view = compact_hover_view(false, "Track")?;
    let frame = view.frame(1000.0);
    let cover = (18.0, 14.0);
    view.settings.enable_gesture_controls = true;
    assert!(ThumbnailAction::resolve(&view, &frame, WM_LBUTTONDOWN, cover).is_none());
    assert!(matches!(
        ThumbnailAction::resolve(&view, &frame, WM_RBUTTONUP, cover),
        Some(ThumbnailAction::TogglePin)
    ));
    assert!(ThumbnailAction::resolve(&view, &frame, WM_RBUTTONUP, (90.0, 14.0)).is_none());
    view.settings.enable_gesture_controls = false;
    assert!(matches!(
        ThumbnailAction::resolve(&view, &frame, WM_LBUTTONDOWN, cover),
        Some(ThumbnailAction::Expand)
    ));
    Ok(())
}

#[test]
fn compact_thumb_hover_respects_delay_and_hover_expand_setting() -> Result<()> {
    let mut view = compact_hover_view(false, "Delayed Compact Title")?;
    let mut hover = CompactThumbHover::default();
    let f = view.frame(1000.0);
    assert!(!hover.on_pointer(&mut view, (&f, Some((36.0, 15.0))), (1000.0, 0)));
    assert!(!hover.on_pointer(&mut view, (&f, Some((18.0, 29.0))), (1000.0, 0)));
    assert_eq!(hover.enter_deadline(), None);
    assert!(!hover.on_pointer(&mut view, (&f, Some((18.0, 14.0))), (1000.0, 0)));
    assert_eq!(hover.enter_deadline(), Some(1250.0));
    assert!(!step_thumb_timer(
        &mut hover,
        &mut view,
        Some((18.0, 14.0)),
        (1200.0, 0)
    ));
    assert!(!view.music.thumbnail_hovered());
    hover.on_pointer(&mut view, (&f, Some((90.0, 14.0))), (1220.0, 0));
    assert_eq!(hover.enter_deadline(), None);
    assert!(!step_thumb_timer(
        &mut hover,
        &mut view,
        Some((18.0, 14.0)),
        (1250.0, 0)
    ));
    assert!(!view.music.thumbnail_hovered());
    hover.on_pointer(&mut view, (&f, Some((18.0, 14.0))), (1300.0, 0));
    assert_eq!(hover.enter_deadline(), Some(1550.0));
    assert!(step_thumb_timer(
        &mut hover,
        &mut view,
        Some((18.0, 14.0)),
        (1550.0, 0)
    ));
    assert!(view.music.thumbnail_hovered() && view.frame(2100.0).compact_hover.active());
    view.settings.enable_hover_expand = true;
    let active = view.frame(2150.0);
    assert!(hover.on_pointer(&mut view, (&active, Some((18.0, 14.0))), (2150.0, 0)));
    assert!(!view.music.thumbnail_hovered() && hover.enter_deadline().is_none());
    Ok(())
}

#[test]
fn compact_thumb_hover_keeps_title_row_and_debounces_22dip_exit_and_hwnd_leave() -> Result<()> {
    let converted = screen_cursor_to_notch(
        POINT { x: 860, y: 25 },
        POINT { x: 960, y: 0 },
        (200.0, 1.25, true),
    );
    assert!((converted.0 - 20.0).abs() < 1e-6 && (converted.1 - 12.0).abs() < 1e-6);
    let mut view = compact_hover_view(false, "Title Row Hover Retention")?;
    let mut hover = CompactThumbHover::default();
    view.music.set_thumbnail_hovered(true, 1000.0);
    let exp = view.frame(2000.0);
    hover.on_pointer(&mut view, (&exp, Some((140.0, 52.0))), (2000.0, 0));
    assert!(view.music.thumbnail_hovered() && view.music.hover_deadline().is_none());
    assert!(hover.on_pointer(&mut view, (&exp, Some((140.0, 95.0))), (2100.0, 0)));
    assert_eq!(view.music.hover_deadline(), Some(2240.0));
    assert!(hover.on_pointer(&mut view, (&exp, Some((140.0, 80.0))), (2200.0, 0)));
    assert_eq!(view.music.hover_deadline(), None);
    assert!(hover.on_pointer(&mut view, (&exp, None), (2300.0, 0)));
    assert!(!step_thumb_timer(
        &mut hover,
        &mut view,
        Some((140.0, 74.0)),
        (2440.0, 0)
    ));
    assert!(view.music.thumbnail_hovered() && view.music.hover_deadline() == Some(2580.0));
    assert!(step_thumb_timer(
        &mut hover,
        &mut view,
        Some((140.0, 120.0)),
        (2580.0, 0)
    ));
    assert!(!view.music.thumbnail_hovered() && !view.frame(3000.0).compact_hover.active());
    let mut isl = compact_hover_view(true, "Island Full Shell")?;
    isl.music.set_thumbnail_hovered(true, 1000.0);
    let ifrm = isl.frame(2000.0);
    hover.on_pointer(
        &mut isl,
        (&ifrm, Some((ifrm.width - 10.0, 12.0))),
        (2000.0, 0),
    );
    assert!(isl.music.thumbnail_hovered() && isl.music.hover_deadline().is_none());
    Ok(())
}

#[test]
fn compact_thumb_hover_cancels_on_volume_hud_copy_and_page_switch() -> Result<()> {
    let mut view = compact_hover_view(false, "Cancellation Paths")?;
    let mut hover = CompactThumbHover::default();
    let f = view.frame(1000.0);
    hover.on_pointer(&mut view, (&f, Some((18.0, 14.0))), (1000.0, 0));
    assert_eq!(hover.enter_deadline(), Some(1250.0));
    view.volume.drag((64.0, 128.0), false, 1100.0);
    assert!(step_thumb_timer(
        &mut hover,
        &mut view,
        Some((18.0, 14.0)),
        (1250.0, 0)
    ));
    assert!(hover.enter_deadline().is_none() && !view.music.thumbnail_hovered());
    view.volume.dismiss();
    view.music.set_thumbnail_hovered(true, 1400.0);
    assert!(view.frame(2000.0).compact_hover.active());
    view.volume.drag((80.0, 128.0), false, 2050.0);
    let f_vol = view.frame(2050.0);
    assert!(f_vol.compact_hover.width_delta.abs() < 1e-6 && !view.music.thumbnail_hovered());
    assert!(!view.frame(2260.0).compact_hover.active());
    view.volume.dismiss();
    let f2 = view.frame(2500.0);
    hover.on_pointer(&mut view, (&f2, Some((18.0, 14.0))), (2500.0, 0));
    assert!(view.clipboard_peek(2600.0));
    assert!(step_thumb_timer(
        &mut hover,
        &mut view,
        Some((18.0, 14.0)),
        (2750.0, 0)
    ));
    assert!(hover.enter_deadline().is_none() && !view.music.thumbnail_hovered());
    let f3 = view.frame(5000.0);
    hover.on_pointer(&mut view, (&f3, Some((18.0, 14.0))), (5000.0, 0));
    assert_eq!(hover.enter_deadline(), Some(5250.0));
    view.toggle(5100.0);
    assert!(step_thumb_timer(
        &mut hover,
        &mut view,
        Some((18.0, 14.0)),
        (5100.0, 0)
    ));
    assert!(hover.enter_deadline().is_none() && !view.music.thumbnail_hovered());
    Ok(())
}

#[test]
fn compact_thumb_hover_handles_press_hold_gestures_and_track_change_marquee() -> Result<()> {
    let mut view = compact_hover_view(
        false,
        "An Overflowing Compact Track Title For Integrated Marquee Check",
    )?;
    let mut hover = CompactThumbHover::default();
    let f = view.frame(1000.0);
    hover.on_pointer(
        &mut view,
        (&f, Some((18.0, 14.0))),
        (1000.0, THUMB_BUTTON_HELD),
    );
    assert_eq!(hover.enter_deadline(), None);
    view.music.set_thumbnail_hovered(true, 1000.0);
    let exp = view.frame(2000.0);
    hover.on_pointer(&mut view, (&exp, None), (2000.0, THUMB_GESTURE));
    assert!(view.music.thumbnail_hovered() && view.music.hover_deadline().is_none());
    let mut ui = crate::render::Renderer::new(96, false)?;
    ui.configure(&view.settings);
    ui.draw(&view.frame(3200.0), &SYSTEMTIME::default(), &view)?;
    let before = ui.surface.clone();
    assert!(
        view.music
            .hover_pose_with_marquee(3200.0, false, (320.0, 180.0))
            .marquee_x
            < -1.0
    );
    let mut next = view.playback.snapshot.clone();
    next.track = "Fresh Long Replacement Track Title That Restarts Compact Marquee".into();
    view.playback.update(next.clone());
    view.music.update(&next, 3200.0);
    assert!(
        view.music
            .hover_pose_with_marquee(3250.0, false, (320.0, 180.0))
            .marquee_x
            .abs()
            < 1e-6
    );
    ui.draw(&view.frame(3250.0), &SYSTEMTIME::default(), &view)?;
    let reset = ui.surface.clone();
    assert_ne!(reset, before);
    ui.draw(&view.frame(4900.0), &SYSTEMTIME::default(), &view)?;
    assert_ne!(ui.surface, reset);
    let after = view.frame(4950.0);
    hover.on_pointer(&mut view, (&after, None), (4950.0, 0));
    assert!(step_thumb_timer(&mut hover, &mut view, None, (5090.0, 0)));
    assert!(!view.music.thumbnail_hovered());
    Ok(())
}

#[test]
fn compact_render_hit_and_unlock_lock_align_for_notch_and_island() -> Result<()> {
    let cover = image::RgbaImage::from_pixel(32, 32, image::Rgba([240, 40, 40, 255]));
    let pb = crate::canvas::pixel_bound;
    for island in [false, true] {
        let mut view = compact_hover_view(island, "Aligned Compact Artwork")?;
        view.playback
            .artwork
            .load_with_backdrop(cover.clone(), 0.0)?;
        view.music.set_thumbnail_hovered(true, 1000.0);
        let hovered = view.frame(2500.0);
        let mut ui = crate::render::Renderer::new(96, island)?;
        ui.configure(&view.settings);
        ui.draw(&hovered, &SYSTEMTIME::default(), &view)?;
        let geom = crate::compact_music::compact_geometry(&hovered, island).unwrap();
        let slot = session_unlock::slot_for_frame(&hovered, island).unwrap();
        let (left, top) = (
            (f64::from(crate::render::WIDTH) - hovered.width) * 0.5,
            if island { 8.0 } else { 0.0 },
        );
        let [x, y, w, h] = geom.cover_rect;
        for (a, b) in slot.rect.into_iter().zip([left + x, top + y, w, h]) {
            assert!((a - b).abs() < 1e-6);
        }
        assert!((slot.radius - geom.cover_radius).abs() < 1e-6);
        assert!(crate::media::thumbnail_hit(
            &hovered,
            island,
            (x + 24.0, y + 14.0)
        ));
        assert!(!crate::media::thumbnail_hit(
            &hovered,
            island,
            (x + w + 1.0, y + 14.0)
        ));
        assert!(
            ui.surface
                .get_pixel(pb(left + x + 24.0), pb(top + y + 14.0))[0]
                > 180
        );
    }
    Ok(())
}

#[test]
fn calendar_wheel_consumes_tiny_throttled_and_clamped_scrolls_without_flipping_page() -> Result<()>
{
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.settings.expanded_widget = "calendar".into();
    view.toggle(0.0);
    let _ = view.frame(1000.0);
    let inside = (150.0, 80.0);
    let step = |view: &mut MainView, delta, now| {
        route_wheel_input(view, (inside, delta), (now, false), true)
    };
    assert_eq!(step(&mut view, -30, 1000.0), (Some(false), false));
    assert_eq!(view.target(), NotchView::Media);
    assert_eq!(step(&mut view, -90, 1010.0), (Some(true), false));
    assert_eq!(step(&mut view, -120, 1030.0), (Some(false), false));
    assert_eq!(view.target(), NotchView::Media);
    assert_eq!(step(&mut view, -120, 1200.0), (Some(true), false));
    assert_eq!(step(&mut view, -240, 1300.0), (Some(true), false));
    assert_eq!(step(&mut view, -120, 1400.0), (Some(false), false));
    assert_eq!(view.target(), NotchView::Media);
    Ok(())
}

#[test]
fn calendar_wheel_respects_island_offset_and_falls_through_outside_or_under_lyrics() -> Result<()> {
    let mut view = MainView::new(Layout {
        island: true,
        widget: true,
    })?;
    view.settings.expanded_widget = "calendar".into();
    view.toggle(0.0);
    let _ = view.frame(1000.0);
    assert!(!calendar_wheel_hit((150.0, 36.0), true));
    assert!(calendar_wheel_hit((150.0, 36.0), false));
    assert!(calendar_wheel_hit((150.0, 146.0), true));
    let in_island = route_wheel_input(&mut view, ((150.0, 146.0), -30), (1000.0, false), true);
    assert_eq!(in_island, (Some(false), false));
    assert_eq!(view.target(), NotchView::Media);
    let outside = route_wheel_input(&mut view, ((-40.0, 80.0), -120), (1100.0, false), true);
    assert_eq!(outside, (Some(true), true));
    assert_ne!(view.target(), NotchView::Media);
    view.navigate(NotchView::Media, 1600.0);
    let _ = view.frame(2300.0);
    view.playback.lyrics.set_active_for_test(true);
    let under_lyrics = route_wheel_input(&mut view, ((150.0, 80.0), -120), (2400.0, false), true);
    assert_eq!(under_lyrics, (Some(true), true));
    assert_ne!(view.target(), NotchView::Media);
    Ok(())
}

#[test]
fn header_wheel_navigates_above_device_and_tray_menus() -> Result<()> {
    let mut view = MainView::new(Layout {
        island: true,
        widget: true,
    })?;
    view.mixer.update(crate::compare::sample_mixer(), -1000.0);
    view.mixer.press((522.0, 85.0), 0.0);
    assert!(view.mixer.menu.is_some());
    let id = crate::compare::sample_cards().page.cards[0].entry.id;
    view.tray.overlay = crate::tray::Overlay::Menu(id, 40.0, 120.0);
    for owner in [WheelScrollOwner::Mixer, WheelScrollOwner::TraySearch] {
        assert!(allow_wheel_page_flip(
            &view,
            (0.0, 28.0),
            owner,
            (-120, 500.0)
        ));
    }
    for owner in [WheelScrollOwner::Mixer, WheelScrollOwner::TrayContent] {
        assert!(!allow_wheel_page_flip(
            &view,
            (0.0, 120.0),
            owner,
            (-120, 500.0)
        ));
    }
    Ok(())
}

#[test]
fn wheel_page_flip_works_on_mixer_header_and_tray_search_bar_but_scrolls_content() -> Result<()> {
    let mut notch = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    let mut island = MainView::new(Layout {
        island: true,
        widget: true,
    })?;
    let flip = |view: &MainView, y, owner, delta| {
        allow_wheel_page_flip(view, (0.0, y), owner, (delta, 1000.0))
    };
    let tray = WheelScrollOwner::TrayContent;
    assert!(flip(&notch, 60.0, WheelScrollOwner::Mixer, -120));
    assert!(!flip(&notch, 110.0, tray, -120));
    notch.tray.data.page.cards.resize(1, Default::default());
    assert!(!flip(&notch, 110.0, tray, 120));
    assert!(!flip(&notch, 20.0, tray, -120));
    assert!(flip(&notch, 20.0, WheelScrollOwner::TraySearch, -120));
    let mut snapshot = crate::compare::sample_mixer();
    for pid in 3..=12 {
        let mut app = snapshot.sessions[0].clone();
        app.process_id = pid;
        snapshot.sessions.push(app);
    }
    notch.mixer.update(snapshot, 0.0);
    for view in [&mut notch, &mut island] {
        view.tray.data.page.cards.resize(6, Default::default());
    }
    for (view, y, owner, expected) in [
        (&notch, 20.0, WheelScrollOwner::Mixer, true),
        (&notch, 60.0, WheelScrollOwner::Mixer, false),
        (&notch, 20.0, WheelScrollOwner::TraySearch, true),
        (&notch, 56.0, tray, false),
        (&notch, 110.0, tray, false),
        (&island, 28.0, WheelScrollOwner::TraySearch, true),
        (&island, 74.0, tray, false),
        (&island, 82.0, tray, false),
    ] {
        assert_eq!(flip(view, y, owner, -120), expected);
    }
    assert!(flip(&notch, 60.0, WheelScrollOwner::Mixer, 120));
    assert!(!flip(&island, 110.0, tray, 120));
    notch.mixer.set_reduced(true);
    assert!(notch.mixer.scroll_by(5000.0, 1000.0));
    assert!(flip(&notch, 60.0, WheelScrollOwner::Mixer, -120));
    assert!(!flip(&notch, 60.0, WheelScrollOwner::Mixer, 120));
    notch.tray.set_motion_mode(true);
    notch.tray.scroll_clamped((56.0, 150.0), 1500.0, 1000.0);
    assert!(!flip(&notch, 56.0, tray, 120));
    notch.tray.scroll_clamped((110.0, 5000.0), 0.0, 1000.0);
    assert!(!flip(&notch, 110.0, tray, -120));
    assert!(!flip(&notch, 110.0, tray, 120));
    Ok(())
}

fn sync_test_worker(
    slot: &mut Option<usize>,
    view: &MainView,
    hidden: bool,
    starts: &mut usize,
) -> Result<()> {
    sync_system_worker(slot, view, hidden, || {
        *starts += 1;
        Ok(*starts)
    })
}

#[test]
fn sync_system_worker_stops_when_hidden_or_lyrics_active_and_restarts() -> Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    let (mut worker, mut starts) = (None, 0);
    view.settings.expanded_widget = "sysmon".into();
    sync_test_worker(&mut worker, &view, false, &mut starts)?;
    assert_eq!((worker, starts), (None, 0));
    view.toggle(0.0);
    sync_test_worker(&mut worker, &view, false, &mut starts)?;
    sync_test_worker(&mut worker, &view, false, &mut starts)?;
    assert_eq!((worker, starts), (Some(1), 1));
    sync_test_worker(&mut worker, &view, true, &mut starts)?;
    assert_eq!(worker, None);
    sync_test_worker(&mut worker, &view, false, &mut starts)?;
    assert_eq!((worker, starts), (Some(2), 2));
    view.playback.lyrics.set_active_for_test(true);
    sync_test_worker(&mut worker, &view, false, &mut starts)?;
    assert_eq!(worker, None);
    view.playback.lyrics.set_active_for_test(false);
    sync_test_worker(&mut worker, &view, false, &mut starts)?;
    assert_eq!((worker, starts), (Some(3), 3));
    view.navigate(NotchView::AiUsage, 100.0);
    sync_test_worker(&mut worker, &view, false, &mut starts)?;
    assert_eq!(worker, None);
    Ok(())
}

fn usage_test_view() -> Result<MainView> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.settings.enable_ai_usage_monitoring = true;
    view.settings.allow_online_ai = true;
    view.settings.enable_local_only_mode = false;
    view.navigate(NotchView::AiUsage, 0.0);
    Ok(view)
}

#[test]
fn usage_keyboard_activation_and_busy_feedback_follow_provider_across_reorder() -> Result<()> {
    use crate::usage_view::{Action, motion_reduced};
    let center = |[x, y, w, h]: crate::canvas::Rect| (x + w * 0.5, y + h * 0.5);
    let mut view = usage_test_view()?;
    let mut renderer = Renderer::new(96, false)?;
    renderer.configure(&view.settings);
    renderer.draw(&view.frame(1000.0), &SYSTEMTIME::default(), &view)?;
    assert_eq!(
        resolve_usage_keyboard_button(&renderer, 0),
        Some(PageButton::Usage(0, Action::Refresh))
    );
    assert_eq!(
        resolve_usage_keyboard_button(&renderer, 2),
        Some(PageButton::Usage(2, Action::Refresh))
    );
    let reduced = motion_reduced(false, &view.settings);
    view.usage_motion.press(0, 1000.0, reduced);
    view.usage_motion.set_busy(true, (1000.0, reduced));
    view.settings.ai_usage_claude_first = true;
    renderer.configure(&view.settings);
    renderer.draw(&view.frame(1100.0), &SYSTEMTIME::default(), &view)?;
    assert_eq!(
        resolve_usage_keyboard_button(&renderer, 0),
        Some(PageButton::Usage(2, Action::Refresh))
    );
    assert_eq!(
        resolve_usage_keyboard_button(&renderer, 2),
        Some(PageButton::Usage(0, Action::Refresh))
    );
    let claude_pt = center(renderer.usage_buttons()[0].0);
    let codex_pt = center(renderer.usage_buttons()[2].0);
    assert_eq!(
        renderer.usage_hit_index(claude_pt),
        Some((2, Action::Refresh))
    );
    assert_eq!(renderer.usage_hit_index(codex_pt), None);
    view.usage_motion.set_busy(false, (1200.0, reduced));
    renderer.draw(&view.frame(1200.0), &SYSTEMTIME::default(), &view)?;
    assert_eq!(
        renderer.usage_hit_index(codex_pt),
        Some((0, Action::Refresh))
    );
    Ok(())
}

#[test]
fn usage_motion_intensity_zero_matches_reduced_motion_and_snaps_active_state() -> Result<()> {
    use crate::usage_view::motion_reduced;
    let mut view = usage_test_view()?;
    let active_reduced = motion_reduced(false, &view.settings);
    assert!(!active_reduced);
    view.usage_motion.press(0, 1000.0, active_reduced);
    view.usage_motion.set_busy(true, (1000.0, active_reduced));
    assert!(view.usage_motion.animating(1100.0));
    view.settings.ai_usage_motion_intensity = 0;
    let reduced = motion_reduced(false, &view.settings);
    assert!(reduced);
    view.usage_motion.trigger_compact_reveal(1150.0, reduced);
    view.usage_motion.hover(Some(2), 1150.0, reduced);
    view.usage_motion.press(2, 1150.0, reduced);
    view.usage_motion.set_busy(true, (1150.0, reduced));
    let snapped = view.usage_motion.pose(1160.0);
    assert!(!view.usage_motion.animating(1160.0));
    assert!(snapped.compact_reveal.is_none());
    assert!(snapped.refresh_angle.abs() < 1e-6);
    assert!((snapped.hover[2] - 1.0).abs() < 1e-6);
    assert!((snapped.buttons[2].scale - 1.0).abs() < 1e-6);
    Ok(())
}

#[test]
fn compact_thumbnail_click_blocks_for_paused_active_media_under_gesture_controls() -> Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.settings.enable_gesture_controls = true;
    assert!(!compact_thumbnail_click_blocked(&view));
    view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
        track: "Paused Track".into(),
        is_playing: false,
        ..Default::default()
    });
    assert!(compact_thumbnail_click_blocked(&view));
    view.settings.enable_gesture_controls = false;
    assert!(!compact_thumbnail_click_blocked(&view));
    Ok(())
}

fn notes_frame(host: &mut Preview, now: u64, name: &str) -> Result<Frame> {
    let frame =
        frame_pipeline::prepare_frame(host, Duration::from_millis(now).as_secs_f64() * 1000.)?;
    host.surface
        .renderer
        .draw(&frame, &SYSTEMTIME::default(), &host.view)?;
    if !name.is_empty()
        && let Some(dir) = std::env::var_os("VNOTCH_VISUAL_PROOF_DIR")
    {
        let path = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&path)?;
        host.surface
            .renderer
            .surface
            .save(path.join(format!("notes-{name}.png")))?;
    }
    Ok(frame)
}

fn notes_click(host: &mut Preview, at: u64, (x, y): (f64, f64)) -> Result<()> {
    let frame = notes_frame(host, at, "")?;
    let x = x + (f64::from(crate::render::WIDTH) - frame.width) / 2.;
    let y = y + if host.view.island { 8. } else { 0. };
    for (message, time) in [(WM_LBUTTONDOWN, at), (WM_LBUTTONUP, at + 40)] {
        let msg = test_pointer_msg(host, message, (x, y));
        host.event(&msg, Duration::from_millis(time))?;
        notes_frame(host, time, "")?;
    }
    Ok(())
}

fn notes_type(host: &mut Preview, at: u64, text: &str) -> Result<()> {
    for (i, unit) in text.encode_utf16().enumerate() {
        let msg = MSG {
            hwnd: host.hwnd,
            message: if unit == 13 { WM_KEYDOWN } else { WM_CHAR },
            wParam: usize::from(unit),
            ..Default::default()
        };
        let now = at + u64::try_from(i)? * 8;
        host.event(&msg, Duration::from_millis(now))?;
        notes_frame(host, now, "")?;
    }
    Ok(())
}

#[test]
fn notes_window_routes_navigation_input_search_delete_and_reminders() -> Result<()> {
    use crate::notes::{Field, Hit};
    let root = std::env::temp_dir().join(format!("VNotch-NotesClick-{}", std::process::id()));
    let (preferences, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.notes = crate::notes::Notes::open_for_test(&root)?;
    assert!(view.notes.persistence.ready);
    view.settings.show_system_notifications = true;
    view.navigate(NotchView::Media, 0.);
    let hwnd = power_win32::create(
        null_mut(),
        POINT::default(),
        w!("VNotchNotesClickTest"),
        w!(""),
    )?;
    let mut owned = hwnd;
    let _window = power_win32::OutgoingWindow::take(&mut owned);
    let mut host = create_preview(hwnd, view, preferences, true)?;
    notes_click(&mut host, 900, (181., 14.))?;
    assert_eq!(host.view.target(), NotchView::Notes);
    let mid = notes_frame(&mut host, 1100, "slide")?;
    assert!(mid.notes_alpha > 0. && mid.notes_alpha < 1.);
    let end = notes_frame(&mut host, 1700, "empty")?;
    assert_eq!((end.notes_alpha, end.notes_x), (1., 0.));
    assert!(host.view.notes.book.notes.is_empty());
    notes_click(&mut host, 1800, (236., 50.))?;
    assert_eq!(host.view.notes.focus, Some(Field::Body));
    assert!(host.view.notes.pose(Hit::New, 1880.).2 < 1.);
    notes_type(&mut host, 1910, "Ghi chú\rChi tiết")?;
    assert_eq!(host.view.notes.body(), "Ghi chú\nChi tiết");
    notes_click(&mut host, 2600, (348., 50.))?;
    notes_type(&mut host, 2700, "Công việc\r")?;
    assert_eq!(host.view.notes.text(Field::Title), "Công việc");
    assert_eq!(host.view.notes.focus, Some(Field::Body));
    assert_eq!(host.view.notes.body(), "Ghi chú\nChi tiết");
    let rename = MSG {
        hwnd: host.hwnd,
        message: WM_KEYDOWN,
        wParam: usize::from(windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_F2),
        ..Default::default()
    };
    host.event(&rename, Duration::from_millis(2850))?;
    assert_eq!(host.view.notes.focus, Some(Field::Title));
    notes_type(&mut host, 2860, " mới")?;
    assert_eq!(host.view.notes.text(Field::Title), "Công việc mới");
    let escape = MSG {
        wParam: usize::from(windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE),
        ..rename
    };
    host.event(&escape, Duration::from_millis(2930))?;
    assert_eq!(host.view.notes.text(Field::Title), "Công việc");
    host.event(&rename, Duration::from_millis(2970))?;
    assert!(host.page_keyboard().tab_from_note(false, 2980.));
    assert_eq!(host.view.notes.focus, Some(Field::Body));
    assert!(host.page_keyboard().tab_from_note(true, 2990.));
    assert_eq!(host.view.notes.focus, Some(Field::Title));
    notes_frame(&mut host, 3100, "title")?;
    notes_click(&mut host, 3300, (88., 50.))?;
    notes_type(&mut host, 3400, "\u{20000}")?;
    assert_eq!(host.view.notes.text(Field::Search), "\u{20000}");
    assert!(host.view.notes.visible.is_empty());
    notes_click(&mut host, 4000, (199., 50.))?;
    assert_eq!(host.view.notes.visible, [0]);
    notes_click(&mut host, 4500, (85., 120.))?;
    assert_eq!(host.view.notes.selected, Some(0));
    notes_click(&mut host, 4900, (570., 50.))?;
    assert!(host.view.notes.confirming);
    notes_frame(&mut host, 5150, "confirm")?;
    notes_click(&mut host, 5160, (213., 211.))?;
    assert!(!host.view.notes.confirming);
    assert_eq!(host.view.notes.book.notes.len(), 1);
    assert!(
        host.surface
            .renderer
            .notes_page()
            .unwrap()
            .buttons
            .is_empty()
    );
    host.view.notes.book.notes[0].reminder = Some(1);
    assert!(!host.present_note_reminder(5260.)?);
    host.view.navigate(NotchView::Compact, 5300.);
    let leaving = host.view.frame(5330.);
    assert!(leaving.notes_alpha > 0.);
    assert_eq!(host.view.notes.selected, Some(0));
    host.view.frame(6100.);
    assert!(host.view.notes.selected.is_none());
    host.notifications.locked = true;
    assert!(!host.present_note_reminder(6100.)?);
    host.notifications.locked = false;
    assert!(host.present_note_reminder(6120.)?);
    assert!(host.view.notes.next_reminder().is_none());
    assert!(host.view.notification.is_some());
    assert!(!host.present_notification(&Default::default(), 6200., 6200)?);
    assert!(host.notifications.deferred.is_some());
    notes_type(&mut host, 6940, "\r")?;
    notes_frame(&mut host, 7700, "reopened")?;
    assert_eq!(host.view.target(), NotchView::Notes);
    assert_eq!(host.view.notes.selected, Some(0));
    assert_eq!(host.view.notes.body(), "Ghi chú\nChi tiết");
    notes_click(&mut host, 7900, (70., 84.))?;
    notes_type(&mut host, 8000, "Đợt 1")?;
    assert!(host.page_keyboard().tab_from_note(true, 8050.));
    assert_eq!(
        host.page_keyboard().focused_note_action(),
        Some(Hit::Cancel)
    );
    assert!(host.page_keyboard().tab_from_note(false, 8100.));
    assert_eq!(host.page_keyboard().focused_note_action(), None);
    assert!(host.page_keyboard().tab_from_note(false, 8150.));
    assert_eq!(
        host.page_keyboard().focused_note_action(),
        Some(Hit::Confirm)
    );
    assert_eq!(host.view.notes.text(Field::Group), "Đợt 1");
    notes_type(&mut host, 8200, "\r")?;
    assert_eq!(host.view.notes.group, Some(0));
    assert!(host.view.notes.visible.is_empty());
    notes_click(&mut host, 8700, (236., 50.))?;
    notes_type(&mut host, 8800, "B")?;
    assert_eq!(host.view.notes.visible, [0]);
    notes_click(&mut host, 9300, (570., 50.))?;
    assert!(host.page_keyboard().tab_from_note(true, 9360.));
    assert_eq!(
        host.page_keyboard().focused_note_action(),
        Some(Hit::Confirm)
    );
    let tab = MSG {
        hwnd: host.hwnd,
        message: WM_KEYDOWN,
        wParam: usize::from(windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_TAB),
        ..Default::default()
    };
    host.event(&tab, Duration::from_millis(9400))?;
    assert!(host.view.notes.confirming);
    assert_eq!(
        host.page_keyboard().focused_note_action(),
        Some(Hit::Cancel)
    );
    let shift = MSG {
        wParam: usize::from(windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_SHIFT),
        ..tab
    };
    host.event(&shift, Duration::from_millis(9450))?;
    assert_eq!(
        host.page_keyboard().focused_note_action(),
        Some(Hit::Cancel)
    );
    notes_type(&mut host, 9500, "\r")?;
    assert!(!host.view.notes.confirming);
    assert_eq!(host.view.notes.book.notes.len(), 2);
    notes_click(&mut host, 9700, (570., 50.))?;
    notes_click(&mut host, 10000, (387., 211.))?;
    assert_eq!(host.view.notes.book.notes.len(), 1);
    drop(host);
    let saved = crate::notes::Notes::open_for_test(&root)?;
    assert_eq!(saved.book.notes[0].text, "Ghi chú\nChi tiết");
    assert!(saved.next_reminder().is_none());
    drop(saved);
    if root.try_exists()? {
        std::fs::remove_dir_all(root)?;
    }
    Ok(())
}

fn test_pointer_msg(host: &Preview, message: u32, (x, y): (f64, f64)) -> MSG {
    let sx =
        usize::try_from(round_to_i32_ties_even(x * host.surface.scale).cast_unsigned() & 0xffff)
            .unwrap();
    let sy =
        usize::try_from(round_to_i32_ties_even(y * host.surface.scale).cast_unsigned() & 0xffff)
            .unwrap();
    MSG {
        hwnd: host.hwnd,
        message,
        lParam: ((sy << 16) | sx).cast_signed(),
        ..Default::default()
    }
}

#[test]
fn coalesce_wheel_delta_sums_matching_modifiers_and_stops_on_mismatch() -> Result<()> {
    let hwnd = power_win32::create(
        null_mut(),
        POINT::default(),
        w!("VNotchWheelCoalesceTest"),
        w!(""),
    )?;
    let pack = |d: i16, m: u16| (usize::from(d.cast_unsigned()) << 16) | usize::from(m);
    let first = MSG {
        hwnd,
        message: WM_MOUSEWHEEL,
        wParam: pack(120, 0),
        ..Default::default()
    };
    // SAFETY: Posts synthetic wheel messages to this test thread's own hidden HWND.
    unsafe {
        assert_ne!(PostMessageW(hwnd, WM_MOUSEWHEEL, pack(120, 0), 0), 0);
        assert_ne!(PostMessageW(hwnd, WM_MOUSEWHEEL, pack(-60, 0), 0), 0);
        assert_ne!(PostMessageW(hwnd, WM_MOUSEWHEEL, pack(-120, 0), 1), 0);
        assert_ne!(PostMessageW(hwnd, WM_MOUSEWHEEL, pack(120, 0x0008), 1), 0);
    }
    assert_eq!(coalesce_wheel_delta(hwnd, &first), 180);
    let mut next = MSG::default();
    // SAFETY: The wheel event at the new pointer position belongs to this test HWND.
    unsafe {
        assert_ne!(
            PeekMessageW(&raw mut next, hwnd, WM_MOUSEWHEEL, WM_MOUSEWHEEL, PM_REMOVE),
            0
        );
    }
    assert_eq!(next.lParam, 1);
    assert_eq!(coalesce_wheel_delta(hwnd, &next), -120);
    // SAFETY: Reads back the mismatched-modifier message left in the queue and destroys HWND.
    unsafe {
        assert_ne!(
            PeekMessageW(&raw mut next, hwnd, WM_MOUSEWHEEL, WM_MOUSEWHEEL, PM_REMOVE),
            0
        );
        assert_eq!(
            (next.wParam & 0xffff, wheel_delta(next.wParam)),
            (0x0008, 120)
        );
        DestroyWindow(hwnd);
    }
    Ok(())
}

#[test]
fn island_media_point_matches_rendered_seek_bar_centerline() -> Result<()> {
    for island in [false, true] {
        let mut view = MainView::new(Layout {
            island,
            widget: true,
        })?;
        view.navigate(NotchView::Media, 0.0);
        let frame = view.frame(900.0);
        let top = if island { 8.0 } else { 0.0 };
        let island_extra = if island { 3.5 } else { 0.0 };
        let left = (f64::from(crate::render::WIDTH)
            - crate::render::media_content_width(&frame, &view))
            / 2.0
            + frame.media_x;
        let notch_left = (f64::from(crate::render::WIDTH) - frame.width) / 2.0;
        let start = left - notch_left + crate::media::TRACK_LEFT;
        let text_y = frame.content_y + island_extra + frame.playback_y + 24.735;
        let cases = [
            ((start + 78.0, text_y + 57.0), TransportAction::Seek),
            ((start + 16.0, text_y + 93.53), TransportAction::Previous),
            (
                (start + 89.5, text_y + 93.53),
                TransportAction::TogglePlayPause,
            ),
            ((start + 163.0, text_y + 93.53), TransportAction::Next),
        ];
        for (notch_pt, expected) in cases {
            let win_y = top + notch_pt.1;
            let local = media_local_point(&frame, &view, (notch_pt.0, win_y - top));
            assert_eq!(crate::media::hit(local), Some(expected));
            let moving = crate::motion::Frame {
                media_scale_delta: -0.12,
                media_x: 18.0,
                media_y: 5.0,
                ..frame
            };
            let (sx, sy) = crate::motion::liquid_axes(0.88);
            let pivot_x = frame.width * 0.5;
            let pivot_y = if island { 74.0 } else { 70.5 };
            let point = (
                pivot_x + moving.media_x + (notch_pt.0 - pivot_x) * sx,
                pivot_y + (notch_pt.1 + moving.media_y - pivot_y) * sy,
            );
            let mapped = media_local_point(&moving, &view, point);
            assert!((mapped.0 - local.0).abs() < 1e-6);
            assert!((mapped.1 - local.1).abs() < 1e-6);
        }
    }
    Ok(())
}

#[test]
fn second_tap_does_not_hijack_interactive_media_controls() -> Result<()> {
    let root = std::env::temp_dir().join(format!("VNotch-SecondTap-{}", std::process::id()));
    let (preferences, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = MainView::new(Layout {
        island: true,
        widget: true,
    })?;
    view.settings.enable_gesture_controls = true;
    view.settings.allow_notch_dragging = false;
    view.playback.snapshot.is_playing = true;
    view.playback.snapshot.track = "Track".into();
    let hwnd = power_win32::create(
        null_mut(),
        POINT::default(),
        w!("VNotchSecondTapControlTest"),
        w!(""),
    )?;
    let mut host = create_preview(hwnd, view, preferences, true)?;
    let header = (0.0, 15.0);
    host.pointer_input(&test_pointer_msg(&host, WM_LBUTTONDOWN, header), 20.0, 0)?;
    host.pointer_input(&test_pointer_msg(&host, WM_LBUTTONUP, header), 40.0, 0)?;
    assert_eq!(host.view.target(), NotchView::Media);
    let frame = host.view.frame(200.0);
    let left = (f64::from(crate::render::WIDTH)
        - crate::render::media_content_width(&frame, &host.view))
        / 2.0
        + frame.media_x;
    let play_y = 8.0 + frame.content_y + 3.5 + frame.playback_y + 24.735 + 93.53;
    let play_win = (left + 211.5, play_y);
    host.pointer_input(&test_pointer_msg(&host, WM_LBUTTONDOWN, play_win), 200.0, 0)?;
    assert!(!host.gestures.tracking());
    host.pointer_input(&test_pointer_msg(&host, WM_LBUTTONDOWN, header), 210.0, 0)?;
    assert!(host.gestures.tracking());
    drop(host);
    // SAFETY: This hidden test window belongs to the calling thread.
    unsafe { DestroyWindow(hwnd) };
    let _ = std::fs::remove_dir_all(root);
    Ok(())
}

fn assert_media_transport_clicks(island: bool) -> Result<()> {
    let root =
        std::env::temp_dir().join(format!("VNotch-MediaClick-{island}-{}", std::process::id()));
    let (preferences, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = MainView::new(Layout {
        island,
        widget: true,
    })?;
    view.playback.snapshot.track = "Song".into();
    view.playback.snapshot.duration_ticks = 300 * 10_000_000;
    view.playback.snapshot.is_seek_enabled = true;
    view.navigate(NotchView::Media, 0.0);
    let frame = view.frame(900.0);
    let hwnd = power_win32::create(
        null_mut(),
        POINT::default(),
        w!("VNotchMediaClickTest"),
        w!(""),
    )?;
    let mut host = create_preview(hwnd, view, preferences, true)?;
    assert!(!host.reduced_motion);
    assert!(!host.refresh_motion());
    assert!(!host.reduced_motion);
    let (top, extra) = if island { (8.0, 3.5) } else { (0.0, 0.0) };
    let left = (f64::from(crate::render::WIDTH)
        - crate::render::media_content_width(&frame, &host.view))
        / 2.0
        + frame.media_x;
    let y = top + frame.content_y + extra + frame.playback_y + 24.735 + 93.53;
    for (dx, expected, at) in [
        (16.0, TransportAction::Previous, 1000.0),
        (89.5, TransportAction::TogglePlayPause, 1400.0),
        (163.0, TransportAction::Next, 1800.0),
    ] {
        let pt = (left + crate::media::TRACK_LEFT + dx, y);
        host.pointer_input(&test_pointer_msg(&host, WM_LBUTTONDOWN, pt), at, 0)?;
        assert_eq!(host.view.playback.held, Some(expected));
        host.pointer_input(&test_pointer_msg(&host, WM_LBUTTONUP, pt), at + 20.0, 0)?;
        assert_eq!(host.view.playback.held, None);
        assert!(host.view.playback.moving(at + 30.0));
    }
    drop(host);
    // SAFETY: This hidden test window belongs to the calling thread.
    unsafe { DestroyWindow(hwnd) };
    let _ = std::fs::remove_dir_all(root);
    Ok(())
}

#[test]
fn clicking_rendered_media_transport_buttons_fires_commands() -> Result<()> {
    assert_media_transport_clicks(false)?;
    assert_media_transport_clicks(true)
}

#[test]
fn expired_post_startup_trim_never_clamps_greeting_clock_to_1ms() -> Result<()> {
    let root = std::env::temp_dir().join(format!("VNotch-TrimSpin-{}", std::process::id()));
    let (preferences, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.settings.auto_animation_fps = true;
    let hwnd = power_win32::create(null_mut(), POINT::default(), w!("VNotchTrimSpin"), w!(""))?;
    let res = (|| -> Result<()> {
        let mut host = create_preview(hwnd, view, preferences, true)?;
        host.clock.refresh = 144;
        host.startup.animation = Some(Startup::new(&host.view.settings)?);
        host.trim.due = Some(Instant::now() - Duration::from_millis(50));
        let frame_start = host.clock.begin_frame();
        scheduler::schedule(&mut host, 100.0);
        assert_eq!(
            host.clock.scheduled_period(),
            host.clock.animation_period(&host.view.settings)
        );
        assert!(host.clock.scheduled_period() > Duration::from_millis(5));
        assert!(scheduler::tick(&mut host, 100.0, 0)?);
        assert!(host.trim.due.is_some_and(|due| due > frame_start));
        host.startup.animation = None;
        host.trim.due = Some(Instant::now() - Duration::from_millis(50));
        let _ = scheduler::tick(&mut host, 7000.0, 0)?;
        assert!(host.trim.due.is_none());
        Ok(())
    })();
    // SAFETY: This hidden test window belongs to the calling thread.
    unsafe { DestroyWindow(hwnd) };
    let _ = std::fs::remove_dir_all(root);
    res
}
