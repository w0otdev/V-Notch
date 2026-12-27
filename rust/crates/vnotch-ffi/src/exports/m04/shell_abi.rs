//! M04 C ABI 2.2 coarse handle-based exports (sessions, hooks, watches, single-instance, coordinator).

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" FFI export validates pointer nullness, lengths, and alignment inside ffi_guard"
)]

use std::sync::Arc;

use parking_lot::Mutex;
use vnotch_core::platform::{
    CompactPillAcquireResult, CompactPillSlot, FullscreenEvalParams, FullscreenHidePolicy,
    NotchShapeState, NotchView, ShellCoordinator, SpotlightKeyboardConfig,
    TransitionDispatchOutcome, TransitionPlan,
};

use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::events::{
    ShellEvent, acquire_shell_event_session, create_shell_event_session,
    destroy_shell_event_session, resolve_shell_event_queue,
};
use crate::handles::HandleRegistry;
use crate::sys::m03::to_wide_null;
use crate::sys::m04::desktop_probe::{fullscreen_classify_for_hwnd, fullscreen_get_window_monitor};
use crate::sys::m04::hooks::{
    RegistryWatchParams, consume_registry_watch, create_registry_watch, destroy_input_hook,
    destroy_registry_watch, install_foreground_hook, install_keyboard_hook, install_raw_mouse_hook,
    set_keyboard_spotlight_config, set_raw_mouse_excluded_hwnd,
};
use crate::sys::m04::single_instance::SingleInstanceMutex;
use crate::sys::m04::win32_misc::last_win32_error;

use super::pods::{
    VnCompactPillOut, VnCompactPillRequest, VnFullscreenEvalOut, VnFullscreenEvalRequest,
    VnHoverConfigureRequest, VnHoverStepOut, VnHoverStepRequest, VnIdleHideStepOut,
    VnIdleHideStepRequest, VnRegistryWatchCreateRequest, VnShellDispatchRequest,
    VnSingleInstanceAcquireReq, VnTransitionPlanPod, VnTransitionSnapshotPod, ensure_out_ptr,
    read_req, read_utf8, to_status, write_out, write_out_bool,
};

struct ShellCoordinatorHandle {
    state: Mutex<ShellCoordinator>,
    queue: Arc<crate::events::EventQueue<ShellEvent>>,
}

static SHELL_COORDS: HandleRegistry<ShellCoordinatorHandle> = HandleRegistry::new();
static SINGLE_INSTANCES: HandleRegistry<SingleInstanceMutex> = HandleRegistry::new();

fn map_hive_id(hive_id: u32) -> Result<isize, VnStatus> {
    match hive_id {
        0 => Ok(0x8000_0001_u32.cast_signed() as isize), // HKEY_CURRENT_USER
        1 => Ok(0x8000_0002_u32.cast_signed() as isize), // HKEY_LOCAL_MACHINE
        2 => Ok(0x8000_0000_u32.cast_signed() as isize), // HKEY_CLASSES_ROOT
        3 => Ok(0x8000_0003_u32.cast_signed() as isize), // HKEY_USERS
        _ => Err(VnStatus::InvalidArg),
    }
}

fn plan_to_pod(plan: TransitionPlan) -> VnTransitionPlanPod {
    VnTransitionPlanPod {
        transition_id: plan.transition_id,
        from_view: plan.from_view as i32,
        from_shape: plan.from_shape as i32,
        target_view: plan.target_view as i32,
        target_shape: plan.target_shape as i32,
        should_dispatch: u8::from(plan.should_dispatch),
        is_deferred_countdown: u8::from(plan.is_deferred_countdown),
        reserved: [0; 6],
    }
}

