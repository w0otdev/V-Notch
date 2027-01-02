#[path = "settings_dialog_actions.rs"]
mod actions;
#[path = "settings_dialog_animation.rs"]
mod animation;
#[path = "settings_dialog_devices.rs"]
mod devices;
#[path = "settings_dialog_events.rs"]
mod events;
#[path = "settings_dialog_files.rs"]
mod files;
#[path = "settings_dialog_history.rs"]
mod history;
#[path = "settings_dialog_ime.rs"]
mod ime;
#[path = "settings_dialog_integration.rs"]
mod integration;
#[path = "settings_dialog_jobs.rs"]
mod jobs;
#[path = "settings_dialog_keyboard.rs"]
mod keyboard;
#[path = "settings_dialog_models.rs"]
mod models;
#[path = "settings_dialog_pointer.rs"]
mod pointer;
#[path = "settings_dialog_render.rs"]
mod render;
#[path = "settings_dialog_save.rs"]
mod save;
#[cfg(test)]
#[path = "settings_dialog_tests.rs"]
mod tests;
#[path = "settings_dialog_text.rs"]
mod text;
#[path = "settings_dialog_timers.rs"]
mod timers;
#[path = "settings_dialog_usage.rs"]
mod usage;

use super::{RELEASE, REPOSITION, Result, Surface};
use crate::settings_editor::{Editor, Section};
use crate::settings_view::SettingsView;
use devices::DeviceJobs;
use jobs::DialogJobs;
use keyboard::KeyboardState;
use models::ModelJobs;
use pointer::PointerState;
use std::cell::Cell;
use std::{io, ptr};
use timers::TimersState;
use usage::{UsageJob, UsageState};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DBT_DEVNODES_CHANGED, DefWindowProcW, DestroyWindow, GetWindowRect, HTCLIENT,
    IDC_ARROW, IDC_HAND, IDC_IBEAM, IDC_SIZENS, IsIconic, IsWindow, IsWindowVisible, LoadCursorW,
    PostMessageW, RegisterClassW, SPI_SETWORKAREA, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_NOZORDER, SetCursor, SetWindowPos, WM_APP, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE,
    WM_DEVICECHANGE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_EXITSIZEMOVE, WM_IME_CHAR,
    WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KILLFOCUS, WM_SETCURSOR, WM_SETFOCUS,
    WM_SETTINGCHANGE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows_sys::core::w;

pub(super) const CANCEL: u32 = WM_APP + 10;
const DEVICES_CHANGED: u32 = WM_APP + 16;
const IME_RESET: u32 = WM_APP + 18;
const IME_START: u32 = WM_APP + 19;
const IME_END: u32 = WM_APP + 20;
const FOCUS_GAINED: u32 = WM_APP + 22;
const SIZE_MOVE_END: u32 = WM_APP + 23;
const SAVING: usize = 3;
const USAGE: usize = 4;
const DEVICES: usize = 5;
const TRANSFER: usize = 6;
const HIDE_STATUS: usize = 7;
const HARDWARE: usize = 9;
const MODEL: usize = 10;
const BATTERIES: usize = 11;
const SEARCH: usize = 13;
const HISTORY: usize = 14;
const CLEANUP: usize = 15;
const FEEDBACK: usize = 16;
const USAGE_JOB: usize = 17;
const ANNOUNCEMENTS: usize = 18;
const STAR: usize = 19;
const CARET: usize = 20;
const PRESET_LOAD: usize = 21;
const HIDE_PROFILE_STATUS: usize = 22;
const DIALOG_TIMERS: [usize; 18] = [
    SAVING,
    USAGE,
    DEVICES,
    TRANSFER,
    HIDE_STATUS,
    HARDWARE,
    MODEL,
    BATTERIES,
    SEARCH,
    HISTORY,
    CLEANUP,
    FEEDBACK,
    USAGE_JOB,
    ANNOUNCEMENTS,
    STAR,
    CARET,
    PRESET_LOAD,
    HIDE_PROFILE_STATUS,
];
const CODEX_FILTER: &str = "codex.exe\0codex.exe\0*.exe\0*.exe\0";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CursorKind {
    #[default]
    Arrow,
    Hand,
    IBeam,
    SizeNs,
}

