//! Pure safe imaging, color extraction, blur, artwork analysis, and `SmartCrop` domain logic.

pub mod artwork;
pub mod blur;
pub mod oklab;
pub mod palette;
pub mod pipeline;
pub mod smartcrop;

/// Naturally aligned extracted color palette (`18` bytes, matches ABI 2.2 `PaletteResult`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaletteResult {
    /// Primary color red channel.
    pub primary_r: u8,
    /// Primary color green channel.
    pub primary_g: u8,
    /// Primary color blue channel.
    pub primary_b: u8,
    /// Primary color alpha channel.
    pub primary_a: u8,
    /// Secondary color red channel.
    pub secondary_r: u8,
    /// Secondary color green channel.
    pub secondary_g: u8,
    /// Secondary color blue channel.
    pub secondary_b: u8,
    /// Secondary color alpha channel (`0` if absent).
    pub secondary_a: u8,
    /// Accent color red channel.
    pub accent_r: u8,
    /// Accent color green channel.
    pub accent_g: u8,
    /// Accent color blue channel.
    pub accent_b: u8,
    /// Accent color alpha channel.
    pub accent_a: u8,
    /// Non-zero when the image is predominantly monochrome/achromatic.
    pub is_monotone: u8,
    /// Non-zero when one dominant hue overwhelms the secondary palette.
    pub is_flat_bg: u8,
    /// Recommended contrasting text red channel (`0` or `255`).
    pub text_r: u8,
    /// Recommended contrasting text green channel (`0` or `255`).
    pub text_g: u8,
    /// Recommended contrasting text blue channel (`0` or `255`).
    pub text_b: u8,
    /// Recommended contrasting text alpha channel (`255`).
    pub text_a: u8,
}

const _: () = assert!(size_of::<PaletteResult>() == 18);

impl Default for PaletteResult {
    fn default() -> Self {
        Self {
            primary_r: 30,
            primary_g: 30,
            primary_b: 30,
            primary_a: 255,
            secondary_r: 0,
            secondary_g: 0,
            secondary_b: 0,
            secondary_a: 0,
            accent_r: 0,
            accent_g: 0,
            accent_b: 0,
            accent_a: 0,
            is_monotone: 1,
            is_flat_bg: 0,
            text_r: 255,
            text_g: 255,
            text_b: 255,
            text_a: 255,
        }
    }
}

/// Naturally aligned integer rectangle (`16` bytes, matches ABI 2.2 `CoreRect`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CoreRect {
    /// Left pixel coordinate.
    pub x: i32,
    /// Top pixel coordinate.
    pub y: i32,
    /// Rectangle width in pixels.
    pub width: i32,
    /// Rectangle height in pixels.
    pub height: i32,
}

const _: () = assert!(size_of::<CoreRect>() == 16);

/// Naturally aligned YOLOX object detection (`24` bytes, matches ABI 2.2 `CoreDetection`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CoreDetection {
    /// Left bounding-box coordinate in source image pixels.
    pub x1: f32,
    /// Top bounding-box coordinate in source image pixels.
    pub y1: f32,
    /// Right bounding-box coordinate in source image pixels.
    pub x2: f32,
    /// Bottom bounding-box coordinate in source image pixels.
    pub y2: f32,
    /// Combined objectness * class confidence in `[0.0, 1.0]`.
    pub confidence: f32,
    /// COCO class index (`0` = person).
    pub class_id: i32,
}

const _: () = assert!(size_of::<CoreDetection>() == 24);

/// Naturally aligned normalized subject bounds (`24` bytes, matches ABI 2.2 `SubjectBounds`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SubjectBounds {
    /// Normalized horizontal center in `[0.0, 1.0]`.
    pub center_x: f32,
    /// Normalized vertical center in `[0.0, 1.0]`.
    pub center_y: f32,
    /// Normalized subject width in `[0.0, 1.0]`.
    pub width: f32,
    /// Normalized subject height in `[0.0, 1.0]`.
    pub height: f32,
    /// Detection or saliency confidence in `[0.0, 1.0]`.
    pub confidence: f32,
    /// COCO class index (`0` = person / saliency fallback).
    pub class_id: i32,
}

const _: () = assert!(size_of::<SubjectBounds>() == 24);

/// Naturally aligned SMTC thumbnail decision inputs (`20` bytes, matches ABI 2.2).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SmtcThumbnailInputs {
    /// Non-zero when the media source is `YouTube` or a `YouTube`-like web player.
    pub is_youtube_like_source: u8,
    /// Non-zero when the media source is `SoundCloud`.
    pub is_soundcloud_source: u8,
    /// Non-zero when the platform is a browser or `YouTube` app.
    pub is_browser_or_youtube_platform: u8,
    /// Non-zero when the active session originates from a web browser.
    pub is_browser_session: u8,
    /// Non-zero when the track changed on this update.
    pub track_changed: u8,
    /// Non-zero when the active browser session changed on this update.
    pub browser_session_changed: u8,
    /// Non-zero when a verified `YouTube` thumbnail is already available.
    pub has_verified_youtube_thumb: u8,
    /// Non-zero when a verified `SoundCloud` thumbnail is already available.
    pub has_verified_soundcloud_thumb: u8,
    /// Non-zero when heuristics indicate valid `SoundCloud` artwork.
    pub likely_soundcloud_artwork: u8,
    /// Non-zero when a track change occurred recently.
    pub recent_track_change: u8,
    /// Non-zero when the cached thumbnail is currently null.
    pub cached_thumbnail_is_null: u8,
    /// Explicit zero padding before 4-byte aligned integer dimensions.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching ABI 2.2 C# StructLayout"
    )]
    pub _reserved: u8,
    /// Candidate thumbnail pixel width.
    pub pixel_width: i32,
    /// Candidate thumbnail pixel height.
    pub pixel_height: i32,
}

const _: () = assert!(size_of::<SmtcThumbnailInputs>() == 20);

/// Decision returned by [`artwork::decide_smtc_thumbnail`].
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtcThumbnailDecision {
    /// Reject the candidate thumbnail immediately.
    Reject = 0,
    /// Accept the candidate thumbnail.
    Accept = 1,
    /// Skip updating with this candidate while awaiting a better source.
    Skip = 2,
}

/// Result of icon opaque-bounds scanning via [`artwork::icon_crop_bounds`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IconCropBounds {
    /// Computed crop rectangle (with 4% padding, clamped to image bounds).
    pub crop: CoreRect,
    /// True if at least one pixel exceeded `alpha_threshold`.
    pub has_opaque: bool,
    /// True if the padded opaque bounds are smaller than the full image.
    pub should_crop: bool,
}
