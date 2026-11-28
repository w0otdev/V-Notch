//! Naturally aligned ABI 2.2 PODs, legacy `#[repr(C, packed)]` edge PODs, and pointer validation helpers.

use std::mem::size_of;
use std::path::PathBuf;
use std::ptr;
use std::slice;

use vnotch_core::VnCoreError;
use vnotch_core::imaging::{
    CoreDetection, CoreRect, PaletteResult, SmtcThumbnailInputs, SubjectBounds,
};

use crate::abi::VnStatus;

// ---------------------------------------------------------------------------
// Legacy ABI 2.1 packed edge PODs (read_unaligned / write_unaligned ONLY)
// ---------------------------------------------------------------------------

/// Legacy packed palette struct (`18` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnPaletteResult {
    /// Primary red channel.
    pub primary_r: u8,
    /// Primary green channel.
    pub primary_g: u8,
    /// Primary blue channel.
    pub primary_b: u8,
    /// Primary alpha channel.
    pub primary_a: u8,
    /// Secondary red channel.
    pub secondary_r: u8,
    /// Secondary green channel.
    pub secondary_g: u8,
    /// Secondary blue channel.
    pub secondary_b: u8,
    /// Secondary alpha channel.
    pub secondary_a: u8,
    /// Accent red channel.
    pub accent_r: u8,
    /// Accent green channel.
    pub accent_g: u8,
    /// Accent blue channel.
    pub accent_b: u8,
    /// Accent alpha channel.
    pub accent_a: u8,
    /// Monotone flag (`0`/`1`).
    pub is_monotone: u8,
    /// Flat background flag (`0`/`1`).
    pub is_flat_bg: u8,
    /// Text red channel.
    pub text_r: u8,
    /// Text green channel.
    pub text_g: u8,
    /// Text blue channel.
    pub text_b: u8,
    /// Text alpha channel.
    pub text_a: u8,
}
const _: () = assert!(size_of::<VnPaletteResult>() == 18);

impl From<PaletteResult> for VnPaletteResult {
    fn from(v: PaletteResult) -> Self {
        Self {
            primary_r: v.primary_r,
            primary_g: v.primary_g,
            primary_b: v.primary_b,
            primary_a: v.primary_a,
            secondary_r: v.secondary_r,
            secondary_g: v.secondary_g,
            secondary_b: v.secondary_b,
            secondary_a: v.secondary_a,
            accent_r: v.accent_r,
            accent_g: v.accent_g,
            accent_b: v.accent_b,
            accent_a: v.accent_a,
            is_monotone: v.is_monotone,
            is_flat_bg: v.is_flat_bg,
            text_r: v.text_r,
            text_g: v.text_g,
            text_b: v.text_b,
            text_a: v.text_a,
        }
    }
}

/// Legacy packed crop rectangle (`16` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnCoreRect {
    /// X origin.
    pub x: i32,
    /// Y origin.
    pub y: i32,
    /// Rectangle width.
    pub width: i32,
    /// Rectangle height.
    pub height: i32,
}
const _: () = assert!(size_of::<VnCoreRect>() == 16);

impl From<CoreRect> for VnCoreRect {
    fn from(v: CoreRect) -> Self {
        Self {
            x: v.x,
            y: v.y,
            width: v.width,
            height: v.height,
        }
    }
}

impl From<VnCoreRect> for CoreRect {
    fn from(v: VnCoreRect) -> Self {
        Self {
            x: v.x,
            y: v.y,
            width: v.width,
            height: v.height,
        }
    }
}

/// Legacy packed detection (`24` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnCoreDetection {
    /// Left X.
    pub x1: f32,
    /// Top Y.
    pub y1: f32,
    /// Right X.
    pub x2: f32,
    /// Bottom Y.
    pub y2: f32,
    /// Confidence score.
    pub confidence: f32,
    /// COCO class ID.
    pub class_id: i32,
}
const _: () = assert!(size_of::<VnCoreDetection>() == 24);

impl From<CoreDetection> for VnCoreDetection {
    fn from(v: CoreDetection) -> Self {
        Self {
            x1: v.x1,
            y1: v.y1,
            x2: v.x2,
            y2: v.y2,
            confidence: v.confidence,
            class_id: v.class_id,
        }
    }
}

