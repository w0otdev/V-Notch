//! Notch transition coordinator, Z-order policies, hover hysteresis, idle/fullscreen auto-hide, and unified `ShellCoordinator`.

use crate::platform::arbiter::CompactPillArbiter;
use crate::platform::input_policies::{TopEdgeZoneInput, is_in_top_edge_reveal_zone};
use crate::platform::rules::{
    FullscreenHidePolicy, FullscreenType, should_hide_for_fullscreen_type,
};

const EVENT_SYSTEM_FOREGROUND: u32 = 0x0003;
const AGGRESSIVE_BURST_FIRST_MS: i64 = 250;

const IDLE_POLL_INTERVAL_MS: i32 = 100;
const IDLE_HIDDEN_POLL_INTERVAL_MS: i32 = 500;

const HOVER_ENTER_DELAY_MS: i64 = 150;
const HOVER_LEAVE_DELAY_MS: i64 = 400;
const HOVER_OUTSIDE_POLL_MS: i32 = 125;
const HOVER_RESPONSIVE_POLL_MS: i32 = 50;

const FULLSCREEN_THROTTLE_MS: i64 = 50;
const FULLSCREEN_COOLDOWN_MS: i64 = 180;

/// Active notch content view.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotchView {
    /// Collapsed compact pill.
    #[default]
    Compact = 0,
    /// Media player / lyrics view.
    Media = 1,
    /// Clipboard / secondary drawer view.
    Secondary = 2,
    /// Countdown timer view.
    Timer = 3,
    /// Per-app audio mixer view.
    AudioMixer = 4,
    /// Webcam mirror view.
    Camera = 5,
    /// AI usage tracker view.
    AiUsage = 6,
}

impl NotchView {
    /// Converts a raw integer discriminant into [`NotchView`].
    #[must_use]
    pub const fn from_i32(raw: i32) -> Option<Self> {
        match raw {
            0 => Some(Self::Compact),
            1 => Some(Self::Media),
            2 => Some(Self::Secondary),
            3 => Some(Self::Timer),
            4 => Some(Self::AudioMixer),
            5 => Some(Self::Camera),
            6 => Some(Self::AiUsage),
            _ => None,
        }
    }
}

/// Notch shell visual shape state.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotchShapeState {
    /// Resting compact pill.
    #[default]
    Collapsed = 0,
    /// Animating from compact to expanded.
    Expanding = 1,
    /// Resting expanded view.
    Expanded = 2,
    /// Animating from expanded to compact.
    Collapsing = 3,
    /// Animating into expanded music mode.
    MusicExpanding = 4,
    /// Resting expanded music mode.
    MusicExpanded = 5,
    /// Animating out of expanded music mode.
    MusicCollapsing = 6,
    /// Hidden off-screen or auto-hidden.
    Hidden = 7,
}

impl NotchShapeState {
    /// Converts a raw integer discriminant into [`NotchShapeState`].
    #[must_use]
    pub const fn from_i32(raw: i32) -> Option<Self> {
        match raw {
            0 => Some(Self::Collapsed),
            1 => Some(Self::Expanding),
            2 => Some(Self::Expanded),
            3 => Some(Self::Collapsing),
            4 => Some(Self::MusicExpanding),
            5 => Some(Self::MusicExpanded),
            6 => Some(Self::MusicCollapsing),
            7 => Some(Self::Hidden),
            _ => None,
        }
    }
}

/// Exclusive display ownership between Notch and Spotlight overlays.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DisplayOwnership {
    /// Notch owns display presentation.
    #[default]
    Notch = 0,
    /// Spotlight overlay temporarily owns presentation.
    Spotlight = 1,
}

/// Immutable snapshot of [`NotchTransitionCoordinator`] state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotchTransitionSnapshot {
    /// Current settled view.
    pub current_view: NotchView,
    /// Target view (equals `current_view` when idle).
    pub target_view: NotchView,
    /// Current animated or settled shape state.
    pub shape_state: NotchShapeState,
    /// Monotonic transition sequence id.
    pub active_transition_id: i64,
    /// Whether a transition animation is currently in flight.
    pub is_transition_active: bool,
    /// Current display ownership.
    pub ownership: DisplayOwnership,
    /// View to restore after Spotlight closes.
    pub view_to_restore_on_spotlight_close: NotchView,
    /// Whether a timer countdown finished while Spotlight held ownership.
    pub has_pending_countdown_completion: bool,
    /// Whether the notch is effectively visible.
    pub is_effectively_visible: bool,
}

/// Animation plan returned to the WPF UI shell when a transition begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TransitionPlan {
    /// Assigned transition sequence id.
    pub transition_id: i64,
    /// Starting view.
    pub from_view: NotchView,
    /// Starting shape state.
    pub from_shape: NotchShapeState,
    /// Target view.
    pub target_view: NotchView,
    /// Target animation shape state.
    pub target_shape: NotchShapeState,
    /// Whether WPF should run a transition storyboard.
    pub should_dispatch: bool,
    /// Whether this transition replays a deferred countdown completion.
    pub is_deferred_countdown: bool,
}

