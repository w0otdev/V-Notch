//! Per-monitor DDC/CI brightness with the internal-panel WMI fallback.

use super::{
    display_settings::{ComApartment, unavailable},
    from_wide_z,
};
use serde::{Deserialize, Serialize};
use std::{mem::size_of, ptr};
use vnotch_core::VnCoreError;
use windows::{
    Win32::System::{
        Com::{
            CLSCTX_INPROC_SERVER, CoCreateInstance, CoSetProxyBlanket, EOAC_NONE,
            RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
        },
        Variant::{VARIANT, VT_BOOL},
        Wmi::{
            IWbemClassObject, IWbemLocator, IWbemServices, WBEM_E_NOT_FOUND,
            WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE,
            WbemLocator,
        },
    },
    core::{BSTR, PCWSTR, w},
};
use windows_sys::Win32::{
    Devices::Display::{
        DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
        GetPhysicalMonitorsFromHMONITOR, PHYSICAL_MONITOR, SetMonitorBrightness,
    },
    Graphics::Gdi::{
        DISPLAY_DEVICEW, EnumDisplayDevicesW, GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST,
        MONITORINFOEXW, MonitorFromWindow,
    },
};

/// Serializable target identity; no physical-monitor handles survive a call.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrightnessTarget {
    /// Logical monitor handle, used to reacquire physical handles.
    pub monitor: isize,
    /// Physical output index for this logical monitor.
    pub physical_index: usize,
    /// Matching internal panel instance when using WMI.
    pub wmi_instance: Option<String>,
    /// Current hardware brightness, normalized to percent.
    pub percent: u8,
}

struct PhysicalMonitors(Vec<PHYSICAL_MONITOR>);
impl PhysicalMonitors {
    fn open(monitor: HMONITOR) -> Result<Self, VnCoreError> {
        let mut count = 0;
        // SAFETY: Valid output; invalid/disconnected monitor handles fail without dereferencing caller memory.
        if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &raw mut count) } == 0
            || !(1..=64).contains(&count)
        {
            return Err(unavailable());
        }
        let mut items =
            vec![PHYSICAL_MONITOR::default(); usize::try_from(count).map_err(|_| unavailable())?];
        // SAFETY: Array contains count writable PHYSICAL_MONITOR entries.
        if unsafe { GetPhysicalMonitorsFromHMONITOR(monitor, count, items.as_mut_ptr()) } == 0 {
            return Err(unavailable());
        }
        Ok(Self(items))
    }
}
impl Drop for PhysicalMonitors {
    fn drop(&mut self) {
        // SAFETY: These handles came from the corresponding acquisition and are released exactly once.
        unsafe {
            DestroyPhysicalMonitors(u32::try_from(self.0.len()).unwrap_or(0), self.0.as_ptr());
        }
    }
}
fn bounds(item: &PHYSICAL_MONITOR) -> Option<(u32, u32, u32)> {
    let (mut min, mut current, mut max) = (0, 0, 0);
    // SAFETY: Owned physical handle and three writable integer outputs.
    let ok = unsafe {
        GetMonitorBrightness(
            item.hPhysicalMonitor,
            &raw mut min,
            &raw mut current,
            &raw mut max,
        )
    };
    (ok != 0 && max > min).then_some((min, current, max))
}

/// Locates the brightness controller for the monitor containing the WPF window.
#[must_use]
pub fn query(window: isize) -> Option<BrightnessTarget> {
    // SAFETY: HWND is an opaque OS handle; invalid windows resolve through the documented nearest fallback.
    let monitor = unsafe { MonitorFromWindow(window as _, MONITOR_DEFAULTTONEAREST) };
    if let Ok(items) = PhysicalMonitors::open(monitor) {
        for (index, item) in items.0.iter().enumerate() {
            if let Some((min, current, max)) = bounds(item) {
                let percent = u64::from(current.clamp(min, max) - min) * 100 / u64::from(max - min);
                return Some(BrightnessTarget {
                    monitor: monitor as isize,
                    physical_index: index,
                    wmi_instance: None,
                    percent: u8::try_from(percent).ok()?,
                });
            }
        }
    }
    query_wmi(monitor).ok().flatten()
}

