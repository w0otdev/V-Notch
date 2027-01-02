//! Run the same M07 operations as `AudioMixerService` on a worker while the
//! panel is open. Pointer input never waits on device enumeration or COM.
use super::mixer::{MixerUpdate, Row, Write};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded};
use image::RgbaImage;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::io::{self, Write as _};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use vnotch_core::audio::mixer::{AudioMixerSnapshot, AudioSessionInfo};
use vnotch_rust::events::LatestSlot;
use vnotch_rust::sys::m07::{mixer as endpoints, mixer_sessions as sessions};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_backlog_keeps_only_the_latest_value_per_row_and_preserves_device_order() {
        let mut pending = Vec::new();
        enqueue(&mut pending, Write::Volume(Row::Output, 0.3));
        enqueue(&mut pending, Write::Volume(Row::Input, 0.4));
        enqueue(&mut pending, Write::Volume(Row::Output, 0.8));
        enqueue(&mut pending, Write::Device(Row::Output, "test".into()));
        enqueue(&mut pending, Write::Volume(Row::Output, 0.1));
        assert_eq!(
            pending,
            [
                Write::Volume(Row::Input, 0.4),
                Write::Volume(Row::Output, 0.8),
                Write::Device(Row::Output, "test".into()),
                Write::Volume(Row::Output, 0.1),
            ]
        );
    }

    #[test]
    fn latest_slot_coalesces_mixer_snapshots_lock_free() {
        let mailbox = Mailbox::default();
        let mut cache = HashMap::new();
        for master in [0.1_f32, 0.5, 0.9] {
            let snapshot = AudioMixerSnapshot {
                master,
                ..AudioMixerSnapshot::default()
            };
            publish_snapshot(&mailbox.latest, snapshot, &mut cache);
        }
        let latest = mailbox.latest.take().unwrap();
        assert!((latest.snapshot.master - 0.9).abs() < f32::EPSILON);
        assert!(mailbox.latest.take().is_none());
    }

    #[test]
    fn positive_endpoint_writes_trigger_auto_unmute() {
        assert!(!should_unmute_endpoint(0.0));
        assert!(!should_unmute_endpoint(0.001));
        assert!(should_unmute_endpoint(0.05));
        assert!(should_unmute_endpoint(1.0));
    }
}

fn enqueue(pending: &mut Vec<Write>, command: Write) {
    if let Write::Volume(row, _) = &command {
        let start = pending
            .iter()
            .rposition(|w| matches!(w, Write::Device(..)))
            .map_or(0, |i| i + 1);
        if let Some(index) = pending[start..]
            .iter()
            .position(|w| matches!(w, Write::Volume(r,_) if r==row))
        {
            pending.remove(start + index);
        }
    }
    pending.push(command);
}

fn should_unmute_endpoint(level: f32) -> bool {
    level.clamp(0.0, 1.0) > 0.001
}

fn execute(command: Write) -> Result<(), i32> {
    match command {
        Write::Volume(Row::Output, level) => {
            let handle = endpoints::volume_endpoint_open().map_err(|e| e.1)?;
            let mut result = endpoints::volume_endpoint_set_volume(handle, level);
            if result.is_ok()
                && should_unmute_endpoint(level)
                && endpoints::volume_endpoint_get(handle).is_ok_and(|(_, muted)| muted)
            {
                result = endpoints::volume_endpoint_set_mute(handle, false);
            }
            if !endpoints::volume_endpoint_close(handle) {
                report(format_args!("Cannot release output volume endpoint"));
            }
            result.map_err(|e| e.1)
        }
        Write::Volume(Row::Input, level) => endpoints::capture_volume_set(level),
        Write::Volume(Row::App(pid), level) => {
            let hr = sessions::set_session_volume(pid, level);
            if hr < 0 { Err(hr) } else { Ok(()) }
        }
        Write::Device(row, id) => {
            let wide: Vec<_> = id.encode_utf16().collect();
            let (console, multimedia, communications) = endpoints::set_default_endpoint(&wide);
            if row == Row::Input {
                endpoints::capture_volume_invalidate();
            } else {
                sessions::invalidate_session_cache();
            }
            [console, multimedia, communications]
                .into_iter()
                .find(|&hr| hr < 0)
                .map_or(Ok(()), Err)
        }
    }
}

pub fn toggle_microphone() {
    match vnotch_rust::sys::m05::shared_runtime() {
        Ok(runtime) => {
            runtime.spawn_blocking(|| {
                if let Err(hr) = endpoints::capture_volume_toggle_mute() {
                    report(format_args!("Cannot toggle microphone mute ({hr:#x})"));
                }
            });
        }
        Err(error) => report(format_args!("Microphone worker unavailable: {error}")),
    }
}

fn report(error: std::fmt::Arguments<'_>) {
    let _ = writeln!(io::stderr().lock(), "Audio mixer: {error}");
}

fn session_icon_candidates(session: &AudioSessionInfo) -> [Option<&str>; 2] {
    let exe = session
        .exe_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let raw = (!session.raw_identifier.trim().is_empty()).then_some(session.raw_identifier.trim());
    [exe, raw]
}

