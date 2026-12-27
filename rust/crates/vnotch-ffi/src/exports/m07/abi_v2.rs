//! C ABI 2.2 handle-based, polled, and `Postcard` exports for M07 (`audio-dsp`).

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "ABI boundary validates null, alignment, capacity, and disjointness before dereferencing"
)]

use std::mem::size_of;
use std::path::PathBuf;

use vnotch_core::VnCoreError;
use vnotch_core::audio::sfx::WAVE_FLOAT_SCRATCH_LEN;
use vnotch_core::audio::{
    BAR_COUNT, BarFrameBuffers, BarFrameInput, GateEvalInput, InteractionGate, bar_frame,
    classify_action_name, compute_hashes_str, create_wave, select_icon_glyph, step_spring,
};

use super::pods::{
    VnAudioLevelsPod, VnAudioMixerCommandPod, VnAudioMixerCommandResultPod, VnCreateWaveReq,
    VnEndpointRolesHr, VnInteractionGateEvalReq, VnInteractionGateEvalResult,
    VnInteractionGateStateV2, VnLoopbackCreateReq, VnLoopbackCreateResp, VnLoopbackFormatPod,
    VnMixerIconGlyphReq, VnNoiseCommandPod, VnNoiseStatePod, VnSfxInteractionPlayReq,
    VnVisualizerBarFrameReq, VnVisualizerBarsPod, VnVisualizerFrameMetaPod, VnVisualizerHashesPod,
    VnVisualizerSpringReq, VnVisualizerSpringState, check_slice_ro, ensure_all_disjoint,
    ensure_out_ptr, ensure_out_u8, read_mut, read_opt_utf8, read_req, read_slice_strict, read_utf8,
    to_status, write_out, write_out_bool,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::events::acquire_shell_event_session;
use crate::sys::m07::loopback::{
    LegacyCallbacks, poll_loopback_levels, start_loopback, stop_loopback,
};
use crate::sys::m07::mixer::{
    enumerate_devices, set_default_endpoint, volume_source_create, volume_source_destroy,
    volume_source_get_state, volume_source_set_state,
};
use crate::sys::m07::mixer_sessions::{
    AudioMixerCommand, audio_mixer_command, audio_mixer_create, audio_mixer_destroy,
    audio_mixer_snapshot, audio_volume_close, audio_volume_get, audio_volume_get_state,
    audio_volume_set_mute, audio_volume_set_volume, is_valid_mixer_handle, session_get_basic_info,
    session_get_state, session_get_string, session_open_volume, session_read_peak, sessions_close,
    sessions_open,
};
use crate::sys::m07::noise::{
    NoiseCommand, create_noise_session, destroy_noise_session, handle_noise_command,
};
use crate::sys::m07::sfx::{
    create_sfx_engine, destroy_sfx_engine, sfx_interaction_play, sfx_interaction_stop,
    sfx_spotlight_load, sfx_spotlight_play, sfx_spotlight_stop,
};

const MAX_DEVICE_ID_UNITS: usize = 1024;
const MAX_PATH_UNITS: usize = 4096;

// ---------------------------------------------------------------------------
// Polled WASAPI Loopback (Tier 1 zero-alloc UI poll)
// ---------------------------------------------------------------------------

fn parse_loopback_device_id(req: VnLoopbackCreateReq) -> Result<Option<Vec<u16>>, VnStatus> {
    // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
    let Some(s) = unsafe { read_opt_utf8(req.device_id_utf8, req.device_id_len) }? else {
        return Ok(None);
    };
    let units: Vec<u16> = s.encode_utf16().collect();
    if units.len() > MAX_DEVICE_ID_UNITS {
        return Err(VnStatus::InvalidArg);
    }
    Ok(Some(units))
}

fn finish_loopback_create(
    res: Result<(i64, vnotch_core::audio::LoopbackFormat, i32), (vnotch_core::VnCoreError, i32)>,
    out_handle: *mut i64,
    out_resp: *mut VnLoopbackCreateResp,
) -> Result<(), VnStatus> {
    match res {
        Ok((handle, fmt, hr)) => {
            write_out(out_handle, handle)?;
            write_out(
                out_resp,
                VnLoopbackCreateResp {
                    format: VnLoopbackFormatPod {
                        sample_rate: fmt.sample_rate,
                        channels: fmt.channels,
                        bits_per_sample: fmt.bits_per_sample,
                        is_float: u8::from(fmt.is_float),
                        _reserved: [0; 3],
                    },
                    hresult: hr,
                },
            )
        }
        Err((err, hr)) => {
            write_out(
                out_resp,
                VnLoopbackCreateResp {
                    format: VnLoopbackFormatPod::default(),
                    hresult: hr,
                },
            )?;
            Err(to_status(err))
        }
    }
}

/// Starts a polled WASAPI loopback session and outputs an opaque handle and stream format.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_loopback_create(
    session: i64,
    req: *const VnLoopbackCreateReq,
    out_handle: *mut i64,
    out_resp: *mut VnLoopbackCreateResp,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_handle)?;
        ensure_out_ptr(out_resp)?;
        ensure_all_disjoint(&[
            (req.addr(), size_of::<VnLoopbackCreateReq>()),
            (out_handle.addr(), size_of::<i64>()),
            (out_resp.addr(), size_of::<VnLoopbackCreateResp>()),
        ])?;
        write_out(out_handle, 0)?;
        write_out(out_resp, VnLoopbackCreateResp::default())?;

        let r = read_req(req)?;
        let dev_u16 = parse_loopback_device_id(r)?;
        let queue = acquire_shell_event_session(session);
        finish_loopback_create(
            start_loopback(dev_u16.as_deref(), queue, LegacyCallbacks::default()),
            out_handle,
            out_resp,
        )
    })
}

