//! Frozen legacy C++ ABI 2.1 compatibility shims directly tested by `M07_AudioDspBaselineTests.cs`.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 signatures from M07_AudioDspBaselineTests.cs validated at boundary"
)]

use std::mem::size_of;

use vnotch_core::VnCoreError;
use vnotch_core::audio::dsp::MAX_FFT_LENGTH;
use vnotch_core::audio::sfx::WAVE_FLOAT_SCRATCH_LEN;
use vnotch_core::audio::{
    BAND_COUNT, BAR_COUNT, BarFrameBuffers, BarFrameInput, ComplexF32, GateEvalInput,
    InteractionGate, MixFormat, SpectrumBandsConfig, VisualizerDspState, bar_frame,
    build_snapshot_sessions, clamp_volume_scalar, classify_action_name_u16,
    compute_display_targets, compute_hashes_u16, compute_spectrum_bands, create_wave,
    decode_sample, mix_frames_to_mono, normalize_amplitude_f32, select_icon_glyph, step_spring,
    update_spectrum_ranges,
};

use super::pods::{
    VnAudioDeviceState, VnAudioSessionState, VnInteractionGateState, VnLoopbackFormat,
    VnSpectrumComplex, VnVisualizerDspState, check_slice_ro, check_slice_rw, ensure_all_disjoint,
    ensure_out_ptr, ensure_out_u8, read_opt_u16, read_slice_strict, read_u16_strict,
    read_unaligned_req, to_status, write_out, write_out_bool, write_slice_mut_strict,
    write_u16_out, write_unaligned_out,
};
use crate::abi::{VnStatus, ffi_guard};
use crate::simd::windowed_fft_fast;
use crate::sys::m07::loopback::{
    LegacyCallbacks, LegacyDataCallback, LegacyLevelsCallback, LegacyStoppedCallback,
    get_loopback_device_id, resolve_loopback_device_id, start_loopback, stop_loopback,
};
use crate::sys::m07::mixer::{
    LegacyEndpointCallback, capture_volume_get, capture_volume_invalidate, capture_volume_set,
    enumerate_devices, is_valid_volume_source, set_default_endpoint, volume_endpoint_close,
    volume_endpoint_get, volume_endpoint_open, volume_endpoint_set_mute,
    volume_endpoint_set_volume, volume_source_create, volume_source_destroy,
};
use crate::sys::m07::mixer_sessions::{
    audio_volume_close, audio_volume_get, audio_volume_get_state, audio_volume_set_mute,
    audio_volume_set_volume, collect_raw_session_records, invalidate_session_cache,
    resolve_session_metadata, session_get_info, session_get_state, session_get_string,
    session_open_volume, session_read_peak, sessions_close, sessions_open, set_session_volume,
    toggle_session_mute,
};
use crate::sys::m07::noise::{
    LegacyFailureCallback, legacy_noise_play, legacy_noise_set_failure_callback,
    legacy_noise_set_volume, legacy_noise_stop_fade,
};
use crate::sys::m07::sfx::{
    legacy_interaction_play, legacy_interaction_stop, legacy_spotlight_is_loaded,
    legacy_spotlight_load, legacy_spotlight_play, legacy_spotlight_stop,
};

const MAX_LOOPBACK_DEV_ID_LEN: i32 = 1024;
const MAX_ENDPOINT_ID_LEN: i32 = 256;

// ---------------------------------------------------------------------------
// Conversion & Validation Helpers
// ---------------------------------------------------------------------------

fn fn_ptr_from_isize<T>(raw: isize) -> Result<T, VnStatus> {
    if raw <= 0 {
        return Err(VnStatus::InvalidArg);
    }
    let addr = usize::try_from(raw).map_err(|_| VnStatus::InvalidArg)?;
    let ptr = std::ptr::with_exposed_provenance::<()>(addr);
    // SAFETY: Caller supplies a non-zero valid function address matching `T`'s ABI;
    // size equality of function pointers and `*const ()` is guaranteed on x64/x86.
    Ok(unsafe { std::mem::transmute_copy::<*const (), T>(&ptr) })
}

fn core_dsp_from_pod(pod: VnVisualizerDspState) -> VisualizerDspState {
    VisualizerDspState {
        agc_peak: pod.agc_peak,
        prev_kick_energy: pod.prev_kick_energy,
        prev_snare_energy: pod.prev_snare_energy,
        kick_accent: pod.kick_accent,
        snare_accent: pod.snare_accent,
        prev_rms_for_beat: pod.prev_rms_for_beat,
        beat_accent: pod.beat_accent,
        role_peaks: pod.role_peaks,
        rms_sum_squares: pod.rms_sum_squares,
        rms_sample_count: pod.rms_sample_count,
    }
}

fn pod_from_core_dsp(st: VisualizerDspState) -> VnVisualizerDspState {
    VnVisualizerDspState {
        agc_peak: st.agc_peak,
        prev_kick_energy: st.prev_kick_energy,
        prev_snare_energy: st.prev_snare_energy,
        kick_accent: st.kick_accent,
        snare_accent: st.snare_accent,
        prev_rms_for_beat: st.prev_rms_for_beat,
        beat_accent: st.beat_accent,
        role_peaks: st.role_peaks,
        rms_sum_squares: st.rms_sum_squares,
        rms_sample_count: st.rms_sample_count,
    }
}

fn core_gate_from_pod(pod: VnInteractionGateState) -> InteractionGate {
    InteractionGate {
        last_played: pod.last_played,
        has_last: pod.has_last != 0,
        last_cue_played: pod.last_cue_played,
        last_variants: pod.last_variants,
        rapid_burst_count: pod.rapid_burst_count,
    }
}

fn pod_from_core_gate(gate: &InteractionGate) -> VnInteractionGateState {
    VnInteractionGateState {
        last_played: gate.last_played,
        has_last: u8::from(gate.has_last),
        last_cue_played: gate.last_cue_played,
        last_variants: gate.last_variants,
        rapid_burst_count: gate.rapid_burst_count,
    }
}

fn push_utf16_arena(arena: &mut Vec<u16>, s: &str) -> Result<(i32, i32), VnStatus> {
    let start = i32::try_from(arena.len()).map_err(|_| VnStatus::Fail)?;
    arena.extend(s.encode_utf16());
    let len = i32::try_from(arena.len())
        .map_err(|_| VnStatus::Fail)?
        .checked_sub(start)
        .ok_or(VnStatus::Fail)?;
    Ok((start, len))
}

// ---------------------------------------------------------------------------
// Visualizer DSP & Spectrum Bands (11 shims)
// ---------------------------------------------------------------------------

