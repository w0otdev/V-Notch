//! Gesture recognition, notification drag physics, volume wheel accumulator, hotkey parser, spotlight keyboard state, raw mouse packet decoding, and top-edge hover reveal math.

const GESTURE_HORIZONTAL_SWIPE_PX: f64 = 40.0;
const GESTURE_VERTICAL_SWIPE_PX: f64 = 35.0;
const GESTURE_DIRECTION_LOCK_RATIO: f64 = 1.6;
const GESTURE_COOLDOWN_MS: f64 = 400.0;
const GESTURE_DEAD_ZONE_PX: f64 = 4.0;
const GESTURE_DOUBLE_TAP_MAX_MS: f64 = 350.0;

const DRAG_DEAD_ZONE_PX: f64 = 5.0;
const DRAG_RESISTANCE_SCALE: f64 = 280.0;
const DRAG_MAX_TY_PX: f64 = 12.0;
const DRAG_TY_DAMPING: f64 = 0.12;
const DRAG_OPACITY_FADE_PX: f64 = 360.0;
const DRAG_MIN_OPACITY: f64 = 0.45;
const DRAG_DISMISS_DISTANCE_PX: f64 = 72.0;
const DRAG_FLICK_MIN_DISTANCE_PX: f64 = 16.0;
const DRAG_FLICK_MIN_VELOCITY: f64 = 0.65;
const DRAG_FLICK_MAX_AGE_MS: i64 = 100;

const WHEEL_SESSION_RESET_TICKS: i64 = 450 * 10_000;
const WHEEL_IMMEDIATE_DELTA: i32 = 120;
const WHEEL_SUB_NOTCH_THRESHOLD: f64 = 240.0;

const TOP_EDGE_REVEAL_THICKNESS: f64 = 3.0;

const HOTKEY_MAX_TOKENS: usize = 8;
const MOD_ALT: u32 = 1;
const MOD_CTRL: u32 = 2;
const MOD_SHIFT: u32 = 4;
const MOD_WIN: u32 = 8;
const MOD_NOREPEAT: u32 = 0x4000;

const VK_SPACE: u32 = 0x20;
const VK_ESCAPE: u32 = 0x1B;
const LLKHF_ALTDOWN: u32 = 0x20;
const STALE_FALLBACK_KEYDOWN_MS: u32 = 500;
const WM_KEYDOWN: i32 = 0x0100;
const WM_KEYUP: i32 = 0x0101;
const WM_SYSKEYDOWN: i32 = 0x0104;
const WM_SYSKEYUP: i32 = 0x0105;

/// Detected gesture classification.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GestureKind {
    /// No gesture recognized yet.
    #[default]
    None = 0,
    /// Leftward horizontal swipe.
    SwipeLeft = 1,
    /// Rightward horizontal swipe.
    SwipeRight = 2,
    /// Downward vertical swipe.
    SwipeDown = 3,
}

/// Input parameters for [`evaluate_gesture_move`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GestureMoveInput {
    /// Pointer X at gesture start.
    pub start_x: f64,
    /// Pointer Y at gesture start.
    pub start_y: f64,
    /// Current pointer X.
    pub current_x: f64,
    /// Current pointer Y.
    pub current_y: f64,
    /// Elapsed milliseconds since last triggered swipe.
    pub elapsed_ms: f64,
}

/// Output of [`evaluate_gesture_move`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GestureMoveResult {
    /// Horizontal delta `current_x - start_x`.
    pub dx: f64,
    /// Vertical delta `current_y - start_y`.
    pub dy: f64,
    /// Classified swipe kind.
    pub kind: GestureKind,
}

