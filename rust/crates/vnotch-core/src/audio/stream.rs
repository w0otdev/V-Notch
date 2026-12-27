//! Fixed-allocation streaming audio visualizer pipeline (`512`-sample FFT + `20 ms` RMS + `400 ms` publish gate).

use crate::audio::dsp::{
    BAND_COUNT, BAR_COUNT, ComplexF32, FftEngine, SpectrumBandsConfig, VisualizerDspState,
    compute_display_targets, compute_spectrum_bands, decode_sample, normalize_amplitude_f32,
    update_spectrum_ranges,
};

const FFT_SIZE: usize = 512;
const POWERS_LEN: usize = FFT_SIZE / 2;
const PUBLISH_THROTTLE_MS: u64 = 400;
const CHANGE_EPSILON: f32 = 0.001;

/// Endpoint audio mix format descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopbackFormat {
    /// Sample rate in Hz (e.g. `44100`, `48000`).
    pub sample_rate: i32,
    /// Interleaved channel count.
    pub channels: i32,
    /// Bits per sample (`8`, `16`, `24`, `32`, or `64`).
    pub bits_per_sample: i32,
    /// True for IEEE float, false for integer PCM.
    pub is_float: bool,
}

/// Latest published visualizer bar levels and beat accent.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AudioLevels {
    /// Five normalized display bar targets in `[0.0, 1.0]`.
    pub levels: [f32; BAR_COUNT],
    /// Beat transient accent in `[0.0, 1.0]`.
    pub beat_accent: f32,
}

/// Zero-allocation-per-packet streaming audio analyzer matching C++ `VisualizerStream`.
#[derive(Debug)]
pub struct VisualizerStream {
    samples: [f32; FFT_SIZE],
    fft_out: [ComplexF32; FFT_SIZE],
    powers: [f64; POWERS_LEN],
    starts: [i32; BAND_COUNT],
    ends: [i32; BAND_COUNT],
    targets: [f32; BAR_COUNT],
    published: [f32; BAR_COUNT],
    dsp: VisualizerDspState,
    position: usize,
    rms_count: i32,
    rms_window: i32,
    last_bin: i32,
    rms_sum: f64,
    rms: f32,
    beat: f32,
    last_publish_ms: u64,
    has_published_once: bool,
}

impl VisualizerStream {
    /// Creates a new preallocated stream configured for `sample_rate` Hz.
    #[must_use]
    pub fn new(sample_rate: i32) -> Self {
        let mut stream = Self {
            samples: [0.0; FFT_SIZE],
            fft_out: [ComplexF32::default(); FFT_SIZE],
            powers: [0.0; POWERS_LEN],
            starts: [0; BAND_COUNT],
            ends: [0; BAND_COUNT],
            targets: [0.0; BAR_COUNT],
            published: [0.0; BAR_COUNT],
            dsp: VisualizerDspState::default(),
            position: 0,
            rms_count: 0,
            rms_window: 64,
            last_bin: 0,
            rms_sum: 0.0,
            rms: 0.0,
            beat: 0.0,
            last_publish_ms: 0,
            has_published_once: false,
        };
        stream.reset(sample_rate);
        stream
    }

    /// Resets stream buffers, RMS window, DSP state, and spectrum band bin ranges.
    pub fn reset(&mut self, sample_rate: i32) {
        self.samples.fill(0.0);
        self.fft_out.fill(ComplexF32::default());
        self.powers.fill(0.0);
        self.starts.fill(0);
        self.ends.fill(0);
        self.targets.fill(0.0);
        self.published.fill(0.0);
        self.dsp.reset();
        self.position = 0;
        self.rms_count = 0;
        self.rms_window = (sample_rate / 50).max(64);
        self.last_bin = 0;
        self.rms_sum = 0.0;
        self.rms = 0.0;
        self.beat = 0.0;
        self.last_publish_ms = 0;
        self.has_published_once = false;

        if let Ok(ranges) = update_spectrum_ranges(sample_rate, 512, 256) {
            self.starts = ranges.starts;
            self.ends = ranges.ends;
            self.last_bin = ranges.last_bin;
        }
    }

    /// Returns the latest published levels snapshot.
    #[must_use]
    pub const fn latest_levels(&self) -> AudioLevels {
        AudioLevels {
            levels: self.published,
            beat_accent: self.beat,
        }
    }

