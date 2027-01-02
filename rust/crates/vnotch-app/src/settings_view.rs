#[path = "settings_dropdown.rs"]
mod dropdown;
pub(crate) use dropdown::TextMenu;
#[path = "settings_entrance.rs"]
pub(crate) mod entrance;
#[path = "settings_feedback.rs"]
mod feedback;
#[path = "settings_changelog.rs"]
mod history;
#[path = "settings_icon.rs"]
mod icon;

pub(crate) fn paint_media_pin(
    target: &mut Target<'_>,
    shape: &[Vec<f64>],
    [left, top, width, height]: Rect,
) {
    let opacity = target.opacity;
    for (x, y, weight) in [
        (0.0, 0.0, 0.32),
        (-1.0, 0.0, 0.12),
        (1.0, 0.0, 0.12),
        (0.0, -1.0, 0.12),
        (0.0, 1.0, 0.12),
    ] {
        target.opacity = opacity * weight;
        icon::paint_rect(
            target,
            shape,
            [left + x, top + 1.0 + y, width, height],
            (24.0, [0; 3], icon::FillRule::NonZero),
        );
    }
    target.opacity = opacity;
    icon::paint_rect(
        target,
        shape,
        [left, top, width, height],
        (24.0, WHITE, icon::FillRule::NonZero),
    );
}

pub(crate) fn paint_update_notification(
    target: &mut Target<'_>,
    path: &[Vec<f64>],
    center: (f64, f64),
    scale: f64,
) {
    let rect = crate::motion::ButtonTransform::scaled(scale).rect([
        center.0 - 8.0,
        center.1 - 8.0,
        16.0,
        16.0,
    ]);
    icon::paint_rect(target, path, rect, (512.0, WHITE, icon::FillRule::EvenOdd));
}
#[path = "settings_notice.rs"]
mod notice;
#[path = "settings_page_turn.rs"]
mod page_turn;
#[path = "settings_pages.rs"]
mod pages;
pub(crate) use pages::search::new_setting_keys;
#[path = "settings_navigation.rs"]
mod sidebar;
use super::Result;
use super::canvas::{Canvas, Color, Rect, Target, WHITE};
use super::clock::Clip;
use super::render::byte;
use super::settings_editor::{Action, Dropdown, Editor, SECTIONS, SWATCHES, Section};
use super::text::{Font, Weight};
use image::{GrayImage, Rgba, RgbaImage};
use vnotch_core::i18n::LocaleService;
use vnotch_core::platform::round_to_i32_ties_even;

const TEXT: Color = [200; 3];
const MUTED: Color = [155, 164, 174];
const INK: Color = [34, 37, 45];
pub const DISCORD_URL: &str = "https://discord.gg/GqdpQNyHd";
const LINKS: [&str; 4] = [
    "https://v-notch.vercel.app/",
    "https://github.com/w0otdev/V-Notch",
    "https://www.facebook.com/rain.107/",
    DISCORD_URL,
];
const CONTENT_END: f64 = 610.4;

