//! Process priority, startup greeting, file-icon path/extension/MSC XML rules, and fullscreen classification policies.

use crate::platform::nav_tabs::{is_unicode_whitespace_char, is_unicode_whitespace_u16};

const FULLSCREEN_TOLERANCE_PX: i32 = 6;
const WORK_AREA_TOLERANCE_PX: i32 = 8;

const BLOCKED_EXACT_CLASSES: [&str; 16] = [
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "NotifyIconOverflowWindow",
    "TaskListThumbnailWnd",
    "MultitaskingViewFrame",
    "ForegroundStaging",
    "XamlExplorerHostIslandWindow",
    "Windows.UI.Input.InputSite.WindowClass",
    "Search_app",
    "Tooltips_Class32",
    "TaskSwitcherWnd",
    "TaskSwitcherOverlayWnd",
    "Windows.Internal.Shell.TabProxyWindow",
    "Microsoft.UI.Content.DesktopChildSiteBridge",
];

const BLOCKED_PREFIX_CLASSES: [&str; 4] = [
    "Windows.UI.Core",
    "ImmersiveLauncher",
    "TaskListOverlay",
    "MSCTFIME",
];

/// Extension classification flags for shell file icon loading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FileIconExtensionFlags(u8);

impl FileIconExtensionFlags {
    const FLAG_IMAGE: u8 = 1 << 0;
    const FLAG_VIDEO: u8 = 1 << 1;
    const FLAG_SVG: u8 = 1 << 2;
    const FLAG_EXE_OR_LNK: u8 = 1 << 3;
    const FLAG_MSC: u8 = 1 << 4;
    const FLAG_LNK: u8 = 1 << 5;

    /// Raster or vector image extension (`.png`, `.jpg`, `.svg`, etc.).
    #[must_use]
    pub const fn is_image(self) -> bool {
        (self.0 & Self::FLAG_IMAGE) != 0
    }

    /// Video container extension (`.mp4`, `.mkv`, etc.).
    #[must_use]
    pub const fn is_video(self) -> bool {
        (self.0 & Self::FLAG_VIDEO) != 0
    }

    /// SVG vector image extension (`.svg`).
    #[must_use]
    pub const fn is_svg(self) -> bool {
        (self.0 & Self::FLAG_SVG) != 0
    }

    /// Executable or shortcut extension (`.exe`, `.lnk`).
    #[must_use]
    pub const fn is_exe_or_lnk(self) -> bool {
        (self.0 & Self::FLAG_EXE_OR_LNK) != 0
    }

    /// Microsoft Management Console snap-in (`.msc`).
    #[must_use]
    pub const fn is_msc(self) -> bool {
        (self.0 & Self::FLAG_MSC) != 0
    }

    /// Windows shortcut (`.lnk`).
    #[must_use]
    pub const fn is_lnk(self) -> bool {
        (self.0 & Self::FLAG_LNK) != 0
    }
}

/// Parsed `<Icon Index="..." File="..."/>` metadata from an `.msc` XML file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MscIconParseResult {
    /// Whether a valid `<Icon ...>` element was found.
    pub matched: bool,
    /// Parsed integer icon resource index.
    pub index: i32,
    /// Offset of the `File` attribute value in the input buffer.
    pub file_start: usize,
    /// Length of the `File` attribute value.
    pub file_len: usize,
}

/// Detected fullscreen classification for a foreground window.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FullscreenType {
    /// Window is not fullscreen.
    #[default]
    None = 0,
    /// Borderless fullscreen covering the full monitor area.
    Exclusive = 1,
    /// Windowed/maximized borderless fullscreen covering monitor or work area.
    Windowed = 2,
}

impl FullscreenType {
    /// Converts a raw integer code into [`FullscreenType`].
    #[must_use]
    pub const fn from_i32(raw: i32) -> Self {
        match raw {
            1 => Self::Exclusive,
            2 => Self::Windowed,
            _ => Self::None,
        }
    }
}

/// Win32 bounding rectangle (`left, top, right, bottom`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScreenRect {
    /// Left coordinate in pixels.
    pub left: i32,
    /// Top coordinate in pixels.
    pub top: i32,
    /// Right coordinate in pixels.
    pub right: i32,
    /// Bottom coordinate in pixels.
    pub bottom: i32,
}

