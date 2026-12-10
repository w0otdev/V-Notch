//! Windows Night Light, theme and system radio integration.

use super::{OwnedRegKey, to_wide_null};
use std::{
    ffi::c_void,
    ptr,
    time::{SystemTime, UNIX_EPOCH},
};
use vnotch_core::{
    VnCoreError,
    display::{NightLightOptions, NightLightPatch, NightLightSettings, NightLightState},
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::{
    Win32::{
        System::{
            Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance},
            Registry::{
                HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_BINARY, REG_DWORD, RegOpenKeyExW,
                RegQueryValueExW, RegSetValueExW,
            },
        },
        UI::WindowsAndMessaging::{
            HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
        },
    },
    core::GUID,
};

const NIGHT_ROOT: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\CloudStore\\Store\\DefaultAccount\\Current";
static NIGHT_WRITE: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
const THEME_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";

pub(super) fn unavailable() -> VnCoreError {
    VnCoreError::Failure("Windows display control unavailable".into())
}

/// Balances only the COM initialization owned by this call.
pub(super) struct ComApartment(bool);
impl ComApartment {
    pub(super) fn new() -> Result<Self, VnCoreError> {
        // SAFETY: Initializes COM on the calling worker; no interfaces cross threads.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self(true))
        } else if hr == windows::Win32::Foundation::RPC_E_CHANGED_MODE {
            Ok(Self(false))
        } else {
            Err(unavailable())
        }
    }
}
impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Exactly balances this guard's successful CoInitializeEx.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn open_key(path: &str, writable: bool) -> Result<OwnedRegKey, VnCoreError> {
    let mut key = ptr::null_mut();
    let path = to_wide_null(path);
    // SAFETY: Valid terminated path and writable HKEY output; ownership passes to RAII guard.
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            path.as_ptr(),
            0,
            KEY_READ | if writable { KEY_SET_VALUE } else { 0 },
            &raw mut key,
        )
    };
    if rc != 0 {
        return Err(unavailable());
    }
    Ok(OwnedRegKey(key))
}
fn read_value(key: &OwnedRegKey, name: &str, expected_type: u32) -> Result<Vec<u8>, VnCoreError> {
    let name = to_wide_null(name);
    let mut data = vec![0u8; 2048];
    let mut size = 2048u32;
    let mut kind = 0;
    // SAFETY: Buffer capacity equals the supplied length; key remains owned and open.
    let rc = unsafe {
        RegQueryValueExW(
            key.0,
            name.as_ptr(),
            ptr::null(),
            &raw mut kind,
            data.as_mut_ptr(),
            &raw mut size,
        )
    };
    if rc != 0 || kind != expected_type || size > 2048 {
        return Err(unavailable());
    }
    data.truncate(usize::try_from(size).map_err(|_| unavailable())?);
    Ok(data)
}
fn write_value(key: &OwnedRegKey, name: &str, kind: u32, data: &[u8]) -> Result<(), VnCoreError> {
    let name = to_wide_null(name);
    let len = u32::try_from(data.len()).map_err(|_| unavailable())?;
    // SAFETY: Valid owned key, terminated name and readable byte slice of length len.
    let rc = unsafe { RegSetValueExW(key.0, name.as_ptr(), 0, kind, data.as_ptr(), len) };
    if rc == 0 { Ok(()) } else { Err(unavailable()) }
}

