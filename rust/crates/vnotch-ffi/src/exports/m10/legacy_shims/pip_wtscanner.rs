//! Frozen ABI 2.1 compatibility shims for `vn_pip_*` and `vn_wtscanner_*`.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 compatibility shims matching C# [LibraryImport] signatures"
)]

use vnotch_core::media::platform::{
    is_browser_app, is_known_browser_process, is_media_url, is_pip_title, matches_platform_title,
};

use super::super::pods::{ensure_out_ptr, write_out};
use super::lyrics::{read_u16_slice, write_u16_buf};
use crate::abi::{VnStatus, ffi_guard};
use crate::sys::m10::window_scan::{
    BrowserChromeResult, MediaTitleMatch, collect_visible_windows, find_pip_window,
    has_youtube_title, parse_media_window_title, scan_browser_chrome, scan_visible_media_title,
};

/// Packed ABI 2.1 visible window descriptor matching C# `VnVisibleWindowEntry` (`529` bytes).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct VnVisibleWindowEntryLegacy {
    /// Window handle (`HWND` as `i64`).
    pub hwnd: i64,
    /// Owning process ID.
    pub process_id: u32,
    /// Clamped UTF-16 title length (`0..=255`).
    pub title_len: i32,
    /// Non-zero when title matches a supported platform/PiP caption.
    pub matches_platform_title: u8,
    /// Fixed UTF-16 NUL-terminated caption buffer.
    pub title: [u16; 256],
}
const _: () = assert!(core::mem::size_of::<VnVisibleWindowEntryLegacy>() == 529);

/// Packed ABI 2.1 browser tab descriptor matching C# `NativeBrowserTab` (`9` bytes).
#[repr(C, packed)]
#[derive(Clone, Copy, Default)]
pub struct VnBrowserTabSnapshotLegacy {
    /// UTF-16 offset into shared text arena.
    pub url_offset: i32,
    /// UTF-16 length inside shared text arena.
    pub url_length: i32,
    /// Non-zero when tab references Spotify.
    pub spotify: u8,
}
const _: () = assert!(core::mem::size_of::<VnBrowserTabSnapshotLegacy>() == 9);

/// Packed ABI 2.1 browser chrome snapshot matching C# `NativeBrowserChrome` (`25` bytes).
#[repr(C, packed)]
#[derive(Clone, Copy, Default)]
pub struct VnBrowserChromeSnapshotLegacy {
    /// Selected media/fallback URL offset.
    pub url_offset: i32,
    /// Selected media/fallback URL length.
    pub url_length: i32,
    /// Address bar URL offset.
    pub address_offset: i32,
    /// Address bar URL length.
    pub address_length: i32,
    /// Detected UIA toolbar count.
    pub toolbar_count: i32,
    /// Detected UIA tab count.
    pub tab_count: i32,
    /// Non-zero when Spotify is referenced.
    pub spotify: u8,
}
const _: () = assert!(core::mem::size_of::<VnBrowserChromeSnapshotLegacy>() == 25);

/// Legacy ABI 2.1 `vn_pip_is_pip_title`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_pip_is_pip_title(
    title_ptr: *const u16,
    title_len: i32,
    out_is_pip: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_is_pip)?;
        if title_ptr.is_null() || title_len <= 0 {
            return write_out(out_is_pip, 0u8);
        }
        let s = read_u16_slice(title_ptr, title_len)?;
        write_out(out_is_pip, u8::from(is_pip_title(&s)))
    })
}

/// Legacy ABI 2.1 `vn_pip_is_known_browser_process`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_pip_is_known_browser_process(
    proc_ptr: *const u16,
    proc_len: i32,
    out_is_browser: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_is_browser)?;
        if proc_ptr.is_null() || proc_len <= 0 {
            return write_out(out_is_browser, 0u8);
        }
        let s = read_u16_slice(proc_ptr, proc_len)?;
        write_out(out_is_browser, u8::from(is_known_browser_process(&s)))
    })
}

