//! Unified SFX engine (`InteractionSounds` pre-synthesized PCM + `MediaFoundation` `SpotlightSfx`).

use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use vnotch_core::VnCoreError;
use vnotch_core::audio::sfx::WAVE_FLOAT_SCRATCH_LEN;
use vnotch_core::audio::{
    CUE_COUNT, GateDecision, GateEvalInput, InteractionGate, VARIANT_COUNT, WAVE_HEADER_BYTES,
    create_wave, soften_and_normalize_pcm,
};
use windows::Win32::Media::MediaFoundation::{
    IMFMediaBuffer, IMFMediaType, IMFSample, IMFSourceReader, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
    MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_VERSION, MFAudioFormat_PCM, MFCreateMediaType,
    MFCreateSourceReaderFromURL, MFSTARTUP_LITE, MFStartup,
};
use windows::core::PCWSTR;
use windows_sys::Win32::Media::Audio::{
    CALLBACK_NULL, HWAVEOUT, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, waveOutClose,
    waveOutOpen, waveOutPrepareHeader, waveOutReset, waveOutUnprepareHeader, waveOutWrite,
};

use crate::handles::ImmortalRegistry;

use super::ComMtaGuard;

const TOTAL_CACHED_WAVES: usize = CUE_COUNT * VARIANT_COUNT;
const INTERACTION_VOICES: usize = 4;
const SPOTLIGHT_VOICES: usize = 2;
const INTERACTION_SAMPLE_RATE: u32 = 44_100;
const SPOTLIGHT_LOWPASS_COEF: f64 = 0.26;
const SPOTLIGHT_MAX_DECODED_BYTES: usize = 16 * 1024 * 1024;
const WHDR_DONE_FLAG: u32 = 0x0000_0001;
const WHDR_PREPARED_FLAG: u32 = 0x0000_0002;

#[derive(Default)]
struct VoiceSlot {
    header: WAVEHDR,
    pcm: Vec<i16>,
    prepared: bool,
}

// SAFETY: `VoiceSlot` is exclusively accessed while holding its owning `Mutex`, and buffers are
// unprepared via `waveOutUnprepareHeader` before mutation or drop.
unsafe impl Send for VoiceSlot {}

struct SendWaveOut(HWAVEOUT);
// SAFETY: WinMM `HWAVEOUT` handles are thread-safe when synchronized under an external `Mutex`.
unsafe impl Send for SendWaveOut {}

impl Default for SendWaveOut {
    fn default() -> Self {
        Self(std::ptr::null_mut())
    }
}

struct InteractionState {
    waves: Option<Vec<Vec<i16>>>,
    gate: InteractionGate,
    wave_out: SendWaveOut,
    slots: [VoiceSlot; INTERACTION_VOICES],
    next_slot: usize,
}

impl Default for InteractionState {
    fn default() -> Self {
        Self {
            waves: None,
            gate: InteractionGate::default(),
            wave_out: SendWaveOut::default(),
            slots: std::array::from_fn(|_| VoiceSlot::default()),
            next_slot: 0,
        }
    }
}

impl InteractionState {
    fn stop(&mut self) {
        stop_wave_out(&mut self.wave_out, &mut self.slots);
    }
}

impl Drop for InteractionState {
    fn drop(&mut self) {
        self.stop();
    }
}

struct SpotlightState {
    loaded: bool,
    channels: u32,
    sample_rate: u32,
    pcm: Vec<i16>,
    wave_out: SendWaveOut,
    slots: [VoiceSlot; SPOTLIGHT_VOICES],
    next_slot: usize,
}

impl Default for SpotlightState {
    fn default() -> Self {
        Self {
            loaded: false,
            channels: 0,
            sample_rate: 0,
            pcm: Vec::new(),
            wave_out: SendWaveOut::default(),
            slots: std::array::from_fn(|_| VoiceSlot::default()),
            next_slot: 0,
        }
    }
}

impl SpotlightState {
    fn stop(&mut self) {
        stop_wave_out(&mut self.wave_out, &mut self.slots);
    }
}

