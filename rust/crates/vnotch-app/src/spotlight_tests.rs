use super::super::Surface;
use super::motion::{Motion, Pose};
use super::pointer::UI_TRANSCRIPT_DRAG;
use super::view::View;
use super::win32::CAPTURE_LOST;
use super::worker::Reply;
use super::{Event, Notch, Spotlight, ai, chat_view, view};
use crate::Result;
use std::time::Instant;
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_core::settings::NotchSettings;
use vnotch_core::spotlight::{
    SearchCompleteness, SpotlightResultKind as Kind, SpotlightSearchItem as Item,
};
use windows_sys::Win32::Foundation::{POINT, RECT, SIZE};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_A, VK_APPS, VK_DOWN, VK_ESCAPE, VK_F10, VK_HOME, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE,
    VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MSG, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
};

#[test]
fn history_clear_invalidates_replies_and_only_removes_usage() -> Result<()> {
    use std::{
        fs,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };
    let profile = std::env::temp_dir().join(format!(
        "spotlight-clear-{}",
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ));
    fs::create_dir(&profile)?;
    let usage = profile.join("spotlight-usage.json");
    fs::write(&usage, "{}")?;
    let keep = profile.join("keep.txt");
    fs::write(&keep, "fixture")?;
    let settings = NotchSettings {
        enable_spotlight: false,
        enable_local_only_mode: true,
        save_ai_chat_history: false,
        ..Default::default()
    };
    let mut popup = Spotlight::new(std::ptr::null_mut(), profile.clone(), &settings, true)?;
    popup.shell.host.set("fixture", false);
    popup.launch.restore = Some(("fixture".into(), 0.));
    let g = popup.scene.model.search.begin("fixture".into(), 0.);
    popup.scene.model.search.pending = true;
    popup.clear_history()?;
    let start = Instant::now();
    let result = loop {
        assert!(start.elapsed() < Duration::from_secs(5));
        if !popup
            .launch
            .worker
            .as_ref()
            .unwrap()
            .replies
            .wait_non_empty(Duration::from_millis(100))
        {
            continue;
        }
        popup.session().replies()?;
        if let Some(ok) = popup.next_history_clear() {
            break ok;
        }
    };
    assert!(result && keep.is_file() && !usage.exists());
    assert!(popup.launch.restore.is_none() && popup.shell.host.read().0.is_empty());
    assert!(!popup.scene.model.search.pending && popup.scene.model.search.query.is_empty());
    assert!(!popup.scene.model.search.publish(
        (g, vec![]),
        Some(SearchCompleteness::Complete),
        10.
    ));
    popup.shutdown()?;
    fs::remove_file(keep)?;
    fs::remove_dir(profile)?;
    Ok(())
}
#[test]
fn ai_click_requires_the_same_action_on_press_and_release() -> Result<()> {
    let settings = NotchSettings {
        enable_spotlight: false,
        enable_local_only_mode: true,
        save_ai_chat_history: false,
        ..Default::default()
    };
    let mut popup = Spotlight::new(std::ptr::null_mut(), std::env::temp_dir(), &settings, true)?;
    popup.scene.model.ai = true;
    popup.scene.model.panel.push(chat_view::Entry::simple(
        chat_view::Style::Prompt,
        "Test".into(),
        [25., 151., 140., 32.],
    ));
    popup
        .chat
        .ai
        .buttons
        .push(ai::Button::Prompt("first".into()));
    let down = MSG {
        message: WM_LBUTTONDOWN,
        ..Default::default()
    };
    let up = MSG {
        message: WM_LBUTTONUP,
        ..Default::default()
    };
    popup.session().mouse_input().chat_mouse(&down, 55., 165.)?;
    popup.chat.ai.buttons[0] = ai::Button::Prompt("next".into());
    popup.session().mouse_input().chat_mouse(&up, 55., 165.)?;
    assert!(popup.shell.host.read().0.is_empty());
    popup.session().mouse_input().chat_mouse(&down, 55., 165.)?;
    popup.session().mouse_input().chat_mouse(&up, 500., 165.)?;
    assert!(popup.shell.host.read().0.is_empty());
    popup.session().mouse_input().chat_mouse(&down, 55., 165.)?;
    popup.session().mouse_input().chat_mouse(&up, 55., 165.)?;
    assert_eq!(popup.shell.host.read().0, "next");
    popup.shutdown()
}

#[test]
fn only_pointer_activation_with_motion_enabled_animates_providers() -> Result<()> {
    let settings = NotchSettings {
        enable_spotlight: false,
        enable_local_only_mode: true,
        save_ai_chat_history: false,
        ..Default::default()
    };
    let mut popup = Spotlight::new(std::ptr::null_mut(), std::env::temp_dir(), &settings, false)?;
    popup.scene.model.ai = true;
    popup.chat.ai.buttons.push(ai::Button::Providers);
    popup.scene.model.panel.push(chat_view::Entry::simple(
        chat_view::Style::Provider,
        "Provider".into(),
        [67., 85., 150., 32.],
    ));
    popup.session().conversation().ai_action(0)?;
    assert!(!popup.scene.model.provider_menu.as_ref().unwrap().moving());
    popup
        .session()
        .conversation()
        .keyboard_focus()
        .close_providers();
    for reduced in [false, true] {
        popup.scene.model.reduced = reduced;
        for message in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
            let msg = MSG {
                message,
                ..Default::default()
            };
            popup.session().mouse_input().chat_mouse(&msg, 100., 104.)?;
        }
        assert_eq!(
            popup.scene.model.provider_menu.as_ref().unwrap().moving(),
            !reduced
        );
        popup
            .session()
            .conversation()
            .keyboard_focus()
            .close_providers();
    }
    popup.shutdown()
}

