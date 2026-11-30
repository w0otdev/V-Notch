//! Naturally aligned C ABI 2.2 POD structs, legacy packed PODs, and pointer validation helpers.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Pointer validation helpers enforce non-null, alignment, and capacity invariants before raw reads/writes"
)]

use std::mem::size_of;
use std::slice;

use vnotch_core::VnCoreError;
use vnotch_core::platform::NavTabTokenSlice;

use crate::abi::{VnOwnedBytes, VnStatus};
pub use crate::sys::m04::process_startup::VnProcessEntry;

/// Converts an owned [`VnCoreError`] into the corresponding [`VnStatus`] FFI error code.
#[must_use]
#[allow(
    clippy::needless_pass_by_value,
    reason = "Adapter for Result::map_err(to_status) since VnStatus implements From<&VnCoreError>"
)]
pub fn to_status(err: VnCoreError) -> VnStatus {
    VnStatus::from(&err)
}

// ===========================================================================
// Pointer validation helpers (null + alignment + bounds checks)
// ===========================================================================

/// Reads an aligned `Copy` struct from `ptr`, rejecting null or misaligned pointers.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null or not aligned for `T`.
pub fn read_req<T: Copy>(ptr: *const T) -> Result<T, VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Checked non-null and aligned for `T`; caller supplies readable POD storage.
    Ok(unsafe { ptr.read() })
}

/// Reads a mutable aligned `Copy` struct from `ptr`, rejecting null or misaligned pointers.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null or not aligned for `T`.
pub fn read_mut<T: Copy>(ptr: *mut T) -> Result<T, VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Checked non-null and aligned for `T`; caller supplies valid mutable POD storage.
    Ok(unsafe { ptr.read() })
}

/// Validates that a caller-supplied aligned `out_*` pointer is non-null and aligned for `T`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null or misaligned.
pub fn ensure_out_ptr<T>(ptr: *mut T) -> Result<(), VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    Ok(())
}

/// Validates that a caller-supplied `u8` output pointer is non-null.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null.
pub fn ensure_out_u8(ptr: *mut u8) -> Result<(), VnStatus> {
    ensure_out_ptr(ptr)
}

/// Writes `value` into an aligned non-null `ptr`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null or misaligned for `T`.
pub fn write_out<T>(ptr: *mut T, value: T) -> Result<(), VnStatus> {
    ensure_out_ptr(ptr)?;
    // SAFETY: Checked non-null and aligned for `T`; caller supplies writable POD storage.
    unsafe {
        ptr.write(value);
    }
    Ok(())
}

/// Writes a byte flag (`0` or `1`) to a non-null `u8` pointer.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null.
pub fn write_out_bool(ptr: *mut u8, value: bool) -> Result<(), VnStatus> {
    write_out(ptr, u8::from(value))
}

/// Reads an unaligned packed `Copy` struct (for frozen ABI 2.1 `Pack = 1` C# layouts).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null.
pub fn read_unaligned_req<T: Copy>(ptr: *const T) -> Result<T, VnStatus> {
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Checked non-null; `read_unaligned` handles `Pack = 1` legacy caller structs safely.
    Ok(unsafe { ptr.read_unaligned() })
}

/// Writes an unaligned packed struct (for frozen ABI 2.1 `Pack = 1` C# layouts).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null.
pub fn write_unaligned_out<T>(ptr: *mut T, value: T) -> Result<(), VnStatus> {
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Checked non-null; `write_unaligned` handles `Pack = 1` legacy caller structs safely.
    unsafe {
        ptr.write_unaligned(value);
    }
    Ok(())
}

/// Validates and borrows a UTF-8 slice from raw FFI parts (`(null, 0)` yields `Ok("")`).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] on null pointer with non-zero length, excessive length, or invalid UTF-8.
pub fn read_utf8<'a>(ptr: *const u8, len: u32) -> Result<&'a str, VnStatus> {
    if len == 0 {
        return Ok("");
    }
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    let byte_len = usize::try_from(len).map_err(|_| VnStatus::InvalidArg)?;
    // SAFETY: Caller promises `[ptr..ptr + byte_len]` is valid for read when `len > 0` and `ptr` is non-null.
    let bytes = unsafe { slice::from_raw_parts(ptr, byte_len) };
    std::str::from_utf8(bytes).map_err(|_| VnStatus::InvalidArg)
}

/// Validates and borrows an aligned UTF-16 slice (always rejects null or unaligned pointers).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] on null, unaligned pointer, or negative length.
pub fn read_u16_strict<'a>(ptr: *const u16, len: i32) -> Result<&'a [u16], VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() || len < 0 {
        return Err(VnStatus::InvalidArg);
    }
    let count = usize::try_from(len).map_err(|_| VnStatus::InvalidArg)?;
    // SAFETY: Checked non-null, 2-byte aligned, and non-negative code unit count.
    Ok(unsafe { slice::from_raw_parts(ptr, count) })
}

/// Writes UTF-16 units into an optional caller buffer (`out_buf` may be null for length queries).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `out_len` is invalid, `out_buf` is misaligned, or `out_cap < 0`.
pub fn write_u16_out(
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
    units: &[u16],
) -> Result<(), VnStatus> {
    if out_len.is_null() || !out_len.is_aligned() || out_cap < 0 {
        return Err(VnStatus::InvalidArg);
    }
    let needed = i32::try_from(units.len()).map_err(|_| VnStatus::InvalidArg)?;
    write_out(out_len, needed)?;
    if out_buf.is_null() {
        return if out_cap == 0 {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        };
    }
    if !out_buf.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    let cap = usize::try_from(out_cap).map_err(|_| VnStatus::InvalidArg)?;
    if cap < units.len() {
        return Err(VnStatus::BufferTooSmall);
    }
    if !units.is_empty() {
        // SAFETY: `out_buf` is aligned, non-null, and has capacity `>= units.len()`.
        unsafe {
            std::ptr::copy_nonoverlapping(units.as_ptr(), out_buf, units.len());
        }
    }
    Ok(())
}

// ===========================================================================
// ABI 2.2 Naturally Aligned POD & Request Structs
// ===========================================================================

