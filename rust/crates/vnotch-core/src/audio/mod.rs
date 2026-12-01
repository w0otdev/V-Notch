//! Safe pure-Rust Audio DSP, streaming analysis, procedural white noise, SFX synthesis, and mixer state.

pub mod dsp;
pub mod mixer;
pub mod noise;
pub mod sfx;
pub mod stream;

pub use dsp::{
    BAND_COUNT, BAR_COUNT, BarFrameBuffers, BarFrameInput, ComplexF32, FftEngine, MAX_FFT_LENGTH,
    MixFormat, SpectrumBandsConfig, SpectrumRanges, VisualizerDspState, bar_frame,
    clamp_volume_scalar, compute_display_targets, compute_hashes_str, compute_hashes_u16,
    compute_spectrum_bands, decode_sample, fft_forward, hamming_window, is_valid_fft_length,
    mix_frames_to_mono, normalize_amplitude, normalize_amplitude_f32, select_icon_glyph,
    step_spring, update_spectrum_ranges,
};
pub use mixer::{
    AudioDeviceInfo, AudioMixerSnapshot, AudioSessionInfo, CachedSessionMetadata, RawSessionRecord,
    SessionMetadataCache, build_snapshot_sessions, extract_exe_stem, resolve_fallback_name,
};
pub use noise::{
    DEFAULT_NOISE_VOLUME, NOISE_CATALOG, NoiseCatalogEntry, NoiseKind, NoisePreferences,
    NoiseSynthPair, NoiseVoice, TIMER_END_FADE_SECONDS, WhiteNoiseState,
};
pub use sfx::{
    CACHED_WAVE_MAX_SAMPLES, CUE_COUNT, GateDecision, GateEvalInput, InteractionCue,
    InteractionGate, VARIANT_COUNT, WAVE_HEADER_BYTES, classify_action_name,
    classify_action_name_u16, create_wave, soften_and_normalize_pcm,
};
pub use stream::{AudioLevels, LoopbackFormat, PacketSlice, VisualizerStream};
