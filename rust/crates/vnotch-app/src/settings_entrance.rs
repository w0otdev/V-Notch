//! SettingsWindow.PlayEntranceAnimation and the sidebar's staggered child clocks.
use super::{Editor, Rect, Result, RgbaImage, SECTIONS, Section, SettingsView};
use crate::motion::{exponential, mix, progress};
use vnotch_core::platform::{
    ProgressiveBlurCascadeInput, ProgressiveBlurStep, compute_progressive_blur_cascade,
    round_to_i32_ties_even,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_editor::Action;
    use vnotch_core::settings::NotchSettings;

    #[test]
    fn opening_tracks_the_notch_and_keeps_the_shadow_inside_the_hwnd() -> Result<()> {
        let mut view = SettingsView::new(120)?;
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            ..Default::default()
        };
        let editor = Editor::new(&data, Section::Appearance);
        view.open_from([-325.0, -100.0, 230.0, 32.0])?;
        view.draw(&editor)?;
        let [sx, sy, dx, dy, header, nav, first, last, footer, shadow] = view.entrance_pose();
        assert!((sx * 844.0 - 230.0).abs() < 1e-8);
        assert!((sy * 674.4 - 32.0).abs() < 1e-8);
        assert_eq!([dx, dy], [-18.0, -18.0]);
        assert_eq!([header, nav, first, last, footer, shadow], [0.0; 6]);
        assert_eq!(view.presented().get_pixel(550, 200)[3], 0);
        view.advance_entrance(&editor, 0.300)?;
        let pose = view.entrance_pose();
        assert!(pose[4] > pose[5] && pose[5] > pose[6] && pose[6] > pose[7]);
        assert!(!view.shadow_moving());
        view.advance_entrance(&editor, 0.35)?;
        assert!(view.shadow_moving());
        view.advance_entrance(&editor, 0.8)?;
        assert!(!view.entering());
        assert!(!view.shadow_moving());
        let mut rest = SettingsView::new(120)?;
        rest.draw(&editor)?;
        assert!(view.presented() == &rest.image);
        Ok(())
    }

    #[test]
    fn last_sidebar_ticks_affect_only_the_navigation_clip() -> Result<()> {
        let mut view = SettingsView::new(120)?;
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            ..Default::default()
        };
        let editor = Editor::new(&data, Section::Appearance);
        view.open_from([-80.0, -50.0, 230.0, 32.0])?;
        view.draw(&editor)?;
        for _ in 0..50 {
            assert!(!view.sidebar_only());
            view.advance_entrance(&editor, 1.0 / 60.0)?;
        }
        let mut uploaded = view.presented().clone();
        let clip = view.nav_clip();
        while view.entering() {
            assert!(view.sidebar_only());
            view.advance_entrance(&editor, 1.0 / 60.0)?;
            let stride = uploaded.width() as usize;
            for row in clip.top..clip.bottom {
                let offset = row as usize * stride;
                let range = 4 * (offset + clip.left as usize)..4 * (offset + clip.right as usize);
                uploaded.as_mut()[range.clone()].copy_from_slice(&view.presented().as_raw()[range]);
            }
            assert!(view.presented() == &uploaded);
        }
        Ok(())
    }

    #[test]
    fn language_menu_animates_during_the_window_entrance() -> Result<()> {
        use crate::settings_editor::Choice;
        let mut view = SettingsView::new(120)?;
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::System);
        view.open_from([0.0, -100.0, 230.0, 32.0])?;
        view.draw(&editor)?;
        view.advance_entrance(&editor, 0.32)?;
        editor.edit(Action::Dropdown(Choice::Language), 0.0);
        view.draw(&editor)?;
        let before = view.dropdown_frame().ok_or("Missing popup")?.1;
        view.advance_entrance(&editor, 1.0 / 60.0)?;
        let during = view.dropdown_frame().ok_or("Popup disappeared")?.1;
        assert!(during[5] > before[5]);
        assert!(view.presented() != &view.image);
        for _ in 0..48 {
            view.advance_entrance(&editor, 1.0 / 60.0)?;
        }
        assert!(view.entering());
        assert!(!view.dropdown_moving());
        assert_eq!(view.dropdown_frame().ok_or("Popup closed")?.1[5], 1.0);
        editor.input.dropdown = None;
        view.draw(&editor)?;
        assert!(view.dropdown_frame().is_none());
        Ok(())
    }

    #[test]
    fn solid_runs_and_fractional_edges_match_two_pass_interpolation() {
        let solid = [12, 15, 8, 255];
        let upper = [solid, solid, [50, 23, 16, 70], [0; 4]];
        let lower = [solid, solid, [2, 1, 5, 12], [0; 4]];
        let samples = [0.25, 1.75, 2.0, 2.875].map(|x| Sample::new(x, 4));
        for opacity in [0, 47, 128, 255, 256] {
            let mut pixels = [[8, 7, 4, 16]; 4];
            let mut expected = pixels;
            for (pixel, col) in expected.iter_mut().zip(samples) {
                let first = lerp(upper[col.index], upper[col.index + 1], col.weight);
                let second = lerp(lower[col.index], lower[col.index + 1], col.weight);
                *pixel = lerp(*pixel, lerp(first, second, 115), opacity);
            }
            Painter::blend_row(&mut pixels, &samples, (&upper, &lower), (115, opacity));
            assert_eq!(pixels, expected);
        }
    }

    #[test]
    fn transformed_footer_hits_follow_the_rendered_button_at_fractional_scale() -> Result<()> {
        let mut view = SettingsView::new(144)?;
        let editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        view.open_from([0.1, -500.0, 300.0, 40.0])?;
        view.draw(&editor)?;
        assert!(view.entrance_point((793.0, 657.4)).is_none());
        view.advance_entrance(&editor, 0.35)?;
        let [sx, sy, x, y, ..] = view.entrance_pose();
        assert_eq!(x, 0.0);
        let point = (
            440.0 + sx * 353.0,
            18.0 + y + sy * (639.4 + Slide::item(50.0).y),
        );
        let local = view
            .entrance_point(point)
            .ok_or("Missing transformed hit")?;
        assert!(matches!(view.hit(local), Some((_, Action::Save(true)))));
        view.advance_entrance(&editor, 0.3)?;
        assert!(view.notice.moving());
        Ok(())
    }

    #[test]
    fn close_animation_tracks_trajectory_stagger_and_finishes_transparent() -> Result<()> {
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            ..Default::default()
        };
        let editor = Editor::new(&data, Section::Appearance);
        let mut view = SettingsView::new(120)?;
        view.draw(&editor)?;
        view.close_to([-325.0, -100.0, 230.0, 32.0], 16.0);
        assert!(view.closing() && !view.close_finished());
        assert!(view.entrance_point((400.0, 300.0)).is_none());
        assert!(!view.shadow_moving() && view.entrance_pose()[9].abs() < f64::EPSILON);
        let start = view.exit_pose().ok_or("Missing exit pose")?;
        assert_eq!(&start[..6], &[1.0, 1.0, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(&start[6..], &[1.0; 5]);
        view.advance_close(0.260);
        let mid = view.exit_pose().ok_or("Missing mid exit pose")?;
        assert!(mid[0] < 1.0 && mid[0] > 230.0 / 844.0 && mid[5] < 0.0);
        assert!(mid[7] < mid[6] && mid[6] < mid[8] && mid[8] < mid[9] && mid[9] < mid[10]);
        view.advance_close(0.260);
        assert!(view.close_finished());
        let end = view.exit_pose().ok_or("Missing final exit pose")?;
        assert!((end[0] * 844.0 - 230.0).abs() < 1e-8);
        assert!((end[1] * 674.4 - 32.0).abs() < 1e-8);
        assert!((end[4] + 325.0).abs() < 1e-8 && (end[5] + 118.0).abs() < 1e-8);
        assert!(view.presented().as_raw().iter().all(|&b| b == 0));
        Ok(())
    }

    #[test]
    fn close_mid_entrance_captures_current_pose_and_reverses_smoothly() -> Result<()> {
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            ..Default::default()
        };
        let editor = Editor::new(&data, Section::Appearance);
        let mut view = SettingsView::new(120)?;
        view.open_from([-325.0, -100.0, 230.0, 32.0])?;
        view.draw(&editor)?;
        view.advance_entrance(&editor, 0.150)?;
        let [esx, esy, edx, edy, ..] = view.entrance_pose();
        view.close_to([-325.0, -100.0, 230.0, 32.0], 16.0);
        assert!(!view.entering() && view.closing() && !view.close_finished());
        assert!(!view.navigation.moving());
        let start = view.exit_pose().ok_or("Missing reversal pose")?;
        assert!((start[0] - esx).abs() < 1e-8 && (start[1] - esy).abs() < 1e-8);
        assert!((start[2] - edx).abs() < 1e-8 && (start[3] - edy).abs() < 1e-8);
        view.advance_close(0.260);
        let mid = view.exit_pose().ok_or("Missing mid reversal pose")?;
        assert!(mid[0] < esx && mid[1] < esy && mid[2].abs() < edx.abs());
        view.advance_close(0.300);
        assert!(view.close_finished());
        assert!(view.presented().as_raw().iter().all(|&b| b == 0));
        Ok(())
    }

    #[test]
    fn close_animates_outer_corner_radius_and_masks_corners() -> Result<()> {
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            ..Default::default()
        };
        let editor = Editor::new(&data, Section::Appearance);
        let mut view = SettingsView::new(96)?;
        view.draw(&editor)?;
        view.close_to([0.0, -100.0, 230.0, 48.0], 8.0);
        assert!((view.exit_corner_radius().ok_or("start radius")? - 24.0).abs() < 1e-8);
        view.advance_close(0.260);
        let mid_r = view.exit_corner_radius().ok_or("mid radius")?;
        assert!(mid_r < 24.0 && mid_r > 12.0);
        let [sx, sy, dx, dy, ..] = view.exit_pose().ok_or("mid pose")?;
        let left = round_to_i32_ties_even((CENTER + dx - (862.0 - INSET) * sx * 0.5).ceil())
            .unsigned_abs();
        let top = round_to_i32_ties_even((INSET + dy).ceil()).unsigned_abs();
        assert_eq!(view.presented().get_pixel(left + 1, top + 1)[3], 0);
        let cx = round_to_i32_ties_even(CENTER + dx).unsigned_abs();
        let cy = round_to_i32_ties_even(INSET + dy + (692.4 - INSET) * sy * 0.5).unsigned_abs();
        assert!(view.presented().get_pixel(cx, cy)[3] > 200);
        view.advance_close(0.260);
        assert!((view.exit_corner_radius().ok_or("end radius")? - 12.0).abs() < 1e-8);
        Ok(())
    }

    #[test]
    fn entrance_defers_shadow_fade_while_pointer_held_until_released() -> Result<()> {
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            ..Default::default()
        };
        let editor = Editor::new(&data, Section::Appearance);
        let mut view = SettingsView::new(96)?;
        view.open_from([0.0, -100.0, 230.0, 32.0])?;
        view.draw(&editor)?;
        view.set_shadow_hold(true);
        view.advance_entrance(&editor, 0.70)?;
        assert!(!view.shadow_moving());
        assert!(view.entrance_pose()[9].abs() < f64::EPSILON);
        view.advance_entrance(&editor, 0.80)?;
        assert!(!view.entering());
        assert!(!view.shadow_moving());
        view.set_shadow_hold(false);
        assert!(view.shadow_moving());
        view.advance_shadow(0.09, true);
        assert!(view.entrance_pose()[9] > 0.0 && view.entrance_pose()[9] < 1.0);
        view.advance_shadow(0.20, true);
        assert!(!view.shadow_moving());
        Ok(())
    }

    #[test]
    fn reduced_motion_open_and_complete_entrance_skip_expand_and_notice_slide() -> Result<()> {
        let data = NotchSettings {
            has_seen_cpp26_notice: false,
            ..Default::default()
        };
        let editor = Editor::new(&data, Section::Appearance);
        let mut view = SettingsView::new(96)?;
        view.reduced_motion = true;
        view.open_from([-325.0, -100.0, 230.0, 32.0])?;
        assert!(!view.entering());
        assert!(!view.shadow_moving());
        assert!(!view.notice.moving());
        assert!((view.entrance_pose()[9] - 1.0).abs() < 1e-8);
        view.draw(&editor)?;
        assert!(!view.notice.moving());
        view.begin_entrance();
        view.complete_entrance(true);
        assert!(!view.shadow_moving());
        assert!(!view.notice.moving());
        Ok(())
    }
}

