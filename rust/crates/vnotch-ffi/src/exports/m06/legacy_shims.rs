//! Frozen ABI 2.1 compatibility shims (`#[cfg(feature = "legacy-shims")]`) deleted at Gate C.
//!
//! Covers all symbols directly invoked by `Tests/MigrationBaseline/M06_ImagingColorBaselineTests.cs`.

use std::ptr;
use std::slice;

use crate::simd::extract_palette_fast;
use vnotch_core::imaging::artwork::{
    artwork_fingerprint_fnv1a, decide_smtc_thumbnail, detect_any_frame, detect_white_frame,
    has_placeholder_profile, icon_crop_bounds,
};
use vnotch_core::imaging::blur::{
    FastBlurParams, SubjectBlurParams, SubjectCompositeParams, box_blur_horizontal,
    box_blur_vertical, brighten_bgra_in_place, composite_subject_layers, darken_pixels_in_place,
    fast_blur_bgra32, subject_blur_bgra32, window_reciprocal,
};
use vnotch_core::imaging::palette::{
    brighten_lyrics_in_place, compute_brightness_dim, ensure_contrast, ensure_text_on_dark_bg,
    get_adaptive_blur_opacity, get_clamped_crop_rect, get_contrast_ratio, get_relative_luminance,
    hsl_to_color, to_hsl,
};
use vnotch_core::imaging::smartcrop::policy::{
    find_best_subject_bounds, get_best_object_crop_rect, get_group_person_crop_rect,
    get_portrait_crop_rect, get_single_person_crop_rect, partition_hybrid_candidates,
    select_portrait_face, select_single_prominent_person, translate_crop_detections,
};
use vnotch_core::imaging::smartcrop::preprocess::preprocess_bgra32;
use vnotch_core::imaging::smartcrop::saliency::{
    compute_saliency_crop_rect, compute_saliency_subject_bounds, try_detect_text_crop_rect,
};
use vnotch_core::imaging::smartcrop::yolox::{
    YOLOX_ANCHORS, YOLOX_CHANNELS, apply_nms_to_slice, parse_yolox_and_nms,
};
use vnotch_core::imaging::{CoreDetection, CoreRect};

use crate::abi::{VnStatus, ffi_guard};
use crate::exports::m06::abi_v2::SMARTCROP_SESSIONS;
use crate::exports::m06::pods::{
    VnCoreDetection, VnCoreRect, VnPaletteResult, VnSmtcThumbnailInputs, VnSubjectBounds, core_err,
    ensure_disjoint_slices, mut_slice_from_raw, pos_usize, slice_from_raw, validate_aligned_out,
    write_aligned,
};
use crate::ml::ort_dml::SmartCropSession;

// ---------------------------------------------------------------------------
// Packed Edge Helpers
// ---------------------------------------------------------------------------

unsafe fn read_packed_slice<T: Copy, U: From<T>>(
    ptr: *const T,
    count: i32,
) -> Result<Vec<U>, VnStatus> {
    if count < 0 {
        return Err(VnStatus::InvalidArg);
    }
    if count == 0 {
        return Ok(Vec::new());
    }
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    let n = pos_usize(count)?;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        // SAFETY: `ptr` is non-null and points to `n` valid packed `T` elements.
        out.push(U::from(unsafe { ptr::read_unaligned(ptr.add(i)) }));
    }
    Ok(out)
}

unsafe fn write_packed_slice<U: Copy, T: From<U>>(ptr: *mut T, src: &[U]) -> Result<(), VnStatus> {
    if ptr.is_null() && !src.is_empty() {
        return Err(VnStatus::BufferTooSmall);
    }
    for (i, &val) in src.iter().enumerate() {
        // SAFETY: `ptr` has writable space for at least `src.len()` packed `T` elements.
        unsafe { ptr::write_unaligned(ptr.add(i), T::from(val)) };
    }
    Ok(())
}

unsafe fn write_packed_one<T>(ptr: *mut T, val: T) -> Result<(), VnStatus> {
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `ptr` is non-null caller-owned storage for packed `T`.
    unsafe { ptr::write_unaligned(ptr, val) };
    Ok(())
}

unsafe fn read_utf16_path(ptr: *const u16, len: i32) -> Result<std::path::PathBuf, VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() || len <= 0 {
        return Err(VnStatus::InvalidArg);
    }
    let unit_len = pos_usize(len)?;
    // SAFETY: `ptr` is non-null, aligned for `u16`, and has `len` readable UTF-16 code units.
    let units = unsafe { slice::from_raw_parts(ptr, unit_len) };
    if units.contains(&0) {
        return Err(VnStatus::InvalidArg);
    }
    let text = String::from_utf16(units).map_err(|_| VnStatus::InvalidArg)?;
    Ok(std::path::PathBuf::from(text))
}

fn checked_stride_bytes(width: i32, height: i32, stride: i32) -> Result<usize, VnStatus> {
    if width <= 0 || height <= 0 || width > i32::MAX / 4 || i64::from(stride) < i64::from(width) * 4
    {
        return Err(VnStatus::InvalidArg);
    }
    usize::try_from(i64::from(stride) * i64::from(height)).map_err(|_| VnStatus::InvalidArg)
}

// ---------------------------------------------------------------------------
// DynamicIslandColorExtractor & Lyrics Shims
// ---------------------------------------------------------------------------

