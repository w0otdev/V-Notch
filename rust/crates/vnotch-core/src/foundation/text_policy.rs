//! Pure safe font fallback chain builder, bundled weight snapping, and text rendering policy.

const PRIMARY_BUNDLED_FACE: &str = "./#SF Pro Display";
const FINAL_SAFETY_FALLBACK: &str = "Arial";
const MAX_EXTRA_FALLBACKS: usize = 32;

const CANONICAL_FALLBACKS: [&str; 10] = [
    "Segoe UI",
    "Segoe UI Variable Text",
    "Segoe UI Emoji",
    "Segoe UI Symbol",
    "Yu Gothic UI",
    "Malgun Gothic",
    "Microsoft JhengHei UI",
    "Microsoft YaHei UI",
    "Leelawadee UI",
    "Nirmala UI",
];

/// Resolved WPF `TextOptions` rendering policy (`vn_text_resolve_rendering_policy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextRenderingPolicy {
    /// `TextFormattingMode` (`0 = Ideal`).
    pub formatting_mode: i32,
    /// `TextRenderingMode` (`2 = Grayscale` when unspecified).
    pub rendering_mode: i32,
    /// `TextHintingMode` (`2 = Animated`).
    pub hinting_mode: i32,
    /// `UseLayoutRounding` (`false`).
    pub use_layout_rounding: bool,
    /// `SnapsToDevicePixels` (`false`).
    pub snaps_to_device_pixels: bool,
}

fn is_builtin_or_bundled_token(token: &str) -> bool {
    if token.is_empty()
        || token.eq_ignore_ascii_case(PRIMARY_BUNDLED_FACE)
        || token.eq_ignore_ascii_case("SF Pro Display")
        || token.eq_ignore_ascii_case("#SF Pro Display")
        || token.eq_ignore_ascii_case("SF Pro Text")
        || token.eq_ignore_ascii_case(FINAL_SAFETY_FALLBACK)
    {
        return true;
    }
    CANONICAL_FALLBACKS
        .iter()
        .any(|builtin| token.eq_ignore_ascii_case(builtin))
}

/// Builds the canonical font fallback specification (`vn_text_build_font_spec`).
#[must_use]
pub fn build_font_spec(fallbacks: &str) -> String {
    let mut out = String::with_capacity(256);
    out.push_str(PRIMARY_BUNDLED_FACE);
    for family in CANONICAL_FALLBACKS {
        out.push_str(", ");
        out.push_str(family);
    }

    if !fallbacks.is_empty() {
        let mut extras: [&str; MAX_EXTRA_FALLBACKS] = [""; MAX_EXTRA_FALLBACKS];
        let mut extra_count = 0usize;
        for raw_token in fallbacks.split(',') {
            let token = raw_token.trim();
            if !is_builtin_or_bundled_token(token)
                && extra_count < MAX_EXTRA_FALLBACKS
                && !extras[..extra_count]
                    .iter()
                    .any(|prev| prev.eq_ignore_ascii_case(token))
            {
                extras[extra_count] = token;
                extra_count += 1;
                out.push_str(", ");
                out.push_str(token);
            }
        }
    }

    out.push_str(", ");
    out.push_str(FINAL_SAFETY_FALLBACK);
    out
}

/// Snaps `requested_weight` to bundled SF Pro Display weights (`vn_text_snap_bundled_weight`).
#[must_use]
pub fn snap_bundled_weight(requested_weight: i32, is_bundled_sf_pro: bool) -> i32 {
    let clamped = requested_weight.clamp(1, 999);
    if !is_bundled_sf_pro {
        return clamped;
    }
    if clamped < 450 {
        400
    } else if clamped < 550 {
        500
    } else if clamped < 650 {
        600
    } else {
        700
    }
}

/// Resolves deterministic DirectWrite/WPF text rendering policy (`vn_text_resolve_rendering_policy`).
#[must_use]
pub const fn resolve_rendering_policy(
    _element_role: i32,
    has_explicit_rendering_mode: bool,
    current_rendering_mode: i32,
) -> TextRenderingPolicy {
    TextRenderingPolicy {
        formatting_mode: 0,
        rendering_mode: if has_explicit_rendering_mode {
            current_rendering_mode
        } else {
            2
        },
        hinting_mode: 2,
        use_layout_rounding: false,
        snaps_to_device_pixels: false,
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn font_spec_deduplicates_and_preserves_order() {
        let spec = build_font_spec("  segoe ui , JetBrains Mono, , jetbrains mono, Inter, Arial ");
        assert!(spec.starts_with("./#SF Pro Display, Segoe UI, Segoe UI Variable Text, "));
        assert!(spec.ends_with(", JetBrains Mono, Inter, Arial"));
        assert_eq!(spec.matches("JetBrains Mono").count(), 1);
        assert_eq!(spec.matches("Segoe UI,").count(), 1);
    }

    #[test]
    fn bundled_weight_snaps_and_rendering_policy_resolves() {
        assert_eq!(snap_bundled_weight(0, false), 1);
        assert_eq!(snap_bundled_weight(1200, false), 999);
        assert_eq!(snap_bundled_weight(300, true), 400);
        assert_eq!(snap_bundled_weight(450, true), 500);
        assert_eq!(snap_bundled_weight(550, true), 600);
        assert_eq!(snap_bundled_weight(650, true), 700);

        let implicit = resolve_rendering_policy(0, false, 1);
        assert_eq!(implicit.formatting_mode, 0);
        assert_eq!(implicit.rendering_mode, 2);
        assert_eq!(implicit.hinting_mode, 2);
        assert!(!implicit.use_layout_rounding);
        assert!(!implicit.snaps_to_device_pixels);

        let explicit = resolve_rendering_policy(3, true, 1);
        assert_eq!(explicit.rendering_mode, 1);
    }

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]

        #[test]
        fn build_font_spec_always_starts_with_primary_and_ends_with_arial(s in ".*") {
            let spec = build_font_spec(&s);
            prop_assert!(spec.starts_with("./#SF Pro Display, "));
            prop_assert!(spec.ends_with(", Arial"));
        }

        #[test]
        fn snap_bundled_weight_is_always_in_valid_range(w in any::<i32>(), bundled in any::<bool>()) {
            let snapped = snap_bundled_weight(w, bundled);
            prop_assert!((1..=999).contains(&snapped));
            if bundled {
                prop_assert!(matches!(snapped, 400 | 500 | 600 | 700));
            }
        }
    }
}
