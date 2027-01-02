use super::clipboard_win32::{
    HTML, MAX_RICH_UNITS, MAX_TEXT_UNITS, RTF, copy, copy_text, drop_units, files, owner_pid,
    paste, read_block, registered, rich_string, sequence_number,
};
use super::keyboard_win32::{alt_down, decode_character, modifiers, read_ime_preedit};
use super::{BLUR, NotchView, Preview, WM_MOUSELEAVE};
use crate::canvas::Rect;
use crate::tray::{
    CategoryPress, CategorySlotGeom, Hit, MenuNavKey, Modifiers, Overlay, PersonalDrop, TextMove,
    Tray,
};
use crate::tray_capture::Monitor;
use crate::tray_store::{Command, DropPayload, Feedback, History, HistorySettings, Payload};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use vnotch_core::audio::InteractionCue;
use vnotch_core::clipboard::classifier::{
    DropPayloadEvalInput, eval_drop_category_entries, eval_drop_category_payload,
    is_local_drop_path,
};
use vnotch_core::clipboard::model::DEFAULT_MAX_IMPORT_ITEMS;
use vnotch_core::clipboard::{ClipboardCapture, ClipboardKind, EntryId};
use vnotch_rust::events::WM_VNOTCH_WAKE;
use vnotch_rust::sys::m04::win32_misc as platform;
use windows::Win32::Foundation::{
    DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, DV_E_FORMATETC, DV_E_TYMED,
    E_NOTIMPL, HGLOBAL as WinHGlobal, OLE_E_ADVISENOTSUPPORTED, POINTL, S_FALSE, S_OK,
};
use windows::Win32::System::Com::{
    DATADIR_GET, DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
    TYMED_ISTREAM,
};
use windows::Win32::System::Ole::ReleaseStgMedium;
use windows_core::{GUID, HRESULT, IUnknown_Vtbl, Interface};
use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL, HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::System::DataExchange::GetClipboardOwner;
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetFocus, GetKeyState, ReleaseCapture, SetCapture, VK_DELETE, VK_DOWN, VK_END,
    VK_ESCAPE, VK_HOME, VK_LBUTTON, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_UP,
};
use windows_sys::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, IDC_CROSS, IDC_NO, IDC_SIZEALL, IDC_SIZEWE, KillTimer, LoadCursorW, MSG,
    PostMessageW, SM_CXDRAG, SM_CYDRAG, SetCursor, SetTimer, WM_CHAR, WM_DROPFILES,
    WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEHWHEEL,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP, WM_SYSKEYDOWN,
};
use zeroize::Zeroizing;

const VK_F_KEY: usize = 0x46;

const CF_TEXT_U16: u16 = 1;
const CF_DIB_U16: u16 = 8;
const CF_UNICODETEXT_U16: u16 = 13;
const CF_HDROP_U16: u16 = 15;
const CF_DIBV5_U16: u16 = 17;
const ENTRY_DRAG_FORMAT: &str = "VNotch.ClipboardEntries";
const MAX_DROP_IMAGE_BYTES: usize = 20 * 1024 * 1024;
const DROPEFFECT_NONE: u32 = 0;
const DROPEFFECT_COPY: u32 = 1;
const MK_LBUTTON_FLAG: u32 = 0x0001;
const MK_RBUTTON_FLAG: u32 = 0x0002;
const RPC_E_CHANGED_MODE_HR: i32 = 0x8001_0106_u32.cast_signed();
const E_NOINTERFACE_HR: HRESULT = HRESULT(0x8000_4002_u32.cast_signed());
const E_POINTER_HR: HRESULT = HRESULT(0x8000_4003_u32.cast_signed());
const E_OUTOFMEMORY_HR: HRESULT = HRESULT(0x8007_000e_u32.cast_signed());
const E_FAIL_HR: HRESULT = HRESULT(0x8000_4005_u32.cast_signed());
const DATA_S_SAMEFORMATETC: HRESULT = HRESULT(0x0004_0130);
const IID_IUNKNOWN: GUID = GUID::from_u128(0x0000_0000_0000_0000_c000_0000_0000_0046);
const IID_IDROP_TARGET: GUID = GUID::from_u128(0x0000_0122_0000_0000_c000_0000_0000_0046);
const IID_IDROP_SOURCE: GUID = GUID::from_u128(0x0000_0121_0000_0000_c000_0000_0000_0046);
const IID_IDATA_OBJECT: GUID = GUID::from_u128(0x0000_010e_0000_0000_c000_0000_0000_0046);
const IID_IENUM_FORMATETC: GUID = GUID::from_u128(0x0000_0103_0000_0000_c000_0000_0000_0046);
pub(super) const DROP_LEAVE_TIMER: usize = 7;
const DROP_LEAVE_DELAY_MS: u32 = 150;

#[link(name = "ole32")]
unsafe extern "system" {
    fn OleInitialize(pvreserved: *mut c_void) -> i32;
    fn OleUninitialize();
    fn RegisterDragDrop(hwnd: HWND, pdroptarget: *mut c_void) -> i32;
    fn RevokeDragDrop(hwnd: HWND) -> i32;
    fn DoDragDrop(
        pdataobj: *mut c_void,
        pdropsource: *mut c_void,
        dwokeffects: u32,
        pdweffect: *mut u32,
    ) -> i32;
}

enum EscapeOutcome {
    Handled(Option<Command>),
    FallThrough,
}

fn step_tray_escape(tray: &mut Tray, slots: &[CategorySlotGeom], now: f64) -> EscapeOutcome {
    if tray.strip.reorder.active.is_some() || tray.strip.reorder.pressed.is_some() {
        tray.strip
            .reorder
            .cancel_animated(slots, now, tray.motion_mode);
        return EscapeOutcome::Handled(None);
    }
    if tray.card_input().cancel_lasso(now) {
        return EscapeOutcome::Handled(None);
    }
    if tray.close_menu_animated(now) {
        return EscapeOutcome::Handled(None);
    }
    if !matches!(tray.overlay, Overlay::None) {
        let cmd = tray.press_at(Hit::Cancel, Modifiers::default(), now);
        tray.sync_overlay_motion(now);
        return EscapeOutcome::Handled(cmd);
    }
    if !tray.filter.query.is_empty() {
        tray.filter.clear(now);
        tray.sync_overlay_motion(now);
        return EscapeOutcome::Handled(Some(Command::Refresh));
    }
    if tray.search {
        tray.set_search_focus(false, now);
        return EscapeOutcome::Handled(None);
    }
    EscapeOutcome::FallThrough
}

fn accept_files(hwnd: HWND, enabled: bool) {
    // SAFETY: Called on the owning UI thread before the HWND is destroyed.
    unsafe { DragAcceptFiles(hwnd, i32::from(enabled)) };
}

struct DropFiles(HDROP);

impl Drop for DropFiles {
    fn drop(&mut self) {
        // SAFETY: A WM_DROPFILES handle is consumed exactly once.
        unsafe { DragFinish(self.0) };
    }
}

struct ComPtr(*mut c_void);

impl Drop for ComPtr {
    fn drop(&mut self) {
        if self.0.is_null() {
            return;
        }
        // SAFETY: `self.0` points to a COM object whose first field is an `IUnknown_Vtbl` pointer.
        unsafe {
            let vtbl = *self.0.cast::<*const IUnknown_Vtbl>();
            ((*vtbl).Release)(self.0);
        }
    }
}

struct StgGuard(STGMEDIUM);

impl Drop for StgGuard {
    fn drop(&mut self) {
        // SAFETY: Releases the Win32 `STGMEDIUM` returned by `IDataObject::GetData`.
        unsafe { ReleaseStgMedium(&raw mut self.0) };
    }
}

fn format_etc(cf: u16, tymed: u32) -> FORMATETC {
    FORMATETC {
        cfFormat: cf,
        ptd: ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed,
    }
}

fn registered_u16(name: &str) -> Option<u16> {
    registered(name).ok().and_then(|id| u16::try_from(id).ok())
}

fn alloc_hglobal(bytes: &[u8]) -> Option<HGLOBAL> {
    let size = bytes.len().max(1);
    // SAFETY: Allocates moveable global memory, initializes it, and unlocks before returning.
    unsafe {
        let handle = GlobalAlloc(GMEM_MOVEABLE, size);
        if handle.is_null() {
            return None;
        }
        let dest = GlobalLock(handle).cast::<u8>();
        if dest.is_null() {
            GlobalFree(handle);
            return None;
        }
        if bytes.is_empty() {
            *dest = 0;
        } else {
            ptr::copy_nonoverlapping(bytes.as_ptr(), dest, bytes.len());
        }
        GlobalUnlock(handle);
        Some(handle)
    }
}

fn data_has_cf(data: &IDataObject, cf: u16) -> bool {
    let tymed = TYMED_HGLOBAL.0.cast_unsigned() | TYMED_ISTREAM.0.cast_unsigned();
    let fmt = format_etc(cf, tymed);
    // SAFETY: `data` is a live COM `IDataObject` pointer borrowed for this call.
    if unsafe { data.QueryGetData(&raw const fmt) } == S_OK {
        return true;
    }
    let hglobal_fmt = format_etc(cf, TYMED_HGLOBAL.0.cast_unsigned());
    // SAFETY: Fallback query for providers that only accept exact `TYMED_HGLOBAL`.
    unsafe { data.QueryGetData(&raw const hglobal_fmt) == S_OK }
}

fn data_has_named(data: &IDataObject, name: &str) -> bool {
    registered_u16(name).is_some_and(|cf| data_has_cf(data, cf))
}

fn read_stream_bounded(medium: &STGMEDIUM, limit: usize) -> Option<Vec<u8>> {
    // SAFETY: Caller verified `medium.tymed == TYMED_ISTREAM`.
    let stream = unsafe { medium.u.pstm.as_ref()? };
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let remaining = limit.saturating_sub(out.len());
        if remaining == 0 {
            return None;
        }
        let to_read = u32::try_from(remaining.min(chunk.len())).unwrap_or(8192);
        let mut got = 0u32;
        // SAFETY: `chunk` is writable for `to_read` bytes on this thread.
        let hr = unsafe { stream.Read(chunk.as_mut_ptr().cast(), to_read, Some(&raw mut got)) };
        if hr.is_err() {
            return None;
        }
        let n = usize::try_from(got).ok()?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&chunk[..n]);
    }
    (!out.is_empty()).then_some(out)
}

fn read_data_bytes(data: &IDataObject, cf: u16, limit: usize) -> Option<Vec<u8>> {
    let tymed = TYMED_HGLOBAL.0.cast_unsigned() | TYMED_ISTREAM.0.cast_unsigned();
    let fmt = format_etc(cf, tymed);
    // SAFETY: Borrows `data` synchronously on the STA thread; `StgGuard` frees `STGMEDIUM`.
    let medium = unsafe { data.GetData(&raw const fmt) }
        .or_else(|_| {
            let hg = format_etc(cf, TYMED_HGLOBAL.0.cast_unsigned());
            // SAFETY: Retry with exact `TYMED_HGLOBAL` for strict COM producers.
            unsafe { data.GetData(&raw const hg) }
        })
        .ok()?;
    let guard = StgGuard(medium);
    if guard.0.tymed == TYMED_HGLOBAL.0.cast_unsigned() {
        // SAFETY: `tymed == TYMED_HGLOBAL` guarantees the `hGlobal` union member is active.
        let handle = unsafe { guard.0.u.hGlobal.0 };
        read_block(handle, limit)
            .ok()
            .map(|buf| buf.as_slice().to_vec())
    } else if guard.0.tymed == TYMED_ISTREAM.0.cast_unsigned() {
        read_stream_bounded(&guard.0, limit)
    } else {
        None
    }
}

fn read_hdrop_from_handle(handle: HDROP) -> Option<(Vec<String>, bool)> {
    let max_items = u32::try_from(DEFAULT_MAX_IMPORT_ITEMS).unwrap_or(512);
    // SAFETY: Caller owns or borrows `handle` through `StgGuard` for this synchronous query.
    unsafe {
        let count = DragQueryFileW(handle, u32::MAX, ptr::null_mut(), 0);
        if count == 0 {
            return None;
        }
        if count > max_items {
            return Some((Vec::new(), true));
        }
        let mut paths = Vec::with_capacity(usize::try_from(count).ok()?);
        for index in 0..count {
            let len = DragQueryFileW(handle, index, ptr::null_mut(), 0);
            if !(1..=32_767).contains(&len) {
                return None;
            }
            let mut buf = vec![0u16; usize::try_from(len).ok()? + 1];
            if DragQueryFileW(handle, index, buf.as_mut_ptr(), len + 1) != len {
                return None;
            }
            let path = String::from_utf16(&buf[..usize::try_from(len).ok()?]).ok()?;
            if !is_local_drop_path(&path) {
                return None;
            }
            paths.push(path);
        }
        Some((paths, false))
    }
}

fn read_drop_files(data: &IDataObject) -> Option<(Vec<String>, bool)> {
    if !data_has_cf(data, CF_HDROP_U16) {
        return None;
    }
    let fmt = format_etc(CF_HDROP_U16, TYMED_HGLOBAL.0.cast_unsigned());
    // SAFETY: Borrows `data` synchronously; `StgGuard` frees the returned `STGMEDIUM`.
    let guard = StgGuard(unsafe { data.GetData(&raw const fmt).ok()? });
    if guard.0.tymed != TYMED_HGLOBAL.0.cast_unsigned() {
        return None;
    }
    // SAFETY: `tymed == TYMED_HGLOBAL` guarantees `hGlobal` holds the `HDROP`.
    let handle = unsafe { guard.0.u.hGlobal.0 };
    read_hdrop_from_handle(handle)
}

fn decode_utf16_bytes(bytes: &[u8]) -> Option<String> {
    let (chunks, _) = bytes.as_chunks::<2>();
    let units: Vec<u16> = chunks
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .take_while(|&ch| ch != 0)
        .collect();
    (!units.is_empty())
        .then(|| String::from_utf16_lossy(&units))
        .filter(|s| !s.is_empty())
}

fn decode_utf8_bytes(bytes: &[u8]) -> Option<String> {
    let data = bytes.split(|&b| b == 0).next().unwrap_or_default();
    let text = std::str::from_utf8(data).ok()?.trim_end_matches('\0');
    (!text.is_empty()).then(|| text.to_owned())
}

fn read_drop_string_named(data: &IDataObject, name: &str, wide: bool) -> Option<String> {
    let cf = registered_u16(name)?;
    let bytes = read_data_bytes(data, cf, MAX_RICH_UNITS * 4 + 16)?;
    if wide {
        decode_utf16_bytes(&bytes)
    } else if name == RTF {
        let value = rich_string(RTF, &bytes);
        (!value.is_empty()).then_some(value)
    } else {
        decode_utf8_bytes(&bytes)
    }
}

fn read_drop_plain_text(data: &IDataObject) -> Option<String> {
    if let Some(bytes) = read_data_bytes(data, CF_UNICODETEXT_U16, MAX_TEXT_UNITS * 2 + 2)
        && let Some(text) = decode_utf16_bytes(&bytes)
    {
        return Some(text);
    }
    read_data_bytes(data, CF_TEXT_U16, MAX_TEXT_UNITS + 1)
        .and_then(|bytes| decode_utf8_bytes(&bytes))
}

fn read_drop_uri_list(data: &IDataObject) -> Option<String> {
    read_drop_string_named(data, "text/uri-list", false)
        .or_else(|| read_drop_string_named(data, "UniformResourceLocatorW", true))
        .or_else(|| read_drop_string_named(data, "UniformResourceLocator", false))
        .or_else(|| {
            read_drop_string_named(data, "text/x-moz-url", true)
                .map(|raw| raw.lines().next().unwrap_or_default().to_owned())
                .filter(|s| !s.is_empty())
        })
}

