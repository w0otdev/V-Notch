use super::{Effect, FOCUS_LOST, Translation};
use crate::Result;
use crate::translation_models::backend::{Answer, Backend, Input, Update};
use crate::translation_models::view::{Hit, View};
use std::ptr;
use std::time::{Duration, Instant};
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_core::settings::NotchSettings;
use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_RIGHT, VK_SPACE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MSG, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEWHEEL,
};

fn test_host(reduced: bool) -> Result<Translation> {
    let settings = NotchSettings {
        enable_live_translation: false,
        enable_local_only_mode: true,
        translation_source_language: "en".into(),
        translation_target_language: "vi".into(),
        ..Default::default()
    };
    let mut host = Translation::new(ptr::null_mut(), &settings, reduced)?;
    host.output.request_state.backend = Backend::new(
        std::env::temp_dir().join(format!("VNotch-Window-Test-{}", std::process::id())),
    )?;
    host.popup.frame.work = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    host.output.motion.opened = Instant::now() - std::time::Duration::from_secs(2);
    host.output.panel.expand_time = 1.0;
    host.output.panel.reveal_time = 1.0;
    host.output.panel.input = Input::text("🌿");
    host.popup.view = Some(View::new(96)?);
    host.renderer().paint(true)?;
    Ok(host)
}

#[test]
fn swap_button_swaps_languages_animates_and_settles_to_idle() -> Result<()> {
    let mut host = test_host(false)?;
    assert!(!{
        let pose = host.output.motion.pose(host.popup.reduced);
        host.renderer().needs_animation(pose, false)
    });
    let effect = host.session().activate(Hit::Swap)?;
    assert!(matches!(effect, Effect::SaveLanguages(ref a, ref b) if a == "vi" && b == "en"));
    assert!(host.output.panel.interaction.swapping() && host.output.panel.interaction.running());
    assert!({
        let pose = host.output.motion.pose(host.popup.reduced);
        host.renderer().needs_animation(pose, false)
    });
    host.output.request_state.backend.cancel();
    host.output.request_state.active = None;
    host.output.panel.activity.busy = false;
    host.output.panel.interaction.advance(0.30);
    assert!(!host.output.panel.interaction.swapping() && !host.output.panel.interaction.running());
    assert!(!{
        let pose = host.output.motion.pose(host.popup.reduced);
        host.renderer().needs_animation(pose, false)
    });
    Ok(())
}

#[test]
fn translation_keys_keep_selection_in_utf8_and_follow_wrapped_output() -> Result<()> {
    let mut host = test_host(true)?;
    host.output.panel.output = "🌿 Việt\n".repeat(48);
    host.output.panel.focus = Some(Hit::Output);
    host.output.panel.selection = Some((0, 0));
    host.renderer().paint(true)?;
    host.renderer()
        .controls()
        .output_key(VK_RIGHT, (false, true))?;
    assert_eq!(host.output.panel.selection, Some((0, "🌿".len())));
    host.renderer()
        .controls()
        .output_key(VK_END, (false, true))?;
    assert_eq!(host.output.panel.selection, Some((0, "🌿 Việt".len())));
    host.renderer()
        .controls()
        .output_key(VK_DOWN, (false, false))?;
    let end = "🌿 Việt\n🌿 Việt".len();
    assert_eq!(host.output.panel.selection, Some((end, end)));
    host.renderer()
        .controls()
        .output_key(VK_END, (true, false))?;
    assert!(host.output.panel.scroll > 0.0);
    host.renderer()
        .controls()
        .output_key(VK_HOME, (true, true))?;
    assert_eq!(
        host.output.panel.selection,
        Some((host.output.panel.output.len(), 0))
    );
    assert_eq!(host.output.panel.scroll, 0.0);
    Ok(())
}