/// Window style flags inspected during fullscreen classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WindowStyleFlags {
    /// Whether `WS_CAPTION` (`0x00C0_0000`) is fully set.
    pub has_caption: bool,
    /// Whether `WS_THICKFRAME` (`0x0004_0000`) is set.
    pub has_resize_frame: bool,
    /// Whether `WINDOWPLACEMENT::showCmd == SW_SHOWMAXIMIZED`.
    pub is_maximized: bool,
}

/// Fullscreen auto-hide preference flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FullscreenHidePolicy {
    /// Hide notch when an exclusive fullscreen window is active.
    pub hide_on_exclusive: bool,
    /// Hide notch when a windowed fullscreen window is active.
    pub hide_on_windowed: bool,
}

/// Returns whether a priority string equals `"High"` (ASCII case-insensitive).
#[must_use]
pub fn is_high_process_priority(priority: &str) -> bool {
    priority.eq_ignore_ascii_case("High")
}

/// Returns whether a UTF-16 priority slice equals `"High"` (ASCII case-insensitive).
#[must_use]
pub fn is_high_process_priority_u16(priority: &[u16]) -> bool {
    priority.len() == 4
        && (priority[0] == u16::from(b'h') || priority[0] == u16::from(b'H'))
        && (priority[1] == u16::from(b'i') || priority[1] == u16::from(b'I'))
        && (priority[2] == u16::from(b'g') || priority[2] == u16::from(b'G'))
        && (priority[3] == u16::from(b'h') || priority[3] == u16::from(b'H'))
}

/// Normalizes an optional process priority string to `"High"` or `"Normal"`.
#[must_use]
pub fn normalize_process_priority(priority: Option<&str>) -> &'static str {
    match priority {
        Some(p) if is_high_process_priority(p) => "High",
        _ => "Normal",
    }
}

/// Returns whether the startup greeting language code selects Vietnamese (`"vi"`, trimmed, ASCII case-insensitive).
#[must_use]
pub fn greeting_uses_vietnamese(lang: &str) -> bool {
    lang.trim_matches(is_unicode_whitespace_char)
        .eq_ignore_ascii_case("vi")
}

/// Returns whether a UTF-16 startup greeting language code selects Vietnamese (`"vi"`).
#[must_use]
pub fn greeting_uses_vietnamese_u16(lang: &[u16]) -> bool {
    let mut start = 0usize;
    let mut end = lang.len();
    while start < end && is_unicode_whitespace_u16(lang[start]) {
        start += 1;
    }
    while end > start && is_unicode_whitespace_u16(lang[end - 1]) {
        end -= 1;
    }
    end - start == 2
        && (lang[start] == u16::from(b'v') || lang[start] == u16::from(b'V'))
        && (lang[start + 1] == u16::from(b'i') || lang[start + 1] == u16::from(b'I'))
}

/// Returns whether the startup greeting should use English handwriting styling.
#[must_use]
pub fn greeting_uses_english_handwriting(lang: &str) -> bool {
    !greeting_uses_vietnamese(lang)
}

/// Returns whether `path` is a rooted local drive path safe to probe (`X:\...` or `X:/...`, no embedded NUL).
#[must_use]
pub fn can_probe_local_filesystem_path(path: &str) -> bool {
    let trimmed = path.trim_matches(is_unicode_whitespace_char);
    if trimmed.len() < 3 || trimmed.contains('\0') {
        return false;
    }
    let bytes = trimmed.as_bytes();
    bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/')
}

/// Returns whether a UTF-16 `path` is a rooted local drive path safe to probe.
#[must_use]
pub fn can_probe_local_filesystem_path_u16(path: &[u16]) -> bool {
    let mut start = 0usize;
    let mut end = path.len();
    while start < end && is_unicode_whitespace_u16(path[start]) {
        start += 1;
    }
    while end > start && is_unicode_whitespace_u16(path[end - 1]) {
        end -= 1;
    }
    if end - start < 3 || path[start..end].contains(&0) {
        return false;
    }
    let drive = path[start];
    let is_letter = (u16::from(b'a')..=u16::from(b'z')).contains(&drive)
        || (u16::from(b'A')..=u16::from(b'Z')).contains(&drive);
    is_letter
        && path[start + 1] == u16::from(b':')
        && (path[start + 2] == u16::from(b'\\') || path[start + 2] == u16::from(b'/'))
}

