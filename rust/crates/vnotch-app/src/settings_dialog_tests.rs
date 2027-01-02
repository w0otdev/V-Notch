use super::super::keyboard_win32::with_ime_context;
use super::super::{NotchSettings, Result};
use super::actions::{background_press, settings_confirmation};
use super::devices::DeviceDiscovery;
use super::ime::{CFS_POINT, CompositionForm};
use super::pointer::ClickStreak;
use super::text::{text_menu_items, text_menu_label};
use super::{
    CANCEL, CARET, CursorKind, Dialog, Effect, FOCUS_GAINED, HIDE_PROFILE_STATUS, IME_END,
    IME_RESET, IME_START, SEARCH, STAR, create, fit_dpi, placement,
};
use crate::changelog::Hit as HistoryHit;
use crate::settings_editor::{Action, Choice, Editor, List, Section};
use crate::settings_view::SettingsView;
use crate::translation_models::{CustomList, Operation};
use std::ptr;
use vnotch_core::settings::normalize::{
    effective_clipboard_settings, effective_online_ai, effective_spotlight_settings,
    inspector_settings_changed,
};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F4, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN,
    VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, MSG, SendMessageW, WM_CHAR, WM_DEVICECHANGE, WM_DISPLAYCHANGE, WM_EXITSIZEMOVE,
    WM_IME_CHAR, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KILLFOCUS,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP, WM_TIMER,
};

#[test]
fn only_explicit_smart_crop_enable_requests_the_runtime() {
    use super::actions::enables_smart_crop;
    let mut data = NotchSettings {
        enable_smart_crop: false,
        ..NotchSettings::default()
    };
    let toggle = Action::Toggle(|s| &mut s.enable_smart_crop);
    assert!(enables_smart_crop(toggle, &mut data));
    assert!(!enables_smart_crop(Action::Reset, &mut data));
    assert!(!enables_smart_crop(
        Action::Toggle(|s| &mut s.enable_subject_blur),
        &mut data
    ));
    assert!(!data.enable_smart_crop);
    data.enable_smart_crop = true;
    assert!(!enables_smart_crop(toggle, &mut data));
}

#[test]
fn display_change_discards_stale_discovery_and_keeps_the_draft() -> Result<()> {
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.enable_local_only_mode = true;
    view.settings.monitor_device_id = "detached".into();
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Devices, None), true)?;
    dialog.editor.edit(Action::Dropdown(Choice::Monitor), 0.);
    assert!(dialog.editor.input.dropdown.is_some());
    let (tx, rx) = crossbeam_channel::bounded(1);
    dialog.work.devices.discovery = Some(DeviceDiscovery { rx, stale: false });
    dialog
        .messages()
        .device_panel()
        .devices_changed(WM_DISPLAYCHANGE)?;
    assert!(dialog.editor.input.dropdown.is_none());
    dialog.editor.edit(Action::Dropdown(Choice::Speaker), 0.);
    assert!(dialog.editor.input.dropdown.is_some());
    dialog
        .messages()
        .device_panel()
        .devices_changed(WM_DEVICECHANGE)?;
    assert!(dialog.editor.input.dropdown.is_none());
    let stale = crate::devices::Devices {
        displays: vec![crate::devices::Display::default()],
        ..Default::default()
    };
    assert!(tx.send(stale).is_ok());
    assert!(matches!(
        dialog.messages().device_panel().poll_devices()?,
        Effect::None
    ));
    assert!(dialog.editor.devices.displays.is_empty());
    assert_eq!(dialog.editor.data.monitor_device_id, "detached");
    drop(dialog);
    // SAFETY: Only the hidden test owner remains on this thread.
    unsafe { DestroyWindow(owner) };
    Ok(())
}

#[test]
fn batch_e1_policy_helpers_gate_preview_online_ai_spotlight_and_inspector() {
    let mut baseline = NotchSettings {
        enable_local_only_mode: true,
        allow_online_ai: false,
        enable_debug_mode: true,
        enable_dynamic_island_mode: false,
        spotlight_ai_provider: "OpenAI".into(),
        spotlight_open_ai_model: "gpt-4o".into(),
        save_ai_chat_history: false,
        ..NotchSettings::default()
    };
    let mut draft = baseline.clone_clean();
    draft.enable_local_only_mode = false;
    draft.allow_online_ai = true;
    assert!(!effective_online_ai(&draft, &baseline, false));
    assert!(effective_online_ai(&draft, &baseline, true));

    draft.enable_dynamic_island_mode = true;
    assert!(inspector_settings_changed(&baseline, &draft));

    draft.spotlight_ai_provider = "Claude".into();
    draft.spotlight_open_ai_model = "gpt-5".into();
    draft.save_ai_chat_history = true;
    let preview = effective_spotlight_settings(&draft, &baseline, false);
    assert_eq!(preview.spotlight_ai_provider, "OpenAI");
    assert_eq!(preview.spotlight_open_ai_model, "gpt-4o");
    assert!(!preview.save_ai_chat_history);
    let committed = effective_spotlight_settings(&draft, &baseline, true);
    assert_eq!(committed.spotlight_ai_provider, "Claude");
    assert_eq!(committed.spotlight_open_ai_model, "gpt-5");
    assert!(committed.save_ai_chat_history);

    baseline.save_ai_chat_history = true;
    draft.save_ai_chat_history = false;
    assert!(effective_spotlight_settings(&draft, &baseline, false).save_ai_chat_history);
    assert!(!effective_spotlight_settings(&draft, &baseline, true).save_ai_chat_history);
}

#[test]
fn custom_model_import_previews_removal_resets_saved_and_watch_clears_stale_status() -> Result<()> {
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.enable_local_only_mode = true;
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Translation, None), true)?;
    let manifest = vnotch_core::translation::custom_manifest::CustomManifest {
        name: "Custom GGUF".into(),
        size: 1024,
        hash: "b".repeat(64),
        prompt_kind: 0,
        model_path: None,
    };
    let mut list = CustomList::new();
    list.insert("custom-test".into(), manifest);
    let effect = dialog
        .model_panel()
        .finish_custom(Some(Operation::Import), None, list);
    assert!(matches!(effect, Effect::Preview));
    assert_eq!(dialog.editor.data.translation_model_id, "custom-test");
    assert!(!dialog.editor.select_custom_model("custom-test".into()));

    dialog.editor.model.status = Some("translation.downloadFailed");
    dialog.work.models.custom_job = None;
    dialog.work.models.custom_loaded = true;
    dialog.work.models.watched_model = "other-model".into();
    dialog.model_panel().watch_model();
    assert!(dialog.editor.model.status.is_none());
    assert!(!dialog.editor.model.installed);
    assert!(
        dialog
            .work
            .models
            .model
            .as_ref()
            .is_some_and(|job| job.operation == Operation::Check && job.id == "custom-test")
    );

    dialog.editor.committed(false);
    let reset = dialog.model_panel().finish_custom(
        Some(Operation::Remove),
        Some("custom-test".into()),
        CustomList::new(),
    );
    assert!(matches!(reset, Effect::CustomSelectionReset));
    assert_eq!(
        dialog.editor.baseline().translation_model_id,
        "qwen3-4b-instruct-2507-q4km-v1"
    );
    drop(dialog);
    // SAFETY: Only the hidden test owner remains on this thread.
    unsafe { DestroyWindow(owner) };
    Ok(())
}

#[test]
fn settings_confirmations_follow_the_localized_warning_and_consent_options() -> Result<()> {
    use crate::dialogs::{DialogView, Icon};
    let loc = vnotch_core::i18n::LocaleService::new(&[]);
    let mut data = NotchSettings::default();
    data.liquid_glass.use_ultimate_gpu = false;
    data.enable_spotify_canvas = false;
    let palette = crate::settings_view::dialog_palette(&data.accent_color);
    for &(language, _, _, _) in &crate::onboarding::LANGUAGES {
        loc.set_language(language);
        for (action, title, body) in [
            (
                Action::Reset,
                "settings.reset.title",
                "settings.reset.confirm",
            ),
            (
                Action::UltimateGpu,
                "settings.glass.ultimateGpu.title",
                "settings.glass.ultimateGpu.confirm",
            ),
            (
                Action::Canvas,
                "settings.enableSpotifyCanvas",
                "settings.enableSpotifyCanvas.hint",
            ),
        ] {
            let mut dialog = settings_confirmation(action, &data, &loc, true)
                .ok_or("Missing Settings confirmation")?;
            assert_eq!(dialog.options.title, loc.get(title));
            assert_eq!(dialog.message, loc.get(body));
            assert_ne!(dialog.message, body);
            assert_eq!(dialog.options.icon, Icon::Warning);
            assert_eq!(dialog.options.danger, matches!(action, Action::Reset));
            assert_eq!(dialog.options.confirm, loc.get("dialog.confirm"));
            assert_eq!(dialog.options.cancel, loc.get("dialog.cancel"));
            if matches!(action, Action::Canvas) {
                assert_eq!(dialog.options.badge, loc.get("settings.badge.experimental"));
                assert_eq!(
                    dialog.link(),
                    Some("https://www.spotify.com/us/legal/user-guidelines/")
                );
            }
            for dpi in [96, 120, 144] {
                DialogView::new(dpi, &dialog, palette)?.draw(&dialog)?;
            }
            dialog.key(27, false);
            assert_eq!(dialog.advance(0.0), Some(false));
        }
    }
    data.liquid_glass.use_ultimate_gpu = true;
    data.enable_spotify_canvas = true;
    data.allow_online_canvas = true;
    for action in [Action::Canvas, Action::UltimateGpu, Action::Search] {
        assert!(settings_confirmation(action, &data, &loc, false).is_none());
    }
    Ok(())
}