pub fn contains([x, y, w, h]: Rect, point: (f64, f64)) -> bool {
    (x..x + w).contains(&point.0) && (y..y + h).contains(&point.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vnotch_core::settings::NotchSettings;

    #[test]
    fn personalization_turn_keeps_the_previous_page_until_the_wave_passes() -> Result<()> {
        let editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        let mut view = SettingsView::personalization(96, Personalization::Intro)?;
        view.draw(&editor)?;
        let previous = view.image.clone();
        view.show_question(Personalization::Developer, true);
        view.advance_page(&editor, 0.0)?;
        assert_eq!(view.image.get_pixel(100, 255), previous.get_pixel(100, 255));
        view.advance_page(&editor, 1.0)?;
        assert_ne!(view.image.get_pixel(100, 255), previous.get_pixel(100, 255));
        assert!(view.question_visible());
        Ok(())
    }

    #[test]
    fn personalization_footer_aligns_with_the_title_at_each_step() -> Result<()> {
        let data = NotchSettings {
            language: "vi".into(),
            ..Default::default()
        };
        let editor = Editor::new(&data, Section::Appearance);
        for dpi in [96, 120, 144] {
            for page in [
                Personalization::Intro,
                Personalization::Developer,
                Personalization::Extras,
            ] {
                let mut view = SettingsView::personalization(dpi, page)?;
                view.draw(&editor)?;
                let (primary, _) = view.find_hit(|a| matches!(a, Action::Save(true))).unwrap();
                assert_eq!(primary[0] + primary[2], SettingsView::PANEL_WIDTH - 39.0);
                if page == Personalization::Intro {
                    assert_eq!(primary[0], 39.0);
                }
                if page != Personalization::Intro {
                    let (secondary, _) =
                        view.find_hit(|a| matches!(a, Action::Save(false))).unwrap();
                    assert_eq!(secondary[0], 39.0);
                    assert_eq!(secondary[2], primary[2]);
                    assert_eq!(secondary[1], primary[1]);
                    assert_eq!(secondary[0] + secondary[2] + 12.0, primary[0]);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn donate_qr_cache_evicts_cleanly_and_redecodes_identically() -> Result<()> {
        let first = donate_qr(false)?;
        assert!(qr_initialized());
        let first_rtl = donate_qr(true)?;
        assert_eq!(first.dimensions(), (432, 450));
        assert_eq!(first_rtl.dimensions(), (432, 450));
        trim_ephemeral_caches();
        assert!(!qr_initialized());
        assert!(DONATE_QR_RTL.lock().is_none());
        let second = donate_qr(false)?;
        assert!(qr_initialized());
        assert_eq!(first.as_raw(), second.as_raw());
        trim_ephemeral_caches();
        Ok(())
    }

    #[test]
    fn search_model_row_exposes_the_same_actions_as_the_translation_page() -> Result<()> {
        let mut editor = Editor::new(
            &NotchSettings {
                enable_live_translation: true,
                has_seen_cpp26_notice: true,
                ..Default::default()
            },
            Section::System,
        );
        let mut view = SettingsView::new(96)?;
        view.reduced_motion = true;
        editor.input.query = view.locale.get("translation.modelTitle");
        view.draw(&editor)?;
        let combo = |a| matches!(a, Action::Dropdown(crate::settings_editor::Choice::Model));
        assert!(view.content_rect(combo).is_some());
        editor.model.operation = Some(crate::translation_models::Operation::Download);
        view.draw(&editor)?;
        assert!(view.content_rect(combo).is_none());
        Ok(())
    }

    #[test]
    fn search_keeps_nested_controls_in_their_original_rows() -> Result<()> {
        let mut view = SettingsView::new(96)?;
        view.reduced_motion = true;
        let mut editor = Editor::new(
            &NotchSettings {
                idle_widget: "both".into(),
                enable_notch_border: true,
                enable_spotify_lyrics: true,
                enable_live_translation: true,
                ai_usage_status_colors: false,
                ..NotchSettings::default()
            },
            Section::System,
        );
        for (key, expected) in [
            ("settings.idleWidget.showDate", 0),
            ("settings.notchBorder", 1),
            ("settings.lyrics.providers", 2),
            ("translation.usageTitle", 3),
            ("aiUsage.density", 4),
            ("aiUsage.customColors", 5),
            ("aiUsage.barHeight", 6),
        ] {
            editor.input.query = view.locale.get(key);
            view.draw(&editor)?;
            assert!(
                view.hits.iter().any(|(_, action)| matches!(
                    (expected, action),
                    (
                        0,
                        Action::Slider(crate::settings_editor::Slider::IdleOpacity)
                    ) | (1, Action::Input(true))
                        | (2, Action::Priority(crate::settings_editor::List::Lyrics, 0))
                        | (3, Action::Guide)
                        | (4, Action::Choose(..))
                        | (
                            5,
                            Action::Focus(crate::settings_editor::Entry::UsageColor(0))
                        )
                        | (6, Action::Slider(crate::settings_editor::Slider::UsageBar))
                )),
                "Missing nested control for {key}"
            );
        }
        editor.data.idle_widget = "none".into();
        editor.input.query = view.locale.get("settings.idleWidget");
        view.draw(&editor)?;
        assert!(!view.hits.iter().any(|(_, action)| matches!(
            action,
            Action::Slider(crate::settings_editor::Slider::IdleOpacity)
        )));
        Ok(())
    }

    #[test]
    fn search_tab_navigation_reaches_rows_below_the_viewport_and_expanded_tuning() -> Result<()> {
        let mut view = SettingsView::new(96)?;
        view.reduced_motion = true;
        let mut editor = Editor::new(
            &NotchSettings {
                enable_live_translation: true,
                has_seen_cpp26_notice: true,
                ..NotchSettings::default()
            },
            Section::System,
        );
        editor.input.query = view.locale.get("translation.advanced");
        editor.model.tuning = true;
        view.draw(&editor)?;
        assert!(view.max_scroll > 0.0);
        let last = crate::settings_editor::TUNING.len() - 1;
        for _ in 0..view.hits.len() {
            let Some(next) = view.next_focus(&mut editor, false)? else {
                break;
            };
            editor.input.keyboard_focus = Some(next);
            if matches!(view.focus_hit(next), Some(Action::Number(i)) if i == last) {
                assert!(editor.scroll > 0.0);
                return Ok(());
            }
        }
        Err("Last tuning field missing from search tab order".into())
    }

    #[test]
    fn tab_traversal_visits_only_reachable_controls_and_wraps() -> Result<()> {
        let mut view = SettingsView::new(144)?;
        let mut editor = Editor::new(
            &NotchSettings {
                has_seen_cpp26_notice: true,
                ..NotchSettings::default()
            },
            Section::Updates,
        );
        view.draw(&editor)?;
        let first = view.next_focus(&mut editor, false)?.ok_or("No tab stop")?;
        editor.input.keyboard_focus = Some(first);
        let last = view
            .next_focus(&mut editor, true)?
            .ok_or("No reverse tab stop")?;
        editor.input.keyboard_focus = Some(last);
        assert_eq!(view.next_focus(&mut editor, false)?, Some(first));
        assert_ne!(first, last);
        assert!(view.focus_hit(first).is_some());
        assert!(view.focus_hit([0.0; 4]).is_none());
        Ok(())
    }

    #[test]
    fn usage_studio_choices_and_custom_color_inputs_are_reachable_when_scrolled() -> Result<()> {
        use crate::settings_editor::Entry;
        let data = NotchSettings {
            language: "en".into(),
            has_seen_cpp26_notice: true,
            enable_ai_usage_monitoring: true,
            ..NotchSettings::default()
        };
        let mut editor = Editor::new(&data, Section::AiUsage);
        let mut view = SettingsView::new(120)?;
        for custom in [false, true] {
            editor.data.ai_usage_status_colors = !custom;
            editor.scroll = 0.0;
            view.draw(&editor)?;
            let mut groups = std::collections::HashSet::new();
            let mut inputs = [false; 2];
            while editor.scroll < view.max_scroll {
                editor.scroll = (editor.scroll + 250.0).min(view.max_scroll);
                view.draw(&editor)?;
                for &(rect, _) in &view.hits {
                    match view.focus_hit(rect) {
                        Some(Action::Choose(set, value)) => {
                            groups.insert((set as usize, value));
                        }
                        Some(Action::Focus(Entry::UsageColor(index))) => inputs[index] = true,
                        _ => {}
                    }
                }
            }
            assert_eq!(groups.len(), 8);
            assert_eq!(inputs, [custom; 2]);
        }
        Ok(())
    }

    #[test]
    fn usage_management_matches_the_bridge_and_monitor_state() -> Result<()> {
        let mut view = SettingsView::new(120)?;
        let mut editor = Editor::new(
            &NotchSettings {
                enable_ai_usage_monitoring: true,
                has_seen_cpp26_notice: true,
                language: "en".into(),
                ..NotchSettings::default()
            },
            Section::AiUsage,
        );
        view.draw(&editor)?;
        assert!(
            view.hits
                .iter()
                .any(|(_, a)| matches!(a, Action::ConnectClaude))
        );
        assert!(
            view.hits
                .iter()
                .any(|(_, a)| matches!(a, Action::RefreshUsage))
        );
        editor.accounts.usage_bridge.matches_bridge_command = true;
        editor.accounts.usage_busy = true;
        view.draw(&editor)?;
        assert!(
            !view
                .hits
                .iter()
                .any(|(_, a)| matches!(a, Action::RefreshUsage | Action::ConnectClaude))
        );
        editor.accounts.usage_busy = false;
        editor.scroll = view.max_scroll;
        view.draw(&editor)?;
        let (rect, _) = view
            .hits
            .iter()
            .find(|(_, a)| matches!(a, Action::DisconnectClaude))
            .ok_or("Missing disconnect action")?;
        assert!(rect[3] > 0.0);
        editor.data.codex_usage_executable = "custom.exe".into();
        editor.edit(Action::AutoCodex, 0.0);
        assert!(editor.data.codex_usage_executable.is_empty());
        Ok(())
    }

    #[test]
    fn usage_disabled_monitoring_keeps_connect_and_customization_interactive() -> Result<()> {
        let mut view = SettingsView::new(120)?;
        let mut editor = Editor::new(
            &NotchSettings {
                enable_ai_usage_monitoring: false,
                has_seen_cpp26_notice: true,
                language: "en".into(),
                ..NotchSettings::default()
            },
            Section::AiUsage,
        );
        view.draw(&editor)?;
        assert!(
            view.hits
                .iter()
                .any(|(_, a)| matches!(a, Action::ConnectClaude))
        );
        assert!(
            !view
                .hits
                .iter()
                .any(|(_, a)| matches!(a, Action::RefreshUsage))
        );
        let track_hits = view
            .hits
            .iter()
            .filter(|(r, a)| {
                matches!(a, Action::Toggle(_)) && (r[0] - 282.0).abs() < 0.1 && r[1] < 500.0
            })
            .count();
        assert_eq!(track_hits, 0);
        editor.accounts.usage_bridge.matches_bridge_command = true;
        editor.scroll = view.max_scroll;
        view.draw(&editor)?;
        assert!(
            view.hits
                .iter()
                .any(|(_, a)| matches!(a, Action::DisconnectClaude))
        );
        assert!(
            view.hits
                .iter()
                .any(|(_, a)| matches!(a, Action::AutoCodex))
        );
        Ok(())
    }

    #[test]
    fn performance_dynamic_height_keeps_priority_combo_unclipped_across_locales() -> Result<()> {
        use crate::settings_editor::Choice;
        let mut view = SettingsView::new(96)?;
        for language in ["en", "de", "it", "vi"] {
            let mut editor = Editor::new(
                &NotchSettings {
                    language: language.into(),
                    has_seen_cpp26_notice: true,
                    ..NotchSettings::default()
                },
                Section::Performance,
            );
            view.draw(&editor)?;
            editor.scroll = view.max_scroll;
            view.draw(&editor)?;
            let (rect, _) = view
                .hits
                .iter()
                .find(|(_, a)| matches!(a, Action::Dropdown(Choice::Priority)))
                .ok_or("Missing Process Priority dropdown")?;
            assert!(rect[3] >= 40.0, "priority combo clipped in {language}");
        }
        Ok(())
    }

    #[test]
    fn appearance_and_advanced_dependency_gates_match_runtime() -> Result<()> {
        use crate::settings_editor::Slider;
        let mut view = SettingsView::new(96)?;
        let mut editor = Editor::new(
            &NotchSettings {
                has_seen_cpp26_notice: true,
                enable_blur_effects: true,
                show_media_art_background: false,
                enable_spotify_lyrics: false,
                enable_you_tube_subtitles: true,
                ..NotchSettings::default()
            },
            Section::Appearance,
        );
        view.draw(&editor)?;
        editor.scroll = view.max_scroll;
        view.draw(&editor)?;
        assert!(
            !view
                .hits
                .iter()
                .any(|(_, a)| matches!(a, Action::Slider(Slider::BlurBrightness)))
        );

        editor.edit(Action::Page(Section::Advanced), 0.0);
        view.draw(&editor)?;
        let mut found = false;
        let mut pos = 0.0;
        while pos <= view.max_scroll + 1.0 {
            editor.scroll = pos.min(view.max_scroll);
            view.draw(&editor)?;
            if view
                .hits
                .iter()
                .any(|(_, a)| matches!(a, Action::Slider(Slider::DarkOverlay)))
            {
                found = true;
                break;
            }
            if pos >= view.max_scroll {
                break;
            }
            pos += 250.0;
        }
        assert!(found);
        Ok(())
    }

    #[test]
    fn control_center_disables_battery_dependents_when_indicator_off() -> Result<()> {
        use crate::settings_editor::Choice;
        let mut view = SettingsView::new(120)?;
        let mut editor = Editor::new(
            &NotchSettings {
                show_battery_indicator: false,
                has_seen_cpp26_notice: true,
                language: "en".into(),
                ..NotchSettings::default()
            },
            Section::ControlCenter,
        );
        view.draw(&editor)?;
        editor.scroll = view.max_scroll;
        view.draw(&editor)?;
        assert!(
            !view
                .hits
                .iter()
                .any(|(_, a)| matches!(a, Action::Dropdown(Choice::Battery)))
        );
        editor.data.show_battery_indicator = true;
        view.draw(&editor)?;
        assert!(
            view.hits
                .iter()
                .any(|(_, a)| matches!(a, Action::Dropdown(Choice::Battery)))
        );
        Ok(())
    }

    #[test]
    fn file_tray_disables_delay_slider_when_all_capture_filters_off() -> Result<()> {
        use crate::settings_editor::Slider;
        let mut view = SettingsView::new(120)?;
        let mut editor = Editor::new(
            &NotchSettings {
                clipboard_capture_text: false,
                clipboard_capture_images: false,
                clipboard_capture_files: false,
                has_seen_cpp26_notice: true,
                language: "en".into(),
                ..NotchSettings::default()
            },
            Section::FileTray,
        );
        view.draw(&editor)?;
        editor.scroll = view.max_scroll;
        view.draw(&editor)?;
        assert!(
            !view
                .hits
                .iter()
                .any(|(_, a)| matches!(a, Action::Slider(Slider::Delay)))
        );
        assert!(
            view.find_hit(|action| matches!(action, Action::Slider(Slider::RetentionDays)))
                .is_some()
        );
        editor.data.clipboard_capture_files = true;
        view.draw(&editor)?;
        assert!(
            view.hits
                .iter()
                .any(|(_, a)| matches!(a, Action::Slider(Slider::Delay)))
        );
        Ok(())
    }

    #[test]
    fn discussion_glyph_keeps_the_padding_of_the_xaml_canvas() -> Result<()> {
        let data = NotchSettings {
            has_seen_cpp26_notice: false,
            ..NotchSettings::default()
        };
        let mut view = SettingsView::new(120)?;
        view.complete_entrance(false);
        view.draw(&Editor::new(&data, Section::Advanced))?;
        let mut blues = 0;
        for y in 137..178 {
            for x in 305..346 {
                if view.image.get_pixel(x, y)[2] > 160 {
                    assert!((308..345).contains(&x) && (142..178).contains(&y));
                    blues += 1;
                }
            }
        }
        assert!((750..830).contains(&blues));
        Ok(())
    }

    #[test]
    fn announcement_buttons_advance_in_order_above_discord_and_restart() -> Result<()> {
        use vnotch_core::updater::PinnedAnnouncement;
        let item = |n: u64, title: &str| PinnedAnnouncement {
            id: format!("discussion:{n}"),
            title: title.to_owned(),
            url: format!("https://github.com/w0otdev/V-Notch/discussions/{n}"),
            summary: String::new(),
            number: n,
            category: String::new(),
        };
        let mut invalid = item(4, "untrusted");
        invalid.url = "https://example.com/".to_owned();
        let mut editor = Editor::new(&NotchSettings::default(), Section::Updates);
        editor.data.enable_local_only_mode = false;
        editor.notices.discord_visible = true;
        editor.notices.restart_visible = true;
        editor.set_announcements(vec![
            item(1, "first"),
            item(2, " "),
            item(3, "second"),
            invalid,
        ]);
        assert_eq!(editor.notices.announcements.len(), 2);
        for dpi in [96, 120, 144] {
            let mut view = SettingsView::new(dpi)?;
            view.complete_entrance(false);
            view.draw(&editor)?;
            view.restart.advance(0.5);
            view.announcement.advance(0.5);
            view.discord.advance(0.5);
            view.draw(&editor)?;
            let mut positions = view
                .hits
                .iter()
                .filter(|(rect, _)| rect[0] >= 225.0)
                .filter_map(|&(rect, action)| {
                    matches!(
                        action,
                        Action::Announcement(true) | Action::Discord(true) | Action::RestartNow
                    )
                    .then_some(rect)
                })
                .collect::<Vec<_>>();
            assert_eq!(positions.len(), 3);
            positions.sort_by(|a, b| a[1].total_cmp(&b[1]));
            for &rect in &positions {
                assert!(view.focus_hit(rect).is_some());
            }
            assert!(positions[0][1] + positions[0][3] < positions[1][1]);
            assert!(positions[1][1] + positions[1][3] < positions[2][1]);
        }
        assert_eq!(editor.current_announcement().map(|a| a.number), Some(1));
        editor.notices.announcement_index += 1;
        assert_eq!(editor.current_announcement().map(|a| a.number), Some(3));
        editor.data.enable_local_only_mode = true;
        assert!(editor.current_announcement().is_none());
        editor.set_announcements(vec![item(5, "late")]);
        assert!(editor.notices.announcements.is_empty());
        Ok(())
    }

    #[test]
    fn discord_waits_for_entrance_and_respects_reduced_motion() -> Result<()> {
        let mut view = SettingsView::new(120)?;
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        editor.notices.discord_visible = true;
        view.begin_entrance();
        view.draw(&editor)?;
        assert!(!view.discord.visible());
        view.complete_entrance(false);
        view.draw(&editor)?;
        view.discord.advance(0.090);
        assert_eq!(view.discord.offset(), 22.0);
        view.discord.advance(0.380);
        assert!(!view.discord.moving());
        view.draw(&editor)?;
        assert!(
            view.hits
                .iter()
                .any(|(_, action)| matches!(action, Action::Discord(false)))
        );
        view.reduced_motion = true;
        editor.notices.discord_visible = false;
        view.draw(&editor)?;
        assert!(!view.discord.visible());
        Ok(())
    }

    #[test]
    fn reduced_motion_settles_restart_actions_when_the_prompt_is_toggled() -> Result<()> {
        let mut view = SettingsView::new(96)?;
        let mut editor = Editor::new(&NotchSettings::default(), Section::Performance);
        editor.notices.restart_visible = true;
        view.draw(&editor)?;
        view.reduced_motion = true;
        view.draw(&editor)?;
        assert!(view.restart.visible() && !view.restart.moving());
        assert!(
            view.hits
                .iter()
                .any(|(_, action)| matches!(action, Action::RestartNow))
        );
        editor.edit(Action::RestartLater, 0.0);
        view.draw(&editor)?;
        assert!(!view.restart.visible());
        assert!(
            !view
                .hits
                .iter()
                .any(|(_, action)| matches!(action, Action::RestartNow))
        );
        Ok(())
    }

    #[test]
    fn restart_floats_above_the_viewport_and_leaves_from_its_current_pose() -> Result<()> {
        for dpi in [96, 120, 144] {
            let mut view = SettingsView::new(dpi)?;
            for language in ["en", "vi", "ar", "de"] {
                let data = NotchSettings {
                    language: language.into(),
                    has_seen_cpp26_notice: true,
                    ..NotchSettings::default()
                };
                let mut editor = Editor::new(&data, Section::Behavior);
                view.draw(&editor)?;
                let height = view.max_scroll;
                editor.notices.restart_visible = true;
                view.draw(&editor)?;
                assert!(view.restart.moving());
                view.restart.advance(0.085);
                view.draw(&editor)?;
                assert_eq!(height, view.max_scroll);
                let y = view.restart.offset();
                assert!(y > 0.0 && y < 20.0);
                for action in [Action::RestartNow, Action::RestartLater] {
                    let rect = view
                        .hits
                        .iter()
                        .find(|(_, candidate)| {
                            std::mem::discriminant(candidate) == std::mem::discriminant(&action)
                        })
                        .ok_or("missing restart action")?
                        .0;
                    let hit = view.hit((rect[0] + 5.0, rect[1] + 5.0)).unwrap();
                    assert_eq!(
                        std::mem::discriminant(&hit.1),
                        std::mem::discriminant(&action)
                    );
                }
                editor.edit(Action::RestartLater, 0.0);
                view.draw(&editor)?;
                assert!((view.restart.offset() - y).abs() < 0.001);
                view.restart.advance(0.25);
                view.draw(&editor)?;
                assert!(!view.restart.visible());
                assert!(
                    !view
                        .hits
                        .iter()
                        .any(|(_, a)| matches!(a, Action::RestartNow | Action::RestartLater))
                );
            }
        }
        Ok(())
    }

    #[test]
    fn maintenance_buttons_follow_the_scrolled_content_at_each_dpi() -> Result<()> {
        use crate::settings::Cleanup;
        for dpi in [96, 120, 144] {
            let mut view = SettingsView::new(dpi)?;
            for lang in ["vi", "en", "fr", "ar"] {
                let data = NotchSettings {
                    language: lang.into(),
                    enable_local_only_mode: true,
                    has_seen_cpp26_notice: true,
                    ..Default::default()
                };
                for section in [Section::Privacy, Section::Updates] {
                    let mut editor = Editor::new(&data, section);
                    view.draw(&editor)?;
                    editor.scroll = view.max_scroll;
                    view.draw(&editor)?;
                    let mut reachable = 0;
                    for &([x, y, w, h], action) in &view.hits {
                        if !matches!(
                            action,
                            Action::ClearHistory
                                | Action::Cleanup(Cleanup::Log | Cleanup::Cache)
                                | Action::Link("https://github.com/w0otdev/V-Notch/discussions")
                        ) {
                            continue;
                        }
                        let center = (x + w * 0.5, y + h * 0.5);
                        assert!(center.1 < CONTENT_END && center.1 > view.content_top(&editor));
                        assert_eq!(view.hit(center).map(|hit| hit.0), Some([x, y, w, h]));
                        reachable += 1;
                    }
                    assert_eq!(reachable, 2, "{lang} {section:?} at {dpi}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn changelog_replaces_the_pane_and_returns_to_the_same_search_result() -> Result<()> {
        let data = NotchSettings {
            language: "en".into(),
            has_seen_cpp26_notice: true,
            enable_blur_effects: true,
            ..NotchSettings::default()
        };
        let mut editor = Editor::new(&data, Section::Updates);
        let mut view = SettingsView::new(96)?;
        view.draw(&editor)?;
        for query in ["", "View Changelog"] {
            if !query.is_empty() {
                view.apply_search(&mut editor, query.into())?;
                view.draw(&editor)?;
                view.advance_page(&editor, 2.0)?;
            }
            let button = view
                .hits
                .iter()
                .find(|(_, a)| matches!(a, Action::Changelog))
                .ok_or("Missing changelog button")?
                .0;
            let point = (button[0] + 4.0, button[1] + 4.0);
            let original = view.image.clone();
            editor.wheel(-120, 300.0);
            view.show_history(&mut editor, false)?;
            view.draw(&editor)?;
            assert!(!editor.scrolling());
            assert!(view.history_open() && view.turning_page());
            assert!(view.hit(point).is_none());
            assert!(matches!(view.hit((820.0, 52.0)), Some((_, Action::Close))));
            view.advance_page(&editor, 2.0)?;
            assert!(!view.turning_page());
            assert_eq!(
                view.history_hit((245.0, 114.0)),
                Some(crate::changelog::Hit::Back)
            );
            view.back_from_history(&editor);
            view.draw(&editor)?;
            view.advance_page(&editor, 2.0)?;
            assert!(!view.history_open() && !view.turning_page());
            assert_eq!(editor.input.query, query);
            assert!(matches!(view.hit(point), Some((_, Action::Changelog))));
            assert!(view.image == original);
        }
        Ok(())
    }

    #[test]
    fn history_tab_order_includes_notes_and_wraps_through_settings() -> Result<()> {
        use crate::changelog::Hit;
        let mut editor = Editor::new(&NotchSettings::default(), Section::Updates);
        let mut view = SettingsView::new(96)?;
        view.reduced_motion = true;
        view.draw(&editor)?;
        editor.input.keyboard_focus = view.content_rect(|a| matches!(a, Action::Changelog));
        view.show_history(&mut editor, false)?;
        assert!(editor.input.keyboard_focus.is_none());
        assert_eq!(
            view.history_announcement(),
            Some(view.locale.get("update.localOnly"))
        );
        let releases = vnotch_core::updater::parse_github_releases_json(
            br#"[{"tag_name":"v3.0.0","body":"[Notes](https://example.org)"}]"#,
        )?;
        let pane = view.history.as_mut().ok_or("Missing history")?;
        pane.history.merge(releases, (1, false), &view.locale);
        view.draw(&editor)?;
        assert_eq!(view.history_focused_hit(), Some(Hit::Back));
        assert!(view.next_focus(&mut editor, false)?.is_none());
        assert_eq!(view.history_focused_hit(), Some(Hit::Version(0)));
        assert!(view.next_focus(&mut editor, false)?.is_none());
        let link = Some(Hit::Link("https://example.org".into()));
        assert_eq!(view.history_focused_hit(), link);
        let chrome = view.next_focus(&mut editor, false)?;
        assert!(chrome.is_some());
        assert_eq!(view.history_focused_hit(), None);
        editor.input.keyboard_focus = chrome;
        assert!(view.next_focus(&mut editor, true)?.is_none());
        assert_eq!(view.history_focused_hit(), link);
        view.clear_history_focus();
        assert_eq!(view.history_focused_hit(), None);
        Ok(())
    }

    #[test]
    fn history_preserves_selection_on_dpi_change_and_yields_to_navigation() -> Result<()> {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Updates);
        editor.data.has_seen_cpp26_notice = false;
        let mut view = SettingsView::new(96)?;
        view.reduced_motion = true;
        view.draw(&editor)?;
        view.show_history(&mut editor, false)?;
        let releases = vnotch_core::updater::parse_github_releases_json(
            br#"[{"tag_name":"v3.0.0"},{"tag_name":"v2.0.0"}]"#,
        )?;
        let pane = view.history.as_mut().ok_or("Missing history")?;
        pane.history.merge(releases, (1, false), &view.locale);
        view.draw(&editor)?;
        assert!(view.history_key(35));
        view.draw(&editor)?;
        for dpi in [120, 144] {
            let mut next = SettingsView::new(dpi)?;
            next.resume_motion(&mut view);
            next.draw(&editor)?;
            let pane = next.history.as_ref().ok_or("Lost history")?;
            assert_eq!(pane.history.selected + 1, pane.history.entries.len());
            assert_eq!(
                next.history_hit((245.0, 194.0)),
                Some(crate::changelog::Hit::Back)
            );
            assert!(!next.turning_page());
            view = next;
        }
        view.apply_search(&mut editor, "bluetooth".into())?;
        assert!(!view.history_open());
        view.draw(&editor)?;
        view.show_history(&mut editor, false)?;
        view.select_page(&editor, Section::Privacy)?;
        assert!(!view.history_open());
        Ok(())
    }

    #[test]
    fn download_button_only_accepts_an_available_online_release() -> Result<()> {
        use crate::update::Status;
        let mut editor = Editor::new(&NotchSettings::default(), Section::Updates);
        editor.data.has_seen_cpp26_notice = true;
        editor.data.enable_local_only_mode = false;
        let mut view = SettingsView::new(120)?;
        let has_download = |view: &SettingsView| {
            view.hits
                .iter()
                .any(|(_, action)| matches!(action, Action::DownloadUpdate))
        };
        view.draw(&editor)?;
        assert!(!has_download(&view));
        let original = view.max_scroll;
        editor.update_status = Status::Available;
        view.draw(&editor)?;
        assert!(has_download(&view));
        assert!(view.max_scroll > original);
        for status in [
            Status::Preparing,
            Status::Downloading(Some(42.0)),
            Status::Checking,
            Status::Unavailable,
        ] {
            editor.update_status = status;
            view.draw(&editor)?;
            assert!(!has_download(&view));
        }
        editor.update_status = Status::Available;
        editor.data.enable_local_only_mode = true;
        view.draw(&editor)?;
        assert!(!has_download(&view));
        Ok(())
    }

    #[test]
    fn local_only_opens_offline_history_without_starting_a_job() -> Result<()> {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Updates);
        editor.data.enable_local_only_mode = true;
        editor.data.language = "en".into();
        let mut view = SettingsView::new(96)?;
        for query in ["", "View Changelog"] {
            editor.input.query = query.into();
            view.draw(&editor)?;
            assert!(
                view.hits
                    .iter()
                    .any(|(_, a)| matches!(a, Action::Changelog))
            );
            assert!(
                !view
                    .hits
                    .iter()
                    .any(|(_, a)| matches!(a, Action::CheckUpdates))
            );
            view.show_history(&mut editor, true)?;
            assert!(!view.history_loading());
            assert_eq!(
                view.history.as_ref().and_then(|p| p.history.error),
                Some("update.localOnly")
            );
            view.back_from_history(&editor);
            view.advance_page(&editor, 2.0)?;
        }
        Ok(())
    }

    #[test]
    fn rtl_maps_sidebar_hits_and_keeps_latin_text_readable_after_presentation() -> Result<()> {
        for dpi in [96, 120, 144] {
            let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
            let mut view = SettingsView::new(dpi)?;
            let reference = view.font.label("V-Notch", 14.0)?.alpha.clone();
            for (language, x) in [("ar", 815.0), ("en", 65.0)] {
                editor.data.language = language.into();
                view.draw(&editor)?;
                let local = view.entrance_point((x, 108.0)).ok_or("sidebar hidden")?;
                assert!(matches!(
                    view.hit(local),
                    Some((_, Action::Page(Section::Appearance)))
                ));
                let label = view.font.label("V-Notch", 14.0)?;
                let mut pixels = label.alpha.clone();
                if view.rtl {
                    for row in pixels.chunks_exact_mut(label.width) {
                        row.reverse();
                    }
                }
                assert_eq!(pixels, reference);
            }
        }
        Ok(())
    }

    #[test]
    fn first_query_waits_for_the_worker_without_blocking_or_losing_edits() -> Result<()> {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        let mut view = SettingsView::new(96)?;
        view.draw(&editor)?;
        let (tx, rx) = crossbeam_channel::bounded(1);
        view.pending_index = Some(rx);
        editor.type_search("blue");
        assert!(view.waiting_for_search());
        view.draw(&editor)?;
        assert!(!editor.searching() && view.search_index.is_none());
        editor.type_search("tooth");
        let ready = pages::search::Index::prepare(view.locale.current_language(), String::new())?
            .recv_timeout(std::time::Duration::from_secs(15))?;
        tx.send(ready).map_err(|_| "Missing search receiver")?;
        assert!(!view.waiting_for_search());
        view.flush_search(&mut editor)?;
        assert_eq!(editor.input.query, "bluetooth");
        assert!(view.search_index.is_some());
        Ok(())
    }

    #[test]
    fn prepared_search_survives_dpi_changes_and_expires_on_language_change() -> Result<()> {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        editor.data.language = "vi".into();
        let mut view = SettingsView::new(96)?;
        view.draw(&editor)?;
        view.prepare_search(&editor)?;
        let pending = view.pending_index.take().ok_or("Missing search worker")?;
        let ready = pending.recv_timeout(std::time::Duration::from_secs(15))?;
        view.accept_search(ready);
        assert!(view.search_index.is_some());
        let mut next = SettingsView::new(144)?;
        next.resume_motion(&mut view);
        assert!(view.search_index.is_none());
        assert!(next.search_index.is_some());
        assert_eq!(next.locale.current_language(), "vi");
        editor.data.language = "ar".into();
        next.draw(&editor)?;
        assert!(next.search_index.is_none());
        let stale = pages::search::Index::prepare("vi".into(), String::new())?
            .recv_timeout(std::time::Duration::from_secs(15))?;
        next.accept_search(stale);
        assert!(next.search_index.is_none());
        assert_eq!(next.locale.current_language(), "ar");
        Ok(())
    }

    #[test]
    fn dpi_change_keeps_live_settings_motion_and_dropdown_selection() -> Result<()> {
        use crate::settings_editor::Choice;
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::System);
        let mut view = SettingsView::new(96)?;
        view.open_from([-48.0, -100.0, 230.0, 32.0])?;
        view.draw(&editor)?;
        view.advance_entrance(&editor, 0.4)?;
        editor.edit(Action::Dropdown(Choice::Language), 0.0);
        view.draw(&editor)?;
        view.advance_entrance(&editor, 0.02)?;
        for dpi in [120, 144, 97] {
            let pose = view.entrance_pose();
            let (image, before) = view.dropdown_frame().ok_or("Missing menu")?;
            let width = image.width();
            let mut next = SettingsView::new(dpi)?;
            next.resume_motion(&mut view);
            next.draw(&editor)?;
            assert_eq!(next.entrance_pose(), pose);
            let (resized, after) = next.dropdown_frame().ok_or("Menu lost")?;
            assert_ne!(width, resized.width());
            assert_eq!(before, after);
            assert_eq!(next.presented().dimensions(), next.image.dimensions());
            view = next;
            view.advance_entrance(&editor, 0.14)?;
        }
        assert!(view.shadow_moving());
        Ok(())
    }

    #[test]
    fn media_brightness_uses_the_same_draft_in_appearance_and_search() -> Result<()> {
        use crate::settings_editor::Slider;
        let settings = NotchSettings {
            enable_blur_effects: true,
            media_blur_brightness_boost: 1.4,
            spotify_canvas_brightness: 0.65,
            ..Default::default()
        };
        let mut editor = Editor::new(&settings, Section::Appearance);
        let mut view = SettingsView::new(120)?;
        view.draw(&editor)?;
        editor.scroll = view.max_scroll;
        let brightness = |view: &SettingsView| {
            view.hits
                .iter()
                .copied()
                .find(|(_, action)| matches!(action, Action::Slider(Slider::BlurBrightness)))
        };
        for search in [false, true] {
            if search {
                editor.edit(Action::Search, 0.0);
                editor.insert_text("Blur Brightness");
            }
            editor.data.enable_blur_effects = false;
            view.draw(&editor)?;
            assert!(brightness(&view).is_none());
            editor.data.enable_blur_effects = true;
            view.draw(&editor)?;
            let ([x, y, w, h], action) = brightness(&view).ok_or("missing brightness slider")?;
            assert!(matches!(
                view.hit((x + w * 0.5, y + h * 0.5)),
                Some((_, Action::Slider(Slider::BlurBrightness)))
            ));
            for (position, expected) in [(0.0, 100), (0.57, 155), (1.0, 200)] {
                editor.edit(action, position);
                assert_eq!(Slider::BlurBrightness.read(&editor.data), expected);
                assert_eq!(Slider::Brightness.read(&editor.data), 65);
            }
        }
        assert_eq!(Slider::BlurBrightness.read(&editor.cancel()), 140);
        Ok(())
    }

    #[test]
    fn search_keeps_the_source_page_and_edits_the_session_in_place() -> Result<()> {
        use crate::settings_editor::Slider;
        let settings = NotchSettings {
            enable_dynamic_island_mode: false,
            has_seen_cpp26_notice: false,
            ..NotchSettings::default()
        };
        let mut editor = Editor::new(&settings, Section::Behavior);
        let mut view = SettingsView::new(120)?;
        view.begin_entrance();
        editor.edit(Action::Search, 0.0);
        editor.insert_text("  Dynamic Island  ");
        view.draw(&editor)?;
        assert!(view.hit((62.0, 151.0)).is_none());
        assert!(view.hit((770.0, 118.0)).is_none());
        assert!(view.hit((550.0, 280.0)).is_none());
        let (_, toggle) = view.hit((793.0, 144.0)).ok_or("missing result toggle")?;
        assert!(matches!(toggle, Action::Toggle(_)));
        editor.edit(toggle, 0.0);
        assert!(editor.data.enable_dynamic_island_mode);
        view.draw(&editor)?;
        let (_, slider) = view.hit((550.0, 280.0)).ok_or("disabled island length")?;
        assert!(matches!(slider, Action::Slider(Slider::IslandWidth)));
        editor.edit(slider, 0.5);
        let (_, clear) = view.hit((182.0, 54.0)).ok_or("missing clear action")?;
        editor.edit(clear, 0.0);
        assert!(editor.input.search && editor.input.query.is_empty());
        assert_eq!(editor.section, Section::Behavior);
        assert_eq!(editor.data.dynamic_island_width, 310);
        assert!(!settings.enable_dynamic_island_mode);
        Ok(())
    }

    #[test]
    fn appearance_dynamic_island_sliders_enable_only_when_island_mode_is_on() -> Result<()> {
        use crate::settings_editor::Slider;
        let mut settings = NotchSettings {
            has_seen_cpp26_notice: true,
            enable_dynamic_island_mode: false,
            ..NotchSettings::default()
        };
        let mut editor = Editor::new(&settings, Section::Appearance);
        let mut view = SettingsView::new(96)?;
        view.draw(&editor)?;
        let has_island_sliders = |v: &SettingsView| {
            v.hits.iter().any(|(_, a)| {
                matches!(
                    a,
                    Action::Slider(Slider::IslandWidth | Slider::IslandHeight)
                )
            })
        };
        assert!(!has_island_sliders(&view));
        settings.enable_dynamic_island_mode = true;
        editor.data.enable_dynamic_island_mode = true;
        view.draw(&editor)?;
        assert!(has_island_sliders(&view));
        Ok(())
    }

    #[test]
    fn search_localizes_unaccented_input_clips_rows_and_clears_the_empty_state() -> Result<()> {
        use crate::settings_editor::Choice;
        let settings = NotchSettings {
            language: "vi".into(),
            has_seen_cpp26_notice: true,
            ..NotchSettings::default()
        };
        let mut editor = Editor::new(&settings, Section::Privacy);
        let mut view = SettingsView::new(144)?;
        editor.edit(Action::Search, 0.0);
        editor.insert_text("ngon ngu");
        view.draw(&editor)?;
        assert!(matches!(
            view.hit((320.0, 206.0)),
            Some((_, Action::Dropdown(Choice::Language)))
        ));
        assert!(view.hit((320.0, 310.0)).is_none());
        editor.input.query = "bo nho tam".into();
        view.draw(&editor)?;
        assert!(view.max_scroll > 240.0);
        assert!(matches!(
            view.hit((350.0, 600.0)),
            Some((_, Action::Record(crate::tray_hotkey::Shortcut::Clipboard)))
        ));
        assert!(view.hit((350.0, 618.0)).is_none());
        editor.scroll = view.max_scroll;
        editor.insert_text("qxz913tt");
        view.draw(&editor)?;
        assert!(editor.scroll.abs() < f64::EPSILON && view.max_scroll.abs() < f64::EPSILON);
        let (_, clear) = view.hit((317.0, 440.0)).ok_or("missing clear button")?;
        editor.edit(clear, 0.0);
        assert!(editor.input.search && editor.input.query.is_empty());
        editor.insert_text("   ");
        view.draw(&editor)?;
        assert!(matches!(
            view.hit((60.0, 110.0)),
            Some((_, Action::Page(Section::Appearance)))
        ));
        Ok(())
    }

    #[test]
    fn field_hit_testing_uses_visible_clusters_and_password_bullets() -> Result<()> {
        use crate::settings_editor::Entry;
        let mut editor = Editor::new(
            &NotchSettings {
                has_seen_cpp26_notice: true,
                enable_weather: true,
                manual_city: "Hà Nội 🔎 東京".into(),
                enable_you_tube_api: true,
                you_tube_api_key: Some("🔎éa".into()),
                ..NotchSettings::default()
            },
            Section::System,
        );
        for dpi in [96, 120, 144] {
            let mut view = SettingsView::new(dpi)?;
            editor.edit(Action::Focus(Entry::City), 0.0);
            view.draw(&editor)?;
            let rect = [282.0, 380.0, 523.2, 44.0];
            assert_eq!(view.entry_position(&editor, Entry::City, (rect, 285.0))?, 0);
            assert_eq!(
                view.entry_position(&editor, Entry::City, (rect, 700.0))?,
                editor.data.manual_city.len()
            );
            editor.place_entry(0, false);
            editor.place_entry("Hà".len(), true);
            view.draw(&editor)?;
            assert_eq!(editor.copy_selection(), "Hà");
            editor.edit(Action::Focus(Entry::Youtube), 0.0);
            let advance = view.font.clusters("•", 13.0)?[0].1;
            let pos = view.entry_position(&editor, Entry::Youtube, (rect, 299.0 + advance))?;
            assert_eq!(pos, "🔎".len());
            editor.place_entry(pos, false);
            editor.character('x');
            assert_eq!(editor.entry_text(Entry::Youtube), "🔎xéa");
            editor.character('\u{8}');
        }
        Ok(())
    }

    #[test]
    fn search_hit_and_selection_follow_the_visible_text_at_each_scale() -> Result<()> {
        for dpi in [96, 120, 144] {
            let mut view = SettingsView::new(dpi)?;
            let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
            editor.edit(Action::Search, 0.0);
            editor.type_search("🔎 tiếng Việt");
            view.draw(&editor)?;
            assert_eq!(view.search_position(&editor, 64.0)?, 0);
            assert_eq!(
                view.search_position(&editor, 169.0)?,
                editor.search_input().len()
            );
            editor.place_query(0, false);
            editor.place_query("🔎".len(), true);
            view.draw(&editor)?;
            assert_eq!(editor.selected_query(), "🔎");
            editor.type_search(&"ă".repeat(4096));
            editor.place_query(2048, false);
            view.draw(&editor)?;
            let left = view.search_position(&editor, 64.0)?;
            let right = view.search_position(&editor, 168.0)?;
            assert!(left > 0 && left < 2048 && right >= 2048);
            assert!(editor.search_input().is_char_boundary(left));
        }
        Ok(())
    }

    #[test]
    fn search_replaces_selected_unicode_text_and_retains_the_original_draft() -> Result<()> {
        let data = NotchSettings {
            language: "vi".into(),
            ..NotchSettings::default()
        };
        let mut editor = Editor::new(&data, Section::Appearance);
        let mut view = SettingsView::new(192)?;
        editor.edit(Action::Search, 0.0);
        editor.insert_text("ngôn ngữ");
        editor.character('\u{1}');
        assert_eq!(editor.input.query, "ngôn ngữ");
        view.draw(&editor)?;
        editor.insert_text("Dynamic Island\n");
        assert_eq!(editor.input.query, "Dynamic Island");
        editor.character('\u{1}');
        editor.character('\u{8}');
        assert!(editor.input.query.is_empty() && editor.input.search);
        editor.insert_text(&"ă".repeat(4096));
        view.draw(&editor)?;
        editor.character('\u{8}');
        assert_eq!(editor.input.query.chars().count(), 4095);
        assert_eq!(editor.data.language, "vi");
        Ok(())
    }

    #[test]
    fn search_priorities_apply_to_the_underlying_order_and_keep_disabled_rows_inert() -> Result<()>
    {
        use crate::settings_editor::{List, order};
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            ..NotchSettings::default()
        };
        let mut editor = Editor::new(&data, Section::Behavior);
        let mut view = SettingsView::new(120)?;
        editor.input.query = "language".into();
        view.draw(&editor)?;
        let (_, down) = view
            .hit((779.0, 448.0))
            .ok_or("missing first subtitle down")?;
        assert!(matches!(
            down,
            Action::Move {
                list: List::Subtitles,
                source: 0,
                target: 1
            }
        ));
        editor.edit(down, 0.0);
        let original = order(&data, List::Subtitles);
        assert_eq!(order(&editor.data, List::Subtitles)[1], original[0]);
        editor.data.enable_you_tube_subtitles = false;
        view.draw(&editor)?;
        assert!(view.hit((779.0, 448.0)).is_none());
        editor.edit(Action::ClearSearch, 0.0);
        assert_eq!(order(&editor.cancel(), List::Subtitles), original);
        Ok(())
    }

    #[test]
    fn notice_follows_the_slide_for_hit_testing_and_collapses_after_dismiss() -> Result<()> {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Skins);
        let mut view = SettingsView::new(120)?;
        view.begin_entrance();
        view.complete_entrance(true);
        view.draw(&editor)?;
        assert!(view.notice.moving());
        let height = view.viewport_height(&editor);
        view.advance_notice(0.010);
        assert!(view.hit((682.0, 115.0)).is_none());
        assert!(matches!(
            view.hit((682.0, 151.0)),
            Some((_, Action::Dismiss))
        ));
        view.advance_notice(0.170);
        assert!(view.notice.moving());
        assert!(view.notice.offset() > 0.8 && view.notice.offset() < 1.0);
        assert!(matches!(
            view.hit((682.0, 115.0)),
            Some((_, Action::Dismiss))
        ));
        view.advance_notice(0.170);
        assert!(!view.notice.moving());
        let settled = view.image.clone();
        view.draw(&editor)?;
        assert!(view.image == settled);
        editor.committed(true);
        view.notice.dismiss();
        view.draw(&editor)?;
        view.advance_notice(0.24);
        assert_eq!(height.to_bits(), view.viewport_height(&editor).to_bits());
        view.advance_notice(0.012);
        view.draw(&editor)?;
        assert!(view.viewport_height(&editor) > height + 80.0);
        assert!(view.hit((682.0, 115.0)).is_none());
        Ok(())
    }

    #[test]
    fn search_preserves_the_post_entrance_banner_and_live_shadow_setting() -> Result<()> {
        let mut editor = Editor::new(&NotchSettings::default(), Section::System);
        editor.input.query = "bluetooth".into();
        let mut view = SettingsView::new(96)?;
        view.begin_entrance();
        view.draw(&editor)?;
        assert_eq!(view.image.get_pixel(17, 250)[3], 0);
        assert!(view.hit((620.0, 118.0)).is_none());
        assert!(matches!(
            view.hit((400.0, 270.0)),
            Some((_, Action::Dropdown(_)))
        ));
        view.complete_entrance(true);
        view.advance_notice(0.350);
        view.draw(&editor)?;
        assert!(view.advance_shadow(0.018, true));
        let intermediate = view.image.get_pixel(17, 250)[3];
        assert!(intermediate > 0);
        assert!(view.advance_shadow(0.162, true));
        assert!(intermediate < view.image.get_pixel(17, 250)[3]);
        assert!(matches!(
            view.hit((680.0, 118.0)),
            Some((_, Action::Dismiss))
        ));
        assert!(matches!(
            view.hit((400.0, 352.0)),
            Some((_, Action::Dropdown(_)))
        ));
        editor.data.enable_shadow = false;
        view.draw(&editor)?;
        assert_eq!(view.image.get_pixel(17, 250)[3], 0);
        Ok(())
    }

    #[test]
    fn localized_controls_track_wrapped_hints_and_scroll_extent() -> Result<()> {
        let mut baseline = [(0.0_f64, 0.0_f64); 3];
        for (dpi_i, dpi) in [96, 120, 144].into_iter().enumerate() {
            let mut view = SettingsView::new(dpi)?;
            for (lang_i, language) in ["en", "fr", "ru"].into_iter().enumerate() {
                let data = NotchSettings {
                    language: language.into(),
                    ..Default::default()
                };
                let mut editor = Editor::new(&data, Section::ControlCenter);
                view.draw(&editor)?;
                let (rect, _) = view
                    .find_hit(|action| match action {
                        Action::Toggle(f) => {
                            let mut probe = NotchSettings::default();
                            let before = probe.show_battery_indicator;
                            *f(&mut probe) = !before;
                            probe.show_battery_indicator != before
                        }
                        _ => false,
                    })
                    .ok_or("missing battery switch")?;
                let hit = view
                    .hit((650.0, rect[1] + rect[3] * 0.5))
                    .ok_or("missing battery hit")?;
                assert!(matches!(hit.1, Action::Toggle(_)));
                let extent = view.max_scroll + view.viewport_height(&editor);
                if dpi_i == 0 {
                    baseline[lang_i] = (rect[1], extent);
                } else {
                    assert!((rect[1] - baseline[lang_i].0).abs() < 0.01);
                    assert!((extent - baseline[lang_i].1).abs() < 0.01);
                }
                editor.scroll = view.max_scroll;
                view.draw(&editor)?;
                assert!(view.hit((500.0, CONTENT_END - 75.0)).is_some());
            }
            assert!(baseline[2].1 > baseline[0].1 && baseline[2].0 > baseline[0].0);
        }
        Ok(())
    }

    #[test]
    fn donation_links_follow_wrapped_descriptions_at_each_dpi() -> Result<()> {
        let mut baseline = [
            (0.0_f64, Vec::<Rect>::new()),
            (0.0, Vec::new()),
            (0.0, Vec::new()),
        ];
        for (dpi_i, dpi) in [96, 120, 144].into_iter().enumerate() {
            let mut view = SettingsView::new(dpi)?;
            for (lang_i, language) in ["en", "fr", "ru"].into_iter().enumerate() {
                let settings = NotchSettings {
                    language: language.into(),
                    ..Default::default()
                };
                let editor = Editor::new(&settings, Section::Donating);
                view.draw(&editor)?;
                let qr = view.qr.as_ref().ok_or("missing donation image")?;
                assert_eq!(qr.dimensions(), (432, 450));
                let extent = view.max_scroll + view.viewport_height(&editor);
                let links: Vec<Rect> = view
                    .hits
                    .iter()
                    .filter_map(|&(rect, action)| {
                        (matches!(action, Action::Link(_))
                            && rect[0] >= 225.0
                            && rect[2] > 0.0
                            && rect[3] > 0.0)
                            .then_some(rect)
                    })
                    .collect();
                assert!(links.len() >= 2);
                for rect in &links {
                    let hit = view
                        .hit((rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5))
                        .ok_or("Missing donation action")?;
                    assert!(matches!(hit.1, Action::Link(_)));
                }
                if dpi_i == 0 {
                    baseline[lang_i] = (extent, links);
                } else {
                    assert!((extent - baseline[lang_i].0).abs() < 0.01);
                    assert_eq!(links.len(), baseline[lang_i].1.len());
                    for (cur, base) in links.iter().zip(&baseline[lang_i].1) {
                        assert!((cur[1] - base[1]).abs() < 0.01);
                    }
                }
            }
            assert!(baseline[2].0 >= baseline[1].0 && baseline[1].0 >= baseline[0].0);
        }
        Ok(())
    }

    #[test]
    fn first_draw_matches_measured_card_when_scrolled_or_clipped() -> Result<()> {
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            ..Default::default()
        };
        let mut view = SettingsView::new(120)?;
        for section in [Section::Appearance, Section::Behavior, Section::Translation] {
            let mut editor = Editor::new(&data, section);
            view.draw(&editor)?;
            let initial = view.image.clone();
            view.draw(&editor)?;
            assert!(view.image == initial, "{section:?} top");

            editor.scroll = view.max_scroll;
            view.draw(&editor)?;
            let last = view.image.clone();
            view.card_height += 40.0;
            view.draw(&editor)?;
            assert!(view.image == last, "{section:?} bottom");
        }
        Ok(())
    }

    #[test]
    fn wrapped_volume_description_moves_the_next_behavior_switch() -> Result<()> {
        for dpi in [96, 120, 144] {
            let mut view = SettingsView::new(dpi)?;
            let mut positions = Vec::new();
            for language in ["en", "ru"] {
                let settings = NotchSettings {
                    language: language.into(),
                    ..NotchSettings::default()
                };
                let editor = Editor::new(&settings, Section::Behavior);
                view.draw(&editor)?;
                let row = view
                    .content_rect(|action| {
                        let Action::Toggle(field) = action else {
                            return false;
                        };
                        let mut probe = settings.clone();
                        *field(&mut probe) = !settings.allow_notch_dragging;
                        probe.allow_notch_dragging != settings.allow_notch_dragging
                    })
                    .ok_or("missing drag switch")?;
                assert!(row[3] >= 60.0);
                positions.push(row[1]);
            }
            assert_ne!(positions[0], positions[1]);
        }
        Ok(())
    }

    #[test]
    fn behavior_scroll_exposes_all_shortcut_recorders() -> Result<()> {
        use crate::tray_hotkey::Shortcut;
        for dpi in [96, 120, 144, 192] {
            let mut view = SettingsView::new(dpi)?;
            for language in ["en", "vi"] {
                let data = NotchSettings {
                    language: language.into(),
                    ..NotchSettings::default()
                };
                let mut editor = Editor::new(&data, Section::Behavior);
                view.draw(&editor)?;
                editor.scroll = view.max_scroll;
                view.draw(&editor)?;
                for shortcut in Shortcut::ALL {
                    let rect = view
                        .focus_matching(
                            &mut editor,
                            |a| matches!(a, Action::Record(s) if s == shortcut),
                        )?
                        .ok_or("missing shortcut recorder")?;
                    assert!((rect[3] - 44.0).abs() < 0.01);
                    assert!(rect[1] + rect[3] <= CONTENT_END);
                    assert!(
                        matches!(view.focus_hit(rect), Some(Action::Record(s)) if s == shortcut)
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn preview_clipboard_requires_the_guide_and_a_local_provider() -> Result<()> {
        let data = NotchSettings {
            enable_currency_conversion: false,
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::Translation);
        let mut view = SettingsView::new(96)?;
        for (guide, currency, installed, expected) in [
            (false, true, true, false),
            (true, false, false, false),
            (true, false, true, true),
            (true, true, false, true),
        ] {
            editor.model.guide = guide;
            editor.model.installed = installed;
            editor.data.enable_currency_conversion = currency;
            view.draw(&editor)?;
            assert_eq!(
                view.hits
                    .iter()
                    .any(|(_, action)| matches!(action, Action::TranslationPreview)),
                expected
            );
        }
        Ok(())
    }

    #[test]
    fn translation_scroll_reaches_last_control_before_footer() -> Result<()> {
        for dpi in [96, 120, 144] {
            let mut view = SettingsView::new(dpi)?;
            for language in ["en", "vi"] {
                let data = NotchSettings {
                    enable_live_translation: true,
                    language: language.to_owned(),
                    ..NotchSettings::default()
                };
                let mut editor = Editor::new(&data, Section::Translation);
                for expanded in [false, true] {
                    editor.model.guide = expanded;
                    editor.model.tuning = expanded;
                    editor.scroll = 0.0;
                    view.draw(&editor)?;
                    editor.scroll = view.max_scroll;
                    view.draw(&editor)?;
                    let end = view
                        .hits
                        .iter()
                        .find(|(_, action)| {
                            if expanded {
                                matches!(action, Action::ResetTuning)
                            } else {
                                matches!(action, Action::Tuning)
                            }
                        })
                        .ok_or("missing translation control")?;
                    let [x, y, w, h] = end.0;
                    assert!(
                        (CONTENT_END - y - h - 26.0).abs() < 0.01,
                        "{dpi} {language} expanded={expanded} bottom={} height={h}",
                        y + h
                    );
                    assert!(matches!(
                        view.hit((x + w / 2.0, y + h / 2.0)),
                        Some((_, Action::ResetTuning | Action::Tuning))
                    ));
                }
            }
        }
        Ok(())
    }

    fn draw_test_button(
        view: &mut SettingsView,
        editor: &Editor,
        rect: Rect,
        primary: bool,
    ) -> Result<()> {
        let mut ui = Ui {
            feedback: &mut view.feedback,
            canvas: crate::dialogs::canvas(&mut view.image, &mut view.font, view.scale),
            icons: &view.icons,
            update_icons: &view.update_icons,
            editor,
            locale: &view.locale,
            hits: &mut view.hits,
            accent: swatch(editor).1,
            strong: swatch(editor).2,
            control_right: 805.2,
            card_fill: pages::card_color(),
            qr: None,
            top: 0.0,
            card_height: view.card_height,
            turn: None,
            caret_visible: true,
            main_thumb_state: dropdown::ThumbState::Idle,
        };
        ui.draw_button(rect, "settings.btn.save", Action::Save(primary), primary)
    }

    #[test]
    fn pill_buttons_do_not_bleed_pixels_past_rounded_corners_at_any_dpi() -> Result<()> {
        let editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        let (rect, bg) = ([100.0, 80.0, 112.0, 36.0], [10, 12, 16, 255]);
        for dpi in [96_u32, 120, 144, 192] {
            let mut view = SettingsView::new(dpi)?;
            let scale = view.scale;
            let edges = [
                rect[0] * scale,
                rect[1] * scale,
                (rect[0] + rect[2]) * scale,
                (rect[1] + rect[3]) * scale,
            ];
            let r = rect[3] * 0.5 * scale;
            for primary in [false, true] {
                view.image =
                    RgbaImage::from_pixel(view.image.width(), view.image.height(), Rgba(bg));
                draw_test_button(&mut view, &editor, rect, primary)?;
                for (x, y, px) in view.image.enumerate_pixels() {
                    if crate::canvas::rounded_sdf(
                        (f64::from(x) + 0.5, f64::from(y) + 0.5),
                        edges,
                        r,
                    ) >= 0.5
                    {
                        assert_eq!(px.0, bg, "bleed dpi={dpi} primary={primary} ({x},{y})");
                    }
                }
            }
        }
        Ok(())
    }

    fn assert_star_scanline(view: &SettingsView, dpi: u32) {
        let cx = crate::canvas::pixel_bound((280.0 * view.scale).round());
        let mut gold = Vec::new();
        for row in crate::canvas::pixel_bound((110.0 * view.scale).floor())
            ..crate::canvas::pixel_bound((205.0 * view.scale).ceil())
        {
            let px = view.image.get_pixel(cx, row).0;
            if px[0] >= 245 && px[1] >= 185 && px[2] <= 80 {
                gold.push(row);
            }
        }
        assert!(gold.len() >= 10, "missing star interior at dpi={dpi}");
        assert!(
            gold.windows(2).all(|w| w[1] == w[0] + 1),
            "zebra gap at dpi={dpi}"
        );
    }

    #[test]
    fn donating_star_interior_has_no_zebra_oscillation_and_pulses_cleanly() -> Result<()> {
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            language: "en".into(),
            ..Default::default()
        };
        let editor = Editor::new(&data, Section::Donating);
        let at_rest = |(s, a, g): (f64, f64, f64)| {
            (s - 1.0).abs() < 1e-6 && a.abs() < 1e-6 && (g - 0.8).abs() < 1e-6
        };
        for dpi in [96_u32, 120, 144] {
            let mut view = SettingsView::new(dpi)?;
            view.draw(&editor)?;
            assert!(at_rest(view.star_pose()));
            if dpi == 120
                && let Ok(path) = std::env::var("VNOTCH_SAVE_DONATING_PNG")
            {
                view.image.save(path)?;
            }
            assert_star_scanline(&view, dpi);
            let rest = view.image.clone();
            view.set_star_pulse(true);
            view.advance_star(0.8);
            assert!(!at_rest(view.star_pose()));
            view.draw(&editor)?;
            assert!(view.image != rest);
            view.reduced_motion = true;
            assert!(at_rest(view.star_pose()));
        }
        Ok(())
    }

    #[test]
    fn privacy_invisible_hint_tracks_hotkey_registration() -> Result<()> {
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            language: "en".into(),
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::Privacy);
        let mut view = SettingsView::new(96)?;
        view.draw(&editor)?;
        editor.scroll = view.max_scroll;
        view.draw(&editor)?;
        let unavailable = view.image.clone();
        editor.notices.hotkeys.invisible_registered = true;
        view.draw(&editor)?;
        assert!(view.image != unavailable);
        editor.notices.hotkeys.invisible_registered = false;
        view.draw(&editor)?;
        assert!(view.image == unavailable);
        Ok(())
    }

    #[test]
    fn spotlight_hotkey_conflict_warning_shifts_layout_only_when_active() -> Result<()> {
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            enable_spotlight: true,
            language: "en".into(),
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::Spotlight);
        let mut view = SettingsView::new(96)?;
        view.draw(&editor)?;
        let normal = view.image.clone();
        let normal_scroll = view.max_scroll;
        editor.notices.hotkeys.spotlight_conflict = true;
        view.draw(&editor)?;
        assert!(view.image != normal);
        assert!(view.max_scroll > normal_scroll);
        editor.data.enable_spotlight = false;
        view.draw(&editor)?;
        assert!((view.max_scroll - normal_scroll).abs() < 0.01);
        Ok(())
    }

    #[test]
    fn notch_color_error_renders_only_when_invalid_and_tab_label_toggles_visibility() -> Result<()>
    {
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            enable_notch_border: true,
            language: "en".into(),
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::Appearance);
        let mut view = SettingsView::new(96)?;
        view.draw(&editor)?;
        let clean = view.max_scroll;
        editor.input.notch_invalid[0] = true;
        view.draw(&editor)?;
        assert!(view.max_scroll > clean);
        editor.input.notch_invalid[0] = false;
        editor.scroll = 1100.0;
        view.draw(&editor)?;
        assert!((view.max_scroll - clean).abs() < 0.01);
        let (rect, _) = view
            .hits
            .iter()
            .find(|(_, action)| matches!(action, Action::Tab(1)))
            .copied()
            .ok_or("missing clipboard tab toggle")?;
        assert!(rect[2] > 200.0);
        assert!(matches!(
            view.hit((400.0, rect[1] + rect[3] * 0.5)),
            Some((_, Action::Tab(1)))
        ));
        Ok(())
    }

    #[test]
    fn translation_download_renders_progress_bar_without_shifting_idle_layout() -> Result<()> {
        use crate::translation_models::Operation;
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            enable_live_translation: true,
            language: "en".into(),
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::Translation);
        let mut view = SettingsView::new(96)?;
        view.draw(&editor)?;
        let idle = view.max_scroll;
        editor.model.operation = Some(Operation::Download);
        editor.model.percent = 45;
        view.draw(&editor)?;
        assert!(view.max_scroll > idle);
        editor.model.operation = None;
        view.draw(&editor)?;
        assert!((view.max_scroll - idle).abs() < 0.01);
        Ok(())
    }

    #[test]
    fn search_jump_onto_different_section_activates_page_turn_while_fresh_draw_snaps() -> Result<()>
    {
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::Behavior);
        let mut view = SettingsView::new(120)?;
        view.draw(&editor)?;
        assert!(!view.turning_page() && !view.navigation.moving());
        assert_eq!(view.navigation.selected, Section::Behavior);
        editor.section = Section::System;
        view.draw(&editor)?;
        assert!(!view.turning_page() && !view.navigation.moving());
        view.apply_search(&mut editor, "bluetooth".into())?;
        view.draw(&editor)?;
        view.advance_page(&editor, 2.0)?;
        assert!(!view.turning_page());
        editor.section = Section::Privacy;
        view.clear_search(&mut editor)?;
        view.draw(&editor)?;
        assert!(view.turning_page() && view.navigation.moving());
        assert_eq!(view.navigation.selected, Section::Privacy);
        view.reduced_motion = true;
        editor.section = Section::Updates;
        view.draw(&editor)?;
        assert!(!view.turning_page() && !view.navigation.moving());
        Ok(())
    }

    #[test]
    fn ime_caret_point_tracks_search_and_entry_in_ltr_and_rtl() -> Result<()> {
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            enable_weather: true,
            manual_city: "Tokyo".into(),
            language: "en".into(),
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::System);
        let mut view = SettingsView::new(96)?;
        view.draw(&editor)?;
        assert!(view.ime_caret_point(&editor)?.is_none());
        editor.edit(Action::Search, 0.0);
        let start = view
            .ime_caret_point(&editor)?
            .ok_or("missing search caret")?;
        editor.type_search("abc");
        let after = view
            .ime_caret_point(&editor)?
            .ok_or("missing typed caret")?;
        assert!(after.0 > start.0 && (after.1 - 46.0).abs() < 0.01);
        editor.edit(Action::Focus(crate::settings_editor::Entry::City), 0.0);
        let ltr = view.ime_caret_point(&editor)?.ok_or("missing city caret")?;
        editor.data.language = "ar".into();
        view.draw(&editor)?;
        view.focus_matching(&mut editor, |a| {
            matches!(a, Action::Focus(crate::settings_editor::Entry::City))
        })?;
        let rtl = view.ime_caret_point(&editor)?.ok_or("missing rtl caret")?;
        assert!(view.rtl && (ltr.0 + rtl.0 - SettingsView::WIDTH).abs() < 1.0);
        Ok(())
    }

    #[test]
    fn history_pointer_maps_rtl_coordinates_without_double_mirroring() -> Result<()> {
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            language: "ar".into(),
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::Updates);
        let mut view = SettingsView::new(96)?;
        view.reduced_motion = true;
        view.draw(&editor)?;
        assert!(view.rtl);
        view.show_history(&mut editor, false)?;
        view.draw(&editor)?;
        let back_logical = (835.0, 110.0);
        assert_eq!(
            view.history_hit(back_logical),
            Some(crate::changelog::Hit::Back)
        );
        assert!(view.history_pointer(Some(back_logical), Some(&crate::changelog::Hit::Back)));
        let pane = view.history.as_ref().ok_or("missing history")?;
        assert_eq!(pane.history.hover, Some(crate::changelog::Hit::Back));
        assert_eq!(pane.history.pressed, Some(crate::changelog::Hit::Back));
        Ok(())
    }

    #[test]
    fn sidebar_discord_tooltip_hits_only_sidebar_cta() -> Result<()> {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        editor.notices.discord_visible = true;
        let mut view = SettingsView::new(96)?;
        view.reduced_motion = true;
        view.draw(&editor)?;
        let tip = view
            .sidebar_discord_tooltip((110.0, 598.0))
            .ok_or("missing sidebar discord tooltip")?;
        assert_eq!(tip.1, view.locale.get("settings.discordBanner.join"));
        assert!(view.sidebar_discord_tooltip((400.0, 598.0)).is_none());
        Ok(())
    }

    #[test]
    fn tab_resolves_active_search_and_enters_changelog_from_edges() -> Result<()> {
        use crate::changelog::Hit;
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            language: "en".into(),
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::Updates);
        let mut view = SettingsView::new(96)?;
        view.reduced_motion = true;
        editor.edit(Action::Search, 0.0);
        editor.input.keyboard_focus = None;
        view.draw(&editor)?;
        let after_search = view.next_focus(&mut editor, false)?.ok_or("missing stop")?;
        assert!(!matches!(
            view.focus_hit(after_search),
            Some(Action::Search)
        ));

        view.show_history(&mut editor, false)?;
        let releases = vnotch_core::updater::parse_github_releases_json(
            br#"[{"tag_name":"v3.0.0","body":"[Notes](https://example.org)"}]"#,
        )?;
        let pane = view.history.as_mut().ok_or("missing history")?;
        pane.history.merge(releases, (1, false), &view.locale);
        view.draw(&editor)?;
        assert_eq!(view.history_focused_hit(), Some(Hit::Back));
        editor.input.keyboard_focus = view
            .hits
            .iter()
            .find_map(|&(r, a)| matches!(a, Action::Search).then_some(r));
        assert!(view.next_focus(&mut editor, true)?.is_none());
        assert_eq!(
            view.history_focused_hit(),
            Some(Hit::Link("https://example.org".into()))
        );
        Ok(())
    }

    #[test]
    fn idle_widget_options_maintain_uniform_vertical_spacing() -> Result<()> {
        use crate::settings_editor::{Choice, Slider};
        let mut editor = Editor::new(
            &NotchSettings {
                idle_widget: "time".into(),
                ..NotchSettings::default()
            },
            Section::Appearance,
        );
        editor.scroll = 1728.0;
        let mut view = SettingsView::new(96)?;
        view.reduced_motion = true;
        view.draw(&editor)?;
        let idx = view
            .hits
            .iter()
            .position(|(_, a)| matches!(a, Action::Select(Choice::Idle, 0)))
            .ok_or("missing idle segment")?;
        let combo = view.hits[idx].0;
        for i in 0..4 {
            let (cell, action) = view.hits[idx + i];
            assert!(matches!(action,Action::Select(Choice::Idle,index) if index==i));
            assert!((cell[0] - combo[0] - crate::canvas::layout_count(i) * combo[2]).abs() < 0.01);
            assert_eq!(cell[1..], combo[1..]);
        }
        let toggles: Vec<f64> = view.hits[idx + 1..]
            .iter()
            .filter_map(|(r, a)| matches!(a, Action::Toggle(_)).then_some(r[1] + r[3] * 0.5))
            .take(3)
            .collect();
        let slider = view
            .hits
            .iter()
            .find_map(|&(r, a)| matches!(a, Action::Slider(Slider::IdleOpacity)).then_some(r))
            .ok_or("missing idle opacity slider")?;
        assert!((toggles[0] - (combo[1] + combo[3]) - 32.0).abs() < 1e-6);
        assert!((toggles[1] - toggles[0] - 44.0).abs() < 1e-6);
        assert!((toggles[2] - toggles[1] - 44.0).abs() < 1e-6);
        assert!((slider[1] - toggles[2] - 58.0).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn child_tree_connectors_paint_horizontal_elbows_across_sections() -> Result<()> {
        let data = NotchSettings {
            enable_ai_usage_monitoring: true,
            enable_dynamic_island_mode: true,
            auto_animation_fps: false,
            enable_live_translation: true,
            ..NotchSettings::default()
        };
        let mut view = SettingsView::new(96)?;
        view.reduced_motion = true;
        for (section, scroll) in [
            (Section::AiUsage, 0.0),
            (Section::AiUsage, 520.0),
            (Section::Appearance, 420.0),
            (Section::Performance, 420.0),
        ] {
            let mut editor = Editor::new(&data, section);
            editor.scroll = scroll;
            view.draw(&editor)?;
            let has_elbow = (110..660).any(|row| {
                let p = view.image.get_pixel(272, row).0;
                p[0] >= 70 && p[0] == p[1] && p[1] == p[2]
            });
            assert!(has_elbow, "missing tree elbow on {section:?}@{scroll}");
        }
        Ok(())
    }
}

struct Popup {
    state: Dropdown,
    surface: dropdown::Surface,
    items: Vec<String>,
    anchor: Rect,
}

#[derive(Default)]
struct DropdownOverlay {
    text: Option<TextMenu>,
    active: Option<Popup>,
    closing: Option<Popup>,
    main_thumb: dropdown::ThumbState,
    from_keyboard: bool,
}

impl SettingsView {
    pub(crate) fn open_text_menu(&mut self, point: (f64, f64), items: [(usize, String, bool); 8]) {
        let local = self.entrance_point(point).unwrap_or(point);
        self.dropdowns.text = Some(TextMenu::new(local, items, self.reduced_motion));
    }

    pub(crate) fn text_menu(&mut self) -> Option<&mut TextMenu> {
        self.dropdowns.text.as_mut().filter(|menu| !menu.closing)
    }

    pub fn set_dropdown_from_keyboard(&mut self, from_keyboard: bool) {
        self.dropdowns.from_keyboard = from_keyboard;
    }

    fn retire_dropdown(&mut self) -> Result<()> {
        self.dropdowns.from_keyboard = false;
        if let Some(mut old) = self.dropdowns.active.take()
            && !self.reduced_motion
        {
            old.surface.begin_close(false);
            self.dropdowns.closing = Some(old);
        }
        if let Some(closing) = &mut self.dropdowns.closing {
            if closing.surface.close_finished() {
                self.dropdowns.closing = None;
            } else if closing
                .surface
                .composite_glass(&mut self.image, closing.anchor, true)?
                .is_none()
            {
                closing
                    .surface
                    .composite_faded(&mut self.image, closing.surface.close_alpha());
            }
        }
        Ok(())
    }

    fn sync_popup(
        &mut self,
        (anchor, state): (Rect, Dropdown),
        (items, rows): (Vec<String>, Vec<dropdown::RowEntry>),
    ) -> Result<()> {
        if let Some(popup) = &mut self.dropdowns.active
            && popup.state.kind == state.kind
            && popup.items.len() == items.len()
        {
            if popup.surface.scale.to_bits() != self.scale.to_bits()
                || popup.anchor.map(f64::to_bits) != anchor.map(f64::to_bits)
            {
                popup.surface.reposition(anchor, state, self.scale)?;
                popup.anchor = anchor;
            }
            popup.surface.set_rows(rows, state);
            popup.items = items;
        } else {
            let from_keyboard = std::mem::take(&mut self.dropdowns.from_keyboard);
            let mut surface = dropdown::Surface::new(anchor, state, self.scale, from_keyboard)?;
            surface.set_rows(rows, state);
            self.dropdowns.active = Some(Popup {
                state,
                surface,
                items,
                anchor,
            });
        }
        Ok(())
    }

    fn draw_dropdown(&mut self, editor: &Editor) -> Result<()> {
        let Some(state) = editor.input.dropdown else {
            return self.retire_dropdown();
        };
        let Some(&(anchor, _)) = self
            .hits
            .iter()
            .find(|(_, action)| matches!(action, Action::Dropdown(kind) if *kind == state.kind))
        else {
            return self.retire_dropdown();
        };
        self.dropdowns.closing = None;
        let (items, _) = state.kind.options(editor, &self.locale);
        let rows = dropdown::build_rows(state.kind, editor, &self.locale, &items);
        self.sync_popup((anchor, state), (items, rows))?;
        self.update_dropdown(editor, 0.0, true)?;
        Ok(())
    }

    pub fn dropdown_moving(&self) -> bool {
        self.dropdowns
            .active
            .as_ref()
            .is_some_and(|p| p.surface.moving())
    }

    pub fn closing_dropdown_moving(&self) -> bool {
        self.dropdowns.text.as_ref().is_some_and(|menu| menu.moving)
            || self
                .dropdowns
                .closing
                .as_ref()
                .is_some_and(|p| !p.surface.close_finished())
    }

    fn tick_dropdown(&mut self, seconds: f64) {
        if let Some(menu) = &mut self.dropdowns.text
            && !menu.advance(seconds, self.reduced_motion)
        {
            self.dropdowns.text = None;
        }
        if let Some(popup) = &mut self.dropdowns.active {
            popup.surface.advance(seconds, self.reduced_motion);
        }
        if let Some(closing) = &mut self.dropdowns.closing {
            closing.surface.advance(seconds, self.reduced_motion);
            if closing.surface.close_finished() {
                self.dropdowns.closing = None;
            }
        }
    }

    #[cfg(any(test, feature = "frame-compare"))]
    pub fn dropdown_frame(&self) -> Option<(&RgbaImage, [f64; 6])> {
        self.dropdowns
            .active
            .as_ref()
            .map(|p| (&p.surface.image, p.surface.pose()))
    }

    pub fn dropdown_scrollbar(&self, point: (f64, f64)) -> Option<(f64, f64)> {
        let popup = self.dropdowns.active.as_ref()?;
        popup.surface.scrollbar(point, popup.state)
    }

    pub fn dropdown_thumb_state(&mut self, point: Option<(f64, f64)>, dragging: bool) -> bool {
        let Some(popup) = &mut self.dropdowns.active else {
            return false;
        };
        let state = if dragging {
            dropdown::ThumbState::Drag
        } else if point.is_some_and(|p| popup.surface.thumb_hovered(p, popup.state)) {
            dropdown::ThumbState::Hover
        } else {
            dropdown::ThumbState::Idle
        };
        popup.surface.set_thumb_state(state)
    }

    pub fn dropdown_contains(&self, point: (f64, f64)) -> bool {
        self.dropdowns
            .active
            .as_ref()
            .is_some_and(|p| contains(p.surface.visible_bounds(), point))
    }

    pub fn update_dropdown(
        &mut self,
        editor: &Editor,
        seconds: f64,
        full: bool,
    ) -> Result<Option<Clip>> {
        let (accent, _) = self.current_accent(editor);
        let (Some(state), Some(popup)) = (editor.input.dropdown, &mut self.dropdowns.active) else {
            return Ok(None);
        };
        popup.state = state;
        let surface = &mut popup.surface;
        surface.set_glass(
            popup.anchor,
            editor.data.notch_style.eq_ignore_ascii_case("liquidglass"),
            self.reduced_motion,
        );
        surface.retarget(state, self.reduced_motion);
        if seconds > 0.0 {
            surface.advance(seconds, self.reduced_motion);
        }
        surface.render(state, &popup.items, (&mut self.font, accent))?;
        if let Some(clip) = surface.composite_glass(&mut self.image, popup.anchor, full)? {
            return Ok(Some(clip));
        }
        surface.composite(&mut self.image, full);
        Ok(Some(surface.clip))
    }

    pub(super) fn current_accent(&self, editor: &Editor) -> (Color, Color) {
        let (_, accent, strong) = swatch(editor);
        self.feedback.accent_colors((accent, strong))
    }

    pub fn set_main_thumb_state(&mut self, point: Option<(f64, f64)>, dragging: bool) -> bool {
        let state = if dragging {
            dropdown::ThumbState::Drag
        } else if point.is_some_and(|p| {
            self.hits.iter().any(|&(rect, action)| {
                matches!(action, Action::ScrollThumb(_)) && contains(rect, p)
            })
        }) {
            dropdown::ThumbState::Hover
        } else {
            dropdown::ThumbState::Idle
        };
        let changed = self.dropdowns.main_thumb != state;
        self.dropdowns.main_thumb = state;
        changed
    }

    pub fn main_scrollbar_page(&self, editor: &Editor, point: (f64, f64)) -> Option<f64> {
        if self.max_scroll <= 0.0 || point.0 < 843.0 || point.0 > 862.0 {
            return None;
        }
        let top = self.content_top(editor);
        if point.1 < top || point.1 > CONTENT_END + 14.0 {
            return None;
        }
        let viewport = CONTENT_END - top;
        let thumb = self
            .hits
            .iter()
            .find_map(|&(rect, action)| matches!(action, Action::ScrollThumb(_)).then_some(rect))?;
        if point.1 < thumb[1] {
            Some(-viewport * 0.85)
        } else if point.1 >= thumb[1] + thumb[3] {
            Some(viewport * 0.85)
        } else {
            None
        }
    }

    pub fn setting_badge_at(&self, editor: &Editor, point: (f64, f64)) -> Option<&'static str> {
        if editor.notices.unseen_settings.is_empty() {
            return None;
        }
        if let Some((rect, action)) = self.hit(point)
            && let Some(key) = self.setting_badge_for_action(rect, action)
            && editor.notices.unseen_settings.contains(key)
        {
            return Some(key);
        }
        if self.dropdowns.active.is_some()
            || !(self.content_top(editor)..=CONTENT_END).contains(&point.1)
        {
            return None;
        }
        self.feedback.badge_at(point)
    }

    pub fn setting_badge_for_action(&self, rect: Rect, action: Action) -> Option<&'static str> {
        if matches!(action, Action::Toggle(_) | Action::Slider(_)) {
            return self.feedback.badge_for_control(rect);
        }
        pages::search::badge_for_action(action)
    }
}

