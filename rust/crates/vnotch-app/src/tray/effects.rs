use super::animation::{back_out_amp, cubic_in, cubic_out, tray_ease_out};
use super::{ChromeMotion, MotionMode, Scroll};
use crate::canvas::layout_count;
use crate::motion::{mix, progress};
use std::collections::{HashMap, HashSet};
use vnotch_core::clipboard::{ClipboardSearchCard, EntryId};
use vnotch_core::foundation::math::{
    ClipboardReflowInput, clipboard_motion_card_delay, clipboard_motion_compute_reflow_offset,
};

#[derive(Clone, Debug)]
pub struct DepartingCard {
    pub card: ClipboardSearchCard,
    pub x: f64,
    start: f64,
    pub opacity: f64,
    pub scale: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CardAnimPose {
    pub opacity: f64,
    pub y: f64,
    pub x_offset: f64,
    pub scale: f64,
}

impl Default for CardAnimPose {
    fn default() -> Self {
        Self {
            opacity: 1.0,
            y: 0.0,
            x_offset: 0.0,
            scale: 1.0,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct CardTrack {
    kind: u8,
    start: f64,
    delay: f64,
    from_x: f64,
    reflow_start: f64,
}

impl CardTrack {
    fn new(kind: u8, start: f64, delay: f64) -> Self {
        Self {
            kind,
            start,
            delay,
            from_x: 0.0,
            reflow_start: 0.0,
        }
    }
}

#[derive(Default)]
enum PendingCards {
    #[default]
    Update,
    Opening(Option<f64>),
    Results,
}

#[derive(Default)]
pub(super) struct CardLifecycle {
    tracks: HashMap<EntryId, CardTrack>,
    departing: Vec<DepartingCard>,
    last_x: HashMap<EntryId, f64>,
    seen_visible: HashSet<EntryId>,
    pending: PendingCards,
    last_now: f64,
}

impl CardLifecycle {
    pub(super) fn apply_pending(
        &mut self,
        (old_cards, cards): (&[ClipboardSearchCard], &[ClipboardSearchCard]),
        (offset, width, now): (f64, f64, f64),
        reduced: bool,
    ) {
        match std::mem::take(&mut self.pending) {
            PendingCards::Opening(start) => {
                if start.is_some_and(|start| now - start < 800.0) && !reduced {
                    self.stagger(cards, now, 60);
                }
                self.record_layout(cards);
                self.tracks.retain(|id, _| self.last_x.contains_key(id));
                self.seen_visible.clear();
            }
            PendingCards::Results => {
                self.settle(cards, &[]);
                if !reduced || now > 0.0 {
                    self.stagger(cards, now, 0);
                }
            }
            PendingCards::Update if now > 0.0 => {
                self.apply_delta((old_cards, cards), (offset, width, now), reduced);
            }
            PendingCards::Update => {}
        }
    }

    pub(super) fn arm_stagger(&mut self) {
        self.pending = PendingCards::Results;
        self.seen_visible.clear();
        self.last_x.clear();
    }

    pub(super) fn settle(&mut self, cards: &[ClipboardSearchCard], visible_ids: &[EntryId]) {
        self.tracks.clear();
        self.departing.clear();
        self.pending = PendingCards::Update;
        self.record_layout(cards);
        self.seen_visible.clear();
        self.seen_visible.extend(visible_ids.iter().copied());
    }

    fn stagger(&mut self, cards: &[ClipboardSearchCard], now: f64, base: i32) {
        self.last_now = now;
        for (index, card) in (0..16).zip(cards) {
            if base > 0 && self.last_x.contains_key(&card.entry.id) {
                continue;
            }
            let delay = clipboard_motion_card_delay(index, index + 1, base);
            self.tracks
                .insert(card.entry.id, CardTrack::new(1, now, f64::from(delay)));
        }
    }

    fn apply_delta(
        &mut self,
        (old_cards, new_cards): (&[ClipboardSearchCard], &[ClipboardSearchCard]),
        (scroll_offset, width, now): (f64, f64, f64),
        reduced: bool,
    ) {
        self.last_now = now;
        if old_cards.is_empty() {
            self.record_layout(new_cards);
            return;
        }
        let new_ids: HashSet<EntryId> = new_cards.iter().map(|c| c.entry.id).collect();
        for (idx, card) in old_cards.iter().enumerate() {
            let x = 21.0 + layout_count(idx) * 222.0 - scroll_offset;
            if !new_ids.contains(&card.entry.id) && x + 210.0 > 14.0 && x < width - 14.0 {
                self.departing.push(DepartingCard {
                    card: card.clone(),
                    x: x + scroll_offset,
                    start: now,
                    opacity: 1.0,
                    scale: 1.0,
                    y: 0.0,
                });
            }
        }
        self.update_survivors_and_arrivals((old_cards, new_cards), (scroll_offset, now), reduced);
    }

    fn update_survivors_and_arrivals(
        &mut self,
        (old_cards, new_cards): (&[ClipboardSearchCard], &[ClipboardSearchCard]),
        (scroll_offset, now): (f64, f64),
        reduced: bool,
    ) {
        let old_ids: HashSet<EntryId> = old_cards.iter().map(|card| card.entry.id).collect();
        let reflow_start = if self.departing.is_empty() {
            now
        } else {
            now + 160.0
        };
        let mut next_x = HashMap::with_capacity(new_cards.len());
        for (idx, card) in new_cards.iter().enumerate() {
            let layout_x = 21.0 + layout_count(idx) * 222.0;
            let id = card.entry.id;
            if !old_ids.contains(&id) {
                self.tracks.insert(id, CardTrack::new(2, now, 0.0));
            } else if !reduced && let Some(&prev_x) = self.last_x.get(&id) {
                self.apply_reflow_track(id, (layout_x, prev_x, scroll_offset, reflow_start));
            }
            next_x.insert(id, layout_x);
        }
        self.last_x = next_x;
    }

    fn apply_reflow_track(
        &mut self,
        id: EntryId,
        (layout_x, prev_x, scroll_offset, now): (f64, f64, f64, f64),
    ) {
        let reflow = clipboard_motion_compute_reflow_offset(&ClipboardReflowInput {
            origin_x: layout_x - scroll_offset,
            rendered_offset_x: 0.0,
            scroll_offset,
            previous_x: prev_x,
            has_previous_layout: true,
            previous_layout_x: prev_x,
            same_transform: true,
        });
        if reflow.should_animate && reflow.offset_x.abs() > 0.5 {
            let entry = self.tracks.entry(id).or_default();
            entry.from_x = reflow.offset_x;
            entry.reflow_start = now;
        }
    }

    pub(super) fn record_layout(&mut self, cards: &[ClipboardSearchCard]) {
        self.last_x.clear();
        for (idx, card) in cards.iter().enumerate() {
            self.last_x
                .insert(card.entry.id, 21.0 + layout_count(idx) * 222.0);
        }
    }

    pub(super) fn sync_viewport(&mut self, visible: &[EntryId], now: f64) {
        self.last_now = now;
        if self.seen_visible.is_empty() {
            self.seen_visible.extend(visible.iter().copied());
            return;
        }
        for &id in visible {
            if self.seen_visible.insert(id) && !self.tracks.contains_key(&id) {
                self.tracks.insert(
                    id,
                    CardTrack {
                        kind: 3,
                        start: now,
                        delay: 0.0,
                        from_x: 0.0,
                        reflow_start: 0.0,
                    },
                );
            }
        }
    }

    fn active(&self) -> bool {
        !self.tracks.is_empty() || !self.departing.is_empty()
    }

    fn step(&mut self, now: f64, reduced: bool) -> bool {
        self.last_now = now;
        if !self.active() {
            return false;
        }
        let depart_dur = if reduced { 80.0 } else { 160.0 };
        self.departing.retain_mut(|ghost| {
            let t = progress(now - ghost.start, depart_dur);
            let eased = tray_ease_out(t);
            ghost.opacity = 1.0 - eased;
            ghost.scale = if reduced { 1.0 } else { mix(1.0, 0.96, eased) };
            ghost.y = if reduced { 0.0 } else { mix(0.0, 6.0, eased) };
            t < 1.0
        });
        self.tracks
            .retain(|_, tr| card_track_alive(tr, now, reduced));
        true
    }

    pub(super) fn pose(&self, id: EntryId, reduced: bool) -> CardAnimPose {
        let Some(tr) = self.tracks.get(&id) else {
            return CardAnimPose::default();
        };
        let now = self.last_now;
        let (opacity, y, scale) = eval_card_track(tr, now, reduced);
        let x_offset = if !reduced && tr.from_x.abs() > 0.5 {
            let frac = tray_ease_out(progress(now - tr.reflow_start, 240.0));
            mix(tr.from_x, 0.0, frac)
        } else {
            0.0
        };
        CardAnimPose {
            opacity: opacity.clamp(0.0, 1.0),
            y,
            x_offset,
            scale,
        }
    }
}

fn card_track_alive(tr: &CardTrack, now: f64, reduced: bool) -> bool {
    if reduced {
        return matches!(tr.kind, 1..=3) && now - tr.start < 80.0;
    }
    let main_alive = match tr.kind {
        1 => now - tr.start < tr.delay + 400.0,
        2 => now - tr.start < 260.0,
        3 => now - tr.start < 180.0,
        _ => false,
    };
    let reflow_alive = tr.from_x.abs() > 0.5 && now - tr.reflow_start < 240.0;
    main_alive || reflow_alive
}

fn eval_card_track(tr: &CardTrack, now: f64, reduced: bool) -> (f64, f64, f64) {
    if reduced {
        let op = if matches!(tr.kind, 1..=3) {
            tray_ease_out(progress(now - tr.start, 80.0))
        } else {
            1.0
        };
        return (op, 0.0, 1.0);
    }
    match tr.kind {
        1 => {
            let elapsed = (now - tr.start - tr.delay).max(0.0);
            let op = tray_ease_out(progress(elapsed, 280.0));
            let dy = mix(18.0, 0.0, back_out_amp(progress(elapsed, 400.0), 0.28));
            (op, dy, 1.0)
        }
        2 => {
            let frac = tray_ease_out(progress(now - tr.start, 260.0));
            (frac, mix(8.0, 0.0, frac), mix(0.96, 1.0, frac))
        }
        3 => {
            let frac = tray_ease_out(progress(now - tr.start, 180.0));
            (frac, mix(6.0, 0.0, frac), 1.0)
        }
        _ => (1.0, 0.0, 1.0),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CopiedPose {
    pub content_opacity: f64,
    pub scrim_opacity: f64,
    pub badge_opacity: f64,
    pub badge_scale: f64,
}

pub(super) fn eval_copied_pose(elapsed: f64, reduced: bool) -> Option<CopiedPose> {
    if elapsed < 0.0 || elapsed >= 1840.0 {
        return None;
    }
    if reduced {
        return (elapsed < 1600.0).then_some(CopiedPose {
            content_opacity: 0.45,
            scrim_opacity: 1.0,
            badge_opacity: 1.0,
            badge_scale: 1.0,
        });
    }
    if elapsed < 1600.0 {
        let scrim = cubic_out(progress(elapsed, 200.0));
        let badge_scale = if elapsed < 130.0 {
            mix(0.70, 1.10, cubic_out(progress(elapsed, 130.0)))
        } else {
            mix(1.10, 1.0, cubic_out(progress(elapsed - 130.0, 90.0)))
        };
        return Some(CopiedPose {
            content_opacity: mix(1.0, 0.45, scrim),
            scrim_opacity: scrim,
            badge_opacity: scrim,
            badge_scale,
        });
    }
    let out = cubic_in(progress(elapsed - 1600.0, 240.0));
    Some(CopiedPose {
        content_opacity: mix(0.45, 1.0, out),
        scrim_opacity: 1.0 - out,
        badge_opacity: 1.0 - out,
        badge_scale: mix(1.0, 0.70, out),
    })
}

#[derive(Default)]
pub(crate) struct TrayFx {
    pub(super) copied_cards: HashMap<EntryId, f64>,
    pub(super) lifecycle: CardLifecycle,
    pub(super) entrance_start: Option<f64>,
    pub(crate) chrome: ChromeMotion,
}

impl TrayFx {
    pub(super) fn reset_transient(&mut self) {
        self.copied_cards.clear();
        self.chrome = ChromeMotion::default();
    }

    pub(super) fn active(&self) -> bool {
        self.lifecycle.active()
            || self.entrance_start.is_some()
            || !self.copied_cards.is_empty()
            || self.chrome.active()
    }

    pub(super) fn mark_copied(&mut self, ids: &[EntryId], now: f64) {
        for &id in ids {
            self.copied_cards.insert(id, now);
        }
    }

    pub(crate) fn scroll_categories_end(
        &mut self,
        scroll: &mut Scroll,
        (category_width, width): (f64, f64),
        (now, mode): (f64, MotionMode),
    ) -> bool {
        if !std::mem::take(&mut self.chrome.scroll_categories_end) {
            return false;
        }
        let limit = (category_width - width + 40.0).max(0.0);
        scroll.scroll_to(limit, now, mode == MotionMode::Reduced);
        true
    }

    pub(super) fn prepare_open(
        &mut self,
        cards: &[ClipboardSearchCard],
        entrance: Option<f64>,
        reduced: bool,
    ) {
        self.entrance_start = entrance;
        let lifecycle = &mut self.lifecycle;
        lifecycle.settle(&[], &[]);
        lifecycle.pending = PendingCards::Opening(entrance);
        if let Some(start) = entrance
            && !reduced
        {
            lifecycle.stagger(cards, start, 60);
        }
        lifecycle.record_layout(cards);
    }

    pub(crate) fn entrance_elapsed(&self, now: f64) -> Option<f64> {
        self.entrance_start.map(|start| now - start)
    }

    pub(crate) fn departing_cards(&self) -> &[DepartingCard] {
        &self.lifecycle.departing
    }

    pub(super) fn step_cards(&mut self, now: f64, reduced: bool) -> bool {
        let mut changed = self.lifecycle.step(now, reduced);
        if let Some(start) = self.entrance_start {
            changed = true;
            if now - start >= if reduced { 80.0 } else { 420.0 } {
                self.entrance_start = None;
            }
        }
        changed
    }

    pub(super) fn step_copied(&mut self, now: f64, reduced: bool) -> bool {
        if self.copied_cards.is_empty() {
            return false;
        }
        let max_ms = if reduced { 1600.0 } else { 1840.0 };
        self.copied_cards.retain(|_, start| now - *start < max_ms);
        true
    }
}
