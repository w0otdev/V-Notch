//! Win32 linguistic string comparison, Explorer reveal/ShellExecute, Start Menu & `shell:AppsFolder` discovery.

use std::cmp::Ordering;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::os::windows::process::CommandExt as _;
use std::path::Path;
use std::process::Command;
use std::ptr::{null, null_mut};

use vnotch_core::VnCoreError;
use vnotch_core::security::launcher::validate_url;
use vnotch_core::spotlight::launcher::{
    is_blocked_open_extension, is_directly_elevatable_extension, is_elevatable_shortcut_target,
    is_lnk_shortcut, is_local_qualified_path,
};
use vnotch_core::spotlight::{
    ShellTargetFlags, SpotlightResultKind, SpotlightSearchItem, SystemActionKind,
    classify_system_action, get_extension, is_apps_folder_target, is_file_name_query,
    is_known_system_target, is_launchable_system_file, is_target_string_safe, is_unc_path,
    resolve_shell_target, score_system_file, trim_quotes,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, BHID_PropertyStore, IEnumShellItems, ILFree, IShellItem, IShellLinkW,
    SHCreateItemFromParsingName, SHOpenFolderAndSelectItems, SHParseDisplayName, SIGDN_FILESYSPATH,
    SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING, ShellLink,
};
use windows::core::{GUID, HRESULT, HSTRING, Interface as _, PCWSTR};
use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Globalization::{CompareStringEx, LINGUISTIC_IGNORECASE};
use windows_sys::Win32::Storage::FileSystem::{
    FIND_FIRST_EX_LARGE_FETCH, FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW,
    FindNextFileW, GetFileAttributesW, INVALID_FILE_ATTRIBUTES, WIN32_FIND_DATAW,
};
use windows_sys::Win32::System::Shutdown::LockWorkStation;
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
};

use crate::sys::m03::to_wide_null;

const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const SW_SHOWNORMAL: i32 = 1;
const MAX_START_MENU_DEPTH: usize = 32;
const VT_LPWSTR: u16 = 31;

#[repr(C)]
struct PropertyKey {
    fmtid: GUID,
    pid: u32,
}

const PKEY_APP_USER_MODEL_ID: PropertyKey = PropertyKey {
    fmtid: GUID::from_u128(0x9F4C_2855_9F79_4B39_A8D0_E1D4_2DE1_D5F3),
    pid: 5,
};

const IID_IPROPERTY_STORE: GUID = GUID::from_u128(0x886D_8EEB_8CF2_4446_8D02_CDBA_1DBD_CF99);

#[repr(C)]
struct PropVariantRaw {
    vt: u16,
    w_reserved1: u16,
    w_reserved2: u16,
    w_reserved3: u16,
    ptr_val: *mut u16,
    _pad: u64,
}
const _: () = assert!(size_of::<PropVariantRaw>() == 24);

struct StaScope(bool);

impl StaScope {
    fn enter() -> Result<Self, VnCoreError> {
        // SAFETY: Enters STA apartment for Shell COM APIs; balanced by `CoUninitialize` on drop.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        let changed_mode = hr.0 == -2_147_417_850_i32; // RPC_E_CHANGED_MODE
        if hr.is_err() && !changed_mode {
            return Err(VnCoreError::Failure(format!(
                "CoInitializeEx failed: 0x{:08X}",
                hr.0
            )));
        }
        Ok(Self(hr.is_ok()))
    }
}

impl Drop for StaScope {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Matches successful `CoInitializeEx` in `StaScope::enter`.
            unsafe { CoUninitialize() };
        }
    }
}

const STACK_COMPARE_BYTES: usize = 128;

fn encode_utf16_stack<'a>(s: &str, buf: &'a mut [u16; STACK_COMPARE_BYTES]) -> &'a [u16] {
    let mut len = 0usize;
    for (slot, unit) in buf.iter_mut().zip(s.encode_utf16()) {
        *slot = unit;
        len += 1;
    }
    &buf[..len]
}

fn compare_utf16_linguistic(lhs_u16: &[u16], rhs_u16: &[u16], lhs: &str, rhs: &str) -> Ordering {
    let Ok(lhs_len) = i32::try_from(lhs_u16.len()) else {
        return lhs.cmp(rhs);
    };
    let Ok(rhs_len) = i32::try_from(rhs_u16.len()) else {
        return lhs.cmp(rhs);
    };
    // SAFETY: Passes valid UTF-16 slice pointers and exact lengths to `CompareStringEx` (`LOCALE_NAME_USER_DEFAULT` = null).
    let res = unsafe {
        CompareStringEx(
            null(),
            LINGUISTIC_IGNORECASE,
            lhs_u16.as_ptr(),
            lhs_len,
            rhs_u16.as_ptr(),
            rhs_len,
            null(),
            null(),
            0,
        )
    };
    match res {
        1 => Ordering::Less,
        2 => Ordering::Equal,
        3 => Ordering::Greater,
        _ => lhs.to_lowercase().cmp(&rhs.to_lowercase()),
    }
}

