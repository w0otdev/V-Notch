//! Frozen ABI 2.1 shims for App Notifications, AI Usage, Claude Bridge, Quota Preview, and Weather.

use std::ptr;

use parking_lot::Mutex;
use vnotch_core::ai_usage::{
    AiQuotaNotificationsTracker, AiUsageWindowEntry, CLAUDE_SETUP_HAS_CUSTOM_ENDPOINT,
    CLAUDE_SETUP_HAS_SETTINGS_FILE, CLAUDE_SETUP_HAS_STATUS_LINE, CLAUDE_SETUP_MATCHES_BRIDGE,
    CardSummaryInput, ClaudeSetupStateInput, QuotaEvalSample, WindowVisualInput,
    build_claude_bridge_command_utf8, compute_card_summary, compute_window_visual,
    resolve_account_windows, resolve_claude_setup_state,
};
use vnotch_core::notify::{
    BannerMetricsInput, BgraImageView, NotificationEvalInput, NotificationEvalScratch,
    SeenNotificationRing, compute_banner_metrics, compute_icon_crop_bounds, extract_initials,
};
use vnotch_core::power::{
    WeatherActiveFlags, WeatherSettingsInput, clean_city, decide_weather_settings_change,
    describe_weather_code, round_temperature, weather_can_refresh, weather_localization_key,
};

use super::{read_utf16_arg, write_unaligned_out, write_utf16_out};
use crate::abi::{VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m05::{
    register_ai_preview_hwnd, send_ai_quota_preview, try_activate_app_window,
    unregister_ai_preview_hwnd,
};

/// Packed legacy `VnAppNotificationFilterResult` (`sizeof == 21`).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct VnAppNotificationFilterResult {
    /// Non-zero if notification passed filtering/dedup.
    pub accepted: u8,
    /// FNV-1a 64-bit content hash.
    pub content_hash: u64,
    /// UTF-16 length of normalized app name.
    pub normalized_app_len: i32,
    /// UTF-16 length of normalized title.
    pub normalized_title_len: i32,
    /// UTF-16 length of normalized body.
    pub normalized_body_len: i32,
}

const _: () = assert!(size_of::<VnAppNotificationFilterResult>() == 21);

/// Packed legacy `VnAppNotificationBannerMetrics` (`sizeof == 38`).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct VnAppNotificationBannerMetrics {
    /// Target banner width.
    pub target_width: f64,
    /// Target banner height.
    pub target_height: f64,
    /// Target corner radius.
    pub target_corner_radius: f64,
    /// Morph duration ms.
    pub morph_duration_ms: i32,
    /// Content fade ms.
    pub content_fade_ms: i32,
    /// Auto-dismiss ms.
    pub dismiss_duration_ms: i32,
    /// Non-zero when body non-empty.
    pub has_body: u8,
    /// Non-zero when body spans multiple lines.
    pub is_multiline_body: u8,
}

const _: () = assert!(size_of::<VnAppNotificationBannerMetrics>() == 38);

/// Packed legacy `VnIconCropRect` (`sizeof == 16`).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct VnIconCropRect {
    /// Left X pixel.
    pub x: i32,
    /// Top Y pixel.
    pub y: i32,
    /// Crop width.
    pub width: i32,
    /// Crop height.
    pub height: i32,
}

const _: () = assert!(size_of::<VnIconCropRect>() == 16);

/// Packed legacy `VnAiQuotaWindowVisualOut` (`sizeof == 36`).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct VnAiQuotaWindowVisualOut {
    /// Clamped used percent.
    pub clamped_used_percent: f64,
    /// Clamped remaining percent.
    pub clamped_remaining_percent: f64,
    /// Row opacity (`0.55` or `1.0`).
    pub row_opacity: f64,
    /// Expired flag.
    pub is_expired: u8,
    /// Stale flag.
    pub is_stale: u8,
    /// Severity tier (`0..=2`).
    pub severity_tier: u8,
    /// Reset formatting mode.
    pub reset_mode: u8,
    /// Reset hours component.
    pub reset_hours: i32,
    /// Reset minutes component.
    pub reset_minutes: i32,
}

