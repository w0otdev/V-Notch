//! `MusicVisualizer` uses the same M07 spectrum, smoothing and DPI-snapped geometry as WPF.
use crate::canvas::{Target, WHITE};
use crate::media::report;
use std::sync::{Arc, Mutex};
use std::thread;
use vnotch_core::audio::dsp::{BarFrameBuffers, BarFrameInput, bar_frame, compute_hashes_str};
use vnotch_core::foundation::visualizer::{
    VisualizerMorphInput, VisualizerStepInput, check_bars_settled, visualizer_compute_morph_quads,
    visualizer_step_bars,
};
use vnotch_rust::events::{EventQueue, ShellEvent};
use vnotch_rust::sys::m07::{loopback, mixer, seqlock::AudioLevelsSnapshot};
use vnotch_rust::sys::m10::MediaSnapshot;

const IDLE_STOP_MS: f64 = 2_000.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_levels_expire_and_inactive_devices_cannot_drive_bars() {
        let mut frame = AudioLevelsSnapshot {
            is_active: 1,
            has_fresh_audio: 1,
            timestamp_ms: 100,
            ..Default::default()
        };
        assert!(fresh(&frame, 900));
        assert!(!fresh(&frame, 901));
        frame.is_active = 0;
        assert!(!fresh(&frame, 100));
    }

    #[test]
    fn sampling_twice_in_one_frame_does_not_accelerate_the_spectrum() {
        let mut bars = Bars::default();
        bars.track(&MediaSnapshot {
            track: "A".into(),
            ..Default::default()
        });
        let levels = AudioLevelsSnapshot {
            levels: [0.4, 0.2, 0.6, 0.8, 0.3],
            is_active: 1,
            has_fresh_audio: 1,
            ..Default::default()
        };
        for tick in 0..30 {
            bars.advance(f64::from(tick) * 16.0, true, levels);
        }
        assert!(bars.heights.iter().any(|h| *h > 0.1));
        let before = bars.heights;
        bars.advance(464.0, true, levels);
        assert_eq!(bars.heights, before);
    }

    #[test]
    fn reduced_motion_holds_quiet_bars_and_still_displays_live_spectrum() {
        let mut bars = Bars::default();
        bars.set_reduced(true);
        bars.advance(100.0, true, AudioLevelsSnapshot::default());
        assert_eq!(bars.heights, [0.08; 5]);
        assert_eq!(bars.opacity, 1.0);
        bars.advance(
            115.0,
            true,
            AudioLevelsSnapshot {
                has_fresh_audio: 1,
                is_active: 1,
                ..Default::default()
            },
        );
        assert_eq!(bars.heights, [0.08; 5]);
        let audio = AudioLevelsSnapshot {
            levels: [0.6; 5],
            has_fresh_audio: 1,
            is_active: 1,
            ..Default::default()
        };
        bars.advance(130.0, true, audio);
        assert!(bars.heights.iter().any(|&h| h > 0.08));
        bars.set_buffering(true);
        bars.advance(145.0, true, audio);
        assert_eq!(bars.heights, [0.08; 5]);
        bars.set_buffering(false);
        bars.advance(160.0, false, audio);
        assert_eq!(bars.heights, [0.08; 5]);
        assert_eq!(bars.opacity, 0.5);
        assert!(bars.settled);
    }

    #[test]
    fn buffering_keeps_bars_active_and_linear_blend_brightens_toward_white() {
        let mut bars = Bars::default();
        bars.set_buffering(true);
        bars.advance(16.0, false, AudioLevelsSnapshot::default());
        assert!(!bars.settled);
        let dark = [100, 40, 20];
        let half = blend_linear_white(dark, 0.5);
        assert!(half[0] > 180 && half[1] > 175 && half[2] > 175);
        assert_eq!(blend_linear_white(dark, 0.0), dark);
        assert_eq!(blend_linear_white(dark, 1.0), WHITE);
    }

    #[test]
    fn default_device_notification_marks_system_default_capture_stale() {
        let queue = Arc::new(EventQueue::new(4, 0, 0));
        let capture = Capture {
            device: String::new(),
            slot: Arc::new(Mutex::new(StartupSlot::Pending)),
            handle: None,
            volume_source: None,
            endpoint_events: Some(Arc::clone(&queue)),
        };
        assert!(!capture.default_device_changed());
        assert!(
            queue
                .push(ShellEvent::AudioVolumeEndpointsChanged { flow: 0 })
                .is_ok()
        );
        assert!(capture.default_device_changed());
    }

    #[test]
    fn spectrum_idle_grace_stops_capture_after_two_seconds_and_resets_when_active() {
        let mut spectrum = Spectrum {
            capture: Some(Capture {
                device: String::new(),
                slot: Arc::new(Mutex::new(StartupSlot::Pending)),
                handle: None,
                volume_source: None,
                endpoint_events: None,
            }),
            retry: 0.0,
            idle_since: None,
        };
        // Still settling bars -> keeps capture warm and no idle timer yet.
        let _ = spectrum.sample_for_state(None, false, 1_000.0);
        assert!(spectrum.capture.is_some());
        assert_eq!(spectrum.idle_deadline(), None);

        // Settled -> arms 2s deadline without tearing down immediately.
        let _ = spectrum.sample_for_state(None, true, 1_500.0);
        assert!(spectrum.capture.is_some());
        assert_eq!(spectrum.idle_deadline(), Some(3_500.0));
        assert!(!spectrum.poll_idle_stop(3_499.0));
        assert!(spectrum.capture.is_some());

        // Past 2s -> drops capture cleanly.
        assert!(spectrum.poll_idle_stop(3_500.0));
        assert!(spectrum.capture.is_none());
        assert_eq!(spectrum.idle_deadline(), None);
    }

    #[test]
    fn cancelled_startup_slot_prevents_publishing_late_capture() {
        let slot = Arc::new(Mutex::new(StartupSlot::Cancelled));
        let mut capture = Capture {
            device: String::new(),
            slot: Arc::clone(&slot),
            handle: None,
            volume_source: None,
            endpoint_events: None,
        };
        assert!(capture.read().is_none());
    }
}