#[test]
fn translation_reverse_tab_starts_at_last_enabled_control() -> Result<()> {
    let mut host = test_host(true)?;
    let order = host.popup.view.as_ref().unwrap().layout.focusable();
    host.output.panel.focus = None;
    host.popup
        .track
        .tab_focus(host.popup.view.as_ref(), &mut host.output.panel, true);
    assert_eq!(host.output.panel.focus, order.last().copied());
    host.popup
        .track
        .tab_focus(host.popup.view.as_ref(), &mut host.output.panel, false);
    assert_eq!(host.output.panel.focus, order.first().copied());
    Ok(())
}

#[test]
fn output_caret_timer_runs_only_while_focused_with_collapsed_caret() -> Result<()> {
    let mut host = test_host(false)?;
    assert!(!host.renderer().controls().caret_active() && !host.popup.timers.caret_timer);
    host.output.panel.focus = Some(Hit::Output);
    host.output.panel.selection = Some((0, 0));
    host.renderer().controls().sync_caret_timer()?;
    assert!(
        host.renderer().controls().caret_active()
            && host.popup.timers.caret_timer
            && host.output.panel.interaction.caret_visible
    );
    host.renderer().tick_caret()?;
    assert!(!host.output.panel.interaction.caret_visible);
    host.output.panel.selection = Some((0, 2));
    host.renderer().controls().sync_caret_timer()?;
    assert!(!host.popup.timers.caret_timer && !host.output.panel.interaction.caret_visible);
    host.output.panel.selection = Some((0, 0));
    host.renderer().controls().sync_caret_timer()?;
    let lost = MSG {
        hwnd: host.popup.hwnd,
        message: FOCUS_LOST,
        ..Default::default()
    };
    assert!(host.event(&lost)?.is_some());
    assert!(host.output.panel.focus.is_none() && !host.popup.timers.caret_timer);
    Ok(())
}