/// Combined outcome of a transition coordinator dispatch operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransitionDispatchOutcome {
    /// Whether the operation succeeded / initiated a state change.
    pub won: bool,
    /// Optional storyboard transition plan to execute in WPF.
    pub plan: Option<TransitionPlan>,
    /// Resulting coordinator snapshot.
    pub snapshot: NotchTransitionSnapshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CoordinatorLifecycle {
    Active,
    Disposed,
}

/// Centralized notch navigation and Spotlight handoff state machine.
#[derive(Debug, Clone)]
pub struct NotchTransitionCoordinator {
    current_view: NotchView,
    target_view: NotchView,
    shape_state: NotchShapeState,
    stable_shape: NotchShapeState,
    target_stable_shape: NotchShapeState,
    active_transition_id: i64,
    is_transition_active: bool,
    ownership: DisplayOwnership,
    spotlight_session_id: i64,
    view_to_restore: NotchView,
    shape_to_restore: NotchShapeState,
    has_pending_countdown: bool,
    is_effectively_visible: bool,
    lifecycle: CoordinatorLifecycle,
}

impl Default for NotchTransitionCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl NotchTransitionCoordinator {
    /// Creates a new coordinator resting in `Compact` / `Collapsed` with `Notch` ownership.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            current_view: NotchView::Compact,
            target_view: NotchView::Compact,
            shape_state: NotchShapeState::Collapsed,
            stable_shape: NotchShapeState::Collapsed,
            target_stable_shape: NotchShapeState::Collapsed,
            active_transition_id: 0,
            is_transition_active: false,
            ownership: DisplayOwnership::Notch,
            spotlight_session_id: 0,
            view_to_restore: NotchView::Compact,
            shape_to_restore: NotchShapeState::Collapsed,
            has_pending_countdown: false,
            is_effectively_visible: true,
            lifecycle: CoordinatorLifecycle::Active,
        }
    }

    const fn is_disposed(&self) -> bool {
        matches!(self.lifecycle, CoordinatorLifecycle::Disposed)
    }

    /// Returns a point-in-time snapshot of coordinator state.
    #[must_use]
    pub const fn snapshot(&self) -> NotchTransitionSnapshot {
        NotchTransitionSnapshot {
            current_view: self.current_view,
            target_view: self.target_view,
            shape_state: self.shape_state,
            active_transition_id: self.active_transition_id,
            is_transition_active: self.is_transition_active,
            ownership: self.ownership,
            view_to_restore_on_spotlight_close: self.view_to_restore,
            has_pending_countdown_completion: self.has_pending_countdown,
            is_effectively_visible: self.is_effectively_visible,
        }
    }

    /// Returns whether the notch is currently expanded or expanding.
    #[must_use]
    pub const fn is_expanded(&self) -> bool {
        matches!(
            self.shape_state,
            NotchShapeState::Expanded
                | NotchShapeState::Expanding
                | NotchShapeState::MusicExpanded
                | NotchShapeState::MusicExpanding
        )
    }

    /// Requests transitioning to `target` with `reason` and `is_music` mode.
    pub fn request_view(
        &mut self,
        target: NotchView,
        reason: &str,
        is_music: bool,
    ) -> TransitionDispatchOutcome {
        if self.is_disposed() {
            return self.no_op();
        }
        if matches!(self.ownership, DisplayOwnership::Spotlight) {
            if matches!(target, NotchView::Timer) && contains_ascii_icase(reason, b"countdown") {
                self.has_pending_countdown = true;
            }
            return self.no_op();
        }
        let is_countdown = reason.eq_ignore_ascii_case("CountdownCompletion");
        let stable_shape = target_stable_shape(target, is_music);
        if self.is_redundant_request(target, stable_shape, is_countdown) {
            return self.no_op();
        }
        let plan = self.start_transition(target, stable_shape, is_music);
        TransitionDispatchOutcome {
            won: true,
            plan: Some(plan),
            snapshot: self.snapshot(),
        }
    }

    /// Completes an active transition if `transition_id` matches the active session.
    pub fn complete_transition(&mut self, transition_id: i64) -> TransitionDispatchOutcome {
        if self.is_disposed()
            || !self.is_transition_active
            || transition_id != self.active_transition_id
        {
            return self.no_op();
        }
        self.current_view = self.target_view;
        self.is_transition_active = false;
        self.stable_shape = self.target_stable_shape;
        self.shape_state = self.stable_shape;
        if !matches!(self.current_view, NotchView::Compact) {
            self.view_to_restore = self.current_view;
        }
        TransitionDispatchOutcome {
            won: true,
            plan: None,
            snapshot: self.snapshot(),
        }
    }

    /// Cancels an active transition and rolls shape/target back to the settled state.
    pub fn cancel_transition(&mut self, transition_id: i64) -> TransitionDispatchOutcome {
        if self.is_disposed()
            || !self.is_transition_active
            || transition_id != self.active_transition_id
        {
            return self.no_op();
        }
        self.is_transition_active = false;
        self.active_transition_id = self.active_transition_id.wrapping_add(1);
        self.shape_state = self.stable_shape;
        self.target_stable_shape = self.stable_shape;
        self.target_view = self.current_view;
        TransitionDispatchOutcome {
            won: true,
            plan: None,
            snapshot: self.snapshot(),
        }
    }

    /// Transfers display ownership to Spotlight, settling any in-flight transition.
    pub fn begin_spotlight_handoff(&mut self) -> (i64, NotchTransitionSnapshot) {
        if self.is_transition_active {
            self.active_transition_id = self.active_transition_id.wrapping_add(1);
            self.is_transition_active = false;
            self.current_view = self.target_view;
            self.stable_shape = self.target_stable_shape;
            self.shape_state = self.stable_shape;
        }
        self.view_to_restore = self.current_view;
        self.shape_to_restore = self.stable_shape;
        self.ownership = DisplayOwnership::Spotlight;
        self.spotlight_session_id = self.spotlight_session_id.wrapping_add(1);
        (self.spotlight_session_id, self.snapshot())
    }

    /// Restores Notch ownership for `session_id` and optionally schedules view restoration or deferred countdown.
    pub fn complete_spotlight_handoff(
        &mut self,
        session_id: i64,
        restore_previous_view: bool,
    ) -> TransitionDispatchOutcome {
        if session_id != self.spotlight_session_id {
            return self.no_op();
        }
        self.ownership = DisplayOwnership::Notch;
        if self.has_pending_countdown {
            self.has_pending_countdown = false;
            let mut out = self.request_view(NotchView::Timer, "CountdownCompletion", false);
            if let Some(plan) = &mut out.plan {
                plan.is_deferred_countdown = true;
            }
            return out;
        }
        if restore_previous_view {
            let restore_view = self.view_to_restore;
            let restore_music = matches!(self.shape_to_restore, NotchShapeState::MusicExpanded);
            return self.request_view(restore_view, "SpotlightHandoffRestoration", restore_music);
        }
        TransitionDispatchOutcome {
            won: true,
            plan: None,
            snapshot: self.snapshot(),
        }
    }

    /// Records a timer countdown completion, deferring if Spotlight currently owns display.
    pub fn notify_countdown_completed(&mut self) -> TransitionDispatchOutcome {
        if matches!(self.ownership, DisplayOwnership::Spotlight) {
            self.has_pending_countdown = true;
            return self.no_op();
        }
        self.request_view(NotchView::Timer, "CountdownCompletion", false)
    }

    /// Forces view and shape state unconditionally and invalidates pending callbacks.
    pub fn force_state(
        &mut self,
        view: NotchView,
        shape: NotchShapeState,
    ) -> TransitionDispatchOutcome {
        self.active_transition_id = self.active_transition_id.wrapping_add(1);
        self.current_view = view;
        self.target_view = view;
        self.shape_state = shape;
        self.stable_shape = shape;
        self.target_stable_shape = shape;
        self.is_transition_active = false;
        self.view_to_restore = view;
        TransitionDispatchOutcome {
            won: true,
            plan: None,
            snapshot: self.snapshot(),
        }
    }

    /// Updates effective visibility, returning `won = true` only when the flag changed.
    pub fn set_effectively_visible(&mut self, visible: bool) -> TransitionDispatchOutcome {
        if self.is_effectively_visible == visible {
            return self.no_op();
        }
        self.is_effectively_visible = visible;
        TransitionDispatchOutcome {
            won: true,
            plan: None,
            snapshot: self.snapshot(),
        }
    }

    /// Bumps and returns the monotonic transition generation token.
    pub fn next_generation(&mut self) -> i64 {
        self.active_transition_id = self.active_transition_id.wrapping_add(1);
        self.active_transition_id
    }

    /// Marks the coordinator disposed and cancels any active transition.
    pub fn dispose(&mut self) {
        self.lifecycle = CoordinatorLifecycle::Disposed;
        self.is_transition_active = false;
        self.active_transition_id = self.active_transition_id.wrapping_add(1);
    }

    const fn no_op(&self) -> TransitionDispatchOutcome {
        TransitionDispatchOutcome {
            won: false,
            plan: None,
            snapshot: self.snapshot(),
        }
    }

    const fn is_redundant_request(
        &self,
        target: NotchView,
        stable_shape: NotchShapeState,
        is_countdown: bool,
    ) -> bool {
        if is_countdown {
            return false;
        }
        let settled = (target as i32) == (self.current_view as i32)
            && (stable_shape as i32) == (self.stable_shape as i32)
            && !self.is_transition_active;
        let in_flight = (target as i32) == (self.target_view as i32)
            && (stable_shape as i32) == (self.target_stable_shape as i32)
            && self.is_transition_active;
        settled || in_flight
    }

    fn start_transition(
        &mut self,
        target: NotchView,
        stable_shape: NotchShapeState,
        is_music: bool,
    ) -> TransitionPlan {
        self.active_transition_id = self.active_transition_id.wrapping_add(1);
        let transition_id = self.active_transition_id;
        self.target_view = target;
        self.is_transition_active = true;
        self.target_stable_shape = stable_shape;
        let target_shape =
            compute_target_shape(target, self.current_view, self.stable_shape, is_music);
        let from_shape = self.shape_state;
        self.shape_state = target_shape;
        TransitionPlan {
            transition_id,
            from_view: self.current_view,
            from_shape,
            target_view: target,
            target_shape,
            should_dispatch: true,
            is_deferred_countdown: false,
        }
    }
}

