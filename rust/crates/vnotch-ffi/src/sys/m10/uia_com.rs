//! Win32 UI Automation (`IUIAutomation`) helpers for browser URL scanning, tab actions, and Spotify track reading.

use std::collections::VecDeque;
use std::ffi::c_void;

use vnotch_core::media::heuristics::{
    TabItemScoreInputs, activator_normalize_media_title, activator_normalize_title, score_tab_item,
};
use vnotch_core::media::platform::MediaPlatform;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Variant::{VARIANT, VT_BOOL, VT_BSTR};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationCondition, IUIAutomationElement,
    IUIAutomationInvokePattern, IUIAutomationSelectionItemPattern, TreeScope_Children,
    TreeScope_Descendants, UIA_AutomationIdPropertyId, UIA_ButtonControlTypeId,
    UIA_ControlTypePropertyId, UIA_DocumentControlTypeId, UIA_HelpTextPropertyId,
    UIA_HyperlinkControlTypeId, UIA_InvokePatternId, UIA_IsEnabledPropertyId,
    UIA_IsOffscreenPropertyId, UIA_LegacyIAccessibleValuePropertyId, UIA_NamePropertyId,
    UIA_PROPERTY_ID, UIA_SelectionItemPatternId, UIA_TabItemControlTypeId,
    UIA_ToolBarControlTypeId, UIA_ValueValuePropertyId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindow, SMTO_ABORTIFHUNG,
    SendMessageTimeoutW, WM_APPCOMMAND,
};
use windows::core::{BOOL, BSTR};

const APPCOMMAND_BROWSER_BACKWARD: isize = 1;

use super::uia_winevent::BrowserTabAction;

/// Query parameters for `activate_or_back_browser_tab`.
pub struct TabActionQuery<'a> {
    pub back: bool,
    pub track: &'a str,
    pub artist: &'a str,
    pub youtube_title: &'a str,
    pub youtube_id: &'a str,
    pub source: &'a str,
    pub platform: i32,
}

struct TabItem {
    element: IUIAutomationElement,
    title: String,
    help: String,
}

#[derive(Default)]
struct ChromeScan {
    tabs: Vec<TabItem>,
    back_buttons: Vec<IUIAutomationElement>,
}

/// Activates or navigates back on the best matching browser tab across `windows`.
pub fn activate_or_back_browser_tab(windows: &[isize], q: &TabActionQuery<'_>) -> bool {
    let Some(uia) = create_uia() else {
        return false;
    };
    let api = &uia.api;
    // SAFETY: Valid COM UIA factory pointer initialized on COM apartment.
    let Ok(cond) = (unsafe { api.CreateTrueCondition() }) else {
        return false;
    };
    let norm_track = if q.back {
        activator_normalize_media_title(q.track, q.source)
    } else {
        String::new()
    };
    if q.back && norm_track.chars().count() < 3 {
        return false;
    }
    let ctx = TabMatchCtx {
        api,
        cond: &cond,
        q,
        norm_track: &norm_track,
    };
    let Some((best, best_hwnd)) = pick_best_tab(&ctx, windows) else {
        return false;
    };
    if !q.back {
        let activated = super::uia_winevent::win32_sta::activate_hwnd_only(best_hwnd);
        let selected = select_tab_element(&best);
        return activated || selected;
    }
    if !select_tab_element(&best) || !is_tab_selected(&best) {
        return false;
    }
    navigate_tab_back(api, &cond, best_hwnd)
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

/// Reads `(title, artists, track_url)` from a running `spotify.exe` Electron window via UIA.
pub fn read_spotify_local_track(include_track_id: bool) -> Option<(String, String, String)> {
    let uia = create_uia()?;
    let api = &uia.api;
    let doc_var = VARIANT::from(UIA_DocumentControlTypeId.0);
    // SAFETY: `CreatePropertyCondition` borrows `doc_var` for the duration of the COM call.
    let doc_cond =
        unsafe { api.CreatePropertyCondition(UIA_ControlTypePropertyId, &doc_var) }.ok()?;
    let hwnds = enumerate_spotify_windows();
    for hwnd_val in hwnds {
        let hwnd = HWND(hwnd_val as *mut c_void);
        // SAFETY: `IsWindow` safely probes HWND validity prior to COM `ElementFromHandle`.
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            continue;
        }
        // SAFETY: `hwnd` was validated by `IsWindow` above on an active COM apartment.
        let Ok(root) = (unsafe { api.ElementFromHandle(hwnd) }) else {
            continue;
        };
        // SAFETY: `root` is a valid UIA COM element and `doc_cond` is a valid condition.
        let Ok(doc) = (unsafe { root.FindFirst(TreeScope_Descendants, &doc_cond) }) else {
            continue;
        };
        let doc_name = current_name(&doc);
        let Some((title, artists)) = parse_doc_title(&doc_name) else {
            continue;
        };
        let track_url = if include_track_id {
            find_spotify_track_link(api, &doc, &title, &doc_name)
        } else {
            String::new()
        };
        return Some((title, artists, track_url));
    }
    None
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

struct TabMatchCtx<'a> {
    api: &'a IUIAutomation,
    cond: &'a IUIAutomationCondition,
    q: &'a TabActionQuery<'a>,
    norm_track: &'a str,
}