/// Polls the latest 5-band visualizer levels lock-free from a running loopback handle.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_poll_spectrum(
    handle: i64,
    out_levels: *mut VnAudioLevelsPod,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_levels)?;
        let snap = poll_loopback_levels(handle).ok_or(VnStatus::InvalidArg)?;
        write_out(
            out_levels,
            VnAudioLevelsPod {
                levels: snap.levels,
                beat_accent: snap.beat_accent,
                timestamp_ms: snap.timestamp_ms,
                is_active: snap.is_active,
                has_fresh_audio: snap.has_fresh_audio,
                _reserved: [0; 6],
            },
        )
    })
}

/// Stops and destroys a loopback capture session created by `vn_loopback_create`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_loopback_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if stop_loopback(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

// ---------------------------------------------------------------------------
// Procedural Ambient White-Noise Handle
// ---------------------------------------------------------------------------

/// Creates an isolated procedural noise player session with optional preferences directory.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_noise_create(
    session: i64,
    prefs_dir_utf8: *const u8,
    prefs_dir_len: u32,
    out_handle: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_handle)?;
        ensure_all_disjoint(&[
            (
                prefs_dir_utf8.addr(),
                usize::try_from(prefs_dir_len).unwrap_or(usize::MAX),
            ),
            (out_handle.addr(), size_of::<i64>()),
        ])?;
        write_out(out_handle, 0)?;

        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.

        let prefs_dir = unsafe { read_opt_utf8(prefs_dir_utf8, prefs_dir_len) }?.map(PathBuf::from);
        let handle = create_noise_session(prefs_dir, acquire_shell_event_session(session))
            .map_err(to_status)?;
        write_out(out_handle, handle)
    })
}

/// Executes a noise command (`0..=7`) and returns the resulting player snapshot.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_noise_handle_command(
    handle: i64,
    cmd: *const VnNoiseCommandPod,
    out_state: *mut VnNoiseStatePod,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_state)?;
        ensure_all_disjoint(&[
            (cmd.addr(), size_of::<VnNoiseCommandPod>()),
            (out_state.addr(), size_of::<VnNoiseStatePod>()),
        ])?;
        let c = read_req(cmd)?;
        if c.op == 3 && !c.value_f32.is_finite() {
            return Err(VnStatus::InvalidArg);
        }
        let snap = handle_noise_command(
            handle,
            NoiseCommand {
                op: c.op,
                kind: c.kind,
                value_f32: c.value_f32,
                flag: c.flag != 0,
            },
        )
        .map_err(to_status)?;
        write_out(
            out_state,
            VnNoiseStatePod {
                playing_kind: snap.playing_kind,
                failed_kind: snap.failed_kind,
                volume: snap.volume,
                muted: u8::from(snap.muted),
                sync_with_timer: u8::from(snap.sync_with_timer),
                _reserved: [0; 2],
            },
        )
    })
}

/// Destroys a noise session handle, flushing audio output and shutting down its worker thread.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_noise_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if destroy_noise_session(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

// ---------------------------------------------------------------------------
// Unified SFX Engine Handle
// ---------------------------------------------------------------------------

/// Creates an isolated interaction/Spotlight SFX engine handle.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_sfx_create(out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_handle)?;
        write_out(out_handle, 0)?;
        let handle = create_sfx_engine().map_err(to_status)?;
        write_out(out_handle, handle)
    })
}

