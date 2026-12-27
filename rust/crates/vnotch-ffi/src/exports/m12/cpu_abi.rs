//! Non-legacy C ABI 2.2 exports for parallel CPU glass kernels, optics, cadence, history, and geometry.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" FFI export validates pointer nullness, lengths, and alignment inside ffi_guard"
)]

use vnotch_core::glass::{
    BackdropOptics, BackdropSampleRect, DynamicFresnelInput, DynamicFresnelStep, FrameSubmitQuery,
    GlassInteractionState, GlassMapOpticsExt, GlassMapParams, HorizontalBlurRegion,
    RefractGatherConfig, RefractionLutParams, SamplingMarginParams, VerticalBlurRegion,
    analyze_backdrop_samples, box_blur_horizontal, box_blur_horizontal_parallel,
    build_refraction_lut, build_refraction_rows_parallel_with_ext, build_refraction_rows_with_ext,
    clamp_capture_origin, compute_capture_interval_ms, compute_cpu_rim_opacities,
    compute_rim_width, compute_sampling_margin, compute_squircle_lut, edge_bend_gain,
    frame_fingerprint_fnv1a, gaussian_box_radii, generate_micro_grain_pbgra32,
    refraction_amplitude, sample_backdrop_optics, should_submit_frame, step_dynamic_fresnel,
};

use super::pods::{
    VnBackdropAnalyzeSamplesReq, VnBackdropSampleOpticsReq, VnCpuRimOpacitiesReq,
    VnCpuRimOpacitiesV2, VnDynamicFresnelStepReq, VnDynamicFresnelStepV2,
    VnGlassBackdropOpticsOutV2, VnGlassBlurFrameReq, VnGlassBoxBlurReq, VnGlassClampOriginReq,
    VnGlassFrameCheckReq, VnGlassFrameHistoryState, VnGlassGaussianRadiiReq, VnGlassHash128,
    VnGlassInteractionStateV2, VnGlassMapParamsV2, VnGlassMapRequestV4, VnGlassRefractRenderReq,
    VnGlassRefractionAmpReq, VnGlassRefractionLutReq, VnGlassSamplingMarginReq,
    VnGlassSubmitFrameReq,
};
use crate::abi::{VnStatus, ffi_guard};
use crate::exports::m07::ensure_disjoint_slices;
use crate::simd::glass::{
    box_blur_vertical_fast, box_blur_vertical_parallel_fast, frame_hash_128_fast,
    refract_gather_fast, refract_gather_parallel_fast,
};
use crate::sys::m12::cadence_registry::{
    display_cadence_get_refresh_rate, read_system_transparency,
};

pub(crate) fn valid_ptr<T>(ptr: *const T) -> bool {
    !ptr.is_null() && ptr.is_aligned()
}

pub(crate) fn valid_mut_ptr<T>(ptr: *mut T) -> bool {
    !ptr.is_null() && ptr.is_aligned()
}

