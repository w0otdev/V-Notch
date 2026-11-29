//! Pure safe M13 webcam pixel conversion, plane validation, and frame-slot state machines.
//!
//! All pixel kernels (`convert_rgb_in_place`, `convert_gray8_to_bgra8`, `convert_nv12_to_bgra8`,
//! `convert_yuy2_to_bgra8`, `convert_rgb24_to_bgra8`), strided plane validators, and ping-pong
//! frame-slot state live here with `#![forbid(unsafe_code)]`.

pub mod pixels;
pub mod plane;
pub mod slot;

use crate::error::VnCoreError;

pub use pixels::{
    convert_gray8_to_bgra8, convert_nv12_to_bgra8, convert_rgb_in_place, convert_rgb24_to_bgra8,
    convert_yuy2_to_bgra8, premultiply_channel, write_yuv_bt601,
};
pub use plane::{
    PlaneCopyParams, PlaneDesc, ValidatedPlane, copy_validated_plane, validate_gpu_dimensions,
    validate_nv12_bounds, validate_packed_plane, validate_surface_write_args,
};
pub use slot::{
    CapturePhase, CpuFrameMeta, CpuPublishRequest, FrameSlotState, StartOutcome, WebcamFrameSlot,
    WebcamLifecycleSnapshot, compute_frame_capacity,
};

/// Maximum pixel count addressable with signed `i32` BGRA byte offsets (`i32::MAX / 4`).
pub const MAX_PIXELS: i32 = i32::MAX / 4;

/// Maximum width or height accepted by GPU surface interop (`8192`).
pub const MAX_GPU_DIMENSION: i32 = 8192;

/// Default maximum width for preview capture reader negotiation (`640`).
pub const DEFAULT_PREVIEW_MAX_WIDTH: u32 = 640;

/// Default maximum height for preview capture reader negotiation (`480`).
pub const DEFAULT_PREVIEW_MAX_HEIGHT: u32 = 480;

/// Default capture frame-rate cap (`30 fps`).
pub const DEFAULT_TARGET_FPS: u32 = 30;

/// Pixel formats supported by pure-Rust converters and plane validation.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebcamPixelFormat {
    /// 32-bit BGRA (`B, G, R, A`).
    Bgra8 = 0,
    /// 32-bit RGBA (`R, G, B, A`).
    Rgba8 = 1,
    /// 8-bit grayscale luminance (`Y`).
    Gray8 = 2,
    /// 4:2:0 semi-planar YUV (`Y` plane followed by interleaved `UV` plane).
    Nv12 = 3,
    /// 4:2:2 packed YUV (`Y0, U, Y1, V`).
    Yuy2 = 4,
    /// 24-bit packed RGB (`R, G, B`).
    Rgb24 = 5,
    /// 24-bit packed BGR (`B, G, R`).
    Bgr24 = 6,
}

impl TryFrom<u32> for WebcamPixelFormat {
    type Error = VnCoreError;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Bgra8),
            1 => Ok(Self::Rgba8),
            2 => Ok(Self::Gray8),
            3 => Ok(Self::Nv12),
            4 => Ok(Self::Yuy2),
            5 => Ok(Self::Rgb24),
            6 => Ok(Self::Bgr24),
            _ => Err(VnCoreError::InvalidArg("unsupported webcam pixel format")),
        }
    }
}

/// Alpha interpretation matching WinRT `BitmapAlphaMode`.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebcamAlphaMode {
    /// RGB channels are already premultiplied by alpha (`0`).
    Premultiplied = 0,
    /// RGB channels are straight/unpremultiplied (`1`).
    Straight = 1,
    /// Alpha channel is ignored and forced to `0xFF` (`2`).
    Ignore = 2,
}

impl WebcamAlphaMode {
    /// Converts a raw WinRT `BitmapAlphaMode` integer if recognized.
    #[must_use]
    pub const fn from_raw(value: i32) -> Option<Self> {
        match value {
            0 => Some(Self::Premultiplied),
            1 => Some(Self::Straight),
            2 => Some(Self::Ignore),
            _ => None,
        }
    }
}

/// Frame acquisition outcome reported by `vn_webcam_acquire_frame`.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebcamFrameKind {
    /// No new frame is ready.
    None = 0,
    /// GPU copy was queued and its completion query is still pending (`S_FALSE`).
    Pending = 1,
    /// GPU surface was blitted into the persistent D3D9 render target.
    GpuReady = 2,
    /// CPU BGRA8 frame is ready (uploaded to presenter or copied to caller buffer).
    CpuReady = 3,
    /// GPU path was disabled or failed; session fell back to CPU delivery.
    Fallback = 4,
}

