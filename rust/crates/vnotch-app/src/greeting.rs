//! Startup handwriting from MainWindow.Greeting.cs. Sample the original cubic
//! paths by arc length, as WPF does for its animated dash offset.
use crate::Result;
use crate::clock::ClockCanvas;
use crate::motion::{Frame, exponential, mix, progress};
use vnotch_core::settings::NotchSettings;

use crate::settings_view::entrance::MORPH_MS;
const APPEAR: f64 = 400.0;
const WRITE: f64 = APPEAR + 600.0;
const HOLD: f64 = 1500.0;
const FADE: f64 = 500.0;
const COLLAPSE: f64 = 500.0;
const RESTORE: f64 = 300.0;
const HELLO: [(f64, f64); 2] = [(0.0, 900.0), (700.0, 3000.0)];
const XIN_CHAO: [(f64, f64); 10] = [
    (0.0, 110.0),
    (130.0, 230.0),
    (340.0, 210.0),
    (520.0, 150.0),
    (640.0, 400.0),
    (1010.0, 520.0),
    (1490.0, 500.0),
    (1950.0, 560.0),
    (2460.0, 900.0),
    (3420.0, 480.0),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_launch_uses_settings_controls_then_replays_hello() -> Result<()> {
        let data = NotchSettings {
            personalization_pending: true,
            ..Default::default()
        };
        let mut greeting = Startup::new(&data)?;
        greeting.advance(0.0);
        assert!(greeting.panel().is_some());
        assert!(greeting.handwriting_time(WRITE + HOLD) < WRITE);
        let mut answer = None;
        for (now, yes) in [(10000.0, true), (12000.0, false), (14000.0, true)] {
            greeting.advance(now);
            let survey = greeting.survey.as_mut().unwrap();
            survey.draw(96, &data, now)?;
            survey.draw(96, &data, now + 1000.0)?;
            let view = &survey.ui.as_ref().unwrap().view;
            let (rect, _) = view
                .find_hit(|action| matches!(action, Action::Save(value) if value == yes))
                .unwrap();
            let point = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
            assert!(survey.ready());
            assert!(survey.hover(Some(point)));
            survey.press();
            survey.hover(None);
            assert!(survey.release(now + 1000.0).is_none());
            assert!(survey.hover(Some(point)));
            survey.press();
            answer = survey.release(now + 1000.0);
        }
        assert_eq!(answer, Some((false, true)));
        let replay = 15000.0 + entrance::CLOSE_MS;
        assert!(greeting.panel_progress(15000.0 + entrance::CLOSE_MS / 2.0) > 0.9);
        greeting.advance(replay);
        assert!(greeting.panel().is_none());
        let mut frame = Frame::default();
        let (width, height, radius) = Frame::initial_bounds(false, &data);
        assert!(greeting.apply(&mut frame, (&data, false), replay));
        assert_eq!(
            (frame.width, frame.height, frame.radius),
            (width, height, radius)
        );
        assert!(frame.morphing);
        let writing = replay + MORPH_MS;
        assert!(greeting.apply(&mut frame, (&data, false), replay + MORPH_MS / 2.0));
        assert!(frame.width > (width + frame.expanded_width()) / 2.0);
        assert!(frame.width < frame.expanded_width());
        assert!(greeting.apply(&mut frame, (&data, false), writing));
        assert!((frame.width - frame.expanded_width()).abs() < 1e-8);
        assert!(!frame.morphing);
        assert_eq!(greeting.handwriting_time(writing), WRITE);
        assert!(greeting.blocked(16000.0));
        assert!(greeting.finished(24000.0));
        Ok(())
    }

    #[test]
    fn handwriting_uses_all_xaml_strokes_and_restores_input_after_collapse() -> Result<()> {
        for (language, count, written) in [("vi", 10, 4900.0), ("en", 2, 4700.0), ("ar", 2, 4700.0)]
        {
            let data = NotchSettings {
                language: language.into(),
                enable_hello_greeting: true,
                ..Default::default()
            };
            let greeting = Startup::new(&data)?;
            assert_eq!(greeting.strokes.len(), count);
            assert!(greeting.strokes.iter().all(|stroke| stroke.length > 0.0));
            assert_eq!(greeting.pause(written), Some(HOLD));
            let mut frame = Frame {
                widget: true,
                ..Default::default()
            };
            let restore = written + HOLD + FADE + COLLAPSE;
            assert!(greeting.apply(&mut frame, (&data, false), WRITE));
            assert!((frame.width - frame.expanded_width()).abs() < 1e-8);
            assert!(greeting.blocked(restore - 1.0));
            assert!(!greeting.blocked(restore));
            assert!(!greeting.finished(restore));
            assert!(!greeting.apply(&mut frame, (&data, false), restore));
            assert!(greeting.finished(restore + RESTORE));
        }
        Ok(())
    }

    #[test]
    fn disabled_handwriting_has_no_hold_and_restore_fades_the_privacy_dot() -> Result<()> {
        let mut settings = NotchSettings {
            enable_hello_greeting: false,
            ..Default::default()
        };
        let disabled = Startup::new(&settings)?;
        assert_eq!(disabled.pause(WRITE), None);
        settings.enable_hello_greeting = true;
        let startup = Startup::new(&settings)?;
        let mut frame = Frame {
            privacy: Some(crate::privacy::Dot {
                color: [0, 0, 0],
                scale: 1.0,
                alpha: 1.0,
                margin: 27.0,
            }),
            ..Default::default()
        };
        assert!(!startup.apply(&mut frame, (&settings, false), startup.restore() + 125.0));
        assert_eq!(frame.privacy.unwrap().alpha, 0.875);
        Ok(())
    }

    #[test]
    fn disabling_greeting_only_runs_the_appear_fade() -> Result<()> {
        let data = NotchSettings {
            enable_hello_greeting: false,
            ..Default::default()
        };
        let greeting = Startup::new(&data)?;
        assert!(!greeting.blocked(0.0));
        assert!((Startup::alpha(200.0) - 0.75).abs() < 1e-9);
        assert!(greeting.finished(APPEAR));
        Ok(())
    }
}