impl From<VnCoreDetection> for CoreDetection {
    fn from(v: VnCoreDetection) -> Self {
        Self {
            x1: v.x1,
            y1: v.y1,
            x2: v.x2,
            y2: v.y2,
            confidence: v.confidence,
            class_id: v.class_id,
        }
    }
}

/// Legacy packed subject bounds (`24` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnSubjectBounds {
    /// Normalized center X.
    pub center_x: f32,
    /// Normalized center Y.
    pub center_y: f32,
    /// Normalized width.
    pub width: f32,
    /// Normalized height.
    pub height: f32,
    /// Confidence score.
    pub confidence: f32,
    /// Class ID.
    pub class_id: i32,
}
const _: () = assert!(size_of::<VnSubjectBounds>() == 24);

impl From<SubjectBounds> for VnSubjectBounds {
    fn from(v: SubjectBounds) -> Self {
        Self {
            center_x: v.center_x,
            center_y: v.center_y,
            width: v.width,
            height: v.height,
            confidence: v.confidence,
            class_id: v.class_id,
        }
    }
}

/// Legacy packed SMTC thumbnail decision inputs (`19` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnSmtcThumbnailInputs {
    /// `YouTube`-like source flag.
    pub is_youtube_like_source: u8,
    /// `SoundCloud` source flag.
    pub is_soundcloud_source: u8,
    /// Browser or `YouTube` platform flag.
    pub is_browser_or_youtube_platform: u8,
    /// Browser session flag.
    pub is_browser_session: u8,
    /// Track changed flag.
    pub track_changed: u8,
    /// Browser session changed flag.
    pub browser_session_changed: u8,
    /// Verified `YouTube` thumbnail flag.
    pub has_verified_youtube_thumb: u8,
    /// Verified `SoundCloud` thumbnail flag.
    pub has_verified_soundcloud_thumb: u8,
    /// Likely `SoundCloud` artwork flag.
    pub likely_soundcloud_artwork: u8,
    /// Recent track change flag.
    pub recent_track_change: u8,
    /// Cached thumbnail null flag.
    pub cached_thumbnail_is_null: u8,
    /// Bitmap width.
    pub pixel_width: i32,
    /// Bitmap height.
    pub pixel_height: i32,
}
const _: () = assert!(size_of::<VnSmtcThumbnailInputs>() == 19);

impl From<VnSmtcThumbnailInputs> for SmtcThumbnailInputs {
    fn from(v: VnSmtcThumbnailInputs) -> Self {
        Self {
            is_youtube_like_source: v.is_youtube_like_source,
            is_soundcloud_source: v.is_soundcloud_source,
            is_browser_or_youtube_platform: v.is_browser_or_youtube_platform,
            is_browser_session: v.is_browser_session,
            track_changed: v.track_changed,
            browser_session_changed: v.browser_session_changed,
            has_verified_youtube_thumb: v.has_verified_youtube_thumb,
            has_verified_soundcloud_thumb: v.has_verified_soundcloud_thumb,
            likely_soundcloud_artwork: v.likely_soundcloud_artwork,
            recent_track_change: v.recent_track_change,
            cached_thumbnail_is_null: v.cached_thumbnail_is_null,
            _reserved: 0,
            pixel_width: v.pixel_width,
            pixel_height: v.pixel_height,
        }
    }
}

// ---------------------------------------------------------------------------
// ABI 2.2 Naturally Aligned #[repr(C)] Request / Result Structs
// ---------------------------------------------------------------------------

/// Configuration request for `vn_smartcrop_engine_create` (`40` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnSmartCropEngineConfig {
    /// UTF-8 model file path (`yolox_nano.onnx`).
    pub model_utf8: *const u8,
    /// Byte length of `model_utf8`.
    pub model_len: u32,
    /// Explicit alignment padding (`0`).
    #[allow(clippy::pub_underscore_fields, reason = "Explicit ABI alignment field")]
    pub _pad0: u32,
    /// UTF-8 directory containing `onnxruntime.dll`.
    pub runtime_dir_utf8: *const u8,
    /// Byte length of `runtime_dir_utf8`.
    pub runtime_dir_len: u32,
    /// Idle session eviction timeout in milliseconds (`5000` when `0`).
    pub idle_timeout_ms: u32,
    /// Maximum FIFO/LRU cache entry count (`24` when `0`).
    pub max_cache_entries: u32,
    /// Non-zero to prefer DirectML execution provider.
    pub prefer_dml: u8,
    /// Explicit ABI reserved padding bytes.
    #[allow(clippy::pub_underscore_fields, reason = "Explicit ABI alignment field")]
    pub _reserved: [u8; 3],
}
const _: () = assert!(size_of::<VnSmartCropEngineConfig>() == 40);

