//! Include from window.rs alongside `settings_win32`. The owner routes messages before `WM_VNOTCH_WAKE`.
use super::{Surface, tray_win32};
use crate::{
    Result,
    translation_models::{
        backend::{Answer, Backend, Input, Update, options},
        view::{Hit, Mode, Panel, Pose, View, choices, dropdown_rows},
    },
};
use std::{
    cell::Cell,
    io, ptr,
    sync::Arc,
    time::{Duration, Instant},
};
use vnotch_core::audio::InteractionCue;
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_core::{
    i18n::LocaleService,
    platform::{self, FullscreenType, TranslationClampRequest},
    settings::NotchSettings,
    translation::{self as tr, policy},
};
use vnotch_rust::{
    events::WM_VNOTCH_WAKE,
    sys::{
        m04::{desktop_probe as desktop, process_startup, win32_misc as win},
        m11::selection::{LEGACY_SELECTIONS, SelectionReaderHandle},
    },
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
        Graphics::Gdi::{AC_SRC_ALPHA, BLENDFUNCTION},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{
                GetCapture, ReleaseCapture, SetCapture, SetFocus, VK_A, VK_C, VK_CONTROL, VK_DOWN,
                VK_END, VK_ESCAPE, VK_HOME, VK_INSERT, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN,
                VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
            },
            WindowsAndMessaging::{
                CS_DBLCLKS, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
                GetCursorPos, GetWindowLongPtrW, GetWindowRect, HTCLIENT, HTTRANSPARENT, IDC_ARROW,
                IDC_HAND, IDC_IBEAM, IDC_SIZEALL, KillTimer, LoadCursorW, MSG, PostMessageW,
                RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOSIZE,
                SWP_NOZORDER, SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
                SetWindowPos, ShowWindow, ULW_ALPHA, UPDATELAYEREDWINDOWINFO,
                UpdateLayeredWindowIndirect, WM_APP, WM_CAPTURECHANGED, WM_CLOSE, WM_DISPLAYCHANGE,
                WM_DPICHANGED, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
                WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_SETCURSOR, WM_TIMER,
                WNDCLASSW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            },
        },
    },
    core::w,
};

pub enum Effect {
    Handled,
    SaveLanguages(String, String),
    ManageModels,
}

struct Watch {
    reader: Arc<SelectionReaderHandle>,
}

fn policy(hwnd: HWND, automatic: bool) -> String {
    serde_json::json!({"limit":tr::MAX_INPUT_CHARACTERS,"targetHwnd":hwnd as isize,
        "automaticWatching":automatic,"enableShiftHook":true,"allowSelf":false})
    .to_string()
}

impl Watch {
    fn start(hwnd: HWND, automatic: bool) -> Result<Self> {
        let reader = Arc::new(SelectionReaderHandle::create(&policy(hwnd, automatic))?);
        Ok(Self { reader })
    }
}

fn blocked(hwnd: isize, data: &NotchSettings) -> bool {
    if hwnd == 0 || win::get_foreground_window() != hwnd as i64 {
        return true;
    }
    if data.translation_ignore_fullscreen
        && desktop::fullscreen_detect_type(hwnd, 0, desktop::fullscreen_get_window_monitor(hwnd))
            != FullscreenType::None
    {
        return true;
    }
    let (_, pid) = win::get_window_thread_process_id(hwnd as i64);
    let Some((process, _)) = process_startup::resolve_process_name_and_exec_utf8(pid) else {
        return true;
    };
    let name = policy::normalize_app_name(&process);
    let excluded = policy::parse_apps_joined(&data.translation_excluded_apps);
    ["LogonUI", "CredentialUIBroker", "LockApp"]
        .into_iter()
        .chain(excluded.lines())
        .any(|x| name.eq_ignore_ascii_case(x))
}

fn inside_surface(bounds: RECT, dpi: u32, offset: i32, POINT { x, y }: POINT) -> bool {
    let margin = round_to_i32_ties_even((26. * f64::from(dpi) / 96.).round());
    x >= bounds.left + margin + offset
        && x < bounds.right - margin + offset
        && y >= bounds.top + margin
        && y < bounds.bottom - margin
}

const DISMISS: u32 = WM_APP + 1;
const DISPLAY_CHANGED: u32 = WM_APP + 2;
const CAPTURE_LOST: u32 = WM_APP + 3;
const FOCUS_LOST: u32 = WM_APP + 4;
const ANIM_TIMER: usize = 1;
const CARET_TIMER: usize = 2;
const IDLE_TIMER: usize = 3;
const CARET_BLINK_MS: u32 = 530;
const IDLE_CHECK_MS: u32 = 30_000;
const PREFIX_RESET_MS: u64 = 700;

thread_local! {
    static TRANSLATION_CURSOR: Cell<u8> = const { Cell::new(0) };
}

fn cursor_for_hit(hit: Option<Hit>) -> u8 {
    match hit {
        None => 0,
        Some(Hit::Output) => 2,
        Some(Hit::Drag) => 3,
        Some(_) => 1,
    }
}

fn cursor_resource(code: u8) -> *const u16 {
    match code {
        1 => IDC_HAND,
        2 => IDC_IBEAM,
        3 => IDC_SIZEALL,
        _ => IDC_ARROW,
    }
}

fn apply_cursor(code: u8) {
    if TRANSLATION_CURSOR.replace(code) != code {
        // SAFETY: Standard system cursor resource on the UI thread.
        unsafe {
            SetCursor(LoadCursorW(ptr::null_mut(), cursor_resource(code)));
        }
    }
}

#[derive(Default)]
struct IdleRelease {
    armed: bool,
    used: bool,
}