fn read_drop_image_bytes(data: &IDataObject) -> Vec<u8> {
    for name in ["image/png", "PNG"] {
        if let Some(cf) = registered_u16(name)
            && let Some(bytes) = read_data_bytes(data, cf, MAX_DROP_IMAGE_BYTES)
        {
            return bytes;
        }
    }
    for cf in [CF_DIBV5_U16, CF_DIB_U16] {
        if let Some(mut bytes) = read_data_bytes(data, cf, crate::tray_image::MAX_FRAME)
            && let Ok(png) = crate::tray_image::from_dib(&mut bytes)
        {
            return png;
        }
    }
    Vec::new()
}

fn supports_drop_data(data: &IDataObject) -> bool {
    if data_has_cf(data, CF_HDROP_U16) {
        return read_drop_files(data)
            .is_some_and(|(paths, too_many)| !too_many && !paths.is_empty());
    }
    if [CF_UNICODETEXT_U16, CF_TEXT_U16, CF_DIBV5_U16, CF_DIB_U16]
        .into_iter()
        .any(|cf| data_has_cf(data, cf))
    {
        return true;
    }
    [
        "DownloadURL",
        "text/uri-list",
        "UniformResourceLocatorW",
        "UniformResourceLocator",
        "text/x-moz-url",
        HTML,
        "text/html",
        RTF,
        "image/png",
        "PNG",
    ]
    .into_iter()
    .any(|name| data_has_named(data, name))
}

fn read_drop_payload(data: &IDataObject) -> Option<(DropPayload, bool)> {
    let (file_paths, too_many) = read_drop_files(data).unwrap_or_default();
    if too_many {
        return Some((DropPayload::default(), true));
    }
    let payload = DropPayload {
        file_paths,
        download_url: read_drop_string_named(data, "DownloadURL", false),
        uri_list: read_drop_uri_list(data),
        html: read_drop_string_named(data, HTML, false)
            .or_else(|| read_drop_string_named(data, "text/html", false)),
        rtf: read_drop_string_named(data, RTF, false),
        text: read_drop_plain_text(data),
        image_url: None,
        raw_image_bytes: read_drop_image_bytes(data),
        raw_width: 0,
        raw_height: 0,
        raw_stride: 0,
    };
    payload.has_content().then_some((payload, false))
}

#[derive(Clone, Default)]
struct DragProbeSummary {
    has_raw_image: bool,
    has_uri: bool,
    has_text: bool,
}

impl DragProbeSummary {
    fn from_data(data: &IDataObject) -> Self {
        let has_raw_image = data_has_named(data, "image/png")
            || data_has_named(data, "PNG")
            || data_has_cf(data, CF_DIBV5_U16)
            || data_has_cf(data, CF_DIB_U16)
            || data_has_named(data, "DownloadURL");
        let has_uri = data_has_named(data, "text/uri-list")
            || data_has_named(data, "UniformResourceLocatorW")
            || data_has_named(data, "UniformResourceLocator")
            || data_has_named(data, "text/x-moz-url");
        let has_text = data_has_cf(data, CF_UNICODETEXT_U16)
            || data_has_cf(data, CF_TEXT_U16)
            || data_has_named(data, HTML)
            || data_has_named(data, "text/html")
            || data_has_named(data, RTF);
        Self {
            has_raw_image,
            has_uri,
            has_text,
        }
    }

    fn eval_category(&self, category: &str) -> bool {
        let input = DropPayloadEvalInput {
            file_paths: &[],
            text: self.has_text.then_some("x"),
            html: None,
            download_url: None,
            uri_list: self.has_uri.then_some("https://example.com"),
            image_url: None,
            has_raw_image: self.has_raw_image,
        };
        eval_drop_category_payload(category, &input)
    }
}

#[derive(Clone, Copy, Default)]
struct BridgeGeom {
    scale: f64,
    notch_width: f64,
    island: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum DragOrigin {
    #[default]
    External,
    Own,
}

#[derive(Default)]
struct BridgeDragState {
    origin: DragOrigin,
    can_drop: bool,
    has_hdrop: bool,
    too_many_files: bool,
    drag_files: Vec<String>,
    summary: DragProbeSummary,
    category_cache: HashMap<String, bool>,
    hovered_category: Option<String>,
}

struct DragEnterProbe {
    origin: DragOrigin,
    can_drop: bool,
    files: Option<(Vec<String>, bool)>,
    summary: DragProbeSummary,
}

struct DropDataInput {
    category: Option<String>,
    payload: Box<DropPayload>,
    too_many_files: bool,
}

enum DropAction {
    Enter,
    HoverCategory {
        category: Option<String>,
        supported: bool,
        scroll_x: Option<f64>,
    },
    Leave,
    DropEntries {
        category: String,
        ids: Vec<EntryId>,
    },
    DropData(DropDataInput),
    DropRejected(String),
}

struct DropBridgeState {
    hwnd: HWND,
    geom: BridgeGeom,
    tray_active: bool,
    category_pills: Vec<(Rect, String)>,
    dragged_entries: Vec<(EntryId, ClipboardKind)>,
    drag: BridgeDragState,
    queue: VecDeque<DropAction>,
}

impl Default for DropBridgeState {
    fn default() -> Self {
        Self {
            hwnd: ptr::null_mut(),
            geom: BridgeGeom {
                scale: 1.0,
                notch_width: 920.0,
                island: false,
            },
            tray_active: false,
            category_pills: Vec::new(),
            dragged_entries: Vec::new(),
            drag: BridgeDragState::default(),
            queue: VecDeque::new(),
        }
    }
}

impl DropBridgeState {
    fn screen_to_notch(&self, pt: POINTL) -> (f64, f64) {
        let mut client = POINT { x: pt.x, y: pt.y };
        if !self.hwnd.is_null() {
            // SAFETY: Converts screen coordinates to this window's client space synchronously.
            unsafe { ScreenToClient(self.hwnd, &raw mut client) };
        }
        let scale = self.geom.scale.max(0.5);
        let left = (f64::from(crate::render::WIDTH) - self.geom.notch_width) * 0.5;
        let top = if self.geom.island { 8.0 } else { 0.0 };
        (
            f64::from(client.x) / scale - left,
            f64::from(client.y) / scale - top,
        )
    }

    fn hit_category(&self, (x, y): (f64, f64)) -> Option<&str> {
        if !self.tray_active {
            return None;
        }
        self.category_pills
            .iter()
            .find(|([l, t, w, h], _)| (*l..l + w).contains(&x) && (*t..t + h).contains(&y))
            .map(|(_, name)| name.as_str())
    }

    fn eval_category_cached(&mut self, category: &str) -> bool {
        if let Some(&cached) = self.drag.category_cache.get(category) {
            return cached;
        }
        let supported = if self.drag.too_many_files {
            false
        } else if self.drag.origin == DragOrigin::Own {
            let kinds: Vec<ClipboardKind> = self.dragged_entries.iter().map(|(_, k)| *k).collect();
            eval_drop_category_entries(category, &kinds, &[])
        } else if !self.drag.drag_files.is_empty() {
            eval_drop_category_entries(category, &[], &self.drag.drag_files)
        } else if self.drag.has_hdrop {
            false
        } else {
            self.drag.summary.eval_category(category)
        };
        self.drag
            .category_cache
            .insert(category.to_owned(), supported);
        supported
    }

    fn eval_over_point(&mut self, pt: POINTL) -> u32 {
        let local = self.screen_to_notch(pt);
        let scroll_x =
            (self.tray_active && (40.0..=68.0).contains(&local.1)).then_some(local.0 - 20.0);
        if let Some(cat) = self.hit_category(local).map(str::to_owned) {
            let supported = self.eval_category_cached(&cat);
            self.drag.hovered_category = Some(cat.clone());
            self.queue.push_back(DropAction::HoverCategory {
                category: Some(cat),
                supported,
                scroll_x,
            });
            return if supported {
                DROPEFFECT_COPY
            } else {
                DROPEFFECT_NONE
            };
        }
        if self.drag.hovered_category.take().is_some() || scroll_x.is_some() {
            self.queue.push_back(DropAction::HoverCategory {
                category: None,
                supported: true,
                scroll_x,
            });
        }
        if self.drag.origin == DragOrigin::External && self.drag.can_drop {
            DROPEFFECT_COPY
        } else {
            DROPEFFECT_NONE
        }
    }

    fn begin_drag(&mut self, probe: DragEnterProbe) {
        self.drag.origin = probe.origin;
        self.drag.can_drop = probe.can_drop;
        self.drag.has_hdrop = probe.files.is_some();
        let (drag_files, too_many_files) = probe.files.unwrap_or_default();
        self.drag.drag_files = drag_files;
        self.drag.too_many_files = too_many_files;
        self.drag.summary = probe.summary;
        self.drag.category_cache.clear();
        self.drag.hovered_category = None;
    }
}

fn wake_hwnd(hwnd: HWND) {
    if !hwnd.is_null() {
        // SAFETY: Posts a wake message with no borrowed pointers to our UI HWND.
        unsafe { PostMessageW(hwnd, WM_VNOTCH_WAKE, 0, 0) };
    }
}

#[repr(C)]
struct DropTargetVtbl {
    _base: IUnknown_Vtbl,
    _drag_enter:
        unsafe extern "system" fn(*mut c_void, *mut c_void, u32, POINTL, *mut u32) -> HRESULT,
    _drag_over: unsafe extern "system" fn(*mut c_void, u32, POINTL, *mut u32) -> HRESULT,
    _drag_leave: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    _drop_item:
        unsafe extern "system" fn(*mut c_void, *mut c_void, u32, POINTL, *mut u32) -> HRESULT,
}

#[repr(C)]
struct OleDropTarget {
    _vtbl: &'static DropTargetVtbl,
    refs: AtomicU32,
    bridge: Rc<RefCell<DropBridgeState>>,
}

static DROP_TARGET_VTBL: DropTargetVtbl = DropTargetVtbl {
    _base: IUnknown_Vtbl {
        QueryInterface: drop_target_qi,
        AddRef: drop_target_add_ref,
        Release: drop_target_release,
    },
    _drag_enter: drop_target_enter,
    _drag_over: drop_target_over,
    _drag_leave: drop_target_leave,
    _drop_item: drop_target_drop,
};

impl OleDropTarget {
    fn create(bridge: Rc<RefCell<DropBridgeState>>) -> ComPtr {
        let raw = Box::into_raw(Box::new(Self {
            _vtbl: &DROP_TARGET_VTBL,
            refs: AtomicU32::new(1),
            bridge,
        }));
        ComPtr(raw.cast())
    }
}

unsafe extern "system" fn drop_target_qi(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER_HR;
    }
    // SAFETY: Caller supplies writable `out` and valid `iid` per COM `QueryInterface`.
    unsafe {
        *out = ptr::null_mut();
        if !iid.is_null() && (*iid == IID_IUNKNOWN || *iid == IID_IDROP_TARGET) {
            drop_target_add_ref(this);
            *out = this;
            S_OK
        } else {
            E_NOINTERFACE_HR
        }
    }
}

unsafe extern "system" fn drop_target_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live `OleDropTarget` created by `Box::into_raw`.
    unsafe {
        (*this.cast::<OleDropTarget>())
            .refs
            .fetch_add(1, Ordering::Relaxed)
            + 1
    }
}

unsafe extern "system" fn drop_target_release(this: *mut c_void) -> u32 {
    // SAFETY: Drops the `Box<OleDropTarget>` exactly once when the refcount reaches zero.
    unsafe {
        let obj = this.cast::<OleDropTarget>();
        let prev = (*obj).refs.fetch_sub(1, Ordering::AcqRel);
        if prev == 1 {
            drop(Box::from_raw(obj));
        }
        prev - 1
    }
}

fn handle_target_enter(bridge: &RefCell<DropBridgeState>, data: &IDataObject, pt: POINTL) -> u32 {
    let has_entry_fmt = data_has_named(data, ENTRY_DRAG_FORMAT);
    let can_drop = supports_drop_data(data);
    let files = read_drop_files(data);
    let summary = DragProbeSummary::from_data(data);
    let (effect, hwnd) = {
        let mut state = bridge.borrow_mut();
        let is_own = !state.dragged_entries.is_empty() && has_entry_fmt;
        let origin = if is_own {
            DragOrigin::Own
        } else {
            DragOrigin::External
        };
        state.begin_drag(DragEnterProbe {
            origin,
            can_drop,
            files,
            summary,
        });
        if !is_own && can_drop {
            state.queue.push_back(DropAction::Enter);
        }
        let eff = state.eval_over_point(pt);
        (eff, state.hwnd)
    };
    wake_hwnd(hwnd);
    effect
}

unsafe extern "system" fn drop_target_enter(
    this: *mut c_void,
    pdataobj: *mut c_void,
    _keys: u32,
    pt: POINTL,
    pdweffect: *mut u32,
) -> HRESULT {
    if pdweffect.is_null() {
        return E_POINTER_HR;
    }
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: The COM receiver points to the live drop target whose first field is its interface vtable.
        let target = unsafe { &*this.cast::<OleDropTarget>() };
        let effect = if let Some(data) =
            // SAFETY: OLE keeps the input data object alive for the duration of the drop target callback.
            unsafe { <IDataObject as Interface>::from_raw_borrowed(&pdataobj) }
        {
            handle_target_enter(&target.bridge, data, pt)
        } else {
            DROPEFFECT_NONE
        };
        // SAFETY: Verified `pdweffect` is non-null above.
        unsafe { *pdweffect = effect };
        S_OK
    }))
    .unwrap_or(E_FAIL_HR)
}

unsafe extern "system" fn drop_target_over(
    this: *mut c_void,
    _keys: u32,
    pt: POINTL,
    pdweffect: *mut u32,
) -> HRESULT {
    if pdweffect.is_null() {
        return E_POINTER_HR;
    }
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: OLE passes a live `OleDropTarget` pointer for this callback.
        let target = unsafe { &*this.cast::<OleDropTarget>() };
        let (effect, hwnd) = {
            let mut state = target.bridge.borrow_mut();
            (state.eval_over_point(pt), state.hwnd)
        };
        wake_hwnd(hwnd);
        // SAFETY: Verified `pdweffect` is non-null above.
        unsafe { *pdweffect = effect };
        S_OK
    }))
    .unwrap_or(E_FAIL_HR)
}

unsafe extern "system" fn drop_target_leave(this: *mut c_void) -> HRESULT {
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: OLE passes a live `OleDropTarget` pointer for this callback.
        let target = unsafe { &*this.cast::<OleDropTarget>() };
        let hwnd = {
            let mut state = target.bridge.borrow_mut();
            state.drag.category_cache.clear();
            state.drag.hovered_category = None;
            state.queue.push_back(DropAction::Leave);
            state.hwnd
        };
        wake_hwnd(hwnd);
        S_OK
    }))
    .unwrap_or(E_FAIL_HR)
}

fn handle_target_drop(bridge: &RefCell<DropBridgeState>, data: &IDataObject, pt: POINTL) -> u32 {
    let has_entry_fmt = data_has_named(data, ENTRY_DRAG_FORMAT);
    let (is_own, category, entries, hwnd) = {
        let mut state = bridge.borrow_mut();
        let cat = state
            .hit_category(state.screen_to_notch(pt))
            .map(str::to_owned);
        let own = !state.dragged_entries.is_empty() && has_entry_fmt;
        let ids: Vec<(EntryId, ClipboardKind)> = state.dragged_entries.clone();
        state.drag.category_cache.clear();
        state.drag.hovered_category = None;
        (own, cat, ids, state.hwnd)
    };
    let (action, effect) = resolve_drop_action(is_own, category, &entries, data);
    if let Some(act) = action {
        bridge.borrow_mut().queue.push_back(act);
    }
    wake_hwnd(hwnd);
    effect
}

