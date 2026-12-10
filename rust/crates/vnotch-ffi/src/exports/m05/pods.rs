//! Naturally aligned ABI 2.2 POD / request structs and FFI validation helpers for M05.

use std::mem::size_of;
use std::ptr;

use serde::Serialize;
use vnotch_core::VnCoreError;
use vnotch_core::foundation::controls::CalendarScrollStep;
use vnotch_core::network::NetworkStatusSnapshot;
use vnotch_core::power::{BatterySnapshot, CalendarGeometry, CountdownTickPod};

use crate::abi::{VnOwnedBytes, VnStatus};

/// Compact network status-bar header POD (`sizeof == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VnNetworkHeaderPod {
    /// Header icon kind (`0 = Disconnected`, `1 = Wi-Fi`, `2 = Ethernet`).
    pub kind: u8,
    /// `1` if Internet connectivity is active.
    pub has_internet: u8,
    /// `Wi-Fi` signal bars (`0..=3`).
    pub signal_bars: u8,
    /// `Wi-Fi` signal percentage (`0..=100`).
    pub wifi_signal_percent: u8,
    /// Active OS interface index (`0` when disconnected).
    pub if_index: u32,
}

const _: () = assert!(size_of::<VnNetworkHeaderPod>() == 8);

impl From<&NetworkStatusSnapshot> for VnNetworkHeaderPod {
    fn from(s: &NetworkStatusSnapshot) -> Self {
        Self {
            kind: s.kind,
            has_internet: u8::from(s.has_internet),
            signal_bars: s.signal_bars,
            wifi_signal_percent: s.wifi_signal_percent,
            if_index: s.if_index,
        }
    }
}

/// Shared battery snapshot POD (`sizeof == 32`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VnBatterySnapshotPod {
    /// Percentage `[0, 100]`, or `-1` if unavailable.
    pub percentage: i32,
    /// `1` if charging.
    pub is_charging: u8,
    /// `1` if AC power is connected.
    pub is_plugged_in: u8,
    /// `1` if Windows Battery Saver is active.
    pub is_battery_saver: u8,
    /// `1` if a battery is present.
    pub has_battery: u8,
    /// Remaining runtime in minutes, or `-1` if unknown.
    pub remaining_minutes: i32,
    /// Explicit alignment padding.
    pub pad0: [u8; 4],
    /// Charge/discharge rate in watts.
    pub power_watts: f64,
    /// `1` if `power_watts` is valid.
    pub has_power_rate: u8,
    /// Tail alignment padding.
    pub reserved: [u8; 7],
}

const _: () = assert!(size_of::<VnBatterySnapshotPod>() == 32);

impl From<&BatterySnapshot> for VnBatterySnapshotPod {
    fn from(b: &BatterySnapshot) -> Self {
        Self {
            percentage: b.percentage,
            is_charging: u8::from(b.is_charging),
            is_plugged_in: u8::from(b.is_plugged_in),
            is_battery_saver: u8::from(b.is_battery_saver),
            has_battery: u8::from(b.has_battery),
            remaining_minutes: b.remaining_minutes,
            pad0: [0; 4],
            power_watts: b.power_watts,
            has_power_rate: u8::from(b.has_power_rate),
            reserved: [0; 7],
        }
    }
}

/// Shared countdown state snapshot POD (`sizeof == 40`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VnCountdownSnapshotPod {
    /// Configured duration in 100ns ticks.
    pub duration_ticks: i64,
    /// Remaining duration in 100ns ticks.
    pub remaining_ticks: i64,
    /// Progress fraction in `[0.0, 1.0]`.
    pub progress: f64,
    /// `1` if running.
    pub is_running: u8,
    /// `1` on exact edge transition to `0` for `active_run_id`.
    pub completed_edge: u8,
    /// Alignment padding.
    pub reserved: [u8; 6],
    /// Monotonic run identifier.
    pub active_run_id: i64,
}

const _: () = assert!(size_of::<VnCountdownSnapshotPod>() == 40);

impl From<CountdownTickPod> for VnCountdownSnapshotPod {
    fn from(s: CountdownTickPod) -> Self {
        Self {
            duration_ticks: s.duration_ticks,
            remaining_ticks: s.remaining_ticks,
            progress: s.progress,
            is_running: u8::from(s.is_running),
            completed_edge: u8::from(s.completed_edge),
            reserved: [0; 6],
            active_run_id: s.active_run_id,
        }
    }
}