const fn target_stable_shape(target: NotchView, is_music: bool) -> NotchShapeState {
    if matches!(target, NotchView::Compact) {
        NotchShapeState::Collapsed
    } else if is_music {
        NotchShapeState::MusicExpanded
    } else {
        NotchShapeState::Expanded
    }
}

const fn compute_target_shape(
    target: NotchView,
    current_view: NotchView,
    stable_shape: NotchShapeState,
    is_music: bool,
) -> NotchShapeState {
    if matches!(target, NotchView::Compact) {
        return if is_music || matches!(stable_shape, NotchShapeState::MusicExpanded) {
            NotchShapeState::MusicCollapsing
        } else {
            NotchShapeState::Collapsing
        };
    }
    if is_music {
        NotchShapeState::MusicExpanding
    } else if (target as i32) == (current_view as i32)
        && matches!(stable_shape, NotchShapeState::MusicExpanded)
    {
        NotchShapeState::MusicCollapsing
    } else {
        NotchShapeState::Expanding
    }
}

fn contains_ascii_icase(haystack: &str, needle_lower: &[u8]) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    haystack
        .as_bytes()
        .windows(needle_lower.len())
        .any(|w| w.eq_ignore_ascii_case(needle_lower))
}

/// Returns whether a non-forced topmost Z-order assertion should be throttled.
#[must_use]
pub const fn should_throttle_topmost_assert(
    force: bool,
    now_tick: i64,
    last_tick: i64,
    throttle_ms: i64,
) -> bool {
    !force && last_tick != i64::MIN && now_tick.wrapping_sub(last_tick) < throttle_ms
}