fn resolve_own_drop(
    category: Option<String>,
    entries: &[(EntryId, ClipboardKind)],
) -> (Option<DropAction>, u32) {
    let Some(cat) = category else {
        return (None, DROPEFFECT_NONE);
    };
    let kinds: Vec<ClipboardKind> = entries.iter().map(|(_, k)| *k).collect();
    if !eval_drop_category_entries(&cat, &kinds, &[]) {
        return (Some(DropAction::DropRejected(cat)), DROPEFFECT_NONE);
    }
    let ids = entries.iter().map(|(id, _)| *id).collect();
    (
        Some(DropAction::DropEntries { category: cat, ids }),
        DROPEFFECT_COPY,
    )
}

fn resolve_drop_action(
    is_own: bool,
    category: Option<String>,
    entries: &[(EntryId, ClipboardKind)],
    data: &IDataObject,
) -> (Option<DropAction>, u32) {
    if is_own {
        return resolve_own_drop(category, entries);
    }
    let Some((payload, too_many)) = read_drop_payload(data) else {
        return (None, DROPEFFECT_NONE);
    };
    if too_many {
        let input = DropDataInput {
            category,
            payload: Box::new(payload),
            too_many_files: true,
        };
        return (Some(DropAction::DropData(input)), DROPEFFECT_NONE);
    }
    if let Some(cat) = &category
        && !eval_drop_category_payload(cat, &payload.eval_input())
    {
        return (Some(DropAction::DropRejected(cat.clone())), DROPEFFECT_NONE);
    }
    let input = DropDataInput {
        category,
        payload: Box::new(payload),
        too_many_files: false,
    };
    (Some(DropAction::DropData(input)), DROPEFFECT_COPY)
}

unsafe extern "system" fn drop_target_drop(
    this: *mut c_void,
    pdataobj: *mut c_void,
    _keys: u32,
    pt: POINTL,
    pdweffect: *mut u32,
) -> HRESULT {
    if pdweffect.is_null() {
        return E_POINTER_HR;
    }
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: The COM receiver points to the live drop target whose first field is its interface vtable.
        let target = unsafe { &*this.cast::<OleDropTarget>() };
        let effect = if let Some(data) =
            // SAFETY: OLE keeps the input data object alive for the duration of the drop target callback.
            unsafe { <IDataObject as Interface>::from_raw_borrowed(&pdataobj) }
        {
            handle_target_drop(&target.bridge, data, pt)
        } else {
            DROPEFFECT_NONE
        };
        // SAFETY: Verified `pdweffect` is non-null above.
        unsafe { *pdweffect = effect };
        S_OK
    }))
    .unwrap_or(E_FAIL_HR)
}

#[repr(C)]
struct DropSourceVtbl {
    _base: IUnknown_Vtbl,
    _query_continue_drag: unsafe extern "system" fn(*mut c_void, i32, u32) -> HRESULT,
    _give_feedback: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
}

#[repr(C)]
struct OleDropSource {
    _vtbl: &'static DropSourceVtbl,
    refs: AtomicU32,
}

static DROP_SOURCE_VTBL: DropSourceVtbl = DropSourceVtbl {
    _base: IUnknown_Vtbl {
        QueryInterface: drop_source_qi,
        AddRef: drop_source_add_ref,
        Release: drop_source_release,
    },
    _query_continue_drag: drop_source_query_continue,
    _give_feedback: drop_source_give_feedback,
};

impl OleDropSource {
    fn create() -> ComPtr {
        let raw = Box::into_raw(Box::new(Self {
            _vtbl: &DROP_SOURCE_VTBL,
            refs: AtomicU32::new(1),
        }));
        ComPtr(raw.cast())
    }
}

unsafe extern "system" fn drop_source_qi(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER_HR;
    }
    // SAFETY: Caller supplies writable `out` and valid `iid` per COM `QueryInterface`.
    unsafe {
        *out = ptr::null_mut();
        if !iid.is_null() && (*iid == IID_IUNKNOWN || *iid == IID_IDROP_SOURCE) {
            drop_source_add_ref(this);
            *out = this;
            S_OK
        } else {
            E_NOINTERFACE_HR
        }
    }
}

unsafe extern "system" fn drop_source_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live `OleDropSource` created by `Box::into_raw`.
    unsafe {
        (*this.cast::<OleDropSource>())
            .refs
            .fetch_add(1, Ordering::Relaxed)
            + 1
    }
}

unsafe extern "system" fn drop_source_release(this: *mut c_void) -> u32 {
    // SAFETY: Drops `OleDropSource` once when the COM reference count reaches zero.
    unsafe {
        let obj = this.cast::<OleDropSource>();
        let prev = (*obj).refs.fetch_sub(1, Ordering::AcqRel);
        if prev == 1 {
            drop(Box::from_raw(obj));
        }
        prev - 1
    }
}

unsafe extern "system" fn drop_source_query_continue(
    _this: *mut c_void,
    escape_pressed: i32,
    key_state: u32,
) -> HRESULT {
    if escape_pressed != 0 || (key_state & MK_RBUTTON_FLAG) != 0 {
        DRAGDROP_S_CANCEL
    } else if (key_state & MK_LBUTTON_FLAG) == 0 {
        DRAGDROP_S_DROP
    } else {
        S_OK
    }
}

unsafe extern "system" fn drop_source_give_feedback(_this: *mut c_void, _effect: u32) -> HRESULT {
    DRAGDROP_S_USEDEFAULTCURSORS
}

#[repr(C)]
struct EnumFormatEtcVtbl {
    _base: IUnknown_Vtbl,
    _next: unsafe extern "system" fn(*mut c_void, u32, *mut FORMATETC, *mut u32) -> HRESULT,
    _skip: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
    _reset: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    _clone_enum: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct OleEnumFormatEtc {
    _vtbl: &'static EnumFormatEtcVtbl,
    refs: AtomicU32,
    formats: Vec<u16>,
    index: AtomicUsize,
}

static ENUM_FORMATETC_VTBL: EnumFormatEtcVtbl = EnumFormatEtcVtbl {
    _base: IUnknown_Vtbl {
        QueryInterface: enum_fmt_qi,
        AddRef: enum_fmt_add_ref,
        Release: enum_fmt_release,
    },
    _next: enum_fmt_next,
    _skip: enum_fmt_skip,
    _reset: enum_fmt_reset,
    _clone_enum: enum_fmt_clone,
};

impl OleEnumFormatEtc {
    fn create(formats: Vec<u16>, index: usize) -> *mut c_void {
        Box::into_raw(Box::new(Self {
            _vtbl: &ENUM_FORMATETC_VTBL,
            refs: AtomicU32::new(1),
            formats,
            index: AtomicUsize::new(index),
        }))
        .cast()
    }
}

unsafe extern "system" fn enum_fmt_qi(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER_HR;
    }
    // SAFETY: Caller supplies writable `out` and valid `iid` per COM `QueryInterface`.
    unsafe {
        *out = ptr::null_mut();
        if !iid.is_null() && (*iid == IID_IUNKNOWN || *iid == IID_IENUM_FORMATETC) {
            enum_fmt_add_ref(this);
            *out = this;
            S_OK
        } else {
            E_NOINTERFACE_HR
        }
    }
}

unsafe extern "system" fn enum_fmt_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live `OleEnumFormatEtc` created by `Box::into_raw`.
    unsafe {
        (*this.cast::<OleEnumFormatEtc>())
            .refs
            .fetch_add(1, Ordering::Relaxed)
            + 1
    }
}

unsafe extern "system" fn enum_fmt_release(this: *mut c_void) -> u32 {
    // SAFETY: Drops `OleEnumFormatEtc` once when the COM reference count reaches zero.
    unsafe {
        let obj = this.cast::<OleEnumFormatEtc>();
        let prev = (*obj).refs.fetch_sub(1, Ordering::AcqRel);
        if prev == 1 {
            drop(Box::from_raw(obj));
        }
        prev - 1
    }
}

unsafe extern "system" fn enum_fmt_next(
    this: *mut c_void,
    celt: u32,
    rgelt: *mut FORMATETC,
    pceltfetched: *mut u32,
) -> HRESULT {
    if rgelt.is_null() || (celt > 1 && pceltfetched.is_null()) {
        return E_POINTER_HR;
    }
    // SAFETY: `this` is live; caller provides `rgelt` with space for `celt` entries.
    unsafe {
        let obj = &*this.cast::<OleEnumFormatEtc>();
        let mut fetched = 0u32;
        while fetched < celt {
            let idx = obj.index.load(Ordering::Relaxed);
            let Some(&cf) = obj.formats.get(idx) else {
                break;
            };
            obj.index.store(idx + 1, Ordering::Relaxed);
            let offset = usize::try_from(fetched).unwrap_or(0);
            rgelt
                .add(offset)
                .write(format_etc(cf, TYMED_HGLOBAL.0.cast_unsigned()));
            fetched += 1;
        }
        if !pceltfetched.is_null() {
            *pceltfetched = fetched;
        }
        if fetched == celt { S_OK } else { S_FALSE }
    }
}

unsafe extern "system" fn enum_fmt_skip(this: *mut c_void, celt: u32) -> HRESULT {
    // SAFETY: `this` is a live `OleEnumFormatEtc` pointer.
    let obj = unsafe { &*this.cast::<OleEnumFormatEtc>() };
    let start = obj.index.load(Ordering::Relaxed);
    let want = usize::try_from(celt).unwrap_or(usize::MAX);
    let next = start.saturating_add(want).min(obj.formats.len());
    obj.index.store(next, Ordering::Relaxed);
    if next - start == want { S_OK } else { S_FALSE }
}

unsafe extern "system" fn enum_fmt_reset(this: *mut c_void) -> HRESULT {
    // SAFETY: `this` is a live `OleEnumFormatEtc` pointer.
    unsafe {
        (*this.cast::<OleEnumFormatEtc>())
            .index
            .store(0, Ordering::Relaxed);
    }
    S_OK
}

unsafe extern "system" fn enum_fmt_clone(this: *mut c_void, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() {
        return E_POINTER_HR;
    }
    // SAFETY: `this` is live and `out` is writable per COM `IEnumFORMATETC::Clone`.
    unsafe {
        let obj = &*this.cast::<OleEnumFormatEtc>();
        let idx = obj.index.load(Ordering::Relaxed);
        *out = OleEnumFormatEtc::create(obj.formats.clone(), idx);
    }
    S_OK
}

#[repr(C)]
struct DataObjectVtbl {
    _base: IUnknown_Vtbl,
    _get_data: unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM) -> HRESULT,
    _get_data_here:
        unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM) -> HRESULT,
    _query_get_data: unsafe extern "system" fn(*mut c_void, *const FORMATETC) -> HRESULT,
    _get_canonical_format_etc:
        unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut FORMATETC) -> HRESULT,
    _set_data:
        unsafe extern "system" fn(*mut c_void, *const FORMATETC, *const STGMEDIUM, i32) -> HRESULT,
    _enum_format_etc: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT,
    _d_advise: unsafe extern "system" fn(
        *mut c_void,
        *const FORMATETC,
        u32,
        *mut c_void,
        *mut u32,
    ) -> HRESULT,
    _d_unadvise: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
    _enum_d_advise: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

type OleBytes = std::sync::Arc<Zeroizing<Vec<u8>>>;

#[repr(C)]
struct OleDataObject {
    _vtbl: &'static DataObjectVtbl,
    refs: AtomicU32,
    formats: Vec<(u16, OleBytes)>,
}

static DATA_OBJECT_VTBL: DataObjectVtbl = DataObjectVtbl {
    _base: IUnknown_Vtbl {
        QueryInterface: data_obj_qi,
        AddRef: data_obj_add_ref,
        Release: data_obj_release,
    },
    _get_data: data_obj_get_data,
    _get_data_here: data_obj_get_data_here,
    _query_get_data: data_obj_query_get_data,
    _get_canonical_format_etc: data_obj_canonical,
    _set_data: data_obj_set_data,
    _enum_format_etc: data_obj_enum,
    _d_advise: data_obj_d_advise,
    _d_unadvise: data_obj_d_unadvise,
    _enum_d_advise: data_obj_enum_d_advise,
};

fn encode_u16_le(units: &[u16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(units.len() * 2);
    for &u in units {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

fn payload_formats(payload: &mut Payload) -> Vec<(u16, OleBytes)> {
    let mut out = Vec::new();
    if let Some(cf) = registered_u16(ENTRY_DRAG_FORMAT) {
        out.push((
            cf,
            OleBytes::new(Zeroizing::new(1u32.to_le_bytes().to_vec())),
        ));
    }
    if payload.private {
        for (name, flag) in [
            ("ExcludeClipboardContentFromMonitorProcessing", 1u32),
            ("CanIncludeInClipboardHistory", 0u32),
            ("CanUploadToCloudClipboard", 0u32),
        ] {
            if let Some(cf) = registered_u16(name) {
                out.push((
                    cf,
                    OleBytes::new(Zeroizing::new(flag.to_le_bytes().to_vec())),
                ));
            }
        }
    }
    if !payload.files.is_empty()
        && let Ok(units) = drop_units(&payload.files)
    {
        out.push((
            CF_HDROP_U16,
            OleBytes::new(Zeroizing::new(encode_u16_le(&units))),
        ));
    }
    append_image_and_text_formats(&mut out, payload);
    out
}

fn append_image_and_text_formats(out: &mut Vec<(u16, OleBytes)>, payload: &mut Payload) {
    if let Some(bitmap) = payload.image.take() {
        let png = OleBytes::new(bitmap.png);
        let dib = OleBytes::new(bitmap.dib);
        for name in ["PNG", "image/png"] {
            if let Some(cf) = registered_u16(name) {
                out.push((cf, OleBytes::clone(&png)));
            }
        }
        out.push((CF_DIBV5_U16, OleBytes::clone(&dib)));
        out.push((CF_DIB_U16, dib));
    }
    if payload.has_text() {
        for (name, value) in [(HTML, &payload.html), (RTF, &payload.rtf)] {
            if !value.is_empty()
                && !value.contains('\0')
                && let Some(cf) = registered_u16(name)
            {
                let mut bytes = value.as_bytes().to_vec();
                bytes.push(0);
                out.push((cf, OleBytes::new(Zeroizing::new(bytes))));
            }
        }
        if !payload.text.contains('\0') {
            let units: Vec<u16> = payload.text.encode_utf16().chain([0]).collect();
            out.push((
                CF_UNICODETEXT_U16,
                OleBytes::new(Zeroizing::new(encode_u16_le(&units))),
            ));
        }
    }
}

impl OleDataObject {
    fn from_payload(payload: &mut Payload) -> ComPtr {
        let raw = Box::into_raw(Box::new(Self {
            _vtbl: &DATA_OBJECT_VTBL,
            refs: AtomicU32::new(1),
            formats: payload_formats(payload),
        }));
        ComPtr(raw.cast())
    }
}

unsafe extern "system" fn data_obj_qi(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER_HR;
    }
    // SAFETY: Caller supplies writable `out` and valid `iid` per COM `QueryInterface`.
    unsafe {
        *out = ptr::null_mut();
        if !iid.is_null() && (*iid == IID_IUNKNOWN || *iid == IID_IDATA_OBJECT) {
            data_obj_add_ref(this);
            *out = this;
            S_OK
        } else {
            E_NOINTERFACE_HR
        }
    }
}

unsafe extern "system" fn data_obj_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live `OleDataObject` created by `Box::into_raw`.
    unsafe {
        (*this.cast::<OleDataObject>())
            .refs
            .fetch_add(1, Ordering::Relaxed)
            + 1
    }
}

unsafe extern "system" fn data_obj_release(this: *mut c_void) -> u32 {
    // SAFETY: Drops `OleDataObject` once when the COM reference count reaches zero.
    unsafe {
        let obj = this.cast::<OleDataObject>();
        let prev = (*obj).refs.fetch_sub(1, Ordering::AcqRel);
        if prev == 1 {
            drop(Box::from_raw(obj));
        }
        prev - 1
    }
}

unsafe extern "system" fn data_obj_query_get_data(
    this: *mut c_void,
    fmt: *const FORMATETC,
) -> HRESULT {
    if fmt.is_null() {
        return E_POINTER_HR;
    }
    // SAFETY: `this` and `fmt` are valid for the duration of this COM query.
    let (obj, req) = unsafe { (&*this.cast::<OleDataObject>(), &*fmt) };
    if (req.dwAspect & DVASPECT_CONTENT.0) == 0 {
        return DV_E_FORMATETC;
    }
    if (req.tymed & TYMED_HGLOBAL.0.cast_unsigned()) == 0 {
        return DV_E_TYMED;
    }
    if obj.formats.iter().any(|(cf, _)| *cf == req.cfFormat) {
        S_OK
    } else {
        DV_E_FORMATETC
    }
}

unsafe extern "system" fn data_obj_get_data(
    this: *mut c_void,
    fmt: *const FORMATETC,
    medium: *mut STGMEDIUM,
) -> HRESULT {
    if fmt.is_null() || medium.is_null() {
        return E_POINTER_HR;
    }
    // SAFETY: `this`, `fmt`, and `medium` are valid for this COM `GetData` call.
    let (obj, req) = unsafe { (&*this.cast::<OleDataObject>(), &*fmt) };
    if (req.tymed & TYMED_HGLOBAL.0.cast_unsigned()) == 0 {
        return DV_E_TYMED;
    }
    let Some((_, bytes)) = obj.formats.iter().find(|(cf, _)| *cf == req.cfFormat) else {
        return DV_E_FORMATETC;
    };
    let Some(handle) = alloc_hglobal(bytes) else {
        return E_OUTOFMEMORY_HR;
    };
    // SAFETY: Transfers ownership of `handle` into the caller's `STGMEDIUM`.
    unsafe {
        medium.write(STGMEDIUM {
            tymed: TYMED_HGLOBAL.0.cast_unsigned(),
            u: STGMEDIUM_0 {
                hGlobal: WinHGlobal(handle),
            },
            pUnkForRelease: ManuallyDrop::new(None),
        });
    }
    S_OK
}

unsafe extern "system" fn data_obj_get_data_here(
    _this: *mut c_void,
    _fmt: *const FORMATETC,
    _medium: *mut STGMEDIUM,
) -> HRESULT {
    E_NOTIMPL
}

unsafe extern "system" fn data_obj_canonical(
    _this: *mut c_void,
    fmt_in: *const FORMATETC,
    fmt_out: *mut FORMATETC,
) -> HRESULT {
    if fmt_in.is_null() || fmt_out.is_null() {
        return E_POINTER_HR;
    }
    // SAFETY: Copies `FORMATETC` and clears target device pointer per COM specification.
    unsafe {
        let mut copy = *fmt_in;
        copy.ptd = ptr::null_mut();
        fmt_out.write(copy);
    }
    DATA_S_SAMEFORMATETC
}

unsafe extern "system" fn data_obj_set_data(
    _this: *mut c_void,
    _fmt: *const FORMATETC,
    _medium: *const STGMEDIUM,
    _release: i32,
) -> HRESULT {
    E_NOTIMPL
}

unsafe extern "system" fn data_obj_enum(
    this: *mut c_void,
    direction: u32,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER_HR;
    }
    // SAFETY: Clears output pointer before branching.
    unsafe { *out = ptr::null_mut() };
    if direction != DATADIR_GET.0.cast_unsigned() {
        return E_NOTIMPL;
    }
    // SAFETY: `this` is live; writes newly allocated `IEnumFORMATETC` to `out`.
    unsafe {
        let obj = &*this.cast::<OleDataObject>();
        let cfs = obj.formats.iter().map(|(cf, _)| *cf).collect();
        *out = OleEnumFormatEtc::create(cfs, 0);
    }
    S_OK
}

