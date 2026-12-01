//! Win32 UI Automation (`IUIAutomation`) helper for browser back-navigation actions.

use std::collections::VecDeque;
use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Variant::VT_BOOL;
use windows::Win32::System::Variant::VT_BSTR;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationCondition, IUIAutomationElement,
    IUIAutomationInvokePattern, TreeScope_Children, UIA_AutomationIdPropertyId,
    UIA_ButtonControlTypeId, UIA_DocumentControlTypeId, UIA_InvokePatternId,
    UIA_IsEnabledPropertyId, UIA_IsOffscreenPropertyId, UIA_NamePropertyId, UIA_PROPERTY_ID,
    UIA_ToolBarControlTypeId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_APPCOMMAND,
};

use super::uia_winevent::BrowserTabAction;

const APPCOMMAND_BROWSER_BACKWARD: isize = 1;

/// Dispatches `action` on `hwnd` via `IUIAutomation`, falling back to `ShowWindow`/`SetForegroundWindow`.
pub fn perform_uia_browser_action(hwnd: isize, action: BrowserTabAction) -> bool {
    if hwnd == 0 {
        return false;
    }
    if action == BrowserTabAction::NavigateBack
        && let Some(uia) = create_uia()
        // SAFETY: Valid COM UIA factory pointer initialized on COM apartment.
        && let Ok(cond) = (unsafe { uia.api.CreateTrueCondition() })
        && navigate_tab_back(&uia.api, &cond, hwnd)
    {
        return true;
    }
    super::uia_winevent::win32_sta::activate_hwnd_fallback(hwnd, action)
}

struct ComScope {
    should_uninit: bool,
}

impl Drop for ComScope {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: Matches a preceding `CoInitializeEx` returning `S_OK` or `S_FALSE` on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

struct ComUia {
    // Field order guarantees `api` is released before `_scope` calls `CoUninitialize`.
    api: IUIAutomation,
    _scope: ComScope,
}

fn create_uia() -> Option<ComUia> {
    // SAFETY: Initializing MTA tolerates already-initialized STA/MTA threads via `RPC_E_CHANGED_MODE`.
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let scope = ComScope {
        should_uninit: hr.is_ok(),
    };
    // SAFETY: `CoCreateInstance` runs while thread COM aperture is active (`scope` stays alive).
    let api = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.ok()?;
    Some(ComUia { api, _scope: scope })
}

fn navigate_tab_back(api: &IUIAutomation, cond: &IUIAutomationCondition, hwnd_val: isize) -> bool {
    let hwnd = HWND(hwnd_val as *mut c_void);
    if is_chromium_hwnd(hwnd_val) {
        let mut unused = 0usize;
        // SAFETY: Sending `WM_APPCOMMAND` with `SMTO_ABORTIFHUNG` bounded to 500 ms on browser HWND.
        let res = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_APPCOMMAND,
                WPARAM(hwnd_val.cast_unsigned()),
                LPARAM(APPCOMMAND_BROWSER_BACKWARD << 16),
                SMTO_ABORTIFHUNG,
                500,
                Some(&raw mut unused),
            )
        };
        return res.0 != 0;
    }
    for btn in scan_firefox_back_buttons(api, cond, hwnd) {
        // SAFETY: `btn` is a valid UIA button COM element.
        let inv_res =
            unsafe { btn.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) };
        if let Ok(inv) = inv_res {
            // SAFETY: `inv` is a valid `IUIAutomationInvokePattern` retrieved from `btn`.
            if unsafe { inv.Invoke() }.is_ok() {
                return true;
            }
        }
    }
    false
}

#[derive(Default)]
struct ChromeBfs {
    back_buttons: Vec<IUIAutomationElement>,
    queue: VecDeque<(IUIAutomationElement, usize, bool)>,
    visited: usize,
}

fn scan_firefox_back_buttons(
    api: &IUIAutomation,
    cond: &IUIAutomationCondition,
    hwnd: HWND,
) -> Vec<IUIAutomationElement> {
    let mut bfs = ChromeBfs::default();
    // SAFETY: COM call on valid HWND.
    let Ok(root) = (unsafe { api.ElementFromHandle(hwnd) }) else {
        return bfs.back_buttons;
    };
    bfs.queue.push_back((root, 0, false));
    while let Some((elem, depth, in_toolbar)) = bfs.queue.pop_front() {
        if bfs.visited >= 256 || depth >= 8 {
            continue;
        }
        step_chrome_parent(&mut bfs, cond, &elem, (depth, in_toolbar));
    }
    bfs.back_buttons
}

