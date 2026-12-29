//! Tray reconcile diff, category pill drag-reorder math, and smooth scroll/overscroll stepping.

use core::f64::consts::TAU;

use crate::VnCoreError;

use super::classifier::{is_screenshot_source_app, is_system_clipboard_host_name};
use super::model::{ClipboardEntry, ClipboardKind};

const TRAY_ICON_NOTES: i32 = 0;
const TRAY_ICON_FINDER: i32 = 1;
const TRAY_ICON_SAFARI: i32 = 2;
const TRAY_ICON_CHROME: i32 = 3;
const TRAY_ICON_PHOTOS: i32 = 4;
const TRAY_ICON_COLORS: i32 = 5;
const TRAY_ICON_FIGMA: i32 = 6;
const TRAY_ICON_TERMINAL: i32 = 7;
const TRAY_ICON_DOCUMENT: i32 = 8;
const TRAY_ICON_PDF: i32 = 9;
const TRAY_ICON_ARCHIVE: i32 = 10;
const TRAY_ICON_AUDIO: i32 = 11;
const TRAY_ICON_VIDEO: i32 = 12;

const SOURCE_ICON_MAPPINGS: [(&str, i32); 21] = [
    ("notes", TRAY_ICON_NOTES),
    ("notepad", TRAY_ICON_NOTES),
    ("windows notepad", TRAY_ICON_NOTES),
    ("finder", TRAY_ICON_FINDER),
    ("explorer", TRAY_ICON_FINDER),
    ("file explorer", TRAY_ICON_FINDER),
    ("windows explorer", TRAY_ICON_FINDER),
    ("safari", TRAY_ICON_SAFARI),
    ("chrome", TRAY_ICON_CHROME),
    ("google chrome", TRAY_ICON_CHROME),
    ("photos", TRAY_ICON_PHOTOS),
    ("microsoft photos", TRAY_ICON_PHOTOS),
    ("microsoft.photos", TRAY_ICON_PHOTOS),
    ("figma", TRAY_ICON_FIGMA),
    ("terminal", TRAY_ICON_TERMINAL),
    ("windows terminal", TRAY_ICON_TERMINAL),
    ("windowsterminal", TRAY_ICON_TERMINAL),
    ("powershell", TRAY_ICON_TERMINAL),
    ("pwsh", TRAY_ICON_TERMINAL),
    ("cmd", TRAY_ICON_TERMINAL),
    ("command prompt", TRAY_ICON_TERMINAL),
];

const EXTENSION_ICON_MAPPINGS: [(&str, i32); 52] = [
    (".pdf", TRAY_ICON_PDF),
    (".zip", TRAY_ICON_ARCHIVE),
    (".rar", TRAY_ICON_ARCHIVE),
    (".7z", TRAY_ICON_ARCHIVE),
    (".tar", TRAY_ICON_ARCHIVE),
    (".gz", TRAY_ICON_ARCHIVE),
    (".bz2", TRAY_ICON_ARCHIVE),
    (".mp3", TRAY_ICON_AUDIO),
    (".wav", TRAY_ICON_AUDIO),
    (".flac", TRAY_ICON_AUDIO),
    (".m4a", TRAY_ICON_AUDIO),
    (".aac", TRAY_ICON_AUDIO),
    (".ogg", TRAY_ICON_AUDIO),
    (".mp4", TRAY_ICON_VIDEO),
    (".mkv", TRAY_ICON_VIDEO),
    (".mov", TRAY_ICON_VIDEO),
    (".avi", TRAY_ICON_VIDEO),
    (".wmv", TRAY_ICON_VIDEO),
    (".webm", TRAY_ICON_VIDEO),
    (".png", TRAY_ICON_PHOTOS),
    (".jpg", TRAY_ICON_PHOTOS),
    (".jpeg", TRAY_ICON_PHOTOS),
    (".gif", TRAY_ICON_PHOTOS),
    (".webp", TRAY_ICON_PHOTOS),
    (".heic", TRAY_ICON_PHOTOS),
    (".bmp", TRAY_ICON_PHOTOS),
    (".tiff", TRAY_ICON_PHOTOS),
    (".cs", TRAY_ICON_TERMINAL),
    (".js", TRAY_ICON_TERMINAL),
    (".ts", TRAY_ICON_TERMINAL),
    (".tsx", TRAY_ICON_TERMINAL),
    (".jsx", TRAY_ICON_TERMINAL),
    (".py", TRAY_ICON_TERMINAL),
    (".cpp", TRAY_ICON_TERMINAL),
    (".c", TRAY_ICON_TERMINAL),
    (".h", TRAY_ICON_TERMINAL),
    (".json", TRAY_ICON_TERMINAL),
    (".xml", TRAY_ICON_TERMINAL),
    (".html", TRAY_ICON_TERMINAL),
    (".css", TRAY_ICON_TERMINAL),
    (".sql", TRAY_ICON_TERMINAL),
    (".doc", TRAY_ICON_DOCUMENT),
    (".docx", TRAY_ICON_DOCUMENT),
    (".rtf", TRAY_ICON_DOCUMENT),
    (".odt", TRAY_ICON_DOCUMENT),
    (".txt", TRAY_ICON_DOCUMENT),
    (".md", TRAY_ICON_DOCUMENT),
    (".xls", TRAY_ICON_DOCUMENT),
    (".xlsx", TRAY_ICON_DOCUMENT),
    (".csv", TRAY_ICON_DOCUMENT),
    (".ppt", TRAY_ICON_DOCUMENT),
    (".pptx", TRAY_ICON_DOCUMENT),
];

