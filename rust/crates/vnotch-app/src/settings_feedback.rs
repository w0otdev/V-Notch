//! SettingsWindow.ToggleMotion and the standard and primary button templates.
use super::{Action, Color, Rect, SettingsView, contains};
use crate::canvas::same_rect;
use crate::motion::{ButtonSpring, ButtonTransform, SpringState, mix, progress, spline};
use crate::settings_editor::{Editor, Section, Slider, color};
use vnotch_core::foundation::math::{MotionMode, elastic_slider_overscroll};

#[cfg(test)]
mod tests {
    use super::*;
    use vnotch_core::settings::NotchSettings;

    #[test]
    fn language_draft_precedes_the_localized_frame_and_reduced_motion_settles_it()
    -> crate::Result<()> {
        let mut editor = Editor::new(
            &NotchSettings {
                language: "en".into(),
                has_seen_cpp26_notice: true,
                ..Default::default()
            },
            Section::System,
        );
        let mut view = SettingsView::new(96)?;
        view.draw(&editor)?;
        let initial_rect = view
            .hits
            .iter()
            .find(|(_, a)| {
                matches!(
                    a,
                    Action::Dropdown(crate::settings_editor::Choice::Language)
                )
            })
            .unwrap()
            .0;
        editor.data.language = "ar".into();
        view.begin_locale_transition(editor.data.language.clone());
        view.advance_page(&editor, 0.050)?;
        assert_eq!(view.locale.current_language(), "en");
        let rect = view
            .hits
            .iter()
            .find(|(_, a)| {
                matches!(
                    a,
                    Action::Dropdown(crate::settings_editor::Choice::Language)
                )
            })
            .unwrap()
            .0;
        assert!((rect[1] - initial_rect[1] + 4.5).abs() < 1e-6);
        view.advance_page(&editor, 0.060)?;
        assert!(view.rtl);
        assert_eq!(view.locale.current_language(), "ar");
        view.reduced_motion = true;
        view.draw(&editor)?;
        assert_eq!(view.feedback.locale_pose(), (1.0, 0.0));
        assert_eq!(editor.cancel().language, "en");
        Ok(())
    }

    #[test]
    fn switch_reverses_from_the_displayed_pose_and_preserves_the_press() {
        let mut motion = Thumb::new(0.0, 20.0);
        motion.target(0.0, true, None, false);
        motion.advance(0.130);
        assert!(motion.lift.value > 0.9);
        motion.target(20.0, false, None, false);
        motion.advance(0.075);
        let halfway = motion.position;
        assert!((0.0..20.0).contains(&halfway.value));
        assert!(halfway.velocity > 0.0);
        motion.target(0.0, false, None, false);
        assert_eq!(motion.position.value, halfway.value);
        assert_eq!(motion.position.velocity, halfway.velocity);
        motion.advance(2.0);
        assert_eq!(motion.position.value, 0.0);
        assert!(!motion.moving());
        motion.target(20.0, true, None, true);
        assert_eq!(motion.position.value, 20.0);
        assert!(!motion.moving());
    }

    #[test]
    fn pointer_focus_does_not_draw_a_second_segment_outline() {
        let mut feedback = Feedback::default();
        let cell = [100.0, 20.0, 100.0, 34.0];
        feedback.begin(Some(cell), false);
        feedback.pointer_focus = Some(cell);
        assert!(!feedback.segment_focus());
        feedback.begin(Some([200.0, 20.0, 100.0, 34.0]), false);
        assert!(feedback.segment_focus());
        feedback.begin(Some(cell), false);
        assert!(feedback.segment_focus());
    }

    #[test]
    fn skin_selector_keeps_geometry_and_motion_when_reversed() -> crate::Result<()> {
        use crate::settings_editor::Choice;
        let mut editor = Editor::new(&NotchSettings::default(), Section::Skins);
        editor.edit(Action::Select(Choice::Skin, 0), 0.0);
        let mut view = SettingsView::new(120)?;
        view.draw(&editor)?;
        let selector = |view: &SettingsView| {
            view.find_hit(|a| matches!(a, Action::Select(Choice::Skin, 1)))
                .map(|hit| hit.0)
        };
        let original = selector(&view).ok_or("missing skin selector")?;
        for index in [1, 0, 1] {
            editor.edit(Action::Select(Choice::Skin, index), 0.0);
            view.draw(&editor)?;
            view.advance_page(&editor, 0.075)?;
            assert_eq!(selector(&view), Some(original));
            let thumb = view
                .feedback
                .controls
                .iter()
                .find(|c| c.key == "combo.skin")
                .and_then(|c| c.switch.as_ref())
                .ok_or("missing skin thumb")?;
            assert!((0.0..original[2]).contains(&thumb.position.value));
        }
        Ok(())
    }

    #[test]
    fn segment_drag_tracks_the_pointer_then_returns_to_selection() {
        let mut thumb = Thumb::new(100.0, 100.0);
        thumb.target(100.0, true, Some(42.0), false);
        thumb.advance(0.18);
        assert!((thumb.position.value - 42.0).abs() < 0.1);
        assert!(thumb.lift.value > 0.9);
        thumb.target(100.0, false, None, false);
        thumb.advance(2.0);
        assert_eq!(thumb.position.value, 100.0);
        assert!(!thumb.moving());
    }

    #[test]
    fn notes_switch_releases_on_original_row_even_outside_its_bounds() -> crate::Result<()> {
        let mut view = SettingsView::new(120)?;
        let rect = [270.0, 100.0, 450.0, 36.0];
        view.hits.push((rect, Action::Tab(6)));
        view.feedback.begin(None, false);
        view.feedback.switch("nav.notes", (301.0, 118.0), true);
        view.control_input(Some((311.0, 118.0)), Some(rect));
        let target = view
            .switch_release_point(rect, (265.0, 140.0))
            .ok_or("lost captured switch")?;
        let (_, action) = view.hit(target).ok_or("missing Notes action")?;
        assert!(matches!(action, Action::Tab(6)));
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        assert!(editor.edit(action, 0.0));
        assert!(
            !editor
                .data
                .visible_nav_tabs
                .split(',')
                .any(|tab| tab == "Notes")
        );
        assert!(view.switch_release_point(rect, (340.0, 118.0)).is_none());
        Ok(())
    }

    #[test]
    fn slider_grab_keeps_the_pointer_offset_and_track_clicks_seek() {
        let rect = [100.0, 0.0, 237.0, 36.0];
        let drag = SettingsView::slider_travel(rect, 0.5, 230.0);
        assert_eq!((230.0 - drag[0]) / drag[2], 0.5);
        assert_eq!(
            SettingsView::slider_travel(rect, 0.5, 300.0),
            [118.5, 0.0, 200.0, 36.0]
        );
    }

    #[test]
    fn switch_drag_changes_only_when_crossing_the_midpoint() -> crate::Result<()> {
        let mut view = SettingsView::new(96)?;
        let rect = [10.0, 10.0, 120.0, 40.0];
        let center = (100.0, 30.0);
        view.feedback.begin(None, false);
        view.feedback.switch("toggle", center, false);
        view.control_input(Some((90.0, 30.0)), Some(rect));
        assert_eq!(view.thumb_release(rect, (90.0, 30.0)), None);
        assert_eq!(view.thumb_release(rect, (95.0, 30.0)), Some(false));
        assert_eq!(view.thumb_release(rect, (110.0, 30.0)), Some(true));
        Ok(())
    }

    #[test]
    fn border_options_follow_the_animated_height_and_stop_accepting_clicks_on_close()
    -> crate::Result<()> {
        let mut editor = Editor::new(
            &NotchSettings {
                enable_notch_border: false,
                has_seen_cpp26_notice: true,
                ..NotchSettings::default()
            },
            Section::Appearance,
        );
        let mut view = SettingsView::new(120)?;
        let hit = |view: &SettingsView| {
            view.hits
                .iter()
                .find_map(|(rect, action)| matches!(action, Action::Swatch(2, 0)).then_some(*rect))
        };
        editor.scroll = 180.0;
        view.draw(&editor)?;
        let original = view.max_scroll;
        editor.data.enable_notch_border = true;
        view.draw(&editor)?;
        // SettingsTreePanel reserves both outer margins even at zero scale.
        assert!((view.max_scroll - original - 10.0).abs() < 0.01);
        view.advance_page(&editor, 0.110)?;
        let halfway = hit(&view).ok_or("missing border color")?;
        assert!((halfway[3] - 35.0).abs() < 0.01);
        assert!(matches!(
            view.hit((295.0, halfway[1] + 10.0)),
            Some((_, Action::Swatch(2, 0)))
        ));
        view.advance_page(&editor, 0.150)?;
        let expanded = view.max_scroll - original;
        assert!((expanded - 118.0).abs() < 0.01);
        assert!((hit(&view).ok_or("missing expanded color")?[3] - 40.0).abs() < 0.01);
        editor.data.enable_notch_border = false;
        view.draw(&editor)?;
        assert!(hit(&view).is_none());
        view.advance_page(&editor, 0.090)?;
        assert!((view.max_scroll - original - (10.0 + 108.0 * 0.25)).abs() < 0.01);
        view.advance_page(&editor, 0.180)?;
        assert!((view.max_scroll - original).abs() < 0.01);
        view.advance_page(&editor, 2.0)?;
        assert!(!view.controls_moving());
        view.reduced_motion = true;
        editor.data.enable_notch_border = true;
        view.draw(&editor)?;
        assert!((view.max_scroll - original - expanded).abs() < 0.01);
        assert!(!view.controls_moving());
        Ok(())
    }

    #[test]
    fn usage_preview_flashes_only_for_customization_and_settles_after_420_ms() -> crate::Result<()>
    {
        let mut editor = Editor::new(
            &NotchSettings {
                enable_ai_usage_monitoring: true,
                has_seen_cpp26_notice: true,
                ai_usage_motion_intensity: 75,
                ..NotchSettings::default()
            },
            Section::AiUsage,
        );
        editor.scroll = 720.0;
        for dpi in [96, 120, 144] {
            let mut view = SettingsView::new(dpi)?;
            view.draw(&editor)?;
            assert!(!view.controls_moving());
            editor.accounts.usage_busy = !editor.accounts.usage_busy;
            view.draw(&editor)?;
            assert!(!view.controls_moving());
            editor.data.ai_usage_compact = !editor.data.ai_usage_compact;
            view.draw(&editor)?;
            let flashed = view.image.clone();
            assert!(view.controls_moving());
            view.advance_page(&editor, 0.21)?;
            assert!(view.controls_moving());
            assert!(flashed != view.image);
            editor.data.ai_usage_show_used_percent = !editor.data.ai_usage_show_used_percent;
            view.draw(&editor)?;
            view.advance_page(&editor, 0.21)?;
            assert!(view.controls_moving());
            view.advance_page(&editor, 0.21)?;
            assert_eq!(view.feedback.flash_remaining, 0.0);
            view.advance_page(&editor, 2.0)?;
            assert!(!view.controls_moving());
            let mut settled = SettingsView::new(dpi)?;
            settled.draw(&editor)?;
            assert!(view.image == settled.image);

            editor.data.ai_usage_motion_intensity = 0;
            view.draw(&editor)?;
            assert!(!view.controls_moving());
            view.reduced_motion = true;
            editor.data.ai_usage_motion_intensity = 75;
            view.draw(&editor)?;
            assert!(!view.controls_moving());
        }
        Ok(())
    }

