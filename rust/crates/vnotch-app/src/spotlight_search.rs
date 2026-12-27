//! Publication and selection rules from `SpotlightViewModel`.
use crate::canvas::layout_count;
use crate::motion::{exponential, mix, progress};
use std::sync::Arc;
use vnotch_core::spotlight::{
    SearchCompleteness, SpotlightResultKind as Kind, SpotlightSearchItem as Item,
};
use vnotch_rust::events::{SharedSlice, SharedStr, share_slice, share_str};

pub const LIMIT: usize = 10;
pub const ROW: f64 = 58.;
pub const VIEWPORT: f64 = 440.;

#[cfg(test)]
mod tests {
    use super::*;
    fn rows(ids: &[&str]) -> Vec<Item> {
        ids.iter()
            .map(|&s| Item::new(s, Kind::Application, s, s))
            .collect()
    }
    #[test]
    fn only_explicit_selection_survives_reranking() {
        let mut s = Search::default();
        let g = s.begin("a".into(), 0.);
        s.publish((g, rows(&["a", "b"])), None, 0.);
        s.publish((g, rows(&["b", "a"])), None, 1.);
        assert_eq!(s.current().unwrap().id, "b");
        s.navigate(1, 2.);
        s.publish(
            (g, rows(&["a", "b"])),
            Some(SearchCompleteness::Complete),
            3.,
        );
        assert_eq!(s.current().unwrap().id, "a");
    }
    #[test]
    fn explicit_choice_tracks_the_id_then_clamps_across_edits() {
        let mut s = Search::default();
        let first = s.begin("f".into(), 0.);
        s.publish(
            (first, rows(&["one", "two", "three"])),
            Some(SearchCompleteness::Complete),
            1.,
        );
        s.select(2, true, 10.);
        let second = s.begin("fi".into(), 20.);
        assert!(s.current().is_none());
        s.publish(
            (second, rows(&["x", "y"])),
            Some(SearchCompleteness::Partial),
            21.,
        );
        assert_eq!(s.current().unwrap().id, "y");
        let third = s.begin("fix".into(), 30.);
        s.publish(
            (third, rows(&["y", "z"])),
            Some(SearchCompleteness::Complete),
            31.,
        );
        assert_eq!(s.current().unwrap().id, "y");
    }
    #[test]
    fn delayed_results_cannot_launch_after_retype_or_close() {
        let mut s = Search::default();
        let old = s.begin("a".into(), 0.);
        s.pending = true;
        let current = s.begin("abc".into(), 10.);
        assert!(!s.publish(
            (old, rows(&["old"])),
            Some(SearchCompleteness::Complete),
            11.
        ));
        assert!(!s.pending);
        assert_eq!(s.status(259.), None);
        assert_eq!(s.status(260.), Some("spotlight.searching"));
        s.cancel();
        assert!(!s.publish(
            (current, rows(&["new"])),
            Some(SearchCompleteness::Complete),
            270.
        ));
        assert!(s.rows.is_empty());
    }
    #[test]
    fn typing_the_same_query_again_does_not_reactivate_old_rows() {
        let mut search = Search::default();
        let first = search.begin("app".into(), 0.);
        search.publish(
            (first, rows(&["old"])),
            Some(SearchCompleteness::Complete),
            1.,
        );
        search.begin("apps".into(), 2.);
        let last = search.begin("app".into(), 3.);
        search.select(0, true, 4.);
        assert!(search.current().is_none());
        search.publish(
            (last, rows(&["new"])),
            Some(SearchCompleteness::Complete),
            5.,
        );
        assert_eq!(search.current().unwrap().id, "new");
    }
    #[test]
    fn retained_rows_are_inert_until_the_first_response() {
        let mut s = Search::default();
        let g = s.begin("x".into(), 0.);
        s.publish((g, rows(&["x"])), Some(SearchCompleteness::Complete), 1.);
        let g = s.begin("y".into(), 20.);
        s.navigate(1, 21.);
        assert!(s.current().is_none());
        s.publish((g, vec![]), None, 30.);
        assert_eq!(s.status(40.), None);
        s.publish((g, vec![]), Some(SearchCompleteness::Unavailable), 80.);
        assert_eq!(s.status(80.), Some("spotlight.unavailable"));
    }
    #[test]
    fn action_shortcuts_respect_launcher_capabilities() {
        assert_eq!(Action::Elevate.for_target(1), Action::Open);
        assert_eq!(Action::Elevate.for_target(5), Action::Elevate);
        assert_eq!(Action::Reveal.for_target(1), Action::Reveal);
        let calc = Item::new("calc", Kind::Calculation, "2+2", "4");
        assert_eq!(actions(&calc), [Action::Copy, Action::Preferences]);
    }
    #[test]
    fn wrap_and_clamp_pages() {
        let mut s = Search::default();
        let g = s.begin("a".into(), 0.);
        s.publish(
            (
                g,
                rows(&["1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11"]),
            ),
            Some(SearchCompleteness::Complete),
            1.,
        );
        s.navigate(-1, 2.);
        assert_eq!((s.selected, s.scroll), (Some(9), 138.));
        assert_eq!(s.glide(2.), 9. * ROW);
        assert_eq!(s.fade_at, Some(2.));
        s.navigate(4, 3.);
        assert_eq!(s.selected, Some(9));
        s.navigate(1, 4.);
        assert_eq!((s.selected, s.scroll), (Some(0), 0.));
        assert_eq!(s.glide(4.), 0.);
    }
    #[test]
    fn collapse_snapshot_and_selection_fade_out_record_outgoing_state() {
        let mut s = Search::default();
        let g = s.begin("calc".into(), 0.);
        s.publish(
            (g, rows(&["a", "b"])),
            Some(SearchCompleteness::Complete),
            10.,
        );
        s.select(1, true, 20.);
        let snap = s.snapshot(30., false).unwrap();
        assert_eq!(snap.rows.len(), 2);
        assert_eq!(snap.selected, Some(1));
        let shared_rows = s.rows_snapshot();
        assert_eq!(snap.rows.as_ptr(), shared_rows.as_ptr());
        assert_eq!(snap.published.as_ptr(), s.published_shared().as_ptr());
        let cloned = snap.clone();
        assert_eq!(cloned.rows.as_ptr(), snap.rows.as_ptr());
        assert_eq!(cloned.published.as_ptr(), snap.published.as_ptr());
        let g2 = s.begin(String::new(), 40.);
        s.publish((g2, vec![]), Some(SearchCompleteness::Complete), 40.);
        assert!(s.selected.is_none());
        let (y, at) = s.glide_fade_out.unwrap();
        assert_eq!(at, 40.);
        assert!(y >= 0.);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    Elevate,
    Reveal,
    Copy,
    Pin,
    Alias,
    Exclude,
    Preferences,
}

impl Action {
    pub fn for_target(self, flags: u32) -> Self {
        if self == Self::Elevate && flags & 4 == 0 {
            Self::Open
        } else {
            self
        }
    }
}
pub fn capabilities(item: &Item) -> u32 {
    let mut flags = 0;
    if let Ok(len) = u32::try_from(item.target.len()) {
        vnotch_rust::vn_launcher_capabilities(
            item.target.as_ptr(),
            len,
            item.kind as i32,
            &raw mut flags,
        );
    }
    flags
}

pub fn actions(item: &Item) -> Vec<Action> {
    use Action::{Alias, Copy, Elevate, Exclude, Open, Pin, Preferences, Reveal};
    if item.kind == Kind::Calculation {
        return vec![Copy, Preferences];
    }
    let mut actions = vec![Open];
    let flags = capabilities(item);
    for (flag, action) in [(4, Elevate), (2, Reveal), (8, Copy)] {
        if flags & flag != 0 {
            actions.push(action);
        }
    }
    match item.kind {
        Kind::Application => actions.extend([Pin, Alias]),
        Kind::File | Kind::Folder => actions.push(Exclude),
        _ => {}
    }
    actions.push(Preferences);
    actions
}

#[derive(Clone)]
pub struct CollapseSnapshot {
    pub started: f64,
    pub rows: SharedSlice<Item>,
    pub scroll: f64,
    pub selected: Option<usize>,
    pub status: Option<&'static str>,
    pub partial: bool,
    pub published: SharedStr,
}

pub struct Search {
    pub generation: u64,
    pub query: String,
    pub published: String,
    published_shared: SharedStr,
    published_generation: Option<u64>,
    pub rows: Vec<Item>,
    rows_shared: Option<SharedSlice<Item>>,
    pub selected: Option<usize>,
    pub scroll: f64,
    pub pending: bool,
    pub searching: bool,
    pub grace: f64,
    pub completeness: Option<SearchCompleteness>,
    explicit: bool,
    glide_from: f64,
    pub glide_at: f64,
    pub fade_at: Option<f64>,
    pub glide_fade_out: Option<(f64, f64)>,
}

impl Default for Search {
    fn default() -> Self {
        Self {
            generation: 0,
            query: String::new(),
            published: String::new(),
            published_shared: share_str(""),
            published_generation: None,
            rows: Vec::new(),
            rows_shared: None,
            selected: None,
            scroll: 0.0,
            pending: false,
            searching: false,
            grace: 0.0,
            completeness: None,
            explicit: false,
            glide_from: 0.0,
            glide_at: 0.0,
            fade_at: None,
            glide_fade_out: None,
        }
    }
}

impl Search {
    pub fn rows_snapshot(&self) -> SharedSlice<Item> {
        if let Some(cached) = &self.rows_shared
            && cached.len() == self.rows.len()
            && cached
                .iter()
                .zip(&self.rows)
                .all(|(a, b)| a.id == b.id && a.is_pinned == b.is_pinned)
        {
            return Arc::clone(cached);
        }
        share_slice(self.rows.clone())
    }

