//! Per-application `CoreAudio` session snapshots, volume control cache, Win32 version metadata,
//! and coarse [`AudioMixerHandle`] snapshots/commands for ABI 2.2.

use std::ffi::c_void;
use std::sync::Arc;

use parking_lot::Mutex;
use vnotch_core::VnCoreError;
use vnotch_core::audio::mixer::RawSessionRecord;
use vnotch_core::audio::{
    AudioMixerSnapshot, CachedSessionMetadata, SessionMetadataCache, build_snapshot_sessions,
    extract_exe_stem, resolve_fallback_name, select_icon_glyph,
};
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IAudioSessionControl, IAudioSessionControl2, IAudioSessionEnumerator,
    IAudioSessionManager2, IMMDevice, IMMDeviceCollection, IMMDeviceEnumerator, ISimpleAudioVolume,
    MMDeviceEnumerator, eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::core::{Interface, PWSTR};
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};

use crate::events::{EventQueue, ShellEvent};
use crate::handles::ImmortalRegistry;

use super::ComMtaGuard;
use super::mixer::{
    capture_volume_get, capture_volume_get_state, capture_volume_invalidate, capture_volume_set,
    enumerate_devices, volume_endpoint_close, volume_endpoint_get, volume_endpoint_open,
};

const SET_CACHE_LIFETIME_MS: u64 = 3_000;
const MAX_VER_INFO_BYTES: u32 = 4 * 1024 * 1024;

struct CoTaskWstr(PWSTR);

impl Drop for CoTaskWstr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: COM-allocated `PWSTR` freed once via `CoTaskMemFree`.
            unsafe {
                CoTaskMemFree(Some(self.0.0.cast()));
            }
            self.0 = PWSTR::null();
        }
    }
}

struct OwnedProcessHandle(HANDLE);

