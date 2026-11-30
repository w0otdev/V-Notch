//! Naturally aligned C ABI 2.2 POD structs, legacy packed PODs, and pointer/overlap guards for M07.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Pointer validation helpers enforce non-null, alignment, capacity, and disjointness before raw reads/writes"
)]

use std::mem::{align_of, size_of};
use std::slice;

use crate::abi::VnStatus;
pub use crate::exports::m04::{
    ensure_out_ptr, ensure_out_u8, read_mut, read_req, read_u16_strict, read_unaligned_req,
    read_utf8, to_status, write_out, write_out_bool, write_u16_out, write_unaligned_out,
};

// ---------------------------------------------------------------------------
// Slice, string & disjointness validation helpers
// ---------------------------------------------------------------------------

/// Checks overflow-safe byte disjointness between two caller regions.
///
/// Zero-byte regions never alias. Overflowing `addr + bytes` returns [`VnStatus::InvalidArg`].
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] on address overflow or overlapping non-empty byte ranges.
pub fn ensure_disjoint_slices(
    a_addr: usize,
    a_bytes: usize,
    b_addr: usize,
    b_bytes: usize,
) -> Result<(), VnStatus> {
    if a_bytes == 0 || b_bytes == 0 {
        return Ok(());
    }
    let a_end = a_addr.checked_add(a_bytes).ok_or(VnStatus::InvalidArg)?;
    let b_end = b_addr.checked_add(b_bytes).ok_or(VnStatus::InvalidArg)?;
    if a_end <= b_addr || b_end <= a_addr {
        Ok(())
    } else {
        Err(VnStatus::InvalidArg)
    }
}

/// Verifies all `(addr, byte_len)` pairs in `regions` are pairwise disjoint and overflow-free.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if any two non-empty regions overlap or overflow `usize`.
pub fn ensure_all_disjoint(regions: &[(usize, usize)]) -> Result<(), VnStatus> {
    for (i, &(a_addr, a_bytes)) in regions.iter().enumerate() {
        for &(b_addr, b_bytes) in &regions[i + 1..] {
            ensure_disjoint_slices(a_addr, a_bytes, b_addr, b_bytes)?;
        }
    }
    Ok(())
}

/// Validates null, alignment, count, and byte overflow for an immutable slice WITHOUT constructing a Rust reference.
///
/// Call [`ensure_all_disjoint`] on all returned `(addr, bytes)` pairs before invoking [`read_slice_strict`].
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] on null, unaligned pointer, negative count, or byte-size overflow.
pub fn check_slice_ro<T>(ptr: *const T, count: i32) -> Result<usize, VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() || count < 0 {
        return Err(VnStatus::InvalidArg);
    }
    let len = usize::try_from(count).map_err(|_| VnStatus::InvalidArg)?;
    let bytes = len
        .checked_mul(size_of::<T>())
        .ok_or(VnStatus::InvalidArg)?;
    if bytes > isize::MAX as usize {
        return Err(VnStatus::InvalidArg);
    }
    Ok(bytes)
}

/// Validates null, alignment, count, and byte overflow for a mutable slice WITHOUT constructing a Rust reference.
///
/// Call [`ensure_all_disjoint`] on all returned `(addr, bytes)` pairs before invoking [`write_slice_mut_strict`].
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] on null, unaligned pointer, negative count, or byte-size overflow.
pub fn check_slice_rw<T>(ptr: *mut T, count: i32) -> Result<usize, VnStatus> {
    check_slice_ro(ptr.cast_const(), count)
}

/// Validates and borrows an immutable aligned slice of `count` elements (always rejects null/misaligned/negative).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] on null, unaligned pointer, negative count, or byte-size overflow.
pub fn read_slice_strict<'a, T>(ptr: *const T, count: i32) -> Result<&'a [T], VnStatus> {
    check_slice_ro(ptr, count)?;
    let len = usize::try_from(count).map_err(|_| VnStatus::InvalidArg)?;
    // SAFETY: Verified non-null, aligned for `T`, and `bytes <= isize::MAX`.
    Ok(unsafe { slice::from_raw_parts(ptr, len) })
}

