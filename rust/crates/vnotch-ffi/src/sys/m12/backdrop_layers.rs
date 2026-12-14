//! Top-to-bottom window enumeration and opaque coverage tracking (`BackdropLayers.h`).

use core::mem::size_of;
use vnotch_core::glass::{CaptureRect, cover_opaque_layer};
use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::IntersectRect;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetClassNameW, GetLayeredWindowAttributes, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, LWA_COLORKEY,
    WS_EX_LAYERED, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
};
use windows_sys::core::BOOL;

/// Maximum number of visible backdrop windows tracked per strip.
pub const MAX_WINDOWS: usize = 8;
const MAX_SELF: usize = 8;
const MAX_UNCOVERED_RECTS: usize = MAX_WINDOWS * 4 + 1;

const PROGMAN_CLASS: &[u16] = &[
    b'P' as u16,
    b'r' as u16,
    b'o' as u16,
    b'g' as u16,
    b'm' as u16,
    b'a' as u16,
    b'n' as u16,
];
const WORKERW_CLASS: &[u16] = &[
    b'W' as u16,
    b'o' as u16,
    b'r' as u16,
    b'k' as u16,
    b'e' as u16,
    b'r' as u16,
    b'W' as u16,
];

#[allow(
    clippy::cast_possible_wrap,
    reason = "Win32 WS_EX_* bitflags are 32-bit unsigned masks widened to LONG_PTR"
)]
const EX_LAYERED_MASK: isize = WS_EX_LAYERED as isize;
#[allow(
    clippy::cast_possible_wrap,
    reason = "Win32 WS_EX_* bitflags are 32-bit unsigned masks widened to LONG_PTR"
)]
const EX_OVERLAY_MASK: isize = (WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP) as isize;
#[allow(
    clippy::cast_possible_wrap,
    reason = "Win32 WS_EX_* bitflags are 32-bit unsigned masks widened to LONG_PTR"
)]
const EX_OPAQUE_UNSUPPORTED_MASK: isize = (WS_EX_LAYERED | WS_EX_NOREDIRECTIONBITMAP) as isize;

/// One visible underlying window intersecting the target backdrop strip.
#[derive(Clone, Copy)]
pub struct WindowLayer {
    /// Raw `HWND` integer value.
    pub hwnd: isize,
    /// Full Win32 window bounds (`GetWindowRect`).
    pub window: RECT,
    /// DWM extended frame bounds intersecting the strip.
    pub visible: RECT,
    /// Whether this layer prefers WGC over `PrintWindow`.
    pub from_wgc: bool,
    /// Owning process ID.
    pub pid: u32,
    /// Owning thread ID.
    pub thread: u32,
}

/// Cached unredirected tool-overlay verdict so `PrintWindow`/GDI avoids probing flaky overlays.
#[derive(Clone, Copy)]
pub struct OverlayCheck {
    /// Raw `HWND` integer value.
    pub hwnd: isize,
    /// Tick deadline in milliseconds before re-probing.
    pub until_ms: u64,
    /// Whether this overlay behaved poorly/timed out on prior probe.
    pub bad: bool,
}

/// Accumulated window stack state for one `EnumWindows` traversal.
pub struct LayerEnumState {
    /// Target strip rectangle in virtual desktop coordinates.
    pub area: RECT,
    /// Current V-Notch process ID used to skip/track self windows.
    pub self_pid: u32,
    /// Window handles marked unusable (closed/unsupported) to skip.
    pub bad_hwnds: Vec<isize>,
    /// Cached unredirected tool-overlay health verdicts.
    pub overlay_checks: Vec<OverlayCheck>,
    /// Collected underlying window layers in top-to-bottom Z-order.
    pub layers: Vec<WindowLayer>,
    /// Rectangles covered by V-Notch's own windows above underlying layers.
    pub self_rects: Vec<RECT>,
    /// Remaining uncovered strip sub-rectangles.
    pub uncovered: Vec<CaptureRect>,
    /// Set when `uncovered` split list exceeded `MAX_UNCOVERED_RECTS`.
    pub coverage_overflow: bool,
    /// Requires strictly opaque layers only (used by GPU `render_windows`).
    pub require_opaque: bool,
    /// Set when an uncaptured layered/no-redirection window blocks opaque GPU mode.
    pub unsupported: bool,
}

