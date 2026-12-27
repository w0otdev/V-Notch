//! 128-bit frame hash, FNV-1a sampled fingerprint, and zero-retention frame history.

use crate::error::VnCoreError;

const K_PRIME_LO: u64 = 0x9E37_79B1_85EB_CA87;
const K_PRIME_HI: u64 = 0xC2B2_AE3D_27D4_EB4F;
const K_IDX_PRIME: u64 = 0x1656_67B1_9E37_79F9;
const MULT_LO: u64 = 0x85EB_CA87;
const MULT_HI: u64 = 0xC2B2_AE3D;
const FNV_PRIME: u64 = 1_099_511_628_211;
const FNV_OFFSET_BASIS: u64 = 14_695_981_039_346_656_037;

/// 64-bit SplitMix/Murmur3 finalizer matching C++ `Avalanche64`.
#[must_use]
pub const fn avalanche64(mut x: u64) -> u64 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    x ^= x >> 33;
    x
}

#[inline]
fn read_u64_le(bytes: &[u8]) -> u64 {
    let mut buf = [0u8; 8];
    buf.copy_from_slice(bytes);
    u64::from_le_bytes(buf)
}

struct Hash64State {
    acc_lo0: [u64; 4],
    acc_hi0: [u64; 4],
    acc_lo1: [u64; 4],
    acc_hi1: [u64; 4],
    idx_vec: [u64; 4],
}

impl Hash64State {
    fn new(lo: u64, hi: u64) -> Self {
        let acc_lo0 = [
            lo ^ K_PRIME_LO.wrapping_mul(7),
            lo ^ K_PRIME_LO.wrapping_mul(5),
            lo ^ K_PRIME_LO.wrapping_mul(3),
            lo ^ K_PRIME_LO,
        ];
        let acc_hi0 = [
            hi ^ K_PRIME_HI.wrapping_mul(7),
            hi ^ K_PRIME_HI.wrapping_mul(5),
            hi ^ K_PRIME_HI.wrapping_mul(3),
            hi ^ K_PRIME_HI,
        ];
        Self {
            acc_lo0,
            acc_hi0,
            acc_lo1: acc_lo0.map(|v| v ^ K_IDX_PRIME),
            acc_hi1: acc_hi0.map(|v| v ^ K_PRIME_LO),
            idx_vec: [1, 2, 3, 4],
        }
    }

    #[inline]
    fn mix_word(acc_lo: &mut u64, acc_hi: &mut u64, word: u64, idx: u64) {
        let x = word ^ idx;
        let p_lo = (x & 0xFFFF_FFFF).wrapping_mul(MULT_LO);
        let p_hi = (x >> 32).wrapping_mul(MULT_HI);
        *acc_lo = (*acc_lo ^ word.wrapping_add(p_hi))
            .rotate_left(31)
            .wrapping_add(p_lo);
        *acc_hi = (*acc_hi ^ x.wrapping_add(p_lo))
            .rotate_left(27)
            .wrapping_add(p_hi);
    }

    fn process_chunks(&mut self, chunks: &[[u8; 64]]) {
        let (mut acc_lo0, mut acc_hi0) = (self.acc_lo0, self.acc_hi0);
        let (mut acc_lo1, mut acc_hi1) = (self.acc_lo1, self.acc_hi1);
        let mut idx_vec = self.idx_vec;
        for chunk in chunks {
            let (words, _) = chunk.as_chunks::<8>();
            for lane in 0..4 {
                let idx0 = idx_vec[lane];
                let idx1 = idx0.wrapping_add(K_IDX_PRIME);
                idx_vec[lane] = idx1.wrapping_add(K_IDX_PRIME);
                Self::mix_word(
                    &mut acc_lo0[lane],
                    &mut acc_hi0[lane],
                    u64::from_le_bytes(words[lane]),
                    idx0,
                );
                Self::mix_word(
                    &mut acc_lo1[lane],
                    &mut acc_hi1[lane],
                    u64::from_le_bytes(words[4 + lane]),
                    idx1,
                );
            }
        }
        (self.acc_lo0, self.acc_hi0) = (acc_lo0, acc_hi0);
        (self.acc_lo1, self.acc_hi1) = (acc_lo1, acc_hi1);
        self.idx_vec = idx_vec;
    }

