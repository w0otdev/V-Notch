//! `ClockWidgetPresenter` calendar, countdown and `WhiteNoiseStrip` in DIPs.

use super::canvas::{Canvas, Color, Target, WHITE};
use vnotch_core::audio::noise::NOISE_CATALOG;
use vnotch_core::power::format_remaining_ticks;
use windows_sys::Win32::Foundation::SYSTEMTIME;

use super::Result;
use super::clock::{ClockCanvas, ClockFace};
use super::motion::{
    Curve, HoverFade, ValueTween, blend_rgb, exponential, mix, progress, spring_scale_ease,
};
use super::text::Font;
use super::timer::{Control, Timer, TimerPose};

const ACCENT: Color = [255, 69, 58];
const AMBER: Color = [255, 140, 0];
use windows_sys::Win32::Globalization::{
    GetLocaleInfoEx, LOCALE_IFIRSTDAYOFWEEK, LOCALE_SABBREVDAYNAME1, LOCALE_SMONTHNAME1,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_order_and_names_follow_the_selected_culture() -> Result<()> {
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        for language in locale.available_languages() {
            assert_eq!(
                locale.set_language(&language.code),
                locale.current_culture()
            );
            let labels = CalendarLabels::new(&locale.current_culture())?;
            assert!(labels.week.iter().all(|name| !name.is_empty()));
            assert!(labels.months.iter().all(|name| !name.is_empty()));
        }
        let english = CalendarLabels::new("en-US")?;
        assert_eq!(english.week[0], "Sun");
        assert_eq!(english.months[11], "DECEMBER");
        let vietnamese = CalendarLabels::new("vi-VN")?;
        assert_eq!(vietnamese.first_day, 1);
        assert_ne!(vietnamese.months[11], english.months[11]);
        let sunday = SYSTEMTIME {
            wDayOfWeek: 0,
            wDay: 1,
            ..Default::default()
        };
        assert_eq!(day_cell(&sunday, 1, vietnamese.first_day), 6);
        assert_eq!(CalendarLabels::new("bad locale!")?.week, english.week);
        Ok(())
    }

    #[test]
    fn calendar_includes_leap_day_and_sixth_row() {
        assert_eq!(month_length(2000, 2), 29);
        assert_eq!(month_length(2100, 2), 28);
        let friday = SYSTEMTIME {
            wDayOfWeek: 5,
            wDay: 31,
            ..Default::default()
        };
        assert_eq!(day_cell(&friday, 31, 0) % 7, 5);
        let sunday = SYSTEMTIME {
            wDayOfWeek: 0,
            wDay: 31,
            ..Default::default()
        };
        assert_eq!(day_cell(&sunday, 31, 0) / 7, 5);
    }

    #[test]
    fn glass_controls_preserve_the_panel_through_transitions() -> Result<()> {
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        let mut view = TimerView::new(96, &locale)?;
        let timer = Timer::default();
        let pose = TimerPose::default();
        for opacity in [0.5, 1.0] {
            let backdrop = image::Rgba([40, 60, 80, 255]);
            let mut image = image::RgbaImage::from_pixel(600, 380, backdrop);
            let mut canvas = Canvas {
                font: &mut view.font,
                target: Target {
                    image: &mut image,
                    origin: (0.0, 0.0),
                    scale: 1.0,
                    opacity,
                    clip: crate::clock::Clip {
                        left: 0,
                        top: 0,
                        right: 600,
                        bottom: 380,
                    },
                },
            };
            canvas.controls_flow((&timer, &pose), &mut view.countdown_flow, (0.0, true, true))?;
            canvas.ambient(&timer, &pose, (&view.sounds, &view.sync, AMBER, true))?;
            for x in [29, 99, 169, 239, 309, 379, 449, 519] {
                let chip = image.get_pixel(x, 315);
                assert_ne!(chip, &backdrop);
                assert!(chip[2] > chip[0]);
            }
            let panel = image.get_pixel(510, 240);
            assert_ne!(panel, &backdrop);
            for (x, y) in [(42, 265), (480, 260), (541, 258)] {
                assert_eq!(image.get_pixel(x, y), panel);
            }
        }
        Ok(())
    }

    #[test]
    fn aa_play_triangle_and_speaker_draw_smoothly() -> Result<()> {
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        let mut view = TimerView::new(144, &locale)?;
        let main = crate::motion::MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        let frame = crate::motion::Frame::default();
        let time = SYSTEMTIME {
            wYear: 2026,
            wMonth: 3,
            wDay: 15,
            ..Default::default()
        };
        let mut image = image::RgbaImage::from_pixel(900, 600, image::Rgba([0, 0, 0, 255]));
        let clip = crate::clock::Clip {
            left: 0,
            top: 0,
            right: 900,
            bottom: 600,
        };
        let target = Target {
            clip,
            image: &mut image,
            origin: (0.0, 0.0),
            scale: 1.5,
            opacity: 1.0,
        };
        let content = crate::widgets::Content {
            view: &main,
            frame: &frame,
            time: &time,
            locale: &locale,
        };
        view.draw(target, &content)?;
        let img = &image;
        let speaker_edges = (500..540)
            .flat_map(|y| (40..72).map(move |x| img.get_pixel(x, y)[0]))
            .filter(|&v| (10..245).contains(&v))
            .count();
        assert!(speaker_edges > 10);
        Ok(())
    }

    #[test]
    fn clock_and_countdown_rolls_keep_the_timer_redrawing_until_settled() -> Result<()> {
        let mut view = TimerView::new(96, &vnotch_core::i18n::LocaleService::new(&[]))?;
        let mut clock = crate::widgets::NumberFlow::default();
        clock.sync("12:59", '.', (0.0, false));
        clock.sync("13:00", '.', (100.0, false));
        view.clock_flows.push(clock);
        assert!(view.animating(180.0));
        assert!(!view.animating(620.0));
        view.countdown_flow.sync("00:10", '.', (700.0, false));
        view.countdown_flow.sync("00:09", '.', (800.0, false));
        assert!(view.animating(900.0));
        assert!(!view.animating(1400.0));
        Ok(())
    }

    #[test]
    fn input_hit_testing_uses_the_same_centered_advances_as_rendering() -> Result<()> {
        let mut timer = Timer::default();
        timer.press_at(Control::Edit, (0.0, 0), false)?;
        timer.insert_input("12:30", 10.0);
        let mut page = TimerView::new(144, &vnotch_core::i18n::LocaleService::new(&[]))?;
        assert_eq!(page.input_position(&timer, 146.0, 1.5)?, 0);
        assert_eq!(page.input_position(&timer, 520.0, 1.5)?, 5);
        timer.field.select_all("12:30", 30.0);
        timer.delete_input(false, 40.0);
        assert_eq!(page.input_position(&timer, 331.0, 1.5)?, 0);
        Ok(())
    }

    #[test]
    fn completion_clock_keeps_input_and_render_times_in_the_same_domain() {
        let mut actions = CompletionActions::default();
        actions.press(0, 44_000.0, false);
        assert!(actions.restart_pose(44_075.0).0 < 1.0);
        assert_eq!(actions.dismiss_pose(44_075.0), (1.0, 0.0));
        assert_eq!(actions.release(None, 44_080.0, false), None);
        assert_eq!(actions.restart_pose(44_500.0), (1.0, 0.0));
        actions.press(1, 45_000.0, false);
        assert_eq!(actions.release(Some(1), 45_020.0, false), Some(1));
        actions.start_exit(45_020.0, false);
        assert!(actions.exiting() && !actions.finished(45_240.0));
        assert!(actions.exit_waves(45_240.0).2 > 0.0);
        assert!(actions.finished(45_250.0));
        assert_eq!(actions.exit_waves(45_250.0), (0.0, 0.0, 0.0));
    }

    #[test]
    fn completion_action_poses_and_slide_sign_match_spec() {
        let mut actions = CompletionActions::default();
        actions.hover(Some(0), 0.0, false);
        let rh = actions.restart_pose(340.0);
        assert!((rh.0 - 1.18).abs() < 1e-6 && (rh.1 + 32.0).abs() < 1e-6);
        actions.press(0, 350.0, false);
        actions.drag((0.0, 0.0));
        actions.drag((14.0, -8.0));
        assert!(actions.pulls[0].offset(520.0).0 > 0.0);
        let rp = actions.restart_pose(520.0);
        assert!((rp.0 - 0.88).abs() < 1e-6 && (rp.1 + 64.0).abs() < 1e-6);
        assert_eq!(actions.release(Some(0), 530.0, false), Some(0));
        assert_eq!(actions.pulls[0].offset(830.0), (0.0, 0.0));
        let rr = actions.restart_pose(830.0);
        assert!((rr.0 - 1.12).abs() < 1e-6 && (rr.1 + 180.0).abs() < 1e-6);
        actions.hover(Some(1), 850.0, false);
        assert!((actions.dismiss_pose(1190.0).1 - 90.0).abs() < 1e-6);
        actions.start_exit(1200.0, false);
        let (text_a, btn_a, bar_a) = actions.exit_waves(1280.0);
        assert!(text_a < btn_a && btn_a < bar_a);
        assert!(completion_slide(0.0) < -9.0 && completion_slide(360.0).abs() < 0.05);
    }
}