type Point = (f64, f64);

struct Stroke {
    points: Vec<(Point, f64)>,
    length: f64,
    delay: f64,
    duration: f64,
}

const HELLO_PATH_1: &str = "8.69214 166.553C36.2393 151.239 61.3409 131.548 89.8191 98.0295C109.203 75.1488 119.625 49.0228 120.122 31.0026C120.37 17.6036 113.836 7.43883 101.759 7.43883C88.3598 7.43883 79.9231 17.6036 74.7122 40.9363C69.005 66.5793 64.7866 96.0036 54.1166 190.356";
const HELLO_PATH_2: &str = "55.1624 181.135C60.6251 133.114 81.4118 98.0479 107.963 98.0479C123.844 98.0479 133.937 110.703 131.071 128.817C129.457 139.487 127.587 150.405 125.408 163.06C122.869 178.941 130.128 191.348 152.122 191.348C184.197 191.348 219.189 173.523 237.097 145.915C243.198 136.509 245.68 128.073 245.928 119.884C246.176 104.996 237.739 93.8296 222.851 93.8296C203.992 93.8296 189.6 115.17 189.6 142.465C189.6 171.745 205.481 192.341 239.208 192.341C285.066 192.341 335.86 137.292 359.199 75.8585C365.788 58.513 368.26 42.4065 368.26 31.1512C368.26 17.8057 364.042 7.55823 352.131 7.55823C340.469 7.55823 332.777 16.6141 325.829 30.9129C317.688 47.4967 311.667 71.4162 309.203 98.4549C303 166.301 316.896 191.348 349.936 191.348C390 191.348 434.542 135.534 457.286 75.6686C463.803 58.513 466.275 42.4065 466.275 31.1512C466.275 17.8057 462.057 7.55823 450.146 7.55823C438.484 7.55823 430.792 16.6141 423.844 30.9129C415.703 47.4967 409.682 71.4162 407.218 98.4549C401.015 166.301 414.911 191.348 444.416 191.348C473.874 191.348 489.877 165.67 499.471 138.402C508.955 111.447 520.618 94.8221 544.935 94.8221C565.035 94.8221 580.916 109.71 580.916 137.75C580.916 168.768 560.792 192.093 535.362 192.341C512.984 192.589 498.285 174.475 499.774 147.179C501.511 116.907 519.873 94.8221 543.943 94.8221C557.839 94.8221 569.51 100.999 578.682 107.725C603.549 125.866 622.709 114.656 630.047 96.7186";
const VI_PATH_1: &str = "102.233 96.2277C75.6823 127.245 45.1612 158.759 11.4143 190.521";
const VI_PATH_2: &str = "7.69214 116.575C9.67725 105.16 16.8733 95.7311 28.5358 95.7311C40.4465 95.7311 46.8981 105.408 53.3497 124.019C56.7409 133.283 60.1322 142.547 63.5234 151.81C73.689 179.58 81.1988 191.513 100.855 191.513C128.722 191.513 154.043 159.148 161.595 118.502C162.929 111.321 164.774 103.736 166.043 96.2273";
const VI_PATH_3: &str = "166.043 96.2273C163.191 113.101 160.565 126.997 158.92 139.404C157.989 147.592 157.544 154.54 157.596 161.488C157.729 179.354 164.764 191.513 182.695 191.513C209.39 191.513 236.181 159.123 243.73 118.5C245.064 111.321 247.012 103.759 248.139 96.2273";
const VI_PATH_4: &str = "248.139 96.2278C243.424 127.741 239.454 158.759 234.491 190.272";
const VI_PATH_5: &str = "237.873 167.951C244.704 121.32 265.508 94.2422 290.322 94.2422C307.692 94.2422 316.625 106.153 315.136 123.026C313.896 135.681 309.677 150.322 308.685 162.729C307.444 179.85 316.499 191.513 330.769 191.513C348.722 191.513 359.309 179.314 364.143 165.965";
const VI_PATH_6: &str = "535.91 109.876C531.265 100.446 520.943 93.4984 505.459 93.4984C476.516 93.4984 462.044 117.816 462.044 143.374C462.044 171.503 482.265 192.506 511.307 192.506C559.762 192.506 592.902 136.708 621.581 97.8807C640.764 71.9101 649.874 49.2359 650.372 31.1674C650.62 17.7684 644.168 7.60362 632.01 7.60362C618.61 7.60362 610.173 17.7684 604.963 41.1011C599.255 66.7441 595.037 96.1684 584.367 190.521";
const VI_PATH_7: &str = "585.413 181.299C590.677 135.025 611.663 98.2125 638.213 98.2125C654.094 98.2125 664.187 110.868 661.321 128.982C659.708 139.652 656.794 152.059 655.128 164.217C653.102 179.602 658.89 191.513 676.813 191.513C702.178 191.513 717.375 164.077 725.613 135.196";
const VI_PATH_8: &str = "803.871 112.995C799.007 101.8 788.666 94.2423 772.207 94.2423C744.912 94.2423 724.398 121.538 723.052 150.818C721.878 177.617 734.244 192.681 751.857 192.505C776.858 192.255 795.234 167.699 803.437 115.742C804.449 109.332 805.498 102.638 806.51 96.2274";
const VI_PATH_9: &str = "806.51 96.2274C805.486 102.73 804.461 109.232 803.436 115.735C798.955 144.175 796.887 155.395 797.109 162.729C797.628 179.85 803.785 191.513 820.064 191.513C842.563 191.513 860.966 164.721 870.266 138.289C879.653 111.612 891.315 94.9867 915.633 94.9867C935.732 94.9867 951.613 109.875 951.613 137.915C951.613 168.932 931.489 192.257 906.059 192.505C883.681 192.753 868.983 174.639 870.471 147.344C872.208 117.071 890.571 94.9867 914.64 94.9867C928.536 94.9867 940.207 101.164 949.38 107.89C974.247 126.031 993.407 114.82 1000.74 96.8832";
const VI_PATH_10: &str = "763.027 19.3039C768.734 34.6886 780.397 48.3362 792.059 55.5322";