pub(crate) const INSET: f64 = 18.0;
const CENTER: f64 = SettingsView::WIDTH / 2.0;
const HEADER_DELAY_MS: f64 = 180.0;
const EXPAND_MS: f64 = 640.0;
const FOOTER_END_MS: f64 = 800.0;
pub(crate) const MORPH_MS: f64 = FOOTER_END_MS;
pub(crate) const CLOSE_MS: f64 = 520.0;
const EXIT_ITEM_MS: f64 = 380.0;
const EXIT_BANNER_MS: f64 = 220.0;
const EXIT_SLIDE_Y: f64 = -8.0;

fn ease_in_exp(t: f64, exponent: f64) -> f64 {
    (exponent * t).exp_m1() / exponent.exp_m1()
}

#[derive(Clone, Copy)]
pub(super) struct Slide {
    pub(super) opacity: f64,
    pub(super) y: f64,
}

impl Slide {
    pub(super) const REST: Self = Self {
        opacity: 1.0,
        y: 0.0,
    };

    pub(super) fn new(ms: f64, fade: f64, slide: f64, from: f64) -> Self {
        Self {
            opacity: exponential(progress(ms, fade), 6.0),
            y: mix(from, 0.0, exponential(progress(ms, slide), 6.0)),
        }
    }

    fn item(ms: f64) -> Self {
        Self::new(ms, 440.0, 500.0, -10.0)
    }

