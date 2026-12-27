//! Deterministic zero-mean triangular micro-grain `PBGRA32` texture generation.

const INV_U53: f64 = 1.0 / 9_007_199_254_740_992.0;
const SCALE_ALPHA: f64 = 55.0 * INV_U53;
const SPLITMIX_STEP: u64 = 0x9E37_79B9_7F4A_7C15;

#[inline]
const fn splitmix_upper53(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (z ^ (z >> 31)) >> 11
}

#[inline]
fn grain_pixel_from_states(s1: u64, s2: u64) -> u32 {
    let u1 = splitmix_upper53(s1);
    let u2 = splitmix_upper53(s2);
    let abs_diff = u1.abs_diff(u2);
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "abs_diff < 2^53 fits exactly in f64 mantissa; result is in [0.0, 55.0]"
    )]
    let alpha = ((abs_diff as f64) * SCALE_ALPHA) as u32;
    let mask = if u1 >= u2 {
        0x0101_0101u32
    } else {
        0x0100_0000u32
    };
    alpha.wrapping_mul(mask)
}

/// Fills `out_pixels` with deterministic zero-mean triangular micro-grain in premultiplied `PBGRA32`.
pub fn generate_micro_grain_pbgra32(out_pixels: &mut [u32], seed: u64) {
    let mut state = if seed == 0 { 1337 } else { seed };
    let (chunks, rem) = out_pixels.as_chunks_mut::<4>();
    for chunk in chunks {
        let s1 = state.wrapping_add(SPLITMIX_STEP);
        let s2 = state.wrapping_add(SPLITMIX_STEP.wrapping_mul(2));
        let s3 = state.wrapping_add(SPLITMIX_STEP.wrapping_mul(3));
        let s4 = state.wrapping_add(SPLITMIX_STEP.wrapping_mul(4));
        let s5 = state.wrapping_add(SPLITMIX_STEP.wrapping_mul(5));
        let s6 = state.wrapping_add(SPLITMIX_STEP.wrapping_mul(6));
        let s7 = state.wrapping_add(SPLITMIX_STEP.wrapping_mul(7));
        let s8 = state.wrapping_add(SPLITMIX_STEP.wrapping_mul(8));
        state = s8;

        chunk[0] = grain_pixel_from_states(s1, s2);
        chunk[1] = grain_pixel_from_states(s3, s4);
        chunk[2] = grain_pixel_from_states(s5, s6);
        chunk[3] = grain_pixel_from_states(s7, s8);
    }
    for slot in rem {
        let s1 = state.wrapping_add(SPLITMIX_STEP);
        let s2 = s1.wrapping_add(SPLITMIX_STEP);
        state = s2;
        *slot = grain_pixel_from_states(s1, s2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_grain(out_pixels: &mut [u32], seed: u64) {
        let mut state = if seed == 0 { 1337 } else { seed };
        let mut next_unit = || {
            state = state.wrapping_add(SPLITMIX_STEP);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            #[allow(
                clippy::cast_precision_loss,
                reason = "Upper 53 bits fit exactly in f64 mantissa"
            )]
            let upper = (z >> 11) as f64;
            upper * INV_U53
        };
        for slot in out_pixels {
            let t = next_unit() - next_unit();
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

    #[test]
    fn micro_grain_matches_reference_bit_for_bit() {
        for seed in [0u64, 1, 1337, 0xDEAD_BEEF_CAFE_BABE, u64::MAX] {
            let mut fast = vec![0u32; 4099];
            let mut expected = vec![0u32; 4099];
            generate_micro_grain_pbgra32(&mut fast, seed);
            reference_grain(&mut expected, seed);
            assert_eq!(fast, expected, "mismatch for seed={seed}");
        }
    }
}