/// Applies hardware brightness to the validated target.
///
/// # Errors
/// Returns an error if the target or percentage is invalid, or Windows cannot
/// access or update the monitor's brightness controller.
pub fn set(target: &BrightnessTarget, percent: u32) -> Result<(), VnCoreError> {
    if target.monitor == 0 || target.physical_index >= 64 || percent > 100 {
        return Err(VnCoreError::InvalidArg("brightness target"));
    }
    if let Some(instance) = &target.wmi_instance {
        if instance.len() > 1024 || !instance.starts_with("DISPLAY\\") {
            return Err(VnCoreError::InvalidArg("WMI display instance"));
        }
        return set_wmi(instance, u8::try_from(percent).map_err(|_| unavailable())?);
    }
    let items = PhysicalMonitors::open(target.monitor as HMONITOR)?;
    let item = items.0.get(target.physical_index).ok_or_else(unavailable)?;
    let (min, _, max) = bounds(item).ok_or_else(unavailable)?;
    let value = u64::from(min) + (u64::from(max - min) * u64::from(percent) + 50) / 100;
    let value = u32::try_from(value).map_err(|_| unavailable())?;
    // SAFETY: Live acquired handle; value is normalized within the hardware-reported bounds.
    if unsafe { SetMonitorBrightness(item.hPhysicalMonitor, value) } != 0 {
        Ok(())
    } else {
        Err(unavailable())
    }
}

fn win_error(error: &windows_core::Error) -> VnCoreError {
    VnCoreError::Failure(error.to_string())
}
fn wmi() -> Result<(ComApartment, IWbemServices), VnCoreError> {
    let com = ComApartment::new()?;
    // SAFETY: COM is initialized; interface references are RAII-owned on this thread.
    let locator: IWbemLocator =
        unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) }
            .map_err(|error| win_error(&error))?;
    // SAFETY: Fixed local WMI namespace; default current-user credentials, no remote access.
    let services = unsafe {
        locator.ConnectServer(
            &BSTR::from("ROOT\\WMI"),
            &BSTR::new(),
            &BSTR::new(),
            &BSTR::new(),
            0x80,
            &BSTR::new(),
            None,
        )
    }
    .map_err(|error| win_error(&error))?;
    // SAFETY: Applies WinNT authentication and impersonation to this local COM proxy only.
    unsafe {
        CoSetProxyBlanket(
            &services,
            10,
            0,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
    }
    .map_err(|error| win_error(&error))?;
    Ok((com, services))
}
fn property(row: &IWbemClassObject, name: PCWSTR) -> Result<VARIANT, VnCoreError> {
    let mut value = VARIANT::default();
    // SAFETY: Live WMI object; VARIANT owns and clears the property's allocated value.
    unsafe { row.Get(name, 0, &raw mut value, None, None) }.map_err(|error| win_error(&error))?;
    Ok(value)
}
fn find_row(
    services: &IWbemServices,
    class: &str,
    matches: impl Fn(&IWbemClassObject) -> bool,
) -> Result<Option<IWbemClassObject>, VnCoreError> {
    // SAFETY: Query classes come from fixed internal strings; forward-only enumeration owns its references.
    let rows = unsafe {
        services.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(format!("SELECT * FROM {class}")),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )
    }
    .map_err(|error| win_error(&error))?;
    for _ in 0..64 {
        let mut objects = [None];
        let mut count = 0;
        // SAFETY: One-entry writable output and bounded wait, used only on a worker thread.
        unsafe { rows.Next(2000, &mut objects, &raw mut count) }
            .ok()
            .map_err(|error| win_error(&error))?;
        if count == 0 {
            break;
        }
        if let Some(row) = objects[0].take()
            && matches(&row)
        {
            return Ok(Some(row));
        }
    }
    Ok(None)
}
fn wmi_instance_prefix(monitor: HMONITOR) -> Result<Option<String>, VnCoreError> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize =
        u32::try_from(size_of::<MONITORINFOEXW>()).map_err(|_| unavailable())?;
    let mut device = DISPLAY_DEVICEW {
        cb: u32::try_from(size_of::<DISPLAY_DEVICEW>()).map_err(|_| unavailable())?,
        ..Default::default()
    };
    // SAFETY: The writable extended monitor info buffer has its native size initialized.
    if unsafe { GetMonitorInfoW(monitor, &raw mut info.monitorInfo) } == 0 {
        return Ok(None);
    }
    // SAFETY: The monitor info contains a terminated device name, and the output buffer is sized.
    if unsafe { EnumDisplayDevicesW(info.szDevice.as_ptr(), 0, &raw mut device, 1) } == 0 {
        return Ok(None);
    }
    let id = from_wide_z(&device.DeviceID);
    let parts: Vec<_> = id.split('#').collect();
    if parts.len() < 3 {
        return Ok(None);
    }
    Ok(Some(
        format!("DISPLAY\\{}\\{}", parts[1], parts[2]).to_ascii_uppercase(),
    ))
}

