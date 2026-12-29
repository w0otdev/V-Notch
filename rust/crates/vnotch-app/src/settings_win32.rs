//! Owned, non-modal `SettingsWindow`. A single message loop routes each HWND's input.
use super::{NotchSettings, NotchView, Preview, RELEASE, REPOSITION, Result, Surface};
use crate::changelog::Hit as HistoryHit;
use crate::settings::{Cleaned, Cleanup, Transfer, Transferred};
use crate::settings_editor::{
    Action, Choice, ChoiceKey, Editor, List, ModelStage, QueryMove, Section,
};
use crate::settings_view::SettingsView;
use crate::translation_models::{self, Custom, CustomList, Job, Operation, backend::Unload};
use std::{cell::Cell, io, ptr};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, SetFocus, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F4,
    VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DBT_DEVNODES_CHANGED, DefWindowProcW,
    DestroyMenu, DestroyWindow, DispatchMessageW, GetWindowRect, HTCAPTION, HTCLIENT, IDC_ARROW,
    IDC_HAND, IDC_IBEAM, IDC_SIZENS, IsIconic, IsWindow, IsWindowVisible, KillTimer, LoadCursorW,
    MB_ICONERROR, MESSAGEBOX_STYLE, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, MessageBoxW,
    PostMessageW, RegisterClassW, SPI_SETWORKAREA, SW_SHOW, SW_SHOWNORMAL, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetCursor, SetForegroundWindow, SetTimer, SetWindowPos,
    ShowWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, TranslateMessage, WM_APP,
    WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_CONTEXTMENU, WM_DEVICECHANGE, WM_DISPLAYCHANGE,
    WM_DPICHANGED, WM_EXITSIZEMOVE, WM_IME_CHAR, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION,
    WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCLBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SETFOCUS, WM_SETTINGCHANGE, WM_TIMER,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows_sys::core::w;

pub(super) const CANCEL: u32 = WM_APP + 10;
const DEVICES_CHANGED: u32 = WM_APP + 16;
const IME_RESET: u32 = WM_APP + 18;
const IME_START: u32 = WM_APP + 19;
const IME_END: u32 = WM_APP + 20;
const FOCUS_GAINED: u32 = WM_APP + 22;
const SIZE_MOVE_END: u32 = WM_APP + 23;
const SAVING: usize = 3;
const USAGE: usize = 4;
const DEVICES: usize = 5;
const TRANSFER: usize = 6;
const HIDE_STATUS: usize = 7;
const HARDWARE: usize = 9;
const MODEL: usize = 10;
const BATTERIES: usize = 11;
const SEARCH: usize = 13;
const HISTORY: usize = 14;
const CLEANUP: usize = 15;
const FEEDBACK: usize = 16;
const USAGE_JOB: usize = 17;
const ANNOUNCEMENTS: usize = 18;
const STAR: usize = 19;
const CARET: usize = 20;
const PRESET_LOAD: usize = 21;
const HIDE_PROFILE_STATUS: usize = 22;
const DIALOG_TIMERS: [usize; 18] = [
    SAVING,
    USAGE,
    DEVICES,
    TRANSFER,
    HIDE_STATUS,
    HARDWARE,
    MODEL,
    BATTERIES,
    SEARCH,
    HISTORY,
    CLEANUP,
    FEEDBACK,
    USAGE_JOB,
    ANNOUNCEMENTS,
    STAR,
    CARET,
    PRESET_LOAD,
    HIDE_PROFILE_STATUS,
];
const CODEX_FILTER: &str = "codex.exe\0codex.exe\0*.exe\0*.exe\0";
const TPM_LAYOUTRTL_FLAG: u32 = 0x8000;
const CFS_POINT: u32 = 0x0002;
const NI_COMPOSITIONSTR: u32 = 0x0015;
const CPS_CANCEL: u32 = 0x0004;
type BatteryList = Vec<vnotch_core::power::BluetoothBatteryDevice>;

#[repr(C)]
struct CompositionForm {
    style: u32,
    current_pos: POINT,
    area: RECT,
}