impl Stroke {
    fn geometry(name: &str) -> Result<&'static str> {
        match name {
            "HelloPath1" => Ok(HELLO_PATH_1),
            "HelloPath2" => Ok(HELLO_PATH_2),
            "ViPath1" => Ok(VI_PATH_1),
            "ViPath2" => Ok(VI_PATH_2),
            "ViPath3" => Ok(VI_PATH_3),
            "ViPath4" => Ok(VI_PATH_4),
            "ViPath5" => Ok(VI_PATH_5),
            "ViPath6" => Ok(VI_PATH_6),
            "ViPath7" => Ok(VI_PATH_7),
            "ViPath8" => Ok(VI_PATH_8),
            "ViPath9" => Ok(VI_PATH_9),
            "ViPath10" => Ok(VI_PATH_10),
            _ => Err("Missing greeting path".into()),
        }
    }

    fn cubic_point([start, first, second, end]: [Point; 4], step: i32) -> Point {
        let t = f64::from(step) / 16.0;
        let u = 1.0 - t;
        let cubic =
            |a, b, c, d| u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d;
        (
            cubic(start.0, first.0, second.0, end.0),
            cubic(start.1, first.1, second.1, end.1),
        )
    }

    fn from_xaml(name: &str, (delay, duration): (f64, f64)) -> Result<Self> {
        let data = Self::geometry(name)?;
        let mut values = data
            .split(['C', ' ', ',', '\r', '\n', '\t'])
            .filter(|s| !s.is_empty());
        let mut number = || -> Result<f64> {
            Ok(values
                .next()
                .ok_or("Missing greeting control point")?
                .parse()?)
        };
        let mut previous = (number()?, number()?);
        let mut points = vec![(previous, 0.0)];
        let mut length = 0.0;
        for _ in data.matches('C') {
            let start = previous;
            let first = (number()?, number()?);
            let second = (number()?, number()?);
            let end = (number()?, number()?);
            for step in 1..=16 {
                let point = Self::cubic_point([start, first, second, end], step);
                length += (point.0 - previous.0).hypot(point.1 - previous.1);
                points.push((point, length));
                previous = point;
            }
        }
        Ok(Self {
            points,
            length,
            delay,
            duration,
        })
    }

    fn paint(&self, canvas: &mut ClockCanvas<'_>, time: f64) {
        let t = progress(time - self.delay, self.duration);
        let eased = if t < 0.5 {
            2.0 * t * t
        } else {
            1.0 - 2.0 * (1.0 - t).powi(2)
        };
        let end = self.length * eased;
        for pair in self.points.windows(2) {
            let (a, from) = pair[0];
            let (b, to) = pair[1];
            if from >= end {
                break;
            }
            let fraction = progress(end - from, to - from);
            let tip = (mix(a.0, b.0, fraction), mix(a.1, b.1, fraction));
            canvas.stroke(a, tip, (14.89, crate::canvas::WHITE));
        }
    }
}