const _: () = assert!(size_of::<VnAiQuotaWindowVisualOut>() == 36);

/// Packed legacy `VnAiProviderCardSummaryOut` (`sizeof == 7`).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct VnAiProviderCardSummaryOut {
    /// Non-zero if quota rows should be shown.
    pub show_quota_rows: u8,
    /// Visible window count (`0..=2`).
    pub visible_window_count: i32,
    /// Stale flag.
    pub is_stale: u8,
    /// Action button kind.
    pub action_kind: u8,
}

const _: () = assert!(size_of::<VnAiProviderCardSummaryOut>() == 7);

/// Packed legacy `VnAiUsageWindowEntry` (`sizeof == 8`).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct VnAiUsageWindowEntry {
    /// Non-zero when bucket is `"codex"`.
    pub is_codex_bucket: u8,
    /// Non-zero when matching primary bucket.
    pub matches_first_bucket: u8,
    /// Non-zero when `duration_minutes` is specified.
    pub has_duration: u8,
    /// Reserved padding.
    pub reserved: u8,
    /// Window duration in minutes.
    pub duration_minutes: i32,
}

const _: () = assert!(size_of::<VnAiUsageWindowEntry>() == 8);

/// Packed legacy `VnWeatherSettingsInput` (`sizeof == 8`).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct VnWeatherSettingsInput {
    /// Prior `enable_weather`.
    pub previous_enable_weather: u8,
    /// Prior `local_only`.
    pub previous_local_only: u8,
    /// Prior `allow_online`.
    pub previous_allow_online: u8,
    /// Current `enable_weather`.
    pub enable_weather: u8,
    /// Current `local_only`.
    pub local_only: u8,
    /// Current `allow_online`.
    pub allow_online: u8,
    /// Running flag.
    pub is_running: u8,
    /// Fetching flag.
    pub is_fetching: u8,
}

const _: () = assert!(size_of::<VnWeatherSettingsInput>() == 8);

struct AppNotifyLegacyState {
    ring: SeenNotificationRing,
    scratch: NotificationEvalScratch,
}

static APP_NOTIFY_LEGACY: Mutex<Option<AppNotifyLegacyState>> = Mutex::new(None);
static QUOTA_TRACKERS: HandleRegistry<Mutex<AiQuotaNotificationsTracker>> = HandleRegistry::new();

fn write_u16_truncated(text: &str, dst: *mut u16, cap: i32) -> Result<i32, VnStatus> {
    let cap_usize = usize::try_from(cap).map_err(|_| VnStatus::InvalidArg)?;
    if cap_usize > 0 && dst.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    let units: Vec<u16> = text.encode_utf16().take(cap_usize).collect();
    for (i, u) in units.iter().enumerate() {
        // SAFETY: `i < cap` and `dst` verified non-null when `cap > 0`.
        unsafe { ptr::write_unaligned(dst.add(i), *u) };
    }
    i32::try_from(units.len()).map_err(|_| VnStatus::LimitExceeded)
}

/// Legacy `vn_appnotify_reset_state`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_appnotify_reset_state() -> i32 {
    ffi_guard(|| {
        let mut guard = APP_NOTIFY_LEGACY.lock();
        if let Some(st) = guard.as_mut() {
            st.ring.reset();
        }
        Ok(())
    })
}

/// Legacy `vn_appnotify_seed_existing_id`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_appnotify_seed_existing_id(
    notification_id: u32,
    creation_unix_ms: i64,
) -> i32 {
    ffi_guard(|| {
        let mut guard = APP_NOTIFY_LEGACY.lock();
        let st = guard.get_or_insert_with(|| AppNotifyLegacyState {
            ring: SeenNotificationRing::new(),
            scratch: NotificationEvalScratch::default(),
        });
        st.ring.seed_existing_id(notification_id, creation_unix_ms);
        Ok(())
    })
}