/// Compares `lhs` and `rhs` using Windows `CompareStringEx(LOCALE_NAME_USER_DEFAULT, LINGUISTIC_IGNORECASE)`.
#[must_use]
pub fn compare_strings_linguistic_icase(lhs: &str, rhs: &str) -> Ordering {
    if lhs == rhs {
        return Ordering::Equal;
    }
    if lhs.len() <= STACK_COMPARE_BYTES && rhs.len() <= STACK_COMPARE_BYTES {
        let mut lhs_buf = [0u16; STACK_COMPARE_BYTES];
        let mut rhs_buf = [0u16; STACK_COMPARE_BYTES];
        let lhs_u16 = encode_utf16_stack(lhs, &mut lhs_buf);
        let rhs_u16 = encode_utf16_stack(rhs, &mut rhs_buf);
        return compare_utf16_linguistic(lhs_u16, rhs_u16, lhs, rhs);
    }
    let lhs_u16: Vec<u16> = lhs.encode_utf16().collect();
    let rhs_u16: Vec<u16> = rhs.encode_utf16().collect();
    compare_utf16_linguistic(&lhs_u16, &rhs_u16, lhs, rhs)
}

/// Reveals `target` inside Windows Explorer using `SHParseDisplayName` + `SHOpenFolderAndSelectItems`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] on unsafe path or [`VnCoreError::Failure`] if Shell fails.
pub fn reveal_in_explorer(target: &str) -> Result<(), VnCoreError> {
    if target.is_empty()
        || target.len() >= 32768
        || !is_target_string_safe(target)
        || is_unc_path(target)
    {
        return Err(VnCoreError::InvalidArg("unsafe reveal path"));
    }
    let wide = to_wide_null(target)?;
    reveal_in_explorer_u16(&wide)
}

/// Reveals a NUL-terminated UTF-16 path in Explorer (`vn_spotlight_launcher_reveal_in_explorer` seam).
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if STA COM or Shell parsing/selection fails.
pub fn reveal_in_explorer_u16(wide_null: &[u16]) -> Result<(), VnCoreError> {
    let _sta = StaScope::enter()?;
    let mut pidl = null_mut();
    // SAFETY: `wide_null` is NUL-terminated UTF-16; `pidl` is freed with `ILFree` below.
    let hr_parse =
        unsafe { SHParseDisplayName(PCWSTR(wide_null.as_ptr()), None, &raw mut pidl, 0, None) };
    if let Err(err) = hr_parse {
        return Err(VnCoreError::Failure(format!(
            "SHParseDisplayName failed: 0x{:08X}",
            err.code().0
        )));
    }
    if pidl.is_null() {
        return Err(VnCoreError::Failure(
            "SHParseDisplayName returned null".to_owned(),
        ));
    }
    // SAFETY: `pidl` is a valid absolute PIDL owned by this function and freed immediately after.
    let hr_sel = unsafe {
        let res = SHOpenFolderAndSelectItems(pidl, None, 0);
        ILFree(Some(pidl));
        res
    };
    hr_sel.map_err(|e| {
        VnCoreError::Failure(format!(
            "SHOpenFolderAndSelectItems failed: 0x{:08X}",
            e.code().0
        ))
    })
}

fn cached_path_exists(target: &str) -> bool {
    use std::collections::HashMap;
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    const TTL: Duration = Duration::from_secs(5);
    static CACHE: OnceLock<parking_lot::Mutex<HashMap<String, (bool, Instant)>>> = OnceLock::new();
    if !is_local_qualified_path(target) {
        return false;
    }
    let map_lock = CACHE.get_or_init(|| parking_lot::Mutex::new(HashMap::with_capacity(64)));
    let now = Instant::now();
    if let Some(&(exists, ts)) = map_lock.lock().get(target)
        && now.saturating_duration_since(ts) < TTL
    {
        return exists;
    }
    let exists = Path::new(target).exists();
    let mut map = map_lock.lock();
    if map.len() >= 256 {
        map.retain(|_, (_, ts)| now.saturating_duration_since(*ts) < TTL);
        if map.len() >= 256 {
            map.clear();
        }
    }
    map.insert(target.to_owned(), (exists, now));
    exists
}

