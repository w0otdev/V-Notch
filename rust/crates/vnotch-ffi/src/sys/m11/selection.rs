//! MTA UIAutomation selection reader, Win32 native control probe, `WH_KEYBOARD_LL` double-Shift
//! hook, and `SendInput` Unicode replacement worker for M11.

use std::cell::Cell;
use std::collections::{HashSet, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use serde::{Deserialize, Serialize};
use vnotch_core::VnCoreError;
use vnotch_core::translation::{
    SelectionBounds, ShiftKeyEvent, ShiftTapState, can_send_unicode_input, is_combobox_class_name,
    is_edit_class_name, is_listbox_class_name, is_scintilla_class_name, normalize_app_name,
    resolve_selection_range, sanitize_input, selection_valid_bounds,
};
use windows::Win32::Foundation::{HWND as ComHwnd, POINT as ComPoint};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    IGlobalInterfaceTable, SAFEARRAY,
};
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetElemsize,
    SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayUnaccessData,
};
use windows::Win32::System::Variant::{VARIANT, VT_ARRAY, VT_BOOL, VT_BSTR, VT_I4};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation, IUIAutomationCacheRequest, IUIAutomationElement,
    IUIAutomationSelectionPattern, IUIAutomationTextPattern, IUIAutomationTextRange,
    IUIAutomationTreeWalker, IUIAutomationValuePattern, TextPatternRangeEndpoint_End,
    TextPatternRangeEndpoint_Start, TreeScope, TreeScope_Children, TreeScope_Element,
    UIA_BoundingRectanglePropertyId, UIA_ComboBoxControlTypeId, UIA_ControlTypePropertyId,
    UIA_DataGridControlTypeId, UIA_DataItemControlTypeId, UIA_DocumentControlTypeId,
    UIA_EditControlTypeId, UIA_HelpTextPropertyId, UIA_IsEnabledPropertyId,
    UIA_IsOffscreenPropertyId, UIA_IsPasswordPropertyId, UIA_IsReadOnlyAttributeId,
    UIA_ListControlTypeId, UIA_ListItemControlTypeId, UIA_NamePropertyId,
    UIA_NativeWindowHandlePropertyId, UIA_ProcessIdPropertyId, UIA_RuntimeIdPropertyId,
    UIA_SelectionItemIsSelectedPropertyId, UIA_SelectionPatternId, UIA_TextPatternId,
    UIA_TreeControlTypeId, UIA_TreeItemControlTypeId, UIA_ValuePatternId, UIA_ValueValuePropertyId,
};
use windows::core::{BSTR, GUID, Interface};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, GetCurrentThreadId, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, SetEvent,
};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, SendInput, VK_CONTROL, VK_LBUTTON, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GA_ROOT, GA_ROOTOWNER, GWL_STYLE, GetAncestor, GetClassNameW,
    GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowLongW, GetWindowThreadProcessId,
    HHOOK, IsChild, KBDLLHOOKSTRUCT, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx,
    PM_NOREMOVE, PM_REMOVE, PeekMessageW, PostThreadMessageW, QS_ALLINPUT, SMTO_ABORTIFHUNG,
    SendMessageTimeoutW, SetForegroundWindow, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN,
};

use crate::events::{EventQueue, WM_VNOTCH_WAKE};
use crate::handles::ImmortalRegistry;

const EVENT_CAP: usize = 128;
const CMD_CAP: usize = 32;
const WM_GETTEXT_MSG: u32 = 0x000D;
const WM_GETTEXTLENGTH_MSG: u32 = 0x000E;
const EM_GETSEL_MSG: u32 = 0x00B0;
const EM_GETPASSWORDCHAR_MSG: u32 = 0x00D2;
const CB_GETEDITSEL_MSG: u32 = 0x0140;
const LB_GETSEL_MSG: u32 = 0x0187;
const LB_GETCURSEL_MSG: u32 = 0x0188;
const LB_GETTEXT_MSG: u32 = 0x0189;
const LB_GETTEXTLEN_MSG: u32 = 0x018A;
const LB_GETCOUNT_MSG: u32 = 0x018B;
const SCI_GETSELSTART_MSG: u32 = 2143;
const SCI_GETSELEND_MSG: u32 = 2145;
const ES_PASSWORD_STYLE: i32 = 0x0020;
const LBS_MULTIPLESEL_STYLE: i32 = 0x0008;
const LBS_EXTENDEDSEL_STYLE: i32 = 0x0800;
const MSG_TIMEOUT_MS: u32 = 150;
const UIA_SCAN_BUDGET_MS: u64 = 900;
const UIA_MAX_BFS_NODES: usize = 256;
const UIA_MAX_TEXT_PROVIDERS: usize = 64;
const UIA_MAX_BFS_DEPTH: usize = 24;
const WIN_EVENT_DEBOUNCE: Duration = Duration::from_millis(120);
const LBUTTON_POLL_INTERVAL: Duration = Duration::from_millis(25);
const EVENT_SYSTEM_FOREGROUND_CODE: u32 = 0x0003;
const EVENT_OBJECT_FOCUS_CODE: u32 = 0x8005;
const EVENT_OBJECT_TEXTSELECTIONCHANGED_CODE: u32 = 0x8014;
const WINEVENT_OUTOFCONTEXT_FLAG: u32 = 0x0000;
const CLSID_STD_GLOBAL_INTERFACE_TABLE: GUID =
    GUID::from_u128(0x0000_0323_0000_0000_c000_0000_0000_0046);

/// Global registry of legacy ABI 2.1 UIA selection handles (`vn_selection_*`).
pub static LEGACY_SELECTIONS: ImmortalRegistry<LegacySelection> = ImmortalRegistry::new();

/// Global registry of ABI 2.2 [`SelectionReaderHandle`] coordinators.
pub static SELECTION_READERS: ImmortalRegistry<SelectionReaderHandle> = ImmortalRegistry::new();

/// COM MTA guard balancing `CoInitializeEx` / `CoUninitialize`.
pub struct ComMtaGuard {
    initialized: bool,
}

impl ComMtaGuard {
    /// Initializes COM in multithreaded apartment mode for UIAutomation.
    #[must_use]
    pub fn enter_mta() -> Self {
        // SAFETY: Balanced with `CoUninitialize` in `Drop` when `hr.is_ok()`.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self {
            initialized: hr.is_ok(),
        }
    }
}

impl Drop for ComMtaGuard {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: Matches successful `CoInitializeEx` on this thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// Legacy selection snapshot stored in [`LEGACY_SELECTIONS`] for ABI 2.1 shims.
pub struct LegacySelection {
    table: IGlobalInterfaceTable,
    api_cookie: u32,
    element_cookie: u32,
    range_cookie: u32,
    window: isize,
    /// Captured selection text (UTF-8).
    pub text: String,
    /// Selection bounding rectangle `[x, y, width, height]`.
    pub bounds: [f64; 4],
    /// Whether the range is editable.
    pub editable: bool,
    /// Whether captured text hit the scan character limit.
    pub truncated: bool,
}

// SAFETY: Interface pointers are marshalled via COM `IGlobalInterfaceTable` cookies.
unsafe impl Send for LegacySelection {}
// SAFETY: Concurrent access resolves GIT cookies onto caller's initialized apartment.
unsafe impl Sync for LegacySelection {}

impl Drop for LegacySelection {
    fn drop(&mut self) {
        for cookie in [self.range_cookie, self.element_cookie, self.api_cookie] {
            if cookie != 0 {
                // SAFETY: `cookie` was registered in `self.table` for this selection.
                unsafe {
                    let _ = self.table.RevokeInterfaceFromGlobal(cookie);
                }
            }
        }
    }
}

impl LegacySelection {
    /// Foreground window at capture time. A queued observation can outlive that foreground.
    #[must_use]
    pub const fn source_window(&self) -> isize {
        self.window
    }

    fn resolve<T: Interface>(&self, cookie: u32) -> Option<T> {
        if cookie == 0 {
            return None;
        }
        let mut ptr: *mut c_void = std::ptr::null_mut();
        // SAFETY: Resolves marshalled COM interface from GIT cookie into caller's apartment.
        let hr = unsafe {
            self.table
                .GetInterfaceFromGlobal(cookie, &T::IID, &raw mut ptr)
        };
        if hr.is_err() || ptr.is_null() {
            return None;
        }
        // SAFETY: `GetInterfaceFromGlobal` AddRef'd `ptr` with interface `T`.
        Some(unsafe { T::from_raw(ptr) })
    }
}

fn get_window_class(hwnd: HWND) -> String {
    let mut buf = [0_u16; 128];
    // SAFETY: `buf` is a stack buffer of 128 `u16`s.
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), 128) };
    let count = usize::try_from(len.max(0)).unwrap_or(0).min(buf.len());
    String::from_utf16_lossy(&buf[..count])
}

fn send_msg_timeout(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> Option<usize> {
    let mut result = 0_usize;
    // SAFETY: `SendMessageTimeoutW` prevents hangs on unresponsive windows using `SMTO_ABORTIFHUNG`.
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd,
            msg,
            wparam,
            lparam,
            SMTO_ABORTIFHUNG,
            MSG_TIMEOUT_MS,
            &raw mut result,
        )
    };
    (ok != 0).then_some(result)
}

fn is_native_password_control(hwnd: HWND, class_name: &str) -> bool {
    if hwnd.is_null() || !(is_edit_class_name(class_name) || is_combobox_class_name(class_name)) {
        return false;
    }
    // SAFETY: `GetWindowLongW` reads window style bitflags.
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) };
    if (style & ES_PASSWORD_STYLE) != 0 {
        return true;
    }
    send_msg_timeout(hwnd, EM_GETPASSWORDCHAR_MSG, 0, 0).is_some_and(|ch| ch != 0)
}

fn read_listbox_item_text(hwnd: HWND, index: usize, limit: usize) -> Option<String> {
    let len = send_msg_timeout(hwnd, LB_GETTEXTLEN_MSG, index, 0)?;
    if len == 0 || len > limit.saturating_add(256) {
        return None;
    }
    let mut buf = vec![0_u16; len + 2];
    let copied = send_msg_timeout(hwnd, LB_GETTEXT_MSG, index, buf.as_mut_ptr() as isize)?;
    let n = copied.min(buf.len());
    let raw = String::from_utf16_lossy(&buf[..n]);
    let clean = sanitize_input(&raw);
    (!clean.trim().is_empty()).then_some(clean)
}

fn read_listbox_multi(hwnd: HWND, limit: usize) -> Option<String> {
    let count = send_msg_timeout(hwnd, LB_GETCOUNT_MSG, 0, 0)?.min(256);
    if count == 0 {
        return None;
    }
    let mut parts = Vec::new();
    let mut total_chars = 0_usize;
    for idx in 0..count {
        if parts.len() >= 32 {
            break;
        }
        let sel = send_msg_timeout(hwnd, LB_GETSEL_MSG, idx, 0).unwrap_or(0);
        if sel.cast_signed() <= 0 {
            continue;
        }
        if let Some(item) = read_listbox_item_text(hwnd, idx, limit) {
            total_chars = total_chars.saturating_add(item.chars().count() + 1);
            parts.push(item);
            if total_chars > limit {
                break;
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join("\n").chars().take(limit).collect())
}

fn read_listbox_selection(hwnd: HWND, limit: usize) -> Option<String> {
    // SAFETY: `GetWindowLongW` reads ListBox style flags.
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) };
    if (style & (LBS_MULTIPLESEL_STYLE | LBS_EXTENDEDSEL_STYLE)) != 0 {
        return read_listbox_multi(hwnd, limit);
    }
    let idx = send_msg_timeout(hwnd, LB_GETCURSEL_MSG, 0, 0)?;
    if idx.cast_signed() < 0 {
        return None;
    }
    read_listbox_item_text(hwnd, idx, limit).map(|s| s.chars().take(limit).collect())
}

fn probe_control_sel_bounds(hwnd: HWND, class_name: &str) -> Option<(i32, i32)> {
    let (mut start, mut end, mut packed) = (-1_i32, -1_i32, 0_i64);
    if is_edit_class_name(class_name) {
        let (mut sel_s, mut sel_e) = (0_u32, 0_u32);
        packed = send_msg_timeout(
            hwnd,
            EM_GETSEL_MSG,
            (&raw mut sel_s) as usize,
            (&raw mut sel_e) as isize,
        )
        .map_or(0, |v| v.cast_signed() as i64);
        start = sel_s.cast_signed();
        end = sel_e.cast_signed();
    } else if is_scintilla_class_name(class_name) {
        start = send_msg_timeout(hwnd, SCI_GETSELSTART_MSG, 0, 0)?
            .try_into()
            .ok()?;
        end = send_msg_timeout(hwnd, SCI_GETSELEND_MSG, 0, 0)?
            .try_into()
            .ok()?;
    } else if is_combobox_class_name(class_name) {
        packed = send_msg_timeout(hwnd, CB_GETEDITSEL_MSG, 0, 0)?.cast_signed() as i64;
    } else {
        return None;
    }
    resolve_selection_range(start, end, packed)
}