fn pick_best_tab(
    ctx: &TabMatchCtx<'_>,
    windows: &[isize],
) -> Option<(IUIAutomationElement, isize)> {
    let mut best: Option<IUIAutomationElement> = None;
    let mut best_hwnd = 0isize;
    let mut best_score = 0i32;
    for &hwnd_val in windows {
        let chrome = scan_chrome(
            ctx.api,
            ctx.cond,
            HWND(hwnd_val as *mut c_void),
            ScanTarget::ChromeTabs,
        );
        for tab in chrome.tabs {
            let score = if ctx.q.back {
                if !contains_icase(&activator_normalize_title(&tab.title), ctx.norm_track) {
                    continue;
                }
                if best.is_some() {
                    return None;
                }
                100
            } else {
                score_tab(&tab, ctx.q)
            };
            if score > best_score {
                best = Some(tab.element);
                best_hwnd = hwnd_val;
                best_score = score;
            }
        }
    }
    (best_score >= 30)
        .then_some(best.zip(Some(best_hwnd)))
        .flatten()
}

fn score_tab(tab: &TabItem, q: &TabActionQuery<'_>) -> i32 {
    let plat = match q.platform {
        1 => MediaPlatform::Spotify,
        2 => MediaPlatform::YouTube,
        3 => MediaPlatform::SoundCloud,
        4 => MediaPlatform::AppleMusic,
        5 => MediaPlatform::Browser,
        _ => MediaPlatform::Unknown,
    };
    score_tab_item(&TabItemScoreInputs {
        tab_title: &tab.title,
        tab_help: &tab.help,
        current_track: q.track,
        current_artist: q.artist,
        youtube_title: q.youtube_title,
        youtube_video_id: q.youtube_id,
        media_source: q.source,
        platform: plat,
    })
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
    let chrome = scan_chrome(api, cond, hwnd, ScanTarget::FirefoxBack);
    for btn in chrome.back_buttons {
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

#[derive(Copy, Clone, Eq, PartialEq)]
enum ScanTarget {
    ChromeTabs,
    FirefoxBack,
}

#[derive(Default)]
struct ChromeBfs {
    out: ChromeScan,
    queue: VecDeque<(IUIAutomationElement, usize, bool)>,
    visited: usize,
}

fn scan_chrome(
    api: &IUIAutomation,
    cond: &IUIAutomationCondition,
    hwnd: HWND,
    target: ScanTarget,
) -> ChromeScan {
    let mut bfs = ChromeBfs::default();
    // SAFETY: COM call on valid HWND.
    let Ok(root) = (unsafe { api.ElementFromHandle(hwnd) }) else {
        return bfs.out;
    };
    bfs.queue.push_back((root, 0, false));
    while let Some((elem, depth, in_toolbar)) = bfs.queue.pop_front() {
        if bfs.visited >= 256 || depth >= 8 {
            continue;
        }
        step_chrome_parent(&mut bfs, cond, &elem, (depth, in_toolbar, target));
    }
    bfs.out
}

fn step_chrome_parent(
    bfs: &mut ChromeBfs,
    cond: &IUIAutomationCondition,
    elem: &IUIAutomationElement,
    state: (usize, bool, ScanTarget),
) {
    let (depth, in_toolbar, target) = state;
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
        inspect_chrome_child(bfs, &child, (ctrl.0, toolbar, depth, target));
    }
}

fn inspect_chrome_child(
    bfs: &mut ChromeBfs,
    child: &IUIAutomationElement,
    meta: (i32, bool, usize, ScanTarget),
) {
    let (ctrl_id, toolbar, depth, target) = meta;
    if ctrl_id == UIA_TabItemControlTypeId.0 && target == ScanTarget::ChromeTabs {
        bfs.out.tabs.push(TabItem {
            element: child.clone(),
            title: current_prop_str(child, UIA_NamePropertyId),
            help: current_prop_str(child, UIA_HelpTextPropertyId),
        });
        return;
    }
    if ctrl_id == UIA_ButtonControlTypeId.0
        && target == ScanTarget::FirefoxBack
        && toolbar
        && is_back_button(child)
    {
        bfs.out.back_buttons.push(child.clone());
    }
    bfs.queue.push_back((child.clone(), depth + 1, toolbar));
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

fn select_tab_element(elem: &IUIAutomationElement) -> bool {
    // SAFETY: Querying UIA patterns on valid tab COM object.
    unsafe {
        if let Ok(sel) = elem
            .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
            && sel.Select().is_ok()
        {
            return true;
        }
        if let Ok(inv) = elem.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
            && inv.Invoke().is_ok()
        {
            return true;
        }
    }
    false
}

fn is_tab_selected(elem: &IUIAutomationElement) -> bool {
    // SAFETY: Reading `CurrentIsSelected` on valid tab COM object.
    unsafe {
        elem.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
            .ok()
            .and_then(|sel| sel.CurrentIsSelected().ok())
            .is_some_and(BOOL::as_bool)
    }
}

fn find_spotify_track_link(
    api: &IUIAutomation,
    doc: &IUIAutomationElement,
    title: &str,
    expected_doc_name: &str,
) -> String {
    let type_var = VARIANT::from(UIA_HyperlinkControlTypeId.0);
    // SAFETY: Valid COM UIA factory and stack-pinned `VARIANT`.
    let Ok(by_type) =
        (unsafe { api.CreatePropertyCondition(UIA_ControlTypePropertyId, &type_var) })
    else {
        return String::new();
    };
    let name_var = VARIANT::from(BSTR::from(title));
    // SAFETY: Valid COM UIA factory and stack-pinned `VARIANT`.
    let Ok(by_name) = (unsafe { api.CreatePropertyCondition(UIA_NamePropertyId, &name_var) })
    else {
        return String::new();
    };
    // SAFETY: `by_type` and `by_name` are valid UIA condition pointers.
    let Ok(link_cond) = (unsafe { api.CreateAndCondition(&by_type, &by_name) }) else {
        return String::new();
    };
    // SAFETY: `doc` is a valid document element and `link_cond` is a valid UIA condition.
    let Ok(links) = (unsafe { doc.FindAll(TreeScope_Descendants, &link_cond) }) else {
        return String::new();
    };
    // SAFETY: `links` is a valid UIA element array.
    let count = unsafe { links.Length() }.unwrap_or(0);
    if count <= 0 || count > 100 {
        return String::new();
    }
    pick_unique_spotify_link(&links, count, doc, expected_doc_name)
}

fn pick_unique_spotify_link(
    links: &windows::Win32::UI::Accessibility::IUIAutomationElementArray,
    count: i32,
    doc: &IUIAutomationElement,
    expected_doc_name: &str,
) -> String {
    let mut matched = String::new();
    for i in 0..count {
        // SAFETY: `i` is in `0..count` within `links` bounds.
        let Ok(link) = (unsafe { links.GetElement(i) }) else {
            continue;
        };
        let mut cand = current_prop_str(&link, UIA_ValueValuePropertyId);
        if cand.is_empty() {
            cand = current_prop_str(&link, UIA_LegacyIAccessibleValuePropertyId);
        }
        if !starts_with_icase(&cand, "https://open.spotify.com/")
            && !starts_with_icase(&cand, "spotify:track:")
        {
            continue;
        }
        if !matched.is_empty() && matched != cand {
            return String::new();
        }
        matched = cand;
    }
    if current_name(doc) == expected_doc_name {
        matched
    } else {
        String::new()
    }
}

fn enumerate_spotify_windows() -> Vec<isize> {
    let mut hwnds = Vec::with_capacity(4);
    let ptr = (&raw mut hwnds).cast::<c_void>() as isize;
    // SAFETY: Stack pointer passed cleanly as synchronous `EnumWindows` `LPARAM`.
    unsafe {
        let _ = EnumWindows(Some(enum_spotify_cb), LPARAM(ptr));
    }
    hwnds
}

unsafe extern "system" fn enum_spotify_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut cls = [0u16; 64];
        // SAFETY: Valid HWND and bounded stack buffer.
        let len = unsafe { GetClassNameW(hwnd, &mut cls) };
        if len <= 0 {
            return;
        }
        let cls_name = String::from_utf16_lossy(&cls[..usize::try_from(len).unwrap_or(0)]);
        if !cls_name.eq_ignore_ascii_case("Chrome_WidgetWin_1") {
            return;
        }
        let mut pid = 0u32;
        // SAFETY: Valid stack `pid` output pointer.
        unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut pid)) };
        let stem = super::uia_winevent::win32_sta::read_process_stem_pub(pid);
        if stem == "spotify" {
            let vec_ptr = lparam.0 as *mut Vec<isize>;
            // SAFETY: Synchronous `EnumWindows` callback stack Vec borrow.
            if let Some(list) = unsafe { vec_ptr.as_mut() } {
                list.push(hwnd.0 as isize);
            }
        }
    }));
    BOOL(1)
}

fn current_name(elem: &IUIAutomationElement) -> String {
    // SAFETY: Reading `CurrentName` BSTR on valid UIA element.
    unsafe { elem.CurrentName() }.map_or_default(|b| b.to_string())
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

fn parse_doc_title(doc_name: &str) -> Option<(String, String)> {
    let (title, artists) = doc_name.rsplit_once(" \u{2022} ")?;
    let t = title.trim();
    let a = artists.trim();
    (!t.is_empty() && !a.is_empty()).then(|| (t.to_owned(), a.to_owned()))
}

fn contains_icase(hay: &str, needle: &str) -> bool {
    !needle.is_empty()
        && hay
            .to_ascii_lowercase()
            .contains(&needle.to_ascii_lowercase())
}

fn starts_with_icase(hay: &str, prefix: &str) -> bool {
    hay.len() >= prefix.len() && hay[..prefix.len()].eq_ignore_ascii_case(prefix)
}
