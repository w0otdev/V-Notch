//! `SettingsWindow.Navigation`, `ContentReveal` and the vertical `ChangelogBlurWave`.
use super::entrance::{Sample, Slide, lerp};
use super::{CONTENT_END, Canvas, Clip, Editor, Result, Section, SettingsView, Target, Ui};
use crate::motion::{progress, spline};
use image::{RgbaImage, imageops};
use vnotch_core::platform::{
    ProgressiveBlurCascadeInput, ProgressiveBlurStep, compute_progressive_blur_cascade,
    round_to_i32_ties_even,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_editor::{Action, SECTIONS, Section, Slider};
    use vnotch_core::settings::NotchSettings;

    #[test]
    fn search_reveals_rows_or_an_atomic_card_and_returns_to_the_source() -> Result<()> {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        let mut view = SettingsView::new(120)?;
        view.draw(&editor)?;
        for (query, count, first_y, last_y, opacity) in [
            ("Dynamic Island", 4.0, -14.0, -20.0, 0.4),
            ("qxz913tt", 5.0, -14.0, -20.0, 1.0),
            ("bluetooth", 1.0, 0.0, 0.0, 1.0),
            ("", 26.0, -14.0, -20.0, 1.0),
        ] {
            let change_page = editor.searching() == query.is_empty();
            view.apply_search(&mut editor, query.into())?;
            view.draw(&editor)?;
            let pose = view.page_pose();
            assert_eq!(&pose[1..6], &[count, 0.0, first_y, 0.0, last_y], "{query}");
            view.advance_page(&editor, 0.035)?;
            let pose = view.page_pose();
            assert_eq!(pose[0] > 0.0, change_page);
            assert_eq!(pose[2] > 0.0, !change_page);
            view.advance_page(&editor, 2.0)?;
            assert!((view.page_pose()[4] - opacity).abs() < 0.00001);
            let mut still = SettingsView::new(120)?;
            still.draw(&editor)?;
            assert!(still.image == view.image, "{query}");
            assert!(!view.turning_page());
        }
        assert_eq!(editor.section, Section::Appearance);
        Ok(())
    }

    #[test]
    fn editing_during_debounce_keeps_the_visible_pane_and_scroll_until_commit() -> Result<()> {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Behavior);
        let mut view = SettingsView::new(96)?;
        editor.edit(Action::Search, 0.0);
        editor.scroll = 130.0;
        view.draw(&editor)?;
        editor.type_search("ngôn");
        editor.type_search(" ngữ");
        assert!(!editor.searching());
        assert_eq!(editor.search_input(), "ngôn ngữ");
        assert_eq!(editor.scroll, 130.0);
        editor.type_search("\u{1}");
        editor.type_search("qxz913tt");
        view.flush_search(&mut editor)?;
        view.draw(&editor)?;
        assert_eq!(editor.input.query, "qxz913tt");
        assert_eq!(editor.scroll, 0.0);
        view.advance_page(&editor, 0.115)?;
        let pose = view.page_pose();
        editor.type_search("x");
        view.flush_search(&mut editor)?;
        view.draw(&editor)?;
        assert_eq!(view.page_pose(), pose);
        editor.type_search("y");
        view.clear_search(&mut editor)?;
        view.flush_search(&mut editor)?;
        view.draw(&editor)?;
        assert!(!editor.searching() && editor.input.search);
        assert_eq!(editor.search_input(), "");
        assert_eq!(editor.section, Section::Behavior);
        assert!(view.turning_page());
        Ok(())
    }

    #[test]
    fn search_scroll_reveals_new_rows_and_page_changes_interrupt_the_debounce() -> Result<()> {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Privacy);
        let mut view = SettingsView::new(144)?;
        view.draw(&editor)?;
        view.apply_search(&mut editor, "clipboard".into())?;
        view.draw(&editor)?;
        view.advance_page(&editor, 2.0)?;
        assert!(view.max_scroll > 0.0);
        let retention = |action| matches!(action, Action::Slider(Slider::RetentionDays));
        assert!(view.find_hit(retention).is_none());
        editor.scroll = view.max_scroll;
        view.draw(&editor)?;
        let (track, _) = view.find_hit(retention).ok_or("missing retention slider")?;
        assert!(matches!(
            view.hit((540.0, track[1] + track[3] / 2.0)),
            Some((_, Action::Slider(Slider::RetentionDays)))
        ));
        assert!(
            view.find_hit(|action| matches!(action, Action::Slider(Slider::Delay)))
                .is_some()
        );
        // The newly visible results animate once, as on a regular settings page.
        assert!(view.turning_page());
        view.advance_page(&editor, 2.0)?;
        assert!(!view.turning_page());
        view.apply_search(&mut editor, "show".into())?;
        view.draw(&editor)?;
        view.advance_page(&editor, 2.0)?;
        assert!(view.max_scroll > view.viewport_height(&editor));
        let visible = view.page_pose()[1];
        editor.scroll = view.max_scroll;
        view.draw(&editor)?;
        assert!(view.page_pose()[1] > visible);
        assert!(view.turning_page());
        view.advance_page(&editor, 0.1)?;
        editor.type_search(" pending");
        view.select_page(&editor, Section::Behavior)?;
        editor.edit(Action::Page(Section::Behavior), 0.0);
        view.flush_search(&mut editor)?;
        view.draw(&editor)?;
        assert_eq!(editor.search_input(), "");
        assert!(!editor.searching());
        assert_eq!(editor.section, Section::Behavior);
        view.advance_page(&editor, 0.08)?;
        view.apply_search(&mut editor, "bluetooth".into())?;
        view.draw(&editor)?;
        let mut next = SettingsView::new(120)?;
        next.resume_motion(&mut view);
        next.draw(&editor)?;
        assert!(next.turning_page());
        next.reduced_motion = true;
        next.clear_search(&mut editor)?;
        next.draw(&editor)?;
        assert!(!next.turning_page());
        assert!(editor.input.search && !editor.searching());
        Ok(())
    }

    #[test]
    fn donation_qr_uses_fractional_coordinates_and_clips_to_the_viewport() {
        let mut image = RgbaImage::new(6, 4);
        let source = RgbaImage::from_fn(2, 2, |x, _| {
            image::Rgba([if x == 0 { 0 } else { 200 }, 0, 0, 255])
        });
        let mut target = Target {
            image: &mut image,
            scale: 1.0,
            opacity: 1.0,
            origin: (0.5, -1.0),
            clip: Clip {
                left: 1,
                top: 1,
                right: 4,
                bottom: 3,
            },
        };
        draw_scaled(&mut target, &source, [1.0, 1.0, 2.0, 2.0]);
        assert_eq!(image.get_pixel(2, 1)[0], 100);
        assert_eq!(image.get_pixel(2, 0)[0], 0);
        assert_eq!(image.get_pixel(2, 2)[0], 0);
    }

    #[test]
    fn departing_pane_uses_its_own_backdrop_and_preserves_scroll() -> Result<()> {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Privacy);
        let mut view = SettingsView::new(144)?;
        view.draw(&editor)?;
        let mut captures = Vec::new();
        for offset in [0.0, 260.0] {
            editor.scroll = offset;
            view.draw(&editor)?;
            let wave = Wave::capture(&mut view, &editor)?;
            assert_eq!(wave.sharp.get_pixel(3, 20).0, [9, 9, 10, 255]);
            // Inside the card padding, outside the local-only panel and fades.
            assert_eq!(wave.sharp.get_pixel(32, 25).0, [9, 9, 9, 255]);
            assert_eq!(editor.scroll, offset);
            captures.push(wave.sharp);
        }
        assert!(captures[0] != captures[1]);
        Ok(())
    }

    #[test]
    fn clipping_behind_the_wave_preserves_every_pixel_and_hit() -> Result<()> {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        let mut view = SettingsView::new(144)?;
        let mut reference = SettingsView::new(144)?;
        for renderer in [&mut view, &mut reference] {
            renderer.draw(&editor)?;
        }
        for section in [Section::Privacy, Section::Behavior] {
            view.select_page(&editor, section)?;
            reference.select_page(&editor, section)?;
            editor.edit(Action::Page(section), 0.0);
            for elapsed in [0.0, 0.04, 0.07, 0.04, 0.09, 0.10, 0.012, 1.0] {
                view.advance_page(&editor, elapsed)?;
                reference.tick_page(elapsed)?;
                reference.navigation.advance(elapsed, false);
                let mut wave = reference.turn.as_mut().and_then(|turn| turn.wave.take());
                reference.draw(&editor)?;
                if let Some(overlay) = &mut wave {
                    let turn = reference.turn.as_mut().ok_or("Missing animation")?;
                    let t = spline(progress(turn.elapsed_ms, WAVE_MS), (0.4, 0.0), (0.2, 1.0));
                    let mut target = Target {
                        clip: Clip {
                            left: 0,
                            top: 0,
                            right: reference.image.width(),
                            bottom: reference.image.height(),
                        },
                        image: &mut reference.image,
                        scale: reference.scale,
                        origin: (0.0, 0.0),
                        opacity: 1.0,
                    };
                    overlay.paint(&mut target, turn.forward, t);
                    turn.wave = wave;
                }
                assert!(view.image == reference.image, "{section:?} {elapsed}");
                assert!(
                    view.hits
                        .iter()
                        .map(|h| h.0)
                        .eq(reference.hits.iter().map(|h| h.0))
                );
            }
        }
        Ok(())
    }

    #[test]
    fn sampling_preserves_the_viewport_origin_between_device_pixels() {
        // At 150% the surface starts at x = 313.5. The first covered pixel
        // has its center at 314.5, a full pixel into the bitmap.
        let x = coordinate(314, 313.5, 978.0, 652);
        assert_eq!(x.index, 0);
        assert_eq!(x.weight, 43);
        let y = coordinate(936, 270.08505, 666.51495, 423);
        assert_eq!((y.index, y.weight), (421, 256));
    }

    #[test]
    fn a_second_switch_captures_the_wave_still_on_screen() -> Result<()> {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        let mut view = SettingsView::new(96)?;
        view.draw(&editor)?;
        view.select_page(&editor, Section::Privacy)?;
        editor.edit(Action::Page(Section::Privacy), 0.0);
        view.draw(&editor)?;
        view.advance_page(&editor, 0.115)?;
        let composite = Wave::capture(&mut view, &editor)?;
        let turn = view.turn.as_mut().ok_or("No page transition")?;
        turn.wave = None;
        let destination = Wave::capture(&mut view, &editor)?;
        assert!(composite.sharp != destination.sharp);
        Ok(())
    }

    #[test]
    fn all_sections_settle_on_their_normal_layout_and_action_bounds() -> Result<()> {
        let data = NotchSettings {
            language: "vi".into(),
            ..Default::default()
        };
        let mut view = SettingsView::new(120)?;
        let mut reference = SettingsView::new(120)?;
        let mut editor = Editor::new(&data, Section::Behavior);
        view.draw(&editor)?;
        for (section, _) in SECTIONS {
            view.select_page(&editor, section)?;
            editor.edit(Action::Page(section), 0.0);
            view.draw(&editor)?;
            assert!(view.turning_page(), "{section:?}");
            view.advance_page(&editor, 0.17)?;
            for _ in 0..120 {
                view.navigation.advance(1.0 / 60.0, false);
            }
            view.advance_page(&editor, 3.0)?;
            reference.draw(&editor)?;
            assert!(!view.turning_page(), "{section:?}");
            assert!(
                view.image == reference.image,
                "{section:?} left stale pixels"
            );
            assert!(
                view.hits
                    .iter()
                    .map(|h| h.0)
                    .eq(reference.hits.iter().map(|h| h.0)),
                "{section:?} left displaced hit areas"
            );
        }
        Ok(())
    }

    #[test]
    fn page_turn_tracks_visible_components_and_settles_on_the_static_page() -> Result<()> {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        let mut view = SettingsView::new(120)?;
        view.draw(&editor)?;
        view.select_page(&editor, Section::Privacy)?;
        editor.edit(Action::Page(Section::Privacy), 0.0);
        view.draw(&editor)?;
        assert_eq!(
            view.page_pose(),
            [0.0, 9.0, 0.0, -14.0, 0.0, -20.0, 0.0, 7.0]
        );
        view.advance_page(&editor, 0.1)?;
        let pose = view.page_pose();
        assert!(pose[0] > 0.0 && pose[0] < 1.0);
        assert!(pose[2] > 0.0 && pose[2] < 1.0);
        assert_eq!(pose[4], 0.0);
        let mut resized = SettingsView::new(144)?;
        resized.resume_motion(&mut view);
        resized.draw(&editor)?;
        assert_eq!(pose, resized.page_pose());
        for _ in 0..60 {
            resized.advance_page(&editor, 1.0 / 60.0)?;
        }
        assert!(!resized.turning_page());
        let mut expected = SettingsView::new(144)?;
        expected.draw(&editor)?;
        assert!(resized.image == expected.image);
        Ok(())
    }

    #[test]
    fn scroll_reveals_new_controls_once_and_keeps_their_hits_in_sync() -> Result<()> {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        let mut view = SettingsView::new(96)?;
        view.draw(&editor)?;
        view.select_page(&editor, Section::Behavior)?;
        editor.edit(Action::Page(Section::Behavior), 0.0);
        view.draw(&editor)?;
        assert_eq!(view.page_pose()[1], 8.0);
        let first_toggle = |view: &SettingsView| {
            view.hits
                .iter()
                .find_map(|(rect, action)| matches!(action, Action::Toggle(_)).then_some(rect[1]))
        };
        let start = first_toggle(&view).ok_or("Missing AutoStart toggle")?;
        view.advance_page(&editor, 1.2)?;
        let rest = first_toggle(&view).ok_or("Missing settled toggle")?;
        assert!((rest - start - 14.0).abs() < 0.001);
        assert!(!view.turning_page());
        editor.scroll = 310.0;
        view.draw(&editor)?;
        assert!(view.turning_page());
        assert!(view.page_pose()[1] > 8.0);
        view.advance_page(&editor, 1.2)?;
        editor.scroll = 0.0;
        view.draw(&editor)?;
        assert!(!view.turning_page());
        assert_eq!(first_toggle(&view), Some(rest));
        Ok(())
    }

    #[test]
    fn switching_during_entrance_animates_both_the_panel_and_the_dropdown() -> Result<()> {
        use crate::settings_editor::Choice;
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::Appearance);
        let mut view = SettingsView::new(120)?;
        view.open_from([0.0, -100.0, 230.0, 32.0])?;
        view.draw(&editor)?;
        view.advance_entrance(&editor, 0.81)?;
        view.select_page(&editor, Section::System)?;
        editor.edit(Action::Page(Section::System), 0.0);
        view.draw(&editor)?;
        assert!(!view.sidebar_only());
        view.advance_entrance(&editor, 0.2)?;
        assert!(view.page_pose()[2] > 0.0);
        editor.edit(Action::Dropdown(Choice::Language), 0.0);
        view.draw(&editor)?;
        let before = view.dropdown_frame().ok_or("Missing language menu")?.1;
        view.advance_entrance(&editor, 0.04)?;
        assert!(view.dropdown_frame().ok_or("Lost language menu")?.1[5] > before[5]);
        Ok(())
    }

    #[test]
    fn rapid_switch_skips_the_snapshot_and_reduced_motion_finishes_the_reveal() -> Result<()> {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        let mut view = SettingsView::new(96)?;
        view.draw(&editor)?;
        view.select_page(&editor, Section::Privacy)?;
        editor.edit(Action::Page(Section::Privacy), 0.0);
        view.draw(&editor)?;
        view.advance_page(&editor, 0.080)?;
        view.select_page(&editor, Section::Behavior)?;
        editor.edit(Action::Page(Section::Behavior), 0.0);
        view.draw(&editor)?;
        view.advance_page(&editor, 0.100)?;
        let pose = view.page_pose();
        assert_eq!(pose[0], 0.0);
        assert_eq!(pose[1], 8.0);
        assert!(pose[2] > 0.0 && pose[7] < 0.0);
        view.reduced_motion = true;
        view.advance_page(&editor, 0.016)?;
        assert!(!view.turning_page());
        assert!(!view.navigation.moving());
        Ok(())
    }
}

