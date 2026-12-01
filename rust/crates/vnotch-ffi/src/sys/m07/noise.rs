//! Procedural ambient white-noise player (`waveOut` 4-buffer worker + atomic `preferences.txt`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};

use parking_lot::Mutex;
use vnotch_core::VnCoreError;
use vnotch_core::audio::noise::{
    NOISE_FRAMES_PER_BUFFER, NOISE_SAMPLE_RATE, NoiseKind, NoisePreferences, NoiseSynthPair,
    NoiseSynthParams, WhiteNoiseState,
};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::Media::Audio::{
    CALLBACK_EVENT, HWAVEOUT, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, waveOutClose,
    waveOutOpen, waveOutPrepareHeader, waveOutReset, waveOutUnprepareHeader, waveOutWrite,
};
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};

use crate::events::{EventQueue, ShellEvent};
use crate::handles::ImmortalRegistry;

const BUFFER_COUNT: usize = 4;
const PREFS_FILE_NAME: &str = "preferences.txt";
const INFINITE_WAIT: u32 = 0xFFFF_FFFF;

/// Legacy failure callback (`fn(failed_kind, error_code)`).
pub type LegacyFailureCallback = unsafe extern "system" fn(i32, i32);

/// Snapshot of runtime white-noise playback & preference state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoiseSnapshot {
    /// Currently playing voice (`-1` = stopped).
    pub playing_kind: i32,
    /// Last failed voice (`-1` = none).
    pub failed_kind: i32,
    /// Current volume scalar in `[0.0, 1.0]`.
    pub volume: f32,
    /// Whether playback is currently muted.
    pub muted: bool,
    /// Whether timer completion fades out playback.
    pub sync_with_timer: bool,
}

#[derive(Debug, Clone, Copy)]
struct PlayerControl {
    want_on: bool,
    want_kind: NoiseKind,
    want_volume: f32,
    fade_out_seconds: f32,
}

impl Default for PlayerControl {
    fn default() -> Self {
        Self {
            want_on: false,
            want_kind: NoiseKind::White,
            want_volume: 0.3,
            fade_out_seconds: 0.25,
        }
    }
}

struct SharedEvent(HANDLE);
// SAFETY: Win32 kernel event handles are thread-safe to signal/wait across threads.
unsafe impl Send for SharedEvent {}
// SAFETY: Win32 kernel event handles are thread-safe to signal/wait across threads.
unsafe impl Sync for SharedEvent {}

impl SharedEvent {
    fn create(manual_reset: bool) -> Result<Self, VnCoreError> {
        // SAFETY: Creates an anonymous Win32 event handle owned until `Drop`.
        let h = unsafe {
            CreateEventW(
                std::ptr::null(),
                i32::from(manual_reset),
                0,
                std::ptr::null(),
            )
        };
        if h.is_null() {
            return Err(VnCoreError::Failure("CreateEventW failed".to_owned()));
        }
        Ok(Self(h))
    }

    fn signal(&self) {
        // SAFETY: `self.0` is an owned live event handle.
        unsafe {
            let _ = SetEvent(self.0);
        }
    }
}