/// Destroys an SFX engine handle and resets active playback voices.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_sfx_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if destroy_sfx_engine(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Evaluates cooldown/burst gating and plays an interaction cue on `handle`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_sfx_interaction_play(
    handle: i64,
    req: *const VnSfxInteractionPlayReq,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        if !r.volume.is_finite() {
            return Err(VnStatus::InvalidArg);
        }
        sfx_interaction_play(
            handle,
            GateEvalInput {
                cue: r.cue,
                now_ms: r.now_ms,
                has_override: false,
                random: r.random,
            },
            r.volume,
        )
        .map_err(to_status)
    })
}

/// Stops active interaction playback on `handle`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_sfx_interaction_stop(handle: i64) -> i32 {
    ffi_guard(|| sfx_interaction_stop(handle).map_err(to_status))
}

/// Loads and softens a Spotlight SFX audio file via `MediaFoundation`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_sfx_spotlight_load_utf8(
    handle: i64,
    path_utf8: *const u8,
    path_len: u32,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_hresult)?;
        ensure_all_disjoint(&[
            (
                path_utf8.addr(),
                usize::try_from(path_len).unwrap_or(usize::MAX),
            ),
            (out_hresult.addr(), size_of::<i32>()),
        ])?;
        write_out(out_hresult, 0)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let path_str = unsafe { read_utf8(path_utf8, path_len) }?;
        if path_str.is_empty() {
            return Err(VnStatus::InvalidArg);
        }
        let mut units: Vec<u16> = path_str.encode_utf16().collect();
        if units.len() >= MAX_PATH_UNITS {
            return Err(VnStatus::InvalidArg);
        }
        units.push(0);
        match sfx_spotlight_load(handle, &units) {
            Ok(()) => Ok(()),
            Err((err, hr)) => {
                write_out(out_hresult, hr)?;
                Err(to_status(err))
            }
        }
    })
}

/// Plays the preloaded Spotlight SFX asset at `volume` (`0.0..=1.0`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_sfx_spotlight_play(handle: i64, volume: f32) -> i32 {
    ffi_guard(|| {
        if !volume.is_finite() {
            return Err(VnStatus::InvalidArg);
        }
        sfx_spotlight_play(handle, volume).map_err(to_status)
    })
}

/// Stops Spotlight SFX playback on `handle`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_sfx_spotlight_stop(handle: i64) -> i32 {
    ffi_guard(|| sfx_spotlight_stop(handle).map_err(to_status))
}

// ---------------------------------------------------------------------------
// CoreAudio Master Volume & Audio Mixer Handles
// ---------------------------------------------------------------------------

/// Creates a `CoreAudio` endpoint notification source handle.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_volume_create(
    session: i64,
    out_handle: *mut i64,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_handle)?;
        ensure_out_ptr(out_hresult)?;
        ensure_all_disjoint(&[
            (out_handle.addr(), size_of::<i64>()),
            (out_hresult.addr(), size_of::<i32>()),
        ])?;
        write_out(out_handle, 0)?;
        write_out(out_hresult, 0)?;

        match volume_source_create(true, acquire_shell_event_session(session), None) {
            Ok(h) => write_out(out_handle, h),
            Err((err, hr)) => {
                write_out(out_hresult, hr)?;
                Err(to_status(err))
            }
        }
    })
}

/// Unregisters COM callbacks cleanly and destroys a `vn_volume_create` handle.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_volume_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if volume_source_destroy(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Gets master volume scalar (`0.0..=1.0`) and mute state for the default render endpoint.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_volume_get_state(
    handle: i64,
    out_scalar: *mut f32,
    out_muted: *mut u8,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_scalar)?;
        ensure_out_u8(out_muted)?;
        ensure_out_ptr(out_hresult)?;
        ensure_all_disjoint(&[
            (out_scalar.addr(), size_of::<f32>()),
            (out_muted.addr(), size_of::<u8>()),
            (out_hresult.addr(), size_of::<i32>()),
        ])?;
        write_out(out_scalar, 0.0)?;
        write_out_bool(out_muted, false)?;
        write_out(out_hresult, 0)?;

        match volume_source_get_state(handle) {
            Ok((scalar, muted)) => {
                write_out(out_scalar, scalar)?;
                write_out_bool(out_muted, muted)
            }
            Err((err, hr)) => {
                write_out(out_hresult, hr)?;
                Err(to_status(err))
            }
        }
    })
}

/// Sets master volume scalar and mute flag on the default render endpoint.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_volume_set_state(
    handle: i64,
    scalar: f32,
    muted: u8,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_hresult)?;
        write_out(out_hresult, 0)?;
        if !scalar.is_finite() {
            return Err(VnStatus::InvalidArg);
        }
        match volume_source_set_state(handle, scalar, muted != 0) {
            Ok(()) => Ok(()),
            Err((err, hr)) => {
                write_out(out_hresult, hr)?;
                Err(to_status(err))
            }
        }
    })
}

