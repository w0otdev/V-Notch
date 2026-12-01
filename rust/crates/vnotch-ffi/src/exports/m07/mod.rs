//! C ABI exports for M07 (`audio-dsp`): naturally aligned ABI 2.2 PODs and handle-based APIs.

mod abi_v2;
mod pods;

pub use abi_v2::*;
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
