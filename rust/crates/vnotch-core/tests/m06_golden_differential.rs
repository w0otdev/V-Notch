//! Differential tests verifying bit-for-bit parity against all 6 M06 golden datasets.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    reason = "Integration test helpers verifying frozen golden dataset parity"
)]

use std::fs;
use std::path::PathBuf;

use serde::Deserialize;
use vnotch_core::imaging::artwork::{
    artwork_fingerprint_fnv1a, decide_smtc_thumbnail, detect_any_frame, detect_white_frame,
    has_placeholder_profile, icon_crop_bounds,
};
use vnotch_core::imaging::blur::{
    FastBlurParams, SubjectBlurParams, SubjectCompositeParams, brighten_bgra_in_place,
    composite_subject_layers, darken_pixels_in_place, fast_blur_bgra32, subject_blur_bgra32,
    window_reciprocal,
};
use vnotch_core::imaging::palette::{
    brighten_lyrics_in_place, compute_brightness_dim, ensure_contrast, ensure_text_on_dark_bg,
    extract_advanced_palette, get_adaptive_blur_opacity, get_clamped_crop_rect, get_contrast_ratio,
    get_relative_luminance, hsl_to_color, to_hsl,
};
use vnotch_core::imaging::smartcrop::{
    MODEL_PLANE_LEN, MODEL_TENSOR_LEN, compute_saliency_crop_rect, compute_saliency_subject_bounds,
    find_best_subject_bounds, get_best_object_crop_rect, get_group_person_crop_rect,
    get_portrait_crop_rect, get_single_person_crop_rect, parse_yolox_and_nms,
    partition_hybrid_candidates, preprocess_bgra32, select_portrait_face,
    select_single_prominent_person, translate_crop_detections, try_detect_text_crop_rect,
};
use vnotch_core::imaging::{CoreDetection, CoreRect, SmtcThumbnailInputs};

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
        .join("Tests")
        .join("golden")
        .join("m06-imaging-color")
}

fn i32_of(v: usize) -> i32 {
    i32::try_from(v).unwrap()
}

fn usize_of(v: i32) -> usize {
    usize::try_from(v).unwrap()
}

fn u8_mask(v: usize) -> u8 {
    u8::try_from(v & 0xFF).unwrap()
}

