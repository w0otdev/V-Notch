use super::{
    ClipboardEntry, ClipboardKind, ClipboardSearchCard, Command, EntryId, Hit, Modifiers, Rect,
    Scroll, TextMove,
};
use std::collections::HashSet;
use vnotch_core::clipboard::selection::{
    LassoRangeInput, SelectActionInput, SelectionAction, compute_lasso_range, compute_scroll_speed,
    resolve_select_action,
};

#[derive(Default)]
struct LassoState {
    active: bool,
    swept: bool,
    origin_content_x: f64,
    origin_y: f64,
    current_x: f64,
    current_y: f64,
    baseline: HashSet<EntryId>,
    scroll_speed: f64,
    last_scroll: f64,
}

impl LassoState {
    fn step_scroll(&mut self, cards: &mut Scroll, limit: f64, now: f64) -> bool {
        if !self.active || self.scroll_speed.abs() <= f64::EPSILON {
            return false;
        }
        let dt = ((now - self.last_scroll) * 0.001).clamp(0.0, 0.05);
        self.last_scroll = now;
        let limit = limit.max(0.0);
        let prev = cards.offset;
        let next = (prev + self.scroll_speed * dt).clamp(0.0, limit);
        if (next - prev).abs() <= f64::EPSILON {
            return false;
        }
        cards.offset = next;
        cards.target = next;
        true
    }

    fn update_pointer(&mut self, pointer: (f64, f64), (offset, width): (f64, f64), now: f64) {
        self.current_x = pointer.0;
        self.current_y = pointer.1;
        let ox = self.origin_content_x - offset;
        if (pointer.0 - ox).hypot(pointer.1 - self.origin_y) >= 4.0 {
            self.swept = true;
        }
        let viewport_w = (width - 28.0).max(0.0);
        self.scroll_speed = if self.swept {
            compute_scroll_speed(pointer.0 - 14.0, viewport_w)
        } else {
            0.0
        };
        self.last_scroll = now;
    }

    fn lasso_input(
        &self,
        card_count: usize,
        offset: f64,
        [rx, ry, rw, rh]: Rect,
    ) -> LassoRangeInput {
        LassoRangeInput {
            card_count: i32::try_from(card_count).unwrap_or(0),
            ref_index: 0,
            container_width: 210.0,
            margin_left: 0.0,
            margin_right: 12.0,
            origin_x: 21.0 - offset,
            origin_y: 90.0,
            container_height: 196.0,
            scroll_offset: offset,
            rect_left: rx,
            rect_top: ry,
            rect_right: rx + rw,
            rect_bottom: ry + rh,
            row_top: 90.0,
            row_bottom: 286.0,
            swept: self.swept,
        }
    }

    fn selection_for(
        &self,
        cards: &[ClipboardSearchCard],
        offset: f64,
        width: f64,
    ) -> Option<HashSet<EntryId>> {
        let rect = self.rect(offset, width)?;
        let range = compute_lasso_range(self.lasso_input(cards.len(), offset, rect));
        let mut next = self.baseline.clone();
        if range.hits_row && range.last >= range.first {
            for idx in range.first..=range.last {
                let card = usize::try_from(idx).ok().and_then(|i| cards.get(i));
                if let Some(item) = card {
                    next.insert(item.entry.id);
                }
            }
        }
        Some(next)
    }

    fn rect(&self, scroll_offset: f64, width: f64) -> Option<Rect> {
        if !self.active || !self.swept {
            return None;
        }
        let ox = (self.origin_content_x - scroll_offset).clamp(14.0, (width - 14.0).max(14.0));
        let cx = self.current_x.clamp(14.0, (width - 14.0).max(14.0));
        let oy = self.origin_y.clamp(78.0, 294.0);
        let cy = self.current_y.clamp(78.0, 294.0);
        let left = ox.min(cx);
        let top = oy.min(cy);
        Some([
            left,
            top,
            (ox.max(cx) - left).max(1.0),
            (oy.max(cy) - top).max(1.0),
        ])
    }
}

#[derive(Default)]
pub(crate) struct CardSelection {
    ids: HashSet<EntryId>,
    lasso: LassoState,
    anchor: Option<usize>,
    held: Option<Hit>,
}

impl CardSelection {
    pub(super) fn ids(&self) -> &HashSet<EntryId> {
        &self.ids
    }

    pub(super) fn clear_ids(&mut self) {
        self.ids.clear();
    }

    pub(super) fn hold(&mut self, hit: Hit) {
        self.held = Some(hit);
    }