/// Returns `true` when a non-action Spotlight target satisfies the launcher allowlist (`SpotlightLauncher.cs:176-199`).
#[must_use]
pub(crate) fn is_allowed_launcher_target(target: &str) -> bool {
    if !is_target_string_safe(target) || is_unc_path(target) {
        return false;
    }
    if is_apps_folder_target(target)
        || is_known_system_target(SpotlightResultKind::Settings, target)
    {
        return true;
    }
    is_local_qualified_path(target)
        && !is_blocked_open_extension(target)
        && cached_path_exists(target)
}

/// Executes a Spotlight target string or reveals it in Explorer, returning the classified [`SystemActionKind`].
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] or [`VnCoreError::Failure`] if execution fails.
pub fn execute_target(target: &str, reveal: bool) -> Result<SystemActionKind, VnCoreError> {
    if !is_target_string_safe(target) || is_unc_path(target) {
        return Err(VnCoreError::InvalidArg("unsafe execution target"));
    }
    if reveal {
        if !Path::new(target).exists() {
            return Err(VnCoreError::InvalidArg("reveal target does not exist"));
        }
        reveal_in_explorer(target)?;
        return Ok(SystemActionKind::Unknown);
    }
    execute_non_reveal_target(target)
}

fn execute_non_reveal_target(target: &str) -> Result<SystemActionKind, VnCoreError> {
    let (action, _wait_ms) = classify_system_action(target);
    match action {
        SystemActionKind::Unknown => {
            if !is_allowed_launcher_target(target) {
                return Err(VnCoreError::InvalidArg("disallowed launcher target"));
            }
            shell_execute_open(target).map(|()| SystemActionKind::Unknown)
        }
        SystemActionKind::RecycleBin => {
            shell_execute_open("shell:RecycleBinFolder").map(|()| SystemActionKind::RecycleBin)
        }
        SystemActionKind::Lock => {
            // SAFETY: `LockWorkStation` takes no parameters.
            if unsafe { LockWorkStation() } == 0 {
                Err(VnCoreError::Failure("LockWorkStation failed".to_owned()))
            } else {
                Ok(SystemActionKind::Lock)
            }
        }
        SystemActionKind::Restart => run_shutdown(&["/r", "/t", "0"]).map(|()| action),
        SystemActionKind::Shutdown => run_shutdown(&["/s", "/t", "0"]).map(|()| action),
        SystemActionKind::SignOut => run_shutdown(&["/l"]).map(|()| action),
        SystemActionKind::Hibernate => run_shutdown(&["/h"]).map(|()| action),
        SystemActionKind::AdvancedRestart => {
            run_shutdown(&["/r", "/o", "/t", "0"]).map(|()| action)
        }
    }
}

fn is_safe_open_uri_or_shell(target: &str) -> bool {
    is_apps_folder_target(target)
        || is_known_system_target(SpotlightResultKind::Settings, target)
        || target.eq_ignore_ascii_case("shell:RecycleBinFolder")
        || validate_url(target).0
}

fn validate_open_target(target: &str) -> Result<(), VnCoreError> {
    if is_safe_open_uri_or_shell(target) {
        return Ok(());
    }
    if !is_local_qualified_path(target) || is_blocked_open_extension(target) {
        return Err(VnCoreError::InvalidArg("blocked launcher target"));
    }
    Ok(())
}

pub(crate) fn shell_execute_open(target: &str) -> Result<(), VnCoreError> {
    validate_open_target(target)?;
    shell_execute_verb(target, open_verb(target)).map(|_| ())
}

