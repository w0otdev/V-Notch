//! Win32 browser-URL UIA seam for media snapshot pipelines.

use vnotch_core::media::heuristics::{is_track_compatible_with_window_title, media_tab_match_rank};
use vnotch_core::media::platform::{
    MediaPlatform, WindowTitleDetectInput, detect_from_window_title, extract_title_from_window,
};
use vnotch_core::media::session::extract_process_name_candidates;
use vnotch_core::media::youtube::{extract_youtube_video_id_with_mode, is_youtube_music_url};

pub(super) fn matches_source_process(source: &str, process: &str) -> bool {
    !process.is_empty()
        && extract_process_name_candidates(source)
            .split(';')
            .any(|name| name.trim().eq_ignore_ascii_case(process))
}

pub(super) fn youtube_url_id(url: &str) -> Option<String> {
    extract_youtube_video_id_with_mode(url, 3)
}

pub(super) fn youtube_video_link(url: &str) -> Option<(String, bool)> {
    youtube_url_id(url).map(|id| (id, is_youtube_music_url(url)))
}

pub(super) fn youtube_link_for(platform: MediaPlatform, url: &str) -> Option<(String, bool)> {
    youtube_video_link(url).filter(|(_, music)| match platform {
        MediaPlatform::YouTubeMusic => *music,
        MediaPlatform::YouTube => !music,
        MediaPlatform::Browser | MediaPlatform::Unknown => true,
        _ => false,
    })
}

#[cfg(any(test, all(windows, not(miri))))]
pub(super) fn caption_matches_platform(platform: MediaPlatform, caption: &str) -> bool {
    if matches!(platform, MediaPlatform::Browser | MediaPlatform::Unknown) {
        return true;
    }
    let detected = detect_from_window_title(&WindowTitleDetectInput {
        win_title: caption,
        track_lower: "",
        track_norm: "",
        has_track: false,
        cur_track: "",
    });
    detected.is_none_or(|(candidate, _)| candidate == platform)
}

pub(super) fn caption_rank(track: &str, artist: &str, caption: &str) -> u8 {
    let rank = media_tab_match_rank((track, artist), caption, "", false);
    if rank > 0 {
        return rank + 1;
    }
    // The web player adds localized guest credits after the actual SMTC title.
    let title = extract_title_from_window(caption, "");
    if !track.trim().is_empty()
        && title.strip_prefix(track.trim()).is_some_and(|suffix| {
            let suffix = suffix.to_lowercase();
            [" (feat.", " (ft.", " (with ", " (cùng với "]
                .iter()
                .any(|prefix| suffix.starts_with(*prefix))
        })
    {
        return 1;
    }
    0
}

pub(super) fn find_youtube_link(
    windows: &[super::VisibleWindowInfo],
    track: &str,
    artist: &str,
    platform: MediaPlatform,
) -> Option<(String, bool)> {
    find_browser_url(windows, track, Some(artist), |url| {
        youtube_link_for(platform, url)
    })
}

pub(super) fn find_browser_url<T: PartialEq>(
    windows: &[super::VisibleWindowInfo],
    track: &str,
    artist: Option<&str>,
    extract: impl Fn(&str) -> Option<T> + Copy,
) -> Option<T> {
    let matches = windows
        .iter()
        .filter(|w| vnotch_core::media::platform::is_known_browser_process(&w.process_name))
        .filter_map(|w| {
            let firefox = w.process_name.eq_ignore_ascii_case("firefox");
            scan_browser_chrome(w.hwnd, firefox).map(|chrome| (w, chrome))
        })
        .flat_map(|(window, chrome)| chrome.matching_urls(track, &window.title, artist, extract));
    unique_url(matches)
}

fn unique_url<T: PartialEq>(mut matches: impl Iterator<Item = T>) -> Option<T> {
    let candidate = matches.next()?;
    matches.all(|other| other == candidate).then_some(candidate)
}