/// Transition snapshot POD returned by coordinator commands (`32` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnTransitionSnapshotPod {
    /// Active monotonic transition identifier (`0` if idle).
    pub active_transition_id: i64,
    /// Current `NotchView` discriminant.
    pub current_view: i32,
    /// Target `NotchView` discriminant.
    pub target_view: i32,
    /// Current `NotchShapeState` discriminant.
    pub shape_state: i32,
    /// Current `DisplayOwnership` (`0=Notch`, `1=Spotlight`).
    pub ownership: i32,
    /// Saved view restored upon leaving Spotlight (`-1` if none).
    pub restore_view_on_spotlight: i32,
    /// Non-zero when a view transition is active.
    pub is_transition_active: u8,
    /// Non-zero when a countdown transition is queued.
    pub has_pending_countdown: u8,
    /// Non-zero when notch is effectively visible.
    pub is_effectively_visible: u8,
    /// Non-zero when the coordinator command succeeded / won CAS.
    pub won: u8,
}

/// Transition plan POD emitted by coordinator dispatch (`32` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnTransitionPlanPod {
    /// Transition identifier (`0` if suppressed).
    pub transition_id: i64,
    /// Origin view discriminant.
    pub from_view: i32,
    /// Origin shape discriminant.
    pub from_shape: i32,
    /// Target view discriminant.
    pub target_view: i32,
    /// Target shape discriminant.
    pub target_shape: i32,
    /// Non-zero when caller should execute visual transition.
    pub should_dispatch: u8,
    /// Non-zero when transition was deferred as countdown.
    pub is_deferred_countdown: u8,
    /// Reserved alignment padding.
    pub reserved: [u8; 6],
}

/// Shell icon BGRA8 image header (`16` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnShellIconHeader {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Byte stride per row.
    pub stride: u32,
    /// Pixel format (`0 = BGRA8`).
    pub format: u32,
}

/// Naturally aligned rounded window region output (`20` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnRoundedWindowRegionV2 {
    /// Left bound in device pixels.
    pub left: i32,
    /// Top bound in device pixels.
    pub top: i32,
    /// Right bound in device pixels.
    pub right: i32,
    /// Bottom bound in device pixels.
    pub bottom: i32,
    /// Corner ellipse diameter in device pixels.
    pub corner_diameter: i32,
}

/// Naturally aligned navigation tab token slice (`8` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnNavTabTokenSliceV2 {
    /// Byte/code-unit start offset.
    pub offset: i32,
    /// Token length.
    pub length: i32,
}

impl From<NavTabTokenSlice> for VnNavTabTokenSliceV2 {
    fn from(value: NavTabTokenSlice) -> Self {
        Self {
            offset: i32::try_from(value.offset).unwrap_or(0),
            length: i32::try_from(value.length).unwrap_or(0),
        }
    }
}

/// Naturally aligned notch & safe-content bounds geometry (`64` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnNotchGeometryV2 {
    /// Notch left coordinate in DIPs.
    pub notch_left: f64,
    /// Notch top coordinate in DIPs.
    pub notch_top: f64,
    /// Notch width in DIPs.
    pub notch_width: f64,
    /// Notch height in DIPs.
    pub notch_height: f64,
    /// Safe left coordinate in DIPs.
    pub safe_left: f64,
    /// Safe top coordinate in DIPs.
    pub safe_top: f64,
    /// Safe width in DIPs.
    pub safe_width: f64,
    /// Safe height in DIPs.
    pub safe_height: f64,
}

/// Naturally aligned notification drag state POD (`40` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnAppNotifyDragStateV2 {
    /// Last pointer X coordinate.
    pub last_x: f64,
    /// Last pointer Y coordinate.
    pub last_y: f64,
    /// Timestamp ticks of last step.
    pub last_timestamp: i64,
    /// Current horizontal drag velocity.
    pub velocity: f64,
    /// Non-zero when actively dragging.
    pub is_dragging: u8,
    /// Reserved padding.
    pub reserved: [u8; 7],
}

/// Naturally aligned volume wheel state POD (`32` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnVolumeWheelStateV2 {
    /// Accumulated sub-notch wheel delta.
    pub accumulator: f64,
    /// UTC ticks of last accepted wheel step.
    pub last_wheel_utc_ticks: i64,
    /// UTC ticks until wheel suppression expires.
    pub suppress_until_utc_ticks: i64,
    /// Non-zero when wheel interaction is active.
    pub is_wheel_active: u8,
    /// Reserved padding.
    pub reserved: [u8; 7],
}

/// Naturally aligned file icon extension classification flags (`8` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnFileIconExtensionFlagsV2 {
    /// Non-zero if raster image extension.
    pub is_image: u8,
    /// Non-zero if video extension.
    pub is_video: u8,
    /// Non-zero if `.svg`.
    pub is_svg: u8,
    /// Non-zero if `.exe` or `.lnk`.
    pub is_exe_or_lnk: u8,
    /// Non-zero if `.msc`.
    pub is_msc: u8,
    /// Non-zero if `.lnk`.
    pub is_lnk: u8,
    /// Reserved alignment padding.
    pub reserved: [u8; 2],
}

/// Request struct for `vn_registry_watch_create_utf8` (`32` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnRegistryWatchCreateRequest {
    /// UTF-8 subkey pointer.
    pub subkey_utf8: *const u8,
    /// M04 shell event session handle (`0` = polling only).
    pub session: i64,
    /// Caller correlation tag emitted with `ShellEvent::RegistryChanged`.
    pub watch_tag: u64,
    /// Registry hive (`0=HKCU`, `1=HKLM`, `2=HKCR`, `3=HKU`).
    pub hive_id: u32,
    /// UTF-8 subkey byte length.
    pub subkey_len: u32,
}

/// Request struct for `vn_single_instance_acquire` (`16` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnSingleInstanceAcquireReq {
    /// Optional UTF-8 mutex name pointer (`null` selects current-user default).
    pub mutex_name_utf8: *const u8,
    /// UTF-8 mutex name byte length.
    pub name_len: u32,
    /// Wait timeout on `--restart` (`0` = immediate probe).
    pub wait_for_restart_ms: u32,
}

/// Request struct for `vn_shell_coordinator_dispatch` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnShellDispatchRequest {
    /// Transition ID or generation identifier.
    pub id_arg: i64,
    /// Command opcode (`0..=9`).
    pub op: u32,
    /// Bit flags (`bit0=flag0`, `bit1=flag1`).
    pub flags: u32,
    /// Target/forced `NotchView`.
    pub view: i32,
    /// Forced `NotchShapeState`.
    pub shape: i32,
}