/// Splits a Z-order burst duration into `(first_delay_ms, remaining_ms)`.
#[must_use]
pub const fn compute_zorder_burst_delays(duration_ms: i64, aggressive: bool) -> (i64, i64) {
    let first = if aggressive && duration_ms > AGGRESSIVE_BURST_FIRST_MS {
        AGGRESSIVE_BURST_FIRST_MS
    } else {
        duration_ms
    };
    (first, duration_ms - first)
}

/// Returns whether a `WinEvent` foreground notification targets a valid external `HWND`.
#[must_use]
pub const fn should_process_foreground_event(event_type: u32, hwnd: i64, self_hwnd: i64) -> bool {
    event_type == EVENT_SYSTEM_FOREGROUND && hwnd != 0 && hwnd != self_hwnd
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum HoverPhase {
    #[default]
    Idle,
    PendingEnter(i64),
    Hovering,
    PendingLeave(i64),
}

/// Hover hysteresis state machine (`150 ms` enter / `400 ms` leave).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HoverState {
    /// Notch left coordinate.
    pub notch_left: f64,
    /// Notch top coordinate.
    pub notch_top: f64,
    /// Notch width.
    pub notch_width: f64,
    /// Notch height.
    pub notch_height: f64,
    /// Horizontal/bottom hover expansion margin.
    pub hover_zone_margin: i32,
    /// Whether responsive polling cadence (`50 ms`) is active.
    pub responsive: bool,
    phase: HoverPhase,
}

/// Output of [`HoverState::step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoverStepOutput {
    /// Recommended delay in ms before next poll or deadline check.
    pub next_delay_ms: i32,
    /// Current settled hovering state.
    pub hovering: bool,
    /// Rising edge: transitioned from not-hovering to hovering on this step.
    pub enter_edge: bool,
    /// Falling edge: transitioned from hovering to not-hovering on this step.
    pub leave_edge: bool,
}

impl Default for HoverState {
    fn default() -> Self {
        Self::new(50)
    }
}