fn read_req<T: Copy>(ptr: *const T) -> Result<T, VnStatus> {
    if !valid_ptr(ptr) {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: checked non-null and aligned for `T`.
    Ok(unsafe { ptr.read() })
}

fn write_mut<T>(ptr: *mut T, value: T) -> Result<(), VnStatus> {
    if !valid_mut_ptr(ptr) {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: checked non-null and aligned for `T`.
    unsafe { ptr.write(value) };
    Ok(())
}

pub(crate) fn map_core_err(err: &vnotch_core::VnCoreError) -> VnStatus {
    match err {
        vnotch_core::VnCoreError::BufferTooSmall { .. } => VnStatus::BufferTooSmall,
        _ => VnStatus::InvalidArg,
    }
}

pub(crate) const fn optics_to_v2(o: BackdropOptics) -> VnGlassBackdropOpticsOutV2 {
    VnGlassBackdropOpticsOutV2 {
        light_x: o.light_x,
        light_y: o.light_y,
        contrast: o.contrast,
        outside_rgb: o.outside_rgb,
        red: o.red,
        green: o.green,
        blue: o.blue,
        reserved: 0,
    }
}

pub(crate) const fn fresnel_step_to_v2(s: DynamicFresnelStep) -> VnDynamicFresnelStepV2 {
    VnDynamicFresnelStepV2 {
        fresnel_x: s.fresnel_x,
        fresnel_y: s.fresnel_y,
        fresnel_contrast: s.fresnel_contrast,
        origin_x: s.origin_x,
        origin_y: s.origin_y,
        radius_x: s.radius_x,
        radius_y: s.radius_y,
        bloom_opacity: s.bloom_opacity,
        fresnel_opacity: s.fresnel_opacity,
        inner_fresnel_opacity: s.inner_fresnel_opacity,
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
        reserved: [0; 6],
    }
}

const fn map_params_from_v2(p: &VnGlassMapParamsV2) -> GlassMapParams {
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

const fn interaction_from_v2(s: VnGlassInteractionStateV2) -> GlassInteractionState {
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

const fn interaction_to_v2(s: &GlassInteractionState) -> VnGlassInteractionStateV2 {
    VnGlassInteractionStateV2 {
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

pub(crate) fn compute_squircle_lut_inner(
    power: f64,
    segments: i32,
    out_pow_cos: *mut f64,
    out_pow_sin: *mut f64,
) -> Result<(), VnStatus> {
    if !valid_mut_ptr(out_pow_cos) || !valid_mut_ptr(out_pow_sin) || segments <= 1 {
        return Err(VnStatus::InvalidArg);
    }
    let len = usize::try_from(segments).unwrap_or(0);
    let bytes = len
        .checked_mul(core::mem::size_of::<f64>())
        .ok_or(VnStatus::InvalidArg)?;
    ensure_disjoint_slices(out_pow_cos.addr(), bytes, out_pow_sin.addr(), bytes)?;
    // SAFETY: caller provides `segments` writable aligned `f64` elements in both output buffers.
    let (cos_out, sin_out) = unsafe {
        (
            core::slice::from_raw_parts_mut(out_pow_cos, len),
            core::slice::from_raw_parts_mut(out_pow_sin, len),
        )
    };
    compute_squircle_lut(power, segments, cos_out, sin_out).map_err(|ref e| map_core_err(e))
}

pub(crate) fn build_refraction_lut_inner(
    params: RefractionLutParams,
    out_lut: *mut f64,
    lut_len: i32,
) -> Result<(), VnStatus> {
    if !valid_mut_ptr(out_lut) || lut_len <= 1 {
        return Err(VnStatus::InvalidArg);
    }
    let len = usize::try_from(lut_len).unwrap_or(0);
    // SAFETY: caller provides `lut_len` writable aligned `f64` elements.
    let lut = unsafe { core::slice::from_raw_parts_mut(out_lut, len) };
    build_refraction_lut(params, lut).map_err(|ref e| map_core_err(e))
}

pub(crate) fn build_refraction_rows_inner(
    params: &GlassMapParams,
    (lut, lut_len): (*const f64, i32),
    y_range: Option<(i32, i32)>,
    out_map: *mut i32,
) -> Result<(), VnStatus> {
    build_refraction_rows_inner_ext(
        (params, GlassMapOpticsExt::default()),
        (lut, lut_len),
        y_range,
        out_map,
    )
}

fn check_refraction_disjoint(
    params: &GlassMapParams,
    (lut, lut_u): (*const f64, usize),
    out_map: *mut i32,
) -> Result<usize, VnStatus> {
    let map_ints = params
        .out_w
        .checked_mul(params.out_h)
        .and_then(|n| usize::try_from(n).ok())
        .and_then(|n| n.checked_mul(6))
        .ok_or(VnStatus::InvalidArg)?;
    let lut_bytes = lut_u
        .checked_mul(core::mem::size_of::<f64>())
        .ok_or(VnStatus::InvalidArg)?;
    let map_bytes = map_ints
        .checked_mul(core::mem::size_of::<i32>())
        .ok_or(VnStatus::InvalidArg)?;
    ensure_disjoint_slices(lut.addr(), lut_bytes, out_map.addr(), map_bytes)?;
    Ok(map_ints)
}

pub(crate) fn build_refraction_rows_inner_ext(
    (params, ext): (&GlassMapParams, GlassMapOpticsExt),
    (lut, lut_len): (*const f64, i32),
    y_range: Option<(i32, i32)>,
    out_map: *mut i32,
) -> Result<(), VnStatus> {
    let lut_u = usize::try_from(lut_len).map_err(|_| VnStatus::InvalidArg)?;
    if !valid_ptr(lut) || !valid_mut_ptr(out_map) || lut_u <= 1 {
        return Err(VnStatus::InvalidArg);
    }
    if params.out_w <= 0 || params.out_h <= 0 || params.src_w <= 0 || params.src_h <= 0 {
        return Err(VnStatus::InvalidArg);
    }
    let map_ints = check_refraction_disjoint(params, (lut, lut_u), out_map)?;
    // SAFETY: `lut` holds `lut_u` floats and `out_map` holds `out_w * out_h * 6` ints.
    let (lut_s, map_s) = unsafe {
        (
            core::slice::from_raw_parts(lut, lut_u),
            core::slice::from_raw_parts_mut(out_map, map_ints),
        )
    };
    match y_range {
        Some(r) => build_refraction_rows_with_ext((params, ext), lut_s, r, map_s),
        None => crate::sys::runtime::with_glass_pool(|| {
            build_refraction_rows_parallel_with_ext(params, ext, lut_s, map_s)
        }),
    }
    .map_err(|ref e| map_core_err(e))
}

fn max_refract_src_bytes(cells: &[i32], stride: i32) -> Option<usize> {
    let mut max_end = 0usize;
    let stride_u = usize::try_from(stride).ok()?;
    for chunk in cells.as_chunks::<6>().0 {
        let mut touch = |idx: i32, aux: i32| -> Option<()> {
            let base = usize::try_from(idx).ok()?;
            let sx = if (aux & 1) != 0 { 4 } else { 0 };
            let sy = if (aux & 2) != 0 { stride_u } else { 0 };
            let end = base.checked_add(sx)?.checked_add(sy)?.checked_add(4)?;
            max_end = max_end.max(end);
            Some(())
        };
        touch(chunk[0], chunk[1])?;
        if chunk[0] == chunk[2]
            && chunk[0] == chunk[4]
            && chunk[1] == chunk[3]
            && chunk[1] == chunk[5]
        {
            continue;
        }
        touch(chunk[2], chunk[3])?;
        if chunk[4] != -1 {
            touch(chunk[4], chunk[5])?;
        }
    }
    Some(max_end)
}

pub(crate) fn refract_gather_inner(
    (src, dst, refract_map): (*const u8, *mut u8, *const i32),
    cfg: RefractGatherConfig,
    parallel: bool,
) -> Result<(), VnStatus> {
    let (Ok(start_u), Ok(end_u)) = (
        usize::try_from(cfg.start_pixel),
        usize::try_from(cfg.end_pixel),
    ) else {
        return Err(VnStatus::InvalidArg);
    };
    if src.is_null()
        || dst.is_null()
        || !valid_ptr(refract_map)
        || cfg.src_stride <= 0
        || end_u < start_u
    {
        return Err(VnStatus::InvalidArg);
    }
    if start_u == end_u {
        return Ok(());
    }
    let map_len = end_u.checked_mul(6).ok_or(VnStatus::InvalidArg)?;
    let map_bytes = map_len.checked_mul(4).ok_or(VnStatus::InvalidArg)?;
    let dst_bytes = end_u.checked_mul(4).ok_or(VnStatus::InvalidArg)?;
    ensure_disjoint_slices(refract_map.addr(), map_bytes, dst.addr(), dst_bytes)?;
    // SAFETY: `refract_map` is aligned/disjoint from `dst` and holds `map_len` `i32`s.
    let map_s = unsafe { core::slice::from_raw_parts(refract_map, map_len) };
    dispatch_refract_gather(
        (src, dst, dst_bytes),
        (map_s, start_u, map_len),
        cfg,
        parallel,
    )
}

fn dispatch_refract_gather(
    (src, dst, dst_bytes): (*const u8, *mut u8, usize),
    (map_s, start_u, map_len): (&[i32], usize, usize),
    cfg: RefractGatherConfig,
    parallel: bool,
) -> Result<(), VnStatus> {
    let src_bytes = max_refract_src_bytes(&map_s[start_u * 6..map_len], cfg.src_stride)
        .ok_or(VnStatus::InvalidArg)?;
    ensure_disjoint_slices(src.addr(), src_bytes, dst.addr(), dst_bytes)?;
    // SAFETY: `src` (`src_bytes`) and `dst` (`dst_bytes`) are verified disjoint and readable/writable.
    let (src_s, dst_s) = unsafe {
        (
            core::slice::from_raw_parts(src, src_bytes),
            core::slice::from_raw_parts_mut(dst, dst_bytes),
        )
    };
    if parallel {
        refract_gather_parallel_fast(src_s, dst_s, map_s, cfg)
    } else {
        refract_gather_fast(src_s, dst_s, map_s, cfg)
    }
    .map_err(|ref e| map_core_err(e))
}

pub(crate) fn box_blur_horizontal_inner(
    src: *const u8,
    dst: *mut u8,
    reg: HorizontalBlurRegion,
    parallel: bool,
) -> Result<(), VnStatus> {
    let (Ok(wu), Ok(y1_u)) = (usize::try_from(reg.w), usize::try_from(reg.y1)) else {
        return Err(VnStatus::InvalidArg);
    };
    if src.is_null()
        || dst.is_null()
        || wu == 0
        || !(0..=(1 << 20)).contains(&reg.radius)
        || reg.y0 < 0
        || reg.y1 < reg.y0
    {
        return Err(VnStatus::InvalidArg);
    }
    if reg.y0 == reg.y1 {
        return Ok(());
    }
    let bytes = y1_u
        .checked_mul(wu)
        .and_then(|n| n.checked_mul(4))
        .ok_or(VnStatus::InvalidArg)?;
    ensure_disjoint_slices(src.addr(), bytes, dst.addr(), bytes)?;
    // SAFETY: `y1 * w * 4` bytes are disjoint and readable in `src` / writable in `dst`.
    let (src_s, dst_s) = unsafe {
        (
            core::slice::from_raw_parts(src, bytes),
            core::slice::from_raw_parts_mut(dst, bytes),
        )
    };
    if parallel {
        crate::sys::runtime::with_glass_pool(|| box_blur_horizontal_parallel(src_s, dst_s, reg))
    } else {
        box_blur_horizontal(src_s, dst_s, reg)
    }
    .map_err(|ref e| map_core_err(e))
}

pub(crate) fn box_blur_vertical_inner(
    src: *const u8,
    dst: *mut u8,
    reg: VerticalBlurRegion,
    parallel: bool,
) -> Result<(), VnStatus> {
    let (Ok(wu), Ok(hu)) = (usize::try_from(reg.w), usize::try_from(reg.h)) else {
        return Err(VnStatus::InvalidArg);
    };
    if src.is_null()
        || dst.is_null()
        || wu == 0
        || hu == 0
        || !(0..=(1 << 20)).contains(&reg.radius)
        || reg.x0 < 0
        || reg.x1 < reg.x0
        || reg.x1 > reg.w
    {
        return Err(VnStatus::InvalidArg);
    }
    if reg.x0 == reg.x1 {
        return Ok(());
    }
    let bytes = wu
        .checked_mul(hu)
        .and_then(|n| n.checked_mul(4))
        .ok_or(VnStatus::InvalidArg)?;
    ensure_disjoint_slices(src.addr(), bytes, dst.addr(), bytes)?;
    // SAFETY: `w * h * 4` bytes are disjoint and readable in `src` / writable in `dst`.
    let (src_s, dst_s) = unsafe {
        (
            core::slice::from_raw_parts(src, bytes),
            core::slice::from_raw_parts_mut(dst, bytes),
        )
    };
    if parallel {
        box_blur_vertical_parallel_fast(src_s, dst_s, reg)
    } else {
        box_blur_vertical_fast(src_s, dst_s, reg)
    }
    .map_err(|ref e| map_core_err(e))
}

pub(crate) fn frame_hash_128_inner(data: *const u8, length: i32) -> Result<(u64, u64), VnStatus> {
    let len_u = usize::try_from(length).map_err(|_| VnStatus::InvalidArg)?;
    if len_u > 0 && data.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    let slice = if len_u == 0 {
        &[]
    } else {
        // SAFETY: caller guarantees `data` has `length` readable bytes.
        unsafe { core::slice::from_raw_parts(data, len_u) }
    };
    Ok(frame_hash_128_fast(slice))
}

pub(crate) fn frame_fingerprint_inner(
    pixels: *const u8,
    width: i32,
    height: i32,
) -> Result<u64, VnStatus> {
    if pixels.is_null() || width <= 0 || height <= 0 {
        return Ok(0);
    }
    let bytes = usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
        .and_then(|n| n.checked_mul(4))
        .ok_or(VnStatus::InvalidArg)?;
    // SAFETY: caller guarantees `pixels` covers `width * height * 4` bytes.
    let slice = unsafe { core::slice::from_raw_parts(pixels, bytes) };
    frame_fingerprint_fnv1a(slice, width, height).map_err(|_| VnStatus::InvalidArg)
}

pub(crate) fn sample_backdrop_optics_inner(
    dib_bits: *const u8,
    rect: BackdropSampleRect,
) -> Result<BackdropOptics, VnStatus> {
    let (Ok(wu), Ok(hu)) = (usize::try_from(rect.src_w), usize::try_from(rect.src_h)) else {
        return Err(VnStatus::InvalidArg);
    };
    if dib_bits.is_null() || wu == 0 || hu == 0 || rect.sample_w <= 0 || rect.sample_h <= 0 {
        return Err(VnStatus::InvalidArg);
    }
    let bytes = wu
        .checked_mul(hu)
        .and_then(|n| n.checked_mul(4))
        .filter(|&b| i32::try_from(b).is_ok())
        .ok_or(VnStatus::InvalidArg)?;
    // SAFETY: `dib_bits` holds `src_w * src_h * 4` readable bytes.
    let dib = unsafe { core::slice::from_raw_parts(dib_bits, bytes) };
    sample_backdrop_optics(dib, rect).map_err(|_| VnStatus::InvalidArg)
}

pub(crate) fn gaussian_box_radii_inner(
    req: VnGlassGaussianRadiiReq,
    out_radii: *mut i32,
    out_written: *mut i32,
) -> Result<(), VnStatus> {
    let cap_u = usize::try_from(req.radii_cap).map_err(|_| VnStatus::InvalidArg)?;
    if !valid_mut_ptr(out_radii) || !valid_mut_ptr(out_written) || cap_u == 0 {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `out_radii` holds `radii_cap` writable elements.
    let radii = unsafe { core::slice::from_raw_parts_mut(out_radii, cap_u) };
    match gaussian_box_radii(req.sigma, req.passes, radii) {
        Ok(written) => write_mut(out_written, i32::try_from(written).unwrap_or(0)),
        Err(vnotch_core::VnCoreError::BufferTooSmall { .. }) => {
            let _ = write_mut(out_written, 0);
            Err(VnStatus::BufferTooSmall)
        }
        Err(_) => Err(VnStatus::InvalidArg),
    }
}

/// Full-frame `rayon` + AVX2 box blur (`vn_glass_box_blur_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_box_blur_v2(
    req: *const VnGlassBoxBlurReq,
    src: *const u8,
    dst: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        match r.direction {
            0 => box_blur_horizontal_inner(
                src,
                dst,
                HorizontalBlurRegion {
                    w: r.width,
                    radius: r.radius,
                    y0: 0,
                    y1: r.height,
                },
                true,
            ),
            1 => box_blur_vertical_inner(
                src,
                dst,
                VerticalBlurRegion {
                    w: r.width,
                    h: r.height,
                    radius: r.radius,
                    x0: 0,
                    x1: r.width,
                },
                true,
            ),
            _ => Err(VnStatus::InvalidArg),
        }
    })
}

/// Runs the capture blur passes using the caller's reusable BGRA buffers.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_blur_frame_v3(
    req: *const VnGlassBlurFrameReq,
    src: *const u8,
    dst: *mut u8,
    scratch: *mut u8,
) -> i32 {
    use crate::exports::m07::read_slice_strict;

    ffi_guard(|| {
        let r = read_req(req)?;
        let bytes = validate_blur_frame_buffers(&r, src, dst, scratch)?;
        let mut input = src;
        let max_radius = (r.width.min(r.height) / 2).max(1);
        for &requested in read_slice_strict(r.radii, r.passes)? {
            let radius = requested.clamp(0, max_radius);
            if radius == 0 {
                continue;
            }
            blur_capture_pass((input, scratch, dst), [r.width, r.height], radius)?;
            input = dst;
        }
        if input == src {
            // SAFETY: The caller supplies full frames, checked disjoint above.
            unsafe { core::ptr::copy_nonoverlapping(src, dst, bytes) };
        }
        Ok(())
    })
}

fn validate_blur_frame_buffers(
    req: &VnGlassBlurFrameReq,
    src: *const u8,
    dst: *mut u8,
    scratch: *mut u8,
) -> Result<usize, VnStatus> {
    use crate::exports::m07::{check_slice_ro, ensure_all_disjoint};

    if req.reserved != 0 {
        return Err(VnStatus::InvalidArg);
    }
    if req.width <= 0 || req.height <= 0 || src.is_null() || dst.is_null() || scratch.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    let bytes = req
        .width
        .checked_mul(req.height)
        .and_then(|n| n.checked_mul(4))
        .and_then(|count| usize::try_from(count).ok())
        .ok_or(VnStatus::InvalidArg)?;
    ensure_all_disjoint(&[
        (src.addr(), bytes),
        (dst.addr(), bytes),
        (scratch.addr(), bytes),
        (req.radii.addr(), check_slice_ro(req.radii, req.passes)?),
    ])?;
    Ok(bytes)
}

fn blur_capture_pass(
    buffers: (*const u8, *mut u8, *mut u8),
    dims: [i32; 2],
    radius: i32,
) -> Result<(), VnStatus> {
    let (input, scratch, dst) = buffers;
    let [w, h] = dims;
    let horizontal = HorizontalBlurRegion {
        w,
        radius,
        y0: 0,
        y1: h,
    };
    let vertical = VerticalBlurRegion {
        w,
        h,
        radius,
        x0: 0,
        x1: w,
    };
    box_blur_horizontal_inner(input, scratch, horizontal, true)?;
    box_blur_vertical_inner(scratch, dst, vertical, true)
}

/// Full-frame `rayon` refraction map builder (`vn_glass_build_refraction_map_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_build_refraction_map_v2(
    params: *const VnGlassMapParamsV2,
    lut: *const f64,
    lut_len: i32,
    out_map: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let p = map_params_from_v2(&read_req(params)?);
        build_refraction_rows_inner(&p, (lut, lut_len), None, out_map)
    })
}

