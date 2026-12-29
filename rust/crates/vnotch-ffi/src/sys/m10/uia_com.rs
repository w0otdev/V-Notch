//! Win32 UI Automation for selecting the playing media tab and browser back navigation.

use super::window_scan::{caption_matches_platform, caption_rank};
use std::collections::VecDeque;
use std::ffi::c_void;
use vnotch_core::media::heuristics::{
    is_track_compatible_with_window_title, media_tab_match_rank, unique_media_tab,
};
use vnotch_core::media::platform::{MediaPlatform, is_known_browser_process};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Variant::VT_BOOL;
use windows::Win32::System::Variant::VT_BSTR;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationCondition, IUIAutomationElement,
    IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern,
    IUIAutomationSelectionItemPattern, IUIAutomationTreeWalker, TreeScope_Children,
    UIA_AutomationIdPropertyId, UIA_ButtonControlTypeId, UIA_ControlTypePropertyId,
    UIA_DocumentControlTypeId, UIA_InvokePatternId, UIA_IsEnabledPropertyId,
    UIA_IsOffscreenPropertyId, UIA_ItemStatusPropertyId, UIA_LegacyIAccessiblePatternId,
    UIA_NamePropertyId, UIA_PROPERTY_ID, UIA_SelectionItemPatternId, UIA_TabItemControlTypeId,
    UIA_ToolBarControlTypeId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_APPCOMMAND,
};

use super::http_pipelines::MediaSnapshot;
use super::uia_winevent::{BrowserTabAction, VisibleWindowInfo, win32_sta};

const APPCOMMAND_BROWSER_BACKWARD: isize = 1;

/// Called from the thumbnail's background action. Resolve windows at click time:
/// the foreground tab and hence the window caption can be completely unrelated.
pub(super) fn activate_media_source(snapshot: &MediaSnapshot) -> bool {
    let Some(uia) = create_uia() else {
        return false;
    };
    let pids = super::resolve_source_process_ids(&snapshot.source_app_id);
    if pids.is_empty() {
        return false;
    }
    let windows = win32_sta::enumerate_windows(Some(&pids));
    if snapshot.is_browser_session
        || windows
            .iter()
            .any(|w| is_known_browser_process(&w.process_name))
    {
        return activate_matching_tab(&uia.api, snapshot, &windows).unwrap_or(false);
    }
    windows
        .iter()
        .find(|w| is_track_compatible_with_window_title(&snapshot.track, &w.title))
        .or_else(|| windows.first())
        .is_some_and(|w| win32_sta::activate_hwnd_only(w.hwnd))
}

fn browser_tab_walker(api: &IUIAutomation) -> windows::core::Result<IUIAutomationTreeWalker> {
    // Documents are leaves of this filtered walk, so ARIA tabs inside webpages
    // cannot be mistaken for real browser tabs. Hidden background tabs are eligible.
    // SAFETY: All UIA interfaces and property variants live on this COM-initialized thread.
    unsafe {
        let tabs = api.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &UIA_TabItemControlTypeId.0.into(),
        )?;
        let docs = api.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &UIA_DocumentControlTypeId.0.into(),
        )?;
        api.CreateTreeWalker(&api.CreateOrCondition(&tabs, &docs)?)
    }
}

fn tab_rank(snapshot: &MediaSnapshot, tab: &IUIAutomationElement) -> u8 {
    let name = current_prop_str(tab, UIA_NamePropertyId);
    if !caption_matches_platform(MediaPlatform::parse(&snapshot.media_source), &name) {
        return 0;
    }
    let rank = media_tab_match_rank(
        (&snapshot.track, &snapshot.artist),
        &name,
        &current_prop_str(tab, UIA_ItemStatusPropertyId),
        snapshot.is_playing,
    );
    if rank > 0 {
        return rank + 1;
    }
    caption_rank(&snapshot.track, &snapshot.artist, &name)
}

