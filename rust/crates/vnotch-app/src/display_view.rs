use crate::Result;
use crate::canvas::{Canvas, Color, Rect, Target, WHITE, tint};
use crate::clock::Clip;
use crate::display::{Action, Menu};
use crate::menu_motion::{
    Highlight, HoverMap, PanelHeight, PressState, Tween, draw_curved_rim, draw_glass_pill,
    with_button,
};
use crate::motion::SoftSpring;
use crate::power_view::{LEFT, TOP, divider, shell};
use crate::settings_editor::SWATCHES;
use crate::text::{Font, Weight};
use image::{GrayImage, Luma, RgbaImage};
use vnotch_core::foundation::math::{
    MotionMode, NavHoverSpringState, NavHoverStepInput, elastic_slider_overscroll, step_nav_hover,
};
use vnotch_core::i18n::LocaleService;
use vnotch_core::platform::round_to_i32_ties_even as round;

pub const WIDTH: f64 = 296.0;
const LINE: f64 = 13.126_667;
const SMALL: f64 = 11.933_333;
const SECONDARY: Color = [178; 3];
const INK: Color = [34, 37, 45];
const FIRST: f64 = 105.513_333;
const BASE: f64 = 305.64;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hover_over_a_time_box_does_not_start_an_edit() -> Result<()> {
        let mut view = View::new(96)?;
        let menu = Menu::sample("Custom");
        view.set_pointer_hover(Some(Action::Hour(1)));
        view.draw(&menu, &LocaleService::new(&[]), "default")?;
        assert_eq!(view.controls.hour_hover[1].value(), 1.0);
        assert_eq!(view.controls.hour_focus[1].value(), 0.0);
        Ok(())
    }

    #[test]
    fn pointer_highlight_and_time_focus_can_coexist() -> Result<()> {
        let mut view = View::new(96)?;
        let mut menu = Menu::sample("Custom");
        menu.focus = Some(Action::Hour(0));
        view.set_pointer_hover(Some(Action::Apply));
        view.draw(&menu, &LocaleService::new(&[]), "default")?;
        assert_eq!(view.controls.hour_focus[0].value(), 1.0);
        assert_eq!(view.controls.hover.value(Action::Apply), 1.0);
        Ok(())
    }

    #[test]
    fn reversing_schedule_and_hours_preserves_position_and_bounds() -> Result<()> {
        let mut schedule = Schedule::new()?;
        let mut menu = Menu::sample("Manual");
        schedule.measure(&menu, 48.0);
        for frame in 0..200 {
            let action = match frame {
                0 | 120 => Some(Action::Schedule),
                43 | 88 => Some(Action::Solar),
                48 | 115 => Some(Action::Custom),
                _ => None,
            };
            if let Some(action) = action {
                assert!(menu.patch(action).is_some());
                let previous = schedule.outer.height();
                schedule.measure(&menu, 48.0);
                assert!((previous - schedule.outer.height()).abs() < 0.01);
            }
            if frame == 4 {
                assert!((schedule.outer.height() - 106.52294).abs() < 0.001);
                assert!((schedule.thumb() - 13.46076).abs() < 0.001);
                assert!((0.9..1.0).contains(&schedule.segment_opacity()));
            }
            if frame == 46 {
                assert!((schedule.outer.height() - 103.76634).abs() < 0.001);
            }
            schedule.advance_reduced(1.0 / 60.0, false);
            schedule.measure(&menu, 48.0);
            assert!((0.0..=161.061).contains(&schedule.envelope));
        }
        assert!(!schedule.moving());
        assert_eq!(schedule.outer.height(), 0.0);
        assert!((schedule.segment_opacity() - 0.32).abs() < 0.001);
        Ok(())
    }

    #[test]
    fn layout_and_input_follow_wrapped_labels_and_clipping() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut view = View::new(120)?;
        let menu = Menu::sample("Custom");
        view.draw(&menu, &locale, "default")?;
        assert_eq!(view.image.dimensions(), (430, 639));
        assert_eq!(view.hit(&menu, (110.0, 360.0)), Some(Action::Hour(0)));
        locale.set_language("vi");
        view.draw(&menu, &locale, "default")?;
        for _ in 0..150 {
            view.advance(0.016);
        }
        view.draw(&menu, &locale, "default")?;
        assert_eq!(view.image.dimensions(), (430, 649));
        let off = Menu::sample("Off");
        view.draw(&off, &locale, "default")?;
        assert_eq!(view.hit(&off, (110.0, 360.0)), None);
        assert_eq!(view.hit(&off, (110.0, 215.0)), None);
        Ok(())
    }

    #[test]
    fn slider_overscroll_stretches_and_settles_to_idle() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut view = View::new(120)?;
        let menu = Menu::sample("Custom");
        view.draw(&menu, &locale, "default")?;
        assert!(!view.moving());
        view.drag_slider(Action::Brightness, 60.0, 1);
        let stretched = view.controls.sliders[0].track_rect(56.0);
        assert!(stretched[2] > 260.0 && stretched[3] < 28.0);
        assert!((stretched[0] - 18.0).abs() < 1e-6);
        view.release_slider(Action::Brightness);
        assert!(view.moving());
        for _ in 0..30 {
            view.advance(1.0 / 60.0);
        }
        let settled = view.controls.sliders[0].track_rect(56.0);
        assert!((settled[2] - 260.0).abs() < 1e-4 && (settled[3] - 28.0).abs() < 1e-4);
        assert!(!view.moving());
        Ok(())
    }

    #[test]
    fn apply_button_hover_and_press_animate_and_settle() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut view = View::new(120)?;
        let mut menu = Menu::sample("Custom");
        view.draw(&menu, &locale, "default")?;
        menu.focus = Some(Action::Apply);
        view.set_pressed(Some(Action::Apply));
        view.draw(&menu, &locale, "default")?;
        assert!(view.moving());
        view.advance(0.04);
        let (scale, alpha) = view.controls.press.pose(Action::Apply);
        assert!(scale < 1.0 && scale > 0.96 && (alpha - 1.0).abs() < 1e-6);
        view.set_pressed(None);
        menu.focus = None;
        view.draw(&menu, &locale, "default")?;
        for _ in 0..25 {
            view.advance(1.0 / 60.0);
        }
        assert!(!view.moving());
        assert_eq!(view.controls.press.pose(Action::Apply), (1.0, 1.0));
        Ok(())
    }

    #[test]
    fn reduced_motion_snaps_schedule_and_slider_animations() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut view = View::new(120)?;
        let mut menu = Menu::sample("Manual");
        view.draw(&menu, &locale, "default")?;
        menu.patch(Action::Schedule);
        menu.brightness = Some(90);
        view.drag_slider(Action::Brightness, 60.0, 1);
        view.release_slider(Action::Brightness);
        view.draw(&menu, &locale, "default")?;
        assert!(view.moving());
        view.advance_with_reduced(0.016, true);
        assert!(!view.moving());
        let settled = view.controls.sliders[0].track_rect(56.0);
        assert!((settled[2] - 260.0).abs() < 1e-6);
        assert!((view.schedule.thumb() - 14.0).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn schedule_and_custom_tweens_animate_and_reduced_overscroll_stays_unscaled() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut view = View::new(120)?;
        let mut menu = Menu::sample("Manual");
        view.draw(&menu, &locale, "default")?;
        menu.patch(Action::Schedule);
        view.draw(&menu, &locale, "default")?;
        view.advance(0.09);
        let mid_sched = view.controls.schedule_on.value();
        assert!(mid_sched > 0.0 && mid_sched < 1.0);
        menu.patch(Action::Solar);
        view.draw(&menu, &locale, "default")?;
        view.advance(0.09);
        let mid_custom = view.controls.custom_on.value();
        assert!(mid_custom > 0.0 && mid_custom < 1.0);
        view.set_reduced(true);
        view.drag_slider(Action::Brightness, 60.0, 1);
        let rect = view.controls.sliders[0].track_rect(56.0);
        assert!((rect[2] - 260.0).abs() < 1e-6 && (rect[3] - 28.0).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn hour_input_separates_hover_focus_and_blinks_caret_at_530ms() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut view = View::new(120)?;
        let mut menu = Menu::sample("Custom");
        view.draw(&menu, &locale, "default")?;
        view.set_pointer_hover(Some(Action::Hour(1)));
        menu.focus = Some(Action::Hour(0));
        view.hour_field.place(&menu.hours[0], (5, 0.0), false);
        view.draw(&menu, &locale, "default")?;
        view.advance(0.20);
        assert!(view.controls.hour_focus[0].value() > 0.9);
        assert!(view.controls.hour_hover[1].value() > 0.9);
        assert!(view.controls.caret_visible);
        assert!(!view.caret_blink_due(0.30, (true, false)));
        assert!(view.caret_blink_due(0.25, (true, false)));
        assert!(!view.controls.caret_visible);
        view.reset_caret();
        assert!(view.controls.caret_visible);
        Ok(())
    }

    #[test]
    fn slider_focus_ring_cubic_easing_and_separate_drag_thumb_scale() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut view = View::new(96)?;
        let mut menu = Menu::sample("Custom");
        view.draw(&menu, &locale, "default")?;
        let unfocused = view.image.clone();
        view.set_keyboard(true);
        menu.focus = Some(Action::Brightness);
        view.draw(&menu, &locale, "default")?;
        assert_ne!(view.image, unfocused);
        view.set_keyboard(false);
        view.drag_slider(Action::Brightness, 0.0, 0);
        view.draw(&menu, &locale, "default")?;
        view.advance(0.080);
        let sx = view.controls.sliders[0].thumb_scale_x.value_cubic();
        let sy = view.controls.sliders[0].thumb_scale_y.value_cubic();
        assert!(sx > sy && sx < 1.18 && sy < 1.16);
        assert!((sx - (1.0 + 0.18 * 0.875)).abs() < 1e-4);
        assert!((sy - (1.0 + 0.16 * 0.875)).abs() < 1e-4);
        view.advance(0.080);
        assert!((view.controls.sliders[0].thumb_scale_x.value_cubic() - 1.18).abs() < 1e-6);
        assert!((view.controls.sliders[0].thumb_scale_y.value_cubic() - 1.16).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn initial_appearance_snap_and_disabled_row_opacity_fades() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut view = View::new(120)?;
        let loading = Menu::sample("Loading");
        view.draw(&loading, &locale, "default")?;
        let mut loaded = Menu::sample("Custom");
        view.snap_initial_appearance(&loaded);
        view.draw(&loaded, &locale, "default")?;
        assert!(!view.moving());
        assert!((view.schedule.thumb() - 14.0).abs() < 1e-6);
        assert!((view.controls.theme_on.value() - 1.0).abs() < 1e-6);
        assert!((view.controls.night_on.value() - 1.0).abs() < 1e-6);
        assert!((view.controls.schedule_on.value() - 1.0).abs() < 1e-6);
        assert!((view.controls.custom_on.value() - 1.0).abs() < 1e-6);
        assert!((view.controls.night_enabled.value() - 1.0).abs() < 1e-6);
        loaded.theme_pending = true;
        view.draw(&loaded, &locale, "default")?;
        assert!(view.moving());
        view.advance(0.070);
        let mid = view.controls.row_enabled[0].value();
        assert!(mid > 0.4 && mid < 1.0);
        view.advance(0.070);
        assert!((view.controls.row_enabled[0].value() - 0.4).abs() < 1e-6);
        loaded.theme_pending = false;
        view.draw(&loaded, &locale, "default")?;
        view.advance_with_reduced(0.040, true);
        let mid_red = view.controls.row_enabled[0].value();
        assert!(mid_red > 0.4 && mid_red < 1.0);
        view.advance_with_reduced(0.040, true);
        assert!((view.controls.row_enabled[0].value() - 1.0).abs() < 1e-6);
        Ok(())
    }
}