/// Request struct for `vn_shell_compact_pill_command` (`16` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnCompactPillRequest {
    /// Expected revision for restore checks.
    pub expected_rev: i64,
    /// Opcode (`0=TryAcquire, 1=Release, 2=ForceClear, 3=CanRestoreMedia`).
    pub op: u32,
    /// Slot discriminant or ownership token.
    pub slot_or_token: i32,
}

/// Output struct for `vn_shell_compact_pill_command` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnCompactPillOut {
    /// Current revision counter.
    pub rev: i64,
    /// Preempted slot discriminant.
    pub preempted: i32,
    /// Issued or checked token.
    pub token: i32,
    /// Non-zero when operation succeeded.
    pub ok: u8,
    /// Reserved alignment padding.
    pub reserved: [u8; 7],
}

/// Request struct for `vn_shell_step_hover` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnHoverStepRequest {
    /// Cursor X in DIPs.
    pub px: f64,
    /// Cursor Y in DIPs.
    pub py: f64,
    /// Monotonic tick in milliseconds.
    pub now_ms: i64,
}

/// Output struct for `vn_shell_step_hover` (`8` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnHoverStepOut {
    /// Recommended next poll delay in milliseconds.
    pub next_delay_ms: i32,
    /// Non-zero when cursor is hovering inside notch/reveal zone.
    pub hovering: u8,
    /// Non-zero on hover entry edge.
    pub enter_edge: u8,
    /// Non-zero on hover leave edge.
    pub leave_edge: u8,
    /// Alignment padding.
    pub pad0: u8,
}

/// Request struct for `vn_shell_step_idle_hide` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnIdleHideStepRequest {
    /// Configured idle hide delay in milliseconds.
    pub delay_ms: i64,
    /// Monotonic tick in milliseconds.
    pub now_ms: i64,
    /// `bit0=enabled, bit1=frozen, bit2=empty_and_idle, bit3=current_hidden, bit4=sync_hidden`.
    pub flags: u32,
    /// Alignment padding.
    pub pad0: u32,
}

impl VnIdleHideStepRequest {
    /// `flags` bit: idle auto-hide is enabled.
    pub const FLAG_ENABLED: u32 = 1;
    /// `flags` bit: visibility changes are frozen.
    pub const FLAG_FROZEN: u32 = 2;
    /// `flags` bit: notch has no active content and user input is idle.
    pub const FLAG_EMPTY_AND_IDLE: u32 = 4;
    /// `flags` bit: caller's current idle-hidden state.
    pub const FLAG_CURRENT_HIDDEN: u32 = 8;
    /// `flags` bit: synchronize coordinator `hidden` state from [`Self::FLAG_CURRENT_HIDDEN`].
    pub const FLAG_SYNC_HIDDEN: u32 = 16;
}

/// Output struct for `vn_shell_step_idle_hide` (`8` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnIdleHideStepOut {
    /// Recommended next poll delay in milliseconds (`-1` if idle).
    pub next_poll_ms: i32,
    /// Non-zero when hidden by idle timer.
    pub hidden: u8,
    /// Non-zero when visibility changed on this step.
    pub changed: u8,
    /// Reserved alignment padding.
    pub reserved: [u8; 2],
}

/// Request struct for `vn_shell_eval_fullscreen` (`32` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnFullscreenEvalRequest {
    /// Foreground window HWND.
    pub fg_hwnd: isize,
    /// Notch window HWND.
    pub notch_hwnd: isize,
    /// Monotonic tick in milliseconds.
    pub now_ms: i64,
    /// `bit0=hide_exclusive, bit1=hide_windowed, bit2=suppressed, bit3=force, bit4=frozen, bit5=current_hidden, bit6=sync_hidden`.
    pub flags: u32,
    /// Alignment padding.
    pub pad0: u32,
}

impl VnFullscreenEvalRequest {
    /// `flags` bit: hide on exclusive fullscreen.
    pub const FLAG_HIDE_EXCLUSIVE: u32 = 1;
    /// `flags` bit: hide on windowed/borderless fullscreen.
    pub const FLAG_HIDE_WINDOWED: u32 = 2;
    /// `flags` bit: fullscreen auto-hide is temporarily suppressed.
    pub const FLAG_SUPPRESSED: u32 = 4;
    /// `flags` bit: bypass throttle and cooldown checks.
    pub const FLAG_FORCE: u32 = 8;
    /// `flags` bit: visibility changes are frozen.
    pub const FLAG_FROZEN: u32 = 16;
    /// `flags` bit: caller's current fullscreen-hidden state.
    pub const FLAG_CURRENT_HIDDEN: u32 = 32;
    /// `flags` bit: synchronize coordinator `hidden` state from [`Self::FLAG_CURRENT_HIDDEN`].
    pub const FLAG_SYNC_HIDDEN: u32 = 64;
}

/// Output struct for `vn_shell_eval_fullscreen` (`4` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnFullscreenEvalOut {
    /// Non-zero when notch should hide for fullscreen app.
    pub hidden: u8,
    /// Non-zero when state transitioned on this call.
    pub changed: u8,
    /// Non-zero when delayed recheck is recommended.
    pub recheck_needed: u8,
    /// Alignment padding.
    pub pad0: u8,
}

/// Request struct for `vn_shell_calc_screen_geometry_v2` (`48` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnScreenPosRequest {
    /// Window origin X in DIPs.
    pub origin_x: f64,
    /// Window origin Y in DIPs.
    pub origin_y: f64,
    /// Local X in DIPs.
    pub local_x: f64,
    /// Local Y in DIPs.
    pub local_y: f64,
    /// Monitor X DPI scale.
    pub dpi_scale_x: f64,
    /// Monitor Y DPI scale.
    pub dpi_scale_y: f64,
}

/// Output struct for `vn_shell_calc_screen_geometry_v2` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnScreenPosOut {
    /// Screen X coordinate.
    pub x: f64,
    /// Screen Y coordinate.
    pub y: f64,
    /// Non-zero if coordinates are finite.
    pub finite: u8,
    /// Reserved padding.
    pub reserved: [u8; 7],
}