/// Computes preview reader target dimensions capped to `(max_width, max_height)` with even alignment.
///
/// Returns `Ok(None)` when the camera's native dimensions already fit within the preview cap.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if any dimension is `0`.
pub fn compute_preview_dimensions(
    width: u32,
    height: u32,
    max_width: u32,
    max_height: u32,
) -> Result<Option<(u32, u32)>, VnCoreError> {
    if width == 0 || height == 0 || max_width == 0 || max_height == 0 {
        return Err(VnCoreError::InvalidArg(
            "preview dimensions must be positive",
        ));
    }
    if width <= max_width && height <= max_height {
        return Ok(None);
    }
    let scale =
        (f64::from(max_width) / f64::from(width)).min(f64::from(max_height) / f64::from(height));
    let raw_w = (f64::from(width) * scale).round_ties_even();
    let raw_h = (f64::from(height) * scale).round_ties_even();
    let target_w = round_positive_even(raw_w, max_width);
    let target_h = round_positive_even(raw_h, max_height);
    Ok(Some((target_w, target_h)))
}

fn round_positive_even(scaled: f64, cap: u32) -> u32 {
    let clamped = if scaled.is_finite() {
        scaled.clamp(1.0, f64::from(cap))
    } else {
        1.0
    };
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to [1.0, cap as f64] finite non-negative integer range"
    )]
    let int_val = clamped as u32;
    let rounded = int_val.max(1).saturating_add(1) & !1u32;
    if cap >= 2 {
        rounded.min(cap & !1u32)
    } else {
        rounded
    }
}

#[cfg(test)]
pub(super) fn miri_safe_proptest_config() -> proptest::test_runner::Config {
    #[cfg(miri)]
    {
        proptest::test_runner::Config {
            cases: 8,
            failure_persistence: None,
            ..proptest::test_runner::Config::default()
        }
    }
    #[cfg(not(miri))]
    {
        proptest::test_runner::Config::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_dimensions_preserve_small_and_round_large_even() {
        assert_eq!(
            compute_preview_dimensions(640, 480, 640, 480).unwrap(),
            None
        );
        assert_eq!(
            compute_preview_dimensions(320, 240, 640, 480).unwrap(),
            None
        );
        assert_eq!(
            compute_preview_dimensions(1920, 1080, 640, 480).unwrap(),
            Some((640, 360))
        );
        assert_eq!(
            compute_preview_dimensions(1280, 960, 640, 480).unwrap(),
            Some((640, 480))
        );
        assert_eq!(
            compute_preview_dimensions(1001, 1001, 640, 480).unwrap(),
            Some((480, 480))
        );
        assert_eq!(
            compute_preview_dimensions(1000, 500, 641, 481).unwrap(),
            Some((640, 320))
        );
        assert_eq!(
            compute_preview_dimensions(1000, 1000, 5, 3).unwrap(),
            Some((4, 2))
        );
        assert_eq!(
            compute_preview_dimensions(1000, 500, 5, 3).unwrap(),
            Some((4, 2))
        );
        assert!(compute_preview_dimensions(0, 480, 640, 480).is_err());
        assert!(compute_preview_dimensions(640, 0, 640, 480).is_err());
        assert!(compute_preview_dimensions(640, 480, 0, 480).is_err());
    }

    #[test]
    fn pixel_format_and_alpha_mode_conversions() {
        assert_eq!(
            WebcamPixelFormat::try_from(0).unwrap(),
            WebcamPixelFormat::Bgra8
        );
        assert_eq!(
            WebcamPixelFormat::try_from(6).unwrap(),
            WebcamPixelFormat::Bgr24
        );
        assert!(WebcamPixelFormat::try_from(7).is_err());
        assert_eq!(
            WebcamAlphaMode::from_raw(0),
            Some(WebcamAlphaMode::Premultiplied)
        );
        assert_eq!(
            WebcamAlphaMode::from_raw(1),
            Some(WebcamAlphaMode::Straight)
        );
        assert_eq!(WebcamAlphaMode::from_raw(2), Some(WebcamAlphaMode::Ignore));
        assert_eq!(WebcamAlphaMode::from_raw(3), None);
    }
}
