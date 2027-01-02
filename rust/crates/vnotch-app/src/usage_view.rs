//! Account presentation from `AiUsageNotchView` and `AiUsageMotion.Entrance`.
use super::Result;
use super::canvas::{Canvas, Target, WHITE, pixel_bound, rounded_sdf};
use super::clock::{Clip, ClockCanvas};
use super::motion::{
    Curve, Frame, HoverFade, PressBounce, ValueTween, blend_rgb, progress, spline,
};
use super::render::byte;
use super::text::{Font, Weight};
use image::{GrayImage, RgbaImage};
use vnotch_core::ai_usage::{
    AiAccountUsage, AiQuotaWindow, AiQuotaWindowVisual, AiUsageState, CardSummaryInput,
    ClaudeBridgeSetupStatus, ClaudeSetupStateInput, WindowVisualInput, compute_card_summary,
    compute_window_visual, resolve_claude_setup_state, unix_sec_to_utc_ticks,
};
use vnotch_core::glass::gaussian_box_radii;
use vnotch_core::i18n::LocaleService;
use vnotch_core::imaging::blur::{box_blur_horizontal, box_blur_vertical};
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_core::settings::NotchSettings;

// Detail panes follow provider order. Compact meters use the short and weekly buckets.
const COMPACT_BARS: usize = 4;
const BAR_COUNT: usize = COMPACT_BARS * 2;
pub(super) type CompactFlows = [crate::widgets::NumberFlow; COMPACT_BARS];

pub fn motion_reduced(reduced: bool, data: &NotchSettings) -> bool {
    reduced || data.ai_usage_motion_intensity == 0
}

fn motion_strength(reduced: bool, data: &NotchSettings) -> f64 {
    if motion_reduced(reduced, data) {
        0.0
    } else {
        (f64::from(data.ai_usage_motion_intensity) / 100.0).clamp(0.0, 1.0)
    }
}

fn view_delay(ms: f64, strength: f64) -> f64 {
    ((0.65 + 0.35 * strength) * ms).round_ties_even()
}

fn scale_duration(base_ms: f64, strength: f64) -> f64 {
    ((0.65 + 0.35 * strength) * base_ms)
        .round_ties_even()
        .clamp(90.0_f64.min(base_ms), base_ms)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UsagePose {
    pub hover: [f64; 4],
    pub buttons: [crate::motion::ButtonTransform; 4],
    pub refresh_angle: f64,
    pub busy_dim: f64,
    busy_slot: Option<usize>,
    pub cta_pulse: f64,
    pub compact_reveal: Option<f64>,
    pub compact_colors: [Option<[u8; 3]>; 2],
    pub compact_flip: [(f64, f64, f64); 2],
    pub compact_title_dx: f64,
    pub compact_bar_height: Option<f64>,
    pub now: f64,
    pub bar_pct: [Option<f64>; BAR_COUNT],
    pub bar_flash: [f64; BAR_COUNT],
    bar_target: [Option<f64>; BAR_COUNT],
}

impl Default for UsagePose {
    fn default() -> Self {
        Self {
            hover: [0.0; 4],
            buttons: Default::default(),
            refresh_angle: 0.0,
            busy_dim: 1.0,
            busy_slot: None,
            cta_pulse: 1.0,
            compact_reveal: None,
            compact_colors: [None; 2],
            compact_flip: [(0.0, 0.0, 1.0); 2],
            compact_title_dx: 0.0,
            compact_bar_height: None,
            now: 0.0,
            bar_pct: [None; BAR_COUNT],
            bar_flash: [0.0; BAR_COUNT],
            bar_target: [None; BAR_COUNT],
        }
    }
}

impl UsagePose {
    fn busy(&self, slot: usize, action: Action) -> bool {
        action == Action::Refresh && self.busy_slot == Some(slot)
    }

    fn meter(&self, slot: usize, value: Option<f64>) -> (Option<f64>, f64) {
        // Expiry and settings changes can precede the next monitor event.
        if value.is_some() && self.bar_target[slot] == value {
            (self.bar_pct[slot], self.bar_flash[slot])
        } else {
            (value, 0.0)
        }
    }
}

#[derive(Clone, Copy)]
struct QuotaBar {
    tween: ValueTween,
    flash: Option<(f64, f64)>,
    target: f64,
}

#[derive(PartialEq)]
struct QuotaKey {
    bucket: Option<String>,
    label: String,
    duration: Option<i32>,
}

#[derive(Clone, Copy)]
struct ColorFade {
    from: [u8; 3],
    to: [u8; 3],
    started: f64,
    duration: f64,
}

impl ColorFade {
    fn color(self, now: f64) -> [u8; 3] {
        let t = Curve::AppleOut.sample(progress(now - self.started, self.duration));
        blend_rgb(self.from, self.to, t)
    }

    fn animating(self, now: f64) -> bool {
        self.duration > 0.0 && now < self.started + self.duration
    }
}

#[derive(Clone, Copy)]
struct FlipSpring {
    dx: f64,
    dy: f64,
    from_alpha: f64,
    started: f64,
    duration: f64,
}

impl FlipSpring {
    fn sample(self, now: f64) -> (f64, f64, f64) {
        if self.duration <= 0.0 || now >= self.started + self.duration {
            return (0.0, 0.0, 1.0);
        }
        let t = progress(now - self.started, self.duration);
        let ease = super::motion::spring_scale_ease(t);
        let alpha_t = Curve::AppleOut.sample(t);
        (
            self.dx * (1.0 - ease),
            self.dy * (1.0 - ease),
            super::motion::mix(self.from_alpha, 1.0, alpha_t),
        )
    }

    fn animating(self, now: f64) -> bool {
        self.duration > 0.0 && now < self.started + self.duration
    }
}

#[derive(Clone, Copy)]
struct CompactAppearance {
    colors: [[u8; 3]; 2],
    row_y: [Option<f64>; 2],
    title_x: f64,
    bar_height: f64,
    flags: u8,
}

impl CompactAppearance {
    const COMPACT: u8 = 1;
    const USED: u8 = 2;
    const CLAUDE_FIRST: u8 = 4;

    fn from_settings(data: &NotchSettings) -> Self {
        let mut order = [
            (0_usize, data.ai_usage_show_codex),
            (1, data.ai_usage_show_claude),
        ];
        if data.ai_usage_claude_first {
            order.reverse();
        }
        let shown: Vec<usize> = order
            .into_iter()
            .filter(|&(_, v)| v)
            .map(|(i, _)| i)
            .collect();
        let mut row_y = [None; 2];
        if shown.len() == 1 {
            row_y[shown[0]] = Some(if data.ai_usage_show_weekly {
                -32.0
            } else {
                -10.0
            });
        } else if shown.len() == 2 {
            row_y[shown[0]] = Some(-32.0);
            row_y[shown[1]] = Some(12.0);
        }
        let flags = (u8::from(data.ai_usage_compact) * Self::COMPACT)
            | (u8::from(data.ai_usage_show_used_percent) * Self::USED)
            | (u8::from(data.ai_usage_claude_first) * Self::CLAUDE_FIRST);
        Self {
            colors: [bar_color(data, "Codex"), bar_color(data, "Claude")],
            row_y,
            title_x: if data.ai_usage_show_logos { 27.0 } else { 10.0 },
            bar_height: f64::from(data.ai_usage_bar_height),
            flags,
        }
    }
}

fn compact_metric_flip(
    changed: u8,
    curr_flags: u8,
    (now, strength): (f64, f64),
) -> Option<FlipSpring> {
    if changed & (CompactAppearance::USED | CompactAppearance::COMPACT) == 0 {
        return None;
    }
    let metric = changed & CompactAppearance::USED != 0;
    let dy = if metric {
        if curr_flags & CompactAppearance::USED != 0 {
            -5.0
        } else {
            5.0
        }
    } else if curr_flags & CompactAppearance::COMPACT != 0 {
        -3.0
    } else {
        3.0
    };
    Some(FlipSpring {
        dx: 0.0,
        dy,
        from_alpha: if metric { 0.65 } else { 0.90 },
        started: now,
        duration: scale_duration(280.0, strength),
    })
}

fn block_flip_spring(
    (old_y, new_y): (Option<f64>, Option<f64>),
    live: (f64, f64, f64),
    (prev_flags, curr_flags): (u8, u8),
    (now, strength): (f64, f64),
) -> Option<FlipSpring> {
    let new_y = new_y?;
    let Some(old_y) = old_y else {
        return Some(FlipSpring {
            dx: 0.0,
            dy: 14.0,
            from_alpha: 0.0,
            started: now,
            duration: scale_duration(340.0, strength),
        });
    };
    let changed = prev_flags ^ curr_flags;
    let order_changed = changed & CompactAppearance::CLAUDE_FIRST != 0;
    let dy = (old_y + live.1) - new_y;
    if dy.abs() > 0.4 {
        let base = if order_changed { 340.0 } else { 300.0 };
        return Some(FlipSpring {
            dx: live.0,
            dy,
            from_alpha: if order_changed && dy < 0.0 { 0.86 } else { 1.0 },
            started: now,
            duration: scale_duration(base, strength),
        });
    }
    compact_metric_flip(changed, curr_flags, (now, strength))
}

#[derive(Default)]
pub struct UsageMotion {
    hover: [HoverFade; 4],
    press: [PressBounce; 4],
    last_pressed: usize,
    busy_slot: Option<usize>,
    busy_since: Option<f64>,
    compact_reveal_at: Option<f64>,
    compact_colors: [Option<ColorFade>; 2],
    compact_flip: [Option<FlipSpring>; 2],
    compact_title_flip: Option<FlipSpring>,
    compact_bar_height: Option<ValueTween>,
    bars: [Option<QuotaBar>; BAR_COUNT],
    keys: [Option<QuotaKey>; BAR_COUNT],
    bar_duration: Option<f64>,
}

impl UsageMotion {
    pub fn trigger_compact_reveal(&mut self, now: f64, reduced: bool) {
        self.compact_reveal_at = (!reduced).then_some(now);
    }

    pub fn sync_compact_settings(
        &mut self,
        (old, next): (&NotchSettings, &NotchSettings),
        (now, reduced): (f64, bool),
    ) {
        if motion_reduced(reduced, next) {
            self.clear_compact_custom();
            return;
        }
        let strength = motion_strength(reduced, next);
        let prev = CompactAppearance::from_settings(old);
        let curr = CompactAppearance::from_settings(next);
        self.sync_compact_colors(&prev, &curr, (now, strength));
        for i in 0..2 {
            let live = self.compact_flip[i].map_or((0.0, 0.0, 1.0), |f| f.sample(now));
            self.compact_flip[i] = block_flip_spring(
                (prev.row_y[i], curr.row_y[i]),
                live,
                (prev.flags, curr.flags),
                (now, strength),
            );
        }
        self.sync_compact_title_and_bar(&prev, &curr, (now, strength));
    }

    fn clear_compact_custom(&mut self) {
        self.compact_colors = [None; 2];
        self.compact_flip = [None; 2];
        self.compact_title_flip = None;
        self.compact_bar_height = None;
    }

    fn sync_compact_colors(
        &mut self,
        prev: &CompactAppearance,
        curr: &CompactAppearance,
        (now, strength): (f64, f64),
    ) {
        let dur = scale_duration(340.0, strength);
        for i in 0..2 {
            let live = self.compact_colors[i].map_or(prev.colors[i], |f| f.color(now));
            if live != curr.colors[i] {
                self.compact_colors[i] = Some(ColorFade {
                    from: live,
                    to: curr.colors[i],
                    started: now,
                    duration: dur,
                });
            }
        }
    }

    fn sync_compact_title_and_bar(
        &mut self,
        prev: &CompactAppearance,
        curr: &CompactAppearance,
        (now, strength): (f64, f64),
    ) {
        let live_dx = self.compact_title_flip.map_or(0.0, |f| f.sample(now).0);
        let dx = (prev.title_x + live_dx) - curr.title_x;
        if dx.abs() > 0.4 {
            self.compact_title_flip = Some(FlipSpring {
                dx,
                dy: 0.0,
                from_alpha: 1.0,
                started: now,
                duration: scale_duration(300.0, strength),
            });
        }
        let live_h = self
            .compact_bar_height
            .map_or(prev.bar_height, |t| t.value(now));
        if (live_h - curr.bar_height).abs() > 0.1 {
            let mut tween = ValueTween::snap(live_h, Curve::Snappy);
            tween.set(curr.bar_height, now, scale_duration(300.0, strength));
            self.compact_bar_height = Some(tween);
        }
    }

    pub fn hover(&mut self, slot: Option<usize>, now: f64, reduced: bool) -> bool {
        let mut changed = false;
        for (i, fade) in self.hover.iter_mut().enumerate() {
            changed |= fade.set(slot == Some(i), (now, reduced));
        }
        changed
    }

    pub fn hold(&mut self, slot: usize, point: (f64, f64), now: f64, reduced: bool) {
        if self.busy_slot != Some(slot)
            && let Some(bounce) = self.press.get_mut(slot)
        {
            bounce.hold(now, 0.88, reduced);
            bounce.drag(point);
        }
    }

    pub fn drag(&mut self, slot: usize, point: (f64, f64)) -> bool {
        self.press
            .get_mut(slot)
            .is_some_and(|button| button.drag(point))
    }

    pub fn release(&mut self, slot: usize, now: f64) {
        if let Some(button) = self.press.get_mut(slot) {
            button.release(now);
        }
    }

    pub fn press(&mut self, slot: usize, now: f64, reduced: bool) {
        if self.busy_slot == Some(slot) {
            self.release(slot, now);
            return;
        }
        if let Some(bounce) = self.press.get_mut(slot) {
            self.last_pressed = slot;
            bounce.trigger(now, 0.88, reduced);
        }
    }

    fn snap_active(&mut self, now: f64) {
        self.busy_since = None;
        self.press = Default::default();
        self.compact_reveal_at = None;
        self.clear_compact_custom();
        for fade in &mut self.hover {
            if fade.animating(now) || fade.spring(now) != 0.0 {
                let hovered = fade.value(f64::INFINITY) > 0.0;
                fade.reset();
                fade.set(hovered, (now, true));
            }
        }
        for bar in self.bars.iter_mut().flatten() {
            bar.tween = ValueTween::snap(bar.target, Curve::Snappy);
            bar.flash = None;
        }
    }

    pub fn set_busy(&mut self, busy: bool, (now, reduced): (f64, bool)) -> bool {
        let previous = (self.busy_slot, self.busy_since);
        self.busy_slot = busy.then_some(self.busy_slot.unwrap_or(self.last_pressed));
        self.busy_since = (busy && !reduced).then_some(self.busy_since.unwrap_or(now));
        if reduced {
            self.snap_active(now);
        }
        previous != (self.busy_slot, self.busy_since)
    }

    fn provider_windows(
        ready: Option<&AiAccountUsage>,
        show_weekly: bool,
    ) -> ([Option<&AiQuotaWindow>; 2], [Option<&AiQuotaWindow>; 2]) {
        ready.map_or(([None; 2], [None; 2]), |account| {
            let mut visible = visible_windows(account, show_weekly);
            let mut compact = compact_windows(account);
            if !show_weekly {
                compact[1] = None;
            }
            ([visible.next(), visible.next()], compact)
        })
    }

    fn sync_quota_slot(
        &mut self,
        slot: usize,
        (ready, quota, sec): (Option<&AiAccountUsage>, Option<&AiQuotaWindow>, i64),
        (used, now, reduced): (bool, f64, bool),
    ) {
        let key = quota.map(|q| QuotaKey {
            bucket: q.bucket.clone(),
            label: q.label_key.clone(),
            duration: q.duration_minutes,
        });
        if self.keys[slot] != key {
            self.keys[slot] = key;
            self.bars[slot] = None;
        }
        let pct = ready.zip(quota).and_then(|(account, quota)| {
            display_percent(&window_visual(account, quota, sec), used)
        });
        self.update_bar(slot, pct, (now, reduced));
    }

    pub fn sync_quotas(
        &mut self,
        snapshot: &vnotch_rust::sys::m05::ai_usage::AiUsageCombinedSnapshot,
        data: &NotchSettings,
        (now, reduced): (f64, bool),
    ) -> Result<()> {
        let sec = now_seconds()?;
        let strength = motion_strength(reduced, data);
        let reduced = strength <= 0.0;
        if reduced {
            self.snap_active(now);
        }
        self.bar_duration = Some(scale_duration(300.0, strength));
        let timing = (data.ai_usage_show_used_percent, now, reduced);
        let accounts = [snapshot.codex.as_ref(), snapshot.claude.as_ref()];
        for (provider, account) in accounts.into_iter().enumerate() {
            let index = u32::try_from(provider)?;
            let state = provider_state(data, index, account);
            let ready = account.filter(|_| {
                effective_state(index, state, snapshot.claude_bridge) == AiUsageState::Ready
            });
            let (rows, compact) = Self::provider_windows(ready, data.ai_usage_show_weekly);
            for (base, windows) in [(0, rows), (COMPACT_BARS, compact)] {
                for (row, quota) in windows.into_iter().enumerate() {
                    self.sync_quota_slot(base + provider * 2 + row, (ready, quota, sec), timing);
                }
            }
        }
        Ok(())
    }

    fn update_bar(&mut self, slot: usize, pct: Option<f64>, (now, reduced): (f64, bool)) {
        let Some(target) = pct else {
            self.bars[slot] = None;
            return;
        };
        let duration = self.bar_duration.unwrap_or(300.0);
        match &mut self.bars[slot] {
            Some(bar) if !reduced => {
                if (bar.target - target).abs() <= f64::EPSILON {
                    return;
                }
                bar.target = target;
                if (bar.tween.value(now) - target).abs() < 0.1 {
                    bar.tween = ValueTween::snap(target, Curve::Snappy);
                    bar.flash = None;
                } else {
                    bar.tween.set(target, now, duration);
                    bar.flash = Some((now, duration));
                }
            }
            _ => {
                self.bars[slot] = Some(QuotaBar {
                    tween: ValueTween::snap(target, Curve::Snappy),
                    flash: None,
                    target,
                });
            }
        }
    }

    fn compact_custom_animating(&self, now: f64) -> bool {
        self.compact_colors
            .iter()
            .flatten()
            .any(|fade| fade.animating(now))
            || self
                .compact_flip
                .iter()
                .flatten()
                .any(|flip| flip.animating(now))
            || self
                .compact_title_flip
                .is_some_and(|flip| flip.animating(now))
            || self
                .compact_bar_height
                .is_some_and(|tween| tween.animating(now))
    }

    pub fn animating(&self, now: f64) -> bool {
        self.busy_since.is_some()
            || self.compact_reveal_at.is_some_and(|s| now - s < 400.0)
            || self.compact_custom_animating(now)
            || self.hover.iter().any(|fade| fade.animating(now))
            || self.press.iter().any(|bounce| bounce.animating(now))
            || self
                .bars
                .iter()
                .flatten()
                .any(|bar| bar.tween.animating(now))
    }

    fn compact_colors_pose(&self, now: f64) -> [Option<[u8; 3]>; 2] {
        std::array::from_fn(|i| {
            self.compact_colors[i]
                .filter(|fade| fade.animating(now))
                .map(|fade| fade.color(now))
        })
    }

    fn bar_flash_at(&self, i: usize, now: f64) -> f64 {
        self.bars[i]
            .and_then(|bar| bar.flash)
            .map_or(0.0, |(start, duration)| {
                let t = progress(now - start, duration);
                0.24 * (t / 0.32).min((1.0 - t) / 0.68)
            })
    }

    fn compact_flip_values(&self, now: f64) -> [(f64, f64, f64); 2] {
        std::array::from_fn(|i| self.compact_flip[i].map_or((0.0, 0.0, 1.0), |f| f.sample(now)))
    }

    fn compact_bar_height_at(&self, now: f64) -> Option<f64> {
        self.compact_bar_height
            .filter(|t| t.animating(now))
            .map(|t| t.value(now))
    }

    pub fn pose(&self, now: f64) -> UsagePose {
        let refresh_angle = self.busy_since.map_or(0.0, |start| {
            ((now - start).max(0.0) % 800.0) / 800.0 * 360.0
        });
        let cta_pulse = self.busy_since.map_or(1.0, |start| {
            let phase = ((now - start).max(0.0) / 600.0).rem_euclid(2.0);
            1.0 - 0.5 * if phase <= 1.0 { phase } else { 2.0 - phase }
        });
        let compact_reveal = self
            .compact_reveal_at
            .and_then(|s| (now - s < 400.0).then_some((now - s).max(0.0)));
        UsagePose {
            hover: std::array::from_fn(|i| self.hover[i].value(now)),
            buttons: std::array::from_fn(|i| crate::motion::ButtonTransform {
                scale: self.press[i].scale(now, 1.0 + 0.04 * self.hover[i].spring(now)),
                offset: self.press[i].offset(now),
            }),
            refresh_angle,
            busy_dim: if self.busy_slot.is_some() { 0.45 } else { 1.0 },
            busy_slot: self.busy_slot,
            cta_pulse,
            compact_reveal,
            compact_colors: self.compact_colors_pose(now),
            compact_flip: self.compact_flip_values(now),
            compact_title_dx: self.compact_title_flip.map_or(0.0, |f| f.sample(now).0),
            compact_bar_height: self.compact_bar_height_at(now),
            now,
            bar_pct: std::array::from_fn(|i| self.bars[i].map(|bar| bar.tween.value(now))),
            bar_target: std::array::from_fn(|i| self.bars[i].map(|bar| bar.target)),
            bar_flash: std::array::from_fn(|i| self.bar_flash_at(i, now)),
        }
    }
}

#[derive(Default)]
struct BlurScratch {
    pane: RgbaImage,
    scratch: Vec<u8>,
    soft: Vec<u8>,
}

impl BlurScratch {
    fn ensure_pane(&mut self, w: u32, h: u32) -> &mut RgbaImage {
        if self.pane.dimensions() != (w, h) {
            let mut raw = std::mem::take(&mut self.pane).into_raw();
            raw.resize(w as usize * h as usize * 4, 0);
            if let Some(img) = RgbaImage::from_raw(w, h, raw) {
                self.pane = img;
            }
        }
        &mut self.pane
    }

    fn blur_pane(&mut self, sigma: f64, radii: [i32; 3]) -> Result<()> {
        let w = i32::try_from(self.pane.width())?;
        let h = i32::try_from(self.pane.height())?;
        let raw = self.pane.as_mut();
        self.scratch.resize(raw.len(), 0);
        if radii.iter().any(|&r| r > 0) {
            for radius in radii {
                if radius > 0 {
                    let dims = [w, h, radius];
                    box_blur_horizontal(raw, &mut self.scratch, dims)?;
                    box_blur_vertical(&self.scratch, raw, dims)?;
                }
            }
            return Ok(());
        }
        self.soft.resize(raw.len(), 0);
        let dims = [w, h, 1];
        box_blur_horizontal(raw, &mut self.scratch, dims)?;
        box_blur_vertical(&self.scratch, &mut self.soft, dims)?;
        let weight = (1.5 * sigma * sigma).clamp(0.0, 1.0);
        for (dst, &blurred) in raw.iter_mut().zip(&self.soft) {
            *dst = byte(f64::from(*dst) * (1.0 - weight) + f64::from(blurred) * weight);
        }
        Ok(())
    }
}

pub struct UsageView {
    font: Font,
    disabled: String,
    settings: String,
    pub buttons: Vec<(crate::canvas::Rect, Action)>,
    button_slots: Vec<usize>,
    busy_slot: Option<usize>,
    entrance_until: Option<f64>,
    quota_flows: [crate::widgets::NumberFlow; 4],
    reset_flows: [crate::widgets::NumberFlow; 4],
    blur_buf: BlurScratch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Settings,
    Refresh,
}

#[derive(Clone, Copy)]
struct Pane {
    index: u32,
    left: f64,
    width: f64,
}

impl Pane {
    fn header_button(self, (x, y): (f64, f64), scale: f64) -> crate::canvas::Rect {
        let (sx, sy) = crate::motion::liquid_axes(scale);
        [x + (self.width - 28.0) * sx, y, 28.0 * sx, 28.0 * sy]
    }
}

fn panes(data: &NotchSettings) -> impl Iterator<Item = Pane> {
    let mut providers = [
        (0, data.ai_usage_show_codex),
        (1, data.ai_usage_show_claude),
    ];
    if data.ai_usage_claude_first {
        providers.reverse();
    }
    let both = data.ai_usage_show_codex && data.ai_usage_show_claude;
    providers
        .into_iter()
        .filter(|(_, show)| *show)
        .enumerate()
        .map(move |(slot, (index, _))| Pane {
            index,
            left: if slot == 0 { 24.0 } else { 256.5 },
            width: if both { 199.5 } else { 432.0 },
        })
}

fn visible_windows(account: &AiAccountUsage, weekly: bool) -> impl Iterator<Item = &AiQuotaWindow> {
    account
        .windows
        .iter()
        .filter(move |w| weekly || w.duration_minutes != Some(10080))
        .take(2)
}

fn window_visual(account: &AiAccountUsage, quota: &AiQuotaWindow, now: i64) -> AiQuotaWindowVisual {
    compute_window_visual(WindowVisualInput {
        used_percent: quota.used_percent,
        duration_minutes: quota.duration_minutes.unwrap_or_default(),
        has_resets_at: quota.resets_at_unix_sec.is_some(),
        resets_at_utc_ticks: unix_sec_to_utc_ticks(quota.resets_at_unix_sec.unwrap_or_default()),
        has_updated_at: account.updated_at_unix_sec.is_some(),
        updated_at_utc_ticks: unix_sec_to_utc_ticks(
            account.updated_at_unix_sec.unwrap_or_default(),
        ),
        now_utc_ticks: unix_sec_to_utc_ticks(now),
    })
}

fn display_percent(visual: &AiQuotaWindowVisual, used: bool) -> Option<f64> {
    (visual.is_expired == 0).then_some(if used {
        visual.clamped_used_percent
    } else {
        visual.clamped_remaining_percent
    })
}

pub(crate) fn local_label(locale: &LocaleService, seconds: i64, weekday: bool) -> Result<String> {
    use windows_sys::Win32::Globalization::{GetTimeFormatEx, TIME_NOSECONDS};
    let Some(time) = crate::settings_editor::local_system_time(seconds.saturating_mul(1000)) else {
        return Ok("—".into());
    };
    let culture = crate::widgets::calendar_culture(&locale.current_culture());
    let mut buf = [0u16; 96];
    // SAFETY: culture is NUL-terminated and the writable buffer size is in UTF-16 units.
    let len = unsafe {
        GetTimeFormatEx(
            culture.as_ptr(),
            TIME_NOSECONDS,
            &raw const time,
            std::ptr::null(),
            buf.as_mut_ptr(),
            i32::try_from(buf.len())?,
        )
    };
    if len == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let clock = String::from_utf16_lossy(&buf[..usize::try_from(len - 1)?]);
    if weekday {
        let day = crate::widgets::date_label(&time, &culture, "ddd")?;
        return Ok(format!("{day} {clock}"));
    }
    Ok(clock)
}

fn reset_label(
    locale: &LocaleService,
    quota: &AiQuotaWindow,
    visual: &AiQuotaWindowVisual,
) -> Result<String> {
    Ok(match (visual.reset_mode, quota.resets_at_unix_sec) {
        (1, _) => locale.get("aiUsage.expired"),
        (2, _) => locale
            .get("aiUsage.minutes")
            .replace("{0}", &visual.reset_minutes.to_string()),
        (3, _) => locale
            .get("aiUsage.hoursMinutes")
            .replace("{0}", &visual.reset_hours.to_string())
            .replace("{1}", &visual.reset_minutes.to_string()),
        (4, Some(seconds)) => local_label(locale, seconds, true)?,
        _ => "—".into(),
    })
}

fn visible_plan<'a>(
    data: &NotchSettings,
    state: AiUsageState,
    account: Option<&'a AiAccountUsage>,
) -> Option<&'a str> {
    if state != AiUsageState::Ready || !data.ai_usage_show_plan {
        return None;
    }
    account?.plan.as_deref().filter(|s| !s.trim().is_empty())
}

