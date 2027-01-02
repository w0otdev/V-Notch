use super::canvas::{Color, Rect};
use super::settings::{Preferences, QuickSetting, Saved};
use super::settings_glass::{self, GlassField};
use super::tray_hotkey::{Shortcut, Shortcuts};
use vnotch_core::ai_usage::{AiAccountUsage, AiUsageState};
use vnotch_core::i18n::LocaleService;
use vnotch_core::platform::nav_tabs::{
    SUPPORTED_NAV_TAB_KEYS, calculate_neighbor_offset, calculate_target_slot_hysteresis,
    resolve_full_nav_tab_order,
};
use vnotch_core::platform::{SmoothScrollInput, round_to_i32_ties_even, smooth_scroll_step};
use vnotch_core::settings::normalize;
pub use vnotch_core::settings::normalize::{effective_gpu, restart_endpoint};
use vnotch_core::settings::{
    NotchSettings, RestartCheckEndpoint, SettingsEditSession, check_requires_restart,
};
use vnotch_core::translation::{
    currency::SUPPORTED_CURRENCY_CODES,
    languages::{SUPPORTED_LANGUAGE_CODES, english_name},
};
use vnotch_core::updater::{PinnedAnnouncement, is_official_discussion_url};
use vnotch_rust::sys::m05::ai_usage::AiUsageCombinedSnapshot;

#[cfg(test)]
mod tests {
    use super::*;
    use vnotch_core::platform::nav_tabs::DEFAULT_NAV_TABS;

