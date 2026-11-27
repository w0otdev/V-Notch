//! Notification banner geometry metrics, avatar initials extraction, and BGRA8 icon crop bounds.

use serde::{Deserialize, Serialize};

use crate::error::VnCoreError;

const fn is_unicode_ws(ch: char) -> bool {
    matches!(
        ch,
        '\t'..='\r'
            | ' '
            | '\u{0085}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

/// Inputs for [`compute_banner_metrics`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BannerMetricsInput {
    /// Collapsed notch width in DIPs.
    pub collapsed_width: f64,
    /// Collapsed notch height in DIPs.
    pub collapsed_height: f64,
    /// Expanded notch width in DIPs.
    pub expanded_width: f64,
    /// Collapsed corner radius in DIPs.
    pub corner_radius_collapsed: f64,
    /// Expanded corner radius in DIPs.
    pub corner_radius_expanded: f64,
    /// Whether Dynamic Island visual mode is active.
    pub is_dynamic_island: bool,
    /// Whether reduced-motion animation timing is enabled.
    pub reduce_motion: bool,
    /// Configured banner auto-dismiss duration in milliseconds.
    pub configured_duration_ms: i32,
    /// Title length in UTF-16 code units.
    pub title_len: i32,
    /// Body length in UTF-16 code units.
    pub body_len: i32,
    /// Whether the normalized body contains a newline.
    pub has_newline_in_body: bool,
}

/// Computed layout and animation timing metrics for an app notification banner.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BannerMetrics {
    /// Target banner width in DIPs.
    pub target_width: f64,
    /// Target banner height in DIPs.
    pub target_height: f64,
    /// Target banner corner radius in DIPs.
    pub target_corner_radius: f64,
    /// Container morph animation duration in milliseconds.
    pub morph_duration_ms: i32,
    /// Content fade animation duration in milliseconds.
    pub content_fade_ms: i32,
    /// Auto-dismiss duration in milliseconds (`1500..=15000`).
    pub dismiss_duration_ms: i32,
    /// Whether a body line is present.
    pub has_body: bool,
    /// Whether the body wraps across multiple lines.
    pub is_multiline_body: bool,
}

const fn sanitize_dim(val: f64, min_exclusive: f64, fallback: f64) -> f64 {
    if val.is_finite() && val > min_exclusive {
        val
    } else {
        fallback
    }
}

/// Computes target dimensions, corner radius, and animation timings for a notification banner.
#[must_use]
pub fn compute_banner_metrics(input: BannerMetricsInput) -> BannerMetrics {
    let cw = sanitize_dim(input.collapsed_width, 100.0, 230.0);
    let ch = sanitize_dim(input.collapsed_height, 20.0, 34.0);
    let ew = sanitize_dim(input.expanded_width, 320.0, 580.0);
    let cr_exp = sanitize_dim(input.corner_radius_expanded, 8.0, 20.0);

    let has_body = input.body_len > 0;
    let multiline_body = has_body && (input.has_newline_in_body || input.body_len > 46);
    let max_banner_w = (ew - 32.0).max(388.0);
    let target_width = (cw * 1.76).max(404.0).clamp(388.0, max_banner_w.min(436.0));
    let island_extra_h = if input.is_dynamic_island { 4.0 } else { 0.0 };
    let pad_h = match (has_body, multiline_body) {
        (_, true) => 70.0,
        (true, false) => 58.0,
        (false, false) => 54.0,
    };
    let (cr_min, cr_max) = if input.is_dynamic_island {
        (22.0, 26.0)
    } else {
        (20.0, 24.0)
    };
    let raw_ms = if input.configured_duration_ms > 0 {
        input.configured_duration_ms
    } else {
        5_000
    };

    BannerMetrics {
        target_width,
        target_height: (ch + pad_h + island_extra_h).max(90.0),
        target_corner_radius: (cr_exp + 2.0).clamp(cr_min, cr_max),
        morph_duration_ms: if input.reduce_motion { 120 } else { 380 },
        content_fade_ms: if input.reduce_motion { 90 } else { 240 },
        dismiss_duration_ms: raw_ms.clamp(1_500, 15_000),
        has_body,
        is_multiline_body: multiline_body,
    }
}

const fn to_upper_ascii(ch: char) -> char {
    if ch.is_ascii_lowercase() {
        ch.to_ascii_uppercase()
    } else {
        ch
    }
}

const fn is_word_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch as u32, 0x00C0..=0x1EFF)
}

#[derive(Default)]
struct InitialsScan {
    first_word_ch: Option<char>,
    second_word_ch: Option<char>,
    first_word_second_ch: Option<char>,
    camel_second_ch: Option<char>,
    in_word: bool,
    word_index: u32,
}