/// Attempts fast Win32 `SendMessageTimeoutW` selection extraction for Edit/Scintilla/ComboBox/`ListBox` controls.
#[must_use]
pub fn read_native_control_selection(hwnd: isize, limit: usize) -> Option<String> {
    if hwnd == 0 || limit == 0 {
        return None;
    }
    let raw_hwnd = hwnd as HWND;
    let class_name = get_window_class(raw_hwnd);
    if is_native_password_control(raw_hwnd, &class_name) {
        return None;
    }
    if is_listbox_class_name(&class_name) {
        return read_listbox_selection(raw_hwnd, limit);
    }
    let (sel_start, sel_end) = probe_control_sel_bounds(raw_hwnd, &class_name)?;
    let total_len = send_msg_timeout(raw_hwnd, WM_GETTEXTLENGTH_MSG, 0, 0)?;
    if total_len == 0 || total_len > 65_536 {
        return None;
    }
    let mut buf = vec![0_u16; total_len + 1];
    let copied = send_msg_timeout(
        raw_hwnd,
        WM_GETTEXT_MSG,
        buf.len(),
        buf.as_mut_ptr() as isize,
    )?;
    let end_u = usize::try_from(sel_end).ok()?.min(copied);
    let start_u = usize::try_from(sel_start).ok()?.min(end_u);
    if start_u == end_u {
        return None;
    }
    let selected = String::from_utf16_lossy(&buf[start_u..end_u]);
    let clean = sanitize_input(&selected);
    (!clean.trim().is_empty()).then(|| clean.chars().take(limit).collect())
}

fn variant_bool(val: &VARIANT, fallback: bool) -> bool {
    if val.vt() == VT_BOOL {
        // SAFETY: Variant tag verified as `VT_BOOL`.
        unsafe { bool::from(val.Anonymous.Anonymous.Anonymous.boolVal) }
    } else {
        fallback
    }
}

fn variant_i32(val: &VARIANT) -> i32 {
    if val.vt() == VT_I4 {
        // SAFETY: Variant tag verified as `VT_I4`.
        unsafe { val.Anonymous.Anonymous.Anonymous.lVal }
    } else {
        0
    }
}

fn variant_bstr(val: &VARIANT) -> String {
    if val.vt() == VT_BSTR {
        // SAFETY: Variant tag verified as `VT_BSTR`.
        let bstr = unsafe { &val.Anonymous.Anonymous.Anonymous.bstrVal };
        return bstr.to_string();
    }
    String::new()
}

fn uia_bool_prop(
    el: &IUIAutomationElement,
    prop_id: windows::Win32::UI::Accessibility::UIA_PROPERTY_ID,
    fallback: bool,
) -> bool {
    // SAFETY: `GetCurrentPropertyValue` returns an owned `VARIANT` dropped cleanly by `windows`.
    let Ok(val) = (unsafe { el.GetCurrentPropertyValue(prop_id) }) else {
        return fallback;
    };
    variant_bool(&val, fallback)
}

fn cached_bool(
    el: &IUIAutomationElement,
    prop_id: windows::Win32::UI::Accessibility::UIA_PROPERTY_ID,
    fallback: bool,
) -> bool {
    // SAFETY: `GetCachedPropertyValue` returns an owned `VARIANT` dropped cleanly by `windows`.
    let Ok(val) = (unsafe { el.GetCachedPropertyValue(prop_id) }) else {
        return fallback;
    };
    variant_bool(&val, fallback)
}

fn cached_i32(
    el: &IUIAutomationElement,
    prop_id: windows::Win32::UI::Accessibility::UIA_PROPERTY_ID,
) -> i32 {
    // SAFETY: `GetCachedPropertyValue` reads a pre-cached UIA property.
    unsafe { el.GetCachedPropertyValue(prop_id) }.map_or(0, |v| variant_i32(&v))
}

fn cached_bstr(
    el: &IUIAutomationElement,
    prop_id: windows::Win32::UI::Accessibility::UIA_PROPERTY_ID,
) -> String {
    // SAFETY: `GetCachedPropertyValue` reads a pre-cached UIA BSTR property.
    unsafe { el.GetCachedPropertyValue(prop_id) }
        .map_or_else(|_| String::new(), |v| variant_bstr(&v))
}

fn cached_is_password(el: &IUIAutomationElement) -> bool {
    cached_bool(el, UIA_IsPasswordPropertyId, false)
}

fn uia_rect_bounds(el: &IUIAutomationElement) -> [f64; 4] {
    // SAFETY: Reads cached bounding rectangle from `IUIAutomationElement`.
    let rect = unsafe { el.CachedBoundingRectangle() }
        .or_else(|_| unsafe { el.CurrentBoundingRectangle() })
        .unwrap_or_default();
    let left_x = f64::from(rect.left);
    let top_y = f64::from(rect.top);
    let width = f64::from(rect.right - rect.left);
    let height = f64::from(rect.bottom - rect.top);
    [left_x, top_y, width, height]
}

fn range_is_readonly(range: &IUIAutomationTextRange) -> bool {
    // SAFETY: Reads UIA attribute `UIA_IsReadOnlyAttributeId`.
    let Ok(val) = (unsafe { range.GetAttributeValue(UIA_IsReadOnlyAttributeId) }) else {
        return true;
    };
    variant_bool(&val, true)
}

fn range_bstr_text(range: &IUIAutomationTextRange, limit: i32) -> String {
    // SAFETY: `GetText` allocates a COM `BSTR` freed by `windows_core::BSTR` on drop.
    let Ok(bstr) = (unsafe { range.GetText(limit) }) else {
        return String::new();
    };
    bstr.to_string()
}

fn compare_ranges(a: &IUIAutomationTextRange, b: &IUIAutomationTextRange) -> bool {
    // SAFETY: Compares start endpoints on live UIA text ranges in the same apartment.
    let s = unsafe {
        a.CompareEndpoints(
            TextPatternRangeEndpoint_Start,
            b,
            TextPatternRangeEndpoint_Start,
        )
    };
    // SAFETY: Compares end endpoints on live UIA text ranges in the same apartment.
    let e = unsafe {
        a.CompareEndpoints(
            TextPatternRangeEndpoint_End,
            b,
            TextPatternRangeEndpoint_End,
        )
    };
    matches!((s, e), (Ok(0), Ok(0)))
}

struct UiaCaptureCtx {
    table: IGlobalInterfaceTable,
    api: IUIAutomation,
    el: IUIAutomationElement,
    window_hwnd: isize,
}

fn register_git_selection(
    ctx: UiaCaptureCtx,
    snapshot: UiaSelectionSnapshot,
) -> Result<i64, VnCoreError> {
    // SAFETY: Registers `IUIAutomation` into process GIT for safe cross-thread access.
    let api_cookie = unsafe {
        ctx.table
            .RegisterInterfaceInGlobal(&ctx.api, &IUIAutomation::IID)
    }
    .unwrap_or(0);
    // SAFETY: Registers `IUIAutomationElement` into process GIT.
    let element_cookie = unsafe {
        ctx.table
            .RegisterInterfaceInGlobal(&ctx.el, &IUIAutomationElement::IID)
    }
    .unwrap_or(0);
    let range_cookie = match snapshot.range {
        // SAFETY: Registers optional `IUIAutomationTextRange` into process GIT.
        Some(ref r) => unsafe {
            ctx.table
                .RegisterInterfaceInGlobal(r, &IUIAutomationTextRange::IID)
        }
        .unwrap_or(0),
        None => 0,
    };
    LEGACY_SELECTIONS.insert(LegacySelection {
        table: ctx.table,
        api_cookie,
        element_cookie,
        range_cookie,
        window: ctx.window_hwnd,
        text: snapshot.text,
        bounds: snapshot.bounds,
        editable: snapshot.editable,
        truncated: snapshot.truncated,
    })
}

struct UiaSelectionSnapshot {
    el: IUIAutomationElement,
    range: Option<IUIAutomationTextRange>,
    text: String,
    bounds: [f64; 4],
    editable: bool,
    truncated: bool,
}

fn bounds_valid(r: [f64; 4]) -> bool {
    r[0].is_finite()
        && r[1].is_finite()
        && r[2].is_finite()
        && r[3].is_finite()
        && r[2] > 0.0
        && r[3] > 0.0
}

fn bounds_contains(r: [f64; 4], pt: POINT) -> bool {
    let px = f64::from(pt.x);
    let py = f64::from(pt.y);
    bounds_valid(r) && px >= r[0] && px <= r[0] + r[2] && py >= r[1] && py <= r[1] + r[3]
}

fn unite_bounds(acc: &mut [f64; 4], other: [f64; 4]) {
    if !bounds_valid(other) {
        return;
    }
    if !bounds_valid(*acc) {
        *acc = other;
        return;
    }
    let right = (acc[0] + acc[2]).max(other[0] + other[2]);
    let bottom = (acc[1] + acc[3]).max(other[1] + other[3]);
    acc[0] = acc[0].min(other[0]);
    acc[1] = acc[1].min(other[1]);
    acc[2] = right - acc[0];
    acc[3] = bottom - acc[1];
}

struct OwnedSafeArray(*mut SAFEARRAY);

impl Drop for OwnedSafeArray {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was returned by COM and has not yet been destroyed.
            unsafe {
                let _ = SafeArrayDestroy(self.0);
            }
        }
    }
}

unsafe fn safearray_1d_len(
    arr: *mut SAFEARRAY,
    elem_bytes: usize,
    max_elems: usize,
) -> Option<usize> {
    // SAFETY: Caller passes a valid non-null `SAFEARRAY` pointer.
    let (dim, elem_size) = unsafe { (SafeArrayGetDim(arr), SafeArrayGetElemsize(arr)) };
    if dim != 1 || usize::try_from(elem_size).ok() != Some(elem_bytes) {
        return None;
    }
    // SAFETY: Queries 1-D SAFEARRAY bounds on a verified 1-D `SAFEARRAY`.
    let (low, high) = unsafe {
        (
            SafeArrayGetLBound(arr, 1).unwrap_or(0),
            SafeArrayGetUBound(arr, 1).unwrap_or(-1),
        )
    };
    (i64::from(high) - i64::from(low))
        .checked_add(1)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n > 0 && n <= max_elems)
}

fn read_safearray_quads(arr: *mut SAFEARRAY, acc: &mut [f64; 4]) {
    const MAX_SAFEARRAY_FLOATS: usize = 4096;
    let owned = OwnedSafeArray(arr);
    // SAFETY: `owned.0` is a non-null `SAFEARRAY` alive until `owned` drops.
    let Some(len) =
        (unsafe { safearray_1d_len(owned.0, std::mem::size_of::<f64>(), MAX_SAFEARRAY_FLOATS) })
    else {
        return;
    };
    let mut ptr: *mut c_void = std::ptr::null_mut();
    // SAFETY: Locks 1-D SAFEARRAY of `len` `f64` values and reads unaligned elements safely.
    unsafe {
        if SafeArrayAccessData(owned.0, &raw mut ptr).is_ok() && !ptr.is_null() {
            let base = ptr.cast::<f64>();
            for q in 0..(len / 4) {
                let idx = q * 4;
                let quad = [
                    base.add(idx).read_unaligned(),
                    base.add(idx + 1).read_unaligned(),
                    base.add(idx + 2).read_unaligned(),
                    base.add(idx + 3).read_unaligned(),
                ];
                unite_bounds(acc, quad);
            }
            let _ = SafeArrayUnaccessData(owned.0);
        }
    }
}

fn accumulate_range_rects(range: &IUIAutomationTextRange, acc: &mut [f64; 4]) {
    // SAFETY: `GetBoundingRectangles` transfers ownership of a COM `SAFEARRAY` freed by `OwnedSafeArray`.
    let Ok(arr) = (unsafe { range.GetBoundingRectangles() }) else {
        return;
    };
    if !arr.is_null() {
        read_safearray_quads(arr, acc);
    }
}

struct UiaScanReader {
    api: IUIAutomation,
    cache: IUIAutomationCacheRequest,
    children_cache: IUIAutomationCacheRequest,
    raw_walker: IUIAutomationTreeWalker,
    control_walker: IUIAutomationTreeWalker,
    visited: HashSet<Vec<i32>>,
    window: HWND,
    pid: u32,
    cursor: POINT,
    manual: bool,
    limit: usize,
    started_ms: u64,
}

struct UiaCreateParams<'a> {
    previous: Option<&'a LegacySelection>,
    window: HWND,
    pid: u32,
    cursor: POINT,
    manual: bool,
    limit: usize,
}

fn build_uia_caches(
    api: &IUIAutomation,
) -> Result<(IUIAutomationCacheRequest, IUIAutomationCacheRequest), VnCoreError> {
    // SAFETY: Configures UIA cache request + cloned children cache matching `SelectionAutomationReader.cpp:108-118`.
    unsafe {
        let cache = api
            .CreateCacheRequest()
            .map_err(|_| VnCoreError::Failure("CreateCacheRequest failed".to_owned()))?;
        let raw_cond = api
            .RawViewCondition()
            .map_err(|_| VnCoreError::Failure("RawViewCondition failed".to_owned()))?;
        let _ = cache.SetTreeFilter(&raw_cond);
        let _ = cache.SetTreeScope(TreeScope_Element);
        for prop in [
            UIA_RuntimeIdPropertyId,
            UIA_IsPasswordPropertyId,
            UIA_ControlTypePropertyId,
            UIA_NativeWindowHandlePropertyId,
            UIA_ProcessIdPropertyId,
            UIA_IsEnabledPropertyId,
            UIA_BoundingRectanglePropertyId,
            UIA_NamePropertyId,
            UIA_HelpTextPropertyId,
            UIA_ValueValuePropertyId,
            UIA_SelectionItemIsSelectedPropertyId,
            UIA_IsOffscreenPropertyId,
        ] {
            let _ = cache.AddProperty(prop);
        }
        for pat in [UIA_TextPatternId, UIA_SelectionPatternId] {
            let _ = cache.AddPattern(pat);
        }
        let children_cache = cache
            .Clone()
            .map_err(|_| VnCoreError::Failure("CacheRequest Clone failed".to_owned()))?;
        let _ = children_cache.SetTreeScope(TreeScope(TreeScope_Element.0 | TreeScope_Children.0));
        Ok((cache, children_cache))
    }
}