/// Queries (0) or toggles (1) Night Light, preserving schedule and temperature.
///
/// # Errors
/// Returns an error if the operation is invalid, Night Light is unavailable, or
/// its Windows settings cannot be read, interpreted, or updated.
pub fn night_light(operation: u32) -> Result<bool, VnCoreError> {
    if operation > 1 {
        return Err(VnCoreError::InvalidArg("Night Light operation"));
    }
    let _write = if operation == 1 {
        Some(NIGHT_WRITE.lock())
    } else {
        None
    };
    let (state_path, _) = night_paths()?;
    let key = open_key(&state_path, operation == 1)?;
    // shortcut: CloudStore is undocumented; unrecognized records stay untouched.
    let state = NightLightState::parse(&read_value(&key, "Data", REG_BINARY)?)?;
    if state.usable == Some(false) {
        return Err(unavailable());
    }
    if operation == 0 {
        return Ok(state.enabled);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| unavailable())?;
    let ticks = u64::try_from(now.as_nanos() / 100).map_err(|_| unavailable())?;
    let filetime = ticks
        .checked_add(116_444_736_000_000_000)
        .ok_or_else(unavailable)?;
    let enabled = !state.enabled;
    write_value(
        &key,
        "Data",
        REG_BINARY,
        &state.toggled(now.as_secs(), filetime)?,
    )?;
    Ok(enabled)
}

fn night_paths() -> Result<(String, String), VnCoreError> {
    let mut candidates = Vec::new();
    for suffix in ["", "perdevice"] {
        let state = format!("windows.data.bluelightreduction.bluelightreductionstate{suffix}");
        let settings = format!("windows.data.bluelightreduction.settings{suffix}");
        let state_path = format!("{NIGHT_ROOT}\\default${state}\\{state}");
        let settings_path = format!("{NIGHT_ROOT}\\default${settings}\\{settings}");
        if let Ok(key) = open_key(&state_path, false)
            && let Ok(data) = read_value(&key, "Data", REG_BINARY)
            && let Ok(state) = NightLightState::parse(&data)
        {
            candidates.push((state.modified(), state_path, settings_path));
        }
    }
    candidates
        .into_iter()
        .max_by_key(|candidate| candidate.0)
        .map(|(_, state, settings)| (state, settings))
        .ok_or_else(unavailable)
}

/// Gets all in-menu Night Light settings from the active Windows settings family.
///
/// # Errors
/// Returns an error if the Night Light registry data cannot be read or interpreted.
pub fn night_light_options() -> Result<NightLightOptions, VnCoreError> {
    let (state_path, settings_path) = night_paths()?;
    let state_key = open_key(&state_path, false)?;
    let state = NightLightState::parse(&read_value(&state_key, "Data", REG_BINARY)?)?;
    let settings_key = open_key(&settings_path, false)?;
    let settings = NightLightSettings::parse(&read_value(&settings_key, "Data", REG_BINARY)?)?;
    settings.options(if state.usable == Some(false) {
        None
    } else {
        Some(state.enabled)
    })
}

/// Applies a sparse settings edit without changing the user's other options.
///
/// # Errors
/// Returns an error if the patch is invalid or the Night Light settings cannot
/// be read, interpreted, or updated.
pub fn set_night_light_options(patch: &NightLightPatch) -> Result<NightLightOptions, VnCoreError> {
    let _write = NIGHT_WRITE.lock();
    let (state_path, settings_path) = night_paths()?;
    let state_key = open_key(&state_path, false)?;
    let state = NightLightState::parse(&read_value(&state_key, "Data", REG_BINARY)?)?;
    let key = open_key(&settings_path, true)?;
    let mut settings = NightLightSettings::parse(&read_value(&key, "Data", REG_BINARY)?)?;
    settings.apply(patch)?;
    let preview = patch.strength.is_some() && state.enabled && state.usable != Some(false);
    if patch.strength.is_some() {
        settings.set_preview(preview);
    }
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|time| time.as_secs())
            .map_err(|_| unavailable())
    };
    write_value(&key, "Data", REG_BINARY, &settings.encode(now()?)?)?;
    if preview {
        std::thread::sleep(std::time::Duration::from_millis(50));
        // Reread after the preview so a simultaneous Windows Settings edit is retained.
        settings = NightLightSettings::parse(&read_value(&key, "Data", REG_BINARY)?)?;
        if Some(settings.options(None)?.strength) == patch.strength {
            settings.set_preview(false);
            write_value(&key, "Data", REG_BINARY, &settings.encode(now()?)?)?;
        }
    }
    settings.options(if state.usable == Some(false) {
        None
    } else {
        Some(state.enabled)
    })
}