    pub fn published_shared(&self) -> SharedStr {
        if *self.published_shared == self.published {
            Arc::clone(&self.published_shared)
        } else {
            share_str(self.published.as_str())
        }
    }

    pub fn snapshot(&self, now: f64, partial: bool) -> Option<CollapseSnapshot> {
        let status = self.status(now);
        if self.rows.is_empty() && status.is_none() {
            return None;
        }
        Some(CollapseSnapshot {
            started: now,
            rows: self.rows_snapshot(),
            scroll: self.scroll,
            selected: self.selected,
            status,
            partial,
            published: self.published_shared(),
        })
    }
    pub fn reset(&mut self, query: String) {
        *self = Self {
            generation: self.generation,
            query,
            ..Self::default()
        };
    }
    pub fn remove_target(&mut self, target: &str, now: f64) {
        let Some(pos) = self
            .rows
            .iter()
            .position(|row| row.target.eq_ignore_ascii_case(target))
        else {
            return;
        };
        let prev_y = self.selected.map(|_| self.glide(now));
        self.rows.remove(pos);
        self.rows_shared = Some(share_slice(self.rows.clone()));
        if self.rows.is_empty() {
            if let Some(y) = prev_y {
                self.glide_fade_out = Some((y, now));
            }
            self.selected = None;
            self.explicit = false;
            self.scroll = 0.;
        } else {
            let next = self
                .selected
                .unwrap_or(0)
                .min(self.rows.len().saturating_sub(1));
            self.select(next, self.explicit, now);
        }
    }
    pub fn cancel(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.searching = false;
        self.pending = false;
    }
    pub fn begin(&mut self, query: String, now: f64) -> u64 {
        self.cancel();
        // TextBox updates Query before SearchAsync. Retain the explicit choice
        // for Publish, but current() requires a fresh publication to act on it.
        self.query = query;
        self.searching = !self.query.trim().is_empty();
        self.completeness = None;
        self.grace = now + 250.;
        self.generation
    }
    pub fn ready(&self) -> bool {
        self.published_generation == Some(self.generation)
    }
    pub fn current(&self) -> Option<&Item> {
        if !self.ready() {
            return None;
        }
        self.rows.get(self.selected?)
    }
    pub fn status(&self, now: f64) -> Option<&'static str> {
        if !self.rows.is_empty() || self.query.trim().is_empty() {
            return None;
        }
        if self.searching {
            return (now >= self.grace).then_some("spotlight.searching");
        }
        self.completeness.map(|c| match c {
            SearchCompleteness::Partial => "spotlight.partial",
            SearchCompleteness::Unavailable => "spotlight.unavailable",
            SearchCompleteness::Complete => "spotlight.noResults",
        })
    }
    fn preserved_index(&self, rows: &[Item]) -> usize {
        if !self.explicit {
            return 0;
        }
        self.selected
            .and_then(|i| self.rows.get(i))
            .and_then(|old| rows.iter().position(|r| r.id == old.id))
            .unwrap_or(self.selected.unwrap_or(0))
            .min(rows.len().saturating_sub(1))
    }

