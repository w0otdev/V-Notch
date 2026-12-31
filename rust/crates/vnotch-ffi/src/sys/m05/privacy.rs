//! Win32 Privacy `ConsentStore`, Toolhelp32/`NtQueryInformationProcess`, `CoreAudio` `MicProbe`, and recorder polling.

use std::collections::HashMap;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use tokio::task::AbortHandle;
use vnotch_core::privacy::{
    ActiveAppItem, CapabilityUsage, CapabilityUsageCache, MICROPHONE_HOLD_TICKS,
    MICROPHONE_SIGNAL_THRESHOLD, MicGatePresence, MicrophoneActivityGate, ObsLogTailer,
    bandicam_is_supported_output_path, ffmpeg_is_screen_capture_command, has_min_active_duration,
    is_capture_overlay, is_capture_process_name, is_ignored_mic_process, merge_active_apps,
    normalize_app_name_slice_utf8,
};

const MAX_PACKAGE_CACHE_ENTRIES: usize = 128;
const MAX_FFMPEG_PID_CACHE: usize = 64;
const MAX_SCRATCH_PID_CAP: usize = 64;
const MAX_CMD_RAW_CAP: usize = 8 * 1024;
const PACKAGE_HIT_TTL_SEC: i64 = 600;
const PACKAGE_MISS_TTL_SEC: i64 = 60;
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const DRIVE_RAMDISK: u32 = 6;
const OBS_READ_CHUNK_BYTES: usize = 32 * 1024;

/// Registry capability category for Windows `ConsentStore`.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrivacyCapabilityKind {
    /// Camera access (`webcam`).
    Webcam = 0,
    /// Audio input access (`microphone`).
    Microphone = 1,
    /// Graphics capture (`graphicsCaptureProgrammatic`).
    GraphicsCaptureProgrammatic = 2,
    /// Borderless capture (`graphicsCaptureWithoutBorder`).
    GraphicsCaptureWithoutBorder = 3,
    /// Location capability (`location`).
    Location = 4,
}

/// Raw `ConsentStore` active usage entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsentEntry {
    /// Raw package family name or `NonPackaged` path-encoded executable key.
    pub app_name: String,
    /// Windows `FILETIME` of `LastUsedTimeStart`.
    pub last_used_start_file_time: i64,
}

#[derive(Debug, Clone)]
struct PackageCacheEntry {
    display: String,
    expires_at_sec: i64,
}

#[derive(Debug, Default)]
struct PackageCache {
    entries: HashMap<String, PackageCacheEntry>,
}

impl PackageCache {
    fn get(&self, family: &str, now_sec: i64) -> Option<&str> {
        let entry = self.entries.get(family)?;
        (now_sec < entry.expires_at_sec).then_some(entry.display.as_str())
    }

    fn insert(&mut self, family: &str, display: &str, now_sec: i64) {
        if !self.entries.contains_key(family) && self.entries.len() >= MAX_PACKAGE_CACHE_ENTRIES {
            self.entries.retain(|_, v| now_sec < v.expires_at_sec);
            if self.entries.len() >= MAX_PACKAGE_CACHE_ENTRIES
                && let Some(oldest) = self
                    .entries
                    .iter()
                    .min_by_key(|(_, v)| v.expires_at_sec)
                    .map(|(k, _)| k.clone())
            {
                self.entries.remove(&oldest);
            }
        }
        let ttl = if display.is_empty() {
            PACKAGE_MISS_TTL_SEC
        } else {
            PACKAGE_HIT_TTL_SEC
        };
        self.entries.insert(
            family.to_owned(),
            PackageCacheEntry {
                display: display.to_owned(),
                expires_at_sec: now_sec.saturating_add(ttl),
            },
        );
    }
}

/// Case-insensitive ASCII substring check matching `VnPrivProcContainsConsumer`.
#[must_use]
pub fn contains_consumer_icase(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}
use windows::Management::Deployment::PackageManager;
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, IAudioSessionControl2, IAudioSessionEnumerator, IAudioSessionManager2,
    IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eMultimedia,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::core::{HSTRING, Interface};
use windows_sys::Wdk::System::Threading::{
    NtQueryInformationProcess, ProcessCommandLineInformation,
};
use windows_sys::Win32::Foundation::{
    ERROR_SHARING_VIOLATION, ERROR_SUCCESS, GENERIC_READ, GetLastError, HWND, INVALID_HANDLE_VALUE,
    LPARAM, RECT, RPC_E_CHANGED_MODE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_BEGIN,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    GetDriveTypeW, GetFileAttributesW, GetFileInformationByHandle, GetFileSizeEx, GetFullPathNameW,
    INVALID_FILE_ATTRIBUTES, OPEN_EXISTING, ReadFile, SetFilePointerEx,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_NOTIFY, KEY_READ, REG_BINARY, REG_EXPAND_SZ,
    REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_CHANGE_NAME, REG_NOTIFY_THREAD_AGNOSTIC, REG_QWORD,
    REG_SZ, RegEnumKeyExW, RegNotifyChangeKeyValue, RegOpenKeyExW, RegQueryValueExW,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetSystemMetrics, GetWindowRect, GetWindowThreadProcessId,
    IsWindowVisible, SM_CXSCREEN, SM_CYSCREEN,
};

use super::{
    ActorCancel, M05Event, OwnedRegKey, OwnedWinHandle, acquire_m05_session_queue, from_wide_z,
    shared_runtime, to_wide_null,
};
use crate::events::EventQueue;

const CONSENT_ROOT: &str =
    r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore";
const BANDICAM_OPTION_KEY: &str = r"Software\BANDISOFT\BANDICAM\OPTION";
const SERVICES_KEY: &str = r"SYSTEM\CurrentControlSet\Services";
const CAP_SUBKEYS: [(PrivacyCapabilityKind, &str); 5] = [
    (PrivacyCapabilityKind::Microphone, "microphone"),
    (PrivacyCapabilityKind::Webcam, "webcam"),
    (
        PrivacyCapabilityKind::GraphicsCaptureProgrammatic,
        "graphicsCaptureProgrammatic",
    ),
    (
        PrivacyCapabilityKind::GraphicsCaptureWithoutBorder,
        "graphicsCaptureWithoutBorder",
    ),
    (PrivacyCapabilityKind::Location, "location"),
];
const WIN_TICKS_AT_UNIX_EPOCH: i64 = 116_444_736_000_000_000;

/// Single running process entry from Toolhelp32.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessSnapshotItem {
    /// OS process identifier.
    pub pid: u32,
    /// Executable filename (e.g. `ffmpeg.exe`).
    pub exe_name: String,
}

/// Captures active Win32 processes using `CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS)`.
#[must_use]
pub fn take_process_snapshot() -> Vec<ProcessSnapshotItem> {
    // SAFETY: `TH32CS_SNAPPROCESS` with pid `0` snapshots all processes cleanly.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    let handle = OwnedWinHandle(raw);
    if handle.0.is_null() || handle.0 == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(0),
        cntUsage: 0,
        th32ProcessID: 0,
        th32DefaultHeapID: 0,
        th32ModuleID: 0,
        cntThreads: 0,
        th32ParentProcessID: 0,
        pcPriClassBase: 0,
        dwFlags: 0,
        szExeFile: [0; 260],
    };
    let mut out = Vec::with_capacity(128);
    // SAFETY: `entry.dwSize` equals `size_of::<PROCESSENTRY32W>()`.
    if unsafe { Process32FirstW(handle.0, &raw mut entry) } == 0 {
        return out;
    }
    loop {
        let exe = from_wide_z(&entry.szExeFile);
        if !exe.is_empty() {
            out.push(ProcessSnapshotItem {
                pid: entry.th32ProcessID,
                exe_name: exe,
            });
        }
        // SAFETY: `entry` remains initialized for subsequent enumeration calls.
        if unsafe { Process32NextW(handle.0, &raw mut entry) } == 0 {
            break;
        }
    }
    out
}

#[repr(C)]
struct UnicodeStringHeader {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

/// Reads process command line via `NtQueryInformationProcess(ProcessCommandLineInformation = 60)`.
#[must_use]
pub fn read_process_command_line(pid: u32) -> Option<String> {
    let mut raw_buf = Vec::new();
    let mut utf16_buf = Vec::new();
    read_process_command_line_with_scratch(pid, &mut raw_buf, &mut utf16_buf)
}

fn read_process_command_line_with_scratch(
    pid: u32,
    raw_buf: &mut Vec<u8>,
    utf16_buf: &mut Vec<u16>,
) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: Request limited query access for `pid`; handle closed by `OwnedWinHandle`.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return None;
    }
    let proc_handle = OwnedWinHandle(raw);
    if !query_command_line_buffer_into(proc_handle.0, raw_buf) {
        return None;
    }
    decode_unicode_string_buffer_into(raw_buf, utf16_buf)
}