impl HoverState {
    /// Creates a [`HoverState`] with the given hover zone margin.
    #[must_use]
    pub const fn new(hover_zone_margin: i32) -> Self {
        Self {
            notch_left: 0.0,
            notch_top: 0.0,
            notch_width: 0.0,
            notch_height: 0.0,
            hover_zone_margin,
            responsive: false,
            phase: HoverPhase::Idle,
        }
    }

    /// Returns whether hover is currently settled active.
    #[must_use]
    pub const fn is_hovering(&self) -> bool {
        matches!(
            self.phase,
            HoverPhase::Hovering | HoverPhase::PendingLeave(_)
        )
    }

    /// Updates the notch screen bounds (`left, top, width, height`).
    pub fn update_bounds(&mut self, bounds: (f64, f64, f64, f64)) {
        (
            self.notch_left,
            self.notch_top,
            self.notch_width,
            self.notch_height,
        ) = bounds;
    }

    /// Returns whether `(px, py)` falls inside the expanded hover zone.
    #[must_use]
    pub fn is_in_hover_zone(&self, px: f64, py: f64) -> bool {
        if self.notch_width <= 0.0 || self.notch_height < 0.0 {
            return false;
        }
        let margin = f64::from(self.hover_zone_margin);
        px >= self.notch_left - margin
            && px <= self.notch_left + self.notch_width + margin
            && py >= self.notch_top
            && py <= self.notch_top + self.notch_height + margin
    }

    /// Returns whether `(px, py)` falls inside the 3px top-edge reveal strip.
    #[must_use]
    pub fn is_in_top_edge_reveal(&self, px: f64, py: f64) -> bool {
        is_in_top_edge_reveal_zone(TopEdgeZoneInput {
            notch_left: self.notch_left,
            notch_top: self.notch_top,
            notch_width: self.notch_width,
            notch_height: self.notch_height,
            hover_zone_margin: self.hover_zone_margin,
            px,
            py,
        })
    }

    /// Resets hover and pending hysteresis timers.
    pub fn reset(&mut self) {
        self.phase = HoverPhase::Idle;
    }

    /// Advances hover hysteresis for cursor position `(px, py)` at monotonic `now_ms`.
    pub fn step(&mut self, px: f64, py: f64, now_ms: i64) -> HoverStepOutput {
        let base_poll = if self.responsive {
            HOVER_RESPONSIVE_POLL_MS
        } else {
            HOVER_OUTSIDE_POLL_MS
        };
        if self.is_in_hover_zone(px, py) {
            self.step_inside(now_ms, base_poll)
        } else {
            self.step_outside(now_ms, base_poll)
        }
    }

    fn step_inside(&mut self, now_ms: i64, base_poll: i32) -> HoverStepOutput {
        match self.phase {
            HoverPhase::Hovering | HoverPhase::PendingLeave(_) => {
                self.phase = HoverPhase::Hovering;
                hover_out(base_poll, HoverStatus::Hovering, HoverEdge::None)
            }
            HoverPhase::Idle => {
                self.phase = HoverPhase::PendingEnter(now_ms);
                hover_out(
                    i32::try_from(HOVER_ENTER_DELAY_MS).unwrap_or(base_poll),
                    HoverStatus::Idle,
                    HoverEdge::None,
                )
            }
            HoverPhase::PendingEnter(start_ms) => {
                let elapsed = now_ms.saturating_sub(start_ms);
                if elapsed >= HOVER_ENTER_DELAY_MS {
                    self.phase = HoverPhase::Hovering;
                    hover_out(base_poll, HoverStatus::Hovering, HoverEdge::Enter)
                } else {
                    let rem = i32::try_from(HOVER_ENTER_DELAY_MS - elapsed).unwrap_or(base_poll);
                    hover_out(
                        rem.min(base_poll).max(1),
                        HoverStatus::Idle,
                        HoverEdge::None,
                    )
                }
            }
        }
    }

