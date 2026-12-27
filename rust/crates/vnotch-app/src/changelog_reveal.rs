//! SettingsWindow.RevealSettingsContent starts notes and the version column together.
use crate::Result;
use crate::motion::{exponential, progress};
use vnotch_core::platform::{
    ProgressiveBlurCascadeInput, ProgressiveBlurStep, compute_progressive_blur_cascade,
};

#[derive(Default)]
pub(super) struct Reveal {
    steps: Vec<ProgressiveBlurStep>,
    elapsed: f64,
    columns: bool,
}

impl Reveal {
    pub fn start(&mut self, notes: usize, versions: usize) -> Result<()> {
        self.elapsed = 0.0;
        self.columns = versions > 0;
        self.steps.resize(
            notes.max(versions).min(32),
            ProgressiveBlurStep {
                delay_ms: 0,
                fade_duration_ms: 0,
                slide_duration_ms: 0,
                blur_duration_ms: 0,
                start_blur_radius: 0.0,
                start_opacity: 0.0,
                start_translate_y: 0.0,
            },
        );
        let input = ProgressiveBlurCascadeInput {
            item_count: self.steps.len().try_into()?,
            base_delay_ms: 0,
            direction: -1,
            is_menu_list: false,
        };
        compute_progressive_blur_cascade(input, &mut self.steps)?;
        Ok(())
    }

    pub fn tick(&mut self, seconds: f64) {
        self.elapsed += seconds.max(0.0) * 1000.0;
        if let Some(last) = self.steps.last()
            && self.elapsed >= f64::from(last.delay_ms + last.slide_duration_ms)
        {
            self.steps.clear();
        }
    }
    pub fn moving(&self) -> bool {
        !self.steps.is_empty()
    }
    pub fn pose(&self, index: usize, versions: bool) -> (f64, f64) {
        let Some(last) = self.steps.last() else {
            return (1.0, 0.0);
        };
        if versions && !self.columns {
            return (1.0, 0.0);
        }
        let step = self.steps.get(index).unwrap_or(last);
        // SettingsWindow uses the last step for the remaining standalone
        // Changelog elements. Only appended Settings batches stretch the delay.
        let delay = f64::from(step.delay_ms);
        let ease = |duration| exponential(progress(self.elapsed - delay, f64::from(duration)), 6.0);
        (
            ease(step.fade_duration_ms),
            step.start_translate_y * (1.0 - ease(step.slide_duration_ms)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_columns_start_together_and_only_notes_replay() -> Result<()> {
        let mut reveal = Reveal::default();
        reveal.start(45, 12)?;
        assert_eq!(reveal.pose(0, true), reveal.pose(0, false));
        reveal.tick(0.05);
        assert!(reveal.pose(0, false).0 > reveal.pose(44, false).0);
        assert_eq!(reveal.pose(31, false), reveal.pose(44, false));
        reveal.start(4, 0)?;
        assert_eq!(reveal.pose(0, true), (1.0, 0.0));
        assert_eq!(reveal.pose(0, false).0, 0.0);
        reveal.tick(3.0);
        assert!(!reveal.moving());
        Ok(())
    }
}