fn query_wmi(monitor: HMONITOR) -> Result<Option<BrightnessTarget>, VnCoreError> {
    let Some(prefix) = wmi_instance_prefix(monitor)? else {
        return Ok(None);
    };
    let (_com, services) = wmi()?;
    let row = find_row(&services, "WmiMonitorBrightness", |row| {
        let active = property(row, w!("Active"))
            .ok()
            .and_then(|v| bool::try_from(&v).ok())
            .unwrap_or(false);
        let instance = property(row, w!("InstanceName"))
            .ok()
            .and_then(|v| BSTR::try_from(&v).ok());
        active && instance.is_some_and(|v| v.to_string().to_ascii_uppercase().starts_with(&prefix))
    })?;
    let Some(row) = row else {
        return Ok(None);
    };
    let instance = BSTR::try_from(&property(&row, w!("InstanceName"))?)
        .map_err(|error| win_error(&error))?
        .to_string();
    let percent = u32::try_from(&property(&row, w!("CurrentBrightness"))?)
        .map_err(|error| win_error(&error))?;
    Ok(Some(BrightnessTarget {
        monitor: monitor as isize,
        physical_index: 0,
        wmi_instance: Some(instance),
        percent: u8::try_from(percent.min(100)).map_err(|_| unavailable())?,
    }))
}
fn wmi_brightness_input(
    services: &IWbemServices,
    percent: u8,
) -> Result<IWbemClassObject, VnCoreError> {
    let mut class = None;
    // SAFETY: Retrieves the fixed WMI class definition for its method signature.
    unsafe {
        services.GetObject(
            &BSTR::from("WmiMonitorBrightnessMethods"),
            WBEM_GENERIC_FLAG_TYPE(0),
            None,
            Some(&raw mut class),
            None,
        )
    }
    .map_err(|error| win_error(&error))?;
    let class = class.ok_or_else(unavailable)?;
    let mut signature = None;
    // SAFETY: Live class instance; retrieves the fixed method's owned parameter signature.
    unsafe {
        class.GetMethod(
            w!("WmiSetBrightness"),
            0,
            &raw mut signature,
            ptr::null_mut(),
        )
    }
    .map_err(|error| win_error(&error))?;
    let signature = signature.ok_or_else(unavailable)?;
    // SAFETY: Creates a parameter object from the method's own signature.
    let input = unsafe { signature.SpawnInstance(0) }.map_err(|error| win_error(&error))?;
    // WMI represents CIM_UINT32 as VT_I4, not Rust u32's VT_UI4.
    // SAFETY: Fixed schema property names and correctly typed VARIANT values.
    unsafe {
        input
            .Put(w!("Timeout"), 0, &VARIANT::from(0i32), 0)
            .map_err(|error| win_error(&error))?;
        input
            .Put(w!("Brightness"), 0, &VARIANT::from(percent), 0)
            .map_err(|error| win_error(&error))?;
    }
    Ok(input)
}

