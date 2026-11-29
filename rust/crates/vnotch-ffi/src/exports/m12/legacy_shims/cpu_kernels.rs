//! Frozen ABI 2.1 legacy shims for M12 pure-CPU glass kernels and cadence/optics math.

#![allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" FFI export validates pointer nullness, lengths, and alignment inside ffi_guard"
)]

use crate::simd::glass::{box_blur_vertical_fast, frame_hash_128_fast, refract_gather_fast};
use vnotch_core::glass::{
    BackdropOptics, BackdropSampleRect, DynamicFresnelInput, DynamicFresnelStep, FrameSubmitQuery,
    GlassInteractionState, GlassMapParams, HorizontalBlurRegion, RefractGatherConfig,
    RefractionLutParams, UploadDeltaRequest, VerticalBlurRegion, analyze_backdrop_samples,
    box_blur_horizontal, build_refraction_lut, build_refraction_rows, compute_capture_interval_ms,
    compute_cpu_rim_opacities, compute_squircle_lut, copy_changed_rows, frame_fingerprint_fnv1a,
    gaussian_box_radii, sample_backdrop_optics, score_d3d9_adapter_u16, should_submit_frame,
    step_dynamic_fresnel,
};

use super::super::pods::{
    VnCpuRimOpacities, VnDynamicFresnelStep, VnGlassBackdropOpticsOut, VnGlassInteractionState,
    VnGlassMapParams,
};
use crate::abi::{VnStatus, ffi_guard};
use crate::sys::m12::cadence_registry::{
    display_cadence_get_refresh_rate, read_system_transparency,
};

fn valid_ptr<T>(ptr: *const T) -> bool {
    !ptr.is_null() && ptr.is_aligned()
}

fn valid_mut_ptr<T>(ptr: *mut T) -> bool {
    !ptr.is_null() && ptr.is_aligned()
}

fn map_core_err(err: &vnotch_core::VnCoreError) -> VnStatus {
    match err {
        vnotch_core::VnCoreError::BufferTooSmall { .. } => VnStatus::BufferTooSmall,
        _ => VnStatus::InvalidArg,
    }
}

const fn pack_optics(o: BackdropOptics) -> VnGlassBackdropOpticsOut {
    VnGlassBackdropOpticsOut {
        red: o.red,
        green: o.green,
        blue: o.blue,
        reserved: 0,
        light_x: o.light_x,
        light_y: o.light_y,
        contrast: o.contrast,
        outside_rgb: o.outside_rgb,
    }
}

const fn pack_fresnel_step(s: DynamicFresnelStep) -> VnDynamicFresnelStep {
    VnDynamicFresnelStep {
        fresnel_x: s.fresnel_x,
        fresnel_y: s.fresnel_y,
        fresnel_contrast: s.fresnel_contrast,
        tint_r: s.tint_rgb[0],
        tint_g: s.tint_rgb[1],
        tint_b: s.tint_rgb[2],
        bright_r: s.bright_rgb[0],
        bright_g: s.bright_rgb[1],
        bright_b: s.bright_rgb[2],
        mid_r: s.mid_rgb[0],
        mid_g: s.mid_rgb[1],
        mid_b: s.mid_rgb[2],
        inner_shadow_a: s.inner_shadow_a,
        origin_x: s.origin_x,
        origin_y: s.origin_y,
        radius_x: s.radius_x,
        radius_y: s.radius_y,
        bloom_opacity: s.bloom_opacity,
        fresnel_opacity: s.fresnel_opacity,
        inner_fresnel_opacity: s.inner_fresnel_opacity,
    }
}

/// Legacy ABI 2.1 shim for `vn_glass_compute_squircle_lut`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_compute_squircle_lut(
    power: f64,
    segments: i32,
    out_pow_cos: *mut f64,
    out_pow_sin: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if !valid_mut_ptr(out_pow_cos) || !valid_mut_ptr(out_pow_sin) || segments <= 1 {
            return Err(VnStatus::InvalidArg);
        }
        let len = usize::try_from(segments).unwrap_or(0);
        // SAFETY: caller provides `segments` writable aligned `f64` elements in both output buffers.
        let (cos_out, sin_out) = unsafe {
            (
                core::slice::from_raw_parts_mut(out_pow_cos, len),
                core::slice::from_raw_parts_mut(out_pow_sin, len),
            )
        };
        compute_squircle_lut(power, segments, cos_out, sin_out).map_err(|ref e| map_core_err(e))
    })
}

