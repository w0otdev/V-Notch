//! DIP layout of TranslationWindow.xaml. User strings bypass the shared glyph cache.
use super::backend::{Answer, Input};
use crate::{
    Result,
    canvas::{Canvas, Color, Rect, Target, WHITE, layout_count, pixel_bound, tint},
    clock::Clip,
    motion::spline,
    text::{Font, Label, Weight},
};
use image::{Rgba, RgbaImage};
use std::{collections::HashMap, fmt::Write as _, ops::Range};
use vnotch_core::{
    foundation::{
        math::{
            MenuNavStepInput, MenuSurfaceMotionState, NavPillSpringState, NavPillVisual,
            step_menu_surface, step_nav_pill,
        },
        orb::{OrbDot, OrbFrameKind, orb_write_frame},
    },
    i18n::LocaleService,
    translation as tr,
};
use windows_sys::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SNATIVELANGUAGENAME};
use zeroize::Zeroize;

const MUTED: Color = [168, 177, 186];
const INK: Color = [234, 236, 239];
const BUTTON: Color = [242; 3];
const CONTROL: Color = [200; 3];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn intersect_clip_bounds_disjoint_and_overlapping_regions() {
        let outer = Clip {
            left: 10,
            top: 20,
            right: 100,
            bottom: 80,
        };
        let inner = Clip {
            left: 30,
            top: 10,
            right: 120,
            bottom: 60,
        };
        let overlap = intersect_clip(outer, inner);
        assert_eq!(
            (overlap.left, overlap.top, overlap.right, overlap.bottom),
            (30, 20, 100, 60)
        );
        let disjoint = intersect_clip(
            outer,
            Clip {
                left: 120,
                top: 90,
                right: 160,
                bottom: 110,
            },
        );
        assert!(disjoint.left > disjoint.right && disjoint.top > disjoint.bottom);
    }

    #[test]
    fn relocalize_status_updates_cached_key_across_languages() {
        let locale = LocaleService::new(&[]);
        locale.set_language("en");
        let mut panel = Panel::default();
        panel.status(&locale, "translation.noSelection");
        let en = panel.status.clone();
        locale.set_language("vi");
        panel.relocalize_status(&locale);
        assert_ne!(panel.status, en);
        assert_eq!(panel.status, locale.get("translation.noSelection"));
        panel.status_key = None;
        panel.status = "custom".into();
        locale.set_language("ar");
        panel.relocalize_status(&locale);
        assert_eq!(panel.status, "custom");
    }

    #[test]
    fn appending_keeps_pending_fades_and_rewrites_stop_them() {
        let mut panel = Panel::default();
        panel.reveal("Xin".into(), 0., false);
        panel.reveal("Xin chào".into(), 0.04, false);
        assert_eq!(panel.reveals.len(), 2);
        assert_eq!(panel.reveals[0].age, 0.04);
        assert_eq!(panel.reveals[1].age, 0.);
        panel.reveal("Xin chào".into(), 0.07, true);
        assert_eq!(panel.reveals.len(), 2);
        panel.reveal("Chào!".into(), 0.09, true);
        assert!(panel.reveals.is_empty());
        assert_eq!(panel.reveal_time, 1.);
    }
    #[test]
    fn reversing_a_scroll_fade_starts_from_the_visible_opacity() {
        let now = std::time::Instant::now();
        let mut fade = ScrollFade::default();
        let half = now + std::time::Duration::from_millis(90);
        assert_eq!(fade.advance(true, Some(now)), 0.);
        assert!((fade.advance(false, Some(half)) - 0.5).abs() < 1e-6);
        assert_eq!(
            fade.advance(false, Some(half + std::time::Duration::from_millis(181))),
            0.
        );
        assert!(fade.start.is_none());
        assert_eq!(fade.advance(true, None), 1.);
    }
    #[test]
    fn multiline_stream_and_final_answer_keep_unicode_and_link_suffixes() -> Result<()> {
        let lines = "Xin chào 🌱\nمرحبا  \n中文";
        let labels = "[**nhãn**](http://example.org) [😭](https://static.fbcdn.net/images/emoji.php/v9/1.png)";
        for preview in [true, false] {
            assert_eq!(markdown_text(lines, preview)?, "Xin chào 🌱\nمرحبا\n中文");
            assert_eq!(
                markdown_text(labels, preview)?,
                "nhãn (http://example.org) 😭"
            );
        }
        Ok(())
    }
    #[test]
    fn markdown_shows_link_targets_and_full_copy_preserves_source() {
        let raw = "**Xin chào** [nhãn](https://example.org)\n\n- Một\n- Hai";
        let panel = Panel {
            output: markdown_text(raw, false).unwrap(),
            answer: Some(Answer::new(raw.into(), "en", "vi")),
            selection: Some((0, "Xin chào".len())),
            ..Panel::default()
        };
        assert!(panel.output.contains("nhãn (https://example.org)"));
        assert!(panel.output.contains("• Một"));
        assert_eq!(panel.copy(false), Some(raw));
        assert_eq!(panel.copy(true), Some("Xin chào"));
    }
    #[test]
    fn mixed_scripts_wrap_scroll_and_copy_only_utf8_boundaries() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let data = vnotch_core::settings::NotchSettings::default();
        let line = "Tiếng Việt e\u{301} 🌍 中文 日本語 한글 العربية עברית\n";
        let output = line.repeat(24);
        let mut panel = Panel {
            answer: Some(Answer::new(output.clone(), "auto", "vi")),
            input: Input::text(&output),
            output,
            original: true,
            expand_time: 1.,
            reveal_time: 1.,
            ..Panel::default()
        };
        for dpi in [96, 120, 144] {
            let mut view = View::new(dpi)?;
            panel.scroll = 0.;
            view.draw(&panel, (&data, &locale), (536., 900.))?;
            assert!(view.layout.overflow > 0. && view.layout.original_overflow > 0.);
            for hit in [Hit::OutputScroll, Hit::OriginalScroll] {
                let (track, thumb, limit) = view.layout.scrollbar(hit).unwrap();
                assert!(thumb[3] < track[3] && limit > 0.0);
                assert_eq!(view.layout.hit(thumb[0] + 1.0, thumb[1] + 1.0), Some(hit));
                assert!(!view.layout.focusable().contains(&hit));
            }
            for (_, _, line) in &view.layout.lines {
                assert!(
                    line.iter()
                        .all(|(pos, _)| panel.output.is_char_boundary(*pos))
                );
            }
            panel.selection = Some(("Tiếng Việt".len(), 0));
            assert_eq!(panel.copy(true), Some("Tiếng Việt"));
            panel.scroll = view.layout.overflow;
            view.draw(&panel, (&data, &locale), (536., 900.))?;
            assert!(view.layout.caret(50., 310.).is_some_and(|pos| pos > 0));
            assert_eq!(view.presented(Pose::enter(1.)), view.image);
        }
        Ok(())
    }
    fn assert_zero_outside(image: &RgbaImage, bg: Rgba<u8>, bounds: Rect, radius: f64) {
        for (x, y, &px) in image.enumerate_pixels() {
            if rounded_rect_sdf(f64::from(x) + 0.5, f64::from(y) + 0.5, bounds, radius) >= 0.5 {
                assert_eq!(px, bg, "protruding pixel at ({x},{y})");
            }
        }
    }

    fn render_test_pill(dpi: u32, rect: Rect, bg: Rgba<u8>) -> Result<(RgbaImage, f64)> {
        let mut view = View::new(dpi)?;
        let scale = view.scale;
        let mut image = RgbaImage::from_pixel(320, 120, bg);
        let panel = Panel::default();
        let mut paint = Paint {
            target: Target {
                clip: pixel_clip([0.0, 0.0, 320.0, 120.0], 1.0),
                image: &mut image,
                origin: (0.0, 0.0),
                scale,
                opacity: 1.0,
            },
            medium: &mut view.medium,
            bold: &mut view.bold,
            text_cache: &mut view.text_cache,
            layout: &mut view.layout,
            panel: &panel,
        };
        paint.button_glass(Hit::Copy, rect, true);
        let rim = RimStyle {
            color: WHITE,
            alphas: (0.22, 0.086, 0.05),
            width: 1.0,
        };
        paint.stroke_rounded_border(rect, rect[3] * 0.5, rim);
        Ok((image, scale))
    }

    #[test]
    fn pill_buttons_and_rims_leave_zero_pixels_outside_rounded_corners() -> Result<()> {
        let bg = Rgba([8, 8, 8, 250]);
        let rect = [20.0, 16.0, 110.0, 34.0];
        for dpi in [96, 120, 144, 192] {
            let (image, scale) = render_test_pill(dpi, rect, bg)?;
            let bounds = [
                rect[0] * scale,
                rect[1] * scale,
                (rect[0] + rect[2]) * scale,
                (rect[1] + rect[3]) * scale,
            ];
            let cx = pixel_bound((rect[0] + rect[2] * 0.5) * scale);
            let cy = pixel_bound((rect[1] + rect[3] * 0.5) * scale);
            assert_ne!(*image.get_pixel(cx, cy), bg);
            assert_zero_outside(&image, bg, bounds, rect[3] * 0.5 * scale);
        }
        Ok(())
    }

    #[test]
    fn swap_rotation_and_interaction_channels_progress_and_settle() {
        let mut inter = Interaction::default();
        assert!(!inter.running() && inter.swap_angle().abs() < 1e-9);
        inter.sync([Some(Hit::Copy), None, None, None], 0.0, false);
        assert!(inter.running());
        inter.advance(0.05);
        let mid_hover = inter.hover(Hit::Copy);
        assert!(mid_hover > 0.0 && mid_hover < 1.0);
        inter.sync([Some(Hit::Copy), None, Some(Hit::Copy), None], 0.0, false);
        assert!((inter.hover(Hit::Copy) - mid_hover).abs() < 1e-6);
        inter.trigger_swap(false);
        assert!(inter.swapping() && (inter.swap_angle() + std::f64::consts::PI).abs() < 1e-6);
        inter.advance(0.11);
        let mid_angle = inter.swap_angle();
        assert!(mid_angle > -std::f64::consts::PI && mid_angle < 0.0);
        inter.advance(0.25);
        assert!(inter.swap_angle().abs() < 1e-9);
        assert!(!inter.swapping() && !inter.running());
    }

    #[test]
    fn interactive_states_keep_premultiplied_alpha_and_resting_parity() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let data = vnotch_core::settings::NotchSettings::default();
        let mut panel = Panel {
            input: Input::text("Hello"),
            output: "Xin chào".into(),
            answer: Some(Answer::new("Xin chào".into(), "en", "vi")),
            focus: Some(Hit::Output),
            hover: Some(Hit::Swap),
            pressed: Some(Hit::Copy),
            selection: Some((0, 0)),
            expand_time: 1.0,
            reveal_time: 1.0,
            ..Panel::default()
        };
        panel.interaction.caret_visible = true;
        let controls = [panel.hover, panel.focus, panel.pressed, Some(Hit::Source)];
        panel.interaction.sync(controls, 0.0, false);
        panel.interaction.trigger_swap(false);
        panel.interaction.advance(0.08);
        let mut view = View::new(120)?;
        view.draw(&panel, (&data, &locale), (536.0, 900.0))?;
        assert_eq!(view.layout.hit(268.0, 112.0), Some(Hit::Swap));
        let premultiplied = view
            .image
            .pixels()
            .all(|p| p.0[..3].iter().all(|&c| c <= p[3]));
        assert!(premultiplied);
        let rest = Panel::default();
        assert!(!rest.interaction.running() && !rest.interaction.caret_visible);
        Ok(())
    }

    #[test]
    fn integrity_error_status_clears_stale_result_and_disables_copy() {
        let locale = LocaleService::new(&[]);
        locale.set_language("en");
        let mut panel = Panel {
            answer: Some(Answer::new("ok".into(), "en", "vi")),
            output: "ok".into(),
            editable: true,
            ..Panel::default()
        };
        panel.status(&locale, "translation.literalsChanged");
        assert!(panel.answer.is_none() && panel.output.is_empty());
        assert!(!panel.can_replace() && panel.copy(false).is_none());
    }

    #[test]
    fn dropdown_overflows_short_card_and_renders_draggable_scrollbar() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let data = vnotch_core::settings::NotchSettings::default();
        let mut panel = Panel {
            input: Input::text("Hi"),
            output: "Chào".into(),
            answer: Some(Answer::new("Chào".into(), "en", "vi")),
            expand_time: 1.0,
            reveal_time: 1.0,
            ..Panel::default()
        };
        let mut view = View::new(96)?;
        view.draw(&panel, (&data, &locale), (536.0, 900.0))?;
        let base_h = view.image.height();
        panel.menu = Some((Hit::Source, 0));
        panel.last_menu = panel.menu;
        view.draw(&panel, (&data, &locale), (536.0, 900.0))?;
        assert!(view.image.height() > base_h);
        assert!(view.layout.menu_scroll.is_some());
        let rows = view
            .layout
            .hits
            .iter()
            .filter(|(hit, _)| matches!(hit, Hit::Choice(_)))
            .count();
        assert!(rows >= 6);
        Ok(())
    }

    #[test]
    fn menu_scrollbar_hit_does_not_overlap_choices_and_short_track_keeps_travel() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let data = vnotch_core::settings::NotchSettings::default();
        let mut panel = Panel {
            input: Input::text("Hi"),
            output: "Ok".into(),
            menu: Some((Hit::Target, 0)),
            ..Panel::default()
        };
        panel.last_menu = panel.menu;
        panel.interaction.menu.settle();
        let mut view = View::new(96)?;
        view.draw(&panel, (&data, &locale), (536., 220.))?;
        let (track, thumb, limit) = view.layout.scrollbar(Hit::MenuScroll).unwrap();
        assert!(limit > 0.0 && thumb[3] < track[3]);
        let bar_hit = view
            .layout
            .hits
            .iter()
            .find(|(h, _)| *h == Hit::MenuScroll)
            .unwrap()
            .1;
        for (_, choice_rect) in view
            .layout
            .hits
            .iter()
            .filter(|(h, _)| matches!(h, Hit::Choice(_)))
        {
            assert!(choice_rect[0] + choice_rect[2] <= bar_hit[0]);
        }
        assert_eq!(
            view.layout.hit(bar_hit[0] + 1.0, bar_hit[1] + 2.0),
            Some(Hit::MenuScroll)
        );
        Ok(())
    }

    #[test]
    fn copy_button_springs_without_moving_neighboring_actions() {
        let mut motion = Interaction::default();
        motion.sync([Some(Hit::Copy), None, None, None], 0.0, false);
        motion.advance(0.06);
        assert!(motion.button(Hit::Copy, 0.96).scale > 1.02);
        motion.sync([Some(Hit::Copy), None, Some(Hit::Copy), None], 0.0, false);
        motion.advance(0.08);
        assert!(motion.button(Hit::Copy, 0.96).scale < 1.0);
        assert_eq!(motion.button(Hit::Manage, 0.96).scale, 1.0);
        motion.sync([None; 4], 0.0, true);
        assert_eq!(motion.button(Hit::Copy, 0.96).scale, 1.0);
        assert!(!motion.running());
    }

    #[test]
    fn button_and_combobox_hover_press_durations_match_wpf_timings() {
        let same = |(a, b): (f64, f64), (c, d): (f64, f64)| {
            (a - c).abs() <= f64::EPSILON && (b - d).abs() <= f64::EPSILON
        };
        assert!(same(hover_durations(Hit::Copy), (0.10, 0.10)));
        assert!(same(hover_durations(Hit::Close), (0.10, 0.10)));
        assert!(same(hover_durations(Hit::Open), (0.10, 0.10)));
        assert!(same(press_durations(Hit::Copy), (0.10, 0.10)));
        assert!(same(press_durations(Hit::Close), (0.10, 0.10)));
        assert!(same(press_durations(Hit::Source), (0.09, 0.16)));
        assert!(same(press_durations(Hit::Target), (0.09, 0.16)));
        let mut inter = Interaction::default();
        inter.sync([None, None, Some(Hit::Source), None], 0.0, false);
        inter.advance(0.09);
        assert!((inter.press(Hit::Source) - 1.0).abs() <= 1e-4);
        inter.sync([None, None, None, None], 0.0, false);
        inter.advance(0.10);
        assert!(inter.press(Hit::Source) > 0.0);
        inter.advance(0.06);
        assert!(inter.press(Hit::Source) <= 1e-4);
    }

    #[test]
    fn glass_language_switch_preserves_visible_progress() {
        let mut inter = Interaction::default();
        inter.set_menu_glass(true);
        inter.open_menu(Hit::Source, 0, false);
        inter.advance(0.05);
        let visible = inter.menu_surface(Hit::Source, true).opacity;
        assert!(visible > 0.);
        inter.open_menu(Hit::Target, 1, false);
        assert_eq!(inter.menu_surface(Hit::Target, true).opacity, visible);
    }

    #[test]
    fn liquid_dropdown_recedes_from_interrupted_opacity() {
        let mut inter = Interaction::default();
        inter.set_menu_glass(true);
        inter.open_menu(Hit::Target, 1, false);
        inter.advance(0.05);
        let from = inter.menu_surface(Hit::Target, true).opacity;
        assert!(from > 0. && from < 1.);
        inter.menu.sync_side(None, false);
        assert_eq!(inter.menu_surface(Hit::Target, false).opacity, from);
        inter.advance(0.05);
        assert!(inter.menu_surface(Hit::Target, false).opacity < from);
        inter.menu.step_surface(0., true);
        assert!(!inter.menu.running());
    }

    #[test]
    fn dropdown_spring_and_gliding_highlight_pill_animate_and_snap() {
        let mut inter = Interaction::default();
        inter.open_menu(Hit::Source, 1, false);
        let start = inter.menu_surface(Hit::Source, true);
        assert!((start.scale_x - 0.99).abs() <= 1e-6);
        assert!((start.scale_y - 0.9935).abs() <= 1e-6);
        assert!(start.opacity.abs() <= 1e-6);
        inter.advance(0.05);
        let mid = inter.menu_surface(Hit::Source, true);
        assert!(mid.opacity > 0.0 && mid.scale_x > 0.99);
        inter.track_menu_row(4, false);
        inter.advance(0.03);
        let (y, _, sy) = inter.menu_pill(4);
        assert!(y > 30.0 && y < 120.0 && (sy - 1.0).abs() > 1e-4);
        inter.open_menu(Hit::Target, 2, true);
        let instant = inter.menu_surface(Hit::Target, true);
        assert!((instant.opacity - 1.0).abs() <= 1e-6 && (instant.scale_x - 1.0).abs() <= 1e-6);
    }

    #[test]
    fn selection_chip_morph_keeps_pointer_aligned_with_visible_controls() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let data = vnotch_core::settings::NotchSettings::default();
        let panel = Panel {
            mode: Mode::Compact,
            ..Panel::default()
        };
        let mut view = View::new(96)?;
        view.draw(&panel, (&data, &locale), (536., 900.))?;
        assert_eq!(view.image.width(), 182);
        assert_eq!(view.image.height(), 116);
        assert_eq!(view.layout.hit(60., 58.), Some(Hit::Open));
        assert_eq!(view.layout.hit(124., 58.), Some(Hit::Close));
        let start = Pose::expand((0.4, -12., 0.5), 0.0);
        let mid = Pose::expand((0.4, -12., 0.5), 0.18);
        let end = Pose::expand((0.4, -12., 0.5), 0.36);
        assert!((start.scale - 0.4).abs() <= 1e-6 && !mid.is_resting() && end.is_resting());
        assert!((mid.opacity - 1.0).abs() <= 1e-6 && mid.scale > 0.4);
        let (sx, sy) = crate::motion::liquid_axes(start.scale);
        assert!(sx > sy);
        let point = (26. + 34. * sx + start.offset, 26. + 32. * sy);
        let (x, y) = start.local_point(point);
        assert_eq!(view.layout.hit(x, y), Some(Hit::Open));
        assert!((x - 60.).abs() < 1e-6 && (y - 58.).abs() < 1e-6);
        let scaled = view.presented(Pose::expand((0.5, 0.0, 1.0), 0.0));
        assert!(scaled.pixels().all(|p| p.0[..3].iter().all(|&c| c <= p[3])));
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Drag,
    Open,
    Close,
    Source,
    Swap,
    Target,
    Number,
    Original,
    Output,
    Manage,
    Replace,
    Copy,
    Summary,
    Cancel,
    Choice(usize),
    MenuScroll,
    OutputScroll,
    OriginalScroll,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Expanded,
    Compact,
}

