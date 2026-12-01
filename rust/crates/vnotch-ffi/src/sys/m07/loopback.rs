//! WASAPI loopback capture worker, MMCSS `"Pro Audio"` thread, and `SeqLock` spectrum publisher.

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

use parking_lot::Mutex;
use vnotch_core::VnCoreError;
use vnotch_core::audio::{LoopbackFormat, PacketSlice, VisualizerStream};
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, DEVICE_STATE_ACTIVE, IAudioCaptureClient, IAudioClient,
    IAudioClient3, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX,
    WAVEFORMATEXTENSIBLE, eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, INFINITE,
    WaitForMultipleObjects,
};
use windows::core::{GUID, Interface, PCWSTR, PWSTR, w};
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};

use crate::events::{EventQueue, ShellEvent};
use crate::handles::ImmortalRegistry;
use crate::sys::m03::to_wide_null;

use super::ComMtaGuard;
use super::seqlock::{AudioLevelsSeqLock, AudioLevelsSnapshot};

const BUFFER_DURATION_100NS: i64 = 200_000;
const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE_TAG: u16 = 0xFFFE;
const KSDATAFORMAT_IEEE_FLOAT_GUID: GUID =
    GUID::from_u128(0x0000_0003_0000_0010_8000_00aa_0038_9b71);
const POLL_INTERVAL_MS: u32 = 10;

/// Legacy raw-PCM data callback (`fn(context, data_ptr, byte_len)`).
pub type LegacyDataCallback = unsafe extern "system" fn(i64, *const u8, i32);
/// Legacy processed bar-levels callback (`fn(context, levels_ptr, beat_accent)`).
pub type LegacyLevelsCallback = unsafe extern "system" fn(i64, *const f32, f32);
/// Legacy capture-stopped notification (`fn(context, hresult)`).
pub type LegacyStoppedCallback = unsafe extern "system" fn(i64, i32);

/// Optional legacy ABI 2.1 callbacks attached to a loopback session.
#[derive(Clone, Copy, Default)]
pub struct LegacyCallbacks {
    /// Raw packet bytes callback.
    pub on_data: Option<LegacyDataCallback>,
    /// Pre-processed 5-bar levels + beat accent callback.
    pub on_levels: Option<LegacyLevelsCallback>,
    /// Worker stopped / device invalidated callback.
    pub on_stopped: Option<LegacyStoppedCallback>,
    /// Caller-supplied opaque context integer.
    pub context: i64,
}

struct OwnedWin32Event(HANDLE);

// SAFETY: Win32 auto-reset / manual-reset event `HANDLE` values are kernel objects safe to pass across threads.
unsafe impl Send for OwnedWin32Event {}
// SAFETY: Win32 event kernel handles are thread-safe for `SetEvent` / `WaitForMultipleObjects`.
unsafe impl Sync for OwnedWin32Event {}

impl OwnedWin32Event {
    fn create(manual_reset: bool) -> Result<Self, i32> {
        // SAFETY: Valid anonymous Win32 event creation with null security/name.
        let raw = unsafe {
            CreateEventW(
                std::ptr::null(),
                i32::from(manual_reset),
                0,
                std::ptr::null(),
            )
        };
        if raw.is_null() {
            return Err(-2_147_467_259_i32);
        }
        Ok(Self(HANDLE(raw)))
    }

    fn signal(&self) {
        // SAFETY: `self.0` is a live kernel event handle owned until `Drop`.
        unsafe {
            let _ = SetEvent(self.0.0);
        }
    }
}