#[derive(Clone, Copy)]
struct ExpandMorph {
    started: Instant,
    start_scale: f64,
    start_offset: f64,
    start_opacity: f64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PointerRepaint {
    None,
    MovedOnly,
    Dirty,
}

fn accumulate_menu_wheel(remainder: &mut i32, delta: i32) -> i32 {
    let total = remainder.saturating_add(delta);
    let rows = total / 120;
    *remainder = total % 120;
    rows
}

fn upload_surface_subrect(surface: &mut Surface<()>, image: &image::RgbaImage) -> Result<SIZE> {
    let (width, height) = image.dimensions();
    let frame_size = SIZE {
        cx: i32::try_from(width)?,
        cy: i32::try_from(height)?,
    };
    if frame_size.cx > surface.size.cx || frame_size.cy > surface.size.cy {
        return Err("Layered surface capacity too small".into());
    }
    let dib_stride = usize::try_from(surface.size.cx)?;
    let total_bytes = dib_stride
        .checked_mul(usize::try_from(surface.size.cy)?)
        .and_then(|px| px.checked_mul(4))
        .ok_or("Layered surface overflow")?;
    // SAFETY: Surface::allocate created a top-down 32-bpp DIB of surface.size pixels on this UI thread.
    let dib = unsafe { std::slice::from_raw_parts_mut(surface.pixels, total_bytes) };
    let (source, _) = image.as_raw().as_chunks::<4>();
    let (dest, _) = dib.as_chunks_mut::<4>();
    let row_w = width as usize;
    for row in 0..height as usize {
        let src_row = &source[row * row_w..(row + 1) * row_w];
        let dst_row = &mut dest[row * dib_stride..row * dib_stride + row_w];
        for (src, dst) in src_row.iter().zip(dst_row.iter_mut()) {
            *dst = [src[2], src[1], src[0], src[3]];
        }
    }
    surface.damage = RECT {
        left: 0,
        top: 0,
        right: frame_size.cx,
        bottom: frame_size.cy,
    };
    Ok(frame_size)
}

fn present_surface_subrect(
    surface: &Surface<()>,
    hwnd: HWND,
    position: POINT,
    frame_size: SIZE,
) -> Result<()> {
    if frame_size.cx == surface.size.cx && frame_size.cy == surface.size.cy {
        return surface.show_at(hwnd, position, 255);
    }
    let blend = BLENDFUNCTION {
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA.to_le_bytes()[0],
        ..Default::default()
    };
    let origin = POINT::default();
    let info = UPDATELAYEREDWINDOWINFO {
        cbSize: u32::try_from(size_of::<UPDATELAYEREDWINDOWINFO>())?,
        pptDst: &raw const position,
        psize: &raw const frame_size,
        hdcSrc: surface.dc,
        pptSrc: &raw const origin,
        pblend: &raw const blend,
        dwFlags: ULW_ALPHA,
        prcDirty: &raw const surface.damage,
        ..Default::default()
    };
    // SAFETY: All pointers and the selected top-down DIB stay live for the synchronous call;
    // frame_size is bounded by surface.size and damage lies within frame_size.
    if unsafe { UpdateLayeredWindowIndirect(hwnd, &raw const info) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

#[derive(Default)]
struct PopupTrack {
    scroll_grab: Option<f64>,
    caret_column: Option<f64>,
    last_targets: Option<(f64, f64)>,
    menu_prefix: String,
    menu_prefix_at: Option<Instant>,
    loading_started: Option<Instant>,
    expand_morph: Option<ExpandMorph>,
    wheel_remainder: i32,
    tracking_leave: u8,
    stage: &'static str,
}

impl PopupTrack {
    fn new() -> Self {
        Self {
            stage: "translation.waitingElapsed",
            ..Self::default()
        }
    }

    fn reset(&mut self) {
        self.scroll_grab = None;
        self.caret_column = None;
        self.last_targets = None;
        self.menu_prefix.clear();
        self.menu_prefix_at = None;
        self.expand_morph = None;
        self.wheel_remainder = 0;
        self.tracking_leave = 0;
    }
}

unsafe fn nchittest(hwnd: HWND, l: LPARAM) -> Option<LRESULT> {
    let mut bounds = RECT::default();
    let point = super::unpack(l.cast_unsigned());
    // SAFETY: Caller invokes this from the popup WndProc on its UI thread.
    unsafe {
        let offset = i32::try_from(GetWindowLongPtrW(hwnd, GWLP_USERDATA)).unwrap_or_default();
        if GetWindowRect(hwnd, &raw mut bounds) != 0
            && !inside_surface(bounds, super::GetDpiForWindow(hwnd), offset, point)
        {
            return Some(HTTRANSPARENT as LRESULT);
        }
    }
    None
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Forward the original parameters. Close must be animated from the host pump.
    unsafe {
        match msg {
            WM_SETCURSOR if u32::try_from(l & 0xffff) == Ok(HTCLIENT) => {
                let res = cursor_resource(TRANSLATION_CURSOR.get());
                SetCursor(LoadCursorW(ptr::null_mut(), res));
                return 1;
            }
            WM_NCHITTEST => {
                if let Some(hit) = nchittest(hwnd, l) {
                    return hit;
                }
            }
            WM_CLOSE => {
                PostMessageW(hwnd, DISMISS, 0, 0);
                return 0;
            }
            WM_DPICHANGED | WM_DISPLAYCHANGE => {
                PostMessageW(hwnd, DISPLAY_CHANGED, 0, 0);
            }
            WM_CAPTURECHANGED => {
                PostMessageW(hwnd, CAPTURE_LOST, 0, 0);
            }
            WM_KILLFOCUS => {
                PostMessageW(hwnd, FOCUS_LOST, 0, 0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}
fn work_area(monitor: i64) -> Result<RECT> {
    let work = win::get_monitor_info(monitor)?.rcWork;
    Ok(RECT {
        left: work.left,
        top: work.top,
        right: work.right,
        bottom: work.bottom,
    })
}
fn create(owner: HWND) -> Result<HWND> {
    // SAFETY: Class strings are static, owner is a live UI-thread window.
    unsafe {
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            hInstance: GetModuleHandleW(ptr::null()),
            lpfnWndProc: Some(procedure),
            hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
            lpszClassName: w!("VNotchNativeTranslation"),
            ..Default::default()
        };
        if RegisterClassW(&raw const class) == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(1410) {
                return Err(err.into());
            }
        }
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.lpszClassName,
            w!("V-Notch"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            owner,
            ptr::null_mut(),
            class.hInstance,
            ptr::null(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        Ok(hwnd)
    }
}

pub struct Translation {
    hwnd: HWND,
    watch: Option<Watch>,
    backend: Backend,
    data: NotchSettings,
    locale: LocaleService,
    panel: Panel,
    view: Option<View>,
    surface: Option<Surface<()>>,
    frame_size: SIZE,
    work: RECT,
    position: POINT,
    placement: Option<(POINT, POINT, Instant)>,
    anchor: [f64; 4],
    dpi: u32,
    armed_timer_ms: Option<u32>,
    active: Option<u64>,
    selection: i64,
    foreground: isize,
    manual: bool,
    opened: Instant,
    started: Instant,
    exit: Option<(Instant, Pose)>,
    reveal: Instant,
    resize: Instant,
    expand: Instant,
    interaction: Instant,
    summary: Option<Answer>,
    drag: Option<(POINT, POINT)>,
    track: PopupTrack,
    reduced: bool,
    caret_timer: bool,
    idle: IdleRelease,
    replacing: Option<crossbeam_channel::Receiver<bool>>,
}

impl Drop for Translation {
    fn drop(&mut self) {
        self.stop_idle_release();
        self.backend.cancel();
        self.watch = None;
        // SAFETY: This type owns the HWND and stays on its creating thread.
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}

impl Translation {
    pub fn new(owner: HWND, data: &NotchSettings, reduced: bool) -> Result<Self> {
        let backend = Backend::new(crate::settings::profile_path()?)?;
        let hwnd = create(owner)?;
        super::apply_visibility(hwnd, data.invisible_mode);
        let mut host = Self::empty(hwnd, backend, data, reduced);
        host.apply_settings(data, reduced)?;
        Ok(host)
    }

    pub(super) fn apply_invisible(&self, enabled: bool) {
        super::apply_visibility(self.hwnd, enabled);
    }

    pub(super) fn unload_model(&mut self) {
        self.active = None;
        self.backend.unload_and_wait(Duration::from_millis(500));
        self.idle.used = false;
        self.stop_idle_release();
    }
    #[expect(
        clippy::too_many_lines,
        reason = "Host struct literal initializes all popup state fields"
    )]
    fn empty(hwnd: HWND, backend: Backend, data: &NotchSettings, reduced: bool) -> Self {
        let now = Instant::now();
        Self {
            backend,
            hwnd,
            data: data.clone(),
            locale: LocaleService::new(&[]),
            watch: None,
            panel: Panel::default(),
            view: None,
            surface: None,
            frame_size: SIZE::default(),
            work: RECT::default(),
            position: POINT::default(),
            placement: None,
            anchor: [0.; 4],
            dpi: 96,
            armed_timer_ms: None,
            active: None,
            selection: 0,
            foreground: 0,
            manual: false,
            opened: now,
            started: now,
            exit: None,
            reveal: now,
            resize: now,
            expand: now,
            interaction: now,
            summary: None,
            drag: None,
            track: PopupTrack::new(),
            reduced,
            caret_timer: false,
            idle: IdleRelease::default(),
            replacing: None,
        }
    }
    fn arm_idle_release(&mut self) {
        if !self.data.enable_live_translation
            || self.data.translation_model_idle_minutes <= 0
            || !self.idle.used
            || self.idle.armed
        {
            return;
        }
        // SAFETY: IDLE_TIMER is private to this owned popup HWND.
        if unsafe { SetTimer(self.hwnd, IDLE_TIMER, IDLE_CHECK_MS, None) } != 0 {
            self.idle.armed = true;
        }
    }

    fn stop_idle_release(&mut self) {
        if self.idle.armed {
            // SAFETY: IDLE_TIMER belongs to this owned popup HWND.
            unsafe { KillTimer(self.hwnd, IDLE_TIMER) };
            self.idle.armed = false;
        }
    }

    fn tick_idle(&mut self) {
        if self.backend.take_idle_released()
            || !self.data.enable_live_translation
            || self.data.translation_model_idle_minutes <= 0
        {
            self.idle.used = false;
            self.stop_idle_release();
            return;
        }
        let animating = self.exit.is_some()
            || self.view.is_some() && (!self.pose().is_resting() || self.placement.is_some());
        if !animating && self.active.is_none() {
            self.backend.release_idle();
        }
    }
    fn sync_watch(&mut self, data: &NotchSettings) -> Result<()> {
        if data.enable_live_translation {
            if let Some(watch) = &self.watch {
                watch
                    .reader
                    .set_options(&policy(self.hwnd, data.auto_live_translation))?;
            } else {
                self.watch = Some(Watch::start(self.hwnd, data.auto_live_translation)?);
            }
        } else {
            self.watch = None;
        }
        Ok(())
    }

    fn should_close(&self, data: &NotchSettings) -> bool {
        options(&self.data) != options(data)
            || self.data.translation_model_id != data.translation_model_id
            || self.data.enable_live_translation != data.enable_live_translation
            || self.data.auto_live_translation != data.auto_live_translation
            || self.data.translation_ignore_fullscreen != data.translation_ignore_fullscreen
            || self.data.translation_excluded_apps != data.translation_excluded_apps
            || self.data.enable_local_only_mode != data.enable_local_only_mode
            || self.data.enable_currency_conversion != data.enable_currency_conversion
            || self.data.translation_target_currency != data.translation_target_currency
    }

    fn relocalize(&mut self) {
        if self.panel.status_key.is_some() {
            self.panel.relocalize_status(&self.locale);
        } else if self.active.is_some() {
            self.update_timeout();
        } else if let Some(answer) = &self.panel.answer {
            let status = self.notes(answer).join(" · ");
            self.panel.status = status;
        }
    }

    fn reformat_output(&mut self) {
        if let Some(answer) = self.panel.answer.clone()
            && answer.conversion.is_none()
        {
            self.panel.output = self.formatted(answer.text, false);
            self.panel.reveals.clear();
            self.panel.reveal_time = 1.;
            self.panel.selection = None;
        }
    }

    pub fn apply_settings(&mut self, data: &NotchSettings, reduced: bool) -> Result<()> {
        let language = self.data.translation_source_language != data.translation_source_language
            || self.data.translation_target_language != data.translation_target_language;
        let format_changed = self.data.format_translation_text != data.format_translation_text;
        let close = self.should_close(data);
        let ui_language_changed = self.data.language != data.language;
        let invisible_changed = self.data.invisible_mode != data.invisible_mode;
        self.data = data.clone();
        self.reduced = reduced;
        self.track.expand_morph = self.track.expand_morph.filter(|_| !reduced);
        self.locale.set_language(&data.language);
        if invisible_changed {
            self.apply_invisible(data.invisible_mode);
        }
        if ui_language_changed {
            self.relocalize();
        }
        if close {
            self.dismiss()?;
            self.unload_model();
        }
        self.sync_watch(data)?;
        if !close && self.view.is_some() {
            if language && !self.panel.is_compact() {
                self.request(false)?;
            } else if format_changed {
                self.reformat_output();
            }
            self.paint(true)?;
        }
        Ok(())
    }
    pub fn model_changed(&mut self) -> Result<()> {
        self.unload_model();
        self.dismiss()
    }

    pub fn prepare_model(&mut self, ensure_vulkan: bool) -> Result<()> {
        if self.active.is_none() {
            self.backend.prepare(&self.data, ensure_vulkan)?;
            self.idle.used = true;
            self.arm_idle_release();
        }
        Ok(())
    }

    /// Forward the coordinates of `MainView`'s existing `RawLeftClick` before dismissing its menus.
    pub fn outside_click(&mut self, x: i32, y: i32) -> Result<()> {
        if self.drag.is_none()
            && self.track.scroll_grab.is_none()
            && self.surface.is_some()
            && self.frame_size.cx > 0
            && self.frame_size.cy > 0
            && !inside_surface(
                RECT {
                    left: self.position.x,
                    top: self.position.y,
                    right: self.position.x + self.frame_size.cx,
                    bottom: self.position.y + self.frame_size.cy,
                },
                self.dpi,
                round_to_i32_ties_even((self.pose().offset * f64::from(self.dpi) / 96.).round()),
                POINT { x, y },
            )
        {
            self.dismiss()?;
        }
        Ok(())
    }
    pub fn open_clipboard(&mut self) -> Result<()> {
        if let Ok(text) = tray_win32::paste(self.hwnd) {
            self.open_text(&text)
        } else {
            self.open_text("")?;
            self.panel.status(&self.locale, "translation.clipboardBusy");
            self.paint(true)
        }
    }
    pub fn open_text(&mut self, text: &str) -> Result<()> {
        let mut p = POINT::default();
        // SAFETY: User32 fills a stack-local POINT.
        if unsafe { GetCursorPos(&raw mut p) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.show(
            Input::text(text),
            [f64::from(p.x), f64::from(p.y), 1., 1.],
            (0, false, true),
        )
    }

    fn create_view(&mut self, anchor: [f64; 4]) -> Result<()> {
        let x = round_to_i32_ties_even((anchor[0] + (anchor[2] - 1.).max(0.)).trunc());
        let y = round_to_i32_ties_even((anchor[1] + (anchor[3] - 1.).max(0.)).trunc());
        let monitor = win::monitor_from_point(x, y, 2);
        self.work = work_area(monitor)?;
        self.dpi = win::get_dpi_for_monitor(monitor, 0)?.0;
        self.view = Some(View::new(self.dpi)?);
        Ok(())
    }

    fn present_popup(&mut self, id: i64) {
        // SAFETY: The popup is owned on this thread. Selection previews preserve the foreground app.
        unsafe {
            ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            if id == 0 {
                SetForegroundWindow(self.hwnd);
                SetFocus(self.hwnd);
                self.panel.focus = Some(Hit::Summary);
            }
        }
    }

    fn release_capture(&self) {
        // SAFETY: Never release capture held by another control.
        unsafe {
            if GetCapture() == self.hwnd {
                ReleaseCapture();
            }
        }
    }

    fn clamp_scrolls(&mut self) {
        let Some((overflow, original_overflow)) = self
            .view
            .as_ref()
            .map(|v| (v.layout.overflow, v.layout.original_overflow))
        else {
            return;
        };
        self.panel.scroll = self.panel.scroll.clamp(0.0, overflow);
        self.panel.original_scroll = self.panel.original_scroll.clamp(0.0, original_overflow);
        if let Some((side, idx)) = self.panel.menu {
            let total = self.menu_items(side).len();
            let count = self.visible_menu_rows(total);
            self.panel.menu_scroll = self.panel.menu_scroll.min(total.saturating_sub(count));
            self.panel.menu = Some((side, idx.min(total.saturating_sub(1))));
        }
    }

    fn reset_popup_state(&mut self) {
        self.release_capture();
        self.stop_caret();
        self.backend.cancel();
        self.surface = None;
        self.frame_size = SIZE::default();
        self.placement = None;
        self.replacing = None;
        self.drag = None;
        self.track.reset();
        self.summary = None;
        self.active = None;
        self.exit = None;
    }

    fn start_show_content(&mut self, mode: Mode) -> Result<()> {
        if mode == Mode::Compact {
            self.panel.status(&self.locale, "translation.summaryPrompt");
        } else if self.panel.input.text.is_empty() {
            self.panel.status(&self.locale, "translation.noSelection");
        } else {
            self.request(false)?;
        }
        Ok(())
    }

    fn show(
        &mut self,
        input: Input,
        anchor: [f64; 4],
        (id, editable, manual): (i64, bool, bool),
    ) -> Result<()> {
        self.reset_popup_state();
        self.selection = id;
        self.manual = manual;
        self.foreground = isize::try_from(win::get_foreground_window())?;
        self.anchor = anchor;
        let mode = if manual || self.data.auto_live_translation {
            Mode::Expanded
        } else {
            Mode::Compact
        };
        self.panel = Panel {
            mode,
            input,
            editable,
            number_only: true,
            expand_time: 1.,
            reveal_time: 1.,
            ..Panel::default()
        };
        self.create_view(anchor)?;
        self.start_show_content(mode)?;
        let now = Instant::now();
        self.opened = now;
        self.track.loading_started = Some(now);
        self.interaction = now;
        self.paint(true)?;
        self.present_popup(id);
        Ok(())
    }

    fn chip_surface_size(&self) -> (f64, f64) {
        let scale = f64::from(self.dpi) / 96.;
        self.view.as_ref().map_or((130., 64.), |view| {
            (
                (f64::from(view.image.width()) / scale - 52.).max(1.),
                (f64::from(view.image.height()) / scale - 52.).max(1.),
            )
        })
    }

    fn arm_expand_morph(&mut self, start_pose: Pose, (start_w, start_h): (f64, f64)) -> Result<()> {
        let limits = self.layout_limits()?;
        let scale = f64::from(self.dpi) / 96.;
        let (end_w, end_h) = if let Some(view) = &mut self.view {
            view.draw(&self.panel, (&self.data, &self.locale), limits)?;
            (
                (f64::from(view.image.width()) / scale - 52.).max(1.),
                (f64::from(view.image.height()) / scale - 52.).max(1.),
            )
        } else {
            (484., 220.)
        };
        let start_scale = (start_w / end_w).max(start_h / end_h).clamp(0.32, 0.85);
        if self.reduced {
            self.track.expand_morph = None;
            self.opened = Instant::now()
                .checked_sub(Duration::from_secs(1))
                .unwrap_or_else(Instant::now);
        } else {
            self.track.expand_morph = Some(ExpandMorph {
                started: Instant::now(),
                start_scale,
                start_offset: start_pose.offset,
                start_opacity: start_pose.opacity,
            });
        }
        Ok(())
    }

    fn expand_from_chip(&mut self) -> Result<()> {
        if !self.panel.is_compact() {
            return Ok(());
        }
        let start_pose = self.pose();
        let start_size = self.chip_surface_size();
        self.panel.mode = Mode::Expanded;
        self.panel.hover = None;
        self.panel.pressed = None;
        self.panel.focus = Some(Hit::Summary);
        self.panel.interaction.clear_overlays();
        self.placement = None;
        self.track.last_targets = None;
        if self.panel.input.text.is_empty() {
            self.panel.status(&self.locale, "translation.noSelection");
        } else {
            self.request(false)?;
        }
        self.arm_expand_morph(start_pose, start_size)?;
        self.paint(true)
    }
    fn summary_input(&mut self) -> Answer {
        let candidate = self.summary.clone().or_else(|| {
            self.panel
                .answer
                .clone()
                .filter(|answer| answer.conversion.is_none())
        });
        let mut source = match candidate {
            Some(answer) if !answer.truncated => answer,
            other => {
                let target = other
                    .as_ref()
                    .map_or(self.data.translation_target_language.as_str(), |answer| {
                        answer.target.as_str()
                    });
                Answer::new(
                    self.panel.input.text.clone(),
                    &self.data.translation_source_language,
                    target,
                )
            }
        };
        source.truncated |= self.panel.input.truncated;
        self.summary = Some(source.clone());
        source
    }

    fn begin_request_loading(&mut self, summary: bool) {
        self.panel.scroll = 0.;
        self.track.scroll_grab = None;
        self.panel.activity.summarizing = summary;
        let key = if summary {
            "translation.summaryWorking"
        } else {
            "translation.working"
        };
        self.panel.status(&self.locale, key);
        self.track.stage = "translation.waitingElapsed";
        let now = Instant::now();
        self.started = now;
        self.track.loading_started = Some(now);
        self.panel.loading_time = 0.;
    }

    fn request(&mut self, summary: bool) -> Result<()> {
        let mut input = self.panel.input.clone();
        if summary {
            let source = self.summary_input();
            if source.text.trim().is_empty() {
                self.panel
                    .status(&self.locale, "translation.summaryNoSelection");
                return Ok(());
            }
            input.summary = Some(source);
        } else {
            self.summary = None;
        }
        self.begin_request_loading(summary);
        self.active = Some(self.backend.submit(&self.data, input)?);
        self.idle.used = true;
        self.arm_idle_release();
        Ok(())
    }
    fn pose(&self) -> Pose {
        if let Some((when, start)) = self.exit {
            return start.exit(if self.reduced {
                1.
            } else {
                when.elapsed().as_secs_f64() / 0.14
            });
        }
        if let Some(morph) = self.track.expand_morph {
            let elapsed = if self.reduced {
                0.36
            } else {
                morph.started.elapsed().as_secs_f64()
            };
            return Pose::expand(
                (morph.start_scale, morph.start_offset, morph.start_opacity),
                elapsed,
            );
        }
        Pose::enter(if self.reduced {
            1.
        } else {
            self.opened.elapsed().as_secs_f64() / 0.26
        })
    }
    fn clear_dismiss_state(&mut self) {
        self.release_capture();
        self.stop_caret();
        self.backend.cancel();
        self.selection = 0;
        self.active = None;
        self.replacing = None;
        self.drag = None;
        self.track.scroll_grab = None;
        self.track.menu_prefix.clear();
        self.track.menu_prefix_at = None;
        self.panel.menu = None;
        self.panel.last_menu = None;
        self.panel.hover = None;
        self.panel.focus = None;
        self.panel.pressed = None;
        self.panel.interaction.clear_overlays();
        apply_cursor(0);
    }

    pub(super) fn dismiss(&mut self) -> Result<()> {
        if self.view.is_none() || self.exit.is_some() {
            return Ok(());
        }
        let start = self.pose();
        self.track.expand_morph = None;
        self.clear_dismiss_state();
        if !self.reduced {
            let limits = self.layout_limits()?;
            if let Some(view) = &mut self.view {
                self.panel.scroll_animation = None;
                view.draw(&self.panel, (&self.data, &self.locale), limits)?;
            }
        }
        self.exit = Some((Instant::now(), start));
        self.paint(false)
    }
    fn update_interaction(&mut self) {
        let now = Instant::now();
        let dt = now.duration_since(self.interaction).as_secs_f64().min(0.05);
        self.interaction = now;
        if let Some(menu) = self.panel.menu {
            self.panel.last_menu = Some(menu);
        }
        let controls = [
            self.panel.hover,
            self.panel.focus,
            self.panel.pressed,
            self.panel.menu.map(|(hit, _)| hit),
        ];
        self.panel.interaction.sync(controls, dt, self.reduced);
        if let Some((_, index)) = &mut self.panel.menu {
            if let Some(Hit::Choice(i)) = self.panel.hover {
                *index = i;
            }
            let row = *index;
            self.panel.last_menu = self.panel.menu;
            self.panel.interaction.track_menu_row(row, self.reduced);
        }
        if self.panel.menu.is_none()
            && let Some((hit, _)) = self.panel.last_menu
            && self.panel.interaction.menu(hit) <= 1e-3
        {
            self.panel.last_menu = None;
        }
    }

    fn hide(&mut self) {
        self.release_capture();
        // SAFETY: Both animation and caret timers are private to this owned popup HWND.
        unsafe {
            KillTimer(self.hwnd, ANIM_TIMER);
            KillTimer(self.hwnd, CARET_TIMER);
            ShowWindow(self.hwnd, SW_HIDE);
        }
        self.armed_timer_ms = None;
        self.caret_timer = false;
        self.drag = None;
        self.surface = None;
        self.frame_size = SIZE::default();
        if let Some(view) = &mut self.view {
            view.clear_private_cache();
        }
        self.view = None;
        self.panel = Panel::default();
        self.summary = None;
        self.exit = None;
        self.track.reset();
        apply_cursor(0);
        vnotch_rust::sys::memory::trim_working_set_debounced();
    }

    fn layout_limits(&self) -> Result<(f64, f64)> {
        let scale = f64::from(self.dpi) / 96.;
        let work = self.work;
        let max_height =
            platform::compute_translation_popup_limits(f64::from(work.bottom - work.top), scale)?.0;
        Ok((
            (f64::from(work.right - work.left) / scale - 16.).max(100.),
            max_height,
        ))
    }

    fn sync_height_morph(&mut self, now: Instant, initial: bool) -> Result<()> {
        let limits = self.layout_limits()?;
        let Some(view) = &mut self.view else {
            return Ok(());
        };
        let next = view.measure_targets(&self.panel, &self.locale, limits)?;
        if initial || self.track.last_targets.is_none() {
            self.track.last_targets = Some(next);
            self.panel.height_from = None;
            self.panel.resize_time = 1.0;
            return Ok(());
        }
        if let Some(prev) = self.track.last_targets
            && ((prev.0 - next.0).abs() > 0.1 || (prev.1 - next.1).abs() > 0.1)
        {
            if self.reduced {
                self.panel.height_from = None;
                self.panel.resize_time = 1.0;
            } else {
                self.panel.height_from = Some(view.layout.heights);
                self.resize = now;
                self.panel.resize_time = 0.0;
            }
            self.track.last_targets = Some(next);
        }
        self.panel.resize_time = if self.reduced {
            1.0
        } else {
            now.duration_since(self.resize).as_secs_f64()
        };
        if self.panel.resize_time >= 0.22 {
            self.panel.height_from = None;
        }
        Ok(())
    }

    fn redraw(&mut self, pose: Pose, (dirty, initial): (bool, bool)) -> Result<()> {
        if self.exit.is_some() || (!dirty && !initial) {
            return Ok(());
        }
        self.sync_height_morph(Instant::now(), initial)?;
        let limits = self.layout_limits()?;
        let Some(view) = &mut self.view else {
            return Ok(());
        };
        self.panel.scroll_animation =
            (!self.reduced && !initial && pose.opacity >= 1.).then(std::time::Instant::now);
        view.draw(&self.panel, (&self.data, &self.locale), limits)?;
        self.clamp_scrolls();
        Ok(())
    }

    fn place(&mut self, (width, height): (u32, u32), target_height: i32, initial: bool) {
        let work = self.work;
        if initial {
            let (x, y) = platform::clamp_translation_placement(TranslationClampRequest {
                sel_left: self.anchor[0],
                sel_top: self.anchor[1],
                sel_bottom: self.anchor[1] + self.anchor[3],
                work_left: work.left.into(),
                work_top: work.top.into(),
                work_right: work.right.into(),
                work_bottom: work.bottom.into(),
                width: width.into(),
                height: height.into(),
            });
            self.position = POINT {
                x: round_to_i32_ties_even(x.round()),
                y: round_to_i32_ties_even(y.round()),
            };
        }
        if self.drag.is_none() && self.exit.is_none() {
            let target = POINT {
                x: self.position.x.clamp(
                    work.left,
                    (work.right - i32::try_from(width).unwrap_or(i32::MAX)).max(work.left),
                ),
                y: self
                    .position
                    .y
                    .clamp(work.top, (work.bottom - target_height).max(work.top)),
            };
            self.slide(target, initial);
        }
    }

    fn slide(&mut self, target: POINT, initial: bool) {
        if initial || self.reduced {
            self.position = target;
            self.placement = None;
        } else if (target.x, target.y) == (self.position.x, self.position.y) {
            self.placement = None;
        } else {
            let now = Instant::now();
            if self
                .placement
                .is_none_or(|(_, end, _)| (end.x, end.y) != (target.x, target.y))
            {
                self.placement = Some((self.position, target, now));
            }
            if let Some((from, end, start)) = self.placement {
                let remaining = (1. - now.duration_since(start).as_secs_f64() / 0.22)
                    .max(0.)
                    .powi(3);
                self.position.x =
                    end.x + round_to_i32_ties_even((f64::from(from.x - end.x) * remaining).round());
                self.position.y =
                    end.y + round_to_i32_ties_even((f64::from(from.y - end.y) * remaining).round());
                if remaining == 0. {
                    self.placement = None;
                }
            }
        }
    }

    fn upload(&mut self, pose: Pose) -> Result<()> {
        let view = self.view.as_mut().ok_or("translation.failed")?;
        let scale = f64::from(self.dpi) / 96.;
        let surface = self.surface.as_mut().ok_or("translation.failed")?;
        let image = view.presented_ref(pose);
        let frame_size = upload_surface_subrect(surface, image)?;
        self.frame_size = frame_size;
        // SAFETY: This class reserves GWLP_USERDATA for a signed slide offset, never a pointer.
        unsafe {
            SetWindowLongPtrW(
                self.hwnd,
                GWLP_USERDATA,
                isize::try_from(round_to_i32_ties_even((pose.offset * scale).round()))?,
            );
        }
        present_surface_subrect(surface, self.hwnd, self.position, frame_size)?;
        Ok(())
    }

    fn reposition_window(&self) -> Result<()> {
        // SAFETY: This class reserves GWLP_USERDATA for a signed slide offset, never a pointer.
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            if SetWindowPos(
                self.hwnd,
                ptr::null_mut(),
                self.position.x,
                self.position.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            ) == 0
            {
                return Err(io::Error::last_os_error().into());
            }
        }
        Ok(())
    }

    fn needs_animation(&self, pose: Pose, fading: bool) -> bool {
        self.exit.is_some()
            || !pose.is_resting()
            || !self.reduced
                && ((!self.panel.reveals.is_empty() && self.panel.reveal_time < 0.31)
                    || self.placement.is_some()
                    || fading
                    || self.panel.height_from.is_some()
                    || self.panel.expand_time < 0.26
                    || self.panel.interaction.running()
                    || self.panel.activity.busy)
    }

    fn caret_active(&self) -> bool {
        self.view.is_some()
            && self.exit.is_none()
            && self.panel.focus == Some(Hit::Output)
            && matches!(self.panel.selection, Some((a, b)) if a == b)
    }

    fn sync_caret_timer(&mut self) -> Result<()> {
        if self.caret_active() {
            if !self.caret_timer {
                self.reset_caret()?;
            }
        } else {
            self.stop_caret();
        }
        Ok(())
    }

    fn reset_caret(&mut self) -> Result<()> {
        self.panel.interaction.caret_visible = true;
        // SAFETY: CARET_TIMER is private to this owned popup HWND.
        if unsafe { SetTimer(self.hwnd, CARET_TIMER, CARET_BLINK_MS, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.caret_timer = true;
        Ok(())
    }

    fn stop_caret(&mut self) {
        self.panel.interaction.caret_visible = false;
        if self.caret_timer {
            // SAFETY: CARET_TIMER is private to this owned popup HWND.
            unsafe { KillTimer(self.hwnd, CARET_TIMER) };
            self.caret_timer = false;
        }
    }

    fn tick_caret(&mut self) -> Result<()> {
        if !self.caret_active() {
            self.stop_caret();
            return Ok(());
        }
        self.panel.interaction.caret_visible = !self.panel.interaction.caret_visible;
        self.paint(true)
    }

    fn schedule(&mut self, pose: Pose, fading: bool) -> Result<()> {
        let animate = self.needs_animation(pose, fading);
        let desired = if animate {
            let fps = super::frame_clock::dialog_fps(&self.data, None).max(1);
            Some((1000 / fps).max(1))
        } else if self.active.is_some() || self.replacing.is_some() {
            Some(40)
        } else {
            None
        };
        if desired != self.armed_timer_ms {
            // SAFETY: The message pump dispatches WM_TIMER only for this window and timer ID.
            unsafe {
                if let Some(ms) = desired {
                    if SetTimer(self.hwnd, ANIM_TIMER, ms, None) == 0 {
                        return Err(io::Error::last_os_error().into());
                    }
                } else {
                    KillTimer(self.hwnd, ANIM_TIMER);
                }
            }
            self.armed_timer_ms = desired;
        }
        self.sync_caret_timer()
    }

    fn ensure_surface(&mut self, size: SIZE, target_height: i32, scale: f64) -> Result<bool> {
        let fits = self.surface.as_ref().is_some_and(|s| {
            s.size.cx >= size.cx && s.size.cy >= size.cy && (s.scale - scale).abs() <= f64::EPSILON
        });
        if fits {
            return Ok(false);
        }
        let (prev_width, prev_height) = self
            .surface
            .as_ref()
            .filter(|s| (s.scale - scale).abs() <= f64::EPSILON)
            .map_or((0, 0), |s| (s.size.cx, s.size.cy));
        let alloc = SIZE {
            cx: size.cx.max(prev_width).max(1),
            cy: size.cy.max(target_height).max(prev_height).max(1),
        };
        self.surface = Some(Surface::allocate_surface((), alloc, self.dpi)?);
        Ok(true)
    }

    fn paint(&mut self, dirty: bool) -> Result<()> {
        self.update_interaction();
        let pose = self.pose();
        let initial = self.surface.is_none();
        if self.exit.is_some() && pose.opacity <= 0. {
            self.hide();
            return Ok(());
        }
        self.redraw(pose, (dirty, initial))?;
        let Some(view) = &self.view else {
            return Ok(());
        };
        let scale = f64::from(self.dpi) / 96.;
        let width = view.image.width();
        let height = view.image.height();
        let size = SIZE {
            cx: i32::try_from(width)?,
            cy: i32::try_from(height)?,
        };
        let fading = view.layout.fading;
        let target_height = round_to_i32_ties_even((view.layout.target_height * scale).round());
        let reallocated = self.ensure_surface(size, target_height, scale)?;
        self.place((width, height), target_height, initial);
        let needs_upload =
            dirty || initial || reallocated || !pose.is_resting() || self.exit.is_some();
        if needs_upload {
            self.upload(pose)?;
        } else {
            self.reposition_window()?;
        }
        self.schedule(pose, fading)
    }

    fn preview(&mut self, text: String, now: Instant) {
        self.track.stage = "translation.workingElapsed";
        if self.panel.streaming_size.is_none() {
            let long = self.panel.activity.summarizing
                || text.encode_utf16().count() >= 400
                || text.matches('\n').count() >= 5
                || self.panel.input.text.encode_utf16().count() >= 320
                || self.panel.input.text.matches('\n').count() >= 4;
            self.panel.streaming_size = Some(if long { 15. } else { 19. });
        }
        self.reveal_text(self.formatted(text, true), now);
    }

    fn updates(&mut self, now: Instant) -> bool {
        let mut changed = false;
        while let Ok((id, event)) = self.backend.events.try_recv() {
            if self.active != Some(id) {
                continue;
            }
            match event {
                Update::Ready => {}
                Update::Stage(key) => self.track.stage = key,
                Update::Currencies(a, b) => {
                    self.panel.input.currencies = Some((a, b));
                    changed = true;
                }
                Update::Preview(text) => {
                    self.preview(text, now);
                    changed = true;
                }
                Update::Error(key) => {
                    self.active = None;
                    self.panel.status(&self.locale, &key);
                    changed = true;
                }
                Update::Done(answer) => {
                    self.active = None;
                    self.finish(*answer, now);
                    changed = true;
                }
            }
        }
        changed
    }

    fn update_timeout(&mut self) -> bool {
        let mut changed = false;
        if self.active.is_some() {
            let seconds = self.started.elapsed().as_secs();
            if seconds >= u64::from(self.data.translation_timeout_seconds.max(1).unsigned_abs()) {
                self.active = None;
                self.backend.cancel();
                self.panel.status(&self.locale, "translation.timedOut");
                changed = true;
            } else if seconds > 0 {
                let status = self
                    .locale
                    .get(self.track.stage)
                    .replace("{0}", &seconds.to_string());
                changed |= self.panel.status != status;
                self.panel.status = status;
                self.panel.status_key = None;
            }
        }
        changed
    }

    fn update_times(&mut self, now: Instant) {
        let reduced = self.reduced;
        let elapsed = |start: Instant| {
            if reduced {
                1.
            } else {
                now.duration_since(start).as_secs_f64()
            }
        };
        self.panel.loading_time = if self.reduced {
            0.
        } else {
            self.track.loading_started.map_or(0., |start| {
                now.saturating_duration_since(start).as_secs_f64()
            })
        };
        self.panel.expand_time = elapsed(self.expand);
        self.panel.reveal_time = if self.panel.reveals.is_empty() {
            1.
        } else {
            elapsed(self.reveal)
        };
    }

    fn tick(&mut self) -> Result<()> {
        if self.exit.is_some() || !self.pose().is_resting() {
            return self.paint(false);
        }
        self.track.expand_morph = None;
        let now = Instant::now();
        let mut changed = false;
        if let Some(rx) = &self.replacing {
            match rx.try_recv() {
                Ok(true) => return self.dismiss(),
                Ok(false) | Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    self.replacing = None;
                    changed = true;
                    self.panel
                        .status(&self.locale, "translation.replaceUnavailable");
                }
                Err(crossbeam_channel::TryRecvError::Empty) => {}
            }
        }
        changed |= self.updates(now);
        changed |= self.update_timeout();
        // With motion disabled the timer only polls the background receivers.
        if self.reduced && !changed {
            return Ok(());
        }
        self.update_times(now);
        self.paint(true)
    }

    fn reveal_text(&mut self, text: String, now: Instant) {
        if self.panel.output == text {
            return;
        }
        let elapsed = now.duration_since(self.reveal).as_secs_f64();
        self.panel.reveal(text, elapsed, !self.panel.activity.busy);
        self.reveal = now;
    }

    fn notes(&self, answer: &Answer) -> Vec<String> {
        let loc = |key: &str| self.locale.get(key);
        let mut notes = Vec::new();
        if answer.summary {
            notes.push(loc("translation.summaryReady"));
        }
        if !answer.preserved.dates {
            notes.push(loc("translation.checkDates"));
        } else if !answer.preserved.literals {
            notes.push(loc("translation.checkFacts"));
        }
        if answer.fallback {
            notes.push(loc("translation.cpuFallback"));
        }
        if let Some(c) = &answer.conversion {
            notes.push(c.rate.as_ref().map_or_else(
                || loc("translation.currencySame"),
                |r| {
                    loc("translation.currencyRate")
                        .replace("{0}", &r.date)
                        .replace("{1}", &r.base)
                        .replace("{2}", r.rate.get())
                        .replace("{3}", &r.quote)
                },
            ));
            if c.cached {
                notes.push(loc("translation.currencyCached"));
            }
            if c.assumed {
                notes.push(loc("translation.currencyAssumed").replace("{0}", &c.source));
            }
        }
        notes
    }

    fn finish(&mut self, answer: Answer, now: Instant) {
        let notes = self.notes(&answer);
        if answer.conversion.is_none() {
            self.panel.input.currencies = None;
            if !answer.summary && !answer.truncated {
                self.summary = Some(answer.clone());
            }
        }
        self.panel.activity.busy = false;
        self.panel.status = notes.join(" · ");
        self.panel.status_key = None;
        let text = if answer.conversion.is_none() {
            self.formatted(answer.text.clone(), false)
        } else {
            answer.text.clone()
        };
        self.panel.scroll = 0.;
        self.reveal_text(text, now);
        self.panel.answer = Some(answer);
    }

    fn formatted(&self, text: String, preview: bool) -> String {
        if !self.data.format_translation_text {
            return text;
        }
        if tr::structured::has_markdown(&text) {
            return crate::translation_models::view::markdown_text(&text, preview).unwrap_or_else(
                |_| {
                    crate::media::report(format_args!("Translation: invalid markdown layout"));
                    text
                },
            );
        }
        if preview {
            text
        } else {
            tr::format_text(&text)
        }
    }

    fn handle_empty_selection(&mut self, fg: isize, manual: bool) -> Result<()> {
        if self.manual && self.foreground == fg && self.view.is_some() && self.exit.is_none() {
            return Ok(());
        }
        if manual {
            self.open_text("")
        } else {
            self.dismiss()
        }
    }

    fn same_selection(&self, fg: isize, rect: [f64; 4], (input, editable): (&Input, bool)) -> bool {
        self.foreground == fg
            && self.view.is_some()
            && self.exit.is_none()
            && crate::canvas::same_rect(self.anchor, rect)
            && self.panel.input.text == input.text
            && self.panel.input.truncated == input.truncated
            && self.panel.editable == editable
    }

    fn observe(&mut self, event: &serde_json::Value, fg: isize, manual: bool) -> Result<()> {
        if event["protected_input"] != false || blocked(fg, &self.data) {
            self.dismiss()?;
            return Ok(());
        }
        let id = event["selection_id"].as_i64().unwrap_or(0);
        let text = event["text"].as_str().unwrap_or("");
        if id == 0 || text.is_empty() {
            return self.handle_empty_selection(fg, manual);
        }
        if !LEGACY_SELECTIONS
            .acquire(id)
            .is_some_and(|entry| entry.source_window() == fg && entry.text == text)
        {
            return Ok(());
        }
        let rect: [f64; 4] = serde_json::from_value(event["bounds"].clone())?;
        let mut input = Input::text(text);
        input.truncated |= event["truncated"] == true;
        let editable = event["editable"] == true;
        if self.same_selection(fg, rect, (&input, editable)) {
            self.selection = id;
            if (manual || self.data.auto_live_translation) && self.panel.is_compact() {
                self.expand_from_chip()?;
            }
            return Ok(());
        }
        self.surface = None;
        self.frame_size = SIZE::default();
        self.show(input, rect, (id, editable, manual))
    }

    fn on_watch(&mut self) -> Result<()> {
        let Some(watch) = &self.watch else {
            return Ok(());
        };
        let events: Vec<serde_json::Value> =
            serde_json::from_slice(&watch.reader.drain_events_json(256)?)?;
        for event in events {
            let fg = isize::try_from(win::get_foreground_window())?;
            if fg == self.hwnd as isize {
                continue;
            }
            let manual = event["manual_version"].as_u64().is_some();
            match event["kind"].as_str() {
                Some("manualSelectionUnavailable")
                    if event["window_hwnd"].as_i64() == Some(fg as i64)
                        && !blocked(fg, &self.data) =>
                {
                    if !self.manual || self.foreground != fg || self.view.is_none() {
                        self.open_text("")?;
                    }
                }
                Some("selectionObserved") => {
                    self.observe(&event, fg, manual)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn copy(&mut self, selection: bool) {
        if let Some(text) = self.panel.copy(selection) {
            let mut payload = crate::tray_store::Payload::default();
            payload.private = true;
            payload.text.push_str(text);
            let key = if tray_win32::copy(self.hwnd, &payload).is_err() {
                "translation.clipboardBusy"
            } else if self.panel.answer.as_ref().is_some_and(|a| a.summary) {
                "translation.summaryCopied"
            } else {
                "translation.copied"
            };
            self.panel.status = self.locale.get(key);
            self.panel.status_key = Some(key.to_owned());
        }
    }

    fn replace(&mut self) -> Result<()> {
        if self.panel.can_replace()
            && let (Some(watch), Some(text)) = (&self.watch, self.panel.copy(false))
        {
            let reader = watch.reader.clone();
            let id = self.selection;
            if !LEGACY_SELECTIONS.acquire(id).is_some_and(|entry| {
                entry.source_window() == self.foreground
                    && entry.text == self.panel.input.text
                    && !entry.truncated
                    && entry.editable
            }) {
                self.panel.editable = false;
                self.panel
                    .status(&self.locale, "translation.replaceUnavailable");
                return Ok(());
            }
            let output = text.to_owned();
            let (tx, rx) = crossbeam_channel::bounded(1);
            std::thread::Builder::new()
                .name("translation-replace".into())
                .spawn(move || {
                    let _ = tx.send(reader.request_replace(id, output).unwrap_or(false));
                })?;
            self.replacing = Some(rx);
            self.panel.editable = false;
        }
        Ok(())
    }

    fn menu_items(&self, hit: Hit) -> Vec<(String, String)> {
        choices(hit, self.panel.input.currencies.is_some(), &self.locale)
    }

    fn visible_menu_rows(&self, total: usize) -> usize {
        let max_h = self.layout_limits().map_or(900.0, |(_, height)| height);
        dropdown_rows(total, max_h)
    }

    fn sync_menu_scroll(&mut self, index: usize, total: usize) {
        let count = self.visible_menu_rows(total);
        let max_first = total.saturating_sub(count);
        if index < self.panel.menu_scroll {
            self.panel.menu_scroll = index;
        } else if index >= self.panel.menu_scroll + count {
            self.panel.menu_scroll = index + 1 - count;
        }
        self.panel.menu_scroll = self.panel.menu_scroll.min(max_first);
    }

    fn open_menu(&mut self, hit: Hit) {
        self.open_menu_mode(hit, false);
    }

    fn open_menu_mode(&mut self, hit: Hit, keyboard: bool) {
        let current = match (&self.panel.input.currencies, hit) {
            (Some((from, _)), Hit::Source) => from,
            (Some((_, to)), _) => to,
            (_, Hit::Source) => &self.data.translation_source_language,
            _ => &self.data.translation_target_language,
        };
        let items = self.menu_items(hit);
        let index = items
            .iter()
            .position(|(code, _)| code == current)
            .unwrap_or(0);
        let count = self.visible_menu_rows(items.len());
        self.panel.menu_scroll = index
            .saturating_sub(count / 2)
            .min(items.len().saturating_sub(count));
        self.track.menu_prefix.clear();
        self.track.menu_prefix_at = None;
        self.panel.menu = Some((hit, index));
        self.panel.last_menu = self.panel.menu;
        self.panel
            .interaction
            .open_menu(hit, index, self.reduced || keyboard);
    }

    fn choose_currency(&mut self, side: Hit, code: String) -> Result<()> {
        let Some((from, to)) = &mut self.panel.input.currencies else {
            return Ok(());
        };
        if side == Hit::Source {
            *from = code;
        } else {
            *to = code;
        }
        if side == Hit::Target && to.is_empty() {
            self.backend.cancel();
            self.active = None;
            self.panel.answer = None;
            self.panel
                .status(&self.locale, "translation.currencyChoose");
            return Ok(());
        }
        self.request(false)
    }

    fn choose(&mut self, index: usize) -> Result<Effect> {
        let Some((side, _)) = self.panel.menu.take() else {
            return Ok(Effect::Handled);
        };
        let Some((code, _)) = self.menu_items(side).into_iter().nth(index) else {
            return Ok(Effect::Handled);
        };
        self.panel.focus = Some(side);
        if self.panel.input.currencies.is_some() {
            self.choose_currency(side, code)?;
            return Ok(Effect::Handled);
        }
        if side == Hit::Source {
            self.data.translation_source_language = code;
        } else {
            self.data.translation_target_language = code;
        }
        self.request(false)?;
        Ok(Effect::SaveLanguages(
            self.data.translation_source_language.clone(),
            self.data.translation_target_language.clone(),
        ))
    }

    fn can_summarize(&self) -> bool {
        !self.panel.activity.busy
            && self
                .panel
                .answer
                .as_ref()
                .is_none_or(|a| a.conversion.is_none())
    }

    fn swapped_language_pair(&self) -> Option<(String, String)> {
        let source = self.data.translation_source_language.as_str();
        let target = &self.data.translation_target_language;
        let next_target = if source == "auto" {
            self.panel
                .answer
                .as_ref()
                .map(|answer| answer.source.as_str())
                .filter(|&code| code != "auto" && code != target.as_str())
                .map(str::to_owned)
        } else if source != target.as_str() {
            Some(source.to_owned())
        } else {
            None
        };
        next_target.map(|next| (target.clone(), next))
    }

    fn swap_languages(&mut self) -> Result<Effect> {
        self.update_interaction();
        self.panel.interaction.trigger_swap(self.reduced);
        if self.panel.input.currencies.is_some() {
            let swapped = if let Some((from, to)) = &mut self.panel.input.currencies
                && !from.is_empty()
                && !to.is_empty()
                && from != to
            {
                std::mem::swap(from, to);
                true
            } else {
                false
            };
            if swapped {
                self.request(false)?;
            }
            return Ok(Effect::Handled);
        }
        if let Some((next_source, next_target)) = self.swapped_language_pair() {
            self.data
                .translation_source_language
                .clone_from(&next_source);
            self.data
                .translation_target_language
                .clone_from(&next_target);
            self.request(false)?;
            return Ok(Effect::SaveLanguages(next_source, next_target));
        }
        Ok(Effect::Handled)
    }

    fn play_cue(&self, hit: Hit) {
        let cue = match hit {
            Hit::Copy | Hit::Replace => InteractionCue::Confirm,
            Hit::Swap | Hit::Original => InteractionCue::Navigate,
            Hit::Choice(_) => InteractionCue::Select,
            Hit::Source | Hit::Target => InteractionCue::Menu,
            _ => InteractionCue::Click,
        };
        crate::sounds::play(&self.data, cue);
    }

    fn cancel_request(&mut self) {
        self.backend.cancel();
        self.active = None;
        self.panel.status(&self.locale, "translation.cancelled");
    }

    fn toggle_original(&mut self) {
        self.expand = Instant::now();
        self.panel.expand_time = if self.reduced { 1. } else { 0. };
        self.panel.original = !self.panel.original;
        if !self.panel.original {
            self.panel.original_scroll = 0.0;
            if self.panel.pressed == Some(Hit::OriginalScroll) {
                self.track.scroll_grab = None;
            }
        }
    }

    fn activate(&mut self, hit: Hit) -> Result<Effect> {
        if !matches!(hit, Hit::Drag | Hit::Output) && !hit.is_scrollbar() {
            self.play_cue(hit);
        }
        match hit {
            Hit::Open => self.expand_from_chip()?,
            Hit::Close => self.dismiss()?,
            Hit::Manage => {
                self.dismiss()?;
                return Ok(Effect::ManageModels);
            }
            Hit::Copy => self.copy(false),
            Hit::Replace => self.replace()?,
            Hit::Summary if self.can_summarize() => self.request(true)?,
            Hit::Summary
            | Hit::Drag
            | Hit::Output
            | Hit::MenuScroll
            | Hit::OutputScroll
            | Hit::OriginalScroll => {}
            Hit::Cancel => self.cancel_request(),
            Hit::Original => self.toggle_original(),
            Hit::Number => self.panel.number_only = !self.panel.number_only,
            Hit::Swap => return self.swap_languages(),
            Hit::Source | Hit::Target => self.open_menu(hit),
            Hit::Choice(index) => return self.choose(index),
        }
        Ok(Effect::Handled)
    }

    fn prefix_match(
        &mut self,
        items: &[(String, String)],
        ch: char,
        now: Instant,
    ) -> Option<usize> {
        let reset = Duration::from_millis(PREFIX_RESET_MS);
        if self
            .track
            .menu_prefix_at
            .is_some_and(|at| now.saturating_duration_since(at) > reset)
        {
            self.track.menu_prefix.clear();
        }
        self.track.menu_prefix.push(ch);
        self.track.menu_prefix_at = Some(now);
        let find = |needle: &str| {
            items.iter().position(|(code, name)| {
                code.to_ascii_lowercase().starts_with(needle)
                    || name.to_ascii_lowercase().starts_with(needle)
            })
        };
        if let Some(found) = find(&self.track.menu_prefix) {
            return Some(found);
        }
        if self.track.menu_prefix.len() > 1 {
            self.track.menu_prefix.clear();
            self.track.menu_prefix.push(ch);
            return find(&self.track.menu_prefix);
        }
        None
    }

    fn menu_key(&mut self, key: u16, hit: Hit, index: usize) -> Result<Effect> {
        let items = self.menu_items(hit);
        if items.is_empty() {
            return Ok(Effect::Handled);
        }
        let last = items.len().saturating_sub(1);
        if matches!(key, VK_DOWN | VK_UP | VK_HOME | VK_END) {
            self.track.menu_prefix.clear();
        }
        let next = match key {
            VK_RETURN | VK_SPACE => return self.activate(Hit::Choice(index)),
            VK_DOWN => (index + 1).min(last),
            VK_UP => index.saturating_sub(1),
            VK_HOME => 0,
            VK_END => last,
            _ => match u8::try_from(key).ok().filter(u8::is_ascii_alphanumeric) {
                Some(byte) => self
                    .prefix_match(
                        &items,
                        char::from(byte).to_ascii_lowercase(),
                        Instant::now(),
                    )
                    .unwrap_or(index),
                None => index,
            },
        };
        self.panel.menu = Some((hit, next));
        self.panel.last_menu = self.panel.menu;
        self.sync_menu_scroll(next, items.len());
        Ok(Effect::Handled)
    }

    fn tab_focus(&mut self, reverse: bool) {
        let Some(view) = &self.view else {
            return;
        };
        let order = view.layout.focusable();
        if order.is_empty() {
            self.panel.focus = None;
            return;
        }
        let index = order
            .iter()
            .position(|item| Some(*item) == self.panel.focus);
        let next = if reverse {
            (index.unwrap_or(0) + order.len() - 1) % order.len()
        } else {
            index.map_or(0, |i| (i + 1) % order.len())
        };
        self.panel.focus = Some(order[next]);
        self.track.caret_column = None;
        if order[next] == Hit::Output {
            self.panel.selection.get_or_insert((0, 0));
        }
    }

    fn stop_result_reveal(&mut self) {
        self.panel.reveals.clear();
        self.panel.reveal_time = 1.0;
    }

    fn next_output_caret(
        &mut self,
        key: u16,
        (anchor, caret): (usize, usize),
        (ctrl, shift): (bool, bool),
    ) -> Result<Option<usize>> {
        let Some(view) = &mut self.view else {
            return Ok(None);
        };
        let text = &self.panel.output;
        let collapse = !shift && anchor != caret;
        let next = match key {
            VK_HOME if ctrl => 0,
            VK_END if ctrl => text.len(),
            VK_HOME => view.layout.row_bounds(caret).start,
            VK_END => view.layout.row_bounds(caret).end,
            VK_LEFT if collapse => anchor.min(caret),
            VK_RIGHT if collapse => anchor.max(caret),
            VK_LEFT if ctrl => crate::text::word_left(text, caret),
            VK_RIGHT if ctrl => crate::text::word_right(text, caret),
            VK_LEFT => text.floor_char_boundary(caret.saturating_sub(1)),
            VK_RIGHT => text.ceil_char_boundary((caret + 1).min(text.len())),
            VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT => view.vertical_caret(
                &self.panel,
                (
                    caret,
                    matches!(key, VK_DOWN | VK_NEXT),
                    matches!(key, VK_PRIOR | VK_NEXT),
                ),
                &mut self.track.caret_column,
            )?,
            _ => return Ok(None),
        };
        Ok(Some(next))
    }

    fn output_key(&mut self, key: u16, (ctrl, shift): (bool, bool)) -> Result<()> {
        if self.view.is_none() {
            return Ok(());
        }
        let text = &self.panel.output;
        let (anchor, caret) = self.panel.selection.unwrap_or((0, 0));
        let caret = text.floor_char_boundary(caret.min(text.len()));
        let anchor = text.floor_char_boundary(anchor.min(text.len()));
        let Some(next) = self.next_output_caret(key, (anchor, caret), (ctrl, shift))? else {
            return Ok(());
        };
        if !matches!(key, VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT) {
            self.track.caret_column = None;
        }
        if let Some(view) = &self.view {
            self.panel.scroll = view.layout.scroll_to_caret(&self.panel, next);
        }
        self.panel.selection = Some((if shift { anchor } else { next }, next));
        self.stop_result_reveal();
        if self.caret_active() {
            self.reset_caret()?;
        }
        Ok(())
    }

    fn scroll_key(&mut self, key: u16) {
        if let Some(view) = &self.view {
            let delta = match key {
                VK_DOWN => 24.,
                VK_UP => -24.,
                VK_PRIOR => -200.,
                VK_NEXT => 200.,
                VK_HOME => -1e6,
                VK_END => 1e6,
                _ => 0.,
            };
            self.scroll_result((self.panel.scroll + delta).clamp(0., view.layout.overflow));
        }
    }

    fn select_all_output(&mut self) {
        self.stop_result_reveal();
        self.panel.focus = Some(Hit::Output);
        self.panel.selection = Some((0, self.panel.output.len()));
        self.track.caret_column = None;
    }

    fn activate_key(&mut self, hit: Hit) -> Result<Effect> {
        if matches!(hit, Hit::Source | Hit::Target) {
            self.play_cue(hit);
            self.open_menu_mode(hit, true);
            return Ok(Effect::Handled);
        }
        self.activate(hit)
    }

    fn focus_action_key(
        &mut self,
        key: u16,
        (ctrl, shift): (bool, bool),
    ) -> Result<Option<Effect>> {
        if key == VK_RETURN && !ctrl && !shift {
            let hit = match self.panel.focus {
                Some(Hit::Output) | None if self.panel.is_compact() => Hit::Open,
                Some(Hit::Output) | None => Hit::Summary,
                Some(hit) => hit,
            };
            return Ok(Some(self.activate_key(hit)?));
        }
        if key == VK_SPACE && !ctrl && !shift {
            if let Some(hit) = self.panel.focus.filter(|&hit| hit != Hit::Output) {
                return Ok(Some(self.activate_key(hit)?));
            }
            return Ok(Some(Effect::Handled));
        }
        if matches!(key, VK_DOWN | VK_UP)
            && let Some(side @ (Hit::Source | Hit::Target)) = self.panel.focus
        {
            return Ok(Some(self.activate_key(side)?));
        }
        Ok(None)
    }

    fn key(&mut self, key: u16) -> Result<Effect> {
        let ctrl = win::get_async_key_state(i32::from(VK_CONTROL)) < 0;
        let shift = win::get_async_key_state(i32::from(VK_SHIFT)) < 0;
        if key == VK_ESCAPE {
            if self.panel.menu.take().is_none() {
                self.dismiss()?;
            }
        } else if let Some((hit, index)) = self.panel.menu {
            return self.menu_key(key, hit, index);
        } else if ctrl && matches!(key, VK_C | VK_INSERT) {
            self.copy(true);
        } else if ctrl && key == VK_A {
            self.select_all_output();
        } else if key == VK_TAB {
            self.tab_focus(shift);
        } else if let Some(effect) = self.focus_action_key(key, (ctrl, shift))? {
            return Ok(effect);
        } else if self.panel.focus == Some(Hit::Output) {
            self.output_key(key, (ctrl, shift))?;
        } else {
            self.scroll_key(key);
        }
        Ok(Effect::Handled)
    }

    fn update_monitor(&mut self) -> Result<()> {
        if self.surface.is_none() || self.frame_size.cx <= 0 || self.frame_size.cy <= 0 {
            return Ok(());
        }
        let monitor = win::monitor_from_point(
            self.position.x + self.frame_size.cx / 2,
            self.position.y + self.frame_size.cy / 2,
            2,
        );
        self.work = work_area(monitor)?;
        let dpi = win::get_dpi_for_monitor(monitor, 0)?.0;
        if dpi != self.dpi {
            if let Some(view) = &mut self.view {
                view.clear_private_cache();
            }
            self.view = Some(View::new(dpi)?);
            self.dpi = dpi;
        }
        Ok(())
    }

    fn move_popup(&mut self, msg: &MSG) -> Result<PointerRepaint> {
        if matches!(msg.message, WM_MOUSEMOVE | WM_LBUTTONUP)
            && let Some((origin, start)) = self.drag
        {
            let (x, y) =
                platform::compute_translation_drag_position(platform::DragPositionRequest {
                    origin_x: origin.x.into(),
                    origin_y: origin.y.into(),
                    start_x: start.x.into(),
                    start_y: start.y.into(),
                    screen_x: msg.pt.x.into(),
                    screen_y: msg.pt.y.into(),
                })?;
            let moved = self.position.x != x || self.position.y != y;
            self.position = POINT { x, y };
            if msg.message == WM_LBUTTONUP {
                let old_dpi = self.dpi;
                self.update_monitor()?;
                if self.dpi != old_dpi {
                    return Ok(PointerRepaint::Dirty);
                }
            }
            return Ok(if moved {
                PointerRepaint::MovedOnly
            } else {
                PointerRepaint::None
            });
        }
        Ok(PointerRepaint::None)
    }

    fn scroll_result(&mut self, offset: f64) {
        if (self.panel.scroll - offset).abs() > f64::EPSILON {
            self.panel.scroll = offset;
            self.stop_result_reveal();
        }
    }

    fn drag_scroll(&mut self, y: f64) {
        let (Some(grab), Some(hit)) = (self.track.scroll_grab, self.panel.pressed) else {
            return;
        };
        let Some((track, thumb, limit)) = self.view.as_ref().and_then(|v| v.layout.scrollbar(hit))
        else {
            return;
        };
        let travel = track[3] - thumb[3];
        if travel <= f64::EPSILON || limit <= 0.0 {
            return;
        }
        let offset = ((y - grab - track[1]) / travel).clamp(0.0, 1.0) * limit;
        match hit {
            Hit::MenuScroll => {
                let max_first = usize::try_from(round_to_i32_ties_even(limit.round())).unwrap_or(0);
                let next = usize::try_from(round_to_i32_ties_even(offset.round())).unwrap_or(0);
                self.panel.menu_scroll = next.min(max_first);
            }
            Hit::OriginalScroll => self.panel.original_scroll = offset.clamp(0.0, limit),
            Hit::OutputScroll => self.scroll_result(offset.clamp(0.0, limit)),
            _ => {}
        }
    }

    fn wheel_menu(&mut self, (side, index): (Hit, usize), raw: i32) -> bool {
        let rows = accumulate_menu_wheel(&mut self.track.wheel_remainder, raw);
        if rows == 0 {
            return false;
        }
        let total = self.menu_items(side).len();
        let count = self.visible_menu_rows(total);
        let max_first = total.saturating_sub(count);
        let prev_scroll = self.panel.menu_scroll;
        let next_scroll = prev_scroll
            .saturating_add_signed((-rows) as isize)
            .min(max_first);
        self.panel.menu_scroll = next_scroll;
        let next_index = index.clamp(next_scroll, (next_scroll + count).saturating_sub(1));
        self.panel.menu = Some((side, next_index));
        self.panel.last_menu = self.panel.menu;
        next_scroll != prev_scroll || next_index != index
    }

    fn wheel_content(&mut self, raw: i32, y: f64) -> bool {
        self.track.wheel_remainder = 0;
        let Some(view) = &self.view else {
            return false;
        };
        let delta = -f64::from(raw) / 120.0 * 56.;
        if self.panel.original
            && view.layout.original_overflow > 0.0
            && y < view.layout.output_y().unwrap_or(188.)
        {
            let prev = self.panel.original_scroll;
            self.panel.original_scroll = (prev + delta).clamp(0., view.layout.original_overflow);
            (self.panel.original_scroll - prev).abs() > f64::EPSILON
        } else {
            let prev = self.panel.scroll;
            self.scroll_result((prev + delta).clamp(0., view.layout.overflow));
            (self.panel.scroll - prev).abs() > f64::EPSILON
        }
    }

    fn wheel(&mut self, msg: &MSG, y: f64) -> bool {
        if self.view.is_none() {
            return false;
        }
        let raw = crate::window::coalesce_wheel_delta(self.hwnd, msg);
        if raw == 0 {
            return false;
        }
        if let Some(menu) = self.panel.menu {
            return self.wheel_menu(menu, raw);
        }
        self.wheel_content(raw, y)
    }

    fn start_scroll_drag(&mut self, hit: Hit, y: f64) {
        if let Some((_, thumb, _)) = self.view.as_ref().and_then(|v| v.layout.scrollbar(hit)) {
            let grab = if y >= thumb[1] && y <= thumb[1] + thumb[3] {
                y - thumb[1]
            } else {
                thumb[3] * 0.5
            };
            self.track.scroll_grab = Some(grab);
            self.drag_scroll(y);
        }
    }

    fn press_output(&mut self, message: u32, (x, y): (f64, f64)) -> Result<()> {
        let caret = self.view.as_ref().and_then(|v| v.layout.caret(x, y));
        let shift = win::get_async_key_state(i32::from(VK_SHIFT)) < 0;
        self.panel.selection = caret.map(|pos| {
            if message == WM_LBUTTONDBLCLK {
                let word = crate::text::word_range(&self.panel.output, pos);
                (word.start, word.end)
            } else if shift {
                (self.panel.selection.map_or(0, |(start, _)| start), pos)
            } else {
                (pos, pos)
            }
        });
        self.stop_result_reveal();
        if self.caret_active() {
            self.reset_caret()?;
        }
        Ok(())
    }

    fn press(&mut self, msg: &MSG, hit: Option<Hit>, (x, y): (f64, f64)) -> Result<()> {
        if self.view.is_none() {
            return Ok(());
        }
        if self.panel.menu.is_some() && !matches!(hit, Some(Hit::Choice(_) | Hit::MenuScroll)) {
            self.panel.menu = None;
            self.track.wheel_remainder = 0;
            return Ok(());
        }
        self.panel.pressed = hit;
        self.track.caret_column = None;
        if let Some(bar) = hit.filter(|bar| bar.is_scrollbar()) {
            self.start_scroll_drag(bar, y);
        } else {
            self.panel.focus = hit;
        }
        if hit == Some(Hit::Drag) {
            self.placement = None;
            self.drag = Some((self.position, msg.pt));
        }
        if hit == Some(Hit::Output) {
            self.press_output(msg.message, (x, y))?;
        }
        // SAFETY: Capture is balanced by release, loss of capture or destruction.
        unsafe {
            SetCapture(self.hwnd);
        }
        Ok(())
    }

    fn release(&mut self, hit: Option<Hit>, y: f64) -> Result<Effect> {
        if self.track.scroll_grab.is_some() {
            self.drag_scroll(y);
        }
        self.release_capture();
        if self.drag.take().is_some() | self.track.scroll_grab.take().is_some() {
            apply_cursor(cursor_for_hit(hit));
        }
        if let Some(pressed) = self.panel.pressed.take()
            && hit == Some(pressed)
        {
            return self.activate(pressed);
        }
        Ok(Effect::Handled)
    }

    fn track_and_cursor(&mut self, hit: Option<Hit>) -> Result<()> {
        if self.track.tracking_leave == 0 {
            super::Preview::track_window_leave(self.hwnd)?;
            self.track.tracking_leave = 1;
        }
        apply_cursor(if self.track.scroll_grab.is_some() {
            1
        } else {
            cursor_for_hit(hit)
        });
        Ok(())
    }

    fn pointer_move_changed(
        &mut self,
        (y, caret): (f64, Option<usize>),
        hover_changed: bool,
    ) -> bool {
        if self.track.scroll_grab.is_some() {
            let prev = (
                self.panel.scroll,
                self.panel.original_scroll,
                self.panel.menu_scroll,
            );
            self.drag_scroll(y);
            return hover_changed
                || (self.panel.scroll - prev.0).abs() > f64::EPSILON
                || (self.panel.original_scroll - prev.1).abs() > f64::EPSILON
                || self.panel.menu_scroll != prev.2;
        }
        let prev_sel = self.panel.selection;
        if let (Some((_, end)), Some(pos)) = (&mut self.panel.selection, caret) {
            *end = pos;
        }
        hover_changed || self.panel.selection != prev_sel
    }

    fn dispatch_pointer(
        &mut self,
        msg: &MSG,
        (hit, (x, y), caret): (Option<Hit>, (f64, f64), Option<usize>),
        (hover_changed, drag_repaint): (bool, PointerRepaint),
    ) -> Result<(Effect, PointerRepaint)> {
        match msg.message {
            WM_MOUSEWHEEL => {
                let repaint = if self.wheel(msg, y) || hover_changed {
                    PointerRepaint::Dirty
                } else {
                    PointerRepaint::None
                };
                Ok((Effect::Handled, repaint))
            }
            WM_MOUSEMOVE => {
                let repaint = if self.pointer_move_changed((y, caret), hover_changed) {
                    PointerRepaint::Dirty
                } else {
                    drag_repaint
                };
                Ok((Effect::Handled, repaint))
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                self.press(msg, hit, (x, y))?;
                Ok((Effect::Handled, PointerRepaint::Dirty))
            }
            WM_LBUTTONUP => Ok((self.release(hit, y)?, PointerRepaint::Dirty)),
            _ => Ok((Effect::Handled, PointerRepaint::None)),
        }
    }

    fn pointer(&mut self, msg: &MSG) -> Result<(Effect, PointerRepaint)> {
        let drag_repaint = self.move_popup(msg)?;
        let Some(view) = &self.view else {
            return Ok((Effect::Handled, PointerRepaint::None));
        };
        let x =
            f64::from(msg.pt.x - self.position.x) * 96. / f64::from(self.dpi) - self.pose().offset;
        let y = f64::from(msg.pt.y - self.position.y) * 96. / f64::from(self.dpi);
        let hit = view.layout.hit(x, y);
        let caret = (msg.message == WM_MOUSEMOVE && self.panel.pressed == Some(Hit::Output))
            .then(|| view.layout.caret(x, y))
            .flatten();
        if msg.message == WM_MOUSEMOVE {
            self.track_and_cursor(hit)?;
        }
        let prev_hover = self.panel.hover;
        self.panel.hover = self.track.scroll_grab.map_or(hit, |_| self.panel.pressed);
        self.dispatch_pointer(
            msg,
            (hit, (x, y), caret),
            (self.panel.hover != prev_hover, drag_repaint),
        )
    }

    fn lost_capture(&mut self) -> Result<()> {
        // SAFETY: A delayed notification can belong to the previous drag.
        if unsafe { GetCapture() } == self.hwnd
            || (self.panel.pressed.is_none()
                && self.drag.is_none()
                && self.track.scroll_grab.is_none())
        {
            return Ok(());
        }
        self.panel.pressed = None;
        self.drag = None;
        self.track.scroll_grab = None;
        apply_cursor(0);
        self.update_monitor()?;
        Ok(())
    }

    pub fn event(&mut self, msg: &MSG) -> Result<Option<Effect>> {
        if msg.hwnd != self.hwnd {
            return Ok(None);
        }
        if msg.message == WM_VNOTCH_WAKE {
            self.on_watch()?;
            return Ok(Some(Effect::Handled));
        }
        if msg.message == WM_TIMER {
            if msg.wParam == ANIM_TIMER {
                self.tick()?;
                return Ok(Some(Effect::Handled));
            }
            if msg.wParam == CARET_TIMER {
                self.tick_caret()?;
                return Ok(Some(Effect::Handled));
            }
            if msg.wParam == IDLE_TIMER {
                self.tick_idle();
                return Ok(Some(Effect::Handled));
            }
        }
        if self.view.is_none() || self.exit.is_some() {
            return Ok(None);
        }
        self.input_event(msg)
    }
    fn mouse_leave(&mut self) -> (Effect, PointerRepaint) {
        self.track.tracking_leave = 0;
        apply_cursor(0);
        let repaint = if self.panel.hover.take().is_some() {
            PointerRepaint::Dirty
        } else {
            PointerRepaint::None
        };
        (Effect::Handled, repaint)
    }

    fn dispatch_input(&mut self, msg: &MSG) -> Result<Option<(Effect, PointerRepaint)>> {
        let out = match msg.message {
            WM_KEYDOWN => (self.key(u16::try_from(msg.wParam)?)?, PointerRepaint::Dirty),
            WM_MOUSEMOVE | WM_MOUSEWHEEL | WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP => {
                self.pointer(msg)?
            }
            super::WM_MOUSELEAVE => self.mouse_leave(),
            WM_KILLFOCUS | FOCUS_LOST => {
                self.panel.focus = None;
                self.stop_caret();
                (Effect::Handled, PointerRepaint::Dirty)
            }
            WM_CLOSE | DISMISS => {
                self.dismiss()?;
                (Effect::Handled, PointerRepaint::Dirty)
            }
            WM_CAPTURECHANGED | CAPTURE_LOST => {
                self.lost_capture()?;
                (Effect::Handled, PointerRepaint::Dirty)
            }
            WM_DPICHANGED | WM_DISPLAYCHANGE | DISPLAY_CHANGED => {
                self.update_monitor()?;
                (Effect::Handled, PointerRepaint::Dirty)
            }
            _ => return Ok(None),
        };
        Ok(Some(out))
    }

    fn input_event(&mut self, msg: &MSG) -> Result<Option<Effect>> {
        let Some((result, repaint)) = self.dispatch_input(msg)? else {
            return Ok(None);
        };
        match repaint {
            PointerRepaint::None => {}
            PointerRepaint::MovedOnly => self.paint(false)?,
            PointerRepaint::Dirty => self.paint(true)?,
        }
        Ok(Some(result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_host(reduced: bool) -> Result<Translation> {
        let settings = NotchSettings {
            enable_live_translation: false,
            enable_local_only_mode: true,
            translation_source_language: "en".into(),
            translation_target_language: "vi".into(),
            ..Default::default()
        };
        let mut host = Translation::new(ptr::null_mut(), &settings, reduced)?;
        host.backend = Backend::new(
            std::env::temp_dir().join(format!("VNotch-Window-Test-{}", std::process::id())),
        )?;
        host.work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        host.opened = Instant::now() - std::time::Duration::from_secs(2);
        host.panel.expand_time = 1.0;
        host.panel.reveal_time = 1.0;
        host.panel.input = Input::text("🌿");
        host.view = Some(View::new(96)?);
        host.paint(true)?;
        Ok(host)
    }

    #[test]
    fn swap_button_swaps_languages_animates_and_settles_to_idle() -> Result<()> {
        let mut host = test_host(false)?;
        assert!(!host.needs_animation(host.pose(), false));
        let effect = host.activate(Hit::Swap)?;
        assert!(matches!(effect, Effect::SaveLanguages(ref a, ref b) if a == "vi" && b == "en"));
        assert!(host.panel.interaction.swapping() && host.panel.interaction.running());
        assert!(host.needs_animation(host.pose(), false));
        host.backend.cancel();
        host.active = None;
        host.panel.activity.busy = false;
        host.panel.interaction.advance(0.30);
        assert!(!host.panel.interaction.swapping() && !host.panel.interaction.running());
        assert!(!host.needs_animation(host.pose(), false));
        Ok(())
    }

    #[test]
    fn translation_keys_keep_selection_in_utf8_and_follow_wrapped_output() -> Result<()> {
        let mut host = test_host(true)?;
        host.panel.output = "🌿 Việt\n".repeat(48);
        host.panel.focus = Some(Hit::Output);
        host.panel.selection = Some((0, 0));
        host.paint(true)?;
        host.output_key(VK_RIGHT, (false, true))?;
        assert_eq!(host.panel.selection, Some((0, "🌿".len())));
        host.output_key(VK_END, (false, true))?;
        assert_eq!(host.panel.selection, Some((0, "🌿 Việt".len())));
        host.output_key(VK_DOWN, (false, false))?;
        let end = "🌿 Việt\n🌿 Việt".len();
        assert_eq!(host.panel.selection, Some((end, end)));
        host.output_key(VK_END, (true, false))?;
        assert!(host.panel.scroll > 0.0);
        host.output_key(VK_HOME, (true, true))?;
        assert_eq!(host.panel.selection, Some((host.panel.output.len(), 0)));
        assert_eq!(host.panel.scroll, 0.0);
        Ok(())
    }

    #[test]
    fn translation_reverse_tab_starts_at_last_enabled_control() -> Result<()> {
        let mut host = test_host(true)?;
        let order = host.view.as_ref().unwrap().layout.focusable();
        host.panel.focus = None;
        host.tab_focus(true);
        assert_eq!(host.panel.focus, order.last().copied());
        host.tab_focus(false);
        assert_eq!(host.panel.focus, order.first().copied());
        Ok(())
    }

    #[test]
    fn output_caret_timer_runs_only_while_focused_with_collapsed_caret() -> Result<()> {
        let mut host = test_host(false)?;
        assert!(!host.caret_active() && !host.caret_timer);
        host.panel.focus = Some(Hit::Output);
        host.panel.selection = Some((0, 0));
        host.sync_caret_timer()?;
        assert!(host.caret_active() && host.caret_timer && host.panel.interaction.caret_visible);
        host.tick_caret()?;
        assert!(!host.panel.interaction.caret_visible);
        host.panel.selection = Some((0, 2));
        host.sync_caret_timer()?;
        assert!(!host.caret_timer && !host.panel.interaction.caret_visible);
        host.panel.selection = Some((0, 0));
        host.sync_caret_timer()?;
        let lost = MSG {
            hwnd: host.hwnd,
            message: FOCUS_LOST,
            ..Default::default()
        };
        assert!(host.event(&lost)?.is_some());
        assert!(host.panel.focus.is_none() && !host.caret_timer);
        Ok(())
    }

    #[test]
    fn language_dropdown_touchpad_sub_detents_accumulate_without_rocket_scroll() -> Result<()> {
        let mut host = test_host(true)?;
        host.panel.menu = Some((Hit::Target, 0));
        host.panel.menu_scroll = 0;
        let hwnd = host.hwnd;
        let make_wheel = move |delta: i16| MSG {
            hwnd,
            message: WM_MOUSEWHEEL,
            wParam: usize::from(delta.cast_unsigned()) << 16,
            ..Default::default()
        };
        // Sub-detent -10 ticks must accumulate cleanly to 120 before stepping 1 row.
        for _ in 0..11 {
            assert!(!host.wheel(&make_wheel(-10), 160.0));
            assert_eq!(host.panel.menu_scroll, 0);
        }
        assert!(host.wheel(&make_wheel(-10), 160.0));
        assert_eq!(host.panel.menu_scroll, 1);
        assert_eq!(host.track.wheel_remainder, 0);
        // Reversing with twelve +10 ticks returns cleanly to row 0.
        for _ in 0..11 {
            assert!(!host.wheel(&make_wheel(10), 160.0));
            assert_eq!(host.panel.menu_scroll, 1);
        }
        assert!(host.wheel(&make_wheel(10), 160.0));
        assert_eq!(host.panel.menu_scroll, 0);
        assert_eq!(host.track.wheel_remainder, 0);
        Ok(())
    }
    #[test]
    fn hidden_layered_window_routes_languages_cancel_and_outside_click() -> Result<()> {
        let settings = NotchSettings {
            enable_live_translation: false,
            enable_local_only_mode: true,
            translation_source_language: "en".into(),
            translation_target_language: "vi".into(),
            ..Default::default()
        };
        let mut host = Translation::new(ptr::null_mut(), &settings, true)?;
        host.backend = Backend::new(
            std::env::temp_dir().join(format!("VNotch-Window-{}", std::process::id())),
        )?;
        assert!(host.watch.is_none());
        host.work = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        host.anchor = [-5., 1052., 4., 15.];
        host.panel.input = Input::text("🌿");
        host.view = Some(View::new(96)?);
        host.paint(true)?;
        assert!(host.position.x <= -536 && host.position.y < 1052);
        host.activate(Hit::Source)?;
        let choice = host
            .menu_items(Hit::Source)
            .iter()
            .position(|(code, _)| code == "vi")
            .ok_or("vi missing")?;
        assert!(
            matches!(host.activate(Hit::Choice(choice))?,Effect::SaveLanguages(a,b) if a=="vi" && b=="vi")
        );
        let unchanged = host.data.clone();
        host.apply_settings(&unchanged, true)?;
        let (id, result) = host
            .backend
            .events
            .recv_timeout(std::time::Duration::from_secs(2))?;
        assert_eq!(host.active, Some(id));
        assert!(matches!(result, Update::Done(answer) if answer.text == "🌿"));
        host.activate(Hit::Cancel)?;
        assert!(host.active.is_none());
        host.tick()?;
        assert!(host.panel.answer.is_none());
        host.active = Some(u64::MAX);
        host.started = Instant::now() - std::time::Duration::from_secs(601);
        host.panel.status(&host.locale, "translation.working");
        host.tick()?;
        assert!(host.active.is_none());
        assert_eq!(host.panel.status, host.locale.get("translation.timedOut"));
        let en_timed_out = host.panel.status.clone();
        let mut switched = host.data.clone();
        switched.language = "vi".into();
        host.apply_settings(&switched, true)?;
        assert_eq!(host.panel.status, host.locale.get("translation.timedOut"));
        assert_ne!(host.panel.status, en_timed_out);
        let mut answer = Answer::new("🌿".into(), "en", "vi");
        answer.fallback = true;
        host.finish(answer, Instant::now());
        let vi_fallback = host.panel.status.clone();
        assert_eq!(vi_fallback, host.locale.get("translation.cpuFallback"));
        switched.language = "en".into();
        host.apply_settings(&switched, true)?;
        assert_eq!(
            host.panel.status,
            host.locale.get("translation.cpuFallback")
        );
        assert_ne!(host.panel.status, vi_fallback);
        host.outside_click(host.position.x + 27, host.position.y + 27)?;
        assert!(host.view.is_some());
        host.outside_click(host.position.x + 25, host.position.y + 27)?;
        assert!(host.surface.is_none() && host.view.is_none());
        Ok(())
    }

    #[test]
    fn truncated_translation_summarizes_full_original_in_target_language() -> Result<()> {
        let mut host = test_host(true)?;
        host.panel.input = Input::text("Full original passage for summarization.");
        let mut partial = Answer::new("Short prefix".into(), "en", "vi");
        partial.truncated = true;
        host.finish(partial, Instant::now());
        let summary_input = host.summary_input();
        assert_eq!(
            summary_input.text,
            "Full original passage for summarization."
        );
        assert_eq!(summary_input.target, "vi");
        assert!(!summary_input.truncated);
        let mut full = Answer::new("Full translation".into(), "en", "vi");
        full.preserved.dates = false;
        host.summary = None;
        host.finish(full, Instant::now());
        let second = host.summary_input();
        assert_eq!(second.text, "Full translation");
        assert!(!second.preserved.dates);
        assert!(
            host.panel
                .status
                .contains(&host.locale.get("translation.checkDates"))
        );
        Ok(())
    }

    #[test]
    fn space_never_triggers_summary_and_format_toggle_reformats_live() -> Result<()> {
        let mut host = test_host(true)?;
        host.panel.focus = Some(Hit::Output);
        host.key(VK_SPACE)?;
        assert!(host.active.is_none());
        let answer = Answer::new("**Hello**".into(), "en", "vi");
        host.finish(answer, Instant::now());
        assert_eq!(host.panel.output, "Hello");
        let mut raw = host.data.clone();
        raw.format_translation_text = false;
        host.apply_settings(&raw, true)?;
        assert_eq!(host.panel.output, "**Hello**");
        host.data.enable_live_translation = true;
        host.data.translation_model_idle_minutes = 5;
        host.idle.used = true;
        host.idle.armed = true;
        host.tick_idle();
        assert!(host.idle.armed);
        let deadline = Instant::now() + std::time::Duration::from_secs(2);
        while host.idle.armed {
            assert!(Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(5));
            host.tick_idle();
        }
        assert!(!host.idle.used);
        Ok(())
    }

    #[test]
    fn empty_selection_preserves_manual_popup_but_dismisses_auto_popup() -> Result<()> {
        let mut host = test_host(true)?;
        host.manual = true;
        host.foreground = 42;
        host.handle_empty_selection(42, false)?;
        assert!(host.view.is_some() && host.exit.is_none());
        host.handle_empty_selection(99, false)?;
        assert!(host.view.is_none());
        Ok(())
    }

    #[test]
    fn dropdown_close_fade_retains_last_menu_and_prefix_search_buffers_chars() -> Result<()> {
        let mut host = test_host(false)?;
        host.open_menu(Hit::Target);
        host.update_interaction();
        host.panel.interaction.advance(0.20);
        let (_, idx) = host.panel.menu.unwrap();
        host.menu_key(u16::from(b'V'), Hit::Target, idx)?;
        let (_, after_v) = host.panel.menu.unwrap();
        host.menu_key(u16::from(b'I'), Hit::Target, after_v)?;
        let (_, after_vi) = host.panel.menu.unwrap();
        assert_eq!(host.menu_items(Hit::Target)[after_vi].0, "vi");
        host.key(VK_ESCAPE)?;
        assert!(host.panel.menu.is_none());
        assert!(host.panel.last_menu.is_some());
        host.update_interaction();
        assert!(host.panel.interaction.menu(Hit::Target) > 0.0);
        host.panel.interaction.advance(0.25);
        host.update_interaction();
        assert!(host.panel.last_menu.is_none());
        Ok(())
    }

    #[test]
    fn interactive_status_change_arms_height_morph_and_skips_unchanged_targets() -> Result<()> {
        let mut host = test_host(false)?;
        host.panel.answer = Some(Answer::new("Xin chào".into(), "en", "vi"));
        host.panel.output = "Xin chào".into();
        host.paint(true)?;
        host.panel.height_from = None;
        host.activate(Hit::Copy)?;
        host.paint(true)?;
        assert!(host.panel.height_from.is_some());
        let armed_at = host.resize;
        host.paint(true)?;
        assert_eq!(host.resize, armed_at);
        Ok(())
    }

    #[test]
    fn scrollbar_drag_clamps_on_resize_and_wheel_falls_back_when_original_fits() -> Result<()> {
        let mut host = test_host(true)?;
        host.panel.input = Input::text("Short original");
        host.panel.output = "Translated line 🌿\n".repeat(80);
        host.paint(true)?;
        let (track, thumb, limit) = host
            .view
            .as_ref()
            .unwrap()
            .layout
            .scrollbar(Hit::OutputScroll)
            .unwrap();
        assert!(limit > 50.0);
        let down = MSG {
            hwnd: host.hwnd,
            message: WM_LBUTTONDOWN,
            pt: POINT {
                x: host.position.x + round_to_i32_ties_even(thumb[0].round()),
                y: host.position.y + round_to_i32_ties_even((thumb[1] + 2.0).round()),
            },
            ..Default::default()
        };
        host.pointer(&down)?;
        assert!(host.track.scroll_grab.is_some());
        let drag_end = MSG {
            hwnd: host.hwnd,
            message: WM_LBUTTONUP,
            pt: POINT {
                x: host.position.x + 10,
                y: host.position.y + round_to_i32_ties_even((track[1] + track[3]).round()),
            },
            ..Default::default()
        };
        host.pointer(&drag_end)?;
        assert!(host.track.scroll_grab.is_none());
        assert!((host.panel.scroll - limit).abs() < 1.0);
        // Shrinking output clamps stale scroll immediately so a single wheel-up scrolls cleanly.
        host.panel.output = "Translated line 🌿\n".repeat(48);
        host.paint(true)?;
        let smaller = host.view.as_ref().unwrap().layout.overflow;
        assert!(smaller > 0.0 && smaller < limit && (host.panel.scroll - smaller).abs() < 1e-6);
        // Wheel over a non-overflowing Original pane falls through to output scrolling.
        host.panel.original = true;
        host.paint(true)?;
        let before_wheel = host.panel.scroll;
        let wheel_up = MSG {
            hwnd: host.hwnd,
            message: WM_MOUSEWHEEL,
            wParam: usize::from(120u16) << 16,
            pt: POINT {
                x: host.position.x + 60,
                y: host.position.y + 60,
            },
            ..Default::default()
        };
        host.pointer(&wheel_up)?;
        assert!(host.panel.scroll < before_wheel);
        Ok(())
    }

    #[test]
    fn scrollbar_drag_capture_lost_and_hide_clear_drag_and_capture() -> Result<()> {
        let mut host = test_host(true)?;
        host.panel.output = "Translated line 🌿\n".repeat(48);
        host.paint(true)?;
        let make_down = |host: &Translation| -> MSG {
            let (_, thumb, _) = host
                .view
                .as_ref()
                .unwrap()
                .layout
                .scrollbar(Hit::OutputScroll)
                .unwrap();
            let scale = f64::from(host.dpi) / 96.0;
            MSG {
                hwnd: host.hwnd,
                message: WM_LBUTTONDOWN,
                pt: POINT {
                    x: host.position.x + round_to_i32_ties_even((thumb[0] * scale).round()),
                    y: host.position.y + round_to_i32_ties_even(((thumb[1] + 2.0) * scale).round()),
                },
                ..Default::default()
            }
        };
        let down = make_down(&host);
        host.pointer(&down)?;
        assert!(host.track.scroll_grab.is_some());
        host.release_capture();
        host.lost_capture()?;
        assert!(host.track.scroll_grab.is_none() && host.panel.pressed.is_none());
        // Production `event()` marks the popup dirty after `lost_capture()`, refreshing layout if monitor DPI changed.
        host.paint(true)?;
        let down = make_down(&host);
        host.pointer(&down)?;
        assert!(host.track.scroll_grab.is_some());
        host.dismiss()?;
        assert!(host.track.scroll_grab.is_none() && host.panel.pressed.is_none());
        // SAFETY: Read-only Win32 capture check on the UI thread.
        assert_ne!(unsafe { GetCapture() }, host.hwnd);
        Ok(())
    }

    #[test]
    fn selection_chip_opens_when_auto_off_and_expands_with_spring_morph() -> Result<()> {
        let mut host = test_host(false)?;
        host.data.auto_live_translation = false;
        host.show(
            Input::text("Hello"),
            [100., 100., 20., 18.],
            (7, false, false),
        )?;
        assert!(host.panel.is_compact());
        assert!(host.active.is_none());
        let chip_px =
            round_to_i32_ties_even((182. * f64::from(host.dpi) / 96.).round()).unsigned_abs();
        assert_eq!(host.view.as_ref().unwrap().image.width(), chip_px);
        host.activate(Hit::Open)?;
        assert!(!host.panel.is_compact());
        assert!(host.active.is_some());
        assert!(host.track.expand_morph.is_some());
        let start = host.pose();
        assert!(start.scale >= 0.32 && start.scale <= 0.85 && !start.is_resting());
        assert!(host.needs_animation(start, false));
        host.show(
            Input::text("Manual"),
            [100., 100., 20., 18.],
            (0, false, true),
        )?;
        assert!(!host.panel.is_compact() && host.track.expand_morph.is_none());
        host.backend.cancel();
        Ok(())
    }

    #[test]
    fn dismiss_clears_dropdown_and_hover_and_redraws_before_exit_glide() -> Result<()> {
        let mut host = test_host(false)?;
        host.open_menu(Hit::Source);
        host.panel.hover = Some(Hit::Copy);
        host.panel.pressed = Some(Hit::Copy);
        host.paint(true)?;
        let with_menu_h = host.view.as_ref().unwrap().image.height();
        host.dismiss()?;
        assert!(host.exit.is_some());
        assert!(host.panel.menu.is_none() && host.panel.last_menu.is_none());
        assert!(host.panel.hover.is_none() && host.panel.pressed.is_none());
        assert!(host.view.as_ref().unwrap().image.height() < with_menu_h);
        Ok(())
    }

    #[test]
    fn request_resets_loading_phase_independently_of_popup_opened_time() -> Result<()> {
        let mut host = test_host(false)?;
        host.opened = Instant::now() - Duration::from_secs(5);
        host.request(false)?;
        host.update_times(Instant::now());
        assert!(host.panel.loading_time >= 0.0 && host.panel.loading_time < 0.5);
        host.backend.cancel();
        Ok(())
    }

    #[test]
    fn keyboard_dropdown_open_is_instant_while_pointer_open_springs() -> Result<()> {
        let mut host = test_host(false)?;
        host.panel.focus = Some(Hit::Source);
        host.key(VK_DOWN)?;
        let kbd = host.panel.interaction.menu_surface(Hit::Source, true);
        assert!((kbd.opacity - 1.0).abs() <= 1e-6 && (kbd.scale_x - 1.0).abs() <= 1e-6);
        host.key(VK_ESCAPE)?;
        host.panel.interaction.advance(0.25);
        host.update_interaction();
        host.open_menu(Hit::Target);
        let ptr = host.panel.interaction.menu_surface(Hit::Target, true);
        assert!(ptr.opacity < 0.1 && (ptr.scale_x - 0.99).abs() <= 1e-6);
        Ok(())
    }

    #[test]
    fn raw_summary_uses_target_language_and_detected_auto_source_swaps_cleanly() -> Result<()> {
        let mut host = test_host(true)?;
        host.data.translation_source_language = "auto".into();
        host.data.translation_target_language = "ja".into();
        host.panel.input = Input::text("Long article text without a prior translation.");
        host.panel.answer = None;
        host.summary = None;
        let summary_input = host.summary_input();
        assert_eq!(summary_input.target, "ja");

        let answer = Answer::new("こんにちは".into(), "en", "ja");
        host.finish(answer, Instant::now());
        assert_eq!(
            host.swapped_language_pair(),
            Some(("ja".into(), "en".into()))
        );
        Ok(())
    }

    #[test]
    fn target_currency_index_zero_clears_output_and_non_currency_finish_clears_mode() -> Result<()>
    {
        let mut host = test_host(true)?;
        host.panel.input = Input::text("15 EUR");
        host.panel.input.currencies = Some(("EUR".into(), "USD".into()));
        host.panel.answer = Some(Answer::new("≈ 16.50 USD".into(), "en", "vi"));
        host.panel.output = "≈ 16.50 USD".into();
        host.open_menu(Hit::Target);
        host.choose(0)?;
        assert_eq!(
            host.panel.input.currencies,
            Some(("EUR".into(), String::new()))
        );
        assert!(host.active.is_none());
        assert!(host.panel.answer.is_none());
        assert!(host.panel.output.is_empty());
        assert_eq!(
            host.panel.status_key.as_deref(),
            Some("translation.currencyChoose")
        );

        host.finish(Answer::new("Translated".into(), "en", "vi"), Instant::now());
        assert!(host.panel.input.currencies.is_none());
        Ok(())
    }

    #[test]
    fn unload_model_and_invisible_mode_apply_cleanly_on_translation_hwnd() -> Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
        };

        let mut settings = NotchSettings {
            enable_live_translation: false,
            invisible_mode: true,
            ..Default::default()
        };
        let mut host = Translation::new(ptr::null_mut(), &settings, true)?;
        let mut affinity = 0_u32;
        // SAFETY: `host.hwnd` is a live owned window created by `Translation::new`.
        if unsafe { GetWindowDisplayAffinity(host.hwnd, &raw mut affinity) } != 0 {
            assert_eq!(affinity, WDA_EXCLUDEFROMCAPTURE);
        }
        settings.invisible_mode = false;
        host.apply_settings(&settings, true)?;
        // SAFETY: `host.hwnd` is a live owned window created by `Translation::new`.
        if unsafe { GetWindowDisplayAffinity(host.hwnd, &raw mut affinity) } != 0 {
            assert_eq!(affinity, WDA_NONE);
        }
        host.apply_invisible(true);
        // SAFETY: `host.hwnd` is a live owned window created by `Translation::new`.
        if unsafe { GetWindowDisplayAffinity(host.hwnd, &raw mut affinity) } != 0 {
            assert_eq!(affinity, WDA_EXCLUDEFROMCAPTURE);
        }

        host.active = Some(42);
        host.idle.used = true;
        host.idle.armed = true;
        host.unload_model();
        assert!(host.active.is_none());
        assert!(!host.idle.used && !host.idle.armed);
        Ok(())
    }
}