fn query_command_line_buffer_into(
    proc_handle: windows_sys::Win32::Foundation::HANDLE,
    buf: &mut Vec<u8>,
) -> bool {
    let mut needed = 0u32;
    if buf.len() < 4096 {
        buf.resize(4096, 0);
    }
    let buf_len = u32::try_from(buf.len()).unwrap_or(4096);
    // SAFETY: `buf` provides `buf_len` writable bytes for `NtQueryInformationProcess`.
    let mut status = unsafe {
        NtQueryInformationProcess(
            proc_handle,
            ProcessCommandLineInformation,
            buf.as_mut_ptr().cast(),
            buf_len,
            &raw mut needed,
        )
    };
    if status < 0 && needed > buf_len && needed <= 65_536 {
        buf.resize(needed as usize, 0);
        // SAFETY: Resized `buf` matches kernel-reported `needed` byte count.
        status = unsafe {
            NtQueryInformationProcess(
                proc_handle,
                ProcessCommandLineInformation,
                buf.as_mut_ptr().cast(),
                needed,
                &raw mut needed,
            )
        };
    }
    status >= 0 && buf.len() >= size_of::<UnicodeStringHeader>()
}

fn decode_unicode_string_buffer_into(buf: &[u8], units: &mut Vec<u16>) -> Option<String> {
    // SAFETY: Kernel filled `UNICODE_STRING` header followed by UTF-16 code units inside `buf`.
    let hdr = unsafe { ptr::read_unaligned(buf.as_ptr().cast::<UnicodeStringHeader>()) };
    if hdr.length == 0 || hdr.buffer.is_null() {
        return Some(String::new());
    }
    let base_addr = buf.as_ptr() as usize;
    let str_addr = hdr.buffer as usize;
    let byte_len = usize::from(hdr.length);
    if str_addr < base_addr || str_addr.saturating_add(byte_len) > base_addr + buf.len() {
        return None;
    }
    let offset = str_addr - base_addr;
    let u16_count = byte_len / 2;
    units.clear();
    if units.capacity() < u16_count {
        units.reserve(u16_count - units.len());
    }
    for chunk in buf[offset..offset + u16_count * 2].as_chunks::<2>().0 {
        units.push(u16::from_le_bytes(*chunk));
    }
    Some(String::from_utf16_lossy(units))
}

fn open_reg_key(root: HKEY, subkey: &str, access: u32) -> Option<OwnedRegKey> {
    let wide = to_wide_null(subkey);
    let mut key: HKEY = ptr::null_mut();
    // SAFETY: `wide` is NUL-terminated UTF-16 and `key` receives opened `HKEY`.
    let rc = unsafe { RegOpenKeyExW(root, wide.as_ptr(), 0, access, &raw mut key) };
    (rc == ERROR_SUCCESS && !key.is_null()).then_some(OwnedRegKey(key))
}

fn reg_enum_subkeys(key: HKEY) -> Vec<String> {
    let mut out = Vec::new();
    let mut idx = 0u32;
    let mut buf = [0u16; 260];
    loop {
        let mut len = u32::try_from(buf.len()).unwrap_or(260);
        // SAFETY: `buf` receives subkey name up to `len` UTF-16 units.
        let rc = unsafe {
            RegEnumKeyExW(
                key,
                idx,
                buf.as_mut_ptr(),
                &raw mut len,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if rc != ERROR_SUCCESS {
            break;
        }
        out.push(String::from_utf16_lossy(&buf[..len as usize]));
        idx += 1;
    }
    out
}

fn reg_query_qword(key: HKEY, name: &str) -> Option<i64> {
    let wname = to_wide_null(name);
    let mut reg_type = 0u32;
    let mut raw = [0u8; 8];
    let mut size = 8u32;
    // SAFETY: `raw` is 8 writable bytes for QWORD/BINARY timestamp query.
    let rc = unsafe {
        RegQueryValueExW(
            key,
            wname.as_ptr(),
            ptr::null(),
            &raw mut reg_type,
            raw.as_mut_ptr(),
            &raw mut size,
        )
    };
    if rc == ERROR_SUCCESS && (reg_type == REG_QWORD || reg_type == REG_BINARY) && size == 8 {
        Some(i64::from_le_bytes(raw))
    } else {
        None
    }
}

fn reg_query_string(key: HKEY, name: &str) -> Option<String> {
    let wname = to_wide_null(name);
    let mut reg_type = 0u32;
    let mut bytes = [0u8; 1024];
    let mut size = u32::try_from(bytes.len()).unwrap_or(1024);
    // SAFETY: `bytes` holds up to 1024 writable bytes for `RegQueryValueExW`.
    let rc = unsafe {
        RegQueryValueExW(
            key,
            wname.as_ptr(),
            ptr::null(),
            &raw mut reg_type,
            bytes.as_mut_ptr(),
            &raw mut size,
        )
    };
    if rc != ERROR_SUCCESS || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ) || size < 2 {
        return None;
    }
    let slice = &bytes[..(size as usize).min(bytes.len())];
    let mut units = Vec::with_capacity(slice.len() / 2);
    for pair in slice.as_chunks::<2>().0 {
        let ch = u16::from_le_bytes(*pair);
        if ch == 0 {
            break;
        }
        units.push(ch);
    }
    Some(String::from_utf16_lossy(&units))
}

/// Returns cached Windows Service `ImagePath` strings scanned once per process.
pub fn cached_service_image_paths() -> &'static [String] {
    static PATHS: OnceLock<Vec<String>> = OnceLock::new();
    PATHS.get_or_init(|| {
        let Some(root) = open_reg_key(HKEY_LOCAL_MACHINE, SERVICES_KEY, KEY_READ) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for name in reg_enum_subkeys(root.0) {
            if let Some(sub) = open_reg_key(root.0, &name, KEY_READ)
                && let Some(img) = reg_query_string(sub.0, "ImagePath")
            {
                out.push(img);
            }
        }
        out.shrink_to_fit();
        out
    })
}

/// Scans Windows `ConsentStore\<capability>` across both HKCU and HKLM for active consumers.
#[must_use]
pub fn scan_consent_store(capability: &str) -> Vec<ConsentEntry> {
    let subkey = format!(r"{CONSENT_ROOT}\{capability}");
    let mut out = Vec::new();
    scan_consent_store_hive(HKEY_CURRENT_USER, &subkey, &mut out);
    scan_consent_store_hive(HKEY_LOCAL_MACHINE, &subkey, &mut out);
    out
}

fn scan_consent_store_hive(root: HKEY, subkey: &str, out: &mut Vec<ConsentEntry>) {
    let Some(hive) = open_reg_key(root, subkey, KEY_READ) else {
        return;
    };
    for entry_name in reg_enum_subkeys(hive.0) {
        if entry_name.eq_ignore_ascii_case("NonPackaged") {
            if let Some(np) = open_reg_key(hive.0, &entry_name, KEY_READ) {
                for np_name in reg_enum_subkeys(np.0) {
                    if let Some(item_key) = open_reg_key(np.0, &np_name, KEY_READ) {
                        collect_consent_item(&np_name, item_key.0, out);
                    }
                }
            }
        } else if let Some(item_key) = open_reg_key(hive.0, &entry_name, KEY_READ) {
            collect_consent_item(&entry_name, item_key.0, out);
        }
    }
}

fn collect_consent_item(raw_name: &str, key: HKEY, out: &mut Vec<ConsentEntry>) {
    let start = reg_query_qword(key, "LastUsedTimeStart").unwrap_or(0);
    let stop = reg_query_qword(key, "LastUsedTimeStop").unwrap_or(0);
    if start > 0 && stop == 0 {
        out.push(ConsentEntry {
            app_name: raw_name.to_owned(),
            last_used_start_file_time: start,
        });
    }
}

/// Event-driven registry change watcher for Windows Privacy `ConsentStore` (HKCU + HKLM).
pub struct PrivacyConsentCacheHost {
    keys: Vec<OwnedRegKey>,
    events: Vec<OwnedWinHandle>,
    dirty: AtomicBool,
}

impl Default for PrivacyConsentCacheHost {
    fn default() -> Self {
        Self::new()
    }
}

impl PrivacyConsentCacheHost {
    /// Opens the 5 capability `ConsentStore` keys in HKCU + HKLM and arms async notifications.
    #[must_use]
    pub fn new() -> Self {
        let mut keys = Vec::new();
        let mut events = Vec::new();
        for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            for &(_, sub) in &CAP_SUBKEYS {
                let path = format!(r"{CONSENT_ROOT}\{sub}");
                if let Some(key) = open_reg_key(root, &path, KEY_READ | KEY_NOTIFY) {
                    // SAFETY: Manual-reset=false, initial-state=true so initial refresh runs once.
                    let ev =
                        OwnedWinHandle(unsafe { CreateEventW(ptr::null(), 0, 1, ptr::null()) });
                    if !ev.0.is_null() {
                        arm_reg_notify(key.0, ev.0);
                        keys.push(key);
                        events.push(ev);
                    }
                }
            }
        }
        Self {
            keys,
            events,
            dirty: AtomicBool::new(true),
        }
    }

    /// Returns `true` if any capability `ConsentStore` key signalled a change since the last check.
    pub fn check_and_rearm(&self) -> bool {
        let mut changed = self.dirty.swap(false, Ordering::AcqRel);
        for (key, ev) in self.keys.iter().zip(&self.events) {
            // SAFETY: Non-blocking `WaitForSingleObject(0)` checks event state.
            if unsafe { WaitForSingleObject(ev.0, 0) } == WAIT_OBJECT_0 {
                changed = true;
                arm_reg_notify(key.0, ev.0);
            }
        }
        changed
    }

    /// Marks the consent cache dirty so the next refresh rescans all capabilities.
    pub fn mark_dirty(&self) {
        self.dirty.store(true, Ordering::Release);
    }
}