impl Hit {
    pub fn is_scrollbar(self) -> bool {
        matches!(
            self,
            Self::MenuScroll | Self::OutputScroll | Self::OriginalScroll
        )
    }
}

#[derive(Default)]
pub struct Activity {
    pub busy: bool,
    pub summarizing: bool,
    pub manage: bool,
}

#[derive(Default)]
pub struct Panel {
    pub mode: Mode,
    pub input: Input,
    pub answer: Option<Answer>,
    pub original: bool,
    pub output: String,
    pub status: String,
    pub status_key: Option<String>,
    pub activity: Activity,
    pub editable: bool,
    pub number_only: bool,
    pub scroll: f64,
    pub original_scroll: f64,
    pub selection: Option<(usize, usize)>,
    pub menu: Option<(Hit, usize)>,
    pub last_menu: Option<(Hit, usize)>,
    pub menu_scroll: usize,
    pub hover: Option<Hit>,
    pub focus: Option<Hit>,
    pub pressed: Option<Hit>,
    pub interaction: Interaction,
    pub reveals: Vec<Reveal>,
    pub reveal_time: f64,
    pub streaming_size: Option<f32>,
    pub height_from: Option<(f64, f64)>,
    pub resize_time: f64,
    pub expand_time: f64,
    pub loading_time: f64,
    pub scroll_animation: Option<std::time::Instant>,
}

pub struct Reveal {
    offset: usize,
    age: f64,
    interval: f64,
}
impl Reveal {
    fn new(offset: usize, text: &str) -> Self {
        let chunks: usize = text[offset..]
            .split_whitespace()
            .map(|word| word.chars().count().div_ceil(6))
            .sum();
        Self {
            offset,
            age: 0.,
            interval: (0.2 / layout_count(chunks.max(1))).min(0.024),
        }
    }
}

#[derive(Default)]
struct ScrollFade {
    start: Option<std::time::Instant>,
    from: f64,
    to: f64,
}

impl ScrollFade {
    fn advance(&mut self, visible: bool, clock: Option<std::time::Instant>) -> f64 {
        let Some(now) = clock else {
            self.start = None;
            self.to = f64::from(visible);
            return self.to;
        };
        let mut value = self.to;
        if let Some(start) = self.start {
            let t = now.duration_since(start).as_secs_f64() / 0.18;
            if t >= 1. {
                self.start = None;
            } else {
                let eased = (1. - (std::f64::consts::PI * t).cos()) * 0.5;
                value = self.from + (self.to - self.from) * eased;
            }
        }
        let target = f64::from(visible);
        if (self.to - target).abs() > f64::EPSILON {
            self.from = value;
            self.start = ((value - target).abs() > 0.001).then_some(now);
        }
        self.to = target;
        value
    }
}

const SWAP_DURATION: f64 = 0.22;

#[derive(Clone, Copy, Debug)]
struct Slot {
    hit: Hit,
    from: f64,
    to: f64,
    value: f64,
    elapsed: f64,
    duration: f64,
}

fn retarget_slot(slot: &mut Slot, target: f64, duration: f64, reduced: bool) {
    if reduced || duration <= 0.0 {
        slot.from = target;
        slot.to = target;
        slot.value = target;
        slot.elapsed = duration;
        slot.duration = duration;
    } else {
        slot.from = slot.value;
        slot.to = target;
        slot.elapsed = 0.0;
        slot.duration = duration;
    }
}