    #[test]
    fn shortcut_capture_ignores_text_cancels_clears_and_retries_conflicts() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Behavior);
        let mut shortcuts = Shortcuts::default();
        editor.edit(Action::Record(Shortcut::Microphone), 0.0);
        assert!(editor.input.entry.is_none());
        editor.insert_text("Ctrl+Alt+X");
        assert!(editor.data.microphone_hotkey.is_empty());
        assert!(!editor.record_hotkey(&mut shortcuts, None, (0, 0x4d)));
        assert_eq!(
            editor.hotkey_error(Shortcut::Microphone),
            Some("clipboard.invalidHotkey")
        );
        assert!(editor.record_hotkey(&mut shortcuts, None, (3, 0x4d)));
        assert_eq!(editor.data.microphone_hotkey, "Ctrl+Alt+M");
        assert!(editor.input.recording.is_none());
        editor.edit(Action::Record(Shortcut::Expand), 0.0);
        assert!(!editor.record_hotkey(&mut shortcuts, None, (3, 0x4d)));
        assert!(editor.data.expand_hotkey.is_empty());
        assert_eq!(
            editor.hotkey_error(Shortcut::Expand),
            Some("settings.hotkey.duplicate")
        );
        editor.edit(Action::Record(Shortcut::Microphone), 0.0);
        assert!(!editor.record_hotkey(&mut shortcuts, None, (0, 0x1b)));
        assert!(editor.input.recording.is_none());
        assert_eq!(editor.data.microphone_hotkey, "Ctrl+Alt+M");
        editor.edit(Action::Record(Shortcut::Microphone), 0.0);
        assert!(editor.record_hotkey(&mut shortcuts, None, (0, 0x2e)));
        assert!(editor.data.microphone_hotkey.is_empty());
    }

    #[test]
    fn query_edits_target_the_pending_selection_until_debounce() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        editor.edit(Action::Search, 0.0);
        editor.insert_text("ngữ 🔎blue");
        editor.move_query(QueryMove::Left, (true, false));
        editor.move_query(QueryMove::Left, (false, true));
        assert_eq!(editor.selected_query(), "🔎");
        editor.type_search("đ");
        assert_eq!(editor.search_input(), "ngữ đblue");
        assert_eq!(editor.input.query, "ngữ 🔎blue");
        editor.type_search("\u{8}");
        assert_eq!(editor.search_input(), "ngữ blue");
        editor.move_query(QueryMove::End, (false, true));
        assert_eq!(editor.selected_query(), "blue");
        editor.type_search("trời");
        editor.move_query(QueryMove::Home, (false, false));
        editor.delete_query(false);
        assert_eq!(editor.search_input(), "gữ trời");
        editor.move_query(QueryMove::Right, (true, true));
        assert_eq!(editor.selected_query(), "gữ ");
        editor.type_search("bầu ");
        assert_eq!(editor.search_input(), "bầu trời");
        editor.edit(Action::ClearSearch, 0.0);
        editor.type_search("abc");
        assert_eq!(editor.search_input(), "abc");
        assert!(editor.selected_query().is_empty());
    }

    #[test]
    fn applying_a_loaded_snapshot_updates_the_next_preview_comparison() {
        let data = NotchSettings {
            width: 400,
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::Performance);
        editor.data.width = 270;
        editor.committed(false);
        assert!(editor.edit(Action::Slider(Slider::Width), 1.0));
        assert_eq!(editor.data.width, 400);
        assert_eq!(editor.cancel().width, 270);
    }

    #[test]
    fn restart_prompt_follows_effective_gpu_priority_and_import() {
        let data = NotchSettings {
            gpu_preference: 0,
            process_priority: "Normal".into(),
            ..NotchSettings::default()
        };
        let mut editor = Editor::new(&data, Section::Performance);
        assert!(!editor.notices.restart_visible);
        editor.edit(Action::Select(Choice::Priority, 1), 0.0);
        assert!(editor.notices.restart_visible);
        editor.edit(Action::RestartLater, 0.0);
        editor.edit(Action::Page(Section::Appearance), 0.0);
        assert!(!editor.notices.restart_visible);
        editor.edit(Action::Select(Choice::Gpu, 1), 0.0);
        assert!(editor.notices.restart_visible);
        assert_eq!(editor.cancel().gpu_preference, 0);
        editor.imported(data.clone_clean(), false);
        assert!(!editor.notices.restart_visible);
        editor.data.notch_style = "LiquidGlass".into();
        editor.data.liquid_glass.use_gpu_refraction = true;
        editor.data.liquid_glass.use_ultimate_gpu = false;
        editor.edit(Action::UltimateGpu, 0.0);
        assert!(editor.notices.restart_visible);
        assert_eq!(effective_gpu(&editor.data), 2);
        editor.imported(data, true);
        assert!(editor.notices.restart_visible);
    }

    #[test]
    fn restart_prompt_clears_when_reverted_to_startup_even_after_apply() {
        let initial = NotchSettings {
            gpu_preference: 0,
            process_priority: "Normal".into(),
            ..NotchSettings::default()
        };
        let mut editor = Editor::new(&initial, Section::Performance);
        assert!(editor.edit(Action::Select(Choice::Gpu, 1), 0.0));
        assert!(editor.notices.restart_visible);
        assert!(editor.edit(Action::Select(Choice::Gpu, 0), 0.0));
        assert!(!editor.notices.restart_visible);
        assert!(editor.edit(Action::Select(Choice::Gpu, 2), 0.0));
        assert!(editor.notices.restart_visible);
        editor.committed(false);
        assert!(editor.edit(Action::Select(Choice::Gpu, 0), 0.0));
        assert!(!editor.notices.restart_visible);
    }

    #[test]
    fn reset_tabs_usage_and_update_inspector_keep_fields_in_sync() {
        let mut initial = NotchSettings {
            enable_debug_mode: true,
            ai_usage_show_account: false,
            ..NotchSettings::default()
        };
        let mut editor = Editor::new(&initial, Section::Appearance);
        assert!(editor.edit(Action::Tab(4), 0.0));
        assert!(editor.data.hide_camera);
        assert!(editor.edit(Action::ResetTabs, 0.0));
        assert!(!editor.data.hide_camera);

        assert!(editor.edit(Action::ResetUsage, 0.0));
        assert!(editor.data.ai_usage_show_account);

        editor.update_inspector(Some((120.0, 48.0)), true);
        let reverted = editor.cancel();
        assert!(!reverted.enable_debug_mode);
        assert_eq!(reverted.debug_window_x, Some(120.0));
        assert_eq!(reverted.debug_window_y, Some(48.0));
        initial.enable_debug_mode = false;
        assert_eq!(reverted.enable_debug_mode, initial.enable_debug_mode);
    }

    #[test]
    fn wheel_accumulates_while_moving_and_settles_on_the_clamped_target() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Behavior);
        editor.wheel(-120, 400.0);
        assert!(editor.scrolling());
        assert!(editor.advance_scroll(1.0 / 60.0, 400.0));
        assert!((editor.scroll - 40.0896).abs() < 1e-8);
        editor.wheel(-120, 400.0);
        for _ in 0..120 {
            editor.advance_scroll(1.0 / 120.0, 215.0);
        }
        assert!(!editor.scrolling());
        assert!((editor.scroll - 215.0).abs() < f64::EPSILON);
        editor.wheel(120, 215.0);
        editor.start_scroll(60.0, 3.0);
        editor.drag_scroll(45.0, 215.0);
        assert!(!editor.advance_scroll(0.06, 215.0));
        assert!((editor.scroll - 170.0).abs() < f64::EPSILON);
    }

    #[test]
    fn switching_pages_or_clearing_search_stops_the_previous_wheel_motion() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        for action in [
            Action::Page(Section::Privacy),
            Action::ClearSearch,
            Action::Reset,
        ] {
            editor.wheel(-120, 400.0);
            editor.advance_scroll(0.01, 400.0);
            editor.edit(action, 0.0);
            assert!(!editor.advance_scroll(0.01, 400.0));
            assert!(editor.scroll.abs() < f64::EPSILON);
        }
    }

    #[test]
    fn tuning_selection_edits_the_draft_until_enter() {
        let mut editor = Editor::new(
            &NotchSettings {
                enable_live_translation: true,
                ..Default::default()
            },
            Section::Translation,
        );
        editor.edit(Action::Tuning, 0.0);
        editor.edit(Action::Number(6), 0.0);
        editor.character('\u{1}');
        assert_eq!(editor.copy_selection(), "2048");
        editor.insert_text("406");
        editor.move_entry(QueryMove::Left, (false, false));
        editor.character('9');
        assert_eq!(editor.data.translation_context_size, 2048);
        editor.character('\r');
        assert_eq!(editor.data.translation_context_size, 4096);
        assert!(editor.input.entry.is_none() && editor.input.number.is_none());
    }

    #[test]
    fn tuning_commits_on_blur_and_clamps_only_on_commit() {
        let data = NotchSettings {
            enable_live_translation: true,
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::Translation);
        editor.edit(Action::Tuning, 0.0);
        editor.edit(Action::Number(6), 0.0);
        editor.insert_text("\u{8}");
        assert_eq!(editor.data.translation_context_size, 2048);
        editor.insert_text("99");
        editor.edit(Action::Number(7), 0.0);
        assert_eq!(editor.data.translation_context_size, 8192);
        editor.insert_text("wrong");
        editor.finish_number();
        assert_eq!(editor.data.translation_batch_size, 512);
        assert_eq!(editor.cancel().translation_context_size, 2048);
    }

    #[test]
    fn tuning_fast_preset_preserves_gpu_output_and_larger_caches() {
        let mut settings = NotchSettings {
            enable_live_translation: true,
            translation_cache_entries: 256,
            translation_gpu_layers: 20,
            translation_output_tokens: 900,
            language: "vi".into(),
            ..Default::default()
        };
        for (cpu, expected) in [(1, 1), (6, 3), (32, 4)] {
            fast_translation(&mut settings, cpu);
            assert_eq!(settings.translation_threads, expected);
            assert_eq!(settings.translation_batch_threads, expected);
            assert_eq!(settings.translation_cache_entries, 256);
            assert_eq!(settings.translation_output_tokens, 900);
            assert_eq!(settings.translation_gpu_layers, 20);
        }
        let mut editor = Editor::new(&settings, Section::Translation);
        editor.edit(Action::ResetTuning, 0.0);
        let defaults = NotchSettings::default();
        for field in TUNING {
            assert_eq!((field.read)(&editor.data), (field.read)(&defaults));
        }
        assert_eq!(editor.data.language, "vi");
        assert!(editor.data.enable_live_translation);
    }

    #[test]
    fn routing_discards_popup_focus_and_stops_scroll_but_reselect_keeps_position() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::System);
        editor.scroll = 120.0;
        editor.edit(Action::Page(Section::System), 0.0);
        assert_eq!(editor.scroll, 120.0);
        editor.wheel(-120, 600.0);
        editor.input.keyboard_focus = Some([254.0, 150.0, 300.0, 44.0]);
        editor.edit(Action::Dropdown(Choice::Language), 0.0);
        assert!(!editor.scrolling());
        editor.edit(Action::Page(Section::Translation), 0.0);
        assert!(editor.input.dropdown.is_none());
        assert!(editor.input.keyboard_focus.is_none());
        assert_eq!(editor.scroll, 0.0);
    }

    #[test]
    fn provider_change_drops_the_previous_models_undo_stack() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Spotlight);
        editor.edit(Action::Select(Choice::Provider, 0), 0.0);
        editor.edit(Action::Focus(Entry::AiModel), 0.0);
        editor.insert_text("first");
        editor.insert_text(" model");
        assert!(editor.can_undo());
        editor.edit(Action::Select(Choice::Provider, 1), 0.0);
        editor.edit(Action::Focus(Entry::AiModel), 0.0);
        assert!(!editor.can_undo());
        assert_eq!(editor.undo_text(), (false, false));
        assert_eq!(editor.data.spotlight_open_ai_model, "first model");
    }

    #[test]
    fn spotlight_switches_providers_without_mixing_credentials() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Spotlight);
        editor.edit(Action::Select(Choice::Opening, 1), 0.0);
        editor.edit(Action::Slider(Slider::AiSpeed), 1.0);
        assert!(editor.data.spotlight_default_ai);
        assert_eq!(editor.data.spotlight_ai_words_per_second, 30);
        for i in 0..4 {
            editor.edit(Action::Select(Choice::Provider, i), 0.0);
            editor.edit(Action::Focus(Entry::AiModel), 0.0);
            editor.insert_text(&format!("model-{i}"));
            editor.edit(Action::Focus(Entry::AiKey), 0.0);
            editor.insert_text(&format!("example-{i}"));
        }
        for i in (0..4).rev() {
            editor.edit(Action::Select(Choice::Provider, i), 0.0);
            assert_eq!(editor.entry_text(Entry::AiModel), format!("model-{i}"));
            assert_eq!(editor.entry_text(Entry::AiKey), format!("example-{i}"));
        }
        let old = editor.cancel();
        assert!(!old.spotlight_default_ai);
        assert!(old.spotlight_claude_model.is_empty());
    }

    #[test]
    fn reordering_keeps_each_rows_current_position_when_retargeted() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Advanced);
        let list = List::Lyrics;
        editor.edit(
            Action::Move {
                list,
                source: 0,
                target: 2,
            },
            0.0,
        );
        assert_eq!(editor.row_pose(list, 2).0, -132.0);
        assert_eq!(editor.row_pose(list, 0).0, 66.0);
        editor.advance_rows(0.110);
        assert!((editor.row_pose(list, 2).0 + 16.5).abs() < 0.001);
        editor.edit(
            Action::Move {
                list,
                source: 2,
                target: 1,
            },
            0.0,
        );
        assert!((editor.row_pose(list, 1).0 - 49.5).abs() < 0.001);
        editor.advance_rows(0.220);
        assert!(editor.rows.is_none());
        let list = List::Subtitles;
        editor.edit(
            Action::Move {
                list,
                source: 0,
                target: 1,
            },
            0.0,
        );
        assert_eq!(editor.row_pose(list, 1), (-48.0, 1.03));
        editor.advance_rows(0.200);
        assert_eq!(editor.row_pose(list, 1).1, 1.0);
        assert!(editor.row_pose(list, 1).0 < 0.0);
        editor.advance_rows(0.050);
        assert!(editor.rows.is_none());
    }

    #[test]
    fn usage_palette_only_commits_valid_hex_on_blur_and_resets_drafts() {
        let data = NotchSettings {
            enable_ai_usage_monitoring: true,
            ..NotchSettings::default()
        };
        let mut editor = Editor::new(&data, Section::AiUsage);
        editor.edit(
            Action::Choose(|s| &mut s.ai_usage_status_colors, false),
            0.0,
        );
        let codex = Entry::UsageColor(0);
        let claude = Entry::UsageColor(1);
        editor.edit(Action::Focus(codex), 0.0);
        editor.insert_text("\u{1}");
        editor.insert_text("  #aBC123  ");
        assert_eq!(editor.data.ai_usage_codex_color, data.ai_usage_codex_color);
        editor.edit(Action::Focus(claude), 0.0);
        assert_eq!(editor.data.ai_usage_codex_color, "#ABC123");
        editor.insert_text("\u{1}");
        editor.insert_text("#a12xy9");
        assert!(!editor.accounts.usage_invalid[1]);
        editor.finish_usage_color();
        assert!(editor.accounts.usage_invalid[1]);
        assert_eq!(editor.entry_text(claude), "#a12xy9");
        assert_eq!(
            editor.data.ai_usage_claude_color,
            data.ai_usage_claude_color
        );
        editor.edit(Action::ResetUsage, 0.0);
        assert_eq!(editor.entry_text(claude), data.ai_usage_claude_color);
        assert!(!editor.accounts.usage_invalid[1]);
        assert_eq!(
            editor.cancel().ai_usage_codex_color,
            data.ai_usage_codex_color
        );
    }

    #[test]
    fn youtube_visibility_does_not_modify_the_key_or_unmask_other_fields() {
        let mut editor = Editor::new(
            &NotchSettings {
                enable_you_tube_api: true,
                you_tube_api_key: Some("sample".into()),
                ..NotchSettings::default()
            },
            Section::Advanced,
        );
        assert!(editor.masked(Entry::Youtube));
        editor.edit(Action::RevealYoutube, 0.0);
        assert!(!editor.masked(Entry::Youtube));
        assert!(editor.masked(Entry::AiKey));
        assert_eq!(editor.entry_text(Entry::Youtube), "sample");
        editor.edit(Action::RevealYoutube, 0.0);
        assert!(editor.masked(Entry::Youtube));
    }

    #[test]
    fn update_icons_retarget_the_current_scale_and_obey_reduced_motion() {
        let mut icon = UpdateIcon::default();
        icon.target((true, false), false);
        icon.advance(0.050);
        let enlarged = icon.scale();
        assert!(enlarged > 1.0 && enlarged < 1.15);
        icon.target((true, true), false);
        assert_eq!(icon.scale(), enlarged);
        icon.advance(0.080);
        assert_eq!(icon.scale(), 0.88);
        icon.target((true, false), false);
        icon.advance(0.180);
        assert_eq!(icon.scale(), 1.15);
        icon.target((true, false), true);
        assert_eq!(icon.scale(), 1.0);
        assert!(icon.highlighted);
    }

    #[test]
    fn custom_model_selection_survives_localization_and_removal() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Translation);
        let locale = LocaleService::new(&[]);
        let id = "custom-1234567890abcdef1234567890abcdef";
        let model = vnotch_core::translation::custom_manifest::CustomManifest {
            name: "Local sample".into(),
            size: 512,
            hash: "a".repeat(64),
            prompt_kind: 1,
            model_path: None,
        };
        let index = catalog().count();
        editor.model.custom.insert(id.into(), model);
        editor.edit(Action::Select(Choice::Model, index), 0.0);
        locale.set_language("vi");
        let (labels, selected) = Choice::Model.options(&editor, &locale);
        assert_eq!(selected, Some(index));
        assert!(labels[index].contains("Local sample"));
        assert_eq!(editor.data.translation_model_id, id);
        editor.edit(Action::Select(Choice::CustomPrompt, 2), 0.0);
        assert_eq!(editor.model.prompt, 2);
        assert!(!editor.remove_custom_selection(id));
        assert_eq!(
            editor.data.translation_model_id,
            "qwen3-4b-instruct-2507-q4km-v1"
        );
        assert!(crate::translation_models::selected(&editor.data).is_some());
        let saved_custom = NotchSettings {
            translation_model_id: id.into(),
            ..NotchSettings::default()
        };
        let mut saved_editor = Editor::new(&saved_custom, Section::Translation);
        assert!(saved_editor.remove_custom_selection(id));
        assert_eq!(
            saved_editor.baseline().translation_model_id,
            "qwen3-4b-instruct-2507-q4km-v1"
        );
    }

    #[test]
    fn typed_choices_keep_ids_independent_of_translated_labels() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Translation);
        let locale = LocaleService::new(&[]);
        for kind in [
            Choice::Source,
            Choice::Target,
            Choice::Currency,
            Choice::Model,
            Choice::Skin,
            Choice::GlassPreset,
            Choice::Expanded,
            Choice::ClockStyle,
        ] {
            let (list, selected) = kind.options(&editor, &locale);
            assert!(selected.is_some() && list.len() > 1);
            let index = list.len() - 1;
            editor.edit(Action::Select(kind, index), 0.0);
            locale.set_language("vi");
            assert_eq!(kind.options(&editor, &locale).1, Some(index));
            editor.edit(Action::Select(kind, list.len()), 0.0);
            assert_eq!(kind.options(&editor, &locale).1, Some(index));
        }
        assert_eq!(editor.data.notch_style, "liquidglass");
        assert_eq!(editor.cancel().translation_source_language, "auto");
    }

    #[test]
    fn inactive_groups_have_no_clickable_inputs() -> crate::Result<()> {
        let mut view = crate::settings_view::SettingsView::new(96)?;
        let mut editor = Editor::new(&NotchSettings::default(), Section::Translation);
        view.draw(&editor)?;
        assert!(view.hit((345.0, 430.0)).is_none());
        let (_, action) = view.hit((775.0, 222.0)).unwrap();
        editor.edit(action, 0.0);
        view.draw(&editor)?;
        assert!(matches!(
            view.hit((345.0, 430.0)),
            Some((_, Action::Dropdown(Choice::Source)))
        ));
        editor.section = Section::Spotlight;
        editor.data.enable_spotlight = false;
        view.draw(&editor)?;
        assert!(view.hit((345.0, 350.0)).is_none());
        editor.section = Section::Updates;
        editor.data.enable_local_only_mode = true;
        view.draw(&editor)?;
        assert!(view.hit((755.0, 425.0)).is_none());
        Ok(())
    }

    #[test]
    fn behavior_keeps_disabled_controls_in_place_and_respects_notification_dependencies()
    -> crate::Result<()> {
        let toggle_for = |view: &crate::settings_view::SettingsView,
                          field: fn(&NotchSettings) -> bool| {
            view.find_hit(|action| match action {
                Action::Toggle(f) => {
                    let mut probe = NotchSettings::default();
                    let before = field(&probe);
                    *f(&mut probe) = !before;
                    field(&probe) != before
                }
                _ => false,
            })
        };
        let slider_for = |view: &crate::settings_view::SettingsView, target: Slider| {
            view.find_hit(|action| matches!(action, Action::Slider(s) if s == target))
        };
        let mut editor = Editor::new(&NotchSettings::default(), Section::Behavior);
        let mut view = crate::settings_view::SettingsView::new(96)?;
        view.draw(&editor)?;
        view.focus_matching(&mut editor, |action| {
            let Action::Toggle(field) = action else {
                return false;
            };
            let mut probe = NotchSettings::default();
            *field(&mut probe) = true;
            probe.enable_idle_auto_hide
        })?;
        assert!(slider_for(&view, Slider::IdleDelay).is_none());
        let (rect, idle_toggle) = toggle_for(&view, |s| s.enable_idle_auto_hide).unwrap();
        assert!(matches!(
            view.hit((rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5)),
            Some((_, Action::Toggle(_)))
        ));
        editor.edit(idle_toggle, 0.0);
        view.draw(&editor)?;
        assert!(slider_for(&view, Slider::IdleDelay).is_some());
        let (_, notifications) = toggle_for(&view, |s| s.show_system_notifications).unwrap();
        let (_, dismiss) = toggle_for(&view, |s| s.auto_dismiss_notifications).unwrap();
        editor.edit(notifications, 0.0);
        view.draw(&editor)?;
        assert!(toggle_for(&view, |s| s.auto_dismiss_notifications).is_none());
        editor.scroll = view.max_scroll;
        view.draw(&editor)?;
        assert!(slider_for(&view, Slider::NotificationDuration).is_none());
        editor.edit(notifications, 0.0);
        view.draw(&editor)?;
        let (srect, slider) = slider_for(&view, Slider::NotificationDuration).unwrap();
        assert!(matches!(
            view.hit((srect[0] + srect[2] * 0.5, srect[1] + srect[3] * 0.5)),
            Some((_, Action::Slider(Slider::NotificationDuration)))
        ));
        for (position, ms) in [(0.0, 1500), (0.5, 8250), (1.0, 15000)] {
            editor.edit(slider, position);
            assert_eq!(editor.data.notification_duration, ms);
        }
        editor.edit(dismiss, 0.0);
        view.draw(&editor)?;
        assert!(slider_for(&view, Slider::NotificationDuration).is_none());
        assert_eq!(editor.cancel().notification_duration, 5000);
        Ok(())
    }

    #[test]
    fn idle_hide_delay_matches_seconds_slider_and_cancel_restores_baseline() {
        let original = NotchSettings::default();
        let mut editor = Editor::new(&original, Section::Behavior);
        let delay = Slider::IdleDelay;
        for (position, expected) in [(0.0, 100), (0.5, 15_050), (1.0, 30_000)] {
            editor.edit(Action::Slider(delay), position);
            assert_eq!(delay.read(&editor.data), expected);
        }
        assert_eq!(delay.read(&editor.cancel()), original.idle_auto_hide_delay);
    }

    #[test]
    fn idle_options_use_stable_codes_and_restore_on_cancel() -> crate::Result<()> {
        let original = NotchSettings::default();
        let mut editor = Editor::new(&original, Section::Appearance);
        let mut view = crate::settings_view::SettingsView::new(120)?;
        let locale = LocaleService::new(&[]);
        view.draw(&editor)?;
        let start = view.max_scroll;
        for (index, id) in ["none", "time", "weather", "both"].iter().enumerate() {
            editor.edit(Action::Select(Choice::Idle, index), 0.0);
            assert_eq!(&editor.data.idle_widget, id);
            assert_eq!(Choice::Idle.options(&editor, &locale).1, Some(index));
            view.draw(&editor)?;
            assert_eq!(view.max_scroll > start, index != 0);
        }
        editor.edit(Action::Slider(Slider::IdleOpacity), 0.72);
        assert_eq!(Slider::IdleOpacity.read(&editor.data), 72);
        editor.edit(Action::Select(Choice::Idle, 9), 0.0);
        assert_eq!(editor.data.idle_widget, "both");
        let restored = editor.cancel();
        assert_eq!(restored.idle_widget, original.idle_widget);
        assert_eq!(Slider::IdleOpacity.read(&restored), 100);
        Ok(())
    }

    #[test]
    fn manual_weather_city_follows_enabled_state_and_reverts_on_cancel() -> crate::Result<()> {
        let mut editor = Editor::new(&NotchSettings::default(), Section::System);
        let mut ui = crate::settings_view::SettingsView::new(120)?;
        ui.draw(&editor)?;
        assert!(ui.hit((300.0, 470.0)).is_none());
        let (_, toggle) = ui.hit((760.0, 355.0)).unwrap();
        assert!(editor.edit(toggle, 0.0));
        ui.draw(&editor)?;
        let (_, focus) = ui.hit((300.0, 470.0)).unwrap();
        editor.edit(focus, 0.0);
        for ch in "Huếy\u{8}".chars() {
            editor.character(ch);
        }
        assert_eq!(editor.data.manual_city, "Huế");
        editor.edit(Action::Page(Section::Appearance), 0.0);
        editor.character('x');
        assert_eq!(editor.data.manual_city, "Huế");
        assert!(editor.cancel().manual_city.is_empty());
        Ok(())
    }

    #[test]
    fn settings_status_follows_the_monitor_and_masks_stale_private_data() {
        let data = NotchSettings {
            enable_ai_usage_monitoring: true,
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::AiUsage);
        let mut account = AiAccountUsage::with_state("Codex", AiUsageState::Ready);
        account.plan = Some("test-plan".into());
        account.account_label = Some("test-account".into());
        let snapshot = AiUsageCombinedSnapshot {
            codex: Some(account),
            ..Default::default()
        };
        assert!(editor.update_usage(Some(&snapshot)));
        assert!(!editor.update_usage(Some(&snapshot)));
        let locale = LocaleService::new(&[]);
        assert_eq!(editor.usage_status(0, &locale), "test-account · test-plan");
        editor.data.ai_usage_show_account = false;
        assert_eq!(editor.usage_status(0, &locale), "test-plan");
        editor.data.enable_local_only_mode = true;
        assert_eq!(
            editor.usage_status(0, &locale),
            locale.get("aiUsage.state.PrivacyBlocked")
        );
        assert!(editor.update_usage(None));
        assert!(!editor.update_usage(None));
    }

    #[test]
    fn usage_status_matches_wpf_codex_detection_and_claude_bridge_states() {
        let data = NotchSettings {
            enable_ai_usage_monitoring: true,
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::AiUsage);
        let locale = LocaleService::new(&[]);
        locale.set_language("en");

        let codex_missing = AiAccountUsage::with_state("Codex", AiUsageState::NotInstalled);
        let mut claude_ready = AiAccountUsage::with_state("Claude", AiUsageState::Ready);
        claude_ready.plan = Some("pro".into());
        let repair_bridge = vnotch_core::ai_usage::ClaudeBridgeSetupStatus {
            has_settings_file: true,
            has_status_line: true,
            matches_bridge_command: true,
            has_custom_api_endpoint: false,
            needs_repair: true,
        };
        let snapshot = AiUsageCombinedSnapshot {
            codex: Some(codex_missing),
            claude: Some(claude_ready),
            claude_bridge: repair_bridge,
            ..Default::default()
        };
        assert!(editor.update_usage(Some(&snapshot)));
        assert_eq!(
            editor.usage_status(0, &locale),
            locale.get("aiUsage.statusMissing")
        );
        editor.accounts.has_codex = true;
        assert_eq!(
            editor.usage_status(0, &locale),
            locale.get("aiUsage.statusDetected")
        );
        assert_eq!(
            editor.usage_status(1, &locale),
            locale.get("aiUsage.claudeNotConnected")
        );
        editor.accounts.usage_bridge.needs_repair = false;
        assert_eq!(editor.usage_status(1, &locale), "pro");
        editor.accounts.usage[1] =
            Some(AiAccountUsage::with_state("Claude", AiUsageState::Waiting));
        editor.accounts.usage_bridge.has_custom_api_endpoint = true;
        assert_eq!(
            editor.usage_status(1, &locale),
            locale.get("aiUsage.claudeCustomEndpoint")
        );
    }

    #[test]
    fn enabling_ai_usage_appends_nav_tab_only_when_missing() {
        let data = NotchSettings {
            enable_ai_usage_monitoring: false,
            visible_nav_tabs: "Media,Timer".into(),
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::AiUsage);
        editor.edit(Action::Toggle(|s| &mut s.enable_ai_usage_monitoring), 0.0);
        assert!(editor.data.enable_ai_usage_monitoring);
        assert_eq!(editor.data.visible_nav_tabs, "Media,Timer,AiUsage");

        editor.edit(Action::Toggle(|s| &mut s.enable_ai_usage_monitoring), 0.0);
        assert!(!editor.data.enable_ai_usage_monitoring);
        assert_eq!(editor.data.visible_nav_tabs, "Media,Timer,AiUsage");

        editor.edit(Action::Toggle(|s| &mut s.enable_ai_usage_monitoring), 0.0);
        assert_eq!(editor.data.visible_nav_tabs, "Media,Timer,AiUsage");
    }

    #[test]
    fn reset_revokes_spotify_canvas_consent_and_preserves_cpp26_notice() {
        let initial = NotchSettings {
            has_seen_cpp26_notice: true,
            enable_spotify_canvas: true,
            allow_online_canvas: true,
            spotify_canvas_consent_version: 1,
            width: 340,
            ..NotchSettings::default()
        };
        let mut editor = Editor::new(&initial, Section::Advanced);
        assert!(editor.edit(Action::Reset, 0.0));
        assert!(editor.data.has_seen_cpp26_notice);
        assert!(!editor.data.enable_spotify_canvas);
        assert!(!editor.data.allow_online_canvas);
        assert_eq!(editor.data.spotify_canvas_consent_version, 0);
        assert_eq!(editor.data.width, NotchSettings::default().width);
        let reverted = editor.cancel();
        assert!(reverted.enable_spotify_canvas && reverted.allow_online_canvas);
        assert_eq!(reverted.spotify_canvas_consent_version, 1);
    }

    #[test]
    fn reset_tabs_restores_both_order_and_visibility() {
        let initial = NotchSettings {
            nav_tab_order: "Timer,Media".into(),
            visible_nav_tabs: "Media,Timer".into(),
            ..NotchSettings::default()
        };
        let mut editor = Editor::new(&initial, Section::Appearance);
        assert!(editor.edit(Action::ResetTabs, 0.0));
        assert_eq!(editor.data.nav_tab_order, DEFAULT_NAV_TABS);
        assert_eq!(editor.data.visible_nav_tabs, DEFAULT_NAV_TABS);
        assert_eq!(editor.cancel().visible_nav_tabs, "Media,Timer");
    }

    #[test]
    fn set_codex_executable_commits_pending_input_and_reverts_on_cancel() {
        let initial = NotchSettings {
            enable_ai_usage_monitoring: true,
            ai_usage_status_colors: false,
            ..NotchSettings::default()
        };
        let mut editor = Editor::new(&initial, Section::AiUsage);
        editor.edit(Action::Focus(Entry::UsageColor(0)), 0.0);
        editor.insert_text("\u{1}");
        editor.insert_text("#12ab34");
        assert!(editor.set_codex_executable(r"C:\Tools\codex.exe".into()));
        assert_eq!(editor.data.ai_usage_codex_color, "#12AB34");
        assert_eq!(editor.data.codex_usage_executable, r"C:\Tools\codex.exe");
        assert!(editor.input.entry.is_none());
        let reverted = editor.cancel();
        assert!(reverted.codex_usage_executable.is_empty());
        assert_eq!(reverted.ai_usage_codex_color, initial.ai_usage_codex_color);
    }

    #[test]
    fn local_only_disables_network_hit_targets_without_losing_saved_preferences()
    -> super::super::Result<()> {
        let mut dialog = crate::settings_view::SettingsView::new(120)?;
        let mut editor = Editor::new(&NotchSettings::default(), Section::Privacy);
        dialog.draw(&editor)?;
        let (_, local) = dialog.hit((770.0, 219.0)).unwrap();
        assert!(dialog.hit((770.0, 370.0)).is_some());
        editor.edit(local, 0.0);
        dialog.draw(&editor)?;
        assert!(editor.data.enable_local_only_mode);
        assert!(editor.data.enable_online_artwork_lookup);
        assert!(dialog.hit((770.0, 370.0)).is_none());
        editor.edit(local, 0.0);
        dialog.draw(&editor)?;
        let (_, artwork) = dialog.hit((770.0, 370.0)).unwrap();
        editor.edit(artwork, 0.0);
        assert!(!editor.data.enable_online_artwork_lookup);
        assert!(editor.cancel().enable_online_artwork_lookup);
        Ok(())
    }

    #[test]
    fn dropdown_text_search_follows_the_displayed_label_and_waits_for_accept() {
        let locale = LocaleService::new(&[]);
        let mut editor = Editor::new(&NotchSettings::default(), Section::Translation);
        let before = editor.data.translation_model_id.clone();
        let labels = Choice::Model.options(&editor, &locale).0;
        editor.edit(Action::Dropdown(Choice::Model), 0.0);
        let rows = editor.model_rows();
        let last = rows.last().unwrap();
        assert!(editor.find_choice(&locale, &labels[last.index].to_lowercase(), false));
        let highlighted = editor.input.dropdown.unwrap();
        assert_eq!(highlighted.current, last.index);
        assert!(last.top + Dropdown::ROW - highlighted.offset <= Dropdown::VIEWPORT + 1e-6);
        assert!(!editor.find_choice(&locale, "missing-model-example", false));
        assert_eq!(editor.input.dropdown.unwrap().current, last.index);
        assert_eq!(editor.data.translation_model_id, before);
        editor.navigate_choice(&locale, ChoiceKey::Accept);
        assert_eq!(Choice::Model.options(&editor, &locale).1, Some(last.index));
    }

    #[test]
    fn navigating_a_long_dropdown_commits_only_on_accept() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::System);
        let locale = LocaleService::new(&[]);
        let langs = locale.available_languages();
        let before = editor.data.language.clone();
        assert!(langs.len() > 6);
        editor.edit(Action::Dropdown(Choice::Language), 0.0);
        editor.navigate_choice(&locale, ChoiceKey::End);
        let popup = editor.input.dropdown.unwrap();
        let full_height = f64::from(u32::try_from(langs.len()).unwrap()) * 38.32;
        assert!((popup.offset - (full_height - 200.0)).abs() < 1e-9);
        assert_eq!(popup.current, langs.len() - 1);
        editor.input.dropdown = None;
        assert_eq!(editor.data.language, before);
        editor.edit(Action::Dropdown(Choice::Language), 0.0);
        editor.navigate_choice(&locale, ChoiceKey::End);
        editor.navigate_choice(&locale, ChoiceKey::Up);
        editor.navigate_choice(&locale, ChoiceKey::Accept);
        assert_eq!(editor.data.language, langs[langs.len() - 2].code);
        assert!(editor.input.dropdown.is_none());
        assert_eq!(editor.cancel().language, before);
    }

    #[test]
    fn dropdown_wheel_scrolls_in_dips_and_hover_does_not_commit_or_scroll() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::System);
        let before = editor.data.language.clone();
        editor.edit(Action::Dropdown(Choice::Language), 0.0);
        let popup = editor.input.dropdown.as_mut().unwrap();
        popup.scroll_to(80.0);
        popup.wheel(-120);
        assert_eq!(popup.offset.to_bits(), 122.0_f64.to_bits());
        assert!(popup.hover(Some(3)));
        assert_eq!(popup.current, 3);
        assert_eq!(popup.offset.to_bits(), 122.0_f64.to_bits());
        assert!(!popup.hover(Some(3)));
        popup.wheel(120);
        popup.wheel(120);
        assert_eq!(popup.offset.to_bits(), 38.0_f64.to_bits());
        popup.wheel(120);
        assert_eq!(popup.offset.to_bits(), 0.0_f64.to_bits());
        assert!(!popup.hover(None));
        assert_eq!(popup.current, 3);
        assert_eq!(editor.data.language, before);
    }

    #[test]
    fn dropdown_reopens_on_a_complete_row_and_keyboard_reveals_clipped_options() {
        let mut popup = Dropdown::new(Choice::Language, 17, Some(7));
        assert!((popup.offset - 7.0 * 38.32).abs() < 1e-9);
        popup.scroll_to(14.0);
        popup.focus(0);
        assert_eq!(popup.offset.to_bits(), 0.0_f64.to_bits());
        popup.focus(5);
        assert!((popup.offset - (6.0 * 38.32 - 200.0)).abs() < 1e-9);
        popup.focus(16);
        assert!((popup.offset - (17.0 * 38.32 - 200.0)).abs() < 1e-9);
        popup.wheel(-120);
        assert!((popup.offset - (17.0 * 38.32 - 200.0)).abs() < 1e-9);
    }

    #[test]
    fn dragging_the_scroll_thumb_reaches_the_last_backup_button() -> crate::Result<()> {
        let mut editor = Editor::new(&NotchSettings::default(), Section::System);
        let mut ui = crate::settings_view::SettingsView::new(120)?;
        ui.draw(&editor)?;
        assert!(ui.max_scroll > 0.0);
        assert!(ui.hit((754.0, 550.0)).is_none());
        let (_, Action::ScrollThumb(ratio)) = ui.hit((853.0, 194.0)).unwrap() else {
            panic!("missing scroll thumb")
        };
        editor.start_scroll(194.0, ratio);
        editor.drag_scroll(720.0, ui.max_scroll);
        ui.draw(&editor)?;
        assert!(matches!(
            ui.hit((754.0, 550.0)),
            Some((
                _,
                Action::Transfer(super::super::settings::Transfer::Import)
            ))
        ));
        editor.drag_scroll(0.0, ui.max_scroll);
        assert!(editor.scroll.abs() < f64::EPSILON);
        Ok(())
    }

    #[test]
    fn battery_picker_tracks_ids_during_refresh_and_restores_on_cancel() {
        use vnotch_core::power::BluetoothBatteryDevice;
        let data = NotchSettings {
            battery_device_id: "BT-One".into(),
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::ControlCenter);
        let locale = LocaleService::new(&[]);
        let (labels, selected) = Choice::Battery.options(&editor, &locale);
        assert_eq!(selected, Some(2));
        assert!(labels[2].contains("BT-One"));
        editor.edit(Action::Dropdown(Choice::Battery), 0.0);
        let device = |id: &str, percentage, is_connected| BluetoothBatteryDevice {
            id: id.into(),
            name: "Headset".into(),
            percentage,
            is_connected,
        };
        editor.update_batteries(vec![
            device("bt-two", -1, true),
            device("bt-one", 73, true),
            device("bt-three", 40, false),
        ]);
        let (labels, selected) = Choice::Battery.options(&editor, &locale);
        assert_eq!(selected, Some(3));
        assert_eq!(editor.input.dropdown.unwrap().current, 3);
        assert_eq!(labels.len(), 5);
        assert_eq!(labels[2], "Headset · —");
        assert_eq!(labels[3], "Headset · 73%");
        assert!(!labels[4].contains("40%"));
        editor.navigate_choice(&locale, ChoiceKey::Up);
        editor.navigate_choice(&locale, ChoiceKey::Accept);
        assert_eq!(editor.data.battery_device_id, "bt-two");
        editor.edit(Action::Select(Choice::Battery, 1), 0.0);
        assert_eq!(
            editor.data.battery_device_id,
            vnotch_core::settings::AUTO_BLUETOOTH_BATTERY_DEVICE_ID
        );
        editor.edit(Action::Select(Choice::Battery, 0), 0.0);
        assert!(editor.data.battery_device_id.is_empty());
        assert_eq!(editor.cancel().battery_device_id, "BT-One");
    }

    #[test]
    fn unavailable_audio_and_empty_camera_choices_survive_discovery_and_cancel() {
        let data = NotchSettings {
            visualizer_audio_device_id: "dock".into(),
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::Devices);
        let locale = LocaleService::new(&[]);
        let (cameras, current) = Choice::Camera.options(&editor, &locale);
        assert_eq!(current, Some(0));
        assert_eq!(cameras, [locale.get("settings.camera.none")]);
        let (speakers, current) = Choice::Speaker.options(&editor, &locale);
        assert_eq!(current, Some(1));
        assert!(speakers[1].contains("dock"));
        editor.edit(Action::Select(Choice::Speaker, 1), 0.);
        assert_eq!(editor.data.visualizer_audio_device_id, "dock");
        editor
            .devices
            .speakers
            .push(vnotch_core::audio::mixer::AudioDeviceInfo {
                id: "dock".into(),
                friendly_name: "Headset".into(),
                is_default: false,
            });
        let (speakers, current) = Choice::Speaker.options(&editor, &locale);
        assert_eq!(current, Some(1));
        assert_eq!(speakers.len(), 2);
        assert_eq!(speakers[1], "Headset");
        editor.edit(Action::Select(Choice::Speaker, 0), 0.);
        assert!(editor.data.visualizer_audio_device_id.is_empty());
        assert_eq!(editor.cancel().visualizer_audio_device_id, "dock");
    }

    #[test]
    fn selecting_devices_updates_the_draft_by_id_and_cancel_restores_it() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Devices);
        editor
            .devices
            .cameras
            .push(vnotch_rust::sys::webcam::devices::WebcamDeviceInfo {
                id: "front".into(),
                name: "Front camera".into(),
            });
        editor.edit(Action::Dropdown(Choice::Camera), 0.0);
        editor.edit(Action::Select(Choice::Camera, 0), 0.0);
        assert_eq!(editor.data.camera_device_id, "front");
        assert!(editor.input.dropdown.is_none());
        assert!(editor.cancel().camera_device_id.is_empty());
    }

    #[test]
    fn provider_selection_reorders_without_dropping_entries_and_cancel_restores()
    -> crate::Result<()> {
        let data = NotchSettings {
            subtitle_priority: "auto,auto,bad".into(),
            ..Default::default()
        };
        assert_eq!(order(&data, List::Subtitles), ["auto", "native", "english"]);
        let mut editor = Editor::new(&data, Section::Advanced);
        let mut ui = crate::settings_view::SettingsView::new(120)?;
        ui.draw(&editor)?;
        let (_, second) = ui.hit((402.0, 465.0)).unwrap();
        editor.edit(second, 0.0);
        ui.draw(&editor)?;
        let (_, up) = ui.hit((752.0, 303.0)).unwrap();
        assert!(editor.edit(up, 0.0));
        let lyrics = order(&editor.data, List::Lyrics);
        assert_eq!(lyrics.len(), 17);
        assert_eq!(lyrics[0], "BetterLyrics");
        assert_eq!(editor.provider, 0);
        editor.edit(
            Action::Move {
                list: List::Subtitles,
                source: 0,
                target: 2,
            },
            0.0,
        );
        assert_eq!(editor.data.subtitle_priority, "native,english,auto");
        editor.edit(Action::Toggle(|s| &mut s.enable_spotify_lyrics), 0.0);
        ui.draw(&editor)?;
        assert!(ui.hit((402.0, 465.0)).is_none());
        assert!(ui.hit((791.0, 303.0)).is_none());
        assert_eq!(
            editor.cancel().lyrics_provider_priority,
            data.lyrics_provider_priority
        );
        Ok(())
    }

    #[test]
    fn entry_selection_tracks_unicode_and_protects_password_fields() {
        let mut editor = Editor::new(
            &NotchSettings {
                enable_weather: true,
                manual_city: "Đà Nẵng".into(),
                enable_you_tube_api: true,
                you_tube_api_key: Some("ab🔎cd".into()),
                ..Default::default()
            },
            Section::System,
        );
        editor.edit(Action::Focus(Entry::City), 0.0);
        editor.move_entry(QueryMove::Left, (true, true));
        assert_eq!(editor.copy_selection(), "Nẵng");
        editor.insert_text("Lạt");
        assert_eq!(editor.data.manual_city, "Đà Lạt");
        editor.edit(Action::Focus(Entry::Youtube), 0.0);
        editor.place_entry(2, false);
        editor.move_entry(QueryMove::Right, (false, true));
        assert!(editor.copy_selection().is_empty());
        editor.insert_text(" ");
        assert_eq!(editor.entry_text(Entry::Youtube), "ab🔎cd");
        editor.insert_text("X");
        assert_eq!(editor.entry_text(Entry::Youtube), "abXcd");
        editor.character('\u{1}');
        editor.edit(Action::RevealYoutube, 0.0);
        assert_eq!(editor.copy_selection(), "abXcd");
    }

    #[test]
    fn select_all_replaces_the_focused_field_and_clears_when_focus_moves() {
        let data = NotchSettings {
            enable_weather: true,
            manual_city: "Hồ Chí Minh".into(),
            enable_you_tube_api: true,
            you_tube_api_key: Some("sample".into()),
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::Advanced);
        editor.edit(Action::Focus(Entry::City), 0.0);
        editor.character('\u{1}');
        assert_eq!(editor.copy_selection(), "Hồ Chí Minh");
        editor.insert_text("東京");
        assert_eq!(editor.entry_text(Entry::City), "東京");
        assert!(editor.entry_range().is_empty());
        editor.character('\u{1}');
        editor.edit(Action::Focus(Entry::Youtube), 0.0);
        assert!(editor.entry_range().is_empty());
        editor.character('x');
        assert_eq!(editor.entry_text(Entry::Youtube), "samplex");
        editor.character('\u{1}');
        editor.character('\u{8}');
        assert_eq!(editor.entry_text(Entry::Youtube), "");
        assert_eq!(editor.cancel().manual_city, data.manual_city);
    }

    #[test]
    fn masked_edit_validates_the_draft_and_cancel_restores_it() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Advanced);
        editor.edit(Action::Toggle(|d| &mut d.enable_you_tube_api), 0.0);
        editor.edit(Action::Focus(Entry::Youtube), 0.0);
        assert!(editor.character('x'));
        assert_eq!(
            editor.youtube_status(),
            Some("settings.youtubeApi.statusTooShort")
        );
        for _ in 0..32 {
            editor.character('x');
        }
        assert_eq!(
            editor.youtube_status(),
            Some("settings.youtubeApi.statusMustStart")
        );
        editor.edit(Action::Page(Section::Appearance), 0.0);
        assert!(editor.input.entry.is_none());
        assert!(
            editor
                .cancel()
                .you_tube_api_key
                .unwrap_or_default()
                .is_empty()
        );
    }

    #[test]
    fn obsolete_keys_do_not_shift_editor_hit_slots() {
        let data = NotchSettings {
            nav_tab_order: "obsolete,Timer,Media".into(),
            control_center_order: "old,battery,bluetooth".into(),
            ..Default::default()
        };
        assert_eq!(order(&data, List::Tabs)[0], "Timer");
        assert_eq!(order(&data, List::Controls)[0], "battery");
        assert_eq!(order(&data, List::Tabs).len(), SUPPORTED_NAV_TAB_KEYS.len());
        assert_eq!(order(&data, List::Controls).len(), CONTROLS.len());
    }

    #[test]
    fn preview_revert_and_apply_use_different_baselines() {
        let settings = NotchSettings::default();
        let mut editor = Editor::new(&settings, Section::Appearance);
        editor.edit(Action::Slider(Slider::Width), 0.57);
        assert_eq!(editor.data.width, 271);
        assert_eq!(editor.session.baseline().width, settings.width);
        editor.session.commit(&editor.data);
        editor.edit(Action::Slider(Slider::Width), 1.4);
        assert_eq!(editor.data.width, 400);
        assert_eq!(editor.cancel().width, 271);
    }

    #[test]
    fn tab_visibility_order_and_external_drag_do_not_lose_other_edits() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        editor.edit(Action::Tab(2), 0.0);
        editor.edit(Action::Tab(0), 0.0);
        editor.edit(Action::Tab(4), 0.0);
        assert!(editor.data.hide_camera);
        assert!(editor.data.visible_nav_tabs.contains("Media"));
        assert!(!editor.data.visible_nav_tabs.contains("Timer"));
        let order = "Timer,Media,Secondary,AudioMixer,Camera,AiUsage,Notes";
        editor.external_order(&crate::settings::ChromeOrder::Tabs(order.into()));
        let controls = "battery,network,display,settings,bluetooth";
        editor.external_order(&crate::settings::ChromeOrder::Controls(controls.into()));
        assert!(editor.data.hide_camera);
        let restored = editor.cancel();
        assert!(!restored.hide_camera);
        assert_eq!(restored.nav_tab_order, order);
        assert_eq!(restored.control_center_order, controls);
    }

    #[test]
    fn color_drafts_support_partial_replacement_and_recover_after_invalid_input() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        editor.edit(Action::Input(false), 0.0);
        assert_eq!(editor.copy_selection(), "#000000");
        editor.place_entry(1, false);
        editor.place_entry(3, true);
        editor.insert_text("aB");
        assert_eq!(editor.data.notch_fill_color, "#AB0000");
        editor.character('\u{1}');
        editor.insert_text("bad");
        editor.edit(Action::Input(true), 0.0);
        assert!(editor.input.notch_invalid[0]);
        assert_eq!(editor.data.notch_fill_color, "#AB0000");
        editor.insert_text("  #eeddcc ");
        editor.edit(Action::Input(false), 0.0);
        assert_eq!(editor.data.notch_border_color, "#EEDDCC");
        assert_eq!(editor.copy_selection(), "bad");
        editor.edit(Action::Swatch(1, 0), 0.0);
        assert!(!editor.input.notch_invalid[0]);
        assert_eq!(editor.entry_text(Entry::NotchColor(false)), "#000000");
    }

    #[test]
    fn editing_hex_does_not_publish_partial_colors() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        editor.edit(Action::Input(false), 0.0);
        for ch in "#DeADB".chars() {
            editor.character(ch);
        }
        assert_eq!(editor.data.notch_fill_color, "#000000");
        editor.character('e');
        assert_eq!(editor.data.notch_fill_color, "#DEADBE");
    }

    #[test]
    fn control_slots_and_hit_regions_have_the_same_order() {
        let mut settings = NotchSettings::default();
        assert_eq!(
            control_offsets(&settings),
            [Some(155.0), Some(121.0), Some(87.0), Some(57.0), Some(27.0)]
        );
        settings.control_center_order = "settings,display,display,old".into();
        settings.show_display_indicator = false;
        assert_eq!(control_offsets(&settings)[4], Some(125.0));
        assert!(control_offsets(&settings)[3].is_none());
        settings.show_battery_indicator = false;
        assert_eq!(
            control_offsets(&settings),
            [Some(57.0), None, Some(27.0), None, Some(87.0)]
        );
        settings.show_bluetooth_indicator = false;
        assert_eq!(
            control_offsets(&settings),
            [None, None, Some(27.0), None, Some(57.0)]
        );
    }

    #[test]
    fn model_labels_mark_hardware_recommended_model_without_touching_default_qwen() {
        let locale = LocaleService::new(&[]);
        let mut editor = Editor::new(&NotchSettings::default(), Section::Translation);
        let badge = locale.get("translation.recommended");
        let (before, selected) = Choice::Model.options(&editor, &locale);
        assert_eq!(selected, Some(0));
        assert!(before.iter().all(|label| !label.contains(&badge)));
        editor.hardware = Some((16.0, 8.0, 12));
        let (after, selected) = Choice::Model.options(&editor, &locale);
        assert_eq!(selected, Some(0));
        assert_eq!(after[0], before[0]);
        let rec_index = catalog().position(|p| p.id == "hunyuan-mt-7b").unwrap();
        assert!(after[rec_index].ends_with(&format!(" · {badge}")));
        assert_eq!(after.iter().filter(|l| l.contains(&badge)).count(), 1);
    }

    #[test]
    fn live_priority_drag_reorders_tabs_controls_lyrics_and_subtitles_with_esc_cancel() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        let initial_tabs = order(&editor.data, List::Tabs);
        editor.begin_priority_drag(List::Tabs, 0, 100.0);
        assert_eq!(editor.update_priority_drag(102.0), (false, false));
        assert!(!editor.dragging_priority(Some(List::Tabs)));
        assert!(editor.update_priority_drag(195.0).0);
        assert!(editor.dragging_priority(Some(List::Tabs)));
        assert_eq!(editor.priority_drop_slot(List::Tabs), Some(2));
        assert_eq!(editor.row_top_index(List::Tabs), Some(0));
        editor.advance_rows(0.150);
        assert!((editor.row_pose(List::Tabs, 0).1 - 1.025).abs() < 1e-6);
        assert!(editor.finish_priority_drag(false));
        assert_eq!(order(&editor.data, List::Tabs)[2], initial_tabs[0]);
        assert!(editor.rows_moving());
        editor.advance_rows(0.250);
        assert!(!editor.rows_moving());
        let subs_before = order(&editor.data, List::Subtitles);
        editor.begin_priority_drag(List::Subtitles, 0, 200.0);
        assert_eq!(editor.update_priority_drag(203.0), (false, false));
        assert_eq!(editor.update_priority_drag(230.0), (true, true));
        assert_eq!(order(&editor.data, List::Subtitles)[1], subs_before[0]);
        assert!(editor.finish_priority_drag(true));
        assert_eq!(order(&editor.data, List::Subtitles), subs_before);
    }

    #[test]
    fn text_word_select_all_and_undo_redo_protect_masked_passwords() {
        let data = NotchSettings {
            enable_weather: true,
            manual_city: "Ho Chi Minh".into(),
            enable_you_tube_api: true,
            you_tube_api_key: Some("AIzaSecretKey".into()),
            ..NotchSettings::default()
        };
        let mut editor = Editor::new(&data, Section::System);
        editor.edit(Action::Search, 0.0);
        editor.type_search("alpha beta");
        editor.select_query_word(7);
        assert_eq!(editor.selected_query(), "beta");
        editor.select_query_all();
        assert_eq!(editor.selected_query(), "alpha beta");
        assert!(editor.can_undo() && editor.undo_text().0);
        assert_eq!(editor.search_input(), "");
        assert!(editor.can_redo() && editor.redo_text().0);
        assert_eq!(editor.search_input(), "alpha beta");
        editor.edit(Action::Focus(Entry::City), 0.0);
        editor.select_entry_word(4);
        assert_eq!(editor.copy_selection(), "Chi");
        editor.insert_text("Da");
        assert_eq!(editor.data.manual_city, "Ho Da Minh");
        assert!(editor.undo_text() == (true, true));
        assert_eq!(editor.data.manual_city, "Ho Chi Minh");
        editor.edit(Action::Focus(Entry::Youtube), 0.0);
        editor.select_entry_all();
        assert!(editor.copy_selection().is_empty());
    }

    #[test]
    fn tab_and_control_reorders_animate_smoothly_and_settle() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        editor.edit(
            Action::Move {
                list: List::Tabs,
                source: 0,
                target: 2,
            },
            0.0,
        );
        assert_eq!(editor.row_pose(List::Tabs, 2), (-88.0, 1.0));
        assert_eq!(editor.row_pose(List::Tabs, 0), (44.0, 1.0));
        editor.advance_rows(0.200);
        assert!(editor.rows.is_none());
        editor.edit(
            Action::Move {
                list: List::Controls,
                source: 1,
                target: 0,
            },
            0.0,
        );
        assert_eq!(editor.row_pose(List::Controls, 0), (66.0, 1.0));
        assert_eq!(editor.row_pose(List::Controls, 1), (-66.0, 1.0));
        editor.advance_rows(0.220);
        assert!(editor.rows.is_none());
    }

    #[test]
    fn ctrl_arrows_with_selection_move_by_word_while_plain_arrows_collapse() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        editor.edit(Action::Search, 0.0);
        editor.insert_text("alpha beta gamma");
        editor.select_query_all();
        editor.move_query(QueryMove::Left, (true, false));
        assert!(editor.selected_query().is_empty());
        assert_eq!(editor.query_caret(), "alpha beta ".len());
        editor.select_query_all();
        editor.move_query(QueryMove::Left, (false, false));
        assert!(editor.selected_query().is_empty() && editor.query_caret() == 0);
        editor.move_query(QueryMove::Right, (true, true));
        assert_eq!(editor.selected_query(), "alpha ");
        editor.move_query(QueryMove::Right, (true, false));
        assert!(editor.selected_query().is_empty());
        assert_eq!(editor.query_caret(), "alpha beta ".len());
        editor.move_query(QueryMove::Home, (true, true));
        assert_eq!(editor.selected_query(), "alpha beta ");
        editor.place_query(5, false);
        assert!(editor.selected_query().is_empty() && editor.query_caret() == 5);
        editor.place_query(10, true);
        assert_eq!(editor.selected_query(), " beta");
    }

    #[test]
    fn cancel_entry_edit_discards_number_and_color_drafts_and_resets_cursor() {
        let data = NotchSettings {
            enable_live_translation: true,
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::Translation);
        editor.edit(Action::Tuning, 0.0);
        editor.edit(Action::Number(6), 0.0);
        editor.select_entry_all();
        editor.insert_text("9999");
        assert!(editor.cancel_entry_edit());
        assert!(editor.input.entry.is_none() && editor.input.number.is_none());
        assert_eq!(
            editor.data.translation_context_size,
            data.translation_context_size
        );

        editor.edit(Action::Focus(Entry::UsageColor(0)), 0.0);
        editor.select_entry_all();
        editor.insert_text("bad");
        assert!(editor.cancel_entry_edit());
        assert_eq!(
            editor.entry_text(Entry::UsageColor(0)),
            data.ai_usage_codex_color
        );
        assert!(!editor.accounts.usage_invalid[0]);

        editor.edit(Action::Input(false), 0.0);
        editor.insert_text("#12");
        assert!(editor.cancel_entry_edit());
        assert_eq!(
            editor.entry_text(Entry::NotchColor(false)),
            data.notch_fill_color
        );
        assert!(!editor.input.notch_invalid[0] && editor.entry_range().is_empty());
    }
}

