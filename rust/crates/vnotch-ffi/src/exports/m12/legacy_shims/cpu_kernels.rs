//! Frozen ABI 2.1 legacy shims for M12 pure-CPU glass kernels and cadence/optics math.

#![allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" FFI export validates pointer nullness, lengths, and alignment inside ffi_guard"
)]

use vnotch_core::glass::{
    BackdropOptics, BackdropSampleRect, DynamicFresnelStep, GlassInteractionState, GlassMapParams,
    HorizontalBlurRegion, RefractGatherConfig, RefractionLutParams, UploadDeltaRequest,
    VerticalBlurRegion, copy_changed_rows, score_d3d9_adapter_u16,
};

use super::super::cpu_abi::{
    box_blur_horizontal_inner, box_blur_vertical_inner, build_refraction_lut_inner,
    build_refraction_rows_inner, compute_squircle_lut_inner, frame_fingerprint_inner,
    frame_hash_128_inner, gaussian_box_radii_inner, refract_gather_inner,
    sample_backdrop_optics_inner, valid_mut_ptr, valid_ptr, vn_glass_analyze_backdrop_samples_v2,
    vn_glass_binder_compute_cpu_rim_opacities_v2, vn_glass_binder_read_system_transparency_v2,
    vn_glass_binder_step_dynamic_fresnel_v2, vn_glass_compute_capture_interval_ms_v2,
    vn_glass_display_cadence_get_refresh_rate_v2, vn_glass_should_submit_frame_v2,
    vn_liquid_glass_interaction_advance_v2,
};
use super::super::pods::{
    VnBackdropAnalyzeSamplesReq, VnCpuRimOpacities, VnCpuRimOpacitiesReq, VnCpuRimOpacitiesV2,
    VnDynamicFresnelStep, VnDynamicFresnelStepReq, VnDynamicFresnelStepV2,
    VnGlassBackdropOpticsOut, VnGlassInteractionState, VnGlassInteractionStateV2, VnGlassMapParams,
    VnGlassSubmitFrameReq,
};
use crate::abi::{VnStatus, ffi_guard};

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

const fn fresnel_v2_to_packed(s: VnDynamicFresnelStepV2) -> VnDynamicFresnelStep {
    pack_fresnel_step(DynamicFresnelStep {
        fresnel_x: s.fresnel_x,
        fresnel_y: s.fresnel_y,
        fresnel_contrast: s.fresnel_contrast,
        tint_rgb: [s.tint_r, s.tint_g, s.tint_b],
        bright_rgb: [s.bright_r, s.bright_g, s.bright_b],
        mid_rgb: [s.mid_r, s.mid_g, s.mid_b],
        inner_shadow_a: s.inner_shadow_a,
        origin_x: s.origin_x,
        origin_y: s.origin_y,
        radius_x: s.radius_x,
        radius_y: s.radius_y,
        bloom_opacity: s.bloom_opacity,
        fresnel_opacity: s.fresnel_opacity,
        inner_fresnel_opacity: s.inner_fresnel_opacity,
    })
}

