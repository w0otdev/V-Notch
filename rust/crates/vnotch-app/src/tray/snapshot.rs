use crate::tray_dust::Mask;
use crate::tray_store::Snapshot;
use std::collections::{HashMap, HashSet};
use vnotch_core::clipboard::tray_ui::resolve_category_move;
use vnotch_core::clipboard::{ClipboardEntry, ClipboardSearchCard, EntryId, categories};

impl Snapshot {
    pub(super) fn visible_cards(
        &self,
        (offset, width): (f64, f64),
    ) -> impl Iterator<Item = (&ClipboardSearchCard, f64)> {
        let mut x = 21.0 - offset;
        self.page
            .cards
            .iter()
            .map(move |card| {
                let left = x;
                x += 222.0;
                (card, left)
            })
            .take_while(move |(_, left)| *left < width - 14.0)
            .filter(|(_, left)| *left + 210.0 > 14.0)
    }

    pub(super) fn sync_masks(
        &self,
        masks: &mut HashMap<EntryId, Mask>,
        viewport: (f64, f64),
        (now, reduced): (f64, bool),
    ) -> crate::Result<bool> {
        if masks.is_empty()
            && !self
                .visible_cards(viewport)
                .any(|(card, _)| card.entry.is_sensitive)
        {
            return Ok(false);
        }
        let visible = self
            .visible_cards(viewport)
            .filter_map(|(card, _)| {
                let entry = &card.entry;
                (entry.is_sensitive && (!entry.is_personal || self.unlocked)).then_some((
                    entry.id,
                    entry.byte_size,
                    entry.kind,
                ))
            })
            .collect::<Vec<_>>();
        let mut changed = masks.len() != visible.len();
        masks.retain(|id, _| visible.iter().any(|(key, ..)| key == id));
        for (id, bytes, kind) in visible {
            if let std::collections::hash_map::Entry::Vacant(slot) = masks.entry(id) {
                slot.insert(Mask::new(bytes, kind, now, reduced)?);
                changed = true;
            }
        }
        for mask in masks.values_mut() {
            changed |= mask.advance(now, reduced)?;
        }
        Ok(changed)
    }

    pub(super) fn retain_masks(
        &self,
        masks: &mut HashMap<EntryId, Mask>,
        old_cards: &[ClipboardSearchCard],
    ) {
        masks.retain(|id, _| {
            self.page.cards.iter().any(|new| {
                new.entry.id == *id
                    && (!new.entry.is_personal || self.unlocked)
                    && old_cards.iter().any(|old| old.entry == new.entry)
            })
        });
    }

    pub(super) fn entry(&self, id: EntryId) -> Option<&ClipboardEntry> {
        self.page
            .cards
            .iter()
            .find(|card| card.entry.id == id)
            .map(|card| &card.entry)
    }

    pub(super) fn append_page(&mut self, page: vnotch_core::clipboard::ClipboardSearchPage) {
        let existing: HashSet<EntryId> = self.page.cards.iter().map(|card| card.entry.id).collect();
        for card in page.cards {
            if !existing.contains(&card.entry.id) {
                self.page.cards.push(card);
            }
        }
        self.page.has_more = page.has_more;
        self.page.next_offset = page.next_offset;
    }

    pub(crate) fn count_label(&self, name: &str) -> String {
        let count = self
            .page
            .category_counts
            .iter()
            .find(|(key, _)| key == name)
            .map_or(0, |pair| pair.1);
        if count > 99 {
            "99+".into()
        } else {
            count.to_string()
        }
    }

    pub(crate) fn category_order(&self) -> Vec<String> {
        categories::order(&self.order, &self.labels)
    }

    pub(super) fn apply_optimistic_category_order(
        &mut self,
        id: &str,
        before_id: Option<&str>,
    ) -> bool {
        let mut order = self.category_order();
        let Some(src_idx) = order.iter().position(|item| item == id) else {
            return false;
        };
        let count = i32::try_from(order.len()).unwrap_or(i32::MAX);
        let src_i = i32::try_from(src_idx).unwrap_or(-1);
        let before_i = before_id.map_or(-1, |target| {
            order
                .iter()
                .position(|item| item == target)
                .and_then(|idx| i32::try_from(idx).ok())
                .unwrap_or(count)
        });
        let (dest_i, changed) = resolve_category_move(count, src_i, before_i);
        if !changed {
            return false;
        }
        let moved = order.remove(src_idx);
        let dest = usize::try_from(dest_i)
            .unwrap_or(order.len())
            .min(order.len());
        order.insert(dest, moved);
        self.order = order;
        true
    }

    pub(crate) fn menu_group_items(&self, entry: &ClipboardEntry) -> Vec<(String, String, bool)> {
        categories::labels(&self.labels)
            .into_iter()
            .filter(|label| !label.id.eq_ignore_ascii_case("Personal"))
            .map(|label| {
                let assigned = entry
                    .groups
                    .iter()
                    .any(|item| item.eq_ignore_ascii_case(&label.id));
                (label.id, label.name, assigned)
            })
            .collect()
    }
}
