//! M12 Glass GPU C ABI 2.2 exports, unified `D3D9Presenter` API, and frozen ABI 2.1 shims.

mod cpu_abi;
#[cfg(feature = "legacy-shims")]
mod legacy_shims;
mod magcap_abi;
mod pods;
mod presenter_abi;

pub use cpu_abi::*;
#[cfg(feature = "legacy-shims")]
pub use legacy_shims::*;
pub use magcap_abi::*;
pub use pods::*;
pub use presenter_abi::*;

#[cfg(test)]
mod tests {
    use core::mem::size_of;

    use super::*;
    use crate::abi::VnStatus;

    #[test]
    fn pod_sizes_match_abi_spec() {
        assert_eq!(size_of::<VnGpuFrame>(), 536);
        assert_eq!(size_of::<VnGpuDiagnostics>(), 32);
        assert_eq!(size_of::<VnGlassPresenterCreateRequest>(), 32);
        assert_eq!(size_of::<VnGlassPresenterRecreateRequest>(), 24);
        assert_eq!(size_of::<VnGlassPresenterOpenResult>(), 24);
        assert_eq!(size_of::<VnPixelUploadSlice>(), 16);
        assert_eq!(size_of::<VnGlassMapParams>(), 152);
        assert_eq!(size_of::<VnGlassBackdropOpticsOut>(), 32);
        assert_eq!(size_of::<VnCpuRimOpacities>(), 72);
        assert_eq!(size_of::<VnDynamicFresnelStep>(), 90);
        assert_eq!(size_of::<VnGlassInteractionState>(), 128);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn cpu_kernel_hash_and_blur_round_trip() {
        let input = [
            10u8, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255,
        ];
        let (mut lo, mut hi, mut fp) = (0u64, 0u64, 0u64);
        let len = i32::try_from(input.len()).unwrap_or(0);
        assert_eq!(
            vn_glass_frame_hash_128(input.as_ptr(), len, &raw mut lo, &raw mut hi),
            VnStatus::Ok as i32
        );
        assert_ne!(lo | hi, 0);
        assert_eq!(
            vn_glass_frame_fingerprint_compute(core::ptr::null(), 10, 10, &raw mut fp),
            VnStatus::Ok as i32
        );
        assert_eq!(fp, 0);
        assert_eq!(
            vn_glass_frame_fingerprint_compute(input.as_ptr(), 4, 1, &raw mut fp),
            VnStatus::Ok as i32
        );
        let (mut horiz, mut vert) = ([0u8; 16], [0u8; 16]);
        assert_eq!(
            vn_glass_box_blur_horizontal(input.as_ptr(), horiz.as_mut_ptr(), 4, 1, 0, 1),
            VnStatus::Ok as i32
        );
        assert_eq!(
            vn_glass_box_blur_vertical(horiz.as_ptr(), vert.as_mut_ptr(), 4, 1, 1, 0, 4),
            VnStatus::Ok as i32
        );
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn cpu_kernel_delta_radii_and_squircle() {
        let input = [
            10u8, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255,
        ];
        let mut dst = [0u8; 16];
        let (mut top, mut bottom, mut written) = (-1i32, -1i32, -1i32);
        let st = vn_glass_upload_delta_copy_changed_rows(
            input.as_ptr(),
            8,
            dst.as_mut_ptr(),
            8,
            8,
            2,
            &raw mut top,
            &raw mut bottom,
        );
        assert_eq!((st, top, bottom), (VnStatus::Ok as i32, 0, 2));
        let mut radii = [0i32; 4];
        assert_eq!(
            vn_glass_gaussian_box_radii(4.0, 3, radii.as_mut_ptr(), 2, &raw mut written),
            VnStatus::BufferTooSmall as i32
        );
        assert_eq!(written, 0);
        assert_eq!(
            vn_glass_gaussian_box_radii(4.0, 3, radii.as_mut_ptr(), 4, &raw mut written),
            VnStatus::Ok as i32
        );
        assert_eq!(written, 3);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn cpu_kernel_squircle_round_trip() {
        let (mut cos_buf, mut sin_buf) = ([0.0f64; 16], [0.0f64; 16]);
        assert_eq!(
            vn_glass_compute_squircle_lut(2.0, 16, cos_buf.as_mut_ptr(), sin_buf.as_mut_ptr()),
            VnStatus::Ok as i32
        );
        assert!(cos_buf[0].abs() < 1e-12);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn cpu_kernel_optics_round_trip() {
        let samples = [0x0040_80C0i32; 8];
        let mut optics = VnGlassBackdropOpticsOut {
            red: 0,
            green: 0,
            blue: 0,
            reserved: 0,
            light_x: 0.0,
            light_y: 0.0,
            contrast: 0.0,
            outside_rgb: 0,
        };
        assert_eq!(
            vn_glass_analyze_backdrop_samples(samples.as_ptr(), 8, 4, 2, &raw mut optics),
            VnStatus::Ok as i32
        );
        assert_eq!(optics.red, 0x40);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn cpu_kernel_binder_step_round_trip() {
        // SAFETY: zero-initialized POD structs hold only numeric fields.
        let mut rim: VnCpuRimOpacities = unsafe { core::mem::zeroed() };
        assert_eq!(
            vn_glass_binder_compute_cpu_rim_opacities(0.5, 0.4, 0.3, 0.2, &raw mut rim),
            VnStatus::Ok as i32
        );
        assert!(rim.active_fresnel > 0.0);
        // SAFETY: zero-initialized POD structs hold only numeric fields.
        let mut step: VnDynamicFresnelStep = unsafe { core::mem::zeroed() };
        let status = vn_glass_binder_step_dynamic_fresnel(
            1000,
            500,
            0.8,
            0.5,
            0.2,
            0.4,
            200,
            180,
            160,
            0.0,
            0.0,
            0.0,
            128,
            128,
            128,
            &raw mut step,
        );
        assert_eq!(status, VnStatus::Ok as i32);
    }

    #[test]
    fn policy_adapter_scoring_and_interaction_round_trip() {
        let mut score = 0i64;
        let utf8 = b"NVIDIA GeForce RTX 4090";
        let utf8_len = i32::try_from(utf8.len()).unwrap_or(0);
        assert_eq!(
            vn_glass_score_d3d9_adapter_utf8(utf8.as_ptr(), utf8_len, 0x10DE, &raw mut score),
            VnStatus::Ok as i32
        );
        assert!(score > 0);
        #[cfg(feature = "legacy-shims")]
        {
            assert_eq!(
                vn_glass_score_d3d9_adapter(core::ptr::null(), 3, 0x10DE, &raw mut score),
                VnStatus::InvalidArg as i32
            );
            let (mut interval, mut submit, mut settled) = (0.0f64, 0u8, 0u8);
            assert_eq!(
                vn_glass_compute_capture_interval_ms(60, 120, 0, &raw mut interval),
                VnStatus::Ok as i32
            );
            assert_eq!(
                vn_glass_should_submit_frame(1_000_000, 0, 10_000_000, 16.0, 0, &raw mut submit),
                VnStatus::Ok as i32
            );
            assert_eq!(submit, 1);
            let mut state = VnGlassInteractionState {
                light_x: 0.5,
                light_y: -0.08,
                ..Default::default()
            };
            assert_eq!(
                vn_liquid_glass_interaction_advance(&raw mut state, 1.0 / 60.0, &raw mut settled),
                VnStatus::Ok as i32
            );
            assert_eq!(settled, 1);
        }
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn magcap_is_complete_and_unknown_destroy() {
        let mut complete = 255u8;
        assert_eq!(
            vn_magcap_is_complete_frame(10, 10, 10, 10, 40, 400, core::ptr::null_mut()),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(
            vn_magcap_is_complete_frame(10, 10, 10, 10, 40, 400, &raw mut complete),
            VnStatus::Ok as i32
        );
        assert_eq!(complete, 1);
        let mut released = 0u8;
        assert_eq!(
            vn_magcap_destroy(9_999_999, &raw mut released),
            VnStatus::Ok as i32
        );
        assert_eq!(released, 1);
    }

    #[cfg(feature = "legacy-shims")]
    fn make_synthetic_magcap_handle() -> i64 {
        let mut handle = 0i64;
        assert_eq!(vn_magcap_create(&raw mut handle), VnStatus::Ok as i32);
        let mut src = vec![0u8; 16 * 16 * 4];
        for px in src.as_chunks_mut::<4>().0 {
            *px = [11, 22, 33, 255];
        }
        let sl = i32::try_from(src.len()).unwrap_or(0);
        assert_eq!(
            vn_magcap_test_install_frame(handle, 1, 1, 16, 16, src.as_ptr(), sl, 0),
            VnStatus::Ok as i32
        );
        handle
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn magcap_synthetic_install_capture_and_status() {
        let handle = make_synthetic_magcap_handle();
        let (mut ready, mut running, mut usable, mut ok) = (0u8, 0u8, 0u8, 0u8);
        assert_eq!(
            vn_magcap_get_state(handle, &raw mut ready, &raw mut running),
            VnStatus::Ok as i32
        );
        assert_eq!((ready, running), (1, 1));
        assert_eq!(
            vn_magcap_has_usable_frame(handle, 0, 0, 8, 8, &raw mut usable),
            VnStatus::Ok as i32
        );
        assert_eq!(usable, 1);
        let mut out_px = vec![0u8; 8 * 8 * 4];
        assert_eq!(
            vn_magcap_capture_into(handle, 0, 0, 8, 8, out_px.as_mut_ptr(), &raw mut ok),
            VnStatus::Ok as i32
        );
        assert_eq!(ok, 1);
        assert_eq!(&out_px[..4], &[11, 22, 33, 255]);
        assert_magcap_invalid_rect_returns_ok_zero(handle);
        assert_magcap_debug_ready(handle);
        let mut released = 0u8;
        assert_eq!(
            vn_magcap_destroy(handle, &raw mut released),
            VnStatus::Ok as i32
        );
    }

    #[cfg(feature = "legacy-shims")]
    fn assert_magcap_invalid_rect_returns_ok_zero(handle: i64) {
        let (mut ok, mut usable) = (1u8, 1u8);
        assert_eq!(
            vn_magcap_capture_into(handle, 0, 0, 0, 8, core::ptr::null_mut(), &raw mut ok),
            VnStatus::Ok as i32
        );
        assert_eq!(ok, 0);
        assert_eq!(
            vn_magcap_has_usable_frame(handle, 0, 0, -1, 8, &raw mut usable),
            VnStatus::Ok as i32
        );
        assert_eq!(usable, 0);
    }

    #[cfg(feature = "legacy-shims")]
    fn assert_magcap_debug_ready(handle: i64) {
        let (mut dbg_buf, mut dbg_len) = ([0u16; 256], 0i32);
        assert_eq!(
            vn_magcap_debug_status(
                handle,
                0,
                0,
                8,
                8,
                dbg_buf.as_mut_ptr(),
                256,
                &raw mut dbg_len
            ),
            VnStatus::Ok as i32
        );
        let msg = String::from_utf16_lossy(&dbg_buf[..usize::try_from(dbg_len).unwrap_or(0)]);
        assert!(
            msg.contains("ready=1 running=1"),
            "unexpected status: {msg}"
        );
    }

    #[test]
    fn presenter_abi_invalid_arg_guards() {
        let mut out_res = VnGlassPresenterOpenResult::default();
        assert_eq!(
            vn_glass_presenter_create(core::ptr::null(), &raw mut out_res),
            VnStatus::InvalidArg as i32
        );
        let bad_req = VnGlassPresenterCreateRequest {
            hwnd: 0,
            adapter_name_utf8: core::ptr::null_mut(),
            surface_width: 64,
            surface_height: 64,
            name_cap: 0,
            flags: 0,
        };
        assert_eq!(
            vn_glass_presenter_create(&raw const bad_req, &raw mut out_res),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(
            vn_glass_presenter_destroy(999_999),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(vn_backdrop_shutdown(), VnStatus::Ok as i32);
    }

    #[repr(C, align(16))]
    struct AlignedTestBuf([u8; 64]);

    #[allow(
        clippy::cast_ptr_alignment,
        reason = "test intentionally produces misaligned pointers to verify FFI alignment checks"
    )]
    fn unaligned_ptr<T>(raw: &mut AlignedTestBuf) -> *mut T {
        raw.0.as_mut_ptr().wrapping_add(1).cast::<T>()
    }

    #[test]
    fn alignment_guards_reject_misaligned_pointers() {
        let mut raw = AlignedTestBuf([0u8; 64]);
        let mut out_res = VnGlassPresenterOpenResult::default();
        let mut out_ok = 0i32;
        assert_eq!(
            vn_glass_presenter_create(unaligned_ptr(&mut raw), &raw mut out_res),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(
            vn_glass_gpu_render_v2(1, unaligned_ptr(&mut raw), &raw mut out_ok),
            VnStatus::InvalidArg as i32
        );
        #[cfg(feature = "legacy-shims")]
        assert_legacy_alignment_guards(&mut raw);
    }

    #[cfg(feature = "legacy-shims")]
    fn assert_legacy_alignment_guards(raw: &mut AlignedTestBuf) {
        let mut out_u8 = 1u8;
        let mut out_hi = 0u64;
        assert_eq!(
            vn_glass_frame_hash_128([1u8; 4].as_ptr(), 4, unaligned_ptr(raw), &raw mut out_hi),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(
            vn_backdrop_composite_frame(
                0,
                0,
                4,
                4,
                unaligned_ptr(raw),
                core::ptr::null_mut(),
                0,
                &raw mut out_u8
            ),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(out_u8, 0);
        assert_eq!(
            vn_backdrop_freshness_debug(0, unaligned_ptr(raw)),
            -2_147_024_809
        );
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_gpu_invalid_arg_guards() {
        let mut values = [1i32; 28];
        assert_eq!(
            vn_backdrop_freshness_debug(0, core::ptr::null_mut()),
            -2_147_467_261
        );
        assert_eq!(vn_backdrop_freshness_debug(0, values.as_mut_ptr()), 0);
        let mut gpu_handle = 42i64;
        assert_eq!(
            vn_glass_gpu_create(0, 64, 64, &raw mut gpu_handle),
            -2_147_024_809
        );
        assert_eq!(gpu_handle, 0);
        assert_eq!(vn_glass_gpu_wait_ready(0, 9), -2_147_024_809);
        assert_eq!(vn_glass_gpu_present_ready(0, 0), -2_147_024_809);
        assert_eq!(vn_glass_gpu_capture_status(0), -2_147_024_890);
        assert_eq!(vn_glass_gpu_capture_backend(0), 0);
        assert_eq!(vn_glass_gpu_set_interval(0, 0.0), -2_147_024_809);
    }

    #[cfg(all(not(miri), feature = "legacy-shims"))]
    #[test]
    fn os_registry_and_cadence_smoke() {
        let mut enabled = 0u8;
        assert_eq!(
            vn_glass_binder_read_system_transparency(&raw mut enabled),
            VnStatus::Ok as i32
        );
        assert!(enabled <= 1);
        let (mut has_val, mut hz) = (0u8, 0i32);
        assert_eq!(
            vn_glass_display_cadence_get_refresh_rate(0, &raw mut has_val, &raw mut hz),
            VnStatus::Ok as i32
        );
    }

    #[test]
    fn abi_v2_parallel_blur_roundtrip() {
        let src: Vec<u8> = (0..(64 * 32 * 4))
            .map(|i| u8::try_from((i * 29 + 7) & 0xFF).unwrap_or(0))
            .collect();
        let (mut blur_h, mut blur_v) = (vec![0u8; src.len()], vec![0u8; src.len()]);
        let req_h = VnGlassBoxBlurReq {
            width: 64,
            height: 32,
            radius: 3,
            direction: 0,
        };
        let req_v = VnGlassBoxBlurReq {
            width: 64,
            height: 32,
            radius: 3,
            direction: 1,
        };
        assert_eq!(
            vn_glass_box_blur_v2(&raw const req_h, src.as_ptr(), blur_h.as_mut_ptr()),
            0
        );
        assert_eq!(
            vn_glass_box_blur_v2(&raw const req_v, blur_h.as_ptr(), blur_v.as_mut_ptr()),
            0
        );
    }

    fn sample_refract_map_params() -> VnGlassMapParamsV2 {
        VnGlassMapParamsV2 {
            out_w: 32,
            out_h: 16,
            src_w: 64,
            src_h: 32,
            margin: 16,
            notch_w: 24,
            notch_h: 12,
            out_scale: 1.0,
            top_corner_radius: 4.0,
            bottom_corner_radius: 4.0,
            edge_bend: 1.0,
            chromatic_aberration: 0.5,
            distortion: 0.2,
            f_power: 4.0,
            refraction_a: 0.6,
            refraction_b: 0.9,
            refraction_c: 0.14,
            refraction_d: 0.25,
            refraction: 1.0,
            z_radius: 0.3,
            ..Default::default()
        }
    }

    fn sample_refract_lut_req() -> VnGlassRefractionLutReq {
        VnGlassRefractionLutReq {
            f_power: 4.0,
            refraction_a: 0.6,
            refraction_b: 0.9,
            refraction_c: 0.14,
            refraction_d: 0.25,
        }
    }

    #[test]
    fn abi_v2_parallel_refract_map_and_render() {
        let mut lut = [0.0f64; 64];
        let lut_req = sample_refract_lut_req();
        assert_eq!(
            vn_glass_build_refraction_lut_v2(&raw const lut_req, lut.as_mut_ptr(), 64),
            0
        );
        let map_p = sample_refract_map_params();
        let (mut map, src) = (vec![0i32; 32 * 16 * 6], vec![128u8; 64 * 32 * 4]);
        assert_eq!(
            vn_glass_build_refraction_map_v2(&raw const map_p, lut.as_ptr(), 64, map.as_mut_ptr()),
            0
        );
        let mut out_px = vec![0u8; 32 * 16 * 4];
        let r_req = VnGlassRefractRenderReq {
            src_stride: 64 * 4,
            pixel_count: 32 * 16,
            sat_factor: 1.1,
            bright_add: 2.0,
            adjust_color: 1,
            reserved: [0; 3],
        };
        assert_eq!(
            vn_glass_refract_render_v2(
                &raw const r_req,
                src.as_ptr(),
                out_px.as_mut_ptr(),
                map.as_ptr()
            ),
            0
        );
    }

    #[test]
    fn abi_v2_history_roundtrip() {
        let mut hist = VnGlassFrameHistoryState::default();
        let px = [42u8; 8 * 4 * 4];
        let chk = VnGlassFrameCheckReq {
            pixels: px.as_ptr(),
            width: 8,
            height: 4,
        };
        let mut unchanged = 1u8;
        assert_eq!(
            vn_glass_frame_history_step_v2(&raw mut hist, &raw const chk, &raw mut unchanged),
            0
        );
        assert_eq!(unchanged, 0);
        assert_eq!(vn_glass_frame_history_commit_v2(&raw mut hist), 0);
        assert_eq!(
            vn_glass_frame_history_step_v2(&raw mut hist, &raw const chk, &raw mut unchanged),
            0
        );
        assert_eq!(unchanged, 1);
        assert_eq!(vn_glass_frame_history_clear_v2(&raw mut hist), 0);
    }

    #[test]
    fn abi_v2_magcap_roundtrip() {
        let (mut h, px) = (0i64, [42u8; 8 * 4 * 4]);
        assert_eq!(vn_magcap_create_v2(&raw mut h), 0);
        let inst = VnMagcapInstallFrameReq {
            pixels: px.as_ptr(),
            frame_age_ms: 0,
            width: 8,
            height: 4,
            pixel_bytes: i32::try_from(px.len()).unwrap_or(0),
            ready: 1,
            running: 1,
            reserved: [0; 2],
        };
        assert_eq!(vn_magcap_test_install_frame_v2(h, &raw const inst), 0);
        let rect = VnMagcapRect {
            x: 0,
            y: 0,
            width: 8,
            height: 4,
        };
        let mut dbg = crate::abi::VnOwnedBytes::empty();
        assert_eq!(
            vn_magcap_debug_status_utf8_v2(h, &raw const rect, &raw mut dbg),
            0
        );
        assert!(dbg.len > 0 && crate::abi::vn_free_bytes(dbg.ptr, dbg.len) == 0);
        let mut rel = 0u8;
        assert_eq!(vn_magcap_destroy_v2(h, &raw mut rel), 0);
    }

    #[test]
    fn abi_v2_geometry_roundtrip() {
        let clamp_req = VnGlassClampOriginReq {
            requested: 50,
            capture_length: 200,
            desktop_origin: 100,
            desktop_length: 1920,
        };
        let mut origin = 0i32;
        assert_eq!(
            vn_glass_clamp_capture_origin_v2(&raw const clamp_req, &raw mut origin),
            0
        );
        assert_eq!(origin, 100);
        let (mut rim, mut gain) = (0.0, 0.0);
        assert_eq!(
            vn_glass_compute_rim_width_v2(0.25, 1.0, 50.0, &raw mut rim),
            0
        );
        assert_eq!(vn_glass_edge_bend_gain_v2(1.5, &raw mut gain), 0);
        assert!(rim >= 3.0 && gain > 0.0);
    }

    #[test]
    fn abi_v2_optics_amplitude_and_margin_roundtrip() {
        let (mut amp, mut margin) = (0.0, 0i32);
        let amp_req = VnGlassRefractionAmpReq {
            rim_width: 12.5,
            refraction: 1.0,
            edge_bend: 1.5,
            bevel_mode: 1,
            reserved: 0,
        };
        assert_eq!(
            vn_glass_refraction_amplitude_v2(&raw const amp_req, &raw mut amp),
            0
        );
        let m_req = VnGlassSamplingMarginReq {
            rim_width: 12.5,
            refraction: 1.0,
            chroma: 0.5,
            distortion: 0.2,
            edge_bend: 1.5,
            bevel_mode: 1,
            reserved: 0,
        };
        assert_eq!(
            vn_glass_compute_sampling_margin_v2(&raw const m_req, &raw mut margin),
            0
        );
        assert!(amp > 0.0 && margin >= 12);
    }

    #[test]
    fn abi_v2_gpu_frame_prep_roundtrip() {
        let mut frame = VnGpuFrame {
            width: 100,
            height: 60,
            ..Default::default()
        };
        frame.lens[0][0] = 100.0;
        frame.lens[1][0] = 60.0;
        assert_eq!(vn_glass_prepare_gpu_frame_v2(&raw mut frame), 0);
        assert!((frame.lens[0][1] - 0.01).abs() < 1e-6);
    }

    #[test]
    fn abi_v2_refract_overlap_rejects_aliasing() {
        let mut buf = [0u8; 64 * 4];
        let map = [0i32; 4 * 6];
        let r_req = VnGlassRefractRenderReq {
            src_stride: 16,
            pixel_count: 4,
            sat_factor: 1.0,
            bright_add: 0.0,
            adjust_color: 0,
            reserved: [0; 3],
        };
        assert_eq!(
            vn_glass_refract_render_v2(
                &raw const r_req,
                buf.as_ptr(),
                buf.as_mut_ptr(),
                map.as_ptr()
            ),
            crate::abi::VnStatus::InvalidArg as i32
        );
    }

    #[test]
    fn abi_v2_blur_overlap_rejects_aliasing() {
        let mut buf = [0u8; 64 * 4];
        let h_req = VnGlassBoxBlurReq {
            width: 4,
            height: 4,
            radius: 1,
            direction: 0,
        };
        assert_eq!(
            vn_glass_box_blur_v2(&raw const h_req, buf.as_ptr(), buf.as_mut_ptr()),
            crate::abi::VnStatus::InvalidArg as i32
        );
        let v_req = VnGlassBoxBlurReq {
            direction: 1,
            ..h_req
        };
        assert_eq!(
            vn_glass_box_blur_v2(&raw const v_req, buf.as_ptr(), buf.as_mut_ptr()),
            crate::abi::VnStatus::InvalidArg as i32
        );
    }
}