impl UiaScanReader {
    fn create(params: &UiaCreateParams<'_>) -> Result<Self, VnCoreError> {
        let api: IUIAutomation = if let Some(prev) = params.previous
            && let Some(reused) = prev.resolve::<IUIAutomation>(prev.api_cookie)
        {
            reused
        } else {
            // SAFETY: Standard `CUIAutomation8` activation in MTA COM apartment.
            unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }
                .map_err(|_| VnCoreError::Failure("CUIAutomation8 failed".to_owned()))?
        };
        let (cache, children_cache) = build_uia_caches(&api)?;
        // SAFETY: Retrieves raw and control tree walkers from live `IUIAutomation`.
        let (raw_walker, control_walker) = unsafe {
            let r = api
                .RawViewWalker()
                .map_err(|_| VnCoreError::Failure("RawViewWalker failed".to_owned()))?;
            let c = api
                .ControlViewWalker()
                .map_err(|_| VnCoreError::Failure("ControlViewWalker failed".to_owned()))?;
            (r, c)
        };
        // SAFETY: `GetTickCount64` reads monotonic tick counter.
        let started_ms = unsafe { GetTickCount64() };
        Ok(Self {
            api,
            cache,
            children_cache,
            raw_walker,
            control_walker,
            visited: HashSet::with_capacity(64),
            window: params.window,
            pid: params.pid,
            cursor: params.cursor,
            manual: params.manual,
            limit: params.limit,
            started_ms,
        })
    }

    fn within_budget(&self) -> bool {
        // SAFETY: `GetTickCount64` is thread-safe with zero preconditions.
        unsafe { GetTickCount64() }.saturating_sub(self.started_ms) < UIA_SCAN_BUDGET_MS
    }

    fn element_for_hwnd(&self, hwnd: isize) -> Option<IUIAutomationElement> {
        if hwnd == 0 || !self.within_budget() {
            return None;
        }
        // SAFETY: Queries cached root element for `hwnd`.
        unsafe {
            self.api
                .ElementFromHandleBuildCache(ComHwnd(hwnd as *mut _), &self.cache)
        }
        .ok()
    }

    fn at_point(&self, pt: POINT) -> Option<IUIAutomationElement> {
        if !self.within_budget() {
            return None;
        }
        // SAFETY: Queries cached element at desktop cursor coordinates.
        unsafe {
            self.api
                .ElementFromPointBuildCache(ComPoint { x: pt.x, y: pt.y }, &self.cache)
        }
        .ok()
    }

    fn parent_of(&self, el: &IUIAutomationElement, use_raw: bool) -> Option<IUIAutomationElement> {
        if !self.within_budget() {
            return None;
        }
        let walker = if use_raw {
            &self.raw_walker
        } else {
            &self.control_walker
        };
        // SAFETY: Walks parent element using cached view walker.
        unsafe { walker.GetParentElementBuildCache(el, &self.cache) }.ok()
    }

    fn same_window(&self, candidate: HWND) -> bool {
        if candidate.is_null() {
            return false;
        }
        // SAFETY: Win32 ancestor/child HWND comparisons matching `SelectionAutomationReader.cpp:140-145`.
        unsafe {
            let owner = GetAncestor(self.window, GA_ROOTOWNER);
            candidate == self.window
                || IsChild(self.window, candidate) != 0
                || GetAncestor(candidate, GA_ROOT) == self.window
                || GetAncestor(candidate, GA_ROOTOWNER) == self.window
                || (!owner.is_null() && GetAncestor(candidate, GA_ROOTOWNER) == owner)
        }
    }

    fn within_target_window(&self, el: &IUIAutomationElement) -> bool {
        let proc_id = cached_i32(el, UIA_ProcessIdPropertyId).cast_unsigned();
        // SAFETY: `GetCurrentProcessId` requires no preconditions.
        if proc_id == unsafe { GetCurrentProcessId() } && self.pid != proc_id {
            return false;
        }
        let direct = cached_i32(el, UIA_NativeWindowHandlePropertyId) as isize as HWND;
        if !direct.is_null() {
            return self.same_window(direct);
        }
        let mut cur = Some(el.clone());
        for _ in 0..24 {
            let Some(ref node) = cur else {
                break;
            };
            if !self.within_budget() {
                break;
            }
            let h = cached_i32(node, UIA_NativeWindowHandlePropertyId) as isize as HWND;
            if !h.is_null() {
                return self.same_window(h);
            }
            cur = self.parent_of(node, false);
        }
        false
    }

    fn mark_seen(&mut self, el: &IUIAutomationElement) -> bool {
        const MAX_RUNTIME_ID_ELEMS: usize = 64;
        // SAFETY: Reads cached `UIA_RuntimeIdPropertyId` SAFEARRAY<i32> to deduplicate visited nodes.
        let Ok(val) = (unsafe { el.GetCachedPropertyValue(UIA_RuntimeIdPropertyId) }) else {
            return false;
        };
        if val.vt() != (VT_ARRAY | VT_I4) {
            return false;
        }
        // SAFETY: `val` is `VT_ARRAY | VT_I4`; `SafeArrayAccessData`/`UnaccessData` read the `i32` IDs.
        unsafe {
            let arr: *const SAFEARRAY = val.Anonymous.Anonymous.Anonymous.parray;
            let arr_mut = arr.cast_mut();
            let Some(len) = (!arr_mut.is_null())
                .then(|| {
                    safearray_1d_len(arr_mut, std::mem::size_of::<i32>(), MAX_RUNTIME_ID_ELEMS)
                })
                .flatten()
            else {
                return false;
            };
            let mut ptr: *mut c_void = std::ptr::null_mut();
            if SafeArrayAccessData(arr_mut, &raw mut ptr).is_err() || ptr.is_null() {
                return false;
            }
            let base = ptr.cast::<i32>();
            let key: Vec<i32> = (0..len).map(|i| base.add(i).read_unaligned()).collect();
            let _ = SafeArrayUnaccessData(arr_mut);
            !self.visited.insert(key)
        }
    }

    fn append_range_text(limit: usize, range: &IUIAutomationTextRange, combined: &mut String) {
        if combined.chars().count() > limit {
            return;
        }
        let req_len = i32::try_from(limit.saturating_add(256)).unwrap_or(4352);
        let part = sanitize_input(&range_bstr_text(range, req_len));
        if !part.trim().is_empty() {
            if !combined.is_empty() {
                combined.push('\n');
            }
            combined.push_str(&part);
        }
    }

    fn collect_ranges_selection(
        &self,
        ranges: &windows::Win32::UI::Accessibility::IUIAutomationTextRangeArray,
        count: i32,
    ) -> (String, [f64; 4], Option<IUIAutomationTextRange>) {
        let mut combined = String::new();
        let mut acc_bounds = [0.0_f64; 4];
        let mut single: Option<IUIAutomationTextRange> = None;
        for i in 0..count.min(128) {
            if !self.within_budget() {
                break;
            }
            // SAFETY: `i < count` within `GetSelection` range array.
            let Ok(range) = (unsafe { ranges.GetElement(i) }) else {
                continue;
            };
            // SAFETY: Compares start vs end to skip collapsed caret ranges.
            let non_empty = unsafe {
                range.CompareEndpoints(
                    TextPatternRangeEndpoint_Start,
                    &range,
                    TextPatternRangeEndpoint_End,
                )
            }
            .is_ok_and(|delta| delta != 0);
            if !non_empty {
                continue;
            }
            if count == 1 {
                single = Some(range.clone());
            }
            Self::append_range_text(self.limit, &range, &mut combined);
            accumulate_range_rects(&range, &mut acc_bounds);
        }
        (combined, acc_bounds, single)
    }

    fn resolve_text_bounds(&self, el: &IUIAutomationElement, acc_bounds: [f64; 4]) -> [f64; 4] {
        if bounds_valid(acc_bounds) {
            return acc_bounds;
        }
        let ctrl = uia_rect_bounds(el);
        if self.manual || !bounds_valid(ctrl) || bounds_contains(ctrl, self.cursor) {
            [f64::from(self.cursor.x), f64::from(self.cursor.y), 1.0, 1.0]
        } else {
            [ctrl[0] + ctrl[2], ctrl[1] + ctrl[3], 1.0, 1.0]
        }
    }

    fn read_text_pattern(&self, el: &IUIAutomationElement) -> Option<UiaSelectionSnapshot> {
        if !self.within_budget()
            || cached_is_password(el)
            || cached_bool(el, UIA_IsOffscreenPropertyId, false)
        {
            return None;
        }
        // SAFETY: Queries cached `UIA_TextPatternId` and active selection ranges.
        let pattern: IUIAutomationTextPattern =
            unsafe { el.GetCachedPatternAs(UIA_TextPatternId) }.ok()?;
        // SAFETY: Queries `GetSelection` on `IUIAutomationTextPattern`.
        let ranges = unsafe { pattern.GetSelection() }.ok()?;
        // SAFETY: Reads array length.
        let count = unsafe { ranges.Length() }.unwrap_or(0);
        if count <= 0 {
            return None;
        }
        let (combined, acc_bounds, single) = self.collect_ranges_selection(&ranges, count);
        let clean = sanitize_input(&combined);
        if clean.trim().is_empty() {
            return None;
        }
        let truncated = clean.chars().count() > self.limit;
        let ctrl_type = cached_i32(el, UIA_ControlTypePropertyId);
        let editable = cached_bool(el, UIA_IsEnabledPropertyId, false)
            && !truncated
            && count == 1
            && single.as_ref().is_some_and(|r| !range_is_readonly(r))
            && (ctrl_type == UIA_EditControlTypeId.0 || ctrl_type == UIA_DocumentControlTypeId.0);
        // SAFETY: Clones selected range for GIT storage.
        let cloned = single.and_then(|r| unsafe { r.Clone() }.ok());
        Some(UiaSelectionSnapshot {
            el: el.clone(),
            range: cloned,
            text: clean.chars().take(self.limit).collect(),
            bounds: self.resolve_text_bounds(el, acc_bounds),
            editable,
            truncated,
        })
    }

    fn collect_child_names(&self, el: &IUIAutomationElement) -> String {
        // SAFETY: Fetches cached immediate children up to 8 for composite list item names.
        let Ok(updated) = (unsafe { el.BuildUpdatedCache(&self.children_cache) }) else {
            return String::new();
        };
        // SAFETY: Reads cached children array from updated element.
        let Ok(children) = (unsafe { updated.GetCachedChildren() }) else {
            return String::new();
        };
        // SAFETY: Reads children array length bounded to 8.
        let count = unsafe { children.Length() }.unwrap_or(0).min(8);
        let mut out = String::new();
        for i in 0..count {
            if !self.within_budget() {
                break;
            }
            // SAFETY: `i < count` within cached children array.
            if let Ok(child) = unsafe { children.GetElement(i) }
                && !cached_is_password(&child)
            {
                let name = sanitize_input(&cached_bstr(&child, UIA_NamePropertyId));
                if !name.trim().is_empty() {
                    if !out.is_empty() {
                        out.push(' ');
                    }
                    out.push_str(&name);
                }
            }
        }
        out
    }

    fn single_item_text(&self, el: &IUIAutomationElement) -> String {
        if cached_is_password(el) {
            return String::new();
        }
        for prop in [
            UIA_ValueValuePropertyId,
            UIA_NamePropertyId,
            UIA_HelpTextPropertyId,
        ] {
            let val = sanitize_input(&cached_bstr(el, prop));
            if !val.trim().is_empty() {
                return val;
            }
        }
        self.collect_child_names(el)
    }

    fn make_fallback_snapshot(&self, el: IUIAutomationElement, text: &str) -> UiaSelectionSnapshot {
        let r = uia_rect_bounds(&el);
        let bounds = if bounds_valid(r) && !bounds_contains(r, self.cursor) {
            r
        } else {
            [f64::from(self.cursor.x), f64::from(self.cursor.y), 1.0, 1.0]
        };
        let truncated = text.chars().count() > self.limit;
        UiaSelectionSnapshot {
            el,
            range: None,
            text: text.chars().take(self.limit).collect(),
            bounds,
            editable: false,
            truncated,
        }
    }

    fn append_selection_item(
        &self,
        raw_item: &IUIAutomationElement,
        first: &mut Option<IUIAutomationElement>,
        text: &mut String,
    ) {
        // SAFETY: Populates cached properties onto selected item.
        let Ok(item) = (unsafe { raw_item.BuildUpdatedCache(&self.cache) }) else {
            return;
        };
        if cached_is_password(&item) {
            return;
        }
        if first.is_none() {
            *first = Some(item.clone());
        }
        let part = self.single_item_text(&item);
        if !part.trim().is_empty() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&part);
        }
    }

    fn read_selection_pattern_container(
        &self,
        container: &IUIAutomationElement,
    ) -> Option<UiaSelectionSnapshot> {
        let ctype = cached_i32(container, UIA_ControlTypePropertyId);
        let supported = [
            UIA_ListControlTypeId.0,
            UIA_TreeControlTypeId.0,
            UIA_ComboBoxControlTypeId.0,
            UIA_DataGridControlTypeId.0,
        ]
        .contains(&ctype);
        if !supported {
            return None;
        }
        // SAFETY: Queries cached `UIA_SelectionPatternId` on container control.
        let sel_pat = unsafe {
            container.GetCachedPatternAs::<IUIAutomationSelectionPattern>(UIA_SelectionPatternId)
        }
        .ok()?;
        // SAFETY: Queries current selected elements from selection pattern.
        let items = unsafe { sel_pat.GetCurrentSelection() }.ok()?;
        // SAFETY: Reads array length bounded to 32.
        let count = unsafe { items.Length() }.unwrap_or(0).min(32);
        let mut text = String::new();
        let mut first: Option<IUIAutomationElement> = None;
        for i in 0..count {
            if !self.within_budget() {
                break;
            }
            // SAFETY: `i < count` within selection items array.
            if let Ok(raw_item) = unsafe { items.GetElement(i) } {
                self.append_selection_item(&raw_item, &mut first, &mut text);
            }
        }
        let first_el = first?;
        (!text.trim().is_empty()).then(|| self.make_fallback_snapshot(first_el, &text))
    }

    fn fallback_selection(&self, el: &IUIAutomationElement) -> Option<UiaSelectionSnapshot> {
        let mut cur = Some(el.clone());
        for _ in 0..4 {
            let Some(ref container) = cur else {
                break;
            };
            if !self.within_budget() || cached_is_password(container) {
                break;
            }
            if let Some(snap) = self.read_selection_pattern_container(container) {
                return Some(snap);
            }
            cur = self.parent_of(container, false);
        }
        let itype = cached_i32(el, UIA_ControlTypePropertyId);
        if cached_bool(el, UIA_SelectionItemIsSelectedPropertyId, false)
            && (itype == UIA_DataItemControlTypeId.0
                || itype == UIA_ListItemControlTypeId.0
                || itype == UIA_TreeItemControlTypeId.0)
        {
            let text = self.single_item_text(el);
            if !text.trim().is_empty() {
                return Some(self.make_fallback_snapshot(el.clone(), &text));
            }
        }
        None
    }

    fn walk_seed_ancestors(
        &mut self,
        seed: &IUIAutomationElement,
        protected_input: &mut bool,
    ) -> Option<UiaSelectionSnapshot> {
        let mut current = Some(seed.clone());
        let mut candidate: Option<UiaSelectionSnapshot> = None;
        for depth in 0..64 {
            let Some(el) = current.take() else {
                break;
            };
            if !self.within_budget() {
                break;
            }
            if cached_is_password(&el) {
                *protected_input = true;
                return None;
            }
            if self.mark_seen(&el) {
                break;
            }
            if let Some(res) = self.read_text_pattern(&el) {
                if cached_i32(&el, UIA_ControlTypePropertyId) == UIA_DocumentControlTypeId.0 {
                    return Some(res);
                }
                if candidate.is_none() {
                    candidate = Some(res);
                }
            }
            if cached_i32(&el, UIA_NativeWindowHandlePropertyId) as isize as HWND == self.window {
                break;
            }
            current = self.parent_of(&el, depth < 48);
        }
        candidate
    }

    fn enqueue_cached_children(
        &self,
        node: &IUIAutomationElement,
        depth_and_nodes: (usize, usize),
        pending: &mut VecDeque<(IUIAutomationElement, usize)>,
    ) {
        let (depth, nodes) = depth_and_nodes;
        // SAFETY: Fetches immediate children as one cached COM batch.
        let Ok(updated) = (unsafe { node.BuildUpdatedCache(&self.children_cache) }) else {
            return;
        };
        // SAFETY: Reads cached children array from updated element.
        let Ok(children) = (unsafe { updated.GetCachedChildren() }) else {
            return;
        };
        // SAFETY: Reads children length bounded to 32.
        let count = unsafe { children.Length() }.unwrap_or(0).min(32);
        for i in 0..count {
            if pending.len() + nodes >= UIA_MAX_BFS_NODES {
                break;
            }
            // SAFETY: `i < count` within cached children array.
            if let Ok(child) = unsafe { children.GetElement(i) } {
                pending.push_back((child, depth + 1));
            }
        }
    }

    fn bfs_single_container(
        &mut self,
        container: &IUIAutomationElement,
    ) -> Option<UiaSelectionSnapshot> {
        let mut pending: VecDeque<(IUIAutomationElement, usize)> = VecDeque::new();
        pending.push_back((container.clone(), 0));
        let (mut nodes, mut texts) = (0_usize, 0_usize);
        while let Some((node, depth)) = pending.pop_front() {
            if nodes >= UIA_MAX_BFS_NODES
                || texts >= UIA_MAX_TEXT_PROVIDERS
                || !self.within_budget()
            {
                break;
            }
            nodes += 1;
            if cached_is_password(&node) || cached_bool(&node, UIA_IsOffscreenPropertyId, false) {
                continue;
            }
            if !self.mark_seen(&node) {
                // SAFETY: Probes cached `UIA_TextPatternId` presence before reading selection.
                if unsafe { node.GetCachedPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) }
                    .is_ok()
                {
                    texts += 1;
                    if let Some(res) = self.read_text_pattern(&node) {
                        return Some(res);
                    }
                }
            }
            if depth < UIA_MAX_BFS_DEPTH {
                self.enqueue_cached_children(&node, (depth, nodes), &mut pending);
            }
        }
        None
    }

    fn bfs_containers(
        &mut self,
        containers: &[Option<IUIAutomationElement>],
    ) -> Option<UiaSelectionSnapshot> {
        for container in containers.iter().flatten() {
            if !self.within_budget()
                || !self.within_target_window(container)
                || cached_is_password(container)
            {
                continue;
            }
            if let Some(found) = self.bfs_single_container(container) {
                return Some(found);
            }
        }
        None
    }

    fn collect_scan_seeds(
        &self,
        point: Option<&IUIAutomationElement>,
        focused: Option<&IUIAutomationElement>,
        focus: Option<&IUIAutomationElement>,
    ) -> Vec<Option<IUIAutomationElement>> {
        let mut seeds = vec![point.cloned(), focused.cloned(), focus.cloned()];
        if self.manual {
            for (dx, dy) in [(-6, 0), (6, 0), (0, -6), (0, 6)] {
                if self.within_budget() {
                    seeds.push(self.at_point(POINT {
                        x: self.cursor.x + dx,
                        y: self.cursor.y + dy,
                    }));
                }
            }
        }
        seeds
    }

    fn scan_seeds(
        &mut self,
        seeds: Vec<Option<IUIAutomationElement>>,
        protected_input: &mut bool,
    ) -> Option<UiaSelectionSnapshot> {
        for seed in seeds.into_iter().flatten() {
            if !self.within_budget()
                || cached_bool(&seed, UIA_IsOffscreenPropertyId, false)
                || !self.within_target_window(&seed)
            {
                continue;
            }
            if let Some(found) = self.walk_seed_ancestors(&seed, protected_input) {
                return Some(found);
            }
            if *protected_input {
                return None;
            }
        }
        None
    }

    fn scan(
        &mut self,
        focus_hwnd: isize,
        protected_input: &mut bool,
    ) -> Option<UiaSelectionSnapshot> {
        // SAFETY: Probes currently focused UIA element with cache request.
        let focused = unsafe { self.api.GetFocusedElementBuildCache(&self.cache) }.ok();
        if focused
            .as_ref()
            .is_some_and(|f| self.within_target_window(f) && cached_is_password(f))
        {
            *protected_input = true;
            return None;
        }
        let point = self.at_point(self.cursor);
        let focus = self
            .same_window(focus_hwnd as HWND)
            .then(|| self.element_for_hwnd(focus_hwnd))
            .flatten();
        let root = self.element_for_hwnd(self.window as isize);
        let seeds = self.collect_scan_seeds(point.as_ref(), focused.as_ref(), focus.as_ref());
        if let Some(found) = self.scan_seeds(seeds, protected_input) {
            return Some(found);
        }
        if *protected_input {
            return None;
        }
        let bfs_containers = [point.clone(), focus.clone(), focused.clone(), root.clone()];
        self.bfs_containers(&bfs_containers)
            .or_else(|| self.scan_manual_fallbacks([point, focused, focus, root]))
    }

    fn scan_manual_fallbacks(
        &self,
        candidates: [Option<IUIAutomationElement>; 4],
    ) -> Option<UiaSelectionSnapshot> {
        if !self.manual {
            return None;
        }
        for candidate in candidates.into_iter().flatten() {
            if self.within_budget()
                && self.within_target_window(&candidate)
                && !cached_is_password(&candidate)
                && !cached_bool(&candidate, UIA_IsOffscreenPropertyId, false)
                && let Some(res) = self.fallback_selection(&candidate)
            {
                return Some(res);
            }
        }
        None
    }
}