    fn exit(start: Self, ms: f64) -> Self {
        let t = ease_in_exp(progress(ms, EXIT_ITEM_MS), 6.0);
        Self {
            opacity: mix(start.opacity, 0.0, t),
            y: mix(start.y, start.y + EXIT_SLIDE_Y, t),
        }
    }

    fn exit_opacity(start: f64, ms: f64) -> Self {
        let t = ease_in_exp(progress(ms, EXIT_BANNER_MS), 6.0);
        Self {
            opacity: mix(start, 0.0, t),
            y: 0.0,
        }
    }
}

fn panel_layers(ms: f64) -> [Slide; 3] {
    [
        Slide::item(ms - HEADER_DELAY_MS),
        Slide::item(ms - 260.0),
        Slide::item(ms - 300.0),
    ]
}

fn closing_layers([header, card, footer]: [Slide; 3], ms: f64) -> [Slide; 3] {
    [
        Slide::exit(header, ms),
        Slide::exit(card, ms - 60.0),
        Slide::exit(footer, ms - 160.0),
    ]
}

fn expansion(ms: f64) -> f64 {
    exponential(progress(ms, EXPAND_MS), 7.0)
}

pub(crate) fn contraction(ms: f64) -> f64 {
    ease_in_exp(progress(ms, CLOSE_MS), 7.0)
}

#[derive(Clone, Copy)]
struct Pose {
    radius: f64,
    sx: f64,
    sy: f64,
    dx: f64,
    dy: f64,
    header: Slide,
    nav: Slide,
    card: Slide,
    footer: Slide,
}