/// Legacy `vn_appnotify_evaluate_and_format`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "Frozen ABI 2.1 shim signature required by M05_PowerPrivacyNotifyBaselineTests.cs until Gate C"
)]
pub extern "system" fn vn_appnotify_evaluate_and_format(
    notification_id: u32,
    creation_unix_ms: i64,
    now_unix_ms: i64,
    app_id_ptr: *const u16,
    app_id_len: i32,
    app_name_ptr: *const u16,
    app_name_len: i32,
    title_ptr: *const u16,
    title_len: i32,
    body_ptr: *const u16,
    body_len: i32,
    out_app_buf: *mut u16,
    app_cap: i32,
    out_title_buf: *mut u16,
    title_cap: i32,
    out_body_buf: *mut u16,
    body_cap: i32,
    out_result: *mut VnAppNotificationFilterResult,
) -> i32 {
    ffi_guard(|| {
        if out_result.is_null()
            || app_cap < 0
            || title_cap < 0
            || body_cap < 0
            || (app_cap > 0 && out_app_buf.is_null())
            || (title_cap > 0 && out_title_buf.is_null())
            || (body_cap > 0 && out_body_buf.is_null())
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: UTF-16 slice pointers validated inside `read_utf16_arg`.
        let app_id = unsafe { read_utf16_arg(app_id_ptr, app_id_len) }?;
        // SAFETY: Validated inside `read_utf16_arg`.
        let app_name = unsafe { read_utf16_arg(app_name_ptr, app_name_len) }?;
        // SAFETY: Validated inside `read_utf16_arg`.
        let title = unsafe { read_utf16_arg(title_ptr, title_len) }?;
        // SAFETY: Validated inside `read_utf16_arg`.
        let body = unsafe { read_utf16_arg(body_ptr, body_len) }?;

        let mut guard = APP_NOTIFY_LEGACY.lock();
        let st = guard.get_or_insert_with(|| AppNotifyLegacyState {
            ring: SeenNotificationRing::new(),
            scratch: NotificationEvalScratch::default(),
        });
        let input = NotificationEvalInput {
            notification_id,
            creation_unix_ms,
            now_unix_ms,
            app_id: &app_id,
            app_name: &app_name,
            title: &title,
            body: &body,
        };
        let hash = st.ring.evaluate_and_format_into(input, &mut st.scratch);
        let result = if let Some(h) = hash {
            let n_app = write_u16_truncated(&st.scratch.app, out_app_buf, app_cap)?;
            let n_title = write_u16_truncated(&st.scratch.title, out_title_buf, title_cap)?;
            let n_body = write_u16_truncated(&st.scratch.body, out_body_buf, body_cap)?;
            VnAppNotificationFilterResult {
                accepted: 1,
                content_hash: h,
                normalized_app_len: n_app,
                normalized_title_len: n_title,
                normalized_body_len: n_body,
            }
        } else {
            VnAppNotificationFilterResult {
                accepted: 0,
                content_hash: 0,
                normalized_app_len: 0,
                normalized_title_len: 0,
                normalized_body_len: 0,
            }
        };
        // SAFETY: `out_result` verified non-null.
        unsafe { write_unaligned_out(out_result, result) }
    })
}