impl Drop for SpotlightState {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Unified SFX engine holding interaction cue cache/voices and decoded Spotlight SFX PCM.
pub struct SfxEngine {
    interaction: Mutex<InteractionState>,
    spotlight: Mutex<SpotlightState>,
}

impl Default for SfxEngine {
    fn default() -> Self {
        let mut inter = InteractionState::default();
        inter.gate.reset();
        Self {
            interaction: Mutex::new(inter),
            spotlight: Mutex::new(SpotlightState::default()),
        }
    }
}

static SFX_ENGINES: ImmortalRegistry<SfxEngine> = ImmortalRegistry::new();
static LEGACY_SFX: OnceLock<Arc<SfxEngine>> = OnceLock::new();
static MF_INIT: OnceLock<i32> = OnceLock::new();

fn ensure_mf_started() -> i32 {
    *MF_INIT.get_or_init(|| {
        // SAFETY: `MFStartup` initializes Media Foundation once per process.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.map_or_else(|e| e.code().0, |()| 0)
    })
}

fn ensure_wave_out_open(
    wave_out: &mut SendWaveOut,
    channels: u16,
    sample_rate: u32,
) -> Result<(), VnCoreError> {
    if !wave_out.0.is_null() {
        return Ok(());
    }
    let block_align = channels.saturating_mul(2);
    let fmt = WAVEFORMATEX {
        wFormatTag: u16::try_from(WAVE_FORMAT_PCM).unwrap_or(1),
        nChannels: channels,
        nSamplesPerSec: sample_rate,
        nAvgBytesPerSec: sample_rate.saturating_mul(u32::from(block_align)),
        nBlockAlign: block_align,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let mut hwo: HWAVEOUT = std::ptr::null_mut();
    // SAFETY: Valid `WAVEFORMATEX` stack struct; handle stored in `wave_out` and closed on stop/drop.
    let mm = unsafe {
        waveOutOpen(
            &raw mut hwo,
            WAVE_MAPPER,
            &raw const fmt,
            0,
            0,
            CALLBACK_NULL,
        )
    };
    if mm != 0 || hwo.is_null() {
        return Err(VnCoreError::Failure(format!("waveOutOpen failed ({mm})")));
    }
    wave_out.0 = hwo;
    Ok(())
}

fn stop_wave_out(wave_out: &mut SendWaveOut, slots: &mut [VoiceSlot]) {
    if wave_out.0.is_null() {
        return;
    }
    let hdr_size = u32::try_from(size_of::<WAVEHDR>()).unwrap_or(0);
    // SAFETY: Reset halts all active WinMM playback before unpreparing headers and closing `HWAVEOUT`.
    unsafe {
        let _ = waveOutReset(wave_out.0);
        for slot in slots {
            if slot.prepared || (slot.header.dwFlags & WHDR_PREPARED_FLAG) != 0 {
                let _ = waveOutUnprepareHeader(wave_out.0, &raw mut slot.header, hdr_size);
                slot.prepared = false;
            }
            slot.header = WAVEHDR::default();
            slot.pcm.clear();
        }
        let _ = waveOutClose(wave_out.0);
    }
    wave_out.0 = std::ptr::null_mut();
}

fn prepare_and_write_slot(hwo: HWAVEOUT, slot: &mut VoiceSlot) -> Result<(), VnCoreError> {
    let hdr_size = u32::try_from(size_of::<WAVEHDR>()).unwrap_or(0);
    let byte_len = u32::try_from(slot.pcm.len() * 2)
        .map_err(|_| VnCoreError::InvalidArg("PCM buffer exceeds u32 bytes"))?;
    slot.header = WAVEHDR {
        lpData: slot.pcm.as_mut_ptr().cast::<u8>(),
        dwBufferLength: byte_len,
        ..WAVEHDR::default()
    };
    // SAFETY: `slot.header` and `slot.pcm` stay untouched until `WHDR_DONE` or `waveOutReset`.
    let prep = unsafe { waveOutPrepareHeader(hwo, &raw mut slot.header, hdr_size) };
    if prep != 0 {
        return Err(VnCoreError::Failure(format!(
            "waveOutPrepareHeader failed ({prep})"
        )));
    }
    slot.prepared = true;
    // SAFETY: Header is prepared with matching `slot.pcm` pointer and length.
    let write_mm = unsafe { waveOutWrite(hwo, &raw mut slot.header, hdr_size) };
    if write_mm != 0 {
        return Err(VnCoreError::Failure(format!(
            "waveOutWrite failed ({write_mm})"
        )));
    }
    Ok(())
}

fn submit_pcm_slot(
    hwo: HWAVEOUT,
    slot: &mut VoiceSlot,
    source_pcm: &[i16],
    gain: f32,
) -> Result<(), VnCoreError> {
    if hwo.is_null() || source_pcm.is_empty() {
        return Ok(());
    }
    let hdr_size = u32::try_from(size_of::<WAVEHDR>()).unwrap_or(0);
    if slot.prepared {
        // SAFETY: Caller already waited for `WHDR_DONE` or reset active voices with `waveOutReset`.
        unsafe {
            let _ = waveOutUnprepareHeader(hwo, &raw mut slot.header, hdr_size);
        }
        slot.prepared = false;
    }
    slot.pcm.resize(source_pcm.len(), 0);
    let gain_f64 = f64::from(gain.clamp(0.0, 1.0));
    for (dst, &src) in slot.pcm.iter_mut().zip(source_pcm) {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Scaled i16 fits cleanly in [-32768, 32767]"
        )]
        let scaled = (f64::from(src) * gain_f64).round_ties_even() as i16;
        *dst = scaled;
    }
    prepare_and_write_slot(hwo, slot)
}