/// Frozen ABI 2.1 `DynamicIslandColorExtractor.GetClampedCropRect` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_dicolor_get_clamped_crop_rect(
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
    is_empty: u8,
    pixel_width: i32,
    pixel_height: i32,
    out_x: *mut i32,
    out_y: *mut i32,
    out_w: *mut i32,
    out_h: *mut i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_valid.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validated non-null aligned scalar output pointers.
        unsafe {
            validate_aligned_out(out_x)?;
            validate_aligned_out(out_y)?;
            validate_aligned_out(out_w)?;
            validate_aligned_out(out_h)?;
            let rect = get_clamped_crop_rect(
                [left, top, right, bottom],
                is_empty != 0,
                pixel_width,
                pixel_height,
            );
            let r = rect.unwrap_or_default();
            write_aligned(out_x, r.x)?;
            write_aligned(out_y, r.y)?;
            write_aligned(out_w, r.width)?;
            write_aligned(out_h, r.height)?;
            ptr::write(out_valid, u8::from(rect.is_some()));
            Ok(())
        }
    })
}

/// Frozen ABI 2.1 `DynamicIslandColorExtractor.GetAdaptiveBlurOpacity` shim.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_dicolor_get_adaptive_blur_opacity(
    luminance: f64,
    brightness_boost: f64,
    out_opacity: *mut f64,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `write_aligned` validates null/alignment before write.
        unsafe {
            write_aligned(
                out_opacity,
                get_adaptive_blur_opacity(luminance, brightness_boost),
            )
        }
    })
}

/// Frozen ABI 2.1 `DynamicIslandColorExtractor.ComputeBrightnessDim` shim.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_dicolor_compute_brightness_dim(
    pixels: *const u8,
    buf_len: i32,
    pixel_count: i32,
    out_dim: *mut f64,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: Validates non-null aligned output and byte slice bounds.
        unsafe {
            validate_aligned_out(out_dim)?;
            let dim = if pixels.is_null() {
                if buf_len > 0 {
                    return Err(VnStatus::InvalidArg);
                }
                0.0
            } else {
                let len = usize::try_from(buf_len).map_err(|_| VnStatus::InvalidArg)?;
                let px = slice_from_raw(pixels, len)?;
                compute_brightness_dim(px, pixel_count)
            };
            write_aligned(out_dim, dim)
        }
    })
}

/// Frozen ABI 2.1 `DynamicIslandColorExtractor.ExtractAdvancedPalette` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_dicolor_extract_advanced_palette(
    pixels: *const u8,
    width: i32,
    height: i32,
    stride: i32,
    out_res: *mut VnPaletteResult,
) -> i32 {
    ffi_guard(|| {
        if out_res.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let palette = if pixels.is_null()
            || width <= 4
            || height <= 4
            || i64::from(stride) < i64::from(width) * 4
        {
            extract_palette_fast(&[], width, height, stride)
        } else {
            let req = checked_stride_bytes(width, height, stride)?;
            // SAFETY: Caller verified `pixels` is non-null and spans at least `req` bytes.
            let px = unsafe { slice_from_raw(pixels, req)? };
            extract_palette_fast(px, width, height, stride)
        };
        // SAFETY: `out_res` is non-null packed struct written unaligned.
        unsafe { write_packed_one(out_res, VnPaletteResult::from(palette)) }
    })
}

/// Frozen ABI 2.1 `DynamicIslandColorExtractor.ToHsl` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_dicolor_to_hsl(
    red: u8,
    green: u8,
    blue: u8,
    out_h: *mut f64,
    out_s: *mut f64,
    out_l: *mut f64,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: Validates null/alignment for all three `f64` out pointers before writing any output.
        unsafe {
            validate_aligned_out(out_h)?;
            validate_aligned_out(out_s)?;
            validate_aligned_out(out_l)?;
            let (hue, sat, lum) = to_hsl([red, green, blue]);
            write_aligned(out_h, hue)?;
            write_aligned(out_s, sat)?;
            write_aligned(out_l, lum)
        }
    })
}

/// Frozen ABI 2.1 `DynamicIslandColorExtractor.HslToColor` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_dicolor_hsl_to_color(
    hue: f64,
    sat: f64,
    lum: f64,
    out_r: *mut u8,
    out_g: *mut u8,
    out_b: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_r.is_null() || out_g.is_null() || out_b.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let [red, green, blue] = hsl_to_color(hue, sat, lum);
        // SAFETY: Output byte pointers verified non-null.
        unsafe {
            ptr::write(out_r, red);
            ptr::write(out_g, green);
            ptr::write(out_b, blue);
        }
        Ok(())
    })
}

/// Frozen ABI 2.1 `DynamicIslandColorExtractor.GetRelativeLuminance` shim.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_dicolor_get_relative_luminance(
    r: u8,
    g: u8,
    b: u8,
    out_lum: *mut f64,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `write_aligned` checks null and alignment.
        unsafe { write_aligned(out_lum, get_relative_luminance([r, g, b])) }
    })
}

/// Frozen ABI 2.1 `DynamicIslandColorExtractor.GetContrastRatio` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_dicolor_get_contrast_ratio(
    r1: u8,
    g1: u8,
    b1: u8,
    r2: u8,
    g2: u8,
    b2: u8,
    out_ratio: *mut f64,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `write_aligned` checks null and alignment.
        unsafe { write_aligned(out_ratio, get_contrast_ratio([r1, g1, b1], [r2, g2, b2])) }
    })
}