/// Endpoint coordinates of a circular color sector arc (`vn_tray_icons_compute_color_sector`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorSectorPoints {
    /// Sector arc start X coordinate.
    pub x1: f64,
    /// Sector arc start Y coordinate.
    pub y1: f64,
    /// Sector arc end X coordinate.
    pub x2: f64,
    /// Sector arc end Y coordinate.
    pub y2: f64,
}

fn match_source_name(name: &str) -> Option<i32> {
    SOURCE_ICON_MAPPINGS
        .iter()
        .find(|(key, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, kind)| *kind)
}

pub(crate) fn extract_executable_stem(path: &str) -> &str {
    let base = match path.rfind(['/', '\\']) {
        Some(idx) => &path[idx + 1..],
        None => path,
    };
    let bb = base.as_bytes();
    if bb.len() >= 4 && bb[bb.len() - 4..].eq_ignore_ascii_case(b".exe") {
        &base[..bb.len() - 4]
    } else {
        base
    }
}

/// Footer source label classification for a clipboard card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntrySourceLabel<'a> {
    /// Personal / Private vault card (`"clipboard.category.personal"`).
    Personal,
    /// Screenshot image card (`"clipboard.screenshot"`).
    Screenshot,
    /// Anonymous or OS service-owned card (`"clipboard.source"`).
    Clipboard,
    /// Concrete user-facing source application name.
    App(&'a str),
}

/// Returns `true` when `app` or `exe` identifies an internal Windows clipboard/capture service host.
#[must_use]
pub fn is_system_clipboard_host(app: &str, exe: &str) -> bool {
    is_system_clipboard_host_name(app)
        || is_system_clipboard_host_name(extract_executable_stem(exe.trim()))
}

/// Returns `true` when `entry` represents a Windows screenshot image card.
#[must_use]
pub fn is_screenshot_entry(entry: &ClipboardEntry) -> bool {
    if entry.kind != ClipboardKind::Image {
        return false;
    }
    let app = entry.source_app.trim();
    let exe_stem = extract_executable_stem(entry.source_executable.trim());
    is_screenshot_source_app(app)
        || is_screenshot_source_app(exe_stem)
        || ((app.is_empty() || is_system_clipboard_host_name(app)) && entry.title == "Screenshot")
}

