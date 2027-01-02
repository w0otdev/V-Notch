use super::Result;
use crossbeam_channel::{Receiver, SendError, Sender, bounded, unbounded};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};
use vnotch_core::VnCoreError;
use vnotch_core::i18n::defaults::SETTINGS_BASELINE;
use vnotch_core::log::runtime_log::{LogLevel, RuntimeLogEngine};
use vnotch_core::perf::PERF_SELECTION_BACKUP;
use vnotch_core::settings::{
    NotchSettings, PresetSelectParams, PresetSessionState, SettingsStoreCore, StoreContext,
};
use vnotch_rust::sys::fs::Win32ReparseInspector;
use vnotch_rust::sys::m03::{
    Win32Clock, Win32CrossProcessLock, Win32FileReplacer, Win32SecretProtector,
};
use vnotch_rust::sys::m04::process_startup::PreviewStartup;
use vnotch_rust::sys::m11::runtime_dl::has_onnx_runtime;
use vnotch_rust::{clear_cache, notice_op};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_onnx_only_disables_smart_crop() {
        let mut data = NotchSettings {
            enable_local_only_mode: true,
            enable_smart_crop: true,
            enable_subject_blur: true,
            ..NotchSettings::default()
        };
        let mut expected = data.clone_clean();
        expected.enable_smart_crop = false;
        constrain_smart_crop(&mut data, || false);
        assert!(data.value_equals(&expected));
        constrain_smart_crop(&mut data, || true);
        assert!(data.value_equals(&expected));
    }

    #[test]
    fn maintenance_only_clears_requested_preview_files() -> Result<()> {
        let root = std::env::temp_dir().join(format!("VNotch-Maintenance-{}", std::process::id()));
        std::fs::create_dir(&root)?;
        let profile = root.join("NativePreview");
        std::fs::create_dir_all(profile.join("cache/nested"))?;
        std::fs::write(profile.join("cache/nested/cover"), b"sample")?;
        std::fs::write(profile.join("source_cache.json"), b"{}")?;
        std::fs::write(root.join("source_cache.json"), b"outside")?;
        let settings = profile.join("settings.json");
        let (store, data) = Preferences::open_at(&settings)?;
        store.save(&data)?.recv()??;
        let original = std::fs::read(&settings)?;
        std::fs::write(profile.join("vnotch-debug.log"), b"old")?;
        std::fs::write(profile.join("vnotch-crash.log"), b"old")?;
        assert_eq!(store.cleanup(Cleanup::Cache)?.recv()??, 2);
        assert_eq!(store.cleanup(Cleanup::Cache)?.recv()??, 0);
        assert!(profile.join("vnotch-debug.log").exists());
        store.cleanup(Cleanup::Log)?.recv()??;
        assert!(!profile.join("vnotch-debug.log").exists());
        assert!(!profile.join("vnotch-crash.log").exists());
        assert_eq!(std::fs::read(&settings)?, original);
        assert_eq!(std::fs::read(root.join("source_cache.json"))?, b"outside");
        drop(store);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn inspector_position_does_not_commit_unsaved_settings() -> Result<()> {
        let root = std::env::temp_dir().join(format!("VNotch-Debug-{}", std::process::id()));
        let path = root.join("settings.json");
        let (store, original) = Preferences::open_at(&path)?;
        store.save_inspector(Some((-125.0, 50.0)), false)?;
        store.save_inspector(None, true)?;
        drop(store);
        let (_, restored) = Preferences::open_at(&path)?;
        assert_eq!(restored.debug_window_x, Some(-125.0));
        assert_eq!(restored.debug_window_y, Some(50.0));
        assert!(!restored.enable_debug_mode);
        assert_eq!(original.language, restored.language);
        Ok(())
    }

    #[test]
    fn dismissed_discussions_are_saved_to_the_open_profile() -> Result<()> {
        let root =
            std::env::temp_dir().join(format!("VNotch-Announcements-{}", std::process::id()));
        let (store, _) = Preferences::open_at(&root.join("settings.json"))?;
        store.dismiss_announcement("discussion:42")?;
        store.dismiss_announcement("discussion:43")?;
        drop(store);
        let cache: vnotch_core::updater::AnnouncementsCache =
            serde_json::from_slice(&std::fs::read(root.join("announcements-cache.json"))?)?;
        for id in ["discussion:42", "discussion:43"] {
            assert!(cache.seen_ids.iter().any(|value| value == id));
        }
        Ok(())
    }

    #[test]
    fn setting_badges_survive_reopening_and_are_scoped_to_the_release() -> Result<()> {
        let root = std::env::temp_dir().join(format!("VNotch-Badges-{}", std::process::id()));
        std::fs::create_dir_all(&root)?;
        let keys = ["settings.first", "settings.second"];
        let fresh = unseen_badges(&root, "v1.0", &keys)?;
        assert_eq!(fresh.len(), 2);
        setting_notice(&root, &badge_id("v1.0", keys[0]), true)?;
        let remaining = unseen_badges(&root, "v1.0", &keys)?;
        assert_eq!(remaining, HashSet::from([keys[1]]));
        assert_eq!(unseen_badges(&root, "v1.1", &keys)?, fresh);
        assert!(!discord_notice(&root, false)?);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn discord_dismissal_survives_reopening_only_its_profile() -> Result<()> {
        let root = std::env::temp_dir().join(format!("VNotch-Discord-{}", std::process::id()));
        std::fs::create_dir_all(&root)?;
        let path = root.join("settings.json");
        let (store, _) = Preferences::open_at(&path)?;
        assert!(!store.discord_seen());
        store.dismiss_discord()?;
        assert!(store.discord_seen());
        drop(store);
        let (again, _) = Preferences::open_at(&path)?;
        assert!(again.discord_seen());
        assert!(!discord_notice(&root.join("another"), false)?);
        Ok(())
    }

    #[test]
    fn canvas_consent_survives_cancel_without_committing_the_rest_of_the_draft() -> Result<()> {
        use crate::settings_editor::{Action, Editor, Section};
        let root = std::env::temp_dir().join(format!("VNotch-Canvas-{}", std::process::id()));
        let path = root.join("settings.json");
        let (store, mut original) = Preferences::open_at(&path)?;
        original.enable_spotify_canvas = false;
        original.allow_online_canvas = false;
        original.spotify_canvas_consent_version = 0;
        let mut editor = Editor::new(&original, Section::Privacy);
        editor.data.manual_city = "Unapplied".into();
        for enabled in [true, false] {
            assert!(editor.edit(Action::Canvas, 0.0));
            editor.save(&store, Action::Canvas)?;
            let pending = editor.input.pending.take().unwrap();
            assert!(pending.canvas && !pending.close);
            pending
                .result
                .recv_timeout(std::time::Duration::from_secs(5))??;
            editor.commit_canvas();
            let reverted = editor.cancel();
            assert_eq!(reverted.enable_spotify_canvas, enabled);
            assert_eq!(reverted.allow_online_canvas, enabled);
            assert_eq!(reverted.manual_city, original.manual_city);
            assert_eq!(editor.data.manual_city, "Unapplied");
        }
        drop(store);
        let (store, saved) = Preferences::open_at(&path)?;
        assert_eq!(saved.manual_city, original.manual_city);
        assert!(!saved.enable_spotify_canvas && !saved.allow_online_canvas);
        assert_eq!(saved.spotify_canvas_consent_version, 0);
        drop(store);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn clipboard_filters_follow_apply_cancel_save_and_restart() -> Result<()> {
        use crate::settings_editor::{Action, Editor, Section};
        use crate::tray_capture::Monitor;
        use crate::tray_hotkey::Shortcut;
        let root = std::env::temp_dir().join(format!("VNotch-ClipSettings-{}", std::process::id()));
        let path = root.join("settings.json");
        let (writer, data) = Preferences::open_at(&path)?;
        let mut editor = Editor::new(&data, Section::FileTray);
        let mut monitor = Monitor::default();
        monitor.configure(&data);
        let prior = monitor.notice(1, false).unwrap();
        editor.data.clipboard_capture_images = false;
        editor.data.clipboard_capture_text = false;
        editor.data.clipboard_capture_delay = 700;
        editor.data.clipboard_retention_days = 60;
        editor.data.clipboard_encrypt_history_files = true;
        editor.edit(Action::Page(Section::Behavior), 0.0);
        for (shortcut, key) in [
            (Shortcut::Clipboard, 0x56),
            (Shortcut::Microphone, 0x4d),
            (Shortcut::Collapse, 0x26),
            (Shortcut::Expand, 0x28),
        ] {
            editor.edit(Action::Record(shortcut), 0.0);
            assert!(editor.record_hotkey(
                &mut crate::tray_hotkey::Shortcuts::default(),
                None,
                (3, key)
            ));
        }
        assert!(prior.valid());
        let commit = |editor: &mut Editor, close: bool| -> Result<()> {
            editor.save(&writer, Action::Save(close))?;
            let write = editor.input.pending.take().unwrap();
            assert_eq!(write.close, close);
            write
                .result
                .recv_timeout(std::time::Duration::from_secs(5))??;
            editor.committed(write.dismiss);
            Ok(())
        };
        commit(&mut editor, false)?;
        assert_eq!(editor.data.clipboard_hotkey, "Ctrl+Alt+V");
        monitor.configure(&editor.data);
        assert!(!prior.valid());
        editor.data.clipboard_capture_text = true;
        editor.data.clipboard_capture_delay = 2000;
        editor.data.clipboard_retention_days = 1;
        editor.data.clipboard_encrypt_history_files = false;
        editor.data.clipboard_hotkey.clear();
        editor.data.microphone_hotkey.clear();
        editor.data.collapse_hotkey.clear();
        editor.data.expand_hotkey.clear();
        let reverted = editor.cancel();
        assert_eq!(reverted.clipboard_hotkey, "Ctrl+Alt+V");
        assert_eq!(reverted.microphone_hotkey, "Ctrl+Alt+M");
        assert_eq!(reverted.collapse_hotkey, "Ctrl+Alt+Up");
        assert_eq!(reverted.expand_hotkey, "Ctrl+Alt+Down");
        assert!(!reverted.clipboard_capture_text);
        assert_eq!(reverted.clipboard_capture_delay, 700);
        assert_eq!(reverted.clipboard_retention_days, 60);
        assert!(reverted.clipboard_encrypt_history_files);
        let mut editor = Editor::new(&reverted, Section::FileTray);
        editor.data.clipboard_capture_files = false;
        editor.data.clipboard_hotkey = "Alt+F9".into();
        editor.data.clipboard_auto_delete_sensitive = true;
        commit(&mut editor, true)?;
        drop(writer);
        let (writer, restored) = Preferences::open_at(&path)?;
        monitor.configure(&restored);
        assert!(!monitor.enabled());
        assert_eq!(restored.clipboard_capture_delay, 700);
        assert_eq!(restored.clipboard_retention_days, 60);
        assert!(restored.clipboard_encrypt_history_files);
        assert_eq!(restored.clipboard_hotkey, "Alt+F9");
        assert_eq!(restored.microphone_hotkey, "Ctrl+Alt+M");
        assert_eq!(restored.collapse_hotkey, "Ctrl+Alt+Up");
        assert_eq!(restored.expand_hotkey, "Ctrl+Alt+Down");
        assert!(restored.clipboard_auto_delete_sensitive);
        drop(writer);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn startup_updates_only_on_commit_and_rolls_back_failed_saves() {
        let mut calls = Vec::new();
        let result = commit_startup(
            false,
            true,
            |on| {
                calls.push(on);
                Ok(())
            },
            || Err(VnCoreError::Failure("disk error".into())),
        );
        assert!(result.is_err());
        assert_eq!(calls, [true, false]);
        calls.clear();
        assert!(
            commit_startup(
                true,
                false,
                |on| {
                    calls.push(on);
                    Ok(())
                },
                || Ok(())
            )
            .is_ok()
        );
        assert_eq!(calls, [false]);
        assert!(commit_startup(false, false, |_| panic!("unexpected write"), || Ok(())).is_ok());
        assert!(
            commit_startup(
                false,
                true,
                |_| Err(VnCoreError::Failure("registry error".into())),
                || panic!("should not persist an unapplied setting")
            )
            .is_err()
        );
    }

    #[test]
    fn failed_startup_rollback_keeps_both_errors() {
        let error = commit_startup(
            true,
            false,
            |enabled| {
                if enabled {
                    Err(VnCoreError::Failure("restore failed".into()))
                } else {
                    Ok(())
                }
            },
            || Err(VnCoreError::Failure("save failed".into())),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("restore failed") && error.contains("save failed"));
    }

    #[test]
    fn manual_update_guard_rejects_offline_requests_and_ignores_stale_replies() -> Result<()> {
        let mut data = NotchSettings {
            enable_local_only_mode: true,
            ..Default::default()
        };
        assert!(UpdateCheck::start(&data, true)?.is_none());
        data.enable_local_only_mode = false;
        let pending = UpdateCheck::start(&data, true)?.ok_or("Missing update worker")?;
        assert!(pending.matches(&data));
        data.include_prerelease_updates = !data.include_prerelease_updates;
        assert!(!pending.matches(&data));
        data.include_prerelease_updates = !data.include_prerelease_updates;
        data.enable_local_only_mode = true;
        assert!(!pending.matches(&data));
        let presenter = pending
            .result
            .recv_timeout(std::time::Duration::from_secs(15))??;
        assert_eq!(presenter.status(), crate::update::Status::Idle);
        assert!(!presenter.can_download());
        Ok(())
    }

    #[test]
    fn interrupted_check_never_starts_a_request() -> Result<()> {
        let data = NotchSettings::default();
        let (tx, result) = bounded(1);
        let check = UpdateCheck {
            force: true,
            prerelease: data.include_prerelease_updates,
            result,
        };
        drop(check);
        let presenter = crate::update::Presenter::new(
            env!("CARGO_PKG_VERSION"),
            None,
            crate::update::Policy {
                online: true,
                prerelease: false,
            },
        )?;
        let Ok(presenter) = tx.send(Ok(presenter)).expect_err("closed dialog").0 else {
            return Err("Missing initialized presenter".into());
        };
        assert_eq!(presenter.status(), crate::update::Status::Idle);
        assert!(presenter.can_check());
        Ok(())
    }

    #[test]
    fn first_native_launch_imports_only_portable_preferences_once() -> Result<()> {
        let root = std::env::temp_dir().join(format!("VNotch-Migrate-{}", std::process::id()));
        std::fs::create_dir(&root)?;
        let wpf = root.join("settings.json");
        let native = root.join("NativePreview/settings.json");
        let original = r#"{"Language":"vi","Width":314,"AutoStart":true,"EnableAiUsageMonitoring":true,"CodexUsageExecutable":"outside.exe","YouTubeApiKey":"fixture","EnableSpotifyCanvas":true}"#;
        std::fs::write(&wpf, original)?;
        seed_profile(&wpf, &native)?;
        assert_eq!(std::fs::read_to_string(&wpf)?, original);
        let (writer, mut loaded) = Preferences::open_at(&native)?;
        assert_eq!(loaded.language, "vi");
        assert_eq!(loaded.width, 314);
        assert!(!loaded.auto_start && !loaded.enable_ai_usage_monitoring);
        assert!(!loaded.enable_spotify_canvas && loaded.codex_usage_executable.is_empty());
        assert!(loaded.you_tube_api_key.as_deref().is_none_or(str::is_empty));
        loaded.width = 345;
        writer.save(&loaded)?.recv()??;
        drop(writer);
        let mut concurrent = SettingsStoreCore::new(native.to_str().ok_or("Invalid test path")?)?;
        concurrent.initialize_if_missing(&NotchSettings::default(), &context())?;
        seed_profile(&wpf, &native)?;
        let (writer, loaded) = Preferences::open_at(&native)?;
        assert_eq!(loaded.width, 345);
        drop(writer);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn transfer_exports_the_draft_and_commits_only_valid_imports() -> Result<()> {
        let root = std::env::temp_dir().join(format!("VNotch-Transfer-{}", std::process::id()));
        let path = root.join("settings.json");
        let file = root.join("test.vns").to_str().unwrap().to_string();
        let (writer, mut current) = Preferences::open_at(&path)?;
        let timeout = std::time::Duration::from_secs(5);
        current.manual_city = "Hà Nội".into();
        current.width = 314;
        current.enable_ai_usage_monitoring = true;
        current.you_tube_api_key = Some("local-test-value".into());
        let result = writer
            .transfer(Transfer::Export, file.clone(), &current)?
            .recv_timeout(timeout)??;
        assert!(result.is_none());
        let export = std::fs::read_to_string(&file)?;
        assert!(export.contains("Hà Nội") && !export.contains("local-test-value"));
        current.manual_city.clear();
        current.you_tube_api_key = None;
        current.enable_ai_usage_monitoring = false;
        let (applied, _) = writer
            .transfer(Transfer::Import, file.clone(), &current)?
            .recv_timeout(timeout)??
            .unwrap();
        assert_eq!(applied.manual_city, "Hà Nội");
        assert!(!applied.enable_ai_usage_monitoring);
        std::fs::write(&file, b"{")?;
        assert!(
            writer
                .transfer(Transfer::Import, file, &current)?
                .recv_timeout(timeout)?
                .is_err()
        );
        drop(writer);
        let (writer, reloaded) = Preferences::open_at(&path)?;
        assert_eq!(reloaded.manual_city, "Hà Nội");
        assert_eq!(reloaded.width, 314);
        drop(writer);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn applying_presets_keeps_the_original_setup_across_restart() -> Result<()> {
        use vnotch_core::perf::{PERF_PRESET_ECO, PERF_PRESET_EVERYDAY, PERF_SELECTION_BACKUP};
        let root = std::env::temp_dir().join(format!("VNotch-Profiles-{}", std::process::id()));
        let path = root.join("settings.json");
        let timeout = std::time::Duration::from_secs(5);
        let (writer, mut data) = Preferences::open_at(&path)?;
        data.animation_fps = 165;
        data.width = 310;
        let eco = writer
            .preset(&data, Some(PERF_PRESET_ECO))?
            .recv_timeout(timeout)??
            .unwrap();
        assert!(eco.state.has_user_backup);
        let applied = eco.state.snapshot.unwrap();
        assert!(!applied.enable_shadow);
        assert_eq!(applied.animation_fps, 60);
        writer
            .preset(&applied, Some(PERF_PRESET_EVERYDAY))?
            .recv_timeout(timeout)??;
        drop(writer);
        let (writer, current) = Preferences::open_at(&path)?;
        assert!(current.enable_blur_effects);
        assert_eq!(current.width, 310);
        let status = writer
            .preset(&current, None)?
            .recv_timeout(timeout)??
            .unwrap();
        assert!(status.state.has_user_backup);
        assert_eq!(status.state.active_selection, PERF_PRESET_EVERYDAY);
        let restored = writer
            .preset(&current, Some(PERF_SELECTION_BACKUP))?
            .recv_timeout(timeout)??
            .unwrap();
        assert_eq!(restored.state.snapshot.unwrap().animation_fps, 165);
        drop(writer);
        let (writer, current) = Preferences::open_at(&path)?;
        assert_eq!(current.animation_fps, 165);
        drop(writer);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn translation_language_change_survives_cancel_without_saving_other_edits() -> Result<()> {
        use crate::settings_editor::{Editor, Section};
        let root = std::env::temp_dir().join(format!("VNotch-Languages-{}", std::process::id()));
        let path = root.join("settings.json");
        let (writer, data) = Preferences::open_at(&path)?;
        let mut editor = Editor::new(&data, Section::Translation);
        editor.data.enable_shadow = !data.enable_shadow;
        let languages = TranslationLanguages {
            source: "en".into(),
            target: "vi".into(),
        };
        editor.external_languages(&languages);
        writer.save_languages(languages)?;
        assert_ne!(editor.data.enable_shadow, data.enable_shadow);
        let cancelled = editor.cancel();
        assert_eq!(cancelled.translation_target_language, "vi");
        assert_eq!(cancelled.translation_source_language, "en");
        drop(writer);
        let (writer, restored) = Preferences::open_at(&path)?;
        assert_eq!(restored.enable_shadow, data.enable_shadow);
        assert_eq!(restored.translation_source_language, "en");
        assert_eq!(restored.translation_target_language, "vi");
        drop(writer);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn personalization_is_only_pending_for_new_profiles() -> Result<()> {
        let root = std::env::temp_dir().join(format!("VNotch-Personalize-{}", std::process::id()));
        let path = root.join("settings.json");
        let (writer, data) = Preferences::open_at(&path)?;
        assert!(data.personalization_pending);
        writer.save_personalization(true, false)?;
        drop(writer);
        let (writer, saved) = Preferences::open_at(&path)?;
        assert!(!saved.personalization_pending);
        assert!(saved.visible_nav_tabs.contains("AiUsage"));
        assert!(!saved.visible_nav_tabs.contains("AudioMixer"));
        assert!(!saved.visible_nav_tabs.contains("Timer"));
        drop(writer);
        std::fs::write(&path, r#"{"Language":"vi","VisibleNavTabs":"Media,Timer"}"#)?;
        let (writer, legacy) = Preferences::open_at(&path)?;
        assert!(!legacy.personalization_pending);
        drop(writer);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn version_recording_updates_only_the_saved_profile_once() -> Result<()> {
        let root = std::env::temp_dir().join(format!("VNotch-Version-{}", std::process::id()));
        let path = root.join("settings.json");
        let (writer, mut data) = Preferences::open_at(&path)?;
        data.language = "vi".into();
        data.last_run_version = "1.0".into();
        writer
            .save(&data)?
            .recv_timeout(std::time::Duration::from_secs(5))??;
        data.language = "fr".into();
        writer.record_version(&mut data)?;
        assert_eq!(data.last_run_version, env!("CARGO_PKG_VERSION"));
        drop(writer);
        let (writer, mut restored) = Preferences::open_at(&path)?;
        assert_eq!(restored.language, "vi");
        assert_eq!(restored.last_run_version, env!("CARGO_PKG_VERSION"));
        let saved = std::fs::read(&path)?;
        writer.record_version(&mut restored)?;
        drop(writer);
        assert_eq!(std::fs::read(&path)?, saved);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn tray_settings_survive_cancel_and_restart_without_saving_other_edits() -> Result<()> {
        use crate::settings_editor::{Editor, Section};
        let root = std::env::temp_dir().join(format!("VNotch-TraySettings-{}", std::process::id()));
        let path = root.join("settings.json");
        let (writer, mut data) = Preferences::open_at(&path)?;
        data.language = "vi".into();
        data.interaction_sound_volume = 0.0;
        data.auto_start = false;
        let saved = writer.save(&data)?;
        saved.recv_timeout(std::time::Duration::from_secs(5))??;
        let mut editor = Editor::new(&data, Section::Appearance);
        editor.data.language = "en".into();
        assert!(!QuickSetting::InteractionSounds.enabled(&data));
        for setting in [
            QuickSetting::IdleAutoHide,
            QuickSetting::InteractionSounds,
            QuickSetting::ReduceMotion,
        ] {
            writer.save_quick_setting(setting, true)?;
            editor.external_quick_setting(setting, true);
            assert!(setting.enabled(&editor.data));
        }
        assert_eq!(editor.data.language, "en");
        let cancelled = editor.cancel();
        assert_eq!(cancelled.language, "vi");
        assert!(cancelled.enable_idle_auto_hide && cancelled.reduce_motion);
        assert!(QuickSetting::InteractionSounds.enabled(&cancelled));
        drop(writer);
        let (writer, restored) = Preferences::open_at(&path)?;
        assert_eq!(restored.language, "vi");
        assert!(restored.enable_idle_auto_hide && restored.reduce_motion);
        assert!(QuickSetting::InteractionSounds.enabled(&restored));
        let gain = NotchSettings::FALLBACK_SOUND_VOLUME;
        assert!((restored.interaction_sound_volume - gain).abs() < f64::EPSILON);
        assert!((cancelled.interaction_sound_volume - gain).abs() < f64::EPSILON);
        drop(writer);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn quick_settings_keep_custom_volume_and_accept_older_profiles() -> Result<()> {
        let mut data: NotchSettings = serde_json::from_str(r#"{"InteractionSoundVolume":0.23}"#)?;
        assert!(!data.reduce_motion);
        let original = data.clone_clean();
        QuickSetting::ReduceMotion.apply(&mut data, true);
        assert!(!data.value_equals(&original));
        QuickSetting::InteractionSounds.apply(&mut data, false);
        assert!(!QuickSetting::InteractionSounds.enabled(&data));
        QuickSetting::InteractionSounds.apply(&mut data, true);
        assert!(QuickSetting::InteractionSounds.enabled(&data));
        assert!((data.interaction_sound_volume - 0.23).abs() < f64::EPSILON);
        Ok(())
    }

    #[test]
    fn privacy_shortcut_saves_only_the_toggle_after_a_drop_and_before_cancel() -> Result<()> {
        use crate::settings_editor::{Editor, Section};
        let root = std::env::temp_dir().join(format!("VNotch-Invisible-{}", std::process::id()));
        let path = root.join("settings.json");
        let (writer, mut data) = Preferences::open_at(&path)?;
        data.language = "vi".into();
        data.auto_start = false;
        let applied = writer.save(&data)?;
        let placement = crate::devices::Placement {
            index: 2,
            device_id: "projector".into(),
            position: vnotch_core::settings::NotchPosition {
                x_fraction: 0.2,
                y_fraction: 0.1,
            },
        };
        writer.save_placement(Some(placement.clone()))?;
        crate::devices::Placement::apply(Some(&placement), &mut data);
        let mut editor = Editor::new(&data, Section::Appearance);
        editor.data.language = "en".into();
        writer.save_invisible(true)?;
        editor.external_invisible(true);
        assert!(editor.data.invisible_mode);
        assert_eq!(editor.data.language, "en");
        let cancelled = editor.cancel();
        assert!(cancelled.invisible_mode);
        assert_eq!(cancelled.language, "vi");
        applied.recv_timeout(std::time::Duration::from_secs(5))??;
        drop(writer);
        let (writer, restored) = Preferences::open_at(&path)?;
        assert!(restored.invisible_mode);
        assert_eq!(restored.language, "vi");
        assert_eq!(restored.monitor_device_id, "projector");
        assert_eq!(restored.custom_notch_position, Some(placement.position));
        drop(writer);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn placement_preview_can_cancel_then_commit_and_reopen_with_its_monitor() -> Result<()> {
        use crate::settings_editor::{Editor, Section};
        let root = std::env::temp_dir().join(format!("VNotch-Placement-{}", std::process::id()));
        let path = root.join("settings.json");
        let (writer, mut data) = Preferences::open_at(&path)?;
        data.allow_notch_dragging = true;
        data.language = "vi".into();
        let placement = crate::devices::Placement {
            index: 1,
            device_id: "dock".into(),
            position: vnotch_core::settings::NotchPosition {
                x_fraction: 0.32,
                y_fraction: 0.75,
            },
        };
        let mut editor = Editor::new(&data, Section::Appearance);
        editor.preview_placement(Some(&placement));
        assert_eq!(editor.data.monitor_device_id, "dock");
        assert_eq!(
            editor.cancel().custom_notch_position,
            data.custom_notch_position
        );
        editor.preview_placement(Some(&placement));
        writer
            .save(&editor.data)?
            .recv_timeout(std::time::Duration::from_secs(5))??;
        editor.committed(false);
        assert_eq!(
            editor.cancel().custom_notch_position.as_ref(),
            Some(&placement.position)
        );
        drop(writer);
        let (writer, restored) = Preferences::open_at(&path)?;
        assert_eq!(restored.monitor_device_id, "dock");
        assert_eq!(restored.monitor_index, 1);
        assert_eq!(
            restored.custom_notch_position,
            Some(placement.position.clone())
        );
        assert_eq!(restored.language, "vi");
        let mut preview = Editor::new(&restored, Section::Appearance);
        preview.preview_placement(None);
        assert!(preview.data.custom_notch_position.is_none());
        assert_eq!(
            preview.cancel().custom_notch_position,
            Some(placement.position)
        );
        writer.save_placement(None)?;
        drop(writer);
        let (writer, reset) = Preferences::open_at(&path)?;
        assert!(reset.custom_notch_position.is_none());
        assert_eq!(reset.monitor_device_id, "dock");
        assert_eq!(reset.monitor_index, 1);
        assert_eq!(reset.language, "vi");
        drop(writer);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn widget_swipe_survives_cancel_and_reopen_without_committing_the_draft() -> Result<()> {
        use crate::settings_editor::{Editor, Section};
        let root = std::env::temp_dir().join(format!("VNotch-Widget-{}", std::process::id()));
        let path = root.join("settings.json");
        let (store, initial) = Preferences::open_at(&path)?;
        let mut editor = Editor::new(&initial, Section::System);
        editor.data.width = initial.width + 12;
        for widget in ["calendar", "aiusage", "wordclock"] {
            store.save_widget(widget)?;
            editor.external_widget(widget);
            assert_eq!(editor.data.width, initial.width + 12);
        }
        let reverted = editor.cancel();
        assert_eq!(reverted.expanded_widget, "wordclock");
        assert_eq!(reverted.width, initial.width);
        drop(store);
        let (store, restored) = Preferences::open_at(&path)?;
        assert_eq!(restored.expanded_widget, reverted.expanded_widget);
        assert_eq!(restored.width, initial.width);
        drop(store);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn queued_apply_preserves_concurrent_tab_reordering_and_unrelated_fields() -> Result<()> {
        let root = std::env::temp_dir().join(format!("VNotch-Apply-{}", std::process::id()));
        let path = root.join("settings.json");
        let (writer, mut data) = Preferences::open_at(&path)?;
        data.language = "vi".into();
        data.width = 360;
        let saved = writer.save(&data)?;
        writer.save_order(ChromeOrder::Tabs(
            "Timer,Media,Secondary,AudioMixer,Camera,AiUsage".into(),
        ));
        let controls = "battery,network,display,settings,bluetooth";
        writer.save_order(ChromeOrder::Controls(controls.into()));
        saved.recv_timeout(std::time::Duration::from_secs(5))??;
        drop(writer);
        let (writer, restored) = Preferences::open_at(&path)?;
        assert_eq!(restored.language, "vi");
        assert_eq!(restored.width, 360);
        assert!(restored.nav_tab_order.starts_with("Timer,"));
        assert_eq!(restored.control_center_order, controls);
        drop(writer);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn closing_after_reorder_flushes_only_the_last_order_and_keeps_other_preferences() -> Result<()>
    {
        let root = std::env::temp_dir().join(format!(
            "VNotch-Preview-Settings-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        let path = root.join("settings.json");
        let mut store = SettingsStoreCore::new(path.to_str().unwrap())?;
        let settings = NotchSettings {
            language: "vi".into(),
            hide_camera: true,
            ..Default::default()
        };
        store.save(&settings, false, &context())?;
        let (writer, loaded) = Preferences::open_at(&path)?;
        assert!(loaded.hide_camera);
        writer.save_order(ChromeOrder::Tabs(
            "Timer,Media,Camera,Secondary,AudioMixer,AiUsage".to_owned(),
        ));
        let order = "Secondary,Timer,Media,Camera,AudioMixer,AiUsage";
        writer.save_order(ChromeOrder::Tabs(order.to_owned()));
        drop(writer);
        let (writer, restored) = Preferences::open_at(&path)?;
        assert_eq!(restored.nav_tab_order, order);
        assert_eq!(restored.language, "vi");
        assert!(restored.hide_camera);
        drop(writer);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn clear_crash_logs_in_removes_only_crash_reports() -> Result<()> {
        let root = std::env::temp_dir().join(format!("VNotch-CrashClear-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root)?;
        std::fs::write(root.join("crash-100.log"), b"panic 1")?;
        std::fs::write(root.join("crash-200.log"), b"panic 2")?;
        std::fs::write(root.join("keep.log"), b"keep")?;
        clear_crash_logs_in(&root)?;
        assert!(!root.join("crash-100.log").exists());
        assert!(!root.join("crash-200.log").exists());
        assert!(root.join("keep.log").exists());
        std::fs::remove_dir_all(&root)?;
        Ok(())
    }
}

fn context() -> StoreContext<'static> {
    StoreContext {
        protector: &Win32SecretProtector,
        lock: &Win32CrossProcessLock,
        replacer: &Win32FileReplacer,
        clock: &Win32Clock,
        inspector: &Win32ReparseInspector,
    }
}

pub struct UpdateCheck {
    pub force: bool,
    prerelease: bool,
    pub result: Receiver<std::result::Result<crate::update::Presenter, String>>,
}

impl UpdateCheck {
    pub fn matches(&self, data: &NotchSettings) -> bool {
        !data.enable_local_only_mode
            && (self.force || data.auto_check_updates)
            && self.prerelease == data.include_prerelease_updates
    }

    pub fn start(data: &NotchSettings, force: bool) -> Result<Option<Self>> {
        if data.enable_local_only_mode {
            return Ok(None);
        }
        let prerelease = data.include_prerelease_updates;
        let (tx, result) = bounded(1);
        thread::Builder::new()
            .name("settings-updates".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let ready = profile_path().and_then(|root| {
                    let cache = root.join("update-cache.json");
                    crate::update::Presenter::new(
                        env!("CARGO_PKG_VERSION"),
                        Some(
                            cache
                                .to_str()
                                .ok_or("Invalid preview cache path")?
                                .to_owned(),
                        ),
                        crate::update::Policy {
                            online: true,
                            prerelease,
                        },
                    )
                });
                let _ = tx.send(ready.map_err(|error| error.to_string()));
            })?;
        Ok(Some(Self {
            force,
            prerelease,
            result,
        }))
    }
}

pub fn translation_hardware() -> (f64, f64, usize) {
    let ram = vnotch_rust::sys::m11::detect_system_ram_gib();
    let gpu = match vnotch_rust::sys::m03::perf::find_best_gpu_adapter() {
        Ok((_, bytes)) => {
            f64::from(u32::try_from(bytes / 1024 / 1024).unwrap_or_default()) / 1024.0
        }
        Err(error) => {
            crate::media::report(format_args!("Translation GPU detection: {error}"));
            0.0
        }
    };
    (
        ram,
        gpu,
        std::thread::available_parallelism().map_or(1, usize::from),
    )
}

pub struct Profile {
    pub state: PresetSessionState,
    pub recommended: i32,
}

pub(crate) type Outcome = std::result::Result<Option<Box<Profile>>, VnCoreError>;
pub type Saved = Receiver<Outcome>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Transfer {
    Export,
    Import,
}

pub(crate) type TransferOutcome =
    std::result::Result<Option<(Box<NotchSettings>, bool)>, VnCoreError>;
pub type Transferred = Receiver<TransferOutcome>;

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "Compare the same preference before and after Apply"
)]
fn commit_startup(
    previous: bool,
    requested: bool,
    mut update: impl FnMut(bool) -> std::result::Result<(), VnCoreError>,
    save: impl FnOnce() -> std::result::Result<(), VnCoreError>,
) -> std::result::Result<(), VnCoreError> {
    if requested == previous {
        return save();
    }
    update(requested)?;
    if let Err(error) = save() {
        if let Err(rollback) = update(previous) {
            return Err(VnCoreError::Failure(format!(
                "{error}. Startup rollback: {rollback}"
            )));
        }
        return Err(error);
    }
    Ok(())
}

fn manage_startup() -> bool {
    !cfg!(test) && std::env::var_os("VNOTCH_MAINVIEW_PROBE").is_none()
}

fn save_settings(
    store: &mut SettingsStoreCore,
    data: &NotchSettings,
) -> std::result::Result<(), VnCoreError> {
    let mut save = || store.save(data, false, &context());
    if !manage_startup() {
        return save();
    }
    let failure = |e| VnCoreError::Failure(format!("Preview startup: {e}"));
    let startup = PreviewStartup::read().map_err(failure)?;
    let result = commit_startup(
        startup.enabled(),
        data.auto_start,
        |enabled| startup.set_enabled(enabled).map_err(failure),
        save,
    );
    if result.is_ok() && startup.has_legacy() {
        let _ = startup.set_enabled(data.auto_start);
    }
    result
}

pub(crate) fn constrain_smart_crop(data: &mut NotchSettings, available: impl FnOnce() -> bool) {
    if data.enable_smart_crop && !available() {
        data.enable_smart_crop = false;
    }
}

fn transfer_settings(
    store: &mut SettingsStoreCore,
    kind: Transfer,
    path: &str,
    data: &NotchSettings,
) -> TransferOutcome {
    use vnotch_core::clipboard::UtcTicks;
    use vnotch_core::settings::{export_settings_to_string, import_settings_from_string};
    use vnotch_rust::sys::m03::settings_transfer;
    let ctx = context();
    match kind {
        Transfer::Export => {
            let time = UtcTicks(ctx.clock.utc_ticks()).to_iso_string();
            let json = export_settings_to_string(data, env!("CARGO_PKG_VERSION"), &time)?;
            settings_transfer::write(path, &json)
                .map_err(|e| VnCoreError::Failure(format!("Settings export: {e:?}")))?;
            Ok(None)
        }
        Transfer::Import => {
            let json = settings_transfer::read(path)
                .map_err(|e| VnCoreError::Failure(format!("Settings import: {e:?}")))?
                .ok_or(VnCoreError::InvalidArg("Missing settings file"))?;
            let (mut imported, restart) =
                import_settings_from_string(&json, Some(data), ctx.protector)?;
            constrain_smart_crop(&mut imported, has_onnx_runtime);
            save_settings(store, &imported)?;
            Ok(Some((Box::new(imported), restart)))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickSetting {
    IdleAutoHide,
    InteractionSounds,
    ReduceMotion,
}

impl QuickSetting {
    pub fn enabled(self, data: &NotchSettings) -> bool {
        match self {
            Self::IdleAutoHide => data.enable_idle_auto_hide,
            Self::InteractionSounds => {
                data.enable_interaction_sounds && data.interaction_sound_volume > 0.0
            }
            Self::ReduceMotion => data.reduce_motion,
        }
    }

    pub fn apply(self, data: &mut NotchSettings, enabled: bool) {
        match self {
            Self::IdleAutoHide => data.enable_idle_auto_hide = enabled,
            Self::InteractionSounds => {
                data.enable_interaction_sounds = enabled;
                if enabled && data.interaction_sound_volume <= 0.0 {
                    data.interaction_sound_volume = NotchSettings::FALLBACK_SOUND_VOLUME;
                }
            }
            Self::ReduceMotion => data.reduce_motion = enabled,
        }
    }
}

pub enum ChromeOrder {
    Tabs(String),
    Controls(String),
}

impl ChromeOrder {
    pub fn apply(&self, settings: &mut NotchSettings) {
        match self {
            Self::Tabs(value) => settings.nav_tab_order.clone_from(value),
            Self::Controls(value) => settings.control_center_order.clone_from(value),
        }
    }
}

pub struct TranslationLanguages {
    pub source: String,
    pub target: String,
}

impl TranslationLanguages {
    pub fn apply(&self, data: &mut NotchSettings) {
        data.translation_source_language.clone_from(&self.source);
        data.translation_target_language.clone_from(&self.target);
    }
}

pub fn apply_inspector(data: &mut NotchSettings, position: Option<(f64, f64)>, close: bool) {
    if let Some((x, y)) = position {
        data.debug_window_x = Some(x);
        data.debug_window_y = Some(y);
    }
    if close {
        data.enable_debug_mode = false;
    }
}

pub(crate) fn personalize(data: &mut NotchSettings, developer: bool, extras: bool) {
    use vnotch_core::platform::nav_tabs::{SUPPORTED_NAV_TAB_KEYS, parse_unique_tokens};
    use vnotch_core::settings::normalize::toggle_navigation_tab;

    for (index, key) in SUPPORTED_NAV_TAB_KEYS.iter().enumerate() {
        let enabled = match *key {
            "AiUsage" => developer,
            "Timer" | "AudioMixer" => extras,
            _ => continue,
        };
        let visible = parse_unique_tokens(&data.visible_nav_tabs)
            .iter()
            .any(|name| name.eq_ignore_ascii_case(key));
        if visible != enabled {
            toggle_navigation_tab(data, index);
        }
    }
    data.personalization_pending = false;
}

enum Change {
    Personalize(bool, bool),
    Version,
    Widget(&'static str),
    Inspector(Option<(f64, f64)>, bool),
    Order(ChromeOrder),
    Languages(TranslationLanguages),
    Placement(Option<crate::devices::Placement>),
    Invisible(bool),
    Quick(QuickSetting, bool),
}

impl Change {
    fn save(self, store: &mut SettingsStoreCore) -> Result<()> {
        let mut data = store.load(&context()).settings;
        match self {
            Self::Personalize(developer, extras) => personalize(&mut data, developer, extras),
            Self::Version => data.last_run_version = env!("CARGO_PKG_VERSION").into(),
            Self::Widget(widget) => widget.clone_into(&mut data.expanded_widget),
            Self::Order(order) => order.apply(&mut data),
            Self::Languages(languages) => languages.apply(&mut data),
            Self::Placement(position) => {
                crate::devices::Placement::apply(position.as_ref(), &mut data);
            }
            Self::Invisible(enabled) => data.invisible_mode = enabled,
            Self::Quick(setting, enabled) => setting.apply(&mut data, enabled),
            Self::Inspector(position, close) => apply_inspector(&mut data, position, close),
        }
        store.save(&data, false, &context())?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cleanup {
    Cache,
    Log,
}

type CleanupResult = std::result::Result<u32, String>;
pub type Cleaned = Receiver<CleanupResult>;

static EXTRA_LOG_CLEARER: std::sync::OnceLock<fn() -> Result<()>> = std::sync::OnceLock::new();

pub(crate) fn register_log_clearer(clearer: fn() -> Result<()>) {
    let _ = EXTRA_LOG_CLEARER.set(clearer);
}

pub(crate) fn clear_crash_logs_in(dir: &Path) -> Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with("crash-")
            && Path::new(name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("log"))
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

fn cleanup(profile: &Path, kind: Cleanup, logger: Option<&RuntimeLogEngine>) -> Result<u32> {
    if kind == Cleanup::Cache {
        return clear_cache(profile);
    }
    let path = profile.join("vnotch-debug.log");
    let crash = profile.join("vnotch-crash.log");
    let offline;
    let engine = if let Some(engine) = logger {
        engine
    } else {
        offline = RuntimeLogEngine::create(&path, LogLevel::None, false)?;
        &offline
    };
    engine.clear(Some(&crash))?;
    if manage_startup()
        && let Some(clearer) = EXTRA_LOG_CLEARER.get()
    {
        clearer()?;
    }
    Ok(0)
}

enum Write {
    DismissDiscord,
    DismissSetting(&'static str),
    DismissAnnouncement(String),
    Cleanup(Cleanup, Sender<CleanupResult>),
    Transfer(
        Transfer,
        String,
        Box<NotchSettings>,
        Sender<TransferOutcome>,
    ),
    Change(Change),
    Apply(Box<NotchSettings>, Sender<Outcome>),
    Preset(Box<NotchSettings>, Option<i32>, Sender<Outcome>),
}

fn apply_preset(
    store: &mut SettingsStoreCore,
    data: &NotchSettings,
    selection: Option<i32>,
) -> Outcome {
    let recommended = vnotch_rust::sys::m03::recommend_hardware_tier();
    let ctx = context();
    let session = store.preset_session_mut();
    session.ensure_disk_backup_loaded(data, ctx.protector);
    session.notify_external_changed(data);
    let Some(id) = selection else {
        return Ok(Some(Box::new(Profile {
            state: session.status(data),
            recommended,
        })));
    };
    let state = if id == PERF_SELECTION_BACKUP {
        session.prepare_rollback(data, ctx.protector)
    } else {
        let params = PresetSelectParams {
            preset_id: id,
            current_snapshot: data,
            app_version: env!("CARGO_PKG_VERSION"),
        };
        session.prepare_select(&params, ctx.protector, ctx.clock)?
    };
    let state = save_preset(store, state, id)?;
    Ok(Some(Box::new(Profile { state, recommended })))
}

fn save_preset(
    store: &mut SettingsStoreCore,
    mut state: PresetSessionState,
    id: i32,
) -> std::result::Result<PresetSessionState, VnCoreError> {
    let applied = state
        .snapshot
        .as_mut()
        .ok_or(VnCoreError::InvalidArg("Missing preset backup"))?;
    constrain_smart_crop(applied, has_onnx_runtime);
    if id != PERF_SELECTION_BACKUP {
        state.active_selection =
            vnotch_core::perf::match_preset(vnotch_core::settings::to_perf_preset_state(applied));
    }
    save_settings(store, applied)?;
    let session = store.preset_session_mut();
    if id == PERF_SELECTION_BACKUP {
        session.commit_rollback_applied(applied);
    } else {
        session.commit_preset_applied(applied);
    }
    Ok(state)
}

fn badge_id(baseline: &str, key: &str) -> String {
    format!("new:{baseline}:{key}")
}

fn open_notices(profile: &Path) -> Result<i64> {
    let path = profile.join("seen-tray-settings.txt");
    vnotch_rust::open_notices(path.to_str().ok_or("Invalid setting notices path")?)
}

fn setting_notice(profile: &Path, key: &str, mark: bool) -> Result<bool> {
    let handle = open_notices(profile)?;
    let seen = notice_op(handle, key, u8::from(mark));
    notice_op(handle, key, 2)?;
    seen
}

fn discord_notice(profile: &Path, mark: bool) -> Result<bool> {
    setting_notice(profile, "discord-invite-GqdpQNyHd", mark)
}

fn unseen_badges(
    profile: &Path,
    baseline: &str,
    keys: &[&'static str],
) -> Result<HashSet<&'static str>> {
    if keys.is_empty() {
        return Ok(HashSet::new());
    }
    let handle = open_notices(profile)?;
    let result = keys
        .iter()
        .try_fold(HashSet::new(), |mut unseen, &key| -> Result<_> {
            if !notice_op(handle, &badge_id(baseline, key), 0)? {
                unseen.insert(key);
            }
            Ok(unseen)
        });
    notice_op(handle, "", 2)?;
    result
}

fn load_notices(profile: &Path) -> (bool, HashSet<&'static str>) {
    let discord_seen = discord_notice(profile, false).unwrap_or_else(|error| {
        super::media::report(format_args!("Loading Discord notice: {error}"));
        false
    });
    let keys = crate::settings_view::new_setting_keys();
    let unseen = unseen_badges(profile, SETTINGS_BASELINE, &keys).unwrap_or_else(|error| {
        super::media::report(format_args!("Loading setting badges: {error}"));
        HashSet::new()
    });
    (discord_seen, unseen)
}

pub type Announcements =
    Receiver<std::result::Result<Vec<vnotch_core::updater::PinnedAnnouncement>, VnCoreError>>;

fn announcement_cache(profile: &Path) -> Result<String> {
    profile
        .join("announcements-cache.json")
        .into_os_string()
        .into_string()
        .map_err(|_| "Invalid announcements cache path".into())
}

pub fn load_announcements() -> Result<Announcements> {
    use vnotch_rust::sys::m03::announcements::{
        FetchAnnouncementsRequest, fetch_unseen_announcements,
    };
    let cache_path = Some(announcement_cache(&profile_path()?)?);
    let (sender, receiver) = bounded(1);
    thread::Builder::new()
        .name("settings-announcements".into())
        .stack_size(512 * 1024)
        .spawn(move || {
            let result = fetch_unseen_announcements(&FetchAnnouncementsRequest {
                cache_path,
                url: None,
                force_refresh: false,
            })
            .map(|response| response.announcements);
            let _ = sender.send(result);
        })?;
    Ok(receiver)
}

fn mark_discussion_seen(profile: &Path, id: String) -> Result<()> {
    use vnotch_rust::sys::m03::announcements::{
        MarkAnnouncementsSeenRequest, mark_announcements_seen,
    };
    mark_announcements_seen(&MarkAnnouncementsSeenRequest {
        cache_path: announcement_cache(profile)?,
        ids: vec![id],
    })?;
    Ok(())
}

pub struct Preferences {
    discord_seen: std::sync::atomic::AtomicBool,
    unseen_settings: parking_lot::Mutex<HashSet<&'static str>>,
    sender: Option<Sender<Write>>,
    thread: Option<JoinHandle<()>>,
}

pub fn profile_path() -> Result<PathBuf> {
    let root =
        PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is unavailable")?);
    Ok(root.join("V-Notch/NativePreview"))
}

fn seed_profile(wpf: &Path, native: &Path) -> Result<()> {
    use vnotch_core::security::paths::validate_delete_path;
    use vnotch_core::settings::import_settings_from_string;
    use vnotch_rust::sys::m03::settings_transfer;

    if native.try_exists()? || !wpf.try_exists()? {
        return Ok(());
    }
    let ctx = context();
    validate_delete_path(wpf, &[], ctx.inspector)?;
    let source = wpf.to_str().ok_or("Invalid WPF settings path")?;
    let Some(raw) =
        settings_transfer::read(source).map_err(|e| format!("Reading WPF settings: {e:?}"))?
    else {
        return Ok(());
    };
    let (mut data, _) = import_settings_from_string(&raw, None, ctx.protector)?;
    data.auto_start = false;
    let mut store = SettingsStoreCore::new(native.to_str().ok_or("Invalid native settings path")?)?;
    store.initialize_if_missing(&data, &ctx)?;
    Ok(())
}

pub fn setup_preferences() -> Result<NotchSettings> {
    let path = profile_path()?.join("settings.json");
    if !path.try_exists()? {
        return Ok(NotchSettings::default());
    }
    let ctx = context();
    vnotch_core::security::paths::validate_delete_path(&path, &[], ctx.inspector)?;
    let source = path.to_str().ok_or("Invalid native settings path")?;
    let raw = vnotch_rust::sys::m03::settings_transfer::read(source)
        .map_err(|e| format!("Reading setup preferences: {e:?}"))?
        .ok_or("Missing setup preferences")?;
    Ok(vnotch_core::settings::import_settings_from_string(&raw, None, ctx.protector)?.0)
}

impl Preferences {
    pub fn open() -> Result<(Self, NotchSettings)> {
        let path = profile_path()?.join("settings.json");
        if manage_startup()
            && let Some(roaming) = std::env::var_os("APPDATA")
            && let Err(error) =
                seed_profile(&PathBuf::from(roaming).join("V-Notch/settings.json"), &path)
        {
            super::media::report(format_args!("Importing WPF preferences: {error}"));
        }
        let (preferences, mut settings) = Self::open_at(&path)?;
        constrain_smart_crop(&mut settings, has_onnx_runtime);
        Ok((preferences, settings))
    }

    fn read_startup(settings: &mut NotchSettings) {
        if manage_startup() {
            match PreviewStartup::read() {
                Ok(startup) => settings.auto_start = startup.enabled(),
                Err(error) => {
                    settings.auto_start = false;
                    super::media::report(format_args!("Preview startup read: {error}"));
                }
            }
        }
    }

    pub(crate) fn open_at(path: &Path) -> Result<(Self, NotchSettings)> {
        let mut store =
            SettingsStoreCore::new(path.to_str().ok_or("Invalid preview settings path")?)?;
        let mut loaded = store.load(&context());
        Self::read_startup(&mut loaded.settings);
        if !loaded.warnings.is_empty() {
            super::media::report(format_args!(
                "Preview recovered settings with {} warning(s)",
                loaded.warnings.len()
            ));
        }
        let profile = path
            .parent()
            .ok_or("Missing settings directory")?
            .to_owned();
        let logging = loaded.settings.enable_diagnostic_logging;
        let (discord_seen, unseen_settings) = load_notices(&profile);
        let (sender, receiver) = unbounded::<Write>();
        let thread = thread::Builder::new()
            .name("preview-settings".into())
            .stack_size(512 * 1024)
            .spawn(move || Self::write_loop(store, receiver, &profile, logging))?;
        Ok((
            Self {
                discord_seen: std::sync::atomic::AtomicBool::new(discord_seen),
                unseen_settings: parking_lot::Mutex::new(unseen_settings),
                sender: Some(sender),
                thread: Some(thread),
            },
            loaded.settings,
        ))
    }

    fn write_loop(
        mut store: SettingsStoreCore,
        receiver: Receiver<Write>,
        profile: &Path,
        logging: bool,
    ) {
        let logger = if cfg!(test) || std::env::var_os("VNOTCH_MAINVIEW_PROBE").is_some() {
            None
        } else {
            super::media::start_logging(&profile.join("vnotch-debug.log"), logging)
        };
        for write in receiver {
            Self::handle_write(&mut store, profile, logger.as_deref(), write);
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep write variants in one dispatch match"
    )]
    fn handle_write(
        store: &mut SettingsStoreCore,
        profile: &Path,
        logger: Option<&RuntimeLogEngine>,
        write: Write,
    ) {
        match write {
            Write::DismissAnnouncement(id) => {
                Self::notice_result(mark_discussion_seen(profile, id), "discussion");
            }
            Write::DismissDiscord => {
                Self::notice_result(discord_notice(profile, true).map(|_| ()), "Discord");
            }
            Write::DismissSetting(key) => {
                let id = badge_id(SETTINGS_BASELINE, key);
                Self::notice_result(
                    setting_notice(profile, &id, true).map(|_| ()),
                    "setting badge",
                );
            }
            Write::Cleanup(kind, reply) => {
                let result = cleanup(profile, kind, logger).map_err(|e| e.to_string());
                if let Err(SendError(Err(error))) = reply.send(result) {
                    super::media::report(format_args!("Settings cleanup on exit: {error}"));
                }
            }
            Write::Transfer(kind, path, data, reply) => {
                Self::process_transfer(store, logger, (kind, &path, &data), &reply);
            }
            Write::Change(change) => {
                Self::notice_result(change.save(store), "main window preference");
            }
            Write::Apply(data, reply) => {
                let result = save_settings(store, &data);
                if result.is_ok()
                    && let Some(log) = logger
                {
                    log.set_level(LogLevel::Info, data.enable_diagnostic_logging);
                }
                Self::respond(&reply, result.map(|()| None));
            }
            Write::Preset(data, id, reply) => {
                Self::respond(&reply, apply_preset(store, &data, id));
            }
        }
    }
    fn notice_result(result: Result<()>, name: &str) {
        if let Err(error) = result {
            super::media::report(format_args!("Saving {name}: {error}"));
        }
    }
    fn process_transfer(
        store: &mut SettingsStoreCore,
        logger: Option<&RuntimeLogEngine>,
        (kind, path, data): (Transfer, &str, &NotchSettings),
        reply: &Sender<TransferOutcome>,
    ) {
        let result = transfer_settings(store, kind, path, data);
        if let (Some(log), Ok(Some((imported, _)))) = (logger, &result) {
            log.set_level(LogLevel::Info, imported.enable_diagnostic_logging);
        }
        if let Err(SendError(Err(error))) = reply.send(result) {
            super::media::report(format_args!("Settings transfer on exit: {error}"));
        }
    }

    fn respond(reply: &Sender<Outcome>, result: Outcome) {
        if let Err(SendError(Err(error))) = reply.send(result) {
            super::media::report(format_args!("Settings save on exit: {error}"));
        }
    }

    pub fn cleanup(&self, kind: Cleanup) -> Result<Cleaned> {
        let (reply, result) = bounded(1);
        self.sender
            .as_ref()
            .ok_or("Settings worker stopped")?
            .send(Write::Cleanup(kind, reply))
            .map_err(|_| "Settings worker stopped")?;
        Ok(result)
    }

    pub fn preset(&self, data: &NotchSettings, id: Option<i32>) -> Result<Saved> {
        let (reply, result) = bounded(1);
        self.sender
            .as_ref()
            .ok_or("Settings worker stopped")?
            .send(Write::Preset(Box::new(data.clone_clean()), id, reply))
            .map_err(|_| "Settings worker stopped")?;
        Ok(result)
    }

    pub fn discord_seen(&self) -> bool {
        self.discord_seen.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn unseen_settings(&self) -> HashSet<&'static str> {
        self.unseen_settings.lock().clone()
    }

    pub fn dismiss_setting(&self, key: &'static str) -> Result<()> {
        let mut unseen = self.unseen_settings.lock();
        if unseen.contains(key) {
            self.sender
                .as_ref()
                .ok_or("Settings worker stopped")?
                .send(Write::DismissSetting(key))
                .map_err(|_| "Settings worker stopped")?;
            unseen.remove(key);
        }
        Ok(())
    }

    pub fn dismiss_announcement(&self, id: &str) -> Result<()> {
        self.sender
            .as_ref()
            .ok_or("Settings worker stopped")?
            .send(Write::DismissAnnouncement(id.to_owned()))
            .map_err(|_| "Settings worker stopped".into())
    }

    pub fn dismiss_discord(&self) -> Result<()> {
        if !self.discord_seen() {
            self.sender
                .as_ref()
                .ok_or("Settings worker stopped")?
                .send(Write::DismissDiscord)
                .map_err(|_| "Settings worker stopped")?;
            self.discord_seen
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(())
    }

    pub fn transfer(
        &self,
        kind: Transfer,
        path: String,
        data: &NotchSettings,
    ) -> Result<Transferred> {
        let (reply, result) = bounded(1);
        self.sender
            .as_ref()
            .ok_or("Settings worker stopped")?
            .send(Write::Transfer(
                kind,
                path,
                Box::new(data.clone_clean()),
                reply,
            ))
            .map_err(|_| "Settings worker stopped")?;
        Ok(result)
    }

    pub fn save(&self, settings: &NotchSettings) -> Result<Saved> {
        let (reply, result) = bounded(1);
        self.sender
            .as_ref()
            .ok_or("Settings worker stopped")?
            .send(Write::Apply(Box::new(settings.clone_clean()), reply))
            .map_err(|_| "Settings worker stopped")?;
        Ok(result)
    }

    fn change(&self, change: Change) -> Result<()> {
        self.sender
            .as_ref()
            .ok_or("Settings worker stopped")?
            .send(Write::Change(change))
            .map_err(|_| "Settings worker disconnected")?;
        Ok(())
    }

    pub fn record_version(&self, data: &mut NotchSettings) -> Result<()> {
        if data.last_run_version != env!("CARGO_PKG_VERSION") {
            self.change(Change::Version)?;
            data.last_run_version = env!("CARGO_PKG_VERSION").into();
        }
        Ok(())
    }

    pub fn save_placement(&self, position: Option<crate::devices::Placement>) -> Result<()> {
        self.change(Change::Placement(position))
    }

    pub fn save_widget(&self, widget: &'static str) -> Result<()> {
        self.change(Change::Widget(widget))
    }

    pub fn save_languages(&self, languages: TranslationLanguages) -> Result<()> {
        self.change(Change::Languages(languages))
    }

    pub fn save_inspector(&self, position: Option<(f64, f64)>, close: bool) -> Result<()> {
        self.change(Change::Inspector(position, close))
    }

    pub fn save_personalization(&self, developer: bool, extras: bool) -> Result<()> {
        self.change(Change::Personalize(developer, extras))
    }

    pub fn save_invisible(&self, enabled: bool) -> Result<()> {
        self.change(Change::Invisible(enabled))
    }

    pub fn save_quick_setting(&self, setting: QuickSetting, enabled: bool) -> Result<()> {
        self.change(Change::Quick(setting, enabled))
    }

    pub fn save_order(&self, order: ChromeOrder) {
        if let Err(error) = self.change(Change::Order(order)) {
            super::media::report(format_args!("Navigation preferences: {error}"));
        }
    }
}

impl Drop for Preferences {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            super::media::report(format_args!("Preview settings worker exited unexpectedly"));
        }
    }
}