/// Frozen ABI 2.1 `DynamicIslandColorExtractor.EnsureTextOnDarkBg` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_dicolor_ensure_text_on_dark_bg(
    cr: u8,
    cg: u8,
    cb: u8,
    br: u8,
    bg: u8,
    bb: u8,
    min_ratio: f64,
    out_r: *mut u8,
    out_g: *mut u8,
    out_b: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_r.is_null() || out_g.is_null() || out_b.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let [r, g, b] = ensure_text_on_dark_bg([cr, cg, cb], [br, bg, bb], min_ratio);
        // SAFETY: Output byte pointers verified non-null.
        unsafe {
            ptr::write(out_r, r);
            ptr::write(out_g, g);
            ptr::write(out_b, b);
        }
        Ok(())
    })
}

/// Frozen ABI 2.1 `DynamicIslandColorExtractor.EnsureContrast` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_dicolor_ensure_contrast(
    sr: u8,
    sg: u8,
    sb: u8,
    mr: u8,
    mg: u8,
    mb: u8,
    min_ratio: f64,
    out_r: *mut u8,
    out_g: *mut u8,
    out_b: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_r.is_null() || out_g.is_null() || out_b.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let [r, g, b] = ensure_contrast([sr, sg, sb], [mr, mg, mb], min_ratio);
        // SAFETY: Output byte pointers verified non-null.
        unsafe {
            ptr::write(out_r, r);
            ptr::write(out_g, g);
            ptr::write(out_b, b);
        }
        Ok(())
    })
}

/// Frozen ABI 2.1 `LyricsBackgroundBrightness` shim.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_lyrics_brightness_apply(
    pixels: *mut u8,
    byte_count: i32,
    out_modified: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if pixels.is_null() || out_modified.is_null() || byte_count < 0 {
            return Err(VnStatus::InvalidArg);
        }
        let len = pos_usize(byte_count)?;
        // SAFETY: `pixels` verified non-null with `byte_count >= 0` (allows `0` empty pass).
        let px = unsafe { slice::from_raw_parts_mut(pixels, len) };
        let modified = brighten_lyrics_in_place(px);
        // SAFETY: `out_modified` verified non-null.
        unsafe { ptr::write(out_modified, u8::from(modified)) };
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Artwork Fingerprint, Frame, Icon & Thumbnail Shims
// ---------------------------------------------------------------------------

/// Frozen ABI 2.1 `ArtworkFingerprint.Compute` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_artwork_fingerprint_compute(
    pixels: *const u8,
    byte_count: i32,
    source_width: i32,
    source_height: i32,
    sampled_width: i32,
    sampled_height: i32,
    out_hash: *mut u64,
) -> i32 {
    ffi_guard(|| {
        let len = pos_usize(byte_count)?;
        // SAFETY: Validates non-null `pixels` (`byte_count > 0` or empty) and aligned `out_hash`.
        unsafe {
            validate_aligned_out(out_hash)?;
            if pixels.is_null() {
                return Err(VnStatus::InvalidArg);
            }
            let px = slice::from_raw_parts(pixels, len);
            let hash = artwork_fingerprint_fnv1a(
                px,
                [source_width, source_height],
                [sampled_width, sampled_height],
            );
            write_aligned(out_hash, hash)
        }
    })
}

/// Frozen ABI 2.1 `ArtworkFrameDetector.DetectWhite` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_artwork_frame_detect_white(
    pixels: *const u8,
    w: i32,
    h: i32,
    width: i32,
    height: i32,
    out_x: *mut i32,
    out_y: *mut i32,
    out_w: *mut i32,
    out_h: *mut i32,
    out_found: *mut u8,
) -> i32 {
    frame_detect_shim(
        pixels,
        ([w, h, width, height], false),
        [out_x, out_y, out_w, out_h],
        out_found,
    )
}

/// Frozen ABI 2.1 `ArtworkFrameDetector.DetectAny` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_artwork_frame_detect_any(
    pixels: *const u8,
    w: i32,
    h: i32,
    width: i32,
    height: i32,
    out_x: *mut i32,
    out_y: *mut i32,
    out_w: *mut i32,
    out_h: *mut i32,
    out_found: *mut u8,
) -> i32 {
    frame_detect_shim(
        pixels,
        ([w, h, width, height], true),
        [out_x, out_y, out_w, out_h],
        out_found,
    )
}

fn frame_detect_shim(
    pixels: *const u8,
    spec: ([i32; 4], bool),
    out_ptrs: [*mut i32; 4],
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let ([w, h, width, height], allow_dark) = spec;
        let [out_x, out_y, out_w, out_h] = out_ptrs;
        if out_found.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Output pointers validated before write; pixel buffer checked against `w * h * 4`.
        unsafe {
            validate_aligned_out(out_x)?;
            validate_aligned_out(out_y)?;
            validate_aligned_out(out_w)?;
            validate_aligned_out(out_h)?;
            ptr::write(out_found, 0);
            if w < 8 || h < 8 || width <= 0 || height <= 0 {
                return Err(VnStatus::InvalidArg);
            }
            let len = checked_stride_bytes(w, h, w.saturating_mul(4))?;
            let px = slice_from_raw(pixels, len)?;
            let rect = if allow_dark {
                detect_any_frame(px, [w, h], [width, height])
            } else {
                detect_white_frame(px, [w, h], [width, height])
            }
            .map_err(core_err)?;
            let r = rect.unwrap_or_default();
            write_aligned(out_x, r.x)?;
            write_aligned(out_y, r.y)?;
            write_aligned(out_w, r.width)?;
            write_aligned(out_h, r.height)?;
            ptr::write(out_found, u8::from(rect.is_some()));
            Ok(())
        }
    })
}