#[link(name = "imm32")]
unsafe extern "system" {
    fn ImmGetContext(hwnd: HWND) -> *mut std::ffi::c_void;
    fn ImmReleaseContext(hwnd: HWND, himc: *mut std::ffi::c_void) -> i32;
    fn ImmSetCompositionWindow(
        himc: *mut std::ffi::c_void,
        lpcompform: *const CompositionForm,
    ) -> i32;
    fn ImmNotifyIME(himc: *mut std::ffi::c_void, dwaction: u32, dwindex: u32, dwvalue: u32) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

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
        dialog.jobs.devices = Some(DeviceDiscovery { rx, stale: false });
        dialog.devices_changed(WM_DISPLAYCHANGE)?;
        assert!(dialog.editor.input.dropdown.is_none());
        dialog.editor.edit(Action::Dropdown(Choice::Speaker), 0.);
        assert!(dialog.editor.input.dropdown.is_some());
        dialog.devices_changed(WM_DEVICECHANGE)?;
        assert!(dialog.editor.input.dropdown.is_none());
        let stale = crate::devices::Devices {
            displays: vec![crate::devices::Display::default()],
            ..Default::default()
        };
        assert!(tx.send(stale).is_ok());
        assert!(matches!(dialog.poll_devices()?, Effect::None));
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
            notch_style: "default".into(),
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

        draft.notch_style = "liquidglass".into();
        assert!(inspector_settings_changed(&baseline, &draft));
        draft.notch_style = "default".into();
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
    fn custom_model_import_previews_removal_resets_saved_and_watch_clears_stale_status()
    -> Result<()> {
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
        let effect = dialog.finish_custom(Some(Operation::Import), None, list);
        assert!(matches!(effect, Effect::Preview));
        assert_eq!(dialog.editor.data.translation_model_id, "custom-test");
        assert!(!dialog.editor.select_custom_model("custom-test".into()));

        dialog.editor.model.status = Some("translation.downloadFailed");
        dialog.jobs.custom_job = None;
        dialog.jobs.loaded.custom = true;
        dialog.jobs.watched_model = "other-model".into();
        dialog.watch_model();
        assert!(dialog.editor.model.status.is_none());
        assert!(!dialog.editor.model.installed);
        assert!(
            dialog
                .jobs
                .model
                .as_ref()
                .is_some_and(|job| job.operation == Operation::Check && job.id == "custom-test")
        );

        dialog.editor.committed(false);
        let reset = dialog.finish_custom(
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
            dialog.event(&tab, &store, &view)?;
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
        dialog.event(&tab, &store, &view)?;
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
            .surface
            .renderer
            .lyrics_row(0)
            .ok_or("Missing lyrics row")?;
        let pixel = |dip| vnotch_core::platform::round_to_i32_ties_even(dip * dialog.surface.scale);
        let mut msg = MSG {
            hwnd: dialog.hwnd,
            message: WM_LBUTTONDBLCLK,
            lParam: isize::try_from((pixel(y + h / 2.0) << 16) | pixel(x + w / 2.0))?,
            ..Default::default()
        };
        assert!(matches!(
            dialog.event(&msg, &store, &view)?,
            Effect::Preview
        ));
        assert_eq!(order(&dialog.editor.data, List::Lyrics)[1], initial[0]);
        msg.message = WM_SYSKEYDOWN;
        msg.lParam = 1 << 29;
        for (key, index) in [(VK_UP, 0), (VK_UP, 0), (VK_DOWN, 1)] {
            dialog.paint(false)?;
            msg.wParam = usize::from(key);
            dialog.event(&msg, &store, &view)?;
            dialog.paint(false)?;
            assert_eq!(order(&dialog.editor.data, List::Lyrics)[index], initial[0]);
            assert_eq!(
                dialog.editor.input.keyboard_focus,
                dialog.surface.renderer.lyrics_row(index)
            );
            for delta in [0.060, 0.070, 0.350] {
                dialog.editor.advance_rows(delta);
                dialog.paint(false)?;
                assert_eq!(
                    dialog.editor.input.keyboard_focus,
                    dialog.surface.renderer.lyrics_row(index)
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
            dialog.event(&msg, &store, &view)?;
            dialog.paint(false)?;
            assert_eq!(dialog.editor.provider, target);
            assert_eq!(
                dialog.editor.input.keyboard_focus,
                dialog.surface.renderer.lyrics_row(target)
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
                let effect = dialog.poll();
                if !matches!(effect, Effect::None) {
                    return Ok(effect);
                }
                if Instant::now() >= deadline {
                    return Err("Settings worker did not answer".into());
                }
                std::thread::yield_now();
            }
        };
        // Deny replacement of this test profile until the first save returns.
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
        dialog.surface.renderer.reduced_motion = false;
        dialog.editor.input.keyboard_focus = dialog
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
        let locale = &dialog.surface.renderer.locale;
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
            dialog.event(&msg, &store, &view)?;
        }
        assert_eq!(dialog.editor.data.language, "vi");
        assert!(dialog.editor.input.dropdown.is_none());
        dialog
            .editor
            .edit(Action::Select(Choice::Language, en), 0.0);
        dialog.event(&key(VK_F4), &store, &view)?;
        dialog.paint(false)?;
        assert!(dialog.editor.input.dropdown.is_some());
        dialog.event(&key(VK_END), &store, &view)?;
        dialog.pointer.popup_drag = Some((0.0, 0.0, 1.0));
        dialog.event(&key(VK_ESCAPE), &store, &view)?;
        dialog.paint(false)?;
        assert!(dialog.pointer.popup_drag.is_none());
        assert!(dialog.editor.input.dropdown.is_none());
        assert_eq!(dialog.editor.data.language, "en");
        dialog.event(&key(VK_F4), &store, &view)?;
        dialog.paint(false)?;
        dialog.event(
            &MSG {
                hwnd,
                message: IME_RESET,
                ..Default::default()
            },
            &store,
            &view,
        )?;
        assert!(dialog.editor.input.dropdown.is_none());
        assert!(!dialog.timers.window_focused);
        assert!(!dialog.surface.renderer.caret_visible);
        dialog.paint(false)?;
        dialog.event(&key(VK_F4), &store, &view)?;
        dialog.paint(false)?;
        let languages = dialog.surface.renderer.locale.available_languages();
        let ar = languages
            .iter()
            .position(|l| l.code == "ar")
            .ok_or("Missing Arabic")?;
        let label = Choice::Language
            .options(&dialog.editor, &dialog.surface.renderer.locale)
            .0[ar]
            .clone();
        for unit in label.encode_utf16() {
            let msg = MSG {
                hwnd,
                message: WM_CHAR,
                wParam: usize::from(unit),
                ..Default::default()
            };
            dialog.event(&msg, &store, &view)?;
        }
        assert_eq!(dialog.editor.input.dropdown.unwrap().current, ar);
        assert_eq!(dialog.editor.data.language, "en");
        dialog.probe = false;
        let effect = dialog.event(&key(VK_RETURN), &store, &view)?;
        dialog.probe = true;
        assert!(matches!(effect, Effect::Preview));
        assert_eq!(dialog.editor.data.language, "ar");
        assert_eq!(dialog.surface.renderer.locale.current_language(), "en");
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
        let scale = dialog.surface.scale;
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
                    dialog.event(&msg, &store, &view)?,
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
        let languages = dialog.surface.renderer.locale.available_languages();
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
            if matches!(dialog.event(&msg, &store, &view)?, Effect::Preview) {
                dialog.paint(false)?;
            }
        }
        assert!(dialog.surface.renderer.rtl);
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
            dialog.event(&key(VK_TAB), &store, &view)?;
            if matches!(
                dialog
                    .editor
                    .input
                    .keyboard_focus
                    .and_then(|r| dialog.surface.renderer.focus_hit(r)),
                Some(Action::RestartNow)
            ) {
                break;
            }
        }
        assert!(matches!(
            dialog.event(&key(VK_RETURN), &store, &view)?,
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
            match dialog.poll() {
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
        let scale = dialog.surface.scale;
        let pixel = |dip| vnotch_core::platform::round_to_i32_ties_even(dip * scale);
        let city = (100..608)
            .map(f64::from)
            .find(|&y| {
                matches!(
                    dialog.surface.renderer.hit((500.0, y)),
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
                dialog.event(&msg, &store, &view)?,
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
                .and_then(|r| dialog.surface.renderer.focus_hit(r)),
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
        let scale = dialog.surface.scale;
        let pixel = |dip| vnotch_core::platform::round_to_i32_ties_even(dip * scale);
        let route = |dialog: &mut Dialog, message, key, x| -> Result<()> {
            let msg = MSG {
                hwnd: dialog.hwnd,
                message,
                wParam: key,
                lParam: isize::try_from((pixel(54.0) << 16) | pixel(x))?,
                ..Default::default()
            };
            if matches!(dialog.event(&msg, &store, &view)?, Effect::Paint) {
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
        dialog.surface.renderer.reduced_motion = true;
        for ch in "bluetooth".bytes() {
            route(&mut dialog, WM_CHAR, usize::from(ch), 0.0)?;
        }
        route(&mut dialog, WM_KEYDOWN, usize::from(VK_TAB), 0.0)?;
        assert!(dialog.editor.input.pending_query.is_none());
        assert_eq!(dialog.editor.input.query, "bluetooth");
        assert!(matches!(dialog.model_progress(30), Effect::Paint));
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
        let renderer = &dialog.surface.renderer;
        let y = (100..610)
            .find(|&y| {
                matches!(
                    renderer.hit((275.0, f64::from(y))),
                    Some((_, Action::Changelog))
                )
            })
            .ok_or("Changelog not reachable in native Settings")?
            + 10;
        let pixel = |dip| vnotch_core::platform::round_to_i32_ties_even(dip * dialog.surface.scale);
        let point = isize::try_from((pixel(f64::from(y)) << 16) | pixel(275.0))?;
        let mut route = |message, key, coords| -> Result<bool> {
            let msg = MSG {
                hwnd: dialog.hwnd,
                message,
                wParam: key,
                lParam: coords,
                ..Default::default()
            };
            let effect = dialog.event(&msg, &store, &view)?;
            if matches!(effect, Effect::Paint) {
                dialog.paint(false)?;
            }
            assert!(!dialog.surface.renderer.history_loading());
            Ok(dialog.surface.renderer.history_open())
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
            dialog.event(&msg(WM_IME_STARTCOMPOSITION, 0), &store, &view)?,
            Effect::None
        ));
        assert!(dialog.pointer.composing);
        for key in [8, 13, 27, 127] {
            assert!(matches!(
                dialog.event(&msg(WM_CHAR, key), &store, &view)?,
                Effect::None
            ));
        }
        dialog.event(&msg(WM_KILLFOCUS, 0), &store, &view)?;
        assert!(!dialog.pointer.composing);
        assert!(matches!(
            dialog.event(&msg(WM_CHAR, 27), &store, &view)?,
            Effect::Close
        ));
        dialog.event(&msg(WM_IME_STARTCOMPOSITION, 0), &store, &view)?;
        dialog.event(&msg(WM_IME_ENDCOMPOSITION, 0), &store, &view)?;
        assert!(!dialog.pointer.composing);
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
        dialog.event(&msg(WM_IME_STARTCOMPOSITION, 0), &store, &view)?;
        dialog.pointer.high_surrogate = Some(0xD83D);
        assert!(matches!(
            dialog.event(&msg(WM_KEYDOWN, usize::from(VK_RETURN)), &store, &view)?,
            Effect::None
        ));
        dialog.event(&msg(IME_RESET, 0), &store, &view)?;
        assert!(!dialog.pointer.composing && dialog.pointer.high_surrogate.is_none());
        dialog.event(&msg(WM_IME_STARTCOMPOSITION, 0), &store, &view)?;
        assert!(matches!(
            dialog.event(&msg(WM_CHAR, usize::from(b'a')), &store, &view)?,
            Effect::Paint
        ));
        assert_eq!(dialog.editor.search_input(), "a");
        Preview::resume_settings(&mut dialog, &store, Section::AiUsage, 0.0)?;
        assert!(!dialog.pointer.composing && dialog.pointer.high_surrogate.is_none());
        dialog.event(&msg(WM_IME_STARTCOMPOSITION, 0), &store, &view)?;
        dialog.pointer.high_surrogate = Some(0xD83D);
        assert!(matches!(
            dialog.event(&msg(CANCEL, 0), &store, &view)?,
            Effect::Close
        ));
        assert!(!dialog.pointer.composing && dialog.pointer.high_surrogate.is_none());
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
        assert!(matches!(dialog.event(&msg, &store, &view)?, Effect::None));
        assert!(dialog.pointer.composing);
        dialog.pointer.high_surrogate = Some(0xD83D);
        // SAFETY: Same-thread hidden test HWND receives synchronous IMM32 end notification.
        unsafe {
            SendMessageW(hwnd, WM_IME_ENDCOMPOSITION, 0, 0);
            assert_ne!(
                PeekMessageW(&raw mut msg, hwnd, IME_END, IME_END, PM_REMOVE),
                0
            );
        }
        assert!(matches!(dialog.event(&msg, &store, &view)?, Effect::None));
        assert!(!dialog.pointer.composing && dialog.pointer.high_surrogate.is_none());
        drop(dialog);
        drop(store);
        // SAFETY: The hidden owner was created by this thread and never shown.
        unsafe { DestroyWindow(owner) };
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn mirrored_partial_upload_writes_only_the_mirrored_pixels() -> Result<()> {
        let mut surface = Surface::allocate_surface((), SIZE { cx: 6, cy: 2 }, 96)?;
        surface.mirror_x = true;
        let image =
            image::RgbaImage::from_fn(6, 2, |x, _| image::Rgba([x.to_le_bytes()[0], 20, 30, 255]));
        surface.upload_pixels(
            &image,
            crate::clock::Clip {
                left: 1,
                right: 3,
                top: 0,
                bottom: 1,
            },
        )?;
        // SAFETY: This test owns a live top-down DIB with six BGRA pixels per row.
        let row = unsafe { std::slice::from_raw_parts(surface.pixels, 24) };
        assert_eq!(&row[..12], &[0; 12]);
        assert_eq!(&row[12..20], &[30, 20, 2, 255, 30, 20, 1, 255]);
        assert_eq!(&row[20..], &[0; 4]);
        Ok(())
    }

    #[test]
    fn unfocusing_a_shortcut_still_allows_the_same_press_to_move_the_dialog() {
        use crate::settings_editor::Entry;
        let mut entry = Some(Entry::ClipboardHotkey);
        assert!(background_press(&mut entry, 23.0).drag);
        assert!(entry.is_none());
        entry = Some(Entry::ClipboardHotkey);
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
        dialog.surface.renderer.reduced_motion = false;
        dialog.paint(false)?;
        assert!(dialog.timers.star_active && !dialog.timers.caret_active);
        let tick = MSG {
            hwnd: dialog.hwnd,
            message: WM_TIMER,
            wParam: STAR,
            ..Default::default()
        };
        assert!(matches!(dialog.event(&tick, &store, &view)?, Effect::Paint));
        dialog.editor.edit(Action::Page(Section::Appearance), 0.0);
        dialog.paint(false)?;
        let (s, a, g) = dialog.surface.renderer.star_pose();
        assert!(
            !dialog.timers.star_active
                && (s - 1.0).abs() < 1e-6
                && a.abs() < 1e-6
                && (g - 0.8).abs() < 1e-6
        );
        dialog.editor.edit(Action::Search, 0.0);
        dialog.paint(false)?;
        assert!(dialog.timers.caret_active && dialog.surface.renderer.caret_visible);
        let blink = MSG {
            hwnd: dialog.hwnd,
            message: WM_TIMER,
            wParam: CARET,
            ..Default::default()
        };
        assert!(matches!(
            dialog.event(&blink, &store, &view)?,
            Effect::Paint
        ));
        assert!(!dialog.surface.renderer.caret_visible);
        dialog.editor.input.search = false;
        dialog.paint(false)?;
        assert!(!dialog.timers.caret_active && dialog.surface.renderer.caret_visible);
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
        dialog.editor.input.keyboard_focus =
            dialog.surface.renderer.priority_row(List::Controls, 0);
        let down = MSG {
            hwnd: dialog.hwnd,
            message: WM_KEYDOWN,
            wParam: usize::from(VK_DOWN),
            ..Default::default()
        };
        assert!(matches!(
            dialog.event(&down, &store, &view)?,
            Effect::Preview
        ));
        assert_eq!(
            crate::settings_editor::order(&dialog.editor.data, List::Controls)[1],
            before[0]
        );
        let start = dialog.editor.data.width;
        assert!(
            dialog
                .slider_key(VK_PRIOR, crate::settings_editor::Slider::Width)
                .is_some()
        );
        assert!(dialog.editor.data.width > start);
        assert!(
            dialog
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
        dialog.pointer.priority_drag = Some((List::Subtitles, 0));
        dialog.editor.begin_priority_drag(List::Subtitles, 0, 100.0);
        assert!(dialog.editor.update_priority_drag(180.0).1);
        let escape = MSG {
            hwnd: dialog.hwnd,
            message: WM_CHAR,
            wParam: 27,
            ..Default::default()
        };
        assert!(matches!(
            dialog.event(&escape, &store, &view)?,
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
        dialog.pointer.priority_drag = Some((List::Controls, 0));
        let esc = MSG {
            hwnd: dialog.hwnd,
            message: WM_CHAR,
            wParam: 27,
            ..Default::default()
        };
        assert!(matches!(dialog.event(&esc, &store, &view)?, Effect::Paint));
        assert!(dialog.pointer.priority_drag.is_none());
        dialog.editor.notices.profile_status = Some("settings.performance.preset.statusApplied");
        let timer = MSG {
            hwnd: dialog.hwnd,
            message: WM_TIMER,
            wParam: HIDE_PROFILE_STATUS,
            ..Default::default()
        };
        assert!(matches!(
            dialog.event(&timer, &store, &view)?,
            Effect::Paint
        ));
        assert!(dialog.editor.notices.profile_status.is_none());
        assert!(matches!(dialog.event(&timer, &store, &view)?, Effect::None));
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
        dialog.jobs.preset_query = Some((
            store.preset(&dialog.editor.data, None)?,
            Box::new(dialog.editor.data.clone_clean()),
        ));
        dialog
            .editor
            .edit(Action::Slider(crate::settings_editor::Slider::Fps), 0.41);
        let selection = dialog.editor.active_preset;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match dialog.poll_presets() {
                Effect::None if std::time::Instant::now() < deadline => std::thread::yield_now(),
                Effect::Paint => break,
                _ => return Err("Expected preset metadata paint".into()),
            }
        }
        assert!(dialog.jobs.loaded.presets);
        assert_eq!(dialog.editor.active_preset, selection);
        assert!(dialog.jobs.preset_query.is_none());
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
        dialog.surface.renderer.reduced_motion = false;
        dialog.animate_navigation(3000.0)?;
        for (idx, &(section, _)) in crate::settings_editor::SECTIONS.iter().rev().enumerate() {
            let now = 4000.0 + f64::from(u32::try_from(idx)?) * 16.0;
            Preview::resume_settings(&mut dialog, &store, section, now)?;
            assert_eq!(dialog.editor.section, section);
            assert!(dialog.surface.renderer.turning_page());
            assert!(dialog.surface.renderer.navigation.moving());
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
        assert!(dialog.closing && dialog.navigating() && !dialog.close_finished());
        for (message, w_param) in [(WM_LBUTTONDOWN, 0), (WM_CHAR, 27), (WM_MOUSEWHEEL, 0)] {
            let blocked = MSG {
                hwnd: dialog.hwnd,
                message,
                wParam: w_param,
                ..Default::default()
            };
            assert!(matches!(
                dialog.event(&blocked, &store, &view)?,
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
        assert!(!dialog.navigating() && dialog.surface.renderer.max_scroll > 0.0);
        dialog.nav_frame_ms = 100.0;
        let before = dialog.motion_state();
        let wheel = MSG {
            hwnd: dialog.hwnd,
            message: WM_MOUSEWHEEL,
            wParam: usize::from((-120_i16).cast_unsigned()) << 16,
            ..Default::default()
        };
        assert!(matches!(dialog.event(&wheel, &store, &view)?, Effect::None));
        dialog.prime_nav_clock(before, 5000.0);
        assert!((dialog.nav_frame_ms - 5000.0).abs() < f64::EPSILON && dialog.navigating());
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
        let renderer = &mut dialog.surface.renderer;
        dialog.editor.input.keyboard_focus =
            renderer.focus_matching(&mut dialog.editor, |a| matches!(a, Action::Swatch(0, 0)))?;
        dialog.group_key(VK_LEFT)?;
        assert_eq!(
            dialog.editor.data.accent_color,
            crate::settings_editor::SWATCHES.last().unwrap().0
        );
        dialog.group_key(VK_RIGHT)?;
        assert_eq!(
            dialog.editor.data.accent_color,
            crate::settings_editor::SWATCHES[0].0
        );
        dialog.editor.edit(Action::Page(Section::AiUsage), 0.0);
        dialog.paint(false)?;
        let renderer = &mut dialog.surface.renderer;
        dialog.editor.input.keyboard_focus = renderer.focus_matching(&mut dialog.editor, |a| {
            matches!(a, Action::Choose(_, false))
        })?;
        let changed = dialog.group_key(VK_DOWN)?;
        assert!(changed.is_some());
        assert!(dialog.editor.data.ai_usage_claude_first);
        assert!(dialog.find_matching_hit_y(Action::ResetUsage).is_some());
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
        assert_eq!(dialog.cursor_at((115.0, 54.0)), CursorKind::IBeam);
        assert_eq!(dialog.cursor_at((823.0, 54.0)), CursorKind::Hand);
        assert_eq!(dialog.cursor_at((450.0, 50.0)), CursorKind::Arrow);
        dialog.pointer.priority_drag = Some((List::Tabs, 0));
        assert_eq!(dialog.cursor_at((450.0, 50.0)), CursorKind::SizeNs);
        dialog.pointer.priority_drag = None;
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
        dialog.surface.renderer.reduced_motion = false;
        dialog.animate_navigation(3000.0)?;
        dialog.animate_navigation(4000.0)?;
        dialog
            .surface
            .renderer
            .apply_search(&mut dialog.editor, "bluetooth".into())?;
        dialog.paint(false)?;
        dialog.animate_navigation(6000.0)?;
        dialog.editor.section = Section::Privacy;
        assert!(matches!(dialog.clear_search()?, Effect::Paint));
        dialog.paint(false)?;
        assert!(!dialog.editor.searching());
        assert!(dialog.surface.renderer.turning_page());
        assert!(dialog.surface.renderer.navigation.moving());
        assert_eq!(
            dialog.surface.renderer.navigation.selected,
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
                vnotch_core::platform::round_to_i32_ties_even(v * self.dialog.surface.scale)
            };
            let msg = MSG {
                hwnd: self.dialog.hwnd,
                message,
                wParam: w_param,
                lParam: isize::try_from((px(dip.1) << 16) | px(dip.0))?,
                ..Default::default()
            };
            let effect = self.dialog.event(&msg, &self.store, &self.view)?;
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
        h.dialog.pointer.selecting_query = true;
        h.dialog.pointer.pressed = Some([0.0; 4]);
        h.dialog.pointer.click_streak.register((50.0, 50.0), false);
        assert!(matches!(
            h.send(WM_KILLFOCUS, 0, (0.0, 0.0))?,
            Effect::Paint
        ));
        assert!(!h.dialog.timers.window_focused && !h.dialog.surface.renderer.caret_visible);
        assert!(!h.dialog.pointer.selecting_query && h.dialog.pointer.pressed.is_none());
        assert_eq!(h.dialog.pointer.click_streak.count, 0);
        assert!(matches!(
            h.send(FOCUS_GAINED, 0, (0.0, 0.0))?,
            Effect::Paint
        ));
        assert!(h.dialog.timers.window_focused && h.dialog.surface.renderer.caret_visible);

        h.dialog.open_history();
        let rows: Vec<String> = (1..=25)
            .map(|n| format!(r#"{{"tag_name":"v1.0.{n}"}}"#))
            .collect();
        let json = format!("[{}]", rows.join(","));
        h.dialog
            .surface
            .renderer
            .seed_history_entries(json.as_bytes(), (false, false))?;
        h.dialog.paint(false)?;
        assert!(
            h.dialog
                .surface
                .renderer
                .history_scrollbar_press((366.0, 188.0))
        );
        assert!(h.dialog.surface.renderer.history_dragging_scrollbar());
        assert!(matches!(
            h.send(WM_KILLFOCUS, 0, (0.0, 0.0))?,
            Effect::Paint
        ));
        assert!(!h.dialog.surface.renderer.history_dragging_scrollbar());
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
        assert!(h.dialog.pointer.composing);
        // SAFETY: Queries the thread-owned test HWND's IME composition form and releases it.
        unsafe {
            let himc = ImmGetContext(h.dialog.hwnd);
            if !himc.is_null() {
                let mut form = CompositionForm {
                    style: 0,
                    current_pos: POINT::default(),
                    area: RECT::default(),
                };
                if ImmGetCompositionWindow(himc, &raw mut form) != 0 {
                    assert_eq!(form.style, CFS_POINT);
                    assert!(form.current_pos.x > 0 && form.current_pos.y > 0);
                }
                ImmReleaseContext(h.dialog.hwnd, himc);
            }
        }
        for ctrl in [1, 3, 8, 13, 22, 24, 25, 26, 27, 127] {
            assert!(matches!(h.send(WM_CHAR, ctrl, (0.0, 0.0))?, Effect::None));
        }
        assert_eq!(h.dialog.editor.search_input(), "abc");
        let unit = usize::from('東'.encode_utf16(&mut [0; 2])[0]);
        assert!(matches!(h.send(WM_CHAR, unit, (0.0, 0.0))?, Effect::Paint));
        assert_eq!(h.dialog.editor.search_input(), "abc東");
        h.send(WM_LBUTTONDOWN, 0, (70.0, 54.0))?;
        h.send(WM_LBUTTONUP, 0, (70.0, 54.0))?;
        assert!(!h.dialog.pointer.composing && h.dialog.pointer.high_surrogate.is_none());
        Ok(())
    }

    #[test]
    fn escape_priority_cancels_changelog_drag_empty_search_and_color_drafts() -> Result<()> {
        let mut h = TestHarness::new("EscOrder", Section::Updates)?;
        h.dialog.open_history();
        let rows: Vec<String> = (1..=25)
            .map(|n| format!(r#"{{"tag_name":"v1.0.{n}"}}"#))
            .collect();
        let json = format!("[{}]", rows.join(","));
        h.dialog
            .surface
            .renderer
            .seed_history_entries(json.as_bytes(), (false, false))?;
        h.dialog.paint(false)?;
        assert!(
            h.dialog
                .surface
                .renderer
                .history_scrollbar_press((366.0, 188.0))
        );
        assert!(matches!(h.send(WM_CHAR, 27, (0.0, 0.0))?, Effect::Paint));
        assert!(!h.dialog.surface.renderer.history_dragging_scrollbar());
        assert!(h.dialog.surface.renderer.history_open());
        h.dialog.editor.edit(Action::Search, 0.0);
        assert!(matches!(h.send(WM_CHAR, 27, (0.0, 0.0))?, Effect::Paint));
        assert!(!h.dialog.editor.input.search && h.dialog.surface.renderer.history_open());
        assert!(matches!(h.send(WM_CHAR, 27, (0.0, 0.0))?, Effect::Paint));
        assert!(!h.dialog.surface.renderer.history_open());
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
        h.dialog.surface.renderer.reduced_motion = true;
        h.dialog.open_history();
        h.dialog.surface.renderer.seed_history_entries(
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
            h.dialog.surface.renderer.history_focused_hit(),
            Some(HistoryHit::Back)
        );
        let link = HistoryHit::Link("https://example.org".into());
        for expected in [Some(HistoryHit::Version(0)), Some(link.clone()), None] {
            h.dialog.tab_focus_with(&h.store, false)?;
            assert_eq!(h.dialog.surface.renderer.history_focused_hit(), expected);
        }
        assert!(h.dialog.editor.input.keyboard_focus.is_some());
        for expected in [
            Some(link.clone()),
            Some(HistoryHit::Version(0)),
            Some(HistoryHit::Back),
            None,
        ] {
            h.dialog.tab_focus_with(&h.store, true)?;
            assert_eq!(h.dialog.surface.renderer.history_focused_hit(), expected);
        }
        assert!(h.dialog.editor.input.keyboard_focus.is_some());
        h.dialog.tab_focus_with(&h.store, false)?;
        assert_eq!(
            h.dialog.surface.renderer.history_focused_hit(),
            Some(HistoryHit::Back)
        );
        h.send(WM_RBUTTONUP, 0, (70.0, 54.0))?;
        assert!(
            h.dialog.editor.input.search
                && h.dialog.surface.renderer.history_focused_hit().is_none()
        );
        h.dialog.tab_focus_with(&h.store, true)?;
        assert_eq!(h.dialog.surface.renderer.history_focused_hit(), Some(link));
        Ok(())
    }

    #[test]
    fn mouse_selection_after_keyboard_navigation_resets_click_streak_and_syncs_caret() -> Result<()>
    {
        let mut h = TestHarness::new("MouseAfterKey", Section::Appearance)?;
        h.send(WM_LBUTTONDOWN, 0, (95.0, 54.0))?;
        h.send(WM_LBUTTONUP, 0, (95.0, 54.0))?;
        for ch in "hello world".bytes() {
            h.send(WM_CHAR, usize::from(ch), (0.0, 0.0))?;
        }
        h.send(WM_LBUTTONDOWN, 0, (95.0, 54.0))?;
        h.send(WM_LBUTTONUP, 0, (95.0, 54.0))?;
        assert_eq!(h.dialog.pointer.click_streak.count, 1);
        h.send(WM_KEYDOWN, usize::from(VK_LEFT), (0.0, 0.0))?;
        assert_eq!(h.dialog.pointer.click_streak.count, 0);
        h.dialog.surface.renderer.caret_visible = false;
        h.send(WM_LBUTTONDOWN, 0, (95.0, 54.0))?;
        h.send(WM_LBUTTONUP, 0, (95.0, 54.0))?;
        assert!(h.dialog.editor.selected_query().is_empty());
        assert!(h.dialog.surface.renderer.caret_visible);
        h.dialog.text_key_with(VK_LEFT, (true, true))?;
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
        h.dialog.text_key_with(VK_LEFT, (true, true))?;
        assert_eq!(h.dialog.editor.selected_query(), "gamma");
        h.dialog.text_key_with(VK_LEFT, (true, false))?;
        assert!(h.dialog.editor.selected_query().is_empty() && h.dialog.editor.query_caret() == 6);
        h.dialog.text_key_with(VK_END, (false, true))?;
        assert_eq!(h.dialog.editor.selected_query(), "beta gamma");
        h.dialog.text_key_with(VK_HOME, (true, true))?;
        assert_eq!(h.dialog.editor.selected_query(), "alpha ");
        h.dialog.text_key_with(VK_RIGHT, (false, false))?;
        assert!(h.dialog.editor.selected_query().is_empty() && h.dialog.editor.query_caret() == 6);
        Ok(())
    }

    #[test]
    fn modified_arrow_keys_do_not_mutate_non_text_controls_or_changelog() -> Result<()> {
        use crate::tray::Modifiers;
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
            .surface
            .renderer
            .focus_matching(&mut h.dialog.editor, |a| matches!(a, Action::Swatch(0, 0)))?;
        for mods in [shift, ctrl, both] {
            assert!(h.dialog.focus_key_with(VK_RIGHT, &h.store, mods)?.is_none());
            assert_eq!(h.dialog.editor.data.accent_color, "default");
        }
        assert!(
            h.dialog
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
                h.dialog.choice_key_with(VK_DOWN, mods),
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
        h.dialog.open_history();
        h.dialog.surface.renderer.seed_history_entries(
            br#"[{"tag_name":"v2.0.0"},{"tag_name":"v1.0.0"}]"#,
            (false, false),
        )?;
        h.dialog.paint(false)?;
        for mods in [shift, ctrl, both] {
            assert!(matches!(
                h.dialog.history_nav_key(VK_DOWN, mods),
                Effect::None
            ));
        }
        assert!(matches!(
            h.dialog.history_nav_key(VK_DOWN, plain),
            Effect::Paint
        ));
        Ok(())
    }

    #[test]
    fn cursor_at_preserves_shell_cursors_outside_changelog_pane() -> Result<()> {
        let mut h = TestHarness::new("ChangelogCursor", Section::Updates)?;
        h.dialog.surface.renderer.reduced_motion = true;
        h.dialog.open_history();
        h.dialog.paint(false)?;
        assert_eq!(h.dialog.cursor_at((115.0, 54.0)), CursorKind::IBeam);
        assert_eq!(h.dialog.cursor_at((823.0, 54.0)), CursorKind::Hand);
        assert_eq!(h.dialog.cursor_at((110.0, 120.0)), CursorKind::Hand);
        assert_eq!(h.dialog.cursor_at((400.0, 300.0)), CursorKind::Arrow);
        Ok(())
    }

    #[test]
    fn keyboard_dropdown_open_snaps_while_mouse_open_animates() -> Result<()> {
        let mut h = TestHarness::new("DropdownOpen", Section::System)?;
        h.dialog.surface.renderer.reduced_motion = false;
        let rect = h
            .dialog
            .surface
            .renderer
            .content_rect(|a| matches!(a, Action::Dropdown(Choice::Language)))
            .ok_or("language dropdown")?;
        h.dialog.editor.input.keyboard_focus = Some(rect);
        let effect = h.dialog.focus_key(VK_F4, &h.store)?;
        assert!(matches!(effect, Some(Effect::Paint)));
        h.dialog.paint(false)?;
        assert!(!h.dialog.surface.renderer.dropdown_moving());
        h.dialog.editor.input.dropdown = None;
        h.dialog.paint(false)?;
        let center = (rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5);
        let _ = h.dialog.press((center, false), &h.store)?;
        h.dialog.paint(false)?;
        assert!(h.dialog.surface.renderer.dropdown_moving());
        Ok(())
    }

    #[test]
    fn shadow_fade_defers_across_lbutton_and_exitsizemove() -> Result<()> {
        let mut h = TestHarness::new("ShadowDefer", Section::Appearance)?;
        h.dialog.surface.renderer.reduced_motion = false;
        for release in [WM_LBUTTONUP, WM_EXITSIZEMOVE] {
            h.dialog
                .surface
                .renderer
                .open_from([0.0, -100.0, 230.0, 32.0])?;
            h.dialog.paint(false)?;
            h.send(WM_LBUTTONDOWN, 0, (440.0, 5.0))?;
            h.dialog
                .surface
                .renderer
                .advance_entrance(&h.dialog.editor, 0.70)?;
            assert!(!h.dialog.surface.renderer.shadow_moving());
            h.send(release, 0, (440.0, 5.0))?;
            assert!(h.dialog.surface.renderer.shadow_moving());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CursorKind {
    #[default]
    Arrow,
    Hand,
    IBeam,
    SizeNs,
}

thread_local! {
    static SETTINGS_HWND: Cell<isize> = const { Cell::new(0) };
    static SETTINGS_CURSOR: Cell<CursorKind> = const { Cell::new(CursorKind::Arrow) };
}

fn cursor_resource(kind: CursorKind) -> *const u16 {
    match kind {
        CursorKind::Arrow => IDC_ARROW,
        CursorKind::Hand => IDC_HAND,
        CursorKind::IBeam => IDC_IBEAM,
        CursorKind::SizeNs => IDC_SIZENS,
    }
}

fn apply_settings_cursor() {
    // SAFETY: Loads a standard system cursor and applies it on the owning UI thread.
    unsafe {
        SetCursor(LoadCursorW(
            ptr::null_mut(),
            cursor_resource(SETTINGS_CURSOR.get()),
        ));
    }
}

pub(super) fn active_hwnd() -> HWND {
    let raw = SETTINGS_HWND.get();
    if raw == 0 {
        return ptr::null_mut();
    }
    let hwnd = raw as HWND;
    // SAFETY: Queries state of the UI-thread Settings HWND stored by this module.
    unsafe {
        if IsWindow(hwnd) != 0 && IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 {
            hwnd
        } else {
            ptr::null_mut()
        }
    }
}

const fn forward_sync_event(msg: u32) -> Option<u32> {
    match msg {
        WM_IME_STARTCOMPOSITION => Some(IME_START),
        WM_IME_ENDCOMPOSITION => Some(IME_END),
        WM_SETFOCUS => Some(FOCUS_GAINED),
        WM_KILLFOCUS => Some(IME_RESET),
        WM_EXITSIZEMOVE => Some(SIZE_MOVE_END),
        _ => None,
    }
}

unsafe fn apply_dpi_rect(hwnd: HWND, msg: u32, l: LPARAM) {
    if msg != WM_DPICHANGED || l == 0 {
        return;
    }
    let suggested = l as *const RECT;
    // SAFETY: Win32 guarantees WM_DPICHANGED lParam points to a valid suggested RECT during this callback.
    let rect = unsafe { *suggested };
    // SAFETY: hwnd is the live top-level popup receiving WM_DPICHANGED on its UI thread.
    unsafe {
        SetWindowPos(
            hwnd,
            ptr::null_mut(),
            rect.left,
            rect.top,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Send no borrowed data to the outer loop, including on synchronous WM_CLOSE.
    unsafe {
        let [l0, l1, ..] = l.to_le_bytes();
        if let Some(event) = forward_sync_event(msg) {
            PostMessageW(hwnd, event, 0, 0);
            return DefWindowProcW(hwnd, msg, w, l);
        }
        apply_dpi_rect(hwnd, msg, l);
        let forward = match msg {
            WM_SETCURSOR
                if hwnd as isize == SETTINGS_HWND.get()
                    && u32::from(u16::from_le_bytes([l0, l1])) == HTCLIENT =>
            {
                apply_settings_cursor();
                return 1;
            }
            WM_IME_CHAR => {
                // A committed UTF-16 unit can arrive synchronously, outside the message loop.
                // Queue it once so selection, surrogate handling and search debounce all apply.
                PostMessageW(hwnd, WM_CHAR, w, l);
                return 0;
            }
            WM_CLOSE => CANCEL,
            WM_CAPTURECHANGED => RELEASE,
            WM_DEVICECHANGE if w == DBT_DEVNODES_CHANGED as usize => DEVICES_CHANGED,
            WM_DPICHANGED | WM_DISPLAYCHANGE => REPOSITION,
            WM_SETTINGCHANGE if w == SPI_SETWORKAREA as usize => REPOSITION,
            _ => return DefWindowProcW(hwnd, msg, w, l),
        };
        PostMessageW(hwnd, forward, usize::from(msg == WM_DISPLAYCHANGE), 0);
        0
    }
}

struct BackgroundPress {
    drag: bool,
    repaint: bool,
}

fn settings_confirmation(
    action: Action,
    data: &NotchSettings,
    locale: &vnotch_core::i18n::LocaleService,
    reduced: bool,
) -> Option<crate::dialogs::Confirmation> {
    use crate::dialogs::{Confirmation, Options};
    let mut options = Options::default();
    let message = match action {
        Action::Reset => {
            options.title = locale.get("settings.reset.title");
            options.danger = true;
            "settings.reset.confirm"
        }
        Action::UltimateGpu if !data.liquid_glass.use_ultimate_gpu => {
            options.title = locale.get("settings.glass.ultimateGpu.title");
            "settings.glass.ultimateGpu.confirm"
        }
        Action::Canvas if !(data.enable_spotify_canvas && data.allow_online_canvas) => {
            options.title = locale.get("settings.enableSpotifyCanvas");
            options.badge = locale.get("settings.badge.experimental");
            options.detail = "https://www.spotify.com/us/legal/user-guidelines/".into();
            "settings.enableSpotifyCanvas.hint"
        }
        _ => return None,
    };
    Some(
        Confirmation::new(locale, &locale.get(message), options, reduced)
            .with_fps(super::frame_clock::dialog_fps(data, None)),
    )
}

fn background_press(entry: &mut Option<crate::settings_editor::Entry>, y: f64) -> BackgroundPress {
    let repaint = entry.take().is_some();
    BackgroundPress {
        drag: (18.0..=692.4).contains(&y),
        repaint,
    }
}

fn text_menu_label(locale: &vnotch_core::i18n::LocaleService, key: &str, fallback: &str) -> String {
    let value = locale.get(key);
    if value.is_empty() || value == key {
        fallback.to_owned()
    } else {
        value
    }
}

fn text_menu_items(
    locale: &vnotch_core::i18n::LocaleService,
    (can_undo, can_redo): (bool, bool),
    (masked, has_sel, has_text): (bool, bool, bool),
) -> [(usize, String, bool); 8] {
    [
        (1, text_menu_label(locale, "common.undo", "Undo"), can_undo),
        (2, text_menu_label(locale, "common.redo", "Redo"), can_redo),
        (0, String::new(), false),
        (
            3,
            text_menu_label(locale, "common.cut", "Cut"),
            !masked && has_sel,
        ),
        (
            4,
            text_menu_label(locale, "spotlight.copy", "Copy"),
            !masked && has_sel,
        ),
        (5, text_menu_label(locale, "spotlight.paste", "Paste"), true),
        (0, String::new(), false),
        (
            6,
            text_menu_label(locale, "spotlight.selectAll", "Select All"),
            has_text,
        ),
    ]
}

pub(super) fn bounds(hwnd: HWND) -> io::Result<RECT> {
    let mut rect = RECT::default();
    // SAFETY: The UI thread owns both HWNDs and the RECT is stack allocated.
    if unsafe { GetWindowRect(hwnd, &raw mut rect) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(rect)
}

pub(super) fn monitor_work(rect: RECT) -> Result<RECT> {
    super::power_win32::work_area(POINT {
        x: rect.left.midpoint(rect.right),
        y: rect.top.midpoint(rect.bottom),
    })
}

pub(super) fn placement(work: RECT, size: SIZE, current: Option<POINT>) -> POINT {
    let right = (work.right - size.cx).max(work.left);
    let bottom = (work.bottom - size.cy).max(work.top);
    current.map_or_else(
        || POINT {
            x: work.left + (right - work.left) / 2,
            y: work.top + (bottom - work.top) / 2,
        },
        |point| POINT {
            x: point.x.clamp(work.left, right),
            y: point.y.clamp(work.top, bottom),
        },
    )
}

fn fit_dpi(dpi: u32, work: RECT) -> Result<u32> {
    // Keep the footer reachable on shorter monitors. Input and rasterization
    // both use this scale, including after moving to a different DPI.
    let width = f64::from(work.right - work.left) / SettingsView::WIDTH;
    let height = f64::from(work.bottom - work.top) / SettingsView::HEIGHT;
    let limit = vnotch_core::platform::round_to_i32_ties_even((96.0 * width.min(height)).floor());
    Ok(dpi.min(u32::try_from(limit.max(1))?))
}

fn create(owner: HWND, center: POINT) -> io::Result<HWND> {
    let hwnd = create_popup(owner, center, false)?;
    crate::shell_icon_cache::apply_window_icon(hwnd.cast());
    Ok(hwnd)
}

fn popup_class(inspector: bool) -> io::Result<(WNDCLASSW, *const u16)> {
    let (name, title) = if inspector {
        (
            w!("VNotchNativeInspector"),
            w!("V-Notch Performance Inspector"),
        )
    } else {
        (w!("VNotchNativeSettings"), w!("V-Notch Settings"))
    };
    // SAFETY: All class strings are static. The owning popup outlives this window.
    unsafe {
        let class = WNDCLASSW {
            style: windows_sys::Win32::UI::WindowsAndMessaging::CS_DBLCLKS,
            hInstance: GetModuleHandleW(ptr::null()),
            lpfnWndProc: Some(procedure),
            hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
            lpszClassName: name,
            ..Default::default()
        };
        if RegisterClassW(&raw const class) == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(1410) {
                return Err(error);
            }
        }
        Ok((class, title))
    }
}

pub(super) fn create_popup(owner: HWND, center: POINT, inspector: bool) -> io::Result<HWND> {
    let (class, title) = popup_class(inspector)?;
    let ex_style = WS_EX_LAYERED | WS_EX_TOOLWINDOW | if inspector { WS_EX_NOACTIVATE } else { 0 };
    // SAFETY: The registered class and title use static strings. The owner outlives the popup.
    unsafe {
        let hwnd = CreateWindowExW(
            ex_style,
            class.lpszClassName,
            title,
            WS_POPUP,
            center.x,
            center.y,
            1,
            1,
            owner,
            ptr::null_mut(),
            class.hInstance,
            ptr::null(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(hwnd)
    }
}

fn surface(hwnd: HWND, work: RECT) -> Result<Surface<SettingsView>> {
    // SAFETY: Created by create on this thread.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let dpi = fit_dpi(dpi, work)?;
    let renderer = SettingsView::new(dpi)?;
    let size = SIZE {
        cx: i32::try_from(renderer.image.width())?,
        cy: i32::try_from(renderer.image.height())?,
    };
    Surface::allocate_surface(renderer, size, dpi)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

struct CustomJob {
    reply: crossbeam_channel::Receiver<std::result::Result<CustomList, &'static str>>,
    removed: Option<String>,
}

struct UsageOutcome {
    snapshot: Option<vnotch_rust::sys::m05::ai_usage::AiUsageCombinedSnapshot>,
    bridge: vnotch_core::ai_usage::ClaudeBridgeSetupStatus,
    has_codex: bool,
    feedback: Option<&'static str>,
}

type UsageResult = std::result::Result<UsageOutcome, vnotch_core::VnCoreError>;

#[derive(Clone, Copy)]
enum UsageJob {
    Inspect,
    Refresh,
    Connect,
    Disconnect,
}

#[derive(Default)]
struct ClickStreak {
    count: u8,
    at: Option<std::time::Instant>,
    pos: (f64, f64),
}

impl ClickStreak {
    fn register(&mut self, pos: (f64, f64), dblclk: bool) -> u8 {
        let now = std::time::Instant::now();
        let near = self.at.is_some_and(|t| t.elapsed().as_millis() <= 500)
            && (pos.0 - self.pos.0).hypot(pos.1 - self.pos.1) <= 4.0;
        self.count = if near {
            (self.count % 3) + 1
        } else if dblclk {
            2
        } else {
            1
        };
        self.at = Some(now);
        self.pos = pos;
        self.count
    }
}

#[derive(Default)]
struct PointerState {
    popup_drag: Option<(f64, f64, f64)>,
    choice_prefix: String,
    choice_typed_at: Option<std::time::Instant>,
    selecting_query: bool,
    selecting_entry: Option<crate::canvas::Rect>,
    click_streak: ClickStreak,
    high_surrogate: Option<u16>,
    composing: bool,
    pressed: Option<crate::canvas::Rect>,
    pressed_history: Option<HistoryHit>,
    hovered_update: Option<usize>,
    history_focus: bool,
    priority_drag: Option<(List, usize)>,
    priority_focus: Option<(List, usize)>,
}

#[derive(Default)]
struct UsageState {
    watching_usage: bool,
    usage_job: Option<crossbeam_channel::Receiver<UsageResult>>,
    usage_checked: bool,
    checked_codex_exe: String,
}

struct DeviceDiscovery {
    rx: crossbeam_channel::Receiver<crate::devices::Devices>,
    stale: bool,
}

#[derive(Default)]
struct LoadedFlags {
    search: bool,
    presets: bool,
    custom: bool,
}

#[derive(Default)]
struct DialogJobs {
    announcements: Option<crate::settings::Announcements>,
    loaded: LoadedFlags,
    preset_query: Option<(crate::settings::Saved, Box<NotchSettings>)>,
    transfer: Option<Transferred>,
    cleanup: Option<(Cleanup, Cleaned)>,
    clearing_history: bool,
    model: Option<Job>,
    model_tick: Option<(std::time::Instant, u64)>,
    custom_job: Option<CustomJob>,
    inspected: Option<String>,
    watched_model: String,
    hardware: Option<crossbeam_channel::Receiver<(f64, f64, usize)>>,
    devices: Option<DeviceDiscovery>,
    batteries: Option<
        crossbeam_channel::Receiver<std::result::Result<BatteryList, vnotch_core::VnCoreError>>,
    >,
}

struct TimersState {
    star_active: bool,
    star_tick: Option<std::time::Instant>,
    caret_active: bool,
    window_focused: bool,
}

impl Default for TimersState {
    fn default() -> Self {
        Self {
            star_active: false,
            star_tick: None,
            caret_active: false,
            window_focused: true,
        }
    }
}

#[derive(Clone, Copy)]
struct MotionState {
    active: bool,
    scrolling: bool,
}

fn is_blocked_while_closing(message: u32) -> bool {
    matches!(
        message,
        CANCEL
            | RELEASE
            | DEVICES_CHANGED
            | REPOSITION
            | IME_START
            | IME_END
            | IME_RESET
            | FOCUS_GAINED
            | WM_CLOSE
            | WM_TIMER
            | WM_LBUTTONDOWN
            | windows_sys::Win32::UI::WindowsAndMessaging::WM_LBUTTONDBLCLK
            | WM_LBUTTONUP
            | WM_RBUTTONUP
            | WM_CONTEXTMENU
            | WM_MOUSEMOVE
            | WM_MOUSEWHEEL
            | super::WM_MOUSELEAVE
            | WM_KEYDOWN
            | windows_sys::Win32::UI::WindowsAndMessaging::WM_SYSKEYDOWN
            | WM_CHAR
            | WM_IME_CHAR
            | WM_IME_STARTCOMPOSITION
            | WM_IME_ENDCOMPOSITION
    )
}

pub(super) struct Dialog {
    pub hwnd: HWND,
    pub editor: Editor,
    surface: Surface<SettingsView>,
    nav_frame_ms: f64,
    pointer: PointerState,
    probe: bool,
    closing: bool,
    close_origin: POINT,
    usage_state: UsageState,
    timers: TimersState,
    jobs: DialogJobs,
}

impl Drop for Dialog {
    fn drop(&mut self) {
        if SETTINGS_HWND.get() == self.hwnd as isize {
            SETTINGS_HWND.set(0);
            SETTINGS_CURSOR.set(CursorKind::Arrow);
        }
        // SAFETY: This thread owns both the window and its timer. DestroyWindow also stops the timer.
        unsafe {
            if IsWindow(self.hwnd) != 0 {
                DestroyWindow(self.hwnd);
            }
        }
    }
}

enum Effect {
    None,
    CanvasSaved,
    Usage(UsageJob),
    Update(super::update_win32::Request),
    ClearHistory,
    TranslationPreview,
    RemoveModel,
    CustomSelectionReset,
    ModelChanged,
    Dropdown,
    Paint,
    Preview,
    Saved { close: bool, restart: bool },
    Close,
}

impl Dialog {
    fn new(
        owner: HWND,
        view: &super::MainView,
        (section, hotkey_error): (Section, Option<&'static str>),
        probe: bool,
    ) -> Result<Self> {
        let data = &view.settings;
        let work = monitor_work(bounds(owner)?)?;
        let hwnd = create(owner, placement(work, SIZE::default(), None))?;
        let surface = surface(hwnd, work).inspect_err(|_| {
            // SAFETY: The newly created HWND has not been handed to Dialog yet.
            unsafe { DestroyWindow(hwnd) };
        })?;
        let mut dialog = Self {
            hwnd,
            surface,
            nav_frame_ms: 0.0,
            pointer: PointerState::default(),
            editor: Editor::new(data, section),
            probe,
            closing: false,
            close_origin: POINT::default(),
            usage_state: UsageState::default(),
            timers: TimersState::default(),
            jobs: DialogJobs {
                watched_model: data.translation_model_id.clone(),
                ..DialogJobs::default()
            },
        };
        SETTINGS_HWND.set(hwnd as isize);
        SETTINGS_CURSOR.set(CursorKind::Arrow);
        dialog.finish_open(work, view, (section, hotkey_error))?;
        Ok(dialog)
    }

    fn finish_open(
        &mut self,
        work: RECT,
        view: &super::MainView,
        (section, hotkey_error): (Section, Option<&'static str>),
    ) -> Result<()> {
        let data = &view.settings;
        self.editor.notices.hotkey_error = hotkey_error;
        if data.invisible_mode {
            super::apply_visibility(self.hwnd, true);
        }
        self.start_entrance(work, view)?;
        if !self.probe {
            self.seed_usage(view);
            self.ensure_section_data(section, None)?;
        }
        self.paint(true)?;
        if !self.probe
            && !data.enable_local_only_mode
            && let Err(error) = self.start_announcements()
        {
            crate::media::report(format_args!("Starting discussion notices: {error}"));
        }
        Ok(())
    }

    fn ensure_section_data(
        &mut self,
        section: Section,
        store: Option<&crate::settings::Preferences>,
    ) -> Result<()> {
        if self.probe {
            return Ok(());
        }
        match section {
            Section::Devices if self.editor.devices.displays.is_empty() => self.discover()?,
            Section::Translation => self.detect_hardware()?,
            Section::Performance => {
                if let Some(store) = store {
                    self.load_presets(store)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn load_presets(&mut self, store: &crate::settings::Preferences) -> Result<()> {
        if self.probe || self.jobs.loaded.presets || self.jobs.preset_query.is_some() {
            return Ok(());
        }
        let reply = store.preset(&self.editor.data, None)?;
        // SAFETY: This dialog owns PRESET_LOAD until the worker responds or the window closes.
        if unsafe { SetTimer(self.hwnd, PRESET_LOAD, 30, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.jobs.preset_query = Some((reply, Box::new(self.editor.data.clone_clean())));
        Ok(())
    }

    fn poll_presets(&mut self) -> Effect {
        use crossbeam_channel::TryRecvError;
        let Some((reply, requested)) = &self.jobs.preset_query else {
            return Effect::None;
        };
        let profile = match reply.try_recv() {
            Err(TryRecvError::Empty) => return Effect::None,
            Ok(Ok(profile)) => profile,
            Ok(Err(error)) => {
                crate::media::report(format_args!("Loading performance presets: {error}"));
                None
            }
            Err(error) => {
                crate::media::report(format_args!("Performance preset worker: {error}"));
                None
            }
        };
        let draft_changed = !requested.value_equals(&self.editor.data);
        self.jobs.preset_query = None;
        // SAFETY: Only this dialog owns the PRESET_LOAD timer.
        unsafe { KillTimer(self.hwnd, PRESET_LOAD) };
        if !self.jobs.loaded.presets
            && let Some(mut profile) = profile
        {
            // A late discovery reply may supply backup details, but its selection
            // was computed before edits made while opening Performance.
            if draft_changed {
                profile.state.active_selection = self.editor.active_preset;
            }
            self.jobs.loaded.presets = true;
            self.editor.load_profile(*profile);
            return Effect::Paint;
        }
        Effect::None
    }

    fn start_announcements(&mut self) -> Result<()> {
        let receiver = crate::settings::load_announcements()?;
        // SAFETY: This dialog owns the polling timer until completion or destruction.
        if unsafe { SetTimer(self.hwnd, ANNOUNCEMENTS, 100, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.jobs.announcements = Some(receiver);
        Ok(())
    }

    fn stop_announcements(&mut self) {
        if self.jobs.announcements.take().is_some() {
            // SAFETY: Only the thread owning this dialog manipulates its timers.
            unsafe { KillTimer(self.hwnd, ANNOUNCEMENTS) };
        }
    }

    fn poll_announcements(&mut self) -> Effect {
        use crossbeam_channel::TryRecvError;
        if self.probe || self.editor.data.enable_local_only_mode {
            self.stop_announcements();
            return Effect::None;
        }
        let Some(receiver) = &self.jobs.announcements else {
            return Effect::None;
        };
        match receiver.try_recv() {
            Err(TryRecvError::Empty) => return Effect::None,
            Err(TryRecvError::Disconnected) => {
                crate::media::report(format_args!("Discussion worker disconnected"));
            }
            Ok(Err(error)) => {
                crate::media::report(format_args!("Reading discussion notices: {error}"));
            }
            Ok(Ok(items)) => self.editor.set_announcements(items),
        }
        self.stop_announcements();
        if self.editor.current_announcement().is_some() {
            Effect::Paint
        } else {
            Effect::None
        }
    }

    fn notch_rect(&self, origin: POINT, view: &super::MainView) -> crate::canvas::Rect {
        let hit = super::HIT_AREA.get();
        let scale = self.surface.scale;
        let (width, height, _) = crate::motion::Frame::initial_bounds(view.island, &view.settings);
        let center = f64::midpoint(f64::from(hit.left), f64::from(hit.right));
        [
            (center - f64::from(origin.x)) / scale - SettingsView::WIDTH / 2.0,
            (f64::from(hit.top) - f64::from(origin.y)) / scale,
            width,
            height,
        ]
    }

    fn start_entrance(&mut self, work: RECT, view: &super::MainView) -> Result<()> {
        let position = placement(work, self.surface.size, None);
        self.surface.renderer.reduced_motion = super::reduce_motion(view);
        let notch = self.notch_rect(position, view);
        self.surface.renderer.open_from(notch)
    }

    fn run_usage(
        action: UsageJob,
        host: Option<&vnotch_rust::sys::m05::ai_usage::AiUsageMonitorHost>,
        codex_exe: &str,
    ) -> UsageResult {
        use vnotch_core::ai_usage::ClaudeBridgeSetup;
        use vnotch_rust::sys::m05::ai_usage::{
            find_codex_executable, inspect_claude_bridge, install_claude_bridge,
            uninstall_claude_bridge,
        };
        let feedback = match action {
            UsageJob::Connect => Some(match install_claude_bridge()? {
                ClaudeBridgeSetup::ExistingStatusLine => "aiUsage.setupConflict",
                _ => "aiUsage.setupDone",
            }),
            UsageJob::Disconnect => {
                uninstall_claude_bridge()?;
                Some("aiUsage.removed")
            }
            _ => None,
        };
        let snapshot = host
            .map(|monitor| monitor.refresh(matches!(action, UsageJob::Refresh)))
            .transpose()?;
        Ok(UsageOutcome {
            snapshot,
            bridge: inspect_claude_bridge(),
            has_codex: find_codex_executable(codex_exe).is_some(),
            feedback,
        })
    }

    fn start_usage(
        &mut self,
        action: UsageJob,
        host: Option<std::sync::Arc<vnotch_rust::sys::m05::ai_usage::AiUsageMonitorHost>>,
    ) -> Result<()> {
        if self.probe || self.usage_state.usage_job.is_some() {
            return Ok(());
        }
        // SAFETY: This timer belongs to the settings HWND and stops with its single reply.
        if unsafe { SetTimer(self.hwnd, USAGE_JOB, 100, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let codex_exe = self.editor.data.codex_usage_executable.clone();
        self.usage_state.checked_codex_exe.clone_from(&codex_exe);
        let (tx, rx) = crossbeam_channel::bounded(1);
        std::thread::Builder::new()
            .name("settings-usage".into())
            .spawn(move || {
                let result = Self::run_usage(action, host.as_deref(), &codex_exe);
                let _ = tx.send(result);
            })
            .inspect_err(|_| {
                // SAFETY: No worker will send a reply after spawn failure.
                unsafe { KillTimer(self.hwnd, USAGE_JOB) };
            })?;
        self.usage_state.usage_job = Some(rx);
        self.editor.accounts.usage_busy = true;
        Ok(())
    }

    fn poll_usage(&mut self) -> Effect {
        use crossbeam_channel::TryRecvError;
        let Some(reply) = &self.usage_state.usage_job else {
            return Effect::None;
        };
        match reply.try_recv() {
            Err(TryRecvError::Empty) => return Effect::None,
            Ok(Ok(outcome)) => {
                if let Some(snapshot) = &outcome.snapshot {
                    self.editor.update_usage(Some(snapshot));
                }
                self.editor.accounts.usage_bridge = outcome.bridge;
                self.editor.accounts.has_codex = outcome.has_codex;
                self.editor.accounts.usage_feedback = outcome.feedback;
            }
            Ok(Err(_)) | Err(TryRecvError::Disconnected) => {
                self.editor.accounts.usage_feedback = Some("aiUsage.error");
                crate::media::report(format_args!("AI usage settings operation failed"));
            }
        }
        // SAFETY: The settings HWND owns this timer.
        unsafe { KillTimer(self.hwnd, USAGE_JOB) };
        self.usage_state.usage_job = None;
        self.editor.accounts.usage_busy = false;
        Effect::Paint
    }

    fn seed_usage(&mut self, view: &super::MainView) -> bool {
        let snapshot = view
            .usage
            .as_deref()
            .map(vnotch_rust::sys::m05::ai_usage::AiUsageMonitorHost::snapshot);
        self.editor.update_usage(snapshot.as_ref())
    }

    fn refresh_usage(&mut self, view: &super::MainView) -> Result<()> {
        if self.seed_usage(view) {
            self.paint(false)?;
        }
        Ok(())
    }

    fn detect_hardware(&mut self) -> Result<()> {
        if self.jobs.hardware.is_some() || self.editor.hardware.is_some() {
            return Ok(());
        }
        let (tx, rx) = crossbeam_channel::bounded(1);
        std::thread::Builder::new()
            .name("translation-hardware".into())
            .spawn(move || {
                let _ = tx.send(crate::settings::translation_hardware());
            })?;
        // SAFETY: Owned by this dialog until the worker replies or the HWND closes.
        if unsafe { SetTimer(self.hwnd, HARDWARE, 50, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.jobs.hardware = Some(rx);
        Ok(())
    }

    fn poll_hardware(&mut self) -> Effect {
        let Some(rx) = &self.jobs.hardware else {
            return Effect::None;
        };
        match rx.try_recv() {
            Ok(info) => self.editor.hardware = Some(info),
            Err(crossbeam_channel::TryRecvError::Empty) => return Effect::None,
            Err(error) => crate::media::report(format_args!("Translation hardware: {error}")),
        }
        self.jobs.hardware = None;
        // SAFETY: No subsequent hardware reply is pending for this HWND.
        unsafe { KillTimer(self.hwnd, HARDWARE) };
        Effect::Paint
    }

    fn pick_model(&mut self) -> Result<Option<String>> {
        let Some(profile) = translation_models::selected(&self.editor.data) else {
            return Ok(None);
        };
        let first = profile
            .assets
            .first()
            .ok_or("Empty translation model manifest")?;
        let filter = format!("{}\0{}\0", profile.display_name, first.name);
        let Some(path) = self.pick_file(Transfer::Import, Some(&filter))? else {
            return Ok(None);
        };
        let path = std::path::Path::new(&path);
        if path
            .file_name()
            .is_none_or(|name| !name.eq_ignore_ascii_case(first.name))
        {
            self.editor.model.status = Some("translation.modelInvalid");
            return Ok(None);
        }
        Ok(Some(
            path.parent()
                .and_then(std::path::Path::to_str)
                .ok_or("Invalid model directory")?
                .to_string(),
        ))
    }

    fn start_custom(&mut self, operation: Custom, unload: Option<Unload>) -> Result<()> {
        if self.jobs.model.is_some() || self.jobs.custom_job.is_some() {
            return Ok(());
        }
        let (kind, removed) = match &operation {
            Custom::List => (Operation::Check, None),
            Custom::Import(..) => (Operation::Import, None),
            Custom::Remove(id) => (Operation::Remove, Some(id.clone())),
        };
        // SAFETY: This dialog serializes catalog changes and built-in model operations.
        if unsafe { SetTimer(self.hwnd, MODEL, 100, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let reply = translation_models::custom_models(operation, unload).inspect_err(|_| {
            // SAFETY: No operation owns this timer if the worker failed to start.
            unsafe { KillTimer(self.hwnd, MODEL) };
        })?;
        self.jobs.custom_job = Some(CustomJob { reply, removed });
        self.editor.model.operation = Some(kind);
        self.editor.model.stage = match kind {
            Operation::Import => ModelStage::Importing,
            Operation::Remove => ModelStage::Removing,
            _ => ModelStage::Idle,
        };
        self.editor.model.percent = 0;
        self.editor.model.downloaded_bytes = 0;
        self.editor.model.bytes_per_sec = 0.0;
        self.editor.model.status = None;
        Ok(())
    }

    fn import_custom(&mut self) -> Result<()> {
        use vnotch_core::translation::policy::PromptKind;
        if self.jobs.model.is_some() || self.jobs.custom_job.is_some() || self.probe {
            return Ok(());
        }
        let kind = match self.editor.model.prompt {
            1 => PromptKind::TranslateGemma,
            2 => PromptKind::Hunyuan,
            _ => PromptKind::General,
        };
        if let Some(path) = self.pick_file(Transfer::Import, Some("GGUF\0*.gguf\0"))? {
            self.start_custom(Custom::Import(path.into(), kind), None)?;
        }
        Ok(())
    }

    fn replace_custom_models(&mut self, models: CustomList) -> Option<String> {
        // An import publishes one new directory atomically. A concurrent import in a
        // second instance must never cause us to select an unrelated model.
        let mut additions = models
            .keys()
            .filter(|id| !self.editor.model.custom.contains_key(*id));
        let imported = additions
            .next()
            .cloned()
            .filter(|_| additions.next().is_none());
        self.editor.model.custom = models;
        if self
            .editor
            .input
            .dropdown
            .is_some_and(|p| p.kind == Choice::Model)
        {
            self.pointer.pressed = None;
            let _ = self.cancel_active_drag();
            self.editor.input.dropdown = None;
        }
        imported
    }

    fn finish_custom(
        &mut self,
        operation: Option<Operation>,
        removed: Option<String>,
        models: CustomList,
    ) -> Effect {
        let imported = self.replace_custom_models(models);
        if let Some(id) = removed {
            let replaced_saved = self.editor.remove_custom_selection(&id);
            self.jobs.inspected = None;
            return if replaced_saved {
                Effect::CustomSelectionReset
            } else {
                Effect::Preview
            };
        } else if operation == Some(Operation::Import) {
            if let Some(id) = imported {
                self.editor.select_custom_model(id);
            }
        } else {
            return Effect::Paint;
        }
        self.jobs.inspected = None;
        Effect::Preview
    }

    fn poll_custom(&mut self) -> Effect {
        use crossbeam_channel::TryRecvError;
        let Some(job) = self.jobs.custom_job.take() else {
            return Effect::None;
        };
        let result = match job.reply.try_recv() {
            Ok(value) => value,
            Err(TryRecvError::Empty) => {
                self.jobs.custom_job = Some(job);
                return Effect::None;
            }
            Err(TryRecvError::Disconnected) => Err("translation.installUnexpected"),
        };
        // SAFETY: The only catalog operation has completed.
        unsafe { KillTimer(self.hwnd, MODEL) };
        let operation = self.editor.model.operation.take();
        self.editor.model.stage = ModelStage::Idle;
        self.editor.model.bytes_per_sec = 0.0;
        match result {
            Ok(models) => self.finish_custom(operation, job.removed, models),
            Err(key) => {
                self.editor.model.status = Some(key);
                Effect::Paint
            }
        }
    }

    fn begin_model_job(&mut self, operation: Operation, job: Job) -> Result<()> {
        // SAFETY: This HWND exclusively owns the model job and its polling timer.
        if unsafe { SetTimer(self.hwnd, MODEL, 100, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.jobs.model = Some(job);
        self.jobs.model_tick = Some((std::time::Instant::now(), 0));
        let model = &mut self.editor.model;
        model.operation = Some(operation);
        model.stage = match operation {
            Operation::Download => ModelStage::Connecting,
            Operation::Import => ModelStage::Importing,
            Operation::Remove => ModelStage::Removing,
            Operation::Check => ModelStage::Idle,
        };
        model.total_bytes = translation_models::selected(&self.editor.data)
            .map_or(0, |m| m.assets.iter().map(|a| a.size_bytes).sum());
        model.downloaded_bytes = 0;
        model.bytes_per_sec = 0.0;
        model.percent = 0;
        model.status = None;
        Ok(())
    }

    fn handle_model(&mut self, operation: Operation, unload: Option<Unload>) -> Result<()> {
        if self.jobs.custom_job.is_some() || (self.probe && operation != Operation::Check) {
            return Ok(());
        }
        let id = &self.editor.data.translation_model_id;
        if operation == Operation::Remove && self.editor.model.custom.contains_key(id) {
            return self.start_custom(Custom::Remove(id.clone()), unload);
        }
        if let Some(job) = &self.jobs.model {
            if job.operation == Operation::Download && operation == Operation::Download {
                job.cancel();
            }
            return Ok(());
        }
        if operation == Operation::Download && self.editor.data.enable_local_only_mode {
            self.editor.model.status = Some("translation.downloadBlocked");
            return Ok(());
        }
        let source = if operation == Operation::Import {
            let Some(folder) = self.pick_model()? else {
                return Ok(());
            };
            Some(folder)
        } else {
            None
        };
        let job = Job::start(&self.editor.data, operation, source, unload)?;
        self.begin_model_job(operation, job)
    }

    fn loading_custom_models(&mut self) -> bool {
        if self.jobs.custom_job.is_some() {
            return true;
        }
        if !self.jobs.loaded.custom
            && (self.editor.section == Section::Translation || self.editor.searching())
            && self.jobs.model.is_none()
        {
            self.jobs.loaded.custom = true;
            if let Err(error) = self.start_custom(Custom::List, None) {
                self.editor.model.status = Some("translation.modelIoFailed");
                crate::media::report(format_args!("Custom model discovery: {error}"));
            } else {
                return true;
            }
        }
        false
    }

    fn watch_model(&mut self) {
        if self.jobs.watched_model != self.editor.data.translation_model_id {
            self.jobs
                .watched_model
                .clone_from(&self.editor.data.translation_model_id);
            self.editor.model.installed = false;
            self.jobs.inspected = None;
            self.editor.model.status = None;
        }
        if self.loading_custom_models() {
            return;
        }
        let data = &self.editor.data;
        let id = translation_models::selected(data)
            .map(|p| p.id)
            .or_else(|| {
                self.editor
                    .model
                    .custom
                    .contains_key(&data.translation_model_id)
                    .then_some(data.translation_model_id.as_str())
            });
        if let Some(job) = &self.jobs.model {
            if Self::should_cancel_model_job(job, id, data) {
                job.cancel();
                self.jobs.inspected = None;
            }
            return;
        }
        if (self.editor.section != Section::Translation && !self.editor.searching())
            || self.jobs.inspected.as_deref() == id
        {
            return;
        }
        self.inspect_model(id.map(str::to_owned));
    }

    fn should_cancel_model_job(job: &Job, id: Option<&str>, data: &NotchSettings) -> bool {
        Some(job.id.as_str()) != id
            || (job.operation == Operation::Download
                && (data.enable_local_only_mode || !data.enable_live_translation))
    }

    fn inspect_model(&mut self, id: Option<String>) {
        self.jobs.inspected = id;
        self.editor.model.installed = false;
        if self.jobs.inspected.is_none() {
            self.editor.model.status = Some("translation.modelInvalid");
        } else if let Err(error) = self.handle_model(Operation::Check, None) {
            self.editor.model.status = Some("translation.modelIoFailed");
            crate::media::report(format_args!("Translation model discovery: {error}"));
        }
    }

    fn model_progress(&mut self, progress: u8) -> Effect {
        let model = &mut self.editor.model;
        if model.percent == progress {
            return Effect::None;
        }
        model.percent = progress;
        model.stage = match progress {
            0 => ModelStage::Connecting,
            100.. => ModelStage::Verifying,
            _ => ModelStage::Downloading,
        };
        let dl = model.total_bytes.saturating_mul(u64::from(progress)) / 100;
        if let Some((last, prev_dl)) = self.jobs.model_tick {
            let dt = last.elapsed().as_secs_f64();
            if dt > 0.05 && dl >= prev_dl {
                let delta =
                    u32::try_from((dl - prev_dl).min(u64::from(u32::MAX))).unwrap_or(u32::MAX);
                model.bytes_per_sec = f64::from(delta) / dt;
                self.jobs.model_tick = Some((std::time::Instant::now(), dl));
            }
        }
        model.downloaded_bytes = dl;
        if self.editor.section == Section::Translation || self.editor.searching() {
            Effect::Paint
        } else {
            Effect::None
        }
    }

    fn poll_model(&mut self) -> Effect {
        use crossbeam_channel::TryRecvError;
        if self.jobs.custom_job.is_some() {
            return self.poll_custom();
        }
        let Some(job) = &self.jobs.model else {
            return Effect::None;
        };
        let result = match job.reply.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return self.model_progress(job.percent()),
            Err(TryRecvError::Disconnected) => Err("translation.installUnexpected"),
        };
        let changed = result.is_ok()
            && job.id == self.editor.data.translation_model_id
            && self.editor.model.operation != Some(Operation::Check);
        if self.editor.data.translation_model_id == job.id {
            match result {
                Ok(installed) => self.editor.model.installed = installed,
                Err(key) => self.editor.model.status = Some(key),
            }
        }
        self.jobs.model = None;
        self.jobs.model_tick = None;
        self.editor.model.operation = None;
        self.editor.model.stage = ModelStage::Idle;
        self.editor.model.bytes_per_sec = 0.0;
        // SAFETY: The only model job for this dialog has completed.
        unsafe { KillTimer(self.hwnd, MODEL) };
        if changed {
            Effect::ModelChanged
        } else {
            Effect::Paint
        }
    }

    fn announce_history(&self) {
        if !self.probe
            && let Some(message) = self.surface.renderer.history_announcement()
        {
            super::dialogs_win32::announce(self.hwnd, &message);
        }
    }

    fn open_history(&mut self) -> Effect {
        self.stop_search_timer();
        let changed = self.editor.edit(Action::Changelog, 0.0);
        match self
            .surface
            .renderer
            .show_history(&mut self.editor, !self.probe)
        {
            Ok(()) => {
                self.pointer.history_focus = false;
                self.pointer.priority_focus = None;
                self.announce_history();
            }
            Err(error) => self.failure(&error),
        }
        if changed {
            Effect::Preview
        } else {
            Effect::Paint
        }
    }

    fn poll_history(&mut self) -> Effect {
        let online = !self.probe && !self.editor.data.enable_local_only_mode;
        let changed = self.surface.renderer.poll_history(online);
        if changed {
            self.announce_history();
        }
        if !self.surface.renderer.history_loading() {
            // SAFETY: This window owns the timer and the matching request.
            unsafe { KillTimer(self.hwnd, HISTORY) };
        }
        if changed { Effect::Paint } else { Effect::None }
    }

    fn refresh_batteries(&mut self) -> Result<()> {
        if self.jobs.batteries.is_some() {
            return Ok(());
        }
        let (tx, rx) = crossbeam_channel::bounded(1);
        std::thread::Builder::new()
            .name("settings-battery".into())
            .spawn(move || {
                let host = vnotch_rust::sys::m05::PowerBtMonitorHost::default();
                let _ = tx.send(host.refresh_devices_blocking(true));
            })?;
        // SAFETY: The dialog owns the polling timer and drops the receiver on close.
        if unsafe { SetTimer(self.hwnd, BATTERIES, 50, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.jobs.batteries = Some(rx);
        Ok(())
    }

    fn poll_batteries(&mut self) -> Effect {
        let Some(rx) = &self.jobs.batteries else {
            return Effect::None;
        };
        let result = rx.try_recv();
        if matches!(result, Err(crossbeam_channel::TryRecvError::Empty)) {
            return Effect::None;
        }
        self.jobs.batteries = None;
        // SAFETY: Only this refresh owns the BATTERIES timer.
        unsafe {
            KillTimer(self.hwnd, BATTERIES);
        }
        match result {
            Ok(Ok(found)) => {
                if self
                    .editor
                    .input
                    .dropdown
                    .is_some_and(|d| d.kind == Choice::Battery)
                {
                    // A row may have moved between mouse-down and mouse-up.
                    self.pointer.pressed = None;
                }
                self.editor.update_batteries(found);
                return Effect::Paint;
            }
            Ok(Err(error)) => crate::media::report(format_args!("Battery discovery: {error}")),
            Err(error) => crate::media::report(format_args!("Battery worker: {error}")),
        }
        Effect::None
    }

    fn discover(&mut self) -> Result<()> {
        if self.jobs.devices.is_some() {
            return Ok(());
        }
        let (tx, rx) = crossbeam_channel::bounded(1);
        std::thread::Builder::new()
            .name("settings-devices".into())
            .spawn(move || {
                let _ = tx.send(crate::devices::Devices::discover());
            })?;
        // SAFETY: Only this dialog polls for enumeration and owns this timer.
        if unsafe { SetTimer(self.hwnd, DEVICES, 50, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.jobs.devices = Some(DeviceDiscovery { rx, stale: false });
        Ok(())
    }

    fn devices_changed(&mut self, message: u32) -> Result<()> {
        if message == WM_DISPLAYCHANGE {
            self.editor.devices.displays.clear();
        }
        self.close_device_dropdown();
        self.refresh_devices()
    }

    fn close_device_dropdown(&mut self) {
        if self.editor.input.dropdown.is_some_and(|popup| {
            matches!(
                popup.kind,
                Choice::Monitor | Choice::Speaker | Choice::Camera
            )
        }) {
            self.editor.input.dropdown = None;
            self.pointer.pressed = None;
        }
    }

    fn refresh_devices(&mut self) -> Result<()> {
        if let Some(job) = &mut self.jobs.devices {
            job.stale = true;
        } else if !self.probe
            && (self.editor.section == Section::Devices
                || self.editor.searching()
                || self.jobs.loaded.search)
        {
            self.discover()?;
        }
        Ok(())
    }

    fn poll_devices(&mut self) -> Result<Effect> {
        let Some(DeviceDiscovery { rx, stale }) = &self.jobs.devices else {
            return Ok(Effect::None);
        };
        let stale = *stale;
        match rx.try_recv() {
            Ok(_) if stale => {}
            Ok(mut found) => {
                found.batteries = std::mem::take(&mut self.editor.devices.batteries);
                self.editor.devices = found;
            }
            Err(crossbeam_channel::TryRecvError::Empty) => return Ok(Effect::None),
            Err(error) => crate::media::report(format_args!("Settings devices: {error}")),
        }
        self.jobs.devices = None;
        // SAFETY: The discovery timer belongs exclusively to this dialog.
        unsafe {
            KillTimer(self.hwnd, DEVICES);
        }
        if stale {
            self.refresh_devices()?;
            return Ok(Effect::None);
        }
        if self.editor.section == Section::Devices || self.editor.searching() {
            self.close_device_dropdown();
            Ok(Effect::Paint)
        } else {
            Ok(Effect::None)
        }
    }

    fn watch_usage(&mut self) -> Result<()> {
        let codex_changed =
            self.usage_state.checked_codex_exe != self.editor.data.codex_usage_executable;
        if (!self.usage_state.usage_checked || codex_changed)
            && self.editor.section == Section::AiUsage
            && !self.probe
            && self.usage_state.usage_job.is_none()
        {
            self.usage_state.usage_checked = true;
            self.usage_state
                .checked_codex_exe
                .clone_from(&self.editor.data.codex_usage_executable);
            self.start_usage(UsageJob::Inspect, None)?;
        }
        let watching = (self.editor.section == Section::AiUsage || self.editor.searching())
            && self.editor.data.enable_ai_usage_monitoring;
        if watching != self.usage_state.watching_usage {
            // SAFETY: The dialog owns this timer. DestroyWindow removes it on close.
            unsafe {
                if !watching {
                    KillTimer(self.hwnd, USAGE);
                } else if SetTimer(self.hwnd, USAGE, 1000, None) == 0 {
                    return Err(io::Error::last_os_error().into());
                }
            }
            self.usage_state.watching_usage = watching;
        }
        Ok(())
    }

    pub(super) fn preview_placement(
        &mut self,
        position: Option<&crate::devices::Placement>,
    ) -> Result<bool> {
        if self.closing || self.editor.input.pending.is_some() || self.jobs.transfer.is_some() {
            return Ok(false);
        }
        self.editor.preview_placement(position);
        self.paint(false)?;
        Ok(true)
    }

    pub(super) fn close_finished(&self) -> bool {
        self.closing && self.surface.renderer.close_finished()
    }

    pub(super) fn navigating(&self) -> bool {
        if self.closing {
            return !self.surface.renderer.close_finished();
        }
        self.editor.rows_moving()
            || self.editor.eye_elapsed < 0.300
            || self.editor.scrolling()
            || self.surface.renderer.entering()
            || self.surface.renderer.turning_page()
            || self.surface.renderer.controls_moving()
            || self.surface.renderer.navigation.moving()
            || self.surface.renderer.dropdown_moving()
            || self.surface.renderer.closing_dropdown_moving()
            || self.surface.renderer.shadow_moving()
            || self.surface.renderer.notice.moving()
            || self.surface.renderer.restart.moving()
            || self.surface.renderer.discord.moving()
            || self.surface.renderer.announcement.moving()
            || self
                .editor
                .update_icons
                .iter()
                .any(crate::settings_editor::UpdateIcon::moving)
    }

    fn control_input(&mut self, msg: &MSG) -> Result<bool> {
        use windows_sys::Win32::UI::WindowsAndMessaging::WM_LBUTTONDBLCLK;
        let renderer = &mut self.surface.renderer;
        let point = match msg.message {
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP => {
                let pos = super::unpack(msg.lParam.cast_unsigned());
                let dip = |v: i32| f64::from(v) / self.surface.scale;
                Some((dip(pos.x), dip(pos.y)))
            }
            RELEASE if self.pointer.pressed.is_none() => {
                let control = renderer.cancel_control_press();
                let history = renderer.history_pointer(None, None);
                return Ok(control || history);
            }
            WM_MOUSEWHEEL => {
                let pos = super::unpack(msg.lParam.cast_unsigned());
                let rect = bounds(self.hwnd)?;
                Some((
                    f64::from(pos.x - rect.left) / self.surface.scale,
                    f64::from(pos.y - rect.top) / self.surface.scale,
                ))
            }
            super::WM_MOUSELEAVE => None,
            _ => return Ok(false),
        };
        let point = point.filter(|_| self.editor.input.dropdown.is_none());
        let track_leave = point.is_some() && !renderer.tracking_pointer();
        let controls = renderer.control_input(point, self.pointer.pressed);
        let local = point.and_then(|p| renderer.entrance_point(p));
        let thumb = renderer.set_main_thumb_state(local, self.editor.input.scroll_drag.is_some());
        let history = renderer.history_pointer(local, self.pointer.pressed_history.as_ref());
        let changed = controls || thumb || history;
        if track_leave {
            Preview::track_window_leave(self.hwnd)?;
        }
        Ok(changed)
    }

    fn update_icon_input(&mut self, msg: &MSG) -> Result<bool> {
        let renderer = &self.surface.renderer;
        let over_icons = self.editor.section == Section::Updates
            && !self.editor.searching()
            && !renderer.history_open()
            && self.editor.input.dropdown.is_none();
        if !over_icons || matches!(msg.message, super::WM_MOUSELEAVE | WM_MOUSEWHEEL) {
            self.pointer.hovered_update = None;
        } else if matches!(msg.message, WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP) {
            let pos = super::unpack(msg.lParam.cast_unsigned());
            let dip = |v: i32| f64::from(v) / self.surface.scale;
            let hover = renderer
                .entrance_point((dip(pos.x), dip(pos.y)))
                .and_then(|p| renderer.hit(p))
                .and_then(|(_, a)| a.update_icon());
            if hover.is_some() && self.pointer.hovered_update.is_none() {
                Preview::track_window_leave(self.hwnd)?;
            }
            self.pointer.hovered_update = hover;
        }
        let icon_at = |r| renderer.focus_hit(r).and_then(Action::update_icon);
        let pressed = self.pointer.pressed.and_then(icon_at);
        let focused = self.editor.input.keyboard_focus.and_then(icon_at);
        let mut changed = false;
        for (index, icon) in self.editor.update_icons.iter_mut().enumerate() {
            let hovered = self.pointer.hovered_update == Some(index);
            changed |= icon.target(
                (
                    over_icons && (hovered || focused == Some(index)),
                    hovered && pressed == Some(index),
                ),
                renderer.reduced_motion,
            );
        }
        Ok(changed)
    }

    fn nav_input(&mut self, msg: &MSG, view: &super::MainView) -> Result<()> {
        let hovered = if self.editor.searching()
            || self.editor.input.dropdown.is_some()
            || msg.message == super::WM_MOUSELEAVE
        {
            None
        } else if msg.message == WM_MOUSEMOVE {
            let point = super::unpack(msg.lParam.cast_unsigned());
            let dip = |v: i32| f64::from(v) / self.surface.scale;
            let renderer = &self.surface.renderer;
            renderer
                .entrance_point((dip(point.x), dip(point.y)))
                .and_then(|p| renderer.navigation.row_at(p))
        } else {
            self.surface.renderer.navigation.hovered()
        };
        if hovered == self.surface.renderer.navigation.hovered() {
            return Ok(());
        }
        let reduced = super::reduce_motion(view);
        self.surface.renderer.reduced_motion = reduced;
        if self.surface.renderer.navigation.hover(hovered, reduced) {
            if hovered.is_some() {
                Preview::track_window_leave(self.hwnd)?;
            }
            if reduced && !self.surface.renderer.entering() {
                self.present_navigation()?;
            }
        }
        Ok(())
    }

    fn present_entrance(&mut self, elapsed: f64, content_changed: bool) -> Result<()> {
        let sidebar_only = !content_changed && self.surface.renderer.sidebar_only();
        self.surface
            .renderer
            .advance_entrance(&self.editor, elapsed)?;
        if sidebar_only {
            self.upload_navigation()
        } else {
            self.present_full(false)
        }
    }

    fn advance_prompts(&mut self, elapsed: f64) -> bool {
        let prompt_moving = self.surface.renderer.restart.moving()
            || self.surface.renderer.discord.moving()
            || self.surface.renderer.announcement.moving();
        if prompt_moving {
            self.surface.renderer.restart.advance(elapsed);
            self.surface.renderer.discord.advance(elapsed);
            self.surface.renderer.announcement.advance(elapsed);
        }
        prompt_moving
    }

    fn advance_controls(&mut self, elapsed: f64) -> bool {
        let mut scaling = self.editor.eye_elapsed < 0.300;
        if scaling {
            self.editor.eye_elapsed = (self.editor.eye_elapsed + elapsed).min(0.300);
        }
        if self.editor.rows_moving() {
            self.editor.advance_rows(elapsed);
            scaling = true;
        }
        for icon in &mut self.editor.update_icons {
            if icon.moving() {
                icon.advance(elapsed);
                scaling = true;
            }
        }
        scaling
    }

    fn present_animations(&mut self, elapsed: f64) -> Result<()> {
        if self.surface.renderer.notice.moving() {
            self.present_notice(elapsed)?;
        }
        if self.surface.renderer.shadow_moving()
            && self
                .surface
                .renderer
                .advance_shadow(elapsed, self.editor.data.enable_shadow)
        {
            self.present_shadow()?;
        }
        if self.surface.renderer.navigation.moving() {
            let reduced = self.surface.renderer.reduced_motion;
            self.surface.renderer.navigation.advance(elapsed, reduced);
            self.present_navigation()?;
        }
        if self.surface.renderer.dropdown_moving() {
            self.present_dropdown(elapsed)?;
        }
        Ok(())
    }

    fn motion_state(&self) -> MotionState {
        MotionState {
            active: self.navigating(),
            scrolling: self.editor.scrolling() || self.surface.renderer.history_scrolling(),
        }
    }

    fn prime_nav_clock(&mut self, before: MotionState, now: f64) {
        let scrolling = self.editor.scrolling() || self.surface.renderer.history_scrolling();
        let started_scroll = !before.scrolling && scrolling;
        if !before.active || (started_scroll && now - self.nav_frame_ms > 50.0) {
            self.nav_frame_ms = now;
        }
    }

    fn stop_for_close(&mut self) {
        self.cancel_ime_composition();
        // SAFETY: Release capture and stop timers owned by this dialog on the UI thread.
        unsafe {
            if GetCapture() == self.hwnd {
                ReleaseCapture();
            }
            for id in DIALOG_TIMERS {
                KillTimer(self.hwnd, id);
            }
        }
        self.pointer = PointerState::default();
        self.editor.input.dropdown = None;
        self.editor.input.drag = None;
        self.editor.input.scroll_drag = None;
        self.editor.stop_scroll();
        self.timers.star_active = false;
        self.timers.star_tick = None;
        self.timers.caret_active = false;
        self.usage_state.watching_usage = false;
    }

    fn present_close(&mut self) -> Result<()> {
        self.surface.mirror_x = self.surface.renderer.rtl;
        self.surface.upload(|r| {
            (
                r.presented(),
                crate::clock::Clip {
                    left: 0,
                    top: 0,
                    right: r.image.width(),
                    bottom: r.image.height(),
                },
            )
        })?;
        let (ox, oy) = self.surface.renderer.exit_window_offset();
        let position = POINT {
            x: self.close_origin.x
                + vnotch_core::platform::round_to_i32_ties_even(ox * self.surface.scale),
            y: self.close_origin.y
                + vnotch_core::platform::round_to_i32_ties_even(oy * self.surface.scale),
        };
        self.surface.show_at(self.hwnd, position, 255)
    }

    pub(super) fn begin_close(&mut self, view: &super::MainView, now: f64) -> Result<()> {
        if self.closing {
            return Ok(());
        }
        self.closing = true;
        let had_dropdown = self.editor.input.dropdown.is_some();
        self.stop_for_close();
        let nav_moving = self.surface.renderer.navigation.moving();
        self.surface.renderer.navigation.advance(0.0, true);
        if had_dropdown {
            self.surface.renderer.draw(&self.editor)?;
        } else if nav_moving && !self.surface.renderer.entering() {
            self.surface.renderer.draw_navigation(&self.editor)?;
        }
        let rect = bounds(self.hwnd)?;
        self.close_origin = POINT {
            x: rect.left,
            y: rect.top,
        };
        let notch = self.notch_rect(self.close_origin, view);
        let (_, _, notch_radius) =
            crate::motion::Frame::initial_bounds(view.island, &view.settings);
        self.nav_frame_ms = now;
        self.surface.renderer.close_to(notch, notch_radius);
        self.present_close()
    }

    fn animate_close(&mut self, now: f64) -> Result<()> {
        if !self.close_finished() && now > self.nav_frame_ms {
            let elapsed = (now - self.nav_frame_ms) / 1000.0;
            self.nav_frame_ms = now;
            self.surface.renderer.advance_close(elapsed);
            self.present_close()?;
        }
        Ok(())
    }

    fn content_scroll_only(&self) -> bool {
        let r = &self.surface.renderer;
        !r.turning_page()
            && !r.controls_moving()
            && !r.closing_dropdown_moving()
            && self.editor.input.dropdown.is_none()
            && !r.dropdown_moving()
            && !r.notice.moving()
            && !r.navigation.moving()
            && !r.shadow_moving()
    }

    fn animate_active(&mut self, elapsed: f64) -> Result<()> {
        let scrolled = self
            .editor
            .advance_scroll(elapsed, self.surface.renderer.max_scroll);
        let prompt_moving = self.advance_prompts(elapsed);
        let scaling = self.advance_controls(elapsed);
        if self.surface.renderer.entering() {
            let content_changed = scrolled || prompt_moving || scaling;
            if content_changed {
                self.surface.renderer.draw(&self.editor)?;
            }
            return self.present_entrance(elapsed, content_changed);
        }
        if scrolled
            || self.surface.renderer.turning_page()
            || prompt_moving
            || scaling
            || self.surface.renderer.controls_moving()
            || self.surface.renderer.closing_dropdown_moving()
        {
            let scroll_only = scrolled && !prompt_moving && !scaling && self.content_scroll_only();
            self.surface.renderer.advance_page(&self.editor, elapsed)?;
            if let Some((list, slot)) = self.pointer.priority_focus {
                self.editor.input.keyboard_focus = self.surface.renderer.priority_row(list, slot);
            }
            if scroll_only {
                return self.present_content();
            }
            return self.present_full(false);
        }
        self.present_animations(elapsed)
    }

    pub(super) fn animate_navigation(&mut self, now: f64) -> Result<()> {
        if self.closing {
            return self.animate_close(now);
        }
        if self.navigating() && now > self.nav_frame_ms {
            let elapsed = (now - self.nav_frame_ms) / 1000.0;
            self.nav_frame_ms = now;
            self.animate_active(elapsed)?;
        }
        Ok(())
    }

    fn present_notice(&mut self, elapsed: f64) -> Result<()> {
        let renderer = &mut self.surface.renderer;
        let hiding = renderer.notice.leaving();
        renderer.advance_notice(elapsed);
        if (hiding && !renderer.notice.moving()) || self.editor.input.dropdown.is_some() {
            return self.paint(false);
        }
        self.surface.upload(|r| (&r.image, r.notice_clip()))?;
        self.show_current()
    }

    fn show_current(&self) -> Result<()> {
        let rect = bounds(self.hwnd)?;
        self.surface.show_at(
            self.hwnd,
            POINT {
                x: rect.left,
                y: rect.top,
            },
            255,
        )
    }

    fn present_shadow(&mut self) -> Result<()> {
        let w = self.surface.renderer.image.width();
        let h = self.surface.renderer.image.height();
        let margin =
            vnotch_core::platform::round_to_i32_ties_even((43.0 * self.surface.scale).ceil())
                .unsigned_abs();
        for [left, top, right, bottom] in [
            [0, 0, w, margin],
            [0, h - margin, w, h],
            [0, margin, margin, h - margin],
            [w - margin, margin, w, h - margin],
        ] {
            self.surface.upload(|r| {
                (
                    &r.image,
                    crate::clock::Clip {
                        left,
                        top,
                        right,
                        bottom,
                    },
                )
            })?;
        }
        self.show_current()
    }

    fn present_dropdown(&mut self, elapsed: f64) -> Result<()> {
        if let Some(clip) = self
            .surface
            .renderer
            .update_dropdown(&self.editor, elapsed, false)?
        {
            if self.surface.renderer.entering() {
                self.surface.renderer.compose_entrance();
                return self.present_full(false);
            }
            self.surface.upload(|r| (&r.image, clip))?;
            self.show_current()?;
        }
        Ok(())
    }

    fn present_navigation(&mut self) -> Result<()> {
        self.surface.renderer.draw_navigation(&self.editor)?;
        self.upload_navigation()
    }

    fn upload_navigation(&mut self) -> Result<()> {
        self.surface.upload(|r| (&r.image, r.nav_clip()))?;
        self.show_current()
    }

    fn schedule_history(&mut self) {
        if self.surface.renderer.history_loading()
            // SAFETY: The timer is scoped to this HWND and stops after the last page arrives.
            && unsafe { SetTimer(self.hwnd, HISTORY, 100, None) } == 0
        {
            let error = io::Error::last_os_error();
            self.surface.renderer.back_from_history(&self.editor);
            self.failure(&error);
        }
    }

    fn sync_star_timer(&mut self) {
        let active = self.editor.section == Section::Donating
            && !self.editor.searching()
            && !self.surface.renderer.history_open()
            && !self.surface.renderer.reduced_motion;
        if active == self.timers.star_active {
            return;
        }
        self.timers.star_active = active;
        self.surface.renderer.set_star_pulse(active);
        if active {
            self.timers.star_tick = Some(std::time::Instant::now());
            // SAFETY: The 24 FPS star pulse timer belongs to this HWND and stops on tab leave/close.
            if unsafe { SetTimer(self.hwnd, STAR, 42, None) } == 0 {
                self.timers.star_active = false;
                self.timers.star_tick = None;
                self.surface.renderer.set_star_pulse(false);
            }
        } else {
            self.timers.star_tick = None;
            // SAFETY: Only this HWND owns the STAR timer.
            unsafe { KillTimer(self.hwnd, STAR) };
        }
    }

    fn sync_ime_position(&mut self) {
        if self.hwnd.is_null() {
            return;
        }
        let Ok(Some((x, y))) = self.surface.renderer.ime_caret_point(&self.editor) else {
            return;
        };
        let px = |v: f64| vnotch_core::platform::round_to_i32_ties_even(v * self.surface.scale);
        let form = CompositionForm {
            style: CFS_POINT,
            current_pos: POINT { x: px(x), y: px(y) },
            area: RECT::default(),
        };
        // SAFETY: Updates the thread-owned dialog HWND's IME composition position.
        unsafe {
            let himc = ImmGetContext(self.hwnd);
            if !himc.is_null() {
                ImmSetCompositionWindow(himc, &raw const form);
                ImmReleaseContext(self.hwnd, himc);
            }
        }
    }

    fn cancel_ime_composition(&mut self) {
        let was_composing = std::mem::take(&mut self.pointer.composing);
        self.pointer.high_surrogate = None;
        if !was_composing || self.hwnd.is_null() {
            return;
        }
        // SAFETY: Cancels any active IMM32 composition on the thread-owned dialog HWND.
        unsafe {
            let himc = ImmGetContext(self.hwnd);
            if !himc.is_null() {
                ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
                ImmReleaseContext(self.hwnd, himc);
            }
        }
    }

    fn sync_caret_timer(&mut self, reset: bool) {
        let focused = self.timers.window_focused
            && (self.editor.input.search || self.editor.input.entry.is_some());
        if !focused {
            if self.timers.caret_active {
                self.timers.caret_active = false;
                // SAFETY: Only this HWND owns the CARET timer.
                unsafe { KillTimer(self.hwnd, CARET) };
            }
            self.surface.renderer.caret_visible = self.timers.window_focused;
            return;
        }
        self.sync_ime_position();
        if !self.timers.caret_active || reset {
            self.surface.renderer.caret_visible = true;
            // SAFETY: The 530 ms caret blink timer belongs to this HWND and stops on blur/close.
            self.timers.caret_active = unsafe { SetTimer(self.hwnd, CARET, 530, None) } != 0;
        }
    }

    fn sync_timers(&mut self) {
        self.sync_star_timer();
        self.sync_caret_timer(false);
    }

    fn prepare_paint(&mut self) -> Result<()> {
        if self.surface.renderer.reduced_motion {
            self.editor.rows = None;
            self.editor.eye_elapsed = 0.300;
        }
        if self.editor.data.enable_local_only_mode {
            self.stop_announcements();
            self.editor.notices.announcements.clear();
        }
        self.sync_timers();
        self.schedule_history();
        if self.editor.searching() && !self.jobs.loaded.search {
            self.jobs.loaded.search = true;
            if self.editor.devices.displays.is_empty() {
                self.discover()?;
            }
            self.detect_hardware()?;
        }
        self.watch_model();
        self.watch_usage()
    }

    pub(super) fn paint(&mut self, initial: bool) -> Result<()> {
        if self.closing {
            return Ok(());
        }
        self.prepare_paint()?;
        let surface = &mut self.surface;
        let lyrics_focus = surface.renderer.lyrics_focused(&self.editor);
        surface.renderer.draw(&self.editor)?;
        if lyrics_focus {
            self.editor.input.keyboard_focus = surface.renderer.lyrics_row(self.editor.provider);
        } else if let Some((list, slot)) = self.pointer.priority_focus {
            self.editor.input.keyboard_focus = surface.renderer.priority_row(list, slot);
        }
        if self.editor.scroll > surface.renderer.max_scroll {
            self.editor.scroll = surface.renderer.max_scroll;
            surface.renderer.draw(&self.editor)?;
        }
        if let Err(error) = surface.renderer.prepare_search(&self.editor) {
            crate::media::report(format_args!("Settings search worker: {error}"));
        }
        self.present_full(initial)
    }

    fn content_clip(&self) -> crate::clock::Clip {
        let scale = self.surface.scale;
        let (w, h) = self.surface.renderer.image.dimensions();
        let floor = |v: f64| {
            vnotch_core::platform::round_to_i32_ties_even((v * scale).floor())
                .max(0)
                .unsigned_abs()
        };
        let ceil = |v: f64| {
            vnotch_core::platform::round_to_i32_ties_even((v * scale).ceil())
                .max(0)
                .unsigned_abs()
        };
        crate::clock::Clip {
            left: floor(208.0).min(w),
            top: floor(98.0).min(h),
            right: ceil(862.0).min(w),
            bottom: ceil(626.0).min(h),
        }
    }

    fn present_content(&mut self) -> Result<()> {
        self.surface.mirror_x = self.surface.renderer.rtl;
        let clip = self.content_clip();
        self.surface.upload(|r| (r.presented(), clip))?;
        self.show_current()
    }

    fn present_full(&mut self, initial: bool) -> Result<()> {
        self.surface.mirror_x = self.surface.renderer.rtl;
        self.surface.upload(|r| {
            (
                r.presented(),
                crate::clock::Clip {
                    left: 0,
                    top: 0,
                    right: r.image.width(),
                    bottom: r.image.height(),
                },
            )
        })?;
        let position = self.position(initial)?;
        self.surface.show_at(self.hwnd, position, 255)
    }

    fn position(&self, initial: bool) -> Result<POINT> {
        let rect = bounds(self.hwnd)?;
        let current = (!initial).then_some(POINT {
            x: rect.left,
            y: rect.top,
        });
        Ok(placement(monitor_work(rect)?, self.surface.size, current))
    }

    fn message(&self, body: &str, title: &str, style: MESSAGEBOX_STYLE) -> i32 {
        let locale = &self.surface.renderer.locale;
        let caption = wide(&locale.get(title));
        let message = wide(body);
        // SAFETY: Both zero-terminated buffers are live throughout the synchronous dialog.
        unsafe { MessageBoxW(self.hwnd, message.as_ptr(), caption.as_ptr(), style) }
    }

    fn failure(&self, error: &dyn std::fmt::Display) {
        if self.probe {
            crate::media::report(format_args!("Settings save probe: {error}"));
            return;
        }
        let message = self
            .surface
            .renderer
            .locale
            .get("error.settingsSave")
            .replace("{0}", &error.to_string());
        self.message(&message, "error.settingsNotSavedTitle", MB_ICONERROR);
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep UTF-16 buffers and flags next to the common dialog call that borrows them"
    )]
    fn pick_file(&self, kind: Transfer, model_filter: Option<&str>) -> Result<Option<String>> {
        use windows_sys::Win32::UI::Controls::Dialogs::{
            CommDlgExtendedError, GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER,
            OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT,
            OFN_PATHMUSTEXIST, OPENFILENAMEW,
        };
        let mut buffer = vec![0_u16; 32768];
        let (key, filter, flags) = match kind {
            Transfer::Export => {
                let mut time = windows_sys::Win32::Foundation::SYSTEMTIME::default();
                // SAFETY: The system writes only to the provided stack value.
                unsafe {
                    windows_sys::Win32::System::SystemInformation::GetLocalTime(&raw mut time);
                };
                let name = wide(&format!(
                    "VNotch-Settings-{:04}{:02}{:02}-{:02}{:02}{:02}.vns",
                    time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
                ));
                buffer[..name.len()].copy_from_slice(&name);
                (
                    "settings.exportSettings",
                    "V-Notch Settings (*.vns)\0*.vns\0",
                    OFN_OVERWRITEPROMPT,
                )
            }
            Transfer::Import if model_filter == Some(CODEX_FILTER) => {
                ("aiUsage.browse", CODEX_FILTER, OFN_FILEMUSTEXIST)
            }
            Transfer::Import if model_filter == Some("GGUF\0*.gguf\0") => (
                "translation.customImport",
                "GGUF\0*.gguf\0",
                OFN_FILEMUSTEXIST,
            ),
            Transfer::Import if model_filter.is_some() => (
                "translation.import",
                model_filter.unwrap_or_default(),
                OFN_FILEMUSTEXIST,
            ),
            Transfer::Import => (
                "settings.importSettings",
                "V-Notch Settings (*.vns;*.json)\0*.vns;*.json\0V-Notch Settings (*.vns)\0*.vns\0JSON (*.json)\0*.json\0",
                OFN_FILEMUSTEXIST,
            ),
        };
        let title = wide(&self.surface.renderer.locale.get(key));
        let filter = wide(&format!("{filter}*.*\0*.*\0"));
        let mut params = OPENFILENAMEW {
            lStructSize: u32::try_from(size_of::<OPENFILENAMEW>())?,
            hwndOwner: self.hwnd,
            lpstrFile: buffer.as_mut_ptr(),
            nMaxFile: u32::try_from(buffer.len())?,
            lpstrTitle: title.as_ptr(),
            lpstrFilter: filter.as_ptr(),
            nFilterIndex: 1,
            lpstrDefExt: if model_filter.is_some() {
                ptr::null()
            } else {
                w!("vns")
            },
            Flags: flags | OFN_HIDEREADONLY | OFN_PATHMUSTEXIST | OFN_EXPLORER | OFN_NOCHANGEDIR,
            ..Default::default()
        };
        // SAFETY: The owner's thread holds the writable file buffer, terminated
        // title, and double-NUL filter list throughout the modal call.
        unsafe {
            let selected = match kind {
                Transfer::Export => GetSaveFileNameW(&raw mut params),
                Transfer::Import => GetOpenFileNameW(&raw mut params),
            };
            if selected == 0 {
                let error = CommDlgExtendedError();
                if error == 0 {
                    return Ok(None);
                }
                return Err(format!("Settings file dialog: {error}").into());
            }
        }
        let end = buffer
            .iter()
            .position(|&unit| unit == 0)
            .ok_or("Invalid dialog result")?;
        Ok(Some(String::from_utf16(&buffer[..end])?))
    }

    fn start_transfer(
        &mut self,
        store: &crate::settings::Preferences,
        kind: Transfer,
    ) -> Result<()> {
        let Some(path) = self.pick_file(kind, None)? else {
            return Ok(());
        };
        // SAFETY: The owner polls the settings worker only while the operation is pending.
        if unsafe { SetTimer(self.hwnd, TRANSFER, 30, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        match self.editor.transfer(store, kind, path) {
            Ok(rx) => self.jobs.transfer = Some(rx),
            Err(error) => {
                // SAFETY: No request made it to the worker.
                unsafe { KillTimer(self.hwnd, TRANSFER) };
                return Err(error);
            }
        }
        Ok(())
    }

    fn cleanup_error(&self, error: &dyn std::fmt::Display) {
        crate::media::report(format_args!("Settings maintenance: {error}"));
        let message = self
            .surface
            .renderer
            .locale
            .get("error.unexpected")
            .replace("{0}", "");
        self.message(&message, "settings.title", MB_ICONERROR);
    }

    fn start_cleanup(&mut self, store: &crate::settings::Preferences, kind: Cleanup) -> Result<()> {
        if self.jobs.cleanup.is_some() {
            return Ok(());
        }
        if kind == Cleanup::Cache {
            let renderer = &self.surface.renderer;
            let loc = &renderer.locale;
            let prompt = crate::dialogs::Confirmation::new(
                loc,
                &loc.get("settings.clearCache.confirm"),
                crate::dialogs::Options {
                    title: loc.get("settings.clearCache.title"),
                    icon: crate::dialogs::Icon::Trash,
                    detail: loc.get("settings.clearCache.detail"),
                    ..Default::default()
                },
                renderer.reduced_motion,
            )
            .with_fps(super::frame_clock::dialog_fps(&self.editor.data, None));
            let colors = crate::settings_view::dialog_palette(&self.editor.data.accent_color);
            if !super::dialogs_win32::confirm(self.hwnd, prompt, colors) {
                return Ok(());
            }
        }
        // SAFETY: The timer belongs to this HWND until the worker responds or the dialog closes.
        if unsafe { SetTimer(self.hwnd, CLEANUP, 30, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        match store.cleanup(kind) {
            Ok(reply) => self.jobs.cleanup = Some((kind, reply)),
            Err(error) => {
                // SAFETY: No reply will arrive for this timer.
                unsafe { KillTimer(self.hwnd, CLEANUP) };
                return Err(error);
            }
        }
        Ok(())
    }

    fn poll_cleanup(&mut self) -> Effect {
        let Some((kind, reply)) = &self.jobs.cleanup else {
            return Effect::None;
        };
        match reply.try_recv() {
            Err(crossbeam_channel::TryRecvError::Empty) => return Effect::None,
            Err(error) => self.cleanup_error(&error),
            Ok(Err(error)) => self.cleanup_error(&error),
            Ok(Ok(count)) => match kind {
                Cleanup::Cache => self.editor.notices.cache_removed = Some(count),
                Cleanup::Log => self.editor.notices.log_cleared = Some(std::time::Instant::now()),
            },
        }
        self.jobs.cleanup = None;
        // SAFETY: This dialog owns both the timer and the completed request.
        unsafe { KillTimer(self.hwnd, CLEANUP) };
        self.schedule_feedback();
        Effect::Paint
    }

    pub(super) fn history_cleared(&mut self, success: bool) -> Result<()> {
        if self.closing || !std::mem::take(&mut self.jobs.clearing_history) {
            return Ok(());
        }
        if success {
            self.editor.notices.history_cleared = Some(std::time::Instant::now());
            self.schedule_feedback();
            self.paint(false)?;
        } else {
            self.cleanup_error(&"Spotlight could not clear its history");
        }
        Ok(())
    }

    fn schedule_feedback(&mut self) {
        let mut delay = u32::MAX;
        for start in [
            &mut self.editor.notices.history_cleared,
            &mut self.editor.notices.log_cleared,
        ] {
            let Some(time) = start else { continue };
            match time.elapsed().as_millis() {
                1900.. => *start = None,
                ms @ 280..1580 => delay = delay.min(1580 - u32::try_from(ms).unwrap_or(0)),
                _ => delay = delay.min(16),
            }
        }
        // SAFETY: The timer sleeps during the 1300 ms hold and is removed after both fades.
        unsafe {
            if delay == u32::MAX {
                KillTimer(self.hwnd, FEEDBACK);
            } else if SetTimer(self.hwnd, FEEDBACK, delay, None) == 0 {
                self.editor.notices.history_cleared = None;
                self.editor.notices.log_cleared = None;
                crate::media::report(format_args!(
                    "Privacy feedback timer: {}",
                    io::Error::last_os_error()
                ));
            }
        }
    }

    fn schedule_status_hide(&self) {
        // SAFETY: Restart the same one-shot status timer for consecutive transfers.
        if unsafe { SetTimer(self.hwnd, HIDE_STATUS, 3000, None) } == 0 {
            crate::media::report(format_args!(
                "Backup status timer: {}",
                io::Error::last_os_error()
            ));
        }
    }

    fn finish_import(&mut self, imported: NotchSettings, restart: bool) {
        if let Err(error) = self
            .surface
            .renderer
            .select_page(&self.editor, Section::System)
        {
            crate::media::report(format_args!("Import page turn: {error}"));
        }
        self.editor.imported(imported, restart);
        self.usage_state.usage_checked = false;
    }

    fn poll_transfer(&mut self) -> Effect {
        let Some(transfer) = &self.jobs.transfer else {
            return Effect::None;
        };
        let result = transfer.try_recv();
        if matches!(result, Err(crossbeam_channel::TryRecvError::Empty)) {
            return Effect::None;
        }
        self.jobs.transfer = None;
        // SAFETY: This HWND owns the polling timer.
        unsafe { KillTimer(self.hwnd, TRANSFER) };
        let effect = match result {
            Ok(Ok(Some((imported, restart)))) => {
                self.finish_import(*imported, restart);
                Effect::Saved {
                    close: false,
                    restart: false,
                }
            }
            Ok(Ok(None)) => {
                self.editor.notices.transfer_status = Some("settings.export.success");
                Effect::Paint
            }
            Ok(Err(err)) => {
                self.failure(&err);
                return Effect::Paint;
            }
            Err(err) => {
                self.failure(&err);
                return Effect::Paint;
            }
        };
        self.schedule_status_hide();
        effect
    }

    fn schedule_profile_status_hide(&self) {
        // SAFETY: Restart the same one-shot timer for consecutive preset clicks.
        if unsafe { SetTimer(self.hwnd, HIDE_PROFILE_STATUS, 3500, None) } == 0 {
            crate::media::report(format_args!(
                "Preset status timer: {}",
                io::Error::last_os_error()
            ));
        }
    }

    fn start_save(&mut self, store: &crate::settings::Preferences, action: Action) -> Result<()> {
        // SAFETY: The dialog owns the timer until the write completes.
        if unsafe { SetTimer(self.hwnd, SAVING, 30, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        if let Err(error) = self.editor.save(store, action) {
            // SAFETY: No pending reply exists for this timer.
            unsafe { KillTimer(self.hwnd, SAVING) };
            return Err(error);
        }
        Ok(())
    }

    fn poll(&mut self) -> Effect {
        let Some(pending) = self.editor.input.pending.take() else {
            return Effect::None;
        };
        let result = pending.result.try_recv();
        if matches!(result, Err(crossbeam_channel::TryRecvError::Empty)) {
            self.editor.input.pending = Some(pending);
            return Effect::None;
        }
        // SAFETY: The timer was set on this window by activate.
        unsafe { KillTimer(self.hwnd, SAVING) };
        match result {
            Ok(Ok(profile)) => return self.complete_save(&pending, profile),
            Ok(Err(error)) => self.failure(&error),
            Err(error) => self.failure(&error),
        }
        Effect::Paint
    }

    fn complete_save(
        &mut self,
        pending: &crate::settings_editor::Pending,
        profile: Option<Box<crate::settings::Profile>>,
    ) -> Effect {
        if pending.canvas {
            self.editor.commit_canvas();
            return Effect::CanvasSaved;
        }
        if let Some(profile) = profile {
            self.jobs.loaded.presets = true;
            if !self.editor.load_profile(*profile) {
                return Effect::Paint;
            }
            self.schedule_profile_status_hide();
        }
        self.editor.committed(pending.dismiss);
        if pending.dismiss {
            self.surface.renderer.notice.dismiss();
            return Effect::Paint;
        }
        Effect::Saved {
            close: pending.close,
            restart: pending.restarts(),
        }
    }

    fn dropdown_pointer(&mut self, point: (f64, f64), inside: bool) -> Result<Effect> {
        let dragging = self.pointer.popup_drag.is_some();
        let thumb_changed = self
            .surface
            .renderer
            .dropdown_thumb_state(inside.then_some(point), dragging);
        let Some(popup) = &mut self.editor.input.dropdown else {
            return Ok(Effect::None);
        };
        if let Some((start, offset, ratio)) = self.pointer.popup_drag {
            if inside {
                popup.scroll_to(offset + (point.1 - start) * ratio);
                return Ok(Effect::Dropdown);
            }
            return Ok(if thumb_changed {
                Effect::Dropdown
            } else {
                Effect::None
            });
        }
        let hover = match self.surface.renderer.hit(point) {
            Some((_, Action::Select(_, index))) if inside => Some(index),
            _ => None,
        };
        if !popup.hover(hover) && !thumb_changed {
            return Ok(Effect::None);
        }
        if hover.is_some() || thumb_changed {
            Preview::track_window_leave(self.hwnd)?;
        }
        Ok(Effect::Dropdown)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Dispatch gestures in descending layer order and capture only the owner"
    )]
    fn press(
        &mut self,
        (point, dblclk): ((f64, f64), bool),
        store: &crate::settings::Preferences,
    ) -> Result<Effect> {
        self.pointer.history_focus = false;
        if let Some(key) = self.surface.renderer.setting_badge_at(&self.editor, point) {
            self.dismiss_setting_badge(store, key);
        }
        let prompt = matches!(
            self.surface.renderer.hit(point),
            Some((
                _,
                Action::RestartLater
                    | Action::RestartNow
                    | Action::PromptBackground
                    | Action::Discord(_)
                    | Action::Announcement(_)
            ))
        );
        if !prompt
            && self.surface.renderer.history_open()
            && self.surface.renderer.history_scrollbar_press(point)
        {
            if self.surface.renderer.history_dragging_scrollbar() {
                // SAFETY: Release or lost capture ends changelog scrollbar dragging.
                unsafe { SetCapture(self.hwnd) };
            }
            return Ok(Effect::Paint);
        }
        if !prompt && let Some(hit) = self.surface.renderer.history_hit(point) {
            self.pointer.pressed_history = Some(hit);
            // SAFETY: Release or lost capture ends this gesture even outside the pane.
            unsafe { SetCapture(self.hwnd) };
            return Ok(Effect::None);
        }
        if let Some(popup) = &mut self.editor.input.dropdown {
            if let Some((ratio, page)) = self.surface.renderer.dropdown_scrollbar(point) {
                if page == 0.0 {
                    self.pointer.popup_drag = Some((point.1, popup.offset, ratio));
                    self.surface
                        .renderer
                        .dropdown_thumb_state(Some(point), true);
                    // SAFETY: The dialog releases capture on button up or lost capture.
                    unsafe { SetCapture(self.hwnd) };
                } else {
                    popup.scroll_to(popup.offset + page);
                }
                return Ok(Effect::Dropdown);
            }
            if self.surface.renderer.dropdown_contains(point)
                && self.surface.renderer.hit(point).is_none()
            {
                return Ok(Effect::None);
            }
        } else if let Some((rect, Action::Dropdown(_))) = self.surface.renderer.hit(point) {
            self.editor.input.keyboard_focus = Some(rect);
            self.surface.renderer.set_dropdown_from_keyboard(false);
            return self.activate(point, store);
        }
        if let Some((rect, action)) = self.surface.renderer.hit(point)
            && !matches!(action, Action::Slider(_) | Action::ScrollThumb(_))
        {
            if let Some(field) = action.entry()
                && self.editor.input.dropdown.is_none()
            {
                self.editor.input.keyboard_focus = Some(rect);
                let same_field = self.editor.input.entry == Some(field);
                let changed = !same_field && self.editor.edit(action, 0.0);
                if !same_field {
                    self.pointer.click_streak = ClickStreak::default();
                    self.editor.place_entry(0, false);
                }
                let position =
                    self.surface
                        .renderer
                        .entry_position(&self.editor, field, (rect, point.0))?;
                let clicks = self.pointer.click_streak.register(point, dblclk);
                if same_field && clicks == 2 {
                    self.editor.select_entry_word(position);
                    self.pointer.selecting_entry = None;
                    self.sync_caret_timer(true);
                    return Ok(Effect::Paint);
                }
                if same_field && clicks == 3 {
                    self.editor.select_entry_all();
                    self.pointer.selecting_entry = None;
                    self.sync_caret_timer(true);
                    return Ok(Effect::Paint);
                }
                let extend = same_field && super::tray_win32::modifiers().shift;
                self.editor.place_entry(position, extend);
                // SAFETY: This thread owns the dialog. Release ends the selection gesture.
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.pointer.selecting_entry = Some(rect);
                self.sync_caret_timer(true);
                return Ok(if changed {
                    Effect::Preview
                } else {
                    Effect::Paint
                });
            }
            if let Action::Priority(list, index) = action
                && self.editor.input.dropdown.is_none()
            {
                self.pointer.priority_drag = Some((list, index));
                self.editor.edit(action, 0.0);
                self.editor.begin_priority_drag(list, index, point.1);
                if list == List::Lyrics {
                    self.editor.input.keyboard_focus = Some(rect);
                }
                // SAFETY: A captured list gesture ends on release or lost capture.
                unsafe { SetCapture(self.hwnd) };
                return Ok(Effect::Paint);
            }
            if matches!(action, Action::Swatch(..) | Action::Choose(..)) {
                self.editor.input.keyboard_focus = Some(rect);
            }
            self.pointer.pressed = Some(rect);
            // SAFETY: Capture the gesture until button up, including outside the dialog.
            unsafe { SetCapture(self.hwnd) };
            Ok(Effect::None)
        } else {
            self.activate(point, store)
        }
    }

    fn end_capture(&mut self, msg: &MSG) -> bool {
        // SAFETY: Ignore capture changes posted before a subsequent drag.
        unsafe {
            if GetCapture() == self.hwnd {
                if msg.message == RELEASE {
                    return false;
                }
                ReleaseCapture();
            }
        }
        if self.editor.input.drag.take().is_some() && msg.message == WM_LBUTTONUP {
            crate::sounds::play(
                &self.editor.data,
                vnotch_core::audio::InteractionCue::Slider,
            );
        }
        self.editor.input.scroll_drag = None;
        self.pointer.popup_drag = None;
        self.surface.renderer.history_scrollbar_release();
        let selecting_entry = self.pointer.selecting_entry.take().is_some();
        let selecting_query = std::mem::take(&mut self.pointer.selecting_query);
        !selecting_entry && !selecting_query
    }

    fn history_release(&mut self, hit: HistoryHit, msg: &MSG, point: (f64, f64)) -> Effect {
        if msg.message != WM_LBUTTONUP
            || self.surface.renderer.history_hit(point).as_ref() != Some(&hit)
        {
            return Effect::None;
        }
        self.activate_history(hit)
    }

    fn activate_history(&mut self, hit: HistoryHit) -> Effect {
        self.pointer.history_focus = hit == HistoryHit::Back;
        self.editor.input.keyboard_focus = None;
        self.editor.input.search = false;
        self.editor.reset_query_cursor();
        if let Some(url) = self.surface.renderer.activate_history(hit, &self.editor)
            && !self.probe
        {
            open_link(self.hwnd, &url);
        }
        self.announce_history();
        Effect::Paint
    }

    fn release_priority_drag(&mut self, msg: &MSG, point: (f64, f64)) -> Option<Effect> {
        let (list, source) = self.pointer.priority_drag.take()?;
        if self.editor.dragging_priority(None) {
            let changed = self
                .editor
                .finish_priority_drag(msg.message != WM_LBUTTONUP);
            return Some(if changed {
                Effect::Preview
            } else {
                Effect::Paint
            });
        }
        self.editor.priority_drag = None;
        if msg.message == WM_LBUTTONUP
            && let Some((_, Action::Priority(destination, target))) =
                self.surface.renderer.hit(point)
            && list == destination
            && source != target
        {
            self.editor.edit(
                Action::Move {
                    list,
                    source,
                    target,
                },
                0.0,
            );
            return Some(Effect::Preview);
        }
        None
    }

    fn release(
        &mut self,
        msg: &MSG,
        point: (f64, f64),
        store: &crate::settings::Preferences,
    ) -> Result<Effect> {
        let popup_drag = self.pointer.popup_drag.is_some();
        if !self.end_capture(msg) {
            return Ok(Effect::None);
        }
        if popup_drag {
            self.surface
                .renderer
                .dropdown_thumb_state((msg.message == WM_LBUTTONUP).then_some(point), false);
            return Ok(Effect::Dropdown);
        }
        let slider_released = self.surface.renderer.release_slider_drag();
        if let Some(hit) = self.pointer.pressed_history.take() {
            return Ok(self.history_release(hit, msg, point));
        }
        if let Some(effect) = self.release_priority_drag(msg, point) {
            return Ok(effect);
        }
        if let Some(rect) = self.pointer.pressed.take()
            && msg.message == WM_LBUTTONUP
            && crate::settings_view::contains(rect, point)
            && self
                .surface
                .renderer
                .hit(point)
                .is_some_and(|(current, _)| crate::canvas::same_rect(rect, current))
        {
            return self.activate(point, store);
        }
        Ok(if slider_released {
            Effect::Paint
        } else {
            Effect::None
        })
    }

    fn edit_search(&mut self, text: &str) -> Result<Effect> {
        if text == "\u{1}" {
            self.editor.place_query(0, false);
            self.editor.move_query(QueryMove::End, (false, true));
            return Ok(Effect::Paint);
        }
        if text != "\u{8}" && text.chars().all(char::is_control) {
            return Ok(Effect::None);
        }
        self.editor.type_search(text);
        self.schedule_search()
    }

    fn schedule_search(&mut self) -> Result<Effect> {
        if self.editor.search_input().trim().is_empty()
            // SAFETY: This dialog owns the timer. Reusing its ID restarts the debounce.
            || unsafe { SetTimer(self.hwnd, SEARCH, 35, None) } == 0
        {
            self.stop_search_timer();
            self.surface.renderer.flush_search(&mut self.editor)?;
        }
        Ok(Effect::Paint)
    }

    fn stop_search_timer(&self) {
        // SAFETY: Only this HWND uses the SEARCH timer. It may already be stopped.
        unsafe { KillTimer(self.hwnd, SEARCH) };
    }

    fn clear_search(&mut self) -> Result<Effect> {
        self.stop_search_timer();
        if self.surface.renderer.navigation.selected == self.editor.section {
            self.surface.renderer.clear_search(&mut self.editor)?;
        } else {
            self.surface
                .renderer
                .select_page(&self.editor, self.editor.section)?;
            self.editor.edit(Action::ClearSearch, 0.0);
        }
        self.editor.input.keyboard_focus = self.surface.renderer.active_text_rect(&self.editor);
        self.sync_caret_timer(true);
        Ok(Effect::Paint)
    }
}

pub(super) fn open_link(owner: HWND, url: &str) {
    if !vnotch_core::security::launcher::validate_url(url).0 {
        crate::media::report(format_args!("Invalid Settings link"));
        return;
    }
    // SAFETY: The validated URL is NUL-terminated and live for the synchronous call.
    let status = unsafe {
        ShellExecuteW(
            owner,
            w!("open"),
            wide(url).as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if status as usize <= 32 {
        crate::media::report(format_args!("Open link failed: {}", status as usize));
    }
}

impl Dialog {
    #[expect(
        clippy::too_many_lines,
        reason = "One action dispatch table owns Win32 message boxes, links and capture"
    )]
    fn activate(
        &mut self,
        point: (f64, f64),
        store: &crate::settings::Preferences,
    ) -> Result<Effect> {
        use vnotch_core::audio::InteractionCue as Cue;

        let hit = self.surface.renderer.hit(point);
        if self.editor.input.dropdown.take().is_some()
            && !matches!(hit, Some((_, Action::Select(..))))
        {
            return Ok(Effect::Paint);
        }
        let Some((rect, action)) = hit else {
            if let Some(page) = self
                .surface
                .renderer
                .main_scrollbar_page(&self.editor, point)
            {
                self.editor.stop_scroll();
                self.editor.scroll =
                    (self.editor.scroll + page).clamp(0.0, self.surface.renderer.max_scroll);
                return Ok(Effect::Paint);
            }
            let press = background_press(&mut self.editor.input.entry, point.1);
            let focused = std::mem::take(&mut self.editor.input.search);
            self.editor.reset_query_cursor();
            if press.repaint {
                self.editor.reset_entry_cursor();
            }
            if press.repaint || focused {
                self.sync_caret_timer(false);
            }
            if press.drag {
                // SAFETY: Delegate this gesture to the window manager for the move loop.
                unsafe {
                    ReleaseCapture();
                    SendMessageW(self.hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, 0);
                }
            }
            return Ok(if press.repaint || focused {
                Effect::Paint
            } else {
                Effect::None
            });
        };
        let cue = match action {
            Action::Page(_) | Action::Tab(_) => Some(Cue::Navigate),
            Action::Save(_) | Action::RestartNow => Some(Cue::Confirm),
            Action::ClearHistory | Action::Reset | Action::Cleanup(_) => Some(Cue::Delete),
            Action::Dropdown(_) => {
                self.pointer.choice_typed_at = None;
                Some(Cue::Menu)
            }
            Action::Choose(..) | Action::Select(..) | Action::Swatch(..) | Action::Preset(_) => {
                Some(Cue::Select)
            }
            Action::Toggle(_)
            | Action::Focus(_)
            | Action::ScrollThumb(_)
            | Action::Slider(_)
            | Action::Search
            | Action::Number(_)
            | Action::Input(_)
            | Action::PromptBackground => None,
            _ => Some(Cue::Click),
        };
        if let Some(cue) = cue {
            crate::sounds::play(&self.editor.data, cue);
        }
        if let Action::Page(section) = action {
            self.cancel_ime_composition();
            self.pointer.priority_focus = None;
            self.stop_search_timer();
            if self.surface.renderer.history_open()
                && section == self.editor.section
                && !self.editor.searching()
            {
                self.surface.renderer.back_from_history(&self.editor);
                return Ok(Effect::Paint);
            }
            self.surface.renderer.select_page(&self.editor, section)?;
            self.ensure_section_data(section, Some(store))?;
        }
        match action {
            Action::ClearSearch => return self.clear_search(),
            Action::Changelog => return Ok(self.open_history()),
            Action::ClearHistory => return Ok(Effect::ClearHistory),
            Action::RefreshUsage => return Ok(Effect::Usage(UsageJob::Refresh)),
            Action::ConnectClaude => return Ok(Effect::Usage(UsageJob::Connect)),
            Action::DisconnectClaude => return Ok(Effect::Usage(UsageJob::Disconnect)),
            Action::BrowseCodex => {
                if !self.probe
                    && let Some(path) = self.pick_file(Transfer::Import, Some(CODEX_FILTER))?
                {
                    let changed = self.editor.set_codex_executable(path);
                    self.usage_state.usage_checked = false;
                    return Ok(if changed {
                        Effect::Preview
                    } else {
                        Effect::Paint
                    });
                }
                return Ok(Effect::None);
            }
            Action::Cleanup(kind) => {
                if let Err(error) = self.start_cleanup(store, kind) {
                    self.cleanup_error(&error);
                }
                return Ok(Effect::None);
            }
            Action::Close => return Ok(Effect::Close),
            Action::Transfer(kind) => {
                if let Err(error) = self.start_transfer(store, kind) {
                    self.failure(&error);
                }
                return Ok(Effect::None);
            }
            Action::Dropdown(Choice::Battery) => self.refresh_batteries()?,
            Action::TranslationPreview => return Ok(Effect::TranslationPreview),
            Action::ImportCustom => {
                if let Err(error) = self.import_custom() {
                    crate::media::report(format_args!("Custom model import: {error}"));
                    self.editor.model.status = Some("translation.installUnexpected");
                }
                return Ok(Effect::Paint);
            }
            Action::Model(Operation::Remove) => return Ok(Effect::RemoveModel),
            Action::Model(op) => {
                if let Err(error) = self.handle_model(op, None) {
                    crate::media::report(format_args!("Translation model: {error}"));
                    self.editor.model.status = Some("translation.installUnexpected");
                }
                return Ok(Effect::Paint);
            }
            Action::CheckUpdates => {
                return Ok(Effect::Update(super::update_win32::Request::Manual));
            }
            Action::DownloadUpdate => {
                return Ok(Effect::Update(super::update_win32::Request::Download));
            }
            Action::UltimateGpu | Action::Canvas | Action::Reset => {
                let renderer = &self.surface.renderer;
                let data = &self.editor.data;
                if let Some(prompt) =
                    settings_confirmation(action, data, &renderer.locale, renderer.reduced_motion)
                {
                    let palette = crate::settings_view::dialog_palette(&data.accent_color);
                    if !super::dialogs_win32::confirm(self.hwnd, prompt, palette) {
                        return Ok(Effect::None);
                    }
                }
            }
            Action::PromptBackground => return Ok(Effect::None),
            Action::Announcement(details) => {
                if self.probe {
                    return Ok(Effect::None);
                }
                if let Some(item) = self.editor.current_announcement() {
                    if let Err(error) = store.dismiss_announcement(&item.id) {
                        self.failure(&error);
                        return Ok(Effect::None);
                    }
                    if details {
                        open_link(self.hwnd, &item.url);
                    }
                    self.editor.notices.announcement_index += 1;
                }
                return Ok(Effect::Paint);
            }
            Action::Discord(join) => {
                if !self.probe {
                    if let Err(error) = store.dismiss_discord() {
                        self.failure(&error);
                        return Ok(Effect::None);
                    }
                    if join {
                        open_link(self.hwnd, crate::settings_view::DISCORD_URL);
                    }
                }
                self.editor.notices.discord_visible = false;
                return Ok(Effect::Paint);
            }
            Action::Save(_)
            | Action::RestartNow
            | Action::Dismiss
            | Action::Cpp26Details
            | Action::Preset(_) => {
                if let Err(error) = self.start_save(store, action) {
                    self.failure(&error);
                } else if matches!(action, Action::Cpp26Details) && !self.probe {
                    open_link(
                        self.hwnd,
                        "https://github.com/w0otdev/V-Notch/discussions/32",
                    );
                }
                return Ok(Effect::None);
            }
            Action::Link(url) => {
                if !self.probe {
                    open_link(self.hwnd, url);
                }
                return Ok(Effect::None);
            }
            Action::ModelSource => {
                if !self.probe
                    && let Some(profile) = translation_models::selected(&self.editor.data)
                {
                    open_link(
                        self.hwnd,
                        &format!("https://huggingface.co/{}", profile.repo_id),
                    );
                }
                return Ok(Effect::None);
            }
            Action::ScrollThumb(ratio) => {
                self.editor.start_scroll(point.1, ratio);
                // SAFETY: End capture on button up, including when the pointer leaves the thumb.
                unsafe { SetCapture(self.hwnd) };
                return Ok(Effect::None);
            }
            Action::Select(kind, _) => {
                let changed = self.editor.edit(action, 0.0);
                return Ok(self.choice_effect(kind, changed));
            }
            Action::Slider(slider) => {
                self.editor.input.drag = Some((rect, slider));
                self.surface
                    .renderer
                    .set_slider_drag(Some((slider, rect, point.0)));
                // SAFETY: Only a drag originating on this window starts capture.
                unsafe { SetCapture(self.hwnd) };
            }
            _ => {}
        }
        let anchor_before = (self.editor.section == Section::AiUsage
            && !self.editor.searching()
            && matches!(
                action,
                Action::Toggle(_) | Action::Choose(..) | Action::ResetUsage | Action::Slider(_)
            ))
        .then_some((action, rect[1]));
        let changed = self.editor.edit(action, (point.0 - rect[0]) / rect[2]);
        if changed
            && matches!(action, Action::Canvas)
            && !self.probe
            && let Err(error) = self.start_save(store, action)
        {
            self.failure(&error);
        }
        if changed && let Some((act, before_y)) = anchor_before {
            self.reanchor_usage_scroll(act, before_y)?;
        }
        if matches!(action, Action::AutoCodex | Action::Reset) {
            self.usage_state.usage_checked = false;
        }
        if changed && let Action::Toggle(field) = action {
            let enabled = *field(&mut self.editor.data);
            crate::sounds::play(
                &self.editor.data,
                if enabled {
                    Cue::ToggleOn
                } else {
                    Cue::ToggleOff
                },
            );
        }
        Ok(if changed {
            Effect::Preview
        } else {
            Effect::Paint
        })
    }

    fn choice_effect(&mut self, kind: Choice, changed: bool) -> Effect {
        if !changed {
            return Effect::Paint;
        }
        if kind == Choice::Language && !self.probe {
            self.surface
                .renderer
                .begin_locale_transition(self.editor.data.language.clone());
        }
        Effect::Preview
    }

    fn focused_choice(&self) -> Option<Choice> {
        if let Some(popup) = self.editor.input.dropdown {
            return Some(popup.kind);
        }
        if self.editor.input.search || self.editor.input.entry.is_some() {
            return None;
        }
        let [x, y, w, h] = self.editor.input.keyboard_focus?;
        // The language card moves a few DIPs while the next character is queued.
        match self.surface.renderer.hit((x + w / 2.0, y + h / 2.0))? {
            (_, Action::Dropdown(kind)) => Some(kind),
            _ => None,
        }
    }

    fn choice_character(&mut self, kind: Choice, unit: usize) -> Effect {
        let Some(ch) = super::tray_win32::decode_character(&mut self.pointer.high_surrogate, unit)
        else {
            return Effect::None;
        };
        if ch.is_control() || self.pointer.popup_drag.is_some() {
            return Effect::None;
        }
        let closed = self.editor.input.dropdown.is_none();
        if closed {
            self.editor.edit(Action::Dropdown(kind), 0.0);
        }
        let found = self.match_choice_char(ch);
        if closed {
            let changed = found
                && self
                    .editor
                    .navigate_choice(&self.surface.renderer.locale, ChoiceKey::Accept);
            self.editor.input.dropdown = None;
            return self.choice_effect(kind, changed);
        }
        if found {
            Effect::Dropdown
        } else {
            Effect::None
        }
    }

    fn match_choice_char(&mut self, ch: char) -> bool {
        let last = self
            .pointer
            .choice_typed_at
            .replace(std::time::Instant::now());
        let prefix = &mut self.pointer.choice_prefix;
        if last.is_none_or(|t| t.elapsed().as_secs_f64() >= 1.0) {
            prefix.clear();
        }
        let locale = &self.surface.renderer.locale;
        prefix.push(ch);
        if self.editor.find_choice(locale, prefix, false) {
            return true;
        }
        prefix.pop();
        prefix.chars().eq([ch]) && self.editor.find_choice(locale, prefix, true)
    }

    fn choice_key(&mut self, key: u16) -> Effect {
        self.choice_key_with(key, super::tray_win32::modifiers())
    }

    fn choice_key_with(&mut self, key: u16, modifiers: crate::tray::Modifiers) -> Effect {
        let Some(popup) = self.editor.input.dropdown else {
            return Effect::None;
        };
        if self.pointer.popup_drag.is_some() {
            let _ = self.cancel_active_drag();
        }
        let plain = !modifiers.control && !modifiers.shift;
        let command = match key {
            VK_UP if plain => ChoiceKey::Up,
            VK_DOWN if plain => ChoiceKey::Down,
            VK_HOME if plain => ChoiceKey::Home,
            VK_END if plain => ChoiceKey::End,
            VK_NEXT if plain => ChoiceKey::PageDown,
            VK_PRIOR if plain => ChoiceKey::PageUp,
            VK_RETURN | VK_SPACE | VK_F4 => ChoiceKey::Accept,
            VK_ESCAPE => {
                self.editor.input.dropdown = None;
                self.pointer.choice_typed_at = None;
                self.pointer.choice_prefix.clear();
                return Effect::Paint;
            }
            _ => return Effect::None,
        };
        self.pointer.choice_typed_at = None;
        let changed = self
            .editor
            .navigate_choice(&self.surface.renderer.locale, command);
        if self.editor.input.dropdown.is_some() {
            return Effect::Dropdown;
        }
        self.choice_effect(popup.kind, changed)
    }

    fn focus_new_target(
        &mut self,
        store: &crate::settings::Preferences,
        next: Option<crate::canvas::Rect>,
    ) {
        self.editor.input.search = false;
        self.editor.reset_query_cursor();
        self.editor.input.entry = None;
        if let Some(rect) = next
            && let Some(action) = self.surface.renderer.focus_hit(rect)
        {
            if let Some(key) = self.surface.renderer.setting_badge_for_action(rect, action) {
                self.dismiss_setting_badge(store, key);
            }
            if matches!(
                action,
                Action::Search
                    | Action::Focus(_)
                    | Action::Number(_)
                    | Action::Input(_)
                    | Action::Priority(List::Lyrics, _)
            ) {
                self.editor.edit(action, 0.0);
            }
        }
        self.sync_caret_timer(true);
    }

    fn flush_pending_search(&mut self, store: &crate::settings::Preferences) -> Result<()> {
        if self.editor.input.pending_query.is_some() {
            self.stop_search_timer();
            self.surface.renderer.flush_search(&mut self.editor)?;
            if self.editor.searching() {
                self.load_presets(store)?;
            }
            self.paint(false)?;
        }
        Ok(())
    }

    fn priority_focus_for(&self, rect: Option<crate::canvas::Rect>) -> Option<(List, usize)> {
        rect.and_then(|r| match self.surface.renderer.focus_hit(r) {
            Some(Action::Priority(list @ (List::Controls | List::Tabs), slot)) => {
                Some((list, slot))
            }
            _ => None,
        })
    }

    fn tab_focus_with(
        &mut self,
        store: &crate::settings::Preferences,
        reverse: bool,
    ) -> Result<Effect> {
        self.pointer.choice_typed_at = None;
        self.pointer.choice_prefix.clear();
        if self.pointer.popup_drag.is_some() {
            let _ = self.cancel_active_drag();
        }
        self.flush_pending_search(store)?;
        self.pointer.high_surrogate = None;
        let committed = self.editor.finish_input();
        let next = self
            .surface
            .renderer
            .next_focus(&mut self.editor, reverse)?;
        self.editor.input.keyboard_focus = next;
        self.pointer.history_focus = false;
        self.pointer.priority_focus = self.priority_focus_for(next);
        self.focus_new_target(store, next);
        if next.is_none() && self.surface.renderer.history_focused_hit().is_some() {
            self.announce_history();
        }
        Ok(if committed {
            Effect::Preview
        } else {
            Effect::Paint
        })
    }

    fn dismiss_setting_badge(
        &mut self,
        store: &crate::settings::Preferences,
        key: &'static str,
    ) -> bool {
        if !self.editor.notices.unseen_settings.contains(key) {
            return false;
        }
        if !self.probe
            && let Err(error) = store.dismiss_setting(key)
        {
            crate::media::report(format_args!("Dismissing setting badge: {error}"));
            return false;
        }
        self.editor.notices.unseen_settings.remove(key)
    }

    fn reanchor_usage_scroll(&mut self, action: Action, before_y: f64) -> Result<()> {
        self.surface.renderer.draw(&self.editor)?;
        let after = self.find_matching_hit_y(action);
        if let Some(after_y) = after {
            let delta = after_y - before_y;
            if delta.abs() > 0.5 {
                self.editor
                    .shift_scroll_target(delta, self.surface.renderer.max_scroll);
            }
        }
        Ok(())
    }

    fn find_matching_hit_y(&self, action: Action) -> Option<f64> {
        let probe = |cand: Action| match (cand, action) {
            (Action::Toggle(a), Action::Toggle(b)) => std::ptr::fn_addr_eq(a, b),
            (Action::Choose(a, av), Action::Choose(b, bv)) => {
                std::ptr::fn_addr_eq(a, b) && av == bv
            }
            (Action::Slider(a), Action::Slider(b)) => a == b,
            (Action::ResetUsage, Action::ResetUsage) => true,
            _ => false,
        };
        self.surface
            .renderer
            .content_rect(probe)
            .map(|rect| rect[1])
    }

    fn cursor_at(&self, point: (f64, f64)) -> CursorKind {
        if self.editor.dragging_priority(None) || self.pointer.priority_drag.is_some() {
            return CursorKind::SizeNs;
        }
        let r = &self.surface.renderer;
        if r.history_open() && (r.history_dragging_scrollbar() || r.history_contains(point)) {
            return if r.history_dragging_scrollbar()
                || r.history_over_scrollbar(point)
                || r.history_hit(point).is_some()
            {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            };
        }
        if self.editor.input.dropdown.is_some() {
            return if r.hit(point).is_some() || r.dropdown_scrollbar(point).is_some() {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            };
        }
        match r.hit(point) {
            Some((_, Action::Priority(..))) => CursorKind::SizeNs,
            Some((_, Action::Search | Action::Input(_) | Action::Number(_) | Action::Focus(_))) => {
                CursorKind::IBeam
            }
            Some((_, Action::PromptBackground)) | None => CursorKind::Arrow,
            Some(_) => CursorKind::Hand,
        }
    }

    fn discord_tooltip(&self, point: (f64, f64)) -> Option<(u32, String, POINT)> {
        let (rect, text) = self.surface.renderer.sidebar_discord_tooltip(point)?;
        let width = f64::from(self.surface.renderer.image.width()) / self.surface.scale;
        let cx = rect[0] + rect[2] * 0.5;
        let x = if self.surface.renderer.rtl {
            width - cx
        } else {
            cx
        };
        let mut pt = POINT {
            x: vnotch_core::platform::round_to_i32_ties_even(x * self.surface.scale),
            y: vnotch_core::platform::round_to_i32_ties_even(
                (rect[1] + rect[3]) * self.surface.scale,
            ),
        };
        // SAFETY: ClientToScreen translates this live UI-thread dialog point in place.
        unsafe {
            if ClientToScreen(self.hwnd, &raw mut pt) == 0 {
                return None;
            }
        }
        Some((100, text, pt))
    }

    fn update_cursor(&self, point: Option<(f64, f64)>) {
        let next = point.map_or(CursorKind::Arrow, |pt| self.cursor_at(pt));
        if SETTINGS_CURSOR.replace(next) != next && !self.probe {
            // SAFETY: Updates cursor immediately on the owning UI thread.
            unsafe {
                SetCursor(LoadCursorW(ptr::null_mut(), cursor_resource(next)));
            }
        }
    }

    fn show_text_context_menu(&mut self, point: (f64, f64)) -> Result<Effect> {
        if self.probe || (!self.editor.input.search && self.editor.input.entry.is_none()) {
            return Ok(Effect::None);
        }
        let masked = self
            .editor
            .input
            .entry
            .is_some_and(|field| self.editor.masked(field));
        let has_sel = !self.editor.copy_selection().is_empty();
        let has_text = if self.editor.input.search {
            !self.editor.search_input().is_empty()
        } else {
            self.editor
                .input
                .entry
                .is_some_and(|f| !self.editor.entry_text(f).is_empty())
        };
        let cmd = self.popup_text_menu(point, (masked, has_sel, has_text));
        self.run_text_menu_command(cmd)
    }

    fn popup_text_menu(
        &self,
        point: (f64, f64),
        (masked, has_sel, has_text): (bool, bool, bool),
    ) -> i32 {
        let px = |v: f64| vnotch_core::platform::round_to_i32_ties_even(v * self.surface.scale);
        let mut screen = POINT {
            x: px(point.0),
            y: px(point.1),
        };
        let items = text_menu_items(
            &self.surface.renderer.locale,
            (self.editor.can_undo(), self.editor.can_redo()),
            (masked, has_sel, has_text),
        );
        let rtl_flag = if self.surface.renderer.rtl {
            TPM_LAYOUTRTL_FLAG
        } else {
            0
        };
        // SAFETY: Menu lifecycle and ClientToScreen run synchronously on the owning UI thread.
        unsafe {
            ClientToScreen(self.hwnd, &raw mut screen);
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return 0;
            }
            for (id, label, enabled) in items {
                if id == 0 {
                    AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
                } else {
                    let flags = MF_STRING | if enabled { 0 } else { MF_GRAYED };
                    AppendMenuW(menu, flags, id, wide(&label).as_ptr());
                }
            }
            let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON | rtl_flag;
            let chosen = TrackPopupMenuEx(menu, flags, screen.x, screen.y, self.hwnd, ptr::null());
            DestroyMenu(menu);
            chosen
        }
    }

    fn run_text_menu_command(&mut self, cmd: i32) -> Result<Effect> {
        match cmd {
            1 => self.apply_undo_redo(false),
            2 => self.apply_undo_redo(true),
            3 => self.apply_cut_or_copy(true),
            4 => self.apply_cut_or_copy(false),
            5 => self.apply_paste(),
            6 => {
                if self.editor.input.search {
                    self.editor.select_query_all();
                } else {
                    self.editor.select_entry_all();
                }
                self.sync_caret_timer(true);
                Ok(Effect::Paint)
            }
            _ => Ok(Effect::None),
        }
    }

    fn apply_undo_redo(&mut self, redo: bool) -> Result<Effect> {
        let (changed, preview) = if redo {
            self.editor.redo_text()
        } else {
            self.editor.undo_text()
        };
        if !changed {
            return Ok(Effect::None);
        }
        if self.editor.input.search {
            return self.schedule_search();
        }
        Ok(if preview {
            Effect::Preview
        } else {
            Effect::Paint
        })
    }

    fn apply_cut_or_copy(&mut self, cut: bool) -> Result<Effect> {
        let selected = self.editor.copy_selection();
        if self.probe || selected.is_empty() {
            return Ok(Effect::None);
        }
        if let Err(error) = super::tray_win32::copy_text(self.hwnd, selected) {
            crate::media::report(format_args!("Settings copy: {error}"));
            return Ok(Effect::None);
        }
        if !cut {
            return Ok(Effect::None);
        }
        if self.editor.input.entry.is_some() {
            return Ok(self.delete_entry(QueryMove::Left, false));
        }
        self.edit_search("\u{8}")
    }

    fn apply_paste(&mut self) -> Result<Effect> {
        if self.probe {
            return Ok(Effect::None);
        }
        match super::tray_win32::paste(self.hwnd) {
            Ok(value) => {
                let text = zeroize::Zeroizing::new(value);
                if self.editor.input.search {
                    return self.edit_search(&text);
                }
                Ok(if self.editor.insert_text(&text) {
                    Effect::Preview
                } else {
                    Effect::Paint
                })
            }
            Err(error) => {
                crate::media::report(format_args!("Settings paste: {error}"));
                Ok(Effect::None)
            }
        }
    }

    fn text_key_with(&mut self, key: u16, (word, extend): (bool, bool)) -> Result<Option<Effect>> {
        let direction = match key {
            VK_LEFT => QueryMove::Left,
            VK_RIGHT => QueryMove::Right,
            VK_HOME => QueryMove::Home,
            VK_END => QueryMove::End,
            VK_DELETE if self.editor.input.entry.is_some() => {
                return Ok(Some(self.delete_entry(QueryMove::Right, word)));
            }
            VK_DELETE => {
                return Ok(Some(if self.editor.delete_query(word) {
                    self.schedule_search()?
                } else {
                    Effect::None
                }));
            }
            _ => return Ok(None),
        };
        if self.editor.input.search {
            self.editor.move_query(direction, (word, extend));
        } else {
            self.editor.move_entry(direction, (word, extend));
        }
        self.sync_caret_timer(true);
        Ok(Some(Effect::Paint))
    }

    fn slider_key(&mut self, key: u16, slider: crate::settings_editor::Slider) -> Option<Effect> {
        let renderer = &self.surface.renderer;
        let (min, max, step) = slider.range();
        let current = slider.read(&self.editor.data);
        let large = ((max - min) / 10 / step).max(1) * step;
        let next = match key {
            VK_HOME => min,
            VK_END => max,
            VK_PRIOR => current + large,
            VK_NEXT => current - large,
            VK_LEFT if renderer.rtl => current + step,
            VK_RIGHT if renderer.rtl => current - step,
            VK_LEFT | VK_DOWN => current - step,
            VK_RIGHT | VK_UP => current + step,
            _ => return None,
        };
        let clamped = next.clamp(min, max);
        let fraction = f64::from(clamped - min) / f64::from(max - min);
        self.editor.edit(Action::Slider(slider), fraction);
        if !self.probe && (clamped != current || slider == crate::settings_editor::Slider::Volume) {
            crate::sounds::play(
                &self.editor.data,
                vnotch_core::audio::InteractionCue::Slider,
            );
        }
        Some(Effect::Preview)
    }

    fn priority_key(&mut self, key: u16, list: List, source: usize) -> Result<Option<Effect>> {
        let target = match key {
            VK_UP => source.saturating_sub(1),
            VK_DOWN => source + 1,
            _ => return Ok(None),
        };
        if !self.editor.edit(
            Action::Move {
                list,
                source,
                target,
            },
            0.0,
        ) {
            return Ok(None);
        }
        self.pointer.priority_focus = Some((list, target));
        self.surface.renderer.draw(&self.editor)?;
        self.editor.input.keyboard_focus = self.surface.renderer.priority_row(list, target);
        Ok(Some(Effect::Preview))
    }

    fn cancel_active_drag(&mut self) -> Option<Effect> {
        let priority = self.pointer.priority_drag.take().is_some();
        let slider = self.editor.input.drag.take().is_some();
        let scroll = self.editor.input.scroll_drag.take().is_some();
        let popup = self.pointer.popup_drag.take().is_some();
        let history_scroll = self.surface.renderer.history_scrollbar_release();
        let text_drag = self.pointer.selecting_entry.take().is_some()
            | std::mem::take(&mut self.pointer.selecting_query);
        if !priority && !slider && !scroll && !popup && !history_scroll && !text_drag {
            return None;
        }
        // SAFETY: Only release mouse capture if owned by this dialog HWND.
        unsafe {
            if GetCapture() == self.hwnd {
                ReleaseCapture();
            }
        }
        if slider {
            self.surface.renderer.release_slider_drag();
        }
        if popup {
            self.surface.renderer.dropdown_thumb_state(None, false);
        }
        if scroll {
            self.surface.renderer.set_main_thumb_state(None, false);
        }
        Some(if priority && self.editor.finish_priority_drag(true) {
            Effect::Preview
        } else {
            Effect::Paint
        })
    }

    fn lyrics_group_key(&mut self, key: u16) -> Result<Option<Effect>> {
        let last = crate::settings_editor::order(&self.editor.data, List::Lyrics)
            .len()
            .saturating_sub(1);
        let target = match key {
            VK_HOME => 0,
            VK_UP => self.editor.provider.saturating_sub(1),
            VK_DOWN => (self.editor.provider + 1).min(last),
            VK_END => last,
            _ => return Ok(None),
        };
        let focused = self.surface.renderer.focus_matching(
            &mut self.editor,
            |a| matches!(a, Action::Priority(List::Lyrics, i) if i == target),
        )?;
        if focused.is_some() {
            self.editor.input.keyboard_focus = focused;
            self.editor
                .edit(Action::Priority(List::Lyrics, target), 0.0);
        }
        Ok(Some(Effect::Paint))
    }

    fn next_group_target(
        &mut self,
        rect: crate::canvas::Rect,
        forward: bool,
    ) -> Result<Option<crate::canvas::Rect>> {
        use crate::settings_editor::SWATCHES;
        let renderer = &mut self.surface.renderer;
        match renderer.focus_hit(rect) {
            Some(Action::Swatch(row, index)) => {
                let step = if forward { 1 } else { SWATCHES.len() - 1 };
                let next = (index + step) % SWATCHES.len();
                renderer.focus_matching(
                    &mut self.editor,
                    |a| matches!(a, Action::Swatch(r, i) if r == row && i == next),
                )
            }
            Some(Action::Choose(field, value)) => renderer.focus_matching(
                &mut self.editor,
                |a| matches!(a, Action::Choose(f, v) if std::ptr::fn_addr_eq(f, field) && value != v),
            ),
            _ => Ok(None),
        }
    }

    fn group_key(&mut self, key: u16) -> Result<Option<Effect>> {
        let Some(rect) = self.editor.input.keyboard_focus else {
            return Ok(None);
        };
        if self.surface.renderer.lyrics_focused(&self.editor) {
            return self.lyrics_group_key(key);
        }
        let forward = match key {
            VK_RIGHT => !self.surface.renderer.rtl,
            VK_LEFT => self.surface.renderer.rtl,
            VK_UP => false,
            VK_DOWN => true,
            _ => return Ok(None),
        };
        let Some(target) = self.next_group_target(rect, forward)? else {
            return Ok(None);
        };
        let Some(action @ (Action::Swatch(..) | Action::Choose(..))) =
            self.surface.renderer.focus_hit(target)
        else {
            return Ok(None);
        };
        self.editor.input.keyboard_focus = Some(target);
        Ok(Some(if self.editor.edit(action, 0.0) {
            Effect::Preview
        } else {
            Effect::Paint
        }))
    }

    fn handle_dropdown_wheel(&mut self, msg: &MSG, scale: f64, wheel: i16) -> Result<Effect> {
        let Some(popup) = &mut self.editor.input.dropdown else {
            return Ok(Effect::None);
        };
        let rect = bounds(self.hwnd)?;
        let pos = super::unpack(msg.lParam.cast_unsigned());
        let local = (
            f64::from(pos.x - rect.left) / scale,
            f64::from(pos.y - rect.top) / scale,
        );
        let renderer = &self.surface.renderer;
        if !renderer
            .entrance_point(local)
            .is_some_and(|p| renderer.dropdown_contains(p))
        {
            return Ok(Effect::None);
        }
        popup.wheel(wheel);
        Ok(Effect::Dropdown)
    }

    fn handle_wheel(&mut self, msg: &MSG, scale: f64) -> Result<Effect> {
        let raw = crate::window::coalesce_wheel_delta(self.hwnd, msg);
        if raw == 0 {
            return Ok(Effect::None);
        }
        let wheel = i16::try_from(raw.clamp(i32::from(i16::MIN), i32::from(i16::MAX))).unwrap_or(0);
        if self.editor.input.dropdown.is_some() {
            return self.handle_dropdown_wheel(msg, scale, wheel);
        }
        self.editor.input.keyboard_focus = None;
        self.pointer.priority_focus = None;
        if self.surface.renderer.history_open() {
            // WM_MOUSEWHEEL reports screen coordinates, unlike button messages.
            let rect = bounds(self.hwnd)?;
            let local = (
                f64::from(msg.pt.x - rect.left) / scale,
                f64::from(msg.pt.y - rect.top) / scale,
            );
            let renderer = &mut self.surface.renderer;
            let changed = renderer
                .entrance_point(local)
                .is_some_and(|p| renderer.history_scroll(p, wheel));
            let smooth = !renderer.reduced_motion && renderer.history_scrolling();
            return Ok(if changed && !smooth {
                Effect::Paint
            } else {
                Effect::None
            });
        }
        self.editor.wheel(wheel, self.surface.renderer.max_scroll);
        Ok(Effect::None)
    }

    fn focus_key(
        &mut self,
        key: u16,
        store: &crate::settings::Preferences,
    ) -> Result<Option<Effect>> {
        self.focus_key_with(key, store, super::tray_win32::modifiers())
    }

    fn focus_key_with(
        &mut self,
        key: u16,
        store: &crate::settings::Preferences,
        modifiers: crate::tray::Modifiers,
    ) -> Result<Option<Effect>> {
        if key == VK_TAB {
            return self.tab_focus_with(store, modifiers.shift).map(Some);
        }
        if matches!(key, VK_SPACE | VK_RETURN)
            && let Some(hit) = self.surface.renderer.history_focused_hit()
        {
            return Ok(Some(self.activate_history(hit)));
        }
        if self.editor.input.search || self.editor.input.entry.is_some() {
            return self.text_key_with(key, (modifiers.control, modifiers.shift));
        }
        if (modifiers.control || modifiers.shift)
            && matches!(
                key,
                VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END | VK_PRIOR | VK_NEXT
            )
        {
            return Ok(None);
        }
        if matches!(key, VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END)
            && let Some(effect) = self.group_key(key)?
        {
            return Ok(Some(effect));
        }
        if let Some((list, source)) = self.pointer.priority_focus
            && matches!(key, VK_UP | VK_DOWN)
        {
            return self.priority_key(key, list, source);
        }
        self.focus_control_key(key, store)
    }

    fn dropdown_arrow_key(&mut self, kind: Choice, key: u16) -> Effect {
        let direction = match key {
            VK_LEFT if self.surface.renderer.rtl => VK_DOWN,
            VK_RIGHT if self.surface.renderer.rtl => VK_UP,
            VK_LEFT => VK_UP,
            VK_RIGHT => VK_DOWN,
            _ => key,
        };
        self.editor.edit(Action::Dropdown(kind), 0.0);
        self.choice_key_with(direction, crate::tray::Modifiers::default());
        self.choice_key_with(VK_RETURN, crate::tray::Modifiers::default())
    }

    fn focus_control_key(
        &mut self,
        key: u16,
        store: &crate::settings::Preferences,
    ) -> Result<Option<Effect>> {
        let Some(rect) = self.editor.input.keyboard_focus else {
            return Ok(None);
        };
        match self.surface.renderer.focus_hit(rect) {
            Some(Action::Dropdown(kind))
                if matches!(key, VK_UP | VK_DOWN | VK_HOME | VK_END | VK_LEFT | VK_RIGHT) =>
            {
                Ok(Some(self.dropdown_arrow_key(kind, key)))
            }
            Some(Action::Dropdown(_)) if matches!(key, VK_F4 | VK_SPACE | VK_RETURN) => {
                self.surface.renderer.set_dropdown_from_keyboard(true);
                self.activate((rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0), store)
                    .map(Some)
            }
            Some(Action::Slider(slider)) => Ok(self.slider_key(key, slider)),
            Some(Action::Priority(list @ (List::Controls | List::Tabs), source))
                if matches!(key, VK_UP | VK_DOWN) =>
            {
                self.priority_key(key, list, source)
            }
            Some(Action::Search | Action::Focus(_) | Action::Number(_) | Action::Input(_))
            | None => Ok(None),
            Some(_) if matches!(key, VK_SPACE | VK_RETURN) => self
                .activate((rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0), store)
                .map(Some),
            Some(_) => Ok(None),
        }
    }

    fn history_nav_key(&mut self, key: u16, modifiers: crate::tray::Modifiers) -> Effect {
        if !modifiers.shift && !modifiers.control && self.surface.renderer.history_key(key) {
            self.announce_history();
            Effect::Paint
        } else {
            Effect::None
        }
    }

    fn handle_focus_loss(&mut self) -> Effect {
        self.timers.window_focused = false;
        self.surface.renderer.set_shadow_hold(false);
        self.pointer.choice_typed_at = None;
        self.pointer.choice_prefix.clear();
        self.pointer.click_streak = ClickStreak::default();
        let caret_changed = self.surface.renderer.caret_visible
            && (self.editor.input.entry.is_some() || self.editor.input.search);
        self.sync_caret_timer(false);
        let had_popup = self.editor.input.dropdown.take().is_some();
        let had_press =
            self.pointer.pressed.take().is_some() | self.pointer.pressed_history.take().is_some();
        let control_press = self.surface.renderer.cancel_control_press();
        let history_press = self.surface.renderer.history_pointer(None, None);
        let drag = self.cancel_active_drag();
        if had_press {
            // SAFETY: Release mouse capture owned by this dialog when window loses focus.
            unsafe {
                if GetCapture() == self.hwnd {
                    ReleaseCapture();
                }
            }
        }
        if let Some(effect) = drag {
            return effect;
        }
        if caret_changed || had_popup || control_press || history_press {
            Effect::Paint
        } else {
            Effect::None
        }
    }

    fn handle_escape(&mut self) -> Result<Effect> {
        if let Some(effect) = self.cancel_active_drag() {
            return Ok(effect);
        }
        if self.editor.input.dropdown.take().is_some() {
            self.pointer.choice_typed_at = None;
            self.pointer.choice_prefix.clear();
            return Ok(Effect::Paint);
        }
        if self.surface.renderer.history_open() {
            if !self.editor.input.search {
                return Ok(self.activate_history(HistoryHit::Back));
            }
            if !self.editor.search_input().is_empty() {
                return self.clear_search();
            }
            self.editor.input.search = false;
            self.editor.reset_query_cursor();
            self.editor.input.keyboard_focus = None;
            self.sync_caret_timer(false);
            return Ok(Effect::Paint);
        }
        if !self.editor.search_input().is_empty() && self.editor.input.entry.is_none() {
            return self.clear_search();
        }
        if self.editor.cancel_entry_edit() {
            self.editor.input.keyboard_focus = None;
            self.pointer.priority_focus = None;
            self.sync_caret_timer(false);
            return Ok(Effect::Paint);
        }
        Ok(Effect::Close)
    }

    fn delete_entry(&mut self, direction: QueryMove, word: bool) -> Effect {
        if self.editor.entry_range().is_empty() {
            self.editor.move_entry(direction, (word, true));
        }
        if self.editor.entry_range().is_empty() {
            return Effect::None;
        }
        if self.editor.character('\u{8}') {
            Effect::Preview
        } else {
            Effect::Paint
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep the dialog message dispatch and default window procedure together"
    )]
    fn event(
        &mut self,
        msg: &MSG,
        store: &crate::settings::Preferences,
        view: &super::MainView,
    ) -> Result<Effect> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{WM_LBUTTONDBLCLK, WM_SYSKEYDOWN};
        if self.closing {
            if !is_blocked_while_closing(msg.message) {
                // SAFETY: Non-input system messages still route to the dialog window procedure.
                unsafe { DispatchMessageW(msg) };
            }
            return Ok(Effect::None);
        }
        let [x0, x1, y0, y1, ..] = msg.lParam.to_le_bytes();
        let scale = self.surface.scale;
        let point = (
            f64::from(i16::from_le_bytes([x0, x1])) / scale,
            f64::from(i16::from_le_bytes([y0, y1])) / scale,
        );
        let point = self
            .surface
            .renderer
            .entrance_point(point)
            .unwrap_or((-1.0, -1.0));
        if matches!(
            msg.message,
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_KEYDOWN | WM_CHAR
        ) {
            self.timers.window_focused = true;
        }
        if matches!(msg.message, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK) {
            self.surface.renderer.set_shadow_hold(true);
        }
        if matches!(msg.message, WM_KEYDOWN | WM_CHAR) && !self.pointer.composing {
            self.pointer.click_streak = ClickStreak::default();
        }
        match msg.message {
            WM_TIMER if msg.wParam == SEARCH => {
                if self.editor.input.pending_query.is_some()
                    && self.surface.renderer.waiting_for_search()
                {
                    return Ok(Effect::None);
                }
                self.stop_search_timer();
                if self.editor.input.pending_query.is_none() {
                    return Ok(Effect::None);
                }
                self.surface.renderer.flush_search(&mut self.editor)?;
                if self.editor.searching() {
                    self.load_presets(store)?;
                }
                return Ok(Effect::Paint);
            }
            WM_TIMER if msg.wParam == MODEL => return Ok(self.poll_model()),
            WM_TIMER if msg.wParam == HARDWARE => return Ok(self.poll_hardware()),
            WM_TIMER if msg.wParam == PRESET_LOAD => return Ok(self.poll_presets()),
            WM_TIMER if msg.wParam == HIDE_PROFILE_STATUS => {
                // SAFETY: This one-shot preset status timer belongs to the current HWND.
                unsafe { KillTimer(self.hwnd, HIDE_PROFILE_STATUS) };
                if self.editor.notices.profile_status.take().is_none() {
                    return Ok(Effect::None);
                }
            }
            WM_TIMER if msg.wParam == HISTORY => return Ok(self.poll_history()),
            WM_TIMER if msg.wParam == CLEANUP => return Ok(self.poll_cleanup()),
            WM_TIMER if msg.wParam == FEEDBACK => {
                self.schedule_feedback();
                return Ok(Effect::Paint);
            }
            WM_TIMER if msg.wParam == TRANSFER => return Ok(self.poll_transfer()),
            WM_TIMER if msg.wParam == HIDE_STATUS => {
                // SAFETY: This status timer belongs to the current window.
                unsafe { KillTimer(self.hwnd, HIDE_STATUS) };
                self.editor.notices.transfer_status = None;
            }
            WM_TIMER if msg.wParam == BATTERIES => return Ok(self.poll_batteries()),
            WM_TIMER if msg.wParam == DEVICES => return self.poll_devices(),
            WM_TIMER if msg.wParam == USAGE_JOB => return Ok(self.poll_usage()),
            WM_TIMER if msg.wParam == ANNOUNCEMENTS => return Ok(self.poll_announcements()),
            WM_TIMER if msg.wParam == STAR => {
                if !self.timers.star_active || self.surface.renderer.reduced_motion {
                    self.sync_star_timer();
                    return Ok(Effect::None);
                }
                let now = std::time::Instant::now();
                let dt = self
                    .timers
                    .star_tick
                    .replace(now)
                    .map_or(1.0 / 24.0, |last| last.elapsed().as_secs_f64().min(0.1));
                self.surface.renderer.advance_star(dt);
                return Ok(Effect::Paint);
            }
            WM_TIMER if msg.wParam == CARET => {
                if !self.editor.input.search && self.editor.input.entry.is_none() {
                    self.sync_caret_timer(false);
                    return Ok(Effect::None);
                }
                self.surface.renderer.caret_visible = !self.surface.renderer.caret_visible;
                return Ok(Effect::Paint);
            }
            WM_TIMER if msg.wParam == USAGE => {
                self.refresh_usage(view)?;
                return Ok(Effect::None);
            }
            WM_TIMER if msg.wParam == SAVING => return Ok(self.poll()),
            DEVICES_CHANGED => self.devices_changed(WM_DEVICECHANGE)?,
            REPOSITION => {
                if msg.wParam != 0 {
                    self.devices_changed(WM_DISPLAYCHANGE)?;
                }
                let mut next = surface(self.hwnd, monitor_work(bounds(self.hwnd)?)?)?;
                next.renderer.resume_motion(&mut self.surface.renderer);
                self.surface = next;
            }
            IME_START => {
                self.pointer.composing = true;
                self.sync_ime_position();
                return Ok(Effect::None);
            }
            WM_IME_STARTCOMPOSITION => {
                self.pointer.composing = true;
                self.sync_ime_position();
                // SAFETY: Forward to DefWindowProcW so Windows manages the IME UI.
                unsafe {
                    DispatchMessageW(msg);
                }
                return Ok(Effect::None);
            }
            WM_IME_ENDCOMPOSITION => {
                self.pointer.composing = false;
                self.pointer.high_surrogate = None;
                // SAFETY: Forward to DefWindowProcW so Windows closes the IME UI.
                unsafe {
                    DispatchMessageW(msg);
                }
                return Ok(Effect::None);
            }
            FOCUS_GAINED | WM_SETFOCUS => {
                self.timers.window_focused = true;
                self.sync_caret_timer(true);
                return Ok(Effect::Paint);
            }
            IME_END | IME_RESET | WM_KILLFOCUS => {
                self.pointer.composing = false;
                self.pointer.high_surrogate = None;
                if msg.message != IME_END {
                    return Ok(self.handle_focus_loss());
                }
                return Ok(Effect::None);
            }
            _ if (self.jobs.transfer.is_some() || self.editor.input.pending.is_some())
                && matches!(
                    msg.message,
                    CANCEL
                        | WM_CLOSE
                        | WM_LBUTTONDOWN
                        | WM_LBUTTONDBLCLK
                        | WM_RBUTTONUP
                        | WM_CONTEXTMENU
                        | WM_KEYDOWN
                        | WM_SYSKEYDOWN
                        | WM_CHAR
                        | WM_MOUSEWHEEL
                ) =>
            {
                return Ok(Effect::None);
            }
            CANCEL | WM_CLOSE => {
                self.cancel_ime_composition();
                return Ok(Effect::Close);
            }
            WM_LBUTTONDBLCLK
                if let Some((_, Action::Priority(List::Lyrics, source))) =
                    self.surface.renderer.hit(point) =>
            {
                let target = if source == 0 { 1 } else { source - 1 };
                self.editor.edit(
                    Action::Move {
                        list: List::Lyrics,
                        source,
                        target,
                    },
                    0.0,
                );
                self.editor.input.keyboard_focus = self.surface.renderer.lyrics_row(target);
                return Ok(Effect::Preview);
            }
            WM_SYSKEYDOWN
                if msg.lParam & (1 << 29) != 0
                    && matches!(u16::try_from(msg.wParam)?, VK_UP | VK_DOWN)
                    && !self.pointer.composing
                    && self.focused_choice().is_some() =>
            {
                if self.editor.input.dropdown.is_some() {
                    return Ok(self.choice_key(VK_F4));
                }
                return Ok(self.focus_key(VK_F4, store)?.unwrap_or(Effect::None));
            }
            WM_SYSKEYDOWN
                if msg.lParam & (1 << 29) != 0
                    && matches!(u16::try_from(msg.wParam)?, VK_UP | VK_DOWN)
                    && self.surface.renderer.lyrics_focused(&self.editor) =>
            {
                let source = self.editor.provider;
                let target = if msg.wParam == usize::from(VK_UP) {
                    source.saturating_sub(1)
                } else {
                    source + 1
                };
                if self.editor.edit(
                    Action::Move {
                        list: List::Lyrics,
                        source,
                        target,
                    },
                    0.0,
                ) {
                    self.editor.input.keyboard_focus = self.surface.renderer.lyrics_row(target);
                    return Ok(Effect::Preview);
                }
                return Ok(Effect::None);
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                self.cancel_ime_composition();
                self.surface.renderer.clear_history_focus();
                if self.editor.input.dropdown.is_none() {
                    self.editor.input.keyboard_focus = None;
                }
                self.pointer.priority_focus = None;
                if let Some((rect, Action::Search)) = self.surface.renderer.hit(point) {
                    self.editor.input.keyboard_focus = Some(rect);
                    let position = self
                        .surface
                        .renderer
                        .search_position(&self.editor, point.0)?;
                    let was_search = self.editor.input.search;
                    let changed = !was_search && self.editor.edit(Action::Search, 0.0);
                    if !was_search {
                        self.pointer.click_streak = ClickStreak::default();
                    }
                    self.pointer.history_focus = false;
                    let clicks = self
                        .pointer
                        .click_streak
                        .register(point, msg.message == WM_LBUTTONDBLCLK);
                    if was_search && clicks == 2 {
                        self.editor.select_query_word(position);
                        self.pointer.selecting_query = false;
                        self.sync_caret_timer(true);
                        return Ok(Effect::Paint);
                    }
                    if was_search && clicks == 3 {
                        self.editor.select_query_all();
                        self.pointer.selecting_query = false;
                        self.sync_caret_timer(true);
                        return Ok(Effect::Paint);
                    }
                    let extend = was_search && super::tray_win32::modifiers().shift;
                    self.editor.place_query(position, extend);
                    // SAFETY: This HWND owns the gesture through release or lost capture.
                    unsafe {
                        SetCapture(self.hwnd);
                    }
                    self.pointer.selecting_query = true;
                    self.sync_caret_timer(true);
                    return Ok(if changed {
                        Effect::Preview
                    } else {
                        Effect::Paint
                    });
                }
                if let Some(field) = self.editor.input.entry
                    && self
                        .surface
                        .renderer
                        .hit(point)
                        .and_then(|(_, action)| action.entry())
                        != Some(field)
                    && matches!(
                        field,
                        crate::settings_editor::Entry::UsageColor(_)
                            | crate::settings_editor::Entry::NotchColor(_)
                            | crate::settings_editor::Entry::Number(_)
                    )
                {
                    let changed = self.editor.finish_input();
                    let effect = self.press((point, msg.message == WM_LBUTTONDBLCLK), store)?;
                    return Ok(match effect {
                        Effect::None | Effect::Paint if changed => Effect::Preview,
                        Effect::None => Effect::Paint,
                        other => other,
                    });
                }
                // Flush any pending search before a click can target a stale result.
                if self.editor.input.pending_query.is_some() {
                    if matches!(
                        self.surface.renderer.hit(point),
                        Some((_, Action::ClearSearch))
                    ) {
                        return self.clear_search();
                    }
                    if self.surface.renderer.waiting_for_search() {
                        return match self.surface.renderer.hit(point) {
                            Some((_, Action::Page(_) | Action::Close | Action::Search)) => {
                                self.press((point, msg.message == WM_LBUTTONDBLCLK), store)
                            }
                            _ => Ok(Effect::None),
                        };
                    }
                    self.stop_search_timer();
                    self.surface.renderer.flush_search(&mut self.editor)?;
                    if self.editor.searching() {
                        self.load_presets(store)?;
                    }
                    self.paint(false)?;
                }
                return self.press((point, msg.message == WM_LBUTTONDBLCLK), store);
            }
            WM_RBUTTONUP | WM_CONTEXTMENU => {
                self.cancel_ime_composition();
                if self.editor.input.dropdown.is_some() {
                    return Ok(self.choice_key(VK_ESCAPE));
                }
                if msg.message == WM_CONTEXTMENU {
                    let Some(rect) = self
                        .editor
                        .input
                        .keyboard_focus
                        .or_else(|| self.surface.renderer.active_text_rect(&self.editor))
                    else {
                        return Ok(Effect::None);
                    };
                    let x = rect[0] + 12.0;
                    let x = if self.surface.renderer.rtl {
                        f64::from(self.surface.renderer.image.width()) / scale - x
                    } else {
                        x
                    };
                    return self.show_text_context_menu((x, rect[1] + rect[3] * 0.5));
                }
                let Some((rect, action)) = self.surface.renderer.hit(point) else {
                    return Ok(Effect::None);
                };
                let same_field = match action {
                    Action::Search => self.editor.input.search,
                    _ if action.entry().is_some() => self.editor.input.entry == action.entry(),
                    _ => return Ok(Effect::None),
                };
                self.surface.renderer.clear_history_focus();
                self.pointer.click_streak = ClickStreak::default();
                self.editor.input.keyboard_focus = Some(rect);
                let changed = !same_field && self.editor.edit(action, 0.0);
                if !same_field {
                    self.sync_caret_timer(true);
                }
                let local = (
                    f64::from(i16::from_le_bytes([x0, x1])) / scale,
                    f64::from(i16::from_le_bytes([y0, y1])) / scale,
                );
                let effect = self.show_text_context_menu(local)?;
                return Ok(match effect {
                    Effect::None | Effect::Paint if changed => Effect::Preview,
                    Effect::None if !same_field => Effect::Paint,
                    other => other,
                });
            }
            WM_MOUSEMOVE if self.surface.renderer.history_dragging_scrollbar() => {
                let moved = self.surface.renderer.history_scrollbar_drag(point);
                return Ok(if moved { Effect::Paint } else { Effect::None });
            }
            WM_MOUSEMOVE if self.pointer.priority_drag.is_some() => {
                let (repaint, preview) = self.editor.update_priority_drag(point.1);
                return Ok(if preview {
                    Effect::Preview
                } else if repaint {
                    Effect::Paint
                } else {
                    Effect::None
                });
            }
            WM_MOUSEMOVE
                if let (Some(rect), Some(field)) =
                    (self.pointer.selecting_entry, self.editor.input.entry) =>
            {
                let position =
                    self.surface
                        .renderer
                        .entry_position(&self.editor, field, (rect, point.0))?;
                if position == self.editor.entry_caret() {
                    return Ok(Effect::None);
                }
                self.editor.place_entry(position, true);
                self.sync_caret_timer(true);
                return Ok(Effect::Paint);
            }
            WM_MOUSEMOVE if self.pointer.selecting_query => {
                let position = self
                    .surface
                    .renderer
                    .search_position(&self.editor, point.0)?;
                if position == self.editor.query_caret() {
                    return Ok(Effect::None);
                }
                self.editor.place_query(position, true);
                self.sync_caret_timer(true);
                return Ok(Effect::Paint);
            }
            WM_MOUSEMOVE | super::WM_MOUSELEAVE if self.editor.input.dropdown.is_some() => {
                return self.dropdown_pointer(point, msg.message == WM_MOUSEMOVE);
            }
            WM_MOUSEMOVE if self.editor.input.scroll_drag.is_some() => {
                self.editor
                    .drag_scroll(point.1, self.surface.renderer.max_scroll);
                return Ok(Effect::Paint);
            }
            WM_KEYDOWN if self.pointer.composing => {
                // SAFETY: Translate and dispatch so IMM32/TSF processes composition keys.
                unsafe {
                    TranslateMessage(msg);
                    DispatchMessageW(msg);
                }
                return Ok(Effect::None);
            }
            WM_KEYDOWN
                if (self.editor.input.dropdown.is_none() || msg.wParam == usize::from(VK_TAB))
                    && let Some(effect) = self.focus_key(u16::try_from(msg.wParam)?, store)? =>
            {
                return Ok(effect);
            }
            WM_KEYDOWN
                if self.surface.renderer.history_open()
                    && !self.editor.input.search
                    && self.editor.input.keyboard_focus.is_none()
                    && matches!(
                        u16::try_from(msg.wParam)?,
                        VK_UP | VK_DOWN | VK_HOME | VK_END
                    ) =>
            {
                return Ok(self
                    .history_nav_key(u16::try_from(msg.wParam)?, super::tray_win32::modifiers()));
            }
            WM_KEYDOWN if self.editor.input.dropdown.is_some() => {
                let effect = self.choice_key(u16::try_from(msg.wParam)?);
                if matches!(effect, Effect::None) {
                    // SAFETY: Preserve the active keyboard layout and dead keys for TextSearch.
                    unsafe { TranslateMessage(msg) };
                }
                return Ok(effect);
            }
            WM_MOUSEMOVE => {
                if let Some((rect, slider)) = self.editor.input.drag {
                    let stretched = self
                        .surface
                        .renderer
                        .set_slider_drag(Some((slider, rect, point.0)));
                    if self
                        .editor
                        .edit(Action::Slider(slider), (point.0 - rect[0]) / rect[2])
                    {
                        return Ok(Effect::Preview);
                    }
                    if stretched {
                        return Ok(Effect::Paint);
                    }
                }
                return Ok(Effect::None);
            }
            WM_EXITSIZEMOVE | SIZE_MOVE_END => {
                self.surface.renderer.set_shadow_hold(false);
                return Ok(Effect::None);
            }
            WM_LBUTTONUP | RELEASE => {
                if msg.message == WM_LBUTTONUP {
                    self.surface.renderer.set_shadow_hold(false);
                }
                return self.release(msg, point, store);
            }
            WM_MOUSEWHEEL => return self.handle_wheel(msg, scale),
            WM_CHAR if self.pointer.composing && (msg.wParam < 32 || msg.wParam == 127) => {
                return Ok(Effect::None);
            }
            WM_CHAR if msg.wParam == 27 => return self.handle_escape(),
            WM_CHAR
                if !self.pointer.composing
                    && msg.wParam >= 32
                    && let Some(kind) = self.focused_choice() =>
            {
                return Ok(self.choice_character(kind, msg.wParam));
            }
            WM_CHAR
                if (self.editor.input.search || self.editor.input.entry.is_some())
                    && matches!(msg.wParam, 3 | 24) =>
            {
                return self.apply_cut_or_copy(msg.wParam == 24);
            }
            WM_CHAR
                if (self.editor.input.search || self.editor.input.entry.is_some())
                    && matches!(msg.wParam, 25 | 26) =>
            {
                return self.apply_undo_redo(msg.wParam == 25);
            }
            WM_CHAR if self.editor.input.entry.is_some() && msg.wParam == 127 => {
                return Ok(self.delete_entry(QueryMove::Left, true));
            }
            WM_CHAR if self.editor.input.search && msg.wParam == 127 => {
                if self.editor.selected_query().is_empty() {
                    self.editor.move_query(QueryMove::Left, (true, true));
                }
                return self.edit_search("\u{8}");
            }
            WM_CHAR
                if msg.wParam == 22
                    && !self.probe
                    && (self.editor.input.search || self.editor.input.entry.is_some()) =>
            {
                return self.apply_paste();
            }
            WM_CHAR
                if self.pointer.history_focus
                    && !self.pointer.composing
                    && matches!(msg.wParam, 13 | 32)
                    && !self.surface.renderer.history_open() =>
            {
                return Ok(self.open_history());
            }
            WM_CHAR if self.surface.renderer.history_open() && !self.editor.input.search => {
                if !self.pointer.composing
                    && matches!(msg.wParam, 13 | 32)
                    && let Some(hit) = self.surface.renderer.history_focused_hit()
                {
                    return Ok(self.activate_history(hit));
                }
                return Ok(Effect::None);
            }
            WM_CHAR => {
                if let Some(ch) = super::tray_win32::decode_character(
                    &mut self.pointer.high_surrogate,
                    msg.wParam,
                ) {
                    self.sync_caret_timer(true);
                    if self.editor.input.search {
                        return self.edit_search(ch.encode_utf8(&mut [0; 4]));
                    }
                    if self.editor.character(ch) {
                        return Ok(Effect::Preview);
                    }
                }
            }
            _ => {
                // SAFETY: Unhandled messages are delivered to their original HWND.
                unsafe {
                    TranslateMessage(msg);
                    DispatchMessageW(msg);
                }
                return Ok(Effect::None);
            }
        }
        Ok(Effect::Paint)
    }
}

impl Preview {
    fn apply_invisible(&mut self, enabled: bool, now: f64) {
        self.dismiss_system_menu(now);
        self.sync_icon(enabled);
        super::apply_visibility(self.hwnd, enabled);
        self.panels.tooltip.apply_invisible(enabled);
        self.updates.apply_invisible(enabled);
        if let Some(dialog) = &self.panels.settings_window {
            super::apply_visibility(dialog.hwnd, enabled);
        }
        if let Some(inspector) = &self.panels.inspector {
            super::apply_visibility(inspector.hwnd, enabled);
        }
        if let Some(host) = &self.panels.spotlight {
            host.apply_invisible(enabled);
        }
        if let Some(host) = &self.panels.translation {
            host.apply_invisible(enabled);
        }
    }

    pub(super) fn settings_write_pending(&self) -> bool {
        self.panels.settings_window.as_ref().is_some_and(|dialog| {
            dialog.editor.input.pending.is_some() || dialog.jobs.transfer.is_some()
        })
    }

    pub(super) fn toggle_invisible(&mut self, now: f64) -> Result<bool> {
        if self.settings_write_pending() {
            return Ok(false);
        }
        let enabled = !self.view.settings.invisible_mode;
        self.preferences.save_invisible(enabled)?;
        self.dismiss_status_menus(now);
        self.view.settings.invisible_mode = enabled;
        self.apply_invisible(enabled, now);
        if let Some(dialog) = &mut self.panels.settings_window {
            dialog.editor.external_invisible(enabled);
            dialog.paint(false)?;
        }
        Ok(true)
    }

    pub(super) fn translation_event(
        &mut self,
        effect: super::translation_window::Effect,
        now: f64,
    ) -> Result<()> {
        use super::translation_window::Effect as TranslationEffect;
        match effect {
            TranslationEffect::Handled => Ok(()),
            TranslationEffect::ManageModels => self.open_settings(Section::Translation, now),
            TranslationEffect::SaveLanguages(source, target) => {
                let languages = crate::settings::TranslationLanguages { source, target };
                languages.apply(&mut self.view.settings);
                if let Some(dialog) = &mut self.panels.settings_window {
                    dialog.editor.external_languages(&languages);
                    dialog.paint(false)?;
                }
                self.preferences.save_languages(languages)
            }
        }
    }

    fn resume_settings(
        dialog: &mut Dialog,
        store: &crate::settings::Preferences,
        section: Section,
        now: f64,
    ) -> Result<()> {
        dialog.cancel_ime_composition();
        dialog.pointer.priority_focus = None;
        dialog.stop_search_timer();
        dialog.pointer.history_focus = false;
        if !dialog.navigating() {
            dialog.nav_frame_ms = now;
        }
        dialog
            .surface
            .renderer
            .select_page(&dialog.editor, section)?;
        dialog.editor.edit(Action::Page(section), 0.0);
        dialog.ensure_section_data(section, Some(store))?;
        dialog.paint(false)?;
        Ok(())
    }

    fn init_dialog_state(&self, dialog: &mut Dialog, section: Section, now: f64) -> Result<()> {
        self.updates.populate(&mut dialog.editor);
        dialog.editor.startup = self.startup_preferences;
        dialog.editor.notices.discord_visible = !self.probe && !self.preferences.discord_seen();
        if !self.probe {
            dialog.editor.notices.unseen_settings = self.preferences.unseen_settings();
        }
        dialog.editor.notices.hotkeys.invisible_registered =
            !self.probe && self.invisible_shortcut.matches(0x5650, (0x49 << 16) | 7);
        dialog.editor.notices.hotkeys.spotlight_conflict = !self.probe
            && self
                .panels
                .spotlight
                .as_ref()
                .is_some_and(|host| !host.hotkey_registered());
        dialog.ensure_section_data(section, Some(&self.preferences))?;
        if (dialog.editor.notices.discord_visible
            || dialog.editor.notices.hotkeys.invisible_registered
            || dialog.editor.notices.hotkeys.spotlight_conflict
            || section == Section::Updates)
            && !dialog.surface.renderer.entering()
        {
            dialog.paint(false)?;
        }
        dialog.nav_frame_ms = now + self.frame_start.elapsed().as_secs_f64() * 1000.0;
        Ok(())
    }

    fn show_settings(&mut self, now: f64) -> Result<()> {
        // Reveal the owner before the dialog becomes visible, even if the
        // idle-hide poll has not run since the settings shortcut was pressed.
        let elapsed = std::time::Duration::try_from_secs_f64(now / 1000.0)?;
        self.check_visibility(i64::try_from(elapsed.as_millis())?)?;
        if let Some(dialog) = &self.panels.settings_window {
            // SAFETY: The owner and its dialog use the same message queue.
            unsafe {
                ShowWindow(dialog.hwnd, SW_SHOW);
                SetForegroundWindow(dialog.hwnd);
                SetFocus(dialog.hwnd);
            }
        }
        Ok(())
    }

    fn discard_closing_settings(&mut self) {
        if self
            .panels
            .settings_window
            .as_ref()
            .is_some_and(|dialog| dialog.closing)
        {
            self.panels.settings_window = None;
        }
    }

    pub(super) fn open_settings(&mut self, section: Section, now: f64) -> Result<()> {
        self.cancel_gesture();
        self.view.timer.cancel();
        self.view.navigate(NotchView::Compact, now);
        self.hover_due = None;
        self.discard_closing_settings();
        if let Some(dialog) = &mut self.panels.settings_window {
            dialog.editor.notices.hotkeys.invisible_registered =
                !self.probe && self.invisible_shortcut.matches(0x5650, (0x49 << 16) | 7);
            if !self.probe && section == Section::AiUsage {
                dialog.seed_usage(&self.view);
            }
            Self::resume_settings(dialog, &self.preferences, section, now)?;
        } else {
            let mut dialog = Dialog::new(
                self.hwnd,
                &self.view,
                (section, self.clipboard.shortcut.error),
                self.probe,
            )?;
            // Surface allocation and the first layout precede the visible animation.
            self.init_dialog_state(&mut dialog, section, now)?;
            self.panels.settings_window = Some(dialog);
            if !self.probe {
                self.request_update(super::update_win32::Request::Automatic, now)?;
            }
        }
        self.show_settings(now)?;
        Ok(())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Commit-dependent effects happen only after the settings worker replies"
    )]
    pub(super) fn settings_event(&mut self, msg: &MSG, now: f64) -> Result<bool> {
        let inspector_reduced = self.inspector_reduced_motion();
        let Some(dialog) = &mut self.panels.settings_window else {
            return Ok(false);
        };
        if dialog.closing {
            let _ = dialog.event(msg, &self.preferences, &self.view)?;
            if !self.probe {
                self.panels.tooltip.hide();
            }
            return Ok(false);
        }

        let before = dialog.motion_state();
        let was_usage = dialog.editor.section == Section::AiUsage;
        let effect = dialog.event(msg, &self.preferences, &self.view)?;
        if !was_usage && dialog.editor.section == Section::AiUsage && !self.probe {
            dialog.seed_usage(&self.view);
        }
        dialog.prime_nav_clock(before, now);
        if matches!(msg.message, WM_SETTINGCHANGE | REPOSITION | WM_LBUTTONDOWN) {
            dialog.surface.renderer.reduced_motion =
                super::reduce_motion(&self.view) || inspector_reduced;
        }
        dialog.nav_input(msg, &self.view)?;
        let controls_changed = dialog.control_input(msg)?;
        let mut badge_changed = false;
        if msg.message == WM_MOUSEMOVE {
            let raw = super::unpack(msg.lParam.cast_unsigned());
            let pt = (
                f64::from(raw.x) / dialog.surface.scale,
                f64::from(raw.y) / dialog.surface.scale,
            );
            let mapped = dialog.surface.renderer.entrance_point(pt);
            dialog.update_cursor(mapped);
            if !self.probe {
                let tip = mapped.and_then(|p| dialog.discord_tooltip(p));
                self.panels.tooltip.hover(tip, now);
            }
            if let Some(p) = mapped
                && let Some(key) = dialog.surface.renderer.setting_badge_at(&dialog.editor, p)
            {
                badge_changed = dialog.dismiss_setting_badge(&self.preferences, key);
            }
        } else if msg.message == super::WM_MOUSELEAVE {
            dialog.update_cursor(None);
            if !self.probe {
                self.panels.tooltip.hide();
            }
        } else if matches!(
            msg.message,
            WM_LBUTTONDOWN | WM_CLOSE | CANCEL | WM_KILLFOCUS | IME_RESET
        ) && !self.probe
        {
            self.panels.tooltip.hide();
        }
        if (dialog.update_icon_input(msg)? || controls_changed || badge_changed)
            && matches!(effect, Effect::None)
        {
            dialog.paint(false)?;
        }
        let committed = matches!(effect, Effect::Saved { .. } | Effect::Close);
        let baseline = dialog.editor.baseline();
        let editing_city = dialog.editor.input.entry == Some(crate::settings_editor::Entry::City);
        let mut close_after = None;
        let data = match effect {
            Effect::None => {
                if !self.probe && self.panels.tooltip.deadline().is_some() {
                    self.schedule(now);
                }
                return Ok(false);
            }
            Effect::CanvasSaved => {
                if !self.probe {
                    // Apply only the committed consent, then honor stricter preview toggles.
                    self.view
                        .playback
                        .lyrics
                        .configure(&dialog.editor.canvas_baseline(), true);
                    self.view
                        .playback
                        .lyrics
                        .configure(&dialog.editor.data, false);
                }
                dialog.paint(false)?;
                return Ok(true);
            }
            Effect::Update(request) => return self.request_update(request, now),
            Effect::Usage(action) => {
                if self.probe || dialog.usage_state.usage_job.is_some() {
                    return Ok(false);
                }
                let online_ai = effective_online_ai(&self.view.settings, &baseline, false);
                if self.view.usage.is_none() || self.view.usage_online() != online_ai {
                    self.view.sync_usage_with_online(
                        (!self.probe).then_some(self.hwnd as isize),
                        online_ai,
                    );
                }
                if let Err(error) = dialog.start_usage(action, self.view.usage.clone()) {
                    crate::media::report(format_args!("AI usage worker: {error}"));
                    dialog.editor.accounts.usage_feedback = Some("aiUsage.error");
                }
                dialog.paint(false)?;
                return Ok(false);
            }
            Effect::ClearHistory => {
                if self.probe || dialog.jobs.clearing_history {
                    return Ok(false);
                }
                let result = (|| -> Result<()> {
                    if self.panels.spotlight.is_none() {
                        self.panels.spotlight = Some(super::spotlight::Spotlight::new(
                            self.hwnd,
                            crate::settings::profile_path()?,
                            &self.view.settings,
                            self.reduced_motion,
                        )?);
                    }
                    self.panels
                        .spotlight
                        .as_mut()
                        .ok_or("Spotlight is unavailable")?
                        .clear_history()
                })();
                match result {
                    Ok(()) => dialog.jobs.clearing_history = true,
                    Err(error) => dialog.cleanup_error(&error),
                }
                return Ok(false);
            }
            Effect::TranslationPreview => {
                if self.probe {
                    return Ok(false);
                }
                let result = (|| -> Result<()> {
                    if self.panels.translation.is_none() {
                        self.panels.translation =
                            Some(super::translation_window::Translation::new(
                                self.hwnd,
                                &self.view.settings,
                                self.reduced_motion,
                            )?);
                    }
                    if let Some(host) = &mut self.panels.translation {
                        host.open_clipboard()?;
                    }
                    Ok(())
                })();
                if let Err(error) = result {
                    dialog.failure(&error);
                }
                return Ok(false);
            }
            Effect::RemoveModel => {
                let unload = self
                    .panels
                    .translation
                    .as_mut()
                    .filter(|_| !self.probe)
                    .map(super::translation_window::Translation::unload_model);
                if let Err(error) = dialog.handle_model(Operation::Remove, unload) {
                    crate::media::report(format_args!("Translation model: {error}"));
                    dialog.editor.model.status = Some("translation.installUnexpected");
                }
                dialog.paint(false)?;
                return Ok(false);
            }
            Effect::CustomSelectionReset => {
                if !self.probe
                    && let Err(error) = self.preferences.save(&dialog.editor.baseline())
                {
                    dialog.failure(&error);
                }
                dialog.paint(false)?;
                dialog.editor.data.clone_clean()
            }
            Effect::ModelChanged => {
                let data = &dialog.editor.data;
                if let Some(host) = &mut self.panels.translation
                    && !self.probe
                {
                    let result = (|| -> Result<()> {
                        host.model_changed()?;
                        if dialog.editor.model.installed && data.enable_live_translation {
                            host.apply_settings(data, self.reduced_motion)?;
                            host.prepare_model(!data.enable_local_only_mode)?;
                        }
                        Ok(())
                    })();
                    if let Err(error) = result {
                        dialog.failure(&error);
                    }
                }
                dialog.paint(false)?;
                return Ok(false);
            }
            Effect::Dropdown => {
                dialog.present_dropdown(0.0)?;
                return Ok(false);
            }
            Effect::Saved { close, mut restart } => {
                let data = dialog.editor.data.clone_clean();
                let gpu = crate::settings_editor::effective_gpu(&data);
                if self.saved_gpu != gpu && !self.probe {
                    match super::save_gpu(gpu) {
                        Ok(()) => self.saved_gpu = gpu,
                        Err(error) => {
                            restart = false;
                            dialog.failure(&error);
                        }
                    }
                }
                if restart && !self.probe {
                    // SAFETY: WM_CLOSE is posted to the owner on the same UI thread.
                    if unsafe { PostMessageW(self.hwnd, WM_CLOSE, 0, 0) } == 0 {
                        dialog.failure(&io::Error::last_os_error());
                    } else {
                        self.panels.restart_requested = true;
                    }
                }
                if close {
                    if !self.probe {
                        self.panels.tooltip.hide();
                    }
                    close_after = Some(restart);
                } else {
                    dialog.paint(false)?;
                }
                data
            }
            Effect::Close => {
                if !self.probe {
                    self.panels.tooltip.hide();
                }
                close_after = Some(false);
                dialog.editor.cancel()
            }
            Effect::Preview => {
                dialog.paint(false)?;
                dialog.editor.data.clone_clean()
            }
            Effect::Paint => {
                dialog.paint(false)?;
                return Ok(false);
            }
        };
        let hotkey_changed = self.sync_clipboard_settings(&data, &baseline, committed);
        let weather_online =
            committed || (!baseline.enable_local_only_mode && baseline.allow_online_weather);
        if committed
            || !crate::widgets::weather_enabled(&data, self.probe)
            || (weather_online && !editing_city)
        {
            self.configure_weather(&data);
        }
        self.configure_notifications(data.show_system_notifications);
        self.configure_privacy(data.enable_privacy_indicators, now);
        if let Some(player) = &mut self.workers.player
            && !self.probe
        {
            player.configure(&mut self.view.playback, &data, committed);
        }
        if self.banner_layout_changed(&data) {
            self.clear_banner();
        }
        self.apply_settings(&data, now);
        if let Some(restart) = close_after {
            let reduced = self.reduced_motion;
            if reduced || self.probe || restart {
                self.panels.settings_window = None;
            } else if let Some(mut dialog) = self.panels.settings_window.take() {
                dialog.surface.renderer.reduced_motion = reduced;
                let result = dialog.begin_close(&self.view, now);
                self.panels.settings_window = Some(dialog);
                result?;
            }
        }
        self.configure_updates(now, committed)?;
        let spotlight_data = effective_spotlight_settings(&data, &baseline, committed);
        self.configure_spotlight(&spotlight_data);
        let spotlight_changed = self.sync_spotlight_conflict();
        self.configure_translation(&data);
        self.sync_live_usage(&baseline, committed, close_after)?;
        if close_after.is_none()
            && (hotkey_changed || spotlight_changed)
            && let Some(dialog) = &mut self.panels.settings_window
        {
            dialog.paint(false)?;
        }
        Ok(true)
    }

    fn sync_clipboard_settings(
        &mut self,
        data: &NotchSettings,
        baseline: &NotchSettings,
        committed: bool,
    ) -> bool {
        let effective = effective_clipboard_settings(data, baseline, committed);
        self.clipboard.configure(self.hwnd, &effective, self.probe);
        let error = self.clipboard.shortcut.error;
        let Some(dialog) = &mut self.panels.settings_window else {
            return false;
        };
        let changed = dialog.editor.notices.hotkey_error != error;
        dialog.editor.notices.hotkey_error = error;
        changed
    }

    fn sync_live_usage(
        &mut self,
        baseline: &NotchSettings,
        committed: bool,
        close_after: Option<bool>,
    ) -> Result<()> {
        let online_ai = effective_online_ai(&self.view.settings, baseline, committed);
        if self.view.usage.is_some() && self.view.usage_online() == online_ai {
            return Ok(());
        }
        self.view
            .sync_usage_with_online((!self.probe).then_some(self.hwnd as isize), online_ai);
        if !self.probe
            && close_after.is_none()
            && self.view.usage.is_some()
            && let Some(dialog) = &mut self.panels.settings_window
        {
            dialog.seed_usage(&self.view);
            dialog.paint(false)?;
        }
        Ok(())
    }

    fn sync_spotlight_conflict(&mut self) -> bool {
        let conflict = !self.probe
            && self
                .panels
                .spotlight
                .as_ref()
                .is_some_and(|host| !host.hotkey_registered());
        let Some(dialog) = &mut self.panels.settings_window else {
            return false;
        };
        let changed = dialog.editor.notices.hotkeys.spotlight_conflict != conflict;
        dialog.editor.notices.hotkeys.spotlight_conflict = conflict;
        changed
    }

    fn banner_layout_changed(&self, data: &NotchSettings) -> bool {
        let old = &self.view.settings;
        old.enable_dynamic_island_mode != data.enable_dynamic_island_mode
            || old.auto_dismiss_notifications != data.auto_dismiss_notifications
            || old.notification_duration != data.notification_duration
            || old.language != data.language
            || old.accent_color != data.accent_color
    }

    fn reset_usage_monitor(&mut self) {
        if let Some(dialog) = &mut self.panels.settings_window {
            dialog.editor.update_usage(None);
        }
        if let Some(host) = self.view.usage.take() {
            host.events().set_target_hwnd(0);
            host.shutdown();
        }
        self.quotas = super::notification_win32::Quotas::default();
        if self.surface.renderer.quota.is_some() {
            self.clear_banner();
        }
    }

    fn apply_settings(&mut self, data: &NotchSettings, now: f64) {
        self.close_status_menus();
        if self.view.settings.monitor_device_id != data.monitor_device_id
            || self.view.settings.monitor_index != data.monitor_index
            || self.view.settings.custom_notch_position != data.custom_notch_position
        {
            self.select_display(data);
        }
        let old = &self.view.settings;
        let inspector_changed = inspector_settings_changed(old, data);
        let usage_changed = usage_settings_changed(old, data);
        if !self.probe && old.process_priority != data.process_priority {
            super::apply_priority(&data.process_priority);
        }
        if old.invisible_mode != data.invisible_mode {
            self.apply_invisible(data.invisible_mode, now);
        }
        self.view.load_settings(data);
        if inspector_changed {
            self.sync_inspector();
        }
        if usage_changed {
            self.reset_usage_monitor();
        }
        if self.view.target() != NotchView::Compact
            && !self.view.navigation.contains(self.view.target())
        {
            self.view.navigate(NotchView::Compact, now);
        }
        self.surface.renderer.configure(data);
    }
}

fn usage_settings_changed(old: &NotchSettings, next: &NotchSettings) -> bool {
    old.enable_ai_usage_monitoring != next.enable_ai_usage_monitoring
        || old.codex_usage_executable != next.codex_usage_executable
        || old.track_codex_usage != next.track_codex_usage
        || old.track_claude_usage != next.track_claude_usage
        || old.enable_local_only_mode != next.enable_local_only_mode
        || old.allow_online_ai != next.allow_online_ai
}

fn inspector_settings_changed(old: &NotchSettings, next: &NotchSettings) -> bool {
    old.enable_debug_mode != next.enable_debug_mode
        || (next.enable_debug_mode
            && (old.language != next.language
                || old.invisible_mode != next.invisible_mode
                || old.notch_style != next.notch_style
                || old.enable_dynamic_island_mode != next.enable_dynamic_island_mode))
}

fn effective_online_ai(data: &NotchSettings, baseline: &NotchSettings, committed: bool) -> bool {
    (committed || (!baseline.enable_local_only_mode && baseline.allow_online_ai))
        && !data.enable_local_only_mode
        && data.allow_online_ai
}

fn effective_spotlight_settings(
    data: &NotchSettings,
    baseline: &NotchSettings,
    committed: bool,
) -> NotchSettings {
    let mut effective = data.clone_clean();
    if !committed {
        effective
            .spotlight_ai_provider
            .clone_from(&baseline.spotlight_ai_provider);
        effective
            .spotlight_open_ai_model
            .clone_from(&baseline.spotlight_open_ai_model);
        effective
            .spotlight_gemini_model
            .clone_from(&baseline.spotlight_gemini_model);
        effective
            .spotlight_claude_model
            .clone_from(&baseline.spotlight_claude_model);
        effective
            .spotlight_deep_seek_model
            .clone_from(&baseline.spotlight_deep_seek_model);
        effective.save_ai_chat_history = baseline.save_ai_chat_history;
    }
    effective
}

fn effective_clipboard_settings(
    data: &NotchSettings,
    baseline: &NotchSettings,
    committed: bool,
) -> NotchSettings {
    let mut effective = data.clone_clean();
    effective.clipboard_auto_delete_sensitive = data.clipboard_auto_delete_sensitive
        && (committed || baseline.clipboard_auto_delete_sensitive);
    if !committed {
        effective.clipboard_retention_days = baseline.clipboard_retention_days;
        effective.clipboard_encrypt_history_files = baseline.clipboard_encrypt_history_files;
    }
    effective
}