fn resolve_lnk_target(shortcut_path: &str) -> Result<String, VnCoreError> {
    type GetPathFn =
        unsafe extern "system" fn(*mut c_void, *mut u16, i32, *mut c_void, u32) -> HRESULT;

    let _sta = StaScope::enter()?;
    // SAFETY: Instantiates documented in-proc `ShellLink` COM class in an initialized STA apartment.
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .map_err(|e| VnCoreError::Failure(format!("ShellLink CoCreateInstance failed: {e}")))?;
    let persist: IPersistFile = link
        .cast()
        .map_err(|e| VnCoreError::Failure(format!("IPersistFile QI failed: {e}")))?;
    let shortcut_h = HSTRING::from(shortcut_path);
    // SAFETY: `persist` is a valid `IPersistFile` pointer and `shortcut_h` stays live during `Load`.
    unsafe {
        persist
            .Load(PCWSTR(shortcut_h.as_ptr()), STGM_READ)
            .map_err(|e| VnCoreError::Failure(format!("IPersistFile::Load failed: {e}")))?;
    }
    let mut buf = [0u16; 4096];
    let raw_link = link.as_raw();
    let buf_cap = i32::try_from(buf.len()).unwrap_or(4096);
    // SAFETY: `raw_link` is a valid `IShellLinkW` pointer; vtable slot 3 is `IShellLinkW::GetPath`.
    let hr = unsafe {
        let vtbl = *raw_link.cast::<*const *const c_void>();
        let get_path: GetPathFn = std::mem::transmute(*vtbl.add(3));
        get_path(raw_link, buf.as_mut_ptr(), buf_cap, null_mut(), 0)
    };
    if hr.0 != 0 {
        return Err(VnCoreError::InvalidArg("shortcut has no file target"));
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Ok(String::from_utf16_lossy(&buf[..len]))
}

pub(crate) fn validate_elevatable_target(target: &str) -> Result<(), VnCoreError> {
    if !is_target_string_safe(target)
        || !is_local_qualified_path(target)
        || !Path::new(target).is_file()
    {
        return Err(VnCoreError::InvalidArg("disallowed elevation target"));
    }
    if is_directly_elevatable_extension(target) {
        return Ok(());
    }
    if is_lnk_shortcut(target) {
        let resolved = resolve_lnk_target(target)?;
        if is_elevatable_shortcut_target(&resolved) && Path::new(&resolved).is_file() {
            return Ok(());
        }
    }
    Err(VnCoreError::InvalidArg(
        "target extension cannot be elevated",
    ))
}

pub(crate) fn shell_execute_elevate(target: &str) -> Result<bool, VnCoreError> {
    validate_elevatable_target(target)?;
    shell_execute_verb(target, "runas")
}

fn open_verb(target: &str) -> &'static str {
    // Control Panel applets register `cplopen`, not the regular `open` verb.
    if get_extension(target).eq_ignore_ascii_case(".cpl") {
        "cplopen"
    } else {
        "open"
    }
}

pub(crate) fn target_capabilities(kind: SpotlightResultKind, target: &str) -> u32 {
    if !is_target_string_safe(target)
        || is_unc_path(target)
        || kind == SpotlightResultKind::Calculation
    {
        return vnotch_core::spotlight::launcher::target_capabilities(
            kind,
            target,
            vnotch_core::spotlight::launcher::TargetFacts::default(),
        );
    }
    let metadata = std::fs::metadata(target).ok();
    vnotch_core::spotlight::launcher::target_capabilities(
        kind,
        target,
        vnotch_core::spotlight::launcher::TargetFacts {
            file: metadata.as_ref().is_some_and(std::fs::Metadata::is_file),
            directory: metadata.as_ref().is_some_and(std::fs::Metadata::is_dir),
        },
    )
}

fn validate_verb_target(target: &str, verb: &str) -> Result<(), VnCoreError> {
    if verb.eq_ignore_ascii_case("runas") {
        validate_elevatable_target(target)
    } else {
        validate_open_target(target)
    }
}

pub(crate) fn shell_execute_verb(target: &str, verb: &str) -> Result<bool, VnCoreError> {
    validate_verb_target(target, verb)?;
    let target_w = to_wide_null(target)?;
    let verb_w = to_wide_null(verb)?;
    let mut info = SHELLEXECUTEINFOW {
        cbSize: u32::try_from(size_of::<SHELLEXECUTEINFOW>()).unwrap_or(112),
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        hwnd: null_mut(),
        lpVerb: verb_w.as_ptr(),
        lpFile: target_w.as_ptr(),
        lpParameters: null(),
        lpDirectory: null(),
        nShow: SW_SHOWNORMAL,
        hInstApp: null_mut(),
        lpIDList: null_mut(),
        lpClass: null(),
        hkeyClass: null_mut(),
        dwHotKey: 0,
        Anonymous: windows_sys::Win32::UI::Shell::SHELLEXECUTEINFOW_0::default(),
        hProcess: null_mut(),
    };
    // SAFETY: `info` is valid for the duration of `ShellExecuteExW` with NUL-terminated wide buffers.
    let ok = unsafe { ShellExecuteExW(&raw mut info) };
    if ok == 0 {
        // SAFETY: Read the thread-local error immediately after ShellExecuteExW failed.
        let error = unsafe { windows_sys::Win32::Foundation::GetLastError() };
        if verb == "runas" && error == 1223 {
            return Ok(true);
        }
        Err(VnCoreError::Failure(format!(
            "ShellExecuteExW failed: {error}"
        )))
    } else {
        Ok(false)
    }
}

