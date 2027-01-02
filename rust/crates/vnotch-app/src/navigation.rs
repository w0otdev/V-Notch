use super::motion::{ButtonSpring, Curve, ValueTween, button_ease, mix, progress, rubber_band};
use vnotch_core::platform::{
    NotchView,
    nav_tabs::{
        SUPPORTED_NAV_TAB_KEYS, calculate_neighbor_offset, calculate_target_slot_hysteresis,
        parse_unique_tokens, resolve_full_nav_tab_order,
    },
};
use vnotch_core::settings::NotchSettings;

const PITCH: f64 = 26.0;
pub const TAB_COUNT: usize = SUPPORTED_NAV_TAB_KEYS.len();
const PAGES: [NotchView; TAB_COUNT] = [
    NotchView::Media,
    NotchView::Secondary,
    NotchView::Timer,
    NotchView::AudioMixer,
    NotchView::Camera,
    NotchView::AiUsage,
    NotchView::Notes,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_settings_filter_tabs_and_preserve_hidden_order() {
        let settings = NotchSettings {
            nav_tab_order: "timer,secondary,Timer,Media,invalid".into(),
            visible_nav_tabs: "Timer,AudioMixer,Camera".into(),
            hide_camera: true,
            ..Default::default()
        };
        let mut tabs = Navigation::new(&settings);
        assert_eq!(tabs.hit((25.0, 14.0)), Some(NotchView::Timer));
        assert_eq!(tabs.hit((51.0, 14.0)), Some(NotchView::Media));
        assert_eq!(tabs.hit((77.0, 14.0)), Some(NotchView::AudioMixer));
        assert_eq!(tabs.hit((103.0, 14.0)), None);
        assert!(tabs.press((25.0, 14.0), 100.0));
        tabs.move_to(30.0, 120.0).unwrap();
        tabs.move_to(82.0, 200.0).unwrap();
        assert_eq!(
            tabs.release(210.0, true),
            Release::Reordered("Secondary,Media,AudioMixer,Timer,Camera,AiUsage,Notes".into())
        );
        assert_eq!(tabs.hit((25.0, 14.0)), Some(NotchView::Media));
        assert_eq!(tabs.hit((77.0, 14.0)), Some(NotchView::Timer));
    }

    #[test]
    fn wheel_stops_at_the_ends_of_the_visible_tab_sequence() {
        let tabs = Navigation::new(&NotchSettings::default());
        let visible: Vec<_> = tabs.slots().map(|i| PAGES[i]).collect();
        assert_eq!(tabs.wheel_tab(visible[0], 120), None);
        assert_eq!(tabs.wheel_tab(visible[visible.len() - 1], -120), None);
        for pair in visible.windows(2) {
            assert_eq!(tabs.wheel_tab(pair[0], -120), Some(pair[1]));
            assert_eq!(tabs.wheel_tab(pair[1], 120), Some(pair[0]));
        }
    }

    #[test]
    fn keyboard_follows_the_same_visible_slots_as_mouse_input() {
        let tabs = Navigation::new(&NotchSettings {
            nav_tab_order: "Timer,Camera,Media,AudioMixer".into(),
            visible_nav_tabs: "Timer,Camera,Media,AudioMixer".into(),
            hide_camera: true,
            ..Default::default()
        });
        assert_eq!(tabs.next_tab(NotchView::Media, true), NotchView::Timer);
        assert_eq!(tabs.next_tab(NotchView::Timer, true), NotchView::AudioMixer);
        assert_eq!(
            tabs.next_tab(NotchView::AudioMixer, false),
            NotchView::Timer
        );
        assert_eq!(tabs.next_tab(NotchView::Camera, false), NotchView::Media);
    }

    #[test]
    fn tap_hold_hysteresis_and_capture_loss_are_distinct() {
        let mut tabs = Navigation::new(&NotchSettings::default());
        tabs.press((51.0, 14.0), 0.0);
        tabs.move_to(54.0, 130.0).unwrap();
        assert_eq!(
            tabs.release(140.0, true),
            Release::Click(NotchView::Secondary)
        );
        tabs.press((51.0, 14.0), 200.0);
        assert_eq!(tabs.release(280.0, false), Release::Cancel);
        tabs.press((51.0, 14.0), 300.0);
        tabs.move_to(54.0, 460.0).unwrap();
        tabs.move_to(68.0, 490.0).unwrap();
        assert_eq!(tabs.release(500.0, true), Release::Cancel);
        assert!(!tabs.pressed());
        let visual = tabs.icons(850.0);
        assert_eq!(visual[1].offset, PITCH);
        assert_eq!(visual[1].lift, 0.0);
    }

    #[test]
    fn release_preserves_position_and_settles_without_an_icon_jump() {
        let mut tabs = Navigation::new(&NotchSettings::default());
        tabs.press((129.0, 14.0), 0.0);
        tabs.move_to(122.0, 30.0).unwrap();
        tabs.move_to(50.0, 140.0).unwrap();
        let before = tabs.icons(200.0);
        assert!(matches!(tabs.release(200.0, true), Release::Reordered(_)));
        let after = tabs.icons(200.0);
        for (a, b) in before.iter().zip(after) {
            assert_eq!(a.offset, b.offset);
            assert_eq!(a.lift, b.lift);
        }
        let settled = tabs.icons(450.0);
        assert_eq!(settled[4].offset, PITCH);
        assert_eq!(settled[4].lift, 0.0);
        assert_eq!(tabs.hit((51.0, 14.0)), Some(NotchView::Camera));
    }

    #[test]
    fn tab_hover_keeps_opacity_separate_from_spring_scale() {
        let mut tabs = Navigation::new(&NotchSettings::default());
        assert!((tabs.icons(0.0)[0].opacity - 1.0).abs() < 1e-9);
        assert!((tabs.icons(0.0)[1].opacity - 0.45).abs() < 1e-9);
        assert!(tabs.hover(Some((51.0, 14.0)), 100.0, false));
        assert!(tabs.animating(175.0));
        let mid = tabs.icons(175.0)[1];
        assert!(mid.hover > 0.5 && mid.opacity > 0.75);
        assert!(tabs.icons(280.0)[1].press > 0.0);
        assert!(tabs.press((51.0, 14.0), 280.0));
        assert!(tabs.icons(350.0)[1].press < 0.0);
        assert_eq!(tabs.release(350.0, false), Release::Cancel);
        tabs.set_active(NotchView::Secondary, 350.0, false);
        assert!(tabs.hover(None, 350.0, false));
        assert!(!tabs.animating(600.0));
        assert!((tabs.icons(600.0)[1].opacity - 1.0).abs() < 1e-9);
        assert!((tabs.icons(600.0)[0].opacity - 0.45).abs() < 1e-9);
        assert_eq!(tabs.slot_index(NotchView::Secondary), Some(1));
    }

    #[test]
    fn all_slots_and_dynamic_island_nav_y_offset_hit_across_full_height() {
        let mut tabs = Navigation::new(&NotchSettings::default());
        let nav_y = 5.0;
        for (slot, expected) in (0_u8..).zip(PAGES) {
            let x = 25.0 + f64::from(slot) * PITCH;
            assert_eq!(tabs.hit((x, 6.0 - nav_y)), Some(expected));
            assert_eq!(tabs.hit((x, 31.5 - nav_y)), Some(expected));
            assert_eq!(tabs.hit((x, 5.9 - nav_y)), None);
            assert_eq!(tabs.hit((x, 32.0 - nav_y)), None);
            assert_eq!(tabs.hit((x, 31.5)), None);
            assert!(tabs.press((x, 31.5 - nav_y), 100.0));
            assert_eq!(tabs.release(140.0, true), Release::Click(expected));
        }
    }

    #[test]
    fn dragging_reports_true_only_after_lift_threshold_and_clears_on_release() -> crate::Result<()>
    {
        let mut tabs = Navigation::new(&NotchSettings::default());
        assert!(!tabs.dragging());
        assert!(tabs.press((25.0, 14.0), 0.0));
        assert!(!tabs.dragging());
        tabs.move_to(28.0, 40.0)?;
        assert!(!tabs.dragging());
        tabs.move_to(32.0, 50.0)?;
        assert!(tabs.dragging());
        assert_eq!(tabs.release(60.0, true), Release::Cancel);
        assert!(!tabs.dragging());
        Ok(())
    }

    #[test]
    fn pointer_jitter_during_press_preserves_hover_until_drag_lifts() -> crate::Result<()> {
        let mut tabs = Navigation::new(&NotchSettings::default());
        assert!(tabs.hover(Some((51.0, 14.0)), 0.0, true));
        assert!(tabs.press((51.0, 14.0), 10.0));
        tabs.move_to(52.0, 20.0)?;
        assert!(!tabs.dragging());
        assert!(!tabs.hover(Some((52.0, 14.0)), 20.0, true));
        assert!((tabs.icons(20.0)[1].hover - 1.0).abs() < 1e-9);
        tabs.move_to(60.0, 30.0)?;
        assert!(tabs.dragging());
        assert!(tabs.hover(Some((60.0, 14.0)), 30.0, true));
        assert!(tabs.icons(30.0)[1].hover.abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn pulling_beyond_the_first_slot_meets_resistance_then_returns() -> crate::Result<()> {
        let mut tabs = Navigation::new(&NotchSettings::default());
        assert!(tabs.press((25.0, 14.0), 0.0));
        tabs.move_to(15.0, 10.0)?;
        tabs.move_to(-400.0, 20.0)?;
        let edge = tabs.icons(50.0)[0].offset;
        assert!(edge < 0.0 && edge > -PITCH * 0.5);
        assert_eq!(tabs.release(50.0, true), Release::Cancel);
        assert_eq!(tabs.icons(50.0)[0].offset, edge);
        assert!(tabs.icons(120.0)[0].offset > 0.0);
        assert_eq!(tabs.icons(400.0)[0].offset, 0.0);
        Ok(())
    }

    #[test]
    fn reduced_motion_snaps_nav_drag_lift_glide_and_settle() -> crate::Result<()> {
        let mut tabs = Navigation::new(&NotchSettings::default());
        tabs.reduced = true;
        assert!(tabs.press((129.0, 14.0), 0.0));
        tabs.move_to(122.0, 30.0)?;
        assert!((tabs.icons(30.0)[4].lift - 1.0).abs() < 1e-9);
        tabs.move_to(50.0, 40.0)?;
        assert!(!tabs.animating(40.0));
        assert!(matches!(tabs.release(50.0, true), Release::Reordered(_)));
        assert!(!tabs.animating(50.0));
        let settled = tabs.icons(50.0);
        assert!((settled[4].offset - PITCH).abs() < 1e-9);
        assert!(settled[4].lift.abs() < 1e-9);
        Ok(())
    }
}

#[derive(Debug, PartialEq)]
pub enum Release {
    Click(NotchView),
    Reordered(String),
    Cancel,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Icon {
    pub offset: f64,
    pub lift: f64,
    pub hover: f64,
    pub press: f64,
    pub opacity: f64,
    pub visible: bool,
}

#[derive(Clone, Copy)]
struct Drag {
    start: f64,
    anchor: f64,
    initial: usize,
    target: usize,
    delta: f64,
    lifted: Option<f64>,
}

pub struct Navigation {
    pub reduced: bool,
    order: Vec<usize>,
    visible: [bool; TAB_COUNT],
    drag: Option<Drag>,
    positions: [Icon; TAB_COUNT],
    from: [Icon; TAB_COUNT],
    active: Option<usize>,
    hovered: Option<usize>,
    hover_fades: [ValueTween; TAB_COUNT],
    buttons: [ButtonSpring; TAB_COUNT],
    opacities: [ValueTween; TAB_COUNT],
    changed: f64,
    settling: bool,
}

impl Navigation {
    pub fn new(settings: &NotchSettings) -> Self {
        let visible_keys = parse_unique_tokens(&settings.visible_nav_tabs);
        let visible = SUPPORTED_NAV_TAB_KEYS.map(|key| match key {
            "Media" => true,
            "Camera" => !settings.hide_camera,
            _ => visible_keys
                .iter()
                .any(|token| token.eq_ignore_ascii_case(key)),
        });
        let order = resolve_full_nav_tab_order(Some(&settings.nav_tab_order), None)
            .into_iter()
            .filter_map(|name| {
                SUPPORTED_NAV_TAB_KEYS
                    .iter()
                    .position(|k| k.eq_ignore_ascii_case(&name))
            })
            .collect::<Vec<_>>();
        let mut tabs = Self {
            reduced: false,
            order,
            visible,
            drag: None,
            positions: [Icon::default(); TAB_COUNT],
            from: [Icon::default(); TAB_COUNT],
            active: Some(0),
            hovered: None,
            hover_fades: [ValueTween::snap(0.0, Curve::AppleOut); TAB_COUNT],
            buttons: [ButtonSpring::default(); TAB_COUNT],
            opacities: std::array::from_fn(|i| {
                ValueTween::snap(if i == 0 { 1.0 } else { 0.45 }, Curve::AppleOut)
            }),
            changed: 0.0,
            settling: false,
        };
        tabs.positions = tabs.resting();
        tabs.from = tabs.positions;
        tabs
    }

    fn slots(&self) -> impl Iterator<Item = usize> + '_ {
        self.order.iter().copied().filter(|&i| self.visible[i])
    }

    fn resting(&self) -> [Icon; TAB_COUNT] {
        let mut icons = [Icon::default(); TAB_COUNT];
        for (slot, index) in (0..).zip(self.slots()) {
            icons[index] = Icon {
                offset: f64::from(slot) * PITCH,
                visible: true,
                lift: 0.0,
                hover: 0.0,
                press: 0.0,
                opacity: if self.active == Some(index) {
                    1.0
                } else {
                    0.45
                },
            };
        }
        icons
    }

    fn slot((x, y): (f64, f64)) -> Option<usize> {
        if !(1.0..27.0).contains(&y) {
            return None;
        }
        (0..)
            .zip(PAGES)
            .position(|(slot, _)| (12.0..38.0).contains(&(x - f64::from(slot) * PITCH)))
    }

    pub fn contains(&self, page: NotchView) -> bool {
        self.slots().any(|i| PAGES[i] == page)
    }

    pub fn slot_index(&self, page: NotchView) -> Option<usize> {
        self.slots().position(|i| PAGES[i] == page)
    }

    pub fn visible_pages(&self) -> Vec<NotchView> {
        self.slots().map(|i| PAGES[i]).collect()
    }

    pub fn tab_center(&self, page: NotchView, now: f64) -> Option<(f64, f64)> {
        let index = PAGES.iter().position(|&item| item == page)?;
        let icon = self.icons(now)[index];
        icon.visible.then_some((25.0 + icon.offset, 14.0))
    }

    fn sync_opacities(&mut self, now: f64, reduced: bool) -> bool {
        let duration = if reduced { 0.0 } else { 200.0 };
        let mut changed = false;
        for (index, tween) in self.opacities.iter_mut().enumerate() {
            let target = if self.active == Some(index) || self.hovered == Some(index) {
                1.0
            } else {
                0.45
            };
            changed |= tween.set(target, now, duration);
        }
        changed
    }

    pub fn set_active(&mut self, page: NotchView, now: f64, reduced: bool) {
        self.active = PAGES.iter().position(|&item| item == page);
        self.sync_opacities(now, reduced);
    }

    pub fn snap_active(&mut self, page: NotchView) {
        self.active = PAGES.iter().position(|&item| item == page);
        for (index, tween) in self.opacities.iter_mut().enumerate() {
            let target = if self.active == Some(index) || self.hovered == Some(index) {
                1.0
            } else {
                0.45
            };
            *tween = ValueTween::snap(target, Curve::AppleOut);
        }
    }

    pub fn next_tab(&self, current: NotchView, reverse: bool) -> NotchView {
        let Some(index) = self.slots().position(|i| PAGES[i] == current) else {
            return NotchView::Media;
        };
        let count = self.slots().count();
        let next = if reverse {
            index + count - 1
        } else {
            index + 1
        };
        self.slots()
            .nth(next % count)
            .map_or(NotchView::Media, |i| PAGES[i])
    }

    pub fn wheel_tab(&self, current: NotchView, delta: i32) -> Option<NotchView> {
        let index = self
            .slots()
            .position(|i| PAGES[i] == current)
            .unwrap_or_default();
        let next = index.checked_add_signed(-isize::try_from(delta.signum()).ok()?)?;
        self.slots()
            .nth(next)
            .map(|i| PAGES[i])
            .filter(|&page| page != current)
    }

    pub fn hit(&self, point: (f64, f64)) -> Option<NotchView> {
        self.slots()
            .nth(Self::slot(point)?)
            .map(|index| PAGES[index])
    }

    pub fn pressed(&self) -> bool {
        self.drag.is_some()
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some_and(|drag| drag.lifted.is_some())
    }

    pub fn hover(&mut self, point: Option<(f64, f64)>, now: f64, reduced: bool) -> bool {
        let active = if self.dragging() {
            None
        } else {
            point.and_then(|p| self.slots().nth(Self::slot(p)?))
        };
        self.hovered = active;
        let held = self
            .drag
            .filter(|d| d.lifted.is_none())
            .and_then(|d| self.slots().nth(d.initial));
        for (index, button) in self.buttons.iter_mut().enumerate() {
            button.set(active == Some(index), held == Some(index), (now, reduced));
        }
        let duration = if reduced { 0.0 } else { 200.0 };
        let mut changed = false;
        for (index, fade) in self.hover_fades.iter_mut().enumerate() {
            changed |= fade.set(f64::from(active == Some(index)), now, duration);
        }
        changed | self.sync_opacities(now, reduced)
    }

    pub fn cancel_drag(&mut self, now: f64) -> bool {
        if self.drag.is_none() {
            return false;
        }
        let icons = self.icons(now);
        self.release_press(now);
        self.drag = None;
        self.from = icons;
        self.positions = self.resting();
        self.changed = now;
        self.settling = !self.reduced;
        true
    }

    pub fn animating(&self, now: f64) -> bool {
        let drag_motion = !self.reduced
            && ((self.settling && now - self.changed < 220.0)
                || (!self.settling && self.dragging() && now - self.changed < 240.0)
                || self
                    .drag
                    .and_then(|d| d.lifted)
                    .is_some_and(|start| now - start < 200.0));
        drag_motion
            || (!self.reduced && self.buttons.iter().any(|button| button.animating(now)))
            || self.hover_fades.iter().any(|fade| fade.animating(now))
            || self.opacities.iter().any(|fade| fade.animating(now))
    }

    pub fn press(&mut self, point: (f64, f64), now: f64) -> bool {
        let Some(slot) = Self::slot(point) else {
            return false;
        };
        let Some(index) = self.slots().nth(slot) else {
            return false;
        };
        self.buttons[index].set(true, true, (now, self.reduced));
        self.drag = Some(Drag {
            start: now,
            anchor: point.0,
            initial: slot,
            target: slot,
            delta: 0.0,
            lifted: None,
        });
        true
    }

    pub fn move_to(&mut self, x: f64, now: f64) -> super::Result<()> {
        let Some(mut drag) = self.drag else {
            return Ok(());
        };
        let distance = (x - drag.anchor).abs();
        if drag.lifted.is_none() {
            if distance <= 4.0 && (now - drag.start < 160.0 || distance <= 2.0) {
                return Ok(());
            }
            self.release_press(now);
            drag.lifted = Some(now);
            drag.anchor = x;
        }
        drag.delta = x - drag.anchor;
        let initial = i32::try_from(drag.initial)?;
        let target = calculate_target_slot_hysteresis(
            i32::try_from(drag.target)?,
            f64::from(initial) * PITCH + drag.delta,
            PITCH,
            i32::try_from(self.slots().count())?,
        )?;
        if usize::try_from(target)? != drag.target {
            self.from = self.icons(now);
            self.changed = now;
            self.settling = false;
            drag.target = usize::try_from(target)?;
            let mut icons = self.resting();
            for (slot, index) in (0..).zip(self.slots()) {
                icons[index].offset += calculate_neighbor_offset(slot, initial, target, PITCH)?;
            }
            self.positions = icons;
        }
        self.drag = Some(drag);
        Ok(())
    }

    pub fn icons(&self, now: f64) -> [Icon; TAB_COUNT] {
        let ease = button_ease;
        let mut icons = self.positions;
        let duration = if self.settling { 220.0 } else { 240.0 };
        let t = ease(progress(now - self.changed, duration));
        if !self.reduced && now - self.changed < duration {
            for (icon, from) in icons.iter_mut().zip(self.from) {
                icon.offset = from.offset + (icon.offset - from.offset) * t;
                icon.lift = from.lift + (icon.lift - from.lift) * t;
            }
        }
        if let Some(drag) = self.drag
            && let Some(start) = drag.lifted
            && let Some(index) = self.slots().nth(drag.initial)
        {
            let raw = self.positions[index].offset + drag.delta;
            let last = (0_u32..)
                .zip(self.slots())
                .last()
                .map_or(0.0, |(i, _)| f64::from(i) * PITCH);
            let edge = raw.clamp(0.0, last);
            icons[index].offset = if self.reduced {
                edge
            } else {
                edge + rubber_band(raw - edge, PITCH * 0.4)
            };
            icons[index].lift = if self.reduced {
                1.0
            } else {
                ease(progress(now - start, 200.0))
            };
        }
        for (index, icon) in icons.iter_mut().enumerate() {
            icon.hover = self.hover_fades[index].value(now);
            icon.opacity = mix(self.opacities[index].value(now), 1.0, icon.lift);
            icon.press = if self.reduced {
                0.0
            } else {
                self.buttons[index].scale(now, 0.86) - 1.0
            };
        }
        icons
    }

    fn release_press(&mut self, now: f64) {
        let index = self.drag.and_then(|drag| self.slots().nth(drag.initial));
        if let Some(index) = index {
            self.buttons[index].set(self.hovered == Some(index), false, (now, self.reduced));
        }
    }

    pub fn release(&mut self, now: f64, clicked: bool) -> Release {
        let icons = self.icons(now);
        self.release_press(now);
        let Some(drag) = self.drag.take() else {
            return Release::Cancel;
        };
        let Some(index) = self.slots().nth(drag.initial) else {
            return Release::Cancel;
        };
        if drag.lifted.is_none() {
            return if clicked {
                Release::Click(PAGES[index])
            } else {
                Release::Cancel
            };
        }
        self.reorder(drag);
        self.from = icons;
        self.positions = self.resting();
        self.changed = now;
        self.settling = !self.reduced;
        if drag.target == drag.initial {
            return Release::Cancel;
        }
        Release::Reordered(
            self.order
                .iter()
                .map(|&i| SUPPORTED_NAV_TAB_KEYS[i])
                .collect::<Vec<_>>()
                .join(","),
        )
    }

    fn reorder(&mut self, drag: Drag) {
        let visible = self
            .order
            .iter()
            .enumerate()
            .filter(|(_, index)| self.visible[**index])
            .map(|(slot, _)| slot)
            .collect::<Vec<_>>();
        let item = self.order.remove(visible[drag.initial]);
        self.order.insert(visible[drag.target], item);
    }
}