fn step_slot(slot: &mut Slot, dt: f64) -> bool {
    if (slot.value - slot.to).abs() <= 1e-4 {
        slot.value = slot.to;
        return slot.to > 0.0;
    }
    slot.elapsed = (slot.elapsed + dt).min(slot.duration);
    let t = if slot.duration > 0.0 {
        (slot.elapsed / slot.duration).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let eased = spline(t, (0.23, 1.0), (0.32, 1.0));
    slot.value = slot.from + (slot.to - slot.from) * eased;
    if t >= 1.0 {
        slot.value = slot.to;
        slot.from = slot.to;
        return slot.to > 0.0;
    }
    true
}

#[derive(Default)]
struct Channel {
    target: Option<Hit>,
    slots: [Option<Slot>; 4],
}

impl Channel {
    fn set_target(&mut self, next: Option<Hit>, durations: fn(Hit) -> (f64, f64), reduced: bool) {
        if self.target == next {
            return;
        }
        self.target = next;
        let mut matched = false;
        for entry in &mut self.slots {
            let Some(slot) = entry else { continue };
            if Some(slot.hit) == next {
                matched = true;
                retarget_slot(slot, 1.0, durations(slot.hit).0, reduced);
            } else if slot.to > 0.0 {
                retarget_slot(slot, 0.0, durations(slot.hit).1, reduced);
                if reduced {
                    *entry = None;
                }
            }
        }
        if let Some(hit) = next
            && !matched
        {
            self.insert(hit, durations(hit).0, reduced);
        }
    }

    fn clear(&mut self) {
        self.target = None;
        self.slots = [None; 4];
    }

    fn insert(&mut self, hit: Hit, duration: f64, reduced: bool) {
        let fresh = Slot {
            hit,
            from: if reduced { 1.0 } else { 0.0 },
            to: 1.0,
            value: if reduced { 1.0 } else { 0.0 },
            elapsed: if reduced { duration } else { 0.0 },
            duration,
        };
        if let Some(empty) = self.slots.iter_mut().find(|slot| slot.is_none()) {
            *empty = Some(fresh);
        } else if let Some(slot) = self.slots.iter_mut().min_by(|a, b| {
            let av = a.map_or(0.0, |s| s.value);
            let bv = b.map_or(0.0, |s| s.value);
            av.total_cmp(&bv)
        }) {
            *slot = Some(fresh);
        }
    }

    fn settle(&mut self) {
        for entry in &mut self.slots {
            if let Some(slot) = entry {
                slot.value = slot.to;
                slot.from = slot.to;
                slot.elapsed = slot.duration;
                if slot.to <= 0.0 {
                    *entry = None;
                }
            }
        }
    }

    fn step(&mut self, dt: f64) {
        if dt <= 0.0 {
            return;
        }
        for entry in &mut self.slots {
            if let Some(slot) = entry
                && !step_slot(slot, dt)
            {
                *entry = None;
            }
        }
    }

    fn amount(&self, hit: Hit) -> f64 {
        self.slots
            .iter()
            .flatten()
            .find(|slot| slot.hit == hit)
            .map_or(0.0, |slot| slot.value)
    }

    fn running(&self) -> bool {
        self.slots
            .iter()
            .flatten()
            .any(|slot| (slot.value - slot.to).abs() > 1e-4)
    }
}

const MENU_CLOSE_DURATION: f64 = 0.18;
const MENU_ROW_HEIGHT: f64 = 30.0;
const MENU_PILL_STRETCH: f64 = 0.04;

fn hover_durations(hit: Hit) -> (f64, f64) {
    match hit {
        Hit::Source | Hit::Target | Hit::Output => (0.16, 0.20),
        Hit::Open
        | Hit::Close
        | Hit::Manage
        | Hit::Replace
        | Hit::Copy
        | Hit::Summary
        | Hit::Cancel => (0.10, 0.10),
        _ => (0.10, 0.14),
    }
}

fn press_durations(hit: Hit) -> (f64, f64) {
    match hit {
        Hit::Source | Hit::Target => (0.09, 0.16),
        Hit::Open
        | Hit::Close
        | Hit::Manage
        | Hit::Replace
        | Hit::Copy
        | Hit::Summary
        | Hit::Cancel => (0.10, 0.10),
        _ => (0.08, 0.15),
    }
}

fn focus_durations(_: Hit) -> (f64, f64) {
    (0.14, 0.18)
}

fn chevron_durations(_: Hit) -> (f64, f64) {
    (0.18, 0.18)
}

#[derive(Clone, Copy, Debug, Default)]
enum MenuPhase {
    #[default]
    Closed,
    Opening,
    Open,
    Closing(f64, f64),
}

fn resting_menu_surface() -> MenuSurfaceMotionState {
    MenuSurfaceMotionState {
        scale_x: 1.0,
        scale_y: 1.0,
        x: 0.0,
        y: 0.0,
        opacity: 1.0,
        scale_x_velocity: 0.0,
        scale_y_velocity: 0.0,
        x_velocity: 0.0,
        y_velocity: 0.0,
        opacity_velocity: 0.0,
    }
}

fn opening_menu_surface() -> MenuSurfaceMotionState {
    MenuSurfaceMotionState {
        scale_x: 0.99,
        scale_y: 0.9935,
        opacity: 0.0,
        ..resting_menu_surface()
    }
}

fn pill_at(y: f64) -> (NavPillSpringState, NavPillVisual) {
    (
        NavPillSpringState {
            top: y,
            bottom: y + MENU_ROW_HEIGHT,
            top_velocity: 0.0,
            bottom_velocity: 0.0,
            width_scale: 1.0,
            width_velocity: 0.0,
        },
        NavPillVisual {
            translate_y: y,
            scale_x: 1.0,
            scale_y: 1.0,
        },
    )
}

struct DropdownMotion {
    liquid: bool,
    side: Option<Hit>,
    phase: MenuPhase,
    surface: MenuSurfaceMotionState,
    pill: NavPillSpringState,
    visual: NavPillVisual,
    pill_target: f64,
    pill_moving: bool,
    pill_ready: bool,
}

impl Default for DropdownMotion {
    fn default() -> Self {
        let (pill, visual) = pill_at(0.0);
        Self {
            liquid: false,
            side: None,
            phase: MenuPhase::Closed,
            surface: resting_menu_surface(),
            pill,
            visual,
            pill_target: 0.0,
            pill_moving: false,
            pill_ready: false,
        }
    }
}

impl DropdownMotion {
    fn open(&mut self, side: Hit, row: usize, instant: bool) {
        self.start_surface(side, instant);
        let y = layout_count(row) * MENU_ROW_HEIGHT;
        (self.pill, self.visual) = pill_at(y);
        self.pill_target = y;
        self.pill_moving = false;
        self.pill_ready = true;
    }

    fn sync_side(&mut self, next: Option<Hit>, reduced: bool) {
        if next == self.side {
            if let Some(side) = next
                && matches!(self.phase, MenuPhase::Closed | MenuPhase::Closing(_, _))
            {
                self.start_surface(side, reduced);
            }
            return;
        }
        if let Some(side) = next {
            self.start_surface(side, reduced);
        } else if self.side.is_some()
            && !matches!(self.phase, MenuPhase::Closed | MenuPhase::Closing(_, _))
        {
            if reduced {
                self.clear();
            } else {
                let alpha = self.surface.opacity.clamp(0.0, 1.0);
                self.surface = resting_menu_surface();
                self.phase = MenuPhase::Closing(0.0, alpha);
            }
        }
    }

    fn start_surface(&mut self, side: Hit, reduced: bool) {
        let visible = self.side.map_or(0., |current| self.opacity_for(current));
        self.side = Some(side);
        if reduced {
            self.surface = resting_menu_surface();
            self.phase = MenuPhase::Open;
        } else {
            self.surface = opening_menu_surface();
            if self.liquid {
                self.surface.opacity = visible;
            }
            self.phase = MenuPhase::Opening;
        }
    }

    fn track_row(&mut self, row: usize, reduced: bool) {
        let y = layout_count(row) * MENU_ROW_HEIGHT;
        if !self.pill_ready || reduced {
            (self.pill, self.visual) = pill_at(y);
            self.pill_target = y;
            self.pill_moving = false;
            self.pill_ready = true;
        } else if (y - self.pill_target).abs() > f64::EPSILON {
            self.pill_target = y;
            self.pill_moving = true;
        }
    }

    fn step_surface(&mut self, dt: f64, reduced: bool) {
        if self.liquid {
            match self.phase {
                MenuPhase::Opening => {
                    if crate::menu_motion::step_liquid_open(&mut self.surface, dt, reduced) {
                        self.phase = MenuPhase::Open;
                    }
                }
                MenuPhase::Closing(elapsed, start) => {
                    let time = elapsed + dt;
                    if reduced || crate::menu_motion::menu_progress(time, true) <= 0. {
                        self.clear();
                    } else {
                        self.phase = MenuPhase::Closing(time, start);
                    }
                }
                MenuPhase::Open | MenuPhase::Closed => {}
            }
            return;
        }
        match self.phase {
            MenuPhase::Opening => {
                if reduced {
                    self.surface = resting_menu_surface();
                    self.phase = MenuPhase::Open;
                    return;
                }
                let mut rem = dt;
                while rem > 0.0 && matches!(self.phase, MenuPhase::Opening) {
                    let step = rem.min(0.05);
                    rem -= step;
                    if step_menu_surface(&mut self.surface, step, false) {
                        self.phase = MenuPhase::Open;
                    }
                }
            }
            MenuPhase::Closing(elapsed, start) => {
                let next = if reduced {
                    MENU_CLOSE_DURATION
                } else {
                    elapsed + dt
                };
                if next >= MENU_CLOSE_DURATION {
                    self.clear();
                } else {
                    self.phase = MenuPhase::Closing(next, start);
                }
            }
            MenuPhase::Open | MenuPhase::Closed => {}
        }
    }

    fn step_pill(&mut self, dt: f64, reduced: bool) {
        if !self.pill_moving {
            return;
        }
        if reduced {
            (self.pill, self.visual) = pill_at(self.pill_target);
            self.pill_moving = false;
            return;
        }
        let mut rem = dt;
        while rem > 0.0 && self.pill_moving {
            let step = rem.min(0.05);
            rem -= step;
            let (visual, settled) = step_nav_pill(
                &mut self.pill,
                MenuNavStepInput {
                    target_y: self.pill_target,
                    item_height: MENU_ROW_HEIGHT,
                    elapsed_seconds: step,
                    reduced_motion: false,
                },
            );
            self.visual = visual;
            self.pill_moving = !settled;
        }
    }

    fn step(&mut self, dt: f64, reduced: bool) {
        self.step_surface(dt, reduced);
        self.step_pill(dt, reduced);
    }

    fn settle(&mut self) {
        self.step(0.0, true);
    }

    fn clear(&mut self) {
        *self = Self::default();
    }

    fn opacity_for(&self, hit: Hit) -> f64 {
        if self.side != Some(hit) {
            return 0.0;
        }
        match self.phase {
            MenuPhase::Closed => 0.0,
            MenuPhase::Opening => self.surface.opacity.clamp(0.0, 1.0),
            MenuPhase::Open => 1.0,
            MenuPhase::Closing(elapsed, start) if self.liquid => {
                start * crate::menu_motion::menu_progress(elapsed, true)
            }
            MenuPhase::Closing(elapsed, start) => {
                start * (1.0 - (elapsed / MENU_CLOSE_DURATION).clamp(0.0, 1.0)).powi(2)
            }
        }
    }

    fn surface_for(&self, hit: Hit, interactive: bool) -> MenuSurfaceMotionState {
        if self.side != Some(hit) {
            return if interactive {
                resting_menu_surface()
            } else {
                MenuSurfaceMotionState {
                    opacity: 0.0,
                    ..resting_menu_surface()
                }
            };
        }
        match self.phase {
            MenuPhase::Opening => self.surface,
            MenuPhase::Open => resting_menu_surface(),
            MenuPhase::Closing(_, _) => MenuSurfaceMotionState {
                opacity: self.opacity_for(hit),
                ..resting_menu_surface()
            },
            MenuPhase::Closed => MenuSurfaceMotionState {
                opacity: 0.0,
                ..resting_menu_surface()
            },
        }
    }

    fn pill_pose(&self, fallback_row: usize) -> (f64, f64, f64) {
        if !self.pill_ready {
            return (layout_count(fallback_row) * MENU_ROW_HEIGHT, 1.0, 1.0);
        }
        let sx = 1.0 + (self.visual.scale_x - 1.0) * MENU_PILL_STRETCH;
        let sy = 1.0 + (self.visual.scale_y - 1.0) * MENU_PILL_STRETCH;
        let y = self.visual.translate_y + (self.visual.scale_y - sy) * MENU_ROW_HEIGHT * 0.5;
        (y, sx, sy)
    }

    fn running(&self) -> bool {
        matches!(self.phase, MenuPhase::Opening | MenuPhase::Closing(_, _)) || self.pill_moving
    }
}

#[derive(Default)]
pub struct Interaction {
    buttons: crate::motion::ButtonSprings<Hit>,
    pub pointer: Option<(f64, f64)>,
    hover: Channel,
    focus: Channel,
    press: Channel,
    chevron: Channel,
    menu: DropdownMotion,
    swap: Option<(f64, f64)>,
    pub caret_visible: bool,
}

impl Interaction {
    pub(crate) fn set_menu_glass(&mut self, liquid: bool) {
        self.menu.liquid = liquid;
    }

    pub fn open_menu(&mut self, side: Hit, row: usize, instant: bool) {
        self.menu.open(side, row, instant);
    }

    pub fn track_menu_row(&mut self, row: usize, reduced: bool) {
        self.menu.track_row(row, reduced);
    }

    pub fn clear_overlays(&mut self) {
        self.buttons = Default::default();
        self.pointer = None;
        self.hover.clear();
        self.focus.clear();
        self.press.clear();
        self.chevron.clear();
        self.menu.clear();
        self.caret_visible = false;
    }

    pub fn sync(&mut self, controls: [Option<Hit>; 4], dt: f64, reduced: bool) {
        if reduced {
            self.hover.settle();
            self.focus.settle();
            self.press.settle();
            self.chevron.settle();
            self.menu.settle();
            self.swap = None;
        } else {
            self.advance(dt);
        }
        let button = |hit: &Hit| {
            matches!(
                hit,
                Hit::Open
                    | Hit::Close
                    | Hit::Source
                    | Hit::Swap
                    | Hit::Target
                    | Hit::Number
                    | Hit::Manage
                    | Hit::Replace
                    | Hit::Copy
                    | Hit::Summary
                    | Hit::Cancel
            )
        };
        self.buttons.sync(
            controls[0].filter(button).as_ref(),
            controls[2].filter(button).as_ref(),
            reduced,
        );
        if let Some(point) = self.pointer {
            self.buttons.drag(point);
        }
        self.hover.set_target(controls[0], hover_durations, reduced);
        self.focus.set_target(controls[1], focus_durations, reduced);
        self.press.set_target(controls[2], press_durations, reduced);
        self.chevron
            .set_target(controls[3], chevron_durations, reduced);
        self.menu.sync_side(controls[3], reduced);
    }

    pub fn trigger_swap(&mut self, reduced: bool) {
        if reduced {
            self.swap = None;
        } else {
            let current = self.swap_angle();
            self.swap = Some((current - std::f64::consts::PI, 0.0));
        }
    }

    pub fn advance(&mut self, dt: f64) {
        self.buttons.advance(dt, false);
        self.hover.step(dt);
        self.focus.step(dt);
        self.press.step(dt);
        self.chevron.step(dt);
        self.menu.step(dt, false);
        if let Some((_, elapsed)) = &mut self.swap {
            *elapsed += dt;
            if *elapsed >= SWAP_DURATION {
                self.swap = None;
            }
        }
    }

    pub fn running(&self) -> bool {
        self.buttons.moving()
            || self.hover.running()
            || self.focus.running()
            || self.press.running()
            || self.chevron.running()
            || self.menu.running()
            || self.swap.is_some()
    }

    pub fn swapping(&self) -> bool {
        self.swap.is_some()
    }

    pub fn swap_angle(&self) -> f64 {
        let Some((start, elapsed)) = self.swap else {
            return 0.0;
        };
        let t = spline(
            (elapsed / SWAP_DURATION).clamp(0.0, 1.0),
            (0.23, 1.0),
            (0.32, 1.0),
        );
        start * (1.0 - t)
    }

    pub fn hover(&self, hit: Hit) -> f64 {
        self.hover.amount(hit)
    }

    pub fn focus(&self, hit: Hit) -> f64 {
        self.focus.amount(hit)
    }

    fn button(&self, hit: Hit, down: f64) -> crate::motion::ButtonTransform {
        self.buttons.transform(&hit, down)
    }

    pub fn press(&self, hit: Hit) -> f64 {
        self.press.amount(hit)
    }

    pub fn chevron(&self, hit: Hit) -> f64 {
        self.chevron.amount(hit)
    }

    pub fn menu(&self, hit: Hit) -> f64 {
        self.menu.opacity_for(hit)
    }

    pub fn menu_surface(&self, hit: Hit, interactive: bool) -> MenuSurfaceMotionState {
        self.menu.surface_for(hit, interactive)
    }

    pub fn menu_pill(&self, fallback_row: usize) -> (f64, f64, f64) {
        self.menu.pill_pose(fallback_row)
    }
}

impl Panel {
    pub fn is_compact(&self) -> bool {
        self.mode == Mode::Compact
    }

    pub fn reveal(&mut self, text: String, elapsed: f64, finished: bool) {
        if text == self.output {
            return;
        }
        let append = text.starts_with(&self.output);
        let rewrite = finished && !append && !self.output.is_empty();
        if append {
            for reveal in &mut self.reveals {
                reveal.age += elapsed;
            }
            self.reveals.retain(|r| r.age < 0.3);
        } else {
            self.reveals.clear();
        }
        if rewrite {
            self.reveal_time = 1.;
        } else {
            let offset = if append { self.output.len() } else { 0 };
            self.reveals.push(Reveal::new(offset, &text));
            self.reveal_time = 0.;
        }
        self.output = text;
        self.selection = None;
    }

    pub fn status(&mut self, locale: &LocaleService, key: &str) {
        self.activity.busy = matches!(key, "translation.working" | "translation.summaryWorking");
        self.activity.manage = matches!(
            key,
            "translation.modelMissing"
                | "translation.modelInvalid"
                | "translation.summaryModelRequired"
        );
        self.status = locale.get(key);
        self.status_key = Some(key.to_owned());
        let clears = matches!(
            key,
            "translation.literalsChanged"
                | "translation.currencyAmbiguous"
                | "translation.meaningChanged"
        );
        if self.activity.busy || self.answer.is_none() || clears {
            self.answer = None;
            self.output.clear();
            self.reveals.clear();
            self.streaming_size = None;
            self.selection = None;
        }
    }
    pub fn relocalize_status(&mut self, locale: &LocaleService) {
        if let Some(key) = &self.status_key {
            self.status = locale.get(key);
        }
    }

    pub fn can_replace(&self) -> bool {
        self.editable && !self.input.truncated && self.answer.as_ref().is_some_and(Answer::safe)
    }
    pub fn copy(&self, selected: bool) -> Option<&str> {
        let answer = self.answer.as_ref()?;
        if let Some(price) = &answer.conversion
            && self.number_only
        {
            return Some(&price.amount);
        }
        if selected
            && let Some((a, b)) = self.selection
            && a != b
            && answer.conversion.is_none()
        {
            return self.output.get(a.min(b)..a.max(b));
        }
        if answer.conversion.is_none() && tr::structured::has_markdown(&answer.text) {
            return Some(&answer.text);
        }
        Some(&self.output)
    }
}

// The WPF RichTextBox uses a uniform bold face. Links are display-only in a translation.
fn markdown_ops(
    text: &str,
    preview: bool,
) -> Result<Vec<vnotch_core::foundation::markdown::MarkdownIrOp>> {
    use vnotch_core::foundation::markdown::{MarkdownOptions, markdown_build_ir};
    let raw = markdown_build_ir(
        text,
        MarkdownOptions {
            stream_close_spans: preview,
            ..MarkdownOptions::default()
        },
    )?;
    Ok(postcard::from_bytes(&raw)?)
}

fn list_marker(out: &mut String, lists: &mut [Option<u64>]) -> Result<()> {
    out.push_str(&"  ".repeat(lists.len().saturating_sub(1)));
    if let Some(Some(number)) = lists.last_mut() {
        write!(out, "{number}. ")?;
        *number = number.saturating_add(1);
    } else {
        out.push_str("• ");
    }
    Ok(())
}

fn append_block_boundary(out: &mut String, op: &vnotch_core::foundation::markdown::MarkdownIrOp) {
    use vnotch_core::foundation::markdown::MarkdownIrOp as Op;
    match op {
        Op::EndTableCell => out.push_str("   "),
        Op::Rule => out.push_str("────\n"),
        Op::SoftBreak | Op::HardBreak => out.push('\n'),
        Op::EndParagraph
        | Op::EndItem
        | Op::EndHeading
        | Op::EndTableHead
        | Op::EndTableRow
        | Op::EndCodeBlock
            if !out.ends_with('\n') =>
        {
            out.push('\n');
        }
        _ => {}
    }
}

pub fn markdown_text(text: &str, preview: bool) -> Result<String> {
    use vnotch_core::foundation::markdown::MarkdownIrOp as Op;
    let ops = markdown_ops(text, preview)?;
    let mut out = String::new();
    let mut lists = Vec::new();
    let mut link = None;
    for op in ops {
        match op {
            Op::StartList { ordered, start } => lists.push(ordered.then_some(start)),
            Op::EndList => {
                lists.pop();
            }
            Op::StartItem => list_marker(&mut out, &mut lists)?,
            Op::TaskCheck(done) => out.push_str(if done { "☑ " } else { "☐ " }),
            Op::StartLink { url, .. } => link = Some((url, String::new())),
            Op::Text(value) => {
                if let Some((_, label)) = &mut link {
                    label.push_str(&value);
                }
                out.push_str(&value);
            }
            Op::CodeInline(value) => out.push_str(&value),
            Op::EndLink => {
                if let Some((url, label)) = link.take()
                    && !url.is_empty()
                    && !tr::is_social_icon(Some(&url), &label)
                {
                    write!(out, " ({url})")?;
                }
            }
            other => append_block_boundary(&mut out, &other),
        }
    }
    Ok(out.trim_end().to_owned())
}

#[derive(Clone, Copy, Debug)]
pub struct Pose {
    pub offset: f64,
    pub opacity: f64,
    pub scale: f64,
}
impl Pose {
    pub fn enter(t: f64) -> Self {
        let p = spline(t.clamp(0., 1.), (0.32, 0.72), (0., 1.));
        Self {
            offset: -24. * (1. - p),
            opacity: p,
            scale: 1.,
        }
    }
    pub fn expand(
        (start_scale, start_offset, start_opacity): (f64, f64, f64),
        elapsed_secs: f64,
    ) -> Self {
        let spring = spline(
            (elapsed_secs / 0.36).clamp(0., 1.),
            (0.22, 1.12),
            (0.36, 1.),
        );
        let fade = spline((elapsed_secs / 0.18).clamp(0., 1.), (0.23, 1.), (0.32, 1.));
        Self {
            offset: start_offset * (1. - spring),
            opacity: start_opacity + (1. - start_opacity) * fade,
            scale: start_scale + (1. - start_scale) * spring,
        }
    }
    pub fn exit(self, t: f64) -> Self {
        let remaining = (1. - t.clamp(0., 1.)).powi(2);
        Self {
            offset: self.offset - 10. * (1. - remaining),
            opacity: self.opacity * remaining,
            scale: self.scale,
        }
    }
    pub fn local_point(self, (x, y): (f64, f64)) -> (f64, f64) {
        let (sx, sy) = crate::motion::liquid_axes(self.scale);
        (26. + (x - 26. - self.offset) / sx, 26. + (y - 26.) / sy)
    }

    pub fn is_resting(self) -> bool {
        self.opacity >= 1. && self.offset.abs() <= 1e-6 && (self.scale - 1.).abs() <= 1e-6
    }
}

fn language(code: &str, locale: &LocaleService) -> String {
    if code == "auto" {
        return locale.get("translation.autoDetect");
    }
    let name: Vec<_> = code.encode_utf16().chain([0]).collect();
    let mut text = [0u16; 128];
    // SAFETY: NUL-terminated locale tag and a writable buffer of the advertised length.
    let len = unsafe {
        GetLocaleInfoEx(
            name.as_ptr(),
            LOCALE_SNATIVELANGUAGENAME,
            text.as_mut_ptr(),
            128,
        )
    };
    let title = if len > 1 {
        String::from_utf16_lossy(&text[..len.unsigned_abs() as usize - 1])
    } else {
        tr::english_name(code).into()
    };
    format!("{title} ({code})")
}

pub fn choices(hit: Hit, currency: bool, locale: &LocaleService) -> Vec<(String, String)> {
    let source = hit == Hit::Source;
    if currency {
        let key = if source {
            "translation.currencyChooseSource"
        } else {
            "translation.currencyChoose"
        };
        return std::iter::once((String::new(), locale.get(key)))
            .chain(tr::SUPPORTED_CURRENCY_CODES.map(|code| (code.into(), code.into())))
            .collect();
    }
    let mut list: Vec<_> = tr::SUPPORTED_LANGUAGE_CODES
        .iter()
        .map(|&code| (code.to_owned(), language(code, locale)))
        .collect();
    list.sort_by_cached_key(|item| item.1.to_lowercase());
    if source {
        list.insert(0, ("auto".into(), locale.get("translation.autoDetect")));
    }
    list
}

type LineCarets = (f64, f64, Vec<(usize, f64)>);

#[derive(Default)]
pub struct Layout {
    hits: Vec<(Hit, Rect)>,
    lines: Vec<LineCarets>,
    // Keep only offsets for off-screen rows. Shape them on demand for keyboard navigation.
    rows: Vec<std::ops::Range<usize>>,
    output_scroll: Option<(Rect, Rect)>,
    original_scroll: Option<(Rect, Rect)>,
    pub overflow: f64,
    pub original_overflow: f64,
    pub heights: (f64, f64),
    pub target_height: f64,
    pub menu_scroll: Option<(Rect, Rect, usize)>,
    pub fading: bool,
}
impl Layout {
    pub fn scrollbar(&self, hit: Hit) -> Option<(Rect, Rect, f64)> {
        let ((track, thumb), limit) = match hit {
            Hit::MenuScroll => {
                let (track, thumb, limit) = self.menu_scroll?;
                ((track, thumb), layout_count(limit))
            }
            Hit::OutputScroll => (self.output_scroll?, self.overflow),
            Hit::OriginalScroll => (self.original_scroll?, self.original_overflow),
            _ => return None,
        };
        Some((track, thumb, limit))
    }

    fn row_at(&self, caret: usize) -> usize {
        self.rows
            .partition_point(|row| row.start <= caret)
            .saturating_sub(1)
    }

    pub fn row_bounds(&self, caret: usize) -> std::ops::Range<usize> {
        self.rows.get(self.row_at(caret)).cloned().unwrap_or(0..0)
    }

    pub fn scroll_to_caret(&self, panel: &Panel, caret: usize) -> f64 {
        let step = line_height(panel.output_size());
        let top = layout_count(self.row_at(caret)) * step;
        let bottom = top + step;
        let height = self.heights.0;
        if caret == panel.output.len() {
            self.overflow
        } else {
            panel
                .scroll
                .min(top)
                .max(bottom - height)
                .clamp(0.0, self.overflow)
        }
    }

    pub fn output_y(&self) -> Option<f64> {
        self.hits
            .iter()
            .find(|(h, _)| *h == Hit::Output)
            .map(|(_, r)| r[1])
    }
    pub fn hit(&self, x: f64, y: f64) -> Option<Hit> {
        self.hits
            .iter()
            .rev()
            .find(|(_, [a, b, w, h])| x >= *a && y >= *b && x < a + w && y < b + h)
            .map(|(hit, _)| *hit)
    }
    pub fn caret(&self, x: f64, y: f64) -> Option<usize> {
        let (_, _, line) = self
            .lines
            .iter()
            .min_by(|a, b| (a.0 - y).abs().total_cmp(&(b.0 - y).abs()))?;
        line.iter()
            .min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs()))
            .map(|v| v.0)
    }
    pub fn focusable(&self) -> Vec<Hit> {
        self.hits
            .iter()
            .filter_map(|&(hit, _)| {
                (!matches!(hit, Hit::Drag | Hit::Choice(_)) && !hit.is_scrollbar()).then_some(hit)
            })
            .collect()
    }
}

