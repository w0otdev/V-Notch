//! Wireless battery readings from Windows, USB HID, and `BatteryHub`'s public JSON interface.

mod receiver;

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use vnotch_core::power::{
    BluetoothBatteryDevice, BluetoothDeviceType, detect_bluetooth_device_type,
};
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::UI::Input::XboxController::{
    BATTERY_DEVTYPE_GAMEPAD, BATTERY_LEVEL_EMPTY, BATTERY_LEVEL_FULL, BATTERY_LEVEL_LOW,
    BATTERY_LEVEL_MEDIUM, BATTERY_TYPE_ALKALINE, BATTERY_TYPE_NIMH, XINPUT_BATTERY_INFORMATION,
    XInputGetBatteryInformation, XUSER_MAX_COUNT,
};

use super::PowerBtMonitorHost;

const BATTERY_HUB_INTERVAL: Duration = Duration::from_secs(60);
const STATUS_MAX_AGE: Duration = Duration::from_secs(180);
const MAX_JSON_BYTES: usize = 64 * 1024;
const MAX_DEVICES: usize = 64;
static BATTERY_HUB_CACHE: Mutex<Option<(Instant, Vec<HubDevice>)>> = Mutex::new(None);

/// Qualitative charge reported by wireless controllers.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Level {
    /// No remaining charge.
    Empty,
    /// Low charge.
    Low,
    /// Partial charge.
    Medium,
    /// Fully charged.
    Full,
}

/// Unified battery reading for a connected peripheral.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WirelessBattery {
    #[serde(skip)]
    radio_id: u64,
    /// Peripheral display name.
    pub name: String,
    /// Icon family.
    pub kind: BluetoothDeviceType,
    /// Numeric charge if reported.
    pub percentage: Option<u8>,
    /// Qualitative fallback for controllers.
    pub level: Option<Level>,
    /// External power is charging the device.
    pub charging: bool,
    /// The receiver reports a sleeping peripheral.
    pub asleep: bool,
    /// One-based controller slot for localized labels.
    pub controller_number: Option<u32>,
}

#[derive(Clone, Deserialize)]
struct HubDevice {
    key: String,
    name: String,
    kind: String,
    via: String,
    percent: i32,
    charging: bool,
    asleep: bool,
    connected: bool,
    #[serde(default, alias = "levelText")]
    level: String,
}

#[derive(Deserialize)]
struct HubStatus {
    version: u32,
    devices: Vec<HubDevice>,
}

/// Gather the current wireless readings. May block on device enumeration.
pub fn snapshot(host: &PowerBtMonitorHost) -> Vec<WirelessBattery> {
    read_batteries(host.snapshot_devices())
}

/// Gather readings for the Bluetooth menu, retaining independent device sources.
///
/// # Errors
/// Reports a Bluetooth enumeration error when no other source supplied a row.
pub fn try_snapshot(
    host: &PowerBtMonitorHost,
) -> Result<Vec<WirelessBattery>, vnotch_core::VnCoreError> {
    match host.refresh_devices_blocking(false) {
        Ok(devices) => Ok(read_batteries(devices)),
        Err(error) => {
            let other = read_batteries(Vec::new());
            if other.is_empty() {
                Err(error)
            } else {
                Ok(other)
            }
        }
    }
}

fn read_batteries(devices: Vec<BluetoothBatteryDevice>) -> Vec<WirelessBattery> {
    let mut batteries: Vec<_> = devices
        .into_iter()
        .filter(BluetoothBatteryDevice::has_reading)
        .take(MAX_DEVICES)
        .map(|device| WirelessBattery {
            radio_id: 0,
            kind: detect_bluetooth_device_type(&device.name),
            name: device.name,
            percentage: percent(device.percentage),
            level: None,
            charging: false,
            asleep: false,
            controller_number: None,
        })
        .collect();
    let bluetooth_count = batteries.len();
    batteries.extend(receiver::read_devices());
    merge_battery_hub(&mut batteries, bluetooth_count, battery_hub_devices());
    for slot in 0..XUSER_MAX_COUNT {
        if !batteries
            .iter()
            .any(|row| row.controller_number == Some(slot + 1))
            && let Some(battery) = xinput_battery(slot)
        {
            batteries.push(battery);
        }
    }
    add_connected_without_battery(&mut batteries);
    batteries
        .sort_by_cached_key(|battery| (battery.name.to_lowercase(), battery.controller_number));
    batteries.truncate(MAX_DEVICES);
    batteries
}