/// Legacy `vn_appnotify_compute_banner_metrics`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 shim signature required by M05_PowerPrivacyNotifyBaselineTests.cs until Gate C"
)]
pub extern "system" fn vn_appnotify_compute_banner_metrics(
    collapsed_width: f64,
    collapsed_height: f64,
    expanded_width: f64,
    corner_radius_collapsed: f64,
    corner_radius_expanded: f64,
    is_dynamic_island: u8,
    reduce_motion: u8,
    configured_duration_ms: i32,
    title_len: i32,
    body_len: i32,
    has_newline_in_body: u8,
    out_metrics: *mut VnAppNotificationBannerMetrics,
) -> i32 {
    ffi_guard(|| {
        if out_metrics.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let m = compute_banner_metrics(BannerMetricsInput {
            collapsed_width,
            collapsed_height,
            expanded_width,
            corner_radius_collapsed,
            corner_radius_expanded,
            is_dynamic_island: is_dynamic_island != 0,
            reduce_motion: reduce_motion != 0,
            configured_duration_ms,
            title_len,
            body_len,
            has_newline_in_body: has_newline_in_body != 0,
        });
        let pod = VnAppNotificationBannerMetrics {
            target_width: m.target_width,
            target_height: m.target_height,
            target_corner_radius: m.target_corner_radius,
            morph_duration_ms: m.morph_duration_ms,
            content_fade_ms: m.content_fade_ms,
            dismiss_duration_ms: m.dismiss_duration_ms,
            has_body: u8::from(m.has_body),
            is_multiline_body: u8::from(m.is_multiline_body),
        };
        // SAFETY: `out_metrics` verified non-null.
        unsafe { write_unaligned_out(out_metrics, pod) }
    })
}

/// Legacy `vn_appnotify_try_activate_app`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 shim signature required until Gate C"
)]
pub extern "system" fn vn_appnotify_try_activate_app(
    app_id_ptr: *const u16,
    app_id_len: i32,
    app_name_ptr: *const u16,
    app_name_len: i32,
    out_activated: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_activated.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validated inside `read_utf16_arg`.
        let app_id = unsafe { read_utf16_arg(app_id_ptr, app_id_len) }?;
        // SAFETY: Validated inside `read_utf16_arg`.
        let app_name = unsafe { read_utf16_arg(app_name_ptr, app_name_len) }?;
        let activated = try_activate_app_window(&app_id, &app_name);
        // SAFETY: `out_activated` verified non-null.
        unsafe { write_unaligned_out(out_activated, u8::from(activated)) }
    })
}

/// Legacy `vn_appnotify_extract_initials`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 shim signature required by M05_PowerPrivacyNotifyBaselineTests.cs until Gate C"
)]
pub extern "system" fn vn_appnotify_extract_initials(
    title_ptr: *const u16,
    title_len: i32,
    app_name_ptr: *const u16,
    app_name_len: i32,
    out_buf: *mut u16,
    buf_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if buf_cap <= 0 || out_buf.is_null() || out_len.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validated inside `read_utf16_arg`.
        let title = unsafe { read_utf16_arg(title_ptr, title_len) }?;
        // SAFETY: Validated inside `read_utf16_arg`.
        let app_name = unsafe { read_utf16_arg(app_name_ptr, app_name_len) }?;
        let initials = extract_initials(&title, &app_name);
        // SAFETY: Output pointers verified above.
        unsafe { write_utf16_out(&initials, out_buf, buf_cap, out_len) }
    })
}

/// Legacy `vn_appnotify_compute_icon_crop_bounds`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 shim signature required by M05_PowerPrivacyNotifyBaselineTests.cs until Gate C"
)]
pub extern "system" fn vn_appnotify_compute_icon_crop_bounds(
    bgra: *const u8,
    width: i32,
    height: i32,
    stride: i32,
    alpha_threshold: u8,
    out_crop: *mut VnIconCropRect,
    out_has_opaque: *mut u8,
    out_should_crop: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let bad_ptrs = bgra.is_null()
            || out_crop.is_null()
            || out_has_opaque.is_null()
            || out_should_crop.is_null();
        if bad_ptrs || width <= 0 || height <= 0 || stride < width.saturating_mul(4) {
            return Err(VnStatus::InvalidArg);
        }
        let byte_len = usize::try_from(height)
            .ok()
            .and_then(|h| usize::try_from(stride).ok()?.checked_mul(h))
            .ok_or(VnStatus::InvalidArg)?;
        // SAFETY: Caller provides at least `height * stride` BGRA bytes starting at `bgra`.
        let data = unsafe { std::slice::from_raw_parts(bgra, byte_len) };
        let view = BgraImageView {
            data,
            width,
            height,
            stride,
        };
        let crop =
            compute_icon_crop_bounds(view, alpha_threshold).map_err(|e| VnStatus::from(&e))?;
        let rect = VnIconCropRect {
            x: crop.rect.x,
            y: crop.rect.y,
            width: crop.rect.width,
            height: crop.rect.height,
        };
        // SAFETY: Output pointers verified non-null above.
        unsafe {
            write_unaligned_out(out_crop, rect)?;
            write_unaligned_out(out_has_opaque, u8::from(crop.has_opaque))?;
            write_unaligned_out(out_should_crop, u8::from(crop.should_crop))
        }
    })
}