/// Evaluates pointer movement against dead-zone, cooldown, and directional lock thresholds.
#[must_use]
pub fn evaluate_gesture_move(input: GestureMoveInput) -> GestureMoveResult {
    let dx = input.current_x - input.start_x;
    let dy = input.current_y - input.start_y;
    let abs_x = dx.abs();
    let abs_y = dy.abs();
    let mut kind = GestureKind::None;

    if (abs_x >= GESTURE_DEAD_ZONE_PX || abs_y >= GESTURE_DEAD_ZONE_PX)
        && input.elapsed_ms >= GESTURE_COOLDOWN_MS
    {
        if abs_x >= GESTURE_HORIZONTAL_SWIPE_PX && abs_x > abs_y * GESTURE_DIRECTION_LOCK_RATIO {
            kind = if dx < 0.0 {
                GestureKind::SwipeLeft
            } else {
                GestureKind::SwipeRight
            };
        } else if abs_y >= GESTURE_VERTICAL_SWIPE_PX
            && dy > 0.0
            && abs_y > abs_x * GESTURE_DIRECTION_LOCK_RATIO
        {
            kind = GestureKind::SwipeDown;
        }
    }

    GestureMoveResult { dx, dy, kind }
}

/// Input parameters for [`evaluate_gesture_end`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GestureEndInput {
    /// Pointer X at press start.
    pub start_x: f64,
    /// Pointer Y at press start.
    pub start_y: f64,
    /// Pointer X at release.
    pub end_x: f64,
    /// Pointer Y at release.
    pub end_y: f64,
    /// Elapsed milliseconds since previous tap.
    pub elapsed_tap_ms: f64,
}

/// Output of [`evaluate_gesture_end`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GestureEndResult {
    /// Whether movement remained inside the tap Manhattan budget.
    pub is_tap: bool,
    /// Whether this tap completes a double-tap within `350 ms`.
    pub is_double_tap: bool,
}

/// Evaluates pointer release to classify tap and double-tap events.
#[must_use]
pub fn evaluate_gesture_end(input: GestureEndInput) -> GestureEndResult {
    let total_movement = (input.end_x - input.start_x).abs() + (input.end_y - input.start_y).abs();
    if total_movement < GESTURE_DEAD_ZONE_PX * 2.0 {
        let is_double_tap =
            input.elapsed_tap_ms >= 0.0 && input.elapsed_tap_ms <= GESTURE_DOUBLE_TAP_MAX_MS;
        GestureEndResult {
            is_tap: true,
            is_double_tap,
        }
    } else {
        GestureEndResult {
            is_tap: false,
            is_double_tap: false,
        }
    }
}

/// Stateful notification banner drag tracker.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct NotificationDragState {
    /// Last recorded pointer X.
    pub last_x: f64,
    /// Last recorded pointer Y.
    pub last_y: f64,
    /// Last recorded timestamp in milliseconds.
    pub last_timestamp: i64,
    /// Current horizontal velocity in `px/ms`.
    pub velocity: f64,
    /// Whether drag threshold has been crossed.
    pub is_dragging: bool,
}

/// Input for [`step_notification_drag`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DragStepInput {
    /// Current pointer X.
    pub point_x: f64,
    /// Current pointer Y.
    pub point_y: f64,
    /// Press origin X.
    pub origin_x: f64,
    /// Press origin Y.
    pub origin_y: f64,
    /// Current timestamp in milliseconds.
    pub timestamp: i64,
}

/// Output of [`step_notification_drag`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DragStepOutput {
    /// Rubber-band horizontal translation.
    pub translate_x: f64,
    /// Clamped vertical translation.
    pub translate_y: f64,
    /// Computed banner opacity in `[0.45, 1.0]`.
    pub opacity: f64,
    /// Whether pointer moved past dead zone or drag is active.
    pub moved: bool,
    /// Whether this step initiated dragging.
    pub started_dragging: bool,
}