/// Resolves the footer source label classification for `entry`.
#[must_use]
pub fn resolve_entry_source_label(entry: &ClipboardEntry) -> EntrySourceLabel<'_> {
    if entry.is_personal {
        return EntrySourceLabel::Personal;
    }
    if is_screenshot_entry(entry) {
        return EntrySourceLabel::Screenshot;
    }
    let app = entry.source_app.trim();
    if app.is_empty() || is_system_clipboard_host(app, &entry.source_executable) {
        EntrySourceLabel::Clipboard
    } else {
        EntrySourceLabel::App(&entry.source_app)
    }
}

/// Resolves a bundled tray app icon kind for `entry`, skipping OS host executables.
#[must_use]
pub fn resolve_entry_source_icon(entry: &ClipboardEntry) -> Option<i32> {
    if is_screenshot_entry(entry) {
        return Some(TRAY_ICON_PHOTOS);
    }
    if is_system_clipboard_host(&entry.source_app, &entry.source_executable) {
        return Some(tray_icon_for_clipboard_kind(entry.kind as i32));
    }
    match_tray_icon_source(&entry.source_app, &entry.source_executable)
}

/// Matches an app source name or executable path to a tray app icon kind (`vn_tray_icons_match_source`).
#[must_use]
pub fn match_tray_icon_source(app: &str, exe: &str) -> Option<i32> {
    match_source_name(app.trim()).or_else(|| match_source_name(extract_executable_stem(exe)))
}

/// Matches a file extension (with leading dot) to a tray app icon kind (`vn_tray_icons_match_extension`).
#[must_use]
pub fn match_tray_icon_extension(ext: &str) -> Option<i32> {
    EXTENSION_ICON_MAPPINGS
        .iter()
        .find(|(key, _)| ext.eq_ignore_ascii_case(key))
        .map(|(_, kind)| *kind)
}

/// Maps a `ClipboardKind` discriminator to its default tray app icon kind (`vn_tray_icons_for_clipboard_kind`).
#[must_use]
pub const fn tray_icon_for_clipboard_kind(clipboard_kind: i32) -> i32 {
    match clipboard_kind {
        1 => TRAY_ICON_TERMINAL, // Code
        2 => TRAY_ICON_SAFARI,   // Link
        3 => TRAY_ICON_PHOTOS,   // Image
        4 => TRAY_ICON_COLORS,   // Color
        5 => TRAY_ICON_FINDER,   // File
        _ => TRAY_ICON_NOTES,    // Text / fallback
    }
}

/// Input parameters for [`compute_color_sector`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorSectorInput {
    /// Zero-based sector index.
    pub index: i32,
    /// Total sector count (`> 0`).
    pub count: i32,
    /// Circle center X coordinate.
    pub cx: f64,
    /// Circle center Y coordinate.
    pub cy: f64,
    /// Circle radius (`>= 0.0`).
    pub radius: f64,
}

/// Computes the start and end arc coordinates for sector `index` of `count` (`vn_tray_icons_compute_color_sector`).
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `count <= 0`, `index` is out of range, or `radius` is negative/NaN.
#[allow(
    clippy::cast_precision_loss,
    reason = "Sector index and count fit within f64 53-bit mantissa"
)]
pub fn compute_color_sector(input: ColorSectorInput) -> Result<ColorSectorPoints, VnCoreError> {
    if input.count <= 0
        || input.index < 0
        || input.index >= input.count
        || input.radius.is_nan()
        || input.radius < 0.0
    {
        return Err(VnCoreError::InvalidArg("invalid color sector parameters"));
    }
    let step = TAU / f64::from(input.count);
    let start = f64::from(input.index) * step;
    let end = f64::from(input.index + 1) * step;
    Ok(ColorSectorPoints {
        x1: input.cx + input.radius * start.cos(),
        y1: input.cy + input.radius * start.sin(),
        x2: input.cx + input.radius * end.cos(),
        y2: input.cy + input.radius * end.sin(),
    })
}

/// Output of [`eval_category_ghost`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CategoryGhostEval {
    /// Ghost left offset.
    pub ghost_left: f64,
    /// Ghost top offset.
    pub ghost_top: f64,
    /// Ghost opacity (`1.0` when valid, `0.5` otherwise).
    pub ghost_opacity: f64,
    /// Whether pointer is inside reorderable bounds.
    pub reorder_valid: bool,
}