#[test]
fn provider_popup_owns_keyboard_and_requires_matching_clicks() -> Result<()> {
    use vnotch_core::spotlight::AiProvider;
    let settings = NotchSettings {
        enable_spotlight: false,
        enable_local_only_mode: true,
        save_ai_chat_history: false,
        spotlight_gemini_api_key: Some("fixture".into()),
        spotlight_gemini_model: "gemini-test".into(),
        ..Default::default()
    };
    let mut popup = Spotlight::new(std::ptr::null_mut(), std::env::temp_dir(), &settings, true)?;
    popup.scene.model.ai = true;
    popup.shell.host.set("draft", false);
    popup.chat.ai.buttons.push(ai::Button::Providers);
    popup.session().conversation().ai_action(0)?;
    popup
        .session()
        .mouse_input()
        .provider_mouse(WM_LBUTTONDOWN, 100., 186.)?;
    popup
        .session()
        .mouse_input()
        .provider_mouse(WM_LBUTTONUP, 100., 143.)?;
    assert!(popup.scene.model.provider_menu.is_some());
    popup
        .session()
        .mouse_input()
        .provider_mouse(WM_LBUTTONDOWN, 510., 219.)?;
    assert!(popup.scene.model.provider_menu.is_none());
    assert_eq!(popup.scene.model.index, 0);
    popup.session().conversation().ai_action(0)?;
    assert!(popup.session().keyboard().key(VK_TAB, false)?);
    assert!(popup.scene.model.ai && popup.scene.model.provider_menu.is_some());
    assert!(popup.session().keyboard().key(VK_RETURN, false)?);
    assert!(popup.scene.model.provider_menu.is_none());
    assert_eq!(popup.shell.host.read().0, "draft");
    assert_eq!(
        popup.settings.spotlight_ai_provider,
        AiProvider::OpenAi.as_str()
    );
    let mut view = view::View::new(96, "en")?;
    popup.chat.ai.panel(
        &mut popup.scene.model,
        &view.loc,
        (&mut view.font, view.scale),
    )?;
    assert_eq!(popup.scene.model.brand, Some(AiProvider::Gemini));
    popup.shutdown()
}

#[test]
fn ime_owns_keys_until_synchronous_end_even_with_queued_notifications() -> Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SendMessageW, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION,
    };
    let settings = NotchSettings {
        enable_spotlight: false,
        enable_local_only_mode: true,
        save_ai_chat_history: false,
        ..Default::default()
    };
    let mut popup = Spotlight::new(std::ptr::null_mut(), std::env::temp_dir(), &settings, true)?;
    popup.shell.visibility.open = true;
    popup.scene.model.ai = true;
    let hwnd = popup.shell.host.edit;
    let key = |code: u16| MSG {
        hwnd,
        message: WM_KEYDOWN,
        wParam: code.into(),
        ..Default::default()
    };
    // SAFETY: The test owns this live EDIT on the current thread.
    unsafe { SendMessageW(hwnd, WM_IME_STARTCOMPOSITION, 0, 0) };
    assert!(!popup.handle_message(&key(VK_RETURN))?);
    assert!(!popup.handle_message(&key(VK_ESCAPE))?);
    popup.session().search_session().composition()?;
    popup.shell.host.set("Thử e\u{301} مرحبا 日 🌱", false);
    // SAFETY: Deliver commit before the queued owner notification.
    unsafe { SendMessageW(hwnd, WM_IME_ENDCOMPOSITION, 0, 0) };
    assert!(popup.handle_message(&key(VK_DOWN))?);
    assert_eq!(popup.chat.ai.draft, "Thử e\u{301} مرحبا 日 🌱");
    assert!(!popup.shell.visibility.closing);
    popup.shutdown()
}

#[test]
fn closing_chat_resets_toolbar_focus_before_reverse_and_keeps_pending_input() -> Result<()> {
    let settings = NotchSettings {
        enable_spotlight: false,
        enable_local_only_mode: true,
        save_ai_chat_history: false,
        ..Default::default()
    };
    let mut popup = Spotlight::new(std::ptr::null_mut(), std::env::temp_dir(), &settings, true)?;
    popup.shell.visibility.open = true;
    popup.scene.model.ai = true;
    popup.scene.model.reduced = false;
    popup.shell.host.set("Thử e\u{301} مرحبا 日 🌱", false);
    let mut view = View::new(120, "ar")?;
    popup.chat.ai.panel(
        &mut popup.scene.model,
        &view.loc,
        (&mut view.font, view.scale),
    )?;
    popup
        .session()
        .conversation()
        .keyboard_focus()
        .ai_focus(VK_DOWN, false);
    popup
        .session()
        .conversation()
        .keyboard_focus()
        .ai_focus(VK_DOWN, false);
    popup.close()?;
    assert!(popup.shell.visibility.closing);
    assert_eq!(popup.chat.ai.draft, "Thử e\u{301} مرحبا 日 🌱");
    popup
        .session()
        .conversation()
        .keyboard_focus()
        .ai_focus(VK_DOWN, false);
    popup
        .session()
        .conversation()
        .keyboard_focus()
        .ai_focus(VK_DOWN, false);
    assert!(
        popup
            .session()
            .keyboard()
            .ai_key(VK_SPACE, (false, false, false))?
    );
    assert!(popup.scene.model.provider_menu.is_some());
    assert_eq!(popup.shell.host.read().0, popup.chat.ai.draft);
    popup
        .session()
        .conversation()
        .keyboard_focus()
        .close_providers();
    popup.scene.model.index = usize::MAX;
    popup.scene.model.search.query = popup.chat.ai.draft.clone();
    assert!(
        popup
            .session()
            .keyboard()
            .ai_key(VK_A, (true, false, false))?
    );
    assert_eq!(
        popup.shell.host.read().1,
        (0, popup.chat.ai.draft.encode_utf16().count())
    );
    popup.shutdown()
}

