//! Standard HID Battery Strength and Absolute State Of Charge, independent of vendor.

use hidapi::{DeviceInfo, HidApi};
use vnotch_core::power::BluetoothDeviceType::Unknown;
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HIDP_REPORT_TYPE, HIDP_STATUS_SUCCESS, HIDP_VALUE_CAPS, HidP_Feature, HidP_GetUsageValue,
    HidP_GetValueCaps, HidP_Input,
};

use super::{WirelessBattery, device_name, hid::Descriptor, infer_kind, reading};

pub(super) fn read(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    let device = Descriptor::open(info)?;
    for report_type in [HidP_Feature, HidP_Input] {
        for value in values(&device, report_type) {
            let usage = battery_usage(&value)?;
            let report = if report_type == HidP_Feature {
                device.get_feature(value.ReportID)
            } else {
                device.get_input(value.ReportID)
            };
            let Some(report) = report else {
                continue;
            };
            if let Some(level) = usage_value(&device, &value, usage, (report_type, &report)) {
                return Some(reading(
                    &device_name(info, "HID battery device"),
                    infer_kind(api, info, Unknown),
                    level,
                    false,
                ));
            }
        }
    }
    None
}

fn values(device: &Descriptor, report_type: HIDP_REPORT_TYPE) -> Vec<HIDP_VALUE_CAPS> {
    let mut count = if report_type == HidP_Feature {
        device.caps.NumberFeatureValueCaps
    } else {
        device.caps.NumberInputValueCaps
    };
    if count == 0 || count > 256 {
        return Vec::new();
    }
    let mut caps = vec![HIDP_VALUE_CAPS::default(); usize::from(count)];
    // SAFETY: caps has count writable entries; the descriptor owns its live preparsed data.
    let status =
        unsafe { HidP_GetValueCaps(report_type, caps.as_mut_ptr(), &raw mut count, device.data) };
    if status != HIDP_STATUS_SUCCESS {
        return Vec::new();
    }
    caps.truncate(usize::from(count));
    caps.into_iter()
        .filter(|cap| battery_usage(cap).is_some())
        .collect()
}

fn battery_usage(cap: &HIDP_VALUE_CAPS) -> Option<u16> {
    let usage = match cap.UsagePage {
        6 => 0x20,
        0x85 => 0x65,
        _ => return None,
    };
    // SAFETY: IsRange selects the matching variant of the HID-defined union.
    let supported = unsafe {
        if cap.IsRange {
            (cap.Anonymous.Range.UsageMin..=cap.Anonymous.Range.UsageMax).contains(&usage)
        } else {
            cap.Anonymous.NotRange.Usage == usage
        }
    };
    supported.then_some(usage)
}

fn usage_value(
    device: &Descriptor,
    cap: &HIDP_VALUE_CAPS,
    usage: u16,
    (report_type, report): (HIDP_REPORT_TYPE, &[u8]),
) -> Option<u8> {
    let mut value = 0;
    // SAFETY: report is a complete descriptor-sized report, and value is writable.
    let status = unsafe {
        HidP_GetUsageValue(
            report_type,
            cap.UsagePage,
            cap.LinkCollection,
            usage,
            &raw mut value,
            device.data,
            report.as_ptr(),
            u32::try_from(report.len()).ok()?,
        )
    };
    if status != HIDP_STATUS_SUCCESS {
        return None;
    }
    normalize(value, cap.LogicalMin, cap.LogicalMax, cap.UsagePage == 0x85)
}

fn normalize(value: u32, minimum: i32, maximum: i32, absolute: bool) -> Option<u8> {
    if absolute {
        return u8::try_from(value).ok().filter(|v| *v <= 100);
    }
    let minimum = u32::try_from(minimum).ok()?;
    let maximum = u32::try_from(maximum).ok()?;
    if maximum <= minimum || value < minimum || value > maximum {
        return None;
    }
    let range = u64::from(maximum - minimum);
    u8::try_from((u64::from(value - minimum) * 100 + range / 2) / range).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_hid_gauges_respect_the_descriptor_range() {
        assert_eq!(normalize(128, 0, 255, false), Some(50));
        assert_eq!(normalize(0, 0, 100, false), Some(0));
        assert_eq!(normalize(80, 0, 255, true), Some(80));
        assert_eq!(normalize(101, 0, 255, true), None);
        assert_eq!(normalize(101, 0, 100, false), None);
        assert_eq!(normalize(10, -1, 100, false), None);
        assert_eq!(normalize(10, 0, 0, false), None);
    }
}