/// UTF-8 session creation request for `vn_smartcrop_session_create_req` (`32` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnSmartCropSessionCreateReq {
    /// UTF-8 model file path.
    pub model_utf8: *const u8,
    /// Byte length of `model_utf8`.
    pub model_len: u32,
    /// Explicit alignment padding.
    #[allow(clippy::pub_underscore_fields, reason = "Explicit ABI alignment field")]
    pub _pad0: u32,
    /// UTF-8 directory containing `onnxruntime.dll`.
    pub directory_utf8: *const u8,
    /// Byte length of `directory_utf8`.
    pub directory_len: u32,
    /// Non-zero to prefer DirectML execution provider.
    pub prefer_dml: u8,
    /// Explicit reserved alignment padding.
    #[allow(clippy::pub_underscore_fields, reason = "Explicit ABI alignment field")]
    pub _reserved: [u8; 3],
}
const _: () = assert!(size_of::<VnSmartCropSessionCreateReq>() == 32);

/// Direct inference request for `vn_smartcrop_session_infer_req` (`40` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnSmartCropInferReq {
    /// Source BGRA32 pixel buffer.
    pub pixels: *const u8,
    /// Byte length of `pixels`.
    pub length: i32,
    /// Source width in pixels.
    pub width: i32,
    /// Source height in pixels.
    pub height: i32,
    /// Source row stride in bytes.
    pub stride: i32,
    /// Output detection slice (`>= 3549` elements).
    pub detections: *mut CoreDetection,
    /// Output capacity in `CoreDetection` elements.
    pub capacity: i32,
    /// Explicit tail alignment padding.
    #[allow(clippy::pub_underscore_fields, reason = "Explicit ABI alignment field")]
    pub _pad: i32,
}
const _: () = assert!(size_of::<VnSmartCropInferReq>() == 40);

/// Subject-bounds analysis request for `vn_smartcrop_engine_analyze_bgra32` (`64` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnSmartCropAnalyzeReq {
    /// Source BGRA32 pixel buffer.
    pub pixels: *const u8,
    /// Byte length of `pixels`.
    pub byte_len: u32,
    /// Image width in pixels.
    pub width: i32,
    /// Image height in pixels.
    pub height: i32,
    /// Row stride in bytes.
    pub stride: i32,
    /// Artwork FNV-1a fingerprint.
    pub artwork_fingerprint: u64,
    /// Optional parent artwork fingerprint (`0` if none).
    pub parent_fingerprint: u64,
    /// Parent crop X offset.
    pub crop_x: i32,
    /// Parent crop Y offset.
    pub crop_y: i32,
    /// Parent crop width.
    pub crop_width: i32,
    /// Parent crop height.
    pub crop_height: i32,
    /// Non-zero when parent crop metadata is active.
    pub has_parent_crop: u8,
    /// Explicit alignment padding.
    #[allow(clippy::pub_underscore_fields, reason = "Explicit ABI alignment field")]
    pub _reserved: [u8; 7],
}
const _: () = assert!(size_of::<VnSmartCropAnalyzeReq>() == 64);

/// Crop request for `vn_smartcrop_engine_crop_bgra32` (`72` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnSmartCropRequest {
    /// Embedded image geometry and cache fingerprint metadata.
    pub analyze: VnSmartCropAnalyzeReq,
    /// Target square crop dimension.
    pub target_square_size: i32,
    /// Non-zero to enable ONNX object detection.
    pub use_object_detection: u8,
    /// Crop mode (`0 = GetSmartCropRect`, `1 = Analyze`).
    pub mode: u8,
    /// Explicit alignment padding.
    #[allow(clippy::pub_underscore_fields, reason = "Explicit ABI alignment field")]
    pub _reserved: [u8; 2],
}
const _: () = assert!(size_of::<VnSmartCropRequest>() == 72);