fn outcome_to_snapshot_pod(outcome: &TransitionDispatchOutcome) -> VnTransitionSnapshotPod {
    VnTransitionSnapshotPod {
        active_transition_id: outcome.snapshot.active_transition_id,
        current_view: outcome.snapshot.current_view as i32,
        target_view: outcome.snapshot.target_view as i32,
        shape_state: outcome.snapshot.shape_state as i32,
        ownership: outcome.snapshot.ownership as i32,
        restore_view_on_spotlight: outcome.snapshot.view_to_restore_on_spotlight_close as i32,
        is_transition_active: u8::from(outcome.snapshot.is_transition_active),
        has_pending_countdown: u8::from(outcome.snapshot.has_pending_countdown_completion),
        is_effectively_visible: u8::from(outcome.snapshot.is_effectively_visible),
        won: u8::from(outcome.won),
    }
}

// ---------------------------------------------------------------------------
// Shell Event Sessions
// ---------------------------------------------------------------------------

/// Creates an M04 [`ShellEvent`] queue session with coalesced `PostMessageW` target `target_hwnd`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_events_create(target_hwnd: isize, out_session: *mut i64) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_session)?;
        let handle = create_shell_event_session(target_hwnd).map_err(to_status)?;
        write_out(out_session, handle)?;
        Ok(())
    })
}

/// Polls up to `max_events` queued [`ShellEvent`] items serialized as a JSON array into `out_json_utf8`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_events_poll(
    session: i64,
    max_events: u32,
    out_json_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_json_utf8.is_null() || !out_json_utf8.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let Some(queue) = acquire_shell_event_session(session) else {
            return Err(VnStatus::InvalidArg);
        };
        let cap = usize::try_from(max_events).unwrap_or(256).min(1024);
        let mut events = Vec::with_capacity(cap.min(64));
        let _ = queue.drain_into(&mut events, cap);
        let owned = if events.is_empty() {
            VnOwnedBytes::empty()
        } else {
            let json = serde_json::to_vec(&events).map_err(|_| VnStatus::Fail)?;
            VnOwnedBytes::from_vec(json).map_err(to_status)?
        };
        write_out(out_json_utf8, owned)?;
        Ok(())
    })
}

/// Destroys a [`ShellEvent`] session handle.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_events_destroy(session: i64) -> i32 {
    ffi_guard(|| {
        let _ = destroy_shell_event_session(session);
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// OS Input & Foreground Hooks
// ---------------------------------------------------------------------------

/// Installs a dedicated OS-thread Spotlight keyboard hook (`WH_KEYBOARD_LL`) publishing events to `session`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_input_hook_create_keyboard(
    session: i64,
    capture_spotlight: u8,
    out_handle: *mut i64,
    out_win32_err: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_handle.is_null() || !out_handle.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        if !out_win32_err.is_null() {
            write_out(out_win32_err, 0)?;
        }
        let queue = resolve_shell_event_queue(session);
        let cfg = SpotlightKeyboardConfig {
            enabled: capture_spotlight != 0,
            fallback: false,
            open: false,
            escape_session: 0,
        };
        match install_keyboard_hook(queue, cfg) {
            Ok(h) => {
                write_out(out_handle, h)?;
                Ok(())
            }
            Err(err) => {
                if !out_win32_err.is_null() {
                    write_out(out_win32_err, last_win32_error())?;
                }
                Err(to_status(err))
            }
        }
    })
}

/// Updates Spotlight keyboard hook flags (`bit0=enabled, bit1=fallback, bit2=open`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_input_hook_set_spotlight_config(hook_handle: i64, flags: u32) -> i32 {
    ffi_guard(|| {
        set_keyboard_spotlight_config(hook_handle, flags).map_err(to_status)?;
        Ok(())
    })
}

