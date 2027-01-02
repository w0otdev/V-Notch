//! Compact clock and weather (MainWindow.CollapsedContent) and shared clock formats.
use crate::Result;
use crate::canvas::{Color, Target, WHITE};
use crate::motion::{Curve, ValueTween, blend_rgb, exponential, mix, progress, spline};
use crate::text::{Font, Weight};
use std::cell::{Cell, RefCell};
use std::time::Duration;
use vnotch_core::foundation::numberflow::{
    NumberFlowKind, number_flow_destination, number_flow_split,
};
use vnotch_core::power::{WeatherActiveFlags, WeatherForecast, weather_icon};
use vnotch_core::settings::NotchSettings;
use windows_sys::Win32::Foundation::SYSTEMTIME;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::MainView;
    use crate::render::Renderer;

    #[test]
    fn widget_switch_wraps_and_preserves_the_visible_pose_on_reversal() {
        assert_eq!(next_widget("calendar", false), "aiusage");
        assert_eq!(next_widget("aiusage", true), "calendar");
        assert_eq!(next_widget("Clock", true), "wordclock");
        let mut motion = WidgetMotion::default();
        motion.drag(-15.);
        assert!((motion.offset + 6.3).abs() < 0.001);
        motion.switch("clock", true, 0.);
        motion.sample(65.);
        assert_eq!(motion.mode("wordclock"), "clock");
        let pose = (motion.offset, motion.opacity);
        motion.switch("wordclock", false, 65.);
        motion.sample(65.);
        assert_eq!((motion.offset, motion.opacity), pose);
        assert_eq!(motion.mode("clock"), "clock");
        motion.sample(195.);
        assert_eq!(motion.opacity, 0.);
        motion.sample(495.);
        assert_eq!((motion.offset, motion.opacity), (0., 1.));
        assert!(!motion.animating());
    }

    #[test]
    fn calendar_handles_year_boundary_and_wheel_limits() -> Result<()> {
        let mut t = sample();
        t.wDay = 1;
        t.wMonth = 1;
        let last = offset_day(&t, -1)?;
        assert_eq!((last.wYear, last.wMonth, last.wDay), (2025, 12, 31));
        let mut calendar = Calendar::default();
        assert!(!calendar.scroll(40));
        assert!(calendar.scroll(80));
        assert_eq!(calendar.offset, -1);
        assert!(calendar.scroll(-2400));
        assert_eq!(calendar.offset, 5);
        assert!(!calendar.scroll(-120));
        Ok(())
    }

    #[test]
    fn calendar_scroll_at_glides_and_settles_to_idle() {
        let mut calendar = Calendar::default();
        assert!(calendar.scroll_at(-120, 100.0, false));
        assert!(calendar.animating(190.0));
        let mid = calendar.slide_offset(190.0);
        assert!(mid.abs() > 0.5);
        assert!(calendar.animating(280.0));
        assert!(!calendar.animating(340.0));
        assert!(calendar.slide_offset(340.0).abs() < 1e-9);
    }

    #[test]
    fn wheel_bursts_accumulate_and_follow_the_wpf_squash_keyframes() {
        let mut calendar = Calendar::default();
        assert!(calendar.scroll_at(-120, 0.0, false));
        assert!(!calendar.scroll_at(-480, 30.0, false));
        let (x, y) = calendar.highlight_scale(240.0 * 0.28);
        assert!((x - 1.085).abs() < 1e-9 && (y - 0.93).abs() < 1e-9);
        let before = calendar.slide_offset(70.0);
        assert!(calendar.scroll_at(120, 70.0, false));
        assert_eq!(calendar.offset, 3);
        assert!((calendar.slide_offset(70.0) - before - 60.0).abs() < 1e-9);
        assert!(calendar.animating(369.0));
        assert!(!calendar.animating(370.0));
    }

    #[test]
    fn calendar_drains_throttled_touchpad_remainder_after_cooldown() {
        let mut calendar = Calendar::default();
        assert!(calendar.scroll_at(-120, 0.0, false));
        assert!(!calendar.scroll_at(-240, 30.0, false));
        assert_eq!(calendar.offset, 1);
        assert!(calendar.animating(50.0));
        assert!(!calendar.step(50.0));
        assert!(calendar.animating(70.0));
        assert!(calendar.step(70.0));
        assert_eq!(calendar.offset, 3);
        assert!(calendar.remainder.abs() < 120.0);
        assert!(!calendar.step(140.0));
        assert!(!calendar.animating(400.0));
    }

    #[test]
    fn reversing_a_pending_month_and_reducing_motion_clears_old_targets() {
        let mut calendar = Calendar::default();
        for (month, now) in [("Apr", 0.0), ("May", 10.0), ("Apr", 30.0), ("May", 50.0)] {
            calendar.sync_month(month, now, false);
        }
        assert!(!calendar.animating(300.0));
        calendar.sync_month("May", 310.0, false);
        assert_eq!(calendar.month_pose(310.0), ("May".into(), 0.0, 1.0, 1.0));
        assert!(calendar.scroll_at(-120, 320.0, false));
        calendar.reduced = true;
        assert_eq!(calendar.slide_offset(340.0), 0.0);
        assert_eq!(calendar.highlight_scale(340.0), (1.0, 1.0));
        assert!(!calendar.animating(340.0));
    }

    #[test]
    fn idle_clock_rolls_on_tick_and_stops_mid_roll_for_reduced_motion() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings.idle_widget = "time".into();
        view.hovered = true;
        let mut renderer = Renderer::new(96, false)?;
        renderer.configure(&view.settings);
        let mut time = sample();
        renderer.draw(&view.frame(1000.0), &time, &view)?;
        renderer.draw(&view.frame(1600.0), &time, &view)?;
        assert!(!renderer.widgets_animating(1600.0));
        time.wMinute = (time.wMinute + 1) % 60;
        renderer.draw(&view.frame(1700.0), &time, &view)?;
        assert!(renderer.widgets_animating(1800.0));
        let mut flow = NumberFlow::default();
        flow.sync("12:00", '.', (0.0, false));
        flow.sync("12:01", '.', (100.0, false));
        flow.sync("12:01", '.', (150.0, true));
        assert!(!flow.animating(151.0));
        flow.sync("12:02", '.', (200.0, false));
        flow.sync("12:02", '.', (0.0, true));
        assert!(!flow.animating(210.0));
        Ok(())
    }

    #[test]
    fn calendar_throttles_wheel_animates_month_and_pulses_highlight() {
        let mut calendar = Calendar::default();
        assert!(calendar.scroll_at(-120, 100.0, false));
        assert!(!calendar.scroll_at(-120, 150.0, false));
        let (hx, hy) = calendar.highlight_scale(160.0);
        assert!(hx > 1.0 && hy < 1.0);
        assert!(calendar.scroll_at(-120, 170.0, false));
        calendar.sync_month("Apr", 170.0, false);
        calendar.sync_month("May", 200.0, false);
        let (out_name, out_y, out_alpha, out_scale) = calendar.month_pose(270.0);
        assert!(out_name == "Apr" && out_y < 0.0 && out_alpha < 1.0 && out_scale < 1.0);
        let (in_name, in_y, in_alpha, _) = calendar.month_pose(380.0);
        assert!(in_name == "May" && in_y > 0.0 && in_alpha > 0.0 && in_alpha < 1.0);
        calendar.sync_month("Jun", 380.0, false);
        calendar.sync_month("Jun", 490.0, false);
        assert!(calendar.animating(550.0));
        assert!(!calendar.animating(800.0));
    }

    #[test]
    fn compact_weather_icons_have_distinct_filled_masks() -> Result<()> {
        let atlas = weather_icons()?;
        assert_eq!(atlas.dimensions(), (8 * 80, 80));
        let mut masks = Vec::new();
        for (code, day) in [
            (0, true),
            (0, false),
            (2, true),
            (3, true),
            (45, true),
            (61, true),
            (71, true),
            (95, true),
        ] {
            let index = weather_icon_index(code, day);
            let mask = image::imageops::crop_imm(atlas, index * 80, 0, 80, 80).to_image();
            assert!(mask.as_raw().iter().filter(|&&a| a == 255).count() > 1000);
            assert!(!masks.contains(&mask));
            masks.push(mask);
        }
        assert_eq!(weather_icon_index(-1, true), weather_icon_index(3, true));
        Ok(())
    }

    #[test]
    fn weather_draws_location_arrow_only_for_auto_city() -> Result<()> {
        let mut renderer = Renderer::new(96, false)?;
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings.expanded_widget = "weather".into();
        view.settings.enable_weather = true;
        view.forecast = Some(WeatherForecast {
            city: "Hue".into(),
            temperature: 26,
            high: 29,
            low: 22,
            weather_code: 0,
            condition: "Clear".into(),
            localization_key: "weather.clear".into(),
            is_day: true,
        });
        view.toggle(0.0);
        let frame = view.frame(700.0);
        renderer.configure(&view.settings);
        renderer.draw(&frame, &sample(), &view)?;
        let auto_img = renderer.surface.clone();
        view.settings.manual_city = "Hue".into();
        renderer.draw(&frame, &sample(), &view)?;
        let lit = |img: &image::RgbaImage| -> usize { img.pixels().filter(|p| p[0] > 200).count() };
        assert!(lit(&auto_img) > lit(&renderer.surface));
        Ok(())
    }

    #[test]
    fn expanded_modes_draw_distinct_content_and_restore_the_analog_clock() -> Result<()> {
        let mut renderer = Renderer::new(96, false)?;
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        let frame = view.frame(700.0);
        let mut seen = Vec::new();
        for mode in [
            "clock",
            "calendar",
            "wordclock",
            "digitalclock",
            "sysmon",
            "aiusage",
            "weather",
            "clock",
        ] {
            view.settings.expanded_widget = mode.into();
            renderer.configure(&view.settings);
            renderer.draw(&frame, &sample(), &view)?;
            let area = image::imageops::crop_imm(&renderer.surface, 570, 37, 146, 96).to_image();
            assert!(area.pixels().filter(|p| p[0] > 80).count() > 55, "{mode}");
            if mode == "clock" && !seen.is_empty() {
                assert!(area == seen[0]);
            } else {
                assert!(!seen.contains(&area), "{mode}");
            }
            seen.push(area);
        }
        Ok(())
    }

    fn sample() -> SYSTEMTIME {
        SYSTEMTIME {
            wYear: 2026,
            wMonth: 4,
            wDay: 7,
            wHour: 9,
            wMinute: 2,
            wSecond: 57,
            wMilliseconds: 750,
            ..Default::default()
        }
    }

    #[test]
    fn idle_clock_aligns_to_wall_time_and_uses_local_short_date() -> Result<()> {
        let t = sample();
        assert_eq!(time_text(&t), "09:02");
        assert!(!short_date(&t)?.is_empty());
        assert_eq!(delay(&t, true), Duration::from_millis(265));
        assert_eq!(delay(&t, false), Duration::from_millis(2265));
        Ok(())
    }

    fn idle_widget(renderer: &mut Renderer) -> Result<&IdleWidget> {
        renderer
            .widgets_mut()
            .and_then(|w| w.idle.as_ref())
            .ok_or_else(|| "missing idle widget".into())
    }

    #[test]
    fn idle_seconds_carry_forward_and_the_date_rolls_only_at_midnight() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        "time".clone_into(&mut view.settings.idle_widget);
        view.settings.idle_show_seconds = true;
        view.settings.idle_show_date = true;
        let mut renderer = Renderer::new(96, false)?;
        let mut time = sample();
        time.wSecond = 59;
        renderer.draw(&view.frame(100.0), &time, &view)?;
        time.wSecond = 0;
        time.wMinute += 1;
        renderer.draw(&view.frame(1100.0), &time, &view)?;
        let idle = idle_widget(&mut renderer)?;
        assert!(idle.clock.flow.animating(1100.0));
        assert!(!idle.date.flow.animating(1100.0));
        let seconds = &idle.seconds.flow;
        assert_eq!(seconds.text, ":00");
        assert_eq!(seconds.slots[1].radix, 6);
        for digit in &seconds.slots[1..] {
            assert!((digit.to_val - digit.from_val - 1.0).abs() < 1e-6);
        }
        time.wSecond = 1;
        renderer.draw(&view.frame(2100.0), &time, &view)?;
        let idle = idle_widget(&mut renderer)?;
        assert!(slot_is_static(&idle.seconds.flow.slots[1]));
        view.settings.idle_show_seconds = false;
        renderer.draw(&view.frame(2200.0), &time, &view)?;
        let idle = idle_widget(&mut renderer)?;
        assert!(!idle.date.flow.animating(2200.0));
        time.wHour = 23;
        time.wMinute = 59;
        renderer.draw(&view.frame(3200.0), &time, &view)?;
        time.wDay += 1;
        time.wHour = 0;
        time.wMinute = 0;
        renderer.draw(&view.frame(4200.0), &time, &view)?;
        let idle = idle_widget(&mut renderer)?;
        assert!(idle.date.flow.animating(4200.0));
        assert_eq!(idle.clock.flow.text, "00:00");
        for digit in idle.clock.flow.slots.iter().filter(|s| s.digit >= 0) {
            assert!((digit.to_val - digit.from_val - 1.0).abs() < 1e-6);
        }
        Ok(())
    }

    #[test]
    fn compact_weather_crossfades_conditions_and_clears_disallowed_data() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        "weather".clone_into(&mut view.settings.idle_widget);
        view.settings.enable_weather = true;
        let mut renderer = Renderer::new(96, false)?;
        renderer.draw(&view.frame(0.0), &sample(), &view)?;
        let empty = renderer.surface.clone();
        view.forecast = Some(WeatherForecast {
            city: "Huế".into(),
            temperature: 24,
            high: 26,
            low: 21,
            weather_code: 0,
            condition: "Clear".into(),
            localization_key: "weather.clear".into(),
            is_day: true,
        });
        renderer.draw(&view.frame(100.0), &sample(), &view)?;
        renderer.draw(&view.frame(800.0), &sample(), &view)?;
        let sunny = renderer.surface.clone();
        assert!(sunny != empty);
        view.forecast.as_mut().ok_or("missing forecast")?.is_day = false;
        renderer.draw(&view.frame(900.0), &sample(), &view)?;
        assert!(renderer.surface == sunny && renderer.widgets_animating(900.0));
        renderer.draw(&view.frame(970.0), &sample(), &view)?;
        let changing = renderer.surface.clone();
        renderer.draw(&view.frame(1500.0), &sample(), &view)?;
        assert!(changing != sunny && changing != renderer.surface && renderer.surface != sunny);
        "both".clone_into(&mut view.settings.idle_widget);
        renderer.draw(&view.frame(1600.0), &sample(), &view)?;
        assert!(renderer.widgets_animating(1600.0));
        renderer.draw(&view.frame(2300.0), &sample(), &view)?;
        assert!(renderer.surface != empty);
        "weather".clone_into(&mut view.settings.idle_widget);
        renderer.draw(&view.frame(2400.0), &SYSTEMTIME::default(), &view)?;
        renderer.draw(&view.frame(3000.0), &SYSTEMTIME::default(), &view)?;
        view.forecast
            .as_mut()
            .ok_or("missing forecast")?
            .temperature = 23;
        renderer.draw(&view.frame(3100.0), &sample(), &view)?;
        assert!(idle_widget(&mut renderer)?.weather.flow.animating(3100.0));
        view.settings.allow_online_weather = false;
        renderer.draw(&view.frame(3120.0), &sample(), &view)?;
        assert!(renderer.surface == empty && !renderer.widgets_animating(3120.0));
        Ok(())
    }

    #[test]
    fn probe_local_only_and_privacy_block_weather_even_with_an_idle_widget() {
        let mut d = NotchSettings {
            enable_weather: true,
            idle_widget: "both".into(),
            ..Default::default()
        };
        assert!(weather_enabled(&d, false));
        assert!(!weather_enabled(&d, true));
        d.enable_local_only_mode = true;
        assert!(!weather_enabled(&d, false));
        d.enable_local_only_mode = false;
        d.allow_online_weather = false;
        assert!(!weather_enabled(&d, false));
        d.allow_online_weather = true;
        d.enable_weather = false;
        assert!(!weather_enabled(&d, false));
    }

    #[test]
    fn idle_widget_reveals_and_reverses_in_a_narrow_shell() -> Result<()> {
        for dpi in [96, 120, 144] {
            let mut renderer = Renderer::new(dpi, false)?;
            let mut view = MainView::new(crate::Layout {
                island: false,
                widget: true,
            })?;
            let d = NotchSettings {
                width: 100,
                height: 20,
                notch_fill_color: "#FFFFFF".into(),
                idle_widget: "both".into(),
                idle_show_seconds: true,
                idle_show_date: true,
                idle_hover_only: true,
                enable_weather: true,
                ..Default::default()
            };
            renderer.configure(&d);
            view.load_settings(&d);
            renderer.draw(&view.frame(0.0), &SYSTEMTIME::default(), &view)?;
            let hidden = renderer.surface.clone();
            view.hovered = true;
            renderer.draw(&view.frame(100.0), &sample(), &view)?;
            assert!(renderer.surface == hidden && renderer.widgets_animating(100.0));
            renderer.draw(&view.frame(160.0), &sample(), &view)?;
            let entering = renderer.surface.clone();
            assert!(entering != hidden);
            renderer.draw(&view.frame(700.0), &sample(), &view)?;
            let clock = renderer.surface.clone();
            assert!(entering != clock && !renderer.widgets_animating(700.0));
            view.forecast = Some(WeatherForecast {
                city: "Huế".into(),
                temperature: -4,
                high: 1,
                low: -5,
                weather_code: 61,
                condition: "Rain".into(),
                localization_key: "weather.rain".into(),
                is_day: true,
            });
            renderer.draw(&view.frame(800.0), &sample(), &view)?;
            assert!(renderer.surface == clock && renderer.widgets_animating(800.0));
            renderer.draw(&view.frame(1400.0), &sample(), &view)?;
            assert!(clock != renderer.surface);
            let center = renderer.surface.width() / 2;
            let mut ink = 0;
            for (x, y, pixel) in renderer.surface.enumerate_pixels() {
                if pixel != hidden.get_pixel(x, y) {
                    assert!(x.abs_diff(center) <= 43 * dpi / 96 + 1 && y < 20 * dpi / 96);
                    assert!(pixel[0] < hidden.get_pixel(x, y)[0]);
                    ink += 1;
                }
            }
            assert!(ink > 40);
            let both = renderer.surface.clone();
            view.hovered = false;
            renderer.draw(&view.frame(1500.0), &SYSTEMTIME::default(), &view)?;
            assert!(renderer.surface == both);
            renderer.draw(&view.frame(1570.0), &SYSTEMTIME::default(), &view)?;
            let leaving = renderer.surface.clone();
            assert!(leaving != both && leaving != hidden);
            view.hovered = true;
            renderer.draw(&view.frame(1570.0), &sample(), &view)?;
            assert!(renderer.surface == leaving);
            renderer.draw(&view.frame(2200.0), &sample(), &view)?;
            assert!(renderer.surface == both);
            view.hovered = false;
            renderer.draw(&view.frame(2300.0), &SYSTEMTIME::default(), &view)?;
            renderer.draw(&view.frame(2900.0), &SYSTEMTIME::default(), &view)?;
            assert!(hidden == renderer.surface && !renderer.widgets_animating(2900.0));
        }
        Ok(())
    }

    #[test]
    fn idle_clock_options_animate_in_both_directions_and_snap_when_reduced() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: true,
            widget: true,
        })?;
        let mut renderer = Renderer::new(96, true)?;
        view.settings.enable_dynamic_island_mode = true;
        renderer.configure(&view.settings);
        renderer.draw(&view.frame(0.0), &SYSTEMTIME::default(), &view)?;
        let empty = renderer.surface.clone();
        for (index, (mode, seconds, date)) in [
            ("time", false, false),
            ("time", true, false),
            ("time", true, true),
            ("time", false, true),
            ("time", false, false),
            ("none", false, false),
        ]
        .into_iter()
        .enumerate()
        {
            let now = f64::from(u32::try_from(index)? + 1) * 1000.0;
            mode.clone_into(&mut view.settings.idle_widget);
            view.settings.idle_show_seconds = seconds;
            view.settings.idle_show_date = date;
            renderer.configure(&view.settings);
            let before = renderer.surface.clone();
            renderer.draw(&view.frame(now), &sample(), &view)?;
            assert!(renderer.surface == before && renderer.widgets_animating(now));
            renderer.draw(&view.frame(now + 80.0), &sample(), &view)?;
            let middle = renderer.surface.clone();
            renderer.draw(&view.frame(now + 700.0), &sample(), &view)?;
            assert!(before != middle && middle != renderer.surface);
            assert!(!renderer.widgets_animating(now + 700.0));
        }
        assert!(renderer.surface == empty);
        "time".clone_into(&mut view.settings.idle_widget);
        renderer.draw(&view.frame(7000.0), &sample(), &view)?;
        view.set_reduced(true);
        renderer.draw(&view.frame(7040.0), &sample(), &view)?;
        assert!(renderer.surface != empty && !renderer.widgets_animating(7040.0));
        view.settings.idle_hover_only = true;
        renderer.draw(&view.frame(7050.0), &SYSTEMTIME::default(), &view)?;
        assert!(renderer.surface == empty && !renderer.widgets_animating(7050.0));
        Ok(())
    }

    #[test]
    fn compact_fades_interrupt_cleanly() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        assert!((view.frame(0.0).idle_alpha - 1.0).abs() < f64::EPSILON);
        view.toggle(0.0);
        assert!((view.frame(100.0).idle_alpha - 0.25).abs() < 0.001);
        view.toggle(100.0);
        assert!((view.frame(100.0).idle_alpha - 0.25).abs() < 0.001);
        assert!(view.frame(300.0).idle_alpha > 0.8);
        assert!((view.frame(600.0).idle_alpha - 1.0).abs() < f64::EPSILON);
        Ok(())
    }

    #[test]
    fn number_flow_snaps_first_and_reduced_but_rolls_live_digit_changes() -> Result<()> {
        let mut flow = NumberFlow::default();
        flow.sync("09:59", '.', (0.0, false));
        assert!(!flow.animating(0.0));
        flow.sync("10:00", '.', (100.0, false));
        assert!(flow.animating(350.0));
        assert!(!flow.animating(600.0));
        let mut font = Font::display(96, Weight::Bold)?;
        let mut img = image::RgbaImage::new(160, 80);
        let mut canvas = Canvas {
            target: Target {
                image: &mut img,
                clip: crate::clock::Clip {
                    left: 0,
                    top: 0,
                    right: 160,
                    bottom: 80,
                },
                scale: 1.0,
                origin: (0.0, 0.0),
                opacity: 1.0,
            },
            font: &mut font,
        };
        let w = flow.draw(&mut canvas, (80.0, 40.0, 24.0, WHITE), (350.0, 0))?;
        assert!(w > 20.0 && img.pixels().any(|p| p[0] > 80));
        flow.sync("10:01", '.', (700.0, true));
        assert!(!flow.animating(700.0));
        Ok(())
    }

    #[test]
    fn set_weather_loading_toggles_loading_flag() -> Result<()> {
        let mut widgets = Widgets::new(96)?;
        assert!(!widgets.weather_loading);
        assert!(widgets.set_weather_loading(true));
        assert!(!widgets.set_weather_loading(true));
        assert!(widgets.weather_loading);
        assert!(widgets.set_weather_loading(false));
        assert!(!widgets.weather_loading);
        Ok(())
    }

    #[test]
    fn calendar_reset_widget_hover_and_weather_skeleton_follow_wpf_rules() {
        let mut cal = Calendar::default();
        assert!(cal.scroll_at(-120, 100.0, false));
        assert!(cal.scroll_at(-120, 200.0, false));
        assert_eq!(cal.offset, 2);
        assert!(cal.reset(400.0, false));
        assert_eq!(cal.offset, 0);
        assert!(cal.animating(550.0) && !cal.animating(710.0));
        assert_eq!(cal.highlight_scale(450.0), (1.0, 1.0));
        let mut hover = WidgetHover::default();
        assert!(!hover.set(true, "aiusage", (0.0, false)));
        assert!(hover.set(true, "calendar", (0.0, false)));
        let mid = hover.pose(200.0);
        assert!(mid.scale > 1.02 && mid.offset_y < -2.0 && mid.greeting_opacity < 0.95);
        assert!((hover.pose(500.0).greeting_opacity - 0.85).abs() < 1e-6);
        let mut weather = WeatherMotion::default();
        assert!(weather.skeleton_opacity(0.0).is_none());
        weather.set_loading(true, (100.0, false));
        assert!(
            weather
                .skeleton_opacity(100.0)
                .is_some_and(|a| (a - 0.55).abs() < 1e-6)
        );
        assert!(
            weather
                .skeleton_opacity(1050.0)
                .is_some_and(|a| (a - 1.0).abs() < 1e-6)
        );
        weather.on_forecast(true, (1200.0, false));
        assert!(weather.skeleton_opacity(1250.0).is_none());
        let (alpha, dy) = weather.reveal_pose(1300.0);
        assert!(alpha > 0.5 && alpha < 1.0 && dy > 0.0 && dy < 8.0);
    }

    fn render_test_slot(font: &mut Font, slot: &FlowSlot, t: f64) -> Result<image::RgbaImage> {
        let mut img = image::RgbaImage::new(80, 200);
        let mut canvas = Canvas {
            target: Target {
                image: &mut img,
                clip: crate::clock::Clip {
                    left: 0,
                    top: 0,
                    right: 80,
                    bottom: 200,
                },
                scale: 1.0,
                origin: (0.0, 0.0),
                opacity: 1.0,
            },
            font,
        };
        draw_single_slot(
            &mut canvas,
            slot,
            SlotDraw {
                sx: 40.0,
                cy: 100.0,
                size: 24.0,
                color: WHITE,
                saved_opacity: 1.0,
                t,
            },
        )?;
        Ok(img)
    }

    fn band_peak(img: &image::RgbaImage, y0: u32, y1: u32) -> u8 {
        (y0..y1)
            .flat_map(|y| (0..img.width()).map(move |x| img.get_pixel(x, y)[0]))
            .max()
            .unwrap_or(0)
    }

    #[test]
    fn number_flow_uses_ui_out_bezier() {
        let mut flow = NumberFlow::default();
        flow.sync("0", '.', (0.0, false));
        flow.sync("1", '.', (100.0, false));
        assert!(flow.eased(100.0).abs() < 1e-9);
        let expected_mid = spline(0.5, (0.23, 1.0), (0.32, 1.0));
        assert!((flow.eased(350.0) - expected_mid).abs() < 1e-9);
        assert!(flow.eased(350.0) > 0.95);
        assert!((flow.eased(600.0) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn draw_single_slot_draws_only_active_adjacent_rows() -> Result<()> {
        let mut font = Font::display(96, Weight::Bold)?;
        let rolling = FlowSlot {
            key: (NumberFlowKind::Integer, 0, 0),
            ch: '3',
            radix: 10,
            digit: 3,
            byte_start: 0,
            byte_end: 1,
            utf16_start: 0,
            utf16_end: 1,
            from_val: 2.0,
            to_val: 3.0,
            from_alpha: 1.0,
            to_alpha: 1.0,
            from_x: 0.0,
            to_x: 0.0,
            width: 14.0,
            x0_frac: 0.0,
            width_frac: 0.0,
        };
        let start = render_test_slot(&mut font, &rolling, 0.0)?;
        assert_eq!(band_peak(&start, 55, 82), 0);
        assert!(band_peak(&start, 88, 112) > 180 && band_peak(&start, 116, 140) > 40);

        let stationary = FlowSlot {
            from_val: 5.0,
            to_val: 5.0,
            digit: 5,
            ch: '5',
            ..rolling.clone()
        };
        let still = render_test_slot(&mut font, &stationary, 0.5)?;
        assert_eq!(band_peak(&still, 55, 82), 0);
        assert!(band_peak(&still, 88, 112) > 180 && band_peak(&still, 116, 145) == 0);

        let early = render_test_slot(&mut font, &rolling, 0.25)?;
        let late = render_test_slot(&mut font, &rolling, 0.75)?;
        assert!(band_peak(&early, 80, 104) > band_peak(&early, 110, 134));
        assert!(band_peak(&late, 96, 120) > band_peak(&late, 68, 92));
        Ok(())
    }

    #[test]
    fn number_flow_rolls_clock_battery_and_temperature_digits() {
        let mut clock = NumberFlow::default();
        clock.sync("09:59", '.', (0.0, false));
        clock.sync("10:00", '.', (100.0, false));
        assert!(clock.animating(599.0) && !clock.animating(600.0));
        assert_eq!((clock.slots[2].digit, clock.slots[3].radix), (-1, 6));
        assert!((clock.slots[3].from_val - 5.0).abs() < 1e-9);
        assert!((clock.slots[3].to_val - 6.0).abs() < 1e-9);
        assert!((clock.slots[4].to_val - 10.0).abs() < 1e-9);

        let mut battery = NumberFlow::default();
        battery.sync("99%", '.', (0.0, false));
        battery.sync("100%", '.', (100.0, false));
        assert!(battery.animating(250.0));
        assert_eq!(battery.slots.last().map(|s| s.digit), Some(-1));
        assert!((battery.slots[1].to_val - 10.0).abs() < 1e-9);
        assert!((battery.slots[2].to_val - 10.0).abs() < 1e-9);
        battery.finish();
        assert!(!battery.animating(250.0));

        let mut temp = NumberFlow::default();
        temp.sync("26°", '.', (0.0, false));
        temp.sync("25°", '.', (100.0, false));
        assert!((temp.slots[0].to_val - 2.0).abs() < 1e-9);
        assert!((temp.slots[1].to_val - 5.0).abs() < 1e-9);
        assert_eq!(temp.slots[2].digit, -1);

        let mut neg_temp = NumberFlow::default();
        neg_temp.sync("-5°", '.', (0.0, false));
        neg_temp.sync("-4°", '.', (100.0, false));
        assert_eq!(neg_temp.slots[0].digit, -1);
        assert!((neg_temp.slots[1].to_val - 14.0).abs() < 1e-9);
        neg_temp.sync("-5°", '.', (700.0, false));
        assert!((neg_temp.slots[1].to_val - 5.0).abs() < 1e-9);
    }

    #[test]
    fn number_flow_first_tick_after_static_render_keeps_slot_positions() -> Result<()> {
        let mut font = Font::display(96, Weight::Bold)?;
        let mut image = image::RgbaImage::new(240, 100);
        let clip = crate::clock::Clip {
            left: 0,
            top: 0,
            right: 240,
            bottom: 100,
        };
        let mut canvas = Canvas {
            target: Target {
                clip,
                image: &mut image,
                origin: (0.0, 0.0),
                scale: 1.0,
                opacity: 1.0,
            },
            font: &mut font,
        };
        let mut flow = NumberFlow::default();
        flow.sync("16:21", '.', (0.0, false));
        flow.draw(&mut canvas, (120.0, 50.0, 32.0, WHITE), (100.0, 0))?;
        assert!(!flow.clusters_ready && flow.to_width > 0.0);

        flow.sync("16:22", '.', (1000.0, false));
        flow.draw(&mut canvas, (120.0, 50.0, 32.0, WHITE), (1050.0, 0))?;
        assert_eq!(flow.slots.len(), 5);
        assert!(flow.slots[1].to_x > 1.0);
        for slot in &flow.slots {
            assert!((slot.from_x - slot.to_x).abs() < 1e-6);
        }

        let prev_to_x: Vec<f64> = flow.slots.iter().map(|s| s.to_x).collect();
        flow.sync("16:23", '.', (2000.0, false));
        flow.draw(&mut canvas, (120.0, 50.0, 32.0, WHITE), (2050.0, 0))?;
        for (slot, prev) in flow.slots.iter().zip(prev_to_x) {
            assert!((slot.from_x - prev).abs() < 1e-6);
        }
        Ok(())
    }

    #[test]
    fn vietnamese_word_clock_lines_fit_without_ellipsis() -> Result<()> {
        use vnotch_core::foundation::controls::{WordClockInput, word_clock_format_time};
        let locale = LocaleService::new(&[]);
        locale.set_language("vi");
        let dec = SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDay: 27,
            ..Default::default()
        };
        assert_eq!(format_month_label(&dec, &locale)?, "Thg 12");
        let bound = 79.0;
        for dpi in [96_u32, 144] {
            let mut font = Font::display(dpi, Weight::Bold)?;
            let mut image = image::RgbaImage::new(200, 120);
            let clip = crate::clock::Clip {
                left: 0,
                top: 0,
                right: 200,
                bottom: 120,
            };
            let mut canvas = Canvas {
                target: Target {
                    clip,
                    image: &mut image,
                    origin: (0.0, 0.0),
                    scale: f64::from(dpi) / 96.0,
                    opacity: 1.0,
                },
                font: &mut font,
            };
            for (hour24, minute) in [(19, 26), (12, 59)] {
                let text = word_clock_format_time(&WordClockInput {
                    lang: "vi",
                    hour24,
                    minute,
                    prefix: "Bây giờ là",
                    oclock: "đúng",
                });
                let lines: Vec<&str> = text.lines().collect();
                let (_, base_em) = fit_clock_lines(&mut canvas, &lines, (17.0, 23.0, bound))?;
                for line in lines {
                    assert_eq!(canvas.trimmed(line, bound, base_em)?, line);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn widget_hover_reduced_motion_clears_stale_animation_state() {
        let mut hover = WidgetHover::default();
        assert!(hover.set(true, "calendar", (100.0, true)));
        assert!(!hover.animating(100.0));
        let snapped = hover.pose(100.0);
        assert!((snapped.scale - 1.035).abs() < 1e-9);
        assert!((snapped.offset_y + 3.0).abs() < 1e-9);
        assert!((snapped.greeting_opacity - 0.85).abs() < 1e-9);

        assert!(!hover.set(true, "calendar", (150.0, false)));
        assert!(!hover.animating(150.0));
        assert!((hover.pose(150.0).greeting_opacity - 0.85).abs() < 1e-9);
    }

    fn flow_ink_centroid(img: &image::RgbaImage) -> (f64, f64) {
        let (mut sum_w, mut sum_x, mut sum_y) = (0.0, 0.0, 0.0);
        for (x, y, px) in img.enumerate_pixels() {
            let w = f64::from(px[0]);
            sum_w += w;
            sum_x += f64::from(x) * w;
            sum_y += f64::from(y) * w;
        }
        assert!(sum_w > 0.0, "expected rendered NumberFlow ink");
        (sum_x / sum_w, sum_y / sum_w)
    }

    #[test]
    fn number_flow_end_frame_matches_settled_alignment_and_initial_width() -> Result<()> {
        let mut font = Font::animated(120, Weight::Medium)?;
        let clip = crate::clock::Clip {
            left: 0,
            top: 0,
            right: 420,
            bottom: 80,
        };
        for (initial, next) in [
            ("12:34", "12:35"),
            ("Đang sao chép 42%", "Đang sao chép 43%"),
        ] {
            for align in [0u8, 1, 2] {
                let mut flow = NumberFlow::default();
                flow.sync(initial, '.', (0.0, false));
                let anchor_x = match align {
                    1 => 20.0,
                    2 => 300.0,
                    _ => 160.0,
                };
                let mut warm = image::RgbaImage::from_pixel(420, 80, image::Rgba([0, 0, 0, 255]));
                let mut c = Canvas {
                    target: crate::canvas::Target {
                        clip,
                        image: &mut warm,
                        origin: (0.0, 0.0),
                        scale: 1.25,
                        opacity: 1.0,
                    },
                    font: &mut font,
                };
                let init_w = flow.draw(&mut c, (anchor_x, 30.0, 14.0, WHITE), (0.0, align))?;
                assert!(init_w > 0.0 && (flow.from_width - init_w).abs() < 1e-6);

                flow.sync(next, '.', (100.0, false));
                assert!((flow.from_width - init_w).abs() < 1e-6);
                assert!(flow.animating(599.9));

                let mut anim_img =
                    image::RgbaImage::from_pixel(420, 80, image::Rgba([0, 0, 0, 255]));
                let mut anim_c = Canvas {
                    target: crate::canvas::Target {
                        clip,
                        image: &mut anim_img,
                        origin: (0.0, 0.0),
                        scale: 1.25,
                        opacity: 1.0,
                    },
                    font: &mut font,
                };
                let anim_w =
                    flow.draw(&mut anim_c, (anchor_x, 30.0, 14.0, WHITE), (599.9, align))?;

                let mut settled_img =
                    image::RgbaImage::from_pixel(420, 80, image::Rgba([0, 0, 0, 255]));
                let mut settled_c = Canvas {
                    target: crate::canvas::Target {
                        clip,
                        image: &mut settled_img,
                        origin: (0.0, 0.0),
                        scale: 1.25,
                        opacity: 1.0,
                    },
                    font: &mut font,
                };
                let settled_w = flow.draw(
                    &mut settled_c,
                    (anchor_x, 30.0, 14.0, WHITE),
                    (700.0, align),
                )?;

                assert!(
                    (anim_w - settled_w).abs() < 1e-3,
                    "width mismatch for {next} align={align}: {anim_w} vs {settled_w}"
                );
                let (ax, ay) = flow_ink_centroid(&anim_img);
                let (sx, sy) = flow_ink_centroid(&settled_img);
                assert!(
                    (ax - sx).abs() < 0.25 && (ay - sy).abs() < 0.15,
                    "settle shift for {next} align={align}: anim=({ax:.2},{ay:.2}) settled=({sx:.2},{sy:.2})"
                );
            }
        }
        Ok(())
    }
}

const NUMBER_FLOW_MS: f64 = 500.0;
const DRUM_PITCH_SCALE: f64 = 1.12;
const SLOT_PAD_DIP: f64 = 1.5;

#[derive(Clone)]
struct FlowSlot {
    key: (NumberFlowKind, u16, u16),
    ch: char,
    radix: u8,
    digit: i8,
    byte_start: usize,
    byte_end: usize,
    utf16_start: usize,
    utf16_end: usize,
    from_val: f64,
    to_val: f64,
    from_alpha: f64,
    to_alpha: f64,
    from_x: f64,
    to_x: f64,
    width: f64,
    x0_frac: f64,
    width_frac: f64,
}

fn slot_motion(
    part: &vnotch_core::foundation::numberflow::NumberFlowPart,
    old: Option<&FlowSlot>,
    (cur_t, snap): (f64, bool),
) -> (f64, f64, f64, f64) {
    let digit_f = f64::from(part.digit.max(0));
    match old {
        Some(prev) if part.digit >= 0 && prev.digit >= 0 && !snap => {
            let cur = mix(prev.from_val, prev.to_val, cur_t);
            let dst = number_flow_destination(
                cur,
                i32::from(part.digit),
                i32::from(part.trend),
                i32::from(part.radix),
            );
            (
                cur,
                dst,
                mix(prev.from_alpha, prev.to_alpha, cur_t),
                mix(prev.from_x, prev.to_x, cur_t),
            )
        }
        Some(prev) if !snap => (
            digit_f,
            digit_f,
            mix(prev.from_alpha, prev.to_alpha, cur_t),
            mix(prev.from_x, prev.to_x, cur_t),
        ),
        _ => (digit_f, digit_f, if snap { 1.0 } else { 0.0 }, 0.0),
    }
}

fn make_flow_slot(
    part: vnotch_core::foundation::numberflow::NumberFlowPart,
    (byte_start, byte_end, utf16_start, utf16_end): (usize, usize, usize, usize),
    old: Option<&FlowSlot>,
    motion: (f64, bool),
) -> FlowSlot {
    let (from_val, to_val, from_alpha, from_x) = slot_motion(&part, old, motion);
    FlowSlot {
        key: (part.kind, part.group, part.slot),
        ch: part.codepoint,
        radix: part.radix.max(1),
        digit: part.digit,
        byte_start,
        byte_end,
        utf16_start,
        utf16_end,
        from_val,
        to_val,
        from_alpha,
        to_alpha: 1.0,
        from_x,
        to_x: 0.0,
        width: old.map_or(0.0, |prev| prev.width),
        x0_frac: 0.0,
        width_frac: 0.0,
    }
}

fn cluster_x_at(clusters: &[(usize, f64)], unit: usize) -> f64 {
    let mut prev_u = 0usize;
    let mut prev_x = 0.0;
    for &(end_u, end_x) in clusters {
        if unit <= end_u {
            let span = end_u.saturating_sub(prev_u);
            if span == 0 {
                return end_x;
            }
            let frac = f64::from(u32::try_from(unit - prev_u).unwrap_or(0))
                / f64::from(u32::try_from(span).unwrap_or(1));
            return prev_x + (end_x - prev_x) * frac;
        }
        prev_u = end_u;
        prev_x = end_x;
    }
    prev_x
}

fn flow_part_spans(text: &str, count: usize) -> Vec<(usize, usize, usize, usize)> {
    let mut out = Vec::with_capacity(count);
    let mut utf16 = 0usize;
    for (byte_start, ch) in text.char_indices() {
        let utf16_len = ch.len_utf16();
        out.push((
            byte_start,
            byte_start + ch.len_utf8(),
            utf16,
            utf16 + utf16_len,
        ));
        utf16 += utf16_len;
    }
    out
}

fn slot_is_static(slot: &FlowSlot) -> bool {
    slot.digit < 0 || (slot.to_val - slot.from_val).abs() < 0.001
}

#[derive(Clone, Copy)]
struct SlotDraw {
    sx: f64,
    cy: f64,
    size: f32,
    color: Color,
    saved_opacity: f64,
    t: f64,
}

fn rolling_digit_char(slot: &FlowSlot, digit: i32) -> char {
    let zero = u32::from(slot.ch).saturating_sub(u32::try_from(slot.digit).unwrap_or(0));
    let offset = u32::try_from(digit).unwrap_or(0);
    char::from_u32(zero.saturating_add(offset))
        .unwrap_or_else(|| char::from(b'0' + u8::try_from(digit).unwrap_or(0)))
}

fn draw_single_slot(canvas: &mut Canvas<'_>, slot: &FlowSlot, draw: SlotDraw) -> Result<()> {
    let mut buf = [0u8; 4];
    let alpha = mix(slot.from_alpha, slot.to_alpha, draw.t).clamp(0.0, 1.0);
    if slot.digit < 0 || (slot.to_val - slot.from_val).abs() < 0.001 {
        if alpha > 0.01 {
            canvas.target.opacity = draw.saved_opacity * alpha;
            let text = slot.ch.encode_utf8(&mut buf);
            canvas.label(text, (draw.sx, draw.cy), (draw.size, draw.color))?;
        }
        return Ok(());
    }
    let pitch = f64::from(draw.size) * DRUM_PITCH_SCALE;
    let val = mix(slot.from_val, slot.to_val, draw.t);
    let radix = i32::from(slot.radix);
    let base = vnotch_core::platform::round_to_i32_ties_even(val.floor());
    // Matches NumberFlowText.Drawing.cs: only first and first + 1 are visible on the drum.
    for step in 0..=1 {
        let row = base + step;
        let row_a = (1.0 - (f64::from(row) - val).abs() * 0.65).clamp(0.0, 1.0);
        if row_a <= 0.01 {
            continue;
        }
        let ch = rolling_digit_char(slot, row.rem_euclid(radix));
        canvas.target.opacity = draw.saved_opacity * alpha * row_a;
        let dy = (f64::from(row) - val) * pitch;
        canvas.label(
            ch.encode_utf8(&mut buf),
            (draw.sx, draw.cy + dy),
            (draw.size, draw.color),
        )?;
    }
    Ok(())
}

#[derive(Default)]
pub struct NumberFlow {
    text: String,
    slots: Vec<FlowSlot>,
    start: f64,
    duration: f64,
    from_width: f64,
    to_width: f64,
    last_size: f32,
    clusters_ready: bool,
    snap_positions: bool,
}

impl NumberFlow {
    pub fn animating(&self, now: f64) -> bool {
        self.duration > 0.0 && now >= self.start && now < self.start + self.duration
    }

    pub fn finish(&mut self) {
        self.duration = 0.0;
    }

    fn eased(&self, now: f64) -> f64 {
        if self.duration <= 0.0 || now < self.start {
            return 1.0;
        }
        let t = progress(now - self.start, self.duration);
        // Matches AnimationPrimitives._easeUiOut (0.23, 1.0, 0.32, 1.0).
        spline(t, (0.23, 1.0), (0.32, 1.0))
    }

    pub fn sync(&mut self, next: &str, decimal_sep: char, (now, reduced): (f64, bool)) -> bool {
        if self.text == next {
            if reduced && self.duration > 0.0 {
                self.duration = 0.0;
                return true;
            }
            return false;
        }
        let first = self.text.is_empty();
        let snap = first || reduced || now < self.start;
        let had_positions = self.clusters_ready;
        let cur_t = self.eased(now);
        let prev_width = mix(self.from_width, self.to_width, cur_t);
        let mut parts = Vec::new();
        number_flow_split(next, &self.text, decimal_sep, &mut parts);
        let spans = flow_part_spans(next, parts.len());
        let prev = std::mem::take(&mut self.slots);
        let mut next_slots = Vec::with_capacity(parts.len());
        for (idx, part) in parts.into_iter().enumerate() {
            let key = (part.kind, part.group, part.slot);
            let old = prev.iter().find(|s| s.key == key);
            let span = spans.get(idx).copied().unwrap_or((0, 0, 0, 0));
            next_slots.push(make_flow_slot(part, span, old, (cur_t, snap)));
        }
        self.slots = next_slots;
        self.text.replace_range(.., next);
        self.start = now;
        self.duration = if snap { 0.0 } else { NUMBER_FLOW_MS };
        self.from_width = if snap { 0.0 } else { prev_width };
        self.last_size = 0.0;
        self.clusters_ready = false;
        self.snap_positions = snap || !had_positions;
        true
    }

    fn measure_static(&mut self, canvas: &mut Canvas<'_>, size: f32) -> Result<f64> {
        if (self.last_size - size).abs() < 0.01 && self.to_width > 0.0 {
            return Ok(self.to_width);
        }
        let w = canvas.font.label(&self.text, size)?.advance / canvas.target.scale;
        self.to_width = w;
        if self.clusters_ready {
            self.apply_slot_fractions(w, true);
        }
        if self.from_width <= 0.0 {
            self.from_width = w;
        }
        self.last_size = size;
        Ok(w)
    }

    fn apply_slot_fractions(&mut self, full_width: f64, snap_from: bool) {
        for slot in &mut self.slots {
            let x0 = slot.x0_frac * full_width;
            slot.to_x = x0;
            slot.width = (slot.width_frac * full_width).max(0.0);
            if snap_from || slot.from_alpha <= 0.0 {
                slot.from_x = x0;
            }
        }
        self.to_width = full_width;
    }

    fn measure_fallback_slots(
        &mut self,
        canvas: &mut Canvas<'_>,
        (size, full_width, snap_from): (f32, f64, bool),
    ) -> Result<()> {
        let scale = canvas.target.scale;
        let mut cursor = 0.0;
        let mut buf = [0u8; 4];
        for slot in &mut self.slots {
            let s = slot.ch.encode_utf8(&mut buf);
            let adv = canvas.font.label(s, size)?.advance / scale;
            slot.width = adv;
            slot.to_x = cursor;
            if snap_from || slot.from_alpha <= 0.0 {
                slot.from_x = cursor;
            }
            cursor += adv;
        }
        let total = if full_width > 0.0 { full_width } else { cursor };
        if total > 1e-6 {
            for slot in &mut self.slots {
                slot.x0_frac = slot.to_x / total;
                slot.width_frac = slot.width / total;
            }
            self.clusters_ready = true;
        }
        self.to_width = total;
        Ok(())
    }

    fn measure(&mut self, canvas: &mut Canvas<'_>, size: f32) -> Result<()> {
        if self.clusters_ready && (self.last_size - size).abs() < 0.01 && self.to_width > 0.0 {
            return Ok(());
        }
        let scale = canvas.target.scale;
        let full_width = canvas.font.label(&self.text, size)?.advance / scale;
        let snap_from = self.from_width <= 0.0 || self.snap_positions;
        if self.clusters_ready && full_width > 0.0 {
            self.apply_slot_fractions(full_width, snap_from);
        } else {
            let clusters = canvas.font.clusters(&self.text, size)?;
            let raw_total = clusters.last().map_or(0.0, |&(_, w)| w);
            if raw_total > 1e-6 && full_width > 0.0 {
                for slot in &mut self.slots {
                    let x0 = cluster_x_at(&clusters, slot.utf16_start) / raw_total;
                    let x1 = cluster_x_at(&clusters, slot.utf16_end) / raw_total;
                    slot.x0_frac = x0;
                    slot.width_frac = (x1 - x0).max(0.0);
                }
                self.clusters_ready = true;
                self.apply_slot_fractions(full_width, snap_from);
            } else {
                self.measure_fallback_slots(canvas, (size, full_width, snap_from))?;
            }
        }
        if snap_from {
            self.from_width = self.to_width;
        }
        self.snap_positions = false;
        self.last_size = size;
        Ok(())
    }

    pub fn draw(
        &mut self,
        canvas: &mut Canvas<'_>,
        (x, y, size, color): (f64, f64, f32, Color),
        (now, align): (f64, u8),
    ) -> Result<f64> {
        if self.text.is_empty() {
            return Ok(0.0);
        }
        if !self.animating(now) {
            let w = self.measure_static(canvas, size)?;
            match align {
                1 => canvas.left(&self.text, (x, y, w + 1.0), (size, color))?,
                2 => canvas.left(&self.text, (x - w, y, w + 1.0), (size, color))?,
                _ => canvas.label(&self.text, (x, y), (size, color))?,
            }
            return Ok(w);
        }
        self.measure(canvas, size)?;
        let t = self.eased(now);
        let width = mix(self.from_width, self.to_width, t);
        let left = match align {
            1 => x,
            2 => x - width,
            _ => x - width * 0.5,
        };
        self.draw_reels(canvas, (left, y, size, color), t)?;
        Ok(width)
    }

    fn draw_static_run(
        &self,
        canvas: &mut Canvas<'_>,
        (idx, left, cy, size, color): (usize, f64, f64, f32, Color),
        (saved_opacity, t): (f64, f64),
    ) -> Result<usize> {
        let slot = &self.slots[idx];
        let shift = mix(slot.from_x, slot.to_x, t) - slot.to_x;
        let alpha = mix(slot.from_alpha, slot.to_alpha, t).clamp(0.0, 1.0);
        let run_start = slot.byte_start;
        let mut run_end = slot.byte_end;
        let run_x = left + mix(slot.from_x, slot.to_x, t);
        let mut next = idx + 1;
        while let Some(cand) = self.slots.get(next) {
            if !slot_is_static(cand) || cand.byte_start != run_end {
                break;
            }
            let cand_shift = mix(cand.from_x, cand.to_x, t) - cand.to_x;
            let cand_alpha = mix(cand.from_alpha, cand.to_alpha, t).clamp(0.0, 1.0);
            if (cand_shift - shift).abs() > 1e-3 || (cand_alpha - alpha).abs() > 1e-3 {
                break;
            }
            run_end = cand.byte_end;
            next += 1;
        }
        if alpha > 0.01
            && let Some(slice) = self.text.get(run_start..run_end)
        {
            canvas.target.opacity = saved_opacity * alpha;
            let label = canvas.font.label(slice, size)?;
            let center = (run_x + label.advance * 0.5 / canvas.target.scale, cy);
            canvas.target.draw_label(label, center, color)?;
        }
        Ok(next)
    }

    fn draw_reels(
        &self,
        canvas: &mut Canvas<'_>,
        (left, cy, size, color): (f64, f64, f32, Color),
        t: f64,
    ) -> Result<()> {
        let half_h = f64::from(size) * 0.56 + SLOT_PAD_DIP;
        let (saved_clip, saved_opacity) = (canvas.target.clip, canvas.target.opacity);
        let (scale, oy) = (canvas.target.scale, canvas.target.origin.1);
        let top = crate::canvas::pixel_bound(((oy + cy - half_h) * scale).floor());
        let bot = crate::canvas::pixel_bound(((oy + cy + half_h) * scale).ceil());
        canvas.target.clip.top = saved_clip.top.max(top);
        canvas.target.clip.bottom = saved_clip.bottom.min(bot);
        let base_draw = SlotDraw {
            sx: 0.0,
            cy,
            size,
            color,
            saved_opacity,
            t,
        };
        let mut idx = 0;
        while idx < self.slots.len() {
            let slot = &self.slots[idx];
            if slot_is_static(slot) && slot.byte_end > slot.byte_start {
                idx =
                    self.draw_static_run(canvas, (idx, left, cy, size, color), (saved_opacity, t))?;
                continue;
            }
            let sx = left + mix(slot.from_x, slot.to_x, t) + slot.width * 0.5;
            draw_single_slot(canvas, slot, SlotDraw { sx, ..base_draw })?;
            idx += 1;
        }
        canvas.target.clip = saved_clip;
        canvas.target.opacity = saved_opacity;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WidgetHoverPose {
    pub scale: f64,
    pub offset_y: f64,
    pub greeting_opacity: f64,
}

impl Default for WidgetHoverPose {
    fn default() -> Self {
        Self {
            scale: 1.0,
            offset_y: 0.0,
            greeting_opacity: 1.0,
        }
    }
}

pub fn widget_hover_allowed(widget: &str) -> bool {
    !widget.eq_ignore_ascii_case("aiusage")
}

#[derive(Default)]
pub struct WidgetHover {
    flags: u8,
    started: Option<f64>,
    from_lift: f64,
    from_dim: f64,
}

impl WidgetHover {
    const ACTIVE: u8 = 1;
    const REDUCED: u8 = 2;

    fn active(&self) -> bool {
        self.flags & Self::ACTIVE != 0
    }

    fn reduced(&self) -> bool {
        self.flags & Self::REDUCED != 0
    }

    fn values(&self, now: f64) -> (f64, f64) {
        let target = f64::from(self.active());
        let Some(start) = self.started else {
            return (target, target);
        };
        if self.reduced() {
            return (target, target);
        }
        let dt = now - start;
        let lift_e = if self.active() {
            exponential(progress(dt, 350.0), 6.0)
        } else {
            1.0 - (1.0 - progress(dt, 250.0)).powi(3)
        };
        let dim_dur = if self.active() { 450.0 } else { 360.0 };
        let dim_e = 0.5 * (1.0 - (std::f64::consts::PI * progress(dt, dim_dur)).cos());
        (
            mix(self.from_lift, target, lift_e),
            mix(self.from_dim, target, dim_e),
        )
    }

    pub fn set(&mut self, hovered: bool, widget: &str, (now, reduced): (f64, bool)) -> bool {
        let next = hovered && widget_hover_allowed(widget);
        if reduced {
            self.flags |= Self::REDUCED;
            self.started = None;
        } else {
            self.flags &= !Self::REDUCED;
        }
        if self.active() == next {
            return false;
        }
        (self.from_lift, self.from_dim) = self.values(now);
        if next {
            self.flags |= Self::ACTIVE;
        } else {
            self.flags &= !Self::ACTIVE;
        }
        self.started = (!reduced).then_some(now);
        true
    }

    pub fn pose(&self, now: f64) -> WidgetHoverPose {
        let (lift, dim) = self.values(now);
        WidgetHoverPose {
            scale: 1.0 + 0.035 * lift,
            offset_y: -3.0 * lift,
            greeting_opacity: 1.0 - 0.15 * dim,
        }
    }

    pub fn animating(&self, now: f64) -> bool {
        if self.reduced() {
            return false;
        }
        let limit = if self.active() { 450.0 } else { 360.0 };
        self.started.is_some_and(|s| now < s + limit)
    }
}

#[derive(Default)]
pub struct WeatherMotion {
    flags: u8,
    loading_started: f64,
    reveal_started: Option<f64>,
}

impl WeatherMotion {
    const LOADING: u8 = 1;
    const REDUCED: u8 = 2;
    const HAD_FORECAST: u8 = 4;

    pub fn is_loading(&self) -> bool {
        self.flags & Self::LOADING != 0
    }

    pub fn set_loading(&mut self, loading: bool, (now, reduced): (f64, bool)) {
        if reduced {
            self.flags |= Self::REDUCED;
        } else {
            self.flags &= !Self::REDUCED;
        }
        if loading && !self.is_loading() {
            self.loading_started = now;
        }
        if loading {
            self.flags |= Self::LOADING;
        } else {
            self.flags &= !Self::LOADING;
        }
    }

    pub fn on_forecast(&mut self, has_forecast: bool, (now, reduced): (f64, bool)) {
        if reduced {
            self.flags |= Self::REDUCED;
        } else {
            self.flags &= !Self::REDUCED;
        }
        let had = self.flags & Self::HAD_FORECAST != 0;
        if has_forecast {
            if !had && self.is_loading() {
                self.reveal_started = (!reduced).then_some(now);
            }
            self.flags &= !Self::LOADING;
            self.flags |= Self::HAD_FORECAST;
        } else {
            self.flags &= !Self::HAD_FORECAST;
            self.reveal_started = None;
        }
    }

    pub fn skeleton_opacity(&self, now: f64) -> Option<f64> {
        if !self.is_loading() {
            return None;
        }
        if self.flags & Self::REDUCED != 0 {
            return Some(0.78);
        }
        let phase = ((now - self.loading_started).max(0.0) / 950.0).rem_euclid(2.0);
        let u = if phase <= 1.0 { phase } else { 2.0 - phase };
        let eased = 0.5 * (1.0 - (std::f64::consts::PI * u).cos());
        Some(0.55 + 0.45 * eased)
    }

    pub fn reveal_pose(&self, now: f64) -> (f64, f64) {
        let Some(start) = self.reveal_started else {
            return (1.0, 0.0);
        };
        if self.flags & Self::REDUCED != 0 {
            return (1.0, 0.0);
        }
        let t = exponential(progress(now - start, 420.0), 5.0);
        (t, 8.0 * (1.0 - t))
    }

    pub fn animating(&self, now: f64) -> bool {
        if self.flags & Self::REDUCED != 0 {
            return false;
        }
        self.is_loading() || self.reveal_started.is_some_and(|s| now - s < 420.0)
    }
}

pub fn draw_weather_skeleton(canvas: &mut Canvas<'_>, pulse_alpha: f64) {
    let saved = canvas.target.opacity;
    for (y, w, h, r, alpha) in [
        (-40.0, 68.0, 12.0, 6.0, 0x4d),
        (-25.0, 52.0, 28.0, 7.0, 0x5e),
        (15.0, 80.0, 12.0, 6.0, 0x46),
        (30.0, 62.0, 10.0, 5.0, 0x38),
    ] {
        canvas.target.opacity = saved * pulse_alpha * (f64::from(alpha) / 255.0);
        canvas.fill([0.0, y, w, h], r, WHITE);
    }
    canvas.target.opacity = saved;
}

pub fn next_widget(current: &str, forward: bool) -> &'static str {
    use crate::settings_editor::EXPANDED;
    // "none" is a Settings choice. A hidden widget cannot receive another swipe.
    let count = EXPANDED.len() - 1;
    let index = EXPANDED[..count]
        .iter()
        .position(|id| id.eq_ignore_ascii_case(current))
        .unwrap_or(0);
    EXPANDED[(index + if forward { 1 } else { count - 1 }) % count]
}

enum WidgetTransition {
    Snap {
        start: f64,
        from: f64,
    },
    Switch {
        start: f64,
        exit: f64,
        from: f64,
        opacity: f64,
    },
}

pub struct WidgetMotion {
    transition: Option<WidgetTransition>,
    outgoing: Option<String>,
    pub offset: f64,
    pub opacity: f64,
}

impl Default for WidgetMotion {
    fn default() -> Self {
        Self {
            transition: None,
            outgoing: None,
            offset: 0.,
            opacity: 1.,
        }
    }
}

impl WidgetMotion {
    pub fn mode<'a>(&'a self, selected: &'a str) -> &'a str {
        self.outgoing.as_deref().unwrap_or(selected)
    }

    pub fn animating(&self) -> bool {
        self.transition.is_some()
    }

    pub fn drag(&mut self, dx: f64) {
        if dx.abs() > 2. && !matches!(self.transition, Some(WidgetTransition::Switch { .. })) {
            self.transition = None;
            self.offset = (dx * 0.42).clamp(-10., 10.);
        }
    }

    pub fn snap(&mut self, now: f64) {
        if self.offset.abs() > 0. && self.transition.is_none() {
            self.transition = Some(WidgetTransition::Snap {
                start: now,
                from: self.offset,
            });
        }
    }

    pub fn switch(&mut self, current: &str, forward: bool, now: f64) {
        self.sample(now);
        self.outgoing.get_or_insert_with(|| current.to_owned());
        self.transition = Some(WidgetTransition::Switch {
            start: now,
            exit: if forward { -16. } else { 16. },
            from: self.offset,
            opacity: self.opacity,
        });
    }

    pub fn sample(&mut self, now: f64) {
        use crate::motion::{exponential, mix, progress};
        match self.transition {
            None => return,
            Some(WidgetTransition::Snap { start, from }) => {
                let t = progress(now - start, 180.);
                self.offset = from * (1. - exponential(t, 6.));
                if t < 1. {
                    return;
                }
            }
            Some(WidgetTransition::Switch {
                start,
                exit,
                from,
                opacity,
            }) => {
                let elapsed = now - start;
                if elapsed < 130. {
                    let t = progress(elapsed, 130.).powi(2);
                    self.offset = mix(from, exit, t);
                    self.opacity = opacity * (1. - t);
                    return;
                }
                self.outgoing = None;
                let t = progress(elapsed - 130., 300.);
                self.offset = -exit * (1. - exponential(t, 7.));
                self.opacity = exponential(t, 6.);
                if t < 1. {
                    return;
                }
            }
        }
        *self = Self::default();
    }
}

pub fn weather_enabled(data: &NotchSettings, probe: bool) -> bool {
    let flags = WeatherActiveFlags {
        enable_weather: data.enable_weather,
        local_only: data.enable_local_only_mode,
        allow_online: data.allow_online_weather,
    };
    !probe && flags.is_active()
}

pub fn delay(t: &SYSTEMTIME, seconds: bool) -> Duration {
    let ms = u64::from(t.wMilliseconds);
    Duration::from_millis(if seconds {
        1015 - ms
    } else {
        (60015 - u64::from(t.wSecond) * 1000 - ms).max(25)
    })
}

fn time_text(t: &SYSTEMTIME) -> String {
    format!("{:02}:{:02}", t.wHour, t.wMinute)
}

fn short_date(t: &SYSTEMTIME) -> Result<String> {
    use std::ptr::null;
    use windows_sys::Win32::Globalization::{DATE_SHORTDATE, GetDateFormatEx};
    let mut buf = [0u16; 128];
    // SAFETY: Use the current user's short date pattern. The buffer length includes the terminator.
    let n = unsafe {
        GetDateFormatEx(
            null(),
            DATE_SHORTDATE,
            t,
            null(),
            buf.as_mut_ptr(),
            i32::try_from(buf.len())?,
            null(),
        )
    };
    if n == 0 {
        crate::media::report(format_args!(
            "short date: {}",
            std::io::Error::last_os_error()
        ));
        return Ok(String::new());
    }
    Ok(String::from_utf16_lossy(&buf[..usize::try_from(n - 1)?]))
}

use crate::canvas::Canvas;
use vnotch_core::i18n::LocaleService;

pub struct Content<'a> {
    pub view: &'a crate::motion::MainView,
    pub frame: &'a crate::motion::Frame,
    pub time: &'a SYSTEMTIME,
    pub locale: &'a LocaleService,
}

#[derive(Clone, Copy)]
pub enum ClockSlot {
    Timer,
    Media(f64, f64),
}

fn weather_icons() -> Result<&'static image::GrayImage> {
    static ICONS: std::sync::OnceLock<image::GrayImage> = std::sync::OnceLock::new();
    if let Some(icons) = ICONS.get() {
        return Ok(icons);
    }
    let icons = image::load_from_memory(include_bytes!("weather-icons.png"))?.into_luma8();
    Ok(ICONS.get_or_init(|| icons))
}

fn weather_icon_index(code: i32, day: bool) -> u32 {
    match weather_icon(code, day) {
        "☀" => 0,
        "☾" => 1,
        "⛅" => 2,
        "🌫" => 4,
        "☂" => 5,
        "❄" => 6,
        "⛈" => 7,
        _ => 3,
    }
}

const IDLE_EM: f32 = 13.0;
const IDLE_ENTER_MS: f64 = 420.0;
const IDLE_EXIT_MS: f64 = 280.0;
const WEATHER_GAP: f64 = 14.0;
const ICON_GAP: f64 = 4.0;

#[derive(Default)]
struct IdleRun {
    flow: NumberFlow,
    reveal: ValueTween,
    width: ValueTween,
}

impl IdleRun {
    fn sync(
        &mut self,
        font: &mut Font,
        text: Option<&str>,
        (now, reduced): (f64, bool),
    ) -> Result<()> {
        let hidden = self.amount(now) <= 0.0;
        let Some(text) = text else {
            if hidden || reduced {
                *self = Self::default();
            } else {
                self.reveal.set_button(0.0, now, IDLE_EXIT_MS);
            }
            return Ok(());
        };
        let duration = if reduced { 0.0 } else { IDLE_ENTER_MS };
        self.reveal.set_button(1.0, now, duration);
        let snap = hidden || reduced;
        if !snap && self.flow.text == text {
            return Ok(());
        }
        let width = font.label(text, IDLE_EM)?.advance / font.scale();
        if snap {
            self.width = ValueTween::snap(width, Curve::Button);
        } else {
            self.width.set_button(width, now, duration);
        }
        self.sync_digits(text, (now, snap));
        Ok(())
    }

    fn sync_digits(&mut self, text: &str, (now, snap): (f64, bool)) {
        let wrap = match text {
            ":00" => Some(":59"),
            "00:00" => Some("23:59"),
            _ => None,
        }
        .filter(|previous| !snap && self.flow.text == *previous);
        self.flow.sync(text, '.', (now, snap));
        if let Some(previous) = wrap {
            for (slot, digit) in self.flow.slots.iter_mut().zip(previous.bytes()) {
                if digit.is_ascii_digit() {
                    slot.radix = digit - b'0' + 1;
                    slot.from_val = -1.0;
                    slot.to_val = 0.0;
                }
            }
        }
    }

    fn amount(&self, now: f64) -> f64 {
        self.reveal.value(now).clamp(0.0, 1.0)
    }

    fn animating(&self, now: f64) -> bool {
        self.reveal.animating(now) || self.flow.animating(now) || self.width.animating(now)
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "DirectWrite accepts single-precision em sizes for the compact labels"
    )]
    fn draw(
        &mut self,
        canvas: &mut Canvas<'_>,
        (center, y, scale): (f64, f64, f64),
        (now, color): (f64, Color),
    ) -> Result<()> {
        if self.flow.animating(now) && scale >= 0.1 {
            let size = (f64::from(IDLE_EM) * scale) as f32;
            self.flow.draw(canvas, (center, y, size, color), (now, 0))?;
        } else {
            let label = canvas.font.label(&self.flow.text, IDLE_EM)?;
            canvas
                .target
                .draw_label_scaled(label, (center, y), (scale, color))?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct IdleWidget {
    clock: IdleRun,
    seconds: IdleRun,
    date: IdleRun,
    weather: IdleRun,
    icons: [ValueTween; 8],
}

impl IdleWidget {
    fn runs(&self) -> [&IdleRun; 4] {
        [&self.clock, &self.seconds, &self.date, &self.weather]
    }

    fn animating(&self, now: f64) -> bool {
        self.runs().iter().any(|run| run.animating(now))
            || self.icons.iter().any(|icon| icon.animating(now))
    }

    fn amount(&self, now: f64) -> f64 {
        self.runs()
            .iter()
            .map(|run| run.amount(now))
            .fold(0.0, f64::max)
    }

    fn sync_weather(
        &mut self,
        font: &mut Font,
        forecast: Option<&WeatherForecast>,
        (now, reduced): (f64, bool),
    ) -> Result<()> {
        let snap = reduced || self.weather.amount(now) <= 0.0;
        let temp = forecast.map(|f| format!("{}°", f.temperature));
        self.weather.sync(font, temp.as_deref(), (now, reduced))?;
        let icon = forecast.map(|f| weather_icon_index(f.weather_code, f.is_day));
        for (index, weight) in (0..).zip(&mut self.icons) {
            if let Some(icon) = icon {
                let target = f64::from(index == icon);
                if snap {
                    *weight = ValueTween::snap(target, Curve::CubicOut);
                } else {
                    weight.set(target, now, IDLE_EXIT_MS);
                }
            } else if snap {
                *weight = ValueTween::default();
            }
        }
        Ok(())
    }

    fn draw(
        &mut self,
        canvas: &mut Canvas<'_>,
        frame: &crate::motion::Frame,
        color: Color,
    ) -> Result<()> {
        let now = frame.now;
        let peak = self.amount(now);
        if peak <= 0.0 {
            return Ok(());
        }
        let icon_width = f64::from(IDLE_EM) + ICON_GAP;
        let gap = WEATHER_GAP * self.clock.amount(now).min(self.weather.amount(now)) / peak;
        let labels = self
            .runs()
            .iter()
            .map(|run| run.width.value(now) * run.amount(now))
            .sum::<f64>();
        let width = gap + (labels + icon_width * self.weather.amount(now)) / peak;
        if width <= 0.0 {
            return Ok(());
        }
        let margins = if frame.privacy.is_some() { 48.0 } else { 16.0 };
        let fit = ((frame.width - margins) / width).clamp(0.0, 1.0);
        let zoom = fit * frame.idle_scale * mix(0.85, 1.0, peak);
        let opacity = canvas.target.opacity;
        let mut left = -width * zoom * 0.5;
        for (run, icons) in [
            (&mut self.clock, None),
            (&mut self.seconds, None),
            (&mut self.date, None),
            (&mut self.weather, Some(&self.icons)),
        ] {
            let amount = run.amount(now);
            let share = amount / peak;
            let scale = zoom * share;
            if scale <= 0.0 {
                continue;
            }
            let y = 8.0 * (1.0 - amount) * zoom;
            canvas.target.opacity = opacity * share;
            if let Some(icons) = icons {
                left += gap * zoom;
                let center = left + f64::from(IDLE_EM) * scale * 0.5;
                Self::draw_icons(canvas, icons, (center, y, scale), (now, color))?;
                left += icon_width * scale;
            }
            let advance = run.width.value(now) * scale;
            run.draw(canvas, (left + advance * 0.5, y, scale), (now, color))?;
            left += advance;
        }
        Ok(())
    }

    fn draw_icons(
        canvas: &mut Canvas<'_>,
        icons: &[ValueTween],
        (x, y, scale): (f64, f64, f64),
        (now, color): (f64, Color),
    ) -> Result<()> {
        let opacity = canvas.target.opacity;
        let atlas = weather_icons()?;
        for (index, icon) in (0..).zip(icons) {
            let weight = icon.value(now);
            if weight > 0.0 {
                canvas.target.opacity = opacity * weight;
                canvas.morph_icon(
                    f64::from(IDLE_EM) / 20.0 * scale,
                    (atlas, index),
                    (x, y),
                    (mix(0.85, 1.0, weight), 0.0, color),
                );
            }
        }
        canvas.target.opacity = opacity;
        Ok(())
    }
}

pub struct Widgets {
    font: Font,
    scale: f64,
    pub weather_loading: bool,
    pub weather_motion: WeatherMotion,
    pub hover: WidgetHover,
    idle: Option<IdleWidget>,
    usage_flows: crate::usage_view::CompactFlows,
    clock_flows: Vec<NumberFlow>,
    temp_flow: NumberFlow,
    limits_flow: NumberFlow,
    now_override: Option<f64>,
}

fn system_time_ms(t: &SYSTEMTIME) -> f64 {
    f64::from(t.wHour) * 3_600_000.0
        + f64::from(t.wMinute) * 60_000.0
        + f64::from(t.wSecond) * 1000.0
        + f64::from(t.wMilliseconds)
}

impl Widgets {
    pub fn get(slot: &mut Option<Self>, dpi: u32) -> Result<&mut Self> {
        if slot.is_none() {
            *slot = Some(Self::new(dpi)?);
        }
        slot.as_mut().ok_or_else(|| "missing widget fonts".into())
    }

    pub fn new(dpi: u32) -> Result<Self> {
        Ok(Self {
            font: Font::display(dpi, Weight::Bold)?,
            scale: f64::from(dpi) / 96.0,
            weather_loading: false,
            weather_motion: WeatherMotion::default(),
            hover: WidgetHover::default(),
            idle: None,
            usage_flows: Default::default(),
            clock_flows: Vec::new(),
            temp_flow: NumberFlow::default(),
            limits_flow: NumberFlow::default(),
            now_override: None,
        })
    }

    pub fn set_now(&mut self, now: f64) {
        self.now_override = Some(now);
    }

    pub fn set_weather_loading(&mut self, loading: bool) -> bool {
        let changed = self.weather_loading != loading;
        self.weather_loading = loading;
        changed
    }

    pub fn animating(&self, now: f64) -> bool {
        self.weather_motion.animating(now)
            || self.hover.animating(now)
            || self.idle.as_ref().is_some_and(|idle| idle.animating(now))
            || self.usage_flows.iter().any(|f| f.animating(now))
            || self.clock_flows.iter().any(|f| f.animating(now))
            || self.temp_flow.animating(now)
            || self.limits_flow.animating(now)
    }

    pub(crate) fn prepare_idle(
        slot: &mut Option<Self>,
        dpi: u32,
        (frame, time): (&crate::motion::Frame, &SYSTEMTIME),
        view: &crate::motion::MainView,
    ) -> Result<Option<(Color, f64)>> {
        if frame.idle_alpha <= 0.0 || view.settings.idle_opacity <= 0.0 {
            if let Some(widgets) = slot {
                widgets.idle = None;
            }
            return Ok(None);
        }
        let visible =
            view.settings.idle_widget != "none" && (!view.settings.idle_hover_only || view.hovered);
        if !visible && slot.as_ref().is_none_or(|w| w.idle.is_none()) {
            return Ok(None);
        }
        let widgets = Self::get(slot, dpi)?;
        let idle = widgets.idle.get_or_insert_with(IdleWidget::default);
        let font = &mut widgets.font;
        let a = view.settings.notch_appearance();
        let timing = (frame.now, view.reduced());
        let clock = (visible && a.show_time).then(|| time_text(time));
        let seconds = (visible && a.show_seconds).then(|| format!(":{:02}", time.wSecond));
        let date = (visible && a.show_date)
            .then(|| short_date(time))
            .transpose()?
            .filter(|text| !text.is_empty())
            .map(|text| format!("  {text}"));
        idle.clock.sync(font, clock.as_deref(), timing)?;
        idle.seconds.sync(font, seconds.as_deref(), timing)?;
        idle.date.sync(font, date.as_deref(), timing)?;
        let allowed = weather_enabled(&view.settings, false);
        let forecast = view
            .forecast
            .as_ref()
            .filter(|_| visible && a.show_weather && allowed);
        idle.sync_weather(font, forecast, (frame.now, view.reduced() || !allowed))?;
        let amount = idle.amount(frame.now);
        if amount <= 0.0 {
            if clock.is_none() && forecast.is_none() {
                widgets.idle = None;
            }
            return Ok(None);
        }
        let ink = if a.dark_ink {
            crate::canvas::DARK_INK
        } else {
            WHITE
        };
        Ok(Some((ink, a.widget_opacity * amount)))
    }

    pub fn compact(
        &mut self,
        target: Target<'_>,
        frame: &crate::motion::Frame,
        color: Color,
    ) -> Result<()> {
        if let Some(idle) = &mut self.idle {
            idle.draw(
                &mut Canvas {
                    target,
                    font: &mut self.font,
                },
                frame,
                color,
            )?;
        }
        Ok(())
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "DirectWrite uses single-precision font sizes"
    )]
    pub fn month(
        &mut self,
        mut target: Target<'_>,
        content: &Content<'_>,
        zoom: f64,
    ) -> Result<(f64, f64)> {
        let month = format_month_label(content.time, content.locale)?;
        let width = self.font.label(&month, 15.0)?.advance / self.scale;
        // CalendarMonthColumn is Auto with a 40 DIP minimum and -1,0,5,0 margins.
        // The dial sits 1 DIP inside the 40 DIP column boundary at minimum width.
        let extra = (width + 4.0 - 41.0).clamp(0.0, 151.85 - 92.0 - 41.0);
        let visible = width.min(55.85);
        let fit = (55.85 / width.max(1.0)).min(1.0);
        let label = self.font.label(&month, (15.0 * fit) as f32)?;
        target.draw_label_scaled(label, (visible * 0.5 * zoom, 0.0), (zoom, WHITE))?;
        Ok((extra, visible))
    }

    fn expanded_weather(
        (motion, temp_flow, limits_flow, weather_loading): (
            &mut WeatherMotion,
            &mut NumberFlow,
            &mut NumberFlow,
            bool,
        ),
        canvas: &mut Canvas<'_>,
        content: &Content<'_>,
        (now, reduced): (f64, bool),
    ) -> Result<()> {
        let loading = weather_loading && content.view.forecast.is_none();
        motion.set_loading(loading, (now, reduced));
        if content.view.forecast.is_some() {
            motion.on_forecast(true, (now, reduced));
        }
        if let Some(pulse) = motion.skeleton_opacity(now) {
            draw_weather_skeleton(canvas, pulse);
            return Ok(());
        }
        let reveal = motion.reveal_pose(now);
        content.weather_flow(canvas, (temp_flow, limits_flow), (reveal, (now, reduced)))
    }

    fn draw_expanded_weather(
        &mut self,
        target: Target<'_>,
        content: &Content<'_>,
        timing: (f64, bool),
    ) -> Result<()> {
        let mut canvas = Canvas {
            target,
            font: &mut self.font,
        };
        Self::expanded_weather(
            (
                &mut self.weather_motion,
                &mut self.temp_flow,
                &mut self.limits_flow,
                self.weather_loading,
            ),
            &mut canvas,
            content,
            timing,
        )
    }

    pub fn expanded(
        &mut self,
        target: Target<'_>,
        content: &Content<'_>,
        (scale, month_shift): (f64, f64),
    ) -> Result<()> {
        let (view, frame, locale) = (content.view, content.frame, content.locale);
        let now = self
            .now_override
            .unwrap_or_else(|| system_time_ms(content.time));
        let timing = (now, view.reduced());
        if view.visible_widget() == "weather" {
            return self.draw_expanded_weather(target, content, timing);
        }
        let mut canvas = Canvas {
            target,
            font: &mut self.font,
        };
        match view.visible_widget() {
            "wordclock" | "digitalclock" => content.text_clock_flow(
                &mut canvas,
                (ClockSlot::Media(scale, month_shift), &mut self.clock_flows),
                timing,
            ),
            "calendar" => content.calendar(&mut canvas),
            "aiusage" => crate::usage_view::compact(
                &mut canvas,
                (view, frame),
                locale,
                &mut self.usage_flows,
            ),
            "sysmon" => {
                view.system
                    .draw(&mut canvas, &view.settings.accent_color, frame.system_bars)
            }
            _ => Ok(()),
        }
    }
}

impl Content<'_> {
    fn clock_label(&self, word: bool) -> Result<String> {
        use vnotch_core::foundation::controls::{WordClockInput, word_clock_format_time};
        if !word {
            return Ok(time_text(self.time));
        }
        Ok(word_clock_format_time(&WordClockInput {
            lang: &self.locale.current_language(),
            hour24: i32::from(self.time.wHour),
            minute: i32::from(self.time.wMinute),
            prefix: &self.locale.get("wordClock.prefix"),
            oclock: &self.locale.get("wordClock.oclock"),
        }))
    }

    fn clock_metrics(word: bool, slot: ClockSlot) -> (f32, f64) {
        match (word, slot) {
            (true, ClockSlot::Timer) => (30.0, 38.0),
            (true, ClockSlot::Media(_, _)) => (17.0, 23.0),
            (false, ClockSlot::Timer) => (50.0, 50.0),
            (false, ClockSlot::Media(_, _)) => (48.0, 48.0),
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "DirectWrite accepts f32 em sizes, here at most 50 DIPs"
    )]
    fn draw_clock_line(
        canvas: &mut Canvas<'_>,
        (line, flow): (&str, &mut NumberFlow),
        (x, y, base_em, scale, max_w): (f64, f64, f32, f64, Option<f64>),
        (now, reduced): (f64, bool),
    ) -> Result<()> {
        flow.sync(line, '.', (now, reduced));
        if scale <= 1e-4 {
            return Ok(());
        }
        if (scale - 1.0).abs() > 1e-4 && !flow.animating(now) {
            let font_scale = canvas.font.scale();
            let (text, cx) = if let Some(limit) = max_w {
                let text = canvas.trimmed(line, limit / scale, base_em)?;
                if text.is_empty() {
                    return Ok(());
                }
                let adv = canvas.font.label(&text, base_em)?.advance / font_scale;
                (text, x + adv * 0.5 * scale)
            } else {
                (line.to_owned(), x)
            };
            let label = canvas.font.label(&text, base_em)?;
            return canvas
                .target
                .draw_label_scaled(label, (cx, y), (scale, WHITE));
        }
        let em = (f64::from(base_em) * scale) as f32;
        if let Some(limit) = max_w {
            if flow.animating(now) {
                flow.draw(canvas, (x, y, em, WHITE), (now, 1))?;
            } else {
                canvas.left(line, (x, y, limit), (em, WHITE))?;
            }
        } else {
            flow.draw(canvas, (x, y, em, WHITE), (now, 0))?;
        }
        Ok(())
    }

    fn clock_layout(&self, slot: ClockSlot) -> (bool, (f64, f64), f64, f64) {
        match slot {
            ClockSlot::Timer => (
                self.view.settings.clock_page_style == "wordclock",
                (95.0, 129.0),
                150.0,
                self.frame.timer.extra.unfold.clock_scale,
            ),
            ClockSlot::Media(s, shift) => {
                let word = self.view.visible_widget() == "wordclock";
                let shift = shift.clamp(0.0, 24.0);
                let (bound, center_x) = if word {
                    ((94.0 - shift).max(70.0), (89.0 + shift * 0.5) * s)
                } else {
                    ((92.0 - shift).max(68.0), (88.0 + shift * 0.5) * s)
                };
                (word, (center_x, 0.0), bound, s)
            }
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "DirectWrite accepts f32 em sizes, here at most 50 DIPs"
    )]
    pub fn text_clock_flow(
        &self,
        canvas: &mut Canvas<'_>,
        (slot, flows): (ClockSlot, &mut Vec<NumberFlow>),
        timing: (f64, bool),
    ) -> Result<()> {
        let (word, center, bound, scale) = self.clock_layout(slot);
        let text = self.clock_label(word)?;
        let (size, line_height) = Self::clock_metrics(word, slot);
        let lines: Vec<&str> = text.lines().collect();
        flows.resize_with(lines.len(), NumberFlow::default);
        let height = f64::from(u32::try_from(lines.len()).unwrap_or(1)) * line_height;
        let (fit, base_em) = fit_clock_lines(canvas, &lines, (size, line_height, bound))?;
        let zoom = scale * fit;
        let mut y = center.1 - (height - line_height) * zoom / 2.0;
        let left_bound = (word && !matches!(slot, ClockSlot::Timer)).then_some(bound * scale);
        let x = if left_bound.is_some() {
            center.0 - bound * 0.5 * scale
        } else {
            center.0
        };
        for (line, flow) in lines.iter().zip(flows.iter_mut()) {
            let geom = (x, y, base_em, scale, left_bound);
            Self::draw_clock_line(canvas, (line, flow), geom, timing)?;
            y += line_height * zoom;
        }
        Ok(())
    }

    fn weather_values(&self) -> (String, String, String, String) {
        let locale = self.locale;
        let forecast = self.view.forecast.as_ref();
        let active = weather_enabled(&self.view.settings, false);
        if let Some(reading) = forecast.filter(|_| active) {
            (
                reading.city.clone(),
                format!("{}°", reading.temperature),
                locale.get(&reading.localization_key),
                locale
                    .get("weather.highLow")
                    .replace("{0}", &reading.high.to_string())
                    .replace("{1}", &reading.low.to_string()),
            )
        } else if active {
            (
                locale.get("weather.unavailable"),
                "—°".into(),
                locale.get("weather.retryLater"),
                String::new(),
            )
        } else {
            (
                locale.get("weather.disabled"),
                "—°".into(),
                locale.get("weather.enableInSettings"),
                String::new(),
            )
        }
    }

    fn weather_flow(
        &self,
        canvas: &mut Canvas<'_>,
        (temp_flow, limits_flow): (&mut NumberFlow, &mut NumberFlow),
        ((reveal_alpha, reveal_dy), (now, reduced)): ((f64, f64), (f64, bool)),
    ) -> Result<()> {
        let (city, temp, condition, limits) = self.weather_values();
        let shift = if limits.is_empty() { 7.0 } else { 0.0 } + reveal_dy;
        let show_arrow = self.view.forecast.is_some()
            && weather_enabled(&self.view.settings, false)
            && self.view.settings.manual_city.trim().is_empty();
        let city_max = if show_arrow { 104.0 } else { 118.0 };
        let saved = canvas.target.opacity;
        canvas.target.opacity = saved * reveal_alpha;
        canvas.left(&city, (0.0, -34.0 + shift, city_max), (11.5, WHITE))?;
        if show_arrow {
            let trimmed = canvas.trimmed(&city, city_max, 11.5)?;
            let city_w = canvas.font.label(&trimmed, 11.5)?.advance / canvas.target.scale;
            draw_location_arrow(canvas, (city_w + 4.0, -34.0 + shift));
        }
        temp_flow.sync(&temp, '.', (now, reduced));
        temp_flow.draw(canvas, (-1.0, -11.0 + shift, 31.0, WHITE), (now, 1))?;
        canvas.left(&condition, (0.0, 21.0 + shift, 130.0), (11.0, WHITE))?;
        if !limits.is_empty() {
            limits_flow.sync(&limits, '.', (now, reduced));
            limits_flow.draw(canvas, (0.0, 35.0 + reveal_dy, 10.5, [179; 3]), (now, 1))?;
        }
        canvas.target.opacity = saved;
        Ok(())
    }
}

fn draw_location_arrow(canvas: &mut Canvas<'_>, (x, cy): (f64, f64)) {
    const PATH: [[f64; 2]; 6] = [
        [21.0, 3.0],
        [3.0, 10.53],
        [3.0, 11.51],
        [9.84, 14.16],
        [12.48, 21.0],
        [13.46, 21.0],
    ];
    let scale = 10.0 / 18.0;
    let pts = PATH.map(|[px, py]| [x + (px - 3.0) * scale, cy - 5.0 + (py - 3.0) * scale]);
    canvas.fill_polygon(&pts, WHITE);
}

const CALENDAR_WHEEL_THROTTLE_MS: f64 = 70.0;
const MONTH_HALF_MS: f64 = 140.0;
const MONTH_TOTAL_MS: f64 = 280.0;

fn unit_f32(elapsed: f64, duration: f64) -> f32 {
    let frac = (elapsed / duration.max(1.0)).clamp(0.0, 1.0);
    let steps = vnotch_core::platform::round_to_i32_ties_even(frac * 10_000.0).clamp(0, 10_000);
    f32::from(i16::try_from(steps).unwrap_or(10_000)) / 10_000.0
}

fn highlight_pulse(u: f64) -> (f64, f64) {
    let sine = |t: f64| 0.5 * (1.0 - (std::f64::consts::PI * t.clamp(0.0, 1.0)).cos());
    if u <= 0.0 || u >= 1.0 {
        (1.0, 1.0)
    } else if u < 0.28 {
        let s = sine(u / 0.28);
        (1.0 + 0.085 * s, 1.0 - 0.07 * s)
    } else if u < 0.62 {
        let s = sine((u - 0.28) / 0.34);
        (1.085 - 0.11 * s, 0.93 + 0.09 * s)
    } else {
        let s = sine((u - 0.62) / 0.38);
        (0.975 + 0.025 * s, 1.02 - 0.02 * s)
    }
}

#[derive(Default)]
struct MonthAnim {
    shown: String,
    next: String,
    pending: Option<(String, i32)>,
    start: Option<f64>,
    dir: i32,
}

impl MonthAnim {
    fn settle(&mut self, now: f64) {
        if !self.start.is_some_and(|s| now - s >= MONTH_TOTAL_MS) {
            return;
        }
        self.shown = std::mem::take(&mut self.next);
        self.start = None;
        if let Some((queued, dir)) = self.pending.take()
            && queued != self.shown
        {
            self.next = queued;
            self.dir = if dir == 0 { 1 } else { dir };
            self.start = Some(now);
        }
    }

    fn sync(&mut self, month: &str, dir: i32, (now, reduced): (f64, bool)) {
        self.settle(now);
        if self.shown.is_empty() || reduced {
            self.shown.clear();
            self.shown.push_str(month);
            self.next.clear();
            self.pending = None;
            self.start = None;
            return;
        }
        let target = if self.start.is_some() {
            self.next.as_str()
        } else {
            self.shown.as_str()
        };
        if target == month {
            self.pending = None;
            return;
        }
        if self.start.is_some() {
            self.pending = Some((month.to_owned(), dir));
        } else {
            self.next.clear();
            self.next.push_str(month);
            self.dir = if dir == 0 { 1 } else { dir };
            self.start = Some(now);
        }
    }

    fn sample(&self, now: f64) -> (String, f64, f64, f32) {
        let Some(start) = self.start else {
            return (self.shown.clone(), 0.0, 1.0, 1.0);
        };
        let elapsed = (now - start).max(0.0);
        let dir = f64::from(self.dir);
        if elapsed < MONTH_HALF_MS {
            let t = (elapsed / MONTH_HALF_MS).clamp(0.0, 1.0);
            let eased = t * t * t;
            let tf = unit_f32(elapsed, MONTH_HALF_MS);
            let scale = 1.0 - 0.15 * tf * tf * tf;
            (self.shown.clone(), -8.0 * dir * eased, 1.0 - eased, scale)
        } else if elapsed < MONTH_TOTAL_MS {
            let phase = elapsed - MONTH_HALF_MS;
            let t = (phase / MONTH_HALF_MS).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            let tf = unit_f32(phase, MONTH_HALF_MS);
            let scale = 0.85 + 0.15 * (1.0 - (1.0 - tf).powi(3));
            (self.next.clone(), 8.0 * dir * (1.0 - eased), eased, scale)
        } else {
            (self.next.clone(), 0.0, 1.0, 1.0)
        }
    }

    fn animating(&self, now: f64) -> bool {
        self.start.is_some_and(|s| {
            now - s < MONTH_TOTAL_MS * if self.pending.is_some() { 2.0 } else { 1.0 }
        })
    }
}

#[derive(Default)]
pub struct Calendar {
    offset: i32,
    remainder: f64,
    slide: ValueTween,
    last_wheel: Option<f64>,
    month_dir: i32,
    pulse: Option<(f64, f64)>,
    last_now: Cell<f64>,
    pub reduced: bool,
    month: RefCell<MonthAnim>,
}

impl Calendar {
    #[cfg(test)]
    pub fn scroll(&mut self, delta: i32) -> bool {
        let step = self.consume_wheel(delta);
        step.new_idx != step.old_idx
    }

    fn consume_wheel(
        &mut self,
        delta: i32,
    ) -> vnotch_core::foundation::controls::CalendarScrollStep {
        use vnotch_core::foundation::controls::{
            CALENDAR_TOTAL_DAYS, calendar_compute_scroll_step,
        };
        let today = CALENDAR_TOTAL_DAYS / 2;
        let step = calendar_compute_scroll_step(self.remainder, delta, self.offset + today);
        self.remainder = step.remaining;
        self.offset = step.new_idx - today;
        step
    }

    pub fn scroll_at(&mut self, delta: i32, now: f64, reduced: bool) -> bool {
        self.reduced = reduced;
        if self
            .last_wheel
            .is_some_and(|last| now - last < CALENDAR_WHEEL_THROTTLE_MS)
        {
            self.remainder = (self.remainder + f64::from(delta)).clamp(-360.0, 360.0);
            return false;
        }
        self.apply_wheel_step(delta, now, reduced)
    }

    pub fn step(&mut self, now: f64) -> bool {
        if self.remainder.abs() < 120.0
            || self
                .last_wheel
                .is_some_and(|last| now - last < CALENDAR_WHEEL_THROTTLE_MS)
        {
            return false;
        }
        let reduced = self.reduced;
        self.apply_wheel_step(0, now, reduced)
    }

    fn apply_wheel_step(&mut self, delta: i32, now: f64, reduced: bool) -> bool {
        use vnotch_core::foundation::controls::CALENDAR_CELL_WIDTH;
        let step = self.consume_wheel(delta);
        if step.step_count == 0 {
            return false;
        }
        self.last_wheel = Some(now);
        let delta_cells = step.new_idx - step.old_idx;
        if delta_cells == 0 {
            return false;
        }
        self.month_dir = delta_cells.signum();
        let moved = f64::from(delta_cells.abs());
        let duration = if reduced {
            0.0
        } else {
            (180.0 + moved * 60.0).clamp(180.0, 360.0)
        };
        let start = self.slide.value(now) + f64::from(delta_cells) * CALENDAR_CELL_WIDTH;
        self.slide = ValueTween::snap(start, Curve::ExpOut6);
        self.slide.set(0.0, now, duration);
        self.pulse = (!reduced).then_some((now, duration));
        self.last_now.set(now);
        true
    }

    pub fn reset(&mut self, now: f64, reduced: bool) -> bool {
        use vnotch_core::foundation::controls::CALENDAR_CELL_WIDTH;
        self.reduced = reduced;
        if self.offset == 0 && !self.slide.animating(now) {
            return false;
        }
        let delta_cells = -self.offset;
        self.offset = 0;
        self.remainder = 0.0;
        self.month_dir = delta_cells.signum();
        let duration = if reduced { 0.0 } else { 300.0 };
        let start = self.slide.value(now) + f64::from(delta_cells) * CALENDAR_CELL_WIDTH;
        self.slide = ValueTween::snap(start, Curve::ExpOut6);
        self.slide.set(0.0, now, duration);
        self.pulse = None;
        self.last_now.set(now);
        true
    }

    pub fn slide_offset(&self, now: f64) -> f64 {
        self.last_now.set(now);
        if self.reduced {
            0.0
        } else {
            self.slide.value(now)
        }
    }

    pub fn sync_month(&self, month: &str, now: f64, reduced: bool) {
        self.month
            .borrow_mut()
            .sync(month, self.month_dir, (now, reduced));
    }

    pub fn month_pose(&self, now: f64) -> (String, f64, f64, f32) {
        self.month.borrow().sample(now)
    }

    pub fn highlight_scale(&self, now: f64) -> (f64, f64) {
        match self.pulse {
            Some((start, dur)) if !self.reduced && dur > 0.0 && now < start + dur => {
                highlight_pulse((now - start) / dur)
            }
            _ => (1.0, 1.0),
        }
    }

    pub fn animating(&self, now: f64) -> bool {
        self.remainder.abs() >= 120.0
            || (!self.reduced
                && (self.slide.animating(now)
                    || self.pulse.is_some_and(|(s, d)| d > 0.0 && now - s < d)
                    || self.month.borrow().animating(now)))
    }
}

fn offset_day(time: &SYSTEMTIME, offset: i32) -> Result<SYSTEMTIME> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime};
    let mut file = FILETIME::default();
    let mut next = SYSTEMTIME::default();
    // SAFETY: Convert local calendar fields as a timezone-neutral date. Both Win32 calls
    // write only to their respective stack-owned output structures.
    unsafe {
        if SystemTimeToFileTime(time, &raw mut file) == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let ticks = (u64::from(file.dwHighDateTime) << 32) | u64::from(file.dwLowDateTime);
        let day = ticks
            .checked_add_signed(i64::from(offset) * 864_000_000_000)
            .ok_or("calendar date overflow")?;
        file.dwHighDateTime = u32::try_from(day >> 32)?;
        file.dwLowDateTime = u32::try_from(day & 0xffff_ffff)?;
        if FileTimeToSystemTime(&raw const file, &raw mut next) == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    Ok(next)
}

pub fn calendar_culture(language: &str) -> Vec<u16> {
    use windows_sys::Win32::Globalization::IsValidLocaleName;
    let locale: Vec<u16> = language.encode_utf16().chain([0]).collect();
    // SAFETY: The UTF-16 buffer is terminated and remains alive for this call.
    let supported = unsafe { IsValidLocaleName(locale.as_ptr()) } != 0;
    if supported && !language.is_empty() && !language.contains('\0') {
        locale
    } else {
        "en-US".encode_utf16().chain([0]).collect()
    }
}

pub(crate) fn date_label(time: &SYSTEMTIME, locale: &[u16], pattern: &str) -> Result<String> {
    use windows_sys::Win32::Globalization::GetDateFormatEx;
    let format: Vec<u16> = pattern.encode_utf16().chain([0]).collect();
    let mut buf = [0u16; 96];
    // SAFETY: Both inputs are terminated UTF-16 and the destination is sized in code units.
    let n = unsafe {
        GetDateFormatEx(
            locale.as_ptr(),
            0,
            time,
            format.as_ptr(),
            buf.as_mut_ptr(),
            i32::try_from(buf.len())?,
            std::ptr::null(),
        )
    };
    if n == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(String::from_utf16_lossy(&buf[..usize::try_from(n - 1)?]))
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "DirectWrite accepts f32 em sizes, here at most 50 DIPs"
)]
fn fit_clock_lines(
    canvas: &mut Canvas<'_>,
    lines: &[&str],
    (size, line_height, bound): (f32, f64, f64),
) -> Result<(f64, f32)> {
    let font_scale = canvas.font.scale();
    let max_adv = |canvas: &mut Canvas<'_>, em: f32| -> Result<f64> {
        let mut width = 0.0_f64;
        for line in lines {
            width = width.max(canvas.font.label(line, em)?.advance / font_scale);
        }
        Ok(width)
    };
    let width = max_adv(canvas, size)?;
    let height = f64::from(u32::try_from(lines.len()).unwrap_or(1)) * line_height;
    let mut fit = (bound / width.max(height)).min(1.0);
    let mut base_em = (f64::from(size) * fit) as f32;
    for _ in 0..3 {
        let actual = max_adv(canvas, base_em)?;
        if actual <= bound || actual <= 1e-6 {
            break;
        }
        fit *= ((bound - 0.5).max(1.0) / actual).min(0.99);
        base_em = (f64::from(size) * fit) as f32;
    }
    Ok((fit, base_em))
}

fn format_month_label(time: &SYSTEMTIME, locale: &LocaleService) -> Result<String> {
    let culture = calendar_culture(&locale.current_culture());
    let mut month = date_label(time, &culture, "MMM")?;
    // Windows NLS joins the Vietnamese abbreviation to the digits.
    // CalendarPresenter uses the spaced form from .NET's ICU formatter.
    if locale.current_language() == "vi"
        && let Some(pos) = month.find(|ch: char| ch.is_ascii_digit())
        && pos > 0
        && !month[..pos].ends_with(' ')
    {
        month.insert(pos, ' ');
    }
    Ok(month)
}

impl Content<'_> {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "DirectWrite uses f32 em sizes; calendar month is at most 15 DIPs"
    )]
    fn calendar_month(&self, canvas: &mut Canvas<'_>, month: &str, now: f64) -> Result<()> {
        let cal = &self.view.calendar;
        cal.sync_month(month, now, cal.reduced);
        let (shown, month_y, month_alpha, month_scale) = cal.month_pose(now);
        if month_alpha > 0.001 {
            let adv = canvas.font.label(&shown, 15.0)?.advance / canvas.font.scale();
            let fit = (42.0 / adv.max(1.0)).min(1.0);
            let cx = (adv * fit * 0.5).max(16.5);
            let em = (15.0 * fit * f64::from(month_scale)) as f32;
            let saved = canvas.target.opacity;
            canvas.target.opacity = saved * month_alpha;
            canvas.label(&shown, (cx, month_y), (em, WHITE))?;
            canvas.target.opacity = saved;
        }
        Ok(())
    }

    fn calendar_days(
        &self,
        canvas: &mut Canvas<'_>,
        language: &[u16],
        (left, right): (f64, f64),
    ) -> Result<()> {
        use vnotch_core::foundation::controls::{
            CALENDAR_CELL_WIDTH, CALENDAR_HIGHLIGHT_DIAMETER, CALENDAR_TOTAL_DAYS,
        };
        let offset = self.view.calendar.offset;
        let slide = self.frame.calendar_slide;
        let radius = CALENDAR_HIGHLIGHT_DIAMETER * 0.5;
        let today = CALENDAR_TOTAL_DAYS / 2;
        for index in -today..=today {
            let x = 86.0 + f64::from(index - offset) * CALENDAR_CELL_WIDTH + slide;
            if x + CALENDAR_CELL_WIDTH * 0.5 <= left || x - CALENDAR_CELL_WIDTH * 0.5 >= right {
                continue;
            }
            let date = offset_day(self.time, index)?;
            let name = date_label(&date, language, "ddd")?;
            canvas.label(&name, (x, -11.0), (9.0, [179; 3]))?;
            let inside = (1.0 - (x - 86.0).abs() / radius).clamp(0.0, 1.0);
            let ink = blend_rgb(WHITE, [0, 0, 0], inside);
            canvas.label(&date.wDay.to_string(), (x, 7.0), (11.0, ink))?;
        }
        Ok(())
    }

    fn calendar(&self, canvas: &mut Canvas<'_>) -> Result<()> {
        use vnotch_core::foundation::controls::{CALENDAR_CELL_WIDTH, CALENDAR_HIGHLIGHT_DIAMETER};
        let cal = &self.view.calendar;
        let now = cal.last_now.get();
        let language = calendar_culture(&self.locale.current_culture());
        let center = offset_day(self.time, cal.offset)?;
        let month = format_month_label(&center, self.locale)?;
        self.calendar_month(canvas, &month, now)?;
        // CalendarStripClip keeps the moving day cells out of the month column.
        let left = 86.0 - 1.5 * CALENDAR_CELL_WIDTH;
        let right = left + 95.0;
        let target = &mut canvas.target;
        let edge =
            |x: f64| crate::canvas::pixel_bound(((target.origin.0 + x) * target.scale).round());
        target.clip.left = target.clip.left.max(edge(left));
        target.clip.right = target.clip.right.min(edge(right));
        let (hx, hy) = cal.highlight_scale(now);
        let (hw, hh) = (
            CALENDAR_HIGHLIGHT_DIAMETER * hx,
            CALENDAR_HIGHLIGHT_DIAMETER * hy,
        );
        canvas.fill(
            [86.0 - hw * 0.5, 7.0 - hh * 0.5, hw, hh],
            hw.min(hh) * 0.5,
            WHITE,
        );
        self.calendar_days(canvas, &language, (left, right))
    }
}