#[test]
fn lost_capture_and_mouse_leave_clear_pointer_state() -> Result<()> {
    let settings = NotchSettings {
        enable_spotlight: false,
        enable_local_only_mode: true,
        save_ai_chat_history: false,
        ..Default::default()
    };
    let mut popup = Spotlight::new(std::ptr::null_mut(), std::env::temp_dir(), &settings, true)?;
    popup.shell.visibility.open = true;
    popup.scene.pointer.drag = Some(3);
    popup.scene.model.hover = Some(1);
    for message in [CAPTURE_LOST, super::super::WM_MOUSELEAVE] {
        assert!(popup.handle_message(&MSG {
            hwnd: popup.shell.host.hwnd,
            message,
            ..Default::default()
        })?);
    }
    assert!(popup.scene.pointer.drag.is_none() && popup.scene.model.hover.is_none());
    popup.shutdown()
}

#[test]
fn result_hover_glide_and_leave_settle_cleanly_to_idle() -> Result<()> {
    let settings = NotchSettings {
        enable_spotlight: false,
        enable_local_only_mode: true,
        save_ai_chat_history: false,
        ..Default::default()
    };
    let mut popup = Spotlight::new(std::ptr::null_mut(), std::env::temp_dir(), &settings, false)?;
    let g = popup.scene.model.search.begin("a".into(), 0.);
    let rows = vec![
        Item::new("1", Kind::Application, "One", "one"),
        Item::new("2", Kind::Application, "Two", "two"),
    ];
    popup
        .scene
        .model
        .search
        .publish((g, rows), Some(SearchCompleteness::Complete), 10.);
    let mv = MSG {
        message: WM_MOUSEMOVE,
        ..Default::default()
    };
    popup
        .session()
        .mouse_input()
        .result_mouse(&mv, (100., 90.), 500.)?;
    assert!(
        popup
            .session()
            .frame_update()
            .presentation()
            .animating(540.)
    );
    popup
        .session()
        .mouse_input()
        .result_mouse(&mv, (100., 150.), 650.)?;
    assert!(
        popup
            .session()
            .frame_update()
            .presentation()
            .animating(720.)
            && popup.scene.model.result_hover.y.value(720.) > 0.
    );
    popup.scene.model.fade_hover(850.);
    assert!(
        popup
            .session()
            .frame_update()
            .presentation()
            .animating(920.)
    );
    assert!(
        !popup
            .session()
            .frame_update()
            .presentation()
            .animating(1100.)
    );
    popup.shutdown()
}
#[test]
fn park_releases_surface_and_rejects_late_callbacks() -> Result<()> {
    let settings = NotchSettings {
        enable_spotlight: false,
        enable_local_only_mode: true,
        save_ai_chat_history: false,
        ..Default::default()
    };
    let mut host = Spotlight::new(std::ptr::null_mut(), std::env::temp_dir(), &settings, true)?;
    let mut previous = 0;
    let motion = Motion::open(0., 66., None, false);
    for (step, dpi) in [96, 120, 144, 96, 144, 120].into_iter().enumerate() {
        let mut view = View::new(dpi, "vi")?;
        let now = step as f64 * 75.;
        let p = motion.sample(now);
        view.draw(&host.scene.model, p, now)?;
        let size = SIZE {
            cx: view.image.width() as i32,
            cy: view.image.height() as i32,
        };
        host.scene.frame.surface = Some(Surface::allocate_surface(view, size, dpi)?);
        host.shell.visibility.open = true;
        let g = host.scene.model.search.begin("fixture".into(), now);
        assert!(g > previous);
        previous = g;
        let session = host.shell.visibility.id;
        host.close()?;
        host.confirm(session, true)?;
        assert!(host.scene.frame.surface.is_none() && !host.shell.visibility.open);
        assert!(matches!(host.next_event(), Some(Event::Closed)));
        assert!(!host.scene.model.search.publish(
            (g, vec![]),
            Some(SearchCompleteness::Complete),
            now + 10.
        ));
        assert!(host.launch.worker.is_none());
    }
    host.shutdown()
}

fn test_popup(reduced: bool) -> Result<Spotlight> {
    let settings = NotchSettings {
        enable_spotlight: false,
        enable_local_only_mode: true,
        save_ai_chat_history: false,
        spotlight_default_ai: true,
        ..Default::default()
    };
    Spotlight::new(
        std::ptr::null_mut(),
        std::env::temp_dir(),
        &settings,
        reduced,
    )
}

#[test]
fn stale_glass_wakes_are_handled_without_running_another_draw() -> Result<()> {
    let mut popup = test_popup(false)?;
    let wake = MSG {
        hwnd: popup.shell.host.hwnd,
        message: super::win32::GLASS_FRAME,
        ..Default::default()
    };
    for open in [true, false] {
        popup.shell.visibility.open = open;
        assert_eq!(popup.session().dispatch(&wake)?, Some(true));
    }
    popup.shutdown()
}