/// Installs a dedicated OS-thread raw mouse `WM_INPUT` hook publishing left-clicks to `session`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_input_hook_create_raw_mouse(
    session: i64,
    out_handle: *mut i64,
    out_win32_err: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_handle.is_null() || !out_handle.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        if !out_win32_err.is_null() {
            write_out(out_win32_err, 0)?;
        }
        let queue = resolve_shell_event_queue(session);
        match install_raw_mouse_hook(queue, 0) {
            Ok(h) => {
                write_out(out_handle, h)?;
                Ok(())
            }
            Err(err) => {
                if !out_win32_err.is_null() {
                    write_out(out_win32_err, last_win32_error())?;
                }
                Err(to_status(err))
            }
        }
    })
}

/// Installs a dedicated OS-thread `EVENT_SYSTEM_FOREGROUND` hook (`hide_flags: bit0=exclusive, bit1=windowed`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_input_hook_create_foreground(
    session: i64,
    notch_hwnd: i64,
    hide_flags: u32,
    out_handle: *mut i64,
) -> i32 {
    ffi_guard(|| {
        if out_handle.is_null() || !out_handle.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let queue = resolve_shell_event_queue(session);
        let policy = FullscreenHidePolicy {
            hide_on_exclusive: (hide_flags & 1) != 0,
            hide_on_windowed: (hide_flags & 2) != 0,
        };
        let hwnd = isize::try_from(notch_hwnd).map_err(|_| VnStatus::InvalidArg)?;
        let handle = install_foreground_hook(queue, hwnd, policy).map_err(to_status)?;
        write_out(out_handle, handle)?;
        Ok(())
    })
}

/// Updates the excluded WPF window HWND for an active raw-mouse hook handle.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_input_hook_set_raw_mouse_excluded_hwnd(
    hook_handle: i64,
    excluded_hwnd: isize,
) -> i32 {
    ffi_guard(|| {
        set_raw_mouse_excluded_hwnd(hook_handle, excluded_hwnd).map_err(to_status)?;
        Ok(())
    })
}

/// Destroys an active input or foreground hook handle and joins its OS thread.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_input_hook_destroy(hook_handle: i64) -> i32 {
    ffi_guard(|| {
        let _ = destroy_input_hook(hook_handle);
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Registry Watch
// ---------------------------------------------------------------------------

/// Creates an async Win32 registry key watcher for UTF-8 subkey path.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_registry_watch_create_utf8(
    req: *const VnRegistryWatchCreateRequest,
    out_handle: *mut i64,
) -> i32 {
    ffi_guard(|| {
        let parsed = read_req(req)?;
        if out_handle.is_null() || !out_handle.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let subkey = unsafe { read_utf8(parsed.subkey_utf8, parsed.subkey_len) }?;
        if subkey.is_empty() || subkey.as_bytes().contains(&0) {
            return Err(VnStatus::InvalidArg);
        }
        let root_hkey = map_hive_id(parsed.hive_id)?;
        let wide_nul = to_wide_null(subkey).map_err(to_status)?;
        let queue = (parsed.session > 0).then(|| resolve_shell_event_queue(parsed.session));
        let handle = create_registry_watch(
            &wide_nul,
            RegistryWatchParams {
                root_hkey,
                caller_signal_handle: 0,
                queue,
                watch_tag: parsed.watch_tag,
            },
        )
        .map_err(to_status)?;
        write_out(out_handle, handle)?;
        Ok(())
    })
}

/// Atomically reads and clears the registry-changed flag on `handle`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_registry_watch_consume(handle: i64, out_changed: *mut u8) -> i32 {
    ffi_guard(|| {
        if out_changed.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let Some(changed) = consume_registry_watch(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        write_out_bool(out_changed, changed)?;
        Ok(())
    })
}

/// Closes a registry watch handle and joins its worker thread.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_registry_watch_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        let _ = destroy_registry_watch(handle);
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Single Instance Guard
// ---------------------------------------------------------------------------

/// Acquires or opens a named Win32 single-instance mutex (`null` selects current-user SID mutex).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_single_instance_acquire(
    req: *const VnSingleInstanceAcquireReq,
    out_handle: *mut i64,
    out_is_owner: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let parsed = read_req(req)?;
        if out_handle.is_null() || !out_handle.is_aligned() || out_is_owner.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let mutex_name_opt = if parsed.mutex_name_utf8.is_null() {
            if parsed.name_len != 0 {
                return Err(VnStatus::InvalidArg);
            }
            None
        } else {
            // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
            let s = unsafe { read_utf8(parsed.mutex_name_utf8, parsed.name_len) }?;
            if s.is_empty() {
                return Err(VnStatus::InvalidArg);
            }
            Some(s)
        };
        let (mutex, owned) =
            SingleInstanceMutex::acquire(mutex_name_opt, parsed.wait_for_restart_ms)
                .map_err(to_status)?;
        let handle = SINGLE_INSTANCES.insert(mutex).map_err(to_status)?;
        write_out(out_handle, handle)?;
        write_out_bool(out_is_owner, owned)?;
        Ok(())
    })
}