    #[test]
    fn stationary_pointer_tracks_the_control_that_scrolled_under_it() -> crate::Result<()> {
        let mut editor = Editor::new(
            &NotchSettings {
                has_seen_cpp26_notice: true,
                ..NotchSettings::default()
            },
            Section::Behavior,
        );
        for dpi in [96, 120, 144] {
            let mut view = SettingsView::new(dpi)?;
            editor.scroll = 0.0;
            view.draw(&editor)?;
            let rect = view
                .hits
                .iter()
                .find_map(|(rect, action)| {
                    (matches!(action, Action::Toggle(_)) && rect[3] >= 34.0 && rect[1] > 240.0)
                        .then_some(*rect)
                })
                .ok_or("missing switch in the scrollable viewport")?;
            let delta = view.max_scroll.min(60.0);
            assert!(delta > rect[3]);
            let point = (rect[0] + 8.0, rect[1] + rect[3] * 0.5 - delta);
            view.control_input(Some(point), None);
            editor.scroll = delta;
            view.advance_page(&editor, 0.1)?;
            let (current, action) = view.hit(point).ok_or("missing switch after scroll")?;
            assert!(matches!(action, Action::Toggle(_)));
            assert_eq!(view.feedback.hovered, Some(current));
            view.advance_page(&editor, 0.2)?;
            assert!(!view.controls_moving());
            view.control_input(None, None);
            editor.scroll = 0.0;
            view.draw(&editor)?;
            assert!(view.feedback.hovered.is_none());
        }
        Ok(())
    }

    #[test]
    fn switch_keeps_its_progress_across_a_monitor_change() -> crate::Result<()> {
        let mut editor = Editor::new(
            &NotchSettings {
                enable_notch_border: false,
                has_seen_cpp26_notice: true,
                ..NotchSettings::default()
            },
            Section::Appearance,
        );
        let mut view = SettingsView::new(96)?;
        view.draw(&editor)?;
        editor.data.enable_notch_border = true;
        view.draw(&editor)?;
        view.advance_page(&editor, 0.075)?;
        let mut resized = SettingsView::new(144)?;
        resized.resume_motion(&mut view);
        resized.draw(&editor)?;
        assert!(resized.controls_moving());
        resized.advance_page(&editor, 2.0)?;
        assert!(!resized.controls_moving());
        let mut settled = SettingsView::new(144)?;
        settled.draw(&editor)?;
        assert!(resized.image == settled.image);
        Ok(())
    }

    #[test]
    fn check_state_and_press_animate_during_the_window_entrance() -> crate::Result<()> {
        let mut view = SettingsView::new(120)?;
        let mut editor = Editor::new(
            &NotchSettings {
                enable_notch_border: false,
                has_seen_cpp26_notice: true,
                ..NotchSettings::default()
            },
            Section::Appearance,
        );
        view.open_from([0.0, -100.0, 230.0, 32.0])?;
        view.draw(&editor)?;
        view.advance_entrance(&editor, 0.45)?;
        editor.data.enable_notch_border = true;
        view.draw(&editor)?;
        assert!(view.controls_moving());
        assert!(!view.sidebar_only());
        view.advance_entrance(&editor, 2.0)?;
        view.advance_page(&editor, 2.0)?;
        assert!(!view.controls_moving());
        Ok(())
    }

    #[test]
    fn compact_press_fades_when_dragged_outside() {
        let mut feedback = Feedback::default();
        let rect = [10.0, 10.0, 30.0, 30.0];
        let mut draw = |dt, inside: bool| {
            feedback.advance(dt);
            feedback.begin(None, false);
            feedback.hovered = inside.then_some(rect);
            feedback.pressed = Some(rect);
            feedback.exact_compact_button("clear", rect).1
        };
        draw(0.0, true);
        assert!(draw(0.1, true) > 0.0);
        draw(0.0, false);
        assert_eq!(draw(0.2, false), 0.0);
    }

    #[test]
    fn button_drag_has_a_fixed_hit_box_and_a_bounded_return() {
        let mut feedback = Feedback::default();
        let rect = [10.0, 10.0, 100.0, 40.0];
        let draw = |feedback: &mut Feedback, dt, point, down: bool| {
            feedback.advance(dt);
            feedback.begin(None, false);
            feedback.hovered = Some(rect);
            feedback.pointer = Some(point);
            feedback.pressed = down.then_some(rect);
            feedback.button("save", (60.0, 30.0), true).3
        };
        draw(&mut feedback, 0.0, (60.0, 30.0), true);
        let held = draw(&mut feedback, 0.1, (100.0, 40.0), true);
        assert!(held.scale < 1.0 && held.offset.0 > 0.0 && held.offset.0 < 4.0);
        assert_eq!(feedback.controls[0].center, (60.0, 30.0));
        draw(&mut feedback, 0.0, (100.0, 40.0), false);
        let released = draw(&mut feedback, 0.10, (100.0, 40.0), false);
        assert!(released.scale > 1.0 && released.offset.0 < 0.0);
        let settled = draw(&mut feedback, 0.25, (100.0, 40.0), false);
        assert_eq!(settled.offset, (0.0, 0.0));
        assert!(!feedback.controls[0].moving());
    }

