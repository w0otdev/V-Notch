//! ABI 2.2 C exports (`<= 4` parameters, naturally aligned `#[repr(C)]`, `ffi_guard`).

use std::ptr;
use std::time::Duration;

use crate::simd::extract_palette_fast;
use vnotch_core::VnCoreError;
use vnotch_core::imaging::artwork::{
    artwork_fingerprint_fnv1a, decide_smtc_thumbnail, detect_any_frame, detect_white_frame,
    has_placeholder_profile, icon_crop_bounds,
};
use vnotch_core::imaging::blur::{
    FastBlurParams, SubjectBlurParams, SubjectCompositeParams, box_blur_horizontal,
    box_blur_vertical, brighten_bgra_in_place, composite_subject_layers, darken_pixels_in_place,
    fast_blur_bgra32, subject_blur_bgra32,
};
use vnotch_core::imaging::palette::{
    brighten_lyrics_in_place, compute_brightness_dim, ensure_contrast, ensure_text_on_dark_bg,
    get_adaptive_blur_opacity, get_clamped_crop_rect, get_contrast_ratio, get_relative_luminance,
    hsl_to_color, to_hsl,
};
use vnotch_core::imaging::smartcrop::cache::{CropRequestParams, ParentCropInfo};
use vnotch_core::imaging::{CoreDetection, CoreRect, PaletteResult, SubjectBounds};

use crate::abi::{VnStatus, ffi_guard};
use crate::exports::m06::pods::{
    VnArtworkDetectRequest, VnBlurRequest, VnColorRequest, VnColorResult, VnSmartCropAnalyzeReq,
    VnSmartCropEngineConfig, VnSmartCropInferReq, VnSmartCropRequest, VnSmartCropSessionCreateReq,
    VnThumbnailEvalRequest, core_err, ensure_disjoint_slices, mut_slice_from_raw, pos_usize,
    read_aligned, slice_from_raw, utf8_path_from_raw, validate_aligned_out, write_aligned,
};
use crate::handles::ImmortalRegistry;
use crate::ml::ort_dml::{SmartCropEngine, SmartCropEngineConfig, SmartCropSession};
use crate::sys::memory::trim_working_set;

pub(crate) static SMARTCROP_SESSIONS: ImmortalRegistry<SmartCropSession> = ImmortalRegistry::new();
pub(crate) static SMARTCROP_ENGINES: ImmortalRegistry<SmartCropEngine> = ImmortalRegistry::new();

// ---------------------------------------------------------------------------
// SmartCropEngine ABI 2.2 Exports
// ---------------------------------------------------------------------------

/// Creates a [`SmartCropEngine`] owning 24-entry caches and a 5s idle-unloading ORT session.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates aligned non-null request and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_engine_create(
    session_handle: i64,
    req: *const VnSmartCropEngineConfig,
    out_handle: *mut i64,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: Validates alignment and non-nullness before reading/writing caller memory.
        unsafe {
            validate_aligned_out(out_handle)?;
            write_aligned(out_handle, 0)?;
            let cfg = read_aligned(req)?;
            let model_path = utf8_path_from_raw(cfg.model_utf8, cfg.model_len)?;
            let runtime_dir = if cfg.runtime_dir_utf8.is_null() && cfg.runtime_dir_len == 0 {
                None
            } else {
                Some(utf8_path_from_raw(
                    cfg.runtime_dir_utf8,
                    cfg.runtime_dir_len,
                )?)
            };
            let engine = SmartCropEngine::new(
                session_handle,
                SmartCropEngineConfig {
                    model_path,
                    runtime_dir,
                    idle_timeout: Duration::from_millis(u64::from(cfg.idle_timeout_ms)),
                    max_cache_entries: cfg.max_cache_entries as usize,
                    prefer_dml: cfg.prefer_dml != 0,
                },
            );
            let handle = SMARTCROP_ENGINES.insert(engine).map_err(core_err)?;
            write_aligned(out_handle, handle)
        }
    })
}

/// Destroys a [`SmartCropEngine`] handle and cancels its idle eviction timer.
#[unsafe(no_mangle)]
pub extern "system" fn vn_smartcrop_engine_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        let _ = SMARTCROP_ENGINES.remove(handle);
        Ok(())
    })
}

