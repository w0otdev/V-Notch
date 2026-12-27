//! ABI 2.2 coarse-grained `AiUsageMonitorHandle` exports.

use std::path::Path;

use vnotch_core::ai_usage::{
    AiUsageWindowEntry, CardSummaryInput, ClaudeSetupStateInput, WindowVisualInput,
    build_claude_bridge_command_utf8, compute_card_summary, compute_window_visual,
    resolve_account_windows, resolve_claude_setup_state,
};

use super::pods::{
    VnAiCardSummaryPod, VnAiCardSummaryRequest, VnAiWindowEntryPod, VnAiWindowVisualPod,
    VnAiWindowVisualRequest, VnNotifyActivateRequest, map_core_err, read_aligned_pod,
    read_utf8_slice, write_aligned_pod, write_owned_json, write_owned_string, write_u8_flag,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m05::{
    AiUsageMonitorHost, AiUsageMonitorSettings, check_ai_usage_path, find_codex_executable,
    inspect_claude_bridge_at, install_claude_bridge_at, read_ai_usage_file,
    register_ai_preview_hwnd_v2, remove_claude_bridge_at, send_ai_quota_preview,
    unregister_ai_preview_hwnd, write_ai_usage_file_atomic,
};

static AI_USAGE_HOSTS: HandleRegistry<AiUsageMonitorHost> = HandleRegistry::new();

/// Creates an `AiUsageMonitorHandle` (`vn_ai_usage_create`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness and alignment before writing inside ffi_guard"
)]
pub extern "system" fn vn_ai_usage_create(session: i64, out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        if out_handle.is_null() || !out_handle.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let handle = AI_USAGE_HOSTS
            .insert(AiUsageMonitorHost::for_session(session))
            .map_err(|e| map_core_err(&e))?;
        // SAFETY: `out_handle` was checked non-null and aligned above.
        unsafe { write_aligned_pod(out_handle, handle) }
    })
}