fn step_chrome_parent(
    bfs: &mut ChromeBfs,
    cond: &IUIAutomationCondition,
    elem: &IUIAutomationElement,
    state: (usize, bool),
) {
    let (depth, in_toolbar) = state;
    // SAFETY: UIA `FindAll(TreeScope_Children)` on valid parent element.
    let Ok(children) = (unsafe { elem.FindAll(TreeScope_Children, cond) }) else {
        return;
    };
    // SAFETY: `children` is a valid COM `IUIAutomationElementArray`.
    let len = unsafe { children.Length() }.unwrap_or(0);
    for i in 0..len {
        if bfs.visited >= 256 {
            break;
        }
        bfs.visited += 1;
        // SAFETY: `i` is in `0..len` for valid `children` COM array.
        let Ok(child) = (unsafe { children.GetElement(i) }) else {
            continue;
        };
        // SAFETY: `child` is a valid COM `IUIAutomationElement`.
        let Ok(ctrl) = (unsafe { child.CurrentControlType() }) else {
            continue;
        };
        if ctrl == UIA_DocumentControlTypeId {
            continue;
        }
        let toolbar = in_toolbar || ctrl == UIA_ToolBarControlTypeId;
        if ctrl == UIA_ButtonControlTypeId && toolbar && is_back_button(&child) {
            bfs.back_buttons.push(child.clone());
        }
        bfs.queue.push_back((child, depth + 1, toolbar));
    }
}

fn is_back_button(elem: &IUIAutomationElement) -> bool {
    let name = current_prop_str(elem, UIA_NamePropertyId);
    let id = current_prop_str(elem, UIA_AutomationIdPropertyId);
    let label_match = id == "back_button"
        || name.eq_ignore_ascii_case("Back")
        || starts_with_icase(&name, "Back (")
        || name.eq_ignore_ascii_case("Quay lại")
        || starts_with_icase(&name, "Quay lại (");
    label_match
        && current_prop_bool(elem, UIA_IsEnabledPropertyId)
        && !current_prop_bool(elem, UIA_IsOffscreenPropertyId)
}

fn current_prop_str(elem: &IUIAutomationElement, id: UIA_PROPERTY_ID) -> String {
    // SAFETY: Querying UIA property variant on valid UIA element; `ManuallyDrop<BSTR>` is read-only before `VariantClear` on Drop.
    let Ok(val) = (unsafe { elem.GetCurrentPropertyValue(id) }) else {
        return String::new();
    };
    // SAFETY: `vt == VT_BSTR` guarantees union active field is `bstrVal`.
    unsafe {
        if val.Anonymous.Anonymous.vt == VT_BSTR {
            val.Anonymous.Anonymous.Anonymous.bstrVal.to_string()
        } else {
            String::new()
        }
    }
}

fn current_prop_bool(elem: &IUIAutomationElement, id: UIA_PROPERTY_ID) -> bool {
    // SAFETY: Querying UIA bool property variant on valid UIA element.
    let Ok(val) = (unsafe { elem.GetCurrentPropertyValue(id) }) else {
        return false;
    };
    // SAFETY: `vt == VT_BOOL` guarantees union active field is `boolVal`.
    unsafe {
        val.Anonymous.Anonymous.vt == VT_BOOL && val.Anonymous.Anonymous.Anonymous.boolVal.as_bool()
    }
}

fn is_chromium_hwnd(hwnd_val: isize) -> bool {
    let mut cls = [0u16; 64];
    // SAFETY: Bounded stack class-name read on candidate HWND.
    let len = unsafe { GetClassNameW(HWND(hwnd_val as *mut c_void), &mut cls) };
    if len <= 0 {
        return false;
    }
    let name = String::from_utf16_lossy(&cls[..usize::try_from(len).unwrap_or(0)]);
    name.starts_with("Chrome_WidgetWin")
}

fn starts_with_icase(hay: &str, prefix: &str) -> bool {
    hay.len() >= prefix.len() && hay[..prefix.len()].eq_ignore_ascii_case(prefix)
}
