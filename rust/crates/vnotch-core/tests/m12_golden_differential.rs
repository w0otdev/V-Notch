//! Differential integration tests validating `vnotch-core::glass` against all 8 M12 golden datasets.
#![forbid(unsafe_code)]

use serde_json::Value;
use vnotch_core::glass::blur::VerticalBlurRegion;
use vnotch_core::glass::policy::SamplingMarginParams;
use vnotch_core::glass::{
    BackdropSampleRect, DynamicFresnelInput, FrameSubmitQuery, GlassFrameHistory,
    GlassInteractionState, GlassMapParams, HorizontalBlurRegion, RefractGatherConfig,
    RefractionLutParams, UploadDeltaRequest, analyze_backdrop_samples, box_blur_horizontal,
    box_blur_horizontal_parallel, box_blur_vertical, build_refraction_lut, build_refraction_rows,
    compute_capture_interval_ms, compute_cpu_rim_opacities, compute_squircle_lut,
    copy_changed_rows, frame_fingerprint_fnv1a, frame_hash_128, gaussian_box_radii, refract_gather,
    refract_gather_parallel, sample_backdrop_optics, score_d3d9_adapter, should_submit_frame,
    step_dynamic_fresnel,
};
use vnotch_core::settings::base64::decode_base64;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn jstr<'a>(val: &'a Value, key: &str) -> Result<&'a str, String> {
    val[key]
        .as_str()
        .ok_or_else(|| format!("missing string key '{key}'"))
}

fn jarr<'a>(val: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    val[key]
        .as_array()
        .ok_or_else(|| format!("missing array key '{key}'"))
}

fn jf64(val: &Value, key: &str) -> Result<f64, String> {
    val[key]
        .as_f64()
        .ok_or_else(|| format!("missing f64 key '{key}'"))
}

fn ji64(val: &Value, key: &str) -> Result<i64, String> {
    val[key]
        .as_i64()
        .ok_or_else(|| format!("missing i64 key '{key}'"))
}

fn ji32(val: &Value, key: &str) -> Result<i32, String> {
    ji64(val, key).and_then(|v| i32::try_from(v).map_err(|_| format!("out-of-range i32 '{key}'")))
}

fn ju32(val: &Value, key: &str) -> Result<u32, String> {
    val[key]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| format!("missing u32 key '{key}'"))
}

fn ju8(val: &Value, key: &str) -> Result<u8, String> {
    val[key]
        .as_u64()
        .and_then(|v| u8::try_from(v).ok())
        .ok_or_else(|| format!("missing u8 key '{key}'"))
}

fn assert_near(actual: f64, expected: f64, tol: f64, label: &str) {
    let diff = (actual - expected).abs();
    assert!(
        diff <= tol,
        "{label}: expected {expected}, got {actual} (diff {diff})"
    );
}

#[test]
fn golden_squircle_lut_cases() -> TestResult {
    let raw = include_str!("../../../../Tests/golden/m12-glass-gpu/squircle-lut-cases.json");
    let doc: Value = serde_json::from_str(raw)?;
    for item in jarr(&doc, "cases")? {
        let power = if item["power"].is_string() {
            f64::NAN
        } else {
            jf64(item, "power")?
        };
        let segments = ji32(item, "segments")?;
        let n = usize::try_from(segments)?;
        let mut pow_cos = vec![0.0; n];
        let mut pow_sin = vec![0.0; n];
        compute_squircle_lut(power, segments, &mut pow_cos, &mut pow_sin)?;

        let exp_cos = jarr(item, "powCos")?;
        let exp_sin = jarr(item, "powSin")?;
        assert_eq!(exp_cos.len(), n);
        assert_eq!(exp_sin.len(), n);
        for i in 0..n {
            assert_near(
                pow_cos[i],
                exp_cos[i].as_f64().ok_or("f64")?,
                1e-12,
                "powCos",
            );
            assert_near(
                pow_sin[i],
                exp_sin[i].as_f64().ok_or("f64")?,
                1e-12,
                "powSin",
            );
        }
    }
    Ok(())
}