/// Legacy `vn_claude_bridge_build_command`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 shim signature required by M05_PowerPrivacyNotifyBaselineTests.cs until Gate C"
)]
pub extern "system" fn vn_claude_bridge_build_command(
    script_ptr: *const u16,
    script_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_utf16_arg` validates length and nullness.
        let script = unsafe { read_utf16_arg(script_ptr, script_len) }?;
        let cmd = build_claude_bridge_command_utf8(&script);
        // SAFETY: `write_utf16_out` validates `out_len`/`out_cap`/`out_buf`.
        unsafe { write_utf16_out(&cmd, out_buf, out_cap, out_len) }
    })
}

/// Legacy `vn_ai_quota_notifications_create`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates output handle pointer inside ffi_guard"
)]
pub extern "system" fn vn_ai_quota_notifications_create(out_tracker: *mut isize) -> i32 {
    ffi_guard(|| {
        if out_tracker.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let h = QUOTA_TRACKERS
            .insert(Mutex::new(AiQuotaNotificationsTracker::default()))
            .map_err(|e| VnStatus::from(&e))?;
        let native_h = isize::try_from(h).map_err(|_| VnStatus::LimitExceeded)?;
        // SAFETY: `out_tracker` verified non-null.
        unsafe { write_unaligned_out(out_tracker, native_h) }
    })
}

/// Legacy `vn_ai_quota_notifications_destroy`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_ai_quota_notifications_destroy(tracker: isize) -> i32 {
    ffi_guard(|| {
        if tracker <= 0 {
            return Ok(());
        }
        let _ = QUOTA_TRACKERS.remove(tracker as i64);
        Ok(())
    })
}

/// Legacy `vn_ai_quota_notifications_evaluate`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 shim signature required by M05_PowerPrivacyNotifyBaselineTests.cs until Gate C"
)]
pub extern "system" fn vn_ai_quota_notifications_evaluate(
    tracker: isize,
    provider: i32,
    state: i32,
    account_ptr: *const u16,
    account_len: i32,
    bucket_ptr: *const u16,
    bucket_len: i32,
    label_ptr: *const u16,
    label_len: i32,
    duration_minutes: i32,
    used_percent: f64,
    reset_utc_ticks: i64,
    updated_utc_ticks: i64,
    now_utc_ticks: i64,
    out_threshold: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let h = QUOTA_TRACKERS
            .acquire(tracker as i64)
            .ok_or(VnStatus::InvalidArg)?;
        if out_threshold.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validated inside `read_utf16_arg`.
        let account = unsafe { read_utf16_arg(account_ptr, account_len) }?;
        // SAFETY: Validated inside `read_utf16_arg`.
        let bucket = unsafe { read_utf16_arg(bucket_ptr, bucket_len) }?;
        // SAFETY: Validated inside `read_utf16_arg`.
        let label = unsafe { read_utf16_arg(label_ptr, label_len) }?;

        let sample = QuotaEvalSample {
            provider,
            state,
            account: &account,
            bucket: &bucket,
            label: &label,
            duration_minutes,
            used_percent,
            reset_utc_ticks,
            updated_utc_ticks,
            now_utc_ticks,
        };
        let threshold = h
            .lock()
            .evaluate_sample(&sample)
            .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_threshold` verified non-null.
        unsafe { write_unaligned_out(out_threshold, threshold) }
    })
}