fn fresh(snapshot: &AudioLevelsSnapshot, now: u64) -> bool {
    snapshot.is_active != 0
        && snapshot.has_fresh_audio != 0
        && now.saturating_sub(snapshot.timestamp_ms) <= 800
}

struct StartedCapture {
    handle: i64,
    volume_source: Option<i64>,
}

enum StartupSlot {
    Pending,
    Ready(StartedCapture),
    Failed,
    Taken,
    Cancelled,
}

fn close_capture_resources(handle: Option<i64>, volume_source: Option<i64>) {
    if let Some(handle) = handle
        && !loopback::stop_loopback(handle)
    {
        report(format_args!("Spectrum endpoint was already closed"));
    }
    if let Some(source) = volume_source {
        let _ = mixer::volume_source_destroy(source);
    }
}

struct Capture {
    device: String,
    slot: Arc<Mutex<StartupSlot>>,
    handle: Option<i64>,
    volume_source: Option<i64>,
    endpoint_events: Option<Arc<EventQueue<ShellEvent>>>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        let pending = {
            let mut guard = self
                .slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::replace(&mut *guard, StartupSlot::Cancelled)
        };
        if let StartupSlot::Ready(started) = pending {
            if self.handle.is_none() {
                self.handle = Some(started.handle);
            }
            if self.volume_source.is_none() {
                self.volume_source = started.volume_source;
            }
        }
        close_capture_resources(self.handle.take(), self.volume_source.take());
    }
}

fn slot_cancelled(slot: &Mutex<StartupSlot>) -> bool {
    matches!(
        *slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        StartupSlot::Cancelled
    )
}

fn finish_capture_start(
    slot: &Mutex<StartupSlot>,
    started: Result<StartedCapture, (vnotch_core::VnCoreError, i32)>,
    fallback_source: Option<i64>,
) {
    match started {
        Ok(capture) => {
            let mut guard = slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if matches!(*guard, StartupSlot::Pending) {
                *guard = StartupSlot::Ready(capture);
            } else {
                drop(guard);
                close_capture_resources(Some(capture.handle), capture.volume_source);
            }
        }
        Err((error, hr)) => {
            report(format_args!("Spectrum startup: {error} ({hr})"));
            close_capture_resources(None, fallback_source);
            let mut guard = slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if matches!(*guard, StartupSlot::Pending) {
                *guard = StartupSlot::Failed;
            }
        }
    }
}

fn run_capture_starter(
    id: &[u16],
    slot: &Mutex<StartupSlot>,
    endpoint_events: Option<Arc<EventQueue<ShellEvent>>>,
) {
    if slot_cancelled(slot) {
        return;
    }
    let device = (!id.is_empty()).then_some(id);
    let volume_source = endpoint_events
        .and_then(|queue| mixer::volume_source_create(false, Some(queue), None).ok());
    if slot_cancelled(slot) {
        close_capture_resources(None, volume_source);
        return;
    }
    let started = loopback::start_loopback(device, None, loopback::LegacyCallbacks::default()).map(
        |(handle, _, _)| StartedCapture {
            handle,
            volume_source,
        },
    );
    finish_capture_start(slot, started, volume_source);
}

