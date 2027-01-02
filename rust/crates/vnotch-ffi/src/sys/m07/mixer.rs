//! `CoreAudio` device enumeration, `IPolicyConfig` default endpoint switching,
//! `IMMNotificationClient` source, and render/capture `IAudioEndpointVolume` controls.

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32};

use parking_lot::Mutex;
use vnotch_core::VnCoreError;
use vnotch_core::audio::AudioDeviceInfo;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IMMDevice, IMMDeviceCollection, IMMDeviceEnumerator,
    IMMNotificationClient, MMDeviceEnumerator, eCapture, eCommunications, eConsole, eMultimedia,
    eRender,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::core::{GUID, PWSTR};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::events::{EventQueue, ShellEvent};
use crate::handles::ImmortalRegistry;

use super::ComMtaGuard;

const CAPTURE_CACHE_LIFETIME_MS: u64 = 3_000;
static CLSID_POLICY_CONFIG_CLIENT: GUID =
    GUID::from_u128(0x870A_F99C_171D_4F9E_AF0D_E63D_F40C_2BC9);
static IID_POLICY_CONFIG: GUID = GUID::from_u128(0xF867_9F50_850A_41CF_9C72_430F_2902_90C8);

/// Legacy endpoint notification callback (`fn(context)`).
pub type LegacyEndpointCallback = unsafe extern "system" fn(i64);

#[repr(C)]
struct PolicyConfigVtbl {
    query_interface: *const c_void,
    add_ref: *const c_void,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_mix_format: *const c_void,
    get_device_format: *const c_void,
    reset_device_format: *const c_void,
    set_device_format: *const c_void,
    get_processing_period: *const c_void,
    set_processing_period: *const c_void,
    get_share_mode: *const c_void,
    set_share_mode: *const c_void,
    get_property_value: *const c_void,
    set_property_value: *const c_void,
    set_default_endpoint: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32,
    set_endpoint_visibility: *const c_void,
}

#[repr(C)]
struct RawPolicyConfig {
    vtbl: *const PolicyConfigVtbl,
}

struct OwnedComVtblPtr(*mut RawPolicyConfig);

impl Drop for OwnedComVtblPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Non-null COM interface pointer released once via `IUnknown::Release`.
            unsafe {
                let release = (*(*self.0).vtbl).release;
                let _ = release(self.0.cast());
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

struct CoStrGuard(PWSTR);

impl Drop for CoStrGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: COM-allocated `PWSTR` freed via `CoTaskMemFree`.
            unsafe {
                CoTaskMemFree(Some(self.0.0.cast()));
            }
            self.0 = PWSTR::null();
        }
    }
}

fn read_device_id(device: &IMMDevice) -> String {
    // SAFETY: Valid COM pointer `IMMDevice::GetId`.
    let Ok(pwstr) = (unsafe { device.GetId() }) else {
        return String::new();
    };
    let guard = CoStrGuard(pwstr);
    // SAFETY: NUL-terminated UTF-16 buffer owned until `guard` drops.
    unsafe { guard.0.to_string().unwrap_or_default() }
}

fn read_friendly_name(device: &IMMDevice) -> String {
    // SAFETY: Standard read-only CoreAudio `OpenPropertyStore`.
    let Ok(store) = (unsafe { device.OpenPropertyStore(STGM_READ) }) else {
        return String::new();
    };
    // SAFETY: `GetValue` initializes an owned `PROPVARIANT`; cleared before return.
    let Ok(mut prop) = (unsafe { store.GetValue(&PKEY_Device_FriendlyName) }) else {
        return String::new();
    };
    // SAFETY: Reading union discriminant `vt` initialized by `IPropertyStore::GetValue`.
    let out = if unsafe { prop.Anonymous.Anonymous.vt } == VT_LPWSTR {
        // SAFETY: `vt == VT_LPWSTR` validates `pwszVal` string pointer inside union.
        let p = unsafe { prop.Anonymous.Anonymous.Anonymous.pwszVal };
        if p.is_null() {
            String::new()
        } else {
            // SAFETY: Non-null NUL-terminated UTF-16 pointer owned by `prop`.
            unsafe { p.to_string().unwrap_or_default() }
        }
    } else {
        String::new()
    };
    // SAFETY: Cleans up `PROPVARIANT` allocated by `IPropertyStore::GetValue`.
    unsafe {
        let _ = PropVariantClear(&raw mut prop);
    }
    out
}

