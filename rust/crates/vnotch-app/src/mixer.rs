//! `AudioMixerView` layout, gesture handling and presentation clocks in DIPs.
use image::RgbaImage;
use std::collections::HashMap;
use std::sync::Arc;
use vnotch_core::audio::mixer::{AudioDeviceInfo, AudioMixerSnapshot, AudioSessionInfo};
use vnotch_core::foundation::math::{MotionMode, elastic_slider_overscroll};

use super::motion::{
    ButtonSprings, ButtonTransform, Curve, HoverFade, ValueTween, exponential, haptic_bounce, mix,
    progress,
};

pub const ROW_HEIGHT: f64 = 42.0;
pub const SYSTEM_TOP: f64 = 40.0;
pub const HEADER: f64 = 23.9;
pub const SLIDER_LEFT: f64 = 239.0;
pub const SLIDER_WIDTH: f64 = 199.0;
pub const THUMB: f64 = 15.0;
pub const MENU_ITEM: f64 = 30.32;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compare::sample_mixer;

    fn loaded() -> Mixer {
        let mut mixer = Mixer::default();
        mixer.update(sample_mixer(), -1000.0);
        mixer
    }

    #[test]
    fn row_reveal_includes_headers_and_only_replays_for_a_compact_entrance() {
        let mut mixer = Mixer::default();
        mixer.update(sample_mixer(), 1000.0);
        assert_eq!(mixer.reveal(0, 1055.0), 0.0);
        assert!(mixer.reveal(0, 1070.0) > 0.0);
        assert_eq!(mixer.reveal(1, 1070.0), 0.0);
        assert_eq!(mixer.reveal(3, 1115.0), 0.0);
        assert!(mixer.reveal(3, 1120.0) > 0.0);
        mixer.enter(true, 2000.0);
        assert_eq!(mixer.reveal(0, 2045.0), 0.0);
        assert!(mixer.reveal(1, 2080.0) > 0.0);
        assert_eq!(mixer.reveal(8, 2160.0), mixer.reveal(20, 2160.0));
        mixer.enter(false, 2250.0);
        assert_eq!(mixer.reveal(20, 2250.0), 1.0);
    }

    #[test]
    fn reduced_mixer_accepts_input_as_soon_as_the_loaded_rows_are_visible() {
        let mut mixer = Mixer::default();
        mixer.set_reduced(true);
        mixer.update(sample_mixer(), 500.0);
        assert_eq!(mixer.reveal(2, 500.0), 1.0);
        assert!(!mixer.animating(500.0));
        assert!(mixer.interactive((300.0, 85.0), 500.0));
        mixer.press((522.0, 85.0), 500.0);
        assert_eq!(mixer.menu.unwrap().fade(500.0), 1.0);
        assert!(mixer.interactive((525.0, 116.0), 500.0));
        mixer.press((489.0, 115.0), 500.0);
        assert!(mixer.menu.is_some());
        mixer.press((50.0, 90.0), 500.0);
        assert!(mixer.menu.is_none());
        mixer.press((55.0, 49.0), 500.0);
        assert_eq!(mixer.system.amount(500.0), 0.0);
        assert!(!mixer.animating(500.0));
    }

    #[test]
    fn rows_filter_system_sounds_and_follow_the_wpf_layout() {
        let mixer = loaded();
        assert_eq!(mixer.snapshot.sessions.len(), 2);
        assert!((mixer.height(0.0) - 295.8).abs() < 0.001);
        assert!((mixer.apps_top(0.0) - 161.9).abs() < 0.001);
        assert_eq!(mixer.level(Row::App(2)), 0.0);
    }

    #[test]
    fn slider_targets_by_pid_and_protects_local_changes_from_stale_polls() {
        let mut mixer = loaded();
        assert_eq!(
            mixer.press((338.5, 206.8), 0.0),
            Some(Write::Volume(Row::App(1), 0.5))
        );
        assert_eq!(mixer.drag(500.0), Some(Write::Volume(Row::App(1), 1.0)));
        mixer.release(100.0);
        mixer.update(sample_mixer(), 699.0);
        assert_eq!(mixer.level(Row::App(1)), 1.0);
        mixer.update(sample_mixer(), 701.0);
        assert_eq!(mixer.level(Row::App(1)), 0.3);
        assert_eq!(mixer.drag(0.0), None);
    }

    #[test]
    fn retargeting_does_not_jump_or_activate_a_hidden_row() {
        let mut mixer = loaded();
        mixer.press((55.0, 49.0), 0.0);
        let half = mixer.apps_top(130.0);
        mixer.press((55.0, 49.0), 130.0);
        assert_eq!(half, mixer.apps_top(130.0));
        assert_eq!(mixer.apps_top(390.0), mixer.apps_top(400.0));
        mixer.press((55.0, 49.0), 500.0);
        assert!(mixer.press((300.0, 85.0), 800.0).is_none());
    }

    #[test]
    fn polling_keeps_rows_stable_and_cancels_a_vanished_target() {
        let mut mixer = loaded();
        mixer.press((338.5, 206.8), 0.0);
        let mut next = sample_mixer();
        next.sessions.reverse();
        mixer.update(next.clone(), 10.0);
        assert_eq!(
            mixer.row_at(206.8, 10.0).map(|pair| pair.0),
            Some(Row::App(1))
        );
        assert_eq!(mixer.drag(246.5), Some(Write::Volume(Row::App(1), 0.0)));
        next.sessions.retain(|s| s.process_id != 1);
        mixer.update(next, 20.0);
        assert_eq!(mixer.drag(400.0), None);
        assert!((mixer.height(20.0) - 295.8).abs() < 0.001);
        assert!((mixer.height(320.0) - 253.8).abs() < 0.001);
    }

    #[test]
    fn changing_endpoints_invalidates_the_menu_and_cancels_volume_writes() {
        let mut mixer = loaded();
        mixer.press((522.0, 85.0), 0.0);
        let mut next = sample_mixer();
        next.output[0].id.push('2');
        mixer.update(next, 20.0);
        assert!(mixer.menu.is_none());
        assert_eq!(mixer.device_feedback(Row::Output, 230.0).2, 0.0);
        mixer.press((338.5, 85.0), 30.0);
        mixer.update(sample_mixer(), 40.0);
        assert_eq!(mixer.drag(300.0), None);
        assert_eq!(mixer.level(Row::Output), 0.6);
    }

    #[test]
    fn scroll_clamps_at_both_ends_as_sessions_disappear() {
        let mut mixer = loaded();
        let mut next = sample_mixer();
        for pid in 3..=20 {
            let mut app = next.sessions[0].clone();
            app.process_id = pid;
            next.sessions.push(app);
        }
        mixer.update(next, 0.0);
        assert!(mixer.scroll_by(5000.0, 500.0));
        mixer.advance(1500.0);
        assert_eq!(mixer.height(1500.0), 378.0);
        let last = mixer.rows(1500.0).last().unwrap();
        assert_eq!(last.0, Row::App(20));
        assert!((last.1 - 331.0).abs() < 0.001);
        mixer.update(sample_mixer(), 1600.0);
        mixer.advance(1900.0);
        assert_eq!(mixer.scroll, 0.0);
    }

    #[test]
    fn liquid_device_menu_reverses_at_its_current_size_and_releases_hits() {
        let mut mixer = loaded();
        mixer.configure(&vnotch_core::settings::NotchSettings {
            notch_style: "LiquidGlass".into(),
            ..Default::default()
        });
        mixer.press((522., 85.), 0.);
        let menu = mixer.menu.unwrap();
        let mid = menu.visible_height(50.);
        assert!(mid > 28. && mid < menu.height);
        mixer.press((262., 85.), 50.);
        assert!(mixer.menu.is_none());
        let closing = mixer.closing_menu.unwrap();
        assert_eq!(closing.visible_height(50.), mid);
        assert!(closing.visible_height(100.) < mid);
        mixer.set_reduced(true);
        assert!(mixer.closing_menu.is_none());
    }

    #[test]
    fn device_menus_require_an_explicit_choice() {
        let mut mixer = loaded();
        assert!(mixer.press((522.0, 85.0), 0.0).is_none());
        assert!(mixer.press((262.0, 85.0), 200.0).is_none());
        assert!(!mixer.dragging());
        mixer.press((522.0, 127.0), 300.0);
        assert_eq!(
            mixer.press((525.0, 165.0), 500.0),
            Some(Write::Device(Row::Input, "input".into()))
        );
        assert!(mixer.menu.is_none());
    }

    #[test]
    fn slider_overscroll_mute_morph_and_chevron_settle_to_idle() {
        let mut mixer = loaded();
        assert!(mixer.press((338.5, 85.0), 0.0).is_some());
        assert_eq!(mixer.drag(520.0), Some(Write::Volume(Row::Output, 1.0)));
        let (sx, sy, anchor) = mixer.overscroll(Row::Output, 10.0);
        assert!(sx > 1.0 && sy < 1.0 && anchor.abs() < 1e-9);
        mixer.release(20.0);
        assert!(mixer.animating(120.0));
        let (rx, ry, ra) = mixer.overscroll(Row::Output, 300.0);
        assert!((rx - 1.0).abs() < 1e-9 && (ry - 1.0).abs() < 1e-9 && (ra - 0.5).abs() < 1e-9);
        assert_eq!(
            mixer.press((222.0, 85.0), 400.0),
            Some(Write::Volume(Row::Output, 0.0))
        );
        assert!(mixer.mute_feedback(Row::Output, 490.0).2 > 0.1);
        mixer.point(Some((252.0, 85.0)), 490.0);
        let button = mixer.mute_feedback(Row::Output, 490.0).1;
        assert!(button.scale < 1.0 && button.offset.0 > 0.0);
        mixer.release(490.0);
        assert_eq!(
            mixer.mute_feedback(Row::Output, 720.0).1,
            ButtonTransform::default()
        );
        assert_eq!(
            mixer.press((222.0, 85.0), 700.0),
            Some(Write::Volume(Row::Output, 1.0))
        );
        assert!(mixer.press((522.0, 85.0), 1000.0).is_none());
        assert!(mixer.device_feedback(Row::Output, 1090.0).2 > 0.5);
        mixer.press((262.0, 85.0), 1300.0);
        assert!(!mixer.animating(2000.0));
    }

    #[test]
    fn scroll_fade_masks_follow_overflow_and_scroll_position() {
        let mut mixer = loaded();
        let (top0, bot0) = mixer.scroll_fades(0.0);
        assert!(top0.abs() < 1e-9 && bot0.abs() < 1e-9);
        let mut many = sample_mixer();
        for pid in 3..=15 {
            let mut app = many.sessions[0].clone();
            app.process_id = pid;
            many.sessions.push(app);
        }
        mixer.update(many, 0.0);
        assert!(mixer.scroll_fades(90.0).1 > 0.2);
        assert!((mixer.scroll_fades(200.0).1 - 1.0).abs() < 1e-9);
        assert!(mixer.scroll_fades(200.0).0.abs() < 1e-9);
        assert!(mixer.scroll_by(80.0, 300.0));
        mixer.advance(320.0);
        assert!(mixer.scroll_fades(410.0).0 > 0.2);
        mixer.advance(700.0);
        assert!((mixer.scroll_fades(700.0).0 - 1.0).abs() < 1e-9);
        assert!((mixer.scroll_fades(700.0).1 - 1.0).abs() < 1e-9);
        assert!(mixer.scroll_by(5000.0, 700.0));
        mixer.advance(1400.0);
        assert!((mixer.scroll_fades(1600.0).0 - 1.0).abs() < 1e-9);
        assert!(mixer.scroll_fades(1600.0).1.abs() < 1e-9);
        assert!(!mixer.animating(1600.0));
    }

    #[test]
    fn dynamic_collapse_contracts_for_two_and_four_apps_down_to_min_floor() {
        let mut two = loaded();
        assert!((two.height(0.0) - 295.8).abs() < 0.001);
        two.press((55.0, 49.0), 100.0);
        let mid_two = two.height(230.0);
        assert!(mid_two > 211.8 && mid_two < 295.8);
        assert!((two.height(400.0) - 211.8).abs() < 0.001);
        let apps_y = two.apps_top(400.0) + 9.0;
        two.press((55.0, apps_y), 400.0);
        assert!((two.height(700.0) - 150.0).abs() < 0.001);
        let mut four = Mixer::default();
        let mut snap = sample_mixer();
        for pid in 3..=4 {
            let mut app = snap.sessions[0].clone();
            app.process_id = pid;
            snap.sessions.push(app);
        }
        four.update(snap, -1000.0);
        assert!((four.height(0.0) - 378.0).abs() < 0.001);
        four.press((55.0, 49.0), 100.0);
        let mid = four.height(230.0);
        assert!(mid > 295.8 && mid < 378.0);
        assert!((four.height(400.0) - 295.8).abs() < 0.001);
    }

    #[test]
    fn loading_animates_until_loaded_and_configure_sets_accent_and_glass() {
        let mut mixer = Mixer::default();
        assert!(mixer.animating(0.0));
        mixer.reduced = true;
        assert!(!mixer.animating(0.0));
        assert_eq!(mixer.accent_color(), [215, 217, 222]);
        assert!(!mixer.is_liquid_glass());
        let mut data = vnotch_core::settings::NotchSettings::default();
        data.accent_color = "blue".into();
        data.notch_style = "LiquidGlass".into();
        mixer.configure(&data);
        assert_eq!(mixer.accent_color(), [139, 168, 200]);
        assert!(mixer.is_liquid_glass());
        data.accent_color = "slate".into();
        mixer.configure(&data);
        assert_eq!(mixer.accent_color(), [215, 217, 222]);
    }

    #[test]
    fn smooth_wheel_scroll_advances_on_bursts_and_clamps_under_open_menu() {
        let mut mixer = loaded();
        let mut many = sample_mixer();
        for pid in 3..=15 {
            let mut app = many.sessions[0].clone();
            app.process_id = pid;
            many.sessions.push(app);
        }
        mixer.update(many, -500.0);
        assert!(mixer.scroll_by(48.0, 100.0));
        assert_eq!(mixer.scroll, 0.0);
        assert!(mixer.animating(100.0));
        assert!(mixer.scroll_by(48.0, 116.0));
        let mid = mixer.scroll;
        assert!(mid > 5.0 && mid < 48.0);
        assert!(mixer.scroll_by(48.0, 132.0));
        assert!(mixer.scroll > mid + 5.0);
        mixer.advance(1000.0);
        assert!((mixer.scroll - 144.0).abs() < 1e-6);
        assert!(!mixer.animating(1200.0));
        mixer.scroll_by(-144.0, 1200.0);
        mixer.advance(2000.0);
        mixer.press((522.0, 85.0), 2000.0);
        assert!(mixer.menu.is_some());
        mixer.scroll = 100.0;
        mixer.scroll_target = 100.0;
        mixer.update(sample_mixer(), 2100.0);
        mixer.advance(2500.0);
        assert!(mixer.menu.is_some());
        assert_eq!(mixer.scroll, 0.0);
    }

    #[test]
    fn external_mute_syncs_morph_and_unmute_preserves_session_volume() {
        let mut snap = sample_mixer();
        snap.sessions[1].is_muted = true;
        snap.sessions[1].volume = 0.72;
        let mut mixer = Mixer::default();
        mixer.update(snap.clone(), -1000.0);
        assert!((mixer.mute_feedback(Row::App(2), 0.0).2 - 1.0).abs() < 1e-9);
        assert!((mixer.mute_feedback(Row::App(1), 0.0).2).abs() < 1e-9);
        assert_eq!(
            mixer.press((222.0, 248.8), 100.0),
            Some(Write::Volume(Row::App(2), 0.72))
        );
        assert!((mixer.level(Row::App(2)) - 0.72).abs() < 1e-6);
        snap.sessions[0].is_muted = true;
        snap.sessions[0].volume = 0.64;
        mixer.update(snap, 800.0);
        assert!(mixer.mute_feedback(Row::App(1), 890.0).2 > 0.1);
        assert!((mixer.mute_feedback(Row::App(1), 1000.0).2 - 1.0).abs() < 1e-9);
        assert_eq!(
            mixer.press((222.0, 206.8), 1000.0),
            Some(Write::Volume(Row::App(1), 0.64))
        );
    }

    #[test]
    fn dragging_slider_to_and_from_zero_updates_mute_morph() {
        let mut mixer = loaded();
        // Start dragging Master slider (center y = 85.0) at 50%, then drag down to 0%.
        assert!(mixer.press((360.0, 85.0), 100.0).is_some());
        assert!((mixer.mute_feedback(Row::Output, 300.0).2).abs() < 1e-9);
        mixer.point(Some((240.0, 85.0)), 200.0);
        assert_eq!(mixer.drag(240.0), Some(Write::Volume(Row::Output, 0.0)));
        assert!(mixer.mute_feedback(Row::Output, 290.0).2 > 0.1);
        assert!((mixer.mute_feedback(Row::Output, 400.0).2 - 1.0).abs() < 1e-9);
        // Dragging back up from 0% clears the muted morph even before an external snapshot differs.
        mixer.point(Some((400.0, 85.0)), 450.0);
        assert!(matches!(
            mixer.drag(400.0),
            Some(Write::Volume(Row::Output, v)) if v > 0.5
        ));
        assert!(mixer.mute_feedback(Row::Output, 540.0).2 < 0.9);
        assert!((mixer.mute_feedback(Row::Output, 700.0).2).abs() < 1e-9);
        mixer.release(700.0);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Row {
    Output,
    Input,
    App(u32),
}

#[derive(Debug, PartialEq)]
pub enum Write {
    Volume(Row, f32),
    Device(Row, String),
}

pub struct MixerUpdate {
    pub snapshot: AudioMixerSnapshot,
    pub icons: HashMap<String, Arc<RgbaImage>>,
}

impl From<AudioMixerSnapshot> for MixerUpdate {
    fn from(snapshot: AudioMixerSnapshot) -> Self {
        Self {
            snapshot,
            icons: HashMap::new(),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Section {
    pub expanded: bool,
    from: f64,
    start: f64,
}

impl Default for Section {
    fn default() -> Self {
        Self {
            expanded: true,
            from: 1.0,
            start: -260.0,
        }
    }
}

impl Section {
    pub fn amount(self, now: f64) -> f64 {
        let t = progress(now - self.start, 260.0);
        let eased = if t < 0.5 {
            4.0 * t.powi(3)
        } else {
            1.0 - 4.0 * (1.0 - t).powi(3)
        };
        mix(self.from, f64::from(self.expanded), eased)
    }

    fn toggle(&mut self, now: f64) {
        self.from = self.amount(now);
        self.start = now;
        self.expanded = !self.expanded;
    }
}

#[derive(Clone, Copy)]
pub struct Menu {
    pub row: Row,
    pub y: f64,
    pub height: f64,
    pub offset: f64,
    offset_target: f64,
    pub slide: f64,
    pub start: f64,
    liquid: bool,
    exit: Option<(f64, f64)>,
}

impl Menu {
    fn new(row: Row, center: f64, size: (f64, f64), now: f64) -> Self {
        let (host, desired) = size;
        let below = host - 14.0 - 6.0 - center - 18.0;
        let above = center - 18.0 - SYSTEM_TOP - 6.0;
        let upward = desired > below && above > below;
        let space = if upward { above } else { below };
        let height = desired.min(space.max(44.0));
        let y = if upward {
            center - 18.0 - height
        } else {
            center + 18.0
        };
        Self {
            row,
            height,
            y,
            offset: 0.0,
            offset_target: 0.0,
            slide: if upward { 8.0 } else { -8.0 },
            start: now,
            liquid: false,
            exit: None,
        }
    }

    pub fn fade(self, now: f64) -> f64 {
        if self.liquid {
            if let Some((start, from)) = self.exit {
                return from * crate::menu_motion::menu_progress((now - start) / 1000., true);
            }
            return crate::menu_motion::menu_progress((now - self.start) / 1000., false);
        }
        1.0 - (1.0 - progress(now - self.start, 160.0)).powi(3)
    }

    pub fn visible_height(self, now: f64) -> f64 {
        if self.liquid {
            crate::motion::mix(28., self.height, self.fade(now))
        } else {
            self.height
        }
    }

    pub fn top(self, now: f64) -> f64 {
        if self.liquid {
            let source = if self.slide > 0. {
                self.y + self.height + 4.
            } else {
                self.y - 32.
            };
            return crate::motion::mix(source, self.y, self.fade(now));
        }
        self.y + self.slide * (1.0 - self.fade(now))
    }

    pub fn contains(self, point: (f64, f64), now: f64) -> bool {
        (493.0..683.0).contains(&point.0)
            && (5.0..self.visible_height(now) - 5.0).contains(&(point.1 - self.top(now)))
    }
}

#[derive(Clone, Copy, Default)]
struct RowFade {
    active: Option<Row>,
    start: f64,
    leaving: Option<(Row, f64, f64)>,
}

impl RowFade {
    fn set(&mut self, target: Option<Row>, now: f64, reduced: bool) -> bool {
        if self.active == target {
            return false;
        }
        self.leaving = if reduced {
            None
        } else {
            self.active.map(|row| (row, now, self.value(row, now)))
        };
        self.active = target;
        self.start = if reduced { now - 250.0 } else { now };
        true
    }

    fn value(self, row: Row, now: f64) -> f64 {
        if Some(row) == self.active {
            let t = progress(now - self.start, 150.0);
            1.0 - (1.0 - t).powi(2)
        } else if let Some((last, start, amount)) = self.leaving
            && last == row
        {
            amount * (1.0 - progress(now - start, 200.0)).powi(2)
        } else {
            0.0
        }
    }

    fn animating(self, now: f64) -> bool {
        (self.active.is_some() && now < self.start + 150.0)
            || self
                .leaving
                .is_some_and(|(_, start, _)| now < start + 200.0)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Button {
    Mute(Row),
    Device(Row),
    Header(bool),
}

#[derive(Default)]
pub struct Mixer {
    pub snapshot: AudioMixerSnapshot,
    pub system: Section,
    pub apps: Section,
    pub menu: Option<Menu>,
    pub(crate) closing_menu: Option<Menu>,
    pub scroll: f64,
    scroll_target: f64,
    last_scroll_ms: Option<f64>,
    last_now: f64,
    pub pointer: Option<(f64, f64)>,
    pub loaded: Option<f64>,
    reveal_start: Option<f64>,
    pub reduced: bool,
    liquid_glass: bool,
    accent: Option<[u8; 3]>,
    held: Option<Row>,
    recent: Vec<(Row, f64)>,
    hover: Option<Row>,
    hover_start: f64,
    leaving: Option<(Row, f64, f64)>,
    fit: Option<(f64, f64)>,
    overscroll_row: Option<Row>,
    overscroll_px: f64,
    overscroll_release: Option<(Row, f64, f64)>,
    mute_hover: RowFade,
    device_hover: RowFade,
    header_hover: [HoverFade; 2],
    pressed: Option<Button>,
    buttons: ButtonSprings<Button>,
    saved_levels: Vec<(Row, f32)>,
    mute_morph: Vec<(Row, ValueTween)>,
    chevron: Option<(Row, ValueTween)>,
    menu_highlight: Option<ValueTween>,
    top_fade: HoverFade,
    bottom_fade: HoverFade,
    app_icons: HashMap<String, (Arc<RgbaImage>, f64)>,
}

fn count(items: usize) -> f64 {
    f64::from(u32::try_from(items).unwrap_or(u32::MAX))
}

impl Mixer {
    pub fn set_reduced(&mut self, reduced: bool) {
        if reduced && !self.reduced {
            self.buttons = ButtonSprings::default();
            self.reveal_start = None;
            self.loaded = self.loaded.map(|_| -500.0);
            self.fit = self.fit.map(|(_, from)| (-300.0, from));
            self.system.start = -260.0;
            self.apps.start = -260.0;
            self.scroll = self.scroll_target;
            if let Some(menu) = &mut self.menu {
                menu.start = if menu.liquid { -2000. } else { -160. };
                menu.offset = menu.offset_target;
            }
            self.closing_menu = None;
            self.last_scroll_ms = None;
            self.hover_start = -350.0;
            self.leaving = None;
            self.overscroll_release = None;
        }
        self.reduced = reduced;
    }

    pub fn enter(&mut self, from_compact: bool, now: f64) {
        self.last_now = now;
        self.reveal_start =
            (from_compact && self.loaded.is_some() && !self.reduced).then_some(now + 45.0);
    }

    pub fn reveal(&self, index: usize, now: f64) -> f64 {
        let Some(start) = self.reveal_start else {
            return 1.0;
        };
        let delay = count(index.min(8)) * 20.0;
        exponential(progress(now - start - delay, 280.0), 5.0)
    }

    pub fn apps_header_index(&self) -> usize {
        if self.system.expanded { 3 } else { 1 }
    }

    pub fn configure(&mut self, data: &vnotch_core::settings::NotchSettings) {
        self.accent = Some(crate::settings_view::dialog_palette(&data.accent_color)[0]);
        self.liquid_glass = data.notch_style.eq_ignore_ascii_case("liquidglass");
        if let Some(menu) = &mut self.menu {
            menu.liquid = self.liquid_glass;
        }
        if !self.liquid_glass {
            self.closing_menu = None;
        }
    }

    pub fn accent_color(&self) -> [u8; 3] {
        self.accent.unwrap_or([215, 217, 222])
    }

    pub fn is_liquid_glass(&self) -> bool {
        self.liquid_glass
    }

    pub fn apps_top(&self, now: f64) -> f64 {
        SYSTEM_TOP + HEADER + ROW_HEIGHT * 2.0 * self.system.amount(now) + 14.0
    }

    pub fn rows(&self, now: f64) -> impl Iterator<Item = (Row, f64)> + '_ {
        let first = SYSTEM_TOP + HEADER + ROW_HEIGHT / 2.0 - self.scroll;
        let apps = self.apps_top(now) + HEADER + ROW_HEIGHT / 2.0 - self.scroll;
        [(Row::Output, first), (Row::Input, first + ROW_HEIGHT)]
            .into_iter()
            .chain(
                self.snapshot
                    .sessions
                    .iter()
                    .enumerate()
                    .map(move |(index, app)| {
                        (Row::App(app.process_id), apps + count(index) * ROW_HEIGHT)
                    }),
            )
    }

    pub fn height(&self, now: f64) -> f64 {
        let Some((start, from)) = self.fit else {
            return 378.0;
        };
        let sessions = count(self.snapshot.sessions.len());
        let weighted_rows = 2.0 * self.system.amount(now) + sessions * self.apps.amount(now);
        let desired = (66.0 + 2.0 * HEADER + 14.0 + ROW_HEIGHT * weighted_rows).clamp(150.0, 378.0);
        mix(
            from,
            desired,
            exponential(progress(now - start, 300.0), 6.0),
        )
    }

    fn overflow(&self, now: f64) -> f64 {
        let apps = count(self.snapshot.sessions.len()) * ROW_HEIGHT * self.apps.amount(now);
        (self.apps_top(now) + HEADER + apps - SYSTEM_TOP + 66.0 - self.height(now)).max(0.0)
    }

    fn reconcile(&mut self, next: &mut AudioMixerSnapshot, now: f64) {
        // CoreAudio enumeration order is not stable. Keep surviving PIDs in
        // their displayed order and append new sessions below them.
        next.sessions.retain(|a| !a.is_system_sounds);
        next.sessions.sort_by_cached_key(|app| {
            self.snapshot
                .sessions
                .iter()
                .position(|a| a.process_id == app.process_id)
                .unwrap_or(usize::MAX)
        });
        let output_changed = next.output != self.snapshot.output;
        let input_changed = next.input != self.snapshot.input;
        let valid = |row: Row| match row {
            Row::Output => !output_changed,
            Row::Input => !input_changed,
            Row::App(pid) => next.sessions.iter().any(|app| app.process_id == pid),
        };
        if self.held.is_some_and(|row| !valid(row)) {
            self.held = None;
            self.overscroll_row = None;
            self.overscroll_px = 0.0;
            self.point(None, now);
        }
        if let Some(menu) = self.menu
            && !valid(menu.row)
        {
            self.menu = None;
            self.menu_highlight = None;
            self.set_chevron(menu.row, 0.0, now);
        }
        if self.closing_menu.is_some_and(|menu| !valid(menu.row)) {
            self.closing_menu = None;
        }
        self.saved_levels.retain(|&(row, _)| valid(row));
        self.mute_morph.retain(|&(row, _)| valid(row));
        self.recent
            .retain(|&(row, expiry)| expiry > now && valid(row));
    }

    pub fn update(&mut self, incoming: impl Into<MixerUpdate>, now: f64) -> bool {
        self.last_now = now;
        let MixerUpdate {
            mut snapshot,
            icons,
        } = incoming.into();
        self.reconcile(&mut snapshot, now);
        for row in self
            .held
            .into_iter()
            .chain(self.recent.iter().map(|item| item.0))
        {
            set_level(&mut snapshot, row, self.level(row));
        }
        let icons_changed = self.merge_icons(icons, now);
        let was_loaded = self.loaded.is_some();
        if was_loaded && snapshot == self.snapshot {
            return icons_changed;
        }
        if !was_loaded || snapshot.sessions.len() != self.snapshot.sessions.len() {
            let start = if self.reduced { now - 300.0 } else { now };
            self.fit = Some((start, self.height(now)));
        }
        if !was_loaded {
            self.loaded = Some(if self.reduced { now - 500.0 } else { now });
            self.reveal_start = (!self.reduced).then_some(now + 55.0);
        }
        self.snapshot = snapshot;
        self.sync_mute_morphs(now, !was_loaded);
        self.prune_app_icons();
        self.advance(now);
        true
    }

    fn sync_mute_morphs(&mut self, now: f64, initial_load: bool) {
        let duration = if self.reduced || initial_load {
            0.0
        } else {
            180.0
        };
        let mut sync_one = |row: Row, muted: bool| {
            let target = f64::from(muted);
            if let Some((_, tween)) = self.mute_morph.iter_mut().find(|(r, _)| *r == row) {
                tween.set(target, now, duration);
            } else {
                self.mute_morph
                    .push((row, ValueTween::snap(target, Curve::QuadInOut)));
            }
        };
        sync_one(Row::Output, self.snapshot.master <= 0.001);
        sync_one(Row::Input, self.snapshot.capture <= 0.001);
        for app in &self.snapshot.sessions {
            sync_one(
                Row::App(app.process_id),
                app.is_muted || app.volume <= 0.001,
            );
        }
    }

    fn merge_icons(&mut self, icons: HashMap<String, Arc<RgbaImage>>, now: f64) -> bool {
        let mut changed = false;
        let start = if self.reduced { now - 160.0 } else { now };
        for (key, image) in icons {
            let normalized = key.trim().to_ascii_lowercase();
            if !normalized.is_empty() && !self.app_icons.contains_key(&normalized) {
                self.app_icons.insert(normalized, (image, start));
                changed = true;
            }
        }
        changed
    }

    fn prune_app_icons(&mut self) {
        if self.app_icons.len() <= 64 {
            return;
        }
        self.app_icons.retain(|key, _| {
            self.snapshot.sessions.iter().any(|s| {
                s.exe_path
                    .as_deref()
                    .is_some_and(|p| p.trim().eq_ignore_ascii_case(key))
                    || s.raw_identifier.trim().eq_ignore_ascii_case(key)
            })
        });
    }

    #[cfg(test)]
    pub fn set_app_icon(&mut self, key: &str, icon: Arc<RgbaImage>, now: f64) {
        let normalized = key.trim().to_ascii_lowercase();
        if !normalized.is_empty() {
            let start = if self.reduced { now - 160.0 } else { now };
            self.app_icons.insert(normalized, (icon, start));
        }
    }

    pub fn app_icon(&self, session: &AudioSessionInfo, now: f64) -> Option<(&RgbaImage, f64)> {
        let (image, start) = lookup_app_icon(&self.app_icons, session)?;
        let alpha = if self.reduced {
            1.0
        } else {
            1.0 - (1.0 - progress(now - *start, 160.0)).powi(3)
        };
        Some((image.as_ref(), alpha))
    }

    pub fn level(&self, row: Row) -> f32 {
        match row {
            Row::Output => self.snapshot.master,
            Row::Input => self.snapshot.capture,
            Row::App(pid) => self
                .snapshot
                .sessions
                .iter()
                .find(|a| a.process_id == pid && !a.is_muted)
                .map_or(0.0, |a| a.volume),
        }
        .clamp(0.0, 1.0)
    }

    pub fn devices(&self, row: Row) -> &[AudioDeviceInfo] {
        match row {
            Row::Output => &self.snapshot.output,
            Row::Input => &self.snapshot.input,
            Row::App(_) => &[],
        }
    }

    fn sync_scroll_fades(&mut self, now: f64) {
        let ov = self.overflow(now);
        let ms = if self.reduced { 0.0 } else { 180.0 };
        self.top_fade.set_timed(self.scroll > 1.0, now, ms);
        self.bottom_fade
            .set_timed(ov > 1.0 && self.scroll < ov - 1.0, now, ms);
    }

    pub fn scroll_fades(&self, now: f64) -> (f64, f64) {
        (self.top_fade.value(now), self.bottom_fade.value(now))
    }

    fn scroll_animating(&self) -> bool {
        (self.scroll_target - self.scroll).abs() > 0.25
            || self
                .menu
                .is_some_and(|m| (m.offset_target - m.offset).abs() > 0.25)
    }

    fn advance_list_scroll(&mut self, now: f64, dt: f64) -> bool {
        let ov = self.overflow(now);
        self.scroll_target = self.scroll_target.clamp(0.0, ov);
        let prev = self.scroll;
        self.scroll = self.scroll.clamp(0.0, ov);
        let (next, done) = crate::menu_motion::smooth_wheel_step(
            self.scroll,
            self.scroll_target,
            dt,
            self.reduced,
        );
        self.scroll = next.clamp(0.0, ov);
        if done {
            self.scroll_target = self.scroll;
        }
        self.sync_scroll_fades(now);
        let changed = (prev - self.scroll).abs() > f64::EPSILON;
        if changed {
            self.point(self.pointer, now);
        }
        changed
    }

    fn advance_menu_scroll(&mut self, now: f64, dt: f64) -> bool {
        let Some(mut menu) = self.menu else {
            return false;
        };
        let max = (MENU_ITEM * count(self.devices(menu.row).len()) + 10.0 - menu.height).max(0.0);
        menu.offset_target = menu.offset_target.clamp(0.0, max);
        let prev = menu.offset;
        menu.offset = menu.offset.clamp(0.0, max);
        let (next, done) = crate::menu_motion::smooth_wheel_step(
            menu.offset,
            menu.offset_target,
            dt,
            self.reduced,
        );
        menu.offset = next.clamp(0.0, max);
        if done {
            menu.offset_target = menu.offset;
        }
        self.menu = Some(menu);
        let changed = (prev - menu.offset).abs() > f64::EPSILON;
        if changed {
            self.update_menu_hover(self.pointer, now);
        }
        changed
    }

    pub fn advance(&mut self, now: f64) -> bool {
        self.last_now = now;
        let dt = self
            .last_scroll_ms
            .map_or(0.0, |last| ((now - last) * 0.001).max(0.0));
        if self.closing_menu.is_some_and(|m| m.fade(now) <= 0.) {
            self.closing_menu = None;
        }
        let list_changed = self.advance_list_scroll(now, dt);
        let menu_changed = self.advance_menu_scroll(now, dt);
        self.last_scroll_ms = self.scroll_animating().then_some(now);
        list_changed || menu_changed
    }

    fn scroll_menu_target(&mut self, delta: f64, now: f64) -> bool {
        let Some(mut menu) = self.menu else {
            return false;
        };
        let max = (MENU_ITEM * count(self.devices(menu.row).len()) + 10.0 - menu.height).max(0.0);
        let next = (menu.offset_target + delta).clamp(0.0, max);
        let changed = (next - menu.offset_target).abs() > f64::EPSILON;
        menu.offset_target = next;
        let snap = self.reduced || (menu.offset_target - menu.offset).abs() <= 0.25;
        if snap {
            menu.offset = menu.offset_target;
        }
        self.menu = Some(menu);
        if snap && changed {
            self.update_menu_hover(self.pointer, now);
        }
        changed
    }

    fn scroll_list_target(&mut self, delta: f64, now: f64) -> bool {
        let next = (self.scroll_target + delta).clamp(0.0, self.overflow(now));
        let changed = (next - self.scroll_target).abs() > f64::EPSILON;
        self.scroll_target = next;
        if self.reduced || (self.scroll_target - self.scroll).abs() <= 0.25 {
            self.scroll = self.scroll_target;
            self.sync_scroll_fades(now);
            if changed {
                self.point(self.pointer, now);
            }
        }
        changed
    }

    pub fn can_scroll_list(&self, wheel: i16, now: f64) -> bool {
        self.scroll_animating()
            || (wheel > 0 && self.scroll > 0.25)
            || (wheel < 0 && self.overflow(now) - self.scroll > 0.25)
    }

    pub fn scroll_by(&mut self, delta: f64, now: f64) -> bool {
        if self.dragging() {
            return false;
        }
        let advanced = self.advance(now);
        if delta.abs() <= f64::EPSILON {
            return advanced;
        }
        let targeted = if self.menu.is_some() {
            self.scroll_menu_target(delta, now)
        } else {
            self.scroll_list_target(delta, now)
        };
        self.last_scroll_ms = self.scroll_animating().then_some(now);
        advanced || targeted
    }

    pub fn interactive(&self, point: (f64, f64), now: f64) -> bool {
        if let Some(menu) = self.menu {
            return menu.contains(point, now);
        }
        if self.held.is_some() {
            return true;
        }
        if self.loaded.is_none_or(|start| now < start + 415.0) || point.1 < SYSTEM_TOP {
            return false;
        }
        let (mute, device, system, apps) = self.hovered_targets(Some(point), now);
        mute.is_some()
            || device.is_some()
            || system
            || apps
            || ((SLIDER_LEFT..SLIDER_LEFT + SLIDER_WIDTH).contains(&point.0)
                && self.row_at(point.1, now).is_some())
    }

    pub fn holding_button(&self) -> bool {
        self.pressed.is_some()
    }

    fn press_button(&mut self, button: Button, point: (f64, f64), now: f64) {
        self.pressed = Some(button);
        self.buttons.step(now, self.reduced);
        self.buttons
            .sync(Some(&button), Some(&button), self.reduced);
        self.buttons.drag(point);
    }

    pub fn press(&mut self, point: (f64, f64), now: f64) -> Option<Write> {
        if self.holding_button() {
            self.release(now);
        }
        self.last_now = now;
        let (x, y) = point;
        if let Some(menu) = self.menu.take() {
            if (488.0..688.0).contains(&x)
                && (0.0..menu.visible_height(now)).contains(&(y - menu.top(now)))
                && !menu.contains(point, now)
            {
                self.menu = Some(menu);
                return None;
            }
            self.set_chevron(menu.row, 0.0, now);
            self.menu_highlight = None;
            if menu.liquid && !self.reduced {
                self.closing_menu = Some(Menu {
                    exit: Some((now, menu.fade(now))),
                    ..menu
                });
            }
            return self.choose(menu, point, now);
        }
        if y < SYSTEM_TOP || self.loaded.is_none_or(|start| now < start + 415.0) {
            return None;
        }
        if (19.0..215.0).contains(&x) && self.press_header(y, now) {
            let system = (0.0..17.9).contains(&(y + self.scroll - SYSTEM_TOP));
            self.press_button(Button::Header(system), point, now);
            return None;
        }
        let (row, center) = self.row_at(y, now)?;
        self.press_row((row, center), point, now)
    }

    fn press_header(&mut self, y: f64, now: f64) -> bool {
        let local = y + self.scroll;
        if (0.0..17.9).contains(&(local - SYSTEM_TOP)) {
            self.system
                .toggle(if self.reduced { now - 260.0 } else { now });
            self.sync_scroll_fades(now);
            true
        } else if (0.0..17.9).contains(&(local - self.apps_top(now))) {
            self.apps
                .toggle(if self.reduced { now - 260.0 } else { now });
            self.sync_scroll_fades(now);
            true
        } else {
            false
        }
    }

    fn press_row(
        &mut self,
        (row, center): (Row, f64),
        point: (f64, f64),
        now: f64,
    ) -> Option<Write> {
        let (x, y) = point;
        let devices = self.devices(row);
        if (488.0..688.0).contains(&x) && (center - y).abs() <= 14.0 && !devices.is_empty() {
            let size = (self.height(now), 10.0 + MENU_ITEM * count(devices.len()));
            let start = if self.reduced { now - 2000. } else { now };
            self.closing_menu = None;
            self.menu = Some(Menu {
                liquid: self.liquid_glass,
                ..Menu::new(row, center, size, start)
            });
            self.press_button(Button::Device(row), point, now);
            self.set_chevron(row, 1.0, now);
            return None;
        }
        if (210.0..234.0).contains(&x) && (center - y).abs() <= 14.0 {
            self.press_button(Button::Mute(row), point, now);
            return Some(self.toggle_mute(row, now));
        }
        if (SLIDER_LEFT..SLIDER_LEFT + SLIDER_WIDTH).contains(&x) {
            self.held = Some(row);
            self.point(Some(point), now);
            return self.drag(x);
        }
        None
    }

    fn external_muted_volume(&self, row: Row) -> Option<f32> {
        let Row::App(pid) = row else {
            return None;
        };
        self.snapshot
            .sessions
            .iter()
            .find(|a| a.process_id == pid && a.is_muted && a.volume > 0.001)
            .map(|a| a.volume)
    }

    fn toggle_mute(&mut self, row: Row, now: f64) -> Write {
        let current = self.level(row);
        let next = if current > 0.001 {
            self.saved_levels.retain(|item| item.0 != row);
            self.saved_levels.push((row, current));
            self.set_mute_morph(row, 1.0, now);
            0.0
        } else {
            let restored = self
                .external_muted_volume(row)
                .or_else(|| {
                    self.saved_levels
                        .iter()
                        .find(|item| item.0 == row)
                        .map(|item| item.1)
                })
                .unwrap_or(0.5)
                .clamp(0.05, 1.0);
            self.set_mute_morph(row, 0.0, now);
            restored
        };
        set_level(&mut self.snapshot, row, next);
        self.recent.retain(|item| item.0 != row);
        self.recent.push((row, now + 600.0));
        Write::Volume(row, next)
    }

    fn set_chevron(&mut self, row: Row, target: f64, now: f64) {
        let duration = if self.reduced { 0.0 } else { 180.0 };
        let mut tween = match self.chevron {
            Some((r, existing)) if r == row => existing,
            _ => ValueTween::snap(1.0 - target, Curve::CubicOut),
        };
        tween.set(target, now, duration);
        self.chevron = Some((row, tween));
    }

    fn set_mute_morph(&mut self, row: Row, target: f64, now: f64) {
        let duration = if self.reduced { 0.0 } else { 180.0 };
        if let Some((_, tween)) = self.mute_morph.iter_mut().find(|(r, _)| *r == row) {
            tween.set(target, now, duration);
        } else {
            let mut tween = ValueTween::snap(1.0 - target, Curve::QuadInOut);
            tween.set(target, now, duration);
            self.mute_morph.push((row, tween));
        }
    }

    fn choose(&self, menu: Menu, point: (f64, f64), now: f64) -> Option<Write> {
        if !menu.contains(point, now) {
            return None;
        }
        let local = point.1 - menu.top(now) - 5.0 + menu.offset;
        let (_, device) = self
            .devices(menu.row)
            .iter()
            .enumerate()
            .find(|(i, _)| (0.0..MENU_ITEM).contains(&(local - count(*i) * MENU_ITEM)))?;
        Some(Write::Device(menu.row, device.id.clone()))
    }

    fn row_at(&self, y: f64, now: f64) -> Option<(Row, f64)> {
        if !(SYSTEM_TOP..self.height(now) - 26.0).contains(&y) {
            return None;
        }
        self.rows(now).find(|&(row, center)| {
            let bottom = match row {
                Row::App(_) => {
                    self.apps_top(now)
                        + HEADER
                        + self.apps.amount(now) * count(self.snapshot.sessions.len()) * ROW_HEIGHT
                }
                _ => self.apps_top(now) - 14.0,
            };
            y + self.scroll < bottom && (center - y).abs() < 15.0
        })
    }

    pub fn point(&mut self, point: Option<(f64, f64)>, now: f64) -> bool {
        self.last_now = now;
        self.pointer = point;
        let mut changed = self.update_slider_hover(point, now);
        changed |= self.update_control_hover(point, now);
        changed |= point.is_some_and(|p| self.buttons.drag(p));
        changed |= self.update_menu_hover(point, now);
        changed
    }

    fn update_slider_hover(&mut self, point: Option<(f64, f64)>, now: f64) -> bool {
        let hover = self.held.or_else(|| {
            let (x, y) = point?;
            if self.menu.is_some() || !(SLIDER_LEFT..SLIDER_LEFT + SLIDER_WIDTH).contains(&x) {
                return None;
            }
            self.row_at(y, now).map(|(row, _)| row)
        });
        if hover == self.hover {
            return false;
        }
        self.leaving = self
            .hover
            .filter(|_| !self.reduced)
            .map(|row| (row, now, self.highlight(row, now)));
        self.hover = hover;
        self.hover_start = if self.reduced { now - 350.0 } else { now };
        true
    }

    fn update_control_hover(&mut self, point: Option<(f64, f64)>, now: f64) -> bool {
        let (mute, device, sys_hdr, app_hdr) = self.hovered_targets(point, now);
        let hover = mute
            .map(Button::Mute)
            .or_else(|| device.map(Button::Device))
            .or_else(|| (sys_hdr || app_hdr).then_some(Button::Header(sys_hdr)));
        self.buttons.step(now, self.reduced);
        self.buttons
            .sync(hover.as_ref(), self.pressed.as_ref(), self.reduced);
        let mut changed = self.mute_hover.set(mute, now, self.reduced);
        changed |= self.device_hover.set(device, now, self.reduced);
        changed |= self.header_hover[0].set(sys_hdr, (now, self.reduced));
        changed |= self.header_hover[1].set(app_hdr, (now, self.reduced));
        changed
    }

    fn hovered_targets(
        &self,
        point: Option<(f64, f64)>,
        now: f64,
    ) -> (Option<Row>, Option<Row>, bool, bool) {
        let (Some((x, y)), true) = (point, self.menu.is_none() && self.held.is_none()) else {
            return (None, None, false, false);
        };
        let local = y + self.scroll;
        let in_hdr = (19.0..215.0).contains(&x);
        let sys_hdr = in_hdr && (0.0..17.9).contains(&(local - SYSTEM_TOP));
        let app_hdr = in_hdr && (0.0..17.9).contains(&(local - self.apps_top(now)));
        let hit = self.row_at(y, now);
        let mute = hit
            .filter(|&(_, cy)| (210.0..234.0).contains(&x) && (cy - y).abs() <= 14.0)
            .map(|(row, _)| row);
        let device = hit
            .filter(|&(row, cy)| {
                (488.0..688.0).contains(&x)
                    && (cy - y).abs() <= 14.0
                    && !self.devices(row).is_empty()
            })
            .map(|(row, _)| row);
        (mute, device, sys_hdr, app_hdr)
    }

    fn update_menu_hover(&mut self, point: Option<(f64, f64)>, now: f64) -> bool {
        let Some(menu) = self.menu else {
            self.menu_highlight = None;
            return false;
        };
        let hovered = point
            .filter(|&p| menu.contains(p, now))
            .and_then(|(_, py)| {
                let top = menu.top(now);
                let local = py - top - 5.0 + menu.offset;
                (0..self.devices(menu.row).len()).find_map(|index| {
                    let item_top = count(index) * MENU_ITEM;
                    (0.0..MENU_ITEM)
                        .contains(&(local - item_top))
                        .then_some(top + 5.0 + item_top + MENU_ITEM * 0.5 - menu.offset)
                })
            });
        let Some(target_y) = hovered else {
            return self.menu_highlight.take().is_some();
        };
        let duration = if self.reduced { 0.0 } else { 120.0 };
        if let Some(tween) = &mut self.menu_highlight {
            tween.set(target_y, now, duration)
        } else {
            self.menu_highlight = Some(ValueTween::snap(target_y, Curve::CubicOut));
            true
        }
    }

    pub fn highlight(&self, row: Row, now: f64) -> f64 {
        if Some(row) == self.hover {
            exponential(progress(now - self.hover_start, 350.0), 6.0)
        } else if let Some((last, start, amount)) = self.leaving
            && last == row
        {
            amount * (1.0 - progress(now - start, 250.0)).powi(3)
        } else {
            0.0
        }
    }

    pub fn is_held(&self, row: Row) -> bool {
        self.held == Some(row)
    }

    pub fn header_feedback(&self, system: bool, now: f64) -> (f64, ButtonTransform) {
        let hover = self.header_hover[usize::from(!system)].value(now);
        (
            hover,
            self.buttons.at(&Button::Header(system), now, 0.88, 0.08),
        )
    }

    pub fn mute_feedback(&self, row: Row, now: f64) -> (f64, ButtonTransform, f64) {
        let hover = self.mute_hover.value(row, now);
        let button = self.buttons.at(&Button::Mute(row), now, 0.82, 0.12);
        let morph = self
            .mute_morph
            .iter()
            .find(|(r, _)| *r == row)
            .map_or(0.0, |(_, tween)| tween.value(now));
        (hover, button, morph)
    }

    pub fn device_feedback(&self, row: Row, now: f64) -> (f64, ButtonTransform, f64) {
        let hover = self.device_hover.value(row, now);
        let button = self.buttons.at(&Button::Device(row), now, 0.96, 0.02);
        let angle = self
            .chevron
            .filter(|(r, _)| *r == row)
            .map_or(0.0, |(_, tween)| tween.value(now) * std::f64::consts::PI);
        (hover, button, angle)
    }

    pub fn menu_highlight_y(&self, now: f64) -> Option<f64> {
        self.menu_highlight.map(|tween| tween.value(now))
    }

    pub fn overscroll(&self, row: Row, now: f64) -> (f64, f64, f64) {
        let overflow = if self.overscroll_row == Some(row) && self.held == Some(row) {
            self.overscroll_px
        } else if let Some((last, from_px, start)) = self.overscroll_release
            && last == row
            && now < start + 260.0
        {
            from_px * (1.0 - haptic_bounce(progress(now - start, 260.0)))
        } else {
            return (1.0, 1.0, 0.5);
        };
        let mode = if self.reduced {
            MotionMode::Reduced
        } else {
            MotionMode::Normal
        };
        let (sx, sy) = elastic_slider_overscroll(overflow, SLIDER_WIDTH - THUMB, mode);
        let anchor = if overflow > 0.0 { 0.0 } else { 1.0 };
        (sx, sy, anchor)
    }

    pub fn animating(&self, now: f64) -> bool {
        if self.reduced {
            return false;
        }
        self.loaded.is_none()
            || self.reveal_start.is_some_and(|start| now < start + 440.0)
            || self.loaded.is_some_and(|start| now < start + 500.0)
            || now < self.system.start + 260.0
            || now < self.apps.start + 260.0
            || self.fit.is_some_and(|(start, _)| now < start + 300.0)
            || self.menu.is_some_and(|menu| menu.fade(now) < 1.)
            || self.closing_menu.is_some_and(|menu| menu.fade(now) > 0.)
            || self.hover.is_some() && now < self.hover_start + 350.0
            || self
                .leaving
                .is_some_and(|(_, start, _)| now < start + 250.0)
            || self.micro_animating(now)
    }

    fn micro_animating(&self, now: f64) -> bool {
        self.overscroll_release
            .is_some_and(|(_, _, start)| now < start + 260.0)
            || self.mute_hover.animating(now)
            || self.device_hover.animating(now)
            || self.header_hover.iter().any(|fade| fade.animating(now))
            || self.buttons.moving_at(now)
            || self.mute_morph.iter().any(|(_, t)| t.animating(now))
            || self.chevron.is_some_and(|(_, t)| t.animating(now))
            || self.menu_highlight.is_some_and(|t| t.animating(now))
            || self.top_fade.animating(now)
            || self.bottom_fade.animating(now)
            || self.scroll_animating()
            || (!self.reduced
                && self
                    .app_icons
                    .values()
                    .any(|&(_, start)| now < start + 160.0))
    }

    pub fn dragging(&self) -> bool {
        self.held.is_some()
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "CoreAudio uses normalized f32 volume"
    )]
    pub fn drag(&mut self, x: f64) -> Option<Write> {
        let row = self.held?;
        let min_x = SLIDER_LEFT + THUMB * 0.5;
        let max_x = SLIDER_LEFT + SLIDER_WIDTH - THUMB * 0.5;
        self.overscroll_row = Some(row);
        self.overscroll_px = if x < min_x {
            x - min_x
        } else if x > max_x {
            x - max_x
        } else {
            0.0
        };
        self.overscroll_release = None;
        let level = ((x - min_x) / (SLIDER_WIDTH - THUMB)).clamp(0.0, 1.0) as f32;
        set_level(&mut self.snapshot, row, level);
        self.set_mute_morph(row, f64::from(level <= 0.001), self.last_now);
        Some(Write::Volume(row, level))
    }

    pub fn release(&mut self, now: f64) {
        self.last_now = now;
        if self.pressed.take().is_some() {
            self.update_control_hover(self.pointer, now);
        }
        if let Some(row) = self.held.take() {
            if self.overscroll_row == Some(row) && self.overscroll_px.abs() > 0.5 {
                self.overscroll_release = Some((row, self.overscroll_px, now));
            }
            self.overscroll_row = None;
            self.overscroll_px = 0.0;
            self.recent.retain(|item| item.0 != row);
            self.recent.push((row, now + 600.0));
            self.point(self.pointer, now);
        }
    }

    pub fn reset(&mut self, now: f64) {
        self.closing_menu = None;
        self.release(now);
        if let Some(menu) = self.menu.take() {
            self.set_chevron(menu.row, 0.0, now);
        }
        self.menu_highlight = None;
        self.point(None, now);
    }
}

fn get_icon_ci<'a>(
    icons: &'a HashMap<String, (Arc<RgbaImage>, f64)>,
    key: &str,
) -> Option<&'a (Arc<RgbaImage>, f64)> {
    let mut buf = [0u8; 260];
    if key.len() <= buf.len() {
        for (dst, &src) in buf.iter_mut().zip(key.as_bytes()) {
            *dst = src.to_ascii_lowercase();
        }
        if let Ok(lower) = std::str::from_utf8(&buf[..key.len()]) {
            return icons.get(lower);
        }
    }
    icons
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, entry)| entry)
}

fn lookup_app_icon<'a>(
    icons: &'a HashMap<String, (Arc<RgbaImage>, f64)>,
    session: &AudioSessionInfo,
) -> Option<&'a (Arc<RgbaImage>, f64)> {
    if let Some(path) = session.exe_path.as_deref().map(str::trim)
        && !path.is_empty()
        && let Some(entry) = get_icon_ci(icons, path)
    {
        return Some(entry);
    }
    let raw = session.raw_identifier.trim();
    (!raw.is_empty()).then(|| get_icon_ci(icons, raw)).flatten()
}

fn set_level(snapshot: &mut AudioMixerSnapshot, row: Row, level: f32) {
    match row {
        Row::Output => snapshot.master = level,
        Row::Input => snapshot.capture = level,
        Row::App(pid) => {
            if let Some(app) = snapshot.sessions.iter_mut().find(|a| a.process_id == pid) {
                app.volume = level;
                app.is_muted = false;
            }
        }
    }
}