/// Input parameters for [`eval_category_ghost`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CategoryGhostInput {
    /// Pointer X relative to scroll container.
    pub point_x: f64,
    /// Pointer Y relative to scroll container.
    pub point_y: f64,
    /// Grip X offset inside source pill.
    pub grip_x: f64,
    /// Scroll viewport width.
    pub scroll_width: f64,
    /// Scroll viewport height.
    pub scroll_height: f64,
    /// Dragged pill height.
    pub source_height: f64,
    /// Whether drag state is currently valid.
    pub state_valid: bool,
}

/// Input parameters for [`compute_category_gap_x`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CategoryGapInput {
    /// Source pill index.
    pub source_index: i32,
    /// Target `before` pill index (`< 0` means end).
    pub before_index: i32,
    /// Origin X of the `before` pill.
    pub before_origin_x: f64,
    /// Origin X of the last pill.
    pub last_origin_x: f64,
    /// Width of the last pill.
    pub last_width: f64,
    /// Right margin of the last pill.
    pub last_margin_right: f64,
    /// Dragged pill span (`width + margin`).
    pub span: f64,
}

/// Output of [`step_category_frame`] and [`step_cards_frame`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollFrameStep {
    /// Target offset clamped to `[0.0, max_width]`.
    pub clamped_target: f64,
    /// Next interpolated scroll offset.
    pub next_offset: f64,
    /// Next decayed elastic overscroll offset.
    pub next_elastic_x: f64,
    /// True when animation settled or reduced motion is enabled.
    pub stop: bool,
}

/// Computes tray reconcile change count and marks surviving existing indices in `survivor_mask`.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "Tray entry counts fit in i32"
)]
pub fn compute_reconcile_diff(
    desired_to_existing: &[i32],
    existing_survivor_mask: &mut [u8],
) -> i32 {
    let existing_count = existing_survivor_mask.len();
    existing_survivor_mask.fill(0);
    let mut surviving_count = 0i32;
    let mut added_count = 0i32;
    for &old_idx in desired_to_existing {
        if let Ok(u) = usize::try_from(old_idx)
            && u < existing_count
        {
            if existing_survivor_mask[u] == 0 {
                existing_survivor_mask[u] = 1;
                surviving_count += 1;
            }
        } else {
            added_count += 1;
        }
    }
    let removed_count = (existing_count as i32) - surviving_count;
    let mut changes = removed_count + added_count;
    let mut cursor = 0usize;
    for &old_idx in desired_to_existing {
        let Ok(u) = usize::try_from(old_idx) else {
            continue;
        };
        if u >= existing_count {
            continue;
        }
        while cursor < existing_count && existing_survivor_mask[cursor] == 0 {
            cursor += 1;
        }
        if cursor != u {
            changes += 1;
        }
        cursor += 1;
    }
    changes
}

/// Evaluates drag-ghost position and validity for category pill reordering.
#[must_use]
pub fn eval_category_ghost(input: CategoryGhostInput) -> CategoryGhostEval {
    let reorder_valid = input.state_valid
        && input.point_x >= 0.0
        && input.point_x <= input.scroll_width
        && input.point_y >= 0.0
        && input.point_y <= input.scroll_height;
    CategoryGhostEval {
        ghost_left: input.point_x - input.grip_x,
        ghost_top: ((input.scroll_height - input.source_height) / 2.0).max(0.0),
        ghost_opacity: if reorder_valid { 1.0 } else { 0.5 },
        reorder_valid,
    }
}

/// Resolves `(destination_index, changed)` for a category pill drop.
#[must_use]
pub const fn resolve_category_move(
    count: i32,
    source_index: i32,
    before_index: i32,
) -> (i32, bool) {
    if count <= 0
        || source_index < 0
        || source_index >= count
        || before_index == source_index
        || before_index >= count
    {
        return (source_index, false);
    }
    let mut destination = if before_index < 0 {
        count - 1
    } else {
        before_index
    };
    if before_index >= 0 && destination > source_index {
        destination -= 1;
    }
    (destination, source_index != destination)
}