/// Validates and borrows a mutable aligned slice of `count` elements (always rejects null/misaligned/negative).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] on null, unaligned pointer, negative count, or byte-size overflow.
pub fn write_slice_mut_strict<'a, T>(ptr: *mut T, count: i32) -> Result<&'a mut [T], VnStatus> {
    check_slice_rw(ptr, count)?;
    let len = usize::try_from(count).map_err(|_| VnStatus::InvalidArg)?;
    // SAFETY: Verified non-null, aligned for `T`, and `bytes <= isize::MAX`.
    Ok(unsafe { slice::from_raw_parts_mut(ptr, len) })
}

/// Validates an optional UTF-8 byte pointer (`null` + `len == 0` -> `Ok(None)`; `null` + `len > 0` -> `Err`).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] on null with nonzero length or invalid UTF-8.
pub fn read_opt_utf8<'a>(ptr: *const u8, len: u32) -> Result<Option<&'a str>, VnStatus> {
    if ptr.is_null() {
        return if len == 0 {
            Ok(None)
        } else {
            Err(VnStatus::InvalidArg)
        };
    }
    if len == 0 {
        return Ok(None);
    }
    let s = read_utf8(ptr, len)?;
    Ok((!s.is_empty()).then_some(s))
}

/// Validates an optional UTF-16 slice (`null` + `len == 0` -> `Ok(None)`; `null` + `len != 0` -> `Err`).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] on negative length, misalignment, or null with nonzero length.
pub fn read_opt_u16<'a>(ptr: *const u16, len: i32) -> Result<Option<&'a [u16]>, VnStatus> {
    if len < 0 {
        return Err(VnStatus::InvalidArg);
    }
    if ptr.is_null() {
        return if len == 0 {
            Ok(None)
        } else {
            Err(VnStatus::InvalidArg)
        };
    }
    let units = read_u16_strict(ptr, len)?;
    Ok((!units.is_empty()).then_some(units))
}

/// Writes UTF-16 code units with two-step query semantics: always writes `*out_len = units.len()`
/// and returns [`VnStatus::BufferTooSmall`] when `out_buf` is null or `out_cap < units.len()`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] on bad pointers/capacity, or [`VnStatus::BufferTooSmall`] if too small.
pub fn write_u16_two_call(
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
    units: &[u16],
) -> Result<(), VnStatus> {
    if out_len.is_null() || !out_len.is_aligned() || out_cap < 0 {
        return Err(VnStatus::InvalidArg);
    }
    if (out_buf.is_null() && out_cap > 0) || (!out_buf.is_null() && !out_buf.is_aligned()) {
        return Err(VnStatus::InvalidArg);
    }
    let cap = usize::try_from(out_cap).map_err(|_| VnStatus::InvalidArg)?;
    ensure_all_disjoint(&[
        (out_buf.addr(), cap.saturating_mul(size_of::<u16>())),
        (out_len.addr(), size_of::<i32>()),
    ])?;
    let needed = i32::try_from(units.len()).map_err(|_| VnStatus::InvalidArg)?;
    write_out(out_len, needed)?;
    if cap < units.len() || (out_buf.is_null() && !units.is_empty()) {
        return Err(VnStatus::BufferTooSmall);
    }
    if !units.is_empty() {
        // SAFETY: Checked non-null, aligned, disjoint from `out_len`, and `cap >= units.len()`.
        unsafe {
            std::ptr::copy_nonoverlapping(units.as_ptr(), out_buf, units.len());
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// ABI 2.2 Naturally Aligned PODs (docs/migration/adr/m07-audio-dsp.md §5.1)
// ---------------------------------------------------------------------------

/// Pollable 5-band visualizer levels snapshot (40 bytes, naturally aligned).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnAudioLevelsPod {
    /// Target normalized bar levels `0.0..=1.0`.
    pub levels: [f32; 5],
    /// Beat transient accent `0.0..=1.0`.
    pub beat_accent: f32,
    /// Monotonic tick timestamp in milliseconds.
    pub timestamp_ms: u64,
    /// `1` while capture loop is running, `0` once stopped.
    pub is_active: u8,
    /// `1` if fresh audio frame has been produced, `0` otherwise.
    pub has_fresh_audio: u8,
    /// Explicit zero padding for 8-byte natural alignment.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C# StructLayout"
    )]
    pub _reserved: [u8; 6],
}
const _: () = assert!(size_of::<VnAudioLevelsPod>() == 40);