    /// Consumes one WASAPI capture packet (`PacketSlice::data == None` = silent packet) with zero heap allocations.
    ///
    /// If `packet.block_align == 0`, tightly packed frame stride (`channels * bytes_per_sample`) is used.
    /// Returns `Some(AudioLevels)` when levels changed meaningfully or the `400 ms` freshness gate elapsed.
    pub fn process_packet(
        &mut self,
        packet: PacketSlice<'_>,
        format: &LoopbackFormat,
        now_ms: u64,
    ) -> Option<AudioLevels> {
        let sample_bytes = usize::try_from(format.bits_per_sample / 8).ok()?;
        let channels = usize::try_from(format.channels).ok()?;
        let packed_align = channels.checked_mul(sample_bytes)?;
        let block_align = if packet.block_align == 0 {
            packed_align
        } else {
            packet.block_align
        };
        if packet.frames == 0
            || channels == 0
            || format.bits_per_sample <= 0
            || block_align < packed_align
        {
            return None;
        }
        if format.is_float
            && format.bits_per_sample == 32
            && channels == 2
            && block_align == 8
            && let Some(buf) = packet.data
        {
            self.push_stereo_f32_packed(buf, packet.frames);
        } else {
            self.push_generic_packet(packet, format, block_align);
        }
        self.maybe_publish(now_ms)
    }

    fn push_generic_packet(
        &mut self,
        packet: PacketSlice<'_>,
        format: &LoopbackFormat,
        block_align: usize,
    ) {
        let sample_bytes = usize::try_from(format.bits_per_sample / 8).unwrap_or(0);
        let channels = usize::try_from(format.channels).unwrap_or(1);
        #[allow(clippy::cast_precision_loss, reason = "channels <= 64 is exact in f64")]
        let ch_f64 = channels as f64;
        for frame in 0..packet.frames {
            let sum = match packet.data {
                Some(buf) => {
                    let off = frame * block_align;
                    buf.get(off..off + block_align).map_or(0.0, |slice| {
                        decode_frame_sum(slice, channels, sample_bytes, format)
                    })
                }
                None => 0.0,
            };
            #[allow(
                clippy::cast_possible_truncation,
                reason = "Parity with C++ `static_cast<float>(sum / channels)`"
            )]
            let mono = (sum / ch_f64) as f32;
            self.push_mono_sample(mono);
        }
    }

    #[inline]
    fn push_stereo_f32_chunk(&mut self, chunk: &[[u8; 8]]) {
        let mut local_rms_sum = self.rms_sum;
        let dst_slice = &mut self.samples[self.position..self.position + chunk.len()];
        for (dst, frame) in dst_slice.iter_mut().zip(chunk) {
            let l = f32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]);
            let r = f32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]);
            #[allow(
                clippy::cast_possible_truncation,
                clippy::manual_midpoint,
                reason = "f32 promoted to f64 cannot overflow; branchless parity with C++ `(l + r) / 2.0`"
            )]
            let mono = ((f64::from(l) + f64::from(r)) * 0.5) as f32;
            *dst = mono;
            let mono_f64 = f64::from(mono);
            local_rms_sum += mono_f64 * mono_f64;
        }
        self.rms_sum = local_rms_sum;
        self.position += chunk.len();
        self.rms_count += i32::try_from(chunk.len()).unwrap_or(i32::MAX);
    }

    fn push_stereo_f32_packed(&mut self, buf: &[u8], frames: usize) {
        let needed = frames.saturating_mul(8).min(buf.len());
        let (chunks, _) = buf[..needed].as_chunks::<8>();
        let mut idx = 0usize;
        while idx < chunks.len() {
            let until_fft = FFT_SIZE - self.position;
            let until_rms = usize::try_from((self.rms_window - self.rms_count).max(1)).unwrap_or(1);
            let step = (chunks.len() - idx).min(until_fft).min(until_rms);
            self.push_stereo_f32_chunk(&chunks[idx..idx + step]);
            idx += step;

            if self.rms_count >= self.rms_window {
                let mean_sq = self.rms_sum / f64::from(self.rms_count);
                self.rms = normalize_amplitude_f32(mean_sq.sqrt());
                self.rms_sum = 0.0;
                self.rms_count = 0;
            }
            if self.position == FFT_SIZE {
                self.position = 0;
                self.run_fft_step();
            }
        }
        for _ in chunks.len()..frames {
            self.push_mono_sample(0.0);
        }
    }

    fn push_mono_sample(&mut self, mono: f32) {
        self.samples[self.position] = mono;
        self.position += 1;
        let mono_f64 = f64::from(mono);
        self.rms_sum += mono_f64 * mono_f64;
        self.rms_count += 1;
        if self.rms_count >= self.rms_window {
            let mean_sq = self.rms_sum / f64::from(self.rms_count);
            self.rms = normalize_amplitude_f32(mean_sq.sqrt());
            self.rms_sum = 0.0;
            self.rms_count = 0;
        }
        if self.position == FFT_SIZE {
            self.position = 0;
            self.run_fft_step();
        }
    }

    fn run_fft_step(&mut self) {
        if FftEngine::global()
            .windowed_fft(&self.samples, &mut self.fft_out)
            .is_err()
        {
            return;
        }
        let mut energies = [0.0_f64; BAND_COUNT];
        let power_scale = (2.0 / 512.0) * (2.0 / 512.0);
        let cfg = SpectrumBandsConfig {
            starts: &self.starts,
            ends: &self.ends,
            last_bin: self.last_bin,
            power_scale,
        };
        if compute_spectrum_bands(&self.fft_out, &cfg, &mut self.powers, &mut energies).is_ok() {
            let _ = compute_display_targets(&energies, self.rms, &mut self.dsp, &mut self.targets);
        }
    }

    fn maybe_publish(&mut self, now_ms: u64) -> Option<AudioLevels> {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Parity with C++ `static_cast<float>(dsp.beat_accent)`"
        )]
        let next_beat = self.dsp.beat_accent as f32;
        let mut changed = (self.beat - next_beat).abs() > CHANGE_EPSILON;
        for (&t, &p) in self.targets.iter().zip(&self.published) {
            changed |= (t - p).abs() > CHANGE_EPSILON;
        }
        if !changed
            && self.has_published_once
            && now_ms.saturating_sub(self.last_publish_ms) < PUBLISH_THROTTLE_MS
        {
            return None;
        }
        self.published = self.targets;
        self.beat = next_beat;
        self.last_publish_ms = now_ms;
        self.has_published_once = true;
        Some(self.latest_levels())
    }
}