fn run_shutdown(args: &[&str]) -> Result<(), VnCoreError> {
    let sys_dir = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_owned());
    let exe = Path::new(&sys_dir).join("System32").join("shutdown.exe");
    let mut child = Command::new(exe)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| VnCoreError::Failure(format!("shutdown.exe spawn failed: {e}")))?;
    let _ = child.try_wait();
    Ok(())
}

/// Scans `start_menu_root` recursively for `.lnk` shortcuts, writing packed UTF-16 `title\0path\0` pairs.
///
/// Returns `(total_u16_units_needed, fit_in_buffer)`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `start_menu_root` is empty.
struct ShortcutScanOut<'a> {
    queue: VecDeque<(Vec<u16>, usize)>,
    out_buf: Option<&'a mut [u16]>,
    written: usize,
    overflow: bool,
}

/// Scans `start_menu_root` recursively for `.lnk` shortcuts into packed UTF-16 `title\0path\0` pairs.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] on overflow or invalid input.
pub fn scan_start_menu_u16_pairs(
    start_menu_root: &[u16],
    out_buf: Option<&mut [u16]>,
) -> Result<(usize, bool), VnCoreError> {
    let Some(programs) = normalize_start_menu_programs_dir(start_menu_root) else {
        return Ok((0, true));
    };
    let mut programs_null = programs.clone();
    programs_null.push(0);
    // SAFETY: `programs_null` is NUL-terminated UTF-16.
    let attrs = unsafe { GetFileAttributesW(programs_null.as_ptr()) };
    if attrs == INVALID_FILE_ATTRIBUTES || (attrs & FILE_ATTRIBUTE_DIRECTORY) == 0 {
        return Ok((0, true));
    }
    let mut state = ShortcutScanOut {
        queue: VecDeque::from([(programs, 0usize)]),
        out_buf,
        written: 0,
        overflow: false,
    };

    while let Some((dir, depth)) = state.queue.pop_front() {
        let mut pattern = dir.clone();
        pattern.extend_from_slice(&[u16::from(b'\\'), u16::from(b'*'), 0]);
        scan_dir_shortcuts(&dir, &pattern, depth, &mut state);
    }
    Ok((state.written, !state.overflow))
}

fn is_u16_whitespace(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(char::is_whitespace)
}

fn normalize_start_menu_programs_dir(start_menu_root: &[u16]) -> Option<Vec<u16>> {
    let mut slice = start_menu_root;
    while let Some(&first) = slice.first()
        && is_u16_whitespace(first)
    {
        slice = &slice[1..];
    }
    while let Some(&last) = slice.last()
        && (is_u16_whitespace(last) || last == u16::from(b'\\') || last == u16::from(b'/'))
    {
        slice = &slice[..slice.len() - 1];
    }
    if slice.is_empty() {
        return None;
    }
    let suffix = [
        u16::from(b'\\'),
        u16::from(b'P'),
        u16::from(b'r'),
        u16::from(b'o'),
        u16::from(b'g'),
        u16::from(b'r'),
        u16::from(b'a'),
        u16::from(b'm'),
        u16::from(b's'),
    ];
    let mut programs = Vec::with_capacity(slice.len() + suffix.len());
    for &ch in slice {
        programs.push(if ch == u16::from(b'/') {
            u16::from(b'\\')
        } else {
            ch
        });
    }
    programs.extend_from_slice(&suffix);
    Some(programs)
}

struct FindGuard(HANDLE);

impl Drop for FindGuard {
    fn drop(&mut self) {
        if self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: Owned find handle returned by `FindFirstFileExW`.
            unsafe {
                let _ = FindClose(self.0);
            }
        }
    }
}