/// Classifies a file extension (including leading dot) into shell icon handling flags.
#[must_use]
pub fn classify_file_icon_extension(ext: &str) -> FileIconExtensionFlags {
    let mut bits = 0u8;
    if ext.eq_ignore_ascii_case(".svg") {
        bits = FileIconExtensionFlags::FLAG_IMAGE | FileIconExtensionFlags::FLAG_SVG;
    } else if ext.eq_ignore_ascii_case(".jpg")
        || ext.eq_ignore_ascii_case(".jpeg")
        || ext.eq_ignore_ascii_case(".png")
        || ext.eq_ignore_ascii_case(".bmp")
        || ext.eq_ignore_ascii_case(".gif")
        || ext.eq_ignore_ascii_case(".webp")
        || ext.eq_ignore_ascii_case(".ico")
    {
        bits = FileIconExtensionFlags::FLAG_IMAGE;
    } else if ext.eq_ignore_ascii_case(".mp4")
        || ext.eq_ignore_ascii_case(".mkv")
        || ext.eq_ignore_ascii_case(".avi")
        || ext.eq_ignore_ascii_case(".mov")
        || ext.eq_ignore_ascii_case(".wmv")
        || ext.eq_ignore_ascii_case(".flv")
        || ext.eq_ignore_ascii_case(".webm")
    {
        bits = FileIconExtensionFlags::FLAG_VIDEO;
    } else if ext.eq_ignore_ascii_case(".exe") {
        bits = FileIconExtensionFlags::FLAG_EXE_OR_LNK;
    } else if ext.eq_ignore_ascii_case(".lnk") {
        bits = FileIconExtensionFlags::FLAG_EXE_OR_LNK | FileIconExtensionFlags::FLAG_LNK;
    } else if ext.eq_ignore_ascii_case(".msc") {
        bits = FileIconExtensionFlags::FLAG_MSC;
    }
    FileIconExtensionFlags(bits)
}

/// Classifies a UTF-16 file extension slice into shell icon handling flags.
#[must_use]
pub fn classify_file_icon_extension_u16(ext: &[u16]) -> FileIconExtensionFlags {
    if ext.is_empty() || ext.len() > 8 {
        return FileIconExtensionFlags::default();
    }
    let mut buf = [0u8; 8];
    for (dst, &cu) in buf.iter_mut().zip(ext) {
        let Ok(byte) = u8::try_from(cu) else {
            return FileIconExtensionFlags::default();
        };
        if byte >= 0x80 {
            return FileIconExtensionFlags::default();
        }
        *dst = byte;
    }
    let Ok(s) = std::str::from_utf8(&buf[..ext.len()]) else {
        return FileIconExtensionFlags::default();
    };
    classify_file_icon_extension(s)
}

/// Extracts `<Icon Index="..." File="..."/>` metadata from UTF-8 `.msc` XML content.
#[must_use]
pub fn parse_msc_icon_xml(xml: &str) -> MscIconParseResult {
    const TAG: &str = "<Icon";
    let mut pos = 0usize;
    while pos + TAG.len() < xml.len() {
        let Some(rel) = xml[pos..].find(TAG) else {
            return MscIconParseResult::default();
        };
        let after_tag = pos + rel + TAG.len();
        match try_parse_msc_tag_utf8(xml, after_tag) {
            Ok(parsed) => return parsed,
            Err(next_pos) => pos = next_pos,
        }
    }
    MscIconParseResult::default()
}

fn try_parse_msc_tag_utf8(xml: &str, mut cur: usize) -> Result<MscIconParseResult, usize> {
    const INDEX_ATTR: &str = "Index=\"";
    const FILE_ATTR: &str = "File=\"";

    cur = skip_required_ws_utf8(xml, cur)?;
    if !xml[cur..].starts_with(INDEX_ATTR) {
        return Err(cur);
    }
    cur += INDEX_ATTR.len();
    let (idx, after_idx) = parse_msc_i32_attr(&xml[cur..]).ok_or(cur)?;
    cur += after_idx;
    cur = skip_required_ws_utf8(xml, cur)?;
    if !xml[cur..].starts_with(FILE_ATTR) {
        return Err(cur);
    }
    cur += FILE_ATTR.len();
    let quote_rel = xml[cur..].find('"').ok_or(cur)?;
    if quote_rel == 0 {
        return Err(cur);
    }
    Ok(MscIconParseResult {
        matched: true,
        index: idx,
        file_start: cur,
        file_len: quote_rel,
    })
}