struct Reveal {
    state: NavHoverSpringState,
    expanded: bool,
    target: f64,
    running: bool,
}

impl Reveal {
    fn new() -> Self {
        Self {
            state: NavHoverSpringState {
                y: 0.0,
                y_velocity: 0.0,
                opacity: 0.0,
                opacity_velocity: 0.0,
                selected_opacity: 0.0,
                selected_velocity: 0.0,
            },
            expanded: false,
            target: 0.0,
            running: false,
        }
    }

    fn measure(&mut self, content: Option<f64>, animate: bool) {
        let expanded = content.is_some();
        self.target = content.unwrap_or_default();
        self.running |= self.expanded != expanded;
        self.expanded = expanded;
        if !animate || !self.running {
            self.step(0.0, true);
        }
    }

    fn step(&mut self, elapsed_seconds: f64, reduced_motion: bool) {
        self.running = !step_nav_hover(
            &mut self.state,
            NavHoverStepInput {
                target_y: self.target,
                visible: self.expanded,
                selected: false,
                elapsed_seconds,
                reduced_motion,
            },
        );
    }

    fn height(&self) -> f64 {
        self.state.y.max(0.0)
    }

    fn apply(&self, canvas: &mut Canvas<'_>, top: f64) -> Result<()> {
        let target = &mut canvas.target;
        let y = (target.origin.1 + top) * target.scale;
        let bottom = y + self.height() * target.scale;
        target.clip.top = target.clip.top.max(u32::try_from(round(y))?);
        target.clip.bottom = target.clip.bottom.min(u32::try_from(round(bottom))?);
        let progress = self.state.opacity.clamp(0.0, 1.0);
        let (front, back) = crate::motion::liquid_progress(progress);
        let zoom = 0.985 + 0.015 * front;
        target.opacity *= progress;
        target.origin.0 = (target.origin.0 + WIDTH / 2.0) / zoom - WIDTH / 2.0;
        target.origin.1 = (target.origin.1 + top + (1.0 - back) * 7.0) / zoom - top;
        target.scale *= zoom;
        Ok(())
    }
}

struct Schedule {
    outer: Reveal,
    hours: Reveal,
    envelope: f64,
    measured: bool,
    thumb_start: f64,
    opacity_start: f64,
    thumb_elapsed: f64,
    spring: SoftSpring,
}

impl Schedule {
    const DURATION: f64 = 0.220;

    fn new() -> Result<Self> {
        Ok(Self {
            outer: Reveal::new(),
            hours: Reveal::new(),
            envelope: 0.0,
            measured: false,
            thumb_start: 0.0,
            opacity_start: 0.32,
            thumb_elapsed: Self::DURATION,
            spring: SoftSpring::new()?,
        })
    }

    fn thumb(&self) -> f64 {
        let target = 14.0 * f64::from(self.outer.expanded);
        let t = self.spring.ease_out(self.thumb_elapsed / Self::DURATION);
        self.thumb_start + (target - self.thumb_start) * t
    }

    fn segment_opacity(&self) -> f64 {
        let target = if self.outer.expanded { 1.0 } else { 0.32 };
        let fraction = (self.thumb_elapsed / 0.140).min(1.0);
        let fade = crate::motion::spline(fraction, (0.23, 1.0), (0.32, 1.0));
        crate::motion::mix(self.opacity_start, target, fade)
    }