fn parse_map_params(p_el: &Value) -> Result<GlassMapParams, Box<dyn std::error::Error>> {
    Ok(GlassMapParams {
        out_w: ji32(p_el, "outW")?,
        out_h: ji32(p_el, "outH")?,
        src_w: ji32(p_el, "srcW")?,
        src_h: ji32(p_el, "srcH")?,
        margin: ji32(p_el, "margin")?,
        notch_w: ji32(p_el, "notchW")?,
        notch_h: ji32(p_el, "notchH")?,
        notch_off_x: ji32(p_el, "notchOffX")?,
        notch_off_y: ji32(p_el, "notchOffY")?,
        capture_shift_x: ji32(p_el, "captureShiftX")?,
        capture_shift_y: ji32(p_el, "captureShiftY")?,
        out_scale: jf64(p_el, "outScale")?,
        top_corner_radius: jf64(p_el, "topR")?,
        bottom_corner_radius: jf64(p_el, "botR")?,
        edge_bend: jf64(p_el, "edgeBend")?,
        chromatic_aberration: jf64(p_el, "chroma")?,
        distortion: jf64(p_el, "distortion")?,
        f_power: jf64(p_el, "fPower")?,
        refraction_a: jf64(p_el, "a")?,
        refraction_b: jf64(p_el, "b")?,
        refraction_c: jf64(p_el, "c")?,
        refraction_d: jf64(p_el, "d")?,
        refraction: jf64(p_el, "refraction")?,
        z_radius: jf64(p_el, "zRadius")?,
        bevel_mode: ji32(p_el, "bevelMode")?,
    })
}

fn verify_refraction_lut_case(lut_case: &Value) -> TestResult {
    let lut_len = usize::try_from(ji32(lut_case, "lutLen")?)?;
    let mut actual_lut = vec![0.0; lut_len];
    let lut_params = RefractionLutParams {
        f_power: jf64(lut_case, "fPower")?,
        refraction_a: jf64(lut_case, "a")?,
        refraction_b: jf64(lut_case, "b")?,
        refraction_c: jf64(lut_case, "c")?,
        refraction_d: jf64(lut_case, "d")?,
    };
    build_refraction_lut(lut_params, &mut actual_lut)?;
    let expected_lut = jarr(lut_case, "lut")?;
    assert_eq!(expected_lut.len(), lut_len);
    for (i, exp) in expected_lut.iter().enumerate() {
        assert_near(actual_lut[i], exp.as_f64().ok_or("f64")?, 1e-12, "lut");
    }
    Ok(())
}

fn verify_refraction_row_case(row_case: &Value, src_buf: &[u8], src_stride: i32) -> TestResult {
    let p_el = &row_case["params"];
    let lut_len = usize::try_from(ji32(row_case, "lutLen")?)?;
    let params = parse_map_params(p_el)?;
    let mut lut = vec![0.0; lut_len];
    let lut_params = RefractionLutParams {
        f_power: params.f_power,
        refraction_a: params.refraction_a,
        refraction_b: params.refraction_b,
        refraction_c: params.refraction_c,
        refraction_d: params.refraction_d,
    };
    build_refraction_lut(lut_params, &mut lut)?;
    let px_count = usize::try_from(params.out_w * params.out_h)?;
    let mut map = vec![0i32; px_count * 6];
    build_refraction_rows(&params, &lut, (0, params.out_h), &mut map)?;
    let expected_map = jarr(row_case, "map")?;
    assert_eq!(expected_map.len(), map.len());
    for (i, exp) in expected_map.iter().enumerate() {
        assert_eq!(
            map[i],
            i32::try_from(exp.as_i64().ok_or("i64")?)?,
            "map mismatch at {i}"
        );
    }
    verify_gather_and_stripes(&params, &lut, (&map, src_buf, src_stride), (p_el, row_case))
}