fn skip_required_ws_utf8(xml: &str, cur: usize) -> Result<usize, usize> {
    let Some(first) = xml[cur..].chars().next() else {
        return Err(xml.len());
    };
    if !is_unicode_whitespace_char(first) {
        return Err(cur);
    }
    let trimmed = xml[cur..].trim_start_matches(is_unicode_whitespace_char);
    Ok(cur + (xml[cur..].len() - trimmed.len()))
}

fn parse_msc_i32_attr(rest: &str) -> Option<(i32, usize)> {
    let bytes = rest.as_bytes();
    let mut cur = 0usize;
    let neg = bytes.first() == Some(&b'-');
    if neg {
        cur += 1;
    }
    if cur >= bytes.len() || !bytes[cur].is_ascii_digit() {
        return None;
    }
    let mut val = 0i64;
    while cur < bytes.len() && bytes[cur].is_ascii_digit() {
        val = val * 10 + i64::from(bytes[cur] - b'0');
        if val > 0x7FFF_FFFF {
            break;
        }
        cur += 1;
    }
    if cur >= bytes.len() || bytes[cur] != b'"' {
        return None;
    }
    let signed = if neg { -val } else { val };
    #[allow(
        clippy::cast_possible_truncation,
        reason = "signed is bounded by [-0x7FFF_FFFF, 0x7FFF_FFFF]"
    )]
    Some((signed as i32, cur + 1))
}

const MSC_TAG_U16: [u16; 5] = [
    b'<' as u16,
    b'I' as u16,
    b'c' as u16,
    b'o' as u16,
    b'n' as u16,
];
const MSC_INDEX_ATTR_U16: [u16; 7] = [
    b'I' as u16,
    b'n' as u16,
    b'd' as u16,
    b'e' as u16,
    b'x' as u16,
    b'=' as u16,
    b'"' as u16,
];
const MSC_FILE_ATTR_U16: [u16; 6] = [
    b'F' as u16,
    b'i' as u16,
    b'l' as u16,
    b'e' as u16,
    b'=' as u16,
    b'"' as u16,
];

/// Extracts `<Icon Index="..." File="..."/>` metadata from UTF-16 `.msc` XML content.
#[must_use]
pub fn parse_msc_icon_xml_u16(xml: &[u16]) -> MscIconParseResult {
    let mut pos = 0usize;
    while pos + MSC_TAG_U16.len() < xml.len() {
        let Some(rel) = xml[pos..]
            .windows(MSC_TAG_U16.len())
            .position(|w| w == MSC_TAG_U16)
        else {
            return MscIconParseResult::default();
        };
        let after_tag = pos + rel + MSC_TAG_U16.len();
        match try_parse_msc_tag_u16(xml, after_tag) {
            Ok(parsed) => return parsed,
            Err(next_pos) => pos = next_pos,
        }
    }
    MscIconParseResult::default()
}

fn try_parse_msc_tag_u16(xml: &[u16], mut cur: usize) -> Result<MscIconParseResult, usize> {
    cur = skip_required_ws_u16(xml, cur)?;
    if !xml[cur..].starts_with(&MSC_INDEX_ATTR_U16) {
        return Err(cur);
    }
    cur += MSC_INDEX_ATTR_U16.len();
    let (idx, consumed) = parse_msc_i32_attr_u16(&xml[cur..]).ok_or(cur)?;
    cur += consumed;
    cur = skip_required_ws_u16(xml, cur)?;
    if !xml[cur..].starts_with(&MSC_FILE_ATTR_U16) {
        return Err(cur);
    }
    cur += MSC_FILE_ATTR_U16.len();
    let file_start = cur;
    while cur < xml.len() && xml[cur] != u16::from(b'"') {
        cur += 1;
    }
    if cur >= xml.len() || cur == file_start {
        return Err(cur);
    }
    Ok(MscIconParseResult {
        matched: true,
        index: idx,
        file_start,
        file_len: cur - file_start,
    })
}