/// Unloads the cached ORT session inside a [`SmartCropEngine`] and optionally clears caches.
#[unsafe(no_mangle)]
pub extern "system" fn vn_smartcrop_engine_unload(handle: i64, clear_caches: u8) -> i32 {
    ffi_guard(|| {
        let Some(engine) = SMARTCROP_ENGINES.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        engine.unload(clear_caches != 0);
        Ok(())
    })
}

/// Analyzes dominant subject bounds using cached detections or cold `96px` saliency.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates aligned non-null request and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_engine_analyze_bgra32(
    handle: i64,
    req: *const VnSmartCropAnalyzeReq,
    out_bounds: *mut SubjectBounds,
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_found.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Output pointers verified aligned/non-null before zero-init and dereference.
        unsafe {
            validate_aligned_out(out_bounds)?;
            ptr::write(out_found, 0);
            write_aligned(out_bounds, SubjectBounds::default())?;
            let r = read_aligned(req)?;
            let engine = SMARTCROP_ENGINES
                .acquire(handle)
                .ok_or(VnStatus::InvalidArg)?;
            let pixels = slice_from_raw(r.pixels, r.byte_len as usize)?;
            let parent = parse_parent_crop(&r);
            match engine
                .analyze_bgra32(
                    pixels,
                    [r.width, r.height, r.stride],
                    (r.artwork_fingerprint, parent),
                )
                .map_err(core_err)?
            {
                Some(b) => {
                    write_aligned(out_bounds, b)?;
                    ptr::write(out_found, 1);
                }
                None => ptr::write(out_found, 0),
            }
            Ok(())
        }
    })
}

/// Computes the `SmartCrop` target square rectangle via cache, YOLO+NMS/policy, or frame/saliency.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates aligned non-null request and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_engine_crop_bgra32(
    handle: i64,
    req: *const VnSmartCropRequest,
    out_rect: *mut CoreRect,
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_found.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Request and output pointers validated for alignment/non-nullness prior to access.
        unsafe {
            validate_aligned_out(out_rect)?;
            ptr::write(out_found, 0);
            write_aligned(out_rect, CoreRect::default())?;
            let r = read_aligned(req)?;
            let engine = SMARTCROP_ENGINES
                .acquire(handle)
                .ok_or(VnStatus::InvalidArg)?;
            let pixels = slice_from_raw(r.analyze.pixels, r.analyze.byte_len as usize)?;
            let params = CropRequestParams {
                width: r.analyze.width,
                height: r.analyze.height,
                stride: r.analyze.stride,
                target_square_size: r.target_square_size,
                use_object_detection: r.use_object_detection != 0,
                mode: r.mode,
            };
            let cache_ctx = (r.analyze.artwork_fingerprint, parse_parent_crop(&r.analyze));
            if let Some(rect) = engine
                .crop_bgra32(pixels, params, cache_ctx)
                .map_err(core_err)?
            {
                write_aligned(out_rect, rect)?;
                ptr::write(out_found, 1);
            }
            Ok(())
        }
    })
}

fn parse_parent_crop(r: &VnSmartCropAnalyzeReq) -> Option<ParentCropInfo> {
    (r.has_parent_crop != 0 && r.parent_fingerprint != 0).then_some(ParentCropInfo {
        parent_fingerprint: r.parent_fingerprint,
        crop_rect: CoreRect {
            x: r.crop_x,
            y: r.crop_y,
            width: r.crop_width,
            height: r.crop_height,
        },
    })
}

// ---------------------------------------------------------------------------
// SmartCropSession ABI 2.2 Exports
// ---------------------------------------------------------------------------

