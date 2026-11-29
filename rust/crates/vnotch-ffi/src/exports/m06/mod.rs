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

    fn make_blur_req(
        mode: u32,
        background: *mut u8,
        subject_layer: *mut u8,
        scratch: *mut u8,
    ) -> VnBlurRequest {
        VnBlurRequest {
            mode,
            width: 4,
            height: 4,
            stride: 16,
            byte_len: 0,
            bg_radius: 1,
            sub_radius: 1,
            passes: 1,
            bg_darken: 0.5,
            sub_brighten: 1.0,
            center_x: 0.5,
            center_y: 0.5,
            sub_width: 0.5,
            sub_height: 0.5,
            background,
            subject_layer,
            scratch,
        }
    }

    #[test]
    fn abi_v2_blur_rejects_overlapping_buffers_without_ub() {
        const IMG_BYTES: usize = 4 * 4 * 4;
        let mut arena = vec![0x7Fu8; IMG_BYTES * 3];
        let p0 = arena.as_mut_ptr();
        // SAFETY: `p_overlap` is `4` bytes into `[0..IMG_BYTES)` and overlaps `p0`.
        let p_overlap = unsafe { p0.add(4) };
        // SAFETY: `p_disjoint` starts after `[0..IMG_BYTES)` and has `IMG_BYTES` bytes.
        let p_disjoint = unsafe { p0.add(IMG_BYTES) };
        let bad = VnStatus::InvalidArg as i32;

        for req in [
            make_blur_req(0, p0, ptr::null_mut(), p0),
            make_blur_req(0, p0, ptr::null_mut(), p_overlap),
            make_blur_req(1, p0, p0, p_disjoint),
            make_blur_req(1, p0, p_disjoint, p_overlap),
            make_blur_req(4, p0, ptr::null_mut(), p_overlap),
            make_blur_req(5, p0, ptr::null_mut(), p0),
            make_blur_req(6, p0, p_overlap, ptr::null_mut()),
        ] {
            assert_eq!(vn_blur_process_bgra32_v2(&raw const req), bad);
        }
    }

    #[test]
    fn legacy_blur_rejects_overlapping_buffers_without_ub() {
        const W: i32 = 4;
        const H: i32 = 4;
        const STRIDE: i32 = W * 4;
        let mut arena = vec![0x7Fu8; (STRIDE as usize) * (H as usize) * 3];
        let p0 = arena.as_mut_ptr();
        // SAFETY: `p_overlap` is `4` bytes into `p0`'s image range.
        let p_overlap = unsafe { p0.add(4) };
        // SAFETY: `p_disjoint` sits in the second non-overlapping image slice.
        let p_disjoint = unsafe { p0.add((STRIDE * H) as usize) };
        let bad = VnStatus::InvalidArg as i32;

        assert_eq!(vn_fast_blur_box_horizontal(p0, p0, W, H, 1), bad);
        assert_eq!(vn_fast_blur_box_vertical(p0, p_overlap, W, H, 1), bad);
        assert_eq!(vn_fast_blur_process_bgra32(p0, p0, W, H, 1, 1, 0.5), bad);
        assert_eq!(
            vn_subject_blur_composite(p0, p_overlap, 0.5, 0.5, 0.5, 0.5, W, H, STRIDE),
            bad
        );
        assert_eq!(
            vn_subject_blur_process_bgra32(
                p0, p_disjoint, p0, W, H, STRIDE, 0.5, 0.5, 0.5, 0.5, 1, 1, 0.5, 1.0
            ),
            bad
        );
    }

    #[test]
    fn palette_v2_rejects_negative_byte_len() {
        let mut out_pal = PaletteResult::default();
        let neg_req = VnColorRequest {
            op: 0,
            width: 8,
            height: 8,
            stride: 32,
            byte_len: -1,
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
            vn_dicolor_extract_palette_v2(&raw const neg_req, &raw mut out_pal),
            VnStatus::InvalidArg as i32
        );
    }

    #[test]
    fn to_hsl_and_empty_tint_edge_cases() {
        let (mut h, mut s) = (-1.0f64, -1.0f64);
        assert_eq!(
            vn_dicolor_to_hsl(255, 0, 0, &raw mut h, &raw mut s, ptr::null_mut()),
            VnStatus::InvalidArg as i32
        );
        assert_eq!((h, s), (-1.0, -1.0));

        assert_eq!(
            vn_fast_blur_darken_pixels(ptr::null_mut(), 0, 0.5),
            VnStatus::Ok as i32
        );
        assert_eq!(
            vn_subject_blur_brighten(ptr::null_mut(), 0, 1.5),
            VnStatus::Ok as i32
        );
        assert_eq!(
            vn_fast_blur_darken_pixels(ptr::null_mut(), 4, 0.5),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(
            vn_subject_blur_brighten(ptr::null_mut(), -1, 1.0),
            VnStatus::InvalidArg as i32
        );
    }

    #[test]
    fn smartcrop_infer_req_rejects_overlapping_buffers() {
        let mut backing = vec![CoreDetection::default(); 3550];
        let det_ptr = backing.as_mut_ptr();
        let px_ptr = det_ptr.cast::<u8>();
        let det_bytes = 3549 * size_of::<CoreDetection>();
        assert_eq!(
            pods::ensure_disjoint_slices(&[(px_ptr, 64), (det_ptr.cast::<u8>(), det_bytes)]),
            Err(VnStatus::InvalidArg)
        );
        let req = VnSmartCropInferReq {
            pixels: px_ptr,
            length: 64,
            width: 4,
            height: 4,
            stride: 16,
            capacity: 3549,
            _pad: 0,
            detections: det_ptr,
        };
        let (mut count, mut dml) = (0i32, 0u8);
        assert_eq!(
            vn_smartcrop_session_infer_req(0, &raw const req, &raw mut count, &raw mut dml),
            VnStatus::InvalidArg as i32
        );
    }

    #[test]
    fn palette_v2_stride_check_avoids_i32_overflow() {
        let dummy_px = [0u8; 64];
        let mut out_pal = PaletteResult::default();
        let wide_req = VnColorRequest {
            op: 0,
            width: i32::MAX / 2,
            height: 8,
            stride: 100,
            byte_len: 0,
            pixel_count: 0,
            pixels: dummy_px.as_ptr(),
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
            vn_dicolor_extract_palette_v2(&raw const wide_req, &raw mut out_pal),
            VnStatus::Ok as i32
        );
        assert_eq!(out_pal.is_monotone, 1);
    }

    #[test]
    fn artwork_fingerprint_legacy_shim_allows_null_zero_and_rejects_null_nonzero() {
        let mut hash = 0u64;
        assert_eq!(
            vn_artwork_fingerprint_compute(ptr::null(), 0, 0, 0, 0, 0, &raw mut hash),
            VnStatus::Ok as i32
        );
        assert_ne!(hash, 0);

        assert_eq!(
            vn_artwork_fingerprint_compute(ptr::null(), 4, 1, 1, 1, 1, &raw mut hash),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(
            vn_artwork_fingerprint_compute(ptr::null(), -1, 0, 0, 0, 0, &raw mut hash),
            VnStatus::InvalidArg as i32
        );
    }
}
