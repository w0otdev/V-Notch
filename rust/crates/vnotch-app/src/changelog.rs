//! Owned by the Settings pane. Each instance has a private updater queue so
//! release history cannot consume a pending manual update check.
#[path = "changelog_reveal.rs"]
mod reveal;
#[path = "changelog_text.rs"]
pub(crate) mod text;
#[path = "changelog_view.rs"]
mod view;
#[path = "changelog_wave.rs"]
mod wave;
pub use view::HistoryView;
pub use wave::{Axis, Wave};

use crate::Result;
use crate::canvas::Rect;
use crate::dialogs::inside;
use std::time::{Duration, Instant};
use vnotch_core::foundation::arena::{FrameArena, StrSpan};
use vnotch_core::i18n::LocaleService;
use vnotch_core::platform::{SmoothScrollInput, smooth_scroll_step};
use vnotch_core::updater::{
    ChangelogEntry, ChangelogMergeRequest, ChangelogMergeState, ReleaseInfo,
};
use vnotch_rust::sys::m03::updater::{
    UpdaterEvent, UpdaterHost, UpdaterHostConfig, build_changelog_page_url,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hit {
    Back,
    Version(usize),
    Older,
    Link(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Back,
    Version,
    Older,
    Link(usize),
}

#[derive(Default)]
pub struct History {
    pub entries: Vec<ChangelogEntry>,
    pub selected: usize,
    pub versions: f64,
    pub notes: f64,
    versions_motion: Option<SmoothScrollInput>,
    notes_motion: Option<SmoothScrollInput>,
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
    pub error: Option<&'static str>,
    error_detail: Option<String>,
    keyboard_focus: Option<Focus>,
    reveal_row: bool,
    pub open: bool,
    next: u32,
    merger: ChangelogMergeState,
    host: Option<UpdaterHost>,
    request: Option<(u64, u32, Instant)>,
    current: String,
    online: bool,
    revision: u64,
}

impl History {
    pub fn show(&mut self, current: &str, online: bool) {
        self.reset_for_show(current, online);
        if !online {
            self.error = Some("update.localOnly");
            return;
        }
        match UpdaterHost::with_config(UpdaterHostConfig {
            current_version: current.into(),
            ..UpdaterHostConfig::default()
        }) {
            Ok(host) => {
                self.host = Some(host);
                self.load(1);
            }
            Err(error) => self.load_failed(Some(&error.to_string())),
        }
    }

    fn reset_for_show(&mut self, current: &str, online: bool) {
        self.close();
        self.open = true;
        self.online = online;
        current.clone_into(&mut self.current);
        self.selected = 0;
        self.versions = 0.0;
        self.notes = 0.0;
        self.stop_scroll();
        self.hover = None;
        self.pressed = None;
        self.next = 0;
        self.revision = self.revision.wrapping_add(1);
        self.entries.clear();
        self.merger.reset();
        self.error = None;
        self.error_detail = None;
        self.keyboard_focus = Some(Focus::Back);
        self.reveal_row = true;
    }

    fn cancel(&mut self) {
        if let (Some(host), Some((id, _, _))) = (&self.host, self.request.take()) {
            host.cancel_job(id);
        }
    }

    pub fn close(&mut self) {
        self.cancel();
        self.stop_scroll();
        self.clear_focus();
        self.host = None;
        self.hover = None;
        self.pressed = None;
        self.open = false;
    }
    pub fn loading(&self) -> bool {
        self.request.is_some()
    }
    pub fn older(&mut self) {
        if self.can_load_older() {
            self.load(self.next);
        }
    }
    fn can_load_older(&self) -> bool {
        self.open && self.online && self.next > 0 && !self.loading()
    }
    fn load_failed(&mut self, detail: Option<&str>) {
        self.request = None;
        if self.entries.is_empty() {
            self.error_detail = detail.filter(|s| !s.trim().is_empty()).map(str::to_owned);
            self.error = Some(if self.error_detail.is_some() {
                "changelog.loadError"
            } else {
                "update.releaseUnavailable"
            });
        } else if detail.is_some() {
            crate::media::report(format_args!(
                "Loading older changelog page {} failed",
                self.next
            ));
        }
    }

    pub fn error_message(&self, loc: &LocaleService) -> Option<String> {
        let message = loc.get(self.error?);
        Some(message.replace("{0}", self.error_detail.as_deref().unwrap_or_default()))
    }

    pub(super) fn write_error_message(
        &self,
        loc: &LocaleService,
        arena: &mut FrameArena,
    ) -> Option<StrSpan> {
        let template = loc.get(self.error?);
        let detail = self.error_detail.as_deref().unwrap_or_default();
        if let Some((prefix, suffix)) = template.split_once("{0}") {
            arena.push_fmt(format_args!("{prefix}{detail}{suffix}"))
        } else {
            arena.push_str(&template)
        }
    }
    fn load(&mut self, page: u32) {
        if self.online
            && let Some(host) = &self.host
        {
            let id = host.start_changelog_page_async(page, build_changelog_page_url(page));
            self.request = Some((id, page, Instant::now() + Duration::from_secs(30)));
        }
    }
    fn update_connection(&mut self, online: bool) -> bool {
        if self.online == online {
            return false;
        }
        self.online = online;
        if !online {
            self.cancel();
            if self.entries.is_empty() {
                self.error = Some("update.localOnly");
                self.error_detail = None;
            }
        } else if self.entries.is_empty() {
            let current = self.current.clone();
            self.show(&current, true);
        }
        true
    }

    fn receive(
        &mut self,
        loc: &LocaleService,
        (page, has_more): (u32, bool),
        releases: Vec<ReleaseInfo>,
    ) {
        self.request = None;
        if releases.is_empty() && self.entries.is_empty() {
            if has_more && page < u32::MAX {
                self.load(page + 1);
            } else {
                self.error = Some("update.releaseUnavailable");
            }
        } else {
            self.merge(releases, (page, has_more), loc);
        }
    }

    fn expired(&mut self, deadline: Instant) -> bool {
        if Instant::now() >= deadline {
            self.cancel();
            self.load_failed(None);
            return true;
        }
        false
    }

    fn poll_page(&mut self, loc: &LocaleService, pending: u64, page: u32) -> bool {
        let Some(host) = &self.host else {
            return false;
        };
        let events = host.drain_events(64);
        for event in events {
            if let UpdaterEvent::CheckCompleted {
                job_id,
                releases,
                has_more,
                error,
                error_code,
                cancelled,
                ..
            } = event
                && job_id == pending
            {
                if cancelled || error.is_some() || error_code.is_some() {
                    self.load_failed(error.as_deref());
                } else {
                    self.receive(loc, (page, has_more), releases);
                }
                return true;
            }
        }
        false
    }

    pub fn poll(&mut self, loc: &LocaleService, online: bool) -> bool {
        if !self.open {
            return false;
        }
        if self.update_connection(online) {
            return true;
        }
        let Some((pending, page, deadline)) = self.request else {
            return false;
        };
        if self.expired(deadline) {
            return true;
        }
        self.poll_page(loc, pending, page)
    }

    pub(crate) fn merge(
        &mut self,
        releases: Vec<ReleaseInfo>,
        (page_number, has_more): (u32, bool),
        loc: &LocaleService,
    ) {
        self.error = None;
        self.error_detail = None;
        let snapshot = self.merger.merge_page(&ChangelogMergeRequest {
            releases,
            has_more: has_more && page_number < u32::MAX,
            page_number,
            current_version: self.current.clone(),
            current_installed_text: loc.get("changelog.currentInstalled"),
        });
        self.selected = select_merged_entry(
            &snapshot.entries,
            self.entries.get(self.selected),
            snapshot.select_published_current,
        );
        if snapshot.select_published_current {
            self.notes = 0.0;
            self.stop_scroll();
            self.reveal_row = true;
        }
        self.entries = snapshot.entries;
        self.next = snapshot.next_page;
        self.sync_focus_after_merge(snapshot.select_published_current);
        self.revision = self.revision.wrapping_add(1);
    }

    fn sync_focus_after_merge(&mut self, select_published_current: bool) {
        if (self.next == 0 && self.keyboard_focus == Some(Focus::Older))
            || (select_published_current && matches!(self.keyboard_focus, Some(Focus::Link(_))))
        {
            self.keyboard_focus = Some(Focus::Version);
            self.reveal_row = true;
        }
    }

    pub fn clear_focus(&mut self) {
        self.keyboard_focus = None;
    }

    pub fn select(&mut self, index: usize) -> bool {
        self.clear_focus();
        if index >= self.entries.len() || self.selected == index {
            return false;
        }
        self.selected = index;
        self.notes = 0.0;
        self.stop_scroll();
        self.reveal_row = true;
        true
    }
    pub fn wheel_versions(&mut self, wheel: i16, max: f64) {
        push_wheel(&mut self.versions_motion, self.versions, wheel, max);
    }
    pub fn wheel_notes(&mut self, wheel: i16, max: f64) {
        push_wheel(&mut self.notes_motion, self.notes, wheel, max);
    }
    pub fn advance_scroll(&mut self, dt: f64, (max_versions, max_notes): (f64, f64)) -> bool {
        let old_v = self.versions;
        let moved_v = step_scroll(
            &mut self.versions_motion,
            &mut self.versions,
            dt,
            max_versions,
        );
        if self.versions > old_v && max_versions - self.versions <= 120.0 {
            self.older();
        }
        let moved_n = step_scroll(&mut self.notes_motion, &mut self.notes, dt, max_notes);
        moved_v || moved_n
    }
    pub fn scrolling(&self) -> bool {
        self.versions_motion.is_some() || self.notes_motion.is_some()
    }
    pub fn stop_scroll(&mut self) {
        self.versions_motion = None;
        self.notes_motion = None;
    }
    pub fn key(&mut self, key: u16) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        let index = match key {
            38 => self.selected.saturating_sub(1),
            40 => (self.selected + 1).min(self.entries.len() - 1),
            36 => 0,
            35 => self.entries.len().saturating_sub(1),
            _ => return false,
        };
        self.select(index);
        self.keyboard_focus = Some(Focus::Version);
        self.reveal_row = true;
        self.versions_motion = None;
        true
    }
}

impl Drop for History {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn push_wheel(motion: &mut Option<SmoothScrollInput>, current: f64, wheel: i16, maximum: f64) {
    if wheel == 0 || maximum <= 0.0 {
        return;
    }
    let state = motion.get_or_insert(SmoothScrollInput {
        current_offset: current,
        target_offset: current,
        velocity: 0.0,
        max_scroll: maximum,
        friction: 0.82,
        min_velocity: 0.3,
        dt_seconds: 0.0,
    });
    let delta = -f64::from(wheel) * 1.2;
    state.velocity += delta * 0.3;
    state.target_offset = (state.target_offset + delta).clamp(0.0, maximum);
}

fn step_scroll(
    motion: &mut Option<SmoothScrollInput>,
    offset: &mut f64,
    dt: f64,
    maximum: f64,
) -> bool {
    let Some(state) = motion.as_mut() else {
        return false;
    };
    state.current_offset = *offset;
    state.target_offset = state.target_offset.min(maximum);
    state.max_scroll = maximum;
    state.dt_seconds = dt;
    let step = smooth_scroll_step(*state);
    let moved = (step.next_offset - *offset).abs() > f64::EPSILON;
    *offset = step.next_offset;
    state.velocity = step.next_velocity;
    if step.settled {
        *motion = None;
    }
    moved
}

fn select_merged_entry(
    entries: &[ChangelogEntry],
    previous: Option<&ChangelogEntry>,
    select_published_current: bool,
) -> usize {
    entries
        .iter()
        .position(|e| {
            if select_published_current {
                e.is_current
            } else {
                previous.is_some_and(|p| {
                    p.label == e.label && p.is_installed_only == e.is_installed_only
                })
            }
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paging_keeps_scrolled_versions_until_a_keyboard_selection() -> Result<()> {
        let loc = LocaleService::new(&[]);
        let mut h = History::default();
        h.show("1.0.0", false);
        let rows = (2..=24)
            .map(|n| format!(r#"{{"tag_name":"v1.0.{n}"}}"#))
            .collect::<Vec<_>>();
        let json = format!("[{}]", rows.join(","));
        h.merge(
            vnotch_core::updater::parse_github_releases_json(json.as_bytes())?,
            (1, true),
            &loc,
        );
        let mut view = HistoryView::new(96, 618.0, 300.0)?;
        let appearance = (&loc, [216, 219, 224]);
        let frame = (Duration::ZERO, 0.0, false);
        view.draw(&mut h, appearance, frame)?;
        view.scroll(&mut h, 30.0, 350.0);
        let offset = h.versions;
        assert!(offset > 0.0);
        let next = vnotch_core::updater::parse_github_releases_json(br#"[{"tag_name":"v1.0.1"}]"#)?;
        h.merge(next, (2, false), &loc);
        view.draw(&mut h, appearance, frame)?;
        assert_eq!(h.versions, offset);
        h.wheel_versions(-120, 800.0);
        assert!(h.key(36));
        assert!(!h.scrolling());
        view.draw(&mut h, appearance, frame)?;
        assert_eq!(h.versions, 0.0);
        assert_eq!(view.hit((24.0, 90.0)), Some(Hit::Version(0)));
        Ok(())
    }

    #[test]
    fn failing_initial_page_preserves_localized_context_and_older_page_can_retry() -> Result<()> {
        let loc = LocaleService::new(&[]);
        let mut h = History::default();
        h.load_failed(Some("HTTP 503"));
        assert_eq!(
            h.error_message(&loc),
            Some(loc.get("changelog.loadError").replace("{0}", "HTTP 503"))
        );
        let releases =
            vnotch_core::updater::parse_github_releases_json(br#"[{"tag_name":"v1.0.0"}]"#)?;
        h.merge(releases, (1, true), &loc);
        h.load_failed(None);
        assert_eq!(h.next, 2);
        assert!(!h.loading() && h.error_message(&loc).is_none());
        assert!(!h.entries.is_empty());
        Ok(())
    }

    #[test]
    fn pagination_replaces_installed_placeholder_and_keeps_keyboard_selection() -> Result<()> {
        let loc = LocaleService::new(&[]);
        let mut h = History::default();
        h.current = "2.6.1".into();
        let first = vnotch_core::updater::parse_github_releases_json(
            br#"[{"tag_name":"v3.0.0","assets":[]}]"#,
        )?;
        h.merge(first, (1, true), &loc);
        assert_eq!(h.next, 2);
        assert_eq!(h.entries.len(), 2);
        assert!(h.entries.iter().any(|e| e.is_installed_only));
        let second = vnotch_core::updater::parse_github_releases_json(
            br#"[{"tag_name":"v2.6.1","assets":[]}]"#,
        )?;
        h.merge(second, (2, false), &loc);
        assert!(h.entries[h.selected].is_current);
        assert!(!h.entries[h.selected].is_installed_only);
        assert_eq!(h.next, 0);
        h.key(36);
        assert_eq!(h.selected, 0);
        Ok(())
    }
    #[test]
    fn history_opens_selects_and_returns_to_settings_in_all_locales() -> Result<()> {
        use image::{Rgba, RgbaImage};
        let loc = LocaleService::new(&[]);
        for &(code, _, _, _) in &crate::onboarding::LANGUAGES {
            loc.set_language(code);
            for dpi in [96, 120, 144] {
                let mut history = History::default();
                history.show("1.0.0", false);
                let releases = vnotch_core::updater::parse_github_releases_json(
                    br#"[{"tag_name":"v2.0.0","body":"- **A** [link](https://example.org)"},{"tag_name":"v1.0.0","body":""}]"#,
                )?;
                history.merge(releases, (1, false), &loc);
                let mut view = HistoryView::new(dpi, 652.0, 544.0)?;
                let mut pane = RgbaImage::from_pixel(
                    view.image.width(),
                    view.image.height(),
                    Rgba([20, 20, 22, 255]),
                );
                let accent = [216, 219, 224];
                view.enter(&pane, Duration::ZERO, true);
                view.draw(&mut history, (&loc, accent), (Duration::ZERO, 0.0, true))?;
                assert!(view.moving());
                assert!(view.image == pane, "{code} {dpi}");
                view.draw(
                    &mut history,
                    (&loc, accent),
                    (Duration::from_secs(2), 2.0, true),
                )?;
                assert!(!view.moving());
                assert_eq!(view.hit((15.0, 90.0)), Some(Hit::Version(0)));
                assert!(history.select(1));
                view.draw(
                    &mut history,
                    (&loc, accent),
                    (Duration::from_millis(2020), 0.02, true),
                )?;
                assert!(view.moving());
                assert_eq!(view.hit((12.0, 12.0)), Some(Hit::Back));
                view.back(&mut history, Duration::from_secs(3), true);
                assert!(!history.open);
                let original = pane.clone();
                view.paint_back(&mut pane, 0.12);
                assert!(pane != original, "{code} {dpi}");
                view.paint_back(&mut pane, 0.30);
                assert!(!view.moving());
            }
        }
        Ok(())
    }
    #[test]
    fn changelog_scrollbars_drag_page_and_smooth_wheel_inertia_settle() -> Result<()> {
        let loc = LocaleService::new(&[]);
        let mut history = History::default();
        history.show("1.0.0", false);
        let body = "- Long changelog item line with markdown details\\n".repeat(45);
        let items: Vec<String> = (1..=25)
            .map(|n| format!(r#"{{"tag_name":"v1.0.{n}","body":"{body}"}}"#))
            .collect();
        let json = format!("[{}]", items.join(","));
        let releases = vnotch_core::updater::parse_github_releases_json(json.as_bytes())?;
        history.merge(releases, (1, false), &loc);
        let mut view = HistoryView::new(96, 618.0, 480.0)?;
        let accent = [216, 219, 224];
        view.draw(&mut history, (&loc, accent), (Duration::ZERO, 0.0, false))?;
        assert!(view.wheel(&mut history, (300.0, -120), true) && history.scrolling());
        for _ in 0..80 {
            let t = (Duration::from_millis(16), 0.016, true);
            view.draw(&mut history, (&loc, accent), t)?;
        }
        assert!(history.notes > 0.0 && !history.scrolling());
        assert!(view.hover_scrollbar(&history, Some((613.0, 100.0))));
        assert!(view.scrollbar_press(&mut history, (613.0, 400.0)));
        assert!(history.notes > 100.0);
        assert!(view.scrollbar_press(&mut history, (137.0, 90.0)) && view.dragging_scrollbar());
        assert!(view.scrollbar_drag(&mut history, 200.0) && history.versions > 0.0);
        assert!(view.scrollbar_release() && !view.dragging_scrollbar());
        Ok(())
    }

    #[test]
    fn local_only_never_starts_a_network_job() {
        let mut h = History::default();
        h.show("2.6.1", false);
        assert_eq!(h.error, Some("update.localOnly"));
        assert!(h.host.is_none());
    }

    #[test]
    fn changelog_hover_and_press_animate_and_settle_to_idle() -> Result<()> {
        let loc = LocaleService::new(&[]);
        let mut h = History::default();
        h.show("1.0.0", false);
        let releases = vnotch_core::updater::parse_github_releases_json(
            br#"[{"tag_name":"v2.0.0","body":"- Note"},{"tag_name":"v1.0.0","body":""}]"#,
        )?;
        h.merge(releases, (1, true), &loc);
        let mut view = HistoryView::new(96, 652.0, 544.0)?;
        let accent = [216, 219, 224];
        view.draw(&mut h, (&loc, accent), (Duration::ZERO, 0.0, true))?;
        assert!(!view.moving());
        h.hover = Some(Hit::Back);
        view.draw(
            &mut h,
            (&loc, accent),
            (Duration::from_millis(50), 0.05, true),
        )?;
        assert!(view.moving());
        view.draw(
            &mut h,
            (&loc, accent),
            (Duration::from_millis(260), 0.21, true),
        )?;
        assert!(!view.moving());
        h.hover = Some(Hit::Version(1));
        h.pressed = Some(Hit::Version(1));
        view.draw(
            &mut h,
            (&loc, accent),
            (Duration::from_millis(300), 0.04, true),
        )?;
        assert!(view.moving());
        h.hover = None;
        h.pressed = None;
        view.draw(
            &mut h,
            (&loc, accent),
            (Duration::from_millis(600), 0.30, true),
        )?;
        assert!(!view.moving());
        Ok(())
    }
}