/// Enumerates active `CoreAudio` endpoints (`0 = render`, `1 = capture`).
///
/// # Errors
/// Returns `Err(hresult)` if COM enumeration fails.
pub fn enumerate_devices(flow: i32) -> Result<Vec<AudioDeviceInfo>, i32> {
    let data_flow = match flow {
        0 => eRender,
        1 => eCapture,
        _ => return Err(-2_147_024_809_i32),
    };
    let _com = ComMtaGuard::enter();
    // SAFETY: `MMDeviceEnumerator` COM activation under MTA scope.
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|e| e.code().0)?;
    // SAFETY: Valid enumerator querying default endpoint ID.
    let default_id = unsafe { enumerator.GetDefaultAudioEndpoint(data_flow, eMultimedia) }
        .ok()
        .map_or_else(String::new, |d| read_device_id(&d));
    // SAFETY: Enumerates active endpoints matching `data_flow`.
    let collection: IMMDeviceCollection =
        unsafe { enumerator.EnumAudioEndpoints(data_flow, DEVICE_STATE_ACTIVE) }
            .map_err(|e| e.code().0)?;
    // SAFETY: `GetCount` on live `IMMDeviceCollection`.
    let count = unsafe { collection.GetCount() }.map_err(|e| e.code().0)?;
    let mut out = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
    for i in 0..count {
        // SAFETY: Valid collection index `< count`.
        let Ok(dev) = (unsafe { collection.Item(i) }) else {
            continue;
        };
        let id = read_device_id(&dev);
        if id.is_empty() {
            continue;
        }
        let friendly_name = read_friendly_name(&dev);
        let is_default = !default_id.is_empty() && id == default_id;
        out.push(AudioDeviceInfo {
            id,
            friendly_name,
            is_default,
        });
    }
    Ok(out)
}

pub(crate) fn build_endpoint_id_z(device_id_utf16: &[u16]) -> Option<Vec<u16>> {
    if device_id_utf16.is_empty() || device_id_utf16.len() >= 512 {
        return None;
    }
    let mut wide_z = Vec::with_capacity(device_id_utf16.len() + 1);
    wide_z.extend_from_slice(device_id_utf16);
    wide_z.push(0);
    Some(wide_z)
}

/// Switches the default audio endpoint for Console, Multimedia, and Communications roles via `IPolicyConfig`.
///
/// Returns `(console_hr, multimedia_hr, communications_hr)`.
#[must_use]
pub fn set_default_endpoint(device_id_utf16: &[u16]) -> (i32, i32, i32) {
    let Some(wide_z) = build_endpoint_id_z(device_id_utf16) else {
        return (-2_147_024_809_i32, -2_147_024_809_i32, -2_147_024_809_i32);
    };
    let _com = ComMtaGuard::enter();
    let mut raw: *mut c_void = std::ptr::null_mut();
    // SAFETY: `CoCreateInstance` with exact COM CLSID/IID for `IPolicyConfig`; released by `OwnedComVtblPtr`.
    let hr = unsafe {
        windows_sys::Win32::System::Com::CoCreateInstance(
            (&raw const CLSID_POLICY_CONFIG_CLIENT).cast(),
            std::ptr::null_mut(),
            23, // CLSCTX_ALL
            (&raw const IID_POLICY_CONFIG).cast(),
            &raw mut raw,
        )
    };
    if hr < 0 || raw.is_null() {
        return (hr, hr, hr);
    }
    let owned = OwnedComVtblPtr(raw.cast());
    // SAFETY: `PolicyConfigVtbl` slot 13 matches `IPolicyConfig::SetDefaultEndpoint(PCWSTR, ERole)`.
    unsafe {
        let f = (*(*owned.0).vtbl).set_default_endpoint;
        let c = f(owned.0.cast(), wide_z.as_ptr(), eConsole.0);
        let m = f(owned.0.cast(), wide_z.as_ptr(), eMultimedia.0);
        let cm = f(owned.0.cast(), wide_z.as_ptr(), eCommunications.0);
        (c, m, cm)
    }
}