    fn snap(&mut self, menu: &Menu) {
        let scheduled = menu.scheduled();
        self.measured = false;
        self.thumb_start = 14.0 * f64::from(scheduled);
        self.opacity_start = if scheduled { 1.0 } else { 0.32 };
        self.thumb_elapsed = Self::DURATION;
        self.outer.expanded = scheduled;
        self.outer.running = false;
        self.hours.expanded = false;
        self.hours.running = false;
    }

    fn measure(&mut self, menu: &Menu, details: f64) {
        let scheduled = menu.scheduled();
        if self.measured && scheduled != self.outer.expanded {
            self.thumb_start = self.thumb();
            self.opacity_start = self.segment_opacity();
            self.thumb_elapsed = 0.0;
        }
        self.hours.measure(
            menu.custom().then_some(113.06),
            self.measured && scheduled && self.outer.expanded,
        );
        self.outer.measure(
            scheduled.then_some(details + self.hours.height()),
            self.measured,
        );
        self.measured = true;
        let height = self.outer.height();
        let destination = if scheduled {
            details + self.hours.target
        } else {
            0.0
        };
        self.envelope = if self.outer.running || self.hours.running {
            self.envelope.max(height).max(destination)
        } else {
            height
        };
    }

    fn advance_reduced(&mut self, seconds: f64, reduced: bool) {
        if reduced {
            self.thumb_elapsed = Self::DURATION;
            if self.hours.running {
                self.hours.step(0.0, true);
            }
            if self.outer.running {
                self.outer.step(0.0, true);
            }
            return;
        }
        self.thumb_elapsed = (self.thumb_elapsed + seconds).min(Self::DURATION);
        if self.hours.running {
            self.hours.step(seconds, false);
        }
        if self.outer.running {
            self.outer.step(seconds, false);
        }
    }

    fn moving(&self) -> bool {
        self.outer.running || self.hours.running || self.thumb_elapsed < Self::DURATION
    }
}

struct SliderMotion {
    value: Tween,
    hover: Tween,
    thumb_scale_x: Tween,
    thumb_scale_y: Tween,
    thumb_vis: Tween,
    scale_x: f64,
    scale_y: f64,
    anchor_left: bool,
    dragging: bool,
    release_from: (f64, f64),
    release_elapsed: f64,
    spring: SoftSpring,
    initialized: bool,
}

impl SliderMotion {
    const RELEASE: f64 = 0.260;

    fn new() -> Result<Self> {
        Ok(Self {
            value: Tween::new(0.0),
            hover: Tween::new(0.0),
            thumb_scale_x: Tween::new(1.0),
            thumb_scale_y: Tween::new(1.0),
            thumb_vis: Tween::new(0.0),
            scale_x: 1.0,
            scale_y: 1.0,
            anchor_left: true,
            dragging: false,
            release_from: (1.0, 1.0),
            release_elapsed: Self::RELEASE,
            spring: SoftSpring::new()?,
            initialized: false,
        })
    }

    fn sync(&mut self, value: u8, hovered: bool) {
        let target = f64::from(value);
        let show = f64::from(value >= 10);
        if self.initialized {
            if self.dragging {
                self.value.snap(target);
            } else {
                self.value.set_cubic(target, 0.170);
            }
            self.thumb_vis.set_cubic(show, 0.160);
        } else {
            self.initialized = true;
            self.value.snap(target);
            self.thumb_vis.snap(show);
        }
        let (hover_target, scale_x_target, scale_y_target) = if self.dragging {
            (1.0, 1.18, 1.16)
        } else if hovered {
            (0.65, 1.08, 1.08)
        } else {
            (0.0, 1.0, 1.0)
        };
        let hover_dur = if hovered || self.dragging {
            0.160
        } else {
            0.220
        };
        self.hover.set_cubic(hover_target, hover_dur);
        self.thumb_scale_x.set_cubic(scale_x_target, 0.160);
        self.thumb_scale_y.set_cubic(scale_y_target, 0.160);
    }

    fn drag(&mut self, (overflow, dir): (f64, i32), reduced: bool) {
        self.dragging = true;
        self.release_elapsed = Self::RELEASE;
        if dir != 0 {
            let mode = if reduced {
                MotionMode::Reduced
            } else {
                MotionMode::Normal
            };
            let (sx, sy) = elastic_slider_overscroll(overflow, 232.0, mode);
            self.scale_x = sx;
            self.scale_y = sy;
            self.anchor_left = dir > 0;
        } else {
            self.scale_x = 1.0;
            self.scale_y = 1.0;
        }
    }

    fn release(&mut self) {
        if !self.dragging {
            return;
        }
        self.dragging = false;
        if (self.scale_x - 1.0).abs() > 1e-4 || (self.scale_y - 1.0).abs() > 1e-4 {
            self.release_from = (self.scale_x, self.scale_y);
            self.release_elapsed = 0.0;
        }
    }

    fn advance_reduced(&mut self, dt: f64, reduced: bool) {
        if reduced {
            self.value.snap(self.value.target());
            self.hover.snap(self.hover.target());
            self.thumb_scale_x.snap(self.thumb_scale_x.target());
            self.thumb_scale_y.snap(self.thumb_scale_y.target());
            self.thumb_vis.snap(self.thumb_vis.target());
            if self.release_elapsed < Self::RELEASE {
                self.release_elapsed = Self::RELEASE;
                self.scale_x = 1.0;
                self.scale_y = 1.0;
            }
            return;
        }
        self.value.advance(dt);
        self.hover.advance(dt);
        self.thumb_scale_x.advance(dt);
        self.thumb_scale_y.advance(dt);
        self.thumb_vis.advance(dt);
        if self.release_elapsed < Self::RELEASE {
            self.release_elapsed = (self.release_elapsed + dt).min(Self::RELEASE);
            let eased = self.spring.ease_out(self.release_elapsed / Self::RELEASE);
            self.scale_x = self.release_from.0 + (1.0 - self.release_from.0) * eased;
            self.scale_y = self.release_from.1 + (1.0 - self.release_from.1) * eased;
        }
    }

    fn moving(&self) -> bool {
        self.value.moving()
            || self.hover.moving()
            || self.thumb_scale_x.moving()
            || self.thumb_scale_y.moving()
            || self.thumb_vis.moving()
            || self.release_elapsed < Self::RELEASE
    }

    fn track_rect(&self, y: f64) -> Rect {
        let width = 260.0 * self.scale_x;
        let height = 28.0 * self.scale_y;
        let left = if self.anchor_left {
            18.0
        } else {
            18.0 + 260.0 - width
        };
        [left, y + (28.0 - height) * 0.5, width, height]
    }
}

struct Controls {
    sliders: [SliderMotion; 2],
    press: PressState<Action>,
    hover: HoverMap<Action>,
    theme_on: Tween,
    night_on: Tween,
    night_enabled: Tween,
    row_enabled: [Tween; 2],
    schedule_on: Tween,
    custom_on: Tween,
    hour_hover: [Tween; 2],
    hour_focus: [Tween; 2],
    caret_elapsed: f64,
    caret_visible: bool,
    initialized: bool,
}

impl Controls {
    const CARET_BLINK: f64 = 0.530;