const WAVE_MS: f64 = 350.0;
const TITLE_MS: f64 = 280.0;
const VIEWPORT_END: f64 = CONTENT_END + 14.0;
const MAX_STEPS: usize = 32;

struct Component {
    step: ProgressiveBlurStep,
    start_ms: f64,
    resting_opacity: f64,
}

impl Component {
    fn pose(&self, elapsed_ms: f64) -> Slide {
        Slide::new(
            elapsed_ms - self.start_ms,
            f64::from(self.step.fade_duration_ms),
            f64::from(self.step.slide_duration_ms),
            self.step.start_translate_y,
        )
    }
}

// Keep the layout index even for offscreen controls. Scrolling only animates
// newly exposed components and keeps the original batch's timing intact.
pub(super) struct PageTurn {
    forward: bool,
    title_offset: f64,
    first_delay_ms: i32,
    elapsed_ms: f64,
    end_ms: f64,
    wave: Option<Wave>,
    components: Vec<Option<Component>>,
    pending: Vec<(usize, bool)>,
    cursor: usize,
}

impl PageTurn {
    fn new(forward: bool, title_offset: f64, wave: Option<Wave>) -> Self {
        Self {
            forward,
            title_offset,
            first_delay_ms: 60,
            elapsed_ms: 0.0,
            end_ms: WAVE_MS,
            wave,
            components: Vec::new(),
            pending: Vec::new(),
            cursor: 0,
        }
    }