/// Aligned ABI 2.2 loopback capture format descriptor (16 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnLoopbackFormatPod {
    /// Sample rate in Hz.
    pub sample_rate: i32,
    /// Channel count.
    pub channels: i32,
    /// Bits per sample.
    pub bits_per_sample: i32,
    /// `1` for IEEE float samples, `0` for PCM.
    pub is_float: u8,
    /// Explicit tail padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C# StructLayout"
    )]
    pub _reserved: [u8; 3],
}
const _: () = assert!(size_of::<VnLoopbackFormatPod>() == 16);

/// Input request for `vn_loopback_create` (16 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnLoopbackCreateReq {
    /// UTF-8 device ID pointer (`null` or `device_id_len == 0` selects default render endpoint).
    pub device_id_utf8: *const u8,
    /// Byte length of `device_id_utf8`.
    pub device_id_len: u32,
    /// Explicit padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C# StructLayout"
    )]
    pub _reserved: u32,
}
const _: () = assert!(size_of::<VnLoopbackCreateReq>() == 16);

/// Response from `vn_loopback_create` (20 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnLoopbackCreateResp {
    /// Negotiated loopback stream format.
    pub format: VnLoopbackFormatPod,
    /// COM `HRESULT` (`0` = `S_OK`).
    pub hresult: i32,
}
const _: () = assert!(size_of::<VnLoopbackCreateResp>() == 20);

/// Input request for `vn_sfx_interaction_play` (24 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnSfxInteractionPlayReq {
    /// Interaction cue index `0..=9`.
    pub cue: i32,
    /// Scalar volume `0.0..=1.0`.
    pub volume: f32,
    /// Monotonic timestamp in milliseconds.
    pub now_ms: i64,
    /// Caller RNG draw used to pick non-repeating sound variants.
    pub random: u32,
    /// Explicit tail padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C# StructLayout"
    )]
    pub _reserved: u32,
}
const _: () = assert!(size_of::<VnSfxInteractionPlayReq>() == 24);

/// COM `HRESULT` triplet for console/multimedia/communications endpoint role switches (12 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnEndpointRolesHr {
    /// `ERole::eConsole` result.
    pub console_hr: i32,
    /// `ERole::eMultimedia` result.
    pub multimedia_hr: i32,
    /// `ERole::eCommunications` result.
    pub communications_hr: i32,
}
const _: () = assert!(size_of::<VnEndpointRolesHr>() == 12);

/// Input command POD for `vn_audio_mixer_command` (16 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnAudioMixerCommandPod {
    /// Operation (`0..=6`).
    pub op: u32,
    /// Target process ID for session operations (`0` = system sounds).
    pub process_id: u32,
    /// Scalar volume input (`0.0..=1.0`).
    pub scalar: f32,
    /// Mute flag (`op == 6`).
    pub muted: u8,
    /// Explicit tail padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C# StructLayout"
    )]
    pub _reserved: [u8; 3],
}
const _: () = assert!(size_of::<VnAudioMixerCommandPod>() == 16);

/// Result POD returned by `vn_audio_mixer_command` (16 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnAudioMixerCommandResultPod {
    /// Scalar volume output (`op == 3`).
    pub scalar: f32,
    /// COM `HRESULT` (`0` = `S_OK`).
    pub hresult: i32,
    /// Segoe Fluent icon codepoint (`op == 6`).
    pub glyph_codepoint: u32,
    /// New mute flag (`op == 1`).
    pub muted: u8,
    /// Explicit tail padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C# StructLayout"
    )]
    pub _reserved: [u8; 3],
}
const _: () = assert!(size_of::<VnAudioMixerCommandResultPod>() == 16);

/// Input command POD for `vn_noise_handle_command` (16 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnNoiseCommandPod {
    /// Operation (`0..=7`).
    pub op: u32,
    /// Noise kind `0..=7`.
    pub kind: i32,
    /// Scalar volume (`op == 3`).
    pub value_f32: f32,
    /// Boolean flag (`op == 4` or `op == 5`).
    pub flag: u8,
    /// Explicit tail padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C# StructLayout"
    )]
    pub _reserved: [u8; 3],
}
const _: () = assert!(size_of::<VnNoiseCommandPod>() == 16);

