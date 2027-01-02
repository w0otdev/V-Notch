//! Display refresh cadence and Windows theme transparency registry queries.

use core::mem::size_of;
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HWND};
use windows_sys::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW,
    MONITOR_DEFAULTTONEAREST, MONITORINFOEXW, MonitorFromWindow,
};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};

const TRANSPARENCY_SUBKEY: &[u16] = &[
    b'S' as u16,
    b'o' as u16,
    b'f' as u16,
    b't' as u16,
    b'w' as u16,
    b'a' as u16,
    b'r' as u16,
    b'e' as u16,
    b'\\' as u16,
    b'M' as u16,
    b'i' as u16,
    b'c' as u16,
    b'r' as u16,
    b'o' as u16,
    b's' as u16,
    b'o' as u16,
    b'f' as u16,
    b't' as u16,
    b'\\' as u16,
    b'W' as u16,
    b'i' as u16,
    b'n' as u16,
    b'd' as u16,
    b'o' as u16,
    b'w' as u16,
    b's' as u16,
    b'\\' as u16,
    b'C' as u16,
    b'u' as u16,
    b'r' as u16,
    b'r' as u16,
    b'e' as u16,
    b'n' as u16,
    b't' as u16,
    b'V' as u16,
    b'e' as u16,
    b'r' as u16,
    b's' as u16,
    b'i' as u16,
    b'o' as u16,
    b'n' as u16,
    b'\\' as u16,
    b'T' as u16,
    b'h' as u16,
    b'e' as u16,
    b'm' as u16,
    b'e' as u16,
    b's' as u16,
    b'\\' as u16,
    b'P' as u16,
    b'e' as u16,
    b'r' as u16,
    b's' as u16,
    b'o' as u16,
    b'n' as u16,
    b'a' as u16,
    b'l' as u16,
    b'i' as u16,
    b'z' as u16,
    b'e' as u16,
    0,
];

const TRANSPARENCY_VALUE: &[u16] = &[
    b'E' as u16,
    b'n' as u16,
    b'a' as u16,
    b'b' as u16,
    b'l' as u16,
    b'e' as u16,
    b'T' as u16,
    b'r' as u16,
    b'a' as u16,
    b'n' as u16,
    b's' as u16,
    b'p' as u16,
    b'a' as u16,
    b'r' as u16,
    b'e' as u16,
    b'n' as u16,
    b'c' as u16,
    b'y' as u16,
    0,
];

/// Queries the current monitor refresh rate (`24..=1000` Hz) for `hwnd`.
#[must_use]
pub fn display_cadence_get_refresh_rate(hwnd_raw: isize) -> Option<i32> {
    if hwnd_raw == 0 || cfg!(miri) {
        return None;
    }
    let hwnd = hwnd_raw as HWND;
    // SAFETY: `MonitorFromWindow` accepts any non-null HWND or returns null safely.
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if monitor.is_null() {
        return None;
    }
    // SAFETY: zero-initialized `MONITORINFOEXW` with `cbSize` set per Win32 spec.
    let mut info: MONITORINFOEXW = unsafe { core::mem::zeroed() };
    info.monitorInfo.cbSize = u32::try_from(size_of::<MONITORINFOEXW>()).unwrap_or(0);
    // SAFETY: `info` points to valid `MONITORINFOEXW` memory with `cbSize` populated.
    if unsafe { GetMonitorInfoW(monitor, (&raw mut info.monitorInfo).cast()) } == 0 {
        return None;
    }
    // SAFETY: zero-initialized `DEVMODEW` with `dmSize` set per Win32 spec.
    let mut mode: DEVMODEW = unsafe { core::mem::zeroed() };
    mode.dmSize = u16::try_from(size_of::<DEVMODEW>()).unwrap_or(0);
    // SAFETY: `info.szDevice` is null-terminated by `GetMonitorInfoW`; `mode` is valid.
    if unsafe { EnumDisplaySettingsW(info.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &raw mut mode) }
        == 0
    {
        return None;
    }
    let hz = i32::try_from(mode.dmDisplayFrequency).ok()?;
    (24..=1000).contains(&hz).then_some(hz)
}

/// Returns the window and text colors when a Windows contrast theme is active.
#[must_use]
pub fn high_contrast_colors() -> Option<([u8; 3], [u8; 3])> {
    use windows_sys::Win32::Graphics::Gdi::{COLOR_WINDOW, COLOR_WINDOWTEXT, GetSysColor};
    use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW};

    let mut setting = HIGHCONTRASTW {
        cbSize: u32::try_from(size_of::<HIGHCONTRASTW>()).ok()?,
        ..Default::default()
    };
    // SAFETY: The writable HIGHCONTRASTW and its size match SPI_GETHIGHCONTRAST.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            setting.cbSize,
            (&raw mut setting).cast(),
            0,
        )
    };
    if ok == 0 || setting.dwFlags & HCF_HIGHCONTRASTON == 0 {
        return None;
    }
    let rgb = |index| {
        // SAFETY: Both indices are documented system color constants.
        let [r, g, b, _] = unsafe { GetSysColor(index) }.to_le_bytes();
        [r, g, b]
    };
    Some((rgb(COLOR_WINDOW), rgb(COLOR_WINDOWTEXT)))
}

/// Reads Windows personalization `EnableTransparency` (`true` on query failure, matching C++).
#[must_use]
pub fn read_system_transparency() -> bool {
    if cfg!(miri) {
        return true;
    }
    let mut val = 1u32;
    let mut cb = u32::try_from(size_of::<u32>()).unwrap_or(4);
    // SAFETY: both constant slices are null-terminated UTF-16; `val` and `cb` are valid.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            TRANSPARENCY_SUBKEY.as_ptr(),
            TRANSPARENCY_VALUE.as_ptr(),
            RRF_RT_REG_DWORD,
            core::ptr::null_mut(),
            (&raw mut val).cast(),
            &raw mut cb,
        )
    };
    if status == ERROR_SUCCESS && cb == 4 {
        val == 1
    } else {
        true
    }
}