/// Legacy ABI 2.1 shim for `vn_glass_build_refraction_lut`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_build_refraction_lut(
    f_power: f64,
    refraction_a: f64,
    refraction_b: f64,
    refraction_c: f64,
    refraction_d: f64,
    out_lut: *mut f64,
    lut_len: i32,
) -> i32 {
    ffi_guard(|| {
        if !valid_mut_ptr(out_lut) || lut_len <= 1 {
            return Err(VnStatus::InvalidArg);
        }
        let len = usize::try_from(lut_len).unwrap_or(0);
        // SAFETY: caller provides `lut_len` writable aligned `f64` elements.
        let lut = unsafe { core::slice::from_raw_parts_mut(out_lut, len) };
        let params = RefractionLutParams {
            f_power,
            refraction_a,
            refraction_b,
            refraction_c,
            refraction_d,
        };
        build_refraction_lut(params, lut).map_err(|ref e| map_core_err(e))
    })
}

/// Legacy ABI 2.1 shim for `vn_glass_build_refraction_rows`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_build_refraction_rows(
    map_params: *const VnGlassMapParams,
    lut: *const f64,
    lut_len: i32,
    y_start: i32,
    y_end: i32,
    out_map: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let Ok(lut_u) = usize::try_from(lut_len) else {
            return Err(VnStatus::InvalidArg);
        };
        if map_params.is_null() || !valid_ptr(lut) || !valid_mut_ptr(out_map) || lut_u <= 1 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `map_params` is packed ABI 2.1; `read_unaligned` handles arbitrary alignment.
        let params = map_params_from_packed(&unsafe { map_params.read_unaligned() });
        if params.out_w <= 0 || params.out_h <= 0 || params.src_w <= 0 || params.src_h <= 0 {
            return Err(VnStatus::InvalidArg);
        }
        let Some(map_ints) = params
            .out_w
            .checked_mul(params.out_h)
            .and_then(|n| usize::try_from(n).ok())
            .and_then(|n| n.checked_mul(6))
        else {
            return Err(VnStatus::InvalidArg);
        };
        // SAFETY: `lut` has `lut_len` elements; `out_map` has `out_w * out_h * 6` elements.
        let (lut_slice, map_slice) = unsafe {
            (
                core::slice::from_raw_parts(lut, lut_u),
                core::slice::from_raw_parts_mut(out_map, map_ints),
            )
        };
        build_refraction_rows(&params, lut_slice, (y_start, y_end), map_slice)
            .map_err(|ref e| map_core_err(e))
    })
}

const fn map_params_from_packed(p: &VnGlassMapParams) -> GlassMapParams {
    GlassMapParams {
        out_w: p.out_w,
        out_h: p.out_h,
        src_w: p.src_w,
        src_h: p.src_h,
        margin: p.margin,
        notch_w: p.notch_w,
        notch_h: p.notch_h,
        notch_off_x: p.notch_off_x,
        notch_off_y: p.notch_off_y,
        capture_shift_x: p.capture_shift_x,
        capture_shift_y: p.capture_shift_y,
        out_scale: p.out_scale,
        top_corner_radius: p.top_corner_radius,
        bottom_corner_radius: p.bottom_corner_radius,
        edge_bend: p.edge_bend,
        chromatic_aberration: p.chromatic_aberration,
        distortion: p.distortion,
        f_power: p.f_power,
        refraction_a: p.refraction_a,
        refraction_b: p.refraction_b,
        refraction_c: p.refraction_c,
        refraction_d: p.refraction_d,
        refraction: p.refraction,
        z_radius: p.z_radius,
        bevel_mode: p.bevel_mode,
    }
}

/// Legacy ABI 2.1 shim for `vn_glass_refract_gather`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_refract_gather(
    src: *const u8,
    dst: *mut u8,
    refract_map: *const i32,
    src_stride: i32,
    start_pixel: i32,
    end_pixel: i32,
    adjust_color: u8,
    sat_factor: f32,
    bright_add: f32,
) -> i32 {
    ffi_guard(|| {
        let (Ok(start_u), Ok(end_u)) = (usize::try_from(start_pixel), usize::try_from(end_pixel))
        else {
            return Err(VnStatus::InvalidArg);
        };
        if src.is_null()
            || dst.is_null()
            || !valid_ptr(refract_map)
            || src_stride <= 0
            || end_u < start_u
        {
            return Err(VnStatus::InvalidArg);
        }
        if start_u == end_u {
            return Ok(());
        }
        let cfg = RefractGatherConfig {
            src_stride,
            start_pixel,
            end_pixel,
            adjust_color: adjust_color != 0,
            sat_factor,
            bright_add,
        };
        // SAFETY: validated non-null buffers & bounds; `run_refract_gather_shim` bounds-checks map offsets.
        unsafe { run_refract_gather_shim(src, dst, refract_map, (start_u, end_u), cfg) }
    })
}