#[test]
fn spotlight_glass_follows_the_scheduled_frame_and_stops_during_handoff() -> Result<()> {
    let mut popup = test_popup(false)?;
    let hwnd = popup.shell.host.hwnd;
    let visibility = &mut popup.shell.visibility;
    visibility.open = true;
    visibility.shared_clock = true;
    let now = Instant::now();
    assert!(visibility.needs_glass_redraw());
    visibility.schedule(hwnd, now, Some(std::time::Duration::from_millis(16)))?;
    assert!(!visibility.needs_glass_redraw());
    visibility.schedule(hwnd, now, None)?;
    assert!(visibility.needs_glass_redraw());
    visibility.handoff = Some(500.);
    assert!(!visibility.needs_glass_redraw());
    popup.shutdown()
}

#[test]
fn spotlight_returns_its_last_glass_plate_once_after_the_exit_morph() -> Result<()> {
    let mut popup = test_popup(false)?;
    popup.settings.notch_style = "liquidglass".into();
    popup.session().sync_surface()?;
    popup.shell.visibility.open = true;
    popup.shell.visibility.closing = true;
    let notch = Pose {
        width: 200.,
        height: 32.,
        top_radius: 0.,
        ..Pose::default()
    };
    popup
        .scene
        .frame
        .motion
        .close_with_ears(0., Some(notch), true);
    let dpi = popup.scene.frame.dpi;
    let config = &popup.settings.liquid_glass;
    let plan = crate::glass::Plan::new(
        &crate::motion::Frame {
            width: notch.width,
            height: notch.height,
            radius: notch.radius,
            morphing: true,
            ..Default::default()
        },
        config,
        crate::glass::Placement {
            scale: f64::from(dpi) / 96.,
            center: (960, 0),
            desktop: (0, 0, 1920, 1080),
            island: false,
        },
    )?;
    let plate = crate::glass::Plate::synthetic_for_test(&plan, config, true)?;
    let surface = popup
        .scene
        .frame
        .surface
        .as_mut()
        .ok_or("missing Spotlight surface")?;
    surface.renderer.glass_access = crate::glass::GlassAccess::Live;
    surface.renderer.set_glass(Some(plate));
    assert!(popup.take_return_glass(dpi).is_none());
    popup.session().finish_close(600.)?;
    assert!(matches!(popup.next_event(), Some(Event::ReturnHandoff)));
    assert!(popup.take_return_glass(dpi).is_some());
    assert!(popup.take_return_glass(dpi).is_none());
    popup.shutdown()
}

#[test]
fn spotlight_capture_follows_quick_invisible_mode_changes() -> Result<()> {
    let mut popup = test_popup(true)?;
    for enabled in [true, false] {
        popup.apply_invisible(enabled)?;
        assert_eq!(popup.settings.invisible_mode, enabled);
    }
    popup.shutdown()
}

#[test]
fn ai_memory_releases_when_hidden_skips_inflight_and_restores_scroll() -> Result<()> {
    use vnotch_core::spotlight::SpotlightAiMessage;
    let mut popup = test_popup(true)?;
    popup.session().sync_surface()?;
    popup.shell.visibility.open = true;
    popup.scene.model.ai = true;
    for i in 0..24 {
        popup
            .chat
            .ai
            .messages
            .push(SpotlightAiMessage::new("assistant", format!("Line {i}")));
    }
    popup.session().frame_update().sync_ai_panel(10.)?;
    popup.scene.model.scroll = 80;
    popup.session().hide(false)?;
    assert!(popup.chat.ai_memory.timer && !popup.chat.ai_memory.released);
    popup.chat.ai_memory.release_hidden(
        popup.shell.host.hwnd,
        popup.shell.visibility.open,
        (&mut popup.chat.ai, &mut popup.scene.model),
    );
    assert!(popup.chat.ai_memory.released && !popup.chat.ai_memory.timer);
    assert!(popup.chat.ai.buttons.is_empty() && popup.scene.model.panel.is_empty());
    popup.session().sync_surface()?;
    popup.shell.visibility.open = true;
    popup.scene.model.ai = true;
    popup.session().frame_update().sync_ai_panel(20.)?;
    assert_eq!(popup.scene.model.scroll, 80);
    assert!(!popup.chat.ai_memory.released && !popup.chat.ai.buttons.is_empty());
    popup.shutdown()
}

#[test]
fn pin_feedback_delays_refresh_and_failed_launch_removes_row() -> Result<()> {
    let mut popup = test_popup(false)?;
    popup.session().sync_surface()?;
    popup.shell.visibility.open = true;
    let g = popup.scene.model.search.begin("calc".into(), 0.);
    let rows = vec![
        Item::new("1", Kind::Application, "Calc", r"C:\Calc.exe"),
        Item::new("2", Kind::Application, "Notes", r"C:\Notes.exe"),
    ];
    popup
        .scene
        .model
        .search
        .publish((g, rows), Some(SearchCompleteness::Complete), 10.);
    popup
        .session()
        .responses()
        .reply(Reply::Pinned(g, r"C:\Calc.exe".into(), true), 100.)?;
    assert!(popup.scene.model.search.rows[0].is_pinned);
    assert!(
        popup
            .session()
            .frame_update()
            .presentation()
            .animating(200.)
    );
    assert_eq!(
        popup.scene.model.pin_feedback.as_ref().unwrap().duration,
        240.
    );
    popup.launch.launching = Some(r"C:\Calc.exe".into());
    popup
        .session()
        .responses()
        .handle_launch_reply((false, false, "Calc".into()), 500.);
    assert_eq!(popup.scene.model.search.rows.len(), 1);
    assert_eq!(popup.scene.model.search.rows[0].id, "2");
    assert!(popup.scene.frame.shake >= 0.);
    popup.shutdown()
}