fn select_interaction_voice_slot(slots: &[VoiceSlot], next_slot: &mut usize) -> (usize, bool) {
    for attempt in 0..slots.len() {
        let idx = (*next_slot + attempt) % slots.len();
        let slot = &slots[idx];
        if !slot.prepared || (slot.header.dwFlags & WHDR_DONE_FLAG) != 0 {
            *next_slot = (idx + 1) % slots.len();
            return (idx, false);
        }
    }
    let idx = *next_slot % slots.len();
    *next_slot = (idx + 1) % slots.len();
    (idx, true)
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Clamped ducking factor in [0.82, 1.0] matches C++ float"
)]
fn interaction_duck_factor(burst_count: i32) -> f32 {
    if burst_count > 0 {
        (1.0_f64 - f64::from(burst_count) * 0.035).max(0.82) as f32
    } else {
        1.0
    }
}

fn play_interaction_pcm(
    st: &mut InteractionState,
    cue: i32,
    variant: i32,
    gain: f32,
) -> Result<(), VnCoreError> {
    ensure_waves_loaded(st)?;
    let cue_idx = usize::try_from(cue).map_err(|_| VnCoreError::InvalidArg("bad cue"))?;
    let var_idx = usize::try_from(variant).map_err(|_| VnCoreError::InvalidArg("bad variant"))?;
    let slot_idx = cue_idx * VARIANT_COUNT + var_idx;
    if st.waves.as_ref().is_none_or(|w| slot_idx >= w.len()) {
        return Err(VnCoreError::Failure(
            "interaction wave unavailable".to_owned(),
        ));
    }
    ensure_wave_out_open(&mut st.wave_out, 1, INTERACTION_SAMPLE_RATE)?;
    let hwo = st.wave_out.0;
    let (voice_idx, needs_reset) = select_interaction_voice_slot(&st.slots, &mut st.next_slot);
    if needs_reset {
        // SAFETY: All voice slots are busy; `waveOutReset` marks active buffers `WHDR_DONE`.
        unsafe {
            let _ = waveOutReset(hwo);
        }
    }
    let InteractionState { waves, slots, .. } = st;
    let Some(waves_vec) = waves.as_ref() else {
        return Ok(());
    };
    submit_pcm_slot(hwo, &mut slots[voice_idx], &waves_vec[slot_idx], gain)
}