impl Drop for OwnedProcessHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Owned Win32 process handle closed once.
            unsafe {
                let _ = CloseHandle(self.0);
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

fn take_pwstr(pwstr: Option<PWSTR>) -> String {
    let Some(ptr) = pwstr else {
        return String::new();
    };
    let guard = CoTaskWstr(ptr);
    if guard.0.is_null() {
        return String::new();
    }
    // SAFETY: Non-null NUL-terminated UTF-16 string valid until `guard` drops.
    unsafe { guard.0.to_string().unwrap_or_default() }
}

/// Captured per-session metadata and COM interfaces inside an open snapshot.
pub struct CapturedSession {
    control: IAudioSessionControl2,
    volume: Option<ISimpleAudioVolume>,
    meter: Option<IAudioMeterInformation>,
    /// Display name returned by `IAudioSessionControl::GetDisplayName`.
    pub display_name: String,
    /// Session identifier string.
    pub identifier: String,
    /// Instance identifier string.
    pub instance_identifier: String,
    /// Owning Windows process ID.
    pub process_id: u32,
    /// `AudioSessionState` (`0 = Inactive`, `1 = Active`, `2 = Expired`).
    pub state: i32,
    /// True if `IsSystemSoundsSession() == S_OK`.
    pub is_system_sounds: bool,
}

// SAFETY: CoreAudio MTA COM proxies inside `CapturedSession` are accessed across threads under COM MTA.
unsafe impl Send for CapturedSession {}
// SAFETY: Methods synchronize through COM MTA apartment / read-only fields.
unsafe impl Sync for CapturedSession {}

/// Snapshot of active audio sessions on the default (or all active) render endpoints.
pub struct SessionSnapshot {
    /// Captured sessions in enumeration order.
    pub sessions: Vec<CapturedSession>,
}

/// Independent `ISimpleAudioVolume` + `IAudioSessionControl2` lease surviving snapshot closure.
pub struct SessionVolumeLease {
    volume: ISimpleAudioVolume,
    control: Option<IAudioSessionControl2>,
}

// SAFETY: CoreAudio MTA COM proxies are safe across threads.
unsafe impl Send for SessionVolumeLease {}
// SAFETY: Synchronized by COM MTA / immutable fields.
unsafe impl Sync for SessionVolumeLease {}

static SESSION_SNAPSHOTS: ImmortalRegistry<SessionSnapshot> = ImmortalRegistry::new();
static VOLUME_LEASES: ImmortalRegistry<SessionVolumeLease> = ImmortalRegistry::new();

struct SetVolumeCache {
    volume: Option<ISimpleAudioVolume>,
    pid: u32,
    is_system: bool,
    tick: u64,
}

// SAFETY: MTA COM `ISimpleAudioVolume` proxy synchronized exclusively under `SET_CACHE` mutex.
unsafe impl Send for SetVolumeCache {}

static SET_CACHE: Mutex<SetVolumeCache> = Mutex::new(SetVolumeCache {
    volume: None,
    pid: 0,
    is_system: false,
    tick: 0,
});

static METADATA_CACHE: Mutex<Option<SessionMetadataCache>> = Mutex::new(None);

fn append_endpoint_sessions(device: &IMMDevice, out: &mut Vec<CapturedSession>) -> Result<(), i32> {
    // SAFETY: Standard CoreAudio `IAudioSessionManager2` activation on live `IMMDevice`.
    let manager: IAudioSessionManager2 =
        unsafe { device.Activate(CLSCTX_ALL, None) }.map_err(|e| e.code().0)?;
    // SAFETY: Queries active session enumerator.
    let enumerator: IAudioSessionEnumerator =
        unsafe { manager.GetSessionEnumerator() }.map_err(|e| e.code().0)?;
    // SAFETY: Queries enumerated session count.
    let count = unsafe { enumerator.GetCount() }.map_err(|e| e.code().0)?;
    for i in 0..count {
        // SAFETY: Valid index `0..count`.
        let Ok(basic): Result<IAudioSessionControl, _> = (unsafe { enumerator.GetSession(i) })
        else {
            continue;
        };
        let Ok(control) = basic.cast::<IAudioSessionControl2>() else {
            continue;
        };
        let volume = basic.cast::<ISimpleAudioVolume>().ok();
        let meter = basic.cast::<IAudioMeterInformation>().ok();
        // SAFETY: Valid COM queries on live `IAudioSessionControl2`.
        let process_id = unsafe { control.GetProcessId() }.unwrap_or(0);
        // SAFETY: Valid COM `IsSystemSoundsSession` check (`S_OK` == `0`).
        let is_system_sounds = unsafe { control.IsSystemSoundsSession() }.0 == 0;
        // SAFETY: Valid COM `GetState` query.
        let state = unsafe { control.GetState() }.map_or(0, |s| s.0);
        // SAFETY: COM string getters return COM-allocated `PWSTR` freed via `take_pwstr`.
        let display_name = take_pwstr(unsafe { control.GetDisplayName() }.ok());
        // SAFETY: See above.
        let identifier = take_pwstr(unsafe { control.GetSessionIdentifier() }.ok());
        // SAFETY: See above.
        let instance_identifier =
            take_pwstr(unsafe { control.GetSessionInstanceIdentifier() }.ok());
        out.push(CapturedSession {
            control,
            volume,
            meter,
            display_name,
            identifier,
            instance_identifier,
            process_id,
            state,
            is_system_sounds,
        });
    }
    Ok(())
}

impl CapturedSession {
    /// Reads current peak meter value in `[0.0, 1.0]`, returning `0.0` on disconnected meter.
    #[must_use]
    pub(crate) fn read_peak_safe(&self) -> f32 {
        let Some(meter) = &self.meter else {
            return 0.0;
        };
        // SAFETY: Valid COM `IAudioMeterInformation::GetPeakValue` call under MTA scope.
        let peak = unsafe { meter.GetPeakValue() }.unwrap_or(0.0);
        if peak.is_finite() {
            peak.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Reads `(clamped_volume, is_muted)` from `ISimpleAudioVolume`.
    #[must_use]
    pub(crate) fn read_volume_and_mute(&self) -> Option<(f32, bool)> {
        let vol = self.volume.as_ref()?;
        // SAFETY: Valid COM `GetMasterVolume` and `GetMute` calls under MTA scope.
        let raw = unsafe { vol.GetMasterVolume() }.ok()?;
        // SAFETY: Valid COM `GetMute` call under MTA scope.
        let muted = unsafe { vol.GetMute() }.ok()?.as_bool();
        let clamped = if raw.is_nan() {
            0.0
        } else {
            raw.clamp(0.0, 1.0)
        };
        Some((clamped, muted))
    }

    /// Clones `(ISimpleAudioVolume, IAudioSessionControl2)` for short-lived write caching.
    #[must_use]
    pub(crate) fn clone_volume_and_control(
        &self,
    ) -> Option<(ISimpleAudioVolume, IAudioSessionControl2)> {
        Some((self.volume.clone()?, self.control.clone()))
    }
}

pub(crate) fn build_session_list(all_endpoints: bool) -> Result<SessionSnapshot, i32> {
    let _com = ComMtaGuard::enter();
    // SAFETY: CoreAudio `MMDeviceEnumerator` COM instantiation under MTA scope.
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|e| e.code().0)?;
    let mut sessions = Vec::new();
    if all_endpoints {
        // SAFETY: Active render endpoints collection.
        let collection: IMMDeviceCollection =
            unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }
                .map_err(|e| e.code().0)?;
        // SAFETY: Live collection item count.
        let count = unsafe { collection.GetCount() }.map_err(|e| e.code().0)?;
        for i in 0..count {
            // SAFETY: Valid COM call retrieving endpoint `i < count` from active collection.
            if let Ok(dev) = unsafe { collection.Item(i) } {
                let _ = append_endpoint_sessions(&dev, &mut sessions);
            }
        }
    } else {
        // SAFETY: Default active render multimedia endpoint.
        let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) }
            .map_err(|e| e.code().0)?;
        append_endpoint_sessions(&device, &mut sessions)?;
    }
    Ok(SessionSnapshot { sessions })
}