/// Legacy ABI 2.1 `vn_pip_try_find_pip_window`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_pip_try_find_pip_window(
    target_proc_ptr: *const u16,
    target_proc_len: i32,
    current_track_ptr: *const u16,
    current_track_len: i32,
    out_hwnd: *mut isize,
    title_buf: *mut u16,
    title_cap: i32,
    out_title_len: *mut i32,
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_hwnd)?;
        ensure_out_ptr(out_title_len)?;
        ensure_out_ptr(out_found)?;
        write_out(out_hwnd, 0isize)?;
        write_out(out_title_len, 0i32)?;
        write_out(out_found, 0u8)?;
        let proc_s = read_opt_u16(target_proc_ptr, target_proc_len)?;
        let track_s = read_opt_u16(current_track_ptr, current_track_len)?;
        let Some((hwnd, title)) = find_pip_window(&proc_s, &track_s) else {
            return Ok(());
        };
        write_out(out_hwnd, hwnd)?;
        write_out(out_found, 1u8)?;
        write_u16_buf(&title, title_buf, title_cap, out_title_len)
    })
}

/// Legacy ABI 2.1 `vn_wtscanner_matches_platform_title`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_wtscanner_matches_platform_title(
    title_ptr: *const u16,
    title_len: i32,
    out_matches: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_matches)?;
        let s = read_opt_u16(title_ptr, title_len)?;
        write_out(out_matches, u8::from(matches_platform_title(&s)))
    })
}

/// Legacy ABI 2.1 `vn_wtscanner_is_browser_process`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_wtscanner_is_browser_process(
    proc_ptr: *const u16,
    proc_len: i32,
    out_is_browser: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_is_browser)?;
        let s = read_opt_u16(proc_ptr, proc_len)?;
        write_out(out_is_browser, u8::from(is_browser_app(&s)))
    })
}

/// Legacy ABI 2.1 `vn_wtscanner_is_media_url`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_wtscanner_is_media_url(
    url_ptr: *const u16,
    url_len: i32,
    out_is_media: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_is_media)?;
        let s = read_opt_u16(url_ptr, url_len)?;
        write_out(out_is_media, u8::from(is_media_url(&s)))
    })
}

