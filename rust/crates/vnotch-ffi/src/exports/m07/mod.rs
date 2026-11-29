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
}