    #[test]
    fn switch_and_footer_respond_to_hover_press_cancel_and_keyboard_at_every_dpi()
    -> crate::Result<()> {
        for dpi in [96, 120, 144] {
            let mut view = SettingsView::new(dpi)?;
            let mut editor = Editor::new(
                &NotchSettings {
                    enable_notch_border: false,
                    has_seen_cpp26_notice: true,
                    ..NotchSettings::default()
                },
                Section::Appearance,
            );
            view.draw(&editor)?;
            for (rect, action) in view.hits.clone() {
                if !matches!(action, Action::Save(_) | Action::Reset | Action::Toggle(_))
                    || rect[3] < 34.0
                {
                    continue;
                }
                let point = (rect[0] + 8.0, rect[1] + rect[3] * 0.5);
                let idle = view.image.clone();
                assert!(view.control_input(Some(point), None));
                view.draw(&editor)?;
                view.advance_page(&editor, 0.2)?;
                let hovered = view.image.clone();
                if !matches!(action, Action::Toggle(_)) {
                    assert!(idle != hovered);
                }
                assert!(view.control_input(Some(point), Some(rect)));
                view.draw(&editor)?;
                view.advance_page(&editor, 0.15)?;
                assert!(view.image != hovered);
                assert!(view.control_input(None, None));
                view.draw(&editor)?;
                view.advance_page(&editor, 2.0)?;
                assert!(!view.controls_moving());
                assert!(view.image == idle);
                editor.input.keyboard_focus = Some(rect);
                view.draw(&editor)?;
                view.advance_page(&editor, 0.2)?;
                assert!(view.image != idle);
                editor.input.keyboard_focus = None;
                view.draw(&editor)?;
                view.advance_page(&editor, 0.2)?;
            }
            assert!(
                view.hits
                    .iter()
                    .any(|(rect, action)| rect[3] > 34.0 && matches!(action, Action::Toggle(_)))
            );
        }
        Ok(())
    }
    #[test]
    fn collapsibles_dependent_opacity_and_local_badge_snap_then_tween() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Privacy);
        let mut fb = Feedback::default();
        fb.sync(&editor, false);
        assert_eq!(fb.dep_opacity("privacy.network", true, (0.35, 0.260)), 1.0);
        assert_eq!(fb.local_only_badge(false).0, 0.0);
        editor.data.enable_local_only_mode = true;
        fb.sync(&editor, false);
        let mid_dep = fb.dep_opacity("privacy.network", false, (0.35, 0.260));
        assert!((mid_dep - 1.0).abs() < 1e-6);
        fb.advance(0.060);
        let mid_dep = fb.dep_opacity("privacy.network", false, (0.35, 0.260));
        assert!(mid_dep > 0.35 && mid_dep < 1.0);
        let (badge_a, badge_s) = fb.local_only_badge(true);
        assert!(badge_a > 0.0 && badge_a < 1.0 && badge_s > 0.85);
        fb.advance(0.200);
        assert!((fb.dep_opacity("privacy.network", false, (0.35, 0.260)) - 0.35).abs() < 1e-6);
        assert!((fb.local_only_badge(true).0 - 1.0).abs() < 1e-6);
        editor.section = Section::Appearance;
        fb.sync(&editor, false);
        assert_eq!(
            fb.collapsible_pose(CollapsibleKey::IdleWidget, false).0,
            0.0
        );
        editor.data.idle_widget = "time".into();
        fb.sync(&editor, false);
        fb.advance(0.110);
        let (h, op, slide) = fb.collapsible_pose(CollapsibleKey::IdleWidget, true);
        assert!(h > 0.1 && h < 1.0 && op > 0.1 && op < 1.0 && slide < 0.0 && slide > -6.0);
        fb.sync(&editor, true);
        assert_eq!(
            fb.collapsible_pose(CollapsibleKey::IdleWidget, true),
            (1.0, 1.0, 0.0)
        );
    }

    #[test]
    fn collapsible_slide_eases_from_minus_six_when_expanding_only() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Advanced);
        let mut fb = Feedback::default();
        fb.sync(&editor, false);
        editor.data.enable_you_tube_api = true;
        fb.sync(&editor, false);
        assert!((fb.collapsible_pose(CollapsibleKey::YouTubeApiKey, true).2 + 6.0).abs() < 1e-8);
        fb.advance(0.120);
        let mid = fb.collapsible_pose(CollapsibleKey::YouTubeApiKey, true);
        assert!(mid.2 < 0.0 && mid.2 > -6.0);
        fb.advance(0.150);
        assert_eq!(
            fb.collapsible_pose(CollapsibleKey::YouTubeApiKey, true),
            (1.0, 1.0, 0.0)
        );
        editor.data.enable_you_tube_api = false;
        fb.sync(&editor, false);
        fb.advance(0.090);
        let collapsing = fb.collapsible_pose(CollapsibleKey::YouTubeApiKey, false);
        assert!(collapsing.0 > 0.0 && collapsing.0 < 1.0 && collapsing.2.abs() < 1e-9);
    }

    #[test]
    fn expander_child_pose_slides_downward_with_progressive_cascade() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Translation);
        let mut fb = Feedback::default();
        fb.sync(&editor, false);
        editor.model.guide = true;
        fb.sync(&editor, false);
        let (a0, y0) = fb.expander_child_pose(CollapsibleKey::TranslationGuide, 0);
        assert!(a0.abs() < 1e-9 && (y0 + 14.0).abs() < 1e-8);
        fb.advance(0.120);
        let (alpha_first, offset_first) =
            fb.expander_child_pose(CollapsibleKey::TranslationGuide, 0);
        let (alpha_third, offset_third) =
            fb.expander_child_pose(CollapsibleKey::TranslationGuide, 2);
        assert!(offset_first < 0.0 && offset_first > -14.0);
        assert!(alpha_first > alpha_third && offset_third < offset_first);
        fb.advance(1.500);
        assert_eq!(
            fb.expander_child_pose(CollapsibleKey::TranslationGuide, 3),
            (1.0, 0.0)
        );
    }

    #[test]
    fn local_only_badge_hide_keeps_unit_scale_and_show_uses_back_out() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Privacy);
        let mut fb = Feedback::default();
        fb.sync(&editor, false);
        editor.data.enable_local_only_mode = true;
        fb.sync(&editor, false);
        fb.advance(0.060);
        let (show_a, show_s) = fb.local_only_badge(true);
        let expected_t = back_out_amp(progress(0.060, 0.240), 0.3);
        assert!((show_a - expected_t.clamp(0.0, 1.0)).abs() < 1e-8);
        assert!((show_s - mix(0.85, 1.0, expected_t)).abs() < 1e-8);
        fb.advance(0.250);
        editor.data.enable_local_only_mode = false;
        fb.sync(&editor, false);
        fb.advance(0.090);
        let (hide_a, hide_s) = fb.local_only_badge(false);
        assert!(hide_a > 0.0 && hide_a < 1.0);
        assert!((hide_s - 1.0).abs() < 1e-9);
    }

    #[test]
    fn sliding_preset_lyrics_indicators_accent_tween_and_locale_phases() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Performance);
        let mut fb = Feedback::default();
        fb.sync(&editor, false);
        let base = fb.accent_colors(([215, 217, 222], [228, 230, 235]));
        editor.data.accent_color = "blue".into();
        fb.sync(&editor, false);
        fb.advance(0.090);
        let mid = fb.accent_colors(([139, 168, 200], [174, 193, 216]));
        assert_ne!(mid.0, base.0);
        assert_ne!(mid.0, [139, 168, 200]);
        fb.advance(0.100);
        assert_eq!(
            fb.accent_colors(([139, 168, 200], [174, 193, 216])).0,
            [139, 168, 200]
        );
        assert_eq!(fb.preset_indicator((100.0, 64.0), true), (100.0, 64.0, 1.0));
        fb.preset_indicator((240.0, 82.0), true);
        fb.advance(0.130);
        let (py, ph, _) = fb.preset_indicator((240.0, 82.0), true);
        assert!(py > 100.0 && py < 240.0 && ph > 64.0 && ph < 82.0);
        let _ = fb.lyrics_indicator((300.0, 62.0), LyricsBarMode::Normal);
        let _ = fb.lyrics_indicator((300.0, 62.0), LyricsBarMode::Hidden);
        fb.advance(0.110);
        assert_eq!(
            fb.lyrics_indicator((300.0, 62.0), LyricsBarMode::Hidden).2,
            0.0
        );
        fb.begin_locale_transition("vi".into());
        assert!(fb.advance_locale(0.050).is_none() && fb.locale_pose().1 < 0.0);
        assert_eq!(fb.advance_locale(0.060).as_deref(), Some("vi"));
        assert!(fb.locale_pose().1 > 0.0);
        assert!(fb.advance_locale(0.300).is_none());
        let settled = fb.locale_pose();
        assert!((settled.0 - 1.0).abs() < 1e-6 && settled.1.abs() < 1e-6);
    }

    #[test]
    fn search_model_result_uses_the_same_connecting_animation_as_translation() -> crate::Result<()>
    {
        use crate::settings_editor::ModelStage;
        use crate::translation_models::Operation;
        let mut editor = Editor::new(
            &NotchSettings {
                enable_live_translation: true,
                ..Default::default()
            },
            Section::System,
        );
        let mut view = SettingsView::new(96)?;
        editor.model.operation = Some(Operation::Download);
        editor.model.stage = ModelStage::Connecting;
        editor.input.query = view.locale.get("translation.modelTitle");
        view.draw(&editor)?;
        assert!(view.feedback.translation_progress_pose(0).3.is_some());
        editor.input.query = "no-rows-999999".into();
        view.draw(&editor)?;
        assert!(view.feedback.translation_progress_pose(0).3.is_none());
        Ok(())
    }

    #[test]
    fn translation_progress_shimmer_ready_card_and_setting_badge_motion() {
        use crate::settings_editor::ModelStage;
        use crate::translation_models::Operation;
        let mut editor = Editor::new(&NotchSettings::default(), Section::Translation);
        let mut fb = Feedback::default();
        fb.sync(&editor, false);
        editor.model.operation = Some(Operation::Download);
        editor.model.stage = ModelStage::Connecting;
        editor.model.percent = 0;
        fb.sync(&editor, false);
        fb.advance(0.100);
        let (op, dy, val, shimmer) = fb.translation_progress_pose(0);
        assert!(op > 0.0 && op < 1.0 && dy > 0.0 && val.abs() < 1e-6 && shimmer.is_some());
        editor.model.stage = ModelStage::Downloading;
        editor.model.percent = 60;
        fb.sync(&editor, false);
        fb.advance(0.110);
        let (_, _, mid_val, no_shimmer) = fb.translation_progress_pose(60);
        assert!(mid_val > 10.0 && mid_val < 60.0 && no_shimmer.is_none());
        editor.model.operation = None;
        editor.model.installed = true;
        fb.sync(&editor, false);
        fb.advance(0.120);
        let (rop, rdy) = fb.translation_ready_pose(true);
        assert!(rop > 0.0 && rop < 1.0 && rdy > 0.0);
        editor.notices.unseen_settings.insert("translation.enable");
        fb.sync(&editor, false);
        fb.advance(0.150);
        assert!(
            fb.badge_pose("translation.enable")
                .is_some_and(|(a, s)| a > 0.5 && s > 0.86)
        );
        editor.notices.unseen_settings.clear();
        fb.sync(&editor, false);
        fb.advance(0.200);
        assert!(fb.badge_pose("translation.enable").is_none());
    }

    #[test]
    fn slider_overscroll_and_interactive_controls_progress_and_settle_cleanly() -> crate::Result<()>
    {
        let mut fb = Feedback::default();
        let step = |fb: &mut Feedback, dt: f64, p: f64, open: bool| {
            fb.advance(dt);
            fb.begin(None, false);
            let s = fb.slider("s", (300.0, 200.0), (Slider::Width, p, true));
            let (_, _, _, ch, _) = fb.combo("c", (300.0, 300.0), open);
            (s, ch)
        };
        let (p0, ch0) = step(&mut fb, 0.0, 0.5, false);
        assert!((p0.progress - 0.5).abs() < 1e-6 && ch0.abs() < 1e-6);
        assert!(!fb.controls.iter().any(Control::moving));
        let (p1, ch1) = step(&mut fb, 0.0, 0.8, true);
        assert!((p1.progress - 0.5).abs() < 1e-6 && ch1.abs() < 1e-6);
        assert!(fb.controls.iter().any(Control::moving));
        let (mid, ch_mid) = step(&mut fb, 0.085, 0.8, true);
        assert!(mid.progress > 0.55 && mid.progress < 0.8 && ch_mid > 0.2 && ch_mid < 0.99);
        step(&mut fb, 0.5, 0.8, true);
        fb.set_slider_drag(Some((Slider::Width, 90.0, 300.0)));
        let (pressed, _) = step(&mut fb, 0.0, 0.3, true);
        assert_eq!(pressed.progress, 0.8);
        assert!(fb.release_slider_drag());
        let (gliding, _) = step(&mut fb, 0.05, 0.3, true);
        assert!(gliding.progress > 0.3 && gliding.progress < 0.8);
        step(&mut fb, 0.5, 0.3, true);
        for offset in [150.0, 150.25, 150.5] {
            assert!(fb.set_slider_drag(Some((Slider::Width, offset, 300.0))));
            let (start, _) = step(&mut fb, 0.0, 0.5, true);
            let (following, _) = step(&mut fb, 0.016, 0.5, true);
            assert!(following.progress > start.progress && following.progress < offset / 300.0);
            let (pose, _) = step(&mut fb, 0.5, 0.5, true);
            assert!((pose.progress - offset / 300.0).abs() < 1e-6);
        }
        fb.set_slider_drag(Some((Slider::Width, 360.0, 300.0)));
        let (stretched, _) = step(&mut fb, 0.0, 1.0, true);
        assert!(stretched.scale_x > 1.01 && stretched.scale_y < 0.99 && stretched.dragging);
        let (held, _) = step(&mut fb, 0.18, 1.0, true);
        assert!(held.lift > 0.99);
        assert!(fb.release_slider_drag());
        let (rebound, _) = step(&mut fb, 0.100, 1.0, true);
        assert!((rebound.scale_x - 1.0).abs() > 1e-4 && fb.controls[0].moving());
        let (settled, ch_end) = step(&mut fb, 0.250, 1.0, true);
        assert_eq!(settled.lift, 0.0);
        assert!((settled.scale_x - 1.0).abs() < 1e-6 && (ch_end - 1.0).abs() < 1e-6);
        assert!(!fb.controls.iter().any(Control::moving));
        Ok(())
    }
}

fn apple(t: f64) -> f64 {
    spline(t, (0.32, 0.72), (0.0, 1.0))
}

fn cubic(t: f64) -> f64 {
    1.0 - (1.0 - t).powi(3)
}

fn quad_out(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(2)
}

fn tray_ease(t: f64) -> f64 {
    spline(t, (0.23, 1.0), (0.32, 1.0))
}

fn back_out_amp(t: f64, amplitude: f64) -> f64 {
    let p = 1.0 - t.clamp(0.0, 1.0);
    1.0 - (p.powi(3) - p * amplitude * (p * std::f64::consts::PI).sin())
}

fn back_out(t: f64) -> f64 {
    back_out_amp(t, 0.35)
}

#[derive(Clone, Copy, Default)]
struct Fade {
    from: f64,
    to: f64,
    elapsed: f64,
    duration: f64,
}

impl Fade {
    fn settled(value: f64) -> Self {
        Self {
            from: value,
            to: value,
            elapsed: 0.0,
            duration: 0.0,
        }
    }

    fn moving(self) -> bool {
        self.elapsed < self.duration
    }

    fn value(self, ease: fn(f64) -> f64) -> f64 {
        if self.elapsed >= self.duration {
            return self.to;
        }
        mix(self.from, self.to, ease(self.elapsed / self.duration))
    }