#[derive(Clone)]
struct SendEndpointVolume(IAudioEndpointVolume);
// SAFETY: CoreAudio MTA COM `IAudioEndpointVolume` proxy is safe when synchronized across MTA threads.
unsafe impl Send for SendEndpointVolume {}
// SAFETY: Shared access invokes COM MTA apartment-marshaled interface methods safely.
unsafe impl Sync for SendEndpointVolume {}

struct CaptureCache {
    volume: Option<SendEndpointVolume>,
    tick: u64,
}

static CAPTURE_CACHE: Mutex<CaptureCache> = Mutex::new(CaptureCache {
    volume: None,
    tick: 0,
});

fn acquire_capture_volume() -> Result<(SendEndpointVolume, u64), i32> {
    // SAFETY: `GetTickCount64` has no preconditions.
    let now = unsafe { GetTickCount64() };
    {
        let cache = CAPTURE_CACHE.lock();
        if now.saturating_sub(cache.tick) < CAPTURE_CACHE_LIFETIME_MS
            && let Some(ref v) = cache.volume
        {
            return Ok((v.clone(), cache.tick));
        }
    }
    let _com = ComMtaGuard::enter();
    let wrapped = SendEndpointVolume(default_capture_volume()?);
    let mut cache = CAPTURE_CACHE.lock();
    cache.tick = now;
    cache.volume = Some(wrapped.clone());
    Ok((wrapped, now))
}

fn default_capture_volume() -> Result<IAudioEndpointVolume, i32> {
    // SAFETY: Standard CoreAudio capture endpoint activation outside cache lock.
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|e| e.code().0)?;
    // SAFETY: Active default capture multimedia endpoint lookup.
    let dev: IMMDevice = unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, eMultimedia) }
        .map_err(|e| e.code().0)?;
    // SAFETY: `IAudioEndpointVolume` activation on live `IMMDevice`.
    unsafe { dev.Activate(CLSCTX_ALL, None) }.map_err(|e| e.code().0)
}

/// Toggles mute on the current default microphone without changing its gain.
///
/// # Errors
/// Returns the capture endpoint's failure code.
pub fn capture_volume_toggle_mute() -> Result<(), i32> {
    static TOGGLE: Mutex<()> = Mutex::new(());
    let _lock = TOGGLE.lock();
    let _com = ComMtaGuard::enter();
    let volume = default_capture_volume()?;
    // SAFETY: Both calls use the same live capture endpoint within this COM apartment.
    unsafe {
        let muted = volume.GetMute().map_err(|e| e.code().0)?.as_bool();
        volume
            .SetMute(!muted, std::ptr::null())
            .map_err(|e| e.code().0)?;
    }
    capture_volume_invalidate();
    Ok(())
}

fn invalidate_capture_volume_if_tick(used_tick: u64) {
    let mut cache = CAPTURE_CACHE.lock();
    if cache.tick == used_tick {
        cache.volume = None;
    }
}

/// Gets `(scalar, is_muted)` of the default capture endpoint.
///
/// # Errors
/// Returns `Err(hresult)` on `CoreAudio` failure.
pub fn capture_volume_get_state() -> Result<(f32, bool), i32> {
    let (vol, tick) = acquire_capture_volume()?;
    // SAFETY: Valid COM `IAudioEndpointVolume` calls outside `CAPTURE_CACHE` lock.
    let scalar = match unsafe { vol.0.GetMasterVolumeLevelScalar() } {
        Ok(s) => s,
        Err(e) => {
            invalidate_capture_volume_if_tick(tick);
            return Err(e.code().0);
        }
    };
    // SAFETY: Valid COM `GetMute` call on live `IAudioEndpointVolume`.
    let muted = match unsafe { vol.0.GetMute() } {
        Ok(m) => m.as_bool(),
        Err(e) => {
            invalidate_capture_volume_if_tick(tick);
            return Err(e.code().0);
        }
    };
    Ok((scalar, muted))
}

