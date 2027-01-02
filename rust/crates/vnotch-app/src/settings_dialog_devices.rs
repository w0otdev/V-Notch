use super::super::Result;
use super::DevicePanel;
use super::{BATTERIES, DEVICES, Effect};
use crate::settings_editor::{Choice, Editor, Section};
use std::io;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer, WM_DISPLAYCHANGE};

type BatteryList = Vec<vnotch_core::power::BluetoothBatteryDevice>;

pub(super) struct DeviceDiscovery {
    pub(super) rx: crossbeam_channel::Receiver<crate::devices::Devices>,
    pub(super) stale: bool,
}

#[derive(Default)]
pub(super) struct DeviceJobs {
    pub(super) discovery: Option<DeviceDiscovery>,
    batteries: Option<
        crossbeam_channel::Receiver<std::result::Result<BatteryList, vnotch_core::VnCoreError>>,
    >,
    pub(super) search_loaded: bool,
}

impl DeviceJobs {
    pub(super) fn refresh_batteries(&mut self, hwnd: HWND) -> Result<()> {
        if self.batteries.is_some() {
            return Ok(());
        }
        let (tx, rx) = crossbeam_channel::bounded(1);
        std::thread::Builder::new()
            .name("settings-battery".into())
            .spawn(move || {
                let host = vnotch_rust::sys::m05::PowerBtMonitorHost::default();
                let _ = tx.send(host.refresh_devices_blocking(true));
            })?;
        // SAFETY: The dialog owns the polling timer and drops the receiver on close.
        if unsafe { SetTimer(hwnd, BATTERIES, 50, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.batteries = Some(rx);
        Ok(())
    }

    pub(super) fn discover(&mut self, hwnd: HWND) -> Result<()> {
        if self.discovery.is_some() {
            return Ok(());
        }
        let (tx, rx) = crossbeam_channel::bounded(1);
        std::thread::Builder::new()
            .name("settings-devices".into())
            .spawn(move || {
                let _ = tx.send(crate::devices::Devices::discover());
            })?;
        // SAFETY: Only this dialog polls for enumeration and owns this timer.
        if unsafe { SetTimer(hwnd, DEVICES, 50, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.discovery = Some(DeviceDiscovery { rx, stale: false });
        Ok(())
    }

    fn take_batteries(&mut self, hwnd: HWND) -> Option<BatteryList> {
        let Some(rx) = &self.batteries else {
            return None;
        };
        let result = rx.try_recv();
        if matches!(result, Err(crossbeam_channel::TryRecvError::Empty)) {
            return None;
        }
        self.batteries = None;
        // SAFETY: Only this refresh owns the BATTERIES timer.
        unsafe {
            KillTimer(hwnd, BATTERIES);
        }
        match result {
            Ok(Ok(found)) => return Some(found),
            Ok(Err(error)) => crate::media::report(format_args!("Battery discovery: {error}")),
            Err(error) => crate::media::report(format_args!("Battery worker: {error}")),
        }
        None
    }

    fn refresh_devices(&mut self, hwnd: HWND, editor: &Editor, probe: bool) -> Result<()> {
        if let Some(job) = &mut self.discovery {
            job.stale = true;
        } else if !probe
            && (editor.section == Section::Devices || editor.searching() || self.search_loaded)
        {
            self.discover(hwnd)?;
        }
        Ok(())
    }

    fn poll_discovery(&mut self, hwnd: HWND, editor: &mut Editor, probe: bool) -> Result<bool> {
        let Some(DeviceDiscovery { rx, stale }) = &self.discovery else {
            return Ok(false);
        };
        let stale = *stale;
        match rx.try_recv() {
            Ok(_) if stale => {}
            Ok(mut found) => {
                found.batteries = std::mem::take(&mut editor.devices.batteries);
                editor.devices = found;
            }
            Err(crossbeam_channel::TryRecvError::Empty) => return Ok(false),
            Err(error) => crate::media::report(format_args!("Settings devices: {error}")),
        }
        self.discovery = None;
        // SAFETY: The discovery timer belongs exclusively to this dialog.
        unsafe {
            KillTimer(hwnd, DEVICES);
        }
        if stale {
            self.refresh_devices(hwnd, editor, probe)?;
            return Ok(false);
        }
        Ok(true)
    }
}

impl DevicePanel<'_> {
    pub(super) fn poll_batteries(&mut self) -> Effect {
        let Some(found) = self.devices.take_batteries(self.hwnd) else {
            return Effect::None;
        };
        if self
            .editor
            .input
            .dropdown
            .is_some_and(|d| d.kind == Choice::Battery)
        {
            self.pointer.pressed = None;
        }
        self.editor.update_batteries(found);
        Effect::Paint
    }

    pub(super) fn devices_changed(&mut self, message: u32) -> Result<()> {
        if message == WM_DISPLAYCHANGE {
            self.editor.devices.displays.clear();
        }
        self.close_device_dropdown();
        self.devices
            .refresh_devices(self.hwnd, self.editor, self.probe)
    }

    pub(super) fn close_device_dropdown(&mut self) {
        if self.editor.input.dropdown.is_some_and(|popup| {
            matches!(
                popup.kind,
                Choice::Monitor | Choice::Speaker | Choice::Camera
            )
        }) {
            self.editor.input.dropdown = None;
            self.pointer.pressed = None;
        }
    }

    pub(super) fn poll_devices(&mut self) -> Result<Effect> {
        if !self
            .devices
            .poll_discovery(self.hwnd, self.editor, self.probe)?
        {
            return Ok(Effect::None);
        }
        if self.editor.section == Section::Devices || self.editor.searching() {
            self.close_device_dropdown();
            Ok(Effect::Paint)
        } else {
            Ok(Effect::None)
        }
    }
}