/// Frozen ABI 2.1 `ArtworkIconCrop.ComputeIconCropBounds` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_appnotify_compute_icon_crop_bounds(
    bgra: *const u8,
    width: i32,
    height: i32,
    stride: i32,
    alpha_threshold: u8,
    out_crop: *mut VnCoreRect,
    out_has_opaque: *mut u8,
    out_should_crop: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_crop.is_null() || out_has_opaque.is_null() || out_should_crop.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let len = checked_stride_bytes(width, height, stride)?;
        // SAFETY: Validates non-null pixel slice and writes packed `VnCoreRect` unaligned.
        unsafe {
            let px = slice_from_raw(bgra, len)?;
            let bounds =
                icon_crop_bounds(px, [width, height, stride], alpha_threshold).map_err(core_err)?;
            write_packed_one(out_crop, VnCoreRect::from(bounds.crop))?;
            ptr::write(out_has_opaque, u8::from(bounds.has_opaque));
            ptr::write(out_should_crop, u8::from(bounds.should_crop));
            Ok(())
        }
    })
}

/// Frozen ABI 2.1 `ThumbnailHeuristics.HasPlaceholderProfile` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_thumbnail_has_placeholder_profile(
    pixels: *const u8,
    buf_len: i32,
    pixel_count: i32,
    reject_simple_color_icons: u8,
    out_has_profile: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_has_profile.is_null() || buf_len < 0 {
            return Err(VnStatus::InvalidArg);
        }
        let has_prof = if pixels.is_null() {
            if buf_len > 0 {
                return Err(VnStatus::InvalidArg);
            }
            false
        } else {
            let len = pos_usize(buf_len)?;
            // SAFETY: Validated non-null `pixels` with `buf_len >= 0`.
            let px = unsafe { slice_from_raw(pixels, len)? };
            has_placeholder_profile(px, pixel_count, reject_simple_color_icons != 0)
        };
        // SAFETY: `out_has_profile` verified non-null.
        unsafe { ptr::write(out_has_profile, u8::from(has_prof)) };
        Ok(())
    })
}

/// Frozen ABI 2.1 `ThumbnailHeuristics.DecideSmtc` shim.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_thumbnail_decide_smtc(
    inputs: *const VnSmtcThumbnailInputs,
    out_decision: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if inputs.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `inputs` read unaligned from packed struct; `out_decision` checked aligned.
        unsafe {
            validate_aligned_out(out_decision)?;
            let raw = ptr::read_unaligned(inputs);
            let decision = decide_smtc_thumbnail(&raw.into()) as i32;
            write_aligned(out_decision, decision)
        }
    })
}

// ---------------------------------------------------------------------------
// FastBlur & SubjectAwareBlur Shims
// ---------------------------------------------------------------------------

/// Frozen ABI 2.1 `FastBlurService.GetWindowReciprocal` shim.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_fast_blur_get_window_reciprocal(
    window: i32,
    out_reciprocal: *mut u32,
) -> i32 {
    ffi_guard(|| {
        let recip = window_reciprocal(window).map_err(core_err)?;
        // SAFETY: `write_aligned` validates null and alignment.
        unsafe { write_aligned(out_reciprocal, recip) }
    })
}

/// Frozen ABI 2.1 `FastBlurService.DarkenPixels` shim.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_fast_blur_darken_pixels(
    pixels: *mut u8,
    length: i32,
    factor: f32,
) -> i32 {
    ffi_guard(|| {
        let len = pos_usize(length)?;
        if len == 0 {
            return Ok(());
        }
        // SAFETY: `mut_slice_from_raw` validates non-null mutable storage of `len` bytes.
        let px = unsafe { mut_slice_from_raw(pixels, len)? };
        darken_pixels_in_place(px, factor).map_err(core_err)
    })
}

/// Frozen ABI 2.1 `FastBlurService.BoxHorizontal` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_fast_blur_box_horizontal(
    source: *const u8,
    target: *mut u8,
    w: i32,
    h: i32,
    radius: i32,
) -> i32 {
    ffi_guard(|| {
        let len = checked_stride_bytes(w, h, w.saturating_mul(4))?;
        ensure_disjoint_slices(&[(source, len), (target.cast_const(), len)])?;
        // SAFETY: Validated disjoint source and target buffers for `w * h * 4` bytes.
        unsafe {
            let src = slice_from_raw(source, len)?;
            let dst = mut_slice_from_raw(target, len)?;
            box_blur_horizontal(src, dst, [w, h, radius]).map_err(core_err)
        }
    })
}

/// Frozen ABI 2.1 `FastBlurService.BoxVertical` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_fast_blur_box_vertical(
    source: *const u8,
    target: *mut u8,
    w: i32,
    h: i32,
    radius: i32,
) -> i32 {
    ffi_guard(|| {
        let len = checked_stride_bytes(w, h, w.saturating_mul(4))?;
        ensure_disjoint_slices(&[(source, len), (target.cast_const(), len)])?;
        // SAFETY: Validated disjoint source and target buffers for `w * h * 4` bytes.
        unsafe {
            let src = slice_from_raw(source, len)?;
            let dst = mut_slice_from_raw(target, len)?;
            box_blur_vertical(src, dst, [w, h, radius]).map_err(core_err)
        }
    })
}