/// Computes horizontal preview shift for a category pill during drag reorder.
#[must_use]
pub const fn compute_category_preview_shift(
    item_index: i32,
    source_index: i32,
    destination_index: i32,
    span: f64,
) -> f64 {
    if source_index < destination_index
        && item_index > source_index
        && item_index <= destination_index
    {
        -span
    } else if source_index > destination_index
        && item_index >= destination_index
        && item_index < source_index
    {
        span
    } else {
        0.0
    }
}

/// Computes insertion gap X coordinate during category pill drag reorder.
#[must_use]
pub fn compute_category_gap_x(input: CategoryGapInput) -> f64 {
    if input.before_index >= 0 {
        let shift = if input.before_index > input.source_index {
            input.span
        } else {
            0.0
        };
        input.before_origin_x - shift
    } else {
        input.last_origin_x + input.last_width + input.last_margin_right - input.span
    }
}

/// Input parameters for [`step_category_frame`] and [`step_cards_frame`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollStepInput {
    /// Target scroll offset.
    pub scroll_target: f64,
    /// Total scrollable width.
    pub scrollable_width: f64,
    /// Current scroll offset.
    pub current_offset: f64,
    /// Current elastic overscroll displacement (category bar only).
    pub current_elastic_x: f64,
    /// Frame delta time in seconds.
    pub seconds: f64,
    /// Whether reduced motion is enabled.
    pub reduce_motion: bool,
}

/// Computes category bar auto-scroll speed during pill drag-drop.
#[must_use]
pub fn category_drop_speed(x: f64, width: f64) -> f64 {
    if !width.is_finite() || !x.is_finite() || width <= 0.0 || x < 0.0 || x > width {
        return 0.0;
    }
    let edge = 40.0_f64.min(width / 2.0);
    if x < edge {
        -12.0 * (1.0 - x / edge)
    } else if x > width - edge {
        12.0 * (1.0 - (width - x) / edge)
    } else {
        0.0
    }
}

/// Computes bounded `tanh` elastic overscroll displacement (`<= 20 DIPs`).
#[must_use]
pub fn category_overscroll(excess: f64, reduce_motion: bool) -> f64 {
    if reduce_motion {
        0.0
    } else {
        -20.0 * (excess / 120.0).tanh()
    }
}

/// Steps category bar smooth scroll + elastic relaxation for one frame.
#[must_use]
pub fn step_category_frame(input: ScrollStepInput) -> ScrollFrameStep {
    let max_width = if input.scrollable_width > 0.0 {
        input.scrollable_width
    } else {
        0.0
    };
    let clamped_target = input.scroll_target.clamp(0.0, max_width);
    let remaining = clamped_target - input.current_offset;
    let next_elastic_x = if input.current_elastic_x.abs() > 0.05 {
        input.current_elastic_x * (-24.0 * input.seconds).exp()
    } else {
        0.0
    };
    let stop = (remaining.abs() < 0.5 && next_elastic_x.abs() < 0.1) || input.reduce_motion;
    let next_offset = if stop {
        clamped_target
    } else {
        input.current_offset + remaining * (1.0 - (-22.0 * input.seconds).exp())
    };
    ScrollFrameStep {
        clamped_target,
        next_offset,
        next_elastic_x,
        stop,
    }
}