impl LayerEnumState {
    /// Creates an enumeration state initialized with the full requested strip `area`.
    #[must_use]
    pub fn new(area: RECT, require_opaque: bool) -> Self {
        let self_pid = if cfg!(miri) {
            0
        } else {
            // SAFETY: `GetCurrentProcessId` is always safe to call.
            unsafe { GetCurrentProcessId() }
        };
        let initial = rect_from_win32(area);
        let mut uncovered = Vec::with_capacity(MAX_UNCOVERED_RECTS);
        if initial.is_non_empty() {
            uncovered.push(initial);
        }
        Self {
            area,
            self_pid,
            bad_hwnds: Vec::new(),
            overlay_checks: Vec::new(),
            layers: Vec::with_capacity(MAX_WINDOWS),
            self_rects: Vec::with_capacity(MAX_SELF),
            uncovered,
            coverage_overflow: false,
            require_opaque,
            unsupported: false,
        }
    }

    /// Resets per-pass enumeration buffers while preserving heap capacities for reuse.
    pub fn reset(&mut self, area: RECT) {
        self.area = area;
        self.layers.clear();
        self.self_rects.clear();
        self.uncovered.clear();
        let initial = rect_from_win32(area);
        if initial.is_non_empty() {
            self.uncovered.push(initial);
        }
        self.coverage_overflow = false;
        self.unsupported = false;
    }

    /// Returns `true` when collected opaque layers cover the entire strip without gaps.
    #[must_use]
    pub fn is_fully_covered(&self) -> bool {
        !self.unsupported
            && !self.coverage_overflow
            && self.uncovered.is_empty()
            && !self.layers.is_empty()
    }
}

/// Enumerates visible top-to-bottom windows intersecting `state.area`.
pub fn collect_layers(state: &mut LayerEnumState) {
    if cfg!(miri) {
        return;
    }
    let param = (&raw mut *state) as LPARAM;
    // SAFETY: `collect_layer_proc` expects `*mut LayerEnumState` as `LPARAM` and remains valid during `EnumWindows`.
    unsafe {
        let _ = EnumWindows(Some(collect_layer_proc), param);
    }
}

/// Returns `true` when `ex_style` carries both `WS_EX_TOOLWINDOW` and `WS_EX_NOREDIRECTIONBITMAP`.
#[must_use]
pub const fn is_unredirected_tool_overlay(ex_style: isize) -> bool {
    (ex_style & EX_OVERLAY_MASK) == EX_OVERLAY_MASK
}

fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: `DwmGetWindowAttribute` writes 4 bytes into `cloaked` when `DWMWA_CLOAKED` succeeds.
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&raw mut cloaked).cast(),
            u32::try_from(size_of::<u32>()).unwrap_or(4),
        )
    };
    hr >= 0 && cloaked != 0
}

fn is_desktop_shell(hwnd: HWND) -> bool {
    let mut cls = [0u16; 16];
    // SAFETY: `cls` is a 16-unit UTF-16 buffer passed with exact length.
    let len = unsafe { GetClassNameW(hwnd, cls.as_mut_ptr(), 16) };
    if len <= 0 {
        return false;
    }
    let slice = &cls[..usize::try_from(len).unwrap_or(0)];
    slice == PROGMAN_CLASS || slice == WORKERW_CLASS
}

const fn rect_from_win32(r: RECT) -> CaptureRect {
    CaptureRect {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

fn intersects_uncovered(state: &LayerEnumState, rect: RECT) -> bool {
    if state.coverage_overflow {
        return true;
    }
    let probe = rect_from_win32(rect);
    state.uncovered.iter().any(|u| u.intersect(probe).is_some())
}

fn read_frame_bounds(hwnd: HWND) -> Option<RECT> {
    let mut frame = RECT::default();
    // SAFETY: `DwmGetWindowAttribute` writes `RECT` into `frame` when `DWMWA_EXTENDED_FRAME_BOUNDS` succeeds.
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&raw mut frame).cast(),
            u32::try_from(size_of::<RECT>()).unwrap_or(16),
        )
    };
    if hr >= 0 {
        return Some(frame);
    }
    // SAFETY: `GetWindowRect` writes `RECT` into `frame` for valid `hwnd`.
    (unsafe { GetWindowRect(hwnd, &raw mut frame) } != 0).then_some(frame)
}

