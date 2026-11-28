//! Win32 Privacy `ConsentStore`, Toolhelp32/`NtQueryInformationProcess`, `CoreAudio` `MicProbe`, and recorder polling.

use std::collections::HashMap;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::task::AbortHandle;
use vnotch_core::privacy::{
    ActiveAppItem, CapabilityUsage, CapabilityUsageCache, MICROPHONE_HOLD_TICKS,
    MICROPHONE_SIGNAL_THRESHOLD, MicGatePresence, MicrophoneActivityGate, ObsLogTailer,
    bandicam_is_supported_output_path, ffmpeg_is_screen_capture_command, has_min_active_duration,
    is_capture_overlay, is_ignored_mic_process, merge_active_apps, normalize_app_name_slice_utf8,
};

const MAX_PACKAGE_CACHE_ENTRIES: usize = 512;
const PACKAGE_HIT_TTL_SEC: i64 = 600;
const PACKAGE_MISS_TTL_SEC: i64 = 60;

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

    fn clear(&mut self) {
        self.entries.clear();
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
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::core::{HSTRING, Interface};
use windows_sys::Wdk::System::Threading::{
    NtQueryInformationProcess, ProcessCommandLineInformation,
};
use windows_sys::Win32::Foundation::{
    ERROR_SUCCESS, HWND, LPARAM, RECT, RPC_E_CHANGED_MODE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_NOTIFY, KEY_READ, REG_BINARY, REG_EXPAND_SZ,
    REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_THREAD_AGNOSTIC, REG_QWORD, REG_SZ, RegEnumKeyExW,
    RegNotifyChangeKeyValue, RegOpenKeyExW, RegQueryValueExW,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetSystemMetrics, GetWindowRect, GetWindowThreadProcessId,
    IsWindowVisible, SM_CXSCREEN, SM_CYSCREEN,
};

use super::{ActorCancel, OwnedRegKey, OwnedWinHandle, from_wide_z, shared_runtime, to_wide_null};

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
    if pid == 0 {
        return None;
    }
    // SAFETY: Request limited query access for `pid`; handle closed by `OwnedWinHandle`.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return None;
    }
    let proc_handle = OwnedWinHandle(raw);
    let buf = query_command_line_buffer(proc_handle.0)?;
    decode_unicode_string_buffer(&buf)
}

fn query_command_line_buffer(
    proc_handle: windows_sys::Win32::Foundation::HANDLE,
) -> Option<Vec<u8>> {
    let mut needed = 0u32;
    let mut buf = vec![0u8; 4096];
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
    (status >= 0 && buf.len() >= size_of::<UnicodeStringHeader>()).then_some(buf)
}

fn decode_unicode_string_buffer(buf: &[u8]) -> Option<String> {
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
    let mut units = Vec::with_capacity(u16_count);
    for chunk in buf[offset..offset + u16_count * 2].as_chunks::<2>().0 {
        units.push(u16::from_le_bytes(*chunk));
    }
    Some(String::from_utf16_lossy(&units))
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
        out
    })
}

