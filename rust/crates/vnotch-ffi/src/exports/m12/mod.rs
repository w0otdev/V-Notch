//! M12 Glass GPU C ABI 2.2 exports and unified `D3D9Presenter` API.

mod cpu_abi;
mod magcap_abi;
mod pods;
mod presenter_abi;

pub use cpu_abi::*;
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
        assert_eq!(size_of::<VnGlassBlurFrameReq>(), 24);
        assert_eq!(size_of::<VnGlassMapRequestV4>(), 168);
        assert_eq!(core::mem::offset_of!(VnGlassBlurFrameReq, passes), 16);
        assert_eq!(
            core::mem::offset_of!(VnGlassMapRequestV4, power_factor),
            152
        );
        assert_eq!(
            core::mem::offset_of!(VnGlassMapRequestV4, anchor_top_center),
            160
        );
    }

    #[test]
    fn blur_frame_request_preserves_copy_and_rejects_invalid_buffers() {
        let src = [1u8, 2, 3, 255];
        let mut dst = [0u8; 4];
        let mut scratch = [0u8; 4];
        let radii = [0];
        let req = VnGlassBlurFrameReq {
            radii: radii.as_ptr(),
            width: 1,
            height: 1,
            passes: 1,
            reserved: 0,
        };
        assert_eq!(
            vn_glass_blur_frame_v3(
                &raw const req,
                src.as_ptr(),
                dst.as_mut_ptr(),
                scratch.as_mut_ptr()
            ),
            0
        );
        assert_eq!(dst, src);
        assert_eq!(
            vn_glass_blur_frame_v3(
                &raw const req,
                src.as_ptr(),
                dst.as_mut_ptr(),
                dst.as_mut_ptr()
            ),
            VnStatus::InvalidArg as i32
        );
    }

    #[test]
    fn glass_frame_requests_reject_null_pointers() {
        let src = [1u8, 2, 3, 255];
        let mut dst = [0u8; 4];
        let mut scratch = [0u8; 4];
        assert_eq!(
            vn_glass_blur_frame_v3(
                core::ptr::null(),
                src.as_ptr(),
                dst.as_mut_ptr(),
                scratch.as_mut_ptr()
            ),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(
            vn_glass_build_refraction_map_v4(
                core::ptr::null(),
                core::ptr::null(),
                0,
                core::ptr::null_mut()
            ),
            VnStatus::InvalidArg as i32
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
        assert_eq!(vn_backdrop_shutdown_v2(), VnStatus::Ok as i32);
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
        assert_default_refraction_map_matches(map_p, &lut, &map);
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

    fn assert_default_refraction_map_matches(
        params: VnGlassMapParamsV2,
        lut: &[f64; 64],
        map: &[i32],
    ) {
        let optics = vnotch_core::glass::GlassMapOpticsExt::default();
        let req = VnGlassMapRequestV4 {
            params,
            power_factor: optics.power_factor,
            anchor_top_center: u8::from(optics.anchor_top_center_distortion),
            reserved: [0; 7],
        };
        let mut extended_map = vec![0i32; map.len()];
        assert_eq!(
            vn_glass_build_refraction_map_v4(
                &raw const req,
                lut.as_ptr(),
                64,
                extended_map.as_mut_ptr()
            ),
            0
        );
        assert_eq!(extended_map, map);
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