/// Waits up to `timeout_ms` on an existing single-instance handle to claim ownership.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_single_instance_wait(
    handle: i64,
    timeout_ms: u32,
    out_acquired: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_acquired.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let Some(lease) = SINGLE_INSTANCES.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let acquired = lease.wait(timeout_ms).map_err(to_status)?;
        write_out_bool(out_acquired, acquired)?;
        Ok(())
    })
}

/// Releases and destroys a single-instance handle.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_single_instance_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        let _ = SINGLE_INSTANCES.remove(handle);
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Shell Coordinator Handle
// ---------------------------------------------------------------------------

/// Creates a stateful [`ShellCoordinator`] bound to `session`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_coordinator_create(session: i64, out_coord: *mut i64) -> i32 {
    ffi_guard(|| {
        if out_coord.is_null() || !out_coord.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let queue = resolve_shell_event_queue(session);
        let handle = SHELL_COORDS
            .insert(ShellCoordinatorHandle {
                state: Mutex::new(ShellCoordinator::new()),
                queue,
            })
            .map_err(to_status)?;
        write_out(out_coord, handle)?;
        Ok(())
    })
}

/// Destroys a [`ShellCoordinator`] handle.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_coordinator_destroy(coord: i64) -> i32 {
    ffi_guard(|| {
        if let Some(lease) = SHELL_COORDS.acquire(coord) {
            lease.state.lock().transitions.dispose();
        }
        let _ = SHELL_COORDS.remove(coord);
        Ok(())
    })
}

fn dispatch_view_or_spotlight(
    coord: &mut ShellCoordinator,
    req: VnShellDispatchRequest,
    plan_pod: &mut VnTransitionPlanPod,
) -> Result<TransitionDispatchOutcome, VnStatus> {
    match req.op {
        0 => {
            let view = NotchView::from_i32(req.view).ok_or(VnStatus::InvalidArg)?;
            let is_music = (req.flags & 1) != 0;
            let reason = if (req.flags & 2) != 0 {
                "CountdownCompletion"
            } else {
                ""
            };
            Ok(coord.transitions.request_view(view, reason, is_music))
        }
        1 => Ok(coord.transitions.complete_transition(req.id_arg)),
        2 => Ok(coord.transitions.cancel_transition(req.id_arg)),
        3 => {
            let (session_id, snap) = coord.transitions.begin_spotlight_handoff();
            plan_pod.transition_id = session_id;
            Ok(TransitionDispatchOutcome {
                won: true,
                plan: None,
                snapshot: snap,
            })
        }
        4 => Ok(coord
            .transitions
            .complete_spotlight_handoff(req.id_arg, (req.flags & 1) != 0)),
        _ => Err(VnStatus::InvalidArg),
    }
}