fn completion_slide(t: f64) -> f64 {
    -10.0 * (1.0 - exponential(progress(t, 360.0), 6.0))
}

#[derive(Clone, Copy)]
struct ActionTween {
    scale: ValueTween,
    angle: (f64, f64),
    started: f64,
    dur: f64,
}

impl Default for ActionTween {
    fn default() -> Self {
        Self {
            scale: ValueTween::snap(1.0, Curve::Button),
            angle: (0.0, 0.0),
            started: 0.0,
            dur: 0.0,
        }
    }
}

impl ActionTween {
    fn value(self, now: f64) -> (f64, f64) {
        let dt = now - self.started;
        let angle = if self.dur <= 0.0 || dt >= self.dur + 60.0 {
            self.angle.1
        } else {
            let t = exponential(progress(dt, self.dur + 60.0), 6.0);
            mix(self.angle.0, self.angle.1, t)
        };
        (self.scale.value(now), angle)
    }

    fn set(&mut self, (scale, angle): (f64, f64), (now, dur): (f64, f64)) {
        self.angle = (self.value(now).1, angle);
        self.scale.set_button(scale, now, dur);
        self.started = now;
        self.dur = dur;
    }
}

#[derive(Default)]
pub struct CompletionActions {
    restart: ActionTween,
    dismiss: ActionTween,
    hovered: Option<u8>,
    pub pressed: Option<u8>,
    pulls: [crate::motion::PressBounce; 2],
    surface_hover: HoverFade,
    exit: Option<(f64, bool)>,
}

impl CompletionActions {
    // One full flash period after fade-in, past both staggered button springs.
    pub const STILL_MS: f64 = 360.0 + 1000.0;

    pub fn hit((width, height): (f64, f64), (x, y): (f64, f64)) -> Option<u8> {
        if (y - height / 2.0).abs() > 12.0 {
            return None;
        }
        match width - x {
            36.0..60.0 => Some(0),
            10.0..34.0 => Some(1),
            _ => None,
        }
    }

    pub fn hover_surface(&mut self, (over, reduced): (bool, bool), now: f64) -> bool {
        let duration = if over { 160.0 } else { 220.0 };
        self.surface_hover
            .set_timed(over && !reduced, now, duration)
    }

    pub fn hover_amount(&self, now: f64) -> f64 {
        self.surface_hover.value(now)
    }

