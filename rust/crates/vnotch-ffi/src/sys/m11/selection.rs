//! MTA UIAutomation selection reader, Win32 native control probe, `WH_KEYBOARD_LL` double-Shift
//! hook, and `SendInput` Unicode replacement worker for M11.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use serde::{Deserialize, Serialize};
use vnotch_core::VnCoreError;
use vnotch_core::translation::{
    SelectionBounds, ShiftKeyEvent, ShiftTapState, can_send_unicode_input, is_combobox_class_name,
    is_edit_class_name, is_scintilla_class_name, resolve_selection_range, sanitize_input,
    selection_valid_bounds,
};
use windows::Win32::Foundation::{HWND as ComHwnd, RECT as ComRect};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    IGlobalInterfaceTable,
};
use windows::Win32::System::Variant::VT_BOOL;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern,
    IUIAutomationTextRange, IUIAutomationValuePattern, TextPatternRangeEndpoint_End,
    TextPatternRangeEndpoint_Start, UIA_IsPasswordPropertyId, UIA_IsReadOnlyAttributeId,
    UIA_TextPatternId, UIA_ValuePatternId,
};
use windows::core::{BSTR, GUID, Interface};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, SendInput, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetClassNameW, GetForegroundWindow, GetMessageW,
    GetWindowThreadProcessId, HHOOK, KBDLLHOOKSTRUCT, MSG, PostThreadMessageW, SMTO_ABORTIFHUNG,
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
const CB_GETEDITSEL_MSG: u32 = 0x0140;
const SCI_GETSELSTART_MSG: u32 = 2143;
const SCI_GETSELEND_MSG: u32 = 2145;
const MSG_TIMEOUT_MS: u32 = 150;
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