    pub(super) fn begin_frame(&mut self) {
        self.cursor = 0;
    }

    pub(super) fn peek_opacity(&self) -> f64 {
        self.components
            .get(self.cursor)
            .and_then(|c| c.as_ref())
            .map_or(1.0, |c| c.pose(self.elapsed_ms).opacity)
    }

    fn next(&mut self, slide: Option<bool>, opacity: f64) -> Slide {
        let index = self.cursor;
        self.cursor += 1;
        if let Some(Some(component)) = self.components.get_mut(index) {
            component.resting_opacity = opacity;
            return component.pose(self.elapsed_ms);
        }
        if let Some(slide) = slide {
            self.pending.push((index, slide));
            return Slide {
                opacity: 0.0,
                y: if slide { -14.0 } else { 0.0 },
            };
        }
        Slide::REST
    }

    fn cascade(count: usize, base_delay_ms: i32) -> Result<[ProgressiveBlurStep; MAX_STEPS]> {
        let mut steps = [ProgressiveBlurStep {
            delay_ms: 0,
            fade_duration_ms: 0,
            slide_duration_ms: 0,
            blur_duration_ms: 0,
            start_blur_radius: 0.0,
            start_opacity: 0.0,
            start_translate_y: 0.0,
        }; MAX_STEPS];
        compute_progressive_blur_cascade(
            ProgressiveBlurCascadeInput {
                item_count: i32::try_from(count)?,
                base_delay_ms,
                direction: -1,
                is_menu_list: false,
            },
            &mut steps,
        )?;
        Ok(steps)
    }