impl Pose {
    const REST: Self = Self {
        radius: 24.0,
        sx: 1.0,
        sy: 1.0,
        dx: 0.0,
        dy: 0.0,
        header: Slide::REST,
        nav: Slide::REST,
        card: Slide::REST,
        footer: Slide::REST,
    };

    fn new([x, y, width, height]: Rect, ms: f64) -> Self {
        let t = expansion(ms);
        let (tx, ty) = crate::motion::liquid_progress(t);
        let [header, card, footer] = panel_layers(ms);
        let offset = |v: f64| mix(v.clamp(-INSET, INSET), 0.0, t);
        Self {
            radius: mix((height * 0.5).min(24.0), 24.0, t),
            sx: mix(
                (width / (SettingsView::WIDTH - 2.0 * INSET)).max(0.02),
                1.0,
                tx,
            ),
            sy: mix(
                (height / (SettingsView::HEIGHT - 2.0 * INSET)).max(0.02),
                1.0,
                ty,
            ),
            dx: if x.abs() < 0.5 { 0.0 } else { offset(x) },
            dy: offset(y),
            header,
            nav: Slide::item(ms - 220.0),
            card,
            footer,
        }
    }

    fn local(self, point: (f64, f64)) -> Option<(f64, f64)> {
        let x = CENTER + (point.0 - CENTER - self.dx) / self.sx;
        let y = INSET + (point.1 - INSET - self.dy) / self.sy;
        let layer = if y >= 624.4 + self.footer.y {
            self.footer
        } else if y < 90.0 + self.header.y {
            self.header
        } else if x < 209.0 {
            self.nav
        } else if x < 844.0 {
            self.card
        } else {
            Slide::REST
        };
        (layer.opacity > 0.0).then_some((x, y - layer.y))
    }
}

pub(super) struct Entrance {
    notch: Rect,
    elapsed: f64,
    rows: [ProgressiveBlurStep; SECTIONS.len()],
    frame: RgbaImage,
}

impl Entrance {
    fn new(notch: Rect) -> Result<Self> {
        let mut rows = [ProgressiveBlurStep {
            delay_ms: 0,
            fade_duration_ms: 0,
            slide_duration_ms: 0,
            blur_duration_ms: 0,
            start_blur_radius: 0.0,
            start_opacity: 0.0,
            start_translate_y: 0.0,
        }; SECTIONS.len()];
        compute_progressive_blur_cascade(
            ProgressiveBlurCascadeInput {
                item_count: i32::try_from(rows.len())?,
                base_delay_ms: 235,
                direction: -1,
                is_menu_list: true,
            },
            &mut rows,
        )?;
        Ok(Self {
            notch,
            elapsed: 0.0,
            rows,
            frame: RgbaImage::default(),
        })
    }

    fn pose(&self) -> Pose {
        Pose::new(self.notch, self.elapsed)
    }

    fn done(&self) -> bool {
        let last = self.rows[SECTIONS.len() - 1];
        self.elapsed >= FOOTER_END_MS.max(f64::from(last.delay_ms + last.slide_duration_ms))
    }

    pub(super) fn row(&self, section: Section) -> (f64, f64) {
        let step = self.rows[section as usize];
        if step.slide_duration_ms == 0 {
            return (1.0, 0.0);
        }
        let slide = Slide::new(
            self.elapsed - f64::from(step.delay_ms),
            f64::from(step.fade_duration_ms),
            f64::from(step.slide_duration_ms),
            step.start_translate_y,
        );
        (slide.opacity, slide.y)
    }
}

#[derive(Clone, Copy)]
struct ExitRegions {
    history: bool,
    top_banner: bool,
    prompt_top: Option<f64>,
}

#[derive(Clone, Copy)]
struct ExitPose {
    shell: Pose,
    banner: Slide,
    win_dx: f64,
    win_dy: f64,
}

pub(super) struct Exit {
    notch: Rect,
    notch_radius: f64,
    start: Pose,
    start_banner: f64,
    regions: ExitRegions,
    elapsed: f64,
    finished: bool,
    frame: RgbaImage,
}

impl Exit {
    fn new(
        (notch, notch_radius): (Rect, f64),
        start: Pose,
        start_banner: f64,
        regions: ExitRegions,
    ) -> Self {
        Self {
            notch,
            notch_radius,
            start,
            start_banner,
            regions,
            elapsed: 0.0,
            finished: false,
            frame: RgbaImage::default(),
        }
    }

