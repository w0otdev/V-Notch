//! Pure safe frame-slot lifecycle, generation gating, 30 fps throttle, and ping-pong CPU buffer.

use crate::error::VnCoreError;
use crate::webcam::{DEFAULT_TARGET_FPS, MAX_PIXELS};

const NS_PER_SECOND: u64 = 1_000_000_000;

/// Computes buffer capacity with +25% headroom to avoid repeated reallocations on minor resize.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `width <= 0`, `height <= 0`, or pixels exceed `MAX_PIXELS`.
pub fn compute_frame_capacity(width: i32, height: i32) -> Result<(usize, usize), VnCoreError> {
    if width <= 0 || height <= 0 {
        return Err(VnCoreError::InvalidArg("frame dimensions must be positive"));
    }
    let pixels = i64::from(width) * i64::from(height);
    if pixels > i64::from(MAX_PIXELS) {
        return Err(VnCoreError::InvalidArg(
            "frame dimensions exceed MAX_PIXELS",
        ));
    }
    let required = usize::try_from(pixels * 4)
        .map_err(|_| VnCoreError::InvalidArg("frame byte size overflow"))?;
    let headroom = required.saturating_add(required / 4);
    Ok((required, headroom))
}

/// Metadata describing the latest CPU-converted `BGRA8` frame held in the front slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuFrameMeta {
    /// Capture generation (`fade_token`) that produced this frame.
    pub generation: u64,
    /// Frame width in pixels.
    pub width: i32,
    /// Frame height in pixels.
    pub height: i32,
    /// Valid byte length (`width * height * 4`).
    pub byte_len: usize,
}

/// Lifecycle phase of a webcam capture session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapturePhase {
    /// Inactive and idle.
    Idle,
    /// Async initialization is currently running (`is_active == true && is_starting == true`).
    Starting,
    /// Active (either streaming with reader or aborted post-activate while preserving active flag).
    Active,
    /// Graceful stop is draining teardown before the next start can run.
    Stopping,
}

/// Outcome of an asynchronous capture initialization attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartOutcome {
    /// Initialization failed before obtaining a capture/reader; deactivate session.
    FailedInactive,
    /// Context validation aborted mid-open; clear `is_starting` while keeping `is_active`.
    AbortedKeepActive,
    /// Capture and frame reader opened and attached successfully.
    AttachedReader,
}

/// Request descriptor for publishing a CPU-converted frame into the ping-pong slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuPublishRequest {
    /// Capture generation (`fade_token`) associated with this frame.
    pub generation: u64,
    /// Frame width in pixels.
    pub width: i32,
    /// Frame height in pixels.
    pub height: i32,
    /// Monotonic arrival timestamp in nanoseconds.
    pub now_ns: u64,
}

/// Current synchronization state of [`WebcamFrameSlot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameSlotState {
    /// Idle: ready to accept the next frame once throttle permits.
    Idle,
    /// A GPU frame lease is pending completion or UI consumption.
    GpuPending,
    /// A CPU frame is waiting in the front buffer or leased to the UI consumer.
    CpuReady,
}

/// Snapshot of lifecycle flags matching `VnWebcamStatePod`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebcamLifecycleSnapshot {
    /// Monotonic generation / fade token.
    pub generation: u64,
    /// Current capture lifecycle phase.
    pub phase: CapturePhase,
    /// Whether a frame reader is currently attached.
    pub has_reader: bool,
    /// Whether the D3D11/D3D9 GPU fast-path is enabled for this session.
    pub gpu_enabled: bool,
}

impl WebcamLifecycleSnapshot {
    /// Returns `true` when capture is logically active (`Starting` or `Active`).
    #[must_use]
    pub const fn is_active(self) -> bool {
        matches!(self.phase, CapturePhase::Starting | CapturePhase::Active)
    }

    /// Returns `true` when an async start attempt is in progress.
    #[must_use]
    pub const fn is_starting(self) -> bool {
        matches!(self.phase, CapturePhase::Starting)
    }