#[allow(clippy::cast_possible_truncation, reason = "float32 golden test field")]
fn verify_gather_and_stripes(
    params: &GlassMapParams,
    lut: &[f64],
    buffers: (&[i32], &[u8], i32),
    json_pair: (&Value, &Value),
) -> TestResult {
    let (map, src_buf, src_stride) = buffers;
    let (p_el, row_case) = json_pair;
    let px_count = usize::try_from(params.out_w * params.out_h)?;
    let gather_cfg = RefractGatherConfig {
        src_stride,
        start_pixel: 0,
        end_pixel: i32::try_from(px_count)?,
        adjust_color: ju8(p_el, "adjustColor")? != 0,
        sat_factor: jf64(p_el, "satFactor")? as f32,
        bright_add: jf64(p_el, "brightAdd")? as f32,
    };
    let mut dst = vec![0u8; px_count * 4];
    refract_gather(src_buf, &mut dst, map, gather_cfg)?;
    let expected_dst = decode_base64(jstr(row_case, "outputBase64")?)?;
    assert_eq!(dst, expected_dst);
    let mut dst_par = vec![0u8; px_count * 4];
    refract_gather_parallel(src_buf, &mut dst_par, map, gather_cfg)?;
    assert_eq!(dst_par, expected_dst);
    let mut striped_map = vec![0i32; map.len()];
    build_refraction_rows(params, lut, (-5, params.out_h / 2), &mut striped_map)?;
    build_refraction_rows(
        params,
        lut,
        (params.out_h / 2, params.out_h + 10),
        &mut striped_map,
    )?;
    build_refraction_rows(params, lut, (params.out_h, 0), &mut striped_map)?;
    assert_eq!(striped_map, map);
    Ok(())
}

#[test]
fn golden_refraction_lut_rows_and_gather_cases() -> TestResult {
    let raw =
        include_str!("../../../../Tests/golden/m12-glass-gpu/refraction-lut-and-rows-cases.json");
    let doc: Value = serde_json::from_str(raw)?;
    for lut_case in jarr(&doc, "lutCases")? {
        verify_refraction_lut_case(lut_case)?;
    }
    let src_buf = decode_base64(jstr(&doc, "sourceBase64")?)?;
    let src_stride = ji32(&doc, "sourceWidth")? * 4;
    for row_case in jarr(&doc, "rowGatherCases")? {
        verify_refraction_row_case(row_case, &src_buf, src_stride)?;
    }
    Ok(())
}

fn verify_box_blur_case(item: &Value) -> TestResult {
    let (w, h, radius) = (ji32(item, "w")?, ji32(item, "h")?, ji32(item, "radius")?);
    let input = decode_base64(jstr(item, "inputBase64")?)?;
    let expected_horiz = decode_base64(jstr(item, "horizBase64")?)?;
    let expected_vert = decode_base64(jstr(item, "vertBase64")?)?;
    let mut actual_horiz = vec![0u8; input.len()];
    let mut actual_horiz_par = vec![0u8; input.len()];
    let mut actual_vert = vec![0u8; input.len()];
    let region = HorizontalBlurRegion {
        w,
        radius,
        y0: 0,
        y1: h,
    };
    box_blur_horizontal(&input, &mut actual_horiz, region)?;
    assert_eq!(actual_horiz, expected_horiz);
    box_blur_horizontal_parallel(&input, &mut actual_horiz_par, region)?;
    assert_eq!(actual_horiz_par, expected_horiz);
    let v_region = VerticalBlurRegion {
        w,
        h,
        radius,
        x0: 0,
        x1: w,
    };
    box_blur_vertical(&actual_horiz, &mut actual_vert, v_region)?;
    assert_eq!(actual_vert, expected_vert);
    Ok(())
}