impl InitialsScan {
    fn step(&mut self, ch: char) {
        if is_word_char(ch) {
            if !self.in_word {
                self.in_word = true;
                self.word_index += 1;
                if self.word_index == 1 {
                    self.first_word_ch = Some(to_upper_ascii(ch));
                } else if self.word_index == 2 && self.second_word_ch.is_none() {
                    self.second_word_ch = Some(to_upper_ascii(ch));
                }
            } else if self.word_index == 1 {
                self.first_word_second_ch
                    .get_or_insert_with(|| to_upper_ascii(ch));
                if ch.is_ascii_uppercase() {
                    self.camel_second_ch.get_or_insert(ch);
                }
            }
        } else if matches!(ch, ' ' | '\t' | '-' | '_' | '.') {
            self.in_word = false;
        }
    }
}

fn extract_two_initials(text: &str) -> String {
    let trimmed = text.trim_matches(is_unicode_ws);
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.eq_ignore_ascii_case("antigravity") {
        return "AG".to_owned();
    }
    let mut scan = InitialsScan::default();
    for ch in trimmed.chars() {
        scan.step(ch);
    }
    let Some(first) = scan.first_word_ch else {
        return String::new();
    };
    let mut out = String::with_capacity(4);
    out.push(first);
    if let Some(second) = scan
        .second_word_ch
        .or(scan.camel_second_ch)
        .or(scan.first_word_second_ch)
    {
        out.push(second);
    }
    out
}

fn is_sender_name_title(title: &str, app_name: &str) -> bool {
    let u16_len: usize = title.chars().map(char::len_utf16).sum();
    if title.is_empty() || u16_len > 28 || title.eq_ignore_ascii_case(app_name) {
        return false;
    }
    let mut words = 0u32;
    let mut in_word = false;
    for ch in title.chars() {
        if matches!(ch, ':' | '?' | '!' | ';' | '/' | '\\') {
            return false;
        }
        if ch == ' ' || ch == '\t' {
            in_word = false;
        } else if !in_word {
            in_word = true;
            words += 1;
        }
    }
    (2..=3).contains(&words)
}

/// Extracts 1- or 2-character avatar initials from `title` or `app_name` (fallback `"VN"`).
#[must_use]
pub fn extract_initials(title: &str, app_name: &str) -> String {
    let title_trimmed = title.trim_matches(is_unicode_ws);
    let app_trimmed = app_name.trim_matches(is_unicode_ws);

    let source = if is_sender_name_title(title_trimmed, app_trimmed) {
        title_trimmed
    } else if !app_trimmed.is_empty() {
        app_trimmed
    } else {
        title_trimmed
    };

    let initials = extract_two_initials(source);
    if initials.is_empty() {
        "VN".to_owned()
    } else {
        initials
    }
}

/// Pixel bounding rectangle in BGRA8 image coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IconCropRect {
    /// Left X coordinate in pixels.
    pub x: i32,
    /// Top Y coordinate in pixels.
    pub y: i32,
    /// Bounding box width in pixels.
    pub width: i32,
    /// Bounding box height in pixels.
    pub height: i32,
}

/// Result of computing alpha-trimmed icon bounds on a BGRA8 image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IconCropResult {
    /// Padded crop rectangle (zeroed when `!has_opaque`).
    pub rect: IconCropRect,
    /// Whether at least one pixel exceeded `alpha_threshold`.
    pub has_opaque: bool,
    /// Whether the crop rectangle is strictly smaller than the full image.
    pub should_crop: bool,
}

/// Input BGRA8 image slice view for [`compute_icon_crop_bounds`].
#[derive(Debug, Clone, Copy)]
pub struct BgraImageView<'a> {
    /// Raw BGRA8 pixel bytes.
    pub data: &'a [u8],
    /// Image width in pixels (`> 0`).
    pub width: i32,
    /// Image height in pixels (`> 0`).
    pub height: i32,
    /// Row stride in bytes (`>= width * 4`).
    pub stride: i32,
}

fn scan_opaque_bounds(img: BgraImageView<'_>, alpha_threshold: u8) -> (i32, i32, i32, i32) {
    let w = usize::try_from(img.width).unwrap_or(0);
    let s = usize::try_from(img.stride).unwrap_or(0);
    let mut left = img.width;
    let mut top = img.height;
    let mut right = -1i32;
    let mut bottom = -1i32;

    for (yi, y_u) in (0..img.height).zip(0usize..) {
        let row = &img.data[y_u * s..y_u * s + w * 4];
        for (xi, px) in (0..img.width).zip(row.as_chunks::<4>().0) {
            if px[3] > alpha_threshold {
                left = left.min(xi);
                top = top.min(yi);
                right = right.max(xi);
                bottom = bottom.max(yi);
            }
        }
    }
    (left, top, right, bottom)
}

