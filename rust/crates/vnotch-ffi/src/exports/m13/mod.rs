//! M13 Webcam FFI exports (ABI 2.2 POD/coarse API).

mod abi_v2;
mod pods;

pub use abi_v2::*;
pub use pods::*;

#[cfg(test)]
mod tests {
    use std::mem::{align_of, size_of};
    use std::ptr::null_mut;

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
}