    pub(super) fn finish_frame(&mut self) -> Result<bool> {
        let total = self.pending.len();
        if total == 0 {
            return Ok(false);
        }
        let base_delay_ms = std::mem::take(&mut self.first_delay_ms);
        let count = total.min(MAX_STEPS);
        let steps = Self::cascade(count, base_delay_ms)?;
        let span = f64::from(steps[count - 1].delay_ms - base_delay_ms);
        let intervals = f64::from(u32::try_from(total - 1)?);
        for (index, (slot, slide)) in self.pending.drain(..).enumerate() {
            let mut step = steps[index.min(count - 1)];
            if !slide {
                step.start_translate_y = 0.0;
            }
            let delay = if total > count {
                f64::from(base_delay_ms) + span * f64::from(u32::try_from(index)?) / intervals
            } else {
                f64::from(step.delay_ms)
            };
            let start_ms = self.elapsed_ms + delay;
            self.end_ms = self
                .end_ms
                .max(start_ms + f64::from(step.slide_duration_ms));
            if self.components.len() <= slot {
                self.components.resize_with(slot + 1, || None);
            }
            self.components[slot] = Some(Component {
                step,
                start_ms,
                resting_opacity: 1.0,
            });
        }
        Ok(true)
    }

    pub(super) fn heading(&self) -> Slide {
        if self.title_offset == 0.0 {
            return Slide::REST;
        }
        let t = progress(self.elapsed_ms, TITLE_MS);
        Slide {
            opacity: t,
            y: self.title_offset * (1.0 - t).powi(3),
        }
    }