/// Scans a BGRA8 image and returns the alpha-trimmed bounding box with 4% (`>= 1 px`) padding.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if dimensions, stride, or slice length are invalid.
fn validate_bgra_view(img: BgraImageView<'_>) -> Result<(), VnCoreError> {
    if img.width <= 0 || img.height <= 0 || img.stride < img.width.saturating_mul(4) {
        return Err(VnCoreError::InvalidArg(
            "invalid image dimensions or stride",
        ));
    }
    let w = usize::try_from(img.width).map_err(|_| VnCoreError::InvalidArg("invalid width"))?;
    let h = usize::try_from(img.height).map_err(|_| VnCoreError::InvalidArg("invalid height"))?;
    let s = usize::try_from(img.stride).map_err(|_| VnCoreError::InvalidArg("invalid stride"))?;
    let min_len = (h - 1)
        .checked_mul(s)
        .and_then(|off| off.checked_add(w * 4))
        .ok_or(VnCoreError::InvalidArg("image stride overflow"))?;
    if img.data.len() < min_len {
        return Err(VnCoreError::InvalidArg(
            "bgra buffer shorter than stride*height",
        ));
    }
    Ok(())
}

/// Computes the padded opaque bounding rectangle for a premultiplied or straight BGRA icon buffer.
///
/// # Errors
///
/// Returns [`VnCoreError::InvalidArg`] if dimensions, stride, or slice length are invalid.
#[allow(
    clippy::cast_possible_truncation,
    reason = "Pixel coordinates and span are bounded by validated i32 width/height"
)]
pub fn compute_icon_crop_bounds(
    img: BgraImageView<'_>,
    alpha_threshold: u8,
) -> Result<IconCropResult, VnCoreError> {
    validate_bgra_view(img)?;

    let (mut left, mut top, mut right, mut bottom) = scan_opaque_bounds(img, alpha_threshold);
    if right < left {
        return Ok(IconCropResult::default());
    }

    let max_span = (right - left + 1).max(bottom - top + 1);
    let padding = ((f64::from(max_span) * 0.04).ceil() as i32).max(1);
    left = (left - padding).max(0);
    top = (top - padding).max(0);
    right = (right + padding).min(img.width - 1);
    bottom = (bottom + padding).min(img.height - 1);

    let rect = IconCropRect {
        x: left,
        y: top,
        width: right - left + 1,
        height: bottom - top + 1,
    };
    let should_crop =
        !(left == 0 && top == 0 && right == img.width - 1 && bottom == img.height - 1);
    Ok(IconCropResult {
        rect,
        has_opaque: true,
        should_crop,
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn miri_safe_proptest_config() -> ProptestConfig {
        #[cfg(miri)]
        {
            ProptestConfig {
                cases: 8,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }
        #[cfg(not(miri))]
        {
            ProptestConfig::default()
        }
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn banner_metrics_always_respect_clamps(
            cw in -100.0f64..1000.0,
            ch in -100.0f64..200.0,
            ew in -100.0f64..2000.0,
            dur in -1000i32..100_000,
            body_len in 0i32..300
        ) {
            let m = compute_banner_metrics(BannerMetricsInput {
                collapsed_width: cw,
                collapsed_height: ch,
                expanded_width: ew,
                corner_radius_collapsed: 8.0,
                corner_radius_expanded: 20.0,
                is_dynamic_island: false,
                reduce_motion: false,
                configured_duration_ms: dur,
                title_len: 5,
                body_len,
                has_newline_in_body: false,
            });
            prop_assert!((388.0..=436.0).contains(&m.target_width));
            prop_assert!(m.target_height >= 90.0);
            prop_assert!((1500..=15000).contains(&m.dismiss_duration_ms));
        }

        #[test]
        fn extract_initials_never_empty(title in "\\PC*", app in "\\PC*") {
            let initials = extract_initials(&title, &app);
            prop_assert!(!initials.is_empty());
            prop_assert!(initials.chars().count() <= 2);
        }

        #[test]
        fn icon_crop_bounds_stay_inside_image(w in 1i32..32, h in 1i32..32) {
            let byte_len = usize::try_from(w * h * 4).unwrap();
            let mut bgra = vec![0u8; byte_len];
            bgra[3] = 255;
            let res = compute_icon_crop_bounds(
                BgraImageView { data: &bgra, width: w, height: h, stride: w * 4 },
                8,
            ).unwrap();
            prop_assert!(res.has_opaque);
            prop_assert!(res.rect.x >= 0 && res.rect.y >= 0);
            prop_assert!(res.rect.x + res.rect.width <= w);
            prop_assert!(res.rect.y + res.rect.height <= h);
        }
    }
}