/// Request parameters for [`capture_selection_handle`].
#[derive(Debug, Clone, Copy)]
pub struct SelectionCaptureReq {
    /// Foreground window HWND.
    pub window_hwnd: isize,
    /// Optional focused child control HWND.
    pub focus_hwnd: isize,
    /// Previous selection handle whose `IUIAutomation` COM object may be reused.
    pub previous_handle: i64,
    /// Allow capturing selections inside the V-Notch process itself.
    pub allow_self: bool,
    /// Explicit manual capture (enables pointer jitter offsets and list/tree fallbacks).
    pub manual: bool,
    /// Maximum character length to read.
    pub limit: usize,
}

fn capture_native_fallback(
    req: SelectionCaptureReq,
    reader: UiaScanReader,
    table: IGlobalInterfaceTable,
    cursor: POINT,
) -> Result<(Option<i64>, bool), VnCoreError> {
    let native_target = if req.focus_hwnd != 0 {
        req.focus_hwnd
    } else {
        req.window_hwnd
    };
    let Some(native_text) = read_native_control_selection(native_target, req.limit) else {
        return Ok((None, false));
    };
    let Some(fallback_el) = reader
        .element_for_hwnd(native_target)
        .or_else(|| reader.element_for_hwnd(req.window_hwnd))
    else {
        return Ok((None, false));
    };
    let truncated = native_text.chars().count() > req.limit;
    let handle = register_git_selection(
        UiaCaptureCtx {
            table,
            api: reader.api,
            el: fallback_el.clone(),
            window_hwnd: req.window_hwnd,
        },
        UiaSelectionSnapshot {
            el: fallback_el,
            range: None,
            text: native_text.chars().take(req.limit).collect(),
            bounds: [f64::from(cursor.x), f64::from(cursor.y), 1.0, 1.0],
            editable: false,
            truncated,
        },
    )?;
    Ok((Some(handle), false))
}

/// Captures the active selection for `req` via UIA (`LEGACY_SELECTIONS`) or native Win32 fallback.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] when COM UIAutomation initialization fails or handle table is exhausted.
fn is_blocked_system_process_name(name: &str) -> bool {
    let stem = normalize_app_name(name.trim());
    stem.eq_ignore_ascii_case("logonui")
        || stem.eq_ignore_ascii_case("credentialuibroker")
        || stem.eq_ignore_ascii_case("lockapp")
}

fn is_blocked_system_pid(pid: u32) -> bool {
    // SAFETY: Queries limited process info solely to inspect the executable image name.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return true;
    }
    let mut buf = [0_u16; 1024];
    let mut len = u32::try_from(buf.len()).unwrap_or(1024);
    // SAFETY: `handle` is valid and `buf` holds `len` writable UTF-16 code units.
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &raw mut len) };
    // SAFETY: `handle` was opened by `OpenProcess` above.
    unsafe {
        let _ = CloseHandle(handle);
    }
    if ok == 0 || len == 0 {
        return true;
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    let exe_name = full.rsplit(['\\', '/']).next().unwrap_or(&full);
    is_blocked_system_process_name(exe_name)
}

fn window_capture_pid(window: HWND, allow_self: bool) -> Option<u32> {
    let mut pid = 0_u32;
    // SAFETY: `pid` is a valid stack pointer.
    unsafe { GetWindowThreadProcessId(window, &raw mut pid) };
    // SAFETY: `GetCurrentProcessId` requires no preconditions.
    let self_pid = unsafe { GetCurrentProcessId() };
    (!window.is_null()
        && pid != 0
        && (allow_self || pid != self_pid)
        && !is_blocked_system_pid(pid))
    .then_some(pid)
}

fn create_git_table() -> Result<IGlobalInterfaceTable, VnCoreError> {
    // SAFETY: Standard Win32 GIT creation in MTA COM apartment.
    unsafe {
        CoCreateInstance(
            &CLSID_STD_GLOBAL_INTERFACE_TABLE,
            None,
            CLSCTX_INPROC_SERVER,
        )
    }
    .map_err(|_| VnCoreError::Failure("IGlobalInterfaceTable failed".to_owned()))
}

fn read_cursor_point() -> POINT {
    let mut cursor = POINT { x: 0, y: 0 };
    // SAFETY: `GetCursorPos` reads current cursor screen coordinates.
    unsafe {
        let _ = GetCursorPos(&raw mut cursor);
    }
    cursor
}

/// Captures the active selection from `req.window_hwnd` (`req.focus_hwnd` hint) via UIA or native controls.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] when COM UIAutomation initialization fails or handle table is exhausted.
pub fn capture_selection_handle(
    req: SelectionCaptureReq,
) -> Result<(Option<i64>, bool), VnCoreError> {
    let _com = ComMtaGuard::enter_mta();
    let window = req.window_hwnd as HWND;
    let Some(pid) = window_capture_pid(window, req.allow_self) else {
        return Ok((None, false));
    };
    let cursor = read_cursor_point();
    let table = create_git_table()?;
    let previous = LEGACY_SELECTIONS.acquire(req.previous_handle);
    let mut reader = UiaScanReader::create(&UiaCreateParams {
        previous: previous.as_deref(),
        window,
        pid,
        cursor,
        manual: req.manual,
        limit: req.limit.clamp(1, 65_536),
    })?;
    let mut protected = false;
    if let Some(snapshot) = reader.scan(req.focus_hwnd, &mut protected) {
        let el = snapshot.el.clone();
        let ctx = UiaCaptureCtx {
            table,
            api: reader.api,
            el,
            window_hwnd: req.window_hwnd,
        };
        return Ok((Some(register_git_selection(ctx, snapshot)?), false));
    }
    if protected {
        return Ok((None, true));
    }
    capture_native_fallback(req, reader, table, cursor)
}