/// Request struct for `vn_shell_notch_compute_geometry_v2` (`48` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnNotchGeometryRequest {
    /// Settings notch width.
    pub settings_width: f64,
    /// Settings notch height.
    pub settings_height: f64,
    /// DPI scale factor.
    pub scale: f64,
    /// Content margin.
    pub margin: f64,
    /// Screen left in pixels.
    pub screen_left: i32,
    /// Screen top in pixels.
    pub screen_top: i32,
    /// Screen width in pixels.
    pub screen_width: i32,
    /// Alignment padding.
    pub pad0: i32,
}

/// Request struct for `vn_notch_position_resolve` (`40` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnNotchPositionRequest {
    /// Horizontal fraction (`0.0..=1.0`).
    pub x_frac: f64,
    /// Vertical fraction (`0.0..=1.0`).
    pub y_frac: f64,
    /// Monitor X.
    pub scr_x: i32,
    /// Monitor Y.
    pub scr_y: i32,
    /// Monitor width.
    pub scr_w: i32,
    /// Monitor height.
    pub scr_h: i32,
    /// Notch pixel width.
    pub notch_w: i32,
    /// Notch pixel height.
    pub notch_h: i32,
}

/// Request struct for `vn_shell_calc_rounded_region_v2` (`40` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnRoundedRegionRequest {
    /// Window width in DIPs.
    pub width_dip: f64,
    /// Window height in DIPs.
    pub height_dip: f64,
    /// Inset margin in DIPs.
    pub margin_dip: f64,
    /// Corner radius in DIPs.
    pub corner_radius_dip: f64,
    /// DPI scale factor.
    pub dpi_scale: f64,
}

/// Request struct for `vn_shell_translation_clamp_placement_v2` (`72` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnTranslationClampRequest {
    /// Selection anchor left.
    pub sel_left: f64,
    /// Selection anchor top.
    pub sel_top: f64,
    /// Selection anchor bottom.
    pub sel_bottom: f64,
    /// Monitor work area left.
    pub work_left: f64,
    /// Monitor work area top.
    pub work_top: f64,
    /// Monitor work area right.
    pub work_right: f64,
    /// Monitor work area bottom.
    pub work_bottom: f64,
    /// Popup width.
    pub width: f64,
    /// Popup height.
    pub height: f64,
}

/// Request struct for `vn_shell_translation_compute_viewport_height_v2` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnViewportHeightRequest {
    /// Maximum panel height.
    pub panel_max_height: f64,
    /// Chrome overhead height.
    pub chrome_height: f64,
    /// Current viewport max height.
    pub current_max_height: f64,
}

/// Request struct for `vn_shell_translation_compute_drag_position_v2` (`48` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnDragPositionRequest {
    /// Window origin X.
    pub origin_x: f64,
    /// Window origin Y.
    pub origin_y: f64,
    /// Pointer drag start X.
    pub start_x: f64,
    /// Pointer drag start Y.
    pub start_y: f64,
    /// Current screen X.
    pub screen_x: f64,
    /// Current screen Y.
    pub screen_y: f64,
}

/// Request struct for `vn_shell_nav_tabs_target_slot_hysteresis_v2` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnNavSlotHysteresisRequest {
    /// Continuous visual position.
    pub visual_pos: f64,
    /// Slot pitch width.
    pub pitch: f64,
    /// Currently targeted slot.
    pub current_target: i32,
    /// Total number of slots.
    pub total_slots: i32,
}

/// Request struct for `vn_shell_nav_tabs_neighbor_offset_v2` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnNavNeighborOffsetRequest {
    /// Slot pitch width.
    pub pitch: f64,
    /// Tab index.
    pub index: i32,
    /// Initial slot.
    pub initial_slot: i32,
    /// Target slot.
    pub target_slot: i32,
    /// Alignment padding.
    pub pad0: i32,
}

/// Caller-owned buffer descriptor for `vn_shell_nav_tabs_parse_unique_tokens_v2` (`16` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnNavTokenSliceBuffer {
    /// Pointer to caller-allocated slice array.
    pub slices: *mut VnNavTabTokenSliceV2,
    /// Slice array capacity.
    pub cap: u32,
    /// Number of unique slices written (or total count if truncated).
    pub written: u32,
}

/// Request struct for `vn_shell_gesture_evaluate_move_v2` (`40` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnGestureMoveRequest {
    /// Touch/pointer start X.
    pub start_x: f64,
    /// Touch/pointer start Y.
    pub start_y: f64,
    /// Current X.
    pub current_x: f64,
    /// Current Y.
    pub current_y: f64,
    /// Elapsed gesture milliseconds.
    pub elapsed_ms: f64,
}

/// Output struct for `vn_shell_gesture_evaluate_move_v2` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnGestureMoveOut {
    /// Delta X.
    pub dx: f64,
    /// Delta Y.
    pub dy: f64,
    /// Classified `GestureKind` discriminant.
    pub gesture_kind: i32,
    /// Alignment padding.
    pub pad0: i32,
}

/// Request struct for `vn_shell_gesture_evaluate_end_v2` (`40` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnGestureEndRequest {
    /// Touch/pointer start X.
    pub start_x: f64,
    /// Touch/pointer start Y.
    pub start_y: f64,
    /// End X.
    pub end_x: f64,
    /// End Y.
    pub end_y: f64,
    /// Elapsed milliseconds since previous tap.
    pub elapsed_tap_ms: f64,
}

/// Request struct for `vn_shell_appnotify_step_drag_v2` (`40` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnDragStepRequest {
    /// Current pointer X.
    pub point_x: f64,
    /// Current pointer Y.
    pub point_y: f64,
    /// Drag origin X.
    pub origin_x: f64,
    /// Drag origin Y.
    pub origin_y: f64,
    /// Timestamp ticks.
    pub timestamp: i64,
}

/// Output struct for `vn_shell_appnotify_step_drag_v2` (`32` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnDragStepOut {
    /// Horizontal translation.
    pub tx: f64,
    /// Vertical translation.
    pub ty: f64,
    /// Computed card opacity.
    pub opacity: f64,
    /// Non-zero when card moved past threshold.
    pub moved: u8,
    /// Non-zero when dragging initiated on this step.
    pub started: u8,
    /// Reserved padding.
    pub reserved: [u8; 6],
}