    fn fold(&self) -> (u64, u64) {
        let lo = avalanche64(self.acc_lo0[0] ^ self.acc_lo1[1])
            ^ avalanche64(self.acc_lo0[2] ^ self.acc_lo1[3])
            ^ avalanche64(self.acc_lo1[0] ^ self.acc_lo0[1])
            ^ avalanche64(self.acc_lo1[2] ^ self.acc_lo0[3]);
        let hi = avalanche64(self.acc_hi0[0] ^ self.acc_hi1[1])
            ^ avalanche64(self.acc_hi0[2] ^ self.acc_hi1[3])
            ^ avalanche64(self.acc_hi1[0] ^ self.acc_hi0[1])
            ^ avalanche64(self.acc_hi1[2] ^ self.acc_hi0[3]);
        (lo, hi)
    }
}

/// Finalizes a 128-bit digest from `(lo, hi)` accumulator fold at byte `offset`.
#[must_use]
pub fn frame_hash_128_finish_tail(data: &[u8], offset: usize, lo: u64, hi: u64) -> (u64, u64) {
    let (tail_lo, tail_hi) = hash_tail_words_and_bytes(data, offset, lo, hi);
    (
        avalanche64(tail_lo ^ tail_hi),
        avalanche64(tail_hi ^ tail_lo.wrapping_mul(K_PRIME_LO)),
    )
}

/// Computes the exact 128-bit `(lo, hi)` digest matching `vn_glass_frame_hash_128` AVX2 lane reduction.
#[must_use]
pub fn frame_hash_128(data: &[u8]) -> (u64, u64) {
    if data.is_empty() {
        return (0, 0);
    }

    let length = data.len() as u64;
    let mut lo = 0xCBF2_9CE4_8422_2325_u64 ^ length;
    let mut hi = 0x8422_2325_CBF2_9CE4_u64 ^ length.wrapping_mul(K_PRIME_LO);
    let mut offset = 0usize;

    if data.len() >= 64 {
        let mut state = Hash64State::new(lo, hi);
        let (chunks, rem) = data.as_chunks::<64>();
        state.process_chunks(chunks);
        offset = data.len() - rem.len();
        (lo, hi) = state.fold();
    }

    frame_hash_128_finish_tail(data, offset, lo, hi)
}

fn hash_tail_words_and_bytes(
    data: &[u8],
    mut offset: usize,
    mut lo: u64,
    mut hi: u64,
) -> (u64, u64) {
    while offset + 8 <= data.len() {
        let word = read_u64_le(&data[offset..offset + 8]);
        let idx_mix = (((offset >> 3) + 1) as u64).wrapping_mul(K_IDX_PRIME);
        lo = (lo ^ word.wrapping_add(idx_mix))
            .rotate_left(31)
            .wrapping_mul(K_PRIME_LO);
        hi = (hi ^ (word ^ idx_mix))
            .rotate_left(27)
            .wrapping_mul(K_PRIME_HI);
        offset += 8;
    }

    while offset < data.len() {
        let byte_val = u64::from(data[offset]) + 1;
        let pos = ((offset + 1) as u64).wrapping_mul(0x27D4_EB2F_1656_67C5);
        lo = avalanche64(lo ^ byte_val.wrapping_mul(pos)).wrapping_mul(K_PRIME_LO);
        hi = avalanche64(hi ^ ((byte_val << 8) ^ pos)).wrapping_mul(K_PRIME_HI);
        offset += 1;
    }

    (lo, hi)
}

#[inline]
fn hash_fingerprint_words_strided(words: &[[u8; 8]], step: usize, lanes: &mut [u64; 4]) {
    let [mut l0, mut l1, mut l2, mut l3] = *lanes;
    let word_count = words.len();
    let (step2, step3, step4) = (step * 2, step * 3, step * 4);
    let mut idx = 0usize;
    while idx + step3 < word_count {
        l0 = (l0 ^ u64::from_le_bytes(words[idx])).wrapping_mul(FNV_PRIME);
        l1 = (l1 ^ u64::from_le_bytes(words[idx + step])).wrapping_mul(FNV_PRIME);
        l2 = (l2 ^ u64::from_le_bytes(words[idx + step2])).wrapping_mul(FNV_PRIME);
        l3 = (l3 ^ u64::from_le_bytes(words[idx + step3])).wrapping_mul(FNV_PRIME);
        idx += step4;
    }
    while idx < word_count {
        l0 = (l0 ^ u64::from_le_bytes(words[idx])).wrapping_mul(FNV_PRIME);
        idx += step;
    }
    *lanes = [l0, l1, l2, l3];
}