    pub fn publish(
        &mut self,
        (g, mut rows): (u64, Vec<Item>),
        completion: Option<SearchCompleteness>,
        now: f64,
    ) -> bool {
        if g != self.generation || self.completeness.is_some() {
            return false;
        }
        rows.truncate(LIMIT);
        if rows.is_empty() && !self.rows.is_empty() {
            self.grace = now + 250.;
        }
        let index = self.preserved_index(&rows);
        let prev_y = self.selected.map(|_| self.glide(now));
        self.rows_shared = Some(share_slice(rows.clone()));
        self.rows = rows;
        self.published_generation = Some(g);
        if self.published != self.query {
            self.published.clone_from(&self.query);
            self.published_shared = share_str(self.published.as_str());
        }
        if let Some(status) = completion {
            self.searching = false;
            self.completeness = Some(status);
        }
        if self.rows.is_empty() {
            if let Some(y) = prev_y {
                self.glide_fade_out = Some((y, now));
            }
            self.selected = None;
            self.explicit = false;
            self.scroll = 0.;
        } else {
            self.select(index, self.explicit, now);
        }
        true
    }
    pub fn max_scroll(&self) -> f64 {
        (layout_count(self.rows.len()) * ROW - VIEWPORT).max(0.)
    }
    pub fn navigate(&mut self, delta: i32, now: f64) {
        let n = i32::try_from(self.rows.len()).unwrap_or(i32::MAX);
        if n == 0 {
            return;
        }
        let i = self.selected.map_or(if delta > 0 { -1 } else { n }, |i| {
            i32::try_from(i).unwrap_or(n - 1)
        });
        let next = if delta.abs() == 1 {
            (i + delta).rem_euclid(n)
        } else {
            (i + delta).clamp(0, n - 1)
        };
        self.select(next.unsigned_abs() as usize, true, now);
    }
    pub fn select(&mut self, index: usize, explicit: bool, now: f64) {
        if index >= self.rows.len() || !self.ready() {
            return;
        }
        let top = layout_count(index) * ROW;
        let previous_scroll = self.scroll;
        if self.selected.is_none() {
            self.fade_at = Some(now);
        }
        if self.selected != Some(index) {
            self.glide_from = if self.selected.is_some() {
                self.glide(now)
            } else {
                top
            };
            self.glide_at = now;
        }
        self.glide_fade_out = None;
        self.selected = Some(index);
        self.explicit = explicit;
        self.pending = false;
        // ScrollIntoView brings the ListBoxItem into view, excluding its 2 DIP margins.
        self.scroll = self
            .scroll
            .min(top + 2.)
            .max(top + ROW - 2. - VIEWPORT)
            .clamp(0., self.max_scroll());
        if index == 0 {
            self.scroll = 0.;
        }
        if (previous_scroll - self.scroll).abs() > f64::EPSILON {
            self.snap_after_scroll(now);
        }
    }
    // ResultsListScroll_ScrollChanged snaps the glide before fading it back in.
    pub fn snap_after_scroll(&mut self, now: f64) {
        self.glide_from = layout_count(self.selected.unwrap_or(0)) * ROW;
        self.glide_at = now;
        self.fade_at = Some(now);
    }
    pub fn glide(&self, now: f64) -> f64 {
        mix(
            self.glide_from,
            layout_count(self.selected.unwrap_or(0)) * ROW,
            exponential(progress(now - self.glide_at, 260.), 6.),
        )
    }
}