    /// Returns `true` when a graceful stop is in flight.
    #[must_use]
    pub const fn is_stopping(self) -> bool {
        matches!(self.phase, CapturePhase::Stopping)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InFlightLease {
    None,
    GpuPending,
    CpuHeld,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GpuMode {
    Enabled,
    Disabled,
}

/// State machine coordinating lifecycle transitions, 30 fps throttle, and 2-deep CPU ping-pong.
#[derive(Debug)]
pub struct WebcamFrameSlot {
    generation: u64,
    phase: CapturePhase,
    has_reader: bool,
    gpu_mode: GpuMode,
    frame_interval_ns: u64,
    last_frame_ns: Option<u64>,
    in_flight: InFlightLease,
    cpu_front: Vec<u8>,
    cpu_back: Vec<u8>,
    front_meta: Option<CpuFrameMeta>,
}

impl Default for WebcamFrameSlot {
    fn default() -> Self {
        Self::new(DEFAULT_TARGET_FPS, true)
    }
}

impl WebcamFrameSlot {
    /// Creates a new idle frame slot with `target_fps` cap (`0` disables throttling).
    #[must_use]
    pub const fn new(target_fps: u32, gpu_enabled: bool) -> Self {
        let frame_interval_ns = if target_fps == 0 {
            0
        } else {
            NS_PER_SECOND / (target_fps as u64)
        };
        Self {
            generation: 0,
            phase: CapturePhase::Idle,
            has_reader: false,
            gpu_mode: if gpu_enabled {
                GpuMode::Enabled
            } else {
                GpuMode::Disabled
            },
            frame_interval_ns,
            last_frame_ns: None,
            in_flight: InFlightLease::None,
            cpu_front: Vec::new(),
            cpu_back: Vec::new(),
            front_meta: None,
        }
    }

    /// Updates target frame rate (`0` disables throttling).
    pub const fn set_target_fps(&mut self, target_fps: u32) {
        self.frame_interval_ns = if target_fps == 0 {
            0
        } else {
            NS_PER_SECOND / (target_fps as u64)
        };
    }

    /// Advances and returns the monotonic fade/generation token.
    pub const fn next_generation(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    /// Returns a snapshot of the current lifecycle state.
    #[must_use]
    pub const fn snapshot(&self) -> WebcamLifecycleSnapshot {
        WebcamLifecycleSnapshot {
            generation: self.generation,
            phase: self.phase,
            has_reader: self.has_reader,
            gpu_enabled: matches!(self.gpu_mode, GpuMode::Enabled),
        }
    }

    /// Returns the current slot synchronization state.
    #[must_use]
    pub const fn slot_state(&self) -> FrameSlotState {
        match self.in_flight {
            InFlightLease::GpuPending => FrameSlotState::GpuPending,
            InFlightLease::CpuHeld => FrameSlotState::CpuReady,
            InFlightLease::None => {
                if self.front_meta.is_some() {
                    FrameSlotState::CpuReady
                } else {
                    FrameSlotState::Idle
                }
            }
        }
    }

    /// Attempts to enter the `Starting` phase; returns `None` if stopping, starting, or active with a reader.
    pub fn try_begin_start(&mut self) -> Option<u64> {
        let already_running = self.phase == CapturePhase::Stopping
            || self.phase == CapturePhase::Starting
            || (self.phase == CapturePhase::Active && self.has_reader);
        if already_running {
            return None;
        }
        self.phase = CapturePhase::Starting;
        self.last_frame_ns = None;
        self.generation += 1;
        Some(self.generation)
    }

    /// Completes an in-flight start attempt if `generation` is still current.
    pub const fn finish_start_attempt(&mut self, generation: u64, outcome: StartOutcome) {
        if generation != self.generation {
            return;
        }
        match outcome {
            StartOutcome::FailedInactive => {
                self.phase = CapturePhase::Idle;
                self.has_reader = false;
            }
            StartOutcome::AbortedKeepActive => {
                self.phase = CapturePhase::Active;
                self.has_reader = false;
            }
            StartOutcome::AttachedReader => {
                self.phase = CapturePhase::Active;
                self.has_reader = true;
            }
        }
    }

    /// Begins a graceful stop that blocks subsequent `try_begin_start` calls until `end_graceful_stop`.
    pub fn try_begin_graceful_stop(&mut self) -> (bool, u64) {
        if self.phase == CapturePhase::Stopping {
            return (false, self.generation);
        }
        self.phase = CapturePhase::Stopping;
        self.has_reader = false;
        self.generation += 1;
        self.discard_stopped_buffers();
        (true, self.generation)
    }

    /// Completes a graceful stop only when `generation` matches the token issued by `try_begin_graceful_stop`.
    pub const fn end_graceful_stop(&mut self, generation: u64) -> bool {
        if generation != self.generation || !matches!(self.phase, CapturePhase::Stopping) {
            return false;
        }
        self.phase = CapturePhase::Idle;
        true
    }

    /// Immediately detaches the session for stop/dispose and invalidates in-flight frames.
    pub fn detach_for_stop(&mut self) -> u64 {
        self.phase = CapturePhase::Idle;
        self.has_reader = false;
        self.generation += 1;
        self.discard_stopped_buffers();
        self.generation
    }

    /// Drops controller buffer ownership while letting any active UI lease finish cleanly.
    pub fn discard_stopped_buffers(&mut self) {
        if matches!(self.phase, CapturePhase::Starting | CapturePhase::Active) {
            return;
        }
        if matches!(self.in_flight, InFlightLease::GpuPending) {
            self.in_flight = InFlightLease::None;
        }
        self.front_meta = None;
        self.cpu_back.clear();
        self.cpu_back.shrink_to_fit();
        if !matches!(self.in_flight, InFlightLease::CpuHeld) {
            self.cpu_front.clear();
            self.cpu_front.shrink_to_fit();
        }
    }

    /// Checks whether a frame arriving at `now_ns` for `generation` passes lifecycle, throttle, and lease gates.
    #[must_use]
    pub fn can_accept_frame(&self, generation: u64, now_ns: u64) -> bool {
        let is_active = matches!(self.phase, CapturePhase::Starting | CapturePhase::Active);
        if !is_active || generation != self.generation {
            return false;
        }
        if !matches!(self.in_flight, InFlightLease::None) || self.front_meta.is_some() {
            return false;
        }
        match self.last_frame_ns {
            Some(prev) => now_ns.saturating_sub(prev) >= self.frame_interval_ns,
            None => true,
        }
    }

    /// Marks the 1-deep GPU lease slot busy for `generation` and updates the throttle timestamp.
    pub fn mark_gpu_pending(&mut self, generation: u64, now_ns: u64) -> bool {
        if !self.can_accept_frame(generation, now_ns) {
            return false;
        }
        self.in_flight = InFlightLease::GpuPending;
        self.last_frame_ns = Some(now_ns);
        true
    }

    /// Clears the GPU pending flag (after present completion or device-loss fallback).
    pub const fn clear_gpu_pending(&mut self, disable_gpu: bool) {
        if matches!(self.in_flight, InFlightLease::GpuPending) {
            self.in_flight = InFlightLease::None;
        }
        if disable_gpu {
            self.gpu_mode = GpuMode::Disabled;
        }
    }

    /// Writes a converted CPU `BGRA8` frame into the ping-pong back buffer and swaps it to front.
    ///
    /// Returns `Ok(true)` if published or `Ok(false)` if dropped by lifecycle, throttle, or lease gates.
    /// Reuses existing capacity (+25% headroom on growth) so steady-state frames allocate `0` bytes.
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` if `(width, height)` is invalid or `writer` fails.
    pub fn publish_cpu_frame<F>(
        &mut self,
        req: CpuPublishRequest,
        writer: F,
    ) -> Result<bool, VnCoreError>
    where
        F: FnOnce(&mut [u8]) -> Result<(), VnCoreError>,
    {
        if !self.can_accept_frame(req.generation, req.now_ns) {
            return Ok(false);
        }
        let (required, headroom) = compute_frame_capacity(req.width, req.height)?;
        if self.cpu_back.len() < required {
            self.cpu_back.resize(headroom, 0);
        }
        writer(&mut self.cpu_back[..required])?;
        let still_active = matches!(self.phase, CapturePhase::Starting | CapturePhase::Active);
        if !still_active || req.generation != self.generation {
            return Ok(false);
        }
        self.last_frame_ns = Some(req.now_ns);
        std::mem::swap(&mut self.cpu_front, &mut self.cpu_back);
        self.front_meta = Some(CpuFrameMeta {
            generation: req.generation,
            width: req.width,
            height: req.height,
            byte_len: required,
        });
        Ok(true)
    }

    /// Returns metadata and pixels for the front CPU frame without consuming it or starting a lease.
    #[must_use]
    pub fn peek_cpu_front(&self) -> Option<(CpuFrameMeta, &[u8])> {
        let meta = self.front_meta?;
        Some((meta, &self.cpu_front[..meta.byte_len]))
    }

    /// Acquires the ready front CPU frame for UI presentation, holding the 1-deep CPU lease until released.
    pub fn take_cpu_front(&mut self) -> Option<(CpuFrameMeta, &[u8])> {
        let meta = self.front_meta.take()?;
        self.in_flight = InFlightLease::CpuHeld;
        Some((meta, &self.cpu_front[..meta.byte_len]))
    }

    /// Releases the CPU frame lease after UI upload/copy finishes.
    pub fn release_cpu_lease(&mut self) {
        if matches!(self.in_flight, InFlightLease::CpuHeld) {
            self.in_flight = InFlightLease::None;
        }
        if !matches!(self.phase, CapturePhase::Starting | CapturePhase::Active) {
            self.cpu_front.clear();
            self.cpu_front.shrink_to_fit();
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn req(generation: u64, width: i32, height: i32, now_ns: u64) -> CpuPublishRequest {
        CpuPublishRequest {
            generation,
            width,
            height,
            now_ns,
        }
    }

    #[test]
    fn lifecycle_graceful_stop_token_and_detach() {
        let mut slot = WebcamFrameSlot::default();
        assert_eq!(slot.snapshot().generation, 0);
        assert_eq!(slot.next_generation(), 1);

        let (started_stop, stop_tok) = slot.try_begin_graceful_stop();
        assert!(started_stop);
        assert_eq!(stop_tok, 2);
        assert!(slot.snapshot().is_stopping());

        assert_eq!(slot.try_begin_graceful_stop(), (false, 2));
        assert!(!slot.end_graceful_stop(stop_tok - 1));
        assert!(slot.snapshot().is_stopping());
        assert!(slot.try_begin_start().is_none());

        assert!(slot.end_graceful_stop(stop_tok));
        assert!(!slot.snapshot().is_stopping());

        let generation = slot.try_begin_start().unwrap();
        assert_eq!(generation, 3);
        assert!(slot.snapshot().is_active());
        assert!(slot.snapshot().is_starting());

        slot.finish_start_attempt(generation, StartOutcome::AttachedReader);
        assert!(!slot.snapshot().is_starting());
        assert!(slot.snapshot().has_reader);
        assert!(slot.try_begin_start().is_none());

        assert_eq!(slot.detach_for_stop(), 4);
        assert!(!slot.snapshot().is_active());
        assert!(!slot.snapshot().has_reader);
    }

    #[test]
    fn cpu_ping_pong_headroom_and_lease_gate() {
        let mut slot = WebcamFrameSlot::new(30, false);
        let generation = slot.try_begin_start().unwrap();
        slot.finish_start_attempt(generation, StartOutcome::AbortedKeepActive);

        let published = slot
            .publish_cpu_frame(req(generation, 8, 4, 1_000_000), |buf| {
                buf.fill(0x2A);
                Ok(())
            })
            .unwrap();
        assert!(published);
        assert!(slot.cpu_front.len() >= 160);

        let (meta, bytes) = slot.take_cpu_front().unwrap();
        assert_eq!(meta.byte_len, 128);
        assert!(bytes.iter().all(|&b| b == 0x2A));

        let dropped_busy = slot
            .publish_cpu_frame(req(generation, 8, 4, 60_000_000), |_| Ok(()))
            .unwrap();
        assert!(!dropped_busy);
        slot.release_cpu_lease();
    }

    #[test]
    fn cpu_throttle_and_generation_gate() {
        let mut slot = WebcamFrameSlot::new(30, false);
        let generation = slot.try_begin_start().unwrap();
        assert!(
            slot.publish_cpu_frame(req(generation, 4, 4, 1_000_000), |b| {
                b.fill(1);
                Ok(())
            })
            .unwrap()
        );
        let _ = slot.take_cpu_front().unwrap();
        slot.release_cpu_lease();

        assert!(
            !slot
                .publish_cpu_frame(req(generation, 4, 4, 10_000_000), |_| Ok(()))
                .unwrap()
        );
        assert!(
            slot.publish_cpu_frame(req(generation, 4, 4, 50_000_000), |b| {
                b.fill(2);
                Ok(())
            })
            .unwrap()
        );
        let (_, bytes2) = slot.take_cpu_front().unwrap();
        assert_eq!(bytes2[0], 2);
        slot.release_cpu_lease();

        assert!(
            !slot
                .publish_cpu_frame(req(generation - 1, 4, 4, 120_000_000), |_| Ok(()))
                .unwrap()
        );
    }

    #[test]
    fn gpu_pending_and_fallback_transitions() {
        let mut slot = WebcamFrameSlot::default();
        let generation = slot.try_begin_start().unwrap();
        assert!(slot.mark_gpu_pending(generation, 0));
        assert_eq!(slot.slot_state(), FrameSlotState::GpuPending);
        assert!(!slot.mark_gpu_pending(generation, 100_000_000));

        slot.clear_gpu_pending(true);
        assert_eq!(slot.slot_state(), FrameSlotState::Idle);
        assert!(!slot.snapshot().gpu_enabled);
    }

    #[test]
    fn peek_cpu_front_preserves_frame_until_take_cpu_front() {
        let mut slot = WebcamFrameSlot::new(30, false);
        let gen1 = slot.try_begin_start().unwrap();
        assert!(
            slot.publish_cpu_frame(req(gen1, 2, 1, 50_000_000), |buf| {
                buf.copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
                Ok(())
            })
            .unwrap()
        );
        let (peek_meta, peek_bytes) = slot.peek_cpu_front().unwrap();
        assert_eq!(peek_meta.byte_len, 8);
        assert_eq!(peek_bytes, &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(slot.slot_state(), FrameSlotState::CpuReady);

        let (take_meta, take_bytes) = slot.take_cpu_front().unwrap();
        assert_eq!(take_meta, peek_meta);
        assert_eq!(take_bytes, &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(slot.peek_cpu_front().is_none());
        slot.release_cpu_lease();
        assert_eq!(slot.slot_state(), FrameSlotState::Idle);
    }

    proptest! {
        #![proptest_config(crate::webcam::miri_safe_proptest_config())]

        #[test]
        fn steady_state_ping_pong_never_reallocates_at_fixed_resolution(
            frames in 2usize..16,
            w in 2i32..32,
            h in 2i32..32,
        ) {
            let mut slot = WebcamFrameSlot::new(30, false);
            let generation = slot.try_begin_start().unwrap();
            for idx in 0..2u64 {
                let ts = idx * 50_000_000;
                let ok = slot
                    .publish_cpu_frame(req(generation, w, h, ts), |b| {
                        b.fill(1);
                        Ok(())
                    })
                    .unwrap();
                prop_assert!(ok);
                let _ = slot.take_cpu_front().unwrap();
                slot.release_cpu_lease();
            }
            let front_cap = slot.cpu_front.capacity();
            let back_cap = slot.cpu_back.capacity();
            for idx in 2..frames as u64 {
                let ts = idx * 50_000_000;
                let ok = slot
                    .publish_cpu_frame(req(generation, w, h, ts), |b| {
                        b.fill(2);
                        Ok(())
                    })
                    .unwrap();
                prop_assert!(ok);
                prop_assert_eq!(slot.cpu_front.capacity(), front_cap);
                prop_assert_eq!(slot.cpu_back.capacity(), back_cap);
                let _ = slot.take_cpu_front().unwrap();
                slot.release_cpu_lease();
            }
        }
    }
}