#[inline]
fn hash_fingerprint_row(row: &[u8], cols_px: usize, step: usize, lanes: &mut [u64; 4]) {
    let (words, rem) = row.as_chunks::<8>();
    if step == 1 {
        let [mut l0, mut l1, mut l2, mut l3] = *lanes;
        let (quads, tail) = words.as_chunks::<4>();
        for q in quads {
            l0 = (l0 ^ u64::from_le_bytes(q[0])).wrapping_mul(FNV_PRIME);
            l1 = (l1 ^ u64::from_le_bytes(q[1])).wrapping_mul(FNV_PRIME);
            l2 = (l2 ^ u64::from_le_bytes(q[2])).wrapping_mul(FNV_PRIME);
            l3 = (l3 ^ u64::from_le_bytes(q[3])).wrapping_mul(FNV_PRIME);
        }
        for w in tail {
            l0 = (l0 ^ u64::from_le_bytes(*w)).wrapping_mul(FNV_PRIME);
        }
        *lanes = [l0, l1, l2, l3];
    } else {
        hash_fingerprint_words_strided(words, step, lanes);
    }
    if (cols_px & 1) != 0
        && let [b0, b1, b2, b3] = *rem
    {
        let tail = u32::from_le_bytes([b0, b1, b2, b3]);
        lanes[3] = (lanes[3] ^ u64::from(tail)).wrapping_mul(FNV_PRIME);
    }
}

/// Computes the 64-bit strided FNV-1a frame fingerprint matching `vn_glass_frame_fingerprint_compute`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if positive dimensions exceed `pixels.len()`.
pub fn frame_fingerprint_fnv1a(pixels: &[u8], width: i32, height: i32) -> Result<u64, VnCoreError> {
    if pixels.is_empty() || width <= 0 || height <= 0 {
        return Ok(0);
    }
    let cols_px = usize::try_from(width).map_err(|_| VnCoreError::InvalidArg("width overflow"))?;
    let rows_px =
        usize::try_from(height).map_err(|_| VnCoreError::InvalidArg("height overflow"))?;
    let row_bytes = cols_px
        .checked_mul(4)
        .ok_or(VnCoreError::InvalidArg("row byte overflow"))?;
    let total_bytes = rows_px
        .checked_mul(row_bytes)
        .ok_or(VnCoreError::InvalidArg("pixel buffer overflow"))?;
    if pixels.len() < total_bytes {
        return Err(VnCoreError::InvalidArg(
            "pixel buffer smaller than w * h * 4",
        ));
    }

    let step = 1usize.max((row_bytes >> 3) / 96);
    let row_step = 1usize.max(rows_px / 96);
    let mut lanes = [FNV_OFFSET_BASIS; 4];

    for row_idx in (0..rows_px).step_by(row_step) {
        let row = &pixels[row_idx * row_bytes..(row_idx + 1) * row_bytes];
        hash_fingerprint_row(row, cols_px, step, &mut lanes);
    }

    let acc = ((lanes[0].wrapping_mul(FNV_PRIME) ^ lanes[1]).wrapping_mul(FNV_PRIME) ^ lanes[2])
        .wrapping_mul(FNV_PRIME)
        ^ lanes[3];
    Ok(acc)
}

/// Digest-only frame change tracker retaining `0` pixel bytes (`GlassFrameHistory.cs`).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct GlassFrameHistory {
    committed_hash: u128,
    checked_hash: u128,
    width: i32,
    height: i32,
    checked_width: i32,
    checked_height: i32,
    has_frame: bool,
    has_checked_frame: bool,
}