    fn new() -> Result<Self> {
        Ok(Self {
            sliders: [SliderMotion::new()?, SliderMotion::new()?],
            press: PressState::default(),
            hover: HoverMap::default(),
            theme_on: Tween::new(0.0),
            night_on: Tween::new(0.0),
            night_enabled: Tween::new(0.0),
            row_enabled: [Tween::new(1.0), Tween::new(1.0)],
            schedule_on: Tween::new(0.0),
            custom_on: Tween::new(0.0),
            hour_hover: [Tween::new(0.0), Tween::new(0.0)],
            hour_focus: [Tween::new(0.0), Tween::new(0.0)],
            caret_elapsed: 0.0,
            caret_visible: true,
            initialized: false,
        })
    }

    fn sync_hours(&mut self, focus: Option<Action>, hover: Option<Action>, snap: bool) {
        for index in 0..2 {
            let is_hover = f64::from(hover == Some(Action::Hour(index)));
            let is_focus = f64::from(focus == Some(Action::Hour(index)));
            if snap {
                self.hour_hover[index].snap(is_hover);
                self.hour_focus[index].snap(is_focus);
            } else {
                self.hour_hover[index].set(is_hover, 0.180);
                self.hour_focus[index].set(is_focus, 0.180);
            }
        }
    }

    fn sync_sliders(&mut self, menu: &Menu, target: Option<Action>) {
        let bright = menu.brightness.unwrap_or_default();
        let strength = menu.options.as_ref().map_or(0, |n| n.strength);
        self.sliders[0].sync(bright, target == Some(Action::Brightness));
        self.sliders[1].sync(strength, target == Some(Action::Strength));
    }

    fn snap_appearance(&mut self, menu: &Menu) {
        let row_opacity = |action| if menu.enabled(action) { 1.0 } else { 0.4 };
        self.theme_on.snap(f64::from(menu.light == Some(false)));
        self.night_on.snap(f64::from(menu.night() == Some(true)));
        self.night_enabled
            .snap(f64::from(menu.enabled(Action::Strength)));
        self.row_enabled[0].snap(row_opacity(Action::Theme));
        self.row_enabled[1].snap(row_opacity(Action::Night));
        self.schedule_on.snap(f64::from(menu.scheduled()));
        self.custom_on.snap(f64::from(menu.custom()));
        if !self.sliders[0].moving() {
            self.sliders[0].initialized = false;
        }
        self.sliders[1].initialized = false;
    }

    fn sync_tweens(&mut self, menu: &Menu) {
        let row_opacity = |action| if menu.enabled(action) { 1.0 } else { 0.4 };
        self.theme_on
            .set(f64::from(menu.light == Some(false)), 0.180);
        self.night_on
            .set(f64::from(menu.night() == Some(true)), 0.180);
        self.night_enabled
            .set(f64::from(menu.enabled(Action::Strength)), 0.140);
        self.row_enabled[0].set(row_opacity(Action::Theme), 0.140);
        self.row_enabled[1].set(row_opacity(Action::Night), 0.140);
        self.schedule_on.set(f64::from(menu.scheduled()), 0.180);
        self.custom_on.set(f64::from(menu.custom()), 0.180);
    }

    fn sync(&mut self, menu: &Menu, pointer: Option<Action>, keyboard: bool) -> Option<Action> {
        let target = if matches!(menu.focus, Some(Action::Hour(_))) && !keyboard {
            pointer
        } else {
            menu.focus
        }
        .filter(|&action| menu.enabled(action));
        if self.initialized {
            self.sync_tweens(menu);
            if keyboard {
                self.press.hover(None);
                self.hover.snap(target);
            } else {
                self.hover.select(target, 0.180);
                self.press.hover(target);
            }
            self.sync_hours(menu.focus, pointer, keyboard);
        } else {
            self.initialized = true;
            self.snap_appearance(menu);
            self.hover.snap(target);
            self.sync_hours(menu.focus, pointer, true);
        }
        self.sync_sliders(menu, target);
        target
    }

    fn set_pressed(&mut self, action: Option<Action>) {
        let params = match action {
            Some(Action::Schedule) => (0.94, 1.0),
            Some(Action::Solar | Action::Custom | Action::Apply) => (0.96, 1.0),
            Some(Action::Brightness | Action::Strength | Action::Hour(_)) | None => (1.0, 1.0),
            Some(Action::Theme | Action::Night | Action::Settings) => (0.985, 0.70),
        };
        let target = action.filter(|a| !matches!(a, Action::Brightness | Action::Strength));
        self.press.set(target, params);
    }

    fn advance_reduced(&mut self, dt: f64, reduced: bool) {
        self.sliders[0].advance_reduced(dt, reduced);
        self.sliders[1].advance_reduced(dt, reduced);
        self.press.advance(dt, reduced);
        self.hover.advance(dt, reduced);
        self.night_enabled.advance_opacity(dt, reduced);
        self.row_enabled[0].advance_opacity(dt, reduced);
        self.row_enabled[1].advance_opacity(dt, reduced);
        let [hover_start, hover_end] = &mut self.hour_hover;
        let [focus_start, focus_end] = &mut self.hour_focus;
        for tween in [
            &mut self.theme_on,
            &mut self.night_on,
            &mut self.schedule_on,
            &mut self.custom_on,
            hover_start,
            hover_end,
            focus_start,
            focus_end,
        ] {
            if reduced {
                tween.snap(tween.target());
            } else {
                tween.advance(dt);
            }
        }
    }

    fn step_caret(&mut self, dt: f64, (focused, reduced): (bool, bool)) -> bool {
        if !focused || reduced {
            let changed = !self.caret_visible;
            self.caret_elapsed = 0.0;
            self.caret_visible = true;
            return changed;
        }
        self.caret_elapsed += dt.max(0.0);
        if self.caret_elapsed < Self::CARET_BLINK {
            return false;
        }
        let flips = (self.caret_elapsed / Self::CARET_BLINK).floor();
        self.caret_elapsed -= flips * Self::CARET_BLINK;
        if flips % 2.0 >= 1.0 {
            self.caret_visible = !self.caret_visible;
            return true;
        }
        false
    }

    fn moving(&self) -> bool {
        self.sliders[0].moving()
            || self.sliders[1].moving()
            || self.press.moving()
            || self.hover.moving()
            || self.theme_on.moving()
            || self.night_on.moving()
            || self.night_enabled.moving()
            || self.row_enabled[0].moving()
            || self.row_enabled[1].moving()
            || self.schedule_on.moving()
            || self.custom_on.moving()
            || self.hour_hover.iter().any(Tween::moving)
            || self.hour_focus.iter().any(Tween::moving)
    }
}

const VIEW_KEYBOARD: u8 = 1 << 0;
const VIEW_REDUCED: u8 = 1 << 1;

static DISPLAY_ICONS: std::sync::OnceLock<GrayImage> = std::sync::OnceLock::new();

fn display_icons() -> Result<&'static GrayImage> {
    if let Some(icons) = DISPLAY_ICONS.get() {
        return Ok(icons);
    }
    let atlas = image::load_from_memory(include_bytes!("display-icons.png"))?.into_rgba8();
    let decoded = GrayImage::from_fn(atlas.width(), 80, |x, y| Luma([atlas.get_pixel(x, y)[3]]));
    Ok(DISPLAY_ICONS.get_or_init(|| decoded))
}

#[cfg(test)]
pub(crate) fn atlas_initialized() -> bool {
    DISPLAY_ICONS.get().is_some()
}

pub struct View {
    pub image: RgbaImage,
    pub height: f64,
    scale: f64,
    size: PanelHeight,
    schedule: Schedule,
    controls: Controls,
    highlight: Highlight,
    bold: Font,
    semi: Font,
    medium: Font,
    fields: Vec<(Action, Rect)>,
    pointer_hover: Option<Action>,
    pub hour_field: crate::text_field::TextField,
    flags: u8,
}