/// Frozen ABI 2.1 `FastBlurService.ProcessBgra32` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_fast_blur_process_bgra32(
    pixels: *mut u8,
    scratch: *mut u8,
    w: i32,
    h: i32,
    radius: i32,
    passes: i32,
    darken_factor: f32,
) -> i32 {
    ffi_guard(|| {
        let len = checked_stride_bytes(w, h, w.saturating_mul(4))?;
        ensure_disjoint_slices(&[(pixels.cast_const(), len), (scratch.cast_const(), len)])?;
        // SAFETY: Non-overlapping `pixels` and `scratch` verified writable for `w * h * 4` bytes.
        unsafe {
            let px = mut_slice_from_raw(pixels, len)?;
            let scr = mut_slice_from_raw(scratch, len)?;
            fast_blur_bgra32(
                px,
                scr,
                FastBlurParams {
                    width: w,
                    height: h,
                    radius,
                    passes,
                    darken_factor,
                },
            )
            .map_err(core_err)
        }
    })
}

/// Frozen ABI 2.1 `SubjectAwareBlurService.Brighten` shim.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_subject_blur_brighten(pixels: *mut u8, buf_len: i32, factor: f32) -> i32 {
    ffi_guard(|| {
        let len = pos_usize(buf_len)?;
        if len == 0 {
            return Ok(());
        }
        // SAFETY: Verified non-null mutable `pixels` with length `buf_len`.
        let px = unsafe { mut_slice_from_raw(pixels, len)? };
        brighten_bgra_in_place(px, factor);
        Ok(())
    })
}

/// Frozen ABI 2.1 `SubjectAwareBlurService.Composite` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_subject_blur_composite(
    background: *mut u8,
    subject_layer: *const u8,
    center_x: f32,
    center_y: f32,
    sub_width: f32,
    sub_height: f32,
    width: i32,
    height: i32,
    stride: i32,
) -> i32 {
    ffi_guard(|| {
        let len = checked_stride_bytes(width, height, stride)?;
        ensure_disjoint_slices(&[(background.cast_const(), len), (subject_layer, len)])?;
        // SAFETY: Disjoint background and subject layers verified for `stride * height` bytes.
        unsafe {
            let bg = mut_slice_from_raw(background, len)?;
            let sub = slice_from_raw(subject_layer, len)?;
            composite_subject_layers(
                bg,
                sub,
                SubjectCompositeParams {
                    width,
                    height,
                    bg_stride: stride,
                    sub_stride: stride,
                    center_x,
                    center_y,
                    sub_width,
                    sub_height,
                },
            )
            .map_err(core_err)
        }
    })
}

/// Frozen ABI 2.1 `SubjectAwareBlurService.ProcessBgra32` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_subject_blur_process_bgra32(
    background: *mut u8,
    subject_layer: *mut u8,
    scratch: *mut u8,
    w: i32,
    h: i32,
    stride: i32,
    center_x: f32,
    center_y: f32,
    sub_w: f32,
    sub_h: f32,
    bg_radius: i32,
    sub_radius: i32,
    bg_darken: f32,
    sub_brighten: f32,
) -> i32 {
    ffi_guard(|| {
        let bg_len = checked_stride_bytes(w, h, stride)?;
        let tight_len = checked_stride_bytes(w, h, w.saturating_mul(4))?;
        ensure_disjoint_slices(&[
            (background.cast_const(), bg_len),
            (subject_layer.cast_const(), tight_len),
            (scratch.cast_const(), tight_len),
        ])?;
        // SAFETY: Distinct mutable buffers validated for exact byte requirements.
        unsafe {
            let bg = mut_slice_from_raw(background, bg_len)?;
            let sub = mut_slice_from_raw(subject_layer, tight_len)?;
            let scr = mut_slice_from_raw(scratch, tight_len)?;
            subject_blur_bgra32(
                bg,
                sub,
                scr,
                SubjectBlurParams {
                    width: w,
                    height: h,
                    stride,
                    center_x,
                    center_y,
                    sub_width: sub_w,
                    sub_height: sub_h,
                    bg_radius,
                    sub_radius,
                    bg_darken,
                    sub_brighten,
                },
            )
            .map_err(core_err)
        }
    })
}

// ---------------------------------------------------------------------------
// SmartCrop Preprocess, Decode, Policy & Session Shims
// ---------------------------------------------------------------------------

/// Frozen ABI 2.1 `SmartCropPreprocess.PreprocessBgra32` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_preprocess_bgra32(
    pixels: *const u8,
    length: i32,
    width: i32,
    height: i32,
    stride: i32,
    tensor: *mut f32,
    capacity: i32,
    out_scale: *mut f32,
) -> i32 {
    ffi_guard(|| {
        let len = pos_usize(length)?;
        let cap = pos_usize(capacity)?;
        // SAFETY: Validates non-null aligned float outputs and pixel buffer bounds.
        unsafe {
            validate_aligned_out(out_scale)?;
            let px = slice_from_raw(pixels, len)?;
            let ten = mut_slice_from_raw(tensor, cap)?;
            let scale = preprocess_bgra32(px, [width, height, stride], ten).map_err(core_err)?;
            write_aligned(out_scale, scale)
        }
    })
}