/// Attempts fast Win32 `SendMessageTimeoutW` selection extraction for Edit/Scintilla/ComboBox controls.
#[must_use]
pub fn read_native_control_selection(hwnd: isize, limit: usize) -> Option<String> {
    if hwnd == 0 || limit == 0 {
        return None;
    }
    let raw_hwnd = hwnd as HWND;
    let class_name = get_window_class(raw_hwnd);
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

fn uia_bool_prop(
    el: &IUIAutomationElement,
    prop_id: windows::Win32::UI::Accessibility::UIA_PROPERTY_ID,
    fallback: bool,
) -> bool {
    // SAFETY: `GetCurrentPropertyValue` returns an owned `VARIANT` dropped cleanly by `windows`.
    let Ok(val) = (unsafe { el.GetCurrentPropertyValue(prop_id) }) else {
        return fallback;
    };
    if val.vt() == VT_BOOL {
        // SAFETY: Variant tag verified as `VT_BOOL`.
        unsafe { bool::from(val.Anonymous.Anonymous.Anonymous.boolVal) }
    } else {
        fallback
    }
}

fn uia_rect_bounds(el: &IUIAutomationElement) -> [f64; 4] {
    let mut rect = ComRect::default();
    // SAFETY: Reads current bounding rectangle from live `IUIAutomationElement`.
    if unsafe { el.CurrentBoundingRectangle() }
        .map(|value| rect = value)
        .is_err()
    {
        return [0.0; 4];
    }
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
    if val.vt() == VT_BOOL {
        // SAFETY: Variant tag verified as `VT_BOOL`.
        unsafe { bool::from(val.Anonymous.Anonymous.Anonymous.boolVal) }
    } else {
        true
    }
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
    range: Option<IUIAutomationTextRange>,
    text: String,
    bounds: [f64; 4],
    editable: bool,
    truncated: bool,
}

fn read_uia_text_pattern(el: &IUIAutomationElement, limit: usize) -> Option<UiaSelectionSnapshot> {
    // SAFETY: Queries `UIA_TextPatternId` on the focused UIA element.
    let text_pat: IUIAutomationTextPattern =
        unsafe { el.GetCurrentPatternAs(UIA_TextPatternId) }.ok()?;
    // SAFETY: Queries `GetSelection` on `IUIAutomationTextPattern`.
    let ranges = unsafe { text_pat.GetSelection() }.ok()?;
    // SAFETY: Reads array length.
    if unsafe { ranges.Length() }.unwrap_or(0) <= 0 {
        return None;
    }
    // SAFETY: Index `0` is valid since `Length() > 0`.
    let first_range = unsafe { ranges.GetElement(0) }.ok()?;
    let req_limit = i32::try_from(limit.saturating_add(1)).unwrap_or(4097);
    let clean = sanitize_input(&range_bstr_text(&first_range, req_limit));
    if clean.trim().is_empty() {
        return None;
    }
    let truncated = clean.chars().count() > limit;
    let text: String = clean.chars().take(limit).collect();
    let editable = !range_is_readonly(&first_range);
    Some(UiaSelectionSnapshot {
        range: Some(first_range),
        text,
        bounds: uia_rect_bounds(el),
        editable,
        truncated,
    })
}

fn create_uia_and_element(
    target_hwnd: isize,
    previous_handle: i64,
) -> Result<
    (
        IGlobalInterfaceTable,
        IUIAutomation,
        Option<IUIAutomationElement>,
    ),
    VnCoreError,
> {
    // SAFETY: Standard Win32 GIT creation in MTA COM apartment.
    let table: IGlobalInterfaceTable = unsafe {
        CoCreateInstance(
            &CLSID_STD_GLOBAL_INTERFACE_TABLE,
            None,
            CLSCTX_INPROC_SERVER,
        )
    }
    .map_err(|_| VnCoreError::Failure("IGlobalInterfaceTable failed".to_owned()))?;
    let api: IUIAutomation = if let Some(prev) = LEGACY_SELECTIONS.acquire(previous_handle)
        && let Some(reused) = prev.resolve::<IUIAutomation>(prev.api_cookie)
    {
        reused
    } else {
        // SAFETY: Standard `CUIAutomation` activation in MTA COM apartment.
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .map_err(|_| VnCoreError::Failure("CUIAutomation failed".to_owned()))?
    };
    // SAFETY: Attempts element lookup from HWND first.
    let from_hwnd = unsafe { api.ElementFromHandle(ComHwnd(target_hwnd as *mut _)) }.ok();
    // SAFETY: Falls back to focused UIA element when HWND lookup returns none.
    let element = from_hwnd.or_else(|| unsafe { api.GetFocusedElement() }.ok());
    Ok((table, api, element))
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
    /// Maximum character length to read.
    pub limit: usize,
}

fn read_snapshot_for_element(
    el: &IUIAutomationElement,
    target_hwnd: isize,
    limit: usize,
) -> Option<UiaSelectionSnapshot> {
    read_uia_text_pattern(el, limit).or_else(|| {
        read_native_control_selection(target_hwnd, limit).map(|native_text| UiaSelectionSnapshot {
            range: None,
            text: native_text,
            bounds: uia_rect_bounds(el),
            editable: false,
            truncated: false,
        })
    })
}

/// Captures the active selection for `req` via UIA (`LEGACY_SELECTIONS`).
///
/// # Errors
/// Returns [`VnCoreError::Failure`] when COM UIAutomation initialization fails or handle table is exhausted.
pub fn capture_selection_handle(
    req: SelectionCaptureReq,
) -> Result<(Option<i64>, bool), VnCoreError> {
    let _com = ComMtaGuard::enter_mta();
    let window = req.window_hwnd as HWND;
    let mut pid = 0_u32;
    // SAFETY: `pid` is a valid stack pointer.
    unsafe { GetWindowThreadProcessId(window, &raw mut pid) };
    // SAFETY: `GetCurrentProcessId` requires no preconditions.
    let self_pid = unsafe { GetCurrentProcessId() };
    if window.is_null() || pid == 0 || (!req.allow_self && pid == self_pid) {
        return Ok((None, false));
    }
    let target_hwnd = if req.focus_hwnd != 0 {
        req.focus_hwnd
    } else {
        req.window_hwnd
    };
    let (table, api, Some(el)) = create_uia_and_element(target_hwnd, req.previous_handle)? else {
        return Ok((None, false));
    };
    if uia_bool_prop(&el, UIA_IsPasswordPropertyId, true) {
        return Ok((None, true));
    }
    let Some(snapshot) = read_snapshot_for_element(&el, target_hwnd, req.limit) else {
        return Ok((None, false));
    };
    let handle = register_git_selection(
        UiaCaptureCtx {
            table,
            api,
            el,
            window_hwnd: req.window_hwnd,
        },
        snapshot,
    )?;
    Ok((Some(handle), false))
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
        || uia_bool_prop(&el, UIA_IsPasswordPropertyId, true)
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
        /// `0 = failed/cancelled`, `1 = UIA ValuePattern`, `2 = SendInput/Select`.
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

enum ReaderCommand {
    ScanManual {
        window_hwnd: isize,
        focus_hwnd: isize,
    },
    Replace {
        selection_id: i64,
        expected: String,
        replacement: String,
    },
    UpdatePolicy(SelectionPolicyDto),
    Shutdown,
}

struct ShiftHookContext {
    state: Mutex<ShiftTapState>,
    events: Arc<EventQueue<SelectionEvent>>,
    cmd_tx: Sender<ReaderCommand>,
    hook_active: AtomicBool,
}

static ACTIVE_SHIFT_HOOK: Mutex<Option<Arc<ShiftHookContext>>> = Mutex::new(None);
static SHIFT_HOOK_HANDLE: AtomicIsize = AtomicIsize::new(0);
static SHIFT_HOOK_TID: AtomicU32 = AtomicU32::new(0);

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

unsafe extern "system" fn ll_shift_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && lparam != 0 {
        // SAFETY: `lparam` points to `KBDLLHOOKSTRUCT` when `code >= 0` inside `WH_KEYBOARD_LL`.
        let kb = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        let msg = u32::try_from(wparam).unwrap_or(0);
        let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        // SAFETY: `GetForegroundWindow` is safe inside hook callback.
        let fg = (unsafe { GetForegroundWindow() }) as isize;
        let blocked = other_modifiers_held();
        let guard = ACTIVE_SHIFT_HOOK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(ctx) = guard.as_ref()
            && ctx.hook_active.load(Ordering::Acquire)
        {
            let triggered = ctx
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .process(ShiftKeyEvent {
                    key: kb.vkCode,
                    down,
                    time: kb.time,
                    window: fg,
                    blocked,
                });
            if triggered {
                let _ = ctx
                    .events
                    .push(SelectionEvent::ShortcutTriggered { window_hwnd: fg });
                let _ = ctx.cmd_tx.try_send(ReaderCommand::ScanManual {
                    window_hwnd: fg,
                    focus_hwnd: 0,
                });
            }
        }
    }
    // SAFETY: Chains to next hook in global Windows keyboard hook chain.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// Long-lived ABI 2.2 UIAutomation + keyboard shortcut selection coordinator.
pub struct SelectionReaderHandle {
    events: Arc<EventQueue<SelectionEvent>>,
    cmd_tx: Sender<ReaderCommand>,
    mta_thread: Mutex<Option<JoinHandle<()>>>,
    hook_thread: Mutex<Option<JoinHandle<()>>>,
    last_selection_id: AtomicU64,
    hook_ctx: Arc<ShiftHookContext>,
}

impl Drop for SelectionReaderHandle {
    fn drop(&mut self) {
        self.hook_ctx.hook_active.store(false, Ordering::Release);
        let tid = SHIFT_HOOK_TID.swap(0, Ordering::AcqRel);
        if tid != 0 {
            // SAFETY: Posts `WM_QUIT` to the hook message loop thread so `UnhookWindowsHookEx` runs cleanly.
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, 0, 0);
            }
        }
        let _ = self.cmd_tx.try_send(ReaderCommand::Shutdown);
        if let Some(h) = self
            .mta_thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            let _ = h.join();
        }
        if let Some(h) = self
            .hook_thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            let _ = h.join();
        }
    }
}