pub const SWATCHES: [(&str, Color, Color); 9] = [
    ("default", [215, 217, 222], [228, 230, 235]),
    ("blue", [139, 168, 200], [174, 193, 216]),
    ("purple", [176, 160, 200], [201, 189, 219]),
    ("pink", [207, 153, 184], [222, 183, 205]),
    ("red", [204, 150, 154], [221, 178, 181]),
    ("orange", [206, 172, 142], [222, 195, 171]),
    ("yellow", [199, 186, 135], [217, 206, 168]),
    ("green", [146, 180, 159], [178, 203, 190]),
    ("teal", [136, 180, 181], [173, 202, 204]),
];

pub const CONTROLS: [&str; 5] = ["bluetooth", "battery", "network", "display", "settings"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Tabs,
    Controls,
    Lyrics,
    Subtitles,
}

pub fn order(data: &NotchSettings, list: List) -> Vec<String> {
    let (order, keys): (&str, &[&str]) = match list {
        List::Controls => (&data.control_center_order, &CONTROLS),
        List::Tabs => (&data.nav_tab_order, &SUPPORTED_NAV_TAB_KEYS),
        List::Lyrics => {
            return vnotch_core::lyrics::normalize_provider_order(Some(
                &data.lyrics_provider_priority,
            ))
            .into_iter()
            .map(String::from)
            .collect();
        }
        List::Subtitles => {
            let known = ["native", "english", "auto"];
            let mut items = Vec::new();
            for item in data
                .subtitle_priority
                .split(',')
                .map(str::trim)
                .chain(known)
            {
                if known.contains(&item) && !items.contains(&item) {
                    items.push(item);
                }
            }
            return items.into_iter().map(String::from).collect();
        }
    };
    resolve_full_nav_tab_order(Some(order), Some(keys))
        .into_iter()
        .filter(|name| keys.iter().any(|key| key.eq_ignore_ascii_case(name)))
        .collect()
}