    fn sweep(&self) -> f64 {
        if self.wave.is_some() {
            spline(progress(self.elapsed_ms, WAVE_MS), (0.4, 0.0), (0.2, 1.0))
        } else {
            0.0
        }
    }

    pub(super) fn clip_content(&mut self, target: &mut Target<'_>, top: f64, enabled: bool) {
        let Some(wave) = &self.wave else { return };
        if !enabled || (wave.top - top).abs() > 0.001 {
            self.wave = None;
            return;
        }
        // Only clip drawing. Layout and hit testing still cover the live page.
        let height = wave.height;
        let band = wave.band();
        let exposed = (self.sweep() * (height + band) - 0.02 * band).clamp(0.0, height);
        let y = top + target.origin.1;
        let clip = &mut target.clip;
        if self.forward {
            clip.bottom = clip.bottom.min(pixel(y + exposed, target.scale));
        } else {
            clip.top = clip
                .top
                .max(pixel(y + height - exposed, target.scale))
                .min(clip.bottom);
        }
    }

    pub(super) fn paint_wave(&mut self, target: &mut Target<'_>) {
        if !self.pending.is_empty() {
            // The layout pass will be redrawn once the stagger has been measured.
            return;
        }
        let sweep = self.sweep();
        if let Some(wave) = &mut self.wave {
            wave.paint(target, self.forward, sweep);
        }
    }
}

impl Ui<'_> {
    // Widget templates (including a slider's label, value and hint) move as
    // one component. Shift their hit rectangles before the viewport clips them.
    pub(super) fn component<T>(
        &mut self,
        top: f64,
        height: f64,
        draw: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        self.reveal((top, height), true, draw)
    }

    pub(super) fn reveal<T>(
        &mut self,
        (top, height): (f64, f64),
        slide: bool,
        draw: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let Some(turn) = self.turn.take() else {
            return draw(self);
        };
        let opacity = self.canvas.target.opacity;
        let visible = top <= VIEWPORT_END && top + height >= self.top && height > 0.0;
        let pose = turn.next(visible.then_some(slide), opacity);
        let y = self.canvas.target.origin.1;
        self.canvas.target.opacity *= pose.opacity;
        self.canvas.target.origin.1 += pose.y;
        let first = self.hits.len();
        let result = draw(self);
        for (rect, _) in &mut self.hits[first..] {
            rect[1] += pose.y;
        }
        self.canvas.target.origin.1 = y;
        self.canvas.target.opacity = opacity;
        self.turn = Some(turn);
        result
    }
}

// ChangelogBlurWave captures the visible viewport once, with a 256K pixel
// budget. Keep the soft sample small and interpolate only inside the band.
struct Wave {
    left: f64,
    width: f64,
    height: f64,
    top: f64,
    sharp: RgbaImage,
    soft: RgbaImage,
    columns: Vec<(Sample, Sample)>,
}

fn pixel(dip: f64, scale: f64) -> u32 {
    round_to_i32_ties_even(dip * scale).unsigned_abs()
}

fn coordinate(index: u32, origin: f64, pixels: f64, samples: u32) -> Sample {
    let position = (f64::from(index) + 0.5 - origin) * f64::from(samples) / pixels;
    Sample::new(position - 0.5, samples)
}