/// Color and palette request for `vn_dicolor_*_v2` (`88` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnColorRequest {
    /// Operation selector (`0..=10`).
    pub op: u32,
    /// Image width.
    pub width: i32,
    /// Image height.
    pub height: i32,
    /// Image stride in bytes.
    pub stride: i32,
    /// Byte length of pixel buffer.
    pub byte_len: i32,
    /// Pixel count for brightness dim.
    pub pixel_count: i32,
    /// Read-only BGRA pixel pointer.
    pub pixels: *const u8,
    /// Mutable BGRA pixel pointer for in-place lyrics brightening.
    pub mut_pixels: *mut u8,
    /// Crop `left` or HSL `h`.
    pub left_or_h: f64,
    /// Crop `top` or HSL `s` / boost.
    pub top_or_s: f64,
    /// Crop `right` or HSL `l`.
    pub right_or_l: f64,
    /// Crop `bottom` or contrast `min_ratio`.
    pub bottom_or_ratio: f64,
    /// First RGBA packed `u32` (`r | (g << 8) | (b << 16) | (a << 24)`).
    pub color1_rgba: u32,
    /// Second RGBA packed `u32`.
    pub color2_rgba: u32,
    /// Empty-rect flag for `ClampCrop`.
    pub is_empty: u8,
    /// Explicit alignment padding.
    #[allow(clippy::pub_underscore_fields, reason = "Explicit ABI alignment field")]
    pub _reserved: [u8; 7],
}
const _: () = assert!(size_of::<VnColorRequest>() == 88);

/// Scalar/color output struct for `vn_dicolor_*_v2` (`32` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VnColorResult {
    /// Primary `f64` output (`h`, `opacity`, `dim`, `luminance`, or `contrast_ratio`).
    pub f0: f64,
    /// Secondary `f64` output (`s`).
    pub f1: f64,
    /// Tertiary `f64` output (`l`).
    pub f2: f64,
    /// Red output byte.
    pub r: u8,
    /// Green output byte.
    pub g: u8,
    /// Blue output byte.
    pub b: u8,
    /// Alpha output byte.
    pub a: u8,
    /// Boolean flag output (`valid` / `modified`).
    pub flag: u8,
    /// Explicit alignment padding.
    #[allow(clippy::pub_underscore_fields, reason = "Explicit ABI alignment field")]
    pub _reserved: [u8; 3],
}
const _: () = assert!(size_of::<VnColorResult>() == 32);

/// Blur request for `vn_blur_process_bgra32_v2` (`80` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnBlurRequest {
    /// Background BGRA buffer.
    pub background: *mut u8,
    /// Subject layer BGRA buffer (for modes `1` and `6`).
    pub subject_layer: *mut u8,
    /// Scratch BGRA buffer.
    pub scratch: *mut u8,
    /// Image width in pixels.
    pub width: i32,
    /// Image height in pixels.
    pub height: i32,
    /// Row stride in bytes.
    pub stride: i32,
    /// Total pixel byte length (`Darken`/`Brighten`).
    pub byte_len: i32,
    /// Background / box blur radius.
    pub bg_radius: i32,
    /// Subject blur radius.
    pub sub_radius: i32,
    /// Blur pass count.
    pub passes: i32,
    /// Blur mode (`0..=6`).
    pub mode: u32,
    /// Background darken multiplier.
    pub bg_darken: f32,
    /// Subject brighten multiplier.
    pub sub_brighten: f32,
    /// Normalized subject center X.
    pub center_x: f32,
    /// Normalized subject center Y.
    pub center_y: f32,
    /// Normalized subject width.
    pub sub_width: f32,
    /// Normalized subject height.
    pub sub_height: f32,
}
const _: () = assert!(size_of::<VnBlurRequest>() == 80);

/// Artwork detection and fingerprint request (`40` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnArtworkDetectRequest {
    /// Source pixel pointer.
    pub pixels: *const u8,
    /// Byte length of `pixels`.
    pub byte_len: i32,
    /// Full or sample width in pixels.
    pub width: i32,
    /// Full or sample height in pixels.
    pub height: i32,
    /// Row stride or sampled source width.
    pub stride: i32,
    /// Sampled width (fingerprint / frame mode).
    pub sampled_width: i32,
    /// Sampled height (fingerprint / frame mode).
    pub sampled_height: i32,
    /// Mode (`0 = WhiteFrame`, `1 = AnyFrame`, `2 = IconCropBounds`, `3 = Fingerprint`).
    pub mode: u32,
    /// Alpha threshold for `IconCropBounds`.
    pub alpha_threshold: u8,
    /// Explicit alignment padding.
    #[allow(clippy::pub_underscore_fields, reason = "Explicit ABI alignment field")]
    pub _reserved: [u8; 3],
}
const _: () = assert!(size_of::<VnArtworkDetectRequest>() == 40);