/// Creates a coarse audio mixer control handle bound to an optional shell event session.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_mixer_create(session: i64, out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_handle)?;
        write_out(out_handle, 0)?;
        let handle = audio_mixer_create(acquire_shell_event_session(session)).map_err(to_status)?;
        write_out(out_handle, handle)
    })
}

/// Destroys an audio mixer handle created by `vn_audio_mixer_create`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_mixer_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if audio_mixer_destroy(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Captures a resolved `AudioMixerSnapshot` serialized via `Postcard` into [`VnOwnedBytes`].
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_mixer_snapshot_postcard(
    mixer_handle: i64,
    out_bytes: *mut VnOwnedBytes,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_bytes)?;
        ensure_out_ptr(out_hresult)?;
        ensure_all_disjoint(&[
            (out_bytes.addr(), size_of::<VnOwnedBytes>()),
            (out_hresult.addr(), size_of::<i32>()),
        ])?;
        write_out(out_bytes, VnOwnedBytes::empty())?;
        write_out(out_hresult, 0)?;

        match audio_mixer_snapshot(mixer_handle) {
            Ok(snap) => {
                let encoded = postcard::to_allocvec(&snap).map_err(|_| VnStatus::Fail)?;
                let owned = VnOwnedBytes::from_vec(encoded).map_err(to_status)?;
                write_out(out_bytes, owned)
            }
            Err((err, hr)) => {
                write_out(out_hresult, hr)?;
                Err(to_status(err))
            }
        }
    })
}

/// Enumerates active `CoreAudio` devices (`flow`: `0 = render`, `1 = capture`) via `Postcard`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_enumerate_devices_postcard(
    mixer_handle: i64,
    flow: i32,
    out_bytes: *mut VnOwnedBytes,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_bytes)?;
        ensure_out_ptr(out_hresult)?;
        ensure_all_disjoint(&[
            (out_bytes.addr(), size_of::<VnOwnedBytes>()),
            (out_hresult.addr(), size_of::<i32>()),
        ])?;
        write_out(out_bytes, VnOwnedBytes::empty())?;
        write_out(out_hresult, 0)?;
        if !is_valid_mixer_handle(mixer_handle) || (flow != 0 && flow != 1) {
            return Err(VnStatus::InvalidArg);
        }
        match enumerate_devices(flow) {
            Ok(devices) => {
                let encoded = postcard::to_allocvec(&devices).map_err(|_| VnStatus::Fail)?;
                let owned = VnOwnedBytes::from_vec(encoded).map_err(to_status)?;
                write_out(out_bytes, owned)
            }
            Err(hr) => {
                write_out(out_hresult, hr)?;
                Err(VnStatus::Fail)
            }
        }
    })
}

fn encode_endpoint_id(ptr: *const u8, len: u32) -> Result<Vec<u16>, VnStatus> {
    // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
    let id = unsafe { read_utf8(ptr, len) }?;
    if id.is_empty() {
        return Err(VnStatus::InvalidArg);
    }
    let units: Vec<u16> = id.encode_utf16().collect();
    if units.len() >= 512 {
        return Err(VnStatus::InvalidArg);
    }
    Ok(units)
}

/// Switches all three default `CoreAudio` endpoint roles to `device_id_utf8`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_set_default_endpoint_utf8(
    mixer_handle: i64,
    device_id_utf8: *const u8,
    device_id_len: u32,
    out_roles_hr: *mut VnEndpointRolesHr,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_roles_hr)?;
        ensure_all_disjoint(&[
            (
                device_id_utf8.addr(),
                usize::try_from(device_id_len).unwrap_or(usize::MAX),
            ),
            (out_roles_hr.addr(), size_of::<VnEndpointRolesHr>()),
        ])?;
        write_out(out_roles_hr, VnEndpointRolesHr::default())?;
        if !is_valid_mixer_handle(mixer_handle) {
            return Err(VnStatus::InvalidArg);
        }
        let units = encode_endpoint_id(device_id_utf8, device_id_len)?;
        let (c_hr, m_hr, comm_hr) = set_default_endpoint(&units);
        write_out(
            out_roles_hr,
            VnEndpointRolesHr {
                console_hr: c_hr,
                multimedia_hr: m_hr,
                communications_hr: comm_hr,
            },
        )?;
        if m_hr < 0 {
            Err(VnStatus::Fail)
        } else {
            Ok(())
        }
    })
}