pub fn control_offsets(data: &NotchSettings) -> [Option<f64>; 5] {
    let mut offsets = [None; 5];
    let visible = [
        data.show_bluetooth_indicator,
        data.show_battery_indicator,
        data.show_network_indicator,
        data.show_display_indicator,
        data.show_settings_button,
    ];
    let mut x = 12.0;
    for key in order(data, List::Controls).iter().rev() {
        if let Some(i) = CONTROLS.iter().position(|&k| k.eq_ignore_ascii_case(key))
            && visible[i]
        {
            let width = crate::control_center::width(i);
            offsets[i] = Some(x + width / 2.0);
            x += width;
        }
    }
    offsets
}

pub fn color(text: &str) -> Option<Color> {
    let digits = text.strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let [_, r, g, b] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Section {
    Appearance,
    ControlCenter,
    Skins,
    Behavior,
    Devices,
    System,
    Privacy,
    Spotlight,
    AiUsage,
    Translation,
    FileTray,
    Advanced,
    Performance,
    Updates,
    Donating,
}
pub const SECTIONS: [(Section, &str); 15] = [
    (Section::Appearance, "settings.nav.appearance"),
    (Section::ControlCenter, "settings.nav.controlCenter"),
    (Section::Skins, "settings.nav.skins"),
    (Section::Behavior, "settings.nav.behavior"),
    (Section::Devices, "settings.nav.devices"),
    (Section::System, "settings.nav.system"),
    (Section::Privacy, "settings.nav.privacy"),
    (Section::Spotlight, "settings.nav.spotlight"),
    (Section::AiUsage, "nav.aiUsage"),
    (Section::Translation, "translation.title"),
    (Section::FileTray, "settings.trayAdvanced"),
    (Section::Advanced, "settings.nav.advanced"),
    (Section::Performance, "settings.nav.performance"),
    (Section::Updates, "settings.nav.updates"),
    (Section::Donating, "settings.nav.donating"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slider {
    Glass(GlassField),
    IslandWidth,
    IslandHeight,
    Width,
    Height,
    Radius,
    Opacity,
    IdleOpacity,
    Hover,
    IdleDelay,
    NotificationDuration,
    Delay,
    RetentionDays,
    Volume,
    BlurBrightness,
    Brightness,
    DarkOverlay,
    Fps,
    Motion,
    UsageBar,
    AiSpeed,
}

impl Slider {
    pub fn range(self) -> (i32, i32, i32) {
        match self {
            Self::Glass(field) => field.range(),
            Self::IslandWidth => (100, 520, 10),
            Self::IslandHeight => (24, 80, 2),
            Self::Width => (100, 400, 10),
            Self::Height => (20, 50, 2),
            Self::Radius => (0, 30, 2),
            Self::Opacity => (50, 100, 5),
            Self::Hover => (0, 500, 50),
            Self::NotificationDuration => (1500, 15_000, 500),
            Self::IdleDelay => (100, 30_000, 100),
            Self::Delay => (100, 2000, 50),
            Self::RetentionDays => (1, 90, 1),
            Self::UsageBar => (3, 10, 1),
            Self::BlurBrightness => (100, 200, 5),
            Self::Brightness => (20, 100, 5),
            Self::DarkOverlay => (0, 80, 5),
            Self::Volume | Self::Motion | Self::IdleOpacity => (0, 100, 5),
            Self::Fps => (30, 550, 1),
            Self::AiSpeed => (2, 30, 1),
        }
    }

    pub fn read(self, d: &NotchSettings) -> i32 {
        match self {
            Self::Glass(field) => field.read(&d.liquid_glass),
            Self::IslandWidth => d.dynamic_island_width,
            Self::IslandHeight => d.dynamic_island_height,
            Self::Width => d.width,
            Self::Height => d.height,
            Self::Radius => d.corner_radius,
            Self::IdleOpacity => round_to_i32_ties_even(d.idle_opacity),
            Self::Opacity => round_to_i32_ties_even(d.opacity * 100.0),
            Self::Hover => d.hover_expand_delay,
            Self::NotificationDuration => d.notification_duration,
            Self::IdleDelay => d.idle_auto_hide_delay,
            Self::Delay => d.clipboard_capture_delay,
            Self::RetentionDays => d.clipboard_retention_days,
            Self::BlurBrightness => round_to_i32_ties_even(d.media_blur_brightness_boost * 100.0),
            Self::Brightness => round_to_i32_ties_even(d.spotify_canvas_brightness * 100.0),
            Self::DarkOverlay => round_to_i32_ties_even(d.media_blur_dark_overlay * 100.0),
            Self::Volume => round_to_i32_ties_even(d.interaction_sound_volume * 100.0),
            Self::Fps => d.animation_fps,
            Self::AiSpeed => d.spotlight_ai_words_per_second,
            Self::Motion => d.ai_usage_motion_intensity,
            Self::UsageBar => d.ai_usage_bar_height,
        }
    }

    fn set(self, d: &mut NotchSettings, fraction: f64) {
        let (min, max, _) = self.range();
        let offset = fraction.clamp(0.0, 1.0) * f64::from(max - min);
        let value = min + round_to_i32_ties_even(offset.round());
        match self {
            Self::Glass(field) => field.edit(d, value),
            Self::IslandWidth => d.dynamic_island_width = value,
            Self::IslandHeight => d.dynamic_island_height = value,
            Self::Width => d.width = value,
            Self::Height => d.height = value,
            Self::Radius => d.corner_radius = value,
            Self::IdleOpacity => d.idle_opacity = f64::from(value),
            Self::Opacity => d.opacity = f64::from(value) / 100.0,
            Self::Hover => d.hover_expand_delay = value,
            Self::NotificationDuration => d.notification_duration = value,
            Self::IdleDelay => d.idle_auto_hide_delay = value,
            Self::Delay => d.clipboard_capture_delay = value,
            Self::RetentionDays => d.clipboard_retention_days = value,
            Self::BlurBrightness => d.media_blur_brightness_boost = f64::from(value) / 100.0,
            Self::Brightness => d.spotify_canvas_brightness = f64::from(value) / 100.0,
            Self::DarkOverlay => d.media_blur_dark_overlay = f64::from(value) / 100.0,
            Self::Volume => d.interaction_sound_volume = f64::from(value) / 100.0,
            Self::Fps => d.animation_fps = value,
            Self::AiSpeed => d.spotlight_ai_words_per_second = value,
            Self::Motion => d.ai_usage_motion_intensity = value,
            Self::UsageBar => d.ai_usage_bar_height = value,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Idle,
    Expanded,
    ClockStyle,
    Monitor,
    Battery,
    Camera,
    Speaker,
    Gpu,
    Priority,
    Language,
    Skin,
    GlassPreset,
    Opening,
    Provider,
    Source,
    Target,
    Model,
    CustomPrompt,
    Currency,
}

const PROVIDERS: [&str; 4] = ["OpenAI", "Gemini", "Claude", "DeepSeek"];
const IDLE: [&str; 4] = ["none", "time", "weather", "both"];
pub(crate) const EXPANDED: [&str; 8] = [
    "calendar",
    "clock",
    "wordclock",
    "digitalclock",
    "weather",
    "sysmon",
    "aiusage",
    "none",
];
const CLOCK_STYLES: [&str; 3] = ["analog", "digital", "wordclock"];
const SKINS: [&str; 2] = ["default", "liquidglass"];
use crate::translation_models::{Operation, catalog};

fn model_labels(locale: &LocaleService, hardware: Option<(f64, f64, usize)>) -> Vec<String> {
    let recommended = hardware.and_then(|(ram, vram, threads)| {
        vnotch_core::translation::policy::recommended_model_id(
            ram,
            vram,
            i32::try_from(threads).unwrap_or(i32::MAX),
        )
    });
    let badge = locale.get("translation.recommended");
    catalog()
        .map(|p| {
            let score = locale
                .get("translation.ratingCompact")
                .replace("{0}", &p.translation_rating.to_string());
            let tier = locale.get(&format!("translation.tier.{}", p.tier));
            let mut text = format!("{} · {score} · {tier}", p.display_name);
            if recommended == Some(p.id) {
                text.push_str(" · ");
                text.push_str(&badge);
            }
            text
        })
        .collect()
}

fn model_ids(panel: &ModelPanel) -> impl Iterator<Item = &str> {
    catalog()
        .map(|p| p.id)
        .chain(panel.custom.keys().map(String::as_str))
}

fn language_ids(source: bool) -> impl Iterator<Item = &'static str> {
    source
        .then_some("auto")
        .into_iter()
        .chain(SUPPORTED_LANGUAGE_CODES)
}

fn currency_ids() -> impl Iterator<Item = &'static str> {
    std::iter::once("auto").chain(SUPPORTED_CURRENCY_CODES)
}

fn language_name(
    code: &str,
    locale: &LocaleService,
    languages: &[vnotch_core::i18n::LanguageEntry],
) -> String {
    if code == "auto" {
        return locale.get("translation.autoDetect");
    }
    let name = languages
        .iter()
        .find(|l| l.code == code)
        .map_or_else(|| english_name(code), |l| l.name.as_str());
    format!("{name} ({code})")
}

#[allow(
    clippy::too_many_lines,
    reason = "The list entries and their stable IDs must follow the same order for every selector"
)]
impl Choice {
    pub fn options(self, editor: &Editor, locale: &LocaleService) -> (Vec<String>, Option<usize>) {
        let data = &editor.data;
        let devices = &editor.devices;
        match self {
            Self::Idle => (
                [
                    "settings.widget.none",
                    "settings.widget.clock",
                    "settings.widget.weather",
                    "settings.idleWidget.both",
                ]
                .map(|key| locale.get(key))
                .into(),
                IDLE.iter().position(|&id| id == data.idle_widget),
            ),
            Self::Expanded => (
                EXPANDED
                    .map(|id| locale.get(&format!("settings.widget.{id}")))
                    .into(),
                EXPANDED.iter().position(|&id| id == data.expanded_widget),
            ),
            Self::ClockStyle => (
                CLOCK_STYLES
                    .map(|id| locale.get(&format!("settings.clockPageStyle.{id}")))
                    .into(),
                CLOCK_STYLES
                    .iter()
                    .position(|&id| id == data.clock_page_style),
            ),
            Self::Skin => (
                SKINS
                    .map(|name| locale.get(&format!("settings.skin.{name}")))
                    .into(),
                Some(usize::from(
                    data.notch_style.eq_ignore_ascii_case("liquidglass"),
                )),
            ),
            Self::GlassPreset => (
                settings_glass::PRESETS
                    .map(|id| locale.get(&format!("settings.glass.preset.{id}")))
                    .into(),
                Some(
                    settings_glass::PRESETS
                        .iter()
                        .position(|id| id.eq_ignore_ascii_case(&data.liquid_glass_preset))
                        .unwrap_or_default(),
                ),
            ),
            Self::Opening => (
                ["spotlight.searchMode", "spotlight.ai.title"]
                    .map(|key| format!("Spotlight · {}", locale.get(key)))
                    .into(),
                Some(usize::from(data.spotlight_default_ai)),
            ),
            Self::Provider => (
                PROVIDERS.map(str::to_owned).into(),
                Some(
                    PROVIDERS
                        .iter()
                        .position(|&s| s == data.spotlight_ai_provider)
                        .unwrap_or_default(),
                ),
            ),
            Self::Source | Self::Target => {
                let source = self == Self::Source;
                let current = if source {
                    &data.translation_source_language
                } else {
                    &data.translation_target_language
                };
                let selected = language_ids(source).position(|code| code == current);
                let languages = locale.available_languages();
                (
                    language_ids(source)
                        .map(|code| language_name(code, locale, &languages))
                        .collect(),
                    selected,
                )
            }
            Self::Currency => (
                currency_ids()
                    .map(|s| {
                        if s == "auto" {
                            locale.get("translation.currencyAuto")
                        } else {
                            s.to_owned()
                        }
                    })
                    .collect(),
                currency_ids().position(|id| id == data.translation_target_currency),
            ),
            Self::Model => {
                let mut labels = model_labels(locale, editor.hardware);
                let suffix = locale.get("translation.customUnrated");
                labels.extend(
                    editor
                        .model
                        .custom
                        .values()
                        .map(|model| format!("{} · {suffix}", model.name)),
                );
                (
                    labels,
                    model_ids(&editor.model).position(|id| id == data.translation_model_id),
                )
            }
            Self::CustomPrompt => (
                vec![
                    locale.get("translation.category.general"),
                    "TranslateGemma".into(),
                    "Hunyuan-MT".into(),
                ],
                Some(editor.model.prompt),
            ),
            Self::Battery => devices.battery_choices(&data.battery_device_id, locale),
            Self::Monitor => devices.monitor_choices(data, locale),
            Self::Camera if devices.cameras.is_empty() => {
                (vec![locale.get("settings.camera.none")], Some(0))
            }
            Self::Camera => {
                let names = devices.cameras.iter().map(|d| d.name.clone()).collect();
                let index = devices
                    .cameras
                    .iter()
                    .position(|d| d.id == data.camera_device_id)
                    .unwrap_or(0);
                (names, Some(index))
            }
            Self::Speaker => devices.speaker_choices(&data.visualizer_audio_device_id, locale),
            Self::Gpu => {
                let names = ["auto", "igpu", "dgpu"]
                    .map(|s| locale.get(&format!("settings.gpuPreference.{s}")));
                (names.into(), usize::try_from(data.gpu_preference).ok())
            }
            Self::Priority => {
                let names = ["normal", "high"]
                    .map(|s| locale.get(&format!("settings.processPriority.{s}")));
                (
                    names.into(),
                    Some(usize::from(data.process_priority == "High")),
                )
            }
            Self::Language => {
                let entries = locale.available_languages();
                let selected = entries.iter().position(|l| l.code == data.language);
                (entries.into_iter().map(|l| l.name).collect(), selected)
            }
        }
    }

    fn apply(
        self,
        index: usize,
        data: &mut NotchSettings,
        (devices, panel): (&crate::devices::Devices, &mut ModelPanel),
    ) {
        match self {
            Self::Idle => {
                if let Some(&id) = IDLE.get(index) {
                    id.clone_into(&mut data.idle_widget);
                }
            }
            Self::Expanded => {
                if let Some(&id) = EXPANDED.get(index) {
                    id.clone_into(&mut data.expanded_widget);
                }
            }
            Self::ClockStyle => {
                if let Some(&id) = CLOCK_STYLES.get(index) {
                    id.clone_into(&mut data.clock_page_style);
                }
            }
            Self::Skin => {
                if let Some(&value) = SKINS.get(index) {
                    value.clone_into(&mut data.notch_style);
                    if value == "liquidglass" {
                        settings_glass::load_controls(data);
                    }
                }
            }
            Self::GlassPreset => settings_glass::select_preset(data, index),
            Self::Opening => {
                if index < 2 {
                    data.spotlight_default_ai = index == 1;
                }
            }
            Self::Provider => {
                if let Some(&name) = PROVIDERS.get(index) {
                    name.clone_into(&mut data.spotlight_ai_provider);
                }
            }
            Self::Source => {
                if let Some(code) = language_ids(true).nth(index) {
                    code.clone_into(&mut data.translation_source_language);
                }
            }
            Self::Target => {
                if let Some(code) = language_ids(false).nth(index) {
                    code.clone_into(&mut data.translation_target_language);
                }
            }
            Self::Model => {
                if let Some(id) = model_ids(panel).nth(index) {
                    id.clone_into(&mut data.translation_model_id);
                }
            }
            Self::CustomPrompt => {
                if index < 3 {
                    panel.prompt = index;
                }
            }
            Self::Currency => {
                if let Some(code) = currency_ids().nth(index) {
                    code.clone_into(&mut data.translation_target_currency);
                }
            }
            Self::Battery => {
                let source = devices
                    .battery_ids(&data.battery_device_id)
                    .nth(index)
                    .map(str::to_owned);
                if let Some(source) = source {
                    data.battery_device_id = source;
                }
            }
            Self::Monitor => {
                if let Some(display) = devices.displays.get(index)
                    && let Ok(idx) = i32::try_from(index)
                {
                    data.monitor_index = idx;
                    data.monitor_device_id.clone_from(&display.id);
                }
            }
            Self::Camera => {
                if let Some(camera) = devices.cameras.get(index) {
                    data.camera_device_id.clone_from(&camera.id);
                }
            }
            Self::Speaker if index == 0 => data.visualizer_audio_device_id.clear(),
            Self::Speaker => {
                if let Some(speaker) = devices.speakers.get(index - 1) {
                    data.visualizer_audio_device_id.clone_from(&speaker.id);
                }
            }
            Self::Gpu => {
                if let Some(value) = [0, 1, 2].get(index) {
                    data.gpu_preference = *value;
                }
            }
            Self::Priority => {
                if let Some(&name) = ["Normal", "High"].get(index) {
                    name.clone_into(&mut data.process_priority);
                }
            }
            Self::Language => {
                if let Some(language) = LocaleService::new(&[]).available_languages().get(index) {
                    data.language.clone_from(&language.code);
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
pub struct Dropdown {
    pub kind: Choice,
    pub offset: f64,
    header_height: f64,
    pub current: usize,
    pub selected: Option<usize>,
    pub count: usize,
    pub highlighted: bool,
}

impl Dropdown {
    pub const ROW: f64 = 38.32;
    pub const HEADER: f64 = 26.0;
    pub const VIEWPORT: f64 = 200.0;
    const PAGE: usize = 5;

    pub fn new(kind: Choice, count: usize, selected: Option<usize>) -> Self {
        let selected = selected.filter(|&i| i < count);
        let mut popup = Self {
            kind,
            count,
            selected,
            current: selected.unwrap_or_default(),
            highlighted: selected.is_some(),
            offset: 0.0,
            header_height: 0.0,
        };
        let top = Self::row_top(popup.current);
        if top + Self::ROW > Self::VIEWPORT {
            popup.scroll_to(top);
        }
        popup
    }

    pub fn row_top(index: usize) -> f64 {
        f64::from(u32::try_from(index).unwrap_or(u32::MAX)) * Self::ROW
    }

    pub fn viewport(self) -> f64 {
        (Self::row_top(self.count) + self.header_height).min(Self::VIEWPORT)
    }

    pub fn max_scroll(self) -> f64 {
        (Self::row_top(self.count) + self.header_height - Self::VIEWPORT).max(0.0)
    }

    pub fn scroll_to(&mut self, offset: f64) {
        self.offset = offset.clamp(0.0, self.max_scroll());
    }

    pub fn wheel(&mut self, delta: i16) {
        self.scroll_to(self.offset - f64::from(delta) * 0.35);
    }

    pub fn hover(&mut self, row: Option<usize>) -> bool {
        let Some(index) = row.filter(|&i| i < self.count) else {
            return false;
        };
        let changed = !self.highlighted || self.current != index;
        self.highlighted = true;
        self.current = index;
        changed
    }

    fn focus(&mut self, index: usize) {
        self.focus_at(index, Self::row_top(index));
    }

    fn focus_row(&mut self, position: usize, rows: Option<&[ModelRow]>) {
        if let Some(row) = rows.and_then(|rows| rows.get(position)) {
            self.focus_at(row.index, row.top);
            if position == 0 {
                self.scroll_to(0.0);
            }
        } else {
            self.focus(position);
        }
    }

    fn focus_at(&mut self, index: usize, top: f64) {
        self.hover(Some(index));
        self.scroll_to(self.offset.clamp(top + Self::ROW - Self::VIEWPORT, top));
    }
}

pub(crate) struct ModelRow {
    pub index: usize,
    pub specialist: bool,
    top: f64,
}

#[derive(Clone, Copy)]
pub enum ChoiceKey {
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Accept,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    NotchColor(bool),
    Number(usize),
    UsageColor(usize),
    City,
    Hotkey(Shortcut),
    Youtube,
    AiKey,
    AiModel,
    ExcludedApps,
}

pub struct TuningField {
    pub key: &'static str,
    pub group: Option<&'static str>,
    pub read: fn(&NotchSettings) -> i32,
    write: fn(&mut NotchSettings) -> &mut i32,
}

macro_rules! tuning {
    ($name:literal, $field:ident, $group:expr) => {
        TuningField {
            key: concat!("translation.advanced.", $name),
            group: $group,
            read: |data| data.$field,
            write: |data| &mut data.$field,
        }
    };
}

pub const TUNING: &[TuningField] = &[
    tuning!(
        "ModelIdleMinutes",
        translation_model_idle_minutes,
        Some("memory")
    ),
    tuning!("CacheMinutes", translation_cache_minutes, None),
    tuning!("CacheEntries", translation_cache_entries, None),
    tuning!("GpuLayers", translation_gpu_layers, Some("performance")),
    tuning!("Threads", translation_threads, None),
    tuning!("BatchThreads", translation_batch_threads, None),
    tuning!("ContextSize", translation_context_size, Some("tokens")),
    tuning!("BatchSize", translation_batch_size, None),
    tuning!("OutputTokens", translation_output_tokens, None),
    tuning!(
        "TemperaturePercent",
        translation_temperature_percent,
        Some("sampling")
    ),
    tuning!("TopPPercent", translation_top_p_percent, None),
    tuning!("TopK", translation_top_k, None),
    tuning!(
        "TimeoutSeconds",
        translation_timeout_seconds,
        Some("request")
    ),
];

fn fast_translation(data: &mut NotchSettings, cores: usize) {
    let threads = i32::try_from((cores / 2).clamp(1, 4)).unwrap_or(1);
    data.translation_threads = threads;
    data.translation_batch_threads = threads;
    data.translation_model_idle_minutes = 0;
    data.translation_context_size = 2048;
    data.translation_batch_size = 256;
    data.translation_cache_entries = data.translation_cache_entries.max(128);
    data.translation_cache_minutes = data.translation_cache_minutes.max(30);
}

#[derive(Clone, Copy)]
pub enum Action {
    Tuning,
    FastTranslation,
    ResetTuning,
    Number(usize),
    ScrollThumb(f64),
    Close,
    Save(bool),
    RestartNow,
    RestartLater,
    PromptBackground,
    Discord(bool),
    Announcement(bool),
    Preset(i32),
    Canvas,
    UltimateGpu,
    Dropdown(Choice),
    Select(Choice, usize),
    Reset,
    Dismiss,
    Cpp26Details,
    Link(&'static str),
    Search,
    ClearSearch,
    Guide,
    TranslationPreview,
    Model(Operation),
    ImportCustom,
    RefreshUsage,
    BrowseCodex,
    AutoCodex,
    ConnectClaude,
    DisconnectClaude,
    ResetUsage,
    Choose(fn(&mut NotchSettings) -> &mut bool, bool),
    RevealYoutube,
    ModelSource,
    CheckUpdates,
    DownloadUpdate,
    Changelog,
    ClearHistory,
    Cleanup(crate::settings::Cleanup),
    Focus(Entry),
    Record(Shortcut),
    Transfer(super::settings::Transfer),
    Page(Section),
    Swatch(usize, usize),
    Input(bool),
    Slider(Slider),
    Toggle(fn(&mut NotchSettings) -> &mut bool),
    Tab(usize),
    Priority(List, usize),
    Move {
        list: List,
        source: usize,
        target: usize,
    },
    ResetTabs,
}

fn local_time(unix_ms: i64) -> String {
    local_system_time(unix_ms).map_or_else(
        || "—".into(),
        |local| format!("{:02}:{:02}", local.wHour, local.wMinute),
    )
}

pub(crate) fn local_system_time(
    unix_ms: i64,
) -> Option<windows_sys::Win32::Foundation::SYSTEMTIME> {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ticks = unix_ms
        .saturating_add(11_644_473_600_000)
        .saturating_mul(10_000);
    let bytes = ticks.to_le_bytes();
    let file = FILETIME {
        dwLowDateTime: u32::from_le_bytes(std::array::from_fn(|i| bytes[i])),
        dwHighDateTime: u32::from_le_bytes(std::array::from_fn(|i| bytes[i + 4])),
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: Both out parameters are live stack values. Null selects the current time zone.
    unsafe {
        if FileTimeToSystemTime(&raw const file, &raw mut utc) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &raw const utc, &raw mut local)
                != 0
        {
            return Some(local);
        }
    }
    super::media::report(format_args!("Local timestamp conversion failed"));
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PostSave {
    Stay,
    Restart,
}

impl PostSave {
    fn from_restart(restart: bool) -> Self {
        if restart { Self::Restart } else { Self::Stay }
    }
}

pub struct Pending {
    pub result: Saved,
    pub close: bool,
    pub dismiss: bool,
    pub canvas: bool,
    pub after: PostSave,
}

impl Pending {
    pub fn restarts(&self) -> bool {
        self.after == PostSave::Restart
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModelStage {
    #[default]
    Idle,
    Connecting,
    Runtime,
    Downloading,
    Verifying,
    Importing,
    Removing,
}

impl ModelStage {
    pub fn pulsing(self) -> bool {
        matches!(self, Self::Connecting | Self::Verifying)
    }
}

#[derive(Default)]
pub struct ModelPanel {
    pub custom: crate::translation_models::CustomList,
    pub prompt: usize,
    pub installed: bool,
    pub operation: Option<Operation>,
    pub status: Option<&'static str>,
    pub percent: u8,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub bytes_per_sec: f64,
    pub stage: ModelStage,
    pub guide: bool,
    pub tuning: bool,
}

pub const UPDATE_LINKS: [&str; 3] = [
    "https://github.com/w0otdev/V-Notch/issues/new",
    "https://github.com/w0otdev/V-Notch/issues/new?labels=enhancement&template=feature_request.md",
    "https://github.com/w0otdev/V-Notch/discussions",
];

impl Action {
    pub fn entry(self) -> Option<Entry> {
        match self {
            Self::Input(border) => Some(Entry::NotchColor(border)),
            Self::Number(index) => Some(Entry::Number(index)),
            Self::Focus(field) => Some(field),
            _ => None,
        }
    }

    pub fn update_icon(self) -> Option<usize> {
        match self {
            Self::Link(url) => UPDATE_LINKS.iter().position(|&link| url == link),
            Self::Cleanup(crate::settings::Cleanup::Cache) => Some(3),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
pub struct UpdateIcon {
    pub highlighted: bool,
    from: f64,
    to: f64,
    progress: f64,
}

impl Default for UpdateIcon {
    fn default() -> Self {
        Self {
            highlighted: false,
            from: 1.0,
            to: 1.0,
            progress: 1.0,
        }
    }
}

impl UpdateIcon {
    pub fn scale(&self) -> f64 {
        if self.progress >= 1.0 {
            return self.to;
        }
        let t = crate::motion::spline(self.progress, (0.23, 1.0), (0.32, 1.0));
        self.from + (self.to - self.from) * t
    }

    pub fn target(&mut self, (highlighted, pressed): (bool, bool), reduced: bool) -> bool {
        let to = if reduced || !highlighted {
            1.0
        } else if pressed {
            0.88
        } else {
            1.15
        };
        let changed = self.highlighted != highlighted || (self.to - to).abs() > f64::EPSILON;
        if changed || reduced && self.moving() {
            self.from = self.scale();
            self.highlighted = highlighted;
            self.to = to;
            self.progress = if reduced || (self.from - to).abs() < 0.001 {
                1.0
            } else {
                0.0
            };
        }
        changed
    }

    pub fn moving(&self) -> bool {
        self.progress < 1.0
    }

    pub fn advance(&mut self, seconds: f64) {
        let duration = if self.to < 1.0 { 0.080 } else { 0.180 };
        self.progress = (self.progress + seconds / duration).min(1.0);
    }
}

fn list_pitch(list: List) -> f64 {
    match list {
        List::Lyrics | List::Controls => 66.0,
        List::Subtitles => 48.0,
        List::Tabs => 44.0,
    }
}

fn list_lift(list: List) -> f64 {
    match list {
        List::Tabs | List::Lyrics => 1.025,
        List::Controls => 1.015,
        List::Subtitles => 1.03,
    }
}

fn list_threshold(list: List) -> f64 {
    if list == List::Subtitles { 4.0 } else { 3.0 }
}

fn cubic_out(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

#[derive(Clone)]
struct NeighborSlide {
    from: f64,
    to: f64,
    elapsed: f64,
    duration: f64,
    use_spring: bool,
}

impl NeighborSlide {
    fn settled() -> Self {
        Self {
            from: 0.0,
            to: 0.0,
            elapsed: 1.0,
            duration: 0.0,
            use_spring: false,
        }
    }

    fn value(&self, spring: Option<&crate::motion::SoftSpring>) -> f64 {
        if self.duration <= 0.0 || self.elapsed >= self.duration {
            return self.to;
        }
        let frac = (self.elapsed / self.duration).clamp(0.0, 1.0);
        let ease = if self.use_spring {
            spring.map_or_else(|| cubic_out(frac), |lut| lut.ease_out(frac))
        } else {
            cubic_out(frac)
        };
        self.from + (self.to - self.from) * ease
    }

    fn retarget(&mut self, to: f64, dur: f64, spring: Option<&crate::motion::SoftSpring>) {
        if (self.to - to).abs() < 0.01 {
            return;
        }
        self.from = self.value(spring);
        self.to = to;
        self.elapsed = 0.0;
        self.duration = dur;
        self.use_spring = spring.is_some();
    }

    fn start_from(&mut self, from: f64, dur: f64) {
        self.from = from;
        self.to = 0.0;
        self.elapsed = 0.0;
        self.duration = dur;
        self.use_spring = false;
    }

    fn advance(&mut self, dt: f64) -> bool {
        if self.duration > 0.0 && self.elapsed < self.duration {
            self.elapsed = (self.elapsed + dt).min(self.duration);
            return true;
        }
        false
    }
}

pub struct PriorityDrag {
    pub list: List,
    active: bool,
    pub initial: usize,
    pub target: usize,
    count: usize,
    start_y: f64,
    delta_y: f64,
    pitch: f64,
    lift_elapsed: f64,
    neighbors: Vec<NeighborSlide>,
    original_subtitles: Option<String>,
    spring: Option<crate::motion::SoftSpring>,
}

impl PriorityDrag {
    fn new(
        list: List,
        index: usize,
        (count, start_y): (usize, f64),
        subtitles: Option<String>,
    ) -> Self {
        let spring = (list == List::Controls)
            .then(|| crate::motion::SoftSpring::with_damping(1.0).ok())
            .flatten();
        Self {
            list,
            active: false,
            initial: index,
            target: index,
            count,
            start_y,
            delta_y: 0.0,
            pitch: list_pitch(list),
            lift_elapsed: 0.0,
            neighbors: vec![NeighborSlide::settled(); count],
            original_subtitles: subtitles,
            spring,
        }
    }

    fn lift_scale(&self) -> f64 {
        if !self.active {
            return 1.0;
        }
        let t = cubic_out((self.lift_elapsed / 0.150).clamp(0.0, 1.0));
        1.0 + (list_lift(self.list) - 1.0) * t
    }

    fn pose(&self, index: usize) -> (f64, f64) {
        if !self.active {
            return (0.0, 1.0);
        }
        if index == self.initial {
            return (self.delta_y, self.lift_scale());
        }
        let offset = self
            .neighbors
            .get(index)
            .map_or(0.0, |slide| slide.value(self.spring.as_ref()));
        (offset, 1.0)
    }

    fn advance(&mut self, dt: f64) -> bool {
        if !self.active {
            return false;
        }
        let mut moved = false;
        if self.lift_elapsed < 0.150 {
            self.lift_elapsed = (self.lift_elapsed + dt).min(0.150);
            moved = true;
        }
        for slide in &mut self.neighbors {
            moved |= slide.advance(dt);
        }
        moved
    }

    fn retarget_neighbors(&mut self) {
        let dur = if self.list == List::Controls {
            0.220
        } else {
            0.200
        };
        let initial = i32::try_from(self.initial).unwrap_or(0);
        let target = i32::try_from(self.target).unwrap_or(0);
        for (i, slide) in self.neighbors.iter_mut().enumerate() {
            let idx = i32::try_from(i).unwrap_or(0);
            let offset = calculate_neighbor_offset(idx, initial, target, self.pitch).unwrap_or(0.0);
            slide.retarget(offset, dur, self.spring.as_ref());
        }
    }
}

pub struct RowMotion {
    list: List,
    target: usize,
    offsets: Vec<f64>,
    duration: f64,
    elapsed: f64,
    lift_from: f64,
    scale_duration: f64,
    spring: Option<crate::motion::SoftSpring>,
}

impl RowMotion {
    fn offset(&self, index: usize) -> f64 {
        let frac = (self.elapsed / self.duration).clamp(0.0, 1.0);
        let ease = self
            .spring
            .as_ref()
            .map_or_else(|| 1.0 - (1.0 - frac).powi(3), |lut| lut.ease_out(frac));
        self.offsets.get(index).copied().unwrap_or_default() * (1.0 - ease)
    }

    fn scale(&self, index: usize) -> f64 {
        if index != self.target || self.scale_duration <= 0.0 {
            return 1.0;
        }
        let remaining = (1.0 - self.elapsed / self.scale_duration).max(0.0).powi(3);
        1.0 + (self.lift_from - 1.0) * remaining
    }

    fn reorder(
        previous: Option<&Self>,
        list: List,
        count: usize,
        (source, target): (usize, usize),
    ) -> Self {
        let (pitch, duration) = match list {
            List::Lyrics | List::Controls => (66.0, 0.220),
            List::Subtitles => (48.0, 0.250),
            List::Tabs => (44.0, 0.200),
        };
        let previous = previous.filter(|motion| motion.list == list);
        let mut offsets = Vec::with_capacity(count);
        let mut origin = 0.0;
        for index in 0..count {
            offsets.push(origin + previous.map_or(0.0, |motion| motion.offset(index)));
            origin += pitch;
        }
        let moved = offsets.remove(source);
        offsets.insert(target, moved);
        origin = 0.0;
        for offset in &mut offsets {
            *offset -= origin;
            origin += pitch;
        }
        let lift_from = if list == List::Subtitles { 1.03 } else { 1.0 };
        Self {
            list,
            target,
            offsets,
            duration,
            elapsed: 0.0,
            lift_from,
            scale_duration: if list == List::Subtitles { 0.200 } else { 0.0 },
            spring: None,
        }
    }

    fn settle(
        list: List,
        target: usize,
        offsets: Vec<f64>,
        (lift_from, spring): (f64, Option<crate::motion::SoftSpring>),
    ) -> Self {
        let duration = match list {
            List::Controls | List::Lyrics => 0.220,
            List::Tabs | List::Subtitles => 0.200,
        };
        Self {
            list,
            target,
            offsets,
            duration,
            elapsed: 0.0,
            lift_from,
            scale_duration: 0.180,
            spring,
        }
    }
}

#[derive(Clone, Copy)]
pub enum QueryMove {
    Left,
    Right,
    Home,
    End,
}

#[derive(Clone, Copy, Default)]
struct TextCursor {
    caret: Option<usize>,
    anchor: Option<usize>,
}

impl TextCursor {
    fn caret(&self, text: &str) -> usize {
        self.caret
            .filter(|&at| text.is_char_boundary(at))
            .unwrap_or(text.len())
    }

    fn range(&self, text: &str) -> std::ops::Range<usize> {
        let caret = self.caret(text);
        let anchor = self
            .anchor
            .filter(|&at| text.is_char_boundary(at))
            .unwrap_or(caret);
        anchor.min(caret)..anchor.max(caret)
    }

    fn select_all() -> Self {
        Self {
            anchor: Some(0),
            caret: None,
        }
    }

    fn select_word(text: &str, position: usize) -> Self {
        if text.is_empty() {
            return Self::default();
        }
        let range = crate::text::word_range(text, position);
        Self {
            anchor: Some(range.start),
            caret: Some(range.end),
        }
    }

    fn placed(self, text: &str, position: usize, extend: bool) -> Self {
        Self {
            caret: Some(text.floor_char_boundary(position)),
            anchor: extend.then(|| self.anchor.unwrap_or_else(|| self.caret(text))),
        }
    }

    fn moved(self, text: &str, direction: QueryMove, (word, extend): (bool, bool)) -> Self {
        let caret = self.caret(text);
        let selection = self.range(text);
        let collapse = !extend && !word && !selection.is_empty();
        let position = match direction {
            QueryMove::Home => 0,
            QueryMove::End => text.len(),
            QueryMove::Left if collapse => selection.start,
            QueryMove::Right if collapse => selection.end,
            QueryMove::Left if word => {
                let prefix = text[..caret].trim_end();
                let letters = prefix.ends_with(char::is_alphanumeric);
                prefix
                    .trim_end_matches(|ch: char| {
                        !ch.is_whitespace() && ch.is_alphanumeric() == letters
                    })
                    .len()
            }
            QueryMove::Right if word => {
                let suffix = &text[caret..];
                let letters = suffix.starts_with(char::is_alphanumeric);
                text.len()
                    - suffix
                        .trim_start_matches(|ch: char| {
                            !ch.is_whitespace() && ch.is_alphanumeric() == letters
                        })
                        .trim_start()
                        .len()
            }
            QueryMove::Left => text.floor_char_boundary(caret.saturating_sub(1)),
            QueryMove::Right => text.ceil_char_boundary(caret + 1),
        };
        self.placed(text, position, extend)
    }

    fn insert(
        &mut self,
        text: &mut String,
        input: &str,
        (range, field): (std::ops::Range<usize>, Option<Entry>),
    ) {
        let secret = matches!(field, Some(Entry::AiKey | Entry::Youtube));
        let limit: usize = match field {
            Some(Entry::Number(_)) => 16,
            Some(Entry::UsageColor(_) | Entry::NotchColor(_)) => 32,
            _ => 4096,
        };
        let remaining =
            limit.saturating_sub(text.chars().count() - text[range.clone()].chars().count());
        let mut insert = zeroize::Zeroizing::new(String::new());
        for ch in input
            .chars()
            .filter(|ch| !(ch.is_control() || secret && ch.is_whitespace()))
            .take(remaining)
        {
            if field.is_some() && text.len() - range.len() + insert.len() + ch.len_utf8() > 4096 {
                break;
            }
            insert.push(ch);
        }
        if insert.is_empty() {
            return;
        }
        self.caret = Some(range.start + insert.len());
        text.replace_range(range, &insert);
        self.anchor = None;
    }

    fn edit(&mut self, text: &mut String, input: &str, field: Option<Entry>) {
        if input == "\u{1}" {
            self.anchor = Some(0);
            self.caret = None;
            return;
        }
        let mut range = self.range(text);
        if input == "\u{8}" {
            if range.is_empty() {
                range.start = text.floor_char_boundary(range.start.saturating_sub(1));
            }
            text.replace_range(range.clone(), "");
            self.caret = Some(range.start);
        } else {
            return self.insert(text, input, (range, field));
        }
        self.anchor = None;
    }
}

#[derive(Default)]
pub struct HotkeyNotices {
    pub errors: crate::tray_hotkey::Errors,
    pub invisible_registered: bool,
    pub spotlight_conflict: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UndoTarget {
    Search,
    Entry(Entry),
}

#[derive(Default)]
struct TextUndo {
    target: Option<UndoTarget>,
    undo: Vec<(String, TextCursor)>,
    redo: Vec<(String, TextCursor)>,
}

impl TextUndo {
    fn clear(&mut self) {
        self.target = None;
        self.undo.clear();
        self.redo.clear();
    }

    fn record(&mut self, target: UndoTarget, text: &str, cursor: TextCursor) {
        if self.target != Some(target) {
            self.target = Some(target);
            self.undo.clear();
            self.redo.clear();
        }
        if self.undo.last().is_some_and(|(last, _)| last == text) {
            return;
        }
        if self.undo.len() >= 64 {
            self.undo.remove(0);
        }
        self.undo.push((text.to_owned(), cursor));
        self.redo.clear();
    }

    fn can_undo(&self, target: UndoTarget) -> bool {
        self.target == Some(target) && !self.undo.is_empty()
    }

    fn can_redo(&self, target: UndoTarget) -> bool {
        self.target == Some(target) && !self.redo.is_empty()
    }

    fn undo(
        &mut self,
        target: UndoTarget,
        text: &str,
        cursor: TextCursor,
    ) -> Option<(String, TextCursor)> {
        if self.target != Some(target) {
            return None;
        }
        let prev = self.undo.pop()?;
        self.redo.push((text.to_owned(), cursor));
        Some(prev)
    }

    fn redo(
        &mut self,
        target: UndoTarget,
        text: &str,
        cursor: TextCursor,
    ) -> Option<(String, TextCursor)> {
        if self.target != Some(target) {
            return None;
        }
        let next = self.redo.pop()?;
        self.undo.push((text.to_owned(), cursor));
        Some(next)
    }
}

#[derive(Default)]
pub struct Notices {
    pub restart_visible: bool,
    pub discord_visible: bool,
    pub unseen_settings: std::collections::HashSet<&'static str>,
    pub hotkeys: HotkeyNotices,
    pub announcements: Vec<PinnedAnnouncement>,
    pub announcement_index: usize,
    pub cache_removed: Option<u32>,
    pub history_cleared: Option<std::time::Instant>,
    pub log_cleared: Option<std::time::Instant>,
    pub backup_time: Option<String>,
    pub profile_status: Option<&'static str>,
    pub transfer_status: Option<&'static str>,
}

#[derive(Default)]
pub struct Accounts {
    pub usage: [Option<AiAccountUsage>; 2],
    pub usage_bridge: vnotch_core::ai_usage::ClaudeBridgeSetupStatus,
    pub has_codex: bool,
    pub usage_busy: bool,
    pub usage_feedback: Option<&'static str>,
    usage_drafts: [Option<String>; 2],
    pub usage_invalid: [bool; 2],
}

#[derive(Default)]
pub struct EditorInput {
    pub keyboard_focus: Option<Rect>,
    entry_cursor: TextCursor,
    pub number: Option<(usize, String)>,
    pub dropdown: Option<Dropdown>,
    pub scroll_drag: Option<(f64, f64, f64)>,
    scroll_motion: Option<SmoothScrollInput>,
    pub query: String,
    pub pending_query: Option<String>,
    pub search: bool,
    query_cursor: TextCursor,
    pub entry: Option<Entry>,
    pub recording: Option<Shortcut>,
    recording_error: Option<&'static str>,
    notch_drafts: [Option<String>; 2],
    pub notch_invalid: [bool; 2],
    pub pending: Option<Pending>,
    pub drag: Option<(Rect, Slider)>,
    text_undo: TextUndo,
}

impl ModelPanel {
    fn model_rows(&self) -> Vec<ModelRow> {
        use crate::translation_models::LITE;
        use vnotch_core::translation::policy::PromptKind;
        let builtin = catalog().map(|profile| {
            let specialist = profile.id == LITE.id || profile.prompt_kind != PromptKind::General;
            (specialist, profile.minimum_ram_gib)
        });
        let custom = self.custom.values().map(|item| (item.prompt_kind != 0, 8));
        let mut models: Vec<_> = builtin.chain(custom).enumerate().collect();
        models.sort_by_key(|&(_, (specialist, ram))| (!specialist, ram));
        let mut group = None;
        let mut y = 0.0;
        models
            .into_iter()
            .map(|(index, (specialist, _))| {
                if group != Some(specialist) {
                    group = Some(specialist);
                    y += Dropdown::HEADER;
                }
                let top = y;
                y += Dropdown::ROW;
                ModelRow {
                    index,
                    specialist,
                    top,
                }
            })
            .collect()
    }
}

impl Accounts {
    fn clear_color_drafts(&mut self) {
        self.usage_drafts = [None, None];
        self.usage_invalid = [false; 2];
    }

    fn update_usage(&mut self, snapshot: Option<&AiUsageCombinedSnapshot>) -> bool {
        let incoming = snapshot.map_or([None, None], |s| [s.codex.as_ref(), s.claude.as_ref()]);
        let bridge_changed =
            snapshot.is_some_and(|s| s.claude.is_some() && self.usage_bridge != s.claude_bridge);
        if self.usage.each_ref().map(Option::as_ref) == incoming && !bridge_changed {
            return false;
        }
        self.usage = incoming.map(Option::<&AiAccountUsage>::cloned);
        if let Some(s) = snapshot
            && s.claude.is_some()
        {
            self.usage_bridge = s.claude_bridge;
        }
        true
    }
}

impl EditorInput {
    fn choose_swatch(&mut self, data: &mut NotchSettings, row: usize, index: usize) {
        if row == 0 {
            SWATCHES[index].0.clone_into(&mut data.accent_color);
            return;
        }
        let slot = usize::from(row == 2);
        self.notch_drafts[slot] = None;
        self.notch_invalid[slot] = false;
        let [r, g, b] = if index == 0 && row == 1 {
            [0; 3]
        } else {
            SWATCHES[index].1
        };
        let hex = format!("#{r:02X}{g:02X}{b:02X}");
        if row == 1 {
            data.notch_fill_color = hex;
        } else {
            data.notch_border_color = hex;
        }
    }

    fn clear_query(&mut self) {
        self.pending_query = None;
        self.query.clear();
    }

    fn shift_scroll_target(&mut self, offset: &mut f64, delta: f64, maximum: f64) {
        *offset = (*offset + delta).clamp(0.0, maximum);
        if let Some(motion) = &mut self.scroll_motion {
            motion.current_offset = *offset;
            motion.target_offset = (motion.target_offset + delta).clamp(0.0, maximum);
            motion.max_scroll = maximum;
        }
    }

    fn wheel(&mut self, offset: f64, wheel: i16, maximum: f64) {
        if wheel == 0 || maximum <= 0.0 || self.scroll_drag.is_some() {
            return;
        }
        let motion = self.scroll_motion.get_or_insert(SmoothScrollInput {
            current_offset: offset,
            target_offset: offset,
            velocity: 0.0,
            max_scroll: maximum,
            friction: 0.82,
            min_velocity: 0.3,
            dt_seconds: 0.0,
        });
        let delta = -f64::from(wheel) * 1.2;
        motion.velocity += delta * 0.3;
        motion.target_offset = (motion.target_offset + delta).clamp(0.0, maximum);
    }

    fn advance_scroll(&mut self, offset: &mut f64, elapsed: f64, maximum: f64) -> bool {
        let Some(motion) = &mut self.scroll_motion else {
            return false;
        };
        motion.current_offset = *offset;
        motion.target_offset = motion.target_offset.min(maximum);
        motion.max_scroll = maximum;
        motion.dt_seconds = elapsed;
        let step = smooth_scroll_step(*motion);
        let moved = (step.next_offset - *offset).abs() > f64::EPSILON;
        *offset = step.next_offset;
        motion.velocity = step.next_velocity;
        if step.settled {
            self.scroll_motion = None;
        }
        moved
    }

    fn start_scroll(&mut self, offset: f64, y: f64, ratio: f64) {
        self.scroll_motion = None;
        self.scroll_drag = Some((y, offset, ratio));
    }

    fn drag_scroll(&mut self, offset: &mut f64, y: f64, maximum: f64) {
        if let Some((start, scroll, ratio)) = self.scroll_drag {
            *offset = (scroll + (y - start) * ratio).clamp(0.0, maximum);
        }
    }

    fn query_caret(&self) -> usize {
        self.query_cursor.caret(self.search_input())
    }

    fn query_range(&self) -> std::ops::Range<usize> {
        self.query_cursor.range(self.search_input())
    }

    fn selected_query(&self) -> &str {
        &self.search_input()[self.query_range()]
    }

    fn reset_query_cursor(&mut self) {
        self.query_cursor = TextCursor::default();
    }

    fn place_query(&mut self, position: usize, extend: bool) {
        self.query_cursor = self
            .query_cursor
            .placed(self.search_input(), position, extend);
    }

    fn move_query(&mut self, direction: QueryMove, (word, extend): (bool, bool)) {
        self.query_cursor = self
            .query_cursor
            .moved(self.search_input(), direction, (word, extend));
    }

    fn delete_query(&mut self, word: bool) -> bool {
        if self.selected_query().is_empty() {
            self.move_query(QueryMove::Right, (word, true));
        }
        if self.selected_query().is_empty() {
            return false;
        }
        self.type_search("\u{8}");
        true
    }

    fn search_input(&self) -> &str {
        self.pending_query.as_deref().unwrap_or(&self.query)
    }

    fn type_search(&mut self, text: &str) {
        let before = self.search_input().to_owned();
        let cursor = self.query_cursor;
        if text != "\u{1}" {
            self.text_undo.record(UndoTarget::Search, &before, cursor);
        }
        let pending = self.pending_query.get_or_insert_with(|| self.query.clone());
        self.query_cursor.edit(pending, text, None);
    }

    fn select_query_word(&mut self, position: usize) {
        self.query_cursor = TextCursor::select_word(self.search_input(), position);
    }

    fn select_query_all(&mut self) {
        self.query_cursor = TextCursor::select_all();
    }
}

pub struct Editor {
    pub rows: Option<RowMotion>,
    pub priority_drag: Option<PriorityDrag>,
    pub update_icons: [UpdateIcon; 4],
    pub input: EditorInput,
    pub youtube_visible: bool,
    pub eye_elapsed: f64,
    session: SettingsEditSession,
    pub startup: RestartCheckEndpoint<'static>,
    pub notices: Notices,
    pub data: NotchSettings,
    pub accounts: Accounts,
    pub section: Section,
    pub provider: usize,
    pub model: ModelPanel,
    pub update_status: crate::update::Status,
    pub update_version: String,
    pub hardware: Option<(f64, f64, usize)>,
    pub devices: crate::devices::Devices,
    pub recommended: i32,
    pub active_preset: i32,
    pub scroll: f64,
}

impl Editor {
    pub fn saving(&self) -> bool {
        self.input.pending.is_some()
    }

    pub fn poll_save(
        &mut self,
    ) -> Option<(
        Pending,
        std::result::Result<crate::settings::Outcome, crossbeam_channel::TryRecvError>,
    )> {
        let pending = self.input.pending.take()?;
        let result = pending.result.try_recv();
        if matches!(result, Err(crossbeam_channel::TryRecvError::Empty)) {
            self.input.pending = Some(pending);
            return None;
        }
        Some((pending, result))
    }

    pub fn new(data: &NotchSettings, section: Section) -> Self {
        let mut draft = data.clone_clean();
        if draft.notch_style.eq_ignore_ascii_case("liquidglass") {
            settings_glass::load_controls(&mut draft);
        }
        Self {
            session: SettingsEditSession::new(data),
            update_icons: [UpdateIcon::default(); 4],
            input: EditorInput::default(),
            youtube_visible: false,
            eye_elapsed: 0.300,
            startup: restart_endpoint(data),
            notices: Notices::default(),
            data: draft,
            accounts: Accounts::default(),
            section,
            provider: 0,
            rows: None,
            priority_drag: None,
            model: ModelPanel::default(),
            update_status: crate::update::Status::Idle,
            update_version: String::new(),
            hardware: None,
            devices: crate::devices::Devices::default(),
            recommended: vnotch_core::perf::PERF_SELECTION_CUSTOM,
            active_preset: vnotch_core::perf::match_preset(
                vnotch_core::settings::to_perf_preset_state(data),
            ),
            scroll: 0.0,
        }
    }

    pub fn set_announcements(&mut self, mut items: Vec<PinnedAnnouncement>) {
        if self.data.enable_local_only_mode {
            items.clear();
        }
        items.retain(|item| {
            !item.id.trim().is_empty()
                && !item.title.trim().is_empty()
                && is_official_discussion_url(&item.url)
        });
        self.notices.announcements = items;
        self.notices.announcement_index = 0;
    }

    pub fn current_announcement(&self) -> Option<&PinnedAnnouncement> {
        if self.data.enable_local_only_mode {
            return None;
        }
        self.notices
            .announcements
            .get(self.notices.announcement_index)
    }

    pub fn update_busy(&self) -> bool {
        self.update_status.busy()
    }

    pub fn row_pose(&self, list: List, index: usize) -> (f64, f64) {
        if let Some(drag) = self
            .priority_drag
            .as_ref()
            .filter(|d| d.list == list && d.active)
        {
            return drag.pose(index);
        }
        let Some(motion) = self.rows.as_ref().filter(|m| m.list == list) else {
            return (0.0, 1.0);
        };
        (motion.offset(index), motion.scale(index))
    }

    pub fn row_top_index(&self, list: List) -> Option<usize> {
        if let Some(drag) = self
            .priority_drag
            .as_ref()
            .filter(|d| d.list == list && d.active)
        {
            return Some(drag.initial);
        }
        self.rows
            .as_ref()
            .filter(|m| m.list == list)
            .map(|m| m.target)
    }

    pub fn dragging_priority(&self, list: Option<List>) -> bool {
        self.priority_drag
            .as_ref()
            .is_some_and(|d| d.active && list.is_none_or(|kind| d.list == kind))
    }

    pub fn priority_drop_slot(&self, list: List) -> Option<usize> {
        self.priority_drag
            .as_ref()
            .filter(|d| d.active && d.list == list)
            .map(|d| d.target)
    }

    pub fn begin_priority_drag(&mut self, list: List, index: usize, y: f64) {
        let count = order(&self.data, list).len();
        if index >= count {
            return;
        }
        let subs = (list == List::Subtitles).then(|| self.data.subtitle_priority.clone());
        self.priority_drag = Some(PriorityDrag::new(list, index, (count, y), subs));
    }

    fn step_subtitle_drag(&mut self, y: f64) -> (bool, bool) {
        let Some(drag) = self.priority_drag.as_mut() else {
            return (false, false);
        };
        let pitch = drag.pitch;
        let max_up = -f64::from(u32::try_from(drag.initial).unwrap_or(0)) * pitch;
        let max_dn =
            f64::from(u32::try_from(drag.count.saturating_sub(1 + drag.initial)).unwrap_or(0))
                * pitch;
        drag.delta_y = (y - drag.start_y).clamp(max_up, max_dn);
        let swap = if drag.delta_y < -pitch * 0.5 && drag.initial > 0 {
            Some((drag.initial - 1, -pitch))
        } else if drag.delta_y > pitch * 0.5 && drag.initial + 1 < drag.count {
            Some((drag.initial + 1, pitch))
        } else {
            None
        };
        let Some((neighbor, shift)) = swap else {
            return (true, false);
        };
        let mut keys = order(&self.data, List::Subtitles);
        keys.swap(drag.initial, neighbor);
        self.data.subtitle_priority = keys.join(",");
        drag.neighbors[drag.initial].start_from(shift, 0.250);
        drag.initial = neighbor;
        drag.target = neighbor;
        drag.start_y += shift;
        drag.delta_y = (y - drag.start_y).clamp(-pitch, pitch);
        (true, self.session.preview(&self.data))
    }

    fn clamp_drag_y(drag: &PriorityDrag, y: f64) -> (f64, f64) {
        let initial_f = f64::from(u32::try_from(drag.initial).unwrap_or(0));
        let last_f = f64::from(u32::try_from(drag.count.saturating_sub(1)).unwrap_or(0));
        let delta =
            (y - drag.start_y).clamp(-initial_f * drag.pitch, (last_f - initial_f) * drag.pitch);
        (delta, initial_f * drag.pitch + delta)
    }

    pub fn update_priority_drag(&mut self, y: f64) -> (bool, bool) {
        let Some(drag) = self.priority_drag.as_mut() else {
            return (false, false);
        };
        if !drag.active {
            if (y - drag.start_y).abs() < list_threshold(drag.list) {
                return (false, false);
            }
            drag.active = true;
            drag.lift_elapsed = 0.0;
        }
        if drag.list == List::Subtitles {
            return self.step_subtitle_drag(y);
        }
        let (delta, visual) = Self::clamp_drag_y(drag, y);
        drag.delta_y = delta;
        let count_i32 = i32::try_from(drag.count).unwrap_or(1);
        let cur_i32 = i32::try_from(drag.target).unwrap_or(0);
        let next = if drag.list == List::Controls {
            round_to_i32_ties_even((visual / drag.pitch).round()).clamp(0, count_i32 - 1)
        } else {
            calculate_target_slot_hysteresis(cur_i32, visual, drag.pitch, count_i32)
                .unwrap_or(cur_i32)
        };
        let next_idx = usize::try_from(next).unwrap_or(drag.target);
        if next_idx != drag.target {
            drag.target = next_idx;
            drag.retarget_neighbors();
        }
        (true, false)
    }

    fn reorder_list(
        &mut self,
        list: List,
        (source, target): (usize, usize),
        animate: bool,
    ) -> bool {
        let mut keys = order(&self.data, list);
        if source >= keys.len() || target >= keys.len() || source == target {
            return false;
        }
        let item = keys.remove(source);
        keys.insert(target, item);
        if animate {
            self.rows = Some(RowMotion::reorder(
                self.rows.as_ref(),
                list,
                keys.len(),
                (source, target),
            ));
        }
        let value = keys.join(",");
        match list {
            List::Tabs => self.data.nav_tab_order = value,
            List::Controls => self.data.control_center_order = value,
            List::Lyrics => {
                self.data.lyrics_provider_priority = value;
                self.provider = target;
            }
            List::Subtitles => self.data.subtitle_priority = value,
        }
        true
    }

    fn settle_offsets(drag: &PriorityDrag, reorder: bool) -> Vec<f64> {
        let mut origins: Vec<f64> = (0..drag.count)
            .map(|i| f64::from(u32::try_from(i).unwrap_or(0)) * drag.pitch + drag.pose(i).0)
            .collect();
        if reorder && drag.initial != drag.target {
            let moved = origins.remove(drag.initial);
            origins.insert(drag.target, moved);
        }
        for (i, pos) in origins.iter_mut().enumerate() {
            *pos -= f64::from(u32::try_from(i).unwrap_or(0)) * drag.pitch;
        }
        origins
    }

    pub fn finish_priority_drag(&mut self, cancel: bool) -> bool {
        let Some(drag) = self.priority_drag.take() else {
            return false;
        };
        if !drag.active {
            return false;
        }
        let lift = drag.lift_scale();
        let reorder = !cancel && drag.list != List::Subtitles;
        let offsets = Self::settle_offsets(&drag, reorder);
        let (target, preview) = if cancel {
            let changed = drag.original_subtitles.is_some_and(|orig| {
                self.data.subtitle_priority = orig;
                self.session.preview(&self.data)
            });
            (drag.initial, changed)
        } else if drag.list == List::Subtitles {
            (drag.initial, false)
        } else {
            let changed = self.reorder_list(drag.list, (drag.initial, drag.target), false)
                && self.session.preview(&self.data);
            (drag.target, changed)
        };
        self.rows = Some(RowMotion::settle(
            drag.list,
            target,
            offsets,
            (lift, drag.spring),
        ));
        preview
    }

    pub fn advance_rows(&mut self, seconds: f64) {
        if let Some(drag) = &mut self.priority_drag {
            drag.advance(seconds);
        }
        if let Some(motion) = &mut self.rows {
            motion.elapsed += seconds;
            if motion.elapsed >= motion.duration {
                self.rows = None;
            }
        }
    }

    pub fn rows_moving(&self) -> bool {
        self.rows.is_some()
            || self.priority_drag.as_ref().is_some_and(|d| {
                d.active
                    && (d.lift_elapsed < 0.150
                        || d.neighbors
                            .iter()
                            .any(|n| n.duration > 0.0 && n.elapsed < n.duration))
            })
    }

    pub fn shift_scroll_target(&mut self, delta: f64, maximum: f64) {
        self.input
            .shift_scroll_target(&mut self.scroll, delta, maximum);
    }

    pub fn stop_scroll(&mut self) {
        self.input.scroll_motion = None;
        self.input.scroll_drag = None;
    }

    pub fn reset_scroll(&mut self) {
        self.stop_scroll();
        self.scroll = 0.0;
    }

    pub fn scrolling(&self) -> bool {
        self.input.scroll_motion.is_some()
    }

    pub fn wheel(&mut self, wheel: i16, maximum: f64) {
        self.input.wheel(self.scroll, wheel, maximum);
    }

    pub fn advance_scroll(&mut self, elapsed: f64, maximum: f64) -> bool {
        self.input
            .advance_scroll(&mut self.scroll, elapsed, maximum)
    }

    pub fn start_scroll(&mut self, y: f64, ratio: f64) {
        self.input.start_scroll(self.scroll, y, ratio);
    }

    pub fn drag_scroll(&mut self, y: f64, maximum: f64) {
        self.input.drag_scroll(&mut self.scroll, y, maximum);
    }

    pub fn update_batteries(&mut self, devices: Vec<vnotch_core::power::BluetoothBatteryDevice>) {
        let selected = &self.data.battery_device_id;
        if let Some(popup) = &mut self.input.dropdown
            && popup.kind == Choice::Battery
        {
            let highlight = self
                .devices
                .battery_ids(selected)
                .nth(popup.current)
                .map(str::to_owned);
            self.devices.batteries = devices;
            let mut ids = self.devices.battery_ids(selected);
            popup.current = ids
                .position(|id| id.eq_ignore_ascii_case(highlight.as_deref().unwrap_or(selected)))
                .or_else(|| {
                    self.devices
                        .battery_ids(selected)
                        .position(|id| id.eq_ignore_ascii_case(selected))
                })
                .unwrap_or_default();
            popup.count = self.devices.battery_ids(selected).count();
            popup.selected = self
                .devices
                .battery_ids(selected)
                .position(|id| id.eq_ignore_ascii_case(selected));
            popup.focus(popup.current);
        } else {
            self.devices.batteries = devices;
        }
    }

    pub(crate) fn model_rows(&self) -> Vec<ModelRow> {
        self.model.model_rows()
    }

    fn open_dropdown(&mut self, kind: Choice) {
        self.stop_scroll();
        let (items, selected) = kind.options(self, &LocaleService::new(&[]));
        if items.is_empty() {
            self.input.dropdown = None;
            return;
        }
        let mut popup = Dropdown::new(kind, items.len(), selected);
        if kind == Choice::Model {
            let rows = self.model_rows();
            if let Some(last) = rows.last() {
                popup.header_height = last.top + Dropdown::ROW - Dropdown::row_top(items.len());
            }
            popup.offset = 0.0;
            if let Some(row) = rows.iter().find(|row| Some(row.index) == selected)
                && row.top + Dropdown::ROW > Dropdown::VIEWPORT
            {
                popup.scroll_to(row.top);
            }
        }
        self.input.dropdown = Some(popup);
    }

    pub fn find_choice(&mut self, locale: &LocaleService, prefix: &str, cycle: bool) -> bool {
        use vnotch_core::settings::search::normalize;
        let Some(mut popup) = self.input.dropdown else {
            return false;
        };
        let prefix = normalize(prefix, None);
        if prefix.is_empty() {
            return false;
        }
        let (items, _) = popup.kind.options(self, locale);
        let rows = (popup.kind == Choice::Model).then(|| self.model_rows());
        let index = |slot: usize| {
            rows.as_ref()
                .and_then(|rows| rows.get(slot))
                .map_or(slot, |row| row.index)
        };
        let current = (0..items.len())
            .position(|slot| index(slot) == popup.current)
            .unwrap_or(0);
        let first = current + usize::from(cycle && popup.highlighted);
        let Some(slot) = (0..items.len())
            .map(|step| (first + step) % items.len())
            .find(|&slot| {
                items
                    .get(index(slot))
                    .is_some_and(|label| normalize(label, None).starts_with(&prefix))
            })
        else {
            return false;
        };
        popup.count = items.len();
        popup.focus_row(slot, rows.as_deref());
        self.input.dropdown = Some(popup);
        true
    }

    pub fn navigate_choice(&mut self, locale: &LocaleService, key: ChoiceKey) -> bool {
        let Some(mut popup) = self.input.dropdown else {
            return false;
        };
        let (items, _) = popup.kind.options(self, locale);
        let Some(last) = items.len().checked_sub(1) else {
            self.input.dropdown = None;
            return false;
        };
        let current = popup.current.min(last);
        let rows = (popup.kind == Choice::Model).then(|| self.model_rows());
        let index = rows
            .as_ref()
            .and_then(|rows| rows.iter().position(|row| row.index == current))
            .unwrap_or(current);
        popup.count = items.len();
        let target = match key {
            ChoiceKey::Home => 0,
            ChoiceKey::End => last,
            ChoiceKey::Up => index.saturating_sub(1),
            ChoiceKey::Down if !popup.highlighted => 0,
            ChoiceKey::Down => (index + 1).min(last),
            ChoiceKey::PageUp => index.saturating_sub(Dropdown::PAGE),
            ChoiceKey::PageDown => (index + Dropdown::PAGE).min(last),
            ChoiceKey::Accept => return self.edit(Action::Select(popup.kind, current), 0.0),
        };
        popup.focus_row(target, rows.as_deref());
        self.input.dropdown = Some(popup);
        false
    }

    pub fn update_usage(&mut self, snapshot: Option<&AiUsageCombinedSnapshot>) -> bool {
        self.accounts.update_usage(snapshot)
    }

    fn format_usage_account_status(
        &self,
        account: &AiAccountUsage,
        locale: &LocaleService,
    ) -> String {
        let time = account.updated_at_unix_sec.map(|sec| {
            locale
                .get("aiUsage.updated")
                .replace("{0}", &local_time(sec.saturating_mul(1000)))
        });
        let status = [
            account
                .account_label
                .as_deref()
                .filter(|_| self.data.ai_usage_show_account),
            account.plan.as_deref(),
            time.as_deref(),
        ]
        .into_iter()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
        if status.is_empty() {
            locale.get("aiUsage.statusConnected")
        } else {
            status
        }
    }

    pub fn usage_status(&self, index: u32, locale: &LocaleService) -> String {
        let account = self.accounts.usage[index as usize].as_ref();
        let state = crate::usage_view::provider_state(&self.data, index, account);
        if index == 0 {
            return match state {
                AiUsageState::Ready => account.map_or_else(
                    || locale.get("aiUsage.statusConnected"),
                    |a| self.format_usage_account_status(a, locale),
                ),
                AiUsageState::NotInstalled => locale.get(if self.accounts.has_codex {
                    "aiUsage.statusDetected"
                } else {
                    "aiUsage.statusMissing"
                }),
                _ => locale.get(&format!("aiUsage.state.{state:?}")),
            };
        }
        let bridge = self.accounts.usage_bridge;
        if state == AiUsageState::Ready && !bridge.needs_repair {
            return account.map_or_else(
                || locale.get("aiUsage.statusConnected"),
                |a| self.format_usage_account_status(a, locale),
            );
        }
        if matches!(
            state,
            AiUsageState::Disabled | AiUsageState::Loading | AiUsageState::PrivacyBlocked
        ) {
            return locale.get(&format!("aiUsage.state.{state:?}"));
        }
        crate::usage_view::claude_status_text(state, bridge, locale)
    }

    pub fn preview_placement(&mut self, position: Option<&crate::devices::Placement>) {
        crate::devices::Placement::apply(position, &mut self.data);
        self.session.preview(&self.data);
    }

    pub fn set_codex_executable(&mut self, path: String) -> bool {
        let input_changed = self.finish_input();
        self.data.codex_usage_executable = path;
        self.session.preview(&self.data) || input_changed
    }

    pub fn update_inspector(&mut self, position: Option<(f64, f64)>, close: bool) {
        let mut baseline = self.session.baseline();
        crate::settings::apply_inspector(&mut baseline, position, close);
        self.session.commit(&baseline);
        crate::settings::apply_inspector(&mut self.data, position, close);
        self.session.preview(&self.data);
    }

    pub fn external_invisible(&mut self, enabled: bool) {
        self.data.invisible_mode = enabled;
        self.session.commit_invisible_mode(enabled);
        self.session.preview(&self.data);
    }

    pub fn external_quick_setting(&mut self, setting: QuickSetting, enabled: bool) {
        let mut baseline = self.session.baseline();
        setting.apply(&mut baseline, enabled);
        self.session.commit(&baseline);
        setting.apply(&mut self.data, enabled);
        self.session.preview(&self.data);
    }

    pub fn external_languages(&mut self, languages: &crate::settings::TranslationLanguages) {
        let mut baseline = self.session.baseline();
        languages.apply(&mut baseline);
        self.session.commit(&baseline);
        languages.apply(&mut self.data);
        self.session.preview(&self.data);
    }

    pub fn external_widget(&mut self, widget: &str) {
        let mut baseline = self.session.baseline();
        widget.clone_into(&mut baseline.expanded_widget);
        self.session.commit(&baseline);
        widget.clone_into(&mut self.data.expanded_widget);
        self.session.preview(&self.data);
    }

    pub fn external_order(&mut self, order: &crate::settings::ChromeOrder) {
        let mut baseline = self.session.baseline();
        order.apply(&mut baseline);
        self.session.commit(&baseline);
        order.apply(&mut self.data);
        self.session.preview(&self.data);
    }

    pub fn baseline(&self) -> NotchSettings {
        self.session.baseline()
    }

    pub(crate) fn canvas_baseline(&self) -> NotchSettings {
        let mut baseline = self.session.baseline();
        baseline.enable_spotify_canvas = self.data.enable_spotify_canvas;
        baseline.allow_online_canvas = self.data.allow_online_canvas;
        baseline.spotify_canvas_consent_version = self.data.spotify_canvas_consent_version;
        baseline
    }

    pub fn commit_canvas(&mut self) {
        let baseline = self.canvas_baseline();
        self.session.commit(&baseline);
    }

    pub fn save(&mut self, store: &Preferences, action: Action) -> super::Result<()> {
        self.finish_input();
        if matches!(action, Action::Save(_) | Action::RestartNow) {
            self.data.clipboard_hotkey = self.data.clipboard_hotkey.trim().to_owned();
        }
        let dismiss = matches!(action, Action::Dismiss | Action::Cpp26Details);
        let close = matches!(action, Action::Save(true));
        let canvas = matches!(action, Action::Canvas);
        let mut snapshot = if canvas {
            self.canvas_baseline()
        } else if dismiss {
            self.session.baseline()
        } else {
            self.data.clone_clean()
        };
        snapshot.has_seen_cpp26_notice |= dismiss;
        let result = match action {
            Action::Page(Section::Performance) => store.preset(&snapshot, None)?,
            Action::Preset(id) => store.preset(&snapshot, Some(id))?,
            _ => store.save(&snapshot)?,
        };
        self.input.pending = Some(Pending {
            result,
            close,
            dismiss,
            canvas,
            after: PostSave::from_restart(matches!(action, Action::RestartNow)),
        });
        Ok(())
    }

    pub fn load_profile(&mut self, profile: super::settings::Profile) -> bool {
        let state = profile.state;
        self.recommended = profile.recommended;
        self.active_preset = state.active_selection;
        self.notices.backup_time = state
            .has_user_backup
            .then(|| local_time(state.backup_saved_at_unix_ms));
        let Some(mut snapshot) = state.snapshot else {
            return false;
        };
        self.notices.profile_status = Some(
            if state.active_selection == vnotch_core::perf::PERF_SELECTION_BACKUP {
                "settings.performance.preset.statusRestored"
            } else if state.captured_backup {
                "settings.performance.preset.statusBackedUp"
            } else {
                "settings.performance.preset.statusApplied"
            },
        );
        snapshot.nav_tab_order.clone_from(&self.data.nav_tab_order);
        snapshot
            .control_center_order
            .clone_from(&self.data.control_center_order);
        self.data = snapshot;
        self.notices.restart_visible =
            check_requires_restart(restart_endpoint(&self.data), self.startup);
        true
    }

    pub fn imported(&mut self, data: NotchSettings, restart: bool) {
        self.youtube_visible = false;
        self.eye_elapsed = 0.300;
        self.input.keyboard_focus = None;
        self.notices.hotkeys.errors = [None; Shortcut::ALL.len()];
        self.input.recording = None;
        self.notices.profile_status = None;
        self.reset_scroll();
        self.input.notch_drafts = [None, None];
        self.input.notch_invalid = [false; 2];
        self.accounts.usage_drafts = [None, None];
        self.accounts.usage_invalid = [false; 2];
        self.input.entry = None;
        self.input.number = None;
        self.input.text_undo.clear();
        self.data = data;
        self.provider = 0;
        self.committed(false);
        self.edit(Action::Page(Section::System), 0.0);
        self.active_preset = vnotch_core::perf::match_preset(
            vnotch_core::settings::to_perf_preset_state(&self.data),
        );
        self.notices.restart_visible = restart;
        self.notices.transfer_status = Some("settings.import.success");
    }

    pub fn committed(&mut self, dismiss: bool) {
        if dismiss {
            self.session.commit_cpp26_notice_seen();
            self.data.has_seen_cpp26_notice = true;
        } else {
            self.session.reset(&self.data);
        }
    }

    pub fn transfer(
        &self,
        store: &Preferences,
        kind: super::settings::Transfer,
        path: String,
    ) -> super::Result<super::settings::Transferred> {
        match kind {
            super::settings::Transfer::Export => store.transfer(kind, path, &self.data),
            super::settings::Transfer::Import => {
                store.transfer(kind, path, &self.session.baseline())
            }
        }
    }

    pub fn cancel(&mut self) -> NotchSettings {
        self.session.revert()
    }

    pub fn masked(&self, field: Entry) -> bool {
        field == Entry::AiKey || field == Entry::Youtube && !self.youtube_visible
    }

    pub fn youtube_status(&self) -> Option<&'static str> {
        let key = self.data.you_tube_api_key.as_deref()?.trim();
        match key.encode_utf16().count() {
            0 => None,
            1..30 => Some("settings.youtubeApi.statusTooShort"),
            _ if !key.starts_with("AIza") => Some("settings.youtubeApi.statusMustStart"),
            35..=45 => Some("settings.youtubeApi.statusValid"),
            _ => Some("settings.youtubeApi.statusUnexpectedLength"),
        }
    }

    pub fn hotkey_error(&self, kind: Shortcut) -> Option<&'static str> {
        if self.input.recording == Some(kind) {
            self.input.recording_error
        } else {
            self.notices.hotkeys.errors[kind as usize]
        }
    }

    pub fn record_hotkey(
        &mut self,
        shortcuts: &mut Shortcuts,
        hwnd: Option<i64>,
        keys: (u32, u32),
    ) -> bool {
        let Some(kind) = self.input.recording else {
            return false;
        };
        if keys == (0, 0x1b) {
            self.input.recording = None;
            return false;
        }
        match shortcuts.record(hwnd, (&self.data, kind), keys) {
            Ok(text) => {
                kind.set(&mut self.data, text);
                self.input.recording = None;
                self.notices.hotkeys.errors = shortcuts.errors;
                self.session.preview(&self.data)
            }
            Err(error) => {
                self.input.recording_error = Some(error);
                false
            }
        }
    }

    fn ai_credentials(&self) -> (Option<&str>, &str) {
        let d = &self.data;
        let (key, model) = match d.spotlight_ai_provider.as_str() {
            "Claude" => (&d.spotlight_claude_api_key, &d.spotlight_claude_model),
            "Gemini" => (&d.spotlight_gemini_api_key, &d.spotlight_gemini_model),
            "DeepSeek" => (&d.spotlight_deep_seek_api_key, &d.spotlight_deep_seek_model),
            _ => (&d.spotlight_open_ai_api_key, &d.spotlight_open_ai_model),
        };
        (key.as_deref(), model)
    }

    pub fn entry_text(&self, entry: Entry) -> &str {
        let d = &self.data;
        let (key, model) = self.ai_credentials();
        match entry {
            Entry::NotchColor(border) => self.input.notch_drafts[usize::from(border)]
                .as_deref()
                .unwrap_or(if border {
                    &d.notch_border_color
                } else {
                    &d.notch_fill_color
                }),
            Entry::Number(index) => self
                .input
                .number
                .as_ref()
                .filter(|(active, _)| *active == index)
                .map_or("", |(_, text)| text.as_str()),
            Entry::UsageColor(index) => {
                self.accounts.usage_drafts[index]
                    .as_deref()
                    .unwrap_or(if index == 0 {
                        &d.ai_usage_codex_color
                    } else {
                        &d.ai_usage_claude_color
                    })
            }
            Entry::City => &d.manual_city,
            Entry::Hotkey(kind) => kind.value(d),
            Entry::Youtube => d.you_tube_api_key.as_deref().unwrap_or_default(),
            Entry::AiModel => model,
            Entry::AiKey => key.unwrap_or_default(),
            Entry::ExcludedApps => &d.translation_excluded_apps,
        }
    }

    fn ai_field(&mut self, field: Entry) -> &mut String {
        let d = &mut self.data;
        let (key, model) = match d.spotlight_ai_provider.as_str() {
            "Claude" => (
                &mut d.spotlight_claude_api_key,
                &mut d.spotlight_claude_model,
            ),
            "Gemini" => (
                &mut d.spotlight_gemini_api_key,
                &mut d.spotlight_gemini_model,
            ),
            "DeepSeek" => (
                &mut d.spotlight_deep_seek_api_key,
                &mut d.spotlight_deep_seek_model,
            ),
            _ => (
                &mut d.spotlight_open_ai_api_key,
                &mut d.spotlight_open_ai_model,
            ),
        };
        if field == Entry::AiKey {
            key.get_or_insert_with(String::new)
        } else {
            model
        }
    }

    pub fn finish_input(&mut self) -> bool {
        self.input.recording = None;
        match self.input.entry {
            Some(Entry::Number(_)) => self.finish_number(),
            Some(Entry::UsageColor(_)) => self.finish_usage_color(),
            Some(Entry::NotchColor(border)) => {
                self.input.entry = None;
                let index = usize::from(border);
                let invalid = self.input.notch_drafts[index]
                    .as_deref()
                    .is_some_and(|s| color(s.trim()).is_none());
                self.input.notch_invalid[index] = invalid;
                if !invalid {
                    self.input.notch_drafts[index] = None;
                }
                false
            }
            _ => false,
        }
    }

    pub fn cancel_entry_edit(&mut self) -> bool {
        let Some(field) = self.input.entry.take() else {
            return false;
        };
        self.input.entry_cursor = TextCursor::default();
        match field {
            Entry::Number(_) => self.input.number = None,
            Entry::UsageColor(index) => {
                if let Some(slot) = self.accounts.usage_drafts.get_mut(index) {
                    *slot = None;
                }
                if let Some(flag) = self.accounts.usage_invalid.get_mut(index) {
                    *flag = false;
                }
            }
            Entry::NotchColor(border) => {
                let index = usize::from(border);
                self.input.notch_drafts[index] = None;
                self.input.notch_invalid[index] = false;
            }
            _ => {}
        }
        true
    }

    pub fn reset_entry_cursor(&mut self) {
        self.input.entry_cursor = TextCursor::default();
    }

    pub fn finish_usage_color(&mut self) -> bool {
        let Some(Entry::UsageColor(index)) = self.input.entry else {
            return false;
        };
        self.input.entry = None;
        self.input.entry_cursor = TextCursor::default();
        let Some(draft) = self.accounts.usage_drafts[index].as_deref() else {
            return false;
        };
        let value = draft.trim();
        self.accounts.usage_invalid[index] = color(value).is_none();
        if self.accounts.usage_invalid[index] || self.data.ai_usage_status_colors {
            return false;
        }
        let target = if index == 0 {
            &mut self.data.ai_usage_codex_color
        } else {
            &mut self.data.ai_usage_claude_color
        };
        *target = value.to_ascii_uppercase();
        self.accounts.usage_drafts[index] = None;
        self.session.preview(&self.data)
    }

    pub fn finish_number(&mut self) -> bool {
        let Some((index, value)) = self.input.number.take() else {
            return false;
        };
        self.input.entry = None;
        if let Some(field) = TUNING.get(index)
            && let Ok(number) = value.trim().parse::<i32>()
        {
            *(field.write)(&mut self.data) = number;
            self.data.apply_property_constraints();
            return self.session.preview(&self.data);
        }
        false
    }

    pub fn searching(&self) -> bool {
        !self.input.query.trim().is_empty()
    }

    pub fn search_input(&self) -> &str {
        self.input.search_input()
    }

    pub fn type_search(&mut self, text: &str) {
        self.input.type_search(text);
    }

    pub fn select_query_word(&mut self, position: usize) {
        self.input.select_query_word(position);
    }

    pub fn select_query_all(&mut self) {
        self.input.select_query_all();
    }

    pub fn select_entry_word(&mut self, position: usize) {
        let text = self.focused_text();
        self.input.entry_cursor = TextCursor::select_word(text, position);
    }

    pub fn select_entry_all(&mut self) {
        self.input.entry_cursor = TextCursor::select_all();
    }

    fn active_undo_target(&self) -> Option<UndoTarget> {
        if self.input.search {
            Some(UndoTarget::Search)
        } else {
            self.input.entry.map(UndoTarget::Entry)
        }
    }

    pub fn can_undo(&self) -> bool {
        self.active_undo_target()
            .is_some_and(|target| self.input.text_undo.can_undo(target))
    }

    pub fn can_redo(&self) -> bool {
        self.active_undo_target()
            .is_some_and(|target| self.input.text_undo.can_redo(target))
    }

    fn restore_notch_color(&mut self, border: bool, text: String) -> bool {
        let index = usize::from(border);
        self.input.notch_drafts[index] = Some(text);
        let trimmed = self.entry_text(Entry::NotchColor(border)).trim().to_owned();
        if color(&trimmed).is_none() {
            return false;
        }
        self.input.notch_invalid[index] = false;
        let normalized = trimmed.to_ascii_uppercase();
        if border {
            self.data.notch_border_color = normalized;
        } else {
            self.data.notch_fill_color = normalized;
        }
        self.session.preview(&self.data)
    }

    fn apply_restored_entry(&mut self, field: Entry, text: String) -> bool {
        match field {
            Entry::Number(index) => {
                self.input.number = Some((index, text));
                false
            }
            Entry::UsageColor(index) => {
                self.accounts.usage_drafts[index] = Some(text);
                false
            }
            Entry::NotchColor(border) => self.restore_notch_color(border, text),
            Entry::AiKey | Entry::AiModel if self.data.enable_spotlight => {
                *self.ai_field(field) = text;
                self.session.preview(&self.data)
            }
            Entry::ExcludedApps if self.data.enable_live_translation => {
                self.data.translation_excluded_apps = text;
                self.session.preview(&self.data)
            }
            Entry::City if self.data.enable_weather => {
                self.data.manual_city = text;
                self.session.preview(&self.data)
            }
            Entry::Youtube if self.data.enable_you_tube_api => {
                self.data.you_tube_api_key = Some(text);
                self.session.preview(&self.data)
            }
            _ => false,
        }
    }

    fn step_history(&mut self, redo: bool) -> (bool, bool) {
        let Some(target) = self.active_undo_target() else {
            return (false, false);
        };
        let (cur_text, cur_cursor) = match target {
            UndoTarget::Search => (self.search_input().to_owned(), self.input.query_cursor),
            UndoTarget::Entry(field) => {
                (self.entry_text(field).to_owned(), self.input.entry_cursor)
            }
        };
        let popped = if redo {
            self.input.text_undo.redo(target, &cur_text, cur_cursor)
        } else {
            self.input.text_undo.undo(target, &cur_text, cur_cursor)
        };
        let Some((text, cursor)) = popped else {
            return (false, false);
        };
        match target {
            UndoTarget::Search => {
                self.input.pending_query = Some(text);
                self.input.query_cursor = cursor;
                (true, false)
            }
            UndoTarget::Entry(field) => {
                self.input.entry_cursor = cursor;
                (true, self.apply_restored_entry(field, text))
            }
        }
    }

    pub fn undo_text(&mut self) -> (bool, bool) {
        self.step_history(false)
    }

    pub fn redo_text(&mut self) -> (bool, bool) {
        self.step_history(true)
    }

    pub fn query_caret(&self) -> usize {
        self.input.query_caret()
    }

    pub fn query_range(&self) -> std::ops::Range<usize> {
        self.input.query_range()
    }

    pub fn selected_query(&self) -> &str {
        self.input.selected_query()
    }

    pub fn reset_query_cursor(&mut self) {
        self.input.reset_query_cursor();
    }

    pub fn place_query(&mut self, position: usize, extend: bool) {
        self.input.place_query(position, extend);
    }

    pub fn move_query(&mut self, direction: QueryMove, (word, extend): (bool, bool)) {
        self.input.move_query(direction, (word, extend));
    }

    fn focused_text(&self) -> &str {
        self.input.entry.map_or("", |field| self.entry_text(field))
    }

    pub fn entry_caret(&self) -> usize {
        self.input.entry_cursor.caret(self.focused_text())
    }

    pub fn entry_range(&self) -> std::ops::Range<usize> {
        self.input.entry_cursor.range(self.focused_text())
    }

    pub fn copy_selection(&self) -> &str {
        if self.input.search {
            return self.selected_query();
        }
        if self.input.entry.is_some_and(|field| self.masked(field)) {
            return "";
        }
        &self.focused_text()[self.entry_range()]
    }

    pub fn place_entry(&mut self, position: usize, extend: bool) {
        self.input.entry_cursor =
            self.input
                .entry_cursor
                .placed(self.focused_text(), position, extend);
    }

    pub fn move_entry(&mut self, direction: QueryMove, (word, extend): (bool, bool)) {
        self.input.entry_cursor =
            self.input
                .entry_cursor
                .moved(self.focused_text(), direction, (word, extend));
    }

    pub fn delete_entry(&mut self, direction: QueryMove, word: bool) -> Option<bool> {
        if self.entry_range().is_empty() {
            self.move_entry(direction, (word, true));
        }
        if self.entry_range().is_empty() {
            return None;
        }
        Some(self.character('\u{8}'))
    }

    pub fn delete_query(&mut self, word: bool) -> bool {
        self.input.delete_query(word)
    }

    pub fn insert_text(&mut self, text: &str) -> bool {
        if self.input.search {
            if text != "\u{1}" {
                let before = self.input.query.clone();
                let cursor = self.input.query_cursor;
                self.input
                    .text_undo
                    .record(UndoTarget::Search, &before, cursor);
            }
            self.input
                .query_cursor
                .edit(&mut self.input.query, text, None);
            self.reset_scroll();
            return false;
        }
        if let Some((index, buffer)) = &mut self.input.number {
            if text == "\r" {
                return self.finish_number();
            }
            if text != "\u{1}" {
                let before = buffer.clone();
                let cursor = self.input.entry_cursor;
                self.input.text_undo.record(
                    UndoTarget::Entry(Entry::Number(*index)),
                    &before,
                    cursor,
                );
            }
            self.input
                .entry_cursor
                .edit(buffer, text, Some(Entry::Number(*index)));
            return false;
        }
        self.insert_field_text(text)
    }

    fn edit_value(&mut self, field: Entry, text: &str) -> bool {
        let mut cursor = self.input.entry_cursor;
        let buffer = match field {
            Entry::AiKey | Entry::AiModel if self.data.enable_spotlight => self.ai_field(field),
            Entry::ExcludedApps if self.data.enable_live_translation => {
                &mut self.data.translation_excluded_apps
            }
            Entry::City if self.data.enable_weather => &mut self.data.manual_city,
            Entry::Youtube if self.data.enable_you_tube_api => {
                self.data.you_tube_api_key.get_or_insert_with(String::new)
            }
            _ => return false,
        };
        cursor.edit(buffer, text, Some(field));
        self.input.entry_cursor = cursor;
        self.session.preview(&self.data)
    }

    fn edit_notch_color(&mut self, border: bool, text: &str) -> bool {
        let field = Entry::NotchColor(border);
        let index = usize::from(border);
        let mut buffer = self.entry_text(field).to_owned();
        self.input.entry_cursor.edit(&mut buffer, text, Some(field));
        self.input.notch_drafts[index] = Some(buffer);
        let value = self.entry_text(field).trim();
        if color(value).is_none() {
            return false;
        }
        let normalized = value.to_ascii_uppercase();
        self.input.notch_invalid[index] = false;
        if border {
            self.data.notch_border_color = normalized;
        } else {
            self.data.notch_fill_color = normalized;
        }
        self.session.preview(&self.data)
    }

    fn insert_field_text(&mut self, text: &str) -> bool {
        let Some(field) = self.input.entry else {
            return false;
        };
        if text == "\u{1}" {
            self.input.entry_cursor = TextCursor {
                caret: None,
                anchor: Some(0),
            };
            return false;
        }
        if text != "\u{8}" && text.chars().all(char::is_control) {
            return false;
        }
        let before = self.entry_text(field).to_owned();
        let cursor = self.input.entry_cursor;
        self.input
            .text_undo
            .record(UndoTarget::Entry(field), &before, cursor);
        if let Entry::UsageColor(index) = field {
            let mut buffer = self.entry_text(field).to_owned();
            self.input.entry_cursor.edit(&mut buffer, text, Some(field));
            self.accounts.usage_drafts[index] = Some(buffer);
            return false;
        }
        if let Entry::NotchColor(border) = field {
            return self.edit_notch_color(border, text);
        }
        self.edit_value(field, text)
    }

    pub fn character(&mut self, ch: char) -> bool {
        self.insert_text(ch.encode_utf8(&mut [0; 4]))
    }

    pub fn select_custom_model(&mut self, id: String) -> bool {
        self.data.translation_model_id = id;
        self.session.preview(&self.data)
    }

    pub fn remove_custom_selection(&mut self, id: &str) -> bool {
        let fallback = "qwen3-4b-instruct-2507-q4km-v1";
        let mut baseline = self.session.baseline();
        let replaced_saved = baseline.translation_model_id == id;
        if replaced_saved {
            fallback.clone_into(&mut baseline.translation_model_id);
            self.session.commit(&baseline);
        }
        if self.data.translation_model_id == id {
            fallback.clone_into(&mut self.data.translation_model_id);
        }
        self.session.preview(&self.data);
        replaced_saved
    }

    pub fn edit(&mut self, action: Action, fraction: f64) -> bool {
        if matches!(action, Action::RevealYoutube) {
            self.youtube_visible = !self.youtube_visible;
            self.eye_elapsed = 0.0;
            return false;
        }
        let changed = self.finish_input();
        self.apply_action(action, fraction) || changed
    }

    fn prepare_action(&mut self, action: Action) -> bool {
        self.input.search = false;
        self.reset_query_cursor();
        self.input.entry_cursor = TextCursor::default();
        self.input.entry = None;
        if let Action::Dropdown(kind) = action {
            self.open_dropdown(kind);
            return false;
        }
        self.input.dropdown = None;
        let reselect = matches!(action, Action::Page(section) if section == self.section)
            && self.input.query.is_empty()
            && self.input.pending_query.is_none();
        if matches!(
            action,
            Action::Page(_) | Action::ClearSearch | Action::Reset
        ) {
            self.input.keyboard_focus = None;
            self.input.drag = None;
            self.rows = None;
            self.priority_drag = None;
            self.input.text_undo.clear();
            if !reselect {
                self.reset_scroll();
            }
        }
        true
    }

    fn reset_editor(&mut self) {
        self.youtube_visible = false;
        self.eye_elapsed = 0.300;
        self.notices.hotkeys.errors = [None; Shortcut::ALL.len()];
        self.notices.profile_status = None;
        self.notices.transfer_status = None;
        self.input.notch_drafts = [None, None];
        self.input.notch_invalid = [false; 2];
        self.accounts.clear_color_drafts();
        self.provider = 0;
        normalize::reset_editor_settings(&mut self.data);
        crate::settings::constrain_smart_crop(
            &mut self.data,
            vnotch_rust::sys::m11::runtime_dl::has_onnx_runtime,
        );
    }

    fn edit_control(&mut self, action: Action) -> bool {
        match action {
            Action::RestartLater => self.notices.restart_visible = false,
            Action::ClearSearch => {
                self.input.clear_query();
                self.input.search = true;
            }
            Action::Priority(list, index) => {
                if list == List::Lyrics && index < order(&self.data, list).len() {
                    self.provider = index;
                }
            }
            Action::Tuning => {
                self.model.tuning = !self.model.tuning;
            }
            Action::Number(index) => {
                self.focus_tuning_number(index);
            }
            Action::Guide => {
                self.model.guide = !self.model.guide;
            }
            Action::Focus(field) => {
                self.input.entry = Some(field);
            }
            Action::Record(kind) => {
                self.input.recording = Some(kind);
                self.input.recording_error = None;
            }
            Action::Input(border) => {
                self.input.entry = Some(Entry::NotchColor(border));
                self.input.entry_cursor.anchor = Some(0);
            }

            _ => return false,
        }
        true
    }

    fn focus_tuning_number(&mut self, index: usize) {
        if self.data.enable_live_translation
            && self.model.tuning
            && let Some(field) = TUNING.get(index)
        {
            self.input.number = Some((index, (field.read)(&self.data).to_string()));
            self.input.entry = Some(Entry::Number(index));
        }
    }

    fn apply_action(&mut self, action: Action, fraction: f64) -> bool {
        if !self.prepare_action(action) {
            return false;
        }
        let before = restart_endpoint(&self.data);
        if self.edit_control(action) {
            return false;
        }
        if self.apply_choice(action) || self.apply_translation_preset(action) {
            return self.preview_action(before);
        }
        let data = &mut self.data;
        match action {
            Action::Slider(slider) => slider.set(data, fraction),
            Action::Swatch(row, index) => self.input.choose_swatch(data, row, index),
            Action::Toggle(field) => normalize::toggle_setting(data, field),
            Action::ResetTabs => normalize::reset_navigation(data),
            Action::Tab(index) => {
                if !normalize::toggle_navigation_tab(data, index) {
                    return false;
                }
            }
            Action::Move {
                list,
                source,
                target,
            } => {
                if !self.reorder_list(list, (source, target), true) {
                    return false;
                }
            }
            Action::Reset => self.reset_editor(),
            _ => return false,
        }
        self.preview_action(before)
    }

    fn apply_translation_preset(&mut self, action: Action) -> bool {
        let data = &mut self.data;
        match action {
            Action::FastTranslation if data.enable_live_translation => {
                let cores = self.hardware.map_or_else(
                    || std::thread::available_parallelism().map_or(1, usize::from),
                    |(_, _, n)| n,
                );
                fast_translation(data, cores);
            }
            Action::ResetTuning if data.enable_live_translation => {
                let defaults = NotchSettings::default();
                for field in TUNING {
                    *(field.write)(data) = (field.read)(&defaults);
                }
            }
            _ => return false,
        }
        true
    }

    fn apply_choice(&mut self, action: Action) -> bool {
        let data = &mut self.data;
        match action {
            Action::Choose(field, value) => *field(data) = value,
            Action::AutoCodex => data.codex_usage_executable.clear(),
            Action::ResetUsage => {
                self.accounts.clear_color_drafts();
                normalize::reset_usage_display(data);
            }
            Action::UltimateGpu if data.liquid_glass.use_gpu_refraction => {
                data.liquid_glass.use_ultimate_gpu = !data.liquid_glass.use_ultimate_gpu;
            }
            Action::Canvas => normalize::toggle_canvas_consent(data),
            Action::Select(kind, index) => {
                if kind == Choice::Provider {
                    self.input.text_undo.clear();
                }
                kind.apply(index, data, (&self.devices, &mut self.model));
            }
            Action::Page(section) => {
                self.section = section;
                self.input.clear_query();
            }
            Action::Search => self.input.search = true,
            _ => return false,
        }
        true
    }

    fn preview_action(&mut self, before: RestartCheckEndpoint<'static>) -> bool {
        let data = &mut self.data;
        data.apply_property_constraints();
        let after = restart_endpoint(data);
        if before != after {
            self.notices.restart_visible = check_requires_restart(after, self.startup);
        }
        let changed = self.session.preview(data);
        if changed {
            self.active_preset =
                vnotch_core::perf::match_preset(vnotch_core::settings::to_perf_preset_state(data));
        }
        changed
    }
}