fn build_all_cached_waves() -> Result<Vec<Vec<i16>>, VnCoreError> {
    let mut waves = Vec::with_capacity(TOTAL_CACHED_WAVES);
    let mut wav_buf = vec![0u8; 16_384];
    let mut scratch_vec = vec![0.0_f64; WAVE_FLOAT_SCRATCH_LEN];
    let scratch: &mut [f64; WAVE_FLOAT_SCRATCH_LEN] = (&mut *scratch_vec)
        .try_into()
        .map_err(|_| VnCoreError::Failure("scratch len mismatch".to_owned()))?;
    for cue in 0..i32::try_from(CUE_COUNT).unwrap_or(10) {
        for variant in 0..i32::try_from(VARIANT_COUNT).unwrap_or(6) {
            let byte_len = create_wave(cue, variant, &mut wav_buf, scratch)?;
            let samples: Vec<i16> = wav_buf[WAVE_HEADER_BYTES..byte_len]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&b| i16::from_le_bytes(b))
                .collect();
            waves.push(samples);
        }
    }
    Ok(waves)
}

fn ensure_waves_loaded(st: &mut InteractionState) -> Result<(), VnCoreError> {
    if st.waves.is_none() {
        st.waves = Some(build_all_cached_waves()?);
    }
    Ok(())
}

fn play_interaction_on(
    engine: &SfxEngine,
    input: GateEvalInput,
    volume: f32,
) -> Result<(), VnCoreError> {
    let clamped_vol = volume.clamp(0.0, 1.0);
    if !clamped_vol.is_finite() || clamped_vol <= 0.001 {
        return Ok(());
    }
    let mut st = engine.interaction.lock();
    let decision: GateDecision = st.gate.evaluate(input)?;
    if !decision.allow {
        return Ok(());
    }
    let gain = clamped_vol * interaction_duck_factor(decision.burst_count);
    play_interaction_pcm(&mut st, input.cue, decision.variant, gain)
}

fn configure_pcm_reader(reader: &IMFSourceReader, stream_idx: u32) -> Result<(u32, u32), i32> {
    // SAFETY: Configures 16-bit PCM output on live `IMFSourceReader` and reads negotiated format.
    unsafe {
        let req: IMFMediaType = MFCreateMediaType().map_err(|e| e.code().0)?;
        req.SetGUID(
            &MF_MT_MAJOR_TYPE,
            &windows::Win32::Media::MediaFoundation::MFMediaType_Audio,
        )
        .map_err(|e| e.code().0)?;
        req.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)
            .map_err(|e| e.code().0)?;
        req.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)
            .map_err(|e| e.code().0)?;
        reader
            .SetCurrentMediaType(stream_idx, None, &req)
            .map_err(|e| e.code().0)?;
        let actual = reader
            .GetCurrentMediaType(stream_idx)
            .map_err(|e| e.code().0)?;
        let channels = actual
            .GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)
            .map_err(|e| e.code().0)?;
        let sample_rate = actual
            .GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
            .map_err(|e| e.code().0)?;
        Ok((channels, sample_rate))
    }
}

fn decode_media_foundation_pcm(path_utf16: &[u16]) -> Result<(Vec<i16>, u32, u32), i32> {
    let _com = ComMtaGuard::enter();
    let mf_hr = ensure_mf_started();
    if mf_hr < 0 {
        return Err(mf_hr);
    }
    let mut path_z = Vec::with_capacity(path_utf16.len() + 1);
    path_z.extend_from_slice(path_utf16);
    path_z.push(0);
    let stream_idx = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0.cast_unsigned();
    // SAFETY: NUL-terminated path passed to `MFCreateSourceReaderFromURL`.
    let reader: IMFSourceReader =
        unsafe { MFCreateSourceReaderFromURL(PCWSTR(path_z.as_ptr()), None) }
            .map_err(|e| e.code().0)?;
    let (channels, sample_rate) = configure_pcm_reader(&reader, stream_idx)?;
    // SAFETY: `reader` is validly configured for `stream_idx` above.
    let raw_bytes = unsafe { read_all_audio_bytes(&reader, stream_idx) }?;
    let mut pcm: Vec<i16> = raw_bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&b| i16::from_le_bytes(b))
        .collect();
    soften_and_normalize_pcm(&mut pcm, usize::try_from(channels).unwrap_or(1));
    let _ = SPOTLIGHT_LOWPASS_COEF;
    Ok((pcm, channels, sample_rate))
}

