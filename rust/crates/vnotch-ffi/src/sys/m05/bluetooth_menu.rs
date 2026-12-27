//! Bluetooth radio controls and connected devices, independent of the WPF view.
use crate::sys::webcam::devices::WinRtMtaGuard;
use serde::Serialize;
use vnotch_core::VnCoreError;
use windows::Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothDevice, BluetoothLEDevice};
use windows::Devices::Enumeration::DeviceInformation;
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};

/// Aggregate availability and power across Windows Bluetooth radios.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RadioSnapshot {
    /// At least one Bluetooth radio was found.
    pub supported: bool,
    /// At least one radio is on.
    pub enabled: bool,
    /// A radio is available for switching.
    pub can_change: bool,
}

/// Query (0), turn off (1), or turn on (2) Bluetooth.
///
/// # Errors
/// Returns a Windows error on access, enumeration or power change failure.
pub fn radio(operation: u32) -> Result<RadioSnapshot, VnCoreError> {
    if operation > 2 {
        return Err(VnCoreError::InvalidArg("Bluetooth radio operation"));
    }
    let _apartment = WinRtMtaGuard::enter()?;
    let radios = Radio::GetRadiosAsync()
        .and_then(|op| op.join())
        .map_err(|error_value| error(&error_value))?;
    let mut snapshot = RadioSnapshot {
        supported: false,
        enabled: false,
        can_change: false,
    };
    for radio in radios {
        if radio.Kind().map_err(|error_value| error(&error_value))? != RadioKind::Bluetooth {
            continue;
        }
        snapshot.supported = true;
        if operation != 0 {
            set_radio(&radio, operation == 2)?;
        }
        let state = radio.State().map_err(|error_value| error(&error_value))?;
        snapshot.enabled |= state == RadioState::On;
        snapshot.can_change |= state != RadioState::Disabled;
    }
    Ok(snapshot)
}

fn set_radio(radio: &Radio, enabled: bool) -> Result<(), VnCoreError> {
    let access = Radio::RequestAccessAsync()
        .and_then(|op| op.join())
        .map_err(|error_value| error(&error_value))?;
    if access != RadioAccessStatus::Allowed {
        return Err(VnCoreError::Failure("Bluetooth access denied".to_owned()));
    }
    let state = if enabled {
        RadioState::On
    } else {
        RadioState::Off
    };
    let result = radio
        .SetStateAsync(state)
        .and_then(|op| op.join())
        .map_err(|error_value| error(&error_value))?;
    if result != RadioAccessStatus::Allowed {
        return Err(VnCoreError::Failure(
            "Bluetooth state change denied".to_owned(),
        ));
    }
    Ok(())
}

pub(crate) fn connected_names() -> Vec<String> {
    let Ok(_apartment) = WinRtMtaGuard::enter() else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for selector in [
        BluetoothDevice::GetDeviceSelectorFromConnectionStatus(
            BluetoothConnectionStatus::Connected,
        ),
        BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(
            BluetoothConnectionStatus::Connected,
        ),
    ]
    .into_iter()
    .flatten()
    {
        let Ok(devices) =
            DeviceInformation::FindAllAsyncAqsFilter(&selector).and_then(|op| op.join())
        else {
            continue;
        };
        for device in devices {
            if let Ok(name) = device.Name() {
                names.push(name.to_string_lossy());
            }
        }
    }
    names
}

fn error(error: &windows_core::Error) -> VnCoreError {
    VnCoreError::Failure(error.to_string())
}