thread_local! {
    static SETTINGS_HWND: Cell<isize> = const { Cell::new(0) };
    static SETTINGS_CURSOR: Cell<CursorKind> = const { Cell::new(CursorKind::Arrow) };
}

fn cursor_resource(kind: CursorKind) -> *const u16 {
    match kind {
        CursorKind::Arrow => IDC_ARROW,
        CursorKind::Hand => IDC_HAND,
        CursorKind::IBeam => IDC_IBEAM,
        CursorKind::SizeNs => IDC_SIZENS,
    }
}

fn apply_settings_cursor() {
    // SAFETY: Loads a standard system cursor and applies it on the owning UI thread.
    unsafe {
        SetCursor(LoadCursorW(
            ptr::null_mut(),
            cursor_resource(SETTINGS_CURSOR.get()),
        ));
    }
}

pub(super) fn active_hwnd() -> HWND {
    let raw = SETTINGS_HWND.get();
    if raw == 0 {
        return ptr::null_mut();
    }
    let hwnd = raw as HWND;
    // SAFETY: Queries state of the UI-thread Settings HWND stored by this module.
    unsafe {
        if IsWindow(hwnd) != 0 && IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 {
            hwnd
        } else {
            ptr::null_mut()
        }
    }
}

const fn forward_sync_event(msg: u32) -> Option<u32> {
    match msg {
        WM_IME_STARTCOMPOSITION => Some(IME_START),
        WM_IME_ENDCOMPOSITION => Some(IME_END),
        WM_SETFOCUS => Some(FOCUS_GAINED),
        WM_KILLFOCUS => Some(IME_RESET),
        WM_EXITSIZEMOVE => Some(SIZE_MOVE_END),
        _ => None,
    }
}