struct Layout {
    labels: [Vec<String>; 2],
    hint: Vec<String>,
    error: Vec<String>,
    segment: f64,
    hours_y: f64,
    extra: f64,
}

fn count(lines: &[String]) -> f64 {
    f64::from(u32::try_from(lines.len()).unwrap_or_default())
}

impl View {
    pub fn new(dpi: u32) -> Result<Self> {
        Ok(Self {
            image: RgbaImage::new(0, 0),
            height: 0.0,
            scale: f64::from(dpi) / 96.0,
            size: PanelHeight::default(),
            schedule: Schedule::new()?,
            controls: Controls::new()?,
            highlight: Highlight::default(),
            bold: Font::menu(dpi, Weight::Bold)?,
            semi: Font::menu(dpi, Weight::Semibold)?,
            medium: Font::clock_digits(dpi)?,
            fields: Vec::new(),
            pointer_hover: None,
            hour_field: crate::text_field::TextField::default(),
            flags: 0,
        })
    }

    fn flag(&self, bit: u8) -> bool {
        self.flags & bit != 0
    }

    fn set_flag(&mut self, bit: u8, on: bool) {
        if on {
            self.flags |= bit;
        } else {
            self.flags &= !bit;
        }
    }

    pub fn set_morphing(&mut self, morphing: bool) {
        self.size.set_bypass(morphing);
    }

    pub fn set_highlight_latch(&mut self, latched: bool) -> bool {
        self.highlight.set_latch(latched)
    }

    pub fn snap_initial_appearance(&mut self, menu: &Menu) {
        self.size.snap();
        self.schedule.snap(menu);
        self.controls.snap_appearance(menu);
    }

    pub fn set_keyboard(&mut self, keyboard: bool) {
        self.set_flag(VIEW_KEYBOARD, keyboard);
    }

    pub fn set_reduced(&mut self, reduced: bool) {
        self.set_flag(VIEW_REDUCED, reduced);
    }

    pub fn set_pointer_hover(&mut self, hover: Option<Action>) {
        self.pointer_hover = hover;
    }

    pub fn hour_index(&mut self, menu: &Menu, index: usize, x: f64) -> Result<usize> {
        let text = &menu.hours[index];
        let center = if index == 0 { 86.5 } else { 209.5 };
        let width = self.medium.label(text, 19.0)?.advance / self.scale;
        let left = LEFT + center - width * 0.5;
        let mut previous = left;
        for (at, ch) in text.char_indices() {
            let end = at + ch.len_utf8();
            let edge = left + self.medium.label(&text[..end], 19.0)?.advance / self.scale;
            if x < f64::midpoint(previous, edge) {
                return Ok(at);
            }
            previous = edge;
        }
        Ok(text.len())
    }

    pub fn reset_caret(&mut self) {
        self.controls.caret_elapsed = 0.0;
        self.controls.caret_visible = true;
    }

    pub fn caret_blink_due(&mut self, dt: f64, (focused, reduced): (bool, bool)) -> bool {
        self.controls.step_caret(dt, (focused, reduced))
    }

    pub fn hit(&self, menu: &Menu, (x, y): (f64, f64)) -> Option<Action> {
        if y >= TOP + self.height - 1.0 {
            return None;
        }
        self.fields.iter().find_map(|&(action, [left, top, w, h])| {
            if matches!(
                action,
                Action::Solar | Action::Custom | Action::Hour(_) | Action::Apply
            ) && y >= 264.64 + self.schedule.outer.height()
            {
                return None;
            }
            (menu.enabled(action)
                && (left..left + w).contains(&(x - LEFT))
                && (top..top + h).contains(&y))
            .then_some(action)
        })
    }

    pub fn navigate(&self, menu: &mut Menu, back: bool) {
        let choices: Vec<_> = self
            .fields
            .iter()
            .map(|f| f.0)
            .filter(|&a| menu.enabled(a))
            .collect();
        let len = choices.len();
        if len == 0 {
            return;
        }
        let index = choices.iter().position(|&a| Some(a) == menu.focus);
        let next = if back {
            (index.unwrap_or(0) + len - 1) % len
        } else {
            index.map_or(0, |i| (i + 1) % len)
        };
        menu.focus = Some(choices[next]);
    }

    pub fn drag_button(&mut self, point: (f64, f64)) -> bool {
        self.controls.press.drag(point)
    }

    pub fn set_pressed(&mut self, action: Option<Action>) {
        self.controls.set_pressed(action);
    }

    pub fn drag_slider(&mut self, action: Action, overflow: f64, dir: i32) {
        let reduced = self.flag(VIEW_REDUCED);
        if action == Action::Brightness {
            self.controls.sliders[0].drag((overflow, dir), reduced);
        } else if action == Action::Strength {
            self.controls.sliders[1].drag((overflow, dir), reduced);
        }
    }

    pub fn release_slider(&mut self, action: Action) {
        if action == Action::Brightness {
            self.controls.sliders[0].release();
        } else if action == Action::Strength {
            self.controls.sliders[1].release();
        }
    }

    #[cfg(any(test, feature = "frame-compare"))]
    pub fn advance(&mut self, dt: f64) {
        self.advance_with_reduced(dt, false);
    }