use crate::settings_editor::{Action, Editor, Section};
use crate::settings_view::{Personalization, SettingsView, entrance};

struct SurveyUi {
    view: SettingsView,
    editor: Editor,
    dpi: u32,
    last_draw: f64,
}

pub(crate) struct Survey {
    page: Personalization,
    closing_at: Option<f64>,
    visible: bool,
    developer: bool,
    reduced: bool,
    pointer: Option<(f64, f64)>,
    pressed: Option<(crate::canvas::Rect, bool)>,
    ui: Option<Box<SurveyUi>>,
}

impl Survey {
    fn new() -> Self {
        Self {
            page: Personalization::Intro,
            closing_at: None,
            visible: true,
            developer: false,
            reduced: false,
            pointer: None,
            pressed: None,
            ui: None,
        }
    }

    fn ready(&self) -> bool {
        self.visible
            && self.closing_at.is_none()
            && self
                .ui
                .as_ref()
                .is_some_and(|ui| !ui.view.entering() && ui.view.question_visible())
    }

    fn resting(&self) -> bool {
        self.ready()
            && self.ui.as_ref().is_some_and(|ui| {
                !ui.view.turning_page() && !ui.view.controls_moving() && !ui.view.shadow_moving()
            })
    }

    fn hit(&self) -> Option<(crate::canvas::Rect, bool)> {
        let view = &self.ui.as_ref()?.view;
        let (rect, Action::Save(yes)) = view.hit(view.entrance_point(self.pointer?)?)? else {
            return None;
        };
        Some((rect, yes))
    }

    pub fn hover(&mut self, point: Option<(f64, f64)>) -> bool {
        self.pointer = point;
        self.hit().is_some()
    }

    pub fn press(&mut self) {
        self.pressed = self.hit();
    }

    pub fn release(&mut self, now: f64) -> Option<(bool, bool)> {
        let (_, yes) = self.pressed.take().filter(|hit| Some(*hit) == self.hit())?;
        let ui = self.ui.as_mut()?;
        self.pointer = None;
        self.page = match self.page {
            Personalization::Intro => Personalization::Developer,
            Personalization::Developer => {
                self.developer = yes;
                Personalization::Extras
            }
            Personalization::Extras => {
                self.closing_at = Some(now);
                return Some((self.developer, yes));
            }
        };
        ui.view
            .show_question(self.page, ui.editor.data.enable_blur_effects);
        ui.last_draw = now;
        None
    }