/// Advances notification drag state with rubber-band horizontal damping and opacity falloff.
#[must_use]
pub fn step_notification_drag(
    state: &mut NotificationDragState,
    input: DragStepInput,
) -> DragStepOutput {
    let dx = input.point_x - input.origin_x;
    let dy = input.point_y - input.origin_y;
    if !state.is_dragging && dx.abs() < DRAG_DEAD_ZONE_PX && dy.abs() < DRAG_DEAD_ZONE_PX {
        return DragStepOutput {
            translate_x: 0.0,
            translate_y: 0.0,
            opacity: 1.0,
            moved: false,
            started_dragging: false,
        };
    }

    let started = !state.is_dragging;
    state.is_dragging = true;

    let elapsed = (input.timestamp - state.last_timestamp).max(1);
    #[allow(
        clippy::cast_precision_loss,
        reason = "elapsed ms fits well inside 53-bit f64 mantissa"
    )]
    let elapsed_f64 = elapsed as f64;
    state.velocity = (input.point_x - state.last_x) / elapsed_f64;
    state.last_x = input.point_x;
    state.last_y = input.point_y;
    state.last_timestamp = input.timestamp;

    DragStepOutput {
        translate_x: dx / (1.0 + dx.abs() / DRAG_RESISTANCE_SCALE),
        translate_y: clamp_f64_compat(dy * DRAG_TY_DAMPING, -DRAG_MAX_TY_PX, DRAG_MAX_TY_PX),
        opacity: clamp_f64_compat(1.0 - dx.abs() / DRAG_OPACITY_FADE_PX, DRAG_MIN_OPACITY, 1.0),
        moved: true,
        started_dragging: started,
    }
}

/// Input for [`eval_notification_drag_release`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DragReleaseInput {
    /// Release pointer X.
    pub point_x: f64,
    /// Press origin X.
    pub origin_x: f64,
    /// Timestamp of last move sample in ms.
    pub last_timestamp: i64,
    /// Release timestamp in ms.
    pub timestamp: i64,
    /// Last horizontal velocity in `px/ms`.
    pub velocity: f64,
    /// Whether dragging was active.
    pub is_dragging: bool,
}

/// Outcome of [`eval_notification_drag_release`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DragReleaseOutput {
    /// Whether the notification should dismiss.
    pub dismiss: bool,
    /// Horizontal dismiss direction (`-1`, `0`, or `+1`).
    pub dismiss_direction: i32,
    /// Whether the interaction was a click (never crossed drag threshold).
    pub is_click: bool,
}

/// Evaluates whether releasing a notification banner triggers dismiss or click.
#[must_use]
pub fn eval_notification_drag_release(input: DragReleaseInput) -> DragReleaseOutput {
    let delta = input.point_x - input.origin_x;
    let eff_velocity = if input.timestamp - input.last_timestamp <= DRAG_FLICK_MAX_AGE_MS {
        input.velocity
    } else {
        0.0
    };
    let delta_sign = sign_f64(delta);
    let vel_sign = sign_f64(eff_velocity);
    let dismiss = input.is_dragging
        && (delta.abs() >= DRAG_DISMISS_DISTANCE_PX
            || (delta.abs() >= DRAG_FLICK_MIN_DISTANCE_PX
                && eff_velocity.abs() >= DRAG_FLICK_MIN_VELOCITY
                && delta_sign == vel_sign));
    DragReleaseOutput {
        dismiss,
        dismiss_direction: delta_sign,
        is_click: !input.is_dragging,
    }
}

/// Stateful scroll-wheel volume accumulator with precision-touchpad smoothing and suppression window.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct VolumeWheelState {
    /// Accumulated sub-notch wheel delta.
    pub accumulator: f64,
    /// Timestamp of the previous wheel event in 100ns UTC ticks.
    pub last_wheel_utc_ticks: i64,
    /// Suppression deadline in 100ns UTC ticks.
    pub suppress_until_utc_ticks: i64,
    /// Whether an active wheel gesture is ongoing.
    pub is_wheel_active: bool,
}

/// Output of [`step_volume_wheel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolumeWheelOutput {
    /// Emitted volume step delta (`0` when suppressed or still accumulating).
    pub volume_delta: i32,
    /// Whether a volume change should be applied.
    pub accepted: bool,
    /// Whether the event fell inside the suppression window.
    pub suppressed: bool,
}