const TRANSLATION_LABEL_CAP: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq)]
struct TextFingerprint {
    len: usize,
    fwd: u64,
    rev: u64,
}

fn text_fingerprint(text: &str) -> TextFingerprint {
    let bytes = text.as_bytes();
    let mut fwd = 0xcbf2_9ce4_8422_2325_u64;
    for &b in bytes {
        fwd ^= u64::from(b);
        fwd = fwd.wrapping_mul(0x0100_0000_01b3);
    }
    let mut rev = 0xcbf2_9ce4_8422_2325_u64;
    for &b in bytes.iter().rev() {
        rev ^= u64::from(b);
        rev = rev.wrapping_mul(0x0100_0000_01b3);
    }
    TextFingerprint {
        len: bytes.len(),
        fwd,
        rev,
    }
}

fn slice_ranges(base: &str, lines: &[&str]) -> Vec<Range<usize>> {
    let origin = base.as_ptr() as usize;
    let end_ptr = origin + base.len();
    lines
        .iter()
        .map(|line| {
            let ptr = line.as_ptr() as usize;
            if ptr >= origin && ptr <= end_ptr {
                let start = ptr - origin;
                start..start + line.len()
            } else {
                0..0
            }
        })
        .collect()
}

fn resolve_ranges<'a>(base: &'a str, ranges: &[Range<usize>]) -> Vec<&'a str> {
    ranges
        .iter()
        .filter_map(|range| base.get(range.clone()))
        .collect()
}

fn clone_label(src: &Label) -> Label {
    Label {
        alpha: src.alpha.clone(),
        width: src.width,
        left: src.left,
        top: src.top,
        advance: src.advance,
        baseline: src.baseline,
    }
}

struct CachedWrap {
    key: (TextFingerprint, u64, u32),
    ranges: Vec<Range<usize>>,
}

#[derive(Default)]
struct TextCache {
    original_key: Option<(TextFingerprint, u64, bool)>,
    original_ranges: Vec<Range<usize>>,
    original_height: f64,
    original_labels: HashMap<(usize, usize), Label>,
    output_wide: Option<CachedWrap>,
    output_narrow: Option<CachedWrap>,
    output_label_key: Option<(TextFingerprint, u32)>,
    output_labels: HashMap<(usize, usize), Label>,
}

impl TextCache {
    fn zeroize_labels(map: &mut HashMap<(usize, usize), Label>) {
        for (_, mut label) in map.drain() {
            label.alpha.zeroize();
        }
    }

    fn clear(&mut self) {
        Self::zeroize_labels(&mut self.original_labels);
        Self::zeroize_labels(&mut self.output_labels);
        self.original_key = None;
        self.original_ranges.clear();
        self.original_height = 0.;
        self.output_wide = None;
        self.output_narrow = None;
        self.output_label_key = None;
    }

    fn sync_output_labels(&mut self, output: &str, size: f32) {
        let key = (text_fingerprint(output), size.to_bits());
        if self.output_label_key != Some(key) {
            Self::zeroize_labels(&mut self.output_labels);
            self.output_label_key = Some(key);
        }
    }

    fn original_label(
        &mut self,
        font: &mut Font,
        line: &str,
        span: (usize, usize),
    ) -> Result<&Label> {
        if !self.original_labels.contains_key(&span) {
            if self.original_labels.len() >= TRANSLATION_LABEL_CAP {
                Self::zeroize_labels(&mut self.original_labels);
            }
            let label = font.private_label(line, 13.)?;
            self.original_labels.insert(span, label);
        }
        self.original_labels
            .get(&span)
            .ok_or_else(|| "missing cached source label".into())
    }

    fn output_label(
        &mut self,
        font: &mut Font,
        line: &str,
        (span, size): ((usize, usize), f32),
    ) -> Result<&Label> {
        if !self.output_labels.contains_key(&span) {
            if self.output_labels.len() >= TRANSLATION_LABEL_CAP {
                Self::zeroize_labels(&mut self.output_labels);
            }
            let label = font.private_label(line, size)?;
            self.output_labels.insert(span, label);
        }
        self.output_labels
            .get(&span)
            .ok_or_else(|| "missing cached output label".into())
    }
}

impl Drop for TextCache {
    fn drop(&mut self) {
        self.clear();
    }
}

pub struct View {
    fades: [ScrollFade; 2],
    medium: Font,
    bold: Font,
    scale: f64,
    pub layout: Layout,
    pub image: RgbaImage,
    backdrop: RgbaImage,
    scratch: RgbaImage,
    text_cache: TextCache,
    panel_height: f64,
    shadow: bool,
}

fn byte(t: f64) -> u8 {
    crate::render::byte(t.round())
}

fn gaussian_coverage(distance: f64) -> f64 {
    let z = distance / 8.;
    1. / (1. + (1.59577 * z * (1. + 0.044_715 * z * z)).exp())
}

struct Projection {
    scale: f64,
    shift: f64,
    integer: usize,
    fraction: u32,
    opacity: f64,
    lut: [u8; 256],
    background: u8,
}
struct ShadowLine {
    edge: f64,
    top: f64,
    vertical: f64,
    clip_y: f64,
    shadow_edge: f64,
}
impl Projection {
    fn new(scale: f64, pose: Pose) -> Self {
        let shift = -pose.offset * scale;
        let integer = pixel_bound(shift.floor()) as usize;
        let fraction = pixel_bound((shift.fract() * 256.).round());
        let opacity = pose.opacity;
        let mut lut = [0u8; 256];
        for (n, entry) in lut.iter_mut().enumerate() {
            *entry = byte(layout_count(n) * opacity);
        }
        let base = lut[250];
        // Use the same eight-bit straight colour precision as a transparent WPF bitmap.
        let background = if base > 0 {
            byte((f64::from(lut[8]) * 255. / f64::from(base)).floor() * f64::from(base) / 255.)
        } else {
            0
        };
        Self {
            scale,
            shift,
            integer,
            fraction,
            opacity,
            lut,
            background,
        }
    }
    fn interpolate(&self, src: &[[u8; 4]], out: &mut [[u8; 4]]) {
        let fraction = self.fraction;
        let lut = &self.lut;
        let background = self.background;
        let base = lut[250];
        for (pair, pixel) in src.windows(2).zip(out.iter_mut()) {
            if pair[0] == [8, 8, 8, 250] && pair[1] == pair[0] {
                *pixel = [background, background, background, base];
            } else {
                for c in 0..4 {
                    let blended =
                        u32::from(pair[0][c]) * (256 - fraction) + u32::from(pair[1][c]) * fraction;
                    pixel[c] = lut[((blended + 128) >> 8) as usize];
                }
            }
        }
    }
    fn geometry(&self, panel_height: f64, y: usize) -> ShadowLine {
        let scale = self.scale;
        // The shadow's opaque caster follows PopupOffset but its exclusion clip stays fixed.
        // A blurred edge is the integral of a Gaussian with sigma = BlurRadius / 3.
        let center = panel_height * scale / 2.;
        let row_y = layout_count(y) + 0.5 - center;
        let inset = |dy: f64| {
            let arc = (dy.abs() - center + 48. * scale).max(0.);
            48. * scale - ((22. * scale).powi(2) - arc * arc).max(0.).sqrt()
        };
        let edge = inset(row_y);
        let top = row_y.abs() - center + 26. * scale;
        // The translated caster keeps its fractional device-pixel origin.
        let depth = 6. * scale;
        let bottom = (row_y - depth).abs() - center + 26. * scale;
        let vertical = gaussian_coverage(bottom / scale);
        let clip_y = (0.5 + top).clamp(0., 1.);
        let shadow_edge = inset(row_y - depth);
        ShadowLine {
            edge,
            top,
            vertical,
            clip_y,
            shadow_edge,
        }
    }
    fn shadow(&self, out: &mut [[u8; 4]], w: u32, line: &ShadowLine) {
        let scale = self.scale;
        let edge_width = pixel_bound((48. * scale).ceil()) as usize;
        let opacity8 = f64::from(self.lut[255]);
        let shadow = |coverage: f64| (0.65 * (opacity8 * coverage).round()).floor();
        let inside_y = 1. - line.clip_y;
        let compose = |face: f64, clip: f64, blur: f64| {
            let caster = face * opacity8;
            let behind = caster + blur * (1. - caster / 255.);
            let front = face * f64::from(self.lut[250]);
            byte(front + clip * behind * (1. - front / 255.))
        };
        let straight = compose(inside_y, line.clip_y, shadow(line.vertical));
        for (x, pixel) in out.iter_mut().enumerate() {
            if x >= edge_width && x + edge_width + self.integer + 1 < w as usize {
                if line.top > -0.5 {
                    pixel[3] = straight;
                }
                continue;
            }
            let x = layout_count(x) + 0.5;
            let shifted = x + self.shift;
            // WPF rasterizes the translated edges on an eighth-pixel grid.
            let distance = ((line.edge - shifted.min(f64::from(w) - shifted)) * 8.).round() / 8.;
            let face = (0.5 - distance).clamp(0., 1.) * inside_y;
            let clip = (0.5 + line.edge - x.min(f64::from(w) - x)).clamp(line.clip_y, 1.);
            if face >= 1. && clip == 0. {
                continue;
            }
            let horizontal =
                gaussian_coverage((line.shadow_edge - shifted.min(f64::from(w) - shifted)) / scale);
            let alpha = compose(face, clip, shadow(horizontal * line.vertical));
            let c = byte(f64::from(self.background) * face * (1. + clip * (1. - self.opacity)))
                .min(alpha);
            *pixel = [c, c, c, alpha];
        }
    }
}

fn bilinear_pixel(image: &RgbaImage, sx: f64, sy: f64, lut: &[u8; 256]) -> [u8; 4] {
    let (w, h) = image.dimensions();
    if sx < -0.5 || sy < -0.5 || sx > f64::from(w) - 0.5 || sy > f64::from(h) - 0.5 {
        return [0; 4];
    }
    let cx = sx.clamp(0.0, f64::from(w.saturating_sub(1)));
    let cy = sy.clamp(0.0, f64::from(h.saturating_sub(1)));
    let x0 = pixel_bound(cx.floor()).min(w.saturating_sub(1));
    let y0 = pixel_bound(cy.floor()).min(h.saturating_sub(1));
    let x1 = (x0 + 1).min(w.saturating_sub(1));
    let y1 = (y0 + 1).min(h.saturating_sub(1));
    let fx = cx - f64::from(x0);
    let fy = cy - f64::from(y0);
    let [p00, p10, p01, p11] = [
        image.get_pixel(x0, y0).0,
        image.get_pixel(x1, y0).0,
        image.get_pixel(x0, y1).0,
        image.get_pixel(x1, y1).0,
    ];
    std::array::from_fn(|c| {
        let top = f64::from(p00[c]) * (1. - fx) + f64::from(p10[c]) * fx;
        let bot = f64::from(p01[c]) * (1. - fx) + f64::from(p11[c]) * fx;
        lut[usize::from(byte(top * (1. - fy) + bot * fy))]
    })
}

impl View {
    fn prepare_scratch(output: &mut RgbaImage, (w, h): (u32, u32)) {
        if output.dimensions() == (w, h) {
            output.as_mut().fill(0);
        } else {
            *output = RgbaImage::new(w, h);
        }
    }

    fn write_presented_scaled(&self, pose: Pose, output: &mut RgbaImage) {
        let (w, h) = self.image.dimensions();
        Self::prepare_scratch(output, (w, h));
        if pose.opacity <= 0. || pose.scale <= 1e-4 || w == 0 || h == 0 {
            return;
        }
        let opacity = pose.opacity.clamp(0., 1.);
        let lut: [u8; 256] = std::array::from_fn(|n| byte(layout_count(n) * opacity));
        let origin = 26. * self.scale;
        let shift = pose.offset * self.scale;
        let (scale_x, scale_y) = crate::motion::liquid_axes(pose.scale);
        let (inv_x, inv_y) = (scale_x.recip(), scale_y.recip());
        for y in 0..h {
            let sy = origin + (f64::from(y) + 0.5 - origin) * inv_y - 0.5;
            for x in 0..w {
                let sx = origin + (f64::from(x) + 0.5 - origin - shift) * inv_x - 0.5;
                output.put_pixel(x, y, Rgba(bilinear_pixel(&self.image, sx, sy, &lut)));
            }
        }
    }

    fn write_presented(&self, pose: Pose, output: &mut RgbaImage) {
        let (w, h) = self.image.dimensions();
        if (pose.scale - 1.).abs() > 1e-6 {
            self.write_presented_scaled(pose, output);
            return;
        }
        Self::prepare_scratch(output, (w, h));
        if pose.opacity <= 0. || w == 0 {
            return;
        }
        let projection = Projection::new(self.scale, pose);
        let stride = w as usize * 4;
        for (y, (row, dst)) in self
            .image
            .as_raw()
            .chunks_exact(stride)
            .zip(output.chunks_exact_mut(stride))
            .enumerate()
        {
            let (pixels, _) = row.as_chunks::<4>();
            let (out, _) = dst.as_chunks_mut::<4>();
            if let Some(src) = pixels.get(projection.integer..) {
                projection.interpolate(src, out);
                if self.shadow {
                    projection.shadow(out, w, &projection.geometry(self.panel_height, y));
                }
            }
        }
    }