#[test]
fn ai_memory_skips_release_while_request_is_inflight() -> Result<()> {
    use vnotch_core::spotlight::SpotlightAiMessage;
    let mut popup = test_popup(true)?;
    popup
        .chat
        .ai
        .messages
        .push(SpotlightAiMessage::new("user", "Hi"));
    popup.chat.ai.buttons.push(ai::Button::Copy);
    popup.chat.ai.mark_running_for_test(99);
    popup.chat.ai_memory.schedule(
        popup.shell.host.hwnd,
        popup.shell.visibility.open,
        &popup.chat.ai,
    );
    assert!(popup.chat.ai_memory.timer);
    popup.chat.ai_memory.release_hidden(
        popup.shell.host.hwnd,
        popup.shell.visibility.open,
        (&mut popup.chat.ai, &mut popup.scene.model),
    );
    assert!(!popup.chat.ai_memory.released && !popup.chat.ai.buttons.is_empty());
    popup.chat.ai.cancel()?;
    popup.chat.ai_memory.release_hidden(
        popup.shell.host.hwnd,
        popup.shell.visibility.open,
        (&mut popup.chat.ai, &mut popup.scene.model),
    );
    assert!(popup.chat.ai_memory.released && popup.chat.ai.buttons.is_empty());
    popup.shutdown()
}

#[test]
fn reply_icon_hydrates_row_when_icon_path_is_none() -> Result<()> {
    let mut popup = test_popup(true)?;
    popup.shell.visibility.open = true;
    let gen_id = popup.scene.model.search.begin("exp".into(), 0.);
    let rows = vec![
        Item::new(
            "app",
            Kind::Application,
            "Explorer",
            r"C:\Windows\explorer.exe",
        ),
        Item::new("doc", Kind::File, "Notes.txt", r"C:\Notes.txt"),
    ];
    popup.session().responses().reply(
        Reply::Batch(gen_id, rows, true, SearchCompleteness::Complete),
        10.,
    )?;
    let bmp = image::RgbaImage::from_pixel(4, 4, image::Rgba([40, 180, 90, 255]));
    popup.session().responses().reply(
        Reply::Icon(gen_id, r"C:\Windows\explorer.exe".into(), bmp.clone()),
        20.,
    )?;
    popup
        .session()
        .responses()
        .reply(Reply::Icon(gen_id, r"C:\Notes.txt".into(), bmp), 20.)?;
    assert!(
        popup
            .scene
            .model
            .icons
            .contains_key(r"C:\Windows\explorer.exe")
    );
    assert!(!popup.scene.model.icons.contains_key(r"C:\Notes.txt"));
    popup.shutdown()
}

#[test]
fn sync_ai_panel_drives_chat_motion_and_open_snapshot_hooks() -> Result<()> {
    let mut popup = test_popup(false)?;
    popup.session().sync_surface()?;
    popup.shell.visibility.open = true;
    popup.scene.model.ai = true;
    popup.session().frame_update().sync_ai_panel(10.)?;
    assert!(popup.scene.model.chat_motion.nav[1].mark_w.value_quad(10.) > 0.);
    popup.set_open_snapshot(Some(image::RgbaImage::new(4, 4)));
    assert!(popup.scene.glass.open_snapshot.is_some());
    assert!(!popup.morphs_from_notch());
    popup.set_notch(Some(Notch {
        bounds: RECT {
            left: 0,
            top: 0,
            right: 200,
            bottom: 32,
        },
        top: 0.,
        bottom: 14.,
    }));
    assert!(popup.morphs_from_notch());
    popup.shutdown()
}

#[test]
fn quick_actions_require_a_fresh_open_and_matching_back_press() -> Result<()> {
    let mut popup = test_popup(true)?;
    let generation = popup.scene.model.search.begin("one".into(), 0.);
    let item = Item::new("1", Kind::Application, "One", "one");
    popup.scene.model.search.publish(
        (generation, vec![item]),
        Some(SearchCompleteness::Complete),
        10.,
    );
    popup.scene.model.search.select(0, false, 12.);
    for (key, shift) in [(VK_APPS, false), (VK_F10, true)] {
        assert!(
            popup
                .session()
                .keyboard()
                .search_key(key, (false, shift, true))?
        );
        assert!(!popup.scene.model.menu_open());
    }
    popup
        .session()
        .keyboard()
        .search_key(VK_APPS, (false, false, false))?;
    assert!(popup.scene.model.menu_open());
    popup
        .session()
        .mouse_input()
        .pointer_input()
        .menu_back_mouse(WM_LBUTTONUP, (30., 95.), 20.)?;
    assert!(popup.scene.model.menu_open());
    popup
        .session()
        .mouse_input()
        .pointer_input()
        .menu_back_mouse(WM_LBUTTONDOWN, (30., 95.), 30.)?;
    popup
        .session()
        .mouse_input()
        .pointer_input()
        .menu_back_mouse(WM_LBUTTONUP, (90., 95.), 40.)?;
    assert!(popup.scene.model.menu_open());
    popup
        .session()
        .mouse_input()
        .pointer_input()
        .menu_back_mouse(WM_LBUTTONDOWN, (30., 95.), 50.)?;
    popup
        .session()
        .mouse_input()
        .pointer_input()
        .menu_back_mouse(WM_LBUTTONUP, (30., 95.), 60.)?;
    assert!(!popup.scene.model.menu_open());
    popup.shutdown()
}