/// Request for `vn_power_bt_query_battery` (`sizeof == 16`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnBtBatteryQueryRequest {
    /// UTF-8 Bluetooth/device identifier (or null when `id_len == 0` for system battery).
    pub device_id_utf8: *const u8,
    /// Byte length of `device_id_utf8`.
    pub id_len: u32,
    /// Natural alignment padding.
    pub pad0: u32,
}

const _: () = assert!(size_of::<VnBtBatteryQueryRequest>() == 16);

/// Request for `vn_power_bt_notification_command` (`sizeof == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnBtNotifyCommandRequest {
    /// Optional device descriptor JSON UTF-8 pointer.
    pub device_json: *const u8,
    /// Byte length of `device_json`.
    pub json_len: u32,
    /// Operation code (`0 = try_show`, `1 = mark_dismissed`, `2 = set_auto_dismiss_ms`).
    pub op: u32,
    /// State bitflags (`bit0=connected`, `bit1=notch_visible`, `bit2=animating`, `bit3=expanded`, `bit4=music_expanded`).
    pub flags: u32,
    /// Auto-dismiss duration ms (for `op == 0` or `op == 2`).
    pub auto_dismiss_ms: u32,
}

const _: () = assert!(size_of::<VnBtNotifyCommandRequest>() == 24);

/// Request for `vn_power_bt_watcher_command` (`sizeof == 32`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnBtWatcherCommandRequest {
    /// Optional UTF-8 AEP device identifier (`null` when `id_len == 0`).
    pub id_utf8: *const u8,
    /// Optional UTF-8 device display name (`null` when `name_len == 0`).
    pub name_utf8: *const u8,
    /// Byte length of `id_utf8`.
    pub id_len: u32,
    /// Byte length of `name_utf8`.
    pub name_len: u32,
    /// Operation code (`0 = Stop`, `1 = StartOs`, `2 = StartSynthetic`, `3 = CompleteEnum`, `4 = Added`, `5 = Removed`, `6 = NextRestartDelay`).
    pub op: u32,
    /// Explicit natural alignment padding.
    pub pad0: u32,
}

const _: () = assert!(size_of::<VnBtWatcherCommandRequest>() == 32);

/// Request for `vn_notify_activate_app` (`sizeof == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnNotifyActivateRequest {
    /// UTF-8 AUMID or executable path.
    pub app_id_utf8: *const u8,
    /// UTF-8 application display name.
    pub app_name_utf8: *const u8,
    /// Byte length of `app_id_utf8`.
    pub id_len: u32,
    /// Byte length of `app_name_utf8`.
    pub name_len: u32,
}

const _: () = assert!(size_of::<VnNotifyActivateRequest>() == 24);

/// Calendar strip geometry POD returned by `vn_calendar_get_geometry_v2` (`sizeof == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VnCalendarGeometryPod {
    /// Width of one day column in DIPs.
    pub cell_width: f64,
    /// Diameter of the active day highlight circle in DIPs.
    pub highlight_diameter: f64,
    /// Visible day count (`11`).
    pub total_days: i32,
    /// Explicit tail padding.
    pub pad0: i32,
}

const _: () = assert!(size_of::<VnCalendarGeometryPod>() == 24);

impl From<CalendarGeometry> for VnCalendarGeometryPod {
    fn from(g: CalendarGeometry) -> Self {
        Self {
            cell_width: g.cell_width,
            highlight_diameter: g.highlight_diameter,
            total_days: g.total_days,
            pad0: 0,
        }
    }
}

/// Request POD for `vn_calendar_scroll_step` (`sizeof == 16`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VnCalendarScrollRequest {
    /// Accumulated scroll delta before this step.
    pub accumulator: f64,
    /// Wheel delta for this event.
    pub delta: i32,
    /// Current center day index.
    pub current_center_idx: i32,
}

const _: () = assert!(size_of::<VnCalendarScrollRequest>() == 16);

/// Result POD for `vn_calendar_scroll_step` (`sizeof == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VnCalendarScrollResultPod {
    /// Residual wheel delta accumulator after step.
    pub remaining: f64,
    /// New center day index.
    pub new_idx: i32,
    /// Previous center day index.
    pub old_idx: i32,
    /// Number of index steps moved.
    pub step_count: i32,
    /// Explicit tail padding.
    pub pad0: i32,
}

