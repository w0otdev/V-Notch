use crate::motion::{Curve, HoverFade, PressBounce, ValueTween, haptic_bounce, mix, progress};
use crate::text_field::{Modifiers, TextField, TextMove};
use std::io;
use std::path::PathBuf;
use vnotch_core::VnCoreError;
use vnotch_core::audio::noise::{
    DEFAULT_NOISE_VOLUME, NOISE_CATALOG, NOISE_KIND_COUNT, NoisePreferences,
};
use vnotch_core::foundation::math::{MotionMode, elastic_slider_overscroll};
use vnotch_core::power::{
    CountdownEngine, CountdownTickPod, format_remaining_ticks, parse_custom_duration_ticks,
};
use vnotch_rust::sys::m07::noise::{
    NoiseCommand, NoiseSnapshot, create_noise_session, destroy_noise_session, handle_noise_command,
};

#[cfg(test)]
mod tests {
    use super::*;
    use vnotch_core::power::TICKS_PER_SECOND;

    #[test]
    fn pointer_release_must_match_the_armed_timer_control() -> Result<(), VnCoreError> {
        let mut timer = Timer::default();
        timer.pointer_down(Control::Play, (100.0, 0), false)?;
        assert!(!timer.state().is_running);
        assert!(timer.pose(145.0).play_scale < 1.0);
        timer.pointer_up(Some(Control::Reset), (150.0, 500_000), false)?;
        assert!(!timer.state().is_running);
        assert!(timer.pose(248.0).play_scale > 1.0);
        timer.pointer_down(Control::Play, (250.0, 1_000_000), false)?;
        timer.pointer_up(Some(Control::Play), (290.0, 1_500_000), false)?;
        assert!(timer.state().is_running);
        timer.pointer_down(Control::Reset, (300.0, 2_000_000), false)?;
        timer.pointer_up(None, (350.0, 2_500_000), false)?;
        assert!(timer.state().is_running);
        assert_eq!(timer.held, Control::None);
        Ok(())
    }

    #[test]
    fn cancelling_an_ambient_press_restores_the_chip_without_starting_audio()
    -> Result<(), VnCoreError> {
        let mut timer = Timer::default();
        let initial = timer.noise.playing_kind;
        timer.pointer_down(Control::Noise(1), (0.0, 0), false)?;
        assert!(timer.pose(100.0).extra.chip_opacity[1] < 0.9);
        assert_eq!(timer.noise.playing_kind, initial);
        timer.pointer_up(None, (100.0, 1_000_000), false)?;
        assert_eq!(timer.noise.playing_kind, initial);
        assert_eq!(timer.pose(320.0).extra.chip_opacity[1], 1.0);
        assert!(timer.session.is_none());
        Ok(())
    }

    #[test]
    fn leaving_ambient_controls_releases_their_visual_hold() -> Result<(), VnCoreError> {
        let mut timer = Timer::default();
        timer.pointer_down(Control::Noise(0), (0.0, 0), false)?;
        timer.drag_button((55.0, 315.0));
        timer.drag_button((75.0, 315.0));
        assert!(timer.pose(90.0).chip_offset[0].0 > 0.0);
        timer.hover(None, 100.0, false);
        assert_eq!(timer.pose(325.0).extra.chip_opacity[0], 1.0);
        timer.pointer_up(None, (310.0, 0), false)?;
        timer.pointer_down(Control::Mute, (320.0, 0), false)?;
        assert!((0.88..0.90).contains(&timer.pose(405.0).speaker_scale));
        timer.hover(None, 420.0, false);
        timer.pointer_up(None, (440.0, 0), false)?;
        assert_eq!(timer.pose(640.0).speaker_scale, 1.0);
        assert!(timer.session.is_none());
        Ok(())
    }

    #[test]
    fn ambient_preferences_persist_and_reload_from_prefs_dir() -> crate::Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "vnotch-noise-prefs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let mut first = Timer::default();
        first.load_preferences_from(dir.clone())?;
        first.press(Control::Volume(0.75), 0)?;
        first.press(Control::Sync, 0)?;
        drop(first);