struct Scanline<'a> {
    first: &'a [[u8; 4]],
    second: &'a [[u8; 4]],
    weight: u32,
}

impl<'a> Scanline<'a> {
    fn new(image: &'a RgbaImage, y: Sample) -> Self {
        let stride = image.width() as usize;
        let data = image.as_raw().as_chunks::<4>().0;
        let rows = &data[y.index * stride..];
        Self {
            first: &rows[..stride],
            second: &rows[stride..2 * stride],
            weight: y.weight,
        }
    }

    #[inline]
    fn sample(&self, x: Sample) -> [u8; 4] {
        let top_left = self.first[x.index];
        let top_right = self.first[x.index + 1];
        let bottom_left = self.second[x.index];
        let bottom_right = self.second[x.index + 1];
        if top_left == top_right && top_left == bottom_left && top_left == bottom_right {
            return top_left;
        }
        lerp(
            lerp(top_left, top_right, x.weight),
            lerp(bottom_left, bottom_right, x.weight),
            self.weight,
        )
    }
}

pub(super) fn draw_scaled(target: &mut Target<'_>, source: &RgbaImage, rect: [f64; 4]) {
    let [x, y, width, height] = rect;
    let left = (x + target.origin.0) * target.scale;
    let top = (y + target.origin.1) * target.scale;
    let pixel_width = width * target.scale;
    let pixel_height = height * target.scale;
    let edge = |value| round_to_i32_ties_even(value).max(0).unsigned_abs();
    let x0 = edge(left).max(target.clip.left);
    let x1 = edge(left + pixel_width).min(target.clip.right);
    let y0 = edge(top).max(target.clip.top);
    let y1 = edge(top + pixel_height).min(target.clip.bottom);
    if x0 >= x1 || y0 >= y1 || target.opacity <= 0.0 {
        return;
    }
    let columns: Vec<_> = (x0..x1)
        .map(|col| coordinate(col, left, pixel_width, source.width()))
        .collect();
    for row in y0..y1 {
        let line = Scanline::new(source, coordinate(row, top, pixel_height, source.height()));
        for (col, &sample) in (x0..x1).zip(&columns) {
            let [red, green, blue, alpha] = line.sample(sample);
            target.blend((col, row), [red, green, blue], f64::from(alpha) / 255.0);
        }
    }
}

impl Wave {
    const LEFT: f64 = 209.0;
    const WIDTH: f64 = 652.0;

    fn capture(view: &mut SettingsView, editor: &Editor) -> Result<Self> {
        let top = view.content_top(editor);
        let height = VIEWPORT_END - top;
        let ratio = view.scale.min((262_144.0 / (Self::WIDTH * height)).sqrt());
        let width_px = pixel((Self::WIDTH * ratio).ceil(), 1.0);
        let height_px = pixel((height * ratio).ceil(), 1.0);
        let mut sharp = RgbaImage::from_pixel(width_px, height_px, image::Rgba([9, 9, 10, 255]));
        let target = Target {
            clip: Clip {
                left: 0,
                top: 0,
                right: width_px,
                bottom: height_px,
            },
            image: &mut sharp,
            origin: (-Self::LEFT, -top),
            scale: ratio,
            opacity: 1.0,
        };
        Self::draw_pane(view, editor, target)?;
        Ok(Self::from_image(sharp, Self::LEFT, top, Self::WIDTH, height))
    }

    fn from_image(sharp: RgbaImage, left: f64, top: f64, width: f64, height: f64) -> Self {
        let soft = imageops::thumbnail(
            &sharp,
            pixel((width / 7.0).ceil(), 1.0),
            pixel((height / 7.0).ceil(), 1.0),
        );
        Self {
            left,
            width,
            height,
            top,
            sharp,
            soft,
            columns: Vec::new(),
        }
    }

    // WPF draws a VisualBrush of SettingsPane at the bitmap DPI before the
    // editor resets its scroll offset. An interrupted wave is part of the pane.
    fn draw_pane(view: &mut SettingsView, editor: &Editor, mut target: Target<'_>) -> Result<()> {
        if view.history.is_some() {
            let rect = [0.0, 0.0, SettingsView::WIDTH, SettingsView::HEIGHT];
            draw_scaled(&mut target, &view.image, rect);
            return Ok(());
        }
        let mut font = view.font.snapshot(target.scale);
        let (accent, strong) = view.current_accent(editor);
        let mut feedback = view.feedback.clone();
        feedback.begin(editor.input.keyboard_focus, view.reduced_motion);
        let mut ui = Ui {
            feedback: &mut feedback,
            control_right: 805.2,
            // #F0080808 composited on the wave's opaque backdrop.
            card_fill: [9; 3],
            card_height: view.card_height,
            canvas: Canvas {
                font: &mut font,
                target,
            },
            qr: view.qr.as_ref(),
            icons: &view.icons,
            update_icons: &view.update_icons,
            editor,
            locale: &view.locale,
            hits: &mut Vec::new(),
            accent,
            strong,
            top: view.content_top(editor),
            turn: view.turn.as_mut(),
            caret_visible: false,
            main_thumb_state: super::dropdown::ThumbState::Idle,
        };
        ui.content(view.search_index.as_ref())?;
        Ok(())
    }