    fn step_outside(&mut self, now_ms: i64, base_poll: i32) -> HoverStepOutput {
        match self.phase {
            HoverPhase::Idle | HoverPhase::PendingEnter(_) => {
                self.phase = HoverPhase::Idle;
                hover_out(base_poll, HoverStatus::Idle, HoverEdge::None)
            }
            HoverPhase::Hovering => {
                self.phase = HoverPhase::PendingLeave(now_ms);
                hover_out(
                    i32::try_from(HOVER_LEAVE_DELAY_MS).unwrap_or(base_poll),
                    HoverStatus::Hovering,
                    HoverEdge::None,
                )
            }
            HoverPhase::PendingLeave(start_ms) => {
                let elapsed = now_ms.saturating_sub(start_ms);
                if elapsed >= HOVER_LEAVE_DELAY_MS {
                    self.phase = HoverPhase::Idle;
                    hover_out(base_poll, HoverStatus::Idle, HoverEdge::Leave)
                } else {
                    let rem = i32::try_from(HOVER_LEAVE_DELAY_MS - elapsed).unwrap_or(base_poll);
                    hover_out(
                        rem.min(base_poll).max(1),
                        HoverStatus::Hovering,
                        HoverEdge::None,
                    )
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HoverStatus {
    Idle,
    Hovering,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HoverEdge {
    None,
    Enter,
    Leave,
}

const fn hover_out(next_delay_ms: i32, status: HoverStatus, edge: HoverEdge) -> HoverStepOutput {
    HoverStepOutput {
        next_delay_ms,
        hovering: matches!(status, HoverStatus::Hovering),
        enter_edge: matches!(edge, HoverEdge::Enter),
        leave_edge: matches!(edge, HoverEdge::Leave),
    }
}

/// Flags supplied to [`IdleAutoHideState::step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IdleHideStepFlags {
    /// Whether idle auto-hide is enabled in settings.
    pub enabled: bool,
    /// Whether visibility changes are currently frozen.
    pub frozen: bool,
    /// Whether the notch has no active content and user input is idle.
    pub empty_and_idle: bool,
    /// Optional caller idle-hidden state synchronized before evaluation (`Some(hidden)`).
    pub caller_hidden_override: Option<bool>,
}

/// Output of [`IdleAutoHideState::step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdleHideStepOutput {
    /// Next timer poll interval in ms.
    pub next_poll_ms: i32,
    /// Current idle-hidden state.
    pub hidden: bool,
    /// Whether `hidden` changed on this step.
    pub changed: bool,
}

/// Stateful idle auto-hide deadline tracker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IdleAutoHideState {
    /// Whether the notch is currently hidden by idle timeout.
    pub hidden: bool,
    idle_since_ms: Option<i64>,
}

impl IdleAutoHideState {
    /// Evaluates idle auto-hide state for `now_ms` and configured `delay_ms`.
    pub fn step(
        &mut self,
        delay_ms: i64,
        now_ms: i64,
        flags: IdleHideStepFlags,
    ) -> IdleHideStepOutput {
        if let Some(current_hidden) = flags.caller_hidden_override {
            self.hidden = current_hidden;
        }
        if !flags.enabled || !flags.empty_and_idle {
            self.idle_since_ms = None;
            let changed = self.hidden && (!flags.enabled || !flags.frozen);
            if !flags.enabled || !flags.frozen {
                self.hidden = false;
            }
            return IdleHideStepOutput {
                next_poll_ms: IDLE_POLL_INTERVAL_MS,
                hidden: self.hidden,
                changed,
            };
        }
        if flags.frozen {
            self.idle_since_ms = None;
            return IdleHideStepOutput {
                next_poll_ms: IDLE_POLL_INTERVAL_MS,
                hidden: self.hidden,
                changed: false,
            };
        }
        self.step_countdown(delay_ms, now_ms)
    }

    fn step_countdown(&mut self, delay_ms: i64, now_ms: i64) -> IdleHideStepOutput {
        if self.hidden {
            return IdleHideStepOutput {
                next_poll_ms: IDLE_HIDDEN_POLL_INTERVAL_MS,
                hidden: true,
                changed: false,
            };
        }
        let start = *self.idle_since_ms.get_or_insert(now_ms);
        let remaining = delay_ms - (now_ms - start);
        if remaining <= 0 {
            self.hidden = true;
            return IdleHideStepOutput {
                next_poll_ms: IDLE_HIDDEN_POLL_INTERVAL_MS,
                hidden: true,
                changed: true,
            };
        }
        let next = i32::try_from(remaining.min(i64::from(IDLE_POLL_INTERVAL_MS)))
            .unwrap_or(IDLE_POLL_INTERVAL_MS)
            .max(1);
        IdleHideStepOutput {
            next_poll_ms: next,
            hidden: false,
            changed: false,
        }
    }

    /// Wakes the notch from idle if currently hidden; returns whether visibility changed.
    pub fn wake(&mut self) -> bool {
        self.idle_since_ms = None;
        let was_hidden = self.hidden;
        self.hidden = false;
        was_hidden
    }
}

/// Evaluation flags for [`FullscreenAutoHideState::evaluate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FullscreenEvalParams {
    /// Classified fullscreen type of the target window.
    pub fullscreen_type: FullscreenType,
    /// Hide policy flags.
    pub policy: FullscreenHidePolicy,
    /// Whether auto-hide is temporarily suppressed.
    pub suppressed: bool,
    /// Whether visibility changes are frozen.
    pub frozen: bool,
    /// Bypass throttle and cooldown checks.
    pub force: bool,
    /// Optional caller fullscreen-hidden state synchronized before evaluation (`Some(hidden)`).
    pub caller_hidden_override: Option<bool>,
    /// Monotonic timestamp in ms.
    pub now_ms: i64,
}

/// Output of [`FullscreenAutoHideState::evaluate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FullscreenEvalOutput {
    /// Resulting hidden-by-fullscreen flag.
    pub hidden: bool,
    /// Whether `hidden` transitioned on this evaluation.
    pub changed: bool,
    /// Whether caller should schedule a delayed recheck due to cooldown.
    pub recheck_needed: bool,
}

/// Stateful fullscreen auto-hide throttle & cooldown state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FullscreenAutoHideState {
    /// Current hidden-by-fullscreen flag.
    pub hidden: bool,
    last_check_ms: i64,
    last_state_change_ms: i64,
}