fn skip_required_ws_u16(xml: &[u16], mut cur: usize) -> Result<usize, usize> {
    if cur >= xml.len() || !is_unicode_whitespace_u16(xml[cur]) {
        return Err(cur);
    }
    while cur < xml.len() && is_unicode_whitespace_u16(xml[cur]) {
        cur += 1;
    }
    Ok(cur)
}

fn parse_msc_i32_attr_u16(rest: &[u16]) -> Option<(i32, usize)> {
    let mut cur = 0usize;
    let neg = rest.first().copied() == Some(u16::from(b'-'));
    if neg {
        cur += 1;
    }
    if cur >= rest.len() || !(u16::from(b'0')..=u16::from(b'9')).contains(&rest[cur]) {
        return None;
    }
    let mut val = 0i64;
    while cur < rest.len() && (u16::from(b'0')..=u16::from(b'9')).contains(&rest[cur]) {
        val = val * 10 + i64::from(rest[cur] - u16::from(b'0'));
        if val > 0x7FFF_FFFF {
            break;
        }
        cur += 1;
    }
    if cur >= rest.len() || rest[cur] != u16::from(b'"') {
        return None;
    }
    let signed = if neg { -val } else { val };
    #[allow(
        clippy::cast_possible_truncation,
        reason = "signed is bounded by [-0x7FFF_FFFF, 0x7FFF_FFFF]"
    )]
    Some((signed as i32, cur + 1))
}

/// Computes the number of cached icon entries to evict when cache reaches capacity.
#[must_use]
pub fn compute_file_icon_evict_count(current_count: i32, max_cache_size: i32) -> i32 {
    if current_count < max_cache_size {
        0
    } else {
        (max_cache_size / 4).max(1)
    }
}

/// Returns whether `class_name` belongs to Windows shell/IME classes ignored by fullscreen & obscuration probes.
#[must_use]
pub fn is_blocked_window_class(class_name: &str) -> bool {
    if class_name.is_empty() {
        return false;
    }
    BLOCKED_EXACT_CLASSES.contains(&class_name)
        || BLOCKED_PREFIX_CLASSES
            .iter()
            .any(|p| class_name.starts_with(p))
}

/// Returns whether a UTF-16 `class_name` matches any blocked shell/IME window class.
#[must_use]
pub fn is_blocked_window_class_u16(class_name: &[u16]) -> bool {
    if class_name.is_empty() {
        return false;
    }
    let matches_exact = BLOCKED_EXACT_CLASSES.iter().any(|&s| {
        s.len() == class_name.len()
            && s.as_bytes()
                .iter()
                .zip(class_name)
                .all(|(&b, &cu)| u16::from(b) == cu)
    });
    if matches_exact {
        return true;
    }
    BLOCKED_PREFIX_CLASSES.iter().any(|&p| {
        class_name.len() >= p.len()
            && p.as_bytes()
                .iter()
                .zip(class_name)
                .all(|(&b, &cu)| u16::from(b) == cu)
    })
}

/// Classifies a candidate window rect against monitor bounds, work area, and window styles.
#[must_use]
pub fn classify_fullscreen_rect(
    window_rect: ScreenRect,
    monitor_rect: ScreenRect,
    work_rect: ScreenRect,
    style: WindowStyleFlags,
) -> FullscreenType {
    if rect_covers_area(window_rect, monitor_rect, FULLSCREEN_TOLERANCE_PX) {
        if style.has_caption || style.has_resize_frame {
            if style.is_maximized {
                return FullscreenType::None;
            }
            return FullscreenType::Windowed;
        }
        return FullscreenType::Exclusive;
    }
    let matches_work = rect_matches_area(window_rect, work_rect, WORK_AREA_TOLERANCE_PX);
    let is_borderless = !style.has_caption && !style.has_resize_frame;
    if matches_work && (is_borderless || (style.is_maximized && !style.has_caption)) {
        FullscreenType::Windowed
    } else {
        FullscreenType::None
    }
}