/// Legacy ABI 2.1 shim for `vn_glass_compute_squircle_lut`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_compute_squircle_lut(
    power: f64,
    segments: i32,
    out_pow_cos: *mut f64,
    out_pow_sin: *mut f64,
) -> i32 {
    ffi_guard(|| compute_squircle_lut_inner(power, segments, out_pow_cos, out_pow_sin))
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
        build_refraction_lut_inner(
            RefractionLutParams {
                f_power,
                refraction_a,
                refraction_b,
                refraction_c,
                refraction_d,
            },
            out_lut,
            lut_len,
        )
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
        if map_params.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `map_params` is packed ABI 2.1; `read_unaligned` handles arbitrary alignment.
        let params = map_params_from_packed(&unsafe { map_params.read_unaligned() });
        build_refraction_rows_inner(&params, (lut, lut_len), Some((y_start, y_end)), out_map)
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
        refract_gather_inner(
            (src, dst, refract_map),
            RefractGatherConfig {
                src_stride,
                start_pixel,
                end_pixel,
                adjust_color: adjust_color != 0,
                sat_factor,
                bright_add,
            },
            false,
        )
    })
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
        box_blur_horizontal_inner(src, dst, HorizontalBlurRegion { w, radius, y0, y1 }, false)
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
        box_blur_vertical_inner(
            src,
            dst,
            VerticalBlurRegion {
                w,
                h,
                radius,
                x0,
                x1,
            },
            false,
        )
    })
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
        if !valid_mut_ptr(out_lo) || !valid_mut_ptr(out_hi) {
            return Err(VnStatus::InvalidArg);
        }
        let (lo, hi) = frame_hash_128_inner(data, length)?;
        // SAFETY: `out_lo` and `out_hi` are non-null, aligned, and writable.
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
        let h = frame_fingerprint_inner(pixels, width, height)?;
        // SAFETY: `out_hash` is non-null, aligned, and writable.
        unsafe { *out_hash = h };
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
    if out_optics.is_null() {
        return VnStatus::InvalidArg as i32;
    }
    let req = VnBackdropAnalyzeSamplesReq {
        sample_len,
        columns,
        rows,
        reserved: 0,
    };
    let mut v2 = super::super::pods::VnGlassBackdropOpticsOutV2::default();
    let rc = vn_glass_analyze_backdrop_samples_v2(rgb_samples, &raw const req, &raw mut v2);
    if rc == 0 {
        let packed = VnGlassBackdropOpticsOut {
            red: v2.red,
            green: v2.green,
            blue: v2.blue,
            reserved: 0,
            light_x: v2.light_x,
            light_y: v2.light_y,
            contrast: v2.contrast,
            outside_rgb: v2.outside_rgb,
        };
        // SAFETY: `out_optics` is non-null and packed; `write_unaligned` handles arbitrary alignment.
        unsafe { out_optics.write_unaligned(packed) };
    }
    rc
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
        if out_optics.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let optics = sample_backdrop_optics_inner(
            dib_bits,
            BackdropSampleRect {
                src_w,
                src_h,
                sample_x,
                sample_y,
                sample_w,
                sample_h,
            },
        )?;
        // SAFETY: `out_optics` is non-null and writable (`write_unaligned` for Pack=1).
        unsafe { out_optics.write_unaligned(pack_optics(optics)) };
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
    if out_opacities.is_null() {
        return VnStatus::InvalidArg as i32;
    }
    let req = VnCpuRimOpacitiesReq {
        edge_highlight,
        specular,
        fresnel,
        chroma,
    };
    let mut v2 = VnCpuRimOpacitiesV2::default();
    let rc = vn_glass_binder_compute_cpu_rim_opacities_v2(&raw const req, &raw mut v2);
    if rc == 0 {
        let packed = VnCpuRimOpacities {
            active_fresnel: v2.active_fresnel,
            rim: v2.rim,
            depth_rim: v2.depth_rim,
            fresnel_bloom: v2.fresnel_bloom,
            fresnel: v2.fresnel,
            inner_fresnel: v2.inner_fresnel,
            specular: v2.specular,
            cool_rim: v2.cool_rim,
            warm_rim: v2.warm_rim,
        };
        // SAFETY: `out_opacities` is non-null (`write_unaligned` for Pack=1).
        unsafe { out_opacities.write_unaligned(packed) };
    }
    rc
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
    if out_step.is_null() {
        return VnStatus::InvalidArg as i32;
    }
    let req = VnDynamicFresnelStepReq {
        now_ticks,
        last_ticks,
        active_fresnel_level,
        light_x,
        light_y,
        contrast,
        cur_x,
        cur_y,
        cur_contrast,
        optic_r,
        optic_g,
        optic_b,
        cur_tint_r,
        cur_tint_g,
        cur_tint_b,
        reserved: [0; 2],
    };
    let mut v2 = VnDynamicFresnelStepV2::default();
    let rc = vn_glass_binder_step_dynamic_fresnel_v2(&raw const req, &raw mut v2);
    if rc == 0 {
        // SAFETY: `out_step` is non-null (`write_unaligned` for Pack=1).
        unsafe { out_step.write_unaligned(fresnel_v2_to_packed(v2)) };
    }
    rc
}