#[test]
fn hidden_settings_tab_scrolls_to_advanced_fields_and_closes_popup() -> Result<()> {
    let root = std::env::temp_dir().join(format!("VNotch-Tab-{}", std::process::id()));
    let (store, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.has_seen_cpp26_notice = true;
    view.settings.enable_local_only_mode = true;
    view.settings.enable_you_tube_api = true;
    view.settings.enable_spotify_lyrics = true;
    view.settings.language = "en".into();
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Advanced, None), true)?;
    dialog.animate_navigation(3000.0)?;
    let tab = MSG {
        hwnd: dialog.hwnd,
        message: WM_KEYDOWN,
        wParam: usize::from(VK_TAB),
        ..Default::default()
    };
    for _ in 0..100 {
        dialog.messages().event(&tab, &store, &view)?;
        dialog.paint(false)?;
        if dialog.editor.input.entry == Some(crate::settings_editor::Entry::Youtube) {
            break;
        }
    }
    assert!(dialog.editor.scroll > 0.0);
    assert!(matches!(
        dialog.editor.input.entry,
        Some(crate::settings_editor::Entry::Youtube)
    ));
    dialog.editor.edit(Action::Page(Section::System), 0.0);
    dialog.editor.edit(Action::Dropdown(Choice::Gpu), 0.0);
    dialog.paint(false)?;
    assert!(dialog.editor.input.dropdown.is_some());
    dialog.messages().event(&tab, &store, &view)?;
    assert!(dialog.editor.input.dropdown.is_none());
    assert!(dialog.editor.input.keyboard_focus.is_some());
    drop(dialog);
    // SAFETY: Both hidden windows were created by this test on the current thread.
    unsafe { DestroyWindow(owner) };
    Ok(())
}

#[test]
fn hidden_lyrics_double_click_and_alt_arrows_keep_the_moved_row_focused() -> Result<()> {
    use crate::settings_editor::order;
    use windows_sys::Win32::UI::WindowsAndMessaging::{WM_LBUTTONDBLCLK, WM_SYSKEYDOWN};
    let root = std::env::temp_dir().join(format!("VNotch-Lyrics-{}", std::process::id()));
    let (store, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.enable_spotify_lyrics = true;
    view.settings.enable_local_only_mode = true;
    view.settings.has_seen_cpp26_notice = true;
    view.settings.language = "en".into();
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Advanced, None), true)?;
    dialog.animate_navigation(3000.0)?;
    let initial = order(&dialog.editor.data, List::Lyrics);
    let [x, y, w, h] = dialog
        .ui
        .surface
        .renderer
        .lyrics_row(0)
        .ok_or("Missing lyrics row")?;
    let pixel = |dip| vnotch_core::platform::round_to_i32_ties_even(dip * dialog.ui.surface.scale);
    let mut msg = MSG {
        hwnd: dialog.hwnd,
        message: WM_LBUTTONDBLCLK,
        lParam: isize::try_from((pixel(y + h / 2.0) << 16) | pixel(x + w / 2.0))?,
        ..Default::default()
    };
    assert!(matches!(
        dialog.messages().event(&msg, &store, &view)?,
        Effect::Preview
    ));
    assert_eq!(order(&dialog.editor.data, List::Lyrics)[1], initial[0]);
    msg.message = WM_SYSKEYDOWN;
    msg.lParam = 1 << 29;
    for (key, index) in [(VK_UP, 0), (VK_UP, 0), (VK_DOWN, 1)] {
        dialog.paint(false)?;
        msg.wParam = usize::from(key);
        dialog.messages().event(&msg, &store, &view)?;
        dialog.paint(false)?;
        assert_eq!(order(&dialog.editor.data, List::Lyrics)[index], initial[0]);
        assert_eq!(
            dialog.editor.input.keyboard_focus,
            dialog.ui.surface.renderer.lyrics_row(index)
        );
        for delta in [0.060, 0.070, 0.350] {
            dialog.editor.advance_rows(delta);
            dialog.paint(false)?;
            assert_eq!(
                dialog.editor.input.keyboard_focus,
                dialog.ui.surface.renderer.lyrics_row(index)
            );
        }
    }
    let reordered = order(&dialog.editor.data, List::Lyrics);
    msg.message = WM_KEYDOWN;
    msg.lParam = 0;
    for (key, target) in [
        (VK_HOME, 0),
        (VK_DOWN, 1),
        (VK_UP, 0),
        (VK_END, initial.len() - 1),
    ] {
        msg.wParam = usize::from(key);
        dialog.messages().event(&msg, &store, &view)?;
        dialog.paint(false)?;
        assert_eq!(dialog.editor.provider, target);
        assert_eq!(
            dialog.editor.input.keyboard_focus,
            dialog.ui.surface.renderer.lyrics_row(target)
        );
        assert_eq!(order(&dialog.editor.data, List::Lyrics), reordered);
    }
    assert_eq!(order(&dialog.editor.cancel(), List::Lyrics), initial);
    drop(dialog);
    // SAFETY: The hidden owner was created on this thread and has no remaining children.
    unsafe { DestroyWindow(owner) };
    Ok(())
}

#[test]
fn failed_save_keeps_the_draft_and_retries_before_restart() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::time::{Duration, Instant};

    let root = std::env::temp_dir().join(format!("VNotch-SaveRetry-{}", std::process::id()));
    let path = root.join("settings.json");
    let (store, data) = crate::settings::Preferences::open_at(&path)?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.load_settings(&data);
    view.settings.has_seen_cpp26_notice = true;
    view.settings.enable_local_only_mode = true;
    view.settings.gpu_preference = 0;
    store
        .save(&view.settings)?
        .recv_timeout(Duration::from_secs(5))??;
    let saved = std::fs::read(&path)?;
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::System, None), true)?;
    dialog.editor.edit(Action::Select(Choice::Gpu, 1), 0.0);
    let poll = |dialog: &mut Dialog| -> Result<Effect> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let effect = dialog.profile().poll();
            if !matches!(effect, Effect::None) {
                return Ok(effect);
            }
            if Instant::now() >= deadline {
                return Err("Settings worker did not answer".into());
            }
            std::thread::yield_now();
        }
    };
    let locked = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)?;
    dialog.editor.save(&store, Action::RestartNow)?;
    assert!(matches!(poll(&mut dialog)?, Effect::Paint));
    assert!(dialog.editor.input.pending.is_none());
    assert_eq!(dialog.editor.data.gpu_preference, 1);
    assert!(dialog.editor.notices.restart_visible);
    drop(locked);
    assert_eq!(std::fs::read(&path)?, saved);
    dialog.editor.save(&store, Action::RestartNow)?;
    assert!(matches!(
        poll(&mut dialog)?,
        Effect::Saved {
            close: false,
            restart: true
        }
    ));
    drop(dialog);
    drop(store);
    // SAFETY: The hidden dialog is gone and this owner belongs to the test thread.
    unsafe { DestroyWindow(owner) };
    let (_, persisted) = crate::settings::Preferences::open_at(&path)?;
    assert_eq!(persisted.gpu_preference, 1);
    Ok(())
}

#[test]
fn keyboard_language_preview_is_immediate_and_a_popup_dismisses_on_focus_loss() -> Result<()> {
    let root = std::env::temp_dir().join(format!("VNotch-ComboKeys-{}", std::process::id()));
    let (store, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.settings.language = "en".into();
    view.settings.enable_interaction_sounds = false;
    view.settings.has_seen_cpp26_notice = true;
    view.settings.enable_local_only_mode = true;
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::System, None), true)?;
    dialog.animate_navigation(3000.0)?;
    dialog.ui.surface.renderer.reduced_motion = false;
    dialog.editor.input.keyboard_focus = dialog
        .ui
        .surface
        .renderer
        .focus_matching(&mut dialog.editor, |action| {
            matches!(action, Action::Dropdown(Choice::Language))
        })?;
    let hwnd = dialog.hwnd;
    let key = |code: u16| MSG {
        hwnd,
        message: WM_KEYDOWN,
        wParam: usize::from(code),
        ..Default::default()
    };
    let locale = &dialog.ui.surface.renderer.locale;
    let languages = locale.available_languages();
    let vi = languages
        .iter()
        .position(|l| l.code == "vi")
        .ok_or("Missing Vietnamese")?;
    let en = languages
        .iter()
        .position(|l| l.code == "en")
        .ok_or("Missing English")?;
    for unit in languages[vi].name.encode_utf16() {
        let msg = MSG {
            hwnd,
            message: WM_CHAR,
            wParam: usize::from(unit),
            ..Default::default()
        };
        dialog.messages().event(&msg, &store, &view)?;
    }
    assert_eq!(dialog.editor.data.language, "vi");
    assert!(dialog.editor.input.dropdown.is_none());
    dialog
        .editor
        .edit(Action::Select(Choice::Language, en), 0.0);
    dialog.messages().event(&key(VK_F4), &store, &view)?;
    dialog.paint(false)?;
    assert!(dialog.editor.input.dropdown.is_some());
    dialog.messages().event(&key(VK_END), &store, &view)?;
    dialog.ui.pointer.popup_drag = Some((0.0, 0.0, 1.0));
    dialog.messages().event(&key(VK_ESCAPE), &store, &view)?;
    dialog.paint(false)?;
    assert!(dialog.ui.pointer.popup_drag.is_none());
    assert!(dialog.editor.input.dropdown.is_none());
    assert_eq!(dialog.editor.data.language, "en");
    dialog.messages().event(&key(VK_F4), &store, &view)?;
    dialog.paint(false)?;
    dialog.messages().event(
        &MSG {
            hwnd,
            message: IME_RESET,
            ..Default::default()
        },
        &store,
        &view,
    )?;
    assert!(dialog.editor.input.dropdown.is_none());
    assert!(!dialog.ui.timers.window_focused);
    assert!(!dialog.ui.surface.renderer.caret_visible);
    dialog.paint(false)?;
    dialog.messages().event(&key(VK_F4), &store, &view)?;
    dialog.paint(false)?;
    let languages = dialog.ui.surface.renderer.locale.available_languages();
    let ar = languages
        .iter()
        .position(|l| l.code == "ar")
        .ok_or("Missing Arabic")?;
    let label = Choice::Language
        .options(&dialog.editor, &dialog.ui.surface.renderer.locale)
        .0[ar]
        .clone();
    for unit in label.encode_utf16() {
        let msg = MSG {
            hwnd,
            message: WM_CHAR,
            wParam: usize::from(unit),
            ..Default::default()
        };
        dialog.messages().event(&msg, &store, &view)?;
    }
    assert_eq!(dialog.editor.input.dropdown.unwrap().current, ar);
    assert_eq!(dialog.editor.data.language, "en");
    dialog.probe = false;
    let effect = dialog.messages().event(&key(VK_RETURN), &store, &view)?;
    dialog.probe = true;
    assert!(matches!(effect, Effect::Preview));
    assert_eq!(dialog.editor.data.language, "ar");
    assert_eq!(dialog.ui.surface.renderer.locale.current_language(), "en");
    dialog.editor.save(&store, Action::Save(false))?;
    let pending = dialog.editor.input.pending.take().unwrap();
    pending
        .result
        .recv_timeout(std::time::Duration::from_secs(5))??;
    drop(dialog);
    drop(store);
    // SAFETY: This thread owns the hidden test window.
    unsafe { DestroyWindow(owner) };
    let (store, saved) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    assert_eq!(saved.language, "ar");
    drop(store);
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn language_choice_mirrors_the_save_hit_and_commits_the_new_locale() -> Result<()> {
    let root = std::env::temp_dir().join(format!("VNotch-Language-{}", std::process::id()));
    let path = root.join("settings.json");
    let (store, _) = crate::settings::Preferences::open_at(&path)?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.settings.language = "vi".into();
    view.settings.has_seen_cpp26_notice = true;
    view.settings.enable_local_only_mode = true;
    view.settings.enable_interaction_sounds = false;
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Appearance, None), true)?;
    dialog.editor.notices.discord_visible = true;
    dialog.animate_navigation(3000.0)?;
    dialog.animate_navigation(4000.0)?;
    let hwnd = dialog.hwnd;
    let scale = dialog.ui.surface.scale;
    let pixel = |dip| vnotch_core::platform::round_to_i32_ties_even(dip * scale);
    let click = |dialog: &mut Dialog, x, y| -> Result<()> {
        let l_param = isize::try_from((pixel(y) << 16) | pixel(x))?;
        for message in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
            let msg = MSG {
                hwnd,
                message,
                lParam: l_param,
                ..Default::default()
            };
            if matches!(
                dialog.messages().event(&msg, &store, &view)?,
                Effect::Paint | Effect::Preview
            ) {
                dialog.paint(false)?;
            }
        }
        Ok(())
    };
    click(&mut dialog, 80.0, 254.0)?;
    assert_eq!(dialog.editor.section, Section::System);
    dialog.animate_navigation(5500.0)?;
    click(&mut dialog, 440.0, 212.0)?;
    assert!(dialog.editor.input.dropdown.is_some());
    let languages = dialog.ui.surface.renderer.locale.available_languages();
    let arabic = languages
        .iter()
        .position(|lang| lang.code == "ar")
        .ok_or("Missing Arabic")?;
    for key in std::iter::once(VK_HOME)
        .chain(std::iter::repeat_n(VK_DOWN, arabic))
        .chain([VK_RETURN])
    {
        let msg = MSG {
            hwnd,
            message: WM_KEYDOWN,
            wParam: usize::from(key),
            ..Default::default()
        };
        if matches!(
            dialog.messages().event(&msg, &store, &view)?,
            Effect::Preview
        ) {
            dialog.paint(false)?;
        }
    }
    assert!(dialog.ui.surface.renderer.rtl);
    assert_eq!(dialog.editor.data.language, "ar");
    click(&mut dialog, 87.0, 657.0)?;
    let pending = dialog
        .editor
        .input
        .pending
        .take()
        .ok_or("Save missed its RTL target")?;
    assert!(pending.close);
    pending
        .result
        .recv_timeout(std::time::Duration::from_secs(5))??;
    drop(dialog);
    drop(store);
    // SAFETY: The current thread owns the hidden test window and its child is gone.
    unsafe { DestroyWindow(owner) };
    let (store, saved) = crate::settings::Preferences::open_at(&path)?;
    assert_eq!(saved.language, "ar");
    drop(store);
    std::fs::remove_file(path)?;
    std::fs::remove_dir(root)?;
    Ok(())
}