/// Creates an ONNX Runtime `SmartCropSession` from UTF-8 paths (`<= 4` parameters).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates aligned non-null request and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_session_create_req(
    req: *const VnSmartCropSessionCreateReq,
    out_handle: *mut i64,
    out_dml: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_dml.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller output pointers validated before zero-init and session creation.
        unsafe {
            validate_aligned_out(out_handle)?;
            write_aligned(out_handle, 0)?;
            ptr::write(out_dml, 0);
            let r = read_aligned(req)?;
            let model = utf8_path_from_raw(r.model_utf8, r.model_len)?;
            let dir = utf8_path_from_raw(r.directory_utf8, r.directory_len)?;
            let (sess, is_dml) = SmartCropSession::create(&model, Some(&dir), r.prefer_dml != 0)
                .map_err(core_err)?;
            let handle = SMARTCROP_SESSIONS.insert(sess).map_err(core_err)?;
            write_aligned(out_handle, handle)?;
            ptr::write(out_dml, u8::from(is_dml));
            Ok(())
        }
    })
}

/// Destroys a `SmartCropSession` handle (`0` or unknown handles are safe no-ops).
#[unsafe(no_mangle)]
pub extern "system" fn vn_smartcrop_session_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        let _ = SMARTCROP_SESSIONS.remove(handle);
        Ok(())
    })
}

/// Requests non-blocking cancellation of an active `OrtApi::Run` call on `handle`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_smartcrop_session_cancel(handle: i64) -> i32 {
    ffi_guard(|| {
        let Some(sess) = SMARTCROP_SESSIONS.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let _ = sess.cancel();
        Ok(())
    })
}

/// Runs inference + YOLOX decode + NMS through an aligned ABI 2.2 request struct.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates aligned non-null request and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_session_infer_req(
    handle: i64,
    req: *const VnSmartCropInferReq,
    out_count: *mut i32,
    out_dml: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_dml.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Output pointers and request pointer validated for alignment/non-nullness.
        unsafe {
            validate_aligned_out(out_count)?;
            write_aligned(out_count, 0)?;
            ptr::write(out_dml, 0);
            let r = read_aligned(req)?;
            let len = pos_usize(r.length)?;
            let cap = pos_usize(r.capacity)?;
            if cap < 3549 {
                return Err(VnStatus::InvalidArg);
            }
            let det_bytes = cap
                .checked_mul(std::mem::size_of::<CoreDetection>())
                .ok_or(VnStatus::InvalidArg)?;
            ensure_disjoint_slices(&[
                (r.pixels, len),
                (r.detections.cast::<u8>().cast_const(), det_bytes),
            ])?;
            let sess = SMARTCROP_SESSIONS
                .acquire(handle)
                .ok_or(VnStatus::InvalidArg)?;
            let pixels = slice_from_raw(r.pixels, len)?;
            let detections = mut_slice_from_raw(r.detections, cap)?;
            let (count, is_dml) = sess
                .infer(pixels, [r.width, r.height, r.stride], detections)
                .map_err(core_err)?;
            let count_i32 = i32::try_from(count).map_err(|_| VnStatus::Fail)?;
            write_aligned(out_count, count_i32)?;
            ptr::write(out_dml, u8::from(is_dml));
            Ok(())
        }
    })
}

// ---------------------------------------------------------------------------
// Stateless ABI 2.2 Color, Blur, Artwork, Thumbnail & Memory Exports
// ---------------------------------------------------------------------------

/// Extracts a Dynamic Island palette into aligned [`PaletteResult`].
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates aligned non-null request and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_dicolor_extract_palette_v2(
    req: *const VnColorRequest,
    out_res: *mut PaletteResult,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: Request and output pointers validated before reading/writing.
        unsafe {
            validate_aligned_out(out_res)?;
            let r = read_aligned(req)?;
            if r.byte_len < 0 {
                return Err(VnStatus::InvalidArg);
            }
            let res = if r.pixels.is_null()
                || r.width <= 0
                || r.height <= 0
                || i64::from(r.stride) < i64::from(r.width) * 4
            {
                extract_palette_fast(&[], r.width, r.height, r.stride)
            } else {
                let len = if r.byte_len > 0 {
                    pos_usize(r.byte_len)?
                } else {
                    usize::try_from(i64::from(r.stride) * i64::from(r.height))
                        .map_err(|_| VnStatus::InvalidArg)?
                };
                let pixels = slice_from_raw(r.pixels, len)?;
                extract_palette_fast(pixels, r.width, r.height, r.stride)
            };
            write_aligned(out_res, res)
        }
    })
}