/// Snapshot POD returned by `vn_noise_handle_command` (16 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnNoiseStatePod {
    /// Currently playing noise kind (`-1` if stopped).
    pub playing_kind: i32,
    /// Last failed noise kind (`-1` if none).
    pub failed_kind: i32,
    /// Persisted volume `0.0..=1.0`.
    pub volume: f32,
    /// Mute flag (`0`/`1`).
    pub muted: u8,
    /// Timer sync preference (`0`/`1`).
    pub sync_with_timer: u8,
    /// Explicit tail padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C# StructLayout"
    )]
    pub _reserved: [u8; 2],
}
const _: () = assert!(size_of::<VnNoiseStatePod>() == 16);

/// Deterministic 5-band idle/rhythm and audio-reactive floor hashes (`vn_visualizer_compute_hashes_v2`, 40 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VnVisualizerHashesPod {
    /// Per-bar idle/rhythm hash seeds.
    pub no_audio_hash: [u32; 5],
    /// Per-bar audio-reactive floor hash seeds.
    pub floor_hash: [u32; 5],
}
const _: () = assert!(size_of::<VnVisualizerHashesPod>() == 40);
const _: () = assert!(align_of::<VnVisualizerHashesPod>() == 4);

/// Input request POD for `vn_visualizer_step_spring_v2` (32 bytes, naturally aligned).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnVisualizerSpringReq {
    /// Current spring position.
    pub value: f64,
    /// Current spring velocity.
    pub velocity: f64,
    /// Target position.
    pub target: f64,
    /// Time step in seconds (`>= 0.0`).
    pub dt: f64,
}
const _: () = assert!(size_of::<VnVisualizerSpringReq>() == 32);
const _: () = assert!(align_of::<VnVisualizerSpringReq>() == 8);

/// Output state POD for `vn_visualizer_step_spring_v2` (16 bytes, naturally aligned).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnVisualizerSpringState {
    /// Updated spring position.
    pub value: f64,
    /// Updated spring velocity.
    pub velocity: f64,
}
const _: () = assert!(size_of::<VnVisualizerSpringState>() == 16);
const _: () = assert!(align_of::<VnVisualizerSpringState>() == 8);

/// Input request POD for `vn_visualizer_bar_frame_v2` (80 bytes, naturally aligned).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnVisualizerBarFrameReq {
    /// Frame delta time in seconds.
    pub dt: f64,
    /// Elapsed animation time in seconds.
    pub total_sec: f64,
    /// Current beat accent in `[0.0, 1.0]`.
    pub beat_accent: f64,
    /// Per-bar idle/rhythm seed hashes.
    pub no_audio_hash: [u32; 5],
    /// Per-bar audio-reactive floor seed hashes.
    pub floor_hash: [u32; 5],
    /// Playback state (`0 = idle`, `1 = playing`, `2 = paused`, `3 = standby`).
    pub state: i32,
    /// Element count of caller `levels` pointer (must equal `5`).
    pub levels_len: u32,
    /// Nonzero when fresh audio samples arrived within timeout.
    pub has_fresh_audio: u8,
    /// Explicit tail padding for 8-byte natural alignment.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C# StructLayout"
    )]
    pub _reserved: [u8; 7],
}
const _: () = assert!(size_of::<VnVisualizerBarFrameReq>() == 80);
const _: () = assert!(align_of::<VnVisualizerBarFrameReq>() == 8);

/// In/out 5-bar height buffers for `vn_visualizer_bar_frame_v2` (160 bytes, naturally aligned).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnVisualizerBarsPod {
    /// In/out target-tracked bar heights `[5]`.
    pub current_heights: [f64; 5],
    /// In/out exponentially smoothed bar heights `[5]`.
    pub smoothed_heights: [f64; 5],
    /// Output descending-sorted smoothed heights `[5]`.
    pub sorted_heights: [f64; 5],
    /// Output final right-biased draw heights `[5]`.
    pub draw_heights: [f64; 5],
}
const _: () = assert!(size_of::<VnVisualizerBarsPod>() == 160);
const _: () = assert!(align_of::<VnVisualizerBarsPod>() == 8);