    #[cfg(test)]
    pub fn presented(&self, pose: Pose) -> RgbaImage {
        if pose.is_resting() {
            return self.image.clone();
        }
        let (w, h) = self.image.dimensions();
        let mut output = RgbaImage::new(w, h);
        self.write_presented(pose, &mut output);
        output
    }

    pub fn presented_ref(&mut self, pose: Pose) -> &RgbaImage {
        if pose.is_resting() {
            return &self.image;
        }
        let mut scratch = std::mem::take(&mut self.scratch);
        self.write_presented(pose, &mut scratch);
        self.scratch = scratch;
        &self.scratch
    }

    pub fn clear_private_cache(&mut self) {
        self.text_cache.clear();
        self.scratch.as_mut().zeroize();
        self.scratch = RgbaImage::new(0, 0);
    }

    pub fn new(dpi: u32) -> Result<Self> {
        Ok(Self {
            fades: Default::default(),
            medium: Font::animated(dpi, Weight::Medium)?,
            bold: Font::animated(dpi, Weight::Bold)?,
            scale: f64::from(dpi) / 96.,
            layout: Layout::default(),
            image: RgbaImage::new(0, 0),
            backdrop: RgbaImage::new(0, 0),
            scratch: RgbaImage::new(0, 0),
            text_cache: TextCache::default(),
            panel_height: 0.,
            shadow: false,
        })
    }
    fn background(&mut self, (w, card_h, surface_h): (f64, f64, f64), shadow: bool) {
        let scale = self.scale;
        let size = (
            pixel_bound((w * scale).round()),
            pixel_bound((surface_h * scale).round()),
        );
        if self.backdrop.dimensions() != size
            || self.shadow != shadow
            || (self.panel_height - card_h).abs() > f64::EPSILON
        {
            self.panel_height = card_h;
            self.shadow = shadow;
            self.backdrop = RgbaImage::from_fn(size.0, size.1, |x, y| {
                let dx = ((f64::from(x) + 0.5) / scale - w / 2.).abs() - w / 2. + 48.;
                let y = (f64::from(y) + 0.5) / scale - card_h / 2.;
                if dx <= 0. && y.abs() <= card_h / 2. - 27. {
                    return Rgba([8, 8, 8, 250]);
                }
                let distance = |y: f64| {
                    let dy = y.abs() - card_h / 2. + 48.;
                    dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - 22.
                };
                let coverage = (0.5 - distance(y) * scale).clamp(0., 1.);
                let alpha = if shadow {
                    let depth = (6. * scale).floor() / scale;
                    (0.65 * (255. * gaussian_coverage(distance(y - depth))).round()).floor()
                } else {
                    0.
                };
                let c = byte(8. * coverage);
                Rgba([c, c, c, byte(250. * coverage + alpha * (1. - coverage))])
            });
        }
        self.image.clone_from(&self.backdrop);
    }
}

struct Paint<'a> {
    target: Target<'a>,
    medium: &'a mut Font,
    bold: &'a mut Font,
    text_cache: &'a mut TextCache,
    layout: &'a mut Layout,
    panel: &'a Panel,
}

// WPF falls back to regular Segoe UI for Arabic in the action template. Measure and
// rasterize with the same face so subsequent controls in the WrapPanel stay aligned.
fn action_bold(name: &str) -> bool {
    !name.chars().any(|ch| matches!(ch, '\u{0600}'..='\u{06ff}'))
}

type Segment = ((f64, f64), (f64, f64));

struct PixelBox {
    bounds: Rect,
    x0: u32,
    x1: u32,
    y0: u32,
    y1: u32,
}

#[derive(Clone, Copy)]
struct GlassStyle {
    surface: (Color, Color, Color),
    rim_opacity: f64,
    overlay: f64,
}

#[derive(Clone, Copy)]
struct RimStyle {
    color: Color,
    alphas: (f64, f64, f64),
    width: f64,
}

fn rounded_rect_sdf(px: f64, py: f64, [left, top, right, bottom]: Rect, radius: f64) -> f64 {
    let dx = (left + radius - px).max(px - right + radius);
    let dy = (top + radius - py).max(py - bottom + radius);
    if dx > 0.0 && dy > 0.0 {
        dx.hypot(dy) - radius
    } else {
        dx.max(dy) - radius
    }
}

fn glass_rim_alpha(fraction: f64) -> f64 {
    if fraction < 0.35 {
        (40.0 + (18.0 - 40.0) * (fraction / 0.35)) / 255.0
    } else if fraction < 0.7 {
        (18.0 + (6.0 - 18.0) * ((fraction - 0.35) / 0.35)) / 255.0
    } else {
        (6.0 + (2.0 - 6.0) * ((fraction - 0.7) / 0.3)) / 255.0
    }
}

fn lerp3((a, b, c): (f64, f64, f64), fraction: f64) -> f64 {
    if fraction < 0.5 {
        a + (b - a) * (fraction * 2.0)
    } else {
        b + (c - b) * (fraction * 2.0 - 1.0)
    }
}

fn gradient_at(colors: (Color, Color, Color), fraction: f64) -> Color {
    if fraction < 0.5 {
        tint(colors.0, colors.1, fraction * 2.0)
    } else {
        tint(colors.1, colors.2, fraction * 2.0 - 1.0)
    }
}

fn segment_dist_sq(px: f64, py: f64, ((ax, ay), (bx, by)): Segment) -> f64 {
    let dx = bx - ax;
    let dy = by - ay;
    let len_sq = dx * dx + dy * dy;
    let t = (((px - ax) * dx + (py - ay) * dy) / len_sq.max(f64::EPSILON)).clamp(0.0, 1.0);
    let rx = px - (ax + t * dx);
    let ry = py - (ay + t * dy);
    rx * rx + ry * ry
}

fn icon_polylines(hit: Hit) -> &'static [&'static [(f64, f64)]] {
    match hit {
        Hit::Replace => &[
            &[(2., 4.), (14., 4.)],
            &[(11., 1.), (14., 4.), (11., 7.)],
            &[(14., 12.), (2., 12.)],
            &[(5., 9.), (2., 12.), (5., 15.)],
        ],
        Hit::Copy => &[
            &[(5., 5.), (14., 5.), (14., 15.), (5., 15.), (5., 5.)],
            &[(2., 11.), (2., 2.), (11., 2.)],
        ],
        Hit::Summary => &[
            &[(2., 3.), (14., 3.)],
            &[(2., 7.), (14., 7.)],
            &[(2., 11.), (10., 11.)],
            &[(2., 15.), (7., 15.)],
        ],
        Hit::Cancel => &[&[(4., 4.), (12., 4.), (12., 12.), (4., 12.), (4., 4.)]],
        _ => &[],
    }
}

impl Paint<'_> {
    fn fill(&mut self, rect: Rect, r: f64, color: Color) {
        self.gradient(rect, r, (color, color, color));
    }

    fn gradient(&mut self, rect: Rect, r: f64, colors: (Color, Color, Color)) {
        Canvas {
            font: self.medium,
            target: Target {
                clip: self.target.clip,
                image: self.target.image,
                scale: self.target.scale,
                origin: self.target.origin,
                opacity: self.target.opacity,
            },
        }
        .gradient(rect, r, colors);
    }

    fn pixel_box(&self, [x, y, width, height]: Rect) -> Option<PixelBox> {
        if width <= 0.0 || height <= 0.0 || self.target.opacity <= 0.0 {
            return None;
        }
        let scale = self.target.scale;
        let left = (x + self.target.origin.0) * scale;
        let top = (y + self.target.origin.1) * scale;
        let right = left + width * scale;
        let bottom = top + height * scale;
        let clip = self.target.clip;
        let x0 = pixel_bound(left.floor()).max(clip.left);
        let x1 = pixel_bound(right.ceil())
            .min(clip.right)
            .min(self.target.image.width());
        let y0 = pixel_bound(top.floor()).max(clip.top);
        let y1 = pixel_bound(bottom.ceil())
            .min(clip.bottom)
            .min(self.target.image.height());
        (x0 < x1 && y0 < y1).then_some(PixelBox {
            bounds: [left, top, right, bottom],
            x0,
            x1,
            y0,
            y1,
        })
    }

    fn segment_box(&self, segments: &[Segment], extent: f64) -> Option<PixelBox> {
        let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
        let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
        for &((x0, y0), (x1, y1)) in segments {
            min_x = min_x.min(x0).min(x1);
            max_x = max_x.max(x0).max(x1);
            min_y = min_y.min(y0).min(y1);
            max_y = max_y.max(y0).max(y1);
        }
        let clip = self.target.clip;
        let x0 = pixel_bound((min_x - extent).floor()).max(clip.left);
        let x1 = pixel_bound((max_x + extent).ceil())
            .min(clip.right)
            .min(self.target.image.width());
        let y0 = pixel_bound((min_y - extent).floor()).max(clip.top);
        let y1 = pixel_bound((max_y + extent).ceil())
            .min(clip.bottom)
            .min(self.target.image.height());
        (x0 < x1 && y0 < y1).then_some(PixelBox {
            bounds: [min_x, min_y, max_x, max_y],
            x0,
            x1,
            y0,
            y1,
        })
    }

    fn scale_segments(&self, segments: &[Segment]) -> Vec<Segment> {
        let scale = self.target.scale;
        let (ox, oy) = self.target.origin;
        segments
            .iter()
            .map(|&((x0, y0), (x1, y1))| {
                (
                    ((x0 + ox) * scale, (y0 + oy) * scale),
                    ((x1 + ox) * scale, (y1 + oy) * scale),
                )
            })
            .collect()
    }

    fn stroke_segments(&mut self, segments: &[Segment], width: f64, ink: Color) {
        if segments.is_empty() || self.target.opacity <= 0.0 {
            return;
        }
        let extent = f64::midpoint(width * self.target.scale, 1.0);
        let scaled = self.scale_segments(segments);
        let Some(area) = self.segment_box(&scaled, extent) else {
            return;
        };
        for row in area.y0..area.y1 {
            let py = f64::from(row) + 0.5;
            for col in area.x0..area.x1 {
                let px = f64::from(col) + 0.5;
                let dist_sq = scaled.iter().fold(f64::INFINITY, |best, &seg| {
                    best.min(segment_dist_sq(px, py, seg))
                });
                let coverage = (extent - dist_sq.sqrt()).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    self.target.blend((col, row), ink, coverage);
                }
            }
        }
    }

    fn fill_glass_pill(&mut self, rect: Rect, style: GlassStyle) {
        let Some(area) = self.pixel_box(rect) else {
            return;
        };
        let scale = self.target.scale;
        let radius = scale * rect[2].min(rect[3]) * 0.5;
        let [_, top, _, bottom] = area.bounds;
        let span = (bottom - top).max(f64::EPSILON);
        for row in area.y0..area.y1 {
            let py = f64::from(row) + 0.5;
            let fraction = ((py - top) / span).clamp(0.0, 1.0);
            let fill = gradient_at(style.surface, fraction);
            let rim = tint(fill, WHITE, glass_rim_alpha(fraction) * style.rim_opacity);
            let fill = tint(fill, WHITE, style.overlay);
            let rim = tint(rim, WHITE, style.overlay);
            for col in area.x0..area.x1 {
                let d = rounded_rect_sdf(f64::from(col) + 0.5, py, area.bounds, radius);
                let outer = (0.5 - d).clamp(0.0, 1.0);
                if outer <= 0.0 {
                    continue;
                }
                let inner = (0.5 - (d + scale)).clamp(0.0, 1.0);
                self.target.blend((col, row), tint(rim, fill, inner), outer);
            }
        }
    }

    fn stroke_rounded_border(&mut self, rect: Rect, radius: f64, style: RimStyle) {
        let Some(area) = self.pixel_box(rect) else {
            return;
        };
        let scale = self.target.scale;
        let r = scale * radius.min(rect[2] * 0.5).min(rect[3] * 0.5);
        let stroke = (style.width * scale).max(1.0);
        let [_, top, _, bottom] = area.bounds;
        let span = (bottom - top).max(f64::EPSILON);
        for row in area.y0..area.y1 {
            let py = f64::from(row) + 0.5;
            let alpha = lerp3(style.alphas, ((py - top) / span).clamp(0.0, 1.0));
            if alpha <= 0.0 {
                continue;
            }
            for col in area.x0..area.x1 {
                let d = rounded_rect_sdf(f64::from(col) + 0.5, py, area.bounds, r);
                let outer = (0.5 - d).clamp(0.0, 1.0);
                if outer <= 0.0 {
                    continue;
                }
                let ring = outer * (1.0 - (0.5 - (d + stroke)).clamp(0.0, 1.0));
                if ring > 0.0 {
                    self.target.blend((col, row), style.color, ring * alpha);
                }
            }
        }
    }

    fn lift_rounded_alpha(&mut self, rect: Rect, radius: f64) {
        let Some(area) = self.pixel_box(rect) else {
            return;
        };
        let scale = self.target.scale;
        let r = scale * radius.min(rect[2] * 0.5).min(rect[3] * 0.5);
        for row in area.y0..area.y1 {
            let py = f64::from(row) + 0.5;
            for col in area.x0..area.x1 {
                let d = rounded_rect_sdf(f64::from(col) + 0.5, py, area.bounds, r);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0
                    && let Some(pixel) = self.target.image.get_pixel_mut_checked(col, row)
                {
                    pixel[3] = pixel[3].max(byte(250.0 + 5.0 * cov));
                }
            }
        }
    }

    fn text(
        &mut self,
        text: &str,
        (x, y): (f64, f64),
        (size, ink, bold): (f32, Color, bool),
    ) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let font = if bold {
            &mut *self.bold
        } else {
            &mut *self.medium
        };
        let label = font.label(text, size)?;
        self.target.draw_label(
            label,
            (x + label.advance / (2. * self.target.scale), y),
            ink,
        )
    }

    fn button_glass(&mut self, hit: Hit, rect: Rect, enabled: bool) {
        let hover = self.panel.interaction.hover(hit);
        let focus = self.panel.interaction.focus(hit);
        let surface = match (enabled, hit == Hit::Manage) {
            (false, _) => ([22; 3], [19; 3], [18; 3]),
            (true, true) => ([43, 86, 121], [36, 79, 115], [32, 74, 109]),
            (true, false) => ([41; 3], [34; 3], [30; 3]),
        };
        let overlay = if enabled {
            (hover * (18.0 / 255.0)).max(focus * (24.0 / 255.0))
                * (1.0 - 0.35 * self.panel.interaction.press(hit))
        } else {
            0.0
        };
        self.fill_glass_pill(
            rect,
            GlassStyle {
                surface,
                rim_opacity: if enabled { 1.0 } else { 0.35 },
                overlay,
            },
        );
    }

    fn button_icon(&mut self, hit: Hit, (left, icon_center): (f64, f64), scale: f64) {
        // BoldIcon uses Stretch=Uniform inside a 16 DIP box with a 2.5 DIP stroke.
        let (min_x, min_y, extent) = match hit {
            Hit::Replace => (2., 1., 14.),
            Hit::Copy => (2., 2., 13.),
            Hit::Summary => (2., 3., 12.),
            _ => (4., 4., 8.),
        };
        let map = |(a, b): (f64, f64)| {
            (
                left + (1.25 + (a - min_x) * 13.5 / extent) * scale,
                icon_center + (-6.75 + (b - min_y) * 13.5 / extent) * scale,
            )
        };
        let mut segments = Vec::new();
        for polyline in icon_polylines(hit) {
            for pair in polyline.windows(2) {
                segments.push((map(pair[0]), map(pair[1])));
            }
        }
        self.stroke_segments(&segments, 2.5 * scale, BUTTON);
    }

    fn button(&mut self, hit: Hit, rect: Rect, (name, enabled): (&str, bool)) -> Result<()> {
        if enabled {
            self.layout.hits.push((hit, rect));
        }
        let transform = if enabled {
            self.panel.interaction.button(hit, 0.96)
        } else {
            crate::motion::ButtonTransform::default()
        };
        let scale = transform.scale;
        let rect = transform.rect(rect);
        let [x, y, _, height] = rect;
        let icon_center = y + height * 0.5;
        let left = x + 10.0 * scale;
        self.button_glass(hit, rect, enabled);
        self.target.opacity = if enabled { 1.0 } else { 0.4 };
        self.button_icon(hit, (left, icon_center), scale);
        self.text(
            name,
            (
                left + if hit == Hit::Manage {
                    0.0
                } else {
                    24.0 * scale
                },
                icon_center,
            ),
            (13., BUTTON, action_bold(name)),
        )?;
        self.target.opacity = 1.0;
        Ok(())
    }
}