fn arm_reg_notify(key: HKEY, event: windows_sys::Win32::Foundation::HANDLE) {
    // SAFETY: `key` has `KEY_NOTIFY` and `event` is a valid Win32 event handle.
    unsafe {
        let _ = RegNotifyChangeKeyValue(
            key,
            1,
            REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET | REG_NOTIFY_THREAD_AGNOSTIC,
            event,
            1,
        );
    }
}

/// Bounded WinRT `PackageManager` package display-name resolver (`512` entries, `60s`/`10min` TTL).
#[derive(Debug, Default)]
pub struct PrivacyConsumersHost {
    pkg_cache: Mutex<PackageCache>,
}

impl PrivacyConsumersHost {
    /// Creates an empty consumers host.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts or updates a package display name in the bounded cache.
    pub fn cache_package(&self, family: &str, display: &str, now_sec: i64) {
        self.pkg_cache.lock().insert(family, display, now_sec);
    }

    /// Queries the bounded cache for `family` at `now_sec`.
    #[must_use]
    pub fn query_package_cache(&self, family: &str, now_sec: i64) -> Option<String> {
        self.pkg_cache
            .lock()
            .get(family, now_sec)
            .map(str::to_owned)
    }

    /// Resolves a UWP package display name using cache first, falling back to WinRT `PackageManager`.
    #[must_use]
    pub fn resolve_package_display(&self, family: &str, now_sec: i64) -> String {
        if let Some(hit) = self.query_package_cache(family, now_sec) {
            return hit;
        }
        let resolved = lookup_winrt_package_display(family).unwrap_or_else(|| {
            let (s, l) = normalize_app_name_slice_utf8(family);
            family[s..s + l].to_owned()
        });
        self.cache_package(family, &resolved, now_sec);
        resolved
    }
}

fn lookup_winrt_package_display(family: &str) -> Option<String> {
    let pm = PackageManager::new().ok()?;
    let empty = HSTRING::new();
    let pkgs = pm
        .FindPackagesByUserSecurityIdPackageFamilyName(&empty, &HSTRING::from(family))
        .ok()?;
    for pkg in pkgs {
        if let Ok(name) = pkg.DisplayName() {
            let s = name.to_string_lossy();
            if !s.trim().is_empty() {
                return Some(s);
            }
        }
    }
    None
}

/// `CoreAudio` capture session probe (stored inside `ImmortalRegistry` to avoid Loader Lock hazards).
pub struct MicProbeHost {
    last_pid: Mutex<u32>,
    gate: Mutex<MicrophoneActivityGate>,
}

impl Default for MicProbeHost {
    fn default() -> Self {
        Self::new()
    }
}

impl MicProbeHost {
    /// Creates an idle microphone probe with canonical `0.005` peak threshold and `2.5s` hold.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            last_pid: Mutex::new(0),
            gate: Mutex::new(MicrophoneActivityGate::new(
                MICROPHONE_SIGNAL_THRESHOLD,
                MICROPHONE_HOLD_TICKS,
            )),
        }
    }

    /// Clears tracked PID and resets gate hold state.
    pub fn clear(&self) {
        *self.last_pid.lock() = 0;
        self.gate.lock().reset();
    }

    /// Rebinds and samples `CoreAudio` capture peak in a single COM session pass.
    #[must_use]
    pub fn rebuild_and_sample(
        &self,
        candidate_pids: &[u32],
        now_utc_ticks: i64,
        has_candidate: bool,
    ) -> (bool, f32) {
        let (matched, peak) = if has_candidate && !candidate_pids.is_empty() {
            find_and_sample_mic_peak(candidate_pids)
        } else {
            (0, 0.0)
        };
        *self.last_pid.lock() = matched;
        let presence = if has_candidate && matched != 0 {
            MicGatePresence::ActiveCandidate
        } else {
            MicGatePresence::Inactive
        };
        let active = self.gate.lock().evaluate(presence, peak, now_utc_ticks);
        (active, peak)
    }

    /// Rebinds to the active `CoreAudio` capture session matching `candidate_pids`.
    pub fn rebuild(&self, candidate_pids: &[u32]) -> u32 {
        let matched = find_active_mic_session_pid(candidate_pids);
        *self.last_pid.lock() = matched;
        matched
    }

    /// Returns the currently bound process ID (`0` if none).
    #[must_use]
    pub fn process_id(&self) -> u32 {
        *self.last_pid.lock()
    }

    /// Samples `CoreAudio` peak meter for the currently bound PID and evaluates [`MicrophoneActivityGate`].
    #[must_use]
    pub fn sample(&self, now_utc_ticks: i64, has_candidate: bool) -> (bool, f32) {
        let pid = *self.last_pid.lock();
        let (has_session, peak) = if pid != 0 && has_candidate {
            sample_coreaudio_capture_peak(pid)
        } else {
            (false, 0.0)
        };
        let presence = if has_candidate && has_session {
            MicGatePresence::ActiveCandidate
        } else {
            MicGatePresence::Inactive
        };
        let active = self.gate.lock().evaluate(presence, peak, now_utc_ticks);
        (active, peak)
    }
}

struct ComScope {
    needs_uninit: bool,
}

impl ComScope {
    fn enter() -> Option<Self> {
        // SAFETY: Initialize COM MTA; if caller thread is already STA (`RPC_E_CHANGED_MODE`),
        // succeed without re-initializing or matching `CoUninitialize`.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            return Some(Self { needs_uninit: true });
        }
        (hr.0 == RPC_E_CHANGED_MODE).then_some(Self {
            needs_uninit: false,
        })
    }
}

impl Drop for ComScope {
    fn drop(&mut self) {
        if self.needs_uninit {
            // SAFETY: Balanced `CoUninitialize` for our own `CoInitializeEx`.
            unsafe { CoUninitialize() };
        }
    }
}

fn find_and_sample_mic_peak(candidate_pids: &[u32]) -> (u32, f32) {
    let Some(_com) = ComScope::enter() else {
        return (0, 0.0);
    };
    let mut matched_pid = 0u32;
    let mut max_peak = 0.0f32;
    visit_capture_sessions(|ctrl, session_pid| {
        if matched_pid == 0 && candidate_pids.contains(&session_pid) {
            matched_pid = session_pid;
        }
        if matched_pid != 0
            && session_pid == matched_pid
            && let Ok(meter) = ctrl.cast::<IAudioMeterInformation>()
            // SAFETY: `meter` is a live COM `IAudioMeterInformation` pointer on an initialized COM thread.
            && let Ok(val) = unsafe { meter.GetPeakValue() }
            && val.is_finite()
        {
            max_peak = max_peak.max(val);
        }
        false
    });
    (matched_pid, max_peak)
}

fn find_active_mic_session_pid(candidate_pids: &[u32]) -> u32 {
    if candidate_pids.is_empty() {
        return 0;
    }
    let Some(_com) = ComScope::enter() else {
        return 0;
    };
    let mut found = 0u32;
    visit_capture_sessions(|_ctrl, session_pid| {
        if candidate_pids.contains(&session_pid) {
            found = session_pid;
            return true;
        }
        false
    });
    found
}

fn sample_coreaudio_capture_peak(target_pid: u32) -> (bool, f32) {
    let Some(_com) = ComScope::enter() else {
        return (false, 0.0);
    };
    let mut active_session = false;
    let mut max_peak = 0.0f32;
    visit_capture_sessions(|ctrl, pid| {
        if pid == target_pid {
            active_session = true;
            if let Ok(meter) = ctrl.cast::<IAudioMeterInformation>()
                // SAFETY: `meter` is a live COM `IAudioMeterInformation` pointer on an initialized COM thread.
                && let Ok(val) = unsafe { meter.GetPeakValue() }
                && val.is_finite()
            {
                max_peak = max_peak.max(val);
            }
        }
        false
    });
    (active_session, max_peak)
}