/// # Safety
/// Caller guarantees `refract_map` has `end_u * 6` ints and `dst` has `end_u * 4` bytes.
unsafe fn run_refract_gather_shim(
    src: *const u8,
    dst: *mut u8,
    refract_map: *const i32,
    (start_u, end_u): (usize, usize),
    cfg: RefractGatherConfig,
) -> Result<(), VnStatus> {
    // SAFETY: `refract_map` holds `end_u * 6` `i32`s; `dst` holds `end_u * 4` bytes.
    let (map_slice, dst_slice) = unsafe {
        (
            core::slice::from_raw_parts(refract_map, end_u * 6),
            core::slice::from_raw_parts_mut(dst, end_u * 4),
        )
    };
    let src_bytes_needed =
        max_refract_src_bytes(&map_slice[start_u * 6..end_u * 6], cfg.src_stride)
            .ok_or(VnStatus::InvalidArg)?;
    // SAFETY: all cell indices in `map_slice[start..end]` fall within `src_bytes_needed`.
    let src_slice = unsafe { core::slice::from_raw_parts(src, src_bytes_needed) };
    refract_gather_fast(src_slice, dst_slice, map_slice, cfg).map_err(|ref e| map_core_err(e))
}

fn max_refract_src_bytes(cells: &[i32], stride: i32) -> Option<usize> {
    let mut max_end = 0usize;
    let stride_u = usize::try_from(stride).ok()?;
    for chunk in cells.as_chunks::<6>().0 {
        let mut touch = |idx: i32, aux: i32| -> Option<()> {
            let base = usize::try_from(idx).ok()?;
            let sx = if (aux & 1) != 0 { 4 } else { 0 };
            let sy = if (aux & 2) != 0 { stride_u } else { 0 };
            max_end = max_end.max(base + sx + sy + 4);
            Some(())
        };
        touch(chunk[0], chunk[1])?;
        touch(chunk[2], chunk[3])?;
        if chunk[4] != -1 {
            touch(chunk[4], chunk[5])?;
        }
    }
    Some(max_end)
}

/// Legacy ABI 2.1 shim for `vn_glass_box_blur_horizontal`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_box_blur_horizontal(
    src: *const u8,
    dst: *mut u8,
    w: i32,
    radius: i32,
    y0: i32,
    y1: i32,
) -> i32 {
    ffi_guard(|| {
        let (Ok(wu), Ok(y1_u)) = (usize::try_from(w), usize::try_from(y1)) else {
            return Err(VnStatus::InvalidArg);
        };
        if src.is_null()
            || dst.is_null()
            || wu == 0
            || !(0..=(1 << 20)).contains(&radius)
            || y0 < 0
            || y1 < y0
        {
            return Err(VnStatus::InvalidArg);
        }
        if y0 == y1 {
            return Ok(());
        }
        let bytes = y1_u
            .checked_mul(wu)
            .and_then(|n| n.checked_mul(4))
            .ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `y1 * w * 4` bytes are readable in `src` and writable in `dst` for `[y0, y1)`.
        let (src_s, dst_s) = unsafe {
            (
                core::slice::from_raw_parts(src, bytes),
                core::slice::from_raw_parts_mut(dst, bytes),
            )
        };
        box_blur_horizontal(src_s, dst_s, HorizontalBlurRegion { w, radius, y0, y1 })
            .map_err(|ref e| map_core_err(e))
    })
}