unsafe fn apply_dpi_rect(hwnd: HWND, msg: u32, l: LPARAM) {
    if msg != WM_DPICHANGED || l == 0 {
        return;
    }
    let suggested = l as *const RECT;
    // SAFETY: Win32 guarantees WM_DPICHANGED lParam points to a valid suggested RECT during this callback.
    let rect = unsafe { *suggested };
    // SAFETY: hwnd is the live top-level popup receiving WM_DPICHANGED on its UI thread.
    unsafe {
        SetWindowPos(
            hwnd,
            ptr::null_mut(),
            rect.left,
            rect.top,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Send no borrowed data to the outer loop, including on synchronous WM_CLOSE.
    unsafe {
        let [l0, l1, ..] = l.to_le_bytes();
        if let Some(event) = forward_sync_event(msg) {
            PostMessageW(hwnd, event, 0, 0);
            return DefWindowProcW(hwnd, msg, w, l);
        }
        apply_dpi_rect(hwnd, msg, l);
        let forward = match msg {
            WM_SETCURSOR
                if hwnd as isize == SETTINGS_HWND.get()
                    && u32::from(u16::from_le_bytes([l0, l1])) == HTCLIENT =>
            {
                apply_settings_cursor();
                return 1;
            }
            WM_IME_CHAR => {
                PostMessageW(hwnd, WM_CHAR, w, l);
                return 0;
            }
            WM_CLOSE => CANCEL,
            WM_CAPTURECHANGED => RELEASE,
            WM_DEVICECHANGE if w == DBT_DEVNODES_CHANGED as usize => DEVICES_CHANGED,
            WM_DPICHANGED | WM_DISPLAYCHANGE => REPOSITION,
            WM_SETTINGCHANGE if w == SPI_SETWORKAREA as usize => REPOSITION,
            _ => return DefWindowProcW(hwnd, msg, w, l),
        };
        PostMessageW(hwnd, forward, usize::from(msg == WM_DISPLAYCHANGE), 0);
        0
    }
}

pub(super) fn bounds(hwnd: HWND) -> io::Result<RECT> {
    let mut rect = RECT::default();
    // SAFETY: The UI thread owns both HWNDs and the RECT is stack allocated.
    if unsafe { GetWindowRect(hwnd, &raw mut rect) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(rect)
}

pub(super) fn monitor_work(rect: RECT) -> Result<RECT> {
    super::power_win32::work_area(POINT {
        x: rect.left.midpoint(rect.right),
        y: rect.top.midpoint(rect.bottom),
    })
}

pub(super) fn placement(work: RECT, size: SIZE, current: Option<POINT>) -> POINT {
    let right = (work.right - size.cx).max(work.left);
    let bottom = (work.bottom - size.cy).max(work.top);
    current.map_or_else(
        || POINT {
            x: work.left + (right - work.left) / 2,
            y: work.top + (bottom - work.top) / 2,
        },
        |point| POINT {
            x: point.x.clamp(work.left, right),
            y: point.y.clamp(work.top, bottom),
        },
    )
}

fn fit_dpi(dpi: u32, work: RECT) -> Result<u32> {
    let width = f64::from(work.right - work.left) / SettingsView::WIDTH;
    let height = f64::from(work.bottom - work.top) / SettingsView::HEIGHT;
    let limit = vnotch_core::platform::round_to_i32_ties_even((96.0 * width.min(height)).floor());
    Ok(dpi.min(u32::try_from(limit.max(1))?))
}

fn create(owner: HWND, center: POINT) -> io::Result<HWND> {
    let hwnd = create_popup(owner, center, false)?;
    crate::shell_icon_cache::apply_window_icon(hwnd.cast());
    Ok(hwnd)
}

fn popup_class(inspector: bool) -> io::Result<(WNDCLASSW, *const u16)> {
    let (name, title) = if inspector {
        (
            w!("VNotchNativeInspector"),
            w!("V-Notch Performance Inspector"),
        )
    } else {
        (w!("VNotchNativeSettings"), w!("V-Notch Settings"))
    };
    // SAFETY: All class strings are static. The owning popup outlives this window.
    unsafe {
        let class = WNDCLASSW {
            style: windows_sys::Win32::UI::WindowsAndMessaging::CS_DBLCLKS,
            hInstance: GetModuleHandleW(ptr::null()),
            lpfnWndProc: Some(procedure),
            hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
            lpszClassName: name,
            ..Default::default()
        };
        if RegisterClassW(&raw const class) == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(1410) {
                return Err(error);
            }
        }
        Ok((class, title))
    }
}

pub(super) fn create_popup(owner: HWND, center: POINT, inspector: bool) -> io::Result<HWND> {
    let (class, title) = popup_class(inspector)?;
    let ex_style = WS_EX_LAYERED | WS_EX_TOOLWINDOW | if inspector { WS_EX_NOACTIVATE } else { 0 };
    // SAFETY: The registered class and title use static strings. The owner outlives the popup.
    unsafe {
        let hwnd = CreateWindowExW(
            ex_style,
            class.lpszClassName,
            title,
            WS_POPUP,
            center.x,
            center.y,
            1,
            1,
            owner,
            ptr::null_mut(),
            class.hInstance,
            ptr::null(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(hwnd)
    }
}

fn surface(hwnd: HWND, work: RECT) -> Result<Surface<SettingsView>> {
    // SAFETY: Created by create on this thread.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let dpi = fit_dpi(dpi, work)?;
    let renderer = SettingsView::new(dpi)?;
    let size = SIZE {
        cx: i32::try_from(renderer.image.width())?,
        cy: i32::try_from(renderer.image.height())?,
    };
    Surface::allocate_surface(renderer, size, dpi)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub(super) struct Dialog {
    pub hwnd: HWND,
    pub editor: Editor,
    ui: DialogSurface,
    work: SettingsJobs,
    probe: bool,
}

struct DialogSurface {
    surface: Surface<SettingsView>,
    motion: animation::DialogMotion,
    pointer: PointerState,
    keyboard: KeyboardState,
    timers: TimersState,
}

struct SettingsJobs {
    usage_state: UsageState,
    jobs: DialogJobs,
    models: ModelJobs,
    devices: DeviceJobs,
}

struct Interaction<'a> {
    hwnd: HWND,
    editor: &'a mut Editor,
    ui: &'a mut DialogSurface,
    probe: bool,
}

struct ModelPanel<'a> {
    input: Interaction<'a>,
    models: &'a mut ModelJobs,
}

impl Drop for Dialog {
    fn drop(&mut self) {
        if SETTINGS_HWND.get() == self.hwnd as isize {
            SETTINGS_HWND.set(0);
            SETTINGS_CURSOR.set(CursorKind::Arrow);
        }
        // SAFETY: This thread owns both the window and its timer. DestroyWindow also stops the timer.
        unsafe {
            if IsWindow(self.hwnd) != 0 {
                DestroyWindow(self.hwnd);
            }
        }
    }
}

enum Effect {
    None,
    CanvasSaved,
    Usage(UsageJob),
    Update(super::update_win32::Request),
    ClearHistory,
    TranslationPreview,
    RemoveModel,
    CustomSelectionReset,
    ModelChanged,
    RecordHotkey(u32, u32),
    Dropdown,
    Paint,
    Preview,
    Saved { close: bool, restart: bool },
    Close,
}

pub(super) fn open_link(owner: HWND, url: &str) {
    if !vnotch_core::security::launcher::validate_url(url).0 {
        crate::media::report(format_args!("Invalid Settings link"));
        return;
    }
    // SAFETY: The validated URL is NUL-terminated and live for the synchronous call.
    let status = unsafe {
        ShellExecuteW(
            owner,
            w!("open"),
            wide(url).as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if status as usize <= 32 {
        crate::media::report(format_args!("Open link failed: {}", status as usize));
    }
}

struct TextInput<'a> {
    editor: &'a mut Editor,
    hwnd: HWND,
    surface: &'a mut Surface<SettingsView>,
    probe: bool,
    timers: &'a mut TimersState,
}

struct DevicePanel<'a> {
    devices: &'a mut DeviceJobs,
    hwnd: HWND,
    editor: &'a mut Editor,
    pointer: &'a mut PointerState,
    probe: bool,
}

struct ProfileActions<'a> {
    surface: &'a mut Surface<SettingsView>,
    hwnd: HWND,
    probe: bool,
    editor: &'a mut Editor,
    usage_state: &'a mut UsageState,
    jobs: &'a mut DialogJobs,
}

struct PointerInput<'a> {
    surface: &'a mut Surface<SettingsView>,
    pointer: &'a mut PointerState,
    hwnd: HWND,
    editor: &'a mut Editor,
    probe: bool,
    keyboard: &'a mut KeyboardState,
}

struct HistoryPanel<'a> {
    probe: bool,
    surface: &'a mut Surface<SettingsView>,
    hwnd: HWND,
    editor: &'a mut Editor,
    keyboard: &'a mut KeyboardState,
}