fn visit_capture_sessions<F>(mut visitor: F)
where
    F: FnMut(&IAudioSessionControl2, u32) -> bool,
{
    let Some(sessions) = open_capture_session_enumerator() else {
        return;
    };
    // SAFETY: `sessions` is a live `IAudioSessionEnumerator` COM interface.
    let Ok(count) = (unsafe { sessions.GetCount() }) else {
        return;
    };
    for idx in 0..count {
        // SAFETY: `idx` is bounded by `count` returned by `GetCount`.
        let Ok(ctrl) = (unsafe { sessions.GetSession(idx) }) else {
            continue;
        };
        let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
            continue;
        };
        // SAFETY: `ctrl2` is a live `IAudioSessionControl2` interface.
        if unsafe { ctrl2.GetState() } != Ok(AudioSessionStateActive) {
            continue;
        }
        // SAFETY: `ctrl2` is a live `IAudioSessionControl2` interface.
        let pid = unsafe { ctrl2.GetProcessId() }.unwrap_or(0);
        if visitor(&ctrl2, pid) {
            break;
        }
    }
}

fn open_capture_session_enumerator() -> Option<IAudioSessionEnumerator> {
    // SAFETY: Standard `CoreAudio` `IMMDeviceEnumerator` -> `IAudioSessionEnumerator` traversal on initialized COM thread.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eCapture, eMultimedia)
            .ok()?;
        let mgr = device
            .Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)
            .ok()?;
        mgr.GetSessionEnumerator().ok()
    }
}

/// Snapshot returned by `vn_privacy_snapshot_state`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(
    clippy::struct_excessive_bools,
    reason = "JSON wire DTO mirrors C# PrivacyIndicatorState with 4 independent indicator flags"
)]
pub struct PrivacyStateSnapshot {
    /// Whether privacy monitoring is enabled.
    pub is_enabled: bool,
    /// Active camera consumer names.
    pub camera_apps: Vec<String>,
    /// Active microphone consumer names.
    pub mic_apps: Vec<String>,
    /// Active screen-recording consumer names or overlay indicators.
    pub screen_apps: Vec<String>,
    /// Active location consumer names (`ConsentStore\location`).
    pub location_apps: Vec<String>,
    /// Whether any microphone audio signal is actively above threshold/hold.
    pub mic_signal_active: bool,
    /// Whether any active screen/window recorder (OBS, Bandicam, `FFmpeg`, `ConsentStore`) was detected.
    pub screen_recording_active: bool,
    /// Whether any location consumer is active.
    pub location_in_use: bool,
}

/// Recorder status flags returned by `vn_privacy_poll_recorders`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecorderPollResult {
    /// Bitmask (`bit0 = obs`, `bit1 = bandicam`, `bit2 = ffmpeg`, `bit3 = capture_overlay`).
    pub active_mask: u8,
}

impl RecorderPollResult {
    const BIT_OBS: u8 = 1 << 0;
    const BIT_BANDICAM: u8 = 1 << 1;
    const BIT_FFMPEG: u8 = 1 << 2;
    const BIT_OVERLAY: u8 = 1 << 3;

    /// Returns `true` if OBS Studio is recording.
    #[must_use]
    pub const fn obs_recording(self) -> bool {
        (self.active_mask & Self::BIT_OBS) != 0
    }

    /// Returns `true` if Bandicam is recording.
    #[must_use]
    pub const fn bandicam_recording(self) -> bool {
        (self.active_mask & Self::BIT_BANDICAM) != 0
    }

    /// Returns `true` if `FFmpeg` screen capture is active.
    #[must_use]
    pub const fn ffmpeg_recording(self) -> bool {
        (self.active_mask & Self::BIT_FFMPEG) != 0
    }

    /// Returns `true` if a capture overlay window is visible.
    #[must_use]
    pub const fn capture_overlay_visible(self) -> bool {
        (self.active_mask & Self::BIT_OVERLAY) != 0
    }

    /// Returns `true` if any recorder or overlay bit is set.
    #[must_use]
    pub const fn any_active(self) -> bool {
        self.active_mask != 0
    }
}

/// Stateful incremental OBS Studio log reader preserving file identity and byte offset.
#[derive(Debug, Default)]
pub struct ObsIncrementalLog {
    path: PathBuf,
    file_id: u64,
    position: u64,
    tailer: ObsLogTailer,
}

impl ObsIncrementalLog {
    /// Resets file cursor and underlying parser flags.
    pub fn reset(&mut self) {
        self.path.clear();
        self.file_id = 0;
        self.position = 0;
        self.tailer.reset();
    }

    /// Returns `true` if OBS recording, streaming, or replay buffer is active.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.tailer.is_active()
    }
}

fn wide_z_to_utf8_stack<'a>(wide: &[u16], out: &'a mut [u8; 512]) -> &'a str {
    let mut pos = 0usize;
    for (&unit, byte) in wide.iter().zip(out.iter_mut()) {
        if unit == 0 || unit > 0x7f {
            break;
        }
        *byte = unit.to_le_bytes()[0];
        pos += 1;
    }
    for decoded in char::decode_utf16(wide[pos..].iter().copied().take_while(|&unit| unit != 0)) {
        let ch = decoded.unwrap_or(char::REPLACEMENT_CHARACTER);
        let len = ch.len_utf8();
        if pos + len > out.len() {
            break;
        }
        ch.encode_utf8(&mut out[pos..pos + len]);
        pos += len;
    }
    std::str::from_utf8(&out[..pos]).unwrap_or("")
}

fn mic_executable_stem(raw: &str) -> String {
    decode_non_packaged_path(raw)
        .as_deref()
        .map_or_else(|| strip_exe_suffix(raw).to_owned(), extract_file_stem)
}

#[derive(Default)]
struct PrivacyPollScratch {
    mic_pids: Vec<u32>,
    clipping_host_pids: Vec<u32>,
    capture_tool_pids: Vec<u32>,
    seen_ffmpeg_pids: Vec<u32>,
    ffmpeg_pid_cache: HashMap<u32, bool>,
    cmd_raw_buf: Vec<u8>,
    cmd_utf16_buf: Vec<u16>,
    obs_chunk_buf: Vec<u8>,
}

impl PrivacyPollScratch {
    fn begin_tick(&mut self) {
        self.mic_pids.clear();
        self.clipping_host_pids.clear();
        self.capture_tool_pids.clear();
        self.seen_ffmpeg_pids.clear();
    }

    fn eval_ffmpeg_pid(
        &mut self,
        pid: u32,
        probe: impl FnOnce(&mut Vec<u8>, &mut Vec<u16>) -> bool,
    ) -> bool {
        if let Some(&cached) = self.ffmpeg_pid_cache.get(&pid) {
            return cached;
        }
        let is_capture = probe(&mut self.cmd_raw_buf, &mut self.cmd_utf16_buf);
        if self.ffmpeg_pid_cache.len() >= MAX_FFMPEG_PID_CACHE {
            self.ffmpeg_pid_cache
                .retain(|k, _| self.seen_ffmpeg_pids.contains(k));
        }
        if self.ffmpeg_pid_cache.len() < MAX_FFMPEG_PID_CACHE {
            self.ffmpeg_pid_cache.insert(pid, is_capture);
        }
        is_capture
    }

    fn finish_tick(&mut self, has_obs: bool) {
        self.ffmpeg_pid_cache
            .retain(|pid, _| self.seen_ffmpeg_pids.contains(pid));
        if self.ffmpeg_pid_cache.is_empty() {
            if self.ffmpeg_pid_cache.capacity() > 16 {
                self.ffmpeg_pid_cache.shrink_to_fit();
            }
            if self.cmd_raw_buf.capacity() > 0 {
                self.cmd_raw_buf = Vec::new();
            }
            if self.cmd_utf16_buf.capacity() > 0 {
                self.cmd_utf16_buf = Vec::new();
            }
        } else if self.cmd_raw_buf.capacity() > MAX_CMD_RAW_CAP {
            self.cmd_raw_buf.clear();
            self.cmd_raw_buf.shrink_to_fit();
        }
        if !has_obs && self.obs_chunk_buf.capacity() > 0 {
            self.obs_chunk_buf = Vec::new();
        }
        shrink_vec_if_excess(&mut self.mic_pids, MAX_SCRATCH_PID_CAP);
        shrink_vec_if_excess(&mut self.clipping_host_pids, MAX_SCRATCH_PID_CAP);
        shrink_vec_if_excess(&mut self.capture_tool_pids, MAX_SCRATCH_PID_CAP);
        shrink_vec_if_excess(&mut self.seen_ffmpeg_pids, MAX_SCRATCH_PID_CAP);
    }

    fn release_idle(&mut self) {
        *self = Self::default();
    }
}

fn shrink_vec_if_excess<T>(buf: &mut Vec<T>, max_cap: usize) {
    if buf.capacity() > max_cap && buf.len() <= max_cap {
        buf.shrink_to_fit();
    }
}