#[test]
fn hidden_restart_waits_for_the_settings_worker_and_commits_before_relaunch() -> Result<()> {
    let root = std::env::temp_dir().join(format!("VNotch-Restart-{}", std::process::id()));
    let path = root.join("settings.json");
    let (store, _) = crate::settings::Preferences::open_at(&path)?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.has_seen_cpp26_notice = true;
    view.settings.enable_local_only_mode = true;
    view.settings.gpu_preference = 0;
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::System, None), true)?;
    dialog.animate_navigation(3000.0)?;
    dialog.editor.edit(Action::Select(Choice::Gpu, 1), 0.0);
    dialog.paint(false)?;
    dialog.animate_navigation(3500.0)?;
    let hwnd = dialog.hwnd;
    let key = |key: u16| MSG {
        hwnd,
        message: WM_KEYDOWN,
        wParam: usize::from(key),
        ..Default::default()
    };
    for _ in 0..100 {
        dialog.messages().event(&key(VK_TAB), &store, &view)?;
        if matches!(
            dialog.editor.input.keyboard_focus.and_then(|r| dialog
                .ui
                .surface
                .renderer
                .focus_hit(r)),
            Some(Action::RestartNow)
        ) {
            break;
        }
    }
    assert!(matches!(
        dialog.messages().event(&key(VK_RETURN), &store, &view)?,
        Effect::None
    ));
    assert!(
        dialog
            .editor
            .input
            .pending
            .as_ref()
            .is_some_and(crate::settings_editor::Pending::restarts)
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match dialog.profile().poll() {
            Effect::None if std::time::Instant::now() < deadline => std::thread::yield_now(),
            Effect::Saved {
                close: false,
                restart: true,
            } => break,
            _ => return Err("Expected successful apply before relaunch".into()),
        }
    }
    assert_eq!(dialog.editor.cancel().gpu_preference, 1);
    drop(dialog);
    drop(store);
    // SAFETY: The hidden owner was created here and its last owned dialog has closed.
    unsafe { DestroyWindow(owner) };
    let (_, persisted) = crate::settings::Preferences::open_at(&path)?;
    assert_eq!(persisted.gpu_preference, 1);
    Ok(())
}

#[test]
fn hidden_city_edit_routes_navigation_drag_and_committed_ime_text() -> Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PM_REMOVE, PeekMessageW};
    let root = std::env::temp_dir().join(format!("VNotch-City-{}", std::process::id()));
    let (store, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.has_seen_cpp26_notice = true;
    view.settings.enable_local_only_mode = true;
    view.settings.language = "en".into();
    view.settings.enable_weather = true;
    view.settings.manual_city = "🔎HàNội".into();
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::System, None), true)?;
    dialog.animate_navigation(3000.0)?;
    let hwnd = dialog.hwnd;
    let scale = dialog.ui.surface.scale;
    let pixel = |dip| vnotch_core::platform::round_to_i32_ties_even(dip * scale);
    let city = (100..608)
        .map(f64::from)
        .find(|&y| {
            matches!(
                dialog.ui.surface.renderer.hit((500.0, y)),
                Some((_, Action::Focus(crate::settings_editor::Entry::City)))
            )
        })
        .ok_or("missing manual city field")?
        + 22.0;
    let route = |dialog: &mut Dialog, message, key, x| -> Result<()> {
        let msg = MSG {
            hwnd,
            message,
            wParam: key,
            lParam: isize::try_from((pixel(city) << 16) | pixel(x))?,
            ..Default::default()
        };
        if matches!(
            dialog.messages().event(&msg, &store, &view)?,
            Effect::Paint | Effect::Preview
        ) {
            dialog.paint(false)?;
        }
        Ok(())
    };
    route(&mut dialog, WM_LBUTTONDOWN, 0, 500.0)?;
    route(&mut dialog, WM_LBUTTONUP, 0, 500.0)?;
    assert!(matches!(
        dialog
            .editor
            .input
            .keyboard_focus
            .and_then(|r| dialog.ui.surface.renderer.focus_hit(r)),
        Some(Action::Focus(crate::settings_editor::Entry::City))
    ));
    assert!(matches!(
        dialog.editor.input.entry,
        Some(crate::settings_editor::Entry::City)
    ));
    for key in [VK_HOME, VK_DELETE, VK_RIGHT, VK_RIGHT] {
        route(&mut dialog, WM_KEYDOWN, usize::from(key), 0.0)?;
    }
    route(&mut dialog, WM_CHAR, 32, 0.0)?;
    assert_eq!(dialog.editor.data.manual_city, "Hà Nội");
    route(&mut dialog, WM_LBUTTONDOWN, 0, 290.0)?;
    route(&mut dialog, WM_MOUSEMOVE, 0, 500.0)?;
    route(&mut dialog, WM_LBUTTONUP, 0, 500.0)?;
    for unit in "東京".encode_utf16() {
        let mut msg = MSG::default();
        // SAFETY: Only the test's same-thread Unicode window receives this committed code unit.
        unsafe {
            SendMessageW(hwnd, WM_IME_CHAR, usize::from(unit), 1);
            assert_ne!(
                PeekMessageW(&raw mut msg, hwnd, WM_CHAR, WM_CHAR, PM_REMOVE),
                0
            );
        }
        route(&mut dialog, msg.message, msg.wParam, 0.0)?;
    }
    assert_eq!(dialog.editor.data.manual_city, "東京");
    assert_eq!(dialog.editor.cancel().manual_city, "🔎HàNội");
    drop(dialog);
    // SAFETY: The hidden owner belongs to this thread and its dialog is gone.
    unsafe { DestroyWindow(owner) };
    Ok(())
}

#[test]
fn preview_clipboard_applies_capture_and_hotkey_while_holding_auto_delete_until_save() {
    let baseline = NotchSettings {
        clipboard_capture_text: false,
        clipboard_auto_delete_sensitive: false,
        clipboard_hotkey: "Ctrl+Shift+V".into(),
        ..NotchSettings::default()
    };
    let mut draft = baseline.clone_clean();
    draft.clipboard_capture_text = true;
    draft.clipboard_auto_delete_sensitive = true;
    draft.clipboard_retention_days = 1;
    draft.clipboard_encrypt_history_files = true;
    draft.clipboard_hotkey = "Ctrl+Alt+V".into();
    let preview = effective_clipboard_settings(&draft, &baseline, false);
    assert!(preview.clipboard_capture_text);
    assert_eq!(preview.clipboard_hotkey, "Ctrl+Alt+V");
    assert!(!preview.clipboard_auto_delete_sensitive);
    assert_eq!(preview.clipboard_retention_days, 30);
    assert!(!preview.clipboard_encrypt_history_files);
    let saved = effective_clipboard_settings(&draft, &baseline, true);
    assert!(saved.clipboard_auto_delete_sensitive);
    assert_eq!(saved.clipboard_retention_days, 1);
    assert!(saved.clipboard_encrypt_history_files);
}