/// Frozen ABI 2.1 `SmartCropPolicy.SelectSingleProminentPerson` shim.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_select_single_prominent_person(
    detections: *const VnCoreDetection,
    count: i32,
    out_person: *mut VnCoreDetection,
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_person.is_null() || out_found.is_null() || count <= 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Reads packed detection slice via `read_unaligned` and writes packed output unaligned.
        unsafe {
            ptr::write(out_found, 0);
            let dets: Vec<CoreDetection> = read_packed_slice(detections, count)?;
            let found = select_single_prominent_person(&dets);
            if let Some(p) = found {
                write_packed_one(out_person, VnCoreDetection::from(p))?;
                ptr::write(out_found, 1);
            }
            Ok(())
        }
    })
}

/// Frozen ABI 2.1 `SmartCropPolicy.TranslateCropDetections` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_translate_crop_detections(
    src: *const VnCoreDetection,
    src_count: i32,
    crop_x: i32,
    crop_y: i32,
    crop_width: i32,
    crop_height: i32,
    out_dst: *mut VnCoreDetection,
    dst_cap: i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if src_count < 0 || dst_cap < 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validates aligned `out_written` and reads packed `src` via `read_unaligned`.
        unsafe {
            validate_aligned_out(out_written)?;
            write_aligned(out_written, 0)?;
            let src_vec: Vec<CoreDetection> = read_packed_slice(src, src_count)?;
            let eff_cap = if out_dst.is_null() {
                0
            } else {
                pos_usize(dst_cap)?
            };
            let mut dst_vec = vec![CoreDetection::default(); eff_cap];
            let outcome = translate_crop_detections(
                &src_vec,
                CoreRect {
                    x: crop_x,
                    y: crop_y,
                    width: crop_width,
                    height: crop_height,
                },
                &mut dst_vec,
            );
            if outcome.buffer_too_small {
                write_aligned(out_written, 0)?;
                return Err(VnStatus::BufferTooSmall);
            }
            write_packed_slice(out_dst, &dst_vec[..outcome.written])?;
            let written_i32 = i32::try_from(outcome.written).map_err(|_| VnStatus::Fail)?;
            write_aligned(out_written, written_i32)
        }
    })
}

/// Frozen ABI 2.1 `SmartCropPolicy.PartitionHybridCandidates` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_partition_hybrid_candidates(
    src: *const VnCoreDetection,
    src_count: i32,
    out_candidates: *mut VnCoreDetection,
    cap: i32,
    out_person_count: *mut i32,
    out_object_count: *mut i32,
    out_kept_count: *mut i32,
    out_is_person_mode: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if src_count < 0 || cap < 0 || out_is_person_mode.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validates aligned integer out pointers and reads packed `src` unaligned.
        unsafe {
            validate_aligned_out(out_person_count)?;
            validate_aligned_out(out_object_count)?;
            validate_aligned_out(out_kept_count)?;
            let src_vec: Vec<CoreDetection> = read_packed_slice(src, src_count)?;
            let eff_cap = if out_candidates.is_null() {
                0
            } else {
                pos_usize(cap)?
            };
            let mut dst_vec = vec![CoreDetection::default(); eff_cap];
            let res = partition_hybrid_candidates(&src_vec, &mut dst_vec);
            if let Ok(part) = res {
                write_packed_slice(out_candidates, &dst_vec[..part.kept_count])?;
                write_aligned(
                    out_person_count,
                    i32::try_from(part.person_count).unwrap_or(0),
                )?;
                write_aligned(
                    out_object_count,
                    i32::try_from(part.object_count).unwrap_or(0),
                )?;
                write_aligned(out_kept_count, i32::try_from(part.kept_count).unwrap_or(0))?;
                ptr::write(out_is_person_mode, u8::from(part.is_person_mode));
                Ok(())
            } else {
                Err(VnStatus::BufferTooSmall)
            }
        }
    })
}

/// Frozen ABI 2.1 `SmartCropPolicy.SelectPortraitFace` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_select_portrait_face(
    face_boxes: *const VnCoreRect,
    face_count: i32,
    scale: f64,
    person: *const VnCoreDetection,
    out_best_face: *mut VnCoreDetection,
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if face_boxes.is_null()
            || face_count <= 0
            || person.is_null()
            || out_best_face.is_null()
            || out_found.is_null()
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Reads packed slices/structs via `read_unaligned` and writes packed output unaligned.
        unsafe {
            ptr::write(out_found, 0);
            let boxes: Vec<CoreRect> = read_packed_slice(face_boxes, face_count)?;
            let p: CoreDetection = ptr::read_unaligned(person).into();
            if let Some(best) = select_portrait_face(&boxes, scale, &p) {
                write_packed_one(out_best_face, VnCoreDetection::from(best))?;
                ptr::write(out_found, 1);
            }
            Ok(())
        }
    })
}

/// Frozen ABI 2.1 `SmartCropPolicy.ApplyNms` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_apply_nms(
    in_detections: *const VnCoreDetection,
    in_count: i32,
    out_detections: *mut VnCoreDetection,
    out_cap: i32,
    out_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if in_count < 0 || out_cap < 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Reads packed detections unaligned and validates aligned `out_count`.
        unsafe {
            validate_aligned_out(out_count)?;
            write_aligned(out_count, 0)?;
            let src_vec: Vec<CoreDetection> = read_packed_slice(in_detections, in_count)?;
            let eff_cap = if out_detections.is_null() {
                0
            } else {
                pos_usize(out_cap)?
            };
            let mut dst_vec = vec![CoreDetection::default(); eff_cap];
            match apply_nms_to_slice(&src_vec, &mut dst_vec) {
                Ok(needed) => {
                    write_aligned(
                        out_count,
                        i32::try_from(needed).map_err(|_| VnStatus::Fail)?,
                    )?;
                    write_packed_slice(out_detections, &dst_vec[..needed])
                }
                Err(vnotch_core::VnCoreError::BufferTooSmall { required }) => {
                    let count_i32 = i32::try_from(required).map_err(|_| VnStatus::Fail)?;
                    write_aligned(out_count, count_i32)?;
                    Err(VnStatus::BufferTooSmall)
                }
                Err(err) => Err(core_err(err)),
            }
        }
    })
}