struct ShadowPixel {
    index: u32,
    bare: u8,
    full: u8,
}

#[derive(Clone, Copy)]
struct FrameFlags(u8);

impl Default for FrameFlags {
    fn default() -> Self {
        Self(Self::ENTERED)
    }
}

impl FrameFlags {
    const DRAWN: u8 = 1 << 0;
    const ANIMATED_SECTIONS: u8 = 1 << 1;
    const WAS_SEARCHING: u8 = 1 << 2;
    const TOP_BANNER: u8 = 1 << 3;
    const ENTERED: u8 = 1 << 4;
    const SHADOW_HOLD: u8 = 1 << 5;
    const SHADOW_DEFERRED: u8 = 1 << 6;

    fn has(self, mask: u8) -> bool {
        self.0 & mask != 0
    }

    fn set(&mut self, mask: u8, on: bool) {
        if on {
            self.0 |= mask;
        } else {
            self.0 &= !mask;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Personalization {
    Intro,
    Developer,
    Extras,
}

pub struct SettingsView {
    personalization: Option<Personalization>,
    pub image: RgbaImage,
    feedback: feedback::Feedback,
    pub navigation: sidebar::Navigation,
    dropdowns: DropdownOverlay,
    search_index: Option<pages::search::Index>,
    pending_index: Option<pages::search::PendingIndex>,
    shadow: Vec<ShadowPixel>,
    pub notice: notice::Notice,
    pub restart: notice::Prompt,
    pub discord: notice::Prompt,
    pub announcement: notice::Prompt,
    frame_flags: FrameFlags,
    entrance: Option<entrance::Entrance>,
    exit: Option<entrance::Exit>,
    turn: Option<page_turn::PageTurn>,
    history: Option<history::Pane>,
    header_icon: icon::HeaderIcon,
    shadow_progress: f64,
    shadow_opacity: f64,
    pub reduced_motion: bool,
    pub caret_visible: bool,
    pub rtl: bool,
    pub scale: f64,
    pub max_scroll: f64,
    card_height: f64,
    pub locale: LocaleService,
    font: Font,
    icons: LazySettingsIcons,
    update_icons: LazyUpdateIcons,
    qr: Option<SharedQr>,
    background: RgbaImage,
    hits: Vec<(Rect, Action)>,
    content_hits: (usize, Vec<Rect>),
}

impl SettingsView {
    pub(crate) const PANEL_WIDTH: f64 = 516.0;
    pub(crate) const PANEL_HEIGHT: f64 = 308.0;
    pub const WIDTH: f64 = 880.0;
    pub const HEIGHT: f64 = 710.4;

    fn image_size(scale: f64) -> Result<(u32, u32)> {
        let w = u32::try_from(round_to_i32_ties_even(Self::WIDTH * scale))?;
        let h = u32::try_from(round_to_i32_ties_even(Self::HEIGHT * scale))?;
        Ok((w, h))
    }

    pub fn new(dpi: u32) -> Result<Self> {
        let scale = f64::from(dpi) / 96.0;
        let (w, h) = Self::image_size(scale)?;
        let (background, shadow) = shell_background(w, h, scale, (Self::WIDTH, Self::HEIGHT));
        Self::from_shell(dpi, scale, (background, shadow))
    }
    pub(crate) fn personalization(dpi: u32, page: Personalization) -> Result<Self> {
        let scale = f64::from(dpi) / 96.0;
        let size = (Self::PANEL_WIDTH, Self::PANEL_HEIGHT);
        let w = u32::try_from(round_to_i32_ties_even(size.0 * scale))?;
        let h = u32::try_from(round_to_i32_ties_even(size.1 * scale))?;
        let mut view = Self::from_shell(dpi, scale, shell_background(w, h, scale, size))?;
        view.personalization = Some(page);
        Ok(view)
    }

    fn from_shell(
        dpi: u32,
        scale: f64,
        (background, shadow): (RgbaImage, Vec<ShadowPixel>),
    ) -> Result<Self> {
        Ok(Self {
            personalization: None,
            image: RgbaImage::new(background.width(), background.height()),
            feedback: feedback::Feedback::default(),
            navigation: sidebar::Navigation::new(Section::Appearance),
            dropdowns: DropdownOverlay::default(),
            search_index: None,
            pending_index: None,
            shadow,
            notice: notice::Notice::default(),
            restart: notice::Prompt::default(),
            discord: notice::Prompt::discord(),
            announcement: notice::Prompt::default(),
            entrance: None,
            exit: None,
            turn: None,
            history: None,
            header_icon: icon::HeaderIcon::new()?,
            frame_flags: FrameFlags::default(),
            shadow_progress: 1.0,
            shadow_opacity: 1.0,
            reduced_motion: false,
            caret_visible: true,
            rtl: false,
            scale,
            qr: None,
            max_scroll: 0.0,
            card_height: CONTENT_END,
            locale: LocaleService::new(&[]),
            font: Font::display(dpi, Weight::Bold)?,
            icons: LazySettingsIcons,
            update_icons: LazyUpdateIcons,
            background,
            hits: Vec::new(),
            content_hits: (0, Vec::new()),
        })
    }

    fn entered(&self) -> bool {
        self.frame_flags.has(FrameFlags::ENTERED)
    }

    pub fn resume_motion(&mut self, previous: &mut Self) {
        self.feedback = std::mem::take(&mut previous.feedback);
        std::mem::swap(&mut self.navigation, &mut previous.navigation);
        std::mem::swap(&mut self.locale, &mut previous.locale);
        self.search_index = previous.search_index.take();
        self.pending_index = previous.pending_index.take();
        self.frame_flags = previous.frame_flags;
        self.entrance = previous.entrance.take();
        self.exit = previous.exit.take();
        self.turn = previous.turn.take();
        self.history = previous.history.take();
        std::mem::swap(&mut self.header_icon, &mut previous.header_icon);
        self.notice = std::mem::take(&mut previous.notice);
        self.restart = std::mem::take(&mut previous.restart);
        self.discord = std::mem::take(&mut previous.discord);
        self.announcement = std::mem::take(&mut previous.announcement);
        self.shadow_progress = previous.shadow_progress;
        self.reduced_motion = previous.reduced_motion;
        self.caret_visible = previous.caret_visible;
        self.dropdowns = std::mem::take(&mut previous.dropdowns);
        if self.exit.is_some() {
            self.detach_shadow();
            self.compose_exit();
        }
    }

    fn enable_animated_sections(&mut self) {
        self.frame_flags.set(FrameFlags::ANIMATED_SECTIONS, true);
    }

    fn has_top_banner(&self) -> bool {
        self.frame_flags.has(FrameFlags::TOP_BANNER)
    }

    fn prompt_banner_top(&self) -> Option<f64> {
        self.hits
            .iter()
            .filter_map(|(rect, action)| {
                matches!(action, Action::PromptBackground).then_some(rect[1])
            })
            .reduce(f64::min)
    }

    fn detach_shadow(&mut self) {
        self.shadow_progress = 1.0;
        if byte(255.0 * self.shadow_opacity) == 0 {
            self.shadow_opacity = 0.0;
            return;
        }
        self.shadow_opacity = 0.0;
        let pixels = self.image.as_mut();
        let background = self.background.as_mut();
        for sample in &self.shadow {
            let offset = sample.index as usize * 4 + 3;
            background[offset] = sample.bare;
            pixels[offset] = sample.bare;
        }
    }

    pub fn prepare_search(&mut self, editor: &Editor) -> std::io::Result<()> {
        if self.pending_index.is_none() && self.search_index.is_none() {
            self.pending_index = Some(pages::search::Index::prepare(
                self.locale.current_language(),
                editor.data.battery_device_id.clone(),
            )?);
        }
        Ok(())
    }

    fn accept_search(&mut self, (locale, index): (LocaleService, pages::search::Index)) {
        if self.search_index.is_none()
            && locale.current_language() == self.locale.current_language()
        {
            self.locale = locale;
            self.search_index = Some(index);
        }
    }

    pub fn waiting_for_search(&mut self) -> bool {
        let Some(pending) = &self.pending_index else {
            return false;
        };
        match pending.try_recv() {
            Ok(ready) => self.accept_search(ready),
            Err(crossbeam_channel::TryRecvError::Disconnected) => {
                crate::media::report(format_args!("Settings search worker disconnected"));
            }
            Err(crossbeam_channel::TryRecvError::Empty) => return true,
        }
        self.pending_index = None;
        false
    }

    pub fn begin_entrance(&mut self) {
        self.frame_flags.set(FrameFlags::ENTERED, false);
        self.frame_flags.set(FrameFlags::SHADOW_HOLD, false);
        self.frame_flags.set(FrameFlags::SHADOW_DEFERRED, false);
        self.notice = notice::Notice::default();
        self.shadow_progress = 0.0;
    }

    pub(super) fn snap_entrance(&mut self) {
        self.frame_flags.set(FrameFlags::ENTERED, true);
        self.frame_flags.set(FrameFlags::SHADOW_HOLD, false);
        self.frame_flags.set(FrameFlags::SHADOW_DEFERRED, false);
        self.notice = notice::Notice::default();
        self.shadow_progress = 1.0;
        self.advance_shadow(0.0, true);
    }

    pub fn set_shadow_hold(&mut self, held: bool) {
        self.frame_flags.set(FrameFlags::SHADOW_HOLD, held);
        if !held {
            self.frame_flags.set(FrameFlags::SHADOW_DEFERRED, false);
        }
    }

    pub fn complete_entrance(&mut self, show_notice: bool) {
        self.frame_flags.set(FrameFlags::ENTERED, true);
        if self.reduced_motion {
            self.frame_flags.set(FrameFlags::SHADOW_DEFERRED, false);
            self.shadow_progress = 1.0;
            self.notice = notice::Notice::default();
            return;
        }
        if self.frame_flags.has(FrameFlags::SHADOW_HOLD) && self.shadow_progress <= 0.0 {
            self.frame_flags.set(FrameFlags::SHADOW_DEFERRED, true);
        }
        if show_notice {
            self.notice.show();
        }
    }

    pub fn shadow_moving(&self) -> bool {
        self.entered()
            && !self.closing()
            && !self.frame_flags.has(FrameFlags::SHADOW_DEFERRED)
            && self.shadow_progress < 1.0
    }

    pub fn sidebar_discord_tooltip(&self, point: (f64, f64)) -> Option<(Rect, String)> {
        const RECT: Rect = [39.0, 580.4, 154.0, 38.0];
        (contains(RECT, point)
            && matches!(
                self.hit(point),
                Some((r, Action::Discord(true))) if crate::canvas::same_rect(r, RECT)
            ))
        .then(|| (RECT, self.locale.get("settings.discordBanner.join")))
    }

    pub fn advance_shadow(&mut self, seconds: f64, enabled: bool) -> bool {
        self.shadow_progress = (self.shadow_progress + seconds / 0.180).clamp(0.0, 1.0);
        let previous = byte(255.0 * self.shadow_opacity);
        self.shadow_opacity = if enabled {
            crate::motion::exponential(self.shadow_progress, 6.0)
        } else {
            0.0
        };
        let opacity = byte(255.0 * self.shadow_opacity);
        if opacity == previous {
            return false;
        }
        let pixels = self.image.as_mut();
        let background = self.background.as_mut();
        for sample in &self.shadow {
            let offset = sample.index as usize * 4 + 3;
            let value = (u16::from(sample.bare) * u16::from(255 - opacity)
                + u16::from(sample.full) * u16::from(opacity)
                + 127)
                / 255;
            background[offset] = value.to_le_bytes()[0];
            pixels[offset] = background[offset];
        }
        true
    }

    #[cfg(test)]
    pub fn find_hit(&self, mut pred: impl FnMut(Action) -> bool) -> Option<(Rect, Action)> {
        self.hits
            .iter()
            .rev()
            .find(|&&(rect, action)| rect[2] > 0.0 && rect[3] > 0.0 && pred(action))
            .copied()
    }

    pub fn hit(&self, p: (f64, f64)) -> Option<(Rect, Action)> {
        if let Some(popup) = &self.dropdowns.active {
            return popup.surface.hit(p, popup.state);
        }
        if p.0 >= 225.0 && (90.0..180.0).contains(&p.1) && self.notice.moving() {
            return self.notice_hit(p);
        }
        self.hits
            .iter()
            .rev()
            .find(|(rect, _)| contains(*rect, p))
            .copied()
    }

    pub fn search_position(&mut self, editor: &Editor, x: f64) -> Result<usize> {
        let line = SearchLine::new(&mut self.font, self.scale, editor)?;
        if line.text.is_empty() {
            return Ok(line.start);
        }
        let mut previous = 0.0;
        let mut units = 0;
        for (end, width) in self.font.clusters(line.text, 12.5)? {
            if x < line.x + f64::midpoint(previous, width) {
                break;
            }
            previous = width;
            units = end;
        }
        let mut offset = line.start;
        for ch in line.text.chars() {
            if units < ch.len_utf16() {
                break;
            }
            units -= ch.len_utf16();
            offset += ch.len_utf8();
        }
        Ok(offset)
    }

    pub fn entry_position(
        &mut self,
        editor: &Editor,
        field: crate::settings_editor::Entry,
        (rect, x): (Rect, f64),
    ) -> Result<usize> {
        let line = EntryLine::new(&mut self.font, editor, field, rect)?;
        let mut position = line.start;
        let mut previous = 0.0;
        for (end, width) in line.edges {
            if x < line.x + f64::midpoint(previous, width) {
                break;
            }
            previous = width;
            position = end;
        }
        Ok(position)
    }

    pub fn priority_row(&self, list: crate::settings_editor::List, index: usize) -> Option<Rect> {
        self.hits.iter().find_map(|&(rect, action)| {
            matches!(action, Action::Priority(kind, i) if kind == list && i == index)
                .then_some(rect)
        })
    }

    pub fn lyrics_row(&self, index: usize) -> Option<Rect> {
        self.priority_row(crate::settings_editor::List::Lyrics, index)
    }

    pub fn lyrics_focused(&self, editor: &Editor) -> bool {
        editor.input.keyboard_focus.is_some_and(|focus| {
            self.hits.iter().any(|(rect, action)| {
                crate::canvas::same_rect(*rect, focus)
                    && matches!(
                        action,
                        Action::Priority(crate::settings_editor::List::Lyrics, _)
                    )
            })
        })
    }

    pub fn focus_hit(&self, rect: Rect) -> Option<Action> {
        let [x, y, w, h] = rect;
        if w <= 0.0 || h <= 0.0 {
            return None;
        }
        let (actual, action) = self.hit((x + w / 2.0, y + h / 2.0))?;
        if !crate::canvas::same_rect(actual, rect)
            || matches!(action, Action::PromptBackground | Action::ScrollThumb(_))
        {
            return None;
        }
        Some(action)
    }

    pub fn content_rect(&self, matches: impl Fn(Action) -> bool) -> Option<Rect> {
        self.content_hits
            .1
            .iter()
            .enumerate()
            .find_map(|(i, rect)| {
                let (_, action) = self.hits.get(self.content_hits.0 + i)?;
                matches(*action).then_some(*rect)
            })
    }

    pub fn focus_matching(
        &mut self,
        editor: &mut Editor,
        matches: impl Fn(Action) -> bool,
    ) -> Result<Option<Rect>> {
        let Some(index) = self.hits.iter().position(|&(_, action)| matches(action)) else {
            return Ok(None);
        };
        let top = self.content_top(editor);
        self.scroll_focus(editor, index, top)?;
        Ok(self
            .hits
            .iter()
            .find_map(|&(rect, action)| (matches(action) && rect[3] > 0.0).then_some(rect)))
    }

    fn scroll_focus(&mut self, editor: &mut Editor, index: usize, top: f64) -> Result<()> {
        if let Some(&[_, y, _, h]) = index
            .checked_sub(self.content_hits.0)
            .and_then(|i| self.content_hits.1.get(i))
            && (y < top || y + h > CONTENT_END)
        {
            let delta = if y < top {
                y - top - 8.0
            } else {
                y + h - CONTENT_END + 8.0
            };
            editor.stop_scroll();
            editor.scroll = (editor.scroll + delta).clamp(0.0, self.max_scroll);
            self.draw(editor)?;
        }
        Ok(())
    }

    pub fn active_text_rect(&self, editor: &Editor) -> Option<Rect> {
        if editor.input.search {
            return self
                .hits
                .iter()
                .find_map(|&(r, a)| matches!(a, Action::Search).then_some(r));
        }
        let field = editor.input.entry?;
        self.hits
            .iter()
            .rev()
            .find_map(|&(r, a)| (a.entry() == Some(field)).then_some(r))
    }

    pub fn ime_caret_point(&mut self, editor: &Editor) -> Result<Option<(f64, f64)>> {
        let logical = if editor.input.search {
            let line = SearchLine::new(&mut self.font, self.scale, editor)?;
            (line.caret.clamp(64.0, line.right), 46.0)
        } else if let Some(field) = editor.input.entry {
            let Some(rect) = editor
                .input
                .keyboard_focus
                .filter(|&r| self.focus_hit(r).and_then(Action::entry) == Some(field))
                .or_else(|| self.active_text_rect(editor))
            else {
                return Ok(None);
            };
            let line = EntryLine::new(&mut self.font, editor, field, rect)?;
            (
                line.edge(editor.entry_caret()).clamp(line.left, line.right),
                line.y - 8.0,
            )
        } else {
            return Ok(None);
        };
        let x = if self.rtl {
            f64::from(self.image.width()) / self.scale - logical.0
        } else {
            logical.0
        };
        Ok(Some((x, logical.1)))
    }

    fn enter_history_focus(&mut self, reverse: bool) -> bool {
        self.clear_history_focus();
        self.focus_history(reverse)
    }

    fn focus_start(&mut self, current: Option<Rect>, reverse: bool) -> Option<usize> {
        let history = self.history_open();
        let count = self.hits.len() + usize::from(history);
        if history && current.is_none() {
            if self.focus_history(reverse) {
                return None;
            }
            return Some(self.hits.len());
        }
        Some(
            self.hits
                .iter()
                .position(|(r, _)| Some(*r) == current)
                .unwrap_or(if reverse { 0 } else { count.saturating_sub(1) }),
        )
    }

    pub fn next_focus(&mut self, editor: &mut Editor, reverse: bool) -> Result<Option<Rect>> {
        let current = self
            .dropdowns
            .active
            .take()
            .map(|p| p.anchor)
            .or(editor.input.keyboard_focus)
            .or_else(|| self.active_text_rect(editor));
        editor.input.dropdown = None;
        let history = self.history_open();
        let count = self.hits.len() + usize::from(history);
        let Some(start) = self.focus_start(current, reverse) else {
            return Ok(None);
        };
        let top = self.content_top(editor);
        for distance in 1..=count {
            let step = if reverse { count - distance } else { distance };
            let index = (start + step) % count;
            if history && index == self.hits.len() && self.enter_history_focus(reverse) {
                return Ok(None);
            }
            let Some(&(rect, action)) = self.hits.get(index) else {
                continue;
            };
            if matches!(action, Action::ScrollThumb(_) | Action::PromptBackground) {
                continue;
            }
            self.scroll_focus(editor, index, top)?;
            let candidate = self.hits.get(index).map_or(rect, |hit| hit.0);
            if self.focus_hit(candidate).is_some() {
                return Ok(Some(candidate));
            }
        }
        Ok(None)
    }

    pub fn viewport_height(&self, editor: &Editor) -> f64 {
        CONTENT_END - self.content_top(editor)
    }

    pub fn draw(&mut self, editor: &Editor) -> Result<()> {
        self.feedback.sync(editor, self.reduced_motion);
        self.draw_frame(editor)?;
        if self.refresh_hover() {
            self.draw_frame(editor)?;
        }
        Ok(())
    }

    fn measure_card(&mut self, editor: &Editor) -> Result<()> {
        if matches!(
            editor.section,
            Section::Translation
                | Section::Appearance
                | Section::Behavior
                | Section::ControlCenter
                | Section::AiUsage
                | Section::Donating
                | Section::FileTray
                | Section::Updates
        ) && !editor.searching()
            && !self.history_open()
        {
            let measured = self.max_scroll + self.viewport_height(editor);
            if (measured - self.card_height).abs() > 0.01 {
                let trailing = pages::bottom_space(editor.section);
                let bottom = self.card_height.min(measured) - trailing - pages::CARD_RADIUS;
                self.card_height = measured;
                if bottom < editor.scroll + self.viewport_height(editor) + 1.0 / self.scale {
                    self.draw_page(editor)?;
                }
            }
        }
        Ok(())
    }

    fn sync_prompts(&mut self, editor: &Editor) -> Result<()> {
        self.restart.sync(editor.notices.restart_visible);
        self.discord
            .sync(self.entered() && editor.notices.discord_visible);
        self.announcement
            .sync(self.entered() && editor.current_announcement().is_some());
        if self.reduced_motion {
            self.restart.advance(1.0);
            self.discord.advance(1.0);
            self.announcement.advance(1.0);
        }
        if self.restart.visible() || self.discord.visible() || self.announcement.visible() {
            self.draw_prompts(editor)?;
        }
        Ok(())
    }

    fn draw_focus(&mut self, editor: &Editor, follow_lyrics: bool) {
        let focus = if follow_lyrics {
            self.lyrics_row(editor.provider)
        } else {
            editor.input.keyboard_focus
        };
        if let Some(rect) = focus
            && let Some(action) = self.focus_hit(rect)
            && action.update_icon().is_none()
            && !self.feedback.bound(rect)
            && editor.input.dropdown.is_none()
        {
            let [x, y, w, h] = rect;
            let (_, strong) = self.current_accent(editor);
            let mut canvas = crate::dialogs::canvas(&mut self.image, &mut self.font, self.scale);
            for edge in [
                [x, y, w, 1.0],
                [x, y + h - 1.0, w, 1.0],
                [x, y, 1.0, h],
                [x + w - 1.0, y, 1.0, h],
            ] {
                canvas.fill(edge, 0.0, strong);
            }
        }
    }

    fn sync_section(&mut self, editor: &Editor) -> Result<()> {
        if self.reduced_motion {
            self.turn = None;
            self.header_icon.finish();
            self.navigation.select(editor.section, true);
            return Ok(());
        }
        if self.navigation.selected == editor.section {
            return Ok(());
        }
        let drawn = self.frame_flags.has(FrameFlags::DRAWN);
        let animated = self.frame_flags.has(FrameFlags::ANIMATED_SECTIONS);
        let from_search = self.frame_flags.has(FrameFlags::WAS_SEARCHING);
        if drawn && (animated || from_search) {
            let fresh_turn = self.turning_page() && self.page_pose()[1] < 0.5;
            if fresh_turn && from_search && !editor.searching() {
                self.navigation.select(editor.section, false);
            } else {
                self.select_page(editor, editor.section)?;
            }
        } else {
            self.turn = None;
            self.header_icon.finish();
            self.navigation.select(editor.section, true);
        }
        Ok(())
    }

    fn draw_frame(&mut self, editor: &Editor) -> Result<()> {
        let follow_lyrics = self.lyrics_focused(editor);
        self.advance_shadow(0.0, editor.data.enable_shadow && !self.closing());
        if self.personalization.is_some() {
            self.draw_page(editor)?;
            self.compose_entrance();
            return Ok(());
        }
        self.sync_section(editor)?;
        self.draw_page(editor)?;
        self.measure_card(editor)?;
        self.draw_history(editor)?;
        self.sync_prompts(editor)?;
        self.draw_navigation(editor)?;
        self.draw_focus(editor, follow_lyrics);
        self.draw_dropdown(editor)?;
        if self
            .dropdowns
            .text
            .as_ref()
            .is_some_and(|menu| menu.closing && !menu.moving)
        {
            self.dropdowns.text = None;
        }
        if let Some(menu) = &self.dropdowns.text {
            let (accent, _) = self.current_accent(editor);
            menu.draw(
                crate::dialogs::canvas(&mut self.image, &mut self.font, self.scale),
                accent,
            )?;
        }
        if self.closing() {
            self.compose_exit();
        } else {
            self.compose_entrance();
        }
        self.frame_flags.set(FrameFlags::DRAWN, true);
        self.frame_flags
            .set(FrameFlags::WAS_SEARCHING, editor.searching());
        Ok(())
    }

    pub fn nav_clip(&self) -> Clip {
        let px = |value: f64| round_to_i32_ties_even(value * self.scale).unsigned_abs();
        Clip {
            left: px(28.0),
            top: px(92.0),
            right: px(204.0),
            bottom: px(532.0),
        }
    }

    pub fn draw_navigation(&mut self, editor: &Editor) -> Result<()> {
        let clip = self.nav_clip();
        let stride = self.image.width() as usize;
        let data = self.image.as_mut();
        for y in clip.top..clip.bottom {
            let row = y as usize * stride;
            let range = (row + clip.left as usize) * 4..(row + clip.right as usize) * 4;
            data[range.clone()].copy_from_slice(&self.background.as_raw()[range]);
        }
        let (accent, _) = self.current_accent(editor);
        let mut canvas = Canvas {
            font: &mut self.font,
            target: Target {
                clip,
                image: &mut self.image,
                origin: (0.0, 0.0),
                scale: self.scale,
                opacity: 1.0,
            },
        };
        let icons = settings_icons()?;
        self.navigation.draw(
            &mut canvas,
            (icons, &self.locale),
            (
                accent,
                editor.searching(),
                self.entrance.as_ref(),
                &self.feedback,
            ),
        )
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Bind borrowed drawing resources to the current frame"
    )]
    fn draw_page(&mut self, editor: &Editor) -> Result<()> {
        let top = self.content_top(editor);
        self.frame_flags.set(FrameFlags::TOP_BANNER, top > 100.0);
        let showing_history = self.history_open();
        self.image.copy_from_slice(&self.background);
        self.hits.clear();
        self.content_hits.1.clear();
        if !self.feedback.fading_out_locale()
            && self.locale.current_language() != editor.data.language
        {
            self.locale.set_language(&editor.data.language);
            self.search_index = None;
            self.pending_index = None;
        }
        self.waiting_for_search();
        let rtl = vnotch_core::i18n::is_rtl_culture(&self.locale.current_culture());
        if self.rtl != rtl {
            self.rtl = rtl;
            self.font.set_mirrored_parent(rtl);
            if self.qr.is_some() {
                self.qr = Some(SharedQr(donate_qr(rtl)?));
            }
        }
        if editor.searching() && !showing_history {
            pages::search::Index::refresh(&mut self.search_index, editor, &self.locale);
        }
        let clip = Clip {
            left: 0,
            top: 0,
            right: self.image.width(),
            bottom: self.image.height(),
        };
        let (accent, strong) = self.current_accent(editor);
        let main_thumb_state = self.dropdowns.main_thumb;
        let canvas = Canvas {
            font: &mut self.font,
            target: Target {
                clip,
                image: &mut self.image,
                origin: (0.0, 0.0),
                scale: self.scale,
                opacity: 1.0,
            },
        };
        if editor.section == Section::Donating && !editor.searching() {
            if self.qr.is_none() {
                self.qr = Some(SharedQr(donate_qr(self.rtl)?));
            }
        } else if self.turn.is_none() {
            self.qr = None;
        }
        let icons = settings_icons()?;
        let update_icons = update_icons()?;
        self.feedback.begin(
            editor
                .input
                .keyboard_focus
                .filter(|_| editor.input.dropdown.is_none()),
            self.reduced_motion,
        );
        let mut ui = Ui {
            feedback: &mut self.feedback,
            control_right: 805.2,
            card_fill: pages::card_color(),
            qr: self.qr.as_ref(),
            canvas,
            icons,
            update_icons,
            editor,
            locale: &self.locale,
            hits: &mut self.hits,
            accent,
            strong,
            top,
            card_height: self.card_height,
            turn: None,
            caret_visible: self.caret_visible,
            main_thumb_state,
        };
        if let Some(page) = self.personalization {
            ui.top = 0.0;
            ui.turn = self.turn.as_mut();
            if let Some(turn) = &mut ui.turn {
                turn.begin_frame();
            }
            ui.personalization(page)?;
            if let Some(turn) = &mut ui.turn {
                turn.paint_wave(&mut ui.canvas.target);
            }
            if let Some(turn) = &mut ui.turn && turn.finish_frame()? {
                return self.draw_page(editor);
            }
            return Ok(());
        }
        ui.chrome(self.turn.as_ref(), &self.header_icon)?;
        ui.turn = self.turn.as_mut();
        if !showing_history {
            self.content_hits.0 = ui.hits.len();
            self.max_scroll = ui.content(self.search_index.as_ref())?;
            for (rect, action) in &mut ui.hits[self.content_hits.0..] {
                if matches!(action, Action::ScrollThumb(_)) {
                    break;
                }
                self.content_hits.1.push(*rect);
                let bottom = (rect[1] + rect[3]).min(CONTENT_END);
                rect[1] = rect[1].max(top);
                rect[3] = (bottom - rect[1]).max(0.0);
            }
        }
        if let Some(turn) = &mut ui.turn
            && turn.finish_frame()?
        {
            self.draw_page(editor)?;
            return Ok(());
        }
        if self.notice.moving() {
            self.prepare_notice();
        }
        Ok(())
    }
}

fn swatch(editor: &Editor) -> (&'static str, Color, Color) {
    accent_swatch(&editor.data.accent_color)
}

fn accent_swatch(name: &str) -> (&'static str, Color, Color) {
    SWATCHES
        .iter()
        .find(|s| s.0 == name)
        .copied()
        .unwrap_or(SWATCHES[0])
}

pub fn dialog_palette(name: &str) -> [Color; 3] {
    let (_, accent, hover) = accent_swatch(name);
    [accent, hover, INK]
}

fn shell_background(w: u32, h: u32, scale: f64, size: (f64, f64)) -> (RgbaImage, Vec<ShadowPixel>) {
    let mut shadow = Vec::new();
    let background = RgbaImage::from_fn(w, h, |x, y| {
        let (color, bare) = shell(
            (f64::from(x) + 0.5) / scale,
            (f64::from(y) + 0.5) / scale,
            scale, size,
        );
        if bare != color[3] {
            shadow.push(ShadowPixel {
                index: y * w + x,
                bare,
                full: color[3],
            });
        }
        color
    });
    (background, shadow)
}

static SETTINGS_ICONS: std::sync::OnceLock<GrayImage> = std::sync::OnceLock::new();
static DONATE_QR: parking_lot::Mutex<Option<std::sync::Arc<RgbaImage>>> =
    parking_lot::Mutex::new(None);
static DONATE_QR_RTL: parking_lot::Mutex<Option<std::sync::Arc<RgbaImage>>> =
    parking_lot::Mutex::new(None);
static UPDATE_ICONS: std::sync::OnceLock<icon::UpdateIcons> = std::sync::OnceLock::new();

struct LazySettingsIcons;

impl std::ops::Deref for LazySettingsIcons {
    type Target = GrayImage;

    fn deref(&self) -> &Self::Target {
        static EMPTY: std::sync::OnceLock<GrayImage> = std::sync::OnceLock::new();
        settings_icons().unwrap_or_else(|_| EMPTY.get_or_init(|| GrayImage::new(0, 0)))
    }
}

struct LazyUpdateIcons;

impl std::ops::Deref for LazyUpdateIcons {
    type Target = icon::UpdateIcons;

    fn deref(&self) -> &Self::Target {
        static EMPTY: std::sync::OnceLock<icon::UpdateIcons> = std::sync::OnceLock::new();
        update_icons().unwrap_or_else(|_| {
            EMPTY.get_or_init(|| icon::UpdateIcons {
                report_bug: Vec::new(),
                request_feature: Vec::new(),
                discussion: Vec::new(),
                clear_cache: Vec::new(),
                restart: Vec::new(),
                eye_open: Vec::new(),
                eye_closed: Vec::new(),
            })
        })
    }
}

struct SharedQr(std::sync::Arc<RgbaImage>);

impl std::ops::Deref for SharedQr {
    type Target = RgbaImage;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[cfg(test)]
pub(crate) fn atlas_initialized() -> bool {
    SETTINGS_ICONS.get().is_some()
}

#[cfg(test)]
pub(crate) fn qr_initialized() -> bool {
    DONATE_QR.lock().is_some()
}

pub(crate) fn trim_ephemeral_caches() {
    *DONATE_QR.lock() = None;
    *DONATE_QR_RTL.lock() = None;
}

fn update_icons() -> Result<&'static icon::UpdateIcons> {
    if let Some(cached) = UPDATE_ICONS.get() {
        return Ok(cached);
    }
    let parsed: icon::UpdateIcons = serde_json::from_str(include_str!("settings-actions.json"))?;
    Ok(UPDATE_ICONS.get_or_init(|| parsed))
}

fn donate_qr(rtl: bool) -> Result<std::sync::Arc<RgbaImage>> {
    let base = {
        let mut guard = DONATE_QR.lock();
        if let Some(cached) = guard.as_ref() {
            std::sync::Arc::clone(cached)
        } else {
            let decoded = std::sync::Arc::new(
                image::load_from_memory(include_bytes!("../../../../Assets/QR.PNG"))?
                    .resize_exact(432, 450, image::imageops::FilterType::Triangle)
                    .into_rgba8(),
            );
            *guard = Some(std::sync::Arc::clone(&decoded));
            decoded
        }
    };
    if !rtl {
        return Ok(base);
    }
    let mut guard = DONATE_QR_RTL.lock();
    if let Some(cached) = guard.as_ref() {
        return Ok(std::sync::Arc::clone(cached));
    }
    let mut flipped = (*base).clone();
    image::imageops::flip_horizontal_in_place(&mut flipped);
    let flipped = std::sync::Arc::new(flipped);
    *guard = Some(std::sync::Arc::clone(&flipped));
    Ok(flipped)
}

fn settings_icons() -> Result<&'static GrayImage> {
    if let Some(cached) = SETTINGS_ICONS.get() {
        return Ok(cached);
    }
    let icons = image::load_from_memory(include_bytes!("settings-icons.png"))?.into_rgba8();
    let tabs = &crate::render::main_atlas()?.icon_alpha;
    let count = 20 + u32::try_from(crate::navigation::TAB_COUNT)?;
    let decoded = GrayImage::from_fn(count * 80, 80, |x, y| {
        let (alpha, opacity) = if x >= 20 * 80 {
            let column = x / 80 - 20;
            let source = crate::render::nav_icon(column) * 144 + x % 80 + 32;
            let alpha = tabs.get_pixel(source, y + 32)[0];
            (alpha, if column == 0 { 1.0 } else { 0.45 })
        } else {
            let alpha = icons.get_pixel(x, y)[3];
            (alpha, if (80..1200).contains(&x) { 0.45 } else { 1.0 })
        };
        image::Luma([byte(f64::from(alpha) / opacity)])
    });
    Ok(SETTINGS_ICONS.get_or_init(|| decoded))
}

fn shell(x: f64, y: f64, scale: f64, (w, h): (f64, f64)) -> (Rgba<u8>, u8) {
    let dx = (x - w / 2.0).abs() - (w / 2.0 - 42.0);
    let dy = (y - h / 2.0).abs() - (h / 2.0 - 42.0);
    let edge = if dx > 0.0 && dy > 0.0 {
        (dx * dx + dy * dy).sqrt()
    } else {
        dx.max(dy)
    } - 24.0;
    let alpha = (0.5 - edge * scale).clamp(0.0, 1.0);
    let shadow = 0.207 * (-0.08 * edge.max(0.0) - 0.0039 * edge.max(0.0).powi(2)).exp();
    let width = w - 36.0;
    let height = h - 36.0;
    let t = ((x - 18.0) * width + (y - 18.0) * height) / (width * width + height * height);
    let mut base = if t < 0.55 {
        9.0 - 6.0 * t / 0.55
    } else {
        3.0 * (1.0 - t) / 0.45
    };
    if w == SettingsView::WIDTH && x < 209.0 && y < 624.4 {
        base += 4.0;
    }
    let border = (0.5 + (edge + 1.0) * scale).clamp(0.0, 1.0);
    let inside = (0.5 - (edge + 1.0) * scale).clamp(0.0, 1.0);
    let rim_alpha = byte(255.0 * inside + 24.0 * (alpha - inside));
    let value = byte((base + border * 23.0) * alpha).min(rim_alpha);
    (
        Rgba([
            value,
            value,
            value,
            byte(255.0 * (alpha + (1.0 - alpha) * shadow)),
        ]),
        rim_alpha,
    )
}

impl SettingsView {
    fn content_top(&self, editor: &Editor) -> f64 {
        if self.entered() && (!editor.data.has_seen_cpp26_notice || self.notice.leaving()) {
            180.0567
        } else {
            100.0
        }
    }
}

struct EntryLine<'a> {
    text: std::borrow::Cow<'a, str>,
    edges: Vec<(usize, f64)>,
    start: usize,
    left: f64,
    right: f64,
    x: f64,
    y: f64,
}