    fn pose(&self) -> ExitPose {
        let ms = self.elapsed;
        let t = contraction(ms);
        let (tx, ty) = crate::motion::liquid_progress(t);
        let [header, card, footer] =
            closing_layers([self.start.header, self.start.card, self.start.footer], ms);
        let end_scale_x = (self.notch[2] / (SettingsView::WIDTH - 2.0 * INSET)).max(0.02);
        let end_scale_y = (self.notch[3] / (SettingsView::HEIGHT - 2.0 * INSET)).max(0.02);
        let reset = |v: f64| if v.abs() >= 0.5 { mix(v, 0.0, t) } else { 0.0 };
        let end_win_x = if self.notch[0].abs() >= 0.5 {
            self.notch[0]
        } else {
            0.0
        };
        let r_t = ease_in_exp(progress(ms, CLOSE_MS), 6.0);
        ExitPose {
            shell: Pose {
                radius: mix(self.start.radius, self.notch_radius.max(12.0), r_t),
                sx: mix(self.start.sx.max(0.02), end_scale_x, tx),
                sy: mix(self.start.sy.max(0.02), end_scale_y, ty),
                dx: reset(self.start.dx),
                dy: reset(self.start.dy),
                header,
                nav: Slide::exit(self.start.nav, ms - 120.0),
                card,
                footer,
            },
            banner: Slide::exit_opacity(self.start_banner, ms - 40.0),
            win_dx: mix(0.0, end_win_x, t),
            win_dy: mix(0.0, self.notch[1] - INSET, t),
        }
    }
}

impl SettingsView {
    /// The offsets refer to the notch centre and top in dialog DIPs.
    pub fn open_from(&mut self, notch: Rect) -> Result<()> {
        let notch = self.notch_for_shell(notch);
        self.exit = None;
        self.enable_animated_sections();
        if self.reduced_motion {
            self.entrance = None;
            self.snap_entrance();
            return Ok(());
        }
        self.begin_entrance();
        self.entrance = Some(Entrance::new(notch)?);
        Ok(())
    }

    fn notch_for_shell(&self, mut notch: Rect) -> Rect {
        if self.personalization.is_some() {
            notch[2] *= (Self::WIDTH - 2.0 * INSET) / (Self::PANEL_WIDTH - 2.0 * INSET);
            notch[3] *= (Self::HEIGHT - 2.0 * INSET) / (Self::PANEL_HEIGHT - 2.0 * INSET);
        }
        notch
    }

    pub fn close_to(&mut self, notch: Rect, notch_radius: f64) {
        let notch = self.notch_for_shell(notch);
        let start = self
            .entrance
            .take()
            .map_or(Pose::REST, |entry| entry.pose());
        let start_banner = if self.entered() {
            1.0
        } else {
            start.card.opacity
        };
        let regions = ExitRegions {
            history: self.history_open(),
            top_banner: self.has_top_banner(),
            prompt_top: self.prompt_banner_top(),
        };
        self.turn = None;
        self.header_icon.finish();
        self.dropdowns.active = None;
        self.dropdowns.closing = None;
        self.navigation.advance(0.0, true);
        self.detach_shadow();
        self.exit = Some(Exit::new(
            (notch, notch_radius),
            start,
            start_banner,
            regions,
        ));
        self.compose_exit();
    }

    pub fn entering(&self) -> bool {
        self.entrance.is_some()
    }

    pub fn closing(&self) -> bool {
        self.exit.is_some()
    }

    pub fn close_finished(&self) -> bool {
        self.exit.as_ref().is_some_and(|exit| exit.finished)
    }

    pub fn advance_close(&mut self, seconds: f64) {
        let Some(exit) = &mut self.exit else {
            return;
        };
        if exit.finished {
            return;
        }
        exit.elapsed += seconds.max(0.0) * 1000.0;
        if exit.elapsed >= CLOSE_MS {
            exit.elapsed = CLOSE_MS;
            exit.finished = true;
        }
        self.compose_exit();
    }

    pub fn exit_window_offset(&self) -> (f64, f64) {
        self.exit.as_ref().map_or((0.0, 0.0), |exit| {
            let pose = exit.pose();
            (pose.win_dx, pose.win_dy)
        })
    }

    #[cfg(test)]
    pub fn exit_corner_radius(&self) -> Option<f64> {
        self.exit.as_ref().map(|exit| exit.pose().shell.radius)
    }

    #[cfg(test)]
    pub fn exit_pose(&self) -> Option<[f64; 11]> {
        let exit = self.exit.as_ref()?;
        let pose = exit.pose();
        Some([
            pose.shell.sx,
            pose.shell.sy,
            pose.shell.dx,
            pose.shell.dy,
            pose.win_dx,
            pose.win_dy,
            pose.shell.header.opacity,
            pose.banner.opacity,
            pose.shell.card.opacity,
            pose.shell.nav.opacity,
            pose.shell.footer.opacity,
        ])
    }

    pub fn entrance_point(&self, point: (f64, f64)) -> Option<(f64, f64)> {
        if self.exit.is_some() {
            return None;
        }
        let point = if self.rtl {
            (
                f64::from(self.image.width()) / self.scale - point.0,
                point.1,
            )
        } else {
            point
        };
        self.entrance
            .as_ref()
            .map_or(Some(point), |entry| entry.pose().local(point))
    }

    #[cfg(any(test, feature = "frame-compare"))]
    pub fn entrance_pose(&self) -> [f64; 10] {
        let Some(entry) = &self.entrance else {
            return [
                1.0,
                1.0,
                0.0,
                0.0,
                1.0,
                1.0,
                1.0,
                1.0,
                1.0,
                self.shadow_opacity,
            ];
        };
        let pose = entry.pose();
        [
            pose.sx,
            pose.sy,
            pose.dx,
            pose.dy,
            pose.header.opacity,
            pose.nav.opacity,
            entry.row(Section::Appearance).0,
            entry.row(Section::Donating).0,
            pose.footer.opacity,
            self.shadow_opacity,
        ]
    }