/// Opens an audio session snapshot on the default (or all active) render endpoints.
///
/// # Errors
/// Returns `Err((VnCoreError, hresult))` on COM or registry limit failure.
pub fn sessions_open(all_endpoints: bool) -> Result<(i64, usize), (VnCoreError, i32)> {
    let snap = build_session_list(all_endpoints)
        .map_err(|hr| (VnCoreError::Failure("sessions_open failed".to_owned()), hr))?;
    let count = snap.sessions.len();
    let id = SESSION_SNAPSHOTS
        .insert(snap)
        .map_err(|e| (e, -2_147_024_882_i32))?;
    Ok((id, count))
}

/// Closes an open [`SessionSnapshot`] handle.
pub fn sessions_close(handle: i64) -> bool {
    SESSION_SNAPSHOTS.remove(handle)
}

/// Reads the `AudioSessionState` (`0/1/2`) at `index` inside `snapshot`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if handle or index is invalid.
pub fn session_get_state(handle: i64, index: usize) -> Result<i32, VnCoreError> {
    let lease = SESSION_SNAPSHOTS
        .acquire(handle)
        .ok_or(VnCoreError::InvalidArg("invalid session snapshot handle"))?;
    lease
        .sessions
        .get(index)
        .map(|s| s.state)
        .ok_or(VnCoreError::InvalidArg("session index out of range"))
}

/// Reads `(process_id, is_system_sounds)` directly from snapshot metadata without volume COM calls.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] on bad handle or out-of-range index.
pub fn session_get_basic_info(handle: i64, index: usize) -> Result<(u32, bool), VnCoreError> {
    let lease = SESSION_SNAPSHOTS
        .acquire(handle)
        .ok_or(VnCoreError::InvalidArg("invalid session snapshot handle"))?;
    let sess = lease
        .sessions
        .get(index)
        .ok_or(VnCoreError::InvalidArg("session index out of range"))?;
    Ok((sess.process_id, sess.is_system_sounds))
}

/// Reads a session UTF-16 string (`0 = display_name`, `1 = identifier`, `2 = instance_identifier`).
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] on bad handle, index, or string kind.
pub fn session_get_string(handle: i64, index: usize, kind: i32) -> Result<Vec<u16>, VnCoreError> {
    let lease = SESSION_SNAPSHOTS
        .acquire(handle)
        .ok_or(VnCoreError::InvalidArg("invalid session snapshot handle"))?;
    let sess = lease
        .sessions
        .get(index)
        .ok_or(VnCoreError::InvalidArg("session index out of range"))?;
    let text = match kind {
        0 => &sess.display_name,
        1 => &sess.identifier,
        2 => &sess.instance_identifier,
        _ => return Err(VnCoreError::InvalidArg("invalid session string kind")),
    };
    Ok(text.encode_utf16().collect())
}

/// Reads the instantaneous `IAudioMeterInformation::GetPeakValue` for session `index`.
///
/// # Errors
/// Returns `Err((VnCoreError, hresult))` on invalid handle/index or COM error.
pub fn session_read_peak(handle: i64, index: usize) -> Result<f32, (VnCoreError, i32)> {
    let lease = SESSION_SNAPSHOTS.acquire(handle).ok_or((
        VnCoreError::InvalidArg("invalid session snapshot handle"),
        -2_147_024_809_i32,
    ))?;
    let sess = lease.sessions.get(index).ok_or((
        VnCoreError::InvalidArg("session index out of range"),
        -2_147_024_809_i32,
    ))?;
    let Some(meter) = &sess.meter else {
        return Err((
            VnCoreError::Failure("no IAudioMeterInformation".to_owned()),
            -2_147_467_262_i32,
        ));
    };
    let _com = ComMtaGuard::enter();
    // SAFETY: Valid COM call on live `IAudioMeterInformation`.
    unsafe { meter.GetPeakValue() }.map_err(|e| {
        (
            VnCoreError::Failure("GetPeakValue failed".to_owned()),
            e.code().0,
        )
    })
}

/// Opens an independent [`SessionVolumeLease`] handle for session `index`.
///
/// # Errors
/// Returns `Err((VnCoreError, hresult))` on invalid handle/index or missing volume interface.
pub fn session_open_volume(handle: i64, index: usize) -> Result<i64, (VnCoreError, i32)> {
    let lease = SESSION_SNAPSHOTS.acquire(handle).ok_or((
        VnCoreError::InvalidArg("invalid session snapshot handle"),
        -2_147_024_809_i32,
    ))?;
    let sess = lease.sessions.get(index).ok_or((
        VnCoreError::InvalidArg("session index out of range"),
        -2_147_024_809_i32,
    ))?;
    let Some(vol) = &sess.volume else {
        return Err((
            VnCoreError::Failure("no ISimpleAudioVolume".to_owned()),
            -2_147_467_262_i32,
        ));
    };
    VOLUME_LEASES
        .insert(SessionVolumeLease {
            volume: vol.clone(),
            control: Some(sess.control.clone()),
        })
        .map_err(|e| (e, -2_147_024_882_i32))
}

