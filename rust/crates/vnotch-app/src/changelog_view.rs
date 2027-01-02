use super::{
    Axis, Focus, History, Hit, LocaleService, Rect, Result, Wave, inside,
    text::{Document, NoteOverlay},
};
use crate::canvas::{Canvas, Color, WHITE, tint};
use crate::dialogs::{ButtonMotion, PointerFlags, canvas, glass_button_lit, pixels};
use crate::text::{Font, Weight};
use image::{Rgba, RgbaImage};
use std::time::Duration;
use vnotch_core::foundation::arena::{FrameArena, SliceSpan, StrSpan, TypedArena};
use vnotch_core::foundation::math::{MenuNavStepInput, NavPillSpringState, step_nav_pill};

const BACK_RECT: Rect = [0.0, 1.0, 30.0, 30.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollPane {
    Versions,
    Notes,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_reveals_older_and_links_and_returns_focus_to_settings_at_the_edges() -> Result<()> {
        let loc = LocaleService::new(&[]);
        let mut h = History::default();
        h.show("1.0.0", false);
        let entries = vnotch_core::updater::parse_github_releases_json(
            br#"[{"tag_name":"v2.0.0","body":"one\n\ntwo\n\nthree\n\nfour\n\n[More](https://example.org)"},{"tag_name":"v1.0.0"}]"#,
        )?;
        h.merge(entries, (1, true), &loc);
        h.online = true;
        let mut view = HistoryView::new(96, 618.0, 170.0)?;
        let style = (&loc, [216, 219, 224]);
        let timing = (Duration::ZERO, 0.0, false);
        view.draw(&mut h, style, timing)?;
        assert_eq!(view.focused_hit(&h), Some(Hit::Back));
        assert!(view.focus_next(&mut h, false));
        assert_eq!(view.focused_hit(&h), Some(Hit::Version(0)));
        assert!(view.focus_next(&mut h, false));
        assert_eq!(view.focused_hit(&h), Some(Hit::Older));
        assert!(h.versions > 0.0);
        assert!(view.focus_next(&mut h, false));
        assert_eq!(
            view.focused_hit(&h),
            Some(Hit::Link("https://example.org".into()))
        );
        assert!(h.notes > 0.0);
        view.draw(&mut h, style, timing)?;
        assert!(!view.focus_next(&mut h, false));
        assert_eq!(view.focused_hit(&h), None);
        assert!(view.focus_next(&mut h, true));
        h.online = false;
        assert!(view.focus_next(&mut h, true));
        assert_eq!(view.focused_hit(&h), Some(Hit::Version(0)));
        assert!(view.focus_next(&mut h, true));
        assert!(!view.focus_next(&mut h, true));
        Ok(())
    }

    #[test]
    fn disabling_blur_keeps_the_selection_reveal_and_suppresses_the_notes_wave() -> Result<()> {
        let loc = LocaleService::new(&[]);
        let mut h = History::default();
        h.show("1.0.0", false);
        let entries = vnotch_core::updater::parse_github_releases_json(
            br#"[{"tag_name":"v2.0.0","body":"- note"},{"tag_name":"v1.0.0","body":"- older"}]"#,
        )?;
        h.merge(entries, (1, false), &loc);
        let mut view = HistoryView::new(96, 618.0, 480.0)?;
        let style = (&loc, [216, 219, 224]);
        view.enter(&RgbaImage::default(), Duration::ZERO, false);
        view.draw(&mut h, style, (Duration::ZERO, 0.0, true))?;
        assert!(view.hit((15.0, 90.0)).is_none());
        view.draw(&mut h, style, (Duration::from_secs(1), 1.0, true))?;
        assert_eq!(view.hit((15.0, 90.0)), Some(Hit::Version(0)));
        assert!(h.key(40));
        view.draw(&mut h, style, (Duration::from_secs(2), 0.01, true))?;
        assert!(view.moving() && !view.wave.active());
        view.set_waves_enabled(true);
        assert!(h.key(38));
        view.draw(&mut h, style, (Duration::from_secs(3), 0.01, true))?;
        assert!(view.wave.active());
        view.set_waves_enabled(false);
        assert!(!view.wave.active());
        view.draw(&mut h, style, (Duration::from_secs(3), 0.0, false))?;
        assert!(!view.moving());
        Ok(())
    }

    #[test]
    fn stale_older_or_link_focus_still_exits_changelog_on_tab_and_shift_tab() -> Result<()> {
        let loc = LocaleService::new(&[]);
        let mut h = History::default();
        h.show("1.0.0", false);
        let entries = vnotch_core::updater::parse_github_releases_json(
            br#"[{"tag_name":"v2.0.0","body":"[More](https://example.org)"},{"tag_name":"v1.0.0","body":"Plain"}]"#,
        )?;
        h.merge(entries, (1, true), &loc);
        h.online = true;
        let mut view = HistoryView::new(96, 618.0, 220.0)?;
        let style = (&loc, [216, 219, 224]);
        let timing = (Duration::ZERO, 0.0, false);
        view.draw(&mut h, style, timing)?;
        assert!(view.focus_next(&mut h, false));
        assert!(view.focus_next(&mut h, false));
        assert_eq!(view.focused_hit(&h), Some(Hit::Older));
        h.online = false;
        assert!(view.focus_next(&mut h, false));
        assert_eq!(
            view.focused_hit(&h),
            Some(Hit::Link("https://example.org".into()))
        );
        h.select(1);
        h.keyboard_focus = Some(Focus::Link(0));
        view.draw(&mut h, style, timing)?;
        assert!(!view.focus_next(&mut h, false));
        assert_eq!(view.focused_hit(&h), None);
        h.keyboard_focus = Some(Focus::Older);
        assert!(!view.focus_next(&mut h, false));
        h.keyboard_focus = Some(Focus::Older);
        assert!(view.focus_next(&mut h, true));
        assert_eq!(view.focused_hit(&h), Some(Hit::Version(1)));
        Ok(())
    }

    #[test]
    fn back_button_uses_compact_icon_geometry_and_timings() -> Result<()> {
        let loc = LocaleService::new(&[]);
        let mut h = History::default();
        h.show("1.0.0", false);
        let mut view = HistoryView::new(96, 618.0, 480.0)?;
        assert_eq!(view.hit((15.0, 16.0)), Some(Hit::Back));
        assert_eq!(view.hit((31.0, 16.0)), None);
        h.hover = Some(Hit::Back);
        view.draw(
            &mut h,
            (&loc, [216, 219, 224]),
            (Duration::ZERO, 0.140, true),
        )?;
        assert!((view.controls.back.hover - 1.0).abs() < 1e-9);
        h.pressed = Some(Hit::Back);
        view.drag_button(&Hit::Back, (15.0, 16.0), false);
        assert!(view.drag_button(&Hit::Back, (25.0, 16.0), false));
        view.draw(
            &mut h,
            (&loc, [216, 219, 224]),
            (Duration::from_millis(220), 0.220, true),
        )?;
        assert!(view.controls.back.offset().0 > 0.0);
        assert!((view.controls.back.scale(0.93) - 0.93).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn loading_draws_divider_and_scrollbar_hover_matches_thumb_only() -> Result<()> {
        let loc = LocaleService::new(&[]);
        let mut h = History::default();
        h.show("1.0.0", false);
        let mut view = HistoryView::new(96, 618.0, 260.0)?;
        let left = view.split + 18.0;
        view.draw_loading(left, &loc)?;
        assert_eq!(
            view.image.get_pixel(pixels(left + 10.0, 1.0), 152).0[..3],
            [42, 42, 42]
        );
        let body = br#"[{"tag_name":"v2.0.0","body":"a\n\nb\n\nc\n\nd\n\ne\n\nf\n\ng\n\nh\n\ni\n\nj\n\nk\n\nl"}]"#;
        h.merge(
            vnotch_core::updater::parse_github_releases_json(body)?,
            (1, false),
            &loc,
        );
        view.draw(
            &mut h,
            (&loc, [216, 219, 224]),
            (Duration::ZERO, 0.0, false),
        )?;
        let (track, thumb, _) = view
            .scrollbar_metrics(&h, ScrollPane::Notes)
            .ok_or("notes scrollbar")?;
        let on_thumb = (thumb[0] + 2.0, thumb[1] + 4.0);
        let off_thumb = (track[0] + 2.0, track[1] + track[3] - 2.0);
        assert!(view.over_scrollbar(&h, on_thumb) && !view.over_scrollbar(&h, off_thumb));
        assert!(
            view.hover_scrollbar(&h, Some(on_thumb)) && view.hover_scrollbar(&h, Some(off_thumb))
        );
        assert!(view.scrollbar.hover.is_none() && view.scrollbar_press(&mut h, off_thumb));
        assert!(h.notes > 0.0);
        Ok(())
    }

    #[test]
    fn hover_link_distinguishes_duplicate_urls_by_index() -> Result<()> {
        let loc = LocaleService::new(&[]);
        let mut h = History::default();
        h.show("1.0.0", false);
        let body = br#"[{"tag_name":"v2.0.0","body":"[One](https://example.org)\n\n[Two](https://example.org)"}]"#;
        h.merge(
            vnotch_core::updater::parse_github_releases_json(body)?,
            (1, false),
            &loc,
        );
        let mut view = HistoryView::new(96, 618.0, 320.0)?;
        view.draw(
            &mut h,
            (&loc, [216, 219, 224]),
            (Duration::ZERO, 0.0, false),
        )?;
        let (split, doc_y) = (view.split, view.doc_y);
        let at = |r: Rect| (split + 18.0 + r[0] + 2.0, 44.0 + doc_y + r[1] + 2.0);
        let (_, r0) = view.doc.link_info(0).ok_or("first")?;
        let (_, r1) = view.doc.link_info(1).ok_or("second")?;
        assert!(view.hover_link(Some(at(r0))) && view.hovered_link == Some(0));
        assert!(view.hover_link(Some(at(r1))) && view.hovered_link == Some(1));
        Ok(())
    }

    #[test]
    fn changelog_view_frame_arena_has_zero_steady_state_reallocations_across_100_frames()
    -> Result<()> {
        fn assert_copy<T: Copy>() {}
        assert_copy::<VersionRow>();
        assert_copy::<RowKind>();

        let loc = LocaleService::new(&[]);
        let mut h = History::default();
        h.show("1.0.0", false);
        let items: Vec<String> = (1..=20)
            .map(|n| {
                format!(
                    r#"{{"tag_name":"v2.7.{n}","published_at":"2026-12-27T00:00:00Z","body":"- Item {n}"}}"#
                )
            })
            .collect();
        let json = format!("[{}]", items.join(","));
        h.merge(
            vnotch_core::updater::parse_github_releases_json(json.as_bytes())?,
            (1, true),
            &loc,
        );
        h.online = true;
        let mut view = HistoryView::new(96, 618.0, 480.0)?;
        let accent = [216, 219, 224];
        let mut reallocs_after_warmup = (0_u64, 0_u64, 0_u64);
        for frame in 0..100_u32 {
            h.versions = f64::from(frame % 25) * 4.0;
            view.draw(
                &mut h,
                (&loc, accent),
                (Duration::from_millis(u64::from(frame) * 16), 0.016, true),
            )?;
            if frame == 1 {
                reallocs_after_warmup = (
                    view.frame_arena.reallocations(),
                    view.version_lines.reallocations(),
                    view.rows.reallocations(),
                );
            }
        }
        assert_eq!(view.frame_arena.frames_reset(), 100);
        assert_eq!(
            view.frame_arena.reallocations() - reallocs_after_warmup.0,
            0
        );
        assert_eq!(
            view.version_lines.reallocations() - reallocs_after_warmup.1,
            0
        );
        assert_eq!(view.rows.reallocations() - reallocs_after_warmup.2, 0);
        Ok(())
    }
}

#[derive(Default)]
struct ScrollbarState {
    hover: Option<ScrollPane>,
    drag: Option<(ScrollPane, f64, f64, f64)>,
}

#[derive(Default)]
struct Controls {
    back: ButtonMotion,
    older: ButtonMotion,
    rows: Vec<ButtonMotion>,
    moving: bool,
}

#[derive(Clone, Copy)]
struct ViewFlags(u8);

impl ViewFlags {
    const WAVES_ENABLED: u8 = 1 << 0;
    const MOVING: u8 = 1 << 1;
    const SCROLLING: u8 = 1 << 2;
    const OLDER_ENABLED: u8 = 1 << 3;

    fn new() -> Self {
        Self(Self::WAVES_ENABLED)
    }

    fn has(self, mask: u8) -> bool {
        (self.0 & mask) != 0
    }

    fn set(&mut self, mask: u8, value: bool) {
        if value {
            self.0 |= mask;
        } else {
            self.0 &= !mask;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RowKind {
    Version(u32),
    Older,
}

impl RowKind {
    fn to_hit(self) -> Hit {
        match self {
            Self::Version(i) => Hit::Version(i as usize),
            Self::Older => Hit::Older,
        }
    }
}

#[derive(Clone, Copy)]
struct VersionRow {
    rect: Rect,
    kind: RowKind,
}

pub struct HistoryView {
    pub image: RgbaImage,
    font: Font,
    notes: RgbaImage,
    scale: f64,
    width: f64,
    height: f64,
    split: f64,
    rows: TypedArena<VersionRow>,
    frame_arena: FrameArena,
    version_lines: TypedArena<SliceSpan<StrSpan>>,
    doc: Document,
    doc_y: f64,
    rendered: Option<(u64, usize)>,
    language: String,
    wave: Wave,
    pane: Wave,
    reveal: Option<super::reveal::Reveal>,
    spring: Option<NavPillSpringState>,
    controls: Controls,
    scrollbar: ScrollbarState,
    hovered_link: Option<usize>,
    flags: ViewFlags,
    max_versions: f64,
    max_notes: f64,
}

fn create_buffers(width: f64, height: f64, scale: f64) -> (f64, RgbaImage, RgbaImage) {
    let split = (width * 0.25).min(152.0);
    let image = RgbaImage::new(pixels(width, scale), pixels(height, scale));
    let notes = RgbaImage::new(
        image.width() - pixels(split, scale),
        image.height() - pixels(44.0, scale),
    );
    (split, image, notes)
}

impl HistoryView {
    pub fn new(dpi: u32, width: f64, height: f64) -> Result<Self> {
        if width < 200.0 || height < 100.0 || dpi == 0 {
            return Err("Changelog viewport too small".into());
        }
        let scale = f64::from(dpi) / 96.0;
        let (split, image, notes) = create_buffers(width, height, scale);
        Ok(Self {
            image,
            notes,
            scale,
            width,
            height,
            split,
            rows: TypedArena::new(),
            frame_arena: FrameArena::new(),
            version_lines: TypedArena::new(),
            doc: Document::default(),
            doc_y: 0.0,
            rendered: None,
            language: String::new(),
            wave: Wave::default(),
            pane: Wave::default(),
            reveal: None,
            font: Font::animated(dpi, Weight::Bold)?,
            spring: None,
            controls: Controls::default(),
            scrollbar: ScrollbarState::default(),
            hovered_link: None,
            flags: ViewFlags::new(),
            max_versions: 0.0,
            max_notes: 0.0,
        })
    }
    fn link_index_at(&self, p: (f64, f64)) -> Option<(usize, &str)> {
        if p.0 >= self.split && p.1 >= 44.0 && p.0 < self.width && p.1 < self.height {
            self.doc.revealed_link_index(
                (p.0 - self.split - 18.0, p.1 - 44.0 - self.doc_y),
                self.reveal.as_ref(),
            )
        } else {
            None
        }
    }

    pub fn hover_link(&mut self, point: Option<(f64, f64)>) -> bool {
        let next = point.and_then(|p| self.link_index_at(p)).map(|(i, _)| i);
        let changed = self.hovered_link != next;
        self.hovered_link = next;
        changed
    }

    pub fn hit(&self, p: (f64, f64)) -> Option<Hit> {
        if inside(BACK_RECT, p) {
            return Some(Hit::Back);
        }
        if p.0 >= self.split && p.1 >= 44.0 && p.0 < self.width && p.1 < self.height {
            return self
                .link_index_at(p)
                .map(|(_, link)| Hit::Link(link.into()));
        }
        if p.1 < 77.0 || p.1 >= self.height - 6.0 {
            return None;
        }
        self.rows
            .as_slice()
            .iter()
            .enumerate()
            .find_map(|(index, row)| {
                if !inside(row.rect, p)
                    || (row.kind == RowKind::Older && !self.flags.has(ViewFlags::OLDER_ENABLED))
                {
                    return None;
                }
                let visible = self
                    .reveal
                    .as_ref()
                    .is_none_or(|r| r.pose(index + 1, true).0 > 0.0);
                visible.then(|| row.kind.to_hit())
            })
    }
    pub fn announcement(&self, history: &History, loc: &LocaleService) -> Option<String> {
        if !history.open {
            return None;
        }
        if history.loading() {
            return Some(loc.get("changelog.loading"));
        }
        if let Some(error) = history.error_message(loc) {
            return Some(error);
        }
        match self.focused_hit(history) {
            Some(Hit::Older) => return Some(loc.get("changelog.olderVersions")),
            Some(Hit::Link(url)) => return Some(url),
            _ => {}
        }
        let Some(entry) = history.entries.get(history.selected) else {
            return Some(loc.get("changelog.noEntries"));
        };
        let mut parts = vec![entry.label.clone()];
        if let Some(iso) = &entry.date {
            parts.push(date(iso, loc, false));
        }
        if entry.is_latest {
            parts.push(loc.get("changelog.latest"));
        }
        if entry.is_current {
            parts.push(loc.get("changelog.current"));
        }
        Some(parts.join(", "))
    }

    pub fn focused_hit(&self, h: &History) -> Option<Hit> {
        if !h.open {
            return None;
        }
        match h.keyboard_focus? {
            Focus::Back => Some(Hit::Back),
            Focus::Version if h.selected < h.entries.len() => Some(Hit::Version(h.selected)),
            Focus::Older if h.can_load_older() => Some(Hit::Older),
            Focus::Link(i) if self.rendered == Some((h.revision, h.selected)) => {
                self.doc.link_info(i).map(|(url, _)| Hit::Link(url.into()))
            }
            _ => None,
        }
    }

    fn scroll_focused(&self, h: &mut History) {
        match h.keyboard_focus {
            Some(Focus::Version) => {
                h.versions_motion = None;
                h.reveal_row = true;
            }
            Some(Focus::Older) => {
                h.versions_motion = None;
                h.reveal_row = false;
                h.versions = self.max_versions;
            }
            Some(Focus::Link(index)) => {
                h.notes_motion = None;
                if let Some((_, [_, y, _, height])) = self.doc.link_info(index) {
                    let top = self.doc_y + h.notes + y;
                    h.notes = h
                        .notes
                        .max(top + height - (self.height - 44.0))
                        .min(top)
                        .clamp(0.0, self.max_notes);
                }
            }
            Some(Focus::Back) | None => {}
        }
    }

    fn next_focus_forward(
        current: Focus,
        (has_entries, has_older, link_count): (bool, bool, usize),
    ) -> Option<Focus> {
        let rank = focus_rank(current);
        for (enabled, candidate) in [
            (true, Focus::Back),
            (has_entries, Focus::Version),
            (has_older, Focus::Older),
        ] {
            if enabled && focus_rank(candidate) > rank {
                return Some(candidate);
            }
        }
        let next_link = match current {
            Focus::Link(i) => i.saturating_add(1),
            _ => 0,
        };
        (next_link < link_count).then_some(Focus::Link(next_link))
    }

    fn next_focus_reverse(
        current: Focus,
        (has_entries, has_older, link_count): (bool, bool, usize),
    ) -> Option<Focus> {
        let rank = focus_rank(current);
        if link_count > 0 {
            let prev_link = match current {
                Focus::Link(0) => None,
                Focus::Link(i) => Some(i.min(link_count) - 1),
                _ => (focus_rank(Focus::Link(link_count - 1)) < rank).then_some(link_count - 1),
            };
            if let Some(idx) = prev_link {
                return Some(Focus::Link(idx));
            }
        }
        for (enabled, candidate) in [
            (has_older, Focus::Older),
            (has_entries, Focus::Version),
            (true, Focus::Back),
        ] {
            if enabled && focus_rank(candidate) < rank {
                return Some(candidate);
            }
        }
        None
    }

    /// Return false at either boundary so Settings can continue its normal tab order.
    pub fn focus_next(&self, h: &mut History, reverse: bool) -> bool {
        if !h.open {
            return false;
        }
        let has_entries = !h.entries.is_empty();
        let has_older = has_entries && h.can_load_older();
        let link_count = if has_entries && self.rendered == Some((h.revision, h.selected)) {
            self.doc.link_count()
        } else {
            0
        };
        h.keyboard_focus = h.keyboard_focus.map_or_else(
            || {
                Some(if !reverse {
                    Focus::Back
                } else if link_count > 0 {
                    Focus::Link(link_count - 1)
                } else if has_older {
                    Focus::Older
                } else if has_entries {
                    Focus::Version
                } else {
                    Focus::Back
                })
            },
            |current| {
                if reverse {
                    Self::next_focus_reverse(current, (has_entries, has_older, link_count))
                } else {
                    Self::next_focus_forward(current, (has_entries, has_older, link_count))
                }
            },
        );
        self.scroll_focused(h);
        h.keyboard_focus.is_some()
    }

    pub fn scroll(&self, h: &mut History, x: f64, dy: f64) {
        if x < self.split {
            let old = h.versions;
            h.versions = (old + dy).clamp(0.0, self.max_versions);
            if h.versions > old && self.max_versions - h.versions <= 120.0 {
                h.older();
            }
        } else {
            h.notes = (h.notes + dy).clamp(0.0, self.max_notes);
        }
    }
    pub fn wheel(&self, h: &mut History, (x, wheel): (f64, i16), animate: bool) -> bool {
        if wheel == 0 || self.scrollbar.drag.is_some() {
            return false;
        }
        if !animate {
            h.stop_scroll();
            let before = (h.versions, h.notes);
            self.scroll(h, x, -f64::from(wheel) * 0.4);
            return before != (h.versions, h.notes);
        }
        if x < self.split {
            h.wheel_versions(wheel, self.max_versions);
            self.max_versions > 0.0
        } else {
            h.wheel_notes(wheel, self.max_notes);
            self.max_notes > 0.0
        }
    }
    fn scrollbar_metrics(&self, h: &History, pane: ScrollPane) -> Option<(Rect, Rect, f64)> {
        let (max, offset, track, viewport) = match pane {
            ScrollPane::Versions => (
                self.max_versions,
                h.versions,
                [self.split - 18.0, 81.0, 6.0, (self.height - 89.0).max(24.0)],
                self.height - 83.0,
            ),
            ScrollPane::Notes => (
                self.max_notes,
                h.notes,
                [self.width - 8.0, 52.0, 6.0, (self.height - 60.0).max(24.0)],
                self.height - 44.0,
            ),
        };
        if max <= 0.0 {
            return None;
        }
        let thumb_h = (viewport / (viewport + max) * track[3]).clamp(24.0, track[3]);
        let travel = (track[3] - thumb_h).max(1.0);
        let thumb_y = track[1] + (offset / max).clamp(0.0, 1.0) * travel;
        Some((track, [track[0], thumb_y, track[2], thumb_h], max / travel))
    }
    fn hit_scrollbar(&self, h: &History, point: (f64, f64)) -> Option<ScrollPane> {
        [ScrollPane::Versions, ScrollPane::Notes]
            .into_iter()
            .find(|&pane| {
                self.scrollbar_metrics(h, pane)
                    .is_some_and(|(track, _, _)| {
                        inside([track[0] - 4.0, track[1], track[2] + 8.0, track[3]], point)
                    })
            })
    }
    fn hit_scrollbar_thumb(&self, h: &History, point: (f64, f64)) -> Option<ScrollPane> {
        [ScrollPane::Versions, ScrollPane::Notes]
            .into_iter()
            .find(|&pane| {
                self.scrollbar_metrics(h, pane)
                    .is_some_and(|(_, thumb, _)| {
                        inside([thumb[0] - 4.0, thumb[1], thumb[2] + 8.0, thumb[3]], point)
                    })
            })
    }
    pub fn over_scrollbar(&self, h: &History, point: (f64, f64)) -> bool {
        self.hit_scrollbar_thumb(h, point).is_some()
    }
    pub fn hover_scrollbar(&mut self, h: &History, point: Option<(f64, f64)>) -> bool {
        let next = point.and_then(|pt| self.hit_scrollbar_thumb(h, pt));
        let changed = self.scrollbar.hover != next;
        self.scrollbar.hover = next;
        changed
    }
    pub fn scrollbar_press(&mut self, h: &mut History, point: (f64, f64)) -> bool {
        let Some(pane) = self.hit_scrollbar(h, point) else {
            return false;
        };
        let Some((_, thumb, ratio)) = self.scrollbar_metrics(h, pane) else {
            return false;
        };
        h.stop_scroll();
        let hit_thumb = [thumb[0] - 4.0, thumb[1], thumb[2] + 8.0, thumb[3]];
        if inside(hit_thumb, point) {
            let offset = match pane {
                ScrollPane::Versions => h.versions,
                ScrollPane::Notes => h.notes,
            };
            self.scrollbar.drag = Some((pane, point.1, offset, ratio));
            return true;
        }
        let step = match pane {
            ScrollPane::Versions => (self.height - 83.0) * 0.85,
            ScrollPane::Notes => (self.height - 44.0) * 0.85,
        };
        let delta = if point.1 < thumb[1] { -step } else { step };
        self.apply_pane_scroll(h, pane, delta);
        true
    }
    fn apply_pane_scroll(&self, h: &mut History, pane: ScrollPane, delta: f64) {
        match pane {
            ScrollPane::Versions => {
                let old = h.versions;
                h.versions = (old + delta).clamp(0.0, self.max_versions);
                if h.versions > old && self.max_versions - h.versions <= 120.0 {
                    h.older();
                }
            }
            ScrollPane::Notes => {
                h.notes = (h.notes + delta).clamp(0.0, self.max_notes);
            }
        }
    }
    pub fn scrollbar_drag(&mut self, h: &mut History, y: f64) -> bool {
        let Some((pane, start_y, start_offset, ratio)) = self.scrollbar.drag else {
            return false;
        };
        let delta = (y - start_y) * ratio;
        match pane {
            ScrollPane::Versions => {
                let old = h.versions;
                let next = (start_offset + delta).clamp(0.0, self.max_versions);
                h.versions = next;
                if next > old && self.max_versions - next <= 120.0 {
                    h.older();
                }
                (next - old).abs() > f64::EPSILON
            }
            ScrollPane::Notes => {
                let old = h.notes;
                let next = (start_offset + delta).clamp(0.0, self.max_notes);
                h.notes = next;
                (next - old).abs() > f64::EPSILON
            }
        }
    }
    pub fn scrollbar_release(&mut self) -> bool {
        self.scrollbar.drag.take().is_some()
    }
    pub fn dragging_scrollbar(&self) -> bool {
        self.scrollbar.drag.is_some()
    }
    /// Capture the outgoing Settings pane before it is replaced by the history.
    pub fn set_waves_enabled(&mut self, enabled: bool) {
        self.flags.set(ViewFlags::WAVES_ENABLED, enabled);
        if !enabled {
            self.wave.stop();
            self.pane.stop();
        }
    }
    pub fn enter(&mut self, settings: &RgbaImage, now: Duration, animate: bool) {
        self.set_waves_enabled(animate);
        self.reveal = Some(super::reveal::Reveal::default());
        self.pane.begin(
            (settings, self.scale),
            (Axis::Horizontal, true),
            (now, animate),
        );
        self.wave.stop();
        self.rendered = None;
        self.spring = None;
        self.controls = Controls::default();
        self.scrollbar = ScrollbarState::default();
        self.hovered_link = None;
        self.flags.set(ViewFlags::SCROLLING, false);
        self.max_versions = 0.0;
        self.max_notes = 0.0;
        self.rows.reset();
        self.version_lines.reset();
        self.doc = Document::default();
    }
    /// Transfer focus to the Settings button, then call `paint_back` on its new surface.
    pub fn back(&mut self, h: &mut History, now: Duration, animate: bool) {
        self.reveal = None;
        self.pane.begin(
            (&self.image, self.scale),
            (Axis::Horizontal, false),
            (now, animate),
        );
        h.close();
        self.wave.stop();
        self.controls.moving = false;
        self.scrollbar = ScrollbarState::default();
        self.hovered_link = None;
        self.flags.set(ViewFlags::MOVING, false);
        self.flags.set(ViewFlags::SCROLLING, false);
    }
    pub fn paint_back(&mut self, settings: &mut RgbaImage, dt: f64) {
        self.pane.advance(dt);
        self.pane.paint(settings);
    }
    pub fn moving(&self) -> bool {
        self.flags.has(ViewFlags::MOVING)
            || self.flags.has(ViewFlags::SCROLLING)
            || self.controls.moving
            || self.wave.active()
            || self.pane.active()
            || self
                .reveal
                .as_ref()
                .is_some_and(super::reveal::Reveal::moving)
    }
    pub fn draw(
        &mut self,
        history: &mut History,
        (loc, accent): (&LocaleService, Color),
        timing: (Duration, f64, bool),
    ) -> Result<()> {
        self.frame_arena.reset();
        self.version_lines.reset();
        self.rows.reset();
        let (_, dt, animate) = timing;
        self.advance(dt, animate);
        if animate {
            history.advance_scroll(dt, (self.max_versions, self.max_notes));
        } else {
            history.stop_scroll();
        }
        self.flags
            .set(ViewFlags::OLDER_ENABLED, history.can_load_older());
        self.advance_controls(history, dt, animate);
        let back_focus = history.keyboard_focus == Some(Focus::Back);
        if history.entries.is_empty() {
            self.header(loc, back_focus)?;
            self.empty(history, loc)?;
            self.flags.set(ViewFlags::SCROLLING, false);
        } else {
            self.draw_entries(history, (loc, accent), timing)?;
        }
        self.pane.paint(&mut self.image);
        Ok(())
    }

    fn draw_entries(
        &mut self,
        history: &mut History,
        (loc, accent): (&LocaleService, Color),
        timing: (Duration, f64, bool),
    ) -> Result<()> {
        let (_, dt, animate) = timing;
        let back_focus = history.keyboard_focus == Some(Focus::Back);
        let key = (history.revision, history.selected);
        let reveal_row = self.rendered.is_none() || history.reveal_row;
        let language = loc.current_language();
        if self.rendered != Some(key) || self.language != language {
            self.select_document(history, loc, timing)?;
            self.language = language;
        }
        self.header(loc, back_focus)?;
        self.measure_versions(history, reveal_row)?;
        history.reveal_row = false;
        self.highlight(history, accent, (dt, animate));
        self.rendered = Some(key);
        self.draw_versions(history, loc)?;
        self.draw_notes(history, loc)?;
        self.draw_scrollbars(history);
        self.flags.set(ViewFlags::SCROLLING, history.scrolling());
        Ok(())
    }

    fn advance(&mut self, dt: f64, animate: bool) {
        if !animate {
            self.wave.stop();
            self.pane.stop();
        }
        self.pane.advance(dt);
        self.wave.advance(dt);
        if let Some(reveal) = self.reveal.as_mut() {
            if !animate {
                *reveal = super::reveal::Reveal::default();
            }
            reveal.tick(dt);
        }
    }
    pub fn drag_button(&mut self, hit: &Hit, point: (f64, f64), reduced: bool) -> bool {
        let motion = match hit {
            Hit::Back => &mut self.controls.back,
            Hit::Older => &mut self.controls.older,
            Hit::Version(i) => {
                let Some(row) = self.controls.rows.get_mut(*i) else {
                    return false;
                };
                row
            }
            Hit::Link(_) => return false,
        };
        motion.spring.set(true, true, (motion.now, reduced));
        motion.spring.drag(point)
    }

    fn advance_controls(&mut self, history: &History, dt: f64, animate: bool) {
        let flags = |target: &Hit| PointerFlags {
            hovered: history.hover.as_ref() == Some(target),
            pressed: history.hover.as_ref() == Some(target)
                && history.pressed.as_ref() == Some(target),
            reduced: !animate,
        };
        let mut active =
            self.controls
                .back
                .advance_timed(flags(&Hit::Back), dt, [0.14, 0.18, 0.07, 0.14]);
        if self.flags.has(ViewFlags::OLDER_ENABLED) {
            active |= self.controls.older.advance(flags(&Hit::Older), dt);
        } else {
            self.controls.older = ButtonMotion::default();
        }
        self.controls
            .rows
            .resize(history.entries.len(), ButtonMotion::default());
        for (i, motion) in self.controls.rows.iter_mut().enumerate() {
            active |= motion.advance(flags(&Hit::Version(i)), dt);
        }
        self.controls.moving = active;
    }
    fn header(&mut self, loc: &LocaleService, back_focus: bool) -> Result<()> {
        for pixel in self.image.pixels_mut() {
            *pixel = Rgba([9, 9, 10, 255]);
        }
        let mut surface = canvas(&mut self.image, &mut self.font, self.scale);
        draw_back_button(&mut surface, self.controls.back)?;
        if back_focus {
            crate::menu_motion::draw_curved_rim(
                &mut surface,
                BACK_RECT,
                (8.0, 1.5),
                ([112, 184, 255], 0.92),
            );
        }
        surface.menu_text(
            &loc.get("changelog.title"),
            (42.0, 16.0, self.width - 42.0),
            (18.0, [200; 3]),
        )?;
        surface.fill(
            [0.0, 44.0, self.split - 10.0, self.height - 44.0],
            9.0,
            [22, 22, 23],
        );
        if let Some(reveal) = &self.reveal {
            let (opacity, dy) = reveal.pose(0, true);
            surface.target.opacity = opacity;
            surface.target.origin.1 = dy;
        }
        surface.menu_text(
            &loc.get("changelog.versions"),
            (15.0, 62.565, self.split - 30.0),
            (11.0, [173; 3]),
        )?;
        Ok(())
    }
    fn empty(&mut self, history: &History, loc: &LocaleService) -> Result<()> {
        self.max_versions = 0.0;
        self.max_notes = 0.0;
        self.scrollbar = ScrollbarState::default();
        self.hovered_link = None;
        self.rendered = None;
        self.doc = Document::default();
        self.spring = None;
        self.flags.set(ViewFlags::MOVING, false);
        self.wave.stop();
        let left = self.split + 18.0;
        if history.loading() {
            self.draw_loading(left, loc)?;
        } else if let Some(msg_span) = history.write_error_message(loc, &mut self.frame_arena) {
            let max_w = (self.width - left - 12.0) * self.scale;
            let mut scratch = FrameArena::new();
            let lines_span = self.font.wrap_lines_into(
                self.frame_arena.str(msg_span),
                (max_w, 13.0),
                &mut scratch,
            )?;
            let mut surface = canvas(&mut self.image, &mut self.font, self.scale);
            let mut y = 68.0;
            for &line in scratch.str_spans(lines_span) {
                surface.menu_text(
                    scratch.str(line),
                    (left, y, self.width - left - 12.0),
                    (13.0, [173; 3]),
                )?;
                y += 18.0;
            }
        }
        Ok(())
    }
    fn draw_loading(&mut self, left: f64, loc: &LocaleService) -> Result<()> {
        let mut surface = canvas(&mut self.image, &mut self.font, self.scale);
        for (i, width) in [48.0, 38.0, 60.0, 72.0, 49.0].into_iter().enumerate() {
            let y = 85.0 + 43.0 * f64::from(u32::try_from(i)?);
            surface.fill([15.0, y, width, 9.0], 4.0, [51; 3]);
            surface.fill([15.0, y + 16.0, 56.0, 7.0], 4.0, [51; 3]);
        }
        surface.fill([left, 62.0, 136.0, 22.0], 4.0, [63; 3]);
        surface.menu_text(
            &loc.get("changelog.loading"),
            (left, 98.0, self.width - left - 12.0),
            (13.0, [173; 3]),
        )?;
        surface.fill([left, 115.0, 54.0, 17.0], 4.0, [40; 3]);
        let width = self.width - left - 12.0;
        surface.fill([left, 152.0, width, 1.0], 0.0, [42; 3]);
        for (i, f) in [0.5, 1.0, 0.8, 0.5].into_iter().enumerate() {
            surface.fill(
                [
                    left,
                    177.0 + 22.0 * f64::from(u32::try_from(i)?),
                    width * f,
                    9.0,
                ],
                4.0,
                [40; 3],
            );
        }
        Ok(())
    }
    fn select_document(
        &mut self,
        history: &History,
        loc: &LocaleService,
        (now, dt, animate): (Duration, f64, bool),
    ) -> Result<()> {
        if let Some((_, old)) = self.rendered
            && old != history.selected
            && history.reveal_row
        {
            self.wave.begin(
                (&self.notes, self.scale),
                (Axis::Vertical, history.selected > old),
                (now, animate && self.flags.has(ViewFlags::WAVES_ENABLED)),
            );
            self.wave.advance(dt);
        }
        let entry = &history.entries[history.selected];
        let placeholder;
        let content = if entry.is_installed_only {
            placeholder = loc.get("changelog.currentInstalled");
            &placeholder
        } else {
            &entry.content
        };
        let width = self.width - self.split - 30.0;
        self.hovered_link = None;
        self.doc = if content.trim().is_empty() {
            Document::empty_notes(
                &loc.get("changelog.noNotes"),
                &mut self.font,
                width,
                self.scale,
            )?
        } else {
            Document::layout(content, &mut self.font, (width, self.scale), false)?
        };
        if animate && (history.reveal_row || self.rendered.is_none()) {
            self.reveal_selection(history)?;
        }
        Ok(())
    }
    fn reveal_selection(&mut self, history: &History) -> Result<()> {
        if let Some(reveal) = self.reveal.as_mut() {
            let first = self.rendered.is_none();
            if first
                || self
                    .rendered
                    .is_some_and(|(_, old)| old != history.selected)
            {
                let versions = if first {
                    history.entries.len() + 1 + usize::from(history.next > 0)
                } else {
                    0
                };
                reveal.start(self.doc.blocks + 1, versions)?;
            }
        }
        Ok(())
    }
    fn measure_versions(&mut self, history: &mut History, changed: bool) -> Result<()> {
        let mut y = 0.0;
        let max_w = (self.split - 40.0) * self.scale;
        for (index, entry) in history.entries.iter().enumerate() {
            let lines_span =
                self.font
                    .wrap_lines_into(&entry.label, (max_w, 13.0), &mut self.frame_arena)?;
            let height = version_row_height(entry, lines_span.len())?;
            let _ = self
                .rows
                .push(VersionRow {
                    rect: [5.0, y, self.split - 20.0, height],
                    kind: RowKind::Version(u32::try_from(index)?),
                })
                .ok_or("rows arena overflow")?;
            let _ = self
                .version_lines
                .push(lines_span)
                .ok_or("version_lines arena overflow")?;
            y += height + 2.0;
        }
        if history.next > 0 && history.online {
            let _ = self
                .rows
                .push(VersionRow {
                    rect: [6.0, y + 4.0, self.split - 22.0, 26.0],
                    kind: RowKind::Older,
                })
                .ok_or("rows arena overflow")?;
            y += 34.0;
        }
        self.sync_version_scroll(history, y, changed);
        Ok(())
    }

    fn sync_version_scroll(&mut self, history: &mut History, total_height: f64, changed: bool) {
        let viewport = self.height - 83.0;
        self.max_versions = (total_height - viewport).max(0.0);
        let [_, top, _, height] = self.rows.as_slice()[history.selected].rect;
        let previous = history.versions;
        if changed {
            history.versions = history.versions.max(top + height - viewport).min(top);
        }
        history.versions = history.versions.clamp(0.0, self.max_versions);
        if history.versions > previous && self.max_versions - history.versions <= 120.0 {
            history.older();
            if history.loading() {
                self.flags.set(ViewFlags::OLDER_ENABLED, false);
            }
        }
    }
    fn step_pill(
        &mut self,
        top: f64,
        height: f64,
        (dt, animate): (f64, bool),
    ) -> vnotch_core::foundation::math::NavPillVisual {
        let pill = self.spring.get_or_insert(NavPillSpringState {
            top: top + 1.0,
            bottom: top + height - 1.0,
            top_velocity: 0.0,
            bottom_velocity: 0.0,
            width_scale: 1.0,
            width_velocity: 0.0,
        });
        let (visual, settled) = step_nav_pill(
            pill,
            MenuNavStepInput {
                target_y: top + 1.0,
                item_height: (height - 2.0).max(24.0),
                elapsed_seconds: dt,
                reduced_motion: !animate || self.rendered.is_none(),
            },
        );
        self.flags.set(ViewFlags::MOVING, !settled);
        visual
    }

    fn highlight(&mut self, history: &History, accent: Color, (dt, animate): (f64, bool)) {
        let [x, top, w, height] = self.rows.as_slice()[history.selected].rect;
        let visual = self.step_pill(top, height, (dt, animate));
        let mut surface = canvas(&mut self.image, &mut self.font, self.scale);
        let (opacity, y) = self
            .reveal
            .as_ref()
            .map_or((1.0, 0.0), |r| r.pose(history.selected + 1, true));
        surface.target.opacity = opacity;
        surface.target.origin.1 = y;
        surface.target.clip.top = pixels(77.0, self.scale);
        surface.target.clip.bottom = pixels(self.height - 6.0, self.scale);
        surface.fill(
            [
                x + 1.0 + (w - 2.0) * (1.0 - visual.scale_x) * 0.5,
                77.127 + visual.translate_y - history.versions,
                (w - 2.0) * visual.scale_x,
                (height - 2.0) * visual.scale_y,
            ],
            6.0,
            accent,
        );
    }
    fn draw_older(
        surface: &mut Canvas<'_>,
        loc: &LocaleService,
        rect: Rect,
        (loading, motion): (bool, ButtonMotion),
    ) -> Result<()> {
        let rect = motion.spring.transform(motion.now, 0.986).rect(rect);
        if !loading && (motion.hover_alpha() > 0.0 || motion.press_alpha() > 0.0) {
            let bg = tint(
                tint([26; 3], [40; 3], motion.hover_alpha()),
                [20; 3],
                motion.press_alpha(),
            );
            glass_button_lit(surface, rect, bg, motion.hover_alpha());
        }
        let key = if loading {
            "changelog.loading"
        } else {
            "changelog.olderVersions"
        };
        let [x, y, w, _] = rect;
        let ink = tint([200; 3], WHITE, motion.hover_alpha());
        surface.menu_text(&loc.get(key), (x + 4.0, y + 13.0, w - 8.0), (11.0, ink))?;
        Ok(())
    }

    fn draw_versions(&mut self, history: &History, loc: &LocaleService) -> Result<()> {
        let mut surface = canvas(&mut self.image, &mut self.font, self.scale);
        surface.target.clip.top = pixels(77.0, self.scale);
        surface.target.clip.bottom = pixels(self.height - 6.0, self.scale);
        let controls = &self.controls;
        let frame_arena = &self.frame_arena;
        let version_lines = self.version_lines.as_slice();
        for (index, row) in self.rows.as_mut_slice().iter_mut().enumerate() {
            let (opacity, dy) = self
                .reveal
                .as_ref()
                .map_or((1.0, 0.0), |reveal| reveal.pose(index + 1, true));
            surface.target.opacity = opacity;
            row.rect[1] += 77.127 - history.versions + dy;
            if row.rect[1] + row.rect[3] < 77.0 || row.rect[1] >= self.height - 6.0 {
                continue;
            }
            Self::draw_version_item(
                &mut surface,
                (history, loc, frame_arena, version_lines),
                *row,
                controls,
            )?;
        }
        Ok(())
    }

    fn draw_version_item(
        surface: &mut Canvas<'_>,
        (history, loc, arena, version_lines): (
            &History,
            &LocaleService,
            &FrameArena,
            &[SliceSpan<StrSpan>],
        ),
        row: VersionRow,
        controls: &Controls,
    ) -> Result<()> {
        let RowKind::Version(idx) = row.kind else {
            Self::draw_older(surface, loc, row.rect, (history.loading(), controls.older))?;
            if history.keyboard_focus == Some(Focus::Older) && history.can_load_older() {
                let button = controls.older.spring.transform(controls.older.now, 0.986);
                let rect = button.rect(row.rect);
                draw_focus_rim(surface, rect, button.radius(6.0));
            }
            return Ok(());
        };
        let i = idx as usize;
        let selected = i == history.selected;
        let motion = controls.rows.get(i).copied().unwrap_or_default();
        let button = motion.spring.transform(motion.now, 0.98);
        let rect = button.rect(row.rect);
        let radius = button.radius(6.0);
        if selected && history.keyboard_focus == Some(Focus::Version) {
            draw_focus_rim(surface, rect, radius);
        } else if !selected {
            draw_row_hover(surface, rect, radius, motion);
        }
        Version {
            entry: &history.entries[i],
            loc,
            selected,
        }
        .draw(surface, rect, (arena, version_lines[i]))
    }
    fn draw_notes(&mut self, history: &mut History, loc: &LocaleService) -> Result<()> {
        let entry = &history.entries[history.selected];
        let mut top = 14.0 + 28.64;
        if entry.date.is_some() {
            top += 19.514;
        }
        if entry.is_current || entry.is_latest {
            top += 25.94;
        }
        let start = top + 41.0;
        self.max_notes = (start + self.doc.height + 16.0 - (self.height - 44.0)).max(0.0);
        history.notes = history.notes.clamp(0.0, self.max_notes);
        self.doc_y = start - history.notes;
        self.draw_document(
            history,
            &Version {
                entry,
                loc,
                selected: false,
            },
            top,
        )?;
        self.wave.paint(&mut self.notes);
        image::imageops::replace(
            &mut self.image,
            &self.notes,
            i64::from(pixels(self.split, self.scale)),
            i64::from(pixels(44.0, self.scale)),
        );
        Ok(())
    }
    fn draw_document(&mut self, history: &History, version: &Version<'_>, top: f64) -> Result<()> {
        let width = self.width - self.split - 30.0;
        for p in self.notes.pixels_mut() {
            *p = Rgba([9, 9, 10, 255]);
        }
        let reveal = self
            .reveal
            .as_ref()
            .map_or((1.0, 0.0), |r| r.pose(0, false));
        let overlay = note_overlay(
            self.reveal.as_ref(),
            history,
            (&self.doc, self.hovered_link),
        );
        let title_span =
            format_version_title(version.loc, &version.entry.version, &mut self.frame_arena);
        let mut surface = canvas(&mut self.notes, &mut self.font, self.scale);
        draw_notes_header(
            &mut surface,
            (version, self.frame_arena.str(title_span)),
            (width, top, history.notes),
            reveal,
        )?;
        surface.target.opacity = 1.0;
        surface.target.origin.1 = -history.notes;
        surface.fill([18.0, top + 20.0, width, 1.0], 0.0, [42; 3]);
        self.doc
            .draw_notes(&mut surface, (18.0, top + 41.0), overlay)?;
        Ok(())
    }
    fn draw_scrollbars(&mut self, history: &History) {
        let bars = [ScrollPane::Versions, ScrollPane::Notes].map(|pane| {
            self.scrollbar_metrics(history, pane).map(|(_, thumb, _)| {
                let tint_rgb = if self.scrollbar.drag.is_some_and(|(p, _, _, _)| p == pane) {
                    [154; 3]
                } else if self.scrollbar.hover == Some(pane) {
                    [122; 3]
                } else {
                    [90; 3]
                };
                (thumb, tint_rgb)
            })
        });
        let mut surface = canvas(&mut self.image, &mut self.font, self.scale);
        for (thumb, color) in bars.into_iter().flatten() {
            surface.fill(thumb, 3.0, color);
        }
    }
}

fn version_row_height(entry: &super::ChangelogEntry, line_count: usize) -> Result<f64> {
    Ok(12.0
        + 15.514 * f64::from(u32::try_from(line_count)?)
        + if entry.date.is_some() { 13.13 } else { 0.0 }
        + if entry.is_current || entry.is_latest {
            17.94
        } else {
            0.0
        })
}

fn note_overlay<'a>(
    reveal: Option<&'a super::reveal::Reveal>,
    history: &'a History,
    (doc, hovered_link): (&Document, Option<usize>),
) -> NoteOverlay<'a> {
    let active_link = match &history.hover {
        Some(Hit::Link(url)) => hovered_link
            .filter(|&index| doc.link_info(index).is_some_and(|(u, _)| u == url))
            .map(|index| (index, history.pressed == history.hover)),
        _ => None,
    };
    let focus = match history.keyboard_focus {
        Some(Focus::Link(i)) => Some(i),
        _ => None,
    };
    NoteOverlay {
        reveal,
        active_link,
        focus,
    }
}

fn format_version_title(loc: &LocaleService, version: &str, arena: &mut FrameArena) -> StrSpan {
    let template = loc.get("changelog.version");
    let pushed = if let Some((prefix, suffix)) = template.split_once("{0}") {
        arena.push_fmt(format_args!("{prefix}{version}{suffix}"))
    } else {
        arena.push_str(&template)
    };
    pushed.unwrap_or(StrSpan::EMPTY)
}

fn draw_notes_header(
    surface: &mut Canvas<'_>,
    (version, title): (&Version<'_>, &str),
    (width, top, scroll): (f64, f64, f64),
    (opacity, y): (f64, f64),
) -> Result<()> {
    let Version { loc, entry, .. } = version;
    surface.target.opacity = opacity;
    surface.target.origin.1 = -scroll + y;
    surface.menu_text(title, (18.0, 28.32, width), (24.0, version.color()))?;
    if let Some(iso) = &entry.date {
        let formatted = format_date_stack(iso, loc, true);
        surface.menu_text(formatted.as_str(), (18.0, 54.4, width), (13.0, [153; 3]))?;
    }
    version.badges(surface, (18.0, top - 17.94), false)?;
    Ok(())
}

struct Version<'a> {
    entry: &'a super::ChangelogEntry,
    loc: &'a LocaleService,
    selected: bool,
}
impl Version<'_> {
    fn color(&self) -> Color {
        match (self.entry.prerelease, self.selected) {
            (true, true) => [73, 51, 0],
            (true, false) => [255, 212, 100],
            (false, true) => [16, 61, 37],
            (false, false) => [128, 230, 165],
        }
    }
    fn draw(
        &self,
        surface: &mut Canvas<'_>,
        [x, y, w, _]: Rect,
        (arena, lines): (&FrameArena, SliceSpan<StrSpan>),
    ) -> Result<()> {
        let color = self.color();
        let mut top = y + 6.0;
        for &line in arena.str_spans(lines) {
            surface.menu_text(
                arena.str(line),
                (x + 10.0, top + 7.757, w - 20.0),
                (13.0, color),
            )?;
            top += 15.514;
        }
        if let Some(iso) = &self.entry.date {
            let formatted = format_date_stack(iso, self.loc, false);
            surface.menu_text(
                formatted.as_str(),
                (x + 10.0, top + 6.565, w - 20.0),
                (11.0, if self.selected { [70; 3] } else { [182; 3] }),
            )?;
            top += 13.13;
        }
        self.badges(surface, (x + 10.0, top + 2.0), true)
    }
    fn badges(&self, c: &mut Canvas<'_>, (mut x, y): (f64, f64), compact: bool) -> Result<()> {
        let Self { loc, entry, .. } = self;
        let color = self.color();
        let (pad, height, gap) = if compact {
            (5.0, 15.94, 3.0)
        } else {
            (8.0, 17.94, 6.0)
        };
        for (show, key) in [
            (entry.is_latest, "changelog.latest"),
            (entry.is_current, "changelog.current"),
        ] {
            if !show {
                continue;
            }
            let label = loc.get(key);
            let width = c.font.label(&label, 10.0)?.advance / c.target.scale + pad * 2.0;
            badge_border(c, [x, y, width, height], color);
            c.label(&label, (x + width / 2.0, y + height / 2.0), (10.0, color))?;
            x += width + gap;
        }
        Ok(())
    }
}
fn focus_rank(focus: Focus) -> (u8, usize) {
    match focus {
        Focus::Back => (0, 0),
        Focus::Version => (1, 0),
        Focus::Older => (2, 0),
        Focus::Link(index) => (3, index),
    }
}

fn draw_back_button(surface: &mut Canvas<'_>, back: ButtonMotion) -> Result<()> {
    let button = back.spring.transform(back.now, 0.93);
    let scale = button.scale;
    let rect = button.rect(BACK_RECT);
    let radius = button.radius(8.0);
    surface.fill(rect, radius, [42; 3]);
    surface.fill(
        [rect[0] + 1.0, rect[1] + 1.0, rect[2] - 2.0, rect[3] - 2.0],
        (radius - 1.0).max(0.0),
        [22; 3],
    );
    let hover = back.hover_alpha();
    if hover > 0.0 {
        let saved = surface.target.opacity;
        surface.target.opacity = saved * hover * (18.0 / 255.0);
        surface.fill(rect, radius, WHITE);
        surface.target.opacity = saved;
    }
    let ink = tint([232, 232, 237], WHITE, hover);
    #[allow(
        clippy::cast_possible_truncation,
        reason = "DirectWrite takes font sizes in f32 DIPs"
    )]
    let font_size = (22.0 * scale) as f32;
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5 - scale;
    surface.label("‹", (cx, cy), (font_size, ink))
}

fn draw_focus_rim(surface: &mut Canvas<'_>, rect: Rect, radius: f64) {
    crate::menu_motion::draw_curved_rim(surface, rect, (radius, 1.5), ([112, 184, 255], 0.92));
}

fn draw_row_hover(surface: &mut Canvas<'_>, rect: Rect, radius: f64, m: ButtonMotion) {
    if m.hover_alpha() > 0.0 || m.press_alpha() > 0.0 {
        let hover_bg = tint(
            tint([22, 22, 23], [39, 39, 40], m.hover_alpha()),
            [30, 30, 32],
            m.press_alpha(),
        );
        surface.fill(rect, radius, hover_bg);
    }
}

fn badge_border(c: &mut Canvas<'_>, [x, y, width, height]: Rect, color: Color) {
    // WPF leaves the badge transparent as the selection moves underneath.
    let s = c.target.scale;
    let left = (x + c.target.origin.0) * s;
    let top = (y + c.target.origin.1) * s;
    let radius = 8.0_f64.min(height * 0.5) * s;
    let cx = left + width * s * 0.5;
    let cy = top + height * s * 0.5;
    for row in
        pixels(y + c.target.origin.1 - 0.5, s)..pixels(y + height + c.target.origin.1 + 0.5, s)
    {
        let dy = (f64::from(row) + 0.5 - cy).abs() - (height * s * 0.5 - radius);
        for col in
            pixels(x + c.target.origin.0 - 0.5, s)..pixels(x + width + c.target.origin.0 + 0.5, s)
        {
            let dx = (f64::from(col) + 0.5 - cx).abs() - (width * s * 0.5 - radius);
            let distance =
                (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - radius;
            let coverage = (0.5 - distance).min(0.5 + s + distance).clamp(0.0, 1.0);
            if coverage > 0.0 {
                c.target.blend((col, row), color, coverage);
            }
        }
    }
}

fn parse_date(iso: &str) -> windows_sys::Win32::Foundation::SYSTEMTIME {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    let mut fields = iso
        .split(|ch: char| !ch.is_ascii_digit())
        .filter_map(|n| n.parse::<u16>().ok());
    let mut next = || fields.next().unwrap_or_default();
    SYSTEMTIME {
        wYear: next(),
        wMonth: next(),
        wDay: next(),
        wHour: next(),
        wMinute: next(),
        wSecond: next(),
        ..Default::default()
    }
}
struct StackDate {
    buf: [u8; 256],
    len: usize,
}

impl StackDate {
    fn from_utf16(units: &[u16]) -> Self {
        let mut out = Self {
            buf: [0; 256],
            len: 0,
        };
        let mut ch_buf = [0u8; 4];
        for decoded in char::decode_utf16(units.iter().copied()) {
            let encoded = decoded
                .unwrap_or(char::REPLACEMENT_CHARACTER)
                .encode_utf8(&mut ch_buf);
            let bytes = encoded.as_bytes();
            if out.len + bytes.len() > out.buf.len() {
                break;
            }
            out.buf[out.len..out.len + bytes.len()].copy_from_slice(bytes);
            out.len += bytes.len();
        }
        out
    }

    fn from_str(text: &str) -> Self {
        let mut out = Self {
            buf: [0; 256],
            len: 0,
        };
        let mut cut = text.len().min(out.buf.len());
        while !text.is_char_boundary(cut) {
            cut = cut.saturating_sub(1);
        }
        out.buf[..cut].copy_from_slice(&text.as_bytes()[..cut]);
        out.len = cut;
        out
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

fn encode_culture_stack(loc: &LocaleService) -> [u16; 64] {
    let mut culture = [0u16; 64];
    for (slot, unit) in culture
        .iter_mut()
        .take(63)
        .zip(loc.current_culture().encode_utf16())
    {
        *slot = unit;
    }
    culture
}

fn format_date_stack(iso: &str, loc: &LocaleService, long: bool) -> StackDate {
    use windows_sys::Win32::{
        Foundation::SYSTEMTIME,
        Globalization::{DATE_LONGDATE, DATE_SHORTDATE, GetDateFormatEx},
        System::Time::SystemTimeToTzSpecificLocalTime,
    };
    let utc = parse_date(iso);
    let mut local = SYSTEMTIME::default();
    let mut buf = [0u16; 256];
    let culture = encode_culture_stack(loc);
    let flags = if long { DATE_LONGDATE } else { DATE_SHORTDATE };
    // SAFETY: the API receives a NUL terminated locale and stack-owned buffers of the declared length.
    unsafe {
        if SystemTimeToTzSpecificLocalTime(std::ptr::null(), &raw const utc, &raw mut local) != 0 {
            let n = GetDateFormatEx(
                culture.as_ptr(),
                flags,
                &raw const local,
                std::ptr::null(),
                buf.as_mut_ptr(),
                256,
                std::ptr::null(),
            );
            if let Ok(len) = usize::try_from(n - 1) {
                return StackDate::from_utf16(&buf[..len]);
            }
        }
    }
    StackDate::from_str(iso)
}

fn date(iso: &str, loc: &LocaleService, long: bool) -> String {
    format_date_stack(iso, loc, long).as_str().to_owned()
}