/// Clamps floating-point artwork crop coordinates to integer pixel bounds.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates aligned non-null request and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_dicolor_clamp_crop_v2(
    req: *const VnColorRequest,
    out_rect: *mut CoreRect,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_valid.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Request and aligned output pointers verified before write.
        unsafe {
            validate_aligned_out(out_rect)?;
            let r = read_aligned(req)?;
            if let Some(rect) = get_clamped_crop_rect(
                [r.left_or_h, r.top_or_s, r.right_or_l, r.bottom_or_ratio],
                r.is_empty != 0,
                r.width,
                r.height,
            ) {
                write_aligned(out_rect, rect)?;
                ptr::write(out_valid, 1);
            } else {
                write_aligned(out_rect, CoreRect::default())?;
                ptr::write(out_valid, 0);
            }
            Ok(())
        }
    })
}

/// Applies WCAG contrast adjustment (`op 2 = EnsureContrast`, `op 3 = EnsureTextOnDarkBg`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates aligned non-null request and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_dicolor_ensure_contrast_v2(
    req: *const VnColorRequest,
    out_res: *mut VnColorResult,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: Validates alignment/non-nullness of `req` and `out_res`.
        unsafe {
            validate_aligned_out(out_res)?;
            let r = read_aligned(req)?;
            let c1 = unpack_rgb(r.color1_rgba);
            let c2 = unpack_rgb(r.color2_rgba);
            let [out_r, out_g, out_b] = match r.op {
                2 => ensure_contrast(c1, c2, r.bottom_or_ratio),
                3 => ensure_text_on_dark_bg(c1, c2, r.bottom_or_ratio),
                _ => return Err(VnStatus::InvalidArg),
            };
            write_aligned(
                out_res,
                VnColorResult {
                    r: out_r,
                    g: out_g,
                    b: out_b,
                    a: 255,
                    ..VnColorResult::default()
                },
            )
        }
    })
}

/// Dispatches scalar/color operations (`op 4..=10`) through aligned ABI 2.2 PODs.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates aligned non-null request and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_dicolor_eval_v2(
    req: *const VnColorRequest,
    out_res: *mut VnColorResult,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: Validates alignment/non-nullness of `req` and `out_res`.
        unsafe {
            validate_aligned_out(out_res)?;
            let r = read_aligned(req)?;
            let res = eval_color_op(&r)?;
            write_aligned(out_res, res)
        }
    })
}

unsafe fn eval_color_op(r: &VnColorRequest) -> Result<VnColorResult, VnStatus> {
    let mut out = VnColorResult::default();
    let c1 = unpack_rgb(r.color1_rgba);
    let c2 = unpack_rgb(r.color2_rgba);
    match r.op {
        4 => out.f0 = get_adaptive_blur_opacity(r.left_or_h, r.top_or_s),
        5 => {
            if r.pixels.is_null() {
                if r.byte_len > 0 {
                    return Err(VnStatus::InvalidArg);
                }
                out.f0 = 0.0;
            } else {
                let len = usize::try_from(r.byte_len).map_err(|_| VnStatus::InvalidArg)?;
                // SAFETY: Caller checked non-null `r.pixels` and byte length `len`.
                let px = unsafe { slice_from_raw(r.pixels, len)? };
                out.f0 = compute_brightness_dim(px, r.pixel_count);
            }
        }
        6 => out.f0 = get_relative_luminance(c1),
        7 => out.f0 = get_contrast_ratio(c1, c2),
        8 => (out.f0, out.f1, out.f2) = to_hsl(c1),
        9 => [out.r, out.g, out.b] = hsl_to_color(r.left_or_h, r.top_or_s, r.right_or_l),
        10 => {
            let len = usize::try_from(r.byte_len).map_err(|_| VnStatus::InvalidArg)?;
            // SAFETY: Caller passes writable pixel slice of `len` bytes.
            let px = unsafe { mut_slice_from_raw(r.mut_pixels, len)? };
            out.flag = u8::from(brighten_lyrics_in_place(px));
        }
        _ => return Err(VnStatus::InvalidArg),
    }
    Ok(out)
}

const fn unpack_rgb(packed: u32) -> [u8; 3] {
    let [r, g, b, _] = packed.to_le_bytes();
    [r, g, b]
}