const _: () = assert!(size_of::<VnCalendarScrollResultPod>() == 24);

impl From<CalendarScrollStep> for VnCalendarScrollResultPod {
    fn from(s: CalendarScrollStep) -> Self {
        Self {
            remaining: s.remaining,
            new_idx: s.new_idx,
            old_idx: s.old_idx,
            step_count: s.step_count,
            pad0: 0,
        }
    }
}

/// Naturally aligned Win32 `SYSTEM_POWER_STATUS` POD (`sizeof == 16`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VnSystemPowerStatusPod {
    /// AC line status (`0`, `1`, `255`).
    pub ac_line_status: u8,
    /// Battery flag bitmask.
    pub battery_flag: u8,
    /// Remaining percentage (`0..=100`, `255` = unknown).
    pub battery_life_percent: u8,
    /// System status flag (`1` = battery saver).
    pub system_status_flag: u8,
    /// Remaining battery life in seconds, or `-1`.
    pub battery_life_time: i32,
    /// Full battery life in seconds, or `-1`.
    pub battery_full_life_time: i32,
    /// Explicit tail alignment padding.
    pub pad0: u32,
}

const _: () = assert!(size_of::<VnSystemPowerStatusPod>() == 16);

/// Naturally aligned NT `SYSTEM_BATTERY_STATE` POD (`sizeof == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VnNtBatteryStatePod {
    /// Non-zero when AC is online.
    pub ac_on_line: u8,
    /// Non-zero when battery is present.
    pub battery_present: u8,
    /// Non-zero when charging.
    pub charging: u8,
    /// Explicit alignment padding.
    pub pad0: u8,
    /// Design/full-charge capacity.
    pub max_capacity: u32,
    /// Remaining capacity.
    pub remaining_capacity: u32,
    /// Signed rate in mW.
    pub rate: i32,
    /// Estimated remaining seconds.
    pub estimated_time: u32,
    /// Explicit tail alignment padding.
    pub pad1: u32,
}

const _: () = assert!(size_of::<VnNtBatteryStatePod>() == 24);

/// Naturally aligned request POD for `vn_ai_usage_compute_window_visual_v2` (`sizeof == 40`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VnAiWindowVisualRequest {
    /// Raw used percent (`0..=100`).
    pub used_percent: f64,
    /// Reset timestamp in .NET UTC ticks (`0` when absent).
    pub resets_at_utc_ticks: i64,
    /// Updated timestamp in .NET UTC ticks (`0` when absent).
    pub updated_at_utc_ticks: i64,
    /// Current timestamp in .NET UTC ticks.
    pub now_utc_ticks: i64,
    /// Window duration in minutes.
    pub duration_minutes: i32,
    /// Bit0 = `has_resets_at`, Bit1 = `has_updated_at`.
    pub flags: u32,
}

const _: () = assert!(size_of::<VnAiWindowVisualRequest>() == 40);

/// Naturally aligned request POD for `vn_netprivacy_allows_v2` (`sizeof == 12`, `align == 1`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VnNetPrivacyFlagsV2 {
    /// Local-only mode (`0`/`1`).
    pub enable_local_only_mode: u8,
    /// Online artwork lookup toggle (`0`/`1`).
    pub enable_online_artwork_lookup: u8,
    /// Online lyrics lookup toggle (`0`/`1`).
    pub enable_online_lyrics: u8,
    /// Online subtitles lookup toggle (`0`/`1`).
    pub allow_online_subtitles: u8,
    /// Online canvas general toggle (`0`/`1`).
    pub allow_online_canvas: u8,
    /// Spotify Canvas feature toggle (`0`/`1`).
    pub enable_spotify_canvas: u8,
    /// Spotify Canvas consent accepted flag (`0`/`1`).
    pub canvas_consent_accepted: u8,
    /// Online weather lookup toggle (`0`/`1`).
    pub allow_online_weather: u8,
    /// Online AI lookup toggle (`0`/`1`).
    pub allow_online_ai: u8,
    /// Currency rate lookup toggle (`0`/`1`).
    pub enable_currency_conversion: u8,
    /// Explicit tail alignment padding (`0`).
    pub reserved: [u8; 2],
}

const _: () =
    assert!(size_of::<VnNetPrivacyFlagsV2>() == 12 && align_of::<VnNetPrivacyFlagsV2>() == 1);