fn add_connected_without_battery(batteries: &mut Vec<WirelessBattery>) {
    for name in super::bluetooth_menu::connected_names() {
        if batteries.len() >= MAX_DEVICES {
            break;
        }
        if name.trim().is_empty()
            || batteries
                .iter()
                .any(|b| receiver::same_name(&b.name, &name))
        {
            continue;
        }
        batteries.push(WirelessBattery {
            radio_id: 0,
            kind: detect_bluetooth_device_type(&name),
            name,
            percentage: None,
            level: None,
            charging: false,
            asleep: false,
            controller_number: None,
        });
    }
}

fn merge_battery_hub(
    batteries: &mut Vec<WirelessBattery>,
    bluetooth_count: usize,
    hub: Vec<HubDevice>,
) {
    let mut matched = vec![false; batteries.len()];
    for device in hub {
        let bluetooth = device
            .via
            .split_whitespace()
            .next()
            .is_some_and(|transport| transport.eq_ignore_ascii_case("bluetooth"));
        let Some(battery) = device.into_reading() else {
            continue;
        };
        if let Some(index) = (0..matched.len()).find(|&i| {
            !matched[i]
                && (i < bluetooth_count) == bluetooth
                && (batteries[i].kind == battery.kind
                    || batteries[i].kind == BluetoothDeviceType::Unknown
                    || battery.kind == BluetoothDeviceType::Unknown)
                && receiver::same_name(&batteries[i].name, &battery.name)
        }) {
            matched[index] = true;
            if bluetooth && !battery.asleep && battery.percentage.is_some() {
                batteries[index] = battery;
            }
        } else {
            batteries.push(battery);
        }
    }
}

impl HubDevice {
    fn device_type(&self) -> BluetoothDeviceType {
        match self.kind.as_str() {
            "gamepad" => BluetoothDeviceType::GameController,
            "headset" => BluetoothDeviceType::Headphones,
            "keyboard" => BluetoothDeviceType::Keyboard,
            "mouse" => BluetoothDeviceType::Mouse,
            "phone" => BluetoothDeviceType::Phone,
            "speaker" => BluetoothDeviceType::Speaker,
            _ => detect_bluetooth_device_type(&self.name),
        }
    }

    fn into_reading(self) -> Option<WirelessBattery> {
        if !self.connected || self.name.trim().is_empty() {
            return None;
        }
        let level = match self.level.to_ascii_lowercase().as_str() {
            "empty" => Some(Level::Empty),
            "low" => Some(Level::Low),
            "medium" => Some(Level::Medium),
            "full" => Some(Level::Full),
            _ => None,
        };
        // XInput publishes four levels. BatteryHub includes representative percentages for them.
        let controller_number = self
            .key
            .strip_prefix("xinput:")
            .and_then(|key| key.strip_suffix(":0"))
            .and_then(|slot| slot.parse::<u32>().ok())
            .filter(|slot| *slot < XUSER_MAX_COUNT)
            .map(|slot| slot + 1);
        let percentage = if controller_number.is_some() && level.is_some() {
            None
        } else {
            percent(self.percent)
        };
        (percentage.is_some() || level.is_some()).then_some(WirelessBattery {
            radio_id: 0,
            kind: self.device_type(),
            name: self.name,
            percentage,
            level,
            charging: self.charging,
            asleep: self.asleep,
            controller_number,
        })
    }
}

fn percent(value: i32) -> Option<u8> {
    u8::try_from(value).ok().filter(|value| *value <= 100)
}

fn xinput_battery(slot: u32) -> Option<WirelessBattery> {
    let mut reading = XINPUT_BATTERY_INFORMATION::default();
    // SAFETY: Slot is below XUSER_MAX_COUNT and reading is a writable XInput battery struct.
    let status =
        unsafe { XInputGetBatteryInformation(slot, BATTERY_DEVTYPE_GAMEPAD, &raw mut reading) };
    if status != ERROR_SUCCESS
        || !matches!(
            reading.BatteryType,
            BATTERY_TYPE_ALKALINE | BATTERY_TYPE_NIMH
        )
    {
        return None;
    }
    let level = match reading.BatteryLevel {
        BATTERY_LEVEL_EMPTY => Level::Empty,
        BATTERY_LEVEL_LOW => Level::Low,
        BATTERY_LEVEL_MEDIUM => Level::Medium,
        BATTERY_LEVEL_FULL => Level::Full,
        _ => return None,
    };
    Some(WirelessBattery {
        radio_id: 0,
        name: "Xbox".into(),
        kind: BluetoothDeviceType::GameController,
        percentage: None,
        level: Some(level),
        charging: false,
        asleep: false,
        controller_number: Some(slot + 1),
    })
}