/// Request struct for `vn_shell_appnotify_eval_release_v2` (`48` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnDragReleaseRequest {
    /// Release X coordinate.
    pub point_x: f64,
    /// Drag origin X coordinate.
    pub origin_x: f64,
    /// Current drag velocity.
    pub velocity: f64,
    /// Timestamp of previous drag step.
    pub last_ts: i64,
    /// Timestamp of release.
    pub ts: i64,
    /// Non-zero if card was dragging.
    pub is_dragging: u8,
    /// Reserved padding.
    pub reserved: [u8; 7],
}

/// Output struct for `vn_shell_appnotify_eval_release_v2` (`8` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnDragReleaseOut {
    /// Dismiss direction (`-1`, `0`, `1`).
    pub dir: i32,
    /// Non-zero if notification should dismiss.
    pub dismiss: u8,
    /// Non-zero if release counts as click.
    pub is_click: u8,
    /// Reserved padding.
    pub reserved: [u8; 2],
}

/// Request struct for `vn_shell_step_volume_wheel_v2` (`16` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnVolumeWheelStepRequest {
    /// Current UTC ticks.
    pub now_utc_ticks: i64,
    /// Raw Windows wheel delta (`WHEEL_DELTA = 120`).
    pub raw_delta: i32,
    /// Non-zero if volume pill indicator is currently visible.
    pub indicator_active: u8,
    /// Reserved padding.
    pub reserved: [u8; 3],
}

/// Output struct for `vn_shell_step_volume_wheel_v2` (`8` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnVolumeWheelStepOut {
    /// Applied integer volume step delta.
    pub volume_delta: i32,
    /// Non-zero when wheel delta produced an accepted step.
    pub accepted: u8,
    /// Non-zero when wheel input was suppressed.
    pub suppressed: u8,
    /// Reserved padding.
    pub reserved: [u8; 2],
}

/// Request struct for `vn_shell_is_top_edge_reveal_v2` (`56` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnTopEdgeZoneRequest {
    /// Notch left coordinate.
    pub notch_left: f64,
    /// Notch top coordinate.
    pub notch_top: f64,
    /// Notch width.
    pub notch_width: f64,
    /// Notch height.
    pub notch_height: f64,
    /// Cursor X.
    pub px: f64,
    /// Cursor Y.
    pub py: f64,
    /// Horizontal expansion margin.
    pub hover_zone_margin: i32,
    /// Alignment padding.
    pub pad0: i32,
}

/// Output struct for `vn_hotkey_parse_modifiers_utf8` (`16` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnHotkeyParseOut {
    /// Modifier bitmask (`1=Alt, 2=Ctrl, 4=Shift, 8=Win`).
    pub mods: u32,
    /// Byte offset of parsed key token.
    pub key_start: u32,
    /// Length of parsed key token.
    pub key_len: u32,
    /// Non-zero if expression parsed cleanly.
    pub valid: u8,
    /// Reserved alignment padding.
    pub reserved: [u8; 3],
}

/// Output struct for `vn_process_resolver_get_name_and_exec_utf8` (`32` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnProcessInfoOut {
    /// Process friendly or stem name UTF-8 buffer.
    pub name_utf8: VnOwnedBytes,
    /// Executable full path UTF-8 buffer.
    pub exec_utf8: VnOwnedBytes,
}

impl Default for VnProcessInfoOut {
    fn default() -> Self {
        Self {
            name_utf8: VnOwnedBytes::empty(),
            exec_utf8: VnOwnedBytes::empty(),
        }
    }
}

/// Output struct for `vn_file_icon_parse_msc_icon_xml_utf8` (`16` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnMscIconParseOut {
    /// Parsed icon index.
    pub index: i32,
    /// Byte start offset of `File` attribute inside input XML.
    pub file_start: u32,
    /// Byte length of `File` attribute.
    pub file_len: u32,
    /// Non-zero if `<Icon Index="..." File="...">` matched.
    pub matched: u8,
    /// Reserved alignment padding.
    pub reserved: [u8; 3],
}

/// Request struct for `vn_shell_get_icon_or_thumbnail_utf8` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnShellIconRequest {
    /// UTF-8 filesystem path or extension string.
    pub path_utf8: *const u8,
    /// Byte length of `path_utf8`.
    pub path_len: u32,
    /// `0=FileInfo, 1=BaseIcon, 2=ExtractIcon, 3=Thumbnail`.
    pub kind: u32,
    /// Pixel size (`Thumbnail`), icon index (`ExtractIcon`), or `0/1` (`BaseIcon`).
    pub size_or_index: i32,
    /// Shell flags (`SHGFI_*`, `SIIGBF_*`, or `small_icon` flag).
    pub flags: u32,
}

/// Request struct for `vn_shell_calc_centered_bounds_v2` (`32` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnCenteredBoundsRequest {
    /// Target width in DIPs.
    pub width_dip: f64,
    /// Target height in DIPs.
    pub height_dip: f64,
    /// Monitor DPI scale factor.
    pub dpi_scale: f64,
    /// Screen left pixel.
    pub screen_left: i32,
    /// Screen width in pixels.
    pub screen_width: i32,
}

/// Output struct for `vn_shell_calc_centered_bounds_v2` (`12` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnCenteredBoundsOut {
    /// Horizontally centered pixel X coordinate.
    pub x: i32,
    /// Scaled pixel width.
    pub width: i32,
    /// Scaled pixel height.
    pub height: i32,
}

/// Request struct for `vn_shell_zorder_should_throttle_topmost_v2` (`32` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnZOrderThrottleRequest {
    /// Current tick count in milliseconds.
    pub now_tick: i64,
    /// Last topmost assertion tick count in milliseconds.
    pub last_tick: i64,
    /// Throttle window in milliseconds.
    pub throttle_ms: i64,
    /// Non-zero when topmost assertion is forced.
    pub force: u8,
    /// Explicit alignment padding.
    pub reserved: [u8; 7],
}