unsafe extern "system" fn data_obj_d_advise(
    _this: *mut c_void,
    _fmt: *const FORMATETC,
    _advf: u32,
    _sink: *mut c_void,
    _conn: *mut u32,
) -> HRESULT {
    OLE_E_ADVISENOTSUPPORTED
}

unsafe extern "system" fn data_obj_d_unadvise(_this: *mut c_void, _conn: u32) -> HRESULT {
    OLE_E_ADVISENOTSUPPORTED
}

unsafe extern "system" fn data_obj_enum_d_advise(
    _this: *mut c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    if !out.is_null() {
        // SAFETY: Clears output pointer on unsupported advise enumeration.
        unsafe { *out = ptr::null_mut() };
    }
    OLE_E_ADVISENOTSUPPORTED
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum OleInitState {
    #[default]
    None,
    Owned,
    ChangedMode,
}

struct OleDropSession {
    hwnd: HWND,
    ole_init: OleInitState,
    target: Option<ComPtr>,
    bridge: Rc<RefCell<DropBridgeState>>,
    auto_expanded: bool,
    drag_active: bool,
}

impl Default for OleDropSession {
    fn default() -> Self {
        Self {
            hwnd: ptr::null_mut(),
            ole_init: OleInitState::None,
            target: None,
            bridge: Rc::new(RefCell::new(DropBridgeState::default())),
            auto_expanded: false,
            drag_active: false,
        }
    }
}

impl Drop for OleDropSession {
    fn drop(&mut self) {
        self.revoke();
    }
}

enum DropOutcome {
    Redraw(bool),
    Entries { category: String, ids: Vec<EntryId> },
    Import(DropDataInput),
}

impl OleDropSession {
    fn take_actions(&self) -> Vec<DropAction> {
        self.bridge.borrow_mut().queue.drain(..).collect()
    }

    fn apply_action(
        &mut self,
        (action, hwnd): (DropAction, HWND),
        (hover, view): (&mut super::HoverTimer, &mut super::MainView),
        (now, reduced): (f64, bool),
    ) -> DropOutcome {
        match action {
            DropAction::Enter => {
                DropOutcome::Redraw(self.enter(hwnd, (hover, view), (now, reduced)))
            }
            DropAction::HoverCategory {
                category,
                supported,
                scroll_x,
            } => Self::hover_category(
                (hwnd, hover, view),
                (category.as_deref(), supported, scroll_x),
                now,
            ),
            DropAction::Leave => {
                view.tray.set_drop_category_hover(None, true, now);
                view.tray.strip.set_drop_scroll(None, view.tray.width, now);
                Self::schedule_leave(hwnd);
                DropOutcome::Redraw(true)
            }
            DropAction::DropRejected(cat) => {
                self.finish_hover(hwnd, (hover, &mut view.tray), now);
                view.tray
                    .message(crate::tray::category_reject_reason(&cat), now);
                DropOutcome::Redraw(true)
            }
            DropAction::DropEntries { category, ids } => {
                self.finish_hover(hwnd, (hover, &mut view.tray), now);
                DropOutcome::Entries { category, ids }
            }
            DropAction::DropData(input) => {
                self.finish_hover(hwnd, (hover, &mut view.tray), now);
                DropOutcome::Import(input)
            }
        }
    }

    fn hover_category(
        (hwnd, hover, view): (HWND, &mut super::HoverTimer, &mut super::MainView),
        (category, supported, scroll_x): (Option<&str>, bool, Option<f64>),
        now: f64,
    ) -> DropOutcome {
        Self::cancel_leave(hwnd);
        hover.cancel();
        view.tray
            .strip
            .set_drop_scroll(scroll_x, view.tray.width, now);
        DropOutcome::Redraw(view.tray.set_drop_category_hover(category, supported, now))
    }

    fn cancel_leave(hwnd: HWND) {
        if !hwnd.is_null() {
            // SAFETY: Cancels timer `DROP_LEAVE_TIMER` owned by this thread's HWND.
            unsafe { KillTimer(hwnd, DROP_LEAVE_TIMER) };
        }
    }

    fn schedule_leave(hwnd: HWND) {
        if !hwnd.is_null() {
            // SAFETY: Arms a 150ms screen-geometry debounce timer (`ID = 7`) on this HWND.
            unsafe { SetTimer(hwnd, DROP_LEAVE_TIMER, DROP_LEAVE_DELAY_MS, None) };
        }
    }

    fn complete_leave(
        &mut self,
        hwnd: HWND,
        view: &mut super::MainView,
        (cursor_inside, now): (bool, f64),
    ) -> bool {
        Self::cancel_leave(hwnd);
        if cursor_inside {
            return false;
        }
        self.drag_active = false;
        view.tray
            .drops
            .feedback
            .set_hover(false, now, view.tray.motion_mode);
        view.tray.set_drop_category_hover(None, true, now);
        view.tray.strip.set_drop_scroll(None, view.tray.width, now);
        let collapse = std::mem::take(&mut self.auto_expanded);
        if collapse && view.target() != NotchView::Compact {
            view.navigate(NotchView::Compact, now);
        }
        true
    }

    fn enter(
        &mut self,
        hwnd: HWND,
        (hover, view): (&mut super::HoverTimer, &mut super::MainView),
        (now, reduced): (f64, bool),
    ) -> bool {
        Self::cancel_leave(hwnd);
        hover.cancel();
        self.drag_active = true;
        self.auto_expanded |= view.target() == NotchView::Compact;
        view.tray.set_motion_mode(reduced);
        view.tray
            .drops
            .feedback
            .set_hover(true, now, view.tray.motion_mode);
        if view.target() != NotchView::Secondary {
            view.navigate(NotchView::Secondary, now);
        }
        true
    }

    fn finish_hover(
        &mut self,
        hwnd: HWND,
        (hover, tray): (&mut super::HoverTimer, &mut Tray),
        now: f64,
    ) {
        Self::cancel_leave(hwnd);
        hover.cancel();
        self.drag_active = false;
        self.auto_expanded = false;
        tray.drops.feedback.set_hover(false, now, tray.motion_mode);
        tray.set_drop_category_hover(None, true, now);
        tray.strip.set_drop_scroll(None, tray.width, now);
    }

    fn sync_bridge(
        &self,
        hwnd: HWND,
        (view, surface): (&mut super::MainView, &super::Surface),
        (active, now): (bool, f64),
    ) {
        let mut state = self.bridge.borrow_mut();
        if !active && !state.tray_active && state.category_pills.is_empty() {
            return;
        }
        let width = view.frame(now).width;
        let needs_pills = active
            && (self.drag_active
                || !state.tray_active
                || state.category_pills.is_empty()
                || !view.tray.cards.running());
        state.hwnd = hwnd;
        state.geom = BridgeGeom {
            scale: surface.scale,
            notch_width: width,
            island: view.island,
        };
        state.tray_active = active;
        if !active {
            state.category_pills.clear();
        } else if needs_pills {
            state.category_pills = surface
                .renderer
                .tray
                .as_ref()
                .map_or_else(Vec::new, crate::tray_view::TrayView::category_pills);
        }
    }

    fn register(&mut self, hwnd: HWND) {
        if self.target.is_some() || hwnd.is_null() {
            return;
        }
        self.hwnd = hwnd;
        self.bridge.borrow_mut().hwnd = hwnd;
        // SAFETY: Initializes OLE STA on the UI thread; handles MTA `RPC_E_CHANGED_MODE` gracefully.
        let init_hr = unsafe { OleInitialize(ptr::null_mut()) };
        if init_hr == RPC_E_CHANGED_MODE_HR {
            self.ole_init = OleInitState::ChangedMode;
            return;
        }
        if init_hr < 0 {
            crate::media::report(format_args!("OleInitialize failed: 0x{init_hr:08x}"));
            return;
        }
        self.ole_init = OleInitState::Owned;
        let target = OleDropTarget::create(Rc::clone(&self.bridge));
        // SAFETY: Registers our `IDropTarget` COM object on the thread-owned HWND.
        let hr = unsafe { RegisterDragDrop(hwnd, target.0) };
        if hr >= 0 {
            self.target = Some(target);
        } else {
            crate::media::report(format_args!("RegisterDragDrop failed: 0x{hr:08x}"));
        }
    }

    fn revoke(&mut self) {
        Self::cancel_leave(self.hwnd);
        if self.target.take().is_some() && !self.hwnd.is_null() {
            // SAFETY: Balances `RegisterDragDrop` before `OleUninitialize` or HWND destruction.
            unsafe { RevokeDragDrop(self.hwnd) };
        }
        if self.ole_init == OleInitState::Owned {
            self.ole_init = OleInitState::None;
            // SAFETY: Balances the successful `OleInitialize` call on this thread.
            unsafe { OleUninitialize() };
        }
        self.auto_expanded = false;
        self.drag_active = false;
    }

    fn registered(&self) -> bool {
        self.target.is_some()
    }
}

struct PendingCardDrag {
    fallback: EntryId,
    entries: Vec<(EntryId, ClipboardKind)>,
    reply: crossbeam_channel::Receiver<Option<Payload>>,
}

#[derive(Default)]
pub(super) struct Session {
    pub(super) active: bool,
    pub(super) history_settings: HistorySettings,
    keyboard: TrayKeyboard,
    history: Option<History>,
    icons: Option<crate::tray_image::IconWorker>,
    listener: Option<i64>,
    monitor: Monitor,
    exported: Option<Payload>,
    ole_drop: OleDropSession,
    card_drag_start: Option<(EntryId, (f64, f64))>,
    pending_drag: Option<PendingCardDrag>,
    cat_strip_drag: Option<(f64, f64)>,
    text_drag: u8,
    pending_import: bool,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.ole_drop.revoke();
        self.stop_listening();
    }
}

impl Session {
    fn should_abort_drag(&self, tray: &Tray, pending: &PendingCardDrag, held: bool) -> bool {
        !held
            || !self.keyboard.focused
            || !matches!(tray.overlay, Overlay::None)
            || tray
                .selection
                .drag_entries(&tray.data.page.cards, pending.fallback)
                != pending.entries
            || (tray.selection.has_personal(&tray.data.page.cards) && !tray.data.unlocked)
    }

    fn step_cat_strip_drag(
        &mut self,
        tray: &mut Tray,
        (pressed, x): (bool, f64),
        (now, width): (f64, f64),
    ) -> bool {
        let Some((start_x, start_off)) = self.cat_strip_drag else {
            return false;
        };
        let reduced = tray.reduced_motion();
        if !pressed {
            self.cat_strip_drag = None;
            tray.strip.scroll.release_overscroll(now, reduced);
            return true;
        }
        let limit = (width - tray.width + 40.0).max(0.0);
        let raw = start_off - (x - start_x);
        let clamped = raw.clamp(0.0, limit);
        tray.strip.scroll.offset = clamped;
        tray.strip.scroll.set_overscroll(clamped - raw, reduced);
        // SAFETY: Sets the horizontal resize cursor while dragging the category strip.
        unsafe { SetCursor(LoadCursorW(ptr::null_mut(), IDC_SIZEWE)) };
        true
    }

    fn import_files(
        &mut self,
        (hwnd, tray): (HWND, &mut Tray),
        capture: Option<ClipboardCapture>,
        now: f64,
    ) {
        if let Some(command) = capture.and_then(|c| tray.import(c)) {
            self.submit((hwnd, tray), command, now);
        } else {
            tray.message("clipboard.saveError", now);
        }
    }

    fn sync_images(&mut self, (hwnd, tray): (HWND, &mut Tray), scale: f64, probe: bool) {
        if let Some(worker) = &self.history {
            tray.sync_thumbnails(scale, &worker.thumbnails);
        }
        if !probe && let Some(icons) = self.icon_worker(hwnd) {
            tray.sync_icons(&icons.jobs);
        }
    }

    fn cancel_drag_for_escape(&mut self, tray: &mut Tray, now: f64) -> bool {
        let had_drag = has_active_tray_drag(self, tray);
        self.card_drag_start = None;
        self.pending_drag = None;
        if self.cat_strip_drag.take().is_some() {
            let reduced = tray.reduced_motion();
            tray.strip.scroll.release_overscroll(now, reduced);
        }
        self.text_drag = 0;
        had_drag
    }