/// Legacy `vn_ai_quota_preview_register`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates HWND and output message pointer inside ffi_guard"
)]
pub extern "system" fn vn_ai_quota_preview_register(window: isize, out_message: *mut u32) -> i32 {
    ffi_guard(|| {
        if window == 0 || out_message.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        register_ai_preview_hwnd(window);
        // SAFETY: `out_message` verified non-null.
        unsafe { write_unaligned_out(out_message, 0x8001) }
    })
}

/// Legacy `vn_ai_quota_preview_unregister`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_ai_quota_preview_unregister(window: isize) -> i32 {
    ffi_guard(|| {
        unregister_ai_preview_hwnd(window);
        Ok(())
    })
}

/// Legacy `vn_ai_quota_preview_send`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates UTF-16 threshold/provider slices inside ffi_guard"
)]
pub extern "system" fn vn_ai_quota_preview_send(
    threshold_ptr: *const u16,
    threshold_len: i32,
    provider_ptr: *const u16,
    provider_len: i32,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: Validated inside `read_utf16_arg`.
        let thresh_s = unsafe { read_utf16_arg(threshold_ptr, threshold_len) }?;
        // SAFETY: Validated inside `read_utf16_arg`.
        let prov_s = unsafe { read_utf16_arg(provider_ptr, provider_len) }?;
        let thresh: i32 = match thresh_s.trim() {
            "20" | "50" | "75" | "90" | "95" => {
                thresh_s.trim().parse().map_err(|_| VnStatus::InvalidArg)?
            }
            _ => return Err(VnStatus::InvalidArg),
        };
        let prov_id = if prov_s.eq_ignore_ascii_case("codex") {
            0
        } else if prov_s.eq_ignore_ascii_case("claude") {
            1
        } else {
            return Err(VnStatus::InvalidArg);
        };
        if send_ai_quota_preview(prov_id, thresh) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Legacy `vn_ai_usage_compute_window_visual`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 shim signature required by M05_PowerPrivacyNotifyBaselineTests.cs until Gate C"
)]
pub extern "system" fn vn_ai_usage_compute_window_visual(
    used_percent: f64,
    duration_minutes: i32,
    has_resets_at: u8,
    resets_at_utc_ticks: i64,
    has_updated_at: u8,
    updated_at_utc_ticks: i64,
    now_utc_ticks: i64,
    out_visual: *mut VnAiQuotaWindowVisualOut,
) -> i32 {
    ffi_guard(|| {
        if out_visual.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let v = compute_window_visual(WindowVisualInput {
            used_percent,
            duration_minutes,
            has_resets_at: has_resets_at != 0,
            resets_at_utc_ticks,
            has_updated_at: has_updated_at != 0,
            updated_at_utc_ticks,
            now_utc_ticks,
        });
        let pod = VnAiQuotaWindowVisualOut {
            clamped_used_percent: v.clamped_used_percent,
            clamped_remaining_percent: v.clamped_remaining_percent,
            row_opacity: v.row_opacity,
            is_expired: v.is_expired,
            is_stale: v.is_stale,
            severity_tier: v.severity_tier,
            reset_mode: v.reset_mode,
            reset_hours: v.reset_hours,
            reset_minutes: v.reset_minutes,
        };
        // SAFETY: `out_visual` verified non-null.
        unsafe { write_unaligned_out(out_visual, pod) }
    })
}