    pub fn sidebar_only(&self) -> bool {
        self.entrance
            .as_ref()
            .is_some_and(|e| e.elapsed >= FOOTER_END_MS)
            && !self.shadow_moving()
            && !self.notice.moving()
            && !self.turning_page()
            && !self.controls_moving()
            && !self.dropdown_moving()
            && !self.closing_dropdown_moving()
            && !self.restart.moving()
            && !self.discord.moving()
            && !self.announcement.moving()
    }

    pub fn presented(&self) -> &RgbaImage {
        if let Some(exit) = self.exit.as_ref().filter(|exit| !exit.frame.is_empty()) {
            return &exit.frame;
        }
        self.entrance
            .as_ref()
            .filter(|entry| !entry.frame.is_empty())
            .map_or(&self.image, |entry| &entry.frame)
    }

    pub fn advance_entrance(&mut self, editor: &Editor, seconds: f64) -> Result<()> {
        let Some(entry) = &mut self.entrance else {
            return Ok(());
        };
        entry.elapsed += seconds * 1000.0;
        let reached_shell = entry.elapsed >= EXPAND_MS;
        if entry.done() || (self.personalization.is_some() && entry.elapsed >= FOOTER_END_MS) {
            self.entrance = None;
        }
        if self.personalization.is_some() {
            if reached_shell {
                self.frame_flags.set(super::FrameFlags::ENTERED, true);
                self.advance_shadow(seconds, editor.data.enable_shadow);
            }
            return self.draw(editor);
        }
        let turning = self.turning_page();
        if turning {
            self.tick_page(seconds)?;
        }
        if self.navigation.moving() {
            self.navigation.advance(seconds, self.reduced_motion);
        }
        let layout_changed = self.advance_shell(editor, seconds, reached_shell);
        let interacting = self.refresh_hover() || self.controls_moving();
        if interacting {
            self.feedback.advance(seconds);
        }
        if turning || layout_changed || interacting || self.closing_dropdown_moving() {
            self.tick_dropdown(seconds);
            return self.draw(editor);
        }
        self.draw_navigation(editor)?;
        if self.dropdown_moving() {
            self.update_dropdown(editor, seconds, false)?;
        }
        self.compose_entrance();
        Ok(())
    }

    // A banner entering or leaving changes the available height of the pane.
    fn advance_shell(&mut self, editor: &Editor, seconds: f64, reached_shell: bool) -> bool {
        if reached_shell && !self.entered() {
            self.complete_entrance(!editor.data.has_seen_cpp26_notice);
            return self.notice.moving()
                || editor.notices.discord_visible
                || editor.current_announcement().is_some();
        }
        if self.shadow_moving() {
            self.advance_shadow(seconds, editor.data.enable_shadow);
        }
        let leaving = self.notice.leaving();
        self.advance_notice(seconds);
        leaving && !self.notice.moving()
    }

    pub(crate) fn compose_entrance(&mut self) {
        let Some(entry) = &mut self.entrance else {
            return;
        };
        if entry.elapsed >= FOOTER_END_MS {
            entry.frame = RgbaImage::default();
            return;
        }
        let pose = entry.pose();
        let (w, h) = self.image.dimensions();
        if entry.frame.dimensions() != (w, h) {
            entry.frame = RgbaImage::new(w, h);
        }
        let mut painter = Painter::new(&mut entry.frame, &self.image, self.scale, pose);
        if self.personalization.is_some() {
            painter.paint_personalization(&self.background, entry.elapsed);
        } else {
            painter.paint(&self.background, entry.elapsed);
        }
        if entry.elapsed < EXPAND_MS {
            painter.mask_corners(pose.radius);
        }
    }

    pub(crate) fn compose_exit(&mut self) {
        let Some(exit) = &mut self.exit else {
            return;
        };
        let (w, h) = self.image.dimensions();
        if exit.frame.dimensions() != (w, h) {
            exit.frame = RgbaImage::new(w, h);
        }
        if exit.finished {
            exit.frame.as_mut().fill(0);
            return;
        }
        let pose = exit.pose();
        let mut painter = Painter::new(&mut exit.frame, &self.image, self.scale, pose.shell);
        if self.personalization.is_some() {
            painter.paint_personalization(&self.background, 0.0);
            painter.mask_corners(pose.shell.radius);
            return;
        }
        painter.paint_exit(
            &self.background,
            (pose.banner, pose.shell.radius),
            exit.regions,
        );
    }
}

type Pixel = [u8; 4];

#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub(super) index: usize,
    pub(super) weight: u32,
}

impl Sample {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "A bounded texture coordinate and an unsigned eight-bit interpolation factor"
    )]
    pub(super) fn new(position: f64, size: u32) -> Self {
        let value = position.clamp(0.0, f64::from(size - 1));
        let index = (value as u32).min(size - 2);
        Self {
            index: index as usize,
            weight: ((value - f64::from(index)) * 256.0).round() as u32,
        }
    }
}