/// Gets the master scalar volume (`0.0..=1.0`) of the default capture endpoint.
///
/// # Errors
/// Returns `Err(hresult)` on `CoreAudio` failure.
pub fn capture_volume_get() -> Result<f32, i32> {
    let (vol, tick) = acquire_capture_volume()?;
    // SAFETY: Valid COM `IAudioEndpointVolume` call outside `CAPTURE_CACHE` lock.
    match unsafe { vol.0.GetMasterVolumeLevelScalar() } {
        Ok(s) => Ok(s),
        Err(e) => {
            invalidate_capture_volume_if_tick(tick);
            Err(e.code().0)
        }
    }
}

/// Sets the master scalar volume (`0.0..=1.0`) of the default capture endpoint,
/// auto-unmuting when `scalar > 0.001`.
///
/// # Errors
/// Returns `Err(hresult)` on `CoreAudio` failure.
pub fn capture_volume_set(scalar: f32) -> Result<(), i32> {
    let (vol, tick) = acquire_capture_volume()?;
    let clamped = scalar.clamp(0.0, 1.0);
    // SAFETY: Valid COM `SetMasterVolumeLevelScalar` call outside `CAPTURE_CACHE` lock.
    if let Err(e) = unsafe { vol.0.SetMasterVolumeLevelScalar(clamped, std::ptr::null()) } {
        invalidate_capture_volume_if_tick(tick);
        return Err(e.code().0);
    }
    if clamped > 0.001 {
        // SAFETY: Auto-unmute capture endpoint on positive slider write if currently muted.
        if unsafe { vol.0.GetMute() }.is_ok_and(windows::core::BOOL::as_bool) {
            // SAFETY: Valid COM `SetMute` call outside `CAPTURE_CACHE` lock.
            let _ = unsafe { vol.0.SetMute(false, std::ptr::null()) };
        }
    }
    Ok(())
}

/// Sets mute state on the default capture endpoint.
///
/// # Errors
/// Returns `Err(hresult)` on `CoreAudio` failure.
pub fn capture_volume_set_mute(muted: bool) -> Result<(), i32> {
    let (vol, tick) = acquire_capture_volume()?;
    // SAFETY: Valid COM `SetMute` call outside `CAPTURE_CACHE` lock.
    match unsafe { vol.0.SetMute(muted, std::ptr::null()) } {
        Ok(()) => Ok(()),
        Err(e) => {
            invalidate_capture_volume_if_tick(tick);
            Err(e.code().0)
        }
    }
}

/// Clears the cached default capture `IAudioEndpointVolume` pointer.
pub fn capture_volume_invalidate() {
    let mut cache = CAPTURE_CACHE.lock();
    cache.volume = None;
    cache.tick = 0;
}

/// Active default render `IAudioEndpointVolume` handle target.
pub struct VolumeEndpoint {
    volume: SendEndpointVolume,
}

static VOLUME_ENDPOINTS: ImmortalRegistry<VolumeEndpoint> = ImmortalRegistry::new();

/// Opens the default render endpoint `IAudioEndpointVolume` in [`VOLUME_ENDPOINTS`].
///
/// # Errors
/// Returns `Err((VnCoreError, hresult))` on COM failure.
pub fn volume_endpoint_open() -> Result<i64, (VnCoreError, i32)> {
    let _com = ComMtaGuard::enter();
    // SAFETY: Standard CoreAudio `MMDeviceEnumerator` + default render endpoint activation.
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(|e| {
            (
                VnCoreError::Failure("MMDeviceEnumerator failed".to_owned()),
                e.code().0,
            )
        })?;
    // SAFETY: Default render multimedia endpoint lookup.
    let dev: IMMDevice = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) }
        .map_err(|e| {
            (
                VnCoreError::Failure("GetDefaultAudioEndpoint failed".to_owned()),
                e.code().0,
            )
        })?;
    // SAFETY: `IAudioEndpointVolume` activation.
    let vol: IAudioEndpointVolume = unsafe { dev.Activate(CLSCTX_ALL, None) }.map_err(|e| {
        (
            VnCoreError::Failure("IAudioEndpointVolume activate failed".to_owned()),
            e.code().0,
        )
    })?;
    let id = VOLUME_ENDPOINTS
        .insert(VolumeEndpoint {
            volume: SendEndpointVolume(vol),
        })
        .map_err(|e| (e, -2_147_024_882_i32))?;
    Ok(id)
}