    pub fn advance_with_reduced(&mut self, dt: f64, reduced: bool) {
        self.set_flag(VIEW_REDUCED, reduced);
        self.highlight.advance(dt, reduced);
        self.schedule.advance_reduced(dt, reduced);
        self.controls.advance_reduced(dt, reduced);
        self.size.advance(dt / 1.75, reduced);
    }
    pub fn moving(&self) -> bool {
        self.size.moving()
            || self.highlight.moving
            || self.schedule.moving()
            || self.controls.moving()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Measure the localized schedule and assign all hit rectangles in one pass"
    )]
    fn layout(&mut self, menu: &Menu, locale: &LocaleService) -> Result<Layout> {
        let labels = [
            self.semi
                .wrap_lines(&locale.get("display.nightSunset"), 100.0 * self.scale, 11.0)?,
            self.semi
                .wrap_lines(&locale.get("display.nightCustom"), 100.0 * self.scale, 11.0)?,
        ];
        let segment = (16.0 + LINE * count(&labels[0]).max(count(&labels[1]))).max(34.0);
        let hint = if menu.solar_available() {
            Vec::new()
        } else {
            self.bold.wrap_lines(
                &locale.get("display.nightLocation"),
                232.0 * self.scale,
                10.0,
            )?
        };
        let error = if let Some(key) = menu.error {
            self.bold
                .wrap_lines(&locale.get(key), 260.0 * self.scale, 11.0)?
        } else {
            Vec::new()
        };
        let hint_h = if hint.is_empty() {
            0.0
        } else {
            7.0 + count(&hint) * SMALL
        };
        let hours_y = 288.64 + segment + hint_h;
        self.schedule.measure(menu, 14.0 + segment + hint_h);
        let extra = self.schedule.outer.height();
        self.fields.clear();
        self.fields.extend([
            (Action::Brightness, [18.0, 54.513_333, 260.0, 32.0]),
            (Action::Theme, [6.0, FIRST, 284.0, 36.0]),
            (Action::Night, [6.0, FIRST + 36.0, 284.0, 36.0]),
            (Action::Strength, [18.0, 196.64, 260.0, 32.0]),
            (Action::Schedule, [29.0, 238.64, 244.0, 26.0]),
        ]);
        if menu.scheduled() {
            self.fields.extend([
                (Action::Solar, [32.0, 275.64, 116.0, segment]),
                (Action::Custom, [148.0, 275.64, 116.0, segment]),
            ]);
            if menu.custom() {
                self.fields.extend([
                    (Action::Hour(0), [37.0, hours_y + 23.933_333, 99.0, 35.0]),
                    (Action::Hour(1), [160.0, hours_y + 23.933_333, 99.0, 35.0]),
                    (
                        Action::Apply,
                        [195.0, hours_y + 75.933_333, 72.0, 27.126_667],
                    ),
                ]);
            }
        }
        let feedback = if error.is_empty() {
            0.0
        } else {
            7.0 + LINE * count(&error)
        };
        self.height = self.size.resolve(BASE + self.schedule.envelope + feedback);
        self.fields.push((
            Action::Settings,
            [6.0, 289.64 + extra + feedback, 284.0, 30.0],
        ));
        Ok(Layout {
            labels,
            hint,
            error,
            segment,
            hours_y,
            extra,
        })
    }

    #[cfg(any(test, feature = "frame-compare"))]
    pub fn snap_brush_transitions(&mut self, menu: &Menu) {
        self.controls.schedule_on.snap(f64::from(menu.scheduled()));
        self.controls.custom_on.snap(f64::from(menu.custom()));
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Paint in the same stacking order as the Display template"
    )]
    pub fn draw(&mut self, menu: &Menu, locale: &LocaleService, accent: &str) -> Result<()> {
        let layout = self.layout(menu, locale)?;
        let keyboard = self.flag(VIEW_KEYBOARD);
        let target = self.controls.sync(menu, self.pointer_hover, keyboard);
        let scale = self.scale;
        let width = u32::try_from(round((WIDTH + LEFT * 2.0) * scale))?;
        let height = u32::try_from(round((self.height.ceil() + TOP + 24.0) * scale))?;
        if self.image.dimensions() != (width, height) {
            self.image = RgbaImage::new(width, height);
        }
        shell(&mut self.image, WIDTH, self.height, scale);
        let mut c = Canvas {
            target: Target {
                image: &mut self.image,
                scale,
                origin: (LEFT, 0.0),
                opacity: 1.0,
                clip: Clip {
                    left: 0,
                    right: width,
                    top: 0,
                    bottom: u32::try_from(round(((TOP + self.height - 1.0) * scale).floor()))?,
                },
            },
            font: &mut self.bold,
        };
        let footer = self.fields.last().ok_or("Missing Display footer")?.1[1];
        let row = match target {
            Some(Action::Theme) => Some((FIRST, 36.0)),
            Some(Action::Night) => Some((FIRST + 36.0, 36.0)),
            Some(Action::Settings) => Some((footer, 30.0)),
            _ => None,
        };
        self.highlight
            .select(row.map(|(y, h)| (y - TOP - 5.0, h - 2.0)), keyboard);
        self.highlight
            .draw(&mut c, (WIDTH, 0.0), self.controls.press.highlight());
        let &(_, accent, strong) = SWATCHES
            .iter()
            .find(|s| s.0 == accent)
            .unwrap_or(&SWATCHES[0]);
        let style = Style {
            locale,
            menu,
            controls: &self.controls,
            accent,
            strong,
            keyboard,
            hour_field: &self.hour_field,
        };
        c.left(
            &locale.get("display.title"),
            (18.0, 39.756_667, 260.0),
            (13.0, WHITE),
        )?;
        slider(
            &mut c,
            (
                56.513_333,
                menu.brightness.unwrap_or_default(),
                menu.brightness.is_some(),
                keyboard && menu.focus == Some(Action::Brightness),
            ),
            accent,
            &self.controls.sliders[0],
        )?;
        divider(&mut c, WIDTH, FIRST - 15.0);
        let icons = display_icons()?;
        style.row(&mut c, icons, Action::Theme)?;
        style.row(&mut c, icons, Action::Night)?;
        let active = menu.enabled(Action::Strength);
        c.target.opacity = 0.45 + 0.55 * self.controls.night_enabled.value();
        c.left(
            &locale.get("display.nightStrength"),
            (18.0, 186.076_667, 260.0),
            (11.0, SECONDARY),
        )?;
        slider(
            &mut c,
            (
                198.64,
                menu.options.as_ref().map_or(0, |n| n.strength),
                active,
                keyboard && menu.focus == Some(Action::Strength),
            ),
            [255, 208, 160],
            &self.controls.sliders[1],
        )?;
        style.schedule(
            &mut c.with_font(&mut self.semi),
            &layout,
            (self.schedule.thumb(), self.schedule.outer.state.opacity),
        )?;
        if layout.extra > 0.0 {
            let clip = c.target.clip;
            self.schedule.outer.apply(&mut c, 264.64)?;
            let opacity = c.target.opacity;
            c.target.opacity *= self.schedule.segment_opacity();
            let mut result = Ok(());
            c.group([29.0, 272.64, 238.0, layout.segment + 6.0], |c| {
                result = style.segments(&mut c.with_font(&mut self.semi), &layout);
            });
            result?;
            c.target.opacity = opacity;
            let mut hint_y = 285.64 + layout.segment + SMALL / 2.0;
            for line in &layout.hint {
                c.left(line, (32.0, hint_y, 232.0), (10.0, SECONDARY))?;
                hint_y += SMALL;
            }
            if self.schedule.hours.height() > 0.0 {
                self.schedule.hours.apply(&mut c, layout.hours_y - 10.0)?;
                style.hours(&mut c, layout.hours_y, (&mut self.semi, &mut self.medium))?;
            }
            c.target.clip = clip;
            c.target.scale = scale;
            c.target.origin = (LEFT, 0.0);
        }
        c.target.opacity = 1.0;
        let mut y = 275.64 + layout.extra + LINE / 2.0;
        for line in &layout.error {
            c.left(line, (18.0, y, 260.0), (11.0, [255, 184, 107]))?;
            y += LINE;
        }
        divider(&mut c, WIDTH, footer - 15.0);
        let (button_transform, press_alpha) = self.controls.press.visual(Action::Settings);
        c.target.opacity = press_alpha;
        with_button(
            &mut c,
            (WIDTH * 0.5, footer + 15.0),
            button_transform,
            |c| {
                c.left(
                    &format!("{}…", locale.get("display.settings")),
                    (18.0, footer + 15.0, 260.0),
                    (13.0, WHITE),
                )
            },
        )
    }
}

fn draw_slider_thumb(
    c: &mut Canvas<'_>,
    (cx, cy, rad): (f64, f64, f64),
    accent: Color,
    motion: &SliderMotion,
) {
    let vis = motion.thumb_vis.value_cubic();
    if vis <= 1e-4 {
        return;
    }
    let (sx, sy) = (
        motion.thumb_scale_x.value_cubic(),
        motion.thumb_scale_y.value_cubic(),
    );
    let base = rad * 2.0 * (0.6 + 0.4 * vis);
    let (w, h) = ((base * sx).min(34.0), (base * sy).min(33.0));
    let (hw, hh, corner) = (w * 0.5, h * 0.5, (w * 0.5).min(h * 0.5));
    let saved = c.target.opacity;
    let glow = ((sx - 1.0) / 0.18).clamp(0.0, 1.0);
    if glow > 1e-4 {
        c.target.opacity = saved * vis * glow * 0.28;
        c.fill(
            [cx - hw - 2.0, cy - hh - 2.0, w + 4.0, h + 4.0],
            corner + 2.0,
            accent,
        );
    }
    c.target.opacity = saved * vis;
    c.fill([cx - hw, cy - hh, w, h], corner, [196; 3]);
    c.fill(
        [cx - hw + 0.75, cy - hh + 0.75, w - 1.5, h - 1.5],
        (corner - 0.75).max(0.0),
        [250; 3],
    );
    c.target.opacity = saved;
}