/// Steps clipboard cards smooth horizontal scroll for one frame.
#[must_use]
pub fn step_cards_frame(input: ScrollStepInput) -> ScrollFrameStep {
    let max_width = if input.scrollable_width > 0.0 {
        input.scrollable_width
    } else {
        0.0
    };
    let clamped_target = input.scroll_target.clamp(0.0, max_width);
    let current = input.current_offset.clamp(0.0, max_width);
    let remaining = clamped_target - current;
    let stop = remaining.abs() < 0.5 || input.reduce_motion;
    let next_offset = if stop {
        clamped_target
    } else {
        current + remaining * (1.0 - (-22.0 * input.seconds).exp())
    };
    ScrollFrameStep {
        clamped_target,
        next_offset,
        next_elastic_x: 0.0,
        stop,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconcile_and_scroll_and_reorder_math() {
        let mut mask = [0u8; 3];
        let changes = compute_reconcile_diff(&[2, 0, -1], &mut mask);
        assert!(changes > 0);
        assert_eq!(mask, [1, 0, 1]);

        assert_eq!(resolve_category_move(5, 1, 4), (3, true));
        assert_eq!(resolve_category_move(5, 1, 1), (1, false));
        assert!((category_overscroll(120.0, true)).abs() < f64::EPSILON);
        assert!(category_overscroll(120.0, false) < 0.0);
    }

    #[test]
    fn tray_icon_matchers_match_cpp() {
        assert_eq!(match_tray_icon_source("  Windows Explorer ", ""), Some(1));
        assert_eq!(
            match_tray_icon_source("Unknown", r"C:\Windows\System32\pwsh.EXE"),
            Some(7)
        );
        assert_eq!(match_tray_icon_source("Foo", "bar.exe"), None);
        assert_eq!(match_tray_icon_extension(".PDF"), Some(9));
        assert_eq!(match_tray_icon_extension(".tsx"), Some(7));
        assert_eq!(match_tray_icon_extension(".unknown"), None);
        assert_eq!(tray_icon_for_clipboard_kind(0), 0);
        assert_eq!(tray_icon_for_clipboard_kind(1), 7);
        assert_eq!(tray_icon_for_clipboard_kind(4), 5);
        assert_eq!(tray_icon_for_clipboard_kind(5), 1);
    }

    fn make_source_entry(kind: ClipboardKind, title: &str, app: &str, exe: &str) -> ClipboardEntry {
        ClipboardEntry {
            kind,
            title: title.into(),
            source_app: app.into(),
            source_executable: exe.into(),
            ..ClipboardEntry::default()
        }
    }

    #[test]
    fn source_label_and_icon_handle_screenshots_and_system_hosts() {
        let svchost_exe = r"C:\Windows\System32\svchost.exe";
        let legacy = make_source_entry(ClipboardKind::Image, "Image", "svchost", svchost_exe);
        assert_eq!(
            resolve_entry_source_label(&legacy),
            EntrySourceLabel::Screenshot
        );
        assert_eq!(resolve_entry_source_icon(&legacy), Some(4));

        let sanitized = make_source_entry(ClipboardKind::Image, "Screenshot", "", "");
        assert_eq!(
            resolve_entry_source_label(&sanitized),
            EntrySourceLabel::Screenshot
        );
        assert_eq!(resolve_entry_source_icon(&sanitized), Some(4));

        let text = make_source_entry(ClipboardKind::Text, "", "svchost", svchost_exe);
        assert_eq!(
            resolve_entry_source_label(&text),
            EntrySourceLabel::Clipboard
        );
        assert_eq!(resolve_entry_source_icon(&text), Some(0));

        let discord = make_source_entry(
            ClipboardKind::Image,
            "Image",
            "Discord",
            r"C:\Apps\Discord.exe",
        );
        assert_eq!(
            resolve_entry_source_label(&discord),
            EntrySourceLabel::App("Discord")
        );
        assert_eq!(resolve_entry_source_icon(&discord), None);
    }

    #[test]
    fn tray_color_sector_computes_arc_and_validates() {
        let pts = compute_color_sector(ColorSectorInput {
            index: 0,
            count: 4,
            cx: 10.0,
            cy: 20.0,
            radius: 5.0,
        })
        .unwrap();
        assert!((pts.x1 - 15.0).abs() < 1e-12 && (pts.y1 - 20.0).abs() < 1e-12);
        assert!((pts.x2 - 10.0).abs() < 1e-12 && (pts.y2 - 25.0).abs() < 1e-12);
        assert!(
            compute_color_sector(ColorSectorInput {
                index: 4,
                count: 4,
                cx: 0.0,
                cy: 0.0,
                radius: 1.0
            })
            .is_err()
        );
        assert!(
            compute_color_sector(ColorSectorInput {
                index: 0,
                count: 4,
                cx: 0.0,
                cy: 0.0,
                radius: f64::NAN
            })
            .is_err()
        );
    }
}