impl<'a> EntryLine<'a> {
    fn visible_text(
        value: &'a str,
        caret: usize,
        masked: bool,
    ) -> (std::borrow::Cow<'a, str>, &'a str, usize) {
        use std::borrow::Cow;
        let start = value[..caret]
            .char_indices()
            .rev()
            .nth(191)
            .map_or(0, |(i, _)| i);
        let end = value[caret..]
            .char_indices()
            .nth(192)
            .map_or(value.len(), |(i, _)| caret + i);
        let input = &value[start..end];
        let text = if masked {
            Cow::Owned("•".repeat(input.chars().count()))
        } else {
            Cow::Borrowed(input)
        };
        (text, input, start)
    }

    fn cluster_edges(
        font: &mut Font,
        text: &str,
        input: &str,
        (start, masked): (usize, bool),
    ) -> Result<Vec<(usize, f64)>> {
        let mut edges = if text.is_empty() {
            Vec::new()
        } else {
            font.clusters(text, 13.0)?
        };
        let mut chars = input.chars();
        let mut units = 0;
        let mut offset = start;
        for (index, _) in &mut edges {
            while units < *index {
                let ch = chars.next().ok_or("Invalid settings text layout")?;
                units += if masked { 1 } else { ch.len_utf16() };
                offset += ch.len_utf8();
            }
            *index = offset;
        }
        Ok(edges)
    }