/// Naturally aligned output POD for `vn_ai_usage_compute_window_visual_v2` (`sizeof == 40`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VnAiWindowVisualPod {
    /// Clamped used percent.
    pub clamped_used_percent: f64,
    /// Clamped remaining percent.
    pub clamped_remaining_percent: f64,
    /// Row opacity (`0.55` or `1.0`).
    pub row_opacity: f64,
    /// Reset hours component.
    pub reset_hours: i32,
    /// Reset minutes component.
    pub reset_minutes: i32,
    /// Expired flag (`0` or `1`).
    pub is_expired: u8,
    /// Stale flag (`0` or `1`).
    pub is_stale: u8,
    /// Severity tier (`0..=2`).
    pub severity_tier: u8,
    /// Reset formatting mode.
    pub reset_mode: u8,
    /// Explicit tail alignment padding.
    pub pad0: u32,
}

const _: () = assert!(size_of::<VnAiWindowVisualPod>() == 40);

/// Naturally aligned request POD for `vn_ai_usage_compute_card_summary_v2` (`sizeof == 32`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VnAiCardSummaryRequest {
    /// Updated timestamp in .NET UTC ticks (`0` when absent).
    pub updated_at_utc_ticks: i64,
    /// Current timestamp in .NET UTC ticks.
    pub now_utc_ticks: i64,
    /// `AiUsageState` ordinal.
    pub state: i32,
    /// Number of windows.
    pub window_count: i32,
    /// Non-zero when `updated_at_utc_ticks` is valid.
    pub has_updated_at: u8,
    /// Explicit tail alignment padding.
    pub pad0: [u8; 7],
}

const _: () = assert!(size_of::<VnAiCardSummaryRequest>() == 32);

/// Naturally aligned output POD for `vn_ai_usage_compute_card_summary_v2` (`sizeof == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VnAiCardSummaryPod {
    /// Visible window count (`0..=2`).
    pub visible_window_count: i32,
    /// Non-zero if quota rows should be shown.
    pub show_quota_rows: u8,
    /// Stale flag.
    pub is_stale: u8,
    /// Action button kind.
    pub action_kind: u8,
    /// Explicit tail alignment padding.
    pub pad0: u8,
}

const _: () = assert!(size_of::<VnAiCardSummaryPod>() == 8);

/// Naturally aligned window entry POD for `vn_ai_usage_resolve_account_windows_v2` (`sizeof == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VnAiWindowEntryPod {
    /// Window duration in minutes.
    pub duration_minutes: i32,
    /// Non-zero when bucket is `"codex"`.
    pub is_codex_bucket: u8,
    /// Non-zero when matching primary bucket.
    pub matches_first_bucket: u8,
    /// Non-zero when `duration_minutes` is valid.
    pub has_duration: u8,
    /// Explicit tail alignment padding.
    pub pad0: u8,
}

const _: () = assert!(size_of::<VnAiWindowEntryPod>() == 8);

/// Naturally aligned request POD for `vn_weather_evaluate_module_v2` (`sizeof == 32`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VnWeatherModuleRequest {
    /// UTF-8 pointer to previous configured city.
    pub prev_city_utf8: *const u8,
    /// UTF-8 pointer to current configured city.
    pub new_city_utf8: *const u8,
    /// Byte length of previous city.
    pub prev_city_len: u32,
    /// Byte length of current city.
    pub new_city_len: u32,
    /// Previous flags (`bit0=enable_weather`, `bit1=local_only`, `bit2=allow_online`).
    pub prev_flags: u8,
    /// Current flags (`bit0=enable_weather`, `bit1=local_only`, `bit2=allow_online`).
    pub cur_flags: u8,
    /// Non-zero when weather module is running.
    pub is_running: u8,
    /// Non-zero when a fetch is currently in flight.
    pub is_fetching: u8,
    /// Explicit tail alignment padding.
    pub pad0: u32,
}

impl Default for VnWeatherModuleRequest {
    fn default() -> Self {
        Self {
            prev_city_utf8: ptr::null(),
            new_city_utf8: ptr::null(),
            prev_city_len: 0,
            new_city_len: 0,
            prev_flags: 0,
            cur_flags: 0,
            is_running: 0,
            is_fetching: 0,
            pad0: 0,
        }
    }
}

const _: () = assert!(size_of::<VnWeatherModuleRequest>() == 32);

