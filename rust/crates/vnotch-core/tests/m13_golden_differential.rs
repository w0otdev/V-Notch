//! Differential integration tests validating `vnotch-core::webcam` against all 6 M13 golden datasets.
#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    reason = "Integration test suite verifying frozen golden dataset parity"
)]

use std::fs;
use std::path::PathBuf;

use serde::Deserialize;
use vnotch_core::webcam::{
    CpuPublishRequest, PlaneCopyParams, PlaneDesc, WebcamFrameSlot, WebcamPixelFormat,
    convert_gray8_to_bgra8, convert_nv12_to_bgra8, convert_rgb_in_place, convert_yuy2_to_bgra8,
    copy_validated_plane, validate_gpu_dimensions, validate_surface_write_args, write_yuv_bt601,
};

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
        .join("Tests")
        .join("golden")
        .join("m13-webcam")
}

fn load_json<T: for<'de> Deserialize<'de>>(file_name: &str) -> T {
    let raw = fs::read_to_string(golden_dir().join(file_name)).unwrap();
    serde_json::from_str(&raw).unwrap()
}

fn decode_base64(input: &str) -> Vec<u8> {
    fn val(b: u8) -> u8 {
        match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            other => {
                assert_eq!(other, b'+', "unexpected base64 byte {other}");
                0
            }
        }
    }

    let bytes = input.as_bytes();
    assert_eq!(bytes.len() % 4, 0);
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    let (chunks, _) = bytes.as_chunks::<4>();
    for chunk in chunks {
        let a = val(chunk[0]);
        let b = val(chunk[1]);
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2]);
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3]);
                out.push((c << 6) | d);
            }
        }
    }
    out
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RgbInPlaceDataset {
    cases: Vec<RgbInPlaceCase>,
    invalid_cases: Vec<RgbInPlaceInvalid>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RgbInPlaceCase {
    name: String,
    length: i32,
    is_rgba: u8,
    alpha_mode: i32,
    expected_status: i32,
    input_base64: String,
    expected_base64: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RgbInPlaceInvalid {
    name: String,
    length: i32,
    expected_status: i32,
}

#[test]
fn rgb_in_place_matches_all_golden_vectors() {
    let ds: RgbInPlaceDataset = load_json("rgb-in-place-cases.json");
    for case in ds.cases {
        assert_eq!(case.expected_status, 0, "{}", case.name);
        let mut buf = decode_base64(&case.input_base64);
        let expected = decode_base64(&case.expected_base64);
        let len = usize::try_from(case.length).unwrap();
        convert_rgb_in_place(&mut buf[..len], case.is_rgba != 0, case.alpha_mode).unwrap();
        assert_eq!(buf, expected, "case {}", case.name);
    }
    for inv in ds.invalid_cases {
        assert_eq!(inv.expected_status, -1, "{}", inv.name);
        assert!(inv.length < 0);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PixelCountDataset {
    cases: Vec<PixelCountCase>,
    invalid_cases: Vec<PixelCountInvalid>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PixelCountCase {
    name: String,
    pixel_count: usize,
    expected_status: i32,
    src_base64: String,
    expected_base64: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PixelCountInvalid {
    name: String,
    pixel_count: i32,
    expected_status: i32,
}

#[test]
fn gray8_to_bgra8_matches_all_golden_vectors() {
    let ds: PixelCountDataset = load_json("gray8-to-bgra8-cases.json");
    for case in ds.cases {
        assert_eq!(case.expected_status, 0, "{}", case.name);
        let src = decode_base64(&case.src_base64);
        let expected = decode_base64(&case.expected_base64);
        let mut dst = vec![0xCDu8; expected.len() + 4];
        convert_gray8_to_bgra8(&src, case.pixel_count, &mut dst[..expected.len()]).unwrap();
        assert_eq!(&dst[..expected.len()], expected.as_slice(), "{}", case.name);
        assert!(dst[expected.len()..].iter().all(|&b| b == 0xCD));
    }
    for inv in ds.invalid_cases {
        assert_eq!(inv.expected_status, -1, "{}", inv.name);
        if let Ok(cnt) = usize::try_from(inv.pixel_count) {
            let dummy = [0u8; 4];
            let mut out = [0u8; 4];
            assert!(convert_gray8_to_bgra8(&dummy, cnt, &mut out).is_err());
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Nv12Dataset {
    cases: Vec<Nv12Case>,
    invalid_cases: Vec<Nv12Invalid>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Nv12Case {
    name: String,
    width: i32,
    height: i32,
    expected_status: i32,
    src_base64: String,
    expected_base64: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Nv12Invalid {
    name: String,
    width: i32,
    height: i32,
    expected_status: i32,
}

#[test]
fn nv12_to_bgra8_matches_all_golden_vectors() {
    let ds: Nv12Dataset = load_json("nv12-to-bgra8-cases.json");
    for case in ds.cases {
        assert_eq!(case.expected_status, 0, "{}", case.name);
        let src = decode_base64(&case.src_base64);
        let expected = decode_base64(&case.expected_base64);
        let mut dst = vec![0xCDu8; expected.len() + 8];
        convert_nv12_to_bgra8(&src, case.width, case.height, &mut dst[..expected.len()]).unwrap();
        assert_eq!(&dst[..expected.len()], expected.as_slice(), "{}", case.name);
        assert!(dst[expected.len()..].iter().all(|&b| b == 0xCD));
    }
    for inv in ds.invalid_cases {
        assert_eq!(inv.expected_status, -1, "{}", inv.name);
        let src = [0u8; 16];
        let mut dst = [0u8; 16];
        assert!(convert_nv12_to_bgra8(&src, inv.width, inv.height, &mut dst).is_err());
    }
}

#[test]
fn yuy2_to_bgra8_matches_all_golden_vectors() {
    let ds: PixelCountDataset = load_json("yuy2-to-bgra8-cases.json");
    for case in ds.cases {
        assert_eq!(case.expected_status, 0, "{}", case.name);
        let src = decode_base64(&case.src_base64);
        let expected = decode_base64(&case.expected_base64);
        let mut dst = vec![0xCDu8; expected.len() + 8];
        convert_yuy2_to_bgra8(&src, case.pixel_count, &mut dst[..expected.len()]).unwrap();
        assert_eq!(&dst[..expected.len()], expected.as_slice(), "{}", case.name);
        assert!(dst[expected.len()..].iter().all(|&b| b == 0xCD));
    }
    for inv in ds.invalid_cases {
        assert_eq!(inv.expected_status, -1, "{}", inv.name);
        if let Ok(cnt) = usize::try_from(inv.pixel_count) {
            let dummy = [0u8; 8];
            let mut out = [0u8; 8];
            assert!(convert_yuy2_to_bgra8(&dummy, cnt, &mut out).is_err());
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SurfaceWriteDataset {
    cases: Vec<SurfaceWriteCase>,
    invalid_args: Vec<SurfaceInvalidArg>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SurfaceWriteCase {
    name: String,
    pixel_format: String,
    alpha_mode: i32,
    width: i32,
    height: i32,
    pitch: i32,
    #[serde(rename = "expectedHResult")]
    expected_hresult: i32,
    src_base64: String,
    expected_target_base64: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SurfaceInvalidArg {
    name: String,
    width: i32,
    height: i32,
    pitch: i32,
    #[serde(rename = "expectedHResult")]
    expected_hresult: i32,
}

fn parse_surface_format(name: &str) -> WebcamPixelFormat {
    match name {
        "Bgra8" => WebcamPixelFormat::Bgra8,
        "Rgba8" => WebcamPixelFormat::Rgba8,
        "Gray8" => WebcamPixelFormat::Gray8,
        other => {
            assert_eq!(other, "Gray8", "unexpected surface format {other}");
            WebcamPixelFormat::Gray8
        }
    }
}

#[test]
fn surface_write_matches_all_golden_vectors_and_invalid_args() {
    let ds: SurfaceWriteDataset = load_json("surface-write-cases.json");
    for case in ds.cases {
        assert_eq!(case.expected_hresult, 0, "{}", case.name);
        let src = decode_base64(&case.src_base64);
        let expected = decode_base64(&case.expected_target_base64);
        let format = parse_surface_format(&case.pixel_format);
        let bpp = if format == WebcamPixelFormat::Gray8 {
            1
        } else {
            4
        };
        let mut target = vec![0xCCu8; expected.len()];
        let params = PlaneCopyParams {
            desc: PlaneDesc {
                width: case.width,
                height: case.height,
                start_index: 0,
                stride: case.width * bpp,
                buffer_capacity: u32::try_from(src.len()).unwrap(),
            },
            format,
            alpha_mode: case.alpha_mode,
            dst_pitch: case.pitch,
        };
        copy_validated_plane(&src, &params, &mut target).unwrap();
        assert_eq!(target, expected, "{}", case.name);
    }
    for inv in ds.invalid_args {
        assert_eq!(inv.expected_hresult, -2_147_024_809, "{}", inv.name);
        assert!(validate_surface_write_args(inv.width, inv.height, inv.pitch).is_err());
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GpuErrorDataset {
    invalid_create_dimensions: Vec<GpuBadDim>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GpuBadDim {
    name: String,
    width: i32,
    height: i32,
    #[serde(rename = "expectedHResult")]
    expected_hresult: i32,
}

#[test]
fn gpu_dimension_bounds_match_golden_cases() {
    let ds: GpuErrorDataset = load_json("gpu-error-cases.json");
    for bad in ds.invalid_create_dimensions {
        assert_eq!(bad.expected_hresult, -2_147_024_809, "{}", bad.name);
        assert!(validate_gpu_dimensions(bad.width, bad.height).is_err());
    }
}

fn low_u8(v: usize) -> u8 {
    u8::try_from(v & 0xFF).unwrap()
}

#[test]
fn full_1080p_rgb_and_gray8_match_scalar_reference() {
    const PIXELS: usize = 1920 * 1080;

    let mut rgb = vec![0u8; PIXELS * 4];
    for i in 0..PIXELS {
        let o = i * 4;
        rgb[o] = low_u8(i);
        rgb[o + 1] = low_u8(i * 3);
        rgb[o + 2] = low_u8(i * 7);
        rgb[o + 3] = low_u8(i * 11);
    }
    convert_rgb_in_place(&mut rgb, true, 1).unwrap();
    for i in (0..PIXELS).step_by(97) {
        let o = i * 4;
        let a = (i * 11) & 0xFF;
        assert_eq!(rgb[o], low_u8((((i * 7) & 0xFF) * a + 127) / 255));
        assert_eq!(rgb[o + 1], low_u8((((i * 3) & 0xFF) * a + 127) / 255));
        assert_eq!(rgb[o + 2], low_u8(((i & 0xFF) * a + 127) / 255));
        assert_eq!(rgb[o + 3], low_u8(a));
    }

    let gray: Vec<u8> = (0..PIXELS).map(|i| low_u8(i * 13)).collect();
    let mut dst = vec![0u8; PIXELS * 4];
    convert_gray8_to_bgra8(&gray, PIXELS, &mut dst).unwrap();
    for i in (0..PIXELS).step_by(101) {
        let o = i * 4;
        assert_eq!(&dst[o..o + 4], &[gray[i], gray[i], gray[i], 255]);
    }
}

#[test]
fn full_1080p_nv12_matches_scalar_reference() {
    const W: usize = 1920;
    const H: usize = 1080;
    const PIXELS: usize = W * H;

    let mut dst = vec![0u8; PIXELS * 4];
    let mut nv12 = vec![0u8; PIXELS + PIXELS / 2];
    for (i, slot) in nv12[..PIXELS].iter_mut().enumerate() {
        *slot = low_u8(16 + ((i * 5) % 220));
    }
    for i in (PIXELS..nv12.len()).step_by(2) {
        nv12[i] = low_u8(32 + ((i * 3) % 192));
        nv12[i + 1] = low_u8(48 + ((i * 7) % 192));
    }
    convert_nv12_to_bgra8(&nv12, 1920, 1080, &mut dst).unwrap();
    for row in (0..H).step_by(17) {
        for col in (0..W).step_by(23) {
            let uv_idx = PIXELS + (row >> 1) * W + (col & !1);
            let expected = write_yuv_bt601(nv12[row * W + col], nv12[uv_idx], nv12[uv_idx + 1]);
            let o = (row * W + col) * 4;
            assert_eq!(&dst[o..o + 4], &expected);
        }
    }
}

#[test]
fn full_1080p_yuy2_matches_scalar_reference() {
    const PIXELS: usize = 1920 * 1080;

    let mut dst = vec![0u8; PIXELS * 4];
    let mut yuy2 = vec![0u8; PIXELS * 2];
    for i in (0..PIXELS).step_by(2) {
        let o = i * 2;
        yuy2[o] = low_u8(16 + ((i * 3) % 220));
        yuy2[o + 1] = low_u8(40 + ((i * 7) % 180));
        yuy2[o + 2] = low_u8(16 + (((i + 1) * 3) % 220));
        yuy2[o + 3] = low_u8(50 + ((i * 11) % 180));
    }
    convert_yuy2_to_bgra8(&yuy2, PIXELS, &mut dst).unwrap();
    for i in (0..PIXELS).step_by(131) {
        let pair_base = (i & !1) * 2;
        let expected = write_yuv_bt601(yuy2[i * 2], yuy2[pair_base + 1], yuy2[pair_base + 3]);
        let o = i * 4;
        assert_eq!(&dst[o..o + 4], &expected);
    }
}

#[test]
fn slot_warm_steady_state_never_changes_heap_len() {
    let mut slot = WebcamFrameSlot::new(30, false);
    let generation = slot.try_begin_start().unwrap();
    for idx in 0..10u64 {
        let req = CpuPublishRequest {
            generation,
            width: 64,
            height: 48,
            now_ns: idx * 40_000_000,
        };
        let ok = slot
            .publish_cpu_frame(req, |buf| {
                buf.fill(0x7F);
                Ok(())
            })
            .unwrap();
        assert!(ok);
        let (meta, bytes) = slot.take_cpu_front().unwrap();
        assert_eq!(meta.byte_len, 64 * 48 * 4);
        assert_eq!(bytes[0], 0x7F);
        slot.release_cpu_lease();
    }
}