/// Reads the live `AudioSessionState` from an open [`SessionVolumeLease`].
///
/// # Errors
/// Returns `Err((VnCoreError, hresult))` on invalid handle or COM error.
pub fn audio_volume_get_state(handle: i64) -> Result<i32, (VnCoreError, i32)> {
    let lease = VOLUME_LEASES.acquire(handle).ok_or((
        VnCoreError::InvalidArg("invalid audio volume handle"),
        -2_147_024_809_i32,
    ))?;
    let Some(ctrl) = &lease.control else {
        return Err((
            VnCoreError::Failure("missing IAudioSessionControl2".to_owned()),
            -2_147_467_262_i32,
        ));
    };
    let _com = ComMtaGuard::enter();
    // SAFETY: Valid COM state query.
    unsafe { ctrl.GetState() }.map(|s| s.0).map_err(|e| {
        (
            VnCoreError::Failure("GetState failed".to_owned()),
            e.code().0,
        )
    })
}

/// Reads `(scalar, muted)` from an open [`SessionVolumeLease`].
///
/// # Errors
/// Returns `Err((VnCoreError, hresult))` on invalid handle or COM failure.
pub fn audio_volume_get(handle: i64) -> Result<(f32, bool), (VnCoreError, i32)> {
    let lease = VOLUME_LEASES.acquire(handle).ok_or((
        VnCoreError::InvalidArg("invalid audio volume handle"),
        -2_147_024_809_i32,
    ))?;
    let _com = ComMtaGuard::enter();
    // SAFETY: Valid COM queries on `ISimpleAudioVolume`.
    let scalar = unsafe { lease.volume.GetMasterVolume() }.map_err(|e| {
        (
            VnCoreError::Failure("GetMasterVolume failed".to_owned()),
            e.code().0,
        )
    })?;
    // SAFETY: See above.
    let muted = unsafe { lease.volume.GetMute() }.map_err(|e| {
        (
            VnCoreError::Failure("GetMute failed".to_owned()),
            e.code().0,
        )
    })?;
    Ok((scalar, muted.as_bool()))
}

/// Sets scalar volume (`0.0..=1.0`) on an open [`SessionVolumeLease`].
///
/// # Errors
/// Returns `Err((VnCoreError, hresult))` on invalid handle or COM failure.
pub fn audio_volume_set_volume(handle: i64, scalar: f32) -> Result<(), (VnCoreError, i32)> {
    let lease = VOLUME_LEASES.acquire(handle).ok_or((
        VnCoreError::InvalidArg("invalid audio volume handle"),
        -2_147_024_809_i32,
    ))?;
    let _com = ComMtaGuard::enter();
    // SAFETY: Valid COM call on `ISimpleAudioVolume` (out-of-range `scalar` fails with E_INVALIDARG).
    unsafe { lease.volume.SetMasterVolume(scalar, std::ptr::null()) }.map_err(|e| {
        (
            VnCoreError::Failure("SetMasterVolume failed".to_owned()),
            e.code().0,
        )
    })
}

/// Sets mute state on an open [`SessionVolumeLease`].
///
/// # Errors
/// Returns `Err((VnCoreError, hresult))` on invalid handle or COM failure.
pub fn audio_volume_set_mute(handle: i64, muted: bool) -> Result<(), (VnCoreError, i32)> {
    let lease = VOLUME_LEASES.acquire(handle).ok_or((
        VnCoreError::InvalidArg("invalid audio volume handle"),
        -2_147_024_809_i32,
    ))?;
    let _com = ComMtaGuard::enter();
    // SAFETY: Valid COM call on `ISimpleAudioVolume`.
    unsafe { lease.volume.SetMute(muted, std::ptr::null()) }.map_err(|e| {
        (
            VnCoreError::Failure("SetMute failed".to_owned()),
            e.code().0,
        )
    })
}

/// Closes a [`SessionVolumeLease`] handle.
pub fn audio_volume_close(handle: i64) -> bool {
    VOLUME_LEASES.remove(handle)
}

const SESSION_STATE_ACTIVE: i32 = 1;
const SESSION_STATE_EXPIRED: i32 = 2;
const HRESULT_NOT_FOUND: i32 = -2_147_023_728_i32;

fn session_matches(s: &CapturedSession, process_id: u32) -> bool {
    if process_id == 0 {
        s.is_system_sounds
    } else {
        !s.is_system_sounds && s.process_id == process_id
    }
}

fn apply_single_session_volume(vol: &ISimpleAudioVolume, clamped: f32) -> i32 {
    // SAFETY: Valid COM call on `ISimpleAudioVolume`.
    let hr = unsafe { vol.SetMasterVolume(clamped, std::ptr::null()) }
        .err()
        .map_or(0, |e| e.code().0);
    if hr >= 0 && clamped > 0.001 {
        // SAFETY: Auto-unmute on positive slider drag if currently muted.
        if unsafe { vol.GetMute() }.is_ok_and(windows::core::BOOL::as_bool) {
            // SAFETY: Valid COM unmute call.
            let _ = unsafe { vol.SetMute(false, std::ptr::null()) };
        }
    }
    hr
}