/// Full-frame `rayon` refraction map builder with extended optics (`vn_glass_build_refraction_map_v4`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_build_refraction_map_v4(
    req: *const VnGlassMapRequestV4,
    lut: *const f64,
    lut_len: i32,
    out_map: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        if r.reserved != [0; 7] {
            return Err(VnStatus::InvalidArg);
        }
        let p = map_params_from_v2(&r.params);
        let ext = GlassMapOpticsExt {
            power_factor: r.power_factor,
            anchor_top_center_distortion: r.anchor_top_center != 0,
        };
        build_refraction_rows_inner_ext((&p, ext), (lut, lut_len), None, out_map)
    })
}

/// Full-frame `rayon` + AVX2 refraction pixel gather (`vn_glass_refract_render_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_refract_render_v2(
    req: *const VnGlassRefractRenderReq,
    src: *const u8,
    dst: *mut u8,
    refract_map: *const i32,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        let cfg = RefractGatherConfig {
            src_stride: r.src_stride,
            start_pixel: 0,
            end_pixel: r.pixel_count,
            adjust_color: r.adjust_color != 0,
            sat_factor: r.sat_factor,
            bright_add: r.bright_add,
        };
        refract_gather_inner((src, dst, refract_map), cfg, true)
    })
}

/// Computes Gaussian box-blur radii (`vn_glass_gaussian_box_radii_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_gaussian_box_radii_v2(
    req: *const VnGlassGaussianRadiiReq,
    out_radii: *mut i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| gaussian_box_radii_inner(read_req(req)?, out_radii, out_written))
}

