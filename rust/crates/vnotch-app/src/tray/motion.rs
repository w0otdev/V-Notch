use super::{CardPose, Hit, MenuMotion, MotionMode, Overlay, Tween};
use std::collections::{HashMap, HashSet};
use vnotch_core::clipboard::EntryId;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ControlPose {
    pub transform: crate::motion::ButtonTransform,
    pub hover: f64,
    pub press: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CategoryInteractionPose {
    pub hover: f64,
    pub press: f64,
    pub drop_dim: f64,
}

impl Default for CategoryInteractionPose {
    fn default() -> Self {
        Self {
            hover: 0.0,
            press: 0.0,
            drop_dim: 1.0,
        }
    }
}

#[derive(Default)]
pub(super) struct CategoryInteraction {
    drop_dim: HashMap<String, Tween>,
}

impl CategoryInteraction {
    pub(super) fn sync_drop_hover(&mut self, target: Option<&str>, now: f64, mode: MotionMode) {
        let dur = if mode == MotionMode::Reduced {
            80.0
        } else {
            140.0
        };
        for (id, tween) in &mut self.drop_dim {
            if target != Some(id.as_str()) {
                tween.retarget(1.0, now, dur);
            }
        }
        if let Some(name) = target {
            self.drop_dim
                .entry(name.to_owned())
                .or_insert_with(|| Tween::settled(1.0))
                .retarget(0.7, now, dur);
        }
    }

    fn active(&self) -> bool {
        self.drop_dim.values().any(|tween| tween.running)
    }

    fn step(&mut self, now: f64) -> bool {
        let mut changed = false;
        for tween in self.drop_dim.values_mut() {
            changed |= tween.step(now);
        }
        self.drop_dim
            .retain(|_, tween| tween.running || (tween.value - 1.0).abs() > 0.0005);
        changed
    }

    fn drop_dim(&self, id: &str) -> f64 {
        self.drop_dim
            .get(id)
            .map_or(1.0, |tween| tween.value.clamp(0.7, 1.0))
    }

    pub(super) fn clear(&mut self) {
        self.drop_dim.clear();
    }
}

#[derive(Default)]
pub(crate) struct TrayMotion {
    pub(crate) hover: Hit,
    synced_hover: Hit,
    pub(crate) buttons: crate::motion::ButtonSprings<Hit>,
    pressed: Option<Hit>,
    card_hover: HashMap<EntryId, Tween>,
    card_press: HashMap<EntryId, Tween>,
    card_select: HashMap<EntryId, Tween>,
    card_menu_angle: HashMap<EntryId, Tween>,
    control_hover: HashMap<Hit, Tween>,
    control_press: HashMap<Hit, Tween>,
    pub(super) categories: CategoryInteraction,
    search_glow: Tween,
    pub(crate) menu: MenuMotion,
}

impl TrayMotion {
    #[cfg(any(test, feature = "frame-compare"))]
    pub(super) fn settle(&mut self) {
        *self = Self {
            hover: std::mem::take(&mut self.hover),
            ..Self::default()
        };
    }

    pub(super) fn card_pose(&self, id: EntryId, selected: bool) -> CardPose {
        let hovered = &self.hover;
        let hovered_now = hovered.card_id() == Some(id) && &self.synced_hover != hovered;
        let hover = self
            .card_hover
            .get(&id)
            .map_or(f64::from(u8::from(hovered_now)), |tween| tween.value);
        let press = self.card_press.get(&id).map_or(0.0, |tween| tween.value);
        let select = self
            .card_select
            .get(&id)
            .map_or(f64::from(u8::from(selected)), |t| t.value);
        let menu_angle = self
            .card_menu_angle
            .get(&id)
            .map_or(0.0, |tween| tween.value);
        CardPose {
            hover,
            press,
            select,
            menu_angle,
        }
    }

    pub(crate) fn control_pose(&self, hit: &Hit) -> ControlPose {
        let hovered = &self.hover;
        let hover = self.control_hover.get(hit).map_or_else(
            || {
                if hovered == hit && &self.synced_hover != hovered {
                    1.0
                } else {
                    0.0
                }
            },
            |tween| tween.value,
        );
        let press = self.control_press.get(hit).map_or(0.0, |tween| tween.value);
        let down = match hit {
            Hit::CardCopy(_) | Hit::CardPin(_) | Hit::CardMenu(_) => 0.88,
            Hit::Accept | Hit::Cancel | Hit::DetailsCopy | Hit::DetailsReveal => 0.96,
            _ => 0.92,
        };
        ControlPose {
            hover,
            press,
            transform: self.buttons.transform(hit, down),
        }
    }

    pub(crate) fn category_pose(&self, id: &str) -> CategoryInteractionPose {
        let hovered = &self.hover;
        let hover = self
            .control_hover
            .iter()
            .find_map(|(key, tween)| {
                matches!(key, Hit::Category(name) if name == id).then_some(tween.value)
            })
            .unwrap_or_else(|| {
                if matches!(hovered, Hit::Category(name) if name == id)
                    && &self.synced_hover != hovered
                {
                    1.0
                } else {
                    0.0
                }
            });
        let press = self
            .control_press
            .iter()
            .find_map(|(key, tween)| {
                matches!(key, Hit::Category(name) if name == id).then_some(tween.value)
            })
            .unwrap_or(0.0);
        CategoryInteractionPose {
            hover,
            press,
            drop_dim: self.categories.drop_dim(id),
        }
    }

    pub(crate) fn search_pose(&self, search: bool) -> f64 {
        if search && !self.search_glow.running && self.search_glow.target < 0.99 {
            1.0
        } else {
            self.search_glow.value
        }
    }

    pub(super) fn sync_hover(
        &mut self,
        next: &Hit,
        (overlay, search): (&Overlay, bool),
        (now, mode): (f64, MotionMode),
    ) -> bool {
        if &self.hover == next && &self.synced_hover == next {
            return false;
        }
        let previous = std::mem::replace(&mut self.hover, next.clone());
        self.synced_hover = next.clone();
        self.update_card_hover((previous.card_id(), next.card_id()), (now, mode), overlay);
        self.update_control_hover(&previous, next, (now, mode));
        if self.pressed.as_ref().is_some_and(|p| p != next) {
            self.release_press(now, mode);
        }
        self.sync_buttons(now, mode);
        self.sync_search(search, now, mode);
        true
    }

    fn update_card_hover(
        &mut self,
        (previous, next): (Option<EntryId>, Option<EntryId>),
        (now, mode): (f64, MotionMode),
        overlay: &Overlay,
    ) {
        if previous == next {
            return;
        }
        let menu_card = match overlay {
            Overlay::Menu(id, ..) => Some(*id),
            _ => None,
        };
        if let Some(old_id) = previous
            && menu_card != Some(old_id)
        {
            self.card_hover
                .entry(old_id)
                .or_default()
                .retarget_mode(0.0, (now, 220.0), mode);
        }
        if let Some(new_id) = next {
            self.card_hover
                .entry(new_id)
                .or_default()
                .retarget_mode(1.0, (now, 180.0), mode);
        }
    }

    fn update_control_hover(&mut self, previous: &Hit, next: &Hit, (now, mode): (f64, MotionMode)) {
        let is_control = |hit: &Hit| {
            !matches!(
                hit,
                Hit::Background | Hit::Backdrop | Hit::Card(_) | Hit::Reveal(_)
            )
        };
        if is_control(previous) {
            self.control_hover
                .entry(previous.clone())
                .or_default()
                .retarget_mode(0.0, (now, 180.0), mode);
        }
        if is_control(next) {
            self.control_hover
                .entry(next.clone())
                .or_default()
                .retarget_mode(1.0, (now, 140.0), mode);
        }
    }

    fn sync_buttons(&mut self, now: f64, mode: MotionMode) {
        let reduced = mode == MotionMode::Reduced;
        let is_button = |hit: &&Hit| {
            matches!(
                hit,
                Hit::Clear
                    | Hit::SelectAll
                    | Hit::Empty
                    | Hit::Delete
                    | Hit::Add
                    | Hit::Accept
                    | Hit::Cancel
                    | Hit::CardCopy(_)
                    | Hit::CardMenu(_)
                    | Hit::CardPin(_)
                    | Hit::DetailsCopy
                    | Hit::DetailsReveal
            )
        };
        self.buttons.step(now, reduced);
        self.buttons.sync(
            Some(&self.hover).filter(is_button),
            self.pressed.as_ref().filter(is_button),
            reduced,
        );
    }

    fn press_control(&mut self, hit: &Hit, now: f64, mode: MotionMode) {
        self.control_press
            .entry(hit.clone())
            .or_default()
            .retarget_mode(1.0, (now, 80.0), mode);
    }

    pub(super) fn begin_press(
        &mut self,
        hit: &Hit,
        (now, mode): (f64, MotionMode),
        overlay: &Overlay,
    ) {
        self.release_press(now, mode);
        if matches!(hit, Hit::Background | Hit::Backdrop) {
            return;
        }
        self.pressed = Some(hit.clone());
        self.sync_buttons(now, mode);
        if matches!(overlay, Overlay::Menu(..)) && hit.is_menu_action() {
            if matches!(hit, Hit::Assign(_)) {
                self.menu.set_submenu_pressed(true, now, mode);
                self.press_control(hit, now, mode);
            } else {
                self.menu.set_pressed(true, now, mode);
            }
        } else if let Hit::Card(id) = hit {
            self.card_press
                .entry(*id)
                .or_default()
                .retarget_mode(1.0, (now, 120.0), mode);
        } else {
            self.press_control(hit, now, mode);
        }
    }

    pub(super) fn sync_card_menu_motion(&mut self, overlay: &Overlay, now: f64, mode: MotionMode) {
        let hovered_card = self.hover.card_id();
        let menu_id = match overlay {
            Overlay::Menu(id, ..) => Some(*id),
            _ => None,
        };
        if let Some(id) = menu_id {
            self.card_hover
                .entry(id)
                .or_default()
                .retarget_mode(1.0, (now, 180.0), mode);
            self.card_menu_angle
                .entry(id)
                .or_default()
                .retarget_mode(90.0, (now, 180.0), mode);
        } else {
            self.menu.reset((0.0, 0.05), false, (now, mode));
        }
        for (&id, tween) in &mut self.card_menu_angle {
            if menu_id != Some(id) {
                tween.retarget_mode(0.0, (now, 180.0), mode);
            }
        }
        for (&id, tween) in &mut self.card_hover {
            if menu_id != Some(id) && hovered_card != Some(id) {
                tween.retarget_mode(0.0, (now, 220.0), mode);
            }
        }
    }

    pub(super) fn active(&self) -> bool {
        self.search_glow.running
            || self.buttons.moving()
            || self.menu.active()
            || self.categories.active()
            || self.card_hover.values().any(|tween| tween.running)
            || self.card_press.values().any(|tween| tween.running)
            || self.card_select.values().any(|tween| tween.running)
            || self.card_menu_angle.values().any(|tween| tween.running)
            || self.control_hover.values().any(|tween| tween.running)
            || self.control_press.values().any(|tween| tween.running)
    }

    pub(super) fn step(&mut self, now: f64, mode: MotionMode) -> bool {
        let mut changed =
            self.search_glow.step(now) | self.menu.step(now, mode) | self.categories.step(now);
        for tween in self
            .card_hover
            .values_mut()
            .chain(self.card_press.values_mut())
            .chain(self.card_select.values_mut())
            .chain(self.card_menu_angle.values_mut())
            .chain(self.control_hover.values_mut())
            .chain(self.control_press.values_mut())
        {
            changed |= tween.step(now);
        }
        changed |= self.buttons.moving();
        self.buttons.step(now, mode == MotionMode::Reduced);
        self.prune();
        changed
    }

    fn prune(&mut self) {
        let keep = |tween: &Tween| tween.running || tween.value > f64::EPSILON;
        self.card_hover.retain(|_, tween| keep(tween));
        self.card_press.retain(|_, tween| keep(tween));
        self.card_select.retain(|_, tween| keep(tween));
        self.card_menu_angle.retain(|_, tween| keep(tween));
        self.control_hover.retain(|_, tween| keep(tween));
        self.control_press.retain(|_, tween| keep(tween));
    }

    pub(super) fn sync_search(&mut self, search: bool, now: f64, mode: MotionMode) {
        let target = if search {
            1.0
        } else if self.hover == Hit::Search {
            0.55
        } else {
            0.0
        };
        self.search_glow.retarget_mode(target, (now, 160.0), mode);
    }

    pub(super) fn sync_selection(
        &mut self,
        selected: &HashSet<EntryId>,
        now: f64,
        mode: MotionMode,
    ) {
        for (&id, tween) in &mut self.card_select {
            if !selected.contains(&id) {
                tween.retarget_mode(0.0, (now, 220.0), mode);
            }
        }
        for &id in selected {
            self.card_select
                .entry(id)
                .or_default()
                .retarget_mode(1.0, (now, 180.0), mode);
        }
    }

    pub(super) fn release_press(&mut self, now: f64, mode: MotionMode) -> bool {
        let Some(prev) = self.pressed.take() else {
            return false;
        };
        if let Hit::Card(id) = prev {
            self.card_press
                .entry(id)
                .or_default()
                .retarget_mode(0.0, (now, 180.0), mode);
        } else {
            self.control_press
                .entry(prev)
                .or_default()
                .retarget_mode(0.0, (now, 180.0), mode);
        }
        self.sync_buttons(now, mode);
        self.menu.set_pressed(false, now, mode);
        self.menu.set_submenu_pressed(false, now, mode);
        true
    }
}