impl SelectionReaderHandle {
    /// Creates an MTA UIAutomation selection reader coordinator.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] on malformed JSON or [`VnCoreError::Failure`] on thread spawn errors.
    pub fn create(policy_json: &str) -> Result<Self, VnCoreError> {
        let policy = if policy_json.trim().is_empty() {
            SelectionPolicyDto::default()
        } else {
            serde_json::from_str::<SelectionPolicyDto>(policy_json)
                .map_err(|_| VnCoreError::InvalidArg("invalid selection policy JSON"))?
        };
        let events = Arc::new(EventQueue::new(
            EVENT_CAP,
            policy.target_hwnd,
            WM_VNOTCH_WAKE,
        ));
        let (cmd_tx, cmd_rx) = bounded(CMD_CAP);
        let hook_ctx = Arc::new(ShiftHookContext {
            state: Mutex::new(ShiftTapState::default()),
            events: Arc::clone(&events),
            cmd_tx: cmd_tx.clone(),
            hook_active: AtomicBool::new(policy.enable_shift_hook),
        });
        let mta_events = Arc::clone(&events);
        let mta_policy = policy.clone();
        let mta_thread = thread::Builder::new()
            .name("vnotch-m11-uia".to_owned())
            .spawn(move || run_mta_worker(&mta_events, &cmd_rx, mta_policy))
            .map_err(|e| VnCoreError::Failure(format!("spawn uia worker failed: {e}")))?;
        let hook_thread = Self::maybe_spawn_hook(&hook_ctx, policy.enable_shift_hook)?;
        Ok(Self {
            events,
            cmd_tx,
            mta_thread: Mutex::new(Some(mta_thread)),
            hook_thread: Mutex::new(hook_thread),
            last_selection_id: AtomicU64::new(0),
            hook_ctx,
        })
    }