/// Reads scalar volume + mute state from `VOLUME_ENDPOINTS`.
///
/// # Errors
/// Returns `Err((VnCoreError, hresult))` on invalid handle or COM failure.
pub fn volume_endpoint_get(handle: i64) -> Result<(f32, bool), (VnCoreError, i32)> {
    let lease = VOLUME_ENDPOINTS.acquire(handle).ok_or((
        VnCoreError::InvalidArg("invalid volume endpoint handle"),
        -2_147_024_809_i32,
    ))?;
    let _com = ComMtaGuard::enter();
    // SAFETY: Valid COM calls on `IAudioEndpointVolume`.
    let scalar = unsafe { lease.volume.0.GetMasterVolumeLevelScalar() }.map_err(|e| {
        (
            VnCoreError::Failure("GetMasterVolumeLevelScalar failed".to_owned()),
            e.code().0,
        )
    })?;
    // SAFETY: Valid COM call on `IAudioEndpointVolume`.
    let muted = unsafe { lease.volume.0.GetMute() }.map_err(|e| {
        (
            VnCoreError::Failure("GetMute failed".to_owned()),
            e.code().0,
        )
    })?;
    Ok((scalar, muted.as_bool()))
}

/// Sets scalar volume (`0.0..=1.0`) on `VOLUME_ENDPOINTS`.
///
/// # Errors
/// Returns `Err((VnCoreError, hresult))` on invalid handle or COM failure.
pub fn volume_endpoint_set_volume(handle: i64, scalar: f32) -> Result<(), (VnCoreError, i32)> {
    let lease = VOLUME_ENDPOINTS.acquire(handle).ok_or((
        VnCoreError::InvalidArg("invalid volume endpoint handle"),
        -2_147_024_809_i32,
    ))?;
    let _com = ComMtaGuard::enter();
    // SAFETY: Valid COM call on `IAudioEndpointVolume`.
    unsafe {
        lease
            .volume
            .0
            .SetMasterVolumeLevelScalar(scalar.clamp(0.0, 1.0), std::ptr::null())
    }
    .map_err(|e| {
        (
            VnCoreError::Failure("SetMasterVolumeLevelScalar failed".to_owned()),
            e.code().0,
        )
    })
}

/// Sets mute state on `VOLUME_ENDPOINTS`.
///
/// # Errors
/// Returns `Err((VnCoreError, hresult))` on invalid handle or COM failure.
pub fn volume_endpoint_set_mute(handle: i64, muted: bool) -> Result<(), (VnCoreError, i32)> {
    let lease = VOLUME_ENDPOINTS.acquire(handle).ok_or((
        VnCoreError::InvalidArg("invalid volume endpoint handle"),
        -2_147_024_809_i32,
    ))?;
    let _com = ComMtaGuard::enter();
    // SAFETY: Valid COM call on `IAudioEndpointVolume`.
    unsafe { lease.volume.0.SetMute(muted, std::ptr::null()) }.map_err(|e| {
        (
            VnCoreError::Failure("SetMute failed".to_owned()),
            e.code().0,
        )
    })
}

/// Closes a [`VolumeEndpoint`] handle.
pub fn volume_endpoint_close(handle: i64) -> bool {
    VOLUME_ENDPOINTS.remove(handle)
}