fn battery_hub_devices() -> Vec<HubDevice> {
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let mut cache = BATTERY_HUB_CACHE.lock();
    if let Some((time, devices)) = cache.as_ref()
        && time.elapsed() < BATTERY_HUB_INTERVAL
    {
        return devices.clone();
    }
    // Only import a status file from an already running companion; polling never spawns a process.
    let devices = local_app_data
        .as_deref()
        .and_then(read_status_file)
        .unwrap_or_default();
    *cache = Some((Instant::now(), devices.clone()));
    devices
}

fn read_status_file(local_app_data: &Path) -> Option<Vec<HubDevice>> {
    let file = File::open(local_app_data.join("WirelessBattery").join("status.json")).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file()
        || SystemTime::now()
            .duration_since(metadata.modified().ok()?)
            .ok()?
            > STATUS_MAX_AGE
    {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_JSON_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_JSON_BYTES {
        return None;
    }
    let status: HubStatus = serde_json::from_slice(&bytes).ok()?;
    (status.version == 1).then(|| status.devices.into_iter().take(MAX_DEVICES).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_hub_reads_receiver_percent_and_skips_disconnected_devices()
    -> Result<(), serde_json::Error> {
        let devices: Vec<HubDevice> = serde_json::from_str(
            r#"[
            {"key":"receiver:1","name":"Chuột 2.4G","kind":"mouse","via":"2.4 GHz receiver","percent":85,"charging":true,"asleep":false,"connected":true},
            {"key":"receiver:2","name":"Headphones","kind":"headset","via":"USB","percent":65,"charging":false,"asleep":false,"connected":false},
            {"key":"receiver:3","name":"Keyboard","kind":"keyboard","via":"USB","percent":255,"charging":false,"asleep":true,"connected":true},
            {"key":"xinput:2:0","name":"Xbox","kind":"gamepad","via":"XInput","percent":60,"level":"Medium","charging":false,"asleep":false,"connected":true}
        ]"#,
        )?;
        let readings: Vec<_> = devices
            .into_iter()
            .filter_map(HubDevice::into_reading)
            .collect();
        assert_eq!(readings.len(), 2);
        assert_eq!(readings[0].percentage, Some(85));
        assert!(readings[0].charging);
        assert_eq!(readings[1].controller_number, Some(3));
        assert_eq!(readings[1].percentage, None);
        assert!(matches!(readings[1].level, Some(Level::Medium)));
        Ok(())
    }

    #[test]
    fn hub_bluetooth_matches_one_windows_device_without_hiding_same_name_receiver()
    -> Result<(), serde_json::Error> {
        let hub: Vec<HubDevice> = serde_json::from_str(
            r#"[
            {"key":"bt:1","name":"Keyboard","kind":"keyboard","via":"Bluetooth LE","percent":55,"charging":true,"asleep":false,"connected":true},
            {"key":"usb:1","name":"Keyboard","kind":"keyboard","via":"2.4 GHz receiver","percent":75,"charging":false,"asleep":false,"connected":true}
        ]"#,
        )?;
        let mut windows = vec![WirelessBattery {
            radio_id: 0,
            name: "KEYBOARD".into(),
            kind: BluetoothDeviceType::Unknown,
            percentage: Some(40),
            level: None,
            charging: false,
            asleep: false,
            controller_number: None,
        }];
        merge_battery_hub(&mut windows, 1, hub);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].kind, BluetoothDeviceType::Keyboard);
        assert_eq!(windows[0].percentage, Some(55));
        assert_eq!(windows[1].percentage, Some(75));
        Ok(())
    }

    #[test]
    fn native_receiver_wins_over_the_optional_battery_hub_reading() -> Result<(), serde_json::Error>
    {
        let hub: Vec<HubDevice> = serde_json::from_str(
            r#"[
            {"key":"logi:1","name":"Logitech MX Keys Receiver","kind":"keyboard","via":"Logitech receiver","percent":51,"charging":false,"asleep":false,"connected":true},
            {"key":"other:1","name":"Other headset","kind":"headset","via":"2.4 GHz receiver","percent":74,"charging":false,"asleep":false,"connected":true}
        ]"#,
        )?;
        let mut native = vec![WirelessBattery {
            radio_id: 0,
            name: "MX Keys".into(),
            kind: BluetoothDeviceType::Keyboard,
            percentage: Some(64),
            level: None,
            charging: true,
            asleep: false,
            controller_number: None,
        }];
        merge_battery_hub(&mut native, 0, hub);
        assert_eq!(native.len(), 2);
        assert_eq!(native[0].percentage, Some(64));
        assert_eq!(native[1].percentage, Some(74));
        Ok(())
    }
}