    fn new(
        font: &mut Font,
        editor: &'a Editor,
        field: crate::settings_editor::Entry,
        [x, y, width, height]: Rect,
    ) -> Result<Self> {
        use crate::settings_editor::Entry;
        let value = editor.entry_text(field);
        let caret = if editor.input.entry == Some(field) {
            editor.entry_caret()
        } else {
            0
        };
        let numeric = matches!(field, Entry::Number(_));
        let padding = if numeric || field == Entry::City && !editor.searching() {
            14.0
        } else {
            17.0
        };
        let reveal = field == Entry::Youtube && !editor.searching();
        let left = x + padding;
        let right = x + width - padding - if reveal { 36.0 } else { 0.0 };
        let masked = editor.masked(field);
        let (text, input, start) = Self::visible_text(value, caret, masked);
        let edges = Self::cluster_edges(font, &text, input, (start, masked))?;
        let mut line = Self {
            text,
            edges,
            start,
            left,
            right,
            x: left,
            y: y + height / 2.0,
        };
        if numeric {
            let advance = line.edges.last().map_or(0.0, |(_, width)| *width);
            line.x = left.max(right - advance - 1.0);
        }
        line.x -= (line.edge(caret) + 1.0 - right).max(0.0);
        Ok(line)
    }

    fn edge(&self, at: usize) -> f64 {
        self.x
            + self
                .edges
                .iter()
                .rev()
                .find(|(end, _)| *end <= at)
                .map_or(0.0, |(_, x)| *x)
    }

