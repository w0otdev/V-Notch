//! Win32 browser-URL UIA seam for media snapshot pipelines.

/// Browser tab snapshot collected via UI Automation.
#[derive(Debug, Clone, Default)]
pub struct BrowserTabUrl {
    /// Extracted/normalized tab URL.
    pub url: String,
    /// Whether URL/title references Spotify.
    pub spotify: bool,
}

/// Browser chrome UIA snapshot.
#[derive(Debug, Clone, Default)]
pub struct BrowserChromeResult {
    /// Selected media or fallback URL.
    pub url: String,
    /// Address bar URL.
    pub address: String,
    /// Toolbar element count.
    pub toolbar_count: i32,
    /// Collected tab snapshots.
    pub tabs: Vec<BrowserTabUrl>,
    /// Whether address bar or any tab references Spotify.
    pub spotify: bool,
}

/// Scans a browser window for address bar URL and open tab URLs via UI Automation.
#[must_use]
pub fn scan_browser_chrome(hwnd: isize, firefox: bool) -> Option<BrowserChromeResult> {
    #[cfg(all(windows, not(miri)))]
    {
        win32_scan::scan_browser_chrome(hwnd, firefox)
    }
    #[cfg(not(all(windows, not(miri))))]
    {
        let _ = (hwnd, firefox);
        None
    }
}

#[cfg(all(windows, not(miri)))]
mod win32_scan {
    use std::ffi::c_void;

    use vnotch_core::media::platform::{
        is_address_bar_value, is_media_url, looks_like_url, normalize_url,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::System::Variant::{VARIANT, VT_BSTR};
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationCondition, IUIAutomationElement,
        TreeScope_Descendants, UIA_ControlTypePropertyId, UIA_EditControlTypeId,
        UIA_HelpTextPropertyId, UIA_LegacyIAccessibleValuePropertyId, UIA_NamePropertyId,
        UIA_PROPERTY_ID, UIA_TabItemControlTypeId, UIA_ToolBarControlTypeId,
        UIA_ValueValuePropertyId,
    };

    use super::{BrowserChromeResult, BrowserTabUrl};

    struct ComInit;
    impl Drop for ComInit {
        fn drop(&mut self) {
            // SAFETY: Paired with `CoInitializeEx` on the same thread.
            unsafe { CoUninitialize() };
        }
    }

    pub fn scan_browser_chrome(hwnd_val: isize, firefox: bool) -> Option<BrowserChromeResult> {
        if hwnd_val == 0 {
            return None;
        }
        // SAFETY: Initializing MTA COM for UI Automation inspection.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let _guard = hr.is_ok().then_some(ComInit);
        // SAFETY: Creating `CUIAutomation` in-proc server.
        let api: IUIAutomation =
            unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.ok()?;
        let hwnd = windows::Win32::Foundation::HWND(hwnd_val as *mut c_void);
        // SAFETY: Wrapping caller `HWND` in UIA element.
        let root: IUIAutomationElement = unsafe { api.ElementFromHandle(hwnd) }.ok()?;
        let cond = build_browser_cond(&api)?;
        // SAFETY: Bounded descendant scan for toolbar/edit/tab elements.
        let arr = unsafe { root.FindAll(TreeScope_Descendants, &cond) }.ok()?;
        // SAFETY: Reading element array length.
        let len = unsafe { arr.Length() }.unwrap_or(0);
        let mut out = BrowserChromeResult::default();
        for i in 0..len.min(512) {
            // SAFETY: `i < len`.
            if let Ok(elem) = unsafe { arr.GetElement(i) } {
                inspect_browser_elem(&elem, firefox, &mut out);
            }
        }
        Some(finish_chrome_result(out))
    }

    fn inspect_browser_elem(
        elem: &IUIAutomationElement,
        firefox: bool,
        out: &mut BrowserChromeResult,
    ) {
        // SAFETY: Valid COM element.
        let Ok(ctrl) = (unsafe { elem.CurrentControlType() }) else {
            return;
        };
        if ctrl == UIA_ToolBarControlTypeId {
            out.toolbar_count += 1;
        } else if ctrl == UIA_TabItemControlTypeId {
            out.tabs.push(inspect_tab_item(elem));
        } else if ctrl == UIA_EditControlTypeId && out.address.is_empty() {
            let mut val = prop_str(elem, UIA_ValueValuePropertyId);
            if val.is_empty() {
                val = prop_str(elem, UIA_LegacyIAccessibleValuePropertyId);
            }
            if (firefox && !val.trim().is_empty()) || (!firefox && is_address_bar_value(&val)) {
                out.address = normalize_url(&val);
            }
        }
    }

    fn inspect_tab_item(elem: &IUIAutomationElement) -> BrowserTabUrl {
        let name = prop_str(elem, UIA_NamePropertyId);
        let help = prop_str(elem, UIA_HelpTextPropertyId);
        let val = prop_str(elem, UIA_ValueValuePropertyId);
        let raw = [help.as_str(), name.as_str(), val.as_str()]
            .into_iter()
            .find(|s| looks_like_url(s))
            .unwrap_or("");
        let norm = if raw.is_empty() {
            String::new()
        } else {
            normalize_url(raw)
        };
        let spotify = norm.to_ascii_lowercase().contains("open.spotify.com")
            || name.to_ascii_lowercase().contains("spotify");
        BrowserTabUrl { url: norm, spotify }
    }

    fn build_browser_cond(api: &IUIAutomation) -> Option<IUIAutomationCondition> {
        // SAFETY: Valid COM UIA factory creating OR condition across 3 control types.
        unsafe {
            let c1 = api
                .CreatePropertyCondition(
                    UIA_ControlTypePropertyId,
                    &VARIANT::from(UIA_ToolBarControlTypeId.0),
                )
                .ok()?;
            let c2 = api
                .CreatePropertyCondition(
                    UIA_ControlTypePropertyId,
                    &VARIANT::from(UIA_TabItemControlTypeId.0),
                )
                .ok()?;
            let c3 = api
                .CreatePropertyCondition(
                    UIA_ControlTypePropertyId,
                    &VARIANT::from(UIA_EditControlTypeId.0),
                )
                .ok()?;
            let or1 = api.CreateOrCondition(&c1, &c2).ok()?;
            api.CreateOrCondition(&or1, &c3).ok()
        }
    }

    fn prop_str(elem: &IUIAutomationElement, id: UIA_PROPERTY_ID) -> String {
        // SAFETY: Valid UIA element property lookup.
        let Ok(val) = (unsafe { elem.GetCurrentPropertyValue(id) }) else {
            return String::new();
        };
        // SAFETY: `vt == VT_BSTR` guarantees active `bstrVal`.
        unsafe {
            if val.Anonymous.Anonymous.vt == VT_BSTR {
                val.Anonymous.Anonymous.Anonymous.bstrVal.to_string()
            } else {
                String::new()
            }
        }
    }

    fn finish_chrome_result(mut out: BrowserChromeResult) -> BrowserChromeResult {
        let mut spotify = out
            .address
            .to_ascii_lowercase()
            .contains("open.spotify.com");
        if !out.address.is_empty() && is_media_url(&out.address) {
            out.url = out.address.clone();
        }
        for tab in &out.tabs {
            spotify |= tab.spotify;
            if out.url.is_empty() && !tab.url.is_empty() && is_media_url(&tab.url) {
                out.url = tab.url.clone();
            }
        }
        if out.url.is_empty() {
            out.url = out.address.clone();
        }
        out.spotify = spotify;
        out
    }
}