fn inspect_process_entry(
    exe: &str,
    pid: u32,
    recorders: &mut [bool; 3],
    scratch: &mut PrivacyPollScratch,
    apps: &CollectedCapabilities,
) {
    if exe.eq_ignore_ascii_case("obs64.exe") || exe.eq_ignore_ascii_case("obs32.exe") {
        recorders[0] = true;
    } else if exe.eq_ignore_ascii_case("bdcam.exe") {
        recorders[1] = true;
    } else if exe.eq_ignore_ascii_case("ffmpeg.exe") {
        scratch.seen_ffmpeg_pids.push(pid);
        if !recorders[2] {
            recorders[2] = scratch.eval_ffmpeg_pid(pid, |raw_buf, utf16_buf| {
                read_process_command_line_with_scratch(pid, raw_buf, utf16_buf)
                    .is_some_and(|cmd| ffmpeg_is_screen_capture_command(&cmd))
            });
        }
    }
    let stem = strip_exe_suffix(exe);
    if stem.eq_ignore_ascii_case("screenclippinghost") {
        scratch.clipping_host_pids.push(pid);
    } else if is_capture_process_name(stem) {
        scratch.capture_tool_pids.push(pid);
    }
    if apps
        .mic_stems
        .iter()
        .chain(&apps.mic_apps)
        .any(|name| stem.eq_ignore_ascii_case(name) || contains_consumer_icase(stem, name))
    {
        scratch.mic_pids.push(pid);
    }
}

fn scan_recorders_and_mic_fast(
    scratch: &mut PrivacyPollScratch,
    apps: &CollectedCapabilities,
) -> [bool; 3] {
    let mut recorders = [false; 3];
    // SAFETY: `TH32CS_SNAPPROCESS` with pid `0` snapshots active process entries cleanly.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    let handle = OwnedWinHandle(raw);
    if handle.0.is_null() || handle.0 == INVALID_HANDLE_VALUE {
        return recorders;
    }
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(0),
        cntUsage: 0,
        th32ProcessID: 0,
        th32DefaultHeapID: 0,
        th32ModuleID: 0,
        cntThreads: 0,
        th32ParentProcessID: 0,
        pcPriClassBase: 0,
        dwFlags: 0,
        szExeFile: [0; 260],
    };
    // SAFETY: `entry.dwSize` equals `size_of::<PROCESSENTRY32W>()`.
    if unsafe { Process32FirstW(handle.0, &raw mut entry) } == 0 {
        return recorders;
    }
    let mut utf8_buf = [0u8; 512];
    loop {
        let exe = wide_z_to_utf8_stack(&entry.szExeFile, &mut utf8_buf);
        if !exe.is_empty() {
            inspect_process_entry(exe, entry.th32ProcessID, &mut recorders, scratch, apps);
        }
        // SAFETY: `entry` remains valid for subsequent Toolhelp iterations.
        if unsafe { Process32NextW(handle.0, &raw mut entry) } == 0 {
            break;
        }
    }
    recorders
}

fn poll_recorders_and_mic_fast(
    apps: &CollectedCapabilities,
    obs_log: &Mutex<ObsIncrementalLog>,
    scratch: &mut PrivacyPollScratch,
) -> RecorderPollResult {
    scratch.begin_tick();
    let [has_obs, has_bandicam, ffmpeg_recording] = scan_recorders_and_mic_fast(scratch, apps);
    let bandicam_recording = has_bandicam && is_bandicam_recording_locked();
    let capture_overlay_visible =
        detect_capture_overlay_window_fast(&scratch.clipping_host_pids, &scratch.capture_tool_pids);
    let obs_recording = if has_obs {
        poll_obs_latest_log(obs_log, &mut scratch.obs_chunk_buf)
    } else {
        let mut guard = obs_log.lock();
        if !guard.path.as_os_str().is_empty() || guard.position != 0 || guard.is_active() {
            guard.reset();
        }
        false
    };
    scratch.finish_tick(has_obs);
    let mut mask = 0u8;
    if obs_recording {
        mask |= RecorderPollResult::BIT_OBS;
    }
    if bandicam_recording {
        mask |= RecorderPollResult::BIT_BANDICAM;
    }
    if ffmpeg_recording {
        mask |= RecorderPollResult::BIT_FFMPEG;
    }
    if capture_overlay_visible {
        mask |= RecorderPollResult::BIT_OVERLAY;
    }
    RecorderPollResult { active_mask: mask }
}

fn find_latest_obs_log_path() -> Option<PathBuf> {
    let appdata = std::env::var("APPDATA").ok()?;
    let logs_dir = PathBuf::from(appdata).join("obs-studio").join("logs");
    let entries = std::fs::read_dir(logs_dir).ok()?;
    entries
        .filter_map(Result::ok)
        .filter(|e| {
            e.path()
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
        })
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            let mtime = meta.modified().ok()?;
            Some((mtime, e.path()))
        })
        .max_by_key(|(mtime, _)| *mtime)
        .map(|(_, path)| path)
}

fn poll_obs_latest_log(obs_log: &Mutex<ObsIncrementalLog>, chunk_buf: &mut Vec<u8>) -> bool {
    let Some(path) = find_latest_obs_log_path() else {
        obs_log.lock().reset();
        return false;
    };
    let wide = to_wide_null(&path.to_string_lossy());
    // SAFETY: `wide` is NUL-terminated UTF-16; sharing allows OBS to write/rotate concurrently.
    let raw = unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            ptr::null_mut(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return obs_log.lock().is_active();
    }
    let file = OwnedWinHandle(raw);
    let Some((file_id, length)) = query_open_file_identity(file.0) else {
        return obs_log.lock().is_active();
    };
    let mut guard = obs_log.lock();
    if guard.path != path || guard.file_id != file_id || length < guard.position {
        guard.tailer.reset();
        guard.position = 0;
        guard.file_id = file_id;
        guard.path = path;
    }
    if guard.position < length {
        read_obs_log_chunks(file.0, &mut guard, length, chunk_buf);
    }
    guard.is_active()
}

fn query_open_file_identity(handle: windows_sys::Win32::Foundation::HANDLE) -> Option<(u64, u64)> {
    // SAFETY: Plain zeroed POD struct filled by `GetFileInformationByHandle`.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let mut size: i64 = 0;
    // SAFETY: `handle` is a valid open file handle and output structs live on the stack.
    let ok = unsafe {
        GetFileInformationByHandle(handle, &raw mut info) != 0
            && GetFileSizeEx(handle, &raw mut size) != 0
    };
    if !ok || size < 0 {
        return None;
    }
    let file_id = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    let length = u64::try_from(size).ok()?;
    Some((file_id, length))
}

fn read_obs_log_chunks(
    handle: windows_sys::Win32::Foundation::HANDLE,
    obs_log: &mut ObsIncrementalLog,
    length: u64,
    buf: &mut Vec<u8>,
) {
    let Ok(seek_pos) = i64::try_from(obs_log.position) else {
        return;
    };
    // SAFETY: `handle` is open and `seek_pos` was validated non-negative and <= `length`.
    if unsafe { SetFilePointerEx(handle, seek_pos, ptr::null_mut(), FILE_BEGIN) } == 0 {
        return;
    }
    if buf.len() < OBS_READ_CHUNK_BYTES {
        buf.resize(OBS_READ_CHUNK_BYTES, 0);
    }
    while obs_log.position < length {
        let remaining = usize::try_from(length - obs_log.position).unwrap_or(buf.len());
        let to_read = u32::try_from(remaining.min(buf.len())).unwrap_or(u32::MAX);
        let mut read_bytes = 0u32;
        // SAFETY: `buf` provides `to_read` writable bytes and `read_bytes` receives count.
        if unsafe {
            ReadFile(
                handle,
                buf.as_mut_ptr(),
                to_read,
                &raw mut read_bytes,
                ptr::null_mut(),
            )
        } == 0
            || read_bytes == 0
        {
            break;
        }
        let n = usize::try_from(read_bytes).unwrap_or(0);
        obs_log.position = obs_log.position.saturating_add(u64::from(read_bytes));
        let _ = obs_log.tailer.feed(&buf[..n]);
    }
}