/// Thumbnail evaluation request (`40` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnThumbnailEvalRequest {
    /// Source `24x24` BGRA pixels (`null` allowed when checking SMTC decision only).
    pub pixels: *const u8,
    /// Byte length of `pixels`.
    pub buf_len: i32,
    /// Pixel count (`576`).
    pub pixel_count: i32,
    /// Reject simple solid icons flag (`0`/`1`).
    pub reject_simple_color_icons: u8,
    /// Explicit alignment padding.
    #[allow(clippy::pub_underscore_fields, reason = "Explicit ABI alignment field")]
    pub _reserved: [u8; 3],
    /// SMTC metadata flags.
    pub smtc: SmtcThumbnailInputs,
}
const _: () = assert!(size_of::<VnThumbnailEvalRequest>() == 40);

// ---------------------------------------------------------------------------
// Boundary Validation & Error Mapping
// ---------------------------------------------------------------------------

#[allow(
    clippy::needless_pass_by_value,
    reason = "Adapter callback passed directly to Result::map_err(core_err)"
)]
pub(crate) fn core_err(err: VnCoreError) -> VnStatus {
    VnStatus::from(&err)
}

pub(crate) fn pos_usize(v: i32) -> Result<usize, VnStatus> {
    usize::try_from(v).map_err(|_| VnStatus::InvalidArg)
}

pub(crate) fn buffers_overlap(a: (*const u8, usize), b: (*const u8, usize)) -> bool {
    if a.1 == 0 || b.1 == 0 {
        return false;
    }
    let a_start = a.0.addr();
    let b_start = b.0.addr();
    let (Some(a_end), Some(b_end)) = (a_start.checked_add(a.1), b_start.checked_add(b.1)) else {
        return true;
    };
    a_start < b_end && b_start < a_end
}

pub(crate) fn ensure_disjoint_slices(bufs: &[(*const u8, usize)]) -> Result<(), VnStatus> {
    for (i, &lhs) in bufs.iter().enumerate() {
        for &rhs in &bufs[i + 1..] {
            if buffers_overlap(lhs, rhs) {
                return Err(VnStatus::InvalidArg);
            }
        }
    }
    Ok(())
}

pub(crate) unsafe fn read_aligned<T: Copy>(p: *const T) -> Result<T, VnStatus> {
    if p.is_null() || !p.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `p` was verified non-null and aligned for `T`.
    Ok(unsafe { ptr::read(p) })
}

pub(crate) unsafe fn write_aligned<T>(p: *mut T, value: T) -> Result<(), VnStatus> {
    if p.is_null() || !p.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `p` was verified non-null and aligned for `T`.
    unsafe { ptr::write(p, value) };
    Ok(())
}

pub(crate) unsafe fn validate_aligned_out<T>(p: *mut T) -> Result<(), VnStatus> {
    if p.is_null() || !p.is_aligned() {
        Err(VnStatus::InvalidArg)
    } else {
        Ok(())
    }
}

pub(crate) unsafe fn slice_from_raw<'a, T>(p: *const T, count: usize) -> Result<&'a [T], VnStatus> {
    if count == 0 {
        return Ok(&[]);
    }
    if p.is_null() || !p.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `p` is non-null, properly aligned, and caller warrants `count` initialized `T` elements.
    Ok(unsafe { slice::from_raw_parts(p, count) })
}

pub(crate) unsafe fn mut_slice_from_raw<'a, T>(
    p: *mut T,
    count: usize,
) -> Result<&'a mut [T], VnStatus> {
    if count == 0 {
        return Ok(&mut []);
    }
    if p.is_null() || !p.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `p` is non-null, properly aligned, and exclusively writable for `count` `T` elements.
    Ok(unsafe { slice::from_raw_parts_mut(p, count) })
}

pub(crate) unsafe fn utf8_path_from_raw(p: *const u8, len: u32) -> Result<PathBuf, VnStatus> {
    if p.is_null() || len == 0 {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `p` is non-null and points to `len` readable bytes from caller.
    let bytes = unsafe { slice::from_raw_parts(p, len as usize) };
    let text = std::str::from_utf8(bytes).map_err(|_| VnStatus::InvalidArg)?;
    if text.is_empty() || text.contains('\0') {
        return Err(VnStatus::InvalidArg);
    }
    Ok(PathBuf::from(text))
}