    fn band(&self) -> f64 {
        let length = self.height;
        (length * 0.30).clamp(64.0, 168.0).min(length)
    }

    fn prepare_columns(&mut self, start: f64, scale: f64, range: std::ops::Range<u32>) {
        if self.columns.len() != range.len() {
            self.columns = range
                .map(|x| {
                    let at = |samples| coordinate(x, start * scale, self.width * scale, samples);
                    (at(self.sharp.width()), at(self.soft.width()))
                })
                .collect();
        }
    }

    fn paint(&mut self, target: &mut Target<'_>, forward: bool, progress: f64) {
        let scale = target.scale;
        let origin = (self.left + target.origin.0, self.top + target.origin.1);
        let length = self.height;
        // Round the clip only. DIPs map to fractional sample positions.
        let left = pixel(origin.0, scale);
        let right = pixel(origin.0 + self.width, scale).min(target.image.width());
        let top = pixel(origin.1, scale);
        let bottom = pixel(origin.1 + length, scale).min(target.image.height());
        self.prepare_columns(origin.0, scale, left..right);
        let band = self.band();
        let head = progress * (length + band);
        let stride = target.image.width() as usize;
        let dest = target.image.as_mut().as_chunks_mut::<4>().0;
        for y in top..bottom {
            let local_y = (f64::from(y) + 0.5) / scale - origin.1;
            let distance = if forward { local_y } else { length - local_y };
            let t = 1.0 + (distance - head) / band;
            if t > 0.0 {
                let offset = y as usize * stride;
                let row = &mut dest[offset + left as usize..offset + right as usize];
                let fraction = local_y / length;
                self.paint_row(row, fraction, t);
            }
        }
    }

    fn paint_row(&self, row: &mut [[u8; 4]], fraction: f64, t: f64) {
        let at = |image: &RgbaImage| {
            Sample::new(fraction * f64::from(image.height()) - 0.5, image.height())
        };
        let sharp = Scanline::new(&self.sharp, at(&self.sharp));
        if t >= 0.98 {
            for (dst, &(x, _)) in row.iter_mut().zip(&self.columns) {
                *dst = sharp.sample(x);
            }
            return;
        }
        let soft = Scanline::new(&self.soft, at(&self.soft));
        let blur = pixel((t / 0.46).min(1.0), 256.0);
        let detail = pixel(((t - 0.40) / 0.58).clamp(0.0, 1.0), 256.0);
        for (dst, &(x, sx)) in row.iter_mut().zip(&self.columns) {
            let background = lerp(*dst, soft.sample(sx), blur);
            *dst = lerp(background, sharp.sample(x), detail);
        }
    }
}

impl SettingsView {
    pub(super) fn reveal_after_history(&mut self) {
        self.turn = (!self.reduced_motion).then(|| PageTurn::new(false, 0.0, None));
    }

    pub fn flush_search(&mut self, editor: &mut Editor) -> Result<()> {
        if let Some(query) = editor.input.pending_query.take() {
            self.apply_search(editor, query)?;
        }
        Ok(())
    }

    pub fn clear_search(&mut self, editor: &mut Editor) -> Result<()> {
        self.apply_search(editor, String::new())?;
        editor.edit(super::Action::ClearSearch, 0.0);
        Ok(())
    }

    fn begin_search(&mut self, editor: &Editor, entering: bool) -> Result<()> {
        let wave = editor
            .data
            .enable_blur_effects
            .then(|| Wave::capture(self, editor))
            .transpose()?;
        let source = (!editor.searching()).then_some(editor.section);
        let destination = (!entering).then_some(editor.section);
        self.header_icon.select(source, destination)?;
        // Search sweeps upward independently of the last sidebar direction.
        let offset = if entering {
            self.turn
                .as_ref()
                .map_or(7.0, |turn| if turn.title_offset < 0.0 { -7.0 } else { 7.0 })
        } else {
            0.0
        };
        self.turn = Some(PageTurn::new(!entering, offset, wave));
        Ok(())
    }