    fn begin_pointer_press(&mut self) {
        self.keyboard.focused = true;
        self.card_drag_start = None;
        self.pending_drag = None;
        self.cat_strip_drag = None;
        self.text_drag = 0;
    }

    fn release_tray_capture(hwnd: HWND) {
        if !hwnd.is_null() {
            // SAFETY: Release capture only when owned by this window on its UI thread.
            unsafe {
                if GetCapture() == hwnd {
                    ReleaseCapture();
                }
            }
        }
    }

    fn start_card_drag(&mut self, (hwnd, tray): (HWND, &mut Tray), fallback_id: EntryId, now: f64) {
        tray.selection.clear_held();
        tray.card_input().end_press(now);
        if tray.selection.has_personal(&tray.data.page.cards) && !tray.data.unlocked {
            Self::release_tray_capture(hwnd);
            return;
        }
        let entries = tray
            .selection
            .drag_entries(&tray.data.page.cards, fallback_id);
        let ids = entries.iter().map(|(id, _)| *id).collect();
        let Some(reply) = self
            .history
            .as_ref()
            .and_then(|worker| worker.export_selection(ids))
        else {
            Self::release_tray_capture(hwnd);
            tray.message("clipboard.error", now);
            return;
        };
        self.pending_drag = Some(PendingCardDrag {
            fallback: fallback_id,
            entries,
            reply,
        });
    }

    fn tick(
        &mut self,
        (hwnd, tray): (HWND, &mut Tray),
        (slots, width): (&[CategorySlotGeom], f64),
        now: f64,
    ) -> bool {
        let mut changed = false;
        if !slots.is_empty() {
            changed |=
                tray.strip
                    .step_reorder_scroll(slots, (tray.width, width), (now, tray.motion_mode));
        }
        changed |= tray.step(now, width);
        changed |= tray.masks.values().any(|mask| mask.due(now));
        changed |= tray.poll_thumbnails_at(now);
        tray.sync_viewport_cards(now);
        if self.expired() {
            tray.history_changed();
        }
        if tray.should_load_more() {
            self.submit((hwnd, tray), Command::LoadMore, now);
            return true;
        }
        if tray.search_ready() {
            self.submit((hwnd, tray), Command::Refresh, now);
            return true;
        }
        changed
    }

    fn ack_wake(&self) {
        if let Some(icons) = &self.icons {
            icons.ack_wake();
        }
        if let Some(history) = &self.history {
            history.ack_wake();
        }
    }

    fn dispatch_command(
        &mut self,
        (hwnd, tray): (HWND, &mut Tray),
        command: Option<Command>,
        now: f64,
    ) -> bool {
        let query_edit = matches!(command, Some(Command::Refresh));
        if let Some(cmd) = tray.sync.defer_search(command) {
            self.submit((hwnd, tray), cmd, now);
        }
        tray.sync_overlay_motion(now);
        query_edit
    }

    fn begin_card_or_lasso_press(
        &mut self,
        tray: &mut Tray,
        (double_click, hit): (bool, &Hit),
        ((point, mods), now): (((f64, f64), Modifiers), f64),
    ) {
        if !matches!(tray.overlay, Overlay::None) {
            return;
        }
        let was_selected = matches!(hit, Hit::Card(id) if tray.selection.contains(id));
        if let Hit::Card(id) = hit
            && was_selected
            && !mods.control
            && !mods.shift
        {
            self.card_drag_start = Some((*id, point));
            return;
        }
        let start_lasso =
            matches!(hit, Hit::Card(_)) || (*hit == Hit::Background && point.1 >= 76.0);
        if start_lasso && !double_click {
            tray.card_input().begin_lasso(point, mods, now);
        }
    }

    fn drop_data(
        &mut self,
        (hwnd, tray): (HWND, &mut Tray),
        (input, allow_network): (DropDataInput, bool),
        now: f64,
    ) -> bool {
        if input.too_many_files {
            tray.message("clipboard.tooManyFiles", now);
            return true;
        }
        let target = input
            .category
            .unwrap_or_else(|| tray.strip.category.clone());
        if !eval_drop_category_payload(&target, &input.payload.eval_input()) {
            let reason = crate::tray::category_reject_reason(&target);
            tray.message(reason, now);
            return true;
        }
        if target == "Personal" && !tray.data.unlocked {
            if let Some(cmd) = tray.queue_personal_drop(PersonalDrop::Payload(input.payload), now) {
                self.submit((hwnd, tray), cmd, now);
            }
            return true;
        }
        let category = (target != "All").then_some(target);
        if let Some(cat) = &category {
            tray.select_category_direct(cat);
        }
        let command = Command::ImportDrop {
            payload: input.payload,
            category,
            allow_network,
        };
        self.submit((hwnd, tray), command, now);
        true
    }

    fn drop_entries(
        &mut self,
        (hwnd, tray): (HWND, &mut Tray),
        (category, ids): (String, Vec<EntryId>),
        now: f64,
    ) -> bool {
        if ids.is_empty() {
            return true;
        }
        if category == "Personal" && !tray.data.unlocked {
            if let Some(cmd) = tray.queue_personal_drop(PersonalDrop::Items(&ids, &[]), now) {
                self.submit((hwnd, tray), cmd, now);
            }
            return true;
        }
        tray.select_category_direct(&category);
        self.submit((hwnd, tray), Command::AssignCategory { ids, category }, now);
        true
    }

    fn set_active(&mut self, hwnd: HWND, active: bool) {
        self.active = active;
        self.keyboard.reset(active);
        self.card_drag_start = None;
        self.pending_drag = None;
        if !self.ole_drop.registered() {
            accept_files(hwnd, active);
        }
    }

    fn post_receive_tray(
        &mut self,
        (hwnd, tray): (HWND, &mut Tray),
        (changed, now): (bool, f64),
        (category_width, allow_network): (f64, bool),
    ) -> bool {
        if self.pending_import && !tray.sync.pending() {
            self.pending_import = false;
            tray.fx
                .chrome
                .set_import_progress(None, now, tray.motion_mode);
        }
        if !self.active && changed {
            let _ = tray.strip_private_cache();
        }
        let mut extra = tray.fx.scroll_categories_end(
            &mut tray.strip.scroll,
            (category_width, tray.width),
            (now, tray.motion_mode),
        );
        if let Some(cmd) = tray.take_pending_move_personal() {
            self.submit((hwnd, tray), cmd, now);
            extra = true;
        }
        if tray
            .drops
            .ready_to_flush(&tray.strip.category, tray.data.unlocked)
        {
            for cmd in tray.take_personal_drop_flush(now, allow_network) {
                self.submit((hwnd, tray), cmd, now);
            }
            extra = true;
        }
        extra
    }

    fn tray_menu_keydown(
        &mut self,
        (hwnd, tray): (HWND, &mut Tray),
        vk: usize,
        now: f64,
    ) -> Option<bool> {
        let nav = match vk {
            x if x == usize::from(VK_UP) => MenuNavKey::Up,
            x if x == usize::from(VK_DOWN) => MenuNavKey::Down,
            x if x == usize::from(VK_LEFT) => MenuNavKey::Left,
            x if x == usize::from(VK_RIGHT) => MenuNavKey::Right,
            x if x == usize::from(VK_RETURN) => MenuNavKey::Enter,
            _ => return None,
        };
        if let Some(cmd) = tray.menu_key(nav, now) {
            self.submit((hwnd, tray), cmd, now);
        }
        Some(true)
    }

    fn poll_expired_history(&mut self, hwnd: HWND, tray: &mut Tray, now: f64) -> bool {
        if !self.expired() {
            return false;
        }
        tray.history_changed();
        if tray.search_ready() {
            self.submit((hwnd, tray), Command::Refresh, now);
        }
        true
    }

    pub(super) fn tray_waiting(&self, tray: &Tray) -> bool {
        self.active
            && (tray.sync.pending()
                || tray.thumbs.loading()
                || tray.icons.loading()
                || tray.dialogs.status.is_some_and(|(_, end)| end.is_finite()))
    }

    fn drain_history_events(&mut self, tray: &mut Tray, now: f64) -> bool {
        let Some(history) = &self.history else {
            return false;
        };
        let mut updates = Vec::new();
        history.drain_captures(&mut updates);
        if updates.is_empty() {
            return false;
        }
        let history_dirty = Self::apply_history_events(tray, updates, now);
        if !self.active {
            return false;
        }
        if history_dirty {
            tray.history_changed();
        }
        true
    }

    fn apply_history_events(tray: &mut Tray, updates: Vec<Feedback>, now: f64) -> bool {
        let mut history_dirty = false;
        for event in updates {
            match event {
                Feedback::None => history_dirty = true,
                Feedback::PartialImport(saved, failed) => {
                    history_dirty = true;
                    tray.dialogs
                        .partial_import((saved, failed), now, tray.motion_mode);
                }
                Feedback::Message(key) => tray.message(key, now),
                Feedback::Approval(item) => tray.enqueue_approval(item, now),
                Feedback::Copy(_)
                | Feedback::Reveal(..)
                | Feedback::DropImported
                | Feedback::Details(..)
                | Feedback::UnlockFailed(_)
                | Feedback::LabelCreated(_)
                | Feedback::LabelInvalid(_)
                | Feedback::PageAppended(_) => {}
            }
        }
        history_dirty
    }

    fn prewarm(&mut self, hwnd: HWND, tray: &mut Tray, probe: bool) {
        if probe || self.history.is_some() {
            return;
        }
        let Ok(worker) = self.worker(hwnd) else {
            return;
        };
        let request = tray.request(Command::Refresh);
        if !worker.send(request) {
            tray.sync.finish();
        }
    }

    fn submit(&mut self, (hwnd, tray): (HWND, &mut Tray), command: Command, now: f64) {
        if tray.sync.defer_while_pending(self.active, &command) {
            return;
        }
        if matches!(command, Command::Import(..) | Command::ImportDrop { .. }) {
            self.pending_import = true;
            tray.fx
                .chrome
                .set_import_progress(Some(0.45), now, tray.motion_mode);
        }
        let worker = match self.worker(hwnd) {
            Ok(worker) => worker,
            Err(error) => {
                crate::media::report(format_args!("Starting tray: {error}"));
                tray.message("clipboard.error", now);
                return;
            }
        };
        let request = tray.request(command);
        if !worker.send(request) {
            tray.sync.finish();
            self.pending_import = false;
            tray.fx
                .chrome
                .set_import_progress(None, now, tray.motion_mode);
            tray.message("clipboard.error", now);
        }
    }

    fn receive_tray(&mut self, hwnd: HWND, tray: &mut Tray, now: f64) -> (bool, bool) {
        let mut changed = false;
        let mut copied_ok = false;
        if let Some(worker) = &self.history {
            for reply in worker.receive() {
                changed = true;
                if let Some(mut value) = tray.receive(reply, now)
                    && self.keyboard.focused
                {
                    let key = if copy(hwnd, &value).is_ok() {
                        value.text = zeroize::Zeroizing::default();
                        self.exported = (!value.files.is_empty()).then_some(value);
                        let ids = tray.sync.take_pending_copy_ids();
                        tray.mark_copied(&ids, now);
                        copied_ok = true;
                        "clipboard.copied"
                    } else {
                        "clipboard.error"
                    };
                    tray.message(key, now);
                }
            }
        }
        (changed, copied_ok)
    }

    fn stop_listening(&mut self) {
        if let Some(hwnd) = self.listener.take() {
            let _ = platform::remove_clipboard_format_listener(hwnd);
        }
    }

    pub(super) fn configure(&mut self, hwnd: HWND, data: &super::NotchSettings, probe: bool) {
        self.monitor.configure(data);
        if probe {
            self.stop_listening();
        } else if self.listener.is_none() {
            match platform::add_clipboard_format_listener(hwnd as i64) {
                Ok(()) => self.listener = Some(hwnd as i64),
                Err((error, code)) => {
                    crate::media::report(format_args!("Clipboard listener: {error} ({code})"));
                }
            }
        }
        let settings = HistorySettings {
            auto_delete_sensitive: data.clipboard_auto_delete_sensitive,
            retention_days: data.clipboard_retention_days,
            encrypt_files: data.clipboard_encrypt_history_files,
        };
        if self.history_settings != settings {
            self.history_settings = settings;
            if let Some(worker) = &self.history {
                worker.configure(settings);
            }
        }
    }

    fn worker(&mut self, hwnd: HWND) -> crate::Result<&mut History> {
        match self.history {
            Some(ref mut worker) => Ok(worker),
            None => Ok(self
                .history
                .insert(History::start(self.history_settings, hwnd as isize)?)),
        }
    }

    fn icon_worker(&mut self, hwnd: HWND) -> Option<&crate::tray_image::IconWorker> {
        if self.icons.is_none() {
            match crate::tray_image::IconWorker::start(hwnd as isize) {
                Ok(worker) => self.icons = Some(worker),
                Err(error) => {
                    crate::media::report(format_args!("Starting tray icons: {error}"));
                }
            }
        }
        self.icons.as_ref()
    }

    pub(super) fn trim_idle(&mut self) {
        self.icons = None;
    }

    pub(super) fn updated(&mut self, hwnd: HWND) -> bool {
        if self.listener.is_none() {
            return false;
        }
        let sequence = sequence_number();
        let own = owner_pid(platform::get_clipboard_owner()) == std::process::id();
        let (changed, notice) = self.monitor.observe(sequence, own);
        if let Some(notice) = notice
            && let Err(err) = self
                .worker(hwnd)
                .and_then(|worker| Ok(worker.capture(notice)?))
        {
            crate::media::report(format_args!("Starting clipboard reader: {err}"));
        }
        changed
    }

    fn expired(&self) -> bool {
        self.history.as_ref().is_some_and(History::expired)
    }
}

struct TrayDrag<'a> {
    hwnd: HWND,
    clipboard: &'a mut Session,
    tray: &'a mut Tray,
    surface: &'a mut super::Surface,
    double_click: bool,
}