/// Browser tab snapshot collected via UI Automation.
#[derive(Debug, Clone, Default)]
pub struct BrowserTabUrl {
    /// Extracted/normalized tab URL.
    pub url: String,
    /// UI Automation name paired with this tab's URL.
    pub title: String,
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

impl BrowserChromeResult {
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep URL extraction independent of matching inputs"
    )]
    fn matching_urls<T>(
        self,
        track: &str,
        window_title: &str,
        artist: Option<&str>,
        extract: impl Fn(&str) -> Option<T> + Copy,
    ) -> impl Iterator<Item = T> {
        // The address belongs to the selected tab. Other tabs need their own title match.
        let matches = move |caption: &str| match artist {
            Some(artist) => caption_rank(track, artist, caption) > 0,
            None => is_track_compatible_with_window_title(track, caption),
        };
        let address = matches(window_title)
            .then(|| extract(&self.address))
            .flatten();
        self.tabs
            .into_iter()
            .filter(move |tab| matches(&tab.title))
            .filter_map(move |tab| extract(&tab.url))
            .chain(address)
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
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::ffi::c_void;

    use vnotch_core::media::platform::{
        is_address_bar_value, is_media_url, looks_like_url, normalize_url,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::System::Variant::VT_BSTR;
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationCondition, IUIAutomationElement,
        TreeScope_Children, UIA_DocumentControlTypeId, UIA_EditControlTypeId,
        UIA_HelpTextPropertyId, UIA_LegacyIAccessibleValuePropertyId, UIA_NamePropertyId,
        UIA_PROPERTY_ID, UIA_TabItemControlTypeId, UIA_ToolBarControlTypeId,
        UIA_ValueValuePropertyId,
    };

    use super::{BrowserChromeResult, BrowserTabUrl};

    const MAX_CHROME_DEPTH: usize = 6;
    const MAX_CHROME_VISITED: usize = 256;

    struct ThreadUia {
        _com: Option<ComInit>,
        api: IUIAutomation,
        true_cond: IUIAutomationCondition,
    }

    struct ComInit;
    impl Drop for ComInit {
        fn drop(&mut self) {
            // SAFETY: Paired with `CoInitializeEx` on the same thread.
            unsafe { CoUninitialize() };
        }
    }

    thread_local! {
        static THREAD_UIA: RefCell<Option<ThreadUia>> = const { RefCell::new(None) };
    }

    fn init_thread_uia() -> Option<ThreadUia> {
        // SAFETY: Initializing COM on this thread if not already initialized.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let com = hr.is_ok().then_some(ComInit);
        // SAFETY: Creating in-proc `CUIAutomation` instance and universal child condition.
        unsafe {
            let api: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let true_cond = api.CreateTrueCondition().ok()?;
            Some(ThreadUia {
                _com: com,
                api,
                true_cond,
            })
        }
    }

    pub fn scan_browser_chrome(hwnd_val: isize, firefox: bool) -> Option<BrowserChromeResult> {
        if hwnd_val == 0 {
            return None;
        }
        THREAD_UIA.with(|slot| {
            let mut borrow = slot.borrow_mut();
            if borrow.is_none() {
                *borrow = init_thread_uia();
            }
            let uia = borrow.as_ref()?;
            let hwnd = windows::Win32::Foundation::HWND(hwnd_val as *mut c_void);
            // SAFETY: Wrapping caller `HWND` in UIA root element.
            let root: IUIAutomationElement = unsafe { uia.api.ElementFromHandle(hwnd) }.ok()?;
            let out = bfs_browser_chrome(root, &uia.true_cond, firefox);
            Some(finish_chrome_result(out))
        })
    }

    fn bfs_browser_chrome(
        root: IUIAutomationElement,
        cond: &IUIAutomationCondition,
        firefox: bool,
    ) -> BrowserChromeResult {
        let mut out = BrowserChromeResult::default();
        let mut queue = VecDeque::with_capacity(64);
        queue.push_back((root, 0usize));
        let mut visited = 0usize;
        while let Some((parent, depth)) = queue.pop_front() {
            if depth >= MAX_CHROME_DEPTH || visited >= MAX_CHROME_VISITED {
                continue;
            }
            step_browser_children(
                &parent,
                cond,
                (depth, firefox, &mut visited),
                &mut (&mut queue, &mut out),
            );
        }
        out
    }

    fn step_browser_children(
        parent: &IUIAutomationElement,
        cond: &IUIAutomationCondition,
        (depth, firefox, visited): (usize, bool, &mut usize),
        (queue, out): &mut (
            &mut VecDeque<(IUIAutomationElement, usize)>,
            &mut BrowserChromeResult,
        ),
    ) {
        // SAFETY: Shallow `TreeScope_Children` query avoids materializing web-page DOM subtrees.
        let Ok(children) = (unsafe { parent.FindAll(TreeScope_Children, cond) }) else {
            return;
        };
        // SAFETY: Reading valid COM element array length.
        let len = unsafe { children.Length() }.unwrap_or(0);
        for i in 0..len {
            if *visited >= MAX_CHROME_VISITED {
                break;
            }
            *visited += 1;
            // SAFETY: `i < len` on valid COM array.
            let Ok(child) = (unsafe { children.GetElement(i) }) else {
                continue;
            };
            // SAFETY: Querying control type on valid COM element.
            let Ok(ctrl) = (unsafe { child.CurrentControlType() }) else {
                continue;
            };
            if ctrl == UIA_DocumentControlTypeId {
                continue;
            }
            inspect_browser_ctrl(&child, ctrl, firefox, out);
            queue.push_back((child, depth + 1));
        }
    }

    fn inspect_browser_ctrl(
        elem: &IUIAutomationElement,
        ctrl: windows::Win32::UI::Accessibility::UIA_CONTROLTYPE_ID,
        firefox: bool,
        out: &mut BrowserChromeResult,
    ) {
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
        BrowserTabUrl {
            url: norm,
            title: name,
            spotify,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_source_executable_without_its_extension() {
        assert!(matches_source_process("chrome.exe", "chrome"));
        assert!(!matches_source_process("msedge.exe", "chrome"));
    }

    #[test]
    fn tab_actions_reject_same_title_on_other_youtube_player() {
        assert!(!caption_matches_platform(
            MediaPlatform::YouTubeMusic,
            "Song - YouTube"
        ));
        assert!(!caption_matches_platform(
            MediaPlatform::YouTube,
            "Song | YouTube Music"
        ));
        assert!(caption_matches_platform(
            MediaPlatform::YouTubeMusic,
            "Song | YouTube Music"
        ));
        assert!(caption_matches_platform(
            MediaPlatform::YouTubeMusic,
            "Song"
        ));
    }

    #[test]
    fn youtube_links_must_match_the_selected_platform() {
        let music = "https://music.youtube.com/watch?v=bbbbbbbbbbb";
        let video = "https://www.youtube.com/watch?v=aaaaaaaaaaa";
        assert!(youtube_link_for(MediaPlatform::YouTube, music).is_none());
        assert!(youtube_link_for(MediaPlatform::YouTubeMusic, video).is_none());
        assert_eq!(
            youtube_link_for(MediaPlatform::YouTubeMusic, music),
            youtube_video_link(music)
        );
    }

    #[test]
    fn matching_tab_preserves_the_youtube_music_host() {
        let result = BrowserChromeResult {
            address: "https://www.youtube.com/watch?v=aaaaaaaaaaa".into(),
            tabs: vec![BrowserTabUrl {
                title: "Wanted | YouTube Music".into(),
                url: "https://music.youtube.com/watch?v=bbbbbbbbbbb".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(
            unique_url(result.matching_urls("Wanted", "Other", Some(""), youtube_video_link)),
            Some(("bbbbbbbbbbb".into(), true))
        );
        assert!(
            youtube_video_link("https://music.youtube.com.example/watch?v=aaaaaaaaaaa").is_none()
        );
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "Compare tabs from one browser fixture"
    )]
    fn only_matching_tab_titles_can_supply_urls() {
        let result = BrowserChromeResult {
            address: "https://youtu.be/aaaaaaaaaaa".into(),
            url: "https://youtu.be/aaaaaaaaaaa".into(),
            tabs: vec![
                BrowserTabUrl {
                    title: "Other".into(),
                    url: "https://youtu.be/aaaaaaaaaaa".into(),
                    ..Default::default()
                },
                BrowserTabUrl {
                    title: "Wanted".into(),
                    url: "https://youtu.be/bbbbbbbbbbb".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            unique_url(
                result
                    .clone()
                    .matching_urls("Wanted", "Other", Some(""), youtube_url_id)
            )
            .as_deref(),
            Some("bbbbbbbbbbb")
        );
        assert!(
            unique_url(
                result
                    .clone()
                    .matching_urls("Absent", "Other", Some(""), youtube_url_id)
            )
            .is_none()
        );
        assert!(
            unique_url(result.matching_urls("Wanted", "Wanted", Some(""), youtube_url_id))
                .is_none()
        );
    }
}