fn should_skip_layered_or_unsupported(
    hwnd: HWND,
    ex: isize,
    state: &mut LayerEnumState,
) -> Option<BOOL> {
    if state.require_opaque && (ex & EX_OPAQUE_UNSUPPORTED_MASK) != 0 {
        let mut bounds = RECT::default();
        let mut hit = RECT::default();
        // SAFETY: `GetWindowRect` writes `bounds` and `IntersectRect` reads stack `RECT` values.
        let hits = unsafe {
            GetWindowRect(hwnd, &raw mut bounds) != 0
                && IntersectRect(&raw mut hit, &raw const bounds, &raw const state.area) != 0
        };
        if hits && intersects_uncovered(state, bounds) {
            state.unsupported = true;
            return Some(0);
        }
    }
    if (ex & EX_LAYERED_MASK) != 0 {
        let mut alpha = 0u8;
        let mut flags = 0u32;
        // SAFETY: `alpha` and `flags` are valid out pointers for `GetLayeredWindowAttributes`.
        let ok = unsafe {
            GetLayeredWindowAttributes(hwnd, core::ptr::null_mut(), &raw mut alpha, &raw mut flags)
        };
        if ok == 0 || (flags & LWA_COLORKEY) != 0 || alpha < 255 {
            return Some(1);
        }
    }
    None
}

fn handle_layer(hwnd: HWND, state: &mut LayerEnumState) -> BOOL {
    // SAFETY: Win32 window state queries accept any `HWND` enumerated by `EnumWindows`.
    if unsafe { IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 } || is_desktop_shell(hwnd) {
        return 1;
    }
    let mut pid = 0u32;
    // SAFETY: `pid` points to valid stack storage.
    let thread = unsafe { GetWindowThreadProcessId(hwnd, &raw mut pid) };
    let hwnd_raw = hwnd as isize;
    if pid == state.self_pid {
        let mut own = RECT::default();
        // SAFETY: `own` is a valid stack `RECT`.
        if state.self_rects.len() < MAX_SELF && unsafe { GetWindowRect(hwnd, &raw mut own) } != 0 {
            state.self_rects.push(own);
        }
        return 1;
    }
    if state.bad_hwnds.contains(&hwnd_raw) {
        return 1;
    }
    // SAFETY: `GetWindowLongPtrW` reads `GWL_EXSTYLE` for valid `hwnd`.
    let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    if is_unredirected_tool_overlay(ex)
        && state
            .overlay_checks
            .iter()
            .any(|c| c.hwnd == hwnd_raw && c.bad)
    {
        return 1;
    }
    if let Some(res) = should_skip_layered_or_unsupported(hwnd, ex, state) {
        return res;
    }
    if is_cloaked(hwnd) {
        return 1;
    }
    push_visible_layer(hwnd, (hwnd_raw, pid, thread, ex), state)
}

fn push_visible_layer(
    hwnd: HWND,
    meta: (isize, u32, u32, isize),
    state: &mut LayerEnumState,
) -> BOOL {
    let (hwnd_raw, pid, thread, ex) = meta;
    let Some(frame) = read_frame_bounds(hwnd) else {
        return 1;
    };
    let mut hit = RECT::default();
    // SAFETY: `hit`, `frame`, and `state.area` are valid `RECT` values.
    let intersects =
        unsafe { IntersectRect(&raw mut hit, &raw const frame, &raw const state.area) };
    if intersects == 0 || !intersects_uncovered(state, frame) {
        return 1;
    }
    let mut window = RECT::default();
    // SAFETY: `window` is valid stack storage.
    if unsafe { GetWindowRect(hwnd, &raw mut window) } == 0 || state.layers.len() >= MAX_WINDOWS {
        return BOOL::from(state.layers.len() < MAX_WINDOWS);
    }
    state.layers.push(WindowLayer {
        hwnd: hwnd_raw,
        window,
        visible: frame,
        from_wgc: false,
        pid,
        thread,
    });
    if (ex & EX_LAYERED_MASK) == 0 && !is_unredirected_tool_overlay(ex) {
        cover_opaque_layer(
            &mut state.uncovered,
            &mut state.coverage_overflow,
            rect_from_win32(frame),
            MAX_UNCOVERED_RECTS,
        );
    }
    BOOL::from(state.coverage_overflow || !state.uncovered.is_empty())
}

unsafe extern "system" fn collect_layer_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if lparam == 0 {
        return 0;
    }
    // SAFETY: `lparam` was created from `&mut LayerEnumState` in `collect_layers` for the duration of `EnumWindows`.
    let state = unsafe { &mut *(lparam as *mut LayerEnumState) };
    handle_layer(hwnd, state)
}