    fn replay_at(&self) -> f64 {
        self.closing_at
            .map_or(f64::INFINITY, |start| start + entrance::CLOSE_MS)
    }

    pub fn draw(&mut self, dpi: u32, data: &NotchSettings, now: f64) -> Result<&image::RgbaImage> {
        let (width, height, radius) = Frame::initial_bounds(data.enable_dynamic_island_mode, data);
        if self.ui.as_ref().is_none_or(|ui| ui.dpi != dpi) {
            let mut view = SettingsView::personalization(dpi, self.page)?;
            let editor = Editor::new(data, Section::Appearance);
            view.reduced_motion = self.reduced;
            view.open_from([0.0, -SettingsView::PANEL_HEIGHT, width, height])?;
            view.draw(&editor)?;
            self.ui = Some(Box::new(SurveyUi {
                view,
                editor,
                dpi,
                last_draw: 0.0,
            }));
        }
        let ui = self.ui.as_mut().ok_or("Missing personalization view")?;
        let dt = (now - ui.last_draw).max(0.0) / 1000.0;
        ui.last_draw = now;
        let view = &mut ui.view;
        view.reduced_motion = self.reduced;
        if let Some(start) = self.closing_at {
            if !view.closing() {
                view.close_to([0.0, 0.0, width, height], radius);
                view.advance_close((now - start).max(0.0) / 1000.0);
            } else {
                view.advance_close(dt);
            }
        } else if view.entering() {
            view.advance_entrance(&ui.editor, dt)?;
        } else {
            view.control_input(self.pointer, self.pressed.map(|(rect, _)| rect));
            view.advance_page(&ui.editor, dt)?;
        }
        Ok(view.presented())
    }
}

pub struct Startup {
    survey: Option<Survey>,
    strokes: Vec<Stroke>,
    vietnamese: bool,
    written: f64,
}

impl Startup {
    pub fn new(data: &NotchSettings) -> Result<Self> {
        let vietnamese = vnotch_core::platform::greeting_uses_vietnamese(&data.language);
        let (name, paths): (&str, &[(f64, f64)]) = if vietnamese {
            ("ViPath", &XIN_CHAO)
        } else {
            ("HelloPath", &HELLO)
        };
        let mut strokes = Vec::new();
        let mut written = WRITE;
        if data.enable_hello_greeting || data.personalization_pending {
            for (i, &(delay, duration)) in paths.iter().enumerate() {
                strokes.push(Stroke::from_xaml(
                    &format!("{name}{}", i + 1),
                    (delay, duration),
                )?);
                written = WRITE + delay + duration;
            }
        }
        let survey = data.personalization_pending.then(Survey::new);
        Ok(Self {
            survey,
            strokes,
            vietnamese,
            written,
        })
    }

    pub fn advance(&mut self, now: f64) {
        if let Some(survey) = &mut self.survey {
            survey.visible = now < survey.replay_at();
        }
    }

    pub fn reduce(&mut self) -> bool {
        let Some(survey) = &mut self.survey else {
            return true;
        };
        survey.reduced = true;
        survey.closing_at.is_some()
    }

    pub fn interactive(&mut self, point: Option<(f64, f64)>) -> Option<&mut Survey> {
        let survey = self.survey.as_mut()?;
        survey.pointer = point;
        survey.ready().then_some(survey)
    }

    pub fn panel_progress(&self, now: f64) -> f64 {
        self.panel().map_or(0.0, |survey| {
            survey
                .closing_at
                .map_or(1.0, |start| 1.0 - entrance::contraction(now - start))
        })
    }

    pub fn panel(&self) -> Option<&Survey> {
        self.survey.as_ref().filter(|survey| survey.visible)
    }

    pub fn panel_mut(&mut self) -> Option<&mut Survey> {
        self.survey.as_mut().filter(|survey| survey.visible)
    }