fn compact_windows(account: &AiAccountUsage) -> [Option<&AiQuotaWindow>; 2] {
    use vnotch_core::ai_usage::{AiUsageWindowEntry, resolve_account_windows};
    let Some(first) = account.windows.first() else {
        return [None; 2];
    };
    let entries: Vec<_> = account
        .windows
        .iter()
        .map(|window| AiUsageWindowEntry {
            is_codex_bucket: window.bucket.as_deref() == Some("codex"),
            matches_first_bucket: window.bucket == first.bucket,
            has_duration: window.duration_minutes.is_some(),
            duration_minutes: window.duration_minutes.unwrap_or_default(),
        })
        .collect();
    let (short, long) = resolve_account_windows(&entries);
    [short, long].map(|index| account.windows.get(usize::try_from(index).ok()?))
}

fn plan_name(plan: &str) -> String {
    let plan = plan.trim();
    let lower = plan.to_ascii_lowercase();
    let name = match lower.as_str() {
        "plus" | "pro" | "max" | "free" | "team" | "teams" | "business" | "enterprise" => {
            lower.as_str()
        }
        _ => plan,
    };
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |first| {
        format!("{}{}", first.to_uppercase(), chars.as_str())
    })
}

pub(crate) fn now_seconds() -> Result<i64> {
    let elapsed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    Ok(i64::try_from(elapsed.as_secs())?)
}

pub(crate) fn claude_setup_outcome(
    state: AiUsageState,
    bridge: ClaudeBridgeSetupStatus,
) -> (Action, i32) {
    let (kind, mode) = resolve_claude_setup_state(ClaudeSetupStateInput {
        usage_state: state as i32,
        flags: bridge.setup_flags(),
    });
    let action = if kind == 0 {
        Action::Refresh
    } else {
        Action::Settings
    };
    (action, mode)
}

pub(crate) fn claude_status_text(
    state: AiUsageState,
    bridge: ClaudeBridgeSetupStatus,
    locale: &LocaleService,
) -> String {
    let (_, mode) = claude_setup_outcome(state, bridge);
    match mode {
        1 => locale.get("aiUsage.claudeNotConnected"),
        2 => locale.get("aiUsage.claudeCustomEndpoint"),
        3 => locale.get("aiUsage.claudeExistingStatusLine"),
        _ => locale.get(&format!("aiUsage.state.{state:?}")),
    }
}

fn provider_action(index: u32, state: AiUsageState, bridge: ClaudeBridgeSetupStatus) -> Action {
    if index == 1 {
        return claude_setup_outcome(state, bridge).0;
    }
    let kind = compute_card_summary(CardSummaryInput {
        state: state as i32,
        window_count: 0,
        has_updated_at: false,
        updated_at_utc_ticks: 0,
        now_utc_ticks: 0,
    })
    .action_kind;
    if kind == 0 {
        Action::Refresh
    } else {
        Action::Settings
    }
}

fn effective_state(
    index: u32,
    state: AiUsageState,
    bridge: ClaudeBridgeSetupStatus,
) -> AiUsageState {
    if index == 1 && state == AiUsageState::Ready && bridge.needs_repair {
        AiUsageState::Waiting
    } else {
        state
    }
}

fn empty_state_message(
    index: u32,
    state: AiUsageState,
    bridge: ClaudeBridgeSetupStatus,
    locale: &LocaleService,
) -> String {
    if state == AiUsageState::Disabled {
        return locale.get("aiUsage.state.Disabled");
    }
    if index == 1 {
        return if state == AiUsageState::Ready && !bridge.needs_repair {
            locale.get("aiUsage.chooseProviders")
        } else {
            claude_status_text(state, bridge, locale)
        };
    }
    if state == AiUsageState::Ready {
        locale.get("aiUsage.chooseProviders")
    } else {
        locale.get(&format!("aiUsage.state.{state:?}"))
    }
}

pub fn should_show_account(
    data: &NotchSettings,
    index: u32,
    state: AiUsageState,
    bridge: ClaudeBridgeSetupStatus,
) -> bool {
    let shown = if index == 0 {
        data.ai_usage_show_codex
    } else {
        data.ai_usage_show_claude
    };
    if !shown {
        return false;
    }
    if index != 1 || (state == AiUsageState::Ready && !bridge.needs_repair) {
        return true;
    }
    bridge.is_connected()
        && !bridge.has_custom_api_endpoint
        && matches!(
            state,
            AiUsageState::Waiting
                | AiUsageState::Loading
                | AiUsageState::Unavailable
                | AiUsageState::PrivacyBlocked
        )
}

fn compact_status_key(
    state: AiUsageState,
    bridge: ClaudeBridgeSetupStatus,
) -> Option<&'static str> {
    Some(match state {
        AiUsageState::Waiting if bridge.has_custom_api_endpoint => "aiUsage.apiShort",
        AiUsageState::Waiting if !bridge.is_connected() => "aiUsage.connectShort",
        AiUsageState::Waiting => "aiUsage.activityShort",
        AiUsageState::SignedOut => "aiUsage.signIn",
        AiUsageState::NotInstalled => "aiUsage.statusMissing",
        AiUsageState::Unsupported => "aiUsage.noPlanShort",
        AiUsageState::Unavailable => "aiUsage.refresh",
        _ => return None,
    })
}

fn compact_duration(locale: &LocaleService, window: Option<&AiQuotaWindow>) -> String {
    match window.and_then(|q| q.duration_minutes) {
        None | Some(300) => locale.get("aiUsage.compactFiveHour"),
        Some(n) => locale.get("aiUsage.minutes").replace("{0}", &n.to_string()),
    }
}