/// Executes blur, darken, brighten, or subject compositing from [`VnBlurRequest`].
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates aligned non-null request and buffer pointers inside ffi_guard"
)]
pub extern "system" fn vn_blur_process_bgra32_v2(req: *const VnBlurRequest) -> i32 {
    ffi_guard(|| {
        // SAFETY: Alignment and buffer geometry verified before slice construction.
        let r = unsafe { read_aligned(req)? };
        dispatch_blur_mode(&r).map_err(core_err)
    })
}

fn dispatch_blur_mode(r: &VnBlurRequest) -> Result<(), VnCoreError> {
    // SAFETY: Caller passes validated `VnBlurRequest`; each helper checks non-null and exact slice byte bounds.
    unsafe {
        match r.mode {
            0 => dispatch_fast_blur(r),
            1 => dispatch_subject_blur(r),
            2 | 3 => dispatch_tint_pass(r),
            4 | 5 => dispatch_box_pass(r),
            6 => dispatch_composite(r),
            _ => Err(VnCoreError::InvalidArg("invalid blur mode")),
        }
    }
}

unsafe fn dispatch_fast_blur(r: &VnBlurRequest) -> Result<(), VnCoreError> {
    let needed = checked_image_bytes(r.width, r.height, r.width.saturating_mul(4))?;
    ensure_disjoint_slices(&[
        (r.background.cast_const(), needed),
        (r.scratch.cast_const(), needed),
    ])
    .map_err(|_| VnCoreError::InvalidArg("overlapping background and scratch buffers"))?;
    // SAFETY: Non-null, disjoint mutable buffers of at least `needed` bytes verified.
    let px = unsafe {
        mut_slice_from_raw(r.background, needed)
            .map_err(|_| VnCoreError::InvalidArg("invalid background ptr"))?
    };
    // SAFETY: `scratch` has at least `needed` writable bytes and is disjoint from `px`.
    let scr = unsafe {
        mut_slice_from_raw(r.scratch, needed)
            .map_err(|_| VnCoreError::InvalidArg("invalid scratch ptr"))?
    };
    fast_blur_bgra32(
        px,
        scr,
        FastBlurParams {
            width: r.width,
            height: r.height,
            radius: r.bg_radius,
            passes: r.passes,
            darken_factor: r.bg_darken,
        },
    )
}

unsafe fn dispatch_tint_pass(r: &VnBlurRequest) -> Result<(), VnCoreError> {
    let len =
        usize::try_from(r.byte_len).map_err(|_| VnCoreError::InvalidArg("negative byte_len"))?;
    // SAFETY: Validated mutable pixel buffer of length `len`.
    let px = unsafe {
        mut_slice_from_raw(r.background, len)
            .map_err(|_| VnCoreError::InvalidArg("invalid pixels ptr"))?
    };
    if r.mode == 2 {
        darken_pixels_in_place(px, r.bg_darken)
    } else {
        brighten_bgra_in_place(px, r.sub_brighten);
        Ok(())
    }
}

fn subject_blur_params(r: &VnBlurRequest) -> SubjectBlurParams {
    SubjectBlurParams {
        width: r.width,
        height: r.height,
        stride: r.stride,
        center_x: r.center_x,
        center_y: r.center_y,
        sub_width: r.sub_width,
        sub_height: r.sub_height,
        bg_radius: r.bg_radius,
        sub_radius: r.sub_radius,
        bg_darken: r.bg_darken,
        sub_brighten: r.sub_brighten,
    }
}