    fn handwriting_time(&self, now: f64) -> f64 {
        let Some(survey) = &self.survey else {
            return now;
        };
        let elapsed = (now - survey.replay_at()).max(0.0);
        if elapsed < MORPH_MS {
            mix(APPEAR, WRITE, elapsed / MORPH_MS)
        } else {
            WRITE + (elapsed - MORPH_MS)
        }
    }

    pub fn alpha(now: f64) -> f64 {
        1.0 - (1.0 - progress(now, APPEAR)).powi(2)
    }

    pub fn pause(&self, now: f64) -> Option<f64> {
        if self.panel().is_some() {
            return self.survey.as_ref().filter(|s| s.resting()).map(|_| HOLD);
        }

        let now = self.handwriting_time(now);
        (!self.strokes.is_empty() && (self.written..self.written + HOLD).contains(&now))
            .then_some(self.written + HOLD - now)
    }

    fn restore(&self) -> f64 {
        let offset = self
            .survey
            .as_ref()
            .map_or(0.0, |survey| survey.replay_at() + MORPH_MS - WRITE);
        offset + self.written + HOLD + FADE + COLLAPSE
    }

    pub fn blocked(&self, now: f64) -> bool {
        !self.strokes.is_empty() && now < self.restore()
    }

    pub fn finished(&self, now: f64) -> bool {
        now >= if self.strokes.is_empty() {
            APPEAR
        } else {
            self.restore() + RESTORE
        }
    }

    pub fn apply(
        &self,
        frame: &mut Frame,
        (data, island): (&NotchSettings, bool),
        now: f64,
    ) -> bool {
        if self.strokes.is_empty() {
            return false;
        }
        if !self.blocked(now) {
            let alpha = 1.0 - (1.0 - progress(now - self.restore(), RESTORE)).powi(3);
            frame.idle_alpha *= alpha;
            if let Some(music) = &mut frame.music {
                music.alpha *= alpha;
                music.cover_alpha *= alpha;
            }
            if let Some(dot) = &mut frame.privacy {
                let restore = progress(now - self.restore(), 250.0);
                dot.alpha *= 1.0 - (1.0 - restore).powi(3);
            }
            return false;
        }
        let collapse = self.restore() - COLLAPSE;
        let elapsed = self.handwriting_time(now);
        let amount = |open, close| {
            if now < collapse {
                if self.survey.is_some() {
                    crate::motion::Curve::AppleOut
                        .sample(progress(elapsed - APPEAR, WRITE - APPEAR))
                } else {
                    exponential(progress(elapsed - APPEAR, open), 6.0)
                }
            } else {
                1.0 - exponential(progress(now - collapse, close), 6.0)
            }
        };
        let (width, height, radius) = Frame::initial_bounds(island, data);
        if self.panel().is_some() {
            *frame = Frame {
                width: SettingsView::PANEL_WIDTH,
                height: SettingsView::PANEL_HEIGHT,
                widget: frame.widget,
                island_morph: Some(0.0),
                ..Default::default()
            };
            return true;
        }
        let (width, height, radius) = crate::motion::liquid_bounds(
            (width, height, radius),
            (
                frame.expanded_width(),
                if island { 154.0 } else { 147.0 },
                24.0,
            ),
            amount(600.0, COLLAPSE),
        );
        *frame = Frame {
            width,
            height,
            radius,
            widget: frame.widget,
            morphing: elapsed < WRITE || now >= collapse,
            ..Default::default()
        };
        true
    }

    pub fn paint(&self, canvas: &mut ClockCanvas<'_>, width: f64, now: f64) {
        if self.panel().is_some() {
            return;
        }
        let now = self.handwriting_time(now);
        if now <= WRITE || now >= self.written + HOLD + FADE {
            return;
        }
        let span = if self.vietnamese { 1009.0 } else { 638.0 };
        canvas.scale *= ((width - 80.0) / span).clamp(0.0, 0.3);
        canvas.center.0 -= span * 0.5 * canvas.scale;
        canvas.center.1 -= 100.0 * canvas.scale;
        canvas.opacity = 1.0 - progress(now - self.written - HOLD, FADE).powi(3);
        for stroke in &self.strokes {
            stroke.paint(canvas, now - WRITE);
        }
        if self.vietnamese {
            canvas.opacity *= 1.0 - (1.0 - progress(now - WRITE - 340.0, 250.0)).powi(3);
            canvas.stroke((170.0, 76.0), (170.0, 76.0), (16.0, crate::canvas::WHITE));
        }
    }
}