/// Request struct for `vn_shell_hover_configure` (`40` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnHoverConfigureRequest {
    /// Notch left coordinate.
    pub notch_left: f64,
    /// Notch top coordinate.
    pub notch_top: f64,
    /// Notch width.
    pub notch_width: f64,
    /// Notch height.
    pub notch_height: f64,
    /// Horizontal/bottom hover expansion margin (`< 0` preserves current margin).
    pub hover_zone_margin: i32,
    /// Flags: `bit0=responsive`, `bit1=reset_state`, `bit2=update_bounds`.
    pub flags: u32,
}

/// Request struct for two UTF-8 slices (`sizeof == 24`, `align == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnTwoUtf8SlicesRequest {
    /// First UTF-8 byte slice pointer.
    pub first_utf8: *const u8,
    /// Second UTF-8 byte slice pointer.
    pub second_utf8: *const u8,
    /// Byte length of `first_utf8`.
    pub first_len: u32,
    /// Byte length of `second_utf8`.
    pub second_len: u32,
}

/// Request struct for `vn_app_file_cleanup_should_delete_candidate_v2` (`sizeof == 40`, `align == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnCleanupCandidateRequest {
    /// File age in 100ns ticks.
    pub age_ticks: i64,
    /// Minimum protected age in 100ns ticks.
    pub min_age_ticks: i64,
    /// Retention horizon in 100ns ticks.
    pub retention_ticks: i64,
    /// Total directory size in bytes.
    pub total_bytes: i64,
    /// Maximum directory size budget in bytes.
    pub max_bytes: i64,
}

/// Output struct for `vn_text_resolve_rendering_policy_v2` (`sizeof == 16`, `align == 4`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VnTextRenderingPolicyV2 {
    /// `TextFormattingMode` (`0 = Ideal`).
    pub formatting_mode: i32,
    /// `TextRenderingMode` (`2 = Grayscale` when unspecified).
    pub rendering_mode: i32,
    /// `TextHintingMode` (`2 = Animated`).
    pub hinting_mode: i32,
    /// `UseLayoutRounding` (`0`/`1`).
    pub use_layout_rounding: u8,
    /// `SnapsToDevicePixels` (`0`/`1`).
    pub snaps_to_device_pixels: u8,
    /// Explicit tail alignment padding (`0`).
    pub reserved: [u8; 2],
}

/// Request struct for `vn_win32_set_window_pos_v2` (`sizeof == 40`, `align == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnSetWindowPosRequest {
    /// Window handle.
    pub hwnd: i64,
    /// Z-order insert-after window handle.
    pub insert_after: i64,
    /// Left X coordinate.
    pub x: i32,
    /// Top Y coordinate.
    pub y: i32,
    /// Width in pixels.
    pub cx: i32,
    /// Height in pixels.
    pub cy: i32,
    /// Win32 `SWP_*` flags.
    pub flags: u32,
    /// Explicit tail alignment padding (`0`).
    pub pad0: u32,
}

/// Request struct for `vn_win32_send_message_timeout_v2` (`sizeof == 40`, `align == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnSendMessageTimeoutRequest {
    /// Target window handle.
    pub hwnd: i64,
    /// `WPARAM` message parameter.
    pub wparam: i64,
    /// `LPARAM` message parameter.
    pub lparam: i64,
    /// Win32 window message ID.
    pub message: u32,
    /// `SMTO_*` flags.
    pub flags: u32,
    /// Timeout in milliseconds.
    pub timeout_ms: u32,
    /// Explicit tail alignment padding (`0`).
    pub pad0: u32,
}

/// Request struct for `vn_win32_win_event_hook_install_v2` (`sizeof == 24`, `align == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnWinEventHookInstallRequest {
    /// Unmanaged stdcall callback pointer.
    pub callback: usize,
    /// Caller context cookie.
    pub context: i64,
    /// Minimum `WinEvent` ID.
    pub event_min: u32,
    /// Maximum `WinEvent` ID.
    pub event_max: u32,
}

/// Request struct for `vn_win32_register_hotkey_v2` (`sizeof == 24`, `align == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnRegisterHotKeyRequest {
    /// Target window handle.
    pub hwnd: i64,
    /// Hotkey ID.
    pub id: i32,
    /// Modifier bitmask (`MOD_*`).
    pub modifiers: u32,
    /// Virtual-key code.
    pub vk: u32,
    /// Explicit tail alignment padding (`0`).
    pub pad0: u32,
}

/// Request struct for `vn_win32_capture_screen_rect_v2` (`sizeof == 32`, `align == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnCaptureScreenRectRequest {
    /// Destination memory HDC.
    pub dest_dc: i64,
    /// Source screen HDC.
    pub source_dc: i64,
    /// Rectangle width in pixels.
    pub width: i32,
    /// Rectangle height in pixels.
    pub height: i32,
    /// Source left X coordinate.
    pub src_x: i32,
    /// Source top Y coordinate.
    pub src_y: i32,
}

/// Request struct for `vn_win32_set_rounded_window_region_v2` (`sizeof == 32`, `align == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnRoundedWindowRegionRequest {
    /// Target window handle.
    pub hwnd: i64,
    /// Left bound.
    pub left: i32,
    /// Top bound.
    pub top: i32,
    /// Right bound.
    pub right: i32,
    /// Bottom bound.
    pub bottom: i32,
    /// Corner ellipse width.
    pub ellipse_width: i32,
    /// Corner ellipse height.
    pub ellipse_height: i32,
}