    pub fn hover(&mut self, slot: Option<u8>, now: f64, reduced: bool) {
        if self.hovered == slot {
            return;
        }
        self.hovered = slot;
        let ms = |d: f64| if reduced { 0.0 } else { d };
        self.restart.set(
            if slot == Some(0) {
                (1.18, -32.0)
            } else {
                (1.0, 0.0)
            },
            (now, ms(if slot == Some(0) { 280.0 } else { 260.0 })),
        );
        self.dismiss.set(
            if slot == Some(1) {
                (1.18, 90.0)
            } else {
                (1.0, 0.0)
            },
            (now, ms(if slot == Some(1) { 280.0 } else { 260.0 })),
        );
    }

    pub fn press(&mut self, slot: u8, now: f64, reduced: bool) {
        self.pressed = Some(slot);
        self.pulls[usize::from(slot != 0)].hold(now, 1.0, reduced);
        let dur = if reduced { 0.0 } else { 110.0 };
        if slot == 0 {
            self.restart.set((0.88, -64.0), (now, dur));
        } else {
            self.dismiss.set((0.88, 90.0), (now, dur));
        }
    }

    pub fn drag(&mut self, point: (f64, f64)) {
        if let Some(slot) = self.pressed {
            self.pulls[usize::from(slot != 0)].drag(point);
        }
    }

    pub fn release(&mut self, hit: Option<u8>, now: f64, reduced: bool) -> Option<u8> {
        let slot = self.pressed.take()?;
        self.pulls[usize::from(slot != 0)].release(now);
        if Some(slot) != hit {
            self.hovered = Some(slot);
            self.hover(hit, now, reduced);
            return None;
        }
        if slot == 0 {
            let dur = if reduced { 0.0 } else { 240.0 };
            self.restart.set((1.12, -180.0), (now, dur));
        } else {
            let dur = if reduced { 0.0 } else { 200.0 };
            self.dismiss.set((1.12, 90.0), (now, dur));
        }
        Some(slot)
    }

    pub fn restart_pose(&self, now: f64) -> (f64, f64) {
        self.restart.value(now)
    }

    pub fn dismiss_pose(&self, now: f64) -> (f64, f64) {
        self.dismiss.value(now)
    }

    pub fn start_exit(&mut self, now: f64, restart: bool) {
        self.hover_surface((false, false), now);
        self.exit = Some((now, restart));
    }

    pub fn exiting(&self) -> bool {
        self.exit.is_some()
    }

    pub fn is_restart_exit(&self) -> bool {
        self.exit.is_some_and(|(_, restart)| restart)
    }

    pub fn finished(&self, now: f64) -> bool {
        self.exit
            .is_some_and(|(start, restart)| now >= start + if restart { 220.0 } else { 230.0 })
    }

    fn exit_waves(&self, now: f64) -> (f64, f64, f64) {
        let Some((start, restart)) = self.exit else {
            return (1.0, 1.0, 1.0);
        };
        let dt = now - start;
        let wave = |delay: f64, dur: f64| 1.0 - progress(dt - delay, dur).powi(2);
        if restart {
            (1.0, 1.0, wave(0.0, 220.0))
        } else {
            (wave(0.0, 160.0), wave(30.0, 160.0), wave(50.0, 180.0))
        }
    }
}