/// Executes an audio mixer command (`0..=6`) on `mixer_handle`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_mixer_command(
    mixer_handle: i64,
    cmd: *const VnAudioMixerCommandPod,
    out_result: *mut VnAudioMixerCommandResultPod,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_result)?;
        ensure_all_disjoint(&[
            (cmd.addr(), size_of::<VnAudioMixerCommandPod>()),
            (out_result.addr(), size_of::<VnAudioMixerCommandResultPod>()),
        ])?;
        write_out(out_result, VnAudioMixerCommandResultPod::default())?;
        let c = read_req(cmd)?;
        let res = audio_mixer_command(
            mixer_handle,
            AudioMixerCommand {
                op: c.op,
                process_id: c.process_id,
                scalar: c.scalar,
                muted: c.muted != 0,
            },
        )
        .map_err(to_status)?;
        write_out(
            out_result,
            VnAudioMixerCommandResultPod {
                scalar: res.scalar,
                hresult: res.hresult,
                glyph_codepoint: res.glyph_codepoint,
                muted: u8::from(res.muted),
                _reserved: [0; 3],
            },
        )
    })
}

// ---------------------------------------------------------------------------
// Stateless Visualizer, Interaction Wave/Gate & Icon Glyph ABI 2.2 Exports
// ---------------------------------------------------------------------------

/// Computes deterministic 5-bar `no_audio_hash` and `floor_hash` seeds from UTF-8 `sid_utf8`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_visualizer_compute_hashes_v2(
    sid_utf8: *const u8,
    sid_len: u32,
    out_hashes: *mut VnVisualizerHashesPod,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_hashes)?;
        let sid_bytes = usize::try_from(sid_len).unwrap_or(usize::MAX);
        ensure_all_disjoint(&[
            (sid_utf8.addr(), sid_bytes),
            (out_hashes.addr(), size_of::<VnVisualizerHashesPod>()),
        ])?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let sid = unsafe { read_opt_utf8(sid_utf8, sid_len) }?.unwrap_or("");
        let mut hashes = VnVisualizerHashesPod::default();
        compute_hashes_str(sid, &mut hashes.no_audio_hash, &mut hashes.floor_hash);
        write_out(out_hashes, hashes)
    })
}

/// Advances a critically damped scalar spring (`kFrequency = 24.0`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_visualizer_step_spring_v2(
    req: *const VnVisualizerSpringReq,
    out_state: *mut VnVisualizerSpringState,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_state)?;
        ensure_all_disjoint(&[
            (req.addr(), size_of::<VnVisualizerSpringReq>()),
            (out_state.addr(), size_of::<VnVisualizerSpringState>()),
        ])?;
        let r = read_req(req)?;
        if !r.value.is_finite()
            || !r.velocity.is_finite()
            || !r.target.is_finite()
            || !r.dt.is_finite()
            || r.dt < 0.0
        {
            return Err(VnStatus::InvalidArg);
        }
        let (mut value, mut velocity) = (r.value, r.velocity);
        step_spring(&mut value, &mut velocity, r.target, r.dt);
        write_out(out_state, VnVisualizerSpringState { value, velocity })
    })
}

fn step_bar_frame_v2(
    r: &VnVisualizerBarFrameReq,
    levels_slice: &[f32],
    out_bars: *mut VnVisualizerBarsPod,
    out_meta: *mut VnVisualizerFrameMetaPod,
) -> Result<(), VnStatus> {
    let levels_arr: &[f32; BAR_COUNT] =
        levels_slice.try_into().map_err(|_| VnStatus::InvalidArg)?;
    let mut bars = read_mut(out_bars)?;
    let mut meta = read_mut(out_meta)?;
    let input = BarFrameInput {
        state: r.state,
        dt: r.dt,
        total_sec: r.total_sec,
        has_fresh_audio: r.has_fresh_audio != 0,
        beat_accent: r.beat_accent,
        levels: levels_arr,
        no_audio_hash: &r.no_audio_hash,
        floor_hash: &r.floor_hash,
    };
    let settled = {
        let mut buffers = BarFrameBuffers {
            current_opacity: &mut meta.current_opacity,
            current_heights: &mut bars.current_heights,
            smoothed_heights: &mut bars.smoothed_heights,
            sorted_heights: &mut bars.sorted_heights,
            draw_heights: &mut bars.draw_heights,
        };
        bar_frame(&input, &mut buffers)
    };
    write_out(out_bars, bars)?;
    write_out(
        out_meta,
        VnVisualizerFrameMetaPod {
            current_opacity: meta.current_opacity,
            is_settled: u8::from(settled),
            _reserved: [0; 7],
        },
    )
}

