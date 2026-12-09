//! Deterministic zero-mean triangular micro-grain `PBGRA32` texture generation.

const INV_U53: f64 = 1.0 / 9_007_199_254_740_992.0;

#[inline]
fn next_unit_f64(state: &mut u64) -> f64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    #[allow(
        clippy::cast_precision_loss,
        reason = "Upper 53 bits fit exactly in f64 mantissa"
    )]
    let upper = (z >> 11) as f64;
    upper * INV_U53
}

/// Fills `out_pixels` with deterministic zero-mean triangular micro-grain in premultiplied `PBGRA32`.
pub fn generate_micro_grain_pbgra32(out_pixels: &mut [u32], seed: u64) {
    let mut state = if seed == 0 { 1337 } else { seed };
    for slot in out_pixels {
        let t = next_unit_f64(&mut state) - next_unit_f64(&mut state);
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "|t| <= 1.0 so |t| * 55.0 is in [0.0, 55.0]"
        )]
        let alpha = (t.abs() * 55.0) as u32;
        *slot = if t >= 0.0 {
            (alpha << 24) | (alpha << 16) | (alpha << 8) | alpha
        } else {
            alpha << 24
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn micro_grain_is_deterministic_and_premultiplied() {
        let mut a = [0u32; 64];
        let mut b = [0u32; 64];
        generate_micro_grain_pbgra32(&mut a, 1337);
        generate_micro_grain_pbgra32(&mut b, 1337);
        assert_eq!(a, b);
        assert!(a.iter().any(|&px| (px & 0x00FF_FFFF) != 0));
        assert!(a.iter().all(|&px| (px >> 24) <= 55));
    }
}