/// Reads and normalizes one PCM/float audio sample at `offset`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_visualizer_read_sample(
    buffer: *const u8,
    length: i32,
    offset: i32,
    is_float: u8,
    bits_per_sample: i32,
    out_sample: *mut f32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_sample)?;
        let byte_len = check_slice_ro(buffer, length)?;
        ensure_all_disjoint(&[
            (buffer.addr(), byte_len),
            (out_sample.addr(), size_of::<f32>()),
        ])?;
        let bytes = read_slice_strict(buffer, length)?;
        let off = usize::try_from(offset).map_err(|_| VnStatus::InvalidArg)?;
        let val = decode_sample(bytes, off, is_float != 0, bits_per_sample).map_err(to_status)?;
        write_out(out_sample, val)
    })
}

/// Mixes interleaved multi-channel PCM/float frames into mono `f32` samples.
#[unsafe(no_mangle)]
pub extern "system" fn vn_visualizer_mix_frames_to_mono(
    buffer: *const u8,
    length: i32,
    bytes_recorded: i32,
    channel_count: i32,
    bits_per_sample: i32,
    is_float: u8,
    out_mono: *mut f32,
    mono_cap: i32,
    out_frames_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_frames_written)?;
        let src_bytes = check_slice_ro(buffer, length)?;
        let dst_bytes = check_slice_rw(out_mono, mono_cap)?;
        ensure_all_disjoint(&[
            (buffer.addr(), src_bytes),
            (out_mono.addr(), dst_bytes),
            (out_frames_written.addr(), size_of::<i32>()),
        ])?;
        write_out(out_frames_written, 0)?;
        let recorded = usize::try_from(bytes_recorded).map_err(|_| VnStatus::InvalidArg)?;
        if recorded > src_bytes {
            return Err(VnStatus::InvalidArg);
        }
        let src = read_slice_strict(buffer, length)?;
        let dst = write_slice_mut_strict(out_mono, mono_cap)?;
        let fmt = MixFormat {
            channel_count,
            bits_per_sample,
            is_float: is_float != 0,
        };
        let written = match mix_frames_to_mono(src, recorded, fmt, dst) {
            Ok(w) => w,
            Err(VnCoreError::BufferTooSmall { required }) => {
                let req_i32 = i32::try_from(required).map_err(|_| VnStatus::InvalidArg)?;
                write_out(out_frames_written, req_i32)?;
                return Err(VnStatus::BufferTooSmall);
            }
            Err(e) => return Err(to_status(e)),
        };
        let written_i32 = i32::try_from(written).map_err(|_| VnStatus::Fail)?;
        write_out(out_frames_written, written_i32)
    })
}

/// Applies the Hamming window and executes a forward complex FFT (AVX2+FMA dispatched when available).
#[unsafe(no_mangle)]
pub extern "system" fn vn_visualizer_windowed_fft(
    samples: *const f32,
    length: i32,
    out_fft: *mut VnSpectrumComplex,
) -> i32 {
    ffi_guard(|| {
        let src_bytes = check_slice_ro(samples, length)?;
        let dst_bytes = check_slice_rw(out_fft, length)?;
        ensure_all_disjoint(&[(samples.addr(), src_bytes), (out_fft.addr(), dst_bytes)])?;
        let src = read_slice_strict(samples, length)?;
        let dst = write_slice_mut_strict(out_fft, length)?;
        let n = src.len();
        if n > MAX_FFT_LENGTH {
            return Err(VnStatus::InvalidArg);
        }
        let mut scratch = vec![ComplexF32::default(); n];
        windowed_fft_fast(src, &mut scratch).map_err(to_status)?;
        for (out, &bin) in dst.iter_mut().zip(&scratch) {
            *out = VnSpectrumComplex { x: bin.x, y: bin.y };
        }
        Ok(())
    })
}

/// Resets persistent `VisualizerDspState` AGC/beat fields.
#[unsafe(no_mangle)]
pub extern "system" fn vn_visualizer_dsp_reset(out_state: *mut VnVisualizerDspState) -> i32 {
    ffi_guard(|| {
        let mut st = VisualizerDspState::default();
        st.reset();
        write_unaligned_out(out_state, pod_from_core_dsp(st))
    })
}

/// Normalizes linear RMS amplitude into perceptual `[0.0, 1.0]` dB scale.
#[unsafe(no_mangle)]
pub extern "system" fn vn_visualizer_normalize_amplitude(
    amplitude: f64,
    out_normalized: *mut f32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_normalized)?;
        write_out(out_normalized, normalize_amplitude_f32(amplitude))
    })
}

/// Shapes 11 spectrum band energies into 5 target bar heights `[0.0, 1.0]`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_visualizer_compute_display_targets(
    energies: *const f64,
    energy_count: i32,
    rms_normalized: f32,
    io_state: *mut VnVisualizerDspState,
    out_targets: *mut f32,
) -> i32 {
    ffi_guard(|| {
        let bar_cnt = i32::try_from(BAR_COUNT).unwrap_or(5);
        let in_bytes = check_slice_ro(energies, energy_count)?;
        let out_bytes = check_slice_rw(out_targets, bar_cnt)?;
        ensure_all_disjoint(&[
            (energies.addr(), in_bytes),
            (io_state.addr(), size_of::<VnVisualizerDspState>()),
            (out_targets.addr(), out_bytes),
        ])?;
        let band_slice = read_slice_strict(energies, energy_count)?;
        let bands: &[f64; BAND_COUNT] = band_slice.try_into().map_err(|_| VnStatus::InvalidArg)?;
        let out_slice = write_slice_mut_strict(out_targets, bar_cnt)?;
        let out_arr: &mut [f32; BAR_COUNT] =
            out_slice.try_into().map_err(|_| VnStatus::InvalidArg)?;
        let mut state = core_dsp_from_pod(read_unaligned_req(io_state)?);
        compute_display_targets(bands, rms_normalized, &mut state, out_arr).map_err(to_status)?;
        write_unaligned_out(io_state, pod_from_core_dsp(state))
    })
}

/// Computes deterministic per-bar `no_audio_hash` and `floor_hash` seeds from UTF-16 `sid`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_visualizer_compute_hashes(
    sid: *const u16,
    sid_len: i32,
    out_no_audio_hash: *mut u32,
    out_floor_hash: *mut u32,
) -> i32 {
    ffi_guard(|| {
        let bar_cnt = i32::try_from(BAR_COUNT).unwrap_or(5);
        let sid_units = read_opt_u16(sid, sid_len)?.unwrap_or(&[]);
        let na_bytes = check_slice_rw(out_no_audio_hash, bar_cnt)?;
        let fl_bytes = check_slice_rw(out_floor_hash, bar_cnt)?;
        ensure_all_disjoint(&[
            (sid.addr(), std::mem::size_of_val(sid_units)),
            (out_no_audio_hash.addr(), na_bytes),
            (out_floor_hash.addr(), fl_bytes),
        ])?;
        let no_audio_slice = write_slice_mut_strict(out_no_audio_hash, bar_cnt)?;
        let floor_slice = write_slice_mut_strict(out_floor_hash, bar_cnt)?;
        let no_audio: &mut [u32; BAR_COUNT] = no_audio_slice
            .try_into()
            .map_err(|_| VnStatus::InvalidArg)?;
        let floor: &mut [u32; BAR_COUNT] =
            floor_slice.try_into().map_err(|_| VnStatus::InvalidArg)?;
        compute_hashes_u16(sid_units, no_audio, floor);
        Ok(())
    })
}