fn scan_dir_shortcuts(
    dir: &[u16],
    pattern_null: &[u16],
    depth: usize,
    state: &mut ShortcutScanOut<'_>,
) {
    let mut fd = WIN32_FIND_DATAW::default();
    // SAFETY: `pattern_null` is NUL-terminated UTF-16; `fd` is stack-allocated.
    let raw = unsafe {
        FindFirstFileExW(
            pattern_null.as_ptr(),
            FindExInfoBasic,
            (&raw mut fd).cast::<c_void>(),
            FindExSearchNameMatch,
            null(),
            FIND_FIRST_EX_LARGE_FETCH,
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return;
    }
    let guard = FindGuard(raw);
    loop {
        process_shortcut_entry(dir, &fd, depth, state);
        // SAFETY: `guard.0` is an open `FindFirstFileExW` handle; `fd` is writable.
        if unsafe { FindNextFileW(guard.0, &raw mut fd) } == 0 {
            break;
        }
    }
}

fn process_shortcut_entry(
    dir: &[u16],
    fd: &WIN32_FIND_DATAW,
    depth: usize,
    state: &mut ShortcutScanOut<'_>,
) {
    let name_len = fd
        .cFileName
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(fd.cFileName.len());
    let name = &fd.cFileName[..name_len];
    if name.is_empty() || name == [u16::from(b'.')] || name == [u16::from(b'.'), u16::from(b'.')] {
        return;
    }
    if (fd.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0 {
        if depth < MAX_START_MENU_DEPTH && (fd.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) == 0
        {
            let mut sub = Vec::with_capacity(dir.len() + 1 + name.len());
            sub.extend_from_slice(dir);
            sub.push(u16::from(b'\\'));
            sub.extend_from_slice(name);
            state.queue.push_back((sub, depth + 1));
        }
        return;
    }
    if !ends_with_lnk_u16(name) {
        return;
    }
    let title = &name[..name.len() - 4];
    let needed = title.len() + 1 + dir.len() + 1 + name.len() + 1;
    if !state.overflow
        && let Some(buf) = state.out_buf.as_deref_mut()
        && state.written + needed <= buf.len()
    {
        write_pair_to_buf(buf, &mut state.written, title, (dir, name));
    } else {
        state.overflow = true;
        state.written += needed;
    }
}

fn write_pair_to_buf(
    buf: &mut [u16],
    pos: &mut usize,
    title: &[u16],
    (dir, name): (&[u16], &[u16]),
) {
    buf[*pos..*pos + title.len()].copy_from_slice(title);
    *pos += title.len();
    buf[*pos] = 0;
    *pos += 1;
    buf[*pos..*pos + dir.len()].copy_from_slice(dir);
    *pos += dir.len();
    buf[*pos] = u16::from(b'\\');
    *pos += 1;
    buf[*pos..*pos + name.len()].copy_from_slice(name);
    *pos += name.len();
    buf[*pos] = 0;
    *pos += 1;
}

fn ends_with_lnk_u16(name: &[u16]) -> bool {
    name.len() >= 4
        && name[name.len() - 4..]
            .iter()
            .zip(b".lnk")
            .all(|(&u, &b)| u8::try_from(u).is_ok_and(|ch| ch.eq_ignore_ascii_case(&b)))
}

/// Resolves the per-user Start Menu and Common Start Menu directory roots.
#[must_use]
pub(crate) fn resolve_start_menu_roots() -> (String, String) {
    let start_menu = start_menu_root_for_env("APPDATA");
    let common_start_menu = start_menu_root_for_env("ProgramData");
    (start_menu, common_start_menu)
}

fn start_menu_root_for_env(env_key: &str) -> String {
    std::env::var(env_key)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map_or_else(String::new, |base| {
            Path::new(&base)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .to_string_lossy()
                .into_owned()
        })
}

/// Discovers installed Start Menu shortcuts and `shell:AppsFolder` applications.
#[must_use]
pub fn build_app_catalog() -> Vec<SpotlightSearchItem> {
    let mut apps = HashMap::<String, SpotlightSearchItem>::new();
    let (user_root, common_root) = resolve_start_menu_roots();
    for root in [&user_root, &common_root] {
        if !root.is_empty() {
            collect_start_menu_utf8(root, &mut apps);
        }
    }
    collect_apps_folder_items(&mut apps);
    apps.into_values().collect()
}

/// Finds an exact system tool filename without relying on an external file index.
#[must_use]
pub(crate) fn search_system_files(query: &str) -> Vec<SpotlightSearchItem> {
    let requested = trim_quotes(query);
    if !is_file_name_query(query)
        || !is_target_string_safe(requested)
        || !is_launchable_system_file(requested)
    {
        return Vec::new();
    }
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_owned());
    let windows = Path::new(&windows);
    for root in [
        windows.join("System32"),
        windows.join("SysWOW64"),
        windows.to_path_buf(),
    ] {
        let path = root.join(requested);
        if !path.is_file() {
            continue;
        }
        let target = path.to_string_lossy().into_owned();
        let mut item = SpotlightSearchItem::new(
            format!("app:{target}"),
            SpotlightResultKind::Application,
            requested,
            target.clone(),
        )
        .with_subtitle("spotlight.system.tools");
        item.score = score_system_file(item.kind, &target, requested);
        item.icon_path = Some(target);
        return vec![item];
    }
    Vec::new()
}

fn collect_start_menu_utf8(root: &str, apps: &mut HashMap<String, SpotlightSearchItem>) {
    let root_u16: Vec<u16> = root.encode_utf16().collect();
    let Ok((needed, _)) = scan_start_menu_u16_pairs(&root_u16, None) else {
        return;
    };
    if needed == 0 {
        return;
    }
    let mut buf = vec![0u16; needed];
    if !matches!(
        scan_start_menu_u16_pairs(&root_u16, Some(&mut buf)),
        Ok((_, true))
    ) {
        return;
    }
    insert_packed_shortcuts(&buf, apps);
}

fn insert_packed_shortcuts(buf: &[u16], apps: &mut HashMap<String, SpotlightSearchItem>) {
    let mut pos = 0usize;
    while pos < buf.len() {
        let Some(t_end) = buf[pos..].iter().position(|&c| c == 0) else {
            break;
        };
        let title = String::from_utf16_lossy(&buf[pos..pos + t_end]);
        pos += t_end + 1;
        let Some(p_end) = buf[pos..].iter().position(|&c| c == 0) else {
            break;
        };
        let shortcut = String::from_utf16_lossy(&buf[pos..pos + p_end]);
        pos += p_end + 1;
        if !shortcut.is_empty() {
            apps.entry(shortcut.to_lowercase()).or_insert_with(|| {
                let mut item = SpotlightSearchItem::new(
                    format!("app:{shortcut}"),
                    SpotlightResultKind::Application,
                    title,
                    shortcut.clone(),
                )
                .with_subtitle("spotlight.kind.application");
                item.icon_path = Some(shortcut);
                item
            });
        }
    }
}

fn collect_apps_folder_items(apps: &mut HashMap<String, SpotlightSearchItem>) {
    let Ok(_sta) = StaScope::enter() else { return };
    let Ok(apps_w) = to_wide_null("shell:AppsFolder") else {
        return;
    };
    // SAFETY: `apps_w` is NUL-terminated UTF-16 inside an initialized STA apartment.
    let Ok(folder): Result<IShellItem, _> =
        (unsafe { SHCreateItemFromParsingName(PCWSTR(apps_w.as_ptr()), None) })
    else {
        return;
    };
    // SAFETY: Binds `BHID_EnumItems` to obtain `IEnumShellItems`.
    let Ok(enumerator): Result<IEnumShellItems, _> =
        (unsafe { folder.BindToHandler(None, &BHID_EnumItems) })
    else {
        return;
    };
    loop {
        let mut batch: [Option<IShellItem>; 1] = [None];
        let mut fetched = 0u32;
        // SAFETY: Queries next shell item into `batch`.
        let hr = unsafe { enumerator.Next(&mut batch, Some(&raw mut fetched)) };
        if hr.is_err() || fetched == 0 {
            break;
        }
        if let Some(item) = batch[0].take() {
            insert_shell_app_item(&item, apps);
        }
    }
}

fn insert_shell_app_item(item: &IShellItem, apps: &mut HashMap<String, SpotlightSearchItem>) {
    let name = read_shell_display_name(item, SIGDN_NORMALDISPLAY);
    let path = read_shell_display_name(item, SIGDN_FILESYSPATH);
    let app_id = read_app_user_model_id(item)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| read_shell_display_name(item, SIGDN_PARENTRELATIVEPARSING));
    let exists = !path.is_empty() && Path::new(&path).exists();
    let target = resolve_shell_target(
        &path,
        &app_id,
        ShellTargetFlags {
            is_unc: is_unc_path(&path),
            exists_on_disk: exists,
        },
    );
    if name.is_empty() || target.is_empty() {
        return;
    }
    let key = target.to_lowercase();
    apps.entry(key).or_insert_with(|| {
        let mut entry = SpotlightSearchItem::new(
            format!("app:{target}"),
            SpotlightResultKind::Application,
            name,
            target,
        )
        .with_subtitle("spotlight.kind.application");
        entry.icon_path = exists.then_some(path);
        entry
    });
}