/// Naturally aligned output POD for `vn_weather_evaluate_module_v2` (`sizeof == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VnWeatherModuleDecisionPod {
    /// Action (`0=None`, `1=Disable`, `2=Start`, `3=Refresh`).
    pub action: i32,
    /// Non-zero when cached UI weather data should be cleared.
    pub should_clear: u8,
    /// Non-zero when refreshes are permitted for current flags/fetching state.
    pub can_refresh: u8,
    /// Explicit tail alignment padding.
    pub pad0: u16,
}

const _: () = assert!(size_of::<VnWeatherModuleDecisionPod>() == 8);

/// Reads and validates an aligned POD struct pointer from the C ABI boundary.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null or misaligned.
///
/// # Safety
/// Caller must ensure `ptr`, when non-null and aligned, points to readable initialized `T`.
pub unsafe fn read_aligned_pod<T: Copy>(ptr: *const T) -> Result<T, VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Caller verified `ptr` is non-null, naturally aligned, and valid for `T`.
    Ok(unsafe { ptr::read(ptr) })
}

/// Validates and writes an aligned POD struct to an ABI 2.2 output pointer.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `out` is null or misaligned.
///
/// # Safety
/// Caller must ensure `out`, when non-null and aligned, points to writable storage for `T`.
pub unsafe fn write_aligned_pod<T>(out: *mut T, value: T) -> Result<(), VnStatus> {
    if out.is_null() || !out.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Caller verified `out` is non-null, naturally aligned, and writable for `T`.
    unsafe { ptr::write(out, value) };
    Ok(())
}

/// Writes an empty/null-safe `u8` flag to an output byte pointer.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `out` is null.
///
/// # Safety
/// Caller must ensure `out`, when non-null, points to one writable byte.
pub unsafe fn write_u8_flag(out: *mut u8, val: bool) -> Result<(), VnStatus> {
    if out.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `out` is verified non-null and writable for 1 byte.
    unsafe { ptr::write(out, u8::from(val)) };
    Ok(())
}

/// Validates and decodes a caller UTF-8 slice `(ptr, len)` (`len == 0` yields `""` even if `ptr` is null).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null when `len > 0` or bytes are not valid UTF-8.
///
/// # Safety
/// If `len > 0`, `ptr` must point to at least `len` valid readable bytes.
pub unsafe fn read_utf8_slice<'a>(ptr: *const u8, len: u32) -> Result<&'a str, VnStatus> {
    if len == 0 {
        return Ok("");
    }
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `ptr` is non-null and valid for `len` bytes.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
    std::str::from_utf8(bytes).map_err(|_| VnStatus::InvalidArg)
}

/// Serializes `value` as compact UTF-8 JSON into `out_bytes` (`VnOwnedBytes`).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `out_bytes` is null/misaligned, or [`VnStatus::Fail`]/[`VnStatus::LimitExceeded`] on encoding overflow.
///
/// # Safety
/// `out_bytes` must be non-null, naturally aligned, and writable.
pub unsafe fn write_owned_json<T: Serialize>(
    out_bytes: *mut VnOwnedBytes,
    value: &T,
) -> Result<(), VnStatus> {
    if out_bytes.is_null() || !out_bytes.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    let bytes = serde_json::to_vec(value).map_err(|_| VnStatus::Fail)?;
    let owned = VnOwnedBytes::from_vec(bytes).map_err(|e| VnStatus::from(&e))?;
    // SAFETY: `out_bytes` is non-null and aligned.
    unsafe { ptr::write(out_bytes, owned) };
    Ok(())
}

/// Transfers ownership of a UTF-8 `String` into `out_bytes` (`VnOwnedBytes`).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `out_bytes` is null/misaligned, or [`VnStatus::LimitExceeded`] if length exceeds `u32::MAX`.
///
/// # Safety
/// `out_bytes` must be non-null, naturally aligned, and writable.
pub unsafe fn write_owned_string(
    out_bytes: *mut VnOwnedBytes,
    text: String,
) -> Result<(), VnStatus> {
    if out_bytes.is_null() || !out_bytes.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    let owned = VnOwnedBytes::from_string(text).map_err(|e| VnStatus::from(&e))?;
    // SAFETY: `out_bytes` is non-null and aligned.
    unsafe { ptr::write(out_bytes, owned) };
    Ok(())
}

/// Maps `VnCoreError` into `VnStatus` cleanly.
#[must_use]
pub fn map_core_err(err: &VnCoreError) -> VnStatus {
    VnStatus::from(err)
}
