use super::Hit;
use super::selection::CardSelection;
use crate::canvas::layout_count;
use crate::tray_dust::Mask;
use crate::tray_store::{Command, Snapshot};
use std::collections::HashMap;
use vnotch_core::clipboard::{ClipboardEntry, EntryId};

pub const MENU_ROW_H: f64 = 28.0;
pub const MENU_SEP_H: f64 = 9.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuRow {
    Action(Hit),
    Separator,
}

pub(crate) struct CardMenu<'a> {
    pub(crate) entry: Option<&'a ClipboardEntry>,
    data: &'a Snapshot,
    width: f64,
    pub(super) multi: bool,
    masked: bool,
}

impl<'a> CardMenu<'a> {
    pub(super) fn new(
        id: EntryId,
        (data, selection, masks): (&'a Snapshot, &CardSelection, &HashMap<EntryId, Mask>),
        width: f64,
    ) -> Self {
        Self {
            entry: data.entry(id),
            data,
            width,
            multi: selection.is_multi_menu(id),
            masked: masks.contains_key(&id),
        }
    }

    pub(super) fn command(&self, selection: &CardSelection, hit: Hit) -> Option<Command> {
        let entry = self.entry?;
        let cards = &self.data.page.cards;
        match hit {
            Hit::Copy => Some(Command::Copy(
                selection.menu_target_ids(cards, entry.id, self.multi),
            )),
            Hit::Pin => Some(selection.menu_pin_cmd(cards, entry, self.multi)),
            Hit::Archive => Some(selection.menu_archive_cmd(cards, entry, self.multi)),
            Hit::Assign(label) => {
                let assigned = entry
                    .groups
                    .iter()
                    .any(|item| item.eq_ignore_ascii_case(&label));
                Some(Command::ToggleGroup(entry.id, label, !assigned))
            }
            _ => None,
        }
    }

    fn rows(&self) -> Vec<MenuRow> {
        let Some(entry) = self.entry else {
            return Vec::new();
        };
        if self.multi {
            return vec![
                MenuRow::Action(Hit::Copy),
                MenuRow::Action(Hit::Pin),
                MenuRow::Separator,
                MenuRow::Action(Hit::Archive),
                MenuRow::Action(Hit::Delete),
            ];
        }
        let mut rows = vec![
            MenuRow::Action(Hit::Copy),
            MenuRow::Action(Hit::Pin),
            MenuRow::Action(Hit::Details),
        ];
        if self.masked {
            rows.push(MenuRow::Action(Hit::Reveal(entry.id)));
        }
        rows.extend([
            MenuRow::Separator,
            MenuRow::Action(Hit::Groups),
            MenuRow::Action(Hit::MovePersonal),
            MenuRow::Action(Hit::Archive),
            MenuRow::Separator,
            MenuRow::Action(Hit::Delete),
        ]);
        rows
    }

    pub(crate) fn layout(&self) -> Vec<(MenuRow, f64, f64)> {
        let mut y = 0.0;
        self.rows()
            .into_iter()
            .map(|row| {
                let h = match row {
                    MenuRow::Action(_) => MENU_ROW_H,
                    MenuRow::Separator => MENU_SEP_H,
                };
                let top = y;
                y += h;
                (row, top, h)
            })
            .collect()
    }

    pub(super) fn action_hits(&self) -> Vec<Hit> {
        self.rows()
            .into_iter()
            .filter_map(|row| match row {
                MenuRow::Action(hit) => Some(hit),
                MenuRow::Separator => None,
            })
            .collect()
    }

    pub(super) fn cycle_hit(&self, current: &Hit, (submenu, up): (bool, bool)) -> Option<Hit> {
        let hits = if submenu {
            self.group_items()
                .into_iter()
                .map(|(id, ..)| Hit::Assign(id))
                .collect()
        } else {
            self.action_hits()
        };
        if hits.is_empty() {
            return None;
        }
        let idx = hits.iter().position(|item| item == current);
        let next = match (idx, up) {
            (Some(0) | None, true) => hits.len() - 1,
            (Some(i), true) => i - 1,
            (Some(i), false) => (i + 1) % hits.len(),
            (None, false) => 0,
        };
        Some(hits[next].clone())
    }

    pub(super) fn row_rect(&self, hit: &Hit) -> Option<(f64, f64, bool)> {
        self.layout()
            .into_iter()
            .find_map(|(row, top, h)| match row {
                MenuRow::Action(ref action) if action == hit => Some((top, h, *hit == Hit::Delete)),
                _ => None,
            })
    }

    pub(crate) fn bounds(
        &self,
        (x, y): (f64, f64),
        layout: &[(MenuRow, f64, f64)],
    ) -> (f64, f64, f64) {
        let height = layout.last().map_or(180.0, |(_, top, h)| 10.0 + (top + h));
        let left = x.clamp(15.0, (self.width - 215.0).max(15.0));
        let top = y.clamp(6.0, (262.0 - height).max(6.0));
        (left, top, height)
    }

    pub(super) fn anchor(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let (left, top, height) = self.bounds((x, y), &self.layout());
        (
            ((x - left) / 200.0).clamp(0.0, 1.0),
            ((y - top) / height.max(1.0)).clamp(0.0, 1.0),
        )
    }

    pub(super) fn group_items(&self) -> Vec<(String, String, bool)> {
        self.entry
            .map_or_else(Vec::new, |entry| self.data.menu_group_items(entry))
    }

    pub(super) fn submenu_anchor(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let menu_left = x.clamp(15.0, (self.width - 215.0).max(15.0));
        let ax = if menu_left + 204.0 + 166.0 <= self.width - 8.0 {
            0.0
        } else {
            1.0
        };
        let ay = self.row_rect(&Hit::Groups).map_or(0.15, |(t, h, _)| {
            let count = self.group_items().len().max(1);
            let row_h = (232.0 / layout_count(count)).min(26.0);
            let sub_h = (10.0 + row_h * layout_count(count)).max(1.0);
            let menu_top = y.clamp(6.0, (262.0 - sub_h).max(6.0));
            ((y + 5.0 + t + h * 0.5 - menu_top) / sub_h).clamp(0.0, 1.0)
        });
        (ax, ay)
    }

    pub(super) fn submenu_row_rect(&self, hit: &Hit) -> Option<(f64, f64)> {
        let Hit::Assign(label_id) = hit else {
            return None;
        };
        let items = self.group_items();
        let row_h = (232.0 / layout_count(items.len().max(1))).min(26.0);
        items
            .iter()
            .position(|(item_id, ..)| item_id == label_id)
            .map(|idx| (row_h * layout_count(idx), row_h))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuNavKey {
    Up,
    Down,
    Left,
    Right,
    Enter,
}