/// Advances a critically damped scalar spring (`kFrequency = 24.0`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_visualizer_step_spring(
    io_value: *mut f64,
    io_velocity: *mut f64,
    target: f64,
    dt: f64,
) -> i32 {
    ffi_guard(|| {
        if !target.is_finite() || !dt.is_finite() || dt < 0.0 {
            return Err(VnStatus::InvalidArg);
        }
        ensure_all_disjoint(&[
            (io_value.addr(), size_of::<f64>()),
            (io_velocity.addr(), size_of::<f64>()),
        ])?;
        let mut val = super::pods::read_mut(io_value)?;
        let mut vel = super::pods::read_mut(io_velocity)?;
        step_spring(&mut val, &mut vel, target, dt);
        write_out(io_value, val)?;
        write_out(io_velocity, vel)
    })
}

/// Executes one bar height/opacity/smoothing frame step.
#[unsafe(no_mangle)]
pub extern "system" fn vn_visualizer_bar_frame(
    state: i32,
    dt: f64,
    total_sec: f64,
    fresh: u8,
    beat: f64,
    levels: *const f32,
    no_audio: *const u32,
    floor: *const u32,
    opacity: *mut f64,
    heights: *mut f64,
    smoothed: *mut f64,
    sorted: *mut f64,
    draw: *mut f64,
    settled: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if !dt.is_finite() || !total_sec.is_finite() || !beat.is_finite() {
            return Err(VnStatus::InvalidArg);
        }
        validate_and_step_bar_frame(
            (state, dt, total_sec, fresh != 0, beat),
            (levels, no_audio, floor),
            (opacity, heights, smoothed, sorted, draw, settled),
        )
    })
}

fn validate_and_step_bar_frame(
    meta: (i32, f64, f64, bool, f64),
    in_ptrs: (*const f32, *const u32, *const u32),
    out_ptrs: (*mut f64, *mut f64, *mut f64, *mut f64, *mut f64, *mut u8),
) -> Result<(), VnStatus> {
    let (levels, no_audio, floor) = in_ptrs;
    let (opacity, heights, smoothed, sorted, draw, settled) = out_ptrs;
    let bar_cnt = i32::try_from(BAR_COUNT).unwrap_or(5);
    ensure_out_ptr(opacity)?;
    ensure_out_u8(settled)?;
    ensure_all_disjoint(&[
        (levels.addr(), check_slice_ro(levels, bar_cnt)?),
        (no_audio.addr(), check_slice_ro(no_audio, bar_cnt)?),
        (floor.addr(), check_slice_ro(floor, bar_cnt)?),
        (opacity.addr(), size_of::<f64>()),
        (heights.addr(), check_slice_rw(heights, bar_cnt)?),
        (smoothed.addr(), check_slice_rw(smoothed, bar_cnt)?),
        (sorted.addr(), check_slice_rw(sorted, bar_cnt)?),
        (draw.addr(), check_slice_rw(draw, bar_cnt)?),
        (settled.addr(), size_of::<u8>()),
    ])?;
    let (lvl_s, na_s, fl_s) = (
        read_slice_strict(levels, bar_cnt)?,
        read_slice_strict(no_audio, bar_cnt)?,
        read_slice_strict(floor, bar_cnt)?,
    );
    let bufs = [
        write_slice_mut_strict(heights, bar_cnt)?,
        write_slice_mut_strict(smoothed, bar_cnt)?,
        write_slice_mut_strict(sorted, bar_cnt)?,
        write_slice_mut_strict(draw, bar_cnt)?,
    ];
    step_validated_bar_frame(meta, (lvl_s, na_s, fl_s), opacity, settled, bufs)
}

fn step_validated_bar_frame(
    meta: (i32, f64, f64, bool, f64),
    ins: (&[f32], &[u32], &[u32]),
    opacity: *mut f64,
    settled: *mut u8,
    bufs: [&mut [f64]; 4],
) -> Result<(), VnStatus> {
    let (state, dt, total_sec, has_fresh_audio, beat_accent) = meta;
    let (lvl_s, na_s, fl_s) = ins;
    let mut op_val = super::pods::read_mut(opacity)?;
    let input = BarFrameInput {
        state,
        dt,
        total_sec,
        has_fresh_audio,
        beat_accent,
        levels: lvl_s.try_into().map_err(|_| VnStatus::InvalidArg)?,
        no_audio_hash: na_s.try_into().map_err(|_| VnStatus::InvalidArg)?,
        floor_hash: fl_s.try_into().map_err(|_| VnStatus::InvalidArg)?,
    };
    let is_settled = step_bar_frame_buffers(&input, &mut op_val, bufs)?;
    write_out(opacity, op_val)?;
    write_out_bool(settled, is_settled)
}

fn step_bar_frame_buffers(
    input: &BarFrameInput<'_>,
    opacity: &mut f64,
    bufs: [&mut [f64]; 4],
) -> Result<bool, VnStatus> {
    let [h, smooth, sorted, draw] = bufs;
    let mut buffers = BarFrameBuffers {
        current_opacity: opacity,
        current_heights: h.try_into().map_err(|_| VnStatus::InvalidArg)?,
        smoothed_heights: smooth.try_into().map_err(|_| VnStatus::InvalidArg)?,
        sorted_heights: sorted.try_into().map_err(|_| VnStatus::InvalidArg)?,
        draw_heights: draw.try_into().map_err(|_| VnStatus::InvalidArg)?,
    };
    Ok(bar_frame(input, &mut buffers))
}

/// Updates FFT bin ranges for the 11 visualizer bands.
#[unsafe(no_mangle)]
pub extern "system" fn vn_visualizer_spectrum_update_ranges(
    sample_rate: i32,
    fft_length: i32,
    powers_length: i32,
    out_starts: *mut i32,
    out_ends: *mut i32,
    out_last_bin: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let band_cnt = i32::try_from(BAND_COUNT).unwrap_or(11);
        ensure_out_ptr(out_last_bin)?;
        ensure_all_disjoint(&[
            (out_starts.addr(), check_slice_rw(out_starts, band_cnt)?),
            (out_ends.addr(), check_slice_rw(out_ends, band_cnt)?),
            (out_last_bin.addr(), size_of::<i32>()),
        ])?;
        let starts = write_slice_mut_strict(out_starts, band_cnt)?;
        let ends = write_slice_mut_strict(out_ends, band_cnt)?;
        let ranges =
            update_spectrum_ranges(sample_rate, fft_length, powers_length).map_err(to_status)?;
        starts.copy_from_slice(&ranges.starts);
        ends.copy_from_slice(&ranges.ends);
        write_out(out_last_bin, ranges.last_bin)
    })
}