fn solid_bgra(w: usize, h: usize, stride: usize, bgra: [u8; 4]) -> Vec<u8> {
    let mut buf = vec![0u8; h * stride];
    for y in 0..h {
        for x in 0..w {
            let i = y * stride + x * 4;
            buf[i..i + 4].copy_from_slice(&bgra);
        }
    }
    buf
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ColorPaletteDataset {
    clamped_crop_rect: Vec<ClampedCropCase>,
    adaptive_blur_opacity: Vec<AdaptiveOpacityCase>,
    brightness_dim: Vec<BrightnessDimCase>,
    hsl_and_luminance: Vec<HslLuminanceCase>,
    palette_extraction: Vec<PaletteCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClampedCropCase {
    left: Option<f64>,
    top: f64,
    right: f64,
    bottom: f64,
    is_empty: bool,
    pixel_width: i32,
    pixel_height: i32,
    expected_x: i32,
    expected_y: i32,
    expected_w: i32,
    expected_h: i32,
    expected_valid: bool,
}

#[derive(Deserialize)]
struct AdaptiveOpacityCase {
    luminance: Option<f64>,
    boost: Option<f64>,
    expected: f64,
}

#[derive(Deserialize)]
struct BrightnessDimCase {
    b: u8,
    g: u8,
    r: u8,
    a: u8,
    pixels: i32,
    expected: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HslLuminanceCase {
    r: u8,
    g: u8,
    b: u8,
    expected_h: f64,
    expected_s: f64,
    expected_l: f64,
    expected_lum: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PaletteCase {
    pattern: String,
    width: usize,
    height: usize,
    stride: usize,
    top_rows: Option<usize>,
    bgra: [u8; 4],
    bgra2: Option<[u8; 4]>,
    expected_primary: [u8; 4],
    expected_secondary: Option<[u8; 4]>,
    expected_secondary_a: u8,
    expected_accent: Option<[u8; 4]>,
    expected_is_monotone: u8,
    expected_is_flat_bg: u8,
    expected_text: [u8; 4],
}

#[test]
fn color_and_palette_golden_parity() {
    let raw = fs::read_to_string(golden_dir().join("color-and-palette-cases.json")).unwrap();
    let ds: ColorPaletteDataset = serde_json::from_str(&raw).unwrap();
    verify_clamped_crop_and_opacity(&ds);
    verify_hsl_contrast_and_palette(&ds);
}

fn verify_clamped_crop_and_opacity(ds: &ColorPaletteDataset) {
    for c in &ds.clamped_crop_rect {
        let got = get_clamped_crop_rect(
            [c.left.unwrap_or(f64::NAN), c.top, c.right, c.bottom],
            c.is_empty,
            c.pixel_width,
            c.pixel_height,
        );
        assert_eq!(got.is_some(), c.expected_valid);
        let r = got.unwrap_or_default();
        assert_eq!(
            (r.x, r.y, r.width, r.height),
            (c.expected_x, c.expected_y, c.expected_w, c.expected_h)
        );
    }
    for c in &ds.adaptive_blur_opacity {
        let op =
            get_adaptive_blur_opacity(c.luminance.unwrap_or(f64::NAN), c.boost.unwrap_or(f64::NAN));
        assert!((op - c.expected).abs() < 1e-10);
    }
    for c in &ds.brightness_dim {
        let px = solid_bgra(
            usize_of(c.pixels),
            1,
            usize_of(c.pixels) * 4,
            [c.b, c.g, c.r, c.a],
        );
        assert!((compute_brightness_dim(&px, c.pixels) - c.expected).abs() < 1e-6);
    }
}

fn verify_hsl_contrast_and_palette(ds: &ColorPaletteDataset) {
    for c in &ds.hsl_and_luminance {
        let (h, s, l) = to_hsl([c.r, c.g, c.b]);
        assert!((h - c.expected_h).abs() < 1e-6);
        assert!((s - c.expected_s).abs() < 1e-6);
        assert!((l - c.expected_l).abs() < 1e-6);
        assert!((get_relative_luminance([c.r, c.g, c.b]) - c.expected_lum).abs() < 1e-8);
        let [rr, rg, rb] = hsl_to_color(h, s, l);
        assert!(rr.abs_diff(c.r) <= 1 && rg.abs_diff(c.g) <= 1 && rb.abs_diff(c.b) <= 1);
    }
    assert!((get_contrast_ratio([255, 255, 255], [0, 0, 0]) - 21.0).abs() < 1e-6);
    let txt = ensure_text_on_dark_bg([20, 20, 120], [0, 0, 0], 4.5);
    assert!(get_contrast_ratio(txt, [0, 0, 0]) >= 4.5 && get_relative_luminance(txt) >= 0.18);
    assert!(
        get_contrast_ratio(
            ensure_contrast([100, 100, 100], [110, 110, 110], 4.5),
            [110, 110, 110]
        ) >= 4.5
    );
    verify_palette_cases(&ds.palette_extraction);
}

fn verify_palette_cases(cases: &[PaletteCase]) {
    for c in cases {
        let mut px = solid_bgra(c.width, c.height, c.stride, c.bgra);
        if c.pattern == "split_rows" {
            let bgra2 = c.bgra2.unwrap();
            for y in c.top_rows.unwrap()..c.height {
                for x in 0..c.width {
                    let idx = y * c.stride + x * 4;
                    px[idx..idx + 4].copy_from_slice(&bgra2);
                }
            }
        }
        let res =
            extract_advanced_palette(&px, i32_of(c.width), i32_of(c.height), i32_of(c.stride));
        assert_palette_case(c, res);
    }
}

fn assert_palette_case(c: &PaletteCase, res: vnotch_core::imaging::PaletteResult) {
    assert_eq!(
        [res.primary_r, res.primary_g, res.primary_b, res.primary_a],
        c.expected_primary
    );
    assert_eq!(
        (res.secondary_a, res.is_monotone, res.is_flat_bg),
        (
            c.expected_secondary_a,
            c.expected_is_monotone,
            c.expected_is_flat_bg
        )
    );
    assert_eq!(
        [res.text_r, res.text_g, res.text_b, res.text_a],
        c.expected_text
    );
    if let Some(sec) = c.expected_secondary {
        assert_eq!(
            [
                res.secondary_r,
                res.secondary_g,
                res.secondary_b,
                res.secondary_a
            ],
            sec
        );
    }
    if let Some(acc) = c.expected_accent {
        assert_eq!(
            [res.accent_r, res.accent_g, res.accent_b, res.accent_a],
            acc
        );
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LyricsDataset {
    cases: Vec<LyricsCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LyricsCase {
    in_bgra: [u8; 4],
    expected_modified: u8,
    expected_bgra: [u8; 4],
}

#[test]
fn lyrics_brightness_golden_parity() {
    let raw = fs::read_to_string(golden_dir().join("lyrics-brightness-cases.json")).unwrap();
    let ds: LyricsDataset = serde_json::from_str(&raw).unwrap();
    for c in ds.cases {
        let mut px = solid_bgra(8, 8, 32, c.in_bgra);
        let modified = brighten_lyrics_in_place(&mut px);
        assert_eq!(u8::from(modified), c.expected_modified);
        assert_eq!(&px[..4], &c.expected_bgra);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FingerprintFrameIconDataset {
    fnv1a: Fnv1aSection,
    frame_detection: Vec<FrameCase>,
    icon_crop: Vec<IconCase>,
}

#[derive(Deserialize)]
struct Fnv1aSection {
    cases: Vec<Fnv1aCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fnv1aCase {
    source_width: i32,
    source_height: i32,
    sampled_width: i32,
    sampled_height: i32,
    bytes: Vec<u8>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FrameCase {
    pattern: String,
    w: usize,
    h: usize,
    width: i32,
    height: i32,
    margin: Option<usize>,
    bgra: Option<[u8; 4]>,
    expected_white_found: u8,
    expected_white_rect: [i32; 4],
    expected_any_found: u8,
    expected_any_rect: [i32; 4],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IconCase {
    width: usize,
    height: usize,
    stride: usize,
    alpha_threshold: u8,
    opaque_rect: [usize; 4],
    expected_has_opaque: u8,
    expected_should_crop: u8,
    expected_crop: [i32; 4],
}

#[test]
fn fingerprint_frame_and_icon_golden_parity() {
    let raw = fs::read_to_string(golden_dir().join("fingerprint-frame-icon-cases.json")).unwrap();
    let ds: FingerprintFrameIconDataset = serde_json::from_str(&raw).unwrap();
    verify_fnv1a_cases(&ds.fnv1a.cases);
    verify_frame_detection_cases(&ds.frame_detection);
    verify_icon_crop_cases(&ds.icon_crop);
}

fn verify_fnv1a_cases(cases: &[Fnv1aCase]) {
    for c in cases {
        let actual = artwork_fingerprint_fnv1a(
            &c.bytes,
            [c.source_width, c.source_height],
            [c.sampled_width, c.sampled_height],
        );
        let mut expected = 14_695_981_039_346_656_037u64;
        for v in [
            c.source_width,
            c.source_height,
            c.sampled_width,
            c.sampled_height,
        ] {
            for b in v.to_le_bytes() {
                expected = (expected ^ u64::from(b)).wrapping_mul(1_099_511_628_211);
            }
        }
        for &b in &c.bytes {
            expected = (expected ^ u64::from(b)).wrapping_mul(1_099_511_628_211);
        }
        assert_eq!(actual, expected);
    }
}

fn build_frame_sample(c: &FrameCase) -> Vec<u8> {
    if c.pattern == "white_mat" || c.pattern == "dark_border" {
        let (outer, inner) = if c.pattern == "white_mat" {
            ([255, 255, 255, 255], [100, 50, 20, 255])
        } else {
            ([20, 20, 20, 255], [200, 200, 200, 255])
        };
        let m = c.margin.unwrap();
        let mut buf = solid_bgra(c.w, c.h, c.w * 4, outer);
        for y in m..c.h - m {
            for x in m..c.w - m {
                let i = (y * c.w + x) * 4;
                buf[i..i + 4].copy_from_slice(&inner);
            }
        }
        buf
    } else {
        solid_bgra(c.w, c.h, c.w * 4, c.bgra.unwrap())
    }
}

fn verify_frame_detection_cases(cases: &[FrameCase]) {
    for c in cases {
        let px = build_frame_sample(c);
        let w_res =
            detect_white_frame(&px, [i32_of(c.w), i32_of(c.h)], [c.width, c.height]).unwrap();
        let a_res = detect_any_frame(&px, [i32_of(c.w), i32_of(c.h)], [c.width, c.height]).unwrap();
        assert_eq!(u8::from(w_res.is_some()), c.expected_white_found);
        let wr = w_res.unwrap_or_default();
        assert_eq!([wr.x, wr.y, wr.width, wr.height], c.expected_white_rect);
        assert_eq!(u8::from(a_res.is_some()), c.expected_any_found);
        let ar = a_res.unwrap_or_default();
        assert_eq!([ar.x, ar.y, ar.width, ar.height], c.expected_any_rect);
    }
}

fn verify_icon_crop_cases(cases: &[IconCase]) {
    for c in cases {
        let mut px = solid_bgra(c.width, c.height, c.stride, [50, 60, 70, c.alpha_threshold]);
        let [ox, oy, ow, oh] = c.opaque_rect;
        for y in oy..oy + oh {
            for x in ox..ox + ow {
                let i = y * c.stride + x * 4;
                px[i..i + 4].copy_from_slice(&[200, 210, 220, 255]);
            }
        }
        let res = icon_crop_bounds(
            &px,
            [i32_of(c.width), i32_of(c.height), i32_of(c.stride)],
            c.alpha_threshold,
        )
        .unwrap();
        assert_eq!(u8::from(res.has_opaque), c.expected_has_opaque);
        assert_eq!(u8::from(res.should_crop), c.expected_should_crop);
        assert_eq!(
            [res.crop.x, res.crop.y, res.crop.width, res.crop.height],
            c.expected_crop
        );
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BlurDataset {
    window_reciprocals: Vec<WindowRecipCase>,
    darken_pixels: Vec<DarkenCase>,
    fast_blur: Vec<FastBlurCase>,
    subject_aware_blur: SubjectBlurSection,
}

#[derive(Deserialize)]
struct WindowRecipCase {
    window: i32,
    expected: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DarkenCase {
    pixel_count: usize,
    in_bgra: [u8; 4],
    factor: f32,
    expected_bgra: [u8; 4],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FastBlurCase {
    w: usize,
    h: usize,
    radius: i32,
    passes: i32,
    darken: f32,
    pattern: String,
    bgra: Option<[u8; 4]>,
    expected_bgra: Option<[u8; 4]>,
    left_channel: Option<u8>,
    right_channel: Option<u8>,
    expected_row_channels: Option<Vec<u8>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubjectBlurSection {
    brighten: BrightenCase,
    composite: CompositeCase,
    process_uniform: ProcessUniformCase,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BrightenCase {
    in_bgra: [u8; 4],
    factor: f32,
    expected_bgra: [u8; 4],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompositeCase {
    w: usize,
    h: usize,
    stride: usize,
    bg_bgra: [u8; 4],
    sub_bgra: [u8; 4],
    center_x: f32,
    center_y: f32,
    sub_w: f32,
    sub_h: f32,
    expected_center_bgra: [u8; 4],
    expected_corner_bgra: [u8; 4],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProcessUniformCase {
    w: usize,
    h: usize,
    stride: usize,
    bgra: [u8; 4],
    center_x: f32,
    center_y: f32,
    sub_w: f32,
    sub_h: f32,
    bg_radius: i32,
    sub_radius: i32,
    bg_darken: f32,
    sub_brighten: f32,
    expected_center_bgra: [u8; 4],
    expected_corner_bgra: [u8; 4],
}

#[test]
fn blur_golden_parity() {
    let raw = fs::read_to_string(golden_dir().join("blur-cases.json")).unwrap();
    let ds: BlurDataset = serde_json::from_str(&raw).unwrap();
    for c in &ds.window_reciprocals {
        assert_eq!(window_reciprocal(c.window).unwrap(), c.expected);
    }
    for c in &ds.darken_pixels {
        let mut px = solid_bgra(c.pixel_count, 1, c.pixel_count * 4, c.in_bgra);
        darken_pixels_in_place(&mut px, c.factor).unwrap();
        assert!(
            px.as_chunks::<4>()
                .0
                .iter()
                .all(|chunk| *chunk == c.expected_bgra)
        );
    }
    verify_fast_blur_cases(&ds.fast_blur);
    verify_subject_blur_cases(&ds.subject_aware_blur);
}

fn verify_fast_blur_cases(cases: &[FastBlurCase]) {
    for c in cases {
        let mut scratch = vec![0u8; c.w * c.h * 4];
        let params = FastBlurParams {
            width: i32_of(c.w),
            height: i32_of(c.h),
            radius: c.radius,
            passes: c.passes,
            darken_factor: c.darken,
        };
        if c.pattern == "uniform" {
            let mut px = solid_bgra(c.w, c.h, c.w * 4, c.bgra.unwrap());
            fast_blur_bgra32(&mut px, &mut scratch, params).unwrap();
            let exp = c.expected_bgra.unwrap();
            assert!(px.as_chunks::<4>().0.iter().all(|chunk| *chunk == exp));
        } else {
            verify_split_fast_blur(c, &mut scratch, params);
        }
    }
}

fn verify_split_fast_blur(c: &FastBlurCase, scratch: &mut [u8], params: FastBlurParams) {
    let (lc, rc) = (c.left_channel.unwrap(), c.right_channel.unwrap());
    let mut px = vec![0u8; c.w * c.h * 4];
    for y in 0..c.h {
        for x in 0..c.w {
            let v = if x < c.w / 2 { lc } else { rc };
            let idx = (y * c.w + x) * 4;
            px[idx..idx + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    fast_blur_bgra32(&mut px, scratch, params).unwrap();
    let exp_row = c.expected_row_channels.as_ref().unwrap();
    for y in 0..c.h {
        for (x, &ev) in exp_row.iter().enumerate() {
            let idx = (y * c.w + x) * 4;
            assert_eq!(&px[idx..idx + 4], &[ev, ev, ev, 255]);
        }
    }
}

fn verify_subject_blur_cases(sb: &SubjectBlurSection) {
    let br = &sb.brighten;
    let mut br_px = solid_bgra(4, 1, 16, br.in_bgra);
    brighten_bgra_in_place(&mut br_px, br.factor);
    assert_eq!(&br_px[..4], &br.expected_bgra);

    let comp = &sb.composite;
    let mut bg = solid_bgra(comp.w, comp.h, comp.stride, comp.bg_bgra);
    let sub = solid_bgra(comp.w, comp.h, comp.stride, comp.sub_bgra);
    composite_subject_layers(
        &mut bg,
        &sub,
        SubjectCompositeParams {
            width: i32_of(comp.w),
            height: i32_of(comp.h),
            bg_stride: i32_of(comp.stride),
            sub_stride: i32_of(comp.stride),
            center_x: comp.center_x,
            center_y: comp.center_y,
            sub_width: comp.sub_w,
            sub_height: comp.sub_h,
        },
    )
    .unwrap();
    let center_idx = (comp.h / 2) * comp.stride + (comp.w / 2) * 4;
    assert_eq!(&bg[center_idx..center_idx + 4], &comp.expected_center_bgra);
    assert_eq!(&bg[..4], &comp.expected_corner_bgra);
    verify_subject_blur_uniform(&sb.process_uniform);
}

fn verify_subject_blur_uniform(p: &ProcessUniformCase) {
    let mut p_bg = solid_bgra(p.w, p.h, p.stride, p.bgra);
    p_bg[p.w * 4] = 0xAB;
    let mut p_sub = vec![0u8; p.w * 4 * p.h];
    let mut p_scr = vec![0u8; p.w * 4 * p.h];
    subject_blur_bgra32(
        &mut p_bg,
        &mut p_sub,
        &mut p_scr,
        SubjectBlurParams {
            width: i32_of(p.w),
            height: i32_of(p.h),
            stride: i32_of(p.stride),
            center_x: p.center_x,
            center_y: p.center_y,
            sub_width: p.sub_w,
            sub_height: p.sub_h,
            bg_radius: p.bg_radius,
            sub_radius: p.sub_radius,
            bg_darken: p.bg_darken,
            sub_brighten: p.sub_brighten,
        },
    )
    .unwrap();
    assert_eq!(p_bg[p.w * 4], 0xAB);
    let c_idx = (p.h / 2) * p.stride + (p.w / 2) * 4;
    assert_eq!(&p_bg[c_idx..c_idx + 4], &p.expected_center_bgra);
    assert_eq!(&p_bg[..4], &p.expected_corner_bgra);
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThumbnailDataset {
    profile24x24: Vec<ProfileCase>,
    smtc_decisions: Vec<SmtcCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfileCase {
    pattern: String,
    bgra: Option<[u8; 4]>,
    transparent_count: Option<usize>,
    expected_reject_simple_false: u8,
    expected_reject_simple_true: u8,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Deserializes boolean input matrix from frozen golden JSON"
)]
struct SmtcCase {
    is_you_tube_like: bool,
    is_sound_cloud: bool,
    is_browser_or_yt_platform: bool,
    is_browser_session: bool,
    track_changed: bool,
    browser_session_changed: bool,
    has_verified_yt: bool,
    has_verified_sc: bool,
    likely_sc_artwork: bool,
    recent_track_change: bool,
    cached_null: bool,
    w: i32,
    h: i32,
    expected: i32,
}

#[test]
fn thumbnail_heuristics_golden_parity() {
    let raw = fs::read_to_string(golden_dir().join("thumbnail-heuristics-cases.json")).unwrap();
    let ds: ThumbnailDataset = serde_json::from_str(&raw).unwrap();
    verify_profile24x24_cases(&ds.profile24x24);
    verify_smtc_decision_cases(&ds.smtc_decisions);
}

fn verify_profile24x24_cases(cases: &[ProfileCase]) {
    const SIDE: usize = 24;
    const TOTAL: usize = SIDE * SIDE;
    for c in cases {
        let px = if c.pattern == "solid" {
            solid_bgra(SIDE, SIDE, SIDE * 4, c.bgra.unwrap())
        } else {
            let t_cnt = c.transparent_count.unwrap();
            let mut buf = vec![0u8; TOTAL * 4];
            for y in 0..SIDE {
                for x in 0..SIDE {
                    let p_idx = y * SIDE + x;
                    let i = p_idx * 4;
                    buf[i] = u8_mask((x + y) * 17);
                    buf[i + 1] = u8_mask(y * 11);
                    buf[i + 2] = u8_mask(x * 11);
                    buf[i + 3] = if p_idx < t_cnt { 100 } else { 255 };
                }
            }
            buf
        };
        assert_eq!(
            u8::from(has_placeholder_profile(&px, i32_of(TOTAL), false)),
            c.expected_reject_simple_false
        );
        assert_eq!(
            u8::from(has_placeholder_profile(&px, i32_of(TOTAL), true)),
            c.expected_reject_simple_true
        );
    }
}

fn verify_smtc_decision_cases(cases: &[SmtcCase]) {
    for c in cases {
        let inputs = SmtcThumbnailInputs {
            is_youtube_like_source: u8::from(c.is_you_tube_like),
            is_soundcloud_source: u8::from(c.is_sound_cloud),
            is_browser_or_youtube_platform: u8::from(c.is_browser_or_yt_platform),
            is_browser_session: u8::from(c.is_browser_session),
            track_changed: u8::from(c.track_changed),
            browser_session_changed: u8::from(c.browser_session_changed),
            has_verified_youtube_thumb: u8::from(c.has_verified_yt),
            has_verified_soundcloud_thumb: u8::from(c.has_verified_sc),
            likely_soundcloud_artwork: u8::from(c.likely_sc_artwork),
            recent_track_change: u8::from(c.recent_track_change),
            cached_thumbnail_is_null: u8::from(c.cached_null),
            _reserved: 0,
            pixel_width: c.w,
            pixel_height: c.h,
        };
        assert_eq!(decide_smtc_thumbnail(&inputs) as i32, c.expected);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SmartCropDataset {
    preprocess: Vec<PreprocessCase>,
    yolox_decode_and_nms: YoloxSection,
    policy: PolicySection,
    saliency_and_text: SaliencyTextSection,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreprocessCase {
    width: usize,
    height: usize,
    stride: usize,
    bgra: [u8; 4],
    expected_scale: f32,
    expected_active_w: usize,
    expected_active_h: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct YoloxSection {
    img_width: i32,
    img_height: i32,
    scale: f32,
    anchors: Vec<AnchorCase>,
    expected_raw_count: usize,
    expected_nms_count: usize,
    expected_first: DetJson,
    expected_second: DetJson,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnchorCase {
    index: usize,
    raw_cx: f32,
    raw_cy: f32,
    raw_w: f32,
    raw_h: f32,
    objectness: f32,
    class_id: usize,
    class_score: f32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DetJson {
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    confidence: f32,
    class_id: i32,
}

impl From<&DetJson> for CoreDetection {
    fn from(d: &DetJson) -> Self {
        Self {
            x1: d.x1,
            y1: d.y1,
            x2: d.x2,
            y2: d.y2,
            confidence: d.confidence,
            class_id: d.class_id,
        }
    }
}

impl From<DetJson> for CoreDetection {
    fn from(d: DetJson) -> Self {
        Self::from(&d)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(
    clippy::struct_field_names,
    reason = "Matches field names in frozen golden JSON"
)]
struct PolicySection {
    single_person_crop: SingleCropCase,
    group_person_crop: GroupCropCase,
    portrait_crop: PortraitCropCase,
    best_object_crop: BestObjectCropCase,
    translate_crop: TranslateCropCase,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SingleCropCase {
    person: DetJson,
    img_width: i32,
    img_height: i32,
    target_size: i32,
    expected: [i32; 4],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupCropCase {
    persons: Vec<DetJson>,
    img_width: i32,
    img_height: i32,
    target_size: i32,
    expected: [i32; 4],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PortraitCropCase {
    face: DetJson,
    img_width: i32,
    img_height: i32,
    expected: [i32; 4],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BestObjectCropCase {
    objects: Vec<DetJson>,
    img_width: i32,
    img_height: i32,
    target_size: i32,
    expected: [i32; 4],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TranslateCropCase {
    src: Vec<DetJson>,
    crop_x: i32,
    crop_y: i32,
    crop_width: i32,
    crop_height: i32,
    expected_written: usize,
    expected_first: DetJson,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaliencyTextSection {
    uniform_saliency_crop: SaliencyCropCase,
    center_hotspot_saliency_crop: SaliencyCropCase,
    text_strip_right_top: TextCropCase,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaliencyCropCase {
    w: usize,
    h: usize,
    img_width: i32,
    img_height: i32,
    target_size: i32,
    expected: [i32; 4],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TextCropCase {
    w: usize,
    h: usize,
    img_width: i32,
    img_height: i32,
    crop_size: i32,
    expected_found: u8,
    expected: [i32; 4],
}

#[test]
fn smartcrop_golden_parity() {
    let raw = fs::read_to_string(golden_dir().join("smartcrop-cases.json")).unwrap();
    let ds: SmartCropDataset = serde_json::from_str(&raw).unwrap();
    verify_smartcrop_preprocess(&ds.preprocess);
    verify_smartcrop_yolox(&ds.yolox_decode_and_nms);
    verify_smartcrop_policy(ds.policy);
    verify_smartcrop_saliency(&ds.saliency_and_text);
}

fn verify_smartcrop_preprocess(cases: &[PreprocessCase]) {
    let mut tensor = vec![0.0f32; MODEL_TENSOR_LEN];
    for c in cases {
        let px = solid_bgra(c.width, c.height, c.stride, c.bgra);
        let scale = preprocess_bgra32(
            &px,
            [i32_of(c.width), i32_of(c.height), i32_of(c.stride)],
            &mut tensor,
        )
        .unwrap();
        assert!((scale - c.expected_scale).abs() < 1e-4);
        assert!((tensor[0] - f32::from(c.bgra[0])).abs() < 1e-2);
        assert!((tensor[MODEL_PLANE_LEN] - f32::from(c.bgra[1])).abs() < 1e-2);
        assert!((tensor[2 * MODEL_PLANE_LEN] - f32::from(c.bgra[2])).abs() < 1e-2);
        let last = (c.expected_active_h - 1) * 416 + (c.expected_active_w - 1);
        assert!((tensor[last] - f32::from(c.bgra[0])).abs() < 1e-2);
        if c.expected_active_h < 416 {
            assert_eq!(tensor[c.expected_active_h * 416], 114.0);
        }
        if c.expected_active_w < 416 {
            assert_eq!(tensor[c.expected_active_w], 114.0);
        }
    }
}

fn verify_smartcrop_yolox(section: &YoloxSection) {
    let mut raw_output = vec![0.0f32; 3549 * 85];
    for a in &section.anchors {
        let off = a.index * 85;
        raw_output[off] = a.raw_cx;
        raw_output[off + 1] = a.raw_cy;
        raw_output[off + 2] = a.raw_w;
        raw_output[off + 3] = a.raw_h;
        raw_output[off + 4] = a.objectness;
        raw_output[off + 5 + a.class_id] = a.class_score;
    }
    let mut decoded = vec![CoreDetection::default(); 16];
    let outcome = parse_yolox_and_nms(
        &raw_output,
        [section.img_width, section.img_height],
        section.scale,
        &mut decoded,
    )
    .unwrap();
    assert_eq!(
        (outcome.raw_count, outcome.nms_count),
        (section.expected_raw_count, section.expected_nms_count)
    );
    let (e0, e1): (CoreDetection, CoreDetection) = (
        (&section.expected_first).into(),
        (&section.expected_second).into(),
    );
    assert_eq!(decoded[0].class_id, e0.class_id);
    assert!((decoded[0].confidence - e0.confidence).abs() < 1e-4);
    assert!((decoded[0].x1 - e0.x1).abs() < 1e-3 && (decoded[0].y1 - e0.y1).abs() < 1e-3);
    assert_eq!(decoded[1].class_id, e1.class_id);
    assert!((decoded[1].confidence - e1.confidence).abs() < 1e-4);
    assert!((decoded[1].y1 - e1.y1).abs() < 1e-2 && (decoded[1].x2 - e1.x2).abs() < 1e-2);
}

fn verify_smartcrop_policy(policy: PolicySection) {
    let sp = policy.single_person_crop;
    let r = get_single_person_crop_rect(
        &sp.person.into(),
        sp.img_width,
        sp.img_height,
        sp.target_size,
    )
    .unwrap();
    assert_eq!([r.x, r.y, r.width, r.height], sp.expected);
    let gp = policy.group_person_crop;
    let persons: Vec<CoreDetection> = gp.persons.into_iter().map(Into::into).collect();
    let r =
        get_group_person_crop_rect(&persons, gp.img_width, gp.img_height, gp.target_size).unwrap();
    assert_eq!([r.x, r.y, r.width, r.height], gp.expected);
    let pr = policy.portrait_crop;
    let r = get_portrait_crop_rect(&pr.face.into(), pr.img_width, pr.img_height).unwrap();
    assert_eq!([r.x, r.y, r.width, r.height], pr.expected);
    let bo = policy.best_object_crop;
    let objects: Vec<CoreDetection> = bo.objects.into_iter().map(Into::into).collect();
    let r =
        get_best_object_crop_rect(&objects, bo.img_width, bo.img_height, bo.target_size).unwrap();
    assert_eq!([r.x, r.y, r.width, r.height], bo.expected);
    verify_translate_crop(policy.translate_crop);
    verify_smartcrop_policy_helpers();
}

fn verify_translate_crop(tr: TranslateCropCase) {
    let src: Vec<CoreDetection> = tr.src.into_iter().map(Into::into).collect();
    let mut dst = vec![CoreDetection::default(); 4];
    let rect = CoreRect {
        x: tr.crop_x,
        y: tr.crop_y,
        width: tr.crop_width,
        height: tr.crop_height,
    };
    let tout = translate_crop_detections(&src, rect, &mut dst);
    assert_eq!(tout.written, tr.expected_written);
    let et: CoreDetection = tr.expected_first.into();
    assert_eq!(
        (dst[0].x1, dst[0].y1, dst[0].x2, dst[0].y2, dst[0].class_id),
        (et.x1, et.y1, et.x2, et.y2, et.class_id)
    );
}

fn det_box(coords: [f32; 4], confidence: f32, class_id: i32) -> CoreDetection {
    CoreDetection {
        x1: coords[0],
        y1: coords[1],
        x2: coords[2],
        y2: coords[3],
        confidence,
        class_id,
    }
}

fn verify_smartcrop_policy_helpers() {
    let mixed = [
        det_box([10.0, 10.0, 60.0, 120.0], 0.8, 0),
        det_box([200.0, 20.0, 250.0, 100.0], 0.2, 0),
        det_box([100.0, 50.0, 150.0, 110.0], 0.9, 2),
    ];
    let prom = select_single_prominent_person(&mixed).unwrap();
    assert_eq!(prom.confidence, 0.8);
    let mut cands = [CoreDetection::default(); 3];
    let part = partition_hybrid_candidates(&mixed, &mut cands).unwrap();
    assert_eq!(
        (
            part.person_count,
            part.object_count,
            part.kept_count,
            part.is_person_mode
        ),
        (2, 1, 1, true)
    );
    assert_eq!(
        find_best_subject_bounds(&mixed, 400, 200).unwrap().class_id,
        0
    );
    verify_portrait_face_select(&prom);
}

fn verify_portrait_face_select(prom: &CoreDetection) {
    let faces = [
        CoreRect {
            x: 20,
            y: 20,
            width: 10,
            height: 10,
        },
        CoreRect {
            x: 12,
            y: 12,
            width: 12,
            height: 12,
        },
    ];
    let face = select_portrait_face(&faces, 0.5, prom).unwrap();
    assert_eq!((face.x1, face.x2), (24.0, 48.0));
}

fn verify_smartcrop_saliency(sal: &SaliencyTextSection) {
    let u = &sal.uniform_saliency_crop;
    let u_px = solid_bgra(u.w, u.h, u.w * 4, [128, 128, 128, 255]);
    let u_dims = [i32_of(u.w), i32_of(u.h), i32_of(u.w * 4)];
    let r = compute_saliency_crop_rect(&u_px, u_dims, [u.img_width, u.img_height], u.target_size)
        .unwrap();
    assert_eq!([r.x, r.y, r.width, r.height], u.expected);
    assert!(
        compute_saliency_subject_bounds(&u_px, u_dims[0], u_dims[1], u_dims[2])
            .unwrap()
            .is_none()
    );
    verify_center_hotspot(&sal.center_hotspot_saliency_crop);
    verify_smartcrop_text(&sal.text_strip_right_top);
}

fn verify_center_hotspot(ch: &SaliencyCropCase) {
    let mut ch_px = solid_bgra(ch.w, ch.h, ch.w * 4, [0, 0, 0, 255]);
    for y in 12..20 {
        for x in 12..20 {
            let i = (y * ch.w + x) * 4;
            let px = if (x + y) & 1 == 0 {
                [0, 0, 255, 255]
            } else {
                [0, 255, 0, 255]
            };
            ch_px[i..i + 4].copy_from_slice(&px);
        }
    }
    let dims = [i32_of(ch.w), i32_of(ch.h), i32_of(ch.w * 4)];
    let r = compute_saliency_crop_rect(&ch_px, dims, [ch.img_width, ch.img_height], ch.target_size)
        .unwrap();
    assert_eq!([r.x, r.y, r.width, r.height], ch.expected);
    let sb = compute_saliency_subject_bounds(&ch_px, dims[0], dims[1], dims[2])
        .unwrap()
        .unwrap();
    assert!((0.4..=0.6).contains(&sb.center_x) && (0.4..=0.6).contains(&sb.center_y));
}

fn verify_smartcrop_text(txt: &TextCropCase) {
    let mut txt_px = solid_bgra(txt.w, txt.h, txt.w * 4, [128, 128, 128, 255]);
    for y in 16..24 {
        for x in 48..64 {
            let v = if (x + y) & 1 == 0 { 255 } else { 0 };
            let i = (y * txt.w + x) * 4;
            txt_px[i..i + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    let tr_rect = try_detect_text_crop_rect(
        &txt_px,
        [i32_of(txt.w), i32_of(txt.h), i32_of(txt.w * 4)],
        [txt.img_width, txt.img_height],
        txt.crop_size,
    )
    .unwrap();
    assert_eq!(u8::from(tr_rect.is_some()), txt.expected_found);
    let trr = tr_rect.unwrap();
    assert_eq!([trr.x, trr.y, trr.width, trr.height], txt.expected);
}