#[test]
fn golden_box_blur_cases() -> TestResult {
    let raw = include_str!("../../../../Tests/golden/m12-glass-gpu/box-blur-cases.json");
    let doc: Value = serde_json::from_str(raw)?;
    for item in jarr(&doc, "cases")? {
        verify_box_blur_case(item)?;
    }
    Ok(())
}

fn verify_hash128_case(hc: &Value) -> TestResult {
    let len = usize::try_from(ji32(hc, "length")?)?;
    let mut data = decode_base64(jstr(hc, "dataBase64")?)?;
    assert_eq!(data.len(), len);
    let (lo, hi) = frame_hash_128(&data);
    assert_eq!(lo, jstr(hc, "lo")?.parse::<u64>()?);
    assert_eq!(hi, jstr(hc, "hi")?.parse::<u64>()?);
    if let Some(last) = data.last_mut() {
        *last ^= 1;
        let (d_lo, d_hi) = frame_hash_128(&data);
        assert_eq!(d_lo, jstr(hc, "deltaLastByteXor1Lo")?.parse::<u64>()?);
        assert_eq!(d_hi, jstr(hc, "deltaLastByteXor1Hi")?.parse::<u64>()?);
    }
    Ok(())
}

fn verify_fingerprint_case(fc: &Value) -> TestResult {
    let (w, h) = (ji32(fc, "width")?, ji32(fc, "height")?);
    let mut buf = vec![0u8; usize::try_from(w * h * 4)?];
    for (i, slot) in buf.iter_mut().enumerate() {
        *slot = u8::try_from((i * 31 + 17) & 0xFF)?;
    }
    assert_eq!(
        frame_fingerprint_fnv1a(&buf, w, h)?,
        jstr(fc, "hash")?.parse::<u64>()?
    );
    if !buf.is_empty() {
        buf[0] ^= 1;
        assert_eq!(
            frame_fingerprint_fnv1a(&buf, w, h)?,
            jstr(fc, "deltaFirstByteXor1Hash")?.parse::<u64>()?
        );
    }
    Ok(())
}

#[test]
fn golden_frame_hash_and_fingerprint_cases() -> TestResult {
    let raw = include_str!(
        "../../../../Tests/golden/m12-glass-gpu/frame-hash-and-fingerprint-cases.json"
    );
    let doc: Value = serde_json::from_str(raw)?;
    for hc in jarr(&doc, "hash128Cases")? {
        verify_hash128_case(hc)?;
    }
    for fc in jarr(&doc, "fingerprintCases")? {
        verify_fingerprint_case(fc)?;
    }
    let mut history = GlassFrameHistory::new();
    let frame = vec![42u8; 16 * 16 * 4];
    assert!(!history.is_unchanged(&frame, 16, 16)?);
    history.commit_checked_frame();
    assert!(history.is_unchanged(&frame, 16, 16)?);
    Ok(())
}

fn assert_optics_match(
    actual: &vnotch_core::glass::BackdropOptics,
    expected: &Value,
) -> TestResult {
    assert_eq!(actual.red, ju8(expected, "red")?);
    assert_eq!(actual.green, ju8(expected, "green")?);
    assert_eq!(actual.blue, ju8(expected, "blue")?);
    assert_near(actual.light_x, jf64(expected, "lightX")?, 1e-12, "lightX");
    assert_near(actual.light_y, jf64(expected, "lightY")?, 1e-12, "lightY");
    assert_near(
        actual.contrast,
        jf64(expected, "contrast")?,
        1e-12,
        "contrast",
    );
    assert_eq!(actual.outside_rgb, ji32(expected, "outsideRgb")?);
    Ok(())
}