/// Advances the volume wheel state machine for a single `WM_MOUSEWHEEL` delta.
#[must_use]
pub fn step_volume_wheel(
    state: &mut VolumeWheelState,
    raw_delta: i32,
    now_utc_ticks: i64,
    is_indicator_active: bool,
) -> VolumeWheelOutput {
    if raw_delta == 0 {
        return VolumeWheelOutput {
            volume_delta: 0,
            accepted: false,
            suppressed: false,
        };
    }
    if now_utc_ticks < state.suppress_until_utc_ticks {
        state.accumulator = 0.0;
        state.last_wheel_utc_ticks = 0;
        state.is_wheel_active = false;
        return VolumeWheelOutput {
            volume_delta: 0,
            accepted: false,
            suppressed: true,
        };
    }
    if now_utc_ticks - state.last_wheel_utc_ticks > WHEEL_SESSION_RESET_TICKS {
        state.accumulator = 0.0;
        state.is_wheel_active = false;
    }
    state.last_wheel_utc_ticks = now_utc_ticks;

    if is_indicator_active || state.is_wheel_active || raw_delta.abs() >= WHEEL_IMMEDIATE_DELTA {
        state.is_wheel_active = true;
        return VolumeWheelOutput {
            volume_delta: raw_delta,
            accepted: true,
            suppressed: false,
        };
    }
    accumulate_sub_notch_wheel(state, raw_delta)
}

fn accumulate_sub_notch_wheel(state: &mut VolumeWheelState, raw_delta: i32) -> VolumeWheelOutput {
    let acc_sign = sign_f64(state.accumulator);
    let delta_sign = if raw_delta > 0 { 1 } else { -1 };
    if acc_sign != 0 && acc_sign != delta_sign {
        state.accumulator = 0.0;
    }
    state.accumulator += f64::from(raw_delta);
    if state.accumulator.abs() < WHEEL_SUB_NOTCH_THRESHOLD {
        return VolumeWheelOutput {
            volume_delta: 0,
            accepted: false,
            suppressed: false,
        };
    }
    state.accumulator = 0.0;
    state.is_wheel_active = true;
    VolumeWheelOutput {
        volume_delta: delta_sign * WHEEL_IMMEDIATE_DELTA,
        accepted: true,
        suppressed: false,
    }
}

/// Parsed hotkey modifier mask and key token slice within the source string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ParsedHotkey {
    /// Win32 modifier bitmask (`1=Alt, 2=Ctrl, 4=Shift, 8=Win`).
    pub modifiers: u32,
    /// Offset of the key token in bytes (UTF-8) or code units (UTF-16).
    pub key_start: usize,
    /// Length of the key token.
    pub key_len: usize,
    /// Whether the hotkey expression is valid and non-reserved-free in structure.
    pub valid: bool,
}

/// Parses `"Ctrl+Shift+V"` style hotkey strings (UTF-8) into modifier flags and key token span.
#[must_use]
pub fn parse_hotkey_modifiers_utf8(text: &str) -> ParsedHotkey {
    if text.is_empty() {
        return ParsedHotkey::default();
    }
    let bytes = text.as_bytes();
    let mut tokens: [(usize, usize); HOTKEY_MAX_TOKENS] = [(0, 0); HOTKEY_MAX_TOKENS];
    let mut count = 0usize;
    let mut pos = 0usize;
    while pos < bytes.len() {
        let plus = bytes[pos..]
            .iter()
            .position(|&b| b == b'+')
            .map_or(bytes.len(), |rel| pos + rel);
        if let Some(span) = trim_ascii_ws_bytes(bytes, pos, plus) {
            if count >= HOTKEY_MAX_TOKENS {
                return ParsedHotkey::default();
            }
            tokens[count] = span;
            count += 1;
        }
        pos = plus + 1;
    }
    finalize_hotkey_tokens_u8(bytes, &tokens[..count])
}

/// Parses `"Ctrl+Shift+V"` style hotkey strings (UTF-16) into modifier flags and key token span.
#[must_use]
pub fn parse_hotkey_modifiers_utf16(text: &[u16]) -> ParsedHotkey {
    if text.is_empty() {
        return ParsedHotkey::default();
    }
    let mut tokens: [(usize, usize); HOTKEY_MAX_TOKENS] = [(0, 0); HOTKEY_MAX_TOKENS];
    let mut count = 0usize;
    let mut pos = 0usize;
    while pos < text.len() {
        let plus = text[pos..]
            .iter()
            .position(|&c| c == u16::from(b'+'))
            .map_or(text.len(), |rel| pos + rel);
        if let Some(span) = trim_ascii_ws_u16(text, pos, plus) {
            if count >= HOTKEY_MAX_TOKENS {
                return ParsedHotkey::default();
            }
            tokens[count] = span;
            count += 1;
        }
        pos = plus + 1;
    }
    finalize_hotkey_tokens_u16(text, &tokens[..count])
}