/// Computes squircle cosine/sine LUTs (`vn_glass_compute_squircle_lut_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_compute_squircle_lut_v2(
    power: f64,
    segments: i32,
    out_pow_cos: *mut f64,
    out_pow_sin: *mut f64,
) -> i32 {
    ffi_guard(|| compute_squircle_lut_inner(power, segments, out_pow_cos, out_pow_sin))
}

/// Computes polynomial refraction LUT (`vn_glass_build_refraction_lut_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_build_refraction_lut_v2(
    req: *const VnGlassRefractionLutReq,
    out_lut: *mut f64,
    lut_len: i32,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        let params = RefractionLutParams {
            f_power: r.f_power,
            refraction_a: r.refraction_a,
            refraction_b: r.refraction_b,
            refraction_c: r.refraction_c,
            refraction_d: r.refraction_d,
        };
        build_refraction_lut_inner(params, out_lut, lut_len)
    })
}

/// Computes 64-bit FNV-1a sampled frame fingerprint (`vn_glass_frame_fingerprint_compute_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_frame_fingerprint_compute_v2(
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
        write_mut(out_hash, h)
    })
}

/// Computes 128-bit AVX2-accelerated frame hash (`vn_glass_frame_hash_128_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_frame_hash_128_v2(
    data: *const u8,
    length: i32,
    out_hash: *mut VnGlassHash128,
) -> i32 {
    ffi_guard(|| {
        if !valid_mut_ptr(out_hash) {
            return Err(VnStatus::InvalidArg);
        }
        let (lo, hi) = frame_hash_128_inner(data, length)?;
        write_mut(out_hash, VnGlassHash128 { lo, hi })
    })
}