fn verify_rim_and_fresnel_case(doc: &Value) -> TestResult {
    for rim in jarr(doc, "rimOpacities")? {
        let actual = compute_cpu_rim_opacities(
            jf64(rim, "edgeHighlight")?,
            jf64(rim, "specular")?,
            jf64(rim, "fresnel")?,
            jf64(rim, "chroma")?,
        );
        assert_near(
            actual.active_fresnel,
            jf64(rim, "activeFresnel")?,
            1e-12,
            "activeFresnel",
        );
        assert_near(actual.rim, jf64(rim, "rim")?, 1e-12, "rim");
        assert_near(actual.depth_rim, jf64(rim, "depthRim")?, 1e-12, "depthRim");
        assert_near(
            actual.fresnel_bloom,
            jf64(rim, "fresnelBloom")?,
            1e-12,
            "fresnelBloom",
        );
        assert_near(
            actual.fresnel,
            jf64(rim, "fresnelOut")?,
            1e-12,
            "fresnelOut",
        );
        assert_near(
            actual.inner_fresnel,
            jf64(rim, "innerFresnel")?,
            1e-12,
            "innerFresnel",
        );
        assert_near(
            actual.specular,
            jf64(rim, "specularOut")?,
            1e-12,
            "specularOut",
        );
        assert_near(actual.cool_rim, jf64(rim, "coolRim")?, 1e-12, "coolRim");
        assert_near(actual.warm_rim, jf64(rim, "warmRim")?, 1e-12, "warmRim");
    }
    for fres in jarr(doc, "dynamicFresnel")? {
        verify_dynamic_fresnel_case(fres)?;
    }
    Ok(())
}

fn verify_dynamic_fresnel_case(fres: &Value) -> TestResult {
    let inp = &fres["input"];
    let step = step_dynamic_fresnel(DynamicFresnelInput {
        now_ticks: ji64(inp, "now")?,
        last_ticks: ji64(inp, "last")?,
        active_fresnel_level: jf64(inp, "lvl")?,
        light_x: jf64(inp, "lx")?,
        light_y: jf64(inp, "ly")?,
        contrast: jf64(inp, "con")?,
        optic_rgb: [ju8(inp, "or")?, ju8(inp, "og")?, ju8(inp, "ob")?],
        cur_x: jf64(inp, "cx")?,
        cur_y: jf64(inp, "cy")?,
        cur_contrast: jf64(inp, "ccon")?,
        cur_tint_rgb: [ju8(inp, "ctr")?, ju8(inp, "ctg")?, ju8(inp, "ctb")?],
    });
    assert_near(step.fresnel_x, jf64(fres, "fresnelX")?, 1e-12, "fresnelX");
    assert_near(step.fresnel_y, jf64(fres, "fresnelY")?, 1e-12, "fresnelY");
    assert_near(
        step.fresnel_contrast,
        jf64(fres, "fresnelContrast")?,
        1e-12,
        "fresnelContrast",
    );
    assert_eq!(
        step.tint_rgb,
        [
            ju8(fres, "tintR")?,
            ju8(fres, "tintG")?,
            ju8(fres, "tintB")?
        ]
    );
    assert_eq!(
        step.bright_rgb,
        [
            ju8(fres, "brightR")?,
            ju8(fres, "brightG")?,
            ju8(fres, "brightB")?
        ]
    );
    assert_eq!(
        step.mid_rgb,
        [ju8(fres, "midR")?, ju8(fres, "midG")?, ju8(fres, "midB")?]
    );
    assert_eq!(step.inner_shadow_a, ju8(fres, "innerShadowA")?);
    assert_near(step.origin_x, jf64(fres, "originX")?, 1e-12, "originX");
    assert_near(step.origin_y, jf64(fres, "originY")?, 1e-12, "originY");
    assert_near(step.radius_x, jf64(fres, "radiusX")?, 1e-12, "radiusX");
    assert_near(step.radius_y, jf64(fres, "radiusY")?, 1e-12, "radiusY");
    assert_near(
        step.bloom_opacity,
        jf64(fres, "bloomOpacity")?,
        1e-12,
        "bloomOpacity",
    );
    assert_near(
        step.fresnel_opacity,
        jf64(fres, "fresnelOpacity")?,
        1e-12,
        "fresnelOpacity",
    );
    assert_near(
        step.inner_fresnel_opacity,
        jf64(fres, "innerFresnelOpacity")?,
        1e-12,
        "innerFresnelOpacity",
    );
    Ok(())
}