fn quota_line(data: &NotchSettings, index: usize) -> (f32, f64) {
    match (data.ai_usage_compact, index == 0) {
        (true, true) => (21.0, 26.0),
        (true, false) => (14.0, 18.0),
        (false, true) => (26.0, 32.0),
        (false, false) => (16.0, 20.0),
    }
}

fn row_padding(data: &NotchSettings) -> f64 {
    let gap = if data.ai_usage_compact { 4.0 } else { 6.0 };
    gap + if data.ai_usage_show_resets { 16.0 } else { 0.0 }
}

fn quota_height(data: &NotchSettings, account: &AiAccountUsage) -> f64 {
    let rows = visible_windows(account, data.ai_usage_show_weekly).count();
    let mut height = if data.ai_usage_compact { 34.0 } else { 38.0 };
    for index in 0..rows {
        if index > 0 {
            height += if data.ai_usage_compact { 8.0 } else { 12.0 };
        }
        height +=
            quota_line(data, index).1 + row_padding(data) + f64::from(data.ai_usage_bar_height);
    }
    if rows == 1 && account.updated_at_unix_sec.is_some() {
        height += 21.0;
    }
    height + 52.0
}

fn expanded_height_for_snapshot(
    data: &NotchSettings,
    island: bool,
    snapshot: &vnotch_rust::sys::m05::ai_usage::AiUsageCombinedSnapshot,
) -> f64 {
    let minimum: f64 = if island { 154.0 } else { 151.0 };
    panes(data)
        .filter_map(|pane| {
            let account = if pane.index == 0 {
                snapshot.codex.as_ref()
            } else {
                snapshot.claude.as_ref()
            }?;
            let state = effective_state(
                pane.index,
                provider_state(data, pane.index, Some(account)),
                snapshot.claude_bridge,
            );
            (state == AiUsageState::Ready).then(|| quota_height(data, account))
        })
        .fold(minimum, f64::max)
}

pub fn expanded_height(view: &crate::motion::MainView) -> f64 {
    let Some(host) = view.usage.as_ref() else {
        return if view.island { 154.0 } else { 151.0 };
    };
    expanded_height_for_snapshot(&view.settings, view.island, &host.snapshot())
}

fn percent_number(locale: &LocaleService, percent: f64) -> Result<String> {
    let mut value = format!("{percent:.1}");
    if value.ends_with(".0") {
        value.truncate(value.len() - 2);
    } else {
        let culture = crate::widgets::calendar_culture(&locale.current_culture());
        let decimal = crate::timer_view::locale_value(
            &culture,
            windows_sys::Win32::Globalization::LOCALE_SDECIMAL,
        )?;
        value = value.replace('.', &decimal);
    }
    Ok(value)
}

struct FlowCtx<'a> {
    flow: &'a mut crate::widgets::NumberFlow,
    now: f64,
    reduced: bool,
}

fn draw_right_piece(
    canvas: &mut Canvas<'_>,
    text: &str,
    (left, y, size): (&mut f64, f64, f32),
) -> Result<()> {
    if !text.is_empty() {
        let advance = canvas.font.label(text, size)?.advance / canvas.target.scale;
        *left -= advance;
        canvas.left(text, (*left, y, advance + 0.1), (size, WHITE))?;
    }
    Ok(())
}

fn draw_percent_piece(
    canvas: &mut Canvas<'_>,
    value: &str,
    (left, y, size): (&mut f64, f64, f32),
    flow: Option<FlowCtx<'_>>,
) -> Result<()> {
    let number = format!("{value}%");
    if let Some(ctx) = flow {
        let decimal = value.chars().find(|ch| !ch.is_ascii_digit()).unwrap_or('.');
        ctx.flow.sync(&number, decimal, (ctx.now, ctx.reduced));
        *left -= ctx
            .flow
            .draw(canvas, (*left, y, size, WHITE), (ctx.now, 2))?;
    } else {
        draw_right_piece(canvas, &number, (left, y, size))?;
    }
    Ok(())
}

fn draw_allowance_flow(
    canvas: &mut Canvas<'_>,
    (locale, data): (&LocaleService, &NotchSettings),
    (percent, size): (Option<f64>, f32),
    (width, y, flow): (f64, f64, Option<FlowCtx<'_>>),
) -> Result<f64> {
    let small = if data.ai_usage_compact { 9.0 } else { 10.0 };
    let mut left = width;
    let Some(percent) = percent else {
        if let Some(ctx) = flow {
            *ctx.flow = crate::widgets::NumberFlow::default();
        }
        draw_right_piece(canvas, "—", (&mut left, y, size))?;
        return Ok(left);
    };
    let value = percent_number(locale, percent)?;
    let key = if data.ai_usage_show_used_percent {
        "aiUsage.used"
    } else {
        "aiUsage.left"
    };
    let format = locale.get(key);
    if let Some((before, after)) = format.split_once("{0}%") {
        draw_right_piece(canvas, after, (&mut left, y, small))?;
        draw_percent_piece(canvas, &value, (&mut left, y, size), flow)?;
        draw_right_piece(canvas, before, (&mut left, y, small))?;
    } else {
        draw_right_piece(
            canvas,
            &format.replace("{0}", &value),
            (&mut left, y, small),
        )?;
    }
    Ok(left)
}

static PROVIDER_ICONS: std::sync::OnceLock<GrayImage> = std::sync::OnceLock::new();

pub(crate) fn provider_icons() -> Result<&'static GrayImage> {
    if let Some(icons) = PROVIDER_ICONS.get() {
        return Ok(icons);
    }
    let rgba = image::load_from_memory(include_bytes!("usage-icons.png"))?.into_rgba8();
    Ok(PROVIDER_ICONS.get_or_init(|| {
        GrayImage::from_fn(rgba.width(), rgba.height(), |x, y| {
            image::Luma([rgba.get_pixel(x, y)[3]])
        })
    }))
}

#[cfg(test)]
pub(crate) fn atlas_initialized() -> bool {
    PROVIDER_ICONS.get().is_some()
}

fn bar_color(data: &NotchSettings, provider: &str) -> [u8; 3] {
    if !data.ai_usage_status_colors {
        let hex = if provider == "Claude" {
            &data.ai_usage_claude_color
        } else {
            &data.ai_usage_codex_color
        };
        if let Some(color) = crate::settings_editor::color(hex) {
            return color;
        }
    }
    crate::settings_view::dialog_palette(&data.accent_color)[0]
}

fn tween_at(now: f64, strength: f64, scaled_delay: f64, duration: f64) -> f64 {
    if strength <= 0.0 {
        return 1.0;
    }
    let scaled_duration = scale_duration(duration, strength);
    if now >= scaled_delay + scaled_duration {
        return 1.0;
    }
    let t = progress(now - scaled_delay, scaled_duration);
    spline(t, (0.22, 0.72), (0.22, 1.0))
}

fn tween(now: f64, strength: f64, delay: f64, duration: f64) -> f64 {
    if strength <= 0.0 {
        return 1.0;
    }
    tween_at(now, strength, view_delay(delay, strength), duration)
}

fn pane_blur_radii(
    enabled: bool,
    (now, strength, delay): (f64, f64, f64),
    scale: f64,
) -> Result<Option<(f64, [i32; 3])>> {
    if !enabled || strength <= 0.0 {
        return Ok(None);
    }
    let scaled_delay = view_delay(40.0 + delay, strength);
    if now >= scaled_delay + scale_duration(300.0, strength) {
        return Ok(None);
    }
    let blur_radius = (3.0 + 7.0 * strength) * (1.0 - tween_at(now, strength, scaled_delay, 300.0));
    if blur_radius < 0.35 {
        return Ok(None);
    }
    let mut radii = [0; 3];
    gaussian_box_radii((blur_radius * scale) / 3.0, 3, &mut radii)?;
    Ok(Some((blur_radius, radii)))
}

fn offscreen_bounds(
    origin: (f64, f64),
    size: (f64, f64),
    pad: f64,
    scale: f64,
) -> Option<(i32, i32, u32, u32)> {
    let x0 = round_to_i32_ties_even(((origin.0 - pad) * scale).floor());
    let y0 = round_to_i32_ties_even(((origin.1 - pad) * scale).floor());
    let x1 = round_to_i32_ties_even(((origin.0 + size.0 + pad) * scale).ceil());
    let y1 = round_to_i32_ties_even(((origin.1 + size.1 + pad) * scale).ceil());
    let w = u32::try_from(x1 - x0).ok()?;
    let h = u32::try_from(y1 - y0).ok()?;
    (w > 0 && h > 0).then_some((x0, y0, w, h))
}

fn copy_region_to_offscreen(
    dst: &RgbaImage,
    clip: Clip,
    buf: &mut RgbaImage,
    (ox, oy): (i32, i32),
) {
    let max_x = clip.right.min(dst.width()).saturating_sub(1);
    let max_y = clip.bottom.min(dst.height()).saturating_sub(1);
    if clip.left > max_x || clip.top > max_y {
        buf.as_mut().fill(0);
        return;
    }
    let (min_x, max_x) = (i64::from(clip.left), i64::from(max_x));
    let (min_y, max_y) = (i64::from(clip.top), i64::from(max_y));
    let (w, h) = buf.dimensions();
    for sy in 0..h {
        let dy = u32::try_from((i64::from(oy) + i64::from(sy)).clamp(min_y, max_y)).unwrap_or(0);
        for sx in 0..w {
            let dx =
                u32::try_from((i64::from(ox) + i64::from(sx)).clamp(min_x, max_x)).unwrap_or(0);
            *buf.get_pixel_mut(sx, sy) = *dst.get_pixel(dx, dy);
        }
    }
}

fn blit_offscreen_rgb(dst: &mut RgbaImage, clip: Clip, src: &RgbaImage, (ox, oy): (i32, i32)) {
    let y0 = clip.top.max(u32::try_from(oy).unwrap_or(0));
    let y1 = clip
        .bottom
        .min(dst.height())
        .min(u32::try_from(oy.saturating_add_unsigned(src.height())).unwrap_or(0));
    let x0 = clip.left.max(u32::try_from(ox).unwrap_or(0));
    let x1 = clip
        .right
        .min(dst.width())
        .min(u32::try_from(ox.saturating_add_unsigned(src.width())).unwrap_or(0));
    for dy in y0..y1 {
        let Ok(sy) = u32::try_from(i64::from(dy) - i64::from(oy)) else {
            continue;
        };
        for dx in x0..x1 {
            let Ok(sx) = u32::try_from(i64::from(dx) - i64::from(ox)) else {
                continue;
            };
            let src_px = src.get_pixel(sx, sy).0;
            dst.get_pixel_mut(dx, dy).0[..3].copy_from_slice(&src_px[..3]);
        }
    }
}

fn sweep_stop(g: f64) -> f64 {
    if g <= 0.25 || g >= 0.85 {
        0.0
    } else if g <= 0.55 {
        (g - 0.25) / 0.30
    } else {
        (0.85 - g) / 0.30
    }
}

fn meter_sweep_state(now: f64, strength: f64, section: f64) -> Option<(f64, f64)> {
    if strength <= 0.0 {
        return None;
    }
    let delay = view_delay(section, strength) + view_delay(65.0, strength);
    let duration = scale_duration(600.0, strength);
    let end = delay + duration;
    if now <= delay || now >= end {
        return None;
    }
    let t = progress(now - delay, duration);
    let travel = -1.0 + 2.0 * spline(t, (0.22, 0.72), (0.22, 1.0));
    if travel <= -0.85 || travel >= 0.75 {
        return None;
    }
    let peak = delay + duration * 0.4;
    let opacity = if now <= peak {
        0.5 * strength * (now / peak)
    } else {
        0.5 * strength * ((end - now) / (end - peak))
    };
    (opacity > 0.0).then_some((travel, opacity))
}

fn pane_entrance_end(
    data: &NotchSettings,
    snapshot: &vnotch_rust::sys::m05::ai_usage::AiUsageCombinedSnapshot,
    pane: Pane,
    strength: f64,
) -> f64 {
    let delay = if (pane.left - 24.0).abs() <= f64::EPSILON {
        0.0
    } else {
        65.0
    };
    let mut end = view_delay(40.0 + delay, strength) + scale_duration(560.0, strength);
    let usage = if pane.index == 0 {
        snapshot.codex.as_ref()
    } else {
        snapshot.claude.as_ref()
    };
    let state = provider_state(data, pane.index, usage);
    let shown = effective_state(pane.index, state, snapshot.claude_bridge);
    let rows = usage
        .filter(|_| shown == AiUsageState::Ready)
        .map_or(0, |a| visible_windows(a, data.ai_usage_show_weekly).count());
    if rows == 0 {
        return end.max(view_delay(180.0 + delay, strength) + scale_duration(440.0, strength));
    }
    let section = delay + if rows > 1 { 180.0 } else { 125.0 };
    end = end.max(view_delay(section, strength) + scale_duration(440.0, strength));
    let meter_delay = view_delay(section, strength) + view_delay(65.0, strength);
    end.max(meter_delay + scale_duration(600.0, strength))
}

// Matches AiUsageMotion.Entrance: pane/section reveals plus delayed meter sweep (up to 910 ms).
fn entrance_end(
    data: &NotchSettings,
    snapshot: &vnotch_rust::sys::m05::ai_usage::AiUsageCombinedSnapshot,
    strength: f64,
) -> f64 {
    if strength <= 0.0 {
        return 0.0;
    }
    if !data.ai_usage_show_codex && !data.ai_usage_show_claude {
        return view_delay(180.0, strength) + scale_duration(440.0, strength);
    }
    let mut end = if data.ai_usage_show_codex && data.ai_usage_show_claude {
        view_delay(100.0, strength) + scale_duration(540.0, strength)
    } else {
        0.0
    };
    for pane in panes(data) {
        end = end.max(pane_entrance_end(data, snapshot, pane, strength));
    }
    end
}

fn sweep_bounds(target: &Target<'_>, [x, y, w, h]: crate::canvas::Rect) -> ([f64; 4], Clip) {
    let scale = target.scale;
    let edges = [
        (x + target.origin.0) * scale,
        (y + target.origin.1) * scale,
        (x + w + target.origin.0) * scale,
        (y + h + target.origin.1) * scale,
    ];
    let clip = Clip {
        left: pixel_bound(edges[0].floor()).max(target.clip.left),
        right: pixel_bound(edges[2].ceil())
            .min(target.clip.right)
            .min(target.image.width()),
        top: pixel_bound(edges[1].floor()).max(target.clip.top),
        bottom: pixel_bound(edges[3].ceil())
            .min(target.clip.bottom)
            .min(target.image.height()),
    };
    (edges, clip)
}

fn paint_meter_sweep(target: &mut Target<'_>, rect: crate::canvas::Rect, timing: (f64, f64, f64)) {
    if rect[2] <= 0.0 || rect[3] <= 0.0 || target.opacity <= 0.0 {
        return;
    }
    let Some((travel, opacity)) = meter_sweep_state(timing.0, timing.1, timing.2) else {
        return;
    };
    let (edges, clip) = sweep_bounds(target, rect);
    let radius = target.scale * (rect[3] * 0.5).min(rect[2] * 0.5);
    let span = edges[2] - edges[0];
    if span <= 0.0 {
        return;
    }
    for row in clip.top..clip.bottom {
        let py = f64::from(row) + 0.5;
        for col in clip.left..clip.right {
            let px = f64::from(col) + 0.5;
            let cov = (0.5 - rounded_sdf((px, py), edges, radius)).clamp(0.0, 1.0);
            let stop = sweep_stop((px - edges[0]) / span - travel);
            if cov > 0.0 && stop > 0.0 {
                target.blend((col, row), WHITE, cov * stop * opacity);
            }
        }
    }
}

struct PaneAssets<'a> {
    icons: &'static GrayImage,
    disabled: &'a str,
    settings: &'a str,
    locale: &'a LocaleService,
}

struct PaneDraw<'a> {
    pane: Pane,
    pos: (f64, f64),
    name: &'static str,
    usage: Option<&'a AiAccountUsage>,
    bridge: ClaudeBridgeSetupStatus,
    delay: f64,
    scale: f64,
    strength: f64,
}

// Stable provider-keyed button slots keep hover/press/busy bound across preview reorders.
fn provider_button_slot(provider_index: u32, is_cta: bool) -> usize {
    (usize::try_from(provider_index).unwrap_or(0) * 2 + usize::from(is_cta)).min(3)
}

struct ButtonList<'a> {
    frame: &'a Frame,
    rects: &'a mut Vec<(crate::canvas::Rect, Action)>,
    slots: &'a mut Vec<usize>,
}

impl ButtonList<'_> {
    fn push(&mut self, rect: crate::canvas::Rect, action: Action, slot: usize) {
        let frame = self.frame;
        let (sx, sy) = crate::motion::liquid_axes(1.0 + frame.usage_scale_delta);
        let pivot_y = 2.0 + (frame.height - 10.0) * 0.5;
        let [x, y, width, height] = rect;
        let rect = [
            240.0 + frame.usage_x + (x - 240.0) * sx,
            pivot_y + (y - pivot_y) * sy,
            width * sx,
            height * sy,
        ];
        self.rects.push((rect, action));
        self.slots.push(slot);
    }
}