fn line_height(size: f32) -> f64 {
    f64::from(size) * 2443. / 2048.
}
fn intersect_clip(a: Clip, b: Clip) -> Clip {
    Clip {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    }
}

fn pixel_clip(rect: Rect, scale: f64) -> Clip {
    let [x, y, w, h] = rect;
    Clip {
        left: pixel_bound((x * scale).round()),
        top: pixel_bound((y * scale).round()),
        right: pixel_bound(((x + w) * scale).round()),
        bottom: pixel_bound(((y + h) * scale).round()),
    }
}
fn clusters(
    font: &mut Font,
    text: &str,
    size: f32,
    (x, offset): (f64, usize),
) -> Result<Vec<(usize, f64)>> {
    let mut out = vec![(offset, x)];
    let mut units = 0;
    let mut chars = text.char_indices();
    for (end, advance) in font.clusters(text, size)? {
        let mut bytes = 0;
        while units < end {
            let Some((pos, ch)) = chars.next() else { break };
            bytes = pos + ch.len_utf8();
            units += ch.len_utf16();
        }
        out.push((offset + bytes, x + advance));
    }
    Ok(out)
}

struct RevealCursor<'a> {
    batches: std::iter::Peekable<std::slice::Iter<'a, Reveal>>,
    current: Option<&'a Reveal>,
    count: i32,
}
impl RevealCursor<'_> {
    fn apply(
        &mut self,
        paint: &Paint<'_>,
        label: &mut crate::text::Label,
        (positions, x): (&[(usize, f64)], f64),
    ) {
        let text = &paint.panel.output;
        let scale = paint.target.scale;
        let origin = (x + 2.) * scale + label.advance / 2. + label.left;
        let mut chunk_len = 0;
        let mut opacity = 1.;
        for pair in positions.windows(2) {
            let (idx, start) = pair[0];
            let (end, right) = pair[1];
            let space = text[idx..end].trim().is_empty();
            while self.batches.peek().is_some_and(|batch| batch.offset <= idx) {
                self.current = self.batches.next();
                self.count = 0;
                chunk_len = 0;
            }
            if chunk_len == 0
                && !space
                && let Some(batch) = self.current
            {
                let elapsed = paint.panel.reveal_time + batch.age;
                opacity = ((elapsed - f64::from(self.count) * batch.interval) / 0.1).clamp(0., 1.);
                self.count += 1;
            }
            chunk_len = if space { 0 } else { (chunk_len + 1) % 6 };
            let column = |value: f64| {
                (pixel_bound((value * scale - origin).round()) as usize).min(label.width)
            };
            let first = column(start);
            let last = column(right);
            for row in label.alpha.chunks_exact_mut(label.width) {
                for a in &mut row[first..last] {
                    *a = byte(f64::from(*a) * opacity);
                }
            }
        }
    }
}

impl Paint<'_> {
    fn selection(&mut self, positions: &[(usize, f64)], center: f64, step: f64) {
        if let Some((a, b)) = self.panel.selection {
            let left = positions.iter().find(|p| p.0 >= a.min(b));
            let right = positions.iter().rev().find(|p| p.0 <= a.max(b));
            if let (Some((_, l)), Some((_, r))) = (left, right)
                && r > l
            {
                self.fill([*l, center - step / 2., r - l, step], 0., [28, 77, 136]);
            }
        }
    }

    fn fade_edge(&mut self, strip: Rect, bottom: bool, strength: f64) {
        if strength <= 0.0 {
            return;
        }
        let Some(area) = self.pixel_box(strip) else {
            return;
        };
        let fade_px = 28.0 * self.target.scale;
        let edge = if bottom {
            area.bounds[3]
        } else {
            area.bounds[1]
        };
        for row in area.y0..area.y1 {
            let dist = ((f64::from(row) + 0.5) - edge).abs();
            let weight = strength * (1.0 - dist / fade_px).clamp(0.0, 1.0);
            if weight > 0.0 {
                for col in area.x0..area.x1 {
                    self.target.blend((col, row), [8; 3], weight);
                }
            }
        }
    }

    fn fade_edges(&mut self, [x, y, w, h]: Rect, fades: [f64; 2]) {
        self.fade_edge([x, y, w, 28.0], false, fades[0]);
        self.fade_edge([x, y + h - 28.0, w, 28.0], true, fades[1]);
    }

    fn draw_output_frame(&mut self, viewport: Rect) {
        let hover = self.panel.interaction.hover(Hit::Output);
        let focus = self.panel.interaction.focus(Hit::Output);
        if hover <= 0.0 && focus <= 0.0 {
            return;
        }
        let fill_alpha = (hover * (6.0 / 255.0)).max(focus * (10.0 / 255.0));
        if fill_alpha > 0.0 {
            self.target.opacity = fill_alpha;
            self.fill(viewport, 8.0, WHITE);
            self.target.opacity = 1.0;
        }
        let color = tint([120, 128, 138], [190, 210, 232], focus);
        self.stroke_rounded_border(
            viewport,
            8.0,
            RimStyle {
                color,
                alphas: (
                    (0.32 * hover).max(0.48 * focus),
                    (0.22 * hover).max(0.34 * focus),
                    (0.16 * hover).max(0.26 * focus),
                ),
                width: 1.0,
            },
        );
    }

    fn draw_caret(&mut self, positions: &[(usize, f64)], center: f64, step: f64) {
        if self.panel.focus != Some(Hit::Output) || !self.panel.interaction.caret_visible {
            return;
        }
        let Some((pos, end)) = self.panel.selection else {
            return;
        };
        if pos != end {
            return;
        }
        let Some((first, last)) = positions.first().zip(positions.last()) else {
            return;
        };
        if pos < first.0 || pos > last.0 {
            return;
        }
        if let Some(&(_, caret_x)) = positions.iter().min_by_key(|(idx, _)| idx.abs_diff(pos)) {
            let height = (step * 0.82).max(12.0);
            self.fill(
                [caret_x - 0.75, center - height * 0.5, 1.5, height],
                0.75,
                INK,
            );
        }
    }

    fn reveal_cursor(panel: &Panel) -> RevealCursor<'_> {
        RevealCursor {
            batches: panel.reveals.iter().peekable(),
            count: 0,
            current: None,
        }
    }

    fn draw_result_label(
        &mut self,
        (line, span): (&str, (usize, usize)),
        (x, center, size): (f64, f64, f32),
        (positions, reveal): (&[(usize, f64)], &mut RevealCursor<'_>),
    ) -> Result<()> {
        if self.panel.reveal_time < 0.31 {
            let mut label = clone_label(self.text_cache.output_label(
                self.bold,
                line,
                (span, size),
            )?);
            if label.width > 0 {
                reveal.apply(self, &mut label, (positions, x));
            }
            let res = self.target.draw_label(
                &label,
                (x + 2. + label.advance / (2. * self.target.scale), center),
                INK,
            );
            label.alpha.zeroize();
            return res;
        }
        let label = self
            .text_cache
            .output_label(self.bold, line, (span, size))?;
        self.target.draw_label(
            label,
            (x + 2. + label.advance / (2. * self.target.scale), center),
            INK,
        )
    }

    fn draw_result_line(
        &mut self,
        line: &str,
        (x, center, size): (f64, f64, f32),
        reveal: &mut RevealCursor<'_>,
    ) -> Result<()> {
        let offset = line.as_ptr() as usize - self.panel.output.as_ptr() as usize;
        let step = line_height(size);
        let positions = clusters(self.bold, line, size, (x + 2., offset))?;
        self.selection(&positions, center, step);
        if !line.is_empty() {
            let span = (offset, offset + line.len());
            self.draw_result_label((line, span), (x, center, size), (&positions, reveal))?;
        }
        self.draw_caret(&positions, center, step);
        self.layout.lines.push((center, step, positions));
        Ok(())
    }

    fn result(
        &mut self,
        lines: &[&str],
        viewport: Rect,
        (size, fades): (f32, [f64; 2]),
    ) -> Result<()> {
        let [x, y, _, h] = viewport;
        let original = self.target.clip;
        self.target.clip = pixel_clip(viewport, self.target.scale);
        self.draw_output_frame(viewport);
        let step = line_height(size);
        let mut top = y + 2. - self.panel.scroll.min(self.layout.overflow);
        let mut reveal = Self::reveal_cursor(self.panel);
        for &line in lines {
            let offset = line.as_ptr() as usize - self.panel.output.as_ptr() as usize;
            self.layout.rows.push(offset..offset + line.len());
            // The read-only TextBox hosts a TextBoxView with a snapped line origin.
            let center = top + step / 2. - 2.;
            top += step;
            if center + step / 2. < y || center - step / 2. > y + h {
                continue;
            }
            self.draw_result_line(line, (x, center, size), &mut reveal)?;
        }
        self.fade_edges(viewport, fades);
        self.layout.output_scroll = self.scrollbar(
            (Hit::OutputScroll, true),
            viewport,
            (self.panel.scroll, self.layout.overflow, h),
        );
        self.target.clip = original;
        Ok(())
    }
}

struct ActionButton {
    hit: Hit,
    x: f64,
    row: f64,
    width: f64,
    name: String,
    enabled: bool,
}
struct Body<'a> {
    size: f32,
    original: Vec<&'a str>,
    lines: Vec<&'a str>,
    source_height: f64,
    total: f64,
    status: Vec<String>,
    status_h: f64,
    badge: Vec<String>,
    expander: f64,
}
struct Geometry {
    width: f64,
    height: f64,
    result_y: f64,
    fades: [f64; 2],
}