/// Legacy ABI 2.1 shim for `vn_glass_box_blur_vertical`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_box_blur_vertical(
    src: *const u8,
    dst: *mut u8,
    w: i32,
    h: i32,
    radius: i32,
    x0: i32,
    x1: i32,
) -> i32 {
    ffi_guard(|| {
        let (Ok(wu), Ok(hu)) = (usize::try_from(w), usize::try_from(h)) else {
            return Err(VnStatus::InvalidArg);
        };
        let valid_bounds = !src.is_null()
            && !dst.is_null()
            && wu > 0
            && hu > 0
            && (0..=(1 << 20)).contains(&radius);
        if !valid_bounds || x0 < 0 || x1 < x0 || x1 > w {
            return Err(VnStatus::InvalidArg);
        }
        if x0 == x1 {
            return Ok(());
        }
        let bytes = wu
            .checked_mul(hu)
            .and_then(|n| n.checked_mul(4))
            .ok_or(VnStatus::InvalidArg)?;
        let reg = VerticalBlurRegion {
            w,
            h,
            radius,
            x0,
            x1,
        };
        // SAFETY: `bytes` covers `w * h * 4` pixels in `src` and `dst`.
        unsafe { run_box_blur_vertical_shim(src, dst, bytes, reg) }
    })
}

/// # Safety
/// Caller guarantees `src` and `dst` each span at least `bytes` valid bytes.
unsafe fn run_box_blur_vertical_shim(
    src: *const u8,
    dst: *mut u8,
    bytes: usize,
    reg: VerticalBlurRegion,
) -> Result<(), VnStatus> {
    // SAFETY: `bytes` is validated as `w * h * 4` above.
    let (src_s, dst_s) = unsafe {
        (
            core::slice::from_raw_parts(src, bytes),
            core::slice::from_raw_parts_mut(dst, bytes),
        )
    };
    box_blur_vertical_fast(src_s, dst_s, reg).map_err(|ref e| map_core_err(e))
}