fn dispatch_coordinator_op(
    coord: &mut ShellCoordinator,
    queue: &crate::events::EventQueue<ShellEvent>,
    req: VnShellDispatchRequest,
) -> Result<(VnTransitionPlanPod, VnTransitionSnapshotPod), VnStatus> {
    let mut plan_pod = VnTransitionPlanPod::default();
    let outcome = match req.op {
        0..=4 => dispatch_view_or_spotlight(coord, req, &mut plan_pod)?,
        5 => coord.transitions.notify_countdown_completed(),
        6 => {
            let view = NotchView::from_i32(req.view).ok_or(VnStatus::InvalidArg)?;
            let shape = NotchShapeState::from_i32(req.shape).ok_or(VnStatus::InvalidArg)?;
            coord.transitions.force_state(view, shape)
        }
        7 => coord
            .transitions
            .set_effectively_visible((req.flags & 1) != 0),
        8 => {
            plan_pod.transition_id = coord.transitions.next_generation();
            TransitionDispatchOutcome {
                won: true,
                plan: None,
                snapshot: coord.transitions.snapshot(),
            }
        }
        9 => {
            coord.invisible_mode = !coord.invisible_mode;
            let _ = queue.push(ShellEvent::InvisibleSaveRequested {
                invisible_mode: coord.invisible_mode,
            });
            coord
                .transitions
                .set_effectively_visible(!coord.invisible_mode)
        }
        _ => return Err(VnStatus::InvalidArg),
    };
    if let Some(plan) = outcome.plan {
        plan_pod = plan_to_pod(plan);
    }
    Ok((plan_pod, outcome_to_snapshot_pod(&outcome)))
}

/// Executes a transition or invisible-mode coordinator command (`op = 0..=9`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_coordinator_dispatch(
    coord: i64,
    req: *const VnShellDispatchRequest,
    out_plan: *mut VnTransitionPlanPod,
    out_snapshot: *mut VnTransitionSnapshotPod,
) -> i32 {
    ffi_guard(|| {
        let parsed = read_req(req)?;
        if out_plan.is_null()
            || !out_plan.is_aligned()
            || out_snapshot.is_null()
            || !out_snapshot.is_aligned()
        {
            return Err(VnStatus::InvalidArg);
        }
        let Some(lease) = SHELL_COORDS.acquire(coord) else {
            return Err(VnStatus::InvalidArg);
        };
        let (plan_pod, snap_pod) = {
            let mut guard = lease.state.lock();
            dispatch_coordinator_op(&mut guard, &lease.queue, parsed)?
        };
        write_out(out_plan, plan_pod)?;
        write_out(out_snapshot, snap_pod)?;
        Ok(())
    })
}

/// Reads the current immutable snapshot of `coord`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_coordinator_snapshot(
    coord: i64,
    out_snapshot: *mut VnTransitionSnapshotPod,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_snapshot)?;
        let Some(lease) = SHELL_COORDS.acquire(coord) else {
            return Err(VnStatus::InvalidArg);
        };
        let snap = lease.state.lock().transitions.snapshot();
        let pod = VnTransitionSnapshotPod {
            active_transition_id: snap.active_transition_id,
            current_view: snap.current_view as i32,
            target_view: snap.target_view as i32,
            shape_state: snap.shape_state as i32,
            ownership: snap.ownership as i32,
            restore_view_on_spotlight: snap.view_to_restore_on_spotlight_close as i32,
            is_transition_active: u8::from(snap.is_transition_active),
            has_pending_countdown: u8::from(snap.has_pending_countdown_completion),
            is_effectively_visible: u8::from(snap.is_effectively_visible),
            won: 1,
        };
        write_out(out_snapshot, pod)?;
        Ok(())
    })
}

const fn pill_out(
    arbiter: &vnotch_core::platform::CompactPillArbiter,
    preempted: i32,
    token: i32,
    ok: bool,
) -> VnCompactPillOut {
    VnCompactPillOut {
        rev: arbiter.revision(),
        preempted,
        token,
        ok: if ok { 1 } else { 0 },
        reserved: [0; 3],
        active_slot: arbiter.active_slot() as i32,
    }
}