impl GlassFrameHistory {
    /// Creates an empty frame history.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            committed_hash: 0,
            checked_hash: 0,
            width: 0,
            height: 0,
            checked_width: 0,
            checked_height: 0,
            has_frame: false,
            has_checked_frame: false,
        }
    }

    /// Retained pixel bytes (always `0`).
    #[must_use]
    pub const fn retained_pixel_bytes(&self) -> usize {
        0
    }

    /// Clears both checked and committed frame digests.
    pub const fn clear(&mut self) {
        self.has_frame = false;
        self.has_checked_frame = false;
    }

    /// Hashes `pixels` (`width x height` BGRA8) and returns `true` if identical to the last committed frame.
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` if positive dimensions exceed `pixels.len()`.
    pub fn is_unchanged(
        &mut self,
        pixels: &[u8],
        width: i32,
        height: i32,
    ) -> Result<bool, VnCoreError> {
        if pixels.is_empty() || width <= 0 || height <= 0 {
            self.has_checked_frame = false;
            return Ok(false);
        }
        let needed = usize::try_from(width)
            .ok()
            .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
            .and_then(|px| px.checked_mul(4))
            .ok_or(VnCoreError::InvalidArg("frame dimensions overflow"))?;
        if pixels.len() < needed {
            self.has_checked_frame = false;
            return Err(VnCoreError::InvalidArg(
                "pixel slice smaller than w * h * 4",
            ));
        }
        let (lo, hi) = frame_hash_128(&pixels[..needed]);
        self.checked_hash = (u128::from(hi) << 64) | u128::from(lo);
        self.checked_width = width;
        self.checked_height = height;
        self.has_checked_frame = true;
        Ok(self.has_frame
            && width == self.width
            && height == self.height
            && self.checked_hash == self.committed_hash)
    }

    /// Promotes the most recently checked frame digest to committed.
    pub const fn commit_checked_frame(&mut self) {
        if !self.has_checked_frame {
            return;
        }
        self.committed_hash = self.checked_hash;
        self.width = self.checked_width;
        self.height = self.checked_height;
        self.has_frame = true;
        self.has_checked_frame = false;
    }

    /// Checks and immediately commits `pixels` (`width x height` BGRA8).
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` if positive dimensions exceed `pixels.len()`.
    pub fn commit(&mut self, pixels: &[u8], width: i32, height: i32) -> Result<(), VnCoreError> {
        let _ = self.is_unchanged(pixels, width, height)?;
        self.commit_checked_frame();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::glass::miri_safe_proptest_config;

    #[test]
    fn history_detects_dimension_swap_and_interior_bit_flip() {
        let mut history = GlassFrameHistory::new();
        assert_eq!(history.retained_pixel_bytes(), 0);
        let mut frame = vec![0u8; 12 * 8 * 4];
        for (i, b) in frame.iter_mut().enumerate() {
            *b = u8::try_from(i & 0xFF).unwrap();
        }
        assert!(!history.is_unchanged(&frame, 0, 8).unwrap());
        assert!(!history.is_unchanged(&frame, 12, 8).unwrap());
        history.commit_checked_frame();
        assert!(history.is_unchanged(&frame, 12, 8).unwrap());
        assert!(!history.is_unchanged(&frame, 8, 12).unwrap());
        let mid = frame.len() / 2;
        frame[mid] ^= 0x80;
        assert!(!history.is_unchanged(&frame, 12, 8).unwrap());
        frame[mid] ^= 0x80;
        history.commit(&frame, 12, 8).unwrap();
        assert!(history.is_unchanged(&frame, 12, 8).unwrap());
        history.clear();
        assert!(!history.is_unchanged(&frame, 12, 8).unwrap());
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn hash_128_is_deterministic_and_sensitive_to_single_bit_flip(
            mut data in prop::collection::vec(any::<u8>(), 1..=256),
            idx_raw in any::<usize>(),
            bit in 0u8..8,
        ) {
            let h1 = frame_hash_128(&data);
            prop_assert_eq!(h1, frame_hash_128(&data));
            let idx = idx_raw % data.len();
            data[idx] ^= 1u8 << bit;
            let h2 = frame_hash_128(&data);
            prop_assert_ne!(h1, h2);
        }
    }
}