impl FullscreenAutoHideState {
    /// Evaluates fullscreen auto-hide state with `50 ms` check throttle and `180 ms` hide cooldown.
    pub fn evaluate(&mut self, params: FullscreenEvalParams) -> FullscreenEvalOutput {
        if let Some(current_hidden) = params.caller_hidden_override {
            self.hidden = current_hidden;
        }
        if params.frozen {
            return self.unchanged(false);
        }
        if params.suppressed
            || (!params.policy.hide_on_exclusive && !params.policy.hide_on_windowed)
        {
            return self.clear_if_hidden(params.now_ms);
        }
        if !params.force
            && self.last_check_ms != 0
            && (params.now_ms - self.last_check_ms) < FULLSCREEN_THROTTLE_MS
        {
            return self.unchanged(false);
        }
        self.last_check_ms = params.now_ms;
        let should_hide = should_hide_for_fullscreen_type(params.fullscreen_type, params.policy);
        self.apply_transition(should_hide, &params)
    }

    fn apply_transition(
        &mut self,
        should_hide: bool,
        params: &FullscreenEvalParams,
    ) -> FullscreenEvalOutput {
        if should_hide == self.hidden {
            return self.unchanged(false);
        }
        if !params.force
            && should_hide
            && self.last_state_change_ms != 0
            && (params.now_ms - self.last_state_change_ms) < FULLSCREEN_COOLDOWN_MS
        {
            return self.unchanged(true);
        }
        self.hidden = should_hide;
        self.last_state_change_ms = params.now_ms;
        FullscreenEvalOutput {
            hidden: should_hide,
            changed: true,
            recheck_needed: false,
        }
    }

    fn clear_if_hidden(&mut self, now_ms: i64) -> FullscreenEvalOutput {
        if !self.hidden {
            return self.unchanged(false);
        }
        self.hidden = false;
        self.last_state_change_ms = now_ms;
        FullscreenEvalOutput {
            hidden: false,
            changed: true,
            recheck_needed: false,
        }
    }

    /// Resets hidden-by-fullscreen state to `false` at `now_ms`.
    pub fn reset(&mut self, now_ms: i64) -> bool {
        if !self.hidden {
            return false;
        }
        self.hidden = false;
        self.last_state_change_ms = now_ms;
        true
    }

    const fn unchanged(&self, recheck_needed: bool) -> FullscreenEvalOutput {
        FullscreenEvalOutput {
            hidden: self.hidden,
            changed: false,
            recheck_needed,
        }
    }
}

/// Unified shell state owned by `ShellCoordinatorHandle` in `vnotch-ffi`.
#[derive(Debug, Clone, Default)]
pub struct ShellCoordinator {
    /// Notch view transition and Spotlight handoff coordinator.
    pub transitions: NotchTransitionCoordinator,
    /// Compact pill priority arbiter.
    pub arbiter: CompactPillArbiter,
    /// Hover enter/leave hysteresis tracker.
    pub hover: HoverState,
    /// Idle auto-hide state machine.
    pub idle_hide: IdleAutoHideState,
    /// Fullscreen auto-hide state machine.
    pub fullscreen_hide: FullscreenAutoHideState,
    /// Invisible mode toggle state.
    pub invisible_mode: bool,
}

impl ShellCoordinator {
    /// Creates a new initialized [`ShellCoordinator`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            transitions: NotchTransitionCoordinator::new(),
            arbiter: CompactPillArbiter::new(),
            hover: HoverState::new(50),
            idle_hide: IdleAutoHideState {
                hidden: false,
                idle_since_ms: None,
            },
            fullscreen_hide: FullscreenAutoHideState {
                hidden: false,
                last_check_ms: 0,
                last_state_change_ms: 0,
            },
            invisible_mode: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn transition_coordinator_lifecycle() {
        let mut coord = NotchTransitionCoordinator::new();
        assert!(
            !coord
                .request_view(NotchView::Compact, "AlreadyCompact", false)
                .won
        );
        let open = coord.request_view(NotchView::Media, "OpenMusic", true);
        assert!(open.won);
        assert!(coord.is_expanded());
        let id = open.snapshot.active_transition_id;
        assert!(!coord.request_view(NotchView::Media, "Dup", true).won);
        assert!(!coord.complete_transition(id + 99).won);
        let done = coord.complete_transition(id);
        assert!(done.won);
        assert_eq!(done.snapshot.shape_state, NotchShapeState::MusicExpanded);

        let exit_music = coord.request_view(NotchView::Media, "ExitMusic", false);
        assert_eq!(
            exit_music.snapshot.shape_state,
            NotchShapeState::MusicCollapsing
        );
        let canceled = coord.cancel_transition(exit_music.snapshot.active_transition_id);
        assert!(canceled.won);
        assert_eq!(
            canceled.snapshot.shape_state,
            NotchShapeState::MusicExpanded
        );
    }