impl Drop for SharedEvent {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Closes owned event handle once.
            unsafe {
                let _ = CloseHandle(self.0);
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

struct WaveOutGuard(HWAVEOUT);

impl Drop for WaveOutGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Resets queued buffers and closes owned `HWAVEOUT` device.
            unsafe {
                let _ = waveOutReset(self.0);
                let _ = waveOutClose(self.0);
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

/// Active `NoiseSession` handle owned by `ImmortalRegistry`.
pub struct NoiseSession {
    prefs_dir: Option<PathBuf>,
    state: Arc<Mutex<WhiteNoiseState>>,
    control: Arc<Mutex<PlayerControl>>,
    wake_event: Arc<SharedEvent>,
    shutdown: Arc<AtomicBool>,
    worker: Mutex<Option<JoinHandle<()>>>,
    queue: Option<Arc<EventQueue<ShellEvent>>>,
    legacy_cb: Arc<Mutex<Option<LegacyFailureCallback>>>,
}

static NOISE_SESSIONS: ImmortalRegistry<NoiseSession> = ImmortalRegistry::new();
static LEGACY_DEFAULT_SESSION: OnceLock<Arc<NoiseSession>> = OnceLock::new();

fn create_session_inner(
    prefs_dir: Option<PathBuf>,
    queue: Option<Arc<EventQueue<ShellEvent>>>,
) -> Result<NoiseSession, VnCoreError> {
    let prefs = prefs_dir
        .as_ref()
        .and_then(|dir| std::fs::read_to_string(dir.join(PREFS_FILE_NAME)).ok())
        .map_or_else(NoisePreferences::default, |text| {
            NoisePreferences::parse(&text)
        });
    let initial = WhiteNoiseState::from_preferences(prefs);
    let wake_event = Arc::new(SharedEvent::create(false)?);
    let control = Arc::new(Mutex::new(PlayerControl {
        want_volume: initial.effective_volume(),
        ..PlayerControl::default()
    }));
    Ok(NoiseSession {
        prefs_dir,
        state: Arc::new(Mutex::new(initial)),
        control,
        wake_event,
        shutdown: Arc::new(AtomicBool::new(false)),
        worker: Mutex::new(None),
        queue,
        legacy_cb: Arc::new(Mutex::new(None)),
    })
}

struct NoiseWorkerContext {
    state: Arc<Mutex<WhiteNoiseState>>,
    control: Arc<Mutex<PlayerControl>>,
    wake: Arc<SharedEvent>,
    shutdown: Arc<AtomicBool>,
    queue: Option<Arc<EventQueue<ShellEvent>>>,
    legacy_cb: Arc<Mutex<Option<LegacyFailureCallback>>>,
}

fn ensure_worker_started(session: &NoiseSession) {
    let mut guard = session.worker.lock();
    if guard.is_some() || session.shutdown.load(Ordering::Acquire) {
        return;
    }
    let ctx = NoiseWorkerContext {
        state: Arc::clone(&session.state),
        control: Arc::clone(&session.control),
        wake: Arc::clone(&session.wake_event),
        shutdown: Arc::clone(&session.shutdown),
        queue: session.queue.clone(),
        legacy_cb: Arc::clone(&session.legacy_cb),
    };
    if let Ok(handle) = thread::Builder::new()
        .name("vnotch-noise".to_owned())
        .spawn(move || run_noise_worker(&ctx))
    {
        *guard = Some(handle);
    }
}

fn save_preferences_atomic(session: &NoiseSession, prefs: NoisePreferences) {
    let Some(dir) = &session.prefs_dir else {
        return;
    };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let dst = dir.join(PREFS_FILE_NAME);
    let tmp = dir.join("preferences.txt.tmp");
    if std::fs::write(&tmp, prefs.format()).is_ok() {
        let _ = std::fs::rename(&tmp, &dst);
    }
}

fn current_snapshot(state: &WhiteNoiseState) -> NoiseSnapshot {
    NoiseSnapshot {
        playing_kind: state.playing_kind,
        failed_kind: state.failed_kind,
        volume: state.volume,
        muted: state.muted,
        sync_with_timer: state.sync_with_timer,
    }
}

/// Creates a [`NoiseSession`] registered in [`NOISE_SESSIONS`].
///
/// # Errors
/// Returns [`VnCoreError::LimitExceeded`] if registry capacity is exhausted or OS event fails.
pub fn create_noise_session(
    prefs_dir: Option<PathBuf>,
    queue: Option<Arc<EventQueue<ShellEvent>>>,
) -> Result<i64, VnCoreError> {
    let session = create_session_inner(prefs_dir, queue)?;
    NOISE_SESSIONS.insert(session)
}

/// Input command payload for [`handle_noise_command`].
#[derive(Debug, Clone, Copy)]
pub struct NoiseCommand {
    /// Operation code (`0..=7`).
    pub op: u32,
    /// Noise kind index (`0..=7`).
    pub kind: i32,
    /// Scalar volume input (`0.0..=1.0`).
    pub value_f32: f32,
    /// Boolean flag input (muted or sync-with-timer).
    pub flag: bool,
}

fn apply_noise_playback_op(
    lease: &NoiseSession,
    state: &mut WhiteNoiseState,
    cmd: NoiseCommand,
) -> Result<(), VnCoreError> {
    match cmd.op {
        0 => {
            let k = state
                .play(cmd.kind)
                .ok_or(VnCoreError::InvalidArg("noise kind out of range 0..=7"))?;
            start_playback_on(lease, k, state.effective_volume());
            Ok(())
        }
        1 => {
            let k = NoiseKind::try_from(cmd.kind)?;
            if state.toggle(cmd.kind) == Some(true) {
                start_playback_on(lease, k, state.effective_volume());
            } else {
                stop_playback_on(lease, 0.25);
            }
            Ok(())
        }
        2 => {
            state.pause();
            stop_playback_on(lease, 0.25);
            Ok(())
        }
        _ => Err(VnCoreError::InvalidArg("unknown playback noise op")),
    }
}

fn apply_noise_op(
    lease: &NoiseSession,
    state: &mut WhiteNoiseState,
    cmd: NoiseCommand,
) -> Result<bool, VnCoreError> {
    match cmd.op {
        0..=2 => {
            apply_noise_playback_op(lease, state, cmd)?;
            Ok(false)
        }
        3 => {
            state.set_volume(cmd.value_f32);
            set_playback_volume_on(lease, state.effective_volume());
            Ok(true)
        }
        4 => {
            state.set_muted(cmd.flag);
            set_playback_volume_on(lease, state.effective_volume());
            Ok(false)
        }
        5 => {
            state.set_sync_with_timer(cmd.flag);
            Ok(true)
        }
        6 => {
            if state.on_timer_completed() {
                stop_playback_on(lease, 3.0);
            }
            Ok(false)
        }
        7 => Ok(false),
        _ => Err(VnCoreError::InvalidArg("unknown noise command op")),
    }
}

/// Executes an ABI 2.2 noise command (`0..=7`) and returns the resulting snapshot.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] for invalid handles, ops, or noise kinds.
pub fn handle_noise_command(handle: i64, cmd: NoiseCommand) -> Result<NoiseSnapshot, VnCoreError> {
    let lease = NOISE_SESSIONS
        .acquire(handle)
        .ok_or(VnCoreError::InvalidArg("invalid noise handle"))?;
    let mut state = lease.state.lock();
    let save_prefs = apply_noise_op(&lease, &mut state, cmd)?;
    let prefs = state.preferences();
    let snap = current_snapshot(&state);
    drop(state);
    if save_prefs {
        save_preferences_atomic(&lease, prefs);
    }
    Ok(snap)
}

/// Stops worker thread cleanly and removes `handle`.
pub fn destroy_noise_session(handle: i64) -> bool {
    let Some(lease) = NOISE_SESSIONS.acquire(handle) else {
        return false;
    };
    lease.shutdown.store(true, Ordering::Release);
    lease.wake_event.signal();
    let worker = lease.worker.lock().take();
    if let Some(j) = worker {
        let _ = j.join();
    }
    NOISE_SESSIONS.remove(handle)
}

fn start_playback_on(session: &NoiseSession, kind: NoiseKind, volume: f32) {
    ensure_worker_started(session);
    let mut ctrl = session.control.lock();
    ctrl.want_on = true;
    ctrl.want_kind = kind;
    ctrl.want_volume = volume.clamp(0.0, 1.0);
    drop(ctrl);
    session.wake_event.signal();
}

fn set_playback_volume_on(session: &NoiseSession, volume: f32) {
    let mut ctrl = session.control.lock();
    ctrl.want_volume = volume.clamp(0.0, 1.0);
}

fn stop_playback_on(session: &NoiseSession, fade_seconds: f32) {
    let mut ctrl = session.control.lock();
    ctrl.want_on = false;
    ctrl.fade_out_seconds = if fade_seconds.is_finite() {
        fade_seconds.clamp(0.05, 10.0)
    } else {
        0.05
    };
    drop(ctrl);
    session.wake_event.signal();
}

fn legacy_session() -> Option<&'static Arc<NoiseSession>> {
    if LEGACY_DEFAULT_SESSION.get().is_none()
        && let Ok(s) = create_session_inner(None, None)
    {
        let _ = LEGACY_DEFAULT_SESSION.set(Arc::new(s));
    }
    LEGACY_DEFAULT_SESSION.get()
}

/// Legacy ABI 2.1 play entry point (`vn_noise_play`).
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `kind` is out of range `0..=7`.
pub fn legacy_noise_play(kind: i32, volume: f32) -> Result<(), VnCoreError> {
    let k = NoiseKind::try_from(kind)?;
    let Some(s) = legacy_session() else {
        return Err(VnCoreError::Failure("noise session init failed".to_owned()));
    };
    start_playback_on(s, k, volume);
    Ok(())
}

/// Legacy ABI 2.1 volume entry point (`vn_noise_set_volume`).
pub fn legacy_noise_set_volume(volume: f32) {
    if let Some(s) = legacy_session() {
        set_playback_volume_on(s, volume);
    }
}

/// Legacy ABI 2.1 fade-stop entry point (`vn_noise_stop_fade`).
pub fn legacy_noise_stop_fade(fade_seconds: f32) {
    if let Some(s) = legacy_session() {
        stop_playback_on(s, fade_seconds);
    }
}

/// Legacy ABI 2.1 failure callback setter (`vn_noise_set_failure_callback`).
pub fn legacy_noise_set_failure_callback(cb: Option<LegacyFailureCallback>) {
    if let Some(s) = legacy_session() {
        *s.legacy_cb.lock() = cb;
    }
}

struct NoiseAudioDevice {
    wave_out: WaveOutGuard,
    done_event: SharedEvent,
    headers: [WAVEHDR; BUFFER_COUNT],
    pcms: Vec<Vec<i16>>,
}

fn prepare_noise_buffers(hwo: HWAVEOUT) -> Result<([WAVEHDR; BUFFER_COUNT], Vec<Vec<i16>>), u32> {
    let hdr_size = u32::try_from(size_of::<WAVEHDR>()).unwrap_or(0);
    let byte_len = u32::try_from(NOISE_FRAMES_PER_BUFFER * 4).unwrap_or(0);
    let mut pcms: Vec<Vec<i16>> = (0..BUFFER_COUNT)
        .map(|_| vec![0_i16; NOISE_FRAMES_PER_BUFFER * 2])
        .collect();
    let mut headers = [WAVEHDR::default(); BUFFER_COUNT];
    for idx in 0..BUFFER_COUNT {
        headers[idx].lpData = pcms[idx].as_mut_ptr().cast::<u8>();
        headers[idx].dwBufferLength = byte_len;
        // SAFETY: `headers[idx]` and `pcms[idx]` stay pinned inside `NoiseAudioDevice` for `hwo`.
        let prep = unsafe { waveOutPrepareHeader(hwo, &raw mut headers[idx], hdr_size) };
        if prep != 0 {
            for prev in &mut headers[..idx] {
                // SAFETY: Unpreparing previously prepared headers `0..idx` before closing `hwo`.
                unsafe {
                    let _ = waveOutUnprepareHeader(hwo, &raw mut *prev, hdr_size);
                }
            }
            // SAFETY: Close device cleanly after unpreparing partial headers.
            unsafe {
                let _ = waveOutClose(hwo);
            }
            return Err(prep);
        }
    }
    Ok((headers, pcms))
}

impl NoiseAudioDevice {
    fn open() -> Result<Self, u32> {
        let done_event = SharedEvent::create(false).map_err(|_| 1u32)?;
        let fmt = WAVEFORMATEX {
            wFormatTag: u16::try_from(WAVE_FORMAT_PCM).unwrap_or(1),
            nChannels: 2,
            nSamplesPerSec: NOISE_SAMPLE_RATE.cast_unsigned(),
            nAvgBytesPerSec: NOISE_SAMPLE_RATE.cast_unsigned() * 4,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let mut hwo: HWAVEOUT = std::ptr::null_mut();
        // SAFETY: `fmt` and `done_event.0` live as long as `hwo` (`WaveOutGuard` drops before `done_event`).
        let mm = unsafe {
            waveOutOpen(
                &raw mut hwo,
                WAVE_MAPPER,
                &raw const fmt,
                done_event.0 as usize,
                0,
                CALLBACK_EVENT,
            )
        };
        if mm != 0 || hwo.is_null() {
            return Err(mm.max(1));
        }
        let (headers, pcms) = prepare_noise_buffers(hwo)?;
        Ok(Self {
            wave_out: WaveOutGuard(hwo),
            done_event,
            headers,
            pcms,
        })
    }

    fn cleanup(mut self) {
        // SAFETY: Reset stops WinMM playback before unpreparing headers and closing handle.
        unsafe {
            let _ = waveOutReset(self.wave_out.0);
            for hdr in &mut self.headers {
                let _ = waveOutUnprepareHeader(
                    self.wave_out.0,
                    &raw mut *hdr,
                    u32::try_from(size_of::<WAVEHDR>()).unwrap_or(0),
                );
            }
        }
        drop(self.wave_out);
    }
}

fn handle_playback_failure(ctx: &NoiseWorkerContext, kind: i32, mm_code: u32, stage: &str) {
    ctx.control.lock().want_on = false;
    {
        let mut st = ctx.state.lock();
        let _ = st.handle_playback_failed(kind);
    }
    let reason = format!("{stage} failed ({mm_code})");
    if let Some(q) = &ctx.queue {
        let _ = q.push(ShellEvent::AudioNoisePlaybackFailed { reason });
    }
    if let Some(cb) = *ctx.legacy_cb.lock() {
        let code = i32::try_from(mm_code).unwrap_or(-1);
        // SAFETY: Legacy 2-arg failure callback `fn(kind, error_code)` invoked outside locks.
        unsafe {
            cb(kind, code);
        }
    }
}

fn handle_stream_result(ctx: &NoiseWorkerContext, stream_res: Result<(), u32>) {
    if let Err(mm_code) = stream_res {
        let kind = ctx.control.lock().want_kind as i32;
        handle_playback_failure(ctx, kind, mm_code, "waveOutWrite");
    }
}

fn run_noise_worker(ctx: &NoiseWorkerContext) {
    while !ctx.shutdown.load(Ordering::Acquire) {
        let snapshot = *ctx.control.lock();
        if !snapshot.want_on {
            let handles = [ctx.wake.0];
            // SAFETY: Single valid kernel event handle.
            unsafe {
                let _ = WaitForMultipleObjects(1, handles.as_ptr(), 0, INFINITE_WAIT);
            }
            continue;
        }
        match NoiseAudioDevice::open() {
            Ok(mut dev) => {
                let stream_res = stream_until_idle(&mut dev, &ctx.control, &ctx.shutdown);
                dev.cleanup();
                handle_stream_result(ctx, stream_res);
            }
            Err(mm_code) => {
                handle_playback_failure(ctx, snapshot.want_kind as i32, mm_code, "waveOutOpen");
            }
        }
    }
}

struct StreamState {
    synth: NoiseSynthPair,
    submitted: [bool; BUFFER_COUNT],
}

fn fill_and_submit_noise_buf(
    dev: &mut NoiseAudioDevice,
    idx: usize,
    synth: &mut NoiseSynthPair,
    c: PlayerControl,
) -> Result<bool, u32> {
    let params = NoiseSynthParams {
        want_on: c.want_on,
        want_kind: c.want_kind,
        want_volume: c.want_volume,
        fade_out_seconds: c.fade_out_seconds,
    };
    let mut faded = synth.fill_stereo_i16_buffer(&mut dev.pcms[idx], params);
    if faded && c.want_on && c.want_kind != synth.current_kind() {
        synth.reseed(c.want_kind);
        faded = false;
    }
    if !faded {
        let hdr_size = u32::try_from(size_of::<WAVEHDR>()).unwrap_or(0);
        // SAFETY: Header is prepared and idle (`WHDR_DONE` or initial prime).
        let mm = unsafe { waveOutWrite(dev.wave_out.0, &raw mut dev.headers[idx], hdr_size) };
        if mm != 0 {
            return Err(mm);
        }
    }
    Ok(faded)
}

fn refill_completed_buffers(
    dev: &mut NoiseAudioDevice,
    stream: &mut StreamState,
    control: &Mutex<PlayerControl>,
    shutdown: &AtomicBool,
) -> Result<bool, u32> {
    let shutting_down = shutdown.load(Ordering::Acquire);
    let mut all_faded = true;
    for idx in 0..BUFFER_COUNT {
        let buf_idle = !stream.submitted[idx] || (dev.headers[idx].dwFlags & 1) != 0;
        if !buf_idle {
            all_faded = false;
            continue;
        }
        stream.submitted[idx] = false;
        let mut c = *control.lock();
        c.want_on = c.want_on && !shutting_down;
        if !fill_and_submit_noise_buf(dev, idx, &mut stream.synth, c)? {
            stream.submitted[idx] = true;
            all_faded = false;
        }
    }
    Ok(all_faded && !control.lock().want_on)
}

fn stream_until_idle(
    dev: &mut NoiseAudioDevice,
    control: &Mutex<PlayerControl>,
    shutdown: &AtomicBool,
) -> Result<(), u32> {
    let mut stream = {
        let c = *control.lock();
        StreamState {
            synth: NoiseSynthPair::new(c.want_kind, c.want_volume),
            submitted: [false; BUFFER_COUNT],
        }
    };
    for idx in 0..BUFFER_COUNT {
        let mut c = *control.lock();
        c.want_on = c.want_on && !shutdown.load(Ordering::Acquire);
        stream.submitted[idx] = !fill_and_submit_noise_buf(dev, idx, &mut stream.synth, c)?;
    }
    if !stream.submitted.iter().any(|&s| s) && !control.lock().want_on {
        return Ok(());
    }
    let handles = [dev.done_event.0];
    while !shutdown.load(Ordering::Acquire) {
        // SAFETY: Waits for next WinMM buffer completion event.
        let waited = unsafe { WaitForMultipleObjects(1, handles.as_ptr(), 0, 200) };
        if (waited != WAIT_OBJECT_0 && waited != 258)
            || refill_completed_buffers(dev, &mut stream, control, shutdown)?
        {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicI32;

    use super::*;

    static CAPTURED_KIND: AtomicI32 = AtomicI32::new(-1);
    static CAPTURED_ERR: AtomicI32 = AtomicI32::new(0);
    static MID_CAPTURED_KIND: AtomicI32 = AtomicI32::new(-1);
    static MID_CAPTURED_ERR: AtomicI32 = AtomicI32::new(0);

    unsafe extern "system" fn record_failure_cb(kind: i32, err: i32) {
        CAPTURED_KIND.store(kind, Ordering::SeqCst);
        CAPTURED_ERR.store(err, Ordering::SeqCst);
    }

    unsafe extern "system" fn record_midstream_failure_cb(kind: i32, err: i32) {
        MID_CAPTURED_KIND.store(kind, Ordering::SeqCst);
        MID_CAPTURED_ERR.store(err, Ordering::SeqCst);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn open_failure_updates_white_noise_state_and_invokes_two_arg_callback() {
        let mut st = WhiteNoiseState::default();
        let _ = st.play(3);
        let Ok(wake) = SharedEvent::create(false) else {
            return;
        };
        let ctx = NoiseWorkerContext {
            state: Arc::new(Mutex::new(st)),
            control: Arc::new(Mutex::new(PlayerControl {
                want_on: true,
                want_kind: NoiseKind::Fan,
                ..PlayerControl::default()
            })),
            wake: Arc::new(wake),
            shutdown: Arc::new(AtomicBool::new(false)),
            queue: None,
            legacy_cb: Arc::new(Mutex::new(Some(record_failure_cb))),
        };
        handle_playback_failure(&ctx, 3, 42, "waveOutOpen");
        let locked = ctx.state.lock();
        assert_eq!(locked.playing_kind, -1);
        assert_eq!(locked.failed_kind, 3);
        assert!(!ctx.control.lock().want_on);
        assert_eq!(CAPTURED_KIND.load(Ordering::SeqCst), 3);
        assert_eq!(CAPTURED_ERR.load(Ordering::SeqCst), 42);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn midstream_write_failure_updates_state_event_and_callback() {
        let mut st = WhiteNoiseState::default();
        let _ = st.play(2);
        let Ok(wake) = SharedEvent::create(false) else {
            return;
        };
        let queue = Arc::new(EventQueue::new(8, 0, 0));
        let ctx = NoiseWorkerContext {
            state: Arc::new(Mutex::new(st)),
            control: Arc::new(Mutex::new(PlayerControl {
                want_on: true,
                want_kind: NoiseKind::Brown,
                ..PlayerControl::default()
            })),
            wake: Arc::new(wake),
            shutdown: Arc::new(AtomicBool::new(false)),
            queue: Some(Arc::clone(&queue)),
            legacy_cb: Arc::new(Mutex::new(Some(record_midstream_failure_cb))),
        };
        handle_stream_result(&ctx, Err(11));
        assert_eq!(ctx.state.lock().playing_kind, -1);
        assert_eq!(ctx.state.lock().failed_kind, 2);
        assert!(!ctx.control.lock().want_on);
        assert_eq!(MID_CAPTURED_KIND.load(Ordering::SeqCst), 2);
        assert_eq!(MID_CAPTURED_ERR.load(Ordering::SeqCst), 11);
        let mut drained = Vec::new();
        assert_eq!(queue.drain_into(&mut drained, 4), 1);
        assert!(matches!(
            &drained[0],
            ShellEvent::AudioNoisePlaybackFailed { reason } if reason.contains("waveOutWrite failed (11)")
        ));
    }
}