/// Frozen ABI 2.1 `SmartCropPolicy.ParseYoloxAndNms` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_parse_yolox_and_nms(
    buffer: *const f32,
    img_width: i32,
    img_height: i32,
    scale: f32,
    out_detections: *mut VnCoreDetection,
    out_cap: i32,
    out_raw_count: *mut i32,
    out_nms_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_cap < 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validates aligned float input and `out_*_count` pointers.
        unsafe {
            validate_aligned_out(out_raw_count)?;
            validate_aligned_out(out_nms_count)?;
            write_aligned(out_raw_count, 0)?;
            write_aligned(out_nms_count, 0)?;
            let buf = slice_from_raw(buffer, YOLOX_ANCHORS * YOLOX_CHANNELS)?;
            let eff_cap = if out_detections.is_null() {
                0
            } else {
                pos_usize(out_cap)?
            };
            let mut dst_vec = vec![CoreDetection::default(); eff_cap];
            let outcome = parse_yolox_and_nms(buf, [img_width, img_height], scale, &mut dst_vec)
                .map_err(core_err)?;
            write_aligned(
                out_raw_count,
                i32::try_from(outcome.raw_count).map_err(|_| VnStatus::Fail)?,
            )?;
            write_aligned(
                out_nms_count,
                i32::try_from(outcome.nms_count).map_err(|_| VnStatus::Fail)?,
            )?;
            if outcome.written < outcome.nms_count {
                return Err(VnStatus::BufferTooSmall);
            }
            write_packed_slice(out_detections, &dst_vec[..outcome.written])
        }
    })
}

/// Frozen ABI 2.1 `SmartCropPolicy.FindBestSubjectBounds` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_find_best_subject_bounds(
    detections: *const VnCoreDetection,
    count: i32,
    img_width: i32,
    img_height: i32,
    out_bounds: *mut VnSubjectBounds,
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_bounds.is_null()
            || out_found.is_null()
            || count < 0
            || img_width <= 0
            || img_height <= 0
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Reads packed detections via `read_unaligned` and writes packed bounds unaligned.
        unsafe {
            ptr::write(out_found, 0);
            let dets: Vec<CoreDetection> = read_packed_slice(detections, count)?;
            if let Some(b) = find_best_subject_bounds(&dets, img_width, img_height) {
                write_packed_one(out_bounds, VnSubjectBounds::from(b))?;
                ptr::write(out_found, 1);
            }
            Ok(())
        }
    })
}

/// Frozen ABI 2.1 `SmartCropPolicy.GetPortraitCropRect` shim.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_get_portrait_crop_rect(
    face: *const VnCoreDetection,
    width: i32,
    height: i32,
    out_rect: *mut VnCoreRect,
) -> i32 {
    ffi_guard(|| {
        if face.is_null() || out_rect.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Reads packed `face` and writes packed `out_rect` unaligned.
        unsafe {
            let f: CoreDetection = ptr::read_unaligned(face).into();
            let r = get_portrait_crop_rect(&f, width, height).map_err(core_err)?;
            write_packed_one(out_rect, VnCoreRect::from(r))
        }
    })
}

/// Frozen ABI 2.1 `SmartCropPolicy.GetSinglePersonCropRect` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_get_single_person_crop_rect(
    person: *const VnCoreDetection,
    img_width: i32,
    img_height: i32,
    target_size: i32,
    out_rect: *mut VnCoreRect,
) -> i32 {
    ffi_guard(|| {
        if person.is_null() || out_rect.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Reads packed `person` and writes packed `out_rect` unaligned.
        unsafe {
            let p: CoreDetection = ptr::read_unaligned(person).into();
            let r = get_single_person_crop_rect(&p, img_width, img_height, target_size)
                .map_err(core_err)?;
            write_packed_one(out_rect, VnCoreRect::from(r))
        }
    })
}

/// Frozen ABI 2.1 `SmartCropPolicy.GetGroupPersonCropRect` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_get_group_person_crop_rect(
    persons: *const VnCoreDetection,
    count: i32,
    img_width: i32,
    img_height: i32,
    target_size: i32,
    out_rect: *mut VnCoreRect,
) -> i32 {
    ffi_guard(|| {
        if out_rect.is_null() || count <= 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Reads packed detections unaligned and writes packed `out_rect` unaligned.
        unsafe {
            let p: Vec<CoreDetection> = read_packed_slice(persons, count)?;
            let r = get_group_person_crop_rect(&p, img_width, img_height, target_size)
                .map_err(core_err)?;
            write_packed_one(out_rect, VnCoreRect::from(r))
        }
    })
}

/// Frozen ABI 2.1 `SmartCropPolicy.GetBestObjectCropRect` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_get_best_object_crop_rect(
    objects: *const VnCoreDetection,
    count: i32,
    img_width: i32,
    img_height: i32,
    target_size: i32,
    out_rect: *mut VnCoreRect,
) -> i32 {
    ffi_guard(|| {
        if out_rect.is_null() || count <= 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Reads packed detections unaligned and writes packed `out_rect` unaligned.
        unsafe {
            let o: Vec<CoreDetection> = read_packed_slice(objects, count)?;
            let r = get_best_object_crop_rect(&o, img_width, img_height, target_size)
                .map_err(core_err)?;
            write_packed_one(out_rect, VnCoreRect::from(r))
        }
    })
}