mod com_sink {
    #![allow(
        clippy::inline_always,
        clippy::ref_as_ptr,
        reason = "Generated by windows::core::implement COM vtable macro"
    )]

    use std::cell::Cell;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    use parking_lot::{Condvar, Mutex};
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::{
        DEVICE_STATE, EDataFlow, ERole, IMMNotificationClient, IMMNotificationClient_Impl,
        eCapture, eMultimedia, eRender,
    };
    use windows::core::{PCWSTR, implement};

    use super::LegacyEndpointCallback;
    use crate::events::{EventQueue, ShellEvent};

    thread_local! {
        static IN_ENDPOINT_SINK_CB: Cell<u32> = const { Cell::new(0) };
    }

    struct SinkCallbackGuard<'a>(&'a EndpointNotificationSink);

    impl Drop for SinkCallbackGuard<'_> {
        fn drop(&mut self) {
            IN_ENDPOINT_SINK_CB.with(|d| d.set(d.get().saturating_sub(1)));
            if self.0.in_flight.fetch_sub(1, Ordering::AcqRel) == 1 {
                let _g = self.0.drain_lock.lock();
                self.0.drain_cv.notify_all();
            }
        }
    }

    #[implement(IMMNotificationClient)]
    pub(super) struct EndpointNotificationSink {
        pub(super) disconnected: AtomicBool,
        pub(super) all_endpoints: bool,
        pub(super) in_flight: AtomicU32,
        pub(super) drain_lock: Mutex<()>,
        pub(super) drain_cv: Condvar,
        pub(super) legacy: Mutex<Option<(LegacyEndpointCallback, i64)>>,
        pub(super) queue: Option<Arc<EventQueue<ShellEvent>>>,
    }

    impl EndpointNotificationSink {
        fn dispatch(&self, relevant: bool, flow_tag: i32) {
            if !relevant || self.disconnected.load(Ordering::Acquire) {
                return;
            }
            if let Some(q) = &self.queue {
                let _ = q.push(ShellEvent::AudioVolumeEndpointsChanged { flow: flow_tag });
            }
            let cb_opt = *self.legacy.lock();
            if let Some((cb, ctx)) = cb_opt {
                self.in_flight.fetch_add(1, Ordering::AcqRel);
                IN_ENDPOINT_SINK_CB.with(|d| d.set(d.get().saturating_add(1)));
                let _guard = SinkCallbackGuard(self);
                if !self.disconnected.load(Ordering::Acquire) {
                    // SAFETY: Legacy callback invoked outside `legacy` lock.
                    unsafe {
                        cb(ctx);
                    }
                }
            }
        }

        pub(super) fn disconnect(&self) {
            self.disconnected.store(true, Ordering::Release);
            *self.legacy.lock() = None;
            if IN_ENDPOINT_SINK_CB.with(|d| d.get() > 0) {
                return;
            }
            let deadline = Instant::now() + Duration::from_millis(500);
            let mut guard = self.drain_lock.lock();
            while self.in_flight.load(Ordering::Acquire) > 0 {
                let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                if self.drain_cv.wait_for(&mut guard, rem).timed_out() {
                    break;
                }
            }
        }
    }

    impl IMMNotificationClient_Impl for EndpointNotificationSink_Impl {
        fn OnDeviceStateChanged(
            &self,
            _id: &PCWSTR,
            _state: DEVICE_STATE,
        ) -> windows::core::Result<()> {
            self.dispatch(self.all_endpoints, 2);
            Ok(())
        }

        fn OnDeviceAdded(&self, _id: &PCWSTR) -> windows::core::Result<()> {
            self.dispatch(self.all_endpoints, 2);
            Ok(())
        }

        fn OnDeviceRemoved(&self, _id: &PCWSTR) -> windows::core::Result<()> {
            self.dispatch(self.all_endpoints, 2);
            Ok(())
        }

        fn OnDefaultDeviceChanged(
            &self,
            flow: EDataFlow,
            role: ERole,
            _id: &PCWSTR,
        ) -> windows::core::Result<()> {
            let relevant = self.all_endpoints || (flow == eRender && role == eMultimedia);
            let tag = i32::from(flow == eCapture);
            self.dispatch(relevant, tag);
            Ok(())
        }

        fn OnPropertyValueChanged(
            &self,
            _id: &PCWSTR,
            _key: &PROPERTYKEY,
        ) -> windows::core::Result<()> {
            Ok(())
        }
    }
}

use com_sink::{EndpointNotificationSink, EndpointNotificationSink_Impl};