fn set_wmi(instance: &str, percent: u8) -> Result<(), VnCoreError> {
    let (_com, services) = wmi()?;
    let row = find_row(&services, "WmiMonitorBrightnessMethods", |row| {
        property(row, w!("InstanceName"))
            .ok()
            .and_then(|v| BSTR::try_from(&v).ok())
            .is_some_and(|v| v.to_string().eq_ignore_ascii_case(instance))
    })?
    .ok_or_else(unavailable)?;
    let path = BSTR::try_from(&property(&row, w!("__PATH"))?).map_err(|error| win_error(&error))?;
    let input = wmi_brightness_input(&services, percent)?;
    let mut output = None;
    // SAFETY: Method path is obtained from WMI, input matches the fixed method schema.
    unsafe {
        services.ExecMethod(
            &path,
            &BSTR::from("WmiSetBrightness"),
            WBEM_GENERIC_FLAG_TYPE(0),
            None,
            &input,
            Some(&raw mut output),
            None,
        )
    }
    .map_err(|error| win_error(&error))?;
    wmi_brightness_output(output.as_ref())
}

fn wmi_brightness_output(output: Option<&IWbemClassObject>) -> Result<(), VnCoreError> {
    // Windows also exposes WmiSetBrightness as void; ExecMethod's HRESULT is its result.
    let Some(output) = output else { return Ok(()) };
    let mut value = VARIANT::default();
    // SAFETY: Live WMI output object and an owned, writable VARIANT.
    match unsafe { output.Get(w!("ReturnValue"), 0, &raw mut value, None, None) } {
        Ok(()) => wmi_brightness_result(&value),
        Err(error) if error.code().0 == WBEM_E_NOT_FOUND.0 => Ok(()),
        Err(error) => Err(win_error(&error)),
    }
}

fn wmi_brightness_result(value: &VARIANT) -> Result<(), VnCoreError> {
    // Boolean success and numeric status codes use different success values.
    let success = if value.vt() == VT_BOOL {
        bool::try_from(value).map_err(|error| win_error(&error))?
    } else {
        u32::try_from(value).map_err(|error| win_error(&error))? == 0
    };
    if success { Ok(()) } else { Err(unavailable()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Variant::{VT_I4, VT_UI1};

    #[test]
    fn brightness_output_accepts_void_method() -> Result<(), VnCoreError> {
        assert!(wmi_brightness_output(None).is_ok());
        let (_com, services) = wmi()?;
        // Parameter objects without ReturnValue reproduce a void WMI response without writing hardware.
        let parameters = wmi_brightness_input(&services, 50)?;
        assert!(wmi_brightness_output(Some(&parameters)).is_ok());
        Ok(())
    }

    #[test]
    fn brightness_result_accepts_boolean_success_and_zero_status() {
        for value in [
            VARIANT::from(true),
            VARIANT::from(0i32),
            VARIANT::from(0u32),
        ] {
            assert!(wmi_brightness_result(&value).is_ok());
        }
    }

    #[test]
    fn brightness_result_preserves_provider_failures() {
        for value in [
            VARIANT::from(false),
            VARIANT::from(1i32),
            VARIANT::from(5u32),
            VARIANT::from("invalid result"),
        ] {
            assert!(wmi_brightness_result(&value).is_err());
        }
    }

    #[test]
    fn brightness_input_matches_wmi_method_schema() -> Result<(), VnCoreError> {
        let (_com, services) = wmi()?;
        for percent in [0u8, 1, 50, 100] {
            // Construct parameters only; never invoke a hardware brightness change.
            let input = wmi_brightness_input(&services, percent)?;
            let timeout = property(&input, w!("Timeout"))?;
            let brightness = property(&input, w!("Brightness"))?;
            assert_eq!(timeout.vt(), VT_I4);
            assert_eq!(brightness.vt(), VT_UI1);
            assert_eq!(
                u32::try_from(&timeout).map_err(|error| win_error(&error))?,
                0
            );
            assert_eq!(
                u32::try_from(&brightness).map_err(|error| win_error(&error))?,
                u32::from(percent)
            );
        }
        Ok(())
    }
}