    fn target(&mut self, to: f64, duration: f64, ease: fn(f64) -> f64) {
        if (self.to - to).abs() > f64::EPSILON || duration == 0.0 {
            self.from = self.value(ease);
            self.to = to;
            self.elapsed = 0.0;
            self.duration = if (self.from - to).abs() < 0.001 {
                0.0
            } else {
                duration
            };
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct SliderPose {
    pub progress: f64,
    pub hover: f64,
    pub lift: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub anchor_x: f64,
    pub focused: bool,
    pub dragging: bool,
}

#[derive(Clone, Copy)]
struct SpringRelease {
    from_x: f64,
    from_y: f64,
    elapsed: f64,
}

impl SpringRelease {
    const DURATION: f64 = 0.260;

    fn scale(self) -> (f64, f64) {
        let ease = back_out(progress(self.elapsed, Self::DURATION));
        (mix(self.from_x, 1.0, ease), mix(self.from_y, 1.0, ease))
    }

    fn moving(self) -> bool {
        self.elapsed < Self::DURATION
    }
}

#[derive(Clone)]
struct SliderMotion {
    id: Slider,
    glide: SpringState,
    target: f64,
    tracking: bool,
    lift: Fade,
    scale_x: f64,
    scale_y: f64,
    anchor_x: f64,
    release: Option<SpringRelease>,
}

impl SliderMotion {
    fn new(id: Slider, initial: f64) -> Self {
        Self {
            id,
            glide: SpringState::rest(initial * 100.0),
            target: initial * 100.0,
            tracking: false,
            lift: Fade::settled(0.0),
            scale_x: 1.0,
            scale_y: 1.0,
            anchor_x: 0.5,
            release: None,
        }
    }

    fn advance(&mut self, seconds: f64) {
        let (response, damping) = if self.tracking {
            (0.10, 0.78)
        } else {
            (0.23, 0.84)
        };
        self.glide.step(self.target, response, damping, seconds);
        self.lift.elapsed += seconds;
        if let Some(release) = &mut self.release {
            release.elapsed += seconds;
            if !release.moving() {
                self.release = None;
                self.anchor_x = 0.5;
            }
        }
    }

    fn moving(&self) -> bool {
        self.glide.value != self.target
            || self.glide.velocity != 0.0
            || self.lift.moving()
            || self.release.is_some_and(SpringRelease::moving)
    }

    fn apply_drag(&mut self, drag: SliderDrag, reduced: bool) {
        let mode = if reduced {
            MotionMode::Reduced
        } else {
            MotionMode::Normal
        };
        let (sx, sy) = elastic_slider_overscroll(drag.overflow, drag.usable_width, mode);
        self.scale_x = sx;
        self.scale_y = sy;
        self.anchor_x = if drag.overflow < -0.5 {
            1.0
        } else if drag.overflow > 0.5 {
            0.0
        } else {
            0.5
        };
        self.release = None;
    }

    fn update_targets(&mut self, target: f64, (dragging, onscreen): (bool, bool), reduced: bool) {
        let target = target * 100.0;
        if reduced || !onscreen {
            self.glide = SpringState::rest(target);
            self.tracking = false;
        } else if dragging {
            if self.lift.to == 0.0 {
                self.tracking = false;
            } else if target != self.target {
                self.tracking = true;
            }
        } else if self.lift.to == 0.0 && target != self.target {
            self.tracking = false;
        }
        self.target = target;
        let duration = if reduced {
            0.0
        } else if dragging {
            0.16
        } else {
            0.2
        };
        self.lift.target(f64::from(dragging), duration, cubic);
    }

    fn pose(&self, hover: f64, (focused, dragging): (bool, bool)) -> SliderPose {
        let (scale_x, scale_y, anchor_x) = self.scale(dragging);
        SliderPose {
            progress: (self.glide.value / 100.0).clamp(0.0, 1.0),
            hover,
            lift: self.lift.value(cubic),
            scale_x,
            scale_y,
            anchor_x,
            focused,
            dragging,
        }
    }

    fn scale(&self, dragging: bool) -> (f64, f64, f64) {
        if dragging {
            (self.scale_x, self.scale_y, self.anchor_x)
        } else if let Some(release) = self.release {
            let (sx, sy) = release.scale();
            (sx, sy, self.anchor_x)
        } else {
            (1.0, 1.0, 0.5)
        }
    }
}

#[derive(Clone, Default)]
struct StarPulse {
    active: bool,
    elapsed: f64,
}

impl StarPulse {
    fn set_active(&mut self, active: bool) {
        if self.active != active {
            self.active = active;
            self.elapsed = 0.0;
        }
    }

    fn advance(&mut self, seconds: f64) {
        if self.active && seconds > 0.0 {
            self.elapsed = (self.elapsed + seconds) % 9.6;
        }
    }

    fn pose(&self) -> (f64, f64, f64) {
        if !self.active {
            return (1.0, 0.0, 0.8);
        }
        let scale_t = 0.5 * (1.0 - (std::f64::consts::PI * self.elapsed / 1.6).cos());
        let angle_t = 0.5 * (1.0 - (std::f64::consts::PI * self.elapsed / 2.4).cos());
        (
            mix(0.92, 1.14, scale_t),
            mix(-8.0, 8.0, angle_t).to_radians(),
            mix(0.4, 0.95, scale_t),
        )
    }
}

#[derive(Clone)]
struct Thumb {
    position: SpringState,
    lift: SpringState,
    chase: SpringState,
    home: f64,
    step: f64,
    held: bool,
    drag: Option<f64>,
}

impl Thumb {
    fn new(home: f64, step: f64) -> Self {
        Self {
            position: SpringState::rest(home),
            lift: SpringState::default(),
            chase: SpringState::default(),
            home,
            step,
            held: false,
            drag: None,
        }
    }

    fn target(&mut self, home: f64, held: bool, drag: Option<f64>, reduced: bool) {
        if reduced {
            *self = Self::new(home, self.step);
            return;
        }
        if home != self.home && self.lift.value < 0.3 && self.position.velocity == 0.0 {
            self.lift.value = 0.31;
        }
        self.home = home;
        self.held = held;
        self.drag = drag;
    }

    fn moving(&self) -> bool {
        self.position.value != self.drag.unwrap_or(self.home)
            || self.position.velocity != 0.0
            || self.lift.value != f64::from(self.held)
            || self.lift.velocity != 0.0
            || self.chase.velocity != 0.0
            || self.chase.value != 0.0
    }

    fn advance(&mut self, seconds: f64) {
        let mut remaining = seconds.clamp(0.0, 3.0);
        let (response, damping) = if self.drag.is_some() {
            (0.13, 0.90)
        } else if self.step == 20.0 {
            (0.30, 0.82)
        } else {
            (0.36, 0.80)
        };
        let target = self.drag.unwrap_or(self.home);
        while remaining > 0.0 && self.moving() {
            let dt = remaining.min(1.0 / 120.0);
            remaining -= dt;
            self.position.step(target, response, damping, dt);
            let far = (self.position.value - target).abs() > self.step.max(36.0) * 0.18;
            if self.held || (far && self.lift.value > 0.3) {
                self.lift.step(1.0, 0.27, 0.72, dt);
            } else {
                self.lift.step(0.0, 0.36, 0.76, dt);
            }
            self.chase
                .step(self.position.velocity.abs(), 0.628, 0.5, dt);
            if self.position.velocity == 0.0
                && self.chase.velocity.abs() + self.chase.value.abs() * 10.0 < 1.0
            {
                self.chase = SpringState::default();
            }
        }
    }

    fn pose(&self) -> [f64; 4] {
        let lift = self.lift.value.max(0.0);
        let acceleration = if self.step == 20.0 { 2400.0 } else { 3200.0 };
        let stretch =
            1.0 + 0.159 * (self.chase.velocity / acceleration).tanh() * (0.2 + 0.8 * lift.min(1.0));
        [
            self.position.value,
            stretch,
            lift,
            (self.position.value / self.step).clamp(0.0, 1.0),
        ]
    }
}

#[derive(Clone)]
struct Control {
    key: String,
    center: (f64, f64),
    visible: bool,
    hover: Fade,
    press: Fade,
    spring: ButtonSpring,
    now: f64,
    state: Option<Fade>,
    switch: Option<Thumb>,
    slider: Option<SliderMotion>,
}

impl Control {
    fn transform(
        &mut self,
        (hover, held): (bool, bool),
        point: Option<(f64, f64)>,
        reduced: bool,
        down: f64,
    ) -> ButtonTransform {
        self.spring.set(hover, held, (self.now, reduced));
        if let Some(point) = point {
            self.spring.drag(point);
        }
        self.spring.transform(self.now, down)
    }

    fn moving(&self) -> bool {
        self.hover.moving()
            || self.press.moving()
            || self.spring.animating(self.now)
            || self.state.is_some_and(Fade::moving)
            || self.switch.as_ref().is_some_and(Thumb::moving)
            || self.slider.as_ref().is_some_and(SliderMotion::moving)
    }
}

// Only the appearance controls trigger the preview border, even when the
// account status changes during the same frame.
#[derive(Clone, PartialEq)]
struct UsageAppearance {
    visible: [bool; 6],
    choices: [bool; 4],
    colors: [Option<Color>; 2],
    bar_height: i32,
    motion: i32,
}

impl UsageAppearance {
    fn current(editor: &Editor) -> Option<Self> {
        let data = &editor.data;
        if editor.section != Section::AiUsage
            || editor.searching()
            || !data.enable_ai_usage_monitoring
        {
            return None;
        }
        Some(Self {
            visible: [
                data.ai_usage_show_codex,
                data.ai_usage_show_claude,
                data.ai_usage_show_weekly,
                data.ai_usage_show_resets,
                data.ai_usage_show_plan,
                data.ai_usage_show_logos,
            ],
            choices: [
                data.ai_usage_claude_first,
                data.ai_usage_compact,
                data.ai_usage_show_used_percent,
                data.ai_usage_status_colors,
            ],
            colors: [
                color(&data.ai_usage_codex_color),
                color(&data.ai_usage_claude_color),
            ],
            bar_height: data.ai_usage_bar_height,
            motion: data.ai_usage_motion_intensity,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CollapsibleKey {
    NotchBorder,
    IdleWidget,
    IdleClock,
    LiquidGlass,
    YouTubeApiKey,
    TranslationGuide,
    TranslationTuning,
}

#[derive(Clone)]
struct BorderOptions {
    expanded: bool,
    elapsed: f64,
    from_opacity: f64,
}

impl BorderOptions {
    fn pose(&self) -> (f64, f64, f64) {
        if self.expanded {
            let height = cubic(progress(self.elapsed, 0.220));
            let t = cubic(progress(self.elapsed, 0.240));
            (height, mix(self.from_opacity, 1.0, t), -6.0 * (1.0 - t))
        } else {
            let height = (1.0 - progress(self.elapsed, 0.180)).powi(2);
            (height, self.from_opacity * height, 0.0)
        }
    }

    fn moving(&self) -> bool {
        self.elapsed < if self.expanded { 0.240 } else { 0.180 }
    }
}

const ZERO_CASCADE_STEP: vnotch_core::platform::ProgressiveBlurStep =
    vnotch_core::platform::ProgressiveBlurStep {
        delay_ms: 0,
        fade_duration_ms: 0,
        slide_duration_ms: 0,
        blur_duration_ms: 0,
        start_blur_radius: 0.0,
        start_opacity: 0.0,
        start_translate_y: 0.0,
    };

#[derive(Clone)]
struct ExpanderReveal {
    key: CollapsibleKey,
    elapsed: f64,
    steps: Vec<vnotch_core::platform::ProgressiveBlurStep>,
}

impl ExpanderReveal {
    fn new(key: CollapsibleKey) -> Self {
        use vnotch_core::platform::{
            ProgressiveBlurCascadeInput, compute_progressive_blur_cascade,
        };
        let count = match key {
            CollapsibleKey::TranslationGuide => 4,
            _ => 1 + crate::settings_editor::TUNING.len(),
        };
        let mut steps = vec![ZERO_CASCADE_STEP; count];
        let _ = compute_progressive_blur_cascade(
            ProgressiveBlurCascadeInput {
                item_count: i32::try_from(count).unwrap_or(0),
                base_delay_ms: 0,
                direction: -1,
                is_menu_list: false,
            },
            &mut steps,
        );
        Self {
            key,
            elapsed: 0.0,
            steps,
        }
    }

    fn done(&self) -> bool {
        let end_ms = self
            .steps
            .last()
            .map_or(0.0, |s| f64::from(s.delay_ms + s.slide_duration_ms));
        self.elapsed * 1000.0 >= end_ms
    }

    fn pose(&self, index: usize) -> (f64, f64) {
        let Some(step) = self.steps.get(index).or_else(|| self.steps.last()) else {
            return (1.0, 0.0);
        };
        if step.slide_duration_ms == 0 {
            return (1.0, 0.0);
        }
        let slide = super::entrance::Slide::new(
            self.elapsed * 1000.0 - f64::from(step.delay_ms),
            f64::from(step.fade_duration_ms),
            f64::from(step.slide_duration_ms),
            step.start_translate_y,
        );
        (slide.opacity, slide.y)
    }
}

#[derive(Clone)]
struct DepFade {
    key: &'static str,
    enabled: bool,
    fade: Fade,
    tray: bool,
}

impl DepFade {
    fn value(&self) -> f64 {
        self.fade.value(if self.tray { tray_ease } else { cubic })
    }
}

#[derive(Clone, Default)]
struct LocalOnlyBadge {
    active: bool,
    elapsed: f64,
    from_opacity: f64,
    initialized: bool,
}

impl LocalOnlyBadge {
    fn sync(&mut self, (active, reduced): (bool, bool)) {
        if !self.initialized || reduced {
            self.active = active;
            self.elapsed = 1.0;
            self.from_opacity = f64::from(active);
            self.initialized = true;
            return;
        }
        if self.active != active {
            self.from_opacity = self.pose().0;
            self.active = active;
            self.elapsed = 0.0;
        }
    }

    fn pose(&self) -> (f64, f64) {
        if self.active {
            let t = back_out_amp(progress(self.elapsed, 0.240), 0.3);
            (
                mix(self.from_opacity, 1.0, t.clamp(0.0, 1.0)),
                mix(0.85, 1.0, t),
            )
        } else {
            let t = quad_out(progress(self.elapsed, 0.180));
            (mix(self.from_opacity, 0.0, t), 1.0)
        }
    }

    fn moving(&self) -> bool {
        self.initialized && self.elapsed < if self.active { 0.240 } else { 0.180 }
    }
}

#[derive(Clone, Default)]
struct SlidingBar {
    active: bool,
    from_y: f64,
    to_y: f64,
    from_h: f64,
    to_h: f64,
    elapsed: f64,
    duration: f64,
    opacity: Fade,
    tray: bool,
    initialized: bool,
}

impl SlidingBar {
    fn pose(&self) -> (f64, f64, f64) {
        let t = if self.duration <= 0.0 || self.elapsed >= self.duration {
            1.0
        } else {
            let p = progress(self.elapsed, self.duration);
            if self.tray { tray_ease(p) } else { cubic(p) }
        };
        let y = mix(self.from_y, self.to_y, t);
        let h = mix(self.from_h, self.to_h, t);
        let op = self
            .opacity
            .value(if self.tray { tray_ease } else { cubic });
        (y, h, op)
    }

    fn update(&mut self, (y, h): (f64, f64), (visible, tray): (bool, bool), dur: f64) {
        self.tray = tray;
        if !self.initialized || dur <= 0.0 {
            self.initialized = true;
            self.active = visible;
            self.from_y = y;
            self.to_y = y;
            self.from_h = h;
            self.to_h = h;
            self.elapsed = 1.0;
            self.duration = 0.0;
            self.opacity = Fade::settled(f64::from(visible));
            return;
        }
        let (cur_y, cur_h, _) = self.pose();
        if (self.to_y - y).abs() > 0.5 || (self.to_h - h).abs() > 0.5 {
            self.from_y = cur_y;
            self.to_y = y;
            self.from_h = cur_h;
            self.to_h = h;
            self.elapsed = 0.0;
            self.duration = dur;
        }
        let op_dur = if visible { 0.160 } else { 0.100 };
        self.opacity.target(
            f64::from(visible),
            op_dur,
            if tray { tray_ease } else { cubic },
        );
        self.active = visible;
    }

    fn advance(&mut self, dt: f64) {
        if self.duration > 0.0 && self.elapsed < self.duration {
            self.elapsed = (self.elapsed + dt).min(self.duration);
        }
        self.opacity.elapsed += dt;
    }

    fn moving(&self) -> bool {
        (self.duration > 0.0 && self.elapsed < self.duration) || self.opacity.moving()
    }
}

#[derive(Clone)]
struct PresetRowExtra {
    id: i32,
    accent_scale: Fade,
    active_x: Fade,
    rollback_x: Fade,
    enter_y: Fade,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CollapsibleState {
    Inactive,
    Collapsed,
    Expanded,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LyricsBarMode {
    Hidden,
    Normal,
    Reorder,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PresetKind {
    Regular,
    Backup,
}

impl PresetRowExtra {
    fn new(id: i32, active: bool, enter: Option<f64>) -> Self {
        Self {
            id,
            accent_scale: Fade::settled(if active { 1.0 } else { 0.35 }),
            active_x: Fade::settled(if active { 0.0 } else { 8.0 }),
            rollback_x: Fade::settled(if active { -6.0 } else { 0.0 }),
            enter_y: enter.map_or_else(
                || Fade::settled(0.0),
                |dur| Fade {
                    from: -8.0,
                    to: 0.0,
                    elapsed: 0.0,
                    duration: dur,
                },
            ),
        }
    }

    fn update(&mut self, (active, reduced): (bool, bool)) {
        let dur = if reduced {
            0.0
        } else if active {
            0.240
        } else {
            0.160
        };
        self.accent_scale
            .target(if active { 1.0 } else { 0.35 }, dur, tray_ease);
        self.active_x
            .target(if active { 0.0 } else { 8.0 }, dur, tray_ease);
        self.rollback_x
            .target(if active { -6.0 } else { 0.0 }, dur, tray_ease);
    }

    fn advance(&mut self, dt: f64) {
        self.accent_scale.elapsed += dt;
        self.active_x.elapsed += dt;
        self.rollback_x.elapsed += dt;
        self.enter_y.elapsed += dt;
    }

    fn moving(&self) -> bool {
        self.accent_scale.moving()
            || self.active_x.moving()
            || self.rollback_x.moving()
            || self.enter_y.moving()
    }
}

#[derive(Clone, Copy)]
pub(super) struct PresetRowPose {
    pub accent_scale: f64,
    pub active_x: f64,
    pub rollback_x: f64,
    pub enter_y: f64,
    pub enter_alpha: f64,
}

#[derive(Clone, Default)]
struct TranslationCards {
    flags: u8,
    progress_enter: Fade,
    progress_value: Fade,
    ready_enter: Fade,
    shimmer: f64,
}

impl TranslationCards {
    const PROGRESS_ON: u8 = 1 << 0;
    const READY_ON: u8 = 1 << 1;
    const PULSING: u8 = 1 << 2;
    const INITIALIZED: u8 = 1 << 3;

    fn has(&self, mask: u8) -> bool {
        self.flags & mask != 0
    }

    fn set(&mut self, mask: u8, on: bool) {
        if on {
            self.flags |= mask;
        } else {
            self.flags &= !mask;
        }
    }

    fn snap(&mut self, (prog_on, ready_on): (bool, bool), pct: f64) {
        self.set(Self::INITIALIZED, true);
        self.set(Self::PROGRESS_ON, prog_on);
        self.set(Self::READY_ON, ready_on);
        self.progress_enter = Fade::settled(f64::from(prog_on));
        self.progress_value = Fade::settled(pct);
        self.ready_enter = Fade::settled(f64::from(ready_on));
        self.shimmer = 0.0;
    }

    fn enter_fade(on: bool, duration: f64) -> Fade {
        if on {
            Fade {
                from: 0.0,
                to: 1.0,
                elapsed: 0.0,
                duration,
            }
        } else {
            Fade::settled(0.0)
        }
    }

    fn sync(&mut self, editor: &Editor, reduced: bool) {
        let job = editor.model.operation;
        let prog_on = job.is_some_and(|op| op != crate::translation_models::Operation::Check);
        let ready_on = !prog_on && editor.model.installed;
        let pct = f64::from(editor.model.percent);
        self.set(
            Self::PULSING,
            prog_on && editor.model.stage.pulsing() && !reduced,
        );
        if !self.has(Self::INITIALIZED) || reduced {
            self.snap((prog_on, ready_on), pct);
            return;
        }
        if prog_on != self.has(Self::PROGRESS_ON) {
            self.set(Self::PROGRESS_ON, prog_on);
            self.progress_enter = Self::enter_fade(prog_on, 0.200);
            self.progress_value = Fade::settled(pct);
            self.shimmer = 0.0;
        } else if prog_on {
            self.progress_value.target(pct, 0.220, quad_out);
        }
        if ready_on != self.has(Self::READY_ON) {
            self.set(Self::READY_ON, ready_on);
            self.ready_enter = Self::enter_fade(ready_on, 0.240);
        }
    }

    fn advance(&mut self, dt: f64) {
        self.progress_enter.elapsed += dt;
        self.progress_value.elapsed += dt;
        self.ready_enter.elapsed += dt;
        if self.has(Self::PULSING) {
            self.shimmer = (self.shimmer + dt) % 1.200;
        }
    }

    fn moving(&self) -> bool {
        self.has(Self::PULSING)
            || self.progress_enter.moving()
            || self.progress_value.moving()
            || self.ready_enter.moving()
    }
}

#[derive(Clone, Copy)]
struct AccentTween {
    from: (Color, Color),
    to: (Color, Color),
    elapsed: f64,
    initialized: bool,
}

impl Default for AccentTween {
    fn default() -> Self {
        Self {
            from: ([215, 217, 222], [228, 230, 235]),
            to: ([215, 217, 222], [228, 230, 235]),
            elapsed: 0.180,
            initialized: false,
        }
    }
}

impl AccentTween {
    fn sync(&mut self, target: (Color, Color), reduced: bool) {
        if !self.initialized || reduced {
            self.from = target;
            self.to = target;
            self.elapsed = 0.180;
            self.initialized = true;
            return;
        }
        if self.to != target {
            self.from = self.colors();
            self.to = target;
            self.elapsed = 0.0;
        }
    }

    fn colors(self) -> (Color, Color) {
        if self.elapsed >= 0.180 {
            return self.to;
        }
        let t = cubic(progress(self.elapsed, 0.180));
        (
            crate::motion::blend_rgb(self.from.0, self.to.0, t),
            crate::motion::blend_rgb(self.from.1, self.to.1, t),
        )
    }

    fn moving(self) -> bool {
        self.initialized && self.elapsed < 0.180
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum LocalePhase {
    #[default]
    Idle,
    Out,
    In,
}

#[derive(Clone, Default)]
struct LocaleTransition {
    phase: LocalePhase,
    elapsed: f64,
    pending_lang: Option<String>,
}

impl LocaleTransition {
    fn begin(&mut self, lang: String) {
        self.phase = LocalePhase::Out;
        self.elapsed = 0.0;
        self.pending_lang = Some(lang);
    }

    fn advance(&mut self, dt: f64) -> Option<String> {
        if self.phase == LocalePhase::Idle {
            return None;
        }
        self.elapsed += dt;
        let mut switched = None;
        if self.phase == LocalePhase::Out && self.elapsed >= 0.100 {
            self.phase = LocalePhase::In;
            self.elapsed -= 0.100;
            switched = self.pending_lang.take();
        }
        if self.phase == LocalePhase::In && self.elapsed >= 0.260 {
            self.phase = LocalePhase::Idle;
            self.elapsed = 0.0;
        }
        switched
    }

    fn pose(&self) -> (f64, f64) {
        match self.phase {
            LocalePhase::Idle => (1.0, 0.0),
            LocalePhase::Out => {
                let t = quad_out(progress(self.elapsed, 0.100));
                (1.0 - t, -6.0 * t)
            }
            LocalePhase::In => (
                quad_out(progress(self.elapsed, 0.220)),
                6.0 * (1.0 - quad_out(progress(self.elapsed, 0.260))),
            ),
        }
    }

    fn moving(&self) -> bool {
        self.phase != LocalePhase::Idle
    }
}

#[derive(Clone, Copy, Default)]
enum BadgeAnim {
    #[default]
    Hidden,
    Entering(f64),
    Visible,
    Dismissing {
        elapsed: f64,
        from_alpha: f64,
        from_scale: f64,
    },
}

impl BadgeAnim {
    fn pose(self) -> Option<(f64, f64)> {
        match self {
            Self::Hidden => None,
            Self::Visible => Some((1.0, 1.0)),
            Self::Entering(e) => {
                let t = crate::motion::exponential(progress(e, 0.300), 6.0);
                Some((t, mix(0.86, 1.0, t)))
            }
            Self::Dismissing {
                elapsed,
                from_alpha,
                from_scale,
            } => {
                let t = crate::motion::exponential(progress(elapsed, 0.180), 6.0);
                Some((mix(from_alpha, 0.0, t), mix(from_scale, 0.9, t)))
            }
        }
    }

    fn sync(&mut self, (show, reduced): (bool, bool)) {
        match (*self, show) {
            (Self::Hidden, true) => {
                *self = if reduced {
                    Self::Visible
                } else {
                    Self::Entering(0.0)
                };
            }
            (Self::Entering(_) | Self::Visible, false) => {
                if reduced {
                    *self = Self::Hidden;
                } else if let Some((from_alpha, from_scale)) = self.pose() {
                    *self = Self::Dismissing {
                        elapsed: 0.0,
                        from_alpha,
                        from_scale,
                    };
                }
            }
            _ => {}
        }
    }

    fn advance(&mut self, dt: f64) {
        match self {
            Self::Entering(e) => {
                *e += dt;
                if *e >= 0.300 {
                    *self = Self::Visible;
                }
            }
            Self::Dismissing { elapsed, .. } => {
                *elapsed += dt;
                if *elapsed >= 0.180 {
                    *self = Self::Hidden;
                }
            }
            _ => {}
        }
    }

    fn moving(self) -> bool {
        matches!(self, Self::Entering(_) | Self::Dismissing { .. })
    }
}

#[derive(Clone, Copy)]
struct SliderDrag {
    slider: Slider,
    progress: f64,
    overflow: f64,
    usable_width: f64,
}

#[derive(Clone, Default)]
pub(super) struct Feedback {
    section_scope: Option<(Section, bool)>,
    collapsibles: Vec<(CollapsibleKey, BorderOptions)>,
    expander_reveal: Option<ExpanderReveal>,
    deps: Vec<DepFade>,
    local_badge: LocalOnlyBadge,
    preset_bar: SlidingBar,
    lyrics_bar: SlidingBar,
    preset_rows: Vec<PresetRowExtra>,
    had_backup_row: bool,
    translation_cards: TranslationCards,
    accent: AccentTween,
    locale_turn: LocaleTransition,
    badges: std::collections::BTreeMap<&'static str, BadgeAnim>,
    badge_titles: Vec<(Rect, &'static str)>,
    usage: Option<UsageAppearance>,
    flash_remaining: f64,
    controls: Vec<Control>,
    star: StarPulse,
    slider_drag: Option<SliderDrag>,
    pointer_focus: Option<Rect>,
    grab: Option<f64>,
    pointer: Option<(f64, f64)>,
    hovered: Option<Rect>,
    pressed: Option<Rect>,
    focused: Option<Rect>,
    reduced: bool,
}

impl Feedback {
    pub(super) fn begin(&mut self, focused: Option<Rect>, reduced: bool) {
        if focused != self.pointer_focus {
            self.pointer_focus = None;
        }
        self.focused = focused;
        self.reduced = reduced;
        if reduced {
            self.star.set_active(false);
        }
        self.badge_titles.clear();
        self.controls.retain_mut(|c| std::mem::take(&mut c.visible));
    }

    fn sync_collapsible(
        &mut self,
        key: CollapsibleKey,
        state: CollapsibleState,
        reduced: bool,
    ) -> bool {
        let expanded = match state {
            CollapsibleState::Inactive => {
                self.collapsibles.retain(|(k, _)| *k != key);
                return false;
            }
            CollapsibleState::Collapsed => false,
            CollapsibleState::Expanded => true,
        };
        if let Some((_, entry)) = self.collapsibles.iter_mut().find(|(k, _)| *k == key) {
            if reduced {
                entry.expanded = expanded;
                entry.elapsed = 1.0;
                entry.from_opacity = f64::from(expanded);
                return false;
            }
            if entry.expanded != expanded {
                entry.from_opacity = entry.pose().1;
                entry.expanded = expanded;
                entry.elapsed = 0.0;
                return expanded;
            }
            return false;
        }
        self.collapsibles.push((
            key,
            BorderOptions {
                expanded,
                elapsed: 1.0,
                from_opacity: f64::from(expanded),
            },
        ));
        false
    }

    fn collapsible_state(editor: &Editor, sec: Section, open: bool) -> CollapsibleState {
        let showing = if editor.searching() {
            matches!(sec, Section::Appearance | Section::Translation)
        } else {
            editor.section == sec
        };
        if !showing {
            CollapsibleState::Inactive
        } else if open {
            CollapsibleState::Expanded
        } else {
            CollapsibleState::Collapsed
        }
    }

    fn sync_section_collapsibles(&mut self, editor: &Editor, reduced: bool) {
        use CollapsibleKey as K;
        use Section as S;
        let d = &editor.data;
        let idle = d.notch_appearance();
        let show_idle = idle.show_time || idle.show_weather;
        let glass = d.notch_style.eq_ignore_ascii_case("liquidglass");
        for (key, sec, open) in [
            (K::NotchBorder, S::Appearance, d.enable_notch_border),
            (K::IdleWidget, S::Appearance, show_idle),
            (K::IdleClock, S::Appearance, idle.show_time),
            (K::LiquidGlass, S::Skins, glass),
            (K::YouTubeApiKey, S::Advanced, d.enable_you_tube_api),
        ] {
            self.sync_collapsible(key, Self::collapsible_state(editor, sec, open), reduced);
        }
        for (key, open) in [
            (K::TranslationGuide, editor.model.guide),
            (K::TranslationTuning, editor.model.tuning),
        ] {
            let state = Self::collapsible_state(editor, S::Translation, open);
            if self.sync_collapsible(key, state, reduced) && !reduced {
                self.expander_reveal = Some(ExpanderReveal::new(key));
            }
        }
    }

    fn reset_scope(&mut self, scope: (Section, bool), has_backup: bool) {
        self.section_scope = Some(scope);
        self.deps.clear();
        self.local_badge.initialized = false;
        self.preset_bar.initialized = false;
        self.lyrics_bar.initialized = false;
        self.preset_rows.clear();
        self.had_backup_row = has_backup;
        self.translation_cards
            .set(TranslationCards::INITIALIZED, false);
        self.expander_reveal = None;
    }

    fn sync_badges_and_cards(&mut self, editor: &Editor, reduced: bool) {
        let scope = (editor.section, editor.searching());
        if self.section_scope != Some(scope) {
            self.reset_scope(scope, editor.notices.backup_time.is_some());
        }
        let (_, accent, strong) = super::swatch(editor);
        self.accent.sync((accent, strong), reduced);
        if editor.section == Section::Privacy && !editor.searching() {
            self.local_badge
                .sync((editor.data.enable_local_only_mode, reduced));
        }
        if editor.section == Section::Translation && !editor.searching() {
            self.translation_cards.sync(editor, reduced);
        } else {
            self.translation_cards.set(TranslationCards::PULSING, false);
        }
        let unseen = &editor.notices.unseen_settings;
        for &key in unseen {
            self.badges.entry(key).or_default();
        }
        self.badges.retain(|key, badge| {
            badge.sync((unseen.contains(*key), reduced));
            !matches!(badge, BadgeAnim::Hidden)
        });
    }

    pub(super) fn sync(&mut self, editor: &Editor, reduced: bool) {
        if reduced
            || self
                .section_scope
                .is_some_and(|s| s != (editor.section, editor.searching()))
            || self
                .locale_turn
                .pending_lang
                .as_ref()
                .is_some_and(|target| target != &editor.data.language)
        {
            self.locale_turn = LocaleTransition::default();
        }
        self.sync_badges_and_cards(editor, reduced);
        self.sync_section_collapsibles(editor, reduced);
        let current = UsageAppearance::current(editor);
        if reduced || current.as_ref().is_none_or(|usage| usage.motion <= 0) {
            self.flash_remaining = 0.0;
        } else if self.usage.is_some() && self.usage != current {
            self.flash_remaining = 0.420;
        }
        self.usage = current;
    }

    pub(super) fn collapsible_pose(&self, key: CollapsibleKey, enabled: bool) -> (f64, f64, f64) {
        self.collapsibles.iter().find(|(k, _)| *k == key).map_or(
            (f64::from(enabled), f64::from(enabled), 0.0),
            |(_, state)| state.pose(),
        )
    }

    pub(super) fn border_pose(&self, enabled: bool) -> (f64, f64) {
        let (h, op, _) = self.collapsible_pose(CollapsibleKey::NotchBorder, enabled);
        (h, op)
    }

    pub(super) fn expander_child_pose(&self, key: CollapsibleKey, index: usize) -> (f64, f64) {
        let Some(reveal) = &self.expander_reveal else {
            return (1.0, 0.0);
        };
        if reveal.key != key || self.reduced {
            return (1.0, 0.0);
        }
        reveal.pose(index)
    }

    pub(super) fn dep_opacity(
        &mut self,
        key: &'static str,
        enabled: bool,
        (dim, dur): (f64, f64),
    ) -> f64 {
        let target = if enabled { 1.0 } else { dim };
        let tray = (dur - 0.140).abs() < 0.005;
        if let Some(entry) = self.deps.iter_mut().find(|d| d.key == key) {
            if entry.enabled != enabled || self.reduced {
                entry.enabled = enabled;
                let step_dur = if self.reduced { 0.0 } else { dur };
                entry
                    .fade
                    .target(target, step_dur, if tray { tray_ease } else { cubic });
            }
            return entry.value();
        }
        self.deps.push(DepFade {
            key,
            enabled,
            fade: Fade::settled(target),
            tray,
        });
        target
    }

    pub(super) fn local_only_badge(&self, enabled: bool) -> (f64, f64) {
        if self.local_badge.initialized {
            self.local_badge.pose()
        } else {
            (f64::from(enabled), 1.0)
        }
    }

    pub(super) fn accent_colors(&self, fallback: (Color, Color)) -> (Color, Color) {
        if self.accent.initialized {
            self.accent.colors()
        } else {
            fallback
        }
    }

    pub(super) fn preset_indicator(&mut self, rect: (f64, f64), visible: bool) -> (f64, f64, f64) {
        let dur = if self.reduced { 0.0 } else { 0.260 };
        self.preset_bar.update(rect, (visible, true), dur);
        self.preset_bar.pose()
    }

    pub(super) fn lyrics_indicator(
        &mut self,
        rect: (f64, f64),
        mode: LyricsBarMode,
    ) -> (f64, f64, f64) {
        let visible = mode != LyricsBarMode::Hidden;
        let dur = if self.reduced {
            0.0
        } else if mode == LyricsBarMode::Reorder {
            0.220
        } else {
            0.240
        };
        self.lyrics_bar.update(rect, (visible, false), dur);
        self.lyrics_bar.pose()
    }

    pub(super) fn preset_row_extra(
        &mut self,
        id: i32,
        active: bool,
        kind: PresetKind,
    ) -> PresetRowPose {
        let is_backup = kind == PresetKind::Backup;
        let enter_dur = (is_backup && !self.had_backup_row && !self.reduced).then_some(0.240);
        if is_backup {
            self.had_backup_row = true;
        }
        let row = if let Some(existing) = self.preset_rows.iter_mut().find(|r| r.id == id) {
            existing.update((active, self.reduced));
            existing
        } else {
            self.preset_rows
                .push(PresetRowExtra::new(id, active, enter_dur));
            let last = self.preset_rows.len() - 1;
            &mut self.preset_rows[last]
        };
        let enter_y = row.enter_y.value(tray_ease);
        let enter_alpha = if row.enter_y.duration > 0.0 {
            tray_ease(progress(row.enter_y.elapsed, row.enter_y.duration))
        } else {
            1.0
        };
        PresetRowPose {
            accent_scale: row.accent_scale.value(tray_ease),
            active_x: row.active_x.value(tray_ease),
            rollback_x: row.rollback_x.value(tray_ease),
            enter_y,
            enter_alpha,
        }
    }

    pub(super) fn sync_search_model(&mut self, editor: &Editor) {
        self.translation_cards.sync(editor, self.reduced);
    }

    pub(super) fn translation_progress_pose(&self, percent: u8) -> (f64, f64, f64, Option<f64>) {
        if !self.translation_cards.has(TranslationCards::INITIALIZED) {
            return (1.0, 0.0, f64::from(percent), None);
        }
        let t = self.translation_cards.progress_enter.value(quad_out);
        let val = self.translation_cards.progress_value.value(quad_out);
        let shimmer = self
            .translation_cards
            .has(TranslationCards::PULSING)
            .then_some(self.translation_cards.shimmer / 1.200);
        (t, 6.0 * (1.0 - t), val, shimmer)
    }

    pub(super) fn translation_ready_pose(&self, installed: bool) -> (f64, f64) {
        if !self.translation_cards.has(TranslationCards::INITIALIZED) {
            return (f64::from(installed), 0.0);
        }
        let t = self.translation_cards.ready_enter.value(quad_out);
        (t, 6.0 * (1.0 - t))
    }

    pub(super) fn badge_pose(&self, key: &str) -> Option<(f64, f64)> {
        self.badges.get(key).and_then(|badge| badge.pose())
    }

    pub(super) fn track_badge(&mut self, key: &str, rect: Rect) {
        if let Some((&key, _)) = self.badges.get_key_value(key) {
            self.badge_titles.push((rect, key));
        }
    }

    pub(super) fn badge_for_control(&self, rect: Rect) -> Option<&'static str> {
        self.controls
            .iter()
            .filter(|control| control.visible && contains(rect, control.center))
            .find_map(|control| {
                self.badges
                    .get_key_value(control.key.as_str())
                    .map(|(&key, _)| key)
            })
    }

    pub(super) fn badge_at(&self, point: (f64, f64)) -> Option<&'static str> {
        self.badge_titles
            .iter()
            .rev()
            .find_map(|&(rect, key)| contains(rect, point).then_some(key))
    }

    pub(super) fn begin_locale_transition(&mut self, language: String) {
        self.locale_turn.begin(language);
    }

    pub(super) fn locale_pose(&self) -> (f64, f64) {
        self.locale_turn.pose()
    }

    pub(super) fn fading_out_locale(&self) -> bool {
        self.locale_turn.phase == LocalePhase::Out
    }

    pub(super) fn advance_locale(&mut self, seconds: f64) -> Option<String> {
        self.locale_turn.advance(seconds)
    }

    pub(super) fn usage_border(&self, strong: Color) -> Color {
        let fade = (self.flash_remaining / 0.420).powi(3);
        let ink = crate::canvas::tint(super::WHITE, strong, fade);
        let opacity = mix(24.0, 144.0, fade) / 255.0;
        crate::canvas::tint([7, 7, 9], ink, opacity)
    }

    fn advance_panel_motions(&mut self, seconds: f64) {
        for (_, state) in &mut self.collapsibles {
            state.elapsed += seconds;
        }
        if let Some(reveal) = &mut self.expander_reveal {
            reveal.elapsed += seconds;
            if reveal.done() {
                self.expander_reveal = None;
            }
        }
        for dep in &mut self.deps {
            dep.fade.elapsed += seconds;
        }
        self.local_badge.elapsed += seconds;
        self.preset_bar.advance(seconds);
        self.lyrics_bar.advance(seconds);
        for row in &mut self.preset_rows {
            row.advance(seconds);
        }
        self.translation_cards.advance(seconds);
        self.accent.elapsed = (self.accent.elapsed + seconds).min(0.180);
        for badge in self.badges.values_mut() {
            badge.advance(seconds);
        }
    }

    pub(super) fn advance(&mut self, seconds: f64) {
        let _ = self.advance_locale(seconds);
        self.advance_panel_motions(seconds);
        self.flash_remaining = (self.flash_remaining - seconds).max(0.0);
        for control in &mut self.controls {
            control.now += seconds.max(0.0) * 1000.0;
            control.hover.elapsed += seconds;
            control.press.elapsed += seconds;
            if let Some(state) = &mut control.state {
                state.elapsed += seconds;
            }
            if let Some(switch) = &mut control.switch {
                switch.advance(seconds);
            }
            if let Some(slider) = &mut control.slider {
                slider.advance(seconds);
            }
        }
    }

    pub(super) fn set_star_pulse(&mut self, active: bool) {
        self.star.set_active(active && !self.reduced);
    }

    pub(super) fn advance_star(&mut self, seconds: f64) {
        if self.reduced {
            self.star.set_active(false);
        } else {
            self.star.advance(seconds);
        }
    }

    pub(super) fn star_pose(&self) -> (f64, f64, f64) {
        if self.reduced {
            (1.0, 0.0, 0.8)
        } else {
            self.star.pose()
        }
    }

    pub(super) fn set_slider_drag(&mut self, active: Option<(Slider, f64, f64)>) -> bool {
        let next = active.map(|(slider, offset, usable_width)| {
            let position = offset.clamp(0.0, usable_width);
            SliderDrag {
                slider,
                progress: position / usable_width,
                overflow: offset - position,
                usable_width,
            }
        });
        let changed = match (self.slider_drag, next) {
            (None, None) => false,
            (Some(a), Some(b)) => {
                a.slider != b.slider
                    || (a.progress - b.progress).abs() > f64::EPSILON
                    || (a.overflow - b.overflow).abs() > 0.25
                    || (a.usable_width - b.usable_width).abs() > 0.25
            }
            _ => true,
        };
        self.slider_drag = next;
        changed
    }

    pub(super) fn release_slider_drag(&mut self) -> bool {
        let Some(drag) = self.slider_drag.take() else {
            return false;
        };
        let reduced = self.reduced;
        for control in &mut self.controls {
            let Some(slider) = &mut control.slider else {
                continue;
            };
            if slider.id != drag.slider {
                continue;
            }
            let stretched =
                (slider.scale_x - 1.0).abs() > 0.0005 || (slider.scale_y - 1.0).abs() > 0.0005;
            slider.release = (stretched && !reduced).then_some(SpringRelease {
                from_x: slider.scale_x,
                from_y: slider.scale_y,
                elapsed: 0.0,
            });
            slider.scale_x = 1.0;
            slider.scale_y = 1.0;
            if !stretched || reduced {
                slider.anchor_x = 0.5;
            }
            return true;
        }
        true
    }

    pub(super) fn bound(&self, rect: Rect) -> bool {
        self.controls
            .iter()
            .any(|c| c.visible && contains(rect, c.center))
    }

    fn control(&mut self, key: &str, center: (f64, f64)) -> &mut Control {
        let index = self
            .controls
            .iter()
            .position(|c| !c.visible && c.key == key)
            .unwrap_or_else(|| {
                self.controls.push(Control {
                    key: key.into(),
                    center,
                    visible: false,
                    hover: Fade::default(),
                    press: Fade::default(),
                    spring: ButtonSpring::default(),
                    now: 0.0,
                    state: None,
                    switch: None,
                    slider: None,
                });
                self.controls.len() - 1
            });
        let control = &mut self.controls[index];
        control.visible = true;
        control.center = center;
        control
    }

    fn thumb_drag(&self, center: (f64, f64), step: f64, span: f64, held: bool) -> Option<f64> {
        let start = self.grab?;
        let x = self.pointer?.0;
        let limit = if step == 20.0 { 5.0 } else { 8.0 };
        if !held
            || (start - center.0).abs() > (span + step.max(40.0)) * 0.5
            || (x - start).abs() < 3.0
        {
            return None;
        }
        let raw = x - center.0 + span * 0.5;
        let bounded = raw.clamp(0.0, span);
        Some(bounded + crate::motion::rubber_band(raw - bounded, limit))
    }

    pub(super) fn segment_focus(&self) -> bool {
        self.focused.is_some() && self.pointer_focus.is_none()
    }

    pub(super) fn segment(
        &mut self,
        key: &str,
        center: (f64, f64),
        step: f64,
        span: f64,
        home: f64,
    ) -> [f64; 4] {
        let held = self.pressed.is_some_and(|rect| {
            contains(rect, (self.grab.unwrap_or(center.0), center.1))
                && (rect[0] + rect[2] * 0.5 - center.0).abs() <= span * 0.5 + 0.01
        });
        let drag = self.thumb_drag(center, step, span, held);
        let reduced = self.reduced;
        let control = self.control(key, center);
        let thumb = control.switch.get_or_insert_with(|| Thumb::new(home, step));
        if thumb.step != step {
            *thumb = Thumb::new(home, step);
        }
        thumb.target(home, held, drag, reduced);
        thumb.pose()
    }

    pub(super) fn switch(
        &mut self,
        key: &str,
        center: (f64, f64),
        checked: bool,
    ) -> ([f64; 4], f64, bool) {
        let reduced = self.reduced;
        let focused = self.focused.is_some_and(|rect| contains(rect, center));
        let hover = self.hovered.is_some_and(|rect| contains(rect, center));
        let pressed = self.pressed.is_some_and(|rect| contains(rect, center));
        let drag = self.thumb_drag(center, 20.0, 20.0, pressed);
        let control = self.control(key, center);
        let duration = if reduced {
            0.0
        } else if hover {
            0.160
        } else {
            0.200
        };
        control.hover.target(f64::from(hover), duration, cubic);
        let home = f64::from(checked) * 20.0;
        let switch = control.switch.get_or_insert_with(|| Thumb::new(home, 20.0));
        switch.target(home, pressed, drag, reduced);
        (switch.pose(), control.hover.value(cubic), focused)
    }

    fn primary_feedback(
        control: &mut Control,
        (hover, pressed, focused): (bool, bool, bool),
        reduced: bool,
    ) -> (f64, f64, bool) {
        let ease = |t| spline(t, (0.23, 1.0), (0.32, 1.0));
        let target = if pressed {
            0.0
        } else if hover {
            0.35
        } else {
            f64::from(focused)
        };
        let hover_dur = if reduced { 0.0 } else { 0.140 };
        let press_dur = if reduced {
            0.0
        } else if pressed {
            0.080
        } else {
            0.150
        };
        control.hover.target(target, hover_dur, ease);
        control
            .press
            .target(f64::from(pressed && !reduced), press_dur, cubic);
        (
            control.hover.value(ease),
            control.press.value(cubic),
            focused,
        )
    }

    fn apply_hover_press(
        control: &mut Control,
        (hover, pressed): (bool, bool),
        timing: [f64; 4],
        reduced: bool,
    ) -> (f64, f64) {
        let hover_dur = if reduced {
            0.0
        } else if hover {
            timing[0]
        } else {
            timing[1]
        };
        let press_dur = if reduced {
            0.0
        } else if pressed {
            timing[2]
        } else {
            timing[3]
        };
        control.hover.target(f64::from(hover), hover_dur, cubic);
        control
            .press
            .target(f64::from(pressed && !reduced), press_dur, cubic);
        (control.hover.value(cubic), control.press.value(cubic))
    }

    fn stateful(
        &mut self,
        (key, center): (&str, (f64, f64)),
        timing: [f64; 4],
        (active, state_dur): (bool, f64),
        down: f64,
    ) -> (f64, f64, bool, f64, ButtonTransform) {
        let reduced = self.reduced;
        let focused = self.focused.is_some_and(|rect| contains(rect, center));
        let hover = self.hovered.is_some_and(|rect| contains(rect, center));
        let held = self.pressed.is_some_and(|rect| contains(rect, center));
        let pointer = self.pointer;
        let control = self.control(key, center);
        let transform = control.transform((hover, held), pointer, reduced || down >= 1.0, down);
        let (h, p) = Self::apply_hover_press(control, (hover, hover && held), timing, reduced);
        let state = control
            .state
            .get_or_insert_with(|| Fade::settled(f64::from(active)));
        state.target(
            f64::from(active),
            if reduced { 0.0 } else { state_dur },
            cubic,
        );
        (h, p, focused, state.value(cubic), transform)
    }

    pub(super) fn button(
        &mut self,
        key: &str,
        center: (f64, f64),
        primary: bool,
    ) -> (f64, f64, bool, ButtonTransform) {
        let reduced = self.reduced;
        let focused = self.focused.is_some_and(|rect| contains(rect, center));
        let hover = self.hovered.is_some_and(|rect| contains(rect, center));
        let held = self.pressed.is_some_and(|rect| contains(rect, center));
        let pointer = self.pointer;
        let control = self.control(key, center);
        let transform = control.transform((hover, held), pointer, reduced, 0.96);
        let pressed = hover && held;
        let (h, p) = if primary {
            let (h, p, _) = Self::primary_feedback(control, (hover, pressed, focused), reduced);
            (h, p)
        } else {
            Self::apply_hover_press(
                control,
                (hover, pressed),
                [0.160, 0.200, 0.080, 0.150],
                reduced,
            )
        };
        (h, p, focused, transform)
    }

    pub(super) fn compact_button(
        &mut self,
        key: &str,
        center: (f64, f64),
    ) -> (f64, f64, bool, ButtonTransform) {
        self.compact_feedback(key, center, None)
    }

    pub(super) fn exact_compact_button(
        &mut self,
        key: &str,
        rect: Rect,
    ) -> (f64, f64, bool, ButtonTransform) {
        let center = (rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5);
        self.compact_feedback(key, center, Some(rect))
    }

    fn compact_feedback(
        &mut self,
        key: &str,
        center: (f64, f64),
        exact: Option<Rect>,
    ) -> (f64, f64, bool, ButtonTransform) {
        let matches = |r| exact.map_or_else(|| contains(r, center), |rect| same_rect(r, rect));
        let focused = self.focused.is_some_and(matches);
        let hover = self.hovered.is_some_and(matches);
        let held = self.pressed.is_some_and(matches);
        let reduced = self.reduced;
        let pointer = self.pointer;
        let control = self.control(key, center);
        let transform = control.transform((hover, held), pointer, reduced, 0.93);
        let (h, p) = Self::apply_hover_press(
            control,
            (hover, hover && held),
            [0.140, 0.180, 0.070, 0.140],
            reduced,
        );
        (h, p, focused, transform)
    }

    pub(super) fn combo(
        &mut self,
        key: &str,
        center: (f64, f64),
        open: bool,
    ) -> (f64, f64, bool, f64, ButtonTransform) {
        self.stateful(
            (key, center),
            [0.160, 0.200, 0.090, 0.160],
            (open, 0.180),
            0.988,
        )
    }

    pub(super) fn expander(
        &mut self,
        key: &str,
        center: (f64, f64),
        expanded: bool,
    ) -> (f64, f64, bool, f64, ButtonTransform) {
        self.stateful(
            (key, center),
            [0.160, 0.200, 0.080, 0.150],
            (expanded, 0.180),
            0.988,
        )
    }

    pub(super) fn lyrics_row_press(
        &mut self,
        key: &str,
        center: (f64, f64),
    ) -> (f64, ButtonTransform, bool) {
        let (h, _, focused, _, transform) = self.stateful(
            (key, center),
            [0.160, 0.200, 0.080, 0.160],
            (false, 0.0),
            0.988,
        );
        (h, transform, focused)
    }

    pub(super) fn preset(
        &mut self,
        key: &str,
        center: (f64, f64),
        active: bool,
    ) -> (f64, f64, bool, f64, ButtonTransform) {
        self.stateful(
            (key, center),
            [0.160, 0.200, 0.080, 0.180],
            (active, 0.140),
            0.988,
        )
    }

    pub(super) fn swatch(
        &mut self,
        key: &str,
        center: (f64, f64),
        selected: bool,
    ) -> (f64, f64, bool, f64, ButtonTransform) {
        self.stateful(
            (key, center),
            [0.160, 0.200, 0.080, 0.150],
            (selected, 0.160),
            0.94,
        )
    }

    pub(super) fn choice(
        &mut self,
        key: &str,
        center: (f64, f64),
        selected: bool,
    ) -> (f64, f64, bool, f64, ButtonTransform) {
        self.stateful(
            (key, center),
            [0.160, 0.200, 0.080, 0.150],
            (selected, 0.160),
            0.94,
        )
    }

    pub(super) fn input_box(&mut self, key: &str, center: (f64, f64), focused: bool) -> (f64, f64) {
        let (hover, _, kb, focus, _) = self.stateful(
            (key, center),
            [0.160, 0.200, 0.0, 0.0],
            (focused, 0.160),
            1.0,
        );
        (hover, if kb { 1.0 } else { focus })
    }

    pub(super) fn slider(
        &mut self,
        key: &str,
        center: (f64, f64),
        (id, target, onscreen): (Slider, f64, bool),
    ) -> SliderPose {
        let reduced = self.reduced;
        let focused = self.focused.is_some_and(|rect| contains(rect, center));
        let hover = self.hovered.is_some_and(|rect| contains(rect, center));
        let drag = self.slider_drag.filter(|d| d.slider == id);
        let dragging = drag.is_some();
        let control = self.control(key, center);
        let hover_target = if dragging {
            1.0
        } else if hover {
            0.65
        } else {
            0.0
        };
        let hover_dur = if reduced {
            0.0
        } else if hover || dragging {
            0.160
        } else {
            0.220
        };
        control.hover.target(hover_target, hover_dur, cubic);
        let motion = control
            .slider
            .get_or_insert_with(|| SliderMotion::new(id, target));
        let progress = drag.map_or(target, |active| active.progress);
        motion.update_targets(progress, (dragging, onscreen), reduced);
        if let Some(active) = drag {
            motion.apply_drag(active, reduced);
        }
        motion.pose(control.hover.value(cubic), (focused, dragging))
    }
}

impl SettingsView {
    pub fn set_star_pulse(&mut self, active: bool) {
        self.feedback.set_star_pulse(active && !self.reduced_motion);
    }

    pub fn advance_star(&mut self, seconds: f64) {
        self.feedback.advance_star(seconds);
    }

    #[cfg(test)]
    pub fn star_pose(&self) -> (f64, f64, f64) {
        if self.reduced_motion {
            (1.0, 0.0, 0.8)
        } else {
            self.feedback.star_pose()
        }
    }

    pub(crate) fn slider_travel([x, y, width, height]: Rect, fraction: f64, pointer: f64) -> Rect {
        let travel = (width - 37.0).max(1.0);
        let start = x + 18.5;
        let offset = pointer - (start + fraction.clamp(0.0, 1.0) * travel);
        let grab = if offset.abs() <= 18.5 { offset } else { 0.0 };
        [start + grab, y, travel, height]
    }

    pub fn set_slider_drag(&mut self, drag: Option<(Slider, Rect, f64)>) -> bool {
        let active = drag.map(|(slider, rect, mouse_x)| (slider, mouse_x - rect[0], rect[2]));
        self.feedback.set_slider_drag(active)
    }

    pub fn release_slider_drag(&mut self) -> bool {
        self.feedback.release_slider_drag()
    }

    pub(crate) fn pointer_focus(&mut self, rect: Rect) {
        self.feedback.pointer_focus = Some(rect);
    }

    pub(crate) fn switch_release_point(&self, rect: Rect, point: (f64, f64)) -> Option<(f64, f64)> {
        match self.thumb_release(rect, point) {
            Some(true) => {
                let center = (rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5);
                self.focus_hit(rect).map(|_| center)
            }
            Some(false) => None,
            None => Some(point),
        }
    }

    fn thumb_release(&self, rect: Rect, point: (f64, f64)) -> Option<bool> {
        let start = self.feedback.grab?;
        if (point.0 - start).abs() < 3.0 {
            return None;
        }
        let control = self
            .feedback
            .controls
            .iter()
            .find(|c| c.visible && c.switch.is_some() && contains(rect, c.center))?;
        let thumb = control.switch.as_ref()?;
        if thumb.step != 20.0 || (start - control.center.0).abs() > 30.0 {
            return None;
        }
        Some((point.0 > control.center.0) != (thumb.home > 0.0))
    }

    pub fn tracking_pointer(&self) -> bool {
        self.feedback.pointer.is_some()
    }

    pub fn cancel_control_press(&mut self) -> bool {
        let navigation = self.navigation.press(None, None, self.reduced_motion);
        self.feedback.pressed.take().is_some() || navigation
    }

    pub fn begin_locale_transition(&mut self, language: String) {
        if !self.reduced_motion {
            self.feedback.begin_locale_transition(language);
        }
    }

    pub fn controls_moving(&self) -> bool {
        let fb = &self.feedback;
        fb.flash_remaining > 0.0
            || fb.collapsibles.iter().any(|(_, state)| state.moving())
            || fb.expander_reveal.is_some()
            || fb.deps.iter().any(|dep| dep.fade.moving())
            || fb.local_badge.moving()
            || fb.preset_bar.moving()
            || fb.lyrics_bar.moving()
            || fb.preset_rows.iter().any(PresetRowExtra::moving)
            || fb.translation_cards.moving()
            || fb.accent.moving()
            || fb.locale_turn.moving()
            || fb.badges.values().any(|b| b.moving())
            || fb.controls.iter().any(|c| c.visible && c.moving())
    }

    pub fn control_input(&mut self, point: Option<(f64, f64)>, pressed: Option<Rect>) -> bool {
        let previous = std::mem::replace(&mut self.feedback.pointer, point);
        let navigation = self.navigation.press(pressed, point, self.reduced_motion);
        let pressed = pressed.filter(|r| self.feedback.bound(*r));
        let changed = self.feedback.pressed != pressed
            || (pressed.is_some() && previous != point && !self.reduced_motion);
        if self.feedback.pressed != pressed {
            self.feedback.grab = pressed.and(point).map(|p| p.0);
        }
        self.feedback.pressed = pressed;
        self.refresh_hover() || changed || navigation
    }

    // The client pointer stays still while a page, row or entrance moves under it.
    pub(super) fn refresh_hover(&mut self) -> bool {
        let hovered = self
            .feedback
            .pointer
            .and_then(|point| self.entrance_point(point))
            .and_then(|p| self.hit(p))
            .filter(|(rect, action)| {
                !matches!(action, Action::PromptBackground) && self.feedback.bound(*rect)
            })
            .map(|(rect, _)| rect);
        let previous = std::mem::replace(&mut self.feedback.hovered, hovered);
        if previous == hovered {
            return false;
        }
        // A moving hit rectangle often still covers the very same control.
        self.feedback.controls.iter().any(|c| {
            c.visible
                && (previous.is_some_and(|rect| contains(rect, c.center))
                    != hovered.is_some_and(|rect| contains(rect, c.center)))
        })
    }
}