fn dispatch_compact_pill_op(
    arbiter: &mut vnotch_core::platform::CompactPillArbiter,
    parsed: VnCompactPillRequest,
) -> Result<VnCompactPillOut, VnStatus> {
    match parsed.op {
        0 => {
            let slot =
                CompactPillSlot::from_i32(parsed.slot_or_token).ok_or(VnStatus::InvalidArg)?;
            let res: CompactPillAcquireResult = arbiter.try_acquire(slot);
            Ok(pill_out(arbiter, res.preempted as i32, res.token, res.won))
        }
        1 => {
            arbiter.release(parsed.slot_or_token);
            Ok(pill_out(arbiter, 0, arbiter.active_token(), true))
        }
        2 => {
            arbiter.force_clear();
            Ok(pill_out(arbiter, 0, 0, true))
        }
        3 => {
            let ok = arbiter.can_restore_media(parsed.expected_rev);
            Ok(pill_out(arbiter, 0, arbiter.active_token(), ok))
        }
        4 => {
            let slot =
                CompactPillSlot::from_i32(parsed.slot_or_token).ok_or(VnStatus::InvalidArg)?;
            let ok = arbiter.can_acquire(slot);
            Ok(pill_out(arbiter, 0, arbiter.active_token(), ok))
        }
        _ => Err(VnStatus::InvalidArg),
    }
}

/// Executes a compact pill arbitration command (`0=TryAcquire, 1=Release, 2=ForceClear, 3=CanRestoreMedia, 4=CanAcquire`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_compact_pill_command(
    coord: i64,
    req: *const VnCompactPillRequest,
    out_res: *mut VnCompactPillOut,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_res)?;
        let parsed = read_req(req)?;
        let Some(lease) = SHELL_COORDS.acquire(coord) else {
            return Err(VnStatus::InvalidArg);
        };
        let out = {
            let mut guard = lease.state.lock();
            dispatch_compact_pill_op(&mut guard.arbiter, parsed)?
        };
        write_out(out_res, out)?;
        Ok(())
    })
}

/// Updates hover bounds, margin, responsiveness, or resets hover hysteresis (`flags: bit0=responsive, bit1=reset, bit2=update_bounds`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_hover_configure(
    coord: i64,
    req: *const VnHoverConfigureRequest,
) -> i32 {
    ffi_guard(|| {
        let parsed = read_req(req)?;
        let Some(lease) = SHELL_COORDS.acquire(coord) else {
            return Err(VnStatus::InvalidArg);
        };
        let mut guard = lease.state.lock();
        if (parsed.flags & 4) != 0 {
            guard.hover.update_bounds((
                parsed.notch_left,
                parsed.notch_top,
                parsed.notch_width,
                parsed.notch_height,
            ));
        }
        if parsed.hover_zone_margin >= 0 {
            guard.hover.hover_zone_margin = parsed.hover_zone_margin;
        }
        guard.hover.responsive = (parsed.flags & 1) != 0;
        if (parsed.flags & 2) != 0 {
            guard.hover.reset();
        }
        Ok(())
    })
}

/// Advances hover hysteresis state for `(px, py)` at `now_ms`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_step_hover(
    coord: i64,
    req: *const VnHoverStepRequest,
    out_res: *mut VnHoverStepOut,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_res)?;
        let parsed = read_req(req)?;
        let Some(lease) = SHELL_COORDS.acquire(coord) else {
            return Err(VnStatus::InvalidArg);
        };
        let step = lease
            .state
            .lock()
            .hover
            .step(parsed.px, parsed.py, parsed.now_ms);
        write_out(
            out_res,
            VnHoverStepOut {
                next_delay_ms: step.next_delay_ms,
                hovering: u8::from(step.hovering),
                enter_edge: u8::from(step.enter_edge),
                leave_edge: u8::from(step.leave_edge),
                pad0: 0,
            },
        )?;
        Ok(())
    })
}