/// Destroys an `AiUsageMonitorHandle` (`vn_ai_usage_destroy`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_ai_usage_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if AI_USAGE_HOSTS.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Applies JSON settings to an `AiUsageMonitorHandle` (`vn_ai_usage_apply_settings`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates UTF-8 JSON buffer pointer and length inside ffi_guard"
)]
pub extern "system" fn vn_ai_usage_apply_settings(
    handle: i64,
    settings_json: *const u8,
    json_len: u32,
) -> i32 {
    ffi_guard(|| {
        let host = AI_USAGE_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        if json_len == 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf8_slice` checks nullness and UTF-8 validity.
        let raw = unsafe { read_utf8_slice(settings_json, json_len) }?;
        let settings: AiUsageMonitorSettings =
            serde_json::from_str(raw).map_err(|_| VnStatus::InvalidArg)?;
        host.apply_settings(settings);
        Ok(())
    })
}

/// Refreshes enabled AI usage monitors (`vn_ai_usage_refresh`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_ai_usage_refresh(handle: i64, force_codex: u8) -> i32 {
    ffi_guard(|| {
        let host = AI_USAGE_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        host.refresh(force_codex != 0)
            .map(|_| ())
            .map_err(|e| map_core_err(&e))
    })
}

/// Serializes combined AI usage snapshot + triggered quota alerts as UTF-8 JSON (`vn_ai_usage_snapshot`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates `out_json` nullness and alignment before writing inside ffi_guard"
)]
pub extern "system" fn vn_ai_usage_snapshot(handle: i64, out_json: *mut VnOwnedBytes) -> i32 {
    ffi_guard(|| {
        if out_json.is_null() || !out_json.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let host = AI_USAGE_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let snap = host.snapshot();
        // SAFETY: `write_owned_json` validates non-null and natural alignment on `out_json`.
        unsafe { write_owned_json(out_json, &snap) }
    })
}

/// Executes a Claude bridge lifecycle operation (`0=inspect, 1=install, 2=remove, 3=sample`) (`vn_ai_usage_claude_bridge_op`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates `out_json` nullness and alignment before writing inside ffi_guard"
)]
pub extern "system" fn vn_ai_usage_claude_bridge_op(
    handle: i64,
    op: u32,
    out_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_json.is_null() || !out_json.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let host = AI_USAGE_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let result = host.claude_bridge_op(op).map_err(|e| map_core_err(&e))?;
        // SAFETY: `write_owned_json` validates non-null and alignment on `out_json`.
        unsafe { write_owned_json(out_json, &result) }
    })
}

/// Dispatches an AI quota alert preview message (`vn_ai_usage_preview_send`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates UTF-8 provider slice pointer and length inside ffi_guard"
)]
pub extern "system" fn vn_ai_usage_preview_send(
    handle: i64,
    threshold_pct: u32,
    provider_utf8: *const u8,
    provider_len: u32,
) -> i32 {
    ffi_guard(|| {
        let _host = AI_USAGE_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `read_utf8_slice` validates pointer bounds and UTF-8.
        let provider = unsafe { read_utf8_slice(provider_utf8, provider_len) }?;
        let provider_id = if provider.eq_ignore_ascii_case("codex") {
            0
        } else if provider.eq_ignore_ascii_case("claude") {
            1
        } else {
            return Err(VnStatus::InvalidArg);
        };
        if !matches!(threshold_pct, 20 | 50 | 75 | 90 | 95) {
            return Err(VnStatus::InvalidArg);
        }
        let threshold_i32 = i32::try_from(threshold_pct).map_err(|_| VnStatus::InvalidArg)?;
        if send_ai_quota_preview(provider_id, threshold_i32) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Computes visual state for one AI quota window (`vn_ai_usage_compute_window_visual_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates aligned input/output POD pointers inside ffi_guard"
)]
pub extern "system" fn vn_ai_usage_compute_window_visual_v2(
    req: *const VnAiWindowVisualRequest,
    out_visual: *mut VnAiWindowVisualPod,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_aligned_pod` validates non-null and natural alignment.
        let r = unsafe { read_aligned_pod(req) }?;
        let v = compute_window_visual(WindowVisualInput {
            used_percent: r.used_percent,
            duration_minutes: r.duration_minutes,
            has_resets_at: (r.flags & 1) != 0,
            resets_at_utc_ticks: r.resets_at_utc_ticks,
            has_updated_at: (r.flags & 2) != 0,
            updated_at_utc_ticks: r.updated_at_utc_ticks,
            now_utc_ticks: r.now_utc_ticks,
        });
        let pod = VnAiWindowVisualPod {
            clamped_used_percent: v.clamped_used_percent,
            clamped_remaining_percent: v.clamped_remaining_percent,
            row_opacity: v.row_opacity,
            reset_hours: v.reset_hours,
            reset_minutes: v.reset_minutes,
            is_expired: v.is_expired,
            is_stale: v.is_stale,
            severity_tier: v.severity_tier,
            reset_mode: v.reset_mode,
            pad0: 0,
        };
        // SAFETY: `write_aligned_pod` validates non-null and natural alignment.
        unsafe { write_aligned_pod(out_visual, pod) }
    })
}

/// Computes provider card summary layout state (`vn_ai_usage_compute_card_summary_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates aligned input/output POD pointers inside ffi_guard"
)]
pub extern "system" fn vn_ai_usage_compute_card_summary_v2(
    req: *const VnAiCardSummaryRequest,
    out_summary: *mut VnAiCardSummaryPod,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_aligned_pod` validates non-null and natural alignment.
        let r = unsafe { read_aligned_pod(req) }?;
        let s = compute_card_summary(CardSummaryInput {
            state: r.state,
            window_count: r.window_count,
            has_updated_at: r.has_updated_at != 0,
            updated_at_utc_ticks: r.updated_at_utc_ticks,
            now_utc_ticks: r.now_utc_ticks,
        });
        let pod = VnAiCardSummaryPod {
            visible_window_count: s.visible_window_count,
            show_quota_rows: s.show_quota_rows,
            is_stale: s.is_stale,
            action_kind: s.action_kind,
            pad0: 0,
        };
        // SAFETY: `write_aligned_pod` validates non-null and natural alignment.
        unsafe { write_aligned_pod(out_summary, pod) }
    })
}

/// Resolves Claude setup state action kind and prompt mode (`vn_ai_usage_resolve_claude_setup_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates output byte and aligned i32 pointers inside ffi_guard"
)]
pub extern "system" fn vn_ai_usage_resolve_claude_setup_v2(
    usage_state: i32,
    flags: u32,
    out_action_kind: *mut u8,
    out_prompt_mode: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_action_kind.is_null() || out_prompt_mode.is_null() || !out_prompt_mode.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let (action_kind, prompt_mode) =
            resolve_claude_setup_state(ClaudeSetupStateInput { usage_state, flags });
        // SAFETY: Both `out_action_kind` and aligned `out_prompt_mode` were verified non-null above.
        unsafe { std::ptr::write(out_action_kind, action_kind) };
        // SAFETY: `write_aligned_pod` validates non-null and natural alignment.
        unsafe { write_aligned_pod(out_prompt_mode, prompt_mode) }
    })
}