#[test]
fn hidden_search_routes_utf16_navigation_delete_drag_and_escape() -> Result<()> {
    let root = std::env::temp_dir().join(format!("VNotch-Search-{}", std::process::id()));
    let (store, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.has_seen_cpp26_notice = true;
    view.settings.enable_local_only_mode = true;
    view.settings.language = "en".into();
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Appearance, None), true)?;
    dialog.animate_navigation(3000.0)?;
    let scale = dialog.ui.surface.scale;
    let pixel = |dip| vnotch_core::platform::round_to_i32_ties_even(dip * scale);
    let route = |dialog: &mut Dialog, message, key, x| -> Result<()> {
        let msg = MSG {
            hwnd: dialog.hwnd,
            message,
            wParam: key,
            lParam: isize::try_from((pixel(54.0) << 16) | pixel(x))?,
            ..Default::default()
        };
        if matches!(dialog.messages().event(&msg, &store, &view)?, Effect::Paint) {
            dialog.paint(false)?;
        }
        Ok(())
    };
    route(&mut dialog, WM_LBUTTONDOWN, 0, 70.0)?;
    route(&mut dialog, WM_LBUTTONUP, 0, 70.0)?;
    for unit in "🔎blu".encode_utf16() {
        route(&mut dialog, WM_CHAR, usize::from(unit), 0.0)?;
    }
    assert_eq!(dialog.editor.search_input(), "🔎blu");
    route(&mut dialog, WM_KEYDOWN, usize::from(VK_HOME), 0.0)?;
    route(&mut dialog, WM_KEYDOWN, usize::from(VK_DELETE), 0.0)?;
    route(&mut dialog, WM_KEYDOWN, usize::from(VK_END), 0.0)?;
    route(&mut dialog, WM_CHAR, usize::from(b'e'), 0.0)?;
    assert_eq!(dialog.editor.search_input(), "blue");
    route(&mut dialog, WM_LBUTTONDOWN, 0, 64.0)?;
    route(&mut dialog, WM_MOUSEMOVE, 0, 160.0)?;
    route(&mut dialog, WM_LBUTTONUP, 0, 160.0)?;
    assert_eq!(dialog.editor.selected_query(), "blue");
    route(&mut dialog, WM_CHAR, 27, 0.0)?;
    route(&mut dialog, WM_TIMER, SEARCH, 0.0)?;
    assert!(dialog.editor.search_input().is_empty() && dialog.editor.input.search);
    dialog.ui.surface.renderer.reduced_motion = true;
    for ch in "bluetooth".bytes() {
        route(&mut dialog, WM_CHAR, usize::from(ch), 0.0)?;
    }
    route(&mut dialog, WM_KEYDOWN, usize::from(VK_TAB), 0.0)?;
    assert!(dialog.editor.input.pending_query.is_none());
    assert_eq!(dialog.editor.input.query, "bluetooth");
    assert!(matches!(
        dialog
            .work
            .models
            .model_progress(&mut dialog.editor, 30, true),
        Effect::Paint
    ));
    assert_eq!(dialog.editor.model.downloaded_bytes, 0);
    assert!(matches!(
        dialog
            .work
            .models
            .model_progress(&mut dialog.editor, 30, false),
        Effect::Paint
    ));
    assert!(!dialog.editor.input.search);
    assert!(dialog.editor.input.keyboard_focus.is_some());
    drop(dialog);
    // SAFETY: This thread created the hidden owner and has dropped its dialog.
    unsafe { DestroyWindow(owner) };
    Ok(())
}

#[test]
fn hidden_settings_routes_click_release_escape_and_return() -> Result<()> {
    let root = std::env::temp_dir().join(format!("VNotch-History-{}", std::process::id()));
    let (store, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.has_seen_cpp26_notice = true;
    view.settings.enable_local_only_mode = true;
    view.settings.language = "en".into();
    let owner = create(ptr::null_mut(), POINT::default())?;
    let result = Dialog::new(owner, &view, (Section::Updates, None), true);
    let mut dialog = result?;
    dialog.animate_navigation(3000.0)?;
    let renderer = &dialog.ui.surface.renderer;
    let y = (100..610)
        .find(|&y| {
            matches!(
                renderer.hit((275.0, f64::from(y))),
                Some((_, Action::Changelog))
            )
        })
        .ok_or("Changelog not reachable in native Settings")?
        + 10;
    let pixel = |dip| vnotch_core::platform::round_to_i32_ties_even(dip * dialog.ui.surface.scale);
    let point = isize::try_from((pixel(f64::from(y)) << 16) | pixel(275.0))?;
    let mut route = |message, key, coords| -> Result<bool> {
        let msg = MSG {
            hwnd: dialog.hwnd,
            message,
            wParam: key,
            lParam: coords,
            ..Default::default()
        };
        let effect = dialog.messages().event(&msg, &store, &view)?;
        if matches!(effect, Effect::Paint) {
            dialog.paint(false)?;
        }
        assert!(!dialog.ui.surface.renderer.history_loading());
        Ok(dialog.ui.surface.renderer.history_open())
    };
    assert!(!route(WM_LBUTTONDOWN, 0, point)?);
    assert!(!route(WM_LBUTTONUP, 0, 0)?);
    assert!(!route(WM_LBUTTONDOWN, 0, point)?);
    assert!(route(WM_LBUTTONUP, 0, point)?);
    assert!(!route(WM_CHAR, 27, 0)?);
    assert!(route(WM_CHAR, 13, 0)?);
    assert!(!route(WM_CHAR, 32, 0)?);
    assert!(route(WM_CHAR, 13, 0)?);
    assert!(!route(WM_KEYDOWN, usize::from(VK_RETURN), 0)?);
    assert!(route(WM_CHAR, 13, 0)?);
    assert!(!route(WM_KEYDOWN, usize::from(VK_SPACE), 0)?);
    drop(dialog);
    // SAFETY: The hidden owner was created by this thread and never shown.
    unsafe { DestroyWindow(owner) };
    Ok(())
}

#[test]
fn ime_composition_gates_control_keys_and_clears_on_focus_loss() -> Result<()> {
    let root = std::env::temp_dir().join(format!("VNotch-Ime-{}", std::process::id()));
    let (store, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.has_seen_cpp26_notice = true;
    view.settings.enable_local_only_mode = true;
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Appearance, None), true)?;
    let hwnd = dialog.hwnd;
    let msg = |message, w_param| MSG {
        hwnd,
        message,
        wParam: w_param,
        ..Default::default()
    };
    assert!(matches!(
        dialog
            .messages()
            .event(&msg(WM_IME_STARTCOMPOSITION, 0), &store, &view)?,
        Effect::None
    ));
    assert!(dialog.ui.keyboard.composing);
    for key in [8, 13, 27, 127] {
        assert!(matches!(
            dialog.messages().event(&msg(WM_CHAR, key), &store, &view)?,
            Effect::None
        ));
    }
    dialog
        .messages()
        .event(&msg(WM_KILLFOCUS, 0), &store, &view)?;
    assert!(!dialog.ui.keyboard.composing);
    assert!(matches!(
        dialog.messages().event(&msg(WM_CHAR, 27), &store, &view)?,
        Effect::Close
    ));
    dialog
        .messages()
        .event(&msg(WM_IME_STARTCOMPOSITION, 0), &store, &view)?;
    dialog
        .messages()
        .event(&msg(WM_IME_ENDCOMPOSITION, 0), &store, &view)?;
    assert!(!dialog.ui.keyboard.composing);
    drop(dialog);
    // SAFETY: The hidden owner was created by this thread and never shown.
    unsafe { DestroyWindow(owner) };
    Ok(())
}

#[test]
fn ime_composition_clears_on_reset_page_switch_close_and_keeps_text_input() -> Result<()> {
    let root = std::env::temp_dir().join(format!("VNotch-Ime-Edge-{}", std::process::id()));
    let (store, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.has_seen_cpp26_notice = true;
    view.settings.enable_local_only_mode = true;
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Appearance, None), true)?;
    let hwnd = dialog.hwnd;
    let msg = |message, w_param| MSG {
        hwnd,
        message,
        wParam: w_param,
        ..Default::default()
    };
    dialog.editor.edit(Action::Search, 0.0);
    dialog
        .messages()
        .event(&msg(WM_IME_STARTCOMPOSITION, 0), &store, &view)?;
    dialog.ui.keyboard.high_surrogate = Some(0xD83D);
    assert!(matches!(
        dialog
            .messages()
            .event(&msg(WM_KEYDOWN, usize::from(VK_RETURN)), &store, &view)?,
        Effect::None
    ));
    dialog.messages().event(&msg(IME_RESET, 0), &store, &view)?;
    assert!(!dialog.ui.keyboard.composing && dialog.ui.keyboard.high_surrogate.is_none());
    dialog
        .messages()
        .event(&msg(WM_IME_STARTCOMPOSITION, 0), &store, &view)?;
    assert!(matches!(
        dialog
            .messages()
            .event(&msg(WM_CHAR, usize::from(b'a')), &store, &view)?,
        Effect::Paint
    ));
    assert_eq!(dialog.editor.search_input(), "a");
    dialog
        .session()
        .resume_settings(&store, Section::AiUsage, 0.0)?;
    assert!(!dialog.ui.keyboard.composing && dialog.ui.keyboard.high_surrogate.is_none());
    dialog
        .messages()
        .event(&msg(WM_IME_STARTCOMPOSITION, 0), &store, &view)?;
    dialog.ui.keyboard.high_surrogate = Some(0xD83D);
    assert!(matches!(
        dialog.messages().event(&msg(CANCEL, 0), &store, &view)?,
        Effect::Close
    ));
    assert!(!dialog.ui.keyboard.composing && dialog.ui.keyboard.high_surrogate.is_none());
    drop(dialog);
    drop(store);
    // SAFETY: The hidden owner was created by this thread and never shown.
    unsafe { DestroyWindow(owner) };
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn synchronous_ime_messages_post_start_and_end_to_dialog_queue() -> Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PM_REMOVE, PeekMessageW};
    let root = std::env::temp_dir().join(format!("VNotch-Ime-Sync-{}", std::process::id()));
    let (store, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.has_seen_cpp26_notice = true;
    view.settings.enable_local_only_mode = true;
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Appearance, None), true)?;
    let hwnd = dialog.hwnd;
    let mut msg = MSG::default();
    // SAFETY: Same-thread hidden test HWND receives synchronous IMM32 messages.
    unsafe {
        SendMessageW(hwnd, WM_IME_STARTCOMPOSITION, 0, 0);
        assert_ne!(
            PeekMessageW(&raw mut msg, hwnd, IME_START, IME_START, PM_REMOVE),
            0
        );
    }
    assert!(matches!(
        dialog.messages().event(&msg, &store, &view)?,
        Effect::None
    ));
    assert!(dialog.ui.keyboard.composing);
    dialog.ui.keyboard.high_surrogate = Some(0xD83D);
    // SAFETY: Same-thread hidden test HWND receives synchronous IMM32 end notification.
    unsafe {
        SendMessageW(hwnd, WM_IME_ENDCOMPOSITION, 0, 0);
        assert_ne!(
            PeekMessageW(&raw mut msg, hwnd, IME_END, IME_END, PM_REMOVE),
            0
        );
    }
    assert!(matches!(
        dialog.messages().event(&msg, &store, &view)?,
        Effect::None
    ));
    assert!(!dialog.ui.keyboard.composing && dialog.ui.keyboard.high_surrogate.is_none());
    drop(dialog);
    drop(store);
    // SAFETY: The hidden owner was created by this thread and never shown.
    unsafe { DestroyWindow(owner) };
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn recording_routes_registered_keys_and_ignores_text_repeats_and_focus_loss() -> Result<()> {
    use crate::tray_hotkey::Shortcut;
    use windows_sys::Win32::UI::WindowsAndMessaging::{WM_HOTKEY, WM_SYSKEYDOWN};
    let root = std::env::temp_dir().join(format!("VNotch-Record-{}", std::process::id()));
    let (store, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let view = super::super::MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Behavior, None), true)?;
    dialog.editor.edit(Action::Record(Shortcut::Collapse), 0.0);
    let mut msg = MSG {
        hwnd: dialog.hwnd,
        message: WM_CHAR,
        wParam: 22,
        ..Default::default()
    };
    assert!(matches!(
        dialog.messages().event(&msg, &store, &view)?,
        Effect::None
    ));
    msg.message = WM_SYSKEYDOWN;
    msg.wParam = usize::from(VK_UP);
    msg.lParam = 1 << 30;
    assert!(matches!(
        dialog.messages().event(&msg, &store, &view)?,
        Effect::None
    ));
    msg.message = WM_HOTKEY;
    msg.lParam = (0x49 << 16) | 7;
    assert!(matches!(
        dialog.messages().event(&msg, &store, &view)?,
        Effect::RecordHotkey(7, 0x49)
    ));
    msg.message = WM_KILLFOCUS;
    dialog.messages().event(&msg, &store, &view)?;
    assert!(dialog.editor.input.recording.is_none());
    assert!(dialog.editor.data.collapse_hotkey.is_empty());
    drop(dialog);
    drop(store);
    // SAFETY: This test thread owns the hidden parent window.
    unsafe { DestroyWindow(owner) };
    if root.exists() {
        std::fs::remove_dir_all(root)?;
    }
    Ok(())
}