#[test]
fn ai_navigation_visits_each_response_once_and_returns_focus_to_input() -> Result<()> {
    use chat_view::{Entry, Style};
    let mut popup = test_popup(true)?;
    popup.session().sync_surface()?;
    let model = &mut popup.scene.model;
    model.ai = true;
    model.focus = true;
    model.index = usize::MAX;
    for (style, text, message) in [
        (Style::Copy(false), "", None),
        (Style::MessageCopy(4), "copy", Some(4)),
        (Style::Assistant, "a🌱b", Some(4)),
        (Style::CodeLine, "let x", Some(4)),
        (Style::Refresh(true), "refresh", None),
        (Style::Stop, "stop", None),
    ] {
        let mut entry = Entry::simple(style, text.into(), [26., 167., 300., 24.]);
        entry.msg_index = message;
        model.panel.push(entry);
    }
    assert!(model.input_focused());
    popup
        .session()
        .keyboard()
        .ai_key(VK_UP, (false, false, false))?;
    popup
        .session()
        .keyboard()
        .ai_key(VK_TAB, (true, true, false))?;
    assert_eq!(popup.scene.model.index, usize::MAX);
    popup
        .session()
        .conversation()
        .keyboard_focus()
        .ai_focus(VK_TAB, true);
    assert_eq!(popup.scene.model.index, 5);
    popup
        .session()
        .conversation()
        .keyboard_focus()
        .ai_focus(VK_TAB, true);
    assert_eq!(popup.scene.model.index, 4);
    popup
        .session()
        .conversation()
        .keyboard_focus()
        .ai_focus(VK_TAB, true);
    assert_eq!(popup.scene.model.index, 2);
    assert!(!popup.scene.model.input_focused());
    assert!(
        popup
            .session()
            .keyboard()
            .ai_key(VK_A, (true, false, false))?
    );
    assert_eq!(
        chat_view::extract_selection(&popup.scene.model).as_deref(),
        Some("a🌱b\nlet x")
    );
    popup
        .session()
        .keyboard()
        .ai_key(VK_HOME, (true, false, false))?;
    popup
        .session()
        .keyboard()
        .ai_key(VK_RIGHT, (false, true, false))?;
    popup
        .session()
        .keyboard()
        .ai_key(VK_RIGHT, (false, true, false))?;
    assert_eq!(
        chat_view::extract_selection(&popup.scene.model).as_deref(),
        Some("a🌱")
    );
    popup
        .session()
        .conversation()
        .keyboard_focus()
        .ai_focus(VK_TAB, true);
    assert_eq!(popup.scene.model.index, 1);
    popup
        .session()
        .mouse_input()
        .pointer_input()
        .drag_input(WM_LBUTTONDOWN, 30.)?;
    assert!(popup.scene.model.input_focused());
    assert!(popup.scene.model.transcript_sel.is_none());
    popup.shell.host.release_capture();
    popup.shutdown()
}

#[test]
fn chat_wheel_preserves_partial_detents_and_multiple_notches() -> Result<()> {
    let mut popup = test_popup(true)?;
    popup.scene.model.ai = true;
    popup.scene.model.panel_height = 1100.;
    popup.scene.model.scroll = 300;
    for (delta, expected) in [(0i16, 300), (60, 264), (-240, 408), (120, 336)] {
        let msg = MSG {
            message: WM_MOUSEWHEEL,
            wParam: usize::from(delta.cast_unsigned()) << 16,
            ..Default::default()
        };
        popup
            .session()
            .mouse_input()
            .pointer_input()
            .wheel(&msg, 10.)?;
        assert_eq!(popup.scene.model.scroll, expected);
    }
    popup.shutdown()
}

#[test]
fn wheel_updates_hover_and_noop_mousemove_skips_redraw() -> Result<()> {
    let mut popup = test_popup(true)?;
    popup.session().sync_surface()?;
    popup.shell.visibility.open = true;
    let g = popup.scene.model.search.begin("app".into(), 0.);
    let rows: Vec<_> = (0..12)
        .map(|i| {
            Item::new(
                format!("{i}"),
                Kind::Application,
                format!("App {i}"),
                "path",
            )
        })
        .collect();
    popup
        .scene
        .model
        .search
        .publish((g, rows), Some(SearchCompleteness::Complete), 10.);
    let scale = popup.scene.frame.surface.as_ref().unwrap().scale;
    let pt = POINT {
        x: popup.scene.frame.origin.x + round_to_i32_ties_even(((124. + 100.) * scale).round()),
        y: popup.scene.frame.origin.y + round_to_i32_ties_even(((16. + 90.) * scale).round()),
    };
    let move_msg = MSG {
        message: WM_MOUSEMOVE,
        pt,
        ..Default::default()
    };
    assert!(popup.session().mouse_input().mouse(&move_msg)?);
    assert_eq!(popup.scene.model.hover, Some(0));
    assert!(!popup.session().mouse_input().mouse(&move_msg)?);
    let wheel_down = MSG {
        message: WM_MOUSEWHEEL,
        wParam: usize::from((-240_i16).cast_unsigned()) << 16,
        pt,
        ..Default::default()
    };
    assert!(popup.session().mouse_input().mouse(&wheel_down)?);
    assert!(popup.scene.model.search.scroll > 0. && popup.scene.model.hover.is_some_and(|i| i > 0));
    popup.shutdown()
}