/// Checks whether a frame cadence interval has elapsed (`vn_glass_should_submit_frame_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_should_submit_frame_v2(
    req: *const VnGlassSubmitFrameReq,
    out_should_submit: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_should_submit.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let r = read_req(req)?;
        let submit = should_submit_frame(FrameSubmitQuery {
            now_ticks: r.now_ticks,
            last_submit_ticks: r.last_submit_ticks,
            stopwatch_freq: r.stopwatch_freq,
            active_interval_ms: r.active_interval_ms,
            force_present: r.force_present != 0,
        });
        write_mut(out_should_submit, u8::from(submit))
    })
}

/// Samples dominant backdrop optics from BGRA DIB memory (`vn_glass_sample_backdrop_optics_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_sample_backdrop_optics_v2(
    dib_bits: *const u8,
    req: *const VnBackdropSampleOpticsReq,
    out_optics: *mut VnGlassBackdropOpticsOutV2,
) -> i32 {
    ffi_guard(|| {
        if !valid_mut_ptr(out_optics) {
            return Err(VnStatus::InvalidArg);
        }
        let r = read_req(req)?;
        let optics = sample_backdrop_optics_inner(
            dib_bits,
            BackdropSampleRect {
                src_w: r.src_w,
                src_h: r.src_h,
                sample_x: r.sample_x,
                sample_y: r.sample_y,
                sample_w: r.sample_w,
                sample_h: r.sample_h,
            },
        )?;
        write_mut(out_optics, optics_to_v2(optics))
    })
}