impl Capture {
    fn start(device: &str) -> std::io::Result<Self> {
        let slot = Arc::new(Mutex::new(StartupSlot::Pending));
        let worker_slot = Arc::clone(&slot);
        let id: Vec<_> = device.encode_utf16().collect();
        let endpoint_events = device
            .is_empty()
            .then(|| Arc::new(EventQueue::new(4, 0, 0)));
        let worker_events = endpoint_events.clone();
        // Start WASAPI off the UI thread, hand the handle to `Capture`, and exit immediately
        // instead of holding a persistent wrapper thread for the lifetime of the session.
        thread::Builder::new()
            .name("preview-spectrum-init".into())
            .stack_size(384 * 1024)
            .spawn(move || run_capture_starter(&id, &worker_slot, worker_events))?;
        Ok(Self {
            device: device.into(),
            slot,
            handle: None,
            volume_source: None,
            endpoint_events,
        })
    }

    fn default_device_changed(&self) -> bool {
        self.endpoint_events
            .as_ref()
            .is_some_and(|queue| queue.drain_latest().is_some())
    }

    fn read(&mut self) -> Option<AudioLevelsSnapshot> {
        if self.handle.is_none() {
            let state = {
                let mut guard = self
                    .slot
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match *guard {
                    StartupSlot::Ready(_) => std::mem::replace(&mut *guard, StartupSlot::Taken),
                    StartupSlot::Pending => return Some(AudioLevelsSnapshot::default()),
                    StartupSlot::Failed | StartupSlot::Taken | StartupSlot::Cancelled => {
                        return None;
                    }
                }
            };
            if let StartupSlot::Ready(started) = state {
                self.handle = Some(started.handle);
                self.volume_source = started.volume_source;
            }
        }
        loopback::poll_loopback_levels(self.handle?).filter(|levels| levels.is_active != 0)
    }
}

#[derive(Default)]
pub struct Spectrum {
    capture: Option<Capture>,
    retry: f64,
    idle_since: Option<f64>,
}

impl Spectrum {
    pub fn stop(&mut self) {
        self.capture = None;
        self.retry = 0.0;
        self.idle_since = None;
    }

    pub fn idle_deadline(&self) -> Option<f64> {
        self.capture
            .as_ref()
            .and(self.idle_since)
            .map(|since| since + IDLE_STOP_MS)
    }

    pub fn poll_idle_stop(&mut self, now: f64) -> bool {
        if self.capture.is_some()
            && self
                .idle_since
                .is_some_and(|since| now - since >= IDLE_STOP_MS)
        {
            self.stop();
            return true;
        }
        false
    }

    pub fn sample_for_state(
        &mut self,
        device: Option<&str>,
        idle_settled: bool,
        now: f64,
    ) -> AudioLevelsSnapshot {
        let Some(id) = device else {
            if self.capture.is_none() {
                self.retry = 0.0;
                self.idle_since = None;
            } else if idle_settled {
                let since = *self.idle_since.get_or_insert(now);
                if now - since >= IDLE_STOP_MS {
                    self.stop();
                }
            } else {
                self.idle_since = None;
            }
            return AudioLevelsSnapshot::default();
        };
        self.sample_active(id, now)
    }

    fn sample_active(&mut self, id: &str, now: f64) -> AudioLevelsSnapshot {
        self.idle_since = None;
        if self
            .capture
            .as_ref()
            .is_some_and(|capture| capture.device != id || capture.default_device_changed())
        {
            self.capture = None;
            self.retry = 0.0;
        }
        if self.capture.is_none() && now >= self.retry {
            match Capture::start(id) {
                Ok(capture) => self.capture = Some(capture),
                Err(error) => {
                    self.retry = now + 2500.0;
                    report(format_args!("Spectrum worker: {error}"));
                }
            }
        }
        if let Some(capture) = &mut self.capture {
            if let Some(mut levels) = capture.read() {
                // SAFETY: GetTickCount64 has no preconditions and matches the M07 timestamp clock.
                let tick =
                    unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
                if !fresh(&levels, tick) {
                    levels = AudioLevelsSnapshot::default();
                }
                return levels;
            }
            self.capture = None;
            self.retry = now + 2500.0;
        }
        AudioLevelsSnapshot::default()
    }
}