/// Checks if two legacy selection handles point to the same UIA element and range.
#[must_use]
pub fn selections_are_same(first: i64, second: i64) -> bool {
    let _com = ComMtaGuard::enter_mta();
    let (Some(a), Some(b)) = (
        LEGACY_SELECTIONS.acquire(first),
        LEGACY_SELECTIONS.acquire(second),
    ) else {
        return false;
    };
    if a.window != b.window {
        return false;
    }
    let (Some(api), Some(el_a), Some(el_b), Some(r_a), Some(r_b)) = (
        a.resolve::<IUIAutomation>(a.api_cookie),
        a.resolve::<IUIAutomationElement>(a.element_cookie),
        b.resolve::<IUIAutomationElement>(b.element_cookie),
        a.resolve::<IUIAutomationTextRange>(a.range_cookie),
        b.resolve::<IUIAutomationTextRange>(b.range_cookie),
    ) else {
        return false;
    };
    // SAFETY: Compares live elements resolved into the current MTA apartment.
    let same_el = unsafe { api.CompareElements(&el_a, &el_b) }.is_ok_and(bool::from);
    same_el && compare_ranges(&r_a, &r_b)
}

fn any_modifier_down() -> bool {
    const MODS: [i32; 5] = [
        VK_SHIFT as i32,
        VK_CONTROL as i32,
        VK_MENU as i32,
        VK_LWIN as i32,
        VK_RWIN as i32,
    ];
    MODS.iter().any(|&vk| {
        // SAFETY: `GetAsyncKeyState` is thread-safe for virtual key queries.
        (unsafe { GetAsyncKeyState(vk) } & 0x8000_u16.cast_signed()) != 0
    })
}

fn push_unicode_key(inputs: &mut Vec<INPUT>, scan: u16, up: bool) {
    let flags = if up {
        KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
    } else {
        KEYEVENTF_UNICODE
    };
    inputs.push(INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: 0,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    });
}

/// Sends Unicode text via `SendInput` (`KEYEVENTF_UNICODE`) when `can_send_unicode_input` allows.
///
/// # Errors
/// Returns [`VnCoreError::LimitExceeded`] if generated `INPUT` count overflows `u32`.
pub fn send_unicode_replacement(text: &str) -> Result<bool, VnCoreError> {
    if !can_send_unicode_input(text) {
        return Ok(false);
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.is_empty() {
        return Ok(false);
    }
    let mut inputs = Vec::with_capacity(units.len() * 2);
    for unit in units {
        push_unicode_key(&mut inputs, unit, false);
        push_unicode_key(&mut inputs, unit, true);
    }
    let count =
        u32::try_from(inputs.len()).map_err(|_| VnCoreError::LimitExceeded("too many inputs"))?;
    let size = i32::try_from(std::mem::size_of::<INPUT>()).unwrap_or(40);
    // SAFETY: `inputs` is a contiguous initialized slice of `INPUT` structs.
    Ok(unsafe { SendInput(count, inputs.as_ptr(), size) } == count)
}

fn validate_live_selection(
    pattern: &IUIAutomationTextPattern,
    range: &IUIAutomationTextRange,
    expected: &str,
    expected_chars: i32,
) -> bool {
    // SAFETY: Reads active selection from `IUIAutomationTextPattern`.
    let Ok(sel) = (unsafe { pattern.GetSelection() }) else {
        return false;
    };
    // SAFETY: Checks selected range count.
    if unsafe { sel.Length() }.unwrap_or(0) != 1 {
        return false;
    }
    // SAFETY: Reads range 0 after confirming `Length() == 1`.
    let Ok(cur) = (unsafe { sel.GetElement(0) }) else {
        return false;
    };
    compare_ranges(range, &cur) && range_bstr_text(&cur, expected_chars + 1) == expected
}

struct ValuePatternReplace<'a> {
    el: &'a IUIAutomationElement,
    pattern: &'a IUIAutomationTextPattern,
    range: &'a IUIAutomationTextRange,
    window: isize,
    expected: &'a str,
    replacement: &'a str,
    cancelled: &'a dyn Fn() -> bool,
}

fn build_replaced_document(
    ctx: &ValuePatternReplace<'_>,
    doc: &IUIAutomationTextRange,
    cur_val: &BSTR,
) -> Option<(String, String)> {
    let original = range_bstr_text(doc, 20_001);
    if original.chars().count() > 20_000 || cur_val != original.as_str() {
        return None;
    }
    // SAFETY: Clones `DocumentRange` to measure prefix before selection start.
    let prefix = unsafe { doc.Clone() }.ok()?;
    // SAFETY: Moves cloned prefix endpoint to start of active range.
    unsafe {
        prefix
            .MoveEndpointByRange(
                TextPatternRangeEndpoint_End,
                ctx.range,
                TextPatternRangeEndpoint_Start,
            )
            .ok()?;
    }
    let offset_text = range_bstr_text(&prefix, 20_001);
    let rest = original
        .strip_prefix(&offset_text)?
        .strip_prefix(ctx.expected)?;
    let mut changed = offset_text;
    changed.push_str(ctx.replacement);
    changed.push_str(rest);
    Some((original, changed))
}

fn try_value_pattern_replace(ctx: &ValuePatternReplace<'_>) -> Option<i32> {
    // SAFETY: Queries `UIA_ValuePatternId`.
    let val_pat = unsafe {
        ctx.el
            .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
    }
    .ok()?;
    // SAFETY: Reads read-only property from live `IUIAutomationValuePattern`.
    if bool::from(unsafe { val_pat.CurrentIsReadOnly() }.ok()?) {
        return None;
    }
    // SAFETY: Queries `DocumentRange` on live `IUIAutomationTextPattern`.
    let doc = unsafe { ctx.pattern.DocumentRange() }.ok()?;
    // SAFETY: Reads current string value from live `IUIAutomationValuePattern`.
    let cur_val = unsafe { val_pat.CurrentValue() }.ok()?;
    let (original, changed) = build_replaced_document(ctx, &doc, &cur_val)?;
    // SAFETY: Verifies foreground window unchanged before `SetValue`.
    let fg = (unsafe { GetForegroundWindow() }) as isize;
    // SAFETY: Re-reads current value for race detection.
    let verify = unsafe { val_pat.CurrentValue() }.ok()?;
    let expected_chars = i32::try_from(ctx.expected.chars().count()).unwrap_or(4096);
    if (ctx.cancelled)()
        || fg != ctx.window
        || !validate_live_selection(ctx.pattern, ctx.range, ctx.expected, expected_chars)
        || verify != original.as_str()
    {
        return Some(0);
    }
    let bstr = BSTR::from(changed.as_str());
    // SAFETY: `bstr` is a valid COM `BSTR` owned across `SetValue`.
    let ok = !(ctx.cancelled)() && unsafe { val_pat.SetValue(&bstr) }.is_ok();
    Some(i32::from(ok))
}

fn focus_and_validate_target(ctx: &ValuePatternReplace<'_>) -> bool {
    let expected_chars = i32::try_from(ctx.expected.chars().count()).unwrap_or(4096);
    // SAFETY: Focuses target HWND before re-verifying selection.
    let set_fg = unsafe { SetForegroundWindow(ctx.window as HWND) } != 0;
    // SAFETY: Focuses target UIA element.
    let set_el = unsafe { ctx.el.SetFocus() }.is_ok();
    // SAFETY: Checks foreground window remained target HWND.
    let is_fg = (unsafe { GetForegroundWindow() }) as isize == ctx.window;
    validate_live_selection(ctx.pattern, ctx.range, ctx.expected, expected_chars)
        && set_fg
        && set_el
        && is_fg
        && validate_live_selection(ctx.pattern, ctx.range, ctx.expected, expected_chars)
}

fn foreground_matches_window(target_window: isize) -> bool {
    // SAFETY: `GetForegroundWindow` is safe on any thread.
    let fg = unsafe { GetForegroundWindow() };
    let mut pid = 0_u32;
    // SAFETY: `pid` is a valid stack pointer.
    unsafe { GetWindowThreadProcessId(fg, &raw mut pid) };
    // SAFETY: Thread-safe process ID lookup.
    let self_pid = unsafe { GetCurrentProcessId() };
    (fg as isize) == target_window || pid == self_pid
}

fn acquire_editable_target(
    handle: i64,
) -> Option<(
    isize,
    IUIAutomationElement,
    IUIAutomationTextPattern,
    IUIAutomationTextRange,
)> {
    let state = LEGACY_SELECTIONS.acquire(handle)?;
    if !state.editable || state.range_cookie == 0 || !foreground_matches_window(state.window) {
        return None;
    }
    let el = state.resolve::<IUIAutomationElement>(state.element_cookie)?;
    let range = state.resolve::<IUIAutomationTextRange>(state.range_cookie)?;
    if any_modifier_down()
        || uia_bool_prop(&el, UIA_IsPasswordPropertyId, false)
        || range_is_readonly(&range)
    {
        return None;
    }
    // SAFETY: Queries `UIA_TextPatternId` on the resolved element.
    let pattern =
        unsafe { el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) }.ok()?;
    Some((state.window, el, pattern, range))
}

/// Prepares or applies in-place UIA `ValuePattern` / `Range::Select` replacement for `handle`.
///
/// Outcome: `0` = not ready/cancelled, `1` = replaced directly via `ValuePattern`, `2` = selected for `SendInput`.
pub fn prepare_replace_selection(
    handle: i64,
    expected: &str,
    replacement: &str,
    cancelled: impl Fn() -> bool,
) -> i32 {
    if cancelled() || replacement.contains('\0') {
        return 0;
    }
    let _com = ComMtaGuard::enter_mta();
    let Some((window, el, pattern, range)) = acquire_editable_target(handle) else {
        return 0;
    };
    let replace_ctx = ValuePatternReplace {
        el: &el,
        pattern: &pattern,
        range: &range,
        window,
        expected,
        replacement,
        cancelled: &cancelled,
    };
    if !focus_and_validate_target(&replace_ctx) {
        return 0;
    }
    if let Some(res) = try_value_pattern_replace(&replace_ctx) {
        return res;
    }
    let expected_chars = i32::try_from(expected.chars().count()).unwrap_or(4096);
    // SAFETY: Re-selects target text range for fallback `SendInput` replacement.
    let selected = unsafe { range.Select() }.is_ok();
    // SAFETY: Confirms foreground window stayed active after `Select`.
    let still_fg = (unsafe { GetForegroundWindow() }) as isize == window;
    if !cancelled()
        && validate_live_selection(&pattern, &range, expected, expected_chars)
        && selected
        && still_fg
    {
        return 2;
    }
    0
}

/// Events published by the ABI 2.2 `SelectionReader` worker onto its [`EventQueue`].
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SelectionEvent {
    /// Text selection captured from foreground UIA or native Win32 control.
    SelectionObserved {
        /// Handle registered in [`LEGACY_SELECTIONS`] (`0` when empty).
        selection_id: i64,
        /// Captured selected UTF-8 text.
        text: String,
        /// Screen-space bounding rectangle `[x, y, width, height]`.
        bounds: [f64; 4],
        /// Whether target selection is editable.
        editable: bool,
        /// Whether text hit max limit.
        truncated: bool,
        /// True if element was a password/protected input.
        protected_input: bool,
        /// Manual scan version associated with this result (`None` for automatic watch).
        #[serde(skip_serializing_if = "Option::is_none")]
        manual_version: Option<u64>,
    },
    /// Manual scan finished without a selectable/accessible text range (`ManualSelectionUnavailable`).
    ManualSelectionUnavailable {
        /// Foreground window HWND at scan time.
        window_hwnd: isize,
        /// Manual request version returned by `vn_selection_reader_request_manual`.
        manual_version: u64,
    },
    /// Double-Shift shortcut triggered selection translation.
    ShortcutTriggered {
        /// Foreground window HWND at trigger time.
        window_hwnd: isize,
    },
    /// Asynchronous selection replacement finished.
    ReplacementOutcome {
        /// Target selection handle.
        selection_id: i64,
        /// `0 = failed/cancelled`, `1 = succeeded (UIA ValuePattern or SendInput)`.
        outcome: i32,
    },
}

/// Policy flags for ABI 2.2 [`SelectionReaderHandle`].
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectionPolicyDto {
    /// Maximum characters to capture (`1..=65536`, default `4000`).
    #[serde(default = "default_limit")]
    pub limit: usize,
    /// Target Win32 HWND for coalesced `PostMessageW` notifications.
    #[serde(default)]
    pub target_hwnd: isize,
    /// Enable `SetWinEventHook` + 300ms debounced automatic selection watching.
    #[serde(default)]
    pub automatic_watching: bool,
    /// Enable low-level `WH_KEYBOARD_LL` double-Shift hook.
    #[serde(default)]
    pub enable_shift_hook: bool,
    /// Allow capturing selections inside the V-Notch process itself.
    #[serde(default)]
    pub allow_self: bool,
}

const fn default_limit() -> usize {
    4000
}

struct WakeEvent(HANDLE);

// SAFETY: Win32 auto-reset event `HANDLE` is thread-safe (`SetEvent` / `MsgWaitForMultipleObjectsEx` / `CloseHandle`).
unsafe impl Send for WakeEvent {}
// SAFETY: Win32 `HANDLE` synchronization primitives are thread-safe.
unsafe impl Sync for WakeEvent {}

impl WakeEvent {
    fn new() -> Result<Self, VnCoreError> {
        // SAFETY: Creates an unnamed auto-reset Win32 event object.
        let h = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        if h.is_null() {
            return Err(VnCoreError::Failure("CreateEventW failed".to_owned()));
        }
        Ok(Self(h))
    }

    fn signal(&self) {
        // SAFETY: `self.0` is a valid Win32 event handle kept open until `Drop`.
        unsafe {
            let _ = SetEvent(self.0);
        }
    }
}