fn empty_pane_copy(
    assets: &PaneAssets<'_>,
    item: &PaneDraw<'_>,
    state: AiUsageState,
    action: Action,
) -> (String, String) {
    let message = if state == AiUsageState::Disabled {
        assets.disabled.to_owned()
    } else {
        empty_state_message(item.pane.index, state, item.bridge, assets.locale)
    };
    let caption = if action == Action::Settings {
        assets.settings.to_owned()
    } else {
        assets.locale.get("aiUsage.refresh")
    };
    (message, caption)
}

fn draw_pane_empty(
    canvas: &mut Canvas<'_>,
    buttons: &mut ButtonList<'_>,
    (assets, glass): (&PaneAssets<'_>, bool),
    (item, frame, state, action): (&PaneDraw<'_>, &Frame, AiUsageState, Action),
) -> Result<()> {
    let ease = |delay, duration| tween(frame.usage_time, item.strength, delay, duration);
    let (message, caption) = empty_pane_copy(assets, item, state, action);
    let slot = provider_button_slot(item.pane.index, true);
    let busy = frame.usage.busy(slot, action);
    let cta_pulse = if busy && item.strength > 0.0 {
        frame.usage.cta_pulse
    } else {
        1.0
    };
    let (width, button_y) = UsageView::body(
        canvas,
        (&message, &caption),
        (item.delay, item.scale, frame.usage_alpha, item.strength),
        ease,
        glass,
        (
            item.pane.width,
            frame.usage.hover[slot],
            frame.usage.buttons[slot],
            cta_pulse,
            if busy { frame.usage.busy_dim } else { 1.0 },
        ),
    )?;
    buttons.push(
        frame.usage.buttons[slot].rect([item.pos.0, item.pos.1 + button_y, width, 30.0]),
        action,
        slot,
    );
    Ok(())
}

fn ready_account<'a>(
    item: &PaneDraw<'a>,
    shown: AiUsageState,
    data: &NotchSettings,
) -> Option<&'a AiAccountUsage> {
    item.usage.filter(|account| {
        shown == AiUsageState::Ready
            && visible_windows(account, data.ai_usage_show_weekly)
                .next()
                .is_some()
    })
}

struct UsageFlows<'a> {
    quotas: &'a mut [crate::widgets::NumberFlow; 4],
    resets: &'a mut [crate::widgets::NumberFlow; 4],
    reduced: bool,
}