/// Executes one visualizer bar physics, opacity, and smoothing frame step.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_visualizer_bar_frame_v2(
    req: *const VnVisualizerBarFrameReq,
    levels: *const f32,
    out_bars: *mut VnVisualizerBarsPod,
    out_meta: *mut VnVisualizerFrameMetaPod,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_bars)?;
        ensure_out_ptr(out_meta)?;
        let r = read_req(req)?;
        let bar_cnt = i32::try_from(BAR_COUNT).map_err(|_| VnStatus::Fail)?;
        if usize::try_from(r.levels_len) != Ok(BAR_COUNT)
            || !r.dt.is_finite()
            || !r.total_sec.is_finite()
            || !r.beat_accent.is_finite()
        {
            return Err(VnStatus::InvalidArg);
        }
        let levels_bytes = check_slice_ro(levels, bar_cnt)?;
        ensure_all_disjoint(&[
            (req.addr(), size_of::<VnVisualizerBarFrameReq>()),
            (levels.addr(), levels_bytes),
            (out_bars.addr(), size_of::<VnVisualizerBarsPod>()),
            (out_meta.addr(), size_of::<VnVisualizerFrameMetaPod>()),
        ])?;
        let levels_slice = read_slice_strict(levels, bar_cnt)?;
        step_bar_frame_v2(&r, levels_slice, out_bars, out_meta)
    })
}

fn synthesize_wave_vec(cue: i32, variant: i32) -> Result<Vec<u8>, VnStatus> {
    let mut scratch = vec![0.0_f64; WAVE_FLOAT_SCRATCH_LEN];
    let scratch_arr: &mut [f64; WAVE_FLOAT_SCRATCH_LEN] = scratch
        .as_mut_slice()
        .try_into()
        .map_err(|_| VnStatus::Fail)?;
    let mut buf = vec![0_u8; 16_384];
    let written = match create_wave(cue, variant, &mut buf, scratch_arr) {
        Ok(n) => n,
        Err(VnCoreError::BufferTooSmall { required }) => {
            let needed = usize::try_from(required).map_err(|_| VnStatus::Fail)?;
            buf.resize(needed, 0);
            create_wave(cue, variant, &mut buf, scratch_arr).map_err(to_status)?
        }
        Err(e) => return Err(to_status(e)),
    };
    buf.truncate(written);
    Ok(buf)
}

/// Synthesizes a 44-byte-header RIFF/PCM WAV buffer into [`VnOwnedBytes`] (free with `vn_free_bytes`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_interaction_sounds_create_wave_v2(
    req: *const VnCreateWaveReq,
    out_bytes: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_bytes)?;
        ensure_all_disjoint(&[
            (req.addr(), size_of::<VnCreateWaveReq>()),
            (out_bytes.addr(), size_of::<VnOwnedBytes>()),
        ])?;
        write_out(out_bytes, VnOwnedBytes::empty())?;
        let r = read_req(req)?;
        let wav = synthesize_wave_vec(r.cue, r.variant)?;
        let owned = VnOwnedBytes::from_vec(wav).map_err(to_status)?;
        write_out(out_bytes, owned)
    })
}

/// Classifies a UTF-8 WPF element name and tab-item flag into an `InteractionCue` discriminant.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_interaction_sounds_classify_action_v2(
    action_utf8: *const u8,
    action_len: u32,
    is_tab_item: u8,
    out_kind: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_kind)?;
        let action_bytes = usize::try_from(action_len).unwrap_or(usize::MAX);
        ensure_all_disjoint(&[
            (action_utf8.addr(), action_bytes),
            (out_kind.addr(), size_of::<i32>()),
        ])?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let action = unsafe { read_opt_utf8(action_utf8, action_len) }?.unwrap_or("");
        let cue = classify_action_name(action, is_tab_item != 0);
        write_out(out_kind, cue as i32)
    })
}

fn core_gate_from_v2(pod: VnInteractionGateStateV2) -> InteractionGate {
    InteractionGate {
        last_played: pod.last_played,
        has_last: pod.has_last != 0,
        last_cue_played: pod.last_cue_played,
        last_variants: pod.last_variants,
        rapid_burst_count: pod.rapid_burst_count,
    }
}

fn gate_v2_from_core(gate: &InteractionGate) -> VnInteractionGateStateV2 {
    VnInteractionGateStateV2 {
        last_played: gate.last_played,
        last_cue_played: gate.last_cue_played,
        last_variants: gate.last_variants,
        rapid_burst_count: gate.rapid_burst_count,
        has_last: u8::from(gate.has_last),
        _reserved: [0; 3],
    }
}

/// Resets an ABI 2.2 naturally aligned `VnInteractionGateStateV2` struct.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_interaction_gate_reset_v2(state: *mut VnInteractionGateStateV2) -> i32 {
    ffi_guard(|| write_out(state, gate_v2_from_core(&InteractionGate::default())))
}