impl Drop for WakeEvent {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Closes owned Win32 event handle once on drop.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

enum ReaderCommand {
    ScanManual {
        window_hwnd: isize,
        focus_hwnd: isize,
        version: Option<u64>,
    },
    Replace {
        selection_id: i64,
        expected: String,
        replacement: String,
        done_tx: Option<Sender<bool>>,
    },
    UpdatePolicy(SelectionPolicyDto),
    Shutdown,
}

struct ShiftHookContext {
    state: Mutex<ShiftTapState>,
    events: Arc<EventQueue<SelectionEvent>>,
    cmd_tx: Sender<ReaderCommand>,
    wake: Arc<WakeEvent>,
    manual_version: Arc<AtomicU64>,
    hook_active: AtomicBool,
}

struct ShiftHookCoordinator {
    pump_tid: u32,
    pump_thread: Option<JoinHandle<()>>,
    next_id: u64,
    listeners: Vec<(u64, Arc<ShiftHookContext>)>,
}

impl ShiftHookCoordinator {
    const fn new() -> Self {
        Self {
            pump_tid: 0,
            pump_thread: None,
            next_id: 1,
            listeners: Vec::new(),
        }
    }
}

static SHIFT_COORDINATOR: Mutex<ShiftHookCoordinator> = Mutex::new(ShiftHookCoordinator::new());
static SHIFT_SPAWN_GATE: Mutex<()> = Mutex::new(());
static SHIFT_TAP_ARMED: AtomicBool = AtomicBool::new(false);
static LAST_OTHER_KEY_EVENT: AtomicU64 = AtomicU64::new(0);

fn rollback_shift_listener(id: u64) {
    let mut g = SHIFT_COORDINATOR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    g.listeners.retain(|(lid, _)| *lid != id);
    if g.listeners.is_empty() {
        g.pump_tid = 0;
        g.pump_thread = None;
    }
}

fn spawn_shift_pump(id: u64) -> Result<(), VnCoreError> {
    let (ready_tx, ready_rx) = bounded::<Result<u32, VnCoreError>>(1);
    let handle = thread::Builder::new()
        .name("vnotch-m11-shift".to_owned())
        .stack_size(256 * 1024)
        .spawn(move || run_shift_hook_loop(&ready_tx))
        .map_err(|e| {
            rollback_shift_listener(id);
            VnCoreError::Failure(format!("spawn shift hook failed: {e}"))
        })?;
    match ready_rx.recv() {
        Ok(Ok(tid)) => {
            let mut g = SHIFT_COORDINATOR
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            g.pump_tid = tid;
            g.pump_thread = Some(handle);
            Ok(())
        }
        Ok(Err(err)) => {
            let _ = handle.join();
            rollback_shift_listener(id);
            Err(err)
        }
        Err(_) => {
            let _ = handle.join();
            rollback_shift_listener(id);
            Err(VnCoreError::Failure(
                "shift hook initialization failed".to_owned(),
            ))
        }
    }
}

fn register_shift_listener(ctx: &Arc<ShiftHookContext>) -> Result<u64, VnCoreError> {
    let _spawn_gate = SHIFT_SPAWN_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (id, need_spawn) = {
        let mut guard = SHIFT_COORDINATOR
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let id = guard.next_id;
        guard.next_id = guard.next_id.wrapping_add(1).max(1);
        let need_spawn = guard.pump_thread.is_none();
        guard.listeners.push((id, Arc::clone(ctx)));
        (id, need_spawn)
    };
    if need_spawn {
        spawn_shift_pump(id)?;
    }
    Ok(id)
}

fn unregister_shift_listener(listener_id: u64) {
    if listener_id == 0 {
        return;
    }
    let _spawn_gate = SHIFT_SPAWN_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (tid_to_quit, handle_to_join) = {
        let mut g = SHIFT_COORDINATOR
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        g.listeners.retain(|(lid, _)| *lid != listener_id);
        if g.listeners.is_empty() {
            let tid = g.pump_tid;
            g.pump_tid = 0;
            (tid, g.pump_thread.take())
        } else {
            (0, None)
        }
    };
    if tid_to_quit != 0 {
        // SAFETY: `tid_to_quit` initialized a Win32 message queue via `PeekMessageW` before signaling ready.
        unsafe {
            let _ = PostThreadMessageW(tid_to_quit, WM_QUIT, 0, 0);
        }
    }
    if let Some(h) = handle_to_join {
        let _ = h.join();
    }
}

fn other_modifiers_held() -> bool {
    const OTHERS: [i32; 4] = [
        VK_CONTROL as i32,
        VK_MENU as i32,
        VK_LWIN as i32,
        VK_RWIN as i32,
    ];
    OTHERS.iter().any(|&vk| {
        // SAFETY: `GetAsyncKeyState` is thread-safe inside keyboard hook proc.
        (unsafe { GetAsyncKeyState(vk) } & 0x8000_u16.cast_signed()) != 0
    })
}

fn snapshot_active_shift_listeners(out: &mut [Option<Arc<ShiftHookContext>>; 4]) -> usize {
    let g = SHIFT_COORDINATOR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut n = 0;
    for (_, ctx) in &g.listeners {
        if ctx.hook_active.load(Ordering::Acquire) {
            if n < out.len() {
                out[n] = Some(Arc::clone(ctx));
            }
            n += 1;
        }
    }
    n.min(out.len())
}

fn reset_armed_listeners_on_other_key(time: u32) {
    let mut slots: [Option<Arc<ShiftHookContext>>; 4] = Default::default();
    let count = snapshot_active_shift_listeners(&mut slots);
    for ctx in slots[..count].iter().flatten() {
        let mut st = ctx
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.last_other_event = time;
        st.has_other_event = true;
        st.held_key = 0;
        st.phase = vnotch_core::translation::ShiftTapPhase::Idle;
        st.window = 0;
    }
}

fn trigger_shift_ctx(ctx: &Arc<ShiftHookContext>, fg: isize) {
    let ver = ctx
        .manual_version
        .fetch_add(1, Ordering::AcqRel)
        .wrapping_add(1);
    let _ = ctx
        .events
        .push(SelectionEvent::ShortcutTriggered { window_hwnd: fg });
    if ctx
        .cmd_tx
        .try_send(ReaderCommand::ScanManual {
            window_hwnd: fg,
            focus_hwnd: 0,
            version: Some(ver),
        })
        .is_ok()
    {
        ctx.wake.signal();
    }
}

fn process_shift_on_ctx(ctx: &Arc<ShiftHookContext>, ev: ShiftKeyEvent, other_raw: u64) -> bool {
    let mut st = ctx
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if (other_raw >> 32) != 0 && !ev.blocked && ev.window != 0 {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "low 32 bits store Win32 ms timestamp"
        )]
        let other_time = other_raw as u32;
        st.last_other_event = other_time;
        st.has_other_event = true;
    }
    let triggered = st.process(ev);
    let armed = st.held_key != 0 || st.has_tap();
    drop(st);
    if triggered {
        trigger_shift_ctx(ctx, ev.window);
    }
    armed
}

fn dispatch_shift_hook_event(key: u32, down: bool, time: u32) {
    if !matches!(key, 0x10 | 0xA0 | 0xA1) {
        LAST_OTHER_KEY_EVENT.store((1_u64 << 32) | u64::from(time), Ordering::Relaxed);
        if SHIFT_TAP_ARMED.swap(false, Ordering::AcqRel) {
            reset_armed_listeners_on_other_key(time);
        }
        return;
    }
    let other_raw = LAST_OTHER_KEY_EVENT.swap(0, Ordering::Relaxed);
    // SAFETY: `GetForegroundWindow` is safe inside hook callback.
    let fg = (unsafe { GetForegroundWindow() }) as isize;
    let blocked = other_modifiers_held();
    let ev = ShiftKeyEvent {
        key,
        down,
        time,
        window: fg,
        blocked,
    };
    let mut slots: [Option<Arc<ShiftHookContext>>; 4] = Default::default();
    let count = snapshot_active_shift_listeners(&mut slots);
    let mut any_armed = false;
    for ctx in slots[..count].iter().flatten() {
        any_armed |= process_shift_on_ctx(ctx, ev, other_raw);
    }
    SHIFT_TAP_ARMED.store(any_armed, Ordering::Release);
}

unsafe extern "system" fn ll_shift_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && lparam != 0 {
        // SAFETY: `lparam` points to `KBDLLHOOKSTRUCT` when `code >= 0` inside `WH_KEYBOARD_LL`.
        let kb = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        let msg = u32::try_from(wparam).unwrap_or(0);
        let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        dispatch_shift_hook_event(kb.vkCode, down, kb.time);
    }
    // SAFETY: Chains to next hook in global Windows keyboard hook chain.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// Long-lived ABI 2.2 UIAutomation + keyboard shortcut selection coordinator.
pub struct SelectionReaderHandle {
    events: Arc<EventQueue<SelectionEvent>>,
    cmd_tx: Option<Sender<ReaderCommand>>,
    wake: Arc<WakeEvent>,
    shutdown: Arc<AtomicBool>,
    mta_thread: Mutex<Option<JoinHandle<()>>>,
    manual_version: Arc<AtomicU64>,
    hook_ctx: Arc<ShiftHookContext>,
    hook_listener_id: Mutex<Option<u64>>,
}

impl Drop for SelectionReaderHandle {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        self.hook_ctx.hook_active.store(false, Ordering::Release);
        if let Some(lid) = self
            .hook_listener_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            unregister_shift_listener(lid);
        }
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.try_send(ReaderCommand::Shutdown);
        }
        self.wake.signal();
        if let Some(h) = self
            .mta_thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            let _ = h.join();
        }
    }
}

struct MtaSpawnArgs<'a> {
    events: &'a Arc<EventQueue<SelectionEvent>>,
    cmd_rx: Receiver<ReaderCommand>,
    wake: &'a Arc<WakeEvent>,
    shutdown: &'a Arc<AtomicBool>,
    manual_version: &'a Arc<AtomicU64>,
    policy: SelectionPolicyDto,
    listener_id: Option<u64>,
}

impl SelectionReaderHandle {
    /// Creates an MTA UIAutomation selection reader coordinator.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] on malformed JSON or [`VnCoreError::Failure`] on thread/hook initialization errors.
    fn parse_policy(policy_json: &str) -> Result<SelectionPolicyDto, VnCoreError> {
        if policy_json.trim().is_empty() {
            Ok(SelectionPolicyDto::default())
        } else {
            serde_json::from_str::<SelectionPolicyDto>(policy_json)
                .map_err(|_| VnCoreError::InvalidArg("invalid selection policy JSON"))
        }
    }

    fn build_hook_context(
        events: &Arc<EventQueue<SelectionEvent>>,
        cmd_tx: &Sender<ReaderCommand>,
        wake: &Arc<WakeEvent>,
        manual_version: &Arc<AtomicU64>,
    ) -> Arc<ShiftHookContext> {
        Arc::new(ShiftHookContext {
            state: Mutex::new(ShiftTapState::default()),
            events: Arc::clone(events),
            cmd_tx: cmd_tx.clone(),
            wake: Arc::clone(wake),
            manual_version: Arc::clone(manual_version),
            hook_active: AtomicBool::new(false),
        })
    }

    fn register_initial_hook(
        hook_ctx: &Arc<ShiftHookContext>,
        enable: bool,
    ) -> Result<Option<u64>, VnCoreError> {
        hook_ctx.hook_active.store(enable, Ordering::Release);
        enable
            .then(|| register_shift_listener(hook_ctx))
            .transpose()
    }

    /// Creates and starts the MTA UIAutomation worker + optional global double-Shift hook.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] on invalid JSON or [`VnCoreError::Failure`] if worker/hook setup fails.
    pub fn create(policy_json: &str) -> Result<Self, VnCoreError> {
        let policy = Self::parse_policy(policy_json)?;
        let events = Arc::new(EventQueue::new(
            EVENT_CAP,
            policy.target_hwnd,
            WM_VNOTCH_WAKE,
        ));
        let (cmd_tx, cmd_rx) = bounded(CMD_CAP);
        let wake = Arc::new(WakeEvent::new()?);
        let shutdown = Arc::new(AtomicBool::new(false));
        let manual_version = Arc::new(AtomicU64::new(0));
        let hook_ctx = Self::build_hook_context(&events, &cmd_tx, &wake, &manual_version);
        let listener_id = Self::register_initial_hook(&hook_ctx, policy.enable_shift_hook)?;
        let mta_thread = Self::spawn_mta_worker(MtaSpawnArgs {
            events: &events,
            cmd_rx,
            wake: &wake,
            shutdown: &shutdown,
            manual_version: &manual_version,
            policy,
            listener_id,
        })?;
        Ok(Self {
            events,
            cmd_tx: Some(cmd_tx),
            wake,
            shutdown,
            mta_thread: Mutex::new(Some(mta_thread)),
            manual_version,
            hook_ctx,
            hook_listener_id: Mutex::new(listener_id),
        })
    }

    fn spawn_mta_worker(args: MtaSpawnArgs<'_>) -> Result<JoinHandle<()>, VnCoreError> {
        let init_events = Arc::clone(args.events);
        let init_wake = Arc::clone(args.wake);
        let init_shutdown = Arc::clone(args.shutdown);
        let init_ver = Arc::clone(args.manual_version);
        let cmd_rx = args.cmd_rx;
        let policy = args.policy;
        let listener_id = args.listener_id;
        thread::Builder::new()
            .name("vnotch-m11-uia".to_owned())
            .stack_size(512 * 1024)
            .spawn(move || {
                run_mta_worker(MtaWorkerInit {
                    events: &init_events,
                    rx: &cmd_rx,
                    wake: &init_wake,
                    shutdown: &init_shutdown,
                    manual_version: &init_ver,
                    policy,
                });
            })
            .map_err(|e| {
                if let Some(lid) = listener_id {
                    unregister_shift_listener(lid);
                }
                VnCoreError::Failure(format!("spawn uia worker failed: {e}"))
            })
    }