fn read_shell_display_name(item: &IShellItem, sigdn: windows::Win32::UI::Shell::SIGDN) -> String {
    // SAFETY: `IShellItem::GetDisplayName` returns a `CoTaskMemFree`-owned PWSTR.
    let Ok(pwstr) = (unsafe { item.GetDisplayName(sigdn) }) else {
        return String::new();
    };
    // SAFETY: `pwstr` is a valid NUL-terminated UTF-16 string returned by `GetDisplayName`.
    let s = unsafe { pwstr.to_string() }.unwrap_or_default();
    // SAFETY: Frees PWSTR returned by `IShellItem::GetDisplayName`.
    unsafe { CoTaskMemFree(Some(pwstr.0.cast::<c_void>())) };
    s
}

fn read_app_user_model_id(item: &IShellItem) -> Option<String> {
    type GetValueFn =
        unsafe extern "system" fn(*mut c_void, *const PropertyKey, *mut PropVariantRaw) -> HRESULT;
    type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;
    let store: windows::core::IUnknown =
        // SAFETY: Binds `BHID_PropertyStore` requesting `IPropertyStore`.
        unsafe { item.BindToHandler(None, &BHID_PropertyStore) }.ok()?;
    let mut prop_ptr: *mut c_void = null_mut();
    // SAFETY: Queries `IPropertyStore` interface.
    let hr_qi = unsafe { store.query(&IID_IPROPERTY_STORE, &raw mut prop_ptr) };
    if hr_qi.is_err() || prop_ptr.is_null() {
        return None;
    }
    let mut pv = PropVariantRaw {
        vt: 0,
        w_reserved1: 0,
        w_reserved2: 0,
        w_reserved3: 0,
        ptr_val: null_mut(),
        _pad: 0,
    };
    // SAFETY: `IPropertyStore::GetValue` is slot 5; `IUnknown::Release` is slot 2.
    unsafe {
        let vtbl = *prop_ptr.cast::<*const *const c_void>();
        let get_val: GetValueFn = std::mem::transmute(*vtbl.add(5));
        let hr = get_val(prop_ptr, &PKEY_APP_USER_MODEL_ID, &raw mut pv);
        let rel: ReleaseFn = std::mem::transmute(*vtbl.add(2));
        let _ = rel(prop_ptr);
        if hr.is_ok() && pv.vt == VT_LPWSTR && !pv.ptr_val.is_null() {
            let len = (0..32768usize)
                .take_while(|&i| *pv.ptr_val.add(i) != 0)
                .count();
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(pv.ptr_val, len));
            CoTaskMemFree(Some(pv.ptr_val.cast::<c_void>()));
            Some(text)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_panel_applets_use_their_registered_open_verb() {
        assert_eq!(open_verb(r"C:\Windows\System32\ncpa.cpl"), "cplopen");
        assert_eq!(open_verb(r"C:\Windows\SysWOW64\APPWIZ.CPL"), "cplopen");
        for target in [
            r"C:\Tools\tool.exe",
            r"C:\Docs\notes.txt",
            r"C:\Tools\fake.cpl.exe",
        ] {
            assert_eq!(open_verb(target), "open");
        }
    }

    #[test]
    fn compare_strings_linguistic_icase_handles_equal_stack_and_heap() {
        assert_eq!(
            compare_strings_linguistic_icase("Alpha", "Alpha"),
            Ordering::Equal
        );
        assert_eq!(
            compare_strings_linguistic_icase("alpha", "ALPHA"),
            Ordering::Equal
        );
        assert_eq!(
            compare_strings_linguistic_icase("alpha", "beta"),
            Ordering::Less
        );
        let long_a = format!("{}a", "x".repeat(140));
        let long_b = format!("{}B", "X".repeat(140));
        assert_eq!(
            compare_strings_linguistic_icase(&long_a, &long_b),
            Ordering::Less
        );
    }

    #[test]
    fn launcher_target_policy_blocks_relative_unc_and_script_extensions() {
        assert!(!is_allowed_launcher_target("notepad.exe"));
        assert!(!is_allowed_launcher_target(r"\\server\share\app.exe"));
        assert!(!is_allowed_launcher_target(r"C:\Windows\System32\calc.hta"));
        assert!(validate_open_target(r"C:\Tools\evil.vbs").is_err());
        assert!(validate_open_target(r"C:\Tools\evil.url").is_err());
        assert!(validate_open_target(r"C:\Tools\evil.hta").is_err());
        assert!(validate_open_target("relative.exe").is_err());
        assert!(validate_open_target("https://example.com").is_ok());
        assert!(validate_open_target("ms-settings:display").is_ok());
        assert!(validate_open_target("ms-settings:windowsupdate").is_ok());
        assert!(validate_elevatable_target(r"C:\Tools\script.vbs").is_err());
        assert!(validate_elevatable_target("relative.exe").is_err());
    }
}