    fn clip_text(canvas: &mut Canvas<'_>, left: f64, right: f64) {
        let scale = canvas.target.scale;
        let origin = canvas.target.origin.0;
        let pixel = |x: f64| {
            round_to_i32_ties_even((x + origin) * scale)
                .max(0)
                .unsigned_abs()
        };
        canvas.target.clip.left = canvas.target.clip.left.max(pixel(left));
        canvas.target.clip.right = canvas.target.clip.right.min(pixel(right));
    }

    fn draw_text(
        &self,
        canvas: &mut Canvas<'_>,
        label: &crate::text::Label,
        (selection, accent, ink): (Option<&std::ops::Range<usize>>, Color, Color),
    ) -> Result<()> {
        let scale = canvas.target.scale;
        let center = (self.x + label.advance * 0.5 / scale, self.y);
        canvas.target.draw_label(label, center, ink)?;
        if let Some(range) = selection
            && !range.is_empty()
        {
            let left = self.edge(range.start).max(self.left);
            let right = self.edge(range.end).min(self.right);
            if right > left {
                canvas.fill([left, self.y - 8.0, right - left, 16.0], 0.0, accent);
                Self::clip_text(canvas, left, right);
                canvas.target.draw_label(label, center, INK)?;
            }
        }
        Ok(())
    }

    fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        selection: Option<std::ops::Range<usize>>,
        (accent, ink, caret_visible): (Color, Color, bool),
    ) -> Result<()> {
        use zeroize::Zeroize;
        let clip = canvas.target.clip;
        let mut label = if self.text.is_empty() {
            None
        } else {
            Some(canvas.font.private_label(&self.text, 13.0)?)
        };
        Self::clip_text(canvas, self.left, self.right);
        let result = (|| -> Result<()> {
            if let Some(label) = &label {
                self.draw_text(canvas, label, (selection.as_ref(), accent, ink))?;
            }
            if let Some(range) = selection
                && range.is_empty()
                && caret_visible
            {
                canvas.fill(
                    [self.edge(range.start), self.y - 8.0, 1.0, 16.0],
                    0.0,
                    WHITE,
                );
            }
            Ok(())
        })();
        canvas.target.clip = clip;
        if let Some(label) = &mut label {
            label.alpha.zeroize();
        }
        result
    }
}

struct SearchLine<'a> {
    text: &'a str,
    start: usize,
    x: f64,
    caret: f64,
    right: f64,
}

impl<'a> SearchLine<'a> {
    fn new(font: &mut Font, scale: f64, editor: &'a Editor) -> Result<Self> {
        let input = editor.search_input();
        let caret = if editor.input.search {
            editor.query_caret()
        } else {
            0
        };
        let start = input[..caret]
            .char_indices()
            .rev()
            .nth(63)
            .map_or(0, |(i, _)| i);
        let end = input[caret..]
            .char_indices()
            .nth(64)
            .map_or(input.len(), |(i, _)| caret + i);
        let available = if input.trim().is_empty() {
            128.0
        } else {
            102.0
        };
        let advance = font.label(&input[start..caret], 12.5)?.advance / scale;
        let x = 64.77 - (advance - available).max(0.0);
        Ok(Self {
            text: &input[start..end],
            start,
            x,
            caret: x + advance,
            right: 64.77 + available,
        })
    }

    fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        editor: &Editor,
        (accent, caret_visible): (Color, bool),
    ) -> Result<()> {
        let scale = canvas.target.scale;
        let clip = canvas.target.clip;
        let pixel = |x: f64| round_to_i32_ties_even(x * scale).unsigned_abs();
        canvas.target.clip.left = clip.left.max(pixel(64.0));
        canvas.target.clip.right = clip.right.min(pixel(self.right));
        let layout = (
            self.x,
            54.0,
            f64::from(canvas.target.image.width()) / scale - self.x,
        );
        canvas.menu_text(self.text, layout, (12.5, WHITE))?;
        let selected = editor.query_range();
        if editor.input.search && !selected.is_empty() {
            let mut edge = |at: usize| -> Result<f64> {
                let index = at.saturating_sub(self.start).min(self.text.len());
                Ok(self.x + canvas.font.label(&self.text[..index], 12.5)?.advance / scale)
            };
            let left = edge(selected.start)?;
            let right = edge(selected.end)?;
            canvas.target.clip.left = canvas.target.clip.left.max(pixel(left));
            canvas.target.clip.right = canvas.target.clip.right.min(pixel(right));
            if canvas.target.clip.left < canvas.target.clip.right {
                canvas.fill([left, 46.0, right - left, 16.0], 0.0, accent);
                canvas.menu_text(self.text, layout, (12.5, INK))?;
            }
        }
        canvas.target.clip = clip;
        if editor.input.search && selected.is_empty() && caret_visible {
            canvas.fill([self.caret, 46.0, 1.0, 16.0], 0.0, WHITE);
        }
        Ok(())
    }
}

struct Ui<'a> {
    feedback: &'a mut feedback::Feedback,
    control_right: f64,
    card_fill: Color,
    card_height: f64,
    canvas: Canvas<'a>,
    icons: &'a GrayImage,
    update_icons: &'a icon::UpdateIcons,
    qr: Option<&'a SharedQr>,
    editor: &'a Editor,
    locale: &'a LocaleService,
    hits: &'a mut Vec<(Rect, Action)>,
    accent: Color,
    strong: Color,
    top: f64,
    turn: Option<&'a mut page_turn::PageTurn>,
    caret_visible: bool,
    main_thumb_state: dropdown::ThumbState,
}