#[test]
fn golden_optical_sampling_and_binder_cases() -> TestResult {
    let raw = include_str!(
        "../../../../Tests/golden/m12-glass-gpu/optical-sampling-and-binder-cases.json"
    );
    let doc: Value = serde_json::from_str(raw)?;
    for sc in jarr(&doc, "analyzeSamples")? {
        let samples: Vec<i32> = jarr(sc, "samples")?
            .iter()
            .map(|v| i32::try_from(v.as_i64().unwrap_or(0)).unwrap_or(0))
            .collect();
        let optics = analyze_backdrop_samples(&samples, ji32(sc, "cols")?, ji32(sc, "rows")?);
        assert_optics_match(&optics, sc)?;
    }
    let dib_el = &doc["dibSampleOptics"];
    let (dib_w, dib_h) = (ji32(dib_el, "width")?, ji32(dib_el, "height")?);
    let dib = decode_base64(jstr(dib_el, "dibBase64")?)?;
    for key in ["belowOutside", "aboveFallback"] {
        let sub = &dib_el[key];
        let rect = BackdropSampleRect {
            src_w: dib_w,
            src_h: dib_h,
            sample_x: ji32(sub, "sx")?,
            sample_y: ji32(sub, "sy")?,
            sample_w: ji32(sub, "sw")?,
            sample_h: ji32(sub, "sh")?,
        };
        assert_optics_match(&sample_backdrop_optics(&dib, rect)?, sub)?;
    }
    verify_rim_and_fresnel_case(&doc)
}

#[test]
fn golden_upload_delta_cases() -> TestResult {
    let raw = include_str!("../../../../Tests/golden/m12-glass-gpu/upload-delta-cases.json");
    let doc: Value = serde_json::from_str(raw)?;
    for item in jarr(&doc, "cases")? {
        let req = UploadDeltaRequest {
            source_stride: ji32(item, "srcStride")?,
            destination_stride: ji32(item, "dstStride")?,
            row_bytes: ji32(item, "rowBytes")?,
            height: ji32(item, "height")?,
        };
        let src = decode_base64(jstr(item, "srcBase64")?)?;
        let mut dst = decode_base64(jstr(item, "dstBeforeBase64")?)?;
        let span = copy_changed_rows(&src, &mut dst, req)?;
        assert_eq!(span.top, ji32(item, "expectedTop")?);
        assert_eq!(span.bottom, ji32(item, "expectedBottom")?);
        assert_eq!(dst, decode_base64(jstr(item, "dstAfterBase64")?)?);
    }
    Ok(())
}

fn verify_radii_and_intervals(doc: &Value) -> TestResult {
    for rc_case in jarr(doc, "gaussianBoxRadii")? {
        let passes = ji32(rc_case, "passes")?;
        let mut radii = vec![0i32; usize::try_from(passes)?];
        let written = gaussian_box_radii(jf64(rc_case, "sigma")?, passes, &mut radii)?;
        assert_eq!(written, usize::try_from(ji32(rc_case, "written")?)?);
        for (i, exp) in jarr(rc_case, "radii")?.iter().enumerate() {
            assert_eq!(radii[i], i32::try_from(exp.as_i64().ok_or("i64")?)?);
        }
    }
    for ci in jarr(doc, "captureIntervals")? {
        let actual = compute_capture_interval_ms(
            ji32(ci, "configuredFps")?,
            ji32(ci, "displayHz")?,
            ju8(ci, "ultimateGpu")? != 0,
        );
        assert_near(actual, jf64(ci, "intervalMs")?, 1e-12, "intervalMs");
    }
    Ok(())
}