fn collect_cached_icons(
    sessions: &[AudioSessionInfo],
    cache: &HashMap<String, Option<Arc<RgbaImage>>>,
) -> (HashMap<String, Arc<RgbaImage>>, bool) {
    let mut icons = HashMap::new();
    let mut has_uncached = false;
    for session in sessions.iter().filter(|s| !s.is_system_sounds) {
        for candidate in session_icon_candidates(session).into_iter().flatten() {
            let key = candidate.to_ascii_lowercase();
            match cache.get(&key) {
                Some(Some(img)) => {
                    icons.insert(key, Arc::clone(img));
                    break;
                }
                Some(None) => {}
                None => {
                    has_uncached = true;
                    break;
                }
            }
        }
    }
    (icons, has_uncached)
}

fn resolve_one_candidate(
    candidate: &str,
    cache: &mut HashMap<String, Option<Arc<RgbaImage>>>,
) -> Option<(String, Arc<RgbaImage>)> {
    let key = candidate.to_ascii_lowercase();
    if !cache.contains_key(&key) {
        if cache.len() >= 128 {
            cache.clear();
        }
        let extracted = crate::shell_icon_cache::extract_app_icon_arc(candidate, true);
        cache.insert(key.clone(), extracted);
    }
    cache
        .get(&key)
        .and_then(Option::as_ref)
        .map(|img| (key, Arc::clone(img)))
}

fn resolve_session_icons(
    sessions: &[AudioSessionInfo],
    cache: &mut HashMap<String, Option<Arc<RgbaImage>>>,
) -> HashMap<String, Arc<RgbaImage>> {
    let mut icons = HashMap::new();
    for session in sessions.iter().filter(|s| !s.is_system_sounds) {
        for candidate in session_icon_candidates(session).into_iter().flatten() {
            if let Some((key, img)) = resolve_one_candidate(candidate, cache) {
                icons.insert(key, img);
                break;
            }
        }
    }
    icons
}

fn publish_snapshot(
    latest: &LatestSlot<MixerUpdate>,
    snapshot: AudioMixerSnapshot,
    cache: &mut HashMap<String, Option<Arc<RgbaImage>>>,
) {
    let (cached, has_uncached) = collect_cached_icons(&snapshot.sessions, cache);
    if !has_uncached {
        latest.publish(MixerUpdate {
            snapshot,
            icons: cached,
        });
        return;
    }
    latest.publish(MixerUpdate {
        snapshot: snapshot.clone(),
        icons: cached,
    });
    let icons = resolve_session_icons(&snapshot.sessions, cache);
    latest.publish(MixerUpdate { snapshot, icons });
}

#[derive(Default)]
struct Mailbox {
    pending: Mutex<Vec<Write>>,
    latest: LatestSlot<MixerUpdate>,
}

impl Mailbox {
    fn run(&self, handle: i64, wake: &Receiver<()>) {
        let mut next = Instant::now();
        let mut icon_cache = HashMap::new();
        loop {
            match wake.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) | Ok(()) => {}
            }
            let commands = std::mem::take(&mut *self.pending.lock());
            for command in commands {
                if matches!(command, Write::Device(..)) {
                    next = Instant::now();
                }
                if let Err(hr) = execute(command) {
                    report(format_args!("write failed ({hr:#x})"));
                }
            }
            if Instant::now() >= next {
                // Retain the displayed layout if an endpoint is briefly unavailable.
                match sessions::audio_mixer_snapshot(handle) {
                    Ok(snapshot) => publish_snapshot(&self.latest, snapshot, &mut icon_cache),
                    Err((error, hr)) => report(format_args!("snapshot failed ({hr:#x}): {error}")),
                }
                next = Instant::now() + Duration::from_millis(500);
            }
        }
    }
}

pub struct Worker {
    wake: Sender<()>,
    mailbox: Arc<Mailbox>,
}

impl Worker {
    pub fn start() -> super::Result<Self> {
        let (wake, receiver) = bounded(1);
        let mailbox = Arc::new(Mailbox::default());
        let worker = Arc::clone(&mailbox);
        let _ = thread::Builder::new()
            .name("MainView.AudioMixer".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let handle = match sessions::audio_mixer_create(None) {
                    Ok(handle) => handle,
                    Err(error) => {
                        report(format_args!("cannot start mixer: {error}"));
                        return;
                    }
                };
                worker.run(handle, &receiver);
                sessions::invalidate_session_cache();
                endpoints::capture_volume_invalidate();
                if !sessions::audio_mixer_destroy(handle) {
                    report(format_args!("cannot release mixer"));
                }
            })?;
        // Dropping the last sender disconnects recv_timeout, even during polling.
        Ok(Self { wake, mailbox })
    }

    pub fn send(&self, command: Write) {
        enqueue(&mut self.mailbox.pending.lock(), command);
        if let Err(crossbeam_channel::TrySendError::Disconnected(())) = self.wake.try_send(()) {
            report(format_args!("worker stopped"));
        }
    }

    pub fn receive(&self) -> Option<MixerUpdate> {
        self.mailbox.latest.take()
    }
}