    fn send_cmd(&self, cmd: ReaderCommand) -> Result<(), VnCoreError> {
        let Some(tx) = self.cmd_tx.as_ref() else {
            return Err(VnCoreError::Failure("selection worker stopped".to_owned()));
        };
        tx.try_send(cmd).map_err(|e| match e {
            TrySendError::Full(_) => VnCoreError::LimitExceeded("selection queue full"),
            TrySendError::Disconnected(_) => {
                VnCoreError::Failure("selection worker stopped".to_owned())
            }
        })?;
        self.wake.signal();
        Ok(())
    }

    /// Updates reader policy dynamically.
    ///
    /// # Errors
    /// Returns `InvalidArg` on bad JSON or `LimitExceeded`/`Failure` if the worker queue is unavailable.
    pub fn set_options(&self, policy_json: &str) -> Result<(), VnCoreError> {
        let policy: SelectionPolicyDto = serde_json::from_str(policy_json)
            .map_err(|_| VnCoreError::InvalidArg("invalid selection policy JSON"))?;
        self.hook_ctx
            .hook_active
            .store(policy.enable_shift_hook, Ordering::Release);
        {
            let mut lid_guard = self
                .hook_listener_id
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if policy.enable_shift_hook && lid_guard.is_none() {
                *lid_guard = Some(register_shift_listener(&self.hook_ctx)?);
            } else if !policy.enable_shift_hook
                && let Some(old_id) = lid_guard.take()
            {
                unregister_shift_listener(old_id);
            }
        }
        self.events.set_target_hwnd(policy.target_hwnd);
        self.send_cmd(ReaderCommand::UpdatePolicy(policy))
    }

    /// Triggers a manual selection scan for the current foreground or specified window,
    /// returning the monotonic manual version assigned to this request.
    ///
    /// # Errors
    /// Returns `LimitExceeded` if queue is full or `Failure` if worker stopped.
    pub fn request_manual(
        &self,
        window_hwnd: isize,
        focus_hwnd: isize,
    ) -> Result<u64, VnCoreError> {
        let version = self
            .manual_version
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        self.send_cmd(ReaderCommand::ScanManual {
            window_hwnd,
            focus_hwnd,
            version: Some(version),
        })?;
        Ok(version)
    }

    /// Requests replacement of an observed selection via MTA UIA / `SendInput`, awaiting up to 2s.
    ///
    /// # Errors
    /// Returns `LimitExceeded` if queue is full or `Failure` if worker stopped.
    pub fn request_replace(
        &self,
        selection_id: i64,
        replacement: String,
    ) -> Result<bool, VnCoreError> {
        let Some(entry) = LEGACY_SELECTIONS.acquire(selection_id) else {
            return Ok(false);
        };
        if !entry.editable || replacement.contains('\0') {
            return Ok(false);
        }
        let expected = entry.text.clone();
        drop(entry);
        let (done_tx, done_rx) = bounded(1);
        self.send_cmd(ReaderCommand::Replace {
            selection_id,
            expected,
            replacement,
            done_tx: Some(done_tx),
        })?;
        Ok(done_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap_or(false))
    }

    /// Drains queued [`SelectionEvent`] items serialized as a JSON array.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] on JSON serialization failure.
    pub fn drain_events_json(&self, max_events: usize) -> Result<Vec<u8>, VnCoreError> {
        let cap = max_events.clamp(1, 256);
        let mut events = Vec::with_capacity(cap.min(32));
        let _ = self.events.drain_into(&mut events, cap);
        serde_json::to_vec(&events)
            .map_err(|e| VnCoreError::Failure(format!("selection event serialize failed: {e}")))
    }
}

thread_local! {
    static WIN_EVENT_DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
    static WIN_EVENT_ALLOW_SELF: Cell<bool> = const { Cell::new(false) };
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if hwnd.is_null() {
        return;
    }
    let mut pid = 0_u32;
    // SAFETY: `pid` is a valid stack pointer.
    unsafe { GetWindowThreadProcessId(hwnd, &raw mut pid) };
    if pid == 0 {
        return;
    }
    // SAFETY: `GetCurrentProcessId` has no preconditions.
    if (!WIN_EVENT_ALLOW_SELF.get() && pid == unsafe { GetCurrentProcessId() })
        || is_blocked_system_pid(pid)
    {
        return;
    }
    WIN_EVENT_DEADLINE.set(Some(Instant::now() + WIN_EVENT_DEBOUNCE));
}

#[derive(Clone, Copy)]
enum WinWatchMode {
    Disabled,
    Enabled { allow_self: bool },
}

impl WinWatchMode {
    const fn from_policy(policy: &SelectionPolicyDto) -> Self {
        if policy.automatic_watching {
            Self::Enabled {
                allow_self: policy.allow_self,
            }
        } else {
            Self::Disabled
        }
    }
}

struct WinEventHooks {
    fg: HWINEVENTHOOK,
    focus: HWINEVENTHOOK,
    sel: HWINEVENTHOOK,
}

impl WinEventHooks {
    fn empty() -> Self {
        Self {
            fg: std::ptr::null_mut(),
            focus: std::ptr::null_mut(),
            sel: std::ptr::null_mut(),
        }
    }

    fn install_hook(event: u32) -> HWINEVENTHOOK {
        // SAFETY: Out-of-context WinEvent hook installed on the owning message-pumping MTA thread.
        unsafe {
            SetWinEventHook(
                event,
                event,
                std::ptr::null_mut(),
                Some(win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT_FLAG,
            )
        }
    }

    fn set_mode(&mut self, mode: WinWatchMode) {
        match mode {
            WinWatchMode::Enabled { allow_self } => {
                WIN_EVENT_ALLOW_SELF.set(allow_self);
                if self.fg.is_null() {
                    self.fg = Self::install_hook(EVENT_SYSTEM_FOREGROUND_CODE);
                    self.focus = Self::install_hook(EVENT_OBJECT_FOCUS_CODE);
                    self.sel = Self::install_hook(EVENT_OBJECT_TEXTSELECTIONCHANGED_CODE);
                    WIN_EVENT_DEADLINE.set(Some(Instant::now() + WIN_EVENT_DEBOUNCE));
                }
            }
            WinWatchMode::Disabled => {
                WIN_EVENT_ALLOW_SELF.set(false);
                self.unhook_all();
                WIN_EVENT_DEADLINE.set(None);
            }
        }
    }

    fn unhook_all(&mut self) {
        for slot in [&mut self.sel, &mut self.focus, &mut self.fg] {
            if !slot.is_null() {
                // SAFETY: `slot` was returned by `SetWinEventHook` on this exact thread.
                unsafe {
                    let _ = UnhookWinEvent(*slot);
                }
                *slot = std::ptr::null_mut();
            }
        }
    }
}

impl Drop for WinEventHooks {
    fn drop(&mut self) {
        self.unhook_all();
        WIN_EVENT_DEADLINE.set(None);
    }
}

#[derive(Clone, Copy)]
struct ObservedEntry<'a> {
    id: i64,
    entry: &'a LegacySelection,
    protected: bool,
    manual_version: Option<u64>,
}

struct MtaWorker<'a> {
    events: &'a EventQueue<SelectionEvent>,
    manual_version: &'a AtomicU64,
    policy: SelectionPolicyDto,
    prev_handle: i64,
}

impl Drop for MtaWorker<'_> {
    fn drop(&mut self) {
        self.clear_previous_handle();
    }
}

impl MtaWorker<'_> {
    fn clear_previous_handle(&mut self) {
        if self.prev_handle != 0 {
            let _ = LEGACY_SELECTIONS.remove(self.prev_handle);
            self.prev_handle = 0;
        }
    }

    fn is_duplicate_auto_selection(
        &self,
        obs: &ObservedEntry<'_>,
        is_same: impl FnOnce(i64, i64) -> bool,
    ) -> bool {
        if obs.manual_version.is_some() || self.prev_handle == 0 || self.prev_handle == obs.id {
            return false;
        }
        let Some(prev) = LEGACY_SELECTIONS.acquire(self.prev_handle) else {
            return false;
        };
        prev.window == obs.entry.window
            && prev.text == obs.entry.text
            && is_same(self.prev_handle, obs.id)
    }

    fn commit_observed_selection(
        &mut self,
        obs: ObservedEntry<'_>,
        is_same: impl FnOnce(i64, i64) -> bool,
    ) {
        if self.is_duplicate_auto_selection(&obs, is_same) {
            let _ = LEGACY_SELECTIONS.remove(obs.id);
            return;
        }
        if self.prev_handle != 0 && self.prev_handle != obs.id {
            let _ = LEGACY_SELECTIONS.remove(self.prev_handle);
        }
        self.push_observed_entry(obs);
    }

    fn push_observed_entry(&mut self, obs: ObservedEntry<'_>) {
        self.prev_handle = obs.id;
        let valid_rect = selection_valid_bounds(SelectionBounds {
            is_empty: false,
            x: obs.entry.bounds[0],
            y: obs.entry.bounds[1],
            width: obs.entry.bounds[2],
            height: obs.entry.bounds[3],
        });
        let _ = self.events.push(SelectionEvent::SelectionObserved {
            selection_id: obs.id,
            text: obs.entry.text.clone(),
            bounds: if valid_rect {
                obs.entry.bounds
            } else {
                [0.0; 4]
            },
            editable: obs.entry.editable,
            truncated: obs.entry.truncated,
            protected_input: obs.protected,
            manual_version: obs.manual_version,
        });
    }

    fn publish_unavailable(&self, target: isize, manual_version: Option<u64>) {
        if let Some(ver) = manual_version {
            let _ = self
                .events
                .push(SelectionEvent::ManualSelectionUnavailable {
                    window_hwnd: target,
                    manual_version: ver,
                });
        }
    }

    fn push_protected_blank(&self, manual_version: Option<u64>) {
        let _ = self.events.push(SelectionEvent::SelectionObserved {
            selection_id: 0,
            text: String::new(),
            bounds: [0.0; 4],
            editable: false,
            truncated: false,
            protected_input: true,
            manual_version,
        });
    }

    fn push_empty_observed(&self) {
        let _ = self.events.push(SelectionEvent::SelectionObserved {
            selection_id: 0,
            text: String::new(),
            bounds: [0.0; 4],
            editable: false,
            truncated: false,
            protected_input: false,
            manual_version: None,
        });
    }

    fn handle_empty_outcome(&mut self, target: isize, manual_version: Option<u64>) {
        let had_previous = self.prev_handle != 0;
        self.clear_previous_handle();
        if manual_version.is_none() && had_previous {
            self.push_empty_observed();
        } else {
            self.publish_unavailable(target, manual_version);
        }
    }

    fn dispatch_scan_outcome(
        &mut self,
        target: isize,
        manual_version: Option<u64>,
        outcome: (Option<i64>, bool),
    ) {
        let (maybe_id, protected) = outcome;
        if let Some(id) = maybe_id
            && let Some(entry) = LEGACY_SELECTIONS.acquire(id)
        {
            self.commit_observed_selection(
                ObservedEntry {
                    id,
                    entry: &entry,
                    protected,
                    manual_version,
                },
                selections_are_same,
            );
        } else if protected {
            self.clear_previous_handle();
            self.push_protected_blank(manual_version);
        } else {
            self.handle_empty_outcome(target, manual_version);
        }
    }

    fn handle_scan(&mut self, window_hwnd: isize, focus_hwnd: isize, manual_version: Option<u64>) {
        if let Some(ver) = manual_version
            && ver < self.manual_version.load(Ordering::Acquire)
        {
            return;
        }
        let target = if window_hwnd != 0 {
            window_hwnd
        } else {
            // SAFETY: `GetForegroundWindow` is safe on any thread.
            (unsafe { GetForegroundWindow() }) as isize
        };
        let Ok(outcome) = capture_selection_handle(SelectionCaptureReq {
            window_hwnd: target,
            focus_hwnd,
            previous_handle: self.prev_handle,
            allow_self: self.policy.allow_self,
            manual: manual_version.is_some(),
            limit: self.policy.limit.clamp(1, 65_536),
        }) else {
            self.handle_empty_outcome(target, manual_version);
            return;
        };
        self.dispatch_scan_outcome(target, manual_version, outcome);
    }
}

struct ReplaceReq<'a> {
    events: &'a EventQueue<SelectionEvent>,
    selection_id: i64,
    expected: &'a str,
    replacement: &'a str,
    done_tx: Option<Sender<bool>>,
}

fn handle_mta_replace(req: ReplaceReq<'_>) {
    let outcome =
        prepare_replace_selection(req.selection_id, req.expected, req.replacement, || false);
    let final_outcome =
        if outcome == 2 && send_unicode_replacement(req.replacement).unwrap_or(false) {
            1
        } else {
            i32::from(outcome == 1)
        };
    let _ = req.events.push(SelectionEvent::ReplacementOutcome {
        selection_id: req.selection_id,
        outcome: final_outcome,
    });
    if let Some(tx) = req.done_tx {
        let _ = tx.send(final_outcome == 1);
    }
}

fn dispatch_mta_cmd(
    cmd: ReaderCommand,
    worker: &mut MtaWorker<'_>,
    hooks: &mut WinEventHooks,
) -> bool {
    match cmd {
        ReaderCommand::Shutdown => return false,
        ReaderCommand::UpdatePolicy(next) => {
            hooks.set_mode(WinWatchMode::from_policy(&next));
            worker.policy = next;
        }
        ReaderCommand::ScanManual {
            window_hwnd,
            focus_hwnd,
            version,
        } => {
            WIN_EVENT_DEADLINE.set(None);
            worker.handle_scan(window_hwnd, focus_hwnd, version);
        }
        ReaderCommand::Replace {
            selection_id,
            expected,
            replacement,
            done_tx,
        } => handle_mta_replace(ReplaceReq {
            events: worker.events,
            selection_id,
            expected: &expected,
            replacement: &replacement,
            done_tx,
        }),
    }
    true
}