// Interpolate premultiplied RGBA together, keeping each product in a 16-bit lane.
pub(super) fn lerp(a: Pixel, b: Pixel, weight: u32) -> Pixel {
    let a = u32::from_le_bytes(a);
    let b = u32::from_le_bytes(b);
    let pair = |x: u32, y: u32| -> u32 {
        let sum = (x & 0x00ff_00ff) * (256 - weight) + (y & 0x00ff_00ff) * weight;
        ((sum + 0x0080_0080) >> 8) & 0x00ff_00ff
    };
    (pair(a, b) | (pair(a >> 8, b >> 8) << 8)).to_le_bytes()
}

struct Painter<'a> {
    scale: f64,
    pose: Pose,
    width: u32,
    height: u32,
    src: &'a [Pixel],
    dst: &'a mut [Pixel],
    columns: Vec<Sample>,
    center: f64,
    panel_height: f64,
}

impl<'a> Painter<'a> {
    fn new(target: &'a mut RgbaImage, image: &'a RgbaImage, scale: f64, pose: Pose) -> Self {
        let (width, height) = image.dimensions();
        let (center, panel_height) =
            if width == round_to_i32_ties_even(SettingsView::PANEL_WIDTH * scale).unsigned_abs() {
                (SettingsView::PANEL_WIDTH / 2.0, SettingsView::PANEL_HEIGHT)
            } else {
                (CENTER, SettingsView::HEIGHT)
            };
        let origin = (center * (1.0 - pose.sx) + pose.dx) * scale;
        let columns = (0..width)
            .map(|x| Sample::new((f64::from(x) + 0.5 - origin) / pose.sx - 0.5, width))
            .collect();
        Self {
            scale,
            pose,
            width,
            height,
            src: image.as_raw().as_chunks::<4>().0,
            dst: target.as_mut().as_chunks_mut::<4>().0,
            columns,
            center,
            panel_height,
        }
    }

    fn paint_personalization(&mut self, background: &RgbaImage, ms: f64) {
        let right = SettingsView::PANEL_WIDTH - INSET;
        let bottom = SettingsView::PANEL_HEIGHT - INSET;
        let footer = SettingsView::PANEL_HEIGHT - 87.0;
        let base = background.as_raw().as_chunks::<4>().0;
        if ms < EXPAND_MS {
            self.dst.fill([0; 4]);
            self.layer(base, [INSET, INSET, right, bottom], Slide::REST);
        } else {
            self.dst.copy_from_slice(base);
        }
        self.layer(self.src, [25.0, 30.0, right - 7.0, 92.0], self.pose.header);
        self.layer(self.src, [25.0, 100.0, right - 7.0, footer], self.pose.card);
        self.layer(
            self.src,
            [19.0, footer, right - 1.0, bottom - 10.0],
            self.pose.footer,
        );
    }

    fn paint(&mut self, background: &RgbaImage, ms: f64) {
        let pose = self.pose;
        if ms < EXPAND_MS {
            self.dst.fill([0; 4]);
            self.layer(
                background.as_raw().as_chunks::<4>().0,
                [INSET, INSET, 862.0, 692.4],
                Slide::REST,
            );
            // The divider, scrollbar and bottom mask are outside the entering card.
            self.layer(self.src, [207.0, 19.0, 210.0, 624.4], Slide::REST);
            self.layer(self.src, [844.0, 100.0, 861.0, 624.4], Slide::REST);
            self.layer(self.src, [209.0, 610.4, 844.0, 624.4], Slide::REST);
            self.layer(self.src, [25.0, 30.0, 850.0, 91.0], pose.header);
            self.layer(self.src, [24.0, 92.0, 206.0, 542.4], pose.nav);
            self.layer(self.src, [32.0, 576.4, 201.0, 622.0], pose.nav);
            self.social(ms);
            self.layer(self.src, [215.0, 100.0, 844.0, 610.4], pose.card);
        } else {
            // The shell's clock is independent of the final few footer and menu ticks.
            self.dst.copy_from_slice(self.src);
            let start = round_to_i32_ties_even(623.0 * self.scale).unsigned_abs() as usize
                * self.width as usize;
            self.dst[start..].copy_from_slice(&background.as_raw().as_chunks::<4>().0[start..]);
        }
        self.layer(self.src, [19.0, 623.0, 861.0, 681.0], pose.footer);
    }

    fn paint_exit(
        &mut self,
        background: &RgbaImage,
        (banner, corner_radius): (Slide, f64),
        regions: ExitRegions,
    ) {
        let pose = self.pose;
        self.dst.fill([0; 4]);
        self.layer(
            background.as_raw().as_chunks::<4>().0,
            [INSET, INSET, 862.0, 692.4],
            Slide::REST,
        );
        self.layer(self.src, [207.0, 19.0, 210.0, 624.4], Slide::REST);
        self.layer(self.src, [19.0, 623.0, 861.0, 681.0], pose.footer);
        self.layer(self.src, [24.0, 92.0, 206.0, 622.0], pose.nav);
        if regions.history {
            self.layer(self.src, [215.0, 91.0, 861.0, 624.4], banner);
        } else {
            let card_top = if regions.top_banner { 180.0 } else { 100.0 };
            let card_bottom = regions
                .prompt_top
                .map_or(624.4, |top| top.clamp(card_top, 610.4));
            self.layer(self.src, [215.0, card_top, 861.0, card_bottom], pose.card);
            if regions.top_banner {
                self.layer(self.src, [215.0, 91.0, 846.0, 180.0], banner);
            }
            if card_bottom < 624.4 {
                self.layer(self.src, [215.0, card_bottom, 861.0, 624.4], banner);
            }
        }
        self.layer(self.src, [25.0, 30.0, 850.0, 91.0], pose.header);
        self.mask_corners(corner_radius);
    }