fn take_cached_session_volume(process_id: u32, now: u64) -> Option<(ISimpleAudioVolume, u64)> {
    let is_sys = process_id == 0;
    let mut guard = SET_CACHE.lock();
    let cache_valid = guard.volume.is_some()
        && guard.pid == process_id
        && guard.is_system == is_sys
        && now.saturating_sub(guard.tick) < SET_CACHE_LIFETIME_MS;
    if cache_valid && let Some(ref vol) = guard.volume {
        return Some((vol.clone(), guard.tick));
    }
    guard.volume = None;
    None
}

fn invalidate_set_cache_if_tick(used_tick: u64) {
    let mut guard = SET_CACHE.lock();
    if guard.tick == used_tick {
        guard.volume = None;
    }
}

fn apply_volume_to_matching_sessions(
    sessions: &[CapturedSession],
    process_id: u32,
    clamped: f32,
) -> (usize, bool, Option<ISimpleAudioVolume>) {
    let (mut matched_count, mut updated_any) = (0usize, false);
    let mut cache_candidate: Option<ISimpleAudioVolume> = None;
    for s in sessions {
        if s.state == SESSION_STATE_EXPIRED || !session_matches(s, process_id) {
            continue;
        }
        let Some(ref vol) = s.volume else { continue };
        matched_count += 1;
        if apply_single_session_volume(vol, clamped) >= 0 {
            updated_any = true;
            if s.state == SESSION_STATE_ACTIVE || cache_candidate.is_none() {
                cache_candidate = Some(vol.clone());
            }
        }
    }
    (matched_count, updated_any, cache_candidate)
}

/// Sets per-process session volume (`0` = system sounds), applying to all active/inactive matching sessions.
#[must_use]
pub fn set_session_volume(process_id: u32, scalar: f32) -> i32 {
    let _com = ComMtaGuard::enter();
    let clamped = scalar.clamp(0.0, 1.0);
    // SAFETY: `GetTickCount64` has no preconditions.
    let now = unsafe { GetTickCount64() };
    if let Some((vol, cached_tick)) = take_cached_session_volume(process_id, now) {
        let hr = apply_single_session_volume(&vol, clamped);
        if hr >= 0 {
            return hr;
        }
        invalidate_set_cache_if_tick(cached_tick);
    }
    let Ok(snap) = build_session_list(false) else {
        return -2_147_467_259_i32;
    };
    let (matched_count, updated_any, cache_candidate) =
        apply_volume_to_matching_sessions(&snap.sessions, process_id, clamped);
    if !updated_any {
        return HRESULT_NOT_FOUND;
    }
    if matched_count == 1
        && let Some(vol) = cache_candidate
    {
        let mut guard = SET_CACHE.lock();
        guard.volume = Some(vol);
        guard.pid = process_id;
        guard.is_system = process_id == 0;
        guard.tick = now;
    }
    0
}

fn determine_target_mute(sessions: &[CapturedSession], process_id: u32) -> Option<bool> {
    let mut target = None;
    for s in sessions {
        if s.state == SESSION_STATE_EXPIRED || !session_matches(s, process_id) {
            continue;
        }
        let Some(ref vol) = s.volume else { continue };
        // SAFETY: Valid COM query for current mute state.
        if let Ok(muted) = unsafe { vol.GetMute() } {
            target = Some(!muted.as_bool());
            if s.state == SESSION_STATE_ACTIVE {
                break;
            }
        }
    }
    target
}

/// Toggles mute state across all non-expired matching sessions for `process_id`, returning `(new_muted, hresult)`.
#[must_use]
pub fn toggle_session_mute(process_id: u32) -> (bool, i32) {
    let _com = ComMtaGuard::enter();
    {
        let mut cache = SET_CACHE.lock();
        cache.volume = None;
        cache.pid = 0;
        cache.is_system = false;
        cache.tick = 0;
    }
    let snap = match build_session_list(false) {
        Ok(s) => s,
        Err(hr) => return (false, hr),
    };
    let Some(target_mute) = determine_target_mute(&snap.sessions, process_id) else {
        return (false, HRESULT_NOT_FOUND);
    };
    let mut updated_any = false;
    for s in &snap.sessions {
        if s.state == SESSION_STATE_EXPIRED || !session_matches(s, process_id) {
            continue;
        }
        let Some(ref vol) = s.volume else { continue };
        // SAFETY: Valid COM mute update.
        if unsafe { vol.SetMute(target_mute, std::ptr::null()) }.is_ok() {
            updated_any = true;
        }
    }
    if updated_any {
        (target_mute, 0)
    } else {
        (false, HRESULT_NOT_FOUND)
    }
}

/// Invalidates the cached `ISimpleAudioVolume` and resolved process metadata cache.
pub fn invalidate_session_cache() {
    let mut cache = SET_CACHE.lock();
    cache.volume = None;
    cache.pid = 0;
    cache.is_system = false;
    cache.tick = 0;
    drop(cache);
    *METADATA_CACHE.lock() = None;
}