impl Panel {
    fn actions(&self) -> [(Hit, &'static str, bool, bool); 5] {
        [
            (
                Hit::Manage,
                "translation.getModel",
                self.activity.manage,
                true,
            ),
            (
                Hit::Replace,
                "translation.replace",
                true,
                self.can_replace(),
            ),
            (Hit::Copy, "translation.copy", true, self.answer.is_some()),
            (
                Hit::Summary,
                "translation.summarize",
                true,
                !self.activity.busy && self.answer.as_ref().is_none_or(|a| a.conversion.is_none()),
            ),
            (Hit::Cancel, "translation.cancel", self.activity.busy, true),
        ]
    }
    fn output_size(&self) -> f32 {
        let long = self.output.encode_utf16().count() >= 400
            || self.output.matches('\n').count() >= 5
            || (self.activity.busy
                && (self.activity.summarizing
                    || self.input.text.encode_utf16().count() >= 320
                    || self.input.text.matches('\n').count() >= 4));
        self.streaming_size.unwrap_or(if long { 15. } else { 19. })
    }
    fn animated_heights(&self, heights: (f64, f64)) -> (f64, f64) {
        if let Some((from, old)) = self.height_from {
            let remaining = (1. - self.resize_time / 0.22).clamp(0., 1.).powi(3);
            (
                heights.0 + (from - heights.0) * remaining,
                heights.1 + (old - heights.1) * remaining,
            )
        } else {
            heights
        }
    }
}
impl View {
    fn actions(
        &mut self,
        panel: &Panel,
        locale: &LocaleService,
        panel_width: f64,
    ) -> Result<(Vec<ActionButton>, f64)> {
        let mut actions = Vec::new();
        let mut x = 44.;
        let mut row = 0.;
        for (hit, key, show, enabled) in panel.actions() {
            if !show {
                continue;
            }
            let name = locale.get(key);
            let font = if action_bold(&name) {
                &mut self.bold
            } else {
                &mut self.medium
            };
            let width = font.label(&name, 13.)?.advance / self.scale
                + if hit == Hit::Manage { 20. } else { 44. };
            let spacing = if matches!(hit, Hit::Summary | Hit::Cancel) {
                0.
            } else {
                8.
            };
            if x + width + spacing > panel_width - 44. && x > 44. {
                x = 44.;
                row += 42.;
            }
            actions.push(ActionButton {
                hit,
                x,
                row,
                width,
                name,
                enabled,
            });
            x += width + spacing;
        }
        Ok((actions, row))
    }
    fn status(&mut self, panel: &Panel, width: f64) -> Result<(Vec<String>, f64)> {
        let status = self.medium.wrap_lines(
            &panel.status,
            (width - if panel.activity.busy { 44. } else { 0. }) * self.scale,
            12.,
        )?;
        let status_h = if panel.status.is_empty() && !panel.activity.busy {
            0.
        } else {
            10. + (line_height(12.) * layout_count(status.len())).max(if panel.activity.busy {
                34.
            } else {
                24.
            })
        };
        Ok((status, status_h))
    }
    fn badge(
        &mut self,
        panel: &Panel,
        locale: &LocaleService,
        width: f64,
    ) -> Result<(Vec<String>, f64)> {
        let currencies = panel.input.currencies.as_ref();
        let truncated = panel.input.truncated || panel.answer.as_ref().is_some_and(|a| a.truncated);
        let badge = if truncated {
            self.medium.wrap_lines(
                &locale.get("translation.truncated"),
                width * self.scale,
                12.,
            )?
        } else {
            Vec::new()
        };
        let expander = 152.
            + if currencies.is_some() { 28. } else { 0. }
            + if truncated {
                8. + layout_count(badge.len()) * line_height(12.)
            } else {
                0.
            };
        Ok((badge, expander))
    }
    fn original_lines<'a>(&mut self, panel: &'a Panel, width: f64) -> Result<(Vec<&'a str>, f64)> {
        let key = (
            text_fingerprint(&panel.input.text),
            width.to_bits(),
            panel.original,
        );
        if self.text_cache.original_key != Some(key) {
            TextCache::zeroize_labels(&mut self.text_cache.original_labels);
            if panel.original {
                let mut lines = self.medium.private_lines(&panel.input.text, 13., width)?;
                if 6. + line_height(13.) * layout_count(lines.len()) > 110. {
                    lines =
                        self.medium
                            .private_lines(&panel.input.text, 13., (width - 14.).max(1.))?;
                }
                self.text_cache.original_height = 6. + line_height(13.) * layout_count(lines.len());
                self.text_cache.original_ranges = slice_ranges(&panel.input.text, &lines);
            } else {
                self.text_cache.original_height = 0.;
                self.text_cache.original_ranges.clear();
            }
            self.text_cache.original_key = Some(key);
        }
        Ok((
            resolve_ranges(&panel.input.text, &self.text_cache.original_ranges),
            self.text_cache.original_height,
        ))
    }
    fn output_lines<'a>(
        &mut self,
        output: &'a str,
        (size, width): (f32, f64),
        narrow: bool,
    ) -> Result<Vec<&'a str>> {
        let key = (text_fingerprint(output), width.to_bits(), size.to_bits());
        let slot = if narrow {
            &mut self.text_cache.output_narrow
        } else {
            &mut self.text_cache.output_wide
        };
        if slot.as_ref().is_none_or(|cached| cached.key != key) {
            let lines = self.bold.private_lines(output, size, width)?;
            *slot = Some(CachedWrap {
                key,
                ranges: slice_ranges(output, &lines),
            });
        }
        Ok(slot
            .as_ref()
            .map_or_else(Vec::new, |cached| resolve_ranges(output, &cached.ranges)))
    }
    fn body<'a>(
        &mut self,
        panel: &'a Panel,
        locale: &LocaleService,
        width: f64,
    ) -> Result<Body<'a>> {
        let size = panel.output_size();
        let (original, source_height) = self.original_lines(panel, width)?;
        let lines = self.output_lines(&panel.output, (size, width - 4.), false)?;
        let total = if lines.len() <= 1 {
            28.
        } else {
            line_height(size) * layout_count(lines.len()) + 4.
        };
        let (status, status_h) = self.status(panel, width)?;
        let (badge, expander) = self.badge(panel, locale, width)?;
        Ok(Body {
            size,
            original,
            lines,
            source_height,
            total,
            status,
            status_h,
            badge,
            expander,
        })
    }
    fn rewrap_overflowing_output<'a>(
        &mut self,
        panel: &'a Panel,
        body: &mut Body<'a>,
        (width, max_height): (f64, f64),
    ) -> Result<()> {
        if body.total > max_height {
            body.lines = self.output_lines(
                &panel.output,
                (body.size, (width - 88.0 - 4.0 - 14.0).max(1.0)),
                true,
            )?;
            body.total = line_height(body.size) * layout_count(body.lines.len()) + 4.0;
        }
        Ok(())
    }
    fn advance_fades(&mut self, panel: &Panel, overflow: f64) -> [f64; 2] {
        let clamped = panel.scroll.clamp(0., overflow);
        [
            self.fades[0].advance(clamped > 0.5, panel.scroll_animation),
            self.fades[1].advance(overflow - clamped > 0.5, panel.scroll_animation),
        ]
    }
    fn geometry<'a>(
        &mut self,
        panel: &'a Panel,
        body: &mut Body<'a>,
        (limits, row): ((f64, f64), f64),
    ) -> Result<Geometry> {
        let (source_height, expander, status_h) =
            (body.source_height, body.expander, body.status_h);
        let result_y = expander + 22. + line_height(12.) + source_height.min(110.);
        let chrome = result_y + 12. + row + 42. + 44.;
        let (max_height, _) = vnotch_core::platform::compute_translation_viewport_height(
            limits.1,
            chrome + status_h,
            260.,
        )?;
        let heights = (body.total.min(max_height), status_h);
        self.rewrap_overflowing_output(panel, body, (limits.0, max_height))?;
        let (result_height, status_height) = panel.animated_heights(heights);
        let overflow = (body.total - result_height).max(0.);
        let fades = self.advance_fades(panel, overflow);
        self.layout = Layout {
            heights: (result_height, status_height),
            target_height: chrome + heights.0 + heights.1,
            menu_scroll: None,
            fading: self.fades.iter().any(|fade| fade.start.is_some()),
            overflow,
            original_overflow: (source_height - 110.).max(0.),
            ..Layout::default()
        };
        Ok(Geometry {
            width: limits.0,
            height: chrome + result_height + status_height,
            result_y,
            fades,
        })
    }
}
impl Paint<'_> {
    fn summary(&self, locale: &LocaleService, source: &str, target: &str) -> Result<String> {
        let mut summary = format!("{source} → {target}");
        if let Some(result) = &self.panel.answer {
            summary = if let Some(c) = &result.conversion {
                format!("{} → {}", c.source, c.target)
            } else if result.summary {
                let mut title = locale.get("translation.summary");
                if result.target != "auto" {
                    write!(title, " · {}", language(&result.target, locale))?;
                }
                title
            } else {
                format!(
                    "{} → {}",
                    language(&result.source, locale),
                    language(&result.target, locale)
                )
            };
        }
        Ok(summary)
    }
    fn chevron_open(&self, hit: Hit) -> f64 {
        let amount = self.panel.interaction.chevron(hit);
        if amount <= 0.0
            && !self.panel.interaction.running()
            && self.panel.menu.is_some_and(|(side, _)| side == hit)
        {
            1.0
        } else {
            amount
        }
    }

    fn close_button(&mut self, panel_width: f64) {
        let close_rect = [panel_width - 72., 44., 28., 28.];
        self.layout.hits.push((Hit::Close, close_rect));
        let hover = self.panel.interaction.hover(Hit::Close);
        let focus = self.panel.interaction.focus(Hit::Close);
        let transform = self.panel.interaction.button(Hit::Close, 0.94);
        let scale = transform.scale;
        let overlay = (hover * (18.0 / 255.0)).max(focus * (24.0 / 255.0));
        if overlay > 0.0 {
            self.target.opacity = overlay;
            self.fill(transform.rect(close_rect), transform.radius(8.0), WHITE);
            self.target.opacity = 1.0;
        }
        let (cx, cy) = transform.point((panel_width - 58., 58.));
        let half = 5.0 * scale;
        let ink = tint(BUTTON, WHITE, focus);
        self.stroke_segments(
            &[
                ((cx - half, cy - half), (cx + half, cy + half)),
                ((cx - half, cy + half), (cx + half, cy - half)),
            ],
            2.5 * scale,
            ink,
        );
    }

    fn selection_chip(&mut self, chip_width: f64, locale: &LocaleService) -> Result<()> {
        let open_w = (chip_width - 88. - 28.).max(16.);
        let open_rect = [44., 44., open_w, 28.];
        self.layout.hits.push((Hit::Open, open_rect));
        let hover = self.panel.interaction.hover(Hit::Open);
        let focus = self.panel.interaction.focus(Hit::Open);
        let transform = self.panel.interaction.button(Hit::Open, 0.96);
        let overlay = (hover * (18.0 / 255.0)).max(focus * (24.0 / 255.0));
        if overlay > 0.0 {
            self.target.opacity = overlay;
            self.fill(transform.rect(open_rect), transform.radius(14.0), WHITE);
            self.target.opacity = 1.0;
        }
        let name = locale.get("translation.translate");
        let bold = action_bold(&name);
        let font = if bold {
            &mut *self.bold
        } else {
            &mut *self.medium
        };
        let advance = font.label(&name, 13.)?.advance / self.target.scale;
        let text_x = 44. + ((open_w - advance) * 0.5).max(0.);
        self.clipped_text(
            transform.rect(open_rect),
            (&name, transform.point((text_x, 58.))),
            (13., BUTTON, bold),
        )?;
        self.close_button(chip_width);
        Ok(())
    }

    fn header(&mut self, panel_width: f64, summary: &str) -> Result<()> {
        let width = panel_width - 88.;
        self.text(summary, (44., 58.), (13., MUTED, false))?;
        self.layout
            .hits
            .push((Hit::Drag, [44., 44., width - 28., 28.]));
        self.close_button(panel_width);
        Ok(())
    }
    fn clipped_text(
        &mut self,
        rect: Rect,
        (text, pos): (&str, (f64, f64)),
        style: (f32, Color, bool),
    ) -> Result<()> {
        let previous_clip = self.target.clip;
        self.target.clip = intersect_clip(previous_clip, pixel_clip(rect, self.target.scale));
        let result = self.text(text, pos, style);
        self.target.clip = previous_clip;
        result
    }

    fn combo_surface(&mut self, rect: Rect, radius: f64, (hover, focus, open): (f64, f64, f64)) {
        let base = tint([25, 25, 28], [36, 36, 36], open.max(focus));
        let surface = tint(base, WHITE, hover * (12.0 / 255.0));
        self.fill(rect, radius, surface);
        self.lift_rounded_alpha(rect, radius);
        let rim = if self.panel.input.currencies.is_some() {
            1.0
        } else {
            focus.max(open).max(hover * 0.45)
        };
        if rim > 0.0 {
            self.stroke_rounded_border(
                rect,
                radius,
                RimStyle {
                    color: WHITE,
                    alphas: (0.22 * rim, 0.086 * rim, 0.05 * rim),
                    width: 1.0,
                },
            );
        }
    }

    fn combo_chevron(&mut self, (cx, cy): (f64, f64), (open, scale): (f64, f64), highlight: f64) {
        let (sin, cos) = (std::f64::consts::PI * open).sin_cos();
        let corner = |u: f64, v: f64| {
            let (u, v) = (u * scale, v * scale);
            (cx + u * cos - v * sin, cy + u * sin + v * cos)
        };
        let ink = tint([200, 210, 220], WHITE, highlight);
        self.stroke_segments(
            &[
                (corner(-4., -2.), corner(0., 2.)),
                (corner(0., 2.), corner(4., -2.)),
            ],
            2.5 * scale,
            ink,
        );
    }

    fn field(&mut self, hit: Hit, (x, field): (f64, f64), label: &str) -> Result<()> {
        let rect = [x, 94., field, 44.];
        self.layout.hits.push((hit, rect));
        let hover = self.panel.interaction.hover(hit);
        let focus = self.panel.interaction.focus(hit);
        let open = self.chevron_open(hit);
        let transform = self.panel.interaction.button(hit, 0.976);
        let scale = transform.scale;
        let box_rect = transform.rect(rect);
        self.combo_surface(box_rect, transform.radius(12.0), (hover, focus, open));
        self.clipped_text(
            [x + 14., 94., (field - 38.).max(0.), 44.],
            (label, transform.point((x + 14., 116.))),
            (12., CONTROL, true),
        )?;
        self.combo_chevron(
            transform.point((x + field - 19., 115.5)),
            (open, scale),
            hover.max(open).max(focus),
        );
        Ok(())
    }

    fn swap_backdrop(&mut self, pill: Rect, radius: f64, (hover, focus): (f64, f64)) {
        let glow = (hover * (18.0 / 255.0)).max(focus * (24.0 / 255.0));
        if glow <= 0.0 {
            return;
        }
        let active = hover.max(focus);
        self.target.opacity = glow;
        self.fill(pill, radius, WHITE);
        self.target.opacity = 1.0;
        self.stroke_rounded_border(
            pill,
            radius,
            RimStyle {
                color: WHITE,
                alphas: (0.16 * active, 0.07 * active, 0.02 * active),
                width: 1.0,
            },
        );
    }

    fn swap_button(&mut self, mid: f64) {
        let rect = [mid - 14., 98., 28., 28.];
        self.layout.hits.push((Hit::Swap, rect));
        let hover = self.panel.interaction.hover(Hit::Swap);
        let focus = self.panel.interaction.focus(Hit::Swap);
        let transform = self.panel.interaction.button(Hit::Swap, 0.92);
        let scale = transform.scale;
        self.swap_backdrop(transform.rect(rect), transform.radius(8.0), (hover, focus));
        let (sin, cos) = self.panel.interaction.swap_angle().sin_cos();
        let pt = |u: f64, v: f64| {
            let (u, v) = (u * scale, v * scale);
            transform.point((mid + u * cos - v * sin, 112.0 + u * sin + v * cos))
        };
        let highlight = hover
            .max(focus)
            .max(f64::from(self.panel.interaction.swapping()));
        let ink = tint(MUTED, BUTTON, highlight);
        self.stroke_segments(
            &[
                (pt(-6., 0.), pt(6., 0.)),
                (pt(1., -5.), pt(6., 0.)),
                (pt(6., 0.), pt(1., 5.)),
            ],
            2.5 * scale,
            ink,
        );
    }

    fn fields(
        &mut self,
        panel_width: f64,
        locale: &LocaleService,
        (source, target): (String, String),
    ) -> Result<()> {
        let width = panel_width - 88.;
        let currencies = self.panel.input.currencies.as_ref();
        let field = (width - 28.) / 2.;
        for (hit, x, mut label) in [
            (Hit::Source, 44., source),
            (Hit::Target, 72. + field, target),
        ] {
            if let Some((from, to)) = currencies {
                label = if hit == Hit::Source {
                    from.clone()
                } else {
                    to.clone()
                };
                if label.is_empty() {
                    label = locale.get(if hit == Hit::Source {
                        "translation.currencyChooseSource"
                    } else {
                        "translation.currencyChoose"
                    });
                }
            }
            self.field(hit, (x, field), &label)?;
        }
        self.swap_button(panel_width * 0.5);
        Ok(())
    }

    fn currency(&mut self, width: f64, locale: &LocaleService) -> Result<()> {
        if self.panel.input.currencies.is_none() {
            return Ok(());
        }
        self.layout
            .hits
            .push((Hit::Number, [44., 146., width, 24.]));
        let hover = self
            .panel
            .interaction
            .hover(Hit::Number)
            .max(self.panel.interaction.focus(Hit::Number));
        let transform = self.panel.interaction.button(Hit::Number, 0.94);
        let scale = transform.scale;
        let ink = tint(CONTROL, BUTTON, hover);
        let radius = transform.radius(4.0);
        let bounds = transform.rect([44., 148., 16., 16.]);
        let [x, y, w, h] = bounds;
        self.fill(bounds, radius, ink);
        self.fill(
            [x + 2., y + 2., w - 4., h - 4.],
            radius - 2.,
            tint([20; 3], [32; 3], hover),
        );
        if self.panel.number_only {
            let pt = |x: f64, y: f64| {
                transform.point((52.0 + (x - 52.0) * scale, 156.0 + (y - 156.0) * scale))
            };
            self.stroke_segments(
                &[
                    (pt(47., 156.), pt(51., 160.)),
                    (pt(51., 160.), pt(57., 152.)),
                ],
                2.5 * scale,
                BUTTON,
            );
        }
        self.text(
            &locale.get("translation.currencyNumberOnly"),
            (68., 156.),
            (12., ink, false),
        )
    }

    fn original_chevron(&mut self, center: f64, ink: Color) {
        let turn = spline(
            (self.panel.expand_time / 0.18).min(1.),
            (0.23, 1.),
            (0.32, 1.),
        );
        let angle = if self.panel.original {
            turn - 1.
        } else {
            -turn
        } * std::f64::consts::FRAC_PI_2;
        let (sin, cos) = angle.sin_cos();
        let rotate = |x: f64, y: f64| (51. + cos * x - sin * y, center + sin * x + cos * y);
        self.stroke_segments(
            &[
                (rotate(-5., -3.), rotate(0., 2.)),
                (rotate(0., 2.), rotate(5., -3.)),
            ],
            2.5,
            ink,
        );
    }

    fn original(&mut self, width: f64, locale: &LocaleService, body: &Body<'_>) -> Result<()> {
        let expander = body.expander;
        for (i, line) in body.badge.iter().rev().enumerate() {
            self.text(
                line,
                (44., expander - 15. - layout_count(i) * line_height(12.)),
                (12., [223, 195, 138], false),
            )?;
        }
        let center = expander + 13.;
        self.layout
            .hits
            .push((Hit::Original, [44., expander, width, 26.]));
        let active = self
            .panel
            .interaction
            .hover(Hit::Original)
            .max(self.panel.interaction.focus(Hit::Original));
        let ink = tint(MUTED, BUTTON, active);
        self.original_chevron(center, ink);
        self.text(
            &locale.get("translation.original"),
            (66., center),
            (12., ink, false),
        )?;
        if self.panel.original {
            self.source_text(width, expander, &body.original)?;
        }
        Ok(())
    }
    fn draw_source_lines(&mut self, expander: f64, reveal: f64, original: &[&str]) -> Result<()> {
        let scroll = self
            .panel
            .original_scroll
            .min(self.layout.original_overflow);
        let origin = self.panel.input.text.as_ptr() as usize;
        for (idx, line) in original.iter().enumerate() {
            let y =
                expander + 40. + (1. - reveal) * 4. + layout_count(idx) * line_height(13.) - scroll;
            if y > expander + 150. || y < expander + 16. || line.is_empty() {
                continue;
            }
            let start = (line.as_ptr() as usize).saturating_sub(origin);
            let label =
                self.text_cache
                    .original_label(self.medium, line, (start, start + line.len()))?;
            self.target.draw_label(
                label,
                (44. + label.advance / (2. * self.target.scale), y),
                MUTED,
            )?;
        }
        Ok(())
    }
    fn source_text(&mut self, width: f64, expander: f64, original: &[&str]) -> Result<()> {
        let clip = self.target.clip;
        self.target.clip = pixel_clip([44., expander + 26., width, 110.], self.target.scale);
        let reveal_progress = spline(
            (self.panel.expand_time / 0.26).min(1.),
            (0.23, 1.),
            (0.32, 1.),
        );
        self.target.opacity = reveal_progress;
        self.draw_source_lines(expander, reveal_progress, original)?;
        self.layout.original_scroll = self.scrollbar(
            (Hit::OriginalScroll, true),
            [44.0, expander + 26.0, width, 110.0],
            (
                self.panel.original_scroll,
                self.layout.original_overflow,
                110.0,
            ),
        );
        self.target.opacity = 1.;
        self.target.clip = clip;
        Ok(())
    }
    fn shimmer(&mut self, status: &[String]) -> Result<()> {
        let start = pixel_bound((88. * self.target.scale).round());
        let mut extent = 0_f64;
        for line in status {
            extent = extent.max(self.medium.label(line, 12.)?.advance);
        }
        let center = 2. * (self.panel.loading_time / 1.6).fract() - 0.5;
        let mask = self.target.clip;
        for x in start..(start + pixel_bound(extent.ceil())).min(mask.right) {
            let distance = (f64::from(x - start) / extent - center).abs();
            let shine = (1. - distance / 0.35).max(0.);
            let alpha = (186. + 69. * shine) / 255.;
            for y in mask.top..mask.bottom {
                if let Some(pixel) = self.target.image.get_pixel_mut_checked(x, y) {
                    let coverage = (f64::from(pixel[2]) - 8.).max(0.) / 178.;
                    for (channel, ink) in [245., 247., 250.].into_iter().enumerate() {
                        pixel[channel] = byte(8. + coverage * (ink - 8.) * alpha).min(pixel[3]);
                    }
                }
            }
        }
        Ok(())
    }
    fn status(
        &mut self,
        (sy, width, status_height): (f64, f64, f64),
        body: &Body<'_>,
    ) -> Result<()> {
        let status = &body.status;
        let status_h = body.status_h;
        if status_height > 0. {
            let clip = self.target.clip;
            self.target.clip = pixel_clip([44., sy, width, status_height], self.target.scale);
            if self.panel.activity.busy {
                self.orb(sy + 10.)?;
            }
            for (i, line) in status.iter().enumerate() {
                let y = sy
                    + 5.
                    + status_h / 2.
                    + (layout_count(i) - (layout_count(status.len()) - 1.) / 2.) * line_height(12.);
                self.text(
                    line,
                    (if self.panel.activity.busy { 88. } else { 44. }, y),
                    (12., MUTED, false),
                )?;
            }
            if self.panel.activity.busy && self.panel.loading_time > 0. {
                self.shimmer(status)?;
            }
            self.target.clip = clip;
        }
        Ok(())
    }
    fn draw_menu_pill(
        &mut self,
        surface: MenuSurfaceMotionState,
        (base_x, origin, row_w): (f64, (f64, f64), f64),
        (first, count, index): (usize, usize, usize),
    ) {
        let (pill_top, width_scale, height_scale) = self.panel.interaction.menu_pill(index);
        let pill_w = row_w * width_scale;
        let pill_h = MENU_ROW_HEIGHT * height_scale;
        let pill_rect = project_menu(
            surface,
            origin,
            [
                base_x + 3. + (row_w - pill_w) * 0.5,
                143. + pill_top - layout_count(first) * MENU_ROW_HEIGHT,
                pill_w,
                pill_h,
            ],
        );
        let viewport = project_menu(
            surface,
            origin,
            [
                base_x + 3.,
                143.,
                row_w,
                layout_count(count) * MENU_ROW_HEIGHT,
            ],
        );
        let prev = self.target.clip;
        self.target.clip = intersect_clip(prev, pixel_clip(viewport, self.target.scale));
        let radius = 8. * surface.scale_x.min(surface.scale_y);
        self.fill(pill_rect, radius, [56; 3]);
        self.target.clip = prev;
    }

    fn menu_row_item(&mut self, name: &str, rect: Rect, (sx, active): (f64, bool)) -> Result<()> {
        let ink = if active { WHITE } else { CONTROL };
        let inset = 9. * sx;
        self.clipped_text(
            [
                rect[0] + inset,
                rect[1],
                (rect[2] - inset * 2.).max(0.),
                rect[3],
            ],
            (name, (rect[0] + inset, rect[1] + rect[3] * 0.5)),
            (12., ink, true),
        )
    }

    fn menu_rows(
        &mut self,
        items: &[(String, String)],
        (base_x, field, surface): (f64, f64, MenuSurfaceMotionState),
        (first, count, index, interactive): (usize, usize, usize, bool),
    ) -> Result<()> {
        let origin = (base_x + field * 0.5, 140.);
        let row_w = field - if items.len() > count { 18. } else { 6. };
        let visible = self.target.opacity > 1e-3;
        if visible {
            self.draw_menu_pill(surface, (base_x, origin, row_w), (first, count, index));
        }
        let active_row = match self.panel.hover {
            Some(Hit::Choice(i)) if interactive => i,
            _ => index,
        };
        for (i, (_, name)) in items.iter().enumerate().skip(first).take(count) {
            let y = 143. + layout_count(i - first) * MENU_ROW_HEIGHT;
            let rect = project_menu(surface, origin, [base_x + 3., y, row_w, MENU_ROW_HEIGHT]);
            if interactive {
                self.layout.hits.push((Hit::Choice(i), rect));
            }
            if visible {
                self.menu_row_item(name, rect, (surface.scale_x, i == active_row))?;
            }
        }
        Ok(())
    }

    fn menu_scrollbar(
        &mut self,
        (x, y_top, field, height): (f64, f64, f64, f64),
        (first, count, total): (usize, usize, usize),
        interactive: bool,
    ) {
        if total <= count {
            return;
        }
        let max_first = total - count;
        let bar = self.scrollbar(
            (Hit::MenuScroll, interactive),
            [x, y_top, field, height],
            (
                layout_count(first),
                layout_count(max_first),
                layout_count(count),
            ),
        );
        if let Some((track, thumb)) = bar {
            self.layout.menu_scroll = Some((track, thumb, max_first));
        }
    }

    fn scrollbar(
        &mut self,
        (hit, interactive): (Hit, bool),
        [x, y, width, height]: Rect,
        (offset, limit, page): (f64, f64, f64),
    ) -> Option<(Rect, Rect)> {
        if limit <= 0.0 || height <= 12.0 {
            return None;
        }
        let track_h = height - 12.0;
        let track = [x + width - 9.0, y + 6.0, 5.0, track_h];
        let min_thumb = 20.0_f64.min(track_h * 0.5);
        let thumb_h = (track_h * page / (page + limit))
            .max(min_thumb)
            .min(track_h);
        let ratio = (offset / limit).clamp(0.0, 1.0);
        let thumb = [
            track[0],
            track[1] + (track_h - thumb_h) * ratio,
            5.0,
            thumb_h,
        ];
        let tint_level = if self.panel.pressed == Some(hit) {
            [178; 3]
        } else if self.panel.hover == Some(hit) {
            [142; 3]
        } else {
            [102; 3]
        };
        self.fill(thumb, 2.5, tint_level);
        if !interactive {
            return None;
        }
        self.layout
            .hits
            .push((hit, [x + width - 14.0, y + 3.0, 12.0, height - 6.0]));
        Some((track, thumb))
    }

    fn menu_frame(&mut self, box_rect: Rect, opacity: f64) {
        self.target.opacity = opacity;
        self.fill(box_rect, 12., [30; 3]);
        self.lift_rounded_alpha(box_rect, 12.);
        self.stroke_rounded_border(
            box_rect,
            12.,
            RimStyle {
                color: WHITE,
                alphas: (0.22, 0.086, 0.05),
                width: 1.0,
            },
        );
    }

    fn menu(&mut self, locale: &LocaleService, field: f64, max_height: f64) -> Result<()> {
        let Some((hit, index, interactive)) = active_menu(self.panel) else {
            return Ok(());
        };
        let mut surface = self.panel.interaction.menu_surface(hit, interactive);
        let opacity = surface.opacity.clamp(0.0, 1.0);
        if opacity <= 1e-3 && !interactive {
            return Ok(());
        }
        let items = choices(hit, self.panel.input.currencies.is_some(), locale);
        let count = dropdown_rows(items.len(), max_height);
        let first = self
            .panel
            .menu_scroll
            .min(items.len().saturating_sub(count));
        let base_x = if hit == Hit::Source { 44. } else { 72. + field };
        let base_h = layout_count(count) * MENU_ROW_HEIGHT + 6.;
        let origin = (base_x + field * 0.5, 140.);
        let liquid = self.panel.interaction.menu.liquid;
        if liquid {
            surface.scale_x = 1.;
            surface.scale_y = crate::motion::mix(44. / base_h, 1., opacity);
            surface.y = (94. - origin.1) * (1. - opacity);
        }
        let rect = project_menu(surface, origin, [base_x, 140., field, base_h]);
        let saved = self.target.clip;
        if liquid {
            crate::glass::inline_menu(&mut self.target, rect, 12.)?;
            self.target.clip = crate::tray_view::clip_subrect(&self.target, rect);
            self.target.opacity = opacity;
        } else if opacity > 1e-3 {
            self.menu_frame(rect, opacity);
        } else {
            self.target.opacity = 0.0;
        }
        let res = self.menu_rows(
            &items,
            (base_x, field, surface),
            (first, count, index, interactive),
        );
        self.menu_scrollbar(
            (rect[0], rect[1], rect[2], rect[3]),
            (first, count, items.len()),
            interactive,
        );
        self.target.opacity = 1.0;
        self.target.clip = saved;
        res
    }
}