pub struct Bars {
    signature: String,
    last: Option<f64>,
    seeds: [u32; 5],
    floor: [u32; 5],
    current: [f64; 5],
    smoothed: [f64; 5],
    buffering: bool,
    reduced: bool,
    pub heights: [f64; 5],
    pub opacity: f64,
    pub settled: bool,
}

impl Default for Bars {
    fn default() -> Self {
        Self {
            signature: String::new(),
            last: None,
            seeds: [0; 5],
            floor: [0; 5],
            current: [0.08; 5],
            smoothed: [0.08; 5],
            buffering: false,
            reduced: false,
            heights: [0.08; 5],
            opacity: 0.2,
            settled: false,
        }
    }
}

impl Bars {
    pub fn set_reduced(&mut self, reduced: bool) {
        self.reduced = reduced;
    }

    pub fn set_buffering(&mut self, buffering: bool) {
        self.buffering = buffering;
    }

    pub fn track(&mut self, snapshot: &MediaSnapshot) -> bool {
        let suffix = if snapshot.is_metadata_pending {
            "|pending"
        } else {
            ""
        };
        let key = format!(
            "{}|{}|{}{suffix}",
            snapshot.track, snapshot.artist, snapshot.media_source
        );
        if key == self.signature {
            return false;
        }
        compute_hashes_str(&key, &mut self.seeds, &mut self.floor);
        self.signature = key;
        true
    }

    pub fn advance(&mut self, now: f64, playing: bool, levels: AudioLevelsSnapshot) {
        if self.last.is_some_and(|last| now <= last) {
            return;
        }
        let dt = self
            .last
            .replace(now)
            .map_or(1.0 / 60.0, |last| ((now - last) / 1000.0).min(0.05));
        if self.reduced && self.advance_reduced_rest(playing, &levels) {
            return;
        }
        self.step_bars((dt, now), playing, &levels);
    }

    fn advance_reduced_rest(&mut self, playing: bool, levels: &AudioLevelsSnapshot) -> bool {
        let active = playing || self.buffering;
        self.opacity = if active { 1.0 } else { 0.5 };
        // The DSP generates a synthetic pulse for buffering and silent input.
        let has_signal = levels.is_active != 0
            && levels.has_fresh_audio != 0
            && levels.levels.iter().any(|&level| level > 0.0);
        if !active || self.buffering || !has_signal {
            self.current = [0.08; 5];
            self.heights = self.current;
            self.smoothed = self.current;
            self.settled = !active;
            return true;
        }
        false
    }

    fn step_bars(&mut self, (dt, now): (f64, f64), playing: bool, levels: &AudioLevelsSnapshot) {
        let state = if self.buffering {
            3
        } else if playing {
            1
        } else {
            2
        };
        let input = BarFrameInput {
            state,
            dt,
            total_sec: now / 1000.0,
            has_fresh_audio: levels.has_fresh_audio != 0,
            beat_accent: f64::from(levels.beat_accent),
            levels: &levels.levels,
            no_audio_hash: &self.seeds,
            floor_hash: &self.floor,
        };
        let old_opacity = self.opacity;
        let settled = bar_frame(
            &input,
            &mut BarFrameBuffers {
                current_opacity: &mut self.opacity,
                current_heights: &mut self.current,
                smoothed_heights: &mut self.smoothed,
                sorted_heights: &mut [0.0; 5],
                draw_heights: &mut self.heights,
            },
        );
        self.settled = !playing && !self.buffering && settled && self.at_rest(old_opacity);
    }

    fn at_rest(&self, old_opacity: f64) -> bool {
        (old_opacity - self.opacity).abs() <= 0.0001
            && check_bars_settled(
                Some(&self.current),
                Some(&self.smoothed),
                self.current.len(),
            )
    }

    pub fn draw(
        &self,
        mut target: Target<'_>,
        (axes, color): ((f64, f64), [u8; 3]),
        feedback: Feedback,
    ) -> crate::Result<()> {
        let mut rects = [0.0; 20];
        let shape = visualizer_step_bars(
            &VisualizerStepInput {
                current_heights: Some(&self.current),
                smoothed_heights: Some(&self.smoothed),
                draw_heights: Some(&self.heights),
                bar_count: 5,
                width: 20.0,
                height: 17.0,
                dpi_scale_x: target.scale,
                dpi_scale_y: target.scale,
                current_opacity: self.opacity,
                icon_mix: feedback.icon,
            },
            Some(&mut rects),
        )?;
        target.opacity *= shape.frame_opacity;
        let opacity = target.opacity;
        if shape.bars_opacity > 0.0 {
            target.opacity = opacity * shape.bars_opacity;
            Self::draw_bars(&mut target, axes, (shape.corner_radius, color), &rects);
        }
        if shape.morph_opacity > 0.0 {
            target.opacity = opacity * shape.morph_opacity;
            feedback.draw(&mut target, (axes, color), &rects)?;
        }
        Ok(())
    }