/// Legacy ABI 2.1 shim for `vn_glass_frame_hash_128`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_frame_hash_128(
    data: *const u8,
    length: i32,
    out_lo: *mut u64,
    out_hi: *mut u64,
) -> i32 {
    ffi_guard(|| {
        let Ok(len_u) = usize::try_from(length) else {
            return Err(VnStatus::InvalidArg);
        };
        if !valid_mut_ptr(out_lo) || !valid_mut_ptr(out_hi) || (len_u > 0 && data.is_null()) {
            return Err(VnStatus::InvalidArg);
        }
        let slice = if len_u == 0 {
            &[]
        } else {
            // SAFETY: caller guarantees `data` has `length` readable bytes.
            unsafe { core::slice::from_raw_parts(data, len_u) }
        };
        let (lo, hi) = frame_hash_128_fast(slice);
        // SAFETY: `out_lo` and `out_hi` are non-null and writable.
        unsafe {
            *out_lo = lo;
            *out_hi = hi;
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 shim for `vn_glass_frame_fingerprint_compute`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_frame_fingerprint_compute(
    pixels: *const u8,
    width: i32,
    height: i32,
    out_hash: *mut u64,
) -> i32 {
    ffi_guard(|| {
        if !valid_mut_ptr(out_hash) {
            return Err(VnStatus::InvalidArg);
        }
        if pixels.is_null() || width <= 0 || height <= 0 {
            // SAFETY: `out_hash` is non-null; baseline asserts `null` pixels yields `Ok` with `0`.
            unsafe {
                *out_hash = 0;
            }
            return Ok(());
        }
        let bytes = usize::try_from(width)
            .ok()
            .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
            .and_then(|n| n.checked_mul(4))
            .ok_or(VnStatus::InvalidArg)?;
        // SAFETY: caller guarantees `pixels` covers `width * height * 4` bytes.
        let slice = unsafe { core::slice::from_raw_parts(pixels, bytes) };
        let h = frame_fingerprint_fnv1a(slice, width, height).map_err(|_| VnStatus::InvalidArg)?;
        // SAFETY: `out_hash` is non-null and writable.
        unsafe {
            *out_hash = h;
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 shim for `vn_glass_analyze_backdrop_samples`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_analyze_backdrop_samples(
    rgb_samples: *const i32,
    sample_len: i32,
    columns: i32,
    rows: i32,
    out_optics: *mut VnGlassBackdropOpticsOut,
) -> i32 {
    ffi_guard(|| {
        let Ok(len_u) = usize::try_from(sample_len) else {
            return Err(VnStatus::InvalidArg);
        };
        if out_optics.is_null() || (len_u > 0 && !valid_ptr(rgb_samples)) {
            return Err(VnStatus::InvalidArg);
        }
        let samples = if len_u == 0 {
            &[]
        } else {
            // SAFETY: caller guarantees `rgb_samples` holds `sample_len` elements.
            unsafe { core::slice::from_raw_parts(rgb_samples, len_u) }
        };
        let packed = pack_optics(analyze_backdrop_samples(samples, columns, rows));
        // SAFETY: `out_optics` is non-null and packed; `write_unaligned` handles arbitrary alignment.
        unsafe {
            out_optics.write_unaligned(packed);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 shim for `vn_glass_sample_backdrop_optics`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_sample_backdrop_optics(
    dib_bits: *const u8,
    src_w: i32,
    src_h: i32,
    sample_x: i32,
    sample_y: i32,
    sample_w: i32,
    sample_h: i32,
    out_optics: *mut VnGlassBackdropOpticsOut,
) -> i32 {
    ffi_guard(|| {
        let (Ok(wu), Ok(hu)) = (usize::try_from(src_w), usize::try_from(src_h)) else {
            return Err(VnStatus::InvalidArg);
        };
        if dib_bits.is_null()
            || out_optics.is_null()
            || wu == 0
            || hu == 0
            || sample_w <= 0
            || sample_h <= 0
        {
            return Err(VnStatus::InvalidArg);
        }
        let bytes = wu
            .checked_mul(hu)
            .and_then(|n| n.checked_mul(4))
            .filter(|&b| i32::try_from(b).is_ok())
            .ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `dib_bits` holds `src_w * src_h * 4` bytes.
        let dib = unsafe { core::slice::from_raw_parts(dib_bits, bytes) };
        let rect = BackdropSampleRect {
            src_w,
            src_h,
            sample_x,
            sample_y,
            sample_w,
            sample_h,
        };
        let optics = sample_backdrop_optics(dib, rect).map_err(|_| VnStatus::InvalidArg)?;
        // SAFETY: `out_optics` is non-null and writable (`write_unaligned` for Pack=1).
        unsafe {
            out_optics.write_unaligned(pack_optics(optics));
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 shim for `vn_glass_binder_compute_cpu_rim_opacities`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_binder_compute_cpu_rim_opacities(
    edge_highlight: f64,
    specular: f64,
    fresnel: f64,
    chroma: f64,
    out_opacities: *mut VnCpuRimOpacities,
) -> i32 {
    ffi_guard(|| {
        if out_opacities.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let r = compute_cpu_rim_opacities(edge_highlight, specular, fresnel, chroma);
        let packed = VnCpuRimOpacities {
            active_fresnel: r.active_fresnel,
            rim: r.rim,
            depth_rim: r.depth_rim,
            fresnel_bloom: r.fresnel_bloom,
            fresnel: r.fresnel,
            inner_fresnel: r.inner_fresnel,
            specular: r.specular,
            cool_rim: r.cool_rim,
            warm_rim: r.warm_rim,
        };
        // SAFETY: `out_opacities` is non-null (`write_unaligned` for Pack=1).
        unsafe {
            out_opacities.write_unaligned(packed);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 shim for `vn_glass_binder_step_dynamic_fresnel`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_binder_step_dynamic_fresnel(
    now_ticks: i64,
    last_ticks: i64,
    active_fresnel_level: f64,
    light_x: f64,
    light_y: f64,
    contrast: f64,
    optic_r: u8,
    optic_g: u8,
    optic_b: u8,
    cur_x: f64,
    cur_y: f64,
    cur_contrast: f64,
    cur_tint_r: u8,
    cur_tint_g: u8,
    cur_tint_b: u8,
    out_step: *mut VnDynamicFresnelStep,
) -> i32 {
    ffi_guard(|| {
        if out_step.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let input = DynamicFresnelInput {
            now_ticks,
            last_ticks,
            active_fresnel_level,
            light_x,
            light_y,
            contrast,
            optic_rgb: [optic_r, optic_g, optic_b],
            cur_x,
            cur_y,
            cur_contrast,
            cur_tint_rgb: [cur_tint_r, cur_tint_g, cur_tint_b],
        };
        let packed = pack_fresnel_step(step_dynamic_fresnel(input));
        // SAFETY: `out_step` is non-null (`write_unaligned` for Pack=1).
        unsafe {
            out_step.write_unaligned(packed);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 shim for `vn_glass_binder_read_system_transparency`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_binder_read_system_transparency(out_enabled: *mut u8) -> i32 {
    ffi_guard(|| {
        if out_enabled.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let enabled = read_system_transparency();
        // SAFETY: `out_enabled` is non-null and writable.
        unsafe {
            *out_enabled = u8::from(enabled);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 shim for `vn_glass_upload_delta_copy_changed_rows`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_upload_delta_copy_changed_rows(
    source: *const u8,
    source_stride: i32,
    destination: *mut u8,
    destination_stride: i32,
    row_bytes: i32,
    height: i32,
    out_top: *mut i32,
    out_bottom: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if source.is_null()
            || destination.is_null()
            || !valid_mut_ptr(out_top)
            || !valid_mut_ptr(out_bottom)
        {
            return Err(VnStatus::InvalidArg);
        }
        let req = UploadDeltaRequest {
            source_stride,
            destination_stride,
            row_bytes,
            height,
        };
        let row_u = usize::try_from(row_bytes).map_err(|_| VnStatus::InvalidArg)?;
        let h_u = usize::try_from(height).map_err(|_| VnStatus::InvalidArg)?;
        let ss_u = usize::try_from(source_stride).map_err(|_| VnStatus::InvalidArg)?;
        let ds_u = usize::try_from(destination_stride).map_err(|_| VnStatus::InvalidArg)?;
        if ss_u < row_u || ds_u < row_u {
            return Err(VnStatus::InvalidArg);
        }
        if row_u == 0 || h_u == 0 {
            // SAFETY: `out_top` and `out_bottom` are non-null and writable.
            unsafe { (*out_top, *out_bottom) = (-1, -1) };
            return Ok(());
        }
        // SAFETY: validated strides, `height >= 1`, and non-null `out_top`/`out_bottom`.
        unsafe {
            run_upload_delta_shim(
                (source, destination),
                (row_u, h_u, ss_u, ds_u),
                req,
                (out_top, out_bottom),
            )
        }
    })
}

/// # Safety
/// Caller guarantees `source` / `destination` span `height` rows and `out_top` / `out_bottom` are writable.
unsafe fn run_upload_delta_shim(
    (source, destination): (*const u8, *mut u8),
    (row_u, h_u, ss_u, ds_u): (usize, usize, usize, usize),
    req: UploadDeltaRequest,
    (out_top, out_bottom): (*mut i32, *mut i32),
) -> Result<(), VnStatus> {
    // SAFETY: strides and row_bytes cover `height` rows in `source` and `destination`.
    let (src_s, dst_s) = unsafe {
        (
            core::slice::from_raw_parts(source, (h_u - 1) * ss_u + row_u),
            core::slice::from_raw_parts_mut(destination, (h_u - 1) * ds_u + row_u),
        )
    };
    let span = copy_changed_rows(src_s, dst_s, req).map_err(|_| VnStatus::InvalidArg)?;
    // SAFETY: `out_top` and `out_bottom` are non-null and writable.
    unsafe { (*out_top, *out_bottom) = (span.top, span.bottom) };
    Ok(())
}

/// Legacy ABI 2.1 shim for `vn_glass_gaussian_box_radii`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_gaussian_box_radii(
    sigma: f64,
    passes: i32,
    out_radii: *mut i32,
    radii_cap: i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let Ok(cap_u) = usize::try_from(radii_cap) else {
            return Err(VnStatus::InvalidArg);
        };
        if !valid_mut_ptr(out_radii) || !valid_mut_ptr(out_written) || cap_u == 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_radii` holds `radii_cap` writable elements.
        let radii = unsafe { core::slice::from_raw_parts_mut(out_radii, cap_u) };
        match gaussian_box_radii(sigma, passes, radii) {
            Ok(written) => {
                // SAFETY: `out_written` is non-null and writable.
                unsafe {
                    *out_written = i32::try_from(written).unwrap_or(0);
                }
                Ok(())
            }
            Err(vnotch_core::VnCoreError::BufferTooSmall { .. }) => {
                // SAFETY: baseline requires `*out_written = 0` on `BufferTooSmall`.
                unsafe {
                    *out_written = 0;
                }
                Err(VnStatus::BufferTooSmall)
            }
            Err(_) => Err(VnStatus::InvalidArg),
        }
    })
}

/// Legacy ABI 2.1 shim for `vn_glass_compute_capture_interval_ms`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_compute_capture_interval_ms(
    configured_fps: i32,
    display_refresh_hz: i32,
    ultimate_gpu: u8,
    out_interval_ms: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if !valid_mut_ptr(out_interval_ms) {
            return Err(VnStatus::InvalidArg);
        }
        let val =
            compute_capture_interval_ms(configured_fps, display_refresh_hz, ultimate_gpu != 0);
        // SAFETY: `out_interval_ms` is non-null and writable.
        unsafe {
            *out_interval_ms = val;
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 shim for `vn_glass_should_submit_frame`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_should_submit_frame(
    now_ticks: i64,
    last_submit_ticks: i64,
    stopwatch_freq: i64,
    active_interval_ms: f64,
    force_present: u8,
    out_should_submit: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_should_submit.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let submit = should_submit_frame(FrameSubmitQuery {
            now_ticks,
            last_submit_ticks,
            stopwatch_freq,
            active_interval_ms,
            force_present: force_present != 0,
        });
        // SAFETY: `out_should_submit` is non-null and writable.
        unsafe {
            *out_should_submit = u8::from(submit);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 shim for `vn_glass_score_d3d9_adapter` (UTF-16).
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_score_d3d9_adapter(
    description: *const u16,
    desc_len: i32,
    vendor_id: u32,
    out_score: *mut i64,
) -> i32 {
    ffi_guard(|| {
        let Ok(len_u) = usize::try_from(desc_len) else {
            return Err(VnStatus::InvalidArg);
        };
        if !valid_mut_ptr(out_score) || (len_u > 0 && !valid_ptr(description)) {
            return Err(VnStatus::InvalidArg);
        }
        let slice = if len_u == 0 {
            &[]
        } else {
            // SAFETY: caller provides `desc_len` UTF-16 code units.
            unsafe { core::slice::from_raw_parts(description, len_u) }
        };
        let score = score_d3d9_adapter_u16(slice, vendor_id);
        // SAFETY: `out_score` is non-null and writable.
        unsafe {
            *out_score = score;
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 shim for `vn_glass_display_cadence_get_refresh_rate`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_display_cadence_get_refresh_rate(
    hwnd: isize,
    out_has_value: *mut u8,
    out_hz: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_has_value.is_null() || !valid_mut_ptr(out_hz) {
            return Err(VnStatus::InvalidArg);
        }
        let (has, hz) = match display_cadence_get_refresh_rate(hwnd) {
            Some(v) => (1u8, v),
            None => (0u8, 0),
        };
        // SAFETY: both pointers are non-null and writable.
        unsafe {
            *out_has_value = has;
            *out_hz = hz;
        }
        Ok(())
    })
}

const fn interaction_to_core(s: VnGlassInteractionState) -> GlassInteractionState {
    GlassInteractionState {
        target_x: s.target_x,
        target_y: s.target_y,
        x: s.x,
        y: s.y,
        velocity_x: s.velocity_x,
        velocity_y: s.velocity_y,
        active: s.active,
        active_target: s.active_target,
        active_velocity: s.active_velocity,
        press: s.press,
        press_target: s.press_target,
        press_velocity: s.press_velocity,
        light_x: s.light_x,
        light_y: s.light_y,
        light_velocity_x: s.light_velocity_x,
        light_velocity_y: s.light_velocity_y,
    }
}

const fn interaction_to_packed(s: &GlassInteractionState) -> VnGlassInteractionState {
    VnGlassInteractionState {
        target_x: s.target_x,
        target_y: s.target_y,
        x: s.x,
        y: s.y,
        velocity_x: s.velocity_x,
        velocity_y: s.velocity_y,
        active: s.active,
        active_target: s.active_target,
        active_velocity: s.active_velocity,
        press: s.press,
        press_target: s.press_target,
        press_velocity: s.press_velocity,
        light_x: s.light_x,
        light_y: s.light_y,
        light_velocity_x: s.light_velocity_x,
        light_velocity_y: s.light_velocity_y,
    }
}

/// Legacy ABI 2.1 shim for `vn_liquid_glass_interaction_advance`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_liquid_glass_interaction_advance(
    state: *mut VnGlassInteractionState,
    delta_time: f64,
    out_is_settled: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if state.is_null() || out_is_settled.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `state` is packed ABI 2.1; `read_unaligned` / `write_unaligned` handles arbitrary alignment.
        let mut s_core = interaction_to_core(unsafe { state.read_unaligned() });
        let settled = s_core.advance(delta_time);
        let updated = interaction_to_packed(&s_core);
        // SAFETY: both pointers are non-null and writable.
        unsafe {
            state.write_unaligned(updated);
            *out_is_settled = u8::from(settled);
        }
        Ok(())
    })
}
