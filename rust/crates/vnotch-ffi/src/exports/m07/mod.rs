//! C ABI exports for M07 (`audio-dsp`): naturally aligned ABI 2.2 PODs,
//! handle-based coarse/polled/Postcard exports, and frozen Rule-3 ABI 2.1 shims.

mod abi_v2;
#[cfg(feature = "legacy-shims")]
mod legacy_shims;
mod pods;

pub use abi_v2::*;
#[cfg(feature = "legacy-shims")]
pub use legacy_shims::*;
pub use pods::*;

#[cfg(test)]
mod tests {
    use std::ptr;

    use crate::abi::{VnOwnedBytes, VnStatus, vn_free_bytes};

    use super::*;

    #[test]
    fn abi_pod_sizes_match_spec() {
        assert_eq!(std::mem::size_of::<VnAudioLevelsPod>(), 40);
        assert_eq!(std::mem::size_of::<VnLoopbackFormatPod>(), 16);
        assert_eq!(std::mem::size_of::<VnLoopbackCreateReq>(), 16);
        assert_eq!(std::mem::size_of::<VnLoopbackCreateResp>(), 20);
        assert_eq!(std::mem::size_of::<VnSfxInteractionPlayReq>(), 24);
        assert_eq!(std::mem::size_of::<VnEndpointRolesHr>(), 12);
        assert_eq!(std::mem::size_of::<VnAudioMixerCommandPod>(), 16);
        assert_eq!(std::mem::size_of::<VnAudioMixerCommandResultPod>(), 16);
        assert_eq!(std::mem::size_of::<VnNoiseCommandPod>(), 16);
        assert_eq!(std::mem::size_of::<VnNoiseStatePod>(), 16);
        assert_eq!(std::mem::size_of::<VnLoopbackFormat>(), 13);
        assert_eq!(std::mem::size_of::<VnAudioDeviceState>(), 17);
        assert_eq!(std::mem::size_of::<VnAudioSessionState>(), 34);
        assert_eq!(std::mem::size_of::<VnVisualizerDspState>(), 108);
        assert_eq!(std::mem::size_of::<VnInteractionGateState>(), 133);
        assert_eq!(std::mem::size_of::<VnSpectrumComplex>(), 8);
    }

    #[test]
    fn abi_v2_visualizer_pod_layouts_match_spec() {
        assert_eq!(std::mem::size_of::<VnVisualizerHashesPod>(), 40);
        assert_eq!(
            std::mem::offset_of!(VnVisualizerHashesPod, no_audio_hash),
            0
        );
        assert_eq!(std::mem::offset_of!(VnVisualizerHashesPod, floor_hash), 20);
        assert_eq!(std::mem::size_of::<VnVisualizerSpringReq>(), 32);
        assert_eq!(std::mem::offset_of!(VnVisualizerSpringReq, target), 16);
        assert_eq!(std::mem::offset_of!(VnVisualizerSpringReq, dt), 24);
        assert_eq!(std::mem::size_of::<VnVisualizerSpringState>(), 16);
        assert_eq!(std::mem::offset_of!(VnVisualizerSpringState, velocity), 8);
        assert_eq!(std::mem::size_of::<VnVisualizerBarFrameReq>(), 80);
        assert_eq!(std::mem::offset_of!(VnVisualizerBarFrameReq, state), 64);
        assert_eq!(
            std::mem::offset_of!(VnVisualizerBarFrameReq, levels_len),
            68
        );
        assert_eq!(
            std::mem::offset_of!(VnVisualizerBarFrameReq, has_fresh_audio),
            72
        );
        assert_eq!(std::mem::size_of::<VnVisualizerBarsPod>(), 160);
        assert_eq!(
            std::mem::offset_of!(VnVisualizerBarsPod, smoothed_heights),
            40
        );
        assert_eq!(std::mem::offset_of!(VnVisualizerBarsPod, draw_heights), 120);
        assert_eq!(std::mem::size_of::<VnVisualizerFrameMetaPod>(), 16);
        assert_eq!(
            std::mem::offset_of!(VnVisualizerFrameMetaPod, is_settled),
            8
        );
    }

