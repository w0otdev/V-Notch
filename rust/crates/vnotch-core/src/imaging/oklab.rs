//! Oklab color space conversion, linear sRGB LUT, and 36-sector hue quantization.

use std::sync::LazyLock;

/// Number of Oklab hue sectors used for palette bucketing.
pub const NUM_HUE_BUCKETS: usize = 36;

/// Eight 10-degree tangent boundaries used for branchless 36-sector hue partitioning.
const TANGENTS: [f32; 8] = [
    0.176_326_98,
    0.363_970_23,
    0.577_350_26,
    0.839_099_6,
    1.191_753_6,
    1.732_050_8,
    2.747_477_5,
    5.671_282,
];

/// Precomputed sRGB `[0..255]` to linear light `[0.0, 1.0]` lookup table (`0.04045` threshold).
pub static LINEAR_SRGB: LazyLock<[f32; 256]> = LazyLock::new(|| {
    let mut table = [0.0f32; 256];
    let mut i = 0usize;
    while i < 256 {
        #[allow(
            clippy::cast_precision_loss,
            reason = "i is in 0..=255 and exact in IEEE-754 f32"
        )]
        let v = i as f32 / 255.0;
        table[i] = if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        };
        i += 1;
    }
    table
});

/// Oklab perceptual color coordinates (`L`, `a`, `b`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Oklab {
    /// Perceptual lightness in `[0.0, 1.0]`.
    pub l: f32,
    /// Green-red opponent coordinate.
    pub a: f32,
    /// Blue-yellow opponent coordinate.
    pub b: f32,
}

/// Converts a single BGRA8 pixel to Oklab using the linear sRGB lookup table.
#[inline]
#[must_use]
pub fn from_bgra(pixel: [u8; 4]) -> Oklab {
    from_bgra_with_lut(pixel, &LINEAR_SRGB)
}

#[inline]
pub(crate) fn from_bgra_with_lut(pixel: [u8; 4], linear: &[f32; 256]) -> Oklab {
    let r = linear[usize::from(pixel[2])];
    let g = linear[usize::from(pixel[1])];
    let b = linear[usize::from(pixel[0])];
    from_linear_rgb(r, g, b)
}

#[inline]
fn fast_cbrt(x: f32) -> f32 {
    // Bit-hack exponent seed + 3 Newton-Raphson iterations matching `Oklab.avx2.cpp`.
    let pos = x.max(1e-20);
    let mut r = f32::from_bits(pos.to_bits() / 3 + 0x2a51_37a0);
    for _ in 0..3 {
        r = (r + r + pos / (r * r)) * (1.0 / 3.0);
    }
    if x > 0.0 { r } else { 0.0 }
}

/// Converts linear sRGB `[red, green, blue]` in `[0.0, 1.0]` to Oklab.
#[inline]
#[must_use]
pub fn from_linear_rgb(red: f32, green: f32, blue: f32) -> Oklab {
    let l_lms = fast_cbrt(0.412_221_47 * red + 0.536_332_55 * green + 0.051_445_99 * blue);
    let m_lms = fast_cbrt(0.211_903_5 * red + 0.680_699_5 * green + 0.107_396_96 * blue);
    let s_lms = fast_cbrt(0.088_302_46 * red + 0.281_718_84 * green + 0.629_978_7 * blue);
    Oklab {
        l: 0.210_454_26 * l_lms + 0.793_617_8 * m_lms - 0.004_072_05 * s_lms,
        a: 1.977_998_5 * l_lms - 2.428_592_2 * m_lms + 0.450_593_7 * s_lms,
        b: 0.025_904_04 * l_lms + 0.782_771_77 * m_lms - 0.808_675_77 * s_lms,
    }
}

/// Branchless 8-tangent 36-sector hue bucketing matching `Oklab.avx2.cpp`.
#[inline]
#[must_use]
pub fn hue_bucket_36(lab_a: f32, lab_b: f32) -> usize {
    let neg_a = lab_a < 0.0;
    let neg_b = lab_b < 0.0;
    let abs_a = lab_a.abs();
    let abs_b = lab_b.abs();
    if abs_a == 0.0 && abs_b == 0.0 {
        return 0;
    }
    let swap = neg_a ^ neg_b;
    let (u, v) = if swap { (abs_b, abs_a) } else { (abs_a, abs_b) };

    let mut bucket = 0usize;
    for tangent in TANGENTS {
        bucket += usize::from(v >= u * tangent);
    }
    let base = match (neg_a, neg_b) {
        (false, false) => 0,
        (true, false) => 9,
        (true, true) => 18,
        (false, true) => 27,
    };
    let on_axis = usize::from(u == 0.0 && v > 0.0);
    (bucket + base + on_axis).min(NUM_HUE_BUCKETS - 1)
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

    #[test]
    fn oklab_primaries_have_expected_lightness_and_bucket() {
        let black = from_bgra([0, 0, 0, 255]);
        assert!(black.l.abs() < 1e-6);

        let white = from_bgra([255, 255, 255, 255]);
        assert!((white.l - 1.0).abs() < 1e-4);

        let red = from_bgra([0, 0, 255, 255]);
        assert!(red.l > 0.6 && red.a > 0.2);

        let green = from_bgra([0, 255, 0, 255]);
        assert!(green.l > 0.8 && green.a < -0.2);

        let blue = from_bgra([255, 0, 0, 255]);
        assert!(blue.l > 0.4 && blue.b < -0.2);
    }

    #[test]
    fn hue_bucket_matches_atan2_axes_and_quadrants() {
        assert_eq!(hue_bucket_36(1.0, 0.0), 0);
        assert_eq!(hue_bucket_36(0.0, 1.0), 9);
        assert_eq!(hue_bucket_36(-1.0, 0.0), 18);
        assert_eq!(hue_bucket_36(0.0, -1.0), 27);
        assert_eq!(hue_bucket_36(0.0, 0.0), 0);
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn oklab_and_bucket_stay_finite_and_in_range(b in any::<u8>(), g in any::<u8>(), r in any::<u8>(), a in any::<u8>()) {
            let lab = from_bgra([b, g, r, a]);
            prop_assert!(lab.l.is_finite() && lab.a.is_finite() && lab.b.is_finite());
            prop_assert!((0.0..=1.0001).contains(&lab.l));
            let bucket = hue_bucket_36(lab.a, lab.b);
            prop_assert!(bucket < NUM_HUE_BUCKETS);
        }
    }
}