/// Analyzes pre-sampled backdrop RGB grid (`vn_glass_analyze_backdrop_samples_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_analyze_backdrop_samples_v2(
    rgb_samples: *const i32,
    req: *const VnBackdropAnalyzeSamplesReq,
    out_optics: *mut VnGlassBackdropOpticsOutV2,
) -> i32 {
    ffi_guard(|| {
        if !valid_mut_ptr(out_optics) {
            return Err(VnStatus::InvalidArg);
        }
        let r = read_req(req)?;
        let len_u = usize::try_from(r.sample_len).map_err(|_| VnStatus::InvalidArg)?;
        if len_u > 0 && !valid_ptr(rgb_samples) {
            return Err(VnStatus::InvalidArg);
        }
        let samples = if len_u == 0 {
            &[]
        } else {
            // SAFETY: caller guarantees `rgb_samples` holds `sample_len` aligned `i32`s.
            unsafe { core::slice::from_raw_parts(rgb_samples, len_u) }
        };
        let optics = analyze_backdrop_samples(samples, r.columns, r.rows);
        write_mut(out_optics, optics_to_v2(optics))
    })
}

/// Computes CPU rim highlight opacities (`vn_glass_binder_compute_cpu_rim_opacities_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_binder_compute_cpu_rim_opacities_v2(
    req: *const VnCpuRimOpacitiesReq,
    out_opacities: *mut VnCpuRimOpacitiesV2,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        let c = compute_cpu_rim_opacities(r.edge_highlight, r.specular, r.fresnel, r.chroma);
        let pod = VnCpuRimOpacitiesV2 {
            active_fresnel: c.active_fresnel,
            rim: c.rim,
            depth_rim: c.depth_rim,
            fresnel_bloom: c.fresnel_bloom,
            fresnel: c.fresnel,
            inner_fresnel: c.inner_fresnel,
            specular: c.specular,
            cool_rim: c.cool_rim,
            warm_rim: c.warm_rim,
        };
        write_mut(out_opacities, pod)
    })
}