fn finalize_hotkey_tokens_u8(bytes: &[u8], tokens: &[(usize, usize)]) -> ParsedHotkey {
    if tokens.len() < 2 {
        return ParsedHotkey::default();
    }
    let mut mods = 0u32;
    for &(start, end) in &tokens[..tokens.len() - 1] {
        let flag = modifier_flag_u8(&bytes[start..end]);
        if flag == 0 || (mods & flag) != 0 {
            return ParsedHotkey::default();
        }
        mods |= flag;
    }
    if (mods & (MOD_ALT | MOD_CTRL | MOD_WIN)) == 0 {
        return ParsedHotkey::default();
    }
    let (k_start, k_end) = tokens[tokens.len() - 1];
    let key = &bytes[k_start..k_end];
    if key.len() > 1 && key.iter().all(u8::is_ascii_digit) {
        return ParsedHotkey::default();
    }
    ParsedHotkey {
        modifiers: mods,
        key_start: k_start,
        key_len: k_end - k_start,
        valid: true,
    }
}

fn finalize_hotkey_tokens_u16(units: &[u16], tokens: &[(usize, usize)]) -> ParsedHotkey {
    if tokens.len() < 2 {
        return ParsedHotkey::default();
    }
    let mut mods = 0u32;
    for &(start, end) in &tokens[..tokens.len() - 1] {
        let flag = modifier_flag_u16(&units[start..end]);
        if flag == 0 || (mods & flag) != 0 {
            return ParsedHotkey::default();
        }
        mods |= flag;
    }
    if (mods & (MOD_ALT | MOD_CTRL | MOD_WIN)) == 0 {
        return ParsedHotkey::default();
    }
    let (k_start, k_end) = tokens[tokens.len() - 1];
    let key = &units[k_start..k_end];
    if key.len() > 1
        && key
            .iter()
            .all(|&c| (u16::from(b'0')..=u16::from(b'9')).contains(&c))
    {
        return ParsedHotkey::default();
    }
    ParsedHotkey {
        modifiers: mods,
        key_start: k_start,
        key_len: k_end - k_start,
        valid: true,
    }
}

fn modifier_flag_u8(tok: &[u8]) -> u32 {
    if tok.eq_ignore_ascii_case(b"ctrl") || tok.eq_ignore_ascii_case(b"control") {
        MOD_CTRL
    } else if tok.eq_ignore_ascii_case(b"shift") {
        MOD_SHIFT
    } else if tok.eq_ignore_ascii_case(b"alt") {
        MOD_ALT
    } else if tok.eq_ignore_ascii_case(b"win") {
        MOD_WIN
    } else {
        0
    }
}

fn modifier_flag_u16(tok: &[u16]) -> u32 {
    if tok.len() > 7 {
        return 0;
    }
    let mut buf = [0u8; 7];
    for (dst, &cu) in buf.iter_mut().zip(tok) {
        let Ok(byte) = u8::try_from(cu) else {
            return 0;
        };
        if byte >= 0x80 {
            return 0;
        }
        *dst = byte;
    }
    modifier_flag_u8(&buf[..tok.len()])
}

/// Returns whether `(modifiers, vk)` is reserved by Windows (`Win+V`, `Win+Shift+S`, `Win+Tab`, `Win+PrintScreen`).
#[must_use]
pub const fn is_os_reserved_hotkey(modifiers: u32, vk: u32) -> bool {
    let mods = modifiers & !MOD_NOREPEAT;
    (mods == MOD_WIN && vk == 0x56)
        || (mods == (MOD_WIN | MOD_SHIFT) && vk == 0x53)
        || (mods == MOD_WIN && vk == 0x09)
        || (mods == MOD_WIN && vk == 0x2C)
}