    fn draw_bars(
        target: &mut Target<'_>,
        (sx, sy): (f64, f64),
        (radius, color): (f64, [u8; 3]),
        rects: &[f64; 20],
    ) {
        for row in target.clip.top..target.clip.bottom {
            let y = ((f64::from(row) + 0.5) / target.scale - target.origin.1) / sy;
            for col in target.clip.left..target.clip.right {
                let x = ((f64::from(col) + 0.5) / target.scale - target.origin.0) / sx;
                let mut alpha = 0.0;
                for &[left, top, width, height] in rects.as_chunks::<4>().0 {
                    let dx = x - left - width / 2.0;
                    let dy = (top + radius - y).max(y - top - height + radius).max(0.0);
                    let distance = dx.hypot(dy) - radius;
                    // The XAML blur softens each edge within the small 20x17 DIP control.
                    let t = ((y - top) / height.max(1.0)).clamp(0.0, 1.0);
                    let brightness = 1.0 - 0.45 * t;
                    alpha += (0.5 - distance * target.scale / 1.5).clamp(0.0, 1.0) * brightness;
                }
                target.blend((col, row), color, alpha.min(1.0));
            }
        }
    }
}

#[derive(Default, Clone, Copy)]
pub struct Feedback {
    pub icon: f64,
    pub check: f64,
    pub play: f64,
}

impl Feedback {
    fn morph_points(self, rects: &[f64; 20]) -> crate::Result<[f64; 40]> {
        let mut points = [0.0; 40];
        visualizer_compute_morph_quads(
            &VisualizerMorphInput {
                width: 20.0,
                height: 17.0,
                bar_count: 5,
                icon_mix: self.icon,
                check_mix: self.check,
                play_mix: self.play,
            },
            rects,
            &mut points,
        )?;
        Ok(points)
    }

    fn draw(
        self,
        target: &mut Target<'_>,
        ((sx, sy), color): ((f64, f64), [u8; 3]),
        rects: &[f64; 20],
    ) -> crate::Result<()> {
        let points = self.morph_points(rects)?;
        // Sample all five slices as one path, so shared edges stay opaque.
        let dx = 1.0 / (target.scale * sx);
        let dy = 1.0 / (target.scale * sy);
        let ink = blend_linear_white(color, self.icon.max(self.check));
        for col in target.clip.left..target.clip.right {
            let x = ((f64::from(col) + 0.5) / target.scale - target.origin.0) / sx;
            let spans =
                [-0.6, -0.2, 0.2, 0.6].map(|offset| vertical_span(&points, x + dx * offset));
            if spans.iter().all(Option::is_none) {
                continue;
            }
            for row in target.clip.top..target.clip.bottom {
                let y = ((f64::from(row) + 0.5) / target.scale - target.origin.1) / sy;
                let mut coverage = 0.0;
                for &(top, bottom) in spans.iter().flatten() {
                    let edge = (y - top).min(bottom - y);
                    coverage += (0.5 + edge / (dy * 1.5)).clamp(0.0, 1.0);
                }
                let brightness = 1.0 - 0.45 * (1.0 - self.icon) * (y / 17.0).clamp(0.0, 1.0);
                target.blend((col, row), ink, coverage * 0.25 * brightness);
            }
        }
        Ok(())
    }
}

fn blend_linear_white(color: [u8; 3], mix_val: f64) -> [u8; 3] {
    let t = mix_val.clamp(0.0, 1.0);
    if t <= 0.0 {
        return color;
    }
    if t >= 1.0 {
        return WHITE;
    }
    color.map(|channel| {
        let s = f64::from(channel) / 255.0;
        let lin = if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        };
        let blended = lin + (1.0 - lin) * t;
        let out = if blended <= 0.003_130_8 {
            blended * 12.92
        } else {
            1.055 * blended.powf(1.0 / 2.4) - 0.055
        };
        crate::render::byte((out * 255.0).clamp(0.0, 255.0))
    })
}

fn vertical_span(points: &[f64; 40], x: f64) -> Option<(f64, f64)> {
    // M07 preserves vertical left and right edges throughout the morph.
    for &[left, y0, right, y1, _, y2, _, y3] in points.as_chunks::<8>().0 {
        if left <= x && x < right {
            let t = (x - left) / (right - left);
            return Some((y0 + (y1 - y0) * t, y3 + (y2 - y3) * t));
        }
    }
    None
}