/// Legacy `vn_ai_usage_compute_card_summary`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 shim signature required by M05_PowerPrivacyNotifyBaselineTests.cs until Gate C"
)]
pub extern "system" fn vn_ai_usage_compute_card_summary(
    state: i32,
    window_count: i32,
    has_updated_at: u8,
    updated_at_utc_ticks: i64,
    now_utc_ticks: i64,
    out_summary: *mut VnAiProviderCardSummaryOut,
) -> i32 {
    ffi_guard(|| {
        if out_summary.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let s = compute_card_summary(CardSummaryInput {
            state,
            window_count,
            has_updated_at: has_updated_at != 0,
            updated_at_utc_ticks,
            now_utc_ticks,
        });
        let pod = VnAiProviderCardSummaryOut {
            show_quota_rows: s.show_quota_rows,
            visible_window_count: s.visible_window_count,
            is_stale: s.is_stale,
            action_kind: s.action_kind,
        };
        // SAFETY: `out_summary` verified non-null.
        unsafe { write_unaligned_out(out_summary, pod) }
    })
}

/// Legacy `vn_ai_usage_resolve_claude_setup_state`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 shim signature required by M05_PowerPrivacyNotifyBaselineTests.cs until Gate C"
)]
pub extern "system" fn vn_ai_usage_resolve_claude_setup_state(
    usage_state: i32,
    has_settings_file: u8,
    has_status_line: u8,
    matches_bridge_command: u8,
    has_custom_api_endpoint: u8,
    out_action_kind: *mut u8,
    out_prompt_mode: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_action_kind.is_null() || out_prompt_mode.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let mut flags = 0u32;
        if has_settings_file != 0 {
            flags |= CLAUDE_SETUP_HAS_SETTINGS_FILE;
        }
        if has_status_line != 0 {
            flags |= CLAUDE_SETUP_HAS_STATUS_LINE;
        }
        if matches_bridge_command != 0 {
            flags |= CLAUDE_SETUP_MATCHES_BRIDGE;
        }
        if has_custom_api_endpoint != 0 {
            flags |= CLAUDE_SETUP_HAS_CUSTOM_ENDPOINT;
        }
        let (action_kind, prompt_mode) =
            resolve_claude_setup_state(ClaudeSetupStateInput { usage_state, flags });
        // SAFETY: Both output pointers verified non-null.
        unsafe {
            write_unaligned_out(out_action_kind, action_kind)?;
            write_unaligned_out(out_prompt_mode, prompt_mode)
        }
    })
}

/// Legacy `vn_ai_usage_resolve_account_windows`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates array slice and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_ai_usage_resolve_account_windows(
    entries: *const VnAiUsageWindowEntry,
    count: i32,
    out_short_idx: *mut i32,
    out_long_idx: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let count_usize = usize::try_from(count).map_err(|_| VnStatus::InvalidArg)?;
        if (count_usize > 0 && entries.is_null())
            || out_short_idx.is_null()
            || out_long_idx.is_null()
        {
            return Err(VnStatus::InvalidArg);
        }
        let mut vec = Vec::with_capacity(count_usize);
        for i in 0..count_usize {
            // SAFETY: `i < count` within caller array.
            let e = unsafe { ptr::read_unaligned(entries.add(i)) };
            vec.push(AiUsageWindowEntry {
                is_codex_bucket: e.is_codex_bucket != 0,
                matches_first_bucket: e.matches_first_bucket != 0,
                has_duration: e.has_duration != 0,
                duration_minutes: e.duration_minutes,
            });
        }
        let (short_idx, long_idx) = resolve_account_windows(&vec);
        // SAFETY: Both output pointers verified non-null.
        unsafe {
            write_unaligned_out(out_short_idx, short_idx)?;
            write_unaligned_out(out_long_idx, long_idx)
        }
    })
}