/// Reads Windows DWM transparency registry toggle (`vn_glass_binder_read_system_transparency_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_binder_read_system_transparency_v2(out_enabled: *mut u8) -> i32 {
    ffi_guard(|| write_mut(out_enabled, u8::from(read_system_transparency())))
}

/// Steps animated dynamic Fresnel highlight state (`vn_glass_binder_step_dynamic_fresnel_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_binder_step_dynamic_fresnel_v2(
    req: *const VnDynamicFresnelStepReq,
    out_step: *mut VnDynamicFresnelStepV2,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        let input = DynamicFresnelInput {
            now_ticks: r.now_ticks,
            last_ticks: r.last_ticks,
            active_fresnel_level: r.active_fresnel_level,
            light_x: r.light_x,
            light_y: r.light_y,
            contrast: r.contrast,
            optic_rgb: [r.optic_r, r.optic_g, r.optic_b],
            cur_x: r.cur_x,
            cur_y: r.cur_y,
            cur_contrast: r.cur_contrast,
            cur_tint_rgb: [r.cur_tint_r, r.cur_tint_g, r.cur_tint_b],
        };
        write_mut(out_step, fresnel_step_to_v2(step_dynamic_fresnel(input)))
    })
}

/// Queries active monitor refresh rate (`vn_glass_display_cadence_get_refresh_rate_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_display_cadence_get_refresh_rate_v2(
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
        write_mut(out_has_value, has)?;
        write_mut(out_hz, hz)
    })
}

/// Computes target capture cadence interval in milliseconds (`vn_glass_compute_capture_interval_ms_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_compute_capture_interval_ms_v2(
    configured_fps: i32,
    display_refresh_hz: i32,
    ultimate_gpu: u8,
    out_interval_ms: *mut f64,
) -> i32 {
    ffi_guard(|| {
        let ms = compute_capture_interval_ms(configured_fps, display_refresh_hz, ultimate_gpu != 0);
        write_mut(out_interval_ms, ms)
    })
}

/// Advances spring-damper pointer/light interaction state (`vn_liquid_glass_interaction_advance_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_liquid_glass_interaction_advance_v2(
    state: *mut VnGlassInteractionStateV2,
    delta_time: f64,
    out_is_settled: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if !valid_mut_ptr(state) || out_is_settled.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let mut s_core = interaction_from_v2(read_req(state)?);
        let settled = s_core.advance(delta_time);
        write_mut(state, interaction_to_v2(&s_core))?;
        write_mut(out_is_settled, u8::from(settled))
    })
}

/// Hashes BGRA8 frame via AVX2 and checks against last committed digest (`vn_glass_frame_history_step_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_frame_history_step_v2(
    state: *mut VnGlassFrameHistoryState,
    req: *const VnGlassFrameCheckReq,
    out_unchanged: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if !valid_mut_ptr(state) || out_unchanged.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let mut st = read_req(state)?;
        let r = read_req(req)?;
        let unchanged = step_frame_history(&mut st, r)?;
        write_mut(state, st)?;
        write_mut(out_unchanged, u8::from(unchanged))
    })
}