/// Action returned by the Spotlight low-level keyboard state machine.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpotlightKeyboardAction {
    /// Pass keystroke through to the OS hook chain.
    #[default]
    None = 0,
    /// Swallow keystroke without dispatching a toggle/escape command.
    Suppress = 1,
    /// Swallow keystroke and toggle Spotlight open/closed.
    Toggle = 2,
    /// Swallow keystroke and dismiss open Spotlight via Escape.
    Escape = 3,
}

/// Configuration flags for [`SpotlightKeyboardState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SpotlightKeyboardConfig {
    /// Whether Spotlight keyboard interception is enabled.
    pub enabled: bool,
    /// Whether `Alt+Space` fallback toggling is enabled.
    pub fallback: bool,
    /// Whether Spotlight is currently open.
    pub open: bool,
    /// Monotonic session counter used to reset stuck `Escape` suppression.
    pub escape_session: i32,
}

/// Low-level keyboard hook event descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpotlightKeyEvent {
    /// Virtual-key code (`KBDLLHOOKSTRUCT::vkCode`).
    pub vk_code: u32,
    /// Hook event flags (`KBDLLHOOKSTRUCT::flags`).
    pub flags: u32,
    /// OS event timestamp in ms (`KBDLLHOOKSTRUCT::time`).
    pub time: u32,
    /// Window message (`WM_KEYDOWN`, `WM_KEYUP`, `WM_SYSKEYDOWN`, `WM_SYSKEYUP`).
    pub message: i32,
}

/// Last observed Spotlight keyboard configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SpotlightObservedConfig {
    /// Last observed `enabled` value.
    pub enabled: bool,
    /// Last observed `fallback` value.
    pub fallback: bool,
    /// Last observed `escape_session` value.
    pub escape_session: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyTransition {
    Down,
    Up,
    Other,
}

/// Mutable state for [`SpotlightKeyboardState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SpotlightKeyboardState {
    /// Last synchronized configuration, or `None` before the first event.
    pub observed: Option<SpotlightObservedConfig>,
    /// Whether fallback `Space` is currently pressed.
    pub space_down: bool,
    /// Whether `Escape` is currently pressed.
    pub escape_down: bool,
    /// Timestamp of last fallback `Space` down event (for stale-key recovery).
    pub last_space_time: u32,
}

impl SpotlightKeyboardState {
    fn sync_observed(&mut self, config: SpotlightKeyboardConfig) {
        let reset_escape = self
            .observed
            .is_none_or(|obs| obs.escape_session != config.escape_session);
        let reset_space = self
            .observed
            .is_none_or(|obs| obs.enabled != config.enabled || obs.fallback != config.fallback);
        if reset_escape {
            self.escape_down = false;
        }
        if reset_space {
            self.space_down = false;
            self.last_space_time = 0;
        }
        self.observed = Some(SpotlightObservedConfig {
            enabled: config.enabled,
            fallback: config.fallback,
            escape_session: config.escape_session,
        });
    }

    /// Processes a single `WH_KEYBOARD_LL` event against `config`.
    pub fn process(
        &mut self,
        config: SpotlightKeyboardConfig,
        event: SpotlightKeyEvent,
    ) -> SpotlightKeyboardAction {
        self.sync_observed(config);
        if !config.enabled {
            return SpotlightKeyboardAction::None;
        }

        let edge = if event.message == WM_KEYUP || event.message == WM_SYSKEYUP {
            KeyTransition::Up
        } else if event.message == WM_KEYDOWN || event.message == WM_SYSKEYDOWN {
            KeyTransition::Down
        } else {
            KeyTransition::Other
        };

        if event.vk_code == VK_ESCAPE {
            return self.process_escape(config.open, edge);
        }
        if self.space_down && event.vk_code == VK_SPACE && edge == KeyTransition::Up {
            self.space_down = false;
            return SpotlightKeyboardAction::Suppress;
        }
        if config.fallback
            && is_alt_space_key(event.vk_code, event.flags)
            && edge == KeyTransition::Down
        {
            let dispatch =
                should_dispatch_fallback_toggle(self.space_down, self.last_space_time, event.time);
            self.space_down = true;
            self.last_space_time = event.time;
            return if dispatch {
                SpotlightKeyboardAction::Toggle
            } else {
                SpotlightKeyboardAction::Suppress
            };
        }
        SpotlightKeyboardAction::None
    }