    #[test]
    fn transition_coordinator_spotlight_handoff() {
        let mut coord = NotchTransitionCoordinator::new();
        let timer_req = coord.request_view(NotchView::Timer, "StartTimer", false);
        assert!(timer_req.won);
        let (sid, sp_snap) = coord.begin_spotlight_handoff();
        assert_eq!(sp_snap.ownership, DisplayOwnership::Spotlight);
        assert_eq!(sp_snap.current_view, NotchView::Timer);
        assert!(!coord.notify_countdown_completed().won);
        assert!(coord.snapshot().has_pending_countdown_completion);
        assert!(!coord.complete_spotlight_handoff(sid + 1, true).won);
        let restored = coord.complete_spotlight_handoff(sid, true);
        assert!(restored.won);
        assert_eq!(restored.snapshot.target_view, NotchView::Timer);
        assert!(restored.plan.is_some_and(|p| p.is_deferred_countdown));
    }

    #[test]
    fn idle_and_hover_state_machines_respect_deadlines() {
        let mut idle = IdleAutoHideState::default();
        let flags = IdleHideStepFlags {
            enabled: true,
            frozen: false,
            empty_and_idle: true,
            ..Default::default()
        };
        assert!(!idle.step(500, 1000, flags).hidden);
        assert!(!idle.step(500, 1499, flags).hidden);
        let hit = idle.step(500, 1500, flags);
        assert!(hit.hidden && hit.changed);
        assert!(idle.wake());

        let mut hover = HoverState::new(50);
        hover.update_bounds((100.0, 0.0, 200.0, 32.0));
        assert!(!hover.step(150.0, 10.0, 1000).hovering);
        let enter = hover.step(150.0, 10.0, 1150);
        assert!(enter.hovering && enter.enter_edge);
        assert!(hover.step(0.0, 0.0, 1200).hovering);
        let leave = hover.step(0.0, 0.0, 1600);
        assert!(!leave.hovering && leave.leave_edge);
    }

    #[test]
    fn idle_hide_sync_preserves_caller_hidden_across_frozen_unfreeze() {
        let mut idle = IdleAutoHideState::default();
        let frozen_flags = IdleHideStepFlags {
            enabled: true,
            frozen: true,
            empty_and_idle: true,
            caller_hidden_override: Some(true),
        };
        let initial = idle.step(500, 0, frozen_flags);
        assert!(initial.hidden && !initial.changed);
        let middle = idle.step(500, 10_000, frozen_flags);
        assert!(middle.hidden && !middle.changed);

        let unfrozen = IdleHideStepFlags {
            frozen: false,
            ..frozen_flags
        };
        let resumed = idle.step(500, 11_000, unfrozen);
        assert!(resumed.hidden && !resumed.changed);
    }

    #[test]
    fn fullscreen_sync_clears_caller_hidden_when_suppressed() {
        let mut fs = FullscreenAutoHideState::default();
        assert!(!fs.hidden);
        let out = fs.evaluate(FullscreenEvalParams {
            fullscreen_type: FullscreenType::None,
            policy: FullscreenHidePolicy {
                hide_on_exclusive: true,
                hide_on_windowed: true,
            },
            suppressed: true,
            frozen: false,
            force: false,
            caller_hidden_override: Some(true),
            now_ms: 1000,
        });
        assert!(!out.hidden && out.changed);
        assert!(!fs.hidden);
    }

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]

        #[test]
        fn transition_id_never_decrements_under_random_operations(ops in prop::collection::vec(0u8..8, 1..64)) {
            let mut coord = NotchTransitionCoordinator::new();
            let mut prev_id = coord.snapshot().active_transition_id;
            for op in ops {
                match op {
                    0 => { coord.request_view(NotchView::Media, "Prop", true); }
                    1 => { coord.request_view(NotchView::Compact, "Prop", false); }
                    2 => {
                        let id = coord.snapshot().active_transition_id;
                        coord.complete_transition(id);
                    }
                    3 => {
                        let id = coord.snapshot().active_transition_id;
                        coord.cancel_transition(id);
                    }
                    4 => { coord.begin_spotlight_handoff(); }
                    5 => { coord.force_state(NotchView::Compact, NotchShapeState::Collapsed); }
                    _ => { coord.next_generation(); }
                }
                let cur_id = coord.snapshot().active_transition_id;
                prop_assert!(cur_id >= prev_id);
                prev_id = cur_id;
            }
        }
    }
}