unsafe fn dispatch_subject_blur(r: &VnBlurRequest) -> Result<(), VnCoreError> {
    let bg_len = checked_image_bytes(r.width, r.height, r.stride)?;
    let tight_len = checked_image_bytes(r.width, r.height, r.width.saturating_mul(4))?;
    ensure_disjoint_slices(&[
        (r.background.cast_const(), bg_len),
        (r.subject_layer.cast_const(), tight_len),
        (r.scratch.cast_const(), tight_len),
    ])
    .map_err(|_| VnCoreError::InvalidArg("overlapping subject blur buffers"))?;
    // SAFETY: Caller supplies non-overlapping mutable BGRA buffers of required byte lengths.
    let bg = unsafe {
        mut_slice_from_raw(r.background, bg_len)
            .map_err(|_| VnCoreError::InvalidArg("invalid background"))?
    };
    // SAFETY: Subject layer matches tightly packed `w * 4 * h` and is disjoint from `bg`/`scr`.
    let sub = unsafe {
        mut_slice_from_raw(r.subject_layer, tight_len)
            .map_err(|_| VnCoreError::InvalidArg("invalid subject_layer"))?
    };
    // SAFETY: Scratch matches tightly packed `w * 4 * h` and is disjoint from `bg`/`sub`.
    let scr = unsafe {
        mut_slice_from_raw(r.scratch, tight_len)
            .map_err(|_| VnCoreError::InvalidArg("invalid scratch"))?
    };
    subject_blur_bgra32(bg, sub, scr, subject_blur_params(r))
}

unsafe fn dispatch_box_pass(r: &VnBlurRequest) -> Result<(), VnCoreError> {
    let needed = checked_image_bytes(r.width, r.height, r.width.saturating_mul(4))?;
    ensure_disjoint_slices(&[
        (r.background.cast_const(), needed),
        (r.scratch.cast_const(), needed),
    ])
    .map_err(|_| VnCoreError::InvalidArg("overlapping source and target buffers"))?;
    // SAFETY: Source and target buffers verified disjoint and readable/writable for `needed` bytes.
    let src = unsafe {
        slice_from_raw(r.background.cast_const(), needed)
            .map_err(|_| VnCoreError::InvalidArg("invalid source"))?
    };
    // SAFETY: Target scratch verified disjoint and writable for `needed` bytes.
    let dst = unsafe {
        mut_slice_from_raw(r.scratch, needed)
            .map_err(|_| VnCoreError::InvalidArg("invalid target"))?
    };
    if r.mode == 4 {
        box_blur_horizontal(src, dst, [r.width, r.height, r.bg_radius])
    } else {
        box_blur_vertical(src, dst, [r.width, r.height, r.bg_radius])
    }
}

unsafe fn dispatch_composite(r: &VnBlurRequest) -> Result<(), VnCoreError> {
    let bg_len = checked_image_bytes(r.width, r.height, r.stride)?;
    ensure_disjoint_slices(&[
        (r.background.cast_const(), bg_len),
        (r.subject_layer.cast_const(), bg_len),
    ])
    .map_err(|_| VnCoreError::InvalidArg("overlapping background and subject buffers"))?;
    // SAFETY: Background buffer validated disjoint for `stride * height` bytes.
    let bg = unsafe {
        mut_slice_from_raw(r.background, bg_len)
            .map_err(|_| VnCoreError::InvalidArg("invalid background"))?
    };
    // SAFETY: Subject buffer validated disjoint for `stride * height` bytes.
    let sub = unsafe {
        slice_from_raw(r.subject_layer.cast_const(), bg_len)
            .map_err(|_| VnCoreError::InvalidArg("invalid subject_layer"))?
    };
    composite_subject_layers(
        bg,
        sub,
        SubjectCompositeParams {
            width: r.width,
            height: r.height,
            bg_stride: r.stride,
            sub_stride: r.stride,
            center_x: r.center_x,
            center_y: r.center_y,
            sub_width: r.sub_width,
            sub_height: r.sub_height,
        },
    )
}

fn checked_image_bytes(w: i32, h: i32, stride: i32) -> Result<usize, VnCoreError> {
    if w <= 0 || h <= 0 || stride < w.saturating_mul(4) {
        return Err(VnCoreError::InvalidArg(
            "invalid image dimensions or stride",
        ));
    }
    usize::try_from(i64::from(stride) * i64::from(h))
        .map_err(|_| VnCoreError::InvalidArg("image buffer overflow"))
}