fn compute_bands_from_fft(
    fft_slice: &[VnSpectrumComplex],
    cfg: &SpectrumBandsConfig<'_>,
    scratch: &mut [f64],
    out_arr: &mut [f64; BAND_COUNT],
) -> Result<(), VnStatus> {
    let n = fft_slice.len();
    if n > MAX_FFT_LENGTH {
        return Err(VnStatus::InvalidArg);
    }
    let mut complex_tmp = vec![ComplexF32::default(); n];
    for (dst, src) in complex_tmp.iter_mut().zip(fft_slice) {
        *dst = ComplexF32 { x: src.x, y: src.y };
    }
    compute_spectrum_bands(&complex_tmp, cfg, scratch, out_arr).map_err(to_status)
}

/// Computes the 11 spectrum band RMS energies from FFT bins.
#[unsafe(no_mangle)]
pub extern "system" fn vn_visualizer_spectrum_compute(
    fft: *const VnSpectrumComplex,
    fft_length: i32,
    starts: *const i32,
    ends: *const i32,
    last_bin: i32,
    power_scale: f64,
    powers_scratch: *mut f64,
    out_energies: *mut f64,
) -> i32 {
    ffi_guard(|| {
        let band_cnt = i32::try_from(BAND_COUNT).unwrap_or(11);
        let scratch_len = last_bin.checked_add(1).ok_or(VnStatus::InvalidArg)?;
        ensure_all_disjoint(&[
            (fft.addr(), check_slice_ro(fft, fft_length)?),
            (starts.addr(), check_slice_ro(starts, band_cnt)?),
            (ends.addr(), check_slice_ro(ends, band_cnt)?),
            (
                powers_scratch.addr(),
                check_slice_rw(powers_scratch, scratch_len)?,
            ),
            (out_energies.addr(), check_slice_rw(out_energies, band_cnt)?),
        ])?;
        let fft_slice = read_slice_strict(fft, fft_length)?;
        let starts_s = read_slice_strict(starts, band_cnt)?;
        let ends_s = read_slice_strict(ends, band_cnt)?;
        let scratch_s = write_slice_mut_strict(powers_scratch, scratch_len)?;
        let out_s = write_slice_mut_strict(out_energies, band_cnt)?;
        let cfg = SpectrumBandsConfig {
            starts: starts_s.try_into().map_err(|_| VnStatus::InvalidArg)?,
            ends: ends_s.try_into().map_err(|_| VnStatus::InvalidArg)?,
            last_bin,
            power_scale,
        };
        let out_arr: &mut [f64; BAND_COUNT] = out_s.try_into().map_err(|_| VnStatus::InvalidArg)?;
        compute_bands_from_fft(fft_slice, &cfg, scratch_s, out_arr)
    })
}

// ---------------------------------------------------------------------------
// Interaction Sounds, Spotlight SFX & Noise Player (14 shims)
// ---------------------------------------------------------------------------

/// Synthesizes a 44-byte RIFF/PCM WAV buffer for `(cue, variant)`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_interaction_sounds_create_wave(
    cue: i32,
    variant: i32,
    out_buf: *mut u8,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_len)?;
        write_out(out_len, 0)?;
        if out_cap < 0 || (out_buf.is_null() && out_cap > 0) {
            return Err(VnStatus::InvalidArg);
        }
        let mut scratch = vec![0.0_f64; WAVE_FLOAT_SCRATCH_LEN];
        let scratch_arr: &mut [f64; WAVE_FLOAT_SCRATCH_LEN] = scratch
            .as_mut_slice()
            .try_into()
            .map_err(|_| VnStatus::Fail)?;
        let cap = usize::try_from(out_cap).map_err(|_| VnStatus::InvalidArg)?;
        ensure_all_disjoint(&[(out_buf.addr(), cap), (out_len.addr(), size_of::<i32>())])?;
        let dst = if out_buf.is_null() {
            &mut []
        } else {
            write_slice_mut_strict(out_buf, out_cap)?
        };
        match create_wave(cue, variant, dst, scratch_arr) {
            Ok(written) => write_out(out_len, i32::try_from(written).map_err(|_| VnStatus::Fail)?),
            Err(VnCoreError::BufferTooSmall { required }) => {
                write_out(
                    out_len,
                    i32::try_from(required).map_err(|_| VnStatus::Fail)?,
                )?;
                Err(VnStatus::BufferTooSmall)
            }
            Err(e) => Err(to_status(e)),
        }
    })
}

/// Classifies an action control name UTF-16 slice into an `InteractionCue` index.
#[unsafe(no_mangle)]
pub extern "system" fn vn_interaction_sounds_classify_action(
    name_ptr: *const u16,
    name_len: i32,
    is_tab_item: u8,
    out_cue: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_cue)?;
        let units = read_opt_u16(name_ptr, name_len)?.unwrap_or(&[]);
        ensure_all_disjoint(&[
            (name_ptr.addr(), std::mem::size_of_val(units)),
            (out_cue.addr(), size_of::<i32>()),
        ])?;
        let cue = classify_action_name_u16(units, is_tab_item != 0);
        write_out(out_cue, cue as i32)
    })
}

/// Resets an `InteractionGate` cooldown state struct.
#[unsafe(no_mangle)]
pub extern "system" fn vn_interaction_gate_reset(state: *mut VnInteractionGateState) -> i32 {
    ffi_guard(|| write_unaligned_out(state, pod_from_core_gate(&InteractionGate::default())))
}

/// Evaluates interaction cooldown/burst rules and updates `state`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_interaction_gate_evaluate(
    state: *mut VnInteractionGateState,
    cue: i32,
    now_ms: i64,
    has_override: u8,
    random: u32,
    out_allow: *mut u8,
    out_variant: *mut i32,
    out_burst_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_allow)?;
        ensure_out_ptr(out_variant)?;
        ensure_out_ptr(out_burst_count)?;
        ensure_all_disjoint(&[
            (state.addr(), size_of::<VnInteractionGateState>()),
            (out_allow.addr(), size_of::<u8>()),
            (out_variant.addr(), size_of::<i32>()),
            (out_burst_count.addr(), size_of::<i32>()),
        ])?;
        let mut gate = core_gate_from_pod(read_unaligned_req(state)?);
        let dec = gate
            .evaluate(GateEvalInput {
                cue,
                now_ms,
                has_override: has_override != 0,
                random,
            })
            .map_err(to_status)?;
        write_unaligned_out(state, pod_from_core_gate(&gate))?;
        write_out_bool(out_allow, dec.allow)?;
        write_out(out_variant, dec.variant)?;
        write_out(out_burst_count, dec.burst_count)
    })
}

