//! M13 Webcam FFI exports (ABI 2.2 POD/coarse API + frozen ABI 2.1 compatibility shims).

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
    use std::mem::{align_of, size_of};
    use std::ptr::{null, null_mut};

    use crate::abi::VnStatus;

    use super::*;

    const VN_OK: i32 = VnStatus::Ok as i32;
    const VN_ERR_INVALID_ARG: i32 = VnStatus::InvalidArg as i32;

    #[test]
    fn abi_pod_sizes_and_alignments_match_contract() {
        assert_eq!(size_of::<VnWebcamFramePod>(), 40);
        assert_eq!(align_of::<VnWebcamFramePod>(), 8);
        assert_eq!(size_of::<VnWebcamStatePod>(), 16);
        assert_eq!(align_of::<VnWebcamStatePod>(), 8);
        assert_eq!(size_of::<VnWebcamPlaneDesc>(), 20);
        assert_eq!(align_of::<VnWebcamPlaneDesc>(), 4);
        assert_eq!(size_of::<VnWebcamStartRequest>(), 24);
        assert_eq!(align_of::<VnWebcamStartRequest>(), 8);
        assert_eq!(size_of::<VnWebcamAcquireRequest>(), 24);
        assert_eq!(align_of::<VnWebcamAcquireRequest>(), 8);
        assert_eq!(size_of::<VnWebcamGpuCreateRequest>(), 16);
        assert_eq!(align_of::<VnWebcamGpuCreateRequest>(), 8);
        assert_eq!(size_of::<VnWebcamPlaneCopyRequest>(), 56);
        assert_eq!(align_of::<VnWebcamPlaneCopyRequest>(), 8);
    }

    #[test]
    fn rgb_and_gray8_exports_validate_null_overflow_under_miri() {
        let mut rgb = [10u8, 20, 30, 128, 40, 50, 60, 255];
        assert_eq!(
            vn_webcam_convert_rgb_in_place(rgb.as_mut_ptr(), 8, 1, 2),
            VN_OK
        );
        assert_eq!(rgb, [30, 20, 10, 255, 60, 50, 40, 255]);
        assert_eq!(
            vn_webcam_convert_rgb_in_place(null_mut(), 0, 1, 0),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(
            vn_webcam_convert_rgb_in_place(rgb.as_mut_ptr(), -1, 0, 0),
            VN_ERR_INVALID_ARG
        );

        let gray = [42u8, 200];
        let mut dst = [0u8; 8];
        assert_eq!(
            vn_webcam_convert_gray8_to_bgra8(gray.as_ptr(), 2, dst.as_mut_ptr()),
            VN_OK
        );
        assert_eq!(dst, [42, 42, 42, 255, 200, 200, 200, 255]);
        assert_eq!(
            vn_webcam_convert_gray8_to_bgra8(null(), 0, dst.as_mut_ptr()),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(
            vn_webcam_convert_gray8_to_bgra8(gray.as_ptr(), (i32::MAX / 4) + 1, dst.as_mut_ptr()),
            VN_ERR_INVALID_ARG
        );
    }

    #[test]
    fn yuv_and_rgb24_exports_work_under_miri() {
        let nv12 = [16u8, 128, 235, 128, 128, 128];
        let mut nv_dst = [0u8; 16];
        assert_eq!(
            vn_webcam_convert_nv12_to_bgra8(nv12.as_ptr(), 2, 2, nv_dst.as_mut_ptr()),
            VN_OK
        );
        assert_eq!(
            vn_webcam_convert_nv12_to_bgra8(nv12.as_ptr(), 3, 2, nv_dst.as_mut_ptr()),
            VN_ERR_INVALID_ARG
        );

        let yuy2 = [180u8, 200];
        let mut yuy_dst = [0u8; 4];
        assert_eq!(
            vn_webcam_convert_yuy2_to_bgra8(yuy2.as_ptr(), 1, yuy_dst.as_mut_ptr()),
            VN_OK
        );
        assert_eq!(yuy_dst[3], 255);

        let rgb24 = [1u8, 2, 3];
        assert_eq!(
            vn_webcam_convert_rgb24_to_bgra8(rgb24.as_ptr(), 1, 0, yuy_dst.as_mut_ptr()),
            VN_OK
        );
        assert_eq!(yuy_dst, [3, 2, 1, 255]);
    }

    #[test]
    fn validate_and_copy_plane_works_under_miri() {
        let src = [10u8, 20, 30, 40];
        let mut dst = [0xA5u8; 24];
        let req = VnWebcamPlaneCopyRequest {
            src: src.as_ptr(),
            desc: VnWebcamPlaneDesc {
                width: 2,
                height: 2,
                start_index: 2,
                stride: -2,
                buffer_capacity: 4,
            },
            src_cap: 4,
            format: 2,
            alpha_mode: 2,
            dst: dst.as_mut_ptr(),
            dst_pitch: 12,
            reserved: 0,
        };
        assert_eq!(vn_webcam_validate_and_copy_plane(&raw const req), VN_OK);
        assert_eq!(&dst[0..8], &[30, 30, 30, 255, 40, 40, 40, 255]);
        assert_eq!(&dst[8..12], &[0xA5; 4]);
    }

    #[test]
    fn validate_and_copy_plane_rejects_bad_dims_and_cap_before_slicing_under_miri() {
        let tiny_src = [1u8; 2];
        let mut tiny_dst = [0u8; 1];
        let mut req = VnWebcamPlaneCopyRequest {
            src: tiny_src.as_ptr(),
            desc: VnWebcamPlaneDesc {
                width: 4,
                height: 4,
                start_index: 0,
                stride: 16,
                buffer_capacity: 2,
            },
            src_cap: 2,
            format: 0,
            alpha_mode: 0,
            dst: tiny_dst.as_mut_ptr(),
            dst_pitch: 4,
            reserved: 0,
        };
        assert_eq!(
            vn_webcam_validate_and_copy_plane(&raw const req),
            VN_ERR_INVALID_ARG
        );
        req.desc.width = 0;
        assert_eq!(
            vn_webcam_validate_and_copy_plane(&raw const req),
            VN_ERR_INVALID_ARG
        );
        req.desc.width = 1;
        req.desc.height = 1;
        req.desc.stride = 4;
        req.desc.buffer_capacity = 64;
        assert_eq!(
            vn_webcam_validate_and_copy_plane(&raw const req),
            VN_ERR_INVALID_ARG
        );
    }

    #[test]
    fn capture_lifecycle_works_under_miri() {
        let mut handle = 0i64;
        assert_eq!(vn_webcam_capture_create(0, &raw mut handle), VN_OK);
        assert!(handle > 0);

        let mut state = VnWebcamStatePod::default();
        assert_eq!(vn_webcam_capture_get_state(handle, &raw mut state), VN_OK);
        assert_eq!(state.generation, 0);

        let mut gen1 = 0u64;
        assert_eq!(
            vn_webcam_capture_next_generation(handle, &raw mut gen1),
            VN_OK
        );
        assert_eq!(gen1, 1);

        let mut stop_gen = 0u64;
        assert_eq!(vn_webcam_capture_stop(handle, 1, &raw mut stop_gen), VN_OK);
        assert_eq!(stop_gen, 2);

        let acq_req = VnWebcamAcquireRequest {
            presenter_handle: 0,
            cpu_dst: null_mut(),
            cpu_dst_cap: 0,
            reserved: 0,
        };
        let mut frame = VnWebcamFramePod::default();
        assert_eq!(
            vn_webcam_acquire_frame(handle, &raw const acq_req, &raw mut frame),
            VN_OK
        );
        assert_eq!(frame.kind, 0);

        assert_eq!(vn_webcam_capture_destroy(handle), VN_OK);
        assert_eq!(vn_webcam_capture_destroy(handle), VN_ERR_INVALID_ARG);
    }

    #[test]
    fn capture_events_and_session_validation_work_under_miri() {
        let mut handle = 0i64;
        assert_eq!(vn_webcam_capture_create(0, &raw mut handle), VN_OK);
        let mut events = crate::abi::VnOwnedBytes::empty();
        assert_eq!(
            vn_webcam_capture_poll_events(handle, 16, &raw mut events),
            VN_OK
        );
        assert!(events.ptr.is_null());
        assert_eq!(events.len, 0);
        assert_eq!(vn_webcam_capture_destroy(handle), VN_OK);

        let mut bad_handle = 0i64;
        assert_eq!(
            vn_webcam_capture_create(-1, &raw mut bad_handle),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(
            vn_webcam_capture_create(999_999, &raw mut bad_handle),
            VN_ERR_INVALID_ARG
        );
    }

    #[test]
    fn gpu_v2_invalid_args_and_handles_work_under_miri() {
        let gpu_req = VnWebcamGpuCreateRequest {
            device9_ptr: 0,
            width: 64,
            height: 64,
        };
        let mut gpu_h = 99i64;
        let mut hr = 0i32;
        assert_eq!(
            vn_webcam_gpu_create_v2(&raw const gpu_req, &raw mut gpu_h, &raw mut hr),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(gpu_h, 0);
        assert_eq!(hr, -2_147_024_809);
        assert_eq!(
            vn_webcam_gpu_submit_v2(0, 1, 1, &raw mut hr),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(
            vn_webcam_gpu_present_v2(-1, 1, &raw mut hr),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(vn_webcam_gpu_destroy_v2(0), VN_ERR_INVALID_ARG);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_shims_reject_invalid_args_and_handles_under_miri() {
        let mut out_h = 123i64;
        assert_eq!(
            vn_webcam_gpu_create(0, 64, 64, &raw mut out_h),
            -2_147_024_809
        );
        assert_eq!(vn_webcam_gpu_submit(0, 1, 1), -2_147_024_809);
        assert_eq!(vn_webcam_gpu_present(-1, 1), -2_147_024_809);
        vn_webcam_gpu_destroy(0);
        vn_webcam_gpu_destroy(-1);
        assert_eq!(
            vn_webcam_write_surface(0, null_mut(), 16, 4, 4),
            -2_147_024_809
        );
    }
}