fn is_bandicam_recording_locked() -> bool {
    let Some(key) = open_reg_key(HKEY_CURRENT_USER, BANDICAM_OPTION_KEY, KEY_READ) else {
        return false;
    };
    let Some(raw_path) = reg_query_string(key.0, "sLatestRecordingFile") else {
        return false;
    };
    let Some(canonical_wide) = resolve_bandicam_recording_path(&raw_path) else {
        return false;
    };
    // SAFETY: `canonical_wide` is a validated NUL-terminated non-reparse regular file path.
    let handle = unsafe {
        CreateFileW(
            canonical_wide.as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ,
            ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        // SAFETY: Immediate `GetLastError` after failed `CreateFileW`.
        return unsafe { GetLastError() } == ERROR_SHARING_VIOLATION;
    }
    drop(OwnedWinHandle(handle));
    false
}

fn resolve_bandicam_recording_path(raw: &str) -> Option<Vec<u16>> {
    if raw.is_empty() || !bandicam_is_supported_output_path(raw) {
        return None;
    }
    let raw_wide = to_wide_null(raw);
    if raw_wide.len() < 4 || raw_wide.len() >= 32_768 {
        return None;
    }
    let drive_root = [raw_wide[0], u16::from(b':'), u16::from(b'\\'), 0u16];
    // SAFETY: `drive_root` is a 4-wchar NUL-terminated drive root path.
    let drive_type = unsafe { GetDriveTypeW(drive_root.as_ptr()) };
    if drive_type != DRIVE_FIXED && drive_type != DRIVE_REMOVABLE && drive_type != DRIVE_RAMDISK {
        return None;
    }
    let canonical = query_full_path_with_file_part(&raw_wide)?;
    if canonical.to_lowercase() != raw.to_lowercase() {
        return None;
    }
    let canonical_wide = to_wide_null(&canonical);
    // SAFETY: `canonical_wide` is NUL-terminated.
    let attrs = unsafe { GetFileAttributesW(canonical_wide.as_ptr()) };
    let forbidden = FILE_ATTRIBUTE_DIRECTORY
        | FILE_ATTRIBUTE_REPARSE_POINT
        | FILE_ATTRIBUTE_DEVICE
        | FILE_ATTRIBUTE_OFFLINE;
    (attrs != INVALID_FILE_ATTRIBUTES && (attrs & forbidden) == 0).then_some(canonical_wide)
}

fn query_full_path_with_file_part(raw_wide: &[u16]) -> Option<String> {
    let mut buf = vec![0u16; 512];
    let mut file_part: *mut u16 = ptr::null_mut();
    // SAFETY: `raw_wide` is NUL-terminated and `buf` receives canonical path + `file_part`.
    let mut written = unsafe {
        GetFullPathNameW(
            raw_wide.as_ptr(),
            u32::try_from(buf.len()).unwrap_or(512),
            buf.as_mut_ptr(),
            &raw mut file_part,
        )
    };
    if written as usize >= buf.len() && written < 32_768 {
        buf.resize(written as usize + 1, 0);
        // SAFETY: Resized `buf` fits kernel-reported length.
        written = unsafe {
            GetFullPathNameW(
                raw_wide.as_ptr(),
                u32::try_from(buf.len()).unwrap_or(0),
                buf.as_mut_ptr(),
                &raw mut file_part,
            )
        };
    }
    let n = usize::try_from(written).ok()?;
    // SAFETY: On success `GetFullPathNameW` sets `file_part` within `buf[..n]`.
    if n == 0 || n >= buf.len() || file_part.is_null() || unsafe { *file_part } == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..n]))
}

struct OverlayEnumCtx<'a> {
    screen_size: Option<(i32, i32)>,
    class_wide: [u16; 128],
    class_utf8: [u8; 512],
    clipping_host_pids: &'a [u32],
    capture_tool_pids: &'a [u32],
    found: bool,
}

fn detect_capture_overlay_window_fast(
    clipping_host_pids: &[u32],
    capture_tool_pids: &[u32],
) -> bool {
    let mut ctx = OverlayEnumCtx {
        screen_size: None,
        class_wide: [0; 128],
        class_utf8: [0; 512],
        clipping_host_pids,
        capture_tool_pids,
        found: false,
    };
    // SAFETY: `enum_overlay_proc` treats `lparam` strictly as `&mut OverlayEnumCtx` for the call duration.
    unsafe {
        let _ = EnumWindows(Some(enum_overlay_proc), ptr::from_mut(&mut ctx) as LPARAM);
    }
    ctx.found
}

unsafe extern "system" fn enum_overlay_proc(hwnd: HWND, lparam: LPARAM) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        enum_overlay_proc_inner(hwnd, lparam)
    }))
    .unwrap_or(0)
}

fn enum_overlay_proc_inner(hwnd: HWND, lparam: LPARAM) -> i32 {
    if lparam == 0 {
        return 0;
    }
    // SAFETY: Caller passes valid `&mut OverlayEnumCtx` in `lparam` during synchronous `EnumWindows`.
    let ctx = unsafe { &mut *(lparam as *mut OverlayEnumCtx<'_>) };
    // SAFETY: `IsWindowVisible` checks basic Win32 HWND visibility.
    if unsafe { IsWindowVisible(hwnd) } == 0 {
        return 1;
    }
    if is_capture_overlay_candidate(hwnd, ctx) && is_window_uncloaked(hwnd) {
        ctx.found = true;
        return 0;
    }
    1
}

fn is_capture_overlay_candidate(hwnd: HWND, ctx: &mut OverlayEnumCtx<'_>) -> bool {
    let cls_buf = &mut ctx.class_wide;
    // SAFETY: `cls_buf` accepts up to 128 UTF-16 code units.
    let cls_len = unsafe { GetClassNameW(hwnd, cls_buf.as_mut_ptr(), 128) };
    let Ok(cls_usize) = usize::try_from(cls_len) else {
        return false;
    };
    if cls_usize == 0 {
        return false;
    }
    let class_name = wide_z_to_utf8_stack(
        &cls_buf[..cls_usize.min(cls_buf.len())],
        &mut ctx.class_utf8,
    );
    if is_capture_overlay(class_name, "", false) {
        return true;
    }
    if ctx.clipping_host_pids.is_empty() && ctx.capture_tool_pids.is_empty() {
        return false;
    }
    let mut pid = 0u32;
    // SAFETY: `pid` receives owning process ID for `hwnd`.
    let _ = unsafe { GetWindowThreadProcessId(hwnd, &raw mut pid) };
    ctx.clipping_host_pids.contains(&pid)
        || (ctx.capture_tool_pids.contains(&pid) && is_borderless_fullscreen(hwnd, ctx))
}

fn is_window_uncloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: Query `DWMWA_CLOAKED` into 4-byte `cloaked`.
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED.cast_unsigned(),
            ptr::from_mut(&mut cloaked).cast(),
            4,
        )
    };
    !(hr >= 0 && cloaked != 0)
}

fn is_borderless_fullscreen(hwnd: HWND, ctx: &mut OverlayEnumCtx<'_>) -> bool {
    let (screen_w, screen_h) = *ctx.screen_size.get_or_insert_with(|| {
        // SAFETY: Both constants query the primary screen dimensions.
        unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }
    });
    if screen_w <= 0 || screen_h <= 0 {
        return false;
    }
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: `rc` is a valid stack `RECT`.
    (unsafe { GetWindowRect(hwnd, &raw mut rc) } != 0)
        && (rc.right - rc.left) >= screen_w - 4
        && (rc.bottom - rc.top) >= screen_h - 4
}

struct PrivacyInner {
    enabled: AtomicBool,
    active_poll_ms: u32,
    consent_cache: PrivacyConsentCacheHost,
    consumers: PrivacyConsumersHost,
    usage_cache: Mutex<CapabilityUsageCache>,
    mic_probe: MicProbeHost,
    obs_log: Mutex<ObsIncrementalLog>,
    poll_scratch: Mutex<PrivacyPollScratch>,
    last_snapshot: Mutex<PrivacyStateSnapshot>,
    events: Arc<EventQueue<M05Event>>,
    wake: Arc<Notify>,
}

#[derive(Default)]
struct CollectedCapabilities {
    mic_apps: Vec<String>,
    mic_stems: Vec<String>,
    camera_apps: Vec<String>,
    screen_apps: Vec<String>,
    location_apps: Vec<String>,
}

impl PrivacyInner {
    fn snapshot_and_emit(&self) -> PrivacyStateSnapshot {
        if !self.enabled.load(Ordering::Acquire) {
            return PrivacyStateSnapshot::default();
        }
        let now_ticks = utc_now_dotnet_ticks();
        let now_ms = unix_now_ms();
        let reg_changed = self.consent_cache.check_and_rearm();

        let mut collected = self.collect_capability_apps(reg_changed, now_ms, now_ticks);
        let mut scratch = self.poll_scratch.lock();
        let rec = poll_recorders_and_mic_fast(&collected, &self.obs_log, &mut scratch);
        append_recorder_names(&mut collected.screen_apps, rec);

        let (mic_signal_active, _) = self.mic_probe.rebuild_and_sample(
            &scratch.mic_pids,
            now_ticks,
            !collected.mic_apps.is_empty(),
        );
        drop(scratch);
        let screen_recording_active = !collected.screen_apps.is_empty() || rec.any_active();
        let location_in_use = !collected.location_apps.is_empty();

        let snap = PrivacyStateSnapshot {
            is_enabled: true,
            camera_apps: collected.camera_apps,
            mic_apps: collected.mic_apps,
            screen_apps: collected.screen_apps,
            location_apps: collected.location_apps,
            mic_signal_active,
            screen_recording_active,
            location_in_use,
        };
        self.publish_snapshot_if_changed(&snap);
        snap
    }

    fn publish_snapshot_if_changed(&self, snap: &PrivacyStateSnapshot) {
        let mut last = self.last_snapshot.lock();
        if *last != *snap {
            *last = snap.clone();
            let _ = self.events.push(M05Event::PrivacyChanged(snap.clone()));
        }
    }