// Compile-time layout assertions (must match `docs/migration/adr/m04-platform-shell.md:486-532`)
const _: () = assert!(size_of::<VnProcessEntry>() == 528);
const _: () = assert!(size_of::<VnTransitionSnapshotPod>() == 32);
const _: () = assert!(size_of::<VnTransitionPlanPod>() == 32);
const _: () = assert!(size_of::<VnShellIconHeader>() == 16);
const _: () = assert!(size_of::<VnRoundedWindowRegionV2>() == 20);
const _: () = assert!(size_of::<VnNavTabTokenSliceV2>() == 8);
const _: () = assert!(size_of::<VnNotchGeometryV2>() == 64);
const _: () = assert!(size_of::<VnAppNotifyDragStateV2>() == 40);
const _: () = assert!(size_of::<VnVolumeWheelStateV2>() == 32);
const _: () = assert!(size_of::<VnFileIconExtensionFlagsV2>() == 8);
const _: () = assert!(size_of::<VnRegistryWatchCreateRequest>() == 32);
const _: () = assert!(size_of::<VnSingleInstanceAcquireReq>() == 16);
const _: () = assert!(size_of::<VnShellDispatchRequest>() == 24);
const _: () = assert!(size_of::<VnCompactPillRequest>() == 16);
const _: () = assert!(size_of::<VnCompactPillOut>() == 24);
const _: () = assert!(size_of::<VnHoverStepRequest>() == 24);
const _: () = assert!(size_of::<VnHoverStepOut>() == 8);
const _: () = assert!(size_of::<VnIdleHideStepRequest>() == 24);
const _: () = assert!(size_of::<VnIdleHideStepOut>() == 8);
const _: () = assert!(size_of::<VnFullscreenEvalRequest>() == 32);
const _: () = assert!(size_of::<VnFullscreenEvalOut>() == 4);
const _: () = assert!(size_of::<VnScreenPosRequest>() == 48);
const _: () = assert!(size_of::<VnScreenPosOut>() == 24);
const _: () = assert!(size_of::<VnNotchGeometryRequest>() == 48);
const _: () = assert!(size_of::<VnNotchPositionRequest>() == 40);
const _: () = assert!(size_of::<VnRoundedRegionRequest>() == 40);
const _: () = assert!(size_of::<VnTranslationClampRequest>() == 72);
const _: () = assert!(size_of::<VnViewportHeightRequest>() == 24);
const _: () = assert!(size_of::<VnDragPositionRequest>() == 48);
const _: () = assert!(size_of::<VnNavSlotHysteresisRequest>() == 24);
const _: () = assert!(size_of::<VnNavNeighborOffsetRequest>() == 24);
const _: () = assert!(size_of::<VnNavTokenSliceBuffer>() == 16);
const _: () = assert!(size_of::<VnGestureMoveRequest>() == 40);
const _: () = assert!(size_of::<VnGestureMoveOut>() == 24);
const _: () = assert!(size_of::<VnGestureEndRequest>() == 40);
const _: () = assert!(size_of::<VnDragStepRequest>() == 40);
const _: () = assert!(size_of::<VnDragStepOut>() == 32);
const _: () = assert!(size_of::<VnDragReleaseRequest>() == 48);
const _: () = assert!(size_of::<VnDragReleaseOut>() == 8);
const _: () = assert!(size_of::<VnVolumeWheelStepRequest>() == 16);
const _: () = assert!(size_of::<VnVolumeWheelStepOut>() == 8);
const _: () = assert!(size_of::<VnTopEdgeZoneRequest>() == 56);
const _: () = assert!(size_of::<VnHotkeyParseOut>() == 16);
const _: () = assert!(size_of::<VnProcessInfoOut>() == 32);
const _: () = assert!(size_of::<VnMscIconParseOut>() == 16);
const _: () = assert!(size_of::<VnShellIconRequest>() == 24);
const _: () = assert!(size_of::<VnCenteredBoundsRequest>() == 32);
const _: () = assert!(size_of::<VnCenteredBoundsOut>() == 12);
const _: () = assert!(size_of::<VnZOrderThrottleRequest>() == 32);
const _: () = assert!(size_of::<VnHoverConfigureRequest>() == 40);
const _: () =
    assert!(size_of::<VnTwoUtf8SlicesRequest>() == 24 && align_of::<VnTwoUtf8SlicesRequest>() == 8);
const _: () = assert!(
    size_of::<VnCleanupCandidateRequest>() == 40 && align_of::<VnCleanupCandidateRequest>() == 8
);
const _: () = assert!(
    size_of::<VnTextRenderingPolicyV2>() == 16 && align_of::<VnTextRenderingPolicyV2>() == 4
);
const _: () =
    assert!(size_of::<VnSetWindowPosRequest>() == 40 && align_of::<VnSetWindowPosRequest>() == 8);
const _: () = assert!(
    size_of::<VnSendMessageTimeoutRequest>() == 40
        && align_of::<VnSendMessageTimeoutRequest>() == 8
);
const _: () = assert!(
    size_of::<VnWinEventHookInstallRequest>() == 24
        && align_of::<VnWinEventHookInstallRequest>() == 8
);
const _: () = assert!(
    size_of::<VnRegisterHotKeyRequest>() == 24 && align_of::<VnRegisterHotKeyRequest>() == 8
);
const _: () = assert!(
    size_of::<VnCaptureScreenRectRequest>() == 32 && align_of::<VnCaptureScreenRectRequest>() == 8
);
const _: () = assert!(
    size_of::<VnRoundedWindowRegionRequest>() == 32
        && align_of::<VnRoundedWindowRegionRequest>() == 8
);
const _: () = assert!(size_of::<VnWin32Rect>() == 16 && align_of::<VnWin32Rect>() == 4);
const _: () = assert!(size_of::<VnWin32Point>() == 8 && align_of::<VnWin32Point>() == 4);
const _: () = assert!(size_of::<VnWin32FileTime>() == 8 && align_of::<VnWin32FileTime>() == 4);
const _: () = assert!(
    size_of::<VnProcessMemoryCountersEx>() == 80 && align_of::<VnProcessMemoryCountersEx>() == 8
);
const _: () = assert!(size_of::<VnDibSurface>() == 40 && align_of::<VnDibSurface>() == 8);
const _: () =
    assert!(size_of::<VnWin32MonitorInfo>() == 40 && align_of::<VnWin32MonitorInfo>() == 4);

// ===========================================================================
// Frozen ABI 2.1 Legacy Packed PODs (`Pack = 1`, read/write via unaligned)
// ===========================================================================

/// Legacy packed `VnRoundedWindowRegion` (`20` bytes, `Pack = 1`).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnRoundedWindowRegionLegacy {
    /// Left pixel coordinate.
    pub left: i32,
    /// Top pixel coordinate.
    pub top: i32,
    /// Right pixel coordinate.
    pub right: i32,
    /// Bottom pixel coordinate.
    pub bottom: i32,
    /// Corner ellipse diameter.
    pub corner_diameter: i32,
}

/// Legacy packed `VnNavTabTokenSlice` (`8` bytes, `Pack = 1`).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnNavTabTokenSliceLegacy {
    /// Offset in UTF-16 code units.
    pub offset: i32,
    /// Length in UTF-16 code units.
    pub length: i32,
}