    fn process_escape(&mut self, open: bool, edge: KeyTransition) -> SpotlightKeyboardAction {
        if self.escape_down && edge == KeyTransition::Up {
            self.escape_down = false;
            return SpotlightKeyboardAction::Suppress;
        }
        if open && edge == KeyTransition::Down {
            if self.escape_down {
                return SpotlightKeyboardAction::Suppress;
            }
            self.escape_down = true;
            return SpotlightKeyboardAction::Escape;
        }
        SpotlightKeyboardAction::None
    }
}

/// Returns whether `(vk_code, flags)` represents `Alt+Space` (`LLKHF_ALTDOWN`).
#[must_use]
pub const fn is_alt_space_key(vk_code: u32, flags: u32) -> bool {
    vk_code == VK_SPACE && (flags & LLKHF_ALTDOWN) != 0
}

/// Returns whether `vk_code` is `VK_ESCAPE` (`0x1B`).
#[must_use]
pub const fn is_escape_key(vk_code: u32) -> bool {
    vk_code == VK_ESCAPE
}

/// Returns whether a fallback `Alt+Space` press should dispatch a toggle (handling `u32` tick wrap-around).
#[must_use]
pub const fn should_dispatch_fallback_toggle(
    space_already_down: bool,
    last_space_time: u32,
    current_time: u32,
) -> bool {
    let elapsed = current_time.wrapping_sub(last_space_time);
    !space_already_down || elapsed > STALE_FALLBACK_KEYDOWN_MS
}

/// Input for [`is_in_top_edge_reveal_zone`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TopEdgeZoneInput {
    /// Notch left coordinate.
    pub notch_left: f64,
    /// Notch top coordinate.
    pub notch_top: f64,
    /// Notch width.
    pub notch_width: f64,
    /// Notch height.
    pub notch_height: f64,
    /// Horizontal hover expansion margin.
    pub hover_zone_margin: i32,
    /// Cursor X coordinate.
    pub px: f64,
    /// Cursor Y coordinate.
    pub py: f64,
}

/// Returns whether `(px, py)` falls within the 3px top-edge reveal strip above the notch.
#[must_use]
pub fn is_in_top_edge_reveal_zone(input: TopEdgeZoneInput) -> bool {
    if input.notch_width <= 0.0 || input.notch_height < 0.0 {
        return false;
    }
    let margin = f64::from(input.hover_zone_margin);
    let left = input.notch_left - margin;
    let right = input.notch_left + input.notch_width + margin;
    let bottom = input.notch_top + TOP_EDGE_REVEAL_THICKNESS;
    input.px >= left && input.px <= right && input.py >= input.notch_top && input.py <= bottom
}

/// Checks whether a raw `RAWINPUT` buffer is a mouse packet (`dwType == 0`) with `RI_MOUSE_LEFT_BUTTON_DOWN` (`0x0001`).
#[must_use]
pub fn is_raw_mouse_left_button_down(packet: &[u8], ptr_size: i32) -> bool {
    let header_size = match ptr_size {
        4 => 16usize,
        8 => 24usize,
        _ => return false,
    };
    let min_total = header_size + 24;
    if packet.len() < min_total {
        return false;
    }
    let dw_type = u32::from_le_bytes([packet[0], packet[1], packet[2], packet[3]]);
    if dw_type != 0 {
        return false;
    }
    let declared = u32::from_le_bytes([packet[4], packet[5], packet[6], packet[7]]) as usize;
    if declared < min_total || declared > packet.len() {
        return false;
    }
    let flags = u16::from_le_bytes([packet[header_size + 4], packet[header_size + 5]]);
    (flags & 1) != 0
}

/// Decodes signed 16-bit `(x, y)` coordinates from packed `GetMessagePos()` / `LPARAM`.
#[must_use]
pub const fn decode_message_position(packed: u32) -> (i32, i32) {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "Win32 GET_X_LPARAM / GET_Y_LPARAM intentionally sign-extend low/high 16-bit halves"
    )]
    let x = ((packed & 0xFFFF) as u16 as i16) as i32;
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "Win32 GET_X_LPARAM / GET_Y_LPARAM intentionally sign-extend low/high 16-bit halves"
    )]
    let y = (((packed >> 16) & 0xFFFF) as u16 as i16) as i32;
    (x, y)
}