fn draw_pane_quotas(
    canvas: &mut Canvas<'_>,
    locale: &LocaleService,
    (account, flows): (&AiAccountUsage, &mut UsageFlows<'_>),
    (item, frame, data): (&PaneDraw<'_>, &Frame, &NotchSettings),
) -> Result<()> {
    let ease = |delay, duration| tween(frame.usage_time, item.strength, delay, duration);
    let timing = (
        item.delay,
        frame.usage_time,
        frame.usage_alpha,
        item.strength,
    );
    let slot = usize::try_from(item.pane.index).unwrap_or(0);
    UsageView::quotas(
        canvas,
        locale,
        (account, slot, flows),
        data,
        item.pane.width,
        (timing, &frame.usage),
        ease,
    )
}

fn draw_pane(
    canvas: &mut Canvas<'_>,
    buttons: &mut ButtonList<'_>,
    (assets, flows): (&PaneAssets<'_>, &mut UsageFlows<'_>),
    (item, frame, data): (&PaneDraw<'_>, &Frame, &NotchSettings),
) -> Result<()> {
    let ease = |delay, duration| tween(frame.usage_time, item.strength, delay, duration);
    let index = item.pane.index;
    let state = provider_state(data, index, item.usage);
    let shown = effective_state(index, state, item.bridge);
    let action = provider_action(index, state, item.bridge);
    let slot = provider_button_slot(index, false);
    let header = item.pane.header_button(item.pos, item.scale);
    buttons.push(frame.usage.buttons[slot].rect(header), action, slot);
    canvas.target.opacity = frame.usage_alpha * ease(70.0 + item.delay, 280.0);
    UsageView::header(
        canvas,
        assets.icons,
        (index, item.name),
        item.scale,
        data,
        item.pane,
        visible_plan(data, shown, item.usage),
        (action, &frame.usage, slot),
    )?;
    if let Some(account) = ready_account(item, shown, data) {
        return draw_pane_quotas(canvas, assets.locale, (account, flows), (item, frame, data));
    }
    draw_pane_empty(
        canvas,
        buttons,
        (assets, data.notch_style.eq_ignore_ascii_case("liquidglass")),
        (item, frame, state, action),
    )
}

fn offscreen_target(
    image: &mut RgbaImage,
    origin: (f64, f64),
    scale: f64,
    opacity: f64,
) -> Target<'_> {
    let clip = Clip {
        left: 0,
        top: 0,
        right: image.width(),
        bottom: image.height(),
    };
    Target {
        clip,
        image,
        origin,
        scale,
        opacity,
    }
}

fn draw_blurred_pane(
    canvas: &mut Canvas<'_>,
    buttons: &mut ButtonList<'_>,
    (assets, flows, blur_buf): (&PaneAssets<'_>, &mut UsageFlows<'_>, &mut BlurScratch),
    (item, frame, data, blur): (&PaneDraw<'_>, &Frame, &NotchSettings, (f64, [i32; 3])),
) -> Result<()> {
    let scale = canvas.target.scale;
    let pane_origin = canvas.target.origin;
    let size = (item.pane.width, frame.height.max(151.0));
    let Some((x0, y0, w, h)) = offscreen_bounds(pane_origin, size, blur.0.ceil() + 3.0, scale)
    else {
        return draw_pane(canvas, buttons, (assets, flows), (item, frame, data));
    };
    let buffer = blur_buf.ensure_pane(w, h);
    copy_region_to_offscreen(canvas.target.image, canvas.target.clip, buffer, (x0, y0));
    let origin = (
        pane_origin.0 - f64::from(x0) / scale,
        pane_origin.1 - f64::from(y0) / scale,
    );
    let target = offscreen_target(buffer, origin, scale, canvas.target.opacity);
    let mut offscreen = Canvas {
        target,
        font: canvas.font,
    };
    draw_pane(
        &mut offscreen,
        buttons,
        (assets, flows),
        (item, frame, data),
    )?;
    blur_buf.blur_pane((blur.0 * scale) / 3.0, blur.1)?;
    blit_offscreen_rgb(
        canvas.target.image,
        canvas.target.clip,
        &blur_buf.pane,
        (x0, y0),
    );
    Ok(())
}

#[allow(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "Each provider card draws its staggered layers from the same immutable snapshot"
)]
impl UsageView {
    pub(super) fn animating(&self, now: f64) -> bool {
        self.entrance_until.is_some_and(|end| now < end)
            || self
                .quota_flows
                .iter()
                .chain(&self.reset_flows)
                .any(|flow| flow.animating(now))
    }

    pub(super) fn clear_animations(&mut self) {
        self.entrance_until = None;
        for flow in self.quota_flows.iter_mut().chain(&mut self.reset_flows) {
            flow.finish();
        }
    }

    #[cfg(test)]
    pub(crate) fn trigger_quota_flow_for_test(&mut self, from: &str, to: &str, now: f64) {
        self.quota_flows[0].sync(from, '.', (0.0, true));
        self.quota_flows[0].sync(to, '.', (now, false));
    }

    pub fn button_slot(&self, index: usize) -> Option<usize> {
        self.button_slots.get(index).copied()
    }

    pub fn new(dpi: u32, locale: &LocaleService) -> Result<Self> {
        Ok(Self {
            font: Font::display(dpi, Weight::Bold)?,
            disabled: locale.get("aiUsage.state.Disabled"),
            settings: locale.get("aiUsage.openSettings"),
            buttons: Vec::with_capacity(4),
            button_slots: Vec::with_capacity(4),
            busy_slot: None,
            entrance_until: None,
            quota_flows: std::array::from_fn(|_| crate::widgets::NumberFlow::default()),
            reset_flows: std::array::from_fn(|_| crate::widgets::NumberFlow::default()),
            blur_buf: BlurScratch::default(),
        })
    }

    pub fn draw(
        &mut self,
        target: Target<'_>,
        frame: &Frame,
        view: &super::motion::MainView,
        locale: &LocaleService,
    ) -> Result<()> {
        let mut canvas = Canvas {
            target,
            font: &mut self.font,
        };
        let data = &view.settings;
        let snapshot = view.usage.as_deref().map_or_else(
            Default::default,
            vnotch_rust::sys::m05::ai_usage::AiUsageMonitorHost::snapshot,
        );
        let strength = motion_strength(view.reduced(), data);
        if strength <= 0.0 {
            for flow in self.quota_flows.iter_mut().chain(&mut self.reset_flows) {
                flow.finish();
            }
        }
        let end = if view.target() == vnotch_core::platform::NotchView::AiUsage {
            entrance_end(data, &snapshot, strength)
        } else {
            0.0
        };
        self.entrance_until =
            (end > 0.0 && frame.usage_time < end).then_some(frame.now + (end - frame.usage_time));
        let ease = |delay, duration| tween(frame.usage_time, strength, delay, duration);
        let origin = canvas.target.origin;
        self.buttons.clear();
        self.button_slots.clear();
        let mut buttons = ButtonList {
            frame,
            rects: &mut self.buttons,
            slots: &mut self.button_slots,
        };
        self.busy_slot = frame.usage.busy_slot;
        if !data.ai_usage_show_codex && !data.ai_usage_show_claude {
            canvas.target.origin = (origin.0 + 24.0, origin.1 + 28.0);
            let (width, button_y) = Self::body(
                &mut canvas,
                (&locale.get("aiUsage.chooseProviders"), &self.settings),
                (0.0, 1.0, frame.usage_alpha, strength),
                ease,
                data.notch_style.eq_ignore_ascii_case("liquidglass"),
                (
                    432.0,
                    frame.usage.hover[0],
                    frame.usage.buttons[0],
                    1.0,
                    1.0,
                ),
            )?;
            buttons.push(
                frame.usage.buttons[0].rect([24.0, 28.0 + button_y, width, 30.0]),
                Action::Settings,
                0,
            );
            return Ok(());
        }
        let both = data.ai_usage_show_codex && data.ai_usage_show_claude;
        if both {
            let height = frame.height.max(151.0) - 60.0;
            canvas.target.opacity = frame.usage_alpha * ease(100.0, 280.0);
            canvas.control_fill(
                [239.5, 32.0, 1.0, height * ease(100.0, 540.0)],
                0.0,
                (
                    [24; 3],
                    data.notch_style.eq_ignore_ascii_case("liquidglass"),
                ),
            );
        }
        let assets = PaneAssets {
            icons: provider_icons()?,
            disabled: &self.disabled,
            settings: &self.settings,
            locale,
        };
        let mut flows = UsageFlows {
            quotas: &mut self.quota_flows,
            resets: &mut self.reset_flows,
            reduced: strength <= 0.0,
        };
        for pane in panes(data) {
            let index = pane.index;
            let (name, usage) = if index == 0 {
                ("Codex", snapshot.codex.as_ref())
            } else {
                ("Claude", snapshot.claude.as_ref())
            };
            let first = (pane.left - 24.0).abs() <= f64::EPSILON;
            let delay = if first { 0.0 } else { 65.0 };
            let p = 1.0 - ease(40.0 + delay, 560.0);
            let direction = if !both {
                0.0
            } else if first {
                1.0
            } else {
                -1.0
            };
            let shift = (8.0 + 12.0 * strength) * p * direction;
            let y = 28.0 + (10.0 + 10.0 * strength) * p;
            let scale = 1.0 - 0.04 * strength * p;
            let x =
                pane.left + shift + pane.width / 2.0 * (1.0 - crate::motion::liquid_axes(scale).0);
            canvas.target.origin = (origin.0 + x, origin.1 + y);
            let item = PaneDraw {
                pane,
                pos: (x, y),
                name,
                usage,
                bridge: snapshot.claude_bridge,
                delay,
                scale,
                strength,
            };
            let visible = frame.usage_alpha * ease(70.0 + delay, 280.0) > 0.0;
            let blur = if visible {
                pane_blur_radii(
                    data.enable_blur_effects,
                    (frame.usage_time, strength, delay),
                    canvas.target.scale,
                )?
            } else {
                None
            };
            if let Some(blur) = blur {
                draw_blurred_pane(
                    &mut canvas,
                    &mut buttons,
                    (&assets, &mut flows, &mut self.blur_buf),
                    (&item, frame, data, blur),
                )?;
            } else {
                draw_pane(
                    &mut canvas,
                    &mut buttons,
                    (&assets, &mut flows),
                    (&item, frame, data),
                )?;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn hit(&self, point: (f64, f64)) -> Option<Action> {
        self.hit_index(point).map(|(_, action)| action)
    }

    pub fn hit_index(&self, point: (f64, f64)) -> Option<(usize, Action)> {
        self.buttons
            .iter()
            .zip(&self.button_slots)
            .find(|((rect, action), slot)| {
                !(self.busy_slot == Some(**slot) && *action == Action::Refresh)
                    && crate::settings_view::contains(*rect, point)
            })
            .map(|((_, action), slot)| (*slot, *action))
    }

    fn quotas(
        canvas: &mut Canvas<'_>,
        locale: &LocaleService,
        (account, provider_slot, flows): (&AiAccountUsage, usize, &mut UsageFlows<'_>),
        data: &NotchSettings,
        width: f64,
        ((delay, usage_time, alpha, strength), pose): ((f64, f64, f64, f64), &UsagePose),
        ease: impl Fn(f64, f64) -> f64,
    ) -> Result<()> {
        let now = now_seconds()?;
        let mut top = if data.ai_usage_compact { 34.0 } else { 38.0 };
        let rows = visible_windows(account, data.ai_usage_show_weekly);
        let height = f64::from(data.ai_usage_bar_height);
        for (index, quota) in rows.enumerate() {
            let visual = window_visual(account, quota, now);
            let section = delay + if index == 0 { 125.0 } else { 180.0 };
            canvas.target.opacity = alpha * ease(section, 280.0);
            let y = top + (8.0 + 8.0 * strength) * (1.0 - ease(section, 440.0));
            let pct = display_percent(&visual, data.ai_usage_show_used_percent);
            let label = locale.get(match quota.duration_minutes {
                Some(300) => "aiUsage.fiveHour",
                Some(10080) => "aiUsage.sevenDay",
                _ => &quota.label_key,
            });
            let (number_size, line) = quota_line(data, index);
            let center = y + line / 2.0;
            let bar_slot = (provider_slot * 2 + index).min(3);
            let ctx = FlowCtx {
                flow: &mut flows.quotas[bar_slot],
                now: pose.now,
                reduced: flows.reduced,
            };
            let left = draw_allowance_flow(
                canvas,
                (locale, data),
                (pct, number_size),
                (width, center, Some(ctx)),
            )?;
            canvas.left(
                &label,
                (0.0, center, (left - 6.0).max(0.0)),
                (11.0, [180; 3]),
            )?;
            if data.ai_usage_show_resets {
                let reset = reset_label(locale, quota, &visual)?;
                let rf = &mut flows.resets[bar_slot];
                rf.sync(&reset, '.', (pose.now, flows.reduced));
                if rf.animating(pose.now) {
                    rf.draw(canvas, (0.0, y + line + 9.0, 10.0, [150; 3]), (pose.now, 1))?;
                } else {
                    canvas.left(&reset, (0.0, y + line + 9.0, width), (10.0, [150; 3]))?;
                }
            }
            let bar = y + line + row_padding(data);
            let (shown, flash) = if flows.reduced {
                (pct, 0.0)
            } else {
                pose.meter(bar_slot, pct)
            };
            let fill_color = blend_rgb(bar_color(data, &account.provider), WHITE, flash);
            canvas.control_fill(
                [0.0, bar, width, height],
                height * 0.5,
                (
                    [46; 3],
                    data.notch_style.eq_ignore_ascii_case("liquidglass"),
                ),
            );
            let meter_delay = view_delay(section, strength) + view_delay(65.0, strength);
            let fill = width * shown.unwrap_or_default() / 100.0
                * tween_at(usage_time, strength, meter_delay, 520.0);
            if fill > 0.0 {
                let bar_rect = [0.0, bar, fill, height];
                canvas.fill(bar_rect, height * 0.5, fill_color);
                paint_meter_sweep(
                    &mut canvas.target,
                    bar_rect,
                    (usage_time, strength, section),
                );
            }
            top += line + row_padding(data) + height;
            if index == 0
                && visible_windows(account, data.ai_usage_show_weekly).count() == 1
                && let Some(updated) = account.updated_at_unix_sec
            {
                let text = if visual.is_stale != 0 {
                    locale.get("aiUsage.stale")
                } else {
                    locale
                        .get("aiUsage.updated")
                        .replace("{0}", &local_label(locale, updated, false)?)
                };
                canvas.left(&text, (0.0, top + 14.0, width), (10.0, [150; 3]))?;
            }
            top += if data.ai_usage_compact { 8.0 } else { 12.0 };
        }
        Ok(())
    }

    fn header(
        canvas: &mut Canvas<'_>,
        icons: &GrayImage,
        (index, name): (u32, &str),
        scale: f64,
        data: &NotchSettings,
        pane: Pane,
        plan: Option<&str>,
        (action, pose, slot): (Action, &UsagePose, usize),
    ) -> Result<()> {
        if canvas.target.opacity > 0.0 {
            let width = pane.width;
            let (sx, sy) = crate::motion::liquid_axes(scale);
            let left = if data.ai_usage_show_logos {
                canvas.morph_icon(
                    1.0,
                    (icons, index),
                    (8.0 * sx, 14.0 * sy),
                    (scale, 0.0, WHITE),
                );
                24.0 * sx
            } else {
                0.0
            };
            let size = if data.ai_usage_compact { 12.0 } else { 14.0 };
            canvas.left(name, (left, 13.5 * sy, 145.0), (size, WHITE))?;
            if let Some(plan) = plan.filter(|s| !s.trim().is_empty()) {
                let start = left + canvas.font.label(name, size)?.advance / canvas.target.scale;
                let limit = (width - start - 28.0).clamp(0.0, 84.0);
                canvas.left(
                    &format!(" · {}", plan_name(plan)),
                    (start, 13.5 * sy, limit),
                    (11.0, [180; 3]),
                )?;
            }
            let hover = pose.hover[slot];
            let button = pose.buttons[slot];
            let header = pane.header_button((0.0, 0.0), scale);
            let center = button.point((header[0] + header[2] * 0.5, header[3] * 0.5));
            let saved_all = canvas.target.opacity;
            let busy = pose.busy(slot, action);
            let dim = if busy { pose.busy_dim } else { 1.0 };
            if hover > 0.01 {
                canvas.target.opacity = saved_all * hover * dim;
                canvas.control_fill(
                    button.rect(header),
                    button.radius(crate::motion::ButtonTransform::scaled(scale).radius(8.0)),
                    (
                        [30; 3],
                        data.notch_style.eq_ignore_ascii_case("liquidglass"),
                    ),
                );
            }
            canvas.target.opacity = saved_all * dim;
            let icon_scale = scale * button.scale;
            if action == Action::Settings {
                canvas.morph_icon(1.0, (icons, 2), center, (icon_scale, 0.0, WHITE));
            } else {
                let angle = if busy && data.ai_usage_motion_intensity > 0 {
                    pose.refresh_angle
                } else {
                    0.0
                };
                draw_refresh_icon(canvas, center, icon_scale, angle);
            }
            canvas.target.opacity = saved_all;
        }
        Ok(())
    }
    fn body(
        canvas: &mut Canvas<'_>,
        (disabled, settings): (&str, &str),
        (delay, scale, alpha, strength): (f64, f64, f64, f64),
        ease: impl Fn(f64, f64) -> f64,
        glass: bool,
        (pane_width, hover, button, cta_pulse, dim): (
            f64,
            f64,
            crate::motion::ButtonTransform,
            f64,
            f64,
        ),
    ) -> Result<(f64, f64)> {
        let section = |i: f64| 70.0 + delay + 55.0 * i;
        let row_y =
            |i, base| (base + (8.0 + 8.0 * strength) * (1.0 - ease(section(i), 440.0))) * scale;
        canvas.target.opacity = alpha * ease(section(1.0), 280.0);
        if canvas.target.opacity > 0.0 {
            canvas.left(
                disabled,
                (0.0, row_y(1.0, 46.3), pane_width),
                (12.0, [180; 3]),
            )?;
        }
        canvas.target.opacity = alpha * ease(section(2.0), 280.0) * dim * (1.0 - 0.22 * hover);
        let width = (canvas.font.label(settings, 11.0)?.advance / canvas.target.scale + 20.0)
            .clamp(44.0, pane_width);
        let button_y = row_y(2.0, 69.0);
        if canvas.target.opacity > 0.0 {
            let rect = button.rect([0.0, button_y, width, 30.0]);
            let bg = blend_rgb([30; 3], [46; 3], hover);
            canvas.control_fill(rect, button.radius(8.0), (bg, glass));
            let saved = canvas.target.opacity;
            canvas.target.opacity = saved * cta_pulse;
            canvas.left(
                settings,
                (
                    10.0 + button.offset.0,
                    button_y + 13.5 + button.offset.1,
                    width - 19.9,
                ),
                (11.0, WHITE),
            )?;
            canvas.target.opacity = saved;
        }

        Ok((width, button_y))
    }
}

fn draw_refresh_icon(canvas: &mut Canvas<'_>, center: (f64, f64), scale: f64, angle_deg: f64) {
    let mut pen = ClockCanvas {
        image: canvas.target.image,
        clip: canvas.target.clip,
        center: (
            (canvas.target.origin.0 + center.0) * canvas.target.scale,
            (canvas.target.origin.1 + center.1) * canvas.target.scale,
        ),
        scale: canvas.target.scale * scale,
        opacity: canvas.target.opacity,
    };
    let radius = 5.4;
    pen.stroke_arc(radius, (angle_deg + 30.0, 285.0), (1.7, WHITE));
    let theta = (angle_deg - 45.0).to_radians();
    let (sin, cos) = theta.sin_cos();
    let tip = (radius * cos - 2.3 * sin, radius * sin + 2.3 * cos);
    let outer = (
        (radius + 2.7) * cos + 1.8 * sin,
        (radius + 2.7) * sin - 1.8 * cos,
    );
    let inner = (
        (radius - 2.7) * cos + 1.8 * sin,
        (radius - 2.7) * sin - 1.8 * cos,
    );
    pen.fill_rounded_polygon(&[tip, outer, inner], 0.35, WHITE);
}

pub fn compact(
    canvas: &mut Canvas<'_>,
    (view, frame): (&crate::motion::MainView, &Frame),
    locale: &LocaleService,
    flows: &mut CompactFlows,
) -> Result<()> {
    let data = &view.settings;
    let snapshot = view.usage.as_deref().map_or_else(
        Default::default,
        vnotch_rust::sys::m05::ai_usage::AiUsageMonitorHost::snapshot,
    );
    let pose = (!motion_reduced(view.reduced(), data)).then_some(&frame.usage);
    compact_accounts_pose(
        canvas,
        (data, locale),
        (
            snapshot.codex.as_ref(),
            snapshot.claude.as_ref(),
            snapshot.claude_bridge,
        ),
        (pose, Some(flows)),
    )
}

pub fn example_height(data: &NotchSettings) -> f64 {
    let count = u32::from(data.ai_usage_show_codex) + u32::from(data.ai_usage_show_claude);
    let row = if data.ai_usage_compact { 38.0 } else { 46.0 };
    let rows = if count == 1 && data.ai_usage_show_weekly {
        2
    } else {
        count.max(1)
    };
    34.0 + f64::from(rows) * (row + f64::from(data.ai_usage_bar_height))
}

fn example_title(
    canvas: &mut Canvas<'_>,
    data: &NotchSettings,
    (index, name, plan): (u32, &str, &str),
    (y, expanded, title_dx): (f64, bool, f64),
) -> Result<()> {
    let compact = data.ai_usage_compact;
    let left = if data.ai_usage_show_logos {
        canvas.icon(
            (provider_icons()?, index),
            (16.0, y),
            (if compact { 0.5 } else { 0.6 }, 0.0, WHITE),
        );
        27.0
    } else {
        10.0
    };
    let size = if compact { 10.0 } else { 11.0 };
    canvas.left(name, (left + title_dx, y, 59.0), (size, WHITE))?;
    if expanded && data.ai_usage_show_plan && !plan.is_empty() {
        let plan_size = size - 1.0;
        let width = (canvas.font.label(plan, plan_size)?.advance / canvas.target.scale).min(70.0);
        canvas.left(plan, (140.0 - width, y, width + 0.1), (plan_size, [179; 3]))?;
    }
    Ok(())
}

fn example_label(locale: &LocaleService, used: bool, amount: i32) -> (i32, String) {
    let percent = if used { amount } else { 100 - amount };
    let key = if used { "aiUsage.used" } else { "aiUsage.left" };
    let allowance = locale.get(key).replace("{0}", &percent.to_string());
    (percent, allowance)
}

fn example_bar(
    canvas: &mut Canvas<'_>,
    allowance: &str,
    (y, size): (f64, f32),
    (percent, height, ink, compact, glass): (i32, f64, [u8; 3], bool, bool),
) -> Result<f64> {
    let width = canvas.font.label(allowance, size - 2.0)?.advance / canvas.target.scale;
    canvas.left(
        allowance,
        (140.0 - width.min(64.0), y, 64.0),
        (size - 2.0, WHITE),
    )?;
    let top = y + if compact { 8.0 } else { 10.0 };
    canvas.control_fill([10.0, top, 130.0, height], height / 2.0, ([46; 3], glass));
    canvas.fill(
        [10.0, top, f64::from(percent) * 1.3, height],
        height / 2.0,
        ink,
    );
    Ok(top + height)
}

fn example_summary(
    canvas: &mut Canvas<'_>,
    (data, locale): (&NotchSettings, &LocaleService),
    (plan, weekly_used): (&str, i32),
    (y, size): (f64, f32),
) -> Result<()> {
    let summary_size = size - 2.0;
    let mut left_width = 130.0;
    if data.ai_usage_show_weekly {
        let week_pct = if data.ai_usage_show_used_percent {
            weekly_used
        } else {
            100 - weekly_used
        };
        let week = format!("{} {week_pct}%", locale.get("aiUsage.compactSevenDay"));
        let advance =
            (canvas.font.label(&week, summary_size)?.advance / canvas.target.scale).min(left_width);
        canvas.left(
            &week,
            (140.0 - advance, y, advance + 0.1),
            (summary_size, [179; 3]),
        )?;
        left_width = (left_width - advance - 6.0).max(0.0);
    }
    let duration = locale.get("aiUsage.compactFiveHour");
    let left = if data.ai_usage_show_plan {
        format!("{plan} · {duration}")
    } else {
        duration
    };
    canvas.left(&left, (10.0, y, left_width), (summary_size, [179; 3]))
}

fn example_rows(
    canvas: &mut Canvas<'_>,
    (data, locale): (&NotchSettings, &LocaleService),
    (name, plan, used): (&str, &str, [i32; 2]),
    (mut y, expanded): (f64, bool),
) -> Result<f64> {
    let (compact, height, ink) = (
        data.ai_usage_compact,
        f64::from(data.ai_usage_bar_height),
        bar_color(data, name),
    );
    let size = if compact { 10.0 } else { 11.0 };
    let glass = data.notch_style.eq_ignore_ascii_case("liquidglass");
    if !expanded {
        let (percent, allowance) = example_label(locale, data.ai_usage_show_used_percent, used[0]);
        y = example_bar(
            canvas,
            &allowance,
            (y, size),
            (percent, height, ink, compact, glass),
        )? + 9.0;
        example_summary(canvas, (data, locale), (plan, used[1]), (y, size))?;
        return Ok(y + if compact { 21.0 } else { 27.0 });
    }
    for (key, amount) in [
        ("aiUsage.compactFiveHour", used[0]),
        ("aiUsage.compactSevenDay", used[1]),
    ] {
        let (percent, allowance) = example_label(locale, data.ai_usage_show_used_percent, amount);
        canvas.left(&locale.get(key), (10.0, y, 50.0), (size - 1.0, [179; 3]))?;
        y = example_bar(
            canvas,
            &allowance,
            (y, size),
            (percent, height, ink, compact, glass),
        )? + 16.0;
    }
    Ok(y)
}

// Same fixed allowances as AiUsageStatWidget.PresentExample, independent of account state.
pub fn example(
    canvas: &mut Canvas<'_>,
    data: &NotchSettings,
    locale: &LocaleService,
) -> Result<()> {
    let mut providers = [
        (0, "Codex", "Plus", data.ai_usage_show_codex, [11, 2]),
        (1, "Claude", "Pro", data.ai_usage_show_claude, [37, 21]),
    ];
    if data.ai_usage_claude_first {
        providers.reverse();
    }
    if !data.ai_usage_show_codex && !data.ai_usage_show_claude {
        return canvas.left(
            &locale.get("aiUsage.chooseProviders"),
            (10.0, 10.0, 130.0),
            (11.0, WHITE),
        );
    }
    let expanded =
        data.ai_usage_show_weekly && data.ai_usage_show_codex != data.ai_usage_show_claude;
    let mut y = 8.0;
    for (index, name, plan, visible, used) in providers {
        if !visible {
            continue;
        }
        example_title(canvas, data, (index, name, plan), (y, expanded, 0.0))?;
        if expanded {
            y += 17.0;
        }
        y = example_rows(canvas, (data, locale), (name, plan, used), (y, expanded))?;
    }
    Ok(())
}

struct CompactSlot<'a> {
    index: u32,
    order: u32,
    name: &'a str,
    account: Option<&'a AiAccountUsage>,
    state: AiUsageState,
    bridge: ClaudeBridgeSetupStatus,
    pose: Option<&'a UsagePose>,
    y: f64,
    single_account: bool,
}

fn compact_stagger(pose: Option<&UsagePose>, order: u32, strength: f64) -> (f64, f64, f64) {
    let Some(elapsed) = pose
        .filter(|_| strength > 0.0)
        .and_then(|p| p.compact_reveal)
    else {
        return (0.0, 1.0, 1.0);
    };
    let delay = 35.0 * f64::from(order);
    let arrival = |dur| Curve::AppleOut.sample(progress(elapsed - delay, dur));
    let dy = (3.0 + 7.0 * strength) * (1.0 - arrival(220.0));
    let alpha = arrival(180.0);
    let duration = scale_duration(300.0, strength);
    let bar_scale = Curve::Snappy.sample(progress(elapsed - delay, duration));
    (dy, alpha, bar_scale)
}

pub fn compact_accounts(
    canvas: &mut Canvas<'_>,
    data: &NotchSettings,
    locale: &LocaleService,
    accounts: (
        Option<&AiAccountUsage>,
        Option<&AiAccountUsage>,
        ClaudeBridgeSetupStatus,
    ),
) -> Result<()> {
    compact_accounts_pose(canvas, (data, locale), accounts, (None, None))
}

fn compact_accounts_pose(
    canvas: &mut Canvas<'_>,
    (data, locale): (&NotchSettings, &LocaleService),
    (codex, claude, bridge): (
        Option<&AiAccountUsage>,
        Option<&AiAccountUsage>,
        ClaudeBridgeSetupStatus,
    ),
    (pose, mut flows): (Option<&UsagePose>, Option<&mut CompactFlows>),
) -> Result<()> {
    let mut rows = [(0, "Codex", codex), (1, "Claude", claude)];
    if data.ai_usage_claude_first {
        rows.reverse();
    }
    let shown: Vec<_> = rows
        .into_iter()
        .map(|(index, name, account)| (index, name, account, provider_state(data, index, account)))
        .filter(|&(index, _, _, state)| should_show_account(data, index, state, bridge))
        .collect();
    if shown.is_empty() {
        return canvas.left(
            &locale.get("aiUsage.chooseProviders"),
            (0.0, 0.0, 130.0),
            (11.0, WHITE),
        );
    }
    let single_account = shown.len() == 1;
    let mut y = if single_account { -10.0 } else { -32.0 };
    for (order, (index, name, account, state)) in shown.into_iter().enumerate() {
        let slot = CompactSlot {
            index,
            order: u32::try_from(order).unwrap_or(0),
            name,
            account,
            state,
            bridge,
            pose,
            y,
            single_account,
        };
        compact_provider(canvas, (data, locale), &slot, flows.as_deref_mut())?;
        y += 44.0;
    }
    Ok(())
}

fn compact_non_ready(
    canvas: &mut Canvas<'_>,
    data: &NotchSettings,
    locale: &LocaleService,
    (state, bridge, y): (AiUsageState, ClaudeBridgeSetupStatus, f64),
) -> Result<()> {
    let h = f64::from(data.ai_usage_bar_height);
    let size = if data.ai_usage_compact { 12.0 } else { 16.0 };
    let status_glyph = if state == AiUsageState::Loading {
        "…"
    } else {
        "—"
    };
    let glyph_w = canvas.font.label(status_glyph, size)?.advance / canvas.target.scale;
    canvas.left(
        status_glyph,
        (140.0 - glyph_w, y, glyph_w + 0.1),
        (size, WHITE),
    )?;
    let top = y + if data.ai_usage_compact { 8.0 } else { 10.0 };
    canvas.control_fill(
        [10.0, top, 130.0, h],
        h / 2.0,
        (
            [46; 3],
            data.notch_style.eq_ignore_ascii_case("liquidglass"),
        ),
    );
    let msg = compact_status_key(state, bridge).map_or_else(
        || locale.get(&format!("aiUsage.state.{state:?}")),
        |key| locale.get(key),
    );
    let summary_size = if data.ai_usage_compact { 8.5 } else { 9.5 };
    canvas.left(&msg, (10.0, top + h + 8.0, 130.0), (summary_size, [179; 3]))
}

fn compact_flip_pose(pose: Option<&UsagePose>, index: u32) -> (f64, f64, f64) {
    pose.and_then(|p| p.compact_flip.get(usize::try_from(index).ok()?))
        .copied()
        .unwrap_or((0.0, 0.0, 1.0))
}

fn compact_provider_body(
    canvas: &mut Canvas<'_>,
    (data, locale, flows): (&NotchSettings, &LocaleService, Option<&mut CompactFlows>),
    slot: &CompactSlot<'_>,
    (y, expanded, bar_scale): (f64, bool, f64),
) -> Result<()> {
    let shown_state = effective_state(slot.index, slot.state, slot.bridge);
    let ready = slot.account.filter(|_| shown_state == AiUsageState::Ready);
    let windows = ready.map_or([None; 2], compact_windows);
    let title_dx = slot.pose.map_or(0.0, |p| p.compact_title_dx);
    let plan = visible_plan(data, shown_state, slot.account).map_or_else(String::new, plan_name);
    example_title(
        canvas,
        data,
        (slot.index, slot.name, &plan),
        (y, expanded, title_dx),
    )?;
    if let Some(account) = ready {
        return compact_quotas(
            canvas,
            (account, windows, slot.index, slot.pose),
            (data, locale, flows),
            (y, expanded, bar_scale),
        );
    }
    let bridge = if slot.index == 1 {
        slot.bridge
    } else {
        ClaudeBridgeSetupStatus::default()
    };
    compact_non_ready(canvas, data, locale, (shown_state, bridge, y))
}

fn compact_provider(
    canvas: &mut Canvas<'_>,
    (data, locale): (&NotchSettings, &LocaleService),
    slot: &CompactSlot<'_>,
    flows: Option<&mut CompactFlows>,
) -> Result<()> {
    let strength = (f64::from(data.ai_usage_motion_intensity) / 100.0).clamp(0.0, 1.0);
    let (dy, fade, bar_scale) = compact_stagger(slot.pose, slot.order, strength);
    let (shift_h, shift_v, flip_alpha) = compact_flip_pose(slot.pose, slot.index);
    let total_fade = fade * flip_alpha;
    if total_fade <= 0.001 {
        return Ok(());
    }
    let shown_state = effective_state(slot.index, slot.state, slot.bridge);
    let ready = slot.account.filter(|_| shown_state == AiUsageState::Ready);
    let expanded = slot.single_account
        && shown_state == AiUsageState::Ready
        && data.ai_usage_show_weekly
        && ready.is_some_and(|a| compact_windows(a).iter().any(Option::is_some));
    let y = (if expanded { -32.0 } else { slot.y }) + dy + shift_v;
    let saved = (canvas.target.opacity, canvas.target.origin.0);
    canvas.target.opacity = saved.0 * total_fade;
    canvas.target.origin.0 = saved.1 + shift_h;
    let result = compact_provider_body(
        canvas,
        (data, locale, flows),
        slot,
        (y, expanded, bar_scale),
    );
    (canvas.target.opacity, canvas.target.origin.0) = saved;
    result
}

fn compact_values(
    account: &AiAccountUsage,
    windows: [Option<&AiQuotaWindow>; 2],
    used: bool,
) -> Result<[Option<f64>; 2]> {
    let now = now_seconds()?;
    Ok(windows
        .map(|q| q.and_then(|quota| display_percent(&window_visual(account, quota, now), used))))
}

fn draw_compact_bar(
    canvas: &mut Canvas<'_>,
    (top, height, bar_scale): (f64, f64, f64),
    (value, base_ink): (Option<f64>, [u8; 3]),
    (pose, slot, glass): (Option<&UsagePose>, usize, bool),
) {
    canvas.control_fill([10.0, top, 130.0, height], height / 2.0, ([46; 3], glass));
    let (shown, flash) = pose.map_or((value, 0.0), |p| p.meter(COMPACT_BARS + slot, value));
    let ink = blend_rgb(base_ink, WHITE, flash);
    if let Some(shown) = shown {
        let fill = shown * 1.3 * bar_scale.clamp(0.0, 1.0);
        if fill > 0.0 {
            canvas.fill([10.0, top, fill, height], height / 2.0, ink);
        }
    }
}

fn draw_compact_label(
    canvas: &mut Canvas<'_>,
    (locale, data): (&LocaleService, &NotchSettings),
    (index, primary): (usize, Option<&AiQuotaWindow>),
    center: f64,
) -> Result<()> {
    let label = if index == 0 {
        compact_duration(locale, primary)
    } else {
        locale.get("aiUsage.compactSevenDay")
    };
    let label_size = if data.ai_usage_compact { 9.0 } else { 10.0 };
    canvas.left(&label, (10.0, center, 50.0), (label_size, [179; 3]))
}

fn compact_flow_ctx<'a>(
    flows: Option<&'a mut CompactFlows>,
    slot: usize,
    pose: Option<&UsagePose>,
) -> Option<FlowCtx<'a>> {
    flows.map(|values| FlowCtx {
        flow: &mut values[slot],
        now: pose.map_or(0.0, |p| p.now),
        reduced: pose.is_none(),
    })
}

fn compact_quota_style(
    data: &NotchSettings,
    provider_name: &str,
    provider: u32,
    pose: Option<&UsagePose>,
) -> (f64, [u8; 3]) {
    let h = pose
        .and_then(|p| p.compact_bar_height)
        .unwrap_or_else(|| f64::from(data.ai_usage_bar_height));
    let ink = pose
        .and_then(|p| {
            p.compact_colors
                .get(usize::try_from(provider).ok()?)
                .copied()
                .flatten()
        })
        .unwrap_or_else(|| bar_color(data, provider_name));
    (h, ink)
}

fn compact_quotas(
    canvas: &mut Canvas<'_>,
    (account, windows, provider, pose): (
        &AiAccountUsage,
        [Option<&AiQuotaWindow>; 2],
        u32,
        Option<&UsagePose>,
    ),
    (data, locale, mut flows): (&NotchSettings, &LocaleService, Option<&mut CompactFlows>),
    (y, expanded, bar_scale): (f64, bool, f64),
) -> Result<()> {
    let (h, base_ink) = compact_quota_style(data, &account.provider, provider, pose);
    let values = compact_values(account, windows, data.ai_usage_show_used_percent)?;
    let mut center = if expanded { y + 17.0 } else { y };
    let size = if data.ai_usage_compact { 12.0 } else { 16.0 };
    let base_slot = usize::try_from(provider).unwrap_or(0) * 2;
    for (index, value) in values.into_iter().enumerate() {
        if expanded {
            draw_compact_label(canvas, (locale, data), (index, windows[0]), center)?;
        }
        let slot = (base_slot + index).min(COMPACT_BARS - 1);
        let flow = compact_flow_ctx(flows.as_deref_mut(), slot, pose);
        draw_allowance_flow(canvas, (locale, data), (value, size), (140.0, center, flow))?;
        let top = center + if data.ai_usage_compact { 8.0 } else { 10.0 };
        draw_compact_bar(
            canvas,
            (top, h, bar_scale),
            (value, base_ink),
            (
                pose,
                slot,
                data.notch_style.eq_ignore_ascii_case("liquidglass"),
            ),
        );
        if !expanded {
            return compact_summary(
                canvas,
                (data, locale),
                (account, windows[0]),
                (values, top + h + 8.0),
            );
        }
        center = top + h + 16.0;
    }
    Ok(())
}

fn compact_summary(
    canvas: &mut Canvas<'_>,
    (data, locale): (&NotchSettings, &LocaleService),
    (account, primary): (&AiAccountUsage, Option<&AiQuotaWindow>),
    (values, y): ([Option<f64>; 2], f64),
) -> Result<()> {
    let size = if data.ai_usage_compact { 8.5 } else { 9.5 };
    let mut width = 130.0;
    if data.ai_usage_show_weekly {
        let percent = match values[1] {
            Some(n) => format!("{}%", percent_number(locale, n)?),
            None => "—".to_owned(),
        };
        let week = format!("{} {percent}", locale.get("aiUsage.compactSevenDay"));
        let advance = (canvas.font.label(&week, size)?.advance / canvas.target.scale).min(width);
        canvas.left(&week, (140.0 - advance, y, advance + 0.1), (size, [179; 3]))?;
        width = (width - advance - 6.0).max(0.);
    }
    let summary = match primary {
        None => locale.get("aiUsage.chooseProviders"),
        Some(_) if values[0].is_none() => locale.get("aiUsage.waitingShort"),
        Some(quota) => {
            let duration = compact_duration(locale, Some(quota));
            let plan = visible_plan(data, account.state, Some(account));
            plan.map_or_else(
                || duration.clone(),
                |s| format!("{} · {duration}", plan_name(s)),
            )
        }
    };
    canvas.left(&summary, (10.0, y, width), (size, [179; 3]))
}

pub fn provider_state(
    data: &NotchSettings,
    index: u32,
    account: Option<&AiAccountUsage>,
) -> AiUsageState {
    let track = if index == 0 {
        data.track_codex_usage
    } else {
        data.track_claude_usage
    };
    if !data.enable_ai_usage_monitoring || !track {
        AiUsageState::Disabled
    } else if index == 0 && (data.enable_local_only_mode || !data.allow_online_ai) {
        AiUsageState::PrivacyBlocked
    } else {
        account.map_or(AiUsageState::Loading, |a| a.state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_selection_separates_buckets_and_never_promotes_weekly() {
        let mut account = AiAccountUsage::with_state("Codex", AiUsageState::Ready);
        for (bucket, minutes) in [
            ("other", 300),
            ("codex", 10080),
            ("codex", 120),
            ("codex", 300),
        ] {
            account.windows.push(AiQuotaWindow {
                label_key: "aiUsage.primary".into(),
                used_percent: 25.,
                resets_at_unix_sec: None,
                duration_minutes: Some(minutes),
                bucket: Some(bucket.into()),
            });
        }
        let indices =
            |a: &AiAccountUsage| compact_windows(a).map(|w| w.and_then(|q| q.duration_minutes));
        assert_eq!(indices(&account), [Some(300), Some(10080)]);
        account.windows.truncate(3);
        assert_eq!(indices(&account), [Some(120), Some(10080)]);
        account.windows.truncate(2);
        assert_eq!(indices(&account), [None, Some(10080)]);
        account.windows.clear();
        assert_eq!(indices(&account), [None, None]);
    }

    #[test]
    fn stale_plan_is_hidden_after_tracking_or_online_access_is_revoked() {
        let mut data = NotchSettings {
            enable_ai_usage_monitoring: true,
            track_codex_usage: true,
            enable_local_only_mode: false,
            allow_online_ai: true,
            ai_usage_show_plan: true,
            ..Default::default()
        };
        let mut account = AiAccountUsage::with_state("Codex", AiUsageState::Ready);
        account.plan = Some("plus".into());
        let shown = |d: &NotchSettings| {
            visible_plan(d, provider_state(d, 0, Some(&account)), Some(&account))
        };
        assert_eq!(shown(&data), Some("plus"));
        data.enable_local_only_mode = true;
        assert_eq!(shown(&data), None);
        data.enable_local_only_mode = false;
        data.track_codex_usage = false;
        assert_eq!(shown(&data), None);
        data.track_codex_usage = true;
        data.ai_usage_show_plan = false;
        assert_eq!(shown(&data), None);
    }

    #[test]
    fn rendered_actions_follow_the_live_layout_at_each_dpi() -> Result<()> {
        use crate::{Layout, motion::MainView, render::Renderer};
        use vnotch_core::platform::NotchView;
        for dpi in [96, 120, 144] {
            let mut view = MainView::new(Layout {
                island: false,
                widget: true,
            })?;
            let mut renderer = Renderer::new(dpi, false)?;
            view.navigate(NotchView::Media, 0.0);
            view.frame(1000.0);
            view.navigate(NotchView::AiUsage, 1100.0);
            for (codex, claude) in [(true, true), (false, true), (false, false)] {
                view.settings.ai_usage_show_codex = codex;
                view.settings.ai_usage_show_claude = claude;
                view.settings.enable_ai_usage_monitoring = false;
                renderer.configure(&view.settings);
                let frame = view.frame(2100.0);
                renderer.draw(&frame, &Default::default(), &view)?;
                assert_eq!(
                    renderer.usage_hit((209.5, 42.0)),
                    codex.then_some(Action::Settings)
                );
                assert_eq!(
                    renderer.usage_hit((442.0, 42.0)),
                    claude.then_some(Action::Settings)
                );
                assert_eq!(renderer.usage_hit((32.0, 106.0)), Some(Action::Settings));
                assert_eq!(
                    renderer.usage_hit((260.0, 106.0)),
                    (codex && claude).then_some(Action::Settings)
                );
            }
        }
        Ok(())
    }

    #[test]
    fn provider_order_width_and_action_targets_follow_visibility() {
        let mut data = NotchSettings {
            ai_usage_claude_first: true,
            enable_ai_usage_monitoring: false,
            ..Default::default()
        };
        let both: Vec<_> = panes(&data).collect();
        assert_eq!(both.len(), 2);
        assert_eq!(
            (both[0].index, both[0].left, both[0].width),
            (1, 24.0, 199.5)
        );
        assert_eq!((both[1].index, both[1].left), (0, 256.5));
        assert!(crate::settings_view::contains(
            both[0].header_button((both[0].left, 28.0), 1.0),
            (209.5, 42.0)
        ));
        data.ai_usage_show_codex = false;
        let single: Vec<_> = panes(&data).collect();
        assert_eq!(single.len(), 1);
        assert_eq!(
            (single[0].index, single[0].left, single[0].width),
            (1, 24.0, 432.0)
        );
        assert!(!crate::settings_view::contains(
            single[0].header_button((single[0].left, 28.0), 1.0),
            (209.5, 42.0)
        ));
        assert!(crate::settings_view::contains(
            single[0].header_button((single[0].left, 28.0), 1.0),
            (442.0, 42.0)
        ));
        data.ai_usage_show_claude = false;
        assert_eq!(panes(&data).count(), 0);
    }

    #[test]
    fn weekly_filter_precedes_the_two_row_limit_and_expiry_clears_the_bar() -> Result<()> {
        let mut account = AiAccountUsage::with_state("Codex", AiUsageState::Ready);
        for minutes in [10080, 300, 120] {
            account.windows.push(AiQuotaWindow {
                label_key: "aiUsage.primary".into(),
                used_percent: 12.5,
                resets_at_unix_sec: Some(200),
                duration_minutes: Some(minutes),
                bucket: None,
            });
        }
        let rows: Vec<_> = visible_windows(&account, false).collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].duration_minutes, Some(300));
        assert_eq!(rows[1].duration_minutes, Some(120));
        assert_eq!(visible_windows(&account, true).count(), 2);
        let expired = window_visual(&account, rows[0], 200);
        assert_eq!(display_percent(&expired, false), None);
        let locale = LocaleService::new(&[]);
        locale.set_language("en");
        assert_eq!(
            reset_label(&locale, rows[0], &expired)?,
            locale.get("aiUsage.expired")
        );
        let active = window_visual(&account, rows[0], 80);
        assert_eq!(display_percent(&active, false), Some(87.5));
        assert_eq!(display_percent(&active, true), Some(12.5));
        assert_eq!(
            reset_label(&locale, rows[0], &active)?,
            locale.get("aiUsage.minutes").replace("{0}", "2")
        );
        assert_eq!(plan_name("  TEAMS "), "Teams");
        assert_eq!(plan_name("myPlan"), "MyPlan");
        Ok(())
    }

    #[test]
    fn privacy_blocks_codex_and_preserves_local_claude_status() {
        let mut data = NotchSettings {
            enable_ai_usage_monitoring: true,
            enable_local_only_mode: true,
            ..Default::default()
        };
        let account = AiAccountUsage::with_state("Claude", AiUsageState::Waiting);
        assert_eq!(provider_state(&data, 0, None), AiUsageState::PrivacyBlocked);
        assert_eq!(
            provider_state(&data, 1, Some(&account)),
            AiUsageState::Waiting
        );
        data.track_claude_usage = false;
        assert_eq!(
            provider_state(&data, 1, Some(&account)),
            AiUsageState::Disabled
        );
    }

    #[test]
    fn staggered_rows_settle_before_the_page_stops_redrawing() {
        for delay in [40.0, 105.0, 70.0, 125.0, 180.0, 245.0] {
            assert_eq!(tween(0.0, 0.75, delay, 280.0), 0.0);
            assert_eq!(tween(620.0, 0.75, delay, 280.0), 1.0);
        }
        assert_eq!(tween(620.0, 0.75, 105.0, 560.0), 1.0);
        assert!(tween(620.0, 1.0, 310.0, 520.0) < 1.0);
        assert_eq!(tween(830.0, 1.0, 310.0, 520.0), 1.0);
        assert!(tween(450.0, 1.0, 310.0, 520.0) < 1.0);
        assert!(tween(100.0, 0.75, 70.0, 280.0) > 0.0);
        assert_eq!(tween(100.0, 0.75, 135.0, 280.0), 0.0);
    }

    fn connected_bridge() -> ClaudeBridgeSetupStatus {
        ClaudeBridgeSetupStatus {
            has_settings_file: true,
            has_status_line: true,
            matches_bridge_command: true,
            has_custom_api_endpoint: false,
            needs_repair: false,
        }
    }

    #[test]
    fn claude_waiting_actions_and_messages_follow_bridge_modes() {
        let locale = LocaleService::new(&[]);
        locale.set_language("en");
        let connected = connected_bridge();
        let api = ClaudeBridgeSetupStatus {
            has_custom_api_endpoint: true,
            ..connected
        };
        let existing = ClaudeBridgeSetupStatus {
            has_settings_file: true,
            has_status_line: true,
            ..ClaudeBridgeSetupStatus::default()
        };
        for (bridge, action, key) in [
            (connected, Action::Refresh, "aiUsage.state.Waiting"),
            (
                ClaudeBridgeSetupStatus::default(),
                Action::Settings,
                "aiUsage.claudeNotConnected",
            ),
            (api, Action::Settings, "aiUsage.claudeCustomEndpoint"),
            (
                existing,
                Action::Settings,
                "aiUsage.claudeExistingStatusLine",
            ),
        ] {
            assert_eq!(provider_action(1, AiUsageState::Waiting, bridge), action);
            assert_eq!(
                empty_state_message(1, AiUsageState::Waiting, bridge, &locale),
                locale.get(key)
            );
        }
    }

    #[test]
    fn claude_needs_repair_hides_stale_state_and_shrinks_expanded_height() {
        let locale = LocaleService::new(&[]);
        locale.set_language("en");
        let connected = connected_bridge();
        let repair = ClaudeBridgeSetupStatus {
            needs_repair: true,
            ..connected
        };
        assert_eq!(
            effective_state(1, AiUsageState::Ready, repair),
            AiUsageState::Waiting
        );
        assert_eq!(
            provider_action(1, AiUsageState::Ready, repair),
            Action::Settings
        );
        assert_eq!(
            empty_state_message(1, AiUsageState::Ready, repair, &locale),
            locale.get("aiUsage.claudeNotConnected")
        );
        let mut claude = AiAccountUsage::with_state("Claude", AiUsageState::Ready);
        for mins in [300, 10080] {
            claude.windows.push(AiQuotaWindow {
                label_key: "aiUsage.fiveHour".into(),
                used_percent: 40.0,
                duration_minutes: Some(mins),
                resets_at_unix_sec: None,
                bucket: None,
            });
        }
        let data = NotchSettings {
            enable_ai_usage_monitoring: true,
            ..Default::default()
        };
        let mut snap = vnotch_rust::sys::m05::ai_usage::AiUsageCombinedSnapshot {
            claude: Some(claude),
            claude_bridge: connected,
            ..Default::default()
        };
        assert!(expanded_height_for_snapshot(&data, false, &snap) > 151.0);
        snap.claude_bridge = repair;
        assert_eq!(
            expanded_height_for_snapshot(&data, false, &snap).to_bits(),
            151.0_f64.to_bits()
        );
    }

    #[test]
    fn should_show_account_matches_wpf_single_account_expansion_rules() {
        let data = NotchSettings::default();
        let connected = connected_bridge();
        let api = ClaudeBridgeSetupStatus {
            has_custom_api_endpoint: true,
            ..connected
        };
        let repair = ClaudeBridgeSetupStatus {
            needs_repair: true,
            ..connected
        };
        assert!(should_show_account(&data, 0, AiUsageState::Disabled, api));
        for (state, bridge, expected) in [
            (AiUsageState::Ready, connected, true),
            (AiUsageState::Ready, repair, false),
            (AiUsageState::Waiting, connected, true),
            (AiUsageState::Loading, connected, true),
            (AiUsageState::Unavailable, connected, true),
            (AiUsageState::PrivacyBlocked, connected, true),
            (AiUsageState::Waiting, api, false),
            (
                AiUsageState::Waiting,
                ClaudeBridgeSetupStatus::default(),
                false,
            ),
            (AiUsageState::SignedOut, connected, false),
            (AiUsageState::Disabled, connected, false),
        ] {
            assert_eq!(should_show_account(&data, 1, state, bridge), expected);
        }
    }

    #[test]
    fn compact_status_keys_and_duration_labels_match_wpf_rules() {
        let locale = LocaleService::new(&[]);
        locale.set_language("en");
        let connected = connected_bridge();
        let api = ClaudeBridgeSetupStatus {
            has_custom_api_endpoint: true,
            ..connected
        };
        for (state, bridge, expected) in [
            (AiUsageState::Waiting, api, Some("aiUsage.apiShort")),
            (
                AiUsageState::Waiting,
                ClaudeBridgeSetupStatus::default(),
                Some("aiUsage.connectShort"),
            ),
            (
                AiUsageState::Waiting,
                connected,
                Some("aiUsage.activityShort"),
            ),
            (AiUsageState::SignedOut, connected, Some("aiUsage.signIn")),
            (
                AiUsageState::NotInstalled,
                connected,
                Some("aiUsage.statusMissing"),
            ),
            (
                AiUsageState::Unsupported,
                connected,
                Some("aiUsage.noPlanShort"),
            ),
            (
                AiUsageState::Unavailable,
                connected,
                Some("aiUsage.refresh"),
            ),
            (AiUsageState::Loading, connected, None),
        ] {
            assert_eq!(compact_status_key(state, bridge), expected);
        }
        let custom = AiQuotaWindow {
            label_key: "aiUsage.primary".into(),
            used_percent: 47.0,
            duration_minutes: Some(15),
            resets_at_unix_sec: None,
            bucket: Some("codex".into()),
        };
        assert_eq!(compact_duration(&locale, Some(&custom)), "15 min");
        assert_eq!(compact_duration(&locale, None), "5h");
    }

    #[test]
    fn example_preview_renders_both_single_and_dual_provider_modes() -> Result<()> {
        let locale = LocaleService::new(&[]);
        locale.set_language("en");
        let mut font = Font::display(96, Weight::Bold)?;
        for (codex, claude, weekly) in [
            (true, true, true),
            (true, false, true),
            (true, false, false),
        ] {
            let data = NotchSettings {
                ai_usage_show_codex: codex,
                ai_usage_show_claude: claude,
                ai_usage_show_weekly: weekly,
                ..Default::default()
            };
            let mut image = image::RgbaImage::new(188, 160);
            let mut canvas = Canvas {
                target: Target {
                    image: &mut image,
                    clip: crate::clock::Clip {
                        left: 0,
                        top: 0,
                        right: 188,
                        bottom: 160,
                    },
                    scale: 1.0,
                    origin: (19.0, 17.0),
                    opacity: 1.0,
                },
                font: &mut font,
            };
            example(&mut canvas, &data, &locale)?;
            assert!(image.pixels().any(|p| p[0] > 80));
        }
        Ok(())
    }

    #[test]
    fn compact_meters_follow_the_bucket_even_when_detail_rows_swap_or_disappear() -> Result<()> {
        let mut account = AiAccountUsage::with_state("Codex", AiUsageState::Ready);
        for (duration, used) in [(10080, 72.0), (300, 12.0)] {
            account.windows.push(AiQuotaWindow {
                label_key: "aiUsage.primary".into(),
                used_percent: used,
                duration_minutes: Some(duration),
                resets_at_unix_sec: None,
                bucket: Some("codex".into()),
            });
        }
        let mut snapshot = vnotch_rust::sys::m05::ai_usage::AiUsageCombinedSnapshot {
            codex: Some(account),
            ..Default::default()
        };
        let mut settings = NotchSettings {
            enable_ai_usage_monitoring: true,
            track_codex_usage: true,
            allow_online_ai: true,
            enable_local_only_mode: false,
            ai_usage_show_weekly: true,
            ai_usage_show_used_percent: true,
            ai_usage_motion_intensity: 100,
            ..Default::default()
        };
        let mut motion = UsageMotion::default();
        motion.sync_quotas(&snapshot, &settings, (0.0, false))?;
        let initial = motion.pose(0.0);
        assert_eq!(initial.bar_pct[0], Some(72.0));
        assert_eq!(initial.bar_pct[COMPACT_BARS], Some(12.0));
        snapshot.codex.as_mut().unwrap().windows.reverse();
        motion.sync_quotas(&snapshot, &settings, (100.0, false))?;
        let swapped = motion.pose(100.0);
        assert_eq!(swapped.bar_pct[0], Some(12.0));
        assert_eq!(swapped.meter(0, None), (None, 0.0));
        assert_eq!(swapped.meter(0, Some(88.0)), (Some(88.0), 0.0));
        settings.ai_usage_show_weekly = false;
        motion.sync_quotas(&snapshot, &settings, (110.0, false))?;
        assert_eq!(motion.pose(110.0).bar_pct[1], None);
        snapshot.codex.as_mut().unwrap().windows.clear();
        motion.sync_quotas(&snapshot, &settings, (120.0, false))?;
        assert!(motion.pose(120.0).bar_pct.iter().all(Option::is_none));
        Ok(())
    }

    #[test]
    fn compact_allowance_rolls_only_the_changed_provider_and_clears_on_expiry() -> Result<()> {
        let locale = LocaleService::new(&[]);
        locale.set_language("en");
        let mut font = Font::display(96, Weight::Bold)?;
        let mut image = RgbaImage::new(160, 120);
        let mut canvas = Canvas {
            font: &mut font,
            target: Target {
                image: &mut image,
                clip: Clip {
                    left: 0,
                    top: 0,
                    right: 160,
                    bottom: 120,
                },
                scale: 1.0,
                origin: (0.0, 30.0),
                opacity: 1.0,
            },
        };
        let data = NotchSettings::default();
        let mut flows = CompactFlows::default();
        let mut account = AiAccountUsage::with_state("Claude", AiUsageState::Ready);
        account.windows.push(AiQuotaWindow {
            label_key: "aiUsage.primary".into(),
            used_percent: 10.0,
            duration_minutes: Some(300),
            resets_at_unix_sec: None,
            bucket: None,
        });
        for (now, used, reset) in [
            (0.0, 10.0, None),
            (100.0, 25.0, None),
            (200.0, 25.0, Some(1)),
        ] {
            account.windows[0].used_percent = used;
            account.windows[0].resets_at_unix_sec = reset;
            let pose = UsagePose {
                now,
                ..Default::default()
            };
            compact_quotas(
                &mut canvas,
                (&account, compact_windows(&account), 1, Some(&pose)),
                (&data, &locale, Some(&mut flows)),
                (0.0, true, 1.0),
            )?;
            assert_eq!(flows[2].animating(now), now == 100.0);
            assert!(!flows[0].animating(now));
        }
        Ok(())
    }

    #[test]
    fn quota_digits_keep_the_page_redrawing_until_number_flow_finishes() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut page = UsageView::new(96, &locale)?;
        page.quota_flows[0].sync("10", '.', (0.0, false));
        page.quota_flows[0].sync("20", '.', (100.0, false));
        assert!(page.animating(425.0));
        assert!(!page.animating(610.0));
        Ok(())
    }

    #[test]
    fn refresh_keeps_only_the_source_dimmed_when_motion_stops() {
        let mut motion = UsageMotion::default();
        motion.hover(Some(2), 10.0, false);
        motion.press(2, 10.0, false);
        assert!(motion.set_busy(true, (10.0, false)));
        let mid = motion.pose(100.0);
        assert!(mid.busy(2, Action::Refresh));
        assert!(!mid.busy(0, Action::Refresh));
        assert!(!mid.busy(2, Action::Settings));
        motion.set_busy(true, (100.0, true));
        let reduced = motion.pose(200.0);
        assert_eq!(reduced.busy_dim, 0.45);
        assert_eq!(reduced.hover[2], 1.0);
        assert!(!motion.animating(110.0));
        assert_eq!(reduced.refresh_angle, 0.0);
        assert_eq!(reduced.cta_pulse, 1.0);
        assert!(!motion.animating(200.0));
        assert!(motion.set_busy(false, (210.0, true)));
        assert_eq!(motion.pose(210.0).busy_dim, 1.0);
    }

    #[test]
    fn disabled_intensity_finishes_reveal_and_meter_flash_peaks_at_32_percent() {
        assert_eq!(tween(0.0, 0.0, 125.0, 440.0), 1.0);
        let pose = UsagePose {
            compact_reveal: Some(20.0),
            ..Default::default()
        };
        assert_eq!(compact_stagger(Some(&pose), 1, 0.0), (0.0, 1.0, 1.0));
        let mut motion = UsageMotion::default();
        motion.update_bar(0, Some(15.0), (0.0, false));
        motion.update_bar(0, Some(65.0), (100.0, false));
        assert_eq!(motion.pose(100.0).bar_flash[0], 0.0);
        assert!((motion.pose(196.0).bar_flash[0] - 0.24).abs() < 1e-9);
        motion.update_bar(0, Some(65.0), (205.0, true));
        assert_eq!(motion.pose(205.0).bar_pct[0], Some(65.0));
        assert!(!motion.animating(205.0));
    }

    #[test]
    fn usage_motion_hover_press_busy_spin_and_bar_tween_settle() {
        let mut motion = UsageMotion::default();
        assert!(motion.hover(Some(0), 0.0, false));
        assert!(motion.animating(75.0));
        assert!(motion.pose(75.0).hover[0] > 0.5);
        motion.hold(0, (0.0, 0.0), 80.0, false);
        assert!(motion.drag(0, (25.0, 0.0)));
        assert!(motion.pose(160.0).buttons[0].offset.0 > 0.0);
        motion.press(0, 180.0, false);
        assert!(motion.pose(180.0).buttons[0].scale < 0.92);
        assert_eq!(motion.pose(400.0).buttons[0].offset, (0.0, 0.0));
        assert!(motion.set_busy(true, (200.0, false)));
        assert!((motion.pose(400.0).refresh_angle - 90.0).abs() < 1e-6);
        assert!(motion.set_busy(false, (450.0, false)));
        motion.update_bar(0, Some(30.0), (500.0, false));
        motion.update_bar(0, Some(80.0), (510.0, false));
        let mid = motion.pose(600.0);
        assert!(mid.bar_pct[0].is_some_and(|v| v > 30.0 && v < 80.0));
        assert!(mid.bar_flash[0] > 0.0);
        assert!(motion.hover(None, 550.0, false));
        assert!(!motion.animating(1000.0));
    }

    fn render_usage_frame(view: &mut crate::motion::MainView, now: f64) -> Result<RgbaImage> {
        let mut renderer = crate::render::Renderer::new(96, false)?;
        renderer.configure(&view.settings);
        let frame = view.frame(now);
        renderer.draw(&frame, &Default::default(), view)?;
        Ok(renderer.surface)
    }

    fn max_edge_contrast(image: &RgbaImage, [x0, y0, x1, y1]: [u32; 4]) -> u8 {
        let mut peak = 0u8;
        for y in y0..y1 {
            for x in x0..x1 {
                let c = image.get_pixel(x, y)[0];
                peak = peak
                    .max(c.abs_diff(image.get_pixel(x + 1, y)[0]))
                    .max(c.abs_diff(image.get_pixel(x, y + 1)[0]));
            }
        }
        peak
    }

    #[test]
    fn pane_entrance_blur_softens_arrival_and_clears_when_disabled_or_settled() -> Result<()> {
        use crate::{Layout, motion::MainView};
        use vnotch_core::platform::NotchView;
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.navigate(NotchView::Media, 0.0);
        view.frame(1000.0);
        view.settings.enable_ai_usage_monitoring = false;
        view.navigate(NotchView::AiUsage, 1000.0);
        view.settings.enable_blur_effects = true;
        let blurred = render_usage_frame(&mut view, 1120.0)?;
        view.settings.enable_blur_effects = false;
        let sharp = render_usage_frame(&mut view, 1120.0)?;
        let settled_off = render_usage_frame(&mut view, 1620.0)?;
        view.settings.enable_blur_effects = true;
        let settled_on = render_usage_frame(&mut view, 1620.0)?;
        let pane_box = [270, 28, 480, 140];
        assert!(blurred != sharp);
        assert!(max_edge_contrast(&blurred, pane_box) < max_edge_contrast(&sharp, pane_box));
        assert!(settled_on == settled_off);
        assert!(pane_blur_radii(true, (620.0, 0.75, 0.0), 1.0)?.is_none());
        assert!(pane_blur_radii(false, (120.0, 0.75, 0.0), 1.0)?.is_none());
        Ok(())
    }

    #[test]
    fn quota_meter_light_sweep_highlights_mid_sweep_and_vanishes_at_rest() -> Result<()> {
        let mut font = Font::display(96, Weight::Bold)?;
        let bar = [0.0, 10.0, 160.0, 6.0];
        let mut base = RgbaImage::from_pixel(180, 26, image::Rgba([0, 0, 0, 255]));
        let mut canvas = Canvas {
            target: offscreen_target(&mut base, (0.0, 0.0), 1.0, 1.0),
            font: &mut font,
        };
        canvas.fill(bar, 3.0, [40, 120, 160]);
        let mut mid = base.clone();
        let mut mid_t = offscreen_target(&mut mid, (0.0, 0.0), 1.0, 1.0);
        paint_meter_sweep(&mut mid_t, bar, (260.0, 0.75, 125.0));
        let mut rest = base.clone();
        let mut rest_t = offscreen_target(&mut rest, (0.0, 0.0), 1.0, 1.0);
        paint_meter_sweep(&mut rest_t, bar, (620.0, 0.75, 125.0));
        let boost = base
            .pixels()
            .zip(mid.pixels())
            .map(|(a, b)| b[0].saturating_sub(a[0]))
            .max()
            .unwrap_or(0);
        assert!(boost > 20, "expected mid-sweep highlight, got {boost}");
        assert_eq!(mid.get_pixel(0, 10), base.get_pixel(0, 10));
        assert_eq!(mid.get_pixel(80, 5), base.get_pixel(80, 5));
        assert!(rest == base);
        assert!(meter_sweep_state(260.0, 0.0, 125.0).is_none());
        Ok(())
    }

    #[test]
    fn busy_dims_header_pulses_empty_cta_and_compact_staggers_by_provider() {
        let mut motion = UsageMotion::default();
        assert_eq!(motion.pose(0.0).busy_dim, 1.0);
        assert_eq!(motion.pose(0.0).cta_pulse, 1.0);
        assert!(motion.set_busy(true, (100.0, false)));
        let mid = motion.pose(400.0);
        assert!((mid.busy_dim - 0.45).abs() < 1e-6);
        assert!((mid.cta_pulse - 0.75).abs() < 1e-6);
        assert!((motion.pose(700.0).cta_pulse - 0.5).abs() < 1e-6);
        motion.trigger_compact_reveal(1000.0, false);
        let p = motion.pose(1050.0);
        let (dy0, a0, b0) = compact_stagger(Some(&p), 0, 0.75);
        let (dy1, a1, b1) = compact_stagger(Some(&p), 1, 0.75);
        assert!(a0 > a1 && b0 > b1 && dy0 < dy1);
        assert_eq!(compact_stagger(None, 1, 0.75), (0.0, 1.0, 1.0));
    }

    fn dual_ready_snapshot() -> vnotch_rust::sys::m05::ai_usage::AiUsageCombinedSnapshot {
        let make = |provider: &str| {
            let mut account = AiAccountUsage::with_state(provider, AiUsageState::Ready);
            for mins in [300, 10080] {
                account.windows.push(AiQuotaWindow {
                    label_key: "aiUsage.primary".into(),
                    used_percent: 35.0,
                    duration_minutes: Some(mins),
                    resets_at_unix_sec: None,
                    bucket: None,
                });
            }
            account
        };
        vnotch_rust::sys::m05::ai_usage::AiUsageCombinedSnapshot {
            codex: Some(make("Codex")),
            claude: Some(make("Claude")),
            claude_bridge: connected_bridge(),
            ..Default::default()
        }
    }

    #[test]
    fn entrance_and_sweep_timings_scale_with_strength_up_to_910ms_and_settle_post_transition() {
        let data = NotchSettings {
            enable_ai_usage_monitoring: true,
            allow_online_ai: true,
            enable_local_only_mode: false,
            ai_usage_show_weekly: true,
            ..Default::default()
        };
        let snap = dual_ready_snapshot();
        assert!((entrance_end(&data, &snap, 1.0) - 910.0).abs() < 1e-9);
        assert!((entrance_end(&data, &snap, 0.75) - 831.0).abs() < 1e-9);
        assert!((entrance_end(&data, &snap, 0.5) - 751.0).abs() < 1e-9);

        assert!(tween(620.0, 1.0, 105.0, 560.0) < 1.0);
        assert!(tween(664.0, 1.0, 105.0, 560.0) < 1.0);
        assert!((tween(665.0, 1.0, 105.0, 560.0) - 1.0).abs() < 1e-9);

        let meter_delay = view_delay(245.0, 1.0) + view_delay(65.0, 1.0);
        assert!((meter_delay - 310.0).abs() < 1e-9);
        assert!(tween_at(620.0, 1.0, meter_delay, 520.0) < 1.0);
        assert!(tween_at(829.0, 1.0, meter_delay, 520.0) < 1.0);
        assert!((tween_at(830.0, 1.0, meter_delay, 520.0) - 1.0).abs() < 1e-9);
        assert!((tween_at(10_000.0, 1.0, meter_delay, 520.0) - 1.0).abs() < 1e-9);

        assert!(meter_sweep_state(310.0, 1.0, 245.0).is_none());
        assert!(meter_sweep_state(400.0, 1.0, 245.0).is_some());
        assert!(meter_sweep_state(540.0, 1.0, 245.0).is_some());
        assert!(meter_sweep_state(910.0, 1.0, 245.0).is_none());
        assert!(meter_sweep_state(2000.0, 1.0, 245.0).is_none());
    }

    #[test]
    fn zero_motion_intensity_matches_reduced_motion_and_clears_active_animations() -> Result<()> {
        let mut settings = NotchSettings {
            enable_ai_usage_monitoring: true,
            track_codex_usage: true,
            allow_online_ai: true,
            enable_local_only_mode: false,
            ai_usage_show_weekly: true,
            ai_usage_show_used_percent: true,
            ai_usage_motion_intensity: 0,
            ..Default::default()
        };
        let mut snap = dual_ready_snapshot();
        assert!(motion_reduced(false, &settings));
        assert!(motion_strength(false, &settings).abs() < 1e-9);
        assert!(entrance_end(&settings, &snap, 0.0).abs() < 1e-9);
        assert!((tween(100.0, 0.0, 245.0, 520.0) - 1.0).abs() < 1e-9);
        assert!(pane_blur_radii(true, (100.0, 0.0, 0.0), 1.0)?.is_none());
        assert!(meter_sweep_state(400.0, 0.0, 245.0).is_none());

        settings.ai_usage_motion_intensity = 100;
        let mut motion = UsageMotion::default();
        motion.sync_quotas(&snap, &settings, (0.0, false))?;
        snap.codex.as_mut().ok_or("missing codex")?.windows[0].used_percent = 60.0;
        motion.sync_quotas(&snap, &settings, (10.0, false))?;
        motion.hover(Some(0), 10.0, false);
        motion.press(0, 10.0, false);
        motion.set_busy(true, (10.0, false));
        motion.trigger_compact_reveal(10.0, false);
        assert!(motion.animating(50.0));

        settings.ai_usage_motion_intensity = 0;
        motion.sync_quotas(&snap, &settings, (50.0, false))?;
        let pose = motion.pose(50.0);
        assert!(!motion.animating(50.0) && pose.compact_reveal.is_none());
        assert!(pose.refresh_angle.abs() < 1e-9 && (pose.cta_pulse - 1.0).abs() < 1e-9);
        assert!(pose.bar_pct[0].is_some_and(|v| (v - 60.0).abs() < 1e-9));
        assert!(pose.bar_flash[0].abs() < 1e-9);
        Ok(())
    }

    fn draw_usage_with_pose(
        page: &mut UsageView,
        view: &crate::motion::MainView,
        locale: &LocaleService,
        (now, usage_time, usage): (f64, f64, UsagePose),
    ) -> Result<()> {
        let mut image = RgbaImage::new(480, 160);
        let frame = Frame {
            now,
            usage_time,
            usage_alpha: 1.0,
            height: 151.0,
            usage,
            ..Default::default()
        };
        page.draw(
            offscreen_target(&mut image, (0.0, 0.0), 1.0, 1.0),
            &frame,
            view,
            locale,
        )
    }

    fn draw_usage_at(
        page: &mut UsageView,
        view: &crate::motion::MainView,
        locale: &LocaleService,
        (now, usage_time): (f64, f64),
    ) -> Result<()> {
        draw_usage_with_pose(page, view, locale, (now, usage_time, UsagePose::default()))
    }

    #[test]
    fn usage_view_animating_tracks_entrance_post_620ms_and_zero_intensity() -> Result<()> {
        use crate::{Layout, motion::MainView};
        use vnotch_core::platform::NotchView;

        let locale = LocaleService::new(&[]);
        let mut page = UsageView::new(96, &locale)?;
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.settings.enable_ai_usage_monitoring = false;
        view.settings.ai_usage_motion_intensity = 100;
        view.navigate(NotchView::AiUsage, 1000.0);

        draw_usage_at(&mut page, &view, &locale, (1620.0, 620.0))?;
        assert!(page.animating(1620.0) && page.animating(1684.0) && !page.animating(1685.0));

        draw_usage_at(&mut page, &view, &locale, (2000.0, 1000.0))?;
        assert!(!page.animating(2000.0));

        view.settings.ai_usage_motion_intensity = 0;
        draw_usage_at(&mut page, &view, &locale, (1100.0, 100.0))?;
        assert!(!page.animating(1100.0));
        Ok(())
    }

    #[test]
    fn usage_view_animating_tracks_500ms_quota_and_reset_number_flows() -> Result<()> {
        use crate::{Layout, motion::MainView};
        use vnotch_core::platform::NotchView;

        let locale = LocaleService::new(&[]);
        let mut page = UsageView::new(96, &locale)?;
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.settings.enable_ai_usage_monitoring = false;
        view.navigate(NotchView::AiUsage, 1000.0);

        page.quota_flows[0].sync("10%", '.', (2000.0, false));
        page.quota_flows[0].sync("25%", '.', (2100.0, false));
        assert!(page.animating(2100.0) && page.animating(2599.0) && !page.animating(2600.0));

        page.reset_flows[0].sync("5m", '.', (3000.0, false));
        page.reset_flows[0].sync("4m", '.', (3100.0, false));
        assert!(page.animating(3599.0) && !page.animating(3600.0));

        page.quota_flows[0].sync("30%", '.', (4000.0, false));
        assert!(page.animating(4100.0));
        view.settings.ai_usage_motion_intensity = 0;
        draw_usage_at(&mut page, &view, &locale, (4100.0, 3100.0))?;
        assert!(!page.animating(4100.0));
        Ok(())
    }

    #[test]
    fn provider_button_feedback_stays_bound_across_preview_reorder() -> Result<()> {
        use crate::{Layout, motion::MainView};
        use vnotch_core::platform::NotchView;

        let locale = LocaleService::new(&[]);
        let mut page = UsageView::new(96, &locale)?;
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.settings.enable_ai_usage_monitoring = true;
        view.settings.allow_online_ai = true;
        view.settings.enable_local_only_mode = false;
        view.navigate(NotchView::AiUsage, 0.0);

        draw_usage_at(&mut page, &view, &locale, (1000.0, 1000.0))?;
        assert_eq!(page.hit_index((209.5, 42.0)), Some((0, Action::Refresh)));
        assert_eq!(page.hit_index((442.0, 42.0)), Some((2, Action::Refresh)));

        let mut motion = UsageMotion::default();
        motion.press(0, 1000.0, false);
        motion.set_busy(true, (1000.0, false));
        let busy_pose = motion.pose(1100.0);
        draw_usage_with_pose(&mut page, &view, &locale, (1100.0, 1000.0, busy_pose))?;
        assert_eq!(page.hit_index((209.5, 42.0)), None);
        assert_eq!(page.hit_index((442.0, 42.0)), Some((2, Action::Refresh)));

        view.settings.ai_usage_claude_first = true;
        draw_usage_with_pose(&mut page, &view, &locale, (1100.0, 1000.0, busy_pose))?;
        assert_eq!(
            (page.button_slot(0), page.button_slot(2)),
            (Some(2), Some(0))
        );
        assert_eq!(page.hit_index((209.5, 42.0)), Some((2, Action::Refresh)));
        assert_eq!(page.hit_index((442.0, 42.0)), None);

        motion.set_busy(false, (1200.0, false));
        draw_usage_with_pose(
            &mut page,
            &view,
            &locale,
            (1200.0, 1000.0, motion.pose(1200.0)),
        )?;
        assert_eq!(page.hit_index((442.0, 42.0)), Some((0, Action::Refresh)));
        Ok(())
    }

    #[test]
    fn compact_customization_tweens_bar_color_and_flip_layout_and_snaps_when_reduced() {
        let old = NotchSettings {
            ai_usage_status_colors: false,
            ai_usage_codex_color: "#22C55E".into(),
            ai_usage_claude_color: "#F97316".into(),
            ai_usage_claude_first: false,
            ai_usage_show_logos: true,
            ai_usage_motion_intensity: 100,
            ..Default::default()
        };
        let mut next = old.clone_clean();
        next.ai_usage_codex_color = "#3B82F6".into();
        next.ai_usage_claude_first = true;
        next.ai_usage_show_logos = false;
        let mut motion = UsageMotion::default();
        motion.sync_compact_settings((&old, &next), (100.0, false));
        assert!(motion.animating(150.0));
        let mid = motion.pose(150.0);
        let mid_c = mid.compact_colors[0].unwrap();
        assert_ne!(mid_c, bar_color(&old, "Codex"));
        assert_ne!(mid_c, bar_color(&next, "Codex"));
        assert!(mid.compact_flip[0].1.abs() > 1.0 && mid.compact_flip[1].1.abs() > 1.0);
        assert!(mid.compact_title_dx.abs() > 1.0);
        assert!(!motion.animating(500.0));
        motion.sync_compact_settings((&next, &old), (600.0, true));
        assert!(!motion.animating(600.0));
        assert!(motion.pose(600.0).compact_colors[0].is_none());
    }

    fn usage_blur_test_view() -> Result<crate::motion::MainView> {
        let mut view = crate::motion::MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings.enable_ai_usage_monitoring = false;
        view.settings.enable_blur_effects = true;
        view.settings.ai_usage_motion_intensity = 100;
        view.navigate(vnotch_core::platform::NotchView::AiUsage, 0.0);
        Ok(view)
    }

    #[test]
    fn blurred_pane_preserves_dark_controls_over_bright_backdrop_and_reuses_buffers() -> Result<()>
    {
        let locale = LocaleService::new(&[]);
        let mut page = UsageView::new(96, &locale)?;
        let view = usage_blur_test_view()?;
        assert!(pane_blur_radii(true, (210.0, 1.0, 0.0), 1.0)?.is_some());
        let mut glass = RgbaImage::from_pixel(480, 160, image::Rgba([200, 200, 200, 255]));
        let frame = Frame {
            now: 210.0,
            usage_time: 210.0,
            usage_alpha: 1.0,
            height: 151.0,
            ..Default::default()
        };
        let draw = |p: &mut UsageView, img: &mut RgbaImage| {
            p.draw(
                offscreen_target(img, (0.0, 0.0), 1.0, 1.0),
                &frame,
                &view,
                &locale,
            )
        };
        draw(&mut page, &mut glass)?;
        let btn = page.buttons[1].0;
        let x = pixel_bound((btn[0] + 20.0).round());
        let y = pixel_bound((btn[1] + 25.0).round());
        assert!(glass.get_pixel(x, y)[0] < 170);
        let cap = page.blur_buf.scratch.capacity();
        assert!(cap > 0);
        draw(&mut page, &mut glass)?;
        assert_eq!(page.blur_buf.scratch.capacity(), cap);
        Ok(())
    }

    #[test]
    fn entrance_button_hit_rects_follow_live_pane_position_and_scale() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut page = UsageView::new(96, &locale)?;
        let view = usage_blur_test_view()?;
        draw_usage_at(&mut page, &view, &locale, (120.0, 120.0))?;
        let mid_header = page.buttons[0].0;
        let mid_cta = page.buttons[1].0;
        draw_usage_at(&mut page, &view, &locale, (1000.0, 1000.0))?;
        let settled_header = page.buttons[0].0;
        let settled_cta = page.buttons[1].0;
        assert!((mid_header[0] - settled_header[0]).abs() > 0.5);
        assert!((mid_header[1] - settled_header[1]).abs() > 0.5);
        assert!(mid_header[2] < settled_header[2]);
        assert!(mid_header[2] > mid_header[3]);
        assert!((mid_cta[0] - settled_cta[0]).abs() > 0.5);
        assert!((mid_cta[1] - settled_cta[1]).abs() > 0.5);
        Ok(())
    }
}