    fn collect_capability_apps(
        &self,
        reg_changed: bool,
        now_ms: i64,
        utc_now_ticks: i64,
    ) -> CollectedCapabilities {
        let now_sec = now_ms / 1_000;
        let mut cache = self.usage_cache.lock();
        let Ok(slots) = cache.get_snapshot(reg_changed, now_ms, |cap_name| {
            Ok(scan_capability_usages(
                cap_name,
                utc_now_ticks,
                now_sec,
                &self.consumers,
            ))
        }) else {
            return CollectedCapabilities::default();
        };
        let mic_apps = merge_capability_names(&slots[0]);
        let mic_stems = slots[0]
            .iter()
            .map(|usage| mic_executable_stem(&usage.raw_name))
            .collect();
        let camera_apps = merge_capability_names(&slots[1]);
        let screen_apps = merge_screen_slots(&slots[2], &slots[3]);
        let location_apps = merge_capability_names(&slots[4]);
        CollectedCapabilities {
            mic_apps,
            mic_stems,
            camera_apps,
            screen_apps,
            location_apps,
        }
    }
}

fn merge_screen_slots(prog: &[CapabilityUsage], borderless: &[CapabilityUsage]) -> Vec<String> {
    match (prog.is_empty(), borderless.is_empty()) {
        (true, true) => Vec::new(),
        (false, true) => merge_capability_names(prog),
        (true, false) => merge_capability_names(borderless),
        (false, false) => {
            let mut combined = Vec::with_capacity(prog.len() + borderless.len());
            combined.extend_from_slice(prog);
            combined.extend_from_slice(borderless);
            merge_capability_names(&combined)
        }
    }
}

/// High-level Win32 actor host behind `PrivacyMonitorHandle`.
pub struct PrivacyMonitorHost {
    inner: Arc<PrivacyInner>,
    cancel: Arc<ActorCancel>,
    worker_abort: Mutex<Option<AbortHandle>>,
}

impl Default for PrivacyMonitorHost {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for PrivacyMonitorHost {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(abort) = self.worker_abort.lock().take() {
            abort.abort();
        }
    }
}

impl PrivacyMonitorHost {
    /// Creates an inactive privacy monitor host with default `1000 ms` active polling.
    #[must_use]
    pub fn new() -> Self {
        Self::for_session(0, 1_000)
    }

    /// Creates an inactive privacy monitor host wired to `session`'s event queue.
    #[must_use]
    pub fn for_session(session: i64, active_poll_ms: u32) -> Self {
        let poll_ms = if active_poll_ms == 0 {
            1_000
        } else {
            active_poll_ms.clamp(250, 10_000)
        };
        Self {
            inner: Arc::new(PrivacyInner {
                enabled: AtomicBool::new(false),
                active_poll_ms: poll_ms,
                consent_cache: PrivacyConsentCacheHost::new(),
                consumers: PrivacyConsumersHost::new(),
                usage_cache: Mutex::new(CapabilityUsageCache::default()),
                mic_probe: MicProbeHost::new(),
                obs_log: Mutex::new(ObsIncrementalLog::default()),
                poll_scratch: Mutex::new(PrivacyPollScratch::default()),
                last_snapshot: Mutex::new(PrivacyStateSnapshot::default()),
                events: acquire_m05_session_queue(session),
                wake: Arc::new(Notify::new()),
            }),
            cancel: Arc::new(ActorCancel::new()),
            worker_abort: Mutex::new(None),
        }
    }

    /// Returns the session [`EventQueue<M05Event>`] associated with this host.
    #[must_use]
    pub fn events(&self) -> &Arc<EventQueue<M05Event>> {
        &self.inner.events
    }

    /// Enables or pauses the background privacy monitor loop.
    pub fn set_enabled(&self, enabled: bool) {
        self.inner.enabled.store(enabled, Ordering::Release);
        if enabled {
            self.inner.consent_cache.mark_dirty();
            if self.worker_abort.lock().is_some() {
                self.inner.wake.notify_one();
            } else {
                self.try_schedule_restart();
            }
        } else {
            self.inner.mic_probe.clear();
            self.inner.obs_log.lock().reset();
            self.inner.poll_scratch.lock().release_idle();
            let mut last = self.inner.last_snapshot.lock();
            if *last != PrivacyStateSnapshot::default() {
                *last = PrivacyStateSnapshot::default();
                let _ = self
                    .inner
                    .events
                    .push(M05Event::PrivacyChanged(PrivacyStateSnapshot::default()));
            }
        }
    }

    /// Schedules the cancel-safe privacy background actor loop.
    pub fn try_schedule_restart(&self) {
        let mut guard = self.worker_abort.lock();
        if guard.is_some() || self.cancel.is_cancelled() {
            return;
        }
        let Ok(rt) = shared_runtime() else {
            return;
        };
        let inner = Arc::clone(&self.inner);
        let cancel = Arc::clone(&self.cancel);
        let handle = rt.spawn(run_privacy_actor(inner, cancel));
        *guard = Some(handle.abort_handle());
    }

    /// Refreshes and returns the latest [`PrivacyStateSnapshot`] if enabled.
    #[must_use]
    pub fn snapshot_state(&self) -> PrivacyStateSnapshot {
        self.inner.snapshot_and_emit()
    }
}

fn is_privacy_snapshot_active(s: &PrivacyStateSnapshot) -> bool {
    !s.camera_apps.is_empty()
        || !s.mic_apps.is_empty()
        || !s.screen_apps.is_empty()
        || s.mic_signal_active
        || s.screen_recording_active
        || s.location_in_use
}

async fn run_privacy_actor(inner: Arc<PrivacyInner>, cancel: Arc<ActorCancel>) {
    let cancel_notify = cancel.notifier();
    let wake_notify = Arc::clone(&inner.wake);
    while !cancel.is_cancelled() {
        if !inner.enabled.load(Ordering::Acquire) {
            tokio::select! {
                () = cancel_notify.notified() => break,
                () = wake_notify.notified() => continue,
            }
        }
        let inner_bg = Arc::clone(&inner);
        let active = tokio::task::spawn_blocking(move || {
            is_privacy_snapshot_active(&inner_bg.snapshot_and_emit())
        })
        .await
        .unwrap_or(false);
        let delay_ms = if active {
            u64::from(inner.active_poll_ms)
        } else {
            2_000
        };
        if cancel.is_cancelled() {
            break;
        }
        tokio::select! {
            () = cancel_notify.notified() => break,
            () = wake_notify.notified() => {}
            () = tokio::time::sleep(Duration::from_millis(delay_ms)) => {}
        }
    }
}

fn unix_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0))
}

fn scan_capability_usages(
    cap_name: &str,
    utc_now_ticks: i64,
    now_sec: i64,
    consumers: &PrivacyConsumersHost,
) -> Vec<CapabilityUsage> {
    let is_mic = cap_name.eq_ignore_ascii_case("microphone");
    let is_screen = cap_name.eq_ignore_ascii_case("graphicsCaptureProgrammatic")
        || cap_name.eq_ignore_ascii_case("graphicsCaptureWithoutBorder");
    let raw_entries = scan_consent_store(cap_name);
    let mut parsed = Vec::with_capacity(raw_entries.len());
    for entry in raw_entries {
        if (is_mic && is_ignored_mic_consumer(&entry.app_name))
            || (is_screen && is_self_consumer(&entry.app_name))
        {
            continue;
        }
        if !has_min_active_duration(entry.last_used_start_file_time, utc_now_ticks, 0) {
            continue;
        }
        let display = consumers.resolve_package_display(&entry.app_name, now_sec);
        parsed.push(CapabilityUsage {
            raw_name: entry.app_name,
            display_name: display,
            last_start_file_time: entry.last_used_start_file_time,
        });
    }
    parsed
}

fn is_self_consumer(raw_consumer: &str) -> bool {
    is_self_consumer_with_exe(raw_consumer, cached_current_exe_path())
}

/// Returns `true` when `raw_consumer` identifies this running V-Notch executable.
#[must_use]
pub fn is_self_consumer_with_exe(raw_consumer: &str, current_exe: Option<&str>) -> bool {
    let Some(decoded) = decode_non_packaged_path(raw_consumer) else {
        return false;
    };
    current_exe.is_some_and(|exe| exe.eq_ignore_ascii_case(&decoded))
}

fn cached_current_exe_path() -> Option<&'static str> {
    static CURRENT_EXE: OnceLock<Option<String>> = OnceLock::new();
    CURRENT_EXE
        .get_or_init(|| {
            std::env::current_exe()
                .ok()
                .map(|path| normalize_win_executable_path(&path.to_string_lossy()))
                .filter(|path| !path.is_empty())
        })
        .as_deref()
}

fn is_ignored_mic_consumer(raw_consumer: &str) -> bool {
    is_ignored_mic_consumer_with_services(raw_consumer, cached_normalized_service_paths())
}