/// Strided packet slice descriptor for [`VisualizerStream::process_packet_aligned`].
#[derive(Debug, Clone, Copy)]
pub struct PacketSlice<'a> {
    /// Optional raw packet bytes (`None` represents a silent WASAPI packet).
    pub data: Option<&'a [u8]>,
    /// Number of audio frames in this packet.
    pub frames: usize,
    /// Byte stride between consecutive frames (`>= channels * bytes_per_sample`).
    pub block_align: usize,
}

fn decode_frame_sum(
    frame_slice: &[u8],
    channels: usize,
    sample_bytes: usize,
    format: &LoopbackFormat,
) -> f64 {
    let mut sum = 0.0_f64;
    for ch in 0..channels {
        if let Ok(sample) = decode_sample(
            frame_slice,
            ch * sample_bytes,
            format.is_float,
            format.bits_per_sample,
        ) {
            sum += f64::from(sample);
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_sine_stereo_packet() -> Vec<u8> {
        let mut bytes = vec![0u8; 512 * 8];
        for i in 0..512 {
            #[allow(clippy::cast_precision_loss, reason = "i < 512 is exact")]
            let v = 0.4_f32 * ((2.0 * std::f32::consts::PI * 440.0 * (i as f32)) / 44_100.0).sin();
            bytes[i * 8..i * 8 + 4].copy_from_slice(&v.to_le_bytes());
            bytes[i * 8 + 4..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn stream_processes_silent_and_sine_packets_with_throttle() {
        let mut stream = VisualizerStream::new(44_100);
        let fmt = LoopbackFormat {
            sample_rate: 44_100,
            channels: 2,
            bits_per_sample: 32,
            is_float: true,
        };
        let bytes = build_sine_stereo_packet();
        let pkt = |data, frames| PacketSlice {
            data,
            frames,
            block_align: 0,
        };
        assert!(
            stream
                .process_packet(pkt(Some(&bytes), 512), &fmt, 100)
                .is_some()
        );
        assert!(stream.process_packet(pkt(None, 128), &fmt, 250).is_none());
        assert!(stream.process_packet(pkt(None, 128), &fmt, 550).is_some());
    }
}
