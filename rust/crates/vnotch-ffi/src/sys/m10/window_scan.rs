//! Win32 window-enumeration and browser-URL seams for `vn_pip_*` and `vn_wtscanner_*`.

use vnotch_core::foundation::catalog_match::normalize_for_loose_match;
use vnotch_core::media::platform::{
    extract_title_from_window, parse_soundcloud_title, parse_youtube_window_title,
};

/// Visible window entry collected by `collect_visible_windows`.
#[derive(Debug, Clone)]
pub struct CollectedVisibleWindow {
    /// Window handle (`HWND` as `i64`).
    pub hwnd: i64,
    /// Owning process ID.
    pub pid: u32,
    /// Lowercased UTF-16 title (`<= 255` code units).
    pub title: String,
    /// Whether `matches_platform_title(&title)` holds.
    pub matches_platform: bool,
}

/// Media window-title match (`WindowTitleMediaScan`).
#[derive(Debug, Clone, Default)]
pub struct MediaTitleMatch {
    /// Platform ID (`2 = YouTube`, `3 = SoundCloud`, `0 = none`).
    pub platform: i32,
    /// Extracted window caption.
    pub extracted: String,
    /// Parsed track title.
    pub track: String,
    /// Parsed artist name.
    pub artist: String,
}

/// Browser tab snapshot collected via UI Automation (`vn_wtscanner_scan_browser`).
#[derive(Debug, Clone, Default)]
pub struct BrowserTabUrl {
    /// Extracted/normalized tab URL.
    pub url: String,
    /// Whether URL/title references Spotify.
    pub spotify: bool,
}

/// Browser chrome UIA snapshot (`vn_wtscanner_scan_browser`).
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

/// Parses a single caption candidate into `(platform, extracted, track, artist)`.
#[must_use]
pub fn parse_media_window_title(title: &str, recovery: bool) -> Option<MediaTitleMatch> {
    let lower = title.to_ascii_lowercase();
    for (platform_id, name, bad_prefix) in [
        (2i32, "YouTube", "youtube -"),
        (3i32, "SoundCloud", "soundcloud -"),
    ] {
        if recovery && platform_id == 3 {
            continue;
        }
        let needle = name.to_ascii_lowercase();
        if !lower.contains(&needle) || lower == needle || lower.starts_with(bad_prefix) {
            continue;
        }
        let extracted = extract_title_from_window(title, name);
        if extracted.trim().is_empty() {
            continue;
        }
        if platform_id == 3 {
            let (artist, track) = parse_soundcloud_title(&extracted);
            return Some(MediaTitleMatch {
                platform: 3,
                extracted,
                track,
                artist,
            });
        }
        if let Some(found) = finish_youtube_match(extracted, recovery) {
            return Some(found);
        }
    }
    None
}