impl TrayDrag<'_> {
    fn finish_aborted_drag(&mut self, now: f64) {
        self.tray.card_input().end_press(now);
        Session::release_tray_capture(self.hwnd);
    }

    fn cancel_active_tray_drags(&mut self, now: f64) {
        let slots = self.surface.category_slots();
        clear_session_drags(self.clipboard, self.tray, &slots, now);
        Session::release_tray_capture(self.hwnd);
    }

    fn drag_threshold(&self) -> (f64, f64) {
        // SAFETY: Reads read-only Win32 drag-distance system metrics.
        let (cx, cy) = unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) };
        let scale = self.surface.scale.max(0.5);
        (
            (f64::from(cx.max(4)) / scale).max(4.0),
            (f64::from(cy.max(4)) / scale).max(4.0),
        )
    }

    fn try_begin_category_press(&mut self, hit: &Hit, point: (f64, f64), now: f64) -> bool {
        if !matches!(self.tray.overlay, Overlay::None) {
            return false;
        }
        let Hit::Category(name) = hit else {
            return false;
        };
        let Some(slot) = self
            .surface
            .category_slots()
            .into_iter()
            .find(|s| s.id == *name)
        else {
            return false;
        };
        self.tray.begin_category_press(CategoryPress {
            id: name.clone(),
            start: point,
            grip_x: (point.0 - 20.0 - slot.x).clamp(0.0, slot.width),
            width: slot.width,
            height: 28.0,
        });
        self.tray.card_input().begin_press(hit, now);
        true
    }

    fn try_begin_text_or_strip_drag(
        &mut self,
        (hit, point): (&Hit, (f64, f64)),
        mods: Modifiers,
        now: f64,
    ) -> bool {
        if matches!(self.tray.overlay, Overlay::None)
            && *hit == Hit::Background
            && (38.0..=72.0).contains(&point.1)
        {
            self.clipboard.cat_strip_drag = Some((point.0, self.tray.strip.scroll.offset));
            return true;
        }
        if matches!(hit, Hit::Search | Hit::LabelField | Hit::ResetField) {
            let target = if *hit == Hit::Search { 1 } else { 2 };
            if target == 1 {
                self.tray.search = true;
            }
            self.place_text_cursor((point.0, target), mods.shift, now);
            if self.double_click {
                if let Some(input) = self.tray.active_text_field() {
                    input.field.select_word(input.text, now);
                }
            } else {
                self.clipboard.text_drag = target;
            }
            self.tray.sync_overlay_motion(now);
            return true;
        }
        false
    }

    fn place_text_cursor(&mut self, (x, target): (f64, u8), extend: bool, now: f64) {
        let is_search = target == 1;
        let Some(input) = self.tray.text_field(is_search) else {
            return;
        };
        let (rect, em) = self
            .surface
            .renderer
            .tray
            .as_ref()
            .map_or(([0.0; 4], 12.5), |page| {
                if is_search {
                    (page.search_rect, 12.5)
                } else {
                    (page.modal_field_rect, 13.0)
                }
            });
        let rel_x = (x - rect[0]).max(0.0);
        let scale = self.surface.scale.max(0.5);
        let byte_pos = self
            .surface
            .renderer
            .tray
            .as_mut()
            .map_or(input.text.len(), |page| {
                page.text_byte_at(input.text, (em, rel_x), scale)
            });
        input.field.place(input.text, (byte_pos, now), extend);
    }

    fn finish_category_reorder_release(&mut self, point: Option<(f64, f64)>, now: f64) -> bool {
        let slots = self.surface.category_slots();
        if let Some(pt) = point {
            self.tray.update_category_reorder(pt, &slots, now);
            let tray = &mut *self.tray;
            if let Some(cmd) =
                tray.strip
                    .reorder
                    .complete((&slots, now), &mut tray.data, tray.motion_mode)
            {
                self.clipboard.submit((self.hwnd, self.tray), cmd, now);
            }
        } else {
            self.tray
                .strip
                .reorder
                .cancel_animated(&slots, now, self.tray.motion_mode);
        }
        self.tray.card_input().end_press(now);
        true
    }

    fn step_category_reorder_drag(&mut self, pressed: bool, point: (f64, f64), now: f64) -> bool {
        let slots = self.surface.category_slots();
        if !pressed {
            self.tray
                .strip
                .reorder
                .cancel_animated(&slots, now, self.tray.motion_mode);
            return true;
        }
        let threshold = self.drag_threshold();
        if self.tray.strip.reorder.active.is_some()
            || self.tray.try_begin_category_reorder(point, threshold, now)
        {
            self.tray.update_category_reorder(point, &slots, now);
            let valid = self
                .tray
                .strip
                .reorder
                .active
                .as_ref()
                .is_some_and(|a| a.valid);
            let cursor = if valid { IDC_SIZEALL } else { IDC_NO };
            // SAFETY: Loads a standard system cursor resource and updates the cursor.
            unsafe { SetCursor(LoadCursorW(ptr::null_mut(), cursor)) };
            return true;
        }
        false
    }

    fn handle_tray_drag_move(&mut self, msg: &MSG, point: (f64, f64), now: f64) -> bool {
        let pressed = (msg.wParam & 1) != 0;
        if self.clipboard.text_drag != 0 {
            if pressed {
                self.place_text_cursor((point.0, self.clipboard.text_drag), true, now);
            } else {
                self.clipboard.text_drag = 0;
                self.finish_aborted_drag(now);
            }
            return true;
        }
        if self.clipboard.step_cat_strip_drag(
            self.tray,
            (pressed, point.0),
            (
                now,
                self.surface
                    .renderer
                    .tray
                    .as_ref()
                    .map_or(0.0, |page| page.category_width),
            ),
        ) || ((self.tray.strip.reorder.pressed.is_some()
            || self.tray.strip.reorder.active.is_some())
            && self.step_category_reorder_drag(pressed, point, now))
        {
            if !pressed {
                self.finish_aborted_drag(now);
            }
            return true;
        }
        if self.tray.selection.lasso_active() {
            self.move_lasso(pressed, point, now);
            return true;
        }
        self.step_card_ole_drag(pressed, point, now)
    }

    fn move_lasso(&mut self, pressed: bool, point: (f64, f64), now: f64) {
        if pressed && self.tray.card_input().update_lasso(point, now) {
            // SAFETY: Sets the crosshair cursor during active marquee lasso selection.
            unsafe { SetCursor(LoadCursorW(ptr::null_mut(), IDC_CROSS)) };
        } else if !pressed {
            self.tray.selection.finish_lasso();
            self.finish_aborted_drag(now);
        }
    }

    fn step_card_ole_drag(&mut self, pressed: bool, point: (f64, f64), now: f64) -> bool {
        if self.clipboard.pending_drag.is_some() {
            if !pressed {
                self.clipboard.pending_drag = None;
                self.finish_aborted_drag(now);
            }
            return true;
        }
        let Some((id, start)) = self.clipboard.card_drag_start else {
            return false;
        };
        if !pressed {
            self.clipboard.card_drag_start = None;
            return false;
        }
        let (dx, dy) = self.drag_threshold();
        if (point.0 - start.0).abs() >= dx || (point.1 - start.1).abs() >= dy {
            self.clipboard.card_drag_start = None;
            self.clipboard
                .start_card_drag((self.hwnd, self.tray), id, now);
            return true;
        }
        false
    }
}

pub(super) struct TraySession<'a> {
    hwnd: HWND,
    clipboard: &'a mut Session,
    view: &'a mut super::MainView,
    surface: &'a mut super::Surface,
    hover: &'a mut super::HoverTimer,
    clock: &'a super::frame_clock::FrameClock,
    double_click: bool,
    reduced_motion: bool,
    probe: bool,
    query_time: Option<f64>,
}

impl Session {
    pub(super) fn editing(&self, view: &super::MainView, input: &super::PageInput) -> bool {
        view.notes.editing()
            || view.timer.input().is_some()
            || self.keyboard.focused
            || input.keyboard_focus.is_some()
    }

    pub(super) fn release_clipboard(&mut self, hwnd: HWND) {
        // SAFETY: A queued notification may refer to our own replacement write.
        if unsafe { GetClipboardOwner() } != hwnd {
            self.exported = None;
        }
    }
}

impl Preview {
    pub(super) fn tray_session(&mut self) -> TraySession<'_> {
        TraySession {
            hwnd: self.hwnd,
            clipboard: &mut self.clipboard,
            view: &mut self.view,
            surface: &mut self.surface,
            hover: &mut self.hover,
            clock: &self.clock,
            double_click: self.page_input.double_click,
            reduced_motion: self.reduced_motion,
            probe: self.probe,
            query_time: None,
        }
    }

    pub(super) fn tray_event(&mut self, msg: &MSG, now: f64) -> crate::Result<Option<bool>> {
        let mut tray = self.tray_session();
        let result = tray.event(msg, now)?;
        if let Some(now) = tray.query_time {
            super::scheduler::schedule(self, now);
        }
        Ok(result)
    }

    pub(super) fn clipboard_shortcut(&mut self, now: f64, ms: i64) -> crate::Result<bool> {
        if self.panels.notch.in_spotlight() || !self.view.toggle_clipboard(now) {
            return Ok(false);
        }
        self.hover.cancel();
        self.status_menus().dismiss_status_menus(now);
        self.check_visibility(ms)?;
        Ok(true)
    }
}

impl super::Surface {
    pub(super) fn wheel_point(
        &self,
        (hwnd, view): (HWND, &mut super::MainView),
        lparam: isize,
        now: f64,
    ) -> (f64, f64) {
        let [x_lo, x_hi, y_lo, y_hi, ..] = lparam.to_le_bytes();
        let mut client = POINT {
            x: i32::from(i16::from_le_bytes([x_lo, x_hi])),
            y: i32::from(i16::from_le_bytes([y_lo, y_hi])),
        };
        if !hwnd.is_null() {
            // SAFETY: Converts screen-relative wheel coordinates to this window's client space.
            unsafe { ScreenToClient(hwnd, &raw mut client) };
        }
        let scale = self.scale.max(0.5);
        let width = view.frame(now).width;
        let left = (f64::from(crate::render::WIDTH) - width) * 0.5;
        let top = if view.island { 8.0 } else { 0.0 };
        (
            f64::from(client.x) / scale - left,
            f64::from(client.y) / scale - top,
        )
    }
}