    pub fn apply_search(&mut self, editor: &mut Editor, query: String) -> Result<()> {
        let entering = !query.trim().is_empty();
        if self.reduced_motion {
            self.turn = None;
            self.header_icon.finish();
        } else if entering != editor.searching() || self.history_open() {
            self.begin_search(editor, entering)?;
        } else if entering && query.trim() != editor.input.query.trim() {
            super::pages::search::Index::refresh(&mut self.search_index, editor, &self.locale);
            let index = self.search_index.as_mut().ok_or("Missing search index")?;
            if index.changes_empty_state(editor, &query) {
                // Switching between rows and the empty state preserves a live header and wave.
                let turn = self
                    .turn
                    .get_or_insert_with(|| PageTurn::new(false, 0.0, None));
                turn.components.clear();
                turn.pending.clear();
                turn.first_delay_ms = 0;
                turn.end_ms = WAVE_MS;
            }
        }
        self.history = None;
        editor.input.query = query;
        editor.input.pending_query = None;
        editor.reset_scroll();
        Ok(())
    }

    pub fn select_page(&mut self, editor: &Editor, section: Section) -> Result<()> {
        let previous = self.navigation.selected;
        if previous == section && !editor.searching() {
            self.back_from_history(editor);
            return Ok(());
        }
        if self.reduced_motion {
            self.history = None;
            self.navigation.select(section, true);
            self.turn = None;
            self.header_icon.finish();
            return Ok(());
        }
        let rapid = self
            .turn
            .as_ref()
            .is_some_and(|turn| turn.elapsed_ms < 110.0);
        let wave = (editor.data.enable_blur_effects && !rapid)
            .then(|| Wave::capture(self, editor))
            .transpose()?;
        let source = (!editor.searching()).then_some(previous);
        self.header_icon.select(source, Some(section))?;
        self.history = None;
        self.navigation.select(section, false);
        let forward = section as u8 > previous as u8;
        self.turn = Some(PageTurn::new(
            forward,
            if forward { 7.0 } else { -7.0 },
            wave,
        ));
        Ok(())
    }

    pub(crate) fn show_question(&mut self, page: super::Personalization, blur: bool) {
        let rapid = self
            .turn
            .as_ref()
            .is_some_and(|turn| turn.elapsed_ms < 110.0);
        self.turn = (!self.reduced_motion).then(|| {
            let wave = (blur && !rapid).then(|| {
                let left = 25.0;
                let top = 30.0;
                let width = Self::PANEL_WIDTH - 2.0 * left;
                let height = Self::PANEL_HEIGHT - 2.0 * top;
                let x = pixel(left, self.scale);
                let y = pixel(top, self.scale);
                let sharp = imageops::crop_imm(
                    &self.image,
                    x,
                    y,
                    pixel(left + width, self.scale) - x,
                    pixel(top + height, self.scale) - y,
                )
                .to_image();
                Wave::from_image(sharp, left, top, width, height)
            });
            PageTurn::new(true, 0.0, wave)
        });
        self.personalization = Some(page);
        self.control_input(None, None);
    }

    pub(crate) fn question_visible(&self) -> bool {
        self.turn.as_ref().is_none_or(|turn| {
            turn.components
                .iter()
                .flatten()
                .next_back()
                .is_some_and(|item| item.pose(turn.elapsed_ms).opacity >= 0.5)
        })
    }

    pub fn turning_page(&self) -> bool {
        self.history
            .as_ref()
            .is_some_and(super::history::Pane::moving)
            || self.header_icon.moving()
            || self
                .turn
                .as_ref()
                .is_some_and(|turn| turn.elapsed_ms < turn.end_ms)
    }

    pub fn page_pose(&self) -> [f64; 8] {
        let Some(turn) = &self.turn else {
            return [0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0];
        };
        let items = turn.components.iter().flatten();
        let count = items.clone().count();
        let pose = |item: Option<&Component>| {
            item.map_or(Slide::REST, |c| {
                let mut current = c.pose(turn.elapsed_ms);
                current.opacity *= c.resting_opacity;
                current
            })
        };
        let first = pose(items.clone().next());
        let last = pose(items.last());
        let title = turn.heading();
        [
            turn.sweep(),
            f64::from(u32::try_from(count).unwrap_or(u32::MAX)),
            first.opacity,
            first.y,
            last.opacity,
            last.y,
            title.opacity,
            title.y,
        ]
    }

    pub(super) fn tick_page(&mut self, seconds: f64) -> Result<()> {
        if let Some(pane) = &mut self.history {
            pane.advance(seconds);
        }
        if self.reduced_motion {
            self.turn = None;
            self.header_icon.finish();
        } else if let Some(turn) = &mut self.turn {
            self.header_icon.advance(seconds)?;
            turn.elapsed_ms += seconds * 1000.0;
            if turn.elapsed_ms >= WAVE_MS - 0.00001 {
                turn.wave = None;
            }
        }
        Ok(())
    }

    pub fn advance_page(&mut self, editor: &Editor, seconds: f64) -> Result<()> {
        self.feedback.advance(seconds);
        self.tick_page(seconds)?;
        self.navigation.advance(seconds, self.reduced_motion);
        if self.shadow_moving() {
            self.advance_shadow(seconds, editor.data.enable_shadow);
        }
        self.advance_notice(seconds);
        self.tick_dropdown(seconds);
        self.draw(editor)
    }
}