/// Legacy `vn_weather_service_clean_city`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 shim signature required by M05_PowerPrivacyNotifyBaselineTests.cs until Gate C"
)]
pub extern "system" fn vn_weather_service_clean_city(
    city_ptr: *const u16,
    city_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
    out_has_value: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_has_value.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf16_arg` validates length and nullness.
        let city = unsafe { read_utf16_arg(city_ptr, city_len) }?;
        let cleaned = clean_city(&city);
        // SAFETY: `out_has_value` verified non-null.
        unsafe { write_unaligned_out(out_has_value, u8::from(cleaned.is_some())) }?;
        let text = cleaned.as_deref().unwrap_or("");
        // SAFETY: `write_utf16_out` checks `out_len`/`out_cap`/`out_buf`.
        unsafe { write_utf16_out(text, out_buf, out_cap, out_len) }
    })
}

/// Legacy `vn_weather_service_describe_code`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates output buffer and length pointers inside ffi_guard"
)]
pub extern "system" fn vn_weather_service_describe_code(
    code: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let desc = describe_weather_code(code);
        // SAFETY: `write_utf16_out` validates `out_len`/`out_cap`/`out_buf`.
        unsafe { write_utf16_out(desc, out_buf, out_cap, out_len) }
    })
}

/// Legacy `vn_weather_service_round_temperature`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates output pointer inside ffi_guard"
)]
pub extern "system" fn vn_weather_service_round_temperature(
    value: f64,
    out_rounded: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let rounded = round_temperature(value);
        // SAFETY: `write_unaligned_out` validates non-null `out_rounded`.
        unsafe { write_unaligned_out(out_rounded, rounded) }
    })
}

/// Legacy `vn_weather_get_localization_key`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates output buffer and length pointers inside ffi_guard"
)]
pub extern "system" fn vn_weather_get_localization_key(
    weather_code: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let key = weather_localization_key(weather_code);
        // SAFETY: `write_utf16_out` validates `out_len`/`out_cap`/`out_buf`.
        unsafe { write_utf16_out(key, out_buf, out_cap, out_len) }
    })
}

/// Legacy `vn_weather_can_refresh`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 shim signature required by M05_PowerPrivacyNotifyBaselineTests.cs until Gate C"
)]
pub extern "system" fn vn_weather_can_refresh(
    enable_weather: u8,
    local_only: u8,
    allow_online: u8,
    is_fetching: u8,
    out_can_refresh: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let ok = weather_can_refresh(
            WeatherActiveFlags {
                enable_weather: enable_weather != 0,
                local_only: local_only != 0,
                allow_online: allow_online != 0,
            },
            is_fetching != 0,
        );
        // SAFETY: `write_unaligned_out` validates non-null `out_can_refresh`.
        unsafe { write_unaligned_out(out_can_refresh, u8::from(ok)) }
    })
}

/// Legacy `vn_weather_decide_settings_change`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 shim signature required by M05_PowerPrivacyNotifyBaselineTests.cs until Gate C"
)]
pub extern "system" fn vn_weather_decide_settings_change(
    input: *const VnWeatherSettingsInput,
    prev_city: *const u16,
    prev_len: i32,
    new_city: *const u16,
    new_len: i32,
    out_action: *mut i32,
    out_should_clear: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if input.is_null() || out_action.is_null() || out_should_clear.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `input` verified non-null; `read_unaligned` handles `Pack = 1`.
        let raw = unsafe { ptr::read_unaligned(input) };
        // SAFETY: Validated inside `read_utf16_arg`.
        let prev = unsafe { read_utf16_arg(prev_city, prev_len) }?;
        // SAFETY: Validated inside `read_utf16_arg`.
        let next = unsafe { read_utf16_arg(new_city, new_len) }?;
        let (action, clear) = decide_weather_settings_change(
            WeatherSettingsInput {
                previous: WeatherActiveFlags {
                    enable_weather: raw.previous_enable_weather != 0,
                    local_only: raw.previous_local_only != 0,
                    allow_online: raw.previous_allow_online != 0,
                },
                current: WeatherActiveFlags {
                    enable_weather: raw.enable_weather != 0,
                    local_only: raw.local_only != 0,
                    allow_online: raw.allow_online != 0,
                },
                is_running: raw.is_running != 0,
                is_fetching: raw.is_fetching != 0,
            },
            &prev,
            &next,
        );
        // SAFETY: Output pointers verified non-null.
        unsafe {
            write_unaligned_out(out_action, action as i32)?;
            write_unaligned_out(out_should_clear, u8::from(clear))
        }
    })
}
