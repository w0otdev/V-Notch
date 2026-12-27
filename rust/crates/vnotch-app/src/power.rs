//! Battery menu data and plan selection. Windows work belongs to the popup worker.
use crossbeam_channel::{Receiver, bounded};
use vnotch_core::{i18n::LocaleService, power::BatterySnapshot};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_matches_the_selected_source_and_does_not_mix_system_health_into_bt() {
        let locale = LocaleService::new(&[]);
        locale.set_language("en");
        let mut reading = BatterySnapshot {
            has_battery: true,
            percentage: 73,
            ..Default::default()
        };
        assert_eq!(summary(Some(&reading), None, &locale), "73% · On battery");
        reading.is_plugged_in = true;
        reading.is_charging = true;
        let charging = summary(Some(&reading), Some(95), &locale);
        assert!(charging.contains(&locale.get("battery.charging")));
        assert!(charging.contains("95"));
        reading.device_id = "1".into();
        reading.device_name = "Earbuds".into();
        assert_eq!(summary(Some(&reading), Some(95), &locale), "Earbuds");
    }

    #[test]
    fn selection_rejects_stale_or_repeated_activation() {
        let snapshot = Snapshot {
            plans: vec![
                Plan {
                    id: BALANCED,
                    name: "Balanced".into(),
                },
                Plan {
                    id: SAVER,
                    name: "Saver".into(),
                },
            ],
            active: Some(BALANCED),
            ..Default::default()
        };
        assert!(!snapshot.can_activate(BALANCED));
        assert!(!snapshot.can_activate(0));
        assert!(snapshot.can_activate(SAVER));
    }

    #[test]
    fn reads_windows_power_schemes_without_changing_the_active_one() -> crate::Result<()> {
        let job = query(None)?;
        let snapshot = job.recv_timeout(std::time::Duration::from_secs(5))?;
        assert!(!snapshot.plans.is_empty());
        assert!(snapshot.plans.iter().any(|p| Some(p.id) == snapshot.active));
        Ok(())
    }
}

pub const BALANCED: u128 = 0x381b4222_f694_41f0_9685_ff5bb260df2e;
pub const SAVER: u128 = 0xa1841308_3541_4fab_bc81_f71556f20b4a;
pub const PERFORMANCE: u128 = 0x8c5e7fda_e8bf_4a96_9a85_a6e23a8c635c;
const ULTIMATE: u128 = 0xe9a42b02_d5df_448d_aa00_03f14749eb61;

pub struct Plan {
    pub id: u128,
    pub name: String,
}

impl Plan {
    pub fn icon(&self) -> u32 {
        match self.id {
            BALANCED => 0,
            SAVER => 1,
            PERFORMANCE | ULTIMATE => 2,
            _ => 3,
        }
    }
}

#[derive(Default)]
pub struct Snapshot {
    pub plans: Vec<Plan>,
    pub active: Option<u128>,
    pub health: Option<i32>,
    pub failed: bool,
}

impl Snapshot {
    pub fn can_activate(&self, id: u128) -> bool {
        self.active != Some(id) && self.plans.iter().any(|p| p.id == id)
    }
}

pub fn summary(
    reading: Option<&BatterySnapshot>,
    health: Option<i32>,
    locale: &LocaleService,
) -> String {
    let fallback = || locale.get("settings.batteryDevice.system");
    let Some(value) = reading else {
        return fallback();
    };
    if !value.device_id.is_empty() {
        return if value.device_name.is_empty() {
            fallback()
        } else {
            value.device_name.clone()
        };
    }
    system_summary(value, health, locale)
}
fn system_summary(value: &BatterySnapshot, health: Option<i32>, locale: &LocaleService) -> String {
    let mut fields = Vec::new();
    if value.has_battery && value.percentage >= 0 {
        fields.push(format!("{}%", value.percentage));
    }
    if value.is_plugged_in {
        fields.push(locale.get("battery.menu.ac"));
    }
    if value.is_charging && !value.is_fully_charged() {
        fields.push(locale.get("battery.charging"));
    } else if value.has_battery && !value.is_plugged_in {
        fields.push(locale.get("battery.onBattery"));
    }
    let mut line = if fields.is_empty() {
        locale.get("settings.batteryDevice.system")
    } else {
        fields.join(" · ")
    };
    if let Some(percent) = health {
        line.push('\n');
        line.push_str(
            &locale
                .get("battery.menu.health")
                .replace("{0}", &percent.to_string()),
        );
    }
    line
}

