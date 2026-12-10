//! Windows control-pipe HID reads without taking ownership of mouse/keyboard input.

use std::fs::{File, OpenOptions};
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use std::thread;
use std::time::Duration;

use hidapi::DeviceInfo;
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HIDP_CAPS, HIDP_STATUS_SUCCESS, HidD_FreePreparsedData, HidD_GetFeature, HidD_GetInputReport,
    HidD_GetPreparsedData, HidD_SetFeature, HidP_GetCaps,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

pub(super) struct Descriptor {
    file: File,
    pub(super) data: isize,
    pub(super) caps: HIDP_CAPS,
}

impl Descriptor {
    pub(super) fn open(info: &DeviceInfo) -> Option<Self> {
        let file = OpenOptions::new()
            .access_mode(0)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(info.path().to_str().ok()?)
            .ok()?;
        let mut data = 0;
        // SAFETY: file owns an open HID handle; data receives HID-owned descriptor storage.
        if !unsafe { HidD_GetPreparsedData(file.as_raw_handle(), &raw mut data) } {
            return None;
        }
        let mut descriptor = Self {
            file,
            data,
            caps: HIDP_CAPS::default(),
        };
        // SAFETY: data remains valid until descriptor is dropped; caps is writable.
        let status = unsafe { HidP_GetCaps(data, &raw mut descriptor.caps) };
        (status == HIDP_STATUS_SUCCESS).then_some(descriptor)
    }

    pub(super) fn feature(info: &DeviceInfo, size: u16) -> Option<Self> {
        Self::open(info).filter(|device| device.caps.FeatureReportByteLength == size)
    }

    pub(super) fn exchange(&self, request: &[u8], delay_ms: u64) -> Option<Vec<u8>> {
        if request.len() != usize::from(self.caps.FeatureReportByteLength) {
            return None;
        }
        let length = u32::try_from(request.len()).ok()?;
        // SAFETY: request has the exact descriptor-defined feature size and the handle stays open.
        if !unsafe { HidD_SetFeature(self.file.as_raw_handle(), request.as_ptr().cast(), length) } {
            return None;
        }
        thread::sleep(Duration::from_millis(delay_ms));
        self.get_feature(*request.first()?)
    }

    pub(super) fn get_feature(&self, report_id: u8) -> Option<Vec<u8>> {
        self.get(report_id, self.caps.FeatureReportByteLength, false)
    }

    pub(super) fn get_input(&self, report_id: u8) -> Option<Vec<u8>> {
        self.get(report_id, self.caps.InputReportByteLength, true)
    }

    fn get(&self, report_id: u8, length: u16, input: bool) -> Option<Vec<u8>> {
        if !(1..=4096).contains(&length) {
            return None;
        }
        let mut report = vec![0; usize::from(length)];
        report[0] = report_id;
        // SAFETY: buffer has the descriptor-defined size, and file owns the live handle.
        let ok = unsafe {
            if input {
                HidD_GetInputReport(
                    self.file.as_raw_handle(),
                    report.as_mut_ptr().cast(),
                    u32::from(length),
                )
            } else {
                HidD_GetFeature(
                    self.file.as_raw_handle(),
                    report.as_mut_ptr().cast(),
                    u32::from(length),
                )
            }
        };
        ok.then_some(report)
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: this descriptor owns the data returned by HidD_GetPreparsedData exactly once.
        unsafe {
            HidD_FreePreparsedData(self.data);
        }
    }
}