impl Drop for OwnedWin32Event {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` was returned by `CreateEventW` and is closed once here.
            unsafe {
                let _ = CloseHandle(self.0.0);
            }
            self.0 = HANDLE::default();
        }
    }
}

/// Active WASAPI loopback capture session handle target.
pub struct LoopbackSession {
    format: LoopbackFormat,
    device_id: String,
    device: Mutex<SendCom<IMMDevice>>,
    seqlock: Arc<AudioLevelsSeqLock>,
    stop_flag: Arc<AtomicBool>,
    stop_event: Arc<OwnedWin32Event>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

static LOOPBACKS: ImmortalRegistry<LoopbackSession> = ImmortalRegistry::new();

struct CoTaskStrGuard(PWSTR);

impl Drop for CoTaskStrGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was allocated by COM (`CoTaskMemAlloc`) and is freed once.
            unsafe {
                CoTaskMemFree(Some(self.0.0.cast::<c_void>()));
            }
            self.0 = PWSTR::null();
        }
    }
}

struct CoTaskWaveFmtGuard(*mut WAVEFORMATEX);

impl Drop for CoTaskWaveFmtGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was returned by `IAudioClient::GetMixFormat` and is freed once.
            unsafe {
                CoTaskMemFree(Some(self.0.cast::<c_void>()));
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

fn read_device_id(device: &IMMDevice) -> String {
    // SAFETY: `GetId` allocates a COM string freed by `CoTaskStrGuard`.
    let raw = unsafe { device.GetId() };
    let Ok(pwstr) = raw else {
        return String::new();
    };
    let guard = CoTaskStrGuard(pwstr);
    // SAFETY: Non-null null-terminated UTF-16 buffer valid until `guard` drops.
    unsafe { guard.0.to_string().unwrap_or_default() }
}

fn resolve_target_device(
    enumerator: &IMMDeviceEnumerator,
    requested_utf16: Option<&[u16]>,
) -> windows::core::Result<IMMDevice> {
    if let Some(units) = requested_utf16
        && !units.is_empty()
    {
        let mut null_terminated = Vec::with_capacity(units.len() + 1);
        null_terminated.extend_from_slice(units);
        null_terminated.push(0);
        // SAFETY: `null_terminated` is NUL-terminated UTF-16 for `GetDevice`.
        if let Ok(selected) = unsafe { enumerator.GetDevice(PCWSTR(null_terminated.as_ptr())) } {
            // SAFETY: Valid COM pointer `selected`.
            if let Ok(state) = unsafe { selected.GetState() }
                && state == DEVICE_STATE_ACTIVE
            {
                return Ok(selected);
            }
        }
    }
    // SAFETY: Enumerates default active render multimedia endpoint.
    unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) }
}

fn parse_mix_format(mix_ptr: *const WAVEFORMATEX) -> Option<(LoopbackFormat, usize)> {
    if mix_ptr.is_null() {
        return None;
    }
    // SAFETY: `mix_ptr` was returned by `IAudioClient::GetMixFormat`.
    let mix = unsafe { &*mix_ptr };
    let is_ext_float = mix.wFormatTag == WAVE_FORMAT_EXTENSIBLE_TAG
        && usize::from(mix.cbSize) >= size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()
        && {
            // SAFETY: Checked `cbSize` covers `WAVEFORMATEXTENSIBLE` beyond `WAVEFORMATEX`;
            // `read_unaligned` handles packed `WAVEFORMATEXTENSIBLE::SubFormat` safely.
            let sub_fmt = unsafe {
                std::ptr::addr_of!((*mix_ptr.cast::<WAVEFORMATEXTENSIBLE>()).SubFormat)
                    .read_unaligned()
            };
            sub_fmt == KSDATAFORMAT_IEEE_FLOAT_GUID
        };
    let is_float = mix.wFormatTag == WAVE_FORMAT_IEEE_FLOAT_TAG || is_ext_float;
    let format = LoopbackFormat {
        sample_rate: i32::try_from(mix.nSamplesPerSec).ok()?,
        channels: i32::from(mix.nChannels),
        bits_per_sample: i32::from(mix.wBitsPerSample),
        is_float,
    };
    Some((format, usize::from(mix.nBlockAlign)))
}

struct ActivatedClient {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    format: LoopbackFormat,
    block_align: usize,
    use_event: bool,
}

fn try_init_audio_client3(
    device: &IMMDevice,
    mix_ptr: *const WAVEFORMATEX,
    data_event: &OwnedWin32Event,
) -> Option<IAudioClient> {
    let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
    // SAFETY: COM interface activation on valid `IMMDevice`.
    let client3: IAudioClient3 = unsafe { device.Activate(CLSCTX_ALL, None) }.ok()?;
    let (mut def_p, mut fund, mut min_p, mut max_p) = (0u32, 0u32, 0u32, 0u32);
    // SAFETY: Out-parameters initialized and valid for `GetSharedModeEnginePeriod`.
    unsafe {
        client3
            .GetSharedModeEnginePeriod(
                mix_ptr,
                &raw mut def_p,
                &raw mut fund,
                &raw mut min_p,
                &raw mut max_p,
            )
            .ok()?;
        client3
            .InitializeSharedAudioStream(flags, min_p, mix_ptr, None)
            .ok()?;
        client3.SetEventHandle(data_event.0).ok()?;
    }
    client3.cast::<IAudioClient>().ok()
}

fn init_audio_client_fallback(
    device: &IMMDevice,
    mix_ptr: *const WAVEFORMATEX,
    data_event: &OwnedWin32Event,
) -> Result<(IAudioClient, bool), i32> {
    // Fresh activation because failed Initialize on IAudioClient can poison the instance.
    // SAFETY: Valid COM activation.
    let c1: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }.map_err(|e| e.code().0)?;
    let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
    // SAFETY: Standard shared-mode loopback initialization with event callback.
    let ev_ok = unsafe {
        c1.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            BUFFER_DURATION_100NS,
            0,
            mix_ptr,
            None,
        )
    }
    .and_then(|()| {
        // SAFETY: `data_event.0` is valid until capture thread stops.
        unsafe { c1.SetEventHandle(data_event.0) }
    });
    if ev_ok.is_ok() {
        return Ok((c1, true));
    }
    drop(c1);
    // SAFETY: Polling fallback without EVENTCALLBACK for Bluetooth/virtual endpoints.
    let c_poll: IAudioClient =
        unsafe { device.Activate(CLSCTX_ALL, None) }.map_err(|e| e.code().0)?;
    // SAFETY: Standard shared-mode loopback initialization without event callback.
    unsafe {
        c_poll
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                BUFFER_DURATION_100NS,
                0,
                mix_ptr,
                None,
            )
            .map_err(|e| e.code().0)?;
    }
    Ok((c_poll, false))
}

fn activate_capture_client(
    device: &IMMDevice,
    data_event: &OwnedWin32Event,
) -> Result<ActivatedClient, i32> {
    // SAFETY: Standard WASAPI COM activation & `GetMixFormat`.
    let initial: IAudioClient =
        unsafe { device.Activate(CLSCTX_ALL, None) }.map_err(|e| e.code().0)?;
    // SAFETY: `GetMixFormat` returns COM-allocated `WAVEFORMATEX` guarded below.
    let mix_ptr = unsafe { initial.GetMixFormat() }.map_err(|e| e.code().0)?;
    let _mix_guard = CoTaskWaveFmtGuard(mix_ptr);
    let (format, block_align) = parse_mix_format(mix_ptr).ok_or(-2_147_024_809_i32)?;
    if block_align == 0 {
        return Err(-2_147_024_809_i32);
    }
    let (client, use_event) = if let Some(c3) = try_init_audio_client3(device, mix_ptr, data_event)
    {
        (c3, true)
    } else {
        drop(initial);
        init_audio_client_fallback(device, mix_ptr, data_event)?
    };
    // SAFETY: Valid initialized `IAudioClient` service query.
    let capture: IAudioCaptureClient = unsafe { client.GetService() }.map_err(|e| e.code().0)?;
    Ok(ActivatedClient {
        client,
        capture,
        format,
        block_align,
        use_event,
    })
}

struct WorkerArgs {
    device_id_utf16: Vec<u16>,
    format: LoopbackFormat,
    block_align: usize,
    use_event: bool,
    seqlock: Arc<AudioLevelsSeqLock>,
    stop_flag: Arc<AtomicBool>,
    stop_event: Arc<OwnedWin32Event>,
    data_event: OwnedWin32Event,
    queue: Option<Arc<EventQueue<ShellEvent>>>,
    legacy: LegacyCallbacks,
}

fn spawn_capture_worker(
    mut args: WorkerArgs,
    client: IAudioClient,
    capture: IAudioCaptureClient,
    resolved_id: String,
) -> Result<JoinHandle<()>, i32> {
    // SAFETY: `IAudioClient::Start` begins loopback capture.
    unsafe { client.Start() }.map_err(|e| e.code().0)?;
    // Move COM pointers into the MTA worker thread via raw pointers or re-marshal? Better: marshal
    // agile references or transfer ownership via `SendWrapper` since WASAPI MTA objects are agile!
    let agile_client = SendCom(client);
    let agile_capture = SendCom(capture);
    let _ = &mut args.device_id_utf16;
    thread::Builder::new()
        .name("vnotch-loopback".to_owned())
        .spawn(move || {
            run_capture_loop(&agile_client, &agile_capture, &args, &resolved_id);
        })
        .map_err(|_| -2_147_467_259_i32)
}

struct SendCom<T>(T);
// SAFETY: Both `ComMtaGuard::enter()` and Windows WASAPI MTA COM interfaces are thread-agile across MTA threads.
unsafe impl<T> Send for SendCom<T> {}

#[derive(Clone, Copy)]
struct RawPacketMeta {
    is_silent: bool,
    data_ptr: *const u8,
    frames: usize,
    raw_bytes: usize,
}

fn process_one_packet(
    capture: &IAudioCaptureClient,
    args: &WorkerArgs,
    stream: &mut VisualizerStream,
    silence: &mut Vec<u8>,
) -> Result<(), i32> {
    let (mut data_ptr, mut frames, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
    // SAFETY: Valid out-pointers for `GetBuffer`.
    unsafe {
        capture
            .GetBuffer(
                &raw mut data_ptr,
                &raw mut frames,
                &raw mut flags,
                None,
                None,
            )
            .map_err(|e| e.code().0)?;
    }
    let frame_count = usize::try_from(frames).unwrap_or(0);
    let raw_bytes = frame_count.saturating_mul(args.block_align);
    if raw_bytes > i32::MAX as usize {
        // SAFETY: Always release captured packet before returning error.
        unsafe {
            let _ = capture.ReleaseBuffer(frames);
        }
        return Err(-2_147_024_809_i32);
    }
    let is_silent = (flags & u32::try_from(AUDCLNT_BUFFERFLAGS_SILENT.0).unwrap_or(2)) != 0;
    if !args.stop_flag.load(Ordering::Acquire) {
        let meta = RawPacketMeta {
            is_silent,
            data_ptr,
            frames: frame_count,
            raw_bytes,
        };
        dispatch_packet(args, stream, silence, meta);
    }
    // SAFETY: Matches successful `GetBuffer` for `frames`.
    unsafe {
        let _ = capture.ReleaseBuffer(frames);
    }
    Ok(())
}

fn drain_capture_packets(
    capture: &IAudioCaptureClient,
    args: &WorkerArgs,
    stream: &mut VisualizerStream,
    silence: &mut Vec<u8>,
) -> Result<(), i32> {
    // SAFETY: `GetNextPacketSize` queries queued frames on active capture client.
    let mut packet = unsafe { capture.GetNextPacketSize() }.map_err(|e| e.code().0)?;
    while packet > 0 {
        process_one_packet(capture, args, stream, silence)?;
        if args.stop_flag.load(Ordering::Acquire) {
            break;
        }
        // SAFETY: Next queued packet length.
        packet = unsafe { capture.GetNextPacketSize() }.map_err(|e| e.code().0)?;
    }
    Ok(())
}

fn forward_raw_data(
    args: &WorkerArgs,
    silence: &mut Vec<u8>,
    data_slice: Option<&[u8]>,
    raw_bytes: usize,
) {
    let Some(on_data) = args.legacy.on_data else {
        return;
    };
    let len_i32 = i32::try_from(raw_bytes).unwrap_or(i32::MAX);
    if let Some(bytes) = data_slice {
        // SAFETY: Legacy callback reads `len_i32` bytes synchronously during this call.
        unsafe {
            on_data(args.legacy.context, bytes.as_ptr(), len_i32);
        }
    } else {
        if silence.len() < raw_bytes {
            silence.resize(raw_bytes, 0);
        }
        // SAFETY: `silence` holds at least `raw_bytes` zero bytes.
        unsafe {
            on_data(args.legacy.context, silence.as_ptr(), len_i32);
        }
    }
}

fn dispatch_packet(
    args: &WorkerArgs,
    stream: &mut VisualizerStream,
    silence: &mut Vec<u8>,
    meta: RawPacketMeta,
) {
    // SAFETY: `GetTickCount64` has no preconditions.
    let now_ms = unsafe { GetTickCount64() };
    let data_slice = if meta.is_silent || meta.data_ptr.is_null() {
        None
    } else {
        // SAFETY: WASAPI `GetBuffer` guarantees `raw_bytes` readable bytes until `ReleaseBuffer`.
        Some(unsafe { std::slice::from_raw_parts(meta.data_ptr, meta.raw_bytes) })
    };
    if args.legacy.on_data.is_some() {
        forward_raw_data(args, silence, data_slice, meta.raw_bytes);
        return;
    }
    let pkt = PacketSlice {
        data: data_slice,
        frames: meta.frames,
        block_align: args.block_align,
    };
    if let Some(levels) = stream.process_packet(pkt, &args.format, now_ms) {
        args.seqlock.write(AudioLevelsSnapshot {
            levels: levels.levels,
            beat_accent: levels.beat_accent,
            timestamp_ms: now_ms,
            is_active: 1,
            has_fresh_audio: 1,
            reserved: [0; 6],
        });
        if let Some(on_levels) = args.legacy.on_levels {
            // SAFETY: `levels.levels` is a 5-element `[f32; 5]` slice valid for this sync call.
            unsafe {
                on_levels(
                    args.legacy.context,
                    levels.levels.as_ptr(),
                    levels.beat_accent,
                );
            }
        }
    }
}

fn notify_capture_stopped(args: &WorkerArgs, resolved_id: &str, failure: i32) {
    if failure < 0 && !args.stop_flag.load(Ordering::Acquire) {
        if let Some(q) = &args.queue {
            let _ = q.push(ShellEvent::AudioLoopbackDeviceChanged {
                device_id: resolved_id.to_owned(),
            });
        }
        if let Some(on_stopped) = args.legacy.on_stopped {
            // SAFETY: Synchronous notification invoked outside internal mutexes.
            unsafe {
                on_stopped(args.legacy.context, failure);
            }
        }
    }
}

struct MmcssGuard(Option<windows::Win32::Foundation::HANDLE>);

impl Drop for MmcssGuard {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            // SAFETY: Reverts matching `AvSetMmThreadCharacteristicsW` handle before thread exit.
            unsafe {
                let _ = AvRevertMmThreadCharacteristics(h);
            }
        }
    }
}

fn finish_capture_loop(client: &IAudioClient, args: &WorkerArgs, resolved_id: &str, failure: i32) {
    // SAFETY: Stop WASAPI stream before releasing interfaces.
    unsafe {
        let _ = client.Stop();
    }
    let mut snap = args.seqlock.read();
    snap.is_active = 0;
    args.seqlock.write(snap);
    notify_capture_stopped(args, resolved_id, failure);
}

fn run_capture_loop(
    client_wrap: &SendCom<IAudioClient>,
    capture_wrap: &SendCom<IAudioCaptureClient>,
    args: &WorkerArgs,
    resolved_id: &str,
) {
    let _com = ComMtaGuard::enter();
    let (client, capture) = (&client_wrap.0, &capture_wrap.0);
    let mut task_index = 0u32;
    // SAFETY: `"Pro Audio"` MMCSS priority registration; reverted on `_mmcss` drop.
    let _mmcss = MmcssGuard(
        unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &raw mut task_index) }.ok(),
    );
    let mut stream = VisualizerStream::new(args.format.sample_rate);
    let mut silence = vec![0u8; 480 * args.block_align];
    let events = [args.stop_event.0, args.data_event.0];
    let wait_handles = if args.use_event {
        &events[..]
    } else {
        &events[..1]
    };
    let timeout = if args.use_event {
        INFINITE
    } else {
        POLL_INTERVAL_MS
    };
    let mut failure = 0i32;
    while !args.stop_flag.load(Ordering::Acquire) {
        // SAFETY: Wait handles are valid Win32 event handles owned until join completes.
        if unsafe { WaitForMultipleObjects(wait_handles, false, timeout) } == WAIT_OBJECT_0
            || args.stop_flag.load(Ordering::Acquire)
        {
            break;
        }
        if let Err(hr) = drain_capture_packets(capture, args, &mut stream, &mut silence) {
            failure = hr;
            break;
        }
    }
    finish_capture_loop(client, args, resolved_id, failure);
}

fn open_activated_capture(
    device_id_utf16: Option<&[u16]>,
    data_event: &OwnedWin32Event,
) -> Result<(String, IMMDevice, ActivatedClient), (VnCoreError, i32)> {
    // SAFETY: `MMDeviceEnumerator` COM instantiation under initialized MTA scope.
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(|e| {
            (
                VnCoreError::Failure("MMDeviceEnumerator failed".to_owned()),
                e.code().0,
            )
        })?;
    let device = resolve_target_device(&enumerator, device_id_utf16).map_err(|e| {
        (
            VnCoreError::Failure("GetDefaultAudioEndpoint failed".to_owned()),
            e.code().0,
        )
    })?;
    let resolved_id = read_device_id(&device);
    let activated = activate_capture_client(&device, data_event).map_err(|hr| {
        (
            VnCoreError::Failure("IAudioClient init failed".to_owned()),
            hr,
        )
    })?;
    Ok((resolved_id, device, activated))
}

struct LoopbackLaunch {
    device_id_utf16: Vec<u16>,
    resolved_id: String,
    device: IMMDevice,
    activated: ActivatedClient,
    queue: Option<Arc<EventQueue<ShellEvent>>>,
    legacy: LegacyCallbacks,
}

fn active_seqlock() -> Arc<AudioLevelsSeqLock> {
    let sl = Arc::new(AudioLevelsSeqLock::new());
    sl.write(AudioLevelsSnapshot {
        is_active: 1,
        ..AudioLevelsSnapshot::default()
    });
    sl
}

fn launch_loopback(
    launch: LoopbackLaunch,
    stop_event: Arc<OwnedWin32Event>,
    data_event: OwnedWin32Event,
) -> Result<(i64, LoopbackFormat, i32), (VnCoreError, i32)> {
    let (seqlock, stop_flag) = (active_seqlock(), Arc::new(AtomicBool::new(false)));
    let format = launch.activated.format;
    let args = WorkerArgs {
        device_id_utf16: launch.device_id_utf16,
        format,
        block_align: launch.activated.block_align,
        use_event: launch.activated.use_event,
        seqlock: Arc::clone(&seqlock),
        stop_flag: Arc::clone(&stop_flag),
        stop_event: Arc::clone(&stop_event),
        data_event,
        queue: launch.queue,
        legacy: launch.legacy,
    };
    let worker = spawn_capture_worker(
        args,
        launch.activated.client,
        launch.activated.capture,
        launch.resolved_id.clone(),
    )
    .map_err(|hr| (VnCoreError::Failure("worker spawn failed".to_owned()), hr))?;
    let id = LOOPBACKS
        .insert(LoopbackSession {
            format,
            device_id: launch.resolved_id,
            device: Mutex::new(SendCom(launch.device)),
            seqlock,
            stop_flag,
            stop_event,
            worker: Mutex::new(Some(worker)),
        })
        .map_err(|e| (e, -2_147_024_882_i32))?;
    Ok((id, format, 0))
}

/// Starts a new loopback capture session registered in [`LOOPBACKS`].
///
/// # Errors
/// Returns `Err((VnCoreError, hresult))` on COM/WASAPI activation or worker spawn failure.
pub fn start_loopback(
    device_id_utf16: Option<&[u16]>,
    queue: Option<Arc<EventQueue<ShellEvent>>>,
    legacy: LegacyCallbacks,
) -> Result<(i64, LoopbackFormat, i32), (VnCoreError, i32)> {
    let _com = ComMtaGuard::enter();
    let stop_event = Arc::new(
        OwnedWin32Event::create(true)
            .map_err(|hr| (VnCoreError::Failure("CreateEventW failed".to_owned()), hr))?,
    );
    let data_event = OwnedWin32Event::create(false)
        .map_err(|hr| (VnCoreError::Failure("CreateEventW failed".to_owned()), hr))?;
    let (resolved_id, device, activated) = open_activated_capture(device_id_utf16, &data_event)?;
    let launch = LoopbackLaunch {
        device_id_utf16: device_id_utf16.unwrap_or(&[]).to_vec(),
        resolved_id,
        device,
        activated,
        queue,
        legacy,
    };
    launch_loopback(launch, stop_event, data_event)
}

/// Polls the latest `AudioLevelsSnapshot` for `handle` in O(1) without blocking.
#[must_use]
pub fn poll_loopback_levels(handle: i64) -> Option<AudioLevelsSnapshot> {
    let lease = LOOPBACKS.acquire(handle)?;
    Some(lease.seqlock.read())
}

fn join_or_detach_worker(worker: &Mutex<Option<JoinHandle<()>>>) {
    let thread_opt = worker.lock().take();
    if let Some(join_handle) = thread_opt
        && join_handle.thread().id() != thread::current().id()
    {
        let _ = join_handle.join();
    }
}

/// Stops and destroys a loopback capture session cleanly, detaching if called from the worker thread itself.
pub fn stop_loopback(handle: i64) -> bool {
    let Some(lease) = LOOPBACKS.acquire(handle) else {
        return false;
    };
    lease.stop_flag.store(true, Ordering::Release);
    lease.stop_event.signal();
    join_or_detach_worker(&lease.worker);
    LOOPBACKS.remove(handle)
}

/// Queries `(device_id_utf16, is_device_active)` for a live loopback handle.
#[must_use]
pub fn get_loopback_device_status(handle: i64) -> Option<(Vec<u16>, bool)> {
    let lease = LOOPBACKS.acquire(handle)?;
    let _com = ComMtaGuard::enter();
    let dev = lease.device.lock();
    // SAFETY: `IMMDevice::GetState` is a valid MTA COM query on live `lease.device`.
    let active = unsafe { dev.0.GetState() }.is_ok_and(|s| s == DEVICE_STATE_ACTIVE);
    Some((lease.device_id.encode_utf16().collect(), active))
}

/// Resolves the active render device ID (validating `requested` or falling back to default render endpoint).
///
/// # Errors
/// Returns an `Err(hresult)` if `CoreAudio` enumeration fails.
pub fn resolve_loopback_device_id(requested: Option<&[u16]>) -> Result<Vec<u16>, i32> {
    let _com = ComMtaGuard::enter();
    // SAFETY: `MMDeviceEnumerator` COM instantiation under MTA scope.
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|e| e.code().0)?;
    let device = resolve_target_device(&enumerator, requested).map_err(|e| e.code().0)?;
    Ok(read_device_id(&device).encode_utf16().collect())
}

/// Returns the mix format of an open loopback handle (used by legacy helpers if needed).
#[must_use]
pub fn get_loopback_format(handle: i64) -> Option<LoopbackFormat> {
    LOOPBACKS.acquire(handle).map(|l| l.format)
}

/// Encodes UTF-8 device ID into UTF-16 without embedded NULs for `VnLoopbackCreateReq`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] on interior NULs.
pub fn device_id_utf8_to_u16(s: &str) -> Result<Vec<u16>, VnCoreError> {
    let mut wide = to_wide_null(s)?;
    wide.pop();
    Ok(wide)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_from_self_thread_detaches_without_deadlock() {
        let slot: Arc<Mutex<Option<JoinHandle<()>>>> = Arc::new(Mutex::new(None));
        let ready = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));

        let slot_bg = Arc::clone(&slot);
        let ready_bg = Arc::clone(&ready);
        let done_bg = Arc::clone(&done);
        let handle = thread::spawn(move || {
            while !ready_bg.load(Ordering::Acquire) {
                thread::yield_now();
            }
            join_or_detach_worker(&slot_bg);
            done_bg.store(true, Ordering::Release);
        });
        *slot.lock() = Some(handle);
        ready.store(true, Ordering::Release);
        while !done.load(Ordering::Acquire) {
            thread::yield_now();
        }
        assert!(slot.lock().is_none());
    }
}