fn read_version_block(exe_path_z: &[u16]) -> Option<Vec<u8>> {
    let mut unused = 0u32;
    // SAFETY: `exe_path_z` is NUL-terminated UTF-16.
    let size = unsafe { GetFileVersionInfoSizeW(exe_path_z.as_ptr(), &raw mut unused) };
    if size == 0 || size > MAX_VER_INFO_BYTES {
        return None;
    }
    let mut ver_data = vec![0u8; usize::try_from(size).unwrap_or(0)];
    // SAFETY: `ver_data` has capacity `size` matching `GetFileVersionInfoSizeW`.
    if unsafe { GetFileVersionInfoW(exe_path_z.as_ptr(), 0, size, ver_data.as_mut_ptr().cast()) }
        == 0
    {
        return None;
    }
    Some(ver_data)
}

#[allow(
    clippy::cast_lossless,
    reason = "u16::from is not const inside const fn byte widening to UTF-16"
)]
const fn encode_ascii_u16<const N: usize>(bytes: &[u8; N]) -> [u16; N] {
    let mut out = [0u16; N];
    let mut i = 0;
    while i < N {
        out[i] = bytes[i] as u16;
        i += 1;
    }
    out
}

const VAR_FILE_INFO_TRANSLATION_W: [u16; 25] = encode_ascii_u16(b"\\VarFileInfo\\Translation\0");
const STRING_FILE_INFO_PREFIX_W: [u16; 16] = encode_ascii_u16(b"\\StringFileInfo\\");
const FILE_DESC_SUFFIX_W: [u16; 17] = encode_ascii_u16(b"\\FileDescription\0");

fn hex_nibble_u16(n: u16) -> u16 {
    let d = n & 0xF;
    if d < 10 {
        u16::from(b'0') + d
    } else {
        u16::from(b'a') + (d - 10)
    }
}

fn build_file_description_key_w(lang: u16, cp: u16) -> [u16; 41] {
    let mut buf = [0u16; 41];
    buf[..16].copy_from_slice(&STRING_FILE_INFO_PREFIX_W);
    for (idx, val) in [(16, lang), (20, cp)] {
        buf[idx] = hex_nibble_u16(val >> 12);
        buf[idx + 1] = hex_nibble_u16(val >> 8);
        buf[idx + 2] = hex_nibble_u16(val >> 4);
        buf[idx + 3] = hex_nibble_u16(val);
    }
    buf[24..].copy_from_slice(&FILE_DESC_SUFFIX_W);
    buf
}