    fn maybe_spawn_hook(
        ctx: &Arc<ShiftHookContext>,
        enabled: bool,
    ) -> Result<Option<JoinHandle<()>>, VnCoreError> {
        if !enabled {
            return Ok(None);
        }
        *ACTIVE_SHIFT_HOOK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::clone(ctx));
        let handle = thread::Builder::new()
            .name("vnotch-m11-shift".to_owned())
            .spawn(run_shift_hook_loop)
            .map_err(|e| VnCoreError::Failure(format!("spawn shift hook failed: {e}")))?;
        Ok(Some(handle))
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
        self.events.set_target_hwnd(policy.target_hwnd);
        self.cmd_tx
            .try_send(ReaderCommand::UpdatePolicy(policy))
            .map_err(|e| match e {
                TrySendError::Full(_) => VnCoreError::LimitExceeded("selection queue full"),
                TrySendError::Disconnected(_) => {
                    VnCoreError::Failure("selection worker stopped".to_owned())
                }
            })
    }

    /// Triggers a manual selection scan for the current foreground or specified window.
    ///
    /// # Errors
    /// Returns `LimitExceeded` if queue is full or `Failure` if worker stopped.
    pub fn request_manual(&self, window_hwnd: isize, focus_hwnd: isize) -> Result<(), VnCoreError> {
        self.cmd_tx
            .try_send(ReaderCommand::ScanManual {
                window_hwnd,
                focus_hwnd,
            })
            .map_err(|e| match e {
                TrySendError::Full(_) => VnCoreError::LimitExceeded("selection queue full"),
                TrySendError::Disconnected(_) => {
                    VnCoreError::Failure("selection worker stopped".to_owned())
                }
            })
    }

    /// Requests asynchronous replacement of an observed selection.
    ///
    /// # Errors
    /// Returns `LimitExceeded` if queue is full or `Failure` if worker stopped.
    pub fn request_replace(
        &self,
        selection_id: i64,
        replacement: String,
    ) -> Result<(), VnCoreError> {
        let expected = LEGACY_SELECTIONS
            .acquire(selection_id)
            .map_or_default(|s| s.text.clone());
        self.last_selection_id
            .store(selection_id.cast_unsigned(), Ordering::Release);
        self.cmd_tx
            .try_send(ReaderCommand::Replace {
                selection_id,
                expected,
                replacement,
            })
            .map_err(|e| match e {
                TrySendError::Full(_) => VnCoreError::LimitExceeded("selection queue full"),
                TrySendError::Disconnected(_) => {
                    VnCoreError::Failure("selection worker stopped".to_owned())
                }
            })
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

struct MtaWorker<'a> {
    events: &'a EventQueue<SelectionEvent>,
    policy: SelectionPolicyDto,
    prev_handle: i64,
}