/// Queries (0), sets dark (1), or sets light (2), for both applications and Windows shell.
///
/// # Errors
/// Returns an error if the operation is invalid or the theme registry values
/// cannot be read, interpreted, or written.
pub fn theme(operation: u32) -> Result<bool, VnCoreError> {
    if operation > 2 {
        return Err(VnCoreError::InvalidArg("theme operation"));
    }
    let key = open_key(THEME_KEY, operation != 0)?;
    if operation == 0 {
        let bytes = read_value(&key, "AppsUseLightTheme", REG_DWORD)?;
        let value = u32::from_le_bytes(bytes.try_into().map_err(|_| unavailable())?);
        return Ok(value != 0);
    }
    let light = operation == 2;
    let data = u32::from(light).to_le_bytes();
    write_value(&key, "AppsUseLightTheme", REG_DWORD, &data)?;
    write_value(&key, "SystemUsesLightTheme", REG_DWORD, &data)?;
    let section = to_wide_null("ImmersiveColorSet");
    let mut result = 0;
    // SAFETY: Broadcast uses a stable terminated string through this bounded synchronous call.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            section.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            1000,
            &raw mut result,
        );
    }
    Ok(light)
}

#[repr(C)]
struct RadioVtable {
    unknown: [usize; 3],
    supported: usize,
    instances: usize,
    get: unsafe extern "system" fn(*mut c_void, *mut i32, *mut i32, *mut i32) -> i32,
    set: unsafe extern "system" fn(*mut c_void, i32) -> i32,
}
struct RadioManager(*mut c_void);
impl RadioManager {
    fn connect() -> Result<Self, VnCoreError> {
        let class = GUID::from_u128(0x581333f6_28db_41be_bc7a_ff201f12f3f6);
        let iid = GUID::from_u128(0xdb3afbfb_08e6_46c6_aa70_bf9a34c30ab7);
        let mut raw = ptr::null_mut();
        // SAFETY: CLSID/IID identify the OS radio service; output receives one owned interface reference.
        let hr = unsafe {
            CoCreateInstance(
                &raw const class,
                ptr::null_mut(),
                CLSCTX_LOCAL_SERVER,
                &raw const iid,
                &raw mut raw,
            )
        };
        if hr < 0 || raw.is_null() {
            return Err(unavailable());
        }
        Ok(Self(raw))
    }
}
impl Drop for RadioManager {
    fn drop(&mut self) {
        use windows_core::Interface;
        // SAFETY: Owned COM interface begins with IUnknown; wrapping it releases its reference on drop.
        unsafe {
            drop(windows_core::IUnknown::from_raw(self.0));
        }
    }
}

/// Queries (0), disables (1), or enables (2) airplane mode via `RMsvc`.
///
/// # Errors
/// Returns an error if the operation is invalid, COM initialization fails,
/// or the Windows radio service cannot query or update airplane mode.
pub fn airplane_mode(operation: u32) -> Result<bool, VnCoreError> {
    if operation > 2 {
        return Err(VnCoreError::InvalidArg("airplane operation"));
    }
    let _com = ComApartment::new()?;
    let manager = RadioManager::connect()?;
    // SAFETY: RMsvc returned the requested interface with this known vtable layout.
    let vtable = unsafe { &**manager.0.cast::<*const RadioVtable>() };
    // shortcut: RMsvc's interface is undocumented; failure returns control to Windows Settings.
    if operation != 0 {
        // SAFETY: Live interface, valid bool-as-int; system radio on is the inverse of airplane mode.
        if unsafe { (vtable.set)(manager.0, i32::from(operation == 1)) } < 0 {
            return Err(unavailable());
        }
        return Ok(operation == 2);
    }
    let (mut radio, mut hardware, mut reason) = (0, 0, 0);
    // SAFETY: Live interface and three initialized, writable integer outputs.
    if unsafe {
        (vtable.get)(
            manager.0,
            &raw mut radio,
            &raw mut hardware,
            &raw mut reason,
        )
    } < 0
    {
        return Err(unavailable());
    }
    Ok(radio == 0)
}