        let mut reloaded = Timer::default();
        reloaded.load_preferences_from(dir.clone())?;
        assert!((reloaded.noise.volume - 0.75).abs() < 1e-4);
        assert!(reloaded.noise.sync_with_timer);
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }

    #[test]
    fn timer_blur_commits_valid_edits_and_clears_invalid_ones() -> Result<(), VnCoreError> {
        let mut timer = Timer::default();
        timer.press_at(Control::Edit, (0.0, 0), false)?;
        timer.insert_input("42s", 100.0);
        timer.place_input(1, 120.0, false);
        timer.place_input(2, 130.0, true);
        assert_eq!(timer.selected_text(), "2");
        timer.blur((140.0, 0), false);
        assert_eq!(timer.input(), None);
        assert_eq!(timer.state().duration_ticks, 42 * TICKS_PER_SECOND);
        assert!(timer.pose(195.0).digit_flash > 0.0);
        timer.press_at(Control::Edit, (600.0, 0), false)?;
        timer.insert_input("?", 620.0);
        timer.blur((650.0, 0), true);
        assert_eq!(timer.visible_input(660.0), None);
        assert!(!timer.invalid);
        assert_eq!(timer.state().duration_ticks, 42 * TICKS_PER_SECOND);
        Ok(())
    }

    #[test]
    fn editing_pauses_and_only_commits_valid_durations() -> Result<(), VnCoreError> {
        let mut panel = Timer::default();
        panel.press(Control::Play, 0)?;
        panel.press(Control::Edit, TICKS_PER_SECOND)?;
        assert_eq!(panel.input(), Some("24:59"));
        panel.character('x', 0);
        panel.character('\r', 0);
        assert!(panel.invalid);
        panel.character('\u{1b}', 0);
        assert_eq!(panel.state().remaining_ticks, 1499 * TICKS_PER_SECOND);
        panel.press(Control::Edit, 0)?;
        for ch in "15s\r".chars() {
            panel.character(ch, 0);
        }
        panel.press(Control::Play, 0)?;
        panel.press(Control::Step(1), TICKS_PER_SECOND)?;
        assert_eq!(panel.state().duration_ticks, 15 * TICKS_PER_SECOND);
        assert!(panel.update(16 * TICKS_PER_SECOND)?);
        assert!(!panel.update(17 * TICKS_PER_SECOND)?);
        panel.press(Control::Reset, 18 * TICKS_PER_SECOND)?;
        assert_eq!(panel.state().remaining_ticks, 15 * TICKS_PER_SECOND);
        Ok(())
    }

    #[test]
    fn duration_field_replaces_selections_and_retains_text_only_during_exit()
    -> Result<(), VnCoreError> {
        use crate::text_field::{Modifiers, TextMove};
        let mut panel = Timer::default();
        panel.press_at(Control::Edit, (100.0, 0), false)?;
        assert_eq!(panel.caret_deadline(120.0, false), None);
        panel.insert_input("12s", 150.0);
        assert_eq!(panel.caret_deadline(150.0, false), Some(670.0));
        assert_eq!(panel.caret_deadline(670.0, false), Some(1190.0));
        assert_eq!(panel.caret_deadline(670.0, true), None);
        panel.move_input(TextMove::Home, Modifiers::default(), 160.0);
        panel.move_input(
            TextMove::Right,
            Modifiers {
                shift: true,
                control: false,
            },
            165.0,
        );
        assert_eq!(panel.selected_text(), "1");
        assert_eq!(panel.caret_deadline(165.0, false), None);
        panel.insert_input("3", 170.0);
        assert_eq!(panel.input(), Some("32s"));
        panel.character_at('\r', (300.0, 0), false);
        assert_eq!(panel.state().duration_ticks, 32 * TICKS_PER_SECOND);
        assert_eq!(panel.input(), None);
        assert_eq!(panel.visible_input(350.0), Some("32s"));
        assert_eq!(panel.caret_deadline(350.0, false), None);
        assert_eq!(panel.visible_input(411.0), None);
        panel.press_at(Control::Edit, (500.0, 0), false)?;
        panel.insert_input("1234567890123456789", 600.0);
        assert_eq!(panel.input(), Some("1234567890123456"));
        panel.character_at('\u{1b}', (650.0, 0), false);
        assert_eq!(panel.state().duration_ticks, 32 * TICKS_PER_SECOND);
        assert_eq!(panel.visible_input(680.0), Some("1234567890123456"));
        Ok(())
    }

    #[test]
    fn delayed_timer_message_after_pause_does_not_consume_elapsed_time() -> Result<(), VnCoreError>
    {
        let mut panel = Timer::default();
        panel.press(Control::Edit, 0)?;
        for ch in "5s\r".chars() {
            panel.character(ch, 0);
        }
        panel.press(Control::Play, 0)?;
        let paused_at = 4 * TICKS_PER_SECOND / 10;
        assert!(!panel.update(paused_at)?);
        panel.press(Control::Play, paused_at)?;
        let remaining = 5 * TICKS_PER_SECOND - paused_at;
        assert_eq!(panel.state().remaining_ticks, remaining);
        assert!(!panel.update(8 * TICKS_PER_SECOND)?);
        assert_eq!(panel.state().remaining_ticks, remaining);
        panel.press(Control::Play, 9 * TICKS_PER_SECOND)?;
        assert!(!panel.update(9 * TICKS_PER_SECOND + remaining - 1)?);
        assert!(panel.update(9 * TICKS_PER_SECOND + remaining)?);
        assert!(!panel.update(14 * TICKS_PER_SECOND)?);
        Ok(())
    }

    #[test]
    fn plus_repeats_only_until_release() -> Result<(), VnCoreError> {
        let mut panel = Timer::default();
        panel.press(Control::at(550.0, 253.0), 0)?;
        let first = panel.state().duration_ticks;
        panel.update(3_900_000)?;
        assert_eq!(panel.state().duration_ticks, first);
        panel.update(4_000_000)?;
        let second = panel.state().duration_ticks;
        assert!(second > first);
        panel.release();
        panel.update(12_000_000)?;
        assert_eq!(panel.state().duration_ticks, second);
        Ok(())
    }

    #[test]
    fn mute_and_sync_do_not_require_audio_playback() -> Result<(), VnCoreError> {
        let mut panel = Timer::default();
        panel.press(Control::Mute, 0)?;
        panel.press(Control::Sync, 0)?;
        assert!(panel.noise.muted && panel.noise.sync_with_timer);
        panel.press(Control::at(256.75, 349.0), 0)?;
        assert!((panel.noise.volume - 0.5).abs() < 0.01);
        assert_eq!(panel.noise.playing_kind, -1);
        assert_eq!(Control::at(56.0, 349.0), Control::Volume(0.0));
        assert_eq!(Control::at(457.0, 349.0), Control::Volume(1.0));
        assert_eq!(Control::at(55.5, 349.0), Control::None);
        assert_eq!(Control::at(458.0, 349.0), Control::None);
        Ok(())
    }

    #[test]
    fn interactive_timer_animations_overscroll_and_shake_settle_to_idle() -> Result<(), VnCoreError>
    {
        let mut panel = Timer::default();
        assert!(panel.hover(Some((104.0, 265.0)), 0.0, false));
        panel.press_at(Control::Play, (100.0, 0), false)?;
        assert!(panel.animating(160.0));
        let mid = panel.pose(180.0);
        assert!(mid.play_scale < 0.95 && mid.play_morph > 0.1);
        panel.press_at(Control::Edit, (400.0, 0), false)?;
        panel.character_at('x', (420.0, 0), false);
        panel.character_at('\r', (440.0, 0), false);
        assert!(panel.pose(500.0).shake_x.abs() > 1.0);
        assert!(panel.pose(830.0).shake_x.abs() < 1e-9);
        panel.press_at(Control::Volume(1.0), (900.0, 0), false)?;
        panel.drag_at((520.0, 349.0), 910.0, false)?;
        assert!(panel.pose(910.0).vol_overscroll.0 > 1.0);
        panel.release_at(920.0);
        assert!(!panel.animating(1500.0));
        Ok(())
    }

    #[test]
    fn countdown_repeat_digit_flash_and_noise_morphs_settle() -> Result<(), VnCoreError> {
        let mut panel = Timer::default();
        panel.press_at(Control::Step(1), (100.0, 0), false)?;
        panel.update(4_000_000)?;
        panel.sync_at(500.0, false);
        assert!(panel.pose(560.0).step_flash[0] > 0.5 && panel.pose(560.0).border_flash > 0.5);
        panel.release_at(560.0);
        panel.press_at(Control::Edit, (600.0, 0), false)?;
        assert!(panel.pose(700.0).border_edit > 0.2 && panel.pose(700.0).track_alpha < 0.8);
        panel.character_at('z', (710.0, 0), false);
        panel.character_at('\r', (720.0, 0), false);
        assert!(panel.pose(810.0).border_error > 0.5 && panel.pose(1250.0).border_error < 0.01);
        for ch in "10s\r".chars() {
            panel.character_at(ch, (1300.0, 0), false);
        }
        assert!(panel.pose(1420.0).digit_flash > 0.5 && panel.pose(1620.0).digit_flash < 0.01);
        panel.press_at(Control::Mute, (1700.0, 0), false)?;
        assert!(panel.pose(1750.0).speaker_scale < 0.85);
        assert!(panel.pose(1840.0).speaker_scale > 1.0);
        let vol_mid = panel.pose(1780.0).vol_fill;
        assert!(vol_mid > 0.0 && vol_mid < f64::from(DEFAULT_NOISE_VOLUME));
        assert!(!panel.animating(2200.0));
        Ok(())
    }

    #[test]
    fn noise_stop_from_the_audio_engine_dismisses_the_active_pill() {
        let mut timer = Timer::default();
        timer.noise.playing_kind = 1;
        timer.sync_at(0.0, false);
        assert_eq!(timer.pose(10.0).chip_pill_alpha, 1.0);
        timer.noise.playing_kind = -1;
        timer.sync_at(100.0, false);
        assert!(timer.pose(180.0).chip_pill_alpha < 1.0);
        assert_eq!(timer.pose(300.0).chip_pill_x, None);
    }

    #[test]
    fn white_noise_pill_morphs_on_enter_and_switch() {
        let enter = pill_morph_scale(Some((100.0, 180.0, true)), 1.0, 100.0);
        assert!((enter.0 - 0.86).abs() < 1e-6 && (enter.1 - 0.86).abs() < 1e-6);
        let mid_glide = pill_morph_scale(Some((100.0, 280.0, false)), 1.0, 240.0);
        assert!(mid_glide.0 > 1.1 && mid_glide.1 < 0.92);
        let settled = pill_morph_scale(Some((100.0, 280.0, false)), 1.0, 380.0);
        assert!((settled.0 - 1.0).abs() < 1e-9 && (settled.1 - 1.0).abs() < 1e-9);
        let exit = pill_morph_scale(None, 0.5, 400.0);
        assert!((exit.0 - 0.94).abs() < 1e-6);
    }

    #[test]
    fn vertical_unfold_and_edit_carousel_animate_without_affecting_horizontal_nav() {
        let mut timer = Timer::default();
        assert_eq!(timer.unfold_pose(100.0).header, (1.0, 0.0));
        timer.set_unfold(Some(100.0));
        assert!(timer.animating(200.0));
        let u = timer.unfold_pose(160.0);
        assert!(u.header.0 > 0.0 && u.header.1 < 0.0);
        assert_eq!(u.noise.0, 0.0);
        assert!(timer.unfold_pose(300.0).clock_scale > 0.86);
        assert_eq!(timer.unfold_pose(900.0).noise, (1.0, 0.0));
        timer.press_at(Control::Edit, (1000.0, 0), false).unwrap();
        let enter_mid = timer.edit_carousel_pose(1045.0);
        assert!(enter_mid.digits_alpha < 1.0 && enter_mid.digits_y < 0.0);
        assert!(enter_mid.input_alpha == 0.0 && enter_mid.input_y > 11.0);
        let enter_late = timer.edit_carousel_pose(1150.0);
        assert!(enter_late.input_alpha > 0.4 && enter_late.input_y < 12.0);
        timer.character_at('\u{1b}', (1600.0, 0), false);
        assert_eq!(timer.edit_carousel_pose(1600.0).input_alpha, 1.0);
        assert_eq!(timer.edit_carousel_pose(2010.0).digits_alpha, 1.0);
    }

    #[test]
    fn white_noise_chip_holds_depressed_until_release_and_pulses_on_select() {
        let mut timer = Timer::default();
        timer
            .press_at(Control::Noise(1), (100.0, 0), false)
            .unwrap();
        let held = timer.pose(320.0);
        assert!((held.extra.chip_opacity[1] - 0.82).abs() < 1e-6);
        assert!((held.chip_scale[1] - 0.93).abs() < 1e-6);
        assert!(timer.chip_pulse_overlay(170.0) > 0.1);
        assert!(timer.chip_content_pop(215.0) > 1.0);
        timer.release_at(400.0);
        let released = timer.pose(420.0);
        assert!(released.extra.chip_opacity[1] > 0.82);
        assert!(timer.pose(600.0).extra.chip_opacity[1] > 0.99);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Control {
    #[default]
    None,
    Reset,
    Play,
    Edit,
    Step(i32),
    Noise(i32),
    Volume(f32),
    Mute,
    Sync,
}

impl Control {
    fn on_release(self) -> bool {
        matches!(
            self,
            Self::Reset | Self::Play | Self::Noise(_) | Self::Mute | Self::Sync
        )
    }

    pub fn at(x: f64, y: f64) -> Self {
        if (302.0..328.0).contains(&y) {
            for entry in NOISE_CATALOG {
                let left = 22.0 + f64::from(entry.kind) * 70.0;
                if (left..left + 66.0).contains(&x) {
                    return Self::Noise(entry.kind);
                }
            }
        }
        if (336.0..362.0).contains(&y) {
            return match x {
                22.0..54.0 => Self::Mute,
                56.0..457.5 => Self::volume(x),
                466.0..580.0 => Self::Sync,
                _ => Self::None,
            };
        }
        if !(242.0..288.0).contains(&y) {
            return Self::None;
        }
        match x {
            33.0..73.0 if (245.0..285.0).contains(&y) => Self::Reset,
            81.0..127.0 => Self::Play,
            139.0..523.0 => Self::Edit,
            533.0..567.0 => Self::Step(if y < 265.0 { 1 } else { -1 }),
            _ => Self::None,
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "Audio volume is a normalized f32 in the native engine"
    )]
    fn volume(x: f64) -> Self {
        Self::Volume(((x - 62.0) / 389.5).clamp(0.0, 1.0) as f32)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnfoldPose {
    pub header: (f64, f64),
    pub clock_scale: f64,
    pub controls: (f64, f64),
    pub noise: (f64, f64),
}

impl Default for UnfoldPose {
    fn default() -> Self {
        Self {
            header: (1.0, 0.0),
            clock_scale: 1.0,
            controls: (1.0, 0.0),
            noise: (1.0, 0.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditCarouselPose {
    pub digits_alpha: f64,
    pub digits_y: f64,
    pub digits_scale: f64,
    pub input_alpha: f64,
    pub input_y: f64,
    pub input_scale: f64,
}

impl Default for EditCarouselPose {
    fn default() -> Self {
        Self {
            digits_alpha: 1.0,
            digits_y: 0.0,
            digits_scale: 1.0,
            input_alpha: 0.0,
            input_y: 0.0,
            input_scale: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimerExtraPose {
    pub chip_opacity: [f64; NOISE_KIND_COUNT],
    pub chip_pulse: f64,
    pub unfold: UnfoldPose,
    pub carousel: EditCarouselPose,
    pub now: f64,
}

impl Default for TimerExtraPose {
    fn default() -> Self {
        Self {
            chip_opacity: [1.0; NOISE_KIND_COUNT],
            chip_pulse: 0.0,
            unfold: UnfoldPose::default(),
            carousel: EditCarouselPose::default(),
            now: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimerPose {
    pub reset_scale: f64,
    pub reset_offset: (f64, f64),
    pub play_offset: (f64, f64),
    pub step_buttons: [crate::motion::ButtonTransform; 2],
    pub sync_button: crate::motion::ButtonTransform,
    pub reset_hover: f64,
    pub play_scale: f64,
    pub play_hover: f64,
    pub play_morph: f64,
    pub step_alpha: f64,
    pub step_hover: [f64; 2],
    pub step_flash: [f64; 2],
    pub progress: f64,
    pub dot_alpha: f64,
    pub border_flash: f64,
    pub border_edit: f64,
    pub border_error: f64,
    pub digit_flash: f64,
    pub track_alpha: f64,
    pub shake_x: f64,
    pub chip_hover: [f64; NOISE_KIND_COUNT],
    pub chip_scale: [f64; NOISE_KIND_COUNT],
    pub chip_offset: [(f64, f64); NOISE_KIND_COUNT],
    pub chip_pill_x: Option<f64>,
    pub chip_pill_alpha: f64,
    pub chip_pill_scale: (f64, f64),
    pub speaker_hover: f64,
    pub speaker_scale: f64,
    pub speaker_offset: (f64, f64),
    pub mute_morph: f64,
    pub vol_fill: f64,
    pub vol_hover: f64,
    pub vol_overscroll: (f64, f64, f64),
    pub sync_pos: f64,
    pub sync_hover: f64,
    pub extra: TimerExtraPose,
}

impl Default for TimerPose {
    fn default() -> Self {
        Self {
            reset_scale: 1.0,
            reset_offset: (0.0, 0.0),
            play_offset: (0.0, 0.0),
            step_buttons: Default::default(),
            sync_button: Default::default(),
            reset_hover: 0.0,
            play_scale: 1.0,
            play_hover: 0.0,
            play_morph: 0.0,
            step_alpha: 1.0,
            step_hover: [0.0; 2],
            step_flash: [0.0; 2],
            progress: 0.0,
            dot_alpha: 0.0,
            border_flash: 0.0,
            border_edit: 0.0,
            border_error: 0.0,
            digit_flash: 0.0,
            track_alpha: 1.0,
            shake_x: 0.0,
            chip_hover: [0.0; NOISE_KIND_COUNT],
            chip_scale: [1.0; NOISE_KIND_COUNT],
            chip_offset: [(0.0, 0.0); NOISE_KIND_COUNT],
            chip_pill_x: None,
            chip_pill_alpha: 0.0,
            chip_pill_scale: (1.0, 1.0),
            speaker_hover: 0.0,
            speaker_scale: 1.0,
            speaker_offset: (0.0, 0.0),
            mute_morph: 0.0,
            vol_fill: f64::from(DEFAULT_NOISE_VOLUME),
            vol_hover: 0.0,
            vol_overscroll: (1.0, 1.0, 0.5),
            sync_pos: 0.0,
            sync_hover: 0.0,
            extra: TimerExtraPose::default(),
        }
    }
}

struct AmbientAnim {
    chip_hover: [HoverFade; NOISE_KIND_COUNT],
    chip_hold: [PressBounce; NOISE_KIND_COUNT],
    chip_pill_x: ValueTween,
    chip_pill_alpha: HoverFade,
    chip_pill_morph: Option<(f64, f64, bool)>,
    chip_pulse_start: Option<f64>,
    speaker_hover: HoverFade,
    speaker_hold: PressBounce,
    mute_morph: ValueTween,
    mute_pop: Option<f64>,
    vol_fill: ValueTween,
    vol_hover: HoverFade,
    vol_overscroll_px: f64,
    vol_overscroll_release: Option<(f64, f64)>,
    sync_pos: ValueTween,
    sync_hover: HoverFade,
}

impl Default for AmbientAnim {
    fn default() -> Self {
        Self {
            chip_hover: [HoverFade::default(); NOISE_KIND_COUNT],
            chip_hold: Default::default(),
            chip_pill_x: ValueTween::snap(22.0, Curve::ExpOut6),
            chip_pill_alpha: HoverFade::default(),
            chip_pill_morph: None,
            chip_pulse_start: None,
            speaker_hover: HoverFade::default(),
            speaker_hold: PressBounce::default(),
            mute_morph: ValueTween::snap(0.0, Curve::QuadInOut),
            mute_pop: None,
            vol_fill: ValueTween::snap(f64::from(DEFAULT_NOISE_VOLUME), Curve::CubicOut),
            vol_hover: HoverFade::default(),
            vol_overscroll_px: 0.0,
            vol_overscroll_release: None,
            sync_pos: ValueTween::snap(0.0, Curve::CubicOut),
            sync_hover: HoverFade::default(),
        }
    }
}

struct TimerAnim {
    synced: bool,
    reduced: bool,
    reset_hover: HoverFade,
    reset_press: PressBounce,
    play_hover: HoverFade,
    play_press: PressBounce,
    play_morph: ValueTween,
    step_alpha: ValueTween,
    step_hover: [HoverFade; 2],
    step_buttons: [crate::motion::ButtonSpring; 2],
    sync_button: crate::motion::ButtonSpring,
    step_flash: [Option<f64>; 2],
    progress: ValueTween,
    dot_alpha: ValueTween,
    border_flash: Option<f64>,
    border_edit: ValueTween,
    error_flash: Option<f64>,
    digit_flash: Option<f64>,
    track_alpha: ValueTween,
    shake_start: Option<f64>,
    unfold_start: Option<f64>,
    carousel: Option<(f64, bool)>,
    ambient: AmbientAnim,
}

impl Default for TimerAnim {
    fn default() -> Self {
        Self {
            synced: false,
            reduced: false,
            reset_hover: HoverFade::default(),
            reset_press: PressBounce::default(),
            play_hover: HoverFade::default(),
            play_press: PressBounce::default(),
            play_morph: ValueTween::snap(0.0, Curve::QuadInOut),
            step_alpha: ValueTween::snap(1.0, Curve::CubicOut),
            step_hover: [HoverFade::default(); 2],
            step_buttons: Default::default(),
            sync_button: Default::default(),
            step_flash: [None; 2],
            progress: ValueTween::snap(0.0, Curve::ExpOut6),
            dot_alpha: ValueTween::snap(0.0, Curve::CubicOut),
            border_flash: None,
            border_edit: ValueTween::snap(0.0, Curve::CubicOut),
            error_flash: None,
            digit_flash: None,
            track_alpha: ValueTween::snap(1.0, Curve::CubicOut),
            shake_start: None,
            unfold_start: None,
            carousel: None,
            ambient: AmbientAnim::default(),
        }
    }
}

fn back_ease_out(t: f64, amplitude: f64) -> f64 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - (inv.powi(3) - inv * amplitude * (std::f64::consts::PI * inv).sin())
}

fn mute_pop_scale(start: Option<f64>, now: f64) -> f64 {
    let Some(begin) = start else {
        return 1.0;
    };
    let elapsed = now - begin;
    if elapsed <= 0.0 || elapsed >= 210.0 {
        1.0
    } else if elapsed < 70.0 {
        let t = progress(elapsed, 70.0);
        mix(1.0, 0.6, 1.0 - (1.0 - t).powi(3))
    } else {
        0.6 + 0.4 * back_ease_out(progress(elapsed - 70.0, 140.0), 0.4)
    }
}

fn digit_flash_envelope(start: Option<f64>, now: f64) -> f64 {
    let Some(begin) = start else {
        return 0.0;
    };
    let elapsed = now - begin - 50.0;
    if elapsed <= 0.0 || elapsed >= 250.0 {
        0.0
    } else if elapsed < 70.0 {
        let t = progress(elapsed, 70.0);
        1.0 - (1.0 - t).powi(2)
    } else {
        (1.0 - progress(elapsed - 70.0, 180.0)).powi(2)
    }
}

fn pill_morph_scale(morph: Option<(f64, f64, bool)>, alpha: f64, now: f64) -> (f64, f64) {
    if let Some((start, dur, entering)) = morph
        && dur > 0.0
        && now >= start
        && now < start + dur
    {
        let t = progress(now - start, dur);
        if entering {
            let s = mix(0.86, 1.0, crate::motion::exponential(t, 6.0));
            return (s, s);
        }
        let hump = (std::f64::consts::PI * t).sin();
        return (1.0 + 0.14 * hump, 1.0 - 0.10 * hump);
    }
    if alpha < 0.999 {
        let s = mix(0.88, 1.0, alpha.clamp(0.0, 1.0));
        return (s, s);
    }
    (1.0, 1.0)
}

fn flash_envelope(start: Option<f64>, now: f64, (rise, fall): (f64, f64)) -> f64 {
    let Some(begin) = start else {
        return 0.0;
    };
    let elapsed = now - begin;
    if elapsed <= 0.0 || elapsed >= rise + fall {
        0.0
    } else if elapsed < rise {
        progress(elapsed, rise)
    } else {
        (1.0 - progress(elapsed - rise, fall)).powi(2)
    }
}

fn invalid_shake_x(start: Option<f64>, now: f64) -> f64 {
    let Some(begin) = start else {
        return 0.0;
    };
    let elapsed = now - begin;
    let keys = [
        (0.0, 0.0),
        (60.0, -8.0),
        (140.0, 7.0),
        (220.0, -4.0),
        (300.0, 2.0),
        (380.0, 0.0),
    ];
    for pair in keys.windows(2) {
        let ((t0, v0), (t1, v1)) = (pair[0], pair[1]);
        if elapsed >= t0 && elapsed < t1 {
            let t = progress(elapsed - t0, t1 - t0);
            return mix(v0, v1, 1.0 - (1.0 - t).powi(2));
        }
    }
    0.0
}

fn chip_x(kind: i32) -> f64 {
    22.0 + f64::from(kind) * 70.0
}

pub struct Timer {
    countdown: CountdownEngine,
    session: Option<i64>,
    prefs_dir: Option<PathBuf>,
    pub noise: NoiseSnapshot,
    pub held: Control,
    repeat_at: i64,
    repeats: u32,
    repeat_stepped: Option<i32>,
    input: Option<String>,
    pub field: TextField,
    exiting_input: Option<String>,
    pub invalid: bool,
    anim: TimerAnim,
}

impl Default for Timer {
    fn default() -> Self {
        Self {
            countdown: CountdownEngine::new(),
            session: None,
            prefs_dir: None,
            noise: NoiseSnapshot {
                playing_kind: -1,
                failed_kind: -1,
                volume: DEFAULT_NOISE_VOLUME,
                muted: false,
                sync_with_timer: false,
            },
            held: Control::None,
            repeat_at: 0,
            repeats: 0,
            repeat_stepped: None,
            input: None,
            field: TextField::default(),
            exiting_input: None,
            invalid: false,
            anim: TimerAnim::default(),
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        if let Some(handle) = self.session.take() {
            destroy_noise_session(handle);
        }
    }
}

impl Timer {
    pub(super) fn advance_countdown(
        &mut self,
        (now, ticks): (f64, i64),
        reduced: bool,
    ) -> Result<bool, VnCoreError> {
        let completed = self.update(ticks)?;
        self.sync_at(now, reduced);
        if completed {
            self.cancel();
        }
        Ok(completed)
    }

    pub(super) fn apply_completion(
        &mut self,
        restart: bool,
        (now, ticks, reduced): (f64, i64, bool),
    ) -> Result<(), VnCoreError> {
        self.press(Control::Reset, ticks)?;
        if restart {
            self.press(Control::Play, ticks)?;
        }
        self.release();
        self.sync_at(now, reduced);
        Ok(())
    }

    pub fn needs_high_fps(&self, clock_page_style: &str) -> bool {
        clock_page_style == "analog" || matches!(self.held, Control::Step(_))
    }

    pub fn load_preferences(&mut self) -> super::Result<()> {
        let Some(root) = std::env::var_os("LOCALAPPDATA") else {
            return Ok(());
        };
        self.load_preferences_from(PathBuf::from(root).join("V-Notch/WhiteNoise"))
    }

    fn load_preferences_from(&mut self, dir: PathBuf) -> super::Result<()> {
        let path = dir.join("preferences.txt");
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => Some(text),
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => {
                return Err(io::Error::other(format!("Reading noise preferences: {err}")).into());
            }
        };
        self.prefs_dir = Some(dir);
        if let Some(text) = text {
            let prefs = NoisePreferences::parse(&text);
            self.noise.volume = prefs.volume;
            self.noise.sync_with_timer = prefs.sync_with_timer;
        }
        Ok(())
    }

    pub fn state(&self) -> CountdownTickPod {
        self.countdown.tick_pod(false)
    }

    pub fn input(&self) -> Option<&str> {
        self.input.as_deref()
    }

    pub fn release(&mut self) {
        self.field.dragging = false;
        self.held = Control::None;
    }

    pub(super) fn begin_unfold(&mut self, from_compact: bool, animate_at: Option<f64>) {
        let delay = if from_compact { 35.0 } else { 40.0 };
        self.set_unfold(animate_at.map(|now| now + delay));
    }

    pub fn set_unfold(&mut self, start: Option<f64>) {
        self.anim.unfold_start = start;
    }

    pub fn set_reduced(&mut self, reduced: bool) {
        if reduced && !self.anim.reduced {
            self.anim = TimerAnim::default();
            self.exiting_input = None;
            self.ensure_synced(true);
        }
        self.anim.reduced = reduced;
    }

    pub fn unfold_pose(&self, now: f64) -> UnfoldPose {
        let Some(start) = self.anim.unfold_start else {
            return UnfoldPose::default();
        };
        if self.anim.reduced || now >= start + 625.0 {
            return UnfoldPose::default();
        }
        let layer = |delay, fade_ms, slide_ms, offset| {
            let dt = now - start - delay;
            let alpha = Curve::AppleOut.sample(progress(dt, fade_ms));
            let slide = offset * (1.0 - crate::motion::exponential(progress(dt, slide_ms), 6.0));
            (alpha, slide)
        };
        let clock_t = progress(now - start - 85.0, 540.0);
        let spring = crate::motion::spring_scale_ease(clock_t);
        UnfoldPose {
            header: layer(40.0, 340.0, 440.0, -14.0),
            clock_scale: mix(0.86, 1.0, spring),
            controls: layer(115.0, 320.0, 420.0, 16.0),
            noise: layer(150.0, 320.0, 440.0, 20.0),
        }
    }

    pub fn edit_carousel_pose(&self, now: f64) -> EditCarouselPose {
        let Some((start, entering)) = self.anim.carousel else {
            return if self.input.is_some() {
                EditCarouselPose {
                    digits_alpha: 0.0,
                    input_alpha: 1.0,
                    ..EditCarouselPose::default()
                }
            } else {
                EditCarouselPose::default()
            };
        };
        Self::carousel_pose_at((now - start).max(0.0), entering)
    }

    fn carousel_pose_at(dt: f64, entering: bool) -> EditCarouselPose {
        let out_t = progress(dt, 110.0).powi(2);
        let in_fade = 1.0 - (1.0 - progress(dt - 50.0, 200.0)).powi(2);
        let in_t = progress(dt - 50.0, 360.0);
        let in_slide = crate::motion::exponential(in_t, 6.0);
        let in_scale = crate::motion::spring_scale_ease(in_t);
        if entering {
            EditCarouselPose {
                digits_alpha: 1.0 - out_t,
                digits_y: -11.0 * out_t,
                digits_scale: mix(1.0, 0.94, out_t),
                input_alpha: in_fade,
                input_y: 12.0 * (1.0 - in_slide),
                input_scale: mix(0.97, 1.0, in_scale),
            }
        } else {
            EditCarouselPose {
                digits_alpha: in_fade,
                digits_y: -11.0 * (1.0 - in_slide),
                digits_scale: mix(0.94, 1.0, in_scale),
                input_alpha: 1.0 - out_t,
                input_y: 12.0 * out_t,
                input_scale: mix(1.0, 0.97, out_t),
            }
        }
    }

    pub fn chip_pulse_overlay(&self, now: f64) -> f64 {
        let Some(start) = self.anim.ambient.chip_pulse_start else {
            return 0.0;
        };
        let dt = now - start;
        if dt <= 0.0 || dt >= 245.0 {
            return 0.0;
        }
        if dt < 70.0 {
            progress(dt, 70.0) * 0.22
        } else {
            0.22 * (1.0 - progress(dt - 70.0, 175.0)).powi(2)
        }
    }

    pub fn chip_content_pop(&self, now: f64) -> f64 {
        let Some(start) = self.anim.ambient.chip_pulse_start else {
            return 1.0;
        };
        let dt = now - start;
        if dt <= 0.0 || dt >= 245.0 {
            return 1.0;
        }
        if dt < 115.0 {
            mix(0.92, 1.06, 1.0 - (1.0 - progress(dt, 115.0)).powi(2))
        } else {
            mix(1.06, 1.0, 1.0 - (1.0 - progress(dt - 115.0, 130.0)).powi(2))
        }
    }

    pub fn cancel(&mut self) {
        self.input = None;
        self.field.reset(0.0);
        self.exiting_input = None;
        self.invalid = false;
        self.anim.carousel = None;
        self.anim.reset_press = PressBounce::default();
        self.anim.play_press = PressBounce::default();
        self.anim.step_buttons = Default::default();
        self.anim.sync_button = Default::default();
        self.anim.ambient.chip_hold = Default::default();
        self.anim.ambient.speaker_hold = PressBounce::default();
        self.anim.shake_start = None;
        self.anim.error_flash = None;
        self.release();
    }

    fn commit(&mut self, now: i64, retry: bool) {
        let Some(text) = self.input() else { return };
        if let Some(duration) = parse_custom_duration_ticks(text) {
            self.countdown.set_custom_duration(duration, now);
        } else if retry && !text.trim().is_empty() {
            self.invalid = true;
            if let Some(text) = &self.input {
                self.field.select_all(text, self.field.blink_start);
            }
            return;
        }
        self.cancel();
    }

    pub fn visible_input(&self, now: f64) -> Option<&str> {
        self.input().or_else(|| {
            let (start, entering) = self.anim.carousel?;
            self.exiting_input
                .as_deref()
                .filter(|_| !entering && now - start < 110.0)
        })
    }

    pub fn caret_deadline(&self, now: f64, reduced: bool) -> Option<f64> {
        let text = self.input()?;
        if reduced || !self.field.selection(text).is_empty() {
            return None;
        }
        let elapsed = (now - self.field.blink_start).max(0.0);
        Some(now + 520.0 - elapsed.rem_euclid(520.0))
    }

    pub fn selected_text(&self) -> &str {
        self.field.selected_text(self.input().unwrap_or_default())
    }

    pub fn place_input(&mut self, pos: usize, now: f64, extend: bool) {
        if let Some(text) = &self.input {
            self.field.place(text, (pos, now), extend);
        }
    }

    pub fn select_input_word(&mut self, now: f64) {
        if let Some(text) = &self.input {
            self.field.select_word(text, now);
        }
    }

    pub fn move_input(&mut self, dir: TextMove, mods: Modifiers, now: f64) {
        if let Some(text) = &self.input {
            self.field.move_cursor(text, (dir, mods), now);
        }
    }

    pub fn insert_input(&mut self, value: &str, now: f64) {
        if let Some(text) = &mut self.input
            && value.chars().any(|ch| !ch.is_control())
            && self.field.insert(text, value, (16, now))
        {
            self.invalid = false;
            self.anim.error_flash = None;
        }
    }

    pub fn delete_input(&mut self, word: bool, now: f64) {
        if let Some(text) = &mut self.input
            && self.field.delete(text, word, now)
        {
            self.invalid = false;
            self.anim.error_flash = None;
        }
    }

    pub fn character(&mut self, ch: char, ticks: i64) {
        let Some(text) = self.input.as_mut() else {
            return;
        };
        let now = self.field.blink_start;
        match ch {
            '\r' => self.commit(ticks, true),
            '\u{1b}' => self.cancel(),
            '\u{1}' => self.field.select_all(text, now),
            '\u{8}' | '\u{7f}' => {
                if self.field.backspace(text, ch == '\u{7f}', now) {
                    self.invalid = false;
                }
            }
            _ if !ch.is_control() => self.insert_input(ch.encode_utf8(&mut [0; 4]), now),
            _ => {}
        }
    }

    pub fn blur(&mut self, (now, ticks): (f64, i64), reduced: bool) {
        if self.input.is_none() {
            return;
        }
        self.ensure_synced(reduced);
        let previous = self.input.clone();
        self.commit(ticks, false);
        self.animate_editor_change(previous, now, false);
        self.sync_at(now, reduced);
    }

    fn prepare(&mut self, control: Control, now: i64) {
        if control == Control::Reset {
            self.cancel();
        } else if control != Control::Edit {
            self.commit(now, false);
        }
    }

    pub fn press(&mut self, control: Control, now: i64) -> Result<(), VnCoreError> {
        self.prepare(control, now);
        if matches!(control, Control::Step(_)) && self.state().is_running {
            self.release();
            return Ok(());
        }
        self.held = control;
        match control {
            Control::Edit if self.input.is_none() => {
                let paused = self.countdown.pause(now);
                let text = format_remaining_ticks(paused.remaining_ticks);
                self.field.select_all(&text, 0.0);
                self.input = Some(text);
                self.exiting_input = None;
            }
            Control::Reset => {
                self.countdown.reset(now);
            }
            Control::Play if self.state().is_running => {
                self.countdown.pause(now);
            }
            Control::Play => {
                self.countdown.start(now);
            }
            Control::Step(direction) => {
                self.countdown.adjust_duration(direction, now);
                self.repeats = 0;
                self.repeat_at = now + 4_000_000;
            }
            Control::Noise(kind) => self.audio(1, kind, 0.0)?,
            Control::Volume(value) => self.audio(3, 0, value)?,
            Control::Mute => self.audio(4, 0, 0.0)?,
            Control::Sync => self.audio(5, 0, 0.0)?,
            _ => {}
        }
        Ok(())
    }

    pub fn drag(&mut self, x: f64, y: f64) -> Result<(), VnCoreError> {
        if matches!(self.held, Control::Volume(_))
            && let Control::Volume(value) = Control::volume(x)
        {
            self.audio(3, 0, value)?;
        }
        if matches!(self.held, Control::Step(_)) && self.held != Control::at(x, y) {
            self.release();
        }
        Ok(())
    }

    pub fn update(&mut self, now: i64) -> Result<bool, VnCoreError> {
        if let Control::Step(direction) = self.held
            && now >= self.repeat_at
        {
            let before = self.state().duration_ticks;
            self.countdown.adjust_duration(direction, now);
            if self.state().duration_ticks != before {
                self.repeat_stepped = Some(direction);
            }
            self.repeats += 1;
            self.repeat_at = now
                + if self.repeats >= 4 {
                    800_000
                } else {
                    4_000_000
                };
        }
        let completed = self.countdown.advance_pod(now).completed_edge;
        if self.session.is_some() && (completed || self.noise.playing_kind >= 0) {
            self.audio(if completed { 6 } else { 7 }, 0, 0.0)?;
        }
        Ok(completed)
    }

    pub fn hover(&mut self, point: Option<(f64, f64)>, now: f64, reduced: bool) -> bool {
        self.anim.reduced = reduced;
        let hit = point.map_or(Control::None, |(x, y)| Control::at(x, y));
        let hit = if matches!(hit, Control::Step(_)) && self.state().is_running {
            Control::None
        } else {
            hit
        };
        let mut changed = self.hover_timer_controls(hit, now, reduced);
        changed |= self.hover_ambient(hit, now, reduced);
        self.sync_buttons(hit, now, reduced);
        if let Some(point) = point {
            changed |= self.drag_button(point);
        }
        if self.held != hit {
            match self.held {
                Control::Noise(kind) => changed |= self.set_chip_hold(kind, false, now),
                Control::Mute => changed |= self.anim.ambient.speaker_hold.release(now),
                _ => {}
            }
        }
        changed
    }

    pub fn drag_button(&mut self, point: (f64, f64)) -> bool {
        match self.held {
            Control::Play => self.anim.play_press.drag(point),
            Control::Reset => self.anim.reset_press.drag(point),
            Control::Step(dir) => self.anim.step_buttons[usize::from(dir < 0)].drag(point),
            Control::Sync => self.anim.sync_button.drag(point),
            Control::Mute => self.anim.ambient.speaker_hold.drag(point),
            Control::Noise(kind) => usize::try_from(kind)
                .ok()
                .and_then(|index| self.anim.ambient.chip_hold.get_mut(index))
                .is_some_and(|button| button.drag(point)),
            _ => false,
        }
    }

    fn sync_buttons(&mut self, hit: Control, now: f64, reduced: bool) {
        let enabled = !self.state().is_running;
        for (slot, dir) in [1, -1].into_iter().enumerate() {
            let step = Control::Step(dir);
            self.anim.step_buttons[slot].set(
                enabled && hit == step,
                enabled && self.held == step,
                (now, reduced),
            );
        }
        self.anim.sync_button.set(
            hit == Control::Sync,
            self.held == Control::Sync,
            (now, reduced),
        );
    }

    fn hover_timer_controls(&mut self, hit: Control, now: f64, reduced: bool) -> bool {
        let mut changed = self
            .anim
            .reset_hover
            .set(hit == Control::Reset, (now, reduced));
        changed |= self
            .anim
            .play_hover
            .set(hit == Control::Play, (now, reduced));
        let step_ms = if reduced { 0.0 } else { 120.0 };
        changed |= self.anim.step_hover[0].set_timed(hit == Control::Step(1), now, step_ms);
        changed |= self.anim.step_hover[1].set_timed(hit == Control::Step(-1), now, step_ms);
        changed
    }

    fn hover_ambient(&mut self, hit: Control, now: f64, reduced: bool) -> bool {
        let mut changed = false;
        let amb = &mut self.anim.ambient;
        for (i, fade) in amb.chip_hover.iter_mut().enumerate() {
            let active = matches!(hit, Control::Noise(k) if usize::try_from(k).ok() == Some(i));
            changed |= fade.set_timed(active, now, if reduced { 0.0 } else { 180.0 });
        }
        let spk_ms = if reduced { 0.0 } else { 140.0 };
        changed |= amb
            .speaker_hover
            .set_timed(hit == Control::Mute, now, spk_ms);
        let vol_active =
            matches!(hit, Control::Volume(_)) || matches!(self.held, Control::Volume(_));
        let duration = if reduced {
            0.0
        } else if vol_active {
            200.0
        } else {
            160.0
        };
        changed |= amb.vol_hover.set_timed(vol_active, now, duration);
        changed |= amb.sync_hover.set(hit == Control::Sync, (now, reduced));
        changed
    }

    pub fn pointer_down(
        &mut self,
        control: Control,
        time: (f64, i64),
        reduced: bool,
    ) -> Result<(), VnCoreError> {
        if !control.on_release() {
            self.press_at(control, time, reduced)?;
            self.sync_buttons(control, time.0, reduced);
            return Ok(());
        }
        self.ensure_synced(reduced);
        self.held = control;
        self.sync_buttons(control, time.0, reduced);
        match control {
            Control::Play => self.anim.play_press.hold(time.0, 0.82, reduced),
            Control::Reset => self.anim.reset_press.hold(time.0, 0.84, reduced),
            Control::Noise(kind) => {
                self.set_chip_hold(kind, true, time.0);
            }
            Control::Mute => self.anim.ambient.speaker_hold.hold(time.0, 0.88, reduced),
            _ => {}
        }
        Ok(())
    }

    pub fn pointer_up(
        &mut self,
        hit: Option<Control>,
        time: (f64, i64),
        reduced: bool,
    ) -> Result<(), VnCoreError> {
        let held = self.held;
        let result = if held.on_release() && Some(held) == hit {
            self.press_at(held, time, reduced)
        } else {
            Ok(())
        };
        self.release_at(time.0);
        self.sync_buttons(hit.unwrap_or_default(), time.0, reduced);
        if matches!(held, Control::Volume(_)) && !matches!(hit, Some(Control::Volume(_))) {
            self.anim
                .ambient
                .vol_hover
                .set_timed(false, time.0, if reduced { 0.0 } else { 160.0 });
        }
        result
    }

    pub fn press_at(
        &mut self,
        control: Control,
        (now, ticks): (f64, i64),
        reduced: bool,
    ) -> Result<(), VnCoreError> {
        self.ensure_synced(reduced);
        let prev_noise = self.noise.playing_kind;
        let previous = self.input.clone();
        self.press(control, ticks)?;
        self.animate_editor_change(previous, now, control == Control::Reset);
        if self.held != Control::None {
            self.trigger_press_feedback(control, prev_noise, (now, reduced));
        }
        self.sync_at(now, reduced);
        Ok(())
    }

    fn trigger_press_feedback(
        &mut self,
        control: Control,
        prev_noise: i32,
        (now, reduced): (f64, bool),
    ) {
        match control {
            Control::Reset => {
                self.anim.reset_press.trigger(now, 0.84, reduced);
                self.anim.border_flash = (!reduced).then_some(now);
            }
            Control::Play => self.anim.play_press.trigger(now, 0.82, reduced),
            Control::Step(dir) => {
                let slot = usize::from(dir < 0);
                self.anim.step_flash[slot] = (!reduced).then_some(now);
                self.anim.border_flash = (!reduced).then_some(now);
            }
            Control::Noise(kind) => self.animate_chip_select((prev_noise, kind), now, reduced),
            Control::Mute => self.anim.ambient.mute_pop = (!reduced).then_some(now),
            Control::Volume(_) => {
                self.anim.ambient.vol_hover.set(true, (now, reduced));
                self.anim.ambient.vol_overscroll_release = None;
            }
            _ => {}
        }
    }

    fn set_chip_hold(&mut self, kind: i32, down: bool, now: f64) -> bool {
        if let Ok(index) = usize::try_from(kind)
            && let Some(hold) = self.anim.ambient.chip_hold.get_mut(index)
        {
            if !down {
                return hold.release(now);
            }
            if !hold.held() {
                hold.hold(now, 0.93, self.anim.reduced);
                return true;
            }
        }
        false
    }

    fn animate_chip_select(&mut self, (prev, kind): (i32, i32), now: f64, reduced: bool) {
        self.set_chip_hold(kind, true, now);
        let amb = &mut self.anim.ambient;
        amb.chip_pulse_start = (!reduced && self.noise.playing_kind == kind).then_some(now);
        let ms = if reduced { 0.0 } else { 280.0 };
        let playing = self.noise.playing_kind;
        if playing >= 0 {
            let target = chip_x(playing);
            if prev < 0 {
                amb.chip_pill_x = ValueTween::snap(target, Curve::ExpOut6);
                amb.chip_pill_morph = (!reduced).then_some((now, 180.0, true));
            } else {
                amb.chip_pill_x.set(target, now, ms);
                amb.chip_pill_morph = (!reduced).then_some((now, 280.0, false));
            }
            amb.chip_pill_alpha
                .set_timed(true, now, if reduced { 0.0 } else { 180.0 });
        } else {
            amb.chip_pill_morph = None;
            amb.chip_pill_alpha
                .set_timed(false, now, if reduced { 0.0 } else { 170.0 });
        }
    }

    pub fn drag_at(
        &mut self,
        (x, y): (f64, f64),
        now: f64,
        reduced: bool,
    ) -> Result<(), VnCoreError> {
        self.anim.reduced = reduced;
        if matches!(self.held, Control::Volume(_)) {
            self.anim.ambient.vol_overscroll_px = if x < 62.0 {
                x - 62.0
            } else if x > 451.5 {
                x - 451.5
            } else {
                0.0
            };
            self.anim.ambient.vol_overscroll_release = None;
        }
        let result = self.drag(x, y);
        self.sync_buttons(Control::at(x, y), now, reduced);
        self.sync_at(now, reduced);
        result
    }

    pub fn release_at(&mut self, now: f64) {
        self.anim.play_press.release(now);
        self.anim.reset_press.release(now);
        if let Control::Noise(kind) = self.held {
            self.set_chip_hold(kind, false, now);
        }
        let amb = &mut self.anim.ambient;
        if self.held == Control::Mute {
            amb.speaker_hold.release(now);
        }
        if !self.anim.reduced
            && matches!(self.held, Control::Volume(_))
            && amb.vol_overscroll_px.abs() > 0.5
        {
            amb.vol_overscroll_release = Some((amb.vol_overscroll_px, now));
        }
        amb.vol_overscroll_px = 0.0;
        self.release();
    }

    fn animate_editor_change(&mut self, previous: Option<String>, now: f64, cancelled: bool) {
        let reduced = self.anim.reduced;
        if previous.is_some() == self.input.is_some() {
            return;
        }
        if !reduced
            && !cancelled
            && previous
                .as_deref()
                .and_then(parse_custom_duration_ticks)
                .is_some()
        {
            self.anim.border_flash = Some(now);
            self.anim.digit_flash = Some(now);
        }
        self.exiting_input = if reduced { None } else { previous };
        self.anim.carousel = (!reduced).then_some((now, self.input.is_some()));
        self.field.blink_start = now;
    }

    pub fn character_at(&mut self, ch: char, (now, ticks): (f64, i64), reduced: bool) {
        self.ensure_synced(reduced);
        let was_invalid = self.invalid;
        let previous = if matches!(ch, '\r' | '\u{1b}') {
            self.input.clone()
        } else {
            None
        };
        self.field.blink_start = now;
        self.character(ch, ticks);
        if previous.is_some() {
            self.animate_editor_change(previous, now, ch == '\u{1b}');
        }
        if self.invalid && (!was_invalid || ch == '\r') {
            self.anim.shake_start = (!reduced).then_some(now);
            self.anim.error_flash = (!reduced).then_some(now);
        } else if !self.invalid {
            self.anim.error_flash = None;
        }
        self.sync_at(now, reduced);
    }

    fn effective_noise_volume(&self) -> f64 {
        if self.noise.muted {
            0.0
        } else {
            f64::from(self.noise.volume)
        }
    }

    fn ensure_synced(&mut self, reduced: bool) {
        self.anim.reduced = reduced;
        if self.anim.synced {
            return;
        }
        let state = self.state();
        let editing = self.input.is_some();
        self.anim.synced = true;
        self.anim.play_morph = ValueTween::snap(f64::from(state.is_running), Curve::QuadInOut);
        self.anim.step_alpha =
            ValueTween::snap(if state.is_running { 0.4 } else { 1.0 }, Curve::CubicOut);
        self.anim.progress = ValueTween::snap(state.progress, Curve::ExpOut6);
        self.anim.dot_alpha = ValueTween::snap(f64::from(state.progress > 0.02), Curve::CubicOut);
        self.anim.border_edit = ValueTween::snap(f64::from(editing), Curve::CubicOut);
        self.anim.track_alpha = ValueTween::snap(if editing { 0.3 } else { 1.0 }, Curve::CubicOut);
        let eff_vol = self.effective_noise_volume();
        let amb = &mut self.anim.ambient;
        amb.mute_morph = ValueTween::snap(f64::from(self.noise.muted), Curve::QuadInOut);
        amb.vol_fill = ValueTween::snap(eff_vol, Curve::CubicOut);
        amb.sync_pos = ValueTween::snap(f64::from(self.noise.sync_with_timer), Curve::CubicOut);
        if self.noise.playing_kind >= 0 {
            amb.chip_pill_x = ValueTween::snap(chip_x(self.noise.playing_kind), Curve::ExpOut6);
            amb.chip_pill_alpha.set_timed(true, 0.0, 0.0);
        }
    }

    pub fn sync_at(&mut self, now: f64, reduced: bool) {
        self.ensure_synced(reduced);
        if let Some(dir) = self.repeat_stepped.take()
            && !reduced
        {
            self.anim.step_flash[usize::from(dir < 0)] = Some(now);
            self.anim.border_flash = Some(now);
        }
        let state = self.state();
        let ms = |d: f64| if reduced { 0.0 } else { d };
        self.anim
            .play_morph
            .set(f64::from(state.is_running), now, ms(200.0));
        self.anim
            .step_alpha
            .set(if state.is_running { 0.4 } else { 1.0 }, now, ms(200.0));
        self.anim.progress.set(
            state.progress,
            now,
            if state.is_running { 0.0 } else { ms(340.0) },
        );
        self.anim
            .dot_alpha
            .set(f64::from(state.progress > 0.02), now, ms(200.0));
        self.sync_editor_at(now, reduced);
        self.sync_ambient_at(now, reduced);
    }

    fn sync_editor_at(&mut self, now: f64, reduced: bool) {
        let editing = self.input.is_some();
        let ms = |d: f64| if reduced { 0.0 } else { d };
        if reduced
            || self
                .anim
                .carousel
                .is_some_and(|(start, _)| now >= start + 410.0)
        {
            self.anim.carousel = None;
            self.exiting_input = None;
        }
        self.anim.border_edit.set(
            f64::from(editing),
            now,
            ms(if editing { 240.0 } else { 260.0 }),
        );
        self.anim
            .track_alpha
            .set(if editing { 0.3 } else { 1.0 }, now, ms(200.0));
    }

    fn sync_ambient_at(&mut self, now: f64, reduced: bool) {
        let ms = |d: f64| if reduced { 0.0 } else { d };
        let eff_vol = self.effective_noise_volume();
        let vol_ms = if matches!(self.held, Control::Volume(_)) {
            0.0
        } else {
            ms(160.0)
        };
        let amb = &mut self.anim.ambient;
        if self.noise.playing_kind < 0 && amb.chip_pill_alpha.set_timed(false, now, ms(170.0)) {
            amb.chip_pill_morph = None;
            amb.chip_pulse_start = None;
        }
        amb.mute_morph
            .set(f64::from(self.noise.muted), now, ms(180.0));
        amb.vol_fill.set(eff_vol, now, vol_ms);
        amb.sync_pos
            .set(f64::from(self.noise.sync_with_timer), now, ms(180.0));
    }

    pub fn animating(&self, now: f64) -> bool {
        let a = &self.anim;
        a.reset_hover.animating(now)
            || a.reset_press.animating(now)
            || a.play_hover.animating(now)
            || a.play_press.animating(now)
            || a.play_morph.animating(now)
            || a.step_alpha.animating(now)
            || a.step_hover.iter().any(|h| h.animating(now))
            || a.step_buttons.iter().any(|button| button.animating(now))
            || a.sync_button.animating(now)
            || a.step_flash.iter().flatten().any(|s| now < s + 340.0)
            || a.progress.animating(now)
            || a.dot_alpha.animating(now)
            || a.border_flash.is_some_and(|s| now < s + 270.0)
            || a.border_edit.animating(now)
            || a.error_flash.is_some_and(|s| now < s + 510.0)
            || a.digit_flash.is_some_and(|s| now < s + 300.0)
            || a.track_alpha.animating(now)
            || a.shake_start.is_some_and(|s| now < s + 380.0)
            || a.unfold_start.is_some_and(|s| now < s + 625.0)
            || a.carousel.is_some_and(|(s, _)| now < s + 410.0)
            || self.ambient_animating(now)
    }

    fn ambient_animating(&self, now: f64) -> bool {
        let a = &self.anim.ambient;
        a.chip_hover.iter().any(|h| h.animating(now))
            || a.chip_hold.iter().any(|t| t.animating(now))
            || a.chip_pill_x.animating(now)
            || a.chip_pill_alpha.animating(now)
            || a.chip_pill_morph
                .is_some_and(|(s, d, _)| d > 0.0 && now < s + d)
            || a.chip_pulse_start.is_some_and(|s| now < s + 245.0)
            || a.speaker_hover.animating(now)
            || a.speaker_hold.animating(now)
            || a.mute_morph.animating(now)
            || a.mute_pop.is_some_and(|s| now < s + 210.0)
            || a.vol_fill.animating(now)
            || a.vol_hover.animating(now)
            || a.vol_overscroll_release
                .is_some_and(|(_, start)| now < start + 260.0)
            || a.sync_pos.animating(now)
            || a.sync_hover.animating(now)
    }

    fn vol_overscroll(&self, now: f64) -> (f64, f64, f64) {
        let amb = &self.anim.ambient;
        let overflow = if matches!(self.held, Control::Volume(_)) {
            amb.vol_overscroll_px
        } else if let Some((from_px, start)) = amb.vol_overscroll_release
            && now < start + 260.0
        {
            from_px * (1.0 - haptic_bounce(progress(now - start, 260.0)))
        } else {
            return (1.0, 1.0, 0.5);
        };
        let mode = if self.anim.reduced {
            MotionMode::Reduced
        } else {
            MotionMode::Normal
        };
        let (sx, sy) = elastic_slider_overscroll(overflow, 389.5, mode);
        (sx, sy, if overflow > 0.0 { 0.0 } else { 1.0 })
    }

    pub fn pose(&self, now: f64) -> TimerPose {
        let a = &self.anim;
        let state = self.state();
        let (play_morph, step_alpha, progress_v, dot_alpha, mute_morph, sync_pos) = if a.synced {
            (
                a.play_morph.value(now),
                a.step_alpha.value(now),
                a.progress.value(now),
                a.dot_alpha.value(now),
                a.ambient.mute_morph.value(now),
                a.ambient.sync_pos.value(now),
            )
        } else {
            (
                f64::from(state.is_running),
                if state.is_running { 0.4 } else { 1.0 },
                state.progress,
                f64::from(state.progress > 0.02),
                f64::from(self.noise.muted),
                f64::from(self.noise.sync_with_timer),
            )
        };
        self.build_pose(
            now,
            (play_morph, step_alpha, progress_v, dot_alpha),
            (mute_morph, sync_pos),
        )
    }

    fn pill_pose(&self, now: f64) -> (Option<f64>, f64) {
        if self.anim.synced {
            let alpha = self.anim.ambient.chip_pill_alpha.value(now);
            (
                (alpha > 0.001).then(|| self.anim.ambient.chip_pill_x.value(now)),
                alpha,
            )
        } else {
            let active = self.noise.playing_kind >= 0;
            (
                active.then(|| chip_x(self.noise.playing_kind)),
                f64::from(active),
            )
        }
    }

    fn border_pose(&self, now: f64) -> (f64, f64, f64) {
        let a = &self.anim;
        let edit = if a.synced {
            a.border_edit.value(now)
        } else {
            f64::from(self.input.is_some())
        };
        let error = if a.error_flash.is_some() {
            flash_envelope(a.error_flash, now, (90.0, 420.0))
        } else {
            f64::from(self.invalid)
        };
        let track = if a.synced {
            a.track_alpha.value(now)
        } else if self.input.is_some() {
            0.3
        } else {
            1.0
        };
        (edit, error, track)
    }

    fn build_pose(
        &self,
        now: f64,
        (play_morph, step_alpha, progress_v, dot_alpha): (f64, f64, f64, f64),
        (mute_morph, sync_pos): (f64, f64),
    ) -> TimerPose {
        let a = &self.anim;
        let reset_hover = a.reset_hover.value(now);
        let play_hover = a.play_hover.value(now);
        let play_scale = a
            .play_press
            .scale(now, 1.0 + 0.045 * a.play_hover.spring(now));
        let (border_edit, border_error, track_alpha) = self.border_pose(now);
        let mut pose = TimerPose {
            reset_scale: a
                .reset_press
                .scale(now, 1.0 + 0.045 * a.reset_hover.spring(now)),
            reset_offset: a.reset_press.offset(now),
            play_offset: a.play_press.offset(now),
            step_buttons: a.step_buttons.map(|button| button.transform(now, 0.88)),
            sync_button: a.sync_button.transform(now, 0.92),
            reset_hover,
            play_scale,
            play_hover,
            play_morph,
            step_alpha,
            step_hover: std::array::from_fn(|i| a.step_hover[i].value(now)),
            step_flash: std::array::from_fn(|i| {
                flash_envelope(a.step_flash[i], now, (80.0, 260.0))
            }),
            progress: progress_v,
            dot_alpha,
            border_flash: flash_envelope(a.border_flash, now, (70.0, 200.0)),
            border_edit,
            border_error,
            digit_flash: digit_flash_envelope(a.digit_flash, now),
            track_alpha,
            shake_x: invalid_shake_x(a.shake_start, now),
            mute_morph,
            sync_pos,
            ..TimerPose::default()
        };
        self.fill_ambient_pose(&mut pose, now);
        pose
    }

    fn extra_pose(&self, now: f64) -> TimerExtraPose {
        let a = &self.anim.ambient;
        let chip_opacity =
            std::array::from_fn(|i| mix(1.0, 0.82, a.chip_hold[i].weight(now).clamp(0.0, 1.0)));
        TimerExtraPose {
            chip_opacity,
            chip_pulse: self.chip_pulse_overlay(now),
            unfold: self.unfold_pose(now),
            carousel: self.edit_carousel_pose(now),
            now,
        }
    }

    fn fill_ambient_pose(&self, pose: &mut TimerPose, now: f64) {
        let a = &self.anim.ambient;
        (pose.chip_pill_x, pose.chip_pill_alpha) = self.pill_pose(now);
        pose.chip_pill_scale = if self.anim.synced {
            pill_morph_scale(a.chip_pill_morph, pose.chip_pill_alpha, now)
        } else {
            (1.0, 1.0)
        };
        pose.chip_hover = std::array::from_fn(|i| a.chip_hover[i].value(now));
        let pop = self.chip_content_pop(now);
        pose.chip_offset = a.chip_hold.map(|button| button.offset(now));
        pose.chip_scale = std::array::from_fn(|i| {
            let sel = if self.noise.playing_kind == i32::try_from(i).unwrap_or(-1) {
                pop
            } else {
                1.0
            };
            a.chip_hold[i].scale(now, (1.0 + 0.03 * a.chip_hover[i].spring(now)) * sel)
        });
        pose.speaker_hover = a.speaker_hover.value(now);
        pose.speaker_offset = a.speaker_hold.offset(now);
        pose.speaker_scale = a
            .speaker_hold
            .scale(now, 1.0 + 0.12 * a.speaker_hover.spring(now))
            * mute_pop_scale(a.mute_pop, now);
        pose.vol_fill = if self.anim.synced {
            a.vol_fill.value(now)
        } else {
            self.effective_noise_volume()
        };
        pose.vol_hover = a.vol_hover.value(now);
        pose.vol_overscroll = self.vol_overscroll(now);
        pose.sync_hover = a.sync_hover.value(now);
        pose.extra = self.extra_pose(now);
    }

    fn audio(&mut self, op: u32, kind: i32, value_f32: f32) -> Result<(), VnCoreError> {
        let handle = if let Some(handle) = self.session {
            handle
        } else {
            let handle = create_noise_session(self.prefs_dir.clone(), None)?;
            self.session = Some(handle);
            handle
        };
        let flag = match op {
            4 => !self.noise.muted,
            5 => !self.noise.sync_with_timer,
            _ => false,
        };
        self.noise = handle_noise_command(
            handle,
            NoiseCommand {
                op,
                kind,
                value_f32,
                flag,
            },
        )?;
        Ok(())
    }
}