#[test]
fn language_dropdown_touchpad_sub_detents_accumulate_without_rocket_scroll() -> Result<()> {
    let mut host = test_host(true)?;
    host.output.panel.menu = Some((Hit::Target, 0));
    host.output.panel.menu_scroll = 0;
    let hwnd = host.popup.hwnd;
    let make_wheel = move |delta: i16| MSG {
        hwnd,
        message: WM_MOUSEWHEEL,
        wParam: usize::from(delta.cast_unsigned()) << 16,
        ..Default::default()
    };
    for _ in 0..11 {
        assert!(!host.input().wheel(&make_wheel(-10), 160.0));
        assert_eq!(host.output.panel.menu_scroll, 0);
    }
    assert!(host.input().wheel(&make_wheel(-10), 160.0));
    assert_eq!(host.output.panel.menu_scroll, 1);
    assert_eq!(host.popup.track.wheel_remainder, 0);
    for _ in 0..11 {
        assert!(!host.input().wheel(&make_wheel(10), 160.0));
        assert_eq!(host.output.panel.menu_scroll, 1);
    }
    assert!(host.input().wheel(&make_wheel(10), 160.0));
    assert_eq!(host.output.panel.menu_scroll, 0);
    assert_eq!(host.popup.track.wheel_remainder, 0);
    Ok(())
}
#[test]
fn hidden_layered_window_routes_languages_cancel_and_outside_click() -> Result<()> {
    let settings = NotchSettings {
        enable_live_translation: false,
        enable_local_only_mode: true,
        translation_source_language: "en".into(),
        translation_target_language: "vi".into(),
        ..Default::default()
    };
    let mut host = Translation::new(ptr::null_mut(), &settings, true)?;
    host.output.request_state.backend =
        Backend::new(std::env::temp_dir().join(format!("VNotch-Window-{}", std::process::id())))?;
    assert!(host.selection.watch.is_none());
    host.popup.frame.work = RECT {
        left: -1920,
        top: 0,
        right: 0,
        bottom: 1080,
    };
    host.popup.frame.anchor = [-5., 1052., 4., 15.];
    host.output.panel.input = Input::text("🌿");
    host.popup.view = Some(View::new(96)?);
    host.renderer().paint(true)?;
    assert!(host.popup.frame.position.x <= -536 && host.popup.frame.position.y < 1052);
    host.session().activate(Hit::Source)?;
    let choice = host
        .renderer()
        .languages()
        .menu_items(Hit::Source)
        .iter()
        .position(|(code, _)| code == "vi")
        .ok_or("vi missing")?;
    assert!(
        matches!(host.session().activate(Hit::Choice(choice))?,Effect::SaveLanguages(a,b) if a=="vi" && b=="vi")
    );
    let unchanged = host.output.data.clone();
    host.apply_settings(&unchanged, true)?;
    let (id, result) = host
        .output
        .request_state
        .backend
        .events
        .recv_timeout(std::time::Duration::from_secs(2))?;
    assert_eq!(host.output.request_state.active, Some(id));
    assert!(matches!(result, Update::Done(answer) if answer.text == "🌿"));
    host.session().activate(Hit::Cancel)?;
    assert!(host.output.request_state.active.is_none());
    host.session().tick()?;
    assert!(host.output.panel.answer.is_none());
    host.output.request_state.active = Some(u64::MAX);
    host.output.request_state.started = Instant::now() - std::time::Duration::from_secs(601);
    host.output
        .panel
        .status(&host.output.locale, "translation.working");
    host.session().tick()?;
    assert!(host.output.request_state.active.is_none());
    assert_eq!(
        host.output.panel.status,
        host.output.locale.get("translation.timedOut")
    );
    let en_timed_out = host.output.panel.status.clone();
    let mut switched = host.output.data.clone();
    switched.language = "vi".into();
    host.apply_settings(&switched, true)?;
    assert_eq!(
        host.output.panel.status,
        host.output.locale.get("translation.timedOut")
    );
    assert_ne!(host.output.panel.status, en_timed_out);
    let mut answer = Answer::new("🌿".into(), "en", "vi");
    answer.fallback = true;
    host.output.finish(answer, Instant::now());
    let vi_fallback = host.output.panel.status.clone();
    assert_eq!(
        vi_fallback,
        host.output.locale.get("translation.cpuFallback")
    );
    switched.language = "en".into();
    host.apply_settings(&switched, true)?;
    assert_eq!(
        host.output.panel.status,
        host.output.locale.get("translation.cpuFallback")
    );
    assert_ne!(host.output.panel.status, vi_fallback);
    host.outside_click(
        host.popup.frame.position.x + 27,
        host.popup.frame.position.y + 27,
    )?;
    assert!(host.popup.view.is_some());
    host.outside_click(
        host.popup.frame.position.x + 25,
        host.popup.frame.position.y + 27,
    )?;
    assert!(host.popup.frame.surface.is_none() && host.popup.view.is_none());
    Ok(())
}

#[test]
fn truncated_translation_summarizes_full_original_in_target_language() -> Result<()> {
    let mut host = test_host(true)?;
    host.output.panel.input = Input::text("Full original passage for summarization.");
    let mut partial = Answer::new("Short prefix".into(), "en", "vi");
    partial.truncated = true;
    host.output.finish(partial, Instant::now());
    let summary_input = host
        .output
        .request_state
        .summary_input(&host.output.panel, &host.output.data);
    assert_eq!(
        summary_input.text,
        "Full original passage for summarization."
    );
    assert_eq!(summary_input.target, "vi");
    assert!(!summary_input.truncated);
    let mut full = Answer::new("Full translation".into(), "en", "vi");
    full.preserved.dates = false;
    host.output.request_state.summary = None;
    host.output.finish(full, Instant::now());
    let second = host
        .output
        .request_state
        .summary_input(&host.output.panel, &host.output.data);
    assert_eq!(second.text, "Full translation");
    assert!(!second.preserved.dates);
    assert!(
        host.output
            .panel
            .status
            .contains(&host.output.locale.get("translation.checkDates"))
    );
    Ok(())
}