/// Evaluates interaction cooldown/burst rules and updates `state`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_interaction_gate_evaluate_v2(
    state: *mut VnInteractionGateStateV2,
    req: *const VnInteractionGateEvalReq,
    out_result: *mut VnInteractionGateEvalResult,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(state)?;
        ensure_out_ptr(out_result)?;
        ensure_all_disjoint(&[
            (state.addr(), size_of::<VnInteractionGateStateV2>()),
            (req.addr(), size_of::<VnInteractionGateEvalReq>()),
            (out_result.addr(), size_of::<VnInteractionGateEvalResult>()),
        ])?;
        let r = read_req(req)?;
        let mut gate = core_gate_from_v2(read_mut(state)?);
        let dec = gate
            .evaluate(GateEvalInput {
                cue: r.cue,
                now_ms: r.now_ms,
                has_override: r.has_override != 0,
                random: r.random,
            })
            .map_err(to_status)?;
        write_out(state, gate_v2_from_core(&gate))?;
        write_out(
            out_result,
            VnInteractionGateEvalResult {
                variant: dec.variant,
                burst_count: dec.burst_count,
                allow: u8::from(dec.allow),
                _reserved: [0; 3],
            },
        )
    })
}

/// Statelessly selects the Segoe Fluent volume icon codepoint for `(scalar, muted)`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_select_mixer_icon_glyph_v2(
    req: *const VnMixerIconGlyphReq,
    out_codepoint: *mut u32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_codepoint)?;
        ensure_all_disjoint(&[
            (req.addr(), size_of::<VnMixerIconGlyphReq>()),
            (out_codepoint.addr(), size_of::<u32>()),
        ])?;
        let r = read_req(req)?;
        write_out(out_codepoint, select_icon_glyph(r.scalar, r.muted != 0))
    })
}

fn open_sessions_impl(
    all_endpoints: bool,
    out_snapshot: *mut i64,
    out_count: *mut i32,
    out_hresult: *mut i32,
) -> Result<(), VnStatus> {
    ensure_out_ptr(out_snapshot)?;
    ensure_out_ptr(out_count)?;
    ensure_out_ptr(out_hresult)?;
    ensure_all_disjoint(&[
        (out_snapshot.addr(), size_of::<i64>()),
        (out_count.addr(), size_of::<i32>()),
        (out_hresult.addr(), size_of::<i32>()),
    ])?;
    write_out(out_snapshot, 0)?;
    write_out(out_count, 0)?;
    write_out(out_hresult, 0)?;
    match sessions_open(all_endpoints) {
        Ok((id, cnt)) => {
            write_out(out_snapshot, id)?;
            write_out(out_count, i32::try_from(cnt).unwrap_or(i32::MAX))
        }
        Err((err, hr)) => {
            write_out(out_hresult, hr)?;
            Err(to_status(err))
        }
    }
}

/// Opens a session enumeration snapshot on the default render endpoint (`vn_audio_sessions_open`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_sessions_open(
    out_snapshot: *mut i64,
    out_count: *mut i32,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| open_sessions_impl(false, out_snapshot, out_count, out_hresult))
}

/// Opens a session enumeration snapshot across all active render endpoints (`vn_audio_sessions_open_all`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_sessions_open_all(
    out_snapshot: *mut i64,
    out_count: *mut i32,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| open_sessions_impl(true, out_snapshot, out_count, out_hresult))
}

/// Closes a session snapshot handle (`vn_audio_sessions_close`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_sessions_close(snapshot: i64) -> i32 {
    ffi_guard(|| {
        if sessions_close(snapshot) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Reads the `AudioSessionState` (`0/1/2`) of session `index` (`vn_audio_session_get_state`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_session_get_state(
    snapshot: i64,
    index: i32,
    out_state: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_state)?;
        let idx = usize::try_from(index).map_err(|_| VnStatus::InvalidArg)?;
        let state = session_get_state(snapshot, idx).map_err(to_status)?;
        write_out(out_state, state)
    })
}

/// Reads `(process_id, is_system_sounds)` for session `index` (`vn_audio_session_get_info`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_session_get_info(
    snapshot: i64,
    index: i32,
    out_process_id: *mut u32,
    out_is_system_sounds: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_process_id)?;
        ensure_out_u8(out_is_system_sounds)?;
        ensure_all_disjoint(&[
            (out_process_id.addr(), size_of::<u32>()),
            (out_is_system_sounds.addr(), size_of::<u8>()),
        ])?;
        let idx = usize::try_from(index).map_err(|_| VnStatus::InvalidArg)?;
        let (pid, sys) = session_get_basic_info(snapshot, idx).map_err(to_status)?;
        write_out(out_process_id, pid)?;
        write_out_bool(out_is_system_sounds, sys)
    })
}