pub fn query(activate: Option<u128>) -> std::io::Result<Receiver<Snapshot>> {
    let (send, receive) = bounded(1);
    std::thread::Builder::new()
        .name("preview-power".into())
        .stack_size(512 * 1024)
        .spawn(move || {
            let failed = activate.is_some_and(|id| {
                if let Err(error) = native::activate(id) {
                    crate::media::report(format_args!("Power plan selection: {error}"));
                    true
                } else {
                    false
                }
            });
            // Always read back the effective plan, including after a policy rejection.
            let snapshot = Snapshot {
                plans: native::plans(),
                active: native::active(),
                health: native::health(),
                failed,
            };
            let _ = send.send(snapshot);
        })?;
    Ok(receive)
}

mod native {
    use super::Plan;
    use std::{io, ptr};
    use windows_sys::Win32::Foundation::{ERROR_NO_MORE_ITEMS, LocalFree};
    use windows_sys::Win32::System::Power::{
        ACCESS_SCHEME, PowerEnumerate, PowerGetActiveScheme, PowerReadFriendlyName,
        PowerSetActiveScheme,
    };
    use windows_sys::core::GUID;

    fn key(guid: GUID) -> u128 {
        (u128::from(guid.data1) << 96)
            | (u128::from(guid.data2) << 80)
            | (u128::from(guid.data3) << 64)
            | u128::from(u64::from_be_bytes(guid.data4))
    }

    pub(super) fn active() -> Option<u128> {
        let mut scheme = ptr::null_mut();
        // SAFETY: Windows allocates one GUID on success. Copy it before LocalFree.
        unsafe {
            let status = PowerGetActiveScheme(ptr::null_mut(), &raw mut scheme);
            if status != 0 || scheme.is_null() {
                crate::media::report(format_args!("PowerGetActiveScheme: {status}"));
                return None;
            }
            let id = key(*scheme);
            LocalFree(scheme.cast());
            Some(id)
        }
    }

    pub(super) fn activate(id: u128) -> io::Result<()> {
        let guid = GUID::from_u128(id);
        // SAFETY: The call borrows the selected scheme's GUID only for this operation.
        let status = unsafe { PowerSetActiveScheme(ptr::null_mut(), &raw const guid) };
        if status == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(status.cast_signed()))
        }
    }

    pub(super) fn plans() -> Vec<Plan> {
        let mut plans = Vec::new();
        for index in 0..u32::MAX {
            let mut guid = GUID::from_u128(0);
            let mut size = 16;
            // SAFETY: ACCESS_SCHEME writes one 16-byte GUID into the caller's buffer.
            let status = unsafe {
                PowerEnumerate(
                    ptr::null_mut(),
                    ptr::null(),
                    ptr::null(),
                    ACCESS_SCHEME,
                    index,
                    (&raw mut guid).cast(),
                    &raw mut size,
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            if status != 0 || size != 16 {
                crate::media::report(format_args!("PowerEnumerate: {status}"));
                break;
            }
            if let Some(name) = friendly_name(guid) {
                plans.push(Plan {
                    id: key(guid),
                    name,
                });
            }
        }
        plans
    }

    fn friendly_name(guid: GUID) -> Option<String> {
        let mut buffer = [0_u16; 2048];
        let mut bytes = 4096;
        // SAFETY: The UTF-16 buffer has the advertised byte capacity and is live for the call.
        let status = unsafe {
            PowerReadFriendlyName(
                ptr::null_mut(),
                &raw const guid,
                ptr::null(),
                ptr::null(),
                buffer.as_mut_ptr().cast(),
                &raw mut bytes,
            )
        };
        if status != 0 || bytes > 4096 || bytes % 2 != 0 {
            crate::media::report(format_args!("PowerReadFriendlyName: {status}"));
            return None;
        }
        let name = vnotch_rust::sys::m05::from_wide_z(&buffer[..bytes as usize / 2]);
        (!name.trim().is_empty()).then_some(name)
    }

    pub(super) fn health() -> Option<i32> {
        let report = windows::Devices::Power::Battery::AggregateBattery()
            .and_then(|battery| battery.GetReport())
            .map_err(|err| crate::media::report(format_args!("Battery report: {err}")))
            .ok()?;
        // Desktops and batteries without capacity telemetry return null references.
        let design = report.DesignCapacityInMilliwattHours().ok()?.Value().ok()?;
        let full = report
            .FullChargeCapacityInMilliwattHours()
            .ok()?
            .Value()
            .ok()?;
        (design > 0 && full > 0).then(|| {
            vnotch_core::platform::round_to_i32_ties_even(
                (100.0 * f64::from(full) / f64::from(design)).min(100.0),
            )
        })
    }
}