/// Advances idle auto-hide timer state.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_step_idle_hide(
    coord: i64,
    req: *const VnIdleHideStepRequest,
    out_res: *mut VnIdleHideStepOut,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_res)?;
        let parsed = read_req(req)?;
        let Some(lease) = SHELL_COORDS.acquire(coord) else {
            return Err(VnStatus::InvalidArg);
        };
        let flags = vnotch_core::platform::IdleHideStepFlags {
            enabled: (parsed.flags & VnIdleHideStepRequest::FLAG_ENABLED) != 0,
            frozen: (parsed.flags & VnIdleHideStepRequest::FLAG_FROZEN) != 0,
            empty_and_idle: (parsed.flags & VnIdleHideStepRequest::FLAG_EMPTY_AND_IDLE) != 0,
            caller_hidden_override: ((parsed.flags & VnIdleHideStepRequest::FLAG_SYNC_HIDDEN) != 0)
                .then_some((parsed.flags & VnIdleHideStepRequest::FLAG_CURRENT_HIDDEN) != 0),
        };
        let step = lease
            .state
            .lock()
            .idle_hide
            .step(parsed.delay_ms, parsed.now_ms, flags);
        write_out(
            out_res,
            VnIdleHideStepOut {
                next_poll_ms: step.next_poll_ms,
                hidden: u8::from(step.hidden),
                changed: u8::from(step.changed),
                reserved: [0; 2],
            },
        )?;
        Ok(())
    })
}

fn build_fullscreen_eval_params(
    parsed: VnFullscreenEvalRequest,
    fullscreen_type: vnotch_core::platform::FullscreenType,
) -> FullscreenEvalParams {
    FullscreenEvalParams {
        fullscreen_type,
        policy: FullscreenHidePolicy {
            hide_on_exclusive: (parsed.flags & VnFullscreenEvalRequest::FLAG_HIDE_EXCLUSIVE) != 0,
            hide_on_windowed: (parsed.flags & VnFullscreenEvalRequest::FLAG_HIDE_WINDOWED) != 0,
        },
        suppressed: (parsed.flags & VnFullscreenEvalRequest::FLAG_SUPPRESSED) != 0,
        frozen: (parsed.flags & VnFullscreenEvalRequest::FLAG_FROZEN) != 0,
        force: (parsed.flags & VnFullscreenEvalRequest::FLAG_FORCE) != 0,
        caller_hidden_override: ((parsed.flags & VnFullscreenEvalRequest::FLAG_SYNC_HIDDEN) != 0)
            .then_some((parsed.flags & VnFullscreenEvalRequest::FLAG_CURRENT_HIDDEN) != 0),
        now_ms: parsed.now_ms,
    }
}

/// Evaluates foreground fullscreen auto-hide state with throttle & cooldown.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_shell_eval_fullscreen(
    coord: i64,
    req: *const VnFullscreenEvalRequest,
    out_res: *mut VnFullscreenEvalOut,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_res)?;
        let parsed = read_req(req)?;
        let Some(lease) = SHELL_COORDS.acquire(coord) else {
            return Err(VnStatus::InvalidArg);
        };
        let notch_monitor = fullscreen_get_window_monitor(parsed.notch_hwnd);
        let fullscreen_type =
            fullscreen_classify_for_hwnd(parsed.fg_hwnd, parsed.notch_hwnd, notch_monitor);
        let params = build_fullscreen_eval_params(parsed, fullscreen_type);
        let res = lease.state.lock().fullscreen_hide.evaluate(params);
        write_out(
            out_res,
            VnFullscreenEvalOut {
                hidden: u8::from(res.hidden),
                changed: u8::from(res.changed),
                recheck_needed: u8::from(res.recheck_needed),
                pad0: 0,
            },
        )?;
        Ok(())
    })
}