struct DialogKeys<'a> {
    input: Interaction<'a>,
    work: &'a mut SettingsJobs,
}
impl DialogKeys<'_> {
    fn painter(&mut self) -> DialogPaint<'_> {
        DialogPaint {
            input: self.input.borrow(),
            work: self.work,
        }
    }
    fn page(&mut self) -> PageActions<'_> {
        PageActions {
            input: self.input.borrow(),
            work: self.work,
        }
    }
    fn profile(&mut self) -> ProfileActions<'_> {
        self.input.profile(self.work)
    }
}
struct DialogMouse<'a> {
    input: Interaction<'a>,
    work: &'a mut SettingsJobs,
}
impl DialogMouse<'_> {
    fn painter(&mut self) -> DialogPaint<'_> {
        DialogPaint {
            input: self.input.borrow(),
            work: self.work,
        }
    }
    fn page(&mut self) -> PageActions<'_> {
        PageActions {
            input: self.input.borrow(),
            work: self.work,
        }
    }
    fn profile(&mut self) -> ProfileActions<'_> {
        self.input.profile(self.work)
    }
}
struct DialogPaint<'a> {
    input: Interaction<'a>,
    work: &'a mut SettingsJobs,
}
impl DialogPaint<'_> {
    fn model_panel(&mut self) -> ModelPanel<'_> {
        ModelPanel {
            input: self.input.borrow(),
            models: &mut self.work.models,
        }
    }
    fn profile(&mut self) -> ProfileActions<'_> {
        self.input.profile(self.work)
    }
}
struct DialogEvents<'a> {
    input: Interaction<'a>,
    work: &'a mut SettingsJobs,
}
impl DialogEvents<'_> {
    fn keys(&mut self) -> DialogKeys<'_> {
        DialogKeys {
            input: self.input.borrow(),
            work: self.work,
        }
    }
    fn mouse(&mut self) -> DialogMouse<'_> {
        DialogMouse {
            input: self.input.borrow(),
            work: self.work,
        }
    }
    fn painter(&mut self) -> DialogPaint<'_> {
        DialogPaint {
            input: self.input.borrow(),
            work: self.work,
        }
    }
    fn model_panel(&mut self) -> ModelPanel<'_> {
        ModelPanel {
            input: self.input.borrow(),
            models: &mut self.work.models,
        }
    }
    fn profile(&mut self) -> ProfileActions<'_> {
        self.input.profile(self.work)
    }
}
struct PageActions<'a> {
    input: Interaction<'a>,
    work: &'a mut SettingsJobs,
}
impl PageActions<'_> {
    fn model_panel(&mut self) -> ModelPanel<'_> {
        ModelPanel {
            input: self.input.borrow(),
            models: &mut self.work.models,
        }
    }
    fn profile(&mut self) -> ProfileActions<'_> {
        self.input.profile(self.work)
    }
}
struct DialogSession<'a> {
    input: Interaction<'a>,
    work: &'a mut SettingsJobs,
}
impl DialogSession<'_> {
    fn painter(&mut self) -> DialogPaint<'_> {
        DialogPaint {
            input: self.input.borrow(),
            work: self.work,
        }
    }
    fn page(&mut self) -> PageActions<'_> {
        PageActions {
            input: self.input.borrow(),
            work: self.work,
        }
    }
}
impl Interaction<'_> {
    fn borrow(&mut self) -> Interaction<'_> {
        Interaction {
            hwnd: self.hwnd,
            editor: self.editor,
            ui: self.ui,
            probe: self.probe,
        }
    }
    fn profile<'a>(&'a mut self, work: &'a mut SettingsJobs) -> ProfileActions<'a> {
        ProfileActions {
            surface: &mut self.ui.surface,
            hwnd: self.hwnd,
            probe: self.probe,
            editor: self.editor,
            usage_state: &mut work.usage_state,
            jobs: &mut work.jobs,
        }
    }
}
impl Dialog {
    fn parts(&mut self) -> (Interaction<'_>, &mut SettingsJobs) {
        (
            Interaction {
                hwnd: self.hwnd,
                editor: &mut self.editor,
                ui: &mut self.ui,
                probe: self.probe,
            },
            &mut self.work,
        )
    }
    fn interaction(&mut self) -> Interaction<'_> {
        self.parts().0
    }
    fn model_panel(&mut self) -> ModelPanel<'_> {
        let (input, work) = self.parts();
        ModelPanel {
            input,
            models: &mut work.models,
        }
    }
    fn painter(&mut self) -> DialogPaint<'_> {
        let (input, work) = self.parts();
        DialogPaint { input, work }
    }
    fn messages(&mut self) -> DialogEvents<'_> {
        let (input, work) = self.parts();
        DialogEvents { input, work }
    }
    fn page(&mut self) -> PageActions<'_> {
        let (input, work) = self.parts();
        PageActions { input, work }
    }
    fn session(&mut self) -> DialogSession<'_> {
        let (input, work) = self.parts();
        DialogSession { input, work }
    }
    fn profile(&mut self) -> ProfileActions<'_> {
        ProfileActions {
            surface: &mut self.ui.surface,
            hwnd: self.hwnd,
            probe: self.probe,
            editor: &mut self.editor,
            usage_state: &mut self.work.usage_state,
            jobs: &mut self.work.jobs,
        }
    }

    fn new(
        owner: HWND,
        view: &super::MainView,
        (section, hotkey_errors): (Section, Option<crate::tray_hotkey::Errors>),
        probe: bool,
    ) -> Result<Self> {
        let data = &view.settings;
        let work = monitor_work(bounds(owner)?)?;
        let hwnd = create(owner, placement(work, SIZE::default(), None))?;
        let surface = surface(hwnd, work).inspect_err(|_| {
            // SAFETY: The newly created HWND has not been handed to Dialog yet.
            unsafe { DestroyWindow(hwnd) };
        })?;
        let mut dialog = Self {
            hwnd,
            ui: DialogSurface {
                surface,
                motion: animation::DialogMotion::default(),
                pointer: PointerState::default(),
                keyboard: KeyboardState::default(),
                timers: TimersState::default(),
            },
            editor: Editor::new(data, section),
            probe,
            work: SettingsJobs {
                usage_state: UsageState::default(),
                jobs: DialogJobs::default(),
                devices: DeviceJobs::default(),
                models: ModelJobs::new(data),
            },
        };
        SETTINGS_HWND.set(hwnd as isize);
        SETTINGS_CURSOR.set(CursorKind::Arrow);
        dialog
            .session()
            .finish_open(work, view, (section, hotkey_errors))?;
        Ok(dialog)
    }
}