/// Detects white or dark artwork borders (`mode 0 = WhiteFrame`, `mode 1 = AnyFrame`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates aligned non-null request and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_artwork_frame_detect_v2(
    req: *const VnArtworkDetectRequest,
    out_rect: *mut CoreRect,
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_found.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Request and output pointers validated for alignment/non-nullness.
        unsafe {
            validate_aligned_out(out_rect)?;
            ptr::write(out_found, 0);
            write_aligned(out_rect, CoreRect::default())?;
            let r = read_aligned(req)?;
            if r.sampled_width < 8 || r.sampled_height < 8 || r.width <= 0 || r.height <= 0 {
                return Err(VnStatus::InvalidArg);
            }
            let len = usize::try_from(i64::from(r.sampled_width) * i64::from(r.sampled_height) * 4)
                .map_err(|_| VnStatus::InvalidArg)?;
            let px = slice_from_raw(r.pixels, len)?;
            let detected = match r.mode {
                0 => {
                    detect_white_frame(px, [r.sampled_width, r.sampled_height], [r.width, r.height])
                }
                1 => detect_any_frame(px, [r.sampled_width, r.sampled_height], [r.width, r.height]),
                _ => return Err(VnStatus::InvalidArg),
            }
            .map_err(core_err)?;
            if let Some(rect) = detected {
                write_aligned(out_rect, rect)?;
                ptr::write(out_found, 1);
            }
            Ok(())
        }
    })
}

/// Computes opaque icon crop bounds (`out_flags`: bit 0 = `has_opaque`, bit 1 = `should_crop`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates aligned non-null request and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_artwork_icon_crop_v2(
    req: *const VnArtworkDetectRequest,
    out_rect: *mut CoreRect,
    out_flags: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_flags.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validates alignment and non-nullness prior to reading pixels or writing outputs.
        unsafe {
            validate_aligned_out(out_rect)?;
            ptr::write(out_flags, 0);
            write_aligned(out_rect, CoreRect::default())?;
            let r = read_aligned(req)?;
            let len = checked_image_bytes(r.width, r.height, r.stride).map_err(core_err)?;
            let px = slice_from_raw(r.pixels, len)?;
            let bounds = icon_crop_bounds(px, [r.width, r.height, r.stride], r.alpha_threshold)
                .map_err(core_err)?;
            write_aligned(out_rect, bounds.crop)?;
            let flags = u8::from(bounds.has_opaque) | (u8::from(bounds.should_crop) << 1);
            ptr::write(out_flags, flags);
            Ok(())
        }
    })
}

/// Computes deterministic 64-bit FNV-1a fingerprint of sampled BGRA bytes and dimensions.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates aligned non-null request and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_artwork_fingerprint_v2(
    req: *const VnArtworkDetectRequest,
    out_hash: *mut u64,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: Request and `out_hash` validated for alignment and non-nullness.
        unsafe {
            validate_aligned_out(out_hash)?;
            let r = read_aligned(req)?;
            let len = usize::try_from(r.byte_len).map_err(|_| VnStatus::InvalidArg)?;
            let px = slice_from_raw(r.pixels, len)?;
            let hash = artwork_fingerprint_fnv1a(
                px,
                [r.width, r.height],
                [r.sampled_width, r.sampled_height],
            );
            write_aligned(out_hash, hash)
        }
    })
}

/// Evaluates SMTC thumbnail action + optional `24x24` placeholder profile detection.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates aligned non-null request and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_smtc_thumbnail_crop_v2(
    req: *const VnThumbnailEvalRequest,
    out_decision: *mut i32,
    out_has_profile: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_has_profile.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Request and output pointers validated prior to access.
        unsafe {
            validate_aligned_out(out_decision)?;
            let r = read_aligned(req)?;
            let decision = decide_smtc_thumbnail(&r.smtc) as i32;
            write_aligned(out_decision, decision)?;
            let has_profile = if r.pixels.is_null() {
                if r.buf_len > 0 {
                    return Err(VnStatus::InvalidArg);
                }
                false
            } else {
                let len = usize::try_from(r.buf_len).map_err(|_| VnStatus::InvalidArg)?;
                let px = slice_from_raw(r.pixels, len)?;
                has_placeholder_profile(px, r.pixel_count, r.reject_simple_color_icons != 0)
            };
            ptr::write(out_has_profile, u8::from(has_profile));
            Ok(())
        }
    })
}

/// Advises Windows to trim the current process working set after large imaging allocations.
#[unsafe(no_mangle)]
pub extern "system" fn vn_memory_trim_working_set() -> i32 {
    ffi_guard(|| {
        trim_working_set();
        Ok(())
    })
}