#[test]
fn result_click_requires_matching_press_and_release_row() -> Result<()> {
    let mut popup = test_popup(true)?;
    popup.session().sync_surface()?;
    popup.shell.visibility.open = true;
    let g = popup.scene.model.search.begin("a".into(), 0.);
    let rows = vec![
        Item::new("1", Kind::Application, "One", "one"),
        Item::new("2", Kind::Application, "Two", "two"),
    ];
    popup
        .scene
        .model
        .search
        .publish((g, rows), Some(SearchCompleteness::Complete), 10.);
    let down = MSG {
        message: WM_LBUTTONDOWN,
        ..Default::default()
    };
    let up = MSG {
        message: WM_LBUTTONUP,
        ..Default::default()
    };
    popup
        .session()
        .mouse_input()
        .result_mouse(&down, (100., 90.), 20.)?;
    assert_eq!(popup.scene.pointer.pressed_row, Some(0));
    popup
        .session()
        .mouse_input()
        .result_mouse(&up, (100., 150.), 30.)?;
    assert!(popup.scene.pointer.pressed_row.is_none() && popup.launch.launching.is_none());
    popup.shutdown()
}

#[test]
fn hidden_editor_drag_and_surface_sync_avoid_capture_and_keep_input_limit() -> Result<()> {
    let mut popup = test_popup(true)?;
    popup.session().sync_surface()?;
    assert!(popup.scene.frame.surface.as_ref().unwrap().renderer.limit > 0.);
    popup.scene.model.ai = true;
    popup.shell.host.set("a🌱b", false);
    popup.scene.model.search.query = "a🌱b".into();
    popup
        .session()
        .mouse_input()
        .pointer_input()
        .drag_input(WM_LBUTTONDOWN, 200.)?;
    assert!(!popup.shell.host.captured());
    assert_eq!(popup.scene.model.selection, (4, 4));
    let scale = popup.scene.frame.surface.as_ref().unwrap().scale;
    let up = MSG {
        message: WM_LBUTTONUP,
        pt: POINT {
            x: popup.scene.frame.origin.x + round_to_i32_ties_even((124. * scale).round()),
            y: popup.scene.frame.origin.y + round_to_i32_ties_even((46. * scale).round()),
        },
        ..Default::default()
    };
    popup.session().mouse_input().mouse(&up)?;
    assert!(popup.scene.pointer.drag.is_none());
    assert_eq!(popup.scene.model.selection, (0, 4));
    assert!(popup.scene.model.ai);
    popup.shutdown()
}

#[test]
fn switching_chat_while_dragging_or_selecting_clears_transcript_and_drag_flag() -> Result<()> {
    use chat_view::{Entry, Style, TranscriptPos, TranscriptSel};
    let mut popup = test_popup(true)?;
    popup.session().sync_surface()?;
    popup.scene.model.ai = true;
    let mut row0 = Entry::simple(Style::Assistant, "a🌱b".into(), [26., 167., 300., 24.]);
    row0.msg_index = Some(0);
    let mut row1 = Entry::simple(Style::Assistant, "c🌱d".into(), [26., 191., 300., 24.]);
    row1.msg_index = Some(1);
    popup.scene.model.panel = vec![row0, row1];
    popup.scene.model.index = 1;
    popup.scene.model.transcript_sel = Some(TranscriptSel {
        anchor: TranscriptPos { entry: 0, col: 1 },
        caret: TranscriptPos { entry: 1, col: 3 },
    });
    assert!(
        popup
            .session()
            .keyboard()
            .ai_key(VK_LEFT, (false, false, false))?
    );
    assert_eq!(popup.scene.model.index, 0);
    assert_eq!(
        popup.scene.model.transcript_sel,
        Some(TranscriptSel {
            anchor: TranscriptPos { entry: 0, col: 1 },
            caret: TranscriptPos { entry: 0, col: 1 },
        })
    );
    popup.scene.pointer.flags |= UI_TRANSCRIPT_DRAG;
    popup
        .session()
        .conversation()
        .chat_actions()
        .open_or_reset_chat(None)?;
    assert!(popup.scene.model.transcript_sel.is_none());
    assert_eq!(popup.scene.pointer.flags & UI_TRANSCRIPT_DRAG, 0);
    popup.shutdown()
}

#[test]
fn open_snapshot_attaches_live_on_first_enter_and_clears_on_close() -> Result<()> {
    let mut popup = test_popup(false)?;
    popup.session().sync_surface()?;
    let bounds = RECT {
        left: 0,
        top: 0,
        right: 200,
        bottom: 32,
    };
    popup.set_notch(Some(Notch {
        bounds,
        top: 0.,
        bottom: 14.,
    }));
    let now = popup.now();
    popup.shell.visibility.open = true;
    popup.scene.frame.motion = Motion::open(now, 66., Some(Pose::default()), false);
    assert!(popup.scene.frame.motion.delay.abs() <= f64::EPSILON);
    popup.set_open_snapshot(Some(image::RgbaImage::new(4, 4)));
    assert!(popup.scene.model.morph_snapshot.is_some());
    assert!(popup.scene.glass.open_snapshot.is_none());
    assert!((popup.scene.frame.motion.delay - 60.).abs() <= f64::EPSILON);
    popup.scene.glass.open_snapshot = Some(image::RgbaImage::new(4, 4));
    popup.close()?;
    assert!(popup.scene.glass.open_snapshot.is_none());
    popup.scene.glass.open_snapshot = Some(image::RgbaImage::new(4, 4));
    popup.session().park()?;
    assert!(popup.scene.glass.open_snapshot.is_none());
    assert!(popup.scene.frame.surface.is_none());
    assert!(popup.scene.glass.worker.is_none());
    assert!(popup.launch.worker.is_none());
    popup.shutdown()
}