impl Interaction<'_> {
    pub(super) fn text(&mut self) -> TextInput<'_> {
        TextInput {
            editor: self.editor,
            hwnd: self.hwnd,
            surface: &mut self.ui.surface,
            probe: self.probe,
            timers: &mut self.ui.timers,
        }
    }

    pub(super) fn pointer_input(&mut self) -> PointerInput<'_> {
        PointerInput {
            surface: &mut self.ui.surface,
            pointer: &mut self.ui.pointer,
            hwnd: self.hwnd,
            editor: self.editor,
            probe: self.probe,
            keyboard: &mut self.ui.keyboard,
        }
    }

    pub(super) fn history(&mut self) -> HistoryPanel<'_> {
        HistoryPanel {
            probe: self.probe,
            surface: &mut self.ui.surface,
            hwnd: self.hwnd,
            editor: self.editor,
            keyboard: &mut self.ui.keyboard,
        }
    }
}

impl DialogEvents<'_> {
    pub(super) fn device_panel(&mut self) -> DevicePanel<'_> {
        DevicePanel {
            devices: &mut self.work.devices,
            hwnd: self.input.hwnd,
            editor: self.input.editor,
            pointer: &mut self.input.ui.pointer,
            probe: self.input.probe,
        }
    }
}

impl DialogSession<'_> {
    pub(super) fn finish_open(
        &mut self,
        work: RECT,
        view: &super::MainView,
        (section, hotkey_errors): (Section, Option<crate::tray_hotkey::Errors>),
    ) -> Result<()> {
        let data = &view.settings;
        self.input.editor.notices.hotkeys.errors = hotkey_errors.unwrap_or_default();
        if data.invisible_mode {
            super::apply_visibility(self.input.hwnd, true);
        }
        self.input.ui.surface.start_entrance(work, view)?;
        if !self.input.probe {
            self.input.seed_usage(view);
            self.page().ensure_section_data(section, None)?;
        }
        self.painter().paint(true)?;
        if !self.input.probe
            && !data.enable_local_only_mode
            && let Err(error) = self.work.jobs.start_announcements(self.input.hwnd)
        {
            crate::media::report(format_args!("Starting discussion notices: {error}"));
        }
        Ok(())
    }
}

impl PageActions<'_> {
    pub(super) fn ensure_section_data(
        &mut self,
        section: Section,
        store: Option<&crate::settings::Preferences>,
    ) -> Result<()> {
        if self.input.probe {
            return Ok(());
        }
        match section {
            Section::Devices if self.input.editor.devices.displays.is_empty() => {
                self.work.devices.discover(self.input.hwnd)?;
            }
            Section::Translation => self
                .work
                .models
                .detect_hardware(self.input.hwnd, self.input.editor)?,
            Section::Performance => {
                if let Some(store) = store {
                    self.profile().load_presets(store)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
struct FilePicker<'a> {
    hwnd: HWND,
    surface: &'a Surface<SettingsView>,
}
impl ModelPanel<'_> {
    fn files(&self) -> FilePicker<'_> {
        FilePicker {
            hwnd: self.input.hwnd,
            surface: &self.input.ui.surface,
        }
    }
}