/// Plays a legacy interaction sound cue synchronously via `WinMM`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_interaction_play(
    cue: i32,
    variant: i32,
    volume: f32,
    burst_count: i32,
) -> i32 {
    ffi_guard(|| {
        if !(0..10).contains(&cue)
            || !(0..6).contains(&variant)
            || burst_count < 0
            || !volume.is_finite()
        {
            return Err(VnStatus::InvalidArg);
        }
        legacy_interaction_play(cue, volume, 0, u32::try_from(variant).unwrap_or(0))
            .map_err(to_status)
    })
}

/// Stops legacy interaction playback.
#[unsafe(no_mangle)]
pub extern "system" fn vn_interaction_stop() -> i32 {
    ffi_guard(|| {
        legacy_interaction_stop();
        Ok(())
    })
}

/// Loads and softens a Spotlight audio asset from a UTF-16 path.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_sfx_load(
    path: *const u16,
    path_length: i32,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_hresult)?;
        write_out(out_hresult, 0)?;
        let units = read_u16_strict(path, path_length)?;
        if units.is_empty() {
            return Err(VnStatus::InvalidArg);
        }
        ensure_all_disjoint(&[
            (path.addr(), std::mem::size_of_val(units)),
            (out_hresult.addr(), size_of::<i32>()),
        ])?;
        let mut z = Vec::with_capacity(units.len() + 1);
        z.extend_from_slice(units);
        z.push(0);
        match legacy_spotlight_load(&z) {
            Ok(()) => Ok(()),
            Err(hr) => {
                write_out(out_hresult, hr)?;
                Err(VnStatus::Fail)
            }
        }
    })
}

/// Plays the preloaded Spotlight SFX via `WinMM`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_sfx_play(volume: f32) -> i32 {
    ffi_guard(|| {
        if !volume.is_finite() {
            return Err(VnStatus::InvalidArg);
        }
        legacy_spotlight_play(volume).map_err(to_status)
    })
}

/// Stops Spotlight SFX playback.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_sfx_stop() -> i32 {
    ffi_guard(|| {
        legacy_spotlight_stop();
        Ok(())
    })
}

/// Reports whether a Spotlight SFX asset is loaded (`0`/`1`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_sfx_is_loaded(out_loaded: *mut u8) -> i32 {
    ffi_guard(|| write_out_bool(out_loaded, legacy_spotlight_is_loaded()))
}

/// Starts legacy procedural white-noise playback (`kind = 0..=7`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_noise_play(kind: i32, volume: f32) -> i32 {
    ffi_guard(|| {
        if !volume.is_finite() {
            return Err(VnStatus::InvalidArg);
        }
        legacy_noise_play(kind, volume).map_err(to_status)
    })
}

/// Updates legacy procedural white-noise volume.
#[unsafe(no_mangle)]
pub extern "system" fn vn_noise_set_volume(volume: f32) -> i32 {
    ffi_guard(|| {
        if !volume.is_finite() {
            return Err(VnStatus::InvalidArg);
        }
        legacy_noise_set_volume(volume);
        Ok(())
    })
}

/// Fades out and stops legacy procedural white-noise playback over `seconds`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_noise_stop_fade(seconds: f32) -> i32 {
    ffi_guard(|| {
        if !seconds.is_finite() {
            return Err(VnStatus::InvalidArg);
        }
        legacy_noise_stop_fade(seconds);
        Ok(())
    })
}

/// Registers (or clears when `callback == 0`) the legacy noise playback failure callback.
#[unsafe(no_mangle)]
pub extern "system" fn vn_noise_set_failure_callback(callback: isize) -> i32 {
    ffi_guard(|| {
        let cb = if callback == 0 {
            None
        } else {
            Some(fn_ptr_from_isize::<LegacyFailureCallback>(callback)?)
        };
        legacy_noise_set_failure_callback(cb);
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Audio Mixer, Devices, Sessions, Volume & Loopback (37 shims)
// ---------------------------------------------------------------------------

/// Selects the Segoe Fluent icon glyph codepoint for `(volume, muted)`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_audio_mixer_select_icon_glyph(
    volume: f32,
    muted: u8,
    out_codepoint: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_codepoint)?;
        let cp = select_icon_glyph(volume, muted != 0);
        write_out(out_codepoint, i32::try_from(cp).unwrap_or(0))
    })
}

/// Clamps `volume` into `[0.0, 1.0]` (`NaN`/`±Inf` map to `0.0`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_volume_service_clamp_scalar(volume: f32, out_clamped: *mut f32) -> i32 {
    ffi_guard(|| write_out(out_clamped, clamp_volume_scalar(volume)))
}

/// Creates a legacy `CoreAudio` endpoint notification source with callback.
#[unsafe(no_mangle)]
pub extern "system" fn vn_volume_source_create(
    callback: isize,
    context: i64,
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
        let cb = fn_ptr_from_isize::<LegacyEndpointCallback>(callback)?;
        match volume_source_create(false, None, Some((cb, context))) {
            Ok(h) => write_out(out_handle, h),
            Err((err, hr)) => {
                write_out(out_hresult, hr)?;
                Err(to_status(err))
            }
        }
    })
}

/// Destroys a legacy `vn_volume_source_create` handle.
#[unsafe(no_mangle)]
pub extern "system" fn vn_volume_source_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if volume_source_destroy(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Opens a default render endpoint volume handle associated with `source_handle` (or standalone `0`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_volume_endpoint_open(
    source_handle: i64,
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
        if source_handle != 0 && !is_valid_volume_source(source_handle) {
            return Err(VnStatus::InvalidArg);
        }
        match volume_endpoint_open() {
            Ok(h) => write_out(out_handle, h),
            Err((err, hr)) => {
                write_out(out_hresult, hr)?;
                Err(to_status(err))
            }
        }
    })
}

/// Closes an open endpoint volume handle.
#[unsafe(no_mangle)]
pub extern "system" fn vn_volume_endpoint_close(handle: i64) -> i32 {
    ffi_guard(|| {
        if volume_endpoint_close(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Reads scalar volume & mute state from an endpoint volume handle.
#[unsafe(no_mangle)]
pub extern "system" fn vn_volume_endpoint_get(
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
        write_out(out_hresult, 0)?;
        match volume_endpoint_get(handle) {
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

/// Sets scalar volume (`0.0..=1.0`) on an endpoint volume handle.
#[unsafe(no_mangle)]
pub extern "system" fn vn_volume_endpoint_set_volume(
    handle: i64,
    scalar: f32,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_hresult)?;
        write_out(out_hresult, 0)?;
        if !scalar.is_finite() {
            return Err(VnStatus::InvalidArg);
        }
        match volume_endpoint_set_volume(handle, scalar) {
            Ok(()) => Ok(()),
            Err((err, hr)) => {
                write_out(out_hresult, hr)?;
                Err(to_status(err))
            }
        }
    })
}

/// Sets mute state on an endpoint volume handle.
#[unsafe(no_mangle)]
pub extern "system" fn vn_volume_endpoint_set_mute(
    handle: i64,
    muted: u8,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_hresult)?;
        write_out(out_hresult, 0)?;
        match volume_endpoint_set_mute(handle, muted != 0) {
            Ok(()) => Ok(()),
            Err((err, hr)) => {
                write_out(out_hresult, hr)?;
                Err(to_status(err))
            }
        }
    })
}