#[inline]
fn clamp_f64_compat(v: f64, lo: f64, hi: f64) -> f64 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

#[inline]
fn sign_f64(v: f64) -> i32 {
    if v > 0.0 {
        1
    } else if v < 0.0 {
        -1
    } else {
        0
    }
}

#[inline]
const fn is_ascii_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0B | 0x0C)
}

fn trim_ascii_ws_bytes(bytes: &[u8], mut start: usize, mut end: usize) -> Option<(usize, usize)> {
    while start < end && is_ascii_ws(bytes[start]) {
        start += 1;
    }
    while end > start && is_ascii_ws(bytes[end - 1]) {
        end -= 1;
    }
    (end > start).then_some((start, end))
}

fn trim_ascii_ws_u16(units: &[u16], mut start: usize, mut end: usize) -> Option<(usize, usize)> {
    while start < end && u8::try_from(units[start]).is_ok_and(is_ascii_ws) {
        start += 1;
    }
    while end > start && u8::try_from(units[end - 1]).is_ok_and(is_ascii_ws) {
        end -= 1;
    }
    (end > start).then_some((start, end))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn spotlight_keyboard_state_transitions() {
        let mut kbd = SpotlightKeyboardState::default();
        let alt_space = SpotlightKeyEvent {
            vk_code: VK_SPACE,
            flags: LLKHF_ALTDOWN,
            time: 1000,
            message: WM_SYSKEYDOWN,
        };
        assert_eq!(
            kbd.process(SpotlightKeyboardConfig::default(), alt_space),
            SpotlightKeyboardAction::None
        );
        let cfg = SpotlightKeyboardConfig {
            enabled: true,
            fallback: true,
            open: false,
            escape_session: 0,
        };
        assert_eq!(kbd.process(cfg, alt_space), SpotlightKeyboardAction::Toggle);
        let repeat = SpotlightKeyEvent {
            time: 1200,
            ..alt_space
        };
        assert_eq!(kbd.process(cfg, repeat), SpotlightKeyboardAction::Suppress);
        let stale = SpotlightKeyEvent {
            time: 1701,
            ..alt_space
        };
        assert_eq!(kbd.process(cfg, stale), SpotlightKeyboardAction::Toggle);
    }

    #[test]
    fn raw_mouse_packet_and_position_decoding() {
        let mut pkt = [0u8; 48];
        pkt[4..8].copy_from_slice(&48u32.to_le_bytes());
        pkt[28..30].copy_from_slice(&1u16.to_le_bytes());
        assert!(is_raw_mouse_left_button_down(&pkt, 8));
        assert!(!is_raw_mouse_left_button_down(&pkt[..20], 8));
        assert_eq!(decode_message_position(0xFFFF_FF9C), (-100, -1));
    }

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]

        #[test]
        fn drag_opacity_is_always_bounded(
            px in -2000.0f64..2000.0,
            py in -2000.0f64..2000.0,
            ts in 100i64..100_000,
        ) {
            let mut state = NotificationDragState { last_x: 0.0, last_y: 0.0, last_timestamp: 90, ..Default::default() };
            let out = step_notification_drag(&mut state, DragStepInput {
                point_x: px, point_y: py, origin_x: 0.0, origin_y: 0.0, timestamp: ts
            });
            prop_assert!(out.opacity >= 0.45 && out.opacity <= 1.0);
            prop_assert!(out.translate_y >= -12.0 && out.translate_y <= 12.0);
        }

        #[test]
        fn hotkey_parser_never_panics_on_arbitrary_text(s in ".*") {
            let parsed = parse_hotkey_modifiers_utf8(&s);
            if parsed.valid {
                prop_assert!((parsed.modifiers & (MOD_ALT | MOD_CTRL | MOD_WIN)) != 0);
                prop_assert!(parsed.key_len > 0);
                prop_assert!(parsed.key_start + parsed.key_len <= s.len());
            }
        }
    }
}