    #[test]
    fn abi_v2_interaction_and_glyph_pod_layouts_match_spec() {
        assert_eq!(std::mem::size_of::<VnCreateWaveReq>(), 8);
        assert_eq!(std::mem::offset_of!(VnCreateWaveReq, variant), 4);
        assert_eq!(std::mem::size_of::<VnInteractionGateStateV2>(), 136);
        assert_eq!(
            std::mem::offset_of!(VnInteractionGateStateV2, last_variants),
            88
        );
        assert_eq!(
            std::mem::offset_of!(VnInteractionGateStateV2, rapid_burst_count),
            128
        );
        assert_eq!(
            std::mem::offset_of!(VnInteractionGateStateV2, has_last),
            132
        );
        assert_eq!(std::mem::size_of::<VnInteractionGateEvalReq>(), 24);
        assert_eq!(std::mem::offset_of!(VnInteractionGateEvalReq, cue), 8);
        assert_eq!(std::mem::offset_of!(VnInteractionGateEvalReq, random), 12);
        assert_eq!(
            std::mem::offset_of!(VnInteractionGateEvalReq, has_override),
            16
        );
        assert_eq!(std::mem::size_of::<VnInteractionGateEvalResult>(), 12);
        assert_eq!(
            std::mem::offset_of!(VnInteractionGateEvalResult, burst_count),
            4
        );
        assert_eq!(std::mem::offset_of!(VnInteractionGateEvalResult, allow), 8);
        assert_eq!(std::mem::size_of::<VnMixerIconGlyphReq>(), 8);
        assert_eq!(std::mem::offset_of!(VnMixerIconGlyphReq, muted), 4);
    }

    #[test]
    fn ensure_disjoint_slices_detects_overlap_and_overflow() {
        assert!(ensure_disjoint_slices(0x1000, 16, 0x1010, 16).is_ok());
        assert!(ensure_disjoint_slices(0x1000, 0, 0x1000, 16).is_ok());
        assert_eq!(
            ensure_disjoint_slices(0x1000, 16, 0x1008, 16),
            Err(VnStatus::InvalidArg)
        );
        assert_eq!(
            ensure_disjoint_slices(usize::MAX - 4, 8, 0x1000, 4),
            Err(VnStatus::InvalidArg)
        );
        let buf = [0u8; 32];
        let p = buf.as_ptr();
        assert_eq!(
            ensure_all_disjoint(&[(p.addr(), 16), (p.wrapping_add(8).addr(), 16)]),
            Err(VnStatus::InvalidArg)
        );
    }