/// Reads default capture endpoint scalar volume.
#[unsafe(no_mangle)]
pub extern "system" fn vn_audio_capture_volume_get(out_scalar: *mut f32) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_scalar)?;
        let scalar = capture_volume_get().map_err(|_| VnStatus::Fail)?;
        write_out(out_scalar, scalar)
    })
}

/// Sets default capture endpoint scalar volume (`0.0..=1.0`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_audio_capture_volume_set(scalar: f32) -> i32 {
    ffi_guard(|| {
        if !scalar.is_finite() {
            return Err(VnStatus::InvalidArg);
        }
        capture_volume_set(scalar).map_err(|_| VnStatus::Fail)
    })
}

/// Invalidates the cached capture `IAudioEndpointVolume`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_audio_capture_invalidate() -> i32 {
    ffi_guard(|| {
        capture_volume_invalidate();
        Ok(())
    })
}

fn pack_devices_batch(flow: i32) -> Result<(Vec<VnAudioDeviceState>, Vec<u16>), (VnStatus, i32)> {
    let devices = enumerate_devices(flow).map_err(|hr| (VnStatus::Fail, hr))?;
    let mut arena = Vec::new();
    let mut rows = Vec::with_capacity(devices.len());
    for d in &devices {
        let (id_offset, id_length) = push_utf16_arena(&mut arena, &d.id).map_err(|s| (s, 0))?;
        let (name_offset, name_length) =
            push_utf16_arena(&mut arena, &d.friendly_name).map_err(|s| (s, 0))?;
        rows.push(VnAudioDeviceState {
            id_offset,
            id_length,
            name_offset,
            name_length,
            is_default: u8::from(d.is_default),
        });
    }
    Ok((rows, arena))
}

fn write_packed_batch<T>(
    rows: Vec<T>,
    arena: &[u16],
    output: *mut T,
    capacity: i32,
    text: *mut u16,
    text_capacity: i32,
    count_out: *mut i32,
    text_len_out: *mut i32,
) -> Result<(), VnStatus> {
    let needed_rows = i32::try_from(rows.len()).map_err(|_| VnStatus::Fail)?;
    let needed_chars = i32::try_from(arena.len()).map_err(|_| VnStatus::Fail)?;
    write_out(count_out, needed_rows)?;
    write_out(text_len_out, needed_chars)?;
    if capacity < needed_rows || text_capacity < needed_chars {
        return Err(VnStatus::BufferTooSmall);
    }
    for (idx, row) in rows.into_iter().enumerate() {
        // SAFETY: `output` checked non-null and `capacity >= rows.len()`.
        write_unaligned_out(unsafe { output.add(idx) }, row)?;
    }
    if !arena.is_empty() {
        let dst = write_slice_mut_strict(text, text_capacity)?;
        dst[..arena.len()].copy_from_slice(arena);
    }
    Ok(())
}

fn prepare_batch_outs<T>(
    output: *mut T,
    capacity: i32,
    text: *mut u16,
    text_capacity: i32,
    count: *mut i32,
    text_length: *mut i32,
    hresult: *mut i32,
) -> Result<(), VnStatus> {
    ensure_out_ptr(count)?;
    ensure_out_ptr(text_length)?;
    ensure_out_ptr(hresult)?;
    write_out(count, 0)?;
    write_out(text_length, 0)?;
    write_out(hresult, 0)?;
    if capacity < 0
        || text_capacity < 0
        || (output.is_null() && capacity > 0)
        || (text.is_null() && text_capacity > 0)
        || (!text.is_null() && !text.is_aligned())
    {
        return Err(VnStatus::InvalidArg);
    }
    ensure_all_disjoint(&[
        (
            output.addr(),
            usize::try_from(capacity).unwrap_or(0) * size_of::<T>(),
        ),
        (
            text.addr(),
            usize::try_from(text_capacity).unwrap_or(0) * size_of::<u16>(),
        ),
        (count.addr(), size_of::<i32>()),
        (text_length.addr(), size_of::<i32>()),
        (hresult.addr(), size_of::<i32>()),
    ])
}

/// Batch-enumerates active `CoreAudio` endpoints into caller-owned `output` + UTF-16 `text`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_audio_enumerate_devices_batch(
    flow: i32,
    output: *mut VnAudioDeviceState,
    capacity: i32,
    text: *mut u16,
    text_capacity: i32,
    count: *mut i32,
    text_length: *mut i32,
    hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        prepare_batch_outs(
            output,
            capacity,
            text,
            text_capacity,
            count,
            text_length,
            hresult,
        )?;
        if flow != 0 && flow != 1 {
            return Err(VnStatus::InvalidArg);
        }
        let (rows, arena) = match pack_devices_batch(flow) {
            Ok(v) => v,
            Err((st, hr)) => {
                write_out(hresult, hr)?;
                return Err(st);
            }
        };
        write_packed_batch(
            rows,
            &arena,
            output,
            capacity,
            text,
            text_capacity,
            count,
            text_length,
        )
    })
}

/// Sets default `CoreAudio` endpoint across Console, Multimedia, and Communications roles.
#[unsafe(no_mangle)]
pub extern "system" fn vn_audio_set_default_endpoint(
    device_id: *const u16,
    device_id_length: i32,
    out_console_hr: *mut i32,
    out_multimedia_hr: *mut i32,
    out_communications_hr: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_console_hr)?;
        ensure_out_ptr(out_multimedia_hr)?;
        ensure_out_ptr(out_communications_hr)?;
        ensure_all_disjoint(&[
            (out_console_hr.addr(), size_of::<i32>()),
            (out_multimedia_hr.addr(), size_of::<i32>()),
            (out_communications_hr.addr(), size_of::<i32>()),
        ])?;
        let units = read_u16_strict(device_id, device_id_length)?;
        if units.is_empty() || units.len() > usize::try_from(MAX_ENDPOINT_ID_LEN).unwrap_or(256) {
            return Err(VnStatus::InvalidArg);
        }
        ensure_all_disjoint(&[
            (device_id.addr(), std::mem::size_of_val(units)),
            (out_console_hr.addr(), size_of::<i32>()),
            (out_multimedia_hr.addr(), size_of::<i32>()),
            (out_communications_hr.addr(), size_of::<i32>()),
        ])?;
        let mut z = Vec::with_capacity(units.len() + 1);
        z.extend_from_slice(units);
        z.push(0);
        let (c_hr, m_hr, comm_hr) = set_default_endpoint(&z);
        write_out(out_console_hr, c_hr)?;
        write_out(out_multimedia_hr, m_hr)?;
        write_out(out_communications_hr, comm_hr)?;
        if c_hr < 0 || m_hr < 0 || comm_hr < 0 {
            Err(VnStatus::Fail)
        } else {
            Ok(())
        }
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

