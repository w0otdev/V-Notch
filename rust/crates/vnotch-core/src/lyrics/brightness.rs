//! BGRA background luminance brightening for lyrics overlays (`LyricsBackgroundBrightness`).

use crate::VnCoreError;

const BRIGHTNESS_THRESHOLD: f64 = 150.0;
const MIN_GAMMA: f64 = 0.45;

/// Brightens dark BGRA pixels in place so average weighted luminance reaches `150.0`.
///
/// Returns `Ok(true)` if pixels were modified, or `Ok(false)` if already bright or transparent.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `pixels.len()` is not a multiple of 4 (`0` bytes is valid).
pub fn apply_brightness_bgra(pixels: &mut [u8]) -> Result<bool, VnCoreError> {
    if !pixels.len().is_multiple_of(4) {
        return Err(VnCoreError::InvalidArg(
            "BGRA buffer byte length must be a multiple of 4",
        ));
    }
    if pixels.is_empty() {
        return Ok(false);
    }
    let mut luminance = 0.0_f64;
    let mut weight = 0.0_f64;
    for px in pixels.as_chunks::<4>().0 {
        let alpha = f64::from(px[3]) / 255.0;
        let luma =
            0.0722 * f64::from(px[0]) + 0.7152 * f64::from(px[1]) + 0.2126 * f64::from(px[2]);
        luminance += luma * alpha;
        weight += alpha;
    }
    if weight == 0.0 || (luminance / weight) >= BRIGHTNESS_THRESHOLD {
        return Ok(false);
    }

    let average = (luminance / weight).max(1.0);
    let gamma =
        ((BRIGHTNESS_THRESHOLD / 255.0).ln() / (average / 255.0).ln()).clamp(MIN_GAMMA, 1.0);
    let lut = build_gamma_lut(gamma);
    for px in pixels.as_chunks_mut::<4>().0 {
        px[0] = lut[usize::from(px[0])];
        px[1] = lut[usize::from(px[1])];
        px[2] = lut[usize::from(px[2])];
    }
    Ok(true)
}

fn build_gamma_lut(gamma: f64) -> [u8; 256] {
    let mut lut = [0u8; 256];
    for (idx, slot) in lut.iter_mut().enumerate() {
        let level = f64::from(u8::try_from(idx).unwrap_or(255));
        let scaled = 255.0 * (level / 255.0).powf(gamma);
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "scaled is bounded in [0.0, 255.0] because (idx/255)^gamma is in [0, 1]"
        )]
        {
            *slot = scaled.round_ties_even() as u8;
        }
    }
    lut
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn dark_and_bright_bgra_buffers_match_expected_behavior() {
        let mut dark = [10u8, 10, 10, 255, 20, 20, 20, 255];
        assert!(apply_brightness_bgra(&mut dark).unwrap());
        assert!(dark[0] > 10);

        let mut bright = [220u8, 220, 220, 255, 230, 230, 230, 255];
        assert!(!apply_brightness_bgra(&mut bright).unwrap());
        assert_eq!(bright[0], 220);

        let mut transparent = [0u8, 0, 0, 0];
        assert!(!apply_brightness_bgra(&mut transparent).unwrap());
    }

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
        fn brightness_preserves_alpha_and_never_panics(mut pixels in prop::collection::vec(any::<u8>(), 0..256)) {
            let alphas: Vec<u8> = pixels.as_chunks::<4>().0.iter().map(|c| c[3]).collect();
            let _ = apply_brightness_bgra(&mut pixels);
            let after_alphas: Vec<u8> = pixels.as_chunks::<4>().0.iter().map(|c| c[3]).collect();
            prop_assert_eq!(after_alphas, alphas);
        }
    }
}