/// Returns whether `kind` should hide the notch under `policy`.
#[must_use]
pub const fn should_hide_for_fullscreen_type(
    kind: FullscreenType,
    policy: FullscreenHidePolicy,
) -> bool {
    match kind {
        FullscreenType::None => false,
        FullscreenType::Exclusive => policy.hide_on_exclusive,
        FullscreenType::Windowed => policy.hide_on_windowed,
    }
}

const fn rect_covers_area(rect: ScreenRect, area: ScreenRect, tolerance_px: i32) -> bool {
    rect.left <= area.left + tolerance_px
        && rect.top <= area.top + tolerance_px
        && rect.right >= area.right - tolerance_px
        && rect.bottom >= area.bottom - tolerance_px
}

const fn rect_matches_area(rect: ScreenRect, area: ScreenRect, tolerance_px: i32) -> bool {
    (rect.left - area.left).abs() <= tolerance_px
        && (rect.top - area.top).abs() <= tolerance_px
        && (rect.right - area.right).abs() <= tolerance_px
        && (rect.bottom - area.bottom).abs() <= tolerance_px
}

/// Input flags for [`evaluate_coalescing_post`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Two independent coalescing queue state flags"
)]
pub struct CoalescingPostInput {
    /// Whether the posted action key is already queued.
    pub key_already_pending: bool,
    /// Whether the coalescing worker is already running.
    pub is_running: bool,
}

/// Decision returned by [`evaluate_coalescing_post`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoalescingPostDecision {
    /// True when the action key is not already queued and should be enqueued.
    pub should_enqueue_key: bool,
    /// True when the background worker is idle and should be started.
    pub should_start_worker: bool,
}

/// Evaluates whether posting `key_already_pending` should enqueue and/or start the worker.
#[must_use]
pub const fn evaluate_coalescing_post(input: CoalescingPostInput) -> CoalescingPostDecision {
    CoalescingPostDecision {
        should_enqueue_key: !input.key_already_pending,
        should_start_worker: !input.is_running,
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn fullscreen_rect_classification_covers_exclusive_windowed_and_maximized() {
        let mon = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let work = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert_eq!(
            classify_fullscreen_rect(mon, mon, work, WindowStyleFlags::default()),
            FullscreenType::Exclusive
        );
        assert_eq!(
            classify_fullscreen_rect(
                mon,
                mon,
                work,
                WindowStyleFlags {
                    has_caption: true,
                    has_resize_frame: true,
                    is_maximized: true,
                }
            ),
            FullscreenType::None
        );
        assert_eq!(
            classify_fullscreen_rect(work, mon, work, WindowStyleFlags::default()),
            FullscreenType::Windowed
        );
    }

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]

        #[test]
        fn msc_xml_parser_never_panics_and_returns_valid_bounds(s in ".*") {
            let res = parse_msc_icon_xml(&s);
            if res.matched {
                prop_assert!(res.file_len > 0);
                prop_assert!(res.file_start + res.file_len <= s.len());
            }
        }

        #[test]
        fn local_path_probe_rejects_embedded_nul(prefix in "[a-zA-Z]:\\\\[a-z]{0,8}", suffix in "[a-z]{0,8}") {
            let with_nul = format!("{prefix}\0{suffix}");
            prop_assert!(!can_probe_local_filesystem_path(&with_nul));
        }
    }

    #[test]
    fn coalescing_post_decision_matches_all_four_states() {
        let eval = |key_already_pending, is_running| {
            evaluate_coalescing_post(CoalescingPostInput {
                key_already_pending,
                is_running,
            })
        };
        assert_eq!(
            eval(false, false),
            CoalescingPostDecision {
                should_enqueue_key: true,
                should_start_worker: true
            }
        );
        assert_eq!(
            eval(true, false),
            CoalescingPostDecision {
                should_enqueue_key: false,
                should_start_worker: true
            }
        );
        assert_eq!(
            eval(false, true),
            CoalescingPostDecision {
                should_enqueue_key: true,
                should_start_worker: false
            }
        );
        assert_eq!(
            eval(true, true),
            CoalescingPostDecision {
                should_enqueue_key: false,
                should_start_worker: false
            }
        );
    }
}