#[test]
fn golden_render_policy_and_cadence_cases() -> TestResult {
    let raw =
        include_str!("../../../../Tests/golden/m12-glass-gpu/render-policy-and-cadence-cases.json");
    let doc: Value = serde_json::from_str(raw)?;
    verify_radii_and_intervals(&doc)?;
    for si in jarr(&doc, "shouldSubmitFrame")? {
        let submit = should_submit_frame(FrameSubmitQuery {
            now_ticks: ji64(si, "now")?,
            last_submit_ticks: ji64(si, "last")?,
            stopwatch_freq: ji64(si, "freq")?,
            active_interval_ms: jf64(si, "intervalMs")?,
            force_present: ju8(si, "force")? != 0,
        });
        assert_eq!(u8::from(submit), ju8(si, "shouldSubmit")?);
    }
    for ai in jarr(&doc, "adapterScores")? {
        assert_eq!(
            score_d3d9_adapter(jstr(ai, "description")?, ju32(ai, "vendorId")?),
            ji64(ai, "score")?
        );
    }
    let margin = vnotch_core::glass::compute_sampling_margin(SamplingMarginParams {
        rim_width: 23.0,
        refraction: 1.0,
        chroma: 0.56,
        distortion: 0.32,
        bevel_mode: 0,
        edge_bend: 1.65,
    });
    assert!((12..=512).contains(&margin));
    Ok(())
}

fn assert_interaction_step(state: &GlassInteractionState, expected: &Value) -> TestResult {
    assert_near(state.x, jf64(expected, "x")?, 1e-12, "x");
    assert_near(state.y, jf64(expected, "y")?, 1e-12, "y");
    assert_near(state.active, jf64(expected, "active")?, 1e-12, "active");
    assert_near(state.press, jf64(expected, "press")?, 1e-12, "press");
    assert_near(state.light_x, jf64(expected, "lightX")?, 1e-12, "lightX");
    assert_near(state.light_y, jf64(expected, "lightY")?, 1e-12, "lightY");
    Ok(())
}

fn seed_interaction_state(target_x: f64, target_y: f64) -> GlassInteractionState {
    GlassInteractionState {
        target_x,
        target_y,
        x: 0.5,
        y: 0.5,
        active_target: 1.0,
        light_x: 0.5,
        light_y: -0.08,
        ..Default::default()
    }
}

#[test]
fn golden_interaction_state_cases() -> TestResult {
    let raw = include_str!("../../../../Tests/golden/m12-glass-gpu/interaction-state-cases.json");
    let doc: Value = serde_json::from_str(raw)?;
    let mut state = seed_interaction_state(0.9, 0.2);
    for hs in jarr(&doc, "hoverTrajectory60Hz")? {
        assert_eq!(u8::from(state.advance(1.0 / 60.0)), ju8(hs, "settled")?);
        assert_interaction_step(&state, hs)?;
    }
    state.press_target = 1.0;
    state.press = 0.7;
    for ps in jarr(&doc, "pressTrajectory144Hz")? {
        let _ = state.advance(1.0 / 144.0);
        assert_interaction_step(&state, ps)?;
    }
    let mut dt_state = seed_interaction_state(0.8, 0.3);
    let clamp = &doc["dtClamping"];
    assert_eq!(
        u8::from(dt_state.advance(-0.5)),
        ju8(&clamp["afterNegativeDt"], "settled")?
    );
    assert_near(
        dt_state.x,
        jf64(&clamp["afterNegativeDt"], "x")?,
        1e-12,
        "neg x",
    );
    let _ = dt_state.advance(5.0);
    assert_near(
        dt_state.x,
        jf64(&clamp["afterHugeDt"], "x")?,
        1e-12,
        "huge x",
    );
    assert_near(
        dt_state.y,
        jf64(&clamp["afterHugeDt"], "y")?,
        1e-12,
        "huge y",
    );
    assert_near(
        dt_state.active,
        jf64(&clamp["afterHugeDt"], "active")?,
        1e-12,
        "huge active",
    );
    Ok(())
}