/// Legacy packed `VnNotchGeometryOut` (`64` bytes, `Pack = 1`).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnNotchGeometryLegacy {
    /// Notch left coordinate.
    pub notch_left: f64,
    /// Notch top coordinate.
    pub notch_top: f64,
    /// Notch width.
    pub notch_width: f64,
    /// Notch height.
    pub notch_height: f64,
    /// Safe left coordinate.
    pub safe_left: f64,
    /// Safe top coordinate.
    pub safe_top: f64,
    /// Safe width.
    pub safe_width: f64,
    /// Safe height.
    pub safe_height: f64,
}

/// Legacy packed `VnAppNotifyDragState` (`36` bytes, `Pack = 1`).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnAppNotifyDragStateLegacy {
    /// Last pointer X coordinate.
    pub last_x: f64,
    /// Last pointer Y coordinate.
    pub last_y: f64,
    /// Last step timestamp ticks.
    pub last_timestamp: i64,
    /// Current horizontal velocity.
    pub velocity: f64,
    /// Dragging flag byte.
    pub is_dragging: u8,
    /// Reserved padding.
    pub reserved: [u8; 3],
}
const _: () = assert!(size_of::<VnAppNotifyDragStateLegacy>() == 36);

/// Legacy packed `VnVolumeWheelState` (`28` bytes, `Pack = 1`).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnVolumeWheelStateLegacy {
    /// Sub-notch accumulator.
    pub accumulator: f64,
    /// Last accepted UTC ticks.
    pub last_wheel_utc_ticks: i64,
    /// Suppression deadline UTC ticks.
    pub suppress_until_utc_ticks: i64,
    /// Wheel active flag byte.
    pub is_wheel_active: u8,
    /// Reserved padding.
    pub reserved: [u8; 3],
}
const _: () = assert!(size_of::<VnVolumeWheelStateLegacy>() == 28);

/// Legacy packed `VnFileIconExtensionFlags` (`6` bytes, `Pack = 1`).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnFileIconExtensionFlagsLegacy {
    /// Raster image flag.
    pub is_image: u8,
    /// Video flag.
    pub is_video: u8,
    /// SVG flag.
    pub is_svg: u8,
    /// EXE/LNK flag.
    pub is_exe_or_lnk: u8,
    /// MSC flag.
    pub is_msc: u8,
    /// LNK flag.
    pub is_lnk: u8,
}
const _: () = assert!(size_of::<VnFileIconExtensionFlagsLegacy>() == 6);

/// Legacy Win32 `RECT` (`16` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnWin32Rect {
    /// Left bound.
    pub left: i32,
    /// Top bound.
    pub top: i32,
    /// Right bound.
    pub right: i32,
    /// Bottom bound.
    pub bottom: i32,
}

/// Legacy Win32 `POINT` (`8` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnWin32Point {
    /// X coordinate.
    pub x: i32,
    /// Y coordinate.
    pub y: i32,
}

/// Legacy Win32 `FILETIME_METRICS` (`8` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnWin32FileTime {
    /// Low 32 bits.
    pub low_date_time: u32,
    /// High 32 bits.
    pub high_date_time: u32,
}

/// Legacy `PROCESS_MEMORY_COUNTERS_EX` (`80` bytes on 64-bit).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnProcessMemoryCountersEx {
    /// Struct size in bytes.
    pub cb: u32,
    /// Page fault count.
    pub page_fault_count: u32,
    /// Peak working set size.
    pub peak_working_set_size: usize,
    /// Current working set size.
    pub working_set_size: usize,
    /// Quota peak paged pool usage.
    pub quota_peak_paged_pool_usage: usize,
    /// Quota paged pool usage.
    pub quota_paged_pool_usage: usize,
    /// Quota peak non-paged pool usage.
    pub quota_peak_non_paged_pool_usage: usize,
    /// Quota non-paged pool usage.
    pub quota_non_paged_pool_usage: usize,
    /// Pagefile usage.
    pub pagefile_usage: usize,
    /// Peak pagefile usage.
    pub peak_pagefile_usage: usize,
    /// Private usage.
    pub private_usage: usize,
}
const _: () = assert!(
    size_of::<VnProcessMemoryCountersEx>()
        == size_of::<windows_sys::Win32::System::ProcessStatus::PROCESS_MEMORY_COUNTERS_EX>()
);

/// Legacy `VnDibSurface` (`40` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnDibSurface {
    /// Memory DC handle.
    pub memory_dc: i64,
    /// DIB section bitmap handle.
    pub bitmap: i64,
    /// Previously selected GDI object handle.
    pub previous_object: i64,
    /// DIB pixel buffer pointer.
    pub bits: i64,
    /// Surface width in pixels.
    pub width: i32,
    /// Surface height in pixels.
    pub height: i32,
}
const _: () = assert!(size_of::<VnDibSurface>() == 40);

/// Legacy `MONITORINFO` (`40` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnWin32MonitorInfo {
    /// Struct size (`40`).
    pub cb_size: u32,
    /// Full monitor bounds.
    pub monitor: VnWin32Rect,
    /// Monitor work area bounds.
    pub work: VnWin32Rect,
    /// Monitor flags (`MONITORINFOF_PRIMARY`).
    pub flags: u32,
}
const _: () = assert!(size_of::<VnWin32MonitorInfo>() == 40);

/// ABI 2.2 low-level keyboard hook event payload (`32` bytes, natural 8-byte alignment).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnKeyboardHookEventV2 {
    /// Virtual-key code.
    pub vk_code: u32,
    /// Hardware scan code.
    pub scan_code: u32,
    /// Hook flags (`LLKHF_*`).
    pub flags: u32,
    /// Event timestamp in milliseconds.
    pub time: u32,
    /// Extra message info (`KBDLLHOOKSTRUCT.dwExtraInfo`).
    pub extra_info: i64,
    /// Window message (`WM_KEYDOWN`, `WM_KEYUP`, `WM_SYSKEYDOWN`, `WM_SYSKEYUP`).
    pub message: i32,
    /// Natural trailing alignment padding.
    pub reserved: i32,
}
const _: () =
    assert!(size_of::<VnKeyboardHookEventV2>() == 32 && align_of::<VnKeyboardHookEventV2>() == 8);