fn drain_mta_commands(
    rx: &Receiver<ReaderCommand>,
    shutdown: &AtomicBool,
    worker: &mut MtaWorker<'_>,
    hooks: &mut WinEventHooks,
) -> bool {
    if shutdown.load(Ordering::Acquire) {
        return false;
    }
    while let Ok(cmd) = rx.try_recv() {
        if shutdown.load(Ordering::Acquire) || !dispatch_mta_cmd(cmd, worker, hooks) {
            return false;
        }
    }
    true
}

struct MtaWorkerInit<'a> {
    events: &'a EventQueue<SelectionEvent>,
    rx: &'a Receiver<ReaderCommand>,
    wake: &'a WakeEvent,
    shutdown: &'a AtomicBool,
    manual_version: &'a AtomicU64,
    policy: SelectionPolicyDto,
}

fn pump_mta_messages() {
    let mut msg = MSG::default();
    // SAFETY: Drains pending Win32/WinEvent messages on this thread.
    while unsafe { PeekMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
        // SAFETY: Dispatches retrieved message to thread hook callbacks.
        unsafe {
            let _ = TranslateMessage(&raw const msg);
            let _ = DispatchMessageW(&raw const msg);
        }
    }
}

fn process_win_event_deadline(worker: &mut MtaWorker<'_>) {
    let Some(deadline) = WIN_EVENT_DEADLINE.get() else {
        return;
    };
    if Instant::now() < deadline {
        return;
    }
    // SAFETY: Defers capture while user drags with left mouse button (`TranslationSelectionService.cs:215`).
    let lbutton_down =
        (unsafe { GetAsyncKeyState(i32::from(VK_LBUTTON)) } & 0x8000_u16.cast_signed()) != 0;
    if lbutton_down {
        WIN_EVENT_DEADLINE.set(Some(Instant::now() + LBUTTON_POLL_INTERVAL));
    } else {
        WIN_EVENT_DEADLINE.set(None);
        if worker.policy.automatic_watching {
            worker.handle_scan(0, 0, None);
        }
    }
}

fn wait_mta_wake(wake: &WakeEvent) {
    let wait_ms = WIN_EVENT_DEADLINE.get().map_or(u32::MAX, |deadline| {
        let rem = deadline.saturating_duration_since(Instant::now());
        u32::try_from(rem.as_millis()).unwrap_or(300).max(1)
    });
    let handles = [wake.0];
    // SAFETY: Waits for command wake event, 300ms debounce deadline, or WinEvent messages.
    unsafe {
        let _ = MsgWaitForMultipleObjectsEx(
            1,
            handles.as_ptr(),
            wait_ms,
            QS_ALLINPUT,
            MWMO_INPUTAVAILABLE,
        );
    }
}

fn run_mta_worker(init: MtaWorkerInit<'_>) {
    let _com = ComMtaGuard::enter_mta();
    let mut msg = MSG::default();
    // SAFETY: Creates thread message queue before `SetWinEventHook` / `MsgWaitForMultipleObjectsEx`.
    unsafe {
        let _ = PeekMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
    }
    let mut hooks = WinEventHooks::empty();
    hooks.set_mode(WinWatchMode::from_policy(&init.policy));
    let mut worker = MtaWorker {
        events: init.events,
        manual_version: init.manual_version,
        policy: init.policy,
        prev_handle: 0,
    };
    while !init.shutdown.load(Ordering::Acquire)
        && drain_mta_commands(init.rx, init.shutdown, &mut worker, &mut hooks)
    {
        pump_mta_messages();
        process_win_event_deadline(&mut worker);
        if init.shutdown.load(Ordering::Acquire) {
            break;
        }
        wait_mta_wake(init.wake);
    }
}

fn run_shift_hook_loop(ready_tx: &Sender<Result<u32, VnCoreError>>) {
    let mut msg = MSG::default();
    // SAFETY: Forces Win32 thread message queue creation BEFORE `SetWindowsHookExW` and `PostThreadMessageW`.
    unsafe {
        let _ = PeekMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
    }
    // SAFETY: Installs global low-level keyboard hook serviced by this thread's message loop.
    let hook: HHOOK = unsafe {
        SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(ll_shift_hook_proc),
            std::ptr::null_mut(),
            0,
        )
    };
    if hook.is_null() {
        let _ = ready_tx.send(Err(VnCoreError::Failure(
            "SetWindowsHookExW failed".to_owned(),
        )));
        return;
    }
    // SAFETY: `GetCurrentThreadId` returns the current thread ID for `WM_QUIT` teardown.
    let tid = unsafe { GetCurrentThreadId() };
    let _ = ready_tx.send(Ok(tid));
    // SAFETY: Standard Win32 `GetMessageW` pump exiting cleanly on `WM_QUIT` (`<= 0`).
    while unsafe { GetMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
        // SAFETY: Dispatches retrieved message inside dedicated hook pump.
        unsafe {
            let _ = TranslateMessage(&raw const msg);
            let _ = DispatchMessageW(&raw const msg);
        }
    }
    // SAFETY: `hook` was returned by `SetWindowsHookExW` on this thread.
    unsafe {
        let _ = UnhookWindowsHookEx(hook);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Serialize tests that assert process-global `SHIFT_COORDINATOR.listeners` counts.
    static SHIFT_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn concurrent_shift_readers_register_and_teardown_cleanly() {
        let _test_guard = SHIFT_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let policy = r#"{"automaticWatching":false,"enableShiftHook":true}"#;
        let r1 = SelectionReaderHandle::create(policy);
        let r2 = SelectionReaderHandle::create(policy);
        assert!(r1.is_ok() && r2.is_ok());
        drop(r1);
        // Second instance must still accept updates while active after first drops.
        if let Ok(ref second) = r2 {
            assert!(
                second
                    .set_options(r#"{"automaticWatching":true,"enableShiftHook":true}"#)
                    .is_ok()
            );
            assert!(second.request_manual(0, 0).is_ok_and(|v| v == 1));
        }
        drop(r2);
        let g = SHIFT_COORDINATOR
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(g.listeners.is_empty());
        assert_eq!(g.pump_tid, 0);
        assert!(g.pump_thread.is_none());
    }

    fn assert_shift_pump_state(expected_listeners: usize, expect_active: bool) {
        let g = SHIFT_COORDINATOR
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(g.listeners.len(), expected_listeners);
        assert_eq!(g.pump_tid != 0, expect_active);
        assert_eq!(g.pump_thread.is_some(), expect_active);
    }

    #[test]
    fn concurrent_shift_hook_barrier_spawns_single_pump_thread() {
        let _test_guard = SHIFT_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let barrier = Arc::new(std::sync::Barrier::new(4));
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let b = Arc::clone(&barrier);
                thread::spawn(move || {
                    b.wait();
                    SelectionReaderHandle::create(
                        r#"{"automaticWatching":false,"enableShiftHook":true}"#,
                    )
                })
            })
            .collect();
        let readers: Vec<_> = threads
            .into_iter()
            .filter_map(|t| t.join().ok().and_then(Result::ok))
            .collect();
        assert_eq!(readers.len(), 4);
        assert_shift_pump_state(4, true);
        drop(readers);
        assert_shift_pump_state(0, false);
    }

    #[test]
    fn drop_full_cmd_channel_exits_without_deadlock() {
        let created = SelectionReaderHandle::create(r#"{"automaticWatching":false}"#);
        assert!(created.is_ok());
        if let Ok(reader) = created {
            for ver in 1..=u64::try_from(CMD_CAP).unwrap_or(32) {
                if let Some(tx) = reader.cmd_tx.as_ref() {
                    let _ = tx.try_send(ReaderCommand::ScanManual {
                        window_hwnd: 0,
                        focus_hwnd: 0,
                        version: Some(ver),
                    });
                }
            }
            drop(reader);
        }
    }

    fn insert_test_selection(table: &IGlobalInterfaceTable, window: isize, text: &str) -> i64 {
        LEGACY_SELECTIONS
            .insert(LegacySelection {
                table: table.clone(),
                api_cookie: 0,
                element_cookie: 0,
                range_cookie: 0,
                window,
                text: text.to_owned(),
                bounds: [10.0, 20.0, 30.0, 12.0],
                editable: false,
                truncated: false,
            })
            .unwrap_or(0)
    }

    fn commit_test_id(worker: &mut MtaWorker<'_>, id: i64, same: bool) {
        let entry = LEGACY_SELECTIONS.acquire(id);
        assert!(entry.is_some());
        if let Some(entry) = entry {
            worker.commit_observed_selection(
                ObservedEntry {
                    id,
                    entry: &entry,
                    protected: false,
                    manual_version: None,
                },
                |_, _| same,
            );
        }
    }

    #[test]
    fn mta_worker_dedups_and_removes_superseded_and_dropped_handles() {
        let _com = ComMtaGuard::enter_mta();
        let table = create_git_table();
        assert!(table.is_ok());
        let Ok(table) = table else {
            return;
        };
        let events = EventQueue::new(16, 0, WM_VNOTCH_WAKE);
        let manual_version = AtomicU64::new(0);
        let id1 = insert_test_selection(&table, 101, "alpha");
        let id2 = insert_test_selection(&table, 101, "alpha");
        let id3 = insert_test_selection(&table, 101, "beta");
        assert!(id1 > 0 && id2 > 0 && id3 > 0);
        {
            let mut worker = MtaWorker {
                events: &events,
                manual_version: &manual_version,
                policy: SelectionPolicyDto::default(),
                prev_handle: 0,
            };
            commit_test_id(&mut worker, id1, true);
            assert_eq!(worker.prev_handle, id1);
            commit_test_id(&mut worker, id2, true);
            assert!(LEGACY_SELECTIONS.acquire(id2).is_none());
            assert_eq!(worker.prev_handle, id1);
            commit_test_id(&mut worker, id3, false);
            assert!(LEGACY_SELECTIONS.acquire(id1).is_none());
            assert_eq!(worker.prev_handle, id3);
        }
        assert!(LEGACY_SELECTIONS.acquire(id3).is_none());
        let mut drained = Vec::new();
        assert_eq!(events.drain_into(&mut drained, 16), 2);
    }

    #[test]
    fn auto_empty_scan_after_selection_clears_handle_and_emits_empty_observed() {
        let _com = ComMtaGuard::enter_mta();
        let Ok(table) = create_git_table() else {
            return;
        };
        let (events, manual) = (EventQueue::new(16, 0, WM_VNOTCH_WAKE), AtomicU64::new(0));
        let id = insert_test_selection(&table, 202, "selected");
        let mut worker = MtaWorker {
            events: &events,
            manual_version: &manual,
            policy: SelectionPolicyDto::default(),
            prev_handle: 0,
        };
        commit_test_id(&mut worker, id, false);
        let mut drained = Vec::new();
        assert_eq!(
            (worker.prev_handle, events.drain_into(&mut drained, 16)),
            (id, 1)
        );
        drained.clear();
        worker.dispatch_scan_outcome(202, None, (None, false));
        assert_eq!(
            (worker.prev_handle, events.drain_into(&mut drained, 16)),
            (0, 1)
        );
        assert!(LEGACY_SELECTIONS.acquire(id).is_none());
        assert!(matches!(
            &drained[0],
            SelectionEvent::SelectionObserved { selection_id: 0, text, protected_input: false, manual_version: None, .. }
                if text.is_empty()
        ));
    }

    #[test]
    fn repeated_empty_auto_scan_is_silent_and_manual_empty_emits_unavailable() {
        let (events, manual) = (EventQueue::new(16, 0, WM_VNOTCH_WAKE), AtomicU64::new(0));
        let mut worker = MtaWorker {
            events: &events,
            manual_version: &manual,
            policy: SelectionPolicyDto::default(),
            prev_handle: 0,
        };
        let mut drained = Vec::new();
        worker.dispatch_scan_outcome(202, None, (None, false));
        assert_eq!(events.drain_into(&mut drained, 16), 0);
        worker.dispatch_scan_outcome(202, Some(7), (None, false));
        assert_eq!(events.drain_into(&mut drained, 16), 1);
        assert!(matches!(
            &drained[0],
            SelectionEvent::ManualSelectionUnavailable {
                window_hwnd: 202,
                manual_version: 7
            }
        ));
    }

    #[test]
    fn owned_safearray_reads_quads_and_destroys_backing_array() {
        use windows::Win32::System::Ole::SafeArrayCreateVector;
        use windows::Win32::System::Variant::VT_R8;

        // SAFETY: Allocates a 1-D 4-element `f64` SAFEARRAY owned by `read_safearray_quads`.
        let arr = unsafe { SafeArrayCreateVector(VT_R8, 0, 4) };
        assert!(!arr.is_null());
        let mut ptr: *mut c_void = std::ptr::null_mut();
        // SAFETY: `arr` is a newly created 4-element `VT_R8` SAFEARRAY.
        unsafe {
            assert!(SafeArrayAccessData(arr, &raw mut ptr).is_ok());
            std::slice::from_raw_parts_mut(ptr.cast::<f64>(), 4)
                .copy_from_slice(&[10.0, 20.0, 100.0, 50.0]);
            assert!(SafeArrayUnaccessData(arr).is_ok());
        }
        let mut acc = [0.0_f64; 4];
        read_safearray_quads(arr, &mut acc);
        assert_eq!(acc, [10.0, 20.0, 100.0, 50.0]);
    }
}