fn check_decoded_byte_limit(current_len: usize, incoming: usize) -> Result<(), i32> {
    if current_len.saturating_add(incoming) > SPOTLIGHT_MAX_DECODED_BYTES {
        Err(-2_147_024_882_i32) // E_OUTOFMEMORY matching SpotlightSfx.cpp:122
    } else {
        Ok(())
    }
}

fn append_sample_bytes(sample: &IMFSample, raw: &mut Vec<u8>) -> Result<(), i32> {
    // SAFETY: Valid `IMFSample` buffer conversion and contiguous byte lock/unlock.
    unsafe {
        let buffer: IMFMediaBuffer = sample.ConvertToContiguousBuffer().map_err(|e| e.code().0)?;
        let (mut ptr, mut len) = (std::ptr::null_mut(), 0u32);
        buffer
            .Lock(&raw mut ptr, None, Some(&raw mut len))
            .map_err(|e| e.code().0)?;
        let take = usize::try_from(len).unwrap_or(0);
        if let Err(hr) = check_decoded_byte_limit(raw.len(), take) {
            let _ = buffer.Unlock();
            return Err(hr);
        }
        if !ptr.is_null() && take > 0 {
            raw.extend_from_slice(std::slice::from_raw_parts(ptr, take));
        }
        let _ = buffer.Unlock();
    }
    Ok(())
}

/// # Safety
/// `reader` must be a valid configured `IMFSourceReader` for `stream_idx`.
unsafe fn read_all_audio_bytes(reader: &IMFSourceReader, stream_idx: u32) -> Result<Vec<u8>, i32> {
    let mut raw = Vec::new();
    loop {
        let (mut flags, mut sample_opt) = (0u32, None::<IMFSample>);
        // SAFETY: Valid COM out-pointers for `ReadSample`.
        unsafe {
            reader
                .ReadSample(
                    stream_idx,
                    0,
                    None,
                    Some(&raw mut flags),
                    None,
                    Some(&raw mut sample_opt),
                )
                .map_err(|e| e.code().0)?;
        }
        if let Some(sample) = sample_opt {
            append_sample_bytes(&sample, &mut raw)?;
        }
        if (flags & 2) != 0 {
            break;
        }
    }
    Ok(raw)
}

fn load_spotlight_on(engine: &SfxEngine, path_utf16: &[u16]) -> Result<(), i32> {
    if engine.spotlight.lock().loaded {
        return Ok(());
    }
    let (pcm, channels, sample_rate) = decode_media_foundation_pcm(path_utf16)?;
    if pcm.is_empty() || channels == 0 || sample_rate == 0 {
        return Err(-2_147_467_259_i32);
    }
    let mut st = engine.spotlight.lock();
    if st.loaded {
        return Ok(());
    }
    st.stop();
    st.pcm = pcm;
    st.channels = channels;
    st.sample_rate = sample_rate;
    st.loaded = true;
    Ok(())
}