/// Scans Windows `ConsentStore\<capability>` for currently active consumers.
#[must_use]
pub fn scan_consent_store(capability: &str) -> Vec<ConsentEntry> {
    let subkey = format!(r"{CONSENT_ROOT}\{capability}");
    let Some(root) = open_reg_key(HKEY_CURRENT_USER, &subkey, KEY_READ) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry_name in reg_enum_subkeys(root.0) {
        if entry_name.eq_ignore_ascii_case("NonPackaged") {
            if let Some(np) = open_reg_key(root.0, &entry_name, KEY_READ) {
                for np_name in reg_enum_subkeys(np.0) {
                    if let Some(item_key) = open_reg_key(np.0, &np_name, KEY_READ) {
                        collect_consent_item(&np_name, item_key.0, &mut out);
                    }
                }
            }
        } else if let Some(item_key) = open_reg_key(root.0, &entry_name, KEY_READ) {
            collect_consent_item(&entry_name, item_key.0, &mut out);
        }
    }
    out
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

/// Event-driven registry change watcher for Windows Privacy `ConsentStore`.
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
    /// Opens the 5 capability `ConsentStore` keys and arms async registry notifications.
    #[must_use]
    pub fn new() -> Self {
        let mut keys = Vec::new();
        let mut events = Vec::new();
        for &(_, sub) in &CAP_SUBKEYS {
            let path = format!(r"{CONSENT_ROOT}\{sub}");
            if let Some(key) = open_reg_key(HKEY_CURRENT_USER, &path, KEY_READ | KEY_NOTIFY) {
                // SAFETY: Manual-reset=false, initial-state=true so initial refresh runs once.
                let ev = OwnedWinHandle(unsafe { CreateEventW(ptr::null(), 0, 1, ptr::null()) });
                if !ev.0.is_null() {
                    arm_reg_notify(key.0, ev.0);
                    keys.push(key);
                    events.push(ev);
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
            REG_NOTIFY_CHANGE_LAST_SET | REG_NOTIFY_THREAD_AGNOSTIC,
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

    /// Clears the bounded package cache.
    pub fn clear_package_cache(&self) {
        self.pkg_cache.lock().clear();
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

    /// Checks if any service `ImagePath` or running process matches `consumer_name`.
    #[must_use]
    pub fn contains_consumer(&self, consumer_name: &str) -> bool {
        let procs = take_process_snapshot();
        if procs
            .iter()
            .any(|p| contains_consumer_icase(&p.exe_name, consumer_name))
        {
            return true;
        }
        cached_service_image_paths()
            .iter()
            .any(|path| contains_consumer_icase(path, consumer_name))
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
        // SAFETY: Initialize COM MTA (falling back cleanly if caller is already STA).
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            return Some(Self { needs_uninit: true });
        }
        if hr.0 == RPC_E_CHANGED_MODE {
            // SAFETY: Thread already initialized STA; check succeeds without owning uninit.
            let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            return Some(Self {
                needs_uninit: false,
            });
        }
        None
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
pub struct PrivacyStateSnapshot {
    /// Whether privacy monitoring is enabled.
    pub is_enabled: bool,
    /// Active camera consumer names.
    pub camera_apps: Vec<String>,
    /// Active microphone consumer names.
    pub mic_apps: Vec<String>,
    /// Active screen-recording consumer names or overlay indicators.
    pub screen_apps: Vec<String>,
    /// Whether any microphone audio signal is actively above threshold/hold.
    pub mic_signal_active: bool,
    /// Whether any active screen/window recorder (OBS, Bandicam, `FFmpeg`, `ConsentStore`) was detected.
    pub screen_recording_active: bool,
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

/// Polls OBS log tail, Bandicam output, `FFmpeg` process command lines, and overlay windows.
#[must_use]
pub fn poll_screen_recorders(obs_tailer: &mut ObsLogTailer) -> RecorderPollResult {
    let procs = take_process_snapshot();
    let (has_obs, has_bandicam, ffmpeg_recording) = scan_recorder_processes(&procs);
    let obs_recording = if has_obs {
        poll_obs_latest_log(obs_tailer)
    } else {
        obs_tailer.reset();
        false
    };
    let bandicam_recording = has_bandicam && has_recent_bandicam_file();
    let capture_overlay_visible = detect_capture_overlay_window(&procs);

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

fn scan_recorder_processes(procs: &[ProcessSnapshotItem]) -> (bool, bool, bool) {
    let mut has_obs = false;
    let mut has_bandicam = false;
    let mut ffmpeg_recording = false;
    for proc in procs {
        if proc.exe_name.eq_ignore_ascii_case("obs64.exe")
            || proc.exe_name.eq_ignore_ascii_case("obs32.exe")
        {
            has_obs = true;
        } else if proc.exe_name.eq_ignore_ascii_case("bdcam.exe") {
            has_bandicam = true;
        } else if proc.exe_name.eq_ignore_ascii_case("ffmpeg.exe")
            && !ffmpeg_recording
            && let Some(cmd) = read_process_command_line(proc.pid)
            && ffmpeg_is_screen_capture_command(&cmd)
        {
            ffmpeg_recording = true;
        }
    }
    (has_obs, has_bandicam, ffmpeg_recording)
}

fn poll_obs_latest_log(tailer: &mut ObsLogTailer) -> bool {
    let Ok(appdata) = std::env::var("APPDATA") else {
        return tailer.is_active();
    };
    let logs_dir = PathBuf::from(appdata).join("obs-studio").join("logs");
    let Ok(entries) = std::fs::read_dir(logs_dir) else {
        return tailer.is_active();
    };
    let latest = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            let mtime = meta.modified().ok()?;
            Some((mtime, e.path()))
        })
        .max_by_key(|(mtime, _)| *mtime);
    let Some((_, path)) = latest else {
        return false;
    };
    if let Ok(bytes) = std::fs::read(path)
        && !bytes.is_empty()
    {
        let start = bytes.len().saturating_sub(65_536);
        tailer.reset();
        let _ = tailer.feed(&bytes[start..]);
    }
    tailer.is_active()
}

fn has_recent_bandicam_file() -> bool {
    let mut dirs = Vec::new();
    if let Some(key) = open_reg_key(HKEY_CURRENT_USER, BANDICAM_OPTION_KEY, KEY_READ)
        && let Some(folder) = reg_query_string(key.0, "sOutputFolder")
    {
        dirs.push(PathBuf::from(folder));
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        dirs.push(PathBuf::from(profile).join("Videos").join("Bandicam"));
    }
    let now = SystemTime::now();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !bandicam_is_supported_output_path(&path.to_string_lossy()) {
                continue;
            }
            if let Ok(meta) = entry.metadata()
                && let Ok(mtime) = meta.modified()
                && now.duration_since(mtime).unwrap_or(Duration::MAX) <= Duration::from_secs(10)
            {
                return true;
            }
        }
    }
    false
}

struct OverlayEnumCtx<'a> {
    procs: &'a [ProcessSnapshotItem],
    screen_w: i32,
    screen_h: i32,
    found: bool,
}

fn detect_capture_overlay_window(procs: &[ProcessSnapshotItem]) -> bool {
    // SAFETY: Query primary screen dimensions via `GetSystemMetrics`.
    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    // SAFETY: Query primary screen dimensions via `GetSystemMetrics`.
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let mut ctx = OverlayEnumCtx {
        procs,
        screen_w,
        screen_h,
        found: false,
    };
    // SAFETY: `enum_overlay_proc` treats `lparam` strictly as `&mut OverlayEnumCtx` for the call duration.
    unsafe {
        let _ = EnumWindows(Some(enum_overlay_proc), ptr::from_mut(&mut ctx) as LPARAM);
    }
    ctx.found
}

unsafe extern "system" fn enum_overlay_proc(hwnd: HWND, lparam: LPARAM) -> i32 {
    if lparam == 0 {
        return 0;
    }
    // SAFETY: Caller passes valid `&mut OverlayEnumCtx` in `lparam` during synchronous `EnumWindows`.
    let ctx = unsafe { &mut *(lparam as *mut OverlayEnumCtx<'_>) };
    if !is_visible_uncloaked_window(hwnd) {
        return 1;
    }
    let mut cls_buf = [0u16; 128];
    // SAFETY: `cls_buf` accepts up to 128 UTF-16 code units.
    let cls_len = unsafe { GetClassNameW(hwnd, cls_buf.as_mut_ptr(), 128) };
    let Ok(cls_usize) = usize::try_from(cls_len) else {
        return 1;
    };
    if cls_usize == 0 {
        return 1;
    }
    let class_name = String::from_utf16_lossy(&cls_buf[..cls_usize.min(cls_buf.len())]);
    let mut pid = 0u32;
    // SAFETY: `pid` receives owning process ID for `hwnd`.
    let _ = unsafe { GetWindowThreadProcessId(hwnd, &raw mut pid) };
    let proc_name = ctx
        .procs
        .iter()
        .find(|p| p.pid == pid)
        .map_or("", |p| p.exe_name.as_str());
    if is_capture_overlay(&class_name, proc_name, is_borderless_fullscreen(hwnd, ctx)) {
        ctx.found = true;
        return 0;
    }
    1
}

fn is_visible_uncloaked_window(hwnd: HWND) -> bool {
    // SAFETY: `IsWindowVisible` checks basic Win32 HWND visibility.
    if unsafe { IsWindowVisible(hwnd) } == 0 {
        return false;
    }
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

fn is_borderless_fullscreen(hwnd: HWND, ctx: &OverlayEnumCtx<'_>) -> bool {
    if ctx.screen_w <= 0 || ctx.screen_h <= 0 {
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
        && (rc.right - rc.left) >= ctx.screen_w - 4
        && (rc.bottom - rc.top) >= ctx.screen_h - 4
}

/// High-level Win32 actor host behind `PrivacyMonitorHandle`.
pub struct PrivacyMonitorHost {
    enabled: AtomicBool,
    consent_cache: PrivacyConsentCacheHost,
    consumers: PrivacyConsumersHost,
    usage_cache: Mutex<CapabilityUsageCache>,
    mic_probe: MicProbeHost,
    obs_tailer: Mutex<ObsLogTailer>,
    last_snapshot: Mutex<PrivacyStateSnapshot>,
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
    /// Creates an inactive privacy monitor host.
    #[must_use]
    pub fn new() -> Self {
        Self {
            enabled: AtomicBool::new(false),
            consent_cache: PrivacyConsentCacheHost::new(),
            consumers: PrivacyConsumersHost::new(),
            usage_cache: Mutex::new(CapabilityUsageCache::default()),
            mic_probe: MicProbeHost::new(),
            obs_tailer: Mutex::new(ObsLogTailer::default()),
            last_snapshot: Mutex::new(PrivacyStateSnapshot::default()),
            cancel: Arc::new(ActorCancel::new()),
            worker_abort: Mutex::new(None),
        }
    }

    /// Enables or pauses the background privacy monitor loop.
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Release);
        if enabled {
            self.consent_cache.mark_dirty();
        } else {
            self.mic_probe.clear();
            *self.last_snapshot.lock() = PrivacyStateSnapshot::default();
        }
    }

    /// Schedules a cancel-safe background refresh cycle.
    pub fn try_schedule_restart(&self) {
        let mut guard = self.worker_abort.lock();
        if guard.is_some() || self.cancel.is_cancelled() {
            return;
        }
        let Ok(rt) = shared_runtime() else {
            return;
        };
        let cancel = Arc::clone(&self.cancel);
        let handle = rt.spawn(async move {
            let notifier = cancel.notifier();
            tokio::select! {
                () = notifier.notified() => {}
                () = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
        });
        *guard = Some(handle.abort_handle());
    }

    /// Refreshes and returns the latest [`PrivacyStateSnapshot`] if enabled.
    #[must_use]
    pub fn snapshot_state(&self) -> PrivacyStateSnapshot {
        if !self.enabled.load(Ordering::Acquire) {
            return PrivacyStateSnapshot::default();
        }
        let now_ticks = utc_now_dotnet_ticks();
        let now_ms = unix_now_ms();
        let now_file_time = now_ticks.saturating_sub(504_911_232_000_000_000);
        let reg_changed = self.consent_cache.check_and_rearm();

        let (mic_apps, camera_apps, mut screen_apps) =
            self.collect_capability_apps(reg_changed, now_ms, now_file_time);
        let rec = poll_screen_recorders(&mut self.obs_tailer.lock());
        append_recorder_names(&mut screen_apps, rec);
        let (mic_signal_active, _) = self.mic_probe.sample(now_ticks, !mic_apps.is_empty());
        let screen_recording_active = !screen_apps.is_empty() || rec.any_active();

        let snap = PrivacyStateSnapshot {
            is_enabled: true,
            camera_apps,
            mic_apps,
            screen_apps,
            mic_signal_active,
            screen_recording_active,
        };
        *self.last_snapshot.lock() = snap.clone();
        snap
    }

    fn collect_capability_apps(
        &self,
        reg_changed: bool,
        now_ms: i64,
        now_file_time: i64,
    ) -> (Vec<String>, Vec<String>, Vec<String>) {
        let now_sec = now_ms / 1_000;
        let mut cache = self.usage_cache.lock();
        let Ok(slots) = cache.get_snapshot(reg_changed, now_ms, |cap_name| {
            Ok(scan_capability_usages(
                cap_name,
                now_file_time,
                now_sec,
                &self.consumers,
            ))
        }) else {
            return (Vec::new(), Vec::new(), Vec::new());
        };
        let mic_apps = merge_capability_names(&slots[0]);
        let cam_apps = merge_capability_names(&slots[1]);
        let mut screen_combined = Vec::with_capacity(slots[2].len() + slots[3].len());
        screen_combined.extend_from_slice(&slots[2]);
        screen_combined.extend_from_slice(&slots[3]);
        let screen_apps = merge_capability_names(&screen_combined);
        (mic_apps, cam_apps, screen_apps)
    }
}

fn unix_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0))
}

fn scan_capability_usages(
    cap_name: &str,
    now_file_time: i64,
    now_sec: i64,
    consumers: &PrivacyConsumersHost,
) -> Vec<CapabilityUsage> {
    let is_mic = cap_name.eq_ignore_ascii_case("microphone");
    let raw_entries = scan_consent_store(cap_name);
    let mut parsed = Vec::with_capacity(raw_entries.len());
    for entry in raw_entries {
        if is_mic && is_ignored_mic_process(&entry.app_name) {
            continue;
        }
        if !has_min_active_duration(entry.last_used_start_file_time, now_file_time, 0) {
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

fn merge_capability_names(items: &[CapabilityUsage]) -> Vec<String> {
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