fn month_length(year: u16, month: u16) -> u16 {
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    match month {
        2 => 28 + u16::from(leap),
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn day_cell(now: &SYSTEMTIME, day: u16, first_day: u16) -> u16 {
    let first = (now.wDayOfWeek + 43 - now.wDay - first_day) % 7;
    first + day - 1
}

struct CalendarLabels {
    first_day: u16,
    week: [String; 7],
    months: [String; 12],
}

pub(crate) fn locale_value(culture: &[u16], field: u32) -> Result<String> {
    let mut buf = [0u16; 96];
    // SAFETY: The caller supplies a terminated locale name. Capacity is in UTF-16 units.
    let length = unsafe {
        GetLocaleInfoEx(
            culture.as_ptr(),
            field,
            buf.as_mut_ptr(),
            i32::try_from(buf.len())?,
        )
    };
    if length == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(String::from_utf16_lossy(
        &buf[..usize::try_from(length - 1)?],
    ))
}

impl CalendarLabels {
    fn new(language: &str) -> Result<Self> {
        let culture = crate::widgets::calendar_culture(language);
        // Win32 numbers weekdays from Monday. SYSTEMTIME uses Sunday as day zero.
        let monday_index = locale_value(&culture, LOCALE_IFIRSTDAYOFWEEK)?.parse::<u16>()? % 7;
        let mut labels = Self {
            first_day: (monday_index + 1) % 7,
            week: Default::default(),
            months: Default::default(),
        };
        for (index, name) in labels.week.iter_mut().enumerate() {
            let weekday = (u32::from(monday_index) + u32::try_from(index)?) % 7;
            *name = locale_value(&culture, LOCALE_SABBREVDAYNAME1 + weekday)?;
        }
        for (index, month) in labels.months.iter_mut().enumerate() {
            *month =
                locale_value(&culture, LOCALE_SMONTHNAME1 + u32::try_from(index)?)?.to_uppercase();
        }
        Ok(labels)
    }
}

const INPUT_WIDTH: f64 = 352.0;

fn input_advance(font: &mut Font, text: &str, scale: f64) -> Result<f64> {
    if text.is_empty() {
        return Ok(0.0);
    }
    Ok(font.label(text, 28.0)?.advance / scale)
}

fn input_layout(font: &mut Font, timer: &Timer, text: &str, scale: f64) -> Result<(f64, f64, f64)> {
    let width = input_advance(font, text, scale)?;
    let caret = timer.field.caret_pos(text);
    let advance = input_advance(font, &text[..caret], scale)?;
    let overflow = (width - INPUT_WIDTH).max(0.0);
    let scroll = (advance - INPUT_WIDTH + 1.0).clamp(0.0, overflow);
    Ok((331.0 + overflow / 2.0 - scroll, width, advance))
}

pub struct TimerView {
    calendar: CalendarLabels,
    pub clock: ClockFace,
    font: Font,
    sounds: Vec<String>,
    sync: String,
    countdown_flow: crate::widgets::NumberFlow,
    clock_flows: Vec<crate::widgets::NumberFlow>,
}

impl TimerView {
    pub fn new(dpi: u32, locale: &vnotch_core::i18n::LocaleService) -> Result<Self> {
        let sounds = NOISE_CATALOG
            .iter()
            .map(|e| locale.get(e.loc_key))
            .collect();
        Ok(Self {
            calendar: CalendarLabels::new(&locale.current_culture())?,
            clock: ClockFace::new(150.0, false)?,
            font: Font::new(dpi)?,
            sounds,
            sync: locale.get("whitenoise.sync"),
            countdown_flow: crate::widgets::NumberFlow::default(),
            clock_flows: Vec::new(),
        })
    }

    pub fn animating(&self, now: f64) -> bool {
        self.countdown_flow.animating(now)
            || self.clock_flows.iter().any(|flow| flow.animating(now))
    }

    pub fn input_position(&mut self, timer: &Timer, x: f64, scale: f64) -> Result<usize> {
        let text = timer.input().unwrap_or_default();
        let (center, width, _) = input_layout(&mut self.font, timer, text, scale)?;
        let left = center - width / 2.0;
        let mut prev = 0.0;
        for (index, ch) in text.char_indices() {
            let end = index + ch.len_utf8();
            let advance = input_advance(&mut self.font, &text[..end], scale)?;
            if x < left + f64::midpoint(prev, advance) {
                return Ok(index);
            }
            prev = advance;
        }
        Ok(text.len())
    }

    fn draw_completion_action(
        (actions, canvas, now): (&CompletionActions, &mut Canvas<'_>, f64),
        (width, height, ms, opacity): (f64, f64, f64, f64),
        (slot, delay, offset, wave): (u8, i32, f64, f64),
        exit_y: f64,
    ) {
        let t = ms - f64::from(delay);
        let fade = 1.0 - (1.0 - (t / 360.0).clamp(0.0, 1.0)).powi(2);
        let (scale, angle) = if slot == 0 {
            actions.restart_pose(now)
        } else {
            actions.dismiss_pose(now)
        };
        let origin = canvas.target.origin;
        let mut pen = canvas.clock();
        let item_y = height / 2.0 + completion_slide(t) + exit_y;
        let (dx, dy) = actions.pulls[usize::from(slot)].offset(now);
        pen.center = (
            (origin.0 + width - offset + dx) * pen.scale,
            (origin.1 + item_y + dy) * pen.scale,
        );
        pen.scale *= (0.68 + 0.32 * spring_scale_ease(progress(t, 420.0))) * scale;
        pen.opacity = opacity * fade * wave;
        if slot == 0 {
            restart_icon(&mut pen, angle);
        } else {
            let (sin, cos) = angle.to_radians().sin_cos();
            let rot = |x: f64, y: f64| (x * cos - y * sin, x * sin + y * cos);
            pen.stroke(rot(-5.0, -5.0), rot(5.0, 5.0), (2.2, WHITE));
            pen.stroke(rot(5.0, -5.0), rot(-5.0, 5.0), (2.2, WHITE));
        }
    }

    pub fn completion(
        &mut self,
        mut target: Target<'_>,
        (frame, actions, glass): (&super::motion::Frame, &CompletionActions, bool),
        ms: f64,
    ) -> Result<()> {
        let (width, height) = (frame.width, frame.height);
        let fade = 1.0 - (1.0 - progress(ms, 220.0)).powi(2);
        let (text, buttons, overlay) = actions.exit_waves(frame.now);
        target.origin.1 +=
            -10.0 * (1.0 - exponential(progress(ms, 300.0), 6.0)) + 18.0 * (1.0 - overlay);
        let y = height / 2.0 + completion_slide(ms) - 8.0 * (1.0 - text);
        let flash = ((ms - 360.0).max(0.0) % 1000.0 - 500.0).abs() / 500.0;
        let opacity = target.opacity * overlay;
        let mut canvas = Canvas {
            target,
            font: &mut self.font,
        };
        canvas.target.opacity = opacity * fade * text * (0.2 + 0.8 * flash);
        let half = canvas.font.label("00:00", 15.0)?.advance / (2.0 * canvas.target.scale);
        let scale = 0.82 + 0.18 * spring_scale_ease(progress(ms, 420.0));
        let em = 15.0 * f32::from(super::render::byte(scale * 100.0)) / 100.0;
        let ink = if glass { WHITE } else { [255, 155, 61] };
        canvas.label("00:00", (14.0 + half, y), (em, ink))?;
        for (slot, delay, offset) in [(0u8, 55, 48.0), (1u8, 105, 22.0)] {
            Self::draw_completion_action(
                (actions, &mut canvas, frame.now),
                (width, height, ms, opacity),
                (slot, delay, offset, buttons),
                -6.0 * (1.0 - buttons),
            );
        }
        Ok(())
    }

    fn draw_clock_section(
        (clock_flows, clock): (&mut Vec<crate::widgets::NumberFlow>, &ClockFace),
        canvas: &mut Canvas<'_>,
        content: &crate::widgets::Content<'_>,
        timing: (f64, bool),
    ) -> Result<()> {
        let style = content.view.settings.clock_page_style.as_str();
        if matches!(style, "digital" | "wordclock") {
            return content.text_clock_flow(
                canvas,
                (crate::widgets::ClockSlot::Timer, clock_flows),
                timing,
            );
        }
        clock_flows.clear();
        let mut pen = canvas.clock();
        pen.scale *= content.frame.timer.extra.unfold.clock_scale;
        clock.paint(&mut pen, content.time);
        Ok(())
    }

    pub fn draw(
        &mut self,
        target: Target<'_>,
        content: &crate::widgets::Content<'_>,
    ) -> Result<()> {
        let (timer, time, pose) = (&content.view.timer, content.time, &content.frame.timer);
        let accent = crate::settings_view::dialog_palette(&content.view.settings.accent_color)[0];
        let mut canvas = Canvas {
            target,
            font: &mut self.font,
        };
        let (base_origin, base_opacity) = (canvas.target.origin, canvas.target.opacity);
        let unfold = pose.extra.unfold;
        canvas.target.opacity = base_opacity * unfold.header.0;
        canvas.target.origin = (base_origin.0, base_origin.1 + unfold.header.1);
        canvas.calendar(time, &self.calendar)?;
        let timing = (pose.extra.now, content.view.reduced());
        Self::draw_clock_section(
            (&mut self.clock_flows, &self.clock),
            &mut canvas,
            content,
            timing,
        )?;
        let glass = content
            .view
            .settings
            .notch_style
            .eq_ignore_ascii_case("liquidglass");
        canvas.target.opacity = base_opacity * unfold.controls.0;
        canvas.target.origin = (base_origin.0, base_origin.1 + unfold.controls.1);
        canvas.controls_flow(
            (timer, pose),
            &mut self.countdown_flow,
            (timing.0, timing.1, glass),
        )?;
        canvas.target.opacity = base_opacity * unfold.noise.0;
        canvas.target.origin = (base_origin.0, base_origin.1 + unfold.noise.1);
        canvas.ambient(timer, pose, (&self.sounds, &self.sync, accent, glass))?;
        Ok(())
    }
}

fn restart_icon(pen: &mut ClockCanvas<'_>, angle_deg: f64) {
    let stroke = (2.1, [255, 155, 61]);
    pen.stroke_arc(6.2, (-135.0 + angle_deg, 310.0), stroke);
    let (sin, cos) = angle_deg.to_radians().sin_cos();
    let rot = |x: f64, y: f64| (x * cos - y * sin, x * sin + y * cos);
    pen.stroke_over(rot(-5.5, -7.2), rot(-5.5, -2.5), stroke);
    pen.stroke_over(rot(-5.5, -2.5), rot(-1.0, -2.5), stroke);
}

impl Canvas<'_> {
    fn clock(&mut self) -> ClockCanvas<'_> {
        let target = &mut self.target;
        ClockCanvas {
            image: target.image,
            clip: target.clip,
            center: (
                (target.origin.0 + 95.0) * target.scale,
                (target.origin.1 + 129.0) * target.scale,
            ),
            scale: target.scale,
            opacity: target.opacity,
        }
    }

    fn calendar(&mut self, time: &SYSTEMTIME, labels: &CalendarLabels) -> Result<()> {
        let month = time.wMonth.clamp(1, 12);
        let title = &labels.months[usize::from(month - 1)];
        let half = self.font.label(title, 15.0)?.advance / (2.0 * self.target.scale);
        self.label(title, (212.28 + half, 42.95), (15.0, ACCENT))?;
        let column = |cell: u16| 196.0 + (f64::from(cell % 7) + 0.5) * 384.0 / 7.0;
        for index in 0..7 {
            self.label(
                &labels.week[usize::from(index)],
                (column(index), 64.36),
                (12.5, WHITE),
            )?;
        }
        for day in 1..=month_length(time.wYear, month) {
            let cell = day_cell(time, day, labels.first_day);
            let x = column(cell);
            let y = 78.816_667 + (f64::from(cell / 7) + 0.5) * 145.183_333 / 6.0 + 1.4;
            if day == time.wDay {
                self.fill([x - 11.0, y - 11.0, 22.0, 22.0], 11.0, ACCENT);
            }
            self.label(&day.to_string(), (x, y), (13.0, WHITE))?;
        }
        Ok(())
    }

    fn controls_flow(
        &mut self,
        (timer, pose): (&Timer, &TimerPose),
        flow: &mut crate::widgets::NumberFlow,
        (now, reduced, glass): (f64, bool, bool),
    ) -> Result<()> {
        if glass {
            self.glass_box([20.0, 236.0, 560.0, 58.0], 16.0, (0.25, 0.15));
        } else {
            self.fill([20.0, 236.0, 560.0, 58.0], 16.0, [35; 3]);
            self.gradient([21.0, 237.0, 558.0, 56.0], 15.0, ([20; 3], [9; 3], [21; 3]));
        }
        let origin = self.target.origin;
        self.target.origin = (
            origin.0 + pose.reset_offset.0,
            origin.1 + pose.reset_offset.1,
        );
        let reset = crate::dialogs::scaled_rect([33.0, 245.0, 40.0, 40.0], pose.reset_scale);
        let rr = reset[2].min(reset[3]) * 0.5;
        let border = blend_rgb([60; 3], [94; 3], pose.reset_hover);
        let surface = blend_rgb([34; 3], [46; 3], pose.reset_hover);

        if glass {
            self.glass_outline(reset, rr, border);
        } else {
            self.fill(reset, rr, border);
            self.fill(
                [
                    reset[0] + 1.0,
                    reset[1] + 1.0,
                    reset[2] - 2.0,
                    reset[3] - 2.0,
                ],
                (rr - 1.0).max(0.0),
                surface,
            );
        }
        let sq = 11.0 * pose.reset_scale;
        self.fill(
            [53.0 - sq * 0.5, 265.0 - sq * 0.5, sq, sq],
            2.5 * pose.reset_scale,
            [235; 3],
        );
        self.target.origin = (origin.0 + pose.play_offset.0, origin.1 + pose.play_offset.1);
        self.play_button(pose);
        self.target.origin = origin;
        self.display((timer, pose), flow, (now, reduced, glass))?;
        self.steps(timer.held, pose, glass);
        Ok(())
    }

    fn display(
        &mut self,
        (timer, pose): (&Timer, &TimerPose),
        flow: &mut crate::widgets::NumberFlow,
        (now, reduced, glass): (f64, bool, bool),
    ) -> Result<()> {
        let state = timer.state();
        let base_border = blend_rgb([52; 3], AMBER, pose.border_edit);
        let base_border = blend_rgb(base_border, ACCENT, pose.border_error);
        let border = blend_rgb(base_border, AMBER, pose.border_flash);
        let sx = pose.shake_x;
        let field = [139.0 + sx, 242.0, 384.0, 46.0];
        if glass {
            self.glass_outline(field, 13.0, border);
        } else {
            self.fill(field, 13.0, border);
            self.gradient(
                [140.0 + sx, 243.0, 382.0, 44.0],
                12.0,
                ([11; 3], [8; 3], [5; 3]),
            );
        }
        let text = timer.visible_input(now).map_or_else(
            || format_remaining_ticks(state.remaining_ticks),
            str::to_owned,
        );
        let disp = (sx, pose.digit_flash, pose.extra.carousel);
        self.duration_text((timer, &text), disp, (flow, now, reduced))?;
        let saved_opacity = self.target.opacity;
        self.target.opacity = saved_opacity * pose.track_alpha.clamp(0.0, 1.0);
        self.neutral_fill([154.0 + sx, 277.0, 354.0, 3.0], 1.5, (26, glass));
        let length = pose.progress.clamp(0.0, 1.0) * 354.0;
        if length > 0.0 {
            self.fill([154.0 + sx, 277.0, length, 3.0], 1.5, AMBER);
        }
        if pose.dot_alpha > 0.01 {
            self.target.opacity = saved_opacity * pose.track_alpha.clamp(0.0, 1.0) * pose.dot_alpha;
            self.fill([151.5 + sx + length, 276.0, 5.0, 5.0], 2.5, [255, 194, 74]);
        }
        self.target.opacity = saved_opacity;
        Ok(())
    }

    fn duration_text(
        &mut self,
        (timer, text): (&Timer, &str),
        (shift_x, digit_flash, carousel): (f64, f64, super::timer::EditCarouselPose),
        (flow, now, reduced): (&mut crate::widgets::NumberFlow, f64, bool),
    ) -> Result<()> {
        let (center, width, advance) = input_layout(self.font, timer, text, self.target.scale)?;
        let x = center + shift_x;
        let clip = self.target.clip;
        if width > INPUT_WIDTH {
            self.clip_editor();
        }
        let ink = blend_rgb(WHITE, [255, 201, 133], digit_flash);
        let saved = self.target.opacity;
        if carousel.digits_alpha > 0.01 {
            let digits = format_remaining_ticks(timer.state().remaining_ticks);
            let em = 28.0 * f32::from(super::render::byte(carousel.digits_scale * 100.0)) / 100.0;
            self.target.opacity = saved * carousel.digits_alpha;
            flow.sync(&digits, '.', (now, reduced));
            flow.draw(
                self,
                (331.0 + shift_x, 262.5 + carousel.digits_y, em, ink),
                (now, 0),
            )?;
        }
        if carousel.input_alpha > 0.01 && timer.visible_input(now).is_some() {
            self.target.opacity = saved * carousel.input_alpha;
            self.duration_input_text(
                (timer, text),
                (x, width, advance, ink),
                (carousel.input_y, carousel.input_scale, now, reduced),
            )?;
        }
        self.target.opacity = saved;
        self.target.clip = clip;
        Ok(())
    }

    fn duration_input_text(
        &mut self,
        (timer, text): (&Timer, &str),
        (x, width, advance, ink): (f64, f64, f64, [u8; 3]),
        (input_y, input_scale, now, reduced): (f64, f64, f64, bool),
    ) -> Result<()> {
        let em = 28.0 * f32::from(super::render::byte(input_scale * 100.0)) / 100.0;
        let left = x - width / 2.0;
        let selected = timer.field.selection(text);
        if !selected.is_empty() {
            let start = input_advance(self.font, &text[..selected.start], self.target.scale)?;
            let end = input_advance(self.font, &text[..selected.end], self.target.scale)?;
            self.fill(
                [left + start, 246.0 + input_y, end - start, 33.0],
                1.0,
                [104, 60, 5],
            );
        } else if timer.input().is_some() && timer.field.caret_alpha(now, reduced) > 0.0 {
            self.fill([left + advance, 248.0 + input_y, 1.0, 28.0], 0.5, AMBER);
        }
        if !text.is_empty() {
            self.label(text, (x, 262.5 + input_y), (em, ink))?;
        }
        Ok(())
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Clip bounds saturate at zero and intersect the page"
    )]
    fn clip_editor(&mut self) {
        let target = &mut self.target;
        let pixel = |x: f64| ((target.origin.0 + x) * target.scale).round() as u32;
        target.clip.left = target.clip.left.max(pixel(153.0));
        target.clip.right = target.clip.right.min(pixel(510.0));
    }

    fn play_button(&mut self, pose: &TimerPose) {
        let rect = crate::dialogs::scaled_rect([81.0, 242.0, 46.0, 46.0], pose.play_scale);
        let radius = rect[2].min(rect[3]) * 0.5;
        let morph = pose.play_morph.clamp(0.0, 1.0);
        let shadow_color = blend_rgb(AMBER, [230, 82, 70], morph);
        self.play_shadow(rect, shadow_color);
        let colors = (
            blend_rgb([255, 160, 51], [240, 98, 85], morph),
            blend_rgb([255, 141, 25], [227, 86, 73], morph),
            blend_rgb([255, 122, 0], [212, 69, 56], morph),
        );
        self.gradient(rect, radius, colors);
        self.play_glyphs(pose.play_scale, morph);
    }

    fn play_glyphs(&mut self, button_scale: f64, morph: f64) {
        if morph < 0.999 {
            let alpha = 1.0 - morph;
            let zoom = button_scale * (0.3 + 0.7 * alpha);
            let mut pen = self.local_clock((104.0, 265.0), zoom, alpha);
            pen.fill_rounded_polygon(
                &[(-4.8, -6.2), (6.6, 0.0), (-4.8, 6.2)],
                1.6,
                [255, 197, 132],
            );
        }
        if morph > 0.001 {
            let zoom = button_scale * (0.3 + 0.7 * morph);
            let mut pen = self.local_clock((104.0, 265.0), zoom, morph);
            for dx in [-5.0, 5.0] {
                pen.stroke_over((dx, -6.75), (dx, 6.75), (3.5, WHITE));
            }
        }
    }

    fn local_clock(&mut self, center: (f64, f64), zoom: f64, opacity: f64) -> ClockCanvas<'_> {
        let target = &mut self.target;
        ClockCanvas {
            image: target.image,
            clip: target.clip,
            center: (
                (target.origin.0 + center.0) * target.scale,
                (target.origin.1 + center.1) * target.scale,
            ),
            scale: target.scale * zoom,
            opacity: target.opacity * opacity,
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "The shadow bounds saturate at zero and are clipped by the target"
    )]
    fn play_shadow(&mut self, rect: crate::canvas::Rect, tint: Color) {
        let radius = rect[2].min(rect[3]) * 0.5;
        let (inset_x, inset_y) = (rect[2] * 0.5 - radius, rect[3] * 0.5 - radius);
        let scale = self.target.scale;
        let cx = (self.target.origin.0 + 104.0) * scale;
        let cy = (self.target.origin.1 + 265.0) * scale;
        let outer = radius + 16.0;
        let extent = (outer + inset_x.max(inset_y)) * scale;
        let clip = self.target.clip;
        let r_min_sq = (radius - 1.0).max(0.0).powi(2);
        let r_max_sq = outer * outer;
        let y0 = ((cy - extent) as u32).max(clip.top);
        let y1 = ((cy + extent).ceil() as u32).min(clip.bottom);
        let x0 = ((cx - extent) as u32).max(clip.left);
        let x1 = ((cx + extent).ceil() as u32).min(clip.right);
        for row in y0..y1 {
            let dy = (((f64::from(row) + 0.5 - cy) / scale).abs() - inset_y).max(0.0);
            let dy_sq = dy * dy;
            for col in x0..x1 {
                let dx = (((f64::from(col) + 0.5 - cx) / scale).abs() - inset_x).max(0.0);
                let r_sq = dx * dx + dy_sq;
                if r_sq <= r_min_sq || r_sq > r_max_sq {
                    continue;
                }
                let edge = r_sq.sqrt() - radius;
                self.target
                    .blend((col, row), tint, 0.4 / (1.0 + (0.32 * edge).exp()));
            }
        }
    }

    fn steps(&mut self, held: Control, pose: &TimerPose, glass: bool) {
        let dim = pose.step_alpha.clamp(0.4, 1.0);
        let scale_rgb = |c: Color| c.map(|v| super::render::byte(f64::from(v) * dim));
        let field = [533.0, 242.0, 34.0, 46.0];
        if glass {
            self.glass_outline(field, 13.0, scale_rgb([54; 3]));
        } else {
            self.fill(field, 13.0, scale_rgb([54; 3]));
            self.fill([534.0, 243.0, 32.0, 44.0], 12.0, scale_rgb([33; 3]));
        }
        for (slot, dir, top) in [(0, 1, 243.0), (1, -1, 266.0)] {
            let active = if held == Control::Step(dir) {
                1.0
            } else {
                (pose.step_hover[slot] * 0.35 + pose.step_flash[slot] * 0.85).clamp(0.0, 1.0)
            };
            if active > 0.01 {
                let hi = blend_rgb(scale_rgb([33; 3]), scale_rgb([65; 3]), active);
                let saved = self.target.opacity;
                if glass {
                    self.target.opacity *= active;
                }
                let button = pose.step_buttons[slot];
                self.neutral_fill(
                    button.rect([534.0, top, 32.0, 21.0]),
                    button.radius(10.0),
                    (hi[0], glass),
                );
                self.target.opacity = saved;
            }
        }
        self.neutral_fill(
            [538.0, 265.0, 24.0, 1.0],
            0.5,
            (scale_rgb([58; 3])[0], glass),
        );
        let glyph = scale_rgb([235; 3]);
        self.fill(
            pose.step_buttons[0].rect([549.25, 248.0, 1.5, 11.0]),
            0.75,
            glyph,
        );
        for (button, y) in pose.step_buttons.iter().zip([253.0, 276.0]) {
            self.fill(button.rect([544.5, y, 11.0, 1.5]), 0.75, glyph);
        }
    }

    fn ambient(
        &mut self,
        timer: &Timer,
        pose: &TimerPose,
        (sounds, sync, accent, glass): (&[String], &str, Color, bool),
    ) -> Result<()> {
        self.ambient_chips(timer.noise.playing_kind, pose, (sounds, accent, glass))?;
        self.ambient_volume(pose, accent, glass);
        self.speaker(pose);
        let base = [42; 3];
        let track = blend_rgb(if glass { WHITE } else { base }, accent, pose.sync_pos);
        let track = blend_rgb(track, [235; 3], pose.sync_hover * 0.15);
        let toggle = pose.sync_button.rect([466.0, 341.0, 28.0, 16.0]);
        let saved = self.target.opacity;
        if glass {
            let idle = blend_rgb(base, [235; 3], pose.sync_hover * 0.15);
            self.target.opacity *= mix(f64::from(idle[0]) / 255.0, 1.0, pose.sync_pos);
        }
        self.fill(toggle, toggle[3] * 0.5, track);
        self.target.opacity = saved;
        let pad = toggle[3] / 8.0;
        let side = toggle[3] - pad * 2.0;
        let x = toggle[0] + pad + (toggle[2] - toggle[3]) * pose.sync_pos;
        let knob = crate::motion::liquid_thumb([x, toggle[1] + pad, side, side], pose.sync_pos);
        self.fill(knob, side * 0.5, WHITE);
        self.label(sync, (539.5, 349.0), (11.0, [224; 3]))
    }

    fn ambient_pill(&mut self, pose: &TimerPose, accent: Color, saved: f64, playing: i32) {
        let Some(pill_x) = pose.chip_pill_x else {
            return;
        };
        if pose.chip_pill_alpha <= 0.01 {
            return;
        }
        let (psx, psy) = pose.chip_pill_scale;
        let (w, h) = (66.0 * psx, 26.0 * psy);
        let (dx, dy) = usize::try_from(playing)
            .ok()
            .and_then(|i| pose.chip_offset.get(i))
            .copied()
            .unwrap_or_default();
        let cx = pill_x + 33.0 + dx;
        let radius = 13.0 * psx.min(psy);
        let rect = [cx - w * 0.5, 315.0 + dy - h * 0.5, w, h];
        let pulse = pose.extra.chip_pulse;
        let pill_color = blend_rgb(accent, WHITE, (pulse * 1.5).clamp(0.0, 0.35));
        self.target.opacity = saved * pose.chip_pill_alpha;
        self.fill(rect, radius, pill_color);
        if pulse > 0.005 {
            self.target.opacity = saved * pose.chip_pill_alpha * pulse;
            self.fill(rect, radius, WHITE);
        }
        self.target.opacity = saved;
    }

    fn ambient_chips(
        &mut self,
        playing: i32,
        pose: &TimerPose,
        (sounds, accent, glass): (&[String], Color, bool),
    ) -> Result<()> {
        for (i, entry) in NOISE_CATALOG.iter().enumerate() {
            let x = 22.0 + f64::from(entry.kind) * 70.0;
            let bg = blend_rgb([18; 3], [32; 3], pose.chip_hover[i]);
            let (dx, dy) = pose.chip_offset[i];
            self.neutral_fill([x + dx, 302.0 + dy, 66.0, 26.0], 13.0, (bg[0], glass));
        }
        let saved = self.target.opacity;
        self.ambient_pill(pose, accent, saved, playing);
        for (i, (entry, label)) in NOISE_CATALOG.iter().zip(sounds).enumerate() {
            let x = 22.0 + f64::from(entry.kind) * 70.0;
            let fg = if playing == entry.kind {
                [0; 3]
            } else {
                [228, 230, 235]
            };
            let em = if (pose.chip_scale[i] - 1.0).abs() > 0.005 {
                11.0 * f32::from(super::render::byte(pose.chip_scale[i] * 100.0)) / 100.0
            } else {
                11.0
            };
            self.target.opacity = saved * pose.extra.chip_opacity[i].clamp(0.0, 1.0);
            let (dx, dy) = pose.chip_offset[i];
            self.label(label, (x + 33.0 + dx, 315.0 + dy), (em, fg))?;
        }
        self.target.opacity = saved;
        Ok(())
    }

    fn ambient_volume(&mut self, pose: &TimerPose, accent: Color, glass: bool) {
        let volume = pose.vol_fill.clamp(0.0, 1.0);
        let (sx, sy, anchor) = pose.vol_overscroll;
        let radius = (2.0 + 1.2 * pose.vol_hover) * sy;
        let pivot = 62.0 + 389.5 * anchor;
        let left = pivot + (62.0 - pivot) * sx;
        let width = 389.5 * sx;
        let fill = width * volume;
        self.neutral_fill(
            [left, 349.0 - radius, width, radius * 2.0],
            radius,
            (34, glass),
        );
        if fill > 0.0 {
            self.fill([left, 349.0 - radius, fill, radius * 2.0], radius, accent);
        }
        if pose.vol_hover > 0.01 {
            let saved = self.target.opacity;
            let dot = 4.5 + 1.5 * pose.vol_hover;
            self.target.opacity = saved * pose.vol_hover;
            self.fill(
                [left + fill - dot, 349.0 - dot, dot * 2.0, dot * 2.0],
                dot,
                WHITE,
            );
            self.target.opacity = saved;
        }
    }

    fn speaker(&mut self, pose: &TimerPose) {
        let morph = pose.mute_morph.clamp(0.0, 1.0);
        let ink = blend_rgb(WHITE, [140; 3], morph);
        let speaker_alpha = mix(1.0, 0.55, morph);
        let base_opacity = self.target.opacity * speaker_alpha;
        let (dx, dy) = pose.speaker_offset;
        let mut pen = self.local_clock((37.5 + dx, 349.0 + dy), pose.speaker_scale, speaker_alpha);
        let horn = [
            (-6.2, -2.6),
            (-2.6, -2.6),
            (2.2, -6.4),
            (2.2, 6.4),
            (-2.6, 2.6),
            (-6.2, 2.6),
        ];
        pen.fill_rounded_polygon(&horn, 0.65, ink);
        if morph < 0.99 {
            pen.opacity = base_opacity * (1.0 - morph);
            pen.stroke_arc(4.2, (-42.0, 84.0), (1.7, WHITE));
        }
        if morph > 0.01 {
            pen.opacity = base_opacity * morph;
            let r = 2.6 * morph;
            pen.stroke_over((4.6 - r, -r), (4.6 + r, r), (1.6, ink));
            pen.stroke_over((4.6 - r, r), (4.6 + r, -r), (1.6, ink));
        }
    }
}