fn find_matching_tab(
    api: &IUIAutomation,
    snapshot: &MediaSnapshot,
    windows: &[VisibleWindowInfo],
) -> windows::core::Result<Option<(isize, IUIAutomationElement)>> {
    let walker = browser_tab_walker(api)?;
    let mut matches = Vec::new();
    for window in windows {
        // SAFETY: UIA validates the enumerated handle and returns owned element references.
        let Ok(root) = (unsafe { api.ElementFromHandle(HWND(window.hwnd as *mut c_void)) }) else {
            continue;
        };
        // SAFETY: The walker only visits direct siblings in its filtered view of this window.
        let mut child = unsafe { walker.GetFirstChildElement(&root) };
        while let Ok(tab) = child {
            // SAFETY: Both the walker and current element remain valid for these COM calls.
            child = unsafe { walker.GetNextSiblingElement(&tab) };
            // SAFETY: The provider can invalidate a tab between enumeration and inspection.
            if unsafe { tab.CurrentControlType() }.ok() != Some(UIA_TabItemControlTypeId) {
                continue;
            }
            let rank = tab_rank(snapshot, &tab);
            if rank != 0 {
                matches.push((rank, window.hwnd, tab));
            }
        }
    }
    let Some(index) = unique_media_tab(matches.iter().map(|entry| entry.0)) else {
        return Ok(None);
    };
    let (rank, hwnd, tab) = matches.swap_remove(index);
    // A tab can navigate or stop playing while the remaining windows are inspected.
    if tab_rank(snapshot, &tab) != rank {
        return Ok(None);
    }
    Ok(Some((hwnd, tab)))
}

fn activate_matching_tab(
    api: &IUIAutomation,
    snapshot: &MediaSnapshot,
    windows: &[VisibleWindowInfo],
) -> windows::core::Result<bool> {
    let Some((hwnd, tab)) = find_matching_tab(api, snapshot, windows)? else {
        return Ok(false);
    };
    select_tab(&tab)?;
    Ok(win32_sta::activate_hwnd_only(hwnd))
}

/// Navigates the matching browser media tab backward without touching unrelated foreground tabs.
pub(super) fn navigate_media_source_back(
    snapshot: &MediaSnapshot,
    uia_worker: &super::uia_winevent::StaUiaWorker,
) -> bool {
    let pids = super::resolve_source_process_ids(&snapshot.source_app_id);
    if pids.is_empty() {
        return false;
    }
    let windows = win32_sta::enumerate_windows(Some(&pids));
    if let Some(uia) = create_uia()
        // SAFETY: Valid COM UIA factory pointer initialized on COM apartment.
        && let Ok(cond) = (unsafe { uia.api.CreateTrueCondition() })
        && let Ok(Some((hwnd, tab))) = find_matching_tab(&uia.api, snapshot, &windows)
    {
        return select_tab(&tab).is_ok() && navigate_tab_back(&uia.api, &cond, hwnd);
    }
    let platform = MediaPlatform::parse(&snapshot.media_source);
    let index = unique_media_tab(windows.iter().map(|w| {
        if caption_matches_platform(platform, &w.title) {
            caption_rank(&snapshot.track, &snapshot.artist, &w.title)
        } else {
            0
        }
    }));
    if index.is_some_and(|i| windows[i].hwnd == uia_worker.last_media_hwnd()) {
        return uia_worker.perform_browser_action(BrowserTabAction::NavigateBack);
    }
    false
}

fn select_tab(tab: &IUIAutomationElement) -> windows::core::Result<()> {
    // SAFETY: These patterns belong to the matched tab, on the same apartment as the lookup.
    unsafe {
        if let Ok(selection) =
            tab.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
        {
            if selection
                .CurrentIsSelected()
                .is_ok_and(windows::core::BOOL::as_bool)
            {
                return Ok(());
            }
            return selection.Select();
        }
        tab.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
            UIA_LegacyIAccessiblePatternId,
        )?
        .DoDefaultAction()
    }
}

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