/// Opens a session enumeration snapshot on the default render endpoint.
#[unsafe(no_mangle)]
pub extern "system" fn vn_audio_sessions_open(
    out_snapshot: *mut i64,
    out_count: *mut i32,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| open_sessions_impl(false, out_snapshot, out_count, out_hresult))
}

/// Opens a session enumeration snapshot across all active render endpoints.
#[unsafe(no_mangle)]
pub extern "system" fn vn_audio_sessions_open_all(
    out_snapshot: *mut i64,
    out_count: *mut i32,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| open_sessions_impl(true, out_snapshot, out_count, out_hresult))
}

/// Closes a session snapshot handle.
#[unsafe(no_mangle)]
pub extern "system" fn vn_audio_sessions_close(snapshot: i64) -> i32 {
    ffi_guard(|| {
        if sessions_close(snapshot) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Reads the `AudioSessionState` (`0/1/2`) of session `index`.
#[unsafe(no_mangle)]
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

/// Reads `(process_id, is_system_sounds)` for session `index`.
#[unsafe(no_mangle)]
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
        match session_get_info(snapshot, idx) {
            Ok((pid, _, _, sys)) => {
                write_out(out_process_id, pid)?;
                write_out_bool(out_is_system_sounds, sys)
            }
            Err((err, _)) => Err(to_status(err)),
        }
    })
}

/// Copies a session UTF-16 string (`kind = 0/1/2`) into caller `buffer`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_audio_session_get_string(
    snapshot: i64,
    index: i32,
    kind: i32,
    buffer: *mut u16,
    capacity: i32,
    out_length: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_length)?;
        let idx = usize::try_from(index).map_err(|_| VnStatus::InvalidArg)?;
        let units = session_get_string(snapshot, idx, kind).map_err(to_status)?;
        write_u16_out(buffer, capacity, out_length, &units)
    })
}

/// Reads the live audio peak meter (`0.0..=1.0`) for session `index`.
#[unsafe(no_mangle)]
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

/// Opens an independent `ISimpleAudioVolume` handle for session `index`.
#[unsafe(no_mangle)]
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

/// Reads the live `AudioSessionState` from an open session volume handle.
#[unsafe(no_mangle)]
pub extern "system" fn vn_audio_volume_get_state(volume: i64, out_state: *mut i32) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_state)?;
        match audio_volume_get_state(volume) {
            Ok(st) => write_out(out_state, st),
            Err((err, _)) => Err(to_status(err)),
        }
    })
}

/// Reads `(scalar, muted)` from an open session volume handle.
#[unsafe(no_mangle)]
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

/// Sets scalar volume (`0.0..=1.0`) on an open session volume handle.
#[unsafe(no_mangle)]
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

/// Sets mute state on an open session volume handle.
#[unsafe(no_mangle)]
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

/// Closes an open session volume handle.
#[unsafe(no_mangle)]
pub extern "system" fn vn_audio_volume_close(volume: i64) -> i32 {
    ffi_guard(|| {
        if audio_volume_close(volume) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Sets scalar volume for `process_id` (`0` = system sounds).
#[unsafe(no_mangle)]
pub extern "system" fn vn_audio_set_session_volume(
    process_id: u32,
    scalar: f32,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_hresult)?;
        if !scalar.is_finite() {
            return Err(VnStatus::InvalidArg);
        }
        let hr = set_session_volume(process_id, scalar);
        write_out(out_hresult, hr)?;
        if hr < 0 { Err(VnStatus::Fail) } else { Ok(()) }
    })
}

/// Toggles mute state for `process_id`, writing `*out_muted`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_audio_toggle_session_mute(process_id: u32, out_muted: *mut u8) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_muted)?;
        let (muted, hr) = toggle_session_mute(process_id);
        if hr < 0 {
            return Err(VnStatus::Fail);
        }
        write_out_bool(out_muted, muted)
    })
}

/// Invalidates cached session `ISimpleAudioVolume` and process metadata cache.
#[unsafe(no_mangle)]
pub extern "system" fn vn_audio_invalidate_session_cache() -> i32 {
    ffi_guard(|| {
        invalidate_session_cache();
        Ok(())
    })
}

fn pack_single_metadata(
    pid: u32,
    raw_str: &str,
) -> Result<(VnAudioSessionState, Vec<u16>), VnStatus> {
    let meta = resolve_session_metadata(pid, raw_str, raw_str);
    let mut arena = Vec::new();
    let (name_offset, name_length) = push_utf16_arena(&mut arena, &meta.display_name)?;
    let (path_offset, path_length) =
        push_utf16_arena(&mut arena, meta.exe_path.as_deref().unwrap_or(""))?;
    let row = VnAudioSessionState {
        process_id: pid,
        volume: 0.0,
        muted: 0,
        system_sounds: 0,
        name_offset,
        name_length,
        path_offset,
        path_length,
        raw_offset: 0,
        raw_length: 0,
    };
    Ok((row, arena))
}

/// Resolves display name & exe path for `pid` into packed `output` + UTF-16 `text`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_audio_resolve_session_metadata(
    pid: u32,
    raw: *const u16,
    raw_length: i32,
    output: *mut VnAudioSessionState,
    text: *mut u16,
    capacity: i32,
    required: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(required)?;
        if output.is_null()
            || capacity < 0
            || (text.is_null() && capacity > 0)
            || (!text.is_null() && !text.is_aligned())
        {
            return Err(VnStatus::InvalidArg);
        }
        let raw_units = read_opt_u16(raw, raw_length)?.unwrap_or(&[]);
        ensure_all_disjoint(&[
            (raw.addr(), std::mem::size_of_val(raw_units)),
            (output.addr(), size_of::<VnAudioSessionState>()),
            (
                text.addr(),
                usize::try_from(capacity).unwrap_or(0) * size_of::<u16>(),
            ),
            (required.addr(), size_of::<i32>()),
        ])?;
        let raw_str = String::from_utf16_lossy(raw_units);
        let (row, arena) = pack_single_metadata(pid, &raw_str)?;
        let needed = i32::try_from(arena.len()).map_err(|_| VnStatus::Fail)?;
        write_out(required, needed)?;
        if capacity < needed {
            return Err(VnStatus::BufferTooSmall);
        }
        if !arena.is_empty() {
            let dst = write_slice_mut_strict(text, capacity)?;
            dst[..arena.len()].copy_from_slice(&arena);
        }
        write_unaligned_out(output, row)
    })
}