    pub(super) fn release(&mut self, hit: &Hit) -> Option<Hit> {
        self.held.take().filter(|held| held == hit)
    }

    pub(super) fn scrolling(&self) -> bool {
        self.lasso.scroll_speed.abs() > f64::EPSILON
    }

    pub(super) fn step_scroll(&mut self, cards: &mut Scroll, limit: f64, now: f64) -> bool {
        self.lasso.step_scroll(cards, limit, now)
    }

    pub(super) fn lasso_rect(&self, offset: f64, width: f64) -> Option<Rect> {
        self.lasso.rect(offset, width)
    }

    pub(super) fn move_lasso(
        &mut self,
        pointer: (f64, f64),
        (offset, width): (f64, f64),
        now: f64,
    ) -> Option<bool> {
        if !self.lasso.active {
            return None;
        }
        self.lasso.update_pointer(pointer, (offset, width), now);
        Some(self.lasso.swept)
    }

    pub(crate) fn contains(&self, id: &EntryId) -> bool {
        self.ids.contains(id)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn ids_mut(&mut self) -> &mut HashSet<EntryId> {
        &mut self.ids
    }

    fn selected<'a>(
        &'a self,
        cards: &'a [ClipboardSearchCard],
    ) -> impl Iterator<Item = &'a ClipboardEntry> {
        cards
            .iter()
            .map(|card| &card.entry)
            .filter(|entry| self.ids.contains(&entry.id))
    }

    pub(crate) fn has_personal(&self, cards: &[ClipboardSearchCard]) -> bool {
        self.selected(cards).any(|entry| entry.is_personal)
    }

    pub(crate) fn drag_entries(
        &self,
        cards: &[ClipboardSearchCard],
        fallback_id: EntryId,
    ) -> Vec<(EntryId, ClipboardKind)> {
        let entries: Vec<_> = self
            .selected(cards)
            .map(|entry| (entry.id, entry.kind))
            .collect();
        if !entries.is_empty() {
            return entries;
        }
        cards
            .iter()
            .find(|c| c.entry.id == fallback_id)
            .map_or_else(Vec::new, |c| vec![(c.entry.id, c.entry.kind)])
    }

    pub(super) fn is_multi_menu(&self, id: EntryId) -> bool {
        self.ids.len() > 1 && self.ids.contains(&id)
    }

    pub(super) fn menu_target_ids(
        &self,
        cards: &[ClipboardSearchCard],
        id: EntryId,
        multi: bool,
    ) -> Vec<EntryId> {
        if multi { self.ordered(cards) } else { vec![id] }
    }

    pub(super) fn menu_pin_cmd(
        &self,
        cards: &[ClipboardSearchCard],
        entry: &ClipboardEntry,
        multi: bool,
    ) -> Command {
        if !multi {
            return Command::Pin(entry.id, !entry.is_pinned);
        }
        let ids = self.ordered(cards);
        let all_pinned = self.selected(cards).all(|entry| entry.is_pinned);
        Command::PinMany(ids, !all_pinned)
    }

    pub(super) fn menu_archive_cmd(
        &self,
        cards: &[ClipboardSearchCard],
        entry: &ClipboardEntry,
        multi: bool,
    ) -> Command {
        if !multi {
            return Command::Archive(entry.id, !entry.is_archived);
        }
        let ids = self.ordered(cards);
        let all_archived = self.selected(cards).all(|entry| entry.is_archived);
        Command::ArchiveMany(ids, !all_archived)
    }

    pub(super) fn retain_cards(&mut self, cards: &[ClipboardSearchCard]) {
        self.ids
            .retain(|id| cards.iter().any(|card| card.entry.id == *id));
    }

    pub(super) fn select_all(&mut self, cards: &[ClipboardSearchCard]) {
        self.ids.clear();
        self.ids.extend(cards.iter().map(|card| card.entry.id));
    }

    pub(super) fn reset(&mut self) {
        self.ids.clear();
        self.anchor = None;
        self.clear_held();
    }

    pub(crate) fn lasso_active(&self) -> bool {
        self.lasso.active
    }

    pub(super) fn begin_lasso(
        &mut self,
        (pointer, mods): ((f64, f64), Modifiers),
        offset: f64,
        now: f64,
    ) {
        self.clear_held();
        let baseline = if mods.control || mods.shift {
            self.ids.clone()
        } else {
            HashSet::new()
        };
        self.lasso = LassoState {
            active: true,
            swept: false,
            origin_content_x: pointer.0 + offset,
            origin_y: pointer.1,
            current_x: pointer.0,
            current_y: pointer.1,
            baseline,
            scroll_speed: 0.0,
            last_scroll: now,
        };
    }

    pub(super) fn apply_lasso(
        &mut self,
        cards: &[ClipboardSearchCard],
        offset: f64,
        width: f64,
    ) -> bool {
        let Some(next) = self.lasso.selection_for(cards, offset, width) else {
            return false;
        };
        self.ids = next;
        true
    }

    pub(crate) fn finish_lasso(&mut self) -> bool {
        let swept = self.lasso.active && self.lasso.swept;
        self.lasso = LassoState::default();
        swept
    }

    pub(super) fn cancel_lasso(&mut self) -> bool {
        if !self.lasso.active {
            return false;
        }
        self.ids = std::mem::take(&mut self.lasso.baseline);
        self.lasso = LassoState::default();
        true
    }

    pub(crate) fn clear_held(&mut self) {
        self.held = None;
    }

    pub(super) fn select(&mut self, cards: &[ClipboardSearchCard], id: EntryId, keys: Modifiers) {
        let Some(index) = cards.iter().position(|c| c.entry.id == id) else {
            return;
        };
        let prev_selected_len = self.ids.len();
        let input = SelectActionInput {
            shift: keys.shift,
            control: keys.control,
            has_anchor: self.anchor.is_some(),
            anchor_index: self
                .anchor
                .and_then(|i| i32::try_from(i).ok())
                .unwrap_or(-1),
            item_index: i32::try_from(index).unwrap_or(-1),
            already_in_targets: self.ids.contains(&id),
        };
        let action = resolve_select_action(input);
        if !keys.shift {
            self.anchor = Some(index);
        }
        self.apply_selection(cards, (id, keys), action);
        if !keys.control && !keys.shift && prev_selected_len <= 1 && self.ids.len() == 1 {
            self.held = Some(Hit::Card(id));
        }
    }

    fn apply_selection(
        &mut self,
        cards: &[ClipboardSearchCard],
        (id, keys): (EntryId, Modifiers),
        action: vnotch_core::clipboard::selection::SelectActionResult,
    ) {
        match action.action {
            SelectionAction::NoOp => {}
            SelectionAction::IncludeRange => {
                if !keys.control {
                    self.ids.clear();
                }
                for i in action.start..=action.end {
                    if let Ok(i) = usize::try_from(i)
                        && let Some(card) = cards.get(i)
                    {
                        self.ids.insert(card.entry.id);
                    }
                }
            }
            SelectionAction::ToggleSingle => {
                if !self.ids.remove(&id) {
                    self.ids.insert(id);
                }
            }
            SelectionAction::ReplaceSingle => {
                self.ids.clear();
                self.ids.insert(id);
            }
        }
    }

    pub(super) fn ordered(&self, cards: &[ClipboardSearchCard]) -> Vec<EntryId> {
        self.selected(cards).map(|entry| entry.id).collect()
    }

    pub(super) fn navigate(
        &mut self,
        cards: &[ClipboardSearchCard],
        dir: TextMove,
        shift: bool,
    ) -> usize {
        let len = cards.len();
        let cur = self
            .anchor
            .or_else(|| cards.iter().position(|c| self.ids.contains(&c.entry.id)))
            .unwrap_or(0)
            .min(len - 1);
        let next = match dir {
            TextMove::Left => cur.saturating_sub(1),
            TextMove::Right => (cur + 1).min(len - 1),
            TextMove::Home => 0,
            TextMove::End => len - 1,
        };
        self.apply_card_nav_selection(cards, (cur, next), shift);
        next
    }

    fn apply_card_nav_selection(
        &mut self,
        cards: &[ClipboardSearchCard],
        (cur, next): (usize, usize),
        shift: bool,
    ) {
        if shift {
            let anchor = self.anchor.unwrap_or(cur);
            self.anchor = Some(anchor);
            self.ids.clear();
            let lo = anchor.min(next);
            let hi = anchor.max(next);
            for card in &cards[lo..=hi] {
                self.ids.insert(card.entry.id);
            }
        } else {
            self.anchor = Some(next);
            self.ids.clear();
            self.ids.insert(cards[next].entry.id);
        }
    }

    pub(super) fn toggle_focused(&mut self, cards: &[ClipboardSearchCard]) {
        let idx = self.anchor.unwrap_or(0).min(cards.len() - 1);
        let id = cards[idx].entry.id;
        if !self.ids.remove(&id) {
            self.ids.insert(id);
        }
        self.anchor = Some(idx);
    }
}