/// Legacy ABI 2.1 shim for `vn_glass_binder_read_system_transparency`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_binder_read_system_transparency(out_enabled: *mut u8) -> i32 {
    vn_glass_binder_read_system_transparency_v2(out_enabled)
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
            unsafe { (*out_top, *out_bottom) = (0, 0) };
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
    let req = super::super::pods::VnGlassGaussianRadiiReq {
        sigma,
        passes,
        radii_cap,
    };
    ffi_guard(|| gaussian_box_radii_inner(req, out_radii, out_written))
}

/// Legacy ABI 2.1 shim for `vn_glass_compute_capture_interval_ms`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_glass_compute_capture_interval_ms(
    configured_fps: i32,
    display_refresh_hz: i32,
    ultimate_gpu: u8,
    out_interval_ms: *mut f64,
) -> i32 {
    vn_glass_compute_capture_interval_ms_v2(
        configured_fps,
        display_refresh_hz,
        ultimate_gpu,
        out_interval_ms,
    )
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
    let req = VnGlassSubmitFrameReq {
        now_ticks,
        last_submit_ticks,
        stopwatch_freq,
        active_interval_ms,
        force_present,
        reserved: [0; 7],
    };
    vn_glass_should_submit_frame_v2(&raw const req, out_should_submit)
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
            // SAFETY: caller provides `desc_len` UTF-16 code units when `len_u > 0`.
            unsafe { core::slice::from_raw_parts(description, len_u) }
        };
        let score = score_d3d9_adapter_u16(slice, vendor_id);
        // SAFETY: `out_score` is non-null and writable.
        unsafe { *out_score = score };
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
    vn_glass_display_cadence_get_refresh_rate_v2(hwnd, out_has_value, out_hz)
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

const fn packed_to_v2(p: VnGlassInteractionState) -> VnGlassInteractionStateV2 {
    let mut v2 = VnGlassInteractionStateV2 {
        target_x: p.target_x,
        target_y: p.target_y,
        x: p.x,
        y: p.y,
        velocity_x: p.velocity_x,
        velocity_y: p.velocity_y,
        active: p.active,
        active_target: p.active_target,
        active_velocity: p.active_velocity,
        press: p.press,
        press_target: p.press_target,
        press_velocity: p.press_velocity,
        light_x: p.light_x,
        light_y: p.light_y,
        light_velocity_x: p.light_velocity_x,
        light_velocity_y: p.light_velocity_y,
    };
    let _ = &mut v2;
    v2
}

const fn v2_to_packed(v: &VnGlassInteractionStateV2) -> VnGlassInteractionState {
    interaction_to_packed(&GlassInteractionState {
        target_x: v.target_x,
        target_y: v.target_y,
        x: v.x,
        y: v.y,
        velocity_x: v.velocity_x,
        velocity_y: v.velocity_y,
        active: v.active,
        active_target: v.active_target,
        active_velocity: v.active_velocity,
        press: v.press,
        press_target: v.press_target,
        press_velocity: v.press_velocity,
        light_x: v.light_x,
        light_y: v.light_y,
        light_velocity_x: v.light_velocity_x,
        light_velocity_y: v.light_velocity_y,
    })
}

/// Legacy ABI 2.1 shim for `vn_liquid_glass_interaction_advance`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_liquid_glass_interaction_advance(
    state: *mut VnGlassInteractionState,
    delta_time: f64,
    out_is_settled: *mut u8,
) -> i32 {
    if state.is_null() {
        return VnStatus::InvalidArg as i32;
    }
    // SAFETY: `state` is packed ABI 2.1; `read_unaligned` handles arbitrary alignment.
    let mut v2 = packed_to_v2(unsafe { state.read_unaligned() });
    let rc = vn_liquid_glass_interaction_advance_v2(&raw mut v2, delta_time, out_is_settled);
    if rc == 0 {
        let updated = v2_to_packed(&v2);
        // SAFETY: `state` is non-null (`write_unaligned` for Pack=1).
        unsafe { state.write_unaligned(updated) };
    }
    rc
}