impl TraySession<'_> {
    fn tray_drag(&mut self) -> TrayDrag<'_> {
        TrayDrag {
            hwnd: self.hwnd,
            clipboard: self.clipboard,
            tray: &mut self.view.tray,
            surface: self.surface,
            double_click: self.double_click,
        }
    }

    pub(super) fn register_ole_drop(&mut self) {
        if self.probe {
            return;
        }
        self.clipboard.ole_drop.register(self.hwnd);
        self.clipboard.ole_drop.sync_bridge(
            self.hwnd,
            (self.view, self.surface),
            (self.clipboard.active, 0.0),
        );
        self.clipboard
            .prewarm(self.hwnd, &mut self.view.tray, self.probe);
    }

    pub(super) fn revoke_ole_drop(&mut self) {
        self.clipboard.ole_drop.revoke();
    }

    pub(super) fn handle_drop_timer(&mut self, msg_id: usize, now: f64) -> bool {
        if msg_id != DROP_LEAVE_TIMER || self.view.running() {
            return false;
        }
        self.clipboard
            .ole_drop
            .complete_leave(self.hwnd, self.view, (!super::outside_shell(), now))
    }

    fn allow_network_artwork(&self) -> bool {
        let s = &self.view.settings;
        !s.enable_local_only_mode && s.enable_online_artwork_lookup
    }

    fn drain_drop_actions(&mut self, now: f64) -> bool {
        let mut changed = false;
        for action in self.clipboard.ole_drop.take_actions() {
            let outcome = self.clipboard.ole_drop.apply_action(
                (action, self.hwnd),
                (self.hover, self.view),
                (now, self.reduced_motion),
            );
            changed |= match outcome {
                DropOutcome::Redraw(redraw) => redraw,
                DropOutcome::Entries { category, ids } => self.clipboard.drop_entries(
                    (self.hwnd, &mut self.view.tray),
                    (category, ids),
                    now,
                ),
                DropOutcome::Import(input) => {
                    if self.view.target() != NotchView::Secondary {
                        self.view.navigate(NotchView::Secondary, now);
                        let _ = self.sync_tray(now);
                    }
                    let allow_network = self.allow_network_artwork();
                    self.clipboard.drop_data(
                        (self.hwnd, &mut self.view.tray),
                        (input, allow_network),
                        now,
                    )
                }
            };
        }
        changed
    }

    pub(super) fn try_tray_escape(&mut self, now: f64) -> bool {
        if !self.clipboard.active {
            return false;
        }
        let had_drag = self
            .clipboard
            .cancel_drag_for_escape(&mut self.view.tray, now);
        let slots = self.surface.category_slots();
        match step_tray_escape(&mut self.view.tray, &slots, now) {
            EscapeOutcome::Handled(cmd) => {
                if had_drag {
                    self.tray_drag().finish_aborted_drag(now);
                }
                if let Some(command) = cmd {
                    self.clipboard
                        .submit((self.hwnd, &mut self.view.tray), command, now);
                }
                self.play_tray_cue(InteractionCue::Click);
                true
            }
            EscapeOutcome::FallThrough if had_drag => {
                self.tray_drag().finish_aborted_drag(now);
                true
            }
            EscapeOutcome::FallThrough => false,
        }
    }

    fn play_tray_cue(&self, cue: InteractionCue) {
        if !self.probe {
            crate::sounds::play(&self.view.settings, cue);
        }
    }

    fn sync_tray_chrome_state(&mut self, now: f64) {
        let tray = &mut self.view.tray;
        let panel = self.surface.renderer.tray.as_ref();
        if let Some(panel) = panel
            && !panel.category_slots.is_empty()
        {
            tray.strip
                .sync_pill(&panel.category_slots, now, tray.motion_mode);
        }
        let mask = panel.map_or(0, |panel| panel.search_edge_mask);
        tray.fx
            .chrome
            .set_search_edge_fades(mask, now, tray.motion_mode);
    }

    pub(super) fn refresh_clipboard(&mut self, now: f64) -> bool {
        let mut changed = self.drain_drop_actions(now);
        self.clipboard.ack_wake();
        let received = self.receive_tray(now);
        if self.clipboard.active {
            changed |= received;
            changed |= self.poll_card_drag(now);
            changed |= self.view.tray.poll_icons(now);
            changed |= self.view.tray.poll_thumbnails_at(now);
            changed |= self
                .clipboard
                .poll_expired_history(self.hwnd, &mut self.view.tray, now);
        }
        changed |= self
            .clipboard
            .drain_history_events(&mut self.view.tray, now);
        changed
    }

    fn on_tray_active_changed(&mut self, active: bool, now: f64) {
        self.clipboard.set_active(self.hwnd, active);
        if active {
            self.view.prepare_tray();
            if self.clipboard.ole_drop.drag_active {
                self.view
                    .tray
                    .drops
                    .feedback
                    .set_hover(true, now, self.view.tray.motion_mode);
            }
            self.clipboard
                .submit((self.hwnd, &mut self.view.tray), Command::Refresh, now);
        } else {
            OleDropSession::cancel_leave(self.hwnd);
            self.tray_drag().cancel_active_tray_drags(now);
            self.view.tray.set_hover(&Hit::Background, now);
            self.close_private(now);
            self.view.tray.motion.menu.clear_closing();
        }
    }

    pub(super) fn sync_tray(&mut self, now: f64) -> crate::Result<()> {
        let active = self.view.target() == NotchView::Secondary;
        self.view.tray.set_motion_mode(self.reduced_motion);
        self.view.tray.motion.menu.liquid = self
            .view
            .settings
            .notch_style
            .eq_ignore_ascii_case("liquidglass");
        if self.clipboard.active != active {
            self.on_tray_active_changed(active, now);
        }
        if active {
            self.view.tray.show_approval_at(Some(now));
            self.view.tray.sync_viewport_cards(now);
            self.sync_tray_chrome_state(now);
            let is_battery_saver = self
                .view
                .battery
                .reading()
                .is_some_and(|b| b.is_battery_saver);
            self.view
                .tray
                .sync_masks(now, self.reduced_motion || is_battery_saver)?;
            self.clipboard.sync_images(
                (self.hwnd, &mut self.view.tray),
                self.surface.scale,
                self.probe,
            );
        }
        self.clipboard.ole_drop.sync_bridge(
            self.hwnd,
            (self.view, self.surface),
            (self.clipboard.active, now),
        );
        Ok(())
    }

    fn close_private(&mut self, now: f64) {
        if self.view.tray.close_private(now) {
            self.surface.renderer.tray = None;
            self.clipboard
                .submit((self.hwnd, &mut self.view.tray), Command::Lock, now);
        }
    }

    fn receive_tray(&mut self, now: f64) -> bool {
        let (mut changed, copied_ok) =
            self.clipboard
                .receive_tray(self.hwnd, &mut self.view.tray, now);
        if copied_ok {
            self.play_tray_cue(InteractionCue::Confirm);
        }
        let width = self
            .surface
            .renderer
            .tray
            .as_ref()
            .map_or(0.0, |page| page.category_width);
        let allow_network = self.allow_network_artwork();
        changed |= self.clipboard.post_receive_tray(
            (self.hwnd, &mut self.view.tray),
            (changed, now),
            (width, allow_network),
        );
        changed
    }

    pub(super) fn tick_tray(&mut self, now: f64) -> bool {
        let mut changed = self.receive_tray(now);
        let slots = if self.view.tray.strip.reorder.active.is_some() {
            self.surface.category_slots()
        } else {
            Vec::new()
        };
        let width = self
            .surface
            .renderer
            .tray
            .as_ref()
            .map_or(0.0, |page| page.category_width);
        changed |= self
            .clipboard
            .tick((self.hwnd, &mut self.view.tray), (&slots, width), now);
        changed
    }

    pub(super) fn tray_press(&mut self, point: (f64, f64), now: f64) -> bool {
        let hit = self.surface.tray_hit(point);
        if point.1 < 34.0
            && hit == Hit::Background
            && matches!(self.view.tray.overlay, Overlay::None)
        {
            return false;
        }
        self.clipboard.begin_pointer_press();
        let mods = modifiers();
        let capture_press = hit != Hit::Background
            || (matches!(self.view.tray.overlay, Overlay::None) && point.1 >= 38.0);
        if capture_press {
            // SAFETY: Capture the press through release, including drags outside the tray.
            unsafe { SetCapture(self.hwnd) };
        }
        if self.tray_drag().try_begin_category_press(&hit, point, now) {
            self.play_tray_cue(InteractionCue::Select);
            return true;
        }
        if self
            .tray_drag()
            .try_begin_text_or_strip_drag((&hit, point), mods, now)
        {
            return true;
        }
        self.clipboard.begin_card_or_lasso_press(
            &mut self.view.tray,
            (self.double_click, &hit),
            ((point, mods), now),
        );
        let card = matches!(hit, Hit::Card(_));
        self.dispatch_tray_press(hit, mods, now);
        self.view.tray.motion.buttons.drag(point);
        if card && (self.double_click || alt_down()) {
            self.view.tray.selection.clear_held();
        }
        true
    }

    fn dispatch_tray_press(&mut self, hit: Hit, mods: Modifiers, now: f64) {
        let cue = press_sound_cue(&hit);
        self.view.tray.card_input().begin_press(&hit, now);
        let prev_cat = self.view.tray.strip.category.clone();
        if let Some(command) = self.view.tray.press_at(hit, mods, now) {
            self.clipboard
                .submit((self.hwnd, &mut self.view.tray), command, now);
        }
        if self.view.tray.strip.category != prev_cat {
            let slots = self.surface.category_slots();
            let width = self
                .surface
                .renderer
                .tray
                .as_ref()
                .map_or(0.0, |p| p.category_width);
            self.view
                .tray
                .strip
                .sync_pill(&slots, now, self.view.tray.motion_mode);
            self.view.tray.strip.ensure_visible(
                &slots,
                (self.view.tray.width, width),
                (now, self.view.tray.motion_mode),
            );
        }
        self.view.tray.sync_overlay_motion(now);
        if let Some(sound) = cue {
            self.play_tray_cue(sound);
        }
    }

    pub(super) fn tray_release(&mut self, msg: &MSG, now: f64) -> bool {
        self.clipboard.card_drag_start = None;
        self.clipboard.pending_drag = None;
        self.clipboard.text_drag = 0;
        if self.clipboard.cat_strip_drag.take().is_some() {
            let reduced = self.view.tray.reduced_motion();
            self.view.tray.strip.scroll.release_overscroll(now, reduced);
            return true;
        }
        let lasso_ended = if msg.message == WM_LBUTTONUP {
            self.view.tray.selection.finish_lasso()
        } else {
            self.view.tray.card_input().cancel_lasso(now)
        };
        if lasso_ended {
            self.view.tray.card_input().end_press(now);
            return true;
        }
        let point = (msg.message == WM_LBUTTONUP)
            .then(|| self.surface.page_point(self.view, msg.lParam, now));
        let hit = point.map_or(Hit::Background, |p| self.surface.tray_hit(p));
        if self.view.tray.strip.reorder.active.is_some() {
            return self.tray_drag().finish_category_reorder_release(point, now);
        }
        if let Some(press) = self.view.tray.strip.reorder.pressed.take() {
            self.view.tray.card_input().end_press(now);
            if hit == Hit::Category(press.id.clone()) {
                self.dispatch_tray_press(Hit::Category(press.id), modifiers(), now);
            }
            return true;
        }
        self.finish_tray_button_release(&hit, now)
    }

    fn finish_tray_button_release(&mut self, hit: &Hit, now: f64) -> bool {
        let rebound = self.view.tray.card_input().end_press(now);
        if matches!(hit, Hit::Card(_)) {
            let mods = modifiers();
            if mods.shift || mods.control || alt_down() {
                self.view.tray.selection.clear_held();
            }
        }
        let menu_was_open = matches!(self.view.tray.overlay, Overlay::Menu(..));
        if let Some(command) = self.view.tray.release(hit) {
            self.clipboard
                .submit((self.hwnd, &mut self.view.tray), command, now);
            self.view.tray.sync_overlay_motion(now);
            return true;
        }
        let menu_opened = !menu_was_open && matches!(self.view.tray.overlay, Overlay::Menu(..));
        if menu_opened {
            self.view.tray.animate_menu_open(now);
            self.play_tray_cue(InteractionCue::Menu);
        } else {
            self.view.tray.sync_overlay_motion(now);
        }
        rebound || menu_opened
    }

    fn poll_card_drag(&mut self, now: f64) -> bool {
        let Some(pending) = self.clipboard.pending_drag.take() else {
            return false;
        };
        // SAFETY: Query the owning UI thread's capture and current mouse state before entering OLE.
        let held = unsafe { GetCapture() == self.hwnd && GetKeyState(i32::from(VK_LBUTTON)) < 0 };
        if self
            .clipboard
            .should_abort_drag(&self.view.tray, &pending, held)
        {
            Session::release_tray_capture(self.hwnd);
            return true;
        }
        match pending.reply.try_recv() {
            Err(crossbeam_channel::TryRecvError::Empty) => {
                self.clipboard.pending_drag = Some(pending);
                return false;
            }
            Ok(Some(mut payload)) => {
                Session::release_tray_capture(self.hwnd);
                self.run_ole_card_drag(&mut payload, pending.entries, now);
            }
            _ => {
                Session::release_tray_capture(self.hwnd);
                self.view.tray.message("clipboard.error", now);
            }
        }
        true
    }

    fn run_ole_card_drag(
        &mut self,
        payload: &mut Payload,
        entries: Vec<(EntryId, ClipboardKind)>,
        now: f64,
    ) {
        self.clipboard.ole_drop.sync_bridge(
            self.hwnd,
            (self.view, self.surface),
            (self.clipboard.active, now),
        );
        self.clipboard.ole_drop.bridge.borrow_mut().dragged_entries = entries;
        let data_obj = OleDataObject::from_payload(payload);
        let drop_src = OleDropSource::create();
        let mut effect = DROPEFFECT_NONE;
        // SAFETY: Runs a modal OLE drag loop on this STA thread with live COM objects.
        unsafe { DoDragDrop(data_obj.0, drop_src.0, DROPEFFECT_COPY, &raw mut effect) };
        {
            let mut state = self.clipboard.ole_drop.bridge.borrow_mut();
            state.dragged_entries.clear();
            state.drag.category_cache.clear();
        }
        let _ = self.drain_drop_actions(now);
    }

    fn tray_key(&mut self, msg: &MSG, now: f64) -> bool {
        let command = if msg.message == WM_KEYDOWN {
            if self.view.tray.search || !matches!(self.view.tray.overlay, Overlay::None) {
                return false;
            }
            self.view.tray.press_at(Hit::Delete, modifiers(), now)
        } else {
            self.clipboard.keyboard.character_command(
                (self.hwnd, &mut self.view.tray),
                msg.wParam,
                now,
            )
        };
        self.finish_tray_command(command, now)
    }

    fn finish_tray_command(&mut self, command: Option<Command>, now: f64) -> bool {
        let query_edit =
            self.clipboard
                .dispatch_command((self.hwnd, &mut self.view.tray), command, now);
        if query_edit {
            self.query_time = Some(now);
        }
        !query_edit
    }

    fn tray_drop(&mut self, handle: usize, now: f64) {
        let drop = DropFiles(handle as HDROP);
        let capture = files(drop.0);
        if self.clipboard.active && !self.view.running() {
            self.clipboard
                .import_files((self.hwnd, &mut self.view.tray), capture, now);
        }
    }

    fn tray_right_click(&mut self, lparam: isize, now: f64) -> Option<bool> {
        if has_active_tray_drag(self.clipboard, &self.view.tray) {
            return None;
        }
        if self.view.tray.close_menu_animated(now) {
            return Some(true);
        }
        let point = self.surface.page_point(self.view, lparam, now);
        if !self
            .view
            .tray
            .open_menu_at(&self.surface.tray_hit(point), point, now)
        {
            return None;
        }
        self.clipboard.keyboard.focused = true;
        self.play_tray_cue(InteractionCue::Menu);
        Some(true)
    }

    fn event(&mut self, msg: &MSG, now: f64) -> crate::Result<Option<bool>> {
        if msg.message == WM_DROPFILES {
            self.tray_drop(msg.wParam, now);
            return Ok(Some(self.clipboard.active));
        }
        if !self.clipboard.active {
            return Ok(None);
        }
        if msg.message == BLUR {
            return Ok(Some(self.tray_blur(now)));
        }
        if self.view.running() {
            return Ok(None);
        }
        match msg.message {
            WM_MOUSEMOVE | WM_MOUSELEAVE | WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                self.tray_pointer(msg, now).map(Some)
            }
            WM_RBUTTONUP => Ok(self.tray_right_click(msg.lParam, now)),
            WM_IME_COMPOSITION if self.clipboard.keyboard.focused => Ok(Some(
                TrayKeyboard::tray_ime(self.hwnd, &mut self.view.tray, false),
            )),
            WM_IME_ENDCOMPOSITION if self.clipboard.keyboard.focused => Ok(Some(
                TrayKeyboard::tray_ime(self.hwnd, &mut self.view.tray, true),
            )),
            WM_CHAR if self.clipboard.keyboard.focused => Ok(Some(self.tray_key(msg, now))),
            WM_KEYDOWN | WM_SYSKEYDOWN if self.clipboard.keyboard.focused => {
                Ok(self.tray_keydown(msg, now))
            }
            _ => Ok(None),
        }
    }

    fn tray_keydown(&mut self, msg: &MSG, now: f64) -> Option<bool> {
        let vk = msg.wParam;
        if vk == usize::from(VK_ESCAPE) {
            return self.try_tray_escape(now).then_some(true);
        }
        if matches!(self.view.tray.overlay, Overlay::Menu(..)) {
            return self
                .clipboard
                .tray_menu_keydown((self.hwnd, &mut self.view.tray), vk, now);
        }
        let mods = modifiers();
        if mods.control && vk == VK_F_KEY && matches!(self.view.tray.overlay, Overlay::None) {
            self.view.tray.set_search_focus(true, now);
            return Some(true);
        }
        match TrayKeyboard::text_keydown(&mut self.view.tray, vk, mods, now) {
            CharAction::Consumed(Some(command)) => {
                Some(self.finish_tray_command(Some(command), now))
            }
            CharAction::Consumed(None) => Some(true),
            CharAction::Pass => self.tray_nav_or_delete_keydown(msg, mods, now),
        }
    }

    fn tray_nav_or_delete_keydown(&mut self, msg: &MSG, mods: Modifiers, now: f64) -> Option<bool> {
        let vk = msg.wParam;
        if alt_down() && (vk == usize::from(VK_LEFT) || vk == usize::from(VK_RIGHT)) {
            let delta = if vk == usize::from(VK_LEFT) { -1 } else { 1 };
            let tray = &mut self.view.tray;
            if let Some(cmd) = tray.strip.reorder_by(&mut tray.data, &tray.overlay, delta) {
                self.clipboard
                    .submit((self.hwnd, &mut self.view.tray), cmd, now);
            }
            return Some(true);
        }
        if msg.message == WM_KEYDOWN {
            if let Some(dir) = text_move(vk)
                && self
                    .view
                    .tray
                    .card_input()
                    .navigate_cards(dir, mods.shift, now)
            {
                self.play_tray_cue(InteractionCue::Select);
                return Some(true);
            }
            if vk == usize::from(VK_SPACE) && self.view.tray.card_input().toggle_focused_card(now) {
                self.play_tray_cue(InteractionCue::Select);
                return Some(true);
            }
            if vk == usize::from(VK_DELETE) {
                return Some(self.tray_key(msg, now));
            }
        }
        None
    }

    fn tray_blur(&mut self, now: f64) -> bool {
        // SAFETY: Skip a stale focus-loss message after a rapid reactivation.
        if unsafe { GetFocus() } == self.hwnd {
            return false;
        }
        self.clipboard.keyboard.reset(false);
        self.tray_drag().cancel_active_tray_drags(now);
        self.view.tray.set_hover(&Hit::Background, now);
        self.close_private(now);
        true
    }

    fn coalesce_wheel_delta(&self, msg: &MSG) -> f64 {
        f64::from(super::coalesce_wheel_delta(self.hwnd, msg))
    }

    fn tray_wheel(&mut self, msg: &MSG, now: f64) -> bool {
        let was_scrolling = self.view.tray.scrolling();
        let raw = self.coalesce_wheel_delta(msg);
        let (_, y) = self
            .surface
            .wheel_point((self.hwnd, self.view), msg.lParam, now);
        let step = if y < 76.0 { 150.0 } else { 120.0 };
        let signed = if msg.message == WM_MOUSEHWHEEL {
            raw
        } else {
            -raw
        };
        let cat_w = self
            .surface
            .renderer
            .tray
            .as_ref()
            .map_or(0.0, |p| p.category_width);
        self.view
            .tray
            .scroll_clamped((y, signed / 120.0 * step), cat_w, now);
        self.view.tray.reduced_motion() || !was_scrolling || !self.clock.animating()
    }

    fn tray_pointer(&mut self, msg: &MSG, now: f64) -> crate::Result<bool> {
        if msg.message == WM_MOUSEWHEEL || msg.message == WM_MOUSEHWHEEL {
            return Ok(self.tray_wheel(msg, now));
        }
        let mut pulled = false;
        let hit = if msg.message == WM_MOUSELEAVE {
            Hit::Background
        } else {
            let point = self.surface.page_point(self.view, msg.lParam, now);
            if self.tray_drag().handle_tray_drag_move(msg, point, now) {
                return Ok(true);
            }
            pulled = self.view.tray.motion.buttons.drag(point);
            self.surface.tray_hit(point)
        };
        let was_background = self.view.tray.motion.hover == Hit::Background;
        if !self.view.tray.set_hover(&hit, now) {
            return Ok(pulled);
        }
        if was_background {
            super::WindowInput::track_window_leave(self.hwnd)?;
        }
        Ok(true)
    }
}

#[derive(Default)]
struct TrayKeyboard {
    focused: bool,
    high: Option<u16>,
}

impl TrayKeyboard {
    fn reset(&mut self, focused: bool) {
        self.focused = focused;
        self.high = None;
    }

    fn decode(&mut self, value: usize) -> Option<char> {
        decode_character(&mut self.high, value)
    }

    fn paste_selection(hwnd: HWND, tray: &mut Tray, now: f64) -> Option<Command> {
        if tray.sync.pending() {
            return None;
        }
        if let Some(input) = tray.active_text_field() {
            if let Ok(clip) = paste(hwnd) {
                return input.insert(&clip, now);
            }
            tray.message("clipboard.readError", now);
            return None;
        }
        if !matches!(tray.overlay, Overlay::None) {
            return None;
        }
        tray.paste(sequence_number())
    }