fn play_spotlight_on(engine: &SfxEngine, volume: f32) -> Result<(), VnCoreError> {
    if !volume.is_finite() {
        return Err(VnCoreError::InvalidArg("non-finite volume"));
    }
    let mut st = engine.spotlight.lock();
    if !st.loaded || st.pcm.is_empty() {
        return Err(VnCoreError::Failure(
            "spotlight audio not loaded".to_owned(),
        ));
    }
    let clamped = volume.clamp(0.0, 1.0);
    let ch = u16::try_from(st.channels).map_err(|_| VnCoreError::InvalidArg("bad channels"))?;
    let sr = st.sample_rate;
    ensure_wave_out_open(&mut st.wave_out, ch, sr)?;
    let hwo = st.wave_out.0;
    if st
        .slots
        .iter()
        .any(|s| s.prepared && (s.header.dwFlags & WHDR_DONE_FLAG) == 0)
    {
        // SAFETY: SpotlightSfx replaces any active voice immediately on replay.
        unsafe {
            let _ = waveOutReset(hwo);
        }
    }
    let voice_idx = st.next_slot % SPOTLIGHT_VOICES;
    st.next_slot = (voice_idx + 1) % SPOTLIGHT_VOICES;
    let SpotlightState { pcm, slots, .. } = &mut *st;
    submit_pcm_slot(hwo, &mut slots[voice_idx], pcm, clamped)
}

/// Creates a new [`SfxEngine`] handle in [`SFX_ENGINES`].
///
/// # Errors
/// Returns [`VnCoreError::LimitExceeded`] if registry capacity is exhausted.
pub fn create_sfx_engine() -> Result<i64, VnCoreError> {
    SFX_ENGINES.insert(SfxEngine::default())
}

/// Destroys an [`SfxEngine`] handle, resetting any active `WinMM` playback cleanly.
pub fn destroy_sfx_engine(handle: i64) -> bool {
    SFX_ENGINES.remove(handle)
}

/// Plays a gated interaction cue on `handle`.
///
/// # Errors
/// Returns [`VnCoreError`] on invalid handle, cue, or `WinMM` playback failure.
pub fn sfx_interaction_play(
    handle: i64,
    input: GateEvalInput,
    volume: f32,
) -> Result<(), VnCoreError> {
    let lease = SFX_ENGINES
        .acquire(handle)
        .ok_or(VnCoreError::InvalidArg("invalid sfx handle"))?;
    play_interaction_on(&lease, input, volume)
}

/// Stops interaction audio playback on `handle`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `handle` is invalid.
pub fn sfx_interaction_stop(handle: i64) -> Result<(), VnCoreError> {
    let lease = SFX_ENGINES
        .acquire(handle)
        .ok_or(VnCoreError::InvalidArg("invalid sfx handle"))?;
    let mut st = lease.interaction.lock();
    st.stop();
    Ok(())
}

/// Decodes and softens a Spotlight audio asset via `MediaFoundation` on `handle`.
///
/// # Errors
/// Returns `Err((VnCoreError, hresult))` on invalid handle or MF decode error.
pub fn sfx_spotlight_load(handle: i64, path_utf16: &[u16]) -> Result<(), (VnCoreError, i32)> {
    let lease = SFX_ENGINES.acquire(handle).ok_or((
        VnCoreError::InvalidArg("invalid sfx handle"),
        -2_147_024_809_i32,
    ))?;
    load_spotlight_on(&lease, path_utf16).map_err(|hr| {
        (
            VnCoreError::Failure("MediaFoundation decode failed".to_owned()),
            hr,
        )
    })
}

/// Plays the loaded Spotlight SFX on `handle` with software volume scaling.
///
/// # Errors
/// Returns [`VnCoreError`] on invalid handle or `WinMM` error.
pub fn sfx_spotlight_play(handle: i64, volume: f32) -> Result<(), VnCoreError> {
    let lease = SFX_ENGINES
        .acquire(handle)
        .ok_or(VnCoreError::InvalidArg("invalid sfx handle"))?;
    play_spotlight_on(&lease, volume)
}

/// Stops Spotlight SFX playback on `handle`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `handle` is invalid.
pub fn sfx_spotlight_stop(handle: i64) -> Result<(), VnCoreError> {
    let lease = SFX_ENGINES
        .acquire(handle)
        .ok_or(VnCoreError::InvalidArg("invalid sfx handle"))?;
    let mut st = lease.spotlight.lock();
    st.stop();
    Ok(())
}