fn step_frame_history(
    st: &mut VnGlassFrameHistoryState,
    r: VnGlassFrameCheckReq,
) -> Result<bool, VnStatus> {
    if r.pixels.is_null() || r.width <= 0 || r.height <= 0 {
        st.has_checked_frame = 0;
        return Ok(false);
    }
    let needed = usize::try_from(r.width)
        .ok()
        .and_then(|w| {
            usize::try_from(r.height)
                .ok()
                .and_then(|h| w.checked_mul(h))
        })
        .and_then(|px| px.checked_mul(4))
        .ok_or(VnStatus::InvalidArg)?;
    // SAFETY: caller guarantees `r.pixels` covers `r.width * r.height * 4` readable bytes.
    let slice = unsafe { core::slice::from_raw_parts(r.pixels, needed) };
    let (lo, hi) = frame_hash_128_fast(slice);
    st.checked_lo = lo;
    st.checked_hi = hi;
    st.checked_width = r.width;
    st.checked_height = r.height;
    st.has_checked_frame = 1;
    Ok(st.has_frame != 0
        && r.width == st.width
        && r.height == st.height
        && lo == st.committed_lo
        && hi == st.committed_hi)
}

/// Promotes the most recent checked frame digest to committed (`vn_glass_frame_history_commit_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_frame_history_commit_v2(
    state: *mut VnGlassFrameHistoryState,
) -> i32 {
    ffi_guard(|| {
        let mut st = read_req(state)?;
        if st.has_checked_frame != 0 {
            st.committed_lo = st.checked_lo;
            st.committed_hi = st.checked_hi;
            st.width = st.checked_width;
            st.height = st.checked_height;
            st.has_frame = 1;
            st.has_checked_frame = 0;
            write_mut(state, st)?;
        }
        Ok(())
    })
}

/// Clears checked and committed frame history state (`vn_glass_frame_history_clear_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_frame_history_clear_v2(
    state: *mut VnGlassFrameHistoryState,
) -> i32 {
    ffi_guard(|| {
        let mut st = read_req(state)?;
        st.has_frame = 0;
        st.has_checked_frame = 0;
        write_mut(state, st)
    })
}

/// Clamps capture origin within virtual desktop bounds (`vn_glass_clamp_capture_origin_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_clamp_capture_origin_v2(
    req: *const VnGlassClampOriginReq,
    out_origin: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        let clamped = clamp_capture_origin(
            r.requested,
            r.capture_length,
            r.desktop_origin,
            r.desktop_length,
        );
        write_mut(out_origin, clamped)
    })
}

/// Computes optical rim width (`vn_glass_compute_rim_width_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_compute_rim_width_v2(
    normalized_radius: f64,
    output_scale: f64,
    min_half: f64,
    out_rim_width: *mut f64,
) -> i32 {
    ffi_guard(|| {
        write_mut(
            out_rim_width,
            compute_rim_width(normalized_radius, output_scale, min_half),
        )
    })
}

/// Computes refraction travel amplitude (`vn_glass_refraction_amplitude_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_refraction_amplitude_v2(
    req: *const VnGlassRefractionAmpReq,
    out_amp: *mut f64,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        write_mut(
            out_amp,
            refraction_amplitude(r.rim_width, r.refraction, r.bevel_mode, r.edge_bend),
        )
    })
}

/// Computes super-linear edge bend gain (`vn_glass_edge_bend_gain_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_edge_bend_gain_v2(edge_bend: f64, out_gain: *mut f64) -> i32 {
    ffi_guard(|| write_mut(out_gain, edge_bend_gain(edge_bend)))
}

/// Computes capture sampling margin in pixels (`vn_glass_compute_sampling_margin_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_compute_sampling_margin_v2(
    req: *const VnGlassSamplingMarginReq,
    out_margin: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        let margin = compute_sampling_margin(SamplingMarginParams {
            rim_width: r.rim_width,
            refraction: r.refraction,
            chroma: r.chroma,
            distortion: r.distortion,
            bevel_mode: r.bevel_mode,
            edge_bend: r.edge_bend,
        });
        write_mut(out_margin, margin)
    })
}

/// Fills a caller-owned `PBGRA32` tile buffer with deterministic triangular micro-grain (`vn_glass_generate_grain_pbgra32_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_glass_generate_grain_pbgra32_v2(
    out_pixels: *mut u32,
    pixel_count: u32,
    seed: u64,
) -> i32 {
    ffi_guard(|| {
        if pixel_count == 0 || !valid_mut_ptr(out_pixels) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_pixels` validated non-null and aligned for `u32`; caller owns `pixel_count` pixels.
        let dst = unsafe { core::slice::from_raw_parts_mut(out_pixels, pixel_count as usize) };
        generate_micro_grain_pbgra32(dst, seed);
        Ok(())
    })
}