fn pack_sessions_batch() -> Result<(Vec<VnAudioSessionState>, Vec<u16>), (VnStatus, i32)> {
    let raw_records = collect_raw_session_records().map_err(|hr| (VnStatus::Fail, hr))?;
    let grouped = build_snapshot_sessions(raw_records);
    let mut arena = Vec::new();
    let mut rows = Vec::with_capacity(grouped.len());
    for s in &grouped {
        let (name_offset, name_length) =
            push_utf16_arena(&mut arena, &s.display_name).map_err(|st| (st, 0))?;
        let (path_offset, path_length) =
            push_utf16_arena(&mut arena, s.exe_path.as_deref().unwrap_or(""))
                .map_err(|st| (st, 0))?;
        let (raw_offset, raw_length) =
            push_utf16_arena(&mut arena, &s.raw_identifier).map_err(|st| (st, 0))?;
        rows.push(VnAudioSessionState {
            process_id: s.process_id,
            volume: s.volume,
            muted: u8::from(s.is_muted),
            system_sounds: u8::from(s.is_system_sounds),
            name_offset,
            name_length,
            path_offset,
            path_length,
            raw_offset,
            raw_length,
        });
    }
    Ok((rows, arena))
}

/// Batch-collects grouped, deduplicated render audio sessions into `output` + UTF-16 `text`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_audio_get_sessions_batch(
    output: *mut VnAudioSessionState,
    capacity: i32,
    text: *mut u16,
    text_capacity: i32,
    count: *mut i32,
    text_length: *mut i32,
    hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        prepare_batch_outs(
            output,
            capacity,
            text,
            text_capacity,
            count,
            text_length,
            hresult,
        )?;
        let (rows, arena) = match pack_sessions_batch() {
            Ok(v) => v,
            Err((st, hr)) => {
                write_out(hresult, hr)?;
                return Err(st);
            }
        };
        write_packed_batch(
            rows,
            &arena,
            output,
            capacity,
            text,
            text_capacity,
            count,
            text_length,
        )
    })
}

fn loopback_start_common(
    device_id: *const u16,
    length: i32,
    legacy: LegacyCallbacks,
    handle: *mut i64,
    format: *mut VnLoopbackFormat,
    hresult: *mut i32,
) -> Result<(), VnStatus> {
    ensure_out_ptr(handle)?;
    ensure_out_ptr(hresult)?;
    if format.is_null() || length > MAX_LOOPBACK_DEV_ID_LEN {
        return Err(VnStatus::InvalidArg);
    }
    let dev_units = read_opt_u16(device_id, length)?;
    ensure_all_disjoint(&[
        (device_id.addr(), dev_units.map_or(0, std::mem::size_of_val)),
        (handle.addr(), size_of::<i64>()),
        (format.addr(), size_of::<VnLoopbackFormat>()),
        (hresult.addr(), size_of::<i32>()),
    ])?;
    write_out(handle, 0)?;
    write_unaligned_out(format, VnLoopbackFormat::default())?;
    write_out(hresult, 0)?;
    match start_loopback(dev_units, None, legacy) {
        Ok((id, fmt, hr)) => {
            write_out(handle, id)?;
            write_unaligned_out(
                format,
                VnLoopbackFormat {
                    sample_rate: fmt.sample_rate,
                    channels: fmt.channels,
                    bits_per_sample: fmt.bits_per_sample,
                    is_float: u8::from(fmt.is_float),
                },
            )?;
            write_out(hresult, hr)
        }
        Err((err, hr)) => {
            write_out(hresult, hr)?;
            Err(to_status(err))
        }
    }
}

/// Starts legacy WASAPI loopback capture emitting raw PCM packet callbacks.
#[unsafe(no_mangle)]
pub extern "system" fn vn_loopback_start(
    device_id: *const u16,
    length: i32,
    data: isize,
    stopped: isize,
    context: i64,
    handle: *mut i64,
    format: *mut VnLoopbackFormat,
    hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let on_data = Some(fn_ptr_from_isize::<LegacyDataCallback>(data)?);
        let on_stopped = if stopped == 0 {
            None
        } else {
            Some(fn_ptr_from_isize::<LegacyStoppedCallback>(stopped)?)
        };
        let legacy = LegacyCallbacks {
            on_data,
            on_levels: None,
            on_stopped,
            context,
        };
        loopback_start_common(device_id, length, legacy, handle, format, hresult)
    })
}

/// Starts legacy WASAPI loopback capture emitting pre-processed 5-bar level callbacks.
#[unsafe(no_mangle)]
pub extern "system" fn vn_loopback_start_levels(
    device_id: *const u16,
    length: i32,
    levels: isize,
    stopped: isize,
    context: i64,
    handle: *mut i64,
    format: *mut VnLoopbackFormat,
    hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let on_levels = Some(fn_ptr_from_isize::<LegacyLevelsCallback>(levels)?);
        let on_stopped = if stopped == 0 {
            None
        } else {
            Some(fn_ptr_from_isize::<LegacyStoppedCallback>(stopped)?)
        };
        let legacy = LegacyCallbacks {
            on_data: None,
            on_levels,
            on_stopped,
            context,
        };
        loopback_start_common(device_id, length, legacy, handle, format, hresult)
    })
}

/// Stops a legacy or ABI 2.2 loopback capture session (`handle <= 0` returns `InvalidArg`, unknown positive handle is a no-op `Ok`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_loopback_stop(handle: i64) -> i32 {
    ffi_guard(|| {
        if handle <= 0 {
            return Err(VnStatus::InvalidArg);
        }
        let _ = stop_loopback(handle);
        Ok(())
    })
}

/// Queries the active capture device ID and running status of a loopback handle.
#[unsafe(no_mangle)]
pub extern "system" fn vn_loopback_get_device(
    handle: i64,
    buffer: *mut u16,
    capacity: i32,
    out_length: *mut i32,
    out_active: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_length)?;
        ensure_out_u8(out_active)?;
        ensure_all_disjoint(&[
            (
                buffer.addr(),
                usize::try_from(capacity.max(0)).unwrap_or(0) * size_of::<u16>(),
            ),
            (out_length.addr(), size_of::<i32>()),
            (out_active.addr(), size_of::<u8>()),
        ])?;
        let units = get_loopback_device_id(handle).ok_or(VnStatus::InvalidArg)?;
        write_out_bool(out_active, true)?;
        write_u16_out(buffer, capacity, out_length, &units)
    })
}

/// Resolves a target render device ID (`requested` empty/null -> default render endpoint).
#[unsafe(no_mangle)]
pub extern "system" fn vn_loopback_resolve_device_id(
    requested: *const u16,
    requested_length: i32,
    buffer: *mut u16,
    capacity: i32,
    out_length: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_length)?;
        let req_units = read_opt_u16(requested, requested_length)?;
        ensure_all_disjoint(&[
            (requested.addr(), req_units.map_or(0, std::mem::size_of_val)),
            (
                buffer.addr(),
                usize::try_from(capacity.max(0)).unwrap_or(0) * size_of::<u16>(),
            ),
            (out_length.addr(), size_of::<i32>()),
        ])?;
        let resolved = resolve_loopback_device_id(req_units).map_err(|_| VnStatus::Fail)?;
        write_u16_out(buffer, capacity, out_length, &resolved)
    })
}