fn query_translation_desc(ver_data: &[u8], lang: u16, cp: u16) -> Option<String> {
    let key_w = build_file_description_key_w(lang, cp);
    let (mut desc_ptr, mut chars) = (std::ptr::null_mut::<c_void>(), 0u32);
    // SAFETY: `VerQueryValueW` points into `ver_data` when non-zero & `chars > 1`.
    if unsafe {
        VerQueryValueW(
            ver_data.as_ptr().cast(),
            key_w.as_ptr(),
            &raw mut desc_ptr,
            &raw mut chars,
        )
    } == 0
        || desc_ptr.is_null()
        || chars <= 1
    {
        return None;
    }
    // SAFETY: Valid UTF-16 string of `chars - 1` units inside `ver_data`.
    let units = unsafe {
        std::slice::from_raw_parts(
            desc_ptr.cast::<u16>(),
            usize::try_from(chars - 1).unwrap_or(0),
        )
    };
    let trimmed = String::from_utf16_lossy(units).trim().to_owned();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn extract_version_description(exe_path_z: &[u16]) -> String {
    let Some(ver_data) = read_version_block(exe_path_z) else {
        return String::new();
    };
    let (mut trans_ptr, mut bytes) = (std::ptr::null_mut::<c_void>(), 0u32);
    // SAFETY: `VerQueryValueW` returns pointer into `ver_data`.
    if unsafe {
        VerQueryValueW(
            ver_data.as_ptr().cast(),
            VAR_FILE_INFO_TRANSLATION_W.as_ptr(),
            &raw mut trans_ptr,
            &raw mut bytes,
        )
    } == 0
        || trans_ptr.is_null()
    {
        return String::new();
    }
    let pair_count = usize::try_from(bytes).unwrap_or(0) / 4;
    // SAFETY: `trans_ptr` points to `pair_count` aligned `[u16; 2]` translation entries inside `ver_data`.
    let pairs = unsafe { std::slice::from_raw_parts(trans_ptr.cast::<[u16; 2]>(), pair_count) };
    for &[lang, cp] in pairs {
        if let Some(desc) = query_translation_desc(&ver_data, lang, cp) {
            return desc;
        }
    }
    String::new()
}

fn query_uncached_metadata(
    started: u64,
    fallback_display: &str,
    proc_handle: HANDLE,
) -> CachedSessionMetadata {
    let mut buf = vec![0u16; 1024];
    let mut len = u32::try_from(buf.len()).unwrap_or(1024);
    let mut exe_path = None;
    let mut resolved_name = String::new();
    // SAFETY: Valid limited-query `HANDLE` and output buffer of length `len`.
    if unsafe { QueryFullProcessImageNameW(proc_handle, 0, buf.as_mut_ptr(), &raw mut len) } != 0
        && len > 0
    {
        let ulen = usize::try_from(len).unwrap_or(0).min(buf.len());
        let path_str = String::from_utf16_lossy(&buf[..ulen]);
        let mut path_z = Vec::with_capacity(ulen + 1);
        path_z.extend_from_slice(&buf[..ulen]);
        path_z.push(0);
        resolved_name = extract_version_description(&path_z);
        if resolved_name.is_empty() {
            extract_exe_stem(&path_str).clone_into(&mut resolved_name);
        }
        exe_path = Some(path_str);
    }
    if resolved_name.is_empty() {
        resolve_fallback_name("", fallback_display).clone_into(&mut resolved_name);
    }
    CachedSessionMetadata {
        started_at: started,
        display_name: resolved_name,
        exe_path,
    }
}

fn query_process_start_time(proc_handle: HANDLE) -> u64 {
    let (mut create, mut exit, mut kern, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: Valid `FILETIME` out pointers on open `HANDLE`.
    let has_times = unsafe {
        GetProcessTimes(
            proc_handle,
            &raw mut create,
            &raw mut exit,
            &raw mut kern,
            &raw mut user,
        )
    } != 0;
    if has_times {
        (u64::from(create.dwHighDateTime) << 32) | u64::from(create.dwLowDateTime)
    } else {
        0
    }
}

/// Resolves display name & executable path for `pid`, caching up to 128 live process identities.
pub fn resolve_session_metadata(
    pid: u32,
    raw_identifier: &str,
    fallback_display: &str,
) -> CachedSessionMetadata {
    if pid == 0 {
        return CachedSessionMetadata {
            started_at: 0,
            display_name: resolve_fallback_name("", fallback_display).to_owned(),
            exe_path: None,
        };
    }
    // SAFETY: Opens limited query handle to inspect process start time & image path.
    let proc_handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if proc_handle.is_null() {
        return CachedSessionMetadata {
            started_at: 0,
            display_name: resolve_fallback_name("", fallback_display).to_owned(),
            exe_path: None,
        };
    }
    let _guard = OwnedProcessHandle(proc_handle);
    let started = query_process_start_time(proc_handle);
    let mut cache_guard = METADATA_CACHE.lock();
    let cache = cache_guard.get_or_insert_with(SessionMetadataCache::default);
    if let Some(hit) = cache.get(pid, raw_identifier, started) {
        return hit.clone();
    }
    drop(cache_guard);

    let computed = query_uncached_metadata(started, fallback_display, proc_handle);
    let mut cache_guard = METADATA_CACHE.lock();
    let cache = cache_guard.get_or_insert_with(SessionMetadataCache::default);
    cache.insert(pid, raw_identifier.to_owned(), computed.clone());
    computed
}

/// Collects raw active/inactive sessions from the default render endpoint.
///
/// # Errors
/// Returns `Err(hresult)` on COM failure.
pub fn collect_raw_session_records() -> Result<Vec<RawSessionRecord>, i32> {
    let snap = build_session_list(false)?;
    let _com = ComMtaGuard::enter();
    let mut out = Vec::with_capacity(snap.sessions.len());
    for s in snap.sessions {
        let Some(vol) = s.volume else { continue };
        // SAFETY: Valid COM volume queries on `ISimpleAudioVolume`.
        let Ok(scalar) = (unsafe { vol.GetMasterVolume() }) else {
            continue;
        };
        // SAFETY: Valid COM mute query.
        let Ok(muted) = (unsafe { vol.GetMute() }) else {
            continue;
        };
        let (display_name, exe_path) = if s.is_system_sounds {
            ("System Sounds".to_owned(), None)
        } else {
            let meta = resolve_session_metadata(s.process_id, &s.identifier, &s.display_name);
            (meta.display_name, meta.exe_path)
        };
        out.push(RawSessionRecord {
            process_id: s.process_id,
            display_name,
            exe_path,
            raw_identifier: s.display_name,
            volume: scalar,
            is_muted: muted.as_bool(),
            state: s.state,
            is_system_sounds: s.is_system_sounds,
        });
    }
    Ok(out)
}

/// Coarse-grained ABI 2.2 audio mixer handle target.
pub struct AudioMixerHandle {
    queue: Option<Arc<EventQueue<ShellEvent>>>,
}

static AUDIO_MIXERS: ImmortalRegistry<AudioMixerHandle> = ImmortalRegistry::new();

/// Creates a coarse [`AudioMixerHandle`] registered in [`AUDIO_MIXERS`].
///
/// # Errors
/// Returns [`VnCoreError::LimitExceeded`] if handle slots are exhausted.
pub fn audio_mixer_create(queue: Option<Arc<EventQueue<ShellEvent>>>) -> Result<i64, VnCoreError> {
    AUDIO_MIXERS.insert(AudioMixerHandle { queue })
}

/// Destroys an [`AudioMixerHandle`].
pub fn audio_mixer_destroy(handle: i64) -> bool {
    AUDIO_MIXERS.remove(handle)
}

const fn effective_endpoint_level(scalar: f32, muted: bool) -> f32 {
    if muted { 0.0 } else { scalar }
}

/// Builds a complete [`AudioMixerSnapshot`] for `handle`.
///
/// # Errors
/// Returns `Err((VnCoreError, hresult))` on invalid handle or COM enumeration failure.
pub fn audio_mixer_snapshot(handle: i64) -> Result<AudioMixerSnapshot, (VnCoreError, i32)> {
    let _lease = AUDIO_MIXERS.acquire(handle).ok_or((
        VnCoreError::InvalidArg("invalid audio mixer handle"),
        -2_147_024_809_i32,
    ))?;
    let output = enumerate_devices(0).map_err(|hr| {
        (
            VnCoreError::Failure("enumerate render devices failed".to_owned()),
            hr,
        )
    })?;
    let input = enumerate_devices(1).unwrap_or_default();
    let raw_sessions = collect_raw_session_records().map_err(|hr| {
        (
            VnCoreError::Failure("collect sessions failed".to_owned()),
            hr,
        )
    })?;
    let sessions = build_snapshot_sessions(raw_sessions);
    let master = if let Ok(ep) = volume_endpoint_open() {
        let val = volume_endpoint_get(ep).map_or(0.5, |(s, m)| effective_endpoint_level(s, m));
        let _ = volume_endpoint_close(ep);
        val
    } else {
        0.5
    };
    let capture = capture_volume_get_state().map_or(0.5, |(s, m)| effective_endpoint_level(s, m));
    Ok(AudioMixerSnapshot {
        output,
        input,
        sessions,
        master,
        capture,
    })
}

/// Result of [`audio_mixer_command`].
#[derive(Debug, Clone, Copy, Default)]
pub struct MixerCommandResult {
    /// Volume scalar output (for capture get / session ops).
    pub scalar: f32,
    /// Win32 / COM HRESULT (`0` = `S_OK`).
    pub hresult: i32,
    /// Glyph codepoint output (op `6 = SelectIconGlyph`).
    pub glyph_codepoint: u32,
    /// Mute flag output (`op == 1`).
    pub muted: bool,
}

/// Input command payload for [`audio_mixer_command`].
#[derive(Debug, Clone, Copy)]
pub struct AudioMixerCommand {
    /// Operation code (`0..=6`).
    pub op: u32,
    /// Target process ID for session operations (`0` = system sounds).
    pub process_id: u32,
    /// Volume scalar input (`0.0..=1.0`).
    pub scalar: f32,
    /// Mute flag input (for `op == 6` icon selection).
    pub muted: bool,
}

/// Executes one ABI 2.2 mixer command (`op = 0..=6`) on `handle`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] on unknown handle or command op.
pub fn audio_mixer_command(
    handle: i64,
    cmd: AudioMixerCommand,
) -> Result<MixerCommandResult, VnCoreError> {
    let lease = AUDIO_MIXERS
        .acquire(handle)
        .ok_or(VnCoreError::InvalidArg("invalid audio mixer handle"))?;
    let mut res = MixerCommandResult::default();
    match cmd.op {
        0 => res.hresult = set_session_volume(cmd.process_id, cmd.scalar),
        1 => {
            let (m, hr) = toggle_session_mute(cmd.process_id);
            res.muted = m;
            res.hresult = hr;
        }
        2 => invalidate_session_cache(),
        3 => match capture_volume_get() {
            Ok(v) => res.scalar = v,
            Err(hr) => res.hresult = hr,
        },
        4 => {
            if !cmd.scalar.is_finite() {
                return Err(VnCoreError::InvalidArg("non-finite capture volume"));
            }
            res.hresult = capture_volume_set(cmd.scalar).err().unwrap_or(0);
        }
        5 => capture_volume_invalidate(),
        6 => res.glyph_codepoint = select_icon_glyph(cmd.scalar, cmd.muted),
        _ => return Err(VnCoreError::InvalidArg("unknown mixer command op")),
    }
    if matches!(cmd.op, 0 | 1 | 4)
        && res.hresult >= 0
        && let Some(q) = &lease.queue
    {
        let _ = q.push(ShellEvent::AudioMixerChanged);
    }
    Ok(res)
}

/// Verifies `handle` is live in [`AUDIO_MIXERS`].
#[must_use]
pub fn is_valid_mixer_handle(handle: i64) -> bool {
    AUDIO_MIXERS.acquire(handle).is_some()
}

#[cfg(test)]
mod tests {
    use super::{
        VAR_FILE_INFO_TRANSLATION_W, build_file_description_key_w, effective_endpoint_level,
    };

    #[test]
    fn stack_utf16_version_keys_match_utf16_literals() {
        let expected_trans: Vec<u16> = "\\VarFileInfo\\Translation\0".encode_utf16().collect();
        assert_eq!(VAR_FILE_INFO_TRANSLATION_W.as_slice(), expected_trans);

        let expected_desc: Vec<u16> = "\\StringFileInfo\\040904b0\\FileDescription\0"
            .encode_utf16()
            .collect();
        assert_eq!(
            build_file_description_key_w(0x0409, 0x04B0).as_slice(),
            expected_desc
        );
    }

    #[test]
    fn muted_system_endpoints_report_zero_volume() {
        assert!((effective_endpoint_level(0.75, false) - 0.75).abs() < f32::EPSILON);
        assert!(effective_endpoint_level(0.75, true).abs() < f32::EPSILON);
    }
}