struct SendEnumerator(IMMDeviceEnumerator);
// SAFETY: `CoreAudio` MTA COM `IMMDeviceEnumerator` is safe to synchronize across threads.
unsafe impl Send for SendEnumerator {}
struct SendClient(IMMNotificationClient);
// SAFETY: `EndpointNotificationSink` is `Send + Sync` so its COM interface wrapper is `Send`.
unsafe impl Send for SendClient {}

/// Active `CoreAudio` notification registration handle (used by both `vn_volume_create` and `vn_volume_source_create`).
pub struct VolumeSource {
    enumerator: SendEnumerator,
    client: SendClient,
    sink_ref: *const EndpointNotificationSink_Impl,
    endpoint: Mutex<EndpointCache>,
}

// SAFETY: `sink_ref` points to the ref-counted COM object owned by `client` until `Drop` / `Unregister`.
unsafe impl Send for VolumeSource {}
// SAFETY: Shared access synchronizes through internal atomics / `Mutex` / COM MTA proxies.
unsafe impl Sync for VolumeSource {}

static VOLUME_SOURCES: ImmortalRegistry<VolumeSource> = ImmortalRegistry::new();

/// Creates a `CoreAudio` endpoint notification source registered in [`VOLUME_SOURCES`].
///
/// # Errors
/// Returns `Err((VnCoreError, hresult))` on COM instantiation or registration failure.
pub fn volume_source_create(
    all_endpoints: bool,
    queue: Option<Arc<EventQueue<ShellEvent>>>,
    legacy: Option<(LegacyEndpointCallback, i64)>,
) -> Result<i64, (VnCoreError, i32)> {
    let _com = ComMtaGuard::enter();
    // SAFETY: `MMDeviceEnumerator` COM instantiation under MTA scope.
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(|e| {
            (
                VnCoreError::Failure("MMDeviceEnumerator failed".to_owned()),
                e.code().0,
            )
        })?;
    let sink = EndpointNotificationSink {
        disconnected: AtomicBool::new(false),
        all_endpoints,
        in_flight: AtomicU32::new(0),
        drain_lock: Mutex::new(()),
        drain_cv: parking_lot::Condvar::new(),
        legacy: Mutex::new(legacy),
        queue,
    };
    let boxed: windows::core::ComObject<EndpointNotificationSink> = sink.into();
    let sink_ptr: *const EndpointNotificationSink_Impl = &raw const *boxed;
    let client: IMMNotificationClient = boxed.to_interface();
    // SAFETY: Registers valid `IMMNotificationClient` COM pointer.
    unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }.map_err(|e| {
        (
            VnCoreError::Failure("RegisterEndpointNotificationCallback failed".to_owned()),
            e.code().0,
        )
    })?;
    let id = VOLUME_SOURCES
        .insert(VolumeSource {
            enumerator: SendEnumerator(enumerator),
            client: SendClient(client),
            sink_ref: sink_ptr,
            endpoint: Mutex::default(),
        })
        .map_err(|e| (e, -2_147_024_882_i32))?;
    Ok(id)
}

#[derive(Default)]
struct EndpointCache {
    closed: bool,
    handle: Option<i64>,
}

impl Drop for EndpointCache {
    fn drop(&mut self) {
        if let Some(ep) = self.handle.take() {
            let _ = volume_endpoint_close(ep);
        }
    }
}

fn acquire_cached_endpoint(source: &VolumeSource) -> Result<i64, (VnCoreError, i32)> {
    {
        let cache = source.endpoint.lock();
        if cache.closed {
            return Err((
                VnCoreError::InvalidArg("closed volume source"),
                -2_147_024_809,
            ));
        }
        if let Some(ep) = cache.handle {
            return Ok(ep);
        }
    }
    publish_endpoint(&source.endpoint, volume_endpoint_open()?, |ep| {
        let _ = volume_endpoint_close(ep);
    })
}

fn publish_endpoint(
    cache: &Mutex<EndpointCache>,
    opened: i64,
    close: impl FnOnce(i64),
) -> Result<i64, (VnCoreError, i32)> {
    let mut guard = cache.lock();
    if !guard.closed && guard.handle.is_none() {
        guard.handle = Some(opened);
        return Ok(opened);
    }
    let existing = guard.handle;
    drop(guard);
    close(opened);
    existing.ok_or((
        VnCoreError::InvalidArg("closed volume source"),
        -2_147_024_809,
    ))
}

