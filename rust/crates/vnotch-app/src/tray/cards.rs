use super::effects::eval_copied_pose;
use super::selection::CardSelection;
use super::{
    CardAnimPose, CardMenu, CopiedPose, Hit, Modifiers, MotionMode, Overlay, Scroll, ScrollAxis,
    TextMove, TrayFx, TrayMotion,
};
use crate::canvas::Rect;
use crate::tray_dust::Mask;
use crate::tray_store::Snapshot;
use std::collections::HashMap;
use vnotch_core::clipboard::{ClipboardSearchCard, EntryId};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CardPose {
    pub hover: f64,
    pub press: f64,
    pub select: f64,
    pub menu_angle: f64,
}

#[derive(Clone, Copy)]
pub(crate) struct CardViewport<'a> {
    pub(super) fx: &'a TrayFx,
    pub(super) motion: &'a TrayMotion,
    pub(super) reduced: bool,
    pub(super) width: f64,
    pub(super) offset: f64,
    pub(super) data: &'a Snapshot,
    pub(super) selection: &'a CardSelection,
    pub(super) masks: &'a HashMap<EntryId, Mask>,
}

impl<'a> CardViewport<'a> {
    pub(super) fn menu_left(self, id: EntryId) -> f64 {
        self.visible_cards()
            .find(|(card, _)| card.entry.id == id)
            .map_or(15.0, |(_, x)| x + 10.0)
    }

    pub(super) fn wheel_axis(&self, y: f64, category_width: f64) -> (ScrollAxis, f64) {
        if y < 76.0 {
            (
                ScrollAxis::Category,
                (category_width - self.width + 40.0).max(0.0),
            )
        } else {
            (ScrollAxis::Cards, self.card_limit().max(0.0))
        }
    }

    pub fn card_anim_pose(&self, id: EntryId) -> CardAnimPose {
        self.fx.lifecycle.pose(id, self.reduced)
    }

    pub fn copied_pose(&self, id: EntryId, now: f64) -> Option<CopiedPose> {
        let &start = self.fx.copied_cards.get(&id)?;
        eval_copied_pose(now - start, self.reduced)
    }

    pub fn card_pose(&self, id: EntryId) -> CardPose {
        self.motion.card_pose(id, self.selection.contains(&id))
    }

    pub fn visible_cards(self) -> impl Iterator<Item = (&'a ClipboardSearchCard, f64)> {
        self.data.visible_cards((self.offset, self.width))
    }

    pub(super) fn card_limit(&self) -> f64 {
        Scroll::card_limit(self.data.page.cards.len(), self.width)
    }

    pub fn lasso_rect(&self) -> Option<Rect> {
        self.selection.lasso_rect(self.offset, self.width)
    }

    pub fn mask_fade(&self, id: EntryId) -> f64 {
        self.masks
            .get(&id)
            .filter(|mask| mask.revealed())
            .map_or(0.0, Mask::fade)
    }

    pub(crate) fn card_menu(&self, id: EntryId) -> CardMenu<'a> {
        CardMenu::new(id, (self.data, self.selection, self.masks), self.width)
    }
}

pub(crate) struct CardInput<'a> {
    pub(super) cards: &'a [ClipboardSearchCard],
    pub(super) selection: &'a mut CardSelection,
    pub(super) scroll: &'a mut Scroll,
    pub(super) motion: &'a mut TrayMotion,
    pub(super) overlay: &'a Overlay,
    pub(super) search: bool,
    pub(super) width: f64,
    pub(super) motion_mode: MotionMode,
}

impl CardInput<'_> {
    pub(super) fn press(&mut self, hit: Hit, keys: Modifiers) {
        match hit {
            Hit::Card(id) => self.selection.select(self.cards, id, keys),
            Hit::CardCopy(_) | Hit::CardPin(_) | Hit::CardMenu(_) => self.selection.hold(hit),
            Hit::SelectAll => self.selection.select_all(self.cards),
            Hit::Background => self.selection.clear_ids(),
            _ => {}
        }
    }

    fn can_navigate(&self) -> bool {
        matches!(self.overlay, Overlay::None) && !self.search && !self.cards.is_empty()
    }

    pub(super) fn sync_selection(&mut self, now: f64) {
        self.motion
            .sync_selection(self.selection.ids(), now, self.motion_mode);
    }

    pub(super) fn step_lasso(&mut self, limit: f64, now: f64) -> bool {
        if !self.selection.step_scroll(self.scroll, limit, now) {
            return false;
        }
        self.apply_lasso_selection(now);
        true
    }

    pub(crate) fn begin_lasso(&mut self, pointer: (f64, f64), mods: Modifiers, now: f64) {
        self.selection
            .begin_lasso((pointer, mods), self.scroll.offset, now);
    }

    pub(crate) fn update_lasso(&mut self, pointer: (f64, f64), now: f64) -> bool {
        let Some(swept) = self
            .selection
            .move_lasso(pointer, (self.scroll.offset, self.width), now)
        else {
            return false;
        };
        self.apply_lasso_selection(now);
        swept
    }

    pub(crate) fn cancel_lasso(&mut self, now: f64) -> bool {
        if !self.selection.cancel_lasso() {
            return false;
        }
        self.sync_selection(now);
        true
    }

    fn apply_lasso_selection(&mut self, now: f64) {
        if self
            .selection
            .apply_lasso(self.cards, self.scroll.offset, self.width)
        {
            self.sync_selection(now);
        }
    }

    pub(crate) fn navigate_cards(&mut self, dir: TextMove, shift: bool, now: f64) -> bool {
        if !self.can_navigate() {
            return false;
        }
        let next = self.selection.navigate(self.cards, dir, shift);
        self.sync_selection(now);
        self.scroll.ensure_card_visible(
            next,
            (self.width, Scroll::card_limit(self.cards.len(), self.width)),
            (now, self.motion_mode == MotionMode::Reduced),
        );
        true
    }

    pub(crate) fn toggle_focused_card(&mut self, now: f64) -> bool {
        if !self.can_navigate() {
            return false;
        }
        self.selection.toggle_focused(self.cards);
        self.sync_selection(now);
        true
    }

    pub(crate) fn begin_press(&mut self, hit: &Hit, now: f64) {
        self.motion
            .begin_press(hit, (now, self.motion_mode), self.overlay);
    }

    pub(crate) fn end_press(&mut self, now: f64) -> bool {
        self.motion.release_press(now, self.motion_mode)
    }
}