/// Frozen ABI 2.1 `SmartCrop.ComputeSaliencyCropRect` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_compute_saliency_crop_rect(
    pixels: *const u8,
    w: i32,
    h: i32,
    stride: i32,
    img_width: i32,
    img_height: i32,
    target_size: i32,
    out_rect: *mut VnCoreRect,
) -> i32 {
    ffi_guard(|| {
        if out_rect.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let len = checked_stride_bytes(w, h, stride)?;
        // SAFETY: Verified non-null pixel slice and writes packed `VnCoreRect` unaligned.
        unsafe {
            let px = slice_from_raw(pixels, len)?;
            let r = compute_saliency_crop_rect(
                px,
                [w, h, stride],
                [img_width, img_height],
                target_size,
            )
            .map_err(core_err)?;
            write_packed_one(out_rect, VnCoreRect::from(r))
        }
    })
}

/// Frozen ABI 2.1 `SmartCrop.ComputeSaliencySubjectBounds` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_compute_saliency_subject_bounds(
    pixels: *const u8,
    w: i32,
    h: i32,
    stride: i32,
    out_bounds: *mut VnSubjectBounds,
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_bounds.is_null() || out_found.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let len = checked_stride_bytes(w, h, stride)?;
        // SAFETY: Verified non-null pixel slice and writes packed `VnSubjectBounds` unaligned.
        unsafe {
            ptr::write(out_found, 0);
            let px = slice_from_raw(pixels, len)?;
            if let Some(b) = compute_saliency_subject_bounds(px, w, h, stride).map_err(core_err)? {
                write_packed_one(out_bounds, VnSubjectBounds::from(b))?;
                ptr::write(out_found, 1);
            }
            Ok(())
        }
    })
}

/// Frozen ABI 2.1 `SmartCrop.TryDetectTextCropRect` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_try_detect_text_crop_rect(
    pixels: *const u8,
    w: i32,
    h: i32,
    stride: i32,
    img_width: i32,
    img_height: i32,
    crop_size: i32,
    out_rect: *mut VnCoreRect,
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_rect.is_null() || out_found.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let len = checked_stride_bytes(w, h, stride)?;
        // SAFETY: Verified non-null pixel slice and writes packed `VnCoreRect` unaligned.
        unsafe {
            ptr::write(out_found, 0);
            let px = slice_from_raw(pixels, len)?;
            if let Some(r) =
                try_detect_text_crop_rect(px, [w, h, stride], [img_width, img_height], crop_size)
                    .map_err(core_err)?
            {
                write_packed_one(out_rect, VnCoreRect::from(r))?;
                ptr::write(out_found, 1);
            }
            Ok(())
        }
    })
}

/// Frozen ABI 2.1 UTF-16 `SmartCropSession.Create` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_session_create(
    model: *const u16,
    model_length: i32,
    directory: *const u16,
    directory_length: i32,
    prefer_dml: u8,
    out_handle: *mut i64,
    out_dml: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_dml.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validates UTF-16 pointers and aligned `out_handle`.
        unsafe {
            validate_aligned_out(out_handle)?;
            write_aligned(out_handle, 0)?;
            ptr::write(out_dml, 0);
            let model_path = read_utf16_path(model, model_length)?;
            let dir_path = read_utf16_path(directory, directory_length)?;
            let (sess, is_dml) =
                SmartCropSession::create(&model_path, Some(&dir_path), prefer_dml != 0)
                    .map_err(core_err)?;
            let handle = SMARTCROP_SESSIONS.insert(sess).map_err(core_err)?;
            write_aligned(out_handle, handle)?;
            ptr::write(out_dml, u8::from(is_dml));
            Ok(())
        }
    })
}

/// Frozen ABI 2.1 packed-detection `SmartCropSession.Infer` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validates pointer nullness/alignment inside ffi_guard"
)]
pub extern "system" fn vn_smartcrop_session_infer(
    handle: i64,
    pixels: *const u8,
    length: i32,
    width: i32,
    height: i32,
    stride: i32,
    detections: *mut VnCoreDetection,
    capacity: i32,
    out_count: *mut i32,
    out_dml: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_dml.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validates aligned scalar outputs, packed detection target, and pixel slice bounds.
        unsafe {
            validate_aligned_out(out_count)?;
            write_aligned(out_count, 0)?;
            ptr::write(out_dml, 0);
            let len = pos_usize(length)?;
            let cap = pos_usize(capacity)?;
            if detections.is_null() || cap < 3549 {
                return Err(VnStatus::InvalidArg);
            }
            let sess = SMARTCROP_SESSIONS
                .acquire(handle)
                .ok_or(VnStatus::InvalidArg)?;
            let px = slice_from_raw(pixels, len)?;
            let mut out_buf = vec![CoreDetection::default(); cap];
            let (count, is_dml) = sess
                .infer(px, [width, height, stride], &mut out_buf)
                .map_err(core_err)?;
            write_packed_slice(detections, &out_buf[..count])?;
            write_aligned(out_count, i32::try_from(count).map_err(|_| VnStatus::Fail)?)?;
            ptr::write(out_dml, u8::from(is_dml));
            Ok(())
        }
    })
}