fn draw_slider_track(c: &mut Canvas<'_>, rect: Rect, accent: Color, motion: &SliderMotion) {
    let rad = rect[3] * 0.5;
    let usable = (rect[2] - 2.0 * rad).max(1.0);
    let center = rect[0] + rad + usable * (motion.value.value_cubic() / 100.0).clamp(0.0, 1.0);
    c.fill(rect, rad, [53; 3]);
    let right = c.target.clip.right;
    c.target.clip.right = u32::try_from(round((LEFT + center) * c.target.scale))
        .unwrap_or(right)
        .min(right);
    c.fill(rect, rad, accent);
    c.target.clip.right = right;
    let hover = motion.hover.value_cubic();
    if hover > 1e-4 {
        let saved = c.target.opacity;
        c.target.opacity *= hover * 14.0 / 255.0;
        c.fill(rect, rad, WHITE);
        c.target.opacity = saved;
    }
    draw_slider_thumb(c, (center, rect[1] + rad, rad), accent, motion);
    let rim_alpha = (48.0 + 20.0 * hover) / 255.0;
    draw_curved_rim(c, rect, (rad, 1.0), (WHITE, rim_alpha));
}

fn slider(
    c: &mut Canvas<'_>,
    (y, value, enabled, focused): (f64, u8, bool, bool),
    accent: Color,
    motion: &SliderMotion,
) -> Result<()> {
    let opacity = c.target.opacity;
    if !enabled {
        c.target.opacity *= 0.35;
    }
    let rect = motion.track_rect(y);
    let group_rect = [rect[0] - 4.0, rect[1] - 4.0, rect[2] + 8.0, rect[3] + 8.0];
    c.group(group_rect, |c| draw_slider_track(c, rect, accent, motion));
    if focused && enabled {
        draw_curved_rim(c, rect, (14.0, 1.0), (WHITE, 136.0 / 255.0));
    }
    let label = if enabled {
        value.to_string()
    } else {
        "—".into()
    };
    c.label(
        &label,
        (rect[0] + 14.0, rect[1] + rect[3] * 0.5 + 0.5),
        (12.0, [119; 3]),
    )?;
    c.target.opacity = opacity;
    Ok(())
}

struct Style<'a> {
    locale: &'a LocaleService,
    menu: &'a Menu,
    controls: &'a Controls,
    accent: Color,
    strong: Color,
    keyboard: bool,
    hour_field: &'a crate::text_field::TextField,
}

#[expect(
    clippy::too_many_arguments,
    reason = "Rounded rectangles have separate fill and border brushes"
)]
fn border(
    canvas: &mut Canvas<'_>,
    [x, y, width, height]: Rect,
    radius: f64,
    edge: Color,
    fill: Color,
) {
    canvas.fill([x, y, width, height], radius, edge);
    canvas.fill(
        [x + 1.0, y + 1.0, width - 2.0, height - 2.0],
        radius - 1.0,
        fill,
    );
}

pub(crate) fn draw_menu_switch(
    canvas: &mut Canvas<'_>,
    ((x, y), button): ((f64, f64), crate::motion::ButtonTransform),
    (accent, hover, focused): (Color, f64, bool),
    (checked, on, thumb): (bool, f64, f64),
) {
    let track = [x - 18.0, y - 11.0, 36.0, 22.0];
    let bounds = button.rect(track);
    let [left, top, width, height] = bounds;
    let group = [left - 1.0, top - 1.0, width + 2.0, height + 2.0];
    canvas.group(group, |c| {
        let edge = if focused {
            WHITE
        } else {
            tint([69; 3], [154; 3], hover)
        };
        let fill = tint([57; 3], accent, on);
        let knob = if checked { INK } else { [250; 3] };
        border(c, bounds, height * 0.5, edge, fill);
        let rect = [x - 16.0 + thumb, y - 9.0, 18.0, 18.0];
        let rect = button.child_rect(track, crate::motion::liquid_thumb(rect, thumb / 14.0));
        c.fill(rect, rect[2].min(rect[3]) * 0.5, knob);
    });
}