fn finish_youtube_match(extracted: String, recovery: bool) -> Option<MediaTitleMatch> {
    if !recovery {
        return Some(MediaTitleMatch {
            platform: 2,
            track: extracted.clone(),
            extracted,
            artist: "YouTube".to_owned(),
        });
    }
    let (track, artist) = parse_youtube_window_title(&extracted);
    let trimmed = track.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("YouTube") {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("- youtube") {
        return None;
    }
    Some(MediaTitleMatch {
        platform: 2,
        extracted,
        track,
        artist,
    })
}

/// Searches visible `PiP` windows matching `target_proc` / `current_track`.
#[must_use]
pub fn find_pip_window(target_proc: &str, current_track: &str) -> Option<(isize, String)> {
    #[cfg(all(windows, not(miri)))]
    {
        win32_scan::find_pip_window(target_proc, current_track)
    }
    #[cfg(not(all(windows, not(miri))))]
    {
        let _ = (target_proc, current_track);
        None
    }
}

/// Collects visible non-excluded windows for `vn_wtscanner_collect_visible_windows`.
#[must_use]
pub fn collect_visible_windows(
    exclude_pid: u32,
    only_platform_titles: bool,
) -> Vec<CollectedVisibleWindow> {
    #[cfg(all(windows, not(miri)))]
    {
        win32_scan::collect_visible_windows(exclude_pid, only_platform_titles)
    }
    #[cfg(not(all(windows, not(miri))))]
    {
        let _ = (exclude_pid, only_platform_titles);
        Vec::new()
    }
}

/// Checks whether any visible foreign window carries a matching `YouTube` track title.
#[must_use]
pub fn has_youtube_title(track: &str, excluded_pid: u32) -> bool {
    let norm_track = normalize_for_loose_match(track);
    if norm_track.is_empty() {
        return false;
    }
    #[cfg(all(windows, not(miri)))]
    {
        win32_scan::has_youtube_title(&norm_track, excluded_pid)
    }
    #[cfg(not(all(windows, not(miri))))]
    {
        let _ = excluded_pid;
        false
    }
}

/// Scans visible non-excluded windows for a `YouTube`/`SoundCloud` media caption.
#[must_use]
pub fn scan_visible_media_title(excluded_pid: u32, recovery: bool) -> Option<MediaTitleMatch> {
    #[cfg(all(windows, not(miri)))]
    {
        win32_scan::scan_visible_media_title(excluded_pid, recovery)
    }
    #[cfg(not(all(windows, not(miri))))]
    {
        let _ = (excluded_pid, recovery);
        None
    }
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

    use vnotch_core::foundation::catalog_match::normalize_for_loose_match;
    use vnotch_core::media::platform::{
        is_address_bar_value, is_known_browser_process, is_media_url, is_pip_title, looks_like_url,
        matches_platform_title, normalize_url,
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
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, WS_EX_TOPMOST,
    };
    use windows_sys::core::BOOL;

    use super::{
        BrowserChromeResult, BrowserTabUrl, CollectedVisibleWindow, MediaTitleMatch,
        parse_media_window_title,
    };
    use crate::sys::m10::uia_winevent::win32_sta::read_process_stem_pub;

    struct PipSearchCtx {
        target_lower: String,
        track_lower: String,
        found: Option<(isize, String)>,
    }

    struct CollectCtx {
        exclude_pid: u32,
        only_platform_titles: bool,
        out: Vec<CollectedVisibleWindow>,
    }

    struct YoutubeSearchCtx<'a> {
        excluded_pid: u32,
        norm_track: &'a str,
        found: bool,
    }

    struct MediaTitleCtx {
        excluded_pid: u32,
        recovery: bool,
        found: Option<MediaTitleMatch>,
    }

    struct ComInit;
    impl Drop for ComInit {
        fn drop(&mut self) {
            // SAFETY: Paired with `CoInitializeEx` on the same thread.
            unsafe { CoUninitialize() };
        }
    }

    fn read_title(hwnd: HWND, max_buf: usize) -> Option<String> {
        // SAFETY: `hwnd` is an active window handle; `buf` is owned for `max_buf`.
        unsafe {
            if GetWindowTextLengthW(hwnd) <= 0 {
                return None;
            }
            let mut buf = vec![0u16; max_buf];
            let max_i32 = i32::try_from(max_buf).unwrap_or(512);
            let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), max_i32);
            if copied <= 0 || copied >= max_i32 - 1 {
                return None;
            }
            let len = usize::try_from(copied).unwrap_or(0);
            Some(String::from_utf16_lossy(&buf[..len]))
        }
    }

    unsafe extern "system" fn pip_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` points to stack-pinned `PipSearchCtx` during synchronous `EnumWindows`.
        let ctx = unsafe { &mut *(lparam as *mut PipSearchCtx) };
        if let Some(res) = check_pip_hwnd(hwnd, &ctx.target_lower, &ctx.track_lower) {
            ctx.found = Some(res);
            return 0;
        }
        1
    }

    pub fn find_pip_window(target_proc: &str, current_track: &str) -> Option<(isize, String)> {
        let mut ctx = PipSearchCtx {
            target_lower: target_proc.to_lowercase(),
            track_lower: current_track.trim().to_lowercase(),
            found: None,
        };
        // SAFETY: Synchronous `EnumWindows` with valid stack `PipSearchCtx`.
        unsafe { EnumWindows(Some(pip_cb), (&raw mut ctx).cast::<c_void>() as LPARAM) };
        ctx.found
    }

    fn check_pip_hwnd(
        hwnd: HWND,
        target_lower: &str,
        track_lower: &str,
    ) -> Option<(isize, String)> {
        // SAFETY: Querying visible/topmost/PID properties of enumerated `hwnd`.
        unsafe {
            if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
                return None;
            }
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE).cast_unsigned();
            if (ex_style & WS_EX_TOPMOST) == 0 {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &raw mut pid);
            let proc_name = (pid != 0).then(|| read_process_stem_pub(pid))?;
            if proc_name.is_empty() {
                return None;
            }
            let proc_match = !target_lower.is_empty()
                && (proc_name == target_lower || target_lower.contains(&proc_name));
            if !proc_match && !is_known_browser_process(&proc_name) {
                return None;
            }
            let title = read_title(hwnd, 512)?;
            if is_pip_title(&title)
                || (!track_lower.is_empty() && title.to_lowercase().contains(track_lower))
            {
                return Some((hwnd as isize, title));
            }
            None
        }
    }

    unsafe extern "system" fn collect_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` points to stack-pinned `CollectCtx` during synchronous `EnumWindows`.
        let ctx = unsafe { &mut *(lparam as *mut CollectCtx) };
        // SAFETY: Synchronous `EnumWindows` reading visible title on non-excluded PID.
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &raw mut pid);
            if pid == 0 || (ctx.exclude_pid != 0 && pid == ctx.exclude_pid) {
                return 1;
            }
            if let Some(title) = read_title(hwnd, 512) {
                let is_plat = matches_platform_title(&title);
                if !ctx.only_platform_titles || is_plat {
                    ctx.out.push(CollectedVisibleWindow {
                        hwnd: (hwnd as isize) as i64,
                        pid,
                        title,
                        matches_platform: is_plat,
                    });
                }
            }
        }
        1
    }

    pub fn collect_visible_windows(
        exclude_pid: u32,
        only_platform_titles: bool,
    ) -> Vec<CollectedVisibleWindow> {
        let mut ctx = CollectCtx {
            exclude_pid,
            only_platform_titles,
            out: Vec::new(),
        };
        // SAFETY: Synchronous `EnumWindows` with valid stack `CollectCtx`.
        unsafe { EnumWindows(Some(collect_cb), (&raw mut ctx).cast::<c_void>() as LPARAM) };
        ctx.out
    }

    unsafe extern "system" fn youtube_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` points to stack-pinned `YoutubeSearchCtx` during `EnumWindows`.
        let ctx = unsafe { &mut *(lparam as *mut YoutubeSearchCtx<'_>) };
        // SAFETY: Synchronous `EnumWindows` checking YouTube caption match.
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &raw mut pid);
            if pid == 0 || pid == ctx.excluded_pid {
                return 1;
            }
            if let Some(title) = read_title(hwnd, 4096)
                && title.to_ascii_lowercase().contains("youtube")
                && normalize_for_loose_match(&title).contains(ctx.norm_track)
            {
                ctx.found = true;
                return 0;
            }
        }
        1
    }

    pub fn has_youtube_title(norm_track: &str, excluded_pid: u32) -> bool {
        let mut ctx = YoutubeSearchCtx {
            excluded_pid,
            norm_track,
            found: false,
        };
        // SAFETY: Synchronous `EnumWindows` with valid stack `YoutubeSearchCtx`.
        unsafe { EnumWindows(Some(youtube_cb), (&raw mut ctx).cast::<c_void>() as LPARAM) };
        ctx.found
    }

    unsafe extern "system" fn media_title_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` points to stack-pinned `MediaTitleCtx` during `EnumWindows`.
        let ctx = unsafe { &mut *(lparam as *mut MediaTitleCtx) };
        // SAFETY: Synchronous `EnumWindows` parsing foreign media window captions.
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &raw mut pid);
            if pid == 0 || pid == ctx.excluded_pid {
                return 1;
            }
            if let Some(title) = read_title(hwnd, 4096)
                && let Some(m) = parse_media_window_title(&title, ctx.recovery)
            {
                ctx.found = Some(m);
                return 0;
            }
        }
        1
    }

    pub fn scan_visible_media_title(excluded_pid: u32, recovery: bool) -> Option<MediaTitleMatch> {
        let mut ctx = MediaTitleCtx {
            excluded_pid,
            recovery,
            found: None,
        };
        // SAFETY: Synchronous `EnumWindows` with valid stack `MediaTitleCtx`.
        unsafe {
            EnumWindows(
                Some(media_title_cb),
                (&raw mut ctx).cast::<c_void>() as LPARAM,
            )
        };
        ctx.found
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