#[test]
fn unfocusing_an_entry_still_allows_the_same_press_to_move_the_dialog() {
    use crate::settings_editor::Entry;
    let mut entry = Some(Entry::Youtube);
    assert!(background_press(&mut entry, 23.0).drag);
    assert!(entry.is_none());
    entry = Some(Entry::Youtube);
    let effect = background_press(&mut entry, 125.0);
    assert!(effect.drag && effect.repaint);
    assert!(entry.is_none());
    assert!(!background_press(&mut entry, 5.0).drag);
    entry = Some(Entry::City);
    assert!(background_press(&mut entry, 125.0).repaint);
    assert!(entry.is_none());
}

#[test]
fn settings_stay_in_the_owner_work_area_and_remain_clickable() -> Result<()> {
    for (width, height, dpi) in [
        (2560, 1390, 120),
        (1920, 1032, 144),
        (1366, 728, 120),
        (1024, 720, 192),
        (900, 1600, 144),
        (3840, 2080, 192),
    ] {
        let work = RECT {
            left: -width,
            top: -80,
            right: 0,
            bottom: height - 80,
        };
        let effective = fit_dpi(dpi, work)?;
        let mut view = SettingsView::new(effective)?;
        let editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        view.draw(&editor)?;
        let size = SIZE {
            cx: i32::try_from(view.image.width())?,
            cy: i32::try_from(view.image.height())?,
        };
        let point = placement(work, size, None);
        assert!(point.x >= work.left && point.x + size.cx <= work.right);
        assert!(point.y >= work.top && point.y + size.cy <= work.bottom);
        assert!((point.x * 2 + size.cx - work.left - work.right).abs() <= 1);
        assert!((point.y * 2 + size.cy - work.top - work.bottom).abs() <= 1);
        let moved = placement(work, size, Some(POINT { x: 1500, y: -2500 }));
        assert_eq!((moved.x, moved.y), (-size.cx, work.top));
        for (x, close) in [(685.0_f64, false), (795.0, true)] {
            let local = |v: f64| (v * view.scale).round() / view.scale;
            assert!(matches!(view.hit((local(x),local(657.0))),
                Some((_, Action::Save(value))) if value == close));
        }
    }
    Ok(())
}

#[test]
fn star_and_caret_timers_run_only_while_active_and_stop_on_idle() -> Result<()> {
    let root = std::env::temp_dir().join(format!("VNotch-Timers-{}", std::process::id()));
    let (store, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.enable_local_only_mode = true;
    view.settings.has_seen_cpp26_notice = true;
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Donating, None), true)?;
    dialog.ui.surface.renderer.reduced_motion = false;
    dialog.paint(false)?;
    assert!(dialog.ui.timers.star_active && !dialog.ui.timers.caret_active);
    let tick = MSG {
        hwnd: dialog.hwnd,
        message: WM_TIMER,
        wParam: STAR,
        ..Default::default()
    };
    assert!(matches!(
        dialog.messages().event(&tick, &store, &view)?,
        Effect::Paint
    ));
    dialog.editor.edit(Action::Page(Section::Appearance), 0.0);
    dialog.paint(false)?;
    let (s, a, g) = dialog.ui.surface.renderer.star_pose();
    assert!(
        !dialog.ui.timers.star_active
            && (s - 1.0).abs() < 1e-6
            && a.abs() < 1e-6
            && (g - 0.8).abs() < 1e-6
    );
    dialog.editor.edit(Action::Search, 0.0);
    dialog.paint(false)?;
    assert!(dialog.ui.timers.caret_active && dialog.ui.surface.renderer.caret_visible);
    let blink = MSG {
        hwnd: dialog.hwnd,
        message: WM_TIMER,
        wParam: CARET,
        ..Default::default()
    };
    assert!(matches!(
        dialog.messages().event(&blink, &store, &view)?,
        Effect::Paint
    ));
    assert!(!dialog.ui.surface.renderer.caret_visible);
    dialog.editor.input.search = false;
    dialog.paint(false)?;
    assert!(!dialog.ui.timers.caret_active && dialog.ui.surface.renderer.caret_visible);
    drop(dialog);
    // SAFETY: Only the hidden test owner remains on this thread.
    unsafe { DestroyWindow(owner) };
    let _ = std::fs::remove_dir_all(root);
    Ok(())
}

#[test]
fn slider_keyboard_supports_page_keys_and_control_center_reorders_with_arrows() -> Result<()> {
    let root = std::env::temp_dir().join(format!("VNotch-Keys-{}", std::process::id()));
    let (store, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.has_seen_cpp26_notice = true;
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::ControlCenter, None), true)?;
    dialog.animate_navigation(3000.0)?;
    let before = crate::settings_editor::order(&dialog.editor.data, List::Controls);
    dialog.editor.input.keyboard_focus = dialog.ui.surface.renderer.priority_row(List::Controls, 0);
    let down = MSG {
        hwnd: dialog.hwnd,
        message: WM_KEYDOWN,
        wParam: usize::from(VK_DOWN),
        ..Default::default()
    };
    assert!(matches!(
        dialog.messages().event(&down, &store, &view)?,
        Effect::Preview
    ));
    assert_eq!(
        crate::settings_editor::order(&dialog.editor.data, List::Controls)[1],
        before[0]
    );
    let start = dialog.editor.data.width;
    assert!(
        dialog
            .interaction()
            .focus_controls()
            .slider_key(VK_PRIOR, crate::settings_editor::Slider::Width)
            .is_some()
    );
    assert!(dialog.editor.data.width > start);
    assert!(
        dialog
            .interaction()
            .focus_controls()
            .slider_key(VK_NEXT, crate::settings_editor::Slider::Width)
            .is_some()
    );
    assert_eq!(dialog.editor.data.width, start);
    drop(dialog);
    // SAFETY: Only the hidden test owner remains on this thread.
    unsafe { DestroyWindow(owner) };
    let _ = std::fs::remove_dir_all(root);
    Ok(())
}

#[test]
fn escape_returns_live_subtitle_order_to_the_owner() -> Result<()> {
    let root = std::env::temp_dir().join(format!("VNotch-SubtitleEsc-{}", std::process::id()));
    let (store, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.settings.enable_you_tube_subtitles = true;
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Advanced, None), true)?;
    let original = dialog.editor.data.subtitle_priority.clone();
    dialog.ui.pointer.priority_drag = Some((List::Subtitles, 0));
    dialog.editor.begin_priority_drag(List::Subtitles, 0, 100.0);
    assert!(dialog.editor.update_priority_drag(180.0).1);
    let escape = MSG {
        hwnd: dialog.hwnd,
        message: WM_CHAR,
        wParam: 27,
        ..Default::default()
    };
    assert!(matches!(
        dialog.messages().event(&escape, &store, &view)?,
        Effect::Preview
    ));
    assert_eq!(dialog.editor.data.subtitle_priority, original);
    drop((dialog, store));
    // SAFETY: Only the test's hidden owner remains.
    unsafe { DestroyWindow(owner) };
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn escape_cancels_active_priority_drag_and_profile_status_timer_hides_notice() -> Result<()> {
    let root = std::env::temp_dir().join(format!("VNotch-DragEsc-{}", std::process::id()));
    let (store, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.has_seen_cpp26_notice = true;
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Performance, None), true)?;
    dialog.ui.pointer.priority_drag = Some((List::Controls, 0));
    let esc = MSG {
        hwnd: dialog.hwnd,
        message: WM_CHAR,
        wParam: 27,
        ..Default::default()
    };
    assert!(matches!(
        dialog.messages().event(&esc, &store, &view)?,
        Effect::Paint
    ));
    assert!(dialog.ui.pointer.priority_drag.is_none());
    dialog.editor.notices.profile_status = Some("settings.performance.preset.statusApplied");
    let timer = MSG {
        hwnd: dialog.hwnd,
        message: WM_TIMER,
        wParam: HIDE_PROFILE_STATUS,
        ..Default::default()
    };
    assert!(matches!(
        dialog.messages().event(&timer, &store, &view)?,
        Effect::Paint
    ));
    assert!(dialog.editor.notices.profile_status.is_none());
    assert!(matches!(
        dialog.messages().event(&timer, &store, &view)?,
        Effect::None
    ));
    drop(dialog);
    // SAFETY: Only the hidden test owner remains on this thread.
    unsafe { DestroyWindow(owner) };
    let _ = std::fs::remove_dir_all(root);
    Ok(())
}