/// In/out scalar opacity and settled metadata for `vn_visualizer_bar_frame_v2` (16 bytes, naturally aligned).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnVisualizerFrameMetaPod {
    /// In/out smoothed overall visualizer opacity.
    pub current_opacity: f64,
    /// Output settled flag (`1` if heights settled within `0.001`, `0` otherwise).
    pub is_settled: u8,
    /// Explicit tail padding for 8-byte natural alignment.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C# StructLayout"
    )]
    pub _reserved: [u8; 7],
}
const _: () = assert!(size_of::<VnVisualizerFrameMetaPod>() == 16);
const _: () = assert!(align_of::<VnVisualizerFrameMetaPod>() == 8);

/// Input request POD for `vn_interaction_sounds_create_wave_v2` (8 bytes, naturally aligned).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnCreateWaveReq {
    /// Interaction cue index (`0..=9`).
    pub cue: i32,
    /// Sound variant index (`0..6`).
    pub variant: i32,
}
const _: () = assert!(size_of::<VnCreateWaveReq>() == 8);
const _: () = assert!(align_of::<VnCreateWaveReq>() == 4);

/// Naturally aligned ABI 2.2 interaction cooldown/burst gate state (`136` bytes, no `Pack = 1`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VnInteractionGateStateV2 {
    /// Timestamp (ms) of most recently allowed sound.
    pub last_played: i64,
    /// Per-cue last play timestamps (ms).
    pub last_cue_played: [i64; 10],
    /// Per-cue most recently selected variant index (`-1` if none).
    pub last_variants: [i32; 10],
    /// Consecutive rapid cue counter within `120 ms`.
    pub rapid_burst_count: i32,
    /// Nonzero if any cue has played previously.
    pub has_last: u8,
    /// Explicit tail padding for 8-byte natural alignment.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C# StructLayout"
    )]
    pub _reserved: [u8; 3],
}
const _: () = assert!(size_of::<VnInteractionGateStateV2>() == 136);
const _: () = assert!(align_of::<VnInteractionGateStateV2>() == 8);

/// Input request POD for `vn_interaction_gate_evaluate_v2` (24 bytes, naturally aligned).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnInteractionGateEvalReq {
    /// Monotonic timestamp in milliseconds.
    pub now_ms: i64,
    /// Interaction cue index (`0..=9`).
    pub cue: i32,
    /// Caller RNG draw for non-repeating variant selection.
    pub random: u32,
    /// Nonzero to bypass burst suppression and use global `65 ms` cooldown.
    pub has_override: u8,
    /// Explicit tail padding for 8-byte natural alignment.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C# StructLayout"
    )]
    pub _reserved: [u8; 7],
}
const _: () = assert!(size_of::<VnInteractionGateEvalReq>() == 24);
const _: () = assert!(align_of::<VnInteractionGateEvalReq>() == 8);

/// Output decision POD for `vn_interaction_gate_evaluate_v2` (12 bytes, naturally aligned).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VnInteractionGateEvalResult {
    /// Selected variant index (`0..=5`) when `allow != 0`, otherwise `0`.
    pub variant: i32,
    /// Current rapid-burst counter.
    pub burst_count: i32,
    /// `1` if playback is allowed, `0` if gated.
    pub allow: u8,
    /// Explicit tail padding for 4-byte natural alignment.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C# StructLayout"
    )]
    pub _reserved: [u8; 3],
}
const _: () = assert!(size_of::<VnInteractionGateEvalResult>() == 12);
const _: () = assert!(align_of::<VnInteractionGateEvalResult>() == 4);

/// Stateless input request POD for `vn_audio_select_mixer_icon_glyph_v2` (8 bytes, naturally aligned).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnMixerIconGlyphReq {
    /// Scalar volume (`0.0..=1.0`, `NaN`/`<= 0.01` selects muted glyph).
    pub scalar: f32,
    /// Mute flag (`0`/`1`).
    pub muted: u8,
    /// Explicit tail padding for 4-byte natural alignment.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C# StructLayout"
    )]
    pub _reserved: [u8; 3],
}
const _: () = assert!(size_of::<VnMixerIconGlyphReq>() == 8);
const _: () = assert!(align_of::<VnMixerIconGlyphReq>() == 4);