/// Resolves short and long quota window indices for compact widgets (`vn_ai_usage_resolve_account_windows_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates aligned entry slice and output i32 pointers inside ffi_guard"
)]
pub extern "system" fn vn_ai_usage_resolve_account_windows_v2(
    entries: *const VnAiWindowEntryPod,
    count: u32,
    out_short_idx: *mut i32,
    out_long_idx: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_short_idx.is_null()
            || !out_short_idx.is_aligned()
            || out_long_idx.is_null()
            || !out_long_idx.is_aligned()
            || (count > 0 && (entries.is_null() || !entries.is_aligned()))
        {
            return Err(VnStatus::InvalidArg);
        }
        let slice = if count == 0 {
            &[]
        } else {
            // SAFETY: `entries` is non-null, aligned, and valid for `count` items.
            unsafe { std::slice::from_raw_parts(entries, count as usize) }
        };
        let core_entries: Vec<AiUsageWindowEntry> = slice
            .iter()
            .map(|e| AiUsageWindowEntry {
                is_codex_bucket: e.is_codex_bucket != 0,
                matches_first_bucket: e.matches_first_bucket != 0,
                has_duration: e.has_duration != 0,
                duration_minutes: e.duration_minutes,
            })
            .collect();
        let (short_idx, long_idx) = resolve_account_windows(&core_entries);
        // SAFETY: `write_aligned_pod` validates non-null and alignment.
        unsafe { write_aligned_pod(out_short_idx, short_idx) }?;
        // SAFETY: `write_aligned_pod` validates non-null and alignment.
        unsafe { write_aligned_pod(out_long_idx, long_idx) }
    })
}

/// Registers the AI quota preview target window handle (`vn_ai_usage_preview_register`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates aligned `out_message` pointer inside ffi_guard"
)]
pub extern "system" fn vn_ai_usage_preview_register(window: isize, out_message: *mut u32) -> i32 {
    ffi_guard(|| {
        if out_message.is_null() || !out_message.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let msg = register_ai_preview_hwnd_v2(window).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `write_aligned_pod` validates non-null and natural alignment.
        unsafe { write_aligned_pod(out_message, msg) }
    })
}

/// Unregisters the AI quota preview target window handle (`vn_ai_usage_preview_unregister`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_ai_usage_preview_unregister(window: isize) -> i32 {
    ffi_guard(|| {
        unregister_ai_preview_hwnd(window);
        Ok(())
    })
}