    #[test]
    fn abi_v2_noise_invalid_guards() {
        let invalid = VnStatus::InvalidArg as i32;
        let mut noise_h = 0i64;
        assert_eq!(vn_noise_create(0, ptr::null(), 0, ptr::null_mut()), invalid);
        assert_eq!(
            vn_noise_create(0, ptr::null(), 4, &raw mut noise_h),
            invalid
        );
        let mut st = VnNoiseStatePod::default();
        let cmd_nan = VnNoiseCommandPod {
            op: 3,
            kind: 0,
            value_f32: f32::NAN,
            flag: 0,
            _reserved: [0; 3],
        };
        assert_eq!(
            vn_noise_handle_command(999_999, &raw const cmd_nan, &raw mut st),
            invalid
        );
        assert_eq!(
            vn_noise_handle_command(999_999, ptr::null(), &raw mut st),
            invalid
        );
        assert_eq!(vn_noise_destroy(999_999), invalid);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn abi_v2_noise_handle_roundtrips_safely() {
        let (ok, invalid) = (VnStatus::Ok as i32, VnStatus::InvalidArg as i32);
        assert_eq!(vn_noise_create(0, ptr::null(), 0, ptr::null_mut()), invalid);
        let mut noise_h = 0i64;
        assert_eq!(vn_noise_create(0, ptr::null(), 0, &raw mut noise_h), ok);
        assert!(noise_h > 0);
        let mut st = VnNoiseStatePod::default();
        let cmd_vol = VnNoiseCommandPod {
            op: 3,
            kind: 0,
            value_f32: 0.42,
            flag: 0,
            _reserved: [0; 3],
        };
        assert_eq!(
            vn_noise_handle_command(noise_h, &raw const cmd_vol, &raw mut st),
            ok
        );
        assert!((st.volume - 0.42).abs() < 1e-6);
        let cmd_nan = VnNoiseCommandPod {
            op: 3,
            kind: 0,
            value_f32: f32::NAN,
            flag: 0,
            _reserved: [0; 3],
        };
        assert_eq!(
            vn_noise_handle_command(noise_h, &raw const cmd_nan, &raw mut st),
            invalid
        );
        assert_eq!(vn_noise_destroy(noise_h), ok);
        assert_eq!(vn_noise_destroy(noise_h), invalid);
    }

    #[test]
    fn abi_v2_sfx_and_mixer_handles_reject_null_and_roundtrip_safely() {
        let ok = VnStatus::Ok as i32;
        let invalid = VnStatus::InvalidArg as i32;
        assert_eq!(vn_sfx_create(ptr::null_mut()), invalid);
        let mut sfx_h = 0i64;
        assert_eq!(vn_sfx_create(&raw mut sfx_h), ok);
        assert!(sfx_h > 0);
        assert_eq!(vn_sfx_spotlight_play(sfx_h, f32::NAN), invalid);
        assert_eq!(vn_sfx_interaction_play(sfx_h, ptr::null()), invalid);
        assert_eq!(vn_sfx_destroy(sfx_h), ok);
        assert_eq!(vn_sfx_destroy(sfx_h), invalid);

        let mut mixer_h = 0i64;
        assert_eq!(vn_audio_mixer_create(0, &raw mut mixer_h), ok);
        let cmd_glyph = VnAudioMixerCommandPod {
            op: 6,
            process_id: 0,
            scalar: 0.5,
            muted: 0,
            _reserved: [0; 3],
        };
        let mut cmd_res = VnAudioMixerCommandResultPod::default();
        assert_eq!(
            vn_audio_mixer_command(mixer_h, &raw const cmd_glyph, &raw mut cmd_res),
            ok
        );
        assert_eq!(cmd_res.glyph_codepoint, 0xE994);
        assert_eq!(vn_audio_mixer_destroy(mixer_h), ok);
        assert_eq!(vn_audio_mixer_destroy(mixer_h), invalid);
    }

    #[test]
    fn abi_v2_loopback_and_volume_invalid_arg_guards() {
        let invalid = VnStatus::InvalidArg as i32;
        let mut out_h = 0i64;
        let mut resp = VnLoopbackCreateResp::default();
        let mut levels = VnAudioLevelsPod::default();

        assert_eq!(
            vn_loopback_create(0, ptr::null(), &raw mut out_h, &raw mut resp),
            invalid
        );
        assert_eq!(vn_audio_poll_spectrum(0, &raw mut levels), invalid);
        assert_eq!(vn_audio_poll_spectrum(999_999, ptr::null_mut()), invalid);
        assert_eq!(vn_loopback_destroy(0), invalid);

        let mut hr = 0i32;
        let mut out_bytes = VnOwnedBytes::empty();
        assert_eq!(vn_volume_create(0, ptr::null_mut(), &raw mut hr), invalid);
        assert_eq!(vn_volume_destroy(999_999), invalid);
        assert_eq!(vn_volume_set_state(1, f32::NAN, 0, &raw mut hr), invalid);
        assert_eq!(
            vn_audio_mixer_snapshot_postcard(999_999, &raw mut out_bytes, &raw mut hr),
            invalid
        );
        assert_eq!(
            vn_audio_enumerate_devices_postcard(999_999, 0, &raw mut out_bytes, &raw mut hr),
            invalid
        );
        vn_free_bytes(out_bytes.ptr, out_bytes.len);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_wave_shim_roundtrips_safely() {
        let (ok, too_small) = (VnStatus::Ok as i32, VnStatus::BufferTooSmall as i32);
        let mut wave_len = 0i32;
        assert_eq!(
            vn_interaction_sounds_create_wave(0, 0, ptr::null_mut(), 0, &raw mut wave_len),
            too_small
        );
        assert!(wave_len > 44);
        let mut wave_buf = vec![0u8; usize::try_from(wave_len).unwrap_or(0)];
        assert_eq!(
            vn_interaction_sounds_create_wave(
                0,
                0,
                wave_buf.as_mut_ptr(),
                wave_len,
                &raw mut wave_len
            ),
            ok
        );
        assert_eq!(&wave_buf[..4], b"RIFF");
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_gate_shim_roundtrips_safely() {
        let ok = VnStatus::Ok as i32;
        let mut gate = VnInteractionGateState::default();
        assert_eq!(vn_interaction_gate_reset(&raw mut gate), ok);
        let (mut allow, mut variant, mut burst) = (0u8, 0i32, 0i32);
        assert_eq!(
            vn_interaction_gate_evaluate(
                &raw mut gate,
                0,
                1000,
                0,
                7,
                &raw mut allow,
                &raw mut variant,
                &raw mut burst
            ),
            ok
        );
        assert_eq!(allow, 1);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_fft_and_ranges_shims_validate_aliasing() {
        let (ok, invalid) = (VnStatus::Ok as i32, VnStatus::InvalidArg as i32);
        let samples = [0.5f32; 64];
        let mut fft = [VnSpectrumComplex::default(); 64];
        assert_eq!(
            vn_visualizer_windowed_fft(samples.as_ptr(), 64, fft.as_mut_ptr()),
            ok
        );
        let (mut starts, mut ends, mut last_bin) = ([0i32; 11], [0i32; 11], 0i32);
        assert_eq!(
            vn_visualizer_spectrum_update_ranges(
                48_000,
                64,
                33,
                starts.as_mut_ptr(),
                ends.as_mut_ptr(),
                &raw mut last_bin
            ),
            ok
        );
        let alias_ptr = starts.as_mut_ptr();
        assert_eq!(
            vn_visualizer_spectrum_update_ranges(
                48_000,
                64,
                33,
                alias_ptr,
                alias_ptr,
                &raw mut last_bin
            ),
            invalid
        );
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_spectrum_compute_shim_roundtrips() {
        let ok = VnStatus::Ok as i32;
        let samples = [0.25f32; 64];
        let mut fft = [VnSpectrumComplex::default(); 64];
        assert_eq!(
            vn_visualizer_windowed_fft(samples.as_ptr(), 64, fft.as_mut_ptr()),
            ok
        );
        let (mut starts, mut ends, mut last_bin) = ([0i32; 11], [0i32; 11], 0i32);
        assert_eq!(
            vn_visualizer_spectrum_update_ranges(
                48_000,
                64,
                33,
                starts.as_mut_ptr(),
                ends.as_mut_ptr(),
                &raw mut last_bin
            ),
            ok
        );
        let mut scratch = vec![0.0f64; usize::try_from(last_bin + 1).unwrap_or(0)];
        let mut energies = [0.0f64; 11];
        assert_eq!(
            vn_visualizer_spectrum_compute(
                fft.as_ptr(),
                64,
                starts.as_ptr(),
                ends.as_ptr(),
                last_bin,
                1.0,
                scratch.as_mut_ptr(),
                energies.as_mut_ptr()
            ),
            ok
        );
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_dsp_targets_and_loopback_stop_guards() {
        let (ok, invalid) = (VnStatus::Ok as i32, VnStatus::InvalidArg as i32);
        let energies = [0.1f64; 11];
        let mut dsp = VnVisualizerDspState::default();
        assert_eq!(vn_visualizer_dsp_reset(&raw mut dsp), ok);
        let mut targets = [0.0f32; 5];
        assert_eq!(
            vn_visualizer_compute_display_targets(
                energies.as_ptr(),
                11,
                0.25,
                &raw mut dsp,
                targets.as_mut_ptr()
            ),
            ok
        );
        assert_eq!(vn_loopback_stop(0), invalid);
        assert_eq!(vn_loopback_stop(999_999_999), ok);
    }

    #[test]
    fn two_call_u16_query_returns_buffer_too_small_for_null_zero_cap() {
        let mut out_len = -1i32;
        assert_eq!(
            write_u16_two_call(ptr::null_mut(), 0, &raw mut out_len, &[65, 66]),
            Err(VnStatus::BufferTooSmall)
        );
        assert_eq!(out_len, 2);

        let mut small = [0u16; 1];
        assert_eq!(
            write_u16_two_call(small.as_mut_ptr(), 1, &raw mut out_len, &[65, 66]),
            Err(VnStatus::BufferTooSmall)
        );
        assert_eq!(out_len, 2);

        let mut exact = [0u16; 2];
        assert_eq!(
            write_u16_two_call(exact.as_mut_ptr(), 2, &raw mut out_len, &[65, 66]),
            Ok(())
        );
        assert_eq!(exact, [65, 66]);
        assert_eq!(
            write_u16_two_call(ptr::null_mut(), 0, &raw mut out_len, &[]),
            Ok(())
        );
        assert_eq!(out_len, 0);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_spotlight_endpoint_open_and_default_endpoint_guards() {
        let invalid = VnStatus::InvalidArg as i32;
        let fail = VnStatus::Fail as i32;
        let (mut ep, mut hr) = (0i64, 0i32);
        assert_eq!(
            vn_volume_endpoint_open(0, &raw mut ep, &raw mut hr),
            invalid
        );
        assert_eq!(vn_interaction_play(-1, 0, 1.0, 0), invalid);
        assert_eq!(vn_interaction_play(10, 0, 1.0, 0), invalid);
        assert_eq!(vn_interaction_play(0, 6, 1.0, 0), invalid);
        assert_eq!(vn_interaction_play(0, 0, f32::NAN, 0), invalid);

        let long_path = vec![u16::from(b'a'); 32_768];
        assert_eq!(
            vn_spotlight_sfx_load(long_path.as_ptr(), 32_768, &raw mut hr),
            invalid
        );
        assert_eq!(vn_spotlight_sfx_play(0.5), fail);

        let long_id = [u16::from(b'x'); 512];
        let (mut console_hr, mut media_hr, mut comms_hr) = (0i32, 0i32, 0i32);
        assert_eq!(
            vn_audio_set_default_endpoint(
                long_id.as_ptr(),
                512,
                &raw mut console_hr,
                &raw mut media_hr,
                &raw mut comms_hr
            ),
            invalid
        );
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_loopback_resolve_rejects_oversize_request() {
        let invalid = VnStatus::InvalidArg as i32;
        let over_req = [u16::from(b'd'); 1025];
        let mut out_len = 0i32;
        assert_eq!(
            vn_loopback_resolve_device_id(
                over_req.as_ptr(),
                1025,
                ptr::null_mut(),
                0,
                &raw mut out_len
            ),
            invalid
        );
    }

    #[test]
    fn abi_v2_visualizer_hashes_validate_and_roundtrip() {
        let (ok, invalid) = (VnStatus::Ok as i32, VnStatus::InvalidArg as i32);
        let mut hashes = VnVisualizerHashesPod::default();
        assert_eq!(
            vn_visualizer_compute_hashes_v2(ptr::null(), 0, ptr::null_mut()),
            invalid
        );
        assert_eq!(
            vn_visualizer_compute_hashes_v2(ptr::null(), 3, &raw mut hashes),
            invalid
        );
        assert_eq!(
            vn_visualizer_compute_hashes_v2([0xFFu8, 0xFEu8].as_ptr(), 2, &raw mut hashes),
            invalid
        );
        assert_eq!(
            vn_visualizer_compute_hashes_v2(ptr::null(), 0, &raw mut hashes),
            ok
        );
        let sid = "track:V-Notch♪";
        let sid_len = u32::try_from(sid.len()).unwrap();
        assert_eq!(
            vn_visualizer_compute_hashes_v2(sid.as_ptr(), sid_len, &raw mut hashes),
            ok
        );
        assert_ne!(hashes.no_audio_hash, [0; 5]);
    }

    #[test]
    fn abi_v2_visualizer_spring_validates_and_steps() {
        let (ok, invalid) = (VnStatus::Ok as i32, VnStatus::InvalidArg as i32);
        let mut out = VnVisualizerSpringState::default();
        assert_eq!(
            vn_visualizer_step_spring_v2(ptr::null(), &raw mut out),
            invalid
        );
        let bad = VnVisualizerSpringReq {
            value: 0.0,
            velocity: 0.0,
            target: 1.0,
            dt: -0.01,
        };
        assert_eq!(
            vn_visualizer_step_spring_v2(&raw const bad, &raw mut out),
            invalid
        );
        let req = VnVisualizerSpringReq {
            value: 0.0,
            velocity: 0.0,
            target: 1.0,
            dt: 0.016,
        };
        assert_eq!(
            vn_visualizer_step_spring_v2(&raw const req, ptr::null_mut()),
            invalid
        );
        assert_eq!(
            vn_visualizer_step_spring_v2(&raw const req, &raw mut out),
            ok
        );
        assert!(out.value > 0.0 && out.value < 1.0);
    }

    fn sample_bar_frame_req(levels_len: u32) -> VnVisualizerBarFrameReq {
        VnVisualizerBarFrameReq {
            dt: 0.016,
            total_sec: 2.5,
            beat_accent: 0.55,
            no_audio_hash: [101u32; 5],
            floor_hash: [202u32; 5],
            state: 1,
            levels_len,
            has_fresh_audio: 1,
            _reserved: [0; 7],
        }
    }

    fn sample_bars_and_meta() -> (VnVisualizerBarsPod, VnVisualizerFrameMetaPod) {
        (
            VnVisualizerBarsPod {
                current_heights: [0.08; 5],
                smoothed_heights: [0.08; 5],
                ..Default::default()
            },
            VnVisualizerFrameMetaPod {
                current_opacity: 0.2,
                is_settled: 0,
                _reserved: [0; 7],
            },
        )
    }

    fn call_bar_frame_v2(
        req: &VnVisualizerBarFrameReq,
        levels: *const f32,
        bars: &mut VnVisualizerBarsPod,
        meta: &mut VnVisualizerFrameMetaPod,
    ) -> i32 {
        vn_visualizer_bar_frame_v2(req, levels, &raw mut *bars, &raw mut *meta)
    }

    #[test]
    fn abi_v2_bar_frame_validates_and_steps() {
        let (ok, invalid) = (VnStatus::Ok as i32, VnStatus::InvalidArg as i32);
        let levels = [0.2f32, 0.5, 0.9, 0.4, 0.1];
        let (mut bars, mut meta) = sample_bars_and_meta();
        let bad_req = sample_bar_frame_req(4);
        assert_eq!(
            call_bar_frame_v2(&bad_req, levels.as_ptr(), &mut bars, &mut meta),
            invalid
        );
        let ok_req = sample_bar_frame_req(5);
        assert_eq!(
            call_bar_frame_v2(&ok_req, ptr::null(), &mut bars, &mut meta),
            invalid
        );
        assert_eq!(
            call_bar_frame_v2(&ok_req, levels.as_ptr(), &mut bars, &mut meta),
            ok
        );
        assert!(meta.current_opacity > 0.2);
        assert!(
            bars.draw_heights
                .iter()
                .all(|&h| h.is_finite() && h >= 0.08)
        );
    }

    #[test]
    fn abi_v2_create_wave_and_classify_validate_and_roundtrip() {
        let (ok, invalid) = (VnStatus::Ok as i32, VnStatus::InvalidArg as i32);
        let mut wave_bytes = VnOwnedBytes::empty();
        assert_eq!(
            vn_interaction_sounds_create_wave_v2(ptr::null(), &raw mut wave_bytes),
            invalid
        );
        let bad_wave = VnCreateWaveReq { cue: 0, variant: 6 };
        assert_eq!(
            vn_interaction_sounds_create_wave_v2(&raw const bad_wave, &raw mut wave_bytes),
            invalid
        );
        assert!(wave_bytes.ptr.is_null());
        let wave_req = VnCreateWaveReq { cue: 7, variant: 2 };
        assert_eq!(
            vn_interaction_sounds_create_wave_v2(&raw const wave_req, &raw mut wave_bytes),
            ok
        );
        assert!(!wave_bytes.ptr.is_null() && wave_bytes.len > 44);
        // SAFETY: `wave_bytes.ptr` is allocated by `vn_interaction_sounds_create_wave_v2` for `wave_bytes.len` bytes.
        let hdr = unsafe { std::slice::from_raw_parts(wave_bytes.ptr, 4) };
        assert_eq!(hdr, b"RIFF");
        assert_eq!(vn_free_bytes(wave_bytes.ptr, wave_bytes.len), ok);
    }

    #[test]
    fn abi_v2_classify_action_validates_and_roundtrips() {
        let (ok, invalid) = (VnStatus::Ok as i32, VnStatus::InvalidArg as i32);
        let mut kind = -1i32;
        assert_eq!(
            vn_interaction_sounds_classify_action_v2(ptr::null(), 1, 0, &raw mut kind),
            invalid
        );
        assert_eq!(
            vn_interaction_sounds_classify_action_v2([0x80u8].as_ptr(), 1, 0, &raw mut kind),
            invalid
        );
        let save_btn = "SaveChangesButton";
        let len = u32::try_from(save_btn.len()).unwrap();
        assert_eq!(
            vn_interaction_sounds_classify_action_v2(save_btn.as_ptr(), len, 0, &raw mut kind),
            ok
        );
        assert_eq!(kind, 7);
        assert_eq!(
            vn_interaction_sounds_classify_action_v2(ptr::null(), 0, 1, &raw mut kind),
            ok
        );
        assert_eq!(kind, 3);
    }

    #[test]
    fn abi_v2_gate_and_glyph_validate_and_roundtrip() {
        let (ok, invalid) = (VnStatus::Ok as i32, VnStatus::InvalidArg as i32);
        assert_eq!(vn_interaction_gate_reset_v2(ptr::null_mut()), invalid);
        let mut gate = VnInteractionGateStateV2::default();
        assert_eq!(vn_interaction_gate_reset_v2(&raw mut gate), ok);
        let mut gate_res = VnInteractionGateEvalResult::default();
        let req = VnInteractionGateEvalReq {
            now_ms: 1_000,
            cue: 0,
            random: 9,
            has_override: 0,
            _reserved: [0; 7],
        };
        assert_eq!(
            vn_interaction_gate_evaluate_v2(&raw mut gate, ptr::null(), &raw mut gate_res),
            invalid
        );
        assert_eq!(
            vn_interaction_gate_evaluate_v2(&raw mut gate, &raw const req, &raw mut gate_res),
            ok
        );
        assert_eq!(gate_res.allow, 1);
    }

    #[test]
    fn abi_v2_glyph_validates_and_roundtrips() {
        let (ok, invalid) = (VnStatus::Ok as i32, VnStatus::InvalidArg as i32);
        let mut glyph = 0u32;
        assert_eq!(
            vn_audio_select_mixer_icon_glyph_v2(ptr::null(), &raw mut glyph),
            invalid
        );
        let greq = VnMixerIconGlyphReq {
            scalar: 0.5,
            muted: 0,
            _reserved: [0; 3],
        };
        assert_eq!(
            vn_audio_select_mixer_icon_glyph_v2(&raw const greq, &raw mut glyph),
            ok
        );
        assert_eq!(glyph, 0xE994);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn abi_v2_hashes_match_legacy_shim() {
        let ok = VnStatus::Ok as i32;
        let sid = "session:spotify-♫-42";
        let sid_u16: Vec<u16> = sid.encode_utf16().collect();
        let (mut leg_na, mut leg_fl) = ([0u32; 5], [0u32; 5]);
        let u16_len = i32::try_from(sid_u16.len()).unwrap();
        assert_eq!(
            vn_visualizer_compute_hashes(
                sid_u16.as_ptr(),
                u16_len,
                leg_na.as_mut_ptr(),
                leg_fl.as_mut_ptr()
            ),
            ok
        );
        let mut hashes = VnVisualizerHashesPod::default();
        let u8_len = u32::try_from(sid.len()).unwrap();
        assert_eq!(
            vn_visualizer_compute_hashes_v2(sid.as_ptr(), u8_len, &raw mut hashes),
            ok
        );
        assert_eq!(hashes.no_audio_hash, leg_na);
        assert_eq!(hashes.floor_hash, leg_fl);
    }

    #[cfg(feature = "legacy-shims")]
    fn assert_f64_parity(lhs: f64, rhs: f64) {
        #[cfg(not(miri))]
        assert_eq!(lhs.to_bits(), rhs.to_bits());
        #[cfg(miri)]
        assert!((lhs - rhs).abs() < 1e-12, "Miri ULP drift: {lhs} vs {rhs}");
    }

    #[cfg(feature = "legacy-shims")]
    fn assert_f64x5_parity(lhs: &[f64; 5], rhs: &[f64; 5]) {
        for (&a, &b) in lhs.iter().zip(rhs) {
            assert_f64_parity(a, b);
        }
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn abi_v2_spring_matches_legacy_shim() {
        let ok = VnStatus::Ok as i32;
        let (mut pos, mut vel) = (0.15f64, 0.35f64);
        assert_eq!(
            vn_visualizer_step_spring(&raw mut pos, &raw mut vel, 0.9, 0.016),
            ok
        );
        let req = VnVisualizerSpringReq {
            value: 0.15,
            velocity: 0.35,
            target: 0.9,
            dt: 0.016,
        };
        let mut out = VnVisualizerSpringState::default();
        assert_eq!(
            vn_visualizer_step_spring_v2(&raw const req, &raw mut out),
            ok
        );
        assert_f64_parity(out.value, pos);
        assert_f64_parity(out.velocity, vel);
    }

    #[cfg(feature = "legacy-shims")]
    fn run_legacy_bar_frame(
        req: &VnVisualizerBarFrameReq,
        levels: &[f32; 5],
    ) -> (VnVisualizerBarsPod, VnVisualizerFrameMetaPod) {
        let (mut bars, mut meta) = sample_bars_and_meta();
        let rc = vn_visualizer_bar_frame(
            req.state,
            req.dt,
            req.total_sec,
            req.has_fresh_audio,
            req.beat_accent,
            levels.as_ptr(),
            req.no_audio_hash.as_ptr(),
            req.floor_hash.as_ptr(),
            &raw mut meta.current_opacity,
            bars.current_heights.as_mut_ptr(),
            bars.smoothed_heights.as_mut_ptr(),
            bars.sorted_heights.as_mut_ptr(),
            bars.draw_heights.as_mut_ptr(),
            &raw mut meta.is_settled,
        );
        assert_eq!(rc, VnStatus::Ok as i32);
        (bars, meta)
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn abi_v2_bar_frame_matches_legacy_shim() {
        let req = sample_bar_frame_req(5);
        let levels = [0.1f32, 0.45, 0.85, 0.6, 0.25];
        let (leg_bars, leg_meta) = run_legacy_bar_frame(&req, &levels);
        let (mut bars, mut meta) = sample_bars_and_meta();
        assert_eq!(
            call_bar_frame_v2(&req, levels.as_ptr(), &mut bars, &mut meta),
            VnStatus::Ok as i32
        );
        assert_f64_parity(meta.current_opacity, leg_meta.current_opacity);
        assert_eq!(meta.is_settled, leg_meta.is_settled);
        assert_f64x5_parity(&bars.current_heights, &leg_bars.current_heights);
        assert_f64x5_parity(&bars.smoothed_heights, &leg_bars.smoothed_heights);
        assert_f64x5_parity(&bars.sorted_heights, &leg_bars.sorted_heights);
        assert_f64x5_parity(&bars.draw_heights, &leg_bars.draw_heights);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn abi_v2_create_wave_matches_legacy_shim() {
        let ok = VnStatus::Ok as i32;
        for (cue, variant) in [(0, 0), (1, 3), (6, 5), (9, 2)] {
            let mut leg_len = 0i32;
            let _ = vn_interaction_sounds_create_wave(
                cue,
                variant,
                ptr::null_mut(),
                0,
                &raw mut leg_len,
            );
            let mut leg_buf = vec![0u8; usize::try_from(leg_len).unwrap()];
            assert_eq!(
                vn_interaction_sounds_create_wave(
                    cue,
                    variant,
                    leg_buf.as_mut_ptr(),
                    leg_len,
                    &raw mut leg_len
                ),
                ok
            );
            let req = VnCreateWaveReq { cue, variant };
            let mut wave = VnOwnedBytes::empty();
            assert_eq!(
                vn_interaction_sounds_create_wave_v2(&raw const req, &raw mut wave),
                ok
            );
            let n = usize::try_from(wave.len).unwrap();
            // SAFETY: `wave.ptr` is allocated by `vn_interaction_sounds_create_wave_v2` for `n` bytes.
            let slice = unsafe { std::slice::from_raw_parts(wave.ptr, n) };
            assert_eq!(slice, leg_buf.as_slice());
            assert_eq!(vn_free_bytes(wave.ptr, wave.len), ok);
        }
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn abi_v2_classify_action_matches_legacy_shim() {
        let ok = VnStatus::Ok as i32;
        for (name, is_tab) in [
            ("DeleteSelectedButton", 0u8),
            ("SaveProfile", 0),
            ("CustomItem", 1),
            ("", 0),
        ] {
            let u16s: Vec<u16> = name.encode_utf16().collect();
            let (mut leg_cue, mut v2_cue) = (-1i32, -1i32);
            let u16_len = i32::try_from(u16s.len()).unwrap();
            let u8_len = u32::try_from(name.len()).unwrap();
            assert_eq!(
                vn_interaction_sounds_classify_action(
                    u16s.as_ptr(),
                    u16_len,
                    is_tab,
                    &raw mut leg_cue
                ),
                ok
            );
            assert_eq!(
                vn_interaction_sounds_classify_action_v2(
                    name.as_ptr(),
                    u8_len,
                    is_tab,
                    &raw mut v2_cue
                ),
                ok
            );
            assert_eq!(v2_cue, leg_cue);
        }
    }

    #[cfg(feature = "legacy-shims")]
    fn assert_gate_step_parity(
        leg_gate: &mut VnInteractionGateState,
        v2_gate: &mut VnInteractionGateStateV2,
        step: (i32, i64, u8, u32),
    ) {
        let ok = VnStatus::Ok as i32;
        let (cue, now_ms, has_ovr, rnd) = step;
        let (mut allow, mut variant, mut burst) = (0u8, 0i32, 0i32);
        assert_eq!(
            vn_interaction_gate_evaluate(
                leg_gate,
                cue,
                now_ms,
                has_ovr,
                rnd,
                &raw mut allow,
                &raw mut variant,
                &raw mut burst
            ),
            ok
        );
        let req = VnInteractionGateEvalReq {
            now_ms,
            cue,
            random: rnd,
            has_override: has_ovr,
            _reserved: [0; 7],
        };
        let mut res = VnInteractionGateEvalResult::default();
        assert_eq!(
            vn_interaction_gate_evaluate_v2(v2_gate, &raw const req, &raw mut res),
            ok
        );
        assert_eq!(
            (res.allow, res.variant, res.burst_count),
            (allow, variant, burst)
        );
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn abi_v2_gate_matches_legacy_shim() {
        let ok = VnStatus::Ok as i32;
        let (mut leg_gate, mut v2_gate) = (
            VnInteractionGateState::default(),
            VnInteractionGateStateV2::default(),
        );
        assert_eq!(vn_interaction_gate_reset(&raw mut leg_gate), ok);
        assert_eq!(vn_interaction_gate_reset_v2(&raw mut v2_gate), ok);
        for step in [
            (0, 1000i64, 0u8, 11u32),
            (0, 1020, 0, 12),
            (4, 1100, 0, 13),
            (4, 1200, 1, 14),
        ] {
            assert_gate_step_parity(&mut leg_gate, &mut v2_gate, step);
        }
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn abi_v2_glyph_matches_legacy_shim() {
        let ok = VnStatus::Ok as i32;
        for (scalar, muted) in [
            (0.0f32, 0u8),
            (0.01, 0),
            (0.02, 0),
            (0.5, 0),
            (0.9, 0),
            (0.9, 1),
            (f32::NAN, 0),
        ] {
            let (mut leg_cp, mut v2_cp) = (0i32, 0u32);
            assert_eq!(
                vn_audio_mixer_select_icon_glyph(scalar, muted, &raw mut leg_cp),
                ok
            );
            let req = VnMixerIconGlyphReq {
                scalar,
                muted,
                _reserved: [0; 3],
            };
            assert_eq!(
                vn_audio_select_mixer_icon_glyph_v2(&raw const req, &raw mut v2_cp),
                ok
            );
            assert_eq!(v2_cp, leg_cp.cast_unsigned());
        }
    }

    #[test]
    fn abi_v2_audio_session_snapshot_rejects_invalid_handles_under_miri() {
        let mut out_bytes = VnOwnedBytes::empty();
        let mut out_hr = 0i32;
        assert_eq!(
            vn_audio_sessions_open(ptr::null_mut(), ptr::null_mut(), ptr::null_mut()),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(
            vn_audio_sessions_close(999_999),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(
            vn_audio_session_get_string_v2(999_999, 0, 0, &raw mut out_bytes),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(vn_audio_volume_close(999_999), VnStatus::InvalidArg as i32);
        assert_eq!(
            vn_audio_volume_set_volume(999_999, f32::NAN, &raw mut out_hr),
            VnStatus::InvalidArg as i32
        );
    }
}