fn project_menu(surface: MenuSurfaceMotionState, (ox, oy): (f64, f64), [x, y, w, h]: Rect) -> Rect {
    [
        ox + (x - ox) * surface.scale_x + surface.x,
        oy + (y - oy) * surface.scale_y + surface.y,
        w * surface.scale_x,
        h * surface.scale_y,
    ]
}

fn active_menu(panel: &Panel) -> Option<(Hit, usize, bool)> {
    if let Some((hit, index)) = panel.menu {
        Some((hit, index, true))
    } else if let Some((hit, index)) = panel.last_menu
        && panel.interaction.menu(hit) > 1e-3
    {
        Some((hit, index, false))
    } else {
        None
    }
}

pub fn dropdown_rows(total: usize, max_height: f64) -> usize {
    let max_rows = pixel_bound(((max_height - 172.) / 30.).floor().clamp(1., 8.)) as usize;
    total.clamp(1, max_rows)
}
impl Paint<'_> {
    fn content(
        &mut self,
        area: &Geometry,
        body: &Body<'_>,
        actions: Vec<ActionButton>,
    ) -> Result<()> {
        let width = area.width - 88.;
        let (result_height, status_height) = self.layout.heights;
        let output = [44., area.result_y, width, result_height];
        self.layout.hits.push((Hit::Output, output));
        self.result(&body.lines, output, (body.size, area.fades))?;
        let sy = area.result_y + result_height;
        self.status((sy, width, status_height), body)?;
        for button in actions {
            let rect = [
                button.x,
                sy + status_height + 12. + button.row,
                button.width,
                34.,
            ];
            self.button(button.hit, rect, (&button.name, button.enabled))?;
        }
        Ok(())
    }
}

fn menu_surface_height(panel: &Panel, locale: &LocaleService, limits: (f64, f64)) -> f64 {
    let Some((hit, _, _)) = active_menu(panel) else {
        return 0.0;
    };
    let items = choices(hit, panel.input.currencies.is_some(), locale);
    let rows = dropdown_rows(items.len(), limits.1);
    140. + layout_count(rows) * 30. + 6. + 26.
}

impl View {
    fn caret_column_x(
        &mut self,
        (line, start): (&str, usize),
        (caret, size): (usize, f32),
        column: &mut Option<f64>,
    ) -> Result<f64> {
        if let Some(x) = *column {
            return Ok(x);
        }
        let positions = clusters(&mut self.bold, line, size, (0.0, start))?;
        let x = positions
            .iter()
            .min_by_key(|p| p.0.abs_diff(caret))
            .map_or(0.0, |p| p.1);
        *column = Some(x);
        Ok(x)
    }

    fn caret_at_x(&mut self, (line, start): (&str, usize), size: f32, x: f64) -> Result<usize> {
        let positions = clusters(&mut self.bold, line, size, (0.0, start))?;
        Ok(positions
            .iter()
            .min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs()))
            .map_or(start, |p| p.0))
    }

    pub fn vertical_caret(
        &mut self,
        panel: &Panel,
        (caret, down, page): (usize, bool, bool),
        column: &mut Option<f64>,
    ) -> Result<usize> {
        let size = panel.output_size();
        let current = self.layout.row_at(caret);
        let Some(range) = self.layout.rows.get(current).cloned() else {
            return Ok(caret);
        };
        let start = range.start;
        let Some(line) = panel.output.get(range) else {
            return Ok(caret);
        };
        let x = self.caret_column_x((line, start), (caret, size), column)?;
        let jump = if page {
            (pixel_bound((self.layout.heights.0 / line_height(size)).floor()) as usize).max(1)
        } else {
            1
        };
        let next = if down {
            (current + jump).min(self.layout.rows.len() - 1)
        } else {
            current.saturating_sub(jump)
        };
        if next == current {
            return Ok(if down { panel.output.len() } else { 0 });
        }
        let range = self.layout.rows[next].clone();
        let start = range.start;
        let Some(line) = panel.output.get(range) else {
            return Ok(caret);
        };
        self.caret_at_x((line, start), size, x)
    }

    pub fn measure_targets(
        &mut self,
        panel: &Panel,
        locale: &LocaleService,
        limits: (f64, f64),
    ) -> Result<(f64, f64)> {
        if panel.is_compact() {
            return Ok((0., 0.));
        }
        let panel_width = limits.0.min(536.);
        let width = panel_width - 88.;
        let body = self.body(panel, locale, width)?;
        let (_, row) = self.actions(panel, locale, panel_width)?;
        let result_y = body.expander + 22. + line_height(12.) + body.source_height.min(110.);
        let chrome = result_y + 12. + row + 42. + 44.;
        let (max_height, _) = vnotch_core::platform::compute_translation_viewport_height(
            limits.1,
            chrome + body.status_h,
            260.,
        )?;
        Ok((body.total.min(max_height), body.status_h))
    }

    fn paint_for<'a>(&'a mut self, panel: &'a Panel, (w, h): (f64, f64)) -> Paint<'a> {
        Paint {
            target: Target {
                clip: pixel_clip([0., 0., w, h], self.scale),
                image: &mut self.image,
                origin: (0., 0.),
                scale: self.scale,
                opacity: 1.,
            },
            medium: &mut self.medium,
            bold: &mut self.bold,
            text_cache: &mut self.text_cache,
            layout: &mut self.layout,
            panel,
        }
    }

    fn draw_compact(
        &mut self,
        panel: &Panel,
        (data, locale): (&vnotch_core::settings::NotchSettings, &LocaleService),
        limits: (f64, f64),
    ) -> Result<()> {
        let chip_width = limits.0.min(182.);
        let chip_height = 116.;
        self.layout = Layout {
            target_height: chip_height,
            ..Layout::default()
        };
        self.background((chip_width, chip_height, chip_height), data.enable_shadow);
        self.paint_for(panel, (chip_width, chip_height))
            .selection_chip(chip_width, locale)
    }

    pub fn draw(
        &mut self,
        panel: &Panel,
        (data, locale): (&vnotch_core::settings::NotchSettings, &LocaleService),
        limits: (f64, f64),
    ) -> Result<()> {
        if panel.is_compact() {
            return self.draw_compact(panel, (data, locale), limits);
        }
        let panel_width = limits.0.min(536.);
        let width = panel_width - 88.;
        let mut body = self.body(panel, locale, width)?;
        let (actions, row) = self.actions(panel, locale, panel_width)?;
        let area = self.geometry(panel, &mut body, ((panel_width, limits.1), row))?;
        let menu_h = menu_surface_height(panel, locale, limits);
        let surface_height = area.height.max(menu_h);
        self.layout.target_height = self.layout.target_height.max(menu_h);
        self.background(
            (panel_width, area.height, surface_height),
            data.enable_shadow,
        );
        self.text_cache.sync_output_labels(&panel.output, body.size);
        let mut paint = self.paint_for(panel, (panel_width, surface_height));
        let source = language(&data.translation_source_language, locale);
        let target_lang = language(&data.translation_target_language, locale);
        let summary = paint.summary(locale, &source, &target_lang)?;
        paint.header(panel_width, &summary)?;
        paint.fields(panel_width, locale, (source, target_lang))?;
        paint.currency(width, locale)?;
        paint.original(width, locale, &body)?;
        paint.content(&area, &body, actions)?;
        paint.menu(locale, (width - 28.) / 2., limits.1)
    }
}

impl Paint<'_> {
    fn orb(&mut self, y: f64) -> Result<()> {
        let mut dots = [OrbDot::default(); 208];
        let count = orb_write_frame(
            OrbFrameKind::ThinkingSolving,
            34.,
            self.panel.loading_time,
            &mut dots,
        )?;
        for dot in &dots[..count] {
            let radius = dot.radius * 1.6;
            self.target.opacity = (dot.alpha * 15.).round() / 15.;
            self.fill(
                [
                    44. + dot.x - radius,
                    y + dot.y - radius,
                    radius * 2.,
                    radius * 2.,
                ],
                radius,
                [byte((1. - dot.ink) * 255.); 3],
            );
        }
        self.target.opacity = 1.;
        Ok(())
    }
}