// ---------------------------------------------------------------------------
// Frozen Legacy ABI 2.1 Packed Structs (legacy-shims only)
// ---------------------------------------------------------------------------

/// Complex FFT bin matching C# `SpectrumComplex` (8 bytes, naturally aligned).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnSpectrumComplex {
    /// Real component.
    pub x: f32,
    /// Imaginary component.
    pub y: f32,
}
const _: () = assert!(size_of::<VnSpectrumComplex>() == 8);

/// Frozen ABI 2.1 packed loopback format (`13` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnLoopbackFormat {
    /// Sample rate in Hz.
    pub sample_rate: i32,
    /// Channel count.
    pub channels: i32,
    /// Bits per sample.
    pub bits_per_sample: i32,
    /// `1` if IEEE float, `0` if PCM.
    pub is_float: u8,
}
const _: () = assert!(size_of::<VnLoopbackFormat>() == 13);

/// Frozen ABI 2.1 packed audio endpoint state (`17` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnAudioDeviceState {
    /// Start offset of device ID in UTF-16 text arena.
    pub id_offset: i32,
    /// UTF-16 code unit count of device ID.
    pub id_length: i32,
    /// Start offset of friendly name in UTF-16 text arena.
    pub name_offset: i32,
    /// UTF-16 code unit count of friendly name.
    pub name_length: i32,
    /// `1` if default multimedia endpoint, `0` otherwise.
    pub is_default: u8,
}
const _: () = assert!(size_of::<VnAudioDeviceState>() == 17);

/// Frozen ABI 2.1 packed audio session state (`34` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnAudioSessionState {
    /// Owning Windows PID (`0` = system sounds).
    pub process_id: u32,
    /// Scalar volume `0.0..=1.0`.
    pub volume: f32,
    /// Mute flag (`0`/`1`).
    pub muted: u8,
    /// System sounds flag (`0`/`1`).
    pub system_sounds: u8,
    /// Display name UTF-16 start offset.
    pub name_offset: i32,
    /// Display name UTF-16 length.
    pub name_length: i32,
    /// Exe path UTF-16 start offset.
    pub path_offset: i32,
    /// Exe path UTF-16 length.
    pub path_length: i32,
    /// Session identifier UTF-16 start offset.
    pub raw_offset: i32,
    /// Session identifier UTF-16 length.
    pub raw_length: i32,
}
const _: () = assert!(size_of::<VnAudioSessionState>() == 34);

/// Frozen ABI 2.1 packed visualizer DSP AGC/beat state (`108` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnVisualizerDspState {
    /// Tracked AGC envelope peak.
    pub agc_peak: f64,
    /// Previous frame kick band energy.
    pub prev_kick_energy: f64,
    /// Previous frame snare band energy.
    pub prev_snare_energy: f64,
    /// Current kick transient accent.
    pub kick_accent: f64,
    /// Current snare transient accent.
    pub snare_accent: f64,
    /// Previous RMS value used for beat flux.
    pub prev_rms_for_beat: f64,
    /// Current beat accent output.
    pub beat_accent: f64,
    /// Per-role running peak envelope `[5]`.
    pub role_peaks: [f64; 5],
    /// Accumulated sum-of-squares for current display window.
    pub rms_sum_squares: f64,
    /// Number of frames accumulated in `rms_sum_squares`.
    pub rms_sample_count: i32,
}
const _: () = assert!(size_of::<VnVisualizerDspState>() == 108);

/// Frozen ABI 2.1 packed interaction sound cooldown state (`133` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnInteractionGateState {
    /// Timestamp (ms) of last played cue.
    pub last_played: i64,
    /// Nonzero if any cue has played previously.
    pub has_last: u8,
    /// Per-cue last play timestamps.
    pub last_cue_played: [i64; 10],
    /// Last selected variant index per cue.
    pub last_variants: [i32; 10],
    /// Consecutive rapid cue counter.
    pub rapid_burst_count: i32,
}
const _: () = assert!(size_of::<VnInteractionGateState>() == 133);