    fn mask_corners(&mut self, radius: f64) {
        let (w, h) = (
            (self.center - INSET) * 2.0 * self.pose.sx,
            (self.panel_height - 2.0 * INSET) * self.pose.sy,
        );
        let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
        if (self.pose.sx - 1.0).abs() <= 1e-6
            && (self.pose.sy - 1.0).abs() <= 1e-6
            && (r - 24.0).abs() <= 1e-6
        {
            return;
        }
        let (cx, cy) = (self.center + self.pose.dx, INSET + self.pose.dy + h * 0.5);
        let (ix, iy, s) = (w * 0.5 - r, h * 0.5 - r, self.scale);
        let clamp = |v: f64, limit: u32| {
            round_to_i32_ties_even(v * s)
                .max(0)
                .unsigned_abs()
                .min(limit)
        };
        let x_span = clamp(cx - w * 0.5 - 1.0, self.width)..clamp(cx + w * 0.5 + 1.0, self.width);
        let y_span = clamp(cy - h * 0.5 - 1.0, self.height)..clamp(cy + h * 0.5 + 1.0, self.height);
        let stride = self.width as usize;
        for row in y_span {
            let dy = ((f64::from(row) + 0.5) / s - cy).abs() - iy;
            if dy > 0.0 {
                let line = &mut self.dst[row as usize * stride..];
                mask_corner_row(line, x_span.clone(), (cx, ix, s), (dy, r));
            }
        }
    }

    fn social(&mut self, ms: f64) {
        for index in 0..4 {
            let x = 48.0 + f64::from(index) * 34.0;
            let mut slide = Slide::new(ms - 230.0 - 40.0 * f64::from(index), 280.0, 320.0, -6.0);
            slide.opacity *= self.pose.nav.opacity;
            slide.y += self.pose.nav.y;
            self.layer(self.src, [x, 542.4, x + 34.0, 576.4], slide);
        }
    }

    fn layer(&mut self, source: &[Pixel], [left, top, right, bottom]: Rect, slide: Slide) {
        if slide.opacity <= 0.0 {
            return;
        }
        let scale = self.scale;
        let pose = self.pose;
        let x = |u: f64| {
            round_to_i32_ties_even((self.center + pose.dx + (u - self.center) * pose.sx) * scale)
                .max(0)
                .unsigned_abs()
                .min(self.width) as usize
        };
        let origin_y = (INSET * (1.0 - pose.sy) + pose.dy + slide.y * pose.sy) * scale;
        let y = |v: f64| {
            round_to_i32_ties_even(v * pose.sy * scale + origin_y)
                .max(0)
                .unsigned_abs()
                .min(self.height)
        };
        let span = x(left)..x(right);
        let columns = &self.columns[span.clone()];
        let weight = round_to_i32_ties_even(256.0 * slide.opacity).unsigned_abs();
        let stride = self.width as usize;
        for line in y(top)..y(bottom) {
            let sample = Sample::new(
                (f64::from(line) + 0.5 - origin_y) / pose.sy - 0.5,
                self.height,
            );
            let start = sample.index * stride;
            let upper = &source[start..start + stride];
            let lower = &source[start + stride..start + 2 * stride];
            let offset = line as usize * stride;
            let row = &mut self.dst[offset + span.start..offset + span.end];
            Self::blend_row(row, columns, (upper, lower), (sample.weight, weight));
        }
    }

    fn blend_row(
        row: &mut [Pixel],
        columns: &[Sample],
        (upper, lower): (&[Pixel], &[Pixel]),
        (vertical, opacity): (u32, u32),
    ) {
        for (dest, col) in row.iter_mut().zip(columns) {
            let i = col.index;
            // Most of the gradient and card surfaces have constant pixel runs.
            let color =
                if upper[i] == upper[i + 1] && upper[i] == lower[i] && upper[i] == lower[i + 1] {
                    upper[i]
                } else {
                    let first = lerp(upper[i], upper[i + 1], col.weight);
                    let second = lerp(lower[i], lower[i + 1], col.weight);
                    lerp(first, second, vertical)
                };
            *dest = if opacity == 256 {
                color
            } else {
                lerp(*dest, color, opacity)
            };
        }
    }
}

fn mask_corner_row(
    line: &mut [Pixel],
    cols: std::ops::Range<u32>,
    (cx, ix, scale): (f64, f64, f64),
    (dy, radius): (f64, f64),
) {
    for col in cols {
        let dx = ((f64::from(col) + 0.5) / scale - cx).abs() - ix;
        if dx > 0.0 {
            let cov = (0.5 - (dx.hypot(dy) - radius) * scale).clamp(0.0, 1.0);
            if cov < 1.0 {
                let w = round_to_i32_ties_even(cov * 256.0).max(0).unsigned_abs();
                line[col as usize] = lerp([0; 4], line[col as usize], w);
            }
        }
    }
}