#[test]
fn open_snapshot_drops_immediately_once_open_morph_finishes() -> Result<()> {
    let mut popup = test_popup(false)?;
    popup.session().sync_surface()?;
    popup.set_notch(Some(Notch {
        bounds: RECT {
            left: 0,
            top: 0,
            right: 200,
            bottom: 32,
        },
        top: 0.,
        bottom: 14.,
    }));
    let now = popup.now();
    popup.shell.visibility.open = true;
    popup.scene.frame.motion = Motion::open(now, 66., Some(Pose::default()), false);
    popup.set_open_snapshot(Some(image::RgbaImage::new(4, 4)));
    assert!(popup.scene.model.morph_snapshot.is_some());
    let after_morph = now + popup.scene.frame.motion.duration + 10.;
    popup.scene.glass.open_snapshot = Some(image::RgbaImage::new(4, 4));
    popup
        .session()
        .frame_update()
        .presentation()
        .prune_transient(after_morph);
    assert!(popup.scene.model.morph_snapshot.is_none());
    assert!(popup.scene.glass.open_snapshot.is_none());
    popup.shutdown()
}

#[test]
fn reduced_motion_stops_an_active_glass_transition() -> Result<()> {
    let mut popup = test_popup(false)?;
    popup.scene.model.set_liquid_glass(true);
    popup.scene.frame.motion = Motion::open(0., 280., None, false);
    popup.scene.glass.readability.set_cubic_in_out(1., 0., 360.);
    popup.set_reduced_motion(true);
    assert!(popup.scene.model.reduced);
    assert!(!popup.scene.frame.motion.moving(20.));
    assert!(!popup.scene.glass.readability.moving(20.));
    popup.shutdown()
}

#[test]
fn open_snapshot_skips_delay_under_reduced_motion() -> Result<()> {
    let mut popup = test_popup(true)?;
    popup.session().sync_surface()?;
    let bounds = RECT {
        left: 0,
        top: 0,
        right: 200,
        bottom: 32,
    };
    popup.set_notch(Some(Notch {
        bounds,
        top: 0.,
        bottom: 14.,
    }));
    let now = popup.now();
    popup.shell.visibility.open = true;
    popup.scene.frame.motion = Motion::open(now, 66., Some(Pose::default()), false);
    popup.set_open_snapshot(Some(image::RgbaImage::new(4, 4)));
    assert!(popup.scene.model.morph_snapshot.is_some());
    assert!(popup.scene.frame.motion.delay.abs() <= f64::EPSILON);
    popup.shutdown()
}

#[test]
fn hydrate_prefs_loads_excluded_folders_from_disk_before_worker_reply() -> Result<()> {
    let mut popup = test_popup(true)?;
    std::fs::create_dir_all(&popup.launch.profile)?;
    let prefs_path = popup
        .launch
        .profile
        .join("spotlight-usage.preferences.json");
    std::fs::write(
        &prefs_path,
        r#"{"Apps":[],"ExcludedFolders":["C:\\Users\\Public"]}"#,
    )?;
    assert!(popup.launch.prefs.excluded_folders.is_empty());
    popup.launch.hydrate_prefs();
    assert_eq!(
        popup.launch.prefs.excluded_folders,
        vec![r"C:\Users\Public"]
    );
    assert!(popup.launch.prefs_loaded);
    popup.shutdown()
}

#[test]
fn system_item_confirm_and_launch_failure_localize_key() -> Result<()> {
    let mut popup = test_popup(true)?;
    popup.session().sync_surface()?;
    let item = Item::new(
        "sys:restart",
        Kind::SystemAction,
        "spotlight.system.restart",
        "",
    );
    popup
        .session()
        .search_session()
        .launcher()
        .confirm_item(item, "restart".into());
    let Some(Event::Confirm { title, message, .. }) = popup.next_event() else {
        return Err("Expected confirm event".into());
    };
    assert!(!title.starts_with("spotlight.system."));
    assert!(!message.contains("spotlight.system."));
    popup
        .session()
        .responses()
        .handle_launch_reply((false, false, "spotlight.system.restart".into()), 10.0);
    assert!(!popup.scene.model.failure.contains("spotlight.system."));
    popup.shutdown()
}

#[test]
fn preview_settings_preserve_ai_draft() -> Result<()> {
    let mut popup = test_popup(true)?;
    popup.session().sync_surface()?;
    popup.chat.ai.draft = "keep this draft".into();
    let mut preview = popup.settings.clone();
    preview.spotlight_ai_provider = "Gemini".into();
    preview.invisible_mode = true;
    popup.apply_settings_with_commit(&preview, true, false)?;
    assert_eq!(popup.chat.ai.draft, "keep this draft");
    popup.apply_settings_with_commit(&preview, true, true)?;
    assert!(popup.chat.ai.draft.is_empty());
    popup.shutdown()
}

#[test]
fn deleting_active_chat_clears_edit_box() -> Result<()> {
    let mut popup = test_popup(true)?;
    popup.chat.ai.id = "chat-active".into();
    popup.shell.host.set("unsent prompt", false);
    popup.scene.model.search.query = "unsent prompt".into();
    popup
        .session()
        .conversation()
        .chat_actions()
        .delete_chat("chat-other")?;
    assert_eq!(popup.shell.host.read().0, "unsent prompt");
    popup
        .session()
        .conversation()
        .chat_actions()
        .delete_chat("chat-active")?;
    assert!(popup.shell.host.read().0.is_empty());
    assert!(popup.scene.model.search.query.is_empty());
    popup.shutdown()
}
