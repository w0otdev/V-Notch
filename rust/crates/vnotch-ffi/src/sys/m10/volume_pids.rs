//! Win32 process ID resolution matching `MediaSessionVolumeService.GetProcessIds` (`ToolHelp` + AUMID window properties).

/// Resolves matching process IDs for an SMTC `source_app_id` by executable stems/aliases and window AUMIDs.
#[must_use]
pub fn resolve_source_process_ids(source_app_id: &str) -> Vec<u32> {
    let trimmed = source_app_id.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    #[cfg(all(windows, not(miri)))]
    {
        win32_impl::resolve_source_process_ids(trimmed)
    }
    #[cfg(not(all(windows, not(miri))))]
    {
        Vec::new()
    }
}

#[cfg(all(windows, not(miri)))]
mod win32_impl {
    use core::ffi::c_void;
    use std::collections::BTreeSet;

    use vnotch_core::media::session::extract_process_name_candidates;
    use windows::Win32::Foundation::{HWND, PROPERTYKEY};
    use windows::Win32::System::Com::StructuredStorage::PropVariantToBSTR;
    use windows::Win32::UI::Shell::PropertiesSystem::{
        IPropertyStore, SHGetPropertyStoreForWindow,
    };
    use windows::core::GUID;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LPARAM};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId,
    };
    use windows_sys::core::BOOL;

    static PKEY_APP_USER_MODEL_ID: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x9F4C_2855_9F79_4B39_A8D0_E1D4_2DE1_D5F3),
        pid: 5,
    };

    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: `self.0` is an owned Win32 kernel handle.
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    pub(super) fn resolve_source_process_ids(source_app_id: &str) -> Vec<u32> {
        let mut pids = BTreeSet::new();
        let candidates_joined = extract_process_name_candidates(source_app_id);
        let stems: Vec<String> = candidates_joined
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.strip_suffix(".exe").unwrap_or(s).to_ascii_lowercase())
            .collect();
        let snapshot_procs = collect_snapshot_processes();
        for (pid, exe_stem) in &snapshot_procs {
            if stems.iter().any(|cand| exe_stem.eq_ignore_ascii_case(cand)) {
                pids.insert(*pid);
            }
        }
        add_aumid_and_sibling_pids(source_app_id, &snapshot_procs, &mut pids);
        pids.into_iter().collect()
    }

    fn collect_snapshot_processes() -> Vec<(u32, String)> {
        // SAFETY: Snapshot flag requires no process handle.
        let snap = OwnedHandle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) });
        if snap.0.is_null() || snap.0 == INVALID_HANDLE_VALUE {
            return Vec::new();
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: u32::try_from(core::mem::size_of::<PROCESSENTRY32W>()).unwrap_or(0),
            ..Default::default()
        };
        let mut out = Vec::new();
        // SAFETY: `snap.0` is valid and `entry.dwSize` is initialized.
        if unsafe { Process32FirstW(snap.0, &raw mut entry) } == 0 {
            return out;
        }
        loop {
            if entry.th32ProcessID != 0 {
                let nul = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..nul]);
                let stem = name
                    .strip_suffix(".exe")
                    .or_else(|| name.strip_suffix(".EXE"))
                    .unwrap_or(&name);
                out.push((entry.th32ProcessID, stem.to_owned()));
            }
            // SAFETY: Continuing enumeration on valid `snap.0` and `entry`.
            if unsafe { Process32NextW(snap.0, &raw mut entry) } == 0 {
                break;
            }
        }
        out
    }

    struct AumidScanCtx<'a> {
        expected: &'a str,
        pids: &'a mut BTreeSet<u32>,
        owner_images: BTreeSet<String>,
    }

    fn add_aumid_and_sibling_pids(
        expected: &str,
        snapshot_procs: &[(u32, String)],
        pids: &mut BTreeSet<u32>,
    ) {
        let mut ctx = AumidScanCtx {
            expected,
            pids,
            owner_images: BTreeSet::new(),
        };
        let ptr = (&raw mut ctx).cast::<c_void>() as LPARAM;
        // SAFETY: Synchronous `EnumWindows` with stack-pinned `AumidScanCtx`.
        unsafe {
            let _ = EnumWindows(Some(enum_aumid_cb), ptr);
        }
        if ctx.owner_images.is_empty() {
            return;
        }
        for (pid, _stem) in snapshot_procs {
            if !ctx.pids.contains(pid)
                && let Some(path) = try_query_process_image(*pid)
                && ctx.owner_images.contains(&path.to_ascii_lowercase())
            {
                ctx.pids.insert(*pid);
            }
        }
    }

    unsafe extern "system" fn enum_aumid_cb(
        hwnd: windows_sys::Win32::Foundation::HWND,
        lparam: LPARAM,
    ) -> BOOL {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // SAFETY: `lparam` points to live `AumidScanCtx` for synchronous `EnumWindows`.
            let ctx = unsafe { &mut *(lparam as *mut AumidScanCtx<'_>) };
            let mut pid = 0u32;
            // SAFETY: Valid HWND and stack pointer `pid`.
            unsafe { GetWindowThreadProcessId(hwnd, &raw mut pid) };
            if pid == 0 || ctx.pids.contains(&pid) {
                return;
            }
            if window_matches_aumid(HWND(hwnd), ctx.expected) {
                ctx.pids.insert(pid);
                if let Some(img) = try_query_process_image(pid) {
                    ctx.owner_images.insert(img.to_ascii_lowercase());
                }
            }
        }));
        1
    }

    fn window_matches_aumid(hwnd: HWND, expected: &str) -> bool {
        // SAFETY: Queries COM property store for live top-level HWND; `SHGetPropertyStoreForWindow` returns owned interface.
        let Ok(store) = (unsafe { SHGetPropertyStoreForWindow::<IPropertyStore>(hwnd) }) else {
            return false;
        };
        // SAFETY: `store` is a valid `IPropertyStore` interface and `PKEY_APP_USER_MODEL_ID` is static.
        let Ok(prop) = (unsafe { store.GetValue(&raw const PKEY_APP_USER_MODEL_ID) }) else {
            return false;
        };
        // SAFETY: `prop` is an initialized `PROPVARIANT` (`windows::core::PROPVARIANT` clears on Drop).
        let Ok(bstr) = (unsafe { PropVariantToBSTR(&raw const prop) }) else {
            return false;
        };
        bstr.to_string().eq_ignore_ascii_case(expected)
    }

    fn try_query_process_image(pid: u32) -> Option<String> {
        // SAFETY: Opens existing PID with query-limited rights; `OwnedHandle` closes handle on drop.
        let proc = OwnedHandle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) });
        if proc.0.is_null() {
            return None;
        }
        let mut buf = [0u16; 512];
        let mut len = u32::try_from(buf.len()).unwrap_or(512);
        // SAFETY: Valid limited-query process handle and stack UTF-16 buffer.
        let ok = unsafe { QueryFullProcessImageNameW(proc.0, 0, buf.as_mut_ptr(), &raw mut len) };
        (ok != 0 && len > 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}