impl MtaWorker<'_> {
    fn push_observed_entry(&mut self, id: i64, entry: &LegacySelection, protected: bool) {
        self.prev_handle = id;
        let valid_rect = selection_valid_bounds(SelectionBounds {
            is_empty: false,
            x: entry.bounds[0],
            y: entry.bounds[1],
            width: entry.bounds[2],
            height: entry.bounds[3],
        });
        let _ = self.events.push(SelectionEvent::SelectionObserved {
            selection_id: id,
            text: entry.text.clone(),
            bounds: if valid_rect { entry.bounds } else { [0.0; 4] },
            editable: entry.editable,
            truncated: entry.truncated,
            protected_input: protected,
        });
    }

    fn handle_scan(&mut self, window_hwnd: isize, focus_hwnd: isize) {
        let target = if window_hwnd != 0 {
            window_hwnd
        } else {
            // SAFETY: `GetForegroundWindow` is safe on any thread.
            (unsafe { GetForegroundWindow() }) as isize
        };
        let Ok((maybe_id, protected)) = capture_selection_handle(SelectionCaptureReq {
            window_hwnd: target,
            focus_hwnd,
            previous_handle: self.prev_handle,
            allow_self: self.policy.allow_self,
            limit: self.policy.limit.clamp(1, 65_536),
        }) else {
            return;
        };
        if let Some(id) = maybe_id
            && let Some(entry) = LEGACY_SELECTIONS.acquire(id)
        {
            self.push_observed_entry(id, &entry, protected);
        } else if protected {
            let _ = self.events.push(SelectionEvent::SelectionObserved {
                selection_id: 0,
                text: String::new(),
                bounds: [0.0; 4],
                editable: false,
                truncated: false,
                protected_input: true,
            });
        }
    }
}

fn handle_mta_replace(
    events: &EventQueue<SelectionEvent>,
    selection_id: i64,
    expected: &str,
    replacement: &str,
) {
    let outcome = prepare_replace_selection(selection_id, expected, replacement, || false);
    let final_outcome = if outcome == 2 && send_unicode_replacement(replacement).unwrap_or(false) {
        1
    } else {
        outcome
    };
    let _ = events.push(SelectionEvent::ReplacementOutcome {
        selection_id,
        outcome: final_outcome,
    });
}

fn run_mta_worker(
    events: &EventQueue<SelectionEvent>,
    rx: &Receiver<ReaderCommand>,
    policy: SelectionPolicyDto,
) {
    let _com = ComMtaGuard::enter_mta();
    let mut worker = MtaWorker {
        events,
        policy,
        prev_handle: 0,
    };
    while let Ok(cmd) = rx.recv() {
        match cmd {
            ReaderCommand::Shutdown => break,
            ReaderCommand::UpdatePolicy(next) => worker.policy = next,
            ReaderCommand::ScanManual {
                window_hwnd,
                focus_hwnd,
            } => worker.handle_scan(window_hwnd, focus_hwnd),
            ReaderCommand::Replace {
                selection_id,
                expected,
                replacement,
            } => handle_mta_replace(worker.events, selection_id, &expected, &replacement),
        }
    }
}

fn run_shift_hook_loop() {
    // SAFETY: `GetCurrentThreadId` returns the current thread ID for `WM_QUIT` teardown.
    let tid = unsafe { GetCurrentThreadId() };
    SHIFT_HOOK_TID.store(tid, Ordering::Release);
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
        return;
    }
    SHIFT_HOOK_HANDLE.store(hook as isize, Ordering::Release);
    let mut msg = MSG::default();
    // SAFETY: Standard Win32 `GetMessageW` pump exiting cleanly on `WM_QUIT` (`<= 0`).
    while unsafe { GetMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
        // SAFETY: Dispatches retrieved message inside dedicated hook pump.
        unsafe {
            let _ = TranslateMessage(&raw const msg);
            let _ = DispatchMessageW(&raw const msg);
        }
    }
    let handle = SHIFT_HOOK_HANDLE.swap(0, Ordering::AcqRel);
    if handle != 0 {
        // SAFETY: `handle` was returned by `SetWindowsHookExW` on this thread.
        unsafe {
            let _ = UnhookWindowsHookEx(handle as HHOOK);
        }
    }
}