fn clear_cached_endpoint_if_matches(source: &VolumeSource, ep: i64) {
    let mut guard = source.endpoint.lock();
    if guard.handle == Some(ep) {
        guard.handle = None;
        drop(guard);
        let _ = volume_endpoint_close(ep);
    }
}

/// Gets `(scalar, is_muted)` for the default render endpoint cached under `VolumeSource`.
///
/// # Errors
/// Returns `Err((VnCoreError, hresult))` on invalid handle or COM error.
pub fn volume_source_get_state(handle: i64) -> Result<(f32, bool), (VnCoreError, i32)> {
    let lease = VOLUME_SOURCES.acquire(handle).ok_or((
        VnCoreError::InvalidArg("invalid volume handle"),
        -2_147_024_809_i32,
    ))?;
    let ep = acquire_cached_endpoint(&lease)?;
    let res = volume_endpoint_get(ep);
    if res.is_err() {
        clear_cached_endpoint_if_matches(&lease, ep);
    }
    res
}

/// Sets `(scalar, is_muted)` on the default render endpoint cached under `VolumeSource`.
///
/// # Errors
/// Returns `Err((VnCoreError, hresult))` on invalid handle or COM error.
pub fn volume_source_set_state(
    handle: i64,
    scalar: f32,
    muted: bool,
) -> Result<(), (VnCoreError, i32)> {
    let lease = VOLUME_SOURCES.acquire(handle).ok_or((
        VnCoreError::InvalidArg("invalid volume handle"),
        -2_147_024_809_i32,
    ))?;
    let ep = acquire_cached_endpoint(&lease)?;
    if let Err(e) = volume_endpoint_set_volume(ep, scalar) {
        clear_cached_endpoint_if_matches(&lease, ep);
        return Err(e);
    }
    if let Err(e) = volume_endpoint_set_mute(ep, muted) {
        clear_cached_endpoint_if_matches(&lease, ep);
        return Err(e);
    }
    Ok(())
}

/// Unregisters COM notification callback cleanly and destroys `handle`.
pub fn volume_source_destroy(handle: i64) -> bool {
    let Some(lease) = VOLUME_SOURCES.acquire(handle) else {
        return false;
    };
    let endpoint = {
        let mut cache = lease.endpoint.lock();
        if cache.closed {
            return false;
        }
        cache.closed = true;
        cache.handle.take()
    };
    if let Some(ep) = endpoint {
        let _ = volume_endpoint_close(ep);
    }
    // SAFETY: `sink_ref` remains live while `lease.client` holds the COM reference.
    unsafe {
        (*lease.sink_ref).disconnect();
        let _ = lease
            .enumerator
            .0
            .UnregisterEndpointNotificationCallback(&lease.client.0);
    }
    VOLUME_SOURCES.remove(handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_wins_over_a_late_endpoint_open() {
        let cache = Mutex::new(EndpointCache::default());
        cache.lock().closed = true;
        let mut discarded = None;
        assert!(publish_endpoint(&cache, 77, |ep| discarded = Some(ep)).is_err());
        assert_eq!(discarded, Some(77));
        assert!(cache.lock().handle.is_none());
    }

    #[test]
    fn build_endpoint_id_z_accepts_511_with_single_nul_and_rejects_512() {
        assert!(build_endpoint_id_z(&[]).is_none());
        let id_511 = [u16::from(b'a'); 511];
        let wide_z = build_endpoint_id_z(&id_511);
        assert!(wide_z.as_ref().is_some_and(|w| w.len() == 512));
        if let Some(w) = wide_z {
            assert_eq!(&w[..511], &id_511[..]);
            assert_eq!(w[511], 0);
        }

        let id_512 = [u16::from(b'a'); 512];
        assert!(build_endpoint_id_z(&id_512).is_none());
        assert_eq!(
            set_default_endpoint(&id_512),
            (-2_147_024_809_i32, -2_147_024_809_i32, -2_147_024_809_i32)
        );
    }
}