    fn handle_text_clipboard_char(hwnd: HWND, tray: &mut Tray, ch: char, now: f64) -> CharAction {
        let Some(input) = tray.active_text_field() else {
            return CharAction::Pass;
        };
        match ch {
            '\u{3}' => {
                let sel = input.field.selected_text(input.text).to_owned();
                if !sel.is_empty() {
                    let _ = copy_text(hwnd, &sel);
                }
                CharAction::Consumed(None)
            }
            '\u{18}' => {
                let cmd = input.cut(now, |cut| {
                    let _ = copy_text(hwnd, cut);
                });
                CharAction::Consumed(cmd)
            }
            '\u{7f}' => CharAction::Consumed(input.backspace_word(now)),
            _ => CharAction::Pass,
        }
    }

    fn text_keydown(tray: &mut Tray, vk: usize, mods: Modifiers, now: f64) -> CharAction {
        let Some(input) = tray.active_text_field() else {
            return CharAction::Pass;
        };
        if let Some(dir) = text_move(vk) {
            input.field.move_cursor(input.text, (dir, mods), now);
            return CharAction::Consumed(None);
        }
        if vk == usize::from(VK_DELETE) {
            return CharAction::Consumed(input.delete(mods.control, now));
        }
        CharAction::Pass
    }

    fn tray_ime(hwnd: HWND, tray: &mut Tray, ended: bool) -> bool {
        let preedit = if ended {
            String::new()
        } else {
            read_ime_preedit(hwnd)
        };
        if let Some(input) = tray.active_text_field() {
            input.field.preedit = preedit;
            return true;
        }
        false
    }

    fn character_command(
        &mut self,
        (hwnd, tray): (HWND, &mut Tray),
        value: usize,
        now: f64,
    ) -> Option<Command> {
        if let Some(ch) = self.decode(value) {
            if let Some(input) = tray.active_text_field() {
                input.field.preedit.clear();
            }
            if ch == '\u{16}' {
                Self::paste_selection(hwnd, tray, now)
            } else {
                match Self::handle_text_clipboard_char(hwnd, tray, ch, now) {
                    CharAction::Consumed(cmd) => cmd,
                    CharAction::Pass => tray.character_at(ch, now),
                }
            }
        } else {
            None
        }
    }
}

enum CharAction {
    Pass,
    Consumed(Option<Command>),
}

fn text_move(vk: usize) -> Option<TextMove> {
    match vk {
        x if x == usize::from(VK_LEFT) => Some(TextMove::Left),
        x if x == usize::from(VK_RIGHT) => Some(TextMove::Right),
        x if x == usize::from(VK_HOME) => Some(TextMove::Home),
        x if x == usize::from(VK_END) => Some(TextMove::End),
        _ => None,
    }
}

fn has_active_tray_drag(session: &Session, tray: &Tray) -> bool {
    session.card_drag_start.is_some()
        || session.pending_drag.is_some()
        || session.cat_strip_drag.is_some()
        || session.text_drag != 0
        || tray.strip.reorder.active.is_some()
        || tray.strip.reorder.pressed.is_some()
        || tray.selection.lasso_active()
}

fn clear_session_drags(
    session: &mut Session,
    tray: &mut Tray,
    slots: &[CategorySlotGeom],
    now: f64,
) {
    session.card_drag_start = None;
    session.pending_drag = None;
    session.text_drag = 0;
    if session.cat_strip_drag.take().is_some() {
        let reduced = tray.reduced_motion();
        tray.strip.scroll.release_overscroll(now, reduced);
    }
    tray.filter.field.preedit.clear();
    tray.dialogs.modal_field.preedit.clear();
    tray.card_input().cancel_lasso(now);
    tray.strip
        .reorder
        .cancel_animated(slots, now, tray.motion_mode);
}

fn press_sound_cue(hit: &Hit) -> Option<InteractionCue> {
    match hit {
        Hit::Category(_) | Hit::Card(_) | Hit::SelectAll => Some(InteractionCue::Select),
        Hit::Delete | Hit::Empty => Some(InteractionCue::Delete),
        Hit::CardMenu(_) | Hit::Details | Hit::Groups => Some(InteractionCue::Menu),
        Hit::Accept | Hit::CardCopy(_) | Hit::DetailsCopy => Some(InteractionCue::Confirm),
        Hit::Add | Hit::Clear | Hit::Cancel | Hit::PinBack | Hit::ForgotPin | Hit::CardPin(_) => {
            Some(InteractionCue::Click)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ole_aliases_share_original_bitmap_allocations() -> crate::Result<()> {
        let mut payload = sample_drag_payload()?;
        let bitmap = payload.image.as_ref().unwrap();
        let dib = bitmap.dib.as_ptr();
        let png = bitmap.png.as_ptr();
        let formats = payload_formats(&mut payload);
        assert_eq!(formats.iter().filter(|(_, b)| b.as_ptr() == dib).count(), 2);
        assert_eq!(formats.iter().filter(|(_, b)| b.as_ptr() == png).count(), 2);
        Ok(())
    }

    #[test]
    fn changing_clipboard_focus_discards_pending_surrogates() {
        let mut keyboard = TrayKeyboard::default();
        keyboard.reset(true);
        assert_eq!(keyboard.decode(0xd83d), None);
        keyboard.reset(false);
        assert!(!keyboard.focused);
        assert_eq!(keyboard.decode(0xde80), None);
        assert_eq!(keyboard.decode(0xd83d), None);
        keyboard.reset(true);
        assert!(keyboard.focused);
        assert_eq!(keyboard.decode(0xde80), None);
    }

    #[test]
    fn keyboard_input_survives_surrogate_pairs_and_incomplete_characters() {
        let mut session = TrayKeyboard::default();
        assert_eq!(session.decode(0xd83d), None);
        assert_eq!(session.decode(0xde80), Some('🚀'));
        assert_eq!(session.decode(0xd800), None);
        assert_eq!(session.decode(0x65), Some('e'));
        assert_eq!(session.decode(0xdc00), None);
    }

    fn sample_drag_payload() -> crate::Result<Payload> {
        let png = vnotch_core::clipboard::preview::encode_bgra32_to_png(
            &[10, 20, 30, 255],
            vnotch_core::clipboard::preview::BgraImageDims {
                width: 1,
                height: 1,
                stride: 4,
            },
            1024,
        )?;
        let mut payload = Payload::default();
        payload.text.push_str("Drag text");
        payload.html.push_str("<b>Drag</b>");
        payload.rtf.push_str(r"{\rtf1 Drag}");
        payload.files = vec![r"C:\Temp\sample.txt".into()];
        payload.image = Some(crate::tray_image::Bitmap::new(png)?);
        payload.private = true;
        Ok(payload)
    }

    #[test]
    fn outbound_data_object_enumerates_formats_and_roundtrips_drop_reader() -> crate::Result<()> {
        let mut payload = sample_drag_payload()?;
        let obj = OleDataObject::from_payload(&mut payload);
        // SAFETY: `obj.0` is a live `OleDataObject` COM pointer for this test scope.
        let data = unsafe { <IDataObject as Interface>::from_raw_borrowed(&obj.0).unwrap() };
        assert!(supports_drop_data(data) && data_has_named(data, ENTRY_DRAG_FORMAT));
        // SAFETY: Enumerates supported GET formats from our live `OleDataObject`.
        let enumerator = unsafe { data.EnumFormatEtc(DATADIR_GET.0.cast_unsigned()) }?;
        let mut fmt = [FORMATETC::default(); 16];
        let mut fetched = 0u32;
        // SAFETY: `fmt` holds 16 writable `FORMATETC` slots.
        let _ = unsafe { enumerator.Next(&mut fmt, Some(&raw mut fetched)) };
        let seen: Vec<u16> = fmt[..usize::try_from(fetched)?]
            .iter()
            .map(|item| item.cfFormat)
            .collect();
        assert!(seen.contains(&CF_UNICODETEXT_U16) && seen.contains(&CF_HDROP_U16));
        assert!(seen.contains(&CF_DIBV5_U16) && seen.contains(&CF_DIB_U16));
        let (roundtrip, too_many) = read_drop_payload(data).unwrap();
        assert!(!too_many && roundtrip.text.as_deref() == Some("Drag text"));
        assert_eq!(roundtrip.file_paths, [r"C:\Temp\sample.txt"]);
        assert!(!roundtrip.raw_image_bytes.is_empty());
        Ok(())
    }

    fn sample_drop_bridge() -> Rc<RefCell<DropBridgeState>> {
        Rc::new(RefCell::new(DropBridgeState {
            tray_active: true,
            category_pills: vec![
                ([20.0, 40.0, 70.0, 28.0], "Images".into()),
                ([96.0, 40.0, 70.0, 28.0], "Pin".into()),
            ],
            ..DropBridgeState::default()
        }))
    }

    #[test]
    fn drop_source_and_bridge_enforce_ole_contract_and_category_cache() {
        let src = OleDropSource::create();
        // SAFETY: `src.0` is a live `OleDropSource` COM pointer for this test.
        unsafe {
            assert_eq!(
                drop_source_query_continue(src.0, 1, MK_LBUTTON_FLAG),
                DRAGDROP_S_CANCEL
            );
            assert_eq!(
                drop_source_query_continue(src.0, 0, MK_RBUTTON_FLAG),
                DRAGDROP_S_CANCEL
            );
            assert_eq!(drop_source_query_continue(src.0, 0, 0), DRAGDROP_S_DROP);
            assert_eq!(drop_source_query_continue(src.0, 0, MK_LBUTTON_FLAG), S_OK);
            assert_eq!(
                drop_source_give_feedback(src.0, DROPEFFECT_COPY),
                DRAGDROP_S_USEDEFAULTCURSORS
            );
        }
        let bridge = sample_drop_bridge();
        let mut payload = Payload::default();
        payload.text.push_str("plain note");
        let obj = OleDataObject::from_payload(&mut payload);
        // SAFETY: Borrows live `OleDataObject` pointer synchronously.
        let data = unsafe { <IDataObject as Interface>::from_raw_borrowed(&obj.0).unwrap() };
        let origin_x = i32::try_from((crate::render::WIDTH - 920) / 2).unwrap();
        let img_pt = POINTL {
            x: origin_x + 40,
            y: 54,
        };
        let pin_pt = POINTL {
            x: origin_x + 115,
            y: 54,
        };
        assert_eq!(handle_target_enter(&bridge, data, img_pt), DROPEFFECT_NONE);
        assert_eq!(
            bridge.borrow().drag.category_cache.get("Images"),
            Some(&false)
        );
        assert_eq!(bridge.borrow_mut().eval_over_point(pin_pt), DROPEFFECT_COPY);
        assert_eq!(bridge.borrow().drag.category_cache.get("Pin"), Some(&true));
    }

    #[test]
    fn ole_drop_drains_a_snapshot_and_defers_new_actions() {
        let session = OleDropSession::default();
        session
            .bridge
            .borrow_mut()
            .queue
            .extend([DropAction::Enter, DropAction::Leave]);
        let batch = session.take_actions();
        session
            .bridge
            .borrow_mut()
            .queue
            .push_back(DropAction::Enter);
        assert!(matches!(
            batch.as_slice(),
            [DropAction::Enter, DropAction::Leave]
        ));
        assert!(matches!(
            session.take_actions().as_slice(),
            [DropAction::Enter]
        ));
        assert!(session.take_actions().is_empty());
    }

    #[test]
    fn ole_drag_enter_auto_expands_and_leave_timer_collapses_when_outside() {
        let mut session = OleDropSession::default();
        let mut view = crate::motion::MainView::new(crate::Layout {
            island: false,
            widget: true,
        })
        .unwrap();
        assert_eq!(view.target(), NotchView::Compact);
        let mut hover = super::super::HoverTimer::default();
        assert!(session.enter(ptr::null_mut(), (&mut hover, &mut view), (0.0, false)));
        assert!(session.drag_active);
        assert!(session.auto_expanded && view.target() == NotchView::Secondary);
        view.tray.step(140.0, 920.0);
        assert!((view.tray.drop_feedback_pose().glow - 0.65).abs() < 1e-6);
        assert_eq!(view.target(), NotchView::Secondary);
        assert!(!session.complete_leave(ptr::null_mut(), &mut view, (true, 180.0)));
        assert!(session.auto_expanded && session.drag_active);
        assert!(session.complete_leave(ptr::null_mut(), &mut view, (false, 200.0)));
        assert_eq!(view.target(), NotchView::Compact);
        assert!(!session.drag_active);
        assert!(!session.auto_expanded);
    }

    #[test]
    fn tray_escape_dismisses_one_layer_at_a_time_in_priority_order() {
        let mut tray = Tray::default();
        tray.data = crate::compare::sample_cards();
        let id = tray.data.page.cards[0].entry.id;
        tray.set_search_focus(true, 0.0);
        tray.character_at('x', 5.0);
        tray.overlay = Overlay::Menu(id, 40.0, 120.0);
        tray.card_input()
            .begin_lasso((30.0, 110.0), Modifiers::default(), 10.0);
        let slots = vec![CategorySlotGeom {
            id: "All".into(),
            x: 0.0,
            width: 64.0,
        }];
        tray.begin_category_press(CategoryPress {
            id: "All".into(),
            start: (30.0, 54.0),
            grip_x: 10.0,
            width: 64.0,
            height: 28.0,
        });
        assert!(matches!(
            step_tray_escape(&mut tray, &slots, 20.0),
            EscapeOutcome::Handled(None)
        ));
        assert!(tray.strip.reorder.pressed.is_none() && tray.selection.lasso_active());
        assert!(matches!(
            step_tray_escape(&mut tray, &slots, 30.0),
            EscapeOutcome::Handled(None)
        ));
        assert!(!tray.selection.lasso_active() && matches!(tray.overlay, Overlay::Menu(..)));
        assert!(matches!(
            step_tray_escape(&mut tray, &slots, 40.0),
            EscapeOutcome::Handled(None)
        ));
        assert!(matches!(tray.overlay, Overlay::None) && tray.motion.menu.closing_menu().is_some());
        assert!(matches!(
            step_tray_escape(&mut tray, &slots, 50.0),
            EscapeOutcome::Handled(Some(Command::Refresh))
        ));
        assert!(tray.filter.query.is_empty() && tray.search);
        assert!(matches!(
            step_tray_escape(&mut tray, &slots, 60.0),
            EscapeOutcome::Handled(None)
        ));
        assert!(!tray.search);
        assert!(matches!(
            step_tray_escape(&mut tray, &slots, 70.0),
            EscapeOutcome::FallThrough
        ));
    }

    #[test]
    fn deactivate_clears_active_drags_preedit_hover_and_closing_menu() {
        let mut session = Session::default();
        let mut tray = Tray::default();
        tray.data = crate::compare::sample_cards();
        let id = tray.data.page.cards[0].entry.id;
        let slots = vec![CategorySlotGeom {
            id: "All".into(),
            x: 0.0,
            width: 64.0,
        }];
        session.card_drag_start = Some((id, (40.0, 120.0)));
        session.cat_strip_drag = Some((30.0, 0.0));
        session.text_drag = 1;
        tray.filter.field.preedit = "đ".into();
        tray.card_input()
            .begin_lasso((30.0, 110.0), Modifiers::default(), 10.0);
        tray.begin_category_press(CategoryPress {
            id: "All".into(),
            start: (25.0, 54.0),
            grip_x: 5.0,
            width: 64.0,
            height: 28.0,
        });
        tray.set_hover(&Hit::Card(id), 15.0);
        assert!(has_active_tray_drag(&session, &tray));
        clear_session_drags(&mut session, &mut tray, &slots, 20.0);
        tray.set_hover(&Hit::Background, 20.0);
        tray.open_menu_at(&Hit::Card(id), (40.0, 120.0), 20.0);
        assert!(tray.close_menu_animated(25.0) && tray.motion.menu.closing_menu().is_some());
        tray.motion.menu.clear_closing();
        assert!(!has_active_tray_drag(&session, &tray));
        assert!(tray.filter.field.preedit.is_empty());
        assert_eq!(tray.motion.hover, Hit::Background);
        assert!(tray.motion.menu.closing_menu().is_none());
    }
}