#[test]
fn direct_open_and_preset_poll_populate_performance_metadata() -> Result<()> {
    let root = std::env::temp_dir().join(format!("VNotch-PresetLoad-{}", std::process::id()));
    let (store, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.has_seen_cpp26_notice = true;
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Performance, None), true)?;
    dialog.work.jobs.preset_query = Some((
        store.preset(&dialog.editor.data, None)?,
        Box::new(dialog.editor.data.clone_clean()),
    ));
    dialog
        .editor
        .edit(Action::Slider(crate::settings_editor::Slider::Fps), 0.41);
    let selection = dialog.editor.active_preset;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match dialog.profile().poll_presets() {
            Effect::None if std::time::Instant::now() < deadline => std::thread::yield_now(),
            Effect::Paint => break,
            _ => return Err("Expected preset metadata paint".into()),
        }
    }
    assert!(dialog.work.jobs.presets_loaded);
    assert_eq!(dialog.editor.active_preset, selection);
    assert!(dialog.work.jobs.preset_query.is_none());
    assert_ne!(
        dialog.editor.recommended,
        vnotch_core::perf::PERF_SELECTION_CUSTOM
    );
    drop(dialog);
    // SAFETY: Only the hidden test owner remains on this thread.
    unsafe { DestroyWindow(owner) };
    let _ = std::fs::remove_dir_all(root);
    Ok(())
}

#[test]
fn resume_settings_switches_all_fifteen_sections_with_page_turn() -> Result<()> {
    let root = std::env::temp_dir().join(format!("VNotch-Resume15-{}", std::process::id()));
    let (store, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.has_seen_cpp26_notice = true;
    view.settings.enable_local_only_mode = true;
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Appearance, None), true)?;
    dialog.ui.surface.renderer.reduced_motion = false;
    dialog.animate_navigation(3000.0)?;
    for (idx, &(section, _)) in crate::settings_editor::SECTIONS.iter().rev().enumerate() {
        let now = 4000.0 + f64::from(u32::try_from(idx)?) * 16.0;
        dialog.session().resume_settings(&store, section, now)?;
        assert_eq!(dialog.editor.section, section);
        assert!(dialog.ui.surface.renderer.turning_page());
        assert!(dialog.ui.surface.renderer.navigation.moving());
        assert!(dialog.navigating());
    }
    drop(dialog);
    drop(store);
    // SAFETY: Only the hidden test owner remains on this thread.
    unsafe { DestroyWindow(owner) };
    let _ = std::fs::remove_dir_all(root);
    Ok(())
}

#[test]
fn dialog_begin_close_animates_520ms_blocks_input_and_finishes() -> Result<()> {
    let root = std::env::temp_dir().join(format!("VNotch-Close520-{}", std::process::id()));
    let (store, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.has_seen_cpp26_notice = true;
    view.settings.enable_local_only_mode = true;
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Appearance, None), true)?;
    dialog.animate_navigation(3000.0)?;
    dialog.begin_close(&view, 5000.0)?;
    assert!(dialog.ui.motion.closing && dialog.navigating() && !dialog.close_finished());
    for (message, w_param) in [(WM_LBUTTONDOWN, 0), (WM_CHAR, 27), (WM_MOUSEWHEEL, 0)] {
        let blocked = MSG {
            hwnd: dialog.hwnd,
            message,
            wParam: w_param,
            ..Default::default()
        };
        assert!(matches!(
            dialog.messages().event(&blocked, &store, &view)?,
            Effect::None
        ));
    }
    dialog.animate_navigation(5260.0)?;
    assert!(dialog.navigating() && !dialog.close_finished());
    dialog.animate_navigation(5520.0)?;
    assert!(dialog.close_finished() && !dialog.navigating());
    drop((dialog, store));
    // SAFETY: Only the hidden test owner remains on this thread.
    unsafe { DestroyWindow(owner) };
    let _ = std::fs::remove_dir_all(root);
    Ok(())
}

#[test]
fn wheel_primes_nav_frame_ms_from_rest_for_smooth_scroll() -> Result<()> {
    let root = std::env::temp_dir().join(format!("VNotch-WheelPrime-{}", std::process::id()));
    let (store, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.has_seen_cpp26_notice = true;
    view.settings.enable_local_only_mode = true;
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Appearance, None), true)?;
    dialog.animate_navigation(3000.0)?;
    dialog.animate_navigation(4000.0)?;
    assert!(!dialog.navigating() && dialog.ui.surface.renderer.max_scroll > 0.0);
    dialog.ui.motion.nav_frame_ms = 100.0;
    let before = dialog.interaction().motion_state();
    let wheel = MSG {
        hwnd: dialog.hwnd,
        message: WM_MOUSEWHEEL,
        wParam: usize::from((-120_i16).cast_unsigned()) << 16,
        ..Default::default()
    };
    assert!(matches!(
        dialog.messages().event(&wheel, &store, &view)?,
        Effect::None
    ));
    dialog.interaction().prime_nav_clock(before, 5000.0);
    assert!((dialog.ui.motion.nav_frame_ms - 5000.0).abs() < f64::EPSILON && dialog.navigating());
    dialog.animate_navigation(5016.0)?;
    assert!(dialog.editor.scroll > 0.0 && dialog.editor.scroll < 144.0);
    drop((dialog, store));
    // SAFETY: Only the hidden test owner remains on this thread.
    unsafe { DestroyWindow(owner) };
    let _ = std::fs::remove_dir_all(root);
    Ok(())
}

#[test]
fn arrow_keys_move_within_swatch_and_usage_radio_groups() -> Result<()> {
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.has_seen_cpp26_notice = true;
    view.settings.enable_local_only_mode = true;
    view.settings.enable_interaction_sounds = false;
    view.settings.language = "en".into();
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Appearance, None), true)?;
    dialog.animate_navigation(3000.0)?;
    let renderer = &mut dialog.ui.surface.renderer;
    dialog.editor.input.keyboard_focus =
        renderer.focus_matching(&mut dialog.editor, |a| matches!(a, Action::Swatch(0, 0)))?;
    dialog.interaction().focus_controls().group_key(VK_LEFT)?;
    assert_eq!(
        dialog.editor.data.accent_color,
        crate::settings_editor::SWATCHES.last().unwrap().0
    );
    dialog.interaction().focus_controls().group_key(VK_RIGHT)?;
    assert_eq!(
        dialog.editor.data.accent_color,
        crate::settings_editor::SWATCHES[0].0
    );
    dialog.editor.edit(Action::Page(Section::AiUsage), 0.0);
    dialog.paint(false)?;
    let renderer = &mut dialog.ui.surface.renderer;
    dialog.editor.input.keyboard_focus = renderer.focus_matching(&mut dialog.editor, |a| {
        matches!(a, Action::Choose(_, false))
    })?;
    let changed = dialog.interaction().focus_controls().group_key(VK_DOWN)?;
    assert!(changed.is_some());
    assert!(dialog.editor.data.ai_usage_claude_first);
    assert!(
        dialog
            .page()
            .find_matching_hit_y(Action::ResetUsage)
            .is_some()
    );
    drop(dialog);
    // SAFETY: Only the hidden test owner remains on this thread.
    unsafe { DestroyWindow(owner) };
    Ok(())
}

#[test]
fn cursor_mapping_click_streak_and_usage_scroll_anchor() -> Result<()> {
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.has_seen_cpp26_notice = true;
    view.settings.enable_local_only_mode = true;
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Appearance, None), true)?;
    dialog.animate_navigation(3000.0)?;
    assert_eq!(
        dialog
            .interaction()
            .pointer_input()
            .cursor_at((115.0, 54.0)),
        CursorKind::IBeam
    );
    assert_eq!(
        dialog
            .interaction()
            .pointer_input()
            .cursor_at((823.0, 54.0)),
        CursorKind::Hand
    );
    assert_eq!(
        dialog
            .interaction()
            .pointer_input()
            .cursor_at((450.0, 50.0)),
        CursorKind::Arrow
    );
    dialog.ui.pointer.priority_drag = Some((List::Tabs, 0));
    assert_eq!(
        dialog
            .interaction()
            .pointer_input()
            .cursor_at((450.0, 50.0)),
        CursorKind::SizeNs
    );
    dialog.ui.pointer.priority_drag = None;
    let mut streak = ClickStreak::default();
    assert_eq!(streak.register((100.0, 50.0), false), 1);
    assert_eq!(streak.register((101.0, 50.0), true), 2);
    assert_eq!(streak.register((101.0, 50.0), false), 3);
    assert_eq!(streak.register((101.0, 50.0), false), 1);
    dialog.editor.wheel(-120, 400.0);
    dialog.editor.shift_scroll_target(40.0, 400.0);
    assert!((dialog.editor.scroll - 40.0).abs() < f64::EPSILON);
    drop(dialog);
    // SAFETY: Only the hidden test owner remains on this thread.
    unsafe { DestroyWindow(owner) };
    Ok(())
}

#[test]
fn clear_search_onto_different_section_activates_dialog_page_turn() -> Result<()> {
    let mut view = super::super::MainView::new(crate::Layout {
        island: true,
        widget: true,
    })?;
    view.settings.has_seen_cpp26_notice = true;
    view.settings.enable_local_only_mode = true;
    let owner = create(ptr::null_mut(), POINT::default())?;
    let mut dialog = Dialog::new(owner, &view, (Section::Appearance, None), true)?;
    dialog.ui.surface.renderer.reduced_motion = false;
    dialog.animate_navigation(3000.0)?;
    dialog.animate_navigation(4000.0)?;
    dialog
        .ui
        .surface
        .renderer
        .apply_search(&mut dialog.editor, "bluetooth".into())?;
    dialog.paint(false)?;
    dialog.animate_navigation(6000.0)?;
    dialog.editor.section = Section::Privacy;
    assert!(matches!(
        dialog.interaction().text().clear_search()?,
        Effect::Paint
    ));
    dialog.paint(false)?;
    assert!(!dialog.editor.searching());
    assert!(dialog.ui.surface.renderer.turning_page());
    assert!(dialog.ui.surface.renderer.navigation.moving());
    assert_eq!(
        dialog.ui.surface.renderer.navigation.selected,
        Section::Privacy
    );
    drop(dialog);
    // SAFETY: Only the hidden test owner remains on this thread.
    unsafe { DestroyWindow(owner) };
    Ok(())
}