/// Legacy ABI 2.1 `vn_wtscanner_collect_visible_windows`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_wtscanner_collect_visible_windows(
    exclude_pid: u32,
    only_platform_titles: u8,
    out_entries: *mut VnVisibleWindowEntryLegacy,
    entries_cap: i32,
    out_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_count)?;
        write_out(out_count, 0i32)?;
        if entries_cap < 0 || (entries_cap > 0 && out_entries.is_null()) {
            return Err(VnStatus::InvalidArg);
        }
        let entries = collect_visible_windows(exclude_pid, only_platform_titles != 0);
        let total = i32::try_from(entries.len()).map_err(|_| VnStatus::LimitExceeded)?;
        write_out(out_count, total)?;
        let cap_usize = usize::try_from(entries_cap).unwrap_or(0);
        for (idx, item) in entries.iter().take(cap_usize).enumerate() {
            let packed = pack_visible_window(item);
            // SAFETY: `idx < entries_cap` and `out_entries` was validated non-null.
            unsafe { out_entries.add(idx).write_unaligned(packed) };
        }
        if total > entries_cap {
            return Err(VnStatus::BufferTooSmall);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_wtscanner_has_youtube_title`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_wtscanner_has_youtube_title(
    track_ptr: *const u16,
    length: i32,
    excluded_pid: u32,
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_found)?;
        if track_ptr.is_null() || length < 0 {
            return Err(VnStatus::InvalidArg);
        }
        write_out(out_found, 0u8)?;
        let track = read_u16_slice(track_ptr, length)?;
        write_out(out_found, u8::from(has_youtube_title(&track, excluded_pid)))
    })
}

/// Legacy ABI 2.1 `vn_wtscanner_media_title`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_wtscanner_media_title(
    title_ptr: *const u16,
    length: i32,
    excluded_pid: u32,
    recovery: u8,
    output: *mut u16,
    capacity: i32,
    out_platform: *mut i32,
    out_extracted_len: *mut i32,
    out_track_len: *mut i32,
    out_artist_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        validate_media_title_args(
            (title_ptr, length, output, capacity),
            (
                out_platform,
                out_extracted_len,
                out_track_len,
                out_artist_len,
            ),
        )?;
        let matched = if title_ptr.is_null() {
            scan_visible_media_title(excluded_pid, recovery != 0)
        } else {
            let s = read_u16_slice(title_ptr, length)?;
            parse_media_window_title(&s, recovery != 0)
        };
        let Some(m) = matched else {
            return Ok(());
        };
        write_media_title_match(
            &m,
            output,
            capacity,
            (
                out_platform,
                out_extracted_len,
                out_track_len,
                out_artist_len,
            ),
        )
    })
}

/// Legacy ABI 2.1 `vn_wtscanner_scan_browser`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_wtscanner_scan_browser(
    hwnd: isize,
    firefox: u8,
    out_result: *mut VnBrowserChromeSnapshotLegacy,
    out_tabs: *mut VnBrowserTabSnapshotLegacy,
    tab_capacity: i32,
    text: *mut u16,
    capacity: i32,
    required: *mut i32,
) -> i32 {
    ffi_guard(|| {
        validate_scan_browser_args(out_result, out_tabs, tab_capacity, text, capacity, required)?;
        let Some(chrome) = scan_browser_chrome(hwnd, firefox != 0) else {
            return Err(VnStatus::Fail);
        };
        write_chrome_snapshot(
            &chrome,
            (out_result, out_tabs, tab_capacity),
            (text, capacity, required),
        )
    })
}

fn read_opt_u16(ptr: *const u16, len: i32) -> Result<String, VnStatus> {
    if ptr.is_null() || len <= 0 {
        return Ok(String::new());
    }
    read_u16_slice(ptr, len)
}

fn pack_visible_window(
    item: &crate::sys::m10::window_scan::CollectedVisibleWindow,
) -> VnVisibleWindowEntryLegacy {
    let mut title = [0u16; 256];
    let mut n = 0usize;
    for unit in item.title.encode_utf16() {
        if n == 255 {
            break;
        }
        title[n] = unit;
        n += 1;
    }
    VnVisibleWindowEntryLegacy {
        hwnd: item.hwnd,
        process_id: item.pid,
        title_len: i32::try_from(n).unwrap_or(255),
        matches_platform_title: u8::from(item.matches_platform),
        title,
    }
}

fn validate_media_title_args(
    in_out: (*const u16, i32, *mut u16, i32),
    outs: (*mut i32, *mut i32, *mut i32, *mut i32),
) -> Result<(), VnStatus> {
    let (title_ptr, length, output, capacity) = in_out;
    let (out_platform, out_extracted_len, out_track_len, out_artist_len) = outs;
    if length < 0 || (title_ptr.is_null() && length > 0) || output.is_null() || capacity < 0 {
        return Err(VnStatus::InvalidArg);
    }
    write_out(out_platform, 0)?;
    write_out(out_extracted_len, 0)?;
    write_out(out_track_len, 0)?;
    write_out(out_artist_len, 0)
}

fn write_media_title_match(
    m: &MediaTitleMatch,
    output: *mut u16,
    capacity: i32,
    outs: (*mut i32, *mut i32, *mut i32, *mut i32),
) -> Result<(), VnStatus> {
    let (out_platform, out_extracted_len, out_track_len, out_artist_len) = outs;
    let ext: Vec<u16> = m.extracted.encode_utf16().collect();
    let trk: Vec<u16> = m.track.encode_utf16().collect();
    let art: Vec<u16> = m.artist.encode_utf16().collect();
    let total = ext.len() + trk.len() + art.len();
    if usize::try_from(capacity).unwrap_or(0) < total {
        return Err(VnStatus::BufferTooSmall);
    }
    // SAFETY: Caller verified `output` has `capacity >= total` code units.
    unsafe {
        std::ptr::copy_nonoverlapping(ext.as_ptr(), output, ext.len());
        std::ptr::copy_nonoverlapping(trk.as_ptr(), output.add(ext.len()), trk.len());
        std::ptr::copy_nonoverlapping(art.as_ptr(), output.add(ext.len() + trk.len()), art.len());
    }
    write_out(out_platform, m.platform)?;
    write_out(out_extracted_len, i32::try_from(ext.len()).unwrap_or(0))?;
    write_out(out_track_len, i32::try_from(trk.len()).unwrap_or(0))?;
    write_out(out_artist_len, i32::try_from(art.len()).unwrap_or(0))
}

fn validate_scan_browser_args(
    out_result: *mut VnBrowserChromeSnapshotLegacy,
    out_tabs: *mut VnBrowserTabSnapshotLegacy,
    tab_capacity: i32,
    text: *mut u16,
    capacity: i32,
    required: *mut i32,
) -> Result<(), VnStatus> {
    if out_result.is_null()
        || required.is_null()
        || tab_capacity < 0
        || capacity < 0
        || (tab_capacity > 0 && out_tabs.is_null())
        || (capacity > 0 && text.is_null())
    {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Non-null caller pointers validated above.
    unsafe { out_result.write_unaligned(VnBrowserChromeSnapshotLegacy::default()) };
    write_out(required, 0)
}

fn build_chrome_arena(
    chrome: &BrowserChromeResult,
    include_tabs: bool,
) -> (Vec<u16>, VnBrowserChromeSnapshotLegacy, Vec<(i32, i32, u8)>) {
    let mut u16_buf = Vec::new();
    let (url_offset, url_length) = push_u16_span(&mut u16_buf, &chrome.url);
    let (address_offset, address_length) = push_u16_span(&mut u16_buf, &chrome.address);
    let tab_spans: Vec<(i32, i32, u8)> = if include_tabs {
        chrome
            .tabs
            .iter()
            .map(|t| {
                let (o, l) = push_u16_span(&mut u16_buf, &t.url);
                (o, l, u8::from(t.spotify))
            })
            .collect()
    } else {
        Vec::new()
    };
    let header = VnBrowserChromeSnapshotLegacy {
        url_offset,
        url_length,
        address_offset,
        address_length,
        toolbar_count: chrome.toolbar_count,
        tab_count: i32::try_from(chrome.tabs.len()).unwrap_or(i32::MAX),
        spotify: u8::from(chrome.spotify),
    };
    (u16_buf, header, tab_spans)
}

fn write_chrome_snapshot(
    chrome: &BrowserChromeResult,
    meta: (
        *mut VnBrowserChromeSnapshotLegacy,
        *mut VnBrowserTabSnapshotLegacy,
        i32,
    ),
    arena: (*mut u16, i32, *mut i32),
) -> Result<(), VnStatus> {
    let (out_result, out_tabs, tab_capacity) = meta;
    let (text, capacity, required) = arena;
    let (u16_buf, header, tab_spans) = build_chrome_arena(chrome, tab_capacity > 0);
    let req_i32 = i32::try_from(u16_buf.len()).map_err(|_| VnStatus::Fail)?;
    write_out(required, req_i32)?;
    let tab_count = i32::try_from(chrome.tabs.len()).map_err(|_| VnStatus::Fail)?;
    // SAFETY: `out_result` validated non-null.
    unsafe { out_result.write_unaligned(header) };
    if req_i32 > capacity || (tab_capacity > 0 && tab_count > tab_capacity) {
        return Err(VnStatus::BufferTooSmall);
    }
    if !u16_buf.is_empty() {
        // SAFETY: `text` capacity `>= u16_buf.len()`.
        unsafe { std::ptr::copy_nonoverlapping(u16_buf.as_ptr(), text, u16_buf.len()) };
    }
    for (idx, (url_offset, url_length, spotify)) in tab_spans.into_iter().enumerate() {
        let item = VnBrowserTabSnapshotLegacy {
            url_offset,
            url_length,
            spotify,
        };
        // SAFETY: `out_tabs` capacity `>= tab_spans.len()`.
        unsafe { out_tabs.add(idx).write_unaligned(item) };
    }
    Ok(())
}

fn push_u16_span(arena: &mut Vec<u16>, text: &str) -> (i32, i32) {
    if text.is_empty() {
        return (0, 0);
    }
    let off = arena.len();
    arena.extend(text.encode_utf16());
    let len = arena.len() - off;
    (
        i32::try_from(off).unwrap_or(0),
        i32::try_from(len).unwrap_or(0),
    )
}