#[test]
fn space_never_triggers_summary_and_format_toggle_reformats_live() -> Result<()> {
    let mut host = test_host(true)?;
    host.output.panel.focus = Some(Hit::Output);
    let action = host.input().key(VK_SPACE)?;
    host.session().apply_input(action)?;
    assert!(host.output.request_state.active.is_none());
    let answer = Answer::new("**Hello**".into(), "en", "vi");
    host.output.finish(answer, Instant::now());
    assert_eq!(host.output.panel.output, "Hello");
    let mut raw = host.output.data.clone();
    raw.format_translation_text = false;
    host.apply_settings(&raw, true)?;
    assert_eq!(host.output.panel.output, "**Hello**");
    host.output.data.enable_live_translation = true;
    host.output.data.translation_model_idle_minutes = 5;
    host.output.request_state.idle.used = true;
    host.output.request_state.idle.armed = true;
    host.renderer().tick_idle();
    assert!(host.output.request_state.idle.armed);
    let deadline = Instant::now() + std::time::Duration::from_secs(2);
    while host.output.request_state.idle.armed {
        assert!(Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
        host.renderer().tick_idle();
    }
    assert!(!host.output.request_state.idle.used);
    Ok(())
}

#[test]
fn empty_selection_preserves_manual_popup_but_dismisses_auto_popup() -> Result<()> {
    let mut host = test_host(true)?;
    host.selection.manual = true;
    host.selection.foreground = 42;
    host.session().handle_empty_selection(42, false)?;
    assert!(host.popup.view.is_some() && host.output.motion.exit.is_none());
    host.session().handle_empty_selection(99, false)?;
    assert!(host.popup.view.is_none());
    Ok(())
}

#[test]
fn dropdown_close_fade_retains_last_menu_and_prefix_search_buffers_chars() -> Result<()> {
    let mut host = test_host(false)?;
    host.renderer().languages().open_menu(Hit::Target);
    host.output
        .motion
        .update_interaction(&mut host.output.panel, host.popup.reduced);
    host.output.panel.interaction.advance(0.20);
    let (_, idx) = host.output.panel.menu.unwrap();
    host.input().menu_key(u16::from(b'V'), Hit::Target, idx);
    let (_, after_v) = host.output.panel.menu.unwrap();
    host.input().menu_key(u16::from(b'I'), Hit::Target, after_v);
    let (_, after_vi) = host.output.panel.menu.unwrap();
    assert_eq!(
        host.renderer().languages().menu_items(Hit::Target)[after_vi].0,
        "vi"
    );
    let action = host.input().key(VK_ESCAPE)?;
    host.session().apply_input(action)?;
    assert!(host.output.panel.menu.is_none());
    assert!(host.output.panel.last_menu.is_some());
    host.output
        .motion
        .update_interaction(&mut host.output.panel, host.popup.reduced);
    assert!(host.output.panel.interaction.menu(Hit::Target) > 0.0);
    host.output.panel.interaction.advance(0.25);
    host.output
        .motion
        .update_interaction(&mut host.output.panel, host.popup.reduced);
    assert!(host.output.panel.last_menu.is_none());
    Ok(())
}

#[test]
fn interactive_status_change_arms_height_morph_and_skips_unchanged_targets() -> Result<()> {
    let mut host = test_host(false)?;
    host.output.panel.answer = Some(Answer::new("Xin chào".into(), "en", "vi"));
    host.output.panel.output = "Xin chào".into();
    host.renderer().paint(true)?;
    host.output.panel.height_from = None;
    host.session().activate(Hit::Copy)?;
    host.renderer().paint(true)?;
    assert!(host.output.panel.height_from.is_some());
    let armed_at = host.output.motion.resize;
    host.renderer().paint(true)?;
    assert_eq!(host.output.motion.resize, armed_at);
    Ok(())
}

#[test]
fn scrollbar_drag_clamps_on_resize_and_wheel_falls_back_when_original_fits() -> Result<()> {
    let mut host = test_host(true)?;
    host.output.panel.input = Input::text("Short original");
    host.output.panel.output = "Translated line 🌿\n".repeat(80);
    host.renderer().paint(true)?;
    let (track, thumb, limit) = host
        .popup
        .view
        .as_ref()
        .unwrap()
        .layout
        .scrollbar(Hit::OutputScroll)
        .unwrap();
    assert!(limit > 50.0);
    let down = MSG {
        hwnd: host.popup.hwnd,
        message: WM_LBUTTONDOWN,
        pt: POINT {
            x: host.popup.frame.position.x + round_to_i32_ties_even(thumb[0].round()),
            y: host.popup.frame.position.y + round_to_i32_ties_even((thumb[1] + 2.0).round()),
        },
        ..Default::default()
    };
    host.input().pointer(&down)?;
    assert!(host.popup.track.scroll_grab.is_some());
    let drag_end = MSG {
        hwnd: host.popup.hwnd,
        message: WM_LBUTTONUP,
        pt: POINT {
            x: host.popup.frame.position.x + 10,
            y: host.popup.frame.position.y + round_to_i32_ties_even((track[1] + track[3]).round()),
        },
        ..Default::default()
    };
    host.input().pointer(&drag_end)?;
    assert!(host.popup.track.scroll_grab.is_none());
    assert!((host.output.panel.scroll - limit).abs() < 1.0);
    host.output.panel.output = "Translated line 🌿\n".repeat(48);
    host.renderer().paint(true)?;
    let smaller = host.popup.view.as_ref().unwrap().layout.overflow;
    assert!(smaller > 0.0 && smaller < limit && (host.output.panel.scroll - smaller).abs() < 1e-6);
    host.output.panel.original = true;
    host.renderer().paint(true)?;
    let before_wheel = host.output.panel.scroll;
    let wheel_up = MSG {
        hwnd: host.popup.hwnd,
        message: WM_MOUSEWHEEL,
        wParam: usize::from(120u16) << 16,
        pt: POINT {
            x: host.popup.frame.position.x + 60,
            y: host.popup.frame.position.y + 60,
        },
        ..Default::default()
    };
    host.input().pointer(&wheel_up)?;
    assert!(host.output.panel.scroll < before_wheel);
    Ok(())
}

#[test]
fn scrollbar_drag_capture_lost_and_hide_clear_drag_and_capture() -> Result<()> {
    let mut host = test_host(true)?;
    host.output.panel.output = "Translated line 🌿\n".repeat(48);
    host.renderer().paint(true)?;
    let make_down = |host: &Translation| -> MSG {
        let (_, thumb, _) = host
            .popup
            .view
            .as_ref()
            .unwrap()
            .layout
            .scrollbar(Hit::OutputScroll)
            .unwrap();
        let scale = f64::from(host.popup.frame.dpi) / 96.0;
        MSG {
            hwnd: host.popup.hwnd,
            message: WM_LBUTTONDOWN,
            pt: POINT {
                x: host.popup.frame.position.x + round_to_i32_ties_even((thumb[0] * scale).round()),
                y: host.popup.frame.position.y
                    + round_to_i32_ties_even(((thumb[1] + 2.0) * scale).round()),
            },
            ..Default::default()
        }
    };
    let down = make_down(&host);
    host.input().pointer(&down)?;
    assert!(host.popup.track.scroll_grab.is_some());
    host.popup.release_capture();
    host.renderer().controls().lost_capture()?;
    assert!(host.popup.track.scroll_grab.is_none() && host.output.panel.pressed.is_none());
    host.renderer().paint(true)?;
    let down = make_down(&host);
    host.input().pointer(&down)?;
    assert!(host.popup.track.scroll_grab.is_some());
    host.dismiss()?;
    assert!(host.popup.track.scroll_grab.is_none() && host.output.panel.pressed.is_none());
    // SAFETY: Read-only Win32 capture check on the UI thread.
    assert_ne!(unsafe { GetCapture() }, host.popup.hwnd);
    Ok(())
}

#[test]
fn selection_chip_opens_when_auto_off_and_expands_with_spring_morph() -> Result<()> {
    let mut host = test_host(false)?;
    host.output.data.auto_live_translation = false;
    host.session().show(
        Input::text("Hello"),
        [100., 100., 20., 18.],
        (7, false, false),
    )?;
    assert!(host.output.panel.is_compact());
    assert!(host.output.request_state.active.is_none());
    let chip_px = round_to_i32_ties_even((182. * f64::from(host.popup.frame.dpi) / 96.).round())
        .unsigned_abs();
    assert_eq!(host.popup.view.as_ref().unwrap().image.width(), chip_px);
    host.session().activate(Hit::Open)?;
    assert!(!host.output.panel.is_compact());
    assert!(host.output.request_state.active.is_some());
    assert!(host.output.motion.expand_morph.is_some());
    let start = host.output.motion.pose(host.popup.reduced);
    assert!(start.scale >= 0.32 && start.scale <= 0.85 && !start.is_resting());
    assert!(host.renderer().needs_animation(start, false));
    host.session().show(
        Input::text("Manual"),
        [100., 100., 20., 18.],
        (0, false, true),
    )?;
    assert!(!host.output.panel.is_compact() && host.output.motion.expand_morph.is_none());
    host.output.request_state.backend.cancel();
    Ok(())
}

#[test]
fn dismiss_clears_dropdown_and_hover_and_redraws_before_exit_glide() -> Result<()> {
    let mut host = test_host(false)?;
    host.renderer().languages().open_menu(Hit::Source);
    host.output.panel.hover = Some(Hit::Copy);
    host.output.panel.pressed = Some(Hit::Copy);
    host.renderer().paint(true)?;
    let with_menu_h = host.popup.view.as_ref().unwrap().image.height();
    host.dismiss()?;
    assert!(host.output.motion.exit.is_some());
    assert!(host.output.panel.menu.is_none() && host.output.panel.last_menu.is_none());
    assert!(host.output.panel.hover.is_none() && host.output.panel.pressed.is_none());
    assert!(host.popup.view.as_ref().unwrap().image.height() < with_menu_h);
    Ok(())
}

#[test]
fn runtime_progress_only_updates_the_current_translation() -> Result<()> {
    let mut host = test_host(true)?;
    let (tx, rx) = crossbeam_channel::bounded(4);
    host.output.request_state.backend.events = rx;
    host.output.request_state.active = Some(2);
    tx.send((2, Update::RuntimeProgress(42)))?;
    tx.send((1, Update::RuntimeProgress(91)))?;
    host.output.updates(Instant::now());
    assert!(host.output.update_timeout());
    assert!(host.output.panel.status.contains("42"));
    host.output.cancel_request();
    assert!(!host.output.panel.status.contains("LLamaSharp"));
    Ok(())
}

#[test]
fn request_resets_loading_phase_independently_of_popup_opened_time() -> Result<()> {
    let mut host = test_host(false)?;
    host.output.motion.opened = Instant::now() - Duration::from_secs(5);
    host.output
        .request(host.popup.hwnd, &mut host.popup.track, false)?;
    host.output.motion.update_times(
        &mut host.output.panel,
        (
            host.output.request_state.loading_started,
            host.popup.reduced,
        ),
        Instant::now(),
    );
    assert!(host.output.panel.loading_time >= 0.0 && host.output.panel.loading_time < 0.5);
    host.output.request_state.backend.cancel();
    Ok(())
}

#[test]
fn keyboard_dropdown_open_is_instant_while_pointer_open_springs() -> Result<()> {
    let mut host = test_host(false)?;
    host.output.panel.focus = Some(Hit::Source);
    let action = host.input().key(VK_DOWN)?;
    host.session().apply_input(action)?;
    let kbd = host
        .output
        .panel
        .interaction
        .menu_surface(Hit::Source, true);
    assert!((kbd.opacity - 1.0).abs() <= 1e-6 && (kbd.scale_x - 1.0).abs() <= 1e-6);
    let action = host.input().key(VK_ESCAPE)?;
    host.session().apply_input(action)?;
    host.output.panel.interaction.advance(0.25);
    host.output
        .motion
        .update_interaction(&mut host.output.panel, host.popup.reduced);
    host.renderer().languages().open_menu(Hit::Target);
    let ptr = host
        .output
        .panel
        .interaction
        .menu_surface(Hit::Target, true);
    assert!(ptr.opacity < 0.1 && (ptr.scale_x - 0.99).abs() <= 1e-6);
    Ok(())
}

#[test]
fn raw_summary_uses_target_language_and_detected_auto_source_swaps_cleanly() -> Result<()> {
    let mut host = test_host(true)?;
    host.output.data.translation_source_language = "auto".into();
    host.output.data.translation_target_language = "ja".into();
    host.output.panel.input = Input::text("Long article text without a prior translation.");
    host.output.panel.answer = None;
    host.output.request_state.summary = None;
    let summary_input = host
        .output
        .request_state
        .summary_input(&host.output.panel, &host.output.data);
    assert_eq!(summary_input.target, "ja");

    let answer = Answer::new("こんにちは".into(), "en", "ja");
    host.output.finish(answer, Instant::now());
    assert_eq!(
        host.output.panel.swapped_language_pair(&host.output.data),
        Some(("ja".into(), "en".into()))
    );
    Ok(())
}

#[test]
fn target_currency_index_zero_clears_output_and_non_currency_finish_clears_mode() -> Result<()> {
    let mut host = test_host(true)?;
    host.output.panel.input = Input::text("15 EUR");
    host.output.panel.input.currencies = Some(("EUR".into(), "USD".into()));
    host.output.panel.answer = Some(Answer::new("≈ 16.50 USD".into(), "en", "vi"));
    host.output.panel.output = "≈ 16.50 USD".into();
    host.renderer().languages().open_menu(Hit::Target);
    host.renderer().languages().choose(0)?;
    assert_eq!(
        host.output.panel.input.currencies,
        Some(("EUR".into(), String::new()))
    );
    assert!(host.output.request_state.active.is_none());
    assert!(host.output.panel.answer.is_none());
    assert!(host.output.panel.output.is_empty());
    assert_eq!(
        host.output.panel.status_key.as_deref(),
        Some("translation.currencyChoose")
    );

    host.output
        .finish(Answer::new("Translated".into(), "en", "vi"), Instant::now());
    assert!(host.output.panel.input.currencies.is_none());
    Ok(())
}

#[test]
fn unload_model_and_invisible_mode_apply_cleanly_on_translation_hwnd() -> Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
    };

    let mut settings = NotchSettings {
        enable_live_translation: false,
        invisible_mode: true,
        ..Default::default()
    };
    let mut host = Translation::new(ptr::null_mut(), &settings, true)?;
    let mut affinity = 0_u32;
    // SAFETY: The test owns the live window and provides a writable affinity value.
    if unsafe { GetWindowDisplayAffinity(host.popup.hwnd, &raw mut affinity) } != 0 {
        assert_eq!(affinity, WDA_EXCLUDEFROMCAPTURE);
    }
    settings.invisible_mode = false;
    host.apply_settings(&settings, true)?;
    // SAFETY: The test owns the live window and provides a writable affinity value.
    if unsafe { GetWindowDisplayAffinity(host.popup.hwnd, &raw mut affinity) } != 0 {
        assert_eq!(affinity, WDA_NONE);
    }
    host.apply_invisible(true);
    // SAFETY: The test owns the live window and provides a writable affinity value.
    if unsafe { GetWindowDisplayAffinity(host.popup.hwnd, &raw mut affinity) } != 0 {
        assert_eq!(affinity, WDA_EXCLUDEFROMCAPTURE);
    }

    host.output.request_state.active = Some(42);
    host.output.request_state.idle.used = true;
    host.output.request_state.idle.armed = true;
    host.unload_model();
    assert!(host.output.request_state.active.is_none());
    assert!(!host.output.request_state.idle.used && !host.output.request_state.idle.armed);
    Ok(())
}