fn legacy_engine() -> &'static Arc<SfxEngine> {
    LEGACY_SFX.get_or_init(|| Arc::new(SfxEngine::default()))
}

/// Legacy ABI 2.1 `vn_interaction_play` direct voice adapter (honors explicit `variant` and `burst_count` ducking without mutating `InteractionGate`).
///
/// # Errors
/// Returns [`VnCoreError`] on out-of-range cue/variant or `WinMM` error.
pub fn legacy_interaction_play(
    cue: i32,
    variant: i32,
    volume: f32,
    burst_count: i32,
) -> Result<(), VnCoreError> {
    if !(0..10).contains(&cue) || !(0..6).contains(&variant) || !volume.is_finite() {
        return Err(VnCoreError::InvalidArg(
            "invalid interaction cue, variant, or volume",
        ));
    }
    let gain = volume.clamp(0.0, 1.0) * interaction_duck_factor(burst_count);
    let mut st = legacy_engine().interaction.lock();
    play_interaction_pcm(&mut st, cue, variant, gain)
}

/// Legacy ABI 2.1 `vn_interaction_stop` adapter.
pub fn legacy_interaction_stop() {
    legacy_engine().interaction.lock().stop();
}

/// Legacy ABI 2.1 `vn_spotlight_sfx_load` adapter.
///
/// # Errors
/// Returns `Err(hresult)` on decode failure.
pub fn legacy_spotlight_load(path_utf16: &[u16]) -> Result<(), i32> {
    load_spotlight_on(legacy_engine(), path_utf16)
}

/// Legacy ABI 2.1 `vn_spotlight_sfx_play` adapter.
///
/// # Errors
/// Returns [`VnCoreError`] on `WinMM` failure.
pub fn legacy_spotlight_play(volume: f32) -> Result<(), VnCoreError> {
    play_spotlight_on(legacy_engine(), volume)
}

/// Legacy ABI 2.1 `vn_spotlight_sfx_stop` adapter.
pub fn legacy_spotlight_stop() {
    legacy_engine().spotlight.lock().stop();
}

/// Legacy ABI 2.1 `vn_spotlight_sfx_is_loaded` adapter.
#[must_use]
pub fn legacy_spotlight_is_loaded() -> bool {
    legacy_engine().spotlight.lock().loaded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spotlight_play_requires_loaded_and_load_is_idempotent() {
        let engine = SfxEngine::default();
        let err = play_spotlight_on(&engine, 0.5);
        assert!(matches!(err, Err(VnCoreError::Failure(_))));

        {
            let mut st = engine.spotlight.lock();
            st.loaded = true;
            st.pcm = vec![100, -100];
        }
        assert_eq!(load_spotlight_on(&engine, &[0]), Ok(()));
        assert_eq!(engine.spotlight.lock().pcm, vec![100, -100]);
        assert!(check_decoded_byte_limit(SPOTLIGHT_MAX_DECODED_BYTES, 1).is_err());
        assert!(check_decoded_byte_limit(SPOTLIGHT_MAX_DECODED_BYTES - 4, 4).is_ok());
    }

    #[test]
    fn interaction_ducking_and_voice_selection_match_cpp_rules() {
        assert!((interaction_duck_factor(0) - 1.0).abs() < 1e-6);
        assert!((interaction_duck_factor(3) - 0.895).abs() < 1e-5);
        assert!((interaction_duck_factor(20) - 0.82).abs() < 1e-6);

        let mut slots: [VoiceSlot; 4] = std::array::from_fn(|_| VoiceSlot::default());
        slots[0].prepared = true;
        slots[0].header.dwFlags = 0; // busy
        let mut next = 0usize;
        let (idx, reset) = select_interaction_voice_slot(&slots, &mut next);
        assert_eq!((idx, reset, next), (1, false, 2));

        for s in &mut slots {
            s.prepared = true;
            s.header.dwFlags = 0;
        }
        let (idx_busy, reset_busy) = select_interaction_voice_slot(&slots, &mut next);
        assert_eq!((idx_busy, reset_busy, next), (2, true, 3));
    }
}
