//! Cache-line aligned lock-free / Miri-clean `AudioLevels` `SeqLock` for `vn_audio_poll_spectrum`.

use std::mem::size_of;
use std::sync::atomic::{AtomicU64, Ordering, fence};

/// Snapshot stored in the lock-free `SeqLock` matching ABI 2.2 `VnAudioLevelsPod` (40 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AudioLevelsSnapshot {
    /// Five normalized visualizer bar levels (`0.0..=1.0`).
    pub levels: [f32; 5],
    /// Beat transient accent (`0.0..=1.0`).
    pub beat_accent: f32,
    /// Monotonic capture timestamp in milliseconds (`GetTickCount64`).
    pub timestamp_ms: u64,
    /// `1` when WASAPI capture stream is active, `0` otherwise.
    pub is_active: u8,
    /// `1` when `levels` was published by audio activity rather than idle timeout.
    pub has_fresh_audio: u8,
    /// Explicit zero padding for 8-byte natural alignment.
    pub reserved: [u8; 6],
}

const _: () = assert!(size_of::<AudioLevelsSnapshot>() == 40);

/// Cache-line aligned atomic word `SeqLock` allowing wait-free concurrent reads without non-atomic data races.
#[repr(align(64))]
#[derive(Debug, Default)]
pub struct AudioLevelsSeqLock {
    seq: AtomicU64,
    words: [AtomicU64; 5],
}

impl AudioLevelsSeqLock {
    /// Creates a zeroed `SeqLock` snapshot.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            seq: AtomicU64::new(0),
            words: [
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
            ],
        }
    }

    /// Publishes a new snapshot from the single audio producer thread.
    pub fn write(&self, snapshot: AudioLevelsSnapshot) {
        let cur = self.seq.load(Ordering::Relaxed);
        self.seq.store(cur.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        let packed = pack_snapshot(snapshot);
        for (dst, val) in self.words.iter().zip(packed) {
            dst.store(val, Ordering::Relaxed);
        }
        fence(Ordering::Release);
        self.seq.store(cur.wrapping_add(2), Ordering::Release);
    }

    /// Reads a consistent tear-free snapshot on the UI thread without blocking.
    #[must_use]
    pub fn read(&self) -> AudioLevelsSnapshot {
        loop {
            let s1 = self.seq.load(Ordering::Acquire);
            if (s1 & 1) != 0 {
                std::hint::spin_loop();
                continue;
            }
            let packed = [
                self.words[0].load(Ordering::Relaxed),
                self.words[1].load(Ordering::Relaxed),
                self.words[2].load(Ordering::Relaxed),
                self.words[3].load(Ordering::Relaxed),
                self.words[4].load(Ordering::Relaxed),
            ];
            fence(Ordering::Acquire);
            let s2 = self.seq.load(Ordering::Relaxed);
            if s1 == s2 {
                return unpack_snapshot(packed);
            }
        }
    }
}

fn pack_snapshot(s: AudioLevelsSnapshot) -> [u64; 5] {
    let w0 = u64::from(s.levels[0].to_bits()) | (u64::from(s.levels[1].to_bits()) << 32);
    let w1 = u64::from(s.levels[2].to_bits()) | (u64::from(s.levels[3].to_bits()) << 32);
    let w2 = u64::from(s.levels[4].to_bits()) | (u64::from(s.beat_accent.to_bits()) << 32);
    let w3 = s.timestamp_ms;
    let w4 = u64::from(s.is_active) | (u64::from(s.has_fresh_audio) << 8);
    [w0, w1, w2, w3, w4]
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Unpacks bit-packed IEEE-754 u32 floats and byte flags from u64 lanes"
)]
const fn unpack_snapshot(w: [u64; 5]) -> AudioLevelsSnapshot {
    AudioLevelsSnapshot {
        levels: [
            f32::from_bits(w[0] as u32),
            f32::from_bits((w[0] >> 32) as u32),
            f32::from_bits(w[1] as u32),
            f32::from_bits((w[1] >> 32) as u32),
            f32::from_bits(w[2] as u32),
        ],
        beat_accent: f32::from_bits((w[2] >> 32) as u32),
        timestamp_ms: w[3],
        is_active: w[4] as u8,
        has_fresh_audio: (w[4] >> 8) as u8,
        reserved: [0; 6],
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    use super::*;

    #[test]
    fn seqlock_roundtrips_and_never_tears_under_concurrent_writer() {
        let lock = Arc::new(AudioLevelsSeqLock::new());
        let done = Arc::new(AtomicBool::new(false));
        let writer_lock = Arc::clone(&lock);
        let writer_done = Arc::clone(&done);

        let writer = thread::spawn(move || {
            for i in 1_u32..2_000 {
                #[allow(clippy::cast_precision_loss, reason = "i < 2000")]
                let f = (i as f32) / 2000.0;
                writer_lock.write(AudioLevelsSnapshot {
                    levels: [f, f, f, f, f],
                    beat_accent: f,
                    timestamp_ms: u64::from(i) * 10,
                    is_active: u8::from(i % 2 == 0),
                    has_fresh_audio: 1,
                    reserved: [0; 6],
                });
            }
            writer_done.store(true, Ordering::Release);
        });

        while !done.load(Ordering::Acquire) {
            let snap = lock.read();
            let first = snap.levels[0];
            assert!((snap.levels[1] - first).abs() <= f32::EPSILON);
            assert!((snap.levels[4] - first).abs() <= f32::EPSILON);
            assert!((snap.beat_accent - first).abs() <= f32::EPSILON);
        }
        writer.join().unwrap();
    }
}