#[link(name = "imm32")]
unsafe extern "system" {
    fn ImmGetCompositionWindow(
        himc: *mut std::ffi::c_void,
        lpcompform: *mut CompositionForm,
    ) -> i32;
}

struct TestOwner(HWND, std::path::PathBuf);

impl Drop for TestOwner {
    fn drop(&mut self) {
        // SAFETY: Hidden owner belongs to this thread; dialog/store dropped before this field.
        unsafe { DestroyWindow(self.0) };
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

struct TestHarness {
    dialog: Dialog,
    store: crate::settings::Preferences,
    view: super::super::MainView,
    _owner: TestOwner,
}

impl TestHarness {
    fn new(tag: &str, section: Section) -> Result<Self> {
        let root = std::env::temp_dir().join(format!("VNotch-{tag}-{}", std::process::id()));
        let (store, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
        let mut view = super::super::MainView::new(crate::Layout {
            island: true,
            widget: true,
        })?;
        view.settings.has_seen_cpp26_notice = true;
        view.settings.enable_local_only_mode = true;
        view.settings.enable_interaction_sounds = false;
        view.settings.language = "en".into();
        let owner = create(ptr::null_mut(), POINT::default())?;
        let mut dialog = Dialog::new(owner, &view, (section, None), true)?;
        dialog.animate_navigation(3000.0)?;
        Ok(Self {
            dialog,
            store,
            view,
            _owner: TestOwner(owner, root),
        })
    }

    fn send(&mut self, message: u32, w_param: usize, dip: (f64, f64)) -> Result<Effect> {
        let px = |v: f64| {
            vnotch_core::platform::round_to_i32_ties_even(v * self.dialog.ui.surface.scale)
        };
        let msg = MSG {
            hwnd: self.dialog.hwnd,
            message,
            wParam: w_param,
            lParam: isize::try_from((px(dip.1) << 16) | px(dip.0))?,
            ..Default::default()
        };
        let effect = self
            .dialog
            .messages()
            .event(&msg, &self.store, &self.view)?;
        if matches!(effect, Effect::Paint | Effect::Preview) {
            self.dialog.paint(false)?;
        }
        Ok(effect)
    }
}

#[test]
fn text_context_menu_labels_are_localized_across_all_17_locales_with_fallback() {
    use vnotch_core::i18n::{DEFAULT_LANGUAGE_ORDER, LocaleService};
    assert_eq!(DEFAULT_LANGUAGE_ORDER.len(), 17);
    let loc = LocaleService::new(&[]);
    loc.set_language("en");
    let en = text_menu_items(&loc, (true, false), (false, true, true));
    let en_labels: Vec<String> = en
        .iter()
        .filter(|i| i.0 != 0)
        .map(|i| i.1.clone())
        .collect();
    assert_eq!(
        en_labels,
        ["Undo", "Redo", "Cut", "Copy", "Paste", "Select all"]
    );
    assert_eq!(
        en.map(|i| i.2),
        [true, false, false, true, true, true, false, true]
    );
    for &code in DEFAULT_LANGUAGE_ORDER {
        loc.set_language(code);
        let items = text_menu_items(&loc, (true, true), (true, true, true));
        assert!(!items[3].2 && !items[4].2 && items[5].2 && items[7].2);
        let labels: Vec<&str> = items
            .iter()
            .filter(|i| i.0 != 0)
            .map(|i| i.1.as_str())
            .collect();
        for (label, english) in labels.iter().zip(&en_labels) {
            assert!(
                !label.trim().is_empty() && !label.contains('.'),
                "{code}: {label}"
            );
            if code != "en" {
                assert_ne!(label, &english.as_str(), "{code}: untranslated {label}");
            }
        }
        if code == "ar" {
            assert_eq!(labels, ["تراجع", "إعادة", "قص", "نسخ", "لصق", "تحديد الكل"]);
        }
        if code == "hi" {
            assert!(
                labels
                    .iter()
                    .all(|s| s.chars().any(|c| ('\u{0900}'..='\u{097F}').contains(&c)))
            );
        }
    }
    assert_eq!(
        text_menu_label(&loc, "missing.edit.key", "Fallback"),
        "Fallback"
    );
}

#[test]
fn focus_loss_cancels_drags_presses_and_changelog_scrollbar_and_restores_caret() -> Result<()> {
    let mut h = TestHarness::new("FocusLoss", Section::Updates)?;
    h.dialog.editor.edit(Action::Search, 0.0);
    h.dialog.paint(false)?;
    h.dialog.ui.pointer.selecting_query = true;
    h.dialog.ui.pointer.pressed = Some([0.0; 4]);
    h.dialog
        .ui
        .pointer
        .click_streak
        .register((50.0, 50.0), false);
    assert!(matches!(
        h.send(WM_KILLFOCUS, 0, (0.0, 0.0))?,
        Effect::Paint
    ));
    assert!(!h.dialog.ui.timers.window_focused && !h.dialog.ui.surface.renderer.caret_visible);
    assert!(!h.dialog.ui.pointer.selecting_query && h.dialog.ui.pointer.pressed.is_none());
    assert_eq!(h.dialog.ui.pointer.click_streak.count, 0);
    assert!(matches!(
        h.send(FOCUS_GAINED, 0, (0.0, 0.0))?,
        Effect::Paint
    ));
    assert!(h.dialog.ui.timers.window_focused && h.dialog.ui.surface.renderer.caret_visible);

    h.dialog.page().open_history();
    let rows: Vec<String> = (1..=25)
        .map(|n| format!(r#"{{"tag_name":"v1.0.{n}"}}"#))
        .collect();
    let json = format!("[{}]", rows.join(","));
    h.dialog
        .ui
        .surface
        .renderer
        .seed_history_entries(json.as_bytes(), (false, false))?;
    h.dialog.paint(false)?;
    assert!(
        h.dialog
            .ui
            .surface
            .renderer
            .history_scrollbar_press((366.0, 188.0))
    );
    assert!(h.dialog.ui.surface.renderer.history_dragging_scrollbar());
    assert!(matches!(
        h.send(WM_KILLFOCUS, 0, (0.0, 0.0))?,
        Effect::Paint
    ));
    assert!(!h.dialog.ui.surface.renderer.history_dragging_scrollbar());
    Ok(())
}

#[test]
fn ime_composition_positions_window_gates_shortcuts_and_cancels_on_click() -> Result<()> {
    let mut h = TestHarness::new("ImeFull", Section::Appearance)?;
    h.dialog.editor.edit(Action::Search, 0.0);
    h.dialog.editor.type_search("abc");
    h.dialog.paint(false)?;
    assert!(matches!(
        h.send(WM_IME_STARTCOMPOSITION, 0, (0.0, 0.0))?,
        Effect::None
    ));
    assert!(h.dialog.ui.keyboard.composing);
    // SAFETY: The test borrows a live input context and passes writable storage for the composition form.
    let _ = with_ime_context(h.dialog.hwnd, |himc| unsafe {
        let mut form = CompositionForm {
            style: 0,
            current_pos: POINT::default(),
            area: RECT::default(),
        };
        if ImmGetCompositionWindow(himc, &raw mut form) != 0 {
            assert_eq!(form.style, CFS_POINT);
            assert!(form.current_pos.x > 0 && form.current_pos.y > 0);
        }
    });
    for ctrl in [1, 3, 8, 13, 22, 24, 25, 26, 27, 127] {
        assert!(matches!(h.send(WM_CHAR, ctrl, (0.0, 0.0))?, Effect::None));
    }
    assert_eq!(h.dialog.editor.search_input(), "abc");
    let unit = usize::from('東'.encode_utf16(&mut [0; 2])[0]);
    assert!(matches!(h.send(WM_CHAR, unit, (0.0, 0.0))?, Effect::Paint));
    assert_eq!(h.dialog.editor.search_input(), "abc東");
    h.send(WM_LBUTTONDOWN, 0, (70.0, 54.0))?;
    h.send(WM_LBUTTONUP, 0, (70.0, 54.0))?;
    assert!(!h.dialog.ui.keyboard.composing && h.dialog.ui.keyboard.high_surrogate.is_none());
    Ok(())
}

#[test]
fn escape_priority_cancels_changelog_drag_empty_search_and_color_drafts() -> Result<()> {
    let mut h = TestHarness::new("EscOrder", Section::Updates)?;
    h.dialog.page().open_history();
    let rows: Vec<String> = (1..=25)
        .map(|n| format!(r#"{{"tag_name":"v1.0.{n}"}}"#))
        .collect();
    let json = format!("[{}]", rows.join(","));
    h.dialog
        .ui
        .surface
        .renderer
        .seed_history_entries(json.as_bytes(), (false, false))?;
    h.dialog.paint(false)?;
    assert!(
        h.dialog
            .ui
            .surface
            .renderer
            .history_scrollbar_press((366.0, 188.0))
    );
    assert!(matches!(h.send(WM_CHAR, 27, (0.0, 0.0))?, Effect::Paint));
    assert!(!h.dialog.ui.surface.renderer.history_dragging_scrollbar());
    assert!(h.dialog.ui.surface.renderer.history_open());
    h.dialog.editor.edit(Action::Search, 0.0);
    assert!(matches!(h.send(WM_CHAR, 27, (0.0, 0.0))?, Effect::Paint));
    assert!(!h.dialog.editor.input.search && h.dialog.ui.surface.renderer.history_open());
    assert!(matches!(h.send(WM_CHAR, 27, (0.0, 0.0))?, Effect::Paint));
    assert!(!h.dialog.ui.surface.renderer.history_open());
    assert!(matches!(h.send(WM_CHAR, 27, (0.0, 0.0))?, Effect::Close));

    let committed = h.dialog.editor.data.notch_fill_color.clone();
    h.dialog.editor.edit(Action::Input(false), 0.0);
    h.dialog.editor.insert_text("#12");
    assert!(matches!(h.send(WM_CHAR, 27, (0.0, 0.0))?, Effect::Paint));
    assert!(h.dialog.editor.input.entry.is_none() && !h.dialog.editor.input.notch_invalid[0]);
    assert_eq!(
        h.dialog
            .editor
            .entry_text(crate::settings_editor::Entry::NotchColor(false)),
        committed
    );
    Ok(())
}

#[test]
fn tab_and_shift_tab_navigate_out_of_changelog_without_trapping_focus() -> Result<()> {
    let mut h = TestHarness::new("ChangelogTab", Section::Updates)?;
    h.dialog.ui.surface.renderer.reduced_motion = true;
    h.dialog.page().open_history();
    h.dialog.ui.surface.renderer.seed_history_entries(
        concat!(
            r#"[{"tag_name":"v"#,
            env!("CARGO_PKG_VERSION"),
            r#"","body":"[Notes](https://example.org)"}]"#
        )
        .as_bytes(),
        (false, false),
    )?;
    h.dialog.paint(false)?;
    assert_eq!(
        h.dialog.ui.surface.renderer.history_focused_hit(),
        Some(HistoryHit::Back)
    );
    let link = HistoryHit::Link("https://example.org".into());
    for expected in [Some(HistoryHit::Version(0)), Some(link.clone()), None] {
        h.dialog.messages().keys().tab_focus_with(&h.store, false)?;
        assert_eq!(h.dialog.ui.surface.renderer.history_focused_hit(), expected);
    }
    assert!(h.dialog.editor.input.keyboard_focus.is_some());
    for expected in [
        Some(link.clone()),
        Some(HistoryHit::Version(0)),
        Some(HistoryHit::Back),
        None,
    ] {
        h.dialog.messages().keys().tab_focus_with(&h.store, true)?;
        assert_eq!(h.dialog.ui.surface.renderer.history_focused_hit(), expected);
    }
    assert!(h.dialog.editor.input.keyboard_focus.is_some());
    h.dialog.messages().keys().tab_focus_with(&h.store, false)?;
    assert_eq!(
        h.dialog.ui.surface.renderer.history_focused_hit(),
        Some(HistoryHit::Back)
    );
    h.send(WM_RBUTTONUP, 0, (70.0, 54.0))?;
    assert!(
        h.dialog.editor.input.search
            && h.dialog.ui.surface.renderer.history_focused_hit().is_none()
    );
    h.dialog.messages().keys().tab_focus_with(&h.store, true)?;
    assert_eq!(
        h.dialog.ui.surface.renderer.history_focused_hit(),
        Some(link)
    );
    Ok(())
}

#[test]
fn mouse_selection_after_keyboard_navigation_resets_click_streak_and_syncs_caret() -> Result<()> {
    let mut h = TestHarness::new("MouseAfterKey", Section::Appearance)?;
    h.send(WM_LBUTTONDOWN, 0, (95.0, 54.0))?;
    h.send(WM_LBUTTONUP, 0, (95.0, 54.0))?;
    for ch in "hello world".bytes() {
        h.send(WM_CHAR, usize::from(ch), (0.0, 0.0))?;
    }
    h.send(WM_LBUTTONDOWN, 0, (95.0, 54.0))?;
    h.send(WM_LBUTTONUP, 0, (95.0, 54.0))?;
    assert_eq!(h.dialog.ui.pointer.click_streak.count, 1);
    h.send(WM_KEYDOWN, usize::from(VK_LEFT), (0.0, 0.0))?;
    assert_eq!(h.dialog.ui.pointer.click_streak.count, 0);
    h.dialog.ui.surface.renderer.caret_visible = false;
    h.send(WM_LBUTTONDOWN, 0, (95.0, 54.0))?;
    h.send(WM_LBUTTONUP, 0, (95.0, 54.0))?;
    assert!(h.dialog.editor.selected_query().is_empty());
    assert!(h.dialog.ui.surface.renderer.caret_visible);
    h.dialog
        .interaction()
        .text()
        .text_key_with(VK_LEFT, (true, true))?;
    assert!(!h.dialog.editor.selected_query().is_empty());
    h.send(WM_LBUTTONDOWN, 0, (64.0, 54.0))?;
    h.send(WM_MOUSEMOVE, 0, (160.0, 54.0))?;
    h.send(WM_LBUTTONUP, 0, (160.0, 54.0))?;
    assert_eq!(h.dialog.editor.selected_query(), "hello world");
    Ok(())
}

#[test]
fn modified_arrow_keys_extend_and_collapse_text_selection() -> Result<()> {
    let mut h = TestHarness::new("ModArrowsText", Section::Appearance)?;
    h.dialog.editor.edit(Action::Search, 0.0);
    h.dialog.editor.insert_text("alpha beta gamma");
    h.dialog
        .interaction()
        .text()
        .text_key_with(VK_LEFT, (true, true))?;
    assert_eq!(h.dialog.editor.selected_query(), "gamma");
    h.dialog
        .interaction()
        .text()
        .text_key_with(VK_LEFT, (true, false))?;
    assert!(h.dialog.editor.selected_query().is_empty() && h.dialog.editor.query_caret() == 6);
    h.dialog
        .interaction()
        .text()
        .text_key_with(VK_END, (false, true))?;
    assert_eq!(h.dialog.editor.selected_query(), "beta gamma");
    h.dialog
        .interaction()
        .text()
        .text_key_with(VK_HOME, (true, true))?;
    assert_eq!(h.dialog.editor.selected_query(), "alpha ");
    h.dialog
        .interaction()
        .text()
        .text_key_with(VK_RIGHT, (false, false))?;
    assert!(h.dialog.editor.selected_query().is_empty() && h.dialog.editor.query_caret() == 6);
    Ok(())
}

#[test]
fn modified_arrow_keys_do_not_mutate_non_text_controls_or_changelog() -> Result<()> {
    use crate::text_field::Modifiers;
    let shift = Modifiers {
        control: false,
        shift: true,
    };
    let ctrl = Modifiers {
        control: true,
        shift: false,
    };
    let both = Modifiers {
        control: true,
        shift: true,
    };
    let plain = Modifiers::default();
    let mut h = TestHarness::new("ModArrowsCtrl", Section::Appearance)?;
    h.dialog.editor.input.keyboard_focus = h
        .dialog
        .ui
        .surface
        .renderer
        .focus_matching(&mut h.dialog.editor, |a| matches!(a, Action::Swatch(0, 0)))?;
    for mods in [shift, ctrl, both] {
        assert!(
            h.dialog
                .messages()
                .keys()
                .focus_key_with(VK_RIGHT, &h.store, mods)?
                .is_none()
        );
        assert_eq!(h.dialog.editor.data.accent_color, "default");
    }
    assert!(
        h.dialog
            .messages()
            .keys()
            .focus_key_with(VK_RIGHT, &h.store, plain)?
            .is_some()
    );
    assert_ne!(h.dialog.editor.data.accent_color, "default");
    h.dialog.editor.edit(Action::Dropdown(Choice::Gpu), 0.0);
    let initial = h
        .dialog
        .editor
        .input
        .dropdown
        .ok_or("missing popup")?
        .current;
    for mods in [shift, ctrl, both] {
        assert!(matches!(
            h.dialog.interaction().choice_key_with(VK_DOWN, mods),
            Effect::None
        ));
        assert_eq!(
            h.dialog
                .editor
                .input
                .dropdown
                .ok_or("missing popup")?
                .current,
            initial
        );
    }
    h.dialog.page().open_history();
    h.dialog.ui.surface.renderer.seed_history_entries(
        br#"[{"tag_name":"v2.0.0"},{"tag_name":"v1.0.0"}]"#,
        (false, false),
    )?;
    h.dialog.paint(false)?;
    for mods in [shift, ctrl, both] {
        assert!(matches!(
            h.dialog
                .interaction()
                .history()
                .history_nav_key(VK_DOWN, mods),
            Effect::None
        ));
    }
    assert!(matches!(
        h.dialog
            .interaction()
            .history()
            .history_nav_key(VK_DOWN, plain),
        Effect::Paint
    ));
    Ok(())
}

#[test]
fn cursor_at_preserves_shell_cursors_outside_changelog_pane() -> Result<()> {
    let mut h = TestHarness::new("ChangelogCursor", Section::Updates)?;
    h.dialog.ui.surface.renderer.reduced_motion = true;
    h.dialog.page().open_history();
    h.dialog.paint(false)?;
    assert_eq!(
        h.dialog
            .interaction()
            .pointer_input()
            .cursor_at((115.0, 54.0)),
        CursorKind::IBeam
    );
    assert_eq!(
        h.dialog
            .interaction()
            .pointer_input()
            .cursor_at((823.0, 54.0)),
        CursorKind::Hand
    );
    assert_eq!(
        h.dialog
            .interaction()
            .pointer_input()
            .cursor_at((110.0, 120.0)),
        CursorKind::Hand
    );
    assert_eq!(
        h.dialog
            .interaction()
            .pointer_input()
            .cursor_at((400.0, 300.0)),
        CursorKind::Arrow
    );
    Ok(())
}

#[test]
fn keyboard_dropdown_open_snaps_while_mouse_open_animates() -> Result<()> {
    let mut h = TestHarness::new("DropdownOpen", Section::System)?;
    h.dialog.ui.surface.renderer.reduced_motion = false;
    let rect = h
        .dialog
        .ui
        .surface
        .renderer
        .content_rect(|a| matches!(a, Action::Dropdown(Choice::Language)))
        .ok_or("language dropdown")?;
    h.dialog.editor.input.keyboard_focus = Some(rect);
    let effect = h.dialog.messages().keys().focus_key(VK_F4, &h.store)?;
    assert!(matches!(effect, Some(Effect::Paint)));
    h.dialog.paint(false)?;
    assert!(!h.dialog.ui.surface.renderer.dropdown_moving());
    h.dialog.editor.input.dropdown = None;
    h.dialog.paint(false)?;
    let center = (rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5);
    let _ = h
        .dialog
        .messages()
        .mouse()
        .press((center, false), &h.store)?;
    h.dialog.paint(false)?;
    assert!(h.dialog.ui.surface.renderer.dropdown_moving());
    Ok(())
}

#[test]
fn shadow_fade_defers_across_lbutton_and_exitsizemove() -> Result<()> {
    let mut h = TestHarness::new("ShadowDefer", Section::Appearance)?;
    h.dialog.ui.surface.renderer.reduced_motion = false;
    for release in [WM_LBUTTONUP, WM_EXITSIZEMOVE] {
        h.dialog
            .ui
            .surface
            .renderer
            .open_from([0.0, -100.0, 230.0, 32.0])?;
        h.dialog.paint(false)?;
        h.send(WM_LBUTTONDOWN, 0, (440.0, 5.0))?;
        h.dialog
            .ui
            .surface
            .renderer
            .advance_entrance(&h.dialog.editor, 0.70)?;
        assert!(!h.dialog.ui.surface.renderer.shadow_moving());
        h.send(release, 0, (440.0, 5.0))?;
        assert!(h.dialog.ui.surface.renderer.shadow_moving());
    }
    Ok(())
}
