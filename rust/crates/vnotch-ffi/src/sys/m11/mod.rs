//! Windows OS and I/O seams for M11 translation, model store, currency rates, and UIA selection.

pub mod engine;
pub mod runtime_dl;
pub mod selection;

use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

/// Queries physical host RAM in GiB (`GlobalMemoryStatusEx`), matching `TranslationHardware.cpp`.
#[must_use]
pub fn detect_system_ram_gib() -> f64 {
    let mut mem = MEMORYSTATUSEX {
        dwLength: u32::try_from(std::mem::size_of::<MEMORYSTATUSEX>()).unwrap_or(64),
        dwMemoryLoad: 0,
        ullTotalPhys: 0,
        ullAvailPhys: 0,
        ullTotalPageFile: 0,
        ullAvailPageFile: 0,
        ullTotalVirtual: 0,
        ullAvailVirtual: 0,
        ullAvailExtendedVirtual: 0,
    };
    // SAFETY: `mem.dwLength` is initialized to `size_of::<MEMORYSTATUSEX>()` and pointer is valid.
    let ok = unsafe { GlobalMemoryStatusEx(&raw mut mem) };
    if ok == 0 {
        return 0.0;
    }
    #[allow(
        clippy::cast_precision_loss,
        reason = "Physical RAM GiB is reported as f64 for display and threshold comparisons"
    )]
    {
        (mem.ullTotalPhys as f64) / 1_073_741_824.0
    }
}

pub(crate) mod custom_registry;