impl Style<'_> {
    #[expect(
        clippy::too_many_lines,
        reason = "Draw both appearance menu items with the same status row template"
    )]
    fn row(&self, c: &mut Canvas<'_>, icons: &GrayImage, action: Action) -> Result<()> {
        let menu = self.menu;
        let (icon, y, key, checked, pending, unknown) = if action == Action::Theme {
            (
                0,
                FIRST + 18.0,
                "display.darkModeToggle",
                menu.light.map(|v| !v),
                menu.theme_pending,
                "display.openSettings",
            )
        } else {
            (
                1,
                FIRST + 54.0,
                "display.nightLight",
                menu.night(),
                menu.night_pending,
                "display.nightUnavailable",
            )
        };
        let detail = if menu.loading || pending {
            "...".into()
        } else {
            self.locale.get(match checked {
                Some(true) => "network.on",
                Some(false) => "network.off",
                None => unknown,
            })
        };
        let on_t = if action == Action::Theme {
            self.controls.theme_on.value()
        } else {
            self.controls.night_on.value()
        };
        let hover_t = self.controls.hover.value(action);
        let (button_transform, press_alpha) = self.controls.press.visual(action);
        let enabled_alpha = self.controls.row_enabled[usize::from(action == Action::Night)].value();
        c.target.opacity = enabled_alpha * press_alpha;
        let width = (c.font.label(&detail, 11.0)?.advance / c.target.scale).min(110.0);
        let badge_fill = tint([32; 3], self.accent, on_t);
        let off_ink = tint([132; 3], WHITE, hover_t);
        let glyph_ink = tint(off_ink, INK, on_t);
        let badge_scale = button_transform.scale * (1.0 + 0.06 * on_t);
        let (rect, center) = crate::menu_motion::row_badge(
            button_transform,
            (WIDTH * 0.5, 30.0, y),
            (24.0, badge_scale),
        );
        c.group(
            [rect[0] - 2.0, rect[1] - 2.0, rect[2] + 4.0, rect[3] + 4.0],
            |c| {
                c.fill(rect, rect[2].min(rect[3]) * 0.5, badge_fill);
                c.morph_icon(1.0, (icons, icon), center, (badge_scale, 0.0, glyph_ink));
            },
        );
        let result = with_button(c, (WIDTH * 0.5, y), button_transform, |c| {
            c.left(
                &self.locale.get(key),
                (52.0, y, 216.0 - width),
                (13.0, WHITE),
            )?;
            c.left(&detail, (278.0 - width, y, width + 0.01), (11.0, [115; 3]))
        });
        c.target.opacity = 1.0;
        result
    }

    fn schedule(
        &self,
        c: &mut Canvas<'_>,
        layout: &Layout,
        (thumb, reveal): (f64, f64),
    ) -> Result<()> {
        let (_, _, radius) = crate::motion::liquid_bounds(
            (260.0, 34.0, 12.0),
            (260.0, 34.0 + layout.extra, 12.0),
            reveal,
        );
        let opacity = c.target.opacity;
        border(
            c,
            [18.0, 234.64, 260.0, 34.0 + layout.extra],
            radius,
            [18; 3],
            [8; 3],
        );

        c.left(
            &self.locale.get("display.nightSchedule"),
            (29.0, 251.64, 196.0),
            (12.0, WHITE),
        )?;
        self.switch(c, thumb);
        c.target.opacity = opacity;
        Ok(())
    }

    fn switch(&self, c: &mut Canvas<'_>, thumb: f64) {
        let menu = self.menu;
        let on_t = self.controls.schedule_on.value();
        let hover_t = self.controls.hover.value(Action::Schedule);
        let (button_transform, _) = self.controls.press.visual(Action::Schedule);
        c.target.opacity *= 0.4 + 0.6 * self.controls.night_enabled.value();
        draw_menu_switch(
            c,
            ((255.0, 251.64), button_transform),
            (
                self.accent,
                hover_t,
                self.keyboard && menu.focus == Some(Action::Schedule),
            ),
            (menu.scheduled(), on_t, thumb),
        );
    }

    fn segments(&self, c: &mut Canvas<'_>, layout: &Layout) -> Result<()> {
        let custom_t = self.controls.custom_on.value();
        let accent_bg = self
            .accent
            .map(|v| 6 + crate::render::byte(f64::from(v) * 0.12));
        c.fill([29.0, 272.64, 238.0, layout.segment + 6.0], 10.0, [6; 3]);
        for (i, x, action) in [(0, 32.0, Action::Solar), (1, 148.0, Action::Custom)] {
            let sel_t = if i == 1 { custom_t } else { 1.0 - custom_t };
            self.segment_item(c, (layout, accent_bg), (i, x, action, sel_t))?;
        }
        Ok(())
    }

    fn draw_segment_plate(
        c: &mut Canvas<'_>,
        (rect, radius): (Rect, f64),
        (accent_bg, sel_t, hover_t): (Color, f64, f64),
        focused: bool,
    ) {
        if sel_t > 1e-4 {
            c.fill(rect, radius, tint([6; 3], accent_bg, sel_t));
            draw_curved_rim(c, rect, (radius, 1.0), ([44; 3], sel_t));
        } else if hover_t > 1e-4 {
            c.fill(rect, radius, tint([6; 3], [24; 3], hover_t));
        }
        if focused {
            draw_curved_rim(c, rect, (radius, 1.0), (WHITE, 170.0 / 255.0));
        }
    }

    fn segment_item(
        &self,
        c: &mut Canvas<'_>,
        (layout, accent_bg): (&Layout, Color),
        (i, x, action, sel_t): (usize, f64, Action, f64),
    ) -> Result<()> {
        let opacity = c.target.opacity;
        let hover_t = self.controls.hover.value(action);
        let (button_transform, _) = self.controls.press.visual(action);
        let rect = [x, 275.64, 116.0, layout.segment];
        if action == Action::Solar && !self.menu.solar_available() {
            c.target.opacity *= 0.32;
        }
        let text_ink = if (i == 1) == self.menu.custom() {
            self.strong
        } else {
            SECONDARY
        };
        let focused = self.keyboard && self.menu.focus == Some(action);
        let center = (x + 58.0, 275.64 + layout.segment * 0.5);
        let plate = (button_transform.rect(rect), button_transform.radius(8.0));
        Self::draw_segment_plate(c, plate, (accent_bg, sel_t, hover_t), focused);
        let out = with_button(c, center, button_transform, |c| -> Result<()> {
            let mut y = 275.64 + (layout.segment - (count(&layout.labels[i]) - 1.0) * LINE) / 2.0;
            for line in &layout.labels[i] {
                c.label(line, (x + 58.0, y), (11.0, text_ink))?;
                y += LINE;
            }
            Ok(())
        });
        c.target.opacity = opacity;
        out
    }

    fn apply_button(&self, c: &mut Canvas<'_>, y: f64) -> Result<()> {
        let apply = self.locale.get("display.nightApply");
        let half = (c.font.label(&apply, 11.0)?.advance / c.target.scale / 2.0).min(32.0);
        let hover_t = self.controls.hover.value(Action::Apply);
        let (button_transform, press_alpha) = self.controls.press.visual(Action::Apply);
        let btn_rect = [195.0, y + 75.933_333, 72.0, 27.126_667];
        let saved = c.target.opacity;
        c.target.opacity *= press_alpha;
        let bounds = button_transform.rect(btn_rect);
        let radius = button_transform.radius(8.0);
        draw_glass_pill(c, bounds, radius, (tint([52; 3], [74; 3], hover_t), 1.0));
        if self.keyboard && self.menu.focus == Some(Action::Apply) {
            draw_curved_rim(c, bounds, (radius, 1.0), (WHITE, 170.0 / 255.0));
        }
        let result = with_button(c, (231.0, y + 89.496_667), button_transform, |c| {
            c.left(&apply, (231.0 - half, y + 89.496_667, 64.0), (11.0, WHITE))
        });
        c.target.opacity = saved;
        result
    }

    fn draw_hour_box(&self, digits: &mut Canvas<'_>, (i, x, y): (usize, f64, f64)) -> Result<()> {
        let hover_t = self.controls.hour_hover[i].value();
        let focus_t = self.controls.hour_focus[i].value();
        let rect = [x - 49.5, y + 23.933_333, 99.0, 35.0];
        let fill_alpha = (hover_t * 12.0).max(focus_t * 20.0) / 255.0;
        if fill_alpha > 1e-4 {
            digits.fill(rect, 8.0, tint([18; 3], WHITE, fill_alpha));
        }
        if focus_t > 1e-4 {
            draw_curved_rim(digits, rect, (8.0, 1.0), (WHITE, focus_t * 96.0 / 255.0));
        }
        let focused = self.menu.focus == Some(Action::Hour(i));
        let text = &self.menu.hours[i];
        let width = digits.font.label(text, 19.0)?.advance / digits.target.scale;
        let selection = self.hour_field.selection(text);
        let left = x - width * 0.5;
        let mut begin = left;
        if focused && selection.start > 0 {
            begin +=
                digits.font.label(&text[..selection.start], 19.0)?.advance / digits.target.scale;
        }
        if focused && !selection.is_empty() {
            let end = left
                + digits.font.label(&text[..selection.end], 19.0)?.advance / digits.target.scale;
            let saved = digits.target.opacity;
            digits.target.opacity *= 80.0 / 255.0;
            digits.fill([begin - 1.0, y + 30.0, end - begin + 2.0, 22.0], 3.0, WHITE);
            digits.target.opacity = saved;
        }
        digits.label(text, (x, y + 41.433_333), (19.0, WHITE))?;
        if focused && selection.is_empty() && self.controls.caret_visible {
            let caret_x = (begin + 1.0).min(x + 45.0);
            digits.fill([caret_x, y + 31.5, 1.5, 19.0], 0.75, WHITE);
        }
        Ok(())
    }

    fn hours(
        &self,
        c: &mut Canvas<'_>,
        y: f64,
        (semi, medium): (&mut Font, &mut Font),
    ) -> Result<()> {
        border(c, [29.0, y, 238.0, 67.933_333], 10.0, [25; 3], [18; 3]);
        for (x, key) in [(86.5, "display.nightFrom"), (209.5, "display.nightTo")] {
            c.label(
                &self.locale.get(key),
                (x, y + 14.966_667),
                (10.0, SECONDARY),
            )?;
        }
        c.label("→", (148.0, y + 40.47), (14.0, [108; 3]))?;
        let mut digits = c.with_font(medium);
        for (i, x) in [(0, 86.5), (1, 209.5)] {
            self.draw_hour_box(&mut digits, (i, x, y))?;
        }
        self.apply_button(&mut c.with_font(semi), y)
    }
}