/// Reads a session UTF-8 string (`kind = 0/1/2`) into `VnOwnedBytes` (`vn_audio_session_get_string_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_session_get_string_v2(
    snapshot: i64,
    index: i32,
    kind: i32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_utf8)?;
        write_out(out_utf8, VnOwnedBytes::empty())?;
        let idx = usize::try_from(index).map_err(|_| VnStatus::InvalidArg)?;
        let units = session_get_string(snapshot, idx, kind).map_err(to_status)?;
        let text = String::from_utf16_lossy(&units);
        let owned = VnOwnedBytes::from_string(text).map_err(to_status)?;
        write_out(out_utf8, owned)
    })
}

/// Reads the live audio peak meter (`0.0..=1.0`) for session `index` (`vn_audio_session_read_peak`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_session_read_peak(
    snapshot: i64,
    index: i32,
    out_peak: *mut f32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_peak)?;
        let idx = usize::try_from(index).map_err(|_| VnStatus::InvalidArg)?;
        match session_read_peak(snapshot, idx) {
            Ok(p) => write_out(out_peak, p),
            Err((err, _)) => Err(to_status(err)),
        }
    })
}

/// Opens an independent `ISimpleAudioVolume` handle for session `index` (`vn_audio_session_open_volume`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_session_open_volume(
    snapshot: i64,
    index: i32,
    out_volume: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_volume)?;
        write_out(out_volume, 0)?;
        let idx = usize::try_from(index).map_err(|_| VnStatus::InvalidArg)?;
        match session_open_volume(snapshot, idx) {
            Ok(h) => write_out(out_volume, h),
            Err((err, _)) => Err(to_status(err)),
        }
    })
}

/// Reads the live `AudioSessionState` from an open session volume handle (`vn_audio_volume_get_state`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_volume_get_state(volume: i64, out_state: *mut i32) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_state)?;
        match audio_volume_get_state(volume) {
            Ok(st) => write_out(out_state, st),
            Err((err, _)) => Err(to_status(err)),
        }
    })
}

/// Reads `(scalar, muted)` from an open session volume handle (`vn_audio_volume_get`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_volume_get(
    volume: i64,
    out_scalar: *mut f32,
    out_muted: *mut u8,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_scalar)?;
        ensure_out_u8(out_muted)?;
        ensure_out_ptr(out_hresult)?;
        ensure_all_disjoint(&[
            (out_scalar.addr(), size_of::<f32>()),
            (out_muted.addr(), size_of::<u8>()),
            (out_hresult.addr(), size_of::<i32>()),
        ])?;
        write_out(out_hresult, 0)?;
        match audio_volume_get(volume) {
            Ok((scalar, muted)) => {
                write_out(out_scalar, scalar)?;
                write_out_bool(out_muted, muted)
            }
            Err((err, hr)) => {
                write_out(out_hresult, hr)?;
                Err(to_status(err))
            }
        }
    })
}

/// Sets scalar volume (`0.0..=1.0`) on an open session volume handle (`vn_audio_volume_set_volume`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_volume_set_volume(
    volume: i64,
    scalar: f32,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_hresult)?;
        write_out(out_hresult, 0)?;
        if !scalar.is_finite() {
            return Err(VnStatus::InvalidArg);
        }
        match audio_volume_set_volume(volume, scalar) {
            Ok(()) => Ok(()),
            Err((err, hr)) => {
                write_out(out_hresult, hr)?;
                Err(to_status(err))
            }
        }
    })
}

/// Sets mute state on an open session volume handle (`vn_audio_volume_set_mute`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_volume_set_mute(
    volume: i64,
    muted: u8,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_hresult)?;
        write_out(out_hresult, 0)?;
        match audio_volume_set_mute(volume, muted != 0) {
            Ok(()) => Ok(()),
            Err((err, hr)) => {
                write_out(out_hresult, hr)?;
                Err(to_status(err))
            }
        }
    })
}

/// Closes an open session volume handle (`vn_audio_volume_close`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_audio_volume_close(volume: i64) -> i32 {
    ffi_guard(|| {
        if audio_volume_close(volume) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::m07::mixer::build_endpoint_id_z;

    #[test]
    fn endpoint_id_encoding_accepts_511_and_rejects_512_units() {
        let ok_511 = [b'a'; 511];
        let encoded = encode_endpoint_id(ok_511.as_ptr(), 511);
        assert!(encoded.is_ok());
        if let Ok(units) = encoded {
            assert_eq!(units.len(), 511);
            let wide_z = build_endpoint_id_z(&units);
            assert!(wide_z.is_some());
            if let Some(wide_z) = wide_z {
                assert_eq!(wide_z.len(), 512);
                assert_eq!(&wide_z[..511], &units[..]);
                assert_eq!(wide_z[511], 0);
            }
        }

        let too_long = [b'a'; 512];
        assert_eq!(
            encode_endpoint_id(too_long.as_ptr(), 512),
            Err(VnStatus::InvalidArg)
        );
    }
}