/// Evaluates whether a raw `ConsentStore` consumer key is an ignored mic daemon/service.
#[must_use]
pub fn is_ignored_mic_consumer_with_services(
    raw_consumer: &str,
    normalized_service_paths: &[String],
) -> bool {
    let decoded = decode_non_packaged_path(raw_consumer);
    let proc_name = decoded.as_deref().map_or_else(
        || {
            let (s, l) = normalize_app_name_slice_utf8(raw_consumer);
            strip_exe_suffix(&raw_consumer[s..s + l]).to_owned()
        },
        extract_file_stem,
    );
    if is_ignored_mic_process(&proc_name) {
        return true;
    }
    let Some(ref exe_path) = decoded else {
        return false;
    };
    normalized_service_paths
        .iter()
        .any(|svc| svc.eq_ignore_ascii_case(exe_path))
}

/// Decodes a `NonPackaged` `#`-delimited executable path into a normalized Win32 path.
#[must_use]
pub fn decode_non_packaged_path(raw_consumer: &str) -> Option<String> {
    if raw_consumer.trim().is_empty() || !raw_consumer.contains('#') {
        return None;
    }
    let replaced = raw_consumer.replace('#', "\\");
    Some(normalize_win_executable_path(&replaced))
}

fn cached_normalized_service_paths() -> &'static [String] {
    static NORMALIZED: OnceLock<Vec<String>> = OnceLock::new();
    NORMALIZED.get_or_init(|| {
        let mut out: Vec<String> = cached_service_image_paths()
            .iter()
            .map(|raw| normalize_win_executable_path(extract_service_exe_token(raw)))
            .filter(|s| !s.is_empty())
            .collect();
        out.shrink_to_fit();
        out
    })
}

fn extract_service_exe_token(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(after_quote) = trimmed.strip_prefix('"') {
        return after_quote.split('"').next().unwrap_or("");
    }
    if let Some(idx) = trimmed
        .as_bytes()
        .windows(4)
        .position(|w| w.eq_ignore_ascii_case(b".exe"))
    {
        return &trimmed[..idx + 4];
    }
    trimmed.split_whitespace().next().unwrap_or("")
}

fn normalize_win_executable_path(path: &str) -> String {
    let trimmed = path.trim().trim_matches('"');
    let mut expanded = expand_env_vars(trimmed).replace('/', "\\");
    if expanded
        .as_bytes()
        .get(..12)
        .is_some_and(|p| p.eq_ignore_ascii_case(br"\SystemRoot\"))
    {
        let win_dir = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
        expanded = format!("{}\\{}", win_dir.trim_end_matches('\\'), &expanded[12..]);
    }
    let unc = expanded.starts_with(r"\\");
    let mut clean = String::with_capacity(expanded.len());
    for (idx, ch) in expanded.chars().enumerate() {
        if ch == '\\' && clean.ends_with('\\') && !(unc && idx == 1) {
            continue;
        }
        clean.push(ch);
    }
    clean.trim_end_matches('\\').to_owned()
}

fn expand_env_vars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let var_name = &after[..end];
        if let Ok(val) = std::env::var(var_name) {
            out.push_str(&val);
        } else {
            out.push('%');
            out.push_str(var_name);
            out.push('%');
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn extract_file_stem(path: &str) -> String {
    let base = path.rsplit(['\\', '/']).next().unwrap_or(path);
    strip_exe_suffix(base).to_owned()
}

fn strip_exe_suffix(name: &str) -> &str {
    let bytes = name.as_bytes();
    if let Some(tail) = bytes.len().checked_sub(4).and_then(|s| bytes.get(s..))
        && tail.eq_ignore_ascii_case(b".exe")
    {
        &name[..bytes.len() - 4]
    } else {
        name
    }
}

fn merge_capability_names(items: &[CapabilityUsage]) -> Vec<String> {
    if items.is_empty() {
        return Vec::new();
    }
    let active_refs: Vec<ActiveAppItem<'_>> = items
        .iter()
        .map(|c| ActiveAppItem {
            name: c.display_name.as_str(),
            last_start_file_time: c.last_start_file_time,
        })
        .collect();
    merge_active_apps(&active_refs, true)
        .into_iter()
        .map(|i| items[i].display_name.clone())
        .collect()
}

fn append_recorder_names(screen_apps: &mut Vec<String>, rec: RecorderPollResult) {
    for (active, label) in [
        (rec.obs_recording(), "OBS Studio"),
        (rec.bandicam_recording(), "Bandicam"),
        (rec.ffmpeg_recording(), "FFmpeg"),
    ] {
        if active && !screen_apps.iter().any(|s| s.eq_ignore_ascii_case(label)) {
            screen_apps.push(label.to_owned());
        }
    }
}

/// Returns current UTC timestamp in .NET `DateTime.Ticks` (`100 ns` since `0001-01-01`).
#[must_use]
pub fn utc_now_dotnet_ticks() -> i64 {
    let unix_100ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_nanos() / 100).unwrap_or(0));
    WIN_TICKS_AT_UNIX_EPOCH + 504_911_232_000_000_000 + unix_100ns
}

#[cfg(test)]
mod self_capture_tests {
    use super::{MAX_FFMPEG_PID_CACHE, PrivacyPollScratch, is_self_consumer_with_exe};

    #[test]
    fn privacy_names_stop_at_nul_and_keep_non_ascii_characters() {
        let mut out = [0u8; 512];
        for name in ["obs64.exe", "Máy🎤.exe", "ScreenClippingHost", ""] {
            let wide: Vec<_> = name.encode_utf16().chain([0, 65]).collect();
            assert_eq!(super::wide_z_to_utf8_stack(&wide, &mut out), name);
        }
        assert_eq!(
            super::wide_z_to_utf8_stack(&[65, 0xd800, 66], &mut out),
            "A\u{fffd}B"
        );
        let mut long = [65u16; 512];
        long[511] = 0x20ac;
        assert_eq!(super::wide_z_to_utf8_stack(&long, &mut out).len(), 511);
    }

    #[test]
    fn mic_detection_matches_both_executable_stems_and_display_names() {
        let apps = super::CollectedCapabilities {
            mic_stems: vec![super::mic_executable_stem("C:#Apps#VoiceApp.EXE")],
            mic_apps: vec!["Studio".to_owned()],
            ..Default::default()
        };
        let mut scratch = PrivacyPollScratch::default();
        let mut recorders = [false; 3];
        for (exe, pid) in [("voiceapp.exe", 1), ("MyStudio.exe", 2), ("other.exe", 3)] {
            super::inspect_process_entry(exe, pid, &mut recorders, &mut scratch, &apps);
        }
        assert_eq!(scratch.mic_pids, [1, 2]);
    }

    #[test]
    fn self_consumer_excludes_current_vnotch_executable_only() {
        let exe = Some(r"C:\Program Files\V-Notch\V-Notch.exe");
        assert!(is_self_consumer_with_exe(
            "C:#Program Files#V-Notch#V-Notch.exe",
            exe
        ));
        assert!(is_self_consumer_with_exe(
            "c:#program files#v-notch#v-notch.exe",
            exe
        ));
        assert!(!is_self_consumer_with_exe(
            "C:#Program Files#obs-studio#bin#64bit#obs64.exe",
            exe
        ));
        assert!(!is_self_consumer_with_exe(
            "Microsoft.ScreenSketch_8wekyb3d8bbwe",
            exe
        ));
    }

    #[test]
    fn privacy_poll_scratch_caches_ffmpeg_pids_prunes_exited_and_bounds_growth() {
        let mut scratch = PrivacyPollScratch::default();
        let mut probes = 0usize;

        scratch.begin_tick();
        scratch.seen_ffmpeg_pids.push(4242);
        assert!(scratch.eval_ffmpeg_pid(4242, |raw, utf16| {
            probes += 1;
            raw.resize(4096, 1);
            utf16.resize(32, 1);
            true
        }));
        scratch.finish_tick(false);
        assert_eq!(probes, 1);

        // Second tick for the same live PID reuses cache with zero probe calls.
        scratch.begin_tick();
        scratch.seen_ffmpeg_pids.push(4242);
        assert!(scratch.eval_ffmpeg_pid(4242, |_, _| {
            probes += 1;
            false
        }));
        scratch.finish_tick(false);
        assert_eq!(probes, 1);

        // Once the PID exits, cache and command-line scratch buffers release promptly.
        scratch.begin_tick();
        scratch.finish_tick(false);
        assert!(scratch.ffmpeg_pid_cache.is_empty());
        assert_eq!(scratch.cmd_raw_buf.capacity(), 0);
        assert_eq!(scratch.cmd_utf16_buf.capacity(), 0);

        // Cache stays bounded at MAX_FFMPEG_PID_CACHE.
        scratch.begin_tick();
        for pid in 1..=(u32::try_from(MAX_FFMPEG_PID_CACHE).unwrap_or(64) + 16) {
            scratch.seen_ffmpeg_pids.push(pid);
            let _ = scratch.eval_ffmpeg_pid(pid, |_, _| false);
        }
        assert!(scratch.ffmpeg_pid_cache.len() <= MAX_FFMPEG_PID_CACHE);
    }
}
