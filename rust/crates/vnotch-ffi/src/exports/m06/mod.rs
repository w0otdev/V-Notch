//! M06 Imaging & Color C ABI 2.2 exports and Phase 4–5 ABI 2.1 compatibility shims.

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
    use std::mem::size_of;
    use std::ptr;

    use vnotch_core::imaging::{
        CoreDetection, CoreRect, PaletteResult, SmtcThumbnailInputs, SubjectBounds,
    };

    use super::*;
    use crate::abi::VnStatus;

    #[test]
    fn abi_v2_pod_sizes_match_adr() {
        assert_eq!(size_of::<PaletteResult>(), 18);
        assert_eq!(size_of::<CoreRect>(), 16);
        assert_eq!(size_of::<CoreDetection>(), 24);
        assert_eq!(size_of::<SubjectBounds>(), 24);
        assert_eq!(size_of::<SmtcThumbnailInputs>(), 20);
        assert_eq!(size_of::<VnSmartCropEngineConfig>(), 40);
        assert_eq!(size_of::<VnSmartCropSessionCreateReq>(), 32);
        assert_eq!(size_of::<VnSmartCropInferReq>(), 40);
        assert_eq!(size_of::<VnSmartCropAnalyzeReq>(), 64);
        assert_eq!(size_of::<VnSmartCropRequest>(), 72);
        assert_eq!(size_of::<VnColorRequest>(), 88);
        assert_eq!(size_of::<VnColorResult>(), 32);
        assert_eq!(size_of::<VnBlurRequest>(), 80);
        assert_eq!(size_of::<VnArtworkDetectRequest>(), 40);
        assert_eq!(size_of::<VnThumbnailEvalRequest>(), 40);
    }

    #[test]
    fn abi_v2_color_and_blur_roundtrip_and_null_guards() {
        let mut out_pal = PaletteResult::default();
        let req = VnColorRequest {
            op: 0,
            width: 8,
            height: 8,
            stride: 32,
            byte_len: 0,
            pixel_count: 0,
            pixels: ptr::null(),
            mut_pixels: ptr::null_mut(),
            left_or_h: 0.0,
            top_or_s: 0.0,
            right_or_l: 0.0,
            bottom_or_ratio: 0.0,
            color1_rgba: 0,
            color2_rgba: 0,
            is_empty: 0,
            _reserved: [0; 7],
        };
        assert_eq!(
            vn_dicolor_extract_palette_v2(&raw const req, &raw mut out_pal),
            VnStatus::Ok as i32
        );
        assert_eq!(out_pal.is_monotone, 1);
        assert_eq!(
            vn_dicolor_extract_palette_v2(ptr::null(), &raw mut out_pal),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(
            vn_blur_process_bgra32_v2(ptr::null()),
            VnStatus::InvalidArg as i32
        );
    }

    #[test]
    #[allow(
        clippy::cast_ptr_alignment,
        reason = "Intentionally builds unaligned pointer to verify alignment check"
    )]
    fn abi_v2_rejects_misaligned_multi_byte_pointers() {
        #[repr(C, align(8))]
        struct PadBuf([u8; size_of::<VnColorResult>() + 8]);
        let mut buf = PadBuf([0u8; size_of::<VnColorResult>() + 8]);
        // SAFETY: Offset by 1 byte inside `buf.0` yields an in-bounds misaligned pointer.
        let bad = unsafe { buf.0.as_mut_ptr().add(1).cast::<VnColorResult>() };
        let req = VnColorRequest {
            op: 6,
            width: 0,
            height: 0,
            stride: 0,
            byte_len: 0,
            pixel_count: 0,
            pixels: ptr::null(),
            mut_pixels: ptr::null_mut(),
            left_or_h: 0.0,
            top_or_s: 0.0,
            right_or_l: 0.0,
            bottom_or_ratio: 0.0,
            color1_rgba: 0xFFFF_FFFF,
            color2_rgba: 0,
            is_empty: 0,
            _reserved: [0; 7],
        };
        assert_eq!(
            vn_dicolor_eval_v2(&raw const req, bad),
            VnStatus::InvalidArg as i32
        );
    }

    #[test]
    fn engine_and_session_handles_reject_invalid_and_destroy_safely() {
        assert_eq!(vn_smartcrop_session_destroy(0), VnStatus::Ok as i32);
        assert_eq!(vn_smartcrop_engine_destroy(0), VnStatus::Ok as i32);
        assert_eq!(
            vn_smartcrop_session_cancel(999_999),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(
            vn_smartcrop_engine_unload(999_999, 0),
            VnStatus::InvalidArg as i32
        );

        let mut eng_handle = 0i64;
        let model = b"Z:\\missing\\yolox_nano.onnx";
        let cfg = VnSmartCropEngineConfig {
            model_utf8: model.as_ptr(),
            model_len: u32::try_from(model.len()).unwrap_or(0),
            _pad0: 0,
            runtime_dir_utf8: ptr::null(),
            runtime_dir_len: 0,
            idle_timeout_ms: 5000,
            max_cache_entries: 24,
            prefer_dml: 0,
            _reserved: [0; 3],
        };
        assert_eq!(
            vn_smartcrop_engine_create(0, &raw const cfg, &raw mut eng_handle),
            VnStatus::Ok as i32
        );
        assert_ne!(eng_handle, 0);
        assert_eq!(
            vn_smartcrop_engine_unload(eng_handle, 1),
            VnStatus::Ok as i32
        );
        assert_eq!(vn_smartcrop_engine_destroy(eng_handle), VnStatus::Ok as i32);
    }
}
