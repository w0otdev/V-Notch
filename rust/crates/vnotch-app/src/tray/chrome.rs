use super::animation::Ease;
use super::{MotionMode, Tween};
use crate::motion::mix;

#[derive(Clone, Copy, Debug)]
pub struct ChromePose {
    pub drop_border: f64,
    pub search_hint: f64,
    pub clear_opacity: f64,
    pub clear_y: f64,
    pub cards_fade: (f64, f64),
    pub cats_fade: (f64, f64),
    pub search_fade: (f64, f64),
    pub import_progress: Option<f64>,
    pub import_opacity: f64,
    pub import_y: f64,
}

pub(crate) struct ChromeMotion {
    drop_border: Tween,
    search_hint: Tween,
    clear_btn: Tween,
    cards_fade_l: Tween,
    cards_fade_r: Tween,
    cats_fade_l: Tween,
    cats_fade_r: Tween,
    search_fade_l: Tween,
    search_fade_r: Tween,
    import_progress: Option<f64>,
    import_fade: Tween,
    import_active: bool,
    pub scroll_categories_end: bool,
    edges_ready: u8,
}

impl Default for ChromeMotion {
    fn default() -> Self {
        Self {
            drop_border: Tween::settled(1.0),
            search_hint: Tween::settled(1.0),
            clear_btn: Tween::settled(0.0),
            cards_fade_l: Tween::settled(0.0),
            cards_fade_r: Tween::settled(0.0),
            cats_fade_l: Tween::settled(0.0),
            cats_fade_r: Tween::settled(0.0),
            search_fade_l: Tween::settled(0.0),
            search_fade_r: Tween::settled(0.0),
            import_progress: None,
            import_fade: Tween::settled(0.0),
            import_active: false,
            scroll_categories_end: false,
            edges_ready: 0,
        }
    }
}

impl ChromeMotion {
    pub(super) fn sync_controls(
        &mut self,
        (locked, search, has_query): (bool, bool, bool),
        (now, mode): (f64, MotionMode),
    ) {
        self.drop_border
            .retarget_mode(if locked { 0.0 } else { 1.0 }, (now, 180.0), mode);
        let hide_hint = search || has_query;
        self.search_hint
            .retarget_mode(if hide_hint { 0.0 } else { 1.0 }, (now, 140.0), mode);
        self.clear_btn
            .retarget_mode(if has_query { 1.0 } else { 0.0 }, (now, 180.0), mode);
    }

    pub(crate) fn display_pose(
        &self,
        (search, has_query): (bool, bool),
        mode: MotionMode,
    ) -> ChromePose {
        let mut pose = self.pose(has_query, mode);
        let clear_idle = !self.clear_btn.running;
        if clear_idle && has_query && pose.clear_opacity < 0.01 {
            pose.clear_opacity = 1.0;
            pose.clear_y = 0.0;
        }
        if !self.search_hint.running && (search || has_query) {
            pose.search_hint = 0.0;
        }
        pose
    }

    pub(crate) fn set_search_edge_fades(&mut self, mask: u8, now: f64, mode: MotionMode) {
        let left = if (mask & 1) != 0 { 1.0 } else { 0.0 };
        let right = if (mask & 2) != 0 { 1.0 } else { 0.0 };
        self.search_fade_l.retarget_mode(left, (now, 160.0), mode);
        self.search_fade_r.retarget_mode(right, (now, 160.0), mode);
    }

    pub(crate) fn set_import_progress(&mut self, value: Option<f64>, now: f64, mode: MotionMode) {
        if let Some(ratio) = value {
            self.import_progress = Some(ratio.clamp(0.0, 1.0));
            if !self.import_active {
                self.import_active = true;
                let dur = if mode == MotionMode::Reduced {
                    80.0
                } else {
                    380.0
                };
                self.import_fade.retarget_ease(1.0, (now, dur), Ease::Cubic);
            }
        } else if self.import_active {
            self.import_active = false;
            let dur = if mode == MotionMode::Reduced {
                80.0
            } else {
                180.0
            };
            self.import_fade.retarget_ease(0.0, (now, dur), Ease::Cubic);
        }
    }

    pub(super) fn active(&self) -> bool {
        self.drop_border.running
            || self.search_hint.running
            || self.clear_btn.running
            || self.cards_fade_l.running
            || self.cards_fade_r.running
            || self.cats_fade_l.running
            || self.cats_fade_r.running
            || self.search_fade_l.running
            || self.search_fade_r.running
            || self.import_fade.running
    }

    pub(super) fn step(&mut self, now: f64) -> bool {
        let changed = self.drop_border.step(now)
            | self.search_hint.step(now)
            | self.clear_btn.step(now)
            | self.cards_fade_l.step(now)
            | self.cards_fade_r.step(now)
            | self.cats_fade_l.step(now)
            | self.cats_fade_r.step(now)
            | self.search_fade_l.step(now)
            | self.search_fade_r.step(now)
            | self.import_fade.step(now);
        if !self.import_active && !self.import_fade.running && self.import_fade.value <= 0.001 {
            self.import_progress = None;
        }
        changed
    }

    pub(super) fn sync_edges(
        &mut self,
        (cards_off, cards_lim): (f64, f64),
        (cats_off, cats_lim): (f64, f64),
        (now, mode): (f64, MotionMode),
    ) {
        let dur = if self.edges_ready == 0 { 0.0 } else { 160.0 };
        self.edges_ready = 1;
        let target = |show: bool| if show { 1.0 } else { 0.0 };
        self.cards_fade_l
            .retarget_mode(target(cards_off > 1.0), (now, dur), mode);
        self.cards_fade_r.retarget_mode(
            target(cards_lim > 1.0 && cards_off < cards_lim - 1.0),
            (now, dur),
            mode,
        );
        self.cats_fade_l
            .retarget_mode(target(cats_off > 1.0), (now, dur), mode);
        self.cats_fade_r.retarget_mode(
            target(cats_lim > 1.0 && cats_off < cats_lim - 1.0),
            (now, dur),
            mode,
        );
    }

    fn pose(&self, query_non_empty: bool, mode: MotionMode) -> ChromePose {
        let clear_v = self.clear_btn.value.clamp(0.0, 1.0);
        let clear_y = mix(if query_non_empty { 3.0 } else { 6.0 }, 0.0, clear_v);
        let import_opacity = self.import_fade.value.clamp(0.0, 1.0);
        let import_y = if mode == MotionMode::Reduced {
            0.0
        } else {
            mix(6.0, 0.0, import_opacity)
        };
        let pair = |l: &Tween, r: &Tween| (l.value.clamp(0.0, 1.0), r.value.clamp(0.0, 1.0));
        ChromePose {
            drop_border: self.drop_border.value.clamp(0.0, 1.0),
            search_hint: self.search_hint.value.clamp(0.0, 1.0),
            clear_opacity: clear_v,
            clear_y,
            cards_fade: pair(&self.cards_fade_l, &self.cards_fade_r),
            cats_fade: pair(&self.cats_fade_l, &self.cats_fade_r),
            search_fade: pair(&self.search_fade_l, &self.search_fade_r),
            import_progress: self
                .import_progress
                .filter(|_| self.import_active || import_opacity > 0.001),
            import_opacity,
            import_y,
        }
    }
}