#[allow(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "Direct layout primitives list WPF geometry, typography and control actions together"
)]
impl Ui<'_> {
    fn text(
        &mut self,
        key: &str,
        x: f64,
        y: f64,
        width: f64,
        size: f32,
        color: Color,
    ) -> Result<()> {
        self.component(y - f64::from(size), 2.0 * f64::from(size), |ui| {
            let target = &ui.canvas.target;
            let center = (y + target.origin.1) * target.scale;
            let margin = 2.0 * f64::from(size) * target.scale;
            if target.opacity <= 0.0
                || center + margin < f64::from(target.clip.top)
                || center - margin > f64::from(target.clip.bottom)
            {
                return Ok(());
            }
            let label = ui.locale.get(key);
            let width = ui.badged_width(key, &label, (x, y, width), size)?;
            ui.canvas.left(&label, (x, y, width), (size, color))
        })
    }

    fn badged_width(
        &mut self,
        key: &str,
        label: &str,
        (x, y, width): (f64, f64, f64),
        size: f32,
    ) -> Result<f64> {
        let Some((opacity, scale)) = self.feedback.badge_pose(key) else {
            return Ok(width);
        };
        if SECTIONS.iter().any(|&(_, nav)| key == nav) {
            return Ok(width);
        }
        let target = &self.canvas.target;
        let badge = self
            .canvas
            .font
            .label(&self.locale.get("common.new"), 9.0)?
            .advance
            / target.scale
            + 10.0;
        let available = (width - badge - 8.0).max(0.0);
        let text = self.canvas.font.label(label, size)?.advance / target.scale;
        let right = x + text.min(available) + 8.0 + badge;
        self.feedback.track_badge(
            key,
            [x + target.origin.0, y + target.origin.1 - 15.0, width, 30.0],
        );
        let alpha = target.opacity * opacity;
        sidebar::draw_new_badge(&mut self.canvas, self.locale, (right, y), (alpha, scale))?;
        Ok(available)
    }

    fn wrapped(
        &mut self,
        key: &str,
        x: f64,
        y: f64,
        width: f64,
        size: f32,
        line_height: f64,
    ) -> Result<f64> {
        self.wrap_value(&self.locale.get(key), x, y, width, size, line_height)
    }

    fn wrap_value(
        &mut self,
        value: &str,
        x: f64,
        y: f64,
        width: f64,
        size: f32,
        line_height: f64,
    ) -> Result<f64> {
        let lines = self.wrap_lines(value, width, size)?;
        self.render_lines(&lines, (x, y), size, line_height)
    }

    fn render_lines(
        &mut self,
        lines: &[String],
        (x, y): (f64, f64),
        size: f32,
        line_height: f64,
    ) -> Result<f64> {
        let height = f64::from(u32::try_from(lines.len())?) * line_height;
        self.component(y - line_height * 0.55, height, |ui| {
            if ui.canvas.target.opacity <= 0.0 {
                return Ok(height);
            }
            ui.draw_lines(lines, (x, y), size, line_height)
        })
    }

    fn draw_colored_lines(
        &mut self,
        lines: &[String],
        (x, y): (f64, f64),
        (size, line_height): (f32, f64),
        color: Color,
    ) -> Result<f64> {
        let mut offset = 0.0;
        for line in lines {
            let center = y + offset + self.canvas.target.origin.1;
            if center + line_height
                >= f64::from(self.canvas.target.clip.top) / self.canvas.target.scale
                && center - line_height
                    <= f64::from(self.canvas.target.clip.bottom) / self.canvas.target.scale
            {
                self.colored_line(line, (x, y + offset), size, color)?;
            }
            offset += line_height;
        }
        Ok(offset)
    }

    fn draw_lines(
        &mut self,
        lines: &[String],
        (x, y): (f64, f64),
        size: f32,
        line_height: f64,
    ) -> Result<f64> {
        self.draw_colored_lines(lines, (x, y), (size, line_height), MUTED)
    }

    fn wrap_lines(&mut self, value: &str, width: f64, size: f32) -> Result<Vec<String>> {
        self.canvas
            .font
            .wrap_lines(value, width * self.canvas.target.scale, size)
    }

    fn line(&mut self, text: &str, x: f64, y: f64, size: f32) -> Result<()> {
        self.colored_line(text, (x, y), size, MUTED)
    }

    fn colored_line(
        &mut self,
        text: &str,
        (x, y): (f64, f64),
        size: f32,
        color: Color,
    ) -> Result<()> {
        let scale = self.canvas.target.scale;
        let left = self.canvas.target.origin.0;
        let origin = ((x + left) * scale * 2.0).round() * 0.5;
        let label = self
            .canvas
            .font
            .label_at(text, size, origin.fract() != 0.0)?;
        let center = (origin.floor() + label.advance * 0.5) / scale - left;
        self.canvas.target.draw_label(label, (center, y), color)
    }

    fn feature_icon(&mut self, key: &str, x: f64, y: f64) -> Result<()> {
        match key {
            "nav.aiUsage" => {
                let icons = crate::usage_view::provider_icons()?;
                self.canvas
                    .icon((icons, 0), (x - 22.0, y), (1.8, 0.0, WHITE));
                self.canvas
                    .icon((icons, 1), (x + 22.0, y), (1.8, 0.0, self.strong));
            }
            "nav.audio" => {
                for (offset, level) in [(-14.0, -5.0), (0.0, 7.0), (14.0, -9.0)] {
                    let cx = x + offset;
                    self.canvas
                        .fill([cx - 1.0, y - 16.0, 2.0, 32.0], 1.0, MUTED);
                    self.canvas
                        .fill([cx - 1.0, y + level, 2.0, 16.0 - level], 1.0, self.strong);
                    self.canvas.glass_pill(
                        [cx - 5.0, y + level - 3.0, 10.0, 6.0],
                        3.0,
                        (WHITE, 1.0),
                    );
                }
            }
            _ => {
                let target = &mut self.canvas.target;
                let mut clock = crate::clock::ClockCanvas {
                    image: target.image,
                    clip: target.clip,
                    center: (
                        (target.origin.0 + x) * target.scale,
                        (target.origin.1 + y) * target.scale,
                    ),
                    scale: target.scale,
                    opacity: target.opacity,
                };
                crate::clock::ClockFace::new(44.0, false)?.paint(
                    &mut clock,
                    &windows_sys::Win32::Foundation::SYSTEMTIME {
                        wHour: 10,
                        wMinute: 10,
                        wSecond: 32,
                        ..Default::default()
                    },
                );
            }
        }
        Ok(())
    }

    fn personalization(&mut self, page: Personalization) -> Result<()> {
        let width = SettingsView::PANEL_WIDTH;
        let margin = 39.0;
        let content = width - 2.0 * margin;
        let intro = page == Personalization::Intro;
        let title = match page {
            Personalization::Intro => "personalize.title",
            Personalization::Developer => "personalize.developer",
            Personalization::Extras => "personalize.extras",
        };
        let heading = self.locale.get(title);
        let available = if intro { content } else { content - 48.0 };
        let mut size = 20.0;
        let mut lines = self.wrap_lines(&heading, available, size)?;
        if lines.len() > 2 {
            size = 16.0;
            lines = self.wrap_lines(&heading, available, size)?;
        }
        if lines.len() == 2 {
            let measured =
                self.canvas.font.label(&heading, size)?.advance / self.canvas.target.scale;
            let balanced = self.wrap_lines(&heading, available.min(measured * 0.56), size)?;
            if balanced.len() == 2 {
                lines = balanced;
            }
        }
        self.reveal((30.0, 64.0), false, |ui| {
            let y = if lines.len() > 1 { 50.0 } else { 62.0 };
            ui.draw_colored_lines(&lines, (margin, y), (size, 24.0), TEXT)?;
            if !intro {
                let step = if page == Personalization::Developer {
                    "1/2"
                } else {
                    "2/2"
                };
                let step_width = ui.canvas.font.label(step, 13.0)?.advance / ui.canvas.target.scale;
                ui.line(step, width - margin - step_width, y, 13.0)?;
            }
            Ok(())
        })?;
        self.reveal((100.0, 120.0), false, |ui| {
            if intro {
                let text = ui.locale.get("personalize.privacy");
                let lines = ui.wrap_lines(&text, content - 40.0, 13.0)?;
                let y = 153.0 - (crate::canvas::layout_count(lines.len()) - 1.0) * 9.0;
                for (i, line) in lines.iter().enumerate() {
                    ui.canvas.label(
                        line,
                        (width / 2.0, y + crate::canvas::layout_count(i) * 18.0),
                        (13.0, TEXT),
                    )?;
                }
                return Ok(());
            }
            let hint = ui.locale.get("personalize.later");
            let lines = ui.wrap_lines(&hint, content, 12.0)?;
            let height = 88.0 - (crate::canvas::layout_count(lines.len()) - 1.0) * 16.0;
            let features: &[&str] = if page == Personalization::Developer {
                &["nav.aiUsage"]
            } else {
                &["nav.audio", "nav.timer"]
            };
            let stride = content / crate::canvas::layout_count(features.len());
            for (i, &key) in features.iter().enumerate() {
                let center = margin + (crate::canvas::layout_count(i) + 0.5) * stride;
                let y = 88.0 + height / 2.0;
                ui.feature_icon(key, center, y)?;
                let label = ui.locale.get(key);
                let available = stride - 12.0;
                let measured = ui.canvas.font.label(&label, 14.0)?.advance / ui.canvas.target.scale;
                let x = center - measured.min(available) / 2.0;
                ui.canvas
                    .menu_text(&label, (x, y + 34.0, available), (14.0, TEXT))?;
            }
            for (i, line) in lines.iter().enumerate() {
                let y = 116.0 + height + crate::canvas::layout_count(i) * 16.0;
                ui.canvas.label(line, (width / 2.0, y), (12.0, MUTED))?;
            }
            Ok(())
        })?;
        self.footer(
            width,
            SettingsView::PANEL_HEIGHT,
            if intro {
                "setup.btn.continue"
            } else {
                "personalize.yes"
            },
            (!intro).then_some("personalize.no"),
        )
    }

    fn footer(
        &mut self,
        width: f64,
        height: f64,
        primary: &str,
        secondary: Option<&str>,
    ) -> Result<()> {
        self.canvas
            .fill([19.0, height - 86.0, width - 38.0, 1.0], 0.0, [18; 3]);
        let minimum = if width == SettingsView::PANEL_WIDTH {
            let content = width - 2.0 * 39.0;
            if secondary.is_some() {
                (content - 12.0) / 2.0
            } else {
                content
            }
        } else {
            96.0
        };
        let save = self.button_width(primary, minimum, 18.0)?;
        let y = height - 71.0;
        if let Some(key) = secondary {
            let apply = self.button_width(key, minimum, 18.0)?;
            self.button(
                [width - 51.0 - save - apply, y, apply, 36.0],
                key,
                Action::Save(false),
                false,
            )?;
        }
        self.button(
            [width - 39.0 - save, y, save, 36.0],
            primary,
            Action::Save(true),
            true,
        )
    }

    fn button_width(&mut self, key: &str, minimum: f64, padding: f64) -> Result<f64> {
        let label = self.locale.get(key);
        let width = self.canvas.font.label(&label, 13.0)?.advance / self.canvas.target.scale;
        Ok(minimum.max(width + padding * 2.0))
    }

    fn button(&mut self, rect: Rect, key: &str, action: Action, primary: bool) -> Result<()> {
        let slide = !matches!(
            key,
            "personalize.yes" | "personalize.no" | "setup.btn.continue"
        );
        self.reveal((rect[1], rect[3]), slide, |ui| {
            ui.draw_button(rect, key, action, primary)
        })
    }

    fn glass_button(&mut self, bounds: Rect, base: Color, rim: f64, press: f64) -> Result<()> {
        let opacity = self.canvas.target.opacity;
        self.canvas.target.opacity *= 1.0 - 0.1 * press;
        self.canvas.glass_pill(bounds, bounds[3] * 0.5, (base, rim));
        self.canvas.target.opacity = opacity;
        self.button_lens(bounds, press)
    }

    fn button_lens(&mut self, bounds: Rect, press: f64) -> Result<()> {
        if press <= 0.0 {
            return Ok(());
        }
        let opacity = self.canvas.target.opacity;
        self.canvas.target.opacity *= press;
        let result = self.canvas.lens(bounds, press, |_| Ok(()));
        self.canvas.target.opacity = opacity;
        result
    }

    fn draw_button(&mut self, rect: Rect, key: &str, action: Action, primary: bool) -> Result<()> {
        let [left, top, width, height] = rect;
        let center = (
            left + width * 0.5,
            top + height * 0.5 + self.canvas.target.origin.1,
        );
        let id = match action {
            Action::Link(url) => url,
            _ => key,
        };
        let (hover, press, focused, transform) = self.feedback.button(id, center, primary);
        let scale = transform.scale;
        let bounds = transform.rect(rect);
        let [x, y, w, h] = bounds;
        let (base, ink) = if primary {
            (self.accent, INK)
        } else if focused {
            ([27; 3], TEXT)
        } else {
            ([20; 3], TEXT)
        };
        let face = if primary {
            crate::canvas::tint(base, self.strong, hover)
        } else {
            crate::canvas::tint(base, WHITE, hover * (14.0 / 255.0))
        };
        self.glass_button(bounds, face, 1.0, press)?;
        let ink = if key == "settings.privacy.cleared" {
            [0x50, 0xc8, 0x78]
        } else {
            ink
        };
        let value = match (key, action) {
            ("aiUsage.manage", Action::Link(url)) if url.starts_with("https://claude.ai/") => {
                format!("Claude · {}", self.locale.get(key))
            }
            ("aiUsage.manage", _) | (_, Action::AutoCodex) => {
                format!("Codex · {}", self.locale.get(key))
            }
            _ => self.locale.get(key),
        };
        #[allow(
            clippy::cast_possible_truncation,
            reason = "DirectWrite takes font sizes in f32 DIPs"
        )]
        let font_size = (13.0 * scale) as f32;
        let width = self.canvas.font.label(&value, font_size)?.advance / self.canvas.target.scale;
        self.canvas.left(
            &value,
            (x + ((w - width) / 2.0).max(5.0), y + h / 2.0, w - 9.0),
            (font_size, ink),
        )?;
        self.hits.push((rect, action));
        Ok(())
    }

    fn draw_discord_cta(&mut self, rect: Rect, id: &str) -> Result<crate::motion::ButtonTransform> {
        use crate::canvas::tint;
        let [left, top, width, height] = rect;
        let center = (
            left + width * 0.5,
            top + height * 0.5 + self.canvas.target.origin.1,
        );
        let (hover, press, focused, transform) = self.feedback.button(id, center, false);
        let bounds = transform.rect(rect);
        let hi = hover.max(f64::from(focused));
        let bg = tint(
            tint([88, 101, 242], [103, 115, 246], hi),
            [71, 82, 196],
            press,
        );
        let rim = if focused { 0.8 } else { 0.35 };
        self.glass_button(bounds, bg, rim, press)?;
        Ok(transform)
    }

    fn draw_discord_ghost(
        &mut self,
        rect: Rect,
        id: &str,
    ) -> Result<(Color, crate::motion::ButtonTransform)> {
        use crate::canvas::tint;
        let [left, top, width, height] = rect;
        let center = (
            left + width * 0.5,
            top + height * 0.5 + self.canvas.target.origin.1,
        );
        let (hover, press, focused, transform) = self.feedback.button(id, center, false);
        let bounds = transform.rect(rect);
        let hi = hover.max(f64::from(focused));
        let bg = tint(tint([21, 23, 31], [32, 35, 46], hi), [17, 19, 26], press);
        let ink = tint([184, 192, 206], WHITE, hi);
        self.glass_button(bounds, bg, 0.7 + 0.3 * hi, press)?;
        Ok((ink, transform))
    }

    fn draw_close_button(&mut self) -> Result<()> {
        use crate::canvas::tint;
        let close = [806.0, 37.0, 34.0, 34.0];
        let center = (823.0, 54.0 + self.canvas.target.origin.1);
        let (hover, press, focused, transform) =
            self.feedback.compact_button("settings.close", center);
        let bounds = transform.rect(close);
        let base = if focused { [62; 3] } else { [46; 3] };
        let face = tint(base, WHITE, hover * (14.0 / 255.0));
        self.glass_button(bounds, face, 0.65, press)?;
        let ink = tint([170; 3], WHITE, hover.max(f64::from(focused)));
        self.canvas
            .label("×", transform.point((823.0, 54.0)), (18.0, ink))?;
        self.hits.push((close, Action::Close));
        Ok(())
    }

    fn chrome(
        &mut self,
        turn: Option<&page_turn::PageTurn>,
        header: &icon::HeaderIcon,
    ) -> Result<()> {
        use crate::canvas::tint;
        self.canvas.fill([208.0, 19.0, 1.0, 605.4], 0.0, [23; 3]);
        self.canvas.fill([19.0, 89.0, 842.0, 1.0], 0.0, [20; 3]);
        let search = [29.0, 35.0, 172.0, 38.0];
        let (s_hover, s_focus) = self.feedback.input_box(
            "settings.search",
            (115.0, 54.0 + self.canvas.target.origin.1),
            self.editor.input.search,
        );
        let border = tint(tint([68; 3], [86; 3], s_hover), self.accent, s_focus);
        let fill = tint(tint([39; 3], [46; 3], s_hover), [50; 3], s_focus);
        self.canvas.fill(search, 10.0, border);
        self.canvas.fill([30.0, 36.0, 170.0, 36.0], 9.0, fill);
        self.canvas
            .icon((self.icons, 15), (48.0, 54.0), (1.0, 0.0, TEXT));
        let input = self.editor.search_input();
        let has_text = !input.trim().is_empty();
        self.hits.push((search, Action::Search));
        if !has_text && !self.editor.input.search {
            let value = self.locale.get("settings.searchPlaceholder");
            let scale = self.canvas.target.scale;
            let width = self.canvas.font.label(&value, 12.5)?.advance / scale;
            let right = self.canvas.target.clip.right;
            self.canvas.target.clip.right =
                right.min(round_to_i32_ties_even(193.0 * scale).unsigned_abs());
            self.canvas
                .label(&value, (62.77 + width / 2.0, 54.0), (12.5, [185; 3]))?;
            self.canvas.target.clip.right = right;
        } else {
            let line = SearchLine::new(self.canvas.font, self.canvas.target.scale, self.editor)?;
            line.draw(
                &mut self.canvas,
                self.editor,
                (self.accent, self.caret_visible),
            )?;
            if has_text {
                let clear = [169.0, 41.0, 26.0, 26.0];
                let (c_hover, press, c_focus, transform) = self
                    .feedback
                    .exact_compact_button("settings.clearSearch", clear);
                let bounds = transform.rect([171.0, 43.0, 22.0, 22.0]);
                let hi = c_hover.max(f64::from(c_focus));
                if hi > 0.0 {
                    let opacity = self.canvas.target.opacity;
                    let r = transform.radius(11.0);
                    self.canvas.target.opacity = opacity * hi * (36.0 / 255.0);
                    self.canvas.fill(bounds, r, WHITE);
                    self.canvas.target.opacity = opacity;
                }
                self.button_lens(bounds, press)?;
                let ink = tint(TEXT, WHITE, hi);
                self.canvas
                    .label("×", transform.point((182.0, 54.0)), (18.0, ink))?;
                self.hits.push((clear, Action::ClearSearch));
            }
        }
        let section = (!self.editor.searching()).then_some(self.editor.section);
        header.draw(&mut self.canvas.target, section);
        let title = section.map_or("settings.searching", |page| SECTIONS[page as usize].1);
        let heading = turn.map_or(entrance::Slide::REST, page_turn::PageTurn::heading);
        self.canvas.target.opacity = heading.opacity;
        self.text(title, 289.0, 54.0 + heading.y, 500.0, 24.0, TEXT)?;
        self.canvas.target.opacity = 1.0;
        self.draw_close_button()?;
        self.navigation()?;
        let reset = self.button_width("settings.btn.reset", 80.0, 12.0)?;
        self.button([41.0, 639.4, reset, 36.0],"settings.btn.reset",Action::Reset,false)?;
        self.footer(SettingsView::WIDTH,SettingsView::HEIGHT,"settings.btn.save",Some("settings.btn.apply"))?;
        if self.top > 100.0 {
            self.banner()?;
        }
        Ok(())
    }

    fn navigation(&mut self) -> Result<()> {
        if !self.editor.searching() {
            for (section, _) in SECTIONS {
                self.hits
                    .push((sidebar::slot(section), Action::Page(section)));
            }
        }
        self.canvas.fill([39.0, 537.4, 154.0, 1.0], 0.0, [26; 3]);
        for (i, link) in (0..4_u32).zip(LINKS) {
            let x = 65.0 + 34.0 * f64::from(i);
            let (hover, press, focused, transform) = self
                .feedback
                .compact_button(link, (x, 559.4 + self.canvas.target.origin.1));
            let hi = hover.max(f64::from(focused));
            let center = transform.point((x, 559.4));
            let rect = transform.rect([x - 15.0, 544.4, 30.0, 30.0]);
            if hi > 0.0 {
                let opacity = self.canvas.target.opacity;
                self.canvas.target.opacity = opacity * hi * (16.0 / 255.0);
                self.canvas.fill(rect, transform.radius(15.0), WHITE);
                self.canvas.target.opacity = opacity;
            }
            self.button_lens(rect, press)?;
            let hover_ink = if i == 3 { [126, 136, 255] } else { WHITE };
            let ink = crate::canvas::tint([140, 149, 158], hover_ink, hi);
            self.canvas.morph_icon(
                1.0,
                (self.icons, 16 + i),
                center,
                (transform.scale, 0.0, ink),
            );
            self.hits
                .push(([x - 17.0, 542.4, 34.0, 34.0], Action::Link(link)));
        }
        let rect = [39.0, 580.4, 154.0, 38.0];
        let cta = self.draw_discord_cta(rect, "settings.discord.sidebar")?;
        let value = self.locale.get("settings.discordBanner.join");
        let value = self.canvas.trimmed(&value, rect[2] - 56.0, 14.0)?;
        let width = self.canvas.font.label(&value, 14.0)?.advance / self.canvas.target.scale;
        let x = 116.0 - width / 2.0 + 12.0;
        self.canvas.morph_icon(
            1.0,
            (self.icons, 19),
            cta.point((x - 16.0, 599.4)),
            (cta.scale, 0.0, WHITE),
        );
        self.canvas
            .label(&value, cta.point((x + width / 2.0, 599.4)), (14.0, WHITE))?;
        self.hits.push((rect, Action::Discord(true)));
        Ok(())
    }

    fn banner(&mut self) -> Result<()> {
        let dismiss = self.locale.get("settings.cpp26Banner.dismiss");
        let width = (self.canvas.font.label(&dismiss, 13.0)?.advance / self.canvas.target.scale
            + 36.0)
            .clamp(68.0, 160.0);
        self.canvas
            .fill([225.0, 90.0, 620.0, 72.06], 16.0, [13, 84, 157]);
        self.canvas
            .fill([226.0, 91.0, 618.0, 70.06], 15.0, [16, 22, 32]);
        self.discussion_icon(126.03);
        self.text(
            "settings.cpp26Banner.title",
            290.25,
            111.3,
            405.5 - width,
            13.5,
            TEXT,
        )?;
        self.wrapped(
            "settings.cpp26Banner.message",
            290.25,
            128.22,
            405.5 - width,
            11.5,
            13.723,
        )?;
        self.button(
            [709.75 - width, 109.03, width, 34.0],
            "settings.cpp26Banner.dismiss",
            Action::Dismiss,
            false,
        )?;
        self.button(
            [717.75, 109.03, 110.0, 34.0],
            "settings.cpp26Banner.details",
            Action::Cpp26Details,
            true,
        )
    }

    fn content(&mut self, index: Option<&pages::search::Index>) -> Result<f64> {
        let scale = self.canvas.target.scale;
        let clip = self.canvas.target.clip;
        let offset = self.canvas.target.origin.1;
        self.canvas.target.clip.top =
            u32::try_from(round_to_i32_ties_even((self.top + offset) * scale))?;
        self.canvas.target.clip.bottom =
            u32::try_from(round_to_i32_ties_even((CONTENT_END + offset) * scale))?;
        if let Some(turn) = &mut self.turn {
            turn.begin_frame();
            turn.clip_content(
                &mut self.canvas.target,
                self.top,
                self.editor.data.enable_blur_effects,
            );
        }
        let (loc_alpha, loc_y) = self.feedback.locale_pose();
        let saved_opacity = self.canvas.target.opacity;
        let saved_origin_y = self.canvas.target.origin.1;
        self.canvas.target.opacity *= loc_alpha;
        self.canvas.target.origin.1 += loc_y;
        let first_hit = self.hits.len();
        let start = self.top - self.editor.scroll;
        let is_glass = self
            .editor
            .data
            .notch_style
            .eq_ignore_ascii_case("liquidglass");
        let glass_pose = self
            .feedback
            .collapsible_pose(feedback::CollapsibleKey::LiquidGlass, is_glass);
        let custom = match self.editor.section {
            _ if self.editor.searching() => {
                Some(self.results(start, index.ok_or("missing settings search index")?)?)
            }
            Section::Appearance => Some(self.appearance(start)?),
            Section::Skins => Some(self.glass_page(start, glass_pose.1, is_glass)?),
            Section::Behavior => Some(self.behavior(start)?),
            Section::ControlCenter => Some(self.controls(start)?),
            Section::Donating => Some(self.donating(start)?),
            Section::FileTray => {
                self.card(
                    start,
                    self.card_height - pages::bottom_space(Section::FileTray),
                );
                Some(self.tray(start)?)
            }
            Section::Updates => Some(self.updates(start)?),
            Section::AiUsage => Some(self.usage(start)?),
            Section::Spotlight => Some(self.spotlight(start)?),
            Section::Translation => Some(self.translation(start)?),
            Section::Advanced => Some(self.advanced(start)?),
            Section::Performance => Some(self.performance(start)?),
            Section::Privacy => Some(self.privacy(start)?),
            Section::System => Some(self.system(start)?),
            _ => None,
        };
        let height = custom.unwrap_or_else(|| self.page_height());
        if custom.is_none() {
            let width = if height <= CONTENT_END - self.top {
                618.0
            } else {
                601.2
            };
            self.canvas
                .fill([229.0, start, width, height], 18.0, [22; 3]);
            self.canvas.fill(
                [230.0, start + 1.0, width - 2.0, height - 2.0],
                17.0,
                self.card_fill,
            );
            self.page(start)?;
        }
        self.canvas.target.opacity = saved_opacity;
        self.canvas.target.origin.1 = saved_origin_y;
        for (rect, _) in &mut self.hits[first_hit..] {
            rect[1] += loc_y;
        }
        self.canvas.target.clip = clip;
        let viewport = CONTENT_END - self.top;
        let max_scroll = (height - viewport).max(0.0);
        if max_scroll > 0.0 {
            let track = viewport + 14.0 - 16.0;
            let thumb = track * viewport / height;
            let y = self.top + 8.0 + (track - thumb) * self.editor.scroll / max_scroll;
            let bounds = [845.2, y, 14.8, thumb];
            let thumb_ink = match self.main_thumb_state {
                dropdown::ThumbState::Idle => [90; 3],
                dropdown::ThumbState::Hover => [122; 3],
                dropdown::ThumbState::Drag => [154; 3],
            };
            self.canvas.fill(bounds, 3.0, thumb_ink);
            self.hits
                .push((bounds, Action::ScrollThumb(max_scroll / (track - thumb))));
            self.viewport_fades(max_scroll);
        }
        if let Some(turn) = &mut self.turn {
            turn.paint_wave(&mut self.canvas.target);
        }
        Ok(max_scroll)
    }

    fn viewport_fades(&mut self, max_scroll: f64) {
        let offset = self.editor.scroll;
        for (top, height, distance) in [
            (self.top, 8, offset),
            (CONTENT_END + 14.0 - 24.0, 24, max_scroll - offset),
        ] {
            let opacity = (distance / 24.0).clamp(0.0, 1.0);
            if opacity == 0.0 {
                continue;
            }
            for i in 0..height {
                let t = (f64::from(i) + 0.5) / f64::from(height);
                self.canvas.target.opacity = opacity * if height == 8 { 1.0 - t } else { t };
                self.canvas
                    .fill([209.0, top + f64::from(i), 652.0, 1.0], 0.0, [0; 3]);
            }
        }
        self.canvas.target.opacity = 1.0;
    }
}