/// Checks whether a valid Codex CLI executable can be resolved (`vn_ai_usage_has_codex`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates UTF-8 path slice and output byte pointer inside ffi_guard"
)]
pub extern "system" fn vn_ai_usage_has_codex(
    configured_utf8: *const u8,
    configured_len: u32,
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_utf8_slice` validates `configured_len == 0` or readable UTF-8 bytes.
        let configured = unsafe { read_utf8_slice(configured_utf8, configured_len) }?;
        let found = find_codex_executable(configured).is_some();
        // SAFETY: `write_u8_flag` validates non-null `out_found`.
        unsafe { write_u8_flag(out_found, found) }
    })
}

/// Formats the PowerShell status-line bridge command for `script_utf8` (`vn_claude_bridge_build_command_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates UTF-8 slice and aligned VnOwnedBytes output inside ffi_guard"
)]
pub extern "system" fn vn_claude_bridge_build_command_v2(
    script_utf8: *const u8,
    script_len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_utf8_slice` validates pointer bounds and UTF-8.
        let script = unsafe { read_utf8_slice(script_utf8, script_len) }?;
        let cmd = build_claude_bridge_command_utf8(script);
        // SAFETY: `write_owned_string` validates non-null and natural alignment on `out_utf8`.
        unsafe { write_owned_string(out_utf8, cmd) }
    })
}

/// Runs a Claude bridge operation (`0=Inspect, 1=Install, 2=Remove`) on explicit `(data_dir, settings_path)` (`vn_claude_bridge_custom_op_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates aligned request and VnOwnedBytes output inside ffi_guard"
)]
pub extern "system" fn vn_claude_bridge_custom_op_v2(
    op: u32,
    paths: *const VnNotifyActivateRequest,
    out_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_json.is_null() || !out_json.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_aligned_pod` validates non-null and alignment.
        let r = unsafe { read_aligned_pod(paths) }?;
        // SAFETY: `read_utf8_slice` validates UTF-8 slice bounds.
        let data_dir = Path::new(unsafe { read_utf8_slice(r.app_id_utf8, r.id_len) }?);
        // SAFETY: `read_utf8_slice` validates UTF-8 slice bounds.
        let settings_path = Path::new(unsafe { read_utf8_slice(r.app_name_utf8, r.name_len) }?);
        let value = match op {
            0 => serde_json::to_value(inspect_claude_bridge_at(data_dir, settings_path))
                .map_err(|_| VnStatus::Fail)?,
            1 => {
                let res = install_claude_bridge_at(data_dir, settings_path)
                    .map_err(|e| map_core_err(&e))?;
                serde_json::to_value(res).map_err(|_| VnStatus::Fail)?
            }
            2 => {
                let removed = remove_claude_bridge_at(data_dir, settings_path)
                    .map_err(|e| map_core_err(&e))?;
                serde_json::json!({ "removed": removed })
            }
            _ => return Err(VnStatus::InvalidArg),
        };
        // SAFETY: `write_owned_json` validates non-null and alignment.
        unsafe { write_owned_json(out_json, &value) }
    })
}

/// Performs a reparse-guarded AI usage file operation (`0=CheckPath, 1=Read, 2=WriteAtomic`) (`vn_ai_usage_file_op_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates aligned request and optional VnOwnedBytes output inside ffi_guard"
)]
pub extern "system" fn vn_ai_usage_file_op_v2(
    op: u32,
    req: *const VnNotifyActivateRequest,
    max_bytes: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_aligned_pod` validates non-null and alignment.
        let r = unsafe { read_aligned_pod(req) }?;
        // SAFETY: `read_utf8_slice` validates UTF-8 slice bounds.
        let path = Path::new(unsafe { read_utf8_slice(r.app_id_utf8, r.id_len) }?);
        match op {
            0 => check_ai_usage_path(path).map_err(|e| map_core_err(&e)),
            1 => {
                let text =
                    read_ai_usage_file(path, max_bytes as usize).map_err(|e| map_core_err(&e))?;
                // SAFETY: `write_owned_string` validates non-null and alignment.
                unsafe { write_owned_string(out_utf8, text) }
            }
            2 => {
                // SAFETY: `read_utf8_slice` validates UTF-8 slice bounds.
                let content = unsafe { read_utf8_slice(r.app_name_utf8, r.name_len) }?;
                write_ai_usage_file_atomic(path, content).map_err(|e| map_core_err(&e))
            }
            _ => Err(VnStatus::InvalidArg),
        }
    })
}
